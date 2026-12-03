//! Register map of the AR9002 family (Linux `reg.h`, `ar9002_phy.h`,
//! `phy.h`, `../reg.h`). Names are Linux's, so a line can be checked against
//! the source by searching for it. Only what the driver touches is here.
//!
//! A [`Field`] is a mask with its shift; the shifts are Linux's `_S`
//! constants, not computed — a few of them do not equal the mask's lowest
//! bit (`AR_PHY_CLC_Q0`), and the sequences depend on that.

use crate::hw::Field;

const fn f(mask: u32, shift: u32) -> Field {
    Field { mask, shift }
}

// ---------------------------------------------------------------------------
// MAC: DMA, interrupts, queues
// ---------------------------------------------------------------------------

pub const AR_CR: u32 = 0x0008;
pub const AR_CR_RXE: u32 = 0x0000_0004;
pub const AR_CR_RXD: u32 = 0x0000_0020;
pub const AR_RXDP: u32 = 0x000c;
pub const AR_CFG: u32 = 0x0014;
pub const AR_CFG_AP_ADHOC_INDICATION: u32 = 0x0000_0020;
pub const AR_IER: u32 = 0x0024;
pub const AR_TIMT: u32 = 0x0028;
pub const AR_TIMT_LAST: Field = f(0x0000_ffff, 0);
pub const AR_TIMT_FIRST: Field = f(0xffff_0000, 16);
pub const AR_RIMT: u32 = 0x002c;
pub const AR_RIMT_LAST: Field = f(0x0000_ffff, 0);
pub const AR_RIMT_FIRST: Field = f(0xffff_0000, 16);
pub const AR_TXCFG: u32 = 0x0030;
pub const AR_TXCFG_DMASZ_MASK: u32 = 0x0000_0007;
pub const AR_TXCFG_DMASZ_128B: u32 = 5;
pub const AR_FTRIG: Field = f(0x0000_03f0, 4);
pub const AR_FTRIG_256B: u32 = 0x0000_0040;
pub const AR_FTRIG_512B: u32 = 0x0000_0080;
pub const AR_RXCFG: u32 = 0x0034;
pub const AR_RXCFG_ZLFDMA: u32 = 0x0000_0010;
pub const AR_RXCFG_DMASZ_MASK: u32 = 0x0000_0007;
pub const AR_RXCFG_DMASZ_128B: u32 = 5;
pub const AR_MIBC: u32 = 0x0040;
pub const AR_MACMISC: u32 = 0x0058;
pub const AR_MACMISC_DMA_OBS_S: u32 = 5;
pub const AR_MACMISC_DMA_OBS_LINE_8: u32 = 8;
pub const AR_MACMISC_MISC_OBS_BUS_MSB_S: u32 = 15;
pub const AR_MACMISC_MISC_OBS_BUS_1: u32 = 1;
pub const AR_GTXTO: u32 = 0x0064;
pub const AR_GTXTO_TIMEOUT_LIMIT_S: u32 = 16;
pub const AR_CST: u32 = 0x006c;
pub const AR_CST_TIMEOUT_LIMIT_S: u32 = 16;
pub const AR_ISR: u32 = 0x0080;
pub const AR_IMR: u32 = 0x00a0;
pub const AR_IMR_RXOK: u32 = 0x0000_0001;
pub const AR_IMR_RXERR: u32 = 0x0000_0004;
pub const AR_IMR_RXORN: u32 = 0x0000_0020;
pub const AR_IMR_TXOK: u32 = 0x0000_0040;
pub const AR_IMR_TXERR: u32 = 0x0000_0100;
pub const AR_IMR_TXURN: u32 = 0x0000_0800;
pub const AR_IMR_BCNMISC: u32 = 0x0080_0000;
pub const AR_IMR_RXMINTR: u32 = 0x0100_0000;
pub const AR_IMR_RXINTM: u32 = 0x8000_0000;
pub const AR_IMR_S2: u32 = 0x00ac;
pub const AR_IMR_S2_GTT: u32 = 0x0080_0000;
pub const AR_DMADBG_7: u32 = 0x00fc;

pub const AR_Q0_TXDP: u32 = 0x0800;
pub const fn ar_qtxdp(q: u32) -> u32 {
    AR_Q0_TXDP + (q << 2)
}
pub const AR_Q_TXE: u32 = 0x0840;
pub const AR_Q_TXD: u32 = 0x0880;
pub const AR_Q_TXD_M: u32 = 0x0000_03ff;
pub const AR_Q0_MISC: u32 = 0x09c0;
pub const fn ar_qmisc(q: u32) -> u32 {
    AR_Q0_MISC + (q << 2)
}
pub const AR_Q_MISC_DCU_EARLY_TERM_REQ: u32 = 0x0000_0800;
pub const AR_Q0_STS: u32 = 0x0a00;
pub const fn ar_qsts(q: u32) -> u32 {
    AR_Q0_STS + (q << 2)
}
pub const AR_Q_STS_PEND_FR_CNT: u32 = 0x0000_0003;
pub const AR_D0_QCUMASK: u32 = 0x1000;
pub const fn ar_dqcumask(q: u32) -> u32 {
    AR_D0_QCUMASK + (q << 2)
}
pub const AR_D0_LCL_IFS: u32 = 0x1040;
pub const fn ar_dlcl_ifs(q: u32) -> u32 {
    AR_D0_LCL_IFS + (q << 2)
}
pub const AR_D_LCL_IFS_CWMIN: Field = f(0x0000_03ff, 0);
pub const AR_D_LCL_IFS_CWMAX: Field = f(0x000f_fc00, 10);
pub const AR_D_LCL_IFS_AIFS: Field = f(0x0ff0_0000, 20);
pub const AR_D0_RETRY_LIMIT: u32 = 0x1080;
pub const fn ar_dretry_limit(q: u32) -> u32 {
    AR_D0_RETRY_LIMIT + (q << 2)
}
pub const AR_D_RETRY_LIMIT_FR_SH: Field = f(0x0000_000f, 0);
pub const AR_D_RETRY_LIMIT_STA_SH: Field = f(0x0000_3f00, 8);
pub const AR_D_RETRY_LIMIT_STA_LG: Field = f(0x000f_c000, 14);
pub const AR_D0_CHNTIME: u32 = 0x10c0;
pub const fn ar_dchntime(q: u32) -> u32 {
    AR_D0_CHNTIME + (q << 2)
}
pub const AR_D0_MISC: u32 = 0x1100;
pub const fn ar_dmisc(q: u32) -> u32 {
    AR_D0_MISC + (q << 2)
}
pub const AR_D_MISC_FRAG_WAIT_EN: u32 = 0x0000_0100;
pub const AR_D_MISC_CW_BKOFF_EN: u32 = 0x0000_1000;
pub const AR_D_GBL_IFS_SIFS: u32 = 0x1030;
pub const AR_D_GBL_IFS_SLOT: u32 = 0x1070;
pub const AR_D_GBL_IFS_EIFS: u32 = 0x10b0;
pub const AR_D_GBL_IFS_EIFS_ASYNC_FIFO: u32 = 363;
pub const AR_D_GBL_IFS_MISC: u32 = 0x10f0;
pub const AR_D_GBL_IFS_MISC_IGNORE_BACKOFF: u32 = 0x1000_0000;
pub const AR_CFG_LED: u32 = 0x1f04;
pub const AR_CFG_SCLK_32KHZ: u32 = 0x0000_0003;
pub const AR_CFG_LED_BLINK_SLOW: u32 = 0x0000_0008;
pub const AR_CFG_LED_BLINK_THRESH_SEL: u32 = 0x0000_0070;
pub const AR_CFG_LED_MODE_SEL: u32 = 0x0000_0380;
pub const AR_CFG_LED_ASSOC_CTL: u32 = 0x0000_0c00;

/// Number of queue control units.
pub const AR_NUM_QCU: u32 = 10;
pub const AR_NUM_DCU: u32 = 10;

// ---------------------------------------------------------------------------
// Host interface (0x4000)
// ---------------------------------------------------------------------------

pub const AR_RC: u32 = 0x4000;
pub const AR_RC_AHB: u32 = 0x0000_0001;
pub const AR_RC_HOSTIF: u32 = 0x0000_0100;
pub const AR_WA: u32 = 0x4004;
pub const AR_WA_BIT6: u32 = 1 << 6;
pub const AR_WA_BIT7: u32 = 1 << 7;
pub const AR_WA_D3_L1_DISABLE: u32 = 1 << 14;
pub const AR_WA_BIT23: u32 = 1 << 23;
pub const AR9285_WA_DEFAULT: u32 = 0x004a_050b;
pub const AR9280_WA_DEFAULT: u32 = 0x0040_073b;
pub const AR_PCIE_PM_CTRL: u32 = 0x4014;
pub const AR_PCIE_PM_CTRL_ENA: u32 = 0x0008_0000;
pub const AR_SREV: u32 = 0x4020;
pub const AR_SREV_ID: u32 = 0x0000_00ff;
pub const AR_SREV_VERSION: Field = f(0x0000_00f0, 4);
pub const AR_SREV_REVISION: u32 = 0x0000_0007;
pub const AR_SREV_VERSION2: u32 = 0xfffc_0000;
pub const AR_SREV_TYPE2_S: u32 = 12;
pub const AR_SREV_TYPE2_HOST_MODE: u32 = 0x0000_2000;
pub const AR_SREV_REVISION2: Field = f(0x0000_0f00, 8);
pub const AR_AHB_MODE: u32 = 0x4024;
pub const AR_AHB_PREFETCH_RD_EN: u32 = 0x0000_0004;
pub const AR_AHB_CUSTOM_BURST_EN: Field = f(0x0000_00c0, 6);
pub const AR_AHB_CUSTOM_BURST_ASYNC_FIFO_VAL: u32 = 3;
pub const AR_INTR_SYNC_CAUSE: u32 = 0x4028;
pub const AR_INTR_SYNC_ENABLE: u32 = 0x402c;
pub const AR_INTR_SYNC_MASK: u32 = 0x4034;
pub const AR_INTR_ASYNC_MASK: u32 = 0x4030;
pub const AR_INTR_ASYNC_ENABLE: u32 = 0x403c;
pub const AR_INTR_SYNC_LOCAL_TIMEOUT: u32 = 0x0000_2000;
pub const AR_INTR_SYNC_RADM_CPL_TIMEOUT: u32 = 0x0000_1000;
/// `AR_INTR_SYNC_DEFAULT`: host fatal/parity, completion errors, timeouts,
/// access to a sleeping MAC.
pub const AR_INTR_SYNC_DEFAULT: u32 = 0x20 | 0x40 | 0x100 | 0x200 | 0x400 | 0x800 | 0x1000 | 0x2000 | 0x2_0000;
pub const AR_PCIE_SERDES: u32 = 0x4040;
pub const AR_PCIE_SERDES2: u32 = 0x4044;
pub const AR_GPIO_INPUT_EN_VAL: u32 = 0x4054;
pub const AR_GPIO_JTAG_DISABLE: u32 = 0x0002_0000;
pub const AR_EEPROM_STATUS_DATA: u32 = 0x407c;
pub const AR_EEPROM_STATUS_DATA_VAL: u32 = 0x0000_ffff;
pub const AR_EEPROM_STATUS_DATA_BUSY: u32 = 0x0001_0000;
pub const AR_EEPROM_STATUS_DATA_PROT_ACCESS: u32 = 0x0004_0000;
pub const AR_OBS: u32 = 0x4080;
/// The EEPROM window: word `n` at `AR5416_EEPROM_OFFSET + (n << 2)`.
pub const AR5416_EEPROM_OFFSET: u32 = 0x2000;
pub const AR5416_EEPROM_S: u32 = 2;

// ---------------------------------------------------------------------------
// RTC (0x7000)
// ---------------------------------------------------------------------------

pub const AR_RTC_RC: u32 = 0x7000;
pub const AR_RTC_RC_M: u32 = 0x0000_0003;
pub const AR_RTC_RC_MAC_WARM: u32 = 0x0000_0001;
pub const AR_RTC_RC_MAC_COLD: u32 = 0x0000_0002;
pub const AR_RTC_PLL_CONTROL: u32 = 0x7014;
pub const AR_RTC_9160_PLL_DIV: Field = f(0x0000_03ff, 0);
pub const AR_RTC_9160_PLL_REFDIV: Field = f(0x0000_3c00, 10);
pub const AR_RTC_RESET: u32 = 0x7040;
pub const AR_RTC_RESET_EN: u32 = 0x0000_0001;
pub const AR_RTC_STATUS: u32 = 0x7044;
pub const AR_RTC_STATUS_M: u32 = 0x0000_000f;
pub const AR_RTC_STATUS_SHUTDOWN: u32 = 0x0000_0001;
pub const AR_RTC_STATUS_ON: u32 = 0x0000_0002;
pub const AR_RTC_SLEEP_CLK: u32 = 0x7048;
pub const AR_RTC_FORCE_DERIVED_CLK: u32 = 0x2;
pub const AR_RTC_FORCE_WAKE: u32 = 0x704c;
pub const AR_RTC_FORCE_WAKE_EN: u32 = 0x0000_0001;
pub const AR_RTC_FORCE_WAKE_ON_INT: u32 = 0x0000_0002;

// ---------------------------------------------------------------------------
// Analog (0x7800, behind the serial shift register)
// ---------------------------------------------------------------------------

pub const AR_AN_RF2G1_CH0: u32 = 0x7810;
pub const AR_AN_RF2G1_CH0_OB: Field = f(0x0380_0000, 23);
pub const AR_AN_RF2G1_CH0_DB: Field = f(0x1c00_0000, 26);
pub const AR_AN_RF5G1_CH0: u32 = 0x7818;
pub const AR_AN_RF5G1_CH0_OB5: Field = f(0x0007_0000, 16);
pub const AR_AN_RF5G1_CH0_DB5: Field = f(0x0038_0000, 19);
pub const AR_AN_RF2G1_CH1: u32 = 0x7834;
pub const AR_AN_RF2G1_CH1_OB: Field = f(0x0380_0000, 23);
pub const AR_AN_RF2G1_CH1_DB: Field = f(0x1c00_0000, 26);
pub const AR_AN_RF5G1_CH1: u32 = 0x783c;
pub const AR_AN_RF5G1_CH1_OB5: Field = f(0x0007_0000, 16);
pub const AR_AN_RF5G1_CH1_DB5: Field = f(0x0038_0000, 19);
pub const AR_AN_TOP1: u32 = 0x7890;
pub const AR_AN_TOP1_DACIPMODE: Field = f(0x0004_0000, 18);
pub const AR_AN_TOP2: u32 = 0x7894;
pub const AR_AN_TOP2_XPABIAS_LVL: Field = f(0xc000_0000, 30);
pub const AR_AN_TOP2_LOCALBIAS: Field = f(0x0020_0000, 21);
pub const AR_AN_TOP2_PWDCLKIND: u32 = 0x0040_0000;
pub const AR_AN_SYNTH9: u32 = 0x7868;
pub const AR_AN_SYNTH9_REFDIVA: Field = f(0xf800_0000, 27);

pub const AR9285_AN_RF2G1: u32 = 0x7820;
pub const AR9285_AN_RF2G1_ENPACAL: Field = f(0x0000_0800, 11);
pub const AR9285_AN_RF2G1_PDPADRV1: Field = f(0x0200_0000, 25);
pub const AR9285_AN_RF2G1_PDPADRV2: Field = f(0x0100_0000, 24);
pub const AR9285_AN_RF2G1_PDPAOUT: Field = f(0x0080_0000, 23);
pub const AR9285_AN_RF2G2: u32 = 0x7824;
pub const AR9285_AN_RF2G2_OFFCAL: Field = f(0x0000_1000, 12);
pub const AR9285_AN_RF2G3: u32 = 0x7828;
pub const AR9285_AN_RF2G3_PDVCCOMP: Field = f(0x0200_0000, 25);
pub const AR9285_AN_RF2G3_OB_0: Field = f(0x00e0_0000, 21);
pub const AR9285_AN_RF2G3_OB_1: Field = f(0x001c_0000, 18);
pub const AR9285_AN_RF2G3_OB_2: Field = f(0x0003_8000, 15);
pub const AR9285_AN_RF2G3_OB_3: Field = f(0x0000_7000, 12);
pub const AR9285_AN_RF2G3_OB_4: Field = f(0x0000_0e00, 9);
pub const AR9285_AN_RF2G3_DB1_0: Field = f(0x0000_01c0, 6);
pub const AR9285_AN_RF2G3_DB1_1: Field = f(0x0000_0038, 3);
pub const AR9285_AN_RF2G3_DB1_2: Field = f(0x0000_0007, 0);
pub const AR9285_AN_RF2G4: u32 = 0x782c;
pub const AR9285_AN_RF2G4_DB1_3: Field = f(0xe000_0000, 29);
pub const AR9285_AN_RF2G4_DB1_4: Field = f(0x1c00_0000, 26);
pub const AR9285_AN_RF2G4_DB2_0: Field = f(0x0380_0000, 23);
pub const AR9285_AN_RF2G4_DB2_1: Field = f(0x0070_0000, 20);
pub const AR9285_AN_RF2G4_DB2_2: Field = f(0x000e_0000, 17);
pub const AR9285_AN_RF2G4_DB2_3: Field = f(0x0001_c000, 14);
pub const AR9285_AN_RF2G4_DB2_4: Field = f(0x0000_3800, 11);
pub const AR9285_RF2G5: u32 = 0x7830;
pub const AR9285_RF2G5_IC50TX: u32 = 0xffff_f8ff;
pub const AR9285_RF2G5_IC50TX_SET: u32 = 0x0000_0400;
pub const AR9285_RF2G5_IC50TX_XE_SET: u32 = 0x0000_0500;
pub const AR9285_AN_RF2G6: u32 = 0x7834;
pub const AR9285_AN_RF2G6_CCOMP: Field = f(0x0000_7800, 11);
pub const AR9285_AN_RF2G6_OFFS: Field = f(0x03f0_0000, 20);
pub const AR9285_AN_RF2G7: u32 = 0x7838;
pub const AR9285_AN_RF2G7_PWDDB: Field = f(0x0000_0002, 1);
pub const AR9285_AN_RF2G7_PADRVGN2TAB0: Field = f(0xe000_0000, 29);
pub const AR9285_AN_RF2G8: u32 = 0x783c;
pub const AR9285_AN_RF2G8_PADRVGN2TAB0: Field = f(0x0001_c000, 14);
pub const AR9285_AN_RF2G9: u32 = 0x7840;
pub const AR9285_AN_RXTXBB1: u32 = 0x7854;
pub const AR9285_AN_RXTXBB1_PDRXTXBB1: Field = f(0x0000_0020, 5);
pub const AR9285_AN_RXTXBB1_PDV2I: Field = f(0x0000_0080, 7);
pub const AR9285_AN_RXTXBB1_PDDACIF: Field = f(0x0000_0100, 8);
pub const AR9285_AN_RXTXBB1_SPARE9: Field = f(0x0000_0001, 0);
pub const AR9285_AN_TOP2: u32 = 0x7868;
pub const AR9285_AN_TOP3: u32 = 0x786c;
pub const AR9285_AN_TOP3_PWDDAC: Field = f(0x0080_0000, 23);

pub const AR9287_AN_RF2G3_CH0: u32 = 0x7808;
pub const AR9287_AN_RF2G3_CH1: u32 = 0x785c;
pub const AR9287_AN_RF2G3_DB1: Field = f(0xe000_0000, 29);
pub const AR9287_AN_RF2G3_DB2: Field = f(0x1c00_0000, 26);
pub const AR9287_AN_RF2G3_OB_CCK: Field = f(0x0380_0000, 23);
pub const AR9287_AN_RF2G3_OB_PSK: Field = f(0x0070_0000, 20);
pub const AR9287_AN_RF2G3_OB_QAM: Field = f(0x000e_0000, 17);
pub const AR9287_AN_RF2G3_OB_PAL_OFF: Field = f(0x0001_c000, 14);
pub const AR9287_AN_TXPC0: u32 = 0x7898;
pub const AR9287_AN_TXPC0_TXPCMODE: Field = f(0x0000_c000, 14);
pub const AR9287_AN_TXPC0_TXPCMODE_TEMPSENSE: u32 = 2;
pub const AR9287_AN_TOP2: u32 = 0x78b4;
pub const AR9287_AN_TOP2_XPABIAS_LVL: Field = f(0xc000_0000, 30);

// ---------------------------------------------------------------------------
// PCU (0x8000)
// ---------------------------------------------------------------------------

pub const AR_STA_ID0: u32 = 0x8000;
pub const AR_STA_ID1: u32 = 0x8004;
pub const AR_STA_ID1_SADH_MASK: u32 = 0x0000_ffff;
pub const AR_STA_ID1_STA_AP: u32 = 0x0001_0000;
pub const AR_STA_ID1_ADHOC: u32 = 0x0002_0000;
pub const AR_STA_ID1_PWR_SAV: u32 = 0x0004_0000;
pub const AR_STA_ID1_RTS_USE_DEF: u32 = 0x0080_0000;
pub const AR_STA_ID1_BASE_RATE_11B: u32 = 0x0200_0000;
pub const AR_STA_ID1_CRPT_MIC_ENABLE: u32 = 0x0800_0000;
pub const AR_STA_ID1_KSRCH_MODE: u32 = 0x1000_0000;
pub const AR_STA_ID1_PRESERVE_SEQNUM: u32 = 0x2000_0000;
pub const AR_STA_ID1_MCAST_KSRCH: u32 = 0x8000_0000;
pub const AR_BSS_ID0: u32 = 0x8008;
pub const AR_BSS_ID1: u32 = 0x800c;
pub const AR_BSS_ID1_AID_S: u32 = 16;
pub const AR_TIME_OUT: u32 = 0x8014;
pub const AR_TIME_OUT_ACK: Field = f(0x0000_3fff, 0);
pub const AR_TIME_OUT_CTS: Field = f(0x3fff_0000, 16);
pub const AR_RSSI_THR: u32 = 0x8018;
pub const INIT_RSSI_THR: u32 = 0x0000_0700;
pub const AR_USEC: u32 = 0x801c;
pub const AR_USEC_USEC: u32 = 0x0000_007f;
pub const AR_USEC_TX_LAT: Field = f(0x007f_c000, 14);
pub const AR_USEC_RX_LAT: Field = f(0x1f80_0000, 23);
pub const AR_USEC_ASYNC_FIFO: u32 = 0x12e0_0074;
pub const AR_RESET_TSF: u32 = 0x8020;
pub const AR_RESET_TSF_ONCE: u32 = 0x0100_0000;
pub const AR_RX_FILTER: u32 = 0x803c;
pub const AR_MCAST_FIL0: u32 = 0x8040;
pub const AR_MCAST_FIL1: u32 = 0x8044;
pub const AR_DIAG_SW: u32 = 0x8048;
pub const AR_DIAG_RX_DIS: u32 = 0x0000_0020;
pub const AR_DIAG_FORCE_CH_IDLE_HIGH: u32 = 0x0040_0000;
pub const AR_DIAG_RX_ABORT: u32 = 0x0200_0000;
pub const AR_TSF_L32: u32 = 0x804c;
pub const AR_TSF_U32: u32 = 0x8050;
pub const AR_DEF_ANTENNA: u32 = 0x8058;
pub const AR_AES_MUTE_MASK1: u32 = 0x8060;
pub const AR_AES_MUTE_MASK1_FC_MGMT: Field = f(0xffff_0000, 16);
pub const AR_OBS_BUS_1: u32 = 0x806c;
pub const AR_OBS_BUS_1_RX_STATE: u32 = 0x01f0_0000;
pub const AR_BSSMSKL: u32 = 0x80e0;
pub const AR_BSSMSKU: u32 = 0x80e4;
pub const AR_QOS_NO_ACK: u32 = 0x8108;
pub const AR_QOS_NO_ACK_TWO_BIT: Field = f(0x0000_000f, 0);
pub const AR_QOS_NO_ACK_BIT_OFF: Field = f(0x0000_0070, 4);
pub const AR_QOS_NO_ACK_BYTE_OFF: Field = f(0x0000_0180, 7);
pub const AR_PHY_ERR: u32 = 0x810c;
pub const AR_RXFIFO_CFG: u32 = 0x8114;
pub const AR_MIC_QOS_CONTROL: u32 = 0x8118;
pub const AR_MIC_QOS_SELECT: u32 = 0x811c;
pub const AR_PCU_MISC: u32 = 0x8120;
pub const AR_PCU_MIC_NEW_LOC_ENA: u32 = 0x0000_0004;
pub const AR_PCU_FORCE_QUIET_COLL: u32 = 0x0004_0000;
pub const AR_PCU_CLEAR_VMF: u32 = 0x0100_0000;
pub const AR_TXOP_X: u32 = 0x81ec;
pub const AR_TXOP_X_VAL: u32 = 0x0000_00ff;
pub const AR_TXOP_0_3: u32 = 0x81f0;
pub const AR_TXOP_4_7: u32 = 0x81f4;
pub const AR_TXOP_8_11: u32 = 0x81f8;
pub const AR_TXOP_12_15: u32 = 0x81fc;
pub const AR_MAC_PCU_LOGIC_ANALYZER: u32 = 0x8264;
pub const AR_MAC_PCU_LOGIC_ANALYZER_DISBUG20768: u32 = 0x2000_0000;
pub const AR_2040_MODE: u32 = 0x8318;
pub const AR_SELFGEN_MASK: u32 = 0x832c;
pub const AR_PCU_TXBUF_CTRL: u32 = 0x8340;
pub const AR_PCU_TXBUF_CTRL_USABLE_SIZE: u32 = 0x700;
pub const AR_9285_PCU_TXBUF_CTRL_USABLE_SIZE: u32 = 0x380;
pub const AR_PCU_MISC_MODE2: u32 = 0x8344;
pub const AR_ADHOC_MCAST_KEYID_ENABLE: u32 = 0x0000_0040;
pub const AR_PCU_MISC_MODE2_CFP_IGNORE: u32 = 0x0000_0080;
pub const AR_PCU_MISC_MODE2_ENABLE_AGGWEP: u32 = 0x0002_0000;
pub const AR_PCU_MISC_MODE2_HWWAR1: u32 = 0x0010_0000;
pub const AR_PCU_MISC_MODE2_HWWAR2: u32 = 0x0200_0000;
pub const AR_MAC_PCU_ASYNC_FIFO_REG3: u32 = 0x8358;
pub const AR_MAC_PCU_ASYNC_FIFO_REG3_DATAPATH_SEL: u32 = 0x0000_0400;
pub const AR_MAC_PCU_ASYNC_FIFO_REG3_SOFT_RESET: u32 = 0x8000_0000;
/// Key cache: 128 entries of 32 bytes (`../reg.h`).
pub const AR_KEYTABLE_0: u32 = 0x8800;
pub const AR_KEYTABLE_SIZE: u32 = 128;
pub const AR_KEYTABLE_TYPE_CLR: u32 = 0x0000_0007;
pub const AR_KEYTABLE_TYPE_TKIP: u32 = 0x0000_0004;
pub const fn ar_keytable(entry: u32) -> u32 {
    AR_KEYTABLE_0 + entry * 32
}

// ---------------------------------------------------------------------------
// Baseband (0x9800)
// ---------------------------------------------------------------------------

pub const AR_PHY_BASE: u32 = 0x9800;
pub const fn ar_phy(n: u32) -> u32 {
    AR_PHY_BASE + (n << 2)
}
pub const AR_PHY_TURBO: u32 = 0x9804;
pub const AR_PHY_FC_DYN2040_EN: u32 = 0x0000_0004;
pub const AR_PHY_FC_HT_EN: u32 = 0x0000_0040;
pub const AR_PHY_FC_SHORT_GI_40: u32 = 0x0000_0080;
pub const AR_PHY_FC_WALSH: u32 = 0x0000_0100;
pub const AR_PHY_FC_SINGLE_HT_LTF1: u32 = 0x0000_0200;
pub const AR_PHY_FC_ENABLE_DAC_FIFO: u32 = 0x0000_0800;
pub const AR_PHY_TEST2: u32 = 0x9808;
pub const AR_PHY_TIMING3: u32 = 0x9814;
pub const AR_PHY_TIMING3_DSC_MAN: Field = f(0xfffe_0000, 17);
pub const AR_PHY_TIMING3_DSC_EXP: Field = f(0x0001_e000, 13);
pub const AR_PHY_CHIP_ID: u32 = 0x9818;
pub const AR_PHY_ACTIVE: u32 = 0x981c;
pub const AR_PHY_ACTIVE_EN: u32 = 0x0000_0001;
pub const AR_PHY_ACTIVE_DIS: u32 = 0x0000_0000;
pub const AR_PHY_RF_CTL2: u32 = 0x9824;
pub const AR_PHY_TX_END_DATA_START: Field = f(0x0000_00ff, 0);
pub const AR_PHY_TX_END_PA_ON: Field = f(0x0000_ff00, 8);
pub const AR_PHY_RF_CTL3: u32 = 0x9828;
pub const AR_PHY_TX_END_TO_A2_RX_ON: Field = f(0x00ff_0000, 16);
pub const AR_PHY_ADC_CTL: u32 = 0x982c;
pub const AR_PHY_ADC_CTL_OFF_PWDADC: u32 = 0x0000_8000;
pub const AR_PHY_ADC_SERIAL_CTL: u32 = 0x9830;
pub const AR_PHY_SEL_INTERNAL_ADDAC: u32 = 0x0000_0000;
pub const AR_PHY_SEL_EXTERNAL_RADIO: u32 = 0x0000_0001;
pub const AR_PHY_RF_CTL4: u32 = 0x9834;
pub const AR_PHY_RF_CTL4_TX_END_XPAB_OFF: Field = f(0xff00_0000, 24);
pub const AR_PHY_RF_CTL4_TX_END_XPAA_OFF: Field = f(0x00ff_0000, 16);
pub const AR_PHY_RF_CTL4_FRAME_XPAB_ON: Field = f(0x0000_ff00, 8);
pub const AR_PHY_RF_CTL4_FRAME_XPAA_ON: Field = f(0x0000_00ff, 0);
pub const AR_PHY_SETTLING: u32 = 0x9844;
pub const AR_PHY_SETTLING_SWITCH: Field = f(0x0000_3f80, 7);
pub const AR_PHY_RXGAIN: u32 = 0x9848;
pub const AR9280_PHY_RXGAIN_TXRX_ATTEN: Field = f(0x0000_3f80, 7);
pub const AR9280_PHY_RXGAIN_TXRX_MARGIN: Field = f(0x001f_c000, 14);
pub const AR_PHY_DESIRED_SZ: u32 = 0x9850;
pub const AR_PHY_DESIRED_SZ_ADC: Field = f(0x0000_00ff, 0);
pub const AR9002_PHY_AGC_CONTROL: u32 = 0x9860;
pub const AR_PHY_AGC_CONTROL_CAL: u32 = 0x0000_0001;
pub const AR_PHY_AGC_CONTROL_NF: u32 = 0x0000_0002;
pub const AR_PHY_AGC_CONTROL_ENABLE_NF: u32 = 0x0000_8000;
pub const AR_PHY_AGC_CONTROL_FLTR_CAL: u32 = 0x0001_0000;
pub const AR_PHY_AGC_CONTROL_NO_UPDATE_NF: u32 = 0x0002_0000;
pub const AR_PHY_CCA: u32 = 0x9864;
pub const AR9280_PHY_MINCCA_PWR: Field = f(0x1ff0_0000, 20);
pub const AR9280_PHY_CCA_THRESH62: Field = f(0x000f_f000, 12);
pub const AR_PHY_SYNTH_CONTROL: u32 = 0x9874;
pub const AR_PHY_SPUR_REG: u32 = 0x994c;
pub const AR_PHY_SPUR_REG_MASK_RATE_CNTL: u32 = 0xff << 18;
pub const AR_PHY_SPUR_REG_ENABLE_MASK_PPM: u32 = 0x2_0000;
pub const AR_PHY_SPUR_REG_MASK_RATE_SELECT: u32 = 0xff << 9;
pub const AR_PHY_SPUR_REG_ENABLE_VIT_SPUR_RSSI: u32 = 0x100;
pub const AR_PHY_SPUR_REG_SPUR_RSSI_THRESH: Field = f(0x7f, 0);
pub const AR_PHY_BIN_MASK_1: u32 = 0x9900;
pub const AR_PHY_BIN_MASK_2: u32 = 0x9904;
pub const AR_PHY_BIN_MASK_3: u32 = 0x9908;
pub const AR_PHY_MASK_CTL: u32 = 0x990c;
pub const AR_PHY_RX_DELAY: u32 = 0x9914;
pub const AR_PHY_RX_DELAY_DELAY: u32 = 0x0000_3fff;
pub const fn ar_phy_timing_ctrl4(chain: u32) -> u32 {
    0x9920 + (chain << 12)
}
pub const AR_PHY_TIMING_CTRL4_IQCORR_Q_Q_COFF: Field = f(0x0000_001f, 0);
pub const AR_PHY_TIMING_CTRL4_IQCORR_Q_I_COFF: Field = f(0x0000_07e0, 5);
pub const AR_PHY_TIMING_CTRL4_IQCORR_ENABLE: u32 = 0x0000_0800;
pub const AR_PHY_TIMING_CTRL4_IQCAL_LOG_COUNT_MAX: Field = f(0x0000_f000, 12);
pub const AR_PHY_TIMING_CTRL4_DO_CAL: u32 = 0x0001_0000;
pub const AR_PHY_TIMING_CTRL4_ENABLE_SPUR_RSSI: u32 = 0x8000_0000;
pub const AR_PHY_TIMING_CTRL4_ENABLE_SPUR_FILTER: u32 = 0x4000_0000;
pub const AR_PHY_TIMING_CTRL4_ENABLE_CHAN_MASK: u32 = 0x2000_0000;
pub const AR_PHY_TIMING_CTRL4_ENABLE_PILOT_MASK: u32 = 0x1000_0000;
pub const AR_PHY_POWER_TX_RATE1: u32 = 0x9934;
pub const AR_PHY_POWER_TX_RATE2: u32 = 0x9938;
pub const AR_PHY_POWER_TX_RATE_MAX: u32 = 0x993c;
pub const AR_PHY_FRAME_CTL: u32 = 0x9944;
pub const AR_PHY_FRAME_CTL_TX_CLIP: Field = f(0x0000_0038, 3);
pub const AR_PHY_SWITCH_CHAIN_0: u32 = 0x9960;
pub const AR_PHY_SWITCH_COM: u32 = 0x9964;
pub const AR_PHY_RFBUS_REQ: u32 = 0x997c;
pub const AR_PHY_TIMING7: u32 = 0x9980;
pub const AR_PHY_TIMING8: u32 = 0x9984;
pub const AR_PHY_BIN_MASK2_1: u32 = 0x9988;
pub const AR_PHY_BIN_MASK2_2: u32 = 0x998c;
pub const AR_PHY_BIN_MASK2_3: u32 = 0x9990;
pub const AR_PHY_BIN_MASK2_4: u32 = 0x9994;
pub const AR_PHY_TIMING9: u32 = 0x9998;
pub const AR_PHY_TIMING10: u32 = 0x999c;
pub const AR_PHY_TIMING11: u32 = 0x99a0;
pub const AR_PHY_TIMING11_SPUR_DELTA_PHASE: Field = f(0x000f_ffff, 0);
pub const AR_PHY_TIMING11_SPUR_FREQ_SD: Field = f(0x3ff0_0000, 20);
pub const AR_PHY_TIMING11_USE_SPUR_IN_AGC: u32 = 0x4000_0000;
pub const AR_PHY_RX_CHAINMASK: u32 = 0x99a4;
pub const AR_PHY_MULTICHAIN_GAIN_CTL: u32 = 0x99ac;
pub const AR_PHY_9285_FAST_DIV_BIAS: u32 = 0x0000_7e00;
pub const AR_PHY_9285_ANT_DIV_CTL_ALL: u32 = 0x7f00_0000;
pub const AR_PHY_9285_ANT_DIV_CTL: Field = f(0x0100_0000, 24);
pub const AR_PHY_9285_ANT_DIV_ALT_LNACONF: Field = f(0x0600_0000, 25);
pub const AR_PHY_9285_ANT_DIV_MAIN_LNACONF: Field = f(0x1800_0000, 27);
pub const AR_PHY_9285_ANT_DIV_ALT_GAINTB: Field = f(0x2000_0000, 29);
pub const AR_PHY_9285_ANT_DIV_MAIN_GAINTB: Field = f(0x4000_0000, 30);
pub const AR_PHY_EXT_CCA0: u32 = 0x99b8;
pub const AR_PHY_EXT_CCA0_THRESH62: Field = f(0x0000_00ff, 0);
pub const AR_PHY_EXT_CCA: u32 = 0x99bc;
pub const AR_PHY_SFCORR_EXT: u32 = 0x99c0;
pub const AR_PHY_SFCORR_SPUR_SUBCHNL_SD_S: u32 = 28;
pub const AR_PHY_HALFGI: u32 = 0x99d0;
pub const AR_PHY_HALFGI_DSC_MAN: Field = f(0x0007_fff0, 4);
pub const AR_PHY_HALFGI_DSC_EXP: Field = f(0x0000_000f, 0);
pub const AR_PHY_CHANNEL_MASK_01_30: u32 = 0x99d4;
pub const AR_PHY_CHANNEL_MASK_31_60: u32 = 0x99d8;
pub const AR_PHY_CALMODE: u32 = 0x99f0;
pub const AR_PHY_CALMODE_IQ: u32 = 0x0000_0000;
pub const fn ar_phy_cal_meas_0(chain: u32) -> u32 {
    0x9c10 + (chain << 12)
}
pub const fn ar_phy_cal_meas_1(chain: u32) -> u32 {
    0x9c14 + (chain << 12)
}
pub const fn ar_phy_cal_meas_2(chain: u32) -> u32 {
    0x9c18 + (chain << 12)
}
pub const AR_PHY_RFBUS_GRANT: u32 = 0x9c20;
pub const AR_PHY_MODE: u32 = 0xa200;
pub const AR_PHY_MODE_ASYNCFIFO: u32 = 0x80;
pub const AR_PHY_MODE_DYNAMIC: u32 = 0x04;
pub const AR_PHY_MODE_OFDM: u32 = 0x00;
pub const AR_PHY_MODE_DYN_CCK_DISABLE: u32 = 0x100;
pub const AR_PHY_CCK_TX_CTRL: u32 = 0xa204;
pub const AR_PHY_CCK_TX_CTRL_JAPAN: u32 = 0x0000_0010;
pub const AR_PHY_CCK_TX_CTRL_TX_DAC_SCALE_CCK: Field = f(0x0000_000c, 2);
pub const AR_PHY_CCK_DETECT: u32 = 0xa208;
pub const AR_PHY_CCK_DETECT_BB_ENABLE_ANT_FAST_DIV: Field = f(0x2000, 13);
pub const AR_PHY_GAIN_2GHZ: u32 = 0xa20c;
pub const AR_PHY_GAIN_2GHZ_XATTEN2_MARGIN: Field = f(0x003e_0000, 17);
pub const AR_PHY_GAIN_2GHZ_XATTEN1_MARGIN: Field = f(0x0001_f000, 12);
pub const AR_PHY_GAIN_2GHZ_XATTEN2_DB: Field = f(0x0000_0fc0, 6);
pub const AR_PHY_GAIN_2GHZ_XATTEN1_DB: Field = f(0x0000_003f, 0);
pub const AR_PHY_FORCE_CLKEN_CCK: u32 = 0xa22c;
pub const AR_PHY_FORCE_CLKEN_CCK_MRC_MUX: u32 = 0x0000_0040;
pub const AR_PHY_POWER_TX_RATE3: u32 = 0xa234;
pub const AR_PHY_POWER_TX_RATE4: u32 = 0xa238;
pub const AR_PHY_TPCRG1: u32 = 0xa258;
pub const AR_PHY_TPCRG1_NUM_PD_GAIN: Field = f(0x0000_c000, 14);
pub const AR_PHY_TPCRG1_PD_GAIN_1: Field = f(0x0003_0000, 16);
pub const AR_PHY_TPCRG1_PD_GAIN_2: Field = f(0x000c_0000, 18);
pub const AR_PHY_TPCRG1_PD_GAIN_3: Field = f(0x0030_0000, 20);
pub const AR_PHY_TPCRG1_PD_CAL_ENABLE: u32 = 0x0040_0000;
pub const AR_PHY_TX_PWRCTRL4: u32 = 0xa264;
pub const AR_PHY_TX_PWRCTRL_PD_AVG_OUT: Field = f(0x0000_01fe, 1);
pub const AR_PHY_ANALOG_SWAP: u32 = 0xa268;
pub const AR_PHY_SWAP_ALT_CHAIN: u32 = 0x0000_0040;
pub const AR_PHY_TPCRG5: u32 = 0xa26c;
pub const AR_PHY_TPCRG5_PD_GAIN_OVERLAP: Field = f(0x0000_000f, 0);
pub const AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_1: Field = f(0x0000_03f0, 4);
pub const AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_2: Field = f(0x0000_fc00, 10);
pub const AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_3: Field = f(0x003f_0000, 16);
pub const AR_PHY_TPCRG5_PD_GAIN_BOUNDARY_4: Field = f(0x0fc0_0000, 22);
pub const AR_PHY_TX_PWRCTRL6_0: u32 = 0xa270;
pub const AR_PHY_TX_PWRCTRL6_1: u32 = 0xb270;
pub const AR_PHY_TX_PWRCTRL_ERR_EST_MODE: Field = f(0x0300_0000, 24);
pub const AR_PHY_TX_PWRCTRL7: u32 = 0xa274;
pub const AR_PHY_TX_PWRCTRL_INIT_TX_GAIN: Field = f(0x01f8_0000, 19);
pub const AR_PHY_TX_PWRCTRL_TX_GAIN_TAB_MAX: Field = f(0x0007_e000, 13);
pub const AR_PHY_TX_PWRCTRL8: u32 = 0xa278;
pub const AR_PHY_TX_PWRCTRL9: u32 = 0xa27c;
pub const AR_PHY_TX_PWRCTRL9_RES_DC_REMOVAL: u32 = 0x8000_0000;
pub const AR_PHY_TX_DESIRED_SCALE_CCK: Field = f(0x0000_7c00, 10);
pub const AR_PHY_TX_GAIN_TBL1: u32 = 0xa300;
pub const AR_PHY_TX_GAIN: Field = f(0x0007_f000, 12);
pub const AR_PHY_TX_GAIN_CLC: Field = f(0x0000_001e, 1);
pub const AR_PHY_CL_CAL_CTL: u32 = 0xa358;
pub const AR_PHY_CL_CAL_ENABLE: u32 = 0x0000_0002;
pub const AR_PHY_PARALLEL_CAL_ENABLE: u32 = 0x0000_0001;
pub const AR_PHY_CLC_TBL1: u32 = 0xa35c;
pub const AR_PHY_CLC_I0: Field = f(0x07ff_0000, 16);
pub const AR_PHY_CLC_Q0: Field = f(0x0000_ffd0, 5);
pub const AR_PHY_POWER_TX_RATE5: u32 = 0xa38c;
pub const AR_PHY_POWER_TX_RATE6: u32 = 0xa390;
pub const AR_PHY_TX_PWRCTRL10: u32 = 0xa394;
pub const AR_PHY_CH0_TX_PWRCTRL11: u32 = 0xa398;
pub const AR_PHY_CH1_TX_PWRCTRL11: u32 = 0xb398;
pub const AR_PHY_TX_PWRCTRL_OLPC_TEMP_COMP: Field = f(0x0000_fc00, 10);
pub const AR_PHY_CAL_CHAINMASK: u32 = 0xa39c;
pub const AR_PHY_VIT_MASK2_M_46_61: u32 = 0xa3a0;
pub const AR_PHY_MASK2_M_31_45: u32 = 0xa3a4;
pub const AR_PHY_MASK2_M_16_30: u32 = 0xa3a8;
pub const AR_PHY_MASK2_M_00_15: u32 = 0xa3ac;
pub const AR_PHY_PILOT_MASK_01_30: u32 = 0xa3b0;
pub const AR_PHY_PILOT_MASK_31_60: u32 = 0xa3b4;
pub const AR_PHY_MASK2_P_15_01: u32 = 0xa3b8;
pub const AR_PHY_MASK2_P_30_16: u32 = 0xa3bc;
pub const AR_PHY_MASK2_P_45_31: u32 = 0xa3c0;
pub const AR_PHY_MASK2_P_61_45: u32 = 0xa3c4;
pub const AR_PHY_POWER_TX_SUB: u32 = 0xa3c8;
pub const AR_PHY_POWER_TX_RATE7: u32 = 0xa3cc;
pub const AR_PHY_POWER_TX_RATE8: u32 = 0xa3d0;
pub const AR_PHY_POWER_TX_RATE9: u32 = 0xa3d4;
pub const AR_PHY_XPA_CFG: u32 = 0xa3d8;
pub const AR_PHY_FORCE_XPA_CFG: Field = f(0x0000_0001, 0);
pub const AR_PHY_CH0_TX_PWRCTRL12: u32 = 0xa3dc;
pub const AR_PHY_CH0_TX_PWRCTRL13: u32 = 0xa3e0;
pub const AR_PHY_CH1_CCA: u32 = 0xa864;
pub const AR9280_PHY_CH1_MINCCA_PWR: Field = f(0x1ff0_0000, 20);
pub const AR_PHY_CH2_CCA: u32 = 0xb864;
pub const AR_PHY_CH1_EXT_CCA: u32 = 0xa9bc;
pub const AR_PHY_CH2_EXT_CCA: u32 = 0xb9bc;

/// The noise-floor registers in reading order (`ar5416_cca_regs`): control
/// channel of chains 0..2, then the extension channel of chains 0..2.
pub const NF_REGS: [u32; 6] = [AR_PHY_CCA, AR_PHY_CH1_CCA, AR_PHY_CH2_CCA, AR_PHY_EXT_CCA, AR_PHY_CH1_EXT_CCA, AR_PHY_CH2_EXT_CCA];

/// Radio revision field (`ar9002_hw_rf_claim`).
pub const AR_RADIO_SREV_MAJOR: u32 = 0xf0;
pub const AR_RAD5133_SREV_MAJOR: u32 = 0xc0;
pub const AR_RAD2133_SREV_MAJOR: u32 = 0xd0;
pub const AR_RAD5122_SREV_MAJOR: u32 = 0xe0;
pub const AR_RAD2122_SREV_MAJOR: u32 = 0xf0;

// ---------------------------------------------------------------------------
// RX filter (`enum ath9k_rx_filter`)
// ---------------------------------------------------------------------------

pub const RX_FILTER_UCAST: u32 = 0x0000_0001;
pub const RX_FILTER_MCAST: u32 = 0x0000_0002;
pub const RX_FILTER_BCAST: u32 = 0x0000_0004;
pub const RX_FILTER_CONTROL: u32 = 0x0000_0008;
pub const RX_FILTER_BEACON: u32 = 0x0000_0010;
pub const RX_FILTER_PROM: u32 = 0x0000_0020;
pub const RX_FILTER_MYBEACON: u32 = 0x0000_0200;
pub const RX_FILTER_COMP_BAR: u32 = 0x0000_0400;
