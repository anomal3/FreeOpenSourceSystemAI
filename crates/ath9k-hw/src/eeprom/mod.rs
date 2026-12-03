//! The calibration EEPROM: reading it through the PCIe window, checking it,
//! and the three AR9002 maps — `4k` (AR9285, `eeprom_4k.c`), `def` (AR9280,
//! `eeprom_def.c`) and `9287` (`eeprom_9287.c`) — with the common helpers of
//! `eeprom.c`.
//!
//! # The image is kept as bytes
//!
//! Linux reads the EEPROM into packed C structs and indexes them; in a few
//! places it reads past an array into the next one (the 4k map asks for four
//! 2.4 GHz OFDM target powers out of three; the 9287 map walks eight CTL band
//! edges out of four; its closed-loop pier data is indexed with the stride
//! of a smaller struct). Those reads are part of what the hardware gets
//! programmed with, so this module keeps the image as bytes and reads every
//! field by its byte offset — the overreads then land exactly where they
//! land in Linux.

pub mod ar9287;
pub mod def;
pub mod map4k;

use alloc::vec::Vec;

use crate::chan::Chan;
use crate::hw::{AH_WAIT_TIMEOUT, Hw, HwExt};
use crate::regs::{AR_EEPROM_STATUS_DATA, AR_EEPROM_STATUS_DATA_BUSY, AR_EEPROM_STATUS_DATA_PROT_ACCESS, AR_EEPROM_STATUS_DATA_VAL, AR5416_EEPROM_OFFSET, AR5416_EEPROM_S};

/// `AR5416_EEPROM_MAGIC` (little-endian host).
pub const AR5416_EEPROM_MAGIC: u16 = 0xa55a;
/// `AR5416_EEPMISC_BIG_ENDIAN`.
pub const AR5416_EEPMISC_BIG_ENDIAN: u8 = 0x01;
/// `AR5416_EEP_VER` (= `AR9287_EEP_VER`).
pub const AR5416_EEP_VER: u16 = 0xe;
/// `AR5416_EEP_NO_BACK_VER`.
pub const AR5416_EEP_NO_BACK_VER: u16 = 0x1;
pub const AR5416_EEP_MINOR_VER_2: u16 = 0x2;
pub const AR5416_EEP_MINOR_VER_3: u16 = 0x3;
pub const AR5416_EEP_MINOR_VER_17: u16 = 0x11;
pub const AR5416_EEP_MINOR_VER_19: u16 = 0x13;
pub const AR5416_EEP_MINOR_VER_20: u16 = 0x14;
pub const AR5416_EEP_MINOR_VER_21: u16 = 0x15;
pub const AR5416_EEP_MINOR_VER_22: u16 = 0x16;
pub const AR9287_EEP_MINOR_VER_2: u16 = 0x2;
pub const AR9287_EEP_MINOR_VER_3: u16 = 0x3;

pub const AR5416_OPFLAGS_11A: u8 = 0x01;
pub const AR5416_OPFLAGS_11G: u8 = 0x02;
pub const AR5416_EEP_TXGAIN_HIGH_POWER: u8 = 1;
pub const AR5416_EEP_RXGAIN_23DB_BACKOFF: u8 = 0;
pub const AR5416_EEP_RXGAIN_13DB_BACKOFF: u8 = 1;

/// `AR5416_BCHAN_UNUSED`.
pub const BCHAN_UNUSED: u8 = 0xff;
/// `MAX_RATE_POWER` (half dB).
pub const MAX_RATE_POWER: u16 = 63;
/// `AR5416_NUM_PDADC_VALUES`.
pub const NUM_PDADC_VALUES: usize = 128;
/// `AR5416_PD_GAINS_IN_MASK`.
pub const PD_GAINS_IN_MASK: usize = 4;
/// `AR5416_MAX_PWR_RANGE_IN_HALF_DB`.
const MAX_PWR_RANGE_IN_HALF_DB: usize = 64;
/// `AR5416_PWR_TABLE_OFFSET_DB`.
pub const PWR_TABLE_OFFSET_DB: i16 = -5;

/// CTL test groups (`eeprom.h`).
pub const SD_NO_CTL: u16 = 0xe0;
pub const CTL_MODE_M: u16 = 0xf;
pub const CTL_11A: u16 = 0;
pub const CTL_11B: u16 = 1;
pub const CTL_11G: u16 = 2;
pub const CTL_2GHT20: u16 = 5;
pub const CTL_5GHT20: u16 = 6;

/// Size of a `cal_target_power_leg` and a `cal_target_power_ht`.
pub const TARGET_LEG_SIZE: usize = 5;
pub const TARGET_HT_SIZE: usize = 9;

/// `enum ar5416_rates`: index into the per-rate power array.
pub mod rate_index {
    pub const R6: usize = 0;
    pub const R9: usize = 1;
    pub const R12: usize = 2;
    pub const R18: usize = 3;
    pub const R24: usize = 4;
    pub const R36: usize = 5;
    pub const R48: usize = 6;
    pub const R54: usize = 7;
    pub const R1L: usize = 8;
    pub const R2L: usize = 9;
    pub const R2S: usize = 10;
    pub const R5_5L: usize = 11;
    pub const R5_5S: usize = 12;
    pub const R11L: usize = 13;
    pub const R11S: usize = 14;
    pub const RXR: usize = 15;
    pub const HT20_0: usize = 16;
    pub const HT40_0: usize = 24;
    pub const DUP_CCK: usize = 32;
    pub const DUP_OFDM: usize = 33;
    pub const EXT_CCK: usize = 34;
    pub const EXT_OFDM: usize = 35;
    /// `Ar5416RateSize`.
    pub const SIZE: usize = 36;
}

/// Which map this chip uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// AR9285 (and AR9271): one chain, 2.4 GHz.
    Map4k,
    /// AR9280 and older: three chains, both bands.
    Def,
    /// AR9287: two chains, 2.4 GHz, open-loop power control.
    Ar9287,
}

impl Kind {
    /// First EEPROM word of the map (`eep_start_loc`).
    #[must_use]
    pub const fn start_word(self) -> u32 {
        match self {
            Self::Map4k => 64,
            Self::Def => 0x100,
            Self::Ar9287 => 128,
        }
    }

    /// `sizeof(struct …) / sizeof(u16)`.
    #[must_use]
    pub const fn size_words(self) -> usize {
        match self {
            Self::Map4k => 376 / 2,
            Self::Def => 3256 / 2,
            Self::Ar9287 => 727 / 2,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Map4k => "4k",
            Self::Def => "def",
            Self::Ar9287 => "9287",
        }
    }
}

/// Why the EEPROM is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EepromError {
    /// The read of this word did not complete (busy or protected).
    ReadTimeout(u32),
    /// Word 0 is not `0xa55a` in either byte order.
    BadMagic(u16),
    /// XOR of `words` words is not `0xffff`.
    BadChecksum { sum: u16, words: usize },
    /// Major version is not 14, or minor below 1.
    BadVersion { major: u16, minor: u16 },
}

impl core::fmt::Display for EepromError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::ReadTimeout(word) => write!(f, "EEPROM read of word {word:#x} timed out"),
            Self::BadMagic(magic) => write!(f, "invalid EEPROM magic {magic:#06x}"),
            Self::BadChecksum { sum, words } => write!(f, "bad EEPROM checksum {sum:#06x} over {words} words"),
            Self::BadVersion { major, minor } => write!(f, "bad EEPROM version {major}.{minor}"),
        }
    }
}

/// `eeprom_param` values the driver asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    NfThresh5,
    NfThresh2,
    Reg0,
    OpCap,
    OpMode,
    RfSilent,
    TxMask,
    RxMask,
    FastClk5g,
    RxGainType,
    OlPwrCtrl,
    TxGainType,
    DacHpwr5g,
    FracN5g,
    PwrTableOffset,
    ModalVer,
    AntDivCtl1,
    TempSenseSlope,
    AntennaGain2g,
    AntennaGain5g,
}

/// A checked EEPROM image.
#[derive(Clone)]
pub struct Eeprom {
    pub kind: Kind,
    /// The map, two bytes per word, low byte first (after the whole-image
    /// byte swap when the magic said so).
    bytes: Vec<u8>,
    /// `AR5416_EEPMISC_BIG_ENDIAN`: multi-byte fields are big-endian.
    big_endian: bool,
    /// The image was byte-swapped word by word (magic `0x5aa5`).
    pub swapped: bool,
}

/// Read one EEPROM word through the PCIe window (`ath_pci_eeprom_read`).
pub fn read_word<H: Hw + ?Sized>(hw: &mut H, word: u32) -> Result<u16, EepromError> {
    let _ = hw.read(AR5416_EEPROM_OFFSET + (word << AR5416_EEPROM_S));
    if !hw.wait(
        AR_EEPROM_STATUS_DATA,
        AR_EEPROM_STATUS_DATA_BUSY | AR_EEPROM_STATUS_DATA_PROT_ACCESS,
        0,
        AH_WAIT_TIMEOUT,
    ) {
        return Err(EepromError::ReadTimeout(word));
    }
    Ok((hw.read(AR_EEPROM_STATUS_DATA) & AR_EEPROM_STATUS_DATA_VAL) as u16)
}

impl Eeprom {
    /// No image yet (every field reads zero): the chip before its EEPROM is
    /// read.
    #[must_use]
    pub fn empty(kind: Kind) -> Self {
        Self { kind, bytes: Vec::new(), big_endian: false, swapped: false }
    }

    /// `ath9k_hw_eeprom_init`: fill and check.
    pub fn read<H: Hw + ?Sized>(hw: &mut H, kind: Kind) -> Result<Self, EepromError> {
        let start = kind.start_word();
        let mut words = Vec::with_capacity(kind.size_words());
        for addr in 0..kind.size_words() as u32 {
            words.push(read_word(hw, start + addr)?);
        }
        let magic = read_word(hw, 0)?;
        Self::from_words(kind, magic, &words)
    }

    /// Check an image read elsewhere (`ath9k_hw_nvram_swap_data`,
    /// `*_check_eeprom`): magic and byte order, checksum, version.
    pub fn from_words(kind: Kind, magic: u16, words: &[u16]) -> Result<Self, EepromError> {
        let swapped = if magic.swap_bytes() == AR5416_EEPROM_MAGIC {
            true
        } else if magic == AR5416_EEPROM_MAGIC {
            false
        } else {
            return Err(EepromError::BadMagic(magic));
        };
        let size = kind.size_words();
        let mut image: Vec<u16> = words.iter().copied().take(size).collect();
        image.resize(size, 0xffff);
        if swapped {
            for w in &mut image {
                *w = w.swap_bytes();
            }
        }
        let mut bytes = Vec::with_capacity(size * 2 + 1);
        for w in &image {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let mut eep = Self { kind, bytes, big_endian: false, swapped };
        eep.big_endian = eep.u8_at(7) & AR5416_EEPMISC_BIG_ENDIAN != 0;

        let length = usize::from(eep.u16_at(0));
        let el = (length / 2).min(size);
        let sum = image[..el].iter().fold(0u16, |acc, w| acc ^ w);
        if sum != 0xffff {
            return Err(EepromError::BadChecksum { sum, words: el });
        }
        let (major, minor) = (eep.major(), eep.minor());
        if major != AR5416_EEP_VER || minor < AR5416_EEP_NO_BACK_VER {
            return Err(EepromError::BadVersion { major, minor });
        }
        Ok(eep)
    }

    /// A byte of the image; past its end — zero.
    #[must_use]
    pub fn u8_at(&self, offset: usize) -> u8 {
        self.bytes.get(offset).copied().unwrap_or(0)
    }

    /// `le16_to_cpu` of a field (big-endian when `eepMisc` says so).
    #[must_use]
    pub fn u16_at(&self, offset: usize) -> u16 {
        let raw = [self.u8_at(offset), self.u8_at(offset + 1)];
        if self.big_endian { u16::from_be_bytes(raw) } else { u16::from_le_bytes(raw) }
    }

    /// `le32_to_cpu` of a field.
    #[must_use]
    pub fn u32_at(&self, offset: usize) -> u32 {
        let raw = [self.u8_at(offset), self.u8_at(offset + 1), self.u8_at(offset + 2), self.u8_at(offset + 3)];
        if self.big_endian { u32::from_be_bytes(raw) } else { u32::from_le_bytes(raw) }
    }

    /// `baseEepHeader.length`.
    #[must_use]
    pub fn length(&self) -> u16 {
        self.u16_at(0)
    }

    #[must_use]
    pub fn checksum(&self) -> u16 {
        self.u16_at(2)
    }

    #[must_use]
    pub fn version(&self) -> u16 {
        self.u16_at(4)
    }

    /// `get_eeprom_ver`.
    #[must_use]
    pub fn major(&self) -> u16 {
        (self.version() & 0xf000) >> 12
    }

    /// `get_eeprom_rev`.
    #[must_use]
    pub fn minor(&self) -> u16 {
        self.version() & 0x0fff
    }

    #[must_use]
    pub fn op_cap_flags(&self) -> u8 {
        self.u8_at(6)
    }

    #[must_use]
    pub fn eep_misc(&self) -> u8 {
        self.u8_at(7)
    }

    /// `regDmn[0]`.
    #[must_use]
    pub fn reg_domain(&self) -> u16 {
        self.u16_at(8)
    }

    /// `macAddr` (bytes in order; Linux reads them as three big-endian
    /// words, which is the same thing).
    #[must_use]
    pub fn mac(&self) -> [u8; 6] {
        core::array::from_fn(|i| self.u8_at(12 + i))
    }

    #[must_use]
    pub fn rx_mask(&self) -> u8 {
        self.u8_at(18)
    }

    #[must_use]
    pub fn tx_mask(&self) -> u8 {
        self.u8_at(19)
    }

    /// The spur channels of the modal header for a band (`get_spur_channel`).
    #[must_use]
    pub fn spurs(&self, is_2ghz: bool) -> [u16; crate::phy::MODAL_SPURS] {
        let base = match self.kind {
            Kind::Map4k => map4k::MODAL + 48,
            Kind::Def => def::modal(is_2ghz) + 84,
            Kind::Ar9287 => ar9287::MODAL + 79,
        };
        core::array::from_fn(|i| self.u16_at(base + i * 4))
    }

    /// `get_eeprom`.
    #[must_use]
    pub fn get(&self, param: Param) -> u32 {
        match self.kind {
            Kind::Map4k => map4k::get(self, param),
            Kind::Def => def::get(self, param),
            Kind::Ar9287 => ar9287::get(self, param),
        }
    }
}

/// What `set_board_values` and `set_txpower` need to know about the chip.
#[derive(Clone, Copy, Debug)]
pub struct ChipCtx {
    pub srev: crate::srev::Srev,
    pub txchainmask: u8,
    pub rxchainmask: u8,
    /// `ATH9K_HW_CAP_ANT_DIV_COMB`.
    pub ant_div_comb: bool,
    /// `originalGain` of `ar9002_olc_init` (AR9280 open-loop power control).
    pub original_gain: [u32; 22],
}

/// What `set_txpower` found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TxPower {
    /// `regulatory->max_power_level`, half dB.
    pub max_power_level: i16,
    /// `ah->initPDADC` (open-loop power control), when set.
    pub init_pdadc: Option<u32>,
}

impl Eeprom {
    /// `set_board_values`.
    pub fn set_board_values<H: Hw + ?Sized>(&self, hw: &mut H, ctx: &ChipCtx, chan: Chan) {
        match self.kind {
            Kind::Map4k => map4k::set_board_values(self, hw, ctx, chan),
            Kind::Def => def::set_board_values(self, hw, ctx, chan),
            Kind::Ar9287 => ar9287::set_board_values(self, hw, ctx, chan),
        }
    }

    /// `set_txpower` with `cfgCtl`, antenna reduction and power limit (half
    /// dB).
    pub fn set_txpower<H: Hw + ?Sized>(&self, hw: &mut H, ctx: &ChipCtx, chan: Chan, cfg_ctl: u16, antenna_reduction: u16, power_limit: u16) -> TxPower {
        match self.kind {
            Kind::Map4k => map4k::set_txpower(self, hw, ctx, chan, cfg_ctl, antenna_reduction, power_limit),
            Kind::Def => def::set_txpower(self, hw, ctx, chan, cfg_ctl, antenna_reduction, power_limit),
            Kind::Ar9287 => ar9287::set_txpower(self, hw, ctx, chan, cfg_ctl, antenna_reduction, power_limit),
        }
    }
}

// ---------------------------------------------------------------------------
// eeprom.c
// ---------------------------------------------------------------------------

/// `FREQ2FBIN`.
#[must_use]
pub const fn freq2fbin(freq: u16, is_2ghz: bool) -> u8 {
    if is_2ghz { freq.wrapping_sub(2300) as u8 } else { (freq.wrapping_sub(4800) / 5) as u8 }
}

/// `ath9k_hw_fbin2freq`.
#[must_use]
pub const fn fbin2freq(fbin: u8, is_2ghz: bool) -> u16 {
    if fbin == BCHAN_UNUSED {
        return fbin as u16;
    }
    if is_2ghz { 2300 + fbin as u16 } else { 4800 + 5 * fbin as u16 }
}

/// `ath9k_hw_interpolate`.
#[must_use]
pub fn interpolate(target: u16, src_left: u16, src_right: u16, target_left: i16, target_right: i16) -> i16 {
    if src_right == src_left {
        target_left
    } else {
        let t = i32::from(target);
        let (l, r) = (i32::from(src_left), i32::from(src_right));
        (((t - l) * i32::from(target_right) + (r - t) * i32::from(target_left)) / (r - l)) as i16
    }
}

/// `ath9k_hw_get_lower_upper_index`: `(exact match, left, right)`.
#[must_use]
pub fn lower_upper_index(target: u8, list: &[u8]) -> (bool, usize, usize) {
    if list.is_empty() {
        return (true, 0, 0);
    }
    if target <= list[0] {
        return (true, 0, 0);
    }
    if target >= list[list.len() - 1] {
        return (true, list.len() - 1, list.len() - 1);
    }
    for i in 0..list.len() - 1 {
        if list[i] == target {
            return (true, i, i);
        }
        if target < list[i + 1] {
            return (false, i, i + 1);
        }
    }
    (false, 0, 0)
}

/// `ath9k_hw_fill_vpd_table`: VPD for each half-dB step from `pwr_min` to
/// `pwr_max` (inclusive, in steps of 2), interpolated between intercepts.
#[must_use]
pub fn fill_vpd_table(pwr_min: u8, pwr_max: u8, pwr_list: &[u8], vpd_list: &[u8]) -> [u8; MAX_PWR_RANGE_IN_HALF_DB] {
    let mut out = [0u8; MAX_PWR_RANGE_IN_HALF_DB];
    let n = pwr_list.len();
    let mut curr_pwr = pwr_min;
    // `i <= (pwrMax - pwrMin) / 2` in int: no steps when max < min.
    let steps = (i32::from(pwr_max) - i32::from(pwr_min)) / 2;
    if steps < 0 {
        return out;
    }
    let get = |list: &[u8], i: usize| list.get(i).copied().unwrap_or(0);
    for slot in out.iter_mut().take(steps as usize + 1) {
        let (_, mut idx_l, mut idx_r) = lower_upper_index(curr_pwr, pwr_list);
        if idx_r < 1 {
            idx_r = 1;
        }
        if n >= 1 && idx_l == n - 1 {
            // Linux sets (u16)(n - 2); with one intercept (AR9287 closed
            // loop) that is past the list — read as zero here.
            idx_l = n.wrapping_sub(2);
        }
        let (pl, pr) = (get(pwr_list, idx_l), get(pwr_list, idx_r));
        let k = if pl == pr {
            u16::from(get(vpd_list, idx_l))
        } else {
            let num = (i32::from(curr_pwr) - i32::from(pl)) * i32::from(get(vpd_list, idx_r))
                + (i32::from(pr) - i32::from(curr_pwr)) * i32::from(get(vpd_list, idx_l));
            (num / (i32::from(pr) - i32::from(pl))) as u16
        };
        *slot = k as u8;
        curr_pwr = curr_pwr.wrapping_add(2);
    }
    out
}

/// `cal_target_power_leg`/`_ht` read out of the image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TargetPower {
    pub b_channel: u8,
    pub t_pow2x: [u8; 8],
}

fn target_at(eep: &Eeprom, base: usize, entry_size: usize, i: usize) -> TargetPower {
    let off = base + i * entry_size;
    let mut t = TargetPower { b_channel: eep.u8_at(off), t_pow2x: [0; 8] };
    for (r, slot) in t.t_pow2x.iter_mut().enumerate().take(entry_size - 1) {
        *slot = eep.u8_at(off + 1 + r);
    }
    t
}

/// `ath9k_hw_get_legacy_target_powers` / `ath9k_hw_get_target_powers` for an
/// HT20 channel (control and synthesizer centres coincide). `entry_size` is
/// 5 for legacy entries, 9 for HT ones.
#[must_use]
pub fn target_powers(eep: &Eeprom, chan: Chan, base: usize, entry_size: usize, num_channels: usize, num_rates: usize) -> TargetPower {
    let is_2ghz = chan.is_2ghz();
    let freq = chan.freq;
    let mut match_index: Option<usize> = None;
    let mut low_index: Option<usize> = None;
    if freq <= fbin2freq(target_at(eep, base, entry_size, 0).b_channel, is_2ghz) {
        match_index = Some(0);
    } else {
        let mut i = 0;
        while i < num_channels && target_at(eep, base, entry_size, i).b_channel != BCHAN_UNUSED {
            let f = fbin2freq(target_at(eep, base, entry_size, i).b_channel, is_2ghz);
            if freq == f {
                match_index = Some(i);
                break;
            } else if freq < f && i > 0 && freq > fbin2freq(target_at(eep, base, entry_size, i - 1).b_channel, is_2ghz) {
                low_index = Some(i - 1);
                break;
            }
            i += 1;
        }
        if match_index.is_none() && low_index.is_none() {
            // `i - 1`: the last entry looked at (Linux would index -1 if
            // the first entry were unused; that cannot pass the first test).
            match_index = Some(i.saturating_sub(1));
        }
    }
    if let Some(m) = match_index {
        target_at(eep, base, entry_size, m)
    } else {
        let low = low_index.unwrap_or(0);
        let a = target_at(eep, base, entry_size, low);
        let b = target_at(eep, base, entry_size, low + 1);
        let clo = fbin2freq(a.b_channel, is_2ghz);
        let chi = fbin2freq(b.b_channel, is_2ghz);
        let mut t = TargetPower { b_channel: 0, t_pow2x: [0; 8] };
        for r in 0..num_rates {
            t.t_pow2x[r] = interpolate(freq, clo, chi, i16::from(a.t_pow2x[r]), i16::from(b.t_pow2x[r])) as u8;
        }
        t
    }
}

/// `ath9k_hw_get_max_edge_power`: the CTL limit (half dB) at `freq` from the
/// band edges at `base` (2 bytes each).
#[must_use]
pub fn max_edge_power(eep: &Eeprom, freq: u16, base: usize, is_2ghz: bool, num_band_edges: usize) -> u16 {
    let mut twice_max_edge_power = MAX_RATE_POWER;
    let edge = |i: usize| (eep.u8_at(base + 2 * i), eep.u8_at(base + 2 * i + 1));
    let mut i = 0;
    while i < num_band_edges && edge(i).0 != BCHAN_UNUSED {
        let (b_channel, ctl) = edge(i);
        if freq == fbin2freq(b_channel, is_2ghz) {
            twice_max_edge_power = u16::from(ctl & 0x3f);
            break;
        } else if i > 0 && freq < fbin2freq(b_channel, is_2ghz) {
            let (prev_channel, prev_ctl) = edge(i - 1);
            if fbin2freq(prev_channel, is_2ghz) < freq && (prev_ctl >> 6) & 0x03 != 0 {
                twice_max_edge_power = u16::from(prev_ctl & 0x3f);
            }
            break;
        }
        i += 1;
    }
    twice_max_edge_power
}

/// `ar5416_get_ntxchains`.
#[must_use]
pub const fn ntxchains(txchainmask: u8) -> u32 {
    ((txchainmask >> 2) & 1) as u32 + ((txchainmask >> 1) & 1) as u32 + (txchainmask & 1) as u32
}

/// `ath9k_hw_get_scaled_power`.
#[must_use]
pub fn scaled_power(txchainmask: u8, power_limit: u16, antenna_reduction: u16) -> u16 {
    let mut reduction = antenna_reduction;
    match ntxchains(txchainmask) {
        2 => reduction += 6,
        3 => reduction += 10,
        _ => {}
    }
    let limit = power_limit.saturating_sub(reduction);
    limit.min(MAX_RATE_POWER)
}

/// Where a map keeps its per-pier PDADC calibration data.
#[derive(Clone, Copy, Debug)]
pub struct PierLayout {
    /// Offset of `calPierData` of this chain.
    pub base: usize,
    /// Bytes from one pier to the next (as Linux indexes them).
    pub stride: usize,
    /// Offset of `vpdPdg` inside a pier.
    pub vpd_offset: usize,
    /// `intercepts` per gain (5, or 1 for AR9287).
    pub intercepts: usize,
}

/// `ath9k_hw_get_gain_boundaries_pdadcs`: the four gain boundaries and the
/// 128-entry PDADC table for a channel.
#[must_use]
pub fn gain_boundaries_pdadcs(
    eep: &Eeprom,
    chan: Chan,
    layout: PierLayout,
    piers: &[u8],
    pd_gain_overlap: u16,
    num_xpd_gains: usize,
    eeprom_4k: bool,
) -> ([u16; PD_GAINS_IN_MASK], [u8; NUM_PDADC_VALUES]) {
    let intercepts = layout.intercepts;
    let pwr = |pier: usize, gain: usize| -> Vec<u8> {
        (0..intercepts).map(|j| eep.u8_at(layout.base + pier * layout.stride + gain * intercepts + j)).collect()
    };
    let vpd = |pier: usize, gain: usize| -> Vec<u8> {
        (0..intercepts).map(|j| eep.u8_at(layout.base + pier * layout.stride + layout.vpd_offset + gain * intercepts + j)).collect()
    };

    let num_piers = piers.iter().position(|&p| p == BCHAN_UNUSED).unwrap_or(piers.len());
    let piers = &piers[..num_piers];
    let fbin = freq2fbin(chan.freq, chan.is_2ghz());
    let (matched, idx_l, idx_r) = lower_upper_index(fbin, piers);

    let gains = num_xpd_gains.min(PD_GAINS_IN_MASK);
    let mut min_pwr_t4 = [0u8; PD_GAINS_IN_MASK];
    let mut max_pwr_t4 = [0u8; PD_GAINS_IN_MASK];
    let mut vpd_table_i = [[0u8; MAX_PWR_RANGE_IN_HALF_DB]; PD_GAINS_IN_MASK];

    for i in 0..gains {
        if matched {
            let p = pwr(idx_l, i);
            let v = vpd(idx_l, i);
            min_pwr_t4[i] = p[0];
            max_pwr_t4[i] = p[intercepts - 1];
            vpd_table_i[i] = fill_vpd_table(min_pwr_t4[i], max_pwr_t4[i], &p, &v);
        } else {
            let (pl, vl) = (pwr(idx_l, i), vpd(idx_l, i));
            let (pr, vr) = (pwr(idx_r, i), vpd(idx_r, i));
            min_pwr_t4[i] = pl[0].max(pr[0]);
            max_pwr_t4[i] = pl[intercepts - 1].min(pr[intercepts - 1]);
            let table_l = fill_vpd_table(min_pwr_t4[i], max_pwr_t4[i], &pl, &vl);
            let table_r = fill_vpd_table(min_pwr_t4[i], max_pwr_t4[i], &pr, &vr);
            let steps = (i32::from(max_pwr_t4[i]) - i32::from(min_pwr_t4[i])) / 2;
            let mut j = 0usize;
            while j as i32 <= steps && j < MAX_PWR_RANGE_IN_HALF_DB {
                vpd_table_i[i][j] = interpolate(
                    u16::from(fbin),
                    u16::from(piers[idx_l]),
                    u16::from(piers[idx_r]),
                    i16::from(table_l[j]),
                    i16::from(table_r[j]),
                ) as u8;
                j += 1;
            }
        }
    }

    let mut boundaries = [0u16; PD_GAINS_IN_MASK];
    let mut pdadc = [0u8; NUM_PDADC_VALUES];
    let mut k: usize = 0;
    let vt = |i: usize, j: i32| -> i16 { i16::from(vpd_table_i[i][(j as usize).min(MAX_PWR_RANGE_IN_HALF_DB - 1)]) };
    let mut i = 0;
    while i < gains {
        if i == gains - 1 {
            boundaries[i] = u16::from(max_pwr_t4[i] / 2);
        } else {
            boundaries[i] = (u16::from(max_pwr_t4[i]) + u16::from(min_pwr_t4[i + 1])) / 4;
        }
        boundaries[i] = boundaries[i].min(MAX_RATE_POWER);

        // AR9280 and later: the curve starts below the first intercept.
        let mut ss: i32 = if i == 0 {
            -i32::from(min_pwr_t4[i] / 2)
        } else {
            i32::from(boundaries[i - 1]) - i32::from(min_pwr_t4[i] / 2) - i32::from(pd_gain_overlap) + 1
        };
        // `ss` is an int16_t in Linux.
        ss = i32::from(ss as i16);
        let mut vpd_step = vt(i, 1) - vt(i, 0);
        if vpd_step < 1 {
            vpd_step = 1;
        }
        while ss < 0 && k < NUM_PDADC_VALUES - 1 {
            let tmp = (i32::from(vt(i, 0)) + ss * i32::from(vpd_step)) as i16;
            pdadc[k] = if tmp < 0 { 0 } else { tmp as u8 };
            k += 1;
            ss += 1;
        }

        let size_curr_vpd_table = u16::from(((i32::from(max_pwr_t4[i]) - i32::from(min_pwr_t4[i])) / 2 + 1) as u8);
        let tgt_index = u16::from(
            (boundaries[i] as u8).wrapping_add(pd_gain_overlap as u8).wrapping_sub(min_pwr_t4[i] / 2),
        );
        let max_index = tgt_index.min(size_curr_vpd_table);
        while ss < i32::from(max_index) && k < NUM_PDADC_VALUES - 1 {
            pdadc[k] = vpd_table_i[i][(ss as usize).min(MAX_PWR_RANGE_IN_HALF_DB - 1)];
            k += 1;
            ss += 1;
        }

        let last = i32::from(size_curr_vpd_table) - 1;
        let mut vpd_step = vt(i, last) - vt(i, last - 1);
        if vpd_step < 1 {
            vpd_step = 1;
        }
        if tgt_index >= max_index {
            while ss <= i32::from(tgt_index) && k < NUM_PDADC_VALUES - 1 {
                let tmp = (i32::from(vt(i, last)) + (ss - i32::from(max_index) + 1) * i32::from(vpd_step)) as i16;
                pdadc[k] = if tmp > 255 { 255 } else { tmp as u8 };
                k += 1;
                ss += 1;
            }
        }
        i += 1;
    }

    let default_boundary = if eeprom_4k { 58 } else if i > 0 { boundaries[i - 1] } else { 0 };
    while i < PD_GAINS_IN_MASK {
        boundaries[i] = default_boundary;
        i += 1;
    }
    while k < NUM_PDADC_VALUES {
        pdadc[k] = if k > 0 { pdadc[k - 1] } else { 0 };
        k += 1;
    }
    (boundaries, pdadc)
}

/// `xpdGain` mask → number of gains and their values (high gain first), as
/// the `set_*_power_cal_table` functions decode it.
#[must_use]
pub fn xpd_gains(xpd_mask: u8, max_gains: usize) -> (usize, [u16; 4]) {
    let mut values = [0u16; 4];
    let mut n = 0;
    for i in 1..=PD_GAINS_IN_MASK {
        if (xpd_mask >> (PD_GAINS_IN_MASK - i)) & 1 != 0 {
            if n >= max_gains {
                break;
            }
            values[n] = (PD_GAINS_IN_MASK - i) as u16;
            n += 1;
        }
    }
    (n, values)
}

/// `ATH9K_POW_SM`.
#[must_use]
pub const fn pow_sm(value: i16, shift: u32) -> u32 {
    ((value as u32) & 0x3f) << shift
}

/// The per-rate power registers common to all maps (OFDM, CCK, HT20):
/// `AR_PHY_POWER_TX_RATE1..6` from the rates array.
pub fn write_rate_powers<H: Hw + ?Sized>(hw: &mut H, rates: &[i16; rate_index::SIZE], cck: bool, cck_delta: i16) {
    use crate::regs::*;
    use rate_index::*;
    hw.write(AR_PHY_POWER_TX_RATE1, pow_sm(rates[R18], 24) | pow_sm(rates[R12], 16) | pow_sm(rates[R9], 8) | pow_sm(rates[R6], 0));
    hw.write(AR_PHY_POWER_TX_RATE2, pow_sm(rates[R54], 24) | pow_sm(rates[R48], 16) | pow_sm(rates[R36], 8) | pow_sm(rates[R24], 0));
    if cck {
        let d = |i: usize| rates[i] - cck_delta;
        hw.write(AR_PHY_POWER_TX_RATE3, pow_sm(d(R2S), 24) | pow_sm(d(R2L), 16) | pow_sm(rates[RXR], 8) | pow_sm(d(R1L), 0));
        hw.write(AR_PHY_POWER_TX_RATE4, pow_sm(d(R11S), 24) | pow_sm(d(R11L), 16) | pow_sm(d(R5_5S), 8) | pow_sm(d(R5_5L), 0));
    }
    hw.write(
        AR_PHY_POWER_TX_RATE5,
        pow_sm(rates[HT20_0 + 3], 24) | pow_sm(rates[HT20_0 + 2], 16) | pow_sm(rates[HT20_0 + 1], 8) | pow_sm(rates[HT20_0], 0),
    );
    hw.write(
        AR_PHY_POWER_TX_RATE6,
        pow_sm(rates[HT20_0 + 7], 24) | pow_sm(rates[HT20_0 + 6], 16) | pow_sm(rates[HT20_0 + 5], 8) | pow_sm(rates[HT20_0 + 4], 0),
    );
}

/// The CTL walk shared by all three maps (`set_*_power_per_rate_table`):
/// for each CTL mode of the band, the lowest of the matching EEPROM band
/// edges and the scaled limit is applied to that mode's target powers.
/// Fills the rates array (HT20 channel).
#[allow(clippy::too_many_arguments)]
pub fn power_per_rate_table(
    eep: &Eeprom,
    chan: Chan,
    targets: &RateTargets,
    ctl_index_base: usize,
    num_ctls: usize,
    ctl_data_base: usize,
    ctl_data_size: usize,
    chain_edges_size: usize,
    num_band_edges: usize,
    txchainmask: u8,
    cfg_ctl: u16,
    scaled_power: u16,
    rates: &mut [i16; rate_index::SIZE],
) {
    use rate_index::*;
    let mut cck = targets.cck;
    let mut ofdm = targets.ofdm;
    let mut ht20 = targets.ht20;
    let modes: &[u16] = if chan.is_2ghz() { &[CTL_11B, CTL_11G, CTL_2GHT20] } else { &[CTL_11A, CTL_5GHT20] };
    let chains = ntxchains(txchainmask).max(1) as usize;
    for &mode in modes {
        let freq = chan.freq;
        let mut twice_max_edge_power = MAX_RATE_POWER;
        let mut i = 0;
        while i < num_ctls && eep.u8_at(ctl_index_base + i) != 0 {
            let index = u16::from(eep.u8_at(ctl_index_base + i));
            let want = (cfg_ctl & !CTL_MODE_M) | (mode & CTL_MODE_M);
            if want == index || want == ((index & CTL_MODE_M) | SD_NO_CTL) {
                let edges = ctl_data_base + i * ctl_data_size + (chains - 1) * chain_edges_size;
                let twice_min_edge_power = max_edge_power(eep, freq, edges, chan.is_2ghz(), num_band_edges);
                if (cfg_ctl & !CTL_MODE_M) == SD_NO_CTL {
                    twice_max_edge_power = twice_max_edge_power.min(twice_min_edge_power);
                } else {
                    twice_max_edge_power = twice_min_edge_power;
                    break;
                }
            }
            i += 1;
        }
        let min_ctl_power = twice_max_edge_power.min(scaled_power) as u8;
        match mode {
            CTL_11B => cck.t_pow2x.iter_mut().take(4).for_each(|p| *p = (*p).min(min_ctl_power)),
            CTL_11A | CTL_11G => ofdm.t_pow2x.iter_mut().take(4).for_each(|p| *p = (*p).min(min_ctl_power)),
            CTL_5GHT20 | CTL_2GHT20 => ht20.t_pow2x.iter_mut().for_each(|p| *p = (*p).min(min_ctl_power)),
            _ => {}
        }
    }
    let o = |i: usize| i16::from(ofdm.t_pow2x[i]);
    rates[R6] = o(0);
    rates[R9] = o(0);
    rates[R12] = o(0);
    rates[R18] = o(0);
    rates[R24] = o(0);
    rates[R36] = o(1);
    rates[R48] = o(2);
    rates[R54] = o(3);
    rates[RXR] = o(0);
    for i in 0..8 {
        rates[HT20_0 + i] = i16::from(ht20.t_pow2x[i]);
    }
    if chan.is_2ghz() {
        let c = |i: usize| i16::from(cck.t_pow2x[i]);
        rates[R1L] = c(0);
        rates[R2S] = c(1);
        rates[R2L] = c(1);
        rates[R5_5S] = c(2);
        rates[R5_5L] = c(2);
        rates[R11S] = c(3);
        rates[R11L] = c(3);
    }
}

/// The target powers of a channel, before the CTLs.
#[derive(Clone, Copy, Debug, Default)]
pub struct RateTargets {
    pub cck: TargetPower,
    pub ofdm: TargetPower,
    pub ht20: TargetPower,
}

/// Cap the rates array at `MAX_RATE_POWER` and return the highest
/// (`regulatory->max_power_level`).
pub fn cap_rates(rates: &mut [i16; rate_index::SIZE]) -> i16 {
    let mut max = 0;
    for r in rates.iter_mut() {
        if *r > MAX_RATE_POWER as i16 {
            *r = MAX_RATE_POWER as i16;
        }
        if *r > max {
            max = *r;
        }
    }
    max
}

/// Write a 128-byte PDADC table to the chain's registers
/// (`AR_PHY_BASE + (672 << 2)`, 32 words little-endian).
pub fn write_pdadc<H: Hw + ?Sized>(hw: &mut H, chain_offset: u32, pdadc: &[u8; NUM_PDADC_VALUES]) {
    let mut reg = crate::regs::AR_PHY_BASE + (672 << 2) + chain_offset;
    for j in 0..32 {
        let value = u32::from_le_bytes([pdadc[4 * j], pdadc[4 * j + 1], pdadc[4 * j + 2], pdadc[4 * j + 3]]);
        hw.write(reg, value);
        reg += 4;
    }
}

/// Write `AR_PHY_TPCRG1`'s gain count and values.
pub fn write_pd_gains<H: Hw + ?Sized>(hw: &mut H, n: usize, values: &[u16; 4], third: bool) {
    use crate::regs::*;
    hw.rmw_field(AR_PHY_TPCRG1, AR_PHY_TPCRG1_NUM_PD_GAIN, (n as u32).wrapping_sub(1) & 0x3);
    hw.rmw_field(AR_PHY_TPCRG1, AR_PHY_TPCRG1_PD_GAIN_1, u32::from(values[0]));
    hw.rmw_field(AR_PHY_TPCRG1, AR_PHY_TPCRG1_PD_GAIN_2, u32::from(values[1]));
    hw.rmw_field(AR_PHY_TPCRG1, AR_PHY_TPCRG1_PD_GAIN_3, if third { u32::from(values[2]) } else { 0 });
}

/// The TPCRG5 word: overlap and four gain boundaries.
#[must_use]
pub fn tpcrg5(overlap: u16, boundaries: &[u16; 4]) -> u32 {
    use crate::regs::*;
    AR_PHY_TPCRG5_PD_GAIN_OVERLAP.sm(u32::from(overlap))
        | AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_1.sm(u32::from(boundaries[0]))
        | AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_2.sm(u32::from(boundaries[1]))
        | AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_3.sm(u32::from(boundaries[2]))
        | AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_4.sm(u32::from(boundaries[3]))
}
