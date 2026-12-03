//! The chip: attach (`ath9k_hw_init`) and reset (`ath9k_hw_reset`) of the
//! AR9002 family, with the DMA/queue/filter helpers the driver needs around
//! them (`mac.c`, `recv.c`).
//!
//! Every reset is a full one (no fast channel change): the station tunes
//! rarely enough — a scan dwell, a join — that the ~15 ms of a full reset
//! cost nothing, and it is the path Linux uses for every first reset and
//! every AR9280 PCI channel change.

use crate::calib::CalState;
use crate::chan::{self, Chan};
use crate::eeprom::{self, ChipCtx, Eeprom, EepromError, Kind, Param};
use crate::hw::{AH_WAIT_TIMEOUT, Hw, HwExt};
use crate::ids::Family;
use crate::initvals::*;
use crate::regs::*;
use crate::srev::Srev;

/// `MAX_TX_FIFO_THRESHOLD`.
const MAX_TX_FIFO_THRESHOLD: u32 = (4096 / 64) - 1;
/// `POWER_UP_TIME`, µs.
const POWER_UP_TIME: u32 = 10_000;
/// `RTC_PLL_SETTLE_DELAY`, µs.
const RTC_PLL_SETTLE_DELAY: u32 = 100;
/// `BASE_ACTIVATE_DELAY`, µs.
const BASE_ACTIVATE_DELAY: u32 = 100;
/// Regulatory cap of every channel: 20 dBm, in half dB.
pub const POWER_LIMIT_HALF_DB: u16 = 40;
/// The data queue (`ATH_TXQ_AC_BE`): hardware QCU/DCU 1.
pub const DATA_QUEUE: u32 = 1;

/// Why the chip could not be attached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InitError {
    /// `AR_SREV` reads all ones: the card does not answer on the bus.
    NoResponse,
    /// A chip this crate recognises and does not drive.
    Unsupported { name: &'static str, version: u32, revision: u32, family: Option<Family> },
    /// A reset or wake-up step timed out.
    Reset(&'static str),
    /// The register read-back test failed (`ath9k_hw_chip_test`).
    ChipTest { reg: u32, wrote: u32, read: u32 },
    /// `ar9002_hw_rf_claim`: unknown radio.
    Radio(u32),
    Eeprom(EepromError),
    /// The EEPROM enables neither band.
    NoBands,
}

impl core::fmt::Display for InitError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoResponse => f.write_str("the card answers all ones (SREV)"),
            Self::Unsupported { name, version, revision, family: Some(Family::Ar9003) } => {
                write!(f, "{name} (MAC {version:#x} rev {revision}) is AR9380 family: not supported yet")
            }
            Self::Unsupported { name, version, revision, .. } => {
                write!(f, "{name} (MAC {version:#x} rev {revision}) is not supported by this driver")
            }
            Self::Reset(what) => write!(f, "reset failed: {what}"),
            Self::ChipTest { reg, wrote, read } => {
                write!(f, "register test failed at {reg:#06x}: wrote {wrote:#010x}, read {read:#010x}")
            }
            Self::Radio(rev) => write!(f, "radio revision {rev:#04x} not supported"),
            Self::Eeprom(err) => write!(f, "{err}"),
            Self::NoBands => f.write_str("the EEPROM enables neither 2.4 nor 5 GHz"),
        }
    }
}

/// The initvals a chip uses, with their Linux names for the log.
#[derive(Clone, Copy, Debug)]
pub struct Ini {
    pub modes: &'static [[u32; 5]],
    pub modes_name: &'static str,
    pub common: &'static [[u32; 2]],
    pub common_name: &'static str,
    pub tx_gain: Option<(&'static [[u32; 5]], &'static str)>,
    pub rx_gain: Option<(&'static [[u32; 5]], &'static str)>,
    pub fast_clock: Option<&'static [[u32; 3]]>,
    pub pcie_serdes: &'static [[u32; 2]],
    pub cck_fir_normal: Option<&'static [[u32; 2]]>,
    pub cck_fir_japan: Option<&'static [[u32; 2]]>,
}

/// `ar9002_hw_init_mode_regs`.
#[must_use]
pub fn mode_regs(srev: &Srev) -> Ini {
    let mut ini = Ini {
        modes: &AR9280_MODES_9280_2,
        modes_name: "ar9280Modes_9280_2",
        common: &AR9280_COMMON_9280_2,
        common_name: "ar9280Common_9280_2",
        tx_gain: None,
        rx_gain: None,
        fast_clock: None,
        pcie_serdes: &AR9280_PCIE_PHY_CLKREQ_ALWAYS_ON_L1_9280,
        cck_fir_normal: None,
        cck_fir_japan: None,
    };
    if srev.is_9287_11_or_later() {
        ini.modes = &AR9287_MODES_9287_1_1;
        ini.modes_name = "ar9287Modes_9287_1_1";
        ini.common = &AR9287_COMMON_9287_1_1;
        ini.common_name = "ar9287Common_9287_1_1";
        ini.cck_fir_normal = Some(&AR9287_COMMON_NORMAL_CCK_FIR_COEFF_9287_1_1);
        ini.cck_fir_japan = Some(&AR9287_COMMON_JAPAN_2484_CCK_FIR_COEFF_9287_1_1);
    } else if srev.is_9285_12_or_later() {
        ini.modes = &AR9285_MODES_9285_1_2;
        ini.modes_name = "ar9285Modes_9285_1_2";
        ini.common = &AR9285_COMMON_9285_1_2;
        ini.common_name = "ar9285Common_9285_1_2";
    } else {
        ini.fast_clock = Some(&AR9280_MODES_FAST_CLOCK_9280_2);
    }
    ini
}

/// `ar9002_hw_init_mode_gain_regs`: tx/rx gain tables chosen by the EEPROM.
/// `xe20` is `AR_SREV_9285E_20` (read from `AR_AN_SYNTH9`).
pub fn mode_gain_regs(ini: &mut Ini, srev: &Srev, eep: &Eeprom, xe20: bool) {
    let txgain_type = eep.get(Param::TxGainType) as u8;
    let high_power = txgain_type == eeprom::AR5416_EEP_TXGAIN_HIGH_POWER;
    if srev.is_9287_11_or_later() {
        ini.rx_gain = Some((&AR9287_MODES_RX_GAIN_9287_1_1, "ar9287Modes_rx_gain_9287_1_1"));
        ini.tx_gain = Some((&AR9287_MODES_TX_GAIN_9287_1_1, "ar9287Modes_tx_gain_9287_1_1"));
    } else if srev.is_9280() {
        let rx: (&'static [[u32; 5]], &'static str) = if eep.minor() >= eeprom::AR5416_EEP_MINOR_VER_17 {
            match eep.get(Param::RxGainType) as u8 {
                eeprom::AR5416_EEP_RXGAIN_13DB_BACKOFF => {
                    (&AR9280_MODES_BACKOFF_13DB_RXGAIN_9280_2, "ar9280Modes_backoff_13db_rxgain_9280_2")
                }
                eeprom::AR5416_EEP_RXGAIN_23DB_BACKOFF => {
                    (&AR9280_MODES_BACKOFF_23DB_RXGAIN_9280_2, "ar9280Modes_backoff_23db_rxgain_9280_2")
                }
                _ => (&AR9280_MODES_ORIGINAL_RXGAIN_9280_2, "ar9280Modes_original_rxgain_9280_2"),
            }
        } else {
            (&AR9280_MODES_ORIGINAL_RXGAIN_9280_2, "ar9280Modes_original_rxgain_9280_2")
        };
        ini.rx_gain = Some(rx);
        ini.tx_gain = Some(if eep.minor() >= eeprom::AR5416_EEP_MINOR_VER_19 && high_power {
            (&AR9280_MODES_HIGH_POWER_TX_GAIN_9280_2, "ar9280Modes_high_power_tx_gain_9280_2")
        } else {
            (&AR9280_MODES_ORIGINAL_TX_GAIN_9280_2, "ar9280Modes_original_tx_gain_9280_2")
        });
    } else if srev.is_9285_12_or_later() {
        ini.tx_gain = Some(match (high_power, xe20) {
            (true, true) => (&AR9285_MODES_XE2_0_HIGH_POWER, "ar9285Modes_XE2_0_high_power"),
            (true, false) => (&AR9285_MODES_HIGH_POWER_TX_GAIN_9285_1_2, "ar9285Modes_high_power_tx_gain_9285_1_2"),
            (false, true) => (&AR9285_MODES_XE2_0_NORMAL_POWER, "ar9285Modes_XE2_0_normal_power"),
            (false, false) => (&AR9285_MODES_ORIGINAL_TX_GAIN_9285_1_2, "ar9285Modes_original_tx_gain_9285_1_2"),
        });
    }
}

/// The EEPROM map of a MAC (`ath9k_hw_eeprom_init`).
#[must_use]
pub const fn eeprom_kind(srev: &Srev) -> Kind {
    if srev.is_9287() {
        Kind::Ar9287
    } else if srev.is_9285() || srev.is_9271() {
        Kind::Map4k
    } else {
        Kind::Def
    }
}

/// An attached AR9002 chip.
pub struct Chip {
    pub srev: Srev,
    pub device_id: u16,
    /// `AR_PHY_CHIP_ID`.
    pub phy_rev: u32,
    /// `analog5GhzRev`.
    pub radio_rev: u32,
    pub eep: Eeprom,
    /// `AR_SREV_9285E_20`: the AR9285E 2.0 (XE) variant.
    pub xe20: bool,
    pub ini: Ini,
    pub txchainmask: u8,
    pub rxchainmask: u8,
    pub band_2ghz: bool,
    pub band_5ghz: bool,
    /// 802.11n (not the AR2427).
    pub ht: bool,
    /// `ATH9K_HW_CAP_SGI_20` (AR9287 only in this family).
    pub sgi20: bool,
    /// `ATH9K_HW_CAP_FASTCLOCK` (AR9280: 44 MHz at 5 GHz).
    pub fast_clock: bool,
    pub ant_div_comb: bool,
    pub mac: [u8; 6],
    /// The MAC address came from the EEPROM (not made up).
    pub mac_from_eeprom: bool,
    pub bssid: [u8; 6],
    pub aid: u16,
    pub curchan: Option<Chan>,
    pub clockrate: u32,
    pub regdomain: u16,
    /// `ah->noise`: the noise floor that RSSI is relative to, dBm.
    pub noise: i16,
    /// `regulatory->max_power_level` after the last reset, half dB.
    pub max_power_level: i16,
    /// ASPM is enabled on the link (PCIe power save programmed).
    pub aspm: bool,
    /// The AR9220 PCI fix-up of `AR_AN_TOP2`.
    pub need_an_top2_fixup: bool,
    pub(crate) tx_trig_level: u32,
    pub(crate) max_txtrig_level: u32,
    sta_id1_defaults: u32,
    misc_mode: u32,
    reset_power_on: bool,
    chip_fullsleep: bool,
    awake: bool,
    pub(crate) cal: CalState,
    pub(crate) original_gain: [u32; 22],
    pub(crate) pdadc_delta: i32,
    pub(crate) init_pdadc: u32,
}

/// `DO_DELAY`: a microsecond every 64 initvals writes.
struct WriteCount(u32);

impl WriteCount {
    fn tick<H: Hw + ?Sized>(&mut self, hw: &mut H) {
        self.0 += 1;
        if self.0 % 64 == 0 {
            hw.delay_us(1);
        }
    }
}

impl Chip {
    /// `ath9k_hw_init`: identify, reset, read the EEPROM, pick the initvals.
    pub fn init<H: Hw + ?Sized>(hw: &mut H, device_id: u16) -> Result<Self, InitError> {
        let srev = Srev::decode(hw.read(AR_SREV)).ok_or(InitError::NoResponse)?;
        hw.log(format_args!(
            "MAC {} version {:#x} revision {} ({}), SREV {:#010x}",
            srev.name(),
            srev.version,
            srev.revision,
            if srev.pcie { "PCIe" } else { "PCI" },
            srev.raw
        ));
        if srev.family() != Some(Family::Ar9002) || srev.is_9271() {
            return Err(InitError::Unsupported {
                name: srev.name(),
                version: srev.version,
                revision: srev.revision,
                family: srev.family(),
            });
        }

        let ini = mode_regs(&srev);
        let mut chip = Self {
            srev,
            device_id,
            phy_rev: 0,
            radio_rev: 0,
            eep: Eeprom::empty(eeprom_kind(&srev)),
            xe20: false,
            ini,
            txchainmask: 1,
            rxchainmask: 1,
            band_2ghz: false,
            band_5ghz: false,
            ht: true,
            sgi20: false,
            fast_clock: false,
            ant_div_comb: false,
            mac: [0; 6],
            mac_from_eeprom: false,
            bssid: [0; 6],
            aid: 0,
            curchan: None,
            clockrate: 22,
            regdomain: 0,
            noise: -95,
            max_power_level: 0,
            aspm: false,
            need_an_top2_fixup: false,
            // ath9k_hw_init_defaults / init_config
            tx_trig_level: if srev.is_9285() { AR_FTRIG_256B >> AR_FTRIG.shift } else { AR_FTRIG_512B >> AR_FTRIG.shift },
            max_txtrig_level: if srev.is_9285() { MAX_TX_FIFO_THRESHOLD >> 1 } else { MAX_TX_FIFO_THRESHOLD },
            sta_id1_defaults: AR_STA_ID1_CRPT_MIC_ENABLE | AR_STA_ID1_MCAST_KSRCH,
            misc_mode: 0,
            reset_power_on: false,
            chip_fullsleep: false,
            awake: false,
            cal: CalState::new(&srev),
            original_gain: [0; 22],
            pdadc_delta: 0,
            init_pdadc: 0,
        };

        if !chip.set_reset_reg(hw, ResetType::PowerOn) {
            return Err(InitError::Reset("power-on reset: the RTC did not come up"));
        }
        hw.log(format_args!("power-on reset done (RTC on)"));
        if !chip.set_power_awake(hw) {
            return Err(InitError::Reset("the chip did not wake up"));
        }
        chip.phy_rev = hw.read(AR_PHY_CHIP_ID);

        // ath9k_hw_post_init
        chip.chip_test(hw)?;
        chip.rf_claim(hw)?;
        let kind = eeprom_kind(&srev);
        let eep = Eeprom::read(hw, kind).map_err(InitError::Eeprom)?;
        hw.log(format_args!(
            "EEPROM {} map: version {}.{}, {} words, checksum {:#06x} ok{}{}",
            kind.name(),
            eep.major(),
            eep.minor(),
            eep.length() / 2,
            eep.checksum(),
            if eep.swapped { ", byte-swapped" } else { "" },
            if eep.eep_misc() & eeprom::AR5416_EEPMISC_BIG_ENDIAN != 0 { ", big-endian fields" } else { "" }
        ));
        chip.eep = eep;
        if device_id == 0x0029 && (chip.eep.version() & 0xff) > 0x0a && chip.eep.u8_at(eeprom::def::PWDCLKIND) == 0 {
            chip.need_an_top2_fixup = true;
        }

        // ath9k_hw_init_mode_gain_regs
        let xe20 = srev.is_9285_12_or_later() && hw.read(AR_AN_SYNTH9) & 0x7 == 0x1;
        chip.xe20 = xe20;
        let mut ini = chip.ini;
        mode_gain_regs(&mut ini, &srev, &chip.eep, xe20);
        chip.ini = ini;
        hw.log(format_args!(
            "initvals: {} ({} rows), {} ({} rows), tx gain {}, rx gain {}{}",
            ini.modes_name,
            ini.modes.len(),
            ini.common_name,
            ini.common.len(),
            ini.tx_gain.map_or("none", |t| t.1),
            ini.rx_gain.map_or("none", |t| t.1),
            if xe20 { " (AR9285E 2.0)" } else { "" }
        ));

        chip.fill_cap_info(device_id)?;

        // ath9k_hw_init_macaddr
        let mac = chip.eep.mac();
        if mac != [0; 6] && mac[0] & 1 == 0 {
            chip.mac = mac;
            chip.mac_from_eeprom = true;
        } else {
            // A locally administered address that stays the same between
            // boots of this card: Linux takes a random one.
            let s = srev.raw;
            chip.mac = [0x02, 0x16, 0x8c, (s >> 16) as u8, (s >> 8) as u8, device_id as u8];
        }
        Ok(chip)
    }

    /// `ath9k_hw_fill_cap_info`.
    fn fill_cap_info(&mut self, device_id: u16) -> Result<(), InitError> {
        self.regdomain = self.eep.get(Param::Reg0) as u16;
        let op_mode = self.eep.get(Param::OpMode) as u8;
        self.band_5ghz = op_mode & eeprom::AR5416_OPFLAGS_11A != 0;
        self.band_2ghz = op_mode & eeprom::AR5416_OPFLAGS_11G != 0;
        if !self.band_2ghz && !self.band_5ghz {
            return Err(InitError::NoBands);
        }
        let chip_chainmask: u8 = if self.srev.is_9285() { 1 } else { 3 };
        let fix = |eeprom_mask: u8| {
            let m = eeprom_mask & chip_chainmask;
            if m != 0 { m } else { chip_chainmask }
        };
        self.txchainmask = fix(self.eep.get(Param::TxMask) as u8);
        self.rxchainmask = fix(self.eep.get(Param::RxMask) as u8);
        self.misc_mode |= AR_PCU_MIC_NEW_LOC_ENA;
        self.ht = device_id != 0x002c;
        self.fast_clock = self.srev.is_9280();
        self.sgi20 = self.srev.is_9287_11_or_later();
        if self.srev.is_9285() && self.eep.get(Param::ModalVer) >= 3 {
            let ctl1 = self.eep.get(Param::AntDivCtl1);
            self.ant_div_comb = ctl1 & 0x1 != 0 && (ctl1 >> 3) & 0x1 != 0;
        }
        Ok(())
    }

    /// The context the EEPROM code needs.
    #[must_use]
    pub fn ctx(&self) -> ChipCtx {
        ChipCtx {
            srev: self.srev,
            txchainmask: self.txchainmask,
            rxchainmask: self.rxchainmask,
            ant_div_comb: self.ant_div_comb,
            original_gain: self.original_gain,
        }
    }

    /// `ath9k_hw_chip_test`: STA_ID0 and a PHY register keep what is written.
    fn chip_test<H: Hw + ?Sized>(&self, hw: &mut H) -> Result<(), InitError> {
        const PATTERNS: [u32; 4] = [0x5555_5555, 0xaaaa_aaaa, 0x6666_6666, 0x9999_9999];
        for addr in [AR_STA_ID0, AR_PHY_BASE + (8 << 2)] {
            let hold = hw.read(addr);
            for j in 0..0x100u32 {
                let wrote = (j << 16) | j;
                hw.write(addr, wrote);
                let read = hw.read(addr);
                if read != wrote {
                    return Err(InitError::ChipTest { reg: addr, wrote, read });
                }
            }
            for wrote in PATTERNS {
                hw.write(addr, wrote);
                let read = hw.read(addr);
                if read != wrote {
                    return Err(InitError::ChipTest { reg: addr, wrote, read });
                }
            }
            hw.write(addr, hold);
        }
        hw.delay_us(100);
        Ok(())
    }

    /// `ar9002_hw_rf_claim` / `ar9002_hw_get_radiorev`.
    fn rf_claim<H: Hw + ?Sized>(&mut self, hw: &mut H) -> Result<(), InitError> {
        hw.write(ar_phy(0), 0x0000_0007);
        hw.write(ar_phy(0x36), 0x0000_7058);
        for _ in 0..8 {
            hw.write(ar_phy(0x20), 0x0001_0000);
        }
        let mut val = (hw.read(ar_phy(256)) >> 24) & 0xff;
        val = ((val & 0xf0) >> 4) | ((val & 0x0f) << 4);
        let val = reverse_bits(val, 8);
        let rev = match val & AR_RADIO_SREV_MAJOR {
            0 => AR_RAD5133_SREV_MAJOR,
            AR_RAD5133_SREV_MAJOR | AR_RAD5122_SREV_MAJOR | AR_RAD2133_SREV_MAJOR | AR_RAD2122_SREV_MAJOR => val,
            other => return Err(InitError::Radio(other)),
        };
        self.radio_rev = rev;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Reset and power
    // -----------------------------------------------------------------------

    /// `ath9k_hw_set_reset`: warm or cold MAC reset through the RTC.
    fn set_reset<H: Hw + ?Sized>(&self, hw: &mut H, cold: bool) -> bool {
        hw.write(AR_RTC_FORCE_WAKE, AR_RTC_FORCE_WAKE_EN | AR_RTC_FORCE_WAKE_ON_INT);
        let pending = hw.read(AR_INTR_SYNC_CAUSE) & (AR_INTR_SYNC_LOCAL_TIMEOUT | AR_INTR_SYNC_RADM_CPL_TIMEOUT);
        if pending != 0 {
            hw.write(AR_INTR_SYNC_ENABLE, 0);
            hw.write(AR_RC, AR_RC_HOSTIF | AR_RC_AHB);
        } else {
            hw.write(AR_RC, AR_RC_AHB);
        }
        let flags = if cold { AR_RTC_RC_MAC_WARM | AR_RTC_RC_MAC_COLD } else { AR_RTC_RC_MAC_WARM };
        hw.write(AR_RTC_RC, flags);
        hw.delay_us(100);
        hw.write(AR_RTC_RC, 0);
        if !hw.wait(AR_RTC_RC, AR_RTC_RC_M, 0, AH_WAIT_TIMEOUT) {
            let rc = hw.read(AR_RTC_RC);
            hw.log(format_args!("RTC stuck in MAC reset (AR_RTC_RC {rc:#010x})"));
            return false;
        }
        hw.write(AR_RC, 0);
        true
    }

    /// `ath9k_hw_set_reset_power_on`.
    fn set_reset_power_on<H: Hw + ?Sized>(&self, hw: &mut H) -> bool {
        hw.write(AR_RTC_FORCE_WAKE, AR_RTC_FORCE_WAKE_EN | AR_RTC_FORCE_WAKE_ON_INT);
        hw.write(AR_RC, AR_RC_AHB);
        hw.write(AR_RTC_RESET, 0);
        hw.delay_us(2);
        hw.write(AR_RC, 0);
        hw.write(AR_RTC_RESET, 1);
        if !hw.wait(AR_RTC_STATUS, AR_RTC_STATUS_M, AR_RTC_STATUS_ON, AH_WAIT_TIMEOUT) {
            let status = hw.read(AR_RTC_STATUS);
            hw.log(format_args!("RTC not waking up (AR_RTC_STATUS {status:#010x})"));
            return false;
        }
        self.set_reset(hw, false)
    }

    /// `ath9k_hw_set_reset_reg`.
    fn set_reset_reg<H: Hw + ?Sized>(&mut self, hw: &mut H, mut kind: ResetType) -> bool {
        hw.write(AR_RTC_FORCE_WAKE, AR_RTC_FORCE_WAKE_EN | AR_RTC_FORCE_WAKE_ON_INT);
        if !self.reset_power_on {
            kind = ResetType::PowerOn;
        }
        match kind {
            ResetType::PowerOn => {
                let ok = self.set_reset_power_on(hw);
                if ok {
                    self.reset_power_on = true;
                }
                ok
            }
            ResetType::Warm => self.set_reset(hw, false),
            ResetType::Cold => self.set_reset(hw, true),
        }
    }

    /// `ath9k_hw_set_power_awake`.
    fn set_power_awake<H: Hw + ?Sized>(&mut self, hw: &mut H) -> bool {
        if hw.read(AR_RTC_STATUS) & AR_RTC_STATUS_M == AR_RTC_STATUS_SHUTDOWN {
            if !self.set_reset_reg(hw, ResetType::PowerOn) {
                return false;
            }
            self.init_pll(hw, None);
        }
        hw.set_bit(AR_RTC_FORCE_WAKE, AR_RTC_FORCE_WAKE_EN);
        hw.delay_us(50);
        let mut tries = POWER_UP_TIME / 50;
        while tries > 0 {
            if hw.read(AR_RTC_STATUS) & AR_RTC_STATUS_M == AR_RTC_STATUS_ON {
                break;
            }
            hw.delay_us(50);
            hw.set_bit(AR_RTC_FORCE_WAKE, AR_RTC_FORCE_WAKE_EN);
            tries -= 1;
        }
        if tries == 0 {
            hw.log(format_args!("failed to wake up in {} us", POWER_UP_TIME / 20));
            return false;
        }
        hw.clr_bit(AR_STA_ID1, AR_STA_ID1_PWR_SAV);
        self.awake = true;
        true
    }

    /// `ath9k_hw_setpower(AWAKE)`.
    pub fn wake<H: Hw + ?Sized>(&mut self, hw: &mut H) -> bool {
        if self.awake {
            return true;
        }
        self.set_power_awake(hw)
    }

    /// `ath9k_set_power_sleep` (full sleep: radio off).
    pub fn full_sleep<H: Hw + ?Sized>(&mut self, hw: &mut H) {
        hw.set_bit(AR_STA_ID1, AR_STA_ID1_PWR_SAV);
        hw.clr_bit(AR_RTC_FORCE_WAKE, AR_RTC_FORCE_WAKE_EN);
        hw.write(AR_RC, AR_RC_AHB | AR_RC_HOSTIF);
        hw.clr_bit(AR_RTC_RESET, AR_RTC_RESET_EN);
        hw.delay_us(2);
        self.chip_fullsleep = true;
        self.awake = false;
    }

    /// `ath9k_hw_init_pll`.
    pub fn init_pll<H: Hw + ?Sized>(&self, hw: &mut H, chan: Option<Chan>) {
        let pll = chan::pll_control(chan, self.srev.is_9280(), chan.is_some_and(|c| self.fast(c)));
        hw.write(AR_RTC_PLL_CONTROL, pll);
        hw.delay_us(RTC_PLL_SETTLE_DELAY);
        hw.write(AR_RTC_SLEEP_CLK, AR_RTC_FORCE_DERIVED_CLK);
    }

    /// `IS_CHAN_A_FAST_CLOCK`.
    #[must_use]
    pub const fn fast(&self, chan: Chan) -> bool {
        chan.is_5ghz() && self.fast_clock
    }

    /// `ar9002_hw_configpcipowersave(ah, false)` when ASPM is on: SerDes
    /// values and the PCIe workaround register.
    pub fn config_pci_powersave<H: Hw + ?Sized>(&self, hw: &mut H) {
        if !self.aspm {
            return;
        }
        for row in self.ini.pcie_serdes {
            hw.write(row[0], row[1]);
        }
        hw.delay_us(1000);
        let mut val = if self.srev.is_9285() || self.srev.is_9287() {
            AR9285_WA_DEFAULT & !AR_WA_D3_L1_DISABLE
        } else {
            AR9280_WA_DEFAULT & !AR_WA_D3_L1_DISABLE
        };
        if self.srev.is_9285() || self.srev.is_9287() {
            val |= AR_WA_BIT6 | AR_WA_BIT7;
        }
        if self.xe20 {
            val |= AR_WA_BIT23;
        }
        hw.write(AR_WA, val);
        hw.set_bit(AR_PCIE_PM_CTRL, AR_PCIE_PM_CTRL_ENA);
    }

    /// `ath9k_hw_gettsf64`.
    pub fn tsf64<H: Hw + ?Sized>(hw: &mut H) -> u64 {
        let mut upper = hw.read(AR_TSF_U32);
        let mut lower = 0;
        for _ in 0..10 {
            lower = hw.read(AR_TSF_L32);
            let upper2 = hw.read(AR_TSF_U32);
            if upper2 == upper {
                break;
            }
            upper = upper2;
        }
        (u64::from(upper) << 32) | u64::from(lower)
    }

    /// `ath9k_hw_reset` for `chan` (full reset, never fast channel change).
    pub fn reset<H: Hw + ?Sized>(&mut self, hw: &mut H, chan: Chan) -> Result<(), &'static str> {
        if !self.wake(hw) {
            return Err("the chip did not wake up");
        }
        // NF of the channel we leave (`ath9k_hw_getnf`), then the history
        // of the one we come to.
        if let Some(prev) = self.curchan
            && !self.chip_fullsleep
        {
            let _ = self.getnf(hw, prev);
        }
        self.cal.select(chan, self.nf_limits(chan).nominal);
        self.noise = self.chan_noise(chan);

        let save_def_antenna = match hw.read(AR_DEF_ANTENNA) {
            0 => 1,
            v => v,
        };
        let mac_sta_id1 = hw.read(AR_STA_ID1) & AR_STA_ID1_BASE_RATE_11B;
        let tsf_at = hw.now_us();
        let tsf = Self::tsf64(hw);
        let save_led_state = hw.read(AR_CFG_LED)
            & (AR_CFG_LED_ASSOC_CTL | AR_CFG_LED_MODE_SEL | AR_CFG_LED_BLINK_THRESH_SEL | AR_CFG_LED_BLINK_SLOW);

        hw.write(AR_PHY_ACTIVE, AR_PHY_ACTIVE_DIS);

        // ath9k_hw_chip_reset
        let kind = if self.srev.is_9280() {
            if self.eep.get(Param::OlPwrCtrl) != 0 { ResetType::PowerOn } else { ResetType::Cold }
        } else if self.chip_fullsleep || hw.read(AR_Q_TXE) != 0 || hw.read(AR_CR) & AR_CR_RXE != 0 {
            ResetType::Cold
        } else {
            ResetType::Warm
        };
        if !self.set_reset_reg(hw, kind) {
            return Err("chip reset failed");
        }
        // ath9k_hw_setpower(AWAKE): a no-op unless the chip was asleep.
        if !self.wake(hw) {
            return Err("the chip did not wake up after the reset");
        }
        self.chip_fullsleep = false;
        self.init_pll(hw, Some(chan));

        // Restore TSF (a cold reset clears it).
        let elapsed = hw.now_us().saturating_sub(tsf_at);
        let tsf = tsf.wrapping_add(elapsed);
        hw.write(AR_TSF_L32, tsf as u32);
        hw.write(AR_TSF_U32, (tsf >> 32) as u32);

        hw.set_bit(AR_GPIO_INPUT_EN_VAL, AR_GPIO_JTAG_DISABLE);
        self.enable_async_fifo(hw);

        self.process_ini(hw, chan);
        self.set_rfmode(hw, chan);
        // ath9k_hw_init_mfp (AR9280 and later)
        hw.rmw_field(AR_AES_MUTE_MASK1, AR_AES_MUTE_MASK1_FC_MGMT, 0xc7ff);
        crate::phy::set_delta_slope(hw, chan);
        let spurs = self.eep.spurs(chan.is_2ghz());
        crate::phy::spur_mitigate(hw, chan, &spurs);
        let ctx = self.ctx();
        self.eep.set_board_values(hw, &ctx, chan);

        self.reset_opmode(hw, mac_sta_id1, save_def_antenna);

        self.rf_set_freq(hw, chan);
        self.clockrate = chan::clockrate(chan, self.srev.is_9287_13_or_later(), self.fast(chan));

        self.init_queues(hw);
        self.init_interrupt_masks(hw);
        self.init_qos(hw);
        self.init_global_settings(hw, chan);

        if self.srev.is_9287_13_or_later() {
            hw.set_bit(AR_MAC_PCU_LOGIC_ANALYZER, AR_MAC_PCU_LOGIC_ANALYZER_DISBUG20768);
            hw.rmw_field(AR_AHB_MODE, AR_AHB_CUSTOM_BURST_EN, AR_AHB_CUSTOM_BURST_ASYNC_FIFO_VAL);
            hw.set_bit(AR_PCU_MISC_MODE2, AR_PCU_MISC_MODE2_ENABLE_AGGWEP);
        }
        hw.set_bit(AR_STA_ID1, AR_STA_ID1_PRESERVE_SEQNUM);
        self.set_dma(hw);
        hw.write(AR_OBS, 8);
        // Interrupt mitigation timers (only matter with interrupts).
        hw.rmw_field(AR_RIMT, AR_RIMT_LAST, 250);
        hw.rmw_field(AR_RIMT, AR_RIMT_FIRST, 700);

        self.init_bb(hw, chan);
        self.curchan = Some(chan);
        if !self.init_cal(hw, chan) {
            return Err("initial calibration failed");
        }

        // ath9k_hw_restore_chainmask
        if self.rxchainmask == 5 || self.rxchainmask == 3 {
            hw.write(AR_PHY_RX_CHAINMASK, u32::from(self.rxchainmask));
            hw.write(AR_PHY_CAL_CHAINMASK, u32::from(self.rxchainmask));
        }
        hw.write(AR_CFG_LED, save_led_state | AR_CFG_SCLK_32KHZ);
        // Polled card: the MAC never raises the interrupt line.
        hw.write(AR_IER, 0);
        Ok(())
    }

    /// `ar9002_hw_enable_async_fifo`.
    fn enable_async_fifo<H: Hw + ?Sized>(&self, hw: &mut H) {
        if self.srev.is_9287_13_or_later() {
            hw.set_bit(AR_MAC_PCU_ASYNC_FIFO_REG3, AR_MAC_PCU_ASYNC_FIFO_REG3_DATAPATH_SEL);
            hw.set_bit(AR_PHY_MODE, AR_PHY_MODE_ASYNCFIFO);
            hw.clr_bit(AR_MAC_PCU_ASYNC_FIFO_REG3, AR_MAC_PCU_ASYNC_FIFO_REG3_SOFT_RESET);
            hw.set_bit(AR_MAC_PCU_ASYNC_FIFO_REG3, AR_MAC_PCU_ASYNC_FIFO_REG3_SOFT_RESET);
        }
    }

    /// `ar5008_hw_process_ini` for the AR9002 family.
    fn process_ini<H: Hw + ?Sized>(&mut self, hw: &mut H, chan: Chan) {
        let modes_index = chan.modes_index();
        let mut count = WriteCount(0);
        hw.write(ar_phy(0), 0x0000_0007);
        hw.write(AR_PHY_ADC_SERIAL_CTL, AR_PHY_SEL_EXTERNAL_RADIO);
        // (no ADDAC array on AR9280 and later)
        hw.write(AR_PHY_ADC_SERIAL_CTL, AR_PHY_SEL_INTERNAL_ADDAC);

        for row in self.ini.modes {
            let reg = row[0];
            let mut val = row[modes_index];
            if reg == AR_AN_TOP2 && self.need_an_top2_fixup {
                val &= !AR_AN_TOP2_PWDCLKIND;
            }
            hw.write(reg, val);
            if (0x7800..0x78a0).contains(&reg) {
                hw.delay_us(100);
            }
            count.tick(hw);
        }
        if self.srev.is_9280() || self.srev.is_9287_11_or_later() {
            if let Some((rows, _)) = self.ini.rx_gain {
                for row in rows {
                    hw.write(row[0], row[modes_index]);
                    count.tick(hw);
                }
            }
        }
        if let Some((rows, _)) = self.ini.tx_gain {
            for row in rows {
                hw.write(row[0], row[modes_index]);
                count.tick(hw);
            }
        }
        for row in self.ini.common {
            hw.write(row[0], row[1]);
            if (0x7800..0x78a0).contains(&row[0]) {
                hw.delay_us(100);
            }
            count.tick(hw);
        }
        if self.fast(chan)
            && let Some(rows) = self.ini.fast_clock
        {
            for row in rows {
                hw.write(row[0], row[modes_index]);
                count.tick(hw);
            }
        }

        // ar5008_hw_override_ini
        hw.set_bit(AR_DIAG_SW, AR_DIAG_RX_DIS | AR_DIAG_RX_ABORT);
        let mut val = hw.read(AR_PCU_MISC_MODE2) & !AR_ADHOC_MCAST_KEYID_ENABLE;
        val &= !AR_PCU_MISC_MODE2_HWWAR1;
        if self.srev.is_9287_11_or_later() {
            val &= !AR_PCU_MISC_MODE2_HWWAR2;
        }
        val |= AR_PCU_MISC_MODE2_CFP_IGNORE;
        hw.write(AR_PCU_MISC_MODE2, val);

        // ar5008_hw_set_channel_regs (HT20)
        let enable_dac_fifo = if self.srev.is_9285_12_or_later() { hw.read(AR_PHY_TURBO) & AR_PHY_FC_ENABLE_DAC_FIFO } else { 0 };
        let phymode = AR_PHY_FC_HT_EN | AR_PHY_FC_SHORT_GI_40 | AR_PHY_FC_SINGLE_HT_LTF1 | AR_PHY_FC_WALSH | enable_dac_fifo;
        hw.write(AR_PHY_TURBO, phymode);
        hw.write(AR_2040_MODE, 0);
        hw.write(AR_GTXTO, 25 << AR_GTXTO_TIMEOUT_LIMIT_S);
        hw.write(AR_CST, 0xf << AR_CST_TIMEOUT_LIMIT_S);

        // ar5008_hw_init_chain_masks
        match self.rxchainmask {
            0x5 | 0x3 | 0x1 | 0x2 | 0x7 => {
                if self.rxchainmask == 0x5 {
                    hw.set_bit(AR_PHY_ANALOG_SWAP, AR_PHY_SWAP_ALT_CHAIN);
                }
                hw.write(AR_PHY_RX_CHAINMASK, u32::from(self.rxchainmask));
                hw.write(AR_PHY_CAL_CHAINMASK, u32::from(self.rxchainmask));
            }
            _ => {}
        }
        hw.write(AR_SELFGEN_MASK, u32::from(self.txchainmask));
        if self.txchainmask == 0x5 {
            hw.set_bit(AR_PHY_ANALOG_SWAP, AR_PHY_SWAP_ALT_CHAIN);
        }

        self.olc_init(hw);
        self.apply_txpower(hw, chan);
    }

    /// `ar9002_olc_init`.
    fn olc_init<H: Hw + ?Sized>(&mut self, hw: &mut H) {
        if self.eep.get(Param::OlPwrCtrl) == 0 {
            return;
        }
        if self.srev.is_9287_11_or_later() {
            hw.set_bit(AR_PHY_TX_PWRCTRL9, AR_PHY_TX_PWRCTRL9_RES_DC_REMOVAL);
            hw.analog_shift_rmw(AR9287_AN_TXPC0, AR9287_AN_TXPC0_TXPCMODE, AR9287_AN_TXPC0_TXPCMODE_TEMPSENSE);
            hw.delay_us(100);
        } else {
            for i in 0..22u32 {
                self.original_gain[i as usize] = AR_PHY_TX_GAIN.ms(hw.read(AR_PHY_TX_GAIN_TBL1 + i * 4));
            }
            self.pdadc_delta = 0;
        }
    }

    /// `ath9k_hw_apply_txpower`: EEPROM target powers under the 20 dBm cap
    /// and the CTLs of every region (`SD_NO_CTL`: the lowest of all).
    pub fn apply_txpower<H: Hw + ?Sized>(&mut self, hw: &mut H, chan: Chan) {
        let ctl = eeprom::SD_NO_CTL | if chan.is_2ghz() { eeprom::CTL_11G } else { eeprom::CTL_11A };
        let gain = if chan.is_2ghz() { self.eep.get(Param::AntennaGain2g) } else { self.eep.get(Param::AntennaGain5g) };
        let ctx = self.ctx();
        let result = self.eep.set_txpower(hw, &ctx, chan, ctl, gain as u16, POWER_LIMIT_HALF_DB);
        self.max_power_level = result.max_power_level;
        if let Some(init) = result.init_pdadc {
            self.init_pdadc = init;
        }
    }

    /// `ar5008_hw_set_rfmode`.
    fn set_rfmode<H: Hw + ?Sized>(&self, hw: &mut H, chan: Chan) {
        let mut mode = if chan.is_2ghz() { AR_PHY_MODE_DYNAMIC } else { AR_PHY_MODE_OFDM };
        if self.fast(chan) {
            mode |= AR_PHY_MODE_DYNAMIC | AR_PHY_MODE_DYN_CCK_DISABLE;
        }
        hw.write(AR_PHY_MODE, mode);
    }

    /// `ath9k_hw_reset_opmode` + `ath9k_hw_set_operating_mode` (station).
    fn reset_opmode<H: Hw + ?Sized>(&self, hw: &mut H, mac_sta_id1: u32, save_def_antenna: u32) {
        hw.rmw(AR_STA_ID1, mac_sta_id1 | AR_STA_ID1_RTS_USE_DEF | self.sta_id1_defaults, !AR_STA_ID1_SADH_MASK);
        self.set_bssid_mask(hw);
        hw.write(AR_DEF_ANTENNA, save_def_antenna);
        self.write_associd(hw);
        hw.write(AR_ISR, !0);
        hw.write(AR_RSSI_THR, INIT_RSSI_THR);
        hw.rmw(AR_STA_ID1, AR_STA_ID1_KSRCH_MODE, AR_STA_ID1_STA_AP | AR_STA_ID1_ADHOC);
        hw.clr_bit(AR_CFG, AR_CFG_AP_ADHOC_INDICATION);
    }

    /// `ath_hw_setbssidmask`: our address and an all-ones BSSID mask.
    pub fn set_bssid_mask<H: Hw + ?Sized>(&self, hw: &mut H) {
        let m = self.mac;
        hw.write(AR_STA_ID0, u32::from_le_bytes([m[0], m[1], m[2], m[3]]));
        let id1 = hw.read(AR_STA_ID1) & !AR_STA_ID1_SADH_MASK;
        hw.write(AR_STA_ID1, id1 | u32::from(u16::from_le_bytes([m[4], m[5]])));
        hw.write(AR_BSSMSKL, 0xffff_ffff);
        hw.write(AR_BSSMSKU, 0xffff);
    }

    /// `ath9k_hw_write_associd`.
    pub fn write_associd<H: Hw + ?Sized>(&self, hw: &mut H) {
        let b = self.bssid;
        hw.write(AR_BSS_ID0, u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        hw.write(AR_BSS_ID1, u32::from(u16::from_le_bytes([b[4], b[5]])) | (u32::from(self.aid & 0x3fff) << AR_BSS_ID1_AID_S));
    }

    /// Program the BSSID and association ID (station join state).
    pub fn set_bssid<H: Hw + ?Sized>(&mut self, hw: &mut H, bssid: [u8; 6], aid: u16) {
        self.bssid = bssid;
        self.aid = aid;
        self.write_associd(hw);
    }

    /// `ar9002_hw_set_channel` and the CCK filter of channel 14.
    fn rf_set_freq<H: Hw + ?Sized>(&self, hw: &mut H, chan: Chan) {
        let synth = chan::synth(chan, self.eep.get(Param::FracN5g));
        if chan.is_2ghz() {
            if self.srev.is_9287_11_or_later() {
                let rows = if chan.freq == 2484 { self.ini.cck_fir_japan } else { self.ini.cck_fir_normal };
                for row in rows.unwrap_or(&[]) {
                    hw.write(row[0], row[1]);
                }
            } else {
                let txctl = hw.read(AR_PHY_CCK_TX_CTRL);
                if chan.freq == 2484 {
                    hw.write(AR_PHY_CCK_TX_CTRL, txctl | AR_PHY_CCK_TX_CTRL_JAPAN);
                } else {
                    hw.write(AR_PHY_CCK_TX_CTRL, txctl & !AR_PHY_CCK_TX_CTRL_JAPAN);
                }
            }
        } else if synth.refdiva_one {
            hw.analog_shift_rmw(AR_AN_SYNTH9, AR_AN_SYNTH9_REFDIVA, 1);
        }
        let reg = hw.read(AR_PHY_SYNTH_CONTROL) & 0xc000_0000;
        hw.write(AR_PHY_SYNTH_CONTROL, reg | synth.control);
    }

    /// `ath9k_hw_init_queues` with our one data queue (`ath_txq_setup` for
    /// best effort, then `ath9k_hw_resettxqueue` with the WMM BE values
    /// mac80211 programs: AIFS 3, CWmin 15, CWmax 1023).
    fn init_queues<H: Hw + ?Sized>(&self, hw: &mut H) {
        for i in 0..AR_NUM_DCU {
            hw.write(ar_dqcumask(i), 1 << i);
        }
        let q = DATA_QUEUE;
        let (aifs, cw_min, cw_max) = (3, 15, 1023);
        hw.write(
            ar_dlcl_ifs(q),
            AR_D_LCL_IFS_CWMIN.sm(cw_min) | AR_D_LCL_IFS_CWMAX.sm(cw_max) | AR_D_LCL_IFS_AIFS.sm(aifs),
        );
        hw.write(
            ar_dretry_limit(q),
            AR_D_RETRY_LIMIT_STA_SH.sm(32) | AR_D_RETRY_LIMIT_STA_LG.sm(32) | AR_D_RETRY_LIMIT_FR_SH.sm(10),
        );
        hw.write(ar_qmisc(q), AR_Q_MISC_DCU_EARLY_TERM_REQ);
        hw.write(ar_dmisc(q), AR_D_MISC_CW_BKOFF_EN | AR_D_MISC_FRAG_WAIT_EN | 0x2);
        hw.write(ar_dchntime(q), 0);
    }

    /// `ath9k_hw_init_interrupt_masks` (the masks are written; the line
    /// stays off — see `AR_IER` in [`Chip::reset`]).
    fn init_interrupt_masks<H: Hw + ?Sized>(&self, hw: &mut H) {
        let imr = AR_IMR_TXERR | AR_IMR_TXURN | AR_IMR_RXERR | AR_IMR_RXORN | AR_IMR_BCNMISC | AR_IMR_RXINTM | AR_IMR_RXMINTR | AR_IMR_TXOK;
        hw.write(AR_IMR, imr);
        hw.write(AR_IMR_S2, AR_IMR_S2_GTT);
        hw.write(AR_INTR_SYNC_CAUSE, 0xffff_ffff);
        hw.write(AR_INTR_SYNC_ENABLE, AR_INTR_SYNC_DEFAULT);
        hw.write(AR_INTR_SYNC_MASK, 0);
        hw.write(AR_INTR_ASYNC_ENABLE, 0);
        hw.write(AR_INTR_ASYNC_MASK, 0);
    }

    /// `ath9k_hw_init_qos`.
    fn init_qos<H: Hw + ?Sized>(&self, hw: &mut H) {
        hw.write(AR_MIC_QOS_CONTROL, 0x100aa);
        hw.write(AR_MIC_QOS_SELECT, 0x3210);
        hw.write(
            AR_QOS_NO_ACK,
            AR_QOS_NO_ACK_TWO_BIT.sm(2) | AR_QOS_NO_ACK_BIT_OFF.sm(5) | AR_QOS_NO_ACK_BYTE_OFF.sm(0),
        );
        hw.write(AR_TXOP_X, AR_TXOP_X_VAL);
        for reg in [AR_TXOP_0_3, AR_TXOP_4_7, AR_TXOP_8_11, AR_TXOP_12_15] {
            hw.write(reg, 0xffff_ffff);
        }
    }

    /// `ath9k_hw_init_global_settings` (full rate, coverage class 0).
    fn init_global_settings<H: Hw + ?Sized>(&self, hw: &mut H, chan: Chan) {
        if self.misc_mode != 0 {
            hw.set_bit(AR_PCU_MISC, self.misc_mode);
        }
        let clock = self.clockrate;
        let sifstime: u32 = if chan.is_5ghz() { 16 } else { 10 };
        let (eifs, reg) = if self.srev.is_9287_13_or_later() {
            (AR_D_GBL_IFS_EIFS_ASYNC_FIFO, AR_USEC_ASYNC_FIFO)
        } else {
            (hw.read(AR_D_GBL_IFS_EIFS) / clock, hw.read(AR_USEC))
        };
        let rx_lat = AR_USEC_RX_LAT.ms(reg);
        let tx_lat = AR_USEC_TX_LAT.ms(reg);
        let slottime: u32 = 9;
        let mut acktimeout = slottime + sifstime;
        let mut ctstimeout = acktimeout;
        if chan.is_2ghz() {
            acktimeout += 64 - sifstime - slottime;
            ctstimeout += 48 - sifstime - slottime;
        }
        hw.write(AR_D_GBL_IFS_SIFS, ((sifstime - 2) * clock).min(0xffff));
        hw.write(AR_D_GBL_IFS_SLOT, (slottime * clock).min(0xffff));
        hw.rmw_field(AR_TIME_OUT, AR_TIME_OUT_ACK, (acktimeout * clock).min(AR_TIME_OUT_ACK.ms(u32::MAX)));
        hw.rmw_field(AR_TIME_OUT, AR_TIME_OUT_CTS, (ctstimeout * clock).min(AR_TIME_OUT_CTS.ms(u32::MAX)));
        hw.write(AR_D_GBL_IFS_EIFS, eifs * clock);
        hw.rmw(
            AR_USEC,
            (clock - 1) | AR_USEC_RX_LAT.sm(rx_lat) | AR_USEC_TX_LAT.sm(tx_lat),
            AR_USEC_TX_LAT.mask | AR_USEC_RX_LAT.mask | AR_USEC_USEC,
        );
    }

    /// `ath9k_hw_set_dma`.
    fn set_dma<H: Hw + ?Sized>(&self, hw: &mut H) {
        hw.set_bit(AR_AHB_MODE, AR_AHB_PREFETCH_RD_EN);
        hw.rmw(AR_TXCFG, AR_TXCFG_DMASZ_128B, AR_TXCFG_DMASZ_MASK);
        hw.rmw_field(AR_TXCFG, AR_FTRIG, self.tx_trig_level);
        hw.rmw(AR_RXCFG, AR_RXCFG_DMASZ_128B, AR_RXCFG_DMASZ_MASK);
        hw.write(AR_RXFIFO_CFG, 0x200);
        let size = if self.srev.is_9285() { AR_9285_PCU_TXBUF_CTRL_USABLE_SIZE } else { AR_PCU_TXBUF_CTRL_USABLE_SIZE };
        hw.write(AR_PCU_TXBUF_CTRL, size);
    }

    /// `ar5008_hw_init_bb`: activate the baseband and wait for the synth.
    fn init_bb<H: Hw + ?Sized>(&self, hw: &mut H, _chan: Chan) {
        let synth_delay = hw.read(AR_PHY_RX_DELAY) & AR_PHY_RX_DELAY_DELAY;
        hw.write(AR_PHY_ACTIVE, AR_PHY_ACTIVE_EN);
        hw.delay_us(synth_delay / 10 + BASE_ACTIVATE_DELAY);
    }

    // -----------------------------------------------------------------------
    // Receive and transmit DMA (`mac.c`, `recv.c`)
    // -----------------------------------------------------------------------

    /// `ath_startrecv` (after the ring is linked): RXDP, RXE, filter,
    /// multicast filter open, PCU receive on.
    pub fn start_rx<H: Hw + ?Sized>(&self, hw: &mut H, rxdp: u32, filter: u32) {
        hw.write(AR_RXDP, rxdp);
        hw.write(AR_CR, AR_CR_RXE);
        Self::set_rx_filter(hw, filter);
        self.set_bssid_mask(hw);
        hw.rmw(AR_STA_ID1, AR_STA_ID1_KSRCH_MODE, AR_STA_ID1_STA_AP | AR_STA_ID1_ADHOC);
        hw.write(AR_MCAST_FIL0, !0);
        hw.write(AR_MCAST_FIL1, !0);
        hw.clr_bit(AR_DIAG_SW, AR_DIAG_RX_DIS | AR_DIAG_RX_ABORT);
    }

    /// `ath9k_hw_setrxfilter` (no PHY error frames).
    pub fn set_rx_filter<H: Hw + ?Sized>(hw: &mut H, bits: u32) {
        hw.write(AR_RX_FILTER, bits);
        hw.write(AR_PHY_ERR, 0);
        hw.clr_bit(AR_RXCFG, AR_RXCFG_ZLFDMA);
    }

    /// `ath9k_hw_rxena`: (re)start receive DMA — after linking new
    /// descriptors, the engine re-reads the link of the last one.
    pub fn rx_enable<H: Hw + ?Sized>(hw: &mut H) {
        hw.write(AR_CR, AR_CR_RXE);
    }

    /// `ath_stoprecv`: abort PCU receive, close the filter, stop RX DMA.
    /// `false` — the DMA did not stop in 10 ms.
    pub fn stop_rx<H: Hw + ?Sized>(hw: &mut H) -> bool {
        hw.set_bit(AR_DIAG_SW, AR_DIAG_RX_ABORT | AR_DIAG_RX_DIS);
        Self::set_rx_filter(hw, 0);
        hw.write(
            AR_MACMISC,
            (AR_MACMISC_DMA_OBS_LINE_8 << AR_MACMISC_DMA_OBS_S) | (AR_MACMISC_MISC_OBS_BUS_1 << AR_MACMISC_MISC_OBS_BUS_MSB_S),
        );
        hw.write(AR_CR, AR_CR_RXD);
        for _ in 0..10_000 / crate::hw::AH_TIME_QUANTUM {
            if hw.read(AR_CR) & AR_CR_RXE == 0 {
                return true;
            }
            hw.delay_us(crate::hw::AH_TIME_QUANTUM);
        }
        false
    }

    /// `ath9k_hw_numtxpending`.
    pub fn tx_pending<H: Hw + ?Sized>(hw: &mut H, q: u32) -> u32 {
        let n = hw.read(ar_qsts(q)) & AR_Q_STS_PEND_FR_CNT;
        if n == 0 && hw.read(AR_Q_TXE) & (1 << q) != 0 { 1 } else { n }
    }

    /// `ath9k_hw_abort_tx_dma`: drop everything queued in every QCU.
    pub fn abort_tx_dma<H: Hw + ?Sized>(hw: &mut H) {
        hw.write(AR_Q_TXD, AR_Q_TXD_M);
        hw.set_bit(AR_PCU_MISC, AR_PCU_FORCE_QUIET_COLL | AR_PCU_CLEAR_VMF);
        hw.set_bit(AR_DIAG_SW, AR_DIAG_FORCE_CH_IDLE_HIGH);
        hw.set_bit(AR_D_GBL_IFS_MISC, AR_D_GBL_IFS_MISC_IGNORE_BACKOFF);
        for q in 0..AR_NUM_QCU {
            for i in 0..1000 {
                if i != 0 {
                    hw.delay_us(5);
                }
                if Self::tx_pending(hw, q) == 0 {
                    break;
                }
            }
        }
        hw.clr_bit(AR_PCU_MISC, AR_PCU_FORCE_QUIET_COLL | AR_PCU_CLEAR_VMF);
        hw.clr_bit(AR_DIAG_SW, AR_DIAG_FORCE_CH_IDLE_HIGH);
        hw.clr_bit(AR_D_GBL_IFS_MISC, AR_D_GBL_IFS_MISC_IGNORE_BACKOFF);
        hw.write(AR_Q_TXD, 0);
    }

    /// `ath9k_hw_puttxbuf` + `ath9k_hw_txstart`.
    pub fn put_tx_buf<H: Hw + ?Sized>(hw: &mut H, q: u32, txdp: u32) {
        hw.write(ar_qtxdp(q), txdp);
    }

    /// `ath9k_hw_txstart`.
    pub fn tx_start<H: Hw + ?Sized>(hw: &mut H, q: u32) {
        hw.write(AR_Q_TXE, 1 << q);
    }

    /// `ath9k_hw_updatetxtriglevel(ah, true)` after a FIFO underrun.
    pub fn raise_tx_trigger<H: Hw + ?Sized>(&mut self, hw: &mut H) -> bool {
        if self.tx_trig_level >= self.max_txtrig_level {
            return false;
        }
        let txcfg = hw.read(AR_TXCFG);
        let cur = AR_FTRIG.ms(txcfg);
        let new = if cur < self.max_txtrig_level { cur + 1 } else { cur };
        if new != cur {
            hw.write(AR_TXCFG, (txcfg & !AR_FTRIG.mask) | AR_FTRIG.sm(new));
        }
        self.tx_trig_level = new;
        new != cur
    }

    /// `ath_hw_keyreset` of every key cache entry (`ath9k_cmn_init_crypto`):
    /// no keys — protected frames pass up as they are.
    pub fn clear_keycache<H: Hw + ?Sized>(hw: &mut H) {
        for entry in 0..AR_KEYTABLE_SIZE {
            let base = ar_keytable(entry);
            let key_type = hw.read(base + 20);
            for word in 0..5 {
                hw.write(base + word * 4, 0);
            }
            hw.write(base + 20, AR_KEYTABLE_TYPE_CLR);
            hw.write(base + 24, 0);
            hw.write(base + 28, 0);
            if key_type == AR_KEYTABLE_TYPE_TKIP && entry < 64 {
                let mic = ar_keytable(entry + 64);
                for word in 0..4 {
                    hw.write(mic + word * 4, 0);
                }
            }
        }
    }

    /// `ath9k_hw_reset_tsf`.
    pub fn reset_tsf<H: Hw + ?Sized>(hw: &mut H) {
        let _ = hw.wait(0x8244, 0x0020_0000, 0, 100);
        hw.write(AR_RESET_TSF, AR_RESET_TSF_ONCE);
    }
}

/// Reset strength.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResetType {
    PowerOn,
    Warm,
    Cold,
}

/// `ath9k_hw_reverse_bits`.
#[must_use]
pub fn reverse_bits(mut val: u32, n: u32) -> u32 {
    let mut out = 0;
    for _ in 0..n {
        out = (out << 1) | (val & 1);
        val >>= 1;
    }
    out
}

