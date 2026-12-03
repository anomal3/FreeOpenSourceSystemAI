//! Wi-Fi of the PC (03.12): one card (`wifi::radio::Radio` of a driver), the
//! station of `crates/wifi`, the task that drives them and the card the
//! network stack sees once connected.
//!
//! # Locks
//!
//! [`DEVICE`] holds the radio and the station. The network task reaches it
//! from under the interface lock (`Port::send`/`receive`), so the Wi-Fi task
//! never takes the interface lock while holding [`DEVICE`]: it collects
//! events under the lock and acts on them (attach to the stack, remember the
//! network) after letting it go. The desktop never takes [`DEVICE`]: it
//! reads [`SNAPSHOT`], which the task refreshes.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use wifi::bss::Bss;
use wifi::radio::{Radio, RadioError};
use wifi::station::{ConnectRequest, Event, LinkInfo, Phase, Station};

use crate::kprintln;
use crate::net::card::{Card, CardError, FRAME_MAX, Stats};
use crate::sync::SpinLock;

struct Device {
    radio: Box<dyn Radio>,
    station: Station,
    /// Ethernet frames for the network stack.
    rx: VecDeque<Vec<u8>>,
    stats: Stats,
    /// The Wi-Fi switch («Wi-Fi» in the flyout and «Параметры»).
    enabled: bool,
    /// The connection asked for: remembered with its password when it works.
    pending: Option<(String, String, bool)>,
}

static DEVICE: SpinLock<Option<Device>> = SpinLock::new(None);
static PRESENT: AtomicBool = AtomicBool::new(false);
/// A scan or join asked from outside the task (the desktop, the shell).
static ASK_SCAN: AtomicBool = AtomicBool::new(false);
/// When to look for saved networks again while not connected.
static NEXT_AUTO: AtomicU64 = AtomicU64::new(0);

/// What the desktop shows — a copy, refreshed by the task.
#[derive(Clone)]
pub struct Snapshot {
    pub driver: &'static str,
    pub product: &'static str,
    pub mac: [u8; 6],
    pub enabled: bool,
    pub phase: Phase,
    pub scanning: bool,
    /// One per network name, loudest first.
    pub networks: Vec<Bss>,
    pub link: Option<LinkInfo>,
    /// The network being joined.
    pub joining: Option<String>,
    /// Why the last connection failed, in words.
    pub last_error: Option<String>,
    pub country: &'static str,
    pub counters: wifi::station::Stats,
    pub radio_lines: Vec<String>,
}

static SNAPSHOT: SpinLock<Option<Snapshot>> = SpinLock::new(None);
static LAST_ERROR: SpinLock<Option<String>> = SpinLock::new(None);

fn rng(buffer: &mut [u8]) {
    let _ = crate::random::fill(buffer);
}

/// Is there a PC Wi-Fi card.
#[must_use]
pub fn present() -> bool {
    PRESENT.load(Ordering::Acquire)
}

/// The last snapshot (`None` — no card).
#[must_use]
pub fn snapshot() -> Option<Snapshot> {
    SNAPSHOT.lock().clone()
}

/// Find Wi-Fi cards we drive on the PCI bus (after the wired card was
/// chosen in `net::init`).
///
/// # Safety
///
/// As `net::init`: own page tables, `rsdp` from the handoff.
pub unsafe fn probe(rsdp: u64) {
    if present() {
        return;
    }
    if rsdp == 0 && !crate::pci::has_tree_host() {
        return;
    }
    // SAFETY: the caller's contract.
    let Ok(root) = (unsafe { crate::pci::Root::discover(rsdp) }) else { return };
    // Drivers, in the order of how common the card is on Roman's machines.
    // (Each returns `None` when its card is absent, and says why in the log
    // when the card is there but did not come up.)
    // No driver took a card: name wireless controllers (class 02, subclass
    // 80) aloud — a driver is written by these numbers.
    let mut seen = Vec::new();
    // SAFETY: the caller's contract.
    unsafe {
        crate::pci::for_each(&root, |device| {
            if device.class == 0x02 && device.subclass == 0x80 {
                seen.push((device.address, device.vendor, device.device));
            }
            true
        });
    }
    if !present() {
        for (at, vendor, model) in seen {
            kprintln!("  wifi        : {at} {vendor:04x}:{model:04x} is a wireless card, and this kernel has no driver for it");
        }
    }
}

/// A driver hands over its card.
pub fn register(radio: Box<dyn Radio>) {
    if PRESENT.swap(true, Ordering::AcqRel) {
        kprintln!("  wifi        : {} ignored: one Wi-Fi card is in use already", radio.name());
        return;
    }
    let station = Station::new(&*radio, rng);
    let mac = radio.address();
    kprintln!(
        "  wifi        : {} ({}), address {}",
        radio.name(),
        radio.product(),
        crate::net::eth::Display(mac)
    );
    let caps = radio.caps();
    kprintln!(
        "  wifi        : bands{}{}, {}{}",
        if caps.band_2ghz { " 2.4 GHz" } else { "" },
        if caps.band_5ghz { " 5 GHz" } else { "" },
        if caps.ht_caps.is_some() { "802.11n" } else { "802.11a/b/g" },
        if caps.hw_scan { ", firmware scan" } else { "" }
    );
    *DEVICE.lock() = Some(Device { radio, station, rx: VecDeque::new(), stats: Stats::default(), enabled: true, pending: None });
    refresh();
    ASK_SCAN.store(true, Ordering::Release);
    match crate::sched::spawn_daemon("wifi", task) {
        Ok(id) => kprintln!("  wifi        : task {id}, regulatory domain 00 until access points say otherwise"),
        Err(err) => kprintln!("  wifi        : the task did not start: {err}"),
    }
    super::bump();
}

/// Look for networks now («Обновить»).
pub fn scan() {
    ASK_SCAN.store(true, Ordering::Release);
}

/// Join a network; `auto` — join it by itself next time.
pub fn connect(ssid: &str, password: &str, auto: bool) -> Result<(), &'static str> {
    let mut guard = DEVICE.lock();
    let dev = guard.as_mut().ok_or("нет адаптера Wi-Fi")?;
    if !dev.enabled {
        return Err("Wi-Fi выключен");
    }
    let now = crate::time::uptime_ms();
    dev.pending = Some((String::from(ssid), String::from(password), auto));
    let req = ConnectRequest { ssid: ssid.as_bytes().to_vec(), password: password.as_bytes().to_vec(), bssid: None };
    dev.station.connect(now, &mut *dev.radio, req);
    drop(guard);
    *LAST_ERROR.lock() = None;
    kprintln!("  wifi        : joining '{ssid}'");
    refresh();
    super::bump();
    Ok(())
}

/// Leave the network («Отключиться»): no automatic join until asked.
pub fn disconnect() {
    let mut guard = DEVICE.lock();
    let Some(dev) = guard.as_mut() else { return };
    let now = crate::time::uptime_ms();
    dev.pending = None;
    dev.station.disconnect(now, &mut *dev.radio);
    drop(guard);
    // The user said no: do not come back by ourselves for a while.
    NEXT_AUTO.store(crate::time::uptime_ms() + 10 * 60_000, Ordering::Release);
}

/// The Wi-Fi switch.
pub fn set_enabled(on: bool) {
    let mut guard = DEVICE.lock();
    let Some(dev) = guard.as_mut() else { return };
    if dev.enabled == on {
        return;
    }
    let now = crate::time::uptime_ms();
    if !on {
        dev.station.disconnect(now, &mut *dev.radio);
    }
    let _ = dev.radio.set_power(on);
    dev.enabled = on;
    drop(guard);
    kprintln!("  wifi        : switched {}", if on { "on" } else { "off" });
    if on {
        ASK_SCAN.store(true, Ordering::Release);
    }
    refresh();
    super::bump();
}

/// Set the regulatory domain by hand (`wifi country RU|00`).
pub fn set_country(code: &str) {
    let mut guard = DEVICE.lock();
    let Some(dev) = guard.as_mut() else { return };
    dev.station.country = wifi::regdom::Country::from_code(code.as_bytes());
    dev.station.country_fixed = true;
}

/// Is `name` the driver name of our card (the network stack's adapter list).
#[must_use]
pub fn is_driver(name: &str) -> bool {
    SNAPSHOT.lock().as_ref().is_some_and(|s| s.driver == name)
}

/// Product name of the card.
#[must_use]
pub fn product() -> &'static str {
    SNAPSHOT.lock().as_ref().map_or("Беспроводной адаптер", |s| s.product)
}

fn refresh() {
    let guard = DEVICE.lock();
    let Some(dev) = guard.as_ref() else { return };
    let station = &dev.station;
    let snap = Snapshot {
        driver: dev.radio.name(),
        product: dev.radio.product(),
        mac: dev.radio.address(),
        enabled: dev.enabled,
        phase: station.phase(),
        scanning: station.scanning(),
        networks: station.table.networks(),
        link: station.link(),
        joining: match station.phase() {
            Phase::Authenticating | Phase::Associating | Phase::Handshake => station.target().map(|s| String::from_utf8_lossy(&s).into_owned()),
            Phase::Scanning => station.target().map(|s| String::from_utf8_lossy(&s).into_owned()),
            _ => None,
        },
        last_error: LAST_ERROR.lock().clone(),
        country: station.country.code(),
        counters: station.stats,
        radio_lines: dev.radio.report(),
    };
    drop(guard);
    *SNAPSHOT.lock() = Some(snap);
}

/// The task: radio, station timers, events.
fn task() {
    let mut buf = alloc::vec![0u8; 4096];
    let mut refreshed_at = 0u64;
    let mut next_background = crate::time::uptime_ms() + 60_000;
    loop {
        let now = crate::time::uptime_ms();
        let mut events = Vec::new();
        let mut frames = 0usize;
        let mut busy = false;
        let mut connected = false;
        {
            let mut guard = DEVICE.lock();
            let Some(dev) = guard.as_mut() else { return };
            if dev.enabled {
                if ASK_SCAN.swap(false, Ordering::AcqRel) && dev.station.phase() != Phase::Scanning {
                    dev.station.scan(now, &mut *dev.radio, &[]);
                }
                dev.station.poll(now, &mut *dev.radio);
                dev.radio.tick(now);
                let mut eth = Vec::new();
                for _ in 0..64 {
                    let Some(info) = dev.radio.receive(&mut buf) else { break };
                    let len = info.len.min(buf.len());
                    dev.station.on_frame(now, &mut *dev.radio, &buf[..len], &info, &mut eth);
                }
                for frame in eth {
                    if dev.rx.len() < 256 && frame.len() <= FRAME_MAX {
                        dev.stats.rx_frames += 1;
                        dev.stats.rx_bytes += frame.len() as u64;
                        dev.rx.push_back(frame);
                        frames += 1;
                    } else {
                        dev.stats.rx_dropped += 1;
                    }
                }
                while let Some(event) = dev.station.next_event() {
                    events.push(event);
                }
                busy = dev.station.phase() != Phase::Idle || dev.station.scanning();
                connected = dev.station.phase() == Phase::Connected;
            } else {
                ASK_SCAN.store(false, Ordering::Release);
            }
        }
        if frames > 0 {
            crate::net::on_interrupt();
        }
        let had_events = !events.is_empty();
        for event in events {
            on_event(event, now);
        }
        if !connected && now >= next_background {
            // Windows looks around about once a minute when not connected.
            next_background = now + 60_000;
            ASK_SCAN.store(true, Ordering::Release);
        }
        let auto_at = NEXT_AUTO.load(Ordering::Acquire);
        if !connected && !busy && auto_at != 0 && now >= auto_at {
            NEXT_AUTO.store(0, Ordering::Release);
            ASK_SCAN.store(true, Ordering::Release);
        }
        if had_events || now.saturating_sub(refreshed_at) >= 500 {
            refreshed_at = now;
            refresh();
            if had_events {
                super::bump();
            }
        }
        crate::sched::sleep_ms(if busy { 1 } else { 10 });
    }
}

fn on_event(event: Event, now: u64) {
    match event {
        Event::ScanDone => {
            let count = SNAPSHOT.lock().as_ref().map_or(0, |s| s.networks.len());
            let (found, country) = {
                let guard = DEVICE.lock();
                guard.as_ref().map_or((count, "00"), |d| (d.station.table.networks().len(), d.station.country.code()))
            };
            kprintln!("  wifi        : scan done, {found} network(s), domain {country}");
            auto_join();
        }
        Event::Connected(info) => {
            let ssid = String::from_utf8_lossy(&info.ssid).into_owned();
            kprintln!(
                "  wifi        : connected to '{ssid}' ({}, channel {}, {} dBm, {})",
                info.security.text(),
                info.channel.number,
                info.signal_dbm,
                info.protocol()
            );
            let (pending, name, mac) = {
                let mut guard = DEVICE.lock();
                match guard.as_mut() {
                    Some(dev) => (dev.pending.take(), dev.radio.name(), dev.radio.address()),
                    None => return,
                }
            };
            if let Some((pssid, password, auto)) = pending {
                if pssid == ssid {
                    super::remember(&ssid, &password, auto);
                }
            }
            *LAST_ERROR.lock() = None;
            crate::net::attach_wifi(Box::new(Port { name, mac }));
        }
        Event::Failed(failure) => {
            let text = failure.text();
            kprintln!("  wifi        : connection failed: {failure:?} ({text})");
            *LAST_ERROR.lock() = Some(text);
            if let Some(dev) = DEVICE.lock().as_mut() {
                dev.pending = None;
            }
        }
        Event::Disconnected { reason, lost } => {
            if lost {
                kprintln!("  wifi        : the access point is gone (no beacons)");
            } else {
                kprintln!("  wifi        : disconnected, reason {reason}");
            }
            crate::net::detach_wifi();
            // Not by the user (reason 3 is ours): look for it again soon.
            if lost || reason != wifi::station::REASON_LEAVING {
                NEXT_AUTO.store(now + 3_000, Ordering::Release);
            }
        }
    }
}

/// After a scan, not connected: join the loudest saved network marked
/// «Подключаться автоматически».
fn auto_join() {
    let snapshot = {
        let guard = DEVICE.lock();
        let Some(dev) = guard.as_ref() else { return };
        if !dev.enabled || dev.station.phase() != Phase::Idle || dev.pending.is_some() {
            return;
        }
        dev.station.table.networks()
    };
    if NEXT_AUTO.load(Ordering::Acquire) > crate::time::uptime_ms() + 60_000 {
        return; // the user disconnected a moment ago
    }
    let saved = super::saved_networks();
    for bss in snapshot.iter() {
        let name = bss.name();
        if let Some(known) = saved.iter().find(|k| k.ssid == name && k.auto) {
            kprintln!("  wifi        : '{name}' is saved, joining by itself");
            let _ = connect(&name, &known.password, true);
            return;
        }
    }
}

/// Lines for `wifi` in the shell.
#[must_use]
pub fn status_lines() -> Vec<String> {
    refresh();
    let Some(s) = snapshot() else { return alloc::vec![String::from("wifi: no Wi-Fi card")] };
    let mut out = Vec::new();
    out.push(alloc::format!("wifi: {} ({}), {}, domain {}", s.driver, s.product, if s.enabled { "on" } else { "off" }, s.country));
    out.push(alloc::format!("  address  {}", crate::net::eth::Display(s.mac)));
    out.push(alloc::format!("  state    {:?}{}", s.phase, if s.scanning { ", scanning" } else { "" }));
    if let Some(link) = &s.link {
        let b = link.bssid;
        out.push(alloc::format!(
            "  link     '{}' {} ch {} {} dBm {} bssid {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            String::from_utf8_lossy(&link.ssid),
            link.security.text(),
            link.channel.number,
            link.signal_dbm,
            link.protocol(),
            b[0],
            b[1],
            b[2],
            b[3],
            b[4],
            b[5]
        ));
    }
    if let Some(error) = &s.last_error {
        out.push(alloc::format!("  error    {error}"));
    }
    let c = s.counters;
    out.push(alloc::format!(
        "  frames   beacons {} rx {} tx {} (failed {}) crypto errors {} replays {} dups {}",
        c.beacons, c.rx_data, c.tx_data, c.tx_failed, c.rx_bad_crypto, c.rx_replay, c.rx_dup
    ));
    out.extend(s.radio_lines.iter().map(|l| alloc::format!("  {l}")));
    out
}

// ---------------------------------------------------------------------------
// The card of the network stack
// ---------------------------------------------------------------------------

/// Wi-Fi as a network card: Ethernet frames in and out through the station.
pub struct Port {
    name: &'static str,
    mac: [u8; 6],
}

impl Card for Port {
    fn name(&self) -> &'static str {
        self.name
    }

    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), CardError> {
        let mut guard = DEVICE.lock();
        let Some(dev) = guard.as_mut() else { return Err(CardError::Stopped) };
        match dev.station.send(&mut *dev.radio, frame) {
            Ok(()) => {
                dev.stats.tx_frames += 1;
                dev.stats.tx_bytes += frame.len() as u64;
                Ok(())
            }
            Err(RadioError::Busy) => {
                dev.stats.tx_dropped += 1;
                Err(CardError::Busy)
            }
            Err(_) => {
                dev.stats.tx_dropped += 1;
                Err(CardError::Stopped)
            }
        }
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let mut guard = DEVICE.lock();
        let dev = guard.as_mut()?;
        let data = dev.rx.pop_front()?;
        let len = data.len().min(FRAME_MAX);
        frame[..len].copy_from_slice(&data[..len]);
        Some(len)
    }

    fn stats(&self) -> Stats {
        DEVICE.lock().as_ref().map_or_else(Stats::default, |dev| dev.stats)
    }

    /// The Wi-Fi task wakes the network task when it queued frames.
    fn interrupts(&self) -> bool {
        true
    }

    fn link(&self) -> Option<(bool, u32)> {
        let guard = DEVICE.lock();
        let dev = guard.as_ref()?;
        let link = dev.station.link();
        // Rate of the association: what the radio offered (no rate
        // reports from drivers yet) — 802.11n one stream 65, g/a 54.
        Some((link.is_some(), if link.as_ref().is_some_and(|l| l.ht) { 65 } else { 54 }))
    }

    fn wireless(&self) -> bool {
        true
    }
}
