//! Calibration of the AR9002 family: the initial calibration after every
//! reset (`ar9002_hw_init_cal`: AGC/offset, AR9285 carrier leak and PA
//! offset), the periodic one (`ar9002_hw_calibrate`: IQ mismatch, noise
//! floor, PA offset, open-loop temperature compensation) and the noise
//! floor history (`calib.c`).
//!
//! Only HT20 channels exist here, so of the three per-calibrations only IQ
//! mismatch runs (ADC gain and DC are HT40-only in Linux).

use alloc::vec::Vec;

use crate::chan::Chan;
use crate::chip::Chip;
use crate::eeprom::{self, Param};
use crate::hw::{AH_WAIT_TIMEOUT, Hw, HwExt};
use crate::regs::*;
use crate::srev::Srev;

/// `ATH9K_NF_CAL_HIST_MAX`.
const NF_CAL_HIST_MAX: usize = 5;
/// `NUM_NF_READINGS`.
const NUM_NF_READINGS: usize = 6;
/// `AR_PHY_CCA_FILTERWINDOW_LENGTH`.
const FILTERWINDOW_LENGTH: u8 = 5;
/// `ATH_DEFAULT_NOISE_FLOOR`.
pub const DEFAULT_NOISE_FLOOR: i16 = -95;
/// `ATH9K_NF_CAL_NOISE_THRESH`.
const NF_CAL_NOISE_THRESH: i16 = 6;
/// `AR9002_CAL_MAX_TIME`, µs.
const CAL_MAX_TIME_US: u64 = 30_000_000;
/// `AR9285_CLCAL_REDO_THRESH`.
const CLCAL_REDO_THRESH: u32 = 1;
/// `MAX_PACAL_SKIPCOUNT`.
const MAX_PACAL_SKIPCOUNT: u32 = 8;
/// `PER_MAX_LOG_COUNT` (single-sample IQ calibration of AR9280 and later).
const PER_MAX_LOG_COUNT: u32 = 10;
/// `MIN_CAL_SAMPLES`.
const MIN_CAL_SAMPLES: u32 = 1;
/// `AR9280_TX_GAIN_TABLE_SIZE`.
const TX_GAIN_TABLE_SIZE: usize = 22;

/// Noise floor limits of a band (`ath_nf_limits`), dBm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NfLimits {
    pub max: i16,
    pub min: i16,
    pub nominal: i16,
}

/// `ar9002_hw_set_nf_limits`.
#[must_use]
pub const fn nf_limits(srev: &Srev, is_2ghz: bool) -> NfLimits {
    if srev.is_9285() {
        NfLimits { max: -108, min: -127, nominal: -118 }
    } else if srev.is_9287() || is_2ghz {
        // AR9287 and AR9280 at 2.4 GHz share the numbers.
        NfLimits { max: -97, min: -127, nominal: -112 }
    } else {
        NfLimits { max: -102, min: -122, nominal: -112 }
    }
}

/// `struct ath9k_nfcal_hist` for the six readings of one channel.
#[derive(Clone, Debug)]
pub struct NfHistory {
    pub freq: u16,
    buffer: [[i16; NF_CAL_HIST_MAX]; NUM_NF_READINGS],
    curr_index: [usize; NUM_NF_READINGS],
    pub priv_nf: [i16; NUM_NF_READINGS],
    invalid_count: [u8; NUM_NF_READINGS],
    /// `NFCAL_PENDING`: a noise floor measurement was started.
    pending: bool,
    /// A real measurement has landed in the history (for the log line).
    pub measured: bool,
}

impl NfHistory {
    /// `ath9k_init_nfcal_hist_buffer`.
    fn new(freq: u16, nominal: i16) -> Self {
        Self {
            freq,
            buffer: [[nominal; NF_CAL_HIST_MAX]; NUM_NF_READINGS],
            curr_index: [0; NUM_NF_READINGS],
            priv_nf: [nominal; NUM_NF_READINGS],
            invalid_count: [FILTERWINDOW_LENGTH; NUM_NF_READINGS],
            pending: false,
            measured: false,
        }
    }
}

/// State of a per-calibration (`enum ath9k_cal_state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalPhase {
    Waiting,
    Running,
    Done,
}

/// Calibration state of the chip.
#[derive(Clone, Debug)]
pub struct CalState {
    /// Noise floor history per channel visited.
    hist: Vec<NfHistory>,
    cur: usize,
    /// IQ mismatch calibration.
    pub iq: CalPhase,
    iq_valid: bool,
    iq_start_us: u64,
    cal_samples: u32,
    total_power_meas_i: [u32; 3],
    total_power_meas_q: [u32; 3],
    total_iq_corr_meas: [i32; 3],
    /// `LONGCAL_PENDING`.
    longcal_pending: bool,
    /// `pacal_info`.
    pacal_prev_offset: i32,
    pacal_max_skip: u32,
    pacal_skip: u32,
    /// Results for `report()`.
    pub last_iq: Option<(i32, i32)>,
    pub cl_cal_ok: Option<bool>,
    pub pa_offset: Option<i32>,
}

impl CalState {
    #[must_use]
    pub fn new(_srev: &Srev) -> Self {
        Self {
            hist: Vec::new(),
            cur: 0,
            iq: CalPhase::Waiting,
            iq_valid: false,
            iq_start_us: 0,
            cal_samples: 0,
            total_power_meas_i: [0; 3],
            total_power_meas_q: [0; 3],
            total_iq_corr_meas: [0; 3],
            longcal_pending: false,
            pacal_prev_offset: 0,
            pacal_max_skip: 1,
            pacal_skip: 0,
            last_iq: None,
            cl_cal_ok: None,
            pa_offset: None,
        }
    }

    /// Make `chan`'s history current, creating it on the first visit.
    pub fn select(&mut self, chan: Chan, nominal: i16) {
        if let Some(i) = self.hist.iter().position(|h| h.freq == chan.freq) {
            self.cur = i;
        } else {
            self.hist.push(NfHistory::new(chan.freq, nominal));
            self.cur = self.hist.len() - 1;
        }
    }

    fn hist_of(&mut self, freq: u16) -> Option<&mut NfHistory> {
        self.hist.iter_mut().find(|h| h.freq == freq)
    }

    /// The history of the current channel.
    #[must_use]
    pub fn current(&self) -> Option<&NfHistory> {
        self.hist.get(self.cur)
    }

    /// The noise floor of every channel measured so far (frequency, dBm).
    pub fn measured(&self) -> impl Iterator<Item = (u16, i16)> + '_ {
        self.hist.iter().filter(|h| h.measured).map(|h| (h.freq, h.priv_nf[0]))
    }

    /// `NFCAL_PENDING` of the current channel.
    #[must_use]
    pub fn nf_pending(&self) -> bool {
        self.current().is_some_and(|h| h.pending)
    }
}

/// `sign_extend32(value, 8)`: a 9-bit signed field.
const fn sign_extend9(value: u32) -> i16 {
    let v = (value & 0x1ff) as i16;
    if v & 0x100 != 0 { v - 0x200 } else { v }
}

impl Chip {
    /// Noise floor limits of a channel's band.
    #[must_use]
    pub fn nf_limits(&self, chan: Chan) -> NfLimits {
        nf_limits(&self.srev, chan.is_2ghz())
    }

    /// `ath9k_hw_getchan_noise`: the floor RSSI is relative to, dBm.
    #[must_use]
    pub fn chan_noise(&self, chan: Chan) -> i16 {
        let nf = self.cal.hist.iter().find(|h| h.freq == chan.freq && h.measured).map_or(0, |h| h.priv_nf[0]);
        let mut noise = DEFAULT_NOISE_FLOOR;
        if nf != 0 {
            let delta = nf - NF_CAL_NOISE_THRESH - self.nf_limits(chan).nominal;
            if delta > 0 {
                noise += delta;
            }
        }
        noise
    }

    /// `ar9002_hw_do_getnf`: raw readings (control channel of chains 0/1).
    fn do_getnf<H: Hw + ?Sized>(&self, hw: &mut H) -> [i16; NUM_NF_READINGS] {
        let mut nf = [0i16; NUM_NF_READINGS];
        nf[0] = sign_extend9(AR9280_PHY_MINCCA_PWR.ms(hw.read(AR_PHY_CCA)));
        if self.rxchainmask & 0b10 != 0 {
            nf[1] = sign_extend9(AR9280_PHY_CH1_MINCCA_PWR.ms(hw.read(AR_PHY_CH1_CCA)));
        }
        nf
    }

    /// `ath9k_hw_getnf`: take the result of the last noise floor
    /// measurement into the channel's history. `false` — still measuring.
    pub fn getnf<H: Hw + ?Sized>(&mut self, hw: &mut H, chan: Chan) -> bool {
        if hw.read(AR9002_PHY_AGC_CONTROL) & AR_PHY_AGC_CONTROL_NF != 0 {
            return false;
        }
        let limit = self.nf_limits(chan);
        let mut nfarray = self.do_getnf(hw);
        // ath9k_hw_nf_sanitize
        for nf in &mut nfarray {
            if *nf == 0 {
                continue;
            }
            if *nf > limit.max {
                *nf = limit.max;
            } else if *nf < limit.min {
                *nf = limit.nominal;
            }
        }
        let thresh_param = if chan.is_2ghz() { Param::NfThresh2 } else { Param::NfThresh5 };
        let thresh = i16::from(self.eep.get(thresh_param) as u8 as i8);
        let raw = nfarray[0];
        let chainmask = (self.rxchainmask << 3) | self.rxchainmask;
        let Some(h) = self.cal.hist_of(chan.freq) else { return false };
        h.pending = false;
        // ath9k_hw_update_nfcal_hist_buffer
        for (i, &reading) in nfarray.iter().enumerate() {
            if chainmask & (1 << i) == 0 || i >= 3 {
                continue;
            }
            h.buffer[i][h.curr_index[i]] = reading;
            h.curr_index[i] += 1;
            if h.curr_index[i] >= NF_CAL_HIST_MAX {
                h.curr_index[i] = 0;
            }
            if h.invalid_count[i] > 0 {
                h.invalid_count[i] -= 1;
                h.priv_nf[i] = reading;
            } else {
                let mut sorted = h.buffer[i];
                sorted.sort_unstable_by(|a, b| b.cmp(a));
                h.priv_nf[i] = sorted[(NF_CAL_HIST_MAX - 1) >> 1];
            }
            if h.priv_nf[i] != 0 && h.priv_nf[i] > limit.max {
                h.priv_nf[i] = limit.max;
            }
        }
        let first = !h.measured;
        h.measured = true;
        let nf = h.priv_nf[0];
        if first {
            hw.log(format_args!(
                "channel {} ({} MHz): noise floor {} dBm (raw {}, limits {}..{}){}",
                chan.number(),
                chan.freq,
                nf,
                raw,
                limit.min,
                limit.max,
                if thresh != 0 && raw > thresh { " - above the EEPROM threshold, noisy" } else { "" }
            ));
        }
        if self.curchan == Some(chan) {
            self.noise = self.chan_noise(chan);
        }
        true
    }

    /// `ath9k_hw_loadnf`: load the filtered floor into the baseband, then
    /// open the maximum again. `false` — the load timed out (RX busy).
    pub fn loadnf<H: Hw + ?Sized>(&mut self, hw: &mut H, chan: Chan) -> bool {
        let chainmask = (self.rxchainmask << 3) | self.rxchainmask;
        let nominal = self.nf_limits(chan).nominal;
        let priv_nf = self.cal.hist.iter().find(|h| h.freq == chan.freq).map_or([nominal; NUM_NF_READINGS], |h| h.priv_nf);
        let agc = hw.read(AR9002_PHY_AGC_CONTROL);
        for (i, reg) in NF_REGS.iter().enumerate() {
            if chainmask & (1 << i) != 0 && i < 3 {
                hw.rmw(*reg, ((priv_nf[i] as i32 as u32) << 1) & 0x1ff, 0x1ff);
            }
        }
        if agc & AR_PHY_AGC_CONTROL_NF != 0 {
            hw.clr_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_NF);
        }
        hw.clr_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_ENABLE_NF);
        hw.clr_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_NO_UPDATE_NF);
        hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_NF);
        let mut loaded = false;
        for _ in 0..22_200 {
            if hw.read(AR9002_PHY_AGC_CONTROL) & AR_PHY_AGC_CONTROL_NF == 0 {
                loaded = true;
                break;
            }
            hw.delay_us(10);
        }
        if agc & AR_PHY_AGC_CONTROL_NF != 0 {
            if agc & AR_PHY_AGC_CONTROL_ENABLE_NF != 0 {
                hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_ENABLE_NF);
            }
            if agc & AR_PHY_AGC_CONTROL_NO_UPDATE_NF != 0 {
                hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_NO_UPDATE_NF);
            }
            hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_NF);
        }
        if !loaded {
            let agc = hw.read(AR9002_PHY_AGC_CONTROL);
            hw.log(format_args!("noise floor load timed out (AGC_CONTROL {agc:#010x})"));
            return false;
        }
        for (i, reg) in NF_REGS.iter().enumerate() {
            if chainmask & (1 << i) != 0 && i < 3 {
                hw.rmw(*reg, ((-50i32 as u32) << 1) & 0x1ff, 0x1ff);
            }
        }
        true
    }

    /// `ath9k_hw_start_nfcal`.
    pub fn start_nfcal<H: Hw + ?Sized>(&mut self, hw: &mut H, update: bool) {
        if let Some(h) = self.cal.hist.get_mut(self.cal.cur) {
            h.pending = true;
        }
        hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_ENABLE_NF);
        if update {
            hw.clr_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_NO_UPDATE_NF);
        } else {
            hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_NO_UPDATE_NF);
        }
        hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_NF);
    }

    /// `ar9002_hw_init_cal`.
    pub fn init_cal<H: Hw + ?Sized>(&mut self, hw: &mut H, chan: Chan) -> bool {
        if self.srev.is_9285() {
            let ok = self.clc(hw);
            self.cal.cl_cal_ok = Some(ok);
            if !ok {
                return false;
            }
        } else {
            if !self.srev.is_9287_11_or_later() {
                hw.clr_bit(AR_PHY_ADC_CTL, AR_PHY_ADC_CTL_OFF_PWDADC);
            }
            hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_FLTR_CAL);
            let agc = hw.read(AR9002_PHY_AGC_CONTROL);
            hw.write(AR9002_PHY_AGC_CONTROL, agc | AR_PHY_AGC_CONTROL_CAL);
            if !hw.wait(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_CAL, 0, AH_WAIT_TIMEOUT) {
                hw.log(format_args!(
                    "offset calibration failed to complete in {} ms; noisy environment?",
                    AH_WAIT_TIMEOUT / 1000
                ));
                return false;
            }
            if !self.srev.is_9287_11_or_later() {
                hw.set_bit(AR_PHY_ADC_CTL, AR_PHY_ADC_CTL_OFF_PWDADC);
            }
            hw.clr_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_FLTR_CAL);
        }

        self.pa_cal(hw, true);
        let _ = self.loadnf(hw, chan);
        self.start_nfcal(hw, true);

        // IQ mismatch is the one per-calibration of an HT20 channel.
        self.cal.iq_valid = false;
        self.reset_calibration(hw);
        true
    }

    /// `ar9002_hw_setup_calibration` for IQ mismatch.
    fn setup_calibration<H: Hw + ?Sized>(&self, hw: &mut H) {
        hw.rmw_field(ar_phy_timing_ctrl4(0), AR_PHY_TIMING_CTRL4_IQCAL_LOG_COUNT_MAX, PER_MAX_LOG_COUNT);
        hw.write(AR_PHY_CALMODE, AR_PHY_CALMODE_IQ);
        hw.set_bit(ar_phy_timing_ctrl4(0), AR_PHY_TIMING_CTRL4_DO_CAL);
    }

    /// `ath9k_hw_reset_calibration`.
    fn reset_calibration<H: Hw + ?Sized>(&mut self, hw: &mut H) {
        self.setup_calibration(hw);
        self.cal.iq_start_us = hw.now_us();
        self.cal.iq = CalPhase::Running;
        self.cal.total_power_meas_i = [0; 3];
        self.cal.total_power_meas_q = [0; 3];
        self.cal.total_iq_corr_meas = [0; 3];
        self.cal.cal_samples = 0;
    }

    /// `ar9002_hw_per_calibration` for IQ mismatch: `true` when it finished
    /// (or timed out) on this call.
    fn per_calibration<H: Hw + ?Sized>(&mut self, hw: &mut H) -> bool {
        if self.cal.iq == CalPhase::Running {
            if hw.read(ar_phy_timing_ctrl4(0)) & AR_PHY_TIMING_CTRL4_DO_CAL == 0 {
                // ar9002_hw_iqcal_collect
                for i in 0..3u32 {
                    let c = i as usize;
                    self.cal.total_power_meas_i[c] = self.cal.total_power_meas_i[c].wrapping_add(hw.read(ar_phy_cal_meas_0(i)));
                    self.cal.total_power_meas_q[c] = self.cal.total_power_meas_q[c].wrapping_add(hw.read(ar_phy_cal_meas_1(i)));
                    self.cal.total_iq_corr_meas[c] = self.cal.total_iq_corr_meas[c].wrapping_add(hw.read(ar_phy_cal_meas_2(i)) as i32);
                }
                self.cal.cal_samples += 1;
                if self.cal.cal_samples >= MIN_CAL_SAMPLES {
                    let chains = self.rxchainmask.count_ones();
                    self.iq_calibrate(hw, chains);
                    self.cal.iq_valid = true;
                    self.cal.iq = CalPhase::Done;
                    return true;
                }
                self.setup_calibration(hw);
            } else if hw.now_us().saturating_sub(self.cal.iq_start_us) > CAL_MAX_TIME_US {
                hw.clr_bit(ar_phy_timing_ctrl4(0), AR_PHY_TIMING_CTRL4_DO_CAL);
                hw.log(format_args!("IQ calibration timed out after 30 s; will retry"));
                self.cal.iq = CalPhase::Waiting;
                return true;
            }
        } else if !self.cal.iq_valid {
            self.reset_calibration(hw);
        }
        false
    }

    /// `ar9002_hw_iqcalibrate`.
    fn iq_calibrate<H: Hw + ?Sized>(&mut self, hw: &mut H, chains: u32) {
        for i in 0..chains.min(3) {
            let c = i as usize;
            let power_i = self.cal.total_power_meas_i[c];
            let power_q = self.cal.total_power_meas_q[c];
            let mut iq_corr = self.cal.total_iq_corr_meas[c] as u32;
            let mut negative = false;
            if iq_corr > 0x8000_0000 {
                iq_corr = (0xffff_ffff - iq_corr) + 1;
                negative = true;
            }
            let i_coff_denom = (power_i / 2 + power_q / 2) / 128;
            let q_coff_denom = power_q / 64;
            if power_q != 0 && i_coff_denom != 0 && q_coff_denom != 0 {
                let mut i_coff = (iq_corr / i_coff_denom) as i32;
                let mut q_coff = (power_i / q_coff_denom).wrapping_sub(64) as i32;
                i_coff &= 0x3f;
                if !negative {
                    i_coff = 0x40 - i_coff;
                }
                q_coff = q_coff.clamp(-16, 15);
                hw.rmw_field(ar_phy_timing_ctrl4(i), AR_PHY_TIMING_CTRL4_IQCORR_Q_I_COFF, i_coff as u32);
                hw.rmw_field(ar_phy_timing_ctrl4(i), AR_PHY_TIMING_CTRL4_IQCORR_Q_Q_COFF, q_coff as u32);
                if i == 0 {
                    self.cal.last_iq = Some((i_coff, q_coff));
                }
            }
        }
        hw.set_bit(ar_phy_timing_ctrl4(0), AR_PHY_TIMING_CTRL4_IQCORR_ENABLE);
    }

    /// `ar9002_hw_calibrate`: one step of the periodic calibration. Returns
    /// `true` when no per-calibration is pending any more.
    pub fn calibrate<H: Hw + ?Sized>(&mut self, hw: &mut H, mut longcal: bool) -> bool {
        let Some(chan) = self.curchan else { return true };
        let nfcal = hw.read(AR9002_PHY_AGC_CONTROL) & AR_PHY_AGC_CONTROL_NF != 0;
        let nfcal_pending = self.cal.nf_pending();
        if longcal {
            self.cal.longcal_pending = true;
        } else if self.cal.longcal_pending {
            longcal = true;
        }
        let mut percal_pending = matches!(self.cal.iq, CalPhase::Running | CalPhase::Waiting);

        if percal_pending && !nfcal {
            if !self.per_calibration(hw) {
                return false;
            }
            // One calibration in the list: pending again only if it went
            // back to waiting (time-out).
            percal_pending = self.cal.iq == CalPhase::Waiting;
        }
        if percal_pending && !nfcal && !longcal {
            self.reset_calibration(hw);
            return false;
        }
        if longcal || nfcal_pending {
            if self.getnf(hw, chan) {
                let _ = self.loadnf(hw, chan);
            }
            if longcal {
                self.cal.longcal_pending = false;
                self.start_nfcal(hw, false);
                self.pa_cal(hw, false);
                self.olc_temp_compensation(hw);
            }
        }
        !percal_pending
    }

    /// `ar9285_hw_cl_cal`: carrier leak (and offset) calibration, HT20.
    fn cl_cal<H: Hw + ?Sized>(&self, hw: &mut H) -> bool {
        hw.set_bit(AR_PHY_CL_CAL_CTL, AR_PHY_CL_CAL_ENABLE);
        // HT20: parallel calibration first.
        hw.set_bit(AR_PHY_CL_CAL_CTL, AR_PHY_PARALLEL_CAL_ENABLE);
        hw.set_bit(AR_PHY_TURBO, AR_PHY_FC_DYN2040_EN);
        hw.clr_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_FLTR_CAL);
        hw.clr_bit(AR_PHY_TPCRG1, AR_PHY_TPCRG1_PD_CAL_ENABLE);
        hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_CAL);
        if !hw.wait(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_CAL, 0, AH_WAIT_TIMEOUT) {
            hw.log(format_args!(
                "carrier leak calibration (parallel) failed to complete in {} ms; noisy environment?",
                AH_WAIT_TIMEOUT / 1000
            ));
            return false;
        }
        hw.clr_bit(AR_PHY_TURBO, AR_PHY_FC_DYN2040_EN);
        hw.clr_bit(AR_PHY_CL_CAL_CTL, AR_PHY_PARALLEL_CAL_ENABLE);
        hw.clr_bit(AR_PHY_CL_CAL_CTL, AR_PHY_CL_CAL_ENABLE);

        hw.clr_bit(AR_PHY_ADC_CTL, AR_PHY_ADC_CTL_OFF_PWDADC);
        hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_FLTR_CAL);
        hw.set_bit(AR_PHY_TPCRG1, AR_PHY_TPCRG1_PD_CAL_ENABLE);
        hw.set_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_CAL);
        if !hw.wait(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_CAL, 0, AH_WAIT_TIMEOUT) {
            hw.log(format_args!(
                "offset calibration failed to complete in {} ms; noisy environment?",
                AH_WAIT_TIMEOUT / 1000
            ));
            return false;
        }
        hw.set_bit(AR_PHY_ADC_CTL, AR_PHY_ADC_CTL_OFF_PWDADC);
        hw.clr_bit(AR_PHY_CL_CAL_CTL, AR_PHY_CL_CAL_ENABLE);
        hw.clr_bit(AR9002_PHY_AGC_CONTROL, AR_PHY_AGC_CONTROL_FLTR_CAL);
        true
    }

    /// `ar9285_hw_clc`: carrier leak calibration, redone with a stronger
    /// IC50TX bias when too many table entries came out zero.
    fn clc<H: Hw + ?Sized>(&self, hw: &mut H) -> bool {
        if !self.cl_cal(hw) {
            return false;
        }
        let txgain_max = AR_PHY_TX_PWRCTRL_TX_GAIN_TAB_MAX.ms(hw.read(AR_PHY_TX_PWRCTRL7));
        let mut gain_mask: u32 = 0;
        let mut clc_num: u32 = 0;
        for i in 0..=txgain_max {
            let clc_gain = AR_PHY_TX_GAIN_CLC.ms(hw.read(AR_PHY_TX_GAIN_TBL1 + (i << 2)));
            if gain_mask & (1 << clc_gain) == 0 {
                gain_mask |= 1 << clc_gain;
                clc_num += 1;
            }
        }
        let (mut i0_num, mut q0_num) = (0, 0);
        for i in 0..clc_num {
            let entry = hw.read(AR_PHY_CLC_TBL1 + (i << 2));
            if AR_PHY_CLC_I0.ms(entry) == 0 {
                i0_num += 1;
            }
            if AR_PHY_CLC_Q0.ms(entry) == 0 {
                q0_num += 1;
            }
        }
        let total = i0_num + q0_num;
        hw.log(format_args!(
            "carrier leak calibration done: {clc_num} gain entries, {total} zero I/Q values{}",
            if total > CLCAL_REDO_THRESH { ", redoing with IC50TX raised" } else { "" }
        ));
        if total > CLCAL_REDO_THRESH {
            let org = hw.read(AR9285_RF2G5);
            let set = if self.xe20 { AR9285_RF2G5_IC50TX_XE_SET } else { AR9285_RF2G5_IC50TX_SET };
            hw.write(AR9285_RF2G5, (org & AR9285_RF2G5_IC50TX) | set);
            let ok = self.cl_cal(hw);
            hw.write(AR9285_RF2G5, org);
            return ok;
        }
        true
    }

    /// `ar9002_hw_pa_cal`: AR9285 (and AR9287, which Linux also routes
    /// here) PA offset calibration, skipped while it keeps agreeing.
    fn pa_cal<H: Hw + ?Sized>(&mut self, hw: &mut H, is_reset: bool) {
        if !self.srev.is_9285_12_or_later() {
            return;
        }
        if is_reset || self.cal.pacal_skip == 0 {
            self.pa_cal_9285(hw, is_reset);
        } else {
            self.cal.pacal_skip -= 1;
        }
    }

    /// `ar9285_hw_pa_cal`.
    fn pa_cal_9285<H: Hw + ?Sized>(&mut self, hw: &mut H, is_reset: bool) {
        if self.eep.get(Param::TxGainType) as u8 == eeprom::AR5416_EEP_TXGAIN_HIGH_POWER {
            return;
        }
        const REGS: [u32; 7] = [0x786c, 0x7854, 0x7820, 0x7824, 0x7868, 0x783c, 0x7838];
        let saved: [u32; 7] = core::array::from_fn(|i| hw.read(REGS[i]));

        let v = hw.read(0x7834);
        hw.write(0x7834, v & !0x1);
        let v = hw.read(0x9808);
        hw.write(0x9808, v | (1 << 27));

        hw.rmw_field(AR9285_AN_TOP3, AR9285_AN_TOP3_PWDDAC, 1);
        hw.rmw_field(AR9285_AN_RXTXBB1, AR9285_AN_RXTXBB1_PDRXTXBB1, 1);
        hw.rmw_field(AR9285_AN_RXTXBB1, AR9285_AN_RXTXBB1_PDV2I, 1);
        hw.rmw_field(AR9285_AN_RXTXBB1, AR9285_AN_RXTXBB1_PDDACIF, 1);
        hw.rmw_field(AR9285_AN_RF2G2, AR9285_AN_RF2G2_OFFCAL, 0);
        hw.rmw_field(AR9285_AN_RF2G7, AR9285_AN_RF2G7_PWDDB, 0);
        hw.rmw_field(AR9285_AN_RF2G1, AR9285_AN_RF2G1_ENPACAL, 0);
        hw.rmw_field(AR9285_AN_RF2G1, AR9285_AN_RF2G1_PDPADRV1, 0);
        hw.rmw_field(AR9285_AN_RF2G1, AR9285_AN_RF2G1_PDPADRV2, 0);
        hw.rmw_field(AR9285_AN_RF2G1, AR9285_AN_RF2G1_PDPAOUT, 0);
        hw.rmw_field(AR9285_AN_RF2G8, AR9285_AN_RF2G8_PADRVGN2TAB0, 7);
        hw.rmw_field(AR9285_AN_RF2G7, AR9285_AN_RF2G7_PADRVGN2TAB0, 0);
        let ccomp_org = AR9285_AN_RF2G6_CCOMP.ms(hw.read(AR9285_AN_RF2G6));
        hw.rmw_field(AR9285_AN_RF2G6, AR9285_AN_RF2G6_CCOMP, 0xf);

        hw.write(AR9285_AN_TOP2, 0xca03_58a0);
        hw.delay_us(30);
        hw.rmw_field(AR9285_AN_RF2G6, AR9285_AN_RF2G6_OFFS, 0);
        hw.rmw_field(AR9285_AN_RF2G3, AR9285_AN_RF2G3_PDVCCOMP, 0);

        for i in (1..=6u32).rev() {
            let v = hw.read(0x7834);
            hw.write(0x7834, v | (1 << (19 + i)));
            hw.delay_us(1);
            let mut v = hw.read(0x7834);
            v &= !(1 << (19 + i));
            let field = AR9285_AN_RXTXBB1_SPARE9.ms(hw.read(0x7840));
            v |= field << (19 + i);
            hw.write(0x7834, v);
        }

        hw.rmw_field(AR9285_AN_RF2G3, AR9285_AN_RF2G3_PDVCCOMP, 1);
        hw.delay_us(1);
        let field = AR9285_AN_RXTXBB1_SPARE9.ms(hw.read(AR9285_AN_RF2G9));
        hw.rmw_field(AR9285_AN_RF2G3, AR9285_AN_RF2G3_PDVCCOMP, field);
        let offs_6_1 = AR9285_AN_RF2G6_OFFS.ms(hw.read(AR9285_AN_RF2G6)) as i32;
        let offs_0 = AR9285_AN_RF2G3_PDVCCOMP.ms(hw.read(AR9285_AN_RF2G3)) as i32;
        let offset = (offs_6_1 << 1) | offs_0;
        let (offs_6_1, offs_0) = (offset >> 1, offset & 1);

        if !is_reset && self.cal.pacal_prev_offset == offset {
            if self.cal.pacal_max_skip < MAX_PACAL_SKIPCOUNT {
                self.cal.pacal_max_skip *= 2;
            }
            self.cal.pacal_skip = self.cal.pacal_max_skip;
        } else {
            self.cal.pacal_max_skip = 1;
            self.cal.pacal_skip = 0;
            self.cal.pacal_prev_offset = offset;
        }
        if self.cal.pa_offset != Some(offset) {
            hw.log(format_args!("PA offset calibration: offset {offset}"));
        }
        self.cal.pa_offset = Some(offset);

        hw.rmw_field(AR9285_AN_RF2G6, AR9285_AN_RF2G6_OFFS, offs_6_1 as u32);
        hw.rmw_field(AR9285_AN_RF2G3, AR9285_AN_RF2G3_PDVCCOMP, offs_0 as u32);
        let v = hw.read(0x7834);
        hw.write(0x7834, v | 0x1);
        let v = hw.read(0x9808);
        hw.write(0x9808, v & !(1 << 27));
        for (reg, value) in REGS.iter().zip(saved) {
            hw.write(*reg, value);
        }
        hw.rmw_field(AR9285_AN_RF2G6, AR9285_AN_RF2G6_CCOMP, ccomp_org);
    }

    /// `ar9002_hw_olc_temp_compensation`.
    fn olc_temp_compensation<H: Hw + ?Sized>(&mut self, hw: &mut H) {
        if self.eep.get(Param::OlPwrCtrl) == 0 {
            return;
        }
        let curr = AR_PHY_TX_PWRCTRL_PD_AVG_OUT.ms(hw.read(AR_PHY_TX_PWRCTRL4)) as i32;
        let init = self.init_pdadc as i32;
        if init == 0 || curr == 0 {
            // Nothing transmitted yet.
            return;
        }
        if self.srev.is_9287_11_or_later() {
            let slope = self.eep.get(Param::TempSenseSlope) as i32;
            let delta = if slope == 0 { 0 } else { ((curr - init) * 4) / slope };
            hw.rmw_field(AR_PHY_CH0_TX_PWRCTRL11, AR_PHY_TX_PWRCTRL_OLPC_TEMP_COMP, delta as u32);
            hw.rmw_field(AR_PHY_CH1_TX_PWRCTRL11, AR_PHY_TX_PWRCTRL_OLPC_TEMP_COMP, delta as u32);
        } else {
            let delta = if self.eep.get(Param::DacHpwr5g) != 0 { (curr - init + 4) / 8 } else { (curr - init + 5) / 10 };
            if delta != self.pdadc_delta {
                self.pdadc_delta = delta;
                for i in 1..TX_GAIN_TABLE_SIZE {
                    let reg = (self.original_gain[i] as i32 - delta).max(0);
                    hw.rmw_field(AR_PHY_TX_GAIN_TBL1 + i as u32 * 4, AR_PHY_TX_GAIN, reg as u32);
                }
            }
        }
    }
}
