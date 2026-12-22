// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! A removable disk that lives in a program (22.12): a card reader whose
//! Linux driver (rtsx_pci, sdhci-pci and the MMC core of Linux) runs in the
//! driver host `ldhost-storage` (`docs/LINUX_DRIVER_HOST.md`).
//!
//! # What the kernel sees
//!
//! The program that holds the reader's PCI function registers a block ring
//! (`SYS_NETDEV`, `NETDEV_BLOCK_REGISTER`; layout `BLKRING_*` in `user_abi`).
//! A card in it is a [`HostedDisk`] - an ordinary [`disk::BlockDevice`] - and
//! is mounted like a USB stick (`usb::storage`: `/usb`, `/usb1`, ...; FAT32
//! and exFAT read-write, «Извлечь»). The program tells the kernel of a card
//! that came or went by bumping the generation in the header and ringing the
//! doorbell; [`doorbell`] queues it for `usb::storage::settle`, which a short
//! task of its own runs (not the program's call: mounting reads the card, and
//! the program answers those reads only when it is back in its loop).
//!
//! # One request at a time
//!
//! The disk calls of the kernel are synchronous (`block::Shared` holds a
//! lock around them), so the ring has room for one request: the kernel writes
//! it, kicks the program (as an interrupt of its device would), and looks for
//! the answer. Every touch of the ring's memory happens under the link's lock;
//! [`detach`] takes it away under the same lock before the program's DMA
//! memory goes back, so a request in flight ends with `Gone`, never with a
//! read of freed memory.

use alloc::boxed::Box;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, Ordering, fence};

use user_abi::{
    BLK_OP_FLUSH, BLK_OP_READ, BLK_OP_WRITE, BLKRING_DATA_BYTES, BLKRING_DONE_SEQ_AT, BLKRING_DONE_STATUS_AT,
    BLKRING_FLAG_MEDIA, BLKRING_FLAG_READ_ONLY, BLKRING_FLAGS_AT, BLKRING_GENERATION_AT, BLKRING_HEADER_BYTES,
    BLKRING_MAX_SECTORS_AT, BLKRING_PRODUCT_AT, BLKRING_PRODUCT_BYTES, BLKRING_REQ_COUNT_AT, BLKRING_REQ_LBA_AT,
    BLKRING_REQ_OP_AT, BLKRING_REQ_SEQ_AT, BLKRING_SECTOR_SIZE_AT, BLKRING_SECTORS_AT,
};

use crate::kprintln;
use crate::sync::SpinLock;
use crate::user::driver::SLOTS;

/// A card of one reader: the place of the program and the generation of the
/// header when the card came (`usb::storage::StorageHandle::Hosted`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HostedHandle {
    pub slot: u8,
    pub generation: u32,
}

/// The ring of a place.
struct Link {
    /// The kernel's address of the ring (the DMA window).
    base: usize,
    /// `rtsx_pci (linux)`.
    name: &'static str,
    /// The generation the kernel has taken in.
    generation: u32,
    /// A card was in at that generation.
    media: bool,
}

static LINKS: [SpinLock<Option<Link>>; SLOTS] = [const { SpinLock::new(None) }; SLOTS];
/// One request per place at a time (an old card's disk may still be asked
/// while the new one is mounted).
static BUSY: [AtomicBool; SLOTS] = [const { AtomicBool::new(false) }; SLOTS];
/// The task that mounts and unmounts cards runs.
static WORKER: AtomicBool = AtomicBool::new(false);

fn r32(base: usize, at: usize) -> u32 {
    // SAFETY: callers hold the link's lock; `base` is the ring of a living
    // program, `at` inside its header.
    unsafe { ((base + at) as *const u32).read_volatile() }
}

fn w32(base: usize, at: usize, value: u32) {
    // SAFETY: see `r32`.
    unsafe { ((base + at) as *mut u32).write_volatile(value) }
}

fn r64(base: usize, at: usize) -> u64 {
    // SAFETY: see `r32`; the field is 8-aligned.
    unsafe { ((base + at) as *const u64).read_volatile() }
}

/// The medium of the header: present, read-only, sectors, most sectors of a
/// request, product.
fn medium(base: usize) -> (bool, bool, u64, u32, String) {
    let flags = r32(base, BLKRING_FLAGS_AT);
    let raw: [u8; BLKRING_PRODUCT_BYTES] =
        // SAFETY: inside the header (see `r32`).
        core::array::from_fn(|at| unsafe { ((base + BLKRING_PRODUCT_AT + at) as *const u8).read_volatile() });
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let product = String::from(String::from_utf8_lossy(&raw[..end]).trim());
    let most = r32(base, BLKRING_MAX_SECTORS_AT).clamp(1, (BLKRING_DATA_BYTES / 512) as u32);
    (
        flags & BLKRING_FLAG_MEDIA != 0,
        flags & BLKRING_FLAG_READ_ONLY != 0,
        r64(base, BLKRING_SECTORS_AT),
        most,
        product,
    )
}

/// Put the ring of `slot` in place (`NETDEV_BLOCK_REGISTER`). `false` - the
/// place has one already or the header is not a block ring of 512-byte sectors.
pub fn attach(base: usize, slot: usize, name: &'static str) -> bool {
    let Some(link) = LINKS.get(slot) else {
        return false;
    };
    if r32(base, BLKRING_SECTOR_SIZE_AT) != 512 {
        return false;
    }
    {
        let mut link = link.lock();
        if link.is_some() {
            return false;
        }
        // Generation "none yet": the card that is in comes with `doorbell`.
        *link = Some(Link { base, name, generation: r32(base, BLKRING_GENERATION_AT).wrapping_sub(1), media: false });
    }
    true
}

/// The program's ring is going away (it ended or unregistered): its card is
/// gone too.
pub fn detach(slot: usize) {
    let Some(link) = LINKS.get(slot) else {
        return;
    };
    let old = link.lock().take();
    if let Some(old) = old {
        kprintln!("  ldhost      : the card reader of place {slot} ({}) is gone with its program", old.name);
        if old.media {
            crate::usb::storage::gone(crate::usb::storage::StorageHandle::Hosted(HostedHandle {
                slot: slot as u8,
                generation: old.generation,
            }));
            // Under the lock of the programs here: the task is started by
            // `settle_later` once the caller let it go.
            LATER.store(true, Ordering::Release);
        }
    }
}

/// A card waits to be unmounted after [`detach`].
static LATER: AtomicBool = AtomicBool::new(false);

/// Start the task for what [`detach`] queued (outside the lock of the
/// programs: the end of a program, `NETDEV_UNREGISTER`).
pub fn settle_later() {
    if LATER.swap(false, Ordering::AcqRel) {
        wake_worker();
    }
}

/// The program rang (`NETDEV_DOORBELL`): has a card come or gone? Queued for
/// `usb::storage::settle` in a task of its own.
pub fn doorbell() {
    let mut changed = false;
    for (slot, link) in LINKS.iter().enumerate() {
        let mut link = link.lock();
        let Some(link) = link.as_mut() else { continue };
        let generation = r32(link.base, BLKRING_GENERATION_AT);
        if generation == link.generation {
            continue;
        }
        fence(Ordering::Acquire);
        let (media, read_only, sectors, _, product) = medium(link.base);
        if link.media {
            crate::usb::storage::gone(crate::usb::storage::StorageHandle::Hosted(HostedHandle {
                slot: slot as u8,
                generation: link.generation,
            }));
            kprintln!("  ldhost      : {}: the card is out", link.name);
        }
        link.generation = generation;
        link.media = media && sectors > 0;
        if link.media {
            kprintln!(
                "  ldhost      : {}: card '{product}' in, {sectors} sectors ({} MiB){}",
                link.name,
                sectors / 2048,
                if read_only { ", write-protected" } else { "" }
            );
            crate::usb::storage::arrived(crate::usb::storage::StorageHandle::Hosted(HostedHandle {
                slot: slot as u8,
                generation,
            }));
        }
        changed = true;
    }
    if changed {
        wake_worker();
    }
}

/// Mount and unmount in a task of its own, started on demand and gone when
/// there is nothing to do (nothing waits in memory while no card moves).
fn wake_worker() {
    if WORKER.swap(true, Ordering::AcqRel) {
        return;
    }
    if crate::sched::spawn("cardreader", worker).is_err() {
        WORKER.store(false, Ordering::Release);
        kprintln!("  ldhost      : no task for the card reader; the card waits for the USB task");
    }
}

fn worker() {
    loop {
        crate::usb::storage::settle();
        WORKER.store(false, Ordering::Release);
        // A doorbell between `settle` and the store above found the worker
        // still running: look once more.
        if !crate::usb::storage::pending() || WORKER.swap(true, Ordering::AcqRel) {
            return;
        }
    }
}

/// Open the card `handle` as a disk; `None` - it is gone already.
pub fn open(handle: HostedHandle) -> Option<HostedDisk> {
    let link = LINKS.get(usize::from(handle.slot))?.lock();
    let link = link.as_ref()?;
    if link.generation != handle.generation || !link.media {
        return None;
    }
    let (_, read_only, sectors, most, product) = medium(link.base);
    Some(HostedDisk { handle, sectors, read_only, most, name: if product.is_empty() { String::from(link.name) } else { product } })
}

/// A card in a reader of the driver host.
pub struct HostedDisk {
    handle: HostedHandle,
    sectors: u64,
    read_only: bool,
    /// The most sectors of one request.
    most: u32,
    /// What the card says it is (`SDHC SC16G 14.8 GiB`).
    pub name: String,
}

/// The longest wait for one request: a card that writes slowly (an old SD
/// card can take ~250 ms per write) and the driver's own retries.
const REQUEST_MS: u64 = 30_000;

impl HostedDisk {
    /// Sectors of the card.
    #[must_use]
    pub fn sectors(&self) -> u64 {
        self.sectors
    }

    /// One request: `data` - the sectors to write (copied into the ring) or
    /// the room for those read.
    fn request(&self, op: u32, lba: u64, count: u32, data: Data<'_>) -> disk::Result<()> {
        let slot = usize::from(self.handle.slot);
        while BUSY[slot].swap(true, Ordering::AcqRel) {
            crate::sched::yield_now();
        }
        let result = self.request_locked(slot, op, lba, count, data);
        BUSY[slot].store(false, Ordering::Release);
        result
    }

    fn request_locked(&self, slot: usize, op: u32, lba: u64, count: u32, mut data: Data<'_>) -> disk::Result<()> {
        let seq = {
            let link = LINKS[slot].lock();
            let link = link.as_ref().filter(|link| link.generation == self.handle.generation).ok_or(disk::Error::Io)?;
            let base = link.base;
            if let Data::Write(bytes) = &data {
                // SAFETY: the data area follows the header and holds
                // `BLKRING_DATA_BYTES`; `bytes` is at most that long (callers
                // split by `most`). Under the link's lock.
                unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), (base + BLKRING_HEADER_BYTES) as *mut u8, bytes.len()) };
            }
            w32(base, BLKRING_REQ_OP_AT, op);
            w32(base, BLKRING_REQ_COUNT_AT, count);
            // SAFETY: under the lock, the field is 8-aligned inside the header.
            unsafe { ((base + BLKRING_REQ_LBA_AT) as *mut u64).write_volatile(lba) };
            let seq = r32(base, BLKRING_REQ_SEQ_AT).wrapping_add(1);
            fence(Ordering::Release);
            w32(base, BLKRING_REQ_SEQ_AT, seq);
            seq
        };
        crate::user::driver::kick(slot);
        let deadline = crate::time::deadline_ms(REQUEST_MS);
        let mut spins = 0u32;
        loop {
            {
                let link = LINKS[slot].lock();
                let link = link.as_ref().filter(|link| link.generation == self.handle.generation).ok_or(disk::Error::Io)?;
                let base = link.base;
                if r32(base, BLKRING_DONE_SEQ_AT) == seq {
                    fence(Ordering::Acquire);
                    let status = r32(base, BLKRING_DONE_STATUS_AT) as i32;
                    if status != 0 {
                        kprintln!("  ldhost      : {}: request {op} of {count} sectors at {lba} failed ({status})", link.name);
                        return Err(if status == -30 { disk::Error::ReadOnly } else { disk::Error::Io });
                    }
                    if let Data::Read(out) = &mut data {
                        // SAFETY: as in the write above; `out` fits the data area.
                        unsafe { core::ptr::copy_nonoverlapping((base + BLKRING_HEADER_BYTES) as *const u8, out.as_mut_ptr(), out.len()) };
                    }
                    return Ok(());
                }
            }
            if crate::time::uptime_ms() >= deadline {
                kprintln!("  ldhost      : request {op} at {lba} of place {slot}: no answer in {REQUEST_MS} ms");
                return Err(disk::Error::Io);
            }
            // The answer usually comes within a millisecond or two: give the
            // processor away a few times before sleeping.
            spins += 1;
            if spins < 64 {
                crate::sched::yield_now();
            } else {
                crate::sched::sleep_ms(1);
            }
        }
    }
}

enum Data<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
    None,
}

impl disk::BlockDevice for HostedDisk {
    fn sector_size(&self) -> u32 {
        512
    }

    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        if buf.len() % 512 != 0 {
            return Err(disk::Error::Unaligned);
        }
        if lba + (buf.len() / 512) as u64 > self.sectors {
            return Err(disk::Error::OutOfRange);
        }
        let step = self.most as usize * 512;
        for (index, chunk) in buf.chunks_mut(step).enumerate() {
            let at = lba + (index * step / 512) as u64;
            let count = (chunk.len() / 512) as u32;
            self.request(BLK_OP_READ, at, count, Data::Read(chunk))?;
        }
        Ok(())
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> disk::Result<()> {
        if self.read_only {
            return Err(disk::Error::ReadOnly);
        }
        if buf.len() % 512 != 0 {
            return Err(disk::Error::Unaligned);
        }
        if lba + (buf.len() / 512) as u64 > self.sectors {
            return Err(disk::Error::OutOfRange);
        }
        let step = self.most as usize * 512;
        for (index, chunk) in buf.chunks(step).enumerate() {
            let at = lba + (index * step / 512) as u64;
            self.request(BLK_OP_WRITE, at, (chunk.len() / 512) as u32, Data::Write(chunk))?;
        }
        Ok(())
    }

    fn flush(&mut self) -> disk::Result<()> {
        self.request(BLK_OP_FLUSH, 0, 0, Data::None)
    }
}

/// A boxed disk for `block::Shared`.
#[must_use]
pub fn boxed(disk: HostedDisk) -> Box<dyn disk::BlockDevice + Send> {
    Box::new(disk)
}

#[cfg(test)]
mod tests {
    // The ring protocol is covered by the host test of `tools/ldhost`
    // (`block.rs`) and the scenario `ldhost-block`.
}
