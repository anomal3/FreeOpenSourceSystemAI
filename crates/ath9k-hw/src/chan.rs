//! A channel as the hardware sees it, and the numbers that follow from its
//! frequency alone: synthesizer word (`ar9002_hw_set_channel`), PLL
//! (`ar9002_hw_compute_pll_control`), MAC clock (`ath9k_hw_set_clockrate`),
//! initvals column (`modesIndex`).
//!
//! Every channel is HT20: the baseband always runs with HT enabled
//! (`ar5008_hw_set_channel_regs` sets `AR_PHY_FC_HT_EN` for every channel),
//! receives legacy and HT20 frames alike, and the HT20-only calibrations
//! (AR9285 parallel carrier-leak cal) apply. HT40 is not used.

/// `CHANSEL_DIV`.
const CHANSEL_DIV: u32 = 15;

/// A 20 MHz channel by its centre frequency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chan {
    pub freq: u16,
}

impl Chan {
    #[must_use]
    pub const fn new(freq: u16) -> Self {
        Self { freq }
    }

    /// `IS_CHAN_2GHZ`.
    #[must_use]
    pub const fn is_2ghz(self) -> bool {
        self.freq < 4000
    }

    #[must_use]
    pub const fn is_5ghz(self) -> bool {
        !self.is_2ghz()
    }

    /// IEEE channel number (for the log).
    #[must_use]
    pub const fn number(self) -> u16 {
        if self.freq == 2484 {
            14
        } else if self.freq < 4000 {
            (self.freq - 2407) / 5
        } else {
            (self.freq - 5000) / 5
        }
    }

    /// `modesIndex` of `ar5008_hw_process_ini`: column of the "modes"
    /// initvals (HT20 always).
    #[must_use]
    pub const fn modes_index(self) -> usize {
        if self.is_5ghz() { 1 } else { 4 }
    }
}

/// `CHANSEL_2G`.
#[must_use]
pub const fn chansel_2g(freq: u32) -> u32 {
    (freq * 0x10000) / CHANSEL_DIV
}

/// `CHANSEL_5G`.
#[must_use]
pub const fn chansel_5g(freq: u32) -> u32 {
    (freq * 0x8000) / CHANSEL_DIV
}

/// What `ar9002_hw_set_channel` writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Synth {
    /// Bits 0..29 of `AR_PHY_SYNTH_CONTROL` (bits 30..31 are kept from the
    /// register).
    pub control: u32,
    /// `AR_AN_SYNTH9_REFDIVA` must be set to 1 (fractional 5 GHz mode).
    pub refdiva_one: bool,
}

/// Synthesizer word for a channel. `frac_n_5g` is `EEP_FRAC_N_5G` (0 — use
/// integer mode where the channel allows it).
#[must_use]
pub fn synth(chan: Chan, frac_n_5g: u32) -> Synth {
    let freq = u32::from(chan.freq);
    let (b_mode, frac_mode, mut a_mode_ref_sel, mut channel_sel);
    let mut refdiva_one = false;
    if freq < 4800 {
        // 2 GHz, fractional mode.
        b_mode = 1;
        frac_mode = 1;
        a_mode_ref_sel = 0;
        channel_sel = chansel_2g(freq);
    } else {
        b_mode = 0;
        let mut frac = 0;
        a_mode_ref_sel = 0;
        channel_sel = 0;
        let mut integer = false;
        if frac_n_5g == 0 {
            if freq % 20 == 0 {
                a_mode_ref_sel = 3;
            } else if freq % 10 == 0 {
                a_mode_ref_sel = 2;
            }
            integer = a_mode_ref_sel != 0;
        }
        if !integer {
            // 5 MHz-spaced channels: 2 GHz-style fractional mode, RefDivA 1.
            a_mode_ref_sel = 0;
            frac = 1;
            refdiva_one = true;
            channel_sel = chansel_5g(freq);
        }
        if frac == 0 {
            let ref_div_a: u32 = 24;
            let ndiv = (freq * (ref_div_a >> a_mode_ref_sel)) / 60;
            let sel = ndiv & 0x1ff;
            let channel_frac = (ndiv & 0xffff_fe00) * 2;
            channel_sel = (sel << 17) | channel_frac;
        }
        frac_mode = frac;
    }
    Synth { control: (b_mode << 29) | (frac_mode << 28) | (a_mode_ref_sel << 26) | channel_sel, refdiva_one }
}

/// `ar9002_hw_compute_pll_control` (no half/quarter rate). `chan` `None` —
/// the PLL of a chip coming out of sleep (2 GHz settings).
#[must_use]
pub fn pll_control(chan: Option<Chan>, ar9280_20: bool, fast_clock: bool) -> u32 {
    let mut ref_div = 5;
    let mut pll_div = 0x2c;
    if chan.is_some_and(Chan::is_5ghz) && !fast_clock {
        if ar9280_20 {
            ref_div = 10;
            pll_div = 0x50;
        } else {
            pll_div = 0x28;
        }
    }
    crate::regs::AR_RTC_9160_PLL_REFDIV.sm(ref_div) | crate::regs::AR_RTC_9160_PLL_DIV.sm(pll_div)
}

/// `ath9k_hw_set_clockrate`: MAC clock in MHz for a channel (HT20).
#[must_use]
pub const fn clockrate(chan: Chan, ar9287_13: bool, fast_clock: bool) -> u32 {
    if ar9287_13 {
        117
    } else if chan.is_2ghz() || fast_clock {
        44
    } else {
        40
    }
}
