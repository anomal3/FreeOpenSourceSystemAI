//! Register map: CSR (control/status, BAR0 offsets), HBUS (indirect access to
//! peripheral registers and device memory), FH (the DMA engine of the gen1
//! transport) and the peripheral ("PRPH") addresses the driver touches.
//! Names as in Linux `iwl-csr.h`, `iwl-fh.h`, `iwl-prph.h`.

// --- CSR -------------------------------------------------------------------

pub const CSR_HW_IF_CONFIG_REG: usize = 0x000;
pub const CSR_INT_COALESCING: usize = 0x004;
pub const CSR_INT: usize = 0x008;
pub const CSR_INT_MASK: usize = 0x00c;
pub const CSR_FH_INT_STATUS: usize = 0x010;
pub const CSR_GPIO_IN: usize = 0x018;
pub const CSR_RESET: usize = 0x020;
pub const CSR_GP_CNTRL: usize = 0x024;
pub const CSR_HW_REV: usize = 0x028;
pub const CSR_FUNC_SCRATCH: usize = 0x02c;
pub const CSR_GIO_REG: usize = 0x03C;
pub const CSR_CTXT_INFO_BA: usize = 0x040;
pub const CSR_GP_UCODE_REG: usize = 0x048;
pub const CSR_GP_DRIVER_REG: usize = 0x050;
pub const CSR_UCODE_DRV_GP1: usize = 0x054;
pub const CSR_UCODE_DRV_GP1_SET: usize = 0x058;
pub const CSR_UCODE_DRV_GP1_CLR: usize = 0x05c;
pub const CSR_UCODE_DRV_GP2: usize = 0x060;
pub const CSR_MBOX_SET_REG: usize = 0x088;
pub const CSR_HW_RF_ID: usize = 0x09c;
pub const CSR_GIO_CHICKEN_BITS: usize = 0x100;
pub const CSR_CTXT_INFO_BOOT_CTRL: usize = 0x0;
pub const CSR_CTXT_INFO_ADDR: usize = 0x118;
pub const CSR_IML_DATA_ADDR: usize = 0x120;
pub const CSR_IML_SIZE_ADDR: usize = 0x128;
pub const CSR_IML_RESP_ADDR: usize = 0x12c;
pub const CSR_MAC_SHADOW_REG_CTRL: usize = 0x0a8;
pub const CSR_ANA_PLL_CFG: usize = 0x20c;
pub const CSR_DBG_HPET_MEM_REG: usize = 0x240;
pub const CSR_DBG_LINK_PWR_MGMT_REG: usize = 0x250;

/// `CSR_HW_IF_CONFIG_REG` bits.
pub const HW_IF_CONFIG_BIT_MAC_SI: u32 = 0x0000_0100;
pub const HW_IF_CONFIG_BIT_RADIO_SI: u32 = 0x0000_0200;
pub const HW_IF_CONFIG_BIT_HAP_WAKE_L1A: u32 = 0x0008_0000;
pub const HW_IF_CONFIG_BIT_NIC_READY: u32 = 0x0040_0000;
pub const HW_IF_CONFIG_BIT_NIC_PREPARE_DONE: u32 = 0x0200_0000;
pub const HW_IF_CONFIG_PREPARE: u32 = 0x0800_0000;

/// `CSR_INT` causes.
pub const INT_BIT_FH_RX: u32 = 1 << 31;
pub const INT_BIT_HW_ERR: u32 = 1 << 29;
pub const INT_BIT_RX_PERIODIC: u32 = 1 << 28;
pub const INT_BIT_FH_TX: u32 = 1 << 27;
pub const INT_BIT_SCD: u32 = 1 << 26;
pub const INT_BIT_SW_ERR: u32 = 1 << 25;
pub const INT_BIT_RF_KILL: u32 = 1 << 7;
pub const INT_BIT_CT_KILL: u32 = 1 << 6;
pub const INT_BIT_SW_RX: u32 = 1 << 3;
pub const INT_BIT_WAKEUP: u32 = 1 << 1;
pub const INT_BIT_ALIVE: u32 = 1 << 0;

/// `CSR_FH_INT_STATUS` bits.
pub const FH_INT_BIT_ERR: u32 = 1 << 29;
pub const FH_INT_BIT_HI_PRIOR: u32 = 1 << 30;
pub const FH_INT_BIT_RX_CHNL1: u32 = 1 << 17;
pub const FH_INT_BIT_RX_CHNL0: u32 = 1 << 16;
pub const FH_INT_BIT_TX_CHNL1: u32 = 1 << 1;
pub const FH_INT_BIT_TX_CHNL0: u32 = 1 << 0;

pub const RESET_REG_FLAG_NEVO_RESET: u32 = 0x0000_0001;
pub const RESET_REG_FLAG_FORCE_NMI: u32 = 0x0000_0002;
pub const RESET_REG_FLAG_SW_RESET: u32 = 0x0000_0080;
pub const RESET_REG_FLAG_MASTER_DISABLED: u32 = 0x0000_0100;
pub const RESET_REG_FLAG_STOP_MASTER: u32 = 0x0000_0200;
pub const RESET_LINK_PWR_MGMT_DISABLED: u32 = 0x8000_0000;

/// `CSR_GP_CNTRL` bits.
pub const GP_CNTRL_MAC_CLOCK_READY: u32 = 0x0000_0001;
pub const GP_CNTRL_INIT_DONE: u32 = 0x0000_0004;
pub const GP_CNTRL_MAC_ACCESS_REQ: u32 = 0x0000_0008;
pub const GP_CNTRL_GOING_TO_SLEEP: u32 = 0x0000_0010;
pub const GP_CNTRL_XTAL_ON: u32 = 0x0000_0400;
pub const GP_CNTRL_HW_RF_KILL_SW: u32 = 0x0800_0000;
pub const GP_CNTRL_VAL_MAC_ACCESS_EN: u32 = 0x0000_0001;

pub const GIO_REG_VAL_L0S_DISABLED: u32 = 0x0000_0002;
pub const GIO_CHICKEN_BITS_L1A_NO_L0S_RX: u32 = 0x0080_0000;
pub const GIO_CHICKEN_BITS_DIS_L0S_EXIT_TIMER: u32 = 0x2000_0000;
pub const DBG_HPET_MEM_REG_VAL: u32 = 0xFFFF_0000;
pub const MBOX_SET_REG_OS_ALIVE: u32 = 1 << 5;

pub const UCODE_SW_BIT_RFKILL: u32 = 0x0000_0002;
pub const UCODE_DRV_GP1_BIT_CMD_BLOCKED: u32 = 0x0000_0004;

/// `CSR_CTXT_INFO_BOOT_CTRL`: let the firmware boot from the context info.
pub const AUTO_FUNC_BOOT_ENA: u32 = 1 << 1;

/// `CSR_INT_COALESCING` default: 64 µs units… Linux `IWL_HOST_INT_TIMEOUT_DEF`.
pub const HOST_INT_TIMEOUT_DEF: u8 = 0x40;

// --- HBUS: peripheral registers and device memory, indirectly -----------------

pub const HBUS_TARG_MEM_RADDR: usize = 0x40c;
pub const HBUS_TARG_MEM_WADDR: usize = 0x410;
pub const HBUS_TARG_MEM_WDAT: usize = 0x418;
pub const HBUS_TARG_MEM_RDAT: usize = 0x41c;
pub const HBUS_TARG_PRPH_WADDR: usize = 0x444;
pub const HBUS_TARG_PRPH_RADDR: usize = 0x448;
pub const HBUS_TARG_PRPH_WDAT: usize = 0x44c;
pub const HBUS_TARG_PRPH_RDAT: usize = 0x450;
/// Write pointer of a TX queue: index | queue << 8 (gen1) or << 16 (gen2).
pub const HBUS_TARG_WRPTR: usize = 0x460;

/// The address word for `HBUS_TARG_PRPH_[RW]ADDR`: masked address with the
/// "4 bytes" access size in bits 24–25.
#[must_use]
pub const fn prph_address(address: u32, mask: u32) -> u32 {
    (address & mask) | (3 << 24)
}

/// Gen2 TX write pointer word.
#[must_use]
pub const fn wrptr_gen2(queue: u16, index: u16) -> u32 {
    (index as u32) | ((queue as u32) << 16)
}

/// Gen1 TX write pointer word.
#[must_use]
pub const fn wrptr_gen1(queue: u16, index: u16) -> u32 {
    (index as u32 & 0xff) | ((queue as u32) << 8)
}

// --- peripheral registers (through HBUS) ------------------------------------

pub const UREG_CHICK: u32 = 0xA05C00;
pub const UREG_CHICK_MSI_ENABLE: u32 = 1 << 24;
pub const UREG_CHICK_MSIX_ENABLE: u32 = 1 << 25;
pub const UREG_DOORBELL_TO_ISR6: u32 = 0xA05C04;
pub const UREG_DOORBELL_TO_ISR6_NMI_BIT: u32 = 1 << 0;
pub const UREG_DOORBELL_TO_ISR6_PNVM: u32 = 1 << 20;
pub const UREG_UMAC_CURRENT_PC: u32 = 0xa05c18;
pub const UREG_LMAC1_CURRENT_PC: u32 = 0xa05c1c;
pub const UREG_UCODE_LOAD_STATUS: u32 = 0xa05c40;
pub const UREG_CPU_INIT_RUN: u32 = 0xa05c44;
pub const WFPM_CTRL_REG: u32 = 0xA03030;
pub const WFPM_AUX_CTL_AUX_IF_MAC_OWNER: u32 = 0x8000_0000;
pub const WFPM_GP2: u32 = 0xA030B4;
pub const WFPM_OTP_CFG1_ADDR: u32 = 0x00a03098;
pub const SB_CPU_1_STATUS: u32 = 0xA01E30;
pub const SB_CPU_2_STATUS: u32 = 0xA01E34;
pub const UMAG_SB_CPU_1_STATUS: u32 = 0xA038C0;
pub const UMAG_SB_CPU_2_STATUS: u32 = 0xA038C4;
pub const SD_REG_VER: u32 = 0xa29600;
pub const SD_REG_VER_GEN2: u32 = 0x00a2b800;
pub const CNVI_AUX_MISC_CHIP: u32 = 0xA200B0;
pub const RELEASE_CPU_RESET: u32 = 0x300C;
pub const RELEASE_CPU_RESET_BIT: u32 = 1 << 24;
pub const LMPM_CHICK: u32 = 0xA01FF8;
pub const LMPM_CHICK_EXTENDED_ADDR_SPACE: u32 = 0x01;
pub const LMPM_SECURE_UCODE_LOAD_CPU2_HDR_ADDR: u32 = 0x1E7C;
pub const LMPM_SECURE_CPU2_HDR_MEM_SPACE: u32 = 0x420400;
pub const FW_MEM_EXTENDED_START: u32 = 0x40000;
pub const FW_MEM_EXTENDED_END: u32 = 0x57FFF;
/// MAC address straps of the 8000 family (`WFMP_MAC_ADDR_*`).
pub const WFMP_MAC_ADDR_0: u32 = 0xA03080;
pub const WFMP_MAC_ADDR_1: u32 = 0xA03084;

// APMG (7000 family power management)
pub const APMG_CLK_EN_REG: u32 = 0x3004;
pub const APMG_CLK_VAL_DMA_CLK_RQT: u32 = 0x0000_0200;
pub const APMG_PCIDEV_STT_REG: u32 = 0x3010;
pub const APMG_PCIDEV_STT_VAL_L1_ACT_DIS: u32 = 0x0000_0800;
pub const APMG_RTC_INT_STT_REG: u32 = 0x301c;
pub const APMG_RTC_INT_STT_RFKILL: u32 = 0x1000_0000;
pub const APMG_PS_CTRL_REG: u32 = 0x300c;
pub const APMG_PS_CTRL_MSK_PWR_SRC: u32 = 0x0300_0000;
pub const APMG_PS_CTRL_VAL_PWR_SRC_VMAIN: u32 = 0x0000_0000;
pub const OSC_CLK: u32 = 0xa04068;
pub const OSC_CLK_FORCE_CONTROL: u32 = 0x8;

// --- FH: the gen1 DMA engine (BAR offsets) ----------------------------------

pub const FH_MEM_LOWER_BOUND: usize = 0x1000;
/// TX DMA channel config (`FH_TCSR_CHNL_TX_CONFIG_REG(ch)`).
#[must_use]
pub const fn fh_tcsr_config(channel: usize) -> usize {
    0x1D00 + 0x20 * channel
}
#[must_use]
pub const fn fh_tcsr_buf_sts(channel: usize) -> usize {
    0x1D00 + 0x20 * channel + 0x8
}
/// Service channel (firmware load).
pub const FH_SRVC_CHNL: usize = 9;
#[must_use]
pub const fn fh_srvc_sram_addr(channel: usize) -> usize {
    0x19C8 + (channel - 9) * 4
}
#[must_use]
pub const fn fh_tfdib_ctrl0(channel: usize) -> usize {
    0x1900 + 0x8 * channel
}
#[must_use]
pub const fn fh_tfdib_ctrl1(channel: usize) -> usize {
    0x1900 + 0x8 * channel + 0x4
}
pub const FH_TCSR_TX_CONFIG_DMA_CHNL_PAUSE: u32 = 0x0000_0000;
pub const FH_TCSR_TX_CONFIG_DMA_CHNL_ENABLE: u32 = 0x8000_0000;
pub const FH_TCSR_TX_CONFIG_DMA_CREDIT_DISABLE: u32 = 0x0000_0000;
pub const FH_TCSR_TX_CONFIG_DMA_CREDIT_ENABLE: u32 = 0x0000_0008;
pub const FH_TCSR_TX_CONFIG_CIRQ_HOST_ENDTFD: u32 = 0x0010_0000;
pub const FH_TCSR_BUF_STS_TFDB_VALID: u32 = 0x0000_0003;
pub const FH_TCSR_BUF_STS_POS_TB_NUM: u32 = 20;
pub const FH_TCSR_BUF_STS_POS_TB_IDX: u32 = 12;
pub const FH_MEM_TFDIB_DRAM_ADDR_LSB_MSK: u32 = 0xFFFF_FFFF;
pub const FH_MEM_TFDIB_REG1_ADDR_BITSHIFT: u32 = 28;
/// Largest firmware chunk one service-channel transfer moves.
pub const FH_MEM_TB_MAX_LENGTH: usize = 0x0002_0000;
pub const FH_UCODE_LOAD_STATUS: usize = 0x1AF0;
pub const FH_KW_MEM_ADDR_REG: usize = 0x197C;
pub const FH_TX_CHICKEN_BITS_REG: usize = 0x1E98;
pub const FH_TX_CHICKEN_BITS_SCD_AUTO_RETRY_EN: u32 = 0x0000_0002;

/// TFD ring base of a gen1 queue (`FH_MEM_CBBC_QUEUE`), 256-byte units.
#[must_use]
pub const fn fh_cbbc_queue(queue: usize) -> usize {
    if queue < 16 {
        0x19D0 + queue * 4
    } else if queue < 20 {
        0x1BF0 + (queue - 16) * 4
    } else {
        0x1B20 + (queue - 20) * 4
    }
}

// Legacy (7000/8000) RX channel 0
pub const FH_MEM_RCSR_CHNL0_CONFIG_REG: usize = 0x1C00;
pub const FH_RSCSR_CHNL0_STTS_WPTR_REG: usize = 0x1BC0;
pub const FH_RSCSR_CHNL0_RBDCB_BASE_REG: usize = 0x1BC4;
pub const FH_RSCSR_CHNL0_WPTR: usize = 0x1BC8;
pub const FH_RSCSR_CHNL0_RDPTR: usize = 0x1BCC;
pub const FH_MEM_RCSR_CHNL0_RBDCB_WPTR: usize = 0x1C08;
pub const FH_MEM_RCSR_CHNL0_FLUSH_RB_REQ: usize = 0x1C10;
pub const FH_RSCSR_CHNL0_RBDCB_WPTR_REG: usize = 0x1BC8;
pub const FH_MEM_RSSR_RX_STATUS_REG: usize = 0x1C44;
pub const FH_RCSR_RX_CONFIG_CHNL_EN_ENABLE_VAL: u32 = 0x8000_0000;
pub const FH_RCSR_CHNL0_RX_IGNORE_RXF_EMPTY: u32 = 0x0000_0004;
pub const FH_RCSR_CHNL0_RX_CONFIG_IRQ_DEST_INT_HOST_VAL: u32 = 0x0000_1000;
pub const FH_RCSR_RX_CONFIG_REG_VAL_RB_SIZE_4K: u32 = 0x0000_0000;
pub const FH_RCSR_RX_CONFIG_REG_IRQ_RBTH_POS: u32 = 4;
pub const FH_RCSR_RX_CONFIG_RBDCB_SIZE_POS: u32 = 20;
pub const RX_RB_TIMEOUT: u32 = 0x11;

// 9000 multi-queue RX (RFH, peripheral addresses)
pub const RFH_RXF_DMA_CFG: u32 = 0xA09820;
pub const RFH_RXF_RXQ_ACTIVE: u32 = 0xA0980C;
pub const RFH_GEN_CFG: u32 = 0xA09800;
#[must_use]
pub const fn rfh_q_frbdcb_ba_lsb(q: u32) -> u32 {
    0xA08000 + q * 8
}
#[must_use]
pub const fn rfh_q_frbdcb_widx(q: u32) -> u32 {
    0xA08080 + q * 4
}
#[must_use]
pub const fn rfh_q_frbdcb_ridx(q: u32) -> u32 {
    0xA080C0 + q * 4
}
#[must_use]
pub const fn rfh_q_urbdcb_ba_lsb(q: u32) -> u32 {
    0xA08100 + q * 8
}
#[must_use]
pub const fn rfh_q_urbdcb_widx(q: u32) -> u32 {
    0xA08180 + q * 4
}
#[must_use]
pub const fn rfh_q_urbd_stts_wptr_lsb(q: u32) -> u32 {
    0xA08200 + q * 8
}
/// Free-ring write index, in BAR space (`RFH_Q_FRBDCB_WIDX_TRG`).
#[must_use]
pub const fn rfh_q_frbdcb_widx_trg(q: usize) -> usize {
    0x1C80 + q * 4
}
pub const RFH_DMA_EN_ENABLE_VAL: u32 = 1 << 31;
pub const RFH_RXF_DMA_RB_SIZE_4K: u32 = 0x4 << 16;
pub const RFH_RXF_DMA_MIN_RB_4_8: u32 = 0x0300_0000;
pub const RFH_RXF_DMA_DROP_TOO_LARGE_MASK: u32 = 0x0400_0000;
pub const RFH_RXF_DMA_RBDCB_SIZE_512: u32 = 0x9 << 20;
pub const RFH_GEN_CFG_RFH_DMA_SNOOP: u32 = 1 << 1;
pub const RFH_GEN_CFG_SERVICE_DMA_SNOOP: u32 = 1 << 0;
pub const RFH_GEN_CFG_RB_CHUNK_SIZE_64: u32 = 0 << 4;
pub const RFH_GEN_CFG_RB_CHUNK_SIZE_128: u32 = 1 << 4;

// Gen1 scheduler (PRPH)
pub const SCD_SRAM_BASE_ADDR: u32 = 0xa02c00 + 0x0;
pub const SCD_DRAM_BASE_ADDR: u32 = 0xa02c00 + 0x8;
pub const SCD_AIT: u32 = 0xa02c00 + 0x0c;
pub const SCD_TXFACT: u32 = 0xa02c00 + 0x10;
pub const SCD_ACTIVE: u32 = 0xa02c00 + 0x14;
pub const SCD_QUEUECHAIN_SEL: u32 = 0xa02c00 + 0xe8;
pub const SCD_CHAINEXT_EN: u32 = 0xa02c00 + 0x244;
pub const SCD_AGGR_SEL: u32 = 0xa02c00 + 0x248;
pub const SCD_INTERRUPT_MASK: u32 = 0xa02c00 + 0x108;
pub const SCD_GP_CTRL: u32 = 0xa02c00 + 0x1a8;
pub const SCD_EN_CTRL: u32 = 0xa02c00 + 0x254;
pub const SCD_GP_CTRL_AUTO_ACTIVE_MODE: u32 = 1 << 18;
pub const SCD_GP_CTRL_ENABLE_31_QUEUES: u32 = 1 << 0;
#[must_use]
pub const fn scd_queue_rdptr(q: u32) -> u32 {
    if q < 20 { 0xa02c00 + 0x68 + q * 4 } else { 0xa02c00 + 0x2B4 + (q - 20) * 4 }
}
#[must_use]
pub const fn scd_queue_status_bits(q: u32) -> u32 {
    if q < 20 { 0xa02c00 + 0x10c + q * 4 } else { 0xa02c00 + 0x334 + (q - 20) * 4 }
}
/// Scheduler context in device SRAM (offsets from `SCD_SRAM_BASE_ADDR`'s value).
pub const SCD_CONTEXT_MEM_LOWER_BOUND: u32 = 0x600;
#[must_use]
pub const fn scd_context_queue_offset(q: u32) -> u32 {
    SCD_CONTEXT_MEM_LOWER_BOUND + q * 8
}
#[must_use]
pub const fn scd_trans_tbl_offset_queue(q: u32) -> u32 {
    (0x7E0 + q * 2) & 0xfffc
}
pub const SCD_QUEUE_STTS_REG_POS_ACTIVE: u32 = 3;
pub const SCD_QUEUE_STTS_REG_POS_TXF: u32 = 0;
pub const SCD_QUEUE_STTS_REG_POS_WSL: u32 = 4;
pub const SCD_QUEUE_STTS_REG_MSK: u32 = 0x017F_0000;
pub const SCD_QUEUE_CTX_REG2_WIN_SIZE_POS: u32 = 0;
pub const SCD_QUEUE_CTX_REG2_FRAME_LIMIT_POS: u32 = 16;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indirect_words() {
        // `iwl_write_prph_no_grab`: (addr & mask) | (3 << 24).
        assert_eq!(prph_address(UREG_CPU_INIT_RUN, 0x00FF_FFFF), 0x03A0_5C44);
        // AX210: UMAC registers 0x300000 up, still under the 24-bit mask.
        assert_eq!(prph_address(UREG_CPU_INIT_RUN + 0x30_0000, 0x00FF_FFFF), 0x03D0_5C44);
        assert_eq!(prph_address(APMG_CLK_EN_REG, 0x000F_FFFF), 0x0300_3004);
        assert_eq!(wrptr_gen2(0, 5), 5);
        assert_eq!(wrptr_gen2(3, 0x1ff), 0x0003_01ff);
        assert_eq!(wrptr_gen1(9, 0x105), 0x0905);
    }

    #[test]
    fn fh_layout() {
        assert_eq!(fh_tcsr_config(FH_SRVC_CHNL), 0x1E20);
        assert_eq!(fh_srvc_sram_addr(FH_SRVC_CHNL), 0x19C8);
        assert_eq!(fh_tfdib_ctrl0(FH_SRVC_CHNL), 0x1948);
        assert_eq!(fh_cbbc_queue(0), 0x19D0);
        assert_eq!(fh_cbbc_queue(17), 0x1BF4);
        assert_eq!(fh_cbbc_queue(21), 0x1B24);
        assert_eq!(rfh_q_frbdcb_widx_trg(0), 0x1C80);
        assert_eq!(scd_queue_status_bits(0), 0xa02d0c);
    }
}
