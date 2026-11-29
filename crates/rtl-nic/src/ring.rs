//! Descriptor rings: the 16-byte descriptor every chip of the family uses
//! (`opts1`, `opts2`, buffer address), the same on an RTL8101 and an RTL8126.
//!
//! The kernel writes these words into DMA memory; here is only what goes
//! into them and what comes back, so that a mistake in a bit (a missing
//! end-of-ring, a length with the checksum left on) is caught by a test and
//! not by a card that stops receiving after 64 frames.

/// The descriptor belongs to the card.
pub const OWN: u32 = 1 << 31;
/// End of ring: the card goes back to descriptor 0 after this one.
pub const EOR: u32 = 1 << 30;
/// First segment of a frame.
pub const FS: u32 = 1 << 29;
/// Last segment of a frame.
pub const LS: u32 = 1 << 28;
/// Receive error summary.
pub const RX_RES: u32 = 1 << 21;
/// Received length (with the 4-byte FCS).
pub const RX_LEN_MASK: u32 = 0x3fff;
/// Bytes of one descriptor.
pub const DESC_SIZE: usize = 16;
/// Shortest frame on the wire without FCS; shorter ones are padded.
pub const MIN_FRAME: usize = 60;
/// Frame check sequence the card leaves at the end of a received frame.
pub const FCS: usize = 4;

/// `opts1` of a receive descriptor handed to the card.
#[must_use]
pub const fn rx_give(index: usize, count: usize, buffer: usize) -> u32 {
    let eor = if index + 1 == count { EOR } else { 0 };
    OWN | eor | (buffer as u32 & RX_LEN_MASK)
}

/// `opts1` of a transmit descriptor carrying one whole frame of `length`
/// bytes (already padded).
#[must_use]
pub const fn tx_give(index: usize, count: usize, length: usize) -> u32 {
    let eor = if index + 1 == count { EOR } else { 0 };
    OWN | eor | FS | LS | (length as u32 & RX_LEN_MASK)
}

/// Length on the wire of a frame of `length` bytes.
#[must_use]
pub const fn tx_padded(length: usize) -> usize {
    if length < MIN_FRAME { MIN_FRAME } else { length }
}

/// What a receive descriptor says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rx {
    /// Still the card's: nothing more has arrived.
    Empty,
    /// A whole frame of this many bytes (without FCS).
    Frame(usize),
    /// Something the card received and we drop: error, split frame, length
    /// that does not fit.
    Bad,
}

/// Read a receive descriptor's `opts1`; `max` — the largest frame the stack
/// takes (without FCS).
#[must_use]
pub const fn rx_status(opts1: u32, max: usize) -> Rx {
    if opts1 & OWN != 0 {
        return Rx::Empty;
    }
    let whole = opts1 & (FS | LS) == (FS | LS);
    let length = (opts1 & RX_LEN_MASK) as usize;
    if opts1 & RX_RES != 0 || !whole || length < 14 + FCS || length - FCS > max {
        Rx::Bad
    } else {
        Rx::Frame(length - FCS)
    }
}

/// Position in a ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub next: usize,
    pub count: usize,
}

impl Cursor {
    #[must_use]
    pub const fn new(count: usize) -> Self {
        Self { next: 0, count }
    }

    /// Take the current slot and move on.
    pub fn advance(&mut self) -> usize {
        let at = self.next;
        self.next = (self.next + 1) % self.count;
        at
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// A card as the ring sees it: walks its own cursor, stops at a
    /// descriptor it does not own, wraps after EOR.
    struct Card {
        at: usize,
    }

    impl Card {
        /// Deliver a frame of `len` bytes (with FCS); `false` — no free
        /// descriptor (what the chip reports as RDU).
        fn deliver(&mut self, ring: &mut [u32], len: usize) -> bool {
            let d = ring[self.at];
            if d & OWN == 0 {
                return false;
            }
            let eor = d & EOR;
            ring[self.at] = eor | FS | LS | (len as u32);
            self.at = if eor != 0 { 0 } else { self.at + 1 };
            true
        }
        fn send(&mut self, ring: &mut [u32]) -> Option<usize> {
            let d = ring[self.at];
            if d & OWN == 0 {
                return None;
            }
            ring[self.at] = d & !OWN;
            let len = (d & RX_LEN_MASK) as usize;
            self.at = if d & EOR != 0 { 0 } else { self.at + 1 };
            Some(len)
        }
    }

    #[test]
    fn only_the_last_descriptor_ends_the_ring() {
        for count in [4, 64, 256] {
            for i in 0..count {
                assert_eq!(rx_give(i, count, 1536) & EOR != 0, i == count - 1);
                assert_eq!(tx_give(i, count, 60) & EOR != 0, i == count - 1);
            }
        }
        assert_eq!(rx_give(0, 4, 1536) & RX_LEN_MASK, 1536);
    }

    #[test]
    fn receive_wraps_and_recovers_from_overflow() {
        const N: usize = 8;
        let mut ring: Vec<u32> = (0..N).map(|i| rx_give(i, N, 1536)).collect();
        let mut card = Card { at: 0 };
        let mut cursor = Cursor::new(N);
        let mut got = Vec::new();
        // Three times round the ring, the driver keeping up.
        for frame in 0..3 * N {
            assert!(card.deliver(&mut ring, 64 + frame + FCS));
            let i = cursor.advance();
            match rx_status(ring[i], 1514) {
                Rx::Frame(len) => got.push(len),
                other => panic!("{other:?}"),
            }
            ring[i] = rx_give(i, N, 1536);
        }
        assert_eq!(got, (0..3 * N).map(|f| 64 + f).collect::<Vec<_>>());
        // The driver falls behind: the card fills the ring and reports no
        // free descriptor, then the driver drains and the card goes on.
        for _ in 0..N {
            assert!(card.deliver(&mut ring, 100));
        }
        assert!(!card.deliver(&mut ring, 100), "ring full is an overflow, not an overwrite");
        for _ in 0..N {
            let i = cursor.advance();
            assert_eq!(rx_status(ring[i], 1514), Rx::Frame(96));
            ring[i] = rx_give(i, N, 1536);
        }
        let i = cursor.next;
        assert_eq!(rx_status(ring[i], 1514), Rx::Empty);
        assert!(card.deliver(&mut ring, 70));
        assert_eq!(rx_status(ring[cursor.advance()], 1514), Rx::Frame(66));
    }

    #[test]
    fn bad_frames() {
        // Error summary.
        assert_eq!(rx_status(FS | LS | RX_RES | 100, 1514), Rx::Bad);
        // Split across descriptors (we give 1536-byte buffers; a jumbo frame
        // from a misconfigured peer would arrive like this).
        assert_eq!(rx_status(FS | 1536, 1514), Rx::Bad);
        assert_eq!(rx_status(LS | 100, 1514), Rx::Bad);
        // Too long and too short.
        assert_eq!(rx_status(FS | LS | 1519, 1514), Rx::Bad);
        assert_eq!(rx_status(FS | LS | 1518, 1514), Rx::Frame(1514));
        assert_eq!(rx_status(FS | LS | 17, 1514), Rx::Bad);
        // VLAN tag bits in opts2 are not ours; opts1 of a good frame.
        assert_eq!(rx_status(EOR | FS | LS | 64, 1514), Rx::Frame(60));
    }

    #[test]
    fn transmit_wraps_and_busy_slot_is_seen() {
        const N: usize = 4;
        let mut ring = [0u32; N];
        let mut card = Card { at: 0 };
        let mut cursor = Cursor::new(N);
        for round in 0..3 {
            for k in 0..N {
                let i = cursor.advance();
                assert_eq!(ring[i] & OWN, 0, "round {round} slot {k} still busy");
                ring[i] = tx_give(i, N, tx_padded(42 + k));
            }
            // All in flight: the next slot is the card's.
            assert_ne!(ring[cursor.next] & OWN, 0);
            for k in 0..N {
                assert_eq!(card.send(&mut ring), Some(tx_padded(42 + k)));
            }
        }
        assert_eq!(tx_padded(42), 60);
        assert_eq!(tx_padded(1514), 1514);
    }
}
