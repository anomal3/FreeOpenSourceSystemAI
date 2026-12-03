//! MHI — Modem Host Interface, the transport that boots the card and then
//! carries QRTR between the host and the firmware.
//!
//! # Boot (Linux `drivers/bus/mhi/host/boot.c`, `pm.c`)
//!
//! After reset the card sits in its primary boot loader (execution
//! environment `PBL`, read from `BHI_EXECENV`). WCN7850 uses "full boot
//! chain" download (`fbc_download`, `sbl_size = seg_len = 512 KiB`):
//!
//! 1. **BHI**: the first 512 KiB of `amss.bin` (the secondary boot loader)
//!    in one physically contiguous buffer: `BHI_STATUS = 0`, image address
//!    high/low, size, then a non-zero session id into `BHI_IMGTXDB`; wait for
//!    `BHI_STATUS[31:30]` = 2 (success) or 3 (error, see `BHI_ERRCODE`).
//! 2. While SBL starts, the host fills the **BHIe vector table**: the whole
//!    `amss.bin` (from offset 512 KiB if a second ELF header sits there) cut
//!    into 512 KiB segments, plus one last buffer holding `{addr u64, size
//!    u64}` per segment ([`bhie_vector`]).
//! 3. **READY**: wait until `MHICTRL.RESET` clears and `MHISTATUS.READY` is
//!    set, program the context base addresses ([`mmio_writes`]), fill the
//!    software event rings (write pointer = last element) and ring their
//!    doorbells, then `MHICTRL.MHISTATE = M0`.
//! 4. The control event ring brings `STATE_CHANGE(M0)` and `EE(SBL)`. On SBL
//!    the host starts the **BHIe** transfer: vector table address high/low,
//!    size of the table, sequence id into `BHIE_TXVECDB`; wait for
//!    `BHIE_TXVECSTATUS[31:30]` = 2.
//! 5. `EE(AMSS)` (mission mode): assert device wake (doorbell 127), start
//!    channels 20 and 21 with START_CHAN commands on the command ring, queue
//!    receive buffers on channel 21. QRTR talks from here.
//!
//! # Memory the host provides
//!
//! Channel context array (one 44-byte [`ChanCtxt`] per channel up to
//! `max_channels` = 128), event context array (two [`EventCtxt`]: ring 0 —
//! control, 32 elements, MSI 1; ring 1 — data, 256 elements, MSI 2), one
//! command context (128 elements). Rings are arrays of 16-byte
//! [`Element`]s, each aligned to its length rounded up to a power of two.

use crate::{le32, le64};

// --- MMIO registers (Linux `drivers/bus/mhi/common.h`) ----------------------

pub const MHIREGLEN: usize = 0x00;
pub const MHIVER: usize = 0x08;
pub const MHICFG: usize = 0x10;
pub const CHDBOFF: usize = 0x18;
pub const ERDBOFF: usize = 0x20;
pub const BHIOFF: usize = 0x28;
pub const BHIEOFF: usize = 0x2c;
pub const DEBUGOFF: usize = 0x30;
pub const MHICTRL: usize = 0x38;
pub const MHISTATUS: usize = 0x48;
pub const CCABAP_LOWER: usize = 0x58;
pub const CCABAP_HIGHER: usize = 0x5c;
pub const ECABAP_LOWER: usize = 0x60;
pub const ECABAP_HIGHER: usize = 0x64;
pub const CRCBAP_LOWER: usize = 0x68;
pub const CRCBAP_HIGHER: usize = 0x6c;
pub const CRDB_LOWER: usize = 0x70;
pub const CRDB_HIGHER: usize = 0x74;
pub const MHICTRLBASE_LOWER: usize = 0x80;
pub const MHICTRLBASE_HIGHER: usize = 0x84;
pub const MHICTRLLIMIT_LOWER: usize = 0x88;
pub const MHICTRLLIMIT_HIGHER: usize = 0x8c;
pub const MHIDATABASE_LOWER: usize = 0x98;
pub const MHIDATABASE_HIGHER: usize = 0x9c;
pub const MHIDATALIMIT_LOWER: usize = 0xa0;
pub const MHIDATALIMIT_HIGHER: usize = 0xa4;

/// `MHICFG` fields.
pub const MHICFG_NHWER_SHIFT: u32 = 24;
pub const MHICFG_NER_SHIFT: u32 = 16;
pub const MHICFG_NHWCH_SHIFT: u32 = 8;
/// `MHICTRL`: state request in bits 15:8, reset in bit 1.
pub const MHICTRL_MHISTATE_SHIFT: u32 = 8;
pub const MHICTRL_MHISTATE_MASK: u32 = 0xff << 8;
pub const MHICTRL_RESET: u32 = 1 << 1;
/// `MHISTATUS`: state in 15:8, SYSERR bit 2, READY bit 0.
pub const MHISTATUS_SYSERR: u32 = 1 << 2;
pub const MHISTATUS_READY: u32 = 1 << 0;

// --- BHI (offsets from the BHI base read at `BHIOFF`) -----------------------

pub const BHI_BHIVERSION_MINOR: usize = 0x00;
pub const BHI_BHIVERSION_MAJOR: usize = 0x04;
pub const BHI_IMGADDR_LOW: usize = 0x08;
pub const BHI_IMGADDR_HIGH: usize = 0x0c;
pub const BHI_IMGSIZE: usize = 0x10;
pub const BHI_IMGTXDB: usize = 0x18;
pub const BHI_INTVEC: usize = 0x20;
pub const BHI_EXECENV: usize = 0x28;
pub const BHI_STATUS: usize = 0x2c;
pub const BHI_ERRCODE: usize = 0x30;
pub const BHI_ERRDBG1: usize = 0x34;
pub const BHI_ERRDBG2: usize = 0x38;
pub const BHI_ERRDBG3: usize = 0x3c;
pub const BHI_SERIALNU: usize = 0x40;
pub const BHI_SBLANTIROLLVER: usize = 0x44;
pub const BHI_NUMSEG: usize = 0x48;
/// Status in bits 31:30.
pub const BHI_STATUS_SHIFT: u32 = 30;
pub const BHI_STATUS_SUCCESS: u32 = 2;
pub const BHI_STATUS_ERROR: u32 = 3;
/// Session/sequence ids are 30 bits wide and must not be zero.
pub const SEQUENCE_MASK: u32 = (1 << 30) - 1;

// --- BHIe (offsets from the BHIe base read at `BHIEOFF`) --------------------

pub const BHIE_MSMSOCID_OFFS: usize = 0x00;
pub const BHIE_TXVECADDR_LOW_OFFS: usize = 0x2c;
pub const BHIE_TXVECADDR_HIGH_OFFS: usize = 0x30;
pub const BHIE_TXVECSIZE_OFFS: usize = 0x34;
pub const BHIE_TXVECDB_OFFS: usize = 0x3c;
pub const BHIE_TXVECSTATUS_OFFS: usize = 0x44;
pub const BHIE_RXVECADDR_LOW_OFFS: usize = 0x60;
pub const BHIE_RXVECSTATUS_OFFS: usize = 0x78;
/// Status in bits 31:30: 2 = transfer complete, 3 = error.
pub const BHIE_STATUS_XFER_COMPL: u32 = 2;
pub const BHIE_STATUS_ERROR: u32 = 3;

/// Size of the first (BHI) part of `amss.bin` and of each BHIe segment
/// (ath12k `sbl_size`, `seg_len`).
pub const SBL_SIZE: usize = 512 * 1024;
pub const SEGMENT_SIZE: usize = 512 * 1024;

/// Doorbell number of "device wake" (Linux `MHI_DEV_WAKE_DB`).
pub const DEV_WAKE_DB: usize = 127;

// --- ath12k pre-reset registers (Linux `ath12k/mhi.h`) -----------------------

/// Vector doorbells/statuses ath12k clears before reset (`ath12k_mhi_clear_vector`).
pub const PCIE_TXVECDB: u32 = 0x360;
pub const PCIE_TXVECSTATUS: u32 = 0x368;
pub const PCIE_RXVECDB: u32 = 0x394;
pub const PCIE_RXVECSTATUS: u32 = 0x39c;

// --- states ------------------------------------------------------------------

/// MHI states (`MHISTATUS[15:8]`, state change events).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Reset,
    Ready,
    M0,
    M1,
    M2,
    M3,
    M3Fast,
    Bhi,
    SysErr,
    Other(u32),
}

impl State {
    #[must_use]
    pub const fn from_u32(value: u32) -> Self {
        match value {
            0 => Self::Reset,
            1 => Self::Ready,
            2 => Self::M0,
            3 => Self::M1,
            4 => Self::M2,
            5 => Self::M3,
            6 => Self::M3Fast,
            7 => Self::Bhi,
            0xff => Self::SysErr,
            other => Self::Other(other),
        }
    }

    /// The state field of `MHISTATUS`.
    #[must_use]
    pub const fn of_status(status: u32) -> Self {
        Self::from_u32((status >> 8) & 0xff)
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Reset => "RESET",
            Self::Ready => "READY",
            Self::M0 => "M0",
            Self::M1 => "M1",
            Self::M2 => "M2",
            Self::M3 => "M3",
            Self::M3Fast => "M3_FAST",
            Self::Bhi => "BHI",
            Self::SysErr => "SYS_ERR",
            Self::Other(_) => "unknown",
        }
    }
}

/// `MHICTRL` value requesting `state` (`mhi_set_mhi_state`; RESET also sets
/// the reset bit).
#[must_use]
pub const fn ctrl_request(state: u32) -> u32 {
    let mut value = (state & 0xff) << MHICTRL_MHISTATE_SHIFT;
    if state == 0 {
        value |= MHICTRL_RESET;
    }
    value
}

/// Execution environments (`BHI_EXECENV`, EE events; Linux `enum mhi_ee_type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ee {
    Pbl,
    Sbl,
    Amss,
    Rddm,
    Wfw,
    Pthru,
    Edl,
    Fp,
    Other(u32),
}

impl Ee {
    #[must_use]
    pub const fn from_u32(value: u32) -> Self {
        match value {
            0 => Self::Pbl,
            1 => Self::Sbl,
            2 => Self::Amss,
            3 => Self::Rddm,
            4 => Self::Wfw,
            5 => Self::Pthru,
            6 => Self::Edl,
            7 => Self::Fp,
            other => Self::Other(other),
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pbl => "PBL",
            Self::Sbl => "SBL",
            Self::Amss => "AMSS",
            Self::Rddm => "RDDM",
            Self::Wfw => "WFW",
            Self::Pthru => "PTHRU",
            Self::Edl => "EDL",
            Self::Fp => "FP",
            Self::Other(_) => "unknown",
        }
    }

    /// Boot loader that takes an image over BHI (`MHI_FW_LOAD_CAPABLE`).
    #[must_use]
    pub const fn loads_firmware(self) -> bool {
        matches!(self, Self::Pbl | Self::Edl)
    }

    /// Mission mode (`MHI_IN_MISSION_MODE`).
    #[must_use]
    pub const fn mission(self) -> bool {
        matches!(self, Self::Amss | Self::Wfw | Self::Fp)
    }
}

// --- ring elements -------------------------------------------------------------

/// Element types (Linux `enum mhi_pkt_type`).
pub mod pkt {
    pub const NOOP_CMD: u32 = 0x1;
    pub const TRANSFER: u32 = 0x2;
    pub const RESET_CHAN_CMD: u32 = 0x10;
    pub const STOP_CHAN_CMD: u32 = 0x11;
    pub const START_CHAN_CMD: u32 = 0x12;
    pub const STATE_CHANGE_EVENT: u32 = 0x20;
    pub const CMD_COMPLETION_EVENT: u32 = 0x21;
    pub const TX_EVENT: u32 = 0x22;
    pub const RSC_TX_EVENT: u32 = 0x28;
    pub const EE_EVENT: u32 = 0x40;
    pub const TSYNC_EVENT: u32 = 0x48;
    pub const BW_REQ_EVENT: u32 = 0x50;
}

/// Completion codes (Linux `enum mhi_ev_ccs`).
pub mod cc {
    pub const INVALID: u32 = 0x0;
    pub const SUCCESS: u32 = 0x1;
    pub const EOT: u32 = 0x2;
    pub const OVERFLOW: u32 = 0x3;
    pub const EOB: u32 = 0x4;
    pub const OOB: u32 = 0x5;
    pub const DB_MODE: u32 = 0x6;
    pub const UNDEFINED_ERR: u32 = 0x10;
    pub const BAD_TRE: u32 = 0x11;
}

/// One 16-byte ring element (TRE, command, event).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Element {
    pub ptr: u64,
    pub dword0: u32,
    pub dword1: u32,
}

/// Size of a ring element.
pub const ELEMENT_LEN: usize = 16;

impl Element {
    #[must_use]
    pub fn to_bytes(self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[..8].copy_from_slice(&self.ptr.to_le_bytes());
        out[8..12].copy_from_slice(&self.dword0.to_le_bytes());
        out[12..].copy_from_slice(&self.dword1.to_le_bytes());
        out
    }

    #[must_use]
    pub fn from_bytes(bytes: &[u8; 16]) -> Self {
        Self {
            ptr: le64(bytes, 0).unwrap_or(0),
            dword0: le32(bytes, 8).unwrap_or(0),
            dword1: le32(bytes, 12).unwrap_or(0),
        }
    }

    /// Element type, bits 23:16 of dword 1.
    #[must_use]
    pub const fn kind(&self) -> u32 {
        (self.dword1 >> 16) & 0xff
    }

    /// Channel of an event or command, bits 31:24 of dword 1.
    #[must_use]
    pub const fn channel(&self) -> u32 {
        self.dword1 >> 24
    }

    /// Completion code of an event, bits 31:24 of dword 0.
    #[must_use]
    pub const fn code(&self) -> u32 {
        self.dword0 >> 24
    }

    /// Transfer length of an event, bits 15:0 of dword 0.
    #[must_use]
    pub const fn len(&self) -> u32 {
        self.dword0 & 0xffff
    }

    /// New state of a state change event / EE of an EE event (dword 0 31:24).
    #[must_use]
    pub const fn state(&self) -> u32 {
        self.dword0 >> 24
    }

    /// Transfer element for `len` bytes at `addr` with "interrupt on end of
    /// transfer" (`MHI_TRE_DATA_*`, flags `MHI_EOT`).
    #[must_use]
    pub const fn transfer(addr: u64, len: u32) -> Self {
        Self { ptr: addr, dword0: len & 0xffff, dword1: (pkt::TRANSFER << 16) | (1 << 9) }
    }

    /// Command on `channel` (`MHI_TRE_CMD_*_DWORD1`).
    #[must_use]
    pub const fn command(kind: u32, channel: u32) -> Self {
        Self { ptr: 0, dword0: 0, dword1: (channel << 24) | (kind << 16) }
    }
}

// --- contexts ------------------------------------------------------------------

/// Size of one channel/event/command context (`struct mhi_chan_ctxt`: three
/// words and four packed 64-bit fields).
pub const CTXT_LEN: usize = 44;
/// Offsets of the 64-bit fields inside a context.
pub const CTXT_RBASE: usize = 12;
pub const CTXT_RLEN: usize = 20;
pub const CTXT_RP: usize = 28;
pub const CTXT_WP: usize = 36;

/// Channel states (`enum mhi_ch_state`).
pub const CH_STATE_DISABLED: u32 = 0;
pub const CH_STATE_ENABLED: u32 = 1;
pub const CH_STATE_RUNNING: u32 = 2;
/// Doorbell burst mode values (`MHI_DB_BRST_DISABLE`/`_ENABLE`).
pub const DB_BRST_DISABLE: u32 = 0x2;
pub const DB_BRST_ENABLE: u32 = 0x3;
/// Channel directions (`chtype`): host to device, device to host.
pub const CH_TYPE_OUTBOUND: u32 = 1;
pub const CH_TYPE_INBOUND: u32 = 2;
/// Event ring type "valid" (`MHI_ER_TYPE_VALID`).
pub const ER_TYPE_VALID: u32 = 1;

/// A channel context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChanCtxt {
    pub state: u32,
    pub brstmode: u32,
    pub pollcfg: u32,
    pub chtype: u32,
    pub erindex: u32,
    pub rbase: u64,
    pub rlen: u64,
    pub rp: u64,
    pub wp: u64,
}

impl ChanCtxt {
    #[must_use]
    pub fn to_bytes(&self) -> [u8; CTXT_LEN] {
        let chcfg = (self.state & 0xff) | ((self.brstmode & 3) << 8) | ((self.pollcfg & 0x3f) << 10);
        ctxt_bytes([chcfg, self.chtype, self.erindex], [self.rbase, self.rlen, self.rp, self.wp])
    }
}

/// An event ring context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventCtxt {
    /// Interrupt moderation time in ms (`EV_CTX_INTMODT`, bits 31:16).
    pub intmod_ms: u32,
    pub msivec: u32,
    pub rbase: u64,
    pub rlen: u64,
}

impl EventCtxt {
    /// Fresh context: read and write pointers at the ring base.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; CTXT_LEN] {
        ctxt_bytes([self.intmod_ms << 16, ER_TYPE_VALID, self.msivec], [self.rbase, self.rlen, self.rbase, self.rbase])
    }
}

/// The command ring context (three reserved words).
#[must_use]
pub fn cmd_ctxt(rbase: u64, rlen: u64) -> [u8; CTXT_LEN] {
    ctxt_bytes([0, 0, 0], [rbase, rlen, rbase, rbase])
}

fn ctxt_bytes(words: [u32; 3], quads: [u64; 4]) -> [u8; CTXT_LEN] {
    let mut out = [0u8; CTXT_LEN];
    for (index, word) in words.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    for (index, quad) in quads.iter().enumerate() {
        out[12 + index * 8..20 + index * 8].copy_from_slice(&quad.to_le_bytes());
    }
    out
}

/// Ring memory must be aligned to the ring length rounded up to a power of
/// two (`mhi_alloc_aligned_ring`).
#[must_use]
pub const fn ring_alignment(elements: usize) -> usize {
    (elements * ELEMENT_LEN).next_power_of_two()
}

/// Next element index on a ring of `elements`.
#[must_use]
pub const fn next(index: usize, elements: usize) -> usize {
    if index + 1 >= elements { 0 } else { index + 1 }
}

/// Element index of a device address on a ring at `base`; `None` outside.
#[must_use]
pub fn index_of(addr: u64, base: u64, elements: usize) -> Option<usize> {
    let offset = addr.checked_sub(base)?;
    if offset % ELEMENT_LEN as u64 != 0 {
        return None;
    }
    let index = (offset / ELEMENT_LEN as u64) as usize;
    (index < elements).then_some(index)
}

/// The register writes of `mhi_init_mmio` (after READY): context array
/// bases and the full 64-bit IOVA window for control and data. The caller
/// also writes `MHICFG.NER` = number of event rings and `MHICFG.NHWER` = 0
/// (read-modify-write, see [`mhicfg_with_rings`]).
#[must_use]
pub fn mmio_writes(chan_ctxt: u64, er_ctxt: u64, cmd_ctxt: u64, iova_stop: u64) -> [(usize, u32); 14] {
    let hi = |v: u64| (v >> 32) as u32;
    let lo = |v: u64| v as u32;
    [
        (CCABAP_HIGHER, hi(chan_ctxt)),
        (CCABAP_LOWER, lo(chan_ctxt)),
        (ECABAP_HIGHER, hi(er_ctxt)),
        (ECABAP_LOWER, lo(er_ctxt)),
        (CRCBAP_HIGHER, hi(cmd_ctxt)),
        (CRCBAP_LOWER, lo(cmd_ctxt)),
        (MHICTRLBASE_HIGHER, 0),
        (MHICTRLBASE_LOWER, 0),
        (MHIDATABASE_HIGHER, 0),
        (MHIDATABASE_LOWER, 0),
        (MHICTRLLIMIT_HIGHER, hi(iova_stop)),
        (MHICTRLLIMIT_LOWER, lo(iova_stop)),
        (MHIDATALIMIT_HIGHER, hi(iova_stop)),
        (MHIDATALIMIT_LOWER, lo(iova_stop)),
    ]
}

/// `MHICFG` with the number of event rings (bits 23:16) and hardware event
/// rings (bits 31:24) replaced.
#[must_use]
pub const fn mhicfg_with_rings(mhicfg: u32, event_rings: u32, hw_event_rings: u32) -> u32 {
    (mhicfg & 0x0000_ffff) | ((event_rings & 0xff) << MHICFG_NER_SHIFT) | ((hw_event_rings & 0xff) << MHICFG_NHWER_SHIFT)
}

/// One BHIe vector table entry: segment address and size (`struct bhi_vec_entry`).
#[must_use]
pub fn bhie_vector(addr: u64, size: u64) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&addr.to_le_bytes());
    out[8..].copy_from_slice(&size.to_le_bytes());
    out
}

/// Where the BHIe image starts in `amss.bin`: after the SBL part if a second
/// ELF header sits there (Linux `mhi_fw_load_handler`), else at zero.
#[must_use]
pub fn bhie_image_offset(amss: &[u8]) -> usize {
    match amss.get(SBL_SIZE..SBL_SIZE + 4) {
        Some(b"\x7fELF") => SBL_SIZE,
        _ => 0,
    }
}

/// Number of BHIe segments for an image of `len` bytes.
#[must_use]
pub const fn bhie_segments(len: usize) -> usize {
    len.div_ceil(SEGMENT_SIZE)
}

/// Status field of `BHI_STATUS` / `BHIE_TXVECSTATUS` (bits 31:30).
#[must_use]
pub const fn status_field(value: u32) -> u32 {
    value >> BHI_STATUS_SHIFT
}

/// Channel/event doorbell address: `base + 8 * n` from `CHDBOFF`/`ERDBOFF`.
#[must_use]
pub const fn doorbell(db_offset: u32, n: usize) -> usize {
    db_offset as usize + 8 * n
}

/// The ath12k WCN7850 MHI configuration (`ath12k_wifi7_mhi_config_wcn7850`).
pub mod wcn7850 {
    /// Channels the controller describes (`max_channels`).
    pub const MAX_CHANNELS: usize = 128;
    /// IPCR host → card.
    pub const CH_IPCR_UL: usize = 20;
    /// IPCR card → host.
    pub const CH_IPCR_DL: usize = 21;
    /// Elements on each IPCR channel ring.
    pub const CH_ELEMENTS: usize = 64;
    /// Event ring of both channels.
    pub const CH_EVENT_RING: u32 = 1;
    /// Event ring 0: control, 32 elements, MSI vector 1.
    pub const ER_CTRL_ELEMENTS: usize = 32;
    pub const ER_CTRL_MSI: u32 = 1;
    /// Event ring 1: data, 256 elements, MSI vector 2, moderation 1 ms.
    pub const ER_DATA_ELEMENTS: usize = 256;
    pub const ER_DATA_MSI: u32 = 2;
    pub const ER_DATA_INTMOD_MS: u32 = 1;
    /// Command ring elements (`CMD_EL_PER_RING`).
    pub const CMD_ELEMENTS: usize = 128;
    /// Receive buffer size on the IPCR channel (`buf_len`).
    pub const BUF_LEN: usize = 8192;
    /// Timeouts of the controller (ms).
    pub const TIMEOUT_MS: u64 = 2000;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_layouts() {
        // START_CHAN for channel 21: dword1 = 21 << 24 | 0x12 << 16.
        let start = Element::command(pkt::START_CHAN_CMD, 21);
        assert_eq!(start.dword1, 0x1512_0000);
        assert_eq!(start.to_bytes()[12..], [0x00, 0x00, 0x12, 0x15]);
        // Transfer of 8192 bytes with IEOT: dword1 = 2 << 16 | 1 << 9.
        let tre = Element::transfer(0x1_2345_6000, 8192);
        assert_eq!(tre.to_bytes(), [0x00, 0x60, 0x45, 0x23, 0x01, 0, 0, 0, 0x00, 0x20, 0, 0, 0x00, 0x02, 0x02, 0x00]);
        // A TX event: code EOT, length 0x34, channel 21, type 0x22.
        let ev = Element::from_bytes(&[0x00, 0x60, 0x45, 0x23, 0x01, 0, 0, 0, 0x34, 0x00, 0x00, 0x02, 0x00, 0x00, 0x22, 0x15]);
        assert_eq!((ev.kind(), ev.code(), ev.len(), ev.channel(), ev.ptr), (pkt::TX_EVENT, cc::EOT, 0x34, 21, 0x1_2345_6000));
        // EE event AMSS.
        let ee = Element { ptr: 0, dword0: 2 << 24, dword1: pkt::EE_EVENT << 16 };
        assert_eq!(Ee::from_u32(ee.state()), Ee::Amss);
    }

    #[test]
    fn contexts() {
        let ch = ChanCtxt {
            state: CH_STATE_ENABLED,
            brstmode: DB_BRST_DISABLE,
            pollcfg: 0,
            chtype: CH_TYPE_INBOUND,
            erindex: 1,
            rbase: 0x8000_0000,
            rlen: 64 * 16,
            rp: 0x8000_0000,
            wp: 0x8000_0000,
        };
        let bytes = ch.to_bytes();
        assert_eq!(&bytes[..12], &[0x01, 0x02, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(le64(&bytes, CTXT_RLEN), Some(1024));
        assert_eq!(le64(&bytes, CTXT_WP), Some(0x8000_0000));
        let ev = EventCtxt { intmod_ms: 1, msivec: 2, rbase: 0x1000, rlen: 4096 }.to_bytes();
        assert_eq!(&ev[..12], &[0, 0, 1, 0, 1, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(le64(&ev, CTXT_RP), Some(0x1000));
        assert_eq!(cmd_ctxt(0x2000, 2048)[CTXT_RLEN..CTXT_RLEN + 2], [0x00, 0x08]);
    }

    #[test]
    fn rings_and_registers() {
        assert_eq!(ring_alignment(64), 1024);
        assert_eq!(ring_alignment(32), 512);
        assert_eq!(ring_alignment(256), 4096);
        assert_eq!(next(63, 64), 0);
        assert_eq!(index_of(0x1010, 0x1000, 4), Some(1));
        assert_eq!(index_of(0x1040, 0x1000, 4), None);
        assert_eq!(index_of(0x1008, 0x1000, 4), None);
        assert_eq!(ctrl_request(2), 0x200);
        assert_eq!(ctrl_request(0), 0x2);
        assert_eq!(State::of_status(0x0000_0201), State::M0);
        assert_eq!(mhicfg_with_rings(0x8040_0080, 2, 0), 0x0002_0080);
        let writes = mmio_writes(0x1_0000_1000, 0x2000, 0x3000, u64::MAX);
        assert_eq!(writes[0], (CCABAP_HIGHER, 1));
        assert_eq!(writes[1], (CCABAP_LOWER, 0x1000));
        assert_eq!(writes[11], (MHICTRLLIMIT_LOWER, 0xffff_ffff));
        assert_eq!(doorbell(0x400, DEV_WAKE_DB), 0x400 + 0x3f8);
        assert_eq!(status_field(0x8000_0000), BHI_STATUS_SUCCESS);
    }

    #[test]
    fn bhie_layout() {
        assert_eq!(bhie_segments(6_090_816), 12);
        assert_eq!(bhie_vector(0x1234_5000, 0x80000)[8..11], [0x00, 0x00, 0x08]);
        let mut image = alloc::vec![0u8; SBL_SIZE + 8];
        assert_eq!(bhie_image_offset(&image), 0);
        image[SBL_SIZE..SBL_SIZE + 4].copy_from_slice(b"\x7fELF");
        assert_eq!(bhie_image_offset(&image), SBL_SIZE);
    }
}
