//! Which Yukon-2 is inside: `B2_CHIP_ID`, the revision in `B2_MAC_CFG`, and
//! the capability flags Linux `sky2_init` derives from them.

/// Chip family by `B2_CHIP_ID` (Linux `CHIP_ID_YUKON_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Chip {
    /// 0xb3, Yukon-2 XL (88E8021/8022/8061/8062).
    Xl,
    /// 0xb4, Yukon-2 EC Ultra (88E8055/8056/8070/8072/8075).
    EcU,
    /// 0xb5, Yukon-2 Extreme (88E8071).
    Ex,
    /// 0xb6, Yukon-2 EC (88E8050/8052/8053/8058, 88EC03x).
    Ec,
    /// 0xb7, Yukon-2 FE (88E8035/8036/8038).
    Fe,
    /// 0xb8, Yukon-2 FE+ (88E8039/8040/8040T/8042/8048).
    FeP,
    /// 0xb9, Yukon-2 Supreme (88E8057).
    Supr,
    /// 0xba, Yukon-2 Ultra 2 (88E8057 variants).
    Ul2,
    /// 0xbc, Yukon-2 Optima (88E8059).
    Opt,
    /// 0xbd, Yukon-2 Optima Prime / OptimaEEE (88E8079).
    Prm,
    /// 0xbe, Yukon-2 Optima 2.
    Op2,
}

impl Chip {
    /// The family of a `B2_CHIP_ID` value; `None` for anything else (0xbb
    /// is unassigned, below 0xb3 are the first Yukon and Genesis of `skge`).
    #[must_use]
    pub const fn from_id(id: u8) -> Option<Self> {
        Some(match id {
            0xb3 => Self::Xl,
            0xb4 => Self::EcU,
            0xb5 => Self::Ex,
            0xb6 => Self::Ec,
            0xb7 => Self::Fe,
            0xb8 => Self::FeP,
            0xb9 => Self::Supr,
            0xba => Self::Ul2,
            0xbc => Self::Opt,
            0xbd => Self::Prm,
            0xbe => Self::Op2,
            _ => return None,
        })
    }

    /// The `B2_CHIP_ID` value.
    #[must_use]
    pub const fn id(self) -> u8 {
        match self {
            Self::Xl => 0xb3,
            Self::EcU => 0xb4,
            Self::Ex => 0xb5,
            Self::Ec => 0xb6,
            Self::Fe => 0xb7,
            Self::FeP => 0xb8,
            Self::Supr => 0xb9,
            Self::Ul2 => 0xba,
            Self::Opt => 0xbc,
            Self::Prm => 0xbd,
            Self::Op2 => 0xbe,
        }
    }

    /// The name Linux prints (`sky2_name`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Xl => "XL",
            Self::EcU => "EC Ultra",
            Self::Ex => "Extreme",
            Self::Ec => "EC",
            Self::Fe => "FE",
            Self::FeP => "FE+",
            Self::Supr => "Supreme",
            Self::Ul2 => "UL 2",
            Self::Opt => "Optima",
            Self::Prm => "OptimaEEE",
            Self::Op2 => "Optima 2",
        }
    }

    /// Core clock in MHz (`sky2_mhz`): the status timers count in it.
    #[must_use]
    pub const fn mhz(self) -> u32 {
        match self {
            Self::Fe => 100,
            Self::FeP => 50,
            Self::Xl => 156,
            _ => 125,
        }
    }

    /// Microseconds in core clocks (`sky2_us2clk`).
    #[must_use]
    pub const fn us_to_clk(self, us: u32) -> u32 {
        self.mhz() * us
    }

    /// Optima family (Optima, Optima Prime, Optima 2): PSM, PHY quick link.
    #[must_use]
    pub const fn optima(self) -> bool {
        matches!(self, Self::Opt | Self::Prm | Self::Op2)
    }
}

/// What a chip can and needs (`SKY2_HW_*` of `sky2_init`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub gigabit: bool,
    /// 88E1112/88E1149 and later PHY: other downshift bits.
    pub newer_phy: bool,
    /// New list-element format (LSOv2, checksum in the status LE).
    pub new_le: bool,
    /// Transmit checksum computed without a TCPSTART element.
    pub auto_tx_sum: bool,
    /// Additional PHY/clock power registers (`PCI_DEV_REG3..5`).
    pub adv_power_ctl: bool,
    /// RSS hashing does not work: leave the RSS bits alone.
    pub rss_broken: bool,
    pub vlan_broken: bool,
}

/// A chip as found: family, revision and flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChipInfo {
    pub chip: Chip,
    pub rev: u8,
    pub flags: Flags,
}

/// Why a chip is not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `B2_CHIP_ID` names no Yukon-2.
    UnknownChip(u8),
    /// Yukon-EC rev A1: Linux refuses it too ("requires untested workarounds").
    EcA1,
}

/// `CHIP_REV_YU_XL_A1`.
pub const XL_A1: u8 = 1;
/// `CHIP_REV_YU_XL_A2`.
pub const XL_A2: u8 = 2;
/// `CHIP_REV_YU_EC_A1`.
pub const EC_A1: u8 = 0;
/// `CHIP_REV_YU_EC_U_A0`.
pub const EC_U_A0: u8 = 1;
/// `CHIP_REV_YU_EC_U_B1`.
pub const EC_U_B1: u8 = 5;
/// `CHIP_REV_YU_EX_A0`.
pub const EX_A0: u8 = 1;
/// `CHIP_REV_YU_EX_B0`.
pub const EX_B0: u8 = 2;
/// `CHIP_REV_YU_FE2_A0`.
pub const FE2_A0: u8 = 0;
/// `CHIP_REV_YU_SU_A0`.
pub const SU_A0: u8 = 0;
/// `CHIP_REV_YU_SU_B0`.
pub const SU_B0: u8 = 1;
/// `CHIP_REV_YU_PRM_A0`.
pub const PRM_A0: u8 = 2;

/// The chip revision from `B2_MAC_CFG` (bits 7..4).
#[must_use]
pub const fn revision(mac_cfg: u8) -> u8 {
    (mac_cfg & 0xf0) >> 4
}

/// `sky2_init`: family, revision and flags of a `B2_CHIP_ID`/`B2_MAC_CFG` pair.
pub fn identify(chip_id: u8, mac_cfg: u8) -> Result<ChipInfo, Refusal> {
    let chip = Chip::from_id(chip_id).ok_or(Refusal::UnknownChip(chip_id))?;
    let rev = revision(mac_cfg);
    let mut f = Flags::default();
    match chip {
        Chip::Xl => {
            f.gigabit = true;
            f.newer_phy = true;
            f.rss_broken = rev < XL_A2;
        }
        Chip::EcU => {
            f.gigabit = true;
            f.newer_phy = true;
            f.adv_power_ctl = true;
        }
        Chip::Ex => {
            f.gigabit = true;
            f.newer_phy = true;
            f.new_le = true;
            f.adv_power_ctl = true;
            f.auto_tx_sum = rev != EX_B0;
        }
        Chip::Ec => {
            if rev == EC_A1 {
                return Err(Refusal::EcA1);
            }
            f.gigabit = true;
            f.rss_broken = true;
        }
        Chip::Fe => f.rss_broken = true,
        Chip::FeP => {
            f.newer_phy = true;
            f.new_le = true;
            f.auto_tx_sum = true;
            f.adv_power_ctl = true;
            f.vlan_broken = rev == FE2_A0;
        }
        Chip::Supr => {
            f.gigabit = true;
            f.newer_phy = true;
            f.new_le = true;
            f.auto_tx_sum = true;
            f.adv_power_ctl = true;
        }
        Chip::Ul2 => {
            f.gigabit = true;
            f.adv_power_ctl = true;
        }
        Chip::Opt | Chip::Prm | Chip::Op2 => {
            f.gigabit = true;
            f.new_le = true;
            f.adv_power_ctl = true;
        }
    }
    Ok(ChipInfo { chip, rev, flags: f })
}

/// `B2_PMD_TYP`: 'L' (long-wave), 'S' (short-wave) and 'P' (SFP) are fibre
/// PHYs; copper boards read 'T' (or 0/'1' on some LOMs).
#[must_use]
pub const fn fibre_pmd(pmd: u8) -> bool {
    matches!(pmd, b'L' | b'S' | b'P')
}

/// Both MACs present and the second link active (`B2_Y2_HW_RES`,
/// `B2_Y2_CLK_GATE`): dual-port cards.
#[must_use]
pub const fn ports(hw_res: u8, clk_gate: u8) -> usize {
    if hw_res & crate::regs::CFG_DUAL_MAC_MSK == crate::regs::CFG_DUAL_MAC_MSK
        && clk_gate & crate::regs::Y2_STATUS_LNK2_INAC == 0
    {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_chip_round_trips() {
        for id in 0u8..=255 {
            if let Some(chip) = Chip::from_id(id) {
                assert_eq!(chip.id(), id);
            }
        }
        assert_eq!(Chip::from_id(0xbb), None);
        assert_eq!(Chip::from_id(0xb0), None); // first Yukon: skge
        assert_eq!(Chip::from_id(0xb6).map(Chip::name), Some("EC"));
        assert_eq!(Chip::from_id(0xbd).map(Chip::name), Some("OptimaEEE"));
    }

    #[test]
    fn flags_as_linux() {
        // 88E8056: EC Ultra.
        let ecu = identify(0xb4, 0x30).unwrap();
        assert_eq!((ecu.chip, ecu.rev), (Chip::EcU, 3));
        assert!(ecu.flags.gigabit && ecu.flags.newer_phy && ecu.flags.adv_power_ctl && !ecu.flags.new_le);
        // 88E8071: Extreme B0 has no auto Tx checksum, others have.
        assert!(!identify(0xb5, 0x20).unwrap().flags.auto_tx_sum);
        assert!(identify(0xb5, 0x10).unwrap().flags.auto_tx_sum);
        // FE and FE+: fast Ethernet only.
        assert!(!identify(0xb7, 0x10).unwrap().flags.gigabit);
        let fep = identify(0xb8, 0x00).unwrap();
        assert!(!fep.flags.gigabit && fep.flags.new_le && fep.flags.vlan_broken);
        // 88E8059 Optima.
        let opt = identify(0xbc, 0x00).unwrap();
        assert!(opt.flags.gigabit && opt.flags.new_le && !opt.flags.newer_phy && opt.chip.optima());
        // XL before A2: RSS broken.
        assert!(identify(0xb3, 0x10).unwrap().flags.rss_broken);
        assert!(!identify(0xb3, 0x20).unwrap().flags.rss_broken);
    }

    #[test]
    fn refusals() {
        assert_eq!(identify(0xb6, 0x00), Err(Refusal::EcA1));
        assert!(identify(0xb6, 0x10).is_ok());
        assert_eq!(identify(0xbb, 0), Err(Refusal::UnknownChip(0xbb)));
        assert_eq!(identify(0xff, 0), Err(Refusal::UnknownChip(0xff)));
    }

    #[test]
    fn clocks_and_media() {
        assert_eq!(Chip::Ec.us_to_clk(1000), 125_000);
        assert_eq!(Chip::FeP.us_to_clk(20), 1000);
        assert_eq!(Chip::Xl.mhz(), 156);
        assert!(fibre_pmd(b'S') && fibre_pmd(b'L') && fibre_pmd(b'P'));
        assert!(!fibre_pmd(b'T') && !fibre_pmd(0));
        assert_eq!(ports(0x03, 0x00), 2);
        assert_eq!(ports(0x03, 0x80), 1);
        assert_eq!(ports(0x01, 0x00), 1);
    }
}
