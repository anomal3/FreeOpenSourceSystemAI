// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! Raw system calls of the FossAi kernel and their numbers.
//! Сырые системные вызовы ядра FossAi и их номера.
//!
//! **EN.** The numbers, argument encodings, error codes and the layout of the
//! network ring are written out here as numbers - the description of the
//! interface the kernel promises to every program (a number never moves, a new
//! call gets a new one), so that this crate links no crate of FossAi under
//! GPL-3.0. The full description of each call is in the kernel's documentation
//! (`crates/user-abi` of the FossAi tree). The safe wrappers are in
//! [`crate::pci`], [`crate::dma`], [`crate::net`], [`crate::time`]; use this
//! module only for what they lack.
//!
//! **RU.** Номера, кодировка аргументов, коды ошибок и раскладка сетевого
//! кольца - описание интерфейса, которое ядро обещает любой программе (номер
//! не переезжает никогда). Безопасные обёртки - в [`crate::pci`],
//! [`crate::dma`], [`crate::net`], [`crate::time`].

/// `(fd, ptr, len) -> bytes written`.
pub const SYS_WRITE: usize = 1;
/// `(code) -> never`.
pub const SYS_EXIT: usize = 2;
/// `() -> 0`: give the processor away.
pub const SYS_YIELD: usize = 3;
/// `() -> milliseconds since boot`.
pub const SYS_UPTIME: usize = 4;
/// `(path ptr, len, flags) -> descriptor` (flags 0 - for reading).
pub const SYS_OPEN: usize = 5;
/// `(fd, ptr, len) -> bytes read` (0 - the end).
pub const SYS_READ: usize = 6;
/// `(fd) -> 0`.
pub const SYS_CLOSE: usize = 7;
/// `(ms) -> 0`.
pub const SYS_SLEEP: usize = 12;
/// `(len, flags, hint) -> address`: anonymous memory, zeroed.
pub const SYS_MMAP: usize = 42;
/// `(addr, len) -> 0`.
pub const SYS_MUNMAP: usize = 43;
/// `(buf, len, 0) -> bytes`: the census of devices (text, a line per device).
pub const SYS_DEVICES: usize = 61;
/// `(vendor << 16 | device, index | flags) -> handle`: take a PCI function.
pub const SYS_DEVICE_OPEN: usize = 68;
/// `(handle, bar) -> address`: map a memory BAR, uncached, whole.
/// With [`DEVICE_MAP_SIZE`] in `bar`: its size (an I/O BAR: ports), nothing mapped.
pub const SYS_DEVICE_MAP: usize = 69;
/// `(handle, ms) -> interrupts since the last call` (0 - the time ran out).
pub const SYS_DEVICE_WAIT: usize = 70;
/// `(len, &mut phys, limit) -> address`: physically contiguous, uncached, zeroed.
pub const SYS_DMA_ALLOC: usize = 71;
/// `(handle, offset | width << 16 | write << 24, value) -> value`: configuration space.
pub const SYS_DEVICE_CONFIG: usize = 105;
/// `(op, handle, ring phys)`: a network interface that lives in a program.
pub const SYS_NETDEV: usize = 106;
/// `(handle, port | width << 16 | write << 24, value) -> value`: port I/O in an I/O BAR.
pub const SYS_DEVICE_PORT: usize = 107;

/// Standard output - the kernel log of a driver started by `drvd`.
pub const FD_STDOUT: usize = 1;
/// Standard error.
pub const FD_STDERR: usize = 2;

/// [`SYS_DEVICE_OPEN`]: ask for the INTx line even when the card has MSI.
pub const DEVICE_OPEN_INTX: usize = 1 << 16;
/// [`SYS_DEVICE_MAP`]: only the size.
pub const DEVICE_MAP_SIZE: usize = 1 << 16;
/// [`SYS_DEVICE_CONFIG`], [`SYS_DEVICE_PORT`]: write (bit 24).
pub const DEVICE_WRITE: usize = 1 << 24;
/// [`SYS_DEVICE_CONFIG`], [`SYS_DEVICE_PORT`]: the width (1, 2, 4) in bits 16-23.
pub const DEVICE_WIDTH_SHIFT: usize = 16;
/// Devices a program may hold at once.
pub const MAX_DEVICES: usize = 2;
/// DMA memory a program may hold in all.
pub const MAX_DMA_BYTES: usize = 16 * 1024 * 1024;

/// [`SYS_NETDEV`]: register the interface.
pub const NETDEV_REGISTER: usize = 1;
/// [`SYS_NETDEV`]: take the interface away.
pub const NETDEV_UNREGISTER: usize = 2;
/// [`SYS_NETDEV`]: frames are in the rx ring - wake the network task.
pub const NETDEV_DOORBELL: usize = 3;
/// The ring header names the driver at [`NETRING_NAME_AT`] (`<name> (linux)`).
pub const NETDEV_DRIVER_NAMED: u32 = 0xFFFF;
/// As [`NETDEV_DRIVER_NAMED`], a driver written in Rust (`<name> (rust)`,
/// kernels from 21.12; an older kernel refuses the ring - use NAMED there).
pub const NETDEV_DRIVER_RUST: u32 = 0xFFFE;

/// First word of the ring header: `LDN1`.
pub const NETRING_MAGIC: u32 = 0x314E_444C;
/// Slots in each direction.
pub const NETRING_SLOTS: usize = 32;
/// Bytes of a slot: `u16` length, two spare bytes, the frame.
pub const NETRING_SLOT_BYTES: usize = 2048;
/// The header takes a page.
pub const NETRING_HEADER_BYTES: usize = 4096;
/// The whole ring: header, rx slots, tx slots.
pub const NETRING_BYTES: usize = NETRING_HEADER_BYTES + 2 * NETRING_SLOTS * NETRING_SLOT_BYTES;
pub const NETRING_MAGIC_AT: usize = 0;
pub const NETRING_DRIVER_AT: usize = 4;
pub const NETRING_MAC_AT: usize = 8;
/// `u32`, bit 0 - the cable is in.
pub const NETRING_LINK_AT: usize = 16;
/// `u32`, Mbit/s.
pub const NETRING_SPEED_AT: usize = 20;
pub const NETRING_NAME_AT: usize = 32;
pub const NETRING_NAME_BYTES: usize = 24;
/// rx head (the program writes), rx tail (the kernel), tx head (the kernel), tx tail (the program).
pub const NETRING_RX_HEAD_AT: usize = 64;
pub const NETRING_RX_TAIL_AT: usize = 128;
pub const NETRING_TX_HEAD_AT: usize = 192;
pub const NETRING_TX_TAIL_AT: usize = 256;

/// No such system call (an older kernel).
pub const ERR_NO_SYSCALL: i64 = -2;
pub const ERR_BAD_ADDRESS: i64 = -3;
pub const ERR_NOT_FOUND: i64 = -4;
pub const ERR_PERMISSION: i64 = -5;
pub const ERR_BAD_FD: i64 = -6;
pub const ERR_IO: i64 = -8;
pub const ERR_UNSUPPORTED: i64 = -9;
pub const ERR_EXISTS: i64 = -14;
pub const ERR_NO_SPACE: i64 = -16;
pub const ERR_AGAIN: i64 = -17;
pub const ERR_LIMIT: i64 = -24;

/// A system call: `number` and three arguments; the answer (negative - an
/// `ERR_*` code). x86-64: `int 0x80`, number in `rax`, arguments in `rdi`,
/// `rsi`, `rdx`. AArch64: `svc #0`, number in `x8`, arguments in `x0`-`x2`.
///
/// Системный вызов: номер и три аргумента; ответ (отрицательный - код `ERR_*`).
///
/// # Safety
///
/// The arguments must mean what the call expects: a pointer points to live
/// memory of the program, a length stays inside it.
#[inline]
pub unsafe fn syscall(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let answer: i64;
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
        answer
    }
    #[cfg(all(target_arch = "aarch64", target_os = "none"))]
    {
        let answer: i64;
        // SAFETY: the contract of the function; `svc #0` enters the kernel.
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
    #[cfg(not(target_os = "none"))]
    {
        // On a development machine (tests of the crate): no kernel.
        let _ = (number, a0, a1, a2);
        ERR_NO_SYSCALL
    }
}

/// Write bytes to a descriptor; bytes written or an error.
pub fn write(fd: usize, bytes: &[u8]) -> i64 {
    // SAFETY: the slice is the program's, its own length.
    unsafe { syscall(SYS_WRITE, fd, bytes.as_ptr() as usize, bytes.len()) }
}

/// End the program with `code` (`drvd` logs it).
/// Завершить программу с кодом `code`.
pub fn exit(code: i64) -> ! {
    // SAFETY: a number; the call does not come back.
    unsafe { syscall(SYS_EXIT, code as usize, 0, 0) };
    #[allow(clippy::empty_loop)]
    loop {
        core::hint::spin_loop();
    }
}

/// `len` bytes of zeroed anonymous memory: the address, or an error.
pub fn mmap(len: usize) -> i64 {
    // SAFETY: numbers; the kernel gives memory, it reads none.
    unsafe { syscall(SYS_MMAP, len, 0, 0) }
}

/// Give back memory of [`mmap`].
///
/// # Safety
///
/// `addr..addr+len` came from [`mmap`] and nothing uses it any more.
pub unsafe fn munmap(addr: usize, len: usize) -> i64 {
    // SAFETY: the caller's contract.
    unsafe { syscall(SYS_MUNMAP, addr, len, 0) }
}

/// Read a whole small file (firmware, a config) into a vector; `None` when it
/// cannot be opened. Прочитать небольшой файл целиком (прошивка, настройки).
pub fn read_file(path: &str) -> Option<alloc::vec::Vec<u8>> {
    // SAFETY: the path is a live slice for the call.
    let fd = unsafe { syscall(SYS_OPEN, path.as_ptr() as usize, path.len(), 0) };
    if fd < 0 {
        return None;
    }
    let mut out = alloc::vec::Vec::new();
    let mut chunk = alloc::vec![0u8; 16 * 1024];
    loop {
        // SAFETY: the buffer is live and writable for the call.
        let got = unsafe { syscall(SYS_READ, fd as usize, chunk.as_mut_ptr() as usize, chunk.len()) };
        if got <= 0 {
            break;
        }
        out.extend_from_slice(&chunk[..got as usize]);
    }
    // SAFETY: a number.
    unsafe { syscall(SYS_CLOSE, fd as usize, 0, 0) };
    Some(out)
}
