//! Baseband programming that depends on the channel: delta slope
//! (`ar5008_hw_set_delta_slope`) and spur mitigation
//! (`ar9002_hw_spur_mitigate`, `ar5008_hw_cmn_spur_mitigate`).

use crate::chan::Chan;
use crate::hw::{Hw, HwExt};
use crate::regs::*;

/// `COEF_SCALE_S`.
const COEF_SCALE_S: u32 = 24;
/// `AR_NO_SPUR`.
pub const AR_NO_SPUR: u16 = 0x8000;
const AR_BASE_FREQ_2GHZ: i32 = 2300;
const AR_BASE_FREQ_5GHZ: i32 = 4900;
const AR_SPUR_FEEQ_BOUND_HT20: i32 = 10;
/// `SPUR_RSSI_THRESH`.
const SPUR_RSSI_THRESH: u32 = 40;
/// `AR_EEPROM_MODAL_SPURS`.
pub const MODAL_SPURS: usize = 5;

/// `ath9k_hw_get_delta_slope_vals`: (mantissa, exponent). Unsigned
/// arithmetic as in C — the exponent wraps through `u32`.
#[must_use]
pub fn delta_slope_vals(coef_scaled: u32) -> (u32, u32) {
    let mut coef_exp: u32 = 31;
    while coef_exp > 0 {
        if (coef_scaled >> coef_exp) & 1 != 0 {
            break;
        }
        coef_exp -= 1;
    }
    let coef_exp = 14u32.wrapping_sub(coef_exp.wrapping_sub(COEF_SCALE_S));
    let coef_man = coef_scaled.wrapping_add(1u32.wrapping_shl(COEF_SCALE_S.wrapping_sub(coef_exp).wrapping_sub(1)));
    let mantissa = coef_man.wrapping_shr(COEF_SCALE_S.wrapping_sub(coef_exp));
    let exponent = coef_exp.wrapping_sub(16);
    (mantissa, exponent)
}

/// `ar5008_hw_set_delta_slope` (full rate).
pub fn set_delta_slope<H: Hw + ?Sized>(hw: &mut H, chan: Chan) {
    let clock_mhz_scaled: u32 = 0x6400_0000;
    let coef_scaled = clock_mhz_scaled / u32::from(chan.freq);
    let (man, exp) = delta_slope_vals(coef_scaled);
    hw.rmw_field(AR_PHY_TIMING3, AR_PHY_TIMING3_DSC_MAN, man);
    hw.rmw_field(AR_PHY_TIMING3, AR_PHY_TIMING3_DSC_EXP, exp);
    let coef_scaled = (9 * coef_scaled) / 10;
    let (man, exp) = delta_slope_vals(coef_scaled);
    hw.rmw_field(AR_PHY_HALFGI, AR_PHY_HALFGI_DSC_MAN, man);
    hw.rmw_field(AR_PHY_HALFGI, AR_PHY_HALFGI_DSC_EXP, exp);
}

/// The spur, in MHz from the channel centre, that the baseband must notch;
/// `None` — no EEPROM spur within ±10 MHz (HT20).
#[must_use]
pub fn find_spur(chan: Chan, spurs: &[u16; MODAL_SPURS]) -> Option<i32> {
    let freq = i32::from(chan.freq);
    for &spur in spurs {
        if spur == AR_NO_SPUR {
            break;
        }
        let base = if chan.is_2ghz() { AR_BASE_FREQ_2GHZ } else { AR_BASE_FREQ_5GHZ };
        let cur = i32::from(spur) / 10 + base - freq;
        if cur > -AR_SPUR_FEEQ_BOUND_HT20 && cur < AR_SPUR_FEEQ_BOUND_HT20 {
            return Some(cur);
        }
    }
    None
}

/// `ar9002_hw_spur_mitigate` for an HT20 channel.
pub fn spur_mitigate<H: Hw + ?Sized>(hw: &mut H, chan: Chan, spurs: &[u16; MODAL_SPURS]) {
    hw.clr_bit(AR_PHY_FORCE_CLKEN_CCK, AR_PHY_FORCE_CLKEN_CCK_MRC_MUX);
    let Some(bb_spur) = find_spur(chan, spurs) else { return };
    hw.log(format_args!("spur at {} MHz from the centre of channel {}: notched", bb_spur, chan.number()));

    let bin = bb_spur * 320;
    let tmp = hw.read(ar_phy_timing_ctrl4(0));
    hw.write(
        ar_phy_timing_ctrl4(0),
        tmp | AR_PHY_TIMING_CTRL4_ENABLE_SPUR_RSSI
            | AR_PHY_TIMING_CTRL4_ENABLE_SPUR_FILTER
            | AR_PHY_TIMING_CTRL4_ENABLE_CHAN_MASK
            | AR_PHY_TIMING_CTRL4_ENABLE_PILOT_MASK,
    );
    hw.write(
        AR_PHY_SPUR_REG,
        AR_PHY_SPUR_REG_MASK_RATE_CNTL
            | AR_PHY_SPUR_REG_ENABLE_MASK_PPM
            | AR_PHY_SPUR_REG_MASK_RATE_SELECT
            | AR_PHY_SPUR_REG_ENABLE_VIT_SPUR_RSSI
            | AR_PHY_SPUR_REG_SPUR_RSSI_THRESH.sm(SPUR_RSSI_THRESH),
    );
    // HT20: no sub-channel, the spur offset is the spur itself.
    let spur_subchannel_sd: u32 = 0;
    let bb_spur_off = bb_spur;
    let spur_delta_phase = ((bb_spur * 524_288) / 10) as u32 & AR_PHY_TIMING11_SPUR_DELTA_PHASE.mask;
    let denominator = if chan.is_2ghz() { 44 } else { 40 };
    let spur_freq_sd = ((bb_spur_off * 2048) / denominator) as u32 & 0x3ff;
    hw.write(
        AR_PHY_TIMING11,
        AR_PHY_TIMING11_USE_SPUR_IN_AGC
            | AR_PHY_TIMING11_SPUR_FREQ_SD.sm(spur_freq_sd)
            | AR_PHY_TIMING11_SPUR_DELTA_PHASE.sm(spur_delta_phase),
    );
    hw.write(AR_PHY_SFCORR_EXT, spur_subchannel_sd << AR_PHY_SFCORR_SPUR_SUBCHNL_SD_S);
    for (reg, value) in cmn_spur_mitigate(bin) {
        hw.write(reg, value);
    }
}

/// `ar5008_hw_cmn_spur_mitigate`: pilot/channel masks and Viterbi masks
/// around `bin` (spur × 320). Returned as (register, value) in write order.
#[must_use]
pub fn cmn_spur_mitigate(bin: i32) -> alloc::vec::Vec<(u32, u32)> {
    let mut out = alloc::vec::Vec::with_capacity(24);
    let pilot_mask_reg = [AR_PHY_TIMING7, AR_PHY_TIMING8, AR_PHY_PILOT_MASK_01_30, AR_PHY_PILOT_MASK_31_60];
    let chan_mask_reg = [AR_PHY_TIMING9, AR_PHY_TIMING10, AR_PHY_CHANNEL_MASK_01_30, AR_PHY_CHANNEL_MASK_31_60];
    let inc = [0, 100, 0, 0];

    let mut cur_bin: i32 = -6000;
    let upper = bin + 100;
    let lower = bin - 100;
    for i in 0..4 {
        let mut pilot_mask: u32 = 0;
        let mut chan_mask: u32 = 0;
        for bp in 0..30 {
            if cur_bin > lower && cur_bin < upper {
                pilot_mask |= 1 << bp;
                chan_mask |= 1 << bp;
            }
            cur_bin += 100;
        }
        cur_bin += inc[i];
        out.push((pilot_mask_reg[i], pilot_mask));
        out.push((chan_mask_reg[i], chan_mask));
    }

    let mut mask_m = [0u32; 123];
    let mut mask_p = [0u32; 123];
    let mut cur_vit_mask: i32 = 6100;
    let upper = bin + 120;
    let lower = bin - 120;
    for _ in 0..123 {
        if cur_vit_mask > lower && cur_vit_mask < upper {
            let amount = u32::from((cur_vit_mask - bin).abs() < 75);
            if cur_vit_mask < 0 {
                mask_m[(cur_vit_mask / 100).unsigned_abs() as usize] = amount;
            } else {
                mask_p[(cur_vit_mask / 100) as usize] = amount;
            }
        }
        cur_vit_mask -= 100;
    }

    let m = |i: usize, s: u32| mask_m[i] << s;
    let p = |i: usize, s: u32| mask_p[i] << s;
    let v = m(46, 30) | m(47, 28) | m(48, 26) | m(49, 24) | m(50, 22) | m(51, 20) | m(52, 18) | m(53, 16)
        | m(54, 14) | m(55, 12) | m(56, 10) | m(57, 8) | m(58, 6) | m(59, 4) | m(60, 2) | m(61, 0);
    out.push((AR_PHY_BIN_MASK_1, v));
    out.push((AR_PHY_VIT_MASK2_M_46_61, v));
    // (mask_m[48] << 14) instead of [38]: as in Linux.
    let v = m(31, 28) | m(32, 26) | m(33, 24) | m(34, 22) | m(35, 20) | m(36, 18) | m(37, 16) | m(48, 14)
        | m(39, 12) | m(40, 10) | m(41, 8) | m(42, 6) | m(43, 4) | m(44, 2) | m(45, 0);
    out.push((AR_PHY_BIN_MASK_2, v));
    out.push((AR_PHY_MASK2_M_31_45, v));
    let v = m(16, 30) | m(16, 28) | m(18, 26) | m(18, 24) | m(20, 22) | m(20, 20) | m(22, 18) | m(22, 16)
        | m(24, 14) | m(24, 12) | m(25, 10) | m(26, 8) | m(27, 6) | m(28, 4) | m(29, 2) | m(30, 0);
    out.push((AR_PHY_BIN_MASK_3, v));
    out.push((AR_PHY_MASK2_M_16_30, v));
    let v = m(0, 30) | m(1, 28) | m(2, 26) | m(3, 24) | m(4, 22) | m(5, 20) | m(6, 18) | m(7, 16) | m(8, 14)
        | m(9, 12) | m(10, 10) | m(11, 8) | m(12, 6) | m(13, 4) | m(14, 2) | m(15, 0);
    out.push((AR_PHY_MASK_CTL, v));
    out.push((AR_PHY_MASK2_M_00_15, v));
    let v = p(15, 28) | p(14, 26) | p(13, 24) | p(12, 22) | p(11, 20) | p(10, 18) | p(9, 16) | p(8, 14) | p(7, 12)
        | p(6, 10) | p(5, 8) | p(4, 6) | p(3, 4) | p(2, 2) | p(1, 0);
    out.push((AR_PHY_BIN_MASK2_1, v));
    out.push((AR_PHY_MASK2_P_15_01, v));
    let v = p(30, 28) | p(29, 26) | p(28, 24) | p(27, 22) | p(26, 20) | p(25, 18) | p(24, 16) | p(23, 14)
        | p(22, 12) | p(21, 10) | p(20, 8) | p(19, 6) | p(18, 4) | p(17, 2) | p(16, 0);
    out.push((AR_PHY_BIN_MASK2_2, v));
    out.push((AR_PHY_MASK2_P_30_16, v));
    let v = p(45, 28) | p(44, 26) | p(43, 24) | p(42, 22) | p(41, 20) | p(40, 18) | p(39, 16) | p(38, 14)
        | p(37, 12) | p(36, 10) | p(35, 8) | p(34, 6) | p(33, 4) | p(32, 2) | p(31, 0);
    out.push((AR_PHY_BIN_MASK2_3, v));
    out.push((AR_PHY_MASK2_P_45_31, v));
    let v = p(61, 30) | p(60, 28) | p(59, 26) | p(58, 24) | p(57, 22) | p(56, 20) | p(55, 18) | p(54, 16)
        | p(53, 14) | p(52, 12) | p(51, 10) | p(50, 8) | p(49, 6) | p(48, 4) | p(47, 2) | p(46, 0);
    out.push((AR_PHY_BIN_MASK2_4, v));
    out.push((AR_PHY_MASK2_P_61_45, v));
    out
}
