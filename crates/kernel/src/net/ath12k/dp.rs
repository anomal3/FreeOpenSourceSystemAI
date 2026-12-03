//! The data path of the WCN7850 for one station: TX through TCL ring 0, TX
//! completions on WBM2SW0, RX through REO2SW1..8, the error rings, the RX
//! refill ring and the link descriptors the hardware borrows for every frame
//! (Linux `ath12k/dp.c`, `dp_rx.c`, `dp_htt.c`, `wifi7/dp_rx.c`,
//! `wifi7/dp_tx.c`, `wifi7/hal*.c`; descriptor formats in `ath12k::dp`, ring
//! registers in `ath12k::hal`).
//!
//! # Order of calls (as Linux `ath12k_core_qmi_firmware_ready`)
//!
//! 1. [`Dp::new`] any time (allocation only); [`Dp::set_cmem`] with QMI
//!    `dev_mem[0]` (CMEM) before [`Dp::start`].
//! 2. [`Dp::start`] after the copy engines are programmed, before HTC
//!    (`ath12k_dp_cmn_device_init`).
//! 3. HTC up (HTT + WMI connected), WMI SERVICE_READY →
//!    [`Dp::after_service_ready`] (`ath12k_hal_cc_config`,
//!    `ath12k_dp_rx_pdev_reo_setup`) → WMI INIT → READY → set hw mode.
//! 4. [`Dp::htt_setup_messages`]: send the first (VERSION_REQ), wait for
//!    VERSION_CONF (Linux waits up to 3 s and wants major 3), then the rest
//!    in order.
//! 5. Per vdev [`Dp::vdev_ready`]; per AP peer, after its PEER_MAP,
//!    [`Dp::peer_setup`]; then [`Dp::tx`] / [`Dp::poll`].
//!
//! # Sizes (smaller than Linux: one station, polled)
//!
//! 8192 link descriptors (1 MiB in 4 banks; Linux 32768 for 64 clients x 2
//! TIDs), 256 TX buffers and 512 RX buffers of 2 KiB, rings of 512 entries
//! (refill 1024 so that every RX buffer fits). Cookie conversion uses one
//! SPT page for TX (PPT 0) and one for RX (PPT 1).
//!
//! # Not done
//!
//! REO command/status rings (no PN replay check, no queue flush on peer
//! delete — old queue descriptors are retired, not reused at once), REO
//! reinject (fragments are dropped), TCL rings 1/2, MSDUs spanning buffers
//! (cannot happen below 1648 bytes), monitor status contents, PPDU stats.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use ::ath12k::dp as proto;
use ::ath12k::dp::{BufferAddr, ReoDest, RxDesc, TxCompletion, WbmRxRelease};
use ::ath12k::hal::{self, PtrLoc, RingGeom, RingKind};

use super::ce::Ring;
use super::hw::{Bar, Mem};

// ───────────────────────────── sizes ─────────────────────────────

const LINK_DESC_PER_BANK: usize = 2048;
const LINK_BANKS: usize = 4;
const LINK_DESC_COUNT: u32 = (LINK_DESC_PER_BANK * LINK_BANKS) as u32;
const TX_DESCS: usize = 256;
const RX_BUFS: usize = 512;
const MON_BUFS: usize = 31;
/// One TX/RX buffer slot (`DP_RX_BUFFER_SIZE`; 2 KiB-aligned in its chunk).
const SLOT: usize = proto::RX_BUFFER_SIZE;
/// Slots per physically contiguous chunk (64 KiB).
const SLOTS_PER_CHUNK: usize = 32;

const TCL_ENTRIES: u32 = 512;
const TX_COMP_ENTRIES: u32 = 512;
const SW2WBM_ENTRIES: u32 = 64;
const RX_ERR_ENTRIES: u32 = 512;
const REO_EXC_ENTRIES: u32 = 128;
const REO_DST_RINGS: usize = 8;
const REO_DST_ENTRIES: u32 = 512;
const REFILL_ENTRIES: u32 = 1024;
const MAC_BUF_ENTRIES: u32 = 512;
const RXDMA_ERR_ENTRIES: u32 = 256;
const MON_STATUS_ENTRIES: u32 = 32;

/// PPT index of the TX and RX SPT pages.
const TX_PPT: u16 = 0;
const RX_PPT: u16 = 1;
/// What the SPT holds (the hardware copies it into `buf_va`): tag | index.
const TX_TAG: u64 = 0x5458_0000_0000_0000; // "TX"
const RX_TAG: u64 = 0x5258_0000_0000_0000; // "RX"
const TAG_MASK: u64 = 0xffff_0000_0000_0000;

/// Old REO queue descriptor blocks kept after a peer left (no REO command
/// ring to flush REO's cache, so their memory is not reused at once).
const RETIRED_MAX: usize = 16;

// UMAC registers outside `ath12k::dp` (`wifi7/hal.h`, `hal_wcn7850.c`).
const REO: u32 = hal::SEQ_WCSS_UMAC_REO_REG;
const TCL: u32 = hal::SEQ_WCSS_UMAC_TCL_REG;
const REO1_GEN_ENABLE: u32 = REO;
const REO1_GEN_AGING_LIST_ENABLE: u32 = 1 << 2;
const REO1_GEN_AGING_FLUSH_ENABLE: u32 = 1 << 3;
const REO1_DEST_RING_CTRL_IX_2: u32 = REO + 0x0c;
const REO1_DEST_RING_CTRL_IX_3: u32 = REO + 0x10;
const REO1_MISC_CTRL: u32 = REO + 0xb7c;
/// `HAL_REO1_MISC_CTL_FRAG_DST_RING` (20:17) | `_BAR_DST_RING` (24:21).
const REO1_MISC_FRAG_BAR_MASK: u32 = 0xff << 17;
const REO1_AGING_THRESH: [u32; 4] = [REO + 0xb08, REO + 0xb0c, REO + 0xb10, REO + 0xb14];
/// `HAL_DEFAULT_BE_BK_VI_REO_TIMEOUT_USEC` x3, `HAL_DEFAULT_VO_REO_TIMEOUT_USEC`.
const REO_AGING_US: [u32; 4] = [100_000, 100_000, 100_000, 40_000];
const TCL1_RING_CMN_CTRL: u32 = TCL + 0x20;
const TCL1_CMN_CTRL_DSCP_TID_MAP_PROG_EN: u32 = 1 << 23;
const TCL1_RING_DSCP_TID_MAP: u32 = TCL + 0x240;
const DSCP_TID_MAP_TABLES: u32 = 32;

/// Offset of `msdu_end.phy_meta_data` in the RX buffer (tag 8 + 100).
const RX_PHY_META_OFFSET: usize = 108;
/// `msdu_end.info14` (decrypt status, `msdu_done`).
const RX_INFO14_OFFSET: usize = proto::rx_off::MSDU_END_INFO14;

/// RX buffer states.
const RX_FREE: u8 = 0;
const RX_POSTED: u8 = 1;

/// `HAL_WBM_REL_BM_ACT_*`.
const BM_ACT_PUT_IN_IDLE: u32 = 0;
const BM_ACT_REL_MSDU: u32 = 1;
/// `HAL_WBM_REL_DESC_TYPE_MSDU_LINK`.
const REL_DESC_TYPE_MSDU_LINK: u32 = 1;
/// `HAL_REO_ENTR_RING_RXDMA_ECODE_UNAUTH_WDS_ERR`.
const RXDMA_ECODE_UNAUTH_WDS: u8 = 17;

const LOG_FIRST: u32 = 5;

// ───────────────────────────── helpers ─────────────────────────────

/// Count an event; `true` for the first few (later only the counters).
fn first(counter: &mut u32) -> bool {
    *counter = counter.saturating_add(1);
    *counter <= LOG_FIRST
}

fn mac_str(mac: &[u8]) -> String {
    let mut s = String::new();
    for (i, b) in mac.iter().enumerate() {
        if i > 0 {
            s.push(':');
        }
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn le32_at(b: &[u8], at: usize) -> u32 {
    ::ath12k::le32(b, at).unwrap_or(0)
}

/// Physically contiguous 2 KiB slots in 64 KiB chunks.
struct Pool {
    chunks: Vec<Mem>,
    count: usize,
}

impl Pool {
    fn new(count: usize) -> Result<Self, String> {
        let mut chunks = Vec::new();
        let mut left = count;
        while left > 0 {
            let n = left.min(SLOTS_PER_CHUNK);
            chunks.push(Mem::new(n * SLOT, 4096)?);
            left -= n;
        }
        Ok(Self { chunks, count })
    }

    fn loc(&self, i: usize) -> (&Mem, usize) {
        (&self.chunks[i / SLOTS_PER_CHUNK], (i % SLOTS_PER_CHUNK) * SLOT)
    }

    fn phys(&self, i: usize) -> u64 {
        let (m, off) = self.loc(i);
        m.phys + off as u64
    }

    fn index_of(&self, paddr: u64) -> Option<usize> {
        for (c, m) in self.chunks.iter().enumerate() {
            if paddr >= m.phys && paddr < m.phys + m.len as u64 {
                let off = (paddr - m.phys) as usize;
                if off % SLOT != 0 {
                    return None;
                }
                let i = c * SLOTS_PER_CHUNK + off / SLOT;
                return (i < self.count).then_some(i);
            }
        }
        None
    }

    fn bytes(&self) -> usize {
        self.chunks.iter().map(|m| m.len).sum()
    }
}

/// One DP ring: the CE `Ring` plus its id and name for the log.
struct DRing {
    r: Ring,
    id: u8,
    name: &'static str,
}

impl DRing {
    fn new(kind: RingKind, ring_num: u8, mac_id: u8, entries: u32, name: &'static str) -> Result<Self, String> {
        let geom = RingGeom::of(kind, entries);
        let mem = Mem::new(geom.bytes(), 4096).map_err(|e| format!("{name}: {e}"))?;
        let p = hal::ring_pointers(kind, ring_num, mac_id, true).map_err(|e| format!("{name}: {e:?}"))?;
        let device_at = match p.device_ptr {
            PtrLoc::Rdp(at) => at as usize,
            other => return Err(format!("{name}: device pointer at {other:?}")),
        };
        Ok(Self { r: Ring { mem, geom, host: 0, host_loc: p.host_ptr, device_at }, id: p.ring_id, name })
    }

    fn bytes(&self) -> usize {
        self.r.mem.len
    }

    /// Program a UMAC ring (Linux `ath12k_hal_srng_setup` → `*_hw_init`).
    fn program(&self, bar: &Bar, kind: RingKind, ring_num: u8, rdp: &Mem) -> Result<usize, String> {
        let setup = hal::RingSetup::new(kind, ring_num, self.r.mem.phys, self.r.geom.num_entries, rdp.phys);
        self.r.program(bar, &setup)
    }

    fn where_host(&self) -> String {
        match self.r.host_loc {
            PtrLoc::Mmio(reg) => format!("shadow {reg:#x}"),
            PtrLoc::Wrp(at) => format!("wrp+{at:#x}"),
            PtrLoc::Rdp(at) => format!("rdp+{at:#x}"),
        }
    }

    /// The device's pointer if it is sane (inside the ring, on an entry).
    fn device_ptr(&self, rdp: &Mem) -> Option<u32> {
        let p = self.r.device(rdp);
        let size = self.r.geom.size();
        (p < size && p % self.r.geom.entry_size == 0).then_some(p)
    }

    /// Free entries of a source ring.
    fn src_free(&self, rdp: &Mem) -> u32 {
        match self.device_ptr(rdp) {
            Some(tp) => self.r.geom.src_num_free(self.r.host, tp),
            None => 0,
        }
    }

    /// Write one entry at HP and advance HP (not published yet).
    fn push(&mut self, entry: &[u8]) {
        let at = self.r.geom.byte_offset(self.r.host);
        self.r.mem.put(at, entry);
        self.r.host = self.r.geom.next(self.r.host);
    }

    /// Take every pending 32-byte entry of a destination ring, publish TP.
    fn take32(&mut self, bar: &Bar, rdp: &Mem, wrp: &Mem, garbage: &mut u32, log: &mut impl FnMut(String)) -> Vec<[u8; 32]> {
        let mut out = Vec::new();
        let Some(hp) = self.device_ptr(rdp) else {
            if first(garbage) {
                log(format!(
                    "DP: ring {} ({}) device HP {:#x} is not inside the ring ({} words); ignored",
                    self.id,
                    self.name,
                    self.r.device(rdp),
                    self.r.geom.size()
                ));
            }
            return out;
        };
        let mut guard = self.r.geom.num_entries;
        while self.r.host != hp && guard > 0 {
            let mut e = [0u8; 32];
            self.r.mem.get(self.r.geom.byte_offset(self.r.host), &mut e);
            out.push(e);
            self.r.host = self.r.geom.next(self.r.host);
            guard -= 1;
        }
        if !out.is_empty() {
            self.r.publish(bar, Some(wrp));
        }
        out
    }

    /// "host/device" pointers in entries.
    fn ptrs(&self, rdp: &Mem) -> String {
        let es = self.r.geom.entry_size.max(1);
        format!("{}/{}", self.r.host / es, self.r.device(rdp) / es)
    }
}

// ───────────────────────────── public types ─────────────────────────────

/// What an HTT message meant for the driver.
#[derive(Clone, Debug)]
pub enum HttNote {
    Version { major: u8, minor: u8 },
    PeerMap { peer_id: u16, mac: [u8; 6], ast_hash: u16 },
    PeerUnmap { peer_id: u16 },
    Other(u8),
}

/// A received data frame for the station.
#[derive(Clone, Debug)]
pub struct RxFrame {
    /// Full 802.11 frame (QoS data with the TID, as Linux rebuilds it;
    /// protected bit cleared when the card decrypted it), no FCS, no crypto
    /// header.
    pub frame: Vec<u8>,
    /// The data path carries no RSSI on WCN7850 (Linux reports none either):
    /// always 0 — use the beacons' signal.
    pub signal_dbm: i8,
    /// From `msdu_end.phy_meta_data` (0 if unknown).
    pub freq_mhz: u32,
    /// The card removed the protection (station `RxInfo::decrypted`).
    pub decrypted: bool,
}

#[derive(Clone, Copy)]
struct MapEntry {
    vdev_id: u8,
    peer_id: u16,
    mac: [u8; 6],
    hw_peer_id: u16,
    ast_hash: u16,
}

struct Vdev {
    id: u8,
    bank: u8,
    metadata: u16,
}

struct Peer {
    peer_id: u16,
    mac: [u8; 6],
    ast_idx: u16,
    ast_hash: u16,
    /// Queue descriptors of TIDs 0..=16 (512 B each, TID 16 128 B).
    qdesc: Mem,
    /// Descriptors made later for block-ack windows.
    extra: Vec<Mem>,
}

#[derive(Default)]
struct Stats {
    tx_queued: u64,
    tx_bytes: u64,
    tx_done: u64,
    tx_acked: u64,
    tx_tqm: [u64; 16],
    tx_fw: [u64; 8],
    tx_wbm_err: u64,
    tx_bad_cookie: u64,
    tx_busy: u64,
    rx_delivered: u64,
    rx_bytes: u64,
    rx_not_routed: u64,
    rx_not_done: u64,
    rx_err_bits: u64,
    rx_bad_len: u64,
    rx_continuation: u64,
    rx_raw: u64,
    rx_bad_cookie: u64,
    rx_twice: u64,
    rx_bad_hdr: u64,
    reo_exc: [u64; 16],
    reo_exc_link: u64,
    wbm_reo: [u64; 16],
    wbm_rxdma: [u64; 32],
    wbm_delivered: u64,
    wbm_bad: u64,
    rxdma_err: u64,
    link_returned: u64,
    link_return_full: u64,
    refilled: u64,
    mon_reposted: u64,
    htt_other: u64,
    // log limiters
    l_tx: u32,
    l_comp: u32,
    l_comp_fail: u32,
    l_rx: u32,
    l_rx_drop: u32,
    l_exc: u32,
    l_wbm: u32,
    l_rxdma: u32,
    l_garbage: u32,
    l_cookie: u32,
    l_htt: u32,
    l_mon: u32,
}

/// Where a received buffer came from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RxSrc {
    /// REO2SWn, routing instruction.
    Routed,
    /// WBM2SW3: REO "queue descriptor address zero" (no queue for the TID
    /// yet) — Linux delivers these (`ath12k_wifi7_dp_rx_h_null_q_desc`).
    NullQueue,
    /// WBM2SW3: RXDMA "unauthorized WDS" — Linux delivers only EAPOL.
    UnauthEapol,
}

/// The data path.
pub struct Dp {
    rdp: Mem,
    wrp: Mem,
    cmem: Option<(u32, u64)>,
    cc_on: bool,
    started: bool,
    reo_up: bool,

    idle: DRing,
    link_banks: Vec<Mem>,
    link_posted: u32,
    sw2wbm: DRing,
    tcl: DRing,
    tx_comp: DRing,
    rx_err: DRing,
    reo_exc: DRing,
    reo_dst: Vec<DRing>,
    refill: DRing,
    mac_buf: Vec<DRing>,
    rxdma_err: DRing,
    mon_status: Vec<DRing>,

    tx_spt: Mem,
    rx_spt: Mem,
    tx_pool: Pool,
    tx_free: Vec<u16>,
    tx_used: Vec<bool>,
    rx_pool: Pool,
    rx_state: Vec<u8>,
    rx_free: Vec<u16>,
    mon_pool: Pool,
    mon_tp: [u32; 2],

    /// TX sets the protected bit (pairwise key installed in the card).
    protect: bool,
    vdev: Option<Vdev>,
    maps: Vec<MapEntry>,
    peer: Option<Peer>,
    retired: VecDeque<Mem>,
    htt_version: Option<(u8, u8)>,
    stats: Stats,
}

impl Dp {
    /// Allocate everything (no register access).
    pub fn new(log: &mut impl FnMut(String)) -> Result<Self, String> {
        let rdp = Mem::new(hal::RDP_BYTES, 4096)?;
        let wrp = Mem::new(hal::WRP_BYTES, 4096)?;
        let idle = DRing::new(RingKind::WbmIdleLink, 0, 0, LINK_DESC_COUNT, "wbm_idle_link")?;
        let mut link_banks = Vec::new();
        for _ in 0..LINK_BANKS {
            link_banks.push(Mem::new(LINK_DESC_PER_BANK * proto::LINK_DESC_SIZE, 4096)?);
        }
        let sw2wbm = DRing::new(RingKind::Sw2WbmRelease, 0, 0, SW2WBM_ENTRIES, "wbm_desc_rel")?;
        let tcl = DRing::new(RingKind::TclData, 0, 0, TCL_ENTRIES, "tcl_data0")?;
        let tx_comp = DRing::new(RingKind::Wbm2SwRelease, 0, 0, TX_COMP_ENTRIES, "tx_comp0")?;
        let rx_err = DRing::new(RingKind::Wbm2SwRelease, 3, 0, RX_ERR_ENTRIES, "rx_err_rel")?;
        let reo_exc = DRing::new(RingKind::ReoException, 0, 0, REO_EXC_ENTRIES, "reo_exception")?;
        const REO_NAMES: [&str; REO_DST_RINGS] =
            ["reo_dst0", "reo_dst1", "reo_dst2", "reo_dst3", "reo_dst4", "reo_dst5", "reo_dst6", "reo_dst7"];
        let mut reo_dst = Vec::new();
        for (i, name) in REO_NAMES.iter().enumerate() {
            reo_dst.push(DRing::new(RingKind::ReoDst, i as u8, 0, REO_DST_ENTRIES, name)?);
        }
        let refill = DRing::new(RingKind::RxdmaBuf, 0, 0, REFILL_ENTRIES, "rx_refill")?;
        let mac_buf = alloc::vec![
            DRing::new(RingKind::RxdmaBuf, 1, 0, MAC_BUF_ENTRIES, "rx_mac_buf0")?,
            DRing::new(RingKind::RxdmaBuf, 1, 1, MAC_BUF_ENTRIES, "rx_mac_buf1")?,
        ];
        let rxdma_err = DRing::new(RingKind::RxdmaDst, 0, 0, RXDMA_ERR_ENTRIES, "rxdma_err_dst")?;
        let mon_status = alloc::vec![
            DRing::new(RingKind::RxdmaMonitorStatus, 0, 0, MON_STATUS_ENTRIES, "rx_mon_status0")?,
            DRing::new(RingKind::RxdmaMonitorStatus, 0, 1, MON_STATUS_ENTRIES, "rx_mon_status1")?,
        ];
        let tx_spt = Mem::new(4096, 4096)?;
        let rx_spt = Mem::new(4096, 4096)?;
        let tx_pool = Pool::new(TX_DESCS)?;
        let rx_pool = Pool::new(RX_BUFS)?;
        let mon_pool = Pool::new(2 * MON_BUFS)?;
        // SPT: what the hardware puts into `buf_va` for each cookie.
        for i in 0..TX_DESCS {
            tx_spt.w64(8 * i, TX_TAG | i as u64);
        }
        for i in 0..RX_BUFS {
            rx_spt.w64(8 * i, RX_TAG | i as u64);
        }
        let dp = Self {
            rdp,
            wrp,
            cmem: None,
            cc_on: false,
            started: false,
            reo_up: false,
            idle,
            link_banks,
            link_posted: 0,
            sw2wbm,
            tcl,
            tx_comp,
            rx_err,
            reo_exc,
            reo_dst,
            refill,
            mac_buf,
            rxdma_err,
            mon_status,
            tx_spt,
            rx_spt,
            tx_pool,
            tx_free: (0..TX_DESCS as u16).rev().collect(),
            tx_used: alloc::vec![false; TX_DESCS],
            rx_pool,
            rx_state: alloc::vec![RX_FREE; RX_BUFS],
            rx_free: (0..RX_BUFS as u16).rev().collect(),
            mon_pool,
            mon_tp: [0; 2],
            protect: false,
            vdev: None,
            maps: Vec::new(),
            peer: None,
            retired: VecDeque::new(),
            htt_version: None,
            stats: Stats::default(),
        };
        let rings: usize = [&dp.idle, &dp.sw2wbm, &dp.tcl, &dp.tx_comp, &dp.rx_err, &dp.reo_exc, &dp.refill, &dp.rxdma_err]
            .iter()
            .map(|r| r.bytes())
            .sum::<usize>()
            + dp.reo_dst.iter().chain(dp.mac_buf.iter()).chain(dp.mon_status.iter()).map(DRing::bytes).sum::<usize>();
        let links: usize = dp.link_banks.iter().map(|m| m.len).sum();
        let total = rings + links + dp.tx_pool.bytes() + dp.rx_pool.bytes() + dp.mon_pool.bytes() + 4 * 4096;
        log(format!(
            "DP: allocated {} KiB: rings {} KiB, {} link descriptors in {} banks at {}, TX {} x 2 KiB, RX {} x 2 KiB (first chunk {:#x}), SPT TX {:#x} RX {:#x}, rdp {:#x} wrp {:#x}",
            total / 1024,
            rings / 1024,
            LINK_DESC_COUNT,
            LINK_BANKS,
            dp.link_banks.iter().map(|m| format!("{:#x}", m.phys)).collect::<Vec<_>>().join("/"),
            TX_DESCS,
            RX_BUFS,
            dp.rx_pool.phys(0),
            dp.tx_spt.phys,
            dp.rx_spt.phys,
            dp.rdp.phys,
            dp.wrp.phys
        ));
        Ok(dp)
    }

    /// CMEM window from QMI `target_cap.dev_mem[0]` (Linux
    /// `ab->qmi.dev_mem[ATH12K_QMI_DEVMEM_CMEM_INDEX]`). Without it cookie
    /// conversion stays off and buffers are found by cookie and physical
    /// address instead. Call before [`Dp::start`].
    pub fn set_cmem(&mut self, start: u64, size: u64) {
        self.cmem = (start != 0 && start <= u64::from(u32::MAX)).then_some((start as u32, size));
    }

    /// `ath12k_dp_setup`: WBM idle link ring + link descriptors, CMEM PPT,
    /// UMAC common rings, REO hash routing, DSCP→TID maps, RX buffers on the
    /// refill ring. After the copy engines, before HTC.
    pub fn start(&mut self, bar: &Bar, log: &mut impl FnMut(String)) -> Result<(), String> {
        // 1. WBM idle link ring and its link descriptors (ath12k_wbm_idle_ring_setup,
        //    ath12k_dp_link_desc_setup; ring mode, no scatter list: 64 KiB < 2 MiB).
        let writes = self.idle.program(bar, RingKind::WbmIdleLink, 0, &self.rdp)?;
        let capacity = self.idle.r.geom.num_entries - 1;
        let mut posted = 0u32;
        'banks: for b in 0..self.link_banks.len() {
            for i in 0..LINK_DESC_PER_BANK {
                if posted >= capacity {
                    break 'banks;
                }
                let paddr = self.link_banks[b].phys + (i * proto::LINK_DESC_SIZE) as u64;
                let entry = proto::idle_link_entry(paddr, proto::link_desc_cookie(i as u32, b as u32));
                self.idle.push(&entry);
                posted += 1;
            }
        }
        self.idle.r.publish(bar, None);
        self.link_posted = posted;
        log(format!(
            "DP: WBM idle link ring {} at {:#x}: {} entries, {} register writes, {} link descriptors posted (rbm {}), HP {} words via {}",
            self.idle.id,
            self.idle.r.mem.phys,
            self.idle.r.geom.num_entries,
            writes,
            posted,
            proto::RBM_WBM_DEV0_IDLE_DESC_LIST,
            self.idle.r.host,
            self.idle.where_host()
        ));

        // 2. Cookie conversion: PPT entries in CMEM (ath12k_dp_cmem_init).
        match self.cmem {
            Some((base, size)) => {
                let tx = proto::ppt_entry(self.tx_spt.phys);
                let rx = proto::ppt_entry(self.rx_spt.phys);
                let (tx_at, rx_at) = (base + 4 * u32::from(TX_PPT), base + 4 * u32::from(RX_PPT));
                bar.write32(tx_at, tx);
                bar.write32(rx_at, rx);
                log(format!(
                    "DP: CMEM {base:#x} (+{size:#x}): PPT[{TX_PPT}] = {tx:#x} (TX SPT {:#x}, reads {:#x}), PPT[{RX_PPT}] = {rx:#x} (RX SPT {:#x}, reads {:#x})",
                    self.tx_spt.phys,
                    bar.read32(tx_at),
                    self.rx_spt.phys,
                    bar.read32(rx_at)
                ));
            }
            None => log(String::from(
                "DP: no CMEM window from QMI: cookie conversion stays off, buffers are found by cookie/address",
            )),
        }

        // 3. ath12k_dp_srng_common_setup (the rings used here).
        let mut lines = Vec::new();
        for (ring, kind, num) in [
            (&self.sw2wbm, RingKind::Sw2WbmRelease, 0u8),
            (&self.tcl, RingKind::TclData, 0),
            (&self.tx_comp, RingKind::Wbm2SwRelease, 0),
            (&self.rx_err, RingKind::Wbm2SwRelease, 3),
            (&self.reo_exc, RingKind::ReoException, 0),
        ] {
            let n = ring.program(bar, kind, num, &self.rdp)?;
            lines.push(format!(
                "{} {} x{} @{:#x} ({n} writes, host ptr {})",
                ring.id,
                ring.name,
                ring.r.geom.num_entries,
                ring.r.mem.phys,
                ring.where_host()
            ));
        }
        log(format!("DP: UMAC rings programmed: {}", lines.join(", ")));

        // ath12k_wifi7_hal_reo_hw_setup.
        let gen_en = bar.read32(REO1_GEN_ENABLE);
        bar.write32(REO1_GEN_ENABLE, gen_en | REO1_GEN_AGING_LIST_ENABLE | REO1_GEN_AGING_FLUSH_ENABLE);
        let misc = bar.read32(REO1_MISC_CTRL);
        // Fragment and BAR destination ring = REO2SW0 (ring id 0).
        let misc_new = misc & !REO1_MISC_FRAG_BAR_MASK;
        bar.write32(REO1_MISC_CTRL, misc_new);
        for (reg, us) in REO1_AGING_THRESH.iter().zip(REO_AGING_US) {
            bar.write32(*reg, us);
        }
        bar.write32(REO1_DEST_RING_CTRL_IX_2, proto::REO_RING_HASH_MAP);
        bar.write32(REO1_DEST_RING_CTRL_IX_3, proto::REO_RING_HASH_MAP);
        log(format!(
            "DP: REO setup: GEN_ENABLE {gen_en:#x} -> {:#x}, MISC_CTRL {misc:#x} -> {misc_new:#x}, aging 100/100/100/40 ms, hash map {:#x} (IX_2 reads {:#x}, IX_3 {:#x})",
            bar.read32(REO1_GEN_ENABLE),
            proto::REO_RING_HASH_MAP,
            bar.read32(REO1_DEST_RING_CTRL_IX_2),
            bar.read32(REO1_DEST_RING_CTRL_IX_3)
        ));

        // 4. DSCP→TID maps (ath12k_wifi7_hal_tx_set_dscp_tid_map, all 32 tables).
        let words = dscp_tid_words();
        for id in 0..DSCP_TID_MAP_TABLES {
            let ctrl = bar.read32(TCL1_RING_CMN_CTRL) | TCL1_CMN_CTRL_DSCP_TID_MAP_PROG_EN;
            bar.write32(TCL1_RING_CMN_CTRL, ctrl);
            let base = TCL1_RING_DSCP_TID_MAP + 4 * id * (words.len() as u32);
            for (k, w) in words.iter().enumerate() {
                bar.write32(base + 4 * k as u32, *w);
            }
            let ctrl = bar.read32(TCL1_RING_CMN_CTRL) & !TCL1_CMN_CTRL_DSCP_TID_MAP_PROG_EN;
            bar.write32(TCL1_RING_CMN_CTRL, ctrl);
        }
        log(format!("DP: DSCP->TID maps: 32 tables of {words:08x?} (TID = DSCP >> 3)"));

        // 5. ath12k_dp_rx_alloc / ath12k_dp_rxdma_buf_setup: RX buffers on the
        //    refill ring, status buffers on the monitor status rings (LMAC
        //    rings: memory + wrp only; HTT tells the firmware later).
        let n = self.refill_rx(bar);
        for m in 0..2 {
            for i in 0..MON_BUFS {
                let idx = m * MON_BUFS + i;
                let e = BufferAddr { paddr: self.mon_pool.phys(idx), rbm: proto::RX_BUF_RBM, cookie: idx as u32 }.encode();
                self.mon_status[m].push(&e);
            }
            self.mon_status[m].r.publish(bar, Some(&self.wrp));
            self.mon_tp[m] = self.mon_status[m].r.device(&self.rdp);
        }
        log(format!(
            "DP: RX: {} buffers posted on refill ring {} ({} entries @{:#x}, HP in wrp {:#x}); mac buf rings {}/{} x{} @{:#x}/{:#x}; RXDMA error ring {} x{} @{:#x}; monitor status rings {}/{} with {} buffers each",
            n,
            self.refill.id,
            self.refill.r.geom.num_entries,
            self.refill.r.mem.phys,
            self.wrp.phys,
            self.mac_buf[0].id,
            self.mac_buf[1].id,
            MAC_BUF_ENTRIES,
            self.mac_buf[0].r.mem.phys,
            self.mac_buf[1].r.mem.phys,
            self.rxdma_err.id,
            RXDMA_ERR_ENTRIES,
            self.rxdma_err.r.mem.phys,
            self.mon_status[0].id,
            self.mon_status[1].id,
            MON_BUFS
        ));
        self.started = true;
        Ok(())
    }

    /// Between WMI SERVICE_READY and WMI INIT: cookie conversion registers
    /// (`ath12k_wifi7_hal_cc_config`) and REO2SW1..8 (`ath12k_dp_rx_pdev_reo_setup`).
    pub fn after_service_ready(&mut self, bar: &Bar, log: &mut impl FnMut(String)) -> Result<(), String> {
        if !self.started {
            return Err(String::from("DP: after_service_ready before start"));
        }
        if let Some((base, _)) = self.cmem {
            bar.write32(proto::REO1_SW_COOKIE_CFG0, base);
            bar.write32(proto::REO1_SW_COOKIE_CFG1, proto::REO1_SW_COOKIE_CFG1_VALUE);
            bar.write32(proto::WBM_SW_COOKIE_CFG0, base);
            bar.write32(proto::WBM_SW_COOKIE_CFG1, proto::WBM_SW_COOKIE_CFG1_VALUE);
            let cfg2 = bar.read32(proto::WBM_SW_COOKIE_CFG2);
            bar.write32(proto::WBM_SW_COOKIE_CFG2, cfg2 | proto::WBM_SW_COOKIE_CFG2_SET);
            let conv = bar.read32(proto::WBM_SW_COOKIE_CONVERT_CFG);
            bar.write32(proto::WBM_SW_COOKIE_CONVERT_CFG, conv | proto::WBM_SW_COOKIE_CONVERT_SET);
            self.cc_on = true;
            log(format!(
                "DP: cookie conversion on: REO CFG0 {:#x} CFG1 {:#x}, WBM CFG0 {:#x} CFG1 {:#x}, CFG2 {cfg2:#x} -> {:#x}, CONVERT {conv:#x} -> {:#x}",
                bar.read32(proto::REO1_SW_COOKIE_CFG0),
                bar.read32(proto::REO1_SW_COOKIE_CFG1),
                bar.read32(proto::WBM_SW_COOKIE_CFG0),
                bar.read32(proto::WBM_SW_COOKIE_CFG1),
                bar.read32(proto::WBM_SW_COOKIE_CFG2),
                bar.read32(proto::WBM_SW_COOKIE_CONVERT_CFG)
            ));
        } else {
            log(String::from("DP: cookie conversion registers not written (no CMEM)"));
        }
        let mut lines = Vec::new();
        for (i, ring) in self.reo_dst.iter().enumerate() {
            let n = ring.program(bar, RingKind::ReoDst, i as u8, &self.rdp)?;
            lines.push(format!("{}@{:#x}({n})", ring.id, ring.r.mem.phys));
        }
        self.reo_up = true;
        log(format!("DP: REO2SW1..8 programmed, {REO_DST_ENTRIES} entries each: {}", lines.join(" ")));
        Ok(())
    }

    /// HTT messages after WMI READY, in order: VERSION_REQ (then wait for
    /// VERSION_CONF before the rest — Linux does), SRING_SETUP of rings 160,
    /// 161, 169, 186, 185, 193, RX_RING_SELECTION_CFG of 161 and 169
    /// (`ath12k_dp_rx_htt_setup`). [`Dp::describe_htt_setup`] says the same
    /// in words for the log.
    pub fn htt_setup_messages(&self) -> Vec<Vec<u8>> {
        let mut out = alloc::vec![proto::htt_version_req().to_vec()];
        for (name, ring) in self.lmac_rings() {
            if let Some(m) = self.htt_srng(name, ring) {
                out.push(m);
            }
        }
        for name in ["rx_mac_buf0", "rx_mac_buf1"] {
            if let Some(cfg) = proto::wcn7850_ring(name).and_then(|r| proto::htt_rx_ring_selection_wcn7850(r).ok()) {
                out.push(cfg.encode().to_vec());
            }
        }
        out
    }

    fn lmac_rings(&self) -> [(&'static str, &DRing); 6] {
        [
            ("rx_refill", &self.refill),
            ("rx_mac_buf0", &self.mac_buf[0]),
            ("rx_mac_buf1", &self.mac_buf[1]),
            ("rxdma_err_dst", &self.rxdma_err),
            ("rx_mon_status0", &self.mon_status[0]),
            ("rx_mon_status1", &self.mon_status[1]),
        ]
    }

    /// SRING_SETUP with Linux's thresholds and no MSI (as Linux for the
    /// RXDMA rings of WCN7850, which are in no interrupt group).
    fn htt_srng(&self, name: &str, ring: &DRing) -> Option<Vec<u8>> {
        let def = proto::wcn7850_ring(name)?;
        if def.hw_ring_id != u16::from(ring.id) {
            return None;
        }
        let (hp, tp) = proto::lmac_hp_tp_addrs(def, self.rdp.phys, self.wrp.phys)?;
        let cmd = proto::htt_srng_setup_for(def, ring.r.geom.num_entries, ring.r.mem.phys, hp, tp, 0, 0).ok()?;
        Some(cmd.encode().to_vec())
    }

    /// The HTT setup in words, for the log (call once when sending).
    pub fn describe_htt_setup(&self) -> String {
        let mut parts = Vec::new();
        for (name, ring) in self.lmac_rings() {
            let Some(def) = proto::wcn7850_ring(name) else { continue };
            let (hp, tp) = proto::lmac_hp_tp_addrs(def, self.rdp.phys, self.wrp.phys).unwrap_or((0, 0));
            let (htt_id, pdev) = match def.setup {
                proto::RingSetup::Htt { ring_id, pdev_id, .. } => (ring_id, pdev_id),
                proto::RingSetup::Registers => (0xff, 0xff),
            };
            let ok = if self.htt_srng(name, ring).is_some() { "" } else { " NOT BUILT" };
            parts.push(format!(
                "{} (htt ring {htt_id} pdev {pdev}) base {:#x} x{} hp@{hp:#x} tp@{tp:#x}{ok}",
                ring.id,
                ring.r.mem.phys,
                ring.r.geom.num_entries
            ));
        }
        format!(
            "HTT setup: VERSION_REQ, SRING_SETUP {}, RX ring selection for 161/169 (buffer 2048, payload at 400, data+BAR)",
            parts.join("; ")
        )
    }

    /// Feed one HTT payload (HTC header removed).
    pub fn on_htt(&mut self, payload: &[u8], log: &mut impl FnMut(String)) -> HttNote {
        match proto::parse_htt_t2h(payload) {
            Ok(proto::HttT2h::VersionConf { major, minor }) => {
                self.htt_version = Some((major, minor));
                if major == proto::HTT_TARGET_VERSION_MAJOR {
                    log(format!("HTT: target version {major}.{minor}"));
                } else {
                    log(format!(
                        "HTT: target version {major}.{minor}, but the host speaks major {} (Linux refuses to go on)",
                        proto::HTT_TARGET_VERSION_MAJOR
                    ));
                }
                HttNote::Version { major, minor }
            }
            Ok(proto::HttT2h::PeerMap(m)) => {
                log(format!(
                    "HTT: PEER_MAP (type {:#x}) vdev {} peer_id {} mac {} hw_peer_id (AST index) {} AST hash {:#x}",
                    m.msg_type,
                    m.vdev_id,
                    m.peer_id,
                    mac_str(&m.mac),
                    m.hw_peer_id,
                    m.ast_hash
                ));
                self.maps.retain(|e| e.peer_id != m.peer_id);
                if self.maps.len() >= 32 {
                    self.maps.remove(0);
                }
                self.maps.push(MapEntry {
                    vdev_id: m.vdev_id,
                    peer_id: m.peer_id,
                    mac: m.mac,
                    hw_peer_id: m.hw_peer_id,
                    ast_hash: m.ast_hash,
                });
                HttNote::PeerMap { peer_id: m.peer_id, mac: m.mac, ast_hash: m.ast_hash }
            }
            Ok(proto::HttT2h::PeerUnmap { vdev_id, peer_id, mac }) => {
                log(format!(
                    "HTT: PEER_UNMAP vdev {vdev_id} peer_id {peer_id}{}",
                    mac.map(|m| format!(" mac {}", mac_str(&m))).unwrap_or_default()
                ));
                self.maps.retain(|e| e.peer_id != peer_id);
                HttNote::PeerUnmap { peer_id }
            }
            Ok(proto::HttT2h::Other { msg_type }) => {
                self.stats.htt_other += 1;
                if first(&mut self.stats.l_htt) {
                    log(format!("HTT: message type {msg_type:#x} ({} bytes) ignored", payload.len()));
                }
                HttNote::Other(msg_type)
            }
            Err(e) => {
                self.stats.htt_other += 1;
                if first(&mut self.stats.l_htt) {
                    log(format!("HTT: {}-byte message does not parse: {e:?}", payload.len()));
                }
                HttNote::Other(payload.first().copied().unwrap_or(0xff))
            }
        }
    }

    /// After WMI vdev create: TCL bank 0 for a station vdev with native wifi
    /// encapsulation, AddrY search, index lookup, vdev id check
    /// (`ath12k_dp_vdev_tx_attach`). The vdev params TX_ENCAP_TYPE and
    /// RX_DECAP_TYPE must be 1 (native wifi).
    pub fn vdev_ready(&mut self, bar: &Bar, vdev_id: u32, mac: [u8; 6], log: &mut impl FnMut(String)) -> Result<(), String> {
        let id = u8::try_from(vdev_id).map_err(|_| format!("DP: vdev id {vdev_id} does not fit TCL"))?;
        let bank = 0u8;
        let value = proto::TxBankConfig::station(proto::EncapType::NativeWifi).value();
        let reg = proto::tcl_bank_register(bank);
        bar.write32(reg, value);
        // pdev id 0: WCN7850 is single_pdev_only (Linux sets pdevs[0].pdev_id = 0).
        let metadata = proto::vdev_tcl_metadata(id, 0);
        log(format!(
            "DP: vdev {id} ({}) TX: bank {bank} register {reg:#x} = {value:#x} (reads {:#x}), TCL metadata {metadata:#06x}, native wifi",
            mac_str(&mac),
            bar.read32(reg)
        ));
        self.vdev = Some(Vdev { id, bank, metadata });
        Ok(())
    }

    /// After PEER_MAP of the access point: a REO queue descriptor for every
    /// TID 0..=16 (BA window 1, SSN 0, no PN check — Linux
    /// `ath12k_dp_peer_setup`). Returns `(tid, qdesc address, ba_window)` for
    /// each WMI `PEER_REORDER_QUEUE_SETUP` (with ba_window_size_valid = 1).
    pub fn peer_setup(&mut self, peer_id: u16, mac: [u8; 6], log: &mut impl FnMut(String)) -> Result<Vec<(u32, u64, u32)>, String> {
        if let Some(old) = self.peer.take() {
            log(format!("DP: peer {} replaced by {peer_id}", old.peer_id));
            self.retire(old);
        }
        let map = self.maps.iter().find(|e| e.peer_id == peer_id).copied();
        let (ast_idx, ast_hash) = match map {
            Some(m) => {
                if m.mac != mac {
                    log(format!(
                        "DP: PEER_MAP of peer {peer_id} named {} (vdev {}), setup names {}",
                        mac_str(&m.mac),
                        m.vdev_id,
                        mac_str(&mac)
                    ));
                }
                (m.hw_peer_id, m.ast_hash)
            }
            None => {
                log(format!("DP: no PEER_MAP seen for peer {peer_id}: AST index/hash 0 (TX may be dropped)"));
                (0, 0)
            }
        };
        const QOS_SIZE: usize = proto::REO_QDESC_SIZE + 3 * proto::REO_QDESC_EXT_SIZE;
        let qdesc = Mem::new(16 * QOS_SIZE + proto::REO_QDESC_SIZE, 4096)?;
        let mut out = Vec::new();
        let mut buf = [0u8; QOS_SIZE];
        for tid in 0..=proto::NON_QOS_TID {
            let at = usize::from(tid) * QOS_SIZE;
            let n = proto::reo_qdesc_encode(&mut buf, tid, 1, 0, false).map_err(|e| format!("DP: REO queue TID {tid}: {e:?}"))?;
            qdesc.put(at, &buf[..n]);
            out.push((u32::from(tid), qdesc.phys + at as u64, 1));
        }
        log(format!(
            "DP: peer {peer_id} {} (AST index {ast_idx}, hash {ast_hash:#x}): REO queues TID 0..15 at {:#x} + 512*tid, TID 16 at {:#x}, BA window 1",
            mac_str(&mac),
            qdesc.phys,
            qdesc.phys + 16 * QOS_SIZE as u64
        ));
        self.peer = Some(Peer { peer_id, mac, ast_idx, ast_hash, qdesc, extra: Vec::new() });
        Ok(out)
    }

    /// A block-ack agreement for `tid` (window 1..=256): a fresh queue
    /// descriptor (REO caches the old one; without a REO command ring it is
    /// not rewritten in place). Returns what WMI `PEER_REORDER_QUEUE_SETUP`
    /// must carry. Optional: declining ADDBA works too.
    pub fn rx_ba_setup(&mut self, tid: u8, ba_window: u32, ssn: u16, log: &mut impl FnMut(String)) -> Result<(u32, u64, u32), String> {
        let peer = self.peer.as_mut().ok_or_else(|| String::from("DP: no peer"))?;
        if tid >= proto::NON_QOS_TID || ba_window == 0 || ba_window > 256 {
            return Err(format!("DP: BA tid {tid} window {ba_window} not supported (tid < 16, window 1..=256)"));
        }
        let mem = Mem::new(4096, 4096)?;
        let mut buf = [0u8; proto::REO_QDESC_SIZE + 3 * proto::REO_QDESC_EXT_SIZE];
        let n = proto::reo_qdesc_encode(&mut buf, tid, ba_window, ssn & 0xfff, false).map_err(|e| format!("DP: {e:?}"))?;
        mem.put(0, &buf[..n]);
        let phys = mem.phys;
        peer.extra.push(mem);
        log(format!("DP: BA tid {tid} window {ba_window} ssn {ssn}: REO queue at {phys:#x}"));
        Ok((u32::from(tid), phys, ba_window))
    }

    fn retire(&mut self, peer: Peer) {
        self.retired.push_back(peer.qdesc);
        self.retired.extend(peer.extra);
        while self.retired.len() > RETIRED_MAX {
            self.retired.pop_front();
        }
    }

    /// The access point left (peer deleted).
    pub fn peer_gone(&mut self) {
        if let Some(old) = self.peer.take() {
            self.retire(old);
        }
        self.protect = false;
    }

    /// TX sets the 802.11 protected bit (as mac80211 does for frames the
    /// card encrypts with an installed key). Set after the pairwise key is
    /// installed; [`Dp::peer_gone`] clears it.
    pub fn set_protect(&mut self, on: bool) {
        self.protect = on;
    }

    /// Queue one 802.11 data frame (protected bit per [`Dp::set_protect`]).
    /// Errors starting with "busy" mean "try later".
    pub fn tx(&mut self, bar: &Bar, frame: &[u8], log: &mut impl FnMut(String)) -> Result<(), String> {
        let protect = self.protect;
        self.tx_with(bar, frame, protect, log)
    }

    /// Queue one 802.11 data frame: native wifi for TCL (QoS control taken
    /// out, TID from it — `ath12k_dp_tx_encap_nwifi`); `protect` = the card
    /// encrypts it (station `TxOpts::hw_key.is_some()`).
    pub fn tx_with(&mut self, bar: &Bar, frame: &[u8], protect: bool, log: &mut impl FnMut(String)) -> Result<(), String> {
        if !self.started {
            return Err(String::from("DP not started"));
        }
        let Some(vdev) = self.vdev.as_ref() else { return Err(String::from("DP: no vdev")) };
        let Some(peer) = self.peer.as_ref() else { return Err(String::from("DP: no access point peer yet")) };
        if frame.len() < 24 {
            return Err(format!("DP: {}-byte frame is too short", frame.len()));
        }
        let (fc0, fc1) = (frame[0], frame[1]);
        if (fc0 >> 2) & 3 != 2 {
            return Err(format!("DP: frame control {fc0:#04x} is not a data frame (management goes over WMI)"));
        }
        if fc1 & 0x40 != 0 {
            return Err(String::from("DP: frame already protected (software crypto is not supported in native wifi)"));
        }
        let hdr_len = 24 + if fc1 & 3 == 3 { 6 } else { 0 };
        let qos = fc0 & 0x80 != 0;
        let qos_len = if qos { 2 } else { 0 };
        if frame.len() < hdr_len + qos_len {
            return Err(String::from("DP: frame shorter than its header"));
        }
        // Linux ath12k_dp_tx_get_tid: the QoS TID, else HAL_DESC_REO_NON_QOS_TID
        // (16), which the 4-bit TCL field turns into 0.
        let tid = if qos { frame[hdr_len] & 0x0f } else { 0 };
        let body = &frame[hdr_len + qos_len..];
        let len = hdr_len + body.len();
        if len > SLOT {
            return Err(format!("DP: {len}-byte frame does not fit a TX buffer"));
        }
        if self.tcl.src_free(&self.rdp) == 0 {
            self.stats.tx_busy += 1;
            return Err(String::from("busy: TCL ring full"));
        }
        let Some(idx) = self.tx_free.pop() else {
            self.stats.tx_busy += 1;
            return Err(format!("busy: all {TX_DESCS} TX buffers in flight"));
        };
        let idx = usize::from(idx);
        let mut hdr = [0u8; 30];
        hdr[..hdr_len].copy_from_slice(&frame[..hdr_len]);
        hdr[0] &= !0x80; // QoS data -> data
        if protect {
            hdr[1] |= 0x40;
        }
        let (mem, off) = self.tx_pool.loc(idx);
        mem.put(off, &hdr[..hdr_len]);
        mem.put(off + hdr_len, body);
        let paddr = self.tx_pool.phys(idx);
        let ctx = proto::StaTxContext {
            bank_id: vdev.bank,
            tcl_metadata: vdev.metadata,
            vdev_id: vdev.id,
            pmac_id: 0,
            ast_idx: peer.ast_idx,
            ast_hash: peer.ast_hash,
        };
        let cookie = proto::cc_cookie(TX_PPT, idx as u16);
        let cmd = match proto::TclDataCmd::new(&ctx, 0, paddr, len, cookie, tid) {
            Ok(cmd) => cmd,
            Err(e) => {
                self.tx_free.push(idx as u16);
                return Err(format!("DP: TCL command: {e:?}"));
            }
        };
        self.tx_used[idx] = true;
        self.tcl.push(&cmd.encode());
        self.tcl.r.publish(bar, Some(&self.wrp));
        self.stats.tx_queued += 1;
        self.stats.tx_bytes += len as u64;
        if first(&mut self.stats.l_tx) {
            log(format!(
                "DP: TX #{} {len} bytes tid {tid}{} buf {idx} @{paddr:#x} cookie {cookie:#x} bank {} meta {:#06x} vdev {} AST {}/{:#x}, TCL HP {} TP {}",
                self.stats.tx_queued,
                if protect { " protected" } else { "" },
                ctx.bank_id,
                ctx.tcl_metadata,
                ctx.vdev_id,
                ctx.ast_idx,
                ctx.ast_hash,
                self.tcl.r.host,
                self.tcl.r.device(&self.rdp)
            ));
        }
        Ok(())
    }

    /// Reap TX completions, take received frames, drain the error rings,
    /// refill RX buffers.
    pub fn poll(&mut self, bar: &Bar, out: &mut Vec<RxFrame>, log: &mut impl FnMut(String)) {
        if !self.started {
            return;
        }
        self.poll_tx(bar, log);
        if self.reo_up {
            for r in 0..REO_DST_RINGS {
                let entries = self.reo_dst[r].take32(bar, &self.rdp, &self.wrp, &mut self.stats.l_garbage, log);
                for e in entries {
                    self.on_reo_dst(&e, out, log);
                }
            }
        }
        let links_before = self.stats.link_returned;
        self.poll_reo_exception(bar, log);
        self.poll_wbm_err(bar, out, log);
        self.poll_rxdma_err(bar, log);
        if self.stats.link_returned != links_before {
            self.sw2wbm.r.publish(bar, None);
        }
        self.poll_mon_status(bar, log);
        let n = self.refill_rx(bar);
        self.stats.refilled += n as u64;
    }

    // ───────────────────────────── TX completions ─────────────────────────────

    /// WBM2SW0 (`ath12k_wifi7_dp_tx_completion_handler`).
    fn poll_tx(&mut self, bar: &Bar, log: &mut impl FnMut(String)) {
        let entries = self.tx_comp.take32(bar, &self.rdp, &self.wrp, &mut self.stats.l_garbage, log);
        for e in entries {
            let Some(c) = TxCompletion::decode(&e) else { continue };
            let idx = if c.cc_done && c.buf_va & TAG_MASK == TX_TAG {
                Some((c.buf_va & 0xffff) as usize)
            } else {
                let (ppt, spt) = proto::cc_split(c.cookie());
                (ppt == TX_PPT).then_some(usize::from(spt))
            };
            let Some(idx) = idx.filter(|&i| i < TX_DESCS && self.tx_used[i]) else {
                self.stats.tx_bad_cookie += 1;
                if first(&mut self.stats.l_cookie) {
                    log(format!(
                        "DP: TX completion with unknown buffer (cc {} va {:#x} cookie {:#x} source {} status {}, words {:08x?})",
                        c.cc_done,
                        c.buf_va,
                        c.cookie(),
                        c.release_source,
                        c.status,
                        words8(&e)
                    ));
                }
                continue;
            };
            self.tx_used[idx] = false;
            self.tx_free.push(idx as u16);
            self.stats.tx_done += 1;
            if c.wbm_internal_error {
                self.stats.tx_wbm_err += 1;
            }
            match c.release_source {
                proto::REL_SRC_TQM => self.stats.tx_tqm[usize::from(c.status & 15)] += 1,
                proto::REL_SRC_FW => self.stats.tx_fw[usize::from(c.status & 7)] += 1,
                _ => {}
            }
            let acked = c.acked();
            if acked {
                self.stats.tx_acked += 1;
            }
            let show = if acked { first(&mut self.stats.l_comp) } else { first(&mut self.stats.l_comp_fail) };
            if show {
                log(format!(
                    "DP: TX done buf {idx}: {} (source {}, {} {}), tries {}, ack rssi {}, peer {} tid {}{}",
                    if acked { "acked" } else { "NOT acked" },
                    rel_src_name(c.release_source),
                    if c.release_source == proto::REL_SRC_FW { "htt status" } else { "reason" },
                    status_name(c.release_source, c.status),
                    c.transmit_count,
                    c.ack_rssi,
                    c.peer_id,
                    c.tid,
                    if c.cc_done { "" } else { " (no cookie conversion)" }
                ));
            }
        }
    }

    // ───────────────────────────── RX ─────────────────────────────

    /// RX buffer index from what the hardware handed back: the SPT value
    /// (`buf_va`), else the cookie, checked against the physical address.
    fn rx_index(&mut self, va: Option<u64>, ba: &BufferAddr, log: &mut impl FnMut(String)) -> Option<usize> {
        let by_va = va.filter(|v| v & TAG_MASK == RX_TAG).map(|v| (v & 0xffff) as usize);
        let by_cookie = {
            let (ppt, spt) = proto::cc_split(ba.cookie);
            (ppt == RX_PPT && usize::from(spt) < RX_BUFS).then_some(usize::from(spt))
        };
        let by_addr = if ba.paddr != 0 { self.rx_pool.index_of(ba.paddr) } else { None };
        let idx = by_va.or(by_cookie).or(by_addr).filter(|&i| i < RX_BUFS);
        let consistent = match (idx, by_addr) {
            (Some(i), Some(a)) => i == a,
            _ => true,
        };
        if idx.is_none() || !consistent {
            self.stats.rx_bad_cookie += 1;
            if first(&mut self.stats.l_cookie) {
                log(format!(
                    "DP: RX buffer lookup: va {va:x?} cookie {:#x} addr {:#x} rbm {} -> by va {by_va:?}, cookie {by_cookie:?}, address {by_addr:?}",
                    ba.cookie, ba.paddr, ba.rbm
                ));
            }
            return by_addr.or(idx);
        }
        idx
    }

    /// The card gave buffer `idx` back.
    fn release_rx(&mut self, idx: usize) {
        if self.rx_state[idx] != RX_POSTED {
            self.stats.rx_twice += 1;
            return;
        }
        let (mem, off) = self.rx_pool.loc(idx);
        // msdu_done must not survive into the next frame.
        mem.w32(off + RX_INFO14_OFFSET, 0);
        self.rx_state[idx] = RX_FREE;
        self.rx_free.push(idx as u16);
    }

    /// Post every free RX buffer the refill ring can take
    /// (`ath12k_dp_rx_bufs_replenish`: rbm SW1, cookie PPT/SPT).
    fn refill_rx(&mut self, bar: &Bar) -> usize {
        let mut free = self.refill.src_free(&self.rdp);
        let mut n = 0;
        while free > 0 {
            let Some(idx) = self.rx_free.pop() else { break };
            let idx = usize::from(idx);
            let e = proto::rx_refill_entry(self.rx_pool.phys(idx), proto::cc_cookie(RX_PPT, idx as u16));
            self.refill.push(&e);
            self.rx_state[idx] = RX_POSTED;
            free -= 1;
            n += 1;
        }
        if n > 0 {
            self.refill.r.publish(bar, Some(&self.wrp));
        }
        n
    }

    /// One REO2SWn entry (`ath12k_wifi7_dp_rx_process`).
    fn on_reo_dst(&mut self, e: &[u8; 32], out: &mut Vec<RxFrame>, log: &mut impl FnMut(String)) {
        let Some(d) = ReoDest::decode(e) else { return };
        let va = (d.buf_va != 0).then_some(d.buf_va);
        let Some(idx) = self.rx_index(va, &d.buf, log) else { return };
        if !d.is_routed() {
            self.stats.rx_not_routed += 1;
            if first(&mut self.stats.l_rx_drop) {
                log(format!(
                    "DP: REO dst entry (ring id {}) pushed by error {} ({}), not routing; dropped",
                    d.ring_id,
                    d.error_code,
                    reo_err_name(d.error_code)
                ));
            }
        } else if d.continuation {
            self.stats.rx_continuation += 1;
            if first(&mut self.stats.l_rx_drop) {
                log(format!("DP: RX MSDU of {} bytes continues in the next buffer; dropped", d.msdu_len));
            }
        } else if let Some(f) = self.rx_buffer(idx, d.tid, RxSrc::Routed, log) {
            out.push(f);
        }
        self.release_rx(idx);
    }

    /// Read buffer `idx` and turn it into an 802.11 frame
    /// (`ath12k_wifi7_dp_rx_process_msdu`, `ath12k_dp_rx_h_undecap`).
    fn rx_buffer(&mut self, idx: usize, tid: u8, src: RxSrc, log: &mut impl FnMut(String)) -> Option<RxFrame> {
        let (mem, off) = self.rx_pool.loc(idx);
        let mut d = [0u8; proto::RX_DESC_SIZE];
        mem.get(off, &mut d);
        let desc = RxDesc::parse(&d)?;
        if !desc.msdu_done {
            self.stats.rx_not_done += 1;
            if first(&mut self.stats.l_rx_drop) {
                log(format!("DP: RX buffer {idx}: msdu_done not set; dropped"));
            }
            return None;
        }
        if desc.has_error() {
            self.stats.rx_err_bits += 1;
            if first(&mut self.stats.l_rx_drop) {
                log(format!(
                    "DP: RX buffer {idx}: errors fcs {} decrypt {} mic {} amsdu {} overflow {} len {}/{}; dropped",
                    desc.fcs_err,
                    desc.decrypt_err,
                    desc.tkip_mic_err,
                    desc.amsdu_err,
                    desc.overflow_err,
                    desc.msdu_len_err,
                    desc.mpdu_len_err
                ));
            }
            return None;
        }
        let start = proto::RX_DESC_SIZE + usize::from(desc.l3_pad);
        let len = usize::from(desc.msdu_len);
        if len == 0 || start + len > SLOT {
            self.stats.rx_bad_len += 1;
            if first(&mut self.stats.l_rx_drop) {
                log(format!("DP: RX buffer {idx}: msdu length {len} + pad {} does not fit; dropped", desc.l3_pad));
            }
            return None;
        }
        let mut payload = alloc::vec![0u8; len];
        mem.get(off + start, &mut payload);
        let freq = freq_from_meta(le32_at(&d, RX_PHY_META_OFFSET));
        // REO2SW entries carry the TID; error-ring buffers use mpdu_start's.
        let tid = if src == RxSrc::Routed { tid } else { desc.tid };
        let decap = proto::Decap::from_bits(desc.decap);
        let built = match decap {
            proto::Decap::NativeWifi => {
                let protected = payload.get(1).is_some_and(|b| b & 0x40 != 0);
                let decrypted = (protected || desc.enc_type != proto::ENCRYPT_TYPE_OPEN) && desc.is_decrypted();
                nwifi_to_80211(&payload, tid, decrypted).map(|f| (f, decrypted))
            }
            proto::Decap::Ethernet2 | proto::Decap::Ieee8023 => {
                let bssid = self.peer.as_ref().map_or(desc.addr2, |p| p.mac);
                let seq = if desc.seq_valid { desc.seq_num } else { 0 };
                let decrypted = desc.enc_type != proto::ENCRYPT_TYPE_OPEN && desc.is_decrypted();
                eth_to_80211(&payload, decap == proto::Decap::Ieee8023, bssid, tid, seq).map(|f| (f, decrypted))
            }
            proto::Decap::Raw => {
                self.stats.rx_raw += 1;
                if first(&mut self.stats.l_rx_drop) {
                    log(format!("DP: RX buffer {idx}: raw decap ({len} bytes) not handled; dropped"));
                }
                return None;
            }
        };
        let Some((frame, decrypted)) = built else {
            self.stats.rx_bad_hdr += 1;
            if first(&mut self.stats.l_rx_drop) {
                log(format!(
                    "DP: RX buffer {idx}: {len}-byte {decap:?} MSDU has no usable header (starts {:02x?}); dropped",
                    &payload[..payload.len().min(8)]
                ));
            }
            return None;
        };
        if src == RxSrc::UnauthEapol && !is_eapol(&frame) {
            self.stats.wbm_bad += 1;
            return None;
        }
        self.stats.rx_delivered += 1;
        self.stats.rx_bytes += frame.len() as u64;
        if first(&mut self.stats.l_rx) {
            log(format!(
                "DP: RX #{} {} bytes ({decap:?}{}{}) tid {tid} seq {} freq {freq} MHz addr2 {} sw peer {} via {}",
                self.stats.rx_delivered,
                frame.len(),
                if decrypted { ", decrypted" } else { "" },
                if desc.mcast_bcast { ", group" } else { "" },
                desc.seq_num,
                frame.get(10..16).map(mac_str).unwrap_or_default(),
                desc.sw_peer_id,
                match src {
                    RxSrc::Routed => "REO",
                    RxSrc::NullQueue => "WBM (no REO queue)",
                    RxSrc::UnauthEapol => "WBM (unauthorized EAPOL)",
                }
            ));
        }
        Some(RxFrame { frame, signal_dbm: 0, freq_mhz: freq, decrypted })
    }

    /// REO2SW0: MSDU buffers or MSDU link descriptors pushed by errors
    /// (`ath12k_wifi7_dp_rx_process_err`): everything is dropped as Linux
    /// drops non-fragments; buffers re-posted, link descriptors returned.
    fn poll_reo_exception(&mut self, bar: &Bar, log: &mut impl FnMut(String)) {
        let entries = self.reo_exc.take32(bar, &self.rdp, &self.wrp, &mut self.stats.l_garbage, log);
        for e in entries {
            let Some(d) = ReoDest::decode(&e) else { continue };
            self.stats.reo_exc[usize::from(d.error_code & 15)] += 1;
            if first(&mut self.stats.l_exc) {
                log(format!(
                    "DP: REO exception: {} push {} error {} ({}), tid {} msdus {} frag {}",
                    if d.buffer_type == 0 { "MSDU buffer" } else { "link descriptor" },
                    d.push_reason,
                    d.error_code,
                    reo_err_name(d.error_code),
                    d.tid,
                    d.msdu_count,
                    d.fragment
                ));
            }
            if d.buffer_type == 0 {
                let va = (d.buf_va != 0).then_some(d.buf_va);
                if let Some(idx) = self.rx_index(va, &d.buf, log) {
                    self.release_rx(idx);
                }
            } else {
                self.stats.reo_exc_link += 1;
                self.recycle_link_desc(&d.buf, log);
            }
        }
    }

    /// An MSDU link descriptor came back to the host: re-post the RX buffers
    /// it lists and return it to WBM's idle list over SW2WBM (ring 121,
    /// `ath12k_wifi7_dp_rx_link_desc_return`). HP is published by the caller.
    fn recycle_link_desc(&mut self, link: &BufferAddr, log: &mut impl FnMut(String)) {
        let found = self.link_banks.iter().enumerate().find_map(|(b, m)| {
            (link.paddr >= m.phys && link.paddr + proto::LINK_DESC_SIZE as u64 <= m.phys + m.len as u64)
                .then(|| (b, (link.paddr - m.phys) as usize))
        });
        let Some((bank, off)) = found else {
            if first(&mut self.stats.l_exc) {
                log(format!("DP: link descriptor {:#x} (cookie {:#x}) is not ours; not returned", link.paddr, link.cookie));
            }
            return;
        };
        let mut raw = [0u8; proto::LINK_DESC_SIZE];
        self.link_banks[bank].get(off, &mut raw);
        // hal_rx_msdu_link: header 4, buf_addr 8, info0 4, pn 16, then 6 x
        // (buf_addr 8, msdu info 4, msdu ext 4).
        let first_rbm = BufferAddr::from_words(le32_at(&raw, 32), le32_at(&raw, 36)).rbm;
        let ours = [proto::RBM_WBM_DEV0_IDLE_DESC_LIST, proto::RBM_SW3, proto::RX_BUF_RBM].contains(&first_rbm);
        let action = if ours {
            for i in 0..6 {
                let at = 32 + 16 * i;
                let ba = BufferAddr::from_words(le32_at(&raw, at), le32_at(&raw, at + 4));
                if ba.paddr as u32 == 0 {
                    break;
                }
                if let Some(idx) = self.rx_index(None, &ba, log) {
                    self.release_rx(idx);
                }
            }
            BM_ACT_PUT_IN_IDLE
        } else {
            BM_ACT_REL_MSDU
        };
        if self.sw2wbm.src_free(&self.rdp) == 0 {
            self.stats.link_return_full += 1;
            return;
        }
        let w = link.words();
        let info0 = u32::from(proto::REL_SRC_SW) | (action << 3) | (REL_DESC_TYPE_MSDU_LINK << 6);
        let mut entry = [0u8; 32];
        for (k, v) in [w[0], w[1], info0].iter().enumerate() {
            entry[4 * k..4 * k + 4].copy_from_slice(&v.to_le_bytes());
        }
        self.sw2wbm.push(&entry);
        self.stats.link_returned += 1;
    }

    /// WBM2SW3: buffers released by REO/RXDMA errors
    /// (`ath12k_wifi7_dp_rx_process_wbm_err`).
    fn poll_wbm_err(&mut self, bar: &Bar, out: &mut Vec<RxFrame>, log: &mut impl FnMut(String)) {
        let entries = self.rx_err.take32(bar, &self.rdp, &self.wrp, &mut self.stats.l_garbage, log);
        for e in entries {
            let Some(r) = WbmRxRelease::decode(&e) else { continue };
            if r.desc_type != 0 {
                self.stats.wbm_bad += 1;
                if first(&mut self.stats.l_wbm) {
                    log(format!("DP: WBM2SW3 entry of descriptor type {} (expected MSDU buffer); skipped", r.desc_type));
                }
                continue;
            }
            let ba = if r.cc_done {
                BufferAddr { paddr: 0, rbm: r.rbm, cookie: r.cookie }
            } else {
                BufferAddr::decode(&e).unwrap_or_default()
            };
            let va = r.cc_done.then_some(r.buf_va);
            let Some(idx) = self.rx_index(va, &ba, log) else { continue };
            let src = match (r.release_source, r.error_code) {
                (proto::REL_SRC_REO, c) => {
                    self.stats.wbm_reo[usize::from(c & 15)] += 1;
                    (c == proto::REO_ERR_QUEUE_DESC_ADDR_ZERO).then_some(RxSrc::NullQueue)
                }
                (proto::REL_SRC_RXDMA, c) => {
                    self.stats.wbm_rxdma[usize::from(c & 31)] += 1;
                    (c == RXDMA_ECODE_UNAUTH_WDS).then_some(RxSrc::UnauthEapol)
                }
                _ => None,
            };
            // Linux looks only at "error detected" pushes.
            let src = src.filter(|_| r.push_reason == 0 && !r.continuation);
            if first(&mut self.stats.l_wbm) {
                log(format!(
                    "DP: WBM2SW3: {} error {} ({}), push {}, rbm {}, buf {idx}{}",
                    rel_src_name(r.release_source),
                    r.error_code,
                    if r.release_source == proto::REL_SRC_REO {
                        reo_err_name(r.error_code)
                    } else {
                        rxdma_err_name(r.error_code)
                    },
                    r.push_reason,
                    r.rbm,
                    if src.is_some() { ", delivered as Linux does" } else { ", dropped" }
                ));
            }
            if let Some(src) = src {
                if let Some(f) = self.rx_buffer(idx, 0, src, log) {
                    self.stats.wbm_delivered += 1;
                    out.push(f);
                }
            }
            self.release_rx(idx);
        }
    }

    /// RXDMA error destination (186, LMAC): Linux never services it outside
    /// monitor mode; if entries appear, recycle what they point at.
    fn poll_rxdma_err(&mut self, bar: &Bar, log: &mut impl FnMut(String)) {
        let entries = self.rxdma_err.take32(bar, &self.rdp, &self.wrp, &mut self.stats.l_garbage, log);
        for e in entries {
            self.stats.rxdma_err += 1;
            let ba = BufferAddr::decode(&e).unwrap_or_default();
            if first(&mut self.stats.l_rxdma) {
                log(format!(
                    "DP: RXDMA error ring entry: addr {:#x} rbm {} cookie {:#x}, words {:08x?}",
                    ba.paddr,
                    ba.rbm,
                    ba.cookie,
                    words8(&e)
                ));
            }
            if self.rx_pool.index_of(ba.paddr).is_some() {
                if let Some(idx) = self.rx_index(None, &ba, log) {
                    self.release_rx(idx);
                }
            } else {
                self.recycle_link_desc(&ba, log);
            }
        }
    }

    /// Monitor status rings: no filter is set for them; if the card takes
    /// buffers anyway, give them back unread.
    fn poll_mon_status(&mut self, bar: &Bar, log: &mut impl FnMut(String)) {
        for m in 0..2 {
            let Some(tp) = self.mon_status[m].device_ptr(&self.rdp) else { continue };
            if tp == self.mon_tp[m] {
                continue;
            }
            let geom = self.mon_status[m].r.geom;
            let mut at = self.mon_tp[m];
            let mut n = 0;
            while at != tp && n < geom.num_entries {
                let mut e = [0u8; 8];
                self.mon_status[m].r.mem.get(geom.byte_offset(at), &mut e);
                self.mon_status[m].push(&e);
                at = geom.next(at);
                n += 1;
            }
            self.mon_tp[m] = tp;
            self.mon_status[m].r.publish(bar, Some(&self.wrp));
            self.stats.mon_reposted += u64::from(n);
            if first(&mut self.stats.l_mon) {
                log(format!("DP: monitor status ring {} used {n} buffers; re-posted unread", self.mon_status[m].id));
            }
        }
    }

    /// One line of ring pointers ("host/device" in entries) and counters
    /// for `ath12k diag`.
    pub fn describe(&self) -> String {
        let s = &self.stats;
        let reo: Vec<String> = self.reo_dst.iter().map(|r| r.ptrs(&self.rdp)).collect();
        let tqm_fail: u64 = s.tx_tqm.iter().skip(1).sum();
        let fw_fail: u64 = s.tx_fw.iter().skip(1).sum();
        let exc: u64 = s.reo_exc.iter().sum();
        let wbm_reo: u64 = s.wbm_reo.iter().sum();
        let wbm_rxdma: u64 = s.wbm_rxdma.iter().sum();
        format!(
            "DP: tcl {} comp {} | reo {} exc {} rxerr {} rxdma-err {} refill {} (free {} posted {}) sw2wbm {} idle {} | tx {} queued {} done {} acked {} B (tqm fail {:?} fw fail {:?} wbm-err {} busy {} badcookie {} inflight {}) | rx {} ({} B, via wbm {}) drop: notrouted {} notdone {} errbits {} len {} cont {} raw {} hdr {} cookie {} twice {} | exc {} {:?} link {} wbm reo {} {:?} rxdma {} | links back {} (full {}) rxdma-ring {} mon {} refilled {} | htt v{} other {} | peer {} cc {}",
            self.tcl.ptrs(&self.rdp),
            self.tx_comp.ptrs(&self.rdp),
            reo.join(","),
            self.reo_exc.ptrs(&self.rdp),
            self.rx_err.ptrs(&self.rdp),
            self.rxdma_err.ptrs(&self.rdp),
            self.refill.ptrs(&self.rdp),
            self.rx_free.len(),
            self.rx_state.iter().filter(|&&x| x == RX_POSTED).count(),
            self.sw2wbm.ptrs(&self.rdp),
            self.link_posted,
            s.tx_queued,
            s.tx_done,
            s.tx_acked,
            s.tx_bytes,
            (tqm_fail, &s.tx_tqm[1..5]),
            (fw_fail, &s.tx_fw[1..7]),
            s.tx_wbm_err,
            s.tx_busy,
            s.tx_bad_cookie,
            TX_DESCS - self.tx_free.len(),
            s.rx_delivered,
            s.rx_bytes,
            s.wbm_delivered,
            s.rx_not_routed,
            s.rx_not_done,
            s.rx_err_bits,
            s.rx_bad_len,
            s.rx_continuation,
            s.rx_raw,
            s.rx_bad_hdr,
            s.rx_bad_cookie,
            s.rx_twice,
            exc,
            &s.reo_exc[..6],
            s.reo_exc_link,
            wbm_reo,
            &s.wbm_reo[..6],
            wbm_rxdma,
            s.link_returned,
            s.link_return_full,
            s.rxdma_err,
            s.mon_reposted,
            s.refilled,
            self.htt_version.map_or_else(|| String::from("?"), |(a, b)| format!("{a}.{b}")),
            s.htt_other,
            self.peer.as_ref().map_or_else(|| String::from("-"), |p| format!("{}", p.peer_id)),
            if self.cc_on { "on" } else { "off" }
        )
    }
}

// ───────────────────────────── pure helpers ─────────────────────────────

/// The 6 words of one DSCP→TID table: TID = DSCP >> 3, 3 bits per DSCP,
/// packed little-endian (`ath12k_wifi7_hal_tx_set_dscp_tid_map`).
fn dscp_tid_words() -> [u32; 6] {
    let mut bytes = [0u8; 24];
    for dscp in 0..64u32 {
        let tid = dscp >> 3;
        for k in 0..3 {
            if (tid >> k) & 1 == 1 {
                let b = (dscp * 3 + k) as usize;
                bytes[b / 8] |= 1 << (b % 8);
            }
        }
    }
    let mut words = [0u32; 6];
    for (i, w) in words.iter_mut().enumerate() {
        *w = u32::from_le_bytes([bytes[4 * i], bytes[4 * i + 1], bytes[4 * i + 2], bytes[4 * i + 3]]);
    }
    words
}

/// Native-wifi MSDU → full 802.11 frame as `ath12k_dp_rx_h_undecap_nwifi`
/// rebuilds it: QoS data subtype, QoS control = TID, order bit cleared;
/// protected bit cleared when the card decrypted it.
fn nwifi_to_80211(p: &[u8], tid: u8, decrypted: bool) -> Option<Vec<u8>> {
    if p.len() < 24 {
        return None;
    }
    let (fc0, fc1) = (p[0], p[1]);
    if (fc0 >> 2) & 3 != 2 {
        return None;
    }
    let had_qos = fc0 & 0x80 != 0;
    let mut hdr_len = 24 + if fc1 & 3 == 3 { 6 } else { 0 };
    if had_qos {
        hdr_len += 2;
        if fc1 & 0x80 != 0 {
            hdr_len += 4;
        }
    }
    if p.len() < hdr_len {
        return None;
    }
    let mut out = Vec::with_capacity(p.len() + 2);
    out.extend_from_slice(&p[..hdr_len]);
    out[0] |= 0x80;
    if !had_qos {
        out[1] &= !0x80;
    }
    if decrypted {
        out[1] &= !0x40;
    }
    if !had_qos {
        out.extend_from_slice(&[tid & 0x0f, 0]);
    }
    out.extend_from_slice(&p[hdr_len..]);
    Some(out)
}

/// Ethernet II (or 802.3 + SNAP) MSDU → 802.11 QoS data from the AP
/// (in case the firmware decaps to Ethernet after all): FromDS, addr1 = DA,
/// addr2 = BSSID, addr3 = SA, LLC/SNAP + EtherType.
fn eth_to_80211(p: &[u8], dot3: bool, bssid: [u8; 6], tid: u8, seq: u16) -> Option<Vec<u8>> {
    let da = p.get(0..6)?;
    let sa = p.get(6..12)?;
    let (ethertype, payload) = if dot3 {
        let llc = p.get(14..20)?;
        if llc[..3] != [0xaa, 0xaa, 0x03] {
            return None;
        }
        (p.get(20..22)?, p.get(22..)?)
    } else {
        (p.get(12..14)?, p.get(14..)?)
    };
    let mut out = Vec::with_capacity(26 + 8 + payload.len());
    out.extend_from_slice(&[0x88, 0x02, 0, 0]);
    out.extend_from_slice(da);
    out.extend_from_slice(&bssid);
    out.extend_from_slice(sa);
    out.extend_from_slice(&((seq & 0xfff) << 4).to_le_bytes());
    out.extend_from_slice(&[tid & 0x0f, 0]);
    out.extend_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0]);
    out.extend_from_slice(ethertype);
    out.extend_from_slice(payload);
    Some(out)
}

/// The 802.11 frame carries EAPOL (EtherType 0x888e after LLC/SNAP).
fn is_eapol(f: &[u8]) -> bool {
    let Some(&fc1) = f.get(1) else { return false };
    let mut hdr = 24 + if fc1 & 3 == 3 { 6 } else { 0 };
    if f.first().is_some_and(|b| b & 0x80 != 0) {
        hdr += 2;
    }
    f.get(hdr + 6..hdr + 8) == Some(&[0x88, 0x8e][..])
}

/// `ath12k_dp_rx_h_ppdu`: channel number in 7:0, centre frequency in 31:16.
fn freq_from_meta(meta: u32) -> u32 {
    let channel = meta & 0xff;
    let center = meta >> 16;
    if (5925..=7125).contains(&center) {
        center
    } else if channel == 14 {
        2484
    } else if (1..=13).contains(&channel) {
        2407 + 5 * channel
    } else if (36..=177).contains(&channel) {
        5000 + 5 * channel
    } else {
        0
    }
}

fn words8(e: &[u8; 32]) -> [u32; 8] {
    let mut w = [0u32; 8];
    for (i, x) in w.iter_mut().enumerate() {
        *x = le32_at(e, 4 * i);
    }
    w
}

fn rel_src_name(s: u8) -> &'static str {
    match s {
        proto::REL_SRC_TQM => "TQM",
        proto::REL_SRC_RXDMA => "RXDMA",
        proto::REL_SRC_REO => "REO",
        proto::REL_SRC_FW => "FW",
        proto::REL_SRC_SW => "SW",
        _ => "?",
    }
}

fn status_name(src: u8, status: u8) -> &'static str {
    if src == proto::REL_SRC_FW {
        match status {
            proto::HTT_TX_STATUS_OK => "ok",
            proto::HTT_TX_STATUS_DROP => "drop",
            proto::HTT_TX_STATUS_TTL => "ttl",
            proto::HTT_TX_STATUS_REINJ => "reinject",
            proto::HTT_TX_STATUS_INSPECT => "inspect",
            proto::HTT_TX_STATUS_MEC_NOTIFY => "mec notify",
            proto::HTT_TX_STATUS_VDEVID_MISMATCH => "vdev id mismatch",
            _ => "?",
        }
    } else {
        match status {
            proto::TQM_REASON_FRAME_ACKED => "acked",
            proto::TQM_REASON_REMOVE_MPDU => "removed (mpdu)",
            proto::TQM_REASON_REMOVE_TX => "removed after tx (no ack)",
            proto::TQM_REASON_REMOVE_NOTX => "removed, not sent",
            proto::TQM_REASON_REMOVE_AGED => "aged out",
            proto::TQM_REASON_DROP_THRESHOLD => "drop threshold",
            proto::TQM_REASON_VDEV_MISMATCH_DROP => "vdev mismatch",
            _ => "other",
        }
    }
}

fn reo_err_name(code: u8) -> &'static str {
    match code {
        0 => "queue descriptor address zero",
        1 => "queue descriptor invalid",
        2 => "AMPDU in non-BA",
        3 => "non-BA duplicate",
        4 => "BA duplicate",
        5 => "frame 2K jump",
        6 => "BAR 2K jump",
        7 => "frame out of range",
        8 => "BAR out of range",
        9 => "no BA session",
        10 => "SN equals SSN",
        11 => "PN check failed",
        12 => "2K error flag",
        13 => "PN error flag",
        14 => "descriptor blocked",
        _ => "?",
    }
}

fn rxdma_err_name(code: u8) -> &'static str {
    match code {
        0 => "overflow",
        1 => "MPDU length",
        2 => "FCS",
        3 => "decrypt",
        4 => "TKIP MIC",
        5 => "unencrypted",
        6 => "MSDU length",
        7 => "MSDU limit",
        8 => "wifi parse",
        9 => "AMSDU parse",
        10 => "SA timeout",
        11 => "DA timeout",
        12 => "flow timeout",
        13 => "flush request",
        14 => "AMSDU fragment",
        15 => "multicast echo",
        16 => "AMSDU mismatch",
        17 => "unauthorized WDS",
        18 => "group AMSDU WDS",
        _ => "?",
    }
}
