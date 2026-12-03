//! alx — Qualcomm Atheros AR8161/AR8162/AR8171/AR8172 and the Killer
//! E2200/E2400/E2500 (an AR8171 with Killer IDs): register map, PCI
//! revisions, descriptors and their ring model, MDIO words, PHY values,
//! MAC-control and queue words, the factory address layout.
//!
//! Numbers are those of Linux `drivers/net/ethernet/atheros/alx/` (`reg.h`,
//! `hw.h`, `hw.c`, `main.c`), re-typed; the Linux name of every constant is
//! its name here without the `ALX_` prefix. Where Linux has an accidental
//! value (pause advertisement, see [`advertisement`]) the deviation is named.
//!
//! # The rings
//!
//! Like `atl1c`, receive is **two** rings of the same length: `RFD` (free
//! buffers, 8 bytes — only the address) and `RRD` (results, 16 bytes) that
//! name the RFD slot they used (`RRD_SI`) and how many (`RRD_NOR`, always 1
//! with 2 KiB buffers). The driver gives buffers to the card by moving the
//! 16-bit producer index `RFD_PIDX`; the card owns `[its consumer, PIDX)`.
//! Transmit descriptors have no done bit: the card's 16-bit consumer index
//! `TPD_PRI0_CIDX` says what is sent.

use crate::ids::Chip;

// ---------------------------------------------------------------------------
// PCI revision (`pdev->revision`)
// ---------------------------------------------------------------------------

/// `ALX_PCI_REVID_SHIFT`: the chip revision is the PCI revision >> 3.
pub const PCI_REVID_SHIFT: u8 = 3;
pub const REV_A0: u8 = 0;
pub const REV_A1: u8 = 1;
pub const REV_B0: u8 = 2;
pub const REV_C0: u8 = 3;

/// Chip revision from the PCI revision byte (`alx_hw_revision`).
#[must_use]
pub const fn revision(pci_revision: u8) -> u8 {
    pci_revision >> PCI_REVID_SHIFT
}

/// The low bit of the PCI revision: the card has the "CR" part (`alx_hw_with_cr`).
#[must_use]
pub const fn with_cr(pci_revision: u8) -> bool {
    pci_revision & 1 != 0
}

/// `alx_is_rev_a`.
#[must_use]
pub const fn is_rev_a(rev: u8) -> bool {
    rev == REV_A0 || rev == REV_A1
}

/// `alx_identify_hw`: revisions after C0 are unknown to the driver.
#[must_use]
pub const fn known_revision(rev: u8) -> bool {
    rev <= REV_C0
}

/// DMA read channels (`max_dma_chnl`): 4 from B0, 2 before.
#[must_use]
pub const fn dma_channels(rev: u8) -> u32 {
    if rev >= REV_B0 { 4 } else { 2 }
}

/// Revision name for the log.
#[must_use]
pub const fn revision_name(rev: u8) -> &'static str {
    match rev {
        REV_A0 => "A0",
        REV_A1 => "A1",
        REV_B0 => "B0",
        REV_C0 => "C0",
        _ => "unknown",
    }
}

/// `hw->lnk_patch`: one early AR8161 board (subsystem 1969:0091, PCI
/// revision 0) needs the PHY "link patch" (half amplitude, green and half
/// bias off; noise thresholds on link).
#[must_use]
pub const fn link_patch(device: u16, subsystem_vendor: u16, subsystem_device: u16, pci_revision: u8) -> bool {
    device == 0x1091 && subsystem_vendor == crate::ids::VENDOR_ATHEROS && subsystem_device == 0x0091 && pci_revision == 0
}

/// `ALX_DEV_QUIRK_MSI_INTX_DISABLE_BUG`: on these the INTx-disable bit of the
/// PCI command register also stops MSI, so it must stay clear (everything
/// but AR8171/AR8172).
#[must_use]
pub const fn msi_intx_disable_bug(chip: Chip) -> bool {
    matches!(chip, Chip::Ar8161 | Chip::Ar8162 | Chip::E2200 | Chip::E2400 | Chip::E2500)
}

// ---------------------------------------------------------------------------
// Register map (`reg.h`)
// ---------------------------------------------------------------------------

pub const DEV_CTRL_MAXRRS_MIN: u32 = 2;
pub const MSIX_MASK: usize = 0x0090;

pub const UE_SVRT: usize = 0x010C;
pub const UE_SVRT_FCPROTERR: u32 = 1 << 13;
pub const UE_SVRT_DLPROTERR: u32 = 1 << 4;

/// EEPROM/flash load control.
pub const EFLD: usize = 0x0204;
pub const EFLD_F_EXIST: u32 = 1 << 10;
pub const EFLD_E_EXIST: u32 = 1 << 9;
pub const EFLD_STAT: u32 = 1 << 5;
pub const EFLD_START: u32 = 1 << 0;

/// eFuse (OTP) self-load control.
pub const SLD: usize = 0x0218;
pub const SLD_STAT: u32 = 1 << 12;
pub const SLD_START: u32 = 1 << 11;
/// Polls of 1 ms (`ALX_SLD_MAX_TO`).
pub const SLD_MAX_TO: u32 = 100;

pub const PDLL_TRNS1: usize = 0x1104;
pub const PDLL_TRNS1_D3PLLOFF_EN: u32 = 1 << 11;

pub const PMCTRL: usize = 0x12F8;
pub const PMCTRL_HOTRST_WTEN: u32 = 1 << 31;
pub const PMCTRL_ASPM_FCEN: u32 = 1 << 30;
pub const PMCTRL_SADLY_EN: u32 = 1 << 29;
pub const PMCTRL_LCKDET_TIMER_MASK: u32 = 0xF;
pub const PMCTRL_LCKDET_TIMER_SHIFT: u32 = 24;
pub const PMCTRL_LCKDET_TIMER_DEF: u32 = 0xC;
pub const PMCTRL_L1REQ_TO_MASK: u32 = 0xF;
pub const PMCTRL_L1REQ_TO_SHIFT: u32 = 20;
pub const PMCTRL_L1REG_TO_DEF: u32 = 0xF;
pub const PMCTRL_TXL1_AFTER_L0S: u32 = 1 << 19;
pub const PMCTRL_L1_TIMER_MASK: u32 = 0x7;
pub const PMCTRL_L1_TIMER_SHIFT: u32 = 16;
pub const PMCTRL_L1_TIMER_16US: u32 = 4;
pub const PMCTRL_RCVR_WT_1US: u32 = 1 << 15;
pub const PMCTRL_L1_CLKSW_EN: u32 = 1 << 13;
pub const PMCTRL_L0S_EN: u32 = 1 << 12;
pub const PMCTRL_RXL1_AFTER_L0S: u32 = 1 << 11;
pub const PMCTRL_L1_BUFSRX_EN: u32 = 1 << 7;
pub const PMCTRL_L1_SRDSRX_PWD: u32 = 1 << 6;
pub const PMCTRL_L1_SRDSPLL_EN: u32 = 1 << 5;
pub const PMCTRL_L1_SRDS_EN: u32 = 1 << 4;
pub const PMCTRL_L1_EN: u32 = 1 << 3;

pub const MASTER: usize = 0x1400;
pub const MASTER_PCLKSEL_SRDS: u32 = 1 << 12;
pub const MASTER_IRQMOD2_EN: u32 = 1 << 11;
pub const MASTER_IRQMOD1_EN: u32 = 1 << 10;
pub const MASTER_SYSALVTIMER_EN: u32 = 1 << 7;
pub const MASTER_OOB_DIS: u32 = 1 << 6;
pub const MASTER_WAKEN_25M: u32 = 1 << 5;
pub const MASTER_DMA_MAC_RST: u32 = 1 << 0;
/// Polls of 10 µs (`ALX_DMA_MAC_RST_TO`).
pub const DMA_MAC_RST_TO: u32 = 50;

pub const IRQ_MODU_TIMER: usize = 0x1408;
pub const IRQ_MODU_TIMER1_SHIFT: u32 = 0;

pub const PHY_CTRL: usize = 0x140C;
pub const PHY_CTRL_100AB_EN: u32 = 1 << 17;
pub const PHY_CTRL_POWER_DOWN: u32 = 1 << 14;
pub const PHY_CTRL_PLL_ON: u32 = 1 << 13;
pub const PHY_CTRL_RST_ANALOG: u32 = 1 << 12;
pub const PHY_CTRL_HIB_PULSE: u32 = 1 << 11;
pub const PHY_CTRL_HIB_EN: u32 = 1 << 10;
pub const PHY_CTRL_IDDQ: u32 = 1 << 7;
pub const PHY_CTRL_GATE_25M: u32 = 1 << 5;
pub const PHY_CTRL_LED_MODE: u32 = 1 << 2;
pub const PHY_CTRL_DSPRST_OUT: u32 = 1 << 0;
/// Polls of 10 µs after the DSP reset (`ALX_PHY_CTRL_DSPRST_TO`): 800 µs.
pub const PHY_CTRL_DSPRST_TO: u32 = 80;
pub const PHY_CTRL_CLS: u32 = PHY_CTRL_LED_MODE | PHY_CTRL_100AB_EN | PHY_CTRL_PLL_ON;

pub const MAC_STS: usize = 0x1410;
pub const MAC_STS_IDLE: u32 = 0xF;

pub const MDIO: usize = 0x1414;
pub const MDIO_MODE_EXT: u32 = 1 << 30;
pub const MDIO_BUSY: u32 = 1 << 27;
pub const MDIO_CLK_SEL_SHIFT: u32 = 24;
pub const MDIO_CLK_SEL_25MD4: u32 = 0;
pub const MDIO_CLK_SEL_25MD128: u32 = 7;
pub const MDIO_START: u32 = 1 << 23;
pub const MDIO_SPRES_PRMBL: u32 = 1 << 22;
pub const MDIO_OP_READ: u32 = 1 << 21;
pub const MDIO_REG_MASK: u32 = 0x1F;
pub const MDIO_REG_SHIFT: u32 = 16;
pub const MDIO_DATA_MASK: u32 = 0xFFFF;
/// Polls of 10 µs (`ALX_MDIO_MAX_AC_TO`).
pub const MDIO_MAX_AC_TO: u32 = 120;
pub const MDIO_EXTN: usize = 0x1448;
pub const MDIO_EXTN_DEVAD_MASK: u32 = 0x1F;
pub const MDIO_EXTN_DEVAD_SHIFT: u32 = 16;

pub const SERDES: usize = 0x1424;
pub const SERDES_PHYCLK_SLWDWN: u32 = 1 << 18;
pub const SERDES_MACCLK_SLWDWN: u32 = 1 << 17;

pub const LPI_CTRL: usize = 0x1440;
pub const LPI_CTRL_EN: u32 = 1 << 0;

pub const IDLE_DECISN_TIMER: usize = 0x1474;
pub const IDLE_DECISN_TIMER_DEF: u32 = 0x400;

pub const MAC_CTRL: usize = 0x1480;
pub const MAC_CTRL_FAST_PAUSE: u32 = 1 << 31;
pub const MAC_CTRL_WOLSPED_SWEN: u32 = 1 << 30;
pub const MAC_CTRL_MHASH_ALG_HI5B: u32 = 1 << 29;
pub const MAC_CTRL_BRD_EN: u32 = 1 << 26;
pub const MAC_CTRL_MULTIALL_EN: u32 = 1 << 25;
pub const MAC_CTRL_SPEED_MASK: u32 = 0x3;
pub const MAC_CTRL_SPEED_SHIFT: u32 = 20;
pub const MAC_CTRL_SPEED_10_100: u32 = 1;
pub const MAC_CTRL_SPEED_1000: u32 = 2;
pub const MAC_CTRL_PROMISC_EN: u32 = 1 << 15;
pub const MAC_CTRL_VLANSTRIP: u32 = 1 << 14;
pub const MAC_CTRL_PRMBLEN_SHIFT: u32 = 10;
pub const MAC_CTRL_PCRCE: u32 = 1 << 7;
pub const MAC_CTRL_CRCE: u32 = 1 << 6;
pub const MAC_CTRL_FULLD: u32 = 1 << 5;
pub const MAC_CTRL_RXFC_EN: u32 = 1 << 3;
pub const MAC_CTRL_TXFC_EN: u32 = 1 << 2;
pub const MAC_CTRL_RX_EN: u32 = 1 << 1;
pub const MAC_CTRL_TX_EN: u32 = 1 << 0;

/// Station address: `STAD0` = bytes 2..5 big-endian, `STAD1` = bytes 0..1.
pub const STAD0: usize = 0x1488;
pub const STAD1: usize = 0x148C;
pub const HASH_TBL0: usize = 0x1490;
pub const HASH_TBL1: usize = 0x1494;
pub const MTU: usize = 0x149C;
pub const MTU_JUMBO_TH: u32 = 1514;
pub const MTU_STD_ALGN: u32 = 1536;

pub const SRAM5: usize = 0x1524;
pub const SRAM_RXF_LEN_MASK: u32 = 0xFFF;
pub const SRAM_RXF_LEN_8K: u32 = 8 * 1024;
pub const SRAM9: usize = 0x1534;
pub const SRAM_LOAD_PTR: u32 = 1 << 0;

pub const RX_BASE_ADDR_HI: usize = 0x1540;
pub const TX_BASE_ADDR_HI: usize = 0x1544;
pub const RFD_ADDR_LO: usize = 0x1550;
pub const RFD_RING_SZ: usize = 0x1560;
pub const RFD_BUF_SZ: usize = 0x1564;
pub const RRD_ADDR_LO: usize = 0x1568;
pub const RRD_RING_SZ: usize = 0x1578;
pub const TPD_PRI0_ADDR_LO: usize = 0x1580;
pub const TPD_RING_SZ: usize = 0x1584;
/// 16-bit producer index of transmit queue 0.
pub const TPD_PRI0_PIDX: usize = 0x15F2;
/// 16-bit consumer index of transmit queue 0.
pub const TPD_PRI0_CIDX: usize = 0x15F6;

pub const TXQ0: usize = 0x1590;
pub const TXQ0_TXF_BURST_PREF_SHIFT: u32 = 16;
pub const TXQ_TXF_BURST_PREF_DEF: u32 = 0x200;
pub const TXQ0_LSO_8023_EN: u32 = 1 << 7;
pub const TXQ0_MODE_ENHANCE: u32 = 1 << 6;
pub const TXQ0_EN: u32 = 1 << 5;
pub const TXQ0_SUPT_IPOPT: u32 = 1 << 4;
pub const TXQ0_TPD_BURSTPREF_SHIFT: u32 = 0;
pub const TXQ_TPD_BURSTPREF_DEF: u32 = 5;
pub const TXQ1: usize = 0x1594;
pub const TXQ1_ERRLGPKT_DROP_EN: u32 = 1 << 11;
pub const TXQ1_JUMBO_TSO_TH: u32 = 7 * 1024;

pub const RXQ0: usize = 0x15A0;
pub const RXQ0_EN: u32 = 1 << 31;
pub const RXQ0_RSS_HASH_EN: u32 = 1 << 29;
pub const RXQ0_RSS_MODE_SHIFT: u32 = 26;
pub const RXQ0_RSS_MODE_DIS: u32 = 0;
pub const RXQ0_NUM_RFD_PREF_SHIFT: u32 = 20;
pub const RXQ0_NUM_RFD_PREF_DEF: u32 = 8;
pub const RXQ0_IDT_TBL_SIZE_SHIFT: u32 = 8;
pub const RXQ0_IDT_TBL_SIZE_DEF: u32 = 0x100;
pub const RXQ0_IPV6_PARSE_EN: u32 = 1 << 7;
pub const RXQ0_RSS_HSTYP_ALL: u32 = (1 << 5) | (1 << 4) | (1 << 3) | (1 << 2);
pub const RXQ0_ASPM_THRESH_MASK: u32 = 0x3;
pub const RXQ0_ASPM_THRESH_SHIFT: u32 = 0;
pub const RXQ0_ASPM_THRESH_100M: u32 = 3;
pub const RXQ2: usize = 0x15A8;
pub const RXQ2_RXF_XOFF_THRESH_SHIFT: u32 = 16;
pub const RXQ2_RXF_XON_THRESH_SHIFT: u32 = 0;
/// Receive FIFO kept free for a pause round trip (`ALX_RXQ2_RXF_FLOW_CTRL_RSVD`).
pub const RXQ2_RXF_FLOW_CTRL_RSVD: u32 = 3212;

pub const DMA: usize = 0x15C0;
pub const DMA_RCHNL_SEL_SHIFT: u32 = 26;
pub const DMA_WDLY_CNT_SHIFT: u32 = 16;
pub const DMA_WDLY_CNT_DEF: u32 = 4;
pub const DMA_RDLY_CNT_SHIFT: u32 = 11;
pub const DMA_RDLY_CNT_DEF: u32 = 15;
pub const DMA_RREQ_PRI_DATA: u32 = 1 << 10;
pub const DMA_RREQ_BLEN_MASK: u32 = 0x7;
pub const DMA_RREQ_BLEN_SHIFT: u32 = 4;
pub const DMA_RORDER_MODE_SHIFT: u32 = 0;
pub const DMA_RORDER_MODE_OUT: u32 = 4;

pub const WOL0: usize = 0x14A0;
/// 16-bit producer index of the free-buffer ring.
pub const RFD_PIDX: usize = 0x15E0;
pub const RFD_CIDX: usize = 0x15F8;

pub const ISR: usize = 0x1600;
pub const IMR: usize = 0x1604;
pub const INT_RETRIG: usize = 0x1608;
pub const INT_RETRIG_TO: u32 = 20000;
pub const SMB_TIMER: usize = 0x15C4;
pub const TINT_TPD_THRSHLD: usize = 0x15C8;
pub const TINT_TIMER: usize = 0x15CC;
pub const CLK_GATE: usize = 0x1814;
/// RXMAC, TXMAC, RXQ, TXQ, DMAR, DMAW.
pub const CLK_GATE_ALL: u32 = 0x3F;

/// Driver scratch register: what the driver configured the PHY to (survives
/// a warm reboot, read back by `alx_phy_configured`).
pub const DRV: usize = 0x1804;
pub const DRV_PHY_AUTO: u32 = 1 << 28;
pub const DRV_PHY_1000: u32 = 1 << 27;
pub const DRV_PHY_100: u32 = 1 << 26;
pub const DRV_PHY_10: u32 = 1 << 25;
pub const DRV_PHY_DUPLEX: u32 = 1 << 24;
pub const DRV_PHY_MASK: u32 = 0xFF;
pub const DRV_PHY_SHIFT: u32 = 21;
pub const DRV_PHY_UNKNOWN: u32 = 0;
/// Written to the PHY debug address register as a "configured" marker.
pub const PHY_INITED: u16 = 0x003F;

pub const MSI_MAP_TBL1: usize = 0x15D0;
pub const MSI_ID_MAP: usize = 0x15D4;
pub const MSI_MAP_TBL2: usize = 0x15D8;
pub const MSI_RETRANS_TIMER: usize = 0x1920;
pub const MSI_MASK_SEL_LINE: u32 = 1 << 16;
pub const WRR: usize = 0x1938;
pub const WRR_PRI_SHIFT: u32 = 29;
pub const WRR_PRI_RESTRICT_NONE: u32 = 3;
pub const HQTPD: usize = 0x193C;
pub const HQTPD_BURST_EN: u32 = 1 << 31;

pub const MISC: usize = 0x19C0;
pub const MISC_PSW_OCP_MASK: u32 = 0x7;
pub const MISC_PSW_OCP_SHIFT: u32 = 21;
pub const MISC_PSW_OCP_DEF: u32 = 0x7;
pub const MISC_ISO_EN: u32 = 1 << 12;
pub const MISC_INTNLOSC_OPEN: u32 = 1 << 3;
pub const MSIC2: usize = 0x19C8;
pub const MSIC2_CALB_START: u32 = 1 << 0;
pub const MISC3: usize = 0x19CC;
pub const MISC3_25M_BY_SW: u32 = 1 << 1;
pub const MISC3_25M_NOTO_INTNL: u32 = 1 << 0;

/// The MSI-X table lives in BAR0 here.
pub const MSIX_ENTRY_BASE: usize = 0x2000;

/// The register window the driver uses (all of the above, MSI-X table apart).
pub const WINDOW: usize = 0x2000;

// Interrupt status/mask bits (`ALX_ISR_*`).
pub const ISR_DIS: u32 = 1 << 31;
pub const ISR_PCIE_LNKDOWN: u32 = 1 << 26;
pub const ISR_RX_Q0: u32 = 1 << 16;
pub const ISR_TX_Q0: u32 = 1 << 15;
pub const ISR_PHY: u32 = 1 << 12;
pub const ISR_DMAW: u32 = 1 << 10;
pub const ISR_DMAR: u32 = 1 << 9;
pub const ISR_TXF_UR: u32 = 1 << 8;
pub const ISR_RFD_UR: u32 = 1 << 4;
pub const ISR_RXF_OV: u32 = 1 << 3;
pub const ISR_MANU: u32 = 1 << 2;
pub const ISR_TIMER: u32 = 1 << 1;
pub const ISR_SMB: u32 = 1 << 0;
/// `ALX_ISR_MISC`.
pub const ISR_MISC: u32 = ISR_PCIE_LNKDOWN | ISR_DMAW | ISR_DMAR | ISR_SMB | ISR_MANU | ISR_TIMER;
/// `ALX_ISR_FATAL`: the card needs a reset.
pub const ISR_FATAL: u32 = ISR_PCIE_LNKDOWN | ISR_DMAW | ISR_DMAR;
/// `ALX_ISR_ALERT`: overflow / underrun.
pub const ISR_ALERT: u32 = ISR_RXF_OV | ISR_TXF_UR | ISR_RFD_UR;

/// The interrupt mask of one queue pair with MSI/INTx (`alx_init_sw` +
/// `alx_alloc_napis` + `alx_check_link`): misc, queue 0 both ways, PHY.
pub const INT_MASK: u32 = ISR_MISC | ISR_TX_Q0 | ISR_RX_Q0 | ISR_PHY;

/// `ALX_MSI_MAP_TBL1/2` with one vector for everything (MSI, or MSI-X
/// vector 0): all queues to vector 0 — both tables zero.
pub const MSI_MAP_ONE_VECTOR: (u32, u32) = (0, 0);

// ---------------------------------------------------------------------------
// MDIO and PHY (`hw.c`)
// ---------------------------------------------------------------------------

pub const MII_BMCR: u16 = 0x00;
pub const MII_BMSR: u16 = 0x01;
pub const MII_PHYSID1: u16 = 0x02;
pub const MII_PHYSID2: u16 = 0x03;
pub const MII_ADVERTISE: u16 = 0x04;
pub const MII_CTRL1000: u16 = 0x09;
pub const MII_GIGA_PSSR: u16 = 0x11;
pub const MII_IER: u16 = 0x12;
pub const MII_ISR: u16 = 0x13;
pub const MII_DBG_ADDR: u16 = 0x1D;
pub const MII_DBG_DATA: u16 = 0x1E;

pub const BMCR_RESET: u16 = 0x8000;
pub const BMCR_ANENABLE: u16 = 0x1000;
pub const BMCR_ANRESTART: u16 = 0x0200;
pub const BMSR_LSTATUS: u16 = 0x0004;
pub const ADVERTISE_CSMA: u16 = 0x0001;
pub const ADVERTISE_10HALF: u16 = 0x0020;
pub const ADVERTISE_10FULL: u16 = 0x0040;
pub const ADVERTISE_100HALF: u16 = 0x0080;
pub const ADVERTISE_100FULL: u16 = 0x0100;
pub const ADVERTISE_PAUSE_CAP: u16 = 0x0400;
pub const ADVERTISE_1000FULL: u16 = 0x0200;

pub const GIGA_PSSR_SPD_DPLX_RESOLVED: u16 = 0x0800;
pub const GIGA_PSSR_DPLX: u16 = 0x2000;
pub const GIGA_PSSR_SPEED: u16 = 0xC000;
pub const GIGA_PSSR_10MBS: u16 = 0x0000;
pub const GIGA_PSSR_100MBS: u16 = 0x4000;
pub const GIGA_PSSR_1000MBS: u16 = 0x8000;
pub const IER_LINK_UP: u16 = 0x0400;
pub const IER_LINK_DOWN: u16 = 0x0800;

// PHY debug registers (through `MII_DBG_ADDR`/`MII_DBG_DATA`).
pub const MIIDBG_ANACTRL: u16 = 0x00;
pub const ANACTRL_DEF: u16 = 0x02EF;
pub const MIIDBG_SYSMODCTRL: u16 = 0x04;
pub const SYSMODCTRL_IECHOADJ_DEF: u16 = 0xBB8B;
pub const MIIDBG_SRDSYSMOD: u16 = 0x05;
pub const SRDSYSMOD_DEF: u16 = 0x2C46;
pub const MIIDBG_TST10BTCFG: u16 = 0x12;
pub const TST10BTCFG_DEF: u16 = 0x4C04;
pub const MIIDBG_AZ_ANADECT: u16 = 0x15;
pub const AZ_ANADECT_DEF: u16 = 0x3220;
pub const AZ_ANADECT_LONG: u16 = 0x3210;
pub const MIIDBG_MSE16DB: u16 = 0x18;
pub const MSE16DB_UP: u16 = 0x05EA;
pub const MSE16DB_DOWN: u16 = 0x02EA;
pub const MIIDBG_MSE20DB: u16 = 0x1C;
pub const MSE20DB_TH_MASK: u16 = 0x7F;
pub const MSE20DB_TH_SHIFT: u16 = 2;
pub const MSE20DB_TH_DEF: u16 = 0x2E;
pub const MSE20DB_TH_HI: u16 = 0x54;
pub const MIIDBG_AGC: u16 = 0x23;
pub const AGC_2_VGA_MASK: u16 = 0x3F;
pub const AGC_2_VGA_SHIFT: u16 = 8;
pub const AGC_LONG1G_LIMT: u16 = 40;
pub const AGC_LONG100M_LIMT: u16 = 44;
pub const MIIDBG_LEGCYPS: u16 = 0x29;
pub const LEGCYPS_DEF: u16 = 0x129D;
pub const MIIDBG_TST100BTCFG: u16 = 0x36;
pub const TST100BTCFG_DEF: u16 = 0xE12C;
pub const MIIDBG_GREENCFG2: u16 = 0x3D;
pub const GREENCFG2_BP_GREEN: u16 = 0x8000;
pub const GREENCFG2_GATE_DFSE_EN: u16 = 0x0080;

// PHY extended (clause-45-like) registers: device 3 (PCS), 7 (AN).
pub const MIIEXT_PCS: u8 = 3;
pub const MIIEXT_CLDCTRL3: u16 = 0x8003;
pub const CLDCTRL3_BP_CABLE1TH_DET_GT: u16 = 0x8000;
pub const MIIEXT_CLDCTRL5: u16 = 0x8005;
pub const CLDCTRL5_BP_VD_HLFBIAS: u16 = 0x4000;
pub const MIIEXT_CLDCTRL6: u16 = 0x8006;
pub const CLDCTRL6_CAB_LEN_MASK: u16 = 0xFF;
pub const CLDCTRL6_CAB_LEN_SHORT1G: u16 = 116;
pub const CLDCTRL6_CAB_LEN_SHORT100M: u16 = 152;
pub const MIIEXT_VDRVBIAS: u16 = 0x8062;
pub const VDRVBIAS_DEF: u16 = 0x3;
pub const MIIEXT_ANEG: u8 = 7;
pub const MIIEXT_LOCAL_EEEADV: u16 = 0x3C;
pub const MIIEXT_AFE: u16 = 0x801A;
pub const AFE_10BT_100M_TH: u16 = 0x0040;
pub const MIIEXT_S3DIG10: u16 = 0x8023;
pub const MIIEXT_S3DIG10_DEF: u16 = 0;
pub const MIIEXT_NLP78: u16 = 0x8027;
pub const MIIEXT_NLP78_120M_DEF: u16 = 0x8A05;

/// MDIO clock: the slow one (25 MHz / 128) while there is no link — the PHY
/// may be hibernating then (`alx_read_phy_core`).
#[must_use]
pub const fn mdio_clock(link_up: bool) -> u32 {
    if link_up { MDIO_CLK_SEL_25MD4 } else { MDIO_CLK_SEL_25MD128 }
}

/// `ALX_MDIO` word of a standard (clause 22) register read.
#[must_use]
pub const fn mdio_read(reg: u16, link_up: bool) -> u32 {
    MDIO_SPRES_PRMBL
        | (mdio_clock(link_up) << MDIO_CLK_SEL_SHIFT)
        | ((reg as u32 & MDIO_REG_MASK) << MDIO_REG_SHIFT)
        | MDIO_START
        | MDIO_OP_READ
}

/// `ALX_MDIO` word of a standard register write.
#[must_use]
pub const fn mdio_write(reg: u16, data: u16, link_up: bool) -> u32 {
    MDIO_SPRES_PRMBL
        | (mdio_clock(link_up) << MDIO_CLK_SEL_SHIFT)
        | ((reg as u32 & MDIO_REG_MASK) << MDIO_REG_SHIFT)
        | data as u32
        | MDIO_START
}

/// `ALX_MDIO_EXTN` word naming an extended register.
#[must_use]
pub const fn mdio_extn(device: u8, reg: u16) -> u32 {
    ((device as u32 & MDIO_EXTN_DEVAD_MASK) << MDIO_EXTN_DEVAD_SHIFT) | reg as u32
}

/// `ALX_MDIO` word of an extended register read (after `mdio_extn`).
#[must_use]
pub const fn mdio_ext_read(link_up: bool) -> u32 {
    MDIO_SPRES_PRMBL | MDIO_START | MDIO_MODE_EXT | MDIO_OP_READ | (mdio_clock(link_up) << MDIO_CLK_SEL_SHIFT)
}

/// `ALX_MDIO` word of an extended register write.
#[must_use]
pub const fn mdio_ext_write(data: u16, link_up: bool) -> u32 {
    MDIO_SPRES_PRMBL | (mdio_clock(link_up) << MDIO_CLK_SEL_SHIFT) | data as u32 | MDIO_START | MDIO_MODE_EXT
}

/// The transaction finished: busy clear.
#[must_use]
pub const fn mdio_done(word: u32) -> bool {
    word & MDIO_BUSY == 0
}

/// The data half of a finished read.
#[must_use]
pub const fn mdio_data(word: u32) -> u16 {
    (word & MDIO_DATA_MASK) as u16
}

/// One PHY write of a sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhyOp {
    /// Debug register := value.
    Dbg(u16, u16),
    /// Debug register: read, clear `clear`, set `set`, write.
    DbgModify { reg: u16, clear: u16, set: u16 },
    /// Extended register (device, reg) := value.
    Ext(u8, u16, u16),
    /// Extended register: read, clear, set, write.
    ExtModify { device: u8, reg: u16, clear: u16, set: u16 },
    /// Standard register := value.
    Mii(u16, u16),
}

/// `alx_reset_phy` after the DSP reset, in Linux order: power saving and
/// hibernation values, EEE advertisement off (the MAC side `LPI_CTRL.EN` is
/// cleared by the driver between the two halves — see [`PHY_INIT_EEE_AT`]),
/// analog values, DFSE gating off, the 120 m (RTL8139C link partner) NLP
/// fix. Then the link patch ([`PHY_LINK_PATCH`]) when needed, and last the
/// PHY interrupt mask [`PHY_IRQ_MASK`].
pub const PHY_INIT: &[PhyOp] = &[
    PhyOp::Dbg(MIIDBG_LEGCYPS, LEGCYPS_DEF),
    PhyOp::Dbg(MIIDBG_SYSMODCTRL, SYSMODCTRL_IECHOADJ_DEF),
    PhyOp::Ext(MIIEXT_PCS, MIIEXT_VDRVBIAS, VDRVBIAS_DEF),
    PhyOp::Ext(MIIEXT_ANEG, MIIEXT_LOCAL_EEEADV, 0),
    PhyOp::Dbg(MIIDBG_TST10BTCFG, TST10BTCFG_DEF),
    PhyOp::Dbg(MIIDBG_SRDSYSMOD, SRDSYSMOD_DEF),
    PhyOp::Dbg(MIIDBG_TST100BTCFG, TST100BTCFG_DEF),
    PhyOp::Dbg(MIIDBG_ANACTRL, ANACTRL_DEF),
    PhyOp::DbgModify { reg: MIIDBG_GREENCFG2, clear: GREENCFG2_GATE_DFSE_EN, set: 0 },
    PhyOp::Ext(MIIEXT_ANEG, MIIEXT_NLP78, MIIEXT_NLP78_120M_DEF),
    PhyOp::Ext(MIIEXT_ANEG, MIIEXT_S3DIG10, MIIEXT_S3DIG10_DEF),
];

/// Index in [`PHY_INIT`] before which the MAC's `LPI_CTRL.EN` is cleared.
pub const PHY_INIT_EEE_AT: usize = 3;

/// `hw->lnk_patch`: half amplitude, green feature and half bias off.
pub const PHY_LINK_PATCH: &[PhyOp] = &[
    PhyOp::ExtModify { device: MIIEXT_PCS, reg: MIIEXT_CLDCTRL3, clear: 0, set: CLDCTRL3_BP_CABLE1TH_DET_GT },
    PhyOp::DbgModify { reg: MIIDBG_GREENCFG2, clear: 0, set: GREENCFG2_BP_GREEN },
    PhyOp::ExtModify { device: MIIEXT_PCS, reg: MIIEXT_CLDCTRL5, clear: 0, set: CLDCTRL5_BP_VD_HLFBIAS },
];

/// The PHY raises its interrupt on link up and link down.
pub const PHY_IRQ_MASK: PhyOp = PhyOp::Mii(MII_IER, IER_LINK_UP | IER_LINK_DOWN);

/// `PHY_CTRL` for the DSP reset (`alx_reset_phy`): the first value is written,
/// 10 µs later the second (out of reset), then 800 µs of waiting. Power-down,
/// IDDQ, 25 MHz gating and the CLS bits off; analog reset and hibernation on
/// (as Linux: the PHY sleeps without a cable — hence the slow MDIO clock).
#[must_use]
pub const fn phy_ctrl_reset(old: u32) -> (u32, u32) {
    let v = (old & !(PHY_CTRL_DSPRST_OUT | PHY_CTRL_IDDQ | PHY_CTRL_GATE_25M | PHY_CTRL_POWER_DOWN | PHY_CTRL_CLS))
        | PHY_CTRL_RST_ANALOG
        | PHY_CTRL_HIB_PULSE
        | PHY_CTRL_HIB_EN;
    (v, v | PHY_CTRL_DSPRST_OUT)
}

/// What the three link-setup writes are (`alx_setup_speed_duplex` with the
/// default `adv_cfg`: autoneg, 10/100 half+full, 1000 full on gigabit
/// cards; flow control RX+TX by negotiation).
///
/// Deviation: Linux ORs the ethtool bit `ADVERTISED_Pause` (bit 13) into the
/// MII advertisement, which there is the remote-fault bit; here symmetric
/// pause is advertised with the MII bit `ADVERTISE_PAUSE_CAP` (bit 10).
#[must_use]
pub const fn advertisement(gigabit: bool) -> (u16, u16, u16) {
    let adv = ADVERTISE_CSMA | ADVERTISE_10HALF | ADVERTISE_10FULL | ADVERTISE_100HALF | ADVERTISE_100FULL | ADVERTISE_PAUSE_CAP;
    let ctrl1000 = if gigabit { ADVERTISE_1000FULL } else { 0 };
    (adv, ctrl1000, BMCR_RESET | BMCR_ANENABLE | BMCR_ANRESTART)
}

/// The `ALX_DRV` PHY bits of the default configuration (`ethadv_to_hw_cfg`,
/// kept bit for bit — including Linux mapping 1000 full to `PHY_100 |
/// DUPLEX` — so a PHY configured by Linux before a warm reboot is
/// recognised and the other way round).
pub const DRV_PHY_DEFAULT: u32 = DRV_PHY_AUTO | DRV_PHY_10 | DRV_PHY_DUPLEX | DRV_PHY_100;

/// `ALX_DRV` with the PHY field replaced by `cfg`.
#[must_use]
pub const fn drv_with_phy(drv: u32, cfg: u32) -> u32 {
    (drv & !(DRV_PHY_MASK << DRV_PHY_SHIFT)) | cfg
}

/// `alx_phy_configured`: the PHY is out of DSP reset, `ALX_DRV` holds our
/// configuration and the debug address register still has the marker.
#[must_use]
pub const fn phy_configured(phy_ctrl: u32, drv: u32, dbg_addr: u16) -> bool {
    if phy_ctrl & PHY_CTRL_DSPRST_OUT == 0 {
        return false;
    }
    let hw = (drv >> DRV_PHY_SHIFT) & DRV_PHY_MASK;
    hw != DRV_PHY_UNKNOWN && dbg_addr == PHY_INITED && hw == (DRV_PHY_DEFAULT >> DRV_PHY_SHIFT) & DRV_PHY_MASK
}

/// Link as the PHY reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub mbps: u32,
    pub full_duplex: bool,
}

/// `alx_read_phy_link`: `bmsr` (read twice, the second value) and the
/// specific status. `Ok(None)` — no link; `Err` — link without a resolved
/// speed (Linux resets the card then).
pub const fn link_from(bmsr: u16, pssr: u16) -> Result<Option<Link>, u16> {
    if bmsr & BMSR_LSTATUS == 0 {
        return Ok(None);
    }
    if pssr & GIGA_PSSR_SPD_DPLX_RESOLVED == 0 {
        return Err(pssr);
    }
    let mbps = match pssr & GIGA_PSSR_SPEED {
        GIGA_PSSR_1000MBS => 1000,
        GIGA_PSSR_100MBS => 100,
        GIGA_PSSR_10MBS => 10,
        _ => return Err(pssr),
    };
    Ok(Some(Link { mbps, full_duplex: pssr & GIGA_PSSR_DPLX != 0 }))
}

/// `alx_post_phy_link` applies to rev A and B0 only.
#[must_use]
pub const fn post_link_needed(rev: u8) -> bool {
    rev == REV_B0 || is_rev_a(rev)
}

/// `alx_post_phy_link`: the cable is long (cable length from `CLDCTRL6`, or,
/// when it reads 0, the AGC gain from debug register 0x23) — then the AZ
/// analog detection goes "long" and the AFE 10BT/100M threshold on.
#[must_use]
pub const fn long_cable(mbps: u32, cldctrl6: u16, agc: u16) -> bool {
    let len = cldctrl6 & CLDCTRL6_CAB_LEN_MASK;
    let vga = (agc >> AGC_2_VGA_SHIFT) & AGC_2_VGA_MASK;
    match mbps {
        1000 => len > CLDCTRL6_CAB_LEN_SHORT1G || (len == 0 && vga > AGC_LONG1G_LIMT),
        100 => len > CLDCTRL6_CAB_LEN_SHORT100M || (len == 0 && vga > AGC_LONG100M_LIMT),
        _ => false,
    }
}

/// `MSE20DB` with its threshold field replaced (link patch on B0).
#[must_use]
pub const fn mse20db_with(old: u16, threshold: u16) -> u16 {
    (old & !(MSE20DB_TH_MASK << MSE20DB_TH_SHIFT)) | ((threshold & MSE20DB_TH_MASK) << MSE20DB_TH_SHIFT)
}

// ---------------------------------------------------------------------------
// PCIe power management, MAC words
// ---------------------------------------------------------------------------

/// `alx_enable_aspm`: the card's own `PMCTRL` (not the PCIe link control):
/// lock-detect and L1 timers, clock switching in L1, SerDes RX power-down,
/// SerDes kept on in L1 for rev A with CR; L0s/L1 as asked.
#[must_use]
pub const fn pmctrl_aspm(old: u32, rev: u8, cr: bool, l0s: bool, l1: bool) -> u32 {
    let mut v = old;
    v = (v & !(PMCTRL_LCKDET_TIMER_MASK << PMCTRL_LCKDET_TIMER_SHIFT)) | (PMCTRL_LCKDET_TIMER_DEF << PMCTRL_LCKDET_TIMER_SHIFT);
    v |= PMCTRL_RCVR_WT_1US | PMCTRL_L1_CLKSW_EN | PMCTRL_L1_SRDSRX_PWD;
    v = (v & !(PMCTRL_L1REQ_TO_MASK << PMCTRL_L1REQ_TO_SHIFT)) | (PMCTRL_L1REG_TO_DEF << PMCTRL_L1REQ_TO_SHIFT);
    v = (v & !(PMCTRL_L1_TIMER_MASK << PMCTRL_L1_TIMER_SHIFT)) | (PMCTRL_L1_TIMER_16US << PMCTRL_L1_TIMER_SHIFT);
    v &= !(PMCTRL_L1_SRDS_EN
        | PMCTRL_L1_SRDSPLL_EN
        | PMCTRL_L1_BUFSRX_EN
        | PMCTRL_SADLY_EN
        | PMCTRL_HOTRST_WTEN
        | PMCTRL_L0S_EN
        | PMCTRL_L1_EN
        | PMCTRL_ASPM_FCEN
        | PMCTRL_TXL1_AFTER_L0S
        | PMCTRL_RXL1_AFTER_L0S);
    if is_rev_a(rev) && cr {
        v |= PMCTRL_L1_SRDS_EN | PMCTRL_L1_SRDSPLL_EN;
    }
    if l0s {
        v |= PMCTRL_L0S_EN | PMCTRL_ASPM_FCEN;
    }
    if l1 {
        v |= PMCTRL_L1_EN | PMCTRL_ASPM_FCEN;
    }
    v
}

/// `alx_reset_pcie`: the 25 MHz wake clock on; the PCIe clock from the
/// SerDes only on rev A with CR. `None` — `MASTER` is already right.
#[must_use]
pub const fn master_clocks(master: u32, rev: u8, cr: bool) -> Option<u32> {
    if is_rev_a(rev) && cr {
        if master & MASTER_WAKEN_25M == 0 || master & MASTER_PCLKSEL_SRDS == 0 {
            return Some(master | MASTER_PCLKSEL_SRDS | MASTER_WAKEN_25M);
        }
    } else if master & MASTER_WAKEN_25M == 0 || master & MASTER_PCLKSEL_SRDS != 0 {
        return Some((master & !MASTER_PCLKSEL_SRDS) | MASTER_WAKEN_25M);
    }
    None
}

/// The receive-side MAC control the driver keeps (`alx_init_sw`): software
/// speed for WoL, high-5-bit multicast hash, broadcast, CRC check and strip
/// (`PCRCE`/`CRCE`), pause both ways, preamble 7 — plus every multicast
/// group (mDNS, LLMNR, WSD), as the other drivers here (`MPE`).
pub const RX_CTRL: u32 = MAC_CTRL_WOLSPED_SWEN
    | MAC_CTRL_MHASH_ALG_HI5B
    | MAC_CTRL_BRD_EN
    | MAC_CTRL_PCRCE
    | MAC_CTRL_CRCE
    | MAC_CTRL_RXFC_EN
    | MAC_CTRL_TXFC_EN
    | (7 << MAC_CTRL_PRMBLEN_SHIFT)
    | MAC_CTRL_MULTIALL_EN;

/// `alx_start_mac`: the MAC control for a resolved link, receive and
/// transmit on.
#[must_use]
pub const fn mac_ctrl_for(rx_ctrl: u32, link: Link) -> u32 {
    let mut v = rx_ctrl & !(MAC_CTRL_SPEED_MASK << MAC_CTRL_SPEED_SHIFT);
    v = if link.full_duplex { v | MAC_CTRL_FULLD } else { v & !MAC_CTRL_FULLD };
    let speed = if link.mbps == 1000 { MAC_CTRL_SPEED_1000 } else { MAC_CTRL_SPEED_10_100 };
    v | (speed << MAC_CTRL_SPEED_SHIFT) | MAC_CTRL_TX_EN | MAC_CTRL_RX_EN
}

/// Frame size words (`ALX_RAW_MTU`, `ALX_MAX_FRAME_LEN`) for a 1500 MTU.
pub const RAW_MTU: u32 = 1500 + 14 + 4 + 4;
/// `ALX_DEF_RXBUF_SIZE`: raw MTU + 16 of padding, rounded up to 8 — 1544.
pub const RX_BUF_SIZE: u32 = (RAW_MTU + 16).next_multiple_of(8);

/// `ALX_TXQ1`: largest frame in 8-byte units, oversize frames dropped.
#[must_use]
pub const fn txq1(raw_mtu: u32) -> u32 {
    let v = if raw_mtu < TXQ1_JUMBO_TSO_TH { (raw_mtu + 7) >> 3 } else { TXQ1_JUMBO_TSO_TH >> 3 };
    v | TXQ1_ERRLGPKT_DROP_EN
}

/// `ALX_TXQ0` (queue still off): TPD burst 5, enhanced mode, 802.3 LSO,
/// IP options, TX FIFO burst 0x200.
pub const TXQ0_VALUE: u32 = (TXQ_TPD_BURSTPREF_DEF << TXQ0_TPD_BURSTPREF_SHIFT)
    | TXQ0_MODE_ENHANCE
    | TXQ0_LSO_8023_EN
    | TXQ0_SUPT_IPOPT
    | (TXQ_TXF_BURST_PREF_DEF << TXQ0_TXF_BURST_PREF_SHIFT);

/// `ALX_HQTPD`: prefetch 5 for the high-priority queues 1–3, burst on.
pub const HQTPD_VALUE: u32 = (TXQ_TPD_BURSTPREF_DEF << 8) | (TXQ_TPD_BURSTPREF_DEF << 4) | TXQ_TPD_BURSTPREF_DEF | HQTPD_BURST_EN;

/// `ALX_RXQ2`: pause XOFF/XON thresholds from the receive FIFO size in
/// `ALX_SRAM5`.
#[must_use]
pub const fn rxq2(sram5: u32) -> u32 {
    let fifo = (sram5 & SRAM_RXF_LEN_MASK) << 3;
    let xoff = MTU_STD_ALGN >> 3;
    let xon = if fifo > SRAM_RXF_LEN_8K {
        (fifo - RXQ2_RXF_FLOW_CTRL_RSVD) >> 3
    } else {
        fifo.saturating_sub(MTU_STD_ALGN) >> 3
    };
    ((xoff & 0xFFF) << RXQ2_RXF_XOFF_THRESH_SHIFT) | ((xon & 0xFFF) << RXQ2_RXF_XON_THRESH_SHIFT)
}

/// `ALX_RXQ0` (queue still off) with RSS off (`alx_configure_basic` +
/// `alx_disable_rss`): 8 RFDs prefetched, IPv6 parsing; on gigabit cards the
/// ASPM threshold at 100M.
#[must_use]
pub const fn rxq0(gigabit: bool) -> u32 {
    let mut v = (RXQ0_NUM_RFD_PREF_DEF << RXQ0_NUM_RFD_PREF_SHIFT)
        | (RXQ0_RSS_MODE_DIS << RXQ0_RSS_MODE_SHIFT)
        | (RXQ0_IDT_TBL_SIZE_DEF << RXQ0_IDT_TBL_SIZE_SHIFT)
        | RXQ0_RSS_HSTYP_ALL
        | RXQ0_IPV6_PARSE_EN;
    if gigabit {
        v = (v & !(RXQ0_ASPM_THRESH_MASK << RXQ0_ASPM_THRESH_SHIFT)) | (RXQ0_ASPM_THRESH_100M << RXQ0_ASPM_THRESH_SHIFT);
    }
    v
}

/// The `DMA` read burst for the PCIe max read request (bytes): Linux puts
/// `readrq >> 8` there and raises a request below 512 to 512 first. With the
/// usual 512 that is 2; larger requests would land on other bits or a
/// bigger burst than the field encodes, so the burst stays at 512 (2).
/// Second value: the device's max read request must be raised to 512.
#[must_use]
pub const fn dma_burst(read_request: u32) -> (u32, bool) {
    (DEV_CTRL_MAXRRS_MIN, read_request < 512)
}

/// `ALX_DMA`: out-of-order reads, data first, burst, write/read delays,
/// read channels.
#[must_use]
pub const fn dma_value(burst: u32, channels: u32) -> u32 {
    (DMA_RORDER_MODE_OUT << DMA_RORDER_MODE_SHIFT)
        | DMA_RREQ_PRI_DATA
        | ((burst & DMA_RREQ_BLEN_MASK) << DMA_RREQ_BLEN_SHIFT)
        | (DMA_WDLY_CNT_DEF << DMA_WDLY_CNT_SHIFT)
        | (DMA_RDLY_CNT_DEF << DMA_RDLY_CNT_SHIFT)
        | ((channels - 1) << DMA_RCHNL_SEL_SHIFT)
}

/// `ALX_WRR`: no priority restriction, weight 4 for each of the four queues.
pub const WRR_VALUE: u32 = (WRR_PRI_RESTRICT_NONE << WRR_PRI_SHIFT) | (4 << 24) | (4 << 16) | (4 << 8) | 4;

/// Interrupt moderation (`hw->imt` = 200 → 2 µs units as Linux), the TX
/// threshold (`ith_tpd` = ring / 3) and the SMBus statistics timer.
pub const IMT: u32 = 200;
pub const SMB_TIMER_VALUE: u32 = 400 * 500;

/// `ALX_MISC` for the oscillator reset of B0+ (`alx_reset_osc`): over-current
/// protection back to default, internal oscillator closed (then reopened by
/// the driver to latch the value).
#[must_use]
pub const fn misc_osc_b0(misc: u32) -> u32 {
    let v = (misc & !(MISC_PSW_OCP_MASK << MISC_PSW_OCP_SHIFT)) | (MISC_PSW_OCP_DEF << MISC_PSW_OCP_SHIFT);
    v & !MISC_INTNLOSC_OPEN
}

// ---------------------------------------------------------------------------
// Factory address
// ---------------------------------------------------------------------------

/// The address in `STAD0`/`STAD1` (`alx_read_macaddr`): "00-0B-6A-F6-00-DC"
/// is `STAD0` = 0x6AF600DC, `STAD1` = 0x000B.
#[must_use]
pub const fn mac_from_stad(stad0: u32, stad1: u32) -> [u8; 6] {
    let lo = stad0.to_be_bytes();
    let hi = (stad1 as u16).to_be_bytes();
    [hi[0], hi[1], lo[0], lo[1], lo[2], lo[3]]
}

/// `alx_set_macaddr`.
#[must_use]
pub const fn stad_from_mac(mac: [u8; 6]) -> (u32, u32) {
    (u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]), u16::from_be_bytes([mac[0], mac[1]]) as u32)
}

/// `is_valid_ether_addr`: not zero, not multicast/broadcast.
#[must_use]
pub const fn valid_mac(mac: [u8; 6]) -> bool {
    let zero = mac[0] == 0 && mac[1] == 0 && mac[2] == 0 && mac[3] == 0 && mac[4] == 0 && mac[5] == 0;
    !zero && mac[0] & 1 == 0
}

/// Where `alx_get_perm_macaddr` found the address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacSource {
    /// Already in `STAD` (firmware/BIOS loaded it).
    Registers,
    /// After reloading the eFuse (OTP) through `ALX_SLD`.
    Efuse,
    /// After reloading the EEPROM/flash through `ALX_EFLD`.
    Eeprom,
}

impl MacSource {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Registers => "registers",
            Self::Efuse => "eFuse (OTP) reload",
            Self::Eeprom => "EEPROM/flash reload",
        }
    }
}

/// The EEPROM/flash path is tried only when `ALX_EFLD` says one exists.
#[must_use]
pub const fn eeprom_present(efld: u32) -> bool {
    efld & (EFLD_F_EXIST | EFLD_E_EXIST) != 0
}

// ---------------------------------------------------------------------------
// Descriptors and rings (`hw.h`)
// ---------------------------------------------------------------------------

/// Bytes of a transmit descriptor (TPD).
pub const TPD_SIZE: usize = 16;
/// Bytes of a free-buffer descriptor (RFD): only the address.
pub const RFD_SIZE: usize = 8;
/// Bytes of a receive result (RRD).
pub const RRD_SIZE: usize = 16;

/// TPD word 1: end of packet.
pub const TPD_EOP: u32 = 1 << 31;

// RRD word 0.
pub const RRD_NOR_MASK: u32 = 0xF;
pub const RRD_NOR_SHIFT: u32 = 16;
pub const RRD_SI_MASK: u32 = 0xFFF;
pub const RRD_SI_SHIFT: u32 = 20;
// RRD word 3.
pub const RRD_PKTLEN_MASK: u32 = 0x3FFF;
pub const RRD_ERR_RES: u32 = 1 << 20;
pub const RRD_ERR_FCS: u32 = 1 << 21;
pub const RRD_ERR_LEN: u32 = 1 << 30;
pub const RRD_UPDATED: u32 = 1 << 31;
/// Frames shorter than an Ethernet header after the FCS is cut.
const MIN_FRAME: usize = 14;
const FCS: usize = 4;

/// The TPD of one whole frame: `len:16 vlan:16`, word 1 with EOP, then the
/// 64-bit buffer address — as two little-endian quadwords.
#[must_use]
pub const fn tpd(buffer: u64, length: usize) -> [u64; 2] {
    [(length as u64 & 0xFFFF) | ((TPD_EOP as u64) << 32), buffer]
}

/// What an RRD says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rx {
    /// Not written by the card yet.
    Empty,
    /// A good frame of this many bytes (FCS cut) in RFD slot `expected`.
    Frame(usize),
    /// Written and dropped (receive error summary, 802.3 length error, a
    /// length that does not fit).
    Bad,
    /// The result names another RFD slot, or more than one: the rings are out
    /// of step (Linux resets the card).
    Desync { slot: usize, count: u32 },
}

/// Read RRD words 0 and 3; `expected` — the RFD slot the driver reads next;
/// `max` — the largest frame the stack takes.
#[must_use]
pub const fn rrd_status(word0: u32, word3: u32, expected: usize, max: usize) -> Rx {
    if word3 & RRD_UPDATED == 0 {
        return Rx::Empty;
    }
    let slot = ((word0 >> RRD_SI_SHIFT) & RRD_SI_MASK) as usize;
    let count = (word0 >> RRD_NOR_SHIFT) & RRD_NOR_MASK;
    if slot != expected || count != 1 {
        return Rx::Desync { slot, count };
    }
    if word3 & (RRD_ERR_RES | RRD_ERR_LEN) != 0 {
        return Rx::Bad;
    }
    let length = (word3 & RRD_PKTLEN_MASK) as usize;
    if length < MIN_FRAME + FCS || length - FCS > max {
        return Rx::Bad;
    }
    Rx::Frame(length - FCS)
}

/// Free transmit descriptors (`alx_tpd_avail`): one always stays empty, so a
/// full ring differs from an empty one.
#[must_use]
pub const fn tpd_avail(count: usize, read: usize, write: usize) -> usize {
    if write >= read { count + read - write - 1 } else { read - write - 1 }
}

/// The RFD producer index after the driver hands slot `index` back: slot
/// `index` becomes the one empty slot and the slot before it — empty until
/// now — goes to the card (the card owns `[consumer, PIDX)`).
#[must_use]
pub const fn rfd_pidx_after(index: usize) -> usize {
    index
}

/// A receive buffer address the card handles (`alx_refill_rx_ring`): 4-byte
/// aligned and not at page offset 0xFC0 (likely RFD overflow there).
#[must_use]
pub const fn rx_buffer_ok(address: u64) -> bool {
    address & 3 == 0 && address & 0xFFF != 0xFC0
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    #[test]
    fn revisions() {
        // PCI revision 0x10 = rev B0 without CR, 0x11 with.
        assert_eq!(revision(0x10), REV_B0);
        assert!(!with_cr(0x10) && with_cr(0x11));
        assert!(is_rev_a(revision(0x08)) && is_rev_a(revision(0x00)));
        assert_eq!(revision(0x18), REV_C0);
        assert!(known_revision(REV_C0) && !known_revision(revision(0x20)));
        assert_eq!((dma_channels(REV_A1), dma_channels(REV_B0)), (2, 4));
        assert!(link_patch(0x1091, 0x1969, 0x0091, 0));
        assert!(!link_patch(0x1091, 0x1969, 0x0091, 8));
        assert!(!link_patch(0x10A1, 0x1969, 0x0091, 0));
    }

    #[test]
    fn msi_quirk_follows_the_linux_table() {
        use crate::ids::{self, Driver};
        for model in ids::MODELS.iter().filter(|m| m.driver() == Driver::Alx) {
            let quirk = !matches!(model.device, 0x10A0 | 0x10A1);
            assert_eq!(msi_intx_disable_bug(model.chip), quirk, "{}", model.name);
        }
    }

    #[test]
    fn mdio_words() {
        // Read BMSR at full speed: preamble, clock 0, reg 1, start, read.
        assert_eq!(mdio_read(MII_BMSR, true), 0x00E1_0000);
        // Without link the slow clock (7 << 24).
        assert_eq!(mdio_read(MII_BMSR, false), 0x07E1_0000);
        // Write ADVERTISE 0x05E1: no read bit, data in the low half.
        assert_eq!(mdio_write(MII_ADVERTISE, 0x05E1, true), 0x00C4_05E1);
        // Registers above 31 do not leak into other fields.
        assert_eq!(mdio_read(0x21, true) & (0x1F << 16), 1 << 16);
        assert_eq!(mdio_extn(MIIEXT_ANEG, MIIEXT_LOCAL_EEEADV), 0x0007_003C);
        assert_eq!(mdio_ext_read(true), 0x40E0_0000);
        assert_eq!(mdio_ext_write(0x8A05, false), 0x47C0_8A05);
        assert!(!mdio_done(0x0800_0000) && mdio_done(0x0000_1234));
        assert_eq!(mdio_data(0x00E1_796D), 0x796D);
    }

    #[test]
    fn phy_reset_values() {
        let (first, second) = phy_ctrl_reset(0xFFFF_FFFF);
        // DSP out, IDDQ, gate 25M, power-down, LED mode, 100AB, PLL on cleared.
        assert_eq!(first & (1 | (1 << 7) | (1 << 5) | (1 << 14) | (1 << 2) | (1 << 17) | (1 << 13)), 0);
        assert_ne!(first & PHY_CTRL_RST_ANALOG, 0);
        assert_eq!(second, first | 1);
        let (first, _) = phy_ctrl_reset(0);
        assert_eq!(first, PHY_CTRL_RST_ANALOG | PHY_CTRL_HIB_PULSE | PHY_CTRL_HIB_EN);
        // The sequence pins the Linux values and order.
        assert_eq!(PHY_INIT[0], PhyOp::Dbg(0x29, 0x129D));
        assert_eq!(PHY_INIT[1], PhyOp::Dbg(0x04, 0xBB8B));
        assert_eq!(PHY_INIT[PHY_INIT_EEE_AT], PhyOp::Ext(7, 0x3C, 0));
        assert_eq!(PHY_INIT[PHY_INIT.len() - 2], PhyOp::Ext(7, 0x8027, 0x8A05));
        assert_eq!(PHY_INIT.len(), 11);
        assert_eq!(PHY_IRQ_MASK, PhyOp::Mii(0x12, 0x0C00));
    }

    #[test]
    fn link_setup_and_the_configured_marker() {
        assert_eq!(advertisement(true), (0x05E1, 0x0200, 0x9200));
        assert_eq!(advertisement(false).1, 0);
        assert_eq!(DRV_PHY_DEFAULT, 0x1700_0000);
        let drv = drv_with_phy(0xFFFF_FFFF, DRV_PHY_DEFAULT);
        assert_eq!(drv & (0xFF << 21), DRV_PHY_DEFAULT);
        assert_eq!(drv & 0x1F_FFFF, 0x1F_FFFF);
        assert!(phy_configured(PHY_CTRL_DSPRST_OUT, DRV_PHY_DEFAULT, PHY_INITED));
        assert!(!phy_configured(0, DRV_PHY_DEFAULT, PHY_INITED));
        assert!(!phy_configured(1, DRV_PHY_DEFAULT, 0));
        assert!(!phy_configured(1, 0, PHY_INITED));
        assert!(!phy_configured(1, DRV_PHY_AUTO | DRV_PHY_100, PHY_INITED));
    }

    #[test]
    fn link_decode() {
        assert_eq!(link_from(0x7949, 0), Ok(None));
        assert_eq!(link_from(0x796D, 0xAC00), Ok(Some(Link { mbps: 1000, full_duplex: true })));
        assert_eq!(link_from(0x796D, 0x4C00), Ok(Some(Link { mbps: 100, full_duplex: false })));
        assert_eq!(link_from(0x796D, 0x2800), Ok(Some(Link { mbps: 10, full_duplex: true })));
        assert_eq!(link_from(0x796D, 0x8000), Err(0x8000));
        assert_eq!(link_from(0x796D, 0xC800), Err(0xC800));
    }

    #[test]
    fn long_cable_and_thresholds() {
        assert!(post_link_needed(REV_A0) && post_link_needed(REV_B0) && !post_link_needed(REV_C0));
        assert!(long_cable(1000, 117, 0));
        assert!(!long_cable(1000, 116, 0x3F00));
        assert!(long_cable(1000, 0, 41 << 8));
        assert!(!long_cable(1000, 0, 40 << 8));
        assert!(long_cable(100, 153, 0) && !long_cable(100, 152, 0));
        assert!(long_cable(100, 0, 45 << 8));
        assert!(!long_cable(10, 200, 0x3F00));
        assert_eq!(mse20db_with(0xFFFF, MSE20DB_TH_HI), 0xFE03 | (0x54 << 2));
        assert_eq!(mse20db_with(0, MSE20DB_TH_DEF), 0x2E << 2);
    }

    #[test]
    fn pcie_power_words() {
        let v = pmctrl_aspm(0xFFFF_FFFF, REV_B0, false, false, true);
        assert_eq!(v & (PMCTRL_L0S_EN | PMCTRL_L1_SRDS_EN | PMCTRL_HOTRST_WTEN), 0);
        assert_ne!(v & PMCTRL_L1_EN, 0);
        assert_ne!(v & PMCTRL_ASPM_FCEN, 0);
        assert_eq!((v >> 24) & 0xF, 0xC);
        assert_eq!((v >> 20) & 0xF, 0xF);
        assert_eq!((v >> 16) & 0x7, 4);
        let a = pmctrl_aspm(0, REV_A1, true, false, false);
        assert_ne!(a & PMCTRL_L1_SRDS_EN, 0);
        assert_eq!(a & (PMCTRL_L1_EN | PMCTRL_ASPM_FCEN), 0);
        assert_eq!(master_clocks(0, REV_B0, false), Some(MASTER_WAKEN_25M));
        assert_eq!(master_clocks(MASTER_WAKEN_25M, REV_B0, true), None);
        assert_eq!(master_clocks(MASTER_WAKEN_25M | MASTER_PCLKSEL_SRDS, REV_C0, false), Some(MASTER_WAKEN_25M));
        assert_eq!(master_clocks(MASTER_WAKEN_25M, REV_A0, true), Some(MASTER_WAKEN_25M | MASTER_PCLKSEL_SRDS));
        assert_eq!(misc_osc_b0(MISC_INTNLOSC_OPEN), 7 << 21);
    }

    #[test]
    fn mac_and_queue_words() {
        let up = mac_ctrl_for(RX_CTRL, Link { mbps: 1000, full_duplex: true });
        assert_eq!((up >> 20) & 3, 2);
        assert_ne!(up & (MAC_CTRL_FULLD | MAC_CTRL_RX_EN | MAC_CTRL_TX_EN), 0);
        let half = mac_ctrl_for(up, Link { mbps: 100, full_duplex: false });
        assert_eq!((half >> 20) & 3, 1);
        assert_eq!(half & MAC_CTRL_FULLD, 0);
        assert_eq!(RX_CTRL & (MAC_CTRL_RX_EN | MAC_CTRL_TX_EN | MAC_CTRL_PROMISC_EN), 0);
        assert_eq!((RX_CTRL >> 10) & 0xF, 7);
        assert_eq!(RAW_MTU, 1522);
        assert_eq!(RX_BUF_SIZE, 1544);
        assert_eq!(txq1(RAW_MTU), 191 | (1 << 11));
        assert_eq!(TXQ0_VALUE, 0x0200_00D5);
        assert_eq!(TXQ0_VALUE & TXQ0_EN, 0);
        assert_eq!(HQTPD_VALUE, 0x8000_0555);
        // 24 KiB receive FIFO (SRAM5 field 3072): XON leaves room for a pause.
        assert_eq!(rxq2(3072), (192 << 16) | ((24576 - 3212) >> 3));
        assert_eq!(rxq2(1024), (192 << 16) | ((8192 - 1536) >> 3));
        let g = rxq0(true);
        assert_eq!(g & (RXQ0_EN | RXQ0_RSS_HASH_EN), 0);
        assert_eq!(g & 3, 3);
        assert_eq!(rxq0(false) & 3, 0);
        assert_eq!((g >> 20) & 0x3F, 8);
        assert_eq!(dma_burst(512), (2, false));
        assert_eq!(dma_burst(128), (2, true));
        assert_eq!(dma_burst(256), (2, true));
        assert_eq!(dma_burst(4096), (2, false));
        assert_eq!(dma_value(2, 4), 4 | (1 << 10) | (2 << 4) | (4 << 16) | (15 << 11) | (3 << 26));
        assert_eq!(WRR_VALUE, 0x6404_0404);
    }

    #[test]
    fn interrupt_words() {
        assert_eq!(ISR_MISC, 0x0400_0607);
        assert_eq!(INT_MASK, 0x0401_9607);
        assert_eq!(INT_MASK & ISR_DIS, 0);
        assert_eq!(ISR_FATAL & ISR_ALERT, 0);
        assert_eq!(MSI_MAP_ONE_VECTOR, (0, 0));
    }

    #[test]
    fn factory_address() {
        let mac = mac_from_stad(0x6AF6_00DC, 0x000B);
        assert_eq!(mac, [0x00, 0x0B, 0x6A, 0xF6, 0x00, 0xDC]);
        assert_eq!(stad_from_mac(mac), (0x6AF6_00DC, 0x000B));
        // The high half of STAD1 is not part of the address.
        assert_eq!(mac_from_stad(0x6AF6_00DC, 0xFFFF_000B), mac);
        assert!(valid_mac(mac));
        assert!(!valid_mac([0; 6]));
        assert!(!valid_mac([0xFF; 6]));
        assert!(!valid_mac([0x01, 0, 0x5E, 0, 0, 1]));
        assert!(eeprom_present(EFLD_E_EXIST) && eeprom_present(EFLD_F_EXIST) && !eeprom_present(EFLD_STAT));
    }

    #[test]
    fn transmit_descriptor_layout() {
        let [lo, hi] = tpd(0x1_2345_6000, 60);
        assert_eq!(lo & 0xFFFF, 60);
        assert_eq!((lo >> 16) & 0xFFFF, 0, "no VLAN tag");
        assert_eq!((lo >> 32) as u32, TPD_EOP);
        assert_eq!(hi, 0x1_2345_6000);
        assert_eq!(tpd_avail(8, 0, 0), 7);
        assert_eq!(tpd_avail(8, 3, 2), 0);
        assert_eq!(tpd_avail(8, 2, 5), 4);
        assert!(rx_buffer_ok(0x1000) && rx_buffer_ok(0x1800));
        assert!(!rx_buffer_ok(0x1FC0) && !rx_buffer_ok(0x1002));
    }

    /// The card's side of the two receive rings.
    struct Card {
        /// Next RFD slot the card fills (its consumer index).
        rfd: usize,
        /// Next RRD the card writes.
        rrd: usize,
        /// Producer index written by the driver.
        pidx: usize,
        count: usize,
    }

    impl Card {
        /// Deliver a frame of `len` bytes (FCS included); `false` — no free
        /// buffer (the card would count an RFD underrun).
        fn deliver(&mut self, rrd: &mut [[u32; 4]], len: usize, error: bool) -> bool {
            if self.rfd == self.pidx {
                return false;
            }
            rrd[self.rrd] = [
                ((self.rfd as u32) << RRD_SI_SHIFT) | (1 << RRD_NOR_SHIFT),
                0,
                0,
                len as u32 | RRD_UPDATED | if error { RRD_ERR_RES | RRD_ERR_FCS } else { 0 },
            ];
            self.rfd = (self.rfd + 1) % self.count;
            self.rrd = (self.rrd + 1) % self.count;
            true
        }
    }

    #[test]
    fn receive_rings_turn() {
        const N: usize = 8;
        let mut rrd = [[0u32; 4]; N];
        // Start: every buffer given but one (PIDX = N - 1).
        let mut card = Card { rfd: 0, rrd: 0, pidx: N - 1, count: N };
        let mut next = 0usize;
        let mut got = Vec::new();
        let take = |rrd: &mut [[u32; 4]; N], next: &mut usize, card: &mut Card| {
            let r = rrd_status(rrd[*next][0], rrd[*next][3], *next, 1514);
            if r != Rx::Empty {
                rrd[*next][3] = 0;
                card.pidx = rfd_pidx_after(*next);
                *next = (*next + 1) % N;
            }
            r
        };
        for frame in 0..3 * N {
            assert!(card.deliver(&mut rrd, 64 + frame, false), "frame {frame}");
            match take(&mut rrd, &mut next, &mut card) {
                Rx::Frame(len) => got.push(len),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(got, (0..3 * N).map(|f| 60 + f).collect::<Vec<_>>());
        // The driver falls behind: the card fills what it owns and stops.
        let mut taken = 0;
        while card.deliver(&mut rrd, 100, false) {
            taken += 1;
        }
        assert_eq!(taken, N - 1);
        for _ in 0..N - 1 {
            assert_eq!(take(&mut rrd, &mut next, &mut card), Rx::Frame(96));
        }
        assert_eq!(take(&mut rrd, &mut next, &mut card), Rx::Empty);
        // An error frame among good ones.
        assert!(card.deliver(&mut rrd, 70, true));
        assert!(card.deliver(&mut rrd, 71, false));
        assert_eq!(take(&mut rrd, &mut next, &mut card), Rx::Bad);
        assert_eq!(take(&mut rrd, &mut next, &mut card), Rx::Frame(67));
    }

    #[test]
    fn bad_and_out_of_step_results() {
        let w0 = |slot: u32, n: u32| (slot << 20) | (n << 16);
        assert_eq!(rrd_status(w0(3, 1), 100, 3, 1514), Rx::Empty);
        assert_eq!(rrd_status(w0(3, 1), 100 | RRD_UPDATED, 3, 1514), Rx::Frame(96));
        assert_eq!(rrd_status(w0(4, 1), 100 | RRD_UPDATED, 3, 1514), Rx::Desync { slot: 4, count: 1 });
        assert_eq!(rrd_status(w0(3, 2), 3000 | RRD_UPDATED, 3, 1514), Rx::Desync { slot: 3, count: 2 });
        assert_eq!(rrd_status(w0(3, 1), 100 | RRD_UPDATED | RRD_ERR_LEN, 3, 1514), Rx::Bad);
        // FCS error alone is covered by the summary bit the card sets with it.
        assert_eq!(rrd_status(w0(3, 1), 100 | RRD_UPDATED | RRD_ERR_RES, 3, 1514), Rx::Bad);
        assert_eq!(rrd_status(w0(3, 1), 1518 | RRD_UPDATED, 3, 1514), Rx::Frame(1514));
        assert_eq!(rrd_status(w0(3, 1), 1519 | RRD_UPDATED, 3, 1514), Rx::Bad);
        assert_eq!(rrd_status(w0(3, 1), 17 | RRD_UPDATED, 3, 1514), Rx::Bad);
    }

    #[test]
    fn transmit_ring_wraps_and_busy_slot_is_seen() {
        const N: usize = 4;
        let (mut write, mut cidx) = (0usize, 0usize);
        for round in 0..3 {
            for k in 0..N - 1 {
                assert!(tpd_avail(N, cidx, write) > 0, "round {round} slot {k}");
                write = (write + 1) % N;
            }
            // Three in flight: the ring is full though one slot is empty.
            assert_eq!(tpd_avail(N, cidx, write), 0);
            // The card sends one: one free.
            cidx = (cidx + 1) % N;
            assert_eq!(tpd_avail(N, cidx, write), 1);
            cidx = write;
            assert_eq!(tpd_avail(N, cidx, write), N - 1);
        }
    }
}
