//! Client-side PDUs of MS-RDPBCGR: what the client writes and how it reads
//! the server's answers. Little-endian everywhere except the X.224/MCS
//! headers, which are big-endian (T.123/T.125).

use alloc::string::String;
use alloc::vec::Vec;

use rdp::crypto::utf16;
use rdp::der;

pub const PROTOCOL_SSL: u32 = 1;
pub const PROTOCOL_HYBRID: u32 = 2;

/// Little-endian reader with bounds checks.
#[derive(Clone)]
pub struct Rd<'a> {
    pub data: &'a [u8],
}

impl<'a> Rd<'a> {
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
        Self { data }
    }
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.data.len() < n {
            return None;
        }
        let (head, rest) = self.data.split_at(n);
        self.data = rest;
        Some(head)
    }
    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_le_bytes([b[0], b[1]]))
    }
    pub fn u16_be(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }
    pub fn u32(&mut self) -> Option<u32> {
        let b = self.take(4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn skip(&mut self, n: usize) -> Option<()> {
        self.take(n).map(|_| ())
    }
    #[must_use]
    pub fn left(&self) -> usize {
        self.data.len()
    }
}

/// Little-endian writer.
#[derive(Default)]
pub struct Wr(pub Vec<u8>);

impl Wr {
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    pub fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
    pub fn zeros(&mut self, n: usize) -> &mut Self {
        self.0.resize(self.0.len() + n, 0);
        self
    }
    /// UTF-16 into a fixed field of `bytes` (zero-padded, cut to leave a
    /// terminating zero).
    pub fn utf16_fixed(&mut self, text: &str, bytes: usize) -> &mut Self {
        let mut encoded = utf16(text);
        encoded.truncate(bytes.saturating_sub(2) & !1);
        let pad = bytes - encoded.len();
        self.bytes(&encoded).zeros(pad)
    }
}

/// What kind of frame starts the buffer, and its length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    /// TPKT (slow path): X.224 and everything above it.
    Tpkt(usize),
    /// Fast-path output.
    FastPath(usize),
}

/// The complete frame at the start of `data`; `None` — need more bytes.
#[must_use]
pub fn frame(data: &[u8]) -> Option<Frame> {
    let first = *data.first()?;
    if first & 0x03 == 0x03 {
        if data.len() < 4 {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([data[2], data[3]]));
        return (data.len() >= len && len >= 4).then_some(Frame::Tpkt(len.max(4)));
    }
    let b1 = *data.get(1)?;
    let len = if b1 & 0x80 != 0 { (usize::from(b1 & 0x7F) << 8) | usize::from(*data.get(2)?) } else { usize::from(b1) };
    (data.len() >= len && len >= 2).then_some(Frame::FastPath(len.max(2)))
}

#[must_use]
pub fn tpkt(payload: &[u8]) -> Vec<u8> {
    let len = payload.len() + 4;
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&[3, 0, (len >> 8) as u8, len as u8]);
    out.extend_from_slice(payload);
    out
}

/// TPKT + X.224 Data TPDU around `payload`.
#[must_use]
pub fn x224_data(payload: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(payload.len() + 3);
    inner.extend_from_slice(&[2, 0xF0, 0x80]);
    inner.extend_from_slice(payload);
    tpkt(&inner)
}

/// X.224 Connection Request with the routing cookie and RDP_NEG_REQ.
#[must_use]
pub fn connection_request(user: &str, protocols: u32) -> Vec<u8> {
    let mut cookie = Vec::new();
    // mstsc cuts the name to nine characters; ASCII only.
    let short: String = user.chars().filter(char::is_ascii_alphanumeric).take(9).collect();
    if !short.is_empty() {
        cookie.extend_from_slice(b"Cookie: mstshash=");
        cookie.extend_from_slice(short.as_bytes());
        cookie.extend_from_slice(b"\r\n");
    }
    let mut x224 = Vec::with_capacity(7 + cookie.len() + 8);
    x224.push((6 + cookie.len() + 8) as u8);
    x224.extend_from_slice(&[0xE0, 0, 0, 0, 0, 0]);
    x224.extend_from_slice(&cookie);
    x224.extend_from_slice(&[1, 0, 8, 0]);
    x224.extend_from_slice(&protocols.to_le_bytes());
    tpkt(&x224)
}

/// What the Connection Confirm says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Negotiation {
    Selected(u32),
    Failure(u32),
    /// No negotiation data: the server knows only Standard RDP Security.
    Legacy,
}

#[must_use]
pub fn parse_connection_confirm(frame: &[u8]) -> Option<Negotiation> {
    // TPKT(4) LI(1) CC(1) dst(2) src(2) class(1) [neg 8]
    if frame.len() < 11 || frame[5] & 0xF0 != 0xD0 {
        return None;
    }
    let neg = &frame[11..];
    if neg.len() < 8 {
        return Some(Negotiation::Legacy);
    }
    let value = u32::from_le_bytes([neg[4], neg[5], neg[6], neg[7]]);
    match neg[0] {
        2 => Some(Negotiation::Selected(value)),
        3 => Some(Negotiation::Failure(value)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// MCS / GCC
// ---------------------------------------------------------------------------

fn per_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else {
        out.push(0x80 | (len >> 8) as u8);
        out.push(len as u8);
    }
}

fn domain_parameters(values: [u64; 8]) -> Vec<u8> {
    let ints: Vec<Vec<u8>> = values.iter().map(|&v| der::int(v)).collect();
    let refs: Vec<&[u8]> = ints.iter().map(Vec::as_slice).collect();
    der::seq(&refs)
}

/// A static virtual channel the client asks for.
#[derive(Clone, Copy, Debug)]
pub struct ChannelDef {
    pub name: &'static str,
    pub options: u32,
}

/// Everything Client Core Data and friends carry.
pub struct ClientData<'a> {
    pub width: u16,
    pub height: u16,
    pub bpp: u16,
    pub keyboard_layout: u32,
    pub client_name: &'a str,
    pub selected: u32,
    pub channels: &'a [ChannelDef],
    /// Offer the graphics pipeline (RNS_UD_CS_SUPPORT_DYNVC_GFX_PROTOCOL).
    pub gfx: bool,
}

/// MCS Connect-Initial with the GCC Conference Create Request inside.
#[must_use]
pub fn connect_initial(data: &ClientData<'_>) -> Vec<u8> {
    let mut blocks = Wr::default();
    // CS_CORE
    let high = match data.bpp {
        32 | 24 => 24,
        other => other,
    };
    let mut early = 0x0001; // RNS_UD_CS_SUPPORT_ERRINFO_PDU
    if data.bpp == 32 {
        early |= 0x0002; // RNS_UD_CS_WANT_32BPP_SESSION
    }
    early |= 0x0020; // RNS_UD_CS_VALID_CONNECTION_TYPE
    if data.gfx {
        early |= 0x0100; // RNS_UD_CS_SUPPORT_DYNVC_GFX_PROTOCOL
    }
    blocks.u16(0xC001).u16(216);
    blocks.u32(0x0008_0004).u16(data.width).u16(data.height).u16(0xCA01).u16(0xAA03);
    blocks.u32(data.keyboard_layout).u32(2600).utf16_fixed(data.client_name, 32);
    blocks.u32(4).u32(0).u32(12).zeros(64);
    blocks.u16(0xCA01).u16(1).u32(0).u16(high).u16(0x000F).u16(early).zeros(64);
    blocks.u8(6).u8(0).u32(data.selected);
    // CS_CLUSTER: redirection version 4, redirection itself not supported.
    blocks.u16(0xC004).u16(12).u32(0x0000_000C).u32(0);
    // CS_SECURITY: no Standard RDP Security methods (TLS carries the session).
    blocks.u16(0xC002).u16(12).u32(0).u32(0);
    // CS_NET
    if !data.channels.is_empty() {
        blocks.u16(0xC003).u16((8 + data.channels.len() * 12) as u16).u32(data.channels.len() as u32);
        for channel in data.channels {
            let mut name = [0u8; 8];
            for (slot, b) in name.iter_mut().zip(channel.name.bytes().take(7)) {
                *slot = b;
            }
            blocks.bytes(&name).u32(channel.options);
        }
    }
    let user_data = blocks.0;

    let mut ccr = alloc::vec![0x00, 0x08, 0x00, 0x10, 0x00, 0x01, 0xC0, 0x00, 0x44, 0x75, 0x63, 0x61];
    per_len(&mut ccr, user_data.len());
    ccr.extend_from_slice(&user_data);
    let mut gcc = alloc::vec![0x00, 0x05, 0x00, 0x14, 0x7C, 0x00, 0x01];
    per_len(&mut gcc, ccr.len());
    gcc.extend_from_slice(&ccr);

    let body = [
        der::tlv(&[0x04], &[1]),
        der::tlv(&[0x04], &[1]),
        der::tlv(&[0x01], &[0xFF]),
        domain_parameters([34, 2, 0, 1, 0, 1, 65_535, 2]),
        domain_parameters([1, 1, 1, 1, 0, 1, 1056, 2]),
        domain_parameters([65_535, 64_535, 65_535, 1, 0, 1, 65_535, 2]),
        der::tlv(&[0x04], &gcc),
    ]
    .concat();
    x224_data(&der::tlv(&[0x7F, 0x65], &body))
}

/// What the server's GCC Conference Create Response says.
#[derive(Clone, Debug, Default)]
pub struct ServerData {
    pub version: u32,
    pub early_flags: u32,
    pub encryption_method: u32,
    pub io_channel: u16,
    pub channel_ids: Vec<u16>,
    pub msg_channel: u16,
}

/// Parse MCS Connect-Response; `Err(result)` — the server refused.
pub fn parse_connect_response(payload: &[u8]) -> Result<ServerData, u64> {
    let (outer, _) = der::read(payload).ok_or(255u64)?;
    if outer.tag != 0x7F || outer.tag2 != 0x66 {
        return Err(255);
    }
    let mut user_data: &[u8] = &[];
    for item in der::items(outer.content) {
        match item.tag {
            0x0A => {
                let result = der::uint(item.content).unwrap_or(255);
                if result != 0 {
                    return Err(result);
                }
            }
            0x04 => user_data = item.content,
            _ => {}
        }
    }
    let at = user_data.windows(4).position(|w| w == b"McDn").ok_or(254u64)? + 4;
    let mut rest = &user_data[at..];
    let first = *rest.first().ok_or(254u64)?;
    rest = if first & 0x80 != 0 { rest.get(2..).ok_or(254u64)? } else { &rest[1..] };
    let mut server = ServerData::default();
    let mut r = Rd::new(rest);
    while r.left() >= 4 {
        let kind = r.u16().ok_or(254u64)?;
        let len = usize::from(r.u16().ok_or(254u64)?);
        if len < 4 {
            break;
        }
        let Some(body) = r.take(len - 4) else { break };
        let mut b = Rd::new(body);
        match kind {
            0x0C01 => {
                server.version = b.u32().unwrap_or(0);
                let _requested = b.u32();
                server.early_flags = b.u32().unwrap_or(0);
            }
            0x0C02 => server.encryption_method = b.u32().unwrap_or(0),
            0x0C03 => {
                server.io_channel = b.u16().unwrap_or(1003);
                let count = b.u16().unwrap_or(0);
                for _ in 0..count {
                    if let Some(id) = b.u16() {
                        server.channel_ids.push(id);
                    }
                }
            }
            0x0C04 => server.msg_channel = b.u16().unwrap_or(0),
            _ => {}
        }
    }
    Ok(server)
}

#[must_use]
pub fn erect_domain_request() -> Vec<u8> {
    x224_data(&[0x04, 0x01, 0x00, 0x01, 0x00])
}

#[must_use]
pub fn attach_user_request() -> Vec<u8> {
    x224_data(&[0x28])
}

#[must_use]
pub fn channel_join_request(user: u16, channel: u16) -> Vec<u8> {
    let u = user.wrapping_sub(1001).to_be_bytes();
    let c = channel.to_be_bytes();
    x224_data(&[0x38, u[0], u[1], c[0], c[1]])
}

/// MCS Send Data Request on `channel`.
#[must_use]
pub fn send_data(user: u16, channel: u16, data: &[u8]) -> Vec<u8> {
    let u = user.wrapping_sub(1001).to_be_bytes();
    let c = channel.to_be_bytes();
    let mut mcs = Vec::with_capacity(data.len() + 8);
    mcs.extend_from_slice(&[0x64, u[0], u[1], c[0], c[1], 0x70]);
    per_len(&mut mcs, data.len());
    mcs.extend_from_slice(data);
    x224_data(&mcs)
}

#[must_use]
pub fn disconnect_ultimatum() -> Vec<u8> {
    // rn-user-requested (3)
    x224_data(&[0x21, 0x80])
}

/// MCS PDUs the client reads.
#[derive(Debug)]
pub enum Mcs<'a> {
    AttachUserConfirm { result: u8, user: u16 },
    ChannelJoinConfirm { result: u8, channel: u16 },
    SendDataIndication { channel: u16, data: &'a [u8] },
    Disconnect(u8),
    Other(u8),
}

#[must_use]
pub fn parse_mcs(payload: &[u8]) -> Option<Mcs<'_>> {
    let kind = *payload.first()? >> 2;
    match kind {
        11 => {
            let result = *payload.get(1)?;
            let user = payload.get(2..4).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]).wrapping_add(1001));
            Some(Mcs::AttachUserConfirm { result, user })
        }
        15 => {
            let result = *payload.get(1)?;
            let requested = u16::from_be_bytes([*payload.get(4)?, *payload.get(5)?]);
            let channel = payload.get(6..8).map_or(requested, |b| u16::from_be_bytes([b[0], b[1]]));
            Some(Mcs::ChannelJoinConfirm { result, channel })
        }
        26 => {
            let channel = u16::from_be_bytes([*payload.get(3)?, *payload.get(4)?]);
            let first = *payload.get(6)?;
            let (len, at) = if first & 0x80 != 0 {
                ((usize::from(first & 0x7F) << 8) | usize::from(*payload.get(7)?), 8)
            } else {
                (usize::from(first), 7)
            };
            let data = payload.get(at..at + len).unwrap_or(&payload[at.min(payload.len())..]);
            Some(Mcs::SendDataIndication { channel, data })
        }
        8 => {
            // Disconnect Provider Ultimatum: reason in the low bits.
            let reason = ((payload[0] & 0x01) << 2) | (payload.get(1).copied().unwrap_or(0) >> 6);
            Some(Mcs::Disconnect(reason))
        }
        other => Some(Mcs::Other(other)),
    }
}

// ---------------------------------------------------------------------------
// Client Info, share control and data
// ---------------------------------------------------------------------------

pub const SEC_INFO_PKT: u16 = 0x0040;
pub const SEC_LICENSE_PKT: u16 = 0x0080;

/// Everything the Client Info PDU carries.
pub struct ClientInfo<'a> {
    pub domain: &'a str,
    pub user: &'a str,
    pub password: &'a str,
    pub sound: bool,
    pub performance: u32,
    /// Minutes west of UTC (Moscow: -180).
    pub bias: i32,
}

fn with_null(text: &str) -> Vec<u8> {
    let mut out = utf16(text);
    out.extend_from_slice(&[0, 0]);
    out
}

/// Client Info PDU (with its basic security header).
#[must_use]
pub fn client_info(info: &ClientInfo<'_>) -> Vec<u8> {
    let mut flags = 0x0000_0001 // INFO_MOUSE
        | 0x0000_0002 // INFO_DISABLECTRLALTDEL
        | 0x0000_0010 // INFO_UNICODE
        | 0x0000_0020 // INFO_MAXIMIZESHELL
        | 0x0000_0040 // INFO_LOGONNOTIFY
        | 0x0000_0100 // INFO_ENABLEWINDOWSKEY
        | 0x0001_0000 // INFO_LOGONERRORS
        | 0x0002_0000; // INFO_MOUSE_HAS_WHEEL
    if !info.password.is_empty() {
        flags |= 0x0000_0008; // INFO_AUTOLOGON
    }
    if !info.sound {
        flags |= 0x0008_0000; // INFO_NOAUDIOPLAYBACK
    }
    let domain = utf16(info.domain);
    let user = utf16(info.user);
    let password = utf16(info.password);
    let mut w = Wr::default();
    w.u16(SEC_INFO_PKT).u16(0);
    w.u32(0).u32(flags);
    w.u16(domain.len() as u16).u16(user.len() as u16).u16(password.len() as u16).u16(0).u16(0);
    w.bytes(&domain).u16(0).bytes(&user).u16(0).bytes(&password).u16(0).u16(0).u16(0);
    // TS_EXTENDED_INFO_PACKET
    let address = with_null("0.0.0.0");
    let dir = with_null("C:\\Windows\\System32\\mstscax.dll");
    w.u16(2).u16(address.len() as u16).bytes(&address);
    w.u16(dir.len() as u16).bytes(&dir);
    // TS_TIME_ZONE_INFORMATION (172 bytes): bias, names empty, no DST.
    w.u32(info.bias as u32).zeros(64).zeros(16).u32(0).zeros(64).zeros(16).u32(0);
    w.u32(0).u32(info.performance).u16(0);
    w.0
}

pub const PDUTYPE_DEMANDACTIVE: u16 = 0x1;
pub const PDUTYPE_CONFIRMACTIVE: u16 = 0x3;
pub const PDUTYPE_DEACTIVATEALL: u16 = 0x6;
pub const PDUTYPE_DATA: u16 = 0x7;
pub const PDUTYPE_SERVER_REDIR: u16 = 0xA;

pub const PDUTYPE2_UPDATE: u8 = 2;
pub const PDUTYPE2_CONTROL: u8 = 20;
pub const PDUTYPE2_POINTER: u8 = 27;
pub const PDUTYPE2_INPUT: u8 = 28;
pub const PDUTYPE2_SYNCHRONIZE: u8 = 31;
pub const PDUTYPE2_REFRESH_RECT: u8 = 33;
pub const PDUTYPE2_PLAY_SOUND: u8 = 34;
pub const PDUTYPE2_SUPPRESS_OUTPUT: u8 = 35;
pub const PDUTYPE2_SHUTDOWN_DENIED: u8 = 37;
pub const PDUTYPE2_SAVE_SESSION_INFO: u8 = 38;
pub const PDUTYPE2_FONTLIST: u8 = 39;
pub const PDUTYPE2_FONTMAP: u8 = 40;
pub const PDUTYPE2_SET_ERROR_INFO: u8 = 47;

/// Share Control header around `body`.
#[must_use]
pub fn share_control(pdu_type: u16, source: u16, body: &[u8]) -> Vec<u8> {
    let mut w = Wr::default();
    w.u16((body.len() + 6) as u16).u16(pdu_type | 0x10).u16(source).bytes(body);
    w.0
}

/// Share Data PDU (`pduType2`) from `source`.
#[must_use]
pub fn share_data(share_id: u32, source: u16, pdu_type2: u8, data: &[u8]) -> Vec<u8> {
    let mut w = Wr::default();
    w.u32(share_id).u8(0).u8(1).u16((data.len() + 4) as u16).u8(pdu_type2).u8(0).u16(0).bytes(data);
    share_control(PDUTYPE_DATA, source, &w.0)
}

/// `(pduType, pduSource, body)` of a Share Control PDU; `None` for flow
/// control PDUs and garbage.
#[must_use]
pub fn parse_share_control(data: &[u8]) -> Option<(u16, &[u8])> {
    let mut r = Rd::new(data);
    let total = r.u16()?;
    if total == 0x8000 {
        return None;
    }
    let kind = r.u16()? & 0x0F;
    let _source = r.u16();
    let end = usize::from(total).clamp(6, data.len());
    Some((kind, data.get(6..end).unwrap_or(&[])))
}

/// `(pduType2, data)` of a Share Data PDU body.
#[must_use]
pub fn parse_share_data(body: &[u8]) -> Option<(u8, &[u8])> {
    let mut r = Rd::new(body);
    r.skip(4 + 1 + 1 + 2)?;
    let kind = r.u8()?;
    let compressed = r.u8()?;
    r.skip(2)?;
    if compressed & 0x20 != 0 {
        // PACKET_COMPRESSED: we never offered bulk compression.
        return None;
    }
    Some((kind, r.data))
}

#[must_use]
pub fn synchronize(server_channel: u16) -> Vec<u8> {
    let mut w = Wr::default();
    w.u16(1).u16(server_channel);
    w.0
}

#[must_use]
pub fn control(action: u16) -> Vec<u8> {
    let mut w = Wr::default();
    w.u16(action).u16(0).u32(0);
    w.0
}

#[must_use]
pub fn font_list() -> Vec<u8> {
    let mut w = Wr::default();
    w.u16(0).u16(0).u16(3).u16(0x32);
    w.0
}

#[must_use]
pub fn suppress_output(allow: bool, width: u16, height: u16) -> Vec<u8> {
    let mut w = Wr::default();
    w.u8(u8::from(allow)).zeros(3);
    if allow {
        w.u16(0).u16(0).u16(width.saturating_sub(1)).u16(height.saturating_sub(1));
    }
    w.0
}

#[must_use]
pub fn refresh_rect(width: u16, height: u16) -> Vec<u8> {
    let mut w = Wr::default();
    w.u8(1).zeros(3).u16(0).u16(0).u16(width.saturating_sub(1)).u16(height.saturating_sub(1));
    w.0
}

/// Server's capabilities the client acts on.
#[derive(Clone, Debug, Default)]
pub struct ServerCaps {
    pub width: u16,
    pub height: u16,
    pub bpp: u16,
    pub fastpath_output: bool,
    pub input_flags: u16,
    pub vc_chunk: u32,
    pub large_pointer: bool,
    pub pointer_cache: u16,
}

/// Demand Active: `(shareId, capabilities)`.
#[must_use]
pub fn parse_demand_active(body: &[u8]) -> Option<(u32, ServerCaps)> {
    let mut r = Rd::new(body);
    let share_id = r.u32()?;
    let source_len = usize::from(r.u16()?);
    let _caps_len = r.u16()?;
    r.skip(source_len)?;
    let count = r.u16()?;
    r.skip(2)?;
    let mut caps = ServerCaps { vc_chunk: 1600, ..ServerCaps::default() };
    for _ in 0..count {
        let kind = r.u16()?;
        let len = usize::from(r.u16()?);
        let data = r.take(len.checked_sub(4)?)?;
        let mut c = Rd::new(data);
        match kind {
            // General: extraFlags at offset 10.
            1 => {
                c.skip(10);
                caps.fastpath_output = c.u16().is_some_and(|f| f & 0x0001 != 0);
            }
            // Bitmap: preferredBitsPerPixel, 3 × receive, width, height.
            2 => {
                caps.bpp = c.u16().unwrap_or(0);
                c.skip(6);
                caps.width = c.u16().unwrap_or(0);
                caps.height = c.u16().unwrap_or(0);
            }
            8 => {
                let _color = c.u16();
                let color_cache = c.u16().unwrap_or(0);
                caps.pointer_cache = c.u16().unwrap_or(color_cache);
            }
            13 => caps.input_flags = c.u16().unwrap_or(0),
            20 => {
                let _flags = c.u32();
                caps.vc_chunk = c.u32().filter(|&n| n >= 64).unwrap_or(1600);
            }
            27 => caps.large_pointer = c.u16().is_some_and(|f| f & 0x0001 != 0),
            _ => {}
        }
    }
    Some((share_id, caps))
}

fn cap(w: &mut Wr, kind: u16, body: &[u8]) -> u16 {
    w.u16(kind).u16((body.len() + 4) as u16).bytes(body);
    1
}

/// Confirm Active with the client's capability sets.
#[must_use]
pub fn confirm_active(share_id: u32, user: u16, width: u16, height: u16, bpp: u16, keyboard_layout: u32) -> Vec<u8> {
    let mut sets = Wr::default();
    let mut count = 0u16;
    // General: Windows NT, FASTPATH_OUTPUT | LONG_CREDENTIALS | AUTORECONNECT
    // | ENC_SALTED_CHECKSUM | NO_BITMAP_COMPRESSION_HDR, refresh and suppress.
    let mut b = Wr::default();
    b.u16(1).u16(3).u16(0x0200).u16(0).u16(0).u16(0x0001 | 0x0004 | 0x0008 | 0x0010 | 0x0400).u16(0).u16(0).u16(0).u8(1).u8(1);
    count += cap(&mut sets, 1, &b.0);
    // Bitmap: our depth and size, resize allowed, compression, skip alpha.
    let mut b = Wr::default();
    b.u16(bpp).u16(1).u16(1).u16(1).u16(width).u16(height).u16(0).u16(1).u16(1).u8(0).u8(0x08).u16(1).u16(0);
    count += cap(&mut sets, 2, &b.0);
    // Order: no drawing orders at all — the server sends bitmaps.
    let mut b = Wr::default();
    b.zeros(16).u32(0).u16(1).u16(20).u16(0).u16(1).u16(0).u16(0x0002 | 0x0008 | 0x0020).zeros(32);
    b.u16(0).u16(0).u32(0).u32(0).u16(0).u16(0).u16(0).u16(0);
    count += cap(&mut sets, 3, &b.0);
    // Bitmap cache (rev. 1) with no caches.
    let mut b = Wr::default();
    b.zeros(24).zeros(12);
    count += cap(&mut sets, 4, &b.0);
    // Pointer: color pointers, 25 cached.
    let mut b = Wr::default();
    b.u16(1).u16(25).u16(25);
    count += cap(&mut sets, 8, &b.0);
    // Input: scancodes, extended mouse, fast-path, Unicode, horizontal wheel.
    let mut b = Wr::default();
    b.u16(0x0001 | 0x0004 | 0x0008 | 0x0010 | 0x0020 | 0x0100).u16(0).u32(keyboard_layout).u32(4).u32(0).u32(12).zeros(64);
    count += cap(&mut sets, 13, &b.0);
    // Brush: none.
    let mut b = Wr::default();
    b.u32(0);
    count += cap(&mut sets, 15, &b.0);
    // Glyph cache: none.
    let mut b = Wr::default();
    b.zeros(40).u32(0).u16(0).u16(0);
    count += cap(&mut sets, 16, &b.0);
    // Offscreen cache: none.
    let mut b = Wr::default();
    b.u32(0).u16(0).u16(0);
    count += cap(&mut sets, 17, &b.0);
    // Virtual channels: no compression, 1600-byte chunks.
    let mut b = Wr::default();
    b.u32(0).u32(1600);
    count += cap(&mut sets, 20, &b.0);
    // Sound: beeps.
    let mut b = Wr::default();
    b.u16(1).u16(0);
    count += cap(&mut sets, 12, &b.0);
    // Share, font, control, activation.
    let mut b = Wr::default();
    b.u16(0).u16(0);
    count += cap(&mut sets, 9, &b.0);
    let mut b = Wr::default();
    b.u16(1).u16(0);
    count += cap(&mut sets, 14, &b.0);
    let mut b = Wr::default();
    b.u16(0).u16(0).u16(2).u16(2);
    count += cap(&mut sets, 5, &b.0);
    let mut b = Wr::default();
    b.u16(0).u16(0).u16(0).u16(0);
    count += cap(&mut sets, 7, &b.0);
    // Large pointers (96×96 and 384×384).
    let mut b = Wr::default();
    b.u16(0x0003);
    count += cap(&mut sets, 27, &b.0);
    // Multifragment update: whole frames of bitmaps.
    let mut b = Wr::default();
    b.u32(8 * 1024 * 1024);
    count += cap(&mut sets, 26, &b.0);

    let source = b"MSTSC\0";
    let mut body = Wr::default();
    body.u32(share_id).u16(0x03EA).u16(source.len() as u16).u16((sets.0.len() + 4) as u16).bytes(source);
    body.u16(count).u16(0).bytes(&sets.0);
    share_control(PDUTYPE_CONFIRMACTIVE, user, &body.0)
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

pub const PTR_MOVE: u16 = 0x0800;
pub const PTR_DOWN: u16 = 0x8000;
pub const PTR_BUTTON1: u16 = 0x1000;
pub const PTR_BUTTON2: u16 = 0x2000;
pub const PTR_BUTTON3: u16 = 0x4000;
pub const PTR_WHEEL: u16 = 0x0200;
pub const PTR_HWHEEL: u16 = 0x0400;
pub const PTR_WHEEL_NEGATIVE: u16 = 0x0100;

/// One input event, both paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Set-1 scancode; `extended` — the E0 prefix.
    Key { code: u8, extended: bool, down: bool },
    Unicode { unit: u16, down: bool },
    Mouse { flags: u16, x: u16, y: u16 },
    /// Scroll, Num, Caps lock states.
    Sync { toggles: u32 },
}

fn fastpath_event(w: &mut Wr, event: Input) {
    match event {
        Input::Key { code, extended, down } => {
            let mut flags = 0u8;
            if !down {
                flags |= 0x01;
            }
            if extended {
                flags |= 0x02;
            }
            w.u8(flags).u8(code);
        }
        Input::Unicode { unit, down } => {
            w.u8((4 << 5) | u8::from(!down)).u16(unit);
        }
        Input::Mouse { flags, x, y } => {
            w.u8(1 << 5).u16(flags).u16(x).u16(y);
        }
        Input::Sync { toggles } => {
            w.u8((3 << 5) | (toggles as u8 & 0x1F));
        }
    }
}

/// A fast-path input PDU with `events` (at most 255).
#[must_use]
pub fn fastpath_input(events: &[Input]) -> Vec<u8> {
    let mut body = Wr::default();
    for &event in events.iter().take(255) {
        fastpath_event(&mut body, event);
    }
    let count = events.len().min(255);
    let (header, extra) = if count < 16 { ((count as u8) << 2, None) } else { (0, Some(count as u8)) };
    let len = 1 + 2 + usize::from(extra.is_some()) + body.0.len();
    let mut out = Vec::with_capacity(len);
    out.push(header);
    out.push(0x80 | (len >> 8) as u8);
    out.push(len as u8);
    if let Some(n) = extra {
        out.push(n);
    }
    out.extend_from_slice(&body.0);
    out
}

/// Slow-path Input Event PDU data (for servers without fast-path input).
#[must_use]
pub fn slowpath_input(events: &[Input]) -> Vec<u8> {
    let mut w = Wr::default();
    w.u16(events.len() as u16).u16(0);
    for &event in events {
        w.u32(0);
        match event {
            Input::Key { code, extended, down } => {
                let mut flags = if down { 0 } else { 0x8000 };
                if extended {
                    flags |= 0x0100;
                }
                w.u16(4).u16(flags).u16(u16::from(code)).u16(0);
            }
            Input::Unicode { unit, down } => {
                w.u16(5).u16(if down { 0 } else { 0x8000 }).u16(unit).u16(0);
            }
            Input::Mouse { flags, x, y } => {
                w.u16(0x8001).u16(flags).u16(x).u16(y);
            }
            Input::Sync { toggles } => {
                w.u16(0).u16(0).u32(toggles);
            }
        }
    }
    w.0
}

/// Text of a Set Error Info code (MS-RDPBCGR 2.2.5.1.1).
#[must_use]
pub fn error_info_text(code: u32) -> Option<&'static str> {
    Some(match code {
        0 => return None,
        0x0001 => "Сеанс завершён администратором удалённого компьютера.",
        0x0002 => "Сеанс завершён: администратор выполнил выход пользователя.",
        0x0003 => "Сеанс отключён: превышено время простоя.",
        0x0004 => "Сеанс отключён: превышено время на вход в систему.",
        0x0005 => "Сеанс отключён: к нему подключился другой пользователь (или вы — с другого компьютера).",
        0x0006 => "У удалённого компьютера закончилась память.",
        0x0007 => "Удалённый компьютер отказал в подключении.",
        0x0009 => "Недостаточно прав для подключения к удалённому компьютеру.",
        0x000A => "Удалённый компьютер требует ввести учётные данные заново.",
        0x000B => "Сеанс отключён пользователем удалённого компьютера.",
        0x000C => "Пользователь вышел из системы на удалённом компьютере.",
        0x0010..=0x0019 => "Удалённый компьютер закрыл сеанс из-за внутренней ошибки.",
        0x0100..=0x010F => "Ошибка лицензирования удалённых рабочих столов на сервере (нет лицензий клиентского доступа или сервера лицензирования).",
        0x0400..=0x0420 => "Подключение через шлюз или балансировщик не удалось.",
        _ => "Удалённый компьютер завершил подключение из-за ошибки протокола.",
    })
}
