//! The default map of AR9280/AR9220 (`eeprom_def.c`,
//! `struct ar5416_eeprom_def`): two modal headers (5 GHz first), three
//! chains, closed- or open-loop power control.

use super::{
    AR5416_EEP_MINOR_VER_2, AR5416_EEP_MINOR_VER_3, AR5416_EEP_MINOR_VER_19, AR5416_EEP_MINOR_VER_20,
    AR5416_EEP_MINOR_VER_21, AR5416_EEP_MINOR_VER_22, ChipCtx, Eeprom, MAX_RATE_POWER, NUM_PDADC_VALUES, PWR_TABLE_OFFSET_DB,
    Param, PierLayout, RateTargets, TxPower, cap_rates, gain_boundaries_pdadcs, lower_upper_index, freq2fbin,
    power_per_rate_table, rate_index, scaled_power, target_powers, tpcrg5, write_pd_gains, write_pdadc, write_rate_powers,
    xpd_gains,
};
use crate::chan::Chan;
use crate::hw::{Hw, HwExt};
use crate::regs::*;

/// Base header fields.
const RX_GAIN_TYPE: usize = 34;
const DAC_HI_PWR_MODE_5G: usize = 35;
const OPEN_LOOP_PWR_CNTL: usize = 36;
const DAC_LP_MODE: usize = 37;
const TX_GAIN_TYPE: usize = 38;
const DESIRED_SCALE_CCK: usize = 40;
const PWR_TABLE_OFFSET: usize = 41;
const FRAC_N_5G: usize = 42;
const FAST_CLK_5G: usize = 32;
pub const PWDCLKIND: usize = 31;

/// Byte offset of the modal header of a band (index 0 = 5 GHz, 1 = 2 GHz).
#[must_use]
pub const fn modal(is_2ghz: bool) -> usize {
    if is_2ghz { 232 } else { 128 }
}
const CAL_FREQ_PIER_5G: usize = 336;
const CAL_FREQ_PIER_2G: usize = 344;
const CAL_PIER_DATA_5G: usize = 348;
const CAL_PIER_DATA_2G: usize = 1308;
const CAL_TARGET_POWER_5G: usize = 1788;
const CAL_TARGET_POWER_5G_HT20: usize = 1828;
const CAL_TARGET_POWER_CCK: usize = 1972;
const CAL_TARGET_POWER_2G: usize = 1987;
const CAL_TARGET_POWER_2G_HT20: usize = 2007;
const CTL_INDEX: usize = 2079;
const CTL_DATA: usize = 2103;
const NUM_CTLS: usize = 24;
const NUM_BAND_EDGES: usize = 8;
/// Bytes of `cal_data_per_freq` (four gains × five intercepts, power and VPD).
const PIER_SIZE: usize = 40;

// Modal header fields.
const ANT_CTRL_CHAIN: usize = 0;
const ANT_CTRL_COMMON: usize = 12;
const ANTENNA_GAIN_CH: usize = 16;
const SWITCH_SETTLING: usize = 19;
const TXRX_ATTEN_CH: usize = 20;
const RXTX_MARGIN_CH: usize = 23;
const ADC_DESIRED_SIZE: usize = 26;
const TX_END_TO_XPA_OFF: usize = 31;
const TX_END_TO_RX_ON: usize = 32;
const TX_FRAME_TO_XPA_ON: usize = 33;
const THRESH62: usize = 34;
const NOISE_FLOOR_THRESH_CH: usize = 35;
const XPD_GAIN: usize = 38;
const IQ_CAL_I_CH: usize = 40;
const IQ_CAL_Q_CH: usize = 43;
const PD_GAIN_OVERLAP: usize = 46;
const OB: usize = 47;
const DB: usize = 48;
const XPA_BIAS_LVL: usize = 49;
const PWR_DECREASE_2CHAIN: usize = 50;
const PWR_DECREASE_3CHAIN: usize = 51;
const TX_FRAME_TO_DATA_START: usize = 52;
const TX_FRAME_TO_PA_ON: usize = 53;
const BSW_ATTEN: usize = 55;
const BSW_MARGIN: usize = 58;
const XATTEN2_DB: usize = 62;
const XATTEN2_MARGIN: usize = 65;
const OB_CH1: usize = 68;
const DB_CH1: usize = 69;
const LNA_CTL: usize = 70;
const MISC_BITS: usize = 71;
const LNA_CTL_LOCAL_BIAS: u8 = 1 << 5;
const LNA_CTL_FORCE_XPA: u8 = 1 << 6;

fn m(eep: &Eeprom, is_2ghz: bool, field: usize) -> u8 {
    eep.u8_at(modal(is_2ghz) + field)
}

/// `ath9k_hw_def_get_eeprom`.
#[must_use]
pub fn get(eep: &Eeprom, param: Param) -> u32 {
    let minor = eep.minor();
    match param {
        Param::NfThresh5 => u32::from(m(eep, false, NOISE_FLOOR_THRESH_CH)),
        Param::NfThresh2 => u32::from(m(eep, true, NOISE_FLOOR_THRESH_CH)),
        Param::Reg0 => u32::from(eep.reg_domain()),
        Param::OpCap => u32::from(eep.u16_at(24)),
        Param::OpMode => u32::from(eep.op_cap_flags()),
        Param::RfSilent => u32::from(eep.u16_at(20)),
        Param::TxMask => u32::from(eep.tx_mask()),
        Param::RxMask => u32::from(eep.rx_mask()),
        Param::FastClk5g => u32::from(eep.u8_at(FAST_CLK_5G)),
        Param::RxGainType => u32::from(eep.u8_at(RX_GAIN_TYPE)),
        Param::TxGainType => u32::from(eep.u8_at(TX_GAIN_TYPE)),
        Param::OlPwrCtrl => u32::from(minor >= AR5416_EEP_MINOR_VER_19 && eep.u8_at(OPEN_LOOP_PWR_CNTL) != 0),
        Param::DacHpwr5g if minor >= AR5416_EEP_MINOR_VER_20 => u32::from(eep.u8_at(DAC_HI_PWR_MODE_5G)),
        Param::FracN5g if minor >= AR5416_EEP_MINOR_VER_22 => u32::from(eep.u8_at(FRAC_N_5G)),
        Param::PwrTableOffset => {
            if minor >= AR5416_EEP_MINOR_VER_21 {
                u32::from(eep.u8_at(PWR_TABLE_OFFSET))
            } else {
                PWR_TABLE_OFFSET_DB as u32
            }
        }
        Param::AntennaGain2g | Param::AntennaGain5g => {
            let band = param == Param::AntennaGain2g;
            let g = |c: usize| m(eep, band, ANTENNA_GAIN_CH + c);
            u32::from(g(0).max(g(1)).max(g(2)))
        }
        _ => 0,
    }
}

/// `EEP_PWR_TABLE_OFFSET` as the signed byte Linux uses.
fn pwr_table_offset(eep: &Eeprom) -> i8 {
    get(eep, Param::PwrTableOffset) as u8 as i8
}

/// Register offset of a chain (`regChainOffset`: chain 1 and 2 swap when
/// the chainmask is 5).
fn chain_offset(ctx: &ChipCtx, i: u32) -> u32 {
    if (ctx.rxchainmask == 5 || ctx.txchainmask == 5) && i != 0 {
        if i == 1 { 0x2000 } else { 0x1000 }
    } else {
        i * 0x1000
    }
}

/// `ath9k_hw_def_set_board_values` (AR9280 and later).
pub fn set_board_values<H: Hw + ?Sized>(eep: &Eeprom, hw: &mut H, ctx: &ChipCtx, chan: Chan) {
    let g = chan.is_2ghz();
    let txrx_atten_local: u8 = if g { 23 } else { 44 };
    let ant_ctrl_common = eep.u32_at(modal(g) + ANT_CTRL_COMMON);
    hw.write(AR_PHY_SWITCH_COM, ant_ctrl_common & 0xffff);

    for i in 0..3u32 {
        if ctx.srev.is_9280() && i >= 2 {
            break;
        }
        let off = chain_offset(ctx, i);
        let ci = i as usize;
        hw.write(AR_PHY_SWITCH_CHAIN_0 + off, eep.u32_at(modal(g) + ANT_CTRL_CHAIN + 4 * ci));
        let tc4 = hw.read(ar_phy_timing_ctrl4(0) + off);
        hw.write(
            ar_phy_timing_ctrl4(0) + off,
            (tc4 & !(AR_PHY_TIMING_CTRL4_IQCORR_Q_Q_COFF.mask | AR_PHY_TIMING_CTRL4_IQCORR_Q_I_COFF.mask))
                | AR_PHY_TIMING_CTRL4_IQCORR_Q_I_COFF.sm(u32::from(m(eep, g, IQ_CAL_I_CH + ci)))
                | AR_PHY_TIMING_CTRL4_IQCORR_Q_Q_COFF.sm(u32::from(m(eep, g, IQ_CAL_Q_CH + ci))),
        );
        // ath9k_hw_def_set_gain (AR9280 and later)
        let mut atten = txrx_atten_local;
        if eep.minor() >= AR5416_EEP_MINOR_VER_3 {
            atten = m(eep, g, TXRX_ATTEN_CH + ci);
            hw.rmw_field(AR_PHY_GAIN_2GHZ + off, AR_PHY_GAIN_2GHZ_XATTEN1_MARGIN, u32::from(m(eep, g, BSW_MARGIN + ci)));
            hw.rmw_field(AR_PHY_GAIN_2GHZ + off, AR_PHY_GAIN_2GHZ_XATTEN1_DB, u32::from(m(eep, g, BSW_ATTEN + ci)));
            hw.rmw_field(AR_PHY_GAIN_2GHZ + off, AR_PHY_GAIN_2GHZ_XATTEN2_MARGIN, u32::from(m(eep, g, XATTEN2_MARGIN + ci)));
            hw.rmw_field(AR_PHY_GAIN_2GHZ + off, AR_PHY_GAIN_2GHZ_XATTEN2_DB, u32::from(m(eep, g, XATTEN2_DB + ci)));
        }
        hw.rmw_field(AR_PHY_RXGAIN + off, AR9280_PHY_RXGAIN_TXRX_ATTEN, u32::from(atten));
        hw.rmw_field(AR_PHY_RXGAIN + off, AR9280_PHY_RXGAIN_TXRX_MARGIN, u32::from(m(eep, g, RXTX_MARGIN_CH + ci)));
    }

    if g {
        hw.analog_shift_rmw(AR_AN_RF2G1_CH0, AR_AN_RF2G1_CH0_OB, u32::from(m(eep, g, OB)));
        hw.analog_shift_rmw(AR_AN_RF2G1_CH0, AR_AN_RF2G1_CH0_DB, u32::from(m(eep, g, DB)));
        hw.analog_shift_rmw(AR_AN_RF2G1_CH1, AR_AN_RF2G1_CH1_OB, u32::from(m(eep, g, OB_CH1)));
        hw.analog_shift_rmw(AR_AN_RF2G1_CH1, AR_AN_RF2G1_CH1_DB, u32::from(m(eep, g, DB_CH1)));
    } else {
        hw.analog_shift_rmw(AR_AN_RF5G1_CH0, AR_AN_RF5G1_CH0_OB5, u32::from(m(eep, g, OB)));
        hw.analog_shift_rmw(AR_AN_RF5G1_CH0, AR_AN_RF5G1_CH0_DB5, u32::from(m(eep, g, DB)));
        hw.analog_shift_rmw(AR_AN_RF5G1_CH1, AR_AN_RF5G1_CH1_OB5, u32::from(m(eep, g, OB_CH1)));
        hw.analog_shift_rmw(AR_AN_RF5G1_CH1, AR_AN_RF5G1_CH1_DB5, u32::from(m(eep, g, DB_CH1)));
    }
    hw.analog_shift_rmw(AR_AN_TOP2, AR_AN_TOP2_XPABIAS_LVL, u32::from(m(eep, g, XPA_BIAS_LVL)));
    let lna_ctl = m(eep, g, LNA_CTL);
    hw.analog_shift_rmw(AR_AN_TOP2, AR_AN_TOP2_LOCALBIAS, u32::from(lna_ctl & LNA_CTL_LOCAL_BIAS != 0));
    hw.rmw_field(AR_PHY_XPA_CFG, AR_PHY_FORCE_XPA_CFG, u32::from(lna_ctl & LNA_CTL_FORCE_XPA != 0));

    hw.rmw_field(AR_PHY_SETTLING, AR_PHY_SETTLING_SWITCH, u32::from(m(eep, g, SWITCH_SETTLING)));
    hw.rmw_field(AR_PHY_DESIRED_SZ, AR_PHY_DESIRED_SZ_ADC, u32::from(m(eep, g, ADC_DESIRED_SIZE)));
    let xpa_off = u32::from(m(eep, g, TX_END_TO_XPA_OFF));
    let xpa_on = u32::from(m(eep, g, TX_FRAME_TO_XPA_ON));
    hw.write(
        AR_PHY_RF_CTL4,
        AR_PHY_RF_CTL4_TX_END_XPAA_OFF.sm(xpa_off)
            | AR_PHY_RF_CTL4_TX_END_XPAB_OFF.sm(xpa_off)
            | AR_PHY_RF_CTL4_FRAME_XPAA_ON.sm(xpa_on)
            | AR_PHY_RF_CTL4_FRAME_XPAB_ON.sm(xpa_on),
    );
    hw.rmw_field(AR_PHY_RF_CTL3, AR_PHY_TX_END_TO_A2_RX_ON, u32::from(m(eep, g, TX_END_TO_RX_ON)));
    hw.rmw_field(AR_PHY_CCA, AR9280_PHY_CCA_THRESH62, u32::from(m(eep, g, THRESH62)));
    hw.rmw_field(AR_PHY_EXT_CCA0, AR_PHY_EXT_CCA0_THRESH62, u32::from(m(eep, g, THRESH62)));
    if eep.minor() >= AR5416_EEP_MINOR_VER_2 {
        hw.rmw_field(AR_PHY_RF_CTL2, AR_PHY_TX_END_DATA_START, u32::from(m(eep, g, TX_FRAME_TO_DATA_START)));
        hw.rmw_field(AR_PHY_RF_CTL2, AR_PHY_TX_END_PA_ON, u32::from(m(eep, g, TX_FRAME_TO_PA_ON)));
    }
    if eep.minor() >= AR5416_EEP_MINOR_VER_19 {
        hw.rmw_field(AR_PHY_CCK_TX_CTRL, AR_PHY_CCK_TX_CTRL_TX_DAC_SCALE_CCK, u32::from(m(eep, g, MISC_BITS)));
    }
    if ctx.srev.is_9280() && eep.minor() >= AR5416_EEP_MINOR_VER_20 {
        let dac_lp_mode = u32::from(eep.u8_at(DAC_LP_MODE));
        if g {
            hw.rmw_field(AR_AN_TOP1, AR_AN_TOP1_DACIPMODE, dac_lp_mode);
        } else if eep.u8_at(DAC_HI_PWR_MODE_5G) != 0 {
            hw.rmw_field(AR_AN_TOP1, AR_AN_TOP1_DACIPMODE, 0);
        } else {
            hw.rmw_field(AR_AN_TOP1, AR_AN_TOP1_DACIPMODE, dac_lp_mode);
        }
        hw.delay_us(100);
        hw.rmw_field(AR_PHY_FRAME_CTL, AR_PHY_FRAME_CTL_TX_CLIP, u32::from(m(eep, g, MISC_BITS) >> 2));
        hw.rmw_field(AR_PHY_TX_PWRCTRL9, AR_PHY_TX_DESIRED_SCALE_CCK, u32::from(eep.u8_at(DESIRED_SCALE_CCK)));
    }
}

/// `OLC_FOR_AR9280_20_LATER`.
#[must_use]
pub fn open_loop(eep: &Eeprom) -> bool {
    get(eep, Param::OlPwrCtrl) != 0
}

/// `ath9k_get_txgain_index`: (power, PCDAC index into `originalGain`).
fn txgain_index(eep: &Eeprom, ctx: &ChipCtx, chan: Chan, base: usize, piers: &[u8]) -> (u8, u8) {
    let num = piers.iter().position(|&p| p == super::BCHAN_UNUSED).unwrap_or(piers.len());
    let (matched, idx_l, idx_r) = lower_upper_index(freq2fbin(chan.freq, chan.is_2ghz()), &piers[..num]);
    // calDataPerFreqOpLoop: pwrPdg[2][5] at 0, vpdPdg at 10, pcdac at 20.
    let pwr0 = |idx: usize| eep.u8_at(base + idx * PIER_SIZE);
    let pcdac0 = |idx: usize| eep.u8_at(base + idx * PIER_SIZE + 20);
    let (pcdac, pwr) = if matched {
        (pcdac0(idx_l), pwr0(idx_l))
    } else {
        (pcdac0(idx_r), ((u16::from(pwr0(idx_l)) + u16::from(pwr0(idx_r))) / 2) as u8)
    };
    let mut i = 0usize;
    while u32::from(pcdac) > ctx.original_gain[i] && i < 22 - 1 {
        i += 1;
    }
    (pwr, i as u8)
}

/// `ath9k_hw_set_def_power_cal_table`.
fn power_cal_table<H: Hw + ?Sized>(eep: &Eeprom, hw: &mut H, ctx: &ChipCtx, chan: Chan) -> Option<u32> {
    let g = chan.is_2ghz();
    let xpd_mask = m(eep, g, XPD_GAIN);
    let pwr_offset = pwr_table_offset(eep);
    let overlap = if eep.minor() >= AR5416_EEP_MINOR_VER_2 {
        u16::from(m(eep, g, PD_GAIN_OVERLAP))
    } else {
        AR_PHY_TPCRG5_PD_GAIN_OVERLAP.ms(hw.read(AR_PHY_TPCRG5)) as u16
    };
    let (pier_base, piers): (usize, alloc::vec::Vec<u8>) = if g {
        (CAL_PIER_DATA_2G, (0..4).map(|i| eep.u8_at(CAL_FREQ_PIER_2G + i)).collect())
    } else {
        (CAL_PIER_DATA_5G, (0..8).map(|i| eep.u8_at(CAL_FREQ_PIER_5G + i)).collect())
    };
    let piers_per_chain = piers.len();
    let olc = open_loop(eep);
    let mut init_pdadc = None;
    if olc && g {
        // calPierData2G[0] as calDataPerFreqOpLoop: vpdPdg[0][0].
        init_pdadc = Some(u32::from(eep.u8_at(pier_base + 10)));
    }
    let (n, values) = xpd_gains(xpd_mask, 4);
    write_pd_gains(hw, n, &values, true);

    for i in 0..3u32 {
        let off = chain_offset(ctx, i);
        if eep.tx_mask() & (1 << i) == 0 {
            continue;
        }
        let chain_base = pier_base + i as usize * piers_per_chain * PIER_SIZE;
        let (mut boundaries, mut pdadc) = if olc {
            let (tx_power, pcdac_idx) = txgain_index(eep, ctx, chan, chain_base, &piers);
            // ath9k_olc_get_pdadcs
            hw.rmw_field(AR_PHY_TX_PWRCTRL6_0, AR_PHY_TX_PWRCTRL_ERR_EST_MODE, 3);
            hw.rmw_field(AR_PHY_TX_PWRCTRL6_1, AR_PHY_TX_PWRCTRL_ERR_EST_MODE, 3);
            hw.rmw_field(AR_PHY_TX_PWRCTRL7, AR_PHY_TX_PWRCTRL_INIT_TX_GAIN, u32::from(pcdac_idx));
            let offset = usize::from(tx_power / 2);
            let pdadc: [u8; NUM_PDADC_VALUES] = core::array::from_fn(|k| if k < offset { 0 } else { 0xff });
            // The boundaries are not computed in open loop (Linux leaves the
            // array uninitialised; only the fixed TPCRG5 below is written).
            ([0u16; 4], pdadc)
        } else {
            let layout = PierLayout { base: chain_base, stride: PIER_SIZE, vpd_offset: 20, intercepts: 5 };
            gain_boundaries_pdadcs(eep, chan, layout, &piers, overlap, n, false)
        };

        // ath9k_change_gain_boundary_setting
        let mut diff: i16 = 0;
        if i16::from(pwr_offset) != PWR_TABLE_OFFSET_DB {
            diff = (i16::from(pwr_offset) - PWR_TABLE_OFFSET_DB) * 2;
            for b in boundaries.iter_mut().take(n) {
                *b = b.wrapping_sub(diff as u16);
            }
        }
        let limit = MAX_RATE_POWER.wrapping_sub(overlap);
        for b in boundaries.iter_mut().take(n) {
            *b = (*b).min(limit);
        }

        if olc {
            let pd_gain = |f: crate::hw::Field| f.sm(0x38);
            hw.write(
                AR_PHY_TPCRG5 + off,
                AR_PHY_TPCRG5_PD_GAIN_OVERLAP.sm(6)
                    | pd_gain(AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_1)
                    | pd_gain(AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_2)
                    | pd_gain(AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_3)
                    | pd_gain(AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_4),
            );
        } else {
            hw.write(AR_PHY_TPCRG5 + off, tpcrg5(overlap, &boundaries));
        }

        // ath9k_adjust_pdadc_values
        if i16::from(pwr_offset) != PWR_TABLE_OFFSET_DB {
            let d = diff as usize;
            if d < NUM_PDADC_VALUES {
                for k in 0..NUM_PDADC_VALUES - d {
                    pdadc[k] = pdadc[k + d];
                }
                for k in NUM_PDADC_VALUES - d..NUM_PDADC_VALUES {
                    pdadc[k] = pdadc[NUM_PDADC_VALUES - d];
                }
            }
        }
        write_pdadc(hw, off, &pdadc);
    }
    init_pdadc
}

/// `ath9k_hw_def_set_txpower` (HT20, TPC off).
pub fn set_txpower<H: Hw + ?Sized>(
    eep: &Eeprom,
    hw: &mut H,
    ctx: &ChipCtx,
    chan: Chan,
    cfg_ctl: u16,
    antenna_reduction: u16,
    power_limit: u16,
) -> TxPower {
    let g = chan.is_2ghz();
    let mut rates = [0i16; rate_index::SIZE];
    let targets = if g {
        RateTargets {
            cck: target_powers(eep, chan, CAL_TARGET_POWER_CCK, 5, 3, 4),
            ofdm: target_powers(eep, chan, CAL_TARGET_POWER_2G, 5, 4, 4),
            ht20: target_powers(eep, chan, CAL_TARGET_POWER_2G_HT20, 9, 4, 8),
        }
    } else {
        RateTargets {
            cck: super::TargetPower::default(),
            ofdm: target_powers(eep, chan, CAL_TARGET_POWER_5G, 5, 8, 4),
            ht20: target_powers(eep, chan, CAL_TARGET_POWER_5G_HT20, 9, 8, 8),
        }
    };
    let scaled = scaled_power(ctx.txchainmask, power_limit, antenna_reduction);
    power_per_rate_table(eep, chan, &targets, CTL_INDEX, NUM_CTLS, CTL_DATA, 48, 16, NUM_BAND_EDGES, ctx.txchainmask, cfg_ctl, scaled, &mut rates);
    let init_pdadc = power_cal_table(eep, hw, ctx, chan);
    let mut max_power_level = cap_rates(&mut rates);
    // ath9k_hw_update_regulatory_maxpower
    match super::ntxchains(ctx.txchainmask) {
        2 => max_power_level += 6,
        3 => max_power_level += 10,
        _ => {}
    }
    let offset = i16::from(pwr_table_offset(eep));
    for r in &mut rates {
        *r -= offset * 2;
    }
    let cck_delta = if open_loop(eep) { 2 } else { 0 };
    write_rate_powers(hw, &rates, g, cck_delta);
    hw.write(
        AR_PHY_POWER_TX_SUB,
        super::pow_sm(i16::from(m(eep, g, PWR_DECREASE_3CHAIN)), 6) | super::pow_sm(i16::from(m(eep, g, PWR_DECREASE_2CHAIN)), 0),
    );
    hw.write(AR_PHY_POWER_TX_RATE_MAX, u32::from(MAX_RATE_POWER));
    TxPower { max_power_level, init_pdadc }
}
