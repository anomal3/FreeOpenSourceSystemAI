// Copyright (c) 2008-2011 Atheros Communications Inc.
//
// Permission to use, copy, modify, and/or distribute this software for any
// purpose with or without fee is hereby granted, provided that the above
// copyright notice and this permission notice appear in all copies.
//
// THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
// WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
// MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
// ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
// WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
// ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
// OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

//! Qualcomm Atheros ath9k (03.12): everything about the AR9002 family
//! (AR9280, AR9285, AR9287 and their PCI/AR2427 variants) that is a number
//! or a sequence of register accesses rather than PCI and DMA.
//!
//! # Where it comes from
//!
//! Transcribed from Linux `drivers/net/wireless/ath/ath9k` (ISC licence,
//! notice above): `hw.c` (reset, PLL, global settings, queues), `ar9002_hw.c`
//! and `ar9002_initvals.h` (initvals and their selection), `ar5008_phy.c` and
//! `ar9002_phy.c` (process_ini, synthesizer, spur mitigation, delta slope),
//! `ar9002_calib.c` and `calib.c` (carrier leak, PA, IQ and noise floor
//! calibration), `eeprom*.c` (4k/def/9287 maps, board values, target powers,
//! PDADC curves), `mac.c`/`ar9002_mac.c`/`mac.h` (queues, AR5416 descriptors),
//! `recv.c`/`xmit.c`/`common.c` (RX filter, padding, RSSI, rate codes).
//!
//! # How it is used
//!
//! All register work goes through the [`hw::Hw`] trait: the kernel driver
//! (`kernel::net::ath9k`) implements it over the MMIO window, the host tests
//! implement it over a simulated register file. So every sequence here —
//! power-on reset, EEPROM read, initvals, synthesizer programming,
//! calibrations — runs in `cargo test -p ath9k-hw`, with the register values
//! Linux would write checked by number.
//!
//! The AR9003 family (AR9380/AR9485/AR9462/AR9565) has other initvals, EEPROM
//! and descriptor rings; it is recognised ([`ids::Family::Ar9003`]) and not
//! driven yet.

#![no_std]

extern crate alloc;

pub mod calib;
pub mod chan;
pub mod chip;
pub mod desc;
pub mod eeprom;
pub mod hw;
pub mod ids;
pub mod initvals;
pub mod phy;
pub mod rate;
pub mod regs;
pub mod srev;

#[cfg(test)]
mod sim;
#[cfg(test)]
mod tests;

pub use chip::{Chip, InitError};
pub use hw::Hw;
pub use ids::{Family, product};
