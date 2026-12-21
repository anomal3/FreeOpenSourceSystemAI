// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! DMA memory: physically contiguous, uncached, zeroed; its physical address
//! goes to the card (descriptor rings, packet buffers).
//!
//! Память для DMA: физически непрерывная, некешируемая, обнулённая; её
//! физический адрес сообщается карте (кольца дескрипторов, буферы кадров).
//!
//! The kernel gives it in whole pages, at most `sys::MAX_DMA_BYTES` to a
//! program, and only while the program holds a device. It is never given back
//! one by one: everything returns when the program ends (after bus mastering
//! of the card is turned off). So take it once, at the start, not per packet.
//!
//! The card writes this memory behind the compiler's back: read and write it
//! with the volatile accessors here, not through references.

use crate::error::{Error, Result};
use crate::sys::{SYS_DMA_ALLOC, syscall};

/// A buffer of DMA memory. Буфер памяти для DMA.
#[derive(Debug)]
pub struct Dma {
    virt: usize,
    phys: u64,
    len: usize,
}

impl Dma {
    /// `len` bytes (rounded up to pages), anywhere in physical memory.
    /// The program must hold a device ([`crate::pci::Device`]) first.
    ///
    /// `len` байт (до целых страниц); сначала программа берёт устройство.
    pub fn new(len: usize) -> Result<Self> {
        Self::below(len, 0)
    }

    /// As [`Dma::new`], but nothing above physical `limit` (`0xFFFF_FFFF` for a
    /// card with 32-bit addresses; 0 - any).
    pub fn below(len: usize, limit: u64) -> Result<Self> {
        if len == 0 {
            return Err(Error::Driver("a DMA buffer of 0 bytes"));
        }
        let mut phys = 0u64;
        // SAFETY: `phys` is a live variable of eight bytes.
        let answer = unsafe { syscall(SYS_DMA_ALLOC, len, core::ptr::from_mut(&mut phys) as usize, limit as usize) };
        let virt = Error::check(answer)? as usize;
        Ok(Self { virt, phys, len: len.next_multiple_of(4096) })
    }

    /// The physical address - for the card. Физический адрес - для карты.
    #[must_use]
    pub const fn phys(&self) -> u64 {
        self.phys
    }

    /// The physical address of byte `offset`.
    #[must_use]
    pub fn phys_at(&self, offset: usize) -> u64 {
        assert!(offset <= self.len, "DMA offset outside the buffer");
        self.phys + offset as u64
    }

    /// The address in the program.
    #[must_use]
    pub const fn virt(&self) -> usize {
        self.virt
    }

    /// Bytes (whole pages).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Never: a buffer has at least a page.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    fn at(&self, offset: usize, width: usize) -> usize {
        assert!(offset.checked_add(width).is_some_and(|end| end <= self.len), "DMA access outside the buffer");
        self.virt + offset
    }

    /// Read 8 bits at `offset`.
    #[inline]
    #[must_use]
    pub fn read8(&self, offset: usize) -> u8 {
        // SAFETY: inside the buffer (`at`), which lives as long as the program.
        unsafe { (self.at(offset, 1) as *const u8).read_volatile() }
    }

    /// Read 16 bits at `offset` (unaligned is fine).
    #[inline]
    #[must_use]
    pub fn read16(&self, offset: usize) -> u16 {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 2) as *const u16).read_unaligned_volatile() }
    }

    /// Read 32 bits at `offset`.
    #[inline]
    #[must_use]
    pub fn read32(&self, offset: usize) -> u32 {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 4) as *const u32).read_unaligned_volatile() }
    }

    /// Read 64 bits at `offset`.
    #[inline]
    #[must_use]
    pub fn read64(&self, offset: usize) -> u64 {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 8) as *const u64).read_unaligned_volatile() }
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
        unsafe { (self.at(offset, 2) as *mut u16).write_unaligned_volatile(value) }
    }

    /// Write 32 bits at `offset`.
    #[inline]
    pub fn write32(&self, offset: usize, value: u32) {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 4) as *mut u32).write_unaligned_volatile(value) }
    }

    /// Write 64 bits at `offset`.
    #[inline]
    pub fn write64(&self, offset: usize, value: u64) {
        // SAFETY: see `read8`.
        unsafe { (self.at(offset, 8) as *mut u64).write_unaligned_volatile(value) }
    }

    /// Copy `out.len()` bytes from `offset` (a received frame).
    /// Скопировать байты из буфера (принятый кадр).
    pub fn read_bytes(&self, offset: usize, out: &mut [u8]) {
        let from = self.at(offset, out.len());
        // A fence first: what the card wrote before it said "done" is read
        // after that word (the caller read the descriptor before).
        core::sync::atomic::fence(core::sync::atomic::Ordering::Acquire);
        // SAFETY: inside the buffer; `out` is the caller's, they do not overlap.
        unsafe { core::ptr::copy_nonoverlapping(from as *const u8, out.as_mut_ptr(), out.len()) };
    }

    /// Copy `data` to `offset` (a frame to send).
    /// Скопировать байты в буфер (кадр для отправки).
    pub fn write_bytes(&self, offset: usize, data: &[u8]) {
        let to = self.at(offset, data.len());
        // SAFETY: inside the buffer; `data` is the caller's, they do not overlap.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), to as *mut u8, data.len()) };
        // Before the descriptor that gives the bytes to the card.
        core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
    }

    /// Fill `len` bytes from `offset` with `byte`.
    pub fn fill(&self, offset: usize, len: usize, byte: u8) {
        let to = self.at(offset, len);
        // SAFETY: inside the buffer.
        unsafe { core::ptr::write_bytes(to as *mut u8, byte, len) };
    }
}

/// Volatile unaligned access: DMA memory is the program's own page-aligned
/// buffer, so unaligned reads only happen at offsets the caller chose; x86
/// takes them in one instruction when aligned, two otherwise.
trait Unaligned<T> {
    unsafe fn read_unaligned_volatile(self) -> T;
}

trait UnalignedMut<T> {
    unsafe fn write_unaligned_volatile(self, value: T);
}

macro_rules! unaligned {
    ($($t:ty),*) => {$(
        impl Unaligned<$t> for *const $t {
            #[inline]
            unsafe fn read_unaligned_volatile(self) -> $t {
                if (self as usize) % core::mem::align_of::<$t>() == 0 {
                    // SAFETY: the caller's contract; aligned.
                    unsafe { self.read_volatile() }
                } else {
                    let mut bytes = [0u8; core::mem::size_of::<$t>()];
                    for (at, byte) in bytes.iter_mut().enumerate() {
                        // SAFETY: the caller's contract, byte by byte.
                        *byte = unsafe { (self as *const u8).add(at).read_volatile() };
                    }
                    <$t>::from_le_bytes(bytes)
                }
            }
        }
        impl UnalignedMut<$t> for *mut $t {
            #[inline]
            unsafe fn write_unaligned_volatile(self, value: $t) {
                if (self as usize) % core::mem::align_of::<$t>() == 0 {
                    // SAFETY: the caller's contract; aligned.
                    unsafe { self.write_volatile(value) }
                } else {
                    for (at, byte) in value.to_le_bytes().into_iter().enumerate() {
                        // SAFETY: the caller's contract, byte by byte.
                        unsafe { (self as *mut u8).add(at).write_volatile(byte) };
                    }
                }
            }
        }
    )*};
}

unaligned!(u16, u32, u64);
