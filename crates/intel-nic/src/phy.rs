//! The PHY: `MDIC` words, the page layout of the chipset PHYs (82577 "HV"
//! and its successors 82579, I217, I218, I219) and the register values the
//! driver writes — ULP exit, K1 off, the I219 link-time fix-ups.
//!
//! Sources: Linux `e1000e/phy.c` (`e1000e_read_phy_reg_mdic`,
//! `__e1000_read_phy_reg_hv`, `e1000_set_page_igp`), `ich8lan.c`
//! (`e1000_disable_ulp_lpt_lp`, `e1000_configure_k1_ich8lan`,
//! `e1000_check_for_copper_link_ich8lan`), `ich8lan.h` for the numbers.

// MDIC
pub const MDIC_DATA_MASK: u32 = 0xFFFF;
pub const MDIC_REG_SHIFT: u32 = 16;
pub const MDIC_PHY_SHIFT: u32 = 21;
pub const MDIC_OP_WRITE: u32 = 1 << 26;
pub const MDIC_OP_READ: u32 = 2 << 26;
pub const MDIC_READY: u32 = 1 << 28;
pub const MDIC_ERROR: u32 = 1 << 30;

/// Standard MII registers (IEEE 802.3 clause 22).
pub const MII_BMCR: u8 = 0;
pub const MII_BMSR: u8 = 1;
pub const MII_PHYSID1: u8 = 2;
pub const MII_PHYSID2: u8 = 3;
pub const MII_ADVERTISE: u8 = 4;
pub const MII_CTRL1000: u8 = 9;
pub const BMCR_ANRESTART: u16 = 1 << 9;
pub const BMCR_PDOWN: u16 = 1 << 11;
pub const BMCR_ANENABLE: u16 = 1 << 12;
pub const BMCR_RESET: u16 = 1 << 15;
pub const BMSR_LSTATUS: u16 = 1 << 2;
pub const BMSR_ANEGCOMPLETE: u16 = 1 << 5;
/// 10/100 half and full, and the selector (802.3).
pub const ADVERTISE_ALL_10_100: u16 = 0x01E1;
/// Symmetric and asymmetric pause.
pub const ADVERTISE_PAUSE: u16 = 0x0C00;
pub const ADVERTISE_1000FULL: u16 = 1 << 9;

/// The word that starts a read of `reg` on the PHY at `addr`.
#[must_use]
pub const fn mdic_read(addr: u8, reg: u8) -> u32 {
    ((reg as u32 & 0x1F) << MDIC_REG_SHIFT) | ((addr as u32 & 0x1F) << MDIC_PHY_SHIFT) | MDIC_OP_READ
}

/// The word that starts a write of `data` to `reg` on the PHY at `addr`.
#[must_use]
pub const fn mdic_write(addr: u8, reg: u8, data: u16) -> u32 {
    data as u32 | ((reg as u32 & 0x1F) << MDIC_REG_SHIFT) | ((addr as u32 & 0x1F) << MDIC_PHY_SHIFT) | MDIC_OP_WRITE
}

/// What `MDIC` says after a transaction for `reg` was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mdic {
    Busy,
    Done(u16),
    /// The PHY did not answer (no PHY at that address, or the interconnect is
    /// in SMBus mode).
    Error,
    /// Ready, but for another register: Linux treats it as a failure too.
    WrongRegister,
}

#[must_use]
pub const fn mdic_result(word: u32, reg: u8) -> Mdic {
    if word & MDIC_READY == 0 {
        Mdic::Busy
    } else if word & MDIC_ERROR != 0 {
        Mdic::Error
    } else if (word >> MDIC_REG_SHIFT) & 0x1F != reg as u32 & 0x1F {
        Mdic::WrongRegister
    } else {
        Mdic::Done((word & MDIC_DATA_MASK) as u16)
    }
}

/// A PHY register of the chipset PHYs as Linux writes it: page and number
/// (`PHY_REG(page, reg)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhyReg {
    pub page: u16,
    pub reg: u8,
}

#[must_use]
pub const fn phy_reg(page: u16, reg: u8) -> PhyReg {
    PhyReg { page, reg }
}

/// "Host-visible" pages of the 82577 layout start here; below it (except
/// page 0) are the debug registers we never touch.
pub const HV_INTC_FC_PAGE_START: u16 = 768;
/// Page select register (`IGP01E1000_PHY_PAGE_SELECT`), written on address 1.
pub const PAGE_SELECT: u8 = 0x1F;
pub const PAGE_SHIFT: u32 = 5;
/// Registers 0–15 are not paged.
pub const MAX_MULTI_PAGE_REG: u8 = 0xF;

/// SMBus control: forced SMBus mode of the interconnect.
pub const CV_SMB_CTRL: PhyReg = phy_reg(769, 23);
pub const CV_SMB_CTRL_FORCE_SMBUS: u16 = 0x0001;
/// Power management control: K1 (the interconnect's idle state).
pub const HV_PM_CTRL: PhyReg = phy_reg(770, 17);
pub const HV_PM_CTRL_K1_ENABLE: u16 = 0x4000;
/// I218+ ultra low power configuration.
pub const I218_ULP_CONFIG1: PhyReg = phy_reg(779, 16);
pub const ULP_CONFIG1_START: u16 = 0x0001;
pub const ULP_CONFIG1_IND: u16 = 0x0004;
pub const ULP_CONFIG1_STICKY_ULP: u16 = 0x0010;
pub const ULP_CONFIG1_INBAND_EXIT: u16 = 0x0020;
pub const ULP_CONFIG1_WOL_HOST: u16 = 0x0040;
pub const ULP_CONFIG1_RESET_TO_SMBUS: u16 = 0x0100;
pub const ULP_CONFIG1_EN_ULP_LANPHYPC: u16 = 0x0400;
pub const ULP_CONFIG1_DIS_CLR_STICKY_ON_PERST: u16 = 0x0800;
pub const ULP_CONFIG1_DISABLE_SMB_PERST: u16 = 0x1000;
/// Everything `e1000_disable_ulp_lpt_lp` clears in `I218_ULP_CONFIG1`.
pub const ULP_CONFIG1_CLEAR: u16 = ULP_CONFIG1_IND
    | ULP_CONFIG1_STICKY_ULP
    | ULP_CONFIG1_RESET_TO_SMBUS
    | ULP_CONFIG1_WOL_HOST
    | ULP_CONFIG1_INBAND_EXIT
    | ULP_CONFIG1_EN_ULP_LANPHYPC
    | ULP_CONFIG1_DIS_CLR_STICKY_ON_PERST
    | ULP_CONFIG1_DISABLE_SMB_PERST;
/// I219 (SPT+): the receive pointer gap of the PHY's MAC interface.
pub const I219_PTR_GAP: PhyReg = phy_reg(776, 20);

/// OEM bits: low power link up and gigabit disable as the PHY applies them.
pub const HV_OEM_BITS: PhyReg = phy_reg(768, 25);
pub const HV_OEM_BITS_LPLU: u16 = 0x0004;
pub const HV_OEM_BITS_GBE_DIS: u16 = 0x0040;
pub const HV_OEM_BITS_RESTART_AN: u16 = 0x0400;
/// SMBus address of the PHY (for the ME and Sx).
pub const HV_SMB_ADDR: PhyReg = phy_reg(768, 26);
pub const HV_SMB_ADDR_MASK: u16 = 0x007F;
pub const HV_SMB_ADDR_PEC_EN: u16 = 0x0200;
pub const HV_SMB_ADDR_VALID: u16 = 0x0080;
pub const HV_SMB_ADDR_FREQ_MASK: u16 = 0x1100;
pub const HV_SMB_ADDR_FREQ_LOW_SHIFT: u32 = 8;
pub const HV_SMB_ADDR_FREQ_HIGH_SHIFT: u32 = 12;
pub const HV_LED_CONFIG: PhyReg = phy_reg(768, 30);
/// Port general configuration; bit 4 — wake-up is handled by the PHY for
/// the host ("host wakeup"), left set by an OS that went to Sx with WoL.
pub const BM_PORT_GEN_CFG: PhyReg = phy_reg(769, 17);
pub const BM_WUC_HOST_WU_BIT: u16 = 1 << 4;
/// Kumeran clock request in K1 at gigabit (LPT+).
pub const HV_PM_CTRL_K1_CLK_REQ: u16 = 0x0200;
/// I217+: PLL clock gate timer.
pub const I217_PLL_CLOCK_GATE: PhyReg = phy_reg(772, 28);
pub const I217_PLL_CLOCK_GATE_MASK: u16 = 0x07FF;
/// EMI (extended management interface) address/data pair on page 0.
pub const EMI_ADDR: PhyReg = phy_reg(0, 16);
pub const EMI_DATA: PhyReg = phy_reg(0, 17);
/// EMI register: receive configuration of I217+.
pub const I217_RX_CONFIG: u16 = 0xB20C;
pub const I82579_RX_CONFIG: u16 = 0x3412;

/// `e1000_oem_bits_config_ich8lan(hw, true)`: the OEM bits for D0 from the
/// MAC's `PHY_CTRL`, with auto-negotiation restarted when the PHY may be
/// reset. Returns the new register value.
#[must_use]
pub const fn oem_bits_d0(oem: u16, phy_ctrl: u32, restart: bool) -> u16 {
    let mut v = oem & !(HV_OEM_BITS_GBE_DIS | HV_OEM_BITS_LPLU);
    if phy_ctrl & regs::PHY_CTRL_GBE_DISABLE != 0 {
        v |= HV_OEM_BITS_GBE_DIS;
    }
    if phy_ctrl & regs::PHY_CTRL_D0A_LPLU != 0 {
        v |= HV_OEM_BITS_LPLU;
    }
    if restart {
        v |= HV_OEM_BITS_RESTART_AN;
    }
    v
}

/// `e1000_write_smbus_addr` for the I217-type PHYs (I217, I218, I219).
#[must_use]
pub const fn smbus_addr(current: u16, strap: u32) -> u16 {
    let freq = (strap & regs::STRAP_SMT_FREQ_MASK) >> regs::STRAP_SMT_FREQ_SHIFT;
    let addr = ((strap & regs::STRAP_SMBUS_ADDRESS_MASK) >> regs::STRAP_SMBUS_ADDRESS_SHIFT) as u16;
    let mut v = (current & !HV_SMB_ADDR_MASK) | addr | HV_SMB_ADDR_PEC_EN | HV_SMB_ADDR_VALID;
    if freq != 0 {
        let f = (freq - 1) as u16;
        v &= !HV_SMB_ADDR_FREQ_MASK;
        v |= (f & 1) << HV_SMB_ADDR_FREQ_LOW_SHIFT;
        v |= (f & 2) << (HV_SMB_ADDR_FREQ_HIGH_SHIFT - 1);
    }
    v
}

/// `I217_PLL_CLOCK_GATE` at link up (LPT+): `0x3E8` at 10/100, `0xFA` at gigabit.
#[must_use]
pub const fn pll_clock_gate(current: u16, mbps: u32) -> u16 {
    (current & !I217_PLL_CLOCK_GATE_MASK) | if mbps == 1000 { 0xFA } else { 0x3E8 }
}

/// The `I217_RX_CONFIG` EMI value at link up: 0 at 10 half, else 1.
#[must_use]
pub const fn rx_config_emi(mbps: u32, full_duplex: bool) -> u16 {
    if mbps == 10 && !full_duplex { 0 } else { 1 }
}

/// How a chipset PHY register is reached over MDIC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HvAccess {
    /// Write this to [`PAGE_SELECT`] on address 1 first.
    pub page_select: Option<u16>,
    /// PHY address of the access itself.
    pub addr: u8,
    pub reg: u8,
}

/// `__e1000_read_phy_reg_hv`: pages from 768 live on PHY address 1, page 0
/// on address 2; page 768 is written as 0; paged registers (above 15) need
/// the page selected (`page << 5`). `None` — the debug pages 1–767 and the
/// wake-up page 800, which have their own protocols.
#[must_use]
pub const fn hv_access(r: PhyReg) -> Option<HvAccess> {
    if (r.page > 0 && r.page < HV_INTC_FC_PAGE_START) || r.page == 800 {
        return None;
    }
    let addr = if r.page >= HV_INTC_FC_PAGE_START { 1 } else { 2 };
    let page = if r.page == HV_INTC_FC_PAGE_START { 0 } else { r.page };
    let page_select = if r.reg > MAX_MULTI_PAGE_REG { Some(page << PAGE_SHIFT) } else { None };
    Some(HvAccess { page_select, addr, reg: r.reg & 0x1F })
}

/// One step of a PHY or MAC sequence the kernel runs as given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// Read-modify-write of a chipset PHY register.
    Phy { reg: PhyReg, clear: u16, set: u16 },
    /// Read-modify-write of a MAC register.
    Mac { reg: usize, clear: u32, set: u32 },
    /// Read-modify-write of a Kumeran register.
    Kmrn { offset: u8, clear: u16, set: u16 },
    DelayUs(u32),
}

use crate::regs;

/// ULP exit without the ME (`e1000_disable_ulp_lpt_lp` with no valid
/// firmware), after the LANPHYPC toggle and with the PHY reachable: SMBus
/// mode off in the PHY and the MAC, K1 back on as the hardware expects after
/// ULP (the driver turns it off again later, see [`k1_off`]), the ULP
/// configuration cleared and committed, SMBus release on PERST# allowed.
pub const ULP_EXIT: &[Op] = &[
    Op::Phy { reg: CV_SMB_CTRL, clear: CV_SMB_CTRL_FORCE_SMBUS, set: 0 },
    Op::Mac { reg: regs::CTRL_EXT, clear: regs::CTRL_EXT_FORCE_SMBUS, set: 0 },
    Op::Phy { reg: HV_PM_CTRL, clear: 0, set: HV_PM_CTRL_K1_ENABLE },
    Op::Phy { reg: I218_ULP_CONFIG1, clear: ULP_CONFIG1_CLEAR, set: 0 },
    Op::Phy { reg: I218_ULP_CONFIG1, clear: 0, set: ULP_CONFIG1_START },
    Op::Mac { reg: regs::FEXTNVM7, clear: regs::FEXTNVM7_DISABLE_SMB_PERST, set: 0 },
];

/// Unforce SMBus in the PHY and the MAC (`e1000_phy_is_accessible_pchlan`,
/// LPT+ without ME, once the PHY answered).
pub const UNFORCE_SMBUS: &[Op] = &[
    Op::Phy { reg: CV_SMB_CTRL, clear: CV_SMB_CTRL_FORCE_SMBUS, set: 0 },
    Op::Mac { reg: regs::CTRL_EXT, clear: regs::CTRL_EXT_FORCE_SMBUS, set: 0 },
];

/// K1 off on the chipset parts.
///
/// K1 is the low-power idle state of the MAC–PHY interconnect. Linux turns
/// it off at gigabit on the 82577/82579 (`e1000_k1_gig_workaround_hv`,
/// `e1000_k1_workaround_lv`) and around link changes on the first I218s;
/// boards keep showing receive stalls and "Hardware Unit Hang" with it on
/// I219. Off costs a little power at idle and nothing else, so the driver
/// keeps it off for good: the Kumeran `K1_CONFIG` bit (then the speed
/// bypass toggle of `e1000_configure_k1_ich8lan`, done by the kernel), the
/// PHY's `HV_PM_CTRL`, and on SPT+ the `FEXTNVM6` K1-off request.
#[must_use]
pub fn k1_off(mac: crate::ids::Mac) -> &'static [Op] {
    use crate::ids::Mac;
    const K1_OFF: &[Op] = &[
        Op::Kmrn { offset: regs::KMRN_K1_CONFIG, clear: regs::KMRN_K1_ENABLE, set: 0 },
        Op::DelayUs(40),
        Op::Phy { reg: HV_PM_CTRL, clear: HV_PM_CTRL_K1_ENABLE, set: 0 },
    ];
    const K1_OFF_SPT: &[Op] = &[
        Op::Kmrn { offset: regs::KMRN_K1_CONFIG, clear: regs::KMRN_K1_ENABLE, set: 0 },
        Op::DelayUs(40),
        Op::Phy { reg: HV_PM_CTRL, clear: HV_PM_CTRL_K1_ENABLE, set: 0 },
        Op::Mac { reg: regs::FEXTNVM6, clear: regs::FEXTNVM6_K1_OFF_ENABLE, set: 0 },
    ];
    if mac.at_least(Mac::Spt) {
        K1_OFF_SPT
    } else if mac.pch() {
        K1_OFF
    } else {
        &[]
    }
}

/// The I219 pointer gap fix-up at link up (`e1000_check_for_copper_link_ich8lan`,
/// SPT+): at gigabit the gap must be at least `0x18`; at 10/100 the register
/// takes `0xC023`. `None` — leave it.
#[must_use]
pub const fn i219_ptr_gap(mbps: u32, current: u16) -> Option<u16> {
    if mbps == 1000 {
        let gap = (current & (0x3FF << 2)) >> 2;
        if gap < 0x18 { Some((current & !(0x3FF << 2)) | (0x18 << 2)) } else { None }
    } else {
        Some(0xC023)
    }
}

/// What the PHY's own registers say should change so that the link comes up
/// on its own: powered up, auto-negotiation on, every speed advertised.
/// Returns new `(BMCR, ADVERTISE, CTRL1000)` values for the registers that
/// must be written (`None` — leave as is) and whether negotiation must be
/// restarted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhyFix {
    pub bmcr: Option<u16>,
    pub advertise: Option<u16>,
    pub ctrl1000: Option<u16>,
}

impl PhyFix {
    #[must_use]
    pub const fn needed(&self) -> bool {
        self.bmcr.is_some() || self.advertise.is_some() || self.ctrl1000.is_some()
    }
}

/// `gigabit` — the PHY is a 1000BASE-T one (`BMSR` bit 8 "extended status").
/// Pause bits are left as the firmware set them: forcing them would restart
/// negotiation (a two-second link drop) on boards where nothing is wrong.
#[must_use]
pub const fn phy_fix(bmcr: u16, advertise: u16, ctrl1000: u16, gigabit: bool) -> PhyFix {
    let want_adv = advertise | ADVERTISE_ALL_10_100;
    let advertise = if want_adv != advertise { Some(want_adv) } else { None };
    let ctrl1000 = if gigabit && ctrl1000 & ADVERTISE_1000FULL == 0 { Some(ctrl1000 | ADVERTISE_1000FULL) } else { None };
    let off = bmcr & BMCR_PDOWN != 0 || bmcr & BMCR_ANENABLE == 0;
    let bmcr = if off || advertise.is_some() || ctrl1000.is_some() {
        Some((bmcr & !(BMCR_PDOWN | BMCR_RESET)) | BMCR_ANENABLE | BMCR_ANRESTART)
    } else {
        None
    };
    PhyFix { bmcr, advertise, ctrl1000 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::Mac;

    #[test]
    fn mdic_words() {
        // Read PHY ID 1 of the 82574's PHY (address 1).
        assert_eq!(mdic_read(1, MII_PHYSID1), 0x0822_0000);
        // Write BMCR = 0x1340 at address 2.
        assert_eq!(mdic_write(2, MII_BMCR, 0x1340), 0x0440_1340);
        assert_eq!(mdic_result(0x0822_0141, 2), Mdic::Busy);
        assert_eq!(mdic_result(0x1822_0141, 2), Mdic::Done(0x0141));
        assert_eq!(mdic_result(0x5822_FFFF, 2), Mdic::Error);
        assert_eq!(mdic_result(0x1823_0141, 2), Mdic::WrongRegister);
    }

    #[test]
    fn hv_pages() {
        // Page 0 registers 0-15: address 2, no page select.
        assert_eq!(hv_access(phy_reg(0, 1)), Some(HvAccess { page_select: None, addr: 2, reg: 1 }));
        // Page 0 register 22: page 0 selected first.
        assert_eq!(hv_access(phy_reg(0, 22)), Some(HvAccess { page_select: Some(0), addr: 2, reg: 22 }));
        // Page 769 register 23 (CV_SMB_CTRL): address 1, page 769 << 5.
        assert_eq!(hv_access(CV_SMB_CTRL), Some(HvAccess { page_select: Some(769 << 5), addr: 1, reg: 23 }));
        assert_eq!(hv_access(I218_ULP_CONFIG1).unwrap().page_select, Some(0x6160));
        assert_eq!(hv_access(HV_PM_CTRL).unwrap().page_select, Some(0x6040));
        // Page 768 is written as page 0 on address 1.
        assert_eq!(hv_access(phy_reg(768, 25)), Some(HvAccess { page_select: Some(0), addr: 1, reg: 25 }));
        // Debug and wake-up pages are refused.
        assert_eq!(hv_access(phy_reg(1, 16)), None);
        assert_eq!(hv_access(phy_reg(800, 1)), None);
    }

    #[test]
    fn ulp_exit_clears_what_linux_clears() {
        assert_eq!(ULP_CONFIG1_CLEAR, 0x1D74);
        // The START bit is set only after the clear is written.
        let clear_at = ULP_EXIT.iter().position(|op| matches!(op, Op::Phy { reg, clear, .. } if *reg == I218_ULP_CONFIG1 && *clear != 0));
        let start_at = ULP_EXIT.iter().position(|op| matches!(op, Op::Phy { set: ULP_CONFIG1_START, .. }));
        assert!(clear_at.unwrap() < start_at.unwrap());
        // SMBus is unforced in the PHY before the MAC.
        assert!(matches!(ULP_EXIT[0], Op::Phy { reg: CV_SMB_CTRL, .. }));
        assert!(matches!(ULP_EXIT[1], Op::Mac { reg: regs::CTRL_EXT, clear: regs::CTRL_EXT_FORCE_SMBUS, .. }));
    }

    #[test]
    fn k1_by_generation() {
        assert!(k1_off(Mac::M82574).is_empty());
        assert!(k1_off(Mac::Ich10).is_empty());
        assert_eq!(k1_off(Mac::Pch2).len(), 3);
        assert_eq!(k1_off(Mac::Lpt).len(), 3);
        let spt = k1_off(Mac::Cnp);
        assert!(spt.contains(&Op::Mac { reg: regs::FEXTNVM6, clear: regs::FEXTNVM6_K1_OFF_ENABLE, set: 0 }));
        assert!(spt.contains(&Op::Kmrn { offset: 7, clear: 2, set: 0 }));
        assert!(k1_off(Mac::I211).is_empty());
    }

    #[test]
    fn oem_bits_and_smbus() {
        // Windows left LPLU and gigabit-disable (its Sx values) in the PHY;
        // D0 wants neither.
        assert_eq!(oem_bits_d0(0x0044, 0, true), HV_OEM_BITS_RESTART_AN);
        assert_eq!(oem_bits_d0(0, regs::PHY_CTRL_GBE_DISABLE | regs::PHY_CTRL_D0A_LPLU, false), 0x0044);
        // Sx-only bits in PHY_CTRL do not reach the D0 value.
        assert_eq!(oem_bits_d0(0, regs::PHY_CTRL_NOND0A_GBE_DISABLE | regs::PHY_CTRL_NOND0A_LPLU, false), 0);
        // SMBus address 0x64 from the straps (bits 23:17), frequency 0: kept.
        let strap = 0x64 << 17;
        assert_eq!(smbus_addr(0x1100, strap), 0x1100 | 0x64 | 0x0280);
        // Frequency 3 -> 2: high bit at 12.
        assert_eq!(smbus_addr(0, strap | (3 << 12)), 0x64 | 0x0280 | 0x1000);
        assert_eq!(pll_clock_gate(0xF800, 1000), 0xF8FA);
        assert_eq!(pll_clock_gate(0xFFFF, 100), 0xFBE8);
        assert_eq!(rx_config_emi(10, false), 0);
        assert_eq!(rx_config_emi(1000, true), 1);
        assert_eq!(hv_access(BM_PORT_GEN_CFG), Some(HvAccess { page_select: Some(769 << 5), addr: 1, reg: 17 }));
        assert_eq!(hv_access(EMI_ADDR), Some(HvAccess { page_select: Some(0), addr: 2, reg: 16 }));
    }

    #[test]
    fn pointer_gap() {
        // Gap 0x0B at gigabit -> raised to 0x18, other bits kept.
        let current = 0x8003 | (0x0B << 2);
        assert_eq!(i219_ptr_gap(1000, current), Some(0x8003 | (0x18 << 2)));
        assert_eq!(i219_ptr_gap(1000, 0x8003 | (0x20 << 2)), None);
        assert_eq!(i219_ptr_gap(100, 0x1234), Some(0xC023));
        assert_eq!(i219_ptr_gap(10, 0), Some(0xC023));
    }

    #[test]
    fn phy_fix_touches_only_what_is_wrong() {
        // QEMU 82574 after reset: AN on, everything advertised.
        let ok = phy_fix(0x1140, 0x0DE1, 0x0200, true);
        assert!(!ok.needed(), "{ok:?}");
        // Windows left the PHY powered down.
        let down = phy_fix(0x1940, 0x0DE1, 0x0200, true);
        assert_eq!(down.bmcr, Some(0x1340));
        assert_eq!((down.advertise, down.ctrl1000), (None, None));
        // Forced 100 full, no AN: AN on and restarted.
        let forced = phy_fix(0x2100, 0x0DE1, 0x0200, true);
        assert_eq!(forced.bmcr, Some(0x3300));
        // Gigabit not advertised: advertise and restart.
        let no_gig = phy_fix(0x1140, 0x0DE1, 0x0000, true);
        assert_eq!(no_gig.ctrl1000, Some(0x0200));
        assert_eq!(no_gig.bmcr, Some(0x1340));
        // A 10/100 PHY (ICH IFE) has no 1000BASE-T register to fix; pause
        // bits are not forced.
        assert!(!phy_fix(0x1100, 0x05E1, 0, false).needed());
        assert_eq!(phy_fix(0x1100, 0x0041, 0, false), PhyFix { bmcr: Some(0x1300), advertise: Some(0x01E1), ctrl1000: None });
    }
}
