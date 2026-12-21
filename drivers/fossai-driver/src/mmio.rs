// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! Registers of a card: a memory BAR mapped uncached ([`crate::pci::Device::map_bar`]).
//! Регистры карты: BAR памяти, отображённый без кэша.
//!
//! Every access is `volatile` (the compiler neither drops nor merges it) and
//! checked against the size of the window: an offset outside it is a bug of
//! the driver and panics, instead of writing to somebody else's memory.

/// A window of registers. Окно регистров.
#[derive(Clone, Copy, Debug)]
pub struct Mmio {
    base: usize,
    len: usize,
}

impl Mmio {
    /// A window at `base` of `len` bytes.
    ///
    /// # Safety
    ///
    /// `base..base+len` is mapped device memory of this program for its whole
    /// life (what `SYS_DEVICE_MAP` gives).
    #[must_use]
    pub const unsafe fn new(base: usize, len: usize) -> Self {
        Self { base, len }
    }

    /// Where the window is in the program.
    #[must_use]
    pub const fn base(&self) -> usize {
        self.base
    }

    /// Its size in bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// An empty window.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    fn at(&self, offset: usize, width: usize) -> usize {
        assert!(
            offset % width == 0 && offset.checked_add(width).is_some_and(|end| end <= self.len),
            "MMIO access outside the window or unaligned"
        );
        self.base + offset
    }

    /// Read 8 bits at `offset`.
    #[inline]
    #[must_use]
    pub fn read8(&self, offset: usize) -> u8 {
        // SAFETY: inside the mapped window (`at`), aligned.
        unsafe { (self.at(offset, 1) as *const u8).read_volatile() }
    }

    /// Read 16 bits at `offset`.
    #[inline]
    #[must_use]
    pub fn read16(&self, offset: usize) -> u16 {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 2) as *const u16).read_volatile() }
    }

    /// Read 32 bits at `offset`. Прочитать 32 бита по смещению `offset`.
    #[inline]
    #[must_use]
    pub fn read32(&self, offset: usize) -> u32 {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 4) as *const u32).read_volatile() }
    }

    /// Read 64 bits at `offset` (one access; not every card takes it).
    #[inline]
    #[must_use]
    pub fn read64(&self, offset: usize) -> u64 {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 8) as *const u64).read_volatile() }
    }

    /// Write 8 bits at `offset`.
    #[inline]
    pub fn write8(&self, offset: usize, value: u8) {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 1) as *mut u8).write_volatile(value) }
    }

    /// Write 16 bits at `offset`.
    #[inline]
    pub fn write16(&self, offset: usize, value: u16) {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 2) as *mut u16).write_volatile(value) }
    }

    /// Write 32 bits at `offset`. Записать 32 бита по смещению `offset`.
    #[inline]
    pub fn write32(&self, offset: usize, value: u32) {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 4) as *mut u32).write_volatile(value) }
    }

    /// Write 64 bits at `offset`.
    #[inline]
    pub fn write64(&self, offset: usize, value: u64) {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 8) as *mut u64).write_volatile(value) }
    }

    /// Set bits `mask` of the 32-bit register at `offset` (read, or, write).
    #[inline]
    pub fn set32(&self, offset: usize, mask: u32) {
        self.write32(offset, self.read32(offset) | mask);
    }

    /// Clear bits `mask` of the 32-bit register at `offset`.
    #[inline]
    pub fn clear32(&self, offset: usize, mask: u32) {
        self.write32(offset, self.read32(offset) & !mask);
    }

    /// Wait until `read32(offset) & mask == want`, at most `ms`; whether it came.
    /// Ждать, пока биты `mask` регистра не станут `want`, не дольше `ms`.
    pub fn wait32(&self, offset: usize, mask: u32, want: u32, ms: u64) -> bool {
        crate::time::wait_until(ms, || self.read32(offset) & mask == want)
    }

    /// Make the writes before this point reach the card before the ones after it
    /// (a full fence; uncached memory keeps order on x86, a fence costs little).
    #[inline]
    pub fn barrier(&self) {
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    }
}
