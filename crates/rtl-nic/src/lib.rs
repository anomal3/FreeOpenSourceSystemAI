//! Realtek r8169 family (RTL8169/8110, RTL8101/8102/8105/8106, RTL8168/8111
//! B…H, EP, FP/8117, RTL8411, RTL8125A/B/D/BP, RTL8126A): everything about the
//! chip that is a number rather than a register access.
//!
//! The kernel driver (`kernel::net::r8169`) reads `TxConfig`, asks
//! [`chip::identify`] what it is talking to, and takes register values, ring
//! descriptors and PHY sequences from here. QEMU has no card of this family
//! (only the older RTL8139), so the logic is proven by host tests; the
//! hardware tells the rest through the log lines the driver prints.
//!
//! Sources: Linux `drivers/net/ethernet/realtek/r8169_main.c` and
//! `drivers/net/phy/realtek/` for the revision table and the sequences,
//! FreeBSD `re(4)`/`rge(4)` for the register map (no code copied: tables of
//! numbers are re-typed with the Linux names in the comments).

#![no_std]

pub mod chip;
pub mod phy;
pub mod ring;

pub use chip::{Chip, Family, LinkState, MacVersion, identify, link_state};
