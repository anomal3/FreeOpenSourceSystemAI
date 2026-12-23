//! Wi-Fi of the PC (03.12): one card (`wifi::radio::Radio` of a driver), the
//! station of `crates/wifi`, the task that drives them and the card the
//! network stack sees once connected.
//!
//! # Locks
//!
//! The radio and the station live in [`DEVICE`], a sleeping [`Mutex`] that
//! only the Wi-Fi task takes: SAE and PBKDF2 cost milliseconds, and under a
//! spin lock that would be milliseconds with interrupts off (the first run
//! measured 4.5 ms). Everything else talks to the task through small spin
//! locks: the network stack's card ([`Port`]) through the frame queues
//! [`TX`]/[`RX`] (it is called from under the interface spin lock, where a
//! mutex is forbidden), the desktop and the shell through [`COMMANDS`] and
//! the [`SNAPSHOT`] the task refreshes.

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
use crate::sync::{Mutex, SpinLock};

struct Device {
    radio: Box<dyn Radio>,
    station: Station,
    /// The Wi-Fi switch («Wi-Fi» in the flyout and «Параметры»).
    enabled: bool,
    /// The connection asked for: remembered with its password when it works.
    pending: Option<(String, String, bool)>,
}

/// What others ask the task to do.
enum Command {
    Scan,
    Connect { ssid: String, password: String, auto: bool },
    Disconnect,
    Enable(bool),
    Country(String),
}

static DEVICE: Mutex<Option<Device>> = Mutex::new(None);
static PRESENT: AtomicBool = AtomicBool::new(false);
static COMMANDS: SpinLock<VecDeque<Command>> = SpinLock::new(VecDeque::new());
/// Ethernet frames from the stack to the air, and back.
static TX: SpinLock<VecDeque<Vec<u8>>> = SpinLock::new(VecDeque::new());
static RX: SpinLock<VecDeque<Vec<u8>>> = SpinLock::new(VecDeque::new());
/// What must not wait behind a download (23.12, see [`urgent`]): goes out
/// before [`TX`].
static TX_FIRST: SpinLock<VecDeque<Vec<u8>>> = SpinLock::new(VecDeque::new());
static STATS: SpinLock<Stats> = SpinLock::new(Stats::default_const());
/// Connected (keys in place) and 802.11n — for `Port::link`.
static LINK_UP: AtomicBool = AtomicBool::new(false);
static LINK_HT: AtomicBool = AtomicBool::new(false);
/// When to look for saved networks again while not connected.
static NEXT_AUTO: AtomicU64 = AtomicU64::new(0);
/// The user disconnected: no automatic join before this time.
static QUIET_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Frames waiting for the air at most (more — the stack hears «busy»).
const QUEUE: usize = 256;

/// Short questions everything else waits for: names, addresses, the opening of
/// a connection. On a slow air the queue is full of data and of
/// acknowledgements of a download; behind them a question was late or lost,
/// and the program said «Could not resolve host» (Roman's laptop, 23.12).
fn urgent(frame: &[u8]) -> bool {
    const IPV4: [u8; 2] = [0x08, 0x00];
    const IPV6: [u8; 2] = [0x86, 0xDD];
    let kind = frame.get(12..14).unwrap_or(&[]);
    if kind != IPV4 {
        return kind != IPV6; // ARP, EAPOL
    }
    let ports_at = 14 + usize::from(frame.get(14).copied().unwrap_or(0) & 0xF) * 4;
    match frame.get(23) {
        Some(1) => true,
        // SYN.
        Some(6) => frame.get(ports_at + 13).is_some_and(|flags| flags & 2 != 0),
        // DNS, DHCP, NTP.
        Some(17) => frame.get(ports_at..ports_at + 4).is_some_and(|p| {
            [[p[0], p[1]], [p[2], p[3]]].iter().any(|port| matches!(u16::from_be_bytes(*port), 53 | 67 | 68 | 123))
        }),
        _ => false,
    }
}

/// The next frame for the radio and whether it came from [`TX_FIRST`].
fn next_to_send() -> Option<(Vec<u8>, bool)> {
    if let Some(frame) = TX_FIRST.lock().pop_front() {
        return Some((frame, true));
    }
    TX.lock().pop_front().map(|frame| (frame, false))
}

fn forget_queued() {
    TX_FIRST.lock().clear();
    TX.lock().clear();
}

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

// ---------------------------------------------------------------------------
// A card that is there and does not run (13.12)
// ---------------------------------------------------------------------------

/// How far a Wi-Fi card a driver found has got (13.12, the owner's ThinkPad
/// P52: Intel Wireless-AC 9560 on the bus, «Сетевые подключения» listed it,
/// and the desktop had no Wi-Fi anywhere - no tray list, no page, no word
/// why). Until the driver hands the card over ([`register`]) the tray,
/// «Доступные сети», «Параметры › Wi-Fi» and `wifi` in the shell show this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardStage {
    /// Found; the driver gets it ready.
    Found,
    /// Its firmware is not on this system (yet).
    NoFirmware,
    /// The firmware is booting.
    Starting,
    /// Could not start; the reason is in [`Pending::reason`].
    Failed,
    /// No driver of ours runs this card (a family not done, an unknown card).
    Unsupported,
}

impl CardStage {
    /// In words, for the desktop and the shell.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Found => "найден, драйвер готовит его",
            Self::NoFirmware => "нет прошивки",
            Self::Starting => "запускается",
            Self::Failed => "не запустился",
            Self::Unsupported => "нет драйвера",
        }
    }

    /// Still on its way (not an error yet).
    #[must_use]
    pub const fn busy(self) -> bool {
        matches!(self, Self::Found | Self::Starting)
    }
}

/// A Wi-Fi card that does not run (yet).
#[derive(Clone, Debug)]
pub struct Pending {
    /// Driver name (`iwlwifi`), `-` for a card without one.
    pub driver: &'static str,
    pub product: String,
    pub stage: CardStage,
    /// Why, in words (empty while it is on its way).
    pub reason: String,
    /// Since when it is in this stage (uptime, ms).
    pub since_ms: u64,
}

static PENDING_CARD: SpinLock<Option<Pending>> = SpinLock::new(None);
/// The driver's «start again» (the switch and «Повторить» of «Параметры»,
/// `wifi retry`).
static RETRY: SpinLock<Option<fn() -> bool>> = SpinLock::new(None);
/// The last lines of the Wi-Fi driver's log (`wifi log`): a Live stick on
/// Ventoy writes no LOG.TXT, so the screen is the way to see them.
static DRIVER_LOG: SpinLock<VecDeque<String>> = SpinLock::new(VecDeque::new());
/// Lines kept for `wifi log`.
const DRIVER_LOG_LINES: usize = 64;

/// A driver says how far its card has got.
pub fn note_card(driver: &'static str, product: &str, stage: CardStage, reason: &str) {
    let mut slot = PENDING_CARD.lock();
    let same = slot.as_ref().is_some_and(|p| p.stage == stage && p.reason == reason && p.product == product);
    if !same {
        *slot = Some(Pending {
            driver,
            product: String::from(product),
            stage,
            reason: String::from(reason),
            since_ms: crate::time::uptime_ms(),
        });
    }
    drop(slot);
    if !same {
        super::bump();
    }
}

/// The card waiting to run (`None` - there is none, or it runs: [`present`]).
#[must_use]
pub fn pending_card() -> Option<Pending> {
    if present() {
        return None;
    }
    PENDING_CARD.lock().clone()
}

/// The driver's way to start its card again.
pub fn set_retry(retry: fn() -> bool) {
    *RETRY.lock() = Some(retry);
}

/// Start a card that did not come up again; `false` - nothing to start.
pub fn retry_card() -> bool {
    if present() {
        return false;
    }
    let retry = *RETRY.lock();
    retry.is_some_and(|retry| retry())
}

/// A line of the Wi-Fi driver's log, kept for `wifi log` (the driver prints
/// it to the log itself).
pub fn note_line(driver: &str, line: &str) {
    let at = crate::time::uptime_ms();
    let mut log = DRIVER_LOG.lock();
    if log.len() >= DRIVER_LOG_LINES {
        log.pop_front();
    }
    log.push_back(alloc::format!("{:>5}.{} {driver}: {line}", at / 1000, (at / 100) % 10));
}

/// What [`note_line`] kept, oldest first.
#[must_use]
pub fn driver_lines() -> Vec<String> {
    DRIVER_LOG.lock().iter().cloned().collect()
}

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

/// A look at the snapshot without copying its network list (the tray asks
/// on every input event).
pub fn peek<R>(look: impl FnOnce(&Snapshot) -> R) -> Option<R> {
    SNAPSHOT.lock().as_ref().map(look)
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
    // when the card is there but did not come up.) Built into the kernel,
    // as LAN drivers are: Wi-Fi may be the laptop's only network (ROADMAP,
    // «Wi-Fi ПК», why not a package).
    // SAFETY: the caller's contract.
    if let Some(radio) = unsafe { crate::net::ath9k::probe(&root) } {
        register(radio);
    }
    // No driver took a card: name wireless controllers (class 02, subclass
    // 80) aloud — a driver is written by these numbers.
    let mut seen = Vec::new();
    // SAFETY: the caller's contract.
    unsafe {
        crate::pci::for_each(&root, |device| {
            // Cards a driver of ours boots by itself (firmware first) are not
            // «without a driver»: they say how they are in `note_card`.
            let ours = crate::net::iwlwifi::supports(device.vendor, device.device)
                || crate::net::ath12k::supports(device.vendor, device.device);
            if device.class == 0x02 && device.subclass == 0x80 && !ours && crate::devices::claimed_by(device.address).is_none() {
                seen.push((device.address, device.vendor, device.device));
            }
            true
        });
    }
    if !present() {
        for (at, vendor, model) in seen {
            kprintln!("  wifi        : {at} {vendor:04x}:{model:04x} is a wireless card, and this kernel has no driver for it");
            if PENDING_CARD.lock().is_none() {
                let product = alloc::format!("Беспроводной адаптер {vendor:04x}:{model:04x}");
                note_card("-", &product, CardStage::Unsupported, "для этой карты в системе нет драйвера");
            }
        }
    }
}

/// A driver hands over its card.
pub fn register(radio: Box<dyn Radio>) {
    if PRESENT.swap(true, Ordering::AcqRel) {
        kprintln!("  wifi        : {} ignored: one Wi-Fi card is in use already", radio.name());
        return;
    }
    *PENDING_CARD.lock() = None;
    let station = Station::new(&*radio, rng);
    let mac = radio.address();
    kprintln!("  wifi        : {} ({}), address {}", radio.name(), radio.product(), crate::net::eth::Display(mac));
    let caps = radio.caps();
    kprintln!(
        "  wifi        : bands{}{}, {}{}",
        if caps.band_2ghz { " 2.4 GHz" } else { "" },
        if caps.band_5ghz { " 5 GHz" } else { "" },
        if caps.ht_caps.is_some() { "802.11n" } else { "802.11a/b/g" },
        if caps.hw_scan { ", firmware scan" } else { "" }
    );
    *DEVICE.lock() = Some(Device { radio, station, enabled: true, pending: None });
    refresh();
    ask(Command::Scan);
    match crate::sched::spawn_daemon("wifi", task) {
        Ok(id) => kprintln!("  wifi        : task {id}, regulatory domain 00 until access points say otherwise"),
        Err(err) => kprintln!("  wifi        : the task did not start: {err}"),
    }
    super::bump();
}

fn ask(command: Command) {
    COMMANDS.lock().push_back(command);
}

/// Look for networks now («Обновить»).
pub fn scan() {
    ask(Command::Scan);
}

/// Join a network; `auto` — join it by itself next time.
pub fn connect(ssid: &str, password: &str, auto: bool) -> Result<(), &'static str> {
    let Some(snap) = snapshot() else { return Err("нет адаптера Wi-Fi") };
    if !snap.enabled {
        return Err("Wi-Fi выключен");
    }
    *LAST_ERROR.lock() = None;
    ask(Command::Connect { ssid: String::from(ssid), password: String::from(password), auto });
    Ok(())
}

/// Leave the network («Отключиться»): no automatic join until asked.
pub fn disconnect() {
    // The user said no: do not come back by ourselves for a while.
    QUIET_UNTIL.store(crate::time::uptime_ms() + 10 * 60_000, Ordering::Release);
    ask(Command::Disconnect);
}

/// The Wi-Fi switch.
pub fn set_enabled(on: bool) {
    ask(Command::Enable(on));
}

/// Set the regulatory domain by hand (`wifi country RU|00`).
pub fn set_country(code: &str) {
    ask(Command::Country(String::from(code)));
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

/// Copy the state for the desktop (the task, or `register`).
fn refresh() {
    let guard = DEVICE.lock();
    let Some(dev) = guard.as_ref() else { return };
    let station = &dev.station;
    let link = station.link();
    LINK_UP.store(link.is_some(), Ordering::Release);
    LINK_HT.store(link.as_ref().is_some_and(|l| l.ht), Ordering::Release);
    let joining = match station.phase() {
        Phase::Authenticating | Phase::Associating | Phase::Handshake | Phase::Scanning => {
            station.target().map(|s| String::from_utf8_lossy(&s).into_owned())
        }
        _ => None,
    };
    let snap = Snapshot {
        driver: dev.radio.name(),
        product: dev.radio.product(),
        mac: dev.radio.address(),
        enabled: dev.enabled,
        phase: station.phase(),
        scanning: station.scanning(),
        networks: station.table.networks(),
        link,
        joining,
        last_error: LAST_ERROR.lock().clone(),
        country: station.country.code(),
        counters: station.stats,
        radio_lines: dev.radio.report(),
    };
    drop(guard);
    *SNAPSHOT.lock() = Some(snap);
}

/// Carry out what was asked; returns whether anything was.
fn run_commands(now: u64) -> bool {
    let mut any = false;
    loop {
        let Some(command) = COMMANDS.lock().pop_front() else { return any };
        any = true;
        let mut guard = DEVICE.lock();
        let Some(dev) = guard.as_mut() else { return any };
        match command {
            Command::Scan if dev.enabled && dev.station.phase() != Phase::Scanning => {
                dev.station.scan(now, &mut *dev.radio, &[]);
            }
            Command::Scan => {}
            Command::Connect { ssid, password, auto } => {
                if !dev.enabled {
                    continue;
                }
                dev.pending = Some((ssid.clone(), password.clone(), auto));
                let req = ConnectRequest { ssid: ssid.as_bytes().to_vec(), password: password.into_bytes(), bssid: None };
                drop(guard);
                kprintln!("  wifi        : joining '{ssid}'");
                let mut guard = DEVICE.lock();
                if let Some(dev) = guard.as_mut() {
                    dev.station.connect(now, &mut *dev.radio, req);
                }
            }
            Command::Disconnect => {
                dev.pending = None;
                dev.station.disconnect(now, &mut *dev.radio);
            }
            Command::Enable(on) => {
                if dev.enabled != on {
                    if !on {
                        dev.station.disconnect(now, &mut *dev.radio);
                    }
                    let _ = dev.radio.set_power(on);
                    dev.enabled = on;
                    drop(guard);
                    kprintln!("  wifi        : switched {}", if on { "on" } else { "off" });
                    if on {
                        ask(Command::Scan);
                    }
                }
            }
            Command::Country(code) => {
                dev.station.country = wifi::regdom::Country::from_code(code.as_bytes());
                dev.station.country_fixed = true;
            }
        }
    }
}

/// What was lost by the last line of [`note_losses`], and the lines so far.
static LOST_TOLD: AtomicU64 = AtomicU64::new(0);
static LOSS_LINES: AtomicU64 = AtomicU64::new(0);

/// A line in the log when frames get lost (23.12), so that a report from a
/// machine we do not have shows it: at most one in half a minute, only when
/// there is something new, and forty for a boot.
fn note_losses() {
    let stats = *STATS.lock();
    let Some(s) = snapshot() else { return };
    let c = s.counters;
    let lost = stats.rx_dropped + stats.tx_dropped + c.tx_failed + c.rx_bad_crypto + c.rx_replay;
    if lost < LOST_TOLD.load(Ordering::Relaxed) + 20 || LOSS_LINES.fetch_add(1, Ordering::Relaxed) >= 40 {
        return;
    }
    LOST_TOLD.store(lost, Ordering::Relaxed);
    kprintln!(
        "  wifi        : losses: in {} (dropped {}, crypto {}, replays {}), out {} (dropped {}, failed {}), waiting {}",
        stats.rx_frames, stats.rx_dropped, c.rx_bad_crypto, c.rx_replay, stats.tx_frames, stats.tx_dropped, c.tx_failed, TX.lock().len()
    );
    for line in &s.radio_lines {
        kprintln!("  wifi        : {line}");
    }
}

/// The task: commands, radio, station timers, frame queues, events.
fn task() {
    let mut buf = alloc::vec![0u8; 4096];
    let mut refreshed_at = 0u64;
    let mut losses_at = 0u64;
    let mut next_background = crate::time::uptime_ms() + 60_000;
    loop {
        let now = crate::time::uptime_ms();
        let commanded = run_commands(now);
        let mut events = Vec::new();
        let mut frames = 0usize;
        let mut busy = false;
        let mut connected = false;
        {
            let mut guard = DEVICE.lock();
            let Some(dev) = guard.as_mut() else { return };
            if dev.enabled {
                dev.station.poll(now, &mut *dev.radio);
                dev.radio.tick(now);
                // Received: management to the station, data to the stack.
                let mut eth = Vec::new();
                for _ in 0..64 {
                    let Some(info) = dev.radio.receive(&mut buf) else { break };
                    let len = info.len.min(buf.len());
                    dev.station.on_frame(now, &mut *dev.radio, &buf[..len], &info, &mut eth);
                }
                // Fullmac cards (the Linux driver host, `wifi::ldhost`, 13.12):
                // their events and Ethernet frames; nothing for the others.
                dev.station.poll_mlme(now, &mut *dev.radio, &mut eth);
                if !eth.is_empty() {
                    let mut rx = RX.lock();
                    let mut stats = STATS.lock();
                    for frame in eth {
                        if rx.len() < QUEUE && frame.len() <= FRAME_MAX {
                            stats.rx_frames += 1;
                            stats.rx_bytes += frame.len() as u64;
                            rx.push_back(frame);
                            frames += 1;
                        } else {
                            stats.rx_dropped += 1;
                        }
                    }
                }
                // To send: what the stack queued.
                for _ in 0..64 {
                    let Some((frame, first)) = next_to_send() else { break };
                    let result = dev.station.send(&mut *dev.radio, &frame);
                    // The card is full: the frame waits for its next round.
                    // Until 23.12 it was thrown away here, up to 64 in a row.
                    if matches!(result, Err(RadioError::Busy)) {
                        let queue = if first { &TX_FIRST } else { &TX };
                        queue.lock().push_front(frame);
                        break;
                    }
                    let mut stats = STATS.lock();
                    match result {
                        Ok(()) => {
                            stats.tx_frames += 1;
                            stats.tx_bytes += frame.len() as u64;
                        }
                        Err(_) => stats.tx_dropped += 1,
                    }
                }
                while let Some(event) = dev.station.next_event() {
                    events.push(event);
                }
                busy = dev.station.phase() != Phase::Idle || dev.station.scanning();
                connected = dev.station.phase() == Phase::Connected;
            } else {
                forget_queued();
            }
        }
        if frames > 0 {
            crate::net::on_interrupt();
        }
        let had_events = !events.is_empty() || commanded;
        for event in events {
            on_event(event, now);
        }
        if !connected && now >= next_background {
            // Windows looks around about once a minute when not connected.
            next_background = now + 60_000;
            ask(Command::Scan);
        }
        let auto_at = NEXT_AUTO.load(Ordering::Acquire);
        if !connected && !busy && auto_at != 0 && now >= auto_at {
            NEXT_AUTO.store(0, Ordering::Release);
            ask(Command::Scan);
        }
        if had_events || now.saturating_sub(refreshed_at) >= 500 {
            refreshed_at = now;
            refresh();
            if had_events {
                super::bump();
            }
        }
        if connected && now >= losses_at {
            losses_at = now + 30_000;
            note_losses();
        }
        crate::sched::sleep_ms(if busy { 1 } else { 10 });
    }
}

fn on_event(event: Event, now: u64) {
    match event {
        Event::ScanDone => {
            let (found, country) = {
                let guard = DEVICE.lock();
                guard.as_ref().map_or((0, "00"), |d| (d.station.table.networks().len(), d.station.country.code()))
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
            LINK_UP.store(true, Ordering::Release);
            RX.lock().clear();
            forget_queued();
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
            LINK_UP.store(false, Ordering::Release);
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
    if QUIET_UNTIL.load(Ordering::Acquire) > crate::time::uptime_ms() {
        return; // the user disconnected a moment ago
    }
    let networks = {
        let guard = DEVICE.lock();
        let Some(dev) = guard.as_ref() else { return };
        if !dev.enabled || dev.station.phase() != Phase::Idle || dev.pending.is_some() || !COMMANDS.lock().is_empty() {
            return;
        }
        dev.station.table.networks()
    };
    let saved = super::saved_networks();
    for bss in &networks {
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

/// Wi-Fi as a network card: Ethernet frames go through queues to the Wi-Fi
/// task and the station.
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
        if !LINK_UP.load(Ordering::Acquire) {
            STATS.lock().tx_dropped += 1;
            return Err(CardError::Stopped);
        }
        let queue = if urgent(frame) { &TX_FIRST } else { &TX };
        let mut tx = queue.lock();
        if tx.len() >= QUEUE {
            drop(tx);
            STATS.lock().tx_dropped += 1;
            return Err(CardError::Busy);
        }
        tx.push_back(frame.to_vec());
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let data = RX.lock().pop_front()?;
        let len = data.len().min(FRAME_MAX);
        frame[..len].copy_from_slice(&data[..len]);
        Some(len)
    }

    fn stats(&self) -> Stats {
        *STATS.lock()
    }

    /// The Wi-Fi task wakes the network task when it queued frames.
    fn interrupts(&self) -> bool {
        true
    }

    fn link(&self) -> Option<(bool, u32)> {
        // Rate of the association: what the radio offered (no rate reports
        // from drivers yet) — 802.11n one stream 65, g/a 54.
        Some((LINK_UP.load(Ordering::Acquire), if LINK_HT.load(Ordering::Acquire) { 65 } else { 54 }))
    }

    fn wireless(&self) -> bool {
        true
    }
}
