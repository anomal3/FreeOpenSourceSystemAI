//! The graphics pipeline (MS-RDPEGFX, 12.12): the dynamic channel
//! `Microsoft::Windows::RDS::Graphics` the server draws through instead of
//! bitmap updates — what `mstsc` and FreeRDP use with every modern Windows.
//!
//! One surface the size of the session is mapped onto the client's output;
//! every frame is Start Frame, Wire To Surface 1 (RemoteFX tiles, or planar
//! for lossless pieces), End Frame; the client answers each with a Frame
//! Acknowledge — the server keeps few frames in flight, so a slow link
//! drops frames (the next one carries all the changes) instead of piling up
//! seconds of delay.
//!
//! Server-to-client PDUs travel in RDP_SEGMENTED_DATA (MS-RDPEGFX 2.2.5)
//! with the RDP 8.0 bulk header saying «not compressed»; client-to-server
//! ones come plain.

use alloc::vec::Vec;

use crate::pdu::{Le, Out};

/// Name of the dynamic channel.
pub const CHANNEL: &str = "Microsoft::Windows::RDS::Graphics";

/// `earlyCapabilityFlags` of Client Core Data: RNS_UD_CS_SUPPORT_DYNVC_GFX_PROTOCOL.
pub const EARLY_SUPPORT_GFX: u16 = 0x0100;

pub const CMD_WIRE_TO_SURFACE_1: u16 = 0x0001;
pub const CMD_WIRE_TO_SURFACE_2: u16 = 0x0002;
pub const CMD_SOLID_FILL: u16 = 0x0004;
pub const CMD_CREATE_SURFACE: u16 = 0x0009;
pub const CMD_DELETE_SURFACE: u16 = 0x000A;
pub const CMD_START_FRAME: u16 = 0x000B;
pub const CMD_END_FRAME: u16 = 0x000C;
pub const CMD_FRAME_ACKNOWLEDGE: u16 = 0x000D;
pub const CMD_RESET_GRAPHICS: u16 = 0x000E;
pub const CMD_MAP_SURFACE_TO_OUTPUT: u16 = 0x000F;
pub const CMD_CACHE_IMPORT_OFFER: u16 = 0x0010;
pub const CMD_CACHE_IMPORT_REPLY: u16 = 0x0011;
pub const CMD_CAPS_ADVERTISE: u16 = 0x0012;
pub const CMD_CAPS_CONFIRM: u16 = 0x0013;
pub const CMD_QOE_FRAME_ACKNOWLEDGE: u16 = 0x0016;

pub const CODEC_UNCOMPRESSED: u16 = 0x0000;
/// RemoteFX (MS-RDPRFX).
pub const CODEC_CAVIDEO: u16 = 0x0003;
/// RemoteFX Progressive (Wire To Surface 2).
pub const CODEC_CAPROGRESSIVE: u16 = 0x0009;
pub const CODEC_PLANAR: u16 = 0x000A;
pub const CODEC_AVC420: u16 = 0x000B;

/// PIXEL_FORMAT_XRGB_8888.
pub const XRGB: u8 = 0x20;

/// Frame Acknowledge `queueDepth`: the client stops acknowledging.
pub const SUSPEND_FRAME_ACKNOWLEDGEMENT: u32 = 0xFFFF_FFFF;

/// Capability versions, oldest first.
pub const VERSIONS: [(u32, &str); 11] = [
    (0x0008_0004, "8.0"),
    (0x0008_0105, "8.1"),
    (0x000A_0002, "10.0"),
    (0x000A_0100, "10.1"),
    (0x000A_0200, "10.2"),
    (0x000A_0301, "10.3"),
    (0x000A_0400, "10.4"),
    (0x000A_0502, "10.5"),
    (0x000A_0600, "10.6"),
    (0x000A_0601, "10.6e"),
    (0x000A_0701, "10.7"),
];

/// Capability flags.
pub const CAPS_THINCLIENT: u32 = 0x01;
pub const CAPS_SMALL_CACHE: u32 = 0x02;
pub const CAPS_AVC420_ENABLED: u32 = 0x10;
pub const CAPS_AVC_DISABLED: u32 = 0x20;

/// One capability set of the client: version, flags and its raw data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapSet {
    pub version: u32,
    pub data: Vec<u8>,
}

impl CapSet {
    #[must_use]
    pub fn flags(&self) -> u32 {
        self.data.get(..4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    #[must_use]
    pub fn name(&self) -> &'static str {
        VERSIONS.iter().find(|(v, _)| *v == self.version).map_or("?", |(_, n)| n)
    }
    /// The client takes H.264 (AVC420) at this version.
    #[must_use]
    pub fn avc(&self) -> bool {
        match self.version {
            0x0008_0004 => false,
            0x0008_0105 => self.flags() & CAPS_AVC420_ENABLED != 0,
            _ => self.flags() & CAPS_AVC_DISABLED == 0,
        }
    }
}

/// A PDU of the client.
#[derive(Debug, PartialEq, Eq)]
pub enum ClientPdu {
    CapsAdvertise(Vec<CapSet>),
    FrameAcknowledge { queue_depth: u32, frame_id: u32, decoded: u32 },
    CacheImportOffer { entries: u16 },
    QoeFrameAcknowledge,
    Other(u16),
}

/// Every PDU of one channel message (several may come together).
#[must_use]
pub fn parse_client(data: &[u8]) -> Vec<ClientPdu> {
    let mut out = Vec::new();
    let mut rest = data;
    while rest.len() >= 8 {
        let mut r = Le::new(rest);
        let (Some(cmd), Some(_flags), Some(len)) = (r.u16(), r.u16(), r.u32()) else { break };
        let len = len as usize;
        if len < 8 || len > rest.len() {
            break;
        }
        let mut body = Le::new(&rest[8..len]);
        out.push(match cmd {
            CMD_CAPS_ADVERTISE => {
                let count = body.u16().unwrap_or(0);
                let mut sets = Vec::new();
                for _ in 0..count {
                    let (Some(version), Some(size)) = (body.u32(), body.u32()) else { break };
                    let Some(data) = body.take(size as usize) else { break };
                    sets.push(CapSet { version, data: data.to_vec() });
                }
                ClientPdu::CapsAdvertise(sets)
            }
            CMD_FRAME_ACKNOWLEDGE => ClientPdu::FrameAcknowledge {
                queue_depth: body.u32().unwrap_or(0),
                frame_id: body.u32().unwrap_or(0),
                decoded: body.u32().unwrap_or(0),
            },
            CMD_CACHE_IMPORT_OFFER => ClientPdu::CacheImportOffer { entries: body.u16().unwrap_or(0) },
            CMD_QOE_FRAME_ACKNOWLEDGE => ClientPdu::QoeFrameAcknowledge,
            other => ClientPdu::Other(other),
        });
        rest = &rest[len..];
    }
    out
}

/// The newest version both know.
#[must_use]
pub fn choose(sets: &[CapSet]) -> Option<&CapSet> {
    sets.iter().filter(|s| VERSIONS.iter().any(|(v, _)| *v == s.version)).max_by_key(|s| s.version)
}

fn pdu(cmd: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Out::default();
    out.u16(cmd).u16(0).u32(8 + body.len() as u32).bytes(body);
    out.0
}

#[must_use]
pub fn caps_confirm(set: &CapSet) -> Vec<u8> {
    let mut b = Out::default();
    b.u32(set.version).u32(set.data.len() as u32).bytes(&set.data);
    pdu(CMD_CAPS_CONFIRM, &b.0)
}

/// RDPGFX_RESET_GRAPHICS_PDU: the desktop size and its monitors (`left,
/// top, width, height, primary`), always 340 bytes.
#[must_use]
pub fn reset_graphics(width: u32, height: u32, monitors: &[(i32, i32, u32, u32, bool)]) -> Vec<u8> {
    let monitors = &monitors[..monitors.len().min(16)];
    let mut b = Out::default();
    b.u32(width).u32(height).u32(monitors.len() as u32);
    for &(left, top, w, h, primary) in monitors {
        b.u32(left as u32).u32(top as u32).u32((left + w as i32 - 1) as u32).u32((top + h as i32 - 1) as u32).u32(u32::from(primary));
    }
    let mut out = pdu(CMD_RESET_GRAPHICS, &b.0);
    out.resize(340, 0);
    out[4..8].copy_from_slice(&340u32.to_le_bytes());
    out
}

#[must_use]
pub fn create_surface(id: u16, width: u16, height: u16) -> Vec<u8> {
    let mut b = Out::default();
    b.u16(id).u16(width).u16(height).u8(XRGB);
    pdu(CMD_CREATE_SURFACE, &b.0)
}

#[must_use]
pub fn delete_surface(id: u16) -> Vec<u8> {
    pdu(CMD_DELETE_SURFACE, &id.to_le_bytes())
}

#[must_use]
pub fn map_surface_to_output(id: u16, x: u32, y: u32) -> Vec<u8> {
    let mut b = Out::default();
    b.u16(id).u16(0).u32(x).u32(y);
    pdu(CMD_MAP_SURFACE_TO_OUTPUT, &b.0)
}

/// Start Frame; `timestamp` — milliseconds of the day, packed as the
/// specification wants (hours, minutes, seconds, milliseconds).
#[must_use]
pub fn start_frame(frame_id: u32, ms_of_day: u64) -> Vec<u8> {
    let ms = (ms_of_day % 1000) as u32;
    let s = (ms_of_day / 1000 % 60) as u32;
    let m = (ms_of_day / 60_000 % 60) as u32;
    let h = (ms_of_day / 3_600_000 % 24) as u32;
    let mut b = Out::default();
    b.u32((h << 22) | (m << 16) | (s << 10) | ms).u32(frame_id);
    pdu(CMD_START_FRAME, &b.0)
}

#[must_use]
pub fn end_frame(frame_id: u32) -> Vec<u8> {
    pdu(CMD_END_FRAME, &frame_id.to_le_bytes())
}

/// Wire To Surface 1: `dest` left, top, right, bottom (exclusive).
#[must_use]
pub fn wire_to_surface_1(surface: u16, codec: u16, dest: (u16, u16, u16, u16), data: &[u8]) -> Vec<u8> {
    let mut b = Out::default();
    b.u16(surface).u16(codec).u8(XRGB).u16(dest.0).u16(dest.1).u16(dest.2).u16(dest.3).u32(data.len() as u32).bytes(data);
    pdu(CMD_WIRE_TO_SURFACE_1, &b.0)
}

/// Wire To Surface 2 (the progressive codec): no destination — the tiles
/// say where they go; `context` — the codec context on the client.
#[must_use]
pub fn wire_to_surface_2(surface: u16, codec: u16, context: u32, data: &[u8]) -> Vec<u8> {
    let mut b = Out::default();
    b.u16(surface).u16(codec).u32(context).u8(XRGB).u32(data.len() as u32).bytes(data);
    pdu(CMD_WIRE_TO_SURFACE_2, &b.0)
}

/// Solid Fill of rectangles (left, top, right, bottom exclusive) with `rgb`.
#[must_use]
pub fn solid_fill(surface: u16, rgb: u32, rects: &[(u16, u16, u16, u16)]) -> Vec<u8> {
    let mut b = Out::default();
    b.u16(surface).u8(rgb as u8).u8((rgb >> 8) as u8).u8((rgb >> 16) as u8).u8(0xFF).u16(rects.len() as u16);
    for r in rects {
        b.u16(r.0).u16(r.1).u16(r.2).u16(r.3);
    }
    pdu(CMD_SOLID_FILL, &b.0)
}

/// Cache Import Reply: nothing imported (the server keeps no cache).
#[must_use]
pub fn cache_import_reply() -> Vec<u8> {
    pdu(CMD_CACHE_IMPORT_REPLY, &0u16.to_le_bytes())
}

/// RDP 8.0 bulk header: type RDP8, not compressed.
const BULK_RDP8: u8 = 0x04;
/// Largest segment.
const SEGMENT: usize = 65_535;

/// RDP_SEGMENTED_DATA around server PDUs (MS-RDPEGFX 2.2.5.1): one
/// segment (`0xE0`) or several (`0xE1`), each not compressed.
#[must_use]
pub fn segmented(data: &[u8]) -> Vec<u8> {
    let mut out = Out::default();
    if data.len() < SEGMENT {
        out.u8(0xE0).u8(BULK_RDP8).bytes(data);
        return out.0;
    }
    let pieces = data.chunks(SEGMENT - 1);
    out.u8(0xE1).u16(pieces.len() as u16).u32(data.len() as u32);
    for piece in pieces {
        out.u32(piece.len() as u32 + 1).u8(BULK_RDP8).bytes(piece);
    }
    out.0
}

/// Back from [`segmented`] (tests, a client of ours one day).
#[must_use]
pub fn unsegment(data: &[u8]) -> Option<Vec<u8>> {
    let mut r = Le::new(data);
    match r.u8()? {
        0xE0 => {
            if r.u8()? & 0x20 != 0 {
                return None;
            }
            Some(r.data.to_vec())
        }
        0xE1 => {
            let count = r.u16()?;
            let total = r.u32()? as usize;
            let mut out = Vec::with_capacity(total);
            for _ in 0..count {
                let size = r.u32()? as usize;
                let seg = r.take(size)?;
                if seg.first()? & 0x20 != 0 {
                    return None;
                }
                out.extend_from_slice(&seg[1..]);
            }
            (out.len() == total).then_some(out)
        }
        _ => None,
    }
}

/// Server PDUs one after another (tests): `(cmd, body)`.
#[must_use]
pub fn split_server(data: &[u8]) -> Vec<(u16, Vec<u8>)> {
    let mut out = Vec::new();
    let mut rest = data;
    while rest.len() >= 8 {
        let cmd = u16::from_le_bytes([rest[0], rest[1]]);
        let len = u32::from_le_bytes([rest[4], rest[5], rest[6], rest[7]]) as usize;
        if len < 8 || len > rest.len() {
            break;
        }
        out.push((cmd, rest[8..len].to_vec()));
        rest = &rest[len..];
    }
    out
}

/// Caps Advertise as a client sends it (tests).
#[must_use]
pub fn caps_advertise(sets: &[CapSet]) -> Vec<u8> {
    let mut b = Out::default();
    b.u16(sets.len() as u16);
    for s in sets {
        b.u32(s.version).u32(s.data.len() as u32).bytes(&s.data);
    }
    pdu(CMD_CAPS_ADVERTISE, &b.0)
}

/// Frame Acknowledge as a client sends it (tests).
#[must_use]
pub fn frame_acknowledge(queue_depth: u32, frame_id: u32, decoded: u32) -> Vec<u8> {
    let mut b = Out::default();
    b.u32(queue_depth).u32(frame_id).u32(decoded);
    pdu(CMD_FRAME_ACKNOWLEDGE, &b.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_round_trip() {
        let small = vec![7u8; 100];
        assert_eq!(unsegment(&segmented(&small)).unwrap(), small);
        let big: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let s = segmented(&big);
        assert_eq!(s[0], 0xE1);
        assert_eq!(unsegment(&s).unwrap(), big);
    }

    #[test]
    fn caps_and_reset() {
        let sets = vec![
            CapSet { version: 0x0008_0004, data: vec![0, 0, 0, 0] },
            CapSet { version: 0x000A_0701, data: vec![0x20, 0, 0, 0] },
            CapSet { version: 0x0123_0000, data: vec![] },
        ];
        let parsed = parse_client(&caps_advertise(&sets));
        let ClientPdu::CapsAdvertise(got) = &parsed[0] else { panic!() };
        let best = choose(got).unwrap();
        assert_eq!(best.name(), "10.7");
        assert!(!best.avc());
        assert_eq!(reset_graphics(1280, 720, &[(0, 0, 1280, 720, true)]).len(), 340);
        let ack = parse_client(&frame_acknowledge(0, 5, 5));
        assert_eq!(ack, vec![ClientPdu::FrameAcknowledge { queue_depth: 0, frame_id: 5, decoded: 5 }]);
    }
}
