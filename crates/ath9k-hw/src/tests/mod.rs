//! Host tests: tables, formulas, descriptor bits, EEPROM handling and whole
//! attach/reset sequences against the simulated register file.

mod vectors;

use alloc::vec;
use alloc::vec::Vec;

use crate::chan::{self, Chan};
use crate::chip::{self, Chip, InitError};
use crate::desc::{self, RateSeries, TxDescInfo};
use crate::eeprom::{self, Eeprom, EepromError, Kind, Param};
use crate::hw::Hw;
use crate::ids::{self, Family};
use crate::initvals;
use crate::phy;
use crate::rate::{self, RateCtl, TxRate};
use crate::regs::*;
use crate::sim::Sim;
use crate::srev::{self, Srev};

/// `AR_SREV` of an AR9285 rev 2 (PCIe), AR9280 rev 2, AR9287 rev 3.
const SREV_9285: u32 = 0x000c_02ff;
const SREV_9280: u32 = 0x0008_02ff;
const SREV_9287: u32 = 0x0018_03ff;

/// The whole EEPROM as the window shows it: magic in word 0, the map at its
/// start word.
fn eeprom_space(kind: Kind, map: &[u16]) -> Vec<u16> {
    let start = kind.start_word() as usize;
    let mut space = vec![0xffffu16; start + map.len()];
    space[0] = eeprom::AR5416_EEPROM_MAGIC;
    space[start..].copy_from_slice(map);
    space
}

/// A map of `kind` with a valid header: zeros elsewhere, unused piers and
/// target channels marked, checksum fixed.
fn blank_map(kind: Kind, op_flags: u8, mask: u8) -> Vec<u16> {
    let words = kind.size_words();
    let mut bytes = vec![0u8; words * 2];
    let len = (words * 2) as u16;
    bytes[0..2].copy_from_slice(&len.to_le_bytes());
    bytes[4..6].copy_from_slice(&0xe016u16.to_le_bytes());
    bytes[6] = op_flags;
    bytes[8..10].copy_from_slice(&0x0037u16.to_le_bytes());
    bytes[12..18].copy_from_slice(&[0x00, 0x24, 0x8c, 0x01, 0x02, 0x03]);
    bytes[18] = mask;
    bytes[19] = mask;
    let mut w: Vec<u16> = bytes.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let x = w.iter().enumerate().filter(|(i, _)| *i != 1).fold(0u16, |a, (_, v)| a ^ v);
    w[1] = x ^ 0xffff;
    w
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

#[test]
fn id_table_names_and_families() {
    assert_eq!(ids::product(0x002b), Some("Qualcomm Atheros AR9285 Wireless Network Adapter"));
    assert_eq!(ids::product(0x002a), Some("Qualcomm Atheros AR9280 Wireless Network Adapter"));
    assert_eq!(ids::product(0x002e), Some("Qualcomm Atheros AR9287 Wireless Network Adapter"));
    assert_eq!(ids::product(0x0030), Some("Qualcomm Atheros AR938x Wireless Network Adapter"));
    assert_eq!(ids::product(0x0032), Some("Qualcomm Atheros AR9485WB-EG Wireless Network Adapter"));
    assert_eq!(ids::product(0x0034), Some("Qualcomm Atheros AR9462 Wireless Network Adapter"));
    assert_eq!(ids::product(0x0036), Some("Qualcomm Atheros AR956x Wireless Network Adapter"));
    assert_eq!(ids::product(0x1234), None);
    for dev in [0x0029, 0x002a, 0x002b, 0x002c, 0x002d, 0x002e] {
        assert!(ids::supported(0x168c, dev), "{dev:#x}");
    }
    for dev in [0x0023, 0x0027, 0x0030, 0x0032, 0x0034, 0x0036] {
        assert!(!ids::supported(0x168c, dev), "{dev:#x}");
        assert!(ids::is_ath9k(0x168c, dev));
    }
    assert!(!ids::supported(0x1969, 0x002b));
    assert_eq!(ids::lookup(0x0030).unwrap().family, Family::Ar9003);
    // No device ID twice.
    for (i, a) in ids::IDS.iter().enumerate() {
        assert!(ids::IDS[i + 1..].iter().all(|b| b.device != a.device));
    }
}

#[test]
fn srev_decodes_the_new_and_old_layouts() {
    let s = Srev::decode(SREV_9285).unwrap();
    assert_eq!((s.version, s.revision, s.pcie), (srev::VERSION_9285, 2, true));
    assert_eq!(s.name(), "AR9285");
    assert_eq!(s.family(), Some(Family::Ar9002));
    assert!(s.is_9285() && s.is_9285_12_or_later() && s.is_9280_20_or_later() && !s.is_9287_11_or_later());

    let s = Srev::decode(SREV_9287).unwrap();
    assert_eq!((s.version, s.revision), (srev::VERSION_9287, 3));
    assert!(s.is_9287_13_or_later() && s.is_9285_12_or_later());
    assert!(!Srev::decode(0x0018_02ff).unwrap().is_9287_13_or_later());

    let s = Srev::decode(SREV_9280 | AR_SREV_TYPE2_HOST_MODE).unwrap();
    assert_eq!(s.version, srev::VERSION_9280);
    assert!(!s.pcie);

    // AR9380: version 0x1c0.
    let s = Srev::decode(0x001c_00ff).unwrap();
    assert_eq!(s.family(), Some(Family::Ar9003));
    // Old layout: AR5416 PCIe 2.2 = 0xc2.
    let s = Srev::decode(0x0000_00c2).unwrap();
    assert_eq!((s.version, s.revision, s.pcie), (srev::VERSION_5416_PCIE, 2, true));
    assert_eq!(Srev::decode(u32::MAX), None);
}

#[test]
fn initvals_have_linux_shapes() {
    assert_eq!(initvals::AR9285_MODES_9285_1_2.len(), 302);
    assert_eq!(initvals::AR9285_COMMON_9285_1_2.len(), 316);
    assert_eq!(initvals::AR9280_MODES_9280_2.len(), 46);
    assert_eq!(initvals::AR9280_COMMON_9280_2.len(), 340);
    assert_eq!(initvals::AR9287_COMMON_9287_1_1.len(), 365);
    assert_eq!(initvals::AR9287_MODES_RX_GAIN_9287_1_1.len(), 258);
    assert_eq!(initvals::AR9280_MODES_9280_2[0], [0x1030, 0x230, 0x460, 0x2c0, 0x160]);
    assert_eq!(initvals::AR9280_MODES_FAST_CLOCK_9280_2[0], [0x1030, 0x268, 0x4d0]);
    assert_eq!(initvals::AR9280_PCIE_PHY_CLKREQ_ALWAYS_ON_L1_9280.len(), 10);
    // Every register address is a word address in the 64 KiB window.
    for row in initvals::AR9285_MODES_9285_1_2.iter().chain(initvals::AR9287_MODES_9287_1_1.iter()) {
        assert!(row[0] % 4 == 0 && row[0] < 0x10000, "{:#x}", row[0]);
    }
    for row in initvals::AR9285_COMMON_9285_1_2.iter() {
        assert!(row[0] % 4 == 0 && row[0] < 0x10000, "{:#x}", row[0]);
    }
}

#[test]
fn initvals_selection_follows_the_mac() {
    let s = Srev::decode(SREV_9285).unwrap();
    let ini = chip::mode_regs(&s);
    assert_eq!(ini.modes_name, "ar9285Modes_9285_1_2");
    assert!(ini.fast_clock.is_none());
    let s = Srev::decode(SREV_9280).unwrap();
    let ini = chip::mode_regs(&s);
    assert_eq!(ini.modes_name, "ar9280Modes_9280_2");
    assert!(ini.fast_clock.is_some());
    let s = Srev::decode(SREV_9287).unwrap();
    let ini = chip::mode_regs(&s);
    assert_eq!(ini.common_name, "ar9287Common_9287_1_1");
    assert!(ini.cck_fir_japan.is_some());
    assert_eq!(chip::eeprom_kind(&s), Kind::Ar9287);
    assert_eq!(chip::eeprom_kind(&Srev::decode(SREV_9285).unwrap()), Kind::Map4k);
    assert_eq!(chip::eeprom_kind(&Srev::decode(SREV_9280).unwrap()), Kind::Def);

    // Tx gain of the AR9285 by EEPROM type and XE 2.0.
    let eep = Eeprom::from_words(Kind::Map4k, eeprom::AR5416_EEPROM_MAGIC, &vectors::EEP_4K).unwrap();
    let s = Srev::decode(SREV_9285).unwrap();
    let mut ini = chip::mode_regs(&s);
    chip::mode_gain_regs(&mut ini, &s, &eep, false);
    assert_eq!(ini.tx_gain.unwrap().1, "ar9285Modes_original_tx_gain_9285_1_2");
    chip::mode_gain_regs(&mut ini, &s, &eep, true);
    assert_eq!(ini.tx_gain.unwrap().1, "ar9285Modes_XE2_0_normal_power");
    assert!(ini.rx_gain.is_none());
}

// ---------------------------------------------------------------------------
// Channel arithmetic
// ---------------------------------------------------------------------------

#[test]
fn synthesizer_2ghz_matches_reference() {
    for (freq, control) in vectors::SYNTH_2G {
        let s = chan::synth(Chan::new(freq), 0);
        assert_eq!(s.control, control, "{freq}");
        assert!(!s.refdiva_one);
    }
    // CHANSEL_2G(2412) = 2412 * 65536 / 15.
    assert_eq!(chan::chansel_2g(2412), 10_538_188);
}

#[test]
fn synthesizer_5ghz_integer_and_fractional() {
    // 5180: multiple of 20 -> aModeRefSel 3, ndiv = 5180 * 3 / 60 = 259.
    let s = chan::synth(Chan::new(5180), 0);
    assert_eq!(s.control, (3 << 26) | (259 << 17));
    assert!(!s.refdiva_one);
    // 5170: multiple of 10 -> aModeRefSel 2, ndiv = 517 -> 5 | frac 1024.
    let s = chan::synth(Chan::new(5170), 0);
    assert_eq!(s.control, (2 << 26) | (5 << 17) | 1024);
    // 5185 (5 MHz raster) and an EEPROM asking for fractional mode.
    let s = chan::synth(Chan::new(5185), 0);
    assert_eq!(s.control, (1 << 28) | chan::chansel_5g(5185));
    assert!(s.refdiva_one);
    let s = chan::synth(Chan::new(5180), 1);
    assert_eq!(s.control, (1 << 28) | (5180 * 0x8000 / 15));
}

#[test]
fn pll_and_clock_by_band() {
    assert_eq!(chan::pll_control(Some(Chan::new(2437)), true, false), 0x142c);
    assert_eq!(chan::pll_control(None, false, false), 0x142c);
    assert_eq!(chan::pll_control(Some(Chan::new(5180)), true, false), (10 << 10) | 0x50);
    assert_eq!(chan::pll_control(Some(Chan::new(5180)), true, true), 0x142c);
    assert_eq!(chan::pll_control(Some(Chan::new(5180)), false, false), (5 << 10) | 0x28);
    assert_eq!(chan::clockrate(Chan::new(2412), false, false), 44);
    assert_eq!(chan::clockrate(Chan::new(5180), false, false), 40);
    assert_eq!(chan::clockrate(Chan::new(5180), false, true), 44);
    assert_eq!(chan::clockrate(Chan::new(2412), true, false), 117);
    assert_eq!(Chan::new(2484).number(), 14);
    assert_eq!(Chan::new(5745).number(), 149);
    assert_eq!(Chan::new(2437).modes_index(), 4);
    assert_eq!(Chan::new(5180).modes_index(), 1);
}

#[test]
fn delta_slope_matches_reference() {
    for (freq, man, exp, man2, exp2) in vectors::DELTA_SLOPE {
        let coef = 0x6400_0000 / u32::from(freq);
        assert_eq!(phy::delta_slope_vals(coef), (man, exp), "{freq}");
        assert_eq!(phy::delta_slope_vals(9 * coef / 10), (man2, exp2), "{freq} half GI");
    }
}

#[test]
fn spur_search_and_masks() {
    let none = [phy::AR_NO_SPUR; 5];
    assert_eq!(phy::find_spur(Chan::new(2437), &none), None);
    // Spur at 2440 MHz (fbin*10 relative to 2300): 3 MHz above channel 6.
    let spurs = [1400, phy::AR_NO_SPUR, 0, 0, 0];
    assert_eq!(phy::find_spur(Chan::new(2437), &spurs), Some(3));
    assert_eq!(phy::find_spur(Chan::new(2462), &spurs), None);
    let writes = phy::cmn_spur_mitigate(3 * 320);
    assert_eq!(writes.len(), 24);
    // The pilot/channel masks mark the bins within ±100 of bin 960.
    let pilot = writes[0].1 | writes[2].1 | writes[4].1 | writes[6].1;
    assert_ne!(pilot, 0);
    // Spur mitigation through the register file.
    let mut sim = Sim::new(SREV_9285, Vec::new());
    phy::spur_mitigate(&mut sim, Chan::new(2437), &spurs);
    let t11 = sim.last(AR_PHY_TIMING11).unwrap();
    assert_eq!(t11 & AR_PHY_TIMING11_USE_SPUR_IN_AGC, AR_PHY_TIMING11_USE_SPUR_IN_AGC);
    assert_eq!(AR_PHY_TIMING11_SPUR_DELTA_PHASE.ms(t11), (3 * 524_288 / 10) & 0xfffff);
    assert_eq!(AR_PHY_TIMING11_SPUR_FREQ_SD.ms(t11), (3 * 2048 / 44) & 0x3ff);
}

// ---------------------------------------------------------------------------
// EEPROM
// ---------------------------------------------------------------------------

#[test]
fn eeprom_4k_fields() {
    let eep = Eeprom::from_words(Kind::Map4k, eeprom::AR5416_EEPROM_MAGIC, &vectors::EEP_4K).unwrap();
    assert_eq!((eep.major(), eep.minor()), (14, 0x17));
    assert_eq!(eep.mac(), [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    assert_eq!(eep.reg_domain(), 0x60);
    assert_eq!(eep.get(Param::OpMode), 0x02);
    assert_eq!(eep.get(Param::TxMask), 1);
    assert_eq!(eep.get(Param::ModalVer), 3);
    assert_eq!(eep.get(Param::AntennaGain2g), 2);
    assert_eq!(eep.get(Param::TxGainType), 0);
    assert_eq!(eep.spurs(true), [phy::AR_NO_SPUR; 5]);
    assert!(!eep.swapped);
}

#[test]
fn eeprom_byte_swapped_and_bad_images() {
    // A byte-swapped image (magic read as 0x5aa5) reads the same.
    let swapped: Vec<u16> = vectors::EEP_4K.iter().map(|w| w.swap_bytes()).collect();
    let eep = Eeprom::from_words(Kind::Map4k, 0x5aa5, &swapped).unwrap();
    assert!(eep.swapped);
    assert_eq!(eep.mac(), [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    assert_eq!(eep.reg_domain(), 0x60);

    assert_eq!(Eeprom::from_words(Kind::Map4k, 0x1234, &vectors::EEP_4K).err(), Some(EepromError::BadMagic(0x1234)));
    let mut bad = vectors::EEP_4K;
    bad[100] ^= 0x0101;
    assert!(matches!(
        Eeprom::from_words(Kind::Map4k, eeprom::AR5416_EEPROM_MAGIC, &bad),
        Err(EepromError::BadChecksum { words: 188, .. })
    ));
    // Version 13: rejected (checksum fixed so only the version is wrong).
    let mut old = vectors::EEP_4K;
    old[2] = 0xd017;
    old[1] ^= 0xe017 ^ 0xd017;
    assert_eq!(
        Eeprom::from_words(Kind::Map4k, eeprom::AR5416_EEPROM_MAGIC, &old).err(),
        Some(EepromError::BadVersion { major: 13, minor: 0x17 })
    );
}

#[test]
fn eeprom_big_endian_fields() {
    // eepMisc bit 0: multi-byte fields big-endian (here: length, version,
    // regdomain written that way, checksum over the words as they are).
    let mut bytes = vec![0u8; 376];
    bytes[0..2].copy_from_slice(&376u16.to_be_bytes());
    bytes[4..6].copy_from_slice(&0xe005u16.to_be_bytes());
    bytes[7] = eeprom::AR5416_EEPMISC_BIG_ENDIAN;
    bytes[8..10].copy_from_slice(&0x0809u16.to_be_bytes());
    let mut w: Vec<u16> = bytes.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let x = w.iter().enumerate().filter(|(i, _)| *i != 1).fold(0u16, |a, (_, v)| a ^ v);
    w[1] = x ^ 0xffff;
    let eep = Eeprom::from_words(Kind::Map4k, eeprom::AR5416_EEPROM_MAGIC, &w).unwrap();
    assert_eq!((eep.major(), eep.minor()), (14, 5));
    assert_eq!(eep.reg_domain(), 0x0809);
}

#[test]
fn eeprom_reads_through_the_window() {
    let mut sim = Sim::new(SREV_9285, eeprom_space(Kind::Map4k, &vectors::EEP_4K));
    let eep = Eeprom::read(&mut sim, Kind::Map4k).unwrap();
    assert_eq!(eep.mac(), [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    // A busy status that never clears is a time-out, not a hang.
    struct Busy;
    impl Hw for Busy {
        fn read(&mut self, reg: u32) -> u32 {
            if reg == AR_EEPROM_STATUS_DATA { AR_EEPROM_STATUS_DATA_BUSY } else { 0 }
        }
        fn write(&mut self, _: u32, _: u32) {}
        fn delay_us(&mut self, _: u32) {}
        fn now_us(&mut self) -> u64 {
            0
        }
    }
    assert_eq!(eeprom::read_word(&mut Busy, 64), Err(EepromError::ReadTimeout(64)));
}

#[test]
fn interpolation_helpers() {
    assert_eq!(eeprom::interpolate(2437, 2412, 2462, 30, 40), 35);
    assert_eq!(eeprom::interpolate(2437, 2412, 2412, 30, 40), 30);
    assert_eq!(eeprom::lower_upper_index(137, &[112, 137, 172]), (true, 1, 1));
    assert_eq!(eeprom::lower_upper_index(150, &[112, 137, 172]), (false, 1, 2));
    assert_eq!(eeprom::lower_upper_index(10, &[112, 137, 172]), (true, 0, 0));
    assert_eq!(eeprom::lower_upper_index(200, &[112, 137, 172]), (true, 2, 2));
    assert_eq!(eeprom::freq2fbin(2437, true), 137);
    assert_eq!(eeprom::freq2fbin(5180, false), 76);
    assert_eq!(eeprom::fbin2freq(76, false), 5180);
    assert_eq!(eeprom::xpd_gains(0x0c, 2), (2, [3, 2, 0, 0]));
    assert_eq!(eeprom::xpd_gains(0x0f, 4), (4, [3, 2, 1, 0]));
    assert_eq!(eeprom::scaled_power(1, 40, 2), 38);
    assert_eq!(eeprom::scaled_power(3, 40, 2), 32);
    assert_eq!(eeprom::scaled_power(7, 4, 2), 0);
}

#[test]
fn power_tables_match_reference() {
    let eep = Eeprom::from_words(Kind::Map4k, eeprom::AR5416_EEPROM_MAGIC, &vectors::EEP_4K).unwrap();
    let ctx = eeprom::ChipCtx {
        srev: Srev::decode(SREV_9285).unwrap(),
        txchainmask: 1,
        rxchainmask: 1,
        ant_div_comb: false,
        original_gain: [0; 22],
    };
    for (freq, tpcrg5, boundaries, pdadc, rate_regs) in vectors::POWER_4K {
        let chan = Chan::new(freq);
        let layout = eeprom::PierLayout { base: eeprom::map4k::CAL_PIER_DATA_2G, stride: 20, vpd_offset: 10, intercepts: 5 };
        let piers = [112, 137, 172];
        let (b, p) = eeprom::gain_boundaries_pdadcs(&eep, chan, layout, &piers, 5, 2, true);
        assert_eq!(b, boundaries, "{freq} boundaries");
        assert_eq!(p, pdadc, "{freq} pdadc");

        let mut sim = Sim::new(SREV_9285, Vec::new());
        let result = eep.set_txpower(&mut sim, &ctx, chan, eeprom::SD_NO_CTL | eeprom::CTL_11G, 2, 40);
        assert!(result.max_power_level > 0 && result.max_power_level <= 63);
        assert_eq!(sim.last(AR_PHY_TPCRG5), Some(tpcrg5), "{freq} TPCRG5");
        for (j, word) in (0..32).map(|j| u32::from_le_bytes([pdadc[4 * j], pdadc[4 * j + 1], pdadc[4 * j + 2], pdadc[4 * j + 3]])).enumerate() {
            assert_eq!(sim.last(AR_PHY_BASE + (672 << 2) + 4 * j as u32), Some(word), "{freq} PDADC word {j}");
        }
        let regs = [AR_PHY_POWER_TX_RATE1, AR_PHY_POWER_TX_RATE2, AR_PHY_POWER_TX_RATE3, AR_PHY_POWER_TX_RATE4, AR_PHY_POWER_TX_RATE5, AR_PHY_POWER_TX_RATE6];
        for (reg, value) in regs.iter().zip(rate_regs) {
            assert_eq!(sim.last(*reg), Some(value), "{freq} {reg:#x}");
        }
        assert_eq!(sim.last(AR_PHY_POWER_TX_RATE_MAX), Some(63));
    }
}

// ---------------------------------------------------------------------------
// Descriptors
// ---------------------------------------------------------------------------

#[test]
fn tx_descriptor_bits() {
    let mut info = TxDescInfo {
        link: 0x1234_5000,
        buf_addr: 0x0abc_d000,
        buf_len: 102,
        pkt_len: 104,
        no_ack: true,
        int_req: true,
        clr_dest_mask: true,
        frame_type: desc::PKT_TYPE_NORMAL,
        txpower: 63,
        dur_update: true,
        ..TxDescInfo::default()
    };
    info.rates[0] = RateSeries { tries: 2, rate: 0x0c, pkt_duration: 0x7f, chain_sel: 1, flags: 0 };
    info.rates[1] = RateSeries { tries: 3, rate: 0x0d, pkt_duration: 0x123, chain_sel: 3, flags: desc::SERIES_HALFGI };
    info.rates[3] = RateSeries { tries: 4, rate: 0x1b, pkt_duration: 300, chain_sel: 1, flags: desc::SERIES_RTS_CTS };
    let d = desc::build_tx(&info);
    assert_eq!(d[0], 0x1234_5000);
    assert_eq!(d[1], 0x0abc_d000);
    // ctl0: length, power 63 << 16, INTREQ, CLRDMASK.
    assert_eq!(d[2], 104 | (63 << 16) | 0x2000_0000 | 0x0100_0000);
    // ctl1: buffer length, NoAck.
    assert_eq!(d[3], 102 | 0x0100_0000);
    // ctl2: tries 2/3/0/4, duration update.
    assert_eq!(d[4], (2 << 16) | (3 << 20) | (4 << 28) | 0x8000);
    // ctl3: rates.
    assert_eq!(d[5], 0x0c | (0x0d << 8) | (0x1b << 24));
    assert_eq!(d[6], 0x7f | (0x123 << 16));
    assert_eq!(d[7], (300 << 16) | 0x8000_0000);
    // ctl7: GI of series 1, chain selects.
    assert_eq!(d[9], (1 << 2) | (3 << 7) | 0x40 | (1 << 17));
    assert_eq!(d[11], 63 << 24);
    assert!(d[14..].iter().all(|&w| w == 0));
}

#[test]
fn tx_status_bits() {
    let mut d = [0u32; desc::TX_WORDS];
    assert_eq!(desc::parse_tx_status(&d), None);
    d[23] = 1 | (2 << 21) | (0x123 << 1);
    d[15] = 0x1 | (3 << 8) | (1 << 4);
    d[19] = 0xd8 << 24;
    let s = desc::parse_tx_status(&d).unwrap();
    assert!(s.acked && !s.excessive_retries);
    assert_eq!((s.final_index, s.long_retries, s.short_retries, s.seqnum, s.ack_rssi), (2, 3, 1, 0x123, -40));
    d[15] = 0x2 | (10 << 8);
    let s = desc::parse_tx_status(&d).unwrap();
    assert!(!s.acked && s.excessive_retries);
    d[15] = 0x4;
    assert!(desc::parse_tx_status(&d).unwrap().fifo_underrun);
}

#[test]
fn rx_descriptor_bits() {
    let d = desc::rx_desc(0x0010_0000, 4092, false);
    assert_eq!((d[0], d[1], d[3]), (0, 0x0010_0000, 4092));
    assert!(desc::parse_rx_status(&d).is_none());

    let mut d = d;
    d[4] = (0x0b << 24) | (30 << 8) | 25; // rate 6M, RSSI chain 0 = 25, chain 1 = 30
    d[5] = 120; // datalen
    d[8] = 28 << 24; // combined RSSI
    d[12] = 0x1 | 0x2 | 0x8000_0000; // done, ok, key miss
    let s = desc::parse_rx_status(&d).unwrap();
    assert_eq!((s.datalen, s.rate, s.rssi, s.rssi_ctl[0], s.rssi_ctl[1]), (120, 0x0b, 28, 25, 30));
    assert!(s.key_miss && !s.is_bad() && s.keyix.is_none());

    d[12] = 0x1 | 0x4; // done, CRC error
    assert!(desc::parse_rx_status(&d).unwrap().crc_error);
    d[12] = 0x1 | 0x10 | (25 << 8); // PHY error 25 (CCK timing)
    assert_eq!(desc::parse_rx_status(&d).unwrap().phy_error, Some(25));
    d[12] = 0x1 | 0x2 | 0x4; // "ok" and CRC: corrupt
    assert!(desc::parse_rx_status(&d).unwrap().corrupt);
    d[12] = 0x1 | 0x2;
    d[4] = 0x95 << 24; // MCS 21: impossible
    assert!(desc::parse_rx_status(&d).unwrap().corrupt);
    d[12] = 0x1 | 0x2 | 0x0004_0000; // post-delimiter CRC: RSSI bad
    d[4] = 0x87 << 24;
    let s = desc::parse_rx_status(&d).unwrap();
    assert_eq!(s.rssi, desc::RSSI_BAD);
    assert_eq!(rate::kbps_of(s.rate), 65_000);
}

#[test]
fn header_lengths_and_padding() {
    assert_eq!(desc::hdrlen(0x0080), 24); // beacon
    assert_eq!(desc::hdrlen(0x0108), 24); // data to DS
    assert_eq!(desc::hdrlen(0x0188), 26); // QoS data
    assert_eq!(desc::hdrlen(0x0388), 32); // QoS 4-address
    assert_eq!(desc::hdrlen(0x8188), 30); // QoS + HT control
    assert_eq!(desc::hdrlen(0x00d4), 10); // ACK
    assert_eq!(desc::hdrlen(0x00b4), 16); // RTS
    assert_eq!(desc::pad_size(0x0188), 2);
    assert_eq!(desc::pad_size(0x0108), 0);

    // QoS data: two pad bytes after the 26-byte header on TX…
    let mut frame = vec![0u8; 40];
    frame[0] = 0x88;
    frame[1] = 0x01;
    for (i, b) in frame.iter_mut().enumerate().skip(2) {
        *b = i as u8;
    }
    let mut buf = [0xeeu8; 64];
    let n = desc::copy_tx_frame(&frame, &mut buf).unwrap();
    assert_eq!(n, 42);
    assert_eq!(&buf[..26], &frame[..26]);
    assert_eq!(&buf[26..28], &[0, 0]);
    assert_eq!(&buf[28..42], &frame[26..]);
    // …and removed (with the FCS) on RX.
    let mut rx = buf[..42].to_vec();
    rx.extend_from_slice(&[1, 2, 3, 4]);
    let mut out = [0u8; 64];
    let m = desc::copy_rx_frame(&rx, &mut out).unwrap();
    assert_eq!(&out[..m], &frame[..]);
    // A beacon has no padding.
    let mut beacon = vec![0x80u8, 0, 0, 0];
    beacon.resize(60, 7);
    let n = desc::copy_tx_frame(&beacon, &mut buf).unwrap();
    assert_eq!(n, 60);
    let too_big = vec![0u8; 100];
    assert!(desc::copy_tx_frame(&too_big, &mut buf).is_none());
}

// ---------------------------------------------------------------------------
// Rates
// ---------------------------------------------------------------------------

#[test]
fn rate_codes_and_air_time() {
    assert_eq!(rate::legacy(2).unwrap().code, 0x1b);
    assert_eq!(rate::legacy(108).unwrap().code, 0x0c);
    assert_eq!(rate::legacy_by_code(0x1e).unwrap().rate_500k, 4); // 2M short preamble
    assert_eq!(rate::kbps_of(0x0c), 54_000);
    assert_eq!(rate::kbps_of(rate::mcs_code(7)), 65_000);
    assert_eq!(rate::kbps_of(rate::mcs_code(15)), 130_000);
    // 1 Mbit/s, 14-byte ACK-sized frame: 10 + 192 + 112.
    assert_eq!(rate::legacy_tx_time(rate::legacy(2).unwrap(), 14, false), 314);
    // 6 Mbit/s, 100 bytes: 16 + 20 + ceil(822/24) * 4 = 36 + 35 * 4.
    assert_eq!(rate::legacy_tx_time(rate::legacy(12).unwrap(), 100, false), 176);
    // MCS 7, 1504 bytes: ceil((12032 + 22) / 260) = 47 symbols.
    assert_eq!(rate::ht_duration(7, 1504), 47 * 4 + 36);
    assert_eq!(rate::lowest(true).code(), 0x1b);
    assert_eq!(rate::lowest(false).code(), 0x0b);
}

#[test]
fn rate_control_climbs_and_falls() {
    let mut rc = RateCtl::new(true, false, 0);
    assert_eq!(rc.current().kbps(), 24_000);
    let s = rc.series(1500, 1);
    assert_eq!(s[0].rate, rate::legacy(48).unwrap().code);
    assert_eq!(s[3].rate, 0x1b);
    assert_eq!((s[0].tries, s[1].tries, s[2].tries, s[3].tries), (2, 2, 2, 4));
    for _ in 0..20 {
        rc.report(true, 0, 0);
    }
    assert_eq!(rc.current().kbps(), 36_000);
    // Delivered only by the second series entry: step down.
    rc.report(true, 1, 2);
    assert_eq!(rc.current().kbps(), 24_000);
    // Two outright failures: down again.
    rc.report(false, 3, 10);
    rc.report(false, 3, 10);
    assert_eq!(rc.current().kbps(), 18_000);
    assert_eq!(rc.failures, 2);

    let ht = RateCtl::new(true, true, 7);
    assert_eq!(ht.current(), TxRate::Mcs(3));
    let s = ht.series(1500, 1);
    assert_eq!([s[0].rate, s[1].rate, s[2].rate, s[3].rate], [0x83, 0x82, 0x81, 0x80]);
    // 5 GHz legacy: no CCK.
    let a = RateCtl::new(false, false, 0);
    assert_eq!(a.series(100, 1)[3].rate, 0x0b);
}

// ---------------------------------------------------------------------------
// Whole sequences
// ---------------------------------------------------------------------------

#[test]
fn ar9285_attach_and_reset() {
    let mut sim = Sim::new(SREV_9285, eeprom_space(Kind::Map4k, &vectors::EEP_4K));
    let mut chip = Chip::init(&mut sim, 0x002b).unwrap();
    assert_eq!(chip.mac, [0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    assert!(chip.mac_from_eeprom);
    assert_eq!((chip.txchainmask, chip.rxchainmask), (1, 1));
    assert!(chip.band_2ghz && !chip.band_5ghz && chip.ht && !chip.sgi20);
    assert_eq!(chip.regdomain, 0x60);
    assert!(sim.log.iter().any(|l| l.contains("MAC AR9285 version 0xc0 revision 2 (PCIe)")), "{:?}", sim.log);
    assert!(sim.log.iter().any(|l| l.contains("EEPROM 4k map: version 14.23")));
    assert!(sim.log.iter().any(|l| l.contains("ar9285Modes_9285_1_2")));

    sim.writes.clear();
    let chan = Chan::new(2437);
    chip.reset(&mut sim, chan).unwrap();
    assert_eq!(sim.last(AR_RTC_PLL_CONTROL), Some(0x142c));
    assert_eq!(sim.last(AR_PHY_SYNTH_CONTROL), Some(0x30a2_7777));
    assert_eq!(sim.last(AR_PHY_MODE), Some(AR_PHY_MODE_DYNAMIC));
    assert_eq!(sim.last(AR_D_GBL_IFS_SLOT), Some(9 * 44));
    assert_eq!(sim.last(AR_D_GBL_IFS_SIFS), Some(8 * 44));
    assert_eq!(sim.last(AR_PCU_TXBUF_CTRL), Some(0x380));
    assert_eq!(sim.last(AR_STA_ID0), Some(0x3322_1100));
    assert_eq!(sim.get(AR_STA_ID1) & 0xffff, 0x5544);
    assert_eq!(sim.last(AR_IER), Some(0));
    assert_eq!(sim.get(AR_PHY_ACTIVE), AR_PHY_ACTIVE_EN);
    assert_eq!(sim.last(AR_PHY_TURBO).unwrap() & AR_PHY_FC_HT_EN, AR_PHY_FC_HT_EN);
    // Initvals: every modes row went out with the 2G HT20 column.
    for row in initvals::AR9285_MODES_9285_1_2.iter() {
        assert!(sim.writes.contains(&(row[0], row[4])), "{:#x}", row[0]);
    }
    for row in initvals::AR9285_COMMON_9285_1_2.iter() {
        assert!(sim.writes.contains(&(row[0], row[1])), "{:#x}", row[0]);
    }
    // Carrier leak calibration ran (CL_CAL_ENABLE set then cleared), IQ
    // calibration started.
    assert!(sim.writes.iter().any(|&(r, v)| r == AR_PHY_CL_CAL_CTL && v & AR_PHY_CL_CAL_ENABLE != 0));
    assert_eq!(chip.cal.iq, crate::calib::CalPhase::Running);
    assert_eq!(chip.clockrate, 44);
    assert_eq!(chip.curchan, Some(chan));

    // Periodic calibration finishes the IQ calibration and reads the NF.
    sim.regs.insert(AR_PHY_CCA, (0x1ff & ((-110i32) as u32)) << 20);
    assert!(chip.calibrate(&mut sim, false));
    assert_eq!(chip.cal.iq, crate::calib::CalPhase::Done);
    assert!(sim.writes.iter().any(|&(r, v)| r == ar_phy_timing_ctrl4(0) && v & AR_PHY_TIMING_CTRL4_IQCORR_ENABLE != 0));
    let _ = chip.calibrate(&mut sim, true);
    assert!(sim.log.iter().any(|l| l.contains("noise floor -110 dBm")), "{:?}", sim.log);
    // -110 is 2 dB above nominal + 6: RSSI is relative to -93 dBm.
    assert_eq!(chip.noise, -93);

    // A second channel, and back: history per channel.
    chip.reset(&mut sim, Chan::new(2412)).unwrap();
    assert_eq!(sim.last(AR_PHY_SYNTH_CONTROL), Some(0x30a0_cccc));
    chip.reset(&mut sim, chan).unwrap();
    assert!(chip.cal.measured().any(|(f, nf)| f == 2437 && nf == -110));
}

#[test]
fn rx_and_tx_dma_helpers() {
    let mut sim = Sim::new(SREV_9285, Vec::new());
    let chip_filter = RX_FILTER_UCAST | RX_FILTER_BCAST | RX_FILTER_MCAST | RX_FILTER_BEACON;
    let mut chip = Chip::init(&mut Sim::new(SREV_9285, eeprom_space(Kind::Map4k, &vectors::EEP_4K)), 0x002b).unwrap();
    chip.start_rx(&mut sim, 0x0020_0000, chip_filter);
    assert_eq!(sim.last(AR_RXDP), Some(0x0020_0000));
    assert_eq!(sim.last(AR_CR), Some(AR_CR_RXE));
    assert_eq!(sim.last(AR_RX_FILTER), Some(chip_filter));
    assert_eq!(sim.get(AR_DIAG_SW) & (AR_DIAG_RX_DIS | AR_DIAG_RX_ABORT), 0);
    assert!(Chip::stop_rx(&mut sim));
    assert_eq!(sim.last(AR_RX_FILTER), Some(0));
    Chip::put_tx_buf(&mut sim, chip::DATA_QUEUE, 0x0030_0000);
    Chip::tx_start(&mut sim, chip::DATA_QUEUE);
    assert_eq!(sim.last(ar_qtxdp(1)), Some(0x0030_0000));
    assert_eq!(sim.last(AR_Q_TXE), Some(1 << 1));
    chip.set_bssid(&mut sim, [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff], 5);
    assert_eq!(sim.last(AR_BSS_ID0), Some(0xddcc_bbaa));
    assert_eq!(sim.last(AR_BSS_ID1), Some(0xffee | (5 << 16)));
    Chip::clear_keycache(&mut sim);
    assert_eq!(sim.last(ar_keytable(127) + 20), Some(AR_KEYTABLE_TYPE_CLR));
    assert!(chip.raise_tx_trigger(&mut sim));
}

#[test]
fn ar9280_dual_band_attach_and_resets() {
    let map = blank_map(Kind::Def, eeprom::AR5416_OPFLAGS_11A | eeprom::AR5416_OPFLAGS_11G, 3);
    let mut sim = Sim::new(SREV_9280, eeprom_space(Kind::Def, &map));
    let mut chip = Chip::init(&mut sim, 0x002a).unwrap();
    assert!(chip.band_2ghz && chip.band_5ghz && chip.fast_clock);
    assert_eq!((chip.txchainmask, chip.rxchainmask), (3, 3));
    assert_eq!(chip.ini.tx_gain.unwrap().1, "ar9280Modes_original_tx_gain_9280_2");
    assert_eq!(chip.ini.rx_gain.unwrap().1, "ar9280Modes_backoff_23db_rxgain_9280_2");
    chip.reset(&mut sim, Chan::new(2412)).unwrap();
    assert_eq!(sim.last(AR_PHY_RX_CHAINMASK), Some(3));
    sim.writes.clear();
    chip.reset(&mut sim, Chan::new(5180)).unwrap();
    // 5 GHz with the 44 MHz fast clock: PLL as at 2.4 GHz, fast-clock
    // initvals, dynamic CCK disabled.
    assert_eq!(sim.last(AR_RTC_PLL_CONTROL), Some(0x142c));
    assert_eq!(sim.last(AR_PHY_MODE), Some(AR_PHY_MODE_DYNAMIC | AR_PHY_MODE_DYN_CCK_DISABLE));
    for row in initvals::AR9280_MODES_FAST_CLOCK_9280_2.iter() {
        assert!(sim.writes.contains(&(row[0], row[1])));
    }
    assert_eq!(chip.clockrate, 44);
    assert_eq!(sim.last(AR_PHY_SYNTH_CONTROL), Some((3 << 26) | (259 << 17)));
}

#[test]
fn ar9287_attach_and_reset() {
    let mut map = blank_map(Kind::Ar9287, eeprom::AR5416_OPFLAGS_11G, 3);
    // Open-loop power control on; fix the checksum again.
    let old = map[15];
    map[15] = (map[15] & 0x00ff) | (1 << 8);
    map[1] ^= old ^ map[15];
    let mut sim = Sim::new(SREV_9287, eeprom_space(Kind::Ar9287, &map));
    let mut chip = Chip::init(&mut sim, 0x002e).unwrap();
    assert!(chip.sgi20);
    assert_eq!(chip.eep.get(Param::OlPwrCtrl), 1);
    chip.reset(&mut sim, Chan::new(2484)).unwrap();
    // Channel 14: the Japan CCK filter rows, 117 MHz async-FIFO clock.
    for row in initvals::AR9287_COMMON_JAPAN_2484_CCK_FIR_COEFF_9287_1_1.iter() {
        assert!(sim.writes.contains(&(row[0], row[1])));
    }
    assert_eq!(chip.clockrate, 117);
    assert_eq!(sim.last(AR_D_GBL_IFS_EIFS), Some(363 * 117));
}

#[test]
fn unsupported_and_dead_cards() {
    let mut sim = Sim::new(0x001c_00ff, Vec::new());
    let err = Chip::init(&mut sim, 0x0030).err().unwrap();
    assert!(matches!(err, InitError::Unsupported { family: Some(Family::Ar9003), .. }));
    assert!(alloc::format!("{err}").contains("AR9380 family: not supported yet"));
    let mut sim = Sim::new(0, Vec::new());
    sim.regs.insert(AR_SREV, u32::MAX);
    assert_eq!(Chip::init(&mut sim, 0x002b).err(), Some(InitError::NoResponse));
    // EEPROM with a bad checksum stops the attach with a reason.
    let mut bad = vectors::EEP_4K;
    bad[50] ^= 1;
    let mut sim = Sim::new(SREV_9285, eeprom_space(Kind::Map4k, &bad));
    assert!(matches!(Chip::init(&mut sim, 0x002b), Err(InitError::Eeprom(EepromError::BadChecksum { .. }))));
}
