//! Register offsets and bits (Linux `e1000e/regs.h`, `defines.h`,
//! `ich8lan.h`, `igb/e1000_regs.h`, `e1000_defines.h`). Names are the Linux
//! ones without the `E1000_` prefix, so a line can be looked up there.
//!
//! The same offset sometimes means different registers on different MACs:
//! `0x00010` is `EECD` on the standalone parts and `FEXTNVM6` in the chipset
//! MAC; `0x05B50` is `SWSM` on 82571/igb and `H2ME` on the PCH; `0x000E4` is
//! the 82574 `IVAR` and the PCH `FEXTNVM7`.

pub const CTRL: usize = 0x00000;
pub const STATUS: usize = 0x00008;
/// SPT+: NVM size and the SMBus address/frequency straps.
pub const STRAP: usize = 0x0000C;
pub const EECD: usize = 0x00010;
pub const FEXTNVM6: usize = 0x00010;
pub const EERD: usize = 0x00014;
pub const CTRL_EXT: usize = 0x00018;
pub const MDIC: usize = 0x00020;
pub const FEXTNVM4: usize = 0x00024;
pub const FEXTNVM: usize = 0x00028;
pub const KMRNCTRLSTA: usize = 0x00034;
pub const FEXTNVM3: usize = 0x0003C;
pub const ICR: usize = 0x000C0;
pub const ITR: usize = 0x000C4;
pub const IMS: usize = 0x000D0;
pub const IMC: usize = 0x000D8;
pub const IAM: usize = 0x000E0;
/// 82574 interrupt vector allocation.
pub const IVAR_82574: usize = 0x000E4;
pub const FEXTNVM7: usize = 0x000E4;
pub const LTRV: usize = 0x000F8;
pub const RCTL: usize = 0x00100;
pub const TCTL: usize = 0x00400;
pub const TIPG: usize = 0x00410;
pub const LEDCTL: usize = 0x00E00;
pub const EXTCNF_CTRL: usize = 0x00F00;
pub const EXTCNF_SIZE: usize = 0x00F08;
/// PHY control in the MAC (`E1000_PHY_CTRL`, "POEMB"): LPLU and gigabit
/// disable as the firmware wants them in D0 and in Sx.
pub const PHY_CTRL: usize = 0x00F10;
pub const PCIEANACFG: usize = 0x00F18;
pub const IOSFPC: usize = 0x00F28;
pub const PBA: usize = 0x01000;
pub const PBECCSTS: usize = 0x0100C;
pub const PBA_ECC: usize = 0x01100;
pub const KABGTXD: usize = 0x03004;
/// Queue 0 (the same offsets on e1000e and igb; on 82576+ also aliased at
/// `0x0C000`/`0x0E000`, which Linux does not use for queue 0).
pub const RDBAL: usize = 0x02800;
pub const RDBAH: usize = 0x02804;
pub const RDLEN: usize = 0x02808;
pub const SRRCTL: usize = 0x0280C;
pub const RDH: usize = 0x02810;
pub const RDT: usize = 0x02818;
pub const RDTR: usize = 0x02820;
pub const RXDCTL: usize = 0x02828;
pub const RADV: usize = 0x0282C;
pub const TDBAL: usize = 0x03800;
pub const TDBAH: usize = 0x03804;
pub const TDLEN: usize = 0x03808;
pub const TDH: usize = 0x03810;
pub const TDT: usize = 0x03818;
pub const TXDCTL0: usize = 0x03828;
pub const TARC0: usize = 0x03840;
pub const TXDCTL1: usize = 0x03928;
pub const TARC1: usize = 0x03940;
pub const RXCSUM: usize = 0x05000;
pub const RFCTL: usize = 0x05008;
pub const MTA: usize = 0x05200;
pub const MTA_WORDS: usize = 128;
pub const RAL0: usize = 0x05400;
pub const RAH0: usize = 0x05404;
pub const VMOLR0: usize = 0x05AD0;
pub const WUC: usize = 0x05800;
pub const GCR: usize = 0x05B00;
pub const H2ME: usize = 0x05B50;
pub const SWSM: usize = 0x05B50;
pub const FWSM: usize = 0x05B54;
pub const SW_FW_SYNC: usize = 0x05B5C;
pub const GCR2: usize = 0x05B64;
pub const FEXTNVM9: usize = 0x05BB4;
pub const FEXTNVM11: usize = 0x05BBC;
pub const FFLT_DBG: usize = 0x05F04;
pub const MRQC: usize = 0x05818;
// igb only.
pub const GPIE: usize = 0x01514;
pub const EIMS: usize = 0x01524;
pub const EIMC: usize = 0x01528;
pub const EIAC: usize = 0x0152C;
pub const EIAM: usize = 0x01530;
pub const EICR: usize = 0x01580;
pub const MSIXBM0: usize = 0x01600;
pub const EITR0: usize = 0x01680;
pub const IVAR0: usize = 0x01700;
pub const IVAR_MISC: usize = 0x01740;
pub const PHY_POWER_MGMT: usize = 0x00E14;

// Statistics (clear on read).
pub const CRCERRS: usize = 0x04000;
pub const ALGNERRC: usize = 0x04004;
pub const SYMERRS: usize = 0x04008;
pub const RXERRC: usize = 0x0400C;
pub const MPC: usize = 0x04010;
pub const COLC: usize = 0x04028;
pub const XONRXC: usize = 0x04048;
pub const XOFFRXC: usize = 0x04050;
pub const XOFFTXC: usize = 0x04054;
pub const GPRC: usize = 0x04074;
pub const BPRC: usize = 0x04078;
pub const GPTC: usize = 0x04080;
pub const RNBC: usize = 0x040A0;
pub const RUC: usize = 0x040A4;
pub const ROC: usize = 0x040AC;
pub const TPR: usize = 0x040D0;
pub const TPT: usize = 0x040D4;

/// Everything the driver touches lies below this (`FFLT_DBG` is the last),
/// except the SPT+ flash registers at `nvm::FLASH_BASE`.
pub const WINDOW: usize = 0x8000;
/// SPT+: the window including the flash registers.
pub const WINDOW_FLASH: usize = 0x10000;

// CTRL
pub const CTRL_FD: u32 = 1 << 0;
pub const CTRL_GIO_MASTER_DISABLE: u32 = 1 << 2;
pub const CTRL_ASDE: u32 = 1 << 5;
pub const CTRL_SLU: u32 = 1 << 6;
pub const CTRL_SPD_100: u32 = 1 << 8;
pub const CTRL_SPD_1000: u32 = 1 << 9;
pub const CTRL_FRCSPD: u32 = 1 << 11;
pub const CTRL_FRCDPX: u32 = 1 << 12;
pub const CTRL_LANPHYPC_OVERRIDE: u32 = 1 << 16;
pub const CTRL_LANPHYPC_VALUE: u32 = 1 << 17;
pub const CTRL_MEHE: u32 = 1 << 19;
pub const CTRL_RST: u32 = 1 << 26;
pub const CTRL_PHY_RST: u32 = 1 << 31;

// STATUS
pub const STATUS_FD: u32 = 1 << 0;
pub const STATUS_LU: u32 = 1 << 1;
pub const STATUS_FUNC_SHIFT: u32 = 2;
pub const STATUS_FUNC_MASK: u32 = 3 << 2;
pub const STATUS_SPEED_SHIFT: u32 = 6;
pub const STATUS_LAN_INIT_DONE: u32 = 1 << 9;
pub const STATUS_PHYRA: u32 = 1 << 10;
pub const STATUS_GIO_MASTER_ENABLE: u32 = 1 << 19;
/// igb (82580+): a global device reset happened.
pub const STATUS_DEV_RST_SET: u32 = 1 << 20;

pub const EECD_AUTO_RD: u32 = 1 << 9;

/// `EERD` of 82571+ and igb (the 8254x layout of `net::e1000` differs).
pub const EERD_START: u32 = 1 << 0;
pub const EERD_DONE: u32 = 1 << 1;
pub const EERD_ADDR_SHIFT: u32 = 2;
pub const EERD_DATA_SHIFT: u32 = 16;

// CTRL_EXT
pub const CTRL_EXT_LPCD: u32 = 1 << 2;
pub const CTRL_EXT_FORCE_SMBUS: u32 = 1 << 11;
pub const CTRL_EXT_SPD_BYPS: u32 = 1 << 15;
pub const CTRL_EXT_RO_DIS: u32 = 1 << 17;
pub const CTRL_EXT_PHYPDEN: u32 = 1 << 20;
pub const CTRL_EXT_DRV_LOAD: u32 = 1 << 28;
pub const CTRL_EXT_DMA_DYN_CLK_EN: u32 = 1 << 19;

// Interrupt causes (ICR/IMS/IMC).
pub const ICR_TXDW: u32 = 1 << 0;
pub const ICR_LSC: u32 = 1 << 2;
pub const ICR_RXSEQ: u32 = 1 << 3;
pub const ICR_RXDMT0: u32 = 1 << 4;
pub const ICR_RXO: u32 = 1 << 6;
/// Receive timer (e1000e); "descriptor write-back" `RXDW` on igb, same bit.
pub const ICR_RXT0: u32 = 1 << 7;
/// 82574 in MSI-X mode: receive queue 0, transmit queue 0, other causes.
pub const ICR_RXQ0: u32 = 1 << 20;
pub const ICR_TXQ0: u32 = 1 << 22;
pub const ICR_OTHER: u32 = 1 << 24;

// RCTL
pub const RCTL_EN: u32 = 1 << 1;
pub const RCTL_SBP: u32 = 1 << 2;
pub const RCTL_UPE: u32 = 1 << 3;
pub const RCTL_MPE: u32 = 1 << 4;
pub const RCTL_LPE: u32 = 1 << 5;
pub const RCTL_LBM_MASK: u32 = 3 << 6;
pub const RCTL_RDMTS_MASK: u32 = 3 << 8;
pub const RCTL_DTYP_MASK: u32 = 3 << 10;
pub const RCTL_MO_MASK: u32 = 3 << 12;
pub const RCTL_BAM: u32 = 1 << 15;
/// `BSIZE` 00 with `BSEX` 0: 2048-byte buffers.
pub const RCTL_SZ_MASK: u32 = 3 << 16;
pub const RCTL_VFE: u32 = 1 << 18;
pub const RCTL_BSEX: u32 = 1 << 25;
pub const RCTL_SECRC: u32 = 1 << 26;
/// The receive descriptor minimum threshold as sixteenths (SPT `IOSFPC`).
pub const RCTL_RDMTS_HEX: u32 = 1 << 16;

// TCTL
pub const TCTL_EN: u32 = 1 << 1;
pub const TCTL_PSP: u32 = 1 << 3;
pub const TCTL_CT_SHIFT: u32 = 4;
pub const TCTL_CT_MASK: u32 = 0xFF << 4;
pub const TCTL_COLD_SHIFT: u32 = 12;
pub const TCTL_COLD_MASK: u32 = 0x3FF << 12;
pub const TCTL_RTLC: u32 = 1 << 24;
pub const TCTL_MULR: u32 = 1 << 28;
pub const COLLISION_THRESHOLD: u32 = 15;
pub const COLLISION_DISTANCE: u32 = 63;

/// `TIPG`: IPGT 8, IPGR1 8, IPGR2 6 — the copper default of the family.
pub const TIPG_DEFAULT: u32 = 8 | (8 << 10) | (6 << 20);
pub const TIPG_IPGT_MASK: u32 = 0x3FF;

// TXDCTL (e1000e): granularity in descriptors, write back each, prefetch 31.
pub const TXDCTL_PTHRESH_MASK: u32 = 0x3F;
pub const TXDCTL_WTHRESH_MASK: u32 = 0x3F << 16;
pub const TXDCTL_GRAN: u32 = 1 << 24;
pub const TXDCTL_FULL_TX_DESC_WB: u32 = 0x0101_0000;
pub const TXDCTL_MAX_TX_DESC_PREFETCH: u32 = 0x0100_001F;
/// igb: queue enable in `RXDCTL`/`TXDCTL`.
pub const XDCTL_QUEUE_ENABLE: u32 = 1 << 25;

// SRRCTL (igb)
pub const SRRCTL_BSIZEPKT_SHIFT: u32 = 10;
pub const SRRCTL_BSIZEHDR_SHIFT: u32 = 2;
pub const SRRCTL_DESCTYPE_ADV_ONEBUF: u32 = 1 << 25;
pub const SRRCTL_DROP_EN: u32 = 1 << 31;

// RFCTL
pub const RFCTL_NFSW_DIS: u32 = 1 << 6;
pub const RFCTL_NFSR_DIS: u32 = 1 << 7;
pub const RFCTL_EXTEN: u32 = 1 << 15;
pub const RFCTL_IPV6_EX_DIS: u32 = 1 << 16;
pub const RFCTL_NEW_IPV6_EXT_DIS: u32 = 1 << 17;

/// `RAH.AV`: the receive address entry is valid.
pub const RAH_AV: u32 = 1 << 31;

/// `GCR`: the six "no snoop" bits; zero means snooped DMA.
pub const GCR_NO_SNOOP_ALL: u32 = 0x3F;

// EXTCNF_CTRL
/// The software flag (ICH/PCH) — the same bit is "MDIO software ownership"
/// on 82573/82574/82583.
pub const EXTCNF_CTRL_LCD_WRITE_ENABLE: u32 = 1 << 0;
pub const EXTCNF_CTRL_OEM_WRITE_ENABLE: u32 = 1 << 3;
pub const EXTCNF_CTRL_SWFLAG: u32 = 1 << 5;
pub const EXTCNF_CTRL_GATE_PHY_CFG: u32 = 1 << 7;

// FWSM (ICH/PCH)
pub const FWSM_RSPCIPHY: u32 = 1 << 6;
pub const FWSM_ULP_CFG_DONE: u32 = 1 << 10;
pub const FWSM_FW_VALID: u32 = 1 << 15;

// H2ME (PCH LPT+)
pub const H2ME_ULP: u32 = 1 << 11;
pub const H2ME_ENFORCE_SETTINGS: u32 = 1 << 12;

// SWSM (82571/82572, igb)
pub const SWSM_SMBI: u32 = 1 << 0;
pub const SWSM_SWESMBI: u32 = 1 << 1;
/// 82573: "driver loaded" lives in SWSM, not in CTRL_EXT.
pub const SWSM_DRV_LOAD: u32 = 1 << 3;

/// `SW_FW_SYNC` mask of the PHY of PCI function `n` (igb); firmware's bit is
/// this shifted left by 16.
#[must_use]
pub const fn swfw_phy_mask(function: u32) -> u32 {
    match function {
        0 => 0x02,
        1 => 0x04,
        2 => 0x20,
        _ => 0x40,
    }
}

// FEXTNVM*
/// `FEXTNVM`: software must load the PHY configuration (mobile boards).
pub const FEXTNVM_SW_CONFIG_ICH8M: u32 = 1 << 27;
pub const FEXTNVM4_BEACON_DURATION_MASK: u32 = 0x7;
pub const FEXTNVM4_BEACON_DURATION_8USEC: u32 = 0x7;
pub const FEXTNVM3_PHY_CFG_COUNTER_MASK: u32 = 0x0C00_0000;
pub const FEXTNVM3_PHY_CFG_COUNTER_50MSEC: u32 = 0x0800_0000;
pub const FEXTNVM6_REQ_PLL_CLK: u32 = 1 << 8;
pub const FEXTNVM6_K1_OFF_ENABLE: u32 = 1 << 31;
pub const FEXTNVM7_SIDE_CLK_UNGATE: u32 = 1 << 2;
pub const FEXTNVM7_DISABLE_SMB_PERST: u32 = 1 << 5;
pub const FEXTNVM9_IOSFSB_CLKGATE_DIS: u32 = 1 << 11;
pub const FEXTNVM9_IOSFSB_CLKREQ_DIS: u32 = 1 << 12;
pub const FEXTNVM11_DISABLE_MULR_FIX: u32 = 1 << 13;

// PHY_CTRL
pub const PHY_CTRL_D0A_LPLU: u32 = 1 << 1;
pub const PHY_CTRL_NOND0A_LPLU: u32 = 1 << 2;
pub const PHY_CTRL_NOND0A_GBE_DISABLE: u32 = 1 << 3;
pub const PHY_CTRL_GBE_DISABLE: u32 = 1 << 6;

// STRAP
pub const STRAP_SMBUS_ADDRESS_MASK: u32 = 0x00FE_0000;
pub const STRAP_SMBUS_ADDRESS_SHIFT: u32 = 17;
pub const STRAP_SMT_FREQ_MASK: u32 = 0x0000_3000;
pub const STRAP_SMT_FREQ_SHIFT: u32 = 12;

/// Packet buffer allocation of the chipset MACs from 82577 on, KiB of
/// receive buffer (`e1000_pch*_info.pba`).
pub const PBA_PCH: u32 = 26;

pub const PBECCSTS_ECC_ENABLE: u32 = 1 << 16;
pub const PBA_ECC_CORR_EN: u32 = 1 << 0;
pub const KABGTXD_BGSQLBIAS: u32 = 0x0005_0000;
pub const FFLT_DBG_DONT_GATE_WAKE_DMA_CLK: u32 = 1 << 12;
/// SPT: transmit arbitration — three outstanding requests down to two.
pub const TARC0_CB_MULTIQ_3_REQ: u32 = 3 << 28;
pub const TARC0_CB_MULTIQ_2_REQ: u32 = 2 << 28;

// KMRNCTRLSTA (Kumeran, the MAC–PHY interconnect of the chipset parts)
pub const KMRN_OFFSET_SHIFT: u32 = 16;
pub const KMRN_OFFSET_MASK: u32 = 0x1F << 16;
pub const KMRN_REN: u32 = 1 << 21;
pub const KMRN_TIMEOUTS: u8 = 0x4;
pub const KMRN_K1_CONFIG: u8 = 0x7;
pub const KMRN_INBAND_PARAM: u8 = 0x9;
pub const KMRN_K1_ENABLE: u16 = 0x0002;

/// The word written to `KMRNCTRLSTA` to read Kumeran register `offset`.
#[must_use]
pub const fn kmrn_read(offset: u8) -> u32 {
    (((offset as u32) << KMRN_OFFSET_SHIFT) & KMRN_OFFSET_MASK) | KMRN_REN
}

/// The word written to `KMRNCTRLSTA` to write `data` to Kumeran register `offset`.
#[must_use]
pub const fn kmrn_write(offset: u8, data: u16) -> u32 {
    (((offset as u32) << KMRN_OFFSET_SHIFT) & KMRN_OFFSET_MASK) | data as u32
}

// igb interrupts
pub const GPIE_NSICR: u32 = 1 << 0;
pub const GPIE_MSIX_MODE: u32 = 1 << 4;
pub const GPIE_PBA: u32 = 1 << 31;
pub const IVAR_VALID: u32 = 0x80;
/// 82575 `MSIXBM`: receive queue 0, transmit queue 0, other causes.
pub const EICR_RX_QUEUE0: u32 = 1 << 0;
pub const EICR_TX_QUEUE0: u32 = 1 << 8;
pub const EICR_OTHER: u32 = 1 << 31;
/// igb (82580+): `PHY_POWER_MGMT.GO_LINKD` — "go link disconnect", the PHY
/// stays without link while it is set.
pub const PM_GO_LINKD: u32 = 1 << 5;
pub const VMOLR_AUPE: u32 = 1 << 24;
pub const VMOLR_BAM: u32 = 1 << 27;

// LTR (PCH LPT+)
pub const LTRV_VALUE_MASK: u32 = 0x3FF;
pub const LTRV_SCALE_SHIFT: u32 = 10;
pub const LTRV_SCALE_MASK: u32 = 7 << 10;
pub const LTRV_SCALE_MAX: u32 = 5;
pub const LTRV_REQ_SHIFT: u32 = 15;
pub const LTRV_NOSNOOP_SHIFT: u32 = 16;
pub const LTRV_SEND: u32 = 1 << 30;
/// PCI config offset of the platform's LTR limits (snoop, then no-snoop).
pub const PCI_LTR_CAP_LPT: usize = 0xA8;
/// SPT+: PCI config word telling that the descriptor rings need a flush
/// before a reset.
pub const PCICFG_DESC_RING_STATUS: usize = 0xE4;
pub const FLUSH_DESC_REQUIRED: u16 = 0x100;
/// `RXDCTL` granularity: descriptors, not cache lines.
pub const RXDCTL_THRESH_UNIT_DESC: u32 = 1 << 24;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kumeran_words() {
        // Read K1_CONFIG: offset 7 in bits 20:16 and REN.
        assert_eq!(kmrn_read(KMRN_K1_CONFIG), 0x0027_0000);
        assert_eq!(kmrn_write(KMRN_TIMEOUTS, 0xFFFF), 0x0004_FFFF);
        assert_eq!(kmrn_write(KMRN_INBAND_PARAM, 0x3F), 0x0009_003F);
    }

    #[test]
    fn swfw_masks() {
        assert_eq!([swfw_phy_mask(0), swfw_phy_mask(1), swfw_phy_mask(2), swfw_phy_mask(3)], [2, 4, 0x20, 0x40]);
    }

    #[test]
    fn values_match_linux() {
        assert_eq!(TIPG_DEFAULT, 0x0060_2008);
        assert_eq!(KABGTXD_BGSQLBIAS, 0x50000);
        assert_eq!(FEXTNVM6_K1_OFF_ENABLE, 0x8000_0000);
        assert_eq!(FEXTNVM11_DISABLE_MULR_FIX, 0x2000);
        assert_eq!(H2ME_ENFORCE_SETTINGS | H2ME_ULP, 0x1800);
        assert_eq!(SRRCTL_DESCTYPE_ADV_ONEBUF, 0x0200_0000);
        assert_eq!(XDCTL_QUEUE_ENABLE, 0x0200_0000);
    }
}
