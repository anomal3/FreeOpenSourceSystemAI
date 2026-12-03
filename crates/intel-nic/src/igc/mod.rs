//! igc — Intel Ethernet Controller I225 and I226 (2.5 GbE), 03.12.2026.
//! The on-board LAN of most Intel boards since 2020 (Z490 and later) and of
//! many AMD ones (B550/X570S, AM5), also in mini PCs and NUCs.
//!
//! The MAC is an igb descendant (advanced descriptors, `SRRCTL`, queue
//! registers at `0xC000`/`0xE000`, `SW_FW_SYNC`), with the interrupt block
//! moved to `0x1500` and a 2.5G PHY inside the chip (a MaxLinear/Intel
//! GPY211) whose multi-gigabit registers are clause 45 — reached through
//! the `MMDAC`/`MMDAAD` pair of clause-22 registers. Here: the ID table
//! ([`ids`]), the register map ([`regs`]), PHY words ([`phy`]), link state,
//! LTR, flow control and the early-stepping guard ([`link`]). Descriptors
//! are igb's advanced format — [`crate::desc`] with
//! [`crate::desc::Format::Advanced`] (the igc layouts in `igc_base.h` are
//! bit for bit the same); the ring test here walks them the way an I225
//! writes them back.
//!
//! Sources: Linux 6.12 `drivers/net/ethernet/intel/igc/` (`igc_hw.h` IDs,
//! `igc_regs.h`, `igc_defines.h`, `igc_base.c`, `igc_i225.c`, `igc_phy.c`,
//! `igc_mac.c`, `igc_main.c`). No code is copied; numbers are re-typed with
//! the Linux names in the comments.

pub mod ids;
pub mod link;
pub mod phy;
pub mod regs;

pub use ids::{Model, Part};

/// Is this an I225/I226 (any igc ID).
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    ids::lookup(vendor, device).is_some()
}

/// The name Windows shows for this ID.
#[must_use]
pub fn product(vendor: u16, device: u16) -> Option<&'static str> {
    ids::lookup(vendor, device).map(|model| model.product)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use crate::desc::{self, Format, Rx};
    use std::vec::Vec;

    /// An I225 receive queue: owns `[head, tail)`, writes back the advanced
    /// one-buffer format — RSS hash and packet type in the low quadword (the
    /// buffer address is overwritten), `status_error`, `length`, `vlan` in the
    /// high one.
    #[test]
    fn i225_receive_ring_write_back() {
        const N: usize = 8;
        let buffer = |i: usize| 0x8000_0000u64 + (i * desc::RX_BUFFER) as u64;
        let mut ring: Vec<[u64; 2]> = (0..N).map(|i| desc::rx_give(buffer(i))).collect();
        let (mut head, mut tail) = (0usize, N - 1);
        let mut next = 0usize;
        let mut got = Vec::new();
        for frame in 0..4 * N {
            assert_ne!(head, tail, "the card has a descriptor");
            let len = 60 + frame as u64;
            // DD | EOP, a VLAN tag the stack ignores, an RSS hash over the address.
            ring[head] = [0xDEAD_BEEF_0000_0011, 0x3 | (len << 32) | (0x0064 << 48)];
            head = (head + 1) % N;
            match desc::rx_status(Format::Advanced, ring[next][1], 1514) {
                Rx::Frame(l) => got.push(l),
                other => panic!("frame {frame}: {other:?}"),
            }
            // The driver gives the slot back with its own buffer address:
            // the write-back overwrote it.
            ring[next] = desc::rx_give(buffer(next));
            assert_eq!(desc::rx_status(Format::Advanced, ring[next][1], 1514), Rx::Empty);
            tail = desc::rx_tail_after(next);
            next = (next + 1) % N;
        }
        assert_eq!(got, (0..4 * N).map(|f| 60 + f).collect::<Vec<_>>());
        // RXE (bit 31 of status_error) drops the frame; L4E/IPE (checksum)
        // do not — the stack checks sums itself.
        assert_eq!(desc::rx_status(Format::Advanced, 0x8000_0003 | (100 << 32), 1514), Rx::Bad);
        assert_eq!(desc::rx_status(Format::Advanced, 0x6000_0003 | (100 << 32), 1514), Rx::Frame(100));
    }

    #[test]
    fn i225_transmit_descriptor() {
        // `IGC_ADVTXD_DTYP_DATA | DCMD_DEXT | DCMD_RS | DCMD_IFCS | DCMD_EOP`
        // and PAYLEN << 14 — the igc names give the same words as igb's.
        let [addr, hi] = desc::tx_give(Format::Advanced, 0x1_2345_6000, 60);
        assert_eq!(addr, 0x1_2345_6000);
        assert_eq!(hi as u32, 0x0030_0000 | 0x2000_0000 | 0x0800_0000 | 0x0200_0000 | 0x0100_0000 | 60);
        assert_eq!((hi >> 32) as u32, 60 << 14);
        assert!(!desc::tx_free(hi));
        // Write-back: `wb.status` DD in the upper dword.
        assert!(desc::tx_free(1 << 32));
    }
}
