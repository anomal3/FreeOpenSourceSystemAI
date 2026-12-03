//! Copy engines (CE) of the WCN7850: the DMA pipes that carry HTC frames
//! (and so WMI and HTT) between host memory and the firmware.
//!
//! Source: Linux `ath12k/ce.c`, `ce.h`, `wifi7/ce.c`
//! (`ath12k_wifi7_host_ce_config_wcn7850`, `…target_ce_config_wlan_wcn7850`,
//! `…target_service_to_ce_map_wlan_wcn7850`), `wifi7/hal.c`
//! (`ath12k_wifi7_hal_ce_*`), `wifi7/hal_desc.h`, `pci.c`
//! (`ath12k_pci_get_ce_msi_idx`, `ath12k_pci_map_service_to_pipe`).
//!
//! # Pipes
//!
//! | pipe | dir | carries | host rings |
//! |---|---|---|---|
//! | 0 | host→card | HTC control (ep 0) | src 16 × 2048 |
//! | 1 | card→host | HTT (T2H) | dst + status 512 × 2048 |
//! | 2 | card→host | WMI events + HTC control replies (READY, CONNECT_RESP) | dst + status 64 × 2048 |
//! | 3 | host→card | WMI commands | src 32 × 2048 |
//! | 4 | host→card | HTT (H2T), no interrupt | src 2048 × 256 |
//! | 5 | card→host | pktlog (no host rings on WCN7850) | — |
//! | 6, 8 | — | target autonomous memcpy | — |
//! | 7 | — | WMI mac1 (unused) | — |
//!
//! Each pipe `n` uses SRNG rings `CeSrc` n (ring id 64+n), `CeDst` n (81+n,
//! host-produced empty rx buffers) and `CeDstStatus` n (100+n, completions
//! with the received length) — see [`crate::hal`].
//!
//! # Bring-up order (Linux)
//!
//! 1. `ath12k_ce_alloc_pipes` (PCI probe): for every pipe with
//!    `src_nentries` allocate a src ring of `roundup_pow_of_two(n)` × 16 B;
//!    with `dest_nentries` a dst ring (× 8 B) **and** a status ring (× 16 B) of
//!    the same count; 8-byte aligned ([`CE_DESC_RING_ALIGN`]).
//! 2. Shadow list computed and sent in QMI `wlan_cfg` together with
//!    [`TARGET_CE_CONFIG`] and [`SERVICE_TO_PIPE`]; then QMI mode = mission.
//! 3. `ath12k_ce_init_pipes` (after firmware start): for pipe 0..9: src ring,
//!    then dst ring (+ `CE_DST_RING_CTRL` max length RMW), then status ring —
//!    [`ce_ring_setup`] + [`crate::hal::ring_init_writes`].
//! 4. DP rings (`ath12k_dp_cmn_device_init`), then `ath12k_core_start`:
//!    HTC init (local ep 0), `ath12k_hif_start` = enable CE IRQs and
//!    `ath12k_ce_rx_post_buf` — post [`rx_buf_needed`] (= entries − 2) buffers
//!    of `src_sz_max` bytes to every pipe with a dst ring; then HTC (see
//!    [`crate::htc`]).
//!
//! # Send (`ath12k_ce_send`)
//!
//! Write [`encode_src_desc`] (buffer = whole HTC frame, `transfer_id` = HTC
//! endpoint id, byte swap off) at the src ring HP, advance HP, publish HP
//! (shadow register). The frame is done when the device TP (rdp slot of ring
//! 64+pipe) has moved past it. Pipe 4 has no interrupt: reap it when more than
//! [`CE_USAGE_THRESHOLD`] entries are in flight or after HTT rx.
//!
//! # Receive
//!
//! Post: write [`encode_dst_desc`] at the `CeDst` ring HP, advance, publish.
//! Complete: while the `CeDstStatus` ring's device HP (rdp slot 100+pipe) ≠
//! host TP: [`dst_status_length`] of the entry at TP is the byte count of the
//! **oldest posted buffer** (completions come in post order); advance TP,
//! publish TP; hand the buffer to HTC; re-post. A length of 0 or above the
//! buffer size is dropped (Linux warns).

use crate::hal::{self, Msi, RingKind, RingSetup};
use crate::le32;

/// `ab->hw_params->ce_count` for WCN7850.
pub const CE_COUNT: usize = 9;
/// `CE_COUNT_MAX`.
pub const CE_COUNT_MAX: usize = 16;

/// `CE_ATTR_FLAGS`.
pub const CE_ATTR_FLAGS: u32 = 0;
/// `CE_ATTR_BYTE_SWAP_DATA`.
pub const CE_ATTR_BYTE_SWAP_DATA: u32 = 2;
/// `CE_ATTR_DIS_INTR` — no interrupt on copy completion.
pub const CE_ATTR_DIS_INTR: u32 = 8;
/// `ATH12K_CE_USAGE_THRESHOLD` — poll tx completions of interrupt-less pipes
/// above this many used entries.
pub const CE_USAGE_THRESHOLD: u32 = 32;
/// `CE_DESC_RING_ALIGN`.
pub const CE_DESC_RING_ALIGN: u64 = 8;

/// `PIPEDIR_NONE`.
pub const PIPEDIR_NONE: u32 = 0;
/// `PIPEDIR_IN` — target → host.
pub const PIPEDIR_IN: u32 = 1;
/// `PIPEDIR_OUT` — host → target.
pub const PIPEDIR_OUT: u32 = 2;
/// `PIPEDIR_INOUT`.
pub const PIPEDIR_INOUT: u32 = 3;
/// `PIPEDIR_INOUT_H2H`.
pub const PIPEDIR_INOUT_H2H: u32 = 4;

/// Host CE attributes (`struct ce_attr`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CeAttr {
    /// `CE_ATTR_*`.
    pub flags: u32,
    /// Entries of the src ring (0 = none).
    pub src_nentries: u32,
    /// Max send size; also the rx buffer size and `CE_DST_RING_CTRL` max length.
    pub src_sz_max: u32,
    /// Entries of the dst and status rings (0 = none).
    pub dest_nentries: u32,
    /// Received frames go to `ath12k_htc_rx_completion_handler`.
    pub recv_htc: bool,
}

const fn attr(flags: u32, src_nentries: u32, src_sz_max: u32, dest_nentries: u32, recv_htc: bool) -> CeAttr {
    CeAttr { flags, src_nentries, src_sz_max, dest_nentries, recv_htc }
}

/// `ath12k_wifi7_host_ce_config_wcn7850`.
pub const HOST_CE_CONFIG: [CeAttr; CE_COUNT] = [
    // CE0: host->target HTC control and raw streams
    attr(CE_ATTR_FLAGS, 16, 2048, 0, false),
    // CE1: target->host HTT + HTC control
    attr(CE_ATTR_FLAGS, 0, 2048, 512, true),
    // CE2: target->host WMI
    attr(CE_ATTR_FLAGS, 0, 2048, 64, true),
    // CE3: host->target WMI (mac0)
    attr(CE_ATTR_FLAGS, 32, 2048, 0, false),
    // CE4: host->target HTT
    attr(CE_ATTR_FLAGS | CE_ATTR_DIS_INTR, 2048, 256, 0, false),
    // CE5: target->host pktlog
    attr(CE_ATTR_FLAGS, 0, 0, 0, false),
    // CE6: target autonomous hif_memcpy
    attr(CE_ATTR_FLAGS | CE_ATTR_DIS_INTR, 0, 0, 0, false),
    // CE7: host->target WMI (mac1)
    attr(CE_ATTR_FLAGS | CE_ATTR_DIS_INTR, 0, 2048, 0, false),
    // CE8: target autonomous hif_memcpy
    attr(CE_ATTR_FLAGS | CE_ATTR_DIS_INTR, 0, 0, 0, false),
];

/// Target CE pipe configuration sent in QMI `wlan_cfg` (`struct
/// ce_pipe_config`, 6 × le32).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CePipeConfig {
    /// Pipe number.
    pub pipenum: u32,
    /// `PIPEDIR_*`.
    pub pipedir: u32,
    /// Ring entries on the target side.
    pub nentries: u32,
    /// Max bytes per transfer.
    pub nbytes_max: u32,
    /// `CE_ATTR_*`.
    pub flags: u32,
    /// Reserved (0).
    pub reserved: u32,
}

impl CePipeConfig {
    /// Wire form (24 bytes, little-endian).
    #[must_use]
    pub fn to_bytes(&self) -> [u8; 24] {
        let mut b = [0u8; 24];
        for (i, v) in [self.pipenum, self.pipedir, self.nentries, self.nbytes_max, self.flags, self.reserved]
            .iter()
            .enumerate()
        {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }
}

const fn pipe(pipenum: u32, pipedir: u32, nentries: u32, nbytes_max: u32, flags: u32) -> CePipeConfig {
    CePipeConfig { pipenum, pipedir, nentries, nbytes_max, flags, reserved: 0 }
}

/// `ath12k_wifi7_target_ce_config_wlan_wcn7850` (`target_ce_count` = 9; CE
/// 9..11 belong to MHI).
pub const TARGET_CE_CONFIG: [CePipeConfig; CE_COUNT] = [
    pipe(0, PIPEDIR_OUT, 32, 2048, CE_ATTR_FLAGS),
    pipe(1, PIPEDIR_IN, 32, 2048, CE_ATTR_FLAGS),
    pipe(2, PIPEDIR_IN, 32, 2048, CE_ATTR_FLAGS),
    pipe(3, PIPEDIR_OUT, 32, 2048, CE_ATTR_FLAGS),
    pipe(4, PIPEDIR_OUT, 256, 256, CE_ATTR_FLAGS | CE_ATTR_DIS_INTR),
    pipe(5, PIPEDIR_IN, 32, 2048, CE_ATTR_FLAGS),
    pipe(6, PIPEDIR_INOUT, 32, 16384, CE_ATTR_FLAGS),
    pipe(7, PIPEDIR_INOUT_H2H, 0, 0, CE_ATTR_FLAGS | CE_ATTR_DIS_INTR),
    pipe(8, PIPEDIR_INOUT, 32, 16384, CE_ATTR_FLAGS),
];

/// One service → pipe mapping (`struct service_to_pipe`, 3 × le32).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceToPipe {
    /// HTC service id (`crate::htc::SVC_*`).
    pub service_id: u32,
    /// `PIPEDIR_IN` / `PIPEDIR_OUT`.
    pub pipedir: u32,
    /// Pipe number.
    pub pipenum: u32,
}

impl ServiceToPipe {
    /// Wire form (12 bytes, little-endian).
    #[must_use]
    pub fn to_bytes(&self) -> [u8; 12] {
        let mut b = [0u8; 12];
        b[0..4].copy_from_slice(&self.service_id.to_le_bytes());
        b[4..8].copy_from_slice(&self.pipedir.to_le_bytes());
        b[8..12].copy_from_slice(&self.pipenum.to_le_bytes());
        b
    }
}

const fn svc(service_id: u32, pipedir: u32, pipenum: u32) -> ServiceToPipe {
    ServiceToPipe { service_id, pipedir, pipenum }
}

// HTC service ids (`enum ath12k_htc_svc_id`), mirrored in `crate::htc`.
const SVC_RSVD_CTRL: u32 = 0x0001;
const SVC_WMI_CONTROL: u32 = 0x0100;
const SVC_WMI_DATA_BE: u32 = 0x0101;
const SVC_WMI_DATA_BK: u32 = 0x0102;
const SVC_WMI_DATA_VI: u32 = 0x0103;
const SVC_WMI_DATA_VO: u32 = 0x0104;
const SVC_HTT_DATA_MSG: u32 = 0x0300;

/// `ath12k_wifi7_target_service_to_ce_map_wlan_wcn7850` without the
/// terminating zero entry (`svc_to_ce_map_len` = 14).
pub const SERVICE_TO_PIPE: [ServiceToPipe; 14] = [
    svc(SVC_WMI_DATA_VO, PIPEDIR_OUT, 3),
    svc(SVC_WMI_DATA_VO, PIPEDIR_IN, 2),
    svc(SVC_WMI_DATA_BK, PIPEDIR_OUT, 3),
    svc(SVC_WMI_DATA_BK, PIPEDIR_IN, 2),
    svc(SVC_WMI_DATA_BE, PIPEDIR_OUT, 3),
    svc(SVC_WMI_DATA_BE, PIPEDIR_IN, 2),
    svc(SVC_WMI_DATA_VI, PIPEDIR_OUT, 3),
    svc(SVC_WMI_DATA_VI, PIPEDIR_IN, 2),
    svc(SVC_WMI_CONTROL, PIPEDIR_OUT, 3),
    svc(SVC_WMI_CONTROL, PIPEDIR_IN, 2),
    svc(SVC_RSVD_CTRL, PIPEDIR_OUT, 0),
    svc(SVC_RSVD_CTRL, PIPEDIR_IN, 2),
    svc(SVC_HTT_DATA_MSG, PIPEDIR_OUT, 4),
    svc(SVC_HTT_DATA_MSG, PIPEDIR_IN, 1),
];

/// `ath12k_pci_map_service_to_pipe`: `(ul_pipe, dl_pipe)` of an HTC service
/// (ul = host→card, dl = card→host). `None` unless both directions are mapped.
#[must_use]
pub fn map_service_to_pipe(service_id: u16) -> Option<(u8, u8)> {
    let (mut ul, mut dl) = (None, None);
    for e in &SERVICE_TO_PIPE {
        if e.service_id != u32::from(service_id) {
            continue;
        }
        let p = e.pipenum as u8;
        match e.pipedir {
            PIPEDIR_IN => dl = Some(p),
            PIPEDIR_OUT => ul = Some(p),
            PIPEDIR_INOUT => {
                ul = Some(p);
                dl = Some(p);
            }
            _ => {}
        }
    }
    Some((ul?, dl?))
}

/// What a pipe carries, for logs.
#[must_use]
pub const fn pipe_purpose(pipe: usize) -> &'static str {
    match pipe {
        0 => "H2T HTC control",
        1 => "T2H HTT",
        2 => "T2H WMI + HTC control",
        3 => "H2T WMI",
        4 => "H2T HTT (no irq)",
        5 => "T2H pktlog",
        6 | 8 => "target memcpy",
        7 => "H2T WMI mac1",
        _ => "unknown",
    }
}

/// The three rings a pipe may own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CeRing {
    /// Host → card buffers (`HAL_CE_SRC`).
    Src,
    /// Empty rx buffers (`HAL_CE_DST`).
    Dst,
    /// Rx completions (`HAL_CE_DST_STATUS`).
    DstStatus,
}

impl CeRing {
    /// The HAL ring kind.
    #[must_use]
    pub const fn kind(self) -> RingKind {
        match self {
            CeRing::Src => RingKind::CeSrc,
            CeRing::Dst => RingKind::CeDst,
            CeRing::DstStatus => RingKind::CeDstStatus,
        }
    }

    /// Descriptor size in bytes (`ath12k_wifi7_hal_ce_get_desc_size`).
    #[must_use]
    pub const fn desc_size(self) -> usize {
        match self {
            CeRing::Src => SRC_DESC_LEN,
            CeRing::Dst => DST_DESC_LEN,
            CeRing::DstStatus => DST_STATUS_DESC_LEN,
        }
    }
}

/// Number of entries of a pipe's ring (`roundup_pow_of_two` of the config), 0
/// if the pipe has no such ring.
#[must_use]
pub fn ring_entries(pipe: usize, ring: CeRing) -> u32 {
    let Some(a) = HOST_CE_CONFIG.get(pipe) else { return 0 };
    let n = match ring {
        CeRing::Src => a.src_nentries,
        CeRing::Dst | CeRing::DstStatus => a.dest_nentries,
    };
    if n == 0 { 0 } else { n.checked_next_power_of_two().unwrap_or(0) }
}

/// Bytes to allocate for a pipe's ring (entries × descriptor size; add
/// [`CE_DESC_RING_ALIGN`] slack if the allocator does not align).
#[must_use]
pub fn ring_bytes(pipe: usize, ring: CeRing) -> usize {
    ring_entries(pipe, ring) as usize * ring.desc_size()
}

/// SRNG ring id of a pipe's ring, `None` if the pipe has no such ring.
#[must_use]
pub fn ce_ring_id(pipe: usize, ring: CeRing) -> Option<u8> {
    if ring_entries(pipe, ring) == 0 {
        return None;
    }
    hal::ring_id(ring.kind(), pipe as u8, 0).ok()
}

/// `true` if the pipe raises completion interrupts (no `CE_ATTR_DIS_INTR`).
#[must_use]
pub fn has_interrupt(pipe: usize) -> bool {
    HOST_CE_CONFIG.get(pipe).is_some_and(|a| a.flags & CE_ATTR_DIS_INTR == 0)
}

/// `ath12k_pci_get_ce_msi_idx`: index among the interrupt-enabled pipes
/// (CE0→0, CE1→1, CE2→2, CE3→3, CE5→4); `None` for `CE_ATTR_DIS_INTR` pipes.
#[must_use]
pub fn ce_msi_idx(pipe: usize) -> Option<u32> {
    if !has_interrupt(pipe) {
        return None;
    }
    Some((0..pipe).filter(|&i| has_interrupt(i)).count() as u32)
}

/// MSI data of a pipe's rings (`ath12k_ce_srng_msi_ring_params_setup`):
/// `(msi_idx % ce_vectors) + ce_base_data`, where `ce_base_data` =
/// `msi_ep_base_data + base_vector` of the "CE" MSI user. Linux WCN7850
/// layout with 16 vectors: CE user = 5 vectors from vector 3; with one MSI
/// vector: 1 vector from vector 0.
#[must_use]
pub fn ce_msi_data(pipe: usize, ce_base_data: u32, ce_vectors: u32) -> Option<u32> {
    let idx = ce_msi_idx(pipe)?;
    Some(idx % ce_vectors.max(1) + ce_base_data)
}

/// Rx buffers to post at start (`rx_buf_needed` = dst entries − 2).
#[must_use]
pub fn rx_buf_needed(pipe: usize) -> u32 {
    ring_entries(pipe, CeRing::Dst).saturating_sub(2)
}

/// Rx buffer size / `CE_DST_RING_CTRL` max length of a pipe (`src_sz_max`).
#[must_use]
pub fn ce_dst_max_len(pipe: usize) -> u16 {
    HOST_CE_CONFIG.get(pipe).map_or(0, |a| a.src_sz_max.min(0xffff) as u16)
}

/// Ring parameters of a pipe's ring as `ath12k_ce_init_ring` sets them.
///
/// With `msi` and an interrupt-enabled pipe: src — batch 1; dst — timer
/// 1024 µs, low threshold entries − 3; status — batch 1, timer 0x1000 µs.
/// With `msi == None` (polling) or a `CE_ATTR_DIS_INTR` pipe: no MSI and all
/// thresholds 0. `None` if the pipe has no such ring.
#[must_use]
pub fn ce_ring_setup(pipe: usize, ring: CeRing, base_paddr: u64, rdp_paddr: u64, msi: Option<Msi>) -> Option<RingSetup> {
    let n = ring_entries(pipe, ring);
    if n == 0 {
        return None;
    }
    let mut s = RingSetup::new(ring.kind(), pipe as u8, base_paddr, n, rdp_paddr);
    let Some(m) = msi.filter(|_| has_interrupt(pipe)) else {
        return Some(s);
    };
    s.msi = Some(m);
    match ring {
        CeRing::Src => s.intr_batch_entries = 1,
        CeRing::Dst => {
            s.intr_timer_us = 1024;
            s.low_threshold_entries = Some(n - 3);
        }
        CeRing::DstStatus => {
            s.intr_batch_entries = 1;
            s.intr_timer_us = 0x1000;
        }
    }
    Some(s)
}

// ---------------------------------------------------------------------------
// Descriptors (wifi7/hal_desc.h)
// ---------------------------------------------------------------------------

/// `sizeof(struct hal_ce_srng_src_desc)`.
pub const SRC_DESC_LEN: usize = 16;
/// `sizeof(struct hal_ce_srng_dest_desc)`.
pub const DST_DESC_LEN: usize = 8;
/// `sizeof(struct hal_ce_srng_dst_status_desc)`.
pub const DST_STATUS_DESC_LEN: usize = 16;

/// `HAL_CE_SRC_DESC_ADDR_INFO_ADDR_HI` GENMASK(7, 0).
pub const SRC_ADDR_HI: u32 = 0xff;
/// `HAL_CE_SRC_DESC_ADDR_INFO_HASH_EN` BIT(8) (Toeplitz).
pub const SRC_HASH_EN: u32 = 1 << 8;
/// `HAL_CE_SRC_DESC_ADDR_INFO_BYTE_SWAP` BIT(9).
pub const SRC_BYTE_SWAP: u32 = 1 << 9;
/// `HAL_CE_SRC_DESC_ADDR_INFO_DEST_SWAP` BIT(10).
pub const SRC_DEST_SWAP: u32 = 1 << 10;
/// `HAL_CE_SRC_DESC_ADDR_INFO_GATHER` BIT(11).
pub const SRC_GATHER: u32 = 1 << 11;
/// `HAL_CE_SRC_DESC_ADDR_INFO_LEN` GENMASK(31, 16).
pub const SRC_LEN_SHIFT: u32 = 16;
/// `HAL_CE_*_RING_ID` GENMASK(27, 20).
pub const DESC_RING_ID_SHIFT: u32 = 20;
/// `HAL_SRNG_DESC_LOOP_CNT` GENMASK(31, 28).
pub const DESC_LOOP_CNT_SHIFT: u32 = 28;
/// `HAL_CE_DST_STATUS_DESC_FLAGS_LEN` GENMASK(31, 16).
pub const DST_STATUS_LEN_MASK: u32 = 0xffff_0000;

/// `ath12k_wifi7_hal_ce_src_set_desc`: word 0 = addr\[31:0\]; word 1 =
/// addr\[39:32\] | byte_swap << 9 | gather 0 | len << 16; word 2 = meta data
/// (transfer id = HTC endpoint) in 15:0; word 3 (ring id / loop count) = 0.
#[must_use]
pub fn encode_src_desc(paddr: u64, len: u16, transfer_id: u16, byte_swap: bool) -> [u8; SRC_DESC_LEN] {
    let w0 = paddr as u32;
    let mut w1 = ((paddr >> 32) as u32 & SRC_ADDR_HI) | (u32::from(len) << SRC_LEN_SHIFT);
    if byte_swap {
        w1 |= SRC_BYTE_SWAP;
    }
    let mut b = [0u8; SRC_DESC_LEN];
    b[0..4].copy_from_slice(&w0.to_le_bytes());
    b[4..8].copy_from_slice(&w1.to_le_bytes());
    b[8..12].copy_from_slice(&u32::from(transfer_id).to_le_bytes());
    b
}

/// Decoded `hal_ce_srng_src_desc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SrcDesc {
    /// 40-bit buffer address.
    pub paddr: u64,
    /// Length in bytes.
    pub len: u16,
    /// Toeplitz hash enable.
    pub hash_en: bool,
    /// Source byte swap.
    pub byte_swap: bool,
    /// Destination byte swap.
    pub dest_swap: bool,
    /// Gather (more descriptors of the same transfer follow).
    pub gather: bool,
    /// Firmware meta data (transfer id).
    pub meta: u16,
    /// Ring id field.
    pub ring_id: u8,
    /// Loop count.
    pub loop_cnt: u8,
}

/// Decode a CE src descriptor (`None` if shorter than 16 bytes).
#[must_use]
pub fn decode_src_desc(b: &[u8]) -> Option<SrcDesc> {
    let (w0, w1, w2, w3) = (le32(b, 0)?, le32(b, 4)?, le32(b, 8)?, le32(b, 12)?);
    Some(SrcDesc {
        paddr: u64::from(w0) | (u64::from(w1 & SRC_ADDR_HI) << 32),
        len: (w1 >> SRC_LEN_SHIFT) as u16,
        hash_en: w1 & SRC_HASH_EN != 0,
        byte_swap: w1 & SRC_BYTE_SWAP != 0,
        dest_swap: w1 & SRC_DEST_SWAP != 0,
        gather: w1 & SRC_GATHER != 0,
        meta: w2 as u16,
        ring_id: (w3 >> DESC_RING_ID_SHIFT) as u8,
        loop_cnt: (w3 >> DESC_LOOP_CNT_SHIFT) as u8,
    })
}

/// `ath12k_wifi7_hal_ce_dst_set_desc`: word 0 = addr\[31:0\], word 1 =
/// addr\[39:32\] (ring id / loop count 0).
#[must_use]
pub fn encode_dst_desc(paddr: u64) -> [u8; DST_DESC_LEN] {
    let mut b = [0u8; DST_DESC_LEN];
    b[0..4].copy_from_slice(&(paddr as u32).to_le_bytes());
    b[4..8].copy_from_slice(&(((paddr >> 32) as u32) & SRC_ADDR_HI).to_le_bytes());
    b
}

/// Buffer address of a CE dst descriptor (`None` if shorter than 8 bytes).
#[must_use]
pub fn decode_dst_desc(b: &[u8]) -> Option<u64> {
    Some(u64::from(le32(b, 0)?) | (u64::from(le32(b, 4)? & SRC_ADDR_HI) << 32))
}

/// Decoded `hal_ce_srng_dst_status_desc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DstStatus {
    /// Received length in bytes (`FLAGS_LEN`, 31:16 of word 0).
    pub length: u16,
    /// Toeplitz hash enabled.
    pub hash_en: bool,
    /// Byte swap was applied.
    pub byte_swap: bool,
    /// Dest swap was applied.
    pub dest_swap: bool,
    /// Gather.
    pub gather: bool,
    /// Toeplitz hash words 1 and 2.
    pub toeplitz: [u32; 2],
    /// Meta data (15:0 of word 3).
    pub meta: u16,
    /// Ring id (27:20 of word 3).
    pub ring_id: u8,
    /// Loop count (31:28 of word 3).
    pub loop_cnt: u8,
}

/// Decode a CE dst status descriptor (`None` if shorter than 16 bytes).
#[must_use]
pub fn decode_dst_status(b: &[u8]) -> Option<DstStatus> {
    let (w0, w1, w2, w3) = (le32(b, 0)?, le32(b, 4)?, le32(b, 8)?, le32(b, 12)?);
    Some(DstStatus {
        length: (w0 >> 16) as u16,
        hash_en: w0 & SRC_HASH_EN != 0,
        byte_swap: w0 & SRC_BYTE_SWAP != 0,
        dest_swap: w0 & SRC_DEST_SWAP != 0,
        gather: w0 & SRC_GATHER != 0,
        toeplitz: [w1, w2],
        meta: w3 as u16,
        ring_id: (w3 >> DESC_RING_ID_SHIFT) as u8,
        loop_cnt: (w3 >> DESC_LOOP_CNT_SHIFT) as u8,
    })
}

/// `ath12k_wifi7_hal_ce_dst_status_get_length`: the received length.
#[must_use]
pub fn dst_status_length(b: &[u8]) -> Option<u16> {
    Some((le32(b, 0)? >> 16) as u16)
}

/// Word 0 with the length cleared — Linux writes this back after reading the
/// length so a stale entry reads as 0.
#[must_use]
pub const fn dst_status_clear_length(word0: u32) -> u32 {
    word0 & !DST_STATUS_LEN_MASK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_config_and_rings() {
        assert_eq!(ring_entries(0, CeRing::Src), 16);
        assert_eq!(ring_entries(1, CeRing::Dst), 512);
        assert_eq!(ring_entries(1, CeRing::DstStatus), 512);
        assert_eq!(ring_entries(4, CeRing::Src), 2048);
        assert_eq!(ring_entries(5, CeRing::Dst), 0);
        assert_eq!(ring_entries(99, CeRing::Src), 0);
        assert_eq!(ring_bytes(1, CeRing::Dst), 4096);
        assert_eq!(ring_bytes(1, CeRing::DstStatus), 8192);
        assert_eq!(ce_ring_id(0, CeRing::Src), Some(64));
        assert_eq!(ce_ring_id(2, CeRing::DstStatus), Some(102));
        assert_eq!(ce_ring_id(0, CeRing::Dst), None);
        assert_eq!(rx_buf_needed(1), 510);
        assert_eq!(rx_buf_needed(2), 62);
        assert_eq!(rx_buf_needed(0), 0);
        assert_eq!(ce_dst_max_len(2), 2048);
    }

    #[test]
    fn msi_indices() {
        // Pipes without CE_ATTR_DIS_INTR: 0,1,2,3,5.
        assert_eq!(ce_msi_idx(0), Some(0));
        assert_eq!(ce_msi_idx(3), Some(3));
        assert_eq!(ce_msi_idx(4), None);
        assert_eq!(ce_msi_idx(5), Some(4));
        // 16-vector layout: CE user base vector 3, 5 vectors, ep base data 0.
        assert_eq!(ce_msi_data(2, 3, 5), Some(5));
        // one MSI: everything on data 0 + base.
        assert_eq!(ce_msi_data(3, 0, 1), Some(0));
    }

    #[test]
    fn ring_setup_params() {
        let m = Msi { addr: 0xfee0_0000, data: 4 };
        let s = ce_ring_setup(1, CeRing::Dst, 0x1000, 0x2000, Some(m)).unwrap();
        assert_eq!(s.kind, RingKind::CeDst);
        assert_eq!(s.num_entries, 512);
        assert_eq!(s.intr_timer_us, 1024);
        assert_eq!(s.low_threshold_entries, Some(509));
        let s = ce_ring_setup(1, CeRing::DstStatus, 0x1000, 0x2000, Some(m)).unwrap();
        assert_eq!((s.intr_batch_entries, s.intr_timer_us), (1, 0x1000));
        // CE4 has no interrupt: MSI ignored.
        let s = ce_ring_setup(4, CeRing::Src, 0x1000, 0x2000, Some(m)).unwrap();
        assert_eq!(s.msi, None);
        assert_eq!(s.intr_batch_entries, 0);
        // polling
        let s = ce_ring_setup(1, CeRing::Dst, 0x1000, 0x2000, None).unwrap();
        assert_eq!((s.msi, s.intr_timer_us, s.low_threshold_entries), (None, 0, None));
        assert!(ce_ring_setup(5, CeRing::Dst, 0, 0, None).is_none());
        // CE pipe 1 dst ring init writes through the HAL.
        let w = hal::ring_init_writes(&ce_ring_setup(1, CeRing::Dst, 0x1_0000_1000, 0x2000_0000, None).unwrap()).unwrap();
        assert_eq!(w[0], (0x01b8_3000, 0x0000_1000));
        assert_eq!(w[1], (0x01b8_3004, 0x0004_0001));
    }

    #[test]
    fn service_map() {
        assert_eq!(map_service_to_pipe(0x0001), Some((0, 2))); // RSVD_CTRL
        assert_eq!(map_service_to_pipe(0x0100), Some((3, 2))); // WMI_CONTROL
        assert_eq!(map_service_to_pipe(0x0300), Some((4, 1))); // HTT_DATA_MSG
        assert_eq!(map_service_to_pipe(0x0600), None); // PKT_LOG not mapped
        assert_eq!(
            SERVICE_TO_PIPE[8].to_bytes(),
            [0x00, 0x01, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0]
        );
        let b = TARGET_CE_CONFIG[4].to_bytes();
        assert_eq!(&b[..20], &[4, 0, 0, 0, 2, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 8, 0, 0, 0]);
    }

    #[test]
    fn src_desc() {
        // addr 0x1_2345_6780, len 1500 (0x5dc), transfer id 1:
        // w0 = 0x23456780, w1 = 0x01 | 0x5dc << 16 = 0x05dc0001, w2 = 1, w3 = 0.
        let d = encode_src_desc(0x1_2345_6780, 1500, 1, false);
        assert_eq!(d, [0x80, 0x67, 0x45, 0x23, 0x01, 0x00, 0xdc, 0x05, 0x01, 0, 0, 0, 0, 0, 0, 0]);
        let x = decode_src_desc(&d).unwrap();
        assert_eq!((x.paddr, x.len, x.meta, x.byte_swap, x.gather), (0x1_2345_6780, 1500, 1, false, false));
        let d = encode_src_desc(0xff_0000_0000, 0, 0, true);
        assert_eq!(&d[4..8], &[0xff, 0x02, 0, 0]);
        assert!(decode_src_desc(&d[..15]).is_none());
    }

    #[test]
    fn dst_descs() {
        let d = encode_dst_desc(0x1_2345_6780);
        assert_eq!(d, [0x80, 0x67, 0x45, 0x23, 0x01, 0, 0, 0]);
        assert_eq!(decode_dst_desc(&d), Some(0x1_2345_6780));
        // status: flags = 1500 << 16, meta = ring id 101 << 20 | loop 1 << 28.
        let mut s = [0u8; 16];
        s[0..4].copy_from_slice(&(1500u32 << 16).to_le_bytes());
        s[12..16].copy_from_slice(&((101u32 << 20) | (1 << 28) | 7).to_le_bytes());
        assert_eq!(dst_status_length(&s), Some(1500));
        let st = decode_dst_status(&s).unwrap();
        assert_eq!((st.length, st.ring_id, st.loop_cnt, st.meta), (1500, 101, 1, 7));
        assert_eq!(dst_status_clear_length(0x05dc_0f00), 0x0f00);
        assert!(dst_status_length(&s[..3]).is_none());
    }
}
