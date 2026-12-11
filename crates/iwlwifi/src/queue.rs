//! What the host and the device exchange through DRAM: transmit frame
//! descriptors (TFD) and their byte-count table, command headers, receive
//! buffer descriptors, the RX status word and the packets inside a receive
//! buffer (Linux `iwl-fh.h`, `pcie/internal.h`, `fw/api/cmdhdr.h`).
//!
//! # Gen2 transmit queue
//!
//! A ring of 256-byte TFDs (`iwl_tfh_tfd`): a count and up to 25 buffers
//! (`iwl_tfh_tb`: 16-bit length, 64-bit address, unaligned). The first buffer
//! of every TFD is 20 bytes the device reads before the rest (the start of
//! the command or of the TX command); Linux keeps them in a separate array of
//! 64-byte slots, and so do we. Beside the ring is a byte-count table the
//! scheduler reads: per TFD the length and how many 64-byte chunks of the TFD
//! itself to fetch. The write index goes to `HBUS_TARG_WRPTR` as
//! `index | queue << 16`.
//!
//! # Gen2 receive queue
//!
//! Three arrays: free buffer descriptors the host fills (an address and a
//! buffer ID), used descriptors the device fills (the ID of a buffer it
//! closed) and a status word with the count of closed buffers. The host walks
//! used descriptors from its read index to the closed count, then refills the
//! free ring and moves its write index (a multiple of 8) through
//! `RFH_Q_FRBDCB_WIDX_TRG`.

/// Size of a gen2 TFD.
pub const TFH_TFD_SIZE: usize = 256;
/// Buffers in a gen2 TFD.
pub const TFH_NUM_TBS: usize = 25;
/// Size of a gen1 TFD (`iwl_tfd`).
pub const TFD_SIZE: usize = 128;
/// Buffers in a gen1 TFD.
pub const NUM_OF_TBS: usize = 20;
/// Bytes of the first buffer (`IWL_FIRST_TB_SIZE`).
pub const FIRST_TB_SIZE: usize = 20;
/// Slot size of the first-buffer array (`IWL_FIRST_TB_SIZE_ALIGN`).
pub const FIRST_TB_SLOT: usize = 64;
/// Command queue entries (`IWL_CMD_QUEUE_SIZE`).
pub const CMD_QUEUE_SIZE: usize = 32;
/// The command queue number (DQA: queue 0).
pub const CMD_QUEUE: u16 = 0;

/// `TFD_QUEUE_CB_SIZE`: log2 of the ring size minus 3.
#[must_use]
pub const fn tfd_queue_cb_size(entries: usize) -> u32 {
    entries.trailing_zeros() - 3
}

/// `RX_QUEUE_CB_SIZE`: log2 of the ring size.
#[must_use]
pub const fn rx_queue_cb_size(entries: usize) -> u32 {
    entries.trailing_zeros()
}

/// Clear a gen2 TFD and fill its buffers. Returns the number written.
pub fn tfh_tfd(tfd: &mut [u8; TFH_TFD_SIZE], buffers: &[(u64, u16)]) -> usize {
    tfd.fill(0);
    let n = buffers.len().min(TFH_NUM_TBS);
    tfd[0..2].copy_from_slice(&(n as u16).to_le_bytes());
    for (i, &(addr, len)) in buffers.iter().take(n).enumerate() {
        let at = 2 + i * 10;
        tfd[at..at + 2].copy_from_slice(&len.to_le_bytes());
        tfd[at + 2..at + 10].copy_from_slice(&addr.to_le_bytes());
    }
    n
}

/// Read back a gen2 TFD (for tests and dumps).
#[must_use]
pub fn tfh_tfd_buffers(tfd: &[u8; TFH_TFD_SIZE]) -> alloc::vec::Vec<(u64, u16)> {
    let n = usize::from(u16::from_le_bytes([tfd[0], tfd[1]])).min(TFH_NUM_TBS);
    (0..n)
        .map(|i| {
            let at = 2 + i * 10;
            let len = u16::from_le_bytes([tfd[at], tfd[at + 1]]);
            let mut a = [0u8; 8];
            a.copy_from_slice(&tfd[at + 2..at + 10]);
            (u64::from_le_bytes(a), len)
        })
        .collect()
}

/// Fill a gen1 TFD (`iwl_tfd`: 3 reserved bytes, count, 20 × {lo32, hi4|len12<<4}).
pub fn gen1_tfd(tfd: &mut [u8; TFD_SIZE], buffers: &[(u64, u16)]) -> usize {
    tfd.fill(0);
    let n = buffers.len().min(NUM_OF_TBS);
    tfd[3] = n as u8;
    for (i, &(addr, len)) in buffers.iter().take(n).enumerate() {
        let at = 4 + i * 6;
        tfd[at..at + 4].copy_from_slice(&(addr as u32).to_le_bytes());
        let hi = ((addr >> 32) & 0xF) as u16 | (len << 4);
        tfd[at + 4..at + 6].copy_from_slice(&hi.to_le_bytes());
    }
    n
}

/// Byte-count table entry of a gen2 queue.
///
/// 22000: length in dwords, fetch chunks above bit 12; AX210: length in
/// bytes, chunks above bit 14 (`iwl_pcie_gen2_update_byte_tbl`). The chunk
/// count is the 64-byte pieces of the filled part of the TFD, minus one.
#[must_use]
pub const fn bc_entry(ax210: bool, byte_count: u16, num_tbs: usize) -> u16 {
    let filled = 2 + num_tbs * 10;
    let chunks = (filled.div_ceil(64) - 1) as u16;
    if ax210 { (byte_count & 0x3FFF) | (chunks << 14) } else { (byte_count.div_ceil(4) & 0xFFF) | (chunks << 12) }
}

/// Bytes of a gen2 byte-count table: 22000 keeps 320 16-bit entries
/// (`iwlagn_scd_bc_tbl`), AX210 1024 (`TFD_QUEUE_BC_SIZE_GEN3_AX210`).
#[must_use]
pub const fn bc_table_bytes(ax210: bool) -> usize {
    if ax210 { 1024 * 2 } else { 320 * 2 }
}

// ---------------------------------------------------------------------------
// Command headers and sequence numbers
// ---------------------------------------------------------------------------

/// Sequence word of a command: queue in bits 8–12, index in 0–7.
#[must_use]
pub const fn sequence(queue: u16, index: u16) -> u16 {
    ((queue & 0x1f) << 8) | (index & 0xff)
}

/// Bit 15 of the sequence: the packet is a notification, not a response.
pub const SEQ_RX_FRAME: u16 = 0x8000;

/// Wide command header (`iwl_cmd_header_wide`, 8 bytes): opcode, group,
/// sequence, payload length, reserved, version.
#[must_use]
pub fn wide_header(group: u8, cmd: u8, seq: u16, len: u16, version: u8) -> [u8; 8] {
    let s = seq.to_le_bytes();
    let l = len.to_le_bytes();
    [cmd, group, s[0], s[1], l[0], l[1], 0, version]
}

/// Short header (`iwl_cmd_header`, 4 bytes) of gen1 group-0 commands.
#[must_use]
pub fn short_header(cmd: u8, seq: u16) -> [u8; 4] {
    let s = seq.to_le_bytes();
    [cmd, 0, s[0], s[1]]
}

// ---------------------------------------------------------------------------
// RX buffers and packets
// ---------------------------------------------------------------------------

/// Receive buffer size used by this driver (`IWL_AMSDU_4K`).
pub const RB_SIZE: usize = 4096;
/// `FH_RSCSR_FRAME_SIZE_MSK`.
pub const FRAME_SIZE_MSK: u32 = 0x3FFF;
/// `FH_RSCSR_FRAME_INVALID`: end of the packets in a buffer.
pub const FRAME_INVALID: u32 = 0x5555_0000;
/// Packets in a buffer start on 64-byte boundaries.
pub const FRAME_ALIGN: usize = 0x40;

/// Free descriptor of the 9000/22000 multi-queue RX: address | buffer ID (the
/// address is 4 KiB aligned, so the low 12 bits are free).
#[must_use]
pub const fn free_bd_mq(addr: u64, vid: u16) -> u64 {
    addr | (vid as u64 & 0xFFF)
}

/// Free descriptor of the AX210 (`iwl_rx_transfer_desc`, 16 bytes).
#[must_use]
pub fn free_bd_ax210(addr: u64, vid: u16) -> [u8; 16] {
    let mut d = [0u8; 16];
    d[0..2].copy_from_slice(&vid.to_le_bytes());
    d[8..16].copy_from_slice(&addr.to_le_bytes());
    d
}

/// Size of a used (completion) descriptor.
#[must_use]
pub const fn used_bd_size(ax210: bool) -> usize {
    if ax210 { 32 } else { 4 }
}

/// Buffer ID in a used descriptor: AX210 `iwl_rx_completion_desc.rbid` at
/// byte 4, else the low 12 bits of a 32-bit word.
#[must_use]
pub fn used_bd_vid(ax210: bool, desc: &[u8]) -> u16 {
    if ax210 {
        u16::from_le_bytes([desc[4], desc[5]])
    } else {
        (u32::from_le_bytes([desc[0], desc[1], desc[2], desc[3]]) & 0x0FFF) as u16
    }
}

/// Closed-buffer count from the status area: AX210 a bare 16-bit word, else
/// `iwl_rb_status.closed_rb_num` & 0xFFF.
#[must_use]
pub fn closed_rb(ax210: bool, status: &[u8]) -> u16 {
    let raw = u16::from_le_bytes([status[0], status[1]]);
    if ax210 { raw } else { raw & 0xFFF }
}

/// Size of the RX status area.
#[must_use]
pub const fn rb_status_size(ax210: bool) -> usize {
    if ax210 { 2 } else { 12 }
}

/// One packet in a receive buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet<'a> {
    pub cmd: u8,
    pub group: u8,
    pub sequence: u16,
    /// Payload after the 4-byte header.
    pub data: &'a [u8],
    /// RX queue bits of `len_n_flags`.
    pub queue: u8,
}

impl Packet<'_> {
    /// A notification (not a response to one of our commands).
    #[must_use]
    pub const fn is_notification(&self) -> bool {
        self.sequence & SEQ_RX_FRAME != 0
    }

    /// Index in the command queue this answers.
    #[must_use]
    pub const fn index(&self) -> u16 {
        self.sequence & 0xff
    }

    /// Queue this answers.
    #[must_use]
    pub const fn queue_of(&self) -> u16 {
        (self.sequence >> 8) & 0x1f
    }
}

/// The packets in one receive buffer (`iwl_pcie_rx_handle_rb`).
pub fn packets(buffer: &[u8]) -> impl Iterator<Item = Packet<'_>> {
    let mut offset = 0usize;
    core::iter::from_fn(move || {
        if offset + 8 >= buffer.len() {
            return None;
        }
        let word = u32::from_le_bytes(buffer[offset..offset + 4].try_into().ok()?);
        if word == FRAME_INVALID {
            return None;
        }
        let len = (word & FRAME_SIZE_MSK) as usize;
        // `len` counts the header and payload; plus the word itself.
        let total = len + 4;
        if len < 4 || offset + total > buffer.len() {
            return None;
        }
        let hdr = &buffer[offset + 4..offset + 8];
        let packet = Packet {
            cmd: hdr[0],
            group: hdr[1],
            sequence: u16::from_le_bytes([hdr[2], hdr[3]]),
            data: &buffer[offset + 8..offset + total],
            queue: ((word >> 16) & 0x3F) as u8,
        };
        offset += total.div_ceil(FRAME_ALIGN) * FRAME_ALIGN;
        Some(packet)
    })
}

/// Index arithmetic of the receive ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RxRing {
    /// Descriptors in the ring (power of two).
    pub size: u16,
    /// Next used descriptor to look at.
    pub read: u16,
    /// Next free descriptor to fill.
    pub write: u16,
}

impl RxRing {
    #[must_use]
    pub const fn new(size: u16) -> Self {
        Self { size, read: 0, write: 0 }
    }

    /// Used descriptors closed by the device and not handled yet, given the
    /// closed count from the status area.
    #[must_use]
    pub const fn pending(&self, closed: u16) -> u16 {
        (closed.wrapping_sub(self.read)) & (self.size - 1)
    }

    /// Step the read index.
    pub fn advance_read(&mut self) {
        self.read = (self.read + 1) & (self.size - 1);
    }

    /// Slot for the next free descriptor; steps the write index.
    pub fn take_write(&mut self) -> u16 {
        let at = self.write;
        self.write = (self.write + 1) & (self.size - 1);
        at
    }

    /// The write index the device is told: a multiple of 8.
    #[must_use]
    pub const fn write_actual(&self) -> u16 {
        self.write & !7
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tfh_layout() {
        let mut tfd = [0xAAu8; TFH_TFD_SIZE];
        let n = tfh_tfd(&mut tfd, &[(0x1_2345_6780, 20), (0xFFFF_0000, 300)]);
        assert_eq!(n, 2);
        assert_eq!(&tfd[0..2], &[2, 0]);
        // tb_len then the unaligned address.
        assert_eq!(&tfd[2..12], &[20, 0, 0x80, 0x67, 0x45, 0x23, 0x01, 0, 0, 0]);
        assert_eq!(&tfd[12..14], &[0x2c, 0x01]);
        assert_eq!(tfh_tfd_buffers(&tfd), alloc::vec![(0x1_2345_6780, 20), (0xFFFF_0000, 300)]);
        assert!(tfd[22..].iter().all(|&b| b == 0));
    }

    #[test]
    fn gen1_tfd_layout() {
        let mut tfd = [0u8; TFD_SIZE];
        gen1_tfd(&mut tfd, &[(0x3_1234_5678, 0x123)]);
        assert_eq!(tfd[3], 1);
        assert_eq!(&tfd[4..8], &[0x78, 0x56, 0x34, 0x12]);
        // hi_n_len = 3 | 0x123 << 4 = 0x1233
        assert_eq!(&tfd[8..10], &[0x33, 0x12]);
    }

    #[test]
    fn byte_counts() {
        // One TB: 12 filled bytes -> 1 chunk -> field 0.
        assert_eq!(bc_entry(false, 100, 1), 25);
        assert_eq!(bc_entry(true, 100, 1), 100);
        // Seven TBs: 72 bytes -> 2 chunks -> field 1.
        assert_eq!(bc_entry(false, 8, 7), 2 | (1 << 12));
        assert_eq!(bc_entry(true, 8, 7), 8 | (1 << 14));
        assert_eq!(tfd_queue_cb_size(32), 2);
        assert_eq!(tfd_queue_cb_size(256), 5);
        assert_eq!(rx_queue_cb_size(512), 9);
    }

    #[test]
    fn headers() {
        assert_eq!(sequence(0, 5), 5);
        assert_eq!(sequence(4, 0x1ff), 0x04ff);
        // INIT_EXTENDED_CFG_CMD: group 2, cmd 3, seq 0x0001, 4 bytes, v1.
        assert_eq!(wide_header(2, 3, 1, 4, 1), [3, 2, 1, 0, 4, 0, 0, 1]);
        assert_eq!(short_header(0x98, 0x0102), [0x98, 0, 2, 1]);
    }

    #[test]
    fn packets_in_a_buffer() {
        let mut rb = alloc::vec![0u8; RB_SIZE];
        // First: ALIVE (cmd 1), notification, 8 bytes of data: len = 4 + 8.
        rb[0..4].copy_from_slice(&(12u32 | (0 << 16)).to_le_bytes());
        rb[4..8].copy_from_slice(&[1, 0, 0x00, 0x80]);
        rb[8..16].copy_from_slice(&[0xFE, 0xCA, 0, 0, 1, 2, 3, 4]);
        // Second at 64: response to queue 0 index 3, 2 bytes.
        rb[64..68].copy_from_slice(&6u32.to_le_bytes());
        rb[68..72].copy_from_slice(&[0x98, 0, 3, 0]);
        rb[72..74].copy_from_slice(&[7, 7]);
        rb[128..132].copy_from_slice(&FRAME_INVALID.to_le_bytes());
        let all: alloc::vec::Vec<_> = packets(&rb).collect();
        assert_eq!(all.len(), 2);
        assert!(all[0].is_notification());
        assert_eq!(all[0].cmd, 1);
        assert_eq!(&all[0].data[..2], &[0xFE, 0xCA]);
        assert!(!all[1].is_notification());
        assert_eq!((all[1].queue_of(), all[1].index(), all[1].data), (0, 3, &[7u8, 7][..]));
    }

    #[test]
    fn rx_descriptors() {
        assert_eq!(free_bd_mq(0x1234_5000, 7), 0x1234_5007);
        let d = free_bd_ax210(0x1_0000_2000, 0x3ff);
        assert_eq!(&d[0..2], &[0xff, 0x03]);
        assert_eq!(&d[8..16], &[0, 0x20, 0, 0, 1, 0, 0, 0]);
        let mut used = [0u8; 32];
        used[4..6].copy_from_slice(&9u16.to_le_bytes());
        assert_eq!(used_bd_vid(true, &used), 9);
        assert_eq!(used_bd_vid(false, &[0x05, 0xF0, 0xAB, 0xCD]), 5);
        assert_eq!(closed_rb(false, &[0x34, 0xF2, 0, 0]), 0x234);
        assert_eq!(closed_rb(true, &[0x34, 0xF2]), 0xF234);
    }

    #[test]
    fn rx_ring_turns() {
        let mut ring = RxRing::new(256);
        assert_eq!(ring.pending(0), 0);
        assert_eq!(ring.pending(3), 3);
        for _ in 0..3 {
            ring.advance_read();
        }
        assert_eq!(ring.pending(3), 0);
        // AX210 counts in 16 bits; the mask keeps it inside the ring.
        ring.read = 250;
        assert_eq!(ring.pending(0x0102), 8);
        for _ in 0..13 {
            ring.take_write();
        }
        assert_eq!(ring.write_actual(), 8);
        ring.write = 255;
        assert_eq!(ring.take_write(), 255);
        assert_eq!(ring.write, 0);
    }
}
