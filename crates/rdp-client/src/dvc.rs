//! The client side of dynamic virtual channels (MS-RDPEDYC) over the static
//! channel `drdynvc` (13.12): the server asks for capabilities and opens
//! channels by name; the client answers, puts long messages back together
//! (Data First + Data) and splits its own.
//!
//! The client takes only the graphics pipeline (`gfx`); every other channel
//! a server offers (Display Control, input, telemetry, audio over DVC) is
//! refused, and the server falls back to the static channels for those.

use alloc::string::String;
use alloc::vec::Vec;

const CMD_CREATE: u8 = 0x01;
const CMD_DATA_FIRST: u8 = 0x02;
const CMD_DATA: u8 = 0x03;
const CMD_CLOSE: u8 = 0x04;
const CMD_CAPS: u8 = 0x05;

/// Create Response `creationStatus`: refused (STATUS_NOT_FOUND).
pub const REFUSED: u32 = 0xC000_0225;

/// A message of the server on `drdynvc`.
#[derive(Debug, PartialEq, Eq)]
pub enum ServerPdu<'a> {
    Caps { version: u16 },
    Create { id: u32, name: String },
    DataFirst { id: u32, total: u32, data: &'a [u8] },
    Data { id: u32, data: &'a [u8] },
    Close { id: u32 },
    /// Compressed data (version 3) or something else we did not ask for.
    Other(u8),
}

fn var(data: &[u8], at: &mut usize, cb: u8) -> Option<u32> {
    let n = match cb {
        0 => 1,
        1 => 2,
        _ => 4,
    };
    let b = data.get(*at..*at + n)?;
    *at += n;
    Some(match n {
        1 => u32::from(b[0]),
        2 => u32::from(u16::from_le_bytes([b[0], b[1]])),
        _ => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
    })
}

/// One whole `drdynvc` message of the server.
#[must_use]
pub fn parse(message: &[u8]) -> Option<ServerPdu<'_>> {
    let header = *message.first()?;
    let cmd = header >> 4;
    let sp = (header >> 2) & 3;
    let cb = header & 3;
    let mut at = 1;
    Some(match cmd {
        CMD_CAPS => ServerPdu::Caps { version: u16::from_le_bytes([*message.get(2)?, *message.get(3)?]) },
        CMD_CREATE => {
            let id = var(message, &mut at, cb)?;
            let rest = &message[at..];
            let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
            ServerPdu::Create { id, name: String::from_utf8_lossy(&rest[..end]).into_owned() }
        }
        CMD_DATA_FIRST => {
            let id = var(message, &mut at, cb)?;
            let total = var(message, &mut at, sp)?;
            ServerPdu::DataFirst { id, total, data: &message[at..] }
        }
        CMD_DATA => {
            let id = var(message, &mut at, cb)?;
            ServerPdu::Data { id, data: &message[at..] }
        }
        CMD_CLOSE => ServerPdu::Close { id: var(message, &mut at, cb)? },
        other => ServerPdu::Other(other),
    })
}

fn header(out: &mut Vec<u8>, cmd: u8, id: u32) {
    if id <= 0xFF {
        out.push(cmd << 4);
        out.push(id as u8);
    } else if id <= 0xFFFF {
        out.push((cmd << 4) | 1);
        out.extend_from_slice(&(id as u16).to_le_bytes());
    } else {
        out.push((cmd << 4) | 2);
        out.extend_from_slice(&id.to_le_bytes());
    }
}

/// Capabilities Response.
#[must_use]
pub fn caps_response(version: u16) -> Vec<u8> {
    let mut out = alloc::vec![CMD_CAPS << 4, 0];
    out.extend_from_slice(&version.to_le_bytes());
    out
}

/// Create Response: `status` 0 — open, [`REFUSED`] — not here.
#[must_use]
pub fn create_response(id: u32, status: u32) -> Vec<u8> {
    let mut out = Vec::new();
    header(&mut out, CMD_CREATE, id);
    out.extend_from_slice(&status.to_le_bytes());
    out
}

/// Close of channel `id`.
#[must_use]
pub fn close(id: u32) -> Vec<u8> {
    let mut out = Vec::new();
    header(&mut out, CMD_CLOSE, id);
    out
}

/// A message of any size as Data (or Data First + Data) PDUs: the format is
/// the same both ways, so the server's splitter does it.
#[must_use]
pub fn data_pdus(id: u32, payload: &[u8]) -> Vec<Vec<u8>> {
    rdp::dynvc::data_pdus(id, payload)
}

/// Putting Data First + Data back together for one channel.
#[derive(Default)]
pub struct Reassembly {
    buffer: Vec<u8>,
    total: usize,
    active: bool,
}

impl Reassembly {
    /// The first piece; `Some` when it is already the whole message.
    pub fn first(&mut self, total: u32, data: &[u8]) -> Option<Vec<u8>> {
        let total = total as usize;
        if data.len() >= total {
            self.active = false;
            return Some(data[..total].to_vec());
        }
        self.buffer.clear();
        self.buffer.reserve(total.min(32 * 1024 * 1024));
        self.buffer.extend_from_slice(data);
        self.total = total;
        self.active = true;
        None
    }

    /// A Data PDU: the next piece, or a whole message by itself.
    pub fn more(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        if !self.active {
            return Some(data.to_vec());
        }
        self.buffer.extend_from_slice(data);
        if self.buffer.len() >= self.total {
            self.active = false;
            let mut whole = core::mem::take(&mut self.buffer);
            whole.truncate(self.total);
            return Some(whole);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_pdus_parse() {
        assert_eq!(parse(&[0x50, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0]), Some(ServerPdu::Caps { version: 3 }));
        let create = rdp::dynvc::create_request(7, rdp::gfx::CHANNEL);
        assert_eq!(parse(&create), Some(ServerPdu::Create { id: 7, name: String::from(rdp::gfx::CHANNEL) }));
        let big: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        let pieces = data_pdus(300, &big);
        let mut r = Reassembly::default();
        let mut whole = None;
        for p in &pieces {
            match parse(p).unwrap() {
                ServerPdu::DataFirst { id: 300, total, data } => whole = r.first(total, data),
                ServerPdu::Data { id: 300, data } => whole = r.more(data),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(whole.unwrap(), big);
        assert_eq!(create_response(7, REFUSED), [0x10, 7, 0x25, 0x02, 0x00, 0xC0]);
    }
}
