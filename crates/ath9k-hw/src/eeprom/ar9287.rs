//! The AR9287 map (`eeprom_9287.c`, `struct ar9287_eeprom`): two chains,
//! 2.4 GHz, usually open-loop power control.

use super::{
    AR9287_EEP_MINOR_VER_2, ChipCtx, Eeprom, MAX_RATE_POWER, NUM_PDADC_VALUES, Param, PierLayout, RateTargets, TxPower,
    cap_rates, freq2fbin, gain_boundaries_pdadcs, lower_upper_index, power_per_rate_table, rate_index, scaled_power,
    target_powers, tpcrg5, write_pd_gains, write_pdadc, write_rate_powers, xpd_gains,
};
use crate::chan::Chan;
use crate::hw::{Hw, HwExt};
use crate::regs::*;

/// Base header fields.
const DEVICE_TYPE: usize = 30;
const OPEN_LOOP_PWR_CNTL: usize = 31;
const PWR_TABLE_OFFSET: usize = 32;
const TEMP_SENS_SLOPE: usize = 33;

pub const MODAL: usize = 96;
const CAL_FREQ_PIER_2G: usize = 195;
const CAL_PIER_DATA_2G: usize = 198;
const CAL_TARGET_POWER_CCK: usize = 438;
const CAL_TARGET_POWER_2G: usize = 453;
const CAL_TARGET_POWER_2G_HT20: usize = 468;
const CTL_INDEX: usize = 522;
const CTL_DATA: usize = 534;
const NUM_PIERS: usize = 3;
const NUM_CTLS: usize = 12;
/// `AR9287_PWR_TABLE_OFFSET_DB`.
const PWR_TABLE_OFFSET_DB: i16 = -5;
/// Bytes of the `cal_data_per_freq_ar9287_u` union.
const PIER_UNION_SIZE: usize = 40;

// Modal header fields.
const ANT_CTRL_CHAIN: usize = 0;
const ANT_CTRL_COMMON: usize = 8;
const ANTENNA_GAIN_CH: usize = 12;
const SWITCH_SETTLING: usize = 14;
const TXRX_ATTEN_CH: usize = 15;
const RXTX_MARGIN_CH: usize = 17;
const ADC_DESIRED_SIZE: usize = 19;
const TX_END_TO_XPA_OFF: usize = 20;
const TX_END_TO_RX_ON: usize = 21;
const TX_FRAME_TO_XPA_ON: usize = 22;
const THRESH62: usize = 23;
const NOISE_FLOOR_THRESH_CH: usize = 24;
const XPD_GAIN: usize = 26;
const IQ_CAL_I_CH: usize = 28;
const IQ_CAL_Q_CH: usize = 30;
const PD_GAIN_OVERLAP: usize = 32;
const XPA_BIAS_LVL: usize = 33;
const TX_FRAME_TO_DATA_START: usize = 34;
const TX_FRAME_TO_PA_ON: usize = 35;
const BSW_ATTEN: usize = 37;
const BSW_MARGIN: usize = 39;
const DB1: usize = 43;
const DB2: usize = 44;
const OB_CCK: usize = 45;
const OB_PSK: usize = 46;
const OB_QAM: usize = 47;
const OB_PAL_OFF: usize = 48;

fn m(eep: &Eeprom, field: usize) -> u8 {
    eep.u8_at(MODAL + field)
}

/// `ath9k_hw_ar9287_get_eeprom`.
#[must_use]
pub fn get(eep: &Eeprom, param: Param) -> u32 {
    match param {
        Param::NfThresh2 => m(eep, NOISE_FLOOR_THRESH_CH) as i8 as u32,
        Param::Reg0 => u32::from(eep.reg_domain()),
        Param::OpCap => u32::from(eep.u16_at(24)),
        Param::OpMode => u32::from(eep.op_cap_flags()),
        Param::RfSilent => u32::from(eep.u16_at(20)),
        Param::TxMask => u32::from(eep.tx_mask()),
        Param::RxMask => u32::from(eep.rx_mask()),
        Param::OlPwrCtrl => u32::from(eep.u8_at(OPEN_LOOP_PWR_CNTL)),
        Param::TempSenseSlope if eep.minor() >= AR9287_EEP_MINOR_VER_2 => eep.u8_at(TEMP_SENS_SLOPE) as i8 as u32,
        Param::AntennaGain2g => u32::from(m(eep, ANTENNA_GAIN_CH).max(m(eep, ANTENNA_GAIN_CH + 1))),
        _ => 0,
    }
}

/// `deviceType` (for the log).
#[must_use]
pub fn device_type(eep: &Eeprom) -> u8 {
    eep.u8_at(DEVICE_TYPE)
}

/// `ath9k_hw_ar9287_set_board_values`.
pub fn set_board_values<H: Hw + ?Sized>(eep: &Eeprom, hw: &mut H, _ctx: &ChipCtx, _chan: Chan) {
    hw.write(AR_PHY_SWITCH_COM, eep.u32_at(MODAL + ANT_CTRL_COMMON));
    for i in 0..2usize {
        let off = i as u32 * 0x1000;
        hw.write(AR_PHY_SWITCH_CHAIN_0 + off, eep.u32_at(MODAL + ANT_CTRL_CHAIN + 4 * i));
        let tc4 = hw.read(ar_phy_timing_ctrl4(0) + off);
        hw.write(
            ar_phy_timing_ctrl4(0) + off,
            (tc4 & !(AR_PHY_TIMING_CTRL4_IQCORR_Q_Q_COFF.mask | AR_PHY_TIMING_CTRL4_IQCORR_Q_I_COFF.mask))
                | AR_PHY_TIMING_CTRL4_IQCORR_Q_I_COFF.sm(m(eep, IQ_CAL_I_CH + i) as i8 as u32)
                | AR_PHY_TIMING_CTRL4_IQCORR_Q_Q_COFF.sm(m(eep, IQ_CAL_Q_CH + i) as i8 as u32),
        );
        hw.rmw_field(AR_PHY_GAIN_2GHZ + off, AR_PHY_GAIN_2GHZ_XATTEN1_MARGIN, u32::from(m(eep, BSW_MARGIN + i)));
        hw.rmw_field(AR_PHY_GAIN_2GHZ + off, AR_PHY_GAIN_2GHZ_XATTEN1_DB, u32::from(m(eep, BSW_ATTEN + i)));
        hw.rmw_field(AR_PHY_RXGAIN + off, AR9280_PHY_RXGAIN_TXRX_ATTEN, u32::from(m(eep, TXRX_ATTEN_CH + i)));
        hw.rmw_field(AR_PHY_RXGAIN + off, AR9280_PHY_RXGAIN_TXRX_MARGIN, u32::from(m(eep, RXTX_MARGIN_CH + i)));
    }
    hw.rmw_field(AR_PHY_SETTLING, AR_PHY_SETTLING_SWITCH, u32::from(m(eep, SWITCH_SETTLING)));
    hw.rmw_field(AR_PHY_DESIRED_SZ, AR_PHY_DESIRED_SZ_ADC, m(eep, ADC_DESIRED_SIZE) as i8 as u32);
    let xpa_off = u32::from(m(eep, TX_END_TO_XPA_OFF));
    let xpa_on = u32::from(m(eep, TX_FRAME_TO_XPA_ON));
    hw.write(
        AR_PHY_RF_CTL4,
        AR_PHY_RF_CTL4_TX_END_XPAA_OFF.sm(xpa_off)
            | AR_PHY_RF_CTL4_TX_END_XPAB_OFF.sm(xpa_off)
            | AR_PHY_RF_CTL4_FRAME_XPAA_ON.sm(xpa_on)
            | AR_PHY_RF_CTL4_FRAME_XPAB_ON.sm(xpa_on),
    );
    hw.rmw_field(AR_PHY_RF_CTL3, AR_PHY_TX_END_TO_A2_RX_ON, u32::from(m(eep, TX_END_TO_RX_ON)));
    hw.rmw_field(AR_PHY_CCA, AR9280_PHY_CCA_THRESH62, u32::from(m(eep, THRESH62)));
    hw.rmw_field(AR_PHY_EXT_CCA0, AR_PHY_EXT_CCA0_THRESH62, u32::from(m(eep, THRESH62)));

    let ob_db = AR9287_AN_RF2G3_DB1.sm(u32::from(m(eep, DB1)))
        | AR9287_AN_RF2G3_DB2.sm(u32::from(m(eep, DB2)))
        | AR9287_AN_RF2G3_OB_CCK.sm(u32::from(m(eep, OB_CCK)))
        | AR9287_AN_RF2G3_OB_PSK.sm(u32::from(m(eep, OB_PSK)))
        | AR9287_AN_RF2G3_OB_QAM.sm(u32::from(m(eep, OB_QAM)))
        | AR9287_AN_RF2G3_OB_PAL_OFF.sm(u32::from(m(eep, OB_PAL_OFF)));
    let clear = AR9287_AN_RF2G3_DB1.mask
        | AR9287_AN_RF2G3_DB2.mask
        | AR9287_AN_RF2G3_OB_CCK.mask
        | AR9287_AN_RF2G3_OB_PSK.mask
        | AR9287_AN_RF2G3_OB_QAM.mask
        | AR9287_AN_RF2G3_OB_PAL_OFF.mask;
    for reg in [AR9287_AN_RF2G3_CH0, AR9287_AN_RF2G3_CH1] {
        let value = hw.read(reg);
        hw.analog_shift_write(reg, (value & !clear) | ob_db);
    }
    hw.rmw_field(AR_PHY_RF_CTL2, AR_PHY_TX_END_DATA_START, u32::from(m(eep, TX_FRAME_TO_DATA_START)));
    hw.rmw_field(AR_PHY_RF_CTL2, AR_PHY_TX_END_PA_ON, u32::from(m(eep, TX_FRAME_TO_PA_ON)));
    hw.analog_shift_rmw(AR9287_AN_TOP2, AR9287_AN_TOP2_XPABIAS_LVL, u32::from(m(eep, XPA_BIAS_LVL)));
}

/// `ath9k_hw_set_ar9287_power_cal_table`.
fn power_cal_table<H: Hw + ?Sized>(eep: &Eeprom, hw: &mut H, chan: Chan) -> Option<u32> {
    let overlap = if eep.minor() >= AR9287_EEP_MINOR_VER_2 {
        u16::from(m(eep, PD_GAIN_OVERLAP))
    } else {
        AR_PHY_TPCRG5_PD_GAIN_OVERLAP.ms(hw.read(AR_PHY_TPCRG5)) as u16
    };
    let piers: [u8; NUM_PIERS] = core::array::from_fn(|i| eep.u8_at(CAL_FREQ_PIER_2G + i));
    let olc = get(eep, Param::OlPwrCtrl) != 0;
    let mut init_pdadc = None;
    if olc {
        // calPierData2G[0] as cal_data_op_loop: vpdPdg[0][0].
        init_pdadc = Some(u32::from(eep.u8_at(CAL_PIER_DATA_2G + 10)));
    }
    let (n, values) = xpd_gains(m(eep, XPD_GAIN), 4);
    write_pd_gains(hw, n, &values, true);

    let pwr_table_offset = i16::from(eep.u8_at(PWR_TABLE_OFFSET) as i8);
    for i in 0..2u32 {
        let off = i * 0x1000;
        if eep.tx_mask() & (1 << i) == 0 {
            continue;
        }
        let chain_base = CAL_PIER_DATA_2G + i as usize * NUM_PIERS * PIER_UNION_SIZE;
        let mut pdadc = [0u8; NUM_PDADC_VALUES];
        let mut boundaries = [0u16; 4];
        if olc {
            // ar9287_eeprom_get_tx_gain_index + ar9287_eeprom_olpc_set_pdadcs
            let num = piers.iter().position(|&p| p == super::BCHAN_UNUSED).unwrap_or(NUM_PIERS);
            let (matched, idx_l, idx_r) = lower_upper_index(freq2fbin(chan.freq, true), &piers[..num]);
            let pwr0 = |idx: usize| i32::from(eep.u8_at(chain_base + idx * PIER_UNION_SIZE) as i8);
            let tx_power = (if matched { pwr0(idx_l) } else { (pwr0(idx_l) + pwr0(idx_r)) / 2 }) as i8;
            for reg in [AR_PHY_TX_PWRCTRL6_0, AR_PHY_TX_PWRCTRL6_1] {
                let value = hw.read(reg);
                hw.write(reg, (value & 0xfcff_ffff) | (0x3 << 24));
            }
            let reg = if i == 0 { AR_PHY_CH0_TX_PWRCTRL11 } else { AR_PHY_CH1_TX_PWRCTRL11 };
            let value = hw.read(reg);
            hw.write(reg, (value & 0xff00_ffff) | ((tx_power as u32 & 0xff) << 16));
        } else {
            // Closed loop: Linux indexes the union array with the stride of
            // `cal_data_per_freq_ar9287` (8 bytes); kept.
            let layout = PierLayout { base: chain_base, stride: 8, vpd_offset: 4, intercepts: 1 };
            (boundaries, pdadc) = gain_boundaries_pdadcs(eep, chan, layout, &piers, overlap, n, false);
        }
        if i == 0 && !olc {
            hw.write(AR_PHY_TPCRG5 + off, tpcrg5(overlap, &boundaries));
        }
        if PWR_TABLE_OFFSET_DB != pwr_table_offset {
            let diff = ((pwr_table_offset - PWR_TABLE_OFFSET_DB) * 2) as u16 as usize;
            if diff < NUM_PDADC_VALUES {
                for j in 0..NUM_PDADC_VALUES - diff {
                    pdadc[j] = pdadc[j + diff];
                }
                for j in NUM_PDADC_VALUES - diff..NUM_PDADC_VALUES {
                    pdadc[j] = pdadc[NUM_PDADC_VALUES - diff];
                }
            }
        }
        if !olc {
            write_pdadc(hw, off, &pdadc);
        }
    }
    init_pdadc
}

/// `ath9k_hw_ar9287_set_txpower` (HT20, TPC off).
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
    let targets = RateTargets {
        cck: target_powers(eep, chan, CAL_TARGET_POWER_CCK, 5, 3, 4),
        ofdm: target_powers(eep, chan, CAL_TARGET_POWER_2G, 5, 3, 4),
        ht20: target_powers(eep, chan, CAL_TARGET_POWER_2G_HT20, 9, 3, 8),
    };
    let scaled = scaled_power(ctx.txchainmask, power_limit, antenna_reduction);
    // Eight band edges walked over rows of four, as in Linux.
    power_per_rate_table(eep, chan, &targets, CTL_INDEX, NUM_CTLS, CTL_DATA, 16, 8, 8, ctx.txchainmask, cfg_ctl, scaled, &mut rates);
    let init_pdadc = power_cal_table(eep, hw, chan);
    let mut max_power_level = cap_rates(&mut rates);
    match super::ntxchains(ctx.txchainmask) {
        2 => max_power_level += 6,
        3 => max_power_level += 10,
        _ => {}
    }
    for r in &mut rates {
        *r -= PWR_TABLE_OFFSET_DB * 2;
    }
    write_rate_powers(hw, &rates, true, 0);
    hw.write(AR_PHY_POWER_TX_RATE_MAX, u32::from(MAX_RATE_POWER));
    TxPower { max_power_level, init_pdadc }
}
