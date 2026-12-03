//! Rates: the hardware codes of ath9k (`common-init.c` `ath9k_legacy_rates`,
//! MCS as `0x80 | index`), frame air time (`ath9k_hw_computetxtime`,
//! `ath_pkt_duration`) and a small multi-rate retry rate control.
//!
//! The rate control is not minstrel: it keeps one "current" rate in an
//! ascending list, offers the hardware a four-step series below it, steps
//! up after a run of first-try successes and down after failures. That is
//! enough to keep a laptop on the best rate its distance allows without
//! sampling machinery.

use crate::desc::{FCS_LEN, RateSeries};

/// A legacy rate: 500 kbit/s units, hardware code, CCK or OFDM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Legacy {
    pub rate_500k: u8,
    pub code: u8,
    pub cck: bool,
}

/// `ath9k_legacy_rates` (long preamble codes; short = `code | 0x04` for CCK
/// rates above 1 Mbit/s).
pub const LEGACY: [Legacy; 12] = [
    Legacy { rate_500k: 2, code: 0x1b, cck: true },
    Legacy { rate_500k: 4, code: 0x1a, cck: true },
    Legacy { rate_500k: 11, code: 0x19, cck: true },
    Legacy { rate_500k: 22, code: 0x18, cck: true },
    Legacy { rate_500k: 12, code: 0x0b, cck: false },
    Legacy { rate_500k: 18, code: 0x0f, cck: false },
    Legacy { rate_500k: 24, code: 0x0a, cck: false },
    Legacy { rate_500k: 36, code: 0x0e, cck: false },
    Legacy { rate_500k: 48, code: 0x09, cck: false },
    Legacy { rate_500k: 72, code: 0x0d, cck: false },
    Legacy { rate_500k: 96, code: 0x08, cck: false },
    Legacy { rate_500k: 108, code: 0x0c, cck: false },
];

/// The legacy entry of a rate in 500 kbit/s units.
#[must_use]
pub fn legacy(rate_500k: u8) -> Option<Legacy> {
    LEGACY.iter().copied().find(|r| r.rate_500k == rate_500k)
}

/// The legacy entry of a hardware code (long or short preamble).
#[must_use]
pub fn legacy_by_code(code: u8) -> Option<Legacy> {
    LEGACY.iter().copied().find(|r| r.code == code || (r.cck && r.rate_500k > 2 && r.code | 0x04 == code))
}

/// Hardware code of an HT MCS.
#[must_use]
pub const fn mcs_code(mcs: u8) -> u8 {
    0x80 | mcs
}

/// Rate in 100 kbit/s of a received/transmitted hardware code (HT20, long
/// GI for MCS), for the log.
#[must_use]
pub fn kbps_of(code: u8) -> u32 {
    if code & 0x80 != 0 {
        let mcs = u32::from(code & 0x7f);
        let streams = mcs / 8 + 1;
        // Mbit/s × 10 of MCS 0..7 at HT20, long GI.
        const BASE: [u32; 8] = [65, 130, 195, 260, 390, 520, 585, 650];
        BASE[(mcs % 8) as usize] * streams * 100
    } else {
        legacy_by_code(code).map_or(0, |r| u32::from(r.rate_500k) * 500)
    }
}

// ath9k_hw_computetxtime
const CCK_SIFS_TIME: u32 = 10;
const CCK_PREAMBLE_BITS: u32 = 144;
const CCK_PLCP_BITS: u32 = 48;
const OFDM_SIFS_TIME: u32 = 16;
const OFDM_PREAMBLE_TIME: u32 = 20;
const OFDM_PLCP_BITS: u32 = 22;
const OFDM_SYMBOL_TIME: u32 = 4;

/// `ath9k_hw_computetxtime` (full rate): air time of `len` bytes, µs.
#[must_use]
pub fn legacy_tx_time(rate: Legacy, len: u32, short_preamble: bool) -> u32 {
    let kbps = u32::from(rate.rate_500k) * 500;
    if rate.cck {
        let mut phy_time = CCK_PREAMBLE_BITS + CCK_PLCP_BITS;
        if short_preamble {
            phy_time >>= 1;
        }
        CCK_SIFS_TIME + phy_time + (len * 8 * 1000) / kbps
    } else {
        let bits_per_symbol = (kbps * OFDM_SYMBOL_TIME) / 1000;
        let bits = OFDM_PLCP_BITS + (len << 3);
        let symbols = bits.div_ceil(bits_per_symbol);
        OFDM_SIFS_TIME + OFDM_PREAMBLE_TIME + symbols * OFDM_SYMBOL_TIME
    }
}

/// `bits_per_symbol` of xmit.c, 20 MHz column.
const BITS_PER_SYMBOL_HT20: [u32; 8] = [26, 52, 78, 104, 156, 208, 234, 260];

/// `ath_pkt_duration` (HT20, long GI): µs.
#[must_use]
pub fn ht_duration(mcs: u8, len: u32) -> u32 {
    let streams = u32::from((mcs & 0x78) >> 3) + 1;
    let bits = (len << 3) + OFDM_PLCP_BITS;
    let symbits = BITS_PER_SYMBOL_HT20[usize::from(mcs % 8)] * streams;
    let symbols = bits.div_ceil(symbits);
    // L_STF + L_LTF + L_SIG + HT_SIG + HT_STF + HT_LTF(streams)
    (symbols << 2) + 8 + 8 + 4 + 8 + 4 + 4 * streams
}

/// A transmit rate candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxRate {
    Legacy(Legacy),
    Mcs(u8),
}

impl TxRate {
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Legacy(r) => r.code,
            Self::Mcs(m) => mcs_code(m),
        }
    }

    /// Air time of a frame of `len` bytes (FCS included), µs.
    #[must_use]
    pub fn duration(self, len: u32) -> u32 {
        match self {
            Self::Legacy(r) => legacy_tx_time(r, len, false),
            Self::Mcs(m) => ht_duration(m, len),
        }
    }

    /// Throughput order (kbit/s).
    #[must_use]
    pub fn kbps(self) -> u32 {
        kbps_of(self.code())
    }
}

/// The lowest mandatory rate of a band: 1 Mbit/s CCK at 2.4 GHz, 6 Mbit/s
/// OFDM at 5 GHz — management frames and group frames go at it.
#[must_use]
pub fn lowest(is_2ghz: bool) -> TxRate {
    TxRate::Legacy(LEGACY[if is_2ghz { 0 } else { 4 }])
}

/// One series entry for a rate and a frame length.
#[must_use]
pub fn series(rate: TxRate, tries: u8, len: usize, chains: u8) -> RateSeries {
    RateSeries { tries, rate: rate.code(), pkt_duration: rate.duration((len + FCS_LEN) as u32).min(0x7fff) as u16, chain_sel: chains, flags: 0 }
}

/// Successful first tries before stepping up a rate.
const UP_AFTER: u32 = 10;
/// Frames between attempts to go up after a step down.
const PROBE_AFTER: u32 = 30;

/// Rate control state of a link.
#[derive(Clone, Debug)]
pub struct RateCtl {
    rates: alloc::vec::Vec<TxRate>,
    cur: usize,
    ok_run: u32,
    fail_run: u32,
    since_change: u32,
    pub attempts: u64,
    pub failures: u64,
}

impl RateCtl {
    /// Rates for a link: HT MCS 0..`max_mcs` when the association is HT,
    /// otherwise the band's legacy rates (2.4 GHz: CCK and OFDM by speed).
    #[must_use]
    pub fn new(is_2ghz: bool, ht: bool, max_mcs: u8) -> Self {
        let mut rates = alloc::vec::Vec::new();
        if ht {
            for m in 0..=max_mcs {
                rates.push(TxRate::Mcs(m));
            }
        } else {
            for r in LEGACY {
                if is_2ghz || !r.cck {
                    rates.push(TxRate::Legacy(r));
                }
            }
            rates.sort_by_key(|r| r.kbps());
        }
        // Start in the middle: 24 Mbit/s or MCS 3 — fast enough to matter,
        // robust enough to be heard.
        let start = rates.iter().position(|r| r.kbps() >= 24_000).unwrap_or(0).min(rates.len().saturating_sub(1));
        Self { rates, cur: start, ok_run: 0, fail_run: 0, since_change: 0, attempts: 0, failures: 0 }
    }

    /// The rate frames start at now.
    #[must_use]
    pub fn current(&self) -> TxRate {
        self.rates[self.cur]
    }

    /// The four-step retry series for a data frame of `len` bytes: the
    /// current rate twice, the next two lower twice each, the lowest one
    /// four times (on HT links the lowest legacy-compatible fallback is
    /// MCS 0).
    #[must_use]
    pub fn series(&self, len: usize, chains: u8) -> [RateSeries; 4] {
        let at = |i: usize| self.rates[i];
        let c = self.cur;
        [
            series(at(c), 2, len, chains),
            series(at(c.saturating_sub(1)), 2, len, chains),
            series(at(c.saturating_sub(2)), 2, len, chains),
            series(at(0), 4, len, chains),
        ]
    }

    /// Learn from a transmit status.
    pub fn report(&mut self, acked: bool, final_index: u8, long_retries: u8) {
        self.attempts += 1;
        self.since_change += 1;
        if acked && final_index == 0 && long_retries == 0 {
            self.ok_run += 1;
            self.fail_run = 0;
            let threshold = if self.since_change < PROBE_AFTER { UP_AFTER * 2 } else { UP_AFTER };
            if self.ok_run >= threshold && self.cur + 1 < self.rates.len() {
                self.cur += 1;
                self.ok_run = 0;
                self.since_change = 0;
            }
        } else {
            if !acked {
                self.failures += 1;
            }
            self.ok_run = 0;
            self.fail_run += 1;
            // Gone to a lower series entry, or failed outright twice: step
            // down to where the frame got through.
            if (acked && final_index > 0) || self.fail_run >= 2 {
                let down = if acked { usize::from(final_index).min(2) } else { 1 };
                self.cur = self.cur.saturating_sub(down.max(1));
                self.fail_run = 0;
                self.since_change = 0;
            }
        }
    }
}
