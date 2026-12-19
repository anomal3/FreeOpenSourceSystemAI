//! atl1c — L1c/L2c (AR8131/AR8132) and L1d/L2cb (AR8151/AR8152): register
//! map, descriptors and the ring model, MDIO words, the PHY values per chip,
//! the PCIe power-management word (ASPM), the station address and the
//! EEPROM/OTP load. Numbers from Linux `atl1c_hw.h`/`atl1c.h`, order from
//! `atl1c_hw.c`/`atl1c_main.c` (v6.12).
//!
//! Three things make this card unlike the Intel ones, and each is pinned by
//! a test below:
//! * receive is **two rings**: `RFD` holds only buffer addresses, results go
//!   to `RRD` with the index of the buffer the frame went to;
//! * a transmit descriptor has **no done bit**: what is sent is known only
//!   from the card's 16-bit consumer index `TPD_PRI0_CIDX`;
//! * the PHY sits behind its own reset and wants per-chip analog values on a
//!   debug port; before the link is up it is "hibernating" and the L1d v2.0 /
//!   L2cb v2.0 then want the slow MDIO clock.

use crate::ids::Chip;

// ---------------------------------------------------------------------------
// Registers (offsets in BAR0; the first 256 bytes mirror PCI configuration)
// ---------------------------------------------------------------------------

/// PCI revision IDs that change the bring-up (`L2CB_V10`…`L2CB_V21`).
pub const L2CB_V10: u8 = 0xC0;
pub const L2CB_V11: u8 = 0xC1;
pub const L2CB_V21: u8 = 0xC1;

/// PCI configuration: indirect access to the card's PCIe block.
pub const PCIE_IND_ACC_ADDR: usize = 0x80;
pub const PCIE_IND_ACC_DATA: usize = 0x84;
pub const REG_PCIE_DEV_MISC_CTRL: u32 = 0x21C;

pub const REG_LINK_CTRL: usize = 0x68;
pub const LINK_CTRL_EXT_SYNC: u32 = 0x80;
pub const REG_TWSI_CTRL: usize = 0x218;
pub const TWSI_CTRL_SW_LDSTART: u32 = 1 << 11;
pub const REG_PCIE_PHYMISC: usize = 0x1000;
pub const PCIE_PHYMISC_FORCE_RCV_DET: u32 = 1 << 2;
pub const REG_PCIE_PHYMISC2: usize = 0x1004;
pub const REG_TWSI_DEBUG: usize = 0x1108;
pub const TWSI_DEBUG_DEV_EXIST: u32 = 1 << 29;
pub const REG_DMA_DBG: usize = 0x1114;
pub const DMA_DBG_VENDOR_MSG: u32 = 1 << 0;
pub const REG_EEPROM_CTRL: usize = 0x12C0;
pub const REG_EEPROM_DATA_LO: usize = 0x12C4;
pub const EEPROM_CTRL_RW: u32 = 0x8000_0000;
pub const REG_OTP_CTRL: usize = 0x12F0;
pub const OTP_CTRL_CLK_EN: u32 = 1 << 1;
pub const REG_PM_CTRL: usize = 0x12F8;
pub const REG_LTSSM_ID_CTRL: usize = 0x12FC;
pub const LTSSM_ID_EN_WRO: u32 = 0x1000;

pub const REG_MASTER_CTRL: usize = 0x1400;
pub const MASTER_CTRL_OTP_SEL: u32 = 1 << 31;
pub const MASTER_CTRL_INT_RDCLR: u32 = 1 << 14;
pub const MASTER_CTRL_CLK_SEL_DIS: u32 = 1 << 12;
pub const MASTER_CTRL_RX_ITIMER_EN: u32 = 1 << 11;
pub const MASTER_CTRL_TX_ITIMER_EN: u32 = 1 << 10;
pub const MASTER_CTRL_SA_TIMER_EN: u32 = 1 << 7;
pub const MASTER_CTRL_OOB_DIS: u32 = 1 << 6;
pub const MASTER_CTRL_WAKEN_25M: u32 = 1 << 5;
pub const MASTER_CTRL_SOFT_RST: u32 = 1 << 0;
pub const REG_IRQ_MODRT_TIMER_INIT: usize = 0x1408;
pub const REG_GPHY_CTRL: usize = 0x140C;
pub const GPHY_CTRL_EXT_RESET: u32 = 1 << 0;
pub const GPHY_CTRL_LED_MODE: u32 = 1 << 2;
pub const GPHY_CTRL_GATE_25M_EN: u32 = 1 << 5;
pub const GPHY_CTRL_PHY_IDDQ: u32 = 1 << 7;
pub const GPHY_CTRL_HIB_EN: u32 = 1 << 10;
pub const GPHY_CTRL_HIB_PULSE: u32 = 1 << 11;
/// `GPHY_CTRL_GIGA_DIS`: the PHY does not do 1000BASE-T. Linux leaves it as
/// it finds it; a BIOS or a Windows driver that went to sleep with Wake-on-LAN
/// (link at 10/100 to save power) may leave it set (14.12).
pub const GPHY_CTRL_GIGA_DIS: u32 = 1 << 9;
pub const GPHY_CTRL_SEL_ANA_RST: u32 = 1 << 12;
pub const GPHY_CTRL_PHY_PLL_ON: u32 = 1 << 13;
pub const GPHY_CTRL_PWDOWN_HW: u32 = 1 << 14;
pub const GPHY_CTRL_100AB_EN: u32 = 1 << 17;
/// `GPHY_CTRL_CLS`: LED mode, 100AB, PLL always on — cleared at PHY reset.
pub const GPHY_CTRL_CLS: u32 = GPHY_CTRL_LED_MODE | GPHY_CTRL_100AB_EN | GPHY_CTRL_PHY_PLL_ON;
/// The PHY reset is held 80 × 10 µs.
pub const GPHY_CTRL_EXT_RST_US: u64 = 800;
pub const REG_IDLE_STATUS: usize = 0x1410;
pub const IDLE_STATUS_RXMAC_BUSY: u32 = 1 << 0;
pub const IDLE_STATUS_TXMAC_BUSY: u32 = 1 << 1;
pub const IDLE_STATUS_RXQ_BUSY: u32 = 1 << 2;
pub const IDLE_STATUS_TXQ_BUSY: u32 = 1 << 3;
pub const IDLE_STATUS_MASK: u32 = 0xF;
pub const REG_MDIO_CTRL: usize = 0x1414;
pub const REG_SERDES: usize = 0x1424;
pub const SERDES_MAC_CLK_SLOWDOWN: u32 = 1 << 17;
pub const SERDES_PHY_CLK_SLOWDOWN: u32 = 1 << 18;
pub const REG_LPI_CTRL: usize = 0x1440;
pub const LPI_CTRL_EN: u32 = 1 << 0;
pub const REG_MDIO_EXTN: usize = 0x1448;
pub const REG_MAC_CTRL: usize = 0x1480;
/// Station address: low word = bytes 2..5 big-endian, high = bytes 0..1.
pub const REG_MAC_STA_ADDR: usize = 0x1488;
pub const REG_RX_HASH_TABLE: usize = 0x1490;
pub const REG_MTU: usize = 0x149C;
pub const REG_WOL_CTRL: usize = 0x14A0;
pub const REG_SRAM_RFD0_INFO: usize = 0x1500;
pub const REG_SRAM_TRD_ADDR: usize = 0x1518;
pub const REG_SRAM_RXF_ADDR: usize = 0x1520;
pub const REG_SRAM_RXF_LEN: usize = 0x1524;
pub const REG_SRAM_TXF_ADDR: usize = 0x1528;
pub const REG_SRAM_TXF_LEN: usize = 0x152C;
pub const REG_LOAD_PTR: usize = 0x1534;
pub const REG_RX_BASE_ADDR_HI: usize = 0x1540;
pub const REG_TX_BASE_ADDR_HI: usize = 0x1544;
pub const REG_RFD0_HEAD_ADDR_LO: usize = 0x1550;
pub const REG_RFD_RING_SIZE: usize = 0x1560;
pub const REG_RX_BUF_SIZE: usize = 0x1564;
pub const REG_RRD0_HEAD_ADDR_LO: usize = 0x1568;
pub const REG_RRD_RING_SIZE: usize = 0x1578;
/// The high-priority transmit ring: Linux sets it up even with one queue.
pub const REG_TPD_PRI1_ADDR_LO: usize = 0x157C;
pub const REG_TPD_PRI0_ADDR_LO: usize = 0x1580;
pub const REG_TPD_RING_SIZE: usize = 0x1584;
pub const REG_TXQ_CTRL: usize = 0x1590;
pub const TXQ_CTRL_EN: u32 = 1 << 5;
pub const REG_TX_TSO_OFFLOAD_THRESH: usize = 0x1594;
pub const REG_TXF_WATER_MARK: usize = 0x1598;
pub const REG_RXQ_CTRL: usize = 0x15A0;
pub const RXQ_CTRL_EN: u32 = 1 << 31;
pub const REG_RXD_DMA_CTRL: usize = 0x15AC;
pub const REG_DMA_CTRL: usize = 0x15C0;
pub const REG_SMB_STAT_TIMER: usize = 0x15C4;
/// Receive producer mailbox: the next RFD slot software will fill.
pub const REG_MB_RFD0_PROD_IDX: usize = 0x15E0;
/// 16-bit producer/consumer of transmit ring 0.
pub const REG_TPD_PRI0_PIDX: usize = 0x15F2;
pub const REG_TPD_PRI0_CIDX: usize = 0x15F6;
pub const REG_ISR: usize = 0x1600;
pub const REG_IMR: usize = 0x1604;
pub const REG_INT_RETRIG_TIMER: usize = 0x1608;
pub const REG_CLK_GATING_CTRL: usize = 0x1814;
/// MikroTik's re-use of `1969:1083` (`athr_mt`): `0xaabb1234` here.
pub const REG_MT_MAGIC: usize = 0x1F00;
pub const MT_MAGIC: u32 = 0xAABB_1234;
/// Bytes of BAR0 the driver touches (up to the MikroTik magic).
pub const WINDOW: usize = 0x2000;

// Interrupt status/mask.
pub const ISR_MANUAL: u32 = 0x0000_0004;
pub const ISR_HW_RXF_OV: u32 = 0x0000_0008;
pub const ISR_RFD0_UR: u32 = 0x0000_0010;
pub const ISR_TXF_UR: u32 = 0x0000_0100;
pub const ISR_DMAR_TO_RST: u32 = 0x0000_0200;
pub const ISR_DMAW_TO_RST: u32 = 0x0000_0400;
pub const ISR_GPHY: u32 = 0x0000_1000;
pub const ISR_GPHY_LPW: u32 = 0x0000_2000;
pub const ISR_TXQ_TO_RST: u32 = 0x0000_4000;
pub const ISR_TX_PKT_0: u32 = 0x0000_8000;
pub const ISR_RX_PKT_0: u32 = 0x0001_0000;
pub const ISR_PHY_LINKDOWN: u32 = 0x0400_0000;
/// Writing it with the acknowledged causes masks the card's interrupt until
/// `ISR` is written with zero.
pub const ISR_DIS_INT: u32 = 0x8000_0000;
/// `IMR_NORMAL_MASK` of Linux.
pub const IMR_NORMAL_MASK: u32 = ISR_MANUAL
    | ISR_HW_RXF_OV
    | ISR_RFD0_UR
    | ISR_TXF_UR
    | ISR_DMAR_TO_RST
    | ISR_TXQ_TO_RST
    | ISR_DMAW_TO_RST
    | ISR_GPHY
    | ISR_GPHY_LPW
    | ISR_PHY_LINKDOWN;
/// What we unmask: Linux's normal mask and receive queue 0. Transmit
/// completion is read from the consumer index when sending, no interrupt.
pub const IMR_OURS: u32 = IMR_NORMAL_MASK | ISR_RX_PKT_0;
/// Receive underrun / FIFO overflows (`ISR_OVER`, queue 0 only).
pub const ISR_OVER: u32 = ISR_RFD0_UR | ISR_HW_RXF_OV | ISR_TXF_UR;
/// DMA/queue timeouts and the PCIe PHY going down: Linux resets the MAC.
pub const ISR_ERROR: u32 = ISR_DMAR_TO_RST | ISR_TXQ_TO_RST | ISR_DMAW_TO_RST | ISR_PHY_LINKDOWN;

/// Interrupt moderation (`hw->tx_imt`/`rx_imt`, 2 µs units) and the
/// re-trigger timer (`hw->ict`).
pub const IRQ_MODRT: u32 = 1000 | (200 << 16);
pub const INT_RETRIG: u32 = 50_000;
/// Statistics timer (`hw->smb_timer`, 400 ms).
pub const SMB_TIMER: u32 = 200_000;
/// `MAX_TSO_FRAME_SIZE >> 3` (7 KiB in 8-byte units).
pub const TSO_THRESH: u32 = (7 * 1024) >> 3;

// ---------------------------------------------------------------------------
// MDIO
// ---------------------------------------------------------------------------

const MDIO_CTRL_DATA_MASK: u32 = 0xFFFF;
const MDIO_CTRL_REG_SHIFT: u32 = 16;
const MDIO_CTRL_OP_READ: u32 = 1 << 21;
const MDIO_CTRL_SPRES_PRMBL: u32 = 1 << 22;
const MDIO_CTRL_START: u32 = 1 << 23;
const MDIO_CTRL_CLK_SEL_SHIFT: u32 = 24;
pub const MDIO_CTRL_BUSY: u32 = 1 << 27;
const MDIO_CTRL_MODE_EXT: u32 = 1 << 30;
/// 25 MHz / 4 — the normal MDIO clock.
pub const MDIO_CLK_25_4: u32 = 0;
/// 25 MHz / 128 — L2cb v2.0 / L1d v2.0 while the PHY hibernates.
pub const MDIO_CLK_25_128: u32 = 7;
/// MDIO polls of 10 µs before giving up (`MDIO_MAX_AC_TO`, 1.2 ms).
pub const MDIO_POLLS: u32 = 120;

/// The MDIO clock for a chip in this state (`atl1c_read_phy_core`).
#[must_use]
pub const fn mdio_clock(chip: Chip, hibernate: bool) -> u32 {
    if hibernate && matches!(chip, Chip::L2cB2 | Chip::L1d2) { MDIO_CLK_25_128 } else { MDIO_CLK_25_4 }
}

/// `MDIO_CTRL` to read MII register `reg`.
#[must_use]
pub const fn mdio_read(reg: u8, clock: u32) -> u32 {
    MDIO_CTRL_SPRES_PRMBL
        | (clock << MDIO_CTRL_CLK_SEL_SHIFT)
        | (((reg & 0x1F) as u32) << MDIO_CTRL_REG_SHIFT)
        | MDIO_CTRL_START
        | MDIO_CTRL_OP_READ
}

/// `MDIO_CTRL` to write `data` to MII register `reg`.
#[must_use]
pub const fn mdio_write(reg: u8, data: u16, clock: u32) -> u32 {
    MDIO_CTRL_SPRES_PRMBL
        | (clock << MDIO_CTRL_CLK_SEL_SHIFT)
        | data as u32
        | (((reg & 0x1F) as u32) << MDIO_CTRL_REG_SHIFT)
        | MDIO_CTRL_START
}

/// `MDIO_EXTN` for an extension (clause-45 style) register; port 0.
#[must_use]
pub const fn mdio_extn(device: u8, reg: u16) -> u32 {
    (((device & 0x1F) as u32) << 16) | reg as u32
}

/// `MDIO_CTRL` for an extension register read (`MDIO_EXTN` written first).
#[must_use]
pub const fn mdio_ext_read(clock: u32) -> u32 {
    MDIO_CTRL_SPRES_PRMBL | (clock << MDIO_CTRL_CLK_SEL_SHIFT) | MDIO_CTRL_START | MDIO_CTRL_MODE_EXT | MDIO_CTRL_OP_READ
}

/// `MDIO_CTRL` for an extension register write.
#[must_use]
pub const fn mdio_ext_write(data: u16, clock: u32) -> u32 {
    MDIO_CTRL_SPRES_PRMBL | (clock << MDIO_CTRL_CLK_SEL_SHIFT) | data as u32 | MDIO_CTRL_START | MDIO_CTRL_MODE_EXT
}

/// The transaction finished (neither busy nor started): the data, if a read.
#[must_use]
pub const fn mdio_done(ctrl: u32) -> Option<u16> {
    if ctrl & (MDIO_CTRL_BUSY | MDIO_CTRL_START) == 0 { Some((ctrl & MDIO_CTRL_DATA_MASK) as u16) } else { None }
}

// ---------------------------------------------------------------------------
// PHY
// ---------------------------------------------------------------------------

pub const MII_BMCR: u8 = 0x00;
pub const MII_BMSR: u8 = 0x01;
pub const MII_PHYSID1: u8 = 0x02;
pub const MII_PHYSID2: u8 = 0x03;
pub const MII_ADVERTISE: u8 = 0x04;
/// Link partner's 10/100 abilities.
pub const MII_LPA: u8 = 0x05;
pub const MII_CTRL1000: u8 = 0x09;
/// Link partner's 1000BASE-T abilities (bits 11/10: 1000 full/half).
pub const MII_STAT1000: u8 = 0x0A;
/// PHY specific status: the resolved speed and duplex.
pub const MII_GIGA_PSSR: u8 = 0x11;
pub const MII_IER: u8 = 0x12;
/// PHY interrupt status: reading clears the PHY's interrupt line.
pub const MII_ISR: u8 = 0x13;
pub const MII_DBG_ADDR: u8 = 0x1D;
pub const MII_DBG_DATA: u8 = 0x1E;

pub const BMSR_LSTATUS: u16 = 0x0004;
/// Reset, auto-negotiation on, restart (`atl1c_phy_init`, auto-sense).
pub const BMCR_AUTONEG_RESET: u16 = 0x8000 | 0x1000 | 0x0200;
/// `ADVERTISE_DEFAULT_CAP`: 10/100 half/full and both pause bits. Linux
/// writes it without the selector bit, and so do we.
pub const ADVERTISE_DEFAULT: u16 = 0x01E0 | 0x0400 | 0x0800;
pub const ADVERTISE_1000: u16 = 0x0300;
pub const IER_LINK_UP: u16 = 0x0400;
pub const IER_LINK_DOWN: u16 = 0x0800;

// Debug port registers and the values Linux writes.
pub const MIIDBG_ANACTRL: u16 = 0x00;
pub const ANACTRL_HB_EN: u16 = 0x80;
pub const ANACTRL_DEF: u16 = 0x02EF;
pub const MIIDBG_SYSMODCTRL: u16 = 0x04;
pub const SYSMODCTRL_IECHOADJ_DEF: u16 = 0x88BB;
pub const L1D_SYSMODCTRL_IECHOADJ_DEF: u16 = 0x4FBB;
pub const MIIDBG_SRDSYSMOD: u16 = 0x05;
pub const SRDSYSMOD_DEF: u16 = 0x2C46;
pub const MIIDBG_CFGLPSPD: u16 = 0x0A;
pub const CFGLPSPD_RSTCNT_CLK125SW: u16 = 0x2000;
pub const MIIDBG_TST10BTCFG: u16 = 0x12;
pub const TST10BTCFG_DEF: u16 = 0x4C04;
pub const MIIDBG_AZ_ANADECT: u16 = 0x15;
pub const AZ_ANADECT_DEF: u16 = 0x3220;
pub const AZ_ANADECT_LONG: u16 = 0xB210;
pub const MIIDBG_MSE16DB: u16 = 0x18;
pub const L1D_MSE16DB_UP: u16 = 0x05EA;
pub const L1D_MSE16DB_DOWN: u16 = 0x02EA;
pub const MIIDBG_LEGCYPS: u16 = 0x29;
pub const L1D_LEGCYPS_DEF: u16 = 0x129D;
pub const L1C_LEGCYPS_DEF: u16 = 0x36DD;
pub const MIIDBG_TST100BTCFG: u16 = 0x36;
pub const TST100BTCFG_DEF: u16 = 0xE12C;
/// "UNH-IOL test issue, set bit 7".
pub const TST100BTCFG_LITCH_EN: u16 = 0x80;
pub const MIIDBG_VOLT_CTRL: u16 = 0x3B;
pub const VOLT_CTRL_SWLOWEST: u16 = 0x8;
pub const MIIDBG_CABLE1TH_DET: u16 = 0x3E;
pub const CABLE1TH_DET_EN: u16 = 0x8000;
// Extension registers.
pub const MIIEXT_PCS: u8 = 3;
pub const MIIEXT_CLDCTRL3: u16 = 0x8003;
pub const L2CB_CLDCTRL3: u16 = 0x4D19;
pub const MIIEXT_CLDCTRL6: u16 = 0x8006;
pub const CLDCTRL6_CAB_LEN_MASK: u16 = 0x1FF;
pub const CLDCTRL6_CAB_LEN_SHORT: u16 = 0x50;
pub const MIIEXT_ANEG: u8 = 7;
pub const MIIEXT_LOCAL_EEEADV: u16 = 0x3C;

/// One step of a PHY sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhyOp {
    /// Write a debug-port register.
    Dbg(u16, u16),
    /// Read-modify-write a debug-port register.
    DbgModify { reg: u16, clear: u16, set: u16 },
    /// Write an extension register (device, register, value).
    Ext(u8, u16, u16),
    /// Clear bits of a MAC register.
    MacClear(usize, u32),
}

/// What `atl1c_phy_reset` does after the PHY is out of reset, for a chip
/// with hibernation allowed (Linux never sets `ATL1C_HIB_DISABLE`).
#[must_use]
pub const fn phy_reset_ops(chip: Chip) -> &'static [PhyOp] {
    use PhyOp::{Dbg, DbgModify, Ext, MacClear};
    // Common tail: "other debug port to set", in this order.
    match chip {
        // L2cb v1.1: clock switch, tx half-amplitude fix, lower voltage.
        Chip::L2cB => &[
            DbgModify { reg: MIIDBG_CFGLPSPD, clear: CFGLPSPD_RSTCNT_CLK125SW, set: 0 },
            DbgModify { reg: MIIDBG_CABLE1TH_DET, clear: 0, set: CABLE1TH_DET_EN },
            DbgModify { reg: MIIDBG_VOLT_CTRL, clear: VOLT_CTRL_SWLOWEST, set: 0 },
            Dbg(MIIDBG_LEGCYPS, L1C_LEGCYPS_DEF),
            Dbg(MIIDBG_SYSMODCTRL, SYSMODCTRL_IECHOADJ_DEF),
            Dbg(MIIDBG_ANACTRL, ANACTRL_DEF),
            Dbg(MIIDBG_SRDSYSMOD, SRDSYSMOD_DEF),
            Dbg(MIIDBG_TST10BTCFG, TST10BTCFG_DEF),
            Dbg(MIIDBG_TST100BTCFG, TST100BTCFG_DEF | TST100BTCFG_LITCH_EN),
        ],
        // L2cb v2.0: half-amplitude fix, lower voltage, EEE off.
        Chip::L2cB2 => &[
            DbgModify { reg: MIIDBG_CABLE1TH_DET, clear: 0, set: CABLE1TH_DET_EN },
            DbgModify { reg: MIIDBG_VOLT_CTRL, clear: VOLT_CTRL_SWLOWEST, set: 0 },
            Dbg(MIIDBG_LEGCYPS, L1C_LEGCYPS_DEF),
            Dbg(MIIDBG_SYSMODCTRL, SYSMODCTRL_IECHOADJ_DEF),
            MacClear(REG_LPI_CTRL, LPI_CTRL_EN),
            Ext(MIIEXT_ANEG, MIIEXT_LOCAL_EEEADV, 0),
            Ext(MIIEXT_PCS, MIIEXT_CLDCTRL3, L2CB_CLDCTRL3),
            Dbg(MIIDBG_ANACTRL, ANACTRL_DEF),
            Dbg(MIIDBG_SRDSYSMOD, SRDSYSMOD_DEF),
            Dbg(MIIDBG_TST10BTCFG, TST10BTCFG_DEF),
            Dbg(MIIDBG_TST100BTCFG, TST100BTCFG_DEF | TST100BTCFG_LITCH_EN),
        ],
        // AR8151 v1.0/v2.0: L1d power saving value, EEE off.
        Chip::L1d | Chip::L1d2 => &[
            Dbg(MIIDBG_LEGCYPS, L1D_LEGCYPS_DEF),
            Dbg(MIIDBG_SYSMODCTRL, SYSMODCTRL_IECHOADJ_DEF),
            MacClear(REG_LPI_CTRL, LPI_CTRL_EN),
            Ext(MIIEXT_ANEG, MIIEXT_LOCAL_EEEADV, 0),
            Ext(MIIEXT_PCS, MIIEXT_CLDCTRL3, L2CB_CLDCTRL3),
            Dbg(MIIDBG_ANACTRL, ANACTRL_DEF),
            Dbg(MIIDBG_SRDSYSMOD, SRDSYSMOD_DEF),
            Dbg(MIIDBG_TST10BTCFG, TST10BTCFG_DEF),
            Dbg(MIIDBG_TST100BTCFG, TST100BTCFG_DEF | TST100BTCFG_LITCH_EN),
        ],
        // AR8131/AR8132 (and, never asked, the alx chips).
        _ => &[
            Dbg(MIIDBG_LEGCYPS, L1C_LEGCYPS_DEF),
            Dbg(MIIDBG_SYSMODCTRL, SYSMODCTRL_IECHOADJ_DEF),
            Dbg(MIIDBG_ANACTRL, ANACTRL_DEF),
            Dbg(MIIDBG_SRDSYSMOD, SRDSYSMOD_DEF),
            Dbg(MIIDBG_TST10BTCFG, TST10BTCFG_DEF),
            Dbg(MIIDBG_TST100BTCFG, TST100BTCFG_DEF | TST100BTCFG_LITCH_EN),
        ],
    }
}

/// `GPHY_CTRL` for the PHY reset: the value written first (reset held),
/// then the same with `EXT_RESET` set releases it. On a gigabit chip
/// `GIGA_DIS` is cleared too (14.12, beyond Linux: a gigabit card must not
/// keep a 10/100-only PHY that someone before us asked for).
#[must_use]
pub const fn gphy_reset(current: u32, chip: Chip) -> u32 {
    let mut clear = GPHY_CTRL_EXT_RESET | GPHY_CTRL_PHY_IDDQ | GPHY_CTRL_GATE_25M_EN | GPHY_CTRL_PWDOWN_HW | GPHY_CTRL_CLS;
    if chip.gigabit() {
        clear |= GPHY_CTRL_GIGA_DIS;
    }
    (current & !clear) | GPHY_CTRL_SEL_ANA_RST | GPHY_CTRL_HIB_EN | GPHY_CTRL_HIB_PULSE
}

/// `MII_ADVERTISE` and `MII_CTRL1000` for auto-negotiation of everything
/// the chip can (`atl1c_phy_setup_adv` with `ADVERTISED_Autoneg`).
#[must_use]
pub const fn advertise(chip: Chip) -> (u16, u16) {
    (ADVERTISE_DEFAULT, if chip.gigabit() { ADVERTISE_1000 } else { 0 })
}

/// Speed (Mbit/s) and full duplex from `MII_GIGA_PSSR`; `None` — not
/// resolved yet.
#[must_use]
pub const fn link_from_pssr(pssr: u16) -> Option<(u16, bool)> {
    if pssr & 0x0800 == 0 {
        return None;
    }
    let speed = match pssr & 0xC000 {
        0x8000 => 1000,
        0x4000 => 100,
        0x0000 => 10,
        _ => return None,
    };
    Some((speed, pssr & 0x2000 != 0))
}

/// The PHY registers that tell why a link came up at the speed it did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhyLinkRegs {
    pub bmcr: u16,
    pub advertise: u16,
    pub ctrl1000: u16,
    pub lpa: u16,
    pub stat1000: u16,
    pub pssr: u16,
}

/// Why a gigabit chip's link is (or is not) at 1000 Mbit/s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeedWhy {
    /// 1000 Mbit/s, or a fast-Ethernet chip: nothing to explain.
    Expected,
    /// Our `MII_CTRL1000` lost the 1000BASE-T bits (written while the PHY
    /// hibernated, or reset by someone): advertise again and restart.
    NotAdvertised,
    /// The partner does not offer 1000BASE-T (a 100M switch port, or it
    /// sees only two pairs).
    PartnerSlow,
    /// Both offer 1000BASE-T, the PHY settled lower: a downshift after
    /// failed gigabit training (two-pair or damaged cable, bad contact).
    Downshift,
}

impl SpeedWhy {
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Expected => "as negotiated",
            Self::NotAdvertised => "we did not advertise 1000BASE-T (MII_CTRL1000 lost its bits)",
            Self::PartnerSlow => "the partner does not offer 1000BASE-T (100M port, or a cable with two pairs)",
            Self::Downshift => "both sides offer 1000BASE-T, the PHY settled lower (downshift: cable with two pairs, damaged or badly seated)",
        }
    }
}

/// `MII_CTRL1000` 1000BASE-T full/half advertised.
const CTRL1000_1000: u16 = 0x0300;
/// `MII_STAT1000`: the partner advertises 1000BASE-T full/half.
const STAT1000_LP_1000: u16 = 0x0C00;

/// Explain the speed a link came up at.
#[must_use]
pub const fn speed_why(chip: Chip, speed: u16, regs: &PhyLinkRegs) -> SpeedWhy {
    if !chip.gigabit() || speed >= 1000 {
        SpeedWhy::Expected
    } else if regs.ctrl1000 & CTRL1000_1000 == 0 {
        SpeedWhy::NotAdvertised
    } else if regs.stat1000 & STAT1000_LP_1000 == 0 {
        SpeedWhy::PartnerSlow
    } else {
        SpeedWhy::Downshift
    }
}

/// After a link change (`atl1c_post_phy_linkchg`): debug-port writes.
/// `cable` — `CLDCTRL6` (read by the caller on L1d v2.0 only), `patch` —
/// the board is in the link-patch table.
#[must_use]
pub fn post_link_ops(chip: Chip, speed: u16, patch: bool, cable: Option<u16>) -> [Option<(u16, u16)>; 3] {
    let adjust = chip.l1d_generation() && patch;
    let mut ops = [None; 3];
    if speed != 0 {
        // "az with brcm, half-amp": the energy-detect value by cable length.
        if let (Chip::L1d2, Some(cldctrl6)) = (chip, cable) {
            let length = cldctrl6 & CLDCTRL6_CAB_LEN_MASK;
            let value = if length > CLDCTRL6_CAB_LEN_SHORT { AZ_ANADECT_LONG } else { AZ_ANADECT_DEF };
            ops[0] = Some((MIIDBG_AZ_ANADECT, value));
        }
        if adjust && speed == 100 {
            ops[1] = Some((MIIDBG_MSE16DB, L1D_MSE16DB_UP));
            ops[2] = Some((MIIDBG_SYSMODCTRL, L1D_SYSMODCTRL_IECHOADJ_DEF));
        }
    } else if adjust {
        ops[1] = Some((MIIDBG_SYSMODCTRL, SYSMODCTRL_IECHOADJ_DEF));
        ops[2] = Some((MIIDBG_MSE16DB, L1D_MSE16DB_DOWN));
    }
    ops
}

/// Boards that get the link patch (`plats[]`: device, PCI revision,
/// subsystem vendor and device).
const LINK_PATCH: &[(u16, u8, u16, u16)] = &[
    (0x2060, 0xC1, 0x1019, 0x8152),
    (0x2060, 0xC1, 0x1019, 0x2060),
    (0x2060, 0xC1, 0x1019, 0xE000),
    (0x2062, 0xC0, 0x1019, 0x8152),
    (0x2062, 0xC0, 0x1019, 0x2062),
    (0x2062, 0xC0, 0x1458, 0xE000),
    (0x2062, 0xC1, 0x1019, 0x8152),
    (0x2062, 0xC1, 0x1019, 0x2062),
    (0x2062, 0xC1, 0x1458, 0xE000),
    (0x2062, 0xC1, 0x1565, 0x2802),
    (0x2062, 0xC1, 0x1565, 0x2801),
    (0x1073, 0xC0, 0x1019, 0x8151),
    (0x1073, 0xC0, 0x1019, 0x1073),
    (0x1073, 0xC0, 0x1458, 0xE000),
    (0x1083, 0xC0, 0x1458, 0xE000),
    (0x1083, 0xC0, 0x1019, 0x8151),
    (0x1083, 0xC0, 0x1019, 0x1083),
    (0x1083, 0xC0, 0x1462, 0x7680),
    (0x1083, 0xC0, 0x1565, 0x2803),
];

/// Is this board in Linux's link-patch table (`atl1c_patch_assign`).
#[must_use]
pub fn link_patch(device: u16, revision: u8, sub_vendor: u16, sub_device: u16) -> bool {
    LINK_PATCH.contains(&(device, revision, sub_vendor, sub_device))
}

// ---------------------------------------------------------------------------
// MAC, queues, DMA, power management
// ---------------------------------------------------------------------------

pub const MAC_CTRL_TX_EN: u32 = 1 << 0;
pub const MAC_CTRL_RX_EN: u32 = 1 << 1;
const MAC_CTRL_TX_FLOW: u32 = 1 << 2;
const MAC_CTRL_RX_FLOW: u32 = 1 << 3;
const MAC_CTRL_DUPLX: u32 = 1 << 5;
const MAC_CTRL_ADD_CRC: u32 = 1 << 6;
const MAC_CTRL_PAD: u32 = 1 << 7;
const MAC_CTRL_PRMLEN_SHIFT: u32 = 10;
const MAC_CTRL_PRMLEN_MASK: u32 = 0xF << MAC_CTRL_PRMLEN_SHIFT;
const MAC_CTRL_SPEED_SHIFT: u32 = 20;
const MAC_CTRL_SPEED_MASK: u32 = 3 << MAC_CTRL_SPEED_SHIFT;
const MAC_CTRL_MC_ALL_EN: u32 = 1 << 25;
const MAC_CTRL_BC_EN: u32 = 1 << 26;
const MAC_CTRL_SINGLE_PAUSE_EN: u32 = 1 << 28;
const MAC_CTRL_HASH_ALG_CRC32: u32 = 1 << 29;
pub const MAC_CTRL_SPEED_MODE_SW: u32 = 1 << 30;

/// `MAC_CTRL` after `atl1c_start_mac` for the resolved link: everything on,
/// broadcast and all multicast (mDNS, LLMNR, WSD — the hash table stays
/// empty, as `RCTL.MPE` on the Intel cards).
#[must_use]
pub const fn mac_ctrl_start(current: u32, speed: u16, full_duplex: bool) -> u32 {
    let coded: u32 = if speed == 1000 { 2 } else { 1 };
    let mut v = current
        | MAC_CTRL_TX_EN
        | MAC_CTRL_TX_FLOW
        | MAC_CTRL_RX_EN
        | MAC_CTRL_RX_FLOW
        | MAC_CTRL_ADD_CRC
        | MAC_CTRL_PAD
        | MAC_CTRL_BC_EN
        | MAC_CTRL_MC_ALL_EN
        | MAC_CTRL_SINGLE_PAUSE_EN
        | MAC_CTRL_HASH_ALG_CRC32;
    v = if full_duplex { v | MAC_CTRL_DUPLX } else { v & !MAC_CTRL_DUPLX };
    v = (v & !MAC_CTRL_SPEED_MASK) | (coded << MAC_CTRL_SPEED_SHIFT);
    (v & !MAC_CTRL_PRMLEN_MASK) | (7 << MAC_CTRL_PRMLEN_SHIFT)
}

/// `TXQ_CTRL` (`L1C_TXQ_CFGV`/`L2CB_TXQ_CFGV`): TPD burst 5, enhanced mode,
/// 802.3 length check, IP options, TXF burst 0x200 (0x40 on L2cb).
#[must_use]
pub const fn txq_ctrl(chip: Chip) -> u32 {
    let burst: u32 = if matches!(chip, Chip::L2cB | Chip::L2cB2) { 0x40 } else { 0x200 };
    5 | (1 << 4) | (1 << 6) | (1 << 7) | (burst << 16)
}

/// `RXQ_CTRL` before the enable bit: RFD burst 8; the gigabit chips except
/// AR8151 v2.0 limit ASPM throughput to 100M (`atl1c_configure_rx`).
#[must_use]
pub const fn rxq_ctrl(chip: Chip, device: u16) -> u32 {
    let mut v = 8 << 20;
    if !matches!(chip, Chip::L1d2) && device & 1 != 0 {
        v |= 3;
    }
    v
}

/// DMA read block from the PCIe Max Read Request Size in bytes
/// (`atl1c_configure_tx`: never above 1024, never below 512 — below it Linux
/// raises the MRRS to 512 and so must the caller: see the bool).
#[must_use]
pub const fn dmar_block(mrrs: u32) -> (u32, bool) {
    let from_mrrs = mrrs >> 8;
    let block = if from_mrrs < 3 { from_mrrs } else { 3 };
    if block < 2 { (2, true) } else { (block, false) }
}

/// `DMA_CTRL`: out-of-order reads, data before descriptors, read block,
/// default read/write delays.
#[must_use]
pub const fn dma_ctrl(block: u32) -> u32 {
    4 | (1 << 10) | ((block & 7) << 4) | (4 << 16) | (15 << 11)
}

// PM_CTRL fields.
const PM_CTRL_ASPM_L1_EN: u32 = 1 << 3;
const PM_CTRL_SERDES_L1_EN: u32 = 1 << 4;
const PM_CTRL_SERDES_PLL_L1_EN: u32 = 1 << 5;
const PM_CTRL_SERDES_PD_EX_L1: u32 = 1 << 6;
const PM_CTRL_SERDES_BUFS_RX_L1_EN: u32 = 1 << 7;
const PM_CTRL_ASPM_L0S_EN: u32 = 1 << 12;
const PM_CTRL_CLK_SWH_L1: u32 = 1 << 13;
const PM_CTRL_RCVR_WT_TIMER: u32 = 1 << 15;
const PM_CTRL_L1_ENTRY_SHIFT: u32 = 16;
const PMCTRL_TXL1_AFTER_L0S: u32 = 1 << 19;
const PM_CTRL_PM_REQ_TIMER_SHIFT: u32 = 20;
pub const PM_CTRL_L0S_BUFSRX_EN: u32 = 1 << 28;
const PM_CTRL_SA_DLY_EN: u32 = 1 << 29;
const PM_CTRL_MAC_ASPM_CHK: u32 = 1 << 30;
const PM_CTRL_HOTRST: u32 = 1 << 31;

/// `PM_CTRL` as `atl1c_set_aspm` computes it for `speed` (0 — no link).
/// `allow` — the L0s/L1 support flags; this driver passes `false` for good
/// (see the kernel driver: the ASPM work-around), which is what Linux's
/// `atl1c_disable_l0s_l1` does at probe and at down.
#[must_use]
pub const fn pm_ctrl(current: u32, chip: Chip, speed: u16, allow: bool) -> u32 {
    let mut v = current & !(PM_CTRL_ASPM_L1_EN | PM_CTRL_ASPM_L0S_EN | PM_CTRL_MAC_ASPM_CHK);
    let fast = speed == 1000 || speed == 100;
    if matches!(chip, Chip::L2cB2 | Chip::L1d2) {
        v &= !PMCTRL_TXL1_AFTER_L0S;
        let timer = if fast { 4 } else { 1 };
        v = (v & !(7 << PM_CTRL_L1_ENTRY_SHIFT)) | (timer << PM_CTRL_L1_ENTRY_SHIFT);
    } else {
        let timer = if !fast {
            1
        } else if matches!(chip, Chip::L2cB) {
            7
        } else {
            0xF
        };
        v = (v & !(0xF << PM_CTRL_L1_ENTRY_SHIFT)) | (timer << PM_CTRL_L1_ENTRY_SHIFT);
    }
    if allow && speed != 0 {
        v |= PM_CTRL_ASPM_L0S_EN | PM_CTRL_MAC_ASPM_CHK;
    }
    if allow {
        v |= PM_CTRL_ASPM_L1_EN | PM_CTRL_MAC_ASPM_CHK;
    }
    if chip.l1d_generation() {
        v = (v & !(0xF << PM_CTRL_PM_REQ_TIMER_SHIFT)) | (0xF << PM_CTRL_PM_REQ_TIMER_SHIFT);
        v |= PM_CTRL_RCVR_WT_TIMER | PM_CTRL_SERDES_PD_EX_L1 | PM_CTRL_CLK_SWH_L1;
        v &= !(PM_CTRL_SERDES_L1_EN
            | PM_CTRL_SERDES_PLL_L1_EN
            | PM_CTRL_SERDES_BUFS_RX_L1_EN
            | PM_CTRL_SA_DLY_EN
            | PM_CTRL_HOTRST);
        if speed == 0 || matches!(chip, Chip::L2cB) {
            v &= !PM_CTRL_ASPM_L0S_EN;
        }
    } else {
        v &= !(0xF << PM_CTRL_L1_ENTRY_SHIFT);
        if speed != 0 {
            v |= PM_CTRL_SERDES_L1_EN | PM_CTRL_SERDES_PLL_L1_EN | PM_CTRL_SERDES_BUFS_RX_L1_EN;
            v &= !(PM_CTRL_SERDES_PD_EX_L1 | PM_CTRL_CLK_SWH_L1 | PM_CTRL_ASPM_L0S_EN | PM_CTRL_ASPM_L1_EN);
        } else {
            v |= PM_CTRL_CLK_SWH_L1;
            v &= !(PM_CTRL_SERDES_L1_EN | PM_CTRL_SERDES_PLL_L1_EN | PM_CTRL_SERDES_BUFS_RX_L1_EN | PM_CTRL_ASPM_L0S_EN);
        }
    }
    v
}

/// Do the ASPM bits of `PM_CTRL` let the link enter L0s or L1.
#[must_use]
pub const fn aspm_on(pm_ctrl: u32) -> bool {
    pm_ctrl & (PM_CTRL_ASPM_L0S_EN | PM_CTRL_ASPM_L1_EN) != 0
}

// ---------------------------------------------------------------------------
// Station address, EEPROM/OTP
// ---------------------------------------------------------------------------

/// The address in `MAC_STA_ADDR` (`atl1c_read_current_addr`).
#[must_use]
pub const fn mac_from_sta(low: u32, high: u32) -> [u8; 6] {
    let l = low.to_be_bytes();
    let h = (high as u16).to_be_bytes();
    [h[0], h[1], l[0], l[1], l[2], l[3]]
}

/// The two `MAC_STA_ADDR` words for an address (`atl1c_hw_set_mac_addr`).
#[must_use]
pub const fn sta_from_mac(mac: [u8; 6]) -> (u32, u32) {
    (u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]), u16::from_be_bytes([mac[0], mac[1]]) as u32)
}

/// `is_valid_ether_addr`: not zero, not multicast (broadcast included).
#[must_use]
pub const fn valid_mac(mac: [u8; 6]) -> bool {
    let zero = mac[0] == 0 && mac[1] == 0 && mac[2] == 0 && mac[3] == 0 && mac[4] == 0 && mac[5] == 0;
    !zero && mac[0] & 1 == 0
}

/// An EEPROM or OTP is fitted (`atl1c_check_eeprom_exist`).
#[must_use]
pub const fn eeprom_exists(twsi_debug: u32, master_ctrl: u32) -> bool {
    twsi_debug & TWSI_DEBUG_DEV_EXIST != 0 || master_ctrl & MASTER_CTRL_OTP_SEL != 0
}

/// The OTP clock must be on during the load (L1c/L2c only).
#[must_use]
pub const fn otp_clock_needed(chip: Chip) -> bool {
    matches!(chip, Chip::L1c | Chip::L2c)
}

/// The PHY supply is raised during the load (L2cb only).
#[must_use]
pub const fn raise_voltage(chip: Chip) -> bool {
    matches!(chip, Chip::L2cB | Chip::L2cB2)
}

/// TWSI polls of 10 ms for the software-started load (`AT_TWSI_EEPROM_TIMEOUT`).
pub const TWSI_POLLS: u32 = 100;

/// `EEPROM_CTRL` to read the dword at `offset` (`atl1c_read_eeprom`).
#[must_use]
pub const fn eeprom_read_ctrl(offset: u32) -> u32 {
    (offset & 0x3FF) << 16
}

/// The dword `atl1c_read_eeprom` returns from `EEPROM_CTRL` (with `RW`
/// set) and `EEPROM_DATA_LO`.
#[must_use]
pub const fn eeprom_value(ctrl: u32, data_lo: u32) -> u32 {
    (((ctrl & 0xFFFF) << 16) | (data_lo >> 16)).swap_bytes()
}

// ---------------------------------------------------------------------------
// Descriptors
// ---------------------------------------------------------------------------

/// Bytes of a free-buffer descriptor (only the address).
pub const RFD_SIZE: usize = 8;
/// Bytes of a receive-result descriptor.
pub const RRD_SIZE: usize = 16;
/// Bytes of a transmit descriptor.
pub const TPD_SIZE: usize = 16;
/// The receive buffer size told to the card (`RX_BUF_SIZE`): a 1518-byte
/// frame with VLAN tag, rounded up to 8.
pub const RX_BUF_SIZE: u32 = 1536;
/// `REG_MTU`: 1500 + header + VLAN + FCS.
pub const MTU_VALUE: u32 = 1500 + 14 + 4 + 4;

const RRS_RFD_CNT_SHIFT: u32 = 16;
const RRS_RFD_INDEX_SHIFT: u32 = 20;
const RRS_PKT_SIZE_MASK: u32 = 0x3FFF;
const RRS_RX_ERR_SUM: u32 = 1 << 20;
const RRS_802_3_LEN_ERR: u32 = 1 << 30;
pub const RRS_RXD_UPDATED: u32 = 1 << 31;
const TPD_EOP: u32 = 1 << 31;

/// What a receive-result descriptor says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rx {
    /// Not written yet.
    Empty,
    /// A frame of `len` bytes (FCS cut) in buffer `index`.
    Frame { index: usize, len: usize },
    /// Written, dropped (error, several buffers, wrong length) — buffer
    /// `index` goes back to the card.
    Bad { index: usize },
}

/// Read `word0` and `word3` of a result descriptor; `ring` — RFD count,
/// `max` — the largest frame the stack takes.
#[must_use]
pub const fn rx_status(word0: u32, word3: u32, ring: usize, max: usize) -> Rx {
    if word3 & RRS_RXD_UPDATED == 0 {
        return Rx::Empty;
    }
    let index = ((word0 >> RRS_RFD_INDEX_SHIFT) & 0x0FFF) as usize % ring;
    let buffers = (word0 >> RRS_RFD_CNT_SHIFT) & 0xF;
    let length = (word3 & RRS_PKT_SIZE_MASK) as usize;
    if word3 & (RRS_RX_ERR_SUM | RRS_802_3_LEN_ERR) != 0 || buffers != 1 || length < 14 + 4 || length - 4 > max {
        return Rx::Bad { index };
    }
    Rx::Frame { index, len: length - 4 }
}

/// The transmit descriptor for one whole frame: `[buffer_len | vlan << 16 |
/// word1 << 32, buffer_addr]` with only `EOP` in `word1`.
#[must_use]
pub const fn tpd(buffer: u64, length: usize) -> [u64; 2] {
    [(length as u64 & 0xFFFF) | ((TPD_EOP as u64) << 32), buffer]
}

/// Can slot `next` take a frame, given the card's consumer index: one slot
/// always stays empty, so a full ring is not mistaken for an empty one.
#[must_use]
pub const fn tx_free(next: usize, consumer: u16, ring: usize) -> bool {
    (next + 1) % ring != consumer as usize % ring
}

/// The `MB_RFD0_PROD_IDX` value after the card's slot `index` was read.
/// The producer is the next slot software would fill, and every slot keeps
/// its own buffer for good: the slot just read becomes the one empty slot
/// the card may not use (a full ring must not look empty), and the slot
/// before it — already holding its buffer — goes to the card.
#[must_use]
pub const fn rfd_producer_after(index: usize, ring: usize) -> u32 {
    (index % ring) as u32
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    #[test]
    fn mdio_words() {
        // Read of PHYSID1 at 25/4: preamble suppress, start, read, reg 2.
        assert_eq!(mdio_read(MII_PHYSID1, MDIO_CLK_25_4), 0x00E2_0000);
        // The hibernating L1d v2.0 reads with the slow clock (sel 7).
        assert_eq!(mdio_read(MII_PHYSID1, mdio_clock(Chip::L1d2, true)), 0x07E2_0000);
        assert_eq!(mdio_clock(Chip::L1d2, false), MDIO_CLK_25_4);
        assert_eq!(mdio_clock(Chip::L1d, true), MDIO_CLK_25_4);
        // Write BMCR = 0x9200.
        assert_eq!(mdio_write(MII_BMCR, BMCR_AUTONEG_RESET, 0), 0x00C0_9200);
        // Extension: device 7, register 0x3C; write of 0 with MODE_EXT.
        assert_eq!(mdio_extn(MIIEXT_ANEG, MIIEXT_LOCAL_EEEADV), 0x0007_003C);
        assert_eq!(mdio_ext_write(0, 0), 0x40C0_0000);
        assert_eq!(mdio_ext_read(0), 0x40E0_0000);
        // Done only when neither BUSY nor START is set.
        assert_eq!(mdio_done(0x0000_1234), Some(0x1234));
        assert_eq!(mdio_done(MDIO_CTRL_BUSY | 0x1234), None);
        assert_eq!(mdio_done(0x0080_0000), None);
    }

    #[test]
    fn phy_sequences_per_chip() {
        // AR8151 (Roman's 1969:1083): Linux writes the L1d power-saving value
        // and the plain SYSMODCTRL default at reset — the L1d SYSMODCTRL
        // value belongs to the 100M link patch, not here.
        let l1d2 = phy_reset_ops(Chip::L1d2);
        assert_eq!(l1d2[0], PhyOp::Dbg(MIIDBG_LEGCYPS, 0x129D));
        assert_eq!(l1d2[1], PhyOp::Dbg(MIIDBG_SYSMODCTRL, 0x88BB));
        assert!(l1d2.contains(&PhyOp::MacClear(REG_LPI_CTRL, LPI_CTRL_EN)));
        assert_eq!(*l1d2.last().expect("ops"), PhyOp::Dbg(MIIDBG_TST100BTCFG, 0xE1AC));
        // EEE is switched off on L1d and L2cb v2.0, not on L1c or L2cb v1.1.
        let eee_off = |c| phy_reset_ops(c).iter().any(|op| matches!(op, PhyOp::Ext(MIIEXT_ANEG, MIIEXT_LOCAL_EEEADV, 0)));
        assert!(eee_off(Chip::L1d) && eee_off(Chip::L1d2) && eee_off(Chip::L2cB2));
        assert!(!eee_off(Chip::L1c) && !eee_off(Chip::L2c) && !eee_off(Chip::L2cB));
        // L2cb v1.1 switches the clock first.
        assert!(matches!(phy_reset_ops(Chip::L2cB)[0], PhyOp::DbgModify { reg: MIIDBG_CFGLPSPD, .. }));
        assert_eq!(phy_reset_ops(Chip::L1c)[0], PhyOp::Dbg(MIIDBG_LEGCYPS, 0x36DD));
        // Every sequence ends with the four common analog values.
        for chip in [Chip::L1c, Chip::L2c, Chip::L2cB, Chip::L2cB2, Chip::L1d, Chip::L1d2] {
            let ops = phy_reset_ops(chip);
            assert_eq!(ops[ops.len() - 4], PhyOp::Dbg(MIIDBG_ANACTRL, ANACTRL_DEF), "{chip:?}");
        }
    }

    #[test]
    fn gphy_reset_value() {
        // From a powered-down PHY with LED mode and PLL-on: those cleared,
        // analog reset + hibernation on, reset still held.
        let v = gphy_reset(GPHY_CTRL_PWDOWN_HW | GPHY_CTRL_PHY_IDDQ | GPHY_CTRL_CLS | GPHY_CTRL_EXT_RESET | (1 << 18), Chip::L1d2);
        assert_eq!(v, GPHY_CTRL_SEL_ANA_RST | GPHY_CTRL_HIB_EN | GPHY_CTRL_HIB_PULSE | (1 << 18));
        assert_eq!(v & GPHY_CTRL_EXT_RESET, 0);
        // 14.12: a gigabit chip loses GIGA_DIS, a fast-Ethernet one keeps it.
        assert_eq!(gphy_reset(GPHY_CTRL_GIGA_DIS, Chip::L1d2) & GPHY_CTRL_GIGA_DIS, 0);
        assert_eq!(gphy_reset(GPHY_CTRL_GIGA_DIS, Chip::L1c) & GPHY_CTRL_GIGA_DIS, 0);
        assert_ne!(gphy_reset(GPHY_CTRL_GIGA_DIS, Chip::L2cB2) & GPHY_CTRL_GIGA_DIS, 0);
    }

    #[test]
    fn why_not_gigabit() {
        let ours = PhyLinkRegs { ctrl1000: 0x0300, advertise: 0x0DE0, ..PhyLinkRegs::default() };
        assert_eq!(speed_why(Chip::L1d2, 1000, &ours), SpeedWhy::Expected);
        assert_eq!(speed_why(Chip::L2cB2, 100, &ours), SpeedWhy::Expected);
        assert_eq!(speed_why(Chip::L1d2, 100, &PhyLinkRegs { ctrl1000: 0, ..ours }), SpeedWhy::NotAdvertised);
        assert_eq!(speed_why(Chip::L1d2, 100, &ours), SpeedWhy::PartnerSlow);
        assert_eq!(speed_why(Chip::L1d2, 100, &PhyLinkRegs { stat1000: 0x3C00, ..ours }), SpeedWhy::Downshift);
    }

    #[test]
    fn advertisement_and_link() {
        assert_eq!(advertise(Chip::L1d2), (0x0DE0, 0x0300));
        assert_eq!(advertise(Chip::L2cB2), (0x0DE0, 0));
        assert_eq!(link_from_pssr(0xAC08), Some((1000, true)));
        assert_eq!(link_from_pssr(0x6C08), Some((100, true)));
        assert_eq!(link_from_pssr(0x4C08), Some((100, false)));
        assert_eq!(link_from_pssr(0x0808), Some((10, false)));
        assert_eq!(link_from_pssr(0xA408), None);
        assert_eq!(link_from_pssr(0xC800), None);
    }

    #[test]
    fn link_patch_and_post_link() {
        assert!(link_patch(0x1083, 0xC0, 0x1458, 0xE000));
        // Roman's ASUS: subsystem 1043:xxxx is not in the table.
        assert!(!link_patch(0x1083, 0xC0, 0x1043, 0x1477));
        assert!(!link_patch(0x1083, 0xC1, 0x1458, 0xE000));
        // L1d v2.0 up at 1000 on a long cable: the AZ value only.
        assert_eq!(post_link_ops(Chip::L1d2, 1000, false, Some(0x60)), [Some((MIIDBG_AZ_ANADECT, AZ_ANADECT_LONG)), None, None]);
        assert_eq!(post_link_ops(Chip::L1d2, 1000, false, Some(0x10)), [Some((MIIDBG_AZ_ANADECT, AZ_ANADECT_DEF)), None, None]);
        // Patched board at 100M: AZ, then the threshold and echo values.
        assert_eq!(
            post_link_ops(Chip::L1d2, 100, true, Some(0x10)),
            [
                Some((MIIDBG_AZ_ANADECT, AZ_ANADECT_DEF)),
                Some((MIIDBG_MSE16DB, L1D_MSE16DB_UP)),
                Some((MIIDBG_SYSMODCTRL, L1D_SYSMODCTRL_IECHOADJ_DEF))
            ]
        );
        assert_eq!(
            post_link_ops(Chip::L1d, 100, true, None),
            [None, Some((MIIDBG_MSE16DB, L1D_MSE16DB_UP)), Some((MIIDBG_SYSMODCTRL, L1D_SYSMODCTRL_IECHOADJ_DEF))]
        );
        assert_eq!(
            post_link_ops(Chip::L1d, 0, true, None),
            [None, Some((MIIDBG_SYSMODCTRL, SYSMODCTRL_IECHOADJ_DEF)), Some((MIIDBG_MSE16DB, L1D_MSE16DB_DOWN))]
        );
        assert_eq!(post_link_ops(Chip::L1c, 0, true, None), [None, None, None]);
        assert_eq!(post_link_ops(Chip::L1d, 1000, true, None), [None, None, None]);
    }

    #[test]
    fn mac_queue_dma_words() {
        // 1000 full from a register with SPEED_MODE_SW and garbage speed.
        let v = mac_ctrl_start(MAC_CTRL_SPEED_MODE_SW | (3 << 20), 1000, true);
        assert_eq!(v & (3 << 20), 2 << 20);
        assert_ne!(v & MAC_CTRL_DUPLX, 0);
        assert_eq!((v >> 10) & 0xF, 7);
        assert_ne!(v & MAC_CTRL_SPEED_MODE_SW, 0);
        let half = mac_ctrl_start(v, 100, false);
        assert_eq!(half & (3 << 20), 1 << 20);
        assert_eq!(half & MAC_CTRL_DUPLX, 0);
        assert_eq!(txq_ctrl(Chip::L1d2), 0x0200_00D5);
        assert_eq!(txq_ctrl(Chip::L2cB), 0x0040_00D5);
        assert_eq!(rxq_ctrl(Chip::L1d2, 0x1083), 0x0080_0000);
        assert_eq!(rxq_ctrl(Chip::L1d, 0x1073), 0x0080_0003);
        assert_eq!(rxq_ctrl(Chip::L2c, 0x1062), 0x0080_0000);
        // MRRS 512 (the usual BIOS value) gives the 512-byte block, not
        // the 1024 the first driver hard-coded.
        assert_eq!(dmar_block(512), (2, false));
        assert_eq!(dmar_block(4096), (3, false));
        assert_eq!(dmar_block(128), (2, true));
        assert_eq!(dma_ctrl(2), 0x0004_7C24);
    }

    #[test]
    fn aspm_word() {
        // The work-around: with L0s/L1 not allowed no ASPM bit is ever set,
        // at any speed and on any chip.
        for chip in [Chip::L1c, Chip::L2c, Chip::L2cB, Chip::L2cB2, Chip::L1d, Chip::L1d2] {
            for speed in [0, 10, 100, 1000] {
                assert!(!aspm_on(pm_ctrl(u32::MAX, chip, speed, false)), "{chip:?} {speed}");
            }
        }
        // Linux's own setting at 1000 on the L1d v2.0: L1 on, L0s on, L1
        // entry 16 µs, request timer 0xF, SerDes power-down in L1.
        let v = pm_ctrl(0, Chip::L1d2, 1000, true);
        assert!(aspm_on(v));
        assert_eq!((v >> 16) & 7, 4);
        assert_eq!((v >> 20) & 0xF, 0xF);
        assert_ne!(v & PM_CTRL_SERDES_PD_EX_L1, 0);
        // L2cb never gets L0s.
        assert_eq!(pm_ctrl(0, Chip::L2cB, 100, true) & PM_CTRL_ASPM_L0S_EN, 0);
        // L1c with link: SerDes L1 bits, both ASPM bits cleared again.
        let l1c = pm_ctrl(0, Chip::L1c, 1000, true);
        assert!(!aspm_on(l1c));
        assert_ne!(l1c & PM_CTRL_SERDES_L1_EN, 0);
    }

    #[test]
    fn station_address_and_eeprom() {
        let mac = [0x00, 0x0B, 0x6A, 0xF6, 0x00, 0xDC];
        // The Linux comment: 00-0B-6A-F6-00-DC -> 0: 6AF600DC 1: 000B.
        assert_eq!(sta_from_mac(mac), (0x6AF6_00DC, 0x0000_000B));
        assert_eq!(mac_from_sta(0x6AF6_00DC, 0xFFFF_000B), mac);
        assert!(valid_mac(mac));
        assert!(!valid_mac([0; 6]));
        assert!(!valid_mac([0xFF; 6]));
        assert!(!valid_mac([0x01, 0, 0x5E, 0, 0, 1]));
        assert!(eeprom_exists(TWSI_DEBUG_DEV_EXIST, 0));
        assert!(eeprom_exists(0, MASTER_CTRL_OTP_SEL));
        assert!(!eeprom_exists(0, 0));
        assert!(otp_clock_needed(Chip::L1c) && !otp_clock_needed(Chip::L1d2));
        assert!(raise_voltage(Chip::L2cB2) && !raise_voltage(Chip::L1d2));
        assert_eq!(eeprom_read_ctrl(0x10), 0x0010_0000);
        assert_eq!(eeprom_value(0x8000_AABB, 0xCCDD_0000), 0xDDCC_BBAA);
    }

    /// A receiving card: `RFD` slots it may fill are `[consumer, producer)`;
    /// it writes results in order to the `RRD` ring.
    struct Card {
        consumer: usize,
        producer: usize,
        rrd_next: usize,
        n: usize,
    }

    impl Card {
        fn deliver(&mut self, rrd: &mut [[u32; 4]], len: u32, error: bool) -> bool {
            if self.consumer == self.producer {
                return false; // RFD underrun (ISR_RFD0_UR)
            }
            let index = self.consumer as u32;
            rrd[self.rrd_next] =
                [(index << 20) | (1 << 16), 0, 0, (len + 4) | RRS_RXD_UPDATED | if error { RRS_RX_ERR_SUM } else { 0 }];
            self.consumer = (self.consumer + 1) % self.n;
            self.rrd_next = (self.rrd_next + 1) % self.n;
            true
        }
    }

    #[test]
    fn receive_ring_model() {
        const N: usize = 8;
        let mut rrd = [[0u32; 4]; N];
        // Start: N - 1 buffers given (Linux fills all but one), producer N - 1.
        let mut card = Card { consumer: 0, producer: N - 1, rrd_next: 0, n: N };
        let mut next = 0;
        let mut got = Vec::new();
        for frame in 0..3 * N as u32 {
            assert!(card.deliver(&mut rrd, 60 + frame, false));
            match rx_status(rrd[next][0], rrd[next][3], N, 1514) {
                Rx::Frame { index, len } => {
                    got.push(len);
                    card.producer = rfd_producer_after(index, N) as usize;
                }
                other => panic!("{other:?}"),
            }
            rrd[next][3] = 0;
            next = (next + 1) % N;
        }
        assert_eq!(got, (0..3 * N).map(|f| 60 + f).collect::<Vec<_>>());
        // The driver falls behind: the card fills what it owns and stops.
        let mut taken = 0;
        while card.deliver(&mut rrd, 100, false) {
            taken += 1;
        }
        assert_eq!(taken, N - 1);
        for _ in 0..N - 1 {
            let Rx::Frame { index, len: 100 } = rx_status(rrd[next][0], rrd[next][3], N, 1514) else { panic!() };
            card.producer = rfd_producer_after(index, N) as usize;
            rrd[next][3] = 0;
            next = (next + 1) % N;
        }
        assert_eq!(rx_status(rrd[next][0], rrd[next][3], N, 1514), Rx::Empty);
        // An error frame between good ones keeps the buffer index.
        assert!(card.deliver(&mut rrd, 70, true));
        assert!(card.deliver(&mut rrd, 71, false));
        assert!(matches!(rx_status(rrd[next][0], rrd[next][3], N, 1514), Rx::Bad { .. }));
        assert!(matches!(rx_status(rrd[(next + 1) % N][0], rrd[(next + 1) % N][3], N, 1514), Rx::Frame { len: 71, .. }));
    }

    #[test]
    fn bad_results() {
        let ok = |len: u32| (len + 4) | RRS_RXD_UPDATED;
        let word0 = (5 << 20) | (1 << 16);
        assert_eq!(rx_status(word0, ok(64), 8, 1514), Rx::Frame { index: 5, len: 64 });
        // Two buffers for one frame: not taken.
        assert_eq!(rx_status((5 << 20) | (2 << 16), ok(64), 8, 1514), Rx::Bad { index: 5 });
        assert_eq!(rx_status(word0, ok(64) | RRS_802_3_LEN_ERR, 8, 1514), Rx::Bad { index: 5 });
        assert_eq!(rx_status(word0, ok(1515), 8, 1514), Rx::Bad { index: 5 });
        assert_eq!(rx_status(word0, ok(1514), 8, 1514), Rx::Frame { index: 5, len: 1514 });
        assert_eq!(rx_status(word0, ok(13), 8, 1514), Rx::Bad { index: 5 });
        assert_eq!(rx_status(word0, ok(64) & !RRS_RXD_UPDATED, 8, 1514), Rx::Empty);
    }

    #[test]
    fn transmit_ring_model() {
        const N: usize = 4;
        let [w0, addr] = tpd(0xABCD_0000, 60);
        assert_eq!(addr, 0xABCD_0000);
        assert_eq!(w0, 60 | (1 << 63));
        // Producer runs ahead of the 16-bit consumer, one slot kept empty.
        let (mut next, mut consumer) = (0usize, 0u16);
        for _round in 0..3 {
            for _ in 0..N - 1 {
                assert!(tx_free(next, consumer, N));
                next = (next + 1) % N;
            }
            assert!(!tx_free(next, consumer, N));
            consumer = (consumer + (N as u16 - 1)) % N as u16;
            assert!(tx_free(next, consumer, N));
        }
    }

    #[test]
    fn interrupt_masks() {
        assert_eq!(IMR_NORMAL_MASK, 0x0400_771C);
        assert_eq!(IMR_OURS & ISR_TX_PKT_0, 0);
        assert_ne!(IMR_OURS & ISR_RX_PKT_0, 0);
        assert_eq!(ISR_ERROR & IMR_OURS, ISR_ERROR);
    }
}
