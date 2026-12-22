// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! The storage host (22.12, package `ldhost-storage`): a card reader whose
//! Linux driver (rtsx_pci + rtsx_pci_sdmmc, sdhci-pci) and the MMC core of
//! Linux run here becomes a removable disk of the kernel.
//!
//! ```text
//!   kernel (usb/storage.rs mounts it as /usb*)
//!     <- block ring LDB1 (BLKRING_*, SYS_NETDEV NETDEV_BLOCK_REGISTER) ->
//!   this loop -> compat/src/blk.c (a driver on the MMC bus) -> MMC core -> host driver
//! ```
//!
//! The ring is registered right after probe, with no card in it: the reader
//! is then "a device with a driver" for the census, and the kernel learns of
//! every card from the generation of the header and the doorbell. One
//! request at a time - the kernel's disk calls are synchronous anyway.

use core::sync::atomic::{Ordering, fence};

use ldhost_rt::abi::{
    BLK_OP_FLUSH, BLK_OP_READ, BLK_OP_WRITE, BLKRING_BYTES, BLKRING_DATA_BYTES, BLKRING_DONE_SEQ_AT,
    BLKRING_DONE_STATUS_AT, BLKRING_FLAG_MEDIA, BLKRING_FLAG_READ_ONLY, BLKRING_FLAGS_AT, BLKRING_GENERATION_AT,
    BLKRING_HEADER_BYTES, BLKRING_MAGIC, BLKRING_MAGIC_AT, BLKRING_MAX_SECTORS_AT, BLKRING_NAME_AT,
    BLKRING_NAME_BYTES, BLKRING_PRODUCT_AT, BLKRING_PRODUCT_BYTES, BLKRING_REQ_COUNT_AT, BLKRING_REQ_LBA_AT,
    BLKRING_REQ_OP_AT, BLKRING_REQ_SEQ_AT, BLKRING_SECTOR_SIZE_AT, BLKRING_SECTORS_AT,
};
use ldhost_rt::{Line, blockdev_register, device_wait, dma_alloc, netdev_doorbell, sleep_ms, uptime_ms};

use crate::{dma, fail, linux};

/// Linux's errno for "no medium" and "bad argument", answered without asking the layer.
const ENOMEDIUM: i32 = 123;
const EINVAL: i32 = 22;

/// The block ring in DMA memory the kernel reads and writes.
struct BlockRing {
    base: usize,
    phys: u64,
}

impl BlockRing {
    fn r32(&self, at: usize) -> u32 {
        // SAFETY: `base` is a DMA buffer of `BLKRING_BYTES`, `at` a header word.
        unsafe { ((self.base + at) as *const u32).read_volatile() }
    }

    fn w32(&self, at: usize, value: u32) {
        // SAFETY: see `r32`.
        unsafe { ((self.base + at) as *mut u32).write_volatile(value) }
    }

    fn w64(&self, at: usize, value: u64) {
        // SAFETY: see `r32`; the field is 8-aligned.
        unsafe { ((self.base + at) as *mut u64).write_volatile(value) }
    }

    fn r64(&self, at: usize) -> u64 {
        // SAFETY: see `r32`.
        unsafe { ((self.base + at) as *const u64).read_volatile() }
    }

    fn text(&self, at: usize, room: usize, text: &[u8]) {
        let len = text.iter().position(|&b| b == 0).unwrap_or(text.len()).min(room - 1);
        for index in 0..room {
            let byte = if index < len { text[index] } else { 0 };
            // SAFETY: inside the header.
            unsafe { ((self.base + at + index) as *mut u8).write_volatile(byte) };
        }
    }

    fn create(driver: &str) -> Result<Self, i64> {
        let mut phys = 0u64;
        let base = dma_alloc(BLKRING_BYTES, &mut phys);
        if base < 0 {
            return Err(base);
        }
        dma::note_outside(BLKRING_BYTES.next_multiple_of(4096));
        let ring = Self { base: base as usize, phys };
        ring.text(BLKRING_NAME_AT, BLKRING_NAME_BYTES, driver.as_bytes());
        ring.w32(BLKRING_SECTOR_SIZE_AT, 512);
        ring.w32(BLKRING_MAGIC_AT, BLKRING_MAGIC);
        Ok(ring)
    }

    /// The medium as the bridge sees it now.
    fn publish(&self, info: &linux::BlkInfo) {
        let flags = if info.present != 0 {
            BLKRING_FLAG_MEDIA | if info.read_only != 0 { BLKRING_FLAG_READ_ONLY } else { 0 }
        } else {
            0
        };
        self.w64(BLKRING_SECTORS_AT, if info.present != 0 { info.sectors } else { 0 });
        let most = linux::blk_max_sectors().clamp(1, (BLKRING_DATA_BYTES / 512) as u32);
        self.w32(BLKRING_MAX_SECTORS_AT, most);
        self.text(BLKRING_PRODUCT_AT, BLKRING_PRODUCT_BYTES, if info.present != 0 { &info.name } else { b"" });
        self.w32(BLKRING_FLAGS_AT, flags);
        fence(Ordering::Release);
        self.w32(BLKRING_GENERATION_AT, info.generation);
    }

    /// Do the kernel's request, if there is one; whether one was done.
    fn serve(&self, stats: &mut Stats) -> bool {
        let seq = self.r32(BLKRING_REQ_SEQ_AT);
        if seq == self.r32(BLKRING_DONE_SEQ_AT) {
            return false;
        }
        fence(Ordering::Acquire);
        let op = self.r32(BLKRING_REQ_OP_AT);
        let count = self.r32(BLKRING_REQ_COUNT_AT) as usize;
        let lba = self.r64(BLKRING_REQ_LBA_AT);
        let status = if op == BLK_OP_FLUSH {
            // Writes go to the card before the bridge answers them.
            0
        } else if (op != BLK_OP_READ && op != BLK_OP_WRITE) || count == 0 || count * 512 > BLKRING_DATA_BYTES {
            -EINVAL
        } else if linux::blk_state().present == 0 {
            -ENOMEDIUM
        } else {
            // SAFETY: the data area follows the header, `count * 512` bytes fit it.
            let data = unsafe {
                core::slice::from_raw_parts_mut((self.base + BLKRING_HEADER_BYTES) as *mut u8, count * 512)
            };
            let code = linux::blk_rw(op == BLK_OP_WRITE, lba, data);
            if code == 0 {
                if op == BLK_OP_WRITE { stats.written += count as u64 } else { stats.read += count as u64 }
            } else {
                stats.failed += 1;
            }
            code
        };
        self.w32(BLKRING_DONE_STATUS_AT, status as u32);
        fence(Ordering::Release);
        self.w32(BLKRING_DONE_SEQ_AT, seq);
        true
    }
}

#[derive(Default)]
struct Stats {
    read: u64,
    written: u64,
    failed: u64,
}

/// The storage host's loop (never returns): register the ring, then serve
/// requests and report cards that come and go.
pub fn run(handle: usize, driver: &str) -> ! {
    let ring = match BlockRing::create(driver) {
        Ok(ring) => ring,
        Err(code) => fail("no DMA memory for the block ring", code),
    };
    // Let the MMC core look for a card first (its rescan is a work of the
    // layer, ~200 ms of power-up and init), so a card that is in at start
    // comes with the registration.
    let start = uptime_ms();
    while linux::blk_state().present == 0 && uptime_ms().saturating_sub(start) < 3_000 {
        let came = device_wait(handle, 20);
        linux::poll(came.max(0));
    }
    let mut info = linux::blk_state();
    ring.publish(&info);
    let code = blockdev_register(handle, ring.phys);
    if code < 0 {
        fail("the kernel refused the card reader", code);
    }
    Line::new()
        .str("ldhost: ")
        .str(driver)
        .str(" (linux) is a card reader of the system (")
        .str(if info.present != 0 { "a card is in" } else { "no card" })
        .str(", DMA memory ")
        .num(dma::taken() as u64 / 1024)
        .str(" KiB)")
        .end();

    let mut stats = Stats::default();
    let mut shown = (0u64, 0u64, 0u64);
    let mut last_report = uptime_ms();
    let mut sleep = 0u32;
    loop {
        // Sleeps until the controller interrupts (card in or out, a transfer),
        // the kernel kicks with a request, or a timer of the driver is due.
        let mut came = 0i64;
        if sleep > 0 {
            came = device_wait(handle, u64::from(sleep.min(1000)));
            if came < 0 {
                sleep_ms(1);
                came = 0;
            }
        }
        sleep = linux::poll(came);
        let now = linux::blk_state();
        if now.generation != info.generation {
            info = now;
            ring.publish(&info);
            netdev_doorbell();
            Line::new()
                .str("ldhost: ")
                .str(driver)
                .str(if info.present != 0 { " (linux): card in, " } else { " (linux): card out" })
                .str(if info.present != 0 { core::str::from_utf8(&info.name[..info.name.iter().position(|&b| b == 0).unwrap_or(0)]).unwrap_or("?") } else { "" })
                .end();
        }
        if ring.serve(&mut stats) {
            netdev_doorbell();
            sleep = 0;
        }
        let at = uptime_ms();
        if at.saturating_sub(last_report) >= 5_000 {
            last_report = at;
            let counters = (stats.read, stats.written, stats.failed);
            if counters != shown {
                shown = counters;
                Line::new()
                    .str("ldhost: ")
                    .str(driver)
                    .str(" (linux) sectors read ")
                    .num(stats.read)
                    .str(", written ")
                    .num(stats.written)
                    .str(", failed requests ")
                    .num(stats.failed)
                    .end();
            }
        }
    }
}
