//! HAL SRNG ("shared ring") layer of the WCN7850 — every ring the host and the
//! card share: copy-engine rings (CE), TCL/WBM/REO data-path rings, and the
//! LMAC (RXDMA) rings the firmware programs itself.
//!
//! Source: Linux `ath12k/hal.c`, `hal.h`, `wifi7/hal.c`, `wifi7/hal.h`,
//! `wifi7/hal_wcn7850.c` (`hw_srng_config_template`, `wcn7850_regs`,
//! `ath12k_hal_srng_create_config_wcn7850`). Values re-typed, Linux names in
//! comments.
//!
//! # Model
//!
//! A ring is an array of `num_entries` descriptors of `entry_size` 32-bit
//! words in host DMA memory. It has a producer and a consumer:
//!
//! * **source ring** ([`RingDir::Src`]) — host produces, device consumes. The
//!   host advances the head pointer **HP**; the device advances the tail
//!   pointer **TP** and also DMA-writes its TP into host memory.
//! * **destination ring** ([`RingDir::Dst`]) — device produces, host consumes.
//!   The device advances HP and DMA-writes it into host memory; the host
//!   advances TP.
//!
//! HP and TP are kept, as in Linux, as **offsets in 32-bit words** from the
//! ring base: `hp = (hp + entry_size) % (entry_size * num_entries)`. The
//! descriptor at pointer `p` starts at byte `4 * p` of the ring
//! ([`RingGeom`]).
//!
//! ## Where the pointers live
//!
//! * The *device's* pointer (TP of a src ring, HP of a dst ring) is written by
//!   the card into the host "read pointer" array **rdp**: one `u32` per ring
//!   id, `rdp_paddr + 4 * ring_id` ([`RDP_SLOTS`] entries). The host reads it
//!   there (Linux `src_ring.tp_addr` / `dst_ring.hp_addr`), never over MMIO.
//!   For UMAC rings the address is programmed in the ring's `TP_ADDR`/`HP_ADDR`
//!   registers by [`ring_init_writes`]. Read it with a volatile load, then a
//!   read barrier before reading descriptors.
//! * The *host's* pointer (HP of a src ring, TP of a dst ring) is written over
//!   MMIO. The WCN7850 has `supports_shadow_regs`: the host does **not** write
//!   the ring's R2 HP/TP register but the shadow register
//!   `HAL_SHADOW_REG(slot)` = `0x8fc + 4 * slot` in BAR0 (below 4 KiB: no
//!   window, always reachable), and the card forwards it. The firmware learns
//!   the slot → register map from QMI `wlan_cfg.shadow_reg_v3`
//!   ([`shadow_reg_v3`]). See [`ring_pointers`]. Write descriptors, barrier,
//!   then the pointer.
//! * LMAC rings (DMAC/PMAC: RXDMA buffers, monitor) are never touched over
//!   MMIO by the host: the host's pointer goes to the host "write pointer"
//!   array **wrp** (`wrp_paddr + 4 * (ring_id - 160)`, [`WRP_SLOTS`]) which
//!   the firmware polls, the device's pointer to rdp. The firmware programs
//!   these rings from the HTT `SRING_SETUP` message ([`lmac_ptr_paddrs`]).
//!
//! ## Bring-up of one UMAC ring
//!
//! 1. allocate `entry_size * 4 * num_entries` bytes, 8-byte aligned
//!    ([`RING_BASE_ALIGN`]), zeroed; zero its rdp slot;
//! 2. replay [`ring_init_writes`] in order with the window-aware `write32`;
//! 3. for a `CeDst` ring also do the read-modify-write of [`ce_dst_ctrl_reg`]
//!    with [`ce_dst_ctrl_value`] (Linux `ath12k_wifi7_hal_ce_dst_setup`);
//! 4. from then on produce/consume with [`RingGeom`] and publish the host
//!    pointer at [`RingPointers::host_ptr`].
//!
//! ## Shadow slot order (Linux `ath12k_ce_get_shadow_config`)
//!
//! First every non-CE UMAC ring type in `enum hal_ring_type` order, all
//! `max_rings` ring numbers (`ath12k_hal_srng_shadow_config`), then for each
//! CE pipe 0..9: its src ring if `src_nentries`, its dst and dst-status rings
//! if `dest_nentries` (`ath12k_ce_shadow_config`). On the WCN7850 that is 29 +
//! 7 = 36 slots ([`shadow_entries`]). The list is sent before the rings exist
//! (QMI `wlan_cfg`) and stays fixed.

use alloc::vec::Vec;

// ---------------------------------------------------------------------------
// Base addresses (BAR0 offsets; the kernel's read32/write32 handles windows)
// ---------------------------------------------------------------------------

/// `HAL_SEQ_WCSS_UMAC_OFFSET` — UMAC block (also the PCI "umac" static window).
pub const SEQ_WCSS_UMAC_OFFSET: u32 = 0x00a0_0000;
/// `HAL_SEQ_WCSS_UMAC_REO_REG`.
pub const SEQ_WCSS_UMAC_REO_REG: u32 = 0x00a3_8000;
/// `HAL_SEQ_WCSS_UMAC_TCL_REG`.
pub const SEQ_WCSS_UMAC_TCL_REG: u32 = 0x00a4_4000;
/// `HAL_SEQ_WCSS_UMAC_WBM_REG`.
pub const SEQ_WCSS_UMAC_WBM_REG: u32 = 0x00a3_4000;
/// `HAL_CE_WFSS_CE_REG_BASE` — CE block (the PCI "ce" static window).
pub const CE_WFSS_CE_REG_BASE: u32 = 0x01b8_0000;
/// `wcn7850_regs.umac_ce0_src_reg_base`.
pub const CE0_SRC_REG: u32 = 0x01b8_0000;
/// `wcn7850_regs.umac_ce0_dest_reg_base`.
pub const CE0_DST_REG: u32 = 0x01b8_1000;
/// `wcn7850_regs.umac_ce1_src_reg_base`.
pub const CE1_SRC_REG: u32 = 0x01b8_2000;
/// `wcn7850_regs.umac_ce1_dest_reg_base`.
pub const CE1_DST_REG: u32 = 0x01b8_3000;
/// Distance between two CE register blocks (`CE1 - CE0`).
pub const CE_REG_STRIDE: u32 = CE1_SRC_REG - CE0_SRC_REG;

/// `HAL_TCL_SW_CONFIG_BANK_ADDR` (TCL bank registers, `+ 4 * bank`).
pub const TCL_SW_CONFIG_BANK_ADDR: u32 = 0x00a4_408c;

// CE ring register offsets inside a CE block (`HAL_CE_*`).
/// `HAL_CE_DST_RING_BASE_LSB` / `HAL_CE_SRC_RING_BASE_LSB` (R0 of src/dst ring).
pub const CE_RING_BASE_LSB: u32 = 0x0000;
/// `HAL_CE_DST_STATUS_RING_BASE_LSB` (R0 of the dst-status ring, in the dst block).
pub const CE_DST_STATUS_RING_BASE_LSB: u32 = 0x0058;
/// `HAL_CE_DST_RING_CTRL` (dst block; bits 15:0 = max buffer length).
pub const CE_DST_RING_CTRL: u32 = 0x00b0;
/// `HAL_CE_DST_RING_HP` (R2 HP of src or dst ring).
pub const CE_RING_HP: u32 = 0x0400;
/// `HAL_CE_DST_STATUS_RING_HP` (R2 HP of the dst-status ring).
pub const CE_DST_STATUS_RING_HP: u32 = 0x0408;
/// `HAL_CE_DST_R0_DEST_CTRL_MAX_LEN` = GENMASK(15, 0).
pub const CE_DST_R0_DEST_CTRL_MAX_LEN: u32 = 0xffff;

// ---------------------------------------------------------------------------
// Ring register layout (relative to the ring's R0 base)
// ---------------------------------------------------------------------------

/// R0 register offsets of a **source** ring — the `SW2TCL1` layout of
/// `wcn7850_regs` (`tcl1_ring_*` minus `tcl1_ring_base_lsb` 0x900), which Linux
/// applies to every src ring (`HAL_TCL1_RING_*_OFFSET`).
pub mod src_off {
    /// `BASE_LSB`: ring base bits 31:0.
    pub const BASE_LSB: u32 = 0x00;
    /// `BASE_MSB`: base bits 39:32 (7:0) | ring size in words (27:8).
    pub const BASE_MSB: u32 = 0x04;
    /// `ID`: entry size in words (7:0) — src init writes no ring id.
    pub const ID: u32 = 0x08;
    /// `MISC`: swap/enable flags.
    pub const MISC: u32 = 0x10;
    /// `TP_ADDR_LSB`: host address where the device writes its TP.
    pub const TP_ADDR_LSB: u32 = 0x1c;
    /// `TP_ADDR_MSB`.
    pub const TP_ADDR_MSB: u32 = 0x20;
    /// `CONSUMER_INT_SETUP_IX0`: timer (31:16) | batch counter (14:0).
    pub const CONSUMER_INT_SETUP_IX0: u32 = 0x30;
    /// `CONSUMER_INT_SETUP_IX1`: low threshold (15:0).
    pub const CONSUMER_INT_SETUP_IX1: u32 = 0x34;
    /// `MSI1_BASE_LSB`.
    pub const MSI1_BASE_LSB: u32 = 0x48;
    /// `MSI1_BASE_MSB`: addr bits 39:32 (7:0) | enable (bit 8).
    pub const MSI1_BASE_MSB: u32 = 0x4c;
    /// `MSI1_DATA`.
    pub const MSI1_DATA: u32 = 0x50;
}

/// R0 register offsets of a **destination** ring — the `REO2SW1` layout of
/// `wcn7850_regs` (`reo1_ring_*` minus `reo1_ring_base_lsb` 0x4e4), which Linux
/// applies to every dst ring.
pub mod dst_off {
    /// `BASE_LSB`.
    pub const BASE_LSB: u32 = 0x00;
    /// `BASE_MSB`: base bits 39:32 (7:0) | ring size in words (27:8).
    pub const BASE_MSB: u32 = 0x04;
    /// `ID`: ring id (15:8) | entry size in words (7:0).
    pub const ID: u32 = 0x08;
    /// `MISC`.
    pub const MISC: u32 = 0x10;
    /// `HP_ADDR_LSB`: host address where the device writes its HP.
    pub const HP_ADDR_LSB: u32 = 0x14;
    /// `HP_ADDR_MSB`.
    pub const HP_ADDR_MSB: u32 = 0x18;
    /// `PRODUCER_INT_SETUP`: timer/8 (31:16) | batch counter (14:0).
    pub const PRODUCER_INT_SETUP: u32 = 0x24;
    /// `MSI1_BASE_LSB`.
    pub const MSI1_BASE_LSB: u32 = 0x48;
    /// `MSI1_BASE_MSB`.
    pub const MSI1_BASE_MSB: u32 = 0x4c;
    /// `MSI1_DATA`.
    pub const MSI1_DATA: u32 = 0x50;
}

/// R2 group: HP register at `r2`, TP at `r2 + 4` (`HAL_REO1_RING_TP_OFFSET`,
/// `HAL_TCL1_RING_TP_OFFSET`, `HAL_OFFSET_FROM_HP_TO_TP`).
pub const R2_TP_OFFSET: u32 = 4;

// Field masks (wifi7/hal.h)
/// `HAL_*_RING_BASE_MSB_RING_SIZE` = GENMASK(27, 8) (value in words).
pub const BASE_MSB_RING_SIZE_MASK: u32 = 0x000f_ffff;
/// `HAL_*_RING_BASE_MSB_RING_BASE_ADDR_MSB` = GENMASK(7, 0).
pub const BASE_MSB_ADDR_MASK: u32 = 0xff;
/// `HAL_*_RING_MSI1_BASE_MSB_MSI1_ENABLE` = BIT(8).
pub const MSI1_ENABLE: u32 = 1 << 8;
/// `HAL_TCL1_RING_MISC_MSI_RING_ID_DISABLE` = BIT(0) (only WBM idle link).
pub const MISC_MSI_RING_ID_DISABLE: u32 = 1 << 0;
/// `HAL_TCL1_RING_MISC_MSI_LOOPCNT_DISABLE` = BIT(1) (every src ring).
pub const MISC_MSI_LOOPCNT_DISABLE: u32 = 1 << 1;
/// `HAL_*_RING_MISC_MSI_SWAP` = BIT(3).
pub const MISC_MSI_SWAP: u32 = 1 << 3;
/// `HAL_*_RING_MISC_HOST_FW_SWAP` = BIT(4).
pub const MISC_HOST_FW_SWAP: u32 = 1 << 4;
/// `HAL_*_RING_MISC_DATA_TLV_SWAP` = BIT(5).
pub const MISC_DATA_TLV_SWAP: u32 = 1 << 5;
/// `HAL_*_RING_MISC_SRNG_ENABLE` = BIT(6).
pub const MISC_SRNG_ENABLE: u32 = 1 << 6;
/// Interrupt-setup timer field shift (GENMASK(31, 16)).
pub const INT_SETUP_TIMER_SHIFT: u32 = 16;
/// Interrupt-setup batch counter mask (GENMASK(14, 0)).
pub const INT_SETUP_BATCH_MASK: u32 = 0x7fff;
/// `HAL_TCL1_RING_CONSR_INT_SETUP_IX1_LOW_THOLD` = GENMASK(15, 0).
pub const INT_SETUP_LOW_THOLD_MASK: u32 = 0xffff;

// `HAL_SRNG_FLAGS_*` (only the swap bits matter to [`ring_init_writes`]).
/// `HAL_SRNG_FLAGS_MSI_SWAP`.
pub const SRNG_FLAGS_MSI_SWAP: u32 = 0x0000_0008;
/// `HAL_SRNG_FLAGS_RING_PTR_SWAP`.
pub const SRNG_FLAGS_RING_PTR_SWAP: u32 = 0x0000_0010;
/// `HAL_SRNG_FLAGS_DATA_TLV_SWAP`.
pub const SRNG_FLAGS_DATA_TLV_SWAP: u32 = 0x0000_0020;

/// `HAL_RING_BASE_ALIGN` — ring base alignment in bytes.
pub const RING_BASE_ALIGN: u64 = 8;
/// `HAL_SRNG_DESC_LOOP_CNT` — loop count bits of the last word of CE descriptors.
pub const SRNG_DESC_LOOP_CNT: u32 = 0xf000_0000;

// Interrupt mitigation defaults used by the DP code (`HAL_SRNG_INT_*`).
/// `HAL_SRNG_INT_BATCH_THRESHOLD_TX`.
pub const INT_BATCH_THRESHOLD_TX: u32 = 256;
/// `HAL_SRNG_INT_BATCH_THRESHOLD_RX`.
pub const INT_BATCH_THRESHOLD_RX: u32 = 128;
/// `HAL_SRNG_INT_BATCH_THRESHOLD_OTHER`.
pub const INT_BATCH_THRESHOLD_OTHER: u32 = 1;
/// `HAL_SRNG_INT_TIMER_THRESHOLD_TX` (µs).
pub const INT_TIMER_THRESHOLD_TX: u32 = 1000;
/// `HAL_SRNG_INT_TIMER_THRESHOLD_RX` (µs).
pub const INT_TIMER_THRESHOLD_RX: u32 = 200;
/// `HAL_SRNG_INT_TIMER_THRESHOLD_OTHER` (µs).
pub const INT_TIMER_THRESHOLD_OTHER: u32 = 256;

// ---------------------------------------------------------------------------
// Ring ids (enum hal_srng_ring_id)
// ---------------------------------------------------------------------------

/// Ring id constants (`enum hal_srng_ring_id`).
pub mod ring_ids {
    /// `HAL_SRNG_RING_ID_REO2SW0` (exception ring).
    pub const REO2SW0: u8 = 0;
    /// `HAL_SRNG_RING_ID_REO2SW1`.
    pub const REO2SW1: u8 = 1;
    /// `HAL_SRNG_RING_ID_SW2REO`.
    pub const SW2REO: u8 = 16;
    /// `HAL_SRNG_RING_ID_REO_CMD`.
    pub const REO_CMD: u8 = 20;
    /// `HAL_SRNG_RING_ID_REO_STATUS`.
    pub const REO_STATUS: u8 = 21;
    /// `HAL_SRNG_RING_ID_SW2TCL1`.
    pub const SW2TCL1: u8 = 24;
    /// `HAL_SRNG_RING_ID_SW2TCL_CMD`.
    pub const SW2TCL_CMD: u8 = 40;
    /// `HAL_SRNG_RING_ID_TCL_STATUS`.
    pub const TCL_STATUS: u8 = 42;
    /// `HAL_SRNG_RING_ID_CE0_SRC`.
    pub const CE0_SRC: u8 = 64;
    /// `HAL_SRNG_RING_ID_CE0_DST`.
    pub const CE0_DST: u8 = 81;
    /// `HAL_SRNG_RING_ID_CE0_DST_STATUS`.
    pub const CE0_DST_STATUS: u8 = 100;
    /// `HAL_SRNG_RING_ID_WBM_IDLE_LINK`.
    pub const WBM_IDLE_LINK: u8 = 120;
    /// `HAL_SRNG_RING_ID_WBM_SW0_RELEASE`.
    pub const WBM_SW0_RELEASE: u8 = 121;
    /// `HAL_SRNG_RING_ID_WBM2SW0_RELEASE`.
    pub const WBM2SW0_RELEASE: u8 = 128;
    /// `HAL_SRNG_RING_ID_UMAC_ID_END`.
    pub const UMAC_ID_END: u8 = 159;
    /// `HAL_SRNG_RING_ID_DMAC_CMN_ID_START` = `HAL_SRNG_SW2RXDMA_BUF0`.
    pub const DMAC_CMN_ID_START: u8 = 160;
    /// `HAL_SRNG_SW2RXDMA_BUF0`.
    pub const SW2RXDMA_BUF0: u8 = 160;
    /// `HAL_SRNG_RING_ID_DMAC_CMN_ID_END`.
    pub const DMAC_CMN_ID_END: u8 = 183;
    /// `HAL_SRNG_RING_ID_PMAC1_ID_START` (`WMAC1_SW2RXMON_BUF0`).
    pub const PMAC1_ID_START: u8 = 184;
    /// `HAL_SRNG_RING_ID_WMAC1_SW2RXDMA1_STATBUF`.
    pub const WMAC1_SW2RXDMA1_STATBUF: u8 = 185;
    /// `HAL_SRNG_RING_ID_WMAC1_RXDMA2SW0`.
    pub const WMAC1_RXDMA2SW0: u8 = 186;
    /// `HAL_SRNG_RING_ID_RXDMA_DIR_BUF`.
    pub const RXDMA_DIR_BUF: u8 = 189;
    /// `HAL_SRNG_RING_ID_PMAC1_ID_END`.
    pub const PMAC1_ID_END: u8 = 192;
    /// `HAL_SRNG_RINGS_PER_PMAC` (8).
    pub const RINGS_PER_PMAC: u8 = PMAC1_ID_END - PMAC1_ID_START;
    /// `HAL_SRNG_NUM_PMACS`.
    pub const NUM_PMACS: u8 = 3;
    /// `HAL_SRNG_NUM_DMAC_RINGS` (23).
    pub const NUM_DMAC_RINGS: u8 = DMAC_CMN_ID_END - DMAC_CMN_ID_START;
    /// `HAL_SRNG_RING_ID_MAX` (207).
    pub const MAX: u8 = DMAC_CMN_ID_END + NUM_PMACS * RINGS_PER_PMAC;
}

/// Entries of the rdp array (`u32` per ring id, `HAL_SRNG_RING_ID_MAX`).
pub const RDP_SLOTS: usize = ring_ids::MAX as usize;
/// Bytes of the rdp array to allocate (DMA-coherent, zeroed).
pub const RDP_BYTES: usize = RDP_SLOTS * 4;
/// Entries of the wrp array (`HAL_SRNG_NUM_PMAC_RINGS + HAL_SRNG_NUM_DMAC_RINGS`).
pub const WRP_SLOTS: usize = (ring_ids::NUM_PMACS as usize * ring_ids::RINGS_PER_PMAC as usize)
    + ring_ids::NUM_DMAC_RINGS as usize;
/// Bytes of the wrp array.
pub const WRP_BYTES: usize = WRP_SLOTS * 4;

// ---------------------------------------------------------------------------
// Ring configuration table
// ---------------------------------------------------------------------------

/// `enum hal_ring_type`, in Linux order (the order matters for shadow slots).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RingKind {
    /// `HAL_REO_DST` — REO2SW1..8, rx MSDUs to the host.
    ReoDst = 0,
    /// `HAL_REO_EXCEPTION` — REO2SW0.
    ReoException,
    /// `HAL_REO_REINJECT` — SW2REO.
    ReoReinject,
    /// `HAL_REO_CMD`.
    ReoCmd,
    /// `HAL_REO_STATUS`.
    ReoStatus,
    /// `HAL_TCL_DATA` — SW2TCL1..5, tx.
    TclData,
    /// `HAL_TCL_CMD` — SW2TCL_CMD (GSE).
    TclCmd,
    /// `HAL_TCL_STATUS`.
    TclStatus,
    /// `HAL_CE_SRC` — host → card copy engine ring.
    CeSrc,
    /// `HAL_CE_DST` — empty rx buffers the host gives a copy engine (a
    /// SRC-direction ring: the host produces it).
    CeDst,
    /// `HAL_CE_DST_STATUS` — rx completions (length) from a copy engine.
    CeDstStatus,
    /// `HAL_WBM_IDLE_LINK`.
    WbmIdleLink,
    /// `HAL_SW2WBM_RELEASE`.
    Sw2WbmRelease,
    /// `HAL_WBM2SW_RELEASE` — tx completions / rx errors.
    Wbm2SwRelease,
    /// `HAL_RXDMA_BUF` — rx buffer refill (LMAC).
    RxdmaBuf,
    /// `HAL_RXDMA_DST` (LMAC).
    RxdmaDst,
    /// `HAL_RXDMA_MONITOR_BUF` (unused on WCN7850).
    RxdmaMonitorBuf,
    /// `HAL_RXDMA_MONITOR_STATUS` (LMAC).
    RxdmaMonitorStatus,
    /// `HAL_RXDMA_MONITOR_DST` (unused).
    RxdmaMonitorDst,
    /// `HAL_RXDMA_MONITOR_DESC` (unused).
    RxdmaMonitorDesc,
    /// `HAL_RXDMA_DIR_BUF` (disabled on WCN7850).
    RxdmaDirBuf,
    /// `HAL_PPE2TCL` (unused).
    Ppe2Tcl,
    /// `HAL_PPE_RELEASE` (unused).
    PpeRelease,
    /// `HAL_TX_MONITOR_BUF` (unused).
    TxMonitorBuf,
    /// `HAL_TX_MONITOR_DST` (unused).
    TxMonitorDst,
}

/// All ring kinds in `enum hal_ring_type` order.
pub const ALL_RING_KINDS: [RingKind; 25] = [
    RingKind::ReoDst,
    RingKind::ReoException,
    RingKind::ReoReinject,
    RingKind::ReoCmd,
    RingKind::ReoStatus,
    RingKind::TclData,
    RingKind::TclCmd,
    RingKind::TclStatus,
    RingKind::CeSrc,
    RingKind::CeDst,
    RingKind::CeDstStatus,
    RingKind::WbmIdleLink,
    RingKind::Sw2WbmRelease,
    RingKind::Wbm2SwRelease,
    RingKind::RxdmaBuf,
    RingKind::RxdmaDst,
    RingKind::RxdmaMonitorBuf,
    RingKind::RxdmaMonitorStatus,
    RingKind::RxdmaMonitorDst,
    RingKind::RxdmaMonitorDesc,
    RingKind::RxdmaDirBuf,
    RingKind::Ppe2Tcl,
    RingKind::PpeRelease,
    RingKind::TxMonitorBuf,
    RingKind::TxMonitorDst,
];

/// `enum hal_srng_dir`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingDir {
    /// Host produces (writes HP), device consumes.
    Src,
    /// Device produces, host consumes (writes TP).
    Dst,
}

/// `enum hal_srng_mac_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MacType {
    /// Host programs the ring over MMIO.
    Umac,
    /// Firmware-programmed common DMAC ring (pointers via wrp/rdp).
    Dmac,
    /// Firmware-programmed per-PMAC ring (pointers via wrp/rdp).
    Pmac,
}

/// One row of the WCN7850 `hal_srng_config` table (after
/// `ath12k_hal_srng_create_config_wcn7850`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingConfig {
    /// Ring kind.
    pub kind: RingKind,
    /// Ring id of ring number 0.
    pub start_ring_id: u8,
    /// Number of rings of this kind (0 = unused on WCN7850).
    pub max_rings: u8,
    /// Descriptor size in 32-bit words.
    pub entry_size: u8,
    /// Who programs the ring.
    pub mac_type: MacType,
    /// Producer side.
    pub dir: RingDir,
    /// Maximum ring size in words (`max_size`).
    pub max_size: u32,
    /// R0 (config) register of ring 0, BAR0 offset (0 for LMAC rings).
    pub reg_start_r0: u32,
    /// R2 (HP register) of ring 0, BAR0 offset.
    pub reg_start_r2: u32,
    /// Distance between consecutive rings' R0 groups.
    pub reg_size_r0: u32,
    /// Distance between consecutive rings' R2 groups.
    pub reg_size_r2: u32,
}

#[allow(clippy::too_many_arguments)]
const fn cfg(
    kind: RingKind,
    start_ring_id: u8,
    max_rings: u8,
    entry_size: u8,
    mac_type: MacType,
    dir: RingDir,
    max_size: u32,
    r0: u32,
    r2: u32,
    size_r0: u32,
    size_r2: u32,
) -> RingConfig {
    RingConfig {
        kind,
        start_ring_id,
        max_rings,
        entry_size,
        mac_type,
        dir,
        max_size,
        reg_start_r0: r0,
        reg_start_r2: r2,
        reg_size_r0: size_r0,
        reg_size_r2: size_r2,
    }
}

const REO: u32 = SEQ_WCSS_UMAC_REO_REG;
const TCL: u32 = SEQ_WCSS_UMAC_TCL_REG;
const WBM: u32 = SEQ_WCSS_UMAC_WBM_REG;
const CE_DST_STRIDE: u32 = CE1_DST_REG - CE0_DST_REG;

/// The WCN7850 ring table row for `kind`.
///
/// Entry sizes are `sizeof(struct …) >> 2` from `wifi7/hal_desc.h`:
/// reo_dest_ring 32 B, reo_entrance_ring 32 B, tlv64 hdr 8 + reo_get_queue_stats
/// 40 B, tlv64 hdr 8 + get_queue_stats_status 104 B, tcl_data_cmd 32 B,
/// tcl_gse_cmd 28 B, tlv hdr 4 + tcl_status_ring 32 B, CE src 16 B, CE dst 8 B,
/// CE dst status 16 B, wbm_link_desc 8 B, wbm_release_ring 32 B,
/// wbm_buffer_ring 8 B.
#[must_use]
#[rustfmt::skip]
pub const fn ring_config(kind: RingKind) -> RingConfig {
    use MacType::{Pmac, Umac};
    use RingDir::{Dst, Src};
    match kind {
        // REO2SW1..8: R0 reo1_ring_base_lsb 0x4e4, stride reo2 0x55c - 0x4e4;
        // R2 HAL_REO1_RING_HP 0x3048, stride 0x3050 - 0x3048.
        RingKind::ReoDst => cfg(kind, ring_ids::REO2SW1, 8, 8, Umac, Dst, 0x000f_ffff, REO + 0x4e4, REO + 0x3048, 0x55c - 0x4e4, 8),
        // REO2SW0: reo2_sw0_ring_base 0x8a4, HAL_REO_SW0_RING_HP 0x3088.
        RingKind::ReoException => cfg(kind, ring_ids::REO2SW0, 1, 8, Umac, Dst, 0x000f_ffff, REO + 0x8a4, REO + 0x3088, 0, 0),
        // SW2REO: max_rings forced to 1; sw2reo_ring_base 0x304, HP 0x3028.
        RingKind::ReoReinject => cfg(kind, ring_ids::SW2REO, 1, 8, Umac, Src, 0x0000_ffff, REO + 0x304, REO + 0x3028, 0, 0),
        // reo_cmd_ring_base 0x28c, HAL_REO_CMD_HP 0x3020.
        RingKind::ReoCmd => cfg(kind, ring_ids::REO_CMD, 1, 12, Umac, Src, 0x0000_ffff, REO + 0x28c, REO + 0x3020, 0, 0),
        // reo_status_ring_base 0xa84, HAL_REO_STATUS_HP 0x30a8.
        RingKind::ReoStatus => cfg(kind, ring_ids::REO_STATUS, 1, 28, Umac, Dst, 0x0000_ffff, REO + 0xa84, REO + 0x30a8, 0, 0),
        // SW2TCL1..5: max_rings 5; tcl1_ring_base_lsb 0x900, tcl2 0x978;
        // HAL_TCL1_RING_HP 0x2000, TCL2 0x2008.
        RingKind::TclData => cfg(kind, ring_ids::SW2TCL1, 5, 8, Umac, Src, 0x000f_ffff, TCL + 0x900, TCL + 0x2000, 0x978 - 0x900, 8),
        // tcl_ring_base_lsb 0xb58, HAL_TCL_RING_HP 0x2028.
        RingKind::TclCmd => cfg(kind, ring_ids::SW2TCL_CMD, 1, 7, Umac, Src, 0x000f_ffff, TCL + 0xb58, TCL + 0x2028, 0, 0),
        // tcl_status_ring_base_lsb 0xd38, HAL_TCL_STATUS_RING_HP 0x2048.
        RingKind::TclStatus => cfg(kind, ring_ids::TCL_STATUS, 1, 9, Umac, Dst, 0x0000_ffff, TCL + 0xd38, TCL + 0x2048, 0, 0),
        // CE: max_rings 12, stride CE1 - CE0 = 0x2000 for both groups.
        RingKind::CeSrc => cfg(kind, ring_ids::CE0_SRC, 12, 4, Umac, Src, 0x0000_ffff, CE0_SRC_REG + CE_RING_BASE_LSB, CE0_SRC_REG + CE_RING_HP, CE_REG_STRIDE, CE_REG_STRIDE),
        RingKind::CeDst => cfg(kind, ring_ids::CE0_DST, 12, 2, Umac, Src, 0x0000_ffff, CE0_DST_REG + CE_RING_BASE_LSB, CE0_DST_REG + CE_RING_HP, CE_DST_STRIDE, CE_DST_STRIDE),
        RingKind::CeDstStatus => cfg(kind, ring_ids::CE0_DST_STATUS, 12, 4, Umac, Dst, 0x0000_ffff, CE0_DST_REG + CE_DST_STATUS_RING_BASE_LSB, CE0_DST_REG + CE_DST_STATUS_RING_HP, CE_DST_STRIDE, CE_DST_STRIDE),
        // wbm_idle_ring_base_lsb 0xd3c, HAL_WBM_IDLE_LINK_RING_HP 0x30b8.
        RingKind::WbmIdleLink => cfg(kind, ring_ids::WBM_IDLE_LINK, 1, 2, Umac, Src, 0x000f_ffff, WBM + 0xd3c, WBM + 0x30b8, 0, 0),
        // max_rings 1; wbm_sw_release_ring_base_lsb 0x37c, HP 0x3010.
        RingKind::Sw2WbmRelease => cfg(kind, ring_ids::WBM_SW0_RELEASE, 1, 8, Umac, Src, 0x0000_ffff, WBM + 0x37c, WBM + 0x3010, 0, 0),
        // wbm0_release 0xe08, wbm1 0xe80; HP 0x30c8, 0x30d0.
        RingKind::Wbm2SwRelease => cfg(kind, ring_ids::WBM2SW0_RELEASE, 8, 8, Umac, Dst, 0x000f_ffff, WBM + 0xe08, WBM + 0x30c8, 0xe80 - 0xe08, 0x30d0 - 0x30c8),
        // LMAC rings: no host-visible registers.
        // RXDMA_BUF: template DMAC, overridden to PMAC with max_rings 2.
        RingKind::RxdmaBuf => cfg(kind, ring_ids::SW2RXDMA_BUF0, 2, 2, Pmac, Src, 0x000f_ffff, 0, 0, 0, 0),
        // RXDMA_DST: max_rings 1, entry = reo_entrance_ring.
        RingKind::RxdmaDst => cfg(kind, ring_ids::WMAC1_RXDMA2SW0, 1, 8, Pmac, Dst, 0x000f_ffff, 0, 0, 0, 0),
        RingKind::RxdmaMonitorStatus => cfg(kind, ring_ids::WMAC1_SW2RXDMA1_STATBUF, 1, 2, Pmac, Src, 0x000f_ffff, 0, 0, 0, 0),
        // "below rings are not used": max_rings 0.
        RingKind::RxdmaDirBuf => cfg(kind, ring_ids::RXDMA_DIR_BUF, 0, 2, Pmac, Src, 0x000f_ffff, 0, 0, 0, 0),
        // Empty `{}` template entries: everything zero (UMAC, SRC, 0 rings).
        RingKind::RxdmaMonitorBuf
        | RingKind::RxdmaMonitorDst
        | RingKind::RxdmaMonitorDesc
        | RingKind::Ppe2Tcl
        | RingKind::PpeRelease
        | RingKind::TxMonitorBuf
        | RingKind::TxMonitorDst => cfg(kind, 0, 0, 0, Umac, Src, 0, 0, 0, 0, 0),
    }
}

/// Errors of the ring helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HalError {
    /// `ring_num >= max_rings` (or the kind is unused on WCN7850).
    BadRingNum,
    /// Ring id would be `>= HAL_SRNG_RING_ID_MAX`.
    BadRingId,
    /// `num_entries` is 0 or `num_entries * entry_size > max_size`.
    BadSize,
    /// Ring base not 8-byte aligned.
    Unaligned,
}

/// Ring id of `kind` number `ring_num` for `mac_id` (Linux
/// `ath12k_wifi7_hal_srng_get_ring_id`: `start + ring_num`, PMAC rings
/// `+ mac_id * HAL_SRNG_RINGS_PER_PMAC`).
pub fn ring_id(kind: RingKind, ring_num: u8, mac_id: u8) -> Result<u8, HalError> {
    let c = ring_config(kind);
    if ring_num >= c.max_rings {
        return Err(HalError::BadRingNum);
    }
    let mut id = u32::from(c.start_ring_id) + u32::from(ring_num);
    if c.mac_type == MacType::Pmac {
        id += u32::from(mac_id) * u32::from(ring_ids::RINGS_PER_PMAC);
    }
    if id >= u32::from(ring_ids::MAX) {
        return Err(HalError::BadRingId);
    }
    Ok(id as u8)
}

/// `true` for DMAC/PMAC rings (firmware programs them; Linux
/// `HAL_SRNG_FLAGS_LMAC_RING`).
#[must_use]
pub const fn is_lmac(kind: RingKind) -> bool {
    !matches!(ring_config(kind).mac_type, MacType::Umac)
}

/// All registers of one UMAC ring, BAR0 offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingRegs {
    /// Producer direction.
    pub dir: RingDir,
    /// R0 group base (= `BASE_LSB`), Linux `hwreg_base[R0]`.
    pub r0: u32,
    /// R2 group base (= HP register), Linux `hwreg_base[R2]`.
    pub r2: u32,
    /// Ring base bits 31:0.
    pub base_lsb: u32,
    /// Ring base bits 39:32 + ring size.
    pub base_msb: u32,
    /// Ring id / entry size.
    pub id: u32,
    /// Misc (enable).
    pub misc: u32,
    /// Where the device's pointer address goes: `TP_ADDR_LSB` (src) or
    /// `HP_ADDR_LSB` (dst).
    pub remote_addr_lsb: u32,
    /// `TP_ADDR_MSB` / `HP_ADDR_MSB`.
    pub remote_addr_msb: u32,
    /// `CONSUMER_INT_SETUP_IX0` (src) or `PRODUCER_INT_SETUP` (dst).
    pub int_setup0: u32,
    /// `CONSUMER_INT_SETUP_IX1` (src only).
    pub int_setup1: Option<u32>,
    /// `MSI1_BASE_LSB`.
    pub msi1_base_lsb: u32,
    /// `MSI1_BASE_MSB`.
    pub msi1_base_msb: u32,
    /// `MSI1_DATA`.
    pub msi1_data: u32,
    /// R2 head pointer register (direct access; through the window).
    pub hp: u32,
    /// R2 tail pointer register.
    pub tp: u32,
}

/// Register addresses of UMAC ring `kind`/`ring_num` (`None` for LMAC or
/// unused rings, or a bad ring number).
#[must_use]
pub fn ring_regs(kind: RingKind, ring_num: u8) -> Option<RingRegs> {
    let c = ring_config(kind);
    if c.mac_type != MacType::Umac || ring_num >= c.max_rings {
        return None;
    }
    let r0 = c.reg_start_r0 + u32::from(ring_num) * c.reg_size_r0;
    let r2 = c.reg_start_r2 + u32::from(ring_num) * c.reg_size_r2;
    Some(match c.dir {
        RingDir::Src => RingRegs {
            dir: c.dir,
            r0,
            r2,
            base_lsb: r0 + src_off::BASE_LSB,
            base_msb: r0 + src_off::BASE_MSB,
            id: r0 + src_off::ID,
            misc: r0 + src_off::MISC,
            remote_addr_lsb: r0 + src_off::TP_ADDR_LSB,
            remote_addr_msb: r0 + src_off::TP_ADDR_MSB,
            int_setup0: r0 + src_off::CONSUMER_INT_SETUP_IX0,
            int_setup1: Some(r0 + src_off::CONSUMER_INT_SETUP_IX1),
            msi1_base_lsb: r0 + src_off::MSI1_BASE_LSB,
            msi1_base_msb: r0 + src_off::MSI1_BASE_MSB,
            msi1_data: r0 + src_off::MSI1_DATA,
            hp: r2,
            tp: r2 + R2_TP_OFFSET,
        },
        RingDir::Dst => RingRegs {
            dir: c.dir,
            r0,
            r2,
            base_lsb: r0 + dst_off::BASE_LSB,
            base_msb: r0 + dst_off::BASE_MSB,
            id: r0 + dst_off::ID,
            misc: r0 + dst_off::MISC,
            remote_addr_lsb: r0 + dst_off::HP_ADDR_LSB,
            remote_addr_msb: r0 + dst_off::HP_ADDR_MSB,
            int_setup0: r0 + dst_off::PRODUCER_INT_SETUP,
            int_setup1: None,
            msi1_base_lsb: r0 + dst_off::MSI1_BASE_LSB,
            msi1_base_msb: r0 + dst_off::MSI1_BASE_MSB,
            msi1_data: r0 + dst_off::MSI1_DATA,
            hp: r2,
            tp: r2 + R2_TP_OFFSET,
        },
    })
}

// ---------------------------------------------------------------------------
// Ring init (ath12k_wifi7_hal_srng_{src,dst}_hw_init)
// ---------------------------------------------------------------------------

/// MSI target of a ring (Linux `srng->msi_addr` / `msi_data`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Msi {
    /// MSI address (from the PCI MSI capability; bits 39:32 are kept).
    pub addr: u64,
    /// MSI data = `msi_ep_base_data + vector index` (see `ce::ce_msi_data`).
    pub data: u32,
}

/// Parameters of one ring bring-up (Linux `struct hal_srng_params` + type/num).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingSetup {
    /// Ring kind.
    pub kind: RingKind,
    /// Ring number within the kind (CE: the pipe number).
    pub ring_num: u8,
    /// MAC id (only PMAC rings use it; 0 on WCN7850).
    pub mac_id: u8,
    /// DMA address of the descriptor array (8-byte aligned, < 2^40).
    pub base_paddr: u64,
    /// Number of descriptors.
    pub num_entries: u32,
    /// DMA address of the rdp array ([`RDP_BYTES`]); the device writes its
    /// pointer to `rdp_paddr + 4 * ring_id`.
    pub rdp_paddr: u64,
    /// MSI, or `None` for polling / a shared line: then no MSI register is
    /// written and the ring's MSI stays disabled (reset value). Use
    /// `intr_timer_us = 0`, `intr_batch_entries = 0` with it (the remote
    /// pointer in rdp is still updated by the device).
    pub msi: Option<Msi>,
    /// Interrupt timer threshold in µs (dst rings write `>> 3`).
    pub intr_timer_us: u32,
    /// Interrupt batch threshold in entries.
    pub intr_batch_entries: u32,
    /// Src rings: low-threshold interrupt (`HAL_SRNG_FLAGS_LOW_THRESH_INTR_EN`),
    /// in entries.
    pub low_threshold_entries: Option<u32>,
    /// `SRNG_FLAGS_*` swap bits (0 on a little-endian host).
    pub swap_flags: u32,
}

impl RingSetup {
    /// A polled ring: no MSI, thresholds 0, no swaps, mac 0.
    #[must_use]
    pub const fn new(kind: RingKind, ring_num: u8, base_paddr: u64, num_entries: u32, rdp_paddr: u64) -> Self {
        Self {
            kind,
            ring_num,
            mac_id: 0,
            base_paddr,
            num_entries,
            rdp_paddr,
            msi: None,
            intr_timer_us: 0,
            intr_batch_entries: 0,
            low_threshold_entries: None,
            swap_flags: 0,
        }
    }
}

/// The register writes that bring ring `s` up, in Linux order
/// (`ath12k_wifi7_hal_srng_src_hw_init` / `_dst_hw_init`). Each item is
/// `(BAR0 offset, value)`; replay them with the window-aware `write32`.
///
/// Source ring (incl. `CeSrc`, `CeDst`, TCL data, WBM idle link):
/// 1. MSI (only with `msi`): `MSI1_BASE_LSB` = addr\[31:0\],
///    `MSI1_BASE_MSB` = addr\[39:32\] | `MSI1_ENABLE`, `MSI1_DATA` = data;
/// 2. `BASE_LSB` = base\[31:0\]; `BASE_MSB` = base\[39:32\] | (entry_size ×
///    num_entries) << 8;
/// 3. `ID` = entry_size;
/// 4. `CONSUMER_INT_SETUP_IX0` = timer_us << 16 | batch × entry_size;
///    `IX1` = low threshold × entry_size (or 0);
/// 5. `TP_ADDR_LSB/MSB` = rdp + 4 × ring_id (skipped for the WBM idle link ring);
/// 6. R2 `HP` = 0, `TP` = 0 (the host must also zero its rdp slot);
/// 7. `MISC` = swaps | `MSI_LOOPCNT_DISABLE` | `SRNG_ENABLE` (+ `RING_ID_DISABLE`
///    for WBM idle link).
///
/// Destination ring (incl. `CeDstStatus`, REO dst/status, WBM2SW):
/// 1. MSI as above; 2. base as above; 3. `ID` = ring_id << 8 | entry_size;
/// 4. `PRODUCER_INT_SETUP` = (timer_us >> 3) << 16 | batch × entry_size;
/// 5. `HP_ADDR_LSB/MSB` = rdp + 4 × ring_id; 6. R2 `HP` = 0, `TP` = 0;
/// 7. `MISC` = swaps | `SRNG_ENABLE`.
///
/// LMAC rings return an empty list: the firmware programs them from the HTT
/// `SRING_SETUP` message (use [`lmac_ptr_paddrs`]). For a `CeDst` ring the
/// caller must afterwards read-modify-write [`ce_dst_ctrl_reg`].
pub fn ring_init_writes(s: &RingSetup) -> Result<Vec<(u32, u32)>, HalError> {
    let c = ring_config(s.kind);
    let id = ring_id(s.kind, s.ring_num, s.mac_id)?;
    let entry = u32::from(c.entry_size);
    let ring_size = s.num_entries.checked_mul(entry).ok_or(HalError::BadSize)?;
    if s.num_entries == 0 || entry == 0 || ring_size > c.max_size {
        return Err(HalError::BadSize);
    }
    if s.base_paddr % RING_BASE_ALIGN != 0 {
        return Err(HalError::Unaligned);
    }
    let Some(r) = ring_regs(s.kind, s.ring_num) else {
        return Ok(Vec::new());
    };

    let mut w = Vec::with_capacity(14);
    if let Some(m) = s.msi {
        w.push((r.msi1_base_lsb, m.addr as u32));
        w.push((r.msi1_base_msb, ((m.addr >> 32) as u32 & BASE_MSB_ADDR_MASK) | MSI1_ENABLE));
        w.push((r.msi1_data, m.data));
    }
    w.push((r.base_lsb, s.base_paddr as u32));
    w.push((
        r.base_msb,
        ((s.base_paddr >> 32) as u32 & BASE_MSB_ADDR_MASK) | ((ring_size & BASE_MSB_RING_SIZE_MASK) << 8),
    ));
    let remote = s.rdp_paddr.wrapping_add(4 * u64::from(id));
    let batch = s.intr_batch_entries.wrapping_mul(entry) & INT_SETUP_BATCH_MASK;
    let mut misc = 0;
    if s.swap_flags & SRNG_FLAGS_DATA_TLV_SWAP != 0 {
        misc |= MISC_DATA_TLV_SWAP;
    }
    if s.swap_flags & SRNG_FLAGS_RING_PTR_SWAP != 0 {
        misc |= MISC_HOST_FW_SWAP;
    }
    if s.swap_flags & SRNG_FLAGS_MSI_SWAP != 0 {
        misc |= MISC_MSI_SWAP;
    }
    match c.dir {
        RingDir::Src => {
            w.push((r.id, entry & 0xff));
            w.push((r.int_setup0, ((s.intr_timer_us & 0xffff) << INT_SETUP_TIMER_SHIFT) | batch));
            let low = s
                .low_threshold_entries
                .map_or(0, |n| n.wrapping_mul(entry) & INT_SETUP_LOW_THOLD_MASK);
            if let Some(ix1) = r.int_setup1 {
                w.push((ix1, low));
            }
            if id != ring_ids::WBM_IDLE_LINK {
                w.push((r.remote_addr_lsb, remote as u32));
                w.push((r.remote_addr_msb, (remote >> 32) as u32));
            }
            w.push((r.hp, 0));
            w.push((r.tp, 0));
            misc |= MISC_MSI_LOOPCNT_DISABLE | MISC_SRNG_ENABLE;
            if id == ring_ids::WBM_IDLE_LINK {
                misc |= MISC_MSI_RING_ID_DISABLE;
            }
        }
        RingDir::Dst => {
            w.push((r.id, (u32::from(id) << 8) | (entry & 0xff)));
            w.push((r.int_setup0, (((s.intr_timer_us >> 3) & 0xffff) << INT_SETUP_TIMER_SHIFT) | batch));
            w.push((r.remote_addr_lsb, remote as u32));
            w.push((r.remote_addr_msb, (remote >> 32) as u32));
            w.push((r.hp, 0));
            w.push((r.tp, 0));
            misc |= MISC_SRNG_ENABLE;
        }
    }
    w.push((r.misc, misc));
    Ok(w)
}

/// `HAL_CE_DST_RING_CTRL` register of CE pipe `ce` (dst block + 0xb0).
#[must_use]
pub const fn ce_dst_ctrl_reg(ce: u8) -> u32 {
    CE0_DST_REG + CE_DST_STRIDE * ce as u32 + CE_DST_RING_CTRL
}

/// New value of [`ce_dst_ctrl_reg`] from the value read (`old`): bits 15:0
/// replaced by the max rx buffer length (`src_sz_max` of the pipe).
#[must_use]
pub const fn ce_dst_ctrl_value(old: u32, max_len: u16) -> u32 {
    (old & !CE_DST_R0_DEST_CTRL_MAX_LEN) | max_len as u32
}

// ---------------------------------------------------------------------------
// Shadow registers
// ---------------------------------------------------------------------------

/// `HAL_SHADOW_BASE_ADDR` (BAR0, below 4 KiB: always reachable).
pub const SHADOW_BASE_ADDR: u32 = 0x0000_08fc;
/// `HAL_SHADOW_NUM_REGS_MAX`.
pub const SHADOW_NUM_REGS: usize = 40;

/// `HAL_SHADOW_REG(idx)` — BAR0 offset of shadow slot `idx`.
#[must_use]
pub const fn shadow_reg(idx: usize) -> u32 {
    SHADOW_BASE_ADDR + 4 * idx as u32
}

/// The register a shadow slot stands for: R2 HP of a src ring, R2 TP of a dst
/// ring (`ath12k_wifi7_hal_srng_update_shadow_config`). `None` for
/// LMAC/unused rings.
#[must_use]
pub fn shadow_target(kind: RingKind, ring_num: u8) -> Option<u32> {
    let r = ring_regs(kind, ring_num)?;
    Some(match r.dir {
        RingDir::Src => r.hp,
        RingDir::Dst => r.tp,
    })
}

/// One shadow slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadowEntry {
    /// Ring kind.
    pub kind: RingKind,
    /// Ring number.
    pub ring_num: u8,
    /// Target register (what goes into QMI `shadow_reg_v3`).
    pub target: u32,
}

fn shadow_push(out: &mut Vec<ShadowEntry>, kind: RingKind, ring_num: u8) {
    if out.len() >= SHADOW_NUM_REGS {
        return; // Linux: -EINVAL, no slot
    }
    if let Some(target) = shadow_target(kind, ring_num) {
        out.push(ShadowEntry { kind, ring_num, target });
    }
}

/// The WCN7850 shadow slots in Linux order; slot `i` is at [`shadow_reg`]`(i)`.
#[must_use]
pub fn shadow_entries() -> Vec<ShadowEntry> {
    let mut out = Vec::with_capacity(SHADOW_NUM_REGS);
    for kind in ALL_RING_KINDS {
        if matches!(kind, RingKind::CeSrc | RingKind::CeDst | RingKind::CeDstStatus) {
            continue;
        }
        let c = ring_config(kind);
        if c.mac_type != MacType::Umac {
            continue;
        }
        for n in 0..c.max_rings {
            shadow_push(&mut out, kind, n);
        }
    }
    for (pipe, attr) in crate::ce::HOST_CE_CONFIG.iter().enumerate() {
        let pipe = pipe as u8;
        if attr.src_nentries != 0 {
            shadow_push(&mut out, RingKind::CeSrc, pipe);
        }
        if attr.dest_nentries != 0 {
            shadow_push(&mut out, RingKind::CeDst, pipe);
            shadow_push(&mut out, RingKind::CeDstStatus, pipe);
        }
    }
    out
}

/// The `shadow_reg_v3` list for QMI `wlan_cfg` (target register addresses,
/// slot order; 36 entries on WCN7850).
#[must_use]
pub fn shadow_reg_v3() -> Vec<u32> {
    shadow_entries().iter().map(|e| e.target).collect()
}

/// Shadow slot of a ring, if it has one.
#[must_use]
pub fn shadow_slot(kind: RingKind, ring_num: u8) -> Option<usize> {
    shadow_entries()
        .iter()
        .position(|e| e.kind == kind && e.ring_num == ring_num)
}

// ---------------------------------------------------------------------------
// Pointer locations
// ---------------------------------------------------------------------------

/// Where a ring pointer lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PtrLoc {
    /// A BAR0 register (shadow slot or R2 register): `write32(offset, ptr)`.
    Mmio(u32),
    /// `u32` at byte `offset` of the rdp array (device-written; host reads).
    Rdp(u32),
    /// `u32` at byte `offset` of the wrp array (host-written; firmware reads).
    Wrp(u32),
}

/// The two pointers of a ring and where each lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingPointers {
    /// Ring id.
    pub ring_id: u8,
    /// Direction.
    pub dir: RingDir,
    /// Entry size in words (pointer step).
    pub entry_size: u8,
    /// The host's pointer — HP of a src ring, TP of a dst ring — and where to
    /// publish it (after a write barrier).
    pub host_ptr: PtrLoc,
    /// The device's pointer — TP of a src ring, HP of a dst ring — always in
    /// rdp at `4 * ring_id` (Linux `src_ring.tp_addr` / `dst_ring.hp_addr`).
    pub device_ptr: PtrLoc,
}

/// Pointer locations of ring `kind`/`ring_num`. With `shadow` (WCN7850
/// default) UMAC rings publish through their shadow slot; a UMAC ring without
/// a slot, or `shadow == false`, uses its R2 HP (src) / TP (dst) register.
/// LMAC rings publish into wrp at `4 * (ring_id - 160)`.
pub fn ring_pointers(kind: RingKind, ring_num: u8, mac_id: u8, shadow: bool) -> Result<RingPointers, HalError> {
    let c = ring_config(kind);
    let id = ring_id(kind, ring_num, mac_id)?;
    let host_ptr = if c.mac_type == MacType::Umac {
        let slot = if shadow { shadow_slot(kind, ring_num) } else { None };
        match (slot, ring_regs(kind, ring_num)) {
            (Some(i), _) => PtrLoc::Mmio(shadow_reg(i)),
            (None, Some(r)) => PtrLoc::Mmio(match c.dir {
                RingDir::Src => r.hp,
                RingDir::Dst => r.tp,
            }),
            (None, None) => return Err(HalError::BadRingNum),
        }
    } else {
        let idx = id.checked_sub(ring_ids::DMAC_CMN_ID_START).ok_or(HalError::BadRingId)?;
        PtrLoc::Wrp(4 * u32::from(idx))
    };
    Ok(RingPointers {
        ring_id: id,
        dir: c.dir,
        entry_size: c.entry_size,
        host_ptr,
        device_ptr: PtrLoc::Rdp(4 * u32::from(id)),
    })
}

/// HP and TP DMA addresses of an LMAC ring for the HTT `SRING_SETUP` message
/// (Linux `ath12k_hal_srng_get_hp_addr` / `_tp_addr`): src ring HP in wrp, TP
/// in rdp; dst ring HP in rdp, TP in wrp. Returns `(hp_paddr, tp_paddr)`;
/// `None` for UMAC rings (Linux returns 0).
#[must_use]
pub fn lmac_ptr_paddrs(kind: RingKind, ring_num: u8, mac_id: u8, rdp_paddr: u64, wrp_paddr: u64) -> Option<(u64, u64)> {
    if !is_lmac(kind) {
        return None;
    }
    let id = ring_id(kind, ring_num, mac_id).ok()?;
    let rdp = rdp_paddr.wrapping_add(4 * u64::from(id));
    let wrp = wrp_paddr.wrapping_add(4 * u64::from(id.checked_sub(ring_ids::DMAC_CMN_ID_START)?));
    Some(match ring_config(kind).dir {
        RingDir::Src => (wrp, rdp),
        RingDir::Dst => (rdp, wrp),
    })
}

// ---------------------------------------------------------------------------
// Ring arithmetic
// ---------------------------------------------------------------------------

/// Geometry of a ring; pointers are in 32-bit words as in Linux.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingGeom {
    /// Entry size in words.
    pub entry_size: u32,
    /// Number of entries.
    pub num_entries: u32,
}

impl RingGeom {
    /// Geometry of a ring of `kind` with `num_entries` entries.
    #[must_use]
    pub const fn of(kind: RingKind, num_entries: u32) -> Self {
        Self { entry_size: ring_config(kind).entry_size as u32, num_entries }
    }

    /// Ring size in words (`srng->ring_size`).
    #[must_use]
    pub const fn size(&self) -> u32 {
        self.entry_size.saturating_mul(self.num_entries)
    }

    /// Byte size of the descriptor array.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.size() as usize * 4
    }

    /// Pointer after `ptr`: `(ptr + entry_size) % ring_size`.
    #[must_use]
    pub const fn next(&self, ptr: u32) -> u32 {
        let size = self.size() as u64;
        if size == 0 {
            return 0;
        }
        ((ptr as u64 % size + self.entry_size as u64) % size) as u32
    }

    /// Byte offset of the descriptor at `ptr`.
    #[must_use]
    pub const fn byte_offset(&self, ptr: u32) -> usize {
        ptr as usize * 4
    }

    /// Entry index of pointer `ptr`.
    #[must_use]
    pub const fn index(&self, ptr: u32) -> u32 {
        if self.entry_size == 0 { 0 } else { ptr / self.entry_size }
    }

    /// Pointer of entry `index` (modulo the ring).
    #[must_use]
    pub const fn ptr(&self, index: u32) -> u32 {
        let n = if self.num_entries == 0 { 1 } else { self.num_entries };
        (index % n).wrapping_mul(self.entry_size)
    }

    /// Free entries of a src ring with host `hp` and device `tp`
    /// (`ath12k_hal_srng_src_num_free`; one slot always stays empty).
    #[must_use]
    pub const fn src_num_free(&self, hp: u32, tp: u32) -> u32 {
        let size = self.size() as u64;
        let (hp, tp) = (hp as u64, tp as u64);
        if self.entry_size == 0 || hp >= size || tp >= size {
            return 0;
        }
        let words = if tp > hp { tp - hp } else { size - hp + tp };
        ((words / self.entry_size as u64) as u32).saturating_sub(1)
    }

    /// Entries a dst ring holds for the host, device `hp`, host `tp`
    /// (`ath12k_hal_srng_dst_num_free`).
    #[must_use]
    pub const fn dst_num_pending(&self, hp: u32, tp: u32) -> u32 {
        let size = self.size() as u64;
        let (hp, tp) = (hp as u64, tp as u64);
        if self.entry_size == 0 || hp >= size || tp >= size {
            return 0;
        }
        let words = if hp >= tp { hp - tp } else { size - tp + hp };
        (words / self.entry_size as u64) as u32
    }

    /// `true` if a src ring is full (`next(hp) == tp`).
    #[must_use]
    pub const fn src_full(&self, hp: u32, tp: u32) -> bool {
        self.next(hp) == tp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ce_register_addresses() {
        // CE0 src: R0 = umac_ce0_src_reg_base 0x1b80000 + HAL_CE_DST_RING_BASE_LSB 0;
        // HP = + HAL_CE_DST_RING_HP 0x400.
        let r = ring_regs(RingKind::CeSrc, 0).unwrap();
        assert_eq!(r.base_lsb, 0x01b8_0000);
        assert_eq!(r.hp, 0x01b8_0400);
        assert_eq!(r.misc, 0x01b8_0010);
        // CE1 dst: 0x1b81000 + 1 * 0x2000.
        let r = ring_regs(RingKind::CeDst, 1).unwrap();
        assert_eq!(r.base_lsb, 0x01b8_3000);
        assert_eq!(r.hp, 0x01b8_3400);
        // CE1 dst status: 0x1b83000 + 0x58, HP 0x1b83000 + 0x408, TP +4.
        let r = ring_regs(RingKind::CeDstStatus, 1).unwrap();
        assert_eq!(r.base_lsb, 0x01b8_3058);
        assert_eq!(r.hp, 0x01b8_3408);
        assert_eq!(r.tp, 0x01b8_340c);
        assert_eq!(ce_dst_ctrl_reg(1), 0x01b8_30b0);
        assert_eq!(ce_dst_ctrl_value(0xdead_1234, 2048), 0xdead_0800);
    }

    #[test]
    fn dp_register_addresses() {
        // REO2SW2 = ReoDst ring 1: R0 0xa38000 + 0x4e4 + 0x78; HP 0xa3b048 + 8.
        let r = ring_regs(RingKind::ReoDst, 1).unwrap();
        assert_eq!(r.r0, 0x00a3_855c);
        assert_eq!(r.hp, 0x00a3_b050);
        assert_eq!(r.id, 0x00a3_8564);
        // SW2TCL2: 0xa44000 + 0x978, HP 0xa46008.
        let r = ring_regs(RingKind::TclData, 1).unwrap();
        assert_eq!(r.r0, 0x00a4_4978);
        assert_eq!(r.hp, 0x00a4_6008);
        // WBM2SW3 (rx error): 0xa34000 + 0xe08 + 3 * 0x78, HP 0xa370c8 + 24.
        let r = ring_regs(RingKind::Wbm2SwRelease, 3).unwrap();
        assert_eq!(r.r0, 0x00a3_4e08 + 3 * 0x78);
        assert_eq!(r.hp, 0x00a3_70e0);
        assert!(ring_regs(RingKind::RxdmaBuf, 0).is_none());
        assert!(ring_regs(RingKind::TclData, 5).is_none());
    }

    #[test]
    fn ring_id_values() {
        assert_eq!(ring_id(RingKind::CeSrc, 0, 0), Ok(64));
        assert_eq!(ring_id(RingKind::CeDst, 1, 0), Ok(82));
        assert_eq!(ring_id(RingKind::CeDstStatus, 1, 0), Ok(101));
        assert_eq!(ring_id(RingKind::ReoDst, 0, 0), Ok(1));
        assert_eq!(ring_id(RingKind::Wbm2SwRelease, 3, 0), Ok(131));
        // PMAC: + mac_id * 8.
        assert_eq!(ring_id(RingKind::RxdmaBuf, 1, 1), Ok(169));
        assert_eq!(ring_id(RingKind::RxdmaDst, 0, 0), Ok(186));
        assert_eq!(ring_id(RingKind::CeSrc, 12, 0), Err(HalError::BadRingNum));
        assert_eq!(ring_id(RingKind::Ppe2Tcl, 0, 0), Err(HalError::BadRingNum));
        assert_eq!(ring_ids::MAX, 207);
        assert_eq!(WRP_SLOTS, 47);
    }

    #[test]
    fn init_writes_ce1_dst_polled() {
        // CE1 dst ring (src direction), 512 entries of 2 words, base 0x1_0000_1000,
        // rdp 0x2000_0000, ring id 82 -> rdp slot 0x148.
        let s = RingSetup::new(RingKind::CeDst, 1, 0x1_0000_1000, 512, 0x2000_0000);
        let w = ring_init_writes(&s).unwrap();
        assert_eq!(
            w,
            [
                (0x01b8_3000, 0x0000_1000),
                (0x01b8_3004, 0x0004_0001), // addr hi 1 | 1024 words << 8
                (0x01b8_3008, 2),           // entry size only
                (0x01b8_3030, 0),
                (0x01b8_3034, 0),
                (0x01b8_301c, 0x2000_0148), // TP_ADDR
                (0x01b8_3020, 0),
                (0x01b8_3400, 0),    // HP
                (0x01b8_3404, 0),    // TP
                (0x01b8_3010, 0x42), // LOOPCNT_DISABLE | SRNG_ENABLE
            ]
        );
    }

    #[test]
    fn init_writes_ce1_dst_linux_irq_params() {
        // ath12k_ce_init_ring for HAL_CE_DST with interrupts: timer 1024,
        // low threshold nentries - 3 = 509, MSI.
        let mut s = RingSetup::new(RingKind::CeDst, 1, 0x1000, 512, 0x2000_0000);
        s.msi = Some(Msi { addr: 0xfee0_0000, data: 4 });
        s.intr_timer_us = 1024;
        s.low_threshold_entries = Some(509);
        let w = ring_init_writes(&s).unwrap();
        assert_eq!(&w[..3], &[(0x01b8_3048, 0xfee0_0000), (0x01b8_304c, 0x100), (0x01b8_3050, 4)]);
        assert!(w.contains(&(0x01b8_3030, 0x0400_0000)));
        assert!(w.contains(&(0x01b8_3034, 1018)));
    }

    #[test]
    fn init_writes_ce1_dst_status() {
        // Dst ring: R0 0x1b83058, id 101, entry 4, timer 0x1000 -> 0x200 << 16, batch 1*4.
        let mut s = RingSetup::new(RingKind::CeDstStatus, 1, 0x3000, 512, 0x2000_0000);
        s.intr_timer_us = 0x1000;
        s.intr_batch_entries = 1;
        let w = ring_init_writes(&s).unwrap();
        assert_eq!(
            w,
            [
                (0x01b8_3058, 0x3000),
                (0x01b8_305c, 2048 << 8),
                (0x01b8_3060, 0x6504),
                (0x01b8_307c, 0x0200_0004),
                (0x01b8_306c, 0x2000_0194), // HP_ADDR = rdp + 4 * 101
                (0x01b8_3070, 0),
                (0x01b8_3408, 0),
                (0x01b8_340c, 0),
                (0x01b8_3068, 0x40),
            ]
        );
    }

    #[test]
    fn init_writes_wbm_idle_and_errors() {
        let s = RingSetup::new(RingKind::WbmIdleLink, 0, 0x8000, 1024, 0);
        let w = ring_init_writes(&s).unwrap();
        // no TP_ADDR writes; misc gets RING_ID_DISABLE too.
        assert!(!w.iter().any(|&(a, _)| a == 0x00a3_4d3c + 0x1c));
        assert_eq!(*w.last().unwrap(), (0x00a3_4d3c + 0x10, 0x43));
        // LMAC: nothing to write.
        let s = RingSetup::new(RingKind::RxdmaBuf, 0, 0x8000, 1024, 0);
        assert_eq!(ring_init_writes(&s), Ok(Vec::new()));
        let s = RingSetup::new(RingKind::CeSrc, 0, 0x8004, 16, 0);
        assert_eq!(ring_init_writes(&s), Err(HalError::Unaligned));
        let s = RingSetup::new(RingKind::CeSrc, 0, 0x8000, 0x4000, 0);
        assert_eq!(ring_init_writes(&s), Err(HalError::BadSize));
        let s = RingSetup::new(RingKind::CeSrc, 0, 0x8000, 0, 0);
        assert_eq!(ring_init_writes(&s), Err(HalError::BadSize));
        let s = RingSetup::new(RingKind::CeSrc, 0, 0x8000, u32::MAX, 0);
        assert_eq!(ring_init_writes(&s), Err(HalError::BadSize));
    }

    #[test]
    fn shadow_layout() {
        assert_eq!(shadow_reg(0), 0x8fc);
        assert_eq!(shadow_reg(5), 0x910);
        let e = shadow_entries();
        // 8 REO2SW + exc + reinject + cmd + status + 5 TCL + cmd + status +
        // idle + sw2wbm + 8 WBM2SW = 29, then CE0 src, CE1 dst+status,
        // CE2 dst+status, CE3 src, CE4 src = 7.
        assert_eq!(e.len(), 36);
        assert_eq!(e[0].target, 0x00a3_b04c); // REO2SW1 TP (dst)
        assert_eq!(e[8].target, 0x00a3_b08c); // REO2SW0 TP
        assert_eq!(e[9].target, 0x00a3_b028); // SW2REO HP (src)
        assert_eq!(e[12].target, 0x00a4_6000); // SW2TCL1 HP
        assert_eq!(e[19].target, 0x00a3_70b8); // WBM idle link HP
        assert_eq!(e[21].target, 0x00a3_70cc); // WBM2SW0 TP
        assert_eq!(e[29].target, 0x01b8_0400); // CE0 src HP
        assert_eq!(e[30].target, 0x01b8_3400); // CE1 dst HP
        assert_eq!(e[31].target, 0x01b8_340c); // CE1 dst status TP
        assert_eq!(e[34].target, 0x01b8_6400); // CE3 src HP
        assert_eq!(e[35].target, 0x01b8_8400); // CE4 src HP
        assert_eq!(shadow_reg_v3().len(), 36);
        assert_eq!(shadow_slot(RingKind::TclData, 0), Some(12));
        assert_eq!(shadow_slot(RingKind::CeSrc, 5), None);
    }

    #[test]
    fn pointer_locations() {
        let p = ring_pointers(RingKind::CeSrc, 0, 0, true).unwrap();
        assert_eq!(p.host_ptr, PtrLoc::Mmio(0x8fc + 4 * 29));
        assert_eq!(p.device_ptr, PtrLoc::Rdp(64 * 4));
        let p = ring_pointers(RingKind::CeSrc, 0, 0, false).unwrap();
        assert_eq!(p.host_ptr, PtrLoc::Mmio(0x01b8_0400));
        let p = ring_pointers(RingKind::CeDstStatus, 2, 0, true).unwrap();
        assert_eq!(p.host_ptr, PtrLoc::Mmio(shadow_reg(33)));
        assert_eq!(p.dir, RingDir::Dst);
        let p = ring_pointers(RingKind::RxdmaBuf, 0, 0, true).unwrap();
        assert_eq!(p.host_ptr, PtrLoc::Wrp(0));
        assert_eq!(p.device_ptr, PtrLoc::Rdp(160 * 4));
        assert_eq!(lmac_ptr_paddrs(RingKind::RxdmaBuf, 0, 0, 0x1000, 0x2000), Some((0x2000, 0x1000 + 640)));
        assert_eq!(lmac_ptr_paddrs(RingKind::RxdmaDst, 0, 0, 0x1000, 0x2000), Some((0x1000 + 744, 0x2000 + 104)));
        assert_eq!(lmac_ptr_paddrs(RingKind::CeSrc, 0, 0, 0, 0), None);
    }

    #[test]
    fn arithmetic() {
        let g = RingGeom { entry_size: 2, num_entries: 4 };
        assert_eq!(g.size(), 8);
        assert_eq!(g.next(6), 0);
        assert_eq!(g.next(0), 2);
        assert_eq!(g.src_num_free(0, 0), 3);
        assert_eq!(g.src_num_free(6, 2), 1);
        assert_eq!(g.src_num_free(2, 6), 1);
        assert!(g.src_full(6, 0));
        assert_eq!(g.dst_num_pending(2, 6), 2);
        assert_eq!(g.dst_num_pending(4, 4), 0);
        assert_eq!(g.dst_num_pending(9, 0), 0); // garbage HP
        assert_eq!(g.byte_offset(6), 24);
        assert_eq!(g.index(6), 3);
        assert_eq!(g.ptr(5), 2);
        assert_eq!(RingGeom::of(RingKind::CeSrc, 16).bytes(), 256);
        let big = RingGeom { entry_size: 4, num_entries: u32::MAX };
        let _ = big.next(u32::MAX);
        let _ = big.src_num_free(0, 4);
    }
}
