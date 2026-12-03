//! HTC — Host Target Communications: the thin framing layer on top of the copy
//! engines that multiplexes services (WMI, HTT) onto endpoints and carries
//! credit flow control.
//!
//! Source: Linux `ath12k/htc.c`, `htc.h`, `core.c` (`ath12k_core_start`),
//! `wmi.c` (`ath12k_connect_pdev_htc_service`), `dp_htt.c`
//! (`ath12k_dp_htt_connect`), `pci.c` (`ath12k_pci_map_service_to_pipe`).
//!
//! # Frame
//!
//! Every CE transfer is one HTC frame: an 8-byte header ([`HtcHdr`]) +
//! `payload_len` bytes. If the header flags have [`FLAG_TRAILER_PRESENT`],
//! the last `ctrl0` bytes of the payload are a trailer of records (credit
//! reports, [`parse_credit_reports`]). Endpoint 0 is the HTC control endpoint:
//! its payloads start with a 16-bit message id ([`MSG_READY`], …).
//!
//! # Bring-up for WCN7850 (Linux `ath12k_core_start`)
//!
//! 1. CE pipes initialised and rx buffers posted ([`crate::ce`]).
//! 2. `ath12k_htc_init`: endpoint 0 = `RSVD_CTRL`, set up locally — no
//!    message is sent; ul pipe 0, dl pipe 2, no credit flow, max msg 256
//!    ([`Endpoint::control`]).
//! 3. Wait (≤ 1 s, Linux then polls all CEs once more) for **READY** on ep 0
//!    (arrives on pipe 2): [`parse_ready`] → total credits and credit size;
//!    both must be non-zero.
//! 4. Connect **HTT_DATA_MSG** (`ath12k_dp_htt_connect`):
//!    [`connect_service_req`] with flags [`connect_flags`]`(HTT, 0)` =
//!    `DISABLE_CREDIT_FLOW_CTRL`; send on ep 0; wait CONNECT_SERVICE_RESP
//!    ([`parse_connect_resp`], status must be 0) → HTT endpoint (ul pipe 4,
//!    dl pipe 1).
//! 5. Connect **WMI_CONTROL** (`ath12k_wmi_connect`; WCN7850 is
//!    `single_pdev_only` → `wmi_ep_count` = 1): flags =
//!    `RECV_ALLOC(all READY credits)` ([`wmi_credit_allocation`]); credit flow
//!    stays on → WMI endpoint (ul pipe 3, dl pipe 2) starts with that many
//!    tx credits.
//! 6. Send **SETUP_COMPLETE_EX** on ep 0 ([`setup_complete_ex`]) —
//!    `ath12k_htc_start`.
//! 7. WMI takes over: wait for `WMI_SERVICE_READY_EVENT` on the WMI endpoint.
//!
//! # Credits
//!
//! Only WMI control uses credit flow on WCN7850 (ep 0 and HTT have it
//! disabled). Sending a frame of `n` bytes **including** the 8-byte header
//! costs `ceil(n / credit_size)` credits ([`credits_needed`]); without enough
//! credits the frame must wait. Frames on a credit endpoint carry
//! [`FLAG_NEED_CREDIT_UPDATE`]. The firmware returns credits in trailer
//! records of any rx frame (typically WMI events / ep 0): add each report's
//! `credits` to endpoint `eid`.

use alloc::vec::Vec;

use crate::le32;

/// `sizeof(struct ath12k_htc_hdr)`.
pub const HTC_HDR_LEN: usize = 8;
/// `ATH12K_HTC_MAX_LEN` — header + payload limit of an rx frame.
pub const HTC_MAX_LEN: usize = 4096;
/// `ATH12K_HTC_MAX_CTRL_MSG_LEN`.
pub const HTC_MAX_CTRL_MSG_LEN: usize = 256;
/// `ATH12K_HTC_EP_COUNT`.
pub const EP_COUNT: u8 = 9;
/// `ATH12K_HTC_EP_0` — control endpoint.
pub const EP_CONTROL: u8 = 0;

/// `ATH12K_HTC_FLAG_NEED_CREDIT_UPDATE` (tx).
pub const FLAG_NEED_CREDIT_UPDATE: u8 = 0x01;
/// `ATH12K_HTC_FLAG_SEND_BUNDLE` (tx).
pub const FLAG_SEND_BUNDLE: u8 = 0x02;
/// `ATH12K_HTC_FLAG_TRAILER_PRESENT` (rx).
pub const FLAG_TRAILER_PRESENT: u8 = 0x02;
/// `ATH12K_HTC_FLAG_BUNDLE_MASK` (rx).
pub const FLAG_BUNDLE_MASK: u8 = 0xf0;

// Control message ids (`enum ath12k_htc_msg_id`).
/// `ATH12K_HTC_MSG_READY_ID`.
pub const MSG_READY: u16 = 1;
/// `ATH12K_HTC_MSG_CONNECT_SERVICE_ID`.
pub const MSG_CONNECT_SERVICE: u16 = 2;
/// `ATH12K_HTC_MSG_CONNECT_SERVICE_RESP_ID`.
pub const MSG_CONNECT_SERVICE_RESP: u16 = 3;
/// `ATH12K_HTC_MSG_SETUP_COMPLETE_ID`.
pub const MSG_SETUP_COMPLETE: u16 = 4;
/// `ATH12K_HTC_MSG_SETUP_COMPLETE_EX_ID`.
pub const MSG_SETUP_COMPLETE_EX: u16 = 5;
/// `ATH12K_HTC_MSG_SEND_SUSPEND_COMPLETE`.
pub const MSG_SEND_SUSPEND_COMPLETE: u16 = 6;
/// `ATH12K_HTC_MSG_NACK_SUSPEND`.
pub const MSG_NACK_SUSPEND: u16 = 7;
/// `ATH12K_HTC_MSG_WAKEUP_FROM_SUSPEND_ID`.
pub const MSG_WAKEUP_FROM_SUSPEND: u16 = 8;

// Service ids (`enum ath12k_htc_svc_id`, group << 8 | index).
/// `ATH12K_HTC_SVC_ID_RESERVED`.
pub const SVC_RESERVED: u16 = 0x0000;
/// `ATH12K_HTC_SVC_ID_RSVD_CTRL` — the HTC control endpoint itself.
pub const SVC_RSVD_CTRL: u16 = 0x0001;
/// `ATH12K_HTC_SVC_ID_WMI_CONTROL`.
pub const SVC_WMI_CONTROL: u16 = 0x0100;
/// `ATH12K_HTC_SVC_ID_WMI_DATA_BE`.
pub const SVC_WMI_DATA_BE: u16 = 0x0101;
/// `ATH12K_HTC_SVC_ID_WMI_DATA_BK`.
pub const SVC_WMI_DATA_BK: u16 = 0x0102;
/// `ATH12K_HTC_SVC_ID_WMI_DATA_VI`.
pub const SVC_WMI_DATA_VI: u16 = 0x0103;
/// `ATH12K_HTC_SVC_ID_WMI_DATA_VO`.
pub const SVC_WMI_DATA_VO: u16 = 0x0104;
/// `ATH12K_HTC_SVC_ID_WMI_CONTROL_MAC1`.
pub const SVC_WMI_CONTROL_MAC1: u16 = 0x0105;
/// `ATH12K_HTC_SVC_ID_WMI_CONTROL_MAC2`.
pub const SVC_WMI_CONTROL_MAC2: u16 = 0x0106;
/// `ATH12K_HTC_SVC_ID_WMI_CONTROL_DIAG`.
pub const SVC_WMI_CONTROL_DIAG: u16 = 0x0107;
/// `ATH12K_HTC_SVC_ID_NMI_CONTROL`.
pub const SVC_NMI_CONTROL: u16 = 0x0200;
/// `ATH12K_HTC_SVC_ID_NMI_DATA`.
pub const SVC_NMI_DATA: u16 = 0x0201;
/// `ATH12K_HTC_SVC_ID_HTT_DATA_MSG`.
pub const SVC_HTT_DATA_MSG: u16 = 0x0300;
/// `ATH12K_HTC_SVC_ID_IPA_TX`.
pub const SVC_IPA_TX: u16 = 0x0500;
/// `ATH12K_HTC_SVC_ID_PKT_LOG`.
pub const SVC_PKT_LOG: u16 = 0x0600;
/// `ATH12K_HTC_SVC_ID_TEST_RAW_STREAMS`.
pub const SVC_TEST_RAW_STREAMS: u16 = 0xfe00;

// Connection flags (`ATH12K_HTC_CONN_FLAGS_*`).
/// Threshold level mask, bits 1:0.
pub const CONN_FLAGS_THRESHOLD_LEVEL_MASK: u16 = 0x0003;
/// `REDUCE_CREDIT_DRIBBLE`, bit 2.
pub const CONN_FLAGS_REDUCE_CREDIT_DRIBBLE: u16 = 1 << 2;
/// `DISABLE_CREDIT_FLOW_CTRL`, bit 3.
pub const CONN_FLAGS_DISABLE_CREDIT_FLOW_CTRL: u16 = 1 << 3;
/// `RECV_ALLOC` shift (bits 15:8 = tx credits granted to the service).
pub const CONN_FLAGS_RECV_ALLOC_SHIFT: u16 = 8;

// Connect response status (`enum ath12k_htc_conn_svc_status`).
/// Success.
pub const CONN_SVC_STATUS_SUCCESS: u8 = 0;
/// Service not found.
pub const CONN_SVC_STATUS_NOT_FOUND: u8 = 1;
/// Failed.
pub const CONN_SVC_STATUS_FAILED: u8 = 2;
/// No resources.
pub const CONN_SVC_STATUS_NO_RESOURCES: u8 = 3;
/// No more endpoints.
pub const CONN_SVC_STATUS_NO_MORE_EP: u8 = 4;

/// `ATH12K_HTC_RECORD_CREDITS`.
pub const RECORD_CREDITS: u8 = 1;

/// HTC errors (malformed input or protocol violations).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HtcError {
    /// Buffer shorter than the structure.
    Short,
    /// Endpoint id `>= EP_COUNT`.
    BadEndpoint,
    /// `payload_len + 8 > 4096`.
    TooLong,
    /// Trailer length invalid or a trailer record overruns.
    BadTrailer,
    /// Unexpected control message id.
    BadMsgId(u16),
    /// READY with zero credits or zero credit size.
    NoCredits,
    /// Connect response status not success.
    ConnectFailed(u8),
    /// Connect response gave endpoint `>= EP_COUNT` or max message size 0.
    BadConnectResp,
    /// Service not mapped to an ul and a dl pipe.
    NoPipe,
    /// Not enough tx credits on the endpoint.
    NoCredit {
        /// Credits the frame needs.
        needed: u32,
        /// Credits the endpoint has.
        have: u32,
    },
}

/// `struct ath12k_htc_hdr` (2 × le32).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HtcHdr {
    /// Endpoint id (`HTC_HDR_ENDPOINTID` 7:0).
    pub eid: u8,
    /// Flags (`HTC_HDR_FLAGS` 15:8).
    pub flags: u8,
    /// Payload length after the header, trailer included (`PAYLOADLEN` 31:16).
    pub payload_len: u16,
    /// Control byte 0: trailer length on rx (`CONTROLBYTES0` 7:0 of word 1).
    pub ctrl0: u8,
    /// Control byte 1: tx sequence number (`CONTROLBYTES1` 15:8 of word 1).
    pub ctrl1: u8,
}

impl HtcHdr {
    /// Wire form.
    #[must_use]
    pub fn encode(&self) -> [u8; HTC_HDR_LEN] {
        let w0 = u32::from(self.eid) | (u32::from(self.flags) << 8) | (u32::from(self.payload_len) << 16);
        let w1 = u32::from(self.ctrl0) | (u32::from(self.ctrl1) << 8);
        let mut b = [0u8; HTC_HDR_LEN];
        b[0..4].copy_from_slice(&w0.to_le_bytes());
        b[4..8].copy_from_slice(&w1.to_le_bytes());
        b
    }

    /// Parse the first 8 bytes.
    pub fn decode(b: &[u8]) -> Result<Self, HtcError> {
        let w0 = le32(b, 0).ok_or(HtcError::Short)?;
        let w1 = le32(b, 4).ok_or(HtcError::Short)?;
        Ok(Self {
            eid: w0 as u8,
            flags: (w0 >> 8) as u8,
            payload_len: (w0 >> 16) as u16,
            ctrl0: w1 as u8,
            ctrl1: (w1 >> 8) as u8,
        })
    }
}

/// Build a tx frame (`ath12k_htc_prepare_tx_skb`): header with `eid`,
/// payload length, [`FLAG_NEED_CREDIT_UPDATE`] if `credit_flow`, sequence
/// number in control byte 1; then the payload. `None` if the payload is
/// longer than 65535 bytes.
#[must_use]
pub fn build_frame(eid: u8, credit_flow: bool, seq: u8, payload: &[u8]) -> Option<Vec<u8>> {
    let payload_len = u16::try_from(payload.len()).ok()?;
    let hdr = HtcHdr {
        eid,
        flags: if credit_flow { FLAG_NEED_CREDIT_UPDATE } else { 0 },
        payload_len,
        ctrl0: 0,
        ctrl1: seq,
    };
    let mut v = Vec::with_capacity(HTC_HDR_LEN + payload.len());
    v.extend_from_slice(&hdr.encode());
    v.extend_from_slice(payload);
    Some(v)
}

/// A received frame split by [`parse_rx`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RxFrame<'a> {
    /// Header.
    pub hdr: HtcHdr,
    /// Payload without the trailer. Empty when the frame only carried a
    /// trailer — Linux drops such frames after processing the trailer.
    pub payload: &'a [u8],
    /// Trailer bytes (empty if none) — feed to [`parse_credit_reports`].
    pub trailer: &'a [u8],
}

/// Split a received CE buffer (`ath12k_htc_rx_completion_handler`). Checks:
/// endpoint < 9, header + payload ≤ 4096, buffer holds the payload, trailer
/// length in `4..=payload_len`.
pub fn parse_rx(frame: &[u8]) -> Result<RxFrame<'_>, HtcError> {
    let hdr = HtcHdr::decode(frame)?;
    if hdr.eid >= EP_COUNT {
        return Err(HtcError::BadEndpoint);
    }
    let plen = usize::from(hdr.payload_len);
    if plen + HTC_HDR_LEN > HTC_MAX_LEN {
        return Err(HtcError::TooLong);
    }
    let body = frame.get(HTC_HDR_LEN..HTC_HDR_LEN + plen).ok_or(HtcError::Short)?;
    let tlen = if hdr.flags & FLAG_TRAILER_PRESENT != 0 {
        let t = usize::from(hdr.ctrl0);
        if t < 4 || t > plen {
            return Err(HtcError::BadTrailer);
        }
        t
    } else {
        0
    };
    let (payload, trailer) = body.split_at(plen - tlen);
    Ok(RxFrame { hdr, payload, trailer })
}

/// One credit report (`struct ath12k_htc_credit_report`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreditReport {
    /// Endpoint the credits are for.
    pub eid: u8,
    /// Credits returned.
    pub credits: u8,
}

/// Parse a trailer (`ath12k_htc_process_trailer`): records of
/// `{id, len, pad, pad}` + `len` bytes; `RECORD_CREDITS` records hold
/// `{eid, credits, pad, pad}` reports. Reports with `eid >= 9` end their record
/// (as Linux); unknown records are skipped.
pub fn parse_credit_reports(trailer: &[u8]) -> Result<Vec<CreditReport>, HtcError> {
    let mut out = Vec::new();
    let mut rest = trailer;
    while !rest.is_empty() {
        if rest.len() < 4 {
            return Err(HtcError::BadTrailer);
        }
        let (id, len) = (rest[0], usize::from(rest[1]));
        let data = rest.get(4..4 + len).ok_or(HtcError::BadTrailer)?;
        if id == RECORD_CREDITS {
            if len < 4 {
                return Err(HtcError::BadTrailer);
            }
            for r in data.chunks_exact(4) {
                if r[0] >= EP_COUNT {
                    break;
                }
                out.push(CreditReport { eid: r[0], credits: r[1] });
            }
        }
        rest = &rest[4 + len..];
    }
    Ok(out)
}

/// Message id of an ep 0 payload (`HTC_MSG_MESSAGEID`, 15:0 of word 0).
#[must_use]
pub fn control_msg_id(payload: &[u8]) -> Option<u16> {
    le32(payload, 0).map(|w| w as u16)
}

/// Parsed READY (`struct ath12k_htc_ready` [+ `_extended`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready {
    /// Total tx credits (`HTC_READY_MSG_CREDITCOUNT`, 31:16 of word 0).
    pub credit_count: u16,
    /// Bytes per credit (`HTC_READY_MSG_CREDITSIZE`, 15:0 of word 1).
    pub credit_size: u16,
    /// Max endpoints (`HTC_READY_MSG_MAXENDPOINTS`, 23:16 of word 1).
    pub max_endpoints: u8,
    /// Extended part: (HTC version 7:0, max msgs per bundle 15:8), if present.
    pub ext: Option<(u8, u8)>,
}

/// Parse READY from an ep 0 payload (`ath12k_htc_wait_target`): ≥ 8 bytes,
/// message id 1, non-zero credit count and size.
pub fn parse_ready(payload: &[u8]) -> Result<Ready, HtcError> {
    let w0 = le32(payload, 0).ok_or(HtcError::Short)?;
    let w1 = le32(payload, 4).ok_or(HtcError::Short)?;
    let id = w0 as u16;
    if id != MSG_READY {
        return Err(HtcError::BadMsgId(id));
    }
    let r = Ready {
        credit_count: (w0 >> 16) as u16,
        credit_size: w1 as u16,
        max_endpoints: (w1 >> 16) as u8,
        ext: le32(payload, 8).map(|w| (w as u8, (w >> 8) as u8)),
    };
    if r.credit_count == 0 || r.credit_size == 0 {
        return Err(HtcError::NoCredits);
    }
    Ok(r)
}

/// Tx credits granted to a WMI control service
/// (`ath12k_htc_setup_target_buffer_assignments`): total / `wmi_ep_count`,
/// truncated to `u8` as Linux stores it. WCN7850: `wmi_ep_count` = 1.
#[must_use]
pub fn wmi_credit_allocation(total_credits: u16, wmi_ep_count: u8) -> u8 {
    if wmi_ep_count == 0 || wmi_ep_count > 3 {
        return 0;
    }
    (total_credits / u16::from(wmi_ep_count)) as u8
}

/// `true` for the services Linux runs with credit flow (WMI control mac0..2).
#[must_use]
pub const fn uses_credit_flow(service_id: u16) -> bool {
    matches!(service_id, SVC_WMI_CONTROL | SVC_WMI_CONTROL_MAC1 | SVC_WMI_CONTROL_MAC2)
}

/// Connection flags Linux sends (`ath12k_htc_connect_service`):
/// `RECV_ALLOC(tx_alloc)`, plus `DISABLE_CREDIT_FLOW_CTRL` for anything but
/// WMI control.
#[must_use]
pub const fn connect_flags(service_id: u16, tx_alloc: u8) -> u16 {
    let mut f = (tx_alloc as u16) << CONN_FLAGS_RECV_ALLOC_SHIFT;
    if !uses_credit_flow(service_id) {
        f |= CONN_FLAGS_DISABLE_CREDIT_FLOW_CTRL;
    }
    f
}

/// CONNECT_SERVICE payload (`struct ath12k_htc_conn_svc`, 8 bytes): word 0 =
/// msg id 2 | service id << 16; word 1 = flags (15:0), meta length 0.
#[must_use]
pub fn connect_service_req(service_id: u16, flags: u16) -> [u8; 8] {
    let w0 = u32::from(MSG_CONNECT_SERVICE) | (u32::from(service_id) << 16);
    let w1 = u32::from(flags);
    let mut b = [0u8; 8];
    b[0..4].copy_from_slice(&w0.to_le_bytes());
    b[4..8].copy_from_slice(&w1.to_le_bytes());
    b
}

/// Parsed CONNECT_SERVICE_RESP (`struct ath12k_htc_conn_svc_resp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectResp {
    /// Service id (31:16 of word 0).
    pub service_id: u16,
    /// Status (7:0 of word 1).
    pub status: u8,
    /// Assigned endpoint (15:8 of word 1).
    pub eid: u8,
    /// Max message size (31:16 of word 1).
    pub max_msg_size: u16,
    /// Service meta length (7:0 of word 2).
    pub meta_len: u8,
}

/// Parse CONNECT_SERVICE_RESP from an ep 0 payload: ≥ 12 bytes, message id 3.
/// Status is returned as is; [`Endpoint::from_connect`] checks it.
pub fn parse_connect_resp(payload: &[u8]) -> Result<ConnectResp, HtcError> {
    let w0 = le32(payload, 0).ok_or(HtcError::Short)?;
    let id = w0 as u16;
    if id != MSG_CONNECT_SERVICE_RESP {
        return Err(HtcError::BadMsgId(id));
    }
    let w1 = le32(payload, 4).ok_or(HtcError::Short)?;
    let w2 = le32(payload, 8).ok_or(HtcError::Short)?;
    Ok(ConnectResp {
        service_id: (w0 >> 16) as u16,
        status: w1 as u8,
        eid: (w1 >> 8) as u8,
        max_msg_size: (w1 >> 16) as u16,
        meta_len: w2 as u8,
    })
}

/// SETUP_COMPLETE_EX payload (`struct ath12k_htc_setup_complete_extended`,
/// 12 bytes): msg id 5, flags 0, max msgs per bundled recv 0.
#[must_use]
pub fn setup_complete_ex() -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0..4].copy_from_slice(&u32::from(MSG_SETUP_COMPLETE_EX).to_le_bytes());
    b
}

/// Credits a frame of `frame_len` bytes (header included) costs:
/// `DIV_ROUND_UP(len, credit_size)`.
#[must_use]
pub fn credits_needed(frame_len: usize, credit_size: u16) -> u32 {
    if credit_size == 0 {
        return u32::MAX;
    }
    frame_len.div_ceil(usize::from(credit_size)).min(u32::MAX as usize) as u32
}

/// `(ul_pipe, dl_pipe)` of a service on WCN7850 (`ath12k_pci_map_service_to_pipe`).
#[must_use]
pub fn service_pipes(service_id: u16) -> Option<(u8, u8)> {
    crate::ce::map_service_to_pipe(service_id)
}

/// Host state of one connected endpoint (`struct ath12k_htc_ep`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// Service.
    pub service_id: u16,
    /// Endpoint id (= CE transfer id).
    pub eid: u8,
    /// Host → card pipe.
    pub ul_pipe: u8,
    /// Card → host pipe.
    pub dl_pipe: u8,
    /// Credit flow on.
    pub credit_flow: bool,
    /// Tx credits available.
    pub tx_credits: u32,
    /// Max message length from the connect response.
    pub max_msg_len: u16,
    /// Next tx sequence number (debug only).
    pub seq: u8,
}

impl Endpoint {
    /// Endpoint 0 as `ath12k_htc_init` sets it up (no message exchanged).
    #[must_use]
    pub const fn control() -> Self {
        Self {
            service_id: SVC_RSVD_CTRL,
            eid: EP_CONTROL,
            ul_pipe: 0,
            dl_pipe: 2,
            credit_flow: false,
            tx_credits: 0,
            max_msg_len: HTC_MAX_CTRL_MSG_LEN as u16,
            seq: 0,
        }
    }

    /// Endpoint from a connect response for `service_id`, granted `tx_alloc`
    /// credits (0 unless WMI control).
    pub fn from_connect(service_id: u16, resp: &ConnectResp, tx_alloc: u8) -> Result<Self, HtcError> {
        if resp.status != CONN_SVC_STATUS_SUCCESS {
            return Err(HtcError::ConnectFailed(resp.status));
        }
        if resp.eid >= EP_COUNT || resp.max_msg_size == 0 {
            return Err(HtcError::BadConnectResp);
        }
        let (ul_pipe, dl_pipe) = service_pipes(service_id).ok_or(HtcError::NoPipe)?;
        Ok(Self {
            service_id,
            eid: resp.eid,
            ul_pipe,
            dl_pipe,
            credit_flow: uses_credit_flow(service_id),
            tx_credits: u32::from(tx_alloc),
            max_msg_len: resp.max_msg_size,
            seq: 0,
        })
    }

    /// Frame `payload` for this endpoint (`ath12k_htc_send`): charge credits
    /// if credit flow is on, build header, bump the sequence number. Send the
    /// result on [`Endpoint::ul_pipe`] with transfer id [`Endpoint::eid`].
    pub fn wrap(&mut self, payload: &[u8], credit_size: u16) -> Result<Vec<u8>, HtcError> {
        if self.credit_flow {
            let needed = credits_needed(HTC_HDR_LEN + payload.len(), credit_size);
            if self.tx_credits < needed {
                return Err(HtcError::NoCredit { needed, have: self.tx_credits });
            }
            let frame = build_frame(self.eid, true, self.seq, payload).ok_or(HtcError::TooLong)?;
            self.tx_credits -= needed;
            self.seq = self.seq.wrapping_add(1);
            return Ok(frame);
        }
        let frame = build_frame(self.eid, false, self.seq, payload).ok_or(HtcError::TooLong)?;
        self.seq = self.seq.wrapping_add(1);
        Ok(frame)
    }

    /// Return credits (credit report or a failed send).
    pub fn add_credits(&mut self, n: u32) {
        self.tx_credits = self.tx_credits.saturating_add(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrip() {
        // eid 2, flags 1, payload 0x20, seq 5:
        // w0 = 0x02 | 0x01 << 8 | 0x20 << 16 = 0x0020_0102, w1 = 5 << 8.
        let h = HtcHdr { eid: 2, flags: 1, payload_len: 0x20, ctrl0: 0, ctrl1: 5 };
        let b = h.encode();
        assert_eq!(b, [0x02, 0x01, 0x20, 0x00, 0x00, 0x05, 0x00, 0x00]);
        assert_eq!(HtcHdr::decode(&b), Ok(h));
        assert_eq!(HtcHdr::decode(&b[..7]), Err(HtcError::Short));
    }

    #[test]
    fn ready() {
        // w0 = id 1 | 4 credits << 16; w1 = size 1792 (0x700) | 9 eps << 16; w2 = ver 1.
        let p = [0x01, 0x00, 0x04, 0x00, 0x00, 0x07, 0x09, 0x00, 0x01, 0x00, 0x00, 0x00];
        let r = parse_ready(&p).unwrap();
        assert_eq!(r, Ready { credit_count: 4, credit_size: 1792, max_endpoints: 9, ext: Some((1, 0)) });
        assert_eq!(parse_ready(&p[..8]).unwrap().ext, None);
        assert_eq!(parse_ready(&p[..7]), Err(HtcError::Short));
        let z = [0x01, 0x00, 0x00, 0x00, 0x00, 0x07, 0x09, 0x00];
        assert_eq!(parse_ready(&z), Err(HtcError::NoCredits));
        let w = [0x03, 0x00, 0x04, 0x00, 0x00, 0x07, 0x09, 0x00];
        assert_eq!(parse_ready(&w), Err(HtcError::BadMsgId(3)));
        assert_eq!(wmi_credit_allocation(r.credit_count, 1), 4);
    }

    #[test]
    fn connect_req_bytes() {
        // WMI_CONTROL, 4 credits: w0 = 2 | 0x100 << 16, w1 = 4 << 8.
        let f = connect_flags(SVC_WMI_CONTROL, 4);
        assert_eq!(f, 0x0400);
        assert_eq!(connect_service_req(SVC_WMI_CONTROL, f), [0x02, 0x00, 0x00, 0x01, 0x00, 0x04, 0x00, 0x00]);
        // HTT: no credits, DISABLE_CREDIT_FLOW_CTRL.
        let f = connect_flags(SVC_HTT_DATA_MSG, 0);
        assert_eq!(connect_service_req(SVC_HTT_DATA_MSG, f), [0x02, 0x00, 0x00, 0x03, 0x08, 0x00, 0x00, 0x00]);
        // Whole frame on ep 0 (no credit flow), seq 0: header len 8.
        let mut ep0 = Endpoint::control();
        let frame = ep0.wrap(&connect_service_req(SVC_HTT_DATA_MSG, f), 1792).unwrap();
        assert_eq!(&frame[..8], &[0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(frame.len(), 16);
        assert_eq!(ep0.seq, 1);
    }

    #[test]
    fn connect_resp_and_endpoint() {
        // w0 = 3 | 0x100 << 16; w1 = status 0 | eid 2 << 8 | max 0x7f0 << 16; w2 = 0.
        let p = [0x03, 0x00, 0x00, 0x01, 0x00, 0x02, 0xf0, 0x07, 0, 0, 0, 0];
        let r = parse_connect_resp(&p).unwrap();
        assert_eq!(r, ConnectResp { service_id: 0x100, status: 0, eid: 2, max_msg_size: 0x7f0, meta_len: 0 });
        let mut ep = Endpoint::from_connect(SVC_WMI_CONTROL, &r, 4).unwrap();
        assert_eq!((ep.ul_pipe, ep.dl_pipe, ep.credit_flow, ep.tx_credits), (3, 2, true, 4));
        // 100-byte WMI command + 8 header = 108 bytes = 1 credit of 64? use size 64 -> 2.
        let fr = ep.wrap(&[0u8; 100], 64).unwrap();
        assert_eq!(&fr[..4], &[0x02, 0x01, 100, 0]);
        assert_eq!(ep.tx_credits, 2);
        assert_eq!(ep.wrap(&[0u8; 200], 64), Err(HtcError::NoCredit { needed: 4, have: 2 }));
        ep.add_credits(3);
        assert_eq!(ep.tx_credits, 5);
        let bad = ConnectResp { status: 1, ..r };
        assert_eq!(Endpoint::from_connect(SVC_WMI_CONTROL, &bad, 0), Err(HtcError::ConnectFailed(1)));
        let r_htt = ConnectResp { service_id: SVC_HTT_DATA_MSG, eid: 1, ..r };
        let e = Endpoint::from_connect(SVC_HTT_DATA_MSG, &r_htt, 0).unwrap();
        assert_eq!((e.ul_pipe, e.dl_pipe, e.credit_flow), (4, 1, false));
        assert_eq!(parse_connect_resp(&p[..11]), Err(HtcError::Short));
    }

    #[test]
    fn setup_complete() {
        assert_eq!(setup_complete_ex(), [5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn rx_with_trailer() {
        // eid 2, flags TRAILER_PRESENT, payload 4 data + 8 trailer, ctrl0 = 8.
        let mut f = HtcHdr { eid: 2, flags: FLAG_TRAILER_PRESENT, payload_len: 12, ctrl0: 8, ctrl1: 0 }
            .encode()
            .to_vec();
        f.extend_from_slice(&[0xaa, 0xbb, 0xcc, 0xdd]);
        f.extend_from_slice(&[RECORD_CREDITS, 4, 0, 0, 2, 3, 0, 0]);
        let rx = parse_rx(&f).unwrap();
        assert_eq!(rx.payload, &[0xaa, 0xbb, 0xcc, 0xdd]);
        assert_eq!(parse_credit_reports(rx.trailer).unwrap(), [CreditReport { eid: 2, credits: 3 }]);
        // trailer-only frame: empty payload
        let mut t = HtcHdr { eid: 0, flags: FLAG_TRAILER_PRESENT, payload_len: 8, ctrl0: 8, ctrl1: 0 }
            .encode()
            .to_vec();
        t.extend_from_slice(&[RECORD_CREDITS, 4, 0, 0, 2, 1, 0, 0]);
        assert!(parse_rx(&t).unwrap().payload.is_empty());
        // malformed
        assert_eq!(parse_rx(&f[..10]), Err(HtcError::Short));
        let mut b = f.clone();
        b[0] = 9;
        assert_eq!(parse_rx(&b), Err(HtcError::BadEndpoint));
        let mut b = f.clone();
        b[4] = 13; // trailer longer than payload
        assert_eq!(parse_rx(&b), Err(HtcError::BadTrailer));
        assert_eq!(parse_credit_reports(&[RECORD_CREDITS, 8, 0, 0, 1]), Err(HtcError::BadTrailer));
        assert_eq!(parse_credit_reports(&[1, 2]), Err(HtcError::BadTrailer));
        // unknown record skipped, eid >= 9 ends the record
        let r = parse_credit_reports(&[7, 0, 0, 0, RECORD_CREDITS, 8, 0, 0, 9, 1, 0, 0, 1, 1, 0, 0]).unwrap();
        assert!(r.is_empty());
        let mut big = HtcHdr { eid: 1, flags: 0, payload_len: 4089, ctrl0: 0, ctrl1: 0 }.encode().to_vec();
        big.resize(8 + 4089, 0);
        assert_eq!(parse_rx(&big), Err(HtcError::TooLong));
    }

    #[test]
    fn misc() {
        assert_eq!(control_msg_id(&[0x03, 0x00, 0x00, 0x01]), Some(3));
        assert_eq!(credits_needed(108, 64), 2);
        assert_eq!(credits_needed(64, 64), 1);
        assert_eq!(credits_needed(1, 0), u32::MAX);
        assert_eq!(service_pipes(SVC_RSVD_CTRL), Some((0, 2)));
        assert_eq!(service_pipes(SVC_WMI_CONTROL), Some((3, 2)));
        assert_eq!(service_pipes(SVC_HTT_DATA_MSG), Some((4, 1)));
        assert_eq!(service_pipes(SVC_PKT_LOG), None);
    }
}
