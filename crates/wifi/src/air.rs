//! The virtual air of the harness (like `mac80211_hwsim` with `wmediumd`):
//! 802.11 frames travel inside Ethernet frames of a dedicated QEMU network
//! card (`-netdev socket,udp=…` to the harness), with the channel and the
//! signal in a small header. A frame longer than one Ethernet payload goes
//! in parts.
//!
//! The guest kernel recognises the card by its MAC prefix [`NIC_PREFIX`]
//! (`02:57:41`, «WA») and makes it a Wi-Fi radio instead of a wired card.

use alloc::vec::Vec;

/// EtherType of the air (IEEE «local experimental 1»).
pub const ETHERTYPE: u16 = 0x88b5;
pub const MAGIC: [u8; 4] = *b"WAIR";
/// Ethernet header and ours.
pub const HEADER: usize = 14 + 10;
/// Payload bytes of one part.
pub const CHUNK: usize = 1400;
/// MAC prefix of the air card.
pub const NIC_PREFIX: [u8; 3] = [0x02, 0x57, 0x41];

/// Is this card the virtual air.
#[must_use]
pub fn is_air_nic(mac: &[u8; 6]) -> bool {
    mac[..3] == NIC_PREFIX
}

/// Ethernet frames carrying one 802.11 frame.
#[must_use]
pub fn encapsulate(src: &[u8; 6], channel: u8, signal: i8, id: u8, frame: &[u8]) -> Vec<Vec<u8>> {
    let parts: Vec<&[u8]> = if frame.is_empty() { alloc::vec![&frame[..0]] } else { frame.chunks(CHUNK).collect() };
    let count = parts.len();
    parts
        .into_iter()
        .enumerate()
        .map(|(n, part)| {
            let mut eth = Vec::with_capacity(HEADER + part.len());
            eth.extend_from_slice(&[0xff; 6]);
            eth.extend_from_slice(src);
            eth.extend_from_slice(&ETHERTYPE.to_be_bytes());
            eth.extend_from_slice(&MAGIC);
            eth.extend_from_slice(&[channel, signal as u8, id, n as u8, u8::from(n + 1 == count), 0]);
            eth.extend_from_slice(part);
            eth
        })
        .collect()
}

/// Collects parts back into frames.
#[derive(Default)]
pub struct Reassembly {
    buffer: Vec<u8>,
    id: Option<u8>,
    next: u8,
}

impl Reassembly {
    /// Take an Ethernet frame; a whole 802.11 frame comes out with its
    /// channel and signal.
    pub fn push(&mut self, eth: &[u8]) -> Option<(u8, i8, Vec<u8>)> {
        if eth.len() < HEADER || eth[12..14] != ETHERTYPE.to_be_bytes() || eth[14..18] != MAGIC {
            return None;
        }
        let (channel, signal, id, part, last) = (eth[18], eth[19] as i8, eth[20], eth[21], eth[22] != 0);
        if part == 0 {
            self.buffer.clear();
            self.id = Some(id);
            self.next = 0;
        }
        if self.id != Some(id) || part != self.next {
            self.id = None;
            return None;
        }
        self.buffer.extend_from_slice(&eth[HEADER..]);
        self.next += 1;
        if last {
            self.id = None;
            return Some((channel, signal, core::mem::take(&mut self.buffer)));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_frames_go_in_parts() {
        let frame: Vec<u8> = (0..3000u32).map(|i| i as u8).collect();
        let parts = encapsulate(&[2, 0x57, 0x41, 0, 0, 1], 6, -40, 9, &frame);
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.len() <= 1514));
        let mut r = Reassembly::default();
        assert!(r.push(&parts[0]).is_none());
        assert!(r.push(&parts[1]).is_none());
        assert_eq!(r.push(&parts[2]), Some((6, -40, frame)));
    }
}
