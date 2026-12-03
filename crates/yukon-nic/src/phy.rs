//! The integrated Marvell PHY behind the GMAC's serial management
//! interface (SMI): control words, the register values of Linux
//! `sky2_phy_init` for copper auto-negotiation per chip (downshift, MDI-X,
//! LEDs, the AFE fixes of the EC Ultra/Ultra 2/FE+/Optima), and how the
//! PHY-specific status register reads as a link.

use crate::chip::{self, Chip, ChipInfo};

// PHY registers (`PHY_MARV_*`).
pub const PHY_MARV_CTRL: u8 = 0x00;
pub const PHY_MARV_STAT: u8 = 0x01;
pub const PHY_MARV_ID0: u8 = 0x02;
pub const PHY_MARV_ID1: u8 = 0x03;
pub const PHY_MARV_AUNE_ADV: u8 = 0x04;
pub const PHY_MARV_AUNE_LP: u8 = 0x05;
pub const PHY_MARV_1000T_CTRL: u8 = 0x09;
pub const PHY_MARV_PHY_CTRL: u8 = 0x10;
pub const PHY_MARV_PHY_STAT: u8 = 0x11;
pub const PHY_MARV_INT_MASK: u8 = 0x12;
pub const PHY_MARV_INT_STAT: u8 = 0x13;
pub const PHY_MARV_EXT_CTRL: u8 = 0x14;
pub const PHY_MARV_EXT_ADR: u8 = 0x16;
pub const PHY_MARV_LED_CTRL: u8 = 0x18;
pub const PHY_MARV_LED_OVER: u8 = 0x19;
pub const PHY_MARV_PAGE_ADDR: u8 = 0x1d;
pub const PHY_MARV_PAGE_DATA: u8 = 0x1e;
/// 88E3082 (FE): LED parallel select.
pub const PHY_MARV_FE_LED_PAR: u8 = 0x16;
/// 88E3082 (FE): specific control 2.
pub const PHY_MARV_FE_SPEC_2: u8 = 0x1c;

// PHY_MARV_CTRL
pub const PHY_CT_RESET: u16 = 1 << 15;
pub const PHY_CT_ANE: u16 = 1 << 12;
pub const PHY_CT_PDOWN: u16 = 1 << 11;
pub const PHY_CT_RE_CFG: u16 = 1 << 9;
// Advertisement
pub const PHY_AN_CSMA: u16 = 1 << 0;
pub const PHY_M_AN_RF: u16 = 1 << 13;
pub const PHY_M_AN_ASP: u16 = 1 << 11;
pub const PHY_M_AN_PC: u16 = 1 << 10;
pub const PHY_M_AN_100_FD: u16 = 1 << 8;
pub const PHY_M_AN_100_HD: u16 = 1 << 7;
pub const PHY_M_AN_10_FD: u16 = 1 << 6;
pub const PHY_M_AN_10_HD: u16 = 1 << 5;
// 1000BASE-T control
pub const PHY_M_1000C_AFD: u16 = 1 << 9;
pub const PHY_M_1000C_AHD: u16 = 1 << 8;
// PHY_MARV_PHY_CTRL
pub const PHY_M_PC_EN_DET_MSK: u16 = 3 << 8;
pub const PHY_M_PC_MDIX_AUTO: u16 = 3 << 5;
pub const PHY_M_PC_DSC_MSK: u16 = 7 << 12;
pub const PHY_M_PC_DOWN_S_ENA: u16 = 1 << 11;
pub const PHY_M_PC_ENA_ENE_DT: u16 = 1 << 14;
pub const PHY_M_PC_ENA_LIP_NP: u16 = 1 << 12;
pub const PHY_M_PC_DIS_SCRAMB: u16 = 1 << 9;
pub const PHY_M_FESC_SEL_CL_A: u16 = 1 << 0;
// PHY_MARV_EXT_CTRL
pub const PHY_M_EC_M_DSC_MSK: u16 = 3 << 10;
pub const PHY_M_EC_S_DSC_MSK: u16 = 3 << 8;
pub const PHY_M_EC_MAC_S_MSK: u16 = 7 << 4;
pub const PHY_M_EC_DOWN_S_ENA: u16 = 1 << 8;
pub const PHY_M_10B_TE_ENABLE: u16 = 1 << 7;
/// `MAC_TX_CLK_25_MHZ` in the MAC interface speed field.
pub const PHY_M_EC_MAC_S_25MHZ: u16 = 7 << 4;
// PHY_MARV_PHY_STAT
pub const PHY_M_PS_SPEED_MSK: u16 = 3 << 14;
pub const PHY_M_PS_SPEED_1000: u16 = 1 << 15;
pub const PHY_M_PS_SPEED_100: u16 = 1 << 14;
pub const PHY_M_PS_FULL_DUP: u16 = 1 << 13;
pub const PHY_M_PS_SPDUP_RES: u16 = 1 << 11;
pub const PHY_M_PS_LINK_UP: u16 = 1 << 10;
// Interrupt mask/status
pub const PHY_M_IS_LSP_CHANGE: u16 = 1 << 14;
pub const PHY_M_IS_DUP_CHANGE: u16 = 1 << 13;
pub const PHY_M_IS_AN_COMPL: u16 = 1 << 11;
pub const PHY_M_IS_LST_CHANGE: u16 = 1 << 10;
pub const PHY_M_DEF_MSK: u16 = PHY_M_IS_LSP_CHANGE | PHY_M_IS_LST_CHANGE | PHY_M_IS_DUP_CHANGE;

/// Marvell OUI in `PHY_MARV_ID0`.
pub const PHY_MARV_ID0_VAL: u16 = 0x0141;

// ---- SMI (GM_SMI_CTRL) ----
pub const GM_SMI_CT_OP_RD: u16 = 1 << 5;
pub const GM_SMI_CT_RD_VAL: u16 = 1 << 4;
pub const GM_SMI_CT_BUSY: u16 = 1 << 3;
/// The PHY of a Yukon-2 port is at SMI address 0 (`PHY_ADDR_MARV`).
pub const PHY_ADDR_MARV: u16 = 0;

/// `GM_SMI_CTRL` word that starts a read of `reg`.
#[must_use]
pub const fn smi_read(reg: u8) -> u16 {
    ((PHY_ADDR_MARV << 11) & 0xf800) | (((reg as u16) << 6) & 0x07c0) | GM_SMI_CT_OP_RD
}

/// `GM_SMI_CTRL` word that starts a write of `reg` (data goes to `GM_SMI_DATA` first).
#[must_use]
pub const fn smi_write(reg: u8) -> u16 {
    ((PHY_ADDR_MARV << 11) & 0xf800) | (((reg as u16) << 6) & 0x07c0)
}

/// State of an SMI transaction from `GM_SMI_CTRL`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Smi {
    Busy,
    Done,
    /// All ones: the register window does not answer.
    IoError,
}

/// Has a read finished (`GM_SMI_CT_RD_VAL`)?
#[must_use]
pub const fn smi_read_state(ctrl: u16) -> Smi {
    if ctrl == 0xffff {
        Smi::IoError
    } else if ctrl & GM_SMI_CT_RD_VAL != 0 {
        Smi::Done
    } else {
        Smi::Busy
    }
}

/// Has a write finished (`GM_SMI_CT_BUSY` clear)?
#[must_use]
pub const fn smi_write_state(ctrl: u16) -> Smi {
    if ctrl == 0xffff {
        Smi::IoError
    } else if ctrl & GM_SMI_CT_BUSY == 0 {
        Smi::Done
    } else {
        Smi::Busy
    }
}

/// One step of a PHY sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Write(u8, u16),
    /// Read, clear bits, set bits, write back.
    Modify(u8, u16, u16),
    /// Remember `PHY_MARV_EXT_ADR` (the page) ...
    SavePage,
    /// ... and write it back.
    RestorePage,
    /// A 16-bit GMAC register (offset inside the GMAC block), not the PHY.
    Gmac(usize, u16),
}

/// A short list of steps, without a heap.
#[derive(Clone, Copy, Debug)]
pub struct Ops {
    ops: [Op; 64],
    len: usize,
}

impl Ops {
    const fn new() -> Self {
        Self { ops: [Op::SavePage; 64], len: 0 }
    }

    fn push(&mut self, op: Op) {
        self.ops[self.len] = op;
        self.len += 1;
    }

    #[must_use]
    pub fn as_slice(&self) -> &[Op] {
        &self.ops[..self.len]
    }
}

/// Auto-negotiation for copper (`SKY2_FLAG_AUTO_SPEED | SKY2_FLAG_AUTO_PAUSE`,
/// every speed the chip has, symmetric and asymmetric pause):
/// (`PHY_MARV_CTRL`, `PHY_MARV_AUNE_ADV`, `PHY_MARV_1000T_CTRL` if gigabit).
#[must_use]
pub const fn autoneg(gigabit: bool) -> (u16, u16, Option<u16>) {
    let ctrl = PHY_CT_RESET | PHY_CT_ANE | PHY_CT_RE_CFG;
    let adv = PHY_AN_CSMA
        | PHY_M_AN_100_FD
        | PHY_M_AN_100_HD
        | PHY_M_AN_10_FD
        | PHY_M_AN_10_HD
        | PHY_M_AN_PC
        | PHY_M_AN_ASP;
    let ct1000 = if gigabit { Some(PHY_M_1000C_AFD | PHY_M_1000C_AHD) } else { None };
    (ctrl, adv, ct1000)
}

/// `PULS_170MS` pulse stretch of the LED control register.
const LED_PULS_170MS: u16 = 4 << 12;
/// `BLINK_84MS` blink rate.
const LED_BLINK_84MS: u16 = 1 << 8;

/// The whole of `sky2_phy_init` for a copper port with auto-negotiation,
/// in order; `mac_cfg` is `B2_MAC_CFG` (the Optima Prime workaround keys on
/// its low nibble).
#[must_use]
pub fn init_ops(info: &ChipInfo, mac_cfg: u8) -> Ops {
    let chip = info.chip;
    let rev = info.rev;
    let f = info.flags;
    let mut ops = Ops::new();

    // Downshift and MAC interface clock on the older PHYs.
    if !f.newer_phy {
        let set = PHY_M_EC_MAC_S_25MHZ
            | if matches!(chip, Chip::Ec) {
                // 88E1040 rev D0+: downshift counter 3x, enabled.
                (2 << 9) | PHY_M_EC_DOWN_S_ENA
            } else {
                // Master 1x, slave 1x.
                1 << 8
            };
        ops.push(Op::Modify(PHY_MARV_EXT_CTRL, PHY_M_EC_M_DSC_MSK | PHY_M_EC_S_DSC_MSK | PHY_M_EC_MAC_S_MSK, set));
    }

    // Automatic crossover; energy detect off and downshift on gigabit PHYs.
    if f.gigabit {
        let (clear, set) = if f.newer_phy {
            (PHY_M_PC_EN_DET_MSK | PHY_M_PC_DSC_MSK, PHY_M_PC_MDIX_AUTO | (2 << 12) | PHY_M_PC_DOWN_S_ENA)
        } else {
            (PHY_M_PC_EN_DET_MSK, PHY_M_PC_MDIX_AUTO)
        };
        ops.push(Op::Modify(PHY_MARV_PHY_CTRL, clear, set));
    } else {
        // On the 10/100 PHYs the MDI-X field sits one bit lower.
        ops.push(Op::Modify(PHY_MARV_PHY_CTRL, 0, PHY_M_PC_MDIX_AUTO >> 1));
        if chip == Chip::FeP && rev == chip::FE2_A0 {
            // Class A driver for FE+ A0.
            ops.push(Op::Modify(PHY_MARV_FE_SPEC_2, 0, PHY_M_FESC_SEL_CL_A));
        }
    }

    // Speed, duplex and flow control follow the PHY (no auto-update bit
    // disabled in the GMAC), then advertise and restart.
    let (ctrl, adv, ct1000) = autoneg(f.gigabit);
    ops.push(Op::Gmac(crate::regs::GM_GP_CTRL, 0));
    if let Some(v) = ct1000 {
        ops.push(Op::Write(PHY_MARV_1000T_CTRL, v));
    }
    ops.push(Op::Write(PHY_MARV_AUNE_ADV, adv));
    ops.push(Op::Write(PHY_MARV_CTRL, ctrl));

    // LEDs.
    let mut ledctrl = LED_PULS_170MS;
    let mut ledover = 0u16;
    match chip {
        Chip::Fe => {
            // 88E3082: blink rate bits sit at 11..9.
            ledctrl |= LED_BLINK_84MS << 1;
            // ACT LED to blink mode (LED_PAR_CTRL_ACT_BL).
            ops.push(Op::Modify(PHY_MARV_FE_LED_PAR, 0xf << 4, 0xb << 4));
        }
        Chip::FeP => {
            // Link partner next page, energy detect off, scrambler on.
            ops.push(Op::Modify(PHY_MARV_PHY_CTRL, PHY_M_PC_ENA_ENE_DT | PHY_M_PC_DIS_SCRAMB, PHY_M_PC_ENA_LIP_NP));
            // LED2 = ACT blink, LED1 = LINK, LED0 = SPEED.
            ops.push(Op::Write(PHY_MARV_FE_LED_PAR, (0xb << 8) | (0x5 << 4) | 0x4));
        }
        Chip::Xl => {
            ops.push(Op::SavePage);
            ops.push(Op::Write(PHY_MARV_EXT_ADR, 3));
            // LINK/ACT, 10/100/1000 LEDs; polarity control.
            ops.push(Op::Write(PHY_MARV_PHY_CTRL, (1 << 12) | (7 << 8) | (7 << 4) | 7));
            ops.push(Op::Write(PHY_MARV_PHY_STAT, (4 << 12) | (4 << 8) | (2 << 6) | (2 << 4) | (2 << 2) | 2));
            ops.push(Op::RestorePage);
        }
        Chip::EcU | Chip::Ex | Chip::Supr => {
            ops.push(Op::SavePage);
            ops.push(Op::Write(PHY_MARV_EXT_ADR, 3));
            ops.push(Op::Write(PHY_MARV_PHY_CTRL, (1 << 12) | (8 << 8) | (7 << 4) | 7));
            // Blink rate in the LED timer control register (page 3).
            ops.push(Op::Write(PHY_MARV_INT_MASK, ledctrl | LED_BLINK_84MS));
            ops.push(Op::RestorePage);
        }
        _ => {
            // Tx LED blinks on activity, Rx LED off.
            ledctrl |= LED_BLINK_84MS | 1;
            ledover |= 2 << 2;
        }
    }

    // AFE fixes and the LED registers.
    if matches!(chip, Chip::EcU | Chip::Ul2) {
        ops.push(Op::Write(PHY_MARV_EXT_ADR, 255));
        // Larger 10BASE-T differential amplitude.
        ops.push(Op::Write(0x18, 0xaa99));
        ops.push(Op::Write(0x17, 0x2011));
        if chip == Chip::EcU {
            // IEEE A/B symmetry in 1000BASE-T.
            ops.push(Op::Write(0x18, 0xa204));
            ops.push(Op::Write(0x17, 0x2002));
        }
        ops.push(Op::Write(PHY_MARV_EXT_ADR, 0));
    } else if chip == Chip::FeP && rev == chip::FE2_A0 {
        // Integrated resistor calibration.
        ops.push(Op::Write(PHY_MARV_PAGE_ADDR, 17));
        ops.push(Op::Write(PHY_MARV_PAGE_DATA, 0x3f60));
    } else if chip == Chip::Opt && rev == 0 {
        // RDAC termination.
        ops.push(Op::Write(PHY_MARV_EXT_ADR, 0x00ff));
        ops.push(Op::Write(24, 0x2800));
        ops.push(Op::Write(23, 0x2001));
        ops.push(Op::Write(PHY_MARV_EXT_ADR, 0));
    } else if chip != Chip::Ex && chip.id() < Chip::Supr.id() {
        ops.push(Op::Write(PHY_MARV_LED_CTRL, ledctrl));
        if ledover != 0 {
            ops.push(Op::Write(PHY_MARV_LED_OVER, ledover));
        }
    } else if chip == Chip::Prm && mac_cfg & 0xf == 0x7 {
        // OptimaEEE rev Z0 PHY set-up from the vendor driver.
        ops.push(Op::Write(PHY_MARV_EXT_ADR, 0x00fb));
        for (reg, val) in [(1, 0x4099), (3, 0x1120), (11, 0x113c), (14, 0x8100), (15, 0x112a), (17, 0x1008)] {
            ops.push(Op::Write(reg, val));
        }
        ops.push(Op::Write(PHY_MARV_EXT_ADR, 0x00fc));
        ops.push(Op::Write(1, 0x20b0));
        ops.push(Op::Write(PHY_MARV_EXT_ADR, 0x00ff));
        for (reg, val) in OPTIMA_EEE_AFE {
            ops.push(Op::Write(17, val));
            ops.push(Op::Write(16, reg | (1 << 13)));
        }
        ops.push(Op::Write(PHY_MARV_EXT_ADR, 0));
        // 10BASE-Te (EEE).
        ops.push(Op::Modify(PHY_MARV_EXT_CTRL, 0, PHY_M_10B_TE_ENABLE));
    }

    // Interrupt on auto-negotiation complete.
    ops.push(Op::Write(PHY_MARV_INT_MASK, PHY_M_IS_AN_COMPL));
    ops
}

/// AFE register/value pairs of the OptimaEEE workaround (`eee_afe`).
const OPTIMA_EEE_AFE: [(u16, u16); 15] = [
    (0x156, 0x58ce),
    (0x153, 0x99eb),
    (0x141, 0x8064),
    (0x000, 0x0000),
    (0x151, 0x8433),
    (0x14b, 0x8c44),
    (0x14c, 0x0f90),
    (0x14f, 0x39aa),
    (0x14d, 0xba33),
    (0x144, 0x0048),
    (0x152, 0x2010),
    (0x140, 0x4444),
    (0x154, 0x2f3b),
    (0x158, 0xb203),
    (0x157, 0x2029),
];

/// A link as the PHY reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub mbps: u32,
    pub full_duplex: bool,
}

/// `PHY_MARV_PHY_STAT` as a link: up only once speed and duplex are
/// resolved (`sky2_autoneg_done`, `sky2_phy_speed`).
#[must_use]
pub const fn link(aux: u16, gigabit: bool) -> Option<Link> {
    if aux & PHY_M_PS_LINK_UP == 0 || aux & PHY_M_PS_SPDUP_RES == 0 {
        return None;
    }
    let mbps = if !gigabit {
        if aux & PHY_M_PS_SPEED_100 != 0 { 100 } else { 10 }
    } else {
        match aux & PHY_M_PS_SPEED_MSK {
            PHY_M_PS_SPEED_1000 => 1000,
            PHY_M_PS_SPEED_100 => 100,
            _ => 10,
        }
    };
    Some(Link { mbps, full_duplex: aux & PHY_M_PS_FULL_DUP != 0 })
}

/// Flow control after negotiation (`enum flow_control`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    None,
    /// We send pause frames.
    Tx,
    /// We honour received pause frames.
    Rx,
    Both,
}

impl Flow {
    /// `GMC_PAUSE_ON` in `GMAC_CTRL`?
    #[must_use]
    pub const fn pause_on(self) -> bool {
        matches!(self, Self::Tx | Self::Both)
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Tx => "tx",
            Self::Rx => "rx",
            Self::Both => "both",
        }
    }
}

/// The pause resolution of `sky2_autoneg_done` (IEEE 802.3 Annex 28B) for
/// copper: our advertisement, the partner's, the result and the chip.
#[must_use]
pub const fn flow(advert: u16, lpa: u16, link: Link, chip: Chip) -> Flow {
    const CAP: u16 = PHY_M_AN_PC;
    const ASYM: u16 = PHY_M_AN_ASP;
    let mut flow = Flow::None;
    if advert & CAP != 0 {
        if lpa & CAP != 0 {
            flow = Flow::Both;
        } else if advert & ASYM != 0 {
            flow = Flow::Rx;
        }
    } else if advert & ASYM != 0 && lpa & CAP != 0 && lpa & ASYM != 0 {
        flow = Flow::Tx;
    }
    if !link.full_duplex && link.mbps < 1000 && !matches!(chip, Chip::EcU | Chip::Ex) {
        flow = Flow::None;
    }
    flow
}

/// `GM_SERIAL_MODE` inter-packet gap for a speed (`sky2_set_ipg`).
#[must_use]
pub const fn serial_mode_ipg(serial_mode: u16, mbps: u32) -> u16 {
    let ipg = if mbps > 100 { crate::regs::IPG_DATA_DEF_1000 } else { crate::regs::IPG_DATA_DEF_10_100 };
    (serial_mode & !crate::regs::GM_SMOD_IPG_MSK) | ipg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chip::identify;

    #[test]
    fn smi_words() {
        assert_eq!(smi_read(PHY_MARV_PHY_STAT), (0x11 << 6) | 0x20);
        assert_eq!(smi_write(PHY_MARV_CTRL), 0);
        assert_eq!(smi_write(0x1f), 0x07c0);
        assert_eq!(smi_read_state(0x0030), Smi::Done);
        assert_eq!(smi_read_state(0x0028), Smi::Busy);
        assert_eq!(smi_write_state(0x0000), Smi::Done);
        assert_eq!(smi_write_state(0x0008), Smi::Busy);
        assert_eq!(smi_read_state(0xffff), Smi::IoError);
    }

    #[test]
    fn autoneg_values() {
        assert_eq!(autoneg(true), (0x9200, 0x0de1, Some(0x0300)));
        assert_eq!(autoneg(false), (0x9200, 0x0de1, None));
    }

    #[test]
    fn link_decoding() {
        let up1000 = PHY_M_PS_LINK_UP | PHY_M_PS_SPDUP_RES | PHY_M_PS_SPEED_1000 | PHY_M_PS_FULL_DUP;
        assert_eq!(link(up1000, true), Some(Link { mbps: 1000, full_duplex: true }));
        let up100 = PHY_M_PS_LINK_UP | PHY_M_PS_SPDUP_RES | PHY_M_PS_SPEED_100;
        assert_eq!(link(up100, true), Some(Link { mbps: 100, full_duplex: false }));
        assert_eq!(link(up100, false), Some(Link { mbps: 100, full_duplex: false }));
        // Up but not resolved yet: still down for us.
        assert_eq!(link(PHY_M_PS_LINK_UP, true), None);
        assert_eq!(link(0, true), None);
    }

    #[test]
    fn pause_resolution() {
        let full = Link { mbps: 1000, full_duplex: true };
        let ours = PHY_M_AN_PC | PHY_M_AN_ASP;
        assert_eq!(flow(ours, PHY_M_AN_PC, full, Chip::Ec), Flow::Both);
        assert_eq!(flow(ours, 0, full, Chip::Ec), Flow::Rx);
        assert_eq!(flow(PHY_M_AN_ASP, PHY_M_AN_PC | PHY_M_AN_ASP, full, Chip::Ec), Flow::Tx);
        let half = Link { mbps: 100, full_duplex: false };
        assert_eq!(flow(ours, PHY_M_AN_PC, half, Chip::Ec), Flow::None);
        assert_eq!(flow(ours, PHY_M_AN_PC, half, Chip::EcU), Flow::Both);
        assert!(Flow::Both.pause_on() && !Flow::Rx.pause_on());
    }

    #[test]
    fn init_sequence_ec() {
        // 88E8053 (EC rev A2): older PHY, default LEDs.
        let info = identify(0xb6, 0x10).unwrap();
        let ops = init_ops(&info, 0x10);
        let s = ops.as_slice();
        assert_eq!(s[0], Op::Modify(PHY_MARV_EXT_CTRL, 0x0f70, 0x0570));
        assert_eq!(s[1], Op::Modify(PHY_MARV_PHY_CTRL, 0x0300, 0x0060));
        assert_eq!(s[2], Op::Gmac(crate::regs::GM_GP_CTRL, 0));
        assert_eq!(s[3], Op::Write(PHY_MARV_1000T_CTRL, 0x0300));
        assert_eq!(s[4], Op::Write(PHY_MARV_AUNE_ADV, 0x0de1));
        assert_eq!(s[5], Op::Write(PHY_MARV_CTRL, 0x9200));
        assert_eq!(s[6], Op::Write(PHY_MARV_LED_CTRL, 0x4101));
        assert_eq!(s[7], Op::Write(PHY_MARV_LED_OVER, 0x0008));
        assert_eq!(s[8], Op::Write(PHY_MARV_INT_MASK, PHY_M_IS_AN_COMPL));
        assert_eq!(s.len(), 9);
    }

    #[test]
    fn init_sequence_ec_ultra() {
        // 88E8056 (EC Ultra B0): newer PHY downshift, page-3 LEDs, AFE fixes.
        let info = identify(0xb4, 0x30).unwrap();
        let s = init_ops(&info, 0x30);
        let s = s.as_slice();
        assert_eq!(s[0], Op::Modify(PHY_MARV_PHY_CTRL, 0x7300, 0x2860));
        assert!(s.contains(&Op::Write(PHY_MARV_PHY_CTRL, 0x1877)));
        assert!(s.contains(&Op::Write(0x18, 0xa204)));
        // Register 0x18 is written only as the AFE page data, never as LED control.
        assert!(!s.iter().any(|op| matches!(op, Op::Write(PHY_MARV_LED_CTRL, 0x4000..=0x4fff))));
        assert!(!s.iter().any(|op| matches!(op, Op::Write(PHY_MARV_LED_OVER, _))));
        assert_eq!(*s.last().unwrap(), Op::Write(PHY_MARV_INT_MASK, PHY_M_IS_AN_COMPL));
        let saves = s.iter().filter(|op| **op == Op::SavePage).count();
        let restores = s.iter().filter(|op| **op == Op::RestorePage).count();
        assert_eq!((saves, restores), (1, 1));
    }

    #[test]
    fn init_sequence_fast_ethernet() {
        // 88E8040 (FE+ A0): no 1000BASE-T register, class A driver, calibration.
        let info = identify(0xb8, 0x00).unwrap();
        let s = init_ops(&info, 0);
        let s = s.as_slice();
        assert!(!s.iter().any(|op| matches!(op, Op::Write(PHY_MARV_1000T_CTRL, _))));
        assert!(s.contains(&Op::Modify(PHY_MARV_PHY_CTRL, 0, 0x0030)));
        assert!(s.contains(&Op::Modify(PHY_MARV_FE_SPEC_2, 0, PHY_M_FESC_SEL_CL_A)));
        assert!(s.contains(&Op::Write(PHY_MARV_PAGE_DATA, 0x3f60)));
        assert!(s.contains(&Op::Write(PHY_MARV_FE_LED_PAR, 0x0b54)));
    }

    #[test]
    fn init_sequence_optima_prime() {
        let info = identify(0xbd, 0x27).unwrap();
        let s = init_ops(&info, 0x27);
        let s = s.as_slice();
        assert!(s.contains(&Op::Write(16, 0x156 | (1 << 13))));
        assert!(s.contains(&Op::Modify(PHY_MARV_EXT_CTRL, 0, PHY_M_10B_TE_ENABLE)));
        // Without the Z0 marker none of it.
        let s2 = init_ops(&info, 0x20);
        assert!(!s2.as_slice().iter().any(|op| matches!(op, Op::Write(16, _))));
    }

    #[test]
    fn ipg() {
        assert_eq!(serial_mode_ipg(0x2200 | 0x1e, 100), 0x2218);
        assert_eq!(serial_mode_ipg(0x2218, 1000), 0x221e);
    }
}
