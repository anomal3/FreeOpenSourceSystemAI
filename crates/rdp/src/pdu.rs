//! Wire formats of RDP (MS-RDPBCGR) the server reads and writes.
//!
//! Byte order: TPKT and X.224 big-endian, MCS PER/BER big-endian, everything
//! of RDP itself (GCC user data, share headers, capabilities, fast-path)
//! little-endian.

use alloc::string::String;
use alloc::vec::Vec;

use crate::crypto::from_utf16;
use crate::der;

pub const PROTOCOL_RDP: u32 = 0;
pub const PROTOCOL_SSL: u32 = 1;
pub const PROTOCOL_HYBRID: u32 = 2;
pub const PROTOCOL_HYBRID_EX: u32 = 8;

/// MCS channel of the server's "user" (pduSource of share headers).
pub const SERVER_CHANNEL: u16 = 1002;
/// The I/O channel: everything that is not a virtual channel.
pub const IO_CHANNEL: u16 = 1003;
/// First virtual channel id; the static channels of the client get
/// `FIRST_VC..FIRST_VC + count`.
pub const FIRST_VC: u16 = 1004;

/// The user channel given to the client in Attach User Confirm: right after
/// its virtual channels. A fixed 1007 was the id of the fourth virtual
/// channel too — mstsc asks for four (rdpdr, rdpsnd, cliprdr, drdynvc), got
/// two channels under one id and joined them again and again until it timed
/// out (0x904); FreeRDP with three channels never hit it.
#[must_use]
pub fn user_channel(channels: usize) -> u16 {
    FIRST_VC + channels.min(31) as u16
}

/// Little-endian reader with bounds checks.
pub struct Le<'a> {
    pub data: &'a [u8],
}

impl<'a> Le<'a> {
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
}

/// Little-endian writer.
#[derive(Default)]
pub struct Out(pub Vec<u8>);

impl Out {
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
}

// ---------------------------------------------------------------------------
// Framing
// ---------------------------------------------------------------------------

/// What kind of frame starts the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    /// TPKT (slow path): X.224 and everything above it.
    Tpkt,
    /// Fast-path input.
    FastPath,
}

/// Length of the complete frame at the start of `data`; `None` — need more.
#[must_use]
pub fn frame(data: &[u8]) -> Option<(Frame, usize)> {
    let first = *data.first()?;
    if first == 3 {
        if data.len() < 4 {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([data[2], data[3]]));
        return (data.len() >= len && len >= 4).then_some((Frame::Tpkt, len));
    }
    let b1 = *data.get(1)?;
    let len = if b1 & 0x80 != 0 { (usize::from(b1 & 0x7F) << 8) | usize::from(*data.get(2)?) } else { usize::from(b1) };
    (data.len() >= len && len >= 2).then_some((Frame::FastPath, len))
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

/// Payload of an X.224 Data TPDU in a whole TPKT frame.
#[must_use]
pub fn x224_payload(frame: &[u8]) -> Option<&[u8]> {
    if frame.len() < 7 || frame[5] != 0xF0 {
        return None;
    }
    Some(&frame[7..])
}

// ---------------------------------------------------------------------------
// X.224 connection
// ---------------------------------------------------------------------------

/// What the Connection Request asked for.
#[derive(Debug, Default)]
pub struct ConnectionRequest {
    /// `mstshash=` of the cookie (the user name mstsc thinks of), if any.
    pub cookie: String,
    /// RDP_NEG_REQ requestedProtocols; `None` — no negotiation (old client).
    pub protocols: Option<u32>,
}

#[must_use]
pub fn parse_connection_request(frame: &[u8]) -> Option<ConnectionRequest> {
    // TPKT(4) LI(1) CR-CDT(1) DST-REF(2) SRC-REF(2) CLASS(1)
    if frame.len() < 11 || frame[5] & 0xF0 != 0xE0 {
        return None;
    }
    let mut rest = &frame[11..];
    let mut request = ConnectionRequest::default();
    if rest.starts_with(b"Cookie:") {
        let end = rest.windows(2).position(|w| w == b"\r\n")?;
        let line = &rest[..end];
        if let Some(at) = line.windows(9).position(|w| w == b"mstshash=") {
            request.cookie = String::from_utf8_lossy(&line[at + 9..]).into_owned();
        }
        rest = &rest[end + 2..];
    }
    if rest.len() >= 8 && rest[0] == 1 {
        request.protocols = Some(u32::from_le_bytes([rest[4], rest[5], rest[6], rest[7]]));
    }
    Some(request)
}

/// Connection Confirm with RDP_NEG_RSP.
#[must_use]
pub fn connection_confirm(selected: u32) -> Vec<u8> {
    // flags: EXTENDED_CLIENT_DATA_SUPPORTED.
    let mut payload = vec![14, 0xD0, 0, 0, 0x12, 0x34, 0, 2, 0x01, 8, 0];
    payload.extend_from_slice(&selected.to_le_bytes());
    tpkt(&payload)
}

/// Connection Confirm with RDP_NEG_FAILURE (`code`: 1 SSL_REQUIRED_BY_SERVER,
/// 5 HYBRID_REQUIRED_BY_SERVER).
#[must_use]
pub fn connection_failure(code: u32) -> Vec<u8> {
    let mut payload = vec![14, 0xD0, 0, 0, 0x12, 0x34, 0, 3, 0, 8, 0];
    payload.extend_from_slice(&code.to_le_bytes());
    tpkt(&payload)
}

// ---------------------------------------------------------------------------
// MCS Connect / GCC
// ---------------------------------------------------------------------------

/// Client data blocks of the GCC Conference Create Request.
#[derive(Debug, Default, Clone)]
pub struct ClientData {
    pub width: u16,
    pub height: u16,
    pub high_color: u16,
    pub supported_depths: u16,
    pub early_flags: u16,
    pub keyboard_layout: u32,
    pub client_name: String,
    pub client_build: u32,
    pub selected_protocol: u32,
    /// Static virtual channels the client wants, in order (`cliprdr`, `rdpsnd`...).
    pub channels: Vec<String>,
    /// Their CHANNEL_DEF options, same order (`CHANNEL_OPTION_SHOW_PROTOCOL`
    /// asks the channel header flag of the same name on what we send).
    pub channel_options: Vec<u32>,
    /// Monitors (left, top, right, bottom inclusive, primary flag).
    pub monitors: Vec<(i32, i32, i32, i32, bool)>,
}

fn per_len(data: &[u8]) -> Option<(usize, &[u8])> {
    let first = *data.first()?;
    if first & 0x80 != 0 {
        let len = (usize::from(first & 0x7F) << 8) | usize::from(*data.get(1)?);
        Some((len, &data[2..]))
    } else {
        Some((usize::from(first), &data[1..]))
    }
}

fn put_per_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else {
        out.extend_from_slice(&[0x80 | (len >> 8) as u8, len as u8]);
    }
}

/// MCS Connect-Initial (BER) → client data blocks.
#[must_use]
pub fn parse_connect_initial(payload: &[u8]) -> Option<ClientData> {
    let (element, _) = der::read(payload)?;
    if element.tag != 0x7F || element.tag2 != 0x65 {
        return None;
    }
    let user_data = der::items(element.content).filter(|e| e.tag == 0x04).nth(2)?.content;
    let at = user_data.windows(4).position(|w| w == b"Duca")?;
    let (len, blocks) = per_len(&user_data[at + 4..])?;
    let blocks = blocks.get(..len)?;
    parse_client_blocks(blocks)
}

fn parse_client_blocks(mut data: &[u8]) -> Option<ClientData> {
    let mut client = ClientData::default();
    while data.len() >= 4 {
        let kind = u16::from_le_bytes([data[0], data[1]]);
        let len = usize::from(u16::from_le_bytes([data[2], data[3]]));
        if len < 4 || len > data.len() {
            return None;
        }
        let body = &data[4..len];
        let mut r = Le::new(body);
        match kind {
            0xC001 => {
                r.u32()?;
                client.width = r.u16()?;
                client.height = r.u16()?;
                r.u16()?;
                r.u16()?;
                client.keyboard_layout = r.u32()?;
                client.client_build = r.u32()?;
                let name = r.take(32)?;
                let end = name.chunks_exact(2).position(|p| p == [0, 0]).unwrap_or(16) * 2;
                client.client_name = from_utf16(&name[..end]);
                // keyboardType, subType, funcKey, imeFileName, postBeta2ColorDepth,
                // clientProductId, serialNumber
                if r.skip(12 + 64 + 2 + 2 + 4).is_some() {
                    client.high_color = r.u16().unwrap_or(0);
                    client.supported_depths = r.u16().unwrap_or(0);
                    client.early_flags = r.u16().unwrap_or(0);
                    if r.skip(64 + 2).is_some() {
                        client.selected_protocol = r.u32().unwrap_or(0);
                    }
                }
            }
            0xC003 => {
                let count = r.u32()?;
                for _ in 0..count.min(31) {
                    let name = r.take(8)?;
                    let options = r.u32()?;
                    let end = name.iter().position(|&b| b == 0).unwrap_or(8);
                    client.channels.push(String::from_utf8_lossy(&name[..end]).into_owned());
                    client.channel_options.push(options);
                }
            }
            0xC005 => {
                r.u32()?;
                let count = r.u32()?;
                for _ in 0..count.min(16) {
                    let left = r.u32()? as i32;
                    let top = r.u32()? as i32;
                    let right = r.u32()? as i32;
                    let bottom = r.u32()? as i32;
                    let flags = r.u32()?;
                    client.monitors.push((left, top, right, bottom, flags & 1 != 0));
                }
            }
            _ => {}
        }
        data = &data[len..];
    }
    Some(client)
}

/// MCS Connect-Response with the GCC Conference Create Response.
#[must_use]
pub fn connect_response(client: &ClientData, requested_protocols: u32) -> Vec<u8> {
    let mut blocks = Out::default();
    // SC_CORE: version 10.7 (RDP 10), requested protocols, early capability flags.
    blocks.u16(0x0C01).u16(16).u32(0x0008_0004).u32(requested_protocols).u32(0);
    // SC_SECURITY: no RDP-level encryption — TLS does it.
    blocks.u16(0x0C02).u16(12).u32(0).u32(0);
    // SC_NET: the I/O channel and one id per requested channel.
    let count = client.channels.len() as u16;
    let pad = count % 2 == 1;
    blocks.u16(0x0C03).u16(8 + 2 * count + if pad { 2 } else { 0 }).u16(IO_CHANNEL).u16(count);
    for i in 0..count {
        blocks.u16(FIRST_VC + i);
    }
    if pad {
        blocks.u16(0);
    }
    let blocks = blocks.0;

    let mut gcc = vec![0x00, 0x05, 0x00, 0x14, 0x7C, 0x00, 0x01];
    put_per_len(&mut gcc, blocks.len() + 14);
    gcc.extend_from_slice(&[0x14, 0x76, 0x0A, 0x01, 0x01, 0x00, 0x01, 0xC0, 0x00, b'M', b'c', b'D', b'n']);
    put_per_len(&mut gcc, blocks.len());
    gcc.extend_from_slice(&blocks);

    let params = der::seq(&[
        &der::int(34),
        &der::int(3),
        &der::int(0),
        &der::int(1),
        &der::int(0),
        &der::int(1),
        &der::int(65528),
        &der::int(2),
    ]);
    let body = [der::tlv(&[0x0A], &[0]), der::int(0), params, der::octets(&gcc)].concat();
    der::tlv(&[0x7F, 0x66], &body)
}

// ---------------------------------------------------------------------------
// MCS domain PDUs (PER)
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum Mcs<'a> {
    ErectDomain,
    AttachUser,
    ChannelJoin { channel: u16 },
    SendData { channel: u16, data: &'a [u8] },
    Disconnect,
    Other(u8),
}

#[must_use]
pub fn parse_mcs(payload: &[u8]) -> Option<Mcs<'_>> {
    let kind = *payload.first()? >> 2;
    let mut r = Le::new(&payload[1..]);
    Some(match kind {
        1 => Mcs::ErectDomain,
        10 => Mcs::AttachUser,
        14 => {
            r.u16_be()?;
            Mcs::ChannelJoin { channel: r.u16_be()? }
        }
        25 => {
            r.u16_be()?;
            let channel = r.u16_be()?;
            r.u8()?;
            let (len, rest) = per_len(r.data)?;
            Mcs::SendData { channel, data: rest.get(..len)? }
        }
        8 => Mcs::Disconnect,
        other => Mcs::Other(other),
    })
}

#[must_use]
pub fn attach_user_confirm(user: u16) -> Vec<u8> {
    let id = user - 1001;
    x224_data(&[0x2E, 0x00, (id >> 8) as u8, id as u8])
}

#[must_use]
pub fn channel_join_confirm(user: u16, channel: u16) -> Vec<u8> {
    let id = user - 1001;
    x224_data(&[0x3E, 0x00, (id >> 8) as u8, id as u8, (channel >> 8) as u8, channel as u8, (channel >> 8) as u8, channel as u8])
}

/// Send Data Indication on `channel` (server → client), slow path.
#[must_use]
pub fn send_data(channel: u16, data: &[u8]) -> Vec<u8> {
    let id = SERVER_CHANNEL - 1001;
    let mut payload = vec![0x68, (id >> 8) as u8, id as u8, (channel >> 8) as u8, channel as u8, 0x70];
    put_per_len(&mut payload, data.len());
    payload.extend_from_slice(data);
    x224_data(&payload)
}

/// Disconnect Provider Ultimatum (rn-user-requested).
#[must_use]
pub fn disconnect_ultimatum() -> Vec<u8> {
    x224_data(&[0x21, 0x80])
}

// ---------------------------------------------------------------------------
// Client Info, licensing
// ---------------------------------------------------------------------------

pub const SEC_INFO_PKT: u16 = 0x0040;
pub const SEC_LICENSE_PKT: u16 = 0x0080;

#[derive(Debug, Default)]
pub struct ClientInfo {
    pub domain: String,
    pub user: String,
    pub password: String,
    pub flags: u32,
}

/// TS_INFO_PACKET after the basic security header.
#[must_use]
pub fn parse_client_info(data: &[u8]) -> Option<ClientInfo> {
    let mut r = Le::new(data);
    let flags = r.u16()?;
    r.u16()?;
    if flags & SEC_INFO_PKT == 0 {
        return None;
    }
    r.u32()?;
    let info_flags = r.u32()?;
    let unicode = info_flags & 0x10 != 0;
    let cb_domain = usize::from(r.u16()?);
    let cb_user = usize::from(r.u16()?);
    let cb_password = usize::from(r.u16()?);
    let cb_shell = usize::from(r.u16()?);
    let cb_dir = usize::from(r.u16()?);
    let nul = if unicode { 2 } else { 1 };
    let mut text = |n: usize| -> Option<String> {
        let bytes = r.take(n + nul)?;
        let bytes = &bytes[..n];
        Some(if unicode { from_utf16(bytes) } else { String::from_utf8_lossy(bytes).into_owned() })
    };
    let domain = text(cb_domain)?;
    let user = text(cb_user)?;
    let password = text(cb_password)?;
    let _ = text(cb_shell);
    let _ = text(cb_dir);
    Some(ClientInfo { domain, user, password, flags: info_flags })
}

/// License Error Message STATUS_VALID_CLIENT: "no license needed".
#[must_use]
pub fn license_valid_client() -> Vec<u8> {
    let mut out = Out::default();
    out.u16(SEC_LICENSE_PKT).u16(0);
    out.u8(0xFF).u8(0x03).u16(16).u32(7).u32(2).u16(4).u16(0);
    out.0
}

// ---------------------------------------------------------------------------
// Share control / data
// ---------------------------------------------------------------------------

pub const PDUTYPE_DEMANDACTIVE: u16 = 0x1;
pub const PDUTYPE_CONFIRMACTIVE: u16 = 0x3;
pub const PDUTYPE_DEACTIVATEALL: u16 = 0x6;
pub const PDUTYPE_DATA: u16 = 0x7;

pub const PDUTYPE2_UPDATE: u8 = 2;
pub const PDUTYPE2_CONTROL: u8 = 20;
pub const PDUTYPE2_POINTER: u8 = 27;
pub const PDUTYPE2_INPUT: u8 = 28;
pub const PDUTYPE2_SYNCHRONIZE: u8 = 31;
pub const PDUTYPE2_REFRESH_RECT: u8 = 33;
pub const PDUTYPE2_SUPPRESS_OUTPUT: u8 = 35;
pub const PDUTYPE2_SHUTDOWN_REQUEST: u8 = 36;
pub const PDUTYPE2_SHUTDOWN_DENIED: u8 = 37;
pub const PDUTYPE2_SAVE_SESSION_INFO: u8 = 38;
pub const PDUTYPE2_FONTLIST: u8 = 39;
pub const PDUTYPE2_FONTMAP: u8 = 40;
pub const PDUTYPE2_SET_ERROR_INFO: u8 = 47;

pub const SHARE_ID: u32 = 0x0001_03EA;

#[must_use]
pub fn share_control(pdu_type: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Out::default();
    out.u16((body.len() + 6) as u16).u16(pdu_type | 0x10).u16(SERVER_CHANNEL).bytes(body);
    out.0
}

#[must_use]
pub fn share_data(pdu_type2: u8, data: &[u8]) -> Vec<u8> {
    let mut body = Out::default();
    body.u32(SHARE_ID).u8(0).u8(1).u16((data.len() + 4) as u16).u8(pdu_type2).u8(0).u16(0).bytes(data);
    share_control(PDUTYPE_DATA, &body.0)
}

/// A share control PDU from the client: `(pduType, body after the header)`.
#[must_use]
pub fn parse_share_control(data: &[u8]) -> Option<(u16, &[u8])> {
    let mut r = Le::new(data);
    let total = usize::from(r.u16()?);
    if total == 0x8000 {
        // Flow control PDU.
        return Some((0, &[]));
    }
    let kind = r.u16()? & 0xF;
    r.u16()?;
    let end = total.checked_sub(6)?.min(r.data.len());
    Some((kind, &r.data[..end]))
}

/// A data PDU body: `(pduType2, data)`.
#[must_use]
pub fn parse_share_data(body: &[u8]) -> Option<(u8, &[u8])> {
    let mut r = Le::new(body);
    r.u32()?;
    r.u8()?;
    r.u8()?;
    r.u16()?;
    let kind = r.u8()?;
    let compressed = r.u8()?;
    r.u16()?;
    if compressed & 0x20 != 0 {
        // PACKET_COMPRESSED: we never offer bulk compression.
        return None;
    }
    Some((kind, r.data))
}

/// Demand Active with our capability sets.
#[must_use]
pub fn demand_active(width: u16, height: u16) -> Vec<u8> {
    let mut caps = Out::default();
    let mut count = 0u16;
    let mut cap = |kind: u16, body: &[u8]| {
        caps.u16(kind).u16((body.len() + 4) as u16).bytes(body);
        count += 1;
    };
    // General: Windows NT, fast-path output, long credentials, no bitmap
    // compression header, refresh rect and suppress output.
    let mut general = Out::default();
    general.u16(1).u16(3).u16(0x200).u16(0).u16(0).u16(0x0001 | 0x0004 | 0x0400).u16(0).u16(0).u16(0).u8(1).u8(1);
    cap(1, &general.0);
    // Bitmap: 32 bpp, our size, resize allowed, compression.
    let mut bitmap = Out::default();
    bitmap.u16(32).u16(1).u16(1).u16(1).u16(width).u16(height).u16(0).u16(1).u16(1).u8(0).u8(0x08).u16(1).u16(0);
    cap(2, &bitmap.0);
    // Order: no drawing orders, only bitmaps.
    let mut order = Out::default();
    order.zeros(16).u32(0).u16(1).u16(20).u16(0).u16(1).u16(0).u16(0x0022).zeros(32).u16(0).u16(0).u32(0).u32(0).u16(0).u16(0).u16(0).u16(0);
    cap(3, &order.0);
    // Pointer: color pointers, 25 cached.
    let mut pointer = Out::default();
    pointer.u16(1).u16(25).u16(25);
    cap(8, &pointer.0);
    // Input: scancodes, extended mouse, fast-path, unicode, horizontal wheel.
    let mut input = Out::default();
    input.u16(0x0001 | 0x0004 | 0x0008 | 0x0010 | 0x0020 | 0x0100).u16(0).u32(0x409).u32(4).u32(0).u32(12).zeros(64);
    cap(13, &input.0);
    // Virtual channel: no compression, chunks of 1600.
    let mut vc = Out::default();
    vc.u32(0).u32(1600);
    cap(20, &vc.0);
    // Share.
    let mut share = Out::default();
    share.u16(SERVER_CHANNEL).u16(0);
    cap(9, &share.0);
    // Font.
    let mut font = Out::default();
    font.u16(1).u16(0);
    cap(14, &font.0);
    // Multifragment update: big fast-path updates may come in fragments.
    let mut multi = Out::default();
    multi.u32(4 * 1024 * 1024);
    cap(26, &multi.0);
    // Large pointer (up to 96x96).
    let mut large = Out::default();
    large.u16(1);
    cap(27, &large.0);
    let caps = caps.0;

    let mut body = Out::default();
    body.u32(SHARE_ID).u16(4).u16((caps.len() + 4) as u16).bytes(b"RDP\0").u16(count).u16(0).bytes(&caps).u32(0);
    share_control(PDUTYPE_DEMANDACTIVE, &body.0)
}

/// Deactivate All (MS-RDPBCGR 2.2.3.1): the start of a
/// deactivation-reactivation sequence (a new desktop size follows in a new
/// Demand Active).
#[must_use]
pub fn deactivate_all() -> Vec<u8> {
    let mut body = Out::default();
    body.u32(SHARE_ID).u16(1).u8(0);
    share_control(PDUTYPE_DEACTIVATEALL, &body.0)
}

/// What the client's Confirm Active says (the parts we use).
#[derive(Debug, Default, Clone, Copy)]
pub struct ClientCaps {
    pub bpp: u16,
    pub fastpath_output: bool,
    pub multifragment: u32,
    pub large_pointer: bool,
    pub color_pointer_cache: u16,
    pub width: u16,
    pub height: u16,
}

#[must_use]
pub fn parse_confirm_active(body: &[u8]) -> Option<ClientCaps> {
    let mut r = Le::new(body);
    r.u32()?;
    r.u16()?;
    let source_len = usize::from(r.u16()?);
    r.u16()?;
    r.skip(source_len)?;
    let count = r.u16()?;
    r.u16()?;
    let mut caps = ClientCaps::default();
    for _ in 0..count {
        let kind = r.u16()?;
        let len = usize::from(r.u16()?);
        let data = r.take(len.checked_sub(4)?)?;
        let mut c = Le::new(data);
        match kind {
            1 => {
                c.skip(10);
                caps.fastpath_output = c.u16().is_some_and(|f| f & 1 != 0);
            }
            2 => {
                caps.bpp = c.u16().unwrap_or(0);
                c.skip(6);
                caps.width = c.u16().unwrap_or(0);
                caps.height = c.u16().unwrap_or(0);
            }
            8 => {
                c.u16();
                caps.color_pointer_cache = c.u16().unwrap_or(0);
            }
            26 => caps.multifragment = c.u32().unwrap_or(0),
            27 => caps.large_pointer = c.u16().is_some_and(|f| f & 1 != 0),
            _ => {}
        }
    }
    Some(caps)
}

#[must_use]
pub fn synchronize() -> Vec<u8> {
    let mut d = Out::default();
    d.u16(1).u16(SERVER_CHANNEL);
    share_data(PDUTYPE2_SYNCHRONIZE, &d.0)
}

#[must_use]
pub fn control(action: u16, user: u16) -> Vec<u8> {
    let mut d = Out::default();
    let (grant, control) = if action == 2 { (user, u32::from(SERVER_CHANNEL)) } else { (0, 0) };
    d.u16(action).u16(grant).u32(control);
    share_data(PDUTYPE2_CONTROL, &d.0)
}

#[must_use]
pub fn font_map() -> Vec<u8> {
    let mut d = Out::default();
    d.u16(0).u16(0).u16(3).u16(4);
    share_data(PDUTYPE2_FONTMAP, &d.0)
}

#[must_use]
pub fn set_error_info(code: u32) -> Vec<u8> {
    let mut d = Out::default();
    d.u32(code);
    share_data(PDUTYPE2_SET_ERROR_INFO, &d.0)
}

// ---------------------------------------------------------------------------
// Fast-path output
// ---------------------------------------------------------------------------

pub const FP_BITMAP: u8 = 0x1;
pub const FP_PTR_NULL: u8 = 0x5;
pub const FP_PTR_DEFAULT: u8 = 0x6;
pub const FP_PTR_POSITION: u8 = 0x8;
pub const FP_PTR_CACHED: u8 = 0xA;
pub const FP_PTR_NEW: u8 = 0xB;
pub const FP_PTR_LARGE: u8 = 0xC;

/// Largest fast-path PDU. The length field holds 15 bits, but mstsc
/// (Windows 11, 03.12) drops the connection (reason 4612) on output PDUs
/// over 16 KiB - 1 — the limit FreeRDP keeps too (FASTPATH_MAX_PACKET_SIZE).
/// Gradient-like pictures packed small enough never showed it; a real
/// desktop did, a black window and a disconnect right after logon.
pub const FP_MAX: usize = 0x3FFF;

/// One fast-path output PDU with one update (no fragmentation; the update
/// must fit [`FP_MAX`]).
#[must_use]
pub fn fastpath_update(code: u8, data: &[u8]) -> Vec<u8> {
    let total = 3 + 3 + data.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&[0, 0x80 | (total >> 8) as u8, total as u8]);
    out.push(code & 0x0F);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// A fast-path update split into fragments (FIRST/NEXT/LAST) when it does
/// not fit one PDU; needs the client's multifragment size to be large enough.
#[must_use]
pub fn fastpath_fragmented(code: u8, data: &[u8]) -> Vec<Vec<u8>> {
    const PIECE: usize = FP_MAX - 16;
    if data.len() <= PIECE {
        return vec![fastpath_update(code, data)];
    }
    let pieces: Vec<&[u8]> = data.chunks(PIECE).collect();
    let last = pieces.len() - 1;
    pieces
        .iter()
        .enumerate()
        .map(|(i, piece)| {
            let frag = if i == 0 { 2 } else if i == last { 1 } else { 3 };
            let total = 6 + piece.len();
            let mut out = Vec::with_capacity(total);
            out.extend_from_slice(&[0, 0x80 | (total >> 8) as u8, total as u8, (code & 0x0F) | (frag << 4)]);
            out.extend_from_slice(&(piece.len() as u16).to_le_bytes());
            out.extend_from_slice(piece);
            out
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// One input event, fast-path or slow-path alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Set-1 scancode; `extended` — the E0 prefix.
    Key { code: u8, extended: bool, released: bool },
    Unicode { code: u16, released: bool },
    /// `flags` — PTRFLAGS_* of TS_POINTER_EVENT.
    Mouse { flags: u16, x: u16, y: u16 },
    /// PTRXFLAGS_* (buttons 4 and 5).
    MouseX { flags: u16, x: u16, y: u16 },
    /// Lock keys state (bit 0 Scroll, 1 Num, 2 Caps, 3 Kana).
    Sync { toggles: u32 },
}

/// Fast-path input PDU → events.
#[must_use]
pub fn parse_fastpath_input(frame: &[u8]) -> Vec<Input> {
    let mut events = Vec::new();
    let Some(&header) = frame.first() else { return events };
    let skip = if frame.get(1).is_some_and(|b| b & 0x80 != 0) { 3 } else { 2 };
    let mut r = Le::new(frame.get(skip..).unwrap_or(&[]));
    let mut count = usize::from((header >> 2) & 0x0F);
    if count == 0 {
        count = usize::from(r.u8().unwrap_or(0));
    }
    for _ in 0..count {
        let Some(event) = r.u8() else { break };
        let flags = event & 0x1F;
        match event >> 5 {
            0 => {
                let Some(code) = r.u8() else { break };
                events.push(Input::Key { code, extended: flags & 0x02 != 0, released: flags & 0x01 != 0 });
            }
            1 | 2 => {
                let (Some(f), Some(x), Some(y)) = (r.u16(), r.u16(), r.u16()) else { break };
                events.push(if event >> 5 == 1 { Input::Mouse { flags: f, x, y } } else { Input::MouseX { flags: f, x, y } });
            }
            3 => events.push(Input::Sync { toggles: u32::from(flags) }),
            4 => {
                let Some(code) = r.u16() else { break };
                events.push(Input::Unicode { code, released: flags & 0x01 != 0 });
            }
            5 => {
                // Relative mouse: not offered, skip.
                if r.skip(6).is_none() {
                    break;
                }
            }
            6 => {
                if r.skip(4).is_none() {
                    break;
                }
            }
            _ => break,
        }
    }
    events
}

/// Slow-path Input PDU data → events.
#[must_use]
pub fn parse_slowpath_input(data: &[u8]) -> Vec<Input> {
    let mut events = Vec::new();
    let mut r = Le::new(data);
    let count = r.u16().unwrap_or(0);
    r.u16();
    for _ in 0..count {
        let (Some(_time), Some(kind)) = (r.u32(), r.u16()) else { break };
        let (Some(a), Some(b), Some(c)) = (r.u16(), r.u16(), r.u16()) else { break };
        match kind {
            0 => events.push(Input::Sync { toggles: u32::from(b) | (u32::from(c) << 16) }),
            4 => events.push(Input::Key { code: b as u8, extended: a & 0x0100 != 0, released: a & 0x8000 != 0 }),
            5 => events.push(Input::Unicode { code: b, released: a & 0x8000 != 0 }),
            0x8001 => events.push(Input::Mouse { flags: a, x: b, y: c }),
            0x8002 => events.push(Input::MouseX { flags: a, x: b, y: c }),
            _ => {}
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    /// mstsc asks for four static channels (rdpdr, rdpsnd, cliprdr,
    /// drdynvc): the user channel must be none of their ids, or the client
    /// joins the same id twice and starts over until it times out (0x904).
    #[test]
    fn user_channel_is_not_a_virtual_channel() {
        for count in 0..=31usize {
            let client = ClientData { channels: (0..count).map(|i| format!("ch{i}")).collect(), ..ClientData::default() };
            let response = connect_response(&client, PROTOCOL_HYBRID_EX);
            // SC_NET: header 0x0C03, length, MCSChannelId (I/O), count, ids.
            let at = response.windows(2).position(|w| w == [0x03, 0x0C]).unwrap();
            let mut r = Le::new(&response[at + 4..]);
            assert_eq!(r.u16(), Some(IO_CHANNEL));
            assert_eq!(r.u16(), Some(count as u16));
            let ids: Vec<u16> = (0..count).map(|_| r.u16().unwrap()).collect();
            let user = user_channel(count);
            assert!(user != IO_CHANNEL && user != SERVER_CHANNEL && !ids.contains(&user), "{count} channels: user {user} in {ids:?}");
            // Attach User Confirm carries it (initiator = user - 1001).
            let confirm = attach_user_confirm(user);
            assert_eq!(&confirm[7..], &[0x2E, 0x00, ((user - 1001) >> 8) as u8, (user - 1001) as u8]);
        }
    }
}
