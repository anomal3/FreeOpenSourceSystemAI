//! The 4k map of AR9285 (`eeprom_4k.c`, `struct ar5416_eeprom_4k`).

use super::{
    AR5416_EEP_MINOR_VER_2, AR5416_EEP_MINOR_VER_3, ChipCtx, Eeprom, MAX_RATE_POWER, Param, PierLayout, RateTargets,
    TxPower, cap_rates, gain_boundaries_pdadcs, power_per_rate_table, rate_index, target_powers, tpcrg5, write_pd_gains,
    write_pdadc, write_rate_powers, xpd_gains,
};
use crate::chan::Chan;
use crate::hw::{Hw, HwExt};
use crate::regs::*;

/// Byte offsets in the map.
pub const MODAL: usize = 52;
pub const CAL_FREQ_PIER_2G: usize = 120;
pub const CAL_PIER_DATA_2G: usize = 123;
pub const CAL_TARGET_POWER_CCK: usize = 183;
pub const CAL_TARGET_POWER_2G: usize = 198;
pub const CAL_TARGET_POWER_2G_HT20: usize = 213;
pub const CTL_INDEX: usize = 267;
pub const CTL_DATA: usize = 279;
/// `AR5416_EEP4K_NUM_2G_CAL_PIERS`.
const NUM_PIERS: usize = 3;
const NUM_CTLS: usize = 12;
const NUM_BAND_EDGES: usize = 4;

// Modal header fields (offsets from MODAL).
const ANT_CTRL_CHAIN0: usize = 0;
const ANT_CTRL_COMMON: usize = 4;
const ANTENNA_GAIN_CH0: usize = 8;
const SWITCH_SETTLING: usize = 9;
const TXRX_ATTEN_CH0: usize = 10;
const RXTX_MARGIN_CH0: usize = 11;
const ADC_DESIRED_SIZE: usize = 12;
const TX_END_TO_XPA_OFF: usize = 15;
const TX_END_TO_RX_ON: usize = 16;
const TX_FRAME_TO_XPA_ON: usize = 17;
const THRESH62: usize = 18;
const NOISE_FLOOR_THRESH_CH0: usize = 19;
const XPD_GAIN: usize = 20;
const IQ_CAL_I_CH0: usize = 22;
const IQ_CAL_Q_CH0: usize = 23;
const PD_GAIN_OVERLAP: usize = 24;
const OB_01: usize = 25;
const DB1_01: usize = 26;
const TX_FRAME_TO_DATA_START: usize = 28;
const TX_FRAME_TO_PA_ON: usize = 29;
const BSW_ATTEN0: usize = 31;
const BSW_MARGIN0: usize = 32;
const XATTEN2_DB0: usize = 34;
const XATTEN2_MARGIN0: usize = 35;
const DB2_01: usize = 36;
const VERSION: usize = 37;
const OB_23: usize = 38;
const OB4_ANTDIV1: usize = 39;
const DB1_23: usize = 40;
const DB1_4_ANTDIV2: usize = 41;
const DB2_23: usize = 42;
const DB2_4: usize = 43;
const BB_SCALE_SMRT_ANTENNA: usize = 46;
/// `txGainType` of the base header.
const TX_GAIN_TYPE: usize = 31;

fn m(eep: &Eeprom, field: usize) -> u8 {
    eep.u8_at(MODAL + field)
}

fn lo(eep: &Eeprom, field: usize) -> u8 {
    m(eep, field) & 0x0f
}

fn hi(eep: &Eeprom, field: usize) -> u8 {
    m(eep, field) >> 4
}

/// `ath9k_hw_4k_get_eeprom`.
#[must_use]
pub fn get(eep: &Eeprom, param: Param) -> u32 {
    match param {
        Param::NfThresh2 => u32::from(m(eep, NOISE_FLOOR_THRESH_CH0)),
        Param::Reg0 => u32::from(eep.reg_domain()),
        Param::OpCap => u32::from(eep.u16_at(24)),
        Param::OpMode => u32::from(eep.op_cap_flags()),
        Param::RfSilent => u32::from(eep.u16_at(20)),
        Param::TxMask => u32::from(eep.tx_mask()),
        Param::RxMask => u32::from(eep.rx_mask()),
        Param::FracN5g => 0,
        Param::PwrTableOffset => super::PWR_TABLE_OFFSET_DB as u32,
        Param::ModalVer => u32::from(m(eep, VERSION)),
        Param::AntDivCtl1 => u32::from(hi(eep, OB4_ANTDIV1)),
        Param::TxGainType => u32::from(eep.u8_at(TX_GAIN_TYPE)),
        Param::AntennaGain2g => u32::from(m(eep, ANTENNA_GAIN_CH0)),
        _ => 0,
    }
}

/// `ath9k_hw_4k_set_gain`.
fn set_gain<H: Hw + ?Sized>(eep: &Eeprom, hw: &mut H, mut tx_rx_atten: u8) {
    hw.rmw(AR_PHY_SWITCH_CHAIN_0, eep.u32_at(MODAL + ANT_CTRL_CHAIN0), 0);
    hw.rmw(
        ar_phy_timing_ctrl4(0),
        AR_PHY_TIMING_CTRL4_IQCORR_Q_I_COFF.sm(u32::from(m(eep, IQ_CAL_I_CH0)))
            | AR_PHY_TIMING_CTRL4_IQCORR_Q_Q_COFF.sm(u32::from(m(eep, IQ_CAL_Q_CH0))),
        AR_PHY_TIMING_CTRL4_IQCORR_Q_Q_COFF.mask | AR_PHY_TIMING_CTRL4_IQCORR_Q_I_COFF.mask,
    );
    if eep.minor() >= AR5416_EEP_MINOR_VER_3 {
        tx_rx_atten = m(eep, TXRX_ATTEN_CH0);
        for offset in [0, 0x1000] {
            hw.rmw_field(AR_PHY_GAIN_2GHZ + offset, AR_PHY_GAIN_2GHZ_XATTEN1_MARGIN, u32::from(m(eep, BSW_MARGIN0)));
            hw.rmw_field(AR_PHY_GAIN_2GHZ + offset, AR_PHY_GAIN_2GHZ_XATTEN1_DB, u32::from(m(eep, BSW_ATTEN0)));
            hw.rmw_field(AR_PHY_GAIN_2GHZ + offset, AR_PHY_GAIN_2GHZ_XATTEN2_MARGIN, u32::from(m(eep, XATTEN2_MARGIN0)));
            hw.rmw_field(AR_PHY_GAIN_2GHZ + offset, AR_PHY_GAIN_2GHZ_XATTEN2_DB, u32::from(m(eep, XATTEN2_DB0)));
        }
    }
    for offset in [0, 0x1000] {
        hw.rmw_field(AR_PHY_RXGAIN + offset, AR9280_PHY_RXGAIN_TXRX_ATTEN, u32::from(tx_rx_atten));
        hw.rmw_field(AR_PHY_RXGAIN + offset, AR9280_PHY_RXGAIN_TXRX_MARGIN, u32::from(m(eep, RXTX_MARGIN_CH0)));
    }
}

/// `ath9k_hw_4k_set_board_values`.
pub fn set_board_values<H: Hw + ?Sized>(eep: &Eeprom, hw: &mut H, ctx: &ChipCtx, _chan: Chan) {
    hw.write(AR_PHY_SWITCH_COM, eep.u32_at(MODAL + ANT_CTRL_COMMON));
    set_gain(eep, hw, 23);

    let version = m(eep, VERSION);
    if version >= 3 {
        let ant_div_control1 = u32::from(hi(eep, OB4_ANTDIV1));
        let ant_div_control2 = u32::from(hi(eep, DB1_4_ANTDIV2));
        let mut reg = hw.read(AR_PHY_MULTICHAIN_GAIN_CTL);
        reg &= !AR_PHY_9285_ANT_DIV_CTL_ALL;
        reg |= AR_PHY_9285_ANT_DIV_CTL.sm(ant_div_control1);
        reg |= AR_PHY_9285_ANT_DIV_ALT_LNACONF.sm(ant_div_control2);
        reg |= AR_PHY_9285_ANT_DIV_MAIN_LNACONF.sm(ant_div_control2 >> 2);
        reg |= AR_PHY_9285_ANT_DIV_ALT_GAINTB.sm(ant_div_control1 >> 1);
        reg |= AR_PHY_9285_ANT_DIV_MAIN_GAINTB.sm(ant_div_control1 >> 2);
        hw.write(AR_PHY_MULTICHAIN_GAIN_CTL, reg);
        let _ = hw.read(AR_PHY_MULTICHAIN_GAIN_CTL);
        let mut reg = hw.read(AR_PHY_CCK_DETECT);
        reg &= !AR_PHY_CCK_DETECT_BB_ENABLE_ANT_FAST_DIV.mask;
        reg |= AR_PHY_CCK_DETECT_BB_ENABLE_ANT_FAST_DIV.sm(ant_div_control1 >> 3);
        hw.write(AR_PHY_CCK_DETECT, reg);
        let _ = hw.read(AR_PHY_CCK_DETECT);
        if ctx.ant_div_comb {
            // Diversity combining: MAIN = LNA1, ALT = LNA2 to start with.
            let mut reg = hw.read(AR_PHY_MULTICHAIN_GAIN_CTL);
            reg &= !(AR_PHY_9285_ANT_DIV_MAIN_LNACONF.mask | AR_PHY_9285_ANT_DIV_ALT_LNACONF.mask);
            reg |= 2 << AR_PHY_9285_ANT_DIV_MAIN_LNACONF.shift; // ATH_ANT_DIV_COMB_LNA1
            reg |= 1 << AR_PHY_9285_ANT_DIV_ALT_LNACONF.shift; // ATH_ANT_DIV_COMB_LNA2
            reg &= !AR_PHY_9285_FAST_DIV_BIAS;
            hw.write(AR_PHY_MULTICHAIN_GAIN_CTL, reg);
        }
    }

    let (ob, db1, db2): ([u8; 5], [u8; 5], [u8; 5]) = if version >= 2 {
        (
            [lo(eep, OB_01), hi(eep, OB_01), lo(eep, OB_23), hi(eep, OB_23), lo(eep, OB4_ANTDIV1)],
            [lo(eep, DB1_01), hi(eep, DB1_01), lo(eep, DB1_23), hi(eep, DB1_23), lo(eep, DB1_4_ANTDIV2)],
            [lo(eep, DB2_01), hi(eep, DB2_01), lo(eep, DB2_23), hi(eep, DB2_23), lo(eep, DB2_4)],
        )
    } else if version == 1 {
        let (o1, d11, d21) = (hi(eep, OB_01), hi(eep, DB1_01), hi(eep, DB2_01));
        ([lo(eep, OB_01), o1, o1, o1, o1], [lo(eep, DB1_01), d11, d11, d11, d11], [lo(eep, DB2_01), d21, d21, d21, d21])
    } else {
        // Version 0: db2 takes db1_0, as in Linux.
        let (o, d) = (lo(eep, OB_01), lo(eep, DB1_01));
        ([o; 5], [d; 5], [d; 5])
    };

    let ob_fields = [AR9285_AN_RF2G3_OB_0, AR9285_AN_RF2G3_OB_1, AR9285_AN_RF2G3_OB_2, AR9285_AN_RF2G3_OB_3, AR9285_AN_RF2G3_OB_4];
    for (field, value) in ob_fields.iter().zip(ob) {
        hw.analog_shift_rmw(AR9285_AN_RF2G3, *field, u32::from(value));
    }
    hw.analog_shift_rmw(AR9285_AN_RF2G3, AR9285_AN_RF2G3_DB1_0, u32::from(db1[0]));
    hw.analog_shift_rmw(AR9285_AN_RF2G3, AR9285_AN_RF2G3_DB1_1, u32::from(db1[1]));
    hw.analog_shift_rmw(AR9285_AN_RF2G3, AR9285_AN_RF2G3_DB1_2, u32::from(db1[2]));
    hw.analog_shift_rmw(AR9285_AN_RF2G4, AR9285_AN_RF2G4_DB1_3, u32::from(db1[3]));
    hw.analog_shift_rmw(AR9285_AN_RF2G4, AR9285_AN_RF2G4_DB1_4, u32::from(db1[4]));
    let db2_fields = [AR9285_AN_RF2G4_DB2_0, AR9285_AN_RF2G4_DB2_1, AR9285_AN_RF2G4_DB2_2, AR9285_AN_RF2G4_DB2_3, AR9285_AN_RF2G4_DB2_4];
    for (field, value) in db2_fields.iter().zip(db2) {
        hw.analog_shift_rmw(AR9285_AN_RF2G4, *field, u32::from(value));
    }

    hw.rmw_field(AR_PHY_SETTLING, AR_PHY_SETTLING_SWITCH, u32::from(m(eep, SWITCH_SETTLING)));
    hw.rmw_field(AR_PHY_DESIRED_SZ, AR_PHY_DESIRED_SZ_ADC, u32::from(m(eep, ADC_DESIRED_SIZE)));
    let xpa_off = u32::from(m(eep, TX_END_TO_XPA_OFF));
    let xpa_on = u32::from(m(eep, TX_FRAME_TO_XPA_ON));
    hw.rmw(
        AR_PHY_RF_CTL4,
        AR_PHY_RF_CTL4_TX_END_XPAA_OFF.sm(xpa_off)
            | AR_PHY_RF_CTL4_TX_END_XPAB_OFF.sm(xpa_off)
            | AR_PHY_RF_CTL4_FRAME_XPAA_ON.sm(xpa_on)
            | AR_PHY_RF_CTL4_FRAME_XPAB_ON.sm(xpa_on),
        0,
    );
    hw.rmw_field(AR_PHY_RF_CTL3, AR_PHY_TX_END_TO_A2_RX_ON, u32::from(m(eep, TX_END_TO_RX_ON)));
    hw.rmw_field(AR_PHY_CCA, AR9280_PHY_CCA_THRESH62, u32::from(m(eep, THRESH62)));
    hw.rmw_field(AR_PHY_EXT_CCA0, AR_PHY_EXT_CCA0_THRESH62, u32::from(m(eep, THRESH62)));
    if eep.minor() >= AR5416_EEP_MINOR_VER_2 {
        hw.rmw_field(AR_PHY_RF_CTL2, AR_PHY_TX_END_DATA_START, u32::from(m(eep, TX_FRAME_TO_DATA_START)));
        hw.rmw_field(AR_PHY_RF_CTL2, AR_PHY_TX_END_PA_ON, u32::from(m(eep, TX_FRAME_TO_PA_ON)));
    }
    // (HT40 switch settling: never, channels are HT20.)

    let bb_desired_scale = u32::from(m(eep, BB_SCALE_SMRT_ANTENNA) & 0x1f);
    if eep.u8_at(TX_GAIN_TYPE) == 0 && bb_desired_scale != 0 {
        let mask = (1 << 0) | (1 << 5) | (1 << 10) | (1 << 15) | (1 << 20) | (1 << 25);
        let (pwrctrl, clr) = (mask * bb_desired_scale, mask * 0x1f);
        hw.rmw(AR_PHY_TX_PWRCTRL8, pwrctrl, clr);
        hw.rmw(AR_PHY_TX_PWRCTRL10, pwrctrl, clr);
        hw.rmw(AR_PHY_CH0_TX_PWRCTRL12, pwrctrl, clr);
        let mask = (1 << 0) | (1 << 5) | (1 << 15);
        hw.rmw(AR_PHY_TX_PWRCTRL9, mask * bb_desired_scale, mask * 0x1f);
        let mask = (1 << 0) | (1 << 5);
        hw.rmw(AR_PHY_CH0_TX_PWRCTRL11, mask * bb_desired_scale, mask * 0x1f);
        hw.rmw(AR_PHY_CH0_TX_PWRCTRL13, mask * bb_desired_scale, mask * 0x1f);
    }
}

/// `ath9k_hw_set_4k_power_cal_table`.
fn power_cal_table<H: Hw + ?Sized>(eep: &Eeprom, hw: &mut H, chan: Chan) {
    let overlap = if eep.minor() >= AR5416_EEP_MINOR_VER_2 {
        u16::from(m(eep, PD_GAIN_OVERLAP))
    } else {
        AR_PHY_TPCRG5_PD_GAIN_OVERLAP.ms(hw.read(AR_PHY_TPCRG5)) as u16
    };
    let piers: [u8; NUM_PIERS] = core::array::from_fn(|i| eep.u8_at(CAL_FREQ_PIER_2G + i));
    let (n, values) = xpd_gains(m(eep, XPD_GAIN), 2);
    write_pd_gains(hw, n, &values, false);

    // One chain.
    if eep.tx_mask() & 1 != 0 {
        let layout = PierLayout { base: CAL_PIER_DATA_2G, stride: 20, vpd_offset: 10, intercepts: 5 };
        let (boundaries, pdadc) = gain_boundaries_pdadcs(eep, chan, layout, &piers, overlap, n, true);
        hw.write(AR_PHY_TPCRG5, tpcrg5(overlap, &boundaries));
        write_pdadc(hw, 0, &pdadc);
    }
}

/// `ath9k_hw_4k_set_txpower` (HT20, TPC off).
pub fn set_txpower<H: Hw + ?Sized>(
    eep: &Eeprom,
    hw: &mut H,
    ctx: &ChipCtx,
    chan: Chan,
    cfg_ctl: u16,
    antenna_reduction: u16,
    power_limit: u16,
) -> TxPower {
    let mut rates = [0i16; rate_index::SIZE];
    // The 4k map asks for four OFDM target entries out of three (Linux
    // passes AR5416_NUM_2G_20_TARGET_POWERS); the fourth read lands in the
    // HT20 targets, as there.
    let targets = RateTargets {
        cck: target_powers(eep, chan, CAL_TARGET_POWER_CCK, 5, 3, 4),
        ofdm: target_powers(eep, chan, CAL_TARGET_POWER_2G, 5, 4, 4),
        ht20: target_powers(eep, chan, CAL_TARGET_POWER_2G_HT20, 9, 4, 8),
    };
    // 4k: scaledPower = powerLimit - antenna reduction (no chain reduction).
    let scaled = power_limit.wrapping_sub(antenna_reduction).min(MAX_RATE_POWER);
    power_per_rate_table(eep, chan, &targets, CTL_INDEX, NUM_CTLS, CTL_DATA, 8, 8, NUM_BAND_EDGES, ctx.txchainmask, cfg_ctl, scaled, &mut rates);
    power_cal_table(eep, hw, chan);
    let max_power_level = cap_rates(&mut rates);
    for r in &mut rates {
        *r -= super::PWR_TABLE_OFFSET_DB * 2;
    }
    write_rate_powers(hw, &rates, true, 0);
    hw.write(AR_PHY_POWER_TX_RATE_MAX, u32::from(MAX_RATE_POWER));
    TxPower { max_power_level, init_pdadc: None }
}
