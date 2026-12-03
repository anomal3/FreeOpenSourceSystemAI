//! Descriptors of both generations (A2 keeps the A1 format: `hw_atl2`
//! uses the `hw_atl_b0` ring functions) and how a ring turns.
//!
//! Every descriptor is 16 bytes, two little-endian `u64` words:
//! * transmit (`hw_atl_txd_s`): buffer address; `ctl` (low half of word 1:
//!   type 2:0, buffer length 19:4, DD 20, EOP 21, commands 29:22) and
//!   `ctl2` (high half: payload length 31:14);
//! * receive, as given (`hw_atl_rxd_s`): buffer address, header address 0;
//! * receive, as written back (`hw_atl_rxd_wb_s`): word 0 = `type` (low
//!   32 bits: RSS type, packet type, DMA error bit 12) and RSS hash; word 1
//!   = `status` (15:0: DD 0, EOP 1, MAC/IP/L4 status 5:2, RSC count 15:12),
//!   `pkt_len` (31:16), next descriptor (47:32), VLAN (63:48).

/// Bytes per descriptor (`HW_ATL_B0_TXD_SIZE`, `HW_ATL_B0_RXD_SIZE`).
pub const DESC_SIZE: usize = 16;
/// Receive buffer: 2 KiB, programmed in KiB (`frame_max / 1024`).
pub const RX_BUFFER: usize = 2048;
/// Smallest frame the driver sends (without FCS): shorter ones are padded.
pub const MIN_FRAME: usize = 60;

// `ctl` bits (`HW_ATL_B0_TXD_CTL_*`).
pub const TXD_TYPE_TXD: u32 = 0x0000_0001;
pub const TXD_BLEN: u32 = 0x000F_FFF0;
pub const TXD_DD: u32 = 0x0010_0000;
pub const TXD_EOP: u32 = 0x0020_0000;
/// `HW_ATL_B0_TXD_CTL_CMD_WB`: write the descriptor back when sent.
pub const TXD_CMD_WB: u32 = 1 << 27;
/// `ctl2` payload length (`HW_ATL_B0_TXD_CTL2_LEN`), shifted by 14.
pub const TXD_CTL2_LEN: u32 = 0xFFFF_C000;

// Write-back status (`HW_ATL_B0_RXD_WB_STAT2_*`).
pub const RXD_DD: u16 = 0x0001;
pub const RXD_EOP: u16 = 0x0002;
/// MAC error (`rx_stat` bit 0 = status bit 2).
pub const RXD_MAC_ERR: u16 = 0x0004;
/// DMA error in the `type` word.
pub const RXD_TYPE_DMA_ERR: u32 = 0x1000;

/// A one-buffer frame: `[buffer address, ctl | ctl2 << 32]`.
#[must_use]
pub const fn tx_frame(phys: u64, len: usize) -> [u64; 2] {
    let len = len as u32;
    let ctl = TXD_TYPE_TXD | ((len << 4) & TXD_BLEN) | TXD_EOP | TXD_CMD_WB;
    let ctl2 = (len << 14) & TXD_CTL2_LEN;
    [phys, ctl as u64 | ((ctl2 as u64) << 32)]
}

/// Has the card written this transmit descriptor back (sent it).
#[must_use]
pub const fn tx_done(word1: u64) -> bool {
    word1 as u32 & TXD_DD != 0
}

/// A receive descriptor handed to the card.
#[must_use]
pub const fn rx_give(phys: u64) -> [u64; 2] {
    [phys, 0]
}

/// What a receive descriptor holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rx {
    /// Still the card's (DD clear).
    Empty,
    /// A whole frame of this many bytes (no FCS: the MAC strips it).
    Frame(usize),
    /// A piece of a frame longer than one buffer (jumbo, not used).
    Piece,
    /// A frame the card marked bad (MAC or DMA error) or of an impossible
    /// length.
    Bad,
}

/// Decode a written-back receive descriptor (`hw_atl_b0_hw_ring_rx_receive`).
#[must_use]
pub fn rx_status(word0: u64, word1: u64, max: usize) -> Rx {
    let status = word1 as u16;
    if status & RXD_DD == 0 {
        return Rx::Empty;
    }
    if status & RXD_EOP == 0 {
        return Rx::Piece;
    }
    if status & RXD_MAC_ERR != 0 || (word0 as u32) & RXD_TYPE_DMA_ERR != 0 {
        return Rx::Bad;
    }
    // `pkt_len % frame_max`, 0 meaning a full buffer (Linux).
    let len = usize::from((word1 >> 16) as u16) % RX_BUFFER;
    let len = if len == 0 { RX_BUFFER } else { len };
    if len < 14 || len > max {
        return Rx::Bad;
    }
    Rx::Frame(len)
}

/// Next index of a ring.
#[must_use]
pub const fn next(index: usize, size: usize) -> usize {
    if index + 1 == size { 0 } else { index + 1 }
}

/// Transmit descriptors still free: the card owns `head..tail`, one slot
/// stays empty so that a full ring is not mistaken for an empty one.
#[must_use]
pub const fn tx_free(head: usize, tail: usize, size: usize) -> usize {
    let used = (tail + size - head) % size;
    size - 1 - used
}

/// Ring length for the control register (`size / 8` in the field at 12:3).
#[must_use]
pub const fn ring_len_field(size: usize) -> u32 {
    (size / 8) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transmit_descriptor() {
        let [addr, w] = tx_frame(0x1_2345_6000, 60);
        assert_eq!(addr, 0x1_2345_6000);
        let ctl = w as u32;
        let ctl2 = (w >> 32) as u32;
        assert_eq!(ctl & 7, 1);
        assert_eq!((ctl & TXD_BLEN) >> 4, 60);
        assert!(ctl & TXD_EOP != 0 && ctl & TXD_CMD_WB != 0 && ctl & TXD_DD == 0);
        assert_eq!(ctl2 >> 14, 60);
        assert_eq!(ctl2 & 0x3FFF, 0);
        // 1514 bytes: 0x5EA << 4 and << 14.
        let [_, w] = tx_frame(0, 1514);
        assert_eq!(w as u32, 0x0820_5EA1);
        assert_eq!((w >> 32) as u32, 1514 << 14);
        assert!(!tx_done(w));
        assert!(tx_done(w | u64::from(TXD_DD)));
    }

    #[test]
    fn receive_writeback() {
        let wb = |status: u16, len: u16| u64::from(status) | (u64::from(len) << 16) | (7u64 << 32);
        assert_eq!(rx_status(0, 0, 1514), Rx::Empty);
        // The address the card was given is still in word 0, word 1 = 0.
        assert_eq!(rx_status(0x8000_0000, 0, 1514), Rx::Empty);
        assert_eq!(rx_status(0, wb(RXD_DD | RXD_EOP, 64), 1514), Rx::Frame(64));
        assert_eq!(rx_status(0, wb(RXD_DD | RXD_EOP, 1514), 1514), Rx::Frame(1514));
        assert_eq!(rx_status(0, wb(RXD_DD | RXD_EOP, 1518), 1514), Rx::Bad);
        assert_eq!(rx_status(0, wb(RXD_DD, 2048), 1514), Rx::Piece);
        assert_eq!(rx_status(0, wb(RXD_DD | RXD_EOP | RXD_MAC_ERR, 64), 1514), Rx::Bad);
        assert_eq!(rx_status(u64::from(RXD_TYPE_DMA_ERR), wb(RXD_DD | RXD_EOP, 64), 1514), Rx::Bad);
        // IP/L4 checksum status bits are not errors for us (offload off).
        assert_eq!(rx_status(0, wb(RXD_DD | RXD_EOP | 0x0018, 100), 1514), Rx::Frame(100));
        assert_eq!(rx_status(0, wb(RXD_DD | RXD_EOP, 10), 1514), Rx::Bad);
        assert_eq!(rx_give(0x1000), [0x1000, 0]);
    }

    #[test]
    fn ring_math() {
        assert_eq!(next(0, 64), 1);
        assert_eq!(next(63, 64), 0);
        assert_eq!(tx_free(0, 0, 64), 63);
        assert_eq!(tx_free(0, 63, 64), 0);
        assert_eq!(tx_free(10, 9, 64), 0);
        assert_eq!(tx_free(10, 12, 64), 61);
        assert_eq!(tx_free(60, 2, 64), 57);
        assert_eq!(ring_len_field(256), 32);
        assert_eq!(crate::regs::with_field(0, crate::regs::RING_LEN, ring_len_field(64)), 64);
    }
}
