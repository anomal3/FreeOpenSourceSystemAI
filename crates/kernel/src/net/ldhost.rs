// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! A network card that lives in a program - the Linux driver host `ldhost`
//! (11.12.2026, `docs/LINUX_DRIVER_HOST.md`).
//!
//! # What the kernel sees
//!
//! An ordinary [`Card`]. The program that holds the PCI function (it was given
//! the registers, the DMA memory and the interrupt by `SYS_DEVICE_OPEN` and its
//! friends) registers the interface with `SYS_NETDEV`; from then on the stack
//! sends and receives through this card as through any driver of the kernel.
//! The frames travel through a ring in memory the program allocated with
//! `SYS_DMA_ALLOC` (the layout is in `user_abi`, `NETRING_*`): the kernel finds
//! its own mapping of that buffer by the physical address, so an address of the
//! program is never dereferenced.
//!
//! # Why it is safe to let the program die
//!
//! The ring is the program's DMA memory and goes back to the window when the
//! program ends (`Program::release_devices`). Before that - in the same call,
//! first thing - [`detach`] clears the link under the lock that every method
//! of the card takes, so the stack never reads freed memory: a card without a
//! link answers `Stopped` and has nothing to receive. The interface stays in
//! the stack as a dead card (DHCP times out, the person sees the adapter
//! without a cable); a restarted host registers a new one.
//!
//! # The setting "prefer the layer" (tests only)
//!
//! A machine with the native driver for the same card never starts the host:
//! the kernel claims the card first. For the test (`ldhost-e1000`) the firmware
//! carries a setting: an SMBIOS OEM string (structure type 11)
//! `fossai.linux-layer=8086:100e` (QEMU: `-smbios type=11,value=...`). The
//! kernel then leaves such a card to the host ([`reserved`]), the census says
//! "no driver", and `drvd` starts the package's program for it. A real machine
//! has no such string, so nothing changes for it.
//!
//! # The setting `/etc/drivers.cfg` (13.12)
//!
//! The person's choice on a real machine: `linux=vvvv:dddd` gives the card to
//! the Linux driver of the host ([`linux_chosen`], format in
//! `devnames::choice`). Every built-in driver with a Linux twin asks
//! [`reserved`] before it takes its card (`e1000`, `iwlwifi`, `ath9k`,
//! `ath12k`). The device manager writes the file through `drvd`; it is read
//! once at boot, so a change takes effect after a restart.
//!
//! The SMBIOS string may name any card the host carries a driver for (13.12:
//! `8086:10d3` for `ldhost-e1000e`, `8086:10c9` for `ldhost-igb`), one string
//! per card.
//!
//! # More than one card (13.12)
//!
//! Every driver program has a place (`user::driver::SLOTS`); the ring of each
//! place is a link of its own, so two cards driven by two hosts are two
//! interfaces.

use alloc::boxed::Box;
use core::sync::atomic::{AtomicU32, Ordering, fence};

use user_abi::{
    NETRING_HEADER_BYTES, NETRING_LINK_AT, NETRING_RX_HEAD_AT, NETRING_RX_TAIL_AT, NETRING_SLOT_BYTES,
    NETRING_SLOTS, NETRING_SPEED_AT, NETRING_TX_HEAD_AT, NETRING_TX_TAIL_AT,
};

use super::card::{Card, CardError, FRAME_MAX, Stats};
use crate::pci;
use crate::sync::SpinLock;

/// The start of the SMBIOS OEM string that asks for the layer: followed by
/// `vvvv:dddd` (lower case hex).
pub const OEM_PREFIX: &str = "fossai.linux-layer=";

/// Is this PCI function reserved for the driver host (the test setting)?
#[must_use]
pub fn reserved(device: &pci::Device) -> bool {
    if linux_chosen(device.vendor, device.device) {
        return true;
    }
    let Some((_, strings)) = crate::hwprofile::structure(11) else {
        return false;
    };
    let wanted = alloc::format!("{OEM_PREFIX}{:04x}:{:04x}", device.vendor, device.device);
    let asked = strings.iter().any(|text| text.as_slice() == wanted.as_bytes());
    if asked && !SAID.swap(true, core::sync::atomic::Ordering::Relaxed) {
        crate::kprintln!("  ldhost      : SMBIOS asks for the Linux layer for {wanted}: the kernel leaves the card to the host");
    }
    asked
}

static SAID: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Cards `/etc/drivers.cfg` gives to the Linux driver (13.12,
/// `devnames::choice`), read once: when the first driver asks at boot
/// (`net::init` - the root and `/etc` are mounted by then; the census at the
/// end of the boot asks at the latest). A change takes effect after a
/// restart.
static CHOSEN: SpinLock<Option<alloc::vec::Vec<(u16, u16)>>> = SpinLock::new(None);

/// Does `/etc/drivers.cfg` give this card to the Linux driver: the built-in
/// driver (`e1000`, `iwlwifi`, `ath9k`, `ath12k` - each asks [`reserved`])
/// then leaves it, the census says "no driver", and `drvd` starts the
/// package's host for it.
#[must_use]
pub fn linux_chosen(vendor: u16, device: u16) -> bool {
    if let Some(list) = CHOSEN.lock().as_ref() {
        return list.contains(&(vendor, device));
    }
    let text = crate::config::text(devnames::choice::NAME, 4096);
    let list: alloc::vec::Vec<(u16, u16)> = devnames::choice::linux_ids(&text).collect();
    for (v, d) in &list {
        crate::kprintln!("  ldhost      : /etc/drivers.cfg gives {v:04x}:{d:04x} to the Linux driver; the built-in one leaves it to the host");
    }
    let hit = list.contains(&(vendor, device));
    *CHOSEN.lock() = Some(list);
    hit
}

/// Where the ring is.
struct Link {
    /// The kernel's address of the ring (the DMA window).
    base: usize,
    /// The card's name and address (14.12: «Сетевые подключения» lists a
    /// hosted card the stack does not use, `netcfg list`).
    name: &'static str,
    mac: [u8; 6],
}

/// The ring of each place (`user::driver::SLOTS`, 13.12: one per card).
static LINKS: [SpinLock<Option<Link>>; crate::user::driver::SLOTS] =
    [const { SpinLock::new(None) }; crate::user::driver::SLOTS];

/// The card the stack holds.
struct HostedNic {
    name: &'static str,
    mac: [u8; 6],
    stats: Stats,
    /// The place of the program's device (its ring, its doorbell).
    slot: usize,
}

/// Put the ring in place and hand the card to the stack. `false` - the place
/// has a ring already.
pub fn attach(base: usize, slot: usize, mac: [u8; 6], name: &'static str) -> bool {
    let Some(link) = LINKS.get(slot) else {
        return false;
    };
    {
        let mut link = link.lock();
        if link.is_some() {
            return false;
        }
        *link = Some(Link { base, name, mac });
    }
    // The header words the program shares are read in place; the indexes the
    // kernel owns start where the program left them (zero).
    super::attach_usb(Box::new(HostedNic { name, mac, stats: Stats::default(), slot }));
    true
}

/// The cards of the driver hosts (14.12, `netcfg list`): name, address and
/// link (up, Mbit/s) of every place with a ring.
#[must_use]
pub fn hosted() -> alloc::vec::Vec<(&'static str, [u8; 6], bool, u32)> {
    LINKS
        .iter()
        .filter_map(|slot| {
            let guard = slot.lock();
            let link = guard.as_ref()?;
            let up = word(link.base, NETRING_LINK_AT).load(Ordering::Acquire) & 1 != 0;
            Some((link.name, link.mac, up, word(link.base, NETRING_SPEED_AT).load(Ordering::Acquire)))
        })
        .collect()
}

/// The program published frames into the rx ring: wake the network task.
pub fn doorbell() {
    super::on_interrupt();
}

/// The program's ring is going away: the card stops answering.
pub fn detach(slot: usize) {
    let Some(link) = LINKS.get(slot) else {
        return;
    };
    let mut link = link.lock();
    if link.is_some() {
        *link = None;
        crate::kprintln!("  ldhost      : the interface of place {slot} is gone with its program");
    }
}

fn word(base: usize, at: usize) -> &'static AtomicU32 {
    // SAFETY: `base` is the kernel's mapping of a DMA buffer of at least
    // `NETRING_BYTES` and the offsets are aligned header words; the buffer
    // stays mapped while the link exists (see `detach`).
    unsafe { &*((base + at) as *const AtomicU32) }
}

fn rx_slot(index: u32) -> usize {
    NETRING_HEADER_BYTES + (index as usize % NETRING_SLOTS) * NETRING_SLOT_BYTES
}

fn tx_slot(index: u32) -> usize {
    NETRING_HEADER_BYTES + NETRING_SLOTS * NETRING_SLOT_BYTES + (index as usize % NETRING_SLOTS) * NETRING_SLOT_BYTES
}

impl Card for HostedNic {
    fn name(&self) -> &'static str {
        self.name
    }

    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), CardError> {
        if frame.len() > FRAME_MAX {
            self.stats.tx_dropped += 1;
            return Err(CardError::TooLong(frame.len()));
        }
        let slot = {
            let guard = LINKS[self.slot].lock();
            let Some(link) = guard.as_ref() else {
                self.stats.tx_dropped += 1;
                return Err(CardError::Stopped);
            };
            let head = word(link.base, NETRING_TX_HEAD_AT).load(Ordering::Relaxed);
            let tail = word(link.base, NETRING_TX_TAIL_AT).load(Ordering::Acquire);
            if head.wrapping_sub(tail) as usize >= NETRING_SLOTS {
                self.stats.tx_dropped += 1;
                return Err(CardError::Busy);
            }
            let at = link.base + tx_slot(head);
            // SAFETY: the slot is inside the ring, `frame.len()` is at most
            // `FRAME_MAX` and a slot holds `NETRING_SLOT_BYTES`.
            unsafe {
                (at as *mut u16).write_volatile(frame.len() as u16);
                core::ptr::copy_nonoverlapping(frame.as_ptr(), (at + 4) as *mut u8, frame.len());
            }
            fence(Ordering::Release);
            word(link.base, NETRING_TX_HEAD_AT).store(head.wrapping_add(1), Ordering::Release);
            self.slot
        };
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        // The program sleeps in `SYS_DEVICE_WAIT`: ring its bell.
        crate::user::driver::kick(slot);
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let guard = LINKS[self.slot].lock();
        let link = guard.as_ref()?;
        loop {
            let tail = word(link.base, NETRING_RX_TAIL_AT).load(Ordering::Relaxed);
            let head = word(link.base, NETRING_RX_HEAD_AT).load(Ordering::Acquire);
            if head == tail {
                return None;
            }
            let at = link.base + rx_slot(tail);
            // SAFETY: the slot is inside the ring; the program published it
            // before moving the head (acquire above).
            let length = unsafe { (at as *const u16).read_volatile() } as usize;
            let good = (14..=FRAME_MAX).contains(&length);
            if good {
                // SAFETY: `length` fits `frame` and the slot.
                unsafe { core::ptr::copy_nonoverlapping((at + 4) as *const u8, frame.as_mut_ptr(), length) };
                self.stats.rx_frames += 1;
                self.stats.rx_bytes += length as u64;
            } else {
                self.stats.rx_dropped += 1;
            }
            word(link.base, NETRING_RX_TAIL_AT).store(tail.wrapping_add(1), Ordering::Release);
            if good {
                return Some(length);
            }
        }
    }

    fn stats(&self) -> Stats {
        self.stats
    }

    fn interrupts(&self) -> bool {
        // The program rings `NETDEV_DOORBELL` after it put frames into the ring.
        true
    }

    fn link(&self) -> Option<(bool, u32)> {
        let guard = LINKS[self.slot].lock();
        let Some(link) = guard.as_ref() else {
            return Some((false, 0));
        };
        let up = word(link.base, NETRING_LINK_AT).load(Ordering::Acquire) & 1 != 0;
        Some((up, word(link.base, NETRING_SPEED_AT).load(Ordering::Acquire)))
    }
}
