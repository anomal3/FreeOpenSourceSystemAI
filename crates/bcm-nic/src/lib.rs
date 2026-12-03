//! Broadcom NetXtreme / NetLink PCI Express gigabit Ethernet — the cards of
//! Linux `tg3`: the on-board port of most Dell, HP and Lenovo business
//! desktops and laptops of 2005–2015 (BCM5751/5752/5754/5755/5761/5764/
//! 5784/5787, 57780/57788, 57765/57766/57786) and of their servers to this
//! day (BCM5717/5718/5719/5720, 5725/5727 and 5762).
//!
//! Everything that is a number rather than a register access lives here and
//! is tested on the host: which card an ID is ([`ids`]). The kernel driver
//! (`kernel::net::tg3`) runs it against the card.
//!
//! QEMU emulates no Broadcom card, so this crate is the only place the logic
//! is proven before hardware.
//!
//! Sources: Linux `drivers/net/ethernet/broadcom/tg3.[ch]` for the ID table,
//! register numbers and the order of the work-arounds; no code is copied —
//! numbers are re-typed with the Linux names in the comments.

#![no_std]

pub mod ids;

pub use ids::Model;
