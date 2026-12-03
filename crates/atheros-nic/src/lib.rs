//! Qualcomm Atheros (vendor `1969`) PCIe Ethernet — the two Linux drivers of
//! the laptop and gaming-board LAN of 2009–2020:
//!
//! * **atl1c** — L1c/L2c (AR8131/AR8132) and L1d/L2cb (AR8151/AR8152): the
//!   gigabit or fast port of countless Intel laptops of 2010–2013 (Roman's
//!   ASUS K53SD has an AR8151 v2.0, `1969:1083`);
//! * **alx** — AR8161/AR8162/AR8171/AR8172 and the Killer E2200/E2400/E2500
//!   of gaming boards and laptops (MSI, Gigabyte, Alienware, Acer Predator).
//!
//! Everything that is a number rather than a register access lives here and
//! is tested on the host — QEMU emulates none of these cards, so the host
//! tests are the only proof short of the hardware: which card an ID is
//! ([`ids`]), the alx register map, descriptors and ring model ([`alx`]),
//! the atl1c descriptors, per-revision PHY values and the EEPROM/OTP access
//! words ([`l1c`]). The kernel drivers (`kernel::net::alx`,
//! `kernel::net::atl1c`) run them against the card.
//!
//! Sources: Linux `drivers/net/ethernet/atheros/alx/` and `atl1c/` (the
//! specifications were never published). No code is copied — numbers are
//! re-typed with the Linux names in the comments.

#![no_std]

pub mod alx;
pub mod ids;
pub mod l1c;

pub use ids::{Chip, Driver, Model};
