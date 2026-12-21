// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! Wi-Fi through the host (13.12): cfg80211 and mac80211 of Linux run here
//! with the card's driver (iwlwifi, mac80211_hwsim ...); the kernel of FossAi
//! sees a "fullmac" card through the ring `LDW1` (`WIFIRING_*` of
//! [`ldhost_rt::abi`]): it asks for scans, connections, keys and the open
//! port, and gets the networks heard, the outcome of a connection and
//! Ethernet frames - EAPOL among them, for the kernel's own supplicant. The
//! C half of the bridge is `compat/src/wifi.c` (requests to nl80211, its
//! events), the seam `compat/include/ldhost/whost.h`.
//!
//! **The test radio.** `mac80211_hwsim` has no hardware: in the harness its
//! medium is the air card (an e1000 with the MAC prefix `02:57:41`, given to
//! the host by the SMBIOS string of the scenario). The host becomes hwsim's
//! "wmediumd": a frame of radio 0 goes to the air in the format of the
//! harness (EtherType 0x88b5, `WAIR`, channel, signal, parts of 1400 bytes -
//! the format is the interface of the harness, written anew here), and a
//! frame from the air goes to radio 0.

use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char, c_int, c_void};
use core::sync::atomic::{Ordering, fence};

use ldhost_rt::abi::{
    WIFI_CMD_ADD_KEY, WIFI_CMD_AUTHORIZE, WIFI_CMD_CONNECT, WIFI_CMD_DEL_KEYS, WIFI_CMD_DISCONNECT,
    WIFI_CMD_POWER, WIFI_CMD_SCAN, WIFIDEV_DRIVER_ATH9K, WIFIDEV_DRIVER_ATH10K,
    WIFIDEV_DRIVER_ATH11K, WIFIDEV_DRIVER_BRCMFMAC, WIFIDEV_DRIVER_BRCMSMAC, WIFIDEV_DRIVER_BROADCOM_WL, WIFIDEV_DRIVER_HWSIM, WIFIDEV_DRIVER_IWLWIFI,
    WIFIDEV_DRIVER_MT76, WIFIDEV_DRIVER_RTLWIFI, WIFIDEV_DRIVER_RTW88, WIFIDEV_DRIVER_RTW89, WIFIRING_BYTES,
    WIFIRING_CMD_HEAD_AT, WIFIRING_CMD_SLOTS, WIFIRING_CMD_TAIL_AT, WIFIRING_DATA_SLOTS,
    WIFIRING_DRIVER_AT, WIFIRING_EVT_HEAD_AT, WIFIRING_EVT_SLOTS, WIFIRING_EVT_TAIL_AT,
    WIFIRING_FLAGS_AT, WIFIRING_HEADER_BYTES, WIFIRING_MAC_AT, WIFIRING_MAGIC, WIFIRING_MAGIC_AT,
    WIFIRING_PRODUCT_AT, WIFIRING_PRODUCT_BYTES, WIFIRING_RX_HEAD_AT, WIFIRING_RX_TAIL_AT,
    WIFIRING_SLOT_BYTES, WIFIRING_TX_HEAD_AT, WIFIRING_TX_TAIL_AT,
};
use ldhost_rt::{Line, device_wait, dma_alloc, exit, netdev_doorbell, sleep_ms, uptime_ms, wifidev_register};

use crate::linux::{self, NetDev};

unsafe extern "C" {
    fn ldh_wifi_bridge_init();
    fn ldh_wifi_find() -> *mut c_void;
    fn ldh_wifi_up(netdev: *mut c_void) -> c_int;
    fn ldh_wifi_down(netdev: *mut c_void);
    fn ldh_wifi_bands(netdev: *mut c_void) -> u32;
    fn ldh_wifi_driver(netdev: *mut c_void) -> *const c_char;
    fn ldh_wifi_scan(netdev: *mut c_void, ssid: *const u8, ssid_len: u32) -> c_int;
    fn ldh_wifi_connect(
        netdev: *mut c_void,
        bssid: *const u8,
        freq: u32,
        ssid: *const u8,
        ssid_len: u32,
        auth: u32,
        pairwise: u32,
        group: u32,
        akm: u32,
        ie: *const u8,
        ie_len: u32,
    ) -> c_int;
    fn ldh_wifi_disconnect(netdev: *mut c_void, reason: u16) -> c_int;
    fn ldh_wifi_add_key(
        netdev: *mut c_void,
        pairwise: c_int,
        idx: c_int,
        cipher: u32,
        peer: *const u8,
        key: *const u8,
        key_len: u32,
        seq: *const u8,
        seq_len: u32,
    ) -> c_int;
    fn ldh_wifi_authorize(netdev: *mut c_void, peer: *const u8) -> c_int;
    fn ldh_wifi_flush();
    fn ldh_hwsim_attach() -> c_int;
    fn ldh_hwsim_rx(frame: *const u8, len: u32, freq: u32, signal: c_int) -> c_int;
    fn ldh_rcu_run();
    fn ldh_modules_late_init() -> c_int;
}

/// The second entries of the modules (`late_initcall`: the regulatory
/// database of cfg80211), after every `module_init`.
pub fn late_init() {
    // SAFETY: once, after `modules_init`.
    unsafe { ldh_modules_late_init() };
}

/// Before `module_init`: netlink messages of the modules come to the bridge.
pub fn bridge_init() {
    // SAFETY: called once, before the modules start.
    unsafe { ldh_wifi_bridge_init() }
}

/// The station interface cfg80211 has after probe (or after hwsim made its
/// radios), if any.
pub fn find() -> Option<NetDev> {
    // SAFETY: no arguments; a net_device of the layer or null.
    let dev = unsafe { ldh_wifi_find() };
    (!dev.is_null()).then_some(NetDev(dev))
}

/// The driver id of the ring and the product for a driver of Linux.
fn driver_id(driver: &str) -> Option<(u32, &'static str)> {
    Some(match driver {
        "mac80211_hwsim" => (WIFIDEV_DRIVER_HWSIM, "Linux mac80211_hwsim (virtual radio)"),
        "iwlwifi" => (WIFIDEV_DRIVER_IWLWIFI, "Intel Wireless (iwlwifi, Linux driver)"),
        "ath9k" => (WIFIDEV_DRIVER_ATH9K, "Qualcomm Atheros 802.11n (ath9k, Linux driver)"),
        "ath10k_pci" => (WIFIDEV_DRIVER_ATH10K, "Qualcomm Atheros 802.11ac (ath10k, Linux driver)"),
        "ath11k_pci" => (WIFIDEV_DRIVER_ATH11K, "Qualcomm 802.11ax (ath11k, Linux driver)"),
        "brcmfmac" => (WIFIDEV_DRIVER_BRCMFMAC, "Broadcom FullMAC (brcmfmac, Linux driver)"),
        // 21.12: the bcma core driver (the wiphy's parent is the core).
        "brcmsmac" => (WIFIDEV_DRIVER_BRCMSMAC, "Broadcom 802.11n (brcmsmac, Linux driver)"),
        // 21.12: Broadcom's closed hybrid driver, component broadcom-wl.
        "wl" => (WIFIDEV_DRIVER_BROADCOM_WL, "Broadcom 802.11 (wl, non-free)"),
        // The PCI driver of a chip module is named after the module (21.12:
        // rtw89_8851be, rtw89_8922ae, mt7925e, rtl8192ce ... had no ring
        // name and the host left) - by the family's prefix.
        d if d.starts_with("rtw_") || d.starts_with("rtw88") => {
            (WIFIDEV_DRIVER_RTW88, "Realtek 802.11ac (rtw88, Linux driver)")
        }
        d if d.starts_with("rtw89") => (WIFIDEV_DRIVER_RTW89, "Realtek 802.11ax (rtw89, Linux driver)"),
        d if d.starts_with("mt7") => (WIFIDEV_DRIVER_MT76, "MediaTek Wi-Fi (mt76, Linux driver)"),
        d if d.starts_with("rtl8") || d == "rtl_pci" => {
            (WIFIDEV_DRIVER_RTLWIFI, "Realtek 802.11n/ac (rtlwifi, Linux driver)")
        }
        _ => return None,
    })
}

// --- The ring ---------------------------------------------------------------------------

struct WifiRing {
    base: usize,
    phys: u64,
}

const RX_AT: usize = WIFIRING_HEADER_BYTES;
const TX_AT: usize = RX_AT + WIFIRING_DATA_SLOTS * WIFIRING_SLOT_BYTES;
const EVT_AT: usize = TX_AT + WIFIRING_DATA_SLOTS * WIFIRING_SLOT_BYTES;
const CMD_AT: usize = EVT_AT + WIFIRING_EVT_SLOTS * WIFIRING_SLOT_BYTES;

impl WifiRing {
    fn r32(&self, at: usize) -> u32 {
        // SAFETY: `base` is a DMA buffer of `WIFIRING_BYTES`, `at` a header word.
        unsafe { ((self.base + at) as *const u32).read_volatile() }
    }

    fn w32(&self, at: usize, value: u32) {
        // SAFETY: see `r32`.
        unsafe { ((self.base + at) as *mut u32).write_volatile(value) }
    }

    fn create(mac: [u8; 6], driver: u32, product: &str, bands: u32) -> Result<Self, i64> {
        let mut phys = 0u64;
        let base = dma_alloc(WIFIRING_BYTES, &mut phys);
        if base < 0 {
            return Err(base);
        }
        let ring = Self { base: base as usize, phys };
        // SAFETY: header bytes inside the buffer.
        unsafe {
            for (at, byte) in mac.iter().enumerate() {
                ((ring.base + WIFIRING_MAC_AT + at) as *mut u8).write_volatile(*byte);
            }
            for (at, byte) in product.bytes().take(WIFIRING_PRODUCT_BYTES - 1).enumerate() {
                ((ring.base + WIFIRING_PRODUCT_AT + at) as *mut u8).write_volatile(byte);
            }
        }
        ring.w32(WIFIRING_DRIVER_AT, driver);
        ring.w32(WIFIRING_FLAGS_AT, 1 | (bands & 0xE));
        fence(Ordering::Release);
        ring.w32(WIFIRING_MAGIC_AT, WIFIRING_MAGIC);
        Ok(ring)
    }

    /// Put `[u16 len][u16 kind][bytes]` (or a data frame: `[u16 len][2][bytes]`)
    /// into the producer area `area` of `slots` at `head_at`/`tail_at`.
    fn push(&self, area: usize, slots: usize, head_at: usize, tail_at: usize, kind: u16, bytes: &[u8]) -> bool {
        let head = self.r32(head_at);
        let tail = self.r32(tail_at);
        if head.wrapping_sub(tail) as usize >= slots || bytes.len() > WIFIRING_SLOT_BYTES - 4 {
            return false;
        }
        let at = self.base + area + (head as usize % slots) * WIFIRING_SLOT_BYTES;
        // SAFETY: the slot is inside the ring and the bytes fit it.
        unsafe {
            (at as *mut u16).write_volatile(bytes.len() as u16);
            ((at + 2) as *mut u16).write_volatile(kind);
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), (at + 4) as *mut u8, bytes.len());
        }
        fence(Ordering::Release);
        self.w32(head_at, head.wrapping_add(1));
        true
    }

    /// The next slot of a consumer area: its kind and length copied into `out`.
    fn pop(&self, area: usize, slots: usize, head_at: usize, tail_at: usize, out: &mut [u8; WIFIRING_SLOT_BYTES]) -> Option<(u16, usize)> {
        let head = self.r32(head_at);
        let tail = self.r32(tail_at);
        if head == tail {
            return None;
        }
        fence(Ordering::Acquire);
        let at = self.base + area + (tail as usize % slots) * WIFIRING_SLOT_BYTES;
        // SAFETY: the kernel published the slot before it moved the head.
        let (len, kind) = unsafe { ((at as *const u16).read_volatile() as usize, ((at + 2) as *const u16).read_volatile()) };
        let len = len.min(WIFIRING_SLOT_BYTES - 4);
        // SAFETY: `len` fits the slot and `out`.
        unsafe { core::ptr::copy_nonoverlapping((at + 4) as *const u8, out.as_mut_ptr(), len) };
        self.w32(tail_at, tail.wrapping_add(1));
        Some((kind, len))
    }
}

// --- State the callbacks of the layer reach -------------------------------------------------

struct Bridge {
    ring: Option<WifiRing>,
    /// The bridged interface.
    wdev: *mut c_void,
    /// The air card (hwsim in the harness).
    air: *mut c_void,
    air_mac: [u8; 6],
    air_id: u8,
    /// Reassembly of a frame from the air.
    rx_buf: [u8; 4096],
    rx_len: usize,
    rx_next: u8,
    rx_id: Option<u8>,
    /// Something went to the kernel since the last doorbell.
    pending: bool,
    dropped_events: u64,
    /// The air, counted (19.12): frames in (whole), out, lost in reassembly,
    /// refused by hwsim; and how many unicast frames in were written out.
    air_in: u64,
    air_out: u64,
    air_torn: u64,
    air_refused: u64,
    air_told: u8,
}

struct Global(UnsafeCell<Bridge>);

// SAFETY: one thread.
unsafe impl Sync for Global {}

static BRIDGE: Global = Global(UnsafeCell::new(Bridge {
    ring: None,
    wdev: core::ptr::null_mut(),
    air: core::ptr::null_mut(),
    air_mac: [0; 6],
    air_id: 0,
    rx_buf: [0; 4096],
    rx_len: 0,
    rx_next: 0,
    rx_id: None,
    pending: false,
    dropped_events: 0,
    air_in: 0,
    air_out: 0,
    air_torn: 0,
    air_refused: 0,
    air_told: 0,
}));

fn bridge() -> &'static mut Bridge {
    // SAFETY: one thread; no reference is held across a call into the layer
    // that could come back here (the callbacks take it anew).
    unsafe { &mut *BRIDGE.0.get() }
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_wifi_event(kind: u32, payload: *const u8, len: u32) {
    let br = bridge();
    let Some(ring) = br.ring.as_ref() else { return };
    // SAFETY: the layer passes its buffer and its length.
    let bytes = unsafe { core::slice::from_raw_parts(payload, len as usize) };
    if ring.push(EVT_AT, WIFIRING_EVT_SLOTS, WIFIRING_EVT_HEAD_AT, WIFIRING_EVT_TAIL_AT, kind as u16, bytes) {
        br.pending = true;
    } else {
        br.dropped_events += 1;
    }
}

/// A frame the driver hands up, before the network ring sees it: the Wi-Fi
/// interface's go to the Wi-Fi ring, the air card's to hwsim. `true` - taken.
pub fn rx_hook(netdev: *mut c_void, frame: &[u8]) -> bool {
    let br = bridge();
    if !br.wdev.is_null() && netdev == br.wdev {
        if let Some(ring) = br.ring.as_ref() {
            if ring.push(RX_AT, WIFIRING_DATA_SLOTS, WIFIRING_RX_HEAD_AT, WIFIRING_RX_TAIL_AT, 0, frame) {
                br.pending = true;
            }
        }
        return true;
    }
    if !br.air.is_null() && netdev == br.air {
        air_rx(frame);
        return true;
    }
    false
}

// --- The air of the harness -------------------------------------------------------------------

const AIR_TYPE: u16 = 0x88b5;
const AIR_MAGIC: &[u8; 4] = b"WAIR";
const AIR_HEADER: usize = 14 + 10;
const AIR_CHUNK: usize = 1400;

fn freq_of(channel: u8) -> u32 {
    match channel {
        14 => 2484,
        1..=13 => 2407 + 5 * u32::from(channel),
        _ => 5000 + 5 * u32::from(channel),
    }
}

fn channel_of(freq: u32) -> u8 {
    match freq {
        2484 => 14,
        2412..=2472 => ((freq - 2407) / 5) as u8,
        _ => ((freq.saturating_sub(5000)) / 5) as u8,
    }
}

#[unsafe(no_mangle)]
extern "C" fn ldh_host_air_tx(frame: *const u8, len: u32, freq: u32) {
    let br = bridge();
    if br.air.is_null() {
        return;
    }
    // SAFETY: the layer passes its buffer and its length.
    let frame = unsafe { core::slice::from_raw_parts(frame, len as usize) };
    br.air_id = br.air_id.wrapping_add(1);
    let id = br.air_id;
    br.air_out += 1;
    let parts = frame.len().div_ceil(AIR_CHUNK).max(1);
    let mut eth = [0u8; AIR_HEADER + AIR_CHUNK];
    for n in 0..parts {
        let part = &frame[(n * AIR_CHUNK).min(frame.len())..((n + 1) * AIR_CHUNK).min(frame.len())];
        eth[..6].fill(0xff);
        eth[6..12].copy_from_slice(&br.air_mac);
        eth[12..14].copy_from_slice(&AIR_TYPE.to_be_bytes());
        eth[14..18].copy_from_slice(AIR_MAGIC);
        eth[18] = channel_of(freq);
        eth[19] = 0;
        eth[20] = id;
        eth[21] = n as u8;
        eth[22] = u8::from(n + 1 == parts);
        eth[23] = 0;
        eth[AIR_HEADER..AIR_HEADER + part.len()].copy_from_slice(part);
        let air = NetDev(br.air);
        // The e1000 queue may be full for a moment: let the driver drain it.
        let mut tries = 0;
        while !air.xmit(&eth[..AIR_HEADER + part.len()]) && tries < 50 {
            linux::poll(0);
            tries += 1;
        }
    }
}

fn air_rx(eth: &[u8]) {
    let br = bridge();
    if eth.len() < AIR_HEADER || eth[12..14] != AIR_TYPE.to_be_bytes() || &eth[14..18] != AIR_MAGIC {
        return;
    }
    let (channel, signal, id, part, last) = (eth[18], eth[19] as i8, eth[20], eth[21], eth[22] != 0);
    if part == 0 {
        if br.rx_id.is_some() {
            br.air_torn += 1;
        }
        br.rx_len = 0;
        br.rx_id = Some(id);
        br.rx_next = 0;
    }
    if br.rx_id != Some(id) || part != br.rx_next {
        br.rx_id = None;
        br.air_torn += 1;
        return;
    }
    let body = &eth[AIR_HEADER..];
    if br.rx_len + body.len() > br.rx_buf.len() {
        br.rx_id = None;
        br.air_torn += 1;
        return;
    }
    br.rx_buf[br.rx_len..br.rx_len + body.len()].copy_from_slice(body);
    br.rx_len += body.len();
    br.rx_next += 1;
    if last {
        br.rx_id = None;
        let len = br.rx_len;
        let ptr = br.rx_buf.as_ptr();
        br.air_in += 1;
        // SAFETY: the reassembled frame; hwsim copies it into an sk_buff.
        let code = unsafe { ldh_hwsim_rx(ptr, len as u32, freq_of(channel), c_int::from(signal)) };
        if code < 0 {
            br.air_refused += 1;
        }
        // The first unicast frames (not beacons) in, one line each: where an
        // answer of the access point goes.
        let unicast = len >= 10 && br.rx_buf[4] & 1 == 0;
        if unicast && br.air_told < 16 {
            br.air_told += 1;
            let mut addr = [0u8; 6];
            addr.copy_from_slice(&br.rx_buf[4..10]);
            let mut text = [0u8; 17];
            let mut fc = [0u8; 16];
            Line::new()
                .str("ldhost: air in fc ")
                .str(crate::hex(u64::from(br.rx_buf[0]), 2, &mut fc))
                .str(" to ")
                .str(crate::mac_text(&addr, &mut text))
                .str(" ch ")
                .num(u64::from(channel))
                .str(" len ")
                .num(len as u64)
                .str(" -> hwsim ")
                .signed(i64::from(code))
                .end();
        }
    }
}

// --- Commands of the kernel ----------------------------------------------------------------

fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn command(wdev: *mut c_void, kind: u16, p: &[u8]) -> i32 {
    // SAFETY (all calls): the bridged net_device, buffers of the slot copy.
    match kind {
        WIFI_CMD_SCAN if !p.is_empty() => {
            let len = usize::from(p[0]).min(32).min(p.len() - 1);
            unsafe { ldh_wifi_scan(wdev, p[1..].as_ptr(), len as u32) }
        }
        WIFI_CMD_SCAN => unsafe { ldh_wifi_scan(wdev, p.as_ptr(), 0) },
        WIFI_CMD_CONNECT if p.len() >= 6 + 2 + 1 + 32 + 1 + 12 + 2 => {
            let bssid = &p[0..6];
            let freq = u32::from(le16(p, 6));
            let ssid_len = usize::from(p[8]).min(32);
            let ssid = &p[9..9 + ssid_len];
            let auth = u32::from(p[41]);
            let pairwise = le32(p, 42);
            let group = le32(p, 46);
            let akm = le32(p, 50);
            let ie_len = usize::from(le16(p, 54)).min(p.len().saturating_sub(56));
            let ie = &p[56..56 + ie_len];
            unsafe {
                ldh_wifi_connect(
                    wdev,
                    bssid.as_ptr(),
                    freq,
                    ssid.as_ptr(),
                    ssid_len as u32,
                    auth,
                    pairwise,
                    group,
                    akm,
                    ie.as_ptr(),
                    ie_len as u32,
                )
            }
        }
        WIFI_CMD_DISCONNECT => unsafe { ldh_wifi_disconnect(wdev, if p.len() >= 2 { le16(p, 0) } else { 3 }) },
        WIFI_CMD_ADD_KEY if p.len() >= 1 + 1 + 4 + 6 + 1 + 32 + 1 + 8 => {
            let key_len = usize::from(p[12]).min(32);
            let seq_len = usize::from(p[45]).min(8);
            unsafe {
                ldh_wifi_add_key(
                    wdev,
                    c_int::from(p[0]),
                    c_int::from(p[1]),
                    le32(p, 2),
                    p[6..12].as_ptr(),
                    p[13..13 + key_len].as_ptr(),
                    key_len as u32,
                    p[46..46 + seq_len].as_ptr(),
                    seq_len as u32,
                )
            }
        }
        WIFI_CMD_AUTHORIZE if p.len() >= 6 => unsafe { ldh_wifi_authorize(wdev, p.as_ptr()) },
        WIFI_CMD_POWER if !p.is_empty() => {
            if p[0] != 0 {
                unsafe { ldh_wifi_up(wdev) }
            } else {
                unsafe { ldh_wifi_down(wdev) };
                0
            }
        }
        // Keys go with the station when it leaves (mac80211 removes them).
        WIFI_CMD_DEL_KEYS => 0,
        _ => -22,
    }
}

fn command_name(kind: u16) -> &'static str {
    match kind {
        WIFI_CMD_SCAN => "scan",
        WIFI_CMD_CONNECT => "connect",
        WIFI_CMD_DISCONNECT => "disconnect",
        WIFI_CMD_ADD_KEY => "add key",
        WIFI_CMD_AUTHORIZE => "authorize",
        WIFI_CMD_POWER => "power",
        WIFI_CMD_DEL_KEYS => "delete keys",
        _ => "unknown",
    }
}

// --- The loop -----------------------------------------------------------------------------------

/// Bridge the Wi-Fi interface `wdev` to the kernel and run forever. `air` - the
/// air card of the harness, whose frames carry hwsim's radio 0.
pub fn run(handle: usize, wdev: NetDev, air: Option<NetDev>) -> ! {
    let driver = text(unsafe { ldh_wifi_driver(wdev.0) });
    let Some((id, product)) = driver_id(driver) else {
        Line::new().str("ldhost: Linux Wi-Fi driver ").str(driver).str(" has no ring name in the kernel yet").end();
        exit(2)
    };
    let br = bridge();
    br.wdev = wdev.0;
    if let Some(air) = air {
        br.air = air.0;
        br.air_mac = air.mac();
        let code = air.open();
        if code < 0 {
            crate::fail("the air card did not open", i64::from(code));
        }
        // SAFETY: no arguments.
        let code = unsafe { ldh_hwsim_attach() };
        if code < 0 {
            crate::fail("mac80211_hwsim refused the medium", i64::from(code));
        }
        Line::new().str("ldhost: mac80211_hwsim radio 0 is on the air of ").str(air.name()).end();
        // The air card's link comes up a moment after open: the first scan
        // of the kernel should hear the access points.
        let until = uptime_ms() + 3_000;
        while uptime_ms() < until {
            let sleep = linux::poll(0);
            // SAFETY: top level.
            unsafe { ldh_wifi_flush() };
            sleep_ms(u64::from(sleep.clamp(1, 20)));
        }
    }
    // SAFETY: the interface of the layer.
    let code = unsafe { ldh_wifi_up(wdev.0) };
    if code < 0 {
        crate::fail("the Wi-Fi interface did not come up", i64::from(code));
    }
    let mac = wdev.mac();
    // SAFETY: the interface of the layer.
    let bands = unsafe { ldh_wifi_bands(wdev.0) };
    let ring = match WifiRing::create(mac, id, product, bands) {
        Ok(ring) => ring,
        Err(code) => crate::fail("no DMA memory for the Wi-Fi ring", code),
    };
    let phys = ring.phys;
    br.ring = Some(ring);
    let code = wifidev_register(handle, phys);
    if code < 0 {
        crate::fail("the kernel refused the Wi-Fi card", code);
    }
    let mut text_mac = [0u8; 17];
    Line::new()
        .str("ldhost: ")
        .str(driver)
        .str(" (linux) is a Wi-Fi card of the system (")
        .str(wdev.name())
        .str(", ")
        .str(crate::mac_text(&mac, &mut text_mac))
        .str(if bands & 2 != 0 { ", 2.4 GHz" } else { "" })
        .str(if bands & 4 != 0 { ", 5 GHz" } else { "" })
        .str(if bands & 8 != 0 { ", 6 GHz" } else { "" })
        .str(")")
        .end();

    let mut slot = [0u8; WIFIRING_SLOT_BYTES];
    let mut sleep = 0u32;
    let mut last_report = uptime_ms();
    loop {
        let mut came = 0i64;
        if sleep > 0 {
            came = device_wait(handle, u64::from(sleep.min(100)));
            if came < 0 {
                sleep_ms(1);
                came = 0;
            }
        }
        sleep = linux::poll(came);
        // SAFETY: top level, no call of the layer is running.
        unsafe { ldh_wifi_flush() };

        // Frames of the kernel first, then its commands: the supplicant sends
        // message 4 of the handshake before it installs the pairwise key, and
        // the key must not encrypt that frame.
        loop {
            let Some(ring) = bridge().ring.as_ref() else { break };
            let head = ring.r32(WIFIRING_TX_HEAD_AT);
            if head == ring.r32(WIFIRING_TX_TAIL_AT) {
                break;
            }
            // Peek: a frame the driver refuses now waits in the ring.
            let tail = ring.r32(WIFIRING_TX_TAIL_AT);
            fence(Ordering::Acquire);
            let at = ring.base + TX_AT + (tail as usize % WIFIRING_DATA_SLOTS) * WIFIRING_SLOT_BYTES;
            // SAFETY: the slot the kernel published.
            let len = (unsafe { (at as *const u16).read_volatile() } as usize).min(WIFIRING_SLOT_BYTES - 4);
            // SAFETY: as above.
            unsafe { core::ptr::copy_nonoverlapping((at + 4) as *const u8, slot.as_mut_ptr(), len) };
            if !wdev.xmit(&slot[..len]) {
                break;
            }
            ring.w32(WIFIRING_TX_TAIL_AT, tail.wrapping_add(1));
            sleep = 0;
        }
        // Commands of the kernel.
        loop {
            let Some(ring) = bridge().ring.as_ref() else { break };
            let Some((kind, len)) = ring.pop(CMD_AT, WIFIRING_CMD_SLOTS, WIFIRING_CMD_HEAD_AT, WIFIRING_CMD_TAIL_AT, &mut slot) else {
                break;
            };
            let code = command(wdev.0, kind, &slot[..len]);
            let mut line = Line::new();
            line.str("ldhost: wifi ").str(command_name(kind));
            if code < 0 {
                line.str(" failed (").signed(i64::from(code)).str(")");
            }
            line.end();
            sleep = 0;
        }
        // SAFETY: top level.
        unsafe {
            ldh_wifi_flush();
            ldh_rcu_run();
        }
        let br = bridge();
        if br.pending {
            br.pending = false;
            netdev_doorbell();
        }
        let now = uptime_ms();
        if now.saturating_sub(last_report) >= 10_000 {
            last_report = now;
            let (rx, tx) = wdev.counters();
            Line::new()
                .str("ldhost: ")
                .str(driver)
                .str(" (linux) frames up ")
                .num(rx)
                .str(", down ")
                .num(tx)
                .str(if br.dropped_events > 0 { ", events lost" } else { "" })
                .str("; air in ")
                .num(br.air_in)
                .str(", out ")
                .num(br.air_out)
                .str(", torn ")
                .num(br.air_torn)
                .str(", refused by hwsim ")
                .num(br.air_refused)
                .end();
        }
    }
}

fn text<'a>(ptr: *const c_char) -> &'a str {
    if ptr.is_null() {
        return "?";
    }
    // SAFETY: static names of drivers.
    unsafe { CStr::from_ptr(ptr) }.to_str().unwrap_or("?")
}
