// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! A Wi-Fi card that lives in a program - the Linux driver host `ldhost`
//! with cfg80211/mac80211 and a Linux driver (`mac80211_hwsim`, `iwlwifi`,
//! ...), 13.12.2026; the plan is `docs/LINUX_DRIVER_HOST.md`.
//!
//! # What the kernel sees
//!
//! An ordinary [`Radio`] of the PC Wi-Fi layer (`wifi::pc`): the same tray,
//! «Параметры», scan list and saved networks as with a built-in driver. The
//! radio is *fullmac* ([`Radio::mlme`]): the host scans, authenticates and
//! associates by itself; the station of `crates/wifi` asks it to, runs the
//! WPA2 4-way handshake with its own supplicant over EAPOL that travels as
//! Ethernet frames, and hands the keys back ([`user_abi::WIFI_CMD_ADD_KEY`]).
//!
//! The program registers the ring with `SYS_NETDEV`
//! ([`user_abi::NETDEV_WIFI_REGISTER`]); the layout and the commands are in
//! `user_abi` (`WIFIRING_*`, `WIFI_CMD_*`, `WIFI_EVT_*`). As with the network
//! ring (`net::ldhost`), the kernel finds its own mapping of the program's
//! DMA buffer by the physical address and never dereferences an address of
//! the program.
//!
//! # The program dies, the adapter stays
//!
//! `wifi::pc` has one card for the life of the kernel. The first ring
//! registers the adapter ([`HostedRadio`]); its methods read the ring
//! through [`RING`] under a lock. When the program ends, [`detach`] clears
//! [`RING`] before its memory goes back (`Program::release_devices`), and
//! the adapter answers "the host is not running". `drvd` starts the host
//! again (after 1, 2, 4 s); its new ring **replaces** the dead one under the
//! same adapter ([`attach`]), and the station hears one "disconnected"
//! (locally generated: it joins again by itself, as after beacon loss).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};

use user_abi::{
    WIFI_CMD_ADD_KEY, WIFI_CMD_AUTHORIZE, WIFI_CMD_CONNECT, WIFI_CMD_DEL_KEYS, WIFI_CMD_DISCONNECT, WIFI_CMD_POWER,
    WIFI_CMD_SCAN, WIFI_EVT_BSS, WIFI_EVT_CONNECT_FAILED, WIFI_EVT_CONNECTED, WIFI_EVT_DISCONNECTED,
    WIFI_EVT_SCAN_DONE, WIFIRING_CMD_AT, WIFIRING_CMD_HEAD_AT, WIFIRING_CMD_SLOTS, WIFIRING_CMD_TAIL_AT,
    WIFIRING_DATA_SLOTS, WIFIRING_EVT_AT, WIFIRING_EVT_HEAD_AT, WIFIRING_EVT_SLOTS, WIFIRING_EVT_TAIL_AT,
    WIFIRING_FLAG_2GHZ, WIFIRING_FLAG_5GHZ, WIFIRING_FLAG_6GHZ, WIFIRING_FLAG_READY, WIFIRING_FLAG_RFKILL,
    WIFIRING_FLAGS_AT, WIFIRING_RX_AT, WIFIRING_RX_HEAD_AT, WIFIRING_RX_TAIL_AT, WIFIRING_SLOT_BYTES,
    WIFIRING_TX_AT, WIFIRING_TX_HEAD_AT, WIFIRING_TX_TAIL_AT,
};
use wifi::radio::{Caps, Channel, Cipher, Join, Key, MlmeAuth, MlmeConnect, MlmeEvent, Radio, RadioError, RxInfo, TxOpts};

use crate::sync::SpinLock;

/// Bytes of a slot after its four bytes of length and type.
const PAYLOAD_MAX: usize = WIFIRING_SLOT_BYTES - 4;

/// Where the ring is and whose place it belongs to.
struct Ring {
    /// The kernel's address of the ring (the DMA window).
    base: usize,
    /// The place of the program's device (for the doorbell).
    slot: usize,
}

static RING: SpinLock<Option<Ring>> = SpinLock::new(None);
/// Moves on every attach and detach: the adapter notices a new (or no) host.
static GENERATION: AtomicU32 = AtomicU32::new(0);
/// The adapter was handed to `wifi::pc` (once per boot).
static REGISTERED: AtomicBool = AtomicBool::new(false);
/// Doorbells of the host (for `wifi status`).
static DOORBELLS: AtomicU64 = AtomicU64::new(0);

/// Why a ring was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachError {
    /// A built-in driver holds the machine's Wi-Fi, or a live ring is there.
    Exists,
}

/// The name of a Linux Wi-Fi driver by the ring's id (`WIFIDEV_DRIVER_*`):
/// `<name> (linux)`, which the census (`devnames`) counts as `linux-layer`.
#[must_use]
pub fn driver_name(id: u32) -> Option<&'static str> {
    Some(match id {
        user_abi::WIFIDEV_DRIVER_HWSIM => "mac80211_hwsim (linux)",
        user_abi::WIFIDEV_DRIVER_IWLWIFI => "iwlwifi (linux)",
        user_abi::WIFIDEV_DRIVER_ATH9K => "ath9k (linux)",
        user_abi::WIFIDEV_DRIVER_ATH10K => "ath10k (linux)",
        user_abi::WIFIDEV_DRIVER_ATH11K => "ath11k (linux)",
        user_abi::WIFIDEV_DRIVER_RTW88 => "rtw88 (linux)",
        user_abi::WIFIDEV_DRIVER_RTW89 => "rtw89 (linux)",
        user_abi::WIFIDEV_DRIVER_MT76 => "mt76 (linux)",
        user_abi::WIFIDEV_DRIVER_BRCMFMAC => "brcmfmac (linux)",
        user_abi::WIFIDEV_DRIVER_RTLWIFI => "rtlwifi (linux)",
        user_abi::WIFIDEV_DRIVER_BRCMSMAC => "brcmsmac (linux)",
        user_abi::WIFIDEV_DRIVER_BROADCOM_WL => "broadcom-wl (linux)",
        _ => return None,
    })
}

/// Put the ring in place. The first one gives back the adapter for the
/// Wi-Fi layer (the caller hands it to `wifi::pc::register` outside the
/// program's lock: the layer starts its task); a later one (the host
/// restarted) replaces the dead ring under the adapter there is - `Ok(None)`.
pub fn attach(
    base: usize,
    slot: usize,
    name: &'static str,
    mac: [u8; 6],
    product: String,
) -> Result<Option<Box<dyn Radio>>, AttachError> {
    if crate::wifi::pc::present() && !REGISTERED.load(Ordering::Acquire) {
        crate::kprintln!(
            "  ldhost      : {name} not taken: a built-in driver of the kernel has the Wi-Fi already (/etc/drivers.cfg chooses)"
        );
        return Err(AttachError::Exists);
    }
    {
        let mut ring = RING.lock();
        if ring.is_some() {
            return Err(AttachError::Exists);
        }
        *ring = Some(Ring { base, slot });
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
    if REGISTERED.swap(true, Ordering::AcqRel) {
        crate::kprintln!("  ldhost      : Wi-Fi host is back (place {slot}): the adapter takes its new ring");
        return Ok(None);
    }
    let product: &'static str = Box::leak(product.into_boxed_str());
    crate::kprintln!("  ldhost      : {name} is the Wi-Fi adapter now ({product}), ring of the program at place {slot}");
    Ok(Some(Box::new(HostedRadio::new(name, product, mac))))
}

/// The program's ring is going away (it ended, or `NETDEV_UNREGISTER`).
pub fn detach(slot: usize) {
    let mut ring = RING.lock();
    if ring.as_ref().is_some_and(|ring| ring.slot == slot) {
        *ring = None;
        GENERATION.fetch_add(1, Ordering::AcqRel);
        crate::kprintln!("  ldhost      : the Wi-Fi host of place {slot} is gone; the adapter waits for it");
    }
}

/// The host published frames or events. The Wi-Fi task looks at the ring
/// every millisecond while a connection is up or being made (every 10 ms
/// when idle), so the bell is only counted.
pub fn doorbell() {
    DOORBELLS.fetch_add(1, Ordering::Relaxed);
}

fn word(base: usize, at: usize) -> &'static AtomicU32 {
    // SAFETY: `base` is the kernel's mapping of a DMA buffer of at least
    // `WIFIRING_BYTES`, the offsets are aligned header words, and the buffer
    // stays mapped while it is in `RING` (see `detach`).
    unsafe { &*((base + at) as *const AtomicU32) }
}

/// Publish one slot of a kernel -> host area. `kind` goes to bytes 2..4.
fn push(ring: &Ring, area: usize, count: usize, (head_at, tail_at): (usize, usize), kind: u16, payload: &[u8]) -> Result<(), RadioError> {
    if payload.len() > PAYLOAD_MAX {
        return Err(RadioError::Failed("frame too long for the ring"));
    }
    let head = word(ring.base, head_at).load(Ordering::Relaxed);
    let tail = word(ring.base, tail_at).load(Ordering::Acquire);
    if head.wrapping_sub(tail) as usize >= count {
        return Err(RadioError::Busy);
    }
    let at = ring.base + area + (head as usize % count) * WIFIRING_SLOT_BYTES;
    // SAFETY: the slot is inside the ring and the payload fits it (checked).
    unsafe {
        (at as *mut u16).write_volatile(payload.len() as u16);
        ((at + 2) as *mut u16).write_volatile(kind);
        core::ptr::copy_nonoverlapping(payload.as_ptr(), (at + 4) as *mut u8, payload.len());
    }
    fence(Ordering::Release);
    word(ring.base, head_at).store(head.wrapping_add(1), Ordering::Release);
    Ok(())
}

/// Take one slot of a host -> kernel area into `buf`: its type and length.
/// A slot with a length that does not fit is skipped (and counted).
fn pop(ring: &Ring, area: usize, count: usize, (head_at, tail_at): (usize, usize), buf: &mut [u8], bad: &mut u64) -> Option<(u16, usize)> {
    loop {
        let tail = word(ring.base, tail_at).load(Ordering::Relaxed);
        let head = word(ring.base, head_at).load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        let at = ring.base + area + (tail as usize % count) * WIFIRING_SLOT_BYTES;
        // SAFETY: the slot is inside the ring; the host published it before
        // moving the head (acquire above).
        let (length, kind) = unsafe { ((at as *const u16).read_volatile() as usize, ((at + 2) as *const u16).read_volatile()) };
        let good = length <= PAYLOAD_MAX && length <= buf.len();
        if good {
            // SAFETY: `length` fits the slot and `buf`.
            unsafe { core::ptr::copy_nonoverlapping((at + 4) as *const u8, buf.as_mut_ptr(), length) };
        } else {
            *bad += 1;
        }
        word(ring.base, tail_at).store(tail.wrapping_add(1), Ordering::Release);
        if good {
            return Some((kind, length));
        }
    }
}

const CMD: (usize, usize) = (WIFIRING_CMD_HEAD_AT, WIFIRING_CMD_TAIL_AT);
const EVT: (usize, usize) = (WIFIRING_EVT_HEAD_AT, WIFIRING_EVT_TAIL_AT);
const RX: (usize, usize) = (WIFIRING_RX_HEAD_AT, WIFIRING_RX_TAIL_AT);
const TX: (usize, usize) = (WIFIRING_TX_HEAD_AT, WIFIRING_TX_TAIL_AT);

const NOT_RUNNING: &str = "драйвер Linux (ldhost) не запущен";

#[derive(Default, Clone, Copy)]
struct Counters {
    rx: u64,
    tx: u64,
    tx_busy: u64,
    events: u64,
    commands: u64,
    bad: u64,
}

/// The adapter `wifi::pc` holds.
struct HostedRadio {
    name: &'static str,
    product: &'static str,
    mac: [u8; 6],
    /// The generation of the ring this adapter last saw.
    seen: u32,
    /// The Wi-Fi switch as the layer set it (a restarted host gets it again).
    on: bool,
    counters: Counters,
}

impl HostedRadio {
    fn new(name: &'static str, product: &'static str, mac: [u8; 6]) -> Self {
        Self { name, product, mac, seen: GENERATION.load(Ordering::Acquire), on: true, counters: Counters::default() }
    }

    /// Put a command into the ring and ring the host's bell.
    fn command(&mut self, kind: u16, payload: &[u8]) -> Result<(), RadioError> {
        let slot = {
            let guard = RING.lock();
            let Some(ring) = guard.as_ref() else { return Err(RadioError::Failed(NOT_RUNNING)) };
            push(ring, WIFIRING_CMD_AT, WIFIRING_CMD_SLOTS, CMD, kind, payload)?;
            ring.slot
        };
        self.counters.commands += 1;
        crate::user::driver::kick(slot);
        Ok(())
    }

    fn flags(&self) -> u32 {
        RING.lock().as_ref().map_or(0, |ring| word(ring.base, WIFIRING_FLAGS_AT).load(Ordering::Acquire))
    }

    /// The host came or went since the last look: one "disconnected" for
    /// the station (it leaves the network it had and joins again).
    fn new_host(&mut self) -> Option<MlmeEvent> {
        let now = GENERATION.load(Ordering::Acquire);
        if now == self.seen {
            return None;
        }
        self.seen = now;
        if !self.on && RING.lock().is_some() {
            let _ = self.command(WIFI_CMD_POWER, &[0]);
        }
        Some(MlmeEvent::Disconnected { reason: 1, local: true })
    }

    fn parse_event(kind: u16, p: &[u8]) -> Option<MlmeEvent> {
        let u16_at = |at: usize| p.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let mac_at = |at: usize| -> Option<[u8; 6]> { p.get(at..at + 6)?.try_into().ok() };
        match kind {
            WIFI_EVT_BSS => {
                let bssid = mac_at(0)?;
                let channel = Channel::from_mhz(u16_at(6)?)?;
                let ie_len = usize::from(u16_at(22)?);
                let ies = p.get(24..)?;
                Some(MlmeEvent::Bss {
                    bssid,
                    channel,
                    signal_dbm: *p.get(8)? as i8,
                    capability: u16_at(10)?,
                    interval: u16_at(12)?,
                    tsf: u64::from_le_bytes(p.get(14..22)?.try_into().ok()?),
                    ies: ies[..ie_len.min(ies.len())].to_vec(),
                })
            }
            WIFI_EVT_SCAN_DONE => Some(MlmeEvent::ScanDone { aborted: p.first().is_some_and(|b| *b != 0) }),
            WIFI_EVT_CONNECTED => Some(MlmeEvent::Connected {
                bssid: mac_at(0)?,
                channel: u16_at(6).and_then(Channel::from_mhz),
                aid: u16_at(8).unwrap_or(0) & 0x3fff,
            }),
            WIFI_EVT_CONNECT_FAILED => {
                Some(MlmeEvent::ConnectFailed { status: u16_at(0)?, timed_out: p.get(2).is_some_and(|b| *b != 0) })
            }
            WIFI_EVT_DISCONNECTED => {
                Some(MlmeEvent::Disconnected { reason: u16_at(0)?, local: p.get(2).is_some_and(|b| *b != 0) })
            }
            _ => None,
        }
    }
}

fn cipher_suite(cipher: Cipher) -> u32 {
    match cipher {
        Cipher::Ccmp => user_abi::WIFI_SUITE_CCMP,
        Cipher::Tkip => user_abi::WIFI_SUITE_TKIP,
        Cipher::BipCmac => user_abi::WIFI_SUITE_BIP_CMAC,
    }
}

impl Radio for HostedRadio {
    fn name(&self) -> &'static str {
        self.name
    }

    fn product(&self) -> &'static str {
        self.product
    }

    fn address(&self) -> [u8; 6] {
        self.mac
    }

    fn caps(&self) -> Caps {
        let flags = self.flags();
        // A host that says nothing about bands: both (the scan asks it anyway).
        let any = flags & (WIFIRING_FLAG_2GHZ | WIFIRING_FLAG_5GHZ) != 0;
        Caps {
            band_2ghz: !any || flags & WIFIRING_FLAG_2GHZ != 0,
            band_5ghz: !any || flags & WIFIRING_FLAG_5GHZ != 0,
            hw_scan: true,
            // mac80211 negotiates HT itself; this only lets the layer say
            // «Wi-Fi 4 (802.11n)» for an HT network.
            ht_caps: Some(wifi::ie::default_ht_caps(2)),
            max_power_dbm: 20,
        }
    }

    fn band_6ghz(&self) -> bool {
        self.flags() & WIFIRING_FLAG_6GHZ != 0
    }

    fn set_channel(&mut self, _channel: Channel) -> Result<(), RadioError> {
        Ok(())
    }

    fn transmit(&mut self, _frame: &[u8], _opts: TxOpts) -> Result<(), RadioError> {
        Err(RadioError::Unsupported)
    }

    fn receive(&mut self, _buf: &mut [u8]) -> Option<RxInfo> {
        None
    }

    fn join(&mut self, join: &Join) -> Result<(), RadioError> {
        match join {
            Join::Authorized(conf, _) => self.command(WIFI_CMD_AUTHORIZE, &conf.bssid),
            _ => Ok(()),
        }
    }

    fn set_key(&mut self, key: &Key<'_>) -> Result<(), RadioError> {
        self.set_key_rsc(key, 0)
    }

    fn set_key_rsc(&mut self, key: &Key<'_>, rsc: u64) -> Result<(), RadioError> {
        let mut p = [0u8; 54];
        p[0] = u8::from(key.pairwise);
        p[1] = key.index;
        p[2..6].copy_from_slice(&cipher_suite(key.cipher).to_le_bytes());
        p[6..12].copy_from_slice(&key.peer);
        let len = key.key.len().min(32);
        p[12] = len as u8;
        p[13..13 + len].copy_from_slice(&key.key[..len]);
        // CCMP, TKIP and BIP count with 48 bits; a pairwise key starts at 0.
        if !key.pairwise {
            p[45] = 6;
            p[46..54].copy_from_slice(&rsc.to_le_bytes());
        }
        self.command(WIFI_CMD_ADD_KEY, &p)
    }

    fn clear_keys(&mut self) {
        let _ = self.command(WIFI_CMD_DEL_KEYS, &[]);
    }

    fn set_power(&mut self, on: bool) -> Result<(), RadioError> {
        self.on = on;
        self.command(WIFI_CMD_POWER, &[u8::from(on)])
    }

    fn report(&self) -> Vec<String> {
        let flags = self.flags();
        let c = self.counters;
        let host = if RING.lock().is_some() { "running" } else { "not running" };
        alloc::vec![
            alloc::format!(
                "ldhost: host {host}, flags {flags:#x}{}{}",
                if flags & WIFIRING_FLAG_READY != 0 { " ready" } else { "" },
                if flags & WIFIRING_FLAG_RFKILL != 0 { " rfkill" } else { "" }
            ),
            alloc::format!(
                "ldhost: rx {} tx {} (busy {}), events {}, commands {}, bad slots {}, doorbells {}",
                c.rx,
                c.tx,
                c.tx_busy,
                c.events,
                c.commands,
                c.bad,
                DOORBELLS.load(Ordering::Relaxed)
            ),
        ]
    }

    fn mlme(&self) -> bool {
        true
    }

    fn mlme_scan(&mut self, ssid: &[u8]) -> Result<(), RadioError> {
        let mut p = [0u8; 33];
        let len = ssid.len().min(32);
        p[0] = len as u8;
        p[1..1 + len].copy_from_slice(&ssid[..len]);
        self.command(WIFI_CMD_SCAN, &p)
    }

    fn mlme_connect(&mut self, request: &MlmeConnect) -> Result<(), RadioError> {
        if request.auth != MlmeAuth::Open {
            return Err(RadioError::Failed("WPA3 (SAE) через драйвер Linux пока не поддерживается"));
        }
        let ie = &request.ie[..request.ie.len().min(PAYLOAD_MAX - 56)];
        let mut p = alloc::vec![0u8; 56 + ie.len()];
        p[0..6].copy_from_slice(&request.bssid);
        p[6..8].copy_from_slice(&request.channel.mhz().to_le_bytes());
        let len = request.ssid.len().min(32);
        p[8] = len as u8;
        p[9..9 + len].copy_from_slice(&request.ssid[..len]);
        p[41] = user_abi::WIFI_AUTH_OPEN;
        p[42..46].copy_from_slice(&request.pairwise.to_le_bytes());
        p[46..50].copy_from_slice(&request.group.to_le_bytes());
        p[50..54].copy_from_slice(&request.akm.to_le_bytes());
        p[54..56].copy_from_slice(&(ie.len() as u16).to_le_bytes());
        p[56..].copy_from_slice(ie);
        self.command(WIFI_CMD_CONNECT, &p)
    }

    fn mlme_disconnect(&mut self, reason: u16) {
        let _ = self.command(WIFI_CMD_DISCONNECT, &reason.to_le_bytes());
    }

    fn mlme_event(&mut self) -> Option<MlmeEvent> {
        if let Some(event) = self.new_host() {
            return Some(event);
        }
        let mut buf = [0u8; PAYLOAD_MAX];
        loop {
            let (kind, len) = {
                let guard = RING.lock();
                let ring = guard.as_ref()?;
                pop(ring, WIFIRING_EVT_AT, WIFIRING_EVT_SLOTS, EVT, &mut buf, &mut self.counters.bad)?
            };
            self.counters.events += 1;
            if let Some(event) = Self::parse_event(kind, &buf[..len]) {
                return Some(event);
            }
            self.counters.bad += 1;
        }
    }

    fn send_eth(&mut self, frame: &[u8]) -> Result<(), RadioError> {
        let slot = {
            let guard = RING.lock();
            let Some(ring) = guard.as_ref() else { return Err(RadioError::Failed(NOT_RUNNING)) };
            if let Err(err) = push(ring, WIFIRING_TX_AT, WIFIRING_DATA_SLOTS, TX, 0, frame) {
                self.counters.tx_busy += 1;
                return Err(err);
            }
            ring.slot
        };
        self.counters.tx += 1;
        crate::user::driver::kick(slot);
        Ok(())
    }

    fn receive_eth(&mut self, buf: &mut [u8]) -> Option<usize> {
        let guard = RING.lock();
        let ring = guard.as_ref()?;
        let (_, len) = pop(ring, WIFIRING_RX_AT, WIFIRING_DATA_SLOTS, RX, buf, &mut self.counters.bad)?;
        self.counters.rx += 1;
        Some(len)
    }
}
