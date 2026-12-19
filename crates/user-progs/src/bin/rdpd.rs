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
//! 11.12: сеанс — размера клиента, как у Windows. Стол переезжает на
//! виртуальные мониторы размера окна `mstsc` (Client Core Data, при
//! нескольких мониторах клиента — Monitor Data: каждому свой виртуальный
//! монитор) — панель, окна и обои раскладываются под них
//! (`SYS_SCREENCAP CAP_REMOTE_SCREEN`); физические мониторы режима не
//! меняют и показывают «Удалённый сеанс». Окно `mstsc` растянули —
//! клиент шлёт новый размер по Display Control (`drdynvc`), служба отвечает
//! deactivation-reactivation с новым размером, стол перестраивается снова.
//! Сеанс кончился — мониторы возвращаются как были. `follow=0` в
//! `/etc/rdp.cfg` — по-старому: «тень» основного монитора его размера.
//! 12.12: `lock=1` (по умолчанию) — на время сеанса компьютер заблокирован
//! (это делает стол, `ui/compositor/remote.rs`); вошли на нём самом —
//! служба завершает сеанс с причиной «другой пользователь подключился»
//! (`CAP_REMOTE_TAKEN`, error info 5), как Windows.
//!
//! 32 бита; кадр берётся при изменении. 12.12: что изменилось, говорит сам
//! стол (`CAP_REMOTE_DAMAGE` — прямоугольники урона композитора); внутри них
//! тайлы 64×64 сверяются с прошлым кадром, изменённые уходят по графическому
//! конвейеру (MS-RDPEGFX, канал `Microsoft::Windows::RDS::Graphics`) кодеком
//! RemoteFX, клиенту без конвейера — bitmap update в planar RLE (как раньше).
//! Кадры конвейера клиент подтверждает; в полёте их не больше
//! [`MAX_IN_FLIGHT`] — медленная сеть пропускает кадры, а не копит задержку.
//! `codec=` в `/etc/rdp.cfg`: `progressive` (по умолчанию: RemoteFX
//! Progressive — его ждёт `mstsc` RDP 10; клиенту RDP 8.0 — RemoteFX),
//! `rfx` (RemoteFX, Wire To Surface 1 — FreeRDP), `planar` (конвейер без
//! потерь), `bitmap` (без конвейера). Тайлы с потерями, простоявшие
//! [`REFINE_MS`], досылаются ещё раз: planar (точно), если он мал (текст,
//! интерфейс), иначе RemoteFX со всеми полосами целиком. Раз в [`STATS_MS`] и в конце сеанса в
//! журнал идёт строка `rdpd: stats …` (кадры/с, КБ на кадр, Мбит/с, время
//! захвата, сравнения, кодирования, отправки, задержка подтверждения).
//!
//! Сеанс одновременно один; человек за машиной видит уведомление «К
//! компьютеру подключились».

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use rdp::bitmap::Rect;
use rdp::cert::HostKey;
use rdp::dynvc::Monitor;
use rdp::pdu::Input;
use rdp::server::{Closed, Event, Host, Server};
use user_abi::{CAP_CURSOR_IMAGE, CAP_CURSOR_IN_FRAME, CAP_CURSOR_VISIBLE, CAP_INFO, CapCursor, CapInfo, CapSpec, RemoteScreen};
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
/// 12.12: graphics pipeline frames the client has not acknowledged yet
/// before the next waits.
const MAX_IN_FLIGHT: u32 = 3;
/// An acknowledgement this late — the client is taken as not acknowledging.
const ACK_STALE_MS: u64 = 2_000;
/// How long the first frames wait for the graphics pipeline to open.
const GFX_WAIT_MS: u64 = 5_000;
/// 12.12: RemoteFX tiles that stayed still this long are sent again — planar
/// (exact) where small, else RemoteFX with every band whole: text is sharp
/// once the picture stops moving.
const REFINE_MS: u64 = 300;
/// 14.12: the whole frame is compared with what the client has this often
/// (when the damage list is in use): a cheap check that nothing the desktop
/// drew was missed; tiles it finds are logged (`audit:`).
const AUDIT_MS: u64 = 2_000;
/// Damage rectangles kept between frames before everything is compared.
const PENDING_MAX: usize = 64;
/// A `rdpd: stats` line this often during a session.
const STATS_MS: u64 = 5_000;
/// A client that says nothing during the handshake this long is dropped
/// (11.12: counted from its last bytes, not from the connection — a person
/// reading the certificate question in `mstsc` is not a stuck client).
const HANDSHAKE_TIMEOUT_MS: u64 = 60_000;
/// Limits of the session desktop (the kernel's as well, `compositor/remote.rs`).
const MIN_W: u32 = 640;
const MIN_H: u32 = 480;
const MAX_SIDE: u32 = 8192;
const MAX_POINTS: u64 = 3840 * 2160 * 2;
/// How long the desktop may take to move onto the session's screen.
const SCREEN_WAIT_MS: u64 = 8_000;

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
    /// 11.12: the session gets its own screen of the client's size
    /// (`follow=0` — the primary monitor is shown as it is).
    follow: bool,
    /// 12.12: `codec=progressive|rfx|planar|bitmap` — the graphics pipeline
    /// with RemoteFX Progressive (the default; RemoteFX for clients of RDP
    /// 8.0), RemoteFX, planar, or bitmap updates only.
    codec: Codec,
    /// 12.12: `damage=0` — compare whole frames as before 12.12 (for
    /// measurements), not only what the desktop says it drew.
    damage: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Codec {
    RemoteFx,
    Progressive,
    Planar,
    Bitmap,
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
    let mut config = Config { enabled: false, port: DEFAULT_PORT, nla: true, trace: false, follow: true, codec: Codec::Progressive, damage: true };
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
        } else if let Some(value) = line.strip_prefix(b"follow=") {
            config.follow = !(value == b"0" || value == b"no" || value == b"off");
        } else if let Some(value) = line.strip_prefix(b"damage=") {
            config.damage = !(value == b"0" || value == b"no" || value == b"off");
        } else if let Some(value) = line.strip_prefix(b"codec=") {
            config.codec = match value {
                b"planar" => Codec::Planar,
                b"rfx" | b"remotefx" => Codec::RemoteFx,
                b"bitmap" | b"off" | b"0" => Codec::Bitmap,
                _ => Codec::Progressive,
            };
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
            // 11.12: a session of the client's size (two 2560x1440 monitors
            // are 7.4 Mpx, two frames of them 59 MiB) — bigger first.
            for mib in [128usize, 96, 64, 48, 32] {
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

/// The desktop's monitors now ([`CAP_INFO`]).
fn screen_info() -> Option<CapInfo> {
    let mut info = CapInfo::default();
    // SAFETY: `info` lives in our memory, the kernel writes one CapInfo.
    let r = unsafe { user_progs::screencap(CAP_INFO, core::ptr::from_mut(&mut info) as usize, 0) };
    (r >= 0 && info.count > 0).then_some(info)
}

/// The primary monitor: `(x, y, w, h)` and whether pixels are RGB (red low).
/// 11.12: the desktop may be busy with another task this moment
/// (`ERR_AGAIN`) — asked again for two seconds before giving up; the first
/// connection used to end with «no desktop to show yet».
fn primary_monitor() -> Option<(i32, i32, u32, u32, bool)> {
    let until = uptime_ms() + 2_000;
    loop {
        if let Some(info) = screen_info() {
            let [x, y, w, h] = info.outputs[0];
            return Some((x, y, w as u32, h as u32, info.format == user_abi::PIXEL_RGB));
        }
        if uptime_ms() > until {
            return None;
        }
        sleep_ms(50);
    }
}

/// The session desktop the client asks in its Core Data (one monitor) or
/// Monitor Data (several), fitted to what the desktop takes: monitors in
/// session coordinates, primary first, and the size of all. Monitors that
/// do not fit leave the primary alone; a primary too big is made smaller.
fn client_layout(client: &rdp::pdu::ClientData) -> Option<(Vec<Monitor>, u16, u16)> {
    let monitors: Vec<Monitor> = if client.monitors.len() > 1 {
        client
            .monitors
            .iter()
            .map(|&(left, top, right, bottom, primary)| Monitor {
                left,
                top,
                width: (right - left + 1).max(0) as u32,
                height: (bottom - top + 1).max(0) as u32,
                primary,
            })
            .collect()
    } else {
        alloc::vec![Monitor { left: 0, top: 0, width: u32::from(client.width), height: u32::from(client.height), primary: true }]
    };
    fit_layout(&monitors)
}

/// See [`client_layout`]; also for the layouts of Display Control.
fn fit_layout(monitors: &[Monitor]) -> Option<(Vec<Monitor>, u16, u16)> {
    let (desk, w, h) = rdp::dynvc::desktop_of(monitors)?;
    // Two frames of the session in our heap, and some room for the rest.
    let budget = (user_progs::heap_capacity().saturating_sub(24 << 20) / 8) as u64;
    let max_points = MAX_POINTS.min(budget);
    let points: u64 = desk.iter().map(|m| u64::from(m.width) * u64::from(m.height)).sum();
    let fits = |m: &Monitor| (MIN_W..=MAX_SIDE).contains(&m.width) && (MIN_H..=MAX_SIDE).contains(&m.height);
    if desk.len() <= 8 && w <= MAX_SIDE && h <= MAX_SIDE && points <= max_points && desk.iter().all(fits) {
        return Some((desk, w as u16, h as u16));
    }
    // The primary alone, within the limits (its side ratio kept when it
    // has to shrink).
    let p = desk[0];
    let (mut pw, mut ph) = (p.width.clamp(MIN_W, MAX_SIDE), p.height.clamp(MIN_H, MAX_SIDE));
    while u64::from(pw) * u64::from(ph) > max_points && pw > MIN_W && ph > MIN_H {
        pw = (pw * 7 / 8).max(MIN_W);
        ph = (ph * 7 / 8).max(MIN_H);
    }
    pw &= !1;
    log(&format!("the client's {}x{} on {} monitor(s) is more than the desktop takes: {pw}x{ph}", w, h, desk.len()));
    Some((alloc::vec![Monitor { left: 0, top: 0, width: pw, height: ph, primary: true }], pw as u16, ph as u16))
}

/// Ask the desktop for the session's screen and wait until it is there.
fn apply_screen(layout: &[Monitor]) -> bool {
    let mut screen = RemoteScreen { count: layout.len().min(8) as u32, ..RemoteScreen::default() };
    for (slot, m) in screen.outputs.iter_mut().zip(layout) {
        *slot = [m.left, m.top, m.width as i32, m.height as i32];
    }
    // SAFETY: `screen` lives in our memory.
    let r = unsafe { user_progs::screencap(user_abi::CAP_REMOTE_SCREEN, core::ptr::from_ref(&screen) as usize, 0) };
    if r < 0 {
        log(&format!("the desktop refuses a session screen ({r})"));
        return false;
    }
    let until = uptime_ms() + SCREEN_WAIT_MS;
    loop {
        if let Some(info) = screen_info() {
            if info.count == screen.count && info.outputs[..layout.len()] == screen.outputs[..layout.len()] {
                return true;
            }
        }
        if uptime_ms() > until {
            log("the desktop did not move onto the session screen (see «desktop : remote session screen» in the log)");
            return false;
        }
        sleep_ms(50);
    }
}

/// The physical monitors back (nothing happens when the desktop is on them).
fn restore_screen() {
    let screen = RemoteScreen::default();
    // SAFETY: `screen` lives in our memory.
    unsafe { user_progs::screencap(user_abi::CAP_REMOTE_SCREEN, core::ptr::from_ref(&screen) as usize, 0) };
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
    let (mut w, mut h) = (mw as usize, mh as usize);
    let mut service = Service { machine, nla: config.nla };
    let mut server = Server::new(key, mw as u16, mh as u16);
    server.trace = config.trace;
    // 12.12: the graphics pipeline (RemoteFX) when the client has it.
    server.gfx_wanted = config.codec != Codec::Bitmap;
    server.gfx_codec = match config.codec {
        Codec::Planar => rdp::server::GfxCodec::Planar,
        Codec::Progressive => rdp::server::GfxCodec::Progressive,
        _ => rdp::server::GfxCodec::RemoteFx,
    };
    // 11.12: the session on its own screen of the client's size.
    let mut follow = config.follow;
    server.display_control = follow;
    let mut layout: Vec<Monitor> = Vec::new();
    let mut screen_on = false;
    let mut first_active = true;
    let started = uptime_ms();
    let mut last_bytes = started;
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
    // 12.12: when the desktop was last asked whether it was taken back.
    let mut taken_checked = 0u64;
    let mut stats = Stats::new();
    let mut active_at = 0u64;
    // 12.12: the desktop says what changed (an old kernel does not).
    let mut damage_ok = config.damage;
    // 12.12: tiles last sent lossy (RemoteFX), by tile index; when the last
    // change was.
    let mut lossy: Vec<bool> = Vec::new();
    let mut lossy_count = 0usize;
    let mut last_change_ms = 0u64;
    let mut refined_logged = false;
    // 14.12: damage asked for but not compared yet (`pending_all` — compare
    // every tile), and when the last whole-frame audit ran / what it found.
    let mut pending: Vec<Rect> = Vec::new();
    let mut pending_all = true;
    let mut audit_ms = 0u64;
    let mut audit_found = 0u64;

    loop {
        // Bytes from the client.
        let got = recv(client, &mut buffer);
        if got > 0 {
            last_bytes = uptime_ms();
            server.feed(&buffer[..got as usize], &mut service);
        } else if (got < 0 && got != ERR_AGAIN) || !alive(client) {
            log("the client closed the connection");
            break;
        }
        let stuck = uptime_ms() - last_bytes > HANDSHAKE_TIMEOUT_MS || (first_active && uptime_ms() - started > 3 * HANDSHAKE_TIMEOUT_MS);
        if !server.is_active() && server.closed().is_none() && stuck {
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
                Event::Connected => {
                    // `mstsc` of this very computer (it names itself as the
                    // machine does): its window is on the desktop it shows,
                    // a screen of its size would show itself — as it is.
                    if follow && server.client().client_name.eq_ignore_ascii_case(&service.machine) {
                        log("the client is this computer itself: the session shows the monitor as it is");
                        follow = false;
                        server.display_control = false;
                    }
                    if follow {
                        let asked = (server.client().width, server.client().height, server.client().monitors.len());
                        if let Some((monitors, sw, sh)) = client_layout(server.client()) {
                            server.set_size(sw, sh);
                            server.set_monitors(&monitors);
                            log(&format!(
                                "the client's desktop is {}x{} ({} monitor(s) in Monitor Data): session screen {sw}x{sh} on {} monitor(s)",
                                asked.0,
                                asked.1,
                                asked.2,
                                monitors.len()
                            ));
                            layout = monitors;
                        }
                    }
                }
                Event::DisplayLayout(monitors) => {
                    if !follow || !server.is_active() {
                        continue;
                    }
                    let Some((monitors, sw, sh)) = fit_layout(&monitors) else { continue };
                    if monitors == layout && (sw, sh) == server.size() {
                        log(&format!("Display Control: {sw}x{sh} is the size already"));
                        continue;
                    }
                    log(&format!("Display Control: the session screen becomes {sw}x{sh} on {} monitor(s)", monitors.len()));
                    server.set_monitors(&monitors);
                    layout = monitors;
                    server.resize(sw, sh);
                }
                Event::Active { width, height } => {
                    let note = format!("{} ({})", server.user(), server.client().client_name);
                    if first_active {
                        // SAFETY: the text lives in our memory.
                        unsafe { user_progs::screencap(user_abi::CAP_REMOTE_STATE, note.as_ptr() as usize, note.len()) };
                    }
                    // The session's own screen (11.12): the desktop moves
                    // onto it before the first frame; failing that, the
                    // primary monitor as it is.
                    if follow && !layout.is_empty() {
                        if apply_screen(&layout) {
                            screen_on = true;
                        } else {
                            follow = false;
                            if screen_on {
                                restore_screen();
                                screen_on = false;
                            }
                            if (width, height) != (mw as u16, mh as u16) {
                                log(&format!("the session falls back to the monitor itself, {mw}x{mh}"));
                                server.resize(mw as u16, mh as u16);
                                continue;
                            }
                        }
                    }
                    let spec = if follow && screen_on {
                        CapSpec { x: 0, y: 0, w: u32::from(width), h: u32::from(height), flags: 0, fps: 30 }
                    } else {
                        CapSpec { x: mx, y: my, w: mw, h: mh, flags: 0, fps: 30 }
                    };
                    if capturing {
                        // SAFETY: no arguments to read.
                        unsafe { user_progs::screencap(user_abi::CAP_REMOTE_STOP, 0, 0) };
                        capturing = false;
                    }
                    // SAFETY: `spec` lives in our memory.
                    let r = unsafe { user_progs::screencap(user_abi::CAP_REMOTE_START, core::ptr::from_ref(&spec) as usize, 0) };
                    if r < 0 {
                        log(&format!("cannot capture the screen ({r}); another remote session?"));
                        server.disconnect(0x0000_0009);
                        continue;
                    }
                    capturing = true;
                    active_at = uptime_ms();
                    (w, h) = (spec.w as usize, spec.h as usize);
                    frame.clear();
                    previous.clear();
                    if frame.try_reserve_exact(w * h).is_err() || previous.try_reserve_exact(w * h).is_err() {
                        log("no memory for the frames");
                        server.disconnect(0x0000_0006);
                        continue;
                    }
                    frame.resize(w * h, 0);
                    previous.resize(w * h, 0);
                    lossy.clear();
                    lossy.resize(w.div_ceil(TILE) * h.div_ceil(TILE), false);
                    lossy_count = 0;
                    full = true;
                    have_seq = 0;
                    pending.clear();
                    pending_all = true;
                    // A reactivation empties the client's pointer cache.
                    pointer = Pointer { serial: 0, visible: true, in_frame: false, image: core::mem::take(&mut pointer.image) };
                    sent_slots.clear();
                    if !first_active {
                        log(&format!("session screen now {width}x{height}"));
                        continue;
                    }
                    first_active = false;
                    log(&format!("session for '{}' from '{}', {width}x{height}", server.user(), server.client().client_name));
                    if !damage_ok {
                        log("damage=0: whole frames are compared (as before 12.12)");
                    }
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
                Event::FrameAck { frame_id } => stats.acked(frame_id),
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
            // 12.12: the graphics pipeline is being opened — the first frames
            // wait for it (a bitmap update now would be painted over); frames
            // the client has not shown yet — the next one waits (the changes
            // add up in the damage and go in one frame).
            let waiting = server.gfx_pending() && uptime_ms() - active_at < GFX_WAIT_MS;
            let busy = server.gfx_in_flight() >= MAX_IN_FLIGHT && uptime_ms() - stats.last_ack_or_send_ms < ACK_STALE_MS;
            if busy {
                stats.now.held += 1;
            }
            if !waiting && !busy {
                let t0 = now_us();
                // What the desktop drew since the last frame — asked before
                // the grab, so the frame has all of it.
                let mut damage = user_abi::RemoteDamage::default();
                if damage_ok {
                    // SAFETY: `damage` lives in our memory.
                    let r = unsafe { user_progs::screencap(user_abi::CAP_REMOTE_DAMAGE, core::ptr::from_mut(&mut damage) as usize, 0) };
                    if r < 0 {
                        damage_ok = false;
                        log(&format!("the desktop gives no damage ({r}): whole frames are compared"));
                    } else if damage.full != 0 {
                        pending_all = true;
                    } else {
                        for &[x, y, rw, rh] in &damage.rects[..(damage.count as usize).min(user_abi::REMOTE_DAMAGE_RECTS)] {
                            if rw > 0 && rh > 0 {
                                pending.push(Rect { x: x.max(0) as u16, y: y.max(0) as u16, w: rw as u16, h: rh as u16 });
                            }
                        }
                        if pending.len() > PENDING_MAX {
                            pending_all = true;
                        }
                    }
                }
                // 14.12: now and then every tile is compared, not only the
                // damaged ones (a safety net; what it finds is logged).
                let audit = damage_ok && !full && uptime_ms() - audit_ms >= AUDIT_MS;
                // A refresh wants the whole frame now, also when it did not change.
                let want = if full { 0 } else { have_seq };
                // SAFETY: `frame` holds w*h points, the kernel writes at most that.
                let seq = unsafe { user_progs::screencap(user_abi::CAP_REMOTE_GRAB, frame.as_mut_ptr() as usize, want as usize) };
                let t1 = now_us();
                // 14.12: damage also counts when the grab found no new frame:
                // the damage asked before the last grab may have come from a
                // desktop frame drawn between that question and the grab —
                // the grab already has its pixels, the damage arrives now
                // (`frame` keeps the last grab, so it can still be compared).
                let dirty = !pending.is_empty() || pending_all || audit;
                if seq > 0 && (seq as u64 != have_seq || full || (dirty && have_seq != 0)) {
                    let fresh = seq as u64 != have_seq || full;
                    have_seq = seq as u64;
                    if rgb && fresh {
                        for p in &mut frame {
                            let v = *p;
                            *p = ((v & 0xFF) << 16) | (v & 0xFF00) | ((v >> 16) & 0xFF);
                        }
                    }
                    if audit {
                        audit_ms = uptime_ms();
                    }
                    let areas: Option<&[Rect]> = (!full && damage_ok && !pending_all && !audit).then_some(pending.as_slice());
                    let rects = changed_tiles(&frame, &previous, w, h, full, areas);
                    if audit && !pending_all && !rects.is_empty() {
                        // Tiles that differ although no damage touched them.
                        let missed = changed_tiles(&frame, &previous, w, h, false, Some(&pending)).len();
                        let missed = rects.len().saturating_sub(missed);
                        if missed > 0 {
                            audit_found += missed as u64;
                            if audit_found <= 64 || audit_found % 1000 < missed as u64 {
                                log(&format!("audit: {missed} tile(s) changed without damage ({audit_found} so far)"));
                            }
                        }
                    }
                    pending.clear();
                    pending_all = false;
                    let t2 = now_us();
                    full = false;
                    if !rects.is_empty() {
                        let id = server.send_frame(&rects, &frame, w, ms_of_day());
                        let t3 = now_us();
                        let out = server.take_outgoing();
                        if !out.is_empty() && !send_all(client, &out) {
                            log("cannot send to the client");
                            break;
                        }
                        let t4 = now_us();
                        frames_sent += 1;
                        last_change_ms = uptime_ms();
                        let lossy_now = server.gfx_ready() && matches!(config.codec, Codec::RemoteFx | Codec::Progressive);
                        for r in &rects {
                            let i = usize::from(r.y) / TILE * w.div_ceil(TILE) + usize::from(r.x) / TILE;
                            if let Some(mark) = lossy.get_mut(i) {
                                if *mark != lossy_now {
                                    *mark = lossy_now;
                                    if lossy_now {
                                        lossy_count += 1;
                                    } else {
                                        lossy_count -= 1;
                                    }
                                }
                            }
                        }
                        stats.frame(rects.len(), out.len(), [t1 - t0, t2 - t1, t3 - t2, t4 - t3], id, t0);
                        if frames_sent <= 3 || frames_sent % 300 == 0 {
                            log(&format!("frame {frames_sent}: {} tiles, {} bytes ({})", rects.len(), out.len(), server.codec_name()));
                        }
                    }
                    // 14.12: `previous` is what the client has: only the tiles
                    // just sent go into it. It used to become the whole
                    // grabbed frame — then pixels the damage had not reported
                    // yet (drawn between the damage question and the grab)
                    // counted as sent, the next damage found them equal and
                    // the client kept stale tiles after windows moved.
                    for r in &rects {
                        let (x, rw) = (usize::from(r.x), usize::from(r.w));
                        for y in usize::from(r.y)..usize::from(r.y) + usize::from(r.h) {
                            previous[y * w + x..y * w + x + rw].copy_from_slice(&frame[y * w + x..y * w + x + rw]);
                        }
                    }
                }
            }
            // The picture stood still: RemoteFX tiles once more, lossless.
            let still = !waiting && !busy && uptime_ms() - last_change_ms >= REFINE_MS;
            if still && lossy_count > 0 && server.gfx_ready() && !previous.is_empty() {
                let columns = w.div_ceil(TILE);
                let rects: Vec<Rect> = lossy
                    .iter()
                    .enumerate()
                    .filter(|&(_, &m)| m)
                    .map(|(i, _)| {
                        let (tx, ty) = (i % columns * TILE, i / columns * TILE);
                        Rect { x: tx as u16, y: ty as u16, w: TILE.min(w - tx) as u16, h: TILE.min(h - ty) as u16 }
                    })
                    .collect();
                let t0 = now_us();
                let id = server.send_refine(&rects, &previous, w, ms_of_day());
                let t1 = now_us();
                let out = server.take_outgoing();
                if !out.is_empty() && !send_all(client, &out) {
                    log("cannot send to the client");
                    break;
                }
                stats.frame(rects.len(), out.len(), [0, 0, t1 - t0, now_us() - t1], id, t0);
                if !refined_logged {
                    refined_logged = true;
                    log(&format!("refine: {} still tile(s) sent again (planar or RemoteFX at full quality), {} bytes", rects.len(), out.len()));
                }
                lossy.iter_mut().for_each(|m| *m = false);
                lossy_count = 0;
            }
            if uptime_ms() - stats.since_ms >= STATS_MS {
                if stats.now.frames > 0 || stats.now.held > 0 {
                    log(&stats.line(false, server.codec_name()));
                }
                stats.next_interval();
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

        // 12.12: the person at the computer signed in on its lock screen
        // (`lock=1`): the session ends as on Windows — «another user
        // connected to the computer» (ERRINFO_DISCONNECTED_BY_OTHERCONNECTION).
        if capturing && server.is_active() && uptime_ms() - taken_checked >= 250 {
            taken_checked = uptime_ms();
            // SAFETY: no arguments to read.
            if unsafe { user_progs::screencap(user_abi::CAP_REMOTE_TAKEN, 0, 0) } == 1 {
                log("signed in at the computer: the session is taken over (another user connected)");
                server.disconnect(0x0000_0005);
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

    if stats.total.frames > 0 {
        log(&stats.line(true, server.codec_name()));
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
    if screen_on {
        // The physical monitors back, as they were (11.12).
        restore_screen();
        log("session screen closed, the desktop goes back to the monitors");
    }
}

/// Tiles of the frame that differ from the previous one: all when `full`;
/// with `areas` (the desktop's damage, 12.12) only tiles touching them are
/// looked at.
fn changed_tiles(frame: &[u32], previous: &[u32], w: usize, h: usize, full: bool, areas: Option<&[Rect]>) -> Vec<Rect> {
    let mut rects = Vec::new();
    let touched = |tx: usize, ty: usize| {
        areas.is_none_or(|areas| {
            areas.iter().any(|a| {
                let (ax, ay, aw, ah) = (usize::from(a.x), usize::from(a.y), usize::from(a.w), usize::from(a.h));
                aw > 0 && ah > 0 && ax < tx + TILE && tx < ax + aw && ay < ty + TILE && ty < ay + ah
            })
        })
    };
    for ty in (0..h).step_by(TILE) {
        for tx in (0..w).step_by(TILE) {
            let tw = TILE.min(w - tx);
            let th = TILE.min(h - ty);
            let changed = full || (touched(tx, ty) && (ty..ty + th).any(|y| frame[y * w + tx..y * w + tx + tw] != previous[y * w + tx..y * w + tx + tw]));
            if changed {
                rects.push(Rect { x: tx as u16, y: ty as u16, w: tw as u16, h: th as u16 });
            }
        }
    }
    rects
}

/// Последнее место указателя от клиента (x | y << 16) — для событий колеса.
static LAST_POINTER: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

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
        Input::Mouse { flags, mut x, mut y } => {
            let mut wheel = 0;
            // Колесо (PTRFLAGS_WHEEL / PTRFLAGS_HWHEEL) не несёт места: mstsc и
            // FreeRDP шлют в нём 0,0. Брать эти координаты — значит уводить
            // указатель в левый верхний угол при каждой прокрутке (14.12).
            if flags & (0x0200 | 0x0400) != 0 {
                let last = LAST_POINTER.load(core::sync::atomic::Ordering::Relaxed);
                x = last as u16;
                y = (last >> 16) as u16;
            } else {
                LAST_POINTER.store(u32::from(x) | (u32::from(y) << 16), core::sync::atomic::Ordering::Relaxed);
            }
            if flags & 0x0400 != 0 {
                // Горизонтальное колесо стол пока не принимает: не двигать и не жать.
                return;
            }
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
        Input::MouseX { x, y, .. } => {
            LAST_POINTER.store(u32::from(x) | (u32::from(y) << 16), core::sync::atomic::Ordering::Relaxed);
            post_pointer(x, y, w, h, *buttons, 0);
        }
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

/// Microseconds of the monotonic clock.
fn now_us() -> u64 {
    user_progs::clock(user_abi::CLOCK_MONOTONIC).map_or(uptime_ms() * 1000, |t| t.seconds * 1_000_000 + u64::from(t.nanos) / 1000)
}

/// Milliseconds since midnight (the Start Frame timestamp).
fn ms_of_day() -> u64 {
    (time_now() % 86_400) * 1000 + uptime_ms() % 1000
}

/// 12.12: what the screen costs, per interval and for the whole session.
#[derive(Clone, Copy, Default)]
struct Tally {
    frames: u64,
    bytes: u64,
    tiles: u64,
    /// Microseconds: grab (damage + copy), diff (tiles against the last
    /// frame), encode (codec and TLS), send (into the socket).
    us: [u64; 4],
    acks: u64,
    ack_us: u64,
    ack_max_us: u64,
    /// Frames that waited for acknowledgements.
    held: u64,
}

impl Tally {
    fn add(&mut self, other: &Self) {
        self.frames += other.frames;
        self.bytes += other.bytes;
        self.tiles += other.tiles;
        for (a, b) in self.us.iter_mut().zip(other.us) {
            *a += b;
        }
        self.acks += other.acks;
        self.ack_us += other.ack_us;
        self.ack_max_us = self.ack_max_us.max(other.ack_max_us);
        self.held += other.held;
    }
}

struct Stats {
    now: Tally,
    total: Tally,
    since_ms: u64,
    started_ms: u64,
    /// Frames of the pipeline sent: id and when their grab began (µs).
    sent: Vec<(u32, u64)>,
    last_ack_or_send_ms: u64,
}

impl Stats {
    fn new() -> Self {
        let now = uptime_ms();
        Self { now: Tally::default(), total: Tally::default(), since_ms: now, started_ms: now, sent: Vec::new(), last_ack_or_send_ms: now }
    }

    fn frame(&mut self, tiles: usize, bytes: usize, us: [u64; 4], id: Option<u32>, grab_us: u64) {
        self.now.frames += 1;
        self.now.tiles += tiles as u64;
        self.now.bytes += bytes as u64;
        for (a, b) in self.now.us.iter_mut().zip(us) {
            *a += b;
        }
        if let Some(id) = id {
            if self.sent.len() >= 64 {
                self.sent.remove(0);
            }
            self.sent.push((id, grab_us));
        }
        self.last_ack_or_send_ms = uptime_ms();
    }

    /// The client showed frame `id`: grab-to-acknowledgement time.
    fn acked(&mut self, id: u32) {
        self.last_ack_or_send_ms = uptime_ms();
        if let Some(at) = self.sent.iter().position(|&(sent, _)| sent == id) {
            let took = now_us().saturating_sub(self.sent[at].1);
            self.sent.drain(..=at);
            self.now.acks += 1;
            self.now.ack_us += took;
            self.now.ack_max_us = self.now.ack_max_us.max(took);
        }
    }

    fn next_interval(&mut self) {
        self.total.add(&self.now);
        self.now = Tally::default();
        self.since_ms = uptime_ms();
    }

    /// `rdpd: stats …` of the interval, or of the session (`total`).
    fn line(&mut self, total: bool, codec: &str) -> String {
        let (t, ms) = if total {
            self.next_interval();
            (self.total, uptime_ms().saturating_sub(self.started_ms))
        } else {
            (self.now, uptime_ms().saturating_sub(self.since_ms))
        };
        let secs = (ms.max(1)) as f64 / 1000.0;
        let frames = t.frames.max(1) as f64;
        let per = |us: u64| us as f64 / frames / 1000.0;
        let ack = if t.acks > 0 {
            format!("ack {:.1} ms avg, {:.1} ms max ({} acks)", t.ack_us as f64 / t.acks as f64 / 1000.0, t.ack_max_us as f64 / 1000.0, t.acks)
        } else {
            String::from("no acks")
        };
        format!(
            "stats {}{:.1} s: {} frames, {:.1} fps, {:.1} KB/frame, {:.2} Mbit/s, {:.1} tiles/frame; per frame grab {:.2} ms, diff {:.2} ms, encode {:.2} ms, send {:.2} ms; {ack}; held {}; codec {codec}",
            if total { "session " } else { "" },
            secs,
            t.frames,
            t.frames as f64 / secs,
            t.bytes as f64 / frames / 1024.0,
            t.bytes as f64 * 8.0 / secs / 1_000_000.0,
            t.tiles as f64 / frames,
            per(t.us[0]),
            per(t.us[1]),
            per(t.us[2]),
            per(t.us[3]),
            t.held,
        )
    }
}
