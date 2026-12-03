//! QMI messages of the WLFW service (0x45) — how the host boots the WCN7850
//! firmware after MHI has started it (Linux `ath12k/qmi.c`, `qmi.h`, generic
//! codec `drivers/soc/qcom/qmi_encdec.c`).
//!
//! # Wire format
//!
//! A QMI message is a 7-byte header — type `u8` (0 request, 2 response,
//! 4 indication), transaction id `u16`, message id `u16`, payload length
//! `u16`, all little-endian — followed by TLVs: type `u8`, length `u16` LE,
//! value. Inside a value everything is packed little-endian, nested structs
//! are inlined, variable arrays carry an element count (`u8`, or `u16` where
//! Linux declares the `QMI_DATA_LEN` with `sizeof(u16)` — only the BDF data),
//! a top-level string is the raw bytes (length = TLV length, no NUL), a
//! string nested in a struct has a `u8` length prefix. Optional TLVs
//! (types >= 0x10) are emitted only when their `_valid` flag is set; here
//! that is `Some(..)`. Each response carries TLV 0x02
//! `qmi_response_type_v01` = result `u16`, error `u16`.
//!
//! # Sequence (what the kernel driver must do)
//!
//! QRTR: send NEW_LOOKUP for service [`SERVICE_WLFW`] with instance word
//! [`QRTR_INSTANCE_WCN7850`] (`version | instance << 8` = 0x0101); the
//! firmware answers NEW_SERVER with its node/port. Every request below goes
//! as QRTR DATA to that node/port, with a fresh txn id; the response has the
//! same message id and txn id (Linux waits 10 s, [`TIMEOUT_MS`]).
//! Indications may arrive at any time, also between a request and its
//! response — queue them, handle in order.
//!
//! 1. Service arrived (`ath12k_qmi_event_server_arrive`):
//!    * → `PHY_CAP_REQ` [`MSG_PHY_CAP`] 0x0057 ([`phy_cap_req`]),
//!      ← response ([`parse_phy_cap_resp`]). Failure is not fatal: Linux
//!      then assumes 2 links and no MLO (pass `None` to [`HostCap::wcn7850`]).
//!    * → `IND_REGISTER_REQ` [`MSG_IND_REGISTER`] 0x0020
//!      ([`ind_register_req`]), ← response ([`parse_ind_register_resp`]).
//!    * → `HOST_CAP_REQ` [`MSG_HOST_CAP`] 0x0034
//!      ([`host_cap_req`] with [`HostCap::wcn7850`]), ← response
//!      ([`parse_response`]).
//! 2. ← indication `REQUEST_MEM_IND` [`IND_REQUEST_MEM`] 0x0035
//!    ([`parse_request_mem_ind`]): segments (size, type). Allocate zeroed,
//!    physically contiguous, 64 KiB aligned ([`MEM_CHUNK_ALIGN`]) memory for
//!    every type [`mem_type_host_allocates`] says yes; other types get
//!    address 0. → `RESPOND_MEM_REQ` [`MSG_RESPOND_MEM`] 0x0036
//!    ([`respond_mem_req`]), ← response. If a segment larger than
//!    [`MAX_CHUNK_SIZE_WCN7850`] (512 KiB) cannot be allocated, Linux answers
//!    with ZERO segments; the firmware then replies result=1/error=0 (that is
//!    expected: `Err(Error::Qmi { error: 0, .. })`) and sends another
//!    `REQUEST_MEM_IND` with smaller chunks.
//! 3. ← indication `FW_MEM_READY_IND` [`IND_FW_MEM_READY`] 0x0037 (empty):
//!    * → `CAP_REQ` [`MSG_CAP`] 0x0024 ([`cap_req`]), ← response
//!      ([`parse_cap_resp`] → [`TargetCap`]: chip id, board id for the BDF
//!      choice, firmware version strings).
//!    * → `BDF_DOWNLOAD_REQ` [`MSG_BDF_DOWNLOAD`] 0x0025 for every
//!      [`bdf_segments`] chunk of the regulatory database, bdf type
//!      [`BDF_TYPE_REGDB`]; each chunk waits for its response.
//!    * → the same for the board data, bdf type [`bdf_type_for`] (ELF 1 when
//!      it starts with `\x7fELF`, else BIN 0). Both files are cut to
//!      [`BOARD_SIZE_WCN7850`] (256 KiB) first; `file_id` = board id
//!      ([`TargetCap::board_id_or_default`]). WCN7850 skips calibration
//!      download (`download_calib = false`).
//!    * → `M3_INFO_REQ` [`MSG_M3_INFO`] 0x003C ([`m3_info_req`]: physical
//!      address and size of `m3.bin` copied into DMA memory), ← response.
//! 4. ← indication `FW_READY_IND` [`IND_FW_READY`] 0x0038 (empty; ath11k
//!    calls this id FW_INIT_DONE) → `ath12k_core_qmi_firmware_ready`:
//!    * → `WLAN_INI_REQ` [`MSG_WLAN_INI`] 0x002F ([`wlan_ini_req`], fw log
//!      on), ← response.
//!    * → `WLAN_CFG_REQ` [`MSG_WLAN_CFG`] 0x0023 ([`wlan_cfg_req`]: host
//!      version "WIN", target CE pipes, service→pipe map, shadow v3 register
//!      addresses), ← response.
//!    * → `WLAN_MODE_REQ` [`MSG_WLAN_MODE`] 0x0022 ([`wlan_mode_req`] with
//!      [`MODE_NORMAL`] = mission mode, hw_debug 0), ← response.
//!    * then the host sets up its CE pipes, HTC, WMI.
//!
//! Other indications: `COLD_BOOT_CAL_DONE_IND` 0x003E (enabled by the
//! registration, Linux ath12k has no handler — ignore), 0x0021 (ath11k
//! FW_READY, not registered by ath12k — ignore). Shutdown:
//! [`wlan_mode_req`] with [`MODE_OFF`].
//!
//! Builders return the whole QMI message (header included); parsers take the
//! whole message and never panic on malformed input.

use alloc::vec::Vec;

use crate::{le16, le32, le64};

// ---------------------------------------------------------------------------
// Service, framing constants
// ---------------------------------------------------------------------------

/// `QMI_SERVICE_ID_WLFW`.
pub const SERVICE_WLFW: u32 = 0x45;
/// `ATH12K_QMI_WLFW_SERVICE_VERS_V01`.
pub const SERVICE_VERSION: u32 = 0x01;
/// `ATH12K_QMI_WLFW_SERVICE_INS_ID_V01_WCN7850`.
pub const INSTANCE_WCN7850: u32 = 0x01;
/// The instance word in QRTR NEW_LOOKUP / NEW_SERVER: `version | instance << 8`
/// (`qmi_add_lookup` → `qmi_send_new_lookup`).
pub const QRTR_INSTANCE_WCN7850: u32 = SERVICE_VERSION | (INSTANCE_WCN7850 << 8);
/// `ATH12K_QMI_WLANFW_TIMEOUT_MS` — per request.
pub const TIMEOUT_MS: u32 = 10_000;
/// `ATH12K_QMI_RESP_LEN_MAX` — receive buffer Linux uses.
pub const RESP_LEN_MAX: usize = 8192;

/// Size of the QMI header (`struct qmi_header`, packed).
pub const HEADER_LEN: usize = 7;
/// `QMI_REQUEST`.
pub const TYPE_REQUEST: u8 = 0;
/// `QMI_RESPONSE`.
pub const TYPE_RESPONSE: u8 = 2;
/// `QMI_INDICATION`.
pub const TYPE_INDICATION: u8 = 4;

/// TLV of `qmi_response_type_v01` in every response (`QMI_COMMON_TLV_TYPE` + 2).
pub const TLV_RESPONSE: u8 = 0x02;
/// `OPTIONAL_TLV_TYPE_START` — unknown TLVs at or above it are skipped.
pub const OPTIONAL_TLV_START: u8 = 0x10;
/// `QMI_RESULT_SUCCESS_V01`.
pub const RESULT_SUCCESS: u16 = 0;
/// `QMI_RESULT_FAILURE_V01`.
pub const RESULT_FAILURE: u16 = 1;

// ---------------------------------------------------------------------------
// Message ids (request and its response share the id)
// ---------------------------------------------------------------------------

/// `QMI_WLANFW_IND_REGISTER_REQ_V01`.
pub const MSG_IND_REGISTER: u16 = 0x0020;
/// ath11k `QMI_WLFW_FW_READY_IND_V01` — not used by ath12k.
pub const IND_FW_READY_LEGACY: u16 = 0x0021;
/// `QMI_WLANFW_WLAN_MODE_REQ_V01`.
pub const MSG_WLAN_MODE: u16 = 0x0022;
/// `QMI_WLANFW_WLAN_CFG_REQ_V01`.
pub const MSG_WLAN_CFG: u16 = 0x0023;
/// `QMI_WLANFW_CAP_REQ_V01` (target capability).
pub const MSG_CAP: u16 = 0x0024;
/// `QMI_WLANFW_BDF_DOWNLOAD_REQ_V01`.
pub const MSG_BDF_DOWNLOAD: u16 = 0x0025;
/// `ATH12K_QMI_WLANFW_WLAN_INI_REQ_V01`.
pub const MSG_WLAN_INI: u16 = 0x002F;
/// `QMI_WLANFW_HOST_CAP_REQ_V01`.
pub const MSG_HOST_CAP: u16 = 0x0034;
/// `QMI_WLFW_REQUEST_MEM_IND_V01` (indication).
pub const IND_REQUEST_MEM: u16 = 0x0035;
/// `QMI_WLANFW_RESPOND_MEM_REQ_V01`.
pub const MSG_RESPOND_MEM: u16 = 0x0036;
/// `QMI_WLFW_FW_MEM_READY_IND_V01` (indication).
pub const IND_FW_MEM_READY: u16 = 0x0037;
/// `QMI_WLFW_FW_READY_IND_V01` in ath12k (ath11k: `FW_INIT_DONE_IND`).
pub const IND_FW_READY: u16 = 0x0038;
/// `QMI_WLANFW_M3_INFO_REQ_V01`.
pub const MSG_M3_INFO: u16 = 0x003C;
/// `QMI_WLFW_COLD_BOOT_CAL_DONE_IND_V01` (ath11k name; ath12k ignores it).
pub const IND_COLD_BOOT_CAL_DONE: u16 = 0x003E;
/// ath11k `QMI_WLANFW_DEVICE_INFO_REQ_V01` — not used by ath12k.
pub const MSG_DEVICE_INFO: u16 = 0x004C;
/// `QMI_WLANFW_PHY_CAP_REQ_V01`.
pub const MSG_PHY_CAP: u16 = 0x0057;
/// `QMI_WLANFW_AUX_UC_INFO_REQ_V01` — only parts with `download_aux_ucode`
/// (not WCN7850).
pub const MSG_AUX_UC_INFO: u16 = 0x005A;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Decoding failure, or the firmware's negative answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The header or a TLV runs past the end of the buffer.
    Truncated,
    /// Wrong message type or id for this parser.
    UnexpectedMessage {
        /// Type byte found.
        msg_type: u8,
        /// Message id found.
        msg_id: u16,
    },
    /// A mandatory TLV is missing.
    MissingTlv(u8),
    /// A TLV value is too short, too long or has too many elements.
    BadTlv(u8),
    /// A mandatory-range TLV (< 0x10) this message does not define (Linux
    /// `qmi_decode` fails on those too).
    UnknownMandatoryTlv(u8),
    /// The response TLV says the request failed (`result != 0`).
    Qmi {
        /// `qmi_response_type_v01.result` (1 = failure).
        result: u16,
        /// `qmi_response_type_v01.error` (`QMI_ERR_*`).
        error: u16,
    },
}

// ---------------------------------------------------------------------------
// Header and messages
// ---------------------------------------------------------------------------

/// `struct qmi_header`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// [`TYPE_REQUEST`], [`TYPE_RESPONSE`] or [`TYPE_INDICATION`].
    pub msg_type: u8,
    /// Transaction id (0 in indications).
    pub txn: u16,
    /// Message id.
    pub msg_id: u16,
    /// Payload length after the header.
    pub len: u16,
}

impl Header {
    /// Reads the header at the start of `msg`.
    pub fn parse(msg: &[u8]) -> Result<Self, Error> {
        let msg_type = *msg.first().ok_or(Error::Truncated)?;
        Ok(Self {
            msg_type,
            txn: le16(msg, 1).ok_or(Error::Truncated)?,
            msg_id: le16(msg, 3).ok_or(Error::Truncated)?,
            len: le16(msg, 5).ok_or(Error::Truncated)?,
        })
    }

    /// The 7 wire bytes.
    #[must_use]
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let t = self.txn.to_le_bytes();
        let m = self.msg_id.to_le_bytes();
        let l = self.len.to_le_bytes();
        [self.msg_type, t[0], t[1], m[0], m[1], l[0], l[1]]
    }
}

/// A QMI message split into header and payload (TLVs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message<'a> {
    /// The header.
    pub header: Header,
    /// Exactly `header.len` bytes of TLVs (bytes after them are ignored).
    pub payload: &'a [u8],
}

impl<'a> Message<'a> {
    /// Iterator over the payload TLVs.
    #[must_use]
    pub fn tlvs(&self) -> TlvIter<'a> {
        tlvs(self.payload)
    }

    /// Value of the first TLV of type `ty`, if any.
    pub fn tlv(&self, ty: u8) -> Result<Option<&'a [u8]>, Error> {
        for t in self.tlvs() {
            let t = t?;
            if t.ty == ty {
                return Ok(Some(t.value));
            }
        }
        Ok(None)
    }
}

/// Splits `msg` into header and payload; fails when the payload length in
/// the header runs past the buffer.
pub fn parse_message(msg: &[u8]) -> Result<Message<'_>, Error> {
    let header = Header::parse(msg)?;
    let end = HEADER_LEN + usize::from(header.len);
    let payload = msg.get(HEADER_LEN..end).ok_or(Error::Truncated)?;
    Ok(Message { header, payload })
}

/// What an incoming message is, for dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incoming {
    /// Answer to our request `txn` with id `msg_id`.
    Response {
        /// Transaction id.
        txn: u16,
        /// Message id.
        msg_id: u16,
    },
    /// Indication `msg_id` ([`IND_REQUEST_MEM`], [`IND_FW_MEM_READY`],
    /// [`IND_FW_READY`], ...).
    Indication(u16),
    /// A request from the firmware (ath12k registers none).
    Request {
        /// Transaction id.
        txn: u16,
        /// Message id.
        msg_id: u16,
    },
}

/// Classifies an incoming message by its header.
pub fn classify(msg: &[u8]) -> Result<Incoming, Error> {
    let m = parse_message(msg)?;
    let h = m.header;
    match h.msg_type {
        TYPE_RESPONSE => Ok(Incoming::Response { txn: h.txn, msg_id: h.msg_id }),
        TYPE_INDICATION => Ok(Incoming::Indication(h.msg_id)),
        TYPE_REQUEST => Ok(Incoming::Request { txn: h.txn, msg_id: h.msg_id }),
        t => Err(Error::UnexpectedMessage { msg_type: t, msg_id: h.msg_id }),
    }
}

fn expect(msg: &[u8], msg_type: u8, msg_id: u16) -> Result<Message<'_>, Error> {
    let m = parse_message(msg)?;
    if m.header.msg_type != msg_type || m.header.msg_id != msg_id {
        return Err(Error::UnexpectedMessage {
            msg_type: m.header.msg_type,
            msg_id: m.header.msg_id,
        });
    }
    Ok(m)
}

/// Checks a response: type 2, id `msg_id`, TLV 0x02 present with
/// `result == 0`. `Err(Error::Qmi{..})` carries the firmware's result/error.
/// Returns the message so a specific parser can read the other TLVs.
pub fn parse_response(msg: &[u8], msg_id: u16) -> Result<Message<'_>, Error> {
    let m = expect(msg, TYPE_RESPONSE, msg_id)?;
    let v = m.tlv(TLV_RESPONSE)?.ok_or(Error::MissingTlv(TLV_RESPONSE))?;
    let result = le16(v, 0).ok_or(Error::BadTlv(TLV_RESPONSE))?;
    let error = le16(v, 2).ok_or(Error::BadTlv(TLV_RESPONSE))?;
    if result != RESULT_SUCCESS {
        return Err(Error::Qmi { result, error });
    }
    Ok(m)
}

// ---------------------------------------------------------------------------
// TLV reader
// ---------------------------------------------------------------------------

/// One TLV.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tlv<'a> {
    /// Type byte.
    pub ty: u8,
    /// Value bytes (length from the TLV).
    pub value: &'a [u8],
}

/// Iterator over TLVs; yields `Err(Truncated)` once and stops on a cut TLV.
#[derive(Debug, Clone)]
pub struct TlvIter<'a> {
    rest: &'a [u8],
}

/// TLVs of a payload.
#[must_use]
pub fn tlvs(payload: &[u8]) -> TlvIter<'_> {
    TlvIter { rest: payload }
}

impl<'a> Iterator for TlvIter<'a> {
    type Item = Result<Tlv<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let rest = self.rest;
        let parsed = (|| {
            let ty = *rest.first()?;
            let len = usize::from(le16(rest, 1)?);
            let value = rest.get(3..3 + len)?;
            Some((Tlv { ty, value }, &rest[3 + len..]))
        })();
        match parsed {
            Some((tlv, tail)) => {
                self.rest = tail;
                Some(Ok(tlv))
            }
            None => {
                self.rest = &[];
                Some(Err(Error::Truncated))
            }
        }
    }
}

/// Sequential little-endian reader over a TLV value (nested structs).
#[derive(Debug, Clone)]
pub struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    /// Reader at the start of `buf`.
    #[must_use]
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    /// Next `n` bytes.
    pub fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let b = self.buf.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(b)
    }
    /// Next `u8`.
    pub fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }
    /// Next `u16` LE.
    pub fn u16(&mut self) -> Option<u16> {
        self.bytes(2).and_then(|b| le16(b, 0))
    }
    /// Next `u32` LE.
    pub fn u32(&mut self) -> Option<u32> {
        self.bytes(4).and_then(|b| le32(b, 0))
    }
    /// Next `u64` LE.
    pub fn u64(&mut self) -> Option<u64> {
        self.bytes(8).and_then(|b| le64(b, 0))
    }
    /// Bytes not read yet.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }
}

// ---------------------------------------------------------------------------
// TLV writer
// ---------------------------------------------------------------------------

/// Appends a `u16` LE.
pub fn put_u16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
/// Appends a `u32` LE.
pub fn put_u32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}
/// Appends a `u64` LE.
pub fn put_u64(v: &mut Vec<u8>, x: u64) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn len16(n: usize) -> [u8; 2] {
    u16::try_from(n).unwrap_or(u16::MAX).to_le_bytes()
}

/// Builds one QMI message: header, then TLVs in call order (call them in
/// increasing TLV order, as the Linux elem_info tables do).
#[derive(Debug, Clone)]
pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    /// Starts a message of `msg_type` (header length patched by [`finish`]).
    ///
    /// [`finish`]: Writer::finish
    #[must_use]
    pub fn new(msg_type: u8, txn: u16, msg_id: u16) -> Self {
        let h = Header { msg_type, txn, msg_id, len: 0 };
        let mut buf = Vec::with_capacity(64);
        buf.extend_from_slice(&h.encode());
        Self { buf }
    }

    /// Starts a request.
    #[must_use]
    pub fn request(txn: u16, msg_id: u16) -> Self {
        Self::new(TYPE_REQUEST, txn, msg_id)
    }

    /// TLV with raw value bytes (also a top-level `QMI_STRING`).
    pub fn tlv(&mut self, ty: u8, value: &[u8]) -> &mut Self {
        self.buf.push(ty);
        self.buf.extend_from_slice(&len16(value.len()));
        self.buf.extend_from_slice(value);
        self
    }

    /// TLV whose value is built by `f` (structs, arrays with count prefix).
    pub fn tlv_with(&mut self, ty: u8, f: impl FnOnce(&mut Vec<u8>)) -> &mut Self {
        self.buf.push(ty);
        let at = self.buf.len();
        self.buf.extend_from_slice(&[0, 0]);
        f(&mut self.buf);
        let n = self.buf.len() - at - 2;
        let l = len16(n);
        self.buf[at] = l[0];
        self.buf[at + 1] = l[1];
        self
    }

    /// `u8` TLV.
    pub fn u8(&mut self, ty: u8, x: u8) -> &mut Self {
        self.tlv(ty, &[x])
    }
    /// `u16` TLV.
    pub fn u16(&mut self, ty: u8, x: u16) -> &mut Self {
        self.tlv(ty, &x.to_le_bytes())
    }
    /// `u32` TLV (also 4-byte enums).
    pub fn u32(&mut self, ty: u8, x: u32) -> &mut Self {
        self.tlv(ty, &x.to_le_bytes())
    }
    /// `u64` TLV.
    pub fn u64(&mut self, ty: u8, x: u64) -> &mut Self {
        self.tlv(ty, &x.to_le_bytes())
    }
    /// Optional `u8` TLV (emitted when `Some`, i.e. `_valid = 1`).
    pub fn opt_u8(&mut self, ty: u8, x: Option<u8>) -> &mut Self {
        if let Some(x) = x {
            self.u8(ty, x);
        }
        self
    }
    /// Optional `u16` TLV.
    pub fn opt_u16(&mut self, ty: u8, x: Option<u16>) -> &mut Self {
        if let Some(x) = x {
            self.u16(ty, x);
        }
        self
    }
    /// Optional `u32` TLV.
    pub fn opt_u32(&mut self, ty: u8, x: Option<u32>) -> &mut Self {
        if let Some(x) = x {
            self.u32(ty, x);
        }
        self
    }
    /// Optional `u64` TLV.
    pub fn opt_u64(&mut self, ty: u8, x: Option<u64>) -> &mut Self {
        if let Some(x) = x {
            self.u64(ty, x);
        }
        self
    }

    /// Patches the payload length and returns the message.
    #[must_use]
    pub fn finish(mut self) -> Vec<u8> {
        let l = len16(self.buf.len() - HEADER_LEN);
        self.buf[5] = l[0];
        self.buf[6] = l[1];
        self.buf
    }
}

fn empty_request(txn: u16, msg_id: u16) -> Vec<u8> {
    Writer::request(txn, msg_id).finish()
}

// ---------------------------------------------------------------------------
// PHY capability (QMI_WLANFW_PHY_CAP_REQ_V01 0x0057)
// ---------------------------------------------------------------------------

/// `qmi_wlanfw_phy_cap_resp_msg_v01` (without the response TLV).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PhyCap {
    /// TLV 0x10 `num_phy` — the number of radios (links).
    pub num_phy: Option<u8>,
    /// TLV 0x11 `board_id`.
    pub board_id: Option<u32>,
    /// TLV 0x13 `single_chip_mlo_support` (WCN7850 MLO advertisement).
    pub single_chip_mlo_support: Option<u8>,
    /// TLV 0x17 `dynamic_ddr_support`.
    pub dynamic_ddr_support: Option<u8>,
}

/// `QMI_WLANFW_PHY_CAP_REQ_V01` — empty request.
#[must_use]
pub fn phy_cap_req(txn: u16) -> Vec<u8> {
    empty_request(txn, MSG_PHY_CAP)
}

/// Parses the PHY capability response.
pub fn parse_phy_cap_resp(msg: &[u8]) -> Result<PhyCap, Error> {
    let m = parse_response(msg, MSG_PHY_CAP)?;
    let mut cap = PhyCap::default();
    for t in m.tlvs() {
        let t = t?;
        let bad = Error::BadTlv(t.ty);
        match t.ty {
            TLV_RESPONSE => {}
            0x10 => cap.num_phy = Some(*t.value.first().ok_or(bad)?),
            0x11 => cap.board_id = Some(le32(t.value, 0).ok_or(bad)?),
            0x13 => cap.single_chip_mlo_support = Some(*t.value.first().ok_or(bad)?),
            0x17 => cap.dynamic_ddr_support = Some(*t.value.first().ok_or(bad)?),
            ty if ty < OPTIONAL_TLV_START => return Err(Error::UnknownMandatoryTlv(ty)),
            _ => {}
        }
    }
    Ok(cap)
}

// ---------------------------------------------------------------------------
// Indication register (QMI_WLANFW_IND_REGISTER_REQ_V01 0x0020)
// ---------------------------------------------------------------------------

/// `QMI_WLANFW_CLIENT_ID` ("LENK" read little-endian).
pub const CLIENT_ID: u32 = 0x4b4e_454c;

/// `ath12k_qmi_fw_ind_register_send`: enables, in TLV order,
/// 0x10 fw_ready, 0x15 client_id = [`CLIENT_ID`], 0x16 request_mem,
/// 0x17 fw_mem_ready, 0x18 fw_init_done, 0x1B cal_done (all = 1).
/// (pin_connect_result 0x14 stays off; 0x11–0x13, 0x19, 0x1A are not sent.)
#[must_use]
pub fn ind_register_req(txn: u16) -> Vec<u8> {
    let mut w = Writer::request(txn, MSG_IND_REGISTER);
    w.u8(0x10, 1) // fw_ready_enable
        .u32(0x15, CLIENT_ID) // client_id
        .u8(0x16, 1) // request_mem_enable
        .u8(0x17, 1) // fw_mem_ready_enable
        .u8(0x18, 1) // fw_init_done_enable
        .u8(0x1B, 1); // cal_done_enable
    w.finish()
}

/// Parses the indication-register response; returns TLV 0x10 `fw_status`.
pub fn parse_ind_register_resp(msg: &[u8]) -> Result<Option<u64>, Error> {
    let m = parse_response(msg, MSG_IND_REGISTER)?;
    match m.tlv(0x10)? {
        Some(v) => Ok(Some(le64(v, 0).ok_or(Error::BadTlv(0x10))?)),
        None => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// Host capability (QMI_WLANFW_HOST_CAP_REQ_V01 0x0034)
// ---------------------------------------------------------------------------

/// nm_modem bit: `SLEEP_CLOCK_SELECT_INTERNAL_BIT`.
pub const NM_MODEM_SLEEP_CLOCK_INTERNAL: u8 = 0x02;
/// nm_modem bit: `HOST_CSTATE_BIT` (non-Qualcomm platform).
pub const NM_MODEM_HOST_CSTATE: u8 = 0x04;
/// nm_modem bit: `PLATFORM_CAP_PCIE_GLOBAL_RESET`.
pub const NM_MODEM_PCIE_GLOBAL_RESET: u8 = 0x08;
/// `CNSS_QDSS_CFG_MISS_V01` (bit number in feature_list).
pub const CNSS_QDSS_CFG_MISS: u32 = 3;
/// `CNSS_PCIE_PERST_NO_PULL_V01`.
pub const CNSS_PCIE_PERST_NO_PULL: u32 = 4;
/// `CNSS_AUX_UC_SUPPORT_V01`.
pub const CNSS_AUX_UC_SUPPORT: u32 = 6;
/// WCN7850 `qmi_cnss_feature_bitmap` = BIT(3) | BIT(4) = 0x18.
pub const FEATURE_LIST_WCN7850: u64 = (1 << CNSS_QDSS_CFG_MISS) | (1 << CNSS_PCIE_PERST_NO_PULL);
/// `ATH12K_QMI_MEMORY_MODE_DEFAULT` (WCN7850 always uses it).
pub const MEM_MODE_DEFAULT: u8 = 0;
/// `ATH12K_QMI_MEMORY_MODE_LOW_512_M`.
pub const MEM_MODE_LOW_512M: u8 = 1;
/// WCN7850 `def_num_link` — radios assumed when PHY_CAP gives none.
pub const DEF_NUM_LINK_WCN7850: u8 = 2;
/// WCN7850 `max_mlo_peer`.
pub const MAX_MLO_PEER_WCN7850: u16 = 32;
/// `ATH12K_INVALID_GROUP_ID` — group id of a single-device group (PC, no DT).
pub const INVALID_GROUP_ID: u8 = 0xFF;
/// `QMI_WLFW_MAX_NUM_MLO_CHIPS_V01`.
pub const MAX_NUM_MLO_CHIPS: usize = 3;
/// `QMI_WLFW_MAX_NUM_MLO_LINKS_PER_CHIP_V01`.
pub const MAX_NUM_MLO_LINKS_PER_CHIP: usize = 2;

/// `wlfw_host_mlo_chip_info_s_v01` (6 bytes on the wire).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MloChipInfo {
    /// `chip_id` (device id in the group).
    pub chip_id: u8,
    /// `num_local_links` (= radios of that device).
    pub num_local_links: u8,
    /// `hw_link_id[2]`.
    pub hw_link_id: [u8; MAX_NUM_MLO_LINKS_PER_CHIP],
    /// `valid_mlo_link_id[2]`.
    pub valid_mlo_link_id: [u8; MAX_NUM_MLO_LINKS_PER_CHIP],
}

/// The MLO block of the host capability (TLVs 0x21..0x26, sent together).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HostCapMlo {
    /// 0x22 `mlo_chip_id` (`ab->device_id`, 0 for a single device).
    pub chip_id: u16,
    /// 0x23 `mlo_group_id` (`ag->id`).
    pub group_id: u8,
    /// 0x24 `max_mlo_peer`.
    pub max_mlo_peer: u16,
    /// 0x25 `mlo_num_chips`.
    pub num_chips: u8,
    /// 0x26 `mlo_chip_info[3]` — static array, always 3 entries on the wire.
    pub chip_info: [MloChipInfo; MAX_NUM_MLO_CHIPS],
}

/// `qmi_wlanfw_host_cap_req_msg_v01` — the fields ath12k may set
/// (gpios 0x12, platform_name 0x1E, ddr_range 0x1F, host_build_type 0x20 are
/// never sent by ath12k and are left out).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HostCap {
    /// 0x10 `num_clients`.
    pub num_clients: Option<u32>,
    /// 0x11 `wake_msi`.
    pub wake_msi: Option<u32>,
    /// 0x13 `nm_modem` (`NM_MODEM_*` bits).
    pub nm_modem: Option<u8>,
    /// 0x14 `bdf_support`.
    pub bdf_support: Option<u8>,
    /// 0x15 `bdf_cache_support`.
    pub bdf_cache_support: Option<u8>,
    /// 0x16 `m3_support`.
    pub m3_support: Option<u8>,
    /// 0x17 `m3_cache_support`.
    pub m3_cache_support: Option<u8>,
    /// 0x18 `cal_filesys_support`.
    pub cal_filesys_support: Option<u8>,
    /// 0x19 `cal_cache_support`.
    pub cal_cache_support: Option<u8>,
    /// 0x1A `cal_done`.
    pub cal_done: Option<u8>,
    /// 0x1B `mem_bucket`.
    pub mem_bucket: Option<u32>,
    /// 0x1C `mem_cfg_mode`.
    pub mem_cfg_mode: Option<u8>,
    /// 0x1D `cal_duraiton` (sic).
    pub cal_duration: Option<u16>,
    /// 0x21..0x26 MLO (0x21 `mlo_capable` = 1 when `Some`).
    pub mlo: Option<HostCapMlo>,
    /// 0x27 `feature_list`.
    pub feature_list: Option<u64>,
    /// 0x33 `dynamic_mem_support`.
    pub dynamic_mem_support: Option<u8>,
}

impl HostCap {
    /// What `ath12k_qmi_host_cap_send` sends for a single WCN7850 on PCIe.
    ///
    /// `phy` is the PHY_CAP answer (`None` if the request failed);
    /// `cal_done` is `ab->qmi.cal_done` (0 on a normal boot).
    ///
    /// num_clients 1, nm_modem 0x0E (internal sleep clock), bdf_support 1,
    /// m3_support 1, m3_cache_support 1, cal_done, mem_cfg_mode 0,
    /// feature_list 0x18; MLO block only when the firmware reported
    /// `single_chip_mlo_support` (then device 0, group 0xFF, 1 chip with
    /// `num_phy` links, else [`DEF_NUM_LINK_WCN7850`]); dynamic_mem_support 1
    /// when the firmware reported `num_phy` and `dynamic_ddr_support != 0`.
    #[must_use]
    pub fn wcn7850(phy: Option<&PhyCap>, cal_done: u8) -> Self {
        // ath12k_qmi_phy_cap_send: single_chip_mlo_support is taken before
        // the num_phy check; num_radios falls back to def_num_link;
        // dynamic_ddr_support only when num_phy was valid.
        let single_chip_mlo = phy.and_then(|p| p.single_chip_mlo_support).unwrap_or(0) != 0;
        let num_radios = phy.and_then(|p| p.num_phy).unwrap_or(DEF_NUM_LINK_WCN7850);
        let dynamic_ddr = phy
            .filter(|p| p.num_phy.is_some())
            .and_then(|p| p.dynamic_ddr_support)
            .unwrap_or(0)
            != 0;

        // ath12k_host_cap_parse_mlo for a one-device group (no device tree).
        let mlo = if single_chip_mlo && num_radios != 0 && num_radios != u8::MAX {
            let mut info = MloChipInfo { chip_id: 0, num_local_links: num_radios, ..Default::default() };
            for j in 0..usize::from(num_radios).min(MAX_NUM_MLO_LINKS_PER_CHIP) {
                info.hw_link_id[j] = j as u8; // hw_link_id_base 0 + j
                info.valid_mlo_link_id[j] = 1;
            }
            let mut chip_info = [MloChipInfo::default(); MAX_NUM_MLO_CHIPS];
            chip_info[0] = info;
            Some(HostCapMlo {
                chip_id: 0,
                group_id: INVALID_GROUP_ID,
                max_mlo_peer: MAX_MLO_PEER_WCN7850,
                num_chips: 1,
                chip_info,
            })
        } else {
            None
        };

        Self {
            num_clients: Some(1),
            nm_modem: Some(
                NM_MODEM_HOST_CSTATE | NM_MODEM_SLEEP_CLOCK_INTERNAL | NM_MODEM_PCIE_GLOBAL_RESET,
            ),
            bdf_support: Some(1),
            m3_support: Some(1),
            m3_cache_support: Some(1),
            cal_done: Some(cal_done),
            mem_cfg_mode: Some(MEM_MODE_DEFAULT),
            mlo,
            feature_list: Some(FEATURE_LIST_WCN7850),
            dynamic_mem_support: if dynamic_ddr { Some(1) } else { None },
            ..Self::default()
        }
    }
}

/// `QMI_WLANFW_HOST_CAP_REQ_V01` with the given fields (TLV order of
/// `qmi_wlanfw_host_cap_req_msg_v01_ei`).
#[must_use]
pub fn host_cap_req(txn: u16, cap: &HostCap) -> Vec<u8> {
    let mut w = Writer::request(txn, MSG_HOST_CAP);
    w.opt_u32(0x10, cap.num_clients)
        .opt_u32(0x11, cap.wake_msi)
        .opt_u8(0x13, cap.nm_modem)
        .opt_u8(0x14, cap.bdf_support)
        .opt_u8(0x15, cap.bdf_cache_support)
        .opt_u8(0x16, cap.m3_support)
        .opt_u8(0x17, cap.m3_cache_support)
        .opt_u8(0x18, cap.cal_filesys_support)
        .opt_u8(0x19, cap.cal_cache_support)
        .opt_u8(0x1A, cap.cal_done)
        .opt_u32(0x1B, cap.mem_bucket)
        .opt_u8(0x1C, cap.mem_cfg_mode)
        .opt_u16(0x1D, cap.cal_duration);
    if let Some(mlo) = &cap.mlo {
        w.u8(0x21, 1) // mlo_capable
            .u16(0x22, mlo.chip_id)
            .u8(0x23, mlo.group_id)
            .u16(0x24, mlo.max_mlo_peer)
            .u8(0x25, mlo.num_chips)
            .tlv_with(0x26, |v| {
                for c in &mlo.chip_info {
                    v.push(c.chip_id);
                    v.push(c.num_local_links);
                    v.extend_from_slice(&c.hw_link_id);
                    v.extend_from_slice(&c.valid_mlo_link_id);
                }
            });
    }
    w.opt_u64(0x27, cap.feature_list).opt_u8(0x33, cap.dynamic_mem_support);
    w.finish()
}

// ---------------------------------------------------------------------------
// Firmware memory (REQUEST_MEM_IND 0x0035, RESPOND_MEM_REQ 0x0036)
// ---------------------------------------------------------------------------

/// `HOST_DDR_REGION_TYPE`.
pub const MEM_HOST_DDR: u32 = 0x1;
/// `BDF_MEM_REGION_TYPE`.
pub const MEM_BDF: u32 = 0x2;
/// `M3_DUMP_REGION_TYPE`.
pub const MEM_M3_DUMP: u32 = 0x3;
/// `CALDB_MEM_REGION_TYPE`.
pub const MEM_CALDB: u32 = 0x4;
/// `MLO_GLOBAL_MEM_REGION_TYPE`.
pub const MEM_MLO_GLOBAL: u32 = 0x8;
/// `PAGEABLE_MEM_REGION_TYPE`.
pub const MEM_PAGEABLE: u32 = 0x9;
/// `LPASS_SHARED_V01_REGION_TYPE`.
pub const MEM_LPASS_SHARED: u32 = 0xb;
/// `ATH12K_QMI_WLANFW_MAX_NUM_MEM_SEG_V01`.
pub const MAX_NUM_MEM_SEG: usize = 52;
/// `QMI_WLANFW_MAX_NUM_MEM_CFG_V01`.
pub const MAX_NUM_MEM_CFG: usize = 2;
/// WCN7850 `qmi_max_chunk_size` — bigger segments may be refused (delayed).
pub const MAX_CHUNK_SIZE_WCN7850: u32 = 512 * 1024;
/// Alignment of every segment base (`ath12k_qmi_alloc_chunk`, SZ_64K).
pub const MEM_CHUNK_ALIGN: u64 = 64 * 1024;

/// Whether `ath12k_qmi_alloc_target_mem_chunk` allocates host memory for
/// this segment type (HOST_DDR, M3_DUMP, PAGEABLE, CALDB, LPASS_SHARED,
/// MLO_GLOBAL); other types are answered with address 0.
#[must_use]
pub fn mem_type_host_allocates(mem_type: u32) -> bool {
    matches!(
        mem_type,
        MEM_HOST_DDR | MEM_M3_DUMP | MEM_PAGEABLE | MEM_CALDB | MEM_LPASS_SHARED | MEM_MLO_GLOBAL
    )
}

/// `qmi_wlanfw_mem_cfg_s_v01` (13 bytes on the wire).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemCfg {
    /// `offset`.
    pub offset: u64,
    /// `size`.
    pub size: u32,
    /// `secure_flag`.
    pub secure_flag: u8,
}

/// `qmi_wlanfw_mem_seg_s_v01` — one segment the firmware asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemSegRequest {
    /// `size` in bytes.
    pub size: u32,
    /// `type` (`MEM_*`).
    pub mem_type: u32,
    /// `mem_cfg[]` (up to 2; ath12k ignores it).
    pub mem_cfg: Vec<MemCfg>,
}

/// Parses `QMI_WLFW_REQUEST_MEM_IND_V01`: TLV 0x01 = `u8` count, then per
/// segment size `u32`, type `u32`, `u8` mem_cfg count, mem_cfg entries.
pub fn parse_request_mem_ind(msg: &[u8]) -> Result<Vec<MemSegRequest>, Error> {
    let m = expect(msg, TYPE_INDICATION, IND_REQUEST_MEM)?;
    let v = m.tlv(0x01)?.ok_or(Error::MissingTlv(0x01))?;
    let bad = Error::BadTlv(0x01);
    let mut c = Cursor::new(v);
    let n = usize::from(c.u8().ok_or(bad)?);
    if n > MAX_NUM_MEM_SEG {
        return Err(bad);
    }
    let mut segs = Vec::with_capacity(n);
    for _ in 0..n {
        let size = c.u32().ok_or(bad)?;
        let mem_type = c.u32().ok_or(bad)?;
        let ncfg = usize::from(c.u8().ok_or(bad)?);
        if ncfg > MAX_NUM_MEM_CFG {
            return Err(bad);
        }
        let mut mem_cfg = Vec::with_capacity(ncfg);
        for _ in 0..ncfg {
            mem_cfg.push(MemCfg {
                offset: c.u64().ok_or(bad)?,
                size: c.u32().ok_or(bad)?,
                secure_flag: c.u8().ok_or(bad)?,
            });
        }
        segs.push(MemSegRequest { size, mem_type, mem_cfg });
    }
    for t in m.tlvs() {
        let t = t?;
        if t.ty != 0x01 && t.ty < OPTIONAL_TLV_START {
            return Err(Error::UnknownMandatoryTlv(t.ty));
        }
    }
    Ok(segs)
}

/// `qmi_wlanfw_mem_seg_resp_s_v01` — memory the host gives (17 bytes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemSegResponse {
    /// `addr` — bus/physical address (64 KiB aligned), 0 if not allocated.
    pub addr: u64,
    /// `size` (as requested).
    pub size: u32,
    /// `type` (as requested).
    pub mem_type: u32,
    /// `restore` (Linux: 0).
    pub restore: u8,
}

/// `QMI_WLANFW_RESPOND_MEM_REQ_V01`: TLV 0x01 = `u8` count + segments
/// (addr `u64`, size `u32`, type `u32`, restore `u8`). An empty slice gives
/// the "delayed" answer (count 0). At most 52 segments are encoded.
#[must_use]
pub fn respond_mem_req(txn: u16, segs: &[MemSegResponse]) -> Vec<u8> {
    let segs = &segs[..segs.len().min(MAX_NUM_MEM_SEG)];
    let mut w = Writer::request(txn, MSG_RESPOND_MEM);
    w.tlv_with(0x01, |v| {
        v.push(segs.len() as u8);
        for s in segs {
            put_u64(v, s.addr);
            put_u32(v, s.size);
            put_u32(v, s.mem_type);
            v.push(s.restore);
        }
    });
    w.finish()
}

// ---------------------------------------------------------------------------
// Target capability (QMI_WLANFW_CAP_REQ_V01 0x0024)
// ---------------------------------------------------------------------------

/// `ATH12K_QMI_WLANFW_MAX_TIMESTAMP_LEN_V01`.
pub const MAX_TIMESTAMP_LEN: usize = 32;
/// `ATH12K_QMI_WLANFW_MAX_BUILD_ID_LEN_V01`.
pub const MAX_BUILD_ID_LEN: usize = 128;
/// `ATH12K_QMI_WLFW_MAX_DEV_MEM_NUM_V01`.
pub const MAX_DEV_MEM_NUM: usize = 4;
/// `ATH12K_BOARD_ID_DEFAULT` — used when the firmware gives no board id.
pub const BOARD_ID_DEFAULT: u32 = 0xFF;

/// `qmi_wlanfw_dev_mem_info_s_v01`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DevMem {
    /// `start`.
    pub start: u64,
    /// `size`.
    pub size: u64,
}

/// `qmi_wlanfw_cap_resp_msg_v01`, flattened. Strings are the raw bytes
/// (normally ASCII, no NUL).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetCap {
    /// 0x10 `chip_info.chip_id`.
    pub chip_id: Option<u32>,
    /// 0x10 `chip_info.chip_family`.
    pub chip_family: Option<u32>,
    /// 0x11 `board_info.board_id`.
    pub board_id: Option<u32>,
    /// 0x12 `soc_info.soc_id`.
    pub soc_id: Option<u32>,
    /// 0x13 `fw_version_info.fw_version`.
    pub fw_version: Option<u32>,
    /// 0x13 `fw_version_info.fw_build_timestamp` (empty when absent).
    pub fw_build_timestamp: Vec<u8>,
    /// 0x14 `fw_build_id` (empty when absent).
    pub fw_build_id: Vec<u8>,
    /// 0x15 `num_macs`.
    pub num_macs: Option<u8>,
    /// 0x16 `voltage_mv`.
    pub voltage_mv: Option<u32>,
    /// 0x17 `time_freq_hz`.
    pub time_freq_hz: Option<u32>,
    /// 0x18 `otp_version`.
    pub otp_version: Option<u32>,
    /// 0x19 `eeprom_caldata_read_timeout` (present = cal data in EEPROM).
    pub eeprom_caldata_read_timeout: Option<u32>,
    /// 0x1A `fw_caps`.
    pub fw_caps: Option<u64>,
    /// 0x1B `rd_card_chain_cap`.
    pub rd_card_chain_cap: Option<u32>,
    /// 0x1C `dev_mem[4]` (CMEM is index 0).
    pub dev_mem: Option<[DevMem; MAX_DEV_MEM_NUM]>,
}

impl TargetCap {
    /// Board id as Linux uses it: TLV 0x11, else [`BOARD_ID_DEFAULT`].
    #[must_use]
    pub fn board_id_or_default(&self) -> u32 {
        self.board_id.unwrap_or(BOARD_ID_DEFAULT)
    }
}

/// `QMI_WLANFW_CAP_REQ_V01` — empty request.
#[must_use]
pub fn cap_req(txn: u16) -> Vec<u8> {
    empty_request(txn, MSG_CAP)
}

/// Parses the target capability response; unknown optional TLVs are skipped.
pub fn parse_cap_resp(msg: &[u8]) -> Result<TargetCap, Error> {
    let m = parse_response(msg, MSG_CAP)?;
    let mut cap = TargetCap::default();
    for t in m.tlvs() {
        let t = t?;
        let bad = Error::BadTlv(t.ty);
        let v = t.value;
        match t.ty {
            TLV_RESPONSE => {}
            0x10 => {
                cap.chip_id = Some(le32(v, 0).ok_or(bad)?);
                cap.chip_family = Some(le32(v, 4).ok_or(bad)?);
            }
            0x11 => cap.board_id = Some(le32(v, 0).ok_or(bad)?),
            0x12 => cap.soc_id = Some(le32(v, 0).ok_or(bad)?),
            0x13 => {
                // fw_version u32, then a nested QMI_STRING: u8 length + bytes.
                let mut c = Cursor::new(v);
                let ver = c.u32().ok_or(bad)?;
                let n = usize::from(c.u8().ok_or(bad)?);
                if n >= MAX_TIMESTAMP_LEN {
                    return Err(bad);
                }
                cap.fw_version = Some(ver);
                cap.fw_build_timestamp = c.bytes(n).ok_or(bad)?.to_vec();
            }
            0x14 => {
                // Top-level QMI_STRING: the whole value, shorter than 128.
                if v.len() >= MAX_BUILD_ID_LEN {
                    return Err(bad);
                }
                cap.fw_build_id = v.to_vec();
            }
            0x15 => cap.num_macs = Some(*v.first().ok_or(bad)?),
            0x16 => cap.voltage_mv = Some(le32(v, 0).ok_or(bad)?),
            0x17 => cap.time_freq_hz = Some(le32(v, 0).ok_or(bad)?),
            0x18 => cap.otp_version = Some(le32(v, 0).ok_or(bad)?),
            0x19 => cap.eeprom_caldata_read_timeout = Some(le32(v, 0).ok_or(bad)?),
            0x1A => cap.fw_caps = Some(le64(v, 0).ok_or(bad)?),
            0x1B => cap.rd_card_chain_cap = Some(le32(v, 0).ok_or(bad)?),
            0x1C => {
                let mut c = Cursor::new(v);
                let mut mem = [DevMem::default(); MAX_DEV_MEM_NUM];
                for d in &mut mem {
                    d.start = c.u64().ok_or(bad)?;
                    d.size = c.u64().ok_or(bad)?;
                }
                cap.dev_mem = Some(mem);
            }
            ty if ty < OPTIONAL_TLV_START => return Err(Error::UnknownMandatoryTlv(ty)),
            _ => {}
        }
    }
    Ok(cap)
}

// ---------------------------------------------------------------------------
// Board data download (QMI_WLANFW_BDF_DOWNLOAD_REQ_V01 0x0025)
// ---------------------------------------------------------------------------

/// `QMI_WLANFW_MAX_DATA_SIZE_V01` — bytes per BDF_DOWNLOAD chunk.
pub const MAX_DATA_SIZE: usize = 6144;
/// WCN7850 `fw.board_size` — board data and regdb are cut to this length.
pub const BOARD_SIZE_WCN7850: usize = 256 * 1024;
/// `ATH12K_QMI_BDF_TYPE_BIN`.
pub const BDF_TYPE_BIN: u8 = 0;
/// `ATH12K_QMI_BDF_TYPE_ELF`.
pub const BDF_TYPE_ELF: u8 = 1;
/// `ATH12K_QMI_BDF_TYPE_REGDB`.
pub const BDF_TYPE_REGDB: u8 = 4;
/// `ATH12K_QMI_BDF_TYPE_CALIBRATION` (the request id; on the wire Linux then
/// sends `FILE_TYPE_CALDATA`/`FILE_TYPE_EEPROM` as bdf_type).
pub const BDF_TYPE_CALIBRATION: u8 = 5;
/// `ATH12K_QMI_FILE_TYPE_BDF_GOLDEN`.
pub const FILE_TYPE_BDF_GOLDEN: u8 = 0;
/// `ATH12K_QMI_FILE_TYPE_CALDATA`.
pub const FILE_TYPE_CALDATA: u8 = 2;
/// `ATH12K_QMI_FILE_TYPE_EEPROM`.
pub const FILE_TYPE_EEPROM: u8 = 3;

/// Board-data type for `data`: ELF when it starts with `\x7fELF`, else BIN
/// (`ath12k_qmi_load_bdf_qmi`).
#[must_use]
pub fn bdf_type_for(data: &[u8]) -> u8 {
    if data.starts_with(b"\x7fELF") {
        BDF_TYPE_ELF
    } else {
        BDF_TYPE_BIN
    }
}

/// One BDF_DOWNLOAD chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BdfSegment<'a> {
    /// `seg_id` — 0, 1, 2, ...
    pub seg_id: u32,
    /// `total_size` — Linux sends the bytes REMAINING from this chunk on
    /// (not the file size).
    pub remaining: u32,
    /// `data` (at most [`MAX_DATA_SIZE`]).
    pub data: &'a [u8],
    /// `end` — set on the last chunk.
    pub end: bool,
}

/// Iterator over the chunks of a file ([`bdf_segments`]).
#[derive(Debug, Clone)]
pub struct BdfSegments<'a> {
    rest: &'a [u8],
    seg_id: u32,
}

/// Splits `file` into BDF_DOWNLOAD chunks of 6144 bytes. An empty file
/// gives no chunk (Linux sends nothing). Cut the file to
/// [`BOARD_SIZE_WCN7850`] before.
#[must_use]
pub fn bdf_segments(file: &[u8]) -> BdfSegments<'_> {
    BdfSegments { rest: file, seg_id: 0 }
}

impl<'a> Iterator for BdfSegments<'a> {
    type Item = BdfSegment<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let n = self.rest.len().min(MAX_DATA_SIZE);
        let (data, tail) = self.rest.split_at(n);
        let seg = BdfSegment {
            seg_id: self.seg_id,
            remaining: u32::try_from(self.rest.len()).unwrap_or(u32::MAX),
            data,
            end: tail.is_empty(),
        };
        self.rest = tail;
        self.seg_id = self.seg_id.wrapping_add(1);
        Some(seg)
    }
}

/// `QMI_WLANFW_BDF_DOWNLOAD_REQ_V01` for one chunk: 0x01 valid=1,
/// 0x10 file_id (= board id), 0x11 total_size (remaining), 0x12 seg_id,
/// 0x13 data (`u16` length + bytes), 0x14 end, 0x15 bdf_type.
/// Data longer than 6144 bytes is cut.
#[must_use]
pub fn bdf_download_req(txn: u16, file_id: u32, bdf_type: u8, seg: &BdfSegment<'_>) -> Vec<u8> {
    let data = &seg.data[..seg.data.len().min(MAX_DATA_SIZE)];
    let mut w = Writer::request(txn, MSG_BDF_DOWNLOAD);
    w.u8(0x01, 1) // valid
        .u32(0x10, file_id) // file_id (enum, 4 bytes)
        .u32(0x11, seg.remaining) // total_size
        .u32(0x12, seg.seg_id) // seg_id
        .tlv_with(0x13, |v| {
            put_u16(v, data.len() as u16); // QMI_DATA_LEN of sizeof(u16)
            v.extend_from_slice(data);
        })
        .u8(0x14, u8::from(seg.end)) // end
        .u8(0x15, bdf_type); // bdf_type
    w.finish()
}

// ---------------------------------------------------------------------------
// M3 (QMI_WLANFW_M3_INFO_REQ_V01 0x003C)
// ---------------------------------------------------------------------------

/// `QMI_WLANFW_M3_INFO_REQ_V01`: 0x01 addr `u64`, 0x02 size `u32` of the
/// `m3.bin` copy in DMA memory.
#[must_use]
pub fn m3_info_req(txn: u16, addr: u64, size: u32) -> Vec<u8> {
    let mut w = Writer::request(txn, MSG_M3_INFO);
    w.u64(0x01, addr).u32(0x02, size);
    w.finish()
}

// ---------------------------------------------------------------------------
// WLAN INI / MODE (0x002F, 0x0022)
// ---------------------------------------------------------------------------

/// `ATH12K_QMI_FIRMWARE_MODE_NORMAL` — mission mode.
pub const MODE_NORMAL: u32 = 0;
/// `ATH12K_QMI_FIRMWARE_MODE_FTM` — factory test.
pub const MODE_FTM: u32 = 1;
/// `ATH12K_QMI_FIRMWARE_MODE_OFF`.
pub const MODE_OFF: u32 = 4;

/// `ATH12K_QMI_WLANFW_WLAN_INI_REQ_V01`: 0x10 enable_fwlog (Linux: 1).
#[must_use]
pub fn wlan_ini_req(txn: u16, enable_fwlog: bool) -> Vec<u8> {
    let mut w = Writer::request(txn, MSG_WLAN_INI);
    w.u8(0x10, u8::from(enable_fwlog));
    w.finish()
}

/// `QMI_WLANFW_WLAN_MODE_REQ_V01`: 0x01 mode `u32`, 0x10 hw_debug = 0.
#[must_use]
pub fn wlan_mode_req(txn: u16, mode: u32) -> Vec<u8> {
    let mut w = Writer::request(txn, MSG_WLAN_MODE);
    w.u32(0x01, mode).u8(0x10, 0);
    w.finish()
}

// ---------------------------------------------------------------------------
// WLAN config (QMI_WLANFW_WLAN_CFG_REQ_V01 0x0023) and the WCN7850 tables
// ---------------------------------------------------------------------------

/// `PIPEDIR_NONE`.
pub const PIPEDIR_NONE: u32 = 0;
/// `PIPEDIR_IN` — target → host.
pub const PIPEDIR_IN: u32 = 1;
/// `PIPEDIR_OUT` — host → target.
pub const PIPEDIR_OUT: u32 = 2;
/// `PIPEDIR_INOUT`.
pub const PIPEDIR_INOUT: u32 = 3;
/// `PIPEDIR_INOUT_H2H` — host to host.
pub const PIPEDIR_INOUT_H2H: u32 = 4;
/// `CE_ATTR_FLAGS`.
pub const CE_ATTR_FLAGS: u32 = 0;
/// `CE_ATTR_DIS_INTR` — no interrupt on copy completion.
pub const CE_ATTR_DIS_INTR: u32 = 8;

/// HTC service ids (`SVC(group, idx)` = group << 8 | idx).
/// `ATH12K_HTC_SVC_ID_RSVD_CTRL`.
pub const HTC_SVC_RSVD_CTRL: u32 = 0x0001;
/// `ATH12K_HTC_SVC_ID_WMI_CONTROL`.
pub const HTC_SVC_WMI_CONTROL: u32 = 0x0100;
/// `ATH12K_HTC_SVC_ID_WMI_DATA_BE`.
pub const HTC_SVC_WMI_DATA_BE: u32 = 0x0101;
/// `ATH12K_HTC_SVC_ID_WMI_DATA_BK`.
pub const HTC_SVC_WMI_DATA_BK: u32 = 0x0102;
/// `ATH12K_HTC_SVC_ID_WMI_DATA_VI`.
pub const HTC_SVC_WMI_DATA_VI: u32 = 0x0103;
/// `ATH12K_HTC_SVC_ID_WMI_DATA_VO`.
pub const HTC_SVC_WMI_DATA_VO: u32 = 0x0104;
/// `ATH12K_HTC_SVC_ID_HTT_DATA_MSG`.
pub const HTC_SVC_HTT_DATA_MSG: u32 = 0x0300;

/// `QMI_WLANFW_MAX_STR_LEN_V01` (host version string).
pub const MAX_STR_LEN: usize = 16;
/// `QMI_WLANFW_MAX_NUM_CE_V01`.
pub const MAX_NUM_CE: usize = 12;
/// `QMI_WLANFW_MAX_NUM_SVC_V01`.
pub const MAX_NUM_SVC: usize = 24;
/// `QMI_WLANFW_MAX_NUM_SHADOW_REG_V3_V01`.
pub const MAX_NUM_SHADOW_REG_V3: usize = 60;
/// `ATH12K_HOST_VERSION_STRING`.
pub const HOST_VERSION: &str = "WIN";

/// `struct ce_pipe_config` / `qmi_wlanfw_ce_tgt_pipe_cfg_s_v01` (20 bytes
/// on the wire; the Linux `reserved` word is not sent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CePipeConfig {
    /// `pipenum`.
    pub pipe_num: u32,
    /// `pipedir` (`PIPEDIR_*`).
    pub pipe_dir: u32,
    /// `nentries`.
    pub nentries: u32,
    /// `nbytes_max`.
    pub nbytes_max: u32,
    /// `flags` (`CE_ATTR_*`).
    pub flags: u32,
}

const fn ce(pipe_num: u32, pipe_dir: u32, nentries: u32, nbytes_max: u32, flags: u32) -> CePipeConfig {
    CePipeConfig { pipe_num, pipe_dir, nentries, nbytes_max, flags }
}

/// `ath12k_wifi7_target_ce_config_wlan_wcn7850` (`wifi7/ce.c`), CE0..CE8
/// (CE9..11 belong to MHI).
pub const TARGET_CE_CONFIG_WCN7850: [CePipeConfig; 9] = [
    ce(0, PIPEDIR_OUT, 32, 2048, CE_ATTR_FLAGS), // host->target HTC control, raw streams
    ce(1, PIPEDIR_IN, 32, 2048, CE_ATTR_FLAGS),  // target->host HTT + HTC control
    ce(2, PIPEDIR_IN, 32, 2048, CE_ATTR_FLAGS),  // target->host WMI
    ce(3, PIPEDIR_OUT, 32, 2048, CE_ATTR_FLAGS), // host->target WMI
    ce(4, PIPEDIR_OUT, 256, 256, CE_ATTR_FLAGS | CE_ATTR_DIS_INTR), // host->target HTT
    ce(5, PIPEDIR_IN, 32, 2048, CE_ATTR_FLAGS),  // target->host pktlog
    ce(6, PIPEDIR_INOUT, 32, 16384, CE_ATTR_FLAGS), // target autonomous hif_memcpy
    ce(7, PIPEDIR_INOUT_H2H, 0, 0, CE_ATTR_FLAGS | CE_ATTR_DIS_INTR), // host only
    ce(8, PIPEDIR_INOUT, 32, 16384, CE_ATTR_FLAGS), // target->host, IPA only
];

/// `struct service_to_pipe` / `qmi_wlanfw_ce_svc_pipe_cfg_s_v01` (12 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceToPipe {
    /// HTC service id (`HTC_SVC_*`).
    pub service_id: u32,
    /// `pipedir`.
    pub pipe_dir: u32,
    /// `pipenum`.
    pub pipe_num: u32,
}

const fn svc(service_id: u32, pipe_dir: u32, pipe_num: u32) -> ServiceToPipe {
    ServiceToPipe { service_id, pipe_dir, pipe_num }
}

/// `ath12k_wifi7_target_service_to_ce_map_wlan_wcn7850` without the zero
/// terminator (`svc_to_ce_map_len = 14`).
pub const SERVICE_TO_CE_MAP_WCN7850: [ServiceToPipe; 14] = [
    svc(HTC_SVC_WMI_DATA_VO, PIPEDIR_OUT, 3),
    svc(HTC_SVC_WMI_DATA_VO, PIPEDIR_IN, 2),
    svc(HTC_SVC_WMI_DATA_BK, PIPEDIR_OUT, 3),
    svc(HTC_SVC_WMI_DATA_BK, PIPEDIR_IN, 2),
    svc(HTC_SVC_WMI_DATA_BE, PIPEDIR_OUT, 3),
    svc(HTC_SVC_WMI_DATA_BE, PIPEDIR_IN, 2),
    svc(HTC_SVC_WMI_DATA_VI, PIPEDIR_OUT, 3),
    svc(HTC_SVC_WMI_DATA_VI, PIPEDIR_IN, 2),
    svc(HTC_SVC_WMI_CONTROL, PIPEDIR_OUT, 3),
    svc(HTC_SVC_WMI_CONTROL, PIPEDIR_IN, 2),
    svc(HTC_SVC_RSVD_CTRL, PIPEDIR_OUT, 0),
    svc(HTC_SVC_RSVD_CTRL, PIPEDIR_IN, 2),
    svc(HTC_SVC_HTT_DATA_MSG, PIPEDIR_OUT, 4),
    svc(HTC_SVC_HTT_DATA_MSG, PIPEDIR_IN, 1),
];

/// Contents of a WLAN_CFG request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WlanCfg<'a> {
    /// 0x10 `host_version` (cut to 16 bytes).
    pub host_version: &'a str,
    /// 0x11 `tgt_cfg[]` (at most 12 encoded).
    pub tgt_ce: &'a [CePipeConfig],
    /// 0x12 `svc_cfg[]` (at most 24 encoded).
    pub svc_to_ce: &'a [ServiceToPipe],
    /// 0x17 `shadow_reg_v3[]` addresses (at most 60); `None` = TLV not sent
    /// (`supports_shadow_regs = false`). WCN7850 sends it, even when empty.
    pub shadow_reg_v3: Option<&'a [u32]>,
}

impl<'a> WlanCfg<'a> {
    /// WCN7850 defaults: "WIN", the two tables above, the given shadow
    /// register addresses (`ath12k_ce_get_shadow_config`).
    #[must_use]
    pub fn wcn7850(shadow_reg_v3: &'a [u32]) -> Self {
        Self {
            host_version: HOST_VERSION,
            tgt_ce: &TARGET_CE_CONFIG_WCN7850,
            svc_to_ce: &SERVICE_TO_CE_MAP_WCN7850,
            shadow_reg_v3: Some(shadow_reg_v3),
        }
    }
}

/// `QMI_WLANFW_WLAN_CFG_REQ_V01` for WCN7850 (see [`WlanCfg::wcn7850`]).
#[must_use]
pub fn wlan_cfg_req(txn: u16, shadow_reg_v3: &[u32]) -> Vec<u8> {
    wlan_cfg_req_with(txn, &WlanCfg::wcn7850(shadow_reg_v3))
}

/// `QMI_WLANFW_WLAN_CFG_REQ_V01`: 0x10 host_version (raw string),
/// 0x11 `u8` count + CE pipes (5 × `u32`), 0x12 `u8` count + service map
/// (3 × `u32`), 0x17 `u8` count + shadow v3 addresses (`u32`). The old
/// shadow_reg 0x13 is never sent by ath12k.
#[must_use]
pub fn wlan_cfg_req_with(txn: u16, cfg: &WlanCfg<'_>) -> Vec<u8> {
    let hv = cfg.host_version.as_bytes();
    let hv = &hv[..hv.len().min(MAX_STR_LEN)];
    let tgt = &cfg.tgt_ce[..cfg.tgt_ce.len().min(MAX_NUM_CE)];
    let svcs = &cfg.svc_to_ce[..cfg.svc_to_ce.len().min(MAX_NUM_SVC)];
    let mut w = Writer::request(txn, MSG_WLAN_CFG);
    w.tlv(0x10, hv)
        .tlv_with(0x11, |v| {
            v.push(tgt.len() as u8);
            for p in tgt {
                put_u32(v, p.pipe_num);
                put_u32(v, p.pipe_dir);
                put_u32(v, p.nentries);
                put_u32(v, p.nbytes_max);
                put_u32(v, p.flags);
            }
        })
        .tlv_with(0x12, |v| {
            v.push(svcs.len() as u8);
            for s in svcs {
                put_u32(v, s.service_id);
                put_u32(v, s.pipe_dir);
                put_u32(v, s.pipe_num);
            }
        });
    if let Some(sh) = cfg.shadow_reg_v3 {
        let sh = &sh[..sh.len().min(MAX_NUM_SHADOW_REG_V3)];
        w.tlv_with(0x17, |v| {
            v.push(sh.len() as u8);
            for &a in sh {
                put_u32(v, a);
            }
        });
    }
    w.finish()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Header bytes for a request: type 0, txn, msg id, payload length.
    fn req_hdr(txn: u16, id: u16, len: u16) -> Vec<u8> {
        let mut v = vec![TYPE_REQUEST];
        v.extend_from_slice(&txn.to_le_bytes());
        v.extend_from_slice(&id.to_le_bytes());
        v.extend_from_slice(&len.to_le_bytes());
        v
    }

    fn resp_ok(id: u16, txn: u16, extra: &[u8]) -> Vec<u8> {
        // TLV 0x02 len 4: result 0, error 0
        let mut p = vec![0x02, 0x04, 0x00, 0, 0, 0, 0];
        p.extend_from_slice(extra);
        let mut v = vec![TYPE_RESPONSE];
        v.extend_from_slice(&txn.to_le_bytes());
        v.extend_from_slice(&id.to_le_bytes());
        v.extend_from_slice(&(p.len() as u16).to_le_bytes());
        v.extend_from_slice(&p);
        v
    }

    #[test]
    fn constants() {
        assert_eq!(QRTR_INSTANCE_WCN7850, 0x0101);
        assert_eq!(FEATURE_LIST_WCN7850, 0x18);
        assert_eq!(HostCap::wcn7850(None, 0).nm_modem, Some(0x0E));
        assert_eq!(TARGET_CE_CONFIG_WCN7850.len(), 9);
        assert_eq!(SERVICE_TO_CE_MAP_WCN7850.len(), 14);
    }

    #[test]
    fn empty_requests() {
        assert_eq!(phy_cap_req(7), vec![0, 7, 0, 0x57, 0, 0, 0]);
        assert_eq!(cap_req(0x102), vec![0, 2, 1, 0x24, 0, 0, 0]);
    }

    #[test]
    fn host_cap_wcn7850_no_mlo() {
        // From qmi_wlanfw_host_cap_req_msg_v01_ei + ath12k_qmi_host_cap_send:
        let mut p = vec![];
        p.extend_from_slice(&[0x10, 4, 0, 1, 0, 0, 0]); // num_clients u32 = 1
        p.extend_from_slice(&[0x13, 1, 0, 0x0E]); // nm_modem = CSTATE|SLEEP_INT|GLOBAL_RESET
        p.extend_from_slice(&[0x14, 1, 0, 1]); // bdf_support
        p.extend_from_slice(&[0x16, 1, 0, 1]); // m3_support
        p.extend_from_slice(&[0x17, 1, 0, 1]); // m3_cache_support
        p.extend_from_slice(&[0x1A, 1, 0, 0]); // cal_done = 0
        p.extend_from_slice(&[0x1C, 1, 0, 0]); // mem_cfg_mode = DEFAULT
        p.extend_from_slice(&[0x27, 8, 0, 0x18, 0, 0, 0, 0, 0, 0, 0]); // feature_list u64
        assert_eq!(p.len(), 42);
        let mut want = req_hdr(1, 0x34, 42);
        want.extend_from_slice(&p);

        let phy = PhyCap { num_phy: Some(2), ..Default::default() };
        assert_eq!(host_cap_req(1, &HostCap::wcn7850(Some(&phy), 0)), want);
        // PHY_CAP failed: same message.
        assert_eq!(host_cap_req(1, &HostCap::wcn7850(None, 0)), want);
    }

    #[test]
    fn host_cap_wcn7850_mlo_and_dynamic_ddr() {
        let phy = PhyCap {
            num_phy: Some(2),
            board_id: None,
            single_chip_mlo_support: Some(1),
            dynamic_ddr_support: Some(1),
        };
        let msg = host_cap_req(9, &HostCap::wcn7850(Some(&phy), 0));
        let mut p = vec![];
        p.extend_from_slice(&[0x10, 4, 0, 1, 0, 0, 0]);
        p.extend_from_slice(&[0x13, 1, 0, 0x0E]);
        p.extend_from_slice(&[0x14, 1, 0, 1]);
        p.extend_from_slice(&[0x16, 1, 0, 1]);
        p.extend_from_slice(&[0x17, 1, 0, 1]);
        p.extend_from_slice(&[0x1A, 1, 0, 0]);
        p.extend_from_slice(&[0x1C, 1, 0, 0]);
        p.extend_from_slice(&[0x21, 1, 0, 1]); // mlo_capable
        p.extend_from_slice(&[0x22, 2, 0, 0, 0]); // mlo_chip_id u16 = 0
        p.extend_from_slice(&[0x23, 1, 0, 0xFF]); // mlo_group_id = INVALID
        p.extend_from_slice(&[0x24, 2, 0, 32, 0]); // max_mlo_peer u16 = 32
        p.extend_from_slice(&[0x25, 1, 0, 1]); // mlo_num_chips
        // mlo_chip_info: static array of 3 × 6 bytes = 18;
        // chip 0: id 0, 2 links, hw_link_id {0,1}, valid {1,1}
        p.extend_from_slice(&[0x26, 18, 0, 0, 2, 0, 1, 1, 1]);
        p.extend_from_slice(&[0; 12]);
        p.extend_from_slice(&[0x27, 8, 0, 0x18, 0, 0, 0, 0, 0, 0, 0]);
        p.extend_from_slice(&[0x33, 1, 0, 1]); // dynamic_mem_support
        let mut want = req_hdr(9, 0x34, p.len() as u16);
        want.extend_from_slice(&p);
        assert_eq!(msg, want);
    }

    #[test]
    fn ind_register() {
        let mut want = req_hdr(2, 0x20, 27);
        want.extend_from_slice(&[0x10, 1, 0, 1]); // fw_ready_enable
        want.extend_from_slice(&[0x15, 4, 0, 0x4c, 0x45, 0x4e, 0x4b]); // client_id
        want.extend_from_slice(&[0x16, 1, 0, 1]); // request_mem_enable
        want.extend_from_slice(&[0x17, 1, 0, 1]); // fw_mem_ready_enable
        want.extend_from_slice(&[0x18, 1, 0, 1]); // fw_init_done_enable
        want.extend_from_slice(&[0x1B, 1, 0, 1]); // cal_done_enable
        assert_eq!(ind_register_req(2), want);

        let r = resp_ok(0x20, 2, &[0x10, 8, 0, 0x34, 0x12, 0, 0, 0, 0, 0, 0]);
        assert_eq!(parse_ind_register_resp(&r), Ok(Some(0x1234)));
    }

    #[test]
    fn respond_mem_two_segments() {
        let segs = [
            MemSegResponse { addr: 0x1_2345_0000, size: 0x40_0000, mem_type: MEM_HOST_DDR, restore: 0 },
            MemSegResponse { addr: 0x8000_0000, size: 0x8000, mem_type: MEM_CALDB, restore: 0 },
        ];
        // TLV 0x01 len = 1 (count) + 2 × 17 = 35
        let mut want = req_hdr(3, 0x36, 38);
        want.extend_from_slice(&[0x01, 35, 0, 2]);
        want.extend_from_slice(&[0x00, 0x00, 0x45, 0x23, 0x01, 0, 0, 0]); // addr
        want.extend_from_slice(&[0x00, 0x00, 0x40, 0x00]); // size
        want.extend_from_slice(&[1, 0, 0, 0, 0]); // type, restore
        want.extend_from_slice(&[0, 0, 0, 0x80, 0, 0, 0, 0]);
        want.extend_from_slice(&[0x00, 0x80, 0, 0]);
        want.extend_from_slice(&[4, 0, 0, 0, 0]);
        assert_eq!(respond_mem_req(3, &segs), want);
        // Delayed answer: count 0.
        let mut want = req_hdr(4, 0x36, 4);
        want.extend_from_slice(&[0x01, 1, 0, 0]);
        assert_eq!(respond_mem_req(4, &[]), want);
    }

    #[test]
    fn request_mem_indication() {
        let mut v = vec![TYPE_INDICATION, 0, 0, 0x35, 0, 35, 0];
        v.extend_from_slice(&[0x01, 32, 0, 2]); // TLV 0x01, len 32, 2 segments
        // seg 0: size 4 MiB, type 1, 1 mem_cfg {offset 0x100000, size 0x1000, secure 0}
        v.extend_from_slice(&[0, 0, 0x40, 0, 1, 0, 0, 0, 1]);
        v.extend_from_slice(&[0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0x10, 0, 0, 0]);
        // seg 1: size 0x8000, type 4, no mem_cfg
        v.extend_from_slice(&[0, 0x80, 0, 0, 4, 0, 0, 0, 0]);
        assert_eq!(classify(&v), Ok(Incoming::Indication(IND_REQUEST_MEM)));
        let segs = parse_request_mem_ind(&v).unwrap();
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].size, 0x40_0000);
        assert_eq!(segs[0].mem_type, MEM_HOST_DDR);
        assert_eq!(segs[0].mem_cfg, vec![MemCfg { offset: 0x10_0000, size: 0x1000, secure_flag: 0 }]);
        assert_eq!(segs[1], MemSegRequest { size: 0x8000, mem_type: MEM_CALDB, mem_cfg: vec![] });
        assert!(mem_type_host_allocates(segs[0].mem_type));
        assert!(!mem_type_host_allocates(MEM_BDF));

        // Cut anywhere inside: error, no panic.
        for cut in 0..v.len() {
            let mut w = v[..cut].to_vec();
            if cut >= 7 {
                w[5] = (cut - 7) as u8; // keep the header consistent
            }
            assert!(parse_request_mem_ind(&w).is_err(), "cut {cut}");
        }
    }

    #[test]
    fn bdf_chunks() {
        let file: Vec<u8> = (0..6200u32).map(|i| i as u8).collect();
        let segs: Vec<_> = bdf_segments(&file).collect();
        assert_eq!(segs.len(), 2);
        assert_eq!((segs[0].seg_id, segs[0].remaining, segs[0].data.len(), segs[0].end), (0, 6200, 6144, false));
        assert_eq!((segs[1].seg_id, segs[1].remaining, segs[1].data.len(), segs[1].end), (1, 56, 56, true));
        assert_eq!(bdf_segments(&[]).count(), 0);

        let msg = bdf_download_req(5, 0xFF, BDF_TYPE_REGDB, &segs[0]);
        // payload = 4 + 7 + 7 + 7 + (3 + 2 + 6144) + 4 + 4 = 6182 (= Linux MAX_LEN)
        let mut want = req_hdr(5, 0x25, 6182);
        want.extend_from_slice(&[0x01, 1, 0, 1]); // valid
        want.extend_from_slice(&[0x10, 4, 0, 0xFF, 0, 0, 0]); // file_id = board id
        want.extend_from_slice(&[0x11, 4, 0, 0x38, 0x18, 0, 0]); // total_size 6200
        want.extend_from_slice(&[0x12, 4, 0, 0, 0, 0, 0]); // seg_id 0
        want.extend_from_slice(&[0x13, 0x02, 0x18, 0x00, 0x18]); // len 6146, data_len u16 6144
        assert_eq!(&msg[..want.len()], &want[..]);
        assert_eq!(&msg[want.len()..want.len() + 6144], &file[..6144]);
        assert_eq!(&msg[want.len() + 6144..], &[0x14, 1, 0, 0, 0x15, 1, 0, 4]); // end 0, bdf_type 4

        let last = bdf_download_req(6, 0xFF, BDF_TYPE_ELF, &segs[1]);
        assert_eq!(&last[last.len() - 8..], &[0x14, 1, 0, 1, 0x15, 1, 0, 1]);
        assert_eq!(&last[7 + 18..7 + 25], &[0x12, 4, 0, 1, 0, 0, 0]); // seg_id 1
        assert_eq!(bdf_type_for(b"\x7fELF\x01"), BDF_TYPE_ELF);
        assert_eq!(bdf_type_for(b"BDF"), BDF_TYPE_BIN);
    }

    #[test]
    fn m3_ini_mode() {
        let mut want = req_hdr(1, 0x3C, 18);
        want.extend_from_slice(&[0x01, 8, 0, 0, 0, 0x20, 0x01, 0, 0, 0, 0]); // addr 0x1200000
        want.extend_from_slice(&[0x02, 4, 0, 0x00, 0x00, 0x05, 0x00]); // size 0x50000
        assert_eq!(m3_info_req(1, 0x0120_0000, 0x5_0000), want);

        let mut want = req_hdr(2, 0x2F, 4);
        want.extend_from_slice(&[0x10, 1, 0, 1]);
        assert_eq!(wlan_ini_req(2, true), want);

        let mut want = req_hdr(3, 0x22, 11);
        want.extend_from_slice(&[0x01, 4, 0, 0, 0, 0, 0, 0x10, 1, 0, 0]);
        assert_eq!(wlan_mode_req(3, MODE_NORMAL), want);
    }

    #[test]
    fn wlan_cfg_prefix() {
        let shadow = [0x0000_3004u32, 0x0000_3008];
        let msg = wlan_cfg_req(4, &shadow);
        // 6 (host_version) + 3+181 (9 pipes) + 3+169 (14 services) + 3+9 (2 regs)
        let len = 6 + 184 + 172 + 12;
        let mut want = req_hdr(4, 0x23, len);
        want.extend_from_slice(&[0x10, 3, 0, b'W', b'I', b'N']); // raw top-level string
        want.extend_from_slice(&[0x11, 181, 0, 9]); // 1 + 9 × 20
        // CE0: pipe 0, PIPEDIR_OUT, 32 entries, 2048 bytes, flags 0
        want.extend_from_slice(&[0, 0, 0, 0, 2, 0, 0, 0, 32, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&msg[..want.len()], &want[..]);
        assert_eq!(msg.len(), 7 + usize::from(len));
        // CE4 flags = DIS_INTR
        let ce4 = 7 + 6 + 4 + 4 * 20;
        assert_eq!(&msg[ce4..ce4 + 20], &[4, 0, 0, 0, 2, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 8, 0, 0, 0]);
        // service map: 0x12, len 169, count 14, first {WMI_DATA_VO, OUT, 3}
        let s = 7 + 6 + 184;
        assert_eq!(&msg[s..s + 16], &[0x12, 169, 0, 14, 0x04, 0x01, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0]);
        // shadow v3: 0x17, len 9, count 2, addresses
        let t = s + 172;
        assert_eq!(&msg[t..], &[0x17, 9, 0, 2, 0x04, 0x30, 0, 0, 0x08, 0x30, 0, 0]);
        // No shadow registers: TLV still sent with count 0.
        let m0 = wlan_cfg_req(4, &[]);
        assert_eq!(&m0[m0.len() - 4..], &[0x17, 1, 0, 0]);
    }

    #[test]
    fn cap_resp_parse() {
        let mut x = vec![];
        x.extend_from_slice(&[0x10, 8, 0, 0x02, 0, 0, 0, 0x01, 0x40, 0, 0]); // chip 2, family 0x4001
        x.extend_from_slice(&[0x11, 4, 0, 0x0b, 0x1a, 0, 0]); // board 0x1a0b
        x.extend_from_slice(&[0x12, 4, 0, 0x00, 0x02, 0x17, 0x40]); // soc 0x40170200
        // fw_version 0x110cffff + nested string (u8 len 16)
        x.extend_from_slice(&[0x13, 21, 0, 0xff, 0xff, 0x0c, 0x11, 16]);
        x.extend_from_slice(b"2024-01-01 12:00");
        x.extend_from_slice(&[0x14, 12, 0]);
        x.extend_from_slice(b"WLAN.HMT.1.1");
        x.extend_from_slice(&[0x15, 1, 0, 1]); // num_macs
        x.extend_from_slice(&[0x42, 2, 0, 0xaa, 0xbb]); // unknown optional, skipped
        x.extend_from_slice(&[0x1A, 8, 0, 0x01, 0, 0, 0, 0, 0, 0, 0x80]); // fw_caps
        x.extend_from_slice(&[0x1C, 64, 0]); // dev_mem[4]
        x.extend_from_slice(&[0, 0, 0xe0, 1, 0, 0, 0, 0, 0, 0, 0x10, 0, 0, 0, 0, 0]);
        x.extend_from_slice(&[0; 48]);
        let msg = resp_ok(MSG_CAP, 11, &x);
        assert_eq!(classify(&msg), Ok(Incoming::Response { txn: 11, msg_id: MSG_CAP }));
        let c = parse_cap_resp(&msg).unwrap();
        assert_eq!(c.chip_id, Some(2));
        assert_eq!(c.chip_family, Some(0x4001));
        assert_eq!(c.board_id_or_default(), 0x1a0b);
        assert_eq!(c.soc_id, Some(0x4017_0200));
        assert_eq!(c.fw_version, Some(0x110c_ffff));
        assert_eq!(c.fw_build_timestamp, b"2024-01-01 12:00".to_vec());
        assert_eq!(c.fw_build_id, b"WLAN.HMT.1.1".to_vec());
        assert_eq!(c.num_macs, Some(1));
        assert_eq!(c.fw_caps, Some(0x8000_0000_0000_0001));
        assert_eq!(c.voltage_mv, None);
        let dm = c.dev_mem.unwrap();
        assert_eq!(dm[0], DevMem { start: 0x01e0_0000, size: 0x10_0000 });
        assert_eq!(dm[3], DevMem::default());

        // No board info -> default 0xFF.
        let c = parse_cap_resp(&resp_ok(MSG_CAP, 1, &[])).unwrap();
        assert_eq!(c.board_id_or_default(), BOARD_ID_DEFAULT);
        // Unknown mandatory TLV -> error.
        assert_eq!(
            parse_cap_resp(&resp_ok(MSG_CAP, 1, &[0x05, 1, 0, 0])),
            Err(Error::UnknownMandatoryTlv(5))
        );
        // Timestamp too long (>= 32) -> error.
        let mut bad = vec![0x13, 37, 0, 0, 0, 0, 0, 32];
        bad.extend_from_slice(&[b'x'; 32]);
        assert_eq!(parse_cap_resp(&resp_ok(MSG_CAP, 1, &bad)), Err(Error::BadTlv(0x13)));
    }

    #[test]
    fn phy_cap_parse() {
        let x = [0x10, 1, 0, 2, 0x11, 4, 0, 0x0b, 0x1a, 0, 0, 0x13, 1, 0, 1, 0x17, 1, 0, 0];
        let p = parse_phy_cap_resp(&resp_ok(MSG_PHY_CAP, 1, &x)).unwrap();
        assert_eq!(
            p,
            PhyCap {
                num_phy: Some(2),
                board_id: Some(0x1a0b),
                single_chip_mlo_support: Some(1),
                dynamic_ddr_support: Some(0)
            }
        );
    }

    #[test]
    fn response_errors() {
        // result 1, error 0x2a (QMI_ERR_...)
        let msg = [2, 1, 0, 0x34, 0, 7, 0, 0x02, 4, 0, 1, 0, 0x2a, 0];
        assert_eq!(parse_response(&msg, MSG_HOST_CAP), Err(Error::Qmi { result: 1, error: 0x2a }));
        assert_eq!(
            parse_response(&msg, MSG_CAP),
            Err(Error::UnexpectedMessage { msg_type: 2, msg_id: 0x34 })
        );
        let ok = resp_ok(MSG_HOST_CAP, 1, &[]);
        assert!(parse_response(&ok, MSG_HOST_CAP).is_ok());
        // Missing response TLV.
        assert_eq!(parse_response(&[2, 1, 0, 0x34, 0, 0, 0], MSG_HOST_CAP), Err(Error::MissingTlv(2)));
        // Header claims more payload than present.
        assert_eq!(parse_message(&[2, 1, 0, 0x34, 0, 9, 0, 1]), Err(Error::Truncated));
        assert_eq!(parse_message(&[2, 1, 0]), Err(Error::Truncated));
        // Short response TLV.
        assert_eq!(
            parse_response(&[2, 1, 0, 0x34, 0, 5, 0, 0x02, 2, 0, 0, 0], MSG_HOST_CAP),
            Err(Error::BadTlv(2))
        );
    }

    #[test]
    fn tlv_round_trip() {
        let mut w = Writer::new(TYPE_INDICATION, 0x1234, 0x0038);
        w.u8(0x01, 0xAB)
            .u16(0x10, 0xBEEF)
            .u32(0x11, 0xDEAD_BEEF)
            .u64(0x12, 0x0102_0304_0506_0708)
            .opt_u8(0x13, None)
            .tlv(0x14, b"hello")
            .tlv(0x15, &[]);
        let msg = w.finish();
        let m = parse_message(&msg).unwrap();
        assert_eq!(m.header, Header { msg_type: 4, txn: 0x1234, msg_id: 0x38, len: (msg.len() - 7) as u16 });
        assert_eq!(Header::parse(&m.header.encode()), Ok(m.header));
        let all: Vec<_> = m.tlvs().map(|t| t.unwrap()).collect();
        assert_eq!(all.len(), 6);
        assert_eq!(all[0], Tlv { ty: 0x01, value: &[0xAB] });
        assert_eq!(le16(all[1].value, 0), Some(0xBEEF));
        assert_eq!(le32(all[2].value, 0), Some(0xDEAD_BEEF));
        assert_eq!(le64(all[3].value, 0), Some(0x0102_0304_0506_0708));
        assert_eq!(all[4], Tlv { ty: 0x14, value: b"hello" });
        assert_eq!(all[5], Tlv { ty: 0x15, value: &[] });
        assert_eq!(m.tlv(0x13), Ok(None));
        assert_eq!(classify(&msg), Ok(Incoming::Indication(IND_FW_READY)));

        // A cut TLV yields one error and stops.
        let mut it = tlvs(&[0x10, 5, 0, 1, 2]);
        assert_eq!(it.next(), Some(Err(Error::Truncated)));
        assert_eq!(it.next(), None);
        let mut it = tlvs(&[0x10, 5]);
        assert_eq!(it.next(), Some(Err(Error::Truncated)));
        assert_eq!(it.next(), None);
    }
}
