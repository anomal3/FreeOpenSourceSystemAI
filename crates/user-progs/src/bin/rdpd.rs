//! `rdpd` — служба удалённого рабочего стола (29.11.2026): к FossAi
//! подключаются стандартным клиентом RDP — `mstsc` Windows, FreeRDP,
//! Remmina, «Удалённый рабочий стол» Microsoft на телефоне и Mac.
//!
//! # Что здесь, а что в крейте
//!
//! Протокол целиком — в `crates/rdp` (TLS 1.3, CredSSP/NTLMv2, X.224, MCS,
//! GCC, лицензия, capability sets, fast-path), без ввода-вывода: он же
//! проверяется тестами на хосте и живым FreeRDP. Здесь — то, что делает его
//! службой этой системы: порт, ключ хоста, учётные записи, захват экрана
//! (`SYS_SCREENCAP`, слот `CAP_REMOTE_*`), ввод (`SYS_REMOTE`) и указатель.
//!
//! # Программа, а не ядро
//!
//! По той же причине, что `sshd`: служба разбирает байты, присланные кем
//! угодно из сети, и падать обязана сама, не унося систему. Ядро даёт ей
//! только кадры и очередь ввода — те же, что у записи экрана и мыши.
//!
//! # Кто входит
//!
//! Учётные записи из `/etc/passwd` (root — никогда, как у `sshd`); список
//! можно сузить строкой `users=` в `/etc/rdp.cfg` (Параметры → Удалённый
//! рабочий стол → «Кто может подключаться»). Живая система без учётных
//! записей не пускает никого.
//!
//! Проверка подлинности на уровне сети (NLA, CredSSP + NTLMv2 — то, что
//! `mstsc` требует по умолчанию) работает по NT-хешу пароля
//! (`MD4(UTF-16LE(пароль))`), а в `passwd` лежит другой отпечаток. Поэтому
//! хеши для NLA хранятся отдельно, в `/etc/rdp-ntlm` (права 0600, как SAM у
//! Windows), и появляются после первого входа паролем: пока хешей нет, служба
//! предлагает TLS без NLA и сверяет пароль из Client Info с `passwd`; после
//! удачного входа хеш записывается, и дальше клиент проходит NLA. Пароль,
//! делегированный через CredSSP, тоже сверяется с `passwd` — сменённый
//! пароль делает старый хеш негодным, и он стирается.
//!
//! # Экран
//!
//! Сеанс показывает основной монитор (multimon — в ROADMAP), 32 бита; кадр
//! берётся при изменении, сравнивается с прошлым тайлами 64×64, изменённые
//! уходят bitmap update в planar RLE. Локальный экран остаётся как есть
//! («тень», как у TeamViewer/VNC): у FossAi один стол, а не сеансы Windows, —
//! вместо блокировки человек за машиной видит уведомление «К компьютеру
//! подключились», а сеанс одновременно один.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use rdp::bitmap::Rect;
use rdp::cert::HostKey;
use rdp::pdu::Input;
use rdp::server::{Closed, Event, Host, Server};
use user_abi::{CAP_CURSOR_IMAGE, CAP_CURSOR_IN_FRAME, CAP_CURSOR_VISIBLE, CAP_INFO, CapCursor, CapInfo, CapSpec};
use user_progs::{
    ERR_AGAIN, accept, bind, close, close_socket, create, error, heap_size, listen, mmap, munmap, open, read,
    recv, remove, send, sleep_ms, stream, stream_state, time_now, uptime_ms, write,
};

const DEFAULT_PORT: u16 = 3389;
const CONFIG: &str = "/etc/rdp.cfg";
const NTLM_DB: &str = "/etc/rdp-ntlm";
const HOST_KEY_PATH: &str = "/etc/rdp_host_key";
const TILE: usize = 64;
/// Smallest pause between two frames (about 30 per second).
const FRAME_MS: u64 = 33;
/// A client that says nothing during the handshake is dropped.
const HANDSHAKE_TIMEOUT_MS: u64 = 30_000;

fn log(text: &str) {
    error("rdpd: ");
    error(text);
    error("\n");
}

/// Settings of `/etc/rdp.cfg` (written by Параметры).
#[derive(Clone, Copy)]
struct Config {
    enabled: bool,
    port: u16,
    nla: bool,
    /// `trace=1`: every PDU of the handshake into the log (hex head) — what a
    /// client sent before it stopped.
    trace: bool,
}

/// Read a small file into a stack buffer (no heap: the service sleeps with
/// the remote desktop off and should cost nothing then).
fn read_small<'a>(path: &str, buffer: &'a mut [u8]) -> Option<&'a [u8]> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut filled = 0;
    while filled < buffer.len() {
        let got = read(fd, &mut buffer[filled..]);
        if got <= 0 {
            break;
        }
        filled += got as usize;
    }
    close(fd);
    Some(&buffer[..filled])
}

fn read_config() -> Config {
    let mut buffer = [0u8; 2048];
    let mut config = Config { enabled: false, port: DEFAULT_PORT, nla: true, trace: false };
    let Some(text) = read_small(CONFIG, &mut buffer) else { return config };
    for line in text.split(|&b| b == b'\n') {
        let line = trim(line);
        if let Some(value) = line.strip_prefix(b"enabled=") {
            config.enabled = value == b"1" || value == b"yes" || value == b"on";
        } else if let Some(value) = line.strip_prefix(b"port=") {
            config.port = parse_u16(value).filter(|&p| p > 0).unwrap_or(DEFAULT_PORT);
        } else if let Some(value) = line.strip_prefix(b"nla=") {
            config.nla = value != b"0";
        } else if let Some(value) = line.strip_prefix(b"trace=") {
            config.trace = value == b"1" || value == b"yes" || value == b"on";
        }
    }
    config
}

fn trim(mut s: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = s {
        if first.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    while let [rest @ .., last] = s {
        if last.is_ascii_whitespace() {
            s = rest;
        } else {
            break;
        }
    }
    s
}

fn parse_u16(s: &[u8]) -> Option<u16> {
    core::str::from_utf8(s).ok()?.parse().ok()
}

/// Whole file into a vector.
fn read_file(path: &str, limit: usize) -> Option<Vec<u8>> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let got = read(fd, &mut chunk);
        if got <= 0 || out.len() > limit {
            break;
        }
        out.extend_from_slice(&chunk[..got as usize]);
    }
    close(fd);
    Some(out)
}

fn write_file(path: &str, data: &[u8]) -> bool {
    remove(path);
    let fd = create(path, 0o600);
    if fd < 0 {
        return false;
    }
    let ok = write(fd, data) == data.len() as i64;
    close(fd);
    ok
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

/// Users allowed by `users=` of the config (empty — everybody with an account).
fn allowed_users() -> Vec<String> {
    let mut buffer = [0u8; 2048];
    let Some(text) = read_small(CONFIG, &mut buffer) else { return Vec::new() };
    for line in text.split(|&b| b == b'\n') {
        if let Some(value) = trim(line).strip_prefix(b"users=") {
            return String::from_utf8_lossy(value).split(',').map(|u| String::from(u.trim())).filter(|u| !u.is_empty()).collect();
        }
    }
    Vec::new()
}

/// The `passwd` line of a user: `(salt, rounds, digest)`.
fn passwd_entry(user: &str) -> Option<(u64, u32, u64)> {
    let path = user_progs::config_path("passwd")?;
    let text = read_file(path.as_str(), 64 * 1024)?;
    let text = core::str::from_utf8(&text).ok()?;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 8 || !fields[0].eq_ignore_ascii_case(user) {
            continue;
        }
        if fields[1] == "0" {
            return None;
        }
        let rounds = fields[5].strip_prefix("fnv1a64-")?.parse::<u32>().ok()?;
        let salt = u64::from_str_radix(fields[6], 16).ok()?;
        let digest = u64::from_str_radix(fields[7], 16).ok()?;
        return Some((salt, rounds, digest));
    }
    None
}

/// The account name as written in `passwd` (the client may type any case).
fn passwd_name(user: &str) -> Option<String> {
    let path = user_progs::config_path("passwd")?;
    let text = read_file(path.as_str(), 64 * 1024)?;
    let text = core::str::from_utf8(&text).ok()?;
    text.lines().filter_map(|l| l.split(':').next()).find(|name| name.eq_ignore_ascii_case(user)).map(String::from)
}

fn may_connect(user: &str) -> bool {
    let allowed = allowed_users();
    allowed.is_empty() || allowed.iter().any(|u| u.eq_ignore_ascii_case(user))
}

/// The password check of the system (`kernel/src/user/session.rs`,
/// `installer/src/account.rs`): salt and iterated FNV-1a.
fn password_matches(user: &str, password: &str) -> bool {
    let Some((salt, rounds, digest)) = passwd_entry(user) else { return false };
    let mut state = salt;
    let hash = fnv1a(password.as_bytes());
    for round in 0..rounds {
        state = mix(state ^ hash);
        state = mix(state ^ u64::from(round));
    }
    state == digest
}

fn fnv1a(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in data {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

const fn mix(mut value: u64) -> u64 {
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

/// Lines `name:hex` of `/etc/rdp-ntlm`.
fn ntlm_entries() -> Vec<(String, [u8; 16])> {
    let Some(text) = read_file(NTLM_DB, 64 * 1024) else { return Vec::new() };
    let text = String::from_utf8_lossy(&text);
    text.lines()
        .filter_map(|line| {
            let (name, hex) = line.trim().split_once(':')?;
            let mut hash = [0u8; 16];
            if hex.len() != 32 {
                return None;
            }
            for (i, byte) in hash.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
            }
            Some((String::from(name), hash))
        })
        .collect()
}

fn store_ntlm(user: &str, hash: Option<[u8; 16]>) {
    let mut entries: Vec<(String, [u8; 16])> = ntlm_entries().into_iter().filter(|(name, _)| !name.eq_ignore_ascii_case(user)).collect();
    if let Some(hash) = hash {
        entries.push((String::from(user), hash));
    }
    let mut text = String::new();
    for (name, hash) in &entries {
        text.push_str(name);
        text.push(':');
        for b in hash {
            text.push_str(&format!("{b:02x}"));
        }
        text.push('\n');
    }
    if write_file(NTLM_DB, text.as_bytes()) {
        log(&format!("NT hash for NLA {} for '{user}' ({NTLM_DB})", if hash.is_some() { "saved" } else { "removed" }));
    }
}

struct Service {
    machine: String,
    nla: bool,
}

impl Host for Service {
    fn nt_hash(&mut self, user: &str, _domain: &str) -> Option<[u8; 16]> {
        if !may_connect(user) || passwd_entry(user).is_none() {
            return None;
        }
        ntlm_entries().into_iter().find(|(name, _)| name.eq_ignore_ascii_case(user)).map(|(_, hash)| hash)
    }
    fn check_password(&mut self, user: &str, password: &str) -> bool {
        may_connect(user) && password_matches(user, password)
    }
    fn nla_possible(&mut self) -> bool {
        self.nla && !ntlm_entries().is_empty()
    }
    fn random(&mut self, out: &mut [u8]) {
        if !user_progs::random(out) {
            // The kernel always answers; a constant here would be visible.
            for (i, b) in out.iter_mut().enumerate() {
                *b = (uptime_ms() as u8).wrapping_mul(31).wrapping_add(i as u8);
            }
        }
    }
    fn filetime(&mut self) -> u64 {
        (time_now() + 11_644_473_600) * 10_000_000
    }
    fn machine(&self) -> &str {
        &self.machine
    }
}

fn machine_name() -> String {
    let mut buffer = [0u8; 64];
    let name = read_small("/etc/hostname", &mut buffer).map(trim).unwrap_or(b"");
    let name = if name.is_empty() { "FOSSAI" } else { core::str::from_utf8(name).unwrap_or("FOSSAI") };
    name.to_uppercase()
}

fn host_key(machine: &str) -> Option<HostKey> {
    let mut secret = [0u8; 32];
    let fd = open(HOST_KEY_PATH);
    if fd >= 0 {
        let got = read(fd, &mut secret);
        close(fd);
        if got == 32 {
            return HostKey::from_secret(&secret, machine);
        }
        log("the host key file is not 32 bytes; refusing to touch it");
        return None;
    }
    for _ in 0..8 {
        if !user_progs::random(&mut secret) {
            return None;
        }
        if let Some(key) = HostKey::from_secret(&secret, machine) {
            if write_file(HOST_KEY_PATH, &secret) {
                log("new host key made and saved");
            } else {
                log("cannot save the host key; the certificate changes on the next start");
            }
            return Some(key);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Main loop
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    log("started; waiting for «Удалённый рабочий стол» to be turned on");
    let mut announced_off = true;
    let mut listener: Option<(i64, u16)> = None;
    let mut heap_ready = false;
    loop {
        let config = read_config();
        if !config.enabled {
            if let Some((socket, _)) = listener.take() {
                close_socket(socket);
                log("turned off; port closed");
            }
            if !announced_off {
                announced_off = true;
            }
            sleep_ms(1000);
            continue;
        }
        announced_off = false;
        if !heap_ready {
            // Two frames of the screen and the encoder: try big first, take
            // what the machine gives (before the first allocation).
            for mib in [96usize, 64, 48, 32] {
                let bytes = mib * 1024 * 1024;
                let base = mmap(bytes, 0);
                if base >= 0 {
                    munmap(base as usize, bytes);
                    heap_size(bytes);
                    break;
                }
            }
            heap_ready = true;
        }
        if listener.is_some_and(|(_, port)| port != config.port) {
            if let Some((socket, _)) = listener.take() {
                close_socket(socket);
            }
        }
        if listener.is_none() {
            let socket = stream();
            if socket < 0 || bind(socket, config.port) < 0 || listen(socket) < 0 {
                if socket >= 0 {
                    close_socket(socket);
                }
                log(&format!("cannot listen on port {}", config.port));
                sleep_ms(3000);
                continue;
            }
            log(&format!("listening on port {}", config.port));
            if let Some(key) = host_key(&machine_name()) {
                log(&format!("certificate CN={}, SHA-1 thumbprint {}", machine_name(), key.thumbprint()));
            }
            listener = Some((socket, config.port));
        }
        let Some((socket, _)) = listener else { continue };
        let client = accept(socket);
        if client == ERR_AGAIN {
            sleep_ms(50);
            continue;
        }
        if client < 0 {
            sleep_ms(200);
            continue;
        }
        log("client connected");
        serve(client, socket, config);
        close_socket(client);
        log("client gone");
    }
}

/// Send everything, waiting while the socket is full.
fn send_all(client: i64, data: &[u8]) -> bool {
    let mut sent = 0;
    let deadline = uptime_ms() + 20_000;
    while sent < data.len() {
        let wrote = send(client, &data[sent..]);
        if wrote == ERR_AGAIN {
            if uptime_ms() > deadline {
                return false;
            }
            sleep_ms(1);
            continue;
        }
        if wrote < 0 {
            return false;
        }
        sent += wrote as usize;
    }
    true
}

fn alive(client: i64) -> bool {
    stream_state(client).is_some_and(|state| state.reset == 0 && state.peer_closed == 0)
}

/// The primary monitor: `(x, y, w, h)` and whether pixels are RGB (red low).
fn primary_monitor() -> Option<(i32, i32, u32, u32, bool)> {
    let mut info = CapInfo::default();
    // SAFETY: `info` lives in our memory, the kernel writes one CapInfo.
    let r = unsafe { user_progs::screencap(CAP_INFO, core::ptr::from_mut(&mut info) as usize, 0) };
    if r < 0 || info.count == 0 {
        return None;
    }
    let [x, y, w, h] = info.outputs[0];
    Some((x, y, w as u32, h as u32, info.format == user_abi::PIXEL_RGB))
}

struct Pointer {
    serial: u32,
    visible: bool,
    in_frame: bool,
    image: Vec<u32>,
}

fn serve(client: i64, listener: i64, config: Config) {
    let machine = machine_name();
    let Some(key) = host_key(&machine) else {
        log("no host key, cannot serve");
        return;
    };
    let Some((mx, my, mw, mh, rgb)) = primary_monitor() else {
        log("no desktop to show yet");
        return;
    };
    let (w, h) = (mw as usize, mh as usize);
    let mut service = Service { machine, nla: config.nla };
    let mut server = Server::new(key, mw as u16, mh as u16);
    server.trace = config.trace;
    let started = uptime_ms();
    let mut buffer = alloc::vec![0u8; 64 * 1024];
    let mut frame: Vec<u32> = Vec::new();
    let mut previous: Vec<u32> = Vec::new();
    let mut capturing = false;
    let mut have_seq = 0u64;
    let mut full = true;
    let mut suppressed = false;
    let mut last_frame = 0u64;
    let mut buttons = 0usize;
    let mut wheel_rest = 0i32;
    let mut pressed: Vec<usize> = Vec::new();
    let mut inputs_logged = 0;
    let mut frames_sent = 0u64;
    let mut pointer = Pointer { serial: 0, visible: true, in_frame: false, image: alloc::vec![0u32; 96 * 96] };
    let mut sent_slots: Vec<u32> = Vec::new();
    let mut clipboard = rdp::cliprdr::Clipboard::default();
    let mut clip_on = false;
    let mut clip_seq = user_progs::clipboard_seq();
    let mut sound = rdp::rdpsnd::Sound::default();
    let mut sound_on = false;
    let mut sound_from = u64::MAX;
    let mut sound_buffer = alloc::vec![0u8; 4 * 4800];
    let mut sound_logged = false;

    loop {
        // Bytes from the client.
        let got = recv(client, &mut buffer);
        if got > 0 {
            server.feed(&buffer[..got as usize], &mut service);
        } else if (got < 0 && got != ERR_AGAIN) || !alive(client) {
            log("the client closed the connection");
            break;
        }
        if !server.is_active() && server.closed().is_none() && uptime_ms() - started > HANDSHAKE_TIMEOUT_MS {
            log(&format!("handshake took too long (stuck at {}; trace=1 in {CONFIG} logs every PDU)", server.stage()));
            break;
        }

        for event in server.take_events() {
            match event {
                Event::Log(line) => log(&line),
                Event::LoggedOn { user, password, nla, .. } => {
                    let name = passwd_name(&user).unwrap_or(user.clone());
                    if nla && !password_matches(&name, &password) {
                        // A hash kept from an old password: forget it.
                        log(&format!("'{name}' passed NLA with a password that is no longer the account's"));
                        store_ntlm(&name, None);
                        server.disconnect(0x0000_0009);
                        break;
                    }
                    if config.nla {
                        let hash = rdp::crypto::nt_hash(&password);
                        let known = ntlm_entries().iter().any(|(n, h)| n.eq_ignore_ascii_case(&name) && *h == hash);
                        if !known {
                            store_ntlm(&name, Some(hash));
                        }
                    }
                    log(&format!("'{name}' logged on ({})", if nla { "NLA" } else { "TLS, password" }));
                }
                Event::Active { width, height } => {
                    let spec = CapSpec { x: mx, y: my, w: mw, h: mh, flags: 0, fps: 30 };
                    // SAFETY: `spec` lives in our memory.
                    let r = unsafe { user_progs::screencap(user_abi::CAP_REMOTE_START, core::ptr::from_ref(&spec) as usize, 0) };
                    if r < 0 {
                        log(&format!("cannot capture the screen ({r}); another remote session?"));
                        server.disconnect(0x0000_0009);
                        continue;
                    }
                    capturing = true;
                    if frame.try_reserve_exact(w * h).is_err() || previous.try_reserve_exact(w * h).is_err() {
                        log("no memory for the frames");
                        server.disconnect(0x0000_0006);
                        continue;
                    }
                    frame.resize(w * h, 0);
                    previous.resize(w * h, 0);
                    full = true;
                    let note = format!("{} ({})", server.user(), server.client().client_name);
                    // SAFETY: the text lives in our memory.
                    unsafe { user_progs::screencap(user_abi::CAP_REMOTE_STATE, note.as_ptr() as usize, note.len()) };
                    log(&format!("session for '{}' from '{}', {width}x{height}", server.user(), server.client().client_name));
                    if server.client().channels.iter().any(|c| c == "cliprdr") {
                        for message in clipboard.start() {
                            server.send_channel("cliprdr", &message);
                        }
                        clip_on = true;
                    }
                    if server.client().channels.iter().any(|c| c == "rdpsnd") {
                        server.send_channel("rdpsnd", &sound.start());
                        sound_on = true;
                    }
                }
                Event::Input(input) => {
                    if inputs_logged < 40 {
                        inputs_logged += 1;
                        log(&format!("input {input:?}"));
                    }
                    apply_input(input, w, h, &mut buttons, &mut wheel_rest, &mut pressed);
                }
                Event::Refresh => full = true,
                Event::Suppress(on) => suppressed = on,
                Event::Channel { name, data } if name == "cliprdr" => match clipboard.on_message(&data) {
                    rdp::cliprdr::Action::Send(messages) => {
                        for message in messages {
                            server.send_channel("cliprdr", &message);
                        }
                    }
                    rdp::cliprdr::Action::RemoteText(text) => {
                        user_progs::clipboard_set(&text);
                        clip_seq = user_progs::clipboard_seq();
                        log(&format!("clipboard: {} char(s) from the client", text.chars().count()));
                    }
                    rdp::cliprdr::Action::WantLocalText => {
                        let text = user_progs::clipboard_get();
                        let reply = clipboard.text_response((!text.is_empty()).then_some(text.as_str()));
                        server.send_channel("cliprdr", &reply);
                        log(&format!("clipboard: {} char(s) to the client", text.chars().count()));
                    }
                    rdp::cliprdr::Action::Nothing => {}
                },
                Event::Channel { name, data } if name == "rdpsnd" => {
                    for reply in sound.on_message(&data, uptime_ms()) {
                        server.send_channel("rdpsnd", &reply);
                    }
                    if sound.ready() && !sound_logged {
                        sound_logged = true;
                        log("sound: the client plays PCM 48 kHz stereo");
                    }
                }
                Event::Channel { name, data } => {
                    if inputs_logged < 40 {
                        log(&format!("channel {name}: {} bytes (not served)", data.len()));
                    }
                }
            }
        }

        // Screen.
        if capturing && server.is_active() && !suppressed && uptime_ms() - last_frame >= FRAME_MS {
            last_frame = uptime_ms();
            // SAFETY: `frame` holds w*h points, the kernel writes at most that.
            let seq = unsafe { user_progs::screencap(user_abi::CAP_REMOTE_GRAB, frame.as_mut_ptr() as usize, have_seq as usize) };
            if seq > 0 && (seq as u64 != have_seq || full) {
                have_seq = seq as u64;
                if rgb {
                    for p in &mut frame {
                        let v = *p;
                        *p = ((v & 0xFF) << 16) | (v & 0xFF00) | ((v >> 16) & 0xFF);
                    }
                }
                let rects = changed_tiles(&frame, &previous, w, h, full);
                full = false;
                if !rects.is_empty() {
                    let bytes = server.send_bitmaps(&rects, &frame, w);
                    frames_sent += 1;
                    if frames_sent <= 3 || frames_sent % 300 == 0 {
                        log(&format!("frame {frames_sent}: {} tiles, {bytes} bytes", rects.len()));
                    }
                }
                core::mem::swap(&mut frame, &mut previous);
            }
            update_pointer(&mut server, &mut pointer, &mut sent_slots);
            // Sound of the system: 20 ms blocks with something in them.
            if sound_on && sound.ready() {
                let mut request = user_abi::SoundLoop { from: sound_from, ..user_abi::SoundLoop::default() };
                let got = user_progs::sound_loop_read(&mut request, &mut sound_buffer);
                if got > 0 {
                    let bytes = got as usize * 4;
                    sound_from = request.from + got as u64;
                    let pcm = &sound_buffer[..bytes];
                    if pcm.iter().any(|&b| b != 0) {
                        if let Some(messages) = sound.wave(uptime_ms(), pcm) {
                            for message in messages {
                                server.send_channel("rdpsnd", &message);
                            }
                        }
                    }
                }
            }
            // Text copied on FossAi: offer it to the client.
            let seq = user_progs::clipboard_seq();
            if clip_on && seq != clip_seq {
                clip_seq = seq;
                if !user_progs::clipboard_get().is_empty() {
                    server.send_channel("cliprdr", &clipboard.offer_text());
                }
            }
        }

        let out = server.take_outgoing();
        if !out.is_empty() && !send_all(client, &out) {
            log("cannot send to the client");
            break;
        }
        if let Some(closed) = server.closed() {
            match closed {
                Closed::ByClient => log("the client disconnected"),
                Closed::LogonFailed(why) => log(&format!("logon failed: {why}")),
                Closed::Protocol(why) => log(&format!("protocol: {why}")),
                Closed::ByServer => log("the session was ended by the service"),
            }
            // Let the last bytes (error info, disconnect) leave.
            sleep_ms(200);
            break;
        }

        // One session at a time: a second client is told no at once.
        let other = accept(listener);
        if other >= 0 {
            log("a second client while a session runs: refused");
            close_socket(other);
        }
        if got <= 0 {
            sleep_ms(4);
        }
    }

    // Release whatever the client held down.
    for key in pressed {
        user_progs::remote_input(user_abi::REMOTE_KEY, key | user_abi::REMOTE_KEY_RELEASED, 0);
    }
    if buttons != 0 {
        user_progs::remote_input(user_abi::REMOTE_POINTER, 0xFFFF_FFFF, 0);
    }
    if capturing {
        // SAFETY: no arguments to read.
        unsafe {
            user_progs::screencap(user_abi::CAP_REMOTE_STOP, 0, 0);
            user_progs::screencap(user_abi::CAP_REMOTE_STATE, 0, 0);
        }
    }
}

fn changed_tiles(frame: &[u32], previous: &[u32], w: usize, h: usize, full: bool) -> Vec<Rect> {
    let mut rects = Vec::new();
    for ty in (0..h).step_by(TILE) {
        for tx in (0..w).step_by(TILE) {
            let tw = TILE.min(w - tx);
            let th = TILE.min(h - ty);
            let changed = full || (ty..ty + th).any(|y| frame[y * w + tx..y * w + tx + tw] != previous[y * w + tx..y * w + tx + tw]);
            if changed {
                rects.push(Rect { x: tx as u16, y: ty as u16, w: tw as u16, h: th as u16 });
            }
        }
    }
    rects
}

fn apply_input(input: Input, w: usize, h: usize, buttons: &mut usize, wheel_rest: &mut i32, pressed: &mut Vec<usize>) {
    match input {
        Input::Key { code, extended, released } => {
            let key = usize::from(code) | if extended { user_abi::REMOTE_KEY_EXTENDED } else { 0 };
            if released {
                pressed.retain(|&k| k != key);
            } else if !pressed.contains(&key) {
                pressed.push(key);
            }
            user_progs::remote_input(user_abi::REMOTE_KEY, key | if released { user_abi::REMOTE_KEY_RELEASED } else { 0 }, 0);
        }
        Input::Unicode { code, released } => {
            user_progs::remote_input(user_abi::REMOTE_UNICODE, usize::from(code), usize::from(released));
        }
        Input::Mouse { flags, x, y } => {
            let mut wheel = 0;
            if flags & 0x0200 != 0 {
                // PTRFLAGS_WHEEL: 9-bit signed rotation, 120 per notch.
                let mut rotation = i32::from(flags & 0x00FF);
                if flags & 0x0100 != 0 {
                    rotation -= 256;
                }
                *wheel_rest += rotation;
                wheel = *wheel_rest / 120;
                *wheel_rest -= wheel * 120;
            } else if flags & 0x0400 == 0 {
                for (flag, bit) in [(0x1000u16, 1usize), (0x2000, 2), (0x4000, 4)] {
                    if flags & flag != 0 {
                        if flags & 0x8000 != 0 {
                            *buttons |= bit;
                        } else {
                            *buttons &= !bit;
                        }
                    }
                }
            }
            post_pointer(x, y, w, h, *buttons, wheel);
        }
        Input::MouseX { x, y, .. } => post_pointer(x, y, w, h, *buttons, 0),
        Input::Sync { toggles } => {
            user_progs::remote_input(user_abi::REMOTE_SYNC, toggles as usize, 0);
        }
    }
}

fn post_pointer(x: u16, y: u16, w: usize, h: usize, buttons: usize, wheel: i32) {
    let fx = (usize::from(x).min(w - 1) * 65535 / (w - 1).max(1)) as usize;
    let fy = (usize::from(y).min(h - 1) * 65535 / (h - 1).max(1)) as usize;
    let a2 = buttons | ((wheel as i16 as u16 as usize) << 16);
    for _ in 0..20 {
        if user_progs::remote_input(user_abi::REMOTE_POINTER, fx | (fy << 16), a2) != ERR_AGAIN {
            break;
        }
        sleep_ms(1);
    }
}

fn update_pointer(server: &mut Server, pointer: &mut Pointer, sent: &mut Vec<u32>) {
    let mut cursor = CapCursor {
        image: pointer.image.as_mut_ptr() as u64,
        image_len: (pointer.image.len() * 4) as u32,
        have_serial: pointer.serial,
        ..CapCursor::default()
    };
    // SAFETY: the picture buffer and the struct live in our memory.
    let r = unsafe { user_progs::screencap(user_abi::CAP_REMOTE_CURSOR, core::ptr::from_mut(&mut cursor) as usize, 0) };
    if r < 0 {
        return;
    }
    let visible = cursor.flags & CAP_CURSOR_VISIBLE != 0;
    let in_frame = cursor.flags & CAP_CURSOR_IN_FRAME != 0;
    if in_frame || !visible {
        // The pointer is in the frames already (software pointer) or hidden:
        // the client must not draw a second one.
        if pointer.visible || pointer.in_frame != in_frame {
            server.send_pointer_hidden();
            pointer.visible = false;
            pointer.in_frame = in_frame;
        }
        return;
    }
    let changed_picture = cursor.flags & CAP_CURSOR_IMAGE != 0 || cursor.serial != pointer.serial || !pointer.visible;
    if changed_picture && cursor.width > 0 && server.pointer_slots() > 0 {
        let slots = u32::from(server.pointer_slots());
        let slot = (cursor.serial % slots) as u16;
        if cursor.flags & CAP_CURSOR_IMAGE != 0 || !sent.contains(&cursor.serial) {
            let (cw, ch) = (cursor.width.min(96), cursor.height.min(96));
            let hx = cursor.hot_x.min(cw.saturating_sub(1));
            let hy = cursor.hot_y.min(ch.saturating_sub(1));
            server.send_pointer(slot, cw as u16, ch as u16, hx as u16, hy as u16, &pointer.image[..(cursor.width * cursor.height) as usize]);
            sent.retain(|&s| s % slots != u32::from(slot));
            sent.push(cursor.serial);
        } else {
            server.send_pointer_cached(slot);
        }
        pointer.serial = cursor.serial;
        pointer.visible = true;
        pointer.in_frame = false;
    }
}
