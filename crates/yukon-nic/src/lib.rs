//! Marvell Yukon-2 PCI Express gigabit and fast Ethernet — the cards of
//! Linux `sky2`: the on-board port of many ASUS, Gigabyte and MSI boards
//! and of laptops of 2005–2012 (88E8053, 88E8055, 88E8056, 88E8057, 88E8059,
//! 88E8071, the 88E8040/8042 fast Ethernet parts), D-Link DGE-560T and the
//! SysKonnect SK-9Exx/9Sxx adapters.
//!
//! Everything that is a number rather than a register access lives here and
//! is tested on the host: which card an ID is ([`ids`]), which Yukon-2 the
//! chip says it is and what it needs ([`chip`]), the register map with the
//! RAM-buffer split ([`regs`]), the list elements of the receive, transmit
//! and status rings with the transmit completion bookkeeping ([`desc`]), the
//! SMI words, the PHY set-up sequence per chip and the link/pause decoding
//! ([`phy`]). The kernel driver (`kernel::net::sky2`) runs them against the
//! card.
//!
//! QEMU emulates no Marvell card, so this crate is the only place the logic
//! is proven before hardware.
//!
//! Sources: Linux `drivers/net/ethernet/marvell/sky2.[ch]` for the ID table,
//! register numbers and the order of the work-arounds; no code is copied —
//! numbers are re-typed with the Linux names in the comments.

#![no_std]

pub mod chip;
pub mod desc;
pub mod ids;
pub mod phy;
pub mod regs;

pub use chip::{Chip, ChipInfo};
pub use ids::Model;
