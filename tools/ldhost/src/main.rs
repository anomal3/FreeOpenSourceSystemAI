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
//! # What is in here (stage 3, 11.12)
//!
//! * the drivers themselves: C code of Linux (`linux/`, tag in
//!   `linux/VERSION`), built unchanged against the layer `compat/` (C: the
//!   functions and headers of the Linux kernel a driver needs) - both linked
//!   into this binary by `xtask` (`build.rs` here picks the archive up);
//! * the host's own part in Rust: [`Ring`] (the network ring of the kernel),
//!   [`dma`] (DMA memory for the layer), [`clock`] (`udelay`, `ktime`),
//!   [`linux`] (the seam with the layer), and the loop below: wait for the
//!   interrupt, let the layer run handlers, NAPI, timers and work, pass the
//!   frames of the kernel to the driver.
//!
//! Which driver: the one whose `pci_device_id` table claims the device
//! (`module_init` of every linked module registers its `pci_driver`, as in
//! Linux). The stage 2 stand-in written in Rust (`e1000.rs`) is gone: the
//! real `e1000` of Linux does its work.
//!
//! # The runtime
//!
//! The entry, the panic, the system calls, the heap and the log come from
//! [`ldhost_rt`] (`rt/`, GPL-2.0-only), not from `user_progs`/`user-abi`
//! (GPL-3.0): no crate of FossAi under GPL-3.0 is linked into this binary.

#![no_std]
#![no_main]

extern crate alloc;

mod block;
mod clock;
mod dma;
mod linux;
mod wifi;

use core::sync::atomic::{Ordering, fence};

use ldhost_rt::abi::{
    NETDEV_DRIVER_E1000, NETDEV_DRIVER_E1000E, NETDEV_DRIVER_IGB, NETDEV_DRIVER_IGC,
    NETDEV_DRIVER_NAMED, NETDEV_DRIVER_R8169, NETRING_BYTES, NETRING_NAME_AT, NETRING_NAME_BYTES, NETRING_DRIVER_AT, NETRING_HEADER_BYTES, NETRING_LINK_AT,
    NETRING_MAC_AT, NETRING_MAGIC, NETRING_MAGIC_AT, NETRING_RX_HEAD_AT, NETRING_RX_TAIL_AT,
    NETRING_SLOT_BYTES, NETRING_SLOTS, NETRING_SPEED_AT, NETRING_TX_HEAD_AT, NETRING_TX_TAIL_AT,
};
use ldhost_rt::{
    Args, Line, device_config_read, device_open, device_wait, dma_alloc, exit, netdev_doorbell,
    netdev_register, println, sleep_ms, uptime_ms,
};

ldhost_rt::entry!(main);

/// After `probe`: many drivers finish in work items of the layer (21.12) -
/// brcmfmac, iwlwifi and rtlwifi get their firmware through
/// `request_firmware_nowait`, and only its callback registers the interface;
/// ath10k and mt76 register their wiphy from a work. Turn the loop (work,
/// timers, interrupts) until a wired interface or a Wi-Fi station is there,
/// at most 30 s (the firmware is read from its package and booted). Nothing
/// to wait for when probe registered it itself (e1000, hwsim).
fn wait_for_interface(handle: usize) {
    let start = uptime_ms();
    let mut sleep = 0u32;
    while wifi::find().is_none() && linux::NetDev::first().is_none() {
        if uptime_ms().saturating_sub(start) >= 30_000 {
            return;
        }
        let mut came = 0i64;
        if sleep > 0 {
            came = device_wait(handle, u64::from(sleep.min(100)));
            if came < 0 {
                sleep_ms(1);
                came = 0;
            }
        }
        sleep = linux::poll(came);
    }
    let waited = uptime_ms().saturating_sub(start);
    if waited > 0 {
        Line::new().str("ldhost: the interface came ").num(waited).str(" ms after probe").end();
    }
}

/// The interface name the kernel gives a Linux driver: its id in the ring
/// header (`NETDEV_DRIVER_*`, the kernel's table in `user/driver.rs` names it
/// `<driver> (linux)`). Any other driver (13.12) goes by name:
/// `NETDEV_DRIVER_NAMED` and the name in the header - nothing to add here or
/// in the kernel for a new driver.
const RING_DRIVERS: [(&str, u32); 5] = [
    ("e1000", NETDEV_DRIVER_E1000),
    ("e1000e", NETDEV_DRIVER_E1000E),
    ("igb", NETDEV_DRIVER_IGB),
    ("igc", NETDEV_DRIVER_IGC),
    ("r8169", NETDEV_DRIVER_R8169),
];

/// The MAC prefix of the harness's air card ("WA").
const AIR_PREFIX: [u8; 3] = [0x02, 0x57, 0x41];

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

    /// Allocate the ring and write the header; `name` - the driver's name for
    /// [`NETDEV_DRIVER_NAMED`].
    fn create(mac: [u8; 6], driver: u32, name: &str) -> Result<Self, i64> {
        let mut phys = 0u64;
        let base = dma_alloc(NETRING_BYTES, &mut phys);
        if base < 0 {
            return Err(base);
        }
        dma::note_outside(NETRING_BYTES.next_multiple_of(4096));
        let ring = Self {
            base: base as usize,
            phys,
        };
        for (at, byte) in mac.iter().enumerate() {
            // SAFETY: inside the header.
            unsafe { ((ring.base + NETRING_MAC_AT + at) as *mut u8).write_volatile(*byte) };
        }
        for (at, byte) in name.bytes().take(NETRING_NAME_BYTES - 1).enumerate() {
            // SAFETY: inside the header; the rest of the field stays zero.
            unsafe { ((ring.base + NETRING_NAME_AT + at) as *mut u8).write_volatile(byte) };
        }
        ring.w32(NETRING_DRIVER_AT, driver);
        ring.w32(NETRING_MAGIC_AT, NETRING_MAGIC);
        Ok(ring)
    }

    /// The cable and the speed, as the card says.
    pub fn set_link(&self, up: bool, mbit: u32) {
        self.w32(NETRING_SPEED_AT, mbit);
        self.w32(NETRING_LINK_AT, u32::from(up));
    }

    /// A frame from the card to the kernel. `false` - the ring is full (the
    /// layer gives NAPI no bigger budget than [`Ring::rx_room`], so it should
    /// not be).
    pub fn rx_push(&self, frame: &[u8]) -> bool {
        let head = self.r32(NETRING_RX_HEAD_AT);
        let tail = self.r32(NETRING_RX_TAIL_AT);
        if head.wrapping_sub(tail) as usize >= NETRING_SLOTS || frame.len() > NETRING_SLOT_BYTES - 4
        {
            return false;
        }
        let at =
            self.base + NETRING_HEADER_BYTES + (head as usize % NETRING_SLOTS) * NETRING_SLOT_BYTES;
        // SAFETY: the slot is inside the ring and the frame fits it. One copy,
        // not a volatile write per byte: the kernel reads the slot only after
        // the head moves, and the fence below orders that.
        unsafe {
            (at as *mut u16).write_volatile(frame.len() as u16);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), (at + 4) as *mut u8, frame.len());
        }
        fence(Ordering::Release);
        self.w32(NETRING_RX_HEAD_AT, head.wrapping_add(1));
        true
    }

    /// Free slots in the rx ring (the kernel has not taken the rest yet).
    pub fn rx_room(&self) -> u32 {
        let used = self
            .r32(NETRING_RX_HEAD_AT)
            .wrapping_sub(self.r32(NETRING_RX_TAIL_AT));
        (NETRING_SLOTS as u32).saturating_sub(used)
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
        // SAFETY: `length` fits the slot and `out`; the kernel wrote the slot
        // before it moved the head (the fence above).
        unsafe { core::ptr::copy_nonoverlapping((at + 4) as *const u8, out.as_mut_ptr(), length) };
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

pub fn fail(what: &str, code: i64) -> ! {
    Line::new()
        .str("ldhost: ")
        .str(what)
        .str(" (")
        .signed(code)
        .str(")")
        .end();
    exit(1)
}

/// `vvvv:dddd` of the command line.
fn parse_id(text: &str) -> Option<(u16, u16)> {
    let (vendor, device) = text.split_once(':')?;
    Some((
        u16::from_str_radix(vendor, 16).ok()?,
        u16::from_str_radix(device, 16).ok()?,
    ))
}

/// The host: `ldhost vvvv:dddd [place]` (entered from `ldhost_rt`).
fn main(args: Args) -> ! {
    // 21.12: `ldhost wl-selftest` - the host of the component broadcom-wl
    // loads Broadcom's closed object (fetched on this machine) and asks it
    // which cards it runs, without a card (the scenario broadcom-wl).
    if args.get(1) == Some("wl-selftest") {
        clock::calibrate();
        exit(i64::from(linux::wl_selftest()))
    }
    // 22.12: `ldhost --claims vvvv:dddd` - which driver of this host would
    // take the card, without the card: module_init of every module runs (as
    // at the start of the host), then the id tables are asked. The scenario
    // `ldhost-block` checks rtsx_pci this way (QEMU has no RTS5209).
    if args.get(1) == Some("--claims") {
        let Some((vendor, device)) = args.get(2).and_then(parse_id) else {
            println("usage: ldhost --claims vvvv:dddd");
            exit(2)
        };
        clock::calibrate();
        let drivers = linux::modules_init();
        let mut b1 = [0u8; 16];
        let mut b2 = [0u8; 16];
        let id = (hex(u64::from(vendor), 4, &mut b1), hex(u64::from(device), 4, &mut b2));
        match linux::claims(vendor, device) {
            Some(driver) => {
                Line::new().str("ldhost: ").str(driver).str(" claims ").str(id.0).str(":").str(id.1).str(" (").num(drivers as u64).str(" drivers registered)").end();
                exit(0)
            }
            None => {
                Line::new().str("ldhost: no driver of this host claims ").str(id.0).str(":").str(id.1).str(" (").num(drivers as u64).str(" drivers registered)").end();
                exit(1)
            }
        }
    }
    let Some((vendor, device)) = args.get(1).and_then(parse_id) else {
        println("usage: ldhost vvvv:dddd [place]");
        exit(2)
    };
    let place = args.get(2).unwrap_or("0000:00:00.0");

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

    clock::calibrate();
    // The device first (13.12): DMA memory is the held device's, and
    // module_init of the wireless stack (mac80211_hwsim makes its radios
    // there) already allocates sk_buffs. If no driver claims it, exit lets it go.
    let handle = device_open(vendor, device, 0);
    if handle < 0 {
        fail("cannot take the device", handle);
    }
    let handle = handle as usize;
    linux::set_handle(handle);

    // Netlink messages of cfg80211 and mac80211_hwsim come to the Wi-Fi bridge.
    wifi::bridge_init();
    // Every module linked in registers its pci_driver (module_init), as at
    // boot of Linux; the id tables decide who gets the device.
    let drivers = linux::modules_init();
    wifi::late_init();
    // The class too (22.12): sdhci-pci claims SD host controllers by it.
    let class = device_config_read(handle, 0x08, 4);
    let class = if class < 0 { u32::MAX } else { (class as u32) >> 8 };
    let Some(driver) = linux::claims_class(vendor, device, class) else {
        Line::new()
            .str("ldhost: no Linux driver in this host claims the device (")
            .num(drivers as u64)
            .str(" registered)")
            .end();
        exit(2)
    };

    let id = device_config_read(handle, 0x00, 4);
    let sub = device_config_read(handle, 0x2C, 4);
    let command = device_config_read(handle, 0x04, 2);
    if id < 0 || sub < 0 || command < 0 {
        fail(
            "cannot read the PCI configuration space",
            id.min(sub).min(command),
        );
    }
    Line::new()
        .str("ldhost: PCI ")
        .str(hex(id as u64 & 0xFFFF, 4, &mut b1))
        .str(":")
        .str(hex((id as u64 >> 16) & 0xFFFF, 4, &mut b2))
        .str(" subsystem ")
        .str(hex(sub as u64 & 0xFFFF, 4, &mut [0u8; 16]))
        .str(":")
        .str(hex((sub as u64 >> 16) & 0xFFFF, 4, &mut [0u8; 16]))
        .str(" command ")
        .str(hex(command as u64, 4, &mut [0u8; 16]))
        .str(", counter ")
        .num(clock::hz() / 1_000_000)
        .str(" MHz")
        .end();

    let code = linux::probe(handle, place);
    if code < 0 {
        fail("the Linux driver did not take the device", i64::from(code));
    }
    // 22.12: a card reader (the storage host) - its driver registered an MMC
    // host, not a network interface.
    if linux::storage_host() {
        block::run(handle, driver);
    }
    wait_for_interface(handle);
    // A wireless card: cfg80211 has its station interface now.
    if let Some(wdev) = wifi::find() {
        if linux::NetDev::first().is_none_or(|eth| eth.mac()[..3] != AIR_PREFIX) {
            wifi::run(handle, wdev, None);
        }
    }
    let Some(netdev) = linux::NetDev::first() else {
        fail("the Linux driver registered no network interface", -1)
    };
    let mac = netdev.mac();
    // The air card of the harness (MAC prefix 02:57:41): the medium of
    // mac80211_hwsim, whose radio 0 becomes the Wi-Fi card of the system.
    if mac[..3] == AIR_PREFIX {
        match wifi::find() {
            Some(wdev) => wifi::run(handle, wdev, Some(netdev)),
            None => fail("the air card came, but there is no mac80211_hwsim radio", -1),
        }
    }
    let ring_id = RING_DRIVERS
        .iter()
        .find(|(name, _)| *name == driver)
        .map_or(NETDEV_DRIVER_NAMED, |(_, id)| *id);


    let mut text = [0u8; 17];
    Line::new()
        .str("ldhost: linux driver ")
        .str(netdev.driver())
        .str(" registered ")
        .str(netdev.name())
        .str(", hardware address ")
        .str(mac_text(&mac, &mut text))
        .end();

    let ring = match Ring::create(mac, ring_id, driver) {
        Ok(ring) => ring,
        Err(code) => fail("no DMA memory for the network ring", code),
    };
    let ring_phys = ring.phys;
    linux::set_ring(ring);
    let code = netdev.open();
    if code < 0 {
        fail(
            "the Linux driver could not open the interface",
            i64::from(code),
        );
    }
    let code = netdev_register(handle, ring_phys);
    if code < 0 {
        fail("the kernel refused the network interface", code);
    }
    Line::new()
        .str("ldhost: ")
        .str(driver)
        .str(" (linux) is a network interface of the system (")
        .str(netdev.name())
        .str(", DMA memory ")
        .num(dma::taken() as u64 / 1024)
        .str(" KiB)")
        .end();

    let mut frame = [0u8; NETRING_SLOT_BYTES];
    let mut last_report = uptime_ms();
    let mut shown = (0u64, 0u64);
    let mut sleep = 0u32;
    loop {
        // Sleeps until the card interrupts, the kernel rings the doorbell
        // after putting a frame into the tx ring, or a timer of the driver is
        // due. 0: NAPI has more to do, no waiting.
        let mut came = 0i64;
        if sleep > 0 {
            came = device_wait(handle, u64::from(sleep.min(1000)));
            if came < 0 {
                // No interrupts for this device: poll.
                sleep_ms(1);
                came = 0;
            }
        }
        sleep = linux::poll(came);

        // The frames of the kernel to the driver, while its queue takes them.
        let mut sent = false;
        if let Some(ring) = linux::ring() {
            while let Some(len) = ring.tx_peek(&mut frame) {
                if !netdev.xmit(&frame[..len]) {
                    break;
                }
                ring.tx_done();
                sent = true;
            }
        }
        if sent {
            sleep = sleep.min(linux::poll(0));
        }
        if linux::take_rx_pending() {
            netdev_doorbell();
        }

        let now = uptime_ms();
        if now.saturating_sub(last_report) >= 5_000 {
            last_report = now;
            let counters = netdev.counters();
            if counters != shown {
                shown = counters;
                Line::new()
                    .str("ldhost: ")
                    .str(driver)
                    .str(" (linux) frames received ")
                    .num(counters.0)
                    .str(", sent ")
                    .num(counters.1)
                    .end();
            }
        }
    }
}
