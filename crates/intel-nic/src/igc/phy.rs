//! The internal GPY211 PHY of the I225/I226: clause-22 registers through
//! `MDIC`, clause-45 (MMD) registers through the `MMDAC`/`MMDAAD` pair
//! (`igc_read_phy_reg_gpy`, `__igc_access_xmdio_reg`), the auto-negotiation
//! advertisement with 2.5G in MMD 7 register 32 (`igc_phy_setup_autoneg`)
//! and the pause resolution after link up (`igc_config_fc_after_link_up`).

use super::regs;

/// MII address of the internal PHY: Linux never sets `hw->phy.addr`, so it
/// is 0 in every `MDIC` word.
pub const PHY_ADDR: u32 = 0;

// Clause-22 registers (`PHY_*`).
pub const BMCR: u8 = 0x00;
pub const BMSR: u8 = 0x01;
pub const PHYSID1: u8 = 0x02;
pub const PHYSID2: u8 = 0x03;
pub const ADVERTISE: u8 = 0x04;
pub const LPA: u8 = 0x05;
pub const CTRL1000: u8 = 0x09;
/// MMD access control and address/data (`IGC_MMDAC`, `IGC_MMDAAD`).
pub const MMDAC: u8 = 13;
pub const MMDAAD: u8 = 14;
/// `IGC_MMDAC_FUNC_DATA`: the next `MMDAAD` access is data, no increment.
pub const MMDAC_FUNC_DATA: u16 = 0x4000;

pub const BMCR_RESTART_AN: u16 = 0x0200;
pub const BMCR_POWER_DOWN: u16 = 0x0800;
pub const BMCR_AN_ENABLE: u16 = 0x1000;
pub const BMSR_LINK: u16 = 0x0004;
pub const BMSR_AN_COMPLETE: u16 = 0x0020;

pub const ADV_10T_HD: u16 = 0x0020;
pub const ADV_10T_FD: u16 = 0x0040;
pub const ADV_100TX_HD: u16 = 0x0080;
pub const ADV_100TX_FD: u16 = 0x0100;
pub const ADV_PAUSE: u16 = 0x0400;
pub const ADV_ASM_DIR: u16 = 0x0800;
pub const CR_1000T_HD: u16 = 0x0100;
pub const CR_1000T_FD: u16 = 0x0200;
/// `CR_2500T_FD_CAPS` in MMD 7.32 (`ANEG_MULTIGBT_AN_CTRL`).
pub const CR_2500T_FD: u16 = 0x0080;

/// A GPY register: MMD device in the upper half, register in the lower
/// (`GPY_MMD_MASK`/`GPY_REG_MASK`); MMD 0 is a clause-22 register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpyReg(pub u32);

impl GpyReg {
    #[must_use]
    pub const fn c22(reg: u8) -> Self {
        Self(reg as u32)
    }

    #[must_use]
    pub const fn mmd(device: u8, reg: u16) -> Self {
        Self(((device as u32) << 16) | reg as u32)
    }

    #[must_use]
    pub const fn device(self) -> u8 {
        (self.0 >> 16) as u8
    }

    #[must_use]
    pub const fn reg(self) -> u16 {
        self.0 as u16
    }
}

/// MMD 7 (auto-negotiation), register 32: the multi-gigabit advertisement.
pub const MULTIGBT_AN_CTRL: GpyReg = GpyReg::mmd(7, 0x0020);
/// MMD 7 registers 60/62: the EEE advertisement (Linux reads them for
/// ethtool; the driver keeps EEE off in the MAC instead).
pub const EEE_ADV1: GpyReg = GpyReg::mmd(7, 0x003C);

/// The `MDIC` word that reads clause-22 register `reg`.
#[must_use]
pub const fn mdic_read(reg: u8) -> u32 {
    ((reg as u32 & 0x1F) << regs::MDIC_REG_SHIFT) | (PHY_ADDR << regs::MDIC_PHY_SHIFT) | regs::MDIC_OP_READ
}

/// The `MDIC` word that writes `data` to clause-22 register `reg`.
#[must_use]
pub const fn mdic_write(reg: u8, data: u16) -> u32 {
    data as u32 | ((reg as u32 & 0x1F) << regs::MDIC_REG_SHIFT) | (PHY_ADDR << regs::MDIC_PHY_SHIFT) | regs::MDIC_OP_WRITE
}

/// What `MDIC` says after a transaction was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mdic {
    Busy,
    Error,
    Done(u16),
}

#[must_use]
pub const fn mdic_result(word: u32) -> Mdic {
    if word & regs::MDIC_READY == 0 {
        Mdic::Busy
    } else if word & regs::MDIC_ERROR != 0 {
        Mdic::Error
    } else {
        Mdic::Done(word as u16)
    }
}

/// One clause-22 access of an MMD sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Write(u8, u16),
    Read(u8),
}

/// The clause-22 accesses that reach an MMD register
/// (`__igc_access_xmdio_reg`): device to `MMDAC`, address to `MMDAAD`,
/// "data" + device to `MMDAC`, the data access on `MMDAAD`, `MMDAC` back to
/// 0. `write` — the value to write, `None` — read (the 4th step returns it).
#[must_use]
pub const fn mmd_steps(reg: GpyReg, write: Option<u16>) -> [Step; 5] {
    let device = reg.device() as u16;
    let data = match write {
        Some(v) => Step::Write(MMDAAD, v),
        None => Step::Read(MMDAAD),
    };
    [
        Step::Write(MMDAC, device),
        Step::Write(MMDAAD, reg.reg()),
        Step::Write(MMDAC, MMDAC_FUNC_DATA | device),
        data,
        Step::Write(MMDAC, 0),
    ]
}

/// Speeds to advertise (`ADVERTISE_*` bits of `autoneg_advertised`).
pub const SPEED_10_HALF: u16 = 0x0001;
pub const SPEED_10_FULL: u16 = 0x0002;
pub const SPEED_100_HALF: u16 = 0x0004;
pub const SPEED_100_FULL: u16 = 0x0008;
pub const SPEED_1000_FULL: u16 = 0x0020;
pub const SPEED_2500_FULL: u16 = 0x0080;
/// What Linux advertises after probe: `autoneg_advertised = 0xaf`.
pub const SPEEDS_ALL: u16 = 0x00AF;
/// Everything but 2.5G — the fall-back of the early I225 steppings.
pub const SPEEDS_UP_TO_1000: u16 = SPEEDS_ALL & !SPEED_2500_FULL;

/// The three advertisement registers to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Advertisement {
    pub advertise: u16,
    pub ctrl1000: u16,
    pub multigbt: u16,
}

/// `igc_phy_setup_autoneg` with flow control "full" (the default after
/// `igc_setup_link`): speed bits replaced from `speeds`, 1000/2500 half
/// never advertised, symmetric and asymmetric pause, other bits kept.
#[must_use]
pub const fn advertisement(advertise: u16, ctrl1000: u16, multigbt: u16, speeds: u16) -> Advertisement {
    let mut adv = advertise & !(ADV_10T_HD | ADV_10T_FD | ADV_100TX_HD | ADV_100TX_FD);
    if speeds & SPEED_10_HALF != 0 {
        adv |= ADV_10T_HD;
    }
    if speeds & SPEED_10_FULL != 0 {
        adv |= ADV_10T_FD;
    }
    if speeds & SPEED_100_HALF != 0 {
        adv |= ADV_100TX_HD;
    }
    if speeds & SPEED_100_FULL != 0 {
        adv |= ADV_100TX_FD;
    }
    adv |= ADV_PAUSE | ADV_ASM_DIR;
    let mut gig = ctrl1000 & !(CR_1000T_HD | CR_1000T_FD);
    if speeds & SPEED_1000_FULL != 0 {
        gig |= CR_1000T_FD;
    }
    let multi = if speeds & SPEED_2500_FULL != 0 { multigbt | CR_2500T_FD } else { multigbt & !CR_2500T_FD };
    Advertisement { advertise: adv, ctrl1000: gig, multigbt: multi }
}

/// `BMCR` that powers the PHY up and restarts auto-negotiation
/// (`igc_power_up_phy_copper` + `igc_copper_link_autoneg`).
#[must_use]
pub const fn restart_bmcr(bmcr: u16) -> u16 {
    (bmcr & !BMCR_POWER_DOWN) | BMCR_AN_ENABLE | BMCR_RESTART_AN
}

/// Pause after auto-negotiation, IEEE 802.3 annex 28B as
/// `igc_config_fc_after_link_up` resolves it for a "full" request: `(rx, tx)`
/// — honour received pause frames, send them. Half duplex — none.
#[must_use]
pub const fn resolve_pause(local: u16, partner: u16, full_duplex: bool) -> (bool, bool) {
    if !full_duplex {
        return (false, false);
    }
    let (lp, la) = (local & ADV_PAUSE != 0, local & ADV_ASM_DIR != 0);
    let (pp, pa) = (partner & ADV_PAUSE != 0, partner & ADV_ASM_DIR != 0);
    if lp && pp {
        // Symmetric on both sides: both directions (we requested "full").
        (true, true)
    } else if !lp && la && pp && pa {
        (false, true)
    } else if lp && la && !pp && pa {
        (true, false)
    } else {
        (false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdic_words() {
        // Read BMSR at address 0: register 1 << 16, opcode read.
        assert_eq!(mdic_read(BMSR), 0x0801_0000);
        assert_eq!(mdic_write(BMCR, 0x1340), 0x0400_1340);
        assert_eq!(mdic_write(MMDAAD, 0x0020), 0x040E_0020);
        assert_eq!(mdic_result(0x0801_0000), Mdic::Busy);
        assert_eq!(mdic_result(0x1801_796D), Mdic::Done(0x796D));
        assert_eq!(mdic_result(0x5801_0000), Mdic::Error);
    }

    #[test]
    fn gpy_offsets_split_like_linux() {
        // `(STANDARD_AN_REG_MASK << MMD_DEVADDR_SHIFT) | IGC_ANEG_MULTIGBT_AN_CTRL`
        assert_eq!(MULTIGBT_AN_CTRL.0, 0x0007_0020);
        assert_eq!((MULTIGBT_AN_CTRL.device(), MULTIGBT_AN_CTRL.reg()), (7, 0x20));
        assert_eq!(GpyReg::c22(BMCR).device(), 0);
        assert_eq!(EEE_ADV1.reg(), 0x3C);
    }

    #[test]
    fn mmd_access_sequence() {
        assert_eq!(
            mmd_steps(MULTIGBT_AN_CTRL, None),
            [
                Step::Write(13, 7),
                Step::Write(14, 0x20),
                Step::Write(13, 0x4007),
                Step::Read(14),
                Step::Write(13, 0),
            ]
        );
        assert_eq!(mmd_steps(MULTIGBT_AN_CTRL, Some(0x4181))[3], Step::Write(14, 0x4181));
    }

    #[test]
    fn advertisement_with_and_without_2500() {
        // PHY defaults: selector 1 in ADVERTISE, MULTIGBT with 2.5G clear
        // and an unrelated bit (0x4000) that must survive.
        let a = advertisement(0x0001, 0x0000, 0x4001, SPEEDS_ALL);
        assert_eq!(a.advertise, 0x0001 | 0x01E0 | 0x0C00);
        assert_eq!(a.ctrl1000, CR_1000T_FD);
        assert_eq!(a.multigbt, 0x4001 | CR_2500T_FD);
        let b = advertisement(a.advertise, a.ctrl1000 | CR_1000T_HD, a.multigbt, SPEEDS_UP_TO_1000);
        assert_eq!(b.advertise, a.advertise);
        // 1000 half is never advertised.
        assert_eq!(b.ctrl1000, CR_1000T_FD);
        assert_eq!(b.multigbt, 0x4001);
        // Only 100 full.
        let c = advertisement(0x05E1, 0, 0, SPEED_100_FULL);
        assert_eq!(c.advertise, 0x0001 | ADV_100TX_FD | ADV_PAUSE | ADV_ASM_DIR);
        assert_eq!((c.ctrl1000, c.multigbt), (0, 0));
    }

    #[test]
    fn bmcr_restart_powers_up() {
        assert_eq!(restart_bmcr(0x0800), 0x1200);
        assert_eq!(restart_bmcr(0x1140), 0x1340);
    }

    #[test]
    fn pause_resolution() {
        let us = ADV_PAUSE | ADV_ASM_DIR;
        assert_eq!(resolve_pause(us, ADV_PAUSE, true), (true, true));
        assert_eq!(resolve_pause(us, ADV_PAUSE | ADV_ASM_DIR, true), (true, true));
        // Partner only sends pause (asymmetric): we honour them, do not send.
        assert_eq!(resolve_pause(us, ADV_ASM_DIR, true), (true, false));
        assert_eq!(resolve_pause(ADV_ASM_DIR, us, true), (false, true));
        assert_eq!(resolve_pause(us, 0, true), (false, false));
        assert_eq!(resolve_pause(us, us, false), (false, false));
    }
}
