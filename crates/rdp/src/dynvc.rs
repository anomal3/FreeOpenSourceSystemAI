//! Dynamic virtual channels (MS-RDPEDYC) over the static channel `drdynvc`,
//! and the one dynamic channel the server opens: Display Control
//! (MS-RDPEDISP, `Microsoft::Windows::RDS::DisplayControl`, 11.12).
//!
//! With Display Control `mstsc` («Параметры дисплея» → resizing the window,
//! or a full-screen window on another monitor) and FreeRDP
//! (`/dynamic-resolution`) send a new monitor layout whenever their window
//! changes size; the server answers with a deactivation-reactivation
//! sequence at the new size (Deactivate All, Demand Active).
//!
//! Only what that needs: the capability exchange (version 1, no priority
//! charges), create, data (and data-first from the client), close.

use alloc::vec::Vec;

use crate::pdu::{Le, Out};

/// Name of the Display Control channel.
pub const DISPLAY_CONTROL: &str = "Microsoft::Windows::RDS::DisplayControl";

const CMD_CREATE: u8 = 0x01;
const CMD_DATA_FIRST: u8 = 0x02;
const CMD_DATA: u8 = 0x03;
const CMD_CLOSE: u8 = 0x04;
const CMD_CAPS: u8 = 0x05;

/// A message of the `drdynvc` channel from the client.
#[derive(Debug, PartialEq, Eq)]
pub enum Pdu<'a> {
    /// Capabilities Response.
    Caps { version: u16 },
    /// Create Response: `status` < 0 — refused (NTSTATUS).
    Created { id: u32, status: i32 },
    /// The first piece of a message of `total` bytes.
    DataFirst { id: u32, total: u32, data: &'a [u8] },
    Data { id: u32, data: &'a [u8] },
    Close { id: u32 },
    Other(u8),
}

fn id_size(cb: u8) -> usize {
    match cb {
        0 => 1,
        1 => 2,
        _ => 4,
    }
}

fn read_var(r: &mut Le<'_>, size: usize) -> Option<u32> {
    Some(match size {
        1 => u32::from(r.u8()?),
        2 => u32::from(r.u16()?),
        _ => r.u32()?,
    })
}

/// Parse a whole `drdynvc` message (the static channel chunks put together).
#[must_use]
pub fn parse(message: &[u8]) -> Option<Pdu<'_>> {
    let mut r = Le::new(message);
    let header = r.u8()?;
    let cmd = header >> 4;
    let sp = (header >> 2) & 3;
    let cb = header & 3;
    Some(match cmd {
        CMD_CAPS => {
            r.u8()?;
            Pdu::Caps { version: r.u16()? }
        }
        CMD_CREATE => {
            let id = read_var(&mut r, id_size(cb))?;
            Pdu::Created { id, status: r.u32()? as i32 }
        }
        CMD_DATA_FIRST => {
            let id = read_var(&mut r, id_size(cb))?;
            let total = read_var(&mut r, id_size(sp))?;
            Pdu::DataFirst { id, total, data: r.data }
        }
        CMD_DATA => {
            let id = read_var(&mut r, id_size(cb))?;
            Pdu::Data { id, data: r.data }
        }
        CMD_CLOSE => Pdu::Close { id: read_var(&mut r, id_size(cb))? },
        other => Pdu::Other(other),
    })
}

fn header(out: &mut Out, cmd: u8, id: u32) {
    if id <= 0xFF {
        out.u8(cmd << 4).u8(id as u8);
    } else if id <= 0xFFFF {
        out.u8((cmd << 4) | 1).u16(id as u16);
    } else {
        out.u8((cmd << 4) | 2).u32(id);
    }
}

/// Capabilities Request, version 1.
#[must_use]
pub fn caps_request() -> Vec<u8> {
    vec![CMD_CAPS << 4, 0, 1, 0]
}

/// Create Request for channel `id` named `name`.
#[must_use]
pub fn create_request(id: u32, name: &str) -> Vec<u8> {
    let mut out = Out::default();
    header(&mut out, CMD_CREATE, id);
    out.bytes(name.as_bytes()).u8(0);
    out.0
}

/// One Data PDU on channel `id` (our messages are a few dozen bytes; the
/// static channel splits nothing below 1600).
#[must_use]
pub fn data(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Out::default();
    header(&mut out, CMD_DATA, id);
    out.bytes(payload);
    out.0
}

/// Largest DVC PDU (MS-RDPEDYC 2.2.3: one static channel chunk).
pub const MAX_PDU: usize = 1600;

/// A message of any size on channel `id` (12.12, the graphics pipeline):
/// one Data PDU when it fits [`MAX_PDU`], else Data First (with the total
/// length) and Data PDUs, each at most [`MAX_PDU`] bytes.
#[must_use]
pub fn data_pdus(id: u32, payload: &[u8]) -> Vec<Vec<u8>> {
    let id_len = if id <= 0xFF { 1 } else if id <= 0xFFFF { 2 } else { 4 };
    if 1 + id_len + payload.len() <= MAX_PDU {
        return vec![data(id, payload)];
    }
    let mut out = Vec::new();
    let first_room = MAX_PDU - 1 - id_len - 4;
    let mut first = Out::default();
    // Sp = 2: the total length in four bytes.
    header(&mut first, CMD_DATA_FIRST, id);
    first.0[0] |= 2 << 2;
    first.u32(payload.len() as u32).bytes(&payload[..first_room]);
    out.push(first.0);
    for piece in payload[first_room..].chunks(MAX_PDU - 1 - id_len) {
        out.push(data(id, piece));
    }
    out
}

/// Close Request of channel `id`.
#[must_use]
pub fn close(id: u32) -> Vec<u8> {
    let mut out = Out::default();
    header(&mut out, CMD_CLOSE, id);
    out.0
}

// ---------------------------------------------------------------------------
// Display Control (MS-RDPEDISP)
// ---------------------------------------------------------------------------

const DISP_MONITOR_LAYOUT: u32 = 0x02;
const DISP_CAPS: u32 = 0x05;
/// DISPLAYCONTROL_MONITOR_LAYOUT size.
const LAYOUT_SIZE: u32 = 40;

/// One monitor of a layout: place on the client's desktop, size, primary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// DISPLAYCONTROL_CAPS_PDU: how many monitors and how big an area the
/// server takes (`max_area` = MaxMonitorAreaFactorA × B points per monitor).
#[must_use]
pub fn disp_caps(max_monitors: u32, factor_a: u32, factor_b: u32) -> Vec<u8> {
    let mut out = Out::default();
    out.u32(DISP_CAPS).u32(20).u32(max_monitors).u32(factor_a).u32(factor_b);
    out.0
}

/// DISPLAYCONTROL_MONITOR_LAYOUT_PDU from the client.
#[must_use]
pub fn parse_monitor_layout(data: &[u8]) -> Option<Vec<Monitor>> {
    let mut r = Le::new(data);
    if r.u32()? != DISP_MONITOR_LAYOUT {
        return None;
    }
    r.u32()?;
    let size = r.u32()?;
    if size < LAYOUT_SIZE {
        return None;
    }
    let count = r.u32()?;
    if count == 0 || count > 16 {
        return None;
    }
    let mut out = Vec::new();
    for _ in 0..count {
        let item = r.take(size as usize)?;
        let mut m = Le::new(item);
        let flags = m.u32()?;
        let left = m.u32()? as i32;
        let top = m.u32()? as i32;
        let width = m.u32()?;
        let height = m.u32()?;
        out.push(Monitor { left, top, width, height, primary: flags & 1 != 0 });
    }
    Some(out)
}

/// DISPLAYCONTROL_MONITOR_LAYOUT_PDU as a client sends it (tests, and a
/// client of ours one day).
#[must_use]
pub fn monitor_layout(monitors: &[Monitor]) -> Vec<u8> {
    let mut out = Out::default();
    out.u32(DISP_MONITOR_LAYOUT).u32(16 + LAYOUT_SIZE * monitors.len() as u32).u32(LAYOUT_SIZE).u32(monitors.len() as u32);
    for m in monitors {
        out.u32(u32::from(m.primary)).u32(m.left as u32).u32(m.top as u32).u32(m.width).u32(m.height);
        out.u32(0).u32(0).u32(0).u32(100).u32(100);
    }
    out.0
}

/// A client's monitors as the session desktop: places moved so the
/// top-left of all is 0,0, the primary first, and the size of all
/// (the bounding box). `None` — nothing usable.
#[must_use]
pub fn desktop_of(monitors: &[Monitor]) -> Option<(Vec<Monitor>, u32, u32)> {
    let monitors: Vec<Monitor> = monitors.iter().copied().filter(|m| m.width > 0 && m.height > 0).collect();
    let left = monitors.iter().map(|m| m.left).min()?;
    let top = monitors.iter().map(|m| m.top).min()?;
    let mut out: Vec<Monitor> = monitors.iter().map(|m| Monitor { left: m.left - left, top: m.top - top, ..*m }).collect();
    // The primary first (the first one when none is marked).
    let primary = out.iter().position(|m| m.primary).unwrap_or(0);
    out.swap(0, primary);
    for (i, m) in out.iter_mut().enumerate() {
        m.primary = i == 0;
    }
    let width = out.iter().map(|m| m.left as u32 + m.width).max()?;
    let height = out.iter().map(|m| m.top as u32 + m.height).max()?;
    Some((out, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_round_trip() {
        let monitors = [
            Monitor { left: 0, top: 0, width: 2560, height: 1440, primary: false },
            Monitor { left: -1920, top: 200, width: 1920, height: 1080, primary: true },
        ];
        let parsed = parse_monitor_layout(&monitor_layout(&monitors)).unwrap();
        assert_eq!(parsed, monitors);
        let (desk, w, h) = desktop_of(&parsed).unwrap();
        assert_eq!((w, h), (1920 + 2560, 1440));
        assert_eq!(desk[0], Monitor { left: 0, top: 200, width: 1920, height: 1080, primary: true });
        assert_eq!(desk[1], Monitor { left: 1920, top: 0, width: 2560, height: 1440, primary: false });
    }

    #[test]
    fn dynvc_messages() {
        assert_eq!(parse(&[0x50, 0, 1, 0]), Some(Pdu::Caps { version: 1 }));
        assert_eq!(parse(&[0x10, 3, 0, 0, 0, 0]), Some(Pdu::Created { id: 3, status: 0 }));
        assert_eq!(parse(&[0x30, 3, 9, 8]), Some(Pdu::Data { id: 3, data: &[9, 8] }));
        assert_eq!(parse(&[0x24, 3, 0x10, 0x00, 7]), Some(Pdu::DataFirst { id: 3, total: 16, data: &[7] }));
        assert_eq!(parse(&[0x40, 3]), Some(Pdu::Close { id: 3 }));
        let big: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        let pdus = data_pdus(2, &big);
        assert!(pdus.iter().all(|p| p.len() <= MAX_PDU));
        let Some(Pdu::DataFirst { id: 2, total: 5000, data: first }) = parse(&pdus[0]) else { panic!() };
        let mut joined = first.to_vec();
        for p in &pdus[1..] {
            let Some(Pdu::Data { id: 2, data }) = parse(p) else { panic!() };
            joined.extend_from_slice(data);
        }
        assert_eq!(joined, big);
        let create = create_request(1, DISPLAY_CONTROL);
        assert_eq!(create[0], 0x10);
        assert_eq!(create[1], 1);
        assert_eq!(*create.last().unwrap(), 0);
    }
}
