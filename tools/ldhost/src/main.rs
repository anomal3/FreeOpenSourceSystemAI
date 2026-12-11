// SPDX-License-Identifier: GPL-2.0-only
//
// ldhost - the Linux driver host of FossAi (11.12.2026).
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// This program is free software; you can redistribute it and/or modify it
// under the terms of the GNU General Public License version 2 only, as
// published by the Free Software Foundation. See `LICENSE` in this directory
// and `README.md` for why this directory is under a licence of its own.

//! `ldhost` - one device, one process: the place where drivers that come from
//! Linux run, outside the kernel (`docs/LINUX_DRIVER_HOST.md`).
//!
//! ```text
//!   ldhost vvvv:dddd [место]    драйвер для устройства (его запускает drvd)
//! ```
//!
//! The process takes the PCI function through the driver calls of the kernel
//! (`SYS_DEVICE_OPEN`, `SYS_DEVICE_MAP`, `SYS_DMA_ALLOC`, `SYS_DEVICE_WAIT`,
//! `SYS_DEVICE_CONFIG`), puts the network ring into DMA memory and registers
//! the interface with `SYS_NETDEV`. If it dies, the kernel takes everything
//! back and the system carries on.
//!
//! # What is in here today (stage 2)
//!
//! The host's own part - [`Ring`], the loop, the log - and one driver module,
//! [`e1000`], written in Rust against the 8254x register description. It is the
//! **stand-in** that proves the layer end to end (claim, BAR, DMA, interrupt,
//! frames both ways) before the C code of Linux's `drivers/net/ethernet/intel/
//! e1000` is built on top of the `linux-compat` headers (stage 3, see the
//! document). When that driver replaces it, only `e1000.rs` goes away.
//!
//! # The runtime
//!
//! The entry, the panic, the system calls, the heap and the log come from
//! [`ldhost_rt`] (`rt/`, GPL-2.0-only), not from `user_progs`/`user-abi`
//! (GPL-3.0): no crate of FossAi under GPL-3.0 is linked into this binary.

#![no_std]
#![no_main]

mod e1000;

use core::sync::atomic::{Ordering, fence};

use ldhost_rt::abi::{
    NETDEV_DRIVER_E1000, NETRING_BYTES, NETRING_DRIVER_AT, NETRING_HEADER_BYTES, NETRING_LINK_AT, NETRING_MAC_AT,
    NETRING_MAGIC, NETRING_MAGIC_AT, NETRING_RX_HEAD_AT, NETRING_RX_TAIL_AT, NETRING_SLOT_BYTES, NETRING_SLOTS,
    NETRING_SPEED_AT, NETRING_TX_HEAD_AT, NETRING_TX_TAIL_AT,
};
use ldhost_rt::{Args, Line, device_open, device_wait, dma_alloc, exit, netdev_register, println, sleep_ms, uptime_ms};

ldhost_rt::entry!(main);

/// The ring that the kernel's network stack reads and writes (`NETRING_*`).
pub struct Ring {
    base: usize,
    /// Physical address, for `SYS_NETDEV`.
    phys: u64,
}

impl Ring {
    fn r32(&self, at: usize) -> u32 {
        // SAFETY: `base` is a DMA buffer of `NETRING_BYTES`, `at` is a header word.
        unsafe { ((self.base + at) as *const u32).read_volatile() }
    }

    fn w32(&self, at: usize, value: u32) {
        // SAFETY: see `r32`.
        unsafe { ((self.base + at) as *mut u32).write_volatile(value) }
    }

    /// Allocate the ring and write the header.
    fn create(mac: [u8; 6]) -> Result<Self, i64> {
        let mut phys = 0u64;
        let base = dma_alloc(NETRING_BYTES, &mut phys);
        if base < 0 {
            return Err(base);
        }
        let ring = Self { base: base as usize, phys };
        for (at, byte) in mac.iter().enumerate() {
            // SAFETY: inside the header.
            unsafe { ((ring.base + NETRING_MAC_AT + at) as *mut u8).write_volatile(*byte) };
        }
        ring.w32(NETRING_DRIVER_AT, NETDEV_DRIVER_E1000);
        ring.w32(NETRING_MAGIC_AT, NETRING_MAGIC);
        Ok(ring)
    }

    /// The cable and the speed, as the card says.
    pub fn set_link(&self, up: bool, mbit: u32) {
        self.w32(NETRING_SPEED_AT, mbit);
        self.w32(NETRING_LINK_AT, u32::from(up));
    }

    /// A frame from the card to the kernel. `false` - the ring is full, the
    /// frame is lost (the stack is slower than the wire).
    pub fn rx_push(&self, frame: &[u8]) -> bool {
        let head = self.r32(NETRING_RX_HEAD_AT);
        let tail = self.r32(NETRING_RX_TAIL_AT);
        if head.wrapping_sub(tail) as usize >= NETRING_SLOTS || frame.len() > NETRING_SLOT_BYTES - 4 {
            return false;
        }
        let at = self.base + NETRING_HEADER_BYTES + (head as usize % NETRING_SLOTS) * NETRING_SLOT_BYTES;
        // SAFETY: the slot is inside the ring and the frame fits it.
        unsafe {
            (at as *mut u16).write_volatile(frame.len() as u16);
            for (index, byte) in frame.iter().enumerate() {
                ((at + 4 + index) as *mut u8).write_volatile(*byte);
            }
        }
        fence(Ordering::Release);
        self.w32(NETRING_RX_HEAD_AT, head.wrapping_add(1));
        true
    }

    /// The next frame from the kernel, copied into `out`; it stays in the ring
    /// until [`Ring::tx_done`].
    pub fn tx_peek(&self, out: &mut [u8; NETRING_SLOT_BYTES]) -> Option<usize> {
        let head = self.r32(NETRING_TX_HEAD_AT);
        let tail = self.r32(NETRING_TX_TAIL_AT);
        if head == tail {
            return None;
        }
        fence(Ordering::Acquire);
        let at = self.base
            + NETRING_HEADER_BYTES
            + NETRING_SLOTS * NETRING_SLOT_BYTES
            + (tail as usize % NETRING_SLOTS) * NETRING_SLOT_BYTES;
        // SAFETY: the slot is inside the ring; the kernel published it before the head.
        let length = unsafe { (at as *const u16).read_volatile() } as usize;
        let length = length.min(NETRING_SLOT_BYTES - 4);
        for (index, byte) in out.iter_mut().take(length).enumerate() {
            // SAFETY: `index < length`, inside the slot.
            *byte = unsafe { ((at + 4 + index) as *const u8).read_volatile() };
        }
        Some(length)
    }

    /// The frame from [`Ring::tx_peek`] went to the card.
    pub fn tx_done(&self) {
        let tail = self.r32(NETRING_TX_TAIL_AT);
        self.w32(NETRING_TX_TAIL_AT, tail.wrapping_add(1));
    }
}

/// `value` in hex, `digits` long, in `buf`.
pub fn hex(value: u64, digits: usize, buf: &mut [u8; 16]) -> &str {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let digits = digits.min(16);
    for at in 0..digits {
        buf[digits - 1 - at] = DIGITS[((value >> (4 * at)) & 0xF) as usize];
    }
    core::str::from_utf8(&buf[..digits]).unwrap_or("?")
}

/// `aa:bb:cc:dd:ee:ff`.
pub fn mac_text<'a>(mac: &[u8; 6], buf: &'a mut [u8; 17]) -> &'a str {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for (at, byte) in mac.iter().enumerate() {
        buf[at * 3] = DIGITS[(byte >> 4) as usize];
        buf[at * 3 + 1] = DIGITS[(byte & 0xF) as usize];
        if at < 5 {
            buf[at * 3 + 2] = b':';
        }
    }
    core::str::from_utf8(&buf[..]).unwrap_or("?")
}

fn fail(what: &str, code: i64) -> ! {
    Line::new().str("ldhost: ").str(what).str(" (").signed(code).str(")").end();
    exit(1)
}

/// `vvvv:dddd` of the command line.
fn parse_id(text: &str) -> Option<(u16, u16)> {
    let (vendor, device) = text.split_once(':')?;
    Some((u16::from_str_radix(vendor, 16).ok()?, u16::from_str_radix(device, 16).ok()?))
}

/// The host: `ldhost vvvv:dddd [place]` (entered from `ldhost_rt`).
fn main(args: Args) -> ! {
    let Some((vendor, device)) = args.get(1).and_then(parse_id) else {
        println("usage: ldhost vvvv:dddd [place]");
        exit(2)
    };
    let place = args.get(2).unwrap_or("?");

    let mut b1 = [0u8; 16];
    let mut b2 = [0u8; 16];
    Line::new()
        .str("ldhost: starting for ")
        .str(hex(u64::from(vendor), 4, &mut b1))
        .str(":")
        .str(hex(u64::from(device), 4, &mut b2))
        .str(" at ")
        .str(place)
        .end();

    if !e1000::drives(vendor, device) {
        Line::new().str("ldhost: no driver for this device in this host").end();
        exit(2)
    }

    let handle = device_open(vendor, device, 0);
    if handle < 0 {
        fail("cannot take the device", handle);
    }
    let handle = handle as usize;

    let mut nic = match e1000::E1000::open(handle) {
        Ok(nic) => nic,
        Err((what, code)) => fail(what, code),
    };
    let mac = nic.mac();
    let ring = match Ring::create(mac) {
        Ok(ring) => ring,
        Err(code) => fail("no DMA memory for the network ring", code),
    };
    nic.refresh_link(&ring);

    let code = netdev_register(handle, ring.phys);
    if code < 0 {
        fail("the kernel refused the network interface", code);
    }
    Line::new().str("ldhost: e1000 (linux) is a network interface of the system").end();

    let mut last_report = uptime_ms();
    let mut shown = (0u64, 0u64, 0u64);
    loop {
        // Sleeps until the card interrupts or the kernel rings the doorbell
        // after putting a frame into the tx ring.
        let came = device_wait(handle, 20);
        if came < 0 {
            // No interrupts for this device: poll.
            sleep_ms(1);
        }
        nic.service(&ring);

        let now = uptime_ms();
        if now.saturating_sub(last_report) >= 5_000 {
            last_report = now;
            let counters = nic.counters();
            if counters != shown {
                shown = counters;
                Line::new()
                    .str("ldhost: e1000 (linux) frames received ")
                    .num(counters.0)
                    .str(", sent ")
                    .num(counters.1)
                    .str(", interrupts ")
                    .num(counters.2)
                    .end();
            }
        }
    }
}
