//! Aquantia (now Marvell) AQtion multi-gigabit Ethernet — the cards of
//! Linux `atlantic`: the 10/5/2.5 GbE port of top ASUS, Gigabyte and MSI
//! boards and of add-in cards (ASUS XG-C100C, QNAP, Sonnet, TP-Link TX401):
//! AQC107/AQC108/AQC109 and AQC111/AQC112 on the first firmware interface
//! (A1, "hw_atl"), AQC113/AQC114/AQC115/AQC116 on the second (A2, "hw_atl2").
//! The firmware lives in the card's own flash and runs the PHY; the driver
//! talks to it through a mailbox.
//!
//! Everything that is a number rather than a register access lives here and
//! is tested on the host: which card an ID is ([`ids`]). The kernel driver
//! (`kernel::net::atlantic`) runs it against the card.
//!
//! QEMU emulates no Aquantia card, so this crate is the only place the logic
//! is proven before hardware.
//!
//! Sources: Linux `drivers/net/ethernet/aquantia/atlantic/` for the ID
//! table, register numbers and the firmware interface layout; no code is
//! copied — numbers are re-typed with the Linux names in the comments.

#![no_std]

pub mod ids;

pub use ids::Model;
