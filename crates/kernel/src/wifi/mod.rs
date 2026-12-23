//! Wi-Fi: что о нём известно столу (03.11; ПК — с 03.12).
//!
//! Драйвер — у каждой машины свой: на телефоне — блок связи MT6765
//! (`arch::aarch64::mtk_consys`, прошивка сама строит кадры), на ПК — карта
//! с договором `wifi::radio::Radio` и станция `crates/wifi` ([`pc`]).
//! Показывают их трей, панель «Доступные сети» и «Параметры» — через
//! функции этого файла, одинаковые для обоих.

// На ПК пути телефона стоят без вызовов, и наоборот (телефон не рисует
// полей вида ПК — качество сигнала, свойства адаптера).
#![allow(dead_code)]

pub mod hwsim;
pub mod ldhost;
pub mod pc;

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, Ordering};

/// Где Wi-Fi сейчас.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// У машины нет оборудования, которое мы умеем включать.
    Absent,
    /// Оборудование есть, выключено.
    Off,
    /// Включается.
    Starting,
    /// Прошивка блока связи запущена и отвечает; поиска сетей ещё нет.
    FirmwareUp,
    /// Включить не вышло.
    Failed,
    /// Прошивка Wi-Fi запущена, идёт поиск сетей.
    Scanning,
    /// Поиск закончен — список сетей в [`networks`].
    Ready,
}

static STATE: AtomicU8 = AtomicU8::new(0);
/// Блок связи уже включён этим ядром (питание, прошивки, WMT).
static CONSYS_UP: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn state_was_up() -> bool {
    CONSYS_UP.load(Ordering::Relaxed)
}

impl State {
    const fn code(self) -> u8 {
        match self {
            Self::Absent => 0,
            Self::Off => 1,
            Self::Starting => 2,
            Self::FirmwareUp => 3,
            Self::Failed => 4,
            Self::Scanning => 5,
            Self::Ready => 6,
        }
    }

    const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Off,
            2 => Self::Starting,
            3 => Self::FirmwareUp,
            4 => Self::Failed,
            5 => Self::Scanning,
            6 => Self::Ready,
            _ => Self::Absent,
        }
    }

    /// Короткая подпись — для плитки шторки.
    #[must_use]
    pub const fn note(self) -> &'static str {
        match self {
            Self::Absent => "нет оборудования",
            Self::Off => "выключен",
            Self::Starting => "включается…",
            Self::FirmwareUp => "блок связи запущен",
            Self::Failed => "не включился",
            Self::Scanning => "ищет сети…",
            Self::Ready => "включён",
        }
    }
}

// ---------------------------------------------------------------------------
// The view for the desktop (03.12): the tray icon, «Доступные сети»,
// «Параметры → Сеть и Интернет → Wi-Fi». Same for the PC and the phone.
// ---------------------------------------------------------------------------

/// A network of the list «Доступные сети».
#[derive(Clone, Debug)]
pub struct NetworkView {
    pub ssid: String,
    /// Bars of the icon 1–4 (0 — the driver does not tell the signal).
    pub bars: u8,
    /// «Качество сигнала», %.
    pub quality: u8,
    pub signal_dbm: i8,
    /// A lock on the icon.
    pub secured: bool,
    /// «WPA2-Personal», «Открытая»…
    pub security: &'static str,
    /// We can join it (not WEP, not 802.1X).
    pub supported: bool,
    pub channel: u8,
    /// Not 2.4 GHz (5 or 6 GHz): the band is named in the list.
    pub five_ghz: bool,
    /// «2,4 ГГц» / «5 ГГц» / «6 ГГц».
    pub band: &'static str,
    pub connected: bool,
    /// A password is saved for it.
    pub known: bool,
    /// «Подключаться автоматически» is on for it.
    pub auto: bool,
}

/// The connection («Свойства» of a Windows network).
#[derive(Clone, Debug)]
pub struct LinkView {
    pub ssid: String,
    pub security: &'static str,
    /// «Wi-Fi 4 (802.11n)».
    pub protocol: &'static str,
    pub channel: u8,
    /// «2,4 ГГц» / «5 ГГц» / «6 ГГц».
    pub band: &'static str,
    pub bssid: [u8; 6],
    pub signal_dbm: i8,
    pub bars: u8,
    pub quality: u8,
    pub cipher: &'static str,
    pub group_cipher: &'static str,
    /// Product name of the adapter («Описание»).
    pub adapter: &'static str,
    pub mac: [u8; 6],
}

/// A saved network.
#[derive(Clone, Debug)]
pub struct Known {
    pub ssid: String,
    pub password: String,
    pub auto: bool,
}

/// Is there a Wi-Fi adapter at all (the tray shows the Wi-Fi icon then).
#[must_use]
pub fn has_adapter() -> bool {
    state() != State::Absent
}

/// Networks around, as the list shows them: the connected one first, then
/// by signal.
#[must_use]
pub fn available() -> Vec<NetworkView> {
    let saved = saved_networks();
    let connected = connected();
    let mut out: Vec<NetworkView> = Vec::new();
    if let Some(snap) = pc::snapshot() {
        for bss in &snap.networks {
            let ssid = bss.name();
            let known = saved.iter().find(|k| k.ssid == ssid);
            let security = bss.security();
            out.push(NetworkView {
                bars: bss.bars(),
                quality: bss.quality(),
                signal_dbm: bss.signal_dbm,
                secured: security.secured(),
                security: security.text(),
                supported: security.supported(),
                channel: bss.channel.number,
                five_ghz: bss.channel.is_5ghz(),
                band: band_name(bss.channel),
                connected: connected.as_deref() == Some(ssid.as_str()),
                known: known.is_some(),
                auto: known.is_some_and(|k| k.auto),
                ssid,
            });
        }
    } else {
        for (ssid, channel) in networks() {
            if ssid.is_empty() {
                continue;
            }
            let known = saved.iter().find(|k| k.ssid == ssid);
            out.push(NetworkView {
                bars: 0,
                quality: 0,
                signal_dbm: 0,
                secured: true,
                security: "WPA2-Personal",
                supported: true,
                channel,
                five_ghz: channel > 14,
                band: if channel > 14 { "5 ГГц" } else { "2,4 ГГц" },
                connected: connected.as_deref() == Some(ssid.as_str()),
                known: known.is_some(),
                auto: known.is_some_and(|k| k.auto),
                ssid,
            });
        }
    }
    out.sort_by_key(|n| (!n.connected, core::cmp::Reverse(n.signal_dbm)));
    out
}

/// The band in words.
fn band_name(channel: wifi::radio::Channel) -> &'static str {
    match channel.band {
        wifi::radio::Band::Ghz2 => "2,4 ГГц",
        wifi::radio::Band::Ghz5 => "5 ГГц",
        wifi::radio::Band::Ghz6 => "6 ГГц",
    }
}

/// The connection, if any.
#[must_use]
pub fn link_view() -> Option<LinkView> {
    if let Some(snap) = pc::snapshot() {
        let link = snap.link?;
        return Some(LinkView {
            ssid: String::from_utf8_lossy(&link.ssid).into_owned(),
            security: link.security.text(),
            protocol: link.protocol(),
            channel: link.channel.number,
            band: band_name(link.channel),
            bssid: link.bssid,
            signal_dbm: link.signal_dbm,
            bars: wifi::bss::bars(link.signal_dbm),
            quality: wifi::bss::quality(link.signal_dbm),
            cipher: link.cipher,
            group_cipher: link.group_cipher,
            adapter: snap.product,
            mac: snap.mac,
        });
    }
    let ssid = connected()?;
    let (channel, security, bssid) = link()?;
    Some(LinkView {
        ssid,
        security,
        protocol: "Wi-Fi 4 (802.11n)",
        channel,
        band: "2,4 ГГц",
        bssid,
        signal_dbm: 0,
        bars: 0,
        quality: 0,
        cipher: "CCMP (AES)",
        group_cipher: "",
        adapter: "MediaTek Wi-Fi",
        mac: [0; 6],
    })
}

/// Bars of the tray icon when connected (1–4); `None` — not connected.
#[must_use]
pub fn bars() -> Option<u8> {
    if let Some(snap) = pc::snapshot() {
        return snap.link.map(|l| wifi::bss::bars(l.signal_dbm));
    }
    connected().map(|_| 4)
}

/// What the tray icon shows (03.12, the desktop's Wi-Fi UI).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tray {
    /// No adapter: the wired icon.
    Absent,
    /// Switched off.
    Off,
    /// On, not connected (searching or joining).
    Idle,
    /// Connected: bars 1–4.
    Bars(u8),
}

/// The tray icon's state, cheap: no copy of the network list.
#[must_use]
pub fn tray() -> Tray {
    if pc::present() {
        return pc::peek(|snap| {
            if !snap.enabled {
                Tray::Off
            } else {
                snap.link.as_ref().map_or(Tray::Idle, |link| Tray::Bars(wifi::bss::bars(link.signal_dbm).clamp(1, 4)))
            }
        })
        .unwrap_or(Tray::Idle);
    }
    match state() {
        State::Absent => Tray::Absent,
        State::Off | State::Failed => Tray::Off,
        _ if connected().is_some() => Tray::Bars(4),
        _ => Tray::Idle,
    }
}

/// The adapter: driver, product, MAC.
#[must_use]
pub fn adapter() -> Option<(&'static str, &'static str, [u8; 6])> {
    pc::snapshot().map(|s| (s.driver, s.product, s.mac))
}

/// Why the last connection failed, in words (for the flyout).
#[must_use]
pub fn last_error() -> Option<String> {
    pc::snapshot().and_then(|s| s.last_error).or_else(|| report().into_iter().next())
}

/// The network being joined right now.
#[must_use]
pub fn joining_ssid() -> Option<String> {
    if let Some(snap) = pc::snapshot() {
        return snap.joining;
    }
    if !joining() {
        return None;
    }
    JOIN.lock().as_ref().map(|(ssid, _)| ssid.clone())
}

/// Join with a password (empty — open network); `auto` — «Подключаться
/// автоматически». Without a password a saved one is used.
pub fn connect_with(ssid: &str, password: Option<&str>, auto: bool) -> Result<(), &'static str> {
    let saved = saved_password(ssid);
    let password = password.map(String::from).or(saved).unwrap_or_default();
    if pc::present() {
        return pc::connect(ssid, &password, auto);
    }
    connect(ssid, &password)
}

/// «Отключиться».
pub fn disconnect() {
    if pc::present() {
        pc::disconnect();
    } else {
        #[cfg(target_arch = "aarch64")]
        crate::arch::mtk_wlan::disconnect();
    }
}

/// Saved networks («Управление известными сетями»).
#[must_use]
pub fn known() -> Vec<Known> {
    saved_networks()
}

/// «Подключаться автоматически» for a saved network.
pub fn set_auto(ssid: &str, auto: bool) {
    let mut list = saved_networks();
    for known in list.iter_mut().filter(|k| k.ssid == ssid) {
        known.auto = auto;
    }
    store(&list);
    bump();
}

/// The Wi-Fi switch.
pub fn set_enabled(on: bool) {
    if on { enable() } else { disable() }
}

/// Is Wi-Fi switched on.
#[must_use]
pub fn enabled() -> bool {
    !matches!(state(), State::Absent | State::Off)
}

/// The shell command `wifi` (and programs through the same text).
#[must_use]
pub fn command(argument: &str) -> Vec<String> {
    let line = argument.trim();
    let (verb, tail) = line.split_once(' ').map_or((line, ""), |(v, t)| (v, t.trim()));
    let ok = |text: &str| alloc::vec![String::from(text)];
    match verb {
        "" | "status" => {
            if pc::present() {
                let mut out = pc::status_lines();
                out.push(String::from("  more     wifi log - the last lines of the driver"));
                out
            } else if let Some(card) = pc::pending_card() {
                pending_lines(&card)
            } else {
                let mut out = alloc::vec![alloc::format!("wifi: {}", state().note())];
                if cfg!(target_arch = "x86_64") {
                    out.push(String::from("  no Wi-Fi card this system knows; `pci` lists the devices"));
                }
                out
            }
        }
        // 13.12: what the driver said (a Live stick on Ventoy has no LOG.TXT).
        "log" => {
            let lines = pc::driver_lines();
            if lines.is_empty() { ok("wifi: the driver has said nothing yet") } else { lines }
        }
        "retry" => {
            if pc::retry_card() {
                ok("wifi: starting the adapter again; `wifi` shows how far it got")
            } else {
                ok("wifi: nothing to start again")
            }
        }
        // The bench (13.12): a card that does not run, as on the owner's
        // P52, for the scenario `wifi-pending` - QEMU has no Intel Wi-Fi.
        "bench-card" => {
            pc::note_card("iwlwifi", BENCH_CARD, pc::CardStage::Failed, "no ALIVE in 2 s (bench)");
            pc::note_line("iwlwifi", "bench: the card stays off");
            pc::set_retry(bench_retry);
            ok("wifi: bench card noted")
        }
        // The bench (23.12): the pace of a real card, `update-speed-wifi`.
        "air" => {
            hwsim::set_slow(true);
            ok("wifi: the virtual air has the pace of a real card")
        }
        "scan" => {
            rescan();
            ok("wifi: scanning")
        }
        "list" => {
            let mut out = Vec::new();
            for n in available() {
                out.push(alloc::format!(
                    "  {:<32} {} bars {} {:>4} dBm ch {:<3} {}{}{}",
                    n.ssid,
                    if n.secured { "lock" } else { "open" },
                    n.bars,
                    n.signal_dbm,
                    n.channel,
                    n.security,
                    if n.connected { " connected" } else { "" },
                    if n.known { " saved" } else { "" }
                ));
            }
            if out.is_empty() {
                out.push(String::from("  no networks yet; `wifi scan`"));
            }
            out
        }
        // `wifi connect <ssid> [password]`; an SSID with spaces in quotes.
        "connect" => {
            let (ssid, password) = split_quoted(tail);
            if ssid.is_empty() {
                return ok("usage: wifi connect <ssid> [password]");
            }
            match connect_with(&ssid, (!password.is_empty()).then_some(password.as_str()), true) {
                Ok(()) => alloc::vec![alloc::format!("wifi: joining '{ssid}'")],
                Err(err) => alloc::vec![alloc::format!("wifi: {err}")],
            }
        }
        "disconnect" => {
            disconnect();
            ok("wifi: disconnected")
        }
        "forget" => {
            let (ssid, _) = split_quoted(tail);
            forget(&ssid);
            ok("wifi: forgotten")
        }
        "auto" => {
            let Some((ssid, flag)) = tail.rsplit_once(' ') else { return ok("usage: wifi auto <ssid> on|off") };
            set_auto(ssid.trim().trim_matches('"'), flag == "on");
            ok("wifi: ok")
        }
        "on" | "off" => {
            set_enabled(verb == "on");
            ok("wifi: ok")
        }
        "country" if !tail.is_empty() => {
            pc::set_country(tail);
            ok("wifi: ok")
        }
        "known" => saved_networks().into_iter().map(|k| alloc::format!("  {} auto {}", k.ssid, u8::from(k.auto))).collect(),
        _ => ok("usage: wifi [status|scan|list|connect <ssid> [password]|disconnect|forget <ssid>|known|auto <ssid> on|off|on|off|country RU|00|log|retry]"),
    }
}

/// The bench's card of `wifi bench-card`.
const BENCH_CARD: &str = "Intel(R) Wireless-AC 9560 (bench)";

/// `wifi retry` of the bench's card: it «starts».
fn bench_retry() -> bool {
    crate::kprintln!("  wifi        : bench card: start again asked");
    pc::note_card("iwlwifi", BENCH_CARD, pc::CardStage::Starting, "");
    true
}

/// A card that does not run, in one line for the desktop (13.12).
#[must_use]
pub fn pending_words(card: &pc::Pending) -> String {
    if card.reason.is_empty() {
        alloc::format!("{}: {}", card.product, card.stage.words())
    } else {
        alloc::format!("{}: {} - {}", card.product, card.stage.words(), card.reason)
    }
}

/// `wifi` for a card that does not run: what, how far, why, the driver's
/// last lines - one photo of the screen is the report (13.12).
fn pending_lines(card: &pc::Pending) -> Vec<String> {
    let mut out = alloc::vec![alloc::format!("wifi: {} ({}) - {}", card.product, card.driver, card.stage.words())];
    if !card.reason.is_empty() {
        out.push(alloc::format!("  reason   {}", card.reason));
    }
    let seconds = crate::time::uptime_ms().saturating_sub(card.since_ms) / 1000;
    out.push(alloc::format!("  for      {seconds} s"));
    let lines = pc::driver_lines();
    if !lines.is_empty() {
        let shown = lines.len().min(14);
        out.push(alloc::format!("  driver   last {shown} of {} lines (all: wifi log)", lines.len()));
        for line in &lines[lines.len() - shown..] {
            out.push(alloc::format!("    {line}"));
        }
    }
    if matches!(card.stage, pc::CardStage::Failed) {
        out.push(String::from("  again    wifi retry"));
    }
    out
}

/// `"name with spaces" password` or `name password`.
fn split_quoted(line: &str) -> (String, String) {
    if let Some(rest) = line.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (String::from(&rest[..end]), String::from(rest[end + 1..].trim()));
        }
    }
    match line.split_once(' ') {
        Some((ssid, password)) => (String::from(ssid), String::from(password.trim())),
        None => (String::from(line), String::new()),
    }
}

/// Найденные сети: имя и канал.
#[must_use]
pub fn networks() -> Vec<(String, u8)> {
    if let Some(snap) = pc::snapshot() {
        return snap.networks.iter().map(|bss| (bss.name(), bss.channel.number)).collect();
    }
    // Одно имя — одна строка: у сети бывает несколько точек доступа
    // (MARK69 на аппарате — две), а человек выбирает сеть, а не точку.
    #[cfg(target_arch = "aarch64")]
    {
        let mut out: Vec<(String, u8)> = Vec::new();
        for net in crate::arch::mtk_wlan::networks() {
            if net.ssid.is_empty() || !out.iter().any(|(ssid, _)| *ssid == net.ssid) {
                out.push((net.ssid, net.channel));
            }
        }
        out
    }
    #[cfg(not(target_arch = "aarch64"))]
    Vec::new()
}

/// Сеть и пароль, к которым подключается задача `wifi-join`.
static JOIN: crate::sync::SpinLock<Option<(String, String)>> = crate::sync::SpinLock::new(None);
/// Идёт подключение.
static JOINING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Подключиться к сети по имени и паролю (пустой — открытая сеть):
/// отдельной задачей, отчёт — в [`report`], итог — [`connected`].
pub fn connect(ssid: &str, password: &str) -> Result<(), &'static str> {
    if pc::present() {
        return pc::connect(ssid, password, true);
    }
    if state() != State::Ready {
        return Err("Wi-Fi не включён");
    }
    if JOINING.swap(true, Ordering::Relaxed) {
        return Err("уже подключается");
    }
    *JOIN.lock() = Some((String::from(ssid), String::from(password)));
    if crate::sched::spawn_daemon("wifi-join", join_task).is_err() {
        JOINING.store(false, Ordering::Relaxed);
        return Err("не удалось запустить подключение");
    }
    Ok(())
}

/// Идёт ли подключение.
#[must_use]
pub fn joining() -> bool {
    if let Some(snap) = pc::snapshot() {
        return snap.joining.is_some();
    }
    JOINING.load(Ordering::Relaxed)
}

/// К какой сети подключены.
#[must_use]
pub fn connected() -> Option<String> {
    if let Some(snap) = pc::snapshot() {
        return snap.link.map(|l| String::from_utf8_lossy(&l.ssid).into_owned());
    }
    #[cfg(target_arch = "aarch64")]
    {
        crate::arch::mtk_wlan::connected()
    }
    #[cfg(not(target_arch = "aarch64"))]
    None
}

// ---------------------------------------------------------------------------
// Запомненные сети (04.11)
// ---------------------------------------------------------------------------
//
// Как у телефонов: сеть, к которой подключились, запоминается с паролем, и в
// следующий раз пароль не спрашивают, а после поиска подключаются сами.
// Файл `/etc/wifi.cfg`, строка на сеть: имя, табуляция, пароль (в имени Wi-Fi
// бывают и пробелы, и `=`), с 03.12 — ещё табуляция и `auto=0`, если
// «Подключаться автоматически» снято (строки без него — авто, как раньше).
// Права `0600` — читает только root. На телефоне `/etc` пока в RAM-диске:
// запомненное живёт до перезагрузки.

const SAVED: &str = "wifi.cfg";

/// Запомненные сети с флагом автоподключения.
#[must_use]
pub fn saved_networks() -> Vec<Known> {
    let text = crate::config::text(SAVED, 16 * 1024);
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let ssid = fields.next()?;
            let password = fields.next()?;
            let auto = !fields.any(|f| f == "auto=0");
            (!ssid.is_empty()).then(|| Known { ssid: String::from(ssid), password: String::from(password), auto })
        })
        .collect()
}

/// Запомненные сети: имя и пароль.
#[must_use]
pub fn saved() -> Vec<(String, String)> {
    saved_networks().into_iter().map(|k| (k.ssid, k.password)).collect()
}

/// Пароль запомненной сети.
#[must_use]
pub fn saved_password(ssid: &str) -> Option<String> {
    saved_networks().into_iter().find(|k| k.ssid == ssid).map(|k| k.password)
}

fn store(list: &[Known]) {
    let mut text = String::new();
    for known in list {
        text.push_str(&known.ssid);
        text.push('\t');
        text.push_str(&known.password);
        if !known.auto {
            text.push_str("\tauto=0");
        }
        text.push('\n');
    }
    if let Err(err) = crate::config::write_private(SAVED, &text) {
        crate::kprintln!("  wifi        : networks not saved: {err:?}");
    }
}

/// Запомнить сеть после удачного подключения.
pub fn remember(ssid: &str, password: &str, auto: bool) {
    let mut list = saved_networks();
    list.retain(|k| k.ssid != ssid);
    // Последняя удачная — первой: к ней и подключаться в первую очередь.
    list.insert(0, Known { ssid: String::from(ssid), password: String::from(password), auto });
    store(&list);
}

/// Забыть сеть («Забыть» в «Параметрах»); подключение к ней рвётся.
pub fn forget(ssid: &str) {
    let mut list = saved_networks();
    list.retain(|k| k.ssid != ssid);
    store(&list);
    if connected().as_deref() == Some(ssid) {
        disconnect();
    }
    crate::kprintln!("  wifi        : forgot '{ssid}'");
    bump();
}

/// Сведения о подключении — для «Параметров»: канал, защита, точка.
#[must_use]
pub fn link() -> Option<(u8, &'static str, [u8; 6])> {
    if let Some(snap) = pc::snapshot() {
        return snap.link.map(|l| (l.channel.number, l.security.text(), l.bssid));
    }
    #[cfg(target_arch = "aarch64")]
    {
        crate::arch::mtk_wlan::link()
    }
    #[cfg(not(target_arch = "aarch64"))]
    None
}

/// После поиска: не подключены — подключиться к запомненной сети, что видна.
fn auto_join() {
    if connected().is_some() || joining() {
        return;
    }
    let visible = networks();
    for known in saved_networks() {
        if known.auto && visible.iter().any(|(name, _)| *name == known.ssid) {
            crate::kprintln!("  wifi        : '{}' is saved, joining", known.ssid);
            let _ = connect(&known.ssid, &known.password);
            return;
        }
    }
}

fn join_task() {
    let Some((ssid, password)) = JOIN.lock().take() else {
        JOINING.store(false, Ordering::Relaxed);
        return;
    };
    #[cfg(target_arch = "aarch64")]
    {
        let result = crate::arch::mtk_wlan::connect(&ssid, &password);
        let lines = match result {
            Ok(lines) => {
                remember(&ssid, &password, true);
                lines
            }
            Err(err) => {
                crate::kprintln!("  wifi        : connect to '{ssid}' failed: {err}");
                let mut lines = alloc::vec![alloc::format!("Не подключиться к «{ssid}»: {}", human(err))];
                if let Some(status) = crate::arch::mtk_wlan::last_status() {
                    lines.push(alloc::format!("Код ответа роутера: {status}"));
                }
                lines
            }
        };
        *REPORT.lock() = lines;
    }
    #[cfg(not(target_arch = "aarch64"))]
    let _ = (ssid, password);
    JOINING.store(false, Ordering::Relaxed);
    bump();
}

/// Причина отказа драйвера — словами для человека (Роман 03.11: «при
/// включении Wi-Fi какие-то непонятные слова»).
#[must_use]
pub fn human(err: &str) -> &'static str {
    match err {
        "network not in the last scan" => "сети нет в последнем поиске — нажмите «Обновить»",
        "firmware did not grant the channel" => "модуль Wi-Fi не отдал канал",
        "no authentication answer" | "no association answer" => "роутер не ответил",
        "access point refused authentication" | "access point refused association" => "роутер отказал",
        "no EAPOL message 1 from the access point" => "роутер не начал обмен ключами",
        "no EAPOL message 3 — wrong password?" | "EAPOL message 3 MIC mismatch — wrong password" => "неверный пароль",
        "group cipher of this network is not supported" | "network offers no AES (CCMP) for the station" => {
            "у сети шифрование, которое мы пока не умеем"
        }
        "network has no WPA2 (RSN) element" => "у сети старый WPA — включите на роутере WPA2-PSK",
        "network wants WPA3 or 802.1X, not a password (PSK)" => "сети нужен WPA3 или корпоративный вход",
        _ => "ошибка драйвера Wi-Fi (подробности в журнале)",
    }
}

/// Счётчик перемен: стол перерисовывает шторку и «Параметры», когда он
/// сдвинулся (состояние, отчёт, подключение).
static GENERATION: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Текущее значение счётчика перемен.
#[must_use]
pub fn generation() -> u32 {
    GENERATION.load(Ordering::Relaxed)
}

/// Сдвинуть счётчик перемен.
pub fn bump() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Искать заново (кнопка «Обновить» в «Параметрах»).
pub fn rescan() {
    if pc::present() {
        pc::scan();
        return;
    }
    if state() != State::Ready {
        return;
    }
    set(State::Scanning);
    if crate::sched::spawn_daemon("wifi-scan", scan_task).is_err() {
        set(State::Ready);
    }
}

fn scan_task() {
    #[cfg(target_arch = "aarch64")]
    match crate::arch::mtk_wlan::scan() {
        Ok(lines) => crate::kprintln!("  wifi        : scan: {}", lines.first().map_or("", |l| l.as_str())),
        Err(err) => crate::kprintln!("  wifi        : scan failed: {err}"),
    }
    set(State::Ready);
    auto_join();
}

/// Текущее состояние.
#[must_use]
pub fn state() -> State {
    if let Some(snap) = pc::snapshot() {
        return if !snap.enabled {
            State::Off
        } else if snap.scanning && snap.link.is_none() {
            State::Scanning
        } else {
            State::Ready
        };
    }
    // A card on the bus that does not run (13.12): there is Wi-Fi hardware,
    // it is on its way or failed - not «no hardware».
    if let Some(card) = pc::pending_card() {
        return if card.stage.busy() { State::Starting } else { State::Failed };
    }
    State::from_code(STATE.load(Ordering::Relaxed))
}

fn set(state: State) {
    STATE.store(state.code(), Ordering::Relaxed);
    bump();
}

/// Объявить оборудование (драйвер платформы при загрузке).
pub fn declare_present() {
    if state() == State::Absent {
        set(State::Off);
    }
}

/// Что сказал драйвер при последнем включении — для «Параметров».
static REPORT: crate::sync::SpinLock<Vec<String>> = crate::sync::SpinLock::new(Vec::new());

/// Строки отчёта последнего включения (на ПК — почему не подключилось).
#[must_use]
pub fn report() -> Vec<String> {
    if let Some(snap) = pc::snapshot() {
        return snap.last_error.into_iter().collect();
    }
    if let Some(card) = pc::pending_card() {
        return alloc::vec![pending_words(&card)];
    }
    REPORT.lock().clone()
}

/// Включить: отдельной задачей — включение длится секунды, а стол ждать не
/// должен. Повторное нажатие во время включения ничего не делает.
pub fn enable() {
    if pc::present() {
        pc::set_enabled(true);
        return;
    }
    // A PC card that did not come up (13.12): «on» starts it again.
    if pc::pending_card().is_some() {
        if pc::retry_card() {
            crate::kprintln!("  wifi        : starting the adapter again");
        }
        bump();
        return;
    }
    if matches!(state(), State::Absent | State::Starting | State::Scanning | State::Ready) {
        return;
    }
    set(State::Starting);
    if let Err(err) = crate::sched::spawn_daemon("wifi-up", bring_up_task) {
        crate::kprintln!("  wifi        : cannot start: {err}");
        set(State::Failed);
    }
}

/// Выключить: связь рвётся, блок связи обесточивается. Во время включения
/// или поиска — не трогать: там работает своя задача.
pub fn disable() {
    if pc::present() {
        pc::set_enabled(false);
        return;
    }
    if pc::pending_card().is_some() {
        return;
    }
    if !matches!(state(), State::Ready | State::FirmwareUp | State::Failed) || joining() {
        return;
    }
    #[cfg(target_arch = "aarch64")]
    {
        crate::arch::mtk_wlan::disconnect();
        crate::arch::mtk_wlan::forget();
        crate::arch::mtk_consys::shut_down();
    }
    CONSYS_UP.store(false, Ordering::Relaxed);
    REPORT.lock().clear();
    crate::kprintln!("  wifi        : switched off");
    set(State::Off);
}

fn bring_up_task() {
    // Блок связи уже запущен (повторное нажатие после сбоя WLAN) — его
    // половину пути не повторять.
    // Блок уже запущен этим ядром (в том числе командами `oem consys` по
    // кабелю) — его не трогать: включение поверх работающего блока 03.11
    // остановило его процессор.
    #[cfg(target_arch = "aarch64")]
    let result = if state_was_up() || crate::arch::mtk_consys::is_up() {
        Ok(Vec::new())
    } else {
        crate::arch::mtk_consys::bring_up()
    };
    #[cfg(not(target_arch = "aarch64"))]
    let result: Result<Vec<String>, &'static str> = Err("no Wi-Fi hardware driver");
    match result {
        // Технические строки драйвера — только в журнал: в «Параметрах»
        // человеку нужен итог, а не регистры.
        Ok(_) => {
            crate::kprintln!("  wifi        : connectivity firmware up");
            CONSYS_UP.store(true, Ordering::Relaxed);
            set(State::FirmwareUp);
            REPORT.lock().clear();
            // Вторая половина: сторона WLAN и поиск сетей.
            #[cfg(target_arch = "aarch64")]
            match crate::arch::mtk_wlan::bring_up() {
                Ok(_) => {
                    set(State::Scanning);
                    scan_task();
                }
                Err(err) => {
                    crate::kprintln!("  wifi        : WLAN side failed: {err}");
                    *REPORT.lock() = alloc::vec![alloc::format!("Wi-Fi не запустился: {}", human(err))];
                    set(State::Failed);
                }
            }
        }
        Err(err) => {
            crate::kprintln!("  wifi        : bring-up failed: {err}");
            *REPORT.lock() = alloc::vec![alloc::format!("Модуль Wi-Fi не запустился: {}", human(err))];
            set(State::Failed);
        }
    }
}
