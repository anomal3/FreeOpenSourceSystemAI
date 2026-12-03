//! The copper PHY behind `MAC_MI_COM`: MDIO words, the Broadcom shadow
//! registers (`MII_TG3_AUX_CTRL` selectors, the DSP port), the speed/duplex
//! report of `MII_TG3_AUX_STAT`, advertisement and pause resolution, and the
//! per-chip DSP fix-ups `tg3_phy_reset` applies after a PHY reset.

use crate::chip::{self, Chip};

// Standard MII registers and bits.
pub const MII_BMCR: u8 = 0x00;
pub const MII_BMSR: u8 = 0x01;
pub const MII_PHYSID1: u8 = 0x02;
pub const MII_PHYSID2: u8 = 0x03;
pub const MII_ADVERTISE: u8 = 0x04;
pub const MII_LPA: u8 = 0x05;
pub const MII_CTRL1000: u8 = 0x09;
pub const MII_STAT1000: u8 = 0x0a;
pub const BMCR_ANRESTART: u16 = 0x0200;
pub const BMCR_PDOWN: u16 = 0x0800;
pub const BMCR_ANENABLE: u16 = 0x1000;
pub const BMCR_RESET: u16 = 0x8000;
pub const BMSR_LSTATUS: u16 = 0x0004;
pub const ADVERTISE_CSMA: u16 = 0x0001;
pub const ADVERTISE_10HALF: u16 = 0x0020;
pub const ADVERTISE_10FULL: u16 = 0x0040;
pub const ADVERTISE_100HALF: u16 = 0x0080;
pub const ADVERTISE_100FULL: u16 = 0x0100;
pub const ADVERTISE_ALL: u16 = ADVERTISE_10HALF | ADVERTISE_10FULL | ADVERTISE_100HALF | ADVERTISE_100FULL;
pub const ADVERTISE_PAUSE_CAP: u16 = 0x0400;
pub const ADVERTISE_PAUSE_ASYM: u16 = 0x0800;
pub const LPA_PAUSE_CAP: u16 = 0x0400;
pub const LPA_PAUSE_ASYM: u16 = 0x0800;
pub const ADVERTISE_1000HALF: u16 = 0x0100;
pub const ADVERTISE_1000FULL: u16 = 0x0200;

// Broadcom registers (`MII_TG3_*`).
pub const MII_TG3_EXT_CTRL: u8 = 0x10;
pub const MII_TG3_EXT_CTRL_FIFO_ELASTIC: u16 = 0x0001;
pub const MII_TG3_EXT_STAT: u8 = 0x11;
pub const MII_TG3_RXR_COUNTERS: u8 = 0x14;
pub const MII_TG3_DSP_RW_PORT: u8 = 0x15;
pub const MII_TG3_DSP_ADDRESS: u8 = 0x17;
pub const MII_TG3_AUX_CTRL: u8 = 0x18;
pub const MII_TG3_AUX_STAT: u8 = 0x19;
pub const MII_TG3_ISTAT: u8 = 0x1a;
pub const MII_TG3_IMASK: u8 = 0x1b;
pub const MII_TG3_TEST1: u8 = 0x1e;
pub const MII_TG3_TEST1_TRIM_EN: u16 = 0x0010;
pub const MII_TG3_TEST1_CRC_EN: u16 = 0x8000;
pub const MII_TG3_MMD_CTRL: u8 = 0x0d;
pub const MII_TG3_MMD_ADDRESS: u8 = 0x0e;
pub const MII_TG3_MMD_CTRL_DATA_NOINC: u16 = 0x4000;
pub const MII_TG3_MISC_SHDW: u8 = 0x1c;
pub const MII_TG3_MISC_SHDW_WREN: u16 = 0x8000;
pub const MII_TG3_MISC_SHDW_SCR5_SEL: u16 = 0x1400;
pub const MII_TG3_MISC_SHDW_APD_SEL: u16 = 0x2800;
pub const MII_TG3_MISC_SHDW_APD_WKTM_84MS: u16 = 0x0001;
pub const MII_TG3_MISC_SHDW_APD_ENABLE: u16 = 0x0020;
/// `SCR5`: C125OE | DLLAPD | SDTL | DLPTLM | LPED.
pub const MII_TG3_MISC_SHDW_SCR5_ALL: u16 = 0x001f;
pub const MII_TG3_DSP_EXP8: u16 = 0x0f08;
pub const MII_TG3_DSP_EXP8_REJ2MHZ: u16 = 0x0001;
pub const MII_TG3_DSP_EXP8_AEDW: u16 = 0x0200;
pub const MII_TG3_DSP_TAP26: u16 = 0x001a;
pub const MII_TG3_DSP_CH34TP2: u16 = 0x4022;
pub const MII_TG3_DSP_CH34TP2_HIBW01: u16 = 0x01ff;
/// Clause 45 auto-negotiation device and its EEE advertisement register.
pub const MDIO_MMD_AN: u16 = 7;
pub const MDIO_AN_EEE_ADV: u16 = 60;

pub const AUXCTL_SHDWSEL_AUXCTL: u16 = 0x0000;
pub const AUXCTL_SHDWSEL_PWRCTL: u16 = 0x0002;
pub const AUXCTL_SHDWSEL_MISC: u16 = 0x0007;
pub const AUXCTL_ACTL_TX_6DB: u16 = 0x0400;
pub const AUXCTL_ACTL_SMDSP_ENA: u16 = 0x0800;
pub const AUXCTL_ACTL_EXTPKTLEN: u16 = 0x4000;
pub const AUXCTL_MISC_WIRESPD_EN: u16 = 0x0010;
pub const AUXCTL_MISC_FORCE_AMDIX: u16 = 0x0200;
pub const AUXCTL_MISC_RDSEL_SHIFT: u16 = 12;
pub const AUXCTL_MISC_WREN: u16 = 0x8000;

pub const AUX_STAT_SPDMASK: u16 = 0x0700;

// `MAC_MI_COM`.
pub const MI_COM_CMD_WRITE: u32 = 0x0400_0000;
pub const MI_COM_CMD_READ: u32 = 0x0800_0000;
pub const MI_COM_READ_FAILED: u32 = 0x1000_0000;
pub const MI_COM_START: u32 = 0x2000_0000;
pub const MI_COM_BUSY: u32 = 0x2000_0000;
const MI_COM_PHY_ADDR_SHIFT: u32 = 21;
const MI_COM_PHY_ADDR_MASK: u32 = 0x03e0_0000;
const MI_COM_REG_ADDR_SHIFT: u32 = 16;
const MI_COM_REG_ADDR_MASK: u32 = 0x001f_0000;

/// The PHY address on the MDIO bus: 1, on 5717+ one per PCI function, +7
/// for the SerDes ports (`tg3_mdio_init`).
#[must_use]
pub const fn address(chip: Chip, function: u32, serdes: bool) -> u8 {
    if chip.is_5717_plus() {
        (function as u8 + 1) + if serdes { 7 } else { 0 }
    } else {
        1
    }
}

/// `MAC_MI_COM` word of a read.
#[must_use]
pub const fn mi_read(phy: u8, reg: u8) -> u32 {
    ((phy as u32) << MI_COM_PHY_ADDR_SHIFT) & MI_COM_PHY_ADDR_MASK
        | ((reg as u32) << MI_COM_REG_ADDR_SHIFT) & MI_COM_REG_ADDR_MASK
        | MI_COM_CMD_READ
        | MI_COM_START
}

/// `MAC_MI_COM` word of a write.
#[must_use]
pub const fn mi_write(phy: u8, reg: u8, value: u16) -> u32 {
    ((phy as u32) << MI_COM_PHY_ADDR_SHIFT) & MI_COM_PHY_ADDR_MASK
        | ((reg as u32) << MI_COM_REG_ADDR_SHIFT) & MI_COM_REG_ADDR_MASK
        | value as u32
        | MI_COM_CMD_WRITE
        | MI_COM_START
}

/// `MAC_MI_COM` after a transaction: still busy, or done with the data.
/// Linux takes the data even with `READ_FAILED` set; so do we, and the
/// caller sees `0xffff` from a missing PHY.
#[must_use]
pub const fn mi_done(word: u32) -> Option<u16> {
    if word & MI_COM_BUSY != 0 { None } else { Some(word as u16) }
}

/// `MII_TG3_AUX_CTRL` value that selects shadow `reg` for reading.
#[must_use]
pub const fn auxctl_select(reg: u16) -> u16 {
    (reg << AUXCTL_MISC_RDSEL_SHIFT) | AUXCTL_SHDWSEL_MISC
}

/// `MII_TG3_AUX_CTRL` value that writes `set` into shadow `reg`.
#[must_use]
pub const fn auxctl_write(reg: u16, set: u16) -> u16 {
    let set = if reg == AUXCTL_SHDWSEL_MISC { set | AUXCTL_MISC_WREN } else { set };
    set | reg
}

/// `tg3_phy_toggle_auxctl_smdsp`: the AUXCTL shadow with the DSP enabled
/// or not (and the 6 dB transmit bit Linux always sets).
#[must_use]
pub const fn smdsp(current: u16, enable: bool) -> u16 {
    let v = if enable { current | AUXCTL_ACTL_SMDSP_ENA } else { current & !AUXCTL_ACTL_SMDSP_ENA };
    auxctl_write(AUXCTL_SHDWSEL_AUXCTL, v | AUXCTL_ACTL_TX_6DB)
}

/// Speed (Mbit/s) and full duplex from `MII_TG3_AUX_STAT`.
#[must_use]
pub const fn aux_speed(aux: u16) -> Option<(u32, bool)> {
    match aux & AUX_STAT_SPDMASK {
        0x0100 => Some((10, false)),
        0x0200 => Some((10, true)),
        0x0300 => Some((100, false)),
        0x0500 => Some((100, true)),
        0x0600 => Some((1000, false)),
        0x0700 => Some((1000, true)),
        _ => None,
    }
}

/// What the PHY advertises: (`MII_ADVERTISE`, `MII_CTRL1000`); every speed
/// the port has and symmetric pause (Linux default: `FLOW_CTRL_TX | RX`).
#[must_use]
pub const fn advertisement(fast_only: bool) -> (u16, u16) {
    let adv = ADVERTISE_CSMA | ADVERTISE_ALL | ADVERTISE_PAUSE_CAP;
    let ctrl1000 = if fast_only { 0 } else { ADVERTISE_1000HALF | ADVERTISE_1000FULL };
    (adv, ctrl1000)
}

/// `tg3_phy_copper_an_config_ok`: the PHY already advertises what we want
/// (pause bits compared only once full duplex is known).
#[must_use]
pub const fn advertisement_ok(adv: u16, ctrl1000: u16, fast_only: bool, full_duplex: bool) -> bool {
    let (want, want1000) = advertisement(fast_only);
    let mut mask = ADVERTISE_ALL;
    let mut want = want & ADVERTISE_ALL;
    if full_duplex {
        want |= ADVERTISE_PAUSE_CAP;
        mask |= ADVERTISE_PAUSE_CAP | ADVERTISE_PAUSE_ASYM;
    }
    if adv & mask != want {
        return false;
    }
    fast_only || ctrl1000 & (ADVERTISE_1000HALF | ADVERTISE_1000FULL) == want1000
}

/// `mii_resolve_flowctrl_fdx`: (receive pause, transmit pause).
#[must_use]
pub const fn resolve_pause(local: u16, remote: u16) -> (bool, bool) {
    if local & remote & ADVERTISE_PAUSE_CAP != 0 {
        (true, true)
    } else if local & remote & ADVERTISE_PAUSE_ASYM != 0 {
        if local & ADVERTISE_PAUSE_CAP != 0 {
            (true, false)
        } else if remote & LPA_PAUSE_CAP != 0 {
            (false, true)
        } else {
            (false, false)
        }
    } else {
        (false, false)
    }
}

/// One step of a PHY fix-up sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// Write an MII register.
    Write(u8, u16),
    /// Write a DSP register (`tg3_phydsp_write`: address, then data).
    Dsp(u16, u16),
    /// Toggle the DSP access bit in the AUXCTL shadow (read-modify-write).
    Smdsp(bool),
}

/// `TG3_PHYFLG_BER_BUG`.
pub const BER_BUG: &[Op] = &[Op::Smdsp(true), Op::Dsp(0x000a, 0x310b), Op::Dsp(0x201f, 0x9506), Op::Dsp(0x401f, 0x14e2), Op::Smdsp(false)];
/// `TG3_PHYFLG_JITTER_BUG`.
pub const JITTER_BUG: &[Op] = &[Op::Smdsp(true), Op::Dsp(0x000a, 0x010b), Op::Smdsp(false)];
/// `TG3_PHYFLG_JITTER_BUG | TG3_PHYFLG_ADJUST_TRIM` (5755M).
pub const JITTER_TRIM: &[Op] = &[
    Op::Smdsp(true),
    Op::Dsp(0x000a, 0x110b),
    Op::Write(MII_TG3_TEST1, MII_TG3_TEST1_TRIM_EN | 0x4),
    Op::Smdsp(false),
];
/// 5762 A0.
pub const A0_5762: &[Op] = &[Op::Dsp(0x0ffb, 0x4000)];

/// The DSP fix-ups after a PHY reset (`tg3_phy_reset`, the PHY flags of
/// `tg3_get_invariants`), for copper PHYs of the 5705+ chips.
#[must_use]
pub fn fixups(chip: Chip, device: u16) -> [&'static [Op]; 2] {
    let asic = chip.asic();
    let mut first: &'static [Op] = &[];
    if chip.is_5705_plus() && asic != chip::ASIC_REV_5785 && asic != chip::ASIC_REV_57780 && !chip.is_57765_plus() {
        if matches!(asic, chip::ASIC_REV_5755 | chip::ASIC_REV_5787 | chip::ASIC_REV_5784 | chip::ASIC_REV_5761) {
            // 5756 and 5722 have no jitter bug; the 5755M trims.
            if device == 0x1673 {
                first = JITTER_TRIM;
            } else if device != 0x1674 && device != 0x165A {
                first = JITTER_BUG;
            }
        } else {
            first = BER_BUG;
        }
    }
    let second: &'static [Op] = if chip.id == chip::CHIPREV_ID_5762_A0 { A0_5762 } else { &[] };
    [first, second]
}

/// `tg3_phy_toggle_apd(false)`: the two `MII_TG3_MISC_SHDW` writes that
/// turn the PHY's auto power-down off (SCR5 with every bit, then the APD
/// selector with the 84 ms wake timer only).
#[must_use]
pub const fn apd_off() -> [u16; 2] {
    [
        MII_TG3_MISC_SHDW_SCR5_SEL | MII_TG3_MISC_SHDW_SCR5_ALL | MII_TG3_MISC_SHDW_WREN,
        MII_TG3_MISC_SHDW_APD_SEL | MII_TG3_MISC_SHDW_APD_WKTM_84MS | MII_TG3_MISC_SHDW_WREN,
    ]
}

/// `TG3_PHYFLG_NO_ETH_WIRE_SPEED`: the 5705 after A1 must not downshift.
#[must_use]
pub const fn wirespeed(chip: Chip) -> bool {
    !(chip.asic() == chip::ASIC_REV_5705 && chip.id != chip::CHIPREV_ID_5705_A0 && chip.id != chip::CHIPREV_ID_5705_A1)
}

/// `TG3_PHYFLG_EEE_CAP` (copper ports of these chips).
#[must_use]
pub const fn eee_capable(chip: Chip) -> bool {
    matches!(chip.asic(), chip::ASIC_REV_5719 | chip::ASIC_REV_5720 | chip::ASIC_REV_57766 | chip::ASIC_REV_5762)
        || (chip.asic() == chip::ASIC_REV_5717 && chip.id != chip::CHIPREV_ID_5717_A0)
        || (chip.asic() == chip::ASIC_REV_57765 && chip.id != chip::CHIPREV_ID_57765_A0)
}

/// The PHY ID in Linux's packed form (`hw_phy_id`) from `MII_PHYSID1/2`.
#[must_use]
pub const fn packed_id(id1: u16, id2: u16) -> u32 {
    ((id1 as u32) << 10) | ((id2 as u32 & 0xfc00) << 16) | (id2 as u32 & 0x03ff)
}

/// The same packed form from the PHY ID word the bootcode leaves in NIC SRAM.
#[must_use]
pub const fn packed_id_from_sram(word: u32) -> u32 {
    if word == 0 {
        return 0;
    }
    let id1 = word & 0xffff_0000;
    let id2 = word & 0x0000_ffff;
    ((id1 >> 16) << 10) | ((id2 & 0xfc00) << 16) | (id2 & 0x03ff)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chip(misc: u32, prodid: u32) -> Chip {
        Chip::detect(misc, || prodid)
    }

    #[test]
    fn mi_com_words() {
        assert_eq!(mi_read(1, MII_BMSR), 0x2821_0000);
        assert_eq!(mi_write(1, MII_BMCR, 0x1200), 0x2420_1200);
        assert_eq!(mi_write(8, MII_TG3_AUX_CTRL, 0xffff), 0x2518_ffff);
        assert_eq!(mi_done(0x2821_0000), None);
        assert_eq!(mi_done(0x0821_796d), Some(0x796d));
        assert_eq!(address(chip(0xf000_0000, 0x0572_0000), 1, false), 2);
        assert_eq!(address(chip(0xf000_0000, 0x0571_9001), 3, true), 11);
        assert_eq!(address(chip(0xa002_0000, 0), 0, false), 1);
    }

    #[test]
    fn shadow_registers() {
        assert_eq!(auxctl_select(AUXCTL_SHDWSEL_MISC), 0x7007);
        assert_eq!(auxctl_select(AUXCTL_SHDWSEL_AUXCTL), 0x0007);
        assert_eq!(auxctl_write(AUXCTL_SHDWSEL_MISC, AUXCTL_MISC_FORCE_AMDIX), 0x8207);
        assert_eq!(auxctl_write(AUXCTL_SHDWSEL_PWRCTL, 0), 0x0002);
        assert_eq!(smdsp(0x0020, true), 0x0c20);
        assert_eq!(smdsp(0x0c20, false), 0x0420);
        assert_eq!(apd_off(), [0x941f, 0xa801]);
    }

    #[test]
    fn speed_and_pause() {
        assert_eq!(aux_speed(0x0700), Some((1000, true)));
        assert_eq!(aux_speed(0x0300 | 0x00ff), Some((100, false)));
        assert_eq!(aux_speed(0x0400), None);
        assert_eq!(aux_speed(0), None);
        assert_eq!(advertisement(false), (0x05e1, 0x0300));
        assert_eq!(advertisement(true), (0x05e1, 0));
        assert!(advertisement_ok(0x05e1, 0x0300, false, true));
        assert!(advertisement_ok(0x01e1, 0x0300, false, false));
        assert!(!advertisement_ok(0x0de1, 0x0300, false, true));
        assert!(!advertisement_ok(0x05e1, 0x0200, false, true));
        assert!(advertisement_ok(0x05e1, 0x0000, true, true));
        assert_eq!(resolve_pause(0x0400, 0x0400), (true, true));
        assert_eq!(resolve_pause(0x0c00, 0x0800), (true, false));
        assert_eq!(resolve_pause(0x0800, 0x0c00), (false, true));
        assert_eq!(resolve_pause(0x0400, 0x0000), (false, false));
    }

    #[test]
    fn dsp_fixups_by_chip() {
        // 5751: BER bug.
        assert_eq!(fixups(chip(0x4201_0000, 0), 0x1677)[0], BER_BUG);
        // 5755: jitter; 5755M trims; 5756 and 5722 nothing.
        assert_eq!(fixups(chip(0xa002_0000, 0), 0x167B)[0], JITTER_BUG);
        assert_eq!(fixups(chip(0xa002_0000, 0), 0x1673)[0], JITTER_TRIM);
        assert!(fixups(chip(0xa002_0000, 0), 0x1674)[0].is_empty());
        assert!(fixups(chip(0xf000_0000, 0x0576_1100), 0x165A)[0].is_empty());
        // 57780, 5717+: none; 5762 A0 its own word.
        assert!(fixups(chip(0xf000_0000, 0x5778_0001), 0x1692)[0].is_empty());
        assert_eq!(fixups(chip(0xf000_0000, 0x0576_2000), 0x1687), [&[][..], A0_5762]);
        assert!(!wirespeed(chip(0x3002_0000, 0)) && wirespeed(chip(0x3001_0000, 0)) && wirespeed(chip(0xa002_0000, 0)));
        assert!(eee_capable(chip(0xf000_0000, 0x0572_0000)));
        assert!(!eee_capable(chip(0xf000_0000, 0x0571_7000)) && eee_capable(chip(0xf000_0000, 0x0571_7100)));
        assert!(!eee_capable(chip(0xf000_0000, 0x0576_1100)));
    }

    #[test]
    fn phy_ids() {
        // ID1 shifted by 10, the top six bits of ID2 to 26..31, its low ten bits kept.
        assert_eq!(packed_id(0x600d, 0x84a2), 0x8580_34a2);
        assert_eq!(packed_id(0x0020, 0x6000), (0x20 << 10) | (0x6000 << 16));
        assert_eq!(packed_id_from_sram(0x0020_6000), packed_id(0x0020, 0x6000));
        assert_eq!(packed_id_from_sram(0), 0);
    }
}
