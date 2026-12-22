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
/// `(ptr, len, flags) -> descriptor`: open a file (flags 0 - for reading).
pub const SYS_OPEN: usize = 5;
/// `(fd, ptr, len) -> bytes read` (0 - the end of the file).
pub const SYS_READ: usize = 6;
/// `(fd) -> 0`.
pub const SYS_CLOSE: usize = 7;
/// `(ms) -> 0`.
pub const SYS_SLEEP: usize = 12;
/// `(len, flags, hint) -> address`: anonymous memory, zeroed.
pub const SYS_MMAP: usize = 42;
/// `(addr, len) -> 0`: give back memory of [`SYS_MMAP`].
pub const SYS_MUNMAP: usize = 43;
/// [`SYS_MMAP`]: memory for code the program writes itself - each page is
/// either writable or executable, the kernel switches on access (W^X).
pub const MAP_JIT: usize = 4;
/// `(vendor << 16 | device, index) -> handle`: take a PCI function as its driver.
pub const SYS_DEVICE_OPEN: usize = 68;
/// `(handle, bar) -> address`: map a register window (uncached, whole BAR).
/// With [`DEVICE_MAP_SIZE`] in the second argument: the size of the memory
/// BAR in bytes, nothing mapped (11.12).
pub const SYS_DEVICE_MAP: usize = 69;
/// `(handle, ms) -> interrupts since the last call` (0 - the time ran out).
pub const SYS_DEVICE_WAIT: usize = 70;
/// `(len, &mut phys, limit) -> address`: physically contiguous, uncached,
/// zeroed. `limit` (13.12) - the highest physical address the device reaches,
/// 0 - any; memory above it is refused.
pub const SYS_DMA_ALLOC: usize = 71;
/// `(handle, offset | width << 16 | write << 24, value) -> value`: the PCI
/// configuration space of the held device (legacy 256 bytes).
pub const SYS_DEVICE_CONFIG: usize = 105;
/// `(op, handle, ring phys)`: a network interface that lives in a program.
pub const SYS_NETDEV: usize = 106;
/// `(handle, port | width << 16 | write << 24, value) -> value` (13.12): port
/// I/O inside an I/O BAR of the held device.
pub const SYS_DEVICE_PORT: usize = 107;

// --- Arguments ------------------------------------------------------------------

/// Standard output.
pub const FD_STDOUT: usize = 1;
/// Standard error: the system log.
pub const FD_STDERR: usize = 2;

/// [`SYS_DEVICE_CONFIG`]: write (bit 24 of the second argument); without it - read.
pub const DEVICE_CONFIG_WRITE: usize = 1 << 24;
/// [`SYS_DEVICE_CONFIG`]: the width (1, 2, 4) sits in bits 16-23.
pub const DEVICE_CONFIG_WIDTH_SHIFT: usize = 16;

/// [`SYS_DEVICE_PORT`]: write (bit 24 of the second argument).
pub const DEVICE_PORT_WRITE: usize = 1 << 24;
/// [`SYS_DEVICE_PORT`]: the width (1, 2, 4) sits in bits 16-23.
pub const DEVICE_PORT_WIDTH_SHIFT: usize = 16;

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
/// The name of the driver is in the header at [`NETRING_NAME_AT`] (13.12):
/// any driver of the host, shown as `<name> (linux)`.
pub const NETDEV_DRIVER_NAMED: u32 = 0xFFFF;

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
/// Header: the driver's name for [`NETDEV_DRIVER_NAMED`], zero-terminated.
pub const NETRING_NAME_AT: usize = 32;
/// Header: room for the name with its zero.
pub const NETRING_NAME_BYTES: usize = 24;
/// Header: `u32` rx head (the program writes).
pub const NETRING_RX_HEAD_AT: usize = 64;
/// Header: `u32` rx tail (the kernel writes).
pub const NETRING_RX_TAIL_AT: usize = 128;
/// Header: `u32` tx head (the kernel writes).
pub const NETRING_TX_HEAD_AT: usize = 192;
/// Header: `u32` tx tail (the program writes).
pub const NETRING_TX_TAIL_AT: usize = 256;

// --- The Wi-Fi ring (SYS_NETDEV, NETDEV_WIFI_REGISTER; 13.12) ---------------------
//
// The host is a "fullmac" card for the kernel: scan, connect (mac80211 inside
// the host authenticates and associates), keys, authorize; the 4-way
// handshake is the kernel's supplicant over EAPOL frames of the data ring. A
// page of header, then slots of 2048 bytes: data rx (host -> kernel, Ethernet
// frames), data tx (kernel -> host), events (host -> kernel), commands
// (kernel -> host). A data slot: `u16` length, the frame from 4. An event or
// command slot: `u16` payload length, `u16` type, the payload from 4. Indexes
// are free-running `u32`, each written by one side.

/// [`SYS_NETDEV`]: register the Wi-Fi ring of the held device.
pub const NETDEV_WIFI_REGISTER: usize = 4;
/// First word of the header: `LDW1`.
pub const WIFIRING_MAGIC: u32 = 0x3157_444C;
pub const WIFIRING_MAGIC_AT: usize = 0;
/// `u32` driver id, `WIFIDEV_DRIVER_*`.
pub const WIFIRING_DRIVER_AT: usize = 4;
/// Six bytes of the hardware address.
pub const WIFIRING_MAC_AT: usize = 8;
/// `u32`: bit 0 ready, bit 1 2.4 GHz, bit 2 5 GHz, bit 3 6 GHz, bit 4 radio off.
pub const WIFIRING_FLAGS_AT: usize = 16;
/// 64 bytes of UTF-8, zero-terminated: the product.
pub const WIFIRING_PRODUCT_AT: usize = 32;
pub const WIFIRING_PRODUCT_BYTES: usize = 64;
pub const WIFIRING_RX_HEAD_AT: usize = 256;
pub const WIFIRING_RX_TAIL_AT: usize = 320;
pub const WIFIRING_TX_HEAD_AT: usize = 384;
pub const WIFIRING_TX_TAIL_AT: usize = 448;
pub const WIFIRING_EVT_HEAD_AT: usize = 512;
pub const WIFIRING_EVT_TAIL_AT: usize = 576;
pub const WIFIRING_CMD_HEAD_AT: usize = 640;
pub const WIFIRING_CMD_TAIL_AT: usize = 704;
pub const WIFIRING_HEADER_BYTES: usize = 4096;
pub const WIFIRING_SLOT_BYTES: usize = 2048;
pub const WIFIRING_DATA_SLOTS: usize = 32;
pub const WIFIRING_EVT_SLOTS: usize = 32;
pub const WIFIRING_CMD_SLOTS: usize = 16;
/// The whole ring: 4096 + 112 slots.
pub const WIFIRING_BYTES: usize = WIFIRING_HEADER_BYTES
    + (2 * WIFIRING_DATA_SLOTS + WIFIRING_EVT_SLOTS + WIFIRING_CMD_SLOTS) * WIFIRING_SLOT_BYTES;
/// Commands.
pub const WIFI_CMD_SCAN: u16 = 1;
pub const WIFI_CMD_CONNECT: u16 = 2;
pub const WIFI_CMD_DISCONNECT: u16 = 3;
pub const WIFI_CMD_ADD_KEY: u16 = 4;
pub const WIFI_CMD_AUTHORIZE: u16 = 5;
pub const WIFI_CMD_POWER: u16 = 6;
pub const WIFI_CMD_DEL_KEYS: u16 = 7;
/// Driver ids: the kernel names the card `<driver> (linux)`.
pub const WIFIDEV_DRIVER_HWSIM: u32 = 1;
pub const WIFIDEV_DRIVER_IWLWIFI: u32 = 2;
pub const WIFIDEV_DRIVER_ATH9K: u32 = 3;
pub const WIFIDEV_DRIVER_ATH10K: u32 = 4;
pub const WIFIDEV_DRIVER_ATH11K: u32 = 5;
pub const WIFIDEV_DRIVER_RTW88: u32 = 6;
pub const WIFIDEV_DRIVER_RTW89: u32 = 7;
pub const WIFIDEV_DRIVER_MT76: u32 = 8;
pub const WIFIDEV_DRIVER_BRCMFMAC: u32 = 9;
pub const WIFIDEV_DRIVER_RTLWIFI: u32 = 10;
pub const WIFIDEV_DRIVER_BRCMSMAC: u32 = 11;
pub const WIFIDEV_DRIVER_BROADCOM_WL: u32 = 12;

// --- The block ring (SYS_NETDEV, NETDEV_BLOCK_REGISTER; 22.12) --------------------
//
// A card reader in the host is a removable disk of the kernel: a page of
// header (the medium, its size, one request at a time), then the data of the
// request. The kernel writes the request (op, lba, count; the data of a
// write), then bumps the request sequence and kicks the host (as a frame of
// the network ring does); the host does it, writes the status (0 or -errno)
// and the data of a read, then sets the done sequence to the request's and
// rings `NETDEV_DOORBELL`. The medium fields and the generation (bumped on
// every insert and removal) are the host's; it rings the doorbell after
// changing them.

/// [`SYS_NETDEV`]: register the block ring of the held device.
pub const NETDEV_BLOCK_REGISTER: usize = 5;
/// First word of the header: `LDB1`.
pub const BLKRING_MAGIC: u32 = 0x3142_444C;
pub const BLKRING_MAGIC_AT: usize = 0;
/// `u32`: [`BLKRING_FLAG_MEDIA`], [`BLKRING_FLAG_READ_ONLY`].
pub const BLKRING_FLAGS_AT: usize = 4;
/// `u32`: bytes of a sector (512).
pub const BLKRING_SECTOR_SIZE_AT: usize = 8;
/// `u32`: bumped on every insert and removal of the medium.
pub const BLKRING_GENERATION_AT: usize = 12;
/// `u64`: sectors of the medium.
pub const BLKRING_SECTORS_AT: usize = 16;
/// `u32`: the most sectors of one request (the data area or less).
pub const BLKRING_MAX_SECTORS_AT: usize = 24;
/// The driver's name, zero-terminated (`rtsx_pci`, `sdhci-pci`).
pub const BLKRING_NAME_AT: usize = 32;
pub const BLKRING_NAME_BYTES: usize = 24;
/// The medium, UTF-8, zero-terminated (`SDHC SC16G 14.8 GiB`).
pub const BLKRING_PRODUCT_AT: usize = 64;
pub const BLKRING_PRODUCT_BYTES: usize = 64;
/// `u32` request sequence (the kernel writes).
pub const BLKRING_REQ_SEQ_AT: usize = 256;
/// `u32` [`BLK_OP_READ`], [`BLK_OP_WRITE`], [`BLK_OP_FLUSH`].
pub const BLKRING_REQ_OP_AT: usize = 260;
/// `u32` sectors of the request.
pub const BLKRING_REQ_COUNT_AT: usize = 264;
/// `u64` first sector of the request.
pub const BLKRING_REQ_LBA_AT: usize = 272;
/// `u32` done sequence (the host writes).
pub const BLKRING_DONE_SEQ_AT: usize = 320;
/// `i32` status of the done request: 0 or -errno of Linux.
pub const BLKRING_DONE_STATUS_AT: usize = 324;
pub const BLKRING_HEADER_BYTES: usize = 4096;
/// The data of one request.
pub const BLKRING_DATA_BYTES: usize = 65536;
/// The whole ring.
pub const BLKRING_BYTES: usize = BLKRING_HEADER_BYTES + BLKRING_DATA_BYTES;
/// A medium is in.
pub const BLKRING_FLAG_MEDIA: u32 = 1;
/// It must not be written.
pub const BLKRING_FLAG_READ_ONLY: u32 = 2;
pub const BLK_OP_READ: u32 = 1;
pub const BLK_OP_WRITE: u32 = 2;
pub const BLK_OP_FLUSH: u32 = 3;

// --- Errors (negative answers) --------------------------------------------------

/// Not allowed.
pub const ERR_PERMISSION: i64 = -5;
/// No such descriptor or device number.
pub const ERR_BAD_FD: i64 = -6;

// --- The process page -------------------------------------------------------------

/// The read-only page the kernel maps into every program; its first word is the
/// stack canary reference (`__stack_chk_guard` in `ldhost.ld`).
pub const PROCESS_PAGE: usize = 0x0000_0080_60c0_0000;
