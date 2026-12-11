//! Intel Wi-Fi — the cards of Linux `iwlwifi` with the `iwlmvm` firmware
//! interface: Wireless-AC 7260/3160/7265/3165/3168, 8260/8265, 9260/9560 and
//! Wi-Fi 6/6E AX200/AX201/AX210/AX211 — the Wi-Fi of most laptops and many
//! desktop boards since 2013.
//!
//! These cards are "soft-MAC with a firmware": the radio, scanning, rate
//! control and CCMP encryption run in Intel's firmware, which the host loads
//! at every start (the `.ucode` files of linux-firmware) and then drives with
//! commands. Everything that is a number rather than a register access lives
//! here and is tested on the host:
//!
//! * [`ids`] — which card a PCI ID is, which firmware file it boots (made
//!   from `CSR_HW_REV` and the radio ID for the integrated parts), and the
//!   pinned set of files the `wifi-iwlwifi` package carries;
//! * [`fw`] — the `.ucode` TLV format: sections, separators, capability bits,
//!   command versions, the image loader, PNVM blocks;
//! * [`regs`] — CSR/HBUS/FH/peripheral register numbers;
//! * [`queue`] — TFDs, byte-count entries, command headers, RX descriptors and
//!   the packets inside a receive buffer, ring arithmetic;
//! * [`ctxt`] — the context info a gen2 card boots from;
//! * [`cmd`] — firmware commands and their answers in the layouts of the
//!   pinned firmware (sizes and offsets checked against Linux);
//! * [`scan`] — the UMAC scan request;
//! * [`gen1`] — the older command versions and the INIT/PHY database flow of the
//!   7000/8000/9000 families (9560 on Cannon Lake).
//!
//! The kernel driver (`kernel::net::iwlwifi`) runs them against the card.
//! QEMU has no Intel Wi-Fi, so this crate is where the formats are proven.
//!
//! Sources: Linux 6.12 `drivers/net/wireless/intel/iwlwifi` (dual GPL-2.0 /
//! BSD-3-Clause) for the numbers and layouts; no code is copied — values are
//! re-typed with the Linux names in the comments.

#![no_std]

extern crate alloc;

pub mod cmd;
pub mod ctxt;
pub mod fw;
pub mod gen1;
pub mod ids;
pub mod queue;
pub mod regs;
pub mod scan;

pub use ids::{Family, Model};
