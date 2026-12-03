//! Register map of the Atlantic (A1) and Antigua (A2) MACs — only the
//! registers the driver touches, with the Linux names
//! (`hw_atl_llh_internal.h`, `hw_atl2_llh_internal.h`, `hw_atl_utils*.c`)
//! in the comments. A field is given as (address, mask); [`field`] and
//! [`with_field`] read and write it.

/// Register window of A1 (BAR0): everything below 64 KiB.
pub const WINDOW_A1: usize = 0x1_0000;
/// Register window of A2: the firmware interface buffers at 0x12000/0x13000
/// and the action resolver table at 0x14000 lie above 64 KiB.
pub const WINDOW_A2: usize = 0x2_0000;

/// Value of a field.
#[must_use]
pub const fn field(reg: u32, mask: u32) -> u32 {
    (reg & mask) >> mask.trailing_zeros()
}

/// `reg` with the field replaced by `value` (`aq_hw_write_reg_bit`).
#[must_use]
pub const fn with_field(reg: u32, mask: u32, value: u32) -> u32 {
    (reg & !mask) | ((value << mask.trailing_zeros()) & mask)
}

// ---- global / management CPU (MCP) ----

/// `HW_ATL_GLB_SOFT_RES_ADR`.
pub const GLB_SOFT_RES: usize = 0x0000;
/// Liveness read after posted writes (`HW_ATL_B0_FLUSH`, `hw_alive_check_addr`).
pub const FLUSH: usize = 0x0010;
/// `HW_ATL_MPI_FW_VERSION`: firmware version (A1).
pub const FW_VERSION: usize = 0x0018;
/// `HW_ATL_GLB_MIF_ID_ADR`: low nibble = silicon revision.
pub const GLB_MIF_ID: usize = 0x001C;
/// `HW_ATL_MIF_CMD` / `HW_ATL_MIF_ADDR` / `HW_ATL_MIF_VAL`: the window into
/// the management CPU's memory.
pub const MIF_CMD: usize = 0x0200;
pub const MIF_ADDR: usize = 0x0208;
pub const MIF_VAL: usize = 0x020C;
/// `MIF_CMD` value that starts a read; busy bit while it runs (B0).
pub const MIF_CMD_READ: u32 = 0x8000;
pub const MIF_CMD_BUSY: u32 = 0x100;
/// `HW_ATL_GLB_CPU_SCRATCH_SCP_ADR(n)`.
#[must_use]
pub const fn scratch(n: usize) -> usize {
    0x300 + n * 4
}
/// `HW_ATL_MPI_RPC_ADDR` (scratch 13).
pub const MPI_RPC_ADDR: usize = 0x0334;
/// `HW_ATL_MIF_RESET_TIMEOUT_ADR` (FW 4.x: how long to wait for the reset
/// semaphores, ms).
pub const MIF_RESET_TIMEOUT: usize = 0x0348;
/// `HW_ATL_FW2X_MPI_MBOX_ADDR` (scratch 24, `hw_atl_scrpad25_get`).
pub const MPI_MBOX_ADDR: usize = 0x0360;
/// `HW_ATL_FW2X_MPI_EFUSE_ADDR`.
pub const FW2X_EFUSE_ADDR: usize = 0x0364;
/// `HW_ATL_MPI_CONTROL_ADR` (FW 1.x) = `HW_ATL_FW2X_MPI_CONTROL_ADDR`.
pub const MPI_CONTROL: usize = 0x0368;
/// `HW_ATL_MPI_STATE_ADR` (FW 1.x) = `HW_ATL_FW2X_MPI_CONTROL2_ADDR`.
pub const MPI_STATE_OR_CONTROL2: usize = 0x036C;
/// `HW_ATL_FW2X_MPI_STATE_ADDR` (FW 2.x/3.x link state); also
/// `HW_ATL_UCP_0X370_REG` that FW 1.x wants seeded.
pub const FW2X_STATE: usize = 0x0370;
/// `HW_ATL_FW2X_MPI_STATE2_ADDR`; on FW 1.x the efuse address.
pub const FW2X_STATE2: usize = 0x0374;
/// `HW_ATL_MPI_BOOT_EXIT_CODE`: non-zero when the ROM boot loader ran.
pub const MPI_BOOT_EXIT_CODE: usize = 0x0388;
/// `HW_ATL_GLB_CPU_SEM_ADR(n)`: reading 1 takes the semaphore, writing 1
/// gives it back.
#[must_use]
pub const fn cpu_sem(n: usize) -> usize {
    0x3A0 + n * 4
}
/// `HW_ATL_FW_SM_RAM`, `HW_ATL_FW_SM_RESET1/2`, `HW_ATL2_FW_SM_ACT_RSLVR`.
pub const SEM_RAM: usize = 2;
pub const SEM_RESET1: usize = 3;
pub const SEM_RESET2: usize = 4;
pub const SEM_ACT_RSLVR: usize = 3;
/// MCP control used by the reset sequences (`0x404`, Linux has no name;
/// bit 1 is `HW_ATL_MCP_UP_FORCE_INTERRUPT`).
pub const MCP_CTRL: usize = 0x0404;
/// The boot SPI flash interface control (`0x53C`, bit 4 = SPI reset).
pub const SPI_CTRL: usize = 0x053C;
/// `HW_ATL_MPI_DAISY_CHAIN_STATUS`: bit 4 = MAC kick-started (flash boot).
pub const MPI_DAISY_CHAIN_STATUS: usize = 0x0704;
/// `HW_ATL_PCI_REG_CONTROL6_ADR`: PCIe max read request of the DMA engines.
pub const PCI_CONTROL6: usize = 0x1014;
/// `HW_ATL_MAC_PHY_CONTROL`, bit `HW_ATL_MAC_PHY_MPI_RESET_BIT` = 29.
pub const MAC_PHY_CONTROL: usize = 0x4000;
pub const MAC_PHY_MPI_RESET: u32 = 1 << 29;

// ---- A2 management interface ----

/// `HW_ATL2_MIF_HOST_FINISHED_WRITE_ADR` (bit 0).
pub const A2_HOST_FINISHED_WRITE: usize = 0x0E00;
/// `HW_ATL2_MIF_MCP_FINISHED_READ_ADR` (bit 0).
pub const A2_MCP_FINISHED_READ: usize = 0x0E04;
/// `HW_ATL2_MCP_HOST_REQ_INT_ADR` / `_CLR_ADR`.
pub const A2_HOST_REQ_INT: usize = 0x0F00;
pub const A2_HOST_REQ_INT_CLR: usize = 0x0F08;
/// `HW_ATL2_MCP_HOST_REQ_INT_READY`: the boot ROM waits for a host-loaded
/// firmware (the flash has none).
pub const A2_HOST_REQ_INT_READY: u32 = 1 << 0;
/// `HW_ATL2_MIF_BOOT_REG_ADR`.
pub const A2_BOOT_REG: usize = 0x3040;
/// `HW_ATL2_MIF_SHARED_BUFFER_IN_ADR(dword)` / `_OUT_ADR(dword)`.
#[must_use]
pub const fn a2_in(byte_offset: usize) -> usize {
    0x1_2000 + byte_offset
}
#[must_use]
pub const fn a2_out(byte_offset: usize) -> usize {
    0x1_3000 + byte_offset
}

// ---- interrupts ----

/// `HW_ATL_ITR_ISRLSW_ADR` (status), `ISCRLSW` (status clear), `IMSRLSW`
/// (mask set = enable), `IMCRLSW` (mask clear = disable), `IAMRLSW`
/// (auto-mask).
pub const ITR_ISR: usize = 0x2000;
pub const ITR_ISCR: usize = 0x2050;
pub const ITR_IMSR: usize = 0x2060;
pub const ITR_IMCR: usize = 0x2070;
pub const ITR_IAMR: usize = 0x2090;
/// `HW_ATL_ITR_IMR_RXT/TXT` for rings 0 and 1 (`itr_imr_*_adr[0]`): ring 0
/// receive vector at bits 12:8 with enable bit 15, transmit at 28:24 with
/// enable bit 31.
pub const ITR_IMR_RING01: usize = 0x2100;
/// `HW_ATL_GEN_INTR_MAP_ADR(n)`.
#[must_use]
pub const fn gen_intr_map(n: usize) -> usize {
    0x2180 + n * 4
}
/// `HW_ATL_ITR_RSC_EN_ADR` (LRO interrupt), kept 0.
pub const ITR_RSC_EN: usize = 0x2200;
/// `HW_ATL_INTR_GLB_CTL_ADR`.
pub const INTR_GLB_CTL: usize = 0x2300;

// ---- receive ----

/// `HW_ATL_RX_REG_RES_DSBL` (0x5000 bit 29); transmit twin at 0x7000.
pub const RX_REG_RES_DSBL: usize = 0x5000;
pub const TX_REG_RES_DSBL: usize = 0x7000;
pub const REG_RES_DSBL: u32 = 1 << 29;
/// RPF2 tuning word (`0x5040`, B0/B1 with `ATL_HW_CHIP_RPF2`).
pub const RPF2_MISC: usize = 0x5040;
/// A2: `HW_ATL2_RPF_L2_BC_TAG_ADR` (tag of broadcast frames, mask 0x3F).
pub const A2_RPF_L2_BC_TAG: usize = 0x50F0;
/// `0x5100`: `RPFL2BC_EN` bit 0, `RPFL2PROMIS_MODE` bit 3,
/// `RPFL2BC_ACT` 14:12, `RPFL2BC_THRESH` 31:16.
pub const RPF_L2BC: usize = 0x5100;
pub const RPF_L2BC_EN: u32 = 1 << 0;
pub const RPF_L2_PROMISC: u32 = 1 << 3;
pub const RPF_L2BC_ACT: u32 = 0x0000_7000;
pub const RPF_L2BC_THRESH: u32 = 0xFFFF_0000;
/// A2: `HW_ATL2_RPF_NEW_EN_ADR` bit 11 — the new filter/action resolver path.
pub const A2_RPF_NEW_EN: usize = 0x5104;
pub const A2_RPF_NEW_EN_BIT: u32 = 1 << 11;
/// `HW_ATL_RPFL2UC_DAFLSW_ADR(n)`: low 32 bits of a unicast filter address.
#[must_use]
pub const fn rpf_l2uc_lsw(n: usize) -> usize {
    0x5110 + n * 8
}
/// `HW_ATL_RPFL2UC_DAFMSW_ADR(n)`: high 16 bits (15:0), action (18:16),
/// A2 tag (27:22), enable (31).
#[must_use]
pub const fn rpf_l2uc_msw(n: usize) -> usize {
    0x5114 + n * 8
}
pub const RPF_L2UC_MSW_ADDR: u32 = 0x0000_FFFF;
pub const RPF_L2UC_ACT: u32 = 0x0007_0000;
pub const A2_RPF_L2UC_TAG: u32 = 0x0FC0_0000;
pub const RPF_L2UC_EN: u32 = 1 << 31;
/// Unicast filters on A1 (`HW_ATL_B0_MAC_MAX`) and A2 (`HW_ATL2_MAC_MAX`).
pub const A1_UC_FILTERS: usize = 33;
pub const A2_UC_FILTERS: usize = 38;
/// `HW_ATL_RX_FLR_MCST_FLR_ADR(0)`: multicast filter 0; bit 31 enables it.
pub const RPF_MC_FILTER0: usize = 0x5250;
pub const RPF_MC_EN: u32 = 1 << 31;
/// `HW_ATL_MCAST_FLT_ANY_TO_HOST`.
pub const RPF_MC_ANY_TO_HOST: u32 = 0x0001_0FFF;
/// `HW_ATL_RX_FLR_MCST_FLR_MSK_ADR`; bit 14 = `RPFL2MC_ACCEPT_ALL`.
pub const RPF_MC_MASK: usize = 0x5270;
pub const RPF_MC_ACCEPT_ALL: u32 = 1 << 14;
/// `0x5280`: VLAN promiscuous (bit 1), accept untagged (bit 2), untagged
/// action (5:3).
pub const RPF_VLAN_MODE: usize = 0x5280;
pub const RPF_VLAN_PROMISC: u32 = 1 << 1;
pub const RPF_VLAN_ACCEPT_UNTAGGED: u32 = 1 << 2;
pub const RPF_VLAN_UNTAGGED_ACT: u32 = 0x0000_0038;
/// `0x5284`: outer (31:16) and inner (15:0) VLAN ethertypes.
pub const RPF_VLAN_TPID: usize = 0x5284;
/// `HW_ATL_RX_FLR_RSS_CONTROL1_ADR` (0 = RSS off).
pub const RPF_RSS_CONTROL1: usize = 0x54C0;
/// `rpf_rpb_rx_tc_upt`: 802.1p priority → traffic class, 4 bits each.
pub const RPF_UP_TC_MAP: usize = 0x54C4;
/// `HW_ATL_RPO_LRO_EN_ADR`.
pub const RPO_LRO_EN: usize = 0x5590;
/// `0x5700`: `RPB_RX_BUF_EN` bit 0, `RPB_RX_FC_MODE` 5:4, `RPB_RPF_RX_TC_MODE` bit 8.
pub const RPB_CTRL: usize = 0x5700;
pub const RPB_RX_BUF_EN: u32 = 1 << 0;
pub const RPB_RX_FC_MODE: u32 = 0x0000_0030;
pub const RPB_RX_TC_MODE: u32 = 1 << 8;
/// `HW_ATL_RPB_RXBBUF_SIZE_ADR(tc)` (KiB, 8:0).
#[must_use]
pub const fn rpb_buf_size(tc: usize) -> usize {
    0x5710 + tc * 0x10
}
/// `HW_ATL_RPB_RXBHI/LO_THRESH_ADR(tc)`, `RXBXOFF_EN` bit 31.
#[must_use]
pub const fn rpb_thresh(tc: usize) -> usize {
    0x5714 + tc * 0x10
}
pub const RPB_HI_THRESH: u32 = 0x3FFF_0000;
pub const RPB_LO_THRESH: u32 = 0x0000_3FFF;
pub const RPB_XOFF_EN: u32 = 1 << 31;
/// A2: `HW_ATL2_RX_Q_TC_MAP_ADR(q)` — 8 queues per register, 4 bits each.
#[must_use]
pub const fn a2_rx_q_tc_map(q: usize) -> usize {
    0x5900 + (q / 8) * 4
}
/// `0x5A30`: `RDM_INT_DESC_WRB_EN` bit 2, `RDM_INT_RIM_EN` bit 3.
pub const RDM_INT_CTRL: usize = 0x5A30;
pub const RDM_INT_DESC_WRB_EN: u32 = 1 << 2;
pub const RDM_INT_RIM_EN: u32 = 1 << 3;
/// `HW_ATL_RX_INTR_MODERATION_CTL_ADR(q)`.
#[must_use]
pub const fn rx_intr_moderation(q: usize) -> usize {
    0x5A40 + q * 4
}
/// Receive ring `q` (`HW_ATL_RX_DMA_DESC_*`): base address low/high,
/// control (length 12:3, header split 28, VLAN strip 29, enable 31), head
/// (12:0), tail, buffer sizes (data 4:0 in KiB, header 12:8).
#[must_use]
pub const fn rx_ring(q: usize) -> usize {
    0x5B00 + q * 0x20
}
pub const RING_BASE_LO: usize = 0x00;
pub const RING_BASE_HI: usize = 0x04;
pub const RING_CTRL: usize = 0x08;
pub const RX_RING_HEAD: usize = 0x0C;
pub const RX_RING_TAIL: usize = 0x10;
pub const RX_RING_BUF_SIZE: usize = 0x18;
pub const RING_LEN: u32 = 0x0000_1FF8;
pub const RING_HEAD: u32 = 0x0000_1FFF;
pub const RX_RING_HDR_SPLIT: u32 = 1 << 28;
pub const RX_RING_VLAN_STRIP: u32 = 1 << 29;
pub const RING_EN: u32 = 1 << 31;
pub const RX_BUF_DATA: u32 = 0x0000_001F;
pub const RX_BUF_HDR: u32 = 0x0000_1F00;
/// `HW_ATL_RDM_DCADCPUID_ADR(q)`: DCA off (descriptor 31, header 30,
/// payload 29), CPU id 7:0.
#[must_use]
pub const fn rdm_dca(q: usize) -> usize {
    0x6100 + q * 4
}
/// `0x6180`: receive DCA enable (31) and mode (3:0).
pub const RDM_DCA_CTRL: usize = 0x6180;
/// `HW_ATL_RPB_RX_DMA_DROP_PKT_CNT_ADR`: frames the DMA dropped (no descriptor).
pub const RX_DMA_DROP_COUNT: usize = 0x6818;

// ---- transmit ----

/// TPO2 tuning word (`0x7040`, B0/B1 with `ATL_HW_CHIP_TPO2`).
pub const TPO2_MISC: usize = 0x7040;
/// `0x7300`: descriptor VM arbitration (bit 0).
pub const TPS_DESC_VM_ARB: usize = 0x7300;
/// `0x7310`: descriptor rate limit (10:0) and time-reset (31).
pub const TPS_DESC_RATE: usize = 0x7310;
/// `0x7900`: `TPB_TX_BUF_EN` bit 0, `TX_SCP_INS_EN` bit 2, A2 clock gate
/// bit 5, `TPB_TX_TC_MODE` bit 8, A2 TC/queue random map bit 9.
pub const TPB_CTRL: usize = 0x7900;
pub const TPB_TX_BUF_EN: u32 = 1 << 0;
pub const TPB_SCP_INS_EN: u32 = 1 << 2;
pub const A2_TPB_CLK_GATE_EN: u32 = 1 << 5;
pub const TPB_TX_TC_MODE: u32 = 1 << 8;
pub const A2_TPB_TC_Q_RAND_MAP_EN: u32 = 1 << 9;
/// `HW_ATL_TPB_TXBBUF_SIZE_ADR(tc)` (KiB, 7:0).
#[must_use]
pub const fn tpb_buf_size(tc: usize) -> usize {
    0x7910 + tc * 0x10
}
/// `HW_ATL_TPB_TXBHI/LO_THRESH_ADR(tc)`.
#[must_use]
pub const fn tpb_thresh(tc: usize) -> usize {
    0x7914 + tc * 0x10
}
pub const TPB_HI_THRESH: u32 = 0x1FFF_0000;
pub const TPB_LO_THRESH: u32 = 0x0000_1FFF;
/// A2: `HW_ATL2_TX_Q_TC_MAP_ADR(q)` — 4 queues per register, 8 bits each.
#[must_use]
pub const fn a2_tx_q_tc_map(q: usize) -> usize {
    0x799C + (q / 4) * 4
}
/// `HW_ATL_TX_DMA_TOTAL_REQ_LIMIT_ADR` (A1: 24 × 256 bytes).
pub const TX_DMA_TOTAL_REQ_LIMIT: usize = 0x7B20;
/// `0x7B40`: `TDM_INT_DESC_WRB_EN` bit 1, `TDM_INT_MOD_EN` bit 4.
pub const TDM_INT_CTRL: usize = 0x7B40;
pub const TDM_INT_DESC_WRB_EN: u32 = 1 << 1;
pub const TDM_INT_MOD_EN: u32 = 1 << 4;
/// Transmit ring `q` (`HW_ATL_TX_DMA_DESC_*`): base low/high, control
/// (length 12:3, enable 31), head (12:0), tail, write-back threshold (14:8).
#[must_use]
pub const fn tx_ring(q: usize) -> usize {
    0x7C00 + q * 0x40
}
pub const TX_RING_HEAD: usize = 0x0C;
pub const TX_RING_TAIL: usize = 0x10;
pub const TX_RING_WRB_THRESH: usize = 0x18;
/// A2 transmit interrupt moderation (`HW_ATL2_TX_INTR_MODERATION_CTL_ADR`).
pub const A2_TX_RING_MODERATION: usize = 0x28;
/// `HW_ATL_TDM_DCADCPUID_ADR(q)`.
#[must_use]
pub const fn tdm_dca(q: usize) -> usize {
    0x8400 + q * 4
}
/// `0x8480`: transmit DCA enable (31) and mode (3:0).
pub const TDM_DCA_CTRL: usize = 0x8480;
/// A1 transmit interrupt moderation (`HW_ATL_TX_INTR_MODERATION_CTL_ADR(q)`).
#[must_use]
pub const fn a1_tx_intr_moderation(q: usize) -> usize {
    0x8980 + q * 4
}

// ---- A2 action resolver ----

/// `HW_ATL2_RPF_REC_TAB_EN_ADR` (15:0: sections enabled).
pub const A2_RPF_REC_TAB_EN: usize = 0x6FF0;
/// `HW_ATL2_RPF_ACT_RSLVR_REQ_TAG_ADR(n)`, `_TAG_MASK_ADR(n)`, `_ACTN_ADR(n)`.
#[must_use]
pub const fn a2_art_tag(n: usize) -> usize {
    0x1_4000 + n * 0x10
}
#[must_use]
pub const fn a2_art_mask(n: usize) -> usize {
    0x1_4004 + n * 0x10
}
#[must_use]
pub const fn a2_art_action(n: usize) -> usize {
    0x1_4008 + n * 0x10
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields() {
        assert_eq!(field(0x0000_7000, RPF_L2BC_ACT), 7);
        assert_eq!(with_field(0xFFFF_FFFF, RPF_L2BC_ACT, 1), 0xFFFF_9FFF);
        assert_eq!(with_field(0, RING_LEN, 256 / 8), 256);
        assert_eq!(with_field(0, RPF_L2BC_THRESH, 0xFFFF & (u32::MAX / 256)), 0xFFFF_0000);
        assert_eq!(field(0x0000_0A02, 0xF), 2);
    }

    #[test]
    fn indexed_registers_match_linux() {
        assert_eq!(cpu_sem(SEM_RAM), 0x3A8);
        assert_eq!(scratch(0x18), MPI_MBOX_ADDR);
        assert_eq!(scratch(0xB), 0x32C);
        assert_eq!(rx_ring(1) + RX_RING_TAIL, 0x5B30);
        assert_eq!(tx_ring(1) + TX_RING_TAIL, 0x7C50);
        assert_eq!(rpf_l2uc_msw(37), 0x5114 + 37 * 8);
        assert_eq!(a2_rx_q_tc_map(31), 0x590C);
        assert_eq!(a2_tx_q_tc_map(31), 0x799C + 7 * 4);
        assert_eq!(a2_art_action(64), 0x14408);
        assert_eq!(gen_intr_map(3), 0x218C);
        assert_eq!(a2_out(20), 0x13014);
        assert!(a2_art_action(255) < WINDOW_A2);
    }
}
