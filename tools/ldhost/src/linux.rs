// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! The seam with the Linux layer (`compat/`, C): what the layer gives the
//! host (`ldh_*`) and what the host gives the layer (`ldh_host_*`). The C
//! side of the same list is `compat/include/ldhost/host.h`; the two are kept
//! in step by hand, a signature at a time.

use core::alloc::Layout;
use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char, c_int, c_long, c_void};

use ldhost_rt::abi::{FD_STDOUT, NETRING_SLOT_BYTES, NETRING_SLOTS};
use ldhost_rt::{
    Line, close, device_bar_size, device_config_read, device_config_write, device_map,
    device_port_read, device_port_write, device_wait, exit, mmap_at, munmap, netdev_doorbell, open_read,
    read, sleep_ms, uptime_ms, write,
};

use crate::{Ring, clock, dma};

// --- The layer (compat/src/*.c and the drivers) --------------------------------

unsafe extern "C" {
    fn ldh_modules_init() -> c_int;
    fn ldh_wl_selftest() -> c_int;
    fn ldh_pci_claims(vendor: u16, device: u16) -> *const c_char;
    fn ldh_pci_claims_class(vendor: u16, device: u16, class: u32) -> *const c_char;
    fn ldh_pci_probe(handle: c_long, address: *const c_char) -> c_int;
    fn ldh_netdev_first() -> *mut c_void;
    fn ldh_netdev_name(netdev: *mut c_void) -> *const c_char;
    fn ldh_netdev_driver(netdev: *mut c_void) -> *const c_char;
    fn ldh_netdev_mac(netdev: *mut c_void, mac: *mut u8);
    fn ldh_netdev_open(netdev: *mut c_void) -> c_int;
    fn ldh_netdev_xmit(netdev: *mut c_void, frame: *const u8, len: u32) -> c_int;
    fn ldh_netdev_rx_frames(netdev: *mut c_void) -> u64;
    fn ldh_netdev_tx_frames(netdev: *mut c_void) -> u64;
    fn ldh_poll(irqs: c_long) -> u32;
    fn ldh_blk_state(info: *mut BlkInfo) -> c_int;
    fn ldh_blk_rw(write: c_int, lba: u64, count: u32, buf: *mut c_void) -> c_int;
    fn ldh_blk_max_sectors() -> u32;
    fn ldh_blk_host() -> c_int;
}

/// `struct ldh_blk_info` of `compat/include/ldhost/blk.h` (22.12): the card
/// the block bridge serves.
#[repr(C)]
pub struct BlkInfo {
    pub generation: u32,
    pub present: u32,
    pub read_only: u32,
    pub sector_size: u32,
    pub sectors: u64,
    pub name: [u8; 64],
    pub driver: [u8; 24],
}

/// The card of the block bridge (the storage host; the others say "none").
pub fn blk_state() -> BlkInfo {
    let mut info = BlkInfo { generation: 0, present: 0, read_only: 0, sector_size: 0, sectors: 0, name: [0; 64], driver: [0; 24] };
    // SAFETY: the structure is the layer's, filled in place.
    unsafe { ldh_blk_state(&mut info) };
    info
}

/// Read or write `buf.len() / 512` sectors at `lba` through the MMC core: 0 or
/// -errno of Linux.
pub fn blk_rw(write: bool, lba: u64, buf: &mut [u8]) -> i32 {
    // SAFETY: the buffer is the caller's, `count` sectors long; the layer
    // copies through its own DMA buffer.
    unsafe { ldh_blk_rw(c_int::from(write), lba, (buf.len() / 512) as u32, buf.as_mut_ptr().cast()) }
}

/// Is this the storage host (`ldhost-storage`, the layer built with
/// `LDH_STORAGE`): the device is a card reader, not a network card.
pub fn storage_host() -> bool {
    // SAFETY: no arguments.
    unsafe { ldh_blk_host() != 0 }
}

/// The most sectors the card's host takes in one request.
pub fn blk_max_sectors() -> u32 {
    // SAFETY: no arguments.
    unsafe { ldh_blk_max_sectors() }
}

/// A text of C as `&str` ("?" if it is not UTF-8).
fn text<'a>(ptr: *const c_char) -> &'a str {
    if ptr.is_null() {
        return "?";
    }
    // SAFETY: the layer gives zero-terminated strings that live as long as
    // the driver (names of drivers and interfaces).
    unsafe { CStr::from_ptr(ptr) }.to_str().unwrap_or("?")
}

/// Run `module_init()` of every driver linked in; how many registered.
pub fn modules_init() -> i32 {
    // SAFETY: called once, before anything else of the layer.
    unsafe { ldh_modules_init() }
}

/// The driver of the layer that claims `vendor:device`, by its id table.
/// Load Broadcom's object of `wl` and ask it about a few cards (21.12; the
/// layer's own answer - not the wl host - is "no wl here", 3).
pub fn wl_selftest() -> i32 {
    // SAFETY: no arguments; the layer prints what it does.
    unsafe { ldh_wl_selftest() }
}

pub fn claims(vendor: u16, device: u16) -> Option<&'static str> {
    // SAFETY: numbers in, a static name or null out.
    let name = unsafe { ldh_pci_claims(vendor, device) };
    (!name.is_null()).then(|| text(name))
}

/// The same with the class of the card (`base << 16 | sub << 8 | interface`,
/// 22.12): drivers that take a whole class (sdhci-pci - every SD host
/// controller) are asked too.
pub fn claims_class(vendor: u16, device: u16, class: u32) -> Option<&'static str> {
    // SAFETY: numbers in, a static name or null out.
    let name = unsafe { ldh_pci_claims_class(vendor, device, class) };
    (!name.is_null()).then(|| text(name))
}

/// Probe the held function at `address` ("0000:00:04.0").
pub fn probe(handle: usize, address: &str) -> i32 {
    let mut buffer = [0u8; 32];
    let len = address.len().min(buffer.len() - 1);
    buffer[..len].copy_from_slice(&address.as_bytes()[..len]);
    // SAFETY: the handle is the held device; the address is zero-terminated.
    unsafe { ldh_pci_probe(handle as c_long, buffer.as_ptr().cast()) }
}

/// A `net_device` of the layer.
#[derive(Clone, Copy)]
pub struct NetDev(pub *mut c_void);

impl NetDev {
    /// The first registered interface.
    pub fn first() -> Option<Self> {
        // SAFETY: no arguments.
        let dev = unsafe { ldh_netdev_first() };
        (!dev.is_null()).then_some(Self(dev))
    }

    pub fn name(self) -> &'static str {
        // SAFETY: a live net_device of the layer.
        text(unsafe { ldh_netdev_name(self.0) })
    }

    /// The Linux driver behind it ("e1000").
    pub fn driver(self) -> &'static str {
        // SAFETY: as above.
        text(unsafe { ldh_netdev_driver(self.0) })
    }

    pub fn mac(self) -> [u8; 6] {
        let mut mac = [0u8; 6];
        // SAFETY: six bytes to write.
        unsafe { ldh_netdev_mac(self.0, mac.as_mut_ptr()) };
        mac
    }

    /// `dev_open()`: 0 or a negative errno.
    pub fn open(self) -> i32 {
        // SAFETY: a live net_device.
        unsafe { ldh_netdev_open(self.0) }
    }

    /// A frame to the wire: `false` - the driver's queue is full, offer it later.
    pub fn xmit(self, frame: &[u8]) -> bool {
        // SAFETY: the frame is ours for the call; the layer copies it.
        unsafe { ldh_netdev_xmit(self.0, frame.as_ptr(), frame.len() as u32) == 0 }
    }

    /// Frames received and sent through the driver.
    pub fn counters(self) -> (u64, u64) {
        // SAFETY: a live net_device.
        unsafe { (ldh_netdev_rx_frames(self.0), ldh_netdev_tx_frames(self.0)) }
    }
}

/// One turn of the layer's loop; how long the host may sleep.
pub fn poll(irqs: i64) -> u32 {
    // SAFETY: the layer's loop, from the host's only thread.
    unsafe { ldh_poll(irqs as c_long) }
}

// --- The host's state the layer reaches ------------------------------------------

struct State {
    /// The held device (for `ldh_host_wait_irq`).
    handle: usize,
    /// The network ring, once there is one.
    ring: Option<Ring>,
    /// The link as the driver last said it (before the ring exists too).
    link: (bool, u32),
    /// A frame went into the receive ring since the last doorbell.
    rx_pending: bool,
}

struct Global(UnsafeCell<State>);

// SAFETY: one thread.
unsafe impl Sync for Global {}

static STATE: Global = Global(UnsafeCell::new(State {
    handle: usize::MAX,
    ring: None,
    link: (false, 0),
    rx_pending: false,
}));

fn state() -> &'static mut State {
    // SAFETY: one thread; no reference is kept across a call into the layer.
    unsafe { &mut *STATE.0.get() }
}

pub fn set_handle(handle: usize) {
    state().handle = handle;
}

/// The ring is there: it gets the link the driver already reported.
pub fn set_ring(ring: Ring) {
    let st = state();
    ring.set_link(st.link.0, st.link.1);
    st.ring = Some(ring);
}

pub fn ring() -> Option<&'static Ring> {
    state().ring.as_ref()
}

/// Frames went to the kernel since the last call.
pub fn take_rx_pending() -> bool {
    core::mem::take(&mut state().rx_pending)
}

// --- What the host gives the layer (compat/include/ldhost/host.h) -------------------

#[unsafe(no_mangle)]
extern "C" fn ldh_host_log(text: *const u8, len: usize) {
    if text.is_null() {
        return;
    }
    // SAFETY: the layer passes its buffer and its length.
    write(FD_STDOUT, unsafe { core::slice::from_raw_parts(text, len) });
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_abort(text: *const u8, len: usize) -> ! {
    ldh_host_log(text, len);
    exit(101)
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_alloc(size: usize, align: usize) -> *mut c_void {
    let Ok(layout) = Layout::from_size_align(size.max(1), align.max(1)) else {
        return core::ptr::null_mut();
    };
    // SAFETY: a non-zero layout.
    unsafe { alloc::alloc::alloc(layout).cast() }
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_free(ptr: *mut c_void, size: usize, align: usize) {
    let Ok(layout) = Layout::from_size_align(size.max(1), align.max(1)) else {
        return;
    };
    if !ptr.is_null() {
        // SAFETY: the block came from `ldh_host_alloc` with this layout (the
        // layer keeps the size in front of it).
        unsafe { alloc::alloc::dealloc(ptr.cast(), layout) };
    }
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_dma_alloc(size: usize, align: usize, phys: *mut u64) -> *mut c_void {
    match dma::alloc(size, align) {
        Some((virt, bus)) => {
            if !phys.is_null() {
                // SAFETY: the layer passes a live u64.
                unsafe { phys.write(bus) };
            }
            virt as *mut c_void
        }
        None => core::ptr::null_mut(),
    }
}

/// The DMA mask of the device (13.12, `dma_set_mask`): new DMA memory comes
/// from below it. 0 - fine; -1 - memory already given lies above it.
/// DMA memory still to be had (13.12).
#[unsafe(no_mangle)]
extern "C" fn ldh_host_dma_left() -> usize {
    dma::left()
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_dma_limit(mask: u64) -> c_int {
    if dma::set_limit(mask) { 0 } else { -1 }
}

/// Port I/O of the held device (13.12, `SYS_DEVICE_PORT`); a read gives
/// all ones and a write is lost when the kernel refuses (the answer < 0).
#[unsafe(no_mangle)]
extern "C" fn ldh_host_port(port: u32, width: u32, write: c_int, value: u32) -> i64 {
    let handle = state().handle;
    let (port, width) = (port as u16, width as usize);
    if write != 0 {
        device_port_write(handle, port, width, value)
    } else {
        device_port_read(handle, port, width)
    }
}

/// Files for `request_firmware` (13.12): open for reading, read, close.
#[unsafe(no_mangle)]
extern "C" fn ldh_host_file_open(path: *const c_char) -> c_long {
    if path.is_null() {
        return -1;
    }
    // SAFETY: the layer passes a zero-terminated path.
    let Ok(path) = unsafe { CStr::from_ptr(path) }.to_str() else {
        return -1;
    };
    open_read(path) as c_long
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_file_read(fd: c_long, buf: *mut u8, len: usize) -> c_long {
    if fd < 0 || buf.is_null() {
        return -1;
    }
    // SAFETY: the layer passes a live buffer of `len` bytes.
    let slice = unsafe { core::slice::from_raw_parts_mut(buf, len) };
    read(fd as usize, slice) as c_long
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_file_close(fd: c_long) {
    if fd >= 0 {
        close(fd as usize);
    }
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_dma_free(ptr: *mut c_void, size: usize, align: usize) {
    dma::free(ptr as usize, size, align);
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_dma_phys(ptr: *const c_void) -> u64 {
    dma::phys(ptr as usize).unwrap_or(0)
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_dma_virt(phys: u64) -> *mut c_void {
    dma::virt(phys).map_or(core::ptr::null_mut(), |at| at as *mut c_void)
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_config_read(handle: c_long, offset: u32, width: u32) -> c_long {
    device_config_read(handle as usize, offset as usize, width as usize) as c_long
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_config_write(handle: c_long, offset: u32, width: u32, value: u32) -> c_long {
    device_config_write(handle as usize, offset as usize, width as usize, value) as c_long
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_map_bar(handle: c_long, bar: u32) -> *mut c_void {
    let base = device_map(handle as usize, bar as usize);
    if base < 0 {
        Line::new()
            .str("ldhost: the kernel refused to map BAR ")
            .num(u64::from(bar))
            .str(" (")
            .signed(base)
            .str(")")
            .end();
        return core::ptr::null_mut();
    }
    base as usize as *mut c_void
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_bar_size(handle: c_long, bar: u32) -> c_long {
    device_bar_size(handle as usize, bar as usize) as c_long
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_wait_irq(ms: u32) -> c_long {
    let handle = state().handle;
    if handle == usize::MAX {
        sleep_ms(u64::from(ms));
        return 0;
    }
    let came = device_wait(handle, u64::from(ms));
    if came < 0 {
        sleep_ms(u64::from(ms.max(1)));
        return 0;
    }
    came as c_long
}

/// Memory below 2 GiB (21.12, Broadcom wl): the closed object of `wl` is
/// built for the code model of the Linux kernel (absolute addresses in 32
/// sign-extended bits), so it must lie where every address fits in them.
/// `code` - pages to execute (`MAP_JIT`: written first, then run; the kernel
/// keeps W^X). Zeroed; null if the low area has no room.
#[unsafe(no_mangle)]
extern "C" fn ldh_host_map_low(len: usize, code: c_int) -> *mut c_void {
    const FIRST: usize = 0x1000_0000;
    const END: usize = 0x8000_0000;
    const STEP: usize = 0x0100_0000;
    let len = len.next_multiple_of(4096);
    let flags = if code != 0 { ldhost_rt::abi::MAP_JIT } else { 0 };
    let mut hint = FIRST;
    while hint + len <= END {
        let addr = mmap_at(len, flags, hint);
        if addr == hint as i64 {
            return addr as *mut c_void;
        }
        if addr > 0 {
            // Elsewhere: the place is taken (or the kernel has no low area).
            munmap(addr as usize, len);
        }
        hint += STEP.max(len.next_multiple_of(STEP));
    }
    core::ptr::null_mut()
}

/// Give back memory of [`ldh_host_map_low`].
#[unsafe(no_mangle)]
extern "C" fn ldh_host_unmap(ptr: *mut c_void, len: usize) {
    if !ptr.is_null() {
        munmap(ptr as usize, len.next_multiple_of(4096));
    }
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_uptime_ms() -> u64 {
    uptime_ms()
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_uptime_ns() -> u64 {
    clock::uptime_ns()
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_sleep_ms(ms: u32) {
    sleep_ms(u64::from(ms));
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_udelay(us: u32) {
    clock::udelay(us);
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_rx(netdev: *mut c_void, frame: *const u8, len: u32) -> c_int {
    if !frame.is_null() {
        // SAFETY: the layer passes its frame buffer and its length.
        let bytes = unsafe { core::slice::from_raw_parts(frame, len as usize) };
        // The Wi-Fi interface and the air card are not the network ring's.
        if crate::wifi::rx_hook(netdev, bytes) {
            return 1;
        }
    }
    let st = state();
    let Some(ring) = st.ring.as_ref() else {
        return 0;
    };
    if frame.is_null() || len as usize > NETRING_SLOT_BYTES - 4 {
        return 0;
    }
    // SAFETY: the layer passes its frame buffer and its length.
    let frame = unsafe { core::slice::from_raw_parts(frame, len as usize) };
    let taken = ring.rx_push(frame);
    if taken && !st.rx_pending {
        // The first frame of a batch: wake the kernel's network task now, so
        // that it drains the ring while the driver fills it.
        netdev_doorbell();
    }
    st.rx_pending |= taken;
    c_int::from(taken)
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_rx_room() -> u32 {
    state()
        .ring
        .as_ref()
        .map_or(NETRING_SLOTS as u32, Ring::rx_room)
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_link(netdev: *mut c_void, up: c_int, mbit: u32) {
    let st = state();
    st.link = (up != 0, mbit);
    if let Some(ring) = st.ring.as_ref() {
        ring.set_link(up != 0, mbit);
    }
    let dev = NetDev(netdev);
    let mut line = Line::new();
    line.str("ldhost: ")
        .str(dev.driver())
        .str(" (linux) ")
        .str(dev.name());
    if up != 0 {
        line.str(" link is up, ")
            .num(u64::from(mbit))
            .str(" Mbit/s")
            .end();
    } else {
        line.str(" link is down").end();
    }
    st.rx_pending = true;
}
