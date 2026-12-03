//! List elements: the 8-byte descriptors of the receive and transmit rings
//! and of the status ring (Linux `struct sky2_rx_le`, `sky2_tx_le`,
//! `sky2_status_le`), little-endian:
//!
//! ```text
//! bytes 0..4  address (or status word)
//! bytes 4..6  length (or VLAN tag / checksum)
//! byte  6     control (or checksum status)
//! byte  7     opcode, bit 7 = owned by the hardware
//! ```
//!
//! An element is written as one 64-bit store, so the opcode — and with it
//! the ownership bit — never reaches the card before the address.

/// Size of one list element.
pub const LE_SIZE: usize = 8;

/// `HW_OWNER`.
pub const HW_OWNER: u8 = 1 << 7;

// Receive/transmit opcodes.
pub const OP_TCPSTART: u8 = 0x12;
pub const OP_ADDR64: u8 = 0x21;
pub const OP_VLAN: u8 = 0x22;
pub const OP_LRGLEN: u8 = 0x24;
pub const OP_BUFFER: u8 = 0x40;
pub const OP_PACKET: u8 = 0x41;
pub const OP_LARGESEND: u8 = 0x43;
// Status opcodes.
pub const OP_RXSTAT: u8 = 0x60;
pub const OP_RXTIMESTAMP: u8 = 0x61;
pub const OP_RXVLAN: u8 = 0x62;
pub const OP_RXCHKS: u8 = 0x64;
pub const OP_RXCHKSVLAN: u8 = OP_RXCHKS | OP_RXVLAN;
pub const OP_RSS_HASH: u8 = 0x65;
pub const OP_TXINDEXLE: u8 = 0x68;

/// Control: last element of a frame.
pub const EOP: u8 = 1 << 7;
/// Status `css`: the port the element belongs to.
pub const CSS_LINK_BIT: u8 = 1 << 0;

// Receive frame status (`GMR_FS_*`, the status word of `OP_RXSTAT`).
pub const GMR_FS_LEN_SHIFT: u32 = 16;
pub const GMR_FS_LEN: u32 = 0x7fff << GMR_FS_LEN_SHIFT;
pub const GMR_FS_VLAN: u32 = 1 << 13;
pub const GMR_FS_JABBER: u32 = 1 << 12;
pub const GMR_FS_UN_SIZE: u32 = 1 << 11;
pub const GMR_FS_RX_OK: u32 = 1 << 8;
pub const GMR_FS_BAD_FC: u32 = 1 << 6;
pub const GMR_FS_MII_ERR: u32 = 1 << 5;
pub const GMR_FS_LONG_ERR: u32 = 1 << 4;
pub const GMR_FS_FRAGMENT: u32 = 1 << 3;
pub const GMR_FS_CRC_ERR: u32 = 1 << 1;
pub const GMR_FS_RX_FF_OV: u32 = 1 << 0;
pub const GMR_FS_ANY_ERR: u32 = GMR_FS_RX_FF_OV
    | GMR_FS_CRC_ERR
    | GMR_FS_FRAGMENT
    | GMR_FS_LONG_ERR
    | GMR_FS_MII_ERR
    | GMR_FS_BAD_FC
    | GMR_FS_UN_SIZE
    | GMR_FS_JABBER;

/// One list element as the 64-bit word written to the ring.
#[must_use]
pub const fn le(addr: u32, length: u16, ctrl: u8, opcode: u8) -> u64 {
    (addr as u64) | ((length as u64) << 32) | ((ctrl as u64) << 48) | ((opcode as u64) << 56)
}

/// A list element read back: (address/status, length, control/css, opcode).
#[must_use]
pub const fn split(word: u64) -> (u32, u16, u8, u8) {
    (word as u32, (word >> 32) as u16, (word >> 48) as u8, (word >> 56) as u8)
}

/// The two elements of one receive buffer (`sky2_rx_add` on a 64-bit
/// kernel): the upper half of the address, then the packet.
#[must_use]
pub const fn rx_buffer(phys: u64, len: u16) -> [u64; 2] {
    [
        le((phys >> 32) as u32, 0, 0, OP_ADDR64 | HW_OWNER),
        le(phys as u32, len, 0, OP_PACKET | HW_OWNER),
    ]
}

/// The element that sets the upper address half of following transmit
/// elements (`OP_ADDR64`).
#[must_use]
pub const fn tx_upper(upper: u32) -> u64 {
    le(upper, 0, 0, OP_ADDR64 | HW_OWNER)
}

/// A single-buffer frame (`OP_PACKET` with `EOP`), no offloads.
#[must_use]
pub const fn tx_packet(phys_low: u32, len: u16) -> u64 {
    le(phys_low, len, EOP, OP_PACKET | HW_OWNER)
}

/// One status element (`sky2_status_le`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// Opcode without the ownership bit.
    pub opcode: u8,
    pub status: u32,
    pub length: u16,
    pub css: u8,
}

/// Decode a status element; `None` while the hardware has not written it
/// (ownership bit clear).
#[must_use]
pub const fn status(word: u64) -> Option<Status> {
    let (status, length, css, opcode) = split(word);
    if opcode & HW_OWNER == 0 {
        return None;
    }
    Some(Status { opcode: opcode & !HW_OWNER, status, length, css })
}

/// What `OP_TXINDEXLE` says: transmit elements done on port 0 (bits 11..0)
/// and port 1 (bits 31..24 + length bits 3..0 as 11..8).
#[must_use]
pub const fn tx_done_index(st: &Status) -> (u16, u16) {
    let p0 = (st.status & 0xfff) as u16;
    let p1 = ((st.status >> 24) & 0xff) as u16 | ((st.length & 0xf) << 8);
    (p0, p1)
}

/// What to do with a received frame (`sky2_receive`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rx {
    /// Good frame of this many bytes.
    Frame(usize),
    /// Bad frame (error bits, truncated): count and drop.
    Error,
    /// Not a frame for the stack (flow control): drop silently.
    Skip,
}

/// Judge an `OP_RXSTAT`: `length` from the DMA, `status` from the MAC.
/// `fe_plus_a0`: FE+ A0 reports bogus status when the lengths differ, and
/// Linux passes such frames up after only marginal checks.
#[must_use]
pub const fn rx_verdict(status: u32, length: u16, fe_plus_a0: bool) -> Rx {
    let count = ((status & GMR_FS_LEN) >> GMR_FS_LEN_SHIFT) as u16;
    if fe_plus_a0 && length != count {
        return Rx::Frame(length as usize);
    }
    if status & GMR_FS_ANY_ERR != 0 {
        return Rx::Error;
    }
    if status & GMR_FS_RX_OK == 0 {
        return Rx::Skip;
    }
    // The DMA length differs from the MAC's: the frame was truncated.
    if length != count {
        return Rx::Error;
    }
    Rx::Frame(length as usize)
}

/// Next index in a ring of `size` (a power of two) elements (`RING_NEXT`).
#[must_use]
pub const fn ring_next(index: u16, size: u16) -> u16 {
    (index + 1) & (size - 1)
}

/// Elements between `from` and `to` going forward in a ring of `size`.
#[must_use]
pub const fn ring_distance(from: u16, to: u16, size: u16) -> u16 {
    to.wrapping_sub(from) & (size - 1)
}

/// Receive buffer length for an MTU (`sky2_get_rx_data_size` without the
/// page fragments): frame + VLAN tag, rounded up to 8.
#[must_use]
pub const fn rx_data_size(mtu: u32) -> u32 {
    (mtu + 14 + 4).next_multiple_of(8)
}

/// `RX_GMF_TR_THR`: the MAC truncates frames longer than the buffer
/// (`sky2_get_rx_threshold`); `None` when it does not fit the 9-bit field
/// and truncation must be off.
#[must_use]
pub const fn rx_truncate_threshold(mtu: u32) -> Option<u16> {
    let t = (rx_data_size(mtu) - 8) / 4;
    if t > 0x1ff { None } else { Some(t as u16) }
}

/// Which transmit buffers the card is done with.
///
/// Frames go out in order, each occupying the ring elements from its start
/// up to (not including) `end`; buffers are handed out in order too, so the
/// tracker is a FIFO of frame ends. `OP_TXINDEXLE` reports the element index
/// the card has finished up to; every frame whose end lies within the
/// distance travelled from the old consumer index is done.
#[derive(Clone, Copy, Debug)]
pub struct TxTracker<const N: usize> {
    ends: [u16; N],
    head: usize,
    count: usize,
    /// Consumer element index.
    cons: u16,
    ring: u16,
}

impl<const N: usize> TxTracker<N> {
    /// A tracker for a ring of `ring` elements that starts consuming at `cons`.
    #[must_use]
    pub const fn new(ring: u16, cons: u16) -> Self {
        Self { ends: [0; N], head: 0, count: 0, cons, ring }
    }

    /// Frames in flight.
    #[must_use]
    pub const fn in_flight(&self) -> usize {
        self.count
    }

    /// Consumer element index: the card is done with everything before it.
    #[must_use]
    pub const fn cons(&self) -> u16 {
        self.cons
    }

    /// Room for one more frame buffer.
    #[must_use]
    pub const fn has_room(&self) -> bool {
        self.count < N
    }

    /// Buffer index the next frame uses.
    #[must_use]
    pub const fn next_buffer(&self) -> usize {
        (self.head + self.count) % N
    }

    /// A frame was queued, ending before element `end`.
    pub fn push(&mut self, end: u16) {
        debug_assert!(self.count < N);
        let at = (self.head + self.count) % N;
        self.ends[at] = end;
        self.count += 1;
    }

    /// The card reports elements done up to `done`: release the frames
    /// behind it. Returns how many were released.
    pub fn complete(&mut self, done: u16) -> usize {
        let travelled = ring_distance(self.cons, done, self.ring);
        let mut released = 0;
        while self.count > 0 {
            let end = self.ends[self.head];
            let to_end = ring_distance(self.cons, end, self.ring);
            if to_end == 0 || to_end > travelled {
                break;
            }
            self.head = (self.head + 1) % N;
            self.count -= 1;
            released += 1;
        }
        self.cons = done;
        released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_layout() {
        let w = le(0x1234_5678, 0x05ea, EOP, OP_PACKET | HW_OWNER);
        assert_eq!(w.to_le_bytes(), [0x78, 0x56, 0x34, 0x12, 0xea, 0x05, 0x80, 0xc1]);
        assert_eq!(split(w), (0x1234_5678, 0x05ea, 0x80, 0xc1));
    }

    #[test]
    fn receive_buffer_takes_two_elements() {
        let [hi, lo] = rx_buffer(0x0000_0001_8000_0800, 1520);
        assert_eq!(split(hi), (1, 0, 0, OP_ADDR64 | HW_OWNER));
        assert_eq!(split(lo), (0x8000_0800, 1520, 0, OP_PACKET | HW_OWNER));
        // Below 4 GiB the upper element still goes out, with zero (as Linux).
        assert_eq!(split(rx_buffer(0x1000, 1520)[0]).0, 0);
    }

    #[test]
    fn transmit_elements() {
        assert_eq!(split(tx_packet(0xdead_0000, 60)), (0xdead_0000, 60, EOP, 0xc1));
        assert_eq!(split(tx_upper(2)), (2, 0, 0, 0xa1));
    }

    #[test]
    fn status_elements() {
        assert_eq!(status(0), None);
        // RXSTAT: 60-byte frame, RX_OK, length 60.
        let word = le((60 << 16) | GMR_FS_RX_OK, 60, 0, OP_RXSTAT | HW_OWNER);
        let st = status(word).unwrap();
        assert_eq!(st.opcode, OP_RXSTAT);
        assert_eq!(rx_verdict(st.status, st.length, false), Rx::Frame(60));
        // TXINDEXLE: port 0 done up to 0x123, port 1 up to 0x245.
        let st = status(le(0x4500_0123, 0x0002, 0, OP_TXINDEXLE | HW_OWNER)).unwrap();
        assert_eq!(tx_done_index(&st), (0x123, 0x245));
    }

    #[test]
    fn receive_verdicts() {
        let ok = (1514 << 16) | GMR_FS_RX_OK;
        assert_eq!(rx_verdict(ok, 1514, false), Rx::Frame(1514));
        assert_eq!(rx_verdict(ok | GMR_FS_CRC_ERR, 1514, false), Rx::Error);
        assert_eq!(rx_verdict(ok | GMR_FS_RX_FF_OV, 1514, false), Rx::Error);
        // Truncated: the DMA saw less than the MAC.
        assert_eq!(rx_verdict(ok, 1500, false), Rx::Error);
        // Pause frame: not RX_OK, no error.
        assert_eq!(rx_verdict(64 << 16, 64, false), Rx::Skip);
        // FE+ A0 quirk: mismatching lengths pass.
        assert_eq!(rx_verdict(0, 98, true), Rx::Frame(98));
        assert_eq!(GMR_FS_ANY_ERR, 0x187b);
    }

    #[test]
    fn rings() {
        assert_eq!(ring_next(255, 256), 0);
        assert_eq!(ring_next(7, 256), 8);
        assert_eq!(ring_distance(250, 4, 256), 10);
        assert_eq!(ring_distance(4, 4, 256), 0);
        assert_eq!(rx_data_size(1500), 1520);
        assert_eq!(rx_truncate_threshold(1500), Some(378));
        assert_eq!(rx_truncate_threshold(9000), None);
    }

    #[test]
    fn transmit_tracker_wraps() {
        let mut t: TxTracker<4> = TxTracker::new(16, 1);
        // Element 0 holds the initial ADDR64; frames at 1, 2, then 3..5.
        assert_eq!(t.next_buffer(), 0);
        t.push(2);
        t.push(3);
        t.push(5);
        assert_eq!(t.in_flight(), 3);
        assert_eq!(t.complete(3), 2);
        assert_eq!(t.in_flight(), 1);
        // A report that did not move releases nothing.
        assert_eq!(t.complete(3), 0);
        assert_eq!(t.next_buffer(), 3);
        // Wrap around the 16-element ring.
        t.push(15);
        t.push(1);
        assert!(!t.has_room() || t.in_flight() == 3);
        assert_eq!(t.complete(15), 2);
        assert_eq!(t.complete(1), 1);
        assert_eq!(t.in_flight(), 0);
        assert_eq!(t.complete(1), 0);
    }

    #[test]
    fn transmit_tracker_full() {
        let mut t: TxTracker<2> = TxTracker::new(8, 0);
        t.push(1);
        t.push(2);
        assert!(!t.has_room());
        assert_eq!(t.complete(1), 1);
        assert!(t.has_room());
        assert_eq!(t.next_buffer(), 0);
    }
}
