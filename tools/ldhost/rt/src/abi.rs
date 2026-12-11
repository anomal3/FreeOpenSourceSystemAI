// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! ABI ядра FossAi, номера стабильны.
//!
//! The system call numbers, argument encodings, error codes and the layout of
//! the network ring that the host needs - written out here as numbers, so that
//! the host does not link the kernel's crate `user-abi` (GPL-3.0). They are the
//! description of an interface (facts), not code: the kernel promises them to
//! programs built at any time (`docs/LINUX_DRIVER_HOST.md`, section 5). A number
//! is never moved; a new call gets a new number. The full description of each
//! call is in the kernel's documentation of the system calls.

// --- System calls -------------------------------------------------------------

/// `(fd, ptr, len) -> bytes written`.
pub const SYS_WRITE: usize = 1;
/// `(code) -> never`.
pub const SYS_EXIT: usize = 2;
/// `() -> 0`: give the processor away.
pub const SYS_YIELD: usize = 3;
/// `() -> milliseconds since boot`.
pub const SYS_UPTIME: usize = 4;
/// `(ms) -> 0`.
pub const SYS_SLEEP: usize = 12;
/// `(len, flags, hint) -> address`: anonymous memory, zeroed.
pub const SYS_MMAP: usize = 42;
/// `(vendor << 16 | device, index) -> handle`: take a PCI function as its driver.
pub const SYS_DEVICE_OPEN: usize = 68;
/// `(handle, bar) -> address`: map a register window (uncached, whole BAR).
/// With [`DEVICE_MAP_SIZE`] in the second argument: the size of the memory
/// BAR in bytes, nothing mapped (11.12).
pub const SYS_DEVICE_MAP: usize = 69;
/// `(handle, ms) -> interrupts since the last call` (0 - the time ran out).
pub const SYS_DEVICE_WAIT: usize = 70;
/// `(len, &mut phys) -> address`: physically contiguous, uncached, zeroed.
pub const SYS_DMA_ALLOC: usize = 71;
/// `(handle, offset | width << 16 | write << 24, value) -> value`: the PCI
/// configuration space of the held device (legacy 256 bytes).
pub const SYS_DEVICE_CONFIG: usize = 105;
/// `(op, handle, ring phys)`: a network interface that lives in a program.
pub const SYS_NETDEV: usize = 106;

// --- Arguments ------------------------------------------------------------------

/// Standard output.
pub const FD_STDOUT: usize = 1;
/// Standard error: the system log.
pub const FD_STDERR: usize = 2;

/// [`SYS_DEVICE_CONFIG`]: write (bit 24 of the second argument); without it - read.
pub const DEVICE_CONFIG_WRITE: usize = 1 << 24;
/// [`SYS_DEVICE_CONFIG`]: the width (1, 2, 4) sits in bits 16-23.
pub const DEVICE_CONFIG_WIDTH_SHIFT: usize = 16;

/// [`SYS_DEVICE_MAP`]: only say how big the memory BAR is (bit 16 of the
/// second argument).
pub const DEVICE_MAP_SIZE: usize = 1 << 16;

/// [`SYS_NETDEV`]: register the interface.
pub const NETDEV_REGISTER: usize = 1;
/// [`SYS_NETDEV`]: take the interface away.
pub const NETDEV_UNREGISTER: usize = 2;
/// [`SYS_NETDEV`]: "frames are in the rx ring" - wake the kernel's network task.
pub const NETDEV_DOORBELL: usize = 3;
/// Driver id in the ring header: Intel e1000 (the kernel names the interface
/// `e1000 (linux)`).
pub const NETDEV_DRIVER_E1000: u32 = 1;
/// Intel e1000e (11.12): `e1000e (linux)`.
pub const NETDEV_DRIVER_E1000E: u32 = 2;
/// Intel igb: `igb (linux)`.
pub const NETDEV_DRIVER_IGB: u32 = 3;
/// Intel igc: `igc (linux)`.
pub const NETDEV_DRIVER_IGC: u32 = 4;
/// Realtek r8169: `r8169 (linux)`.
pub const NETDEV_DRIVER_R8169: u32 = 5;

// --- The network ring (SYS_NETDEV) ------------------------------------------------
//
// One page of header, then `NETRING_SLOTS` slots for frames from the card to
// the kernel (rx), then as many from the kernel to the card (tx). A slot: `u16`
// length at 0, the frame from 4. The four indexes are free-running `u32`
// counters, each written by one side: rx head - the program, rx tail - the
// kernel, tx head - the kernel, tx tail - the program.

/// First word of the header: `LDN1`.
pub const NETRING_MAGIC: u32 = 0x314E_444C;
/// Slots in each direction.
pub const NETRING_SLOTS: usize = 32;
/// Bytes of one slot: `u16` length, two spare bytes, the frame.
pub const NETRING_SLOT_BYTES: usize = 2048;
/// The header takes one page.
pub const NETRING_HEADER_BYTES: usize = 4096;
/// The whole ring.
pub const NETRING_BYTES: usize = NETRING_HEADER_BYTES + 2 * NETRING_SLOTS * NETRING_SLOT_BYTES;
/// Header: `u32` [`NETRING_MAGIC`].
pub const NETRING_MAGIC_AT: usize = 0;
/// Header: `u32` driver id, `NETDEV_DRIVER_*`.
pub const NETRING_DRIVER_AT: usize = 4;
/// Header: six bytes of the hardware address.
pub const NETRING_MAC_AT: usize = 8;
/// Header: `u32`, bit 0 - the cable is in.
pub const NETRING_LINK_AT: usize = 16;
/// Header: `u32`, Mbit/s (0 - unknown).
pub const NETRING_SPEED_AT: usize = 20;
/// Header: `u32` rx head (the program writes).
pub const NETRING_RX_HEAD_AT: usize = 64;
/// Header: `u32` rx tail (the kernel writes).
pub const NETRING_RX_TAIL_AT: usize = 128;
/// Header: `u32` tx head (the kernel writes).
pub const NETRING_TX_HEAD_AT: usize = 192;
/// Header: `u32` tx tail (the program writes).
pub const NETRING_TX_TAIL_AT: usize = 256;

// --- Errors (negative answers) --------------------------------------------------

/// Not allowed.
pub const ERR_PERMISSION: i64 = -5;
/// No such descriptor or device number.
pub const ERR_BAD_FD: i64 = -6;

// --- The process page -------------------------------------------------------------

/// The read-only page the kernel maps into every program; its first word is the
/// stack canary reference (`__stack_chk_guard` in `ldhost.ld`).
pub const PROCESS_PAGE: usize = 0x0000_0080_60c0_0000;
