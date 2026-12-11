//! Device redirection (MS-RDPEFS, static channel `rdpdr`) with no devices.
//!
//! Nothing is redirected, but the channel has to be there: Windows starts
//! audio redirection (`rdpsnd`) only for a client whose `rdpdr` finished its
//! handshake — announce, name, capabilities, an empty device list.

use alloc::vec::Vec;

use rdp::crypto::utf16;

use crate::pdu::{Rd, Wr};

const CORE: u16 = 0x4472;
const SERVER_ANNOUNCE: u16 = 0x496E;
const CLIENTID_CONFIRM: u16 = 0x4343;
const CLIENT_NAME: u16 = 0x4E43;
const SERVER_CAPABILITY: u16 = 0x5350;
const CLIENT_CAPABILITY: u16 = 0x4350;
const DEVICELIST_ANNOUNCE: u16 = 0x4441;
const USER_LOGGEDON: u16 = 0x554C;

/// Replies to one message of the server.
#[must_use]
pub fn on_message(data: &[u8], client_name: &str) -> Vec<Vec<u8>> {
    let mut r = Rd::new(data);
    let (Some(component), Some(packet)) = (r.u16(), r.u16()) else { return Vec::new() };
    if component != CORE {
        return Vec::new();
    }
    match packet {
        SERVER_ANNOUNCE => {
            let _major = r.u16();
            let _minor = r.u16();
            let client_id = r.u32().unwrap_or(0);
            let mut reply = Wr::default();
            reply.u16(CORE).u16(CLIENTID_CONFIRM).u16(1).u16(0x000C).u32(client_id);
            let mut name = utf16(client_name);
            name.extend_from_slice(&[0, 0]);
            let mut name_req = Wr::default();
            name_req.u16(CORE).u16(CLIENT_NAME).u32(1).u32(0).u32(name.len() as u32).bytes(&name);
            alloc::vec![reply.0, name_req.0]
        }
        SERVER_CAPABILITY => {
            // One capability set: general, version 2.
            let mut w = Wr::default();
            w.u16(CORE).u16(CLIENT_CAPABILITY).u16(1).u16(0);
            w.u16(1).u16(44).u32(2);
            w.u32(0).u32(0).u16(1).u16(0x000C).u32(0xFFFF).u32(0).u32(0x7).u32(0).u32(0).u32(0);
            alloc::vec![w.0]
        }
        CLIENTID_CONFIRM | USER_LOGGEDON => {
            let mut w = Wr::default();
            w.u16(CORE).u16(DEVICELIST_ANNOUNCE).u32(0);
            alloc::vec![w.0]
        }
        _ => Vec::new(),
    }
}
