//! Data path of a single-pdev station on WCN7850: the rings the host owns,
//! the descriptors in them, the RX descriptor at the head of every receive
//! buffer and the HTT messages that announce the firmware-facing rings.
//!
//! Sources: Linux `ath12k` `dp.c`, `dp_rx.c`, `dp_htt.[ch]`, `dp_peer.c`,
//! `wifi7/dp*.c`, `wifi7/hal_desc.h`, `wifi7/hal_rx*.{c,h}`,
//! `wifi7/hal_wcn7850.c`, `wifi7/hw.c`. Numbers are re-typed with the Linux
//! names in comments. Rings are described by [`RingKind`] (the numbering of
//! Linux `enum hal_ring_type`) plus ring number and mac id; SRNG register
//! programming itself is `hal`'s job and is not done here.
//!
//! # Two kinds of rings
//!
//! * **UMAC rings** (TCL, WBM, REO, idle link; ring ids < 160): the host
//!   programs their registers directly (base, size, MSI, thresholds) and
//!   moves HP/TP through registers (shadow registers on WCN7850).
//! * **LMAC/DMAC rings** (RXDMA buffer, RXDMA error destination, monitor
//!   status; ring ids >= 160): the host only allocates the memory and tells
//!   the firmware about it with [`HttSrngSetup`]. Their HP/TP live in two
//!   small host arrays shared with the firmware ("rdp"/"wrp", see
//!   [`lmac_hp_tp_addrs`]); the host never writes their registers.
//!
//! # Bring-up order (Linux `ath12k_core_qmi_firmware_ready`)
//!
//! 1. QMI: wlan mode (mission), `ath12k_ce_init_pipes`.
//! 2. `ath12k_dp_cmn_device_init` -> `ath12k_dp_setup` (before HTC!):
//!    1. WBM idle link ring (id 120) + link descriptor banks: fill every ring
//!       entry with a 128-byte link descriptor ([`idle_link_entry`]). This is
//!       **mandatory** — RXDMA, REO and TQM take MSDU/MPDU link descriptors
//!       from it for every frame. Linux sizes it to
//!       [`LINUX_LINK_DESC_COUNT`] (32768 x 128 B = 4 MiB in 3 banks); a first
//!       version can use fewer (power of two, e.g. 8192 = 1 MiB, one bank).
//!    2. Cookie conversion (CC): SPT pages (4 KiB, 512 x u64 "VA" each) and
//!       their PPT entries in CMEM ([`ppt_entry`], CMEM base from QMI
//!       `dev_mem[CMEM]`). Cookies are [`cc_cookie`] values.
//!    3. TCL bank profiles (7 banks, nothing written yet).
//!    4. `ath12k_dp_srng_common_setup`: SW2WBM release (121), TCL data ring 0
//!       (24) + its completion ring WBM2SW0 (128) [+ rings 1/2: 25->130,
//!       26->132], REO reinject (16), RX error release WBM2SW3 (131), REO
//!       exception REO2SW0 (0), REO command (20), REO status (21); then REO
//!       hash routing ([`REO_RING_HASH_MAP`] into `REO1_DEST_RING_CTRL_IX_2/3`).
//!    5. (`reoq_lut` — not on WCN7850.) DSCP->TID tables (optional: we set
//!       `hlos_tid_overwrite` in every TCL command).
//!    6. `ath12k_dp_rx_alloc`: refill ring (160), two "mac buf" rings (161,
//!       169), RXDMA error destination (186), monitor status rings (185, 193);
//!       post RX buffers to the refill ring.
//! 3. `ath12k_core_start`: HTC init, HIF start, HTC ready, **connect HTT
//!    (`HTT_DATA_MSG_SVC`)**, connect WMI, HTC start, wait WMI SERVICE_READY,
//!    write the CC registers ([`REO1_SW_COOKIE_CFG1_VALUE`] etc.), set up REO
//!    destination rings REO2SW1..8 (ids 1..8), WMI INIT, wait READY, WMI set
//!    hw mode DBS, then **HTT version request** ([`htt_version_req`]) and wait
//!    for VERSION_CONF with major [`HTT_TARGET_VERSION_MAJOR`].
//! 4. mac register, then `ath12k_core_pdev_create` -> `ath12k_dp_rx_htt_setup`:
//!    [`HttSrngSetup`] for 160, 161, 169, 186, 185, 193 (in that order), then
//!    [`HttRxRingSelection`] for the two mac buf rings 161 and 169. Enable
//!    interrupts.
//! 5. Per vdev (station): WMI vdev create; vdev params `TX_ENCAP_TYPE` and
//!    `RX_DECAP_TYPE` = 2 (ethernet) if the firmware advertises
//!    `WMI_TLV_SERVICE_ETH_OFFLOAD` (461), else 1 (native wifi); TCL
//!    metadata [`vdev_tcl_metadata`]; pick a bank and write
//!    [`TxBankConfig::value`] to [`tcl_bank_register`].
//! 6. Per peer (the AP): WMI peer create -> HTT PEER_MAP(2) gives `peer_id`,
//!    `hw_peer_id` (= AST index for the TCL search) and AST hash; WMI peer
//!    param `WMI_PEER_SET_DEFAULT_ROUTING` (19) = [`PEER_DEFAULT_ROUTING`];
//!    for every TID 0..=16 a REO queue descriptor ([`reo_qdesc_encode`]) and
//!    `WMI_PEER_REORDER_QUEUE_SETUP_CMDID` with its physical address, the tid,
//!    `ba_window_size_valid = 1` and the BA size. **This is required on
//!    WCN7850** (`reoq_lut_support = false`): REO finds the queue only through
//!    the address the firmware stores in the peer entry; without it every
//!    unicast data frame takes the error path (REO error "queue descriptor
//!    address zero", released to WBM2SW3) instead of REO2SWn.
//!
//! # Ethernet or native wifi
//!
//! WCN7850 does Ethernet encap/decap for a station when the firmware
//! advertises `WMI_TLV_SERVICE_ETH_OFFLOAD` (Linux then enables
//! `SUPPORTS_TX_ENCAP_OFFLOAD`); check the service bit, do not assume it.
//! With it, TX buffers are plain DIX frames ([`EncapType::Ethernet`]) and RX
//! payloads come out as DIX ([`Decap::Ethernet2`]) or 802.3+SNAP. Without it
//! use native wifi: an 802.11 header without QoS control and without crypto
//! header, then LLC/SNAP ([`ethernet_to_nwifi`], [`to_ethernet`]).
//! Note: the `WMI_INIT` resource config of WCN7850 still says
//! `rx_decap_mode = native wifi`; the per-vdev params override it.
//!
//! # TX of one frame (ring 0)
//!
//! 1. Put the frame in DMA memory; Linux keeps the start 128-byte aligned
//!    ([`TX_BUF_ALIGN`], WCN7850 `iova_mask`).
//! 2. Take a free TX descriptor (its [`cc_cookie`]), build [`TclDataCmd`]
//!    with [`TclDataCmd::new`] (rbm SW0 for ring 0, bank, metadata, length,
//!    vdev, AST index/hash, TID) and write it at the TCL data ring HP; bump HP.
//! 3. Completion arrives on WBM2SW0 (128): [`TxCompletion::decode`]; find the
//!    descriptor by `buf_va` (CC done: the value stored in the SPT) or by
//!    [`TxCompletion::cookie`]; free the buffer. Release source TQM with
//!    reason 0, or FW with HTT status 0, means acknowledged.
//!
//! # RX of one frame
//!
//! 1. Refill: post 2048-byte buffers (128-aligned) on the refill ring 160 as
//!    [`BufferAddr`] with rbm [`RBM_SW1`] and a CC cookie; HP lives in host
//!    memory (wrp). The firmware moves them to the mac buf rings.
//! 2. RXDMA writes `[hal_rx_desc 400 B][l3 pad][msdu]`; REO reorders on the
//!    peer/TID queue and pushes a [`ReoDest`] entry to REO2SW1..4 (hash).
//! 3. [`ReoDest::decode`]: drop unless `push_reason` is routing; find the
//!    buffer by `buf_va` or cookie; `msdu_continuation` set = frame spans
//!    buffers (cannot happen below 1648 bytes; a first version drops it).
//! 4. [`rx_msdu`]: checks `msdu_done`, error bits, returns the payload range
//!    `400 + l3_pad .. + msdu_len`; [`to_ethernet`] turns it into DIX.
//! 5. Re-post a buffer on the refill ring.
//!
//! # What a first version can skip
//!
//! Monitor rings (status rings 185/193 can be announced and left empty —
//! WCN7850 has no monitor filter by default, `rxdma1_enable = false`;
//! unverified whether firmware tolerates them missing), TCL rings 1 and 2,
//! REO reinject (defragmentation), REO command/status rings (needed only to
//! update/flush queues; ADDBA can be declined, or answered by re-sending
//! `REORDER_QUEUE_SETUP` with the bigger window on a 512-byte descriptor),
//! REO2SW5..8 (unused with [`REO_RING_HASH_MAP`]), PPDU stats, PN replay
//! checks, fragments, A-MSDU spanning buffers. Not skippable: idle link
//! ring, TCL0 + WBM2SW0, REO2SW1..4 (or a hash map pointing only at SW1),
//! refill + both mac buf rings + RXDMA error ring announced over HTT, the
//! RX ring selection config, REO queue descriptors per TID. The error rings
//! (REO exception 0, WBM2SW3 131, RXDMA error 186) must at least be drained
//! (advance TP); a shortcut that does not return their link descriptors to
//! WBM (SW2WBM ring 121) slowly leaks the idle list.

use alloc::vec::Vec;
use core::ops::Range;

use crate::{le16, le32};

// ───────────────────────────── bit helpers ─────────────────────────────

const fn mask(width: u32) -> u32 {
    if width >= 32 { u32::MAX } else { (1u32 << width) - 1 }
}

/// `value` placed at bits `lo .. lo + width` (excess bits dropped).
const fn put(value: u32, lo: u32, width: u32) -> u32 {
    (value & mask(width)) << lo
}

const fn get(word: u32, lo: u32, width: u32) -> u32 {
    (word >> lo) & mask(width)
}

const fn bit(word: u32, n: u32) -> bool {
    (word >> n) & 1 == 1
}

fn read_words<const N: usize>(bytes: &[u8]) -> Option<[u32; N]> {
    let mut words = [0u32; N];
    for (i, slot) in words.iter_mut().enumerate() {
        *slot = le32(bytes, i * 4)?;
    }
    Some(words)
}

fn to_bytes<const B: usize>(words: &[u32]) -> [u8; B] {
    let mut out = [0u8; B];
    for (chunk, w) in out.chunks_exact_mut(4).zip(words) {
        chunk.copy_from_slice(&w.to_le_bytes());
    }
    out
}

/// Errors of the decoders and builders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DpError {
    /// Input shorter than the structure.
    Truncated,
    /// A value does not fit its field (ring too big, length too long...).
    OutOfRange,
    /// `msdu_done` not set in the RX descriptor: buffer not (fully) written.
    MsduNotDone,
    /// MSDU length plus descriptor exceed one RX buffer.
    BadLength,
    /// The MSDU continues in the next buffer (not handled here).
    Continuation,
    /// Format not supported (raw decap, unknown LLC, wrong ring kind).
    Unsupported,
}

// ─────────────────────────────── rings ───────────────────────────────

/// Ring kind, numbered like Linux `enum hal_ring_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RingKind {
    ReoDst = 0,
    ReoException = 1,
    ReoReinject = 2,
    ReoCmd = 3,
    ReoStatus = 4,
    TclData = 5,
    TclCmd = 6,
    TclStatus = 7,
    CeSrc = 8,
    CeDst = 9,
    CeDstStatus = 10,
    WbmIdleLink = 11,
    Sw2WbmRelease = 12,
    Wbm2SwRelease = 13,
    RxdmaBuf = 14,
    RxdmaDst = 15,
    RxdmaMonitorBuf = 16,
    RxdmaMonitorStatus = 17,
    RxdmaMonitorDst = 18,
    RxdmaMonitorDesc = 19,
    RxdmaDirBuf = 20,
    Ppe2Tcl = 21,
    PpeRelease = 22,
    TxMonitorBuf = 23,
    TxMonitorDst = 24,
}

/// First LMAC/DMAC ring id (`HAL_SRNG_RING_ID_DMAC_CMN_ID_START`).
pub const LMAC_RING_ID_BASE: u16 = 160;
/// Ring ids per PMAC (`HAL_SRNG_RINGS_PER_PMAC`).
pub const RINGS_PER_PMAC: u16 = 8;
/// `HAL_SRNG_RING_ID_MAX` = 183 + 3 * 8.
pub const RING_ID_MAX: u16 = 207;
/// u32 slots of the "rdp" array (indexed by ring id).
pub const RDP_WORDS: usize = RING_ID_MAX as usize;
/// u32 slots of the "wrp" array (indexed by ring id - 160).
pub const WRP_WORDS: usize = 47;

/// Hardware ring id (`enum hal_srng_ring_id`) of a ring on WCN7850, as
/// `ath12k_wifi7_hal_srng_get_ring_id` computes it with the WCN7850 srng
/// config (start ids and ring counts of `hal_wcn7850.c`).
#[must_use]
pub const fn wcn7850_ring_id(kind: RingKind, ring_num: u8, mac_id: u8) -> Option<u16> {
    // (start ring id, max rings, PMAC ring)
    let (start, max, pmac): (u16, u8, bool) = match kind {
        RingKind::ReoDst => (1, 8, false),              // REO2SW1
        RingKind::ReoException => (0, 1, false),        // REO2SW0
        RingKind::ReoReinject => (16, 1, false),        // SW2REO
        RingKind::ReoCmd => (20, 1, false),
        RingKind::ReoStatus => (21, 1, false),
        RingKind::TclData => (24, 5, false),            // SW2TCL1..
        RingKind::TclCmd => (40, 1, false),
        RingKind::TclStatus => (42, 1, false),
        RingKind::CeSrc => (64, 12, false),
        RingKind::CeDst => (81, 12, false),
        RingKind::CeDstStatus => (100, 12, false),
        RingKind::WbmIdleLink => (120, 1, false),
        RingKind::Sw2WbmRelease => (121, 1, false),     // WBM_SW0_RELEASE
        RingKind::Wbm2SwRelease => (128, 8, false),     // WBM2SW0..7
        RingKind::RxdmaBuf => (160, 2, true),           // SW2RXDMA_BUF0
        RingKind::RxdmaDst => (186, 1, true),           // WMAC1_RXDMA2SW0
        RingKind::RxdmaMonitorStatus => (185, 1, true), // WMAC1_SW2RXDMA1_STATBUF
        _ => return None,
    };
    if ring_num >= max || mac_id > 2 {
        return None;
    }
    let mut id = start + ring_num as u16;
    if pmac {
        id += mac_id as u16 * RINGS_PER_PMAC;
    }
    if id >= RING_ID_MAX { None } else { Some(id) }
}

/// Entry size in bytes of the DP ring kinds on WCN7850.
#[must_use]
pub const fn entry_size(kind: RingKind) -> Option<u16> {
    match kind {
        // hal_reo_dest_ring / hal_reo_entrance_ring / hal_tcl_data_cmd /
        // hal_wbm_release_ring: 8 words each.
        RingKind::ReoDst
        | RingKind::ReoException
        | RingKind::ReoReinject
        | RingKind::TclData
        | RingKind::Sw2WbmRelease
        | RingKind::Wbm2SwRelease
        | RingKind::RxdmaDst => Some(32),
        // hal_tlv_64_hdr (8) + hal_reo_get_queue_stats (40)
        RingKind::ReoCmd => Some(48),
        // hal_tlv_64_hdr (8) + hal_reo_get_queue_stats_status (104)
        RingKind::ReoStatus => Some(112),
        // hal_wbm_link_desc / hal_wbm_buffer_ring = ath12k_buffer_addr
        RingKind::WbmIdleLink | RingKind::RxdmaBuf | RingKind::RxdmaMonitorStatus => Some(8),
        _ => None,
    }
}

/// HAL direction: the host writes HP of a source ring, TP of a destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingDir {
    Src,
    Dst,
}

/// Who fills the ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Producer {
    Host,
    Hardware,
    Firmware,
}

/// `enum htt_srng_ring_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HttRingType {
    HwToSw = 0,
    SwToHw = 1,
    SwToSw = 2,
}

/// `enum htt_srng_ring_id` values used on WCN7850.
pub mod htt_ring_id {
    pub const RXDMA_HOST_BUF: u8 = 0;
    pub const RXDMA_MONITOR_STATUS: u8 = 1;
    pub const HOST1_TO_FW_RXBUF: u8 = 5;
    pub const RXDMA_NON_MONITOR_DEST: u8 = 7;
}

/// How the ring is made known to the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingSetup {
    /// UMAC ring: the host programs the SRNG registers (`hal`).
    Registers,
    /// LMAC/DMAC ring: announced with [`HttSrngSetup`].
    Htt { ring_id: u8, ring_type: HttRingType, pdev_id: u8 },
}

/// How much a first version needs the ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Required,
    /// Must exist and be drained; content may be dropped.
    Recommended,
    Optional,
}

/// One DP ring of WCN7850 as Linux sets it up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpRing {
    pub name: &'static str,
    pub kind: RingKind,
    pub ring_num: u8,
    pub mac_id: u8,
    /// `enum hal_srng_ring_id`.
    pub hw_ring_id: u16,
    /// Entries in Linux (default memory profile).
    pub entries: u32,
    /// Suggested entries for a first version (untested on hardware).
    pub small_entries: u32,
    /// Bytes per entry.
    pub entry_size: u16,
    pub dir: RingDir,
    pub producer: Producer,
    pub setup: RingSetup,
    pub need: Need,
    /// Interrupt batch threshold in entries (`intr_batch_cntr_thres_entries`).
    pub intr_batch: u16,
    /// Interrupt timer threshold in µs.
    pub intr_timer_us: u16,
    /// Low-threshold interrupt at `entries / 8` (refill-type rings).
    pub low_thresh_intr: bool,
}

#[allow(clippy::too_many_arguments)]
const fn ring(
    name: &'static str,
    kind: RingKind,
    ring_num: u8,
    mac_id: u8,
    hw_ring_id: u16,
    entries: u32,
    small_entries: u32,
    entry_size: u16,
    dir: RingDir,
    producer: Producer,
    setup: RingSetup,
    need: Need,
    intr: (u16, u16, bool),
) -> DpRing {
    DpRing {
        name,
        kind,
        ring_num,
        mac_id,
        hw_ring_id,
        entries,
        small_entries,
        entry_size,
        dir,
        producer,
        setup,
        need,
        intr_batch: intr.0,
        intr_timer_us: intr.1,
        low_thresh_intr: intr.2,
    }
}

// Interrupt parameters of `ath12k_dp_srng_setup` (HAL_SRNG_INT_*).
const INTR_OTHER: (u16, u16, bool) = (1, 256, false);
const INTR_TX_COMP: (u16, u16, bool) = (256, 1000, false);
const INTR_REO_DST: (u16, u16, bool) = (128, 200, false);
const INTR_RXDMA_BUF: (u16, u16, bool) = (0, 200, true);
const INTR_MON_STATUS: (u16, u16, bool) = (1, 200, true);

const fn htt(ring_id: u8, ring_type: HttRingType, pdev_id: u8) -> RingSetup {
    RingSetup::Htt { ring_id, ring_type, pdev_id }
}

use Need::{Optional, Recommended, Required};
use Producer::{Firmware, Hardware, Host};
use RingDir::{Dst, Src};
use RingSetup::Registers;

/// Every DP ring Linux allocates for WCN7850, in its order
/// (`ath12k_dp_setup`, `ath12k_dp_srng_common_setup`, REO dst setup in
/// `ath12k_core_start`, `ath12k_dp_rx_alloc`). HTT pdev ids follow
/// `DP_SW2HW_MACID` (mac + 1) for SW<->HW rings and the mac id for SW<->SW.
#[rustfmt::skip]
pub const WCN7850_DP_RINGS: [DpRing; 27] = [
    ring("wbm_idle_link", RingKind::WbmIdleLink, 0, 0, 120, LINUX_LINK_DESC_COUNT, 8192, 8, Src, Host, Registers, Required, INTR_OTHER),
    ring("wbm_desc_rel", RingKind::Sw2WbmRelease, 0, 0, 121, 64, 64, 32, Src, Host, Registers, Optional, INTR_OTHER),
    ring("tcl_data0", RingKind::TclData, 0, 0, 24, 512, 512, 32, Src, Host, Registers, Required, INTR_OTHER),
    ring("tx_comp0", RingKind::Wbm2SwRelease, 0, 0, 128, 32768, 1024, 32, Dst, Hardware, Registers, Required, INTR_TX_COMP),
    ring("tcl_data1", RingKind::TclData, 1, 0, 25, 512, 512, 32, Src, Host, Registers, Optional, INTR_OTHER),
    ring("tx_comp2", RingKind::Wbm2SwRelease, 2, 0, 130, 32768, 1024, 32, Dst, Hardware, Registers, Optional, INTR_TX_COMP),
    ring("tcl_data2", RingKind::TclData, 2, 0, 26, 512, 512, 32, Src, Host, Registers, Optional, INTR_OTHER),
    ring("tx_comp4", RingKind::Wbm2SwRelease, 4, 0, 132, 32768, 1024, 32, Dst, Hardware, Registers, Optional, INTR_TX_COMP),
    ring("reo_reinject", RingKind::ReoReinject, 0, 0, 16, 32, 32, 32, Src, Host, Registers, Optional, INTR_OTHER),
    ring("rx_err_rel", RingKind::Wbm2SwRelease, 3, 0, 131, 16384, 1024, 32, Dst, Hardware, Registers, Recommended, INTR_OTHER),
    ring("reo_exception", RingKind::ReoException, 0, 0, 0, 128, 128, 32, Dst, Hardware, Registers, Recommended, INTR_OTHER),
    ring("reo_cmd", RingKind::ReoCmd, 0, 0, 20, 256, 64, 48, Src, Host, Registers, Optional, INTR_OTHER),
    ring("reo_status", RingKind::ReoStatus, 0, 0, 21, 2048, 256, 112, Dst, Hardware, Registers, Optional, INTR_OTHER),
    ring("reo_dst0", RingKind::ReoDst, 0, 0, 1, 2048, 1024, 32, Dst, Hardware, Registers, Required, INTR_REO_DST),
    ring("reo_dst1", RingKind::ReoDst, 1, 0, 2, 2048, 1024, 32, Dst, Hardware, Registers, Required, INTR_REO_DST),
    ring("reo_dst2", RingKind::ReoDst, 2, 0, 3, 2048, 1024, 32, Dst, Hardware, Registers, Required, INTR_REO_DST),
    ring("reo_dst3", RingKind::ReoDst, 3, 0, 4, 2048, 1024, 32, Dst, Hardware, Registers, Required, INTR_REO_DST),
    ring("reo_dst4", RingKind::ReoDst, 4, 0, 5, 2048, 1024, 32, Dst, Hardware, Registers, Optional, INTR_REO_DST),
    ring("reo_dst5", RingKind::ReoDst, 5, 0, 6, 2048, 1024, 32, Dst, Hardware, Registers, Optional, INTR_REO_DST),
    ring("reo_dst6", RingKind::ReoDst, 6, 0, 7, 2048, 1024, 32, Dst, Hardware, Registers, Optional, INTR_REO_DST),
    ring("reo_dst7", RingKind::ReoDst, 7, 0, 8, 2048, 1024, 32, Dst, Hardware, Registers, Optional, INTR_REO_DST),
    ring("rx_refill", RingKind::RxdmaBuf, 0, 0, 160, 8192, 1024, 8, Src, Host,
        htt(htt_ring_id::HOST1_TO_FW_RXBUF, HttRingType::SwToSw, 0), Required, INTR_RXDMA_BUF),
    ring("rx_mac_buf0", RingKind::RxdmaBuf, 1, 0, 161, 4096, 1024, 8, Src, Firmware,
        htt(htt_ring_id::RXDMA_HOST_BUF, HttRingType::SwToHw, 1), Required, INTR_RXDMA_BUF),
    ring("rx_mac_buf1", RingKind::RxdmaBuf, 1, 1, 169, 4096, 1024, 8, Src, Firmware,
        htt(htt_ring_id::RXDMA_HOST_BUF, HttRingType::SwToHw, 2), Required, INTR_RXDMA_BUF),
    ring("rxdma_err_dst", RingKind::RxdmaDst, 0, 0, 186, 1024, 256, 32, Dst, Hardware,
        htt(htt_ring_id::RXDMA_NON_MONITOR_DEST, HttRingType::HwToSw, 1), Required, INTR_OTHER),
    ring("rx_mon_status0", RingKind::RxdmaMonitorStatus, 0, 0, 185, 1024, 128, 8, Src, Host,
        htt(htt_ring_id::RXDMA_MONITOR_STATUS, HttRingType::SwToHw, 1), Optional, INTR_MON_STATUS),
    ring("rx_mon_status1", RingKind::RxdmaMonitorStatus, 0, 1, 193, 1024, 128, 8, Src, Host,
        htt(htt_ring_id::RXDMA_MONITOR_STATUS, HttRingType::SwToHw, 2), Optional, INTR_MON_STATUS),
];

/// Looks a ring up in [`WCN7850_DP_RINGS`] by name.
#[must_use]
pub fn wcn7850_ring(name: &str) -> Option<&'static DpRing> {
    WCN7850_DP_RINGS.iter().find(|r| r.name == name)
}

/// Physical addresses of the HP and TP words of an LMAC ring
/// (`ath12k_hal_srng_get_hp_addr/tp_addr`): `rdp[ring_id]` is written by the
/// device, `wrp[ring_id - 160]` by the host. Source ring: HP in wrp, TP in
/// rdp; destination ring: HP in rdp, TP in wrp. `None` for UMAC rings.
#[must_use]
pub fn lmac_hp_tp_addrs(ring: &DpRing, rdp_base: u64, wrp_base: u64) -> Option<(u64, u64)> {
    let id = ring.hw_ring_id;
    if !(LMAC_RING_ID_BASE..RING_ID_MAX).contains(&id) {
        return None;
    }
    let rdp = rdp_base + 4 * u64::from(id);
    let wrp = wrp_base + 4 * u64::from(id - LMAC_RING_ID_BASE);
    Some(match ring.dir {
        RingDir::Src => (wrp, rdp),
        RingDir::Dst => (rdp, wrp),
    })
}

/// SRNG ring base alignment (`HAL_RING_BASE_ALIGN`).
pub const RING_BASE_ALIGN: usize = 8;

// ─────────────────────── link descriptors / idle list ───────────────────────

/// Bytes of one link descriptor (`HAL_LINK_DESC_SIZE`).
pub const LINK_DESC_SIZE: usize = 128;
/// Alignment of the link descriptor banks (`HAL_LINK_DESC_ALIGN`).
pub const LINK_DESC_ALIGN: usize = 128;
/// Max bytes per bank (`DP_LINK_DESC_ALLOC_SIZE_THRESH`); above
/// this the idle *ring* (8-byte entries) would need the scatter list mode.
pub const LINK_DESC_BANK_MAX_BYTES: usize = 0x20_0000;

/// Link descriptor count of `ath12k_wbm_idle_ring_setup`:
/// mpdu link 16384/6 = 2730, queue 2730/12 = 227, tx msdu 32768/7 = 4681,
/// rx msdu 65536/6 = 10922; sum 18560, rounded up to a power of two.
pub const LINUX_LINK_DESC_COUNT: u32 = {
    let tids: u32 = 64 * 2; // DP_NUM_CLIENTS_MAX * DP_AVG_TIDS_PER_CLIENT
    let mpdu_link = (tids * 128) / 6;
    let queue = mpdu_link / 12;
    let tx_msdu = (tids * 2 * 128) / 7;
    let rx_msdu = (tids * 128 * 4) / 6;
    let n = mpdu_link + queue + tx_msdu + rx_msdu;
    if n & (n - 1) == 0 { n } else { 1 << (32 - n.leading_zeros()) }
};

/// Cookie of link descriptor `index` in bank `bank` (`DP_LINK_DESC_COOKIE_SET`).
#[must_use]
pub const fn link_desc_cookie(index: u32, bank: u32) -> u32 {
    ((index + 0x4000) << 3) | (bank & 7)
}

/// One entry of the WBM idle link ring: the link descriptor address with
/// return manager [`RBM_WBM_DEV0_IDLE_DESC_LIST`].
#[must_use]
pub fn idle_link_entry(paddr: u64, cookie: u32) -> [u8; 8] {
    BufferAddr { paddr, rbm: RBM_WBM_DEV0_IDLE_DESC_LIST, cookie }.encode()
}

// ─────────────────────────── buffer addresses ───────────────────────────

/// `enum hal_rx_buf_return_buf_manager`.
pub const RBM_WBM_IDLE_BUF_LIST: u8 = 0;
pub const RBM_WBM_DEV0_IDLE_DESC_LIST: u8 = 1;
pub const RBM_FW: u8 = 4;
pub const RBM_SW0: u8 = 5;
pub const RBM_SW1: u8 = 6;
pub const RBM_SW2: u8 = 7;
pub const RBM_SW3: u8 = 8;
pub const RBM_SW4: u8 = 9;
/// Return manager for buffers posted on the refill ring
/// (`ath12k_hw_hal_params_wcn7850.rx_buf_rbm`).
pub const RX_BUF_RBM: u8 = RBM_SW1;
/// Return manager RX buffers carry when WBM releases them to WBM2SW3.
pub const RX_ERR_RBM: u8 = RBM_SW3;

/// TCL data ring -> (WBM2SW completion ring number, return manager)
/// (`ath12k_hal_tcl_to_wbm_rbm_map_wcn7850`).
pub const TCL_RING_MAP: [(u8, u8); 3] = [(0, RBM_SW0), (2, RBM_SW2), (4, RBM_SW4)];

/// `struct ath12k_buffer_addr`: 40-bit address, return manager, 20-bit cookie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BufferAddr {
    pub paddr: u64,
    pub rbm: u8,
    pub cookie: u32,
}

impl BufferAddr {
    /// `BUFFER_ADDR_INFO0_ADDR` (31:0), `INFO1_ADDR` (7:0),
    /// `INFO1_RET_BUF_MGR` (11:8), `INFO1_SW_COOKIE` (31:12).
    #[must_use]
    pub const fn words(&self) -> [u32; 2] {
        [
            self.paddr as u32,
            put((self.paddr >> 32) as u32, 0, 8) | put(self.rbm as u32, 8, 4) | put(self.cookie, 12, 20),
        ]
    }

    #[must_use]
    pub const fn from_words(w0: u32, w1: u32) -> Self {
        Self {
            paddr: (w0 as u64) | ((get(w1, 0, 8) as u64) << 32),
            rbm: get(w1, 8, 4) as u8,
            cookie: get(w1, 12, 20),
        }
    }

    #[must_use]
    pub fn encode(&self) -> [u8; 8] {
        to_bytes(&self.words())
    }

    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let [w0, w1] = read_words::<2>(bytes)?;
        Some(Self::from_words(w0, w1))
    }
}

/// One entry of the RX refill ring (`ath12k_hal_rx_buf_addr_info_set`).
#[must_use]
pub fn rx_refill_entry(paddr: u64, cookie: u32) -> [u8; 8] {
    BufferAddr { paddr, rbm: RX_BUF_RBM, cookie }.encode()
}

// ─────────────────────────── cookie conversion ───────────────────────────

/// Entries of one SPT page (`ATH12K_MAX_SPT_ENTRIES`, 4 KiB of u64).
pub const SPT_ENTRIES: u32 = 512;
/// PPT entries in CMEM (`ATH12K_MAX_PPT_ENTRIES`).
pub const PPT_ENTRIES: u32 = 1024;

/// Cookie of SPT entry `spt` in PPT page `ppt` (`ath12k_dp_cc_cookie_gen`):
/// PPT index in bits 19:9, SPT index in 8:0. With CC enabled the hardware
/// replaces it by the u64 stored at that SPT slot (`buf_va`). Linux places
/// TX pages first (PPT 0..), RX pages after them.
#[must_use]
pub const fn cc_cookie(ppt: u16, spt: u16) -> u32 {
    put(ppt as u32, 9, 11) | put(spt as u32, 0, 9)
}

/// Splits a CC cookie into (PPT, SPT) index.
#[must_use]
pub const fn cc_split(cookie: u32) -> (u16, u16) {
    (get(cookie, 9, 11) as u16, get(cookie, 0, 9) as u16)
}

/// Value written at `cmem_base + 4 * ppt` for an SPT page (4 KiB aligned):
/// `paddr >> 12` (`ath12k_dp_cmem_init`).
#[must_use]
pub const fn ppt_entry(spt_page_paddr: u64) -> u32 {
    (spt_page_paddr >> 12) as u32
}

/// UMAC REO register block (`HAL_SEQ_WCSS_UMAC_REO_REG`).
pub const REO_REG_BASE: u32 = 0x00a3_8000;
/// UMAC WBM register block (`HAL_SEQ_WCSS_UMAC_WBM_REG`).
pub const WBM_REG_BASE: u32 = 0x00a3_4000;
/// UMAC TCL register block (`HAL_SEQ_WCSS_UMAC_TCL_REG`).
pub const TCL_REG_BASE: u32 = 0x00a4_4000;
/// `REO1_SW_COOKIE_CFG0` (WCN7850): write the CMEM base.
pub const REO1_SW_COOKIE_CFG0: u32 = REO_REG_BASE + 0x50;
/// `REO1_SW_COOKIE_CFG1` (WCN7850).
pub const REO1_SW_COOKIE_CFG1: u32 = REO_REG_BASE + 0x54;
/// CMEM base MSB 0x10, PPT MSB 19, SPT MSB 8, align, enable, global enable.
pub const REO1_SW_COOKIE_CFG1_VALUE: u32 =
    put(0x10, 0, 8) | put(19, 8, 5) | put(8, 13, 5) | (1 << 18) | (1 << 19) | (1 << 20);
/// `WBM_SW_COOKIE_CFG0`: write the CMEM base.
pub const WBM_SW_COOKIE_CFG0: u32 = WBM_REG_BASE + 0x40;
/// `WBM_SW_COOKIE_CFG1`.
pub const WBM_SW_COOKIE_CFG1: u32 = WBM_REG_BASE + 0x44;
/// CMEM base MSB 0x10, PPT MSB 19, SPT MSB 8, align.
pub const WBM_SW_COOKIE_CFG1_VALUE: u32 = put(0x10, 0, 8) | put(19, 8, 5) | put(8, 13, 5) | (1 << 18);
/// `WBM_SW_COOKIE_CFG2`: read, OR in [`WBM_SW_COOKIE_CFG2_SET`], write.
pub const WBM_SW_COOKIE_CFG2: u32 = WBM_REG_BASE + 0x90;
/// Release path, error path, conversion indication.
pub const WBM_SW_COOKIE_CFG2_SET: u32 = (1 << 0) | (1 << 1) | (1 << 3);
/// `WBM_SW_COOKIE_CONVERT_CFG`: read, OR in [`WBM_SW_COOKIE_CONVERT_SET`], write.
pub const WBM_SW_COOKIE_CONVERT_CFG: u32 = WBM_REG_BASE + 0x94;
/// Global enable (bit 8) + WBM2SW0, 2, 3, 4 (bits 1, 3, 4, 5).
pub const WBM_SW_COOKIE_CONVERT_SET: u32 = (1 << 8) | (1 << 1) | (1 << 3) | (1 << 4) | (1 << 5);

/// REO hash -> ring map (`ath12k_dp_srng_common_setup`): SW1..SW4 twice,
/// written to `REO1_DEST_RING_CTRL_IX_2` and `_3`. Use `0x1111_1111` to
/// route everything to REO2SW1 only.
pub const REO_RING_HASH_MAP: u32 = 0x4321_4321;
/// WMI peer param `WMI_PEER_SET_DEFAULT_ROUTING` (19) value:
/// `DP_RX_HASH_ENABLE | (reo_dest = mac 0 + 1) << 1`.
pub const PEER_DEFAULT_ROUTING: u32 = 1 | (1 << 1);

// ─────────────────────────────────── TX ───────────────────────────────────

/// Alignment Linux gives TX buffers on WCN7850 (`iova_mask` = 128 - 1).
pub const TX_BUF_ALIGN: usize = 128;
/// TCL register banks on WCN7850 (`num_tcl_banks`).
pub const NUM_TCL_BANKS: u8 = 7;
/// `HAL_TCL_SW_CONFIG_BANK_ADDR`.
pub const TCL_SW_CONFIG_BANK_ADDR: u32 = 0x00a4_408c;

/// Register of TCL bank `bank_id` (`ath12k_wifi7_hal_tx_configure_bank_register`).
#[must_use]
pub const fn tcl_bank_register(bank_id: u8) -> u32 {
    TCL_SW_CONFIG_BANK_ADDR + 4 * bank_id as u32
}

/// `enum hal_tcl_encap_type` (= `ATH12K_HW_TXRX_*` vdev param values).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EncapType {
    Raw = 0,
    NativeWifi = 1,
    Ethernet = 2,
    Ieee8023 = 3,
}

/// TCL bank register value (`ath12k_wifi7_dp_tx_get_vdev_bank_config`,
/// `HAL_TX_BANK_CONFIG_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxBankConfig {
    pub epd: bool,
    pub encap: EncapType,
    /// Only for raw frames with software crypto; 0 otherwise.
    pub encrypt_type: u8,
    pub index_lookup: bool,
    pub addrx: bool,
    pub addry: bool,
    pub mesh: u8,
    pub vdev_id_check: bool,
    pub pmac_id: u8,
    pub dscp_tid_map: u8,
}

impl TxBankConfig {
    /// A station vdev: AddrY search (`HAL_TX_ADDRY_EN`), index lookup, vdev
    /// id check — exactly what Linux programs.
    #[must_use]
    pub const fn station(encap: EncapType) -> Self {
        Self {
            epd: false,
            encap,
            encrypt_type: 0,
            index_lookup: true,
            addrx: false,
            addry: true,
            mesh: 0,
            vdev_id_check: true,
            pmac_id: 0,
            dscp_tid_map: 0,
        }
    }

    /// EPD 0, encap 2:1, encrypt 6:3, src swap 7, link meta swap 8,
    /// index lookup 9, AddrX 10, AddrY 11, mesh 13:12, vdev id check 14,
    /// pmac 16:15, DSCP-TID map 22:17.
    #[must_use]
    pub const fn value(&self) -> u32 {
        put(self.epd as u32, 0, 1)
            | put(self.encap as u32, 1, 2)
            | put(self.encrypt_type as u32, 3, 4)
            | put(self.index_lookup as u32, 9, 1)
            | put(self.addrx as u32, 10, 1)
            | put(self.addry as u32, 11, 1)
            | put(self.mesh as u32, 12, 2)
            | put(self.vdev_id_check as u32, 14, 1)
            | put(self.pmac_id as u32, 15, 2)
            | put(self.dscp_tid_map as u32, 17, 6)
    }
}

/// Vdev-based TCL metadata (`ath12k_dp_vdev_tx_attach`, HTT TCL metadata
/// v2): type 1 (1:0), valid-HTT 0 (2), vdev id (10:3), pdev id (12:11).
/// `pdev_id` is the firmware's pdev id from the WMI mac/phy caps.
#[must_use]
pub const fn vdev_tcl_metadata(vdev_id: u8, pdev_id: u8) -> u16 {
    (put(1, 0, 2) | put(vdev_id as u32, 3, 8) | put(pdev_id as u32, 11, 2)) as u16
}

/// Peer-based TCL metadata: type 0, peer id in 15:3.
#[must_use]
pub const fn peer_tcl_metadata(peer_id: u16) -> u16 {
    put(peer_id as u32, 3, 13) as u16
}

/// `HAL_TCL_DATA_CMD_INFO2_*_CKSUM_EN`: IPv4, UDP4, UDP6, TCP4, TCP6.
pub const TCL_CSUM_ALL: u32 = 0x1f << 16;
/// `HAL_TCL_DATA_CMD_INFO2_TO_FW`.
pub const TCL_TO_FW: u32 = 1 << 21;

/// What a station vdev contributes to every TCL command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaTxContext {
    pub bank_id: u8,
    /// [`vdev_tcl_metadata`].
    pub tcl_metadata: u16,
    pub vdev_id: u8,
    /// LMAC id (0 on WCN7850).
    pub pmac_id: u8,
    /// `hw_peer_id` of the AP from PEER_MAP (search index).
    pub ast_idx: u16,
    /// AST hash of the AP from PEER_MAP (cache set, 4 bits used).
    pub ast_hash: u16,
}

/// `struct hal_tcl_data_cmd` (32 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TclDataCmd {
    pub buf: BufferAddr,
    /// Descriptor type: false = buffer, true = MSDU extension descriptor.
    pub ext_desc: bool,
    pub bank_id: u8,
    /// `cmd_num`: carries the TCL metadata.
    pub cmd_num: u16,
    pub data_len: u16,
    pub pkt_offset: u16,
    /// Raw INFO2 flag bits 16..21 ([`TCL_CSUM_ALL`], [`TCL_TO_FW`]).
    pub flags0: u32,
    pub tid_overwrite: bool,
    pub tid: u8,
    pub pmac_id: u8,
    pub vdev_id: u8,
    pub search_index: u32,
    pub cache_set: u8,
    pub lookup_override: bool,
}

impl TclDataCmd {
    /// The command Linux builds for one unicast frame of a station
    /// (`ath12k_wifi7_dp_tx` + `ath12k_wifi7_hal_tx_cmd_desc_setup`):
    /// buffer type, HLOS TID overwrite, TCL ring `ring` (0..3) decides the
    /// return manager.
    pub fn new(
        ctx: &StaTxContext,
        ring: usize,
        paddr: u64,
        len: usize,
        cookie: u32,
        tid: u8,
    ) -> Result<Self, DpError> {
        let &(_, rbm) = TCL_RING_MAP.get(ring).ok_or(DpError::OutOfRange)?;
        let data_len = u16::try_from(len).map_err(|_| DpError::OutOfRange)?;
        if paddr >> 40 != 0 || cookie >> 20 != 0 || tid > 15 {
            return Err(DpError::OutOfRange);
        }
        Ok(Self {
            buf: BufferAddr { paddr, rbm, cookie },
            ext_desc: false,
            bank_id: ctx.bank_id,
            cmd_num: ctx.tcl_metadata,
            data_len,
            pkt_offset: 0,
            flags0: 0,
            tid_overwrite: true,
            tid,
            pmac_id: ctx.pmac_id,
            vdev_id: ctx.vdev_id,
            search_index: u32::from(ctx.ast_idx),
            cache_set: (ctx.ast_hash & 0xf) as u8,
            lookup_override: false,
        })
    }

    /// Words: buf_addr_info (0,1); info0 = cmd_type 0, desc_type 1,
    /// bank_id 7:2; info1 = cmd_num 31:16; info2 = data_len 15:0, flags
    /// 21:16, pkt_offset 31:23; info3 = tid_overwrite 0, tid 7:4, pmac 10:9,
    /// vdev 31:24; info4 = search_index 19:0, cache_set 23:20, lookup
    /// override 24; info5 = 0 (ring id / looping count are the hardware's).
    #[must_use]
    pub fn words(&self) -> [u32; 8] {
        let [w0, w1] = self.buf.words();
        [
            w0,
            w1,
            put(self.ext_desc as u32, 1, 1) | put(u32::from(self.bank_id), 2, 6),
            put(u32::from(self.cmd_num), 16, 16),
            put(u32::from(self.data_len), 0, 16)
                | (self.flags0 & (0x3f << 16))
                | put(u32::from(self.pkt_offset), 23, 9),
            put(self.tid_overwrite as u32, 0, 1)
                | put(u32::from(self.tid), 4, 4)
                | put(u32::from(self.pmac_id), 9, 2)
                | put(u32::from(self.vdev_id), 24, 8),
            put(self.search_index, 0, 20)
                | put(u32::from(self.cache_set), 20, 4)
                | put(self.lookup_override as u32, 24, 1),
            0,
        ]
    }

    #[must_use]
    pub fn encode(&self) -> [u8; 32] {
        to_bytes(&self.words())
    }

    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let w = read_words::<8>(bytes)?;
        Some(Self {
            buf: BufferAddr::from_words(w[0], w[1]),
            ext_desc: bit(w[2], 1),
            bank_id: get(w[2], 2, 6) as u8,
            cmd_num: get(w[3], 16, 16) as u16,
            data_len: get(w[4], 0, 16) as u16,
            pkt_offset: get(w[4], 23, 9) as u16,
            flags0: w[4] & (0x3f << 16),
            tid_overwrite: bit(w[5], 0),
            tid: get(w[5], 4, 4) as u8,
            pmac_id: get(w[5], 9, 2) as u8,
            vdev_id: get(w[5], 24, 8) as u8,
            search_index: get(w[6], 0, 20),
            cache_set: get(w[6], 20, 4) as u8,
            lookup_override: bit(w[6], 24),
        })
    }
}

/// `enum hal_wbm_rel_src_module`.
pub const REL_SRC_TQM: u8 = 0;
pub const REL_SRC_RXDMA: u8 = 1;
pub const REL_SRC_REO: u8 = 2;
pub const REL_SRC_FW: u8 = 3;
pub const REL_SRC_SW: u8 = 4;

/// `enum hal_wbm_tqm_rel_reason` (release source TQM).
pub const TQM_REASON_FRAME_ACKED: u8 = 0;
pub const TQM_REASON_REMOVE_MPDU: u8 = 1;
pub const TQM_REASON_REMOVE_TX: u8 = 2;
pub const TQM_REASON_REMOVE_NOTX: u8 = 3;
pub const TQM_REASON_REMOVE_AGED: u8 = 4;
pub const TQM_REASON_DROP_THRESHOLD: u8 = 10;
pub const TQM_REASON_VDEV_MISMATCH_DROP: u8 = 14;

/// `enum hal_wbm_htt_tx_comp_status` (release source FW).
pub const HTT_TX_STATUS_OK: u8 = 0;
pub const HTT_TX_STATUS_DROP: u8 = 1;
pub const HTT_TX_STATUS_TTL: u8 = 2;
pub const HTT_TX_STATUS_REINJ: u8 = 3;
pub const HTT_TX_STATUS_INSPECT: u8 = 4;
pub const HTT_TX_STATUS_MEC_NOTIFY: u8 = 5;
pub const HTT_TX_STATUS_VDEVID_MISMATCH: u8 = 6;

/// One entry of a TX completion ring (`struct hal_wbm_completion_ring_tx`,
/// with the HTT status overlay of `htt_tx_wbm_completion`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TxCompletion {
    /// Words 0..1: with CC done the u64 from the SPT slot; otherwise the
    /// original buffer address info (cookie in bits 63:44).
    pub buf_va: u64,
    /// `HAL_WBM_COMPL_TX_INFO0_CC_DONE` (30).
    pub cc_done: bool,
    /// `REL_SRC_MODULE` (2:0): [`REL_SRC_TQM`] or [`REL_SRC_FW`].
    pub release_source: u8,
    pub desc_type: u8,
    pub rbm: u8,
    /// Bits 16:13: TQM release reason, or HTT status when the source is FW.
    pub status: u8,
    pub wbm_internal_error: bool,
    /// Cookie bits 11:0 (info0 29:18) and 19:12 (info3 27:20).
    sw_cookie_split: u32,
    pub tqm_status_number: u32,
    pub transmit_count: u8,
    pub ack_rssi: u8,
    pub first_msdu: bool,
    pub last_msdu: bool,
    pub peer_id: u16,
    pub tid: u8,
    pub looping_count: u8,
}

impl TxCompletion {
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let w = read_words::<8>(bytes)?;
        let release_source = get(w[2], 0, 3) as u8;
        let ack_rssi = if release_source == REL_SRC_FW {
            get(w[4], 24, 8) // HTT_TX_WBM_COMP_INFO2_ACK_RSSI
        } else {
            get(w[4], 0, 8)
        } as u8;
        Some(Self {
            buf_va: u64::from(w[0]) | (u64::from(w[1]) << 32),
            cc_done: bit(w[2], 30),
            release_source,
            desc_type: get(w[2], 6, 3) as u8,
            rbm: get(w[2], 9, 4) as u8,
            status: get(w[2], 13, 4) as u8,
            wbm_internal_error: bit(w[2], 31),
            sw_cookie_split: get(w[2], 18, 12) | (get(w[7], 20, 8) << 12),
            tqm_status_number: get(w[3], 0, 24),
            transmit_count: get(w[3], 24, 7) as u8,
            ack_rssi,
            first_msdu: bit(w[4], 8),
            last_msdu: bit(w[4], 9),
            peer_id: get(w[7], 0, 16) as u16,
            tid: get(w[7], 16, 4) as u8,
            looping_count: get(w[7], 28, 4) as u8,
        })
    }

    /// The 20-bit cookie given in the TCL command: without CC from the
    /// buffer address info (`BUFFER_ADDR_INFO1_SW_COOKIE` of word 1), with
    /// CC from the split cookie fields (assumed valid, as in the HW layout).
    #[must_use]
    pub const fn cookie(&self) -> u32 {
        if self.cc_done {
            self.sw_cookie_split
        } else {
            get((self.buf_va >> 32) as u32, 12, 20)
        }
    }

    /// Frame acknowledged by the peer.
    #[must_use]
    pub const fn acked(&self) -> bool {
        (self.release_source == REL_SRC_TQM && self.status == TQM_REASON_FRAME_ACKED)
            || (self.release_source == REL_SRC_FW && self.status == HTT_TX_STATUS_OK)
    }
}

// ─────────────────────────────────── RX ───────────────────────────────────

/// `enum ath12k_peer_metadata_version`: WCN7850 uses V1A when the firmware
/// advertises service 365 (`PEER_METADATA_V1A_V1B_SUPPORT`), else the
/// version from SERVICE_READY_EXT2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerMetadataVersion {
    V0,
    V1,
    V1A,
    V1B,
}

/// Peer id inside `peer_meta_data` (`RX_MPDU_DESC_META_DATA_*_PEER_ID`).
#[must_use]
pub const fn peer_id_from_metadata(meta: u32, ver: PeerMetadataVersion) -> u16 {
    match ver {
        PeerMetadataVersion::V0 => get(meta, 0, 16) as u16,
        _ => get(meta, 0, 14) as u16,
    }
}

/// `enum hal_reo_dest_ring_push_reason`.
pub const REO_PUSH_ERROR: u8 = 0;
pub const REO_PUSH_ROUTING: u8 = 1;
/// `enum hal_reo_dest_ring_error_code` (a few).
pub const REO_ERR_QUEUE_DESC_ADDR_ZERO: u8 = 0;
pub const REO_ERR_QUEUE_DESC_INVALID: u8 = 1;
pub const REO_ERR_AMPDU_IN_NON_BA: u8 = 2;
pub const REO_ERR_NON_BA_DUPLICATE: u8 = 3;
pub const REO_ERR_BA_DUPLICATE: u8 = 4;
pub const REO_ERR_FRAME_2K_JUMP: u8 = 5;
pub const REO_ERR_PN_CHECK_FAILED: u8 = 11;

/// One entry of a REO destination (or exception) ring,
/// `struct hal_reo_dest_ring` (32 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReoDest {
    pub buf: BufferAddr,
    // rx_mpdu_desc.info0
    pub msdu_count: u8,
    pub fragment: bool,
    pub mpdu_retry: bool,
    pub ampdu: bool,
    pub bar_frame: bool,
    pub valid_pn: bool,
    pub raw_mpdu: bool,
    pub more_fragments: bool,
    pub qos_valid: bool,
    pub tid: u8,
    /// rx_mpdu_desc.peer_meta_data (see [`peer_id_from_metadata`]).
    pub peer_metadata: u32,
    // rx_msdu_desc.info0
    pub first_msdu: bool,
    pub last_msdu: bool,
    pub continuation: bool,
    pub msdu_len: u16,
    pub msdu_drop: bool,
    pub valid_sa: bool,
    pub valid_da: bool,
    pub da_mcbc: bool,
    pub l3_pad_msb: bool,
    pub l4_csum_fail: bool,
    pub ip_csum_fail: bool,
    pub from_ds: bool,
    pub to_ds: bool,
    pub intra_bss: bool,
    pub decap: u8,
    /// buf_va_lo/hi: the SPT value when cookie conversion is on.
    pub buf_va: u64,
    // info0
    /// 0 = MSDU buffer, 1 = link descriptor.
    pub buffer_type: u8,
    pub push_reason: u8,
    pub error_code: u8,
    pub msdu_data_size: u8,
    pub sw_exception: bool,
    pub src_link_id: u8,
    pub ring_id: u8,
    pub looping_count: u8,
}

impl ReoDest {
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let w = read_words::<8>(bytes)?;
        let (mpdu, msdu, info0) = (w[2], w[4], w[7]);
        Some(Self {
            buf: BufferAddr::from_words(w[0], w[1]),
            msdu_count: get(mpdu, 0, 8) as u8,
            fragment: bit(mpdu, 8),
            mpdu_retry: bit(mpdu, 9),
            ampdu: bit(mpdu, 10),
            bar_frame: bit(mpdu, 11),
            valid_pn: bit(mpdu, 12),
            raw_mpdu: bit(mpdu, 13),
            more_fragments: bit(mpdu, 14),
            qos_valid: bit(mpdu, 27),
            tid: get(mpdu, 28, 4) as u8,
            peer_metadata: w[3],
            first_msdu: bit(msdu, 0),
            last_msdu: bit(msdu, 1),
            continuation: bit(msdu, 2),
            msdu_len: get(msdu, 3, 14) as u16,
            msdu_drop: bit(msdu, 17),
            valid_sa: bit(msdu, 18),
            valid_da: bit(msdu, 19),
            da_mcbc: bit(msdu, 20),
            l3_pad_msb: bit(msdu, 21),
            l4_csum_fail: bit(msdu, 22),
            ip_csum_fail: bit(msdu, 23),
            from_ds: bit(msdu, 24),
            to_ds: bit(msdu, 25),
            intra_bss: bit(msdu, 26),
            decap: get(msdu, 29, 2) as u8,
            buf_va: u64::from(w[5]) | (u64::from(w[6]) << 32),
            buffer_type: get(info0, 0, 1) as u8,
            push_reason: get(info0, 1, 2) as u8,
            error_code: get(info0, 3, 5) as u8,
            msdu_data_size: get(info0, 8, 4) as u8,
            sw_exception: bit(info0, 12),
            src_link_id: get(info0, 13, 3) as u8,
            ring_id: get(info0, 20, 8) as u8,
            looping_count: get(info0, 28, 4) as u8,
        })
    }

    /// Pushed by routing instruction (the normal case); anything else is an
    /// error Linux drops.
    #[must_use]
    pub const fn is_routed(&self) -> bool {
        self.push_reason == REO_PUSH_ROUTING
    }

    #[must_use]
    pub const fn peer_id(&self, ver: PeerMetadataVersion) -> u16 {
        peer_id_from_metadata(self.peer_metadata, ver)
    }
}

/// An RX entry of the WBM error release ring WBM2SW3 (ring 131),
/// `hal_wbm_release_ring_rx` / `_cc_rx` (`ath12k_wifi7_hal_wbm_desc_parse_err`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WbmRxRelease {
    pub cc_done: bool,
    /// Only when `cc_done`.
    pub buf_va: u64,
    /// Without CC: from the buffer address info; with CC: `info1` 27:8.
    pub cookie: u32,
    /// Expected [`RX_ERR_RBM`].
    pub rbm: u8,
    pub release_source: u8,
    pub bm_action: u8,
    pub desc_type: u8,
    /// REO or RXDMA push reason, depending on the source.
    pub push_reason: u8,
    /// REO or RXDMA error code, depending on the source.
    pub error_code: u8,
    pub first_msdu: bool,
    pub last_msdu: bool,
    pub continuation: bool,
    pub peer_metadata: u32,
}

impl WbmRxRelease {
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let w = read_words::<8>(bytes)?;
        let info0 = w[2];
        let cc_done = bit(info0, 16);
        let release_source = get(info0, 0, 3) as u8;
        let (buf_va, cookie, rbm) = if cc_done {
            (u64::from(w[0]) | (u64::from(w[1]) << 32), get(w[7], 8, 20), get(info0, 9, 4) as u8)
        } else {
            let b = BufferAddr::from_words(w[0], w[1]);
            (0, b.cookie, b.rbm)
        };
        let (push_reason, error_code) = if release_source == REL_SRC_REO {
            (get(info0, 24, 2) as u8, get(info0, 26, 5) as u8)
        } else {
            (get(info0, 17, 2) as u8, get(info0, 19, 5) as u8)
        };
        Some(Self {
            cc_done,
            buf_va,
            cookie,
            rbm,
            release_source,
            bm_action: get(info0, 3, 3) as u8,
            desc_type: get(info0, 6, 3) as u8,
            push_reason,
            error_code,
            first_msdu: bit(w[5], 0),
            last_msdu: bit(w[5], 1),
            continuation: bit(w[5], 2),
            peer_metadata: w[4],
        })
    }
}

/// RX buffer size posted to the refill ring (`DP_RX_BUFFER_SIZE`).
pub const RX_BUFFER_SIZE: usize = 2048;
/// RX buffer alignment (`DP_RX_BUFFER_ALIGN_SIZE`).
pub const RX_BUFFER_ALIGN: usize = 128;

/// `sizeof(struct hal_rx_desc_wcn7850)`: msdu_end_tag 8 + rx_msdu_end 128 +
/// pad 8 + mpdu_start_tag 8 + rx_mpdu_start 120 + rx_pkt_hdr_tlv 128.
pub const RX_DESC_SIZE: usize = 400;
/// `offsetof(msdu_end_tag)` — HTT `rx_msdu_end_offset`.
pub const RX_MSDU_END_TAG_OFFSET: usize = 0;
/// `offsetof(mpdu_start_tag)` — HTT `rx_mpdu_start_offset`.
pub const RX_MPDU_START_TAG_OFFSET: usize = 144;
/// `offsetof(pkt_hdr_tlv)` — HTT `rx_header_offset`.
pub const RX_PKT_HDR_TLV_OFFSET: usize = 272;

/// Byte offsets of the fields read, inside the buffer.
pub mod rx_off {
    /// `msdu_end.sa_sw_peer_id` (u16).
    pub const MSDU_END_SA_SW_PEER_ID: usize = 48;
    /// `msdu_end.info5` (u16): to/from DS, DA mcbc, l3 pad, first/last.
    pub const MSDU_END_INFO5: usize = 50;
    /// `msdu_end.info6`: fragment flag (31).
    pub const MSDU_END_INFO6: usize = 56;
    /// `msdu_end.info10`: msdu length 13:0.
    pub const MSDU_END_INFO10: usize = 80;
    /// `msdu_end.info11`: decap format 9:8, mesh ctrl 22.
    pub const MSDU_END_INFO11: usize = 84;
    /// `msdu_end.info12`: rate / bw / nss.
    pub const MSDU_END_INFO12: usize = 96;
    /// `msdu_end.info13`: error bits.
    pub const MSDU_END_INFO13: usize = 128;
    /// `msdu_end.info14`: decrypt status 12:10, msdu_done 31.
    pub const MSDU_END_INFO14: usize = 132;
    /// `mpdu_start.info2`: enc type 5:2, tid 18:15.
    pub const MPDU_START_INFO2: usize = 180;
    /// `mpdu_start.peer_meta_data`.
    pub const MPDU_START_PEER_META: usize = 184;
    /// `mpdu_start.phy_ppdu_id` (u16).
    pub const MPDU_START_PHY_PPDU_ID: usize = 190;
    /// `mpdu_start.sw_peer_id` (u16).
    pub const MPDU_START_SW_PEER_ID: usize = 194;
    /// `mpdu_start.info4`: valid bits, frag number, seq number.
    pub const MPDU_START_INFO4: usize = 196;
    /// `mpdu_start.info5`: key id.
    pub const MPDU_START_INFO5: usize = 200;
    /// `mpdu_start.addr2`.
    pub const MPDU_START_ADDR2: usize = 218;
}

/// `enum ath12k_dp_rx_decap_type` (`RX_MSDU_END_INFO11_DECAP_FORMAT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Decap {
    Raw = 0,
    NativeWifi = 1,
    Ethernet2 = 2,
    Ieee8023 = 3,
}

impl Decap {
    #[must_use]
    pub const fn from_bits(v: u8) -> Self {
        match v & 3 {
            0 => Self::Raw,
            1 => Self::NativeWifi,
            2 => Self::Ethernet2,
            _ => Self::Ieee8023,
        }
    }
}

/// `RX_DESC_DECRYPT_STATUS_CODE_OK`.
pub const DECRYPT_STATUS_OK: u8 = 0;
/// `HAL_ENCRYPT_TYPE_OPEN`.
pub const ENCRYPT_TYPE_OPEN: u8 = 7;

/// What the RX path needs from `hal_rx_desc_wcn7850` (see
/// `ath12k_hal_extract_rx_desc_data_wcn7850`; for single-buffer MSDUs the
/// first and last descriptor are the same).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RxDesc {
    pub msdu_len: u16,
    /// `RX_MSDU_END_INFO5_L3_HDR_PADDING` (11:10).
    pub l3_pad: u8,
    pub decap: u8,
    pub first_msdu: bool,
    pub last_msdu: bool,
    pub to_ds: bool,
    pub from_ds: bool,
    pub sa_valid: bool,
    pub da_valid: bool,
    /// info5 bit 9 (DA is multicast/broadcast).
    pub da_is_mcbc: bool,
    /// info13 bit 2 (what Linux uses as `is_mcbc`).
    pub mcast_bcast: bool,
    pub mesh_ctrl: bool,
    pub fragment: bool,
    pub msdu_done: bool,
    pub fcs_err: bool,
    pub decrypt_err: bool,
    pub tkip_mic_err: bool,
    pub amsdu_err: bool,
    pub overflow_err: bool,
    pub msdu_len_err: bool,
    pub mpdu_len_err: bool,
    pub ip_csum_fail: bool,
    pub l4_csum_fail: bool,
    pub decrypt_status: u8,
    pub encrypt_valid: bool,
    /// `HAL_ENCRYPT_TYPE_*`, [`ENCRYPT_TYPE_OPEN`] when not encrypted.
    pub enc_type: u8,
    pub tid: u8,
    pub sw_peer_id: u16,
    pub peer_metadata: u32,
    pub phy_ppdu_id: u16,
    pub seq_valid: bool,
    pub seq_num: u16,
    pub frag_num: u8,
    pub more_frags: bool,
    pub key_id: u8,
    pub addr2_valid: bool,
    pub addr2: [u8; 6],
}

impl RxDesc {
    /// Parses the descriptor at the start of an RX buffer.
    #[must_use]
    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < RX_DESC_SIZE {
            return None;
        }
        let info5 = u32::from(le16(buf, rx_off::MSDU_END_INFO5)?);
        let info6 = le32(buf, rx_off::MSDU_END_INFO6)?;
        let info10 = le32(buf, rx_off::MSDU_END_INFO10)?;
        let info11 = le32(buf, rx_off::MSDU_END_INFO11)?;
        let info13 = le32(buf, rx_off::MSDU_END_INFO13)?;
        let info14 = le32(buf, rx_off::MSDU_END_INFO14)?;
        let m2 = le32(buf, rx_off::MPDU_START_INFO2)?;
        let m4 = le32(buf, rx_off::MPDU_START_INFO4)?;
        let m5 = le32(buf, rx_off::MPDU_START_INFO5)?;
        let mut addr2 = [0u8; 6];
        addr2.copy_from_slice(buf.get(rx_off::MPDU_START_ADDR2..rx_off::MPDU_START_ADDR2 + 6)?);
        let encrypt_valid = bit(m4, 9);
        Some(Self {
            msdu_len: get(info10, 0, 14) as u16,
            l3_pad: get(info5, 10, 2) as u8,
            decap: get(info11, 8, 2) as u8,
            first_msdu: bit(info5, 12),
            last_msdu: bit(info5, 13),
            to_ds: bit(info5, 2),
            from_ds: bit(info5, 14),
            sa_valid: bit(info5, 7),
            da_valid: bit(info5, 8),
            da_is_mcbc: bit(info5, 9),
            mcast_bcast: bit(info13, 2),
            mesh_ctrl: bit(info11, 22),
            fragment: bit(info6, 31),
            msdu_done: bit(info14, 31),
            fcs_err: bit(info13, 31),
            decrypt_err: bit(info13, 29),
            tkip_mic_err: bit(info13, 28),
            amsdu_err: bit(info13, 12),
            overflow_err: bit(info13, 16),
            msdu_len_err: bit(info13, 17),
            mpdu_len_err: bit(info13, 27),
            ip_csum_fail: bit(info13, 19),
            l4_csum_fail: bit(info13, 18),
            decrypt_status: get(info14, 10, 3) as u8,
            encrypt_valid,
            enc_type: if encrypt_valid { get(m2, 2, 4) as u8 } else { ENCRYPT_TYPE_OPEN },
            tid: get(m2, 15, 4) as u8,
            sw_peer_id: le16(buf, rx_off::MPDU_START_SW_PEER_ID)?,
            peer_metadata: le32(buf, rx_off::MPDU_START_PEER_META)?,
            phy_ppdu_id: le16(buf, rx_off::MPDU_START_PHY_PPDU_ID)?,
            seq_valid: bit(m4, 6),
            seq_num: get(m4, 20, 12) as u16,
            frag_num: get(m4, 10, 4) as u8,
            more_frags: bit(m4, 14),
            key_id: get(m5, 0, 8) as u8,
            addr2_valid: bit(m4, 3),
            addr2,
        })
    }

    /// Any of the MPDU error bits Linux folds into `err_bitmap`.
    #[must_use]
    pub const fn has_error(&self) -> bool {
        self.fcs_err
            || self.decrypt_err
            || self.tkip_mic_err
            || self.amsdu_err
            || self.overflow_err
            || self.msdu_len_err
            || self.mpdu_len_err
    }

    /// Decrypted by hardware (`decrypt_status_code == OK`).
    #[must_use]
    pub const fn is_decrypted(&self) -> bool {
        self.decrypt_status == DECRYPT_STATUS_OK
    }
}

/// One received MSDU inside its buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RxMsdu {
    pub desc: RxDesc,
    /// Byte range of the decapped MSDU in the buffer.
    pub payload: Range<usize>,
}

/// Locates the MSDU of a single-buffer frame (`ath12k_wifi7_dp_rx_process_msdu`):
/// requires `msdu_done`, then payload = `[400 + l3_pad, + msdu_len)`. Frames
/// with error bits are returned as well; the caller decides (Linux drops
/// FCS/MIC-error frames before delivery).
pub fn rx_msdu(buf: &[u8]) -> Result<RxMsdu, DpError> {
    let desc = RxDesc::parse(buf).ok_or(DpError::Truncated)?;
    if !desc.msdu_done {
        return Err(DpError::MsduNotDone);
    }
    let len = usize::from(desc.msdu_len);
    if len + RX_DESC_SIZE > RX_BUFFER_SIZE {
        return Err(DpError::BadLength);
    }
    let start = RX_DESC_SIZE + usize::from(desc.l3_pad);
    let end = start + len;
    if end > buf.len() {
        return Err(DpError::Truncated);
    }
    Ok(RxMsdu { desc, payload: start..end })
}

const LLC_SNAP: [u8; 6] = [0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00];
const LLC_BRIDGE_TUNNEL: [u8; 6] = [0xaa, 0xaa, 0x03, 0x00, 0x00, 0xf8];

fn strip_snap(after_hdr: &[u8]) -> Option<(&[u8], &[u8])> {
    let llc = after_hdr.get(..6)?;
    if llc != LLC_SNAP && llc != LLC_BRIDGE_TUNNEL {
        return None;
    }
    Some((after_hdr.get(6..8)?, after_hdr.get(8..)?))
}

/// 802.11 header length of a data frame (`ieee80211_hdrlen`).
fn wifi_hdr_len(fc0: u8, fc1: u8) -> usize {
    let mut len = 24;
    if fc1 & 0x03 == 0x03 {
        len += 6; // addr4
    }
    let is_qos = fc0 & 0x0c == 0x08 && fc0 & 0x80 != 0;
    if is_qos {
        len += 2;
        if fc1 & 0x80 != 0 {
            len += 4; // HT control
        }
    }
    len
}

/// Converts a decapped MSDU into an Ethernet II (DIX) frame in `out`
/// (cleared first). Ethernet2 is copied; 802.3+SNAP loses the length and
/// LLC; native wifi takes DA/SA from the 802.11 addresses by ToDS/FromDS and
/// the EtherType from LLC/SNAP. Raw is not supported.
pub fn to_ethernet(decap: Decap, msdu: &[u8], out: &mut Vec<u8>) -> Result<(), DpError> {
    out.clear();
    match decap {
        Decap::Ethernet2 => {
            if msdu.len() < 14 {
                return Err(DpError::Truncated);
            }
            out.extend_from_slice(msdu);
        }
        Decap::Ieee8023 => {
            let addrs = msdu.get(..12).ok_or(DpError::Truncated)?;
            let rest = msdu.get(14..).ok_or(DpError::Truncated)?;
            let (ethertype, payload) = strip_snap(rest).ok_or(DpError::Unsupported)?;
            out.extend_from_slice(addrs);
            out.extend_from_slice(ethertype);
            out.extend_from_slice(payload);
        }
        Decap::NativeWifi => {
            let fc0 = *msdu.first().ok_or(DpError::Truncated)?;
            let fc1 = *msdu.get(1).ok_or(DpError::Truncated)?;
            let hdr_len = wifi_hdr_len(fc0, fc1);
            let hdr = msdu.get(..hdr_len).ok_or(DpError::Truncated)?;
            let to_ds = fc1 & 0x01 != 0;
            let from_ds = fc1 & 0x02 != 0;
            let a1 = &hdr[4..10];
            let a2 = &hdr[10..16];
            let a3 = &hdr[16..22];
            let da = if to_ds { a3 } else { a1 };
            let sa = match (to_ds, from_ds) {
                (_, false) => a2,
                (false, true) => a3,
                (true, true) => hdr.get(24..30).ok_or(DpError::Truncated)?,
            };
            let rest = msdu.get(hdr_len..).ok_or(DpError::Truncated)?;
            let (ethertype, payload) = strip_snap(rest).ok_or(DpError::Unsupported)?;
            out.extend_from_slice(da);
            out.extend_from_slice(sa);
            out.extend_from_slice(ethertype);
            out.extend_from_slice(payload);
        }
        Decap::Raw => return Err(DpError::Unsupported),
    }
    Ok(())
}

/// Builds the native-wifi TX frame for a station (fallback when the
/// firmware lacks ETH offload): data frame, ToDS, addr1 = BSSID, addr2 = SA,
/// addr3 = DA, no QoS control, then LLC/SNAP and the payload. `protected`
/// sets the Protected bit (HW crypto with an installed key; uncertain
/// whether the firmware needs it in nwifi mode — mac80211 sets it).
pub fn ethernet_to_nwifi(eth: &[u8], bssid: [u8; 6], protected: bool, out: &mut Vec<u8>) -> Result<(), DpError> {
    let da = eth.get(0..6).ok_or(DpError::Truncated)?;
    let sa = eth.get(6..12).ok_or(DpError::Truncated)?;
    let ethertype = eth.get(12..14).ok_or(DpError::Truncated)?;
    let payload = eth.get(14..).ok_or(DpError::Truncated)?;
    out.clear();
    out.extend_from_slice(&[0x08, 0x01 | if protected { 0x40 } else { 0 }, 0, 0]);
    out.extend_from_slice(&bssid);
    out.extend_from_slice(sa);
    out.extend_from_slice(da);
    out.extend_from_slice(&[0, 0]); // sequence control: filled by firmware
    out.extend_from_slice(&LLC_SNAP);
    out.extend_from_slice(ethertype);
    out.extend_from_slice(payload);
    Ok(())
}

// ─────────────────────────── REO queue descriptors ───────────────────────────

/// Non-QoS TID (`HAL_DESC_REO_NON_QOS_TID`).
pub const NON_QOS_TID: u8 = 16;
/// `sizeof(struct hal_rx_reo_queue)`.
pub const REO_QDESC_SIZE: usize = 128;
/// `sizeof(struct hal_rx_reo_queue_ext)`.
pub const REO_QDESC_EXT_SIZE: usize = 128;
/// Alignment of a REO queue descriptor (`HAL_LINK_DESC_ALIGN`).
pub const REO_QDESC_ALIGN: usize = 128;

/// Bytes to allocate for the queue of `tid` when the BA window stays
/// <= 256: TID 16 has no extension descriptors; the others get the three
/// extension descriptors `ath12k_wifi7_hal_reo_qdesc_setup` always writes.
/// (Linux allocates the 1024-window size for QoS TIDs, 128 + 10*128 + 1k
/// desc, so that ADDBA never needs a new allocation.)
#[must_use]
pub const fn reo_qdesc_alloc_size(tid: u8) -> usize {
    if tid == NON_QOS_TID { REO_QDESC_SIZE } else { REO_QDESC_SIZE + 3 * REO_QDESC_EXT_SIZE }
}

const fn tid_to_ac(tid: u8) -> u32 {
    match tid {
        0 | 3 => 0, // BE
        1 | 2 => 1, // BK
        4 | 5 => 2, // VI
        _ => 3,     // VO
    }
}

/// Writes a REO queue descriptor (`ath12k_wifi7_hal_reo_qdesc_setup`) into
/// `out` (zeroes the used part first) and returns the bytes used.
/// `ba_window` <= 256; `ssn` <= 0xfff; `pn_check_48` = WPA PN check.
/// Header word: owner REO (4) in 3:0, type 8 (queue) / 9 (ext) in 7:4,
/// debug magic in 31:8. info0: valid 0, link desc counter 2:1 = 1, AC
/// 6:5, retry 8 (window 1), BA window - 1 in 20:11, PN check 21, PN size
/// 26:25, ignore AMPDU 27. info1: SSN 12:1.
pub fn reo_qdesc_encode(out: &mut [u8], tid: u8, ba_window: u32, ssn: u16, pn_check_48: bool) -> Result<usize, DpError> {
    if tid > NON_QOS_TID || ba_window > 256 || ssn > 0xfff {
        return Err(DpError::OutOfRange);
    }
    let size = reo_qdesc_alloc_size(tid);
    let region = out.get_mut(..size).ok_or(DpError::Truncated)?;
    region.fill(0);
    let hdr = |buf_type: u32, magic: u32| put(4, 0, 4) | put(buf_type, 4, 4) | put(magic, 8, 24);

    let mut ba = ba_window.max(1);
    if ba == 1 && tid != NON_QOS_TID {
        ba = 2;
    }
    let mut info0 = put(1, 0, 1) | put(1, 1, 2) | put(tid_to_ac(tid), 5, 2);
    if ba == 1 {
        info0 |= 1 << 8;
    }
    info0 |= put(ba - 1, 11, 10);
    if pn_check_48 {
        info0 |= (1 << 21) | put(1, 25, 2);
    }
    info0 |= 1 << 27;
    let words = [hdr(8, 0x00DD_BEEF), put(u32::from(tid), 0, 16), info0, put(u32::from(ssn), 1, 12)];
    for (chunk, w) in region.chunks_exact_mut(4).zip(words.iter()) {
        chunk.copy_from_slice(&w.to_le_bytes());
    }
    if tid != NON_QOS_TID {
        for (i, magic) in [0x00AD_BEEFu32, 0x00BD_BEEF, 0x00CD_BEEF].iter().enumerate() {
            let at = REO_QDESC_SIZE + i * REO_QDESC_EXT_SIZE;
            if let Some(slot) = region.get_mut(at..at + 4) {
                slot.copy_from_slice(&hdr(9, *magic).to_le_bytes());
            }
        }
    }
    Ok(size)
}

// ─────────────────────────────────── HTT ───────────────────────────────────

/// `enum htt_h2t_msg_type`.
pub const HTT_H2T_VERSION_REQ: u8 = 0x00;
pub const HTT_H2T_SRING_SETUP: u8 = 0x0b;
pub const HTT_H2T_RX_RING_SELECTION_CFG: u8 = 0x0c;
pub const HTT_H2T_PPDU_STATS_CFG: u8 = 0x11;
pub const HTT_H2T_VDEV_TXRX_STATS_CFG: u8 = 0x1a;

/// `enum htt_t2h_msg_type`.
pub const HTT_T2H_VERSION_CONF: u8 = 0x00;
pub const HTT_T2H_PEER_MAP: u8 = 0x03;
pub const HTT_T2H_PEER_UNMAP: u8 = 0x04;
pub const HTT_T2H_RX_ADDBA: u8 = 0x05;
pub const HTT_T2H_PPDU_STATS_IND: u8 = 0x1d;
pub const HTT_T2H_EXT_STATS_CONF: u8 = 0x1c;
pub const HTT_T2H_PEER_MAP2: u8 = 0x1e;
pub const HTT_T2H_PEER_UNMAP2: u8 = 0x1f;
pub const HTT_T2H_PEER_MAP3: u8 = 0x2b;

/// Major version the host requires in VERSION_CONF.
pub const HTT_TARGET_VERSION_MAJOR: u8 = 3;
/// `HTT_TAG_TCL_METADATA_VERSION`.
pub const HTT_TAG_TCL_METADATA_VERSION: u8 = 5;
/// `HTT_OPTION_TCL_METADATA_VER_V2` (V1 only in factory test mode).
pub const HTT_TCL_METADATA_VER_V2: u8 = 2;

/// HTT VERSION_REQ (`ath12k_dp_tx_htt_h2t_ver_req_msg`): word 0 = msg type
/// 0; word 1 = option TLV tag 5 (7:0), len 4 (15:8), value 2 (31:16). This
/// is the HTT payload; the HTC header is added by `htc`.
#[must_use]
pub fn htt_version_req() -> [u8; 8] {
    to_bytes(&[
        put(u32::from(HTT_H2T_VERSION_REQ), 0, 8),
        put(u32::from(HTT_TAG_TCL_METADATA_VERSION), 0, 8)
            | put(4, 8, 8)
            | put(u32::from(HTT_TCL_METADATA_VER_V2), 16, 16),
    ])
}

/// `struct htt_srng_setup_cmd` (52 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HttSrngSetup {
    pub pdev_id: u8,
    pub ring_id: u8,
    pub ring_type: u8,
    pub ring_base: u64,
    /// Ring size in 32-bit words (entries * entry words).
    pub ring_size_words: u16,
    pub entry_size_words: u8,
    /// Set for SW->HW rings.
    pub loop_cnt_dis: bool,
    pub hp_addr: u64,
    pub tp_addr: u64,
    pub msi_addr: u64,
    pub msi_data: u32,
    /// Batch threshold in words (entries * entry words).
    pub intr_batch_words: u16,
    pub intr_timer_us: u32,
    pub low_threshold: u16,
}

impl HttSrngSetup {
    /// info0: msg 7:0, pdev 15:8, ring id 23:16, ring type 31:24; info1:
    /// ring size 15:0, entry size 23:16, loop count disable 25; intr_info:
    /// batch 14:0, timer (µs/8) 31:16; info2: low threshold 15:0.
    #[must_use]
    pub fn encode(&self) -> [u8; 52] {
        to_bytes(&[
            put(u32::from(HTT_H2T_SRING_SETUP), 0, 8)
                | put(u32::from(self.pdev_id), 8, 8)
                | put(u32::from(self.ring_id), 16, 8)
                | put(u32::from(self.ring_type), 24, 8),
            self.ring_base as u32,
            (self.ring_base >> 32) as u32,
            put(u32::from(self.ring_size_words), 0, 16)
                | put(u32::from(self.entry_size_words), 16, 8)
                | put(self.loop_cnt_dis as u32, 25, 1),
            self.hp_addr as u32,
            (self.hp_addr >> 32) as u32,
            self.tp_addr as u32,
            (self.tp_addr >> 32) as u32,
            self.msi_addr as u32,
            (self.msi_addr >> 32) as u32,
            self.msi_data,
            put(u32::from(self.intr_batch_words), 0, 15) | put(self.intr_timer_us >> 3, 16, 16),
            put(u32::from(self.low_threshold), 0, 16),
        ])
    }
}

/// HTT SRING_SETUP for an LMAC ring of [`WCN7850_DP_RINGS`]
/// (`ath12k_dp_tx_htt_srng_setup`). `entries` is what was allocated; HP/TP
/// addresses from [`lmac_hp_tp_addrs`]; MSI 0/0 if the ring has no
/// interrupt (none of the WCN7850 LMAC rings is in an MSI group).
pub fn htt_srng_setup_for(
    ring: &DpRing,
    entries: u32,
    ring_base: u64,
    hp_addr: u64,
    tp_addr: u64,
    msi_addr: u64,
    msi_data: u32,
) -> Result<HttSrngSetup, DpError> {
    let RingSetup::Htt { ring_id, ring_type, pdev_id } = ring.setup else {
        return Err(DpError::Unsupported);
    };
    let entry_words = u32::from(ring.entry_size / 4);
    let size_words = entries.checked_mul(entry_words).ok_or(DpError::OutOfRange)?;
    let ring_size_words = u16::try_from(size_words).map_err(|_| DpError::OutOfRange)?;
    let batch = u32::from(ring.intr_batch) * entry_words;
    let low = if ring.low_thresh_intr { entries >> 3 } else { 0 };
    Ok(HttSrngSetup {
        pdev_id,
        ring_id,
        ring_type: ring_type as u8,
        ring_base,
        ring_size_words,
        entry_size_words: entry_words as u8,
        loop_cnt_dis: ring_type == HttRingType::SwToHw,
        hp_addr,
        tp_addr,
        msi_addr,
        msi_data,
        intr_batch_words: u16::try_from(batch).map_err(|_| DpError::OutOfRange)?,
        intr_timer_us: u32::from(ring.intr_timer_us),
        low_threshold: u16::try_from(low).map_err(|_| DpError::OutOfRange)?,
    })
}

/// `HTT_RX_TLV_FLAGS_RXDMA_RING`: MPDU_START | RX_PACKET | MSDU_END.
pub const HTT_RX_TLV_FLAGS_RXDMA_RING: u32 = (1 << 0) | (1 << 2) | (1 << 3);
/// `HTT_RX_FP_CTRL_PKT_FILTER_TLV_FLAGS2_BAR`.
pub const HTT_RX_FP_CTRL_BAR: u32 = 1 << 24;
/// `HTT_RX_FP_DATA_PKT_FILTER_TLV_FLASG3_{MCAST,UCAST,NULL_DATA}`.
pub const HTT_RX_FP_DATA_MCAST: u32 = 1 << 18;
pub const HTT_RX_FP_DATA_UCAST: u32 = 1 << 21;
pub const HTT_RX_FP_DATA_NULL: u32 = 1 << 24;

/// `struct htt_rx_ring_selection_cfg_cmd` (68 bytes), without the compact
/// word masks (unused on WCN7850).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HttRxRingSelection {
    pub pdev_id: u8,
    pub ring_id: u8,
    pub offset_valid: bool,
    /// `EN_RXMON` (28): Linux sets it whenever `rxmon_disable` is false.
    pub rx_mon_enable: bool,
    pub buf_size: u16,
    pub pkt_filter: [u32; 4],
    pub tlv_filter: u32,
    pub rx_packet_offset: u16,
    pub rx_header_offset: u16,
    pub rx_mpdu_end_offset: u16,
    pub rx_mpdu_start_offset: u16,
    pub rx_msdu_end_offset: u16,
    pub rx_msdu_start_offset: u16,
    pub rx_attn_offset: u16,
}

impl HttRxRingSelection {
    /// info0: msg 7:0, pdev 15:8, ring 23:16, offset valid 26, rxmon 28;
    /// info1: buf size 15:0; flags0..3; tlv filter; offsets as
    /// (packet | header << 16), (mpdu_end | mpdu_start << 16),
    /// (msdu_end | msdu_start << 16), attention; info2, reserved x2, masks
    /// x2, info3 = 0.
    #[must_use]
    pub fn encode(&self) -> [u8; 68] {
        let off = |lo: u16, hi: u16| if self.offset_valid { u32::from(lo) | (u32::from(hi) << 16) } else { 0 };
        to_bytes(&[
            put(u32::from(HTT_H2T_RX_RING_SELECTION_CFG), 0, 8)
                | put(u32::from(self.pdev_id), 8, 8)
                | put(u32::from(self.ring_id), 16, 8)
                | put(self.offset_valid as u32, 26, 1)
                | put(self.rx_mon_enable as u32, 28, 1),
            u32::from(self.buf_size),
            self.pkt_filter[0],
            self.pkt_filter[1],
            self.pkt_filter[2],
            self.pkt_filter[3],
            self.tlv_filter,
            off(self.rx_packet_offset, self.rx_header_offset),
            off(self.rx_mpdu_end_offset, self.rx_mpdu_start_offset),
            off(self.rx_msdu_end_offset, self.rx_msdu_start_offset),
            off(self.rx_attn_offset, 0),
            0,
            0,
            0,
            0,
            0,
            0,
        ])
    }
}

/// RX ring selection of `ath12k_dp_rxdma_ring_sel_config_wcn7850`, sent for
/// each mac buf ring (161, 169): data unicast/multicast/null + BAR
/// (filter-pass), TLVs MPDU_START | RX_PACKET | MSDU_END, buffer 2048,
/// payload at 400, header TLV at 272, mpdu_start at 144, msdu_end at 0.
pub fn htt_rx_ring_selection_wcn7850(ring: &DpRing) -> Result<HttRxRingSelection, DpError> {
    let RingSetup::Htt { ring_id, pdev_id, .. } = ring.setup else {
        return Err(DpError::Unsupported);
    };
    if ring.kind != RingKind::RxdmaBuf || ring.ring_num != 1 {
        return Err(DpError::Unsupported);
    }
    Ok(HttRxRingSelection {
        pdev_id,
        ring_id,
        offset_valid: true,
        rx_mon_enable: true,
        buf_size: RX_BUFFER_SIZE as u16, // DP_RXDMA_REFILL_RING_SIZE (2048) in Linux
        pkt_filter: [0, 0, HTT_RX_FP_CTRL_BAR, HTT_RX_FP_DATA_MCAST | HTT_RX_FP_DATA_UCAST | HTT_RX_FP_DATA_NULL],
        tlv_filter: HTT_RX_TLV_FLAGS_RXDMA_RING,
        rx_packet_offset: RX_DESC_SIZE as u16,
        rx_header_offset: RX_PKT_HDR_TLV_OFFSET as u16,
        rx_mpdu_end_offset: 0,
        rx_mpdu_start_offset: RX_MPDU_START_TAG_OFFSET as u16,
        rx_msdu_end_offset: RX_MSDU_END_TAG_OFFSET as u16,
        rx_msdu_start_offset: 0,
        rx_attn_offset: 0,
    })
}

/// A peer map event (PEER_MAP, PEER_MAP2 or PEER_MAP3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerMap {
    pub msg_type: u8,
    pub vdev_id: u8,
    pub peer_id: u16,
    pub mac: [u8; 6],
    /// AST index used as TCL `search_index` (0 for PEER_MAP v1).
    pub hw_peer_id: u16,
    /// AST hash used as TCL `cache_set_num` (0 for PEER_MAP v1).
    pub ast_hash: u16,
}

/// Target-to-host HTT messages the station data path needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttT2h {
    VersionConf { major: u8, minor: u8 },
    PeerMap(PeerMap),
    PeerUnmap { vdev_id: u8, peer_id: u16, mac: Option<[u8; 6]> },
    /// Anything else (PPDU stats, ext stats, MLO...): may be ignored.
    Other { msg_type: u8 },
}

fn mac_from(l32: u32, h16: u32) -> [u8; 6] {
    let l = l32.to_le_bytes();
    let h = (h16 as u16).to_le_bytes();
    [l[0], l[1], l[2], l[3], h[0], h[1]]
}

/// Parses an HTT T2H message (HTC header already removed)
/// (`ath12k_dp_htt_htc_t2h_msg_handler`). WCN7850 configures
/// `peer_map_unmap_version = 1`; all three map formats are accepted.
pub fn parse_htt_t2h(msg: &[u8]) -> Result<HttT2h, DpError> {
    let w0 = le32(msg, 0).ok_or(DpError::Truncated)?;
    let msg_type = get(w0, 0, 8) as u8;
    let vdev_id = get(w0, 8, 8) as u8;
    let peer_id = get(w0, 16, 16) as u16;
    Ok(match msg_type {
        HTT_T2H_VERSION_CONF => HttT2h::VersionConf { minor: get(w0, 8, 8) as u8, major: get(w0, 16, 8) as u8 },
        HTT_T2H_PEER_MAP | HTT_T2H_PEER_MAP2 | HTT_T2H_PEER_MAP3 => {
            let l32 = le32(msg, 4).ok_or(DpError::Truncated)?;
            let info1 = le32(msg, 8).ok_or(DpError::Truncated)?;
            let mut map = PeerMap { msg_type, vdev_id, peer_id, mac: mac_from(l32, get(info1, 0, 16)), ..PeerMap::default() };
            if msg_type == HTT_T2H_PEER_MAP2 {
                let info2 = le32(msg, 12).ok_or(DpError::Truncated)?;
                map.hw_peer_id = get(info1, 16, 16) as u16;
                map.ast_hash = get(info2, 0, 16) as u16;
            } else if msg_type == HTT_T2H_PEER_MAP3 {
                let info2 = le32(msg, 12).ok_or(DpError::Truncated)?;
                map.hw_peer_id = get(info2, 0, 16) as u16;
                map.ast_hash = get(info2, 16, 16) as u16;
            }
            HttT2h::PeerMap(map)
        }
        HTT_T2H_PEER_UNMAP | HTT_T2H_PEER_UNMAP2 => {
            let mac = match (le32(msg, 4), le32(msg, 8)) {
                (Some(l32), Some(info1)) => Some(mac_from(l32, get(info1, 0, 16))),
                _ => None,
            };
            HttT2h::PeerUnmap { vdev_id, peer_id, mac }
        }
        other => HttT2h::Other { msg_type: other },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words_of(bytes: &[u8]) -> Vec<u32> {
        bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
    }

    fn bytes_of(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn ring_table_matches_ring_ids_and_sizes() {
        for r in &WCN7850_DP_RINGS {
            assert_eq!(wcn7850_ring_id(r.kind, r.ring_num, r.mac_id), Some(r.hw_ring_id), "{}", r.name);
            assert_eq!(entry_size(r.kind), Some(r.entry_size), "{}", r.name);
            assert!(r.small_entries <= r.entries, "{}", r.name);
            let is_lmac = r.hw_ring_id >= LMAC_RING_ID_BASE;
            assert_eq!(is_lmac, matches!(r.setup, RingSetup::Htt { .. }), "{}", r.name);
        }
        // rx_mac_buf_ring[1]: RXDMA_BUF ring 1 on mac 1 = 160 + 1 + 8.
        assert_eq!(wcn7850_ring_id(RingKind::RxdmaBuf, 1, 1), Some(169));
        assert_eq!(wcn7850_ring_id(RingKind::TclData, 5, 0), None);
        // 18560 rounded up to a power of two.
        assert_eq!(LINUX_LINK_DESC_COUNT, 32768);
        assert_eq!(link_desc_cookie(32768, 2), ((32768 + 0x4000) << 3) | 2);
        // TCL ring 0 completes on WBM2SW0 with SW0_BM.
        assert_eq!(TCL_RING_MAP[0], (0, 5));
    }

    #[test]
    fn lmac_pointer_addresses() {
        let refill = wcn7850_ring("rx_refill").unwrap();
        // Source ring: HP = wrp[160 - 160], TP = rdp[160].
        assert_eq!(lmac_hp_tp_addrs(refill, 0x8000_0000, 0x8000_1000), Some((0x8000_1000, 0x8000_0280)));
        let err = wcn7850_ring("rxdma_err_dst").unwrap();
        // Destination ring: HP = rdp[186], TP = wrp[26].
        assert_eq!(
            lmac_hp_tp_addrs(err, 0x8000_0000, 0x8000_1000),
            Some((0x8000_0000 + 4 * 186, 0x8000_1000 + 4 * 26))
        );
        assert_eq!(lmac_hp_tp_addrs(wcn7850_ring("tcl_data0").unwrap(), 0, 0), None);
    }

    #[test]
    fn tcl_data_cmd_for_1514_byte_frame() {
        let ctx = StaTxContext {
            bank_id: 3,
            tcl_metadata: vdev_tcl_metadata(1, 0), // 1 | 1 << 3 = 0x0009
            vdev_id: 1,
            pmac_id: 0,
            ast_idx: 0x2a,
            ast_hash: 0x15, // only 4 bits used -> 5
        };
        assert_eq!(ctx.tcl_metadata, 0x0009);
        let cmd = TclDataCmd::new(&ctx, 0, 0x1_2345_6780, 1514, cc_cookie(0, 7), 0).unwrap();
        let bytes = cmd.encode();
        // w0 addr lo; w1 = addr hi 0x01 | rbm 5 << 8 | cookie 7 << 12;
        // w2 = bank 3 << 2; w3 = metadata << 16; w4 = len 1514 (0x5ea);
        // w5 = tid overwrite | vdev 1 << 24; w6 = index 0x2a | hash 5 << 20.
        assert_eq!(
            words_of(&bytes),
            [0x2345_6780, 0x0000_7501, 0x0000_000c, 0x0009_0000, 0x0000_05ea, 0x0100_0001, 0x0050_002a, 0]
        );
        assert_eq!(TclDataCmd::decode(&bytes), Some(cmd));
        assert_eq!(TclDataCmd::new(&ctx, 3, 0, 10, 0, 0), Err(DpError::OutOfRange));
        assert_eq!(TclDataCmd::new(&ctx, 0, 1 << 40, 10, 0, 0), Err(DpError::OutOfRange));
        assert_eq!(TclDataCmd::decode(&bytes[..31]), None);
    }

    #[test]
    fn bank_config_and_cc_registers() {
        // encap 2 << 1 | index lookup 9 | AddrY 11 | vdev id check 14.
        assert_eq!(TxBankConfig::station(EncapType::Ethernet).value(), 0x4a04);
        assert_eq!(TxBankConfig::station(EncapType::NativeWifi).value(), 0x4a02);
        assert_eq!(tcl_bank_register(3), 0x00a4_4098);
        assert_eq!(REO1_SW_COOKIE_CFG1_VALUE, 0x001d_1310);
        assert_eq!(WBM_SW_COOKIE_CFG1_VALUE, 0x0005_1310);
        assert_eq!(WBM_SW_COOKIE_CONVERT_SET, 0x13a);
        assert_eq!(cc_cookie(3, 7), 0x607);
        assert_eq!(cc_split(0x607), (3, 7));
        assert_eq!(ppt_entry(0x1_2345_6000), 0x0012_3456);
        assert_eq!(rx_refill_entry(0x1000, 5), [0x00, 0x10, 0, 0, 0x00, 0x56, 0x00, 0x00]);
        assert_eq!(idle_link_entry(0x2_0000_0080, 9), [0x80, 0, 0, 0, 0x02, 0x91, 0x00, 0x00]);
    }

    #[test]
    fn wbm_tx_completion_decode() {
        // TQM release, CC done: va 0xffff8000_deadbee0; info0 = rbm 5 << 9 |
        // cookie lo 7 << 18 | cc_done 30; info1 = tx count 1 << 24 | 0x123;
        // info2 = rssi 0x2d | first | last; info3 = peer 5 | loop 1 << 28.
        let raw = bytes_of(&[0xdead_bee0, 0xffff_8000, 0x401c_0a00, 0x0100_0123, 0x0000_032d, 0, 0, 0x1000_0005]);
        let c = TxCompletion::decode(&raw).unwrap();
        assert!(c.cc_done && c.acked());
        assert_eq!(c.buf_va, 0xffff_8000_dead_bee0);
        assert_eq!(c.release_source, REL_SRC_TQM);
        assert_eq!(c.rbm, RBM_SW0);
        assert_eq!(c.cookie(), 7);
        assert_eq!((c.transmit_count, c.ack_rssi, c.tqm_status_number), (1, 0x2d, 0x123));
        assert!(c.first_msdu && c.last_msdu);
        assert_eq!((c.peer_id, c.tid, c.looping_count), (5, 0, 1));

        // FW release (HTT status DROP), no CC: cookie in word 1 bits 31:12.
        let raw = bytes_of(&[0x2345_6780, 0x1234_5501, 0x0000_2003, 0, 0x5a00_0000, 0, 0, 0]);
        let c = TxCompletion::decode(&raw).unwrap();
        assert!(!c.cc_done && !c.acked());
        assert_eq!((c.release_source, c.status), (REL_SRC_FW, HTT_TX_STATUS_DROP));
        assert_eq!(c.cookie(), 0x12345);
        assert_eq!(c.ack_rssi, 0x5a);
        assert_eq!(TxCompletion::decode(&raw[..31]), None);
    }

    #[test]
    fn reo_dest_decode() {
        let raw = bytes_of(&[
            0x89ab_c000,
            0x0020_3601, // addr hi 1, rbm 6 (SW1), cookie 0x203
            0x3800_0001, // msdu_count 1, qos valid, tid 3
            0x0000_4007, // V1A: peer 7, vdev 1
            0x4100_2f53, // first, last, len 1514 << 3, from_ds, decap 2
            0x1122_3340,
            0xffff_8000,
            0x2010_0002, // push routing, ring id 1, looping 2
        ]);
        let d = ReoDest::decode(&raw).unwrap();
        assert_eq!(d.buf, BufferAddr { paddr: 0x1_89ab_c000, rbm: RBM_SW1, cookie: 0x203 });
        assert_eq!((d.msdu_count, d.tid, d.qos_valid), (1, 3, true));
        assert_eq!(d.peer_id(PeerMetadataVersion::V1A), 7);
        assert_eq!(d.peer_id(PeerMetadataVersion::V0), 0x4007);
        assert!(d.first_msdu && d.last_msdu && !d.continuation && d.from_ds && !d.to_ds);
        assert_eq!(d.msdu_len, 1514);
        assert_eq!(Decap::from_bits(d.decap), Decap::Ethernet2);
        assert_eq!(d.buf_va, 0xffff_8000_1122_3340);
        assert!(d.is_routed());
        assert_eq!((d.buffer_type, d.error_code, d.ring_id, d.looping_count), (0, 0, 1, 2));
        assert_eq!(ReoDest::decode(&raw[..16]), None);
    }

    #[test]
    fn wbm_rx_release_decode() {
        // REO error release, no CC: rbm SW3, cookie 0x55; reo push 0,
        // error 0 (queue desc addr zero) at 25:24 / 30:26; first+last.
        let raw = bytes_of(&[0x1000, (0x55 << 12) | (8 << 8), u32::from(REL_SRC_REO), 0, 0x4007, 0x3, 0, 0]);
        let r = WbmRxRelease::decode(&raw).unwrap();
        assert!(!r.cc_done);
        assert_eq!((r.cookie, r.rbm, r.release_source), (0x55, RX_ERR_RBM, REL_SRC_REO));
        assert_eq!((r.push_reason, r.error_code), (REO_PUSH_ERROR, REO_ERR_QUEUE_DESC_ADDR_ZERO));
        assert!(r.first_msdu && r.last_msdu);
        assert_eq!(r.peer_metadata, 0x4007);
    }

    fn synthetic_rx_buffer() -> Vec<u8> {
        let mut b = alloc::vec![0u8; 512];
        fn put16(b: &mut [u8], at: usize, v: u16) {
            b[at..at + 2].copy_from_slice(&v.to_le_bytes());
        }
        fn put32(b: &mut [u8], at: usize, v: u32) {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        // info5: l3 pad 2 (11:10), first 12, last 13, from_ds 14.
        put16(&mut b, rx_off::MSDU_END_INFO5, 0x7800);
        put32(&mut b, rx_off::MSDU_END_INFO10, 98); // msdu length
        put32(&mut b, rx_off::MSDU_END_INFO11, 2 << 8); // decap ethernet
        put32(&mut b, rx_off::MSDU_END_INFO14, 1 << 31); // msdu_done, decrypt OK
        put32(&mut b, rx_off::MPDU_START_INFO2, (5 << 15) | (6 << 2)); // tid 5, CCMP-128
        put16(&mut b, rx_off::MPDU_START_SW_PEER_ID, 7);
        // info4: addr2 valid 3, encrypt valid 9, seq 100 << 20.
        put32(&mut b, rx_off::MPDU_START_INFO4, (1 << 3) | (1 << 9) | (100 << 20));
        b[rx_off::MPDU_START_ADDR2..rx_off::MPDU_START_ADDR2 + 6].copy_from_slice(&[2, 0, 0, 0, 0, 0xaa]);
        for (i, x) in b[402..500].iter_mut().enumerate() {
            *x = i as u8;
        }
        b
    }

    #[test]
    fn rx_desc_field_extraction() {
        let buf = synthetic_rx_buffer();
        let m = rx_msdu(&buf).unwrap();
        assert_eq!(m.payload, 402..500); // 400 + l3 pad 2, length 98
        let d = m.desc;
        assert_eq!((d.msdu_len, d.l3_pad, Decap::from_bits(d.decap)), (98, 2, Decap::Ethernet2));
        assert!(d.first_msdu && d.last_msdu && d.from_ds && !d.to_ds && d.msdu_done);
        assert!(!d.has_error() && d.is_decrypted() && !d.mcast_bcast && !d.fragment);
        assert_eq!((d.tid, d.sw_peer_id, d.enc_type, d.seq_num), (5, 7, 6, 100));
        assert!(d.addr2_valid && d.encrypt_valid);
        assert_eq!(d.addr2, [2, 0, 0, 0, 0, 0xaa]);
        assert_eq!(buf[m.payload.start], 0);

        let mut not_done = buf.clone();
        not_done[rx_off::MSDU_END_INFO14 + 3] = 0;
        assert_eq!(rx_msdu(&not_done), Err(DpError::MsduNotDone));
        let mut fcs = buf.clone();
        fcs[rx_off::MSDU_END_INFO13 + 3] = 0x80;
        assert!(rx_msdu(&fcs).unwrap().desc.fcs_err);
        let mut long = buf.clone();
        long[rx_off::MSDU_END_INFO10..rx_off::MSDU_END_INFO10 + 2].copy_from_slice(&1700u16.to_le_bytes());
        assert_eq!(rx_msdu(&long), Err(DpError::BadLength));
        assert_eq!(rx_msdu(&buf[..450]), Err(DpError::Truncated));
        assert_eq!(rx_msdu(&buf[..100]), Err(DpError::Truncated));
    }

    #[test]
    fn decap_conversions() {
        let mut eth = alloc::vec![0xff; 6];
        eth.extend_from_slice(&[2, 0, 0, 0, 0, 1, 0x08, 0x00, 1, 2, 3]);
        let bssid = [0x10, 0x11, 0x12, 0x13, 0x14, 0x15];
        let mut nwifi = Vec::new();
        ethernet_to_nwifi(&eth, bssid, false, &mut nwifi).unwrap();
        assert_eq!(nwifi.len(), 24 + 8 + 3);
        assert_eq!(&nwifi[..2], &[0x08, 0x01]);
        assert_eq!(&nwifi[4..10], &bssid);
        assert_eq!(&nwifi[10..16], &eth[6..12]);
        assert_eq!(&nwifi[16..22], &eth[0..6]);
        assert_eq!(&nwifi[24..32], &[0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00]);

        // Received from the AP: FromDS, addr1 = DA, addr2 = BSSID, addr3 = SA.
        let me = [2, 0, 0, 0, 0, 1];
        let sa = [0x30, 1, 2, 3, 4, 5];
        let mut rx = alloc::vec![0x08, 0x02, 0, 0];
        rx.extend_from_slice(&me);
        rx.extend_from_slice(&bssid);
        rx.extend_from_slice(&sa);
        rx.extend_from_slice(&[0, 0, 0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x06, 9, 9]);
        let mut out = Vec::new();
        to_ethernet(Decap::NativeWifi, &rx, &mut out).unwrap();
        let mut want = me.to_vec();
        want.extend_from_slice(&sa);
        want.extend_from_slice(&[0x08, 0x06, 9, 9]);
        assert_eq!(out, want);

        let mut dot3 = me.to_vec();
        dot3.extend_from_slice(&sa);
        dot3.extend_from_slice(&[0, 10, 0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e, 7]);
        to_ethernet(Decap::Ieee8023, &dot3, &mut out).unwrap();
        assert_eq!(&out[12..], &[0x88, 0x8e, 7]);
        to_ethernet(Decap::Ethernet2, &eth, &mut out).unwrap();
        assert_eq!(out, eth);
        assert_eq!(to_ethernet(Decap::Raw, &rx, &mut out), Err(DpError::Unsupported));
        assert_eq!(to_ethernet(Decap::NativeWifi, &rx[..20], &mut out), Err(DpError::Truncated));
    }

    #[test]
    fn reo_queue_descriptor() {
        let mut q = [0xffu8; 512];
        assert_eq!(reo_qdesc_encode(&mut q, 0, 1, 0, false), Ok(512));
        // owner 4 | queue type 8 << 4 | magic 0xddbeef << 8; info0 = valid |
        // link desc counter 1 << 1 | AC BE | window (2 - 1) << 11 | ignore ampdu.
        assert_eq!(words_of(&q[..16]), [0xddbe_ef84, 0, 0x0800_0803, 0]);
        assert_eq!(words_of(&q[128..132]), [0xadbe_ef94]);
        assert_eq!(words_of(&q[256..260]), [0xbdbe_ef94]);
        assert_eq!(words_of(&q[384..388]), [0xcdbe_ef94]);
        assert!(q[16..128].iter().all(|&b| b == 0));

        // Non-QoS TID: window 1 -> retry bit, AC VO, 128 bytes, PN check 48.
        let mut q = [0u8; 128];
        assert_eq!(reo_qdesc_encode(&mut q, NON_QOS_TID, 1, 5, true), Ok(128));
        let info0 = 1 | (1 << 1) | (3 << 5) | (1 << 8) | (1 << 21) | (1 << 25) | (1 << 27);
        assert_eq!(words_of(&q[4..16]), [16, info0, 5 << 1]);
        assert_eq!(reo_qdesc_encode(&mut q, 0, 64, 0, false), Err(DpError::Truncated));
        assert_eq!(reo_qdesc_encode(&mut q, 17, 1, 0, false), Err(DpError::OutOfRange));
    }

    #[test]
    fn htt_version_request_bytes() {
        assert_eq!(htt_version_req(), [0, 0, 0, 0, 5, 4, 2, 0]);
    }

    #[test]
    fn htt_srng_setup_bytes() {
        let refill = wcn7850_ring("rx_refill").unwrap();
        let (hp, tp) = lmac_hp_tp_addrs(refill, 0x8000_0000, 0x8000_1000).unwrap();
        let cmd = htt_srng_setup_for(refill, 2048, 0x1_2345_6000, hp, tp, 0, 0).unwrap();
        // info0 = 0x0b | pdev 0 | ring HOST1_TO_FW_RXBUF 5 << 16 | SW_TO_SW 2 << 24;
        // info1 = 2048 * 2 words | entry 2 << 16; timer 200 >> 3 = 25;
        // low threshold 2048 / 8.
        assert_eq!(
            words_of(&cmd.encode()),
            [0x0205_000b, 0x2345_6000, 1, 0x0002_1000, 0x8000_1000, 0, 0x8000_0280, 0, 0, 0, 0, 0x0019_0000, 0x100]
        );
        let mac = wcn7850_ring("rx_mac_buf0").unwrap();
        let cmd = htt_srng_setup_for(mac, 4096, 0x4000, 0, 0, 0, 0).unwrap();
        let w = words_of(&cmd.encode());
        assert_eq!(w[0], 0x0100_010b); // pdev 1, ring 0, SW_TO_HW
        assert_eq!(w[3], (1 << 25) | (2 << 16) | 8192); // loop count disable
        assert_eq!(htt_srng_setup_for(refill, 40000, 0, 0, 0, 0, 0), Err(DpError::OutOfRange));
        assert_eq!(
            htt_srng_setup_for(wcn7850_ring("tcl_data0").unwrap(), 8, 0, 0, 0, 0, 0),
            Err(DpError::Unsupported)
        );
    }

    #[test]
    fn htt_rx_ring_selection_bytes() {
        let cfg = htt_rx_ring_selection_wcn7850(wcn7850_ring("rx_mac_buf1").unwrap()).unwrap();
        let w = words_of(&cfg.encode());
        assert_eq!(w.len(), 17);
        assert_eq!(w[0], 0x1400_020c); // msg 0x0c, pdev 2, ring 0, offset valid, rxmon
        assert_eq!(w[1], 2048);
        assert_eq!(&w[2..7], &[0, 0, 0x0100_0000, 0x0124_0000, 0xd]);
        assert_eq!(w[7], (272 << 16) | 400);
        assert_eq!(w[8], 144 << 16);
        assert!(w[9..].iter().all(|&x| x == 0));
        assert!(htt_rx_ring_selection_wcn7850(wcn7850_ring("rx_refill").unwrap()).is_err());
    }

    #[test]
    fn htt_t2h_parse() {
        // PEER_MAP2: vdev 0, peer 0x11, mac 00:03:7f:12:34:56, hw peer 0x42,
        // AST hash 0x123.
        let msg = bytes_of(&[0x0011_001e, 0x127f_0300, 0x0042_5634, 0x0000_0123]);
        assert_eq!(
            parse_htt_t2h(&msg),
            Ok(HttT2h::PeerMap(PeerMap {
                msg_type: HTT_T2H_PEER_MAP2,
                vdev_id: 0,
                peer_id: 0x11,
                mac: [0x00, 0x03, 0x7f, 0x12, 0x34, 0x56],
                hw_peer_id: 0x42,
                ast_hash: 0x123,
            }))
        );
        // PEER_MAP v1 carries no AST info.
        let v1 = bytes_of(&[0x0011_0103, 0x127f_0300, 0x0000_5634]);
        match parse_htt_t2h(&v1) {
            Ok(HttT2h::PeerMap(m)) => assert_eq!((m.vdev_id, m.peer_id, m.hw_peer_id), (1, 0x11, 0)),
            other => panic!("{other:?}"),
        }
        // VERSION_CONF 3.7.
        assert_eq!(parse_htt_t2h(&bytes_of(&[0x0003_0700])), Ok(HttT2h::VersionConf { major: 3, minor: 7 }));
        assert_eq!(
            parse_htt_t2h(&bytes_of(&[0x0011_0004])),
            Ok(HttT2h::PeerUnmap { vdev_id: 0, peer_id: 0x11, mac: None })
        );
        assert_eq!(parse_htt_t2h(&bytes_of(&[0x1d])), Ok(HttT2h::Other { msg_type: 0x1d }));
        assert_eq!(parse_htt_t2h(&msg[..10]), Err(DpError::Truncated));
        assert_eq!(parse_htt_t2h(&[]), Err(DpError::Truncated));
    }
}
