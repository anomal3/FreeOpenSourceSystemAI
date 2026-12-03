//! Broadcom NetXtreme / NetLink PCI Express gigabit Ethernet — the cards of
//! Linux `tg3`: the on-board port of most Dell, HP and Lenovo business
//! desktops and laptops of 2005–2015 (BCM5751/5752/5754/5755/5761/5764/
//! 5784/5787, 57780/57788, 57765/57766/57786) and of their servers to this
//! day (BCM5717/5718/5719/5720, 5725/5727 and 5762).
//!
//! Everything that is a number rather than a register access lives here and
//! is tested on the host: which card an ID is ([`ids`]), which silicon the
//! chip reports and every register value that follows from it ([`chip`]),
//! the register map ([`regs`]), the send/receive/return descriptors and the
//! status block ([`desc`]), MDIO words, Broadcom shadow registers and the
//! DSP fix-ups of the PHY ([`phy`]), the APE locks and driver-state words of
//! the management firmware ([`ape`]), where the address comes from
//! ([`mac`]). The kernel driver (`kernel::net::tg3`) runs them against the
//! card.
//!
//! No firmware is loaded: the chips this driver runs boot from their own
//! NVRAM (the 5701/5703 that need a patch in their CPU, and the TSO
//! firmware of the 5705, are not used).
//!
//! QEMU emulates no Broadcom card, so this crate is the only place the logic
//! is proven before hardware.
//!
//! Sources: Linux `drivers/net/ethernet/broadcom/tg3.[ch]` for the ID table,
//! register numbers and the order of the work-arounds; no code is copied —
//! numbers are re-typed with the Linux names in the comments.

#![no_std]

pub mod ape;
pub mod chip;
pub mod desc;
pub mod ids;
pub mod mac;
pub mod phy;
pub mod regs;

pub use chip::Chip;
pub use ids::Model;
