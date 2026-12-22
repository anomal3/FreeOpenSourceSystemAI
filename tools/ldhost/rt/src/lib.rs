// SPDX-License-Identifier: GPL-2.0-only
//
// ldhost-rt - the runtime of the Linux driver host of FossAi (11.12.2026).
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// This program is free software; you can redistribute it and/or modify it
// under the terms of the GNU General Public License version 2 only, as
// published by the Free Software Foundation. See `../LICENSE`.

//! The host's own small runtime, so that `ldhost` links no crate of FossAi
//! under GPL-3.0 (`user_progs`, `user-abi`): the driver code of Linux that will
//! live in the host is GPL-2.0-only, and the two licences do not mix in one
//! binary (`docs/LINUX_DRIVER_HOST.md`, section 5).
//!
//! What is here:
//!
//! * the entry (`ldhost_rt_entry`: self-relocation of the PIE image) and
//!   [`entry!`] for the program's `main`, [`Args`] - module `start`;
//! * the panic handler and `__stack_chk_fail`;
//! * raw system calls by number ([`syscall`]) and the numbers - [`abi`];
//! * the heap (`alloc` works) - module `heap`;
//! * the log: [`Line`], [`println`], [`eprintln`];
//! * the driver calls the host uses: [`device_open`], [`device_map`],
//!   [`device_wait`], [`dma_alloc`], [`device_config_read`] /
//!   [`device_config_write`], [`device_bar_size`], [`netdev_register`] / [`netdev_unregister`] /
//!   [`netdev_doorbell`], [`sleep_ms`], [`uptime_ms`], [`yield_now`], [`exit`].
//!
//! The image is linked with `ldhost.ld` of this crate (`xtask::build::build_ldhost`).

#![no_std]

pub mod abi;
mod heap;
mod start;

pub use heap::ARENA_BYTES;
pub use start::Args;

use core::panic::PanicInfo;

use abi::{
    DEVICE_CONFIG_WIDTH_SHIFT, DEVICE_CONFIG_WRITE, DEVICE_MAP_SIZE, DEVICE_PORT_WIDTH_SHIFT, DEVICE_PORT_WRITE, FD_STDERR, FD_STDOUT, NETDEV_BLOCK_REGISTER, NETDEV_DOORBELL, NETDEV_REGISTER, NETDEV_UNREGISTER, NETDEV_WIFI_REGISTER, SYS_CLOSE, SYS_DEVICE_CONFIG, SYS_DEVICE_MAP, SYS_DEVICE_OPEN, SYS_DEVICE_PORT, SYS_DEVICE_WAIT, SYS_DMA_ALLOC, SYS_EXIT, SYS_MMAP, SYS_MUNMAP, SYS_NETDEV, SYS_OPEN, SYS_READ, SYS_SLEEP, SYS_UPTIME, SYS_WRITE, SYS_YIELD,
};

/// A system call: `number` and three arguments; the answer (negative - an
/// `ERR_*` code of [`abi`]).
///
/// x86-64: `int 0x80`, number in `rax`, arguments in `rdi`, `rsi`, `rdx`,
/// answer in `rax`. AArch64: `svc #0`, number in `x8`, arguments in `x0`-`x2`,
/// answer in `x0`.
///
/// # Safety
///
/// The arguments must mean what the call expects: a pointer points to live
/// memory of the program, a length stays inside it.
#[inline]
pub unsafe fn syscall(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
    let answer: i64;
    #[cfg(target_arch = "x86_64")]
    // SAFETY: the contract of the function; `int 0x80` is the kernel's trap.
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") number as i64 => answer,
            in("rdi") a0,
            in("rsi") a1,
            in("rdx") a2,
            options(nostack),
        );
    }
    #[cfg(target_arch = "aarch64")]
    // SAFETY: the contract of the function; `svc #0` enters EL1.
    unsafe {
        core::arch::asm!(
            "svc #0",
            in("x8") number,
            inlateout("x0") a0 => answer,
            in("x1") a1,
            in("x2") a2,
            options(nostack),
        );
    }
    answer
}

/// Write bytes to a descriptor.
pub fn write(fd: usize, bytes: &[u8]) -> i64 {
    // SAFETY: the slice is the program's, its own length.
    unsafe { syscall(SYS_WRITE, fd, bytes.as_ptr() as usize, bytes.len()) }
}

/// End the program.
pub fn exit(code: i64) -> ! {
    // SAFETY: a number; the call does not come back.
    unsafe { syscall(SYS_EXIT, code as usize, 0, 0) };
    loop {
        yield_now();
    }
}

/// Give the processor away.
pub fn yield_now() {
    // SAFETY: no arguments.
    unsafe { syscall(SYS_YIELD, 0, 0, 0) };
}

/// Sleep `ms` milliseconds.
pub fn sleep_ms(ms: u64) {
    // SAFETY: a number.
    unsafe { syscall(SYS_SLEEP, ms as usize, 0, 0) };
}

/// Milliseconds since boot.
#[must_use]
pub fn uptime_ms() -> u64 {
    // SAFETY: no arguments.
    let value = unsafe { syscall(SYS_UPTIME, 0, 0, 0) };
    value.max(0) as u64
}

/// `len` bytes of zeroed anonymous memory; the address or an error.
pub fn mmap(len: usize) -> i64 {
    // SAFETY: numbers; the kernel gives memory, it reads none.
    unsafe { syscall(SYS_MMAP, len, 0, 0) }
}

/// [`mmap`] with flags (`abi::MAP_JIT`) and the address the program would
/// like (`hint`; the kernel may put it elsewhere - compare); 21.12.
pub fn mmap_at(len: usize, flags: usize, hint: usize) -> i64 {
    // SAFETY: numbers; the kernel gives memory, it reads none.
    unsafe { syscall(SYS_MMAP, len, flags, hint) }
}

/// Give back `len` bytes at `addr` taken by [`mmap`]/[`mmap_at`].
pub fn munmap(addr: usize, len: usize) -> i64 {
    // SAFETY: the caller gives back only its own memory, which nobody uses.
    unsafe { syscall(SYS_MUNMAP, addr, len, 0) }
}

/// Take PCI function `vendor:device` (the `index`-th such) as its driver; the
/// handle or an error.
pub fn device_open(vendor: u16, device: u16, index: usize) -> i64 {
    let id = (usize::from(vendor) << 16) | usize::from(device);
    // SAFETY: numbers.
    unsafe { syscall(SYS_DEVICE_OPEN, id, index, 0) }
}

/// Map BAR `bar` of the held device; the address or an error.
pub fn device_map(handle: usize, bar: usize) -> i64 {
    // SAFETY: numbers.
    unsafe { syscall(SYS_DEVICE_MAP, handle, bar, 0) }
}

/// The size of memory BAR `bar` of the held device (nothing is mapped); an
/// error for an I/O BAR, a missing one, or a kernel before 11.12.
pub fn device_bar_size(handle: usize, bar: usize) -> i64 {
    // SAFETY: numbers.
    unsafe { syscall(SYS_DEVICE_MAP, handle, bar | DEVICE_MAP_SIZE, 0) }
}

/// Wait at most `ms` for an interrupt of the device (or the kernel's doorbell
/// of the network ring); how many came, 0 - the time ran out.
pub fn device_wait(handle: usize, ms: u64) -> i64 {
    // SAFETY: numbers.
    unsafe { syscall(SYS_DEVICE_WAIT, handle, ms as usize, 0) }
}

/// DMA memory of `len` bytes: the address; the physical one goes to `phys`.
pub fn dma_alloc(len: usize, phys: &mut u64) -> i64 {
    dma_alloc_below(len, phys, 0)
}

/// As [`dma_alloc`], but nothing above the physical address `limit` (the DMA
/// mask of the device; 0 - any). A kernel before 13.12 ignores the limit.
pub fn dma_alloc_below(len: usize, phys: &mut u64, limit: u64) -> i64 {
    // SAFETY: `phys` is a live variable of eight bytes.
    unsafe { syscall(SYS_DMA_ALLOC, len, core::ptr::from_mut(phys) as usize, limit as usize) }
}

/// Read `width` (1, 2, 4) bytes of port `port` of the held device (13.12).
pub fn device_port_read(handle: usize, port: u16, width: usize) -> i64 {
    let arg = usize::from(port) | (width << DEVICE_PORT_WIDTH_SHIFT);
    // SAFETY: numbers.
    unsafe { syscall(SYS_DEVICE_PORT, handle, arg, 0) }
}

/// Write `width` bytes of port `port` of the held device (13.12).
pub fn device_port_write(handle: usize, port: u16, width: usize, value: u32) -> i64 {
    let arg = usize::from(port) | (width << DEVICE_PORT_WIDTH_SHIFT) | DEVICE_PORT_WRITE;
    // SAFETY: numbers.
    unsafe { syscall(SYS_DEVICE_PORT, handle, arg, value as usize) }
}

/// Open the file `path` for reading; the descriptor or an error.
pub fn open_read(path: &str) -> i64 {
    // SAFETY: the path is a live slice for the call.
    unsafe { syscall(SYS_OPEN, path.as_ptr() as usize, path.len(), 0) }
}

/// Read from `fd` into `buf`; bytes read (0 - the end) or an error.
pub fn read(fd: usize, buf: &mut [u8]) -> i64 {
    // SAFETY: the buffer is live and writable for the call.
    unsafe { syscall(SYS_READ, fd, buf.as_mut_ptr() as usize, buf.len()) }
}

/// Close `fd`.
pub fn close(fd: usize) {
    // SAFETY: a number.
    unsafe { syscall(SYS_CLOSE, fd, 0, 0) };
}

/// Read `width` (1, 2, 4) bytes of the PCI configuration space at `offset`.
pub fn device_config_read(handle: usize, offset: usize, width: usize) -> i64 {
    let arg = offset | (width << DEVICE_CONFIG_WIDTH_SHIFT);
    // SAFETY: numbers.
    unsafe { syscall(SYS_DEVICE_CONFIG, handle, arg, 0) }
}

/// Write `width` bytes of the PCI configuration space at `offset`.
pub fn device_config_write(handle: usize, offset: usize, width: usize, value: u32) -> i64 {
    let arg = offset | (width << DEVICE_CONFIG_WIDTH_SHIFT) | DEVICE_CONFIG_WRITE;
    // SAFETY: numbers.
    unsafe { syscall(SYS_DEVICE_CONFIG, handle, arg, value as usize) }
}

/// Make the held device a network interface of the system; `ring_phys` - the
/// physical address of the ring from [`dma_alloc`].
pub fn netdev_register(handle: usize, ring_phys: u64) -> i64 {
    // SAFETY: numbers.
    unsafe { syscall(SYS_NETDEV, NETDEV_REGISTER, handle, ring_phys as usize) }
}

/// The held device is a Wi-Fi card of the system: its ring (`WIFIRING_*`,
/// physical address from [`dma_alloc`]).
pub fn wifidev_register(handle: usize, ring_phys: u64) -> i64 {
    // SAFETY: numbers.
    unsafe { syscall(SYS_NETDEV, NETDEV_WIFI_REGISTER, handle, ring_phys as usize) }
}

/// The held device is a removable disk of the system (22.12): its block ring
/// (`BLKRING_*`, physical address from [`dma_alloc`]).
pub fn blockdev_register(handle: usize, ring_phys: u64) -> i64 {
    // SAFETY: numbers.
    unsafe { syscall(SYS_NETDEV, NETDEV_BLOCK_REGISTER, handle, ring_phys as usize) }
}

/// Take the interface away.
pub fn netdev_unregister(handle: usize) -> i64 {
    // SAFETY: numbers.
    unsafe { syscall(SYS_NETDEV, NETDEV_UNREGISTER, handle, 0) }
}

/// "Frames are in the rx ring": wake the kernel's network task now.
pub fn netdev_doorbell() -> i64 {
    // SAFETY: numbers.
    unsafe { syscall(SYS_NETDEV, NETDEV_DOORBELL, 0, 0) }
}

/// A line of the log that goes to the kernel in **one** `write`: a line made of
/// several writes would be cut by the output of other programs, and the log
/// (and the test bench that reads it) would see pieces.
///
/// A full buffer is sent early, on a character boundary.
pub struct Line {
    buffer: [u8; Self::MAX],
    used: usize,
    fd: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    pub const MAX: usize = 192;

    /// A line for standard output.
    #[must_use]
    pub const fn new() -> Self {
        Self { buffer: [0; Self::MAX], used: 0, fd: FD_STDOUT }
    }

    /// A line for standard error, the system log.
    #[must_use]
    pub const fn to_log() -> Self {
        Self { buffer: [0; Self::MAX], used: 0, fd: FD_STDERR }
    }

    /// Text.
    pub fn str(&mut self, text: &str) -> &mut Self {
        for ch in text.chars() {
            let mut utf8 = [0u8; 4];
            let bytes = ch.encode_utf8(&mut utf8).as_bytes();
            if self.used + bytes.len() > Self::MAX {
                self.flush();
            }
            self.buffer[self.used..self.used + bytes.len()].copy_from_slice(bytes);
            self.used += bytes.len();
        }
        self
    }

    /// A decimal number.
    pub fn num(&mut self, value: u64) -> &mut Self {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        let mut rest = value;
        loop {
            at -= 1;
            digits[at] = b'0' + (rest % 10) as u8;
            rest /= 10;
            if rest == 0 {
                break;
            }
        }
        self.str(core::str::from_utf8(&digits[at..]).unwrap_or("?"))
    }

    /// A signed decimal number.
    pub fn signed(&mut self, value: i64) -> &mut Self {
        if value < 0 {
            self.str("-");
        }
        self.num(value.unsigned_abs())
    }

    /// `0x` and the number in hex, `digits` long (1..=16).
    pub fn hex(&mut self, value: u64, digits: usize) -> &mut Self {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let digits = digits.clamp(1, 16);
        let mut text = [0u8; 16];
        for at in 0..digits {
            text[digits - 1 - at] = HEX[((value >> (4 * at)) & 0xF) as usize];
        }
        self.str("0x").str(core::str::from_utf8(&text[..digits]).unwrap_or("?"))
    }

    /// End the line and send it.
    pub fn end(&mut self) {
        self.str("\n");
        self.flush();
    }

    /// Send what there is, without a line break.
    pub fn send(&mut self) {
        self.flush();
    }

    fn flush(&mut self) {
        if self.used > 0 {
            write(self.fd, &self.buffer[..self.used]);
            self.used = 0;
        }
    }
}

/// A line to standard output.
pub fn println(text: &str) {
    Line::new().str(text).end();
}

/// A line to the system log.
pub fn eprintln(text: &str) {
    Line::to_log().str(text).end();
}

/// A panic of the host is the host's business: say where, and end the
/// process. The kernel takes the device back, `drvd` starts the host again.
/// Formatted into a buffer on the stack - the panic may be the heap running out.
#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    struct Text {
        bytes: [u8; 320],
        len: usize,
    }
    impl core::fmt::Write for Text {
        fn write_str(&mut self, text: &str) -> core::fmt::Result {
            let take = text.len().min(self.bytes.len() - self.len);
            self.bytes[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
            self.len += take;
            Ok(())
        }
    }
    let mut text = Text { bytes: [0; 320], len: 0 };
    let _ = core::fmt::Write::write_str(&mut text, "ldhost: panic");
    if let Some(at) = info.location() {
        let _ = core::fmt::write(&mut text, format_args!(" at {}:{}:{}", at.file(), at.line(), at.column()));
    }
    let _ = core::fmt::write(&mut text, format_args!(": {}", info.message()));
    let line = match core::str::from_utf8(&text.bytes[..text.len]) {
        Ok(line) => line,
        Err(error) => core::str::from_utf8(&text.bytes[..error.valid_up_to()]).unwrap_or("ldhost: panic"),
    };
    println(line);
    exit(101)
}

/// Exit code of a program whose stack canary was overwritten (128 + SIGABRT,
/// as on Unix).
pub const EXIT_STACK_SMASHED: i64 = 134;

/// Where a function whose stack canary does not match comes
/// (`-Z stack-protector=strong`; the reference value is `__stack_chk_guard`,
/// the first word of the process page, see `ldhost.ld`). The frame is spoiled:
/// say it and die without returning.
#[unsafe(no_mangle)]
pub extern "C" fn __stack_chk_fail() -> ! {
    write(FD_STDERR, b"ldhost: stack smashing detected, aborting\n");
    exit(EXIT_STACK_SMASHED)
}
