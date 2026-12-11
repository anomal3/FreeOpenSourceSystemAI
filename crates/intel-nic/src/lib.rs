//! Intel PCIe gigabit Ethernet — the two Linux drivers after `e1000`:
//! **e1000e** (82571/82572/82573/82574/82583, the chipset MACs ICH9/ICH10
//! with 82567, Ibex Peak 82577/82578, Cougar Point 82579, Lynx Point I217/
//! I218 and every I219 up to Panther Lake) and **igb** (82575, 82576, 82580,
//! I350, I210, I211). After Realtek this is the most common wired LAN: the
//! I219 is the on-board port of nearly every Intel desktop and laptop since
//! 2015, the I211/I210 of many AMD and server boards.
//!
//! Everything that is a number rather than a register access lives here
//! and is tested on the host: which card an ID is ([`ids`]), the register
//! map ([`regs`]), the two descriptor formats and how a ring turns
//! ([`desc`]), MDIC words and the page layout of the chipset PHYs with the
//! ULP-exit and K1-off sequences ([`phy`]), link state, LTR, inter-packet gap
//! and the interrupt routing words ([`link`]), the post-reset "hardware
//! bits" tables ([`init`]). The kernel driver (`kernel::net::intel_gbe`)
//! runs them against the card.
//!
//! QEMU emulates two of these cards — `-device e1000e` (82574L) and
//! `-device igb` (82576) — so the generic path is proven there end to end;
//! the chipset path (ME, ULP, SMBus, K1, LTR) only on hardware, which is why
//! its logic is pinned by the tests here.
//!
//! Sources: Linux `drivers/net/ethernet/intel/e1000e/` and `igb/` for the ID
//! tables, register numbers and the order of the work-arounds; no code is
//! copied — numbers are re-typed with the Linux names in the comments.

#![no_std]


pub mod desc;
pub mod ids;
pub mod igc;
pub mod init;
pub mod link;
pub mod nvm;
pub mod phy;
pub mod regs;

pub use ids::{Driver, Mac, Media, Model};
pub use link::{LinkState, link_state};
