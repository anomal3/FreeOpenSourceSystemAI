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

/// Cards the host carries a driver for (one line per card of the layer); the
/// kernel leaves one of them to the host only if the setting asks for it.
const HOSTED: &[(u16, u16)] = &[(0x8086, 0x100E)];

/// Is this PCI function reserved for the driver host (the test setting)?
#[must_use]
pub fn reserved(device: &pci::Device) -> bool {
    if !HOSTED.contains(&(device.vendor, device.device)) {
        return false;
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

/// Where the ring is, and whose place it belongs to.
struct Link {
    /// The kernel's address of the ring (the DMA window).
    base: usize,
    /// The place of the program's device (for the doorbell).
    slot: usize,
}

static LINK: SpinLock<Option<Link>> = SpinLock::new(None);

/// The card the stack holds.
struct HostedNic {
    name: &'static str,
    mac: [u8; 6],
    stats: Stats,
}

/// Put the ring in place and hand the card to the stack. `false` - a ring is
/// already registered.
pub fn attach(base: usize, slot: usize, mac: [u8; 6], name: &'static str) -> bool {
    {
        let mut link = LINK.lock();
        if link.is_some() {
            return false;
        }
        *link = Some(Link { base, slot });
    }
    // The header words the program shares are read in place; the indexes the
    // kernel owns start where the program left them (zero).
    super::attach_usb(Box::new(HostedNic { name, mac, stats: Stats::default() }));
    true
}

/// The program published frames into the rx ring: wake the network task.
pub fn doorbell() {
    super::on_interrupt();
}

/// The program's ring is going away: the card stops answering.
pub fn detach(slot: usize) {
    let mut link = LINK.lock();
    if link.as_ref().is_some_and(|link| link.slot == slot) {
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
            let guard = LINK.lock();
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
            link.slot
        };
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        // The program sleeps in `SYS_DEVICE_WAIT`: ring its bell.
        crate::user::driver::kick(slot);
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let guard = LINK.lock();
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
        let guard = LINK.lock();
        let Some(link) = guard.as_ref() else {
            return Some((false, 0));
        };
        let up = word(link.base, NETRING_LINK_AT).load(Ordering::Acquire) & 1 != 0;
        Some((up, word(link.base, NETRING_SPEED_AT).load(Ordering::Acquire)))
    }
}
