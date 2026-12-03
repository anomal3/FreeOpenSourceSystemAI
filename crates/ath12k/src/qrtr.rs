//! QRTR — the IPC router packets on MHI channels 20 (host → card) and 21
//! (card → host), named "IPCR" in the MHI configuration.
//!
//! Every transfer on these channels is one whole packet: a 32-byte version 1
//! header and the payload padded to four bytes (Linux `qrtr_node_enqueue`,
//! `qrtr_endpoint_post`). The card's firmware runs a name service on its node;
//! the conversation the driver needs is short:
//!
//! ```text
//!   host → HELLO        (src = our node 1, port CTRL; dst = broadcast, CTRL)
//!   card → HELLO        (now we know the card's node id)
//!   card → NEW_SERVER   service 0x45 (WLFW), instance, node, port
//!   host ⇄ DATA         QMI messages between our port and the server's port
//!   card → DATA with confirm_rx = 1   →   host → RESUME_TX back
//!   card → BYE / DEL_SERVER           the firmware went away (crash, reset)
//! ```
//!
//! The host also answers the card's HELLO with its own (Linux sends one HELLO
//! and lets its name service answer; the card's name service then announces
//! its servers to us).

use alloc::vec::Vec;

use crate::le32;

/// Header version 1 (Linux `QRTR_PROTO_VER_1`).
pub const VERSION_1: u32 = 1;
/// Header version 2 (Linux `QRTR_PROTO_VER_2`) — recognised, not sent.
pub const VERSION_2: u8 = 3;
/// Size of the version 1 header.
pub const HEADER_LEN: usize = 32;
/// Control port (Linux `QRTR_PORT_CTRL`).
pub const PORT_CTRL: u32 = 0xffff_fffe;
/// Broadcast node (Linux `QRTR_NODE_BCAST`).
pub const NODE_BCAST: u32 = 0xffff_ffff;
/// Our node id (Linux `qrtr_local_nid` default).
pub const LOCAL_NODE: u32 = 1;
/// Size of a control packet payload (`struct qrtr_ctrl_pkt`).
pub const CTRL_LEN: usize = 20;

/// Packet types (Linux `enum qrtr_pkt_type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Type {
    Data = 1,
    Hello = 2,
    Bye = 3,
    NewServer = 4,
    DelServer = 5,
    DelClient = 6,
    ResumeTx = 7,
    Exit = 8,
    Ping = 9,
    NewLookup = 10,
    DelLookup = 11,
}

impl Type {
    #[must_use]
    pub const fn from_u32(value: u32) -> Option<Self> {
        Some(match value {
            1 => Self::Data,
            2 => Self::Hello,
            3 => Self::Bye,
            4 => Self::NewServer,
            5 => Self::DelServer,
            6 => Self::DelClient,
            7 => Self::ResumeTx,
            8 => Self::Exit,
            9 => Self::Ping,
            10 => Self::NewLookup,
            11 => Self::DelLookup,
            _ => return None,
        })
    }
}

/// An address on the router: node and port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Addr {
    pub node: u32,
    pub port: u32,
}

/// A parsed packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet<'a> {
    pub kind: u32,
    pub src: Addr,
    pub dst: Addr,
    /// The sender wants a RESUME_TX after this packet is consumed.
    pub confirm_rx: bool,
    pub payload: &'a [u8],
}

/// A service announcement (NEW_SERVER / DEL_SERVER payload).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Server {
    pub service: u32,
    /// `version | instance << 8` as QMI puts it.
    pub instance: u32,
    pub node: u32,
    pub port: u32,
}

impl Server {
    /// QMI service version (low byte of the instance word).
    #[must_use]
    pub const fn version(&self) -> u32 {
        self.instance & 0xff
    }

    /// QMI instance id (the rest of the instance word).
    #[must_use]
    pub const fn instance_id(&self) -> u32 {
        self.instance >> 8
    }
}

/// Why a packet was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    TooShort,
    BadVersion(u8),
    BadSize,
}

/// Build a version 1 packet.
#[must_use]
pub fn encode(kind: Type, src: Addr, dst: Addr, confirm_rx: bool, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len().next_multiple_of(4));
    for word in [
        VERSION_1,
        kind as u32,
        src.node,
        src.port,
        u32::from(confirm_rx),
        payload.len() as u32,
        dst.node,
        dst.port,
    ] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(payload);
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out
}

fn ctrl_payload(cmd: Type, words: [u32; 4]) -> [u8; CTRL_LEN] {
    let mut out = [0u8; CTRL_LEN];
    out[..4].copy_from_slice(&(cmd as u32).to_le_bytes());
    for (index, word) in words.iter().enumerate() {
        out[4 + index * 4..8 + index * 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// HELLO from our control port to `remote_node` (use [`NODE_BCAST`] before
/// the card has said who it is).
#[must_use]
pub fn hello(remote_node: u32) -> Vec<u8> {
    encode(
        Type::Hello,
        Addr { node: LOCAL_NODE, port: PORT_CTRL },
        Addr { node: remote_node, port: PORT_CTRL },
        false,
        &ctrl_payload(Type::Hello, [0; 4]),
    )
}

/// DATA (a QMI message) from our port to the server.
#[must_use]
pub fn data(our_port: u32, server: Addr, payload: &[u8]) -> Vec<u8> {
    encode(Type::Data, Addr { node: LOCAL_NODE, port: our_port }, server, false, payload)
}

/// RESUME_TX after a DATA packet that asked for it (Linux
/// `qrtr_send_resume_tx`): from the port it was sent to, to its sender.
#[must_use]
pub fn resume_tx(to_us: Addr, sender: Addr) -> Vec<u8> {
    encode(
        Type::ResumeTx,
        to_us,
        sender,
        false,
        &ctrl_payload(Type::ResumeTx, [to_us.node, to_us.port, 0, 0]),
    )
}

/// DEL_CLIENT: our port goes away (sent when the driver stops talking).
#[must_use]
pub fn del_client(our_port: u32, remote_node: u32) -> Vec<u8> {
    encode(
        Type::DelClient,
        Addr { node: LOCAL_NODE, port: our_port },
        Addr { node: remote_node, port: PORT_CTRL },
        false,
        &ctrl_payload(Type::DelClient, [LOCAL_NODE, our_port, 0, 0]),
    )
}

/// Parse one packet as received on channel 21.
pub fn decode(bytes: &[u8]) -> Result<Packet<'_>, Error> {
    let version = *bytes.first().ok_or(Error::TooShort)?;
    let (kind, src, dst, confirm_rx, size, header) = match version {
        1 => {
            if bytes.len() < HEADER_LEN {
                return Err(Error::TooShort);
            }
            let w = |i: usize| le32(bytes, i * 4).unwrap_or(0);
            (w(1), Addr { node: w(2), port: w(3) }, Addr { node: w(6), port: w(7) }, w(4) != 0, w(5) as usize, HEADER_LEN)
        }
        VERSION_2 => {
            // u8 version, type, flags, optlen; le32 size; le16 src node/port,
            // dst node/port; then optlen bytes of options.
            if bytes.len() < 16 {
                return Err(Error::TooShort);
            }
            let h16 = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
            let port = |p: u16| if p == 0xfffe { PORT_CTRL } else { u32::from(p) };
            let header = 16 + usize::from(bytes[3]);
            (
                u32::from(bytes[1]),
                Addr { node: u32::from(h16(8)), port: port(h16(10)) },
                Addr { node: u32::from(h16(12)), port: port(h16(14)) },
                bytes[2] & 1 != 0,
                le32(bytes, 4).unwrap_or(0) as usize,
                header,
            )
        }
        other => return Err(Error::BadVersion(other)),
    };
    let payload = bytes.get(header..header.checked_add(size).ok_or(Error::BadSize)?).ok_or(Error::BadSize)?;
    let dst = if dst.port == 0xffff { Addr { port: PORT_CTRL, ..dst } } else { dst };
    Ok(Packet { kind, src, dst, confirm_rx, payload })
}

/// The server in a NEW_SERVER/DEL_SERVER control payload.
#[must_use]
pub fn server(payload: &[u8]) -> Option<Server> {
    if payload.len() < CTRL_LEN {
        return None;
    }
    Some(Server {
        service: le32(payload, 4)?,
        instance: le32(payload, 8)?,
        node: le32(payload, 12)?,
        port: le32(payload, 16)?,
    })
}

/// The control command word of a control packet payload.
#[must_use]
pub fn ctrl_cmd(payload: &[u8]) -> Option<u32> {
    le32(payload, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_bytes() {
        let packet = hello(NODE_BCAST);
        #[rustfmt::skip]
        let expected: [u8; 52] = [
            1, 0, 0, 0,             // version 1
            2, 0, 0, 0,             // HELLO
            1, 0, 0, 0,             // src node 1
            0xfe, 0xff, 0xff, 0xff, // src port CTRL
            0, 0, 0, 0,             // confirm_rx
            20, 0, 0, 0,            // size of qrtr_ctrl_pkt
            0xff, 0xff, 0xff, 0xff, // dst node broadcast
            0xfe, 0xff, 0xff, 0xff, // dst port CTRL
            2, 0, 0, 0,             // cmd HELLO
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(packet, expected);
    }

    #[test]
    fn data_pads_and_round_trips() {
        let server = Addr { node: 3, port: 0x4321 };
        let packet = data(0x4000, server, &[1, 2, 3, 4, 5]);
        assert_eq!(packet.len(), HEADER_LEN + 8);
        let parsed = decode(&packet).unwrap();
        assert_eq!(parsed.kind, Type::Data as u32);
        assert_eq!(parsed.src, Addr { node: 1, port: 0x4000 });
        assert_eq!(parsed.dst, server);
        assert_eq!(parsed.payload, &[1, 2, 3, 4, 5]);
        assert!(!parsed.confirm_rx);
    }

    #[test]
    fn new_server_from_the_card() {
        let mut payload = [0u8; 20];
        payload[0] = 4;
        payload[4] = 0x45; // WLFW
        payload[8..12].copy_from_slice(&(1u32 | (1 << 8)).to_le_bytes());
        payload[12] = 3;
        payload[16..20].copy_from_slice(&0x0000_4000u32.to_le_bytes());
        let packet = encode(Type::NewServer, Addr { node: 3, port: PORT_CTRL }, Addr { node: 1, port: PORT_CTRL }, false, &payload);
        let parsed = decode(&packet).unwrap();
        assert_eq!(ctrl_cmd(parsed.payload), Some(4));
        let found = server(parsed.payload).unwrap();
        assert_eq!((found.service, found.version(), found.instance_id(), found.node, found.port), (0x45, 1, 1, 3, 0x4000));
    }

    #[test]
    fn resume_tx_goes_back_to_the_sender() {
        let us = Addr { node: 1, port: 0x4000 };
        let them = Addr { node: 3, port: 7 };
        let parsed_bytes = resume_tx(us, them);
        let parsed = decode(&parsed_bytes).unwrap();
        assert_eq!(parsed.kind, Type::ResumeTx as u32);
        assert_eq!((parsed.src, parsed.dst), (us, them));
        assert_eq!(&parsed.payload[..12], &[7, 0, 0, 0, 1, 0, 0, 0, 0, 0x40, 0, 0]);
    }

    #[test]
    fn version_2_and_errors() {
        // v2: version 3, DATA, confirm_rx flag, no options, size 4, src 3:7,
        // dst 1:CTRL(0xfffe as u16).
        let mut v2 = alloc::vec![3u8, 1, 1, 0, 4, 0, 0, 0, 3, 0, 7, 0, 1, 0, 0xfe, 0xff];
        v2.extend_from_slice(&[9, 9, 9, 9]);
        let parsed = decode(&v2).unwrap();
        assert!(parsed.confirm_rx);
        assert_eq!(parsed.dst.port, PORT_CTRL);
        assert_eq!(parsed.payload, &[9, 9, 9, 9]);
        assert_eq!(decode(&[7]), Err(Error::BadVersion(7)));
        assert_eq!(decode(&[1, 0, 0]), Err(Error::TooShort));
        let mut short = hello(1);
        short.truncate(40);
        assert_eq!(decode(&short), Err(Error::BadSize));
    }
}
