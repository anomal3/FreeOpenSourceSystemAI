//! The register map of a Yukon-2 (Linux `sky2.h`), re-typed with the Linux
//! names: only what the kernel driver touches. Port-relative registers are
//! given for port 0 (the driver runs the first port of a card); [`sk_reg`]
//! and friends place them for another port or queue.

// ---- Control/status block (bank 0) ----
pub const B0_CTST: usize = 0x0004;
pub const B0_POWER_CTRL: usize = 0x0007;
pub const B0_ISRC: usize = 0x0008;
pub const B0_IMSK: usize = 0x000c;
pub const B0_HWE_ISRC: usize = 0x0010;
pub const B0_HWE_IMSK: usize = 0x0014;
/// Special interrupt source: reading it masks the interrupt (Yukon-2).
pub const B0_Y2_SP_ISRC2: usize = 0x001c;
/// "Enter ISR": the sources, without side effects on the mask.
pub const B0_Y2_SP_EISR: usize = 0x0024;
/// "Leave ISR": reading it unmasks the interrupt again.
pub const B0_Y2_SP_LISR: usize = 0x0028;
/// Interrupt control: 2 re-arms after a source read that was not ours.
pub const B0_Y2_SP_ICR: usize = 0x002c;

pub const B2_MAC_1: usize = 0x0100;
pub const B2_PMD_TYP: usize = 0x0119;
pub const B2_MAC_CFG: usize = 0x011a;
pub const B2_CHIP_ID: usize = 0x011b;
/// Size of the on-chip RAM buffer in 4 KiB blocks (0: none).
pub const B2_E_0: usize = 0x011c;
pub const B2_Y2_CLK_GATE: usize = 0x011d;
pub const B2_Y2_HW_RES: usize = 0x011e;
pub const B2_Y2_CLK_CTRL: usize = 0x0120;
pub const B2_TI_CTRL: usize = 0x0138;
pub const B2_TST_CTRL1: usize = 0x0158;
pub const B2_GP_IO: usize = 0x015c;
pub const B2_I2C_IRQ: usize = 0x0168;
pub const Y2_PEX_PHY_DATA: usize = 0x0170;
pub const B3_RI_CTRL: usize = 0x01a0;
pub const B3_RI_WTO_R1: usize = 0x0190;
pub const B28_DPT_CTRL: usize = 0x0e08;
pub const GMAC_TI_ST_CTRL: usize = 0x0e18;
pub const CPU_WDOG: usize = 0x0e48;
pub const HCU_CCSR: usize = 0x0e68;
pub const B28_Y2_ASF_STAT_CMD: usize = 0x0e68;

/// PCI configuration space mirrored in the register window.
pub const Y2_CFG_SPC: usize = 0x1c00;
/// PCI Express AER capability mirrored in the register window.
pub const Y2_CFG_AER: usize = 0x1d00;

// PCI configuration registers of the chip (offsets inside `Y2_CFG_SPC`).
pub const PCI_STATUS: usize = 0x06;
pub const PCI_DEV_REG1: usize = 0x40;
pub const PCI_DEV_REG3: usize = 0x80;
pub const PCI_DEV_REG4: usize = 0x84;
pub const PCI_DEV_REG5: usize = 0x88;
pub const PCI_CFG_REG_1: usize = 0x94;
pub const PSM_CONFIG_REG3: usize = 0x164;
pub const PSM_CONFIG_REG4: usize = 0x168;
pub const PCI_LDO_CTRL: usize = 0xbc;
/// `PCI_ERR_UNCOR_STATUS` inside the AER capability.
pub const PCI_ERR_UNCOR_STATUS: usize = 0x04;
/// `PCI_STATUS_ERROR_BITS`: parity, system error, master/target aborts.
pub const PCI_STATUS_ERROR_BITS: u16 = 0xF900;

// PCI_DEV_REG1
pub const PCI_Y2_PHY1_COMA: u32 = 1 << 28;
pub const PCI_Y2_PHY1_POWD: u32 = 1 << 26;
// PCI_DEV_REG4 / REG5
pub const P_ASPM_CONTROL_MSK: u32 = (1 << 15) | (1 << 14) | (1 << 12) | (1 << 13);
pub const P_CTL_TIM_VMAIN_AV_MSK: u32 = 3 << 27;
// PCI_DEV_REG3 (Supreme)
pub const P_CLK_MACSEC_DIS: u32 = 1 << 17;
// PSM_CONFIG_REG4 (Optima)
pub const PSM_CONFIG_REG4_TIMER_PHY_LINK_DETECT_BASE: u32 = 4;
pub const PSM_CONFIG_REG4_RST_PHY_LINK_DETECT: u16 = 1 << 0;
/// `PHY_M_UNDOC1` in `PCI_LDO_CTRL` (Optima Prime A0, low-active PHY IRQ).
pub const PHY_M_UNDOC1: u16 = 1 << 7;
pub const PEX_DB_ACCESS: u32 = 1 << 30;

// B0_CTST
pub const Y2_HW_WOL_ON: u16 = 1 << 15;
pub const Y2_ASF_DISABLE: u16 = 1 << 12;
pub const Y2_LED_STAT_ON: u16 = 1 << 9;
pub const CS_ST_SW_IRQ: u8 = 1 << 7;
pub const CS_CL_SW_IRQ: u8 = 1 << 6;
pub const CS_MRST_CLR: u8 = 1 << 3;
pub const CS_RST_CLR: u8 = 1 << 1;
pub const CS_RST_SET: u8 = 1 << 0;

// B0_POWER_CTRL
pub const PC_VAUX_ENA: u8 = 1 << 7;
pub const PC_VCC_ENA: u8 = 1 << 5;
pub const PC_VAUX_OFF: u8 = 1 << 2;
pub const PC_VCC_ON: u8 = 1 << 1;

// Interrupt sources (B0_Y2_SP_ISRC2 / B0_IMSK)
pub const Y2_IS_HW_ERR: u32 = 1 << 31;
pub const Y2_IS_STAT_BMU: u32 = 1 << 30;
pub const Y2_IS_IRQ_SW: u32 = 1 << 25;
pub const Y2_IS_IRQ_PHY1: u32 = 1 << 4;
pub const Y2_IS_IRQ_MAC1: u32 = 1 << 3;
pub const Y2_IS_CHK_RX1: u32 = 1 << 2;
pub const Y2_IS_CHK_TXA1: u32 = 1 << 0;
pub const Y2_IS_BASE: u32 = Y2_IS_HW_ERR | Y2_IS_STAT_BMU;
pub const Y2_IS_PORT_1: u32 = Y2_IS_IRQ_PHY1 | Y2_IS_IRQ_MAC1 | Y2_IS_CHK_TXA1 | Y2_IS_CHK_RX1;
/// Errors of the first port and of the chip (`Y2_IS_ERROR`, port 1 half).
pub const Y2_IS_ERROR_1: u32 = Y2_IS_HW_ERR | Y2_IS_IRQ_MAC1 | Y2_IS_CHK_TXA1 | Y2_IS_CHK_RX1;

// Hardware error mask (B0_HWE_IMSK)
pub const Y2_IS_TIST_OV: u32 = 1 << 29;
pub const Y2_IS_MST_ERR: u32 = 1 << 27;
pub const Y2_IS_IRQ_STAT: u32 = 1 << 26;
pub const Y2_IS_PCI_EXP: u32 = 1 << 25;
pub const Y2_IS_PAR_RD1: u32 = 1 << 5;
pub const Y2_IS_PAR_WR1: u32 = 1 << 4;
pub const Y2_IS_PAR_MAC1: u32 = 1 << 3;
pub const Y2_IS_PAR_RX1: u32 = 1 << 2;
pub const Y2_IS_TCP_TXA1: u32 = 1 << 0;
/// Link 1 parity/length errors (`Y2_HWE_L1_MASK`).
pub const Y2_HWE_L1_MASK: u32 = 0x3F;
/// `Y2_HWE_ALL_MASK`: timestamp overflow, master error, status exception, both links.
pub const Y2_HWE_ALL_MASK: u32 = Y2_IS_TIST_OV | Y2_IS_MST_ERR | Y2_IS_IRQ_STAT | Y2_HWE_L1_MASK | (Y2_HWE_L1_MASK << 8);

// B2_Y2_CLK_GATE
pub const Y2_STATUS_LNK2_INAC: u8 = 1 << 7;
/// Every "disable" bit of both links (`Y2_*_CLK_LNK*_DIS`).
pub const Y2_CLK_GATE_ALL_DIS: u8 = 0x77;
// B2_Y2_HW_RES
pub const CFG_DUAL_MAC_MSK: u8 = 0x03;
// B2_Y2_CLK_CTRL
pub const Y2_CLK_DIV_DIS: u32 = 1 << 0;
// B2_TST_CTRL1
pub const TST_CFG_WRITE_ON: u8 = 1 << 1;
pub const TST_CFG_WRITE_OFF: u8 = 1 << 0;
// B2_GP_IO
pub const GLB_GPIO_STAT_RACE_DIS: u32 = 1 << 13;
// B2_TI_CTRL and the status timers
pub const TIM_START: u8 = 1 << 2;
pub const TIM_STOP: u8 = 1 << 1;
pub const TIM_CLR_IRQ: u8 = 1 << 0;
// B28_DPT_CTRL
pub const DPT_STOP: u32 = 1 << 0;
// GMAC_TI_ST_CTRL
pub const GMT_ST_STOP: u8 = 1 << 1;
pub const GMT_ST_CLR_IRQ: u8 = 1 << 0;
// B3_RI_CTRL
pub const RI_RST_CLR: u8 = 1 << 1;
pub const RI_CLR_RD_PERR: u16 = 1 << 9;
pub const RI_CLR_WR_PERR: u16 = 1 << 8;
/// `SK_RI_TO_53`: RAM interface timeout.
pub const SK_RI_TO_53: u8 = 36;
// ASF / HCU
pub const Y2_ASF_RESET: u8 = 1 << 3;
pub const HCU_CCSR_AHB_RST: u16 = 1 << 9;
pub const HCU_CCSR_CPU_RST_MODE: u16 = 1 << 8;
pub const HCU_CCSR_CPU_CLK_DIVIDE_MSK: u16 = 3 << 3;
pub const HCU_CCSR_UC_STATE_MSK: u16 = 3;

// ---- Per-port registers (port 0; `sk_reg` for port 1) ----
pub const TXA_CTRL: usize = 0x0210;
pub const TXA_ENA_ARB: u8 = 1 << 1;
pub const RSS_CFG: usize = 0x0248;
pub const HASH_ALL: u32 = 0x3f;
pub const LNK_LED_REG: usize = 0x0c3c;
pub const LINKLED_OFF: u8 = 0x01;
pub const LINKLED_ON: u8 = 0x02;
pub const LINKLED_LINKSYNC_OFF: u8 = 0x04;
pub const LINKLED_BLINK_OFF: u8 = 0x10;

pub const RX_GMF_CTRL_T: usize = 0x0c48;
pub const RX_GMF_FL_MSK: usize = 0x0c4c;
pub const RX_GMF_FL_THR: usize = 0x0c50;
pub const RX_GMF_FL_CTRL: usize = 0x0c52;
pub const RX_GMF_TR_THR: usize = 0x0c54;
pub const RX_GMF_UP_THR: usize = 0x0c58;
pub const RX_GMF_LP_THR: usize = 0x0c5a;
pub const TX_GMF_EA: usize = 0x0d40;
pub const TX_GMF_CTRL_T: usize = 0x0d48;

// RX_GMF_CTRL_T
pub const RX_TRUNC_ON: u32 = 1 << 27;
pub const RX_TRUNC_OFF: u32 = 1 << 26;
pub const RX_VLAN_STRIP_OFF: u32 = 1 << 24;
pub const RX_MACSEC_FLUSH_OFF: u32 = 1 << 22;
pub const GMF_RX_OVER_ON: u32 = 1 << 19;
pub const GMF_CLI_RX_FO: u8 = 1 << 5;
pub const GMF_OPER_ON: u32 = 1 << 3;
pub const GMF_RX_F_FL_ON: u32 = 1 << 7;
pub const GMF_RST_CLR: u8 = 1 << 1;
pub const RX_GMF_FL_THR_DEF: u16 = 0x0a;
// RX_GMF_FL_CTRL (Supreme)
pub const RX_IPV6_SA_MOB_ENA: u16 = 1 << 9;
pub const RX_IPV6_DA_MOB_ENA: u16 = 1 << 7;
// TX_GMF_CTRL_T
pub const TX_STFW_ENA: u32 = 1 << 30;
pub const TX_VLAN_TAG_OFF: u32 = 1 << 24;
pub const GMF_CLI_TX_FU: u8 = 1 << 6;
pub const GMF_CLI_TX_PE: u8 = 1 << 4;
/// `TX_DYN_WM_ENA` in `TX_GMF_EA` (FE+).
pub const TX_DYN_WM_ENA: u16 = 3;

pub const GMAC_CTRL: usize = 0x0f00;
pub const GPHY_CTRL: usize = 0x0f04;
pub const GMAC_IRQ_SRC: usize = 0x0f08;
pub const GMAC_IRQ_MSK: usize = 0x0f0c;
pub const GMAC_LINK_CTRL: usize = 0x0f10;
// GMAC_CTRL
pub const GMC_BYP_MACSECRX_ON: u16 = 1 << 13;
pub const GMC_BYP_MACSECTX_ON: u16 = 1 << 11;
pub const GMC_BYP_RETR_ON: u16 = 1 << 9;
pub const GMC_PAUSE_ON: u8 = 1 << 3;
pub const GMC_PAUSE_OFF: u8 = 1 << 2;
pub const GMC_RST_CLR: u8 = 1 << 1;
// GPHY_CTRL
pub const GPC_INTPOL: u16 = 1 << 13;
pub const GPC_RST_CLR: u8 = 1 << 1;
pub const GPC_RST_SET: u8 = 1 << 0;
// GMAC_IRQ_SRC / MSK
pub const GM_IS_TX_FF_UR: u8 = 1 << 3;
pub const GM_IS_RX_FF_OR: u8 = 1 << 1;
pub const GMAC_DEF_MSK: u8 = GM_IS_TX_FF_UR | GM_IS_RX_FF_OR;
// GMAC_LINK_CTRL
pub const GMLC_RST_CLR: u8 = 1 << 1;
pub const GMLC_RST_SET: u8 = 1 << 0;

// ---- Queues, prefetch units, RAM buffers ----
/// Receive queue of port 0.
pub const Q_R1: usize = 0x0000;
/// Synchronous transmit queue of port 0 (unused, its RAM buffer is held in reset).
pub const Q_XS1: usize = 0x0200;
/// Asynchronous transmit queue of port 0 (the one we send on).
pub const Q_XA1: usize = 0x0280;

pub const Q_CSR: usize = 0x34;
pub const Q_TEST: usize = 0x38;
pub const Q_WM: usize = 0x40;
pub const Q_AL: usize = 0x42;

pub const PREF_UNIT_CTRL: usize = 0x00;
pub const PREF_UNIT_LAST_IDX: usize = 0x04;
pub const PREF_UNIT_ADDR_LO: usize = 0x08;
pub const PREF_UNIT_ADDR_HI: usize = 0x0c;
pub const PREF_UNIT_GET_IDX: usize = 0x10;
pub const PREF_UNIT_PUT_IDX: usize = 0x14;
pub const PREF_UNIT_OP_ON: u32 = 1 << 3;
pub const PREF_UNIT_RST_CLR: u32 = 1 << 1;
pub const PREF_UNIT_RST_SET: u32 = 1 << 0;

pub const RB_START: usize = 0x00;
pub const RB_END: usize = 0x04;
pub const RB_WP: usize = 0x08;
pub const RB_RP: usize = 0x0c;
pub const RB_RX_UTPP: usize = 0x10;
pub const RB_RX_LTPP: usize = 0x14;
pub const RB_RX_UTHP: usize = 0x18;
pub const RB_RX_LTHP: usize = 0x1c;
pub const RB_CTRL: usize = 0x28;
pub const RB_ENA_STFWD: u8 = 1 << 5;
pub const RB_ENA_OP_MD: u8 = 1 << 3;
pub const RB_RST_CLR: u8 = 1 << 1;
pub const RB_RST_SET: u8 = 1 << 0;

// Q_CSR (BMU)
pub const BMU_DIS_RX_RSS_HASH: u32 = 1 << 14;
pub const BMU_DIS_RX_CHKSUM: u32 = 1 << 12;
pub const BMU_CLR_IRQ_PAR: u32 = 1 << 11;
/// Same bit on a transmit queue: TCP segmentation error.
pub const BMU_CLR_IRQ_TCP: u32 = 1 << 11;
pub const BMU_CLR_IRQ_CHK: u32 = 1 << 10;
pub const BMU_START: u32 = 1 << 8;
pub const BMU_FIFO_OP_ON: u32 = 1 << 7;
pub const BMU_FIFO_ENA: u32 = 1 << 5;
pub const BMU_FIFO_RST: u32 = 1 << 4;
pub const BMU_OP_ON: u32 = 1 << 3;
pub const BMU_OP_OFF: u32 = 1 << 2;
pub const BMU_RST_CLR: u32 = 1 << 1;
pub const BMU_CLR_RESET: u32 = BMU_FIFO_RST | BMU_OP_OFF | BMU_RST_CLR;
pub const BMU_OPER_INIT: u32 = BMU_CLR_IRQ_PAR | BMU_CLR_IRQ_CHK | BMU_START | BMU_FIFO_ENA | BMU_OP_ON;
pub const BMU_WM_DEFAULT: u32 = 0x600;
pub const BMU_WM_PEX: u32 = 0x80;
// Q_TEST
pub const F_TX_CHK_AUTO_OFF: u32 = 1 << 31;
pub const F_M_RX_RAM_DIS: u32 = 1 << 24;
pub const TBMU_TEST_ROUTING_ADD_FIX_EN: u32 = 1 << 27;
pub const TBMU_TEST_HOME_ADD_FIX_EN: u32 = 1 << 25;
/// `ECU_TXFF_LEV`: Tx BMU FIFO level of the EC Ultra A0.
pub const ECU_TXFF_LEV: u16 = 0x01a0;

// ---- Status unit ----
pub const STAT_CTRL: usize = 0x0e80;
pub const STAT_LAST_IDX: usize = 0x0e84;
pub const STAT_LIST_ADDR_LO: usize = 0x0e88;
pub const STAT_LIST_ADDR_HI: usize = 0x0e8c;
pub const STAT_TX_IDX_TH: usize = 0x0e98;
pub const STAT_PUT_IDX: usize = 0x0e9c;
pub const STAT_FIFO_WM: usize = 0x0eac;
pub const STAT_FIFO_ISR_WM: usize = 0x0ead;
pub const STAT_LEV_TIMER_INI: usize = 0x0eb0;
pub const STAT_LEV_TIMER_CTRL: usize = 0x0eb8;
pub const STAT_TX_TIMER_INI: usize = 0x0ec0;
pub const STAT_TX_TIMER_CTRL: usize = 0x0ec8;
pub const STAT_ISR_TIMER_INI: usize = 0x0ed0;
pub const STAT_ISR_TIMER_CTRL: usize = 0x0ed8;
pub const SC_STAT_CLR_IRQ: u32 = 1 << 4;
pub const SC_STAT_OP_ON: u32 = 1 << 3;
pub const SC_STAT_RST_CLR: u32 = 1 << 1;
pub const SC_STAT_RST_SET: u32 = 1 << 0;

// ---- GMAC (16-bit registers at `BASE_GMAC_1`) ----
pub const BASE_GMAC_1: usize = 0x2800;
pub const GM_GP_STAT: usize = 0x0000;
pub const GM_GP_CTRL: usize = 0x0004;
pub const GM_TX_CTRL: usize = 0x0008;
pub const GM_RX_CTRL: usize = 0x000c;
pub const GM_TX_FLOW_CTRL: usize = 0x0010;
pub const GM_TX_PARAM: usize = 0x0014;
pub const GM_SERIAL_MODE: usize = 0x0018;
pub const GM_SRC_ADDR_1L: usize = 0x001c;
pub const GM_SRC_ADDR_2L: usize = 0x0028;
pub const GM_MC_ADDR_H1: usize = 0x0034;
pub const GM_TX_IRQ_MSK: usize = 0x0050;
pub const GM_RX_IRQ_MSK: usize = 0x0054;
pub const GM_TR_IRQ_MSK: usize = 0x0058;
pub const GM_SMI_CTRL: usize = 0x0080;
pub const GM_SMI_DATA: usize = 0x0084;
pub const GM_PHY_ADDR: usize = 0x0088;
pub const GM_MIB_CNT_BASE: usize = 0x0100;
pub const GM_MIB_CNT_END: usize = 0x025c;

// GM_GP_STAT
pub const GM_GPSR_SPEED: u16 = 1 << 15;
pub const GM_GPSR_DUPLEX: u16 = 1 << 14;
pub const GM_GPSR_LINK_UP: u16 = 1 << 12;
pub const GM_GPSR_GIG_SPEED: u16 = 1 << 4;
// GM_GP_CTRL
pub const GM_GPCR_TX_ENA: u16 = 1 << 12;
pub const GM_GPCR_RX_ENA: u16 = 1 << 11;
// GM_RX_CTRL
pub const GM_RXCR_UCF_ENA: u16 = 1 << 15;
pub const GM_RXCR_MCF_ENA: u16 = 1 << 14;
pub const GM_RXCR_CRC_DIS: u16 = 1 << 13;
// GM_SERIAL_MODE
pub const GM_SMOD_VLAN_ENA: u16 = 1 << 9;
pub const GM_NEW_FLOW_CTRL: u16 = 1 << 6;
pub const GM_SMOD_IPG_MSK: u16 = 0x1f;
pub const IPG_DATA_DEF_1000: u16 = 0x1e;
pub const IPG_DATA_DEF_10_100: u16 = 0x18;
/// `DATA_BLIND_VAL(DATA_BLIND_DEF)`.
pub const DATA_BLIND_DEF_VAL: u16 = 0x04 << 11;
// GM_PHY_ADDR
pub const GM_PAR_MIB_CLR: u16 = 1 << 5;

/// `TX_COL_THR(TX_COL_DEF)` for `GM_TX_CTRL`.
pub const GM_TX_CTRL_DEF: u16 = 0x04 << 10;
/// `GM_TX_PARAM`: jam length 3, jam IPG 0x0b, IPG jam-to-data 0x1c, backoff limit 4.
pub const GM_TX_PARAM_DEF: u16 = (0x03 << 14) | (0x0b << 9) | (0x1c << 4) | 0x04;

/// Every receive-frame error (`GMR_FS_ANY_ERR`), also the Rx FIFO flush mask.
pub const GMR_FS_ANY_ERR: u32 = crate::desc::GMR_FS_ANY_ERR;

/// A per-port register of bank 2+ (`SK_REG`).
#[must_use]
pub const fn sk_reg(port: usize, reg: usize) -> usize {
    (port << 7) + reg
}

/// A queue's BMU register (`Q_ADDR`).
#[must_use]
pub const fn q_addr(queue: usize, offset: usize) -> usize {
    0x0400 + queue + offset
}

/// A queue's prefetch unit register (`Y2_QADDR`).
#[must_use]
pub const fn y2_qaddr(queue: usize, offset: usize) -> usize {
    0x0450 + queue + offset
}

/// A queue's RAM buffer register (`RB_ADDR`).
#[must_use]
pub const fn rb_addr(offset: usize, queue: usize) -> usize {
    0x0800 + queue + offset
}

/// A RAM interface register of a port (`RAM_BUFFER`).
#[must_use]
pub const fn ram_buffer(port: usize, reg: usize) -> usize {
    reg | (port << 6)
}

/// A GMAC register of port 0 (`SK_GMAC_REG(0, reg)`).
#[must_use]
pub const fn gmac(reg: usize) -> usize {
    BASE_GMAC_1 + reg
}

/// The register window the driver maps (Linux `ioremap(..., 0x4000)`).
pub const WINDOW: usize = 0x4000;

/// RAM buffer thresholds and bounds of one queue (`sky2_ramset`), in
/// qwords as the registers take them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RamSet {
    pub start: u32,
    pub end: u32,
    /// Receive queues only: (upper/lower high-priority, upper/lower pause).
    pub rx: Option<(u32, u32, u32, u32)>,
}

/// Values of `sky2_ramset` for a queue that gets `space_kb` KiB from
/// `start_kb` of the RAM buffer.
#[must_use]
pub const fn ramset(receive: bool, start_kb: u32, space_kb: u32) -> RamSet {
    let start = start_kb * (1024 / 8);
    let space = space_kb * (1024 / 8);
    let end = start + space - 1;
    let rx = if receive {
        // Receiver priority above 3/4, pause when down to 2K free. Below
        // 8 KiB of receive space the pause threshold wraps, as in Linux
        // (unsigned arithmetic there too); no Yukon-2 has so little.
        Some((space - space / 4, space / 2, space.wrapping_sub(8192 / 8), space / 4))
    } else {
        None
    };
    RamSet { start, end, rx }
}

/// How `sky2_hw_up` splits a RAM buffer of `ram_kb` KiB between receive and
/// transmit: (receive KiB, transmit KiB).
#[must_use]
pub const fn ram_split(ram_kb: u32) -> (u32, u32) {
    let rx = if ram_kb < 16 { ram_kb / 2 } else { 8 + (2 * (ram_kb - 16)) / 3 };
    (rx, ram_kb - rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addressing() {
        // Port 1 GMAC_CTRL and the receive queue registers.
        assert_eq!(sk_reg(1, GMAC_CTRL), 0x0f80);
        assert_eq!(q_addr(Q_R1, Q_CSR), 0x0434);
        assert_eq!(q_addr(Q_XA1, Q_CSR), 0x06b4);
        assert_eq!(y2_qaddr(Q_R1, PREF_UNIT_PUT_IDX), 0x0464);
        assert_eq!(y2_qaddr(Q_XA1, PREF_UNIT_CTRL), 0x06d0);
        assert_eq!(rb_addr(RB_CTRL, Q_XA1), 0x0aa8);
        assert_eq!(ram_buffer(1, B3_RI_CTRL), 0x01e0);
        assert_eq!(gmac(GM_SMI_CTRL), 0x2880);
        // The checksum test register of the Tx BMU named in sky2.h.
        assert_eq!(q_addr(Q_XA1, Q_TEST), 0x06b8);
    }

    #[test]
    fn ram_buffer_split() {
        // 48 KiB (88E8053): 8 + 2*32/3 = 29 KiB receive.
        assert_eq!(ram_split(48), (29, 19));
        assert_eq!(ram_split(12), (6, 6));
        let rx = ramset(true, 0, 29);
        assert_eq!((rx.start, rx.end), (0, 29 * 128 - 1));
        assert_eq!(rx.rx, Some((29 * 128 - 29 * 32, 29 * 64, 29 * 128 - 1024, 29 * 32)));
        let tx = ramset(false, 29, 19);
        assert_eq!((tx.start, tx.end, tx.rx), (29 * 128, 48 * 128 - 1, None));
    }

    #[test]
    fn composite_values() {
        assert_eq!(GM_TX_PARAM_DEF, 0xd7c4);
        assert_eq!(Y2_IS_BASE, 0xC000_0000);
        assert_eq!(Y2_IS_PORT_1, 0x1d);
        assert_eq!(BMU_OPER_INIT, 0xd28);
        assert_eq!(BMU_CLR_RESET, 0x16);
        assert_eq!(Y2_HWE_ALL_MASK, 0x2C00_3F3F);
    }
}
