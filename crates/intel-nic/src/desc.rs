//! Descriptor rings. Every descriptor is 16 bytes; here it is two
//! little-endian quadwords: `lo` at offset 0 (the buffer address) and `hi`
//! at offset 8 (length, command, status — what the card writes back).
//!
//! Two formats:
//! * **legacy** — e1000e (82571…I219): receive `length:16 csum:16 status:8
//!   errors:8 special:16` in `hi`, transmit `length:16 cso:8 cmd:8 status:8
//!   css:8 special:16`;
//! * **advanced** — igb: receive "one buffer" (`SRRCTL.DESCTYPE` 001), the
//!   card overwrites `hi` with `status_error:32 length:16 vlan:16`; transmit
//!   data descriptor `cmd_type_len:32 olinfo_status:32`, written back as
//!   `status:32` in the upper half.
//!
//! Ownership is the ring's head and tail, not a bit: the card owns
//! `[head, tail)`; it writes back with `DD` set, and the driver gives a slot
//! back by rewriting the address (which clears `DD`) and moving the tail.

/// Bytes of one descriptor of either format.
pub const DESC_SIZE: usize = 16;
/// Receive buffer the ring is set up for (`RCTL.BSIZE` 2048 / `SRRCTL` 2 KiB).
pub const RX_BUFFER: usize = 2048;
/// Shortest Ethernet header the stack can take.
const MIN_FRAME: usize = 14;

/// Descriptor done: the card has written this descriptor back.
pub const DD: u64 = 1;

// Legacy receive: status byte at bit 32 of `hi`, errors at bit 40.
const LEGACY_RX_EOP: u64 = 1 << 33;
/// CE, SE, SEQ, CXE, RXE — the frame errors (`E1000_RXD_ERR_FRAME_ERR_MASK`).
const LEGACY_RX_FRAME_ERRORS: u64 = 0x97 << 40;

// Advanced receive write-back: `status_error` is the low half of `hi`.
const ADV_RX_EOP: u64 = 1 << 1;
/// CE, SE, SEQ, CXE, RXE (`E1000_RXDEXT_ERR_FRAME_ERR_MASK`).
const ADV_RX_FRAME_ERRORS: u64 = 0x9700_0000;

// Legacy transmit command byte (bits 31:24 of the low half of `hi`).
pub const TXD_CMD_EOP: u32 = 1 << 24;
pub const TXD_CMD_IFCS: u32 = 1 << 25;
pub const TXD_CMD_RS: u32 = 1 << 27;
pub const TXD_CMD_DEXT: u32 = 1 << 29;
/// Advanced transmit: data descriptor type.
pub const ADVTXD_DTYP_DATA: u32 = 0x0030_0000;
pub const ADVTXD_PAYLEN_SHIFT: u32 = 14;

/// Transmit status `DD` sits at bit 32 of `hi` in both formats (the legacy
/// status byte, the advanced write-back `status` word).
const TX_DD: u64 = 1 << 32;

/// Which layout the ring uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Legacy,
    Advanced,
}

/// What a receive descriptor says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rx {
    /// Not written back yet.
    Empty,
    /// A whole frame of this many bytes (the card strips the FCS: `SECRC`).
    Frame(usize),
    /// Written back, and dropped: error, a frame split across buffers, a
    /// length that does not fit.
    Bad,
}

/// The descriptor handed to the card for a receive buffer at `buffer`.
#[must_use]
pub const fn rx_give(buffer: u64) -> [u64; 2] {
    // Legacy: address and a zero status. Advanced: packet address and a zero
    // header address — the same two words.
    [buffer, 0]
}

/// Read the `hi` quadword of a receive descriptor; `max` — the largest frame
/// the stack takes.
#[must_use]
pub const fn rx_status(format: Format, hi: u64, max: usize) -> Rx {
    if hi & DD == 0 && matches!(format, Format::Advanced) {
        return Rx::Empty;
    }
    let (eop, errors, length) = match format {
        Format::Legacy => {
            if (hi >> 32) & DD == 0 {
                return Rx::Empty;
            }
            (hi & LEGACY_RX_EOP != 0, hi & LEGACY_RX_FRAME_ERRORS != 0, (hi & 0xFFFF) as usize)
        }
        Format::Advanced => (hi & ADV_RX_EOP != 0, hi & ADV_RX_FRAME_ERRORS != 0, ((hi >> 32) & 0xFFFF) as usize),
    };
    if !eop || errors || length < MIN_FRAME || length > max {
        Rx::Bad
    } else {
        Rx::Frame(length)
    }
}

/// The transmit descriptor for one whole frame of `length` bytes at `buffer`:
/// end of packet, insert FCS, report status.
#[must_use]
pub const fn tx_give(format: Format, buffer: u64, length: usize) -> [u64; 2] {
    let length = length as u32 & 0xFFFF;
    match format {
        Format::Legacy => [buffer, (TXD_CMD_EOP | TXD_CMD_IFCS | TXD_CMD_RS | length) as u64],
        Format::Advanced => {
            let cmd_type_len = ADVTXD_DTYP_DATA | TXD_CMD_DEXT | TXD_CMD_EOP | TXD_CMD_IFCS | TXD_CMD_RS | length;
            let olinfo = length << ADVTXD_PAYLEN_SHIFT;
            [buffer, cmd_type_len as u64 | ((olinfo as u64) << 32)]
        }
    }
}

/// A transmit slot can take a new frame: never used (`hi` zero) or written
/// back by the card.
#[must_use]
pub const fn tx_free(hi: u64) -> bool {
    hi == 0 || hi & TX_DD != 0
}

/// The tail after the driver has given back slot `index`: the card owns
/// everything up to the slot before it, and one slot always stays between
/// tail and head — equal head and tail is an empty ring to the card.
#[must_use]
pub const fn rx_tail_after(index: usize) -> usize {
    index
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// A receiving card: owns `[head, tail)`, writes back in its own format.
    struct Card {
        format: Format,
        head: usize,
        tail: usize,
        count: usize,
    }

    impl Card {
        /// Deliver a frame of `len` bytes; `false` — no descriptor (RXO).
        fn deliver(&mut self, ring: &mut [[u64; 2]], len: usize, errors: bool) -> bool {
            if self.head == self.tail {
                return false;
            }
            let d = &mut ring[self.head];
            assert_ne!(d[0], 0, "the card got a slot without a buffer");
            d[1] = match self.format {
                // length | status DD+EOP << 32 | errors << 40
                Format::Legacy => len as u64 | (0x03 << 32) | if errors { 0x80 << 40 } else { 0 },
                // status_error DD+EOP (+RXE) | length << 32
                Format::Advanced => 0x03 | ((len as u64) << 32) | if errors { 0x8000_0000 } else { 0 },
            };
            self.head = (self.head + 1) % self.count;
            true
        }
    }

    fn run(format: Format) {
        const N: usize = 8;
        let mut ring: Vec<[u64; 2]> = (0..N).map(|i| rx_give(0x1000 + (i * RX_BUFFER) as u64)).collect();
        // Start: the card owns all but the last slot (tail = N - 1).
        let mut card = Card { format, head: 0, tail: N - 1, count: N };
        let mut next = 0usize;
        let mut got = Vec::new();
        for frame in 0..3 * N {
            assert!(card.deliver(&mut ring, 60 + frame, false), "frame {frame}");
            match rx_status(format, ring[next][1], 1514) {
                Rx::Frame(len) => got.push(len),
                other => panic!("{other:?}"),
            }
            ring[next] = rx_give(0x1000 + (next * RX_BUFFER) as u64);
            card.tail = rx_tail_after(next);
            next = (next + 1) % N;
        }
        assert_eq!(got, (0..3 * N).map(|f| 60 + f).collect::<Vec<_>>());
        // The driver falls behind: the card fills what it owns and stops
        // (an overflow, never an overwrite of a slot not yet read).
        let mut taken = 0;
        while card.deliver(&mut ring, 100, false) {
            taken += 1;
        }
        assert_eq!(taken, N - 1);
        for _ in 0..N - 1 {
            assert_eq!(rx_status(format, ring[next][1], 1514), Rx::Frame(100));
            ring[next] = rx_give(0x1000 + (next * RX_BUFFER) as u64);
            card.tail = rx_tail_after(next);
            next = (next + 1) % N;
        }
        assert_eq!(rx_status(format, ring[next][1], 1514), Rx::Empty);
        // And goes on, an error frame among good ones.
        assert!(card.deliver(&mut ring, 70, true));
        assert!(card.deliver(&mut ring, 71, false));
        assert_eq!(rx_status(format, ring[next][1], 1514), Rx::Bad);
        assert_eq!(rx_status(format, ring[(next + 1) % N][1], 1514), Rx::Frame(71));
    }

    #[test]
    fn legacy_receive_ring() {
        run(Format::Legacy);
    }

    #[test]
    fn advanced_receive_ring() {
        run(Format::Advanced);
    }

    #[test]
    fn a_given_descriptor_reads_empty() {
        for format in [Format::Legacy, Format::Advanced] {
            assert_eq!(rx_status(format, rx_give(0x1234_5000)[1], 1514), Rx::Empty);
        }
    }

    #[test]
    fn bad_receive_descriptors() {
        let legacy = |len: u64, status: u64, errors: u64| len | (status << 32) | (errors << 40);
        // DD without EOP: a frame split across buffers.
        assert_eq!(rx_status(Format::Legacy, legacy(1514, 0x01, 0), 1514), Rx::Bad);
        // CRC error.
        assert_eq!(rx_status(Format::Legacy, legacy(100, 0x03, 0x01), 1514), Rx::Bad);
        // TCP/IP checksum errors (0x20, 0x40) are not frame errors.
        assert_eq!(rx_status(Format::Legacy, legacy(100, 0x03, 0x60), 1514), Rx::Frame(100));
        // Too long, too short, exactly the largest.
        assert_eq!(rx_status(Format::Legacy, legacy(1515, 0x03, 0), 1514), Rx::Bad);
        assert_eq!(rx_status(Format::Legacy, legacy(13, 0x03, 0), 1514), Rx::Bad);
        assert_eq!(rx_status(Format::Legacy, legacy(1514, 0x03, 0), 1514), Rx::Frame(1514));
        // Advanced: length in bits 47:32, VLAN in 63:48 is not ours.
        let adv = |len: u64, status: u64| status | (len << 32) | (0x0FFF << 48);
        assert_eq!(rx_status(Format::Advanced, adv(64, 0x03), 1514), Rx::Frame(64));
        assert_eq!(rx_status(Format::Advanced, adv(64, 0x01), 1514), Rx::Bad);
        assert_eq!(rx_status(Format::Advanced, adv(64, 0x0100_0003), 1514), Rx::Bad);
        assert_eq!(rx_status(Format::Advanced, adv(64, 0x02), 1514), Rx::Empty);
        // A legacy write-back does not look done to the advanced reader
        // through the length (bits 15:0) and vice versa.
        assert_eq!(rx_status(Format::Advanced, legacy(0x40, 0x03, 0) & !1, 1514), Rx::Empty);
    }

    #[test]
    fn transmit_descriptors() {
        let [addr, hi] = tx_give(Format::Legacy, 0xABCD_0000, 60);
        assert_eq!(addr, 0xABCD_0000);
        // length 60, cmd EOP|IFCS|RS = 0x0B, status 0.
        assert_eq!(hi, 0x0B00_003C);
        assert!(!tx_free(hi));
        assert!(tx_free(hi | (1 << 32)));
        assert!(tx_free(0));
        let [_, hi] = tx_give(Format::Advanced, 0xABCD_0000, 1514);
        // cmd_type_len: DCMD DEXT|RS|IFCS|EOP = 0x2B, DTYP data 0x3, length.
        assert_eq!(hi as u32, 0x2B30_05EA);
        // olinfo: PAYLEN in 31:14, status bits clear.
        assert_eq!((hi >> 32) as u32, 1514 << 14);
        assert!(!tx_free(hi));
        // Written back: the card replaces the upper half with status DD.
        assert!(tx_free((hi & 0xFFFF_FFFF) | (1 << 32)));
    }

    #[test]
    fn transmit_ring_wraps_and_busy_slot_is_seen() {
        const N: usize = 4;
        for format in [Format::Legacy, Format::Advanced] {
            let mut ring = [[0u64; 2]; N];
            let (mut tail, mut head) = (0usize, 0usize);
            for round in 0..3 {
                for k in 0..N - 1 {
                    assert!(tx_free(ring[tail][1]), "{format:?} round {round} slot {k}");
                    ring[tail] = tx_give(format, 0x2000, 42 + k);
                    tail = (tail + 1) % N;
                }
                // Three in flight: the slot after them is free, the first is not.
                assert!(!tx_free(ring[head][1]));
                // The card sends them and writes back DD.
                while head != tail {
                    ring[head][1] = match format {
                        Format::Legacy => ring[head][1] | (1 << 32),
                        Format::Advanced => 1 << 32,
                    };
                    head = (head + 1) % N;
                }
            }
        }
    }
}
