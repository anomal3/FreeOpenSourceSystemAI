//! Which card it is: the PCI device ID table of Linux `e1000e`
//! (`drivers/net/ethernet/intel/e1000e/hw.h`, `netdev.c` `e1000_pci_tbl`) and
//! `igb` (`igb/e1000_hw.h`, `igb_main.c` `igb_pci_tbl`), re-typed with the
//! Linux names in the comments: only the numbers and what they are.
//!
//! An ID gives the MAC type (the register set and the work-arounds it needs)
//! and the medium. The kernel drives copper parts; fibre, SerDes, SGMII and
//! backplane variants (server and SoC parts) are named but not driven, as are
//! ICH8 (`82566`/`82562`, a FIFO work-around we do not do), the 80003ES2LAN
//! (GG82563 PHY behind Kumeran) and the I354 SoC.

/// Which Linux driver the card belongs to — also the name the kernel gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Driver {
    E1000e,
    Igb,
}

impl Driver {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::E1000e => "e1000e",
            Self::Igb => "igb",
        }
    }
}

/// MAC type (Linux `enum e1000_mac_type`). The order inside each driver is
/// the order of the hardware generations; [`Mac::rank`] compares them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mac {
    // e1000e, standalone PCIe controllers.
    M82571,
    M82572,
    M82573,
    M82574,
    M82583,
    Es2lan80003,
    // e1000e, MAC in the chipset (ICH/PCH) with an external PHY.
    Ich8,
    Ich9,
    Ich10,
    /// Ibex Peak: 82577/82578.
    Pch,
    /// Cougar Point / Panther Point: 82579.
    Pch2,
    /// Lynx Point / Wildcat Point: I217, I218.
    Lpt,
    /// Sunrise Point / Lewisburg / Kaby Lake: I219 (1)…(5).
    Spt,
    /// Cannon Point / Ice Point / Comet Point: I219 (6)…(12).
    Cnp,
    /// Tiger Point: I219 (13)…(15).
    Tgp,
    /// Alder Point / Raptor Point: I219 (16), (17), (19), (22), (23).
    Adp,
    /// Meteor Point / Arrow Lake: I219 (18), (24).
    Mtp,
    /// Lunar Point: I219 (20), (21).
    Lnp,
    /// Panther Point (Panther Lake) and Nova Lake: I219 (25)…(29).
    Ptp,
    // igb.
    M82575,
    M82576,
    M82580,
    I350,
    I354,
    I210,
    I211,
}

impl Mac {
    #[must_use]
    pub const fn driver(self) -> Driver {
        match self {
            Self::M82575 | Self::M82576 | Self::M82580 | Self::I350 | Self::I354 | Self::I210 | Self::I211 => {
                Driver::Igb
            }
            _ => Driver::E1000e,
        }
    }

    /// Position in the generation order of its own driver.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::M82571 => 0,
            Self::M82572 => 1,
            Self::M82573 => 2,
            Self::M82574 => 3,
            Self::M82583 => 4,
            Self::Es2lan80003 => 5,
            Self::Ich8 => 10,
            Self::Ich9 => 11,
            Self::Ich10 => 12,
            Self::Pch => 13,
            Self::Pch2 => 14,
            Self::Lpt => 15,
            Self::Spt => 16,
            Self::Cnp => 17,
            Self::Tgp => 18,
            Self::Adp => 19,
            Self::Mtp => 20,
            Self::Lnp => 21,
            Self::Ptp => 22,
            Self::M82575 => 30,
            Self::M82576 => 31,
            Self::M82580 => 32,
            Self::I350 => 33,
            Self::I354 => 34,
            Self::I210 => 35,
            Self::I211 => 36,
        }
    }

    /// `self >= other` as Linux writes `hw->mac.type >= e1000_pch_spt`.
    /// Across drivers the answer is `false` both ways.
    #[must_use]
    pub const fn at_least(self, other: Self) -> bool {
        matches!(
            (self.driver(), other.driver()),
            (Driver::E1000e, Driver::E1000e) | (Driver::Igb, Driver::Igb)
        ) && self.rank() >= other.rank()
    }

    /// The MAC lives in the chipset (ICH8 and later): NVM in the SPI flash,
    /// PHY behind MDIC with the software flag in `EXTCNF_CTRL`.
    #[must_use]
    pub const fn ich(self) -> bool {
        self.at_least(Self::Ich8)
    }

    /// 82577 and later: the PHY has the `HV` page layout, the interconnect
    /// can be in SMBus mode, and the ME may own the PHY.
    #[must_use]
    pub const fn pch(self) -> bool {
        self.at_least(Self::Pch)
    }

    /// Linux name of the MAC type, for the log.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::M82571 => "82571",
            Self::M82572 => "82572",
            Self::M82573 => "82573",
            Self::M82574 => "82574",
            Self::M82583 => "82583",
            Self::Es2lan80003 => "80003es2lan",
            Self::Ich8 => "ich8lan",
            Self::Ich9 => "ich9lan",
            Self::Ich10 => "ich10lan",
            Self::Pch => "pchlan",
            Self::Pch2 => "pch2lan",
            Self::Lpt => "pch_lpt",
            Self::Spt => "pch_spt",
            Self::Cnp => "pch_cnp",
            Self::Tgp => "pch_tgp",
            Self::Adp => "pch_adp",
            Self::Mtp => "pch_mtp",
            Self::Lnp => "pch_lnp",
            Self::Ptp => "pch_ptp",
            Self::M82575 => "82575",
            Self::M82576 => "82576",
            Self::M82580 => "82580",
            Self::I350 => "i350",
            Self::I354 => "i354",
            Self::I210 => "i210",
            Self::I211 => "i211",
        }
    }
}

/// What the port is wired to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Copper,
    Fiber,
    Serdes,
    Sgmii,
    Backplane,
}

/// One PCI device ID.
#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub device: u16,
    pub mac: Mac,
    pub media: Media,
    /// Chip name for the log: `I219-V (7)`, `82574L`.
    pub chip: &'static str,
    /// The name Windows shows in «Сетевые подключения».
    pub product: &'static str,
}

impl Model {
    /// Does the kernel run this card (copper, not ICH8/80003/I354).
    #[must_use]
    pub const fn driven(&self) -> bool {
        matches!(self.media, Media::Copper) && !matches!(self.mac, Mac::Ich8 | Mac::Es2lan80003 | Mac::I354)
    }

    #[must_use]
    pub const fn driver(&self) -> Driver {
        self.mac.driver()
    }
}

pub const VENDOR_INTEL: u16 = 0x8086;

const fn m(device: u16, mac: Mac, media: Media, chip: &'static str, product: &'static str) -> Model {
    Model { device, mac, media, chip, product }
}

use Mac::*;
use Media::*;

/// Every ID of `e1000_pci_tbl` and `igb_pci_tbl`.
pub const MODELS: &[Model] = &[
    // ---- e1000e: 82571/82572 (board_82571, board_82572) ----
    m(0x105E, M82571, Copper, "82571EB", "Intel(R) PRO/1000 PT Dual Port Network Connection"), // 82571EB_COPPER
    m(0x105F, M82571, Fiber, "82571EB", "Intel(R) PRO/1000 PF Dual Port Server Adapter"),       // 82571EB_FIBER
    m(0x1060, M82571, Serdes, "82571EB", "Intel(R) PRO/1000 PB Dual Port Server Connection"),   // 82571EB_SERDES
    m(0x10A4, M82571, Copper, "82571EB", "Intel(R) PRO/1000 PT Quad Port Server Adapter"),      // 82571EB_QUAD_COPPER
    m(0x10D5, M82571, Copper, "82571PT", "Intel(R) PRO/1000 PT Quad Port LP Server Adapter"),   // 82571PT_QUAD_COPPER
    m(0x10A5, M82571, Fiber, "82571EB", "Intel(R) PRO/1000 PF Quad Port Server Adapter"),       // 82571EB_QUAD_FIBER
    m(0x10BC, M82571, Copper, "82571EB", "Intel(R) PRO/1000 PT Quad Port LP Server Adapter"),   // 82571EB_QUAD_COPPER_LP
    m(0x10D9, M82571, Serdes, "82571EB", "Intel(R) 82571EB Dual Port Gigabit Mezzanine Adapter"), // 82571EB_SERDES_DUAL
    m(0x10DA, M82571, Serdes, "82571EB", "Intel(R) 82571EB Quad Port Gigabit Mezzanine Adapter"), // 82571EB_SERDES_QUAD
    m(0x107D, M82572, Copper, "82572EI", "Intel(R) PRO/1000 PT Network Connection"),            // 82572EI_COPPER
    m(0x107E, M82572, Fiber, "82572EI", "Intel(R) PRO/1000 PF Network Connection"),             // 82572EI_FIBER
    m(0x107F, M82572, Serdes, "82572EI", "Intel(R) PRO/1000 PB Server Connection"),             // 82572EI_SERDES
    m(0x10B9, M82572, Copper, "82572EI", "Intel(R) PRO/1000 PT Desktop Adapter"),               // 82572EI
    // ---- 82573 / 82574 / 82583 ----
    m(0x108B, M82573, Copper, "82573V", "Intel(R) PRO/1000 PM Network Connection"),   // 82573E
    m(0x108C, M82573, Copper, "82573E", "Intel(R) PRO/1000 PM Network Connection"),   // 82573E_IAMT
    m(0x109A, M82573, Copper, "82573L", "Intel(R) PRO/1000 PL Network Connection"),   // 82573L
    m(0x10D3, M82574, Copper, "82574L", "Intel(R) 82574L Gigabit Network Connection"), // 82574L (QEMU `-device e1000e`)
    m(0x10F6, M82574, Copper, "82574LA", "Intel(R) 82574L Gigabit Network Connection"), // 82574LA
    m(0x150C, M82583, Copper, "82583V", "Intel(R) 82583V Gigabit Network Connection"), // 82583V
    // ---- 80003ES2LAN (board_80003es2lan) ----
    m(0x1096, Es2lan80003, Copper, "80003ES2LAN", "Intel(R) PRO/1000 EB Network Connection"),        // COPPER_DPT
    m(0x1098, Es2lan80003, Serdes, "80003ES2LAN", "Intel(R) PRO/1000 EB Backplane Connection"),      // SERDES_DPT
    m(0x10BA, Es2lan80003, Copper, "80003ES2LAN", "Intel(R) PRO/1000 EB1 Network Connection"),       // COPPER_SPT
    m(0x10BB, Es2lan80003, Serdes, "80003ES2LAN", "Intel(R) PRO/1000 EB1 Backplane Connection"),     // SERDES_SPT
    // ---- ICH8 (board_ich8lan) ----
    m(0x104C, Ich8, Copper, "82562V", "Intel(R) 82562V 10/100 Network Connection"),       // ICH8_IFE
    m(0x10C4, Ich8, Copper, "82562GT", "Intel(R) 82562GT 10/100 Network Connection"),     // ICH8_IFE_GT
    m(0x10C5, Ich8, Copper, "82562G", "Intel(R) 82562G 10/100 Network Connection"),       // ICH8_IFE_G
    m(0x104A, Ich8, Copper, "82566DM", "Intel(R) 82566DM Gigabit Network Connection"),    // ICH8_IGP_AMT
    m(0x104B, Ich8, Copper, "82566DC", "Intel(R) 82566DC Gigabit Network Connection"),    // ICH8_IGP_C
    m(0x104D, Ich8, Copper, "82566MC", "Intel(R) 82566MC Gigabit Network Connection"),    // ICH8_IGP_M
    m(0x1049, Ich8, Copper, "82566MM", "Intel(R) 82566MM Gigabit Network Connection"),    // ICH8_IGP_M_AMT
    m(0x1501, Ich8, Copper, "82567V-3", "Intel(R) 82567V-3 Gigabit Network Connection"),  // ICH8_82567V_3
    // ---- ICH9 (board_ich9lan) ----
    m(0x10BD, Ich9, Copper, "82566DM-2", "Intel(R) 82566DM-2 Gigabit Network Connection"), // ICH9_IGP_AMT
    m(0x294C, Ich9, Copper, "82566DC-2", "Intel(R) 82566DC-2 Gigabit Network Connection"), // ICH9_IGP_C
    m(0x10C0, Ich9, Copper, "82562V-2", "Intel(R) 82562V-2 10/100 Network Connection"),    // ICH9_IFE
    m(0x10C2, Ich9, Copper, "82562G-2", "Intel(R) 82562G-2 10/100 Network Connection"),    // ICH9_IFE_G
    m(0x10C3, Ich9, Copper, "82562GT-2", "Intel(R) 82562GT-2 10/100 Network Connection"),  // ICH9_IFE_GT
    m(0x10E5, Ich9, Copper, "82567LM-4", "Intel(R) 82567LM-4 Gigabit Network Connection"), // ICH9_BM
    m(0x10F5, Ich9, Copper, "82567LM", "Intel(R) 82567LM Gigabit Network Connection"),     // ICH9_IGP_M_AMT
    m(0x10BF, Ich9, Copper, "82567LF", "Intel(R) 82567LF Gigabit Network Connection"),     // ICH9_IGP_M
    m(0x10CB, Ich9, Copper, "82567V", "Intel(R) 82567V Gigabit Network Connection"),       // ICH9_IGP_M_V
    // ---- ICH10 (board_ich10lan) ----
    m(0x10CC, Ich10, Copper, "82567LM-2", "Intel(R) 82567LM-2 Gigabit Network Connection"), // ICH10_R_BM_LM
    m(0x10CD, Ich10, Copper, "82567LF-2", "Intel(R) 82567LF-2 Gigabit Network Connection"), // ICH10_R_BM_LF
    m(0x10CE, Ich10, Copper, "82567V-2", "Intel(R) 82567V-2 Gigabit Network Connection"),   // ICH10_R_BM_V
    m(0x10DE, Ich10, Copper, "82567LM-3", "Intel(R) 82567LM-3 Gigabit Network Connection"), // ICH10_D_BM_LM
    m(0x10DF, Ich10, Copper, "82567LF-3", "Intel(R) 82567LF-3 Gigabit Network Connection"), // ICH10_D_BM_LF
    m(0x1525, Ich10, Copper, "82567V-4", "Intel(R) 82567V-4 Gigabit Network Connection"),   // ICH10_D_BM_V
    // ---- PCH: Ibex Peak (board_pchlan) ----
    m(0x10EA, Pch, Copper, "82577LM", "Intel(R) 82577LM Gigabit Network Connection"), // PCH_M_HV_LM
    m(0x10EB, Pch, Copper, "82577LC", "Intel(R) 82577LC Gigabit Network Connection"), // PCH_M_HV_LC
    m(0x10EF, Pch, Copper, "82578DM", "Intel(R) 82578DM Gigabit Network Connection"), // PCH_D_HV_DM
    m(0x10F0, Pch, Copper, "82578DC", "Intel(R) 82578DC Gigabit Network Connection"), // PCH_D_HV_DC
    // ---- PCH2: Cougar/Panther Point (board_pch2lan) ----
    m(0x1502, Pch2, Copper, "82579LM", "Intel(R) 82579LM Gigabit Network Connection"), // PCH2_LV_LM
    m(0x1503, Pch2, Copper, "82579V", "Intel(R) 82579V Gigabit Network Connection"),   // PCH2_LV_V
    // ---- LPT: Lynx/Wildcat Point (board_pch_lpt) ----
    m(0x153A, Lpt, Copper, "I217-LM", "Intel(R) Ethernet Connection I217-LM"),     // PCH_LPT_I217_LM
    m(0x153B, Lpt, Copper, "I217-V", "Intel(R) Ethernet Connection I217-V"),       // PCH_LPT_I217_V
    m(0x155A, Lpt, Copper, "I218-LM", "Intel(R) Ethernet Connection I218-LM"),     // PCH_LPTLP_I218_LM
    m(0x1559, Lpt, Copper, "I218-V", "Intel(R) Ethernet Connection I218-V"),       // PCH_LPTLP_I218_V
    m(0x15A0, Lpt, Copper, "I218-LM (2)", "Intel(R) Ethernet Connection (2) I218-LM"), // PCH_I218_LM2
    m(0x15A1, Lpt, Copper, "I218-V (2)", "Intel(R) Ethernet Connection (2) I218-V"),   // PCH_I218_V2
    m(0x15A2, Lpt, Copper, "I218-LM (3)", "Intel(R) Ethernet Connection (3) I218-LM"), // PCH_I218_LM3
    m(0x15A3, Lpt, Copper, "I218-V (3)", "Intel(R) Ethernet Connection (3) I218-V"),   // PCH_I218_V3
    // ---- SPT: Sunrise Point, Lewisburg (board_pch_spt) ----
    m(0x156F, Spt, Copper, "I219-LM", "Intel(R) Ethernet Connection I219-LM"),         // PCH_SPT_I219_LM
    m(0x1570, Spt, Copper, "I219-V", "Intel(R) Ethernet Connection I219-V"),           // PCH_SPT_I219_V
    m(0x15B7, Spt, Copper, "I219-LM (2)", "Intel(R) Ethernet Connection (2) I219-LM"), // PCH_SPT_I219_LM2
    m(0x15B8, Spt, Copper, "I219-V (2)", "Intel(R) Ethernet Connection (2) I219-V"),   // PCH_SPT_I219_V2
    m(0x15B9, Spt, Copper, "I219-LM (3)", "Intel(R) Ethernet Connection (3) I219-LM"), // PCH_LBG_I219_LM3
    m(0x15D7, Spt, Copper, "I219-LM (4)", "Intel(R) Ethernet Connection (4) I219-LM"), // PCH_SPT_I219_LM4
    m(0x15D8, Spt, Copper, "I219-V (4)", "Intel(R) Ethernet Connection (4) I219-V"),   // PCH_SPT_I219_V4
    m(0x15E3, Spt, Copper, "I219-LM (5)", "Intel(R) Ethernet Connection (5) I219-LM"), // PCH_SPT_I219_LM5
    m(0x15D6, Spt, Copper, "I219-V (5)", "Intel(R) Ethernet Connection (5) I219-V"),   // PCH_SPT_I219_V5
    // ---- CNP: Cannon/Ice/Comet Point (board_pch_cnp) ----
    m(0x15BD, Cnp, Copper, "I219-LM (6)", "Intel(R) Ethernet Connection (6) I219-LM"),   // PCH_CNP_I219_LM6
    m(0x15BE, Cnp, Copper, "I219-V (6)", "Intel(R) Ethernet Connection (6) I219-V"),     // PCH_CNP_I219_V6
    m(0x15BB, Cnp, Copper, "I219-LM (7)", "Intel(R) Ethernet Connection (7) I219-LM"),   // PCH_CNP_I219_LM7
    m(0x15BC, Cnp, Copper, "I219-V (7)", "Intel(R) Ethernet Connection (7) I219-V"),     // PCH_CNP_I219_V7
    m(0x15DF, Cnp, Copper, "I219-LM (8)", "Intel(R) Ethernet Connection (8) I219-LM"),   // PCH_ICP_I219_LM8
    m(0x15E0, Cnp, Copper, "I219-V (8)", "Intel(R) Ethernet Connection (8) I219-V"),     // PCH_ICP_I219_V8
    m(0x15E1, Cnp, Copper, "I219-LM (9)", "Intel(R) Ethernet Connection (9) I219-LM"),   // PCH_ICP_I219_LM9
    m(0x15E2, Cnp, Copper, "I219-V (9)", "Intel(R) Ethernet Connection (9) I219-V"),     // PCH_ICP_I219_V9
    m(0x0D4E, Cnp, Copper, "I219-LM (10)", "Intel(R) Ethernet Connection (10) I219-LM"), // PCH_CMP_I219_LM10
    m(0x0D4F, Cnp, Copper, "I219-V (10)", "Intel(R) Ethernet Connection (10) I219-V"),   // PCH_CMP_I219_V10
    m(0x0D4C, Cnp, Copper, "I219-LM (11)", "Intel(R) Ethernet Connection (11) I219-LM"), // PCH_CMP_I219_LM11
    m(0x0D4D, Cnp, Copper, "I219-V (11)", "Intel(R) Ethernet Connection (11) I219-V"),   // PCH_CMP_I219_V11
    m(0x0D53, Cnp, Copper, "I219-LM (12)", "Intel(R) Ethernet Connection (12) I219-LM"), // PCH_CMP_I219_LM12
    m(0x0D55, Cnp, Copper, "I219-V (12)", "Intel(R) Ethernet Connection (12) I219-V"),   // PCH_CMP_I219_V12
    // ---- TGP: Tiger Point (board_pch_tgp) ----
    m(0x15FB, Tgp, Copper, "I219-LM (13)", "Intel(R) Ethernet Connection (13) I219-LM"), // PCH_TGP_I219_LM13
    m(0x15FC, Tgp, Copper, "I219-V (13)", "Intel(R) Ethernet Connection (13) I219-V"),   // PCH_TGP_I219_V13
    m(0x15F9, Tgp, Copper, "I219-LM (14)", "Intel(R) Ethernet Connection (14) I219-LM"), // PCH_TGP_I219_LM14
    m(0x15FA, Tgp, Copper, "I219-V (14)", "Intel(R) Ethernet Connection (14) I219-V"),   // PCH_TGP_I219_V14
    m(0x15F4, Tgp, Copper, "I219-LM (15)", "Intel(R) Ethernet Connection (15) I219-LM"), // PCH_TGP_I219_LM15
    m(0x15F5, Tgp, Copper, "I219-V (15)", "Intel(R) Ethernet Connection (15) I219-V"),   // PCH_TGP_I219_V15
    // ---- ADP: Alder/Raptor Point (board_pch_adp) ----
    m(0x1A1E, Adp, Copper, "I219-LM (16)", "Intel(R) Ethernet Connection (16) I219-LM"), // PCH_ADP_I219_LM16
    m(0x1A1F, Adp, Copper, "I219-V (16)", "Intel(R) Ethernet Connection (16) I219-V"),   // PCH_ADP_I219_V16
    m(0x1A1C, Adp, Copper, "I219-LM (17)", "Intel(R) Ethernet Connection (17) I219-LM"), // PCH_ADP_I219_LM17
    m(0x1A1D, Adp, Copper, "I219-V (17)", "Intel(R) Ethernet Connection (17) I219-V"),   // PCH_ADP_I219_V17
    m(0x550C, Adp, Copper, "I219-LM (19)", "Intel(R) Ethernet Connection (19) I219-LM"), // PCH_ADP_I219_LM19
    m(0x550D, Adp, Copper, "I219-V (19)", "Intel(R) Ethernet Connection (19) I219-V"),   // PCH_ADP_I219_V19
    m(0x0DC7, Adp, Copper, "I219-LM (22)", "Intel(R) Ethernet Connection (22) I219-LM"), // PCH_RPL_I219_LM22
    m(0x0DC8, Adp, Copper, "I219-V (22)", "Intel(R) Ethernet Connection (22) I219-V"),   // PCH_RPL_I219_V22
    m(0x0DC5, Adp, Copper, "I219-LM (23)", "Intel(R) Ethernet Connection (23) I219-LM"), // PCH_RPL_I219_LM23
    m(0x0DC6, Adp, Copper, "I219-V (23)", "Intel(R) Ethernet Connection (23) I219-V"),   // PCH_RPL_I219_V23
    // ---- MTP: Meteor Point, Arrow Lake (board_pch_mtp) ----
    m(0x550A, Mtp, Copper, "I219-LM (18)", "Intel(R) Ethernet Connection (18) I219-LM"), // PCH_MTP_I219_LM18
    m(0x550B, Mtp, Copper, "I219-V (18)", "Intel(R) Ethernet Connection (18) I219-V"),   // PCH_MTP_I219_V18
    m(0x57A0, Mtp, Copper, "I219-LM (24)", "Intel(R) Ethernet Connection (24) I219-LM"), // PCH_ARL_I219_LM24
    m(0x57A1, Mtp, Copper, "I219-V (24)", "Intel(R) Ethernet Connection (24) I219-V"),   // PCH_ARL_I219_V24
    // ---- LNP: Lunar Point ----
    m(0x550E, Lnp, Copper, "I219-LM (20)", "Intel(R) Ethernet Connection (20) I219-LM"), // PCH_LNP_I219_LM20
    m(0x550F, Lnp, Copper, "I219-V (20)", "Intel(R) Ethernet Connection (20) I219-V"),   // PCH_LNP_I219_V20
    m(0x5510, Lnp, Copper, "I219-LM (21)", "Intel(R) Ethernet Connection (21) I219-LM"), // PCH_LNP_I219_LM21
    m(0x5511, Lnp, Copper, "I219-V (21)", "Intel(R) Ethernet Connection (21) I219-V"),   // PCH_LNP_I219_V21
    // ---- PTP: Panther Lake, Nova Lake ----
    m(0x57B3, Ptp, Copper, "I219-LM (25)", "Intel(R) Ethernet Connection (25) I219-LM"), // PCH_PTP_I219_LM25
    m(0x57B4, Ptp, Copper, "I219-V (25)", "Intel(R) Ethernet Connection (25) I219-V"),   // PCH_PTP_I219_V25
    m(0x57B5, Ptp, Copper, "I219-LM (26)", "Intel(R) Ethernet Connection (26) I219-LM"), // PCH_PTP_I219_LM26
    m(0x57B6, Ptp, Copper, "I219-V (26)", "Intel(R) Ethernet Connection (26) I219-V"),   // PCH_PTP_I219_V26
    m(0x57B7, Ptp, Copper, "I219-LM (27)", "Intel(R) Ethernet Connection (27) I219-LM"), // PCH_PTP_I219_LM27
    m(0x57B8, Ptp, Copper, "I219-V (27)", "Intel(R) Ethernet Connection (27) I219-V"),   // PCH_PTP_I219_V27
    m(0x57B9, Ptp, Copper, "I219-LM (29)", "Intel(R) Ethernet Connection (29) I219-LM"), // PCH_NVL_I219_LM29
    m(0x57BA, Ptp, Copper, "I219-V (29)", "Intel(R) Ethernet Connection (29) I219-V"),   // PCH_NVL_I219_V29
    // ---- igb: 82575 ----
    m(0x10A7, M82575, Copper, "82575EB", "Intel(R) 82575EB Gigabit Network Connection"),         // 82575EB_COPPER
    m(0x10A9, M82575, Serdes, "82575EB", "Intel(R) 82575EB Gigabit Backplane Connection"),       // 82575EB_FIBER_SERDES
    m(0x10D6, M82575, Copper, "82575GB", "Intel(R) Gigabit VT Quad Port Server Adapter"),        // 82575GB_QUAD_COPPER
    // ---- 82576 ----
    m(0x10C9, M82576, Copper, "82576", "Intel(R) 82576 Gigabit Dual Port Network Connection"),   // 82576 (QEMU `-device igb`)
    m(0x10E6, M82576, Fiber, "82576", "Intel(R) Gigabit ET Dual Port Server Adapter (fibre)"),   // 82576_FIBER
    m(0x10E7, M82576, Serdes, "82576", "Intel(R) 82576 Gigabit Dual Port Server Connection"),    // 82576_SERDES
    m(0x10E8, M82576, Copper, "82576", "Intel(R) Gigabit ET Quad Port Server Adapter"),          // 82576_QUAD_COPPER
    m(0x1526, M82576, Copper, "82576", "Intel(R) Gigabit ET2 Quad Port Server Adapter"),         // 82576_QUAD_COPPER_ET2
    m(0x150A, M82576, Copper, "82576NS", "Intel(R) 82576NS Gigabit Ethernet Controller"),        // 82576_NS
    m(0x1518, M82576, Serdes, "82576NS", "Intel(R) 82576NS SerDes Gigabit Ethernet Controller"), // 82576_NS_SERDES
    m(0x150D, M82576, Serdes, "82576", "Intel(R) Gigabit EF Quad Port Server Adapter"),          // 82576_SERDES_QUAD
    // ---- 82580 and DH89xxCC ----
    m(0x150E, M82580, Copper, "82580", "Intel(R) 82580 Gigabit Network Connection"),             // 82580_COPPER
    m(0x150F, M82580, Fiber, "82580", "Intel(R) 82580 Gigabit Fiber Network Connection"),        // 82580_FIBER
    m(0x1510, M82580, Serdes, "82580", "Intel(R) 82580 Gigabit Backplane Connection"),           // 82580_SERDES
    m(0x1511, M82580, Sgmii, "82580", "Intel(R) 82580 Gigabit SFP Connection"),                  // 82580_SGMII
    m(0x1516, M82580, Copper, "82580", "Intel(R) 82580 Gigabit Network Connection"),             // 82580_COPPER_DUAL
    m(0x1527, M82580, Fiber, "82580", "Intel(R) Ethernet Server Adapter I340-F4"),               // 82580_QUAD_FIBER
    m(0x0438, M82580, Sgmii, "DH89xxCC", "Intel(R) DH89xxCC SGMII Network Connection"),          // DH89XXCC_SGMII
    m(0x043A, M82580, Serdes, "DH89xxCC", "Intel(R) DH89xxCC SerDes Network Connection"),        // DH89XXCC_SERDES
    m(0x043C, M82580, Backplane, "DH89xxCC", "Intel(R) DH89xxCC Backplane Network Connection"),  // DH89XXCC_BACKPLANE
    m(0x0440, M82580, Sgmii, "DH89xxCC", "Intel(R) DH89xxCC 1G SFP Network Connection"),         // DH89XXCC_SFP
    // ---- I350 ----
    m(0x1521, I350, Copper, "I350", "Intel(R) I350 Gigabit Network Connection"),             // I350_COPPER
    m(0x1522, I350, Fiber, "I350", "Intel(R) I350 Gigabit Fiber Network Connection"),        // I350_FIBER
    m(0x1523, I350, Serdes, "I350", "Intel(R) I350 Gigabit Backplane Connection"),           // I350_SERDES
    m(0x1524, I350, Sgmii, "I350", "Intel(R) I350 Gigabit Connection"),                      // I350_SGMII
    // ---- I354 (Atom C2000) ----
    m(0x1F40, I354, Backplane, "I354", "Intel(R) Ethernet Connection I354 1.0 GbE Backplane"), // I354_BACKPLANE_1GBPS
    m(0x1F41, I354, Sgmii, "I354", "Intel(R) Ethernet Connection I354"),                       // I354_SGMII
    m(0x1F45, I354, Backplane, "I354", "Intel(R) Ethernet Connection I354 2.5 GbE Backplane"), // I354_BACKPLANE_2_5GBPS
    // ---- I210 / I211 ----
    m(0x1533, I210, Copper, "I210", "Intel(R) I210 Gigabit Network Connection"),            // I210_COPPER
    m(0x1536, I210, Fiber, "I210", "Intel(R) I210 Gigabit Fiber Network Connection"),       // I210_FIBER
    m(0x1537, I210, Serdes, "I210", "Intel(R) I210 Gigabit Backplane Connection"),          // I210_SERDES
    m(0x1538, I210, Sgmii, "I210", "Intel(R) I210 Gigabit Network Connection"),             // I210_SGMII
    m(0x157B, I210, Copper, "I210", "Intel(R) I210 Gigabit Network Connection"),            // I210_COPPER_FLASHLESS
    m(0x157C, I210, Serdes, "I210", "Intel(R) I210 Gigabit Backplane Connection"),          // I210_SERDES_FLASHLESS
    m(0x1539, I211, Copper, "I211", "Intel(R) I211 Gigabit Network Connection"),            // I211_COPPER
];

/// The model of an Intel PCI ID of either table, driven or not.
#[must_use]
pub fn lookup(vendor: u16, device: u16) -> Option<&'static Model> {
    if vendor != VENDOR_INTEL {
        return None;
    }
    MODELS.iter().find(|model| model.device == device)
}

/// Does the kernel run this card (device list, probe).
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    lookup(vendor, device).is_some_and(Model::driven)
}

/// Driver name for a card the kernel runs: `e1000e` or `igb`.
#[must_use]
pub fn driver_for(vendor: u16, device: u16) -> Option<&'static str> {
    lookup(vendor, device).filter(|model| model.driven()).map(|model| model.driver().name())
}

/// I217-LM/V and the second I218: Linux leaves ULP alone on these
/// (`e1000_disable_ulp_lpt_lp` returns early for them).
#[must_use]
pub const fn ulp_capable(model: &Model) -> bool {
    model.mac.at_least(Mac::Lpt) && !matches!(model.device, 0x153A | 0x153B | 0x15A0 | 0x15A1)
}

/// The first I218s on Lynx Point LP and Wildcat Point need the K1 work-around
/// of `e1000_k1_workaround_lpt_lp` at gigabit.
#[must_use]
pub const fn i218_k1_hang(model: &Model) -> bool {
    matches!(model.device, 0x155A | 0x1559 | 0x15A2 | 0x15A3)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn ids_are_unique() {
        let mut seen = BTreeSet::new();
        for model in MODELS {
            assert!(seen.insert(model.device), "{:#06x} twice", model.device);
        }
        assert!(MODELS.len() > 140, "{}", MODELS.len());
    }

    #[test]
    fn qemu_cards_and_the_common_ones() {
        // QEMU `-device e1000e` and `-device igb`.
        let e = lookup(0x8086, 0x10D3).unwrap();
        assert_eq!((e.mac, e.driver(), e.driven()), (Mac::M82574, Driver::E1000e, true));
        let i = lookup(0x8086, 0x10C9).unwrap();
        assert_eq!((i.mac, i.driver(), i.driven()), (Mac::M82576, Driver::Igb, true));
        assert_eq!(driver_for(0x8086, 0x10D3), Some("e1000e"));
        assert_eq!(driver_for(0x8086, 0x10C9), Some("igb"));
        // The usual desktop boards: I219-V (7) on Coffee Lake, I211 and I210.
        assert_eq!(lookup(0x8086, 0x15BC).unwrap().mac, Mac::Cnp);
        assert_eq!(lookup(0x8086, 0x15BC).unwrap().product, "Intel(R) Ethernet Connection (7) I219-V");
        assert_eq!(driver_for(0x8086, 0x1539), Some("igb"));
        assert_eq!(driver_for(0x8086, 0x1533), Some("igb"));
        assert_eq!(lookup(0x8086, 0x1502).unwrap().chip, "82579LM");
        // Not ours: the 8254x of `net::e1000`, and other vendors.
        assert!(lookup(0x8086, 0x100E).is_none());
        assert!(lookup(0x10EC, 0x10D3).is_none());
    }

    #[test]
    fn what_is_driven() {
        // Fibre/SerDes/SGMII/backplane are named, not driven.
        for id in [0x105F, 0x1060, 0x10A9, 0x1511, 0x1522, 0x1536, 0x157C, 0x043C] {
            let model = lookup(0x8086, id).unwrap();
            assert!(!model.driven(), "{id:#06x}");
            assert!(!supports(0x8086, id));
            assert_eq!(driver_for(0x8086, id), None);
        }
        // ICH8, 80003ES2LAN, I354: known, not driven.
        for id in [0x104A, 0x1501, 0x1096, 0x1F41] {
            assert!(!lookup(0x8086, id).unwrap().driven(), "{id:#06x}");
        }
        // Every I219 and every copper igb is.
        for model in MODELS {
            if model.chip.starts_with("I219") || model.chip.starts_with("I217") || model.chip.starts_with("I218") {
                assert!(model.driven() && model.mac.pch(), "{:#06x}", model.device);
            }
            if model.mac.driver() == Driver::Igb && model.media == Media::Copper {
                assert!(model.driven(), "{:#06x}", model.device);
            }
        }
    }

    #[test]
    fn generations_compare_within_a_driver() {
        assert!(Mac::Cnp.at_least(Mac::Spt));
        assert!(Mac::Spt.at_least(Mac::Spt));
        assert!(!Mac::Lpt.at_least(Mac::Spt));
        assert!(Mac::Pch2.pch() && !Mac::Ich10.pch() && Mac::Ich10.ich());
        assert!(!Mac::M82574.ich());
        // Across drivers nothing is "later".
        assert!(!Mac::I211.at_least(Mac::Ich8));
        assert!(!Mac::Ptp.at_least(Mac::M82575));
        assert!(!Mac::I211.ich() && !Mac::I211.pch());
        assert!(Mac::I210.at_least(Mac::M82580));
    }

    #[test]
    fn ulp_and_k1_lists() {
        let id = |d| lookup(0x8086, d).unwrap();
        assert!(!ulp_capable(id(0x153A)) && !ulp_capable(id(0x15A1)));
        assert!(ulp_capable(id(0x155A)) && ulp_capable(id(0x15BC)) && ulp_capable(id(0x550A)));
        assert!(!ulp_capable(id(0x1502)) && !ulp_capable(id(0x10D3)));
        assert!(i218_k1_hang(id(0x1559)) && !i218_k1_hang(id(0x15BC)));
    }
}
