//! The four structures the chip and the host share in host memory, as the
//! little-endian 32-bit words the chip writes with Linux's swap settings
//! (`GRC_MODE_WSWAP_DATA | BSWAP_DATA | WSWAP_NONFRM_DATA`):
//!
//! * the **send ring** of 16-byte `tg3_tx_buffer_desc` (512 entries,
//!   fixed by the chip; the host produces, the status block says how far the
//!   chip consumed);
//! * the **standard receive producer ring** of 32-byte
//!   `tg3_rx_buffer_desc` (512 or 2048 entries) — empty buffers posted by the
//!   host, tagged with an opaque index the chip hands back;
//! * the **receive return ring** of the same 32-byte descriptors (512, 1024
//!   or 4096 entries) — filled frames, produced by the chip;
//! * the **status block** (`tg3_hw_status`, 80 bytes): status flags, the
//!   status tag of tagged-status interrupts and the ring indices.
//!
//! The jumbo ring is not used (frames of 1514 bytes fit the standard one).

/// Bytes of a send descriptor.
pub const TX_DESC: usize = 16;
/// Bytes of a receive (producer or return) descriptor.
pub const RX_DESC: usize = 32;
/// Entries of the send ring (`TG3_TX_RING_SIZE`).
pub const TX_RING: usize = 512;
/// Bytes of the status block (`TG3_HW_STATUS_SIZE`).
pub const STATUS_SIZE: usize = 0x50;
/// The DMA length given to each standard buffer (`TG3_RX_STD_DMA_SZ`).
pub const RX_DMA_SIZE: u32 = 1536;
/// Ethernet frames shorter than this are padded with zeros by the driver.
pub const MIN_FRAME: usize = 60;
/// The frame check sequence the chip leaves at the end of a frame.
pub const FCS: usize = 4;

pub const TXD_FLAG_END: u32 = 0x0004;
pub const TXD_LEN_SHIFT: u32 = 16;

pub const RXD_IDX_MASK: u32 = 0xffff_0000;
pub const RXD_IDX_SHIFT: u32 = 16;
pub const RXD_LEN_MASK: u32 = 0x0000_ffff;
pub const RXD_FLAG_END: u32 = 0x0004;
pub const RXD_FLAG_ERROR: u32 = 0x0400;
pub const RXD_ERR_BAD_CRC: u32 = 0x0001_0000;
pub const RXD_ERR_COLLISION: u32 = 0x0002_0000;
pub const RXD_ERR_LINK_LOST: u32 = 0x0004_0000;
pub const RXD_ERR_PHY_DECODE: u32 = 0x0008_0000;
pub const RXD_ERR_MAC_ABRT: u32 = 0x0020_0000;
pub const RXD_ERR_TOO_SMALL: u32 = 0x0040_0000;
pub const RXD_ERR_NO_RESOURCES: u32 = 0x0080_0000;
pub const RXD_ERR_HUGE_FRAME: u32 = 0x0100_0000;
/// `RXD_ERR_MASK` (the odd-nibble MII error is not one of them).
pub const RXD_ERR_MASK: u32 = RXD_ERR_BAD_CRC
    | RXD_ERR_COLLISION
    | RXD_ERR_LINK_LOST
    | RXD_ERR_PHY_DECODE
    | RXD_ERR_MAC_ABRT
    | RXD_ERR_TOO_SMALL
    | RXD_ERR_NO_RESOURCES
    | RXD_ERR_HUGE_FRAME;
pub const RXD_OPAQUE_INDEX_MASK: u32 = 0x0000_ffff;
pub const RXD_OPAQUE_RING_STD: u32 = 0x0001_0000;
pub const RXD_OPAQUE_RING_MASK: u32 = 0x0007_0000;

pub const SD_STATUS_UPDATED: u32 = 0x0000_0001;
pub const SD_STATUS_LINK_CHG: u32 = 0x0000_0002;
pub const SD_STATUS_ERROR: u32 = 0x0000_0004;

/// A send descriptor for one frame in one buffer:
/// `addr_hi, addr_lo, len_flags, vlan_tag`.
#[must_use]
pub const fn tx_desc(phys: u64, len: usize) -> [u32; 4] {
    [(phys >> 32) as u32, phys as u32, ((len as u32) << TXD_LEN_SHIFT) | TXD_FLAG_END, 0]
}

/// A standard receive descriptor (`tg3_rx_prodring_init` +
/// `tg3_alloc_rx_data`): buffer address, DMA length, `END`, the opaque
/// "standard ring, slot `slot`".
#[must_use]
pub const fn rx_std_desc(phys: u64, slot: usize) -> [u32; 8] {
    [
        (phys >> 32) as u32,
        phys as u32,
        RX_DMA_SIZE,
        RXD_FLAG_END,
        0,
        0,
        0,
        RXD_OPAQUE_RING_STD | (slot as u32 & RXD_OPAQUE_INDEX_MASK),
    ]
}

/// What one entry of the return ring says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Returned {
    /// A good frame of `len` bytes (FCS removed) in standard slot `slot`.
    Frame { slot: usize, len: usize },
    /// The frame in standard slot `slot` is bad (CRC, collision, too long…)
    /// or longer than the caller's buffer; the buffer goes back as it is.
    Dropped { slot: usize, errors: u32 },
    /// Not from the standard ring (the jumbo and mini rings are not used).
    Foreign,
}

/// Decode a return ring entry (`tg3_rx`); `max` is the longest frame the
/// caller takes.
#[must_use]
pub const fn returned(desc: [u32; 8], max: usize) -> Returned {
    let opaque = desc[7];
    if opaque & RXD_OPAQUE_RING_MASK != RXD_OPAQUE_RING_STD {
        return Returned::Foreign;
    }
    let slot = (opaque & RXD_OPAQUE_INDEX_MASK) as usize;
    let errors = desc[5] & RXD_ERR_MASK;
    let wire = (desc[2] & RXD_LEN_MASK) as usize;
    if errors != 0 || wire <= FCS || wire - FCS > max {
        return Returned::Dropped { slot, errors };
    }
    Returned::Frame { slot, len: wire - FCS }
}

/// The parts of the status block the driver reads, from its first five
/// words (LE layout of `tg3_hw_status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub flags: u32,
    pub tag: u32,
    /// How far the chip consumed the standard ring.
    pub rx_std_consumer: u16,
    /// How far the chip filled return ring 0.
    pub rx_return_producer: u16,
    /// How far the chip sent from send ring 0.
    pub tx_consumer: u16,
}

#[must_use]
pub const fn status(words: [u32; 5]) -> Status {
    Status {
        flags: words[0],
        tag: words[1],
        rx_std_consumer: (words[2] >> 16) as u16,
        rx_return_producer: words[4] as u16,
        tx_consumer: (words[4] >> 16) as u16,
    }
}

/// The interrupt mailbox value that re-arms the interrupt after the host
/// has seen the status block of `tag` (tagged status).
#[must_use]
pub const fn rearm(tag: u32) -> u32 {
    (tag & 0xff) << 24
}

/// Frames in flight on the send ring between the host's producer and the
/// chip's consumer.
#[must_use]
pub const fn tx_in_flight(producer: usize, consumer: usize) -> usize {
    (producer + TX_RING - consumer) % TX_RING
}

/// The next index of a ring of `size` entries (a power of two).
#[must_use]
pub const fn next(index: usize, size: usize) -> usize {
    (index + 1) & (size - 1)
}

/// The length the chip is given for a frame: at least [`MIN_FRAME`].
#[must_use]
pub const fn padded(len: usize) -> usize {
    if len < MIN_FRAME { MIN_FRAME } else { len }
}

/// The words of a ring control block in NIC SRAM / the receive BD
/// initiator: host address high, low, `maxlen_flags`.
#[must_use]
pub const fn bdinfo(phys: u64, maxlen_flags: u32) -> [u32; 3] {
    [(phys >> 32) as u32, phys as u32, maxlen_flags]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_descriptor() {
        let d = tx_desc(0x0000_0001_2345_6800, 60);
        assert_eq!(d, [0x1, 0x2345_6800, (60 << 16) | 4, 0]);
        assert_eq!(padded(14), 60);
        assert_eq!(padded(1514), 1514);
    }

    #[test]
    fn standard_descriptor() {
        let d = rx_std_desc(0x8_0000_1000, 511);
        assert_eq!(d[0], 0x8);
        assert_eq!(d[1], 0x1000);
        assert_eq!(d[2], 1536);
        assert_eq!(d[3], RXD_FLAG_END);
        assert_eq!(d[7], 0x0001_01ff);
    }

    #[test]
    fn return_descriptor() {
        let mut d = [0u32; 8];
        // 64-byte frame on the wire in slot 7.
        d[2] = (7 << 16) | 64;
        d[7] = RXD_OPAQUE_RING_STD | 7;
        assert_eq!(returned(d, 1514), Returned::Frame { slot: 7, len: 60 });
        // A full frame with FCS.
        d[2] = 1518;
        assert_eq!(returned(d, 1514), Returned::Frame { slot: 7, len: 1514 });
        // A VLAN-tagged full frame is longer than the stack takes.
        d[2] = 1522;
        assert_eq!(returned(d, 1514), Returned::Dropped { slot: 7, errors: 0 });
        // CRC error.
        d[2] = 100;
        d[5] = RXD_ERR_BAD_CRC | 0x0000_0123;
        assert_eq!(returned(d, 1514), Returned::Dropped { slot: 7, errors: RXD_ERR_BAD_CRC });
        // The odd-nibble bit alone is not an error.
        d[5] = 0x0010_0000;
        assert_eq!(returned(d, 1514), Returned::Frame { slot: 7, len: 96 });
        // Runt shorter than the FCS.
        d[5] = 0;
        d[2] = 3;
        assert_eq!(returned(d, 1514), Returned::Dropped { slot: 7, errors: 0 });
        // Jumbo ring.
        d[7] = 0x0002_0007;
        assert_eq!(returned(d, 1514), Returned::Foreign);
    }

    #[test]
    fn status_block() {
        let s = status([SD_STATUS_UPDATED | SD_STATUS_LINK_CHG, 0x17, 0x0042_0000, 0, 0x0005_00c8]);
        assert_eq!(s.flags & SD_STATUS_LINK_CHG, SD_STATUS_LINK_CHG);
        assert_eq!(s.tag, 0x17);
        assert_eq!(s.rx_std_consumer, 0x42);
        assert_eq!(s.rx_return_producer, 200);
        assert_eq!(s.tx_consumer, 5);
        assert_eq!(rearm(0x17), 0x1700_0000);
        assert_eq!(rearm(0x1ff), 0xff00_0000);
    }

    #[test]
    fn rings_wrap() {
        assert_eq!(tx_in_flight(5, 5), 0);
        assert_eq!(tx_in_flight(3, 510), 5);
        assert_eq!(tx_in_flight(511, 0), 511);
        assert_eq!(next(511, 512), 0);
        assert_eq!(next(4095, 4096), 0);
        assert_eq!(next(7, 1024), 8);
        assert_eq!(bdinfo(0x1_8000_0000, 512 << 16), [1, 0x8000_0000, 0x0200_0000]);
    }
}
