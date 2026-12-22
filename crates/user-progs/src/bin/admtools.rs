//! Инструменты «Администрирования» (23.12): «Сетевые инструменты»,
//! «Удалённый доступ», «Сетевой фильтр» и «Игры и Proton» — то, что в
//! «Администрировании» стояло с пометкой «запланировано».
//!
//! `admtools --page tools|remote|firewall|proton`. Окно одно на всё: сетевые
//! страницы переключаются вкладками сверху, «Игры и Proton» — своё окно без
//! вкладок. Ни одна настройка не живёт здесь второй раз: RDP и SSH правятся в
//! «Параметрах › Удалённый рабочий стол», порты и соединения процессов — в
//! Диспетчере задач («Сеть и порты»), установка Proton — в «Параметрах ›
//! Сетевые компоненты»; здесь — то, чего не было нигде:
//!
//! * **Сетевые инструменты** — проверка связи (`ping` ядра по одному запросу
//!   на виток, окно не замирает), имя → адрес (DNS), слушающие порты и
//!   соединения стека (команда ядра `tcp`). Трассировки маршрута нет: стек не
//!   разбирает ICMP «время жизни истекло» (ROADMAP).
//! * **Удалённый доступ** — состояние RDP- и SSH-сервера этой машины, клиент
//!   mstsc и закладки подключений (RDP → mstsc, SSH/SFTP → терминал с
//!   клиентом OpenSSH пакета nodejs): `~/.config/remote.cfg`.
//! * **Сетевой фильтр** — включён ли, профиль «Частная/Общественная», службы
//!   и правила входящих (`net::filter` ядра, команда `netfw`); изменение —
//!   после окна UAC.
//! * **Игры и Proton** — префиксы Wine/Proton в домашней папке (размер,
//!   DXVK, открыть, удалить — новый создастся из шаблона при следующем
//!   запуске), журналы DXVK последнего запуска (`~/.cache/fossai-proton/log`).
//!
//! Ноль в простое: окно — обычная программа, закрылась — ничего не осталось.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use mini_ui::draw;
use mini_ui::iconset::{self, Fi};
use mini_ui::kit::{self, Scroll, ScrollBar};
use mini_ui::paint::{self, Ctx, RowState, Tone, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Surface, theme};
use user_progs::app::{self, App, Spec};
use user_progs::{
    Args, Dirent, KIND_DIRECTORY, SysInfo, WIN_KEY_DELETE, WIN_KEY_DOWN, WIN_KEY_UP, close, kernel_command, monotonic_ms,
    open, open_write, println, read, readdir_raw, spawn, write,
};

const SPEC: Spec = Spec { name: "admtools", title: "Network tools", period_ms: 2_000 };

const ENTER: u32 = '\n' as u32;
const ESCAPE: u32 = 0x1B;
const BACKSPACE: u32 = 0x08;
const TAB: u32 = '\t' as u32;
const MAX_FIELD: usize = 64;
const ROW_H: u32 = 34;
const PAD: u32 = 24;

// ---------------------------------------------------------------------------
// Страницы, поля, действия
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Tools,
    Remote,
    Firewall,
    Proton,
}

impl Page {
    fn parse(word: &str) -> Self {
        match word {
            "remote" | "rdp" | "ssh" => Self::Remote,
            "firewall" | "netfw" => Self::Firewall,
            "proton" | "games" | "wine" => Self::Proton,
            _ => Self::Tools,
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Tools => "tools",
            Self::Remote => "remote",
            Self::Firewall => "firewall",
            Self::Proton => "proton",
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Tools => "Сетевые инструменты",
            Self::Remote => "Удалённый доступ",
            Self::Firewall => "Сетевой фильтр",
            Self::Proton => "Игры и Proton",
        }
    }

    const fn about(self) -> &'static str {
        match self {
            Self::Tools => "Проверка связи, имена DNS, слушающие порты и соединения",
            Self::Remote => "RDP и SSH этого компьютера, клиент mstsc и закладки подключений",
            Self::Firewall => "Какие входящие соединения пускать: профиль сети, службы и правила",
            Self::Proton => "Префиксы Wine/Proton, DXVK и журналы последнего запуска",
        }
    }

    /// Поля страницы по порядку обхода Tab.
    const fn fields(self) -> &'static [usize] {
        match self {
            Self::Tools => &[F_TARGET],
            Self::Remote => &[F_BM_NAME, F_BM_HOST, F_BM_USER],
            Self::Firewall => &[F_FW_PORT, F_FW_FROM, F_FW_NAME],
            Self::Proton => &[],
        }
    }
}

const NET_PAGES: [Page; 3] = [Page::Tools, Page::Remote, Page::Firewall];

const F_TARGET: usize = 0;
const F_BM_NAME: usize = 1;
const F_BM_HOST: usize = 2;
const F_BM_USER: usize = 3;
const F_FW_PORT: usize = 4;
const F_FW_FROM: usize = 5;
const F_FW_NAME: usize = 6;
const FIELDS: usize = 7;

const HINTS: [&str; FIELDS] = [
    "адрес или имя: 10.0.2.2, example.com",
    "имя закладки",
    "адрес[:порт]",
    "логин",
    "порт или диапазон: 8080, 6000-6010",
    "откуда: любой, lan или 10.0.2.0/24",
    "имя правила (необязательно)",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    Tab(Page),
    Focus(usize),
    Ping,
    Dns,
    OpenPorts,
    RemoteSettings,
    Mstsc,
    BmKind,
    BmAdd,
    BmSelect(usize),
    BmConnect,
    BmDelete,
    FwToggle,
    FwProfile,
    FwAllow,
    FwProto,
    FwAdd,
    FwSelect(usize),
    FwRuleToggle,
    FwRuleDelete,
    PxInstall,
    PxSelect(usize),
    PxOpen,
    PxDelete,
    PxLog(usize),
    EventLog,
}

// ---------------------------------------------------------------------------
// Мелочи: файлы, команды ядра
// ---------------------------------------------------------------------------

fn read_text(path: &str, limit: usize) -> Option<String> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut buffer = vec![0u8; 4096];
    while out.len() < limit {
        let got = read(fd, &mut buffer);
        if got <= 0 {
            break;
        }
        out.extend_from_slice(&buffer[..got as usize]);
    }
    close(fd);
    Some(String::from_utf8_lossy(&out).to_string())
}

fn write_text(path: &str, text: &str) -> bool {
    let fd = open_write(path, true, true);
    if fd < 0 {
        return false;
    }
    let ok = write(fd, text.as_bytes()) == text.len() as i64;
    close(fd);
    ok
}

fn key_of(text: &str, key: &str) -> Option<String> {
    text.lines().map(str::trim).find_map(|line| line.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')).map(|v| v.trim().to_string()))
}

fn exists(path: &str) -> bool {
    let mut info = user_abi::StatX::default();
    user_progs::statx(path, &mut info) >= 0
}

fn stat_of(path: &str) -> Option<user_abi::StatX> {
    let mut info = user_abi::StatX::default();
    (user_progs::statx(path, &mut info) >= 0).then_some(info)
}

/// Записи каталога: имя, каталог ли, размер, время изменения.
fn list_dir(path: &str) -> Vec<(String, bool, u64, u32)> {
    let fd = open(path);
    if fd < 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut entry = Dirent::default();
    while readdir_raw(fd, &mut entry) > 0 {
        let len = (entry.name_len as usize).min(entry.name.len());
        let name = String::from_utf8_lossy(&entry.name[..len]).to_string();
        if name != "." && name != ".." {
            out.push((name, entry.kind == KIND_DIRECTORY, entry.size, entry.mtime));
        }
    }
    close(fd);
    out
}

/// Команда ядра (`SYS_KERNEL_COMMAND`). Изменение, которое спрашивается окном
/// UAC, ждёт ответа человека до двух минут (как «Сетевые подключения»).
fn kernel(line: &str) -> Result<String, String> {
    let mut buffer = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let mut got = kernel_command(line, &mut buffer);
    let until = monotonic_ms() + 120_000;
    while got == user_abi::ERR_AGAIN && monotonic_ms() < until {
        user_progs::sleep_ms(100);
        got = kernel_command(line, &mut buffer);
    }
    if got < 0 {
        return Err(match got {
            user_abi::ERR_PERMISSION => String::from("Действие отменено: нужны права администратора"),
            user_abi::ERR_AGAIN => String::from("Подтверждение не получено"),
            code => format!("Команда не выполнена: код {code}"),
        });
    }
    let text = String::from_utf8_lossy(&buffer[..got as usize]).to_string();
    if let Some(why) = text.lines().find_map(|line| line.trim().strip_prefix("error ")) {
        return Err(String::from(why));
    }
    Ok(text)
}

fn start(line: &str) -> Result<(), String> {
    let id = spawn(line);
    if id < 0 {
        println(&format!("admtools: cannot start '{line}': {id}"));
        return Err(format!("Не удалось запустить {line}: код {id}"));
    }
    println(&format!("admtools: started '{line}' as {id}"));
    Ok(())
}

fn home() -> String {
    user_progs::filedlg::home_dir()
}

fn is_address(text: &str) -> bool {
    text.split('.').count() == 4 && text.split('.').all(|part| part.parse::<u8>().is_ok())
}

// ---------------------------------------------------------------------------
// Данные страниц
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Rdp,
    Ssh,
    Sftp,
}

impl Kind {
    const fn word(self) -> &'static str {
        match self {
            Self::Rdp => "rdp",
            Self::Ssh => "ssh",
            Self::Sftp => "sftp",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Rdp => "RDP",
            Self::Ssh => "SSH",
            Self::Sftp => "SFTP",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "rdp" => Self::Rdp,
            "ssh" => Self::Ssh,
            "sftp" => Self::Sftp,
            _ => return None,
        })
    }

    const fn next(self) -> Self {
        match self {
            Self::Rdp => Self::Ssh,
            Self::Ssh => Self::Sftp,
            Self::Sftp => Self::Rdp,
        }
    }
}

struct Bookmark {
    kind: Kind,
    name: String,
    host: String,
    user: String,
}

fn bookmarks_path() -> String {
    format!("{}/.config/remote.cfg", home())
}

fn load_bookmarks() -> Vec<Bookmark> {
    let text = read_text(&bookmarks_path(), 64 * 1024).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let kind = Kind::parse(parts.next()?)?;
            let name = parts.next()?.to_string();
            let host = parts.next()?.to_string();
            let user = parts.next().unwrap_or("").to_string();
            Some(Bookmark { kind, name, host, user })
        })
        .collect()
}

fn save_bookmarks(list: &[Bookmark]) -> bool {
    let _ = user_progs::mkdir(&format!("{}/.config", home()), 0o755);
    let mut text = String::from("# Закладки «Удалённого доступа»: вид, имя, адрес[:порт], логин (через Tab).\n");
    for bm in list {
        text.push_str(&format!("{}\t{}\t{}\t{}\n", bm.kind.word(), bm.name, bm.host, bm.user));
    }
    write_text(&bookmarks_path(), &text)
}

/// Слово адреса, логина или порта — без пробелов, кавычек и `;`.
fn plain(word: &str) -> bool {
    !word.is_empty() && word.len() <= 128 && word.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
}

/// Правило фильтра, как его показывает `netfw show`.
struct FwRule {
    number: usize,
    hits: u64,
    allow: bool,
    proto: String,
    ports: String,
    from: String,
    on: bool,
    name: String,
}

struct FwService {
    name: String,
    port: u16,
    enabled: bool,
}

#[derive(Default)]
struct Firewall {
    loaded: bool,
    on: bool,
    public: bool,
    dropped: u64,
    services: Vec<FwService>,
    rules: Vec<FwRule>,
}

fn parse_firewall(text: &str) -> Firewall {
    let mut fw = Firewall { loaded: true, ..Firewall::default() };
    for line in text.lines().map(str::trim) {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["netfw", state, "profile", profile, "dropped", n] => {
                fw.on = *state == "on";
                fw.public = *profile == "public";
                fw.dropped = n.parse().unwrap_or(0);
            }
            ["service", name, "tcp", port, state] => fw.services.push(FwService {
                name: (*name).to_string(),
                port: port.parse().unwrap_or(0),
                enabled: *state == "enabled",
            }),
            ["rule", n, "hits", hits, action, proto, ports, from, on, name @ ..] => fw.rules.push(FwRule {
                number: n.parse().unwrap_or(0),
                hits: hits.parse().unwrap_or(0),
                allow: *action == "allow",
                proto: (*proto).to_string(),
                ports: (*ports).to_string(),
                from: (*from).to_string(),
                on: *on == "on",
                name: name.join(" "),
            }),
            _ => {}
        }
    }
    fw
}

fn from_words(from: &str) -> String {
    match from {
        "any" => String::from("из любой сети"),
        "lan" => String::from("из своей сети"),
        other => format!("с {other}"),
    }
}

struct Prefix {
    path: String,
    /// Байты и файлы, пока считаются — `None`.
    size: Option<(u64, u64)>,
    dxvk: Option<bool>,
}

/// Подсчёт размера по кусочку на виток: префикс — тысячи файлов.
struct Walk {
    prefix: usize,
    stack: Vec<String>,
    bytes: u64,
    files: u64,
    seen: Vec<u64>,
}

const DXVK_DLL: &str = "/opt/proton/lib/wine/dxvk/x86_64-windows/dxgi.dll";

fn find_prefixes() -> Vec<Prefix> {
    let home = home();
    let mut paths: Vec<String> = Vec::new();
    for (name, dir, _, _) in list_dir(&home) {
        if dir && name.starts_with('.') && exists(&format!("{home}/{name}/system.reg")) {
            paths.push(format!("{home}/{name}"));
        }
    }
    for base in [format!("{home}/.local/share/wineprefixes"), format!("{home}/Games")] {
        for (name, dir, _, _) in list_dir(&base) {
            if dir && exists(&format!("{base}/{name}/system.reg")) {
                paths.push(format!("{base}/{name}"));
            }
        }
    }
    paths.sort();
    paths.dedup();
    let dxvk_size = stat_of(DXVK_DLL).map(|info| info.size);
    paths
        .into_iter()
        .map(|path| {
            let ours = stat_of(&format!("{path}/drive_c/windows/system32/dxgi.dll")).map(|info| info.size);
            let dxvk = match (ours, dxvk_size) {
                (Some(a), Some(b)) => Some(a == b && a > 0),
                (None, _) => Some(false),
                _ => None,
            };
            Prefix { path, size: None, dxvk }
        })
        .collect()
}

fn proton_installed() -> bool {
    stat_of("/opt/proton").is_some_and(|info| info.kind == KIND_DIRECTORY)
}

/// Журналы последнего запуска: путь, время, новее ли метки запуска.
fn proton_logs() -> Vec<(String, u32, bool)> {
    let cache = format!("{}/.cache/fossai-proton", home());
    let mark = stat_of(&format!("{cache}/run.mark")).map_or(0, |info| info.mtime);
    let dir = format!("{cache}/log");
    let mut logs: Vec<(String, u32, bool)> = list_dir(&dir)
        .into_iter()
        .filter(|(name, folder, _, _)| !folder && name.ends_with(".log"))
        .map(|(name, _, _, mtime)| (format!("{dir}/{name}"), mtime, mark > 0 && i64::from(mtime) >= mark))
        .collect();
    logs.sort_by(|a, b| b.1.cmp(&a.1));
    logs.truncate(12);
    logs
}

fn size_text(bytes: u64) -> String {
    kit::size_text(bytes)
}

// ---------------------------------------------------------------------------
// Окно
// ---------------------------------------------------------------------------

struct Tools {
    page: Page,
    /// Вкладки сетевых страниц (у «Игр и Proton» их нет).
    tabs: bool,
    fields: [String; FIELDS],
    focus: Option<usize>,
    note: Option<(String, bool)>,
    scroll: Scroll,
    hits: RefCell<Vec<(Rect, Act)>>,
    hover: Cell<(i32, i32)>,
    content_h: Cell<u32>,
    body: Cell<Rect>,
    // «Сетевые инструменты».
    results: Vec<(String, Tone)>,
    pings: Vec<(String, u16)>,
    connections: Vec<String>,
    // «Удалённый доступ».
    kind: Kind,
    bookmarks: Vec<Bookmark>,
    bm_selected: usize,
    rdp: (bool, u16),
    ssh: (bool, u16),
    // «Сетевой фильтр».
    fw: Firewall,
    fw_allow: bool,
    fw_proto: usize,
    fw_selected: usize,
    // «Игры и Proton».
    prefixes: Vec<Prefix>,
    px_selected: usize,
    walk: Option<Walk>,
    logs: Vec<(String, u32, bool)>,
    confirm_delete: Option<String>,
    deleting: Option<String>,
    proton: bool,
}

const PROTOS: [&str; 3] = ["tcp", "udp", "any"];

impl Tools {
    fn new(page: Page, tabs: bool) -> Self {
        let mut fields: [String; FIELDS] = Default::default();
        fields[F_FW_FROM] = String::from("any");
        let mut tools = Self {
            page,
            tabs,
            fields,
            focus: page.fields().first().copied(),
            note: None,
            scroll: Scroll::new(),
            hits: RefCell::new(Vec::new()),
            hover: Cell::new((-1, -1)),
            content_h: Cell::new(0),
            body: Cell::new(Rect::new(0, 0, 0, 0)),
            results: Vec::new(),
            pings: Vec::new(),
            connections: Vec::new(),
            kind: Kind::Rdp,
            bookmarks: Vec::new(),
            bm_selected: 0,
            rdp: (false, 3389),
            ssh: (true, 22),
            fw: Firewall::default(),
            fw_allow: false,
            fw_proto: 0,
            fw_selected: 0,
            prefixes: Vec::new(),
            px_selected: 0,
            walk: None,
            logs: Vec::new(),
            confirm_delete: None,
            deleting: None,
            proton: false,
        };
        tools.enter(page);
        tools
    }

    /// Перейти на страницу и перечитать её данные.
    fn enter(&mut self, page: Page) {
        self.page = page;
        self.focus = page.fields().first().copied();
        self.scroll.reset();
        self.confirm_delete = None;
        self.reload();
        let summary = match page {
            Page::Tools => format!("{} connection(s)", self.connections.len()),
            Page::Remote => format!(
                "rdp {} port {}, ssh {} port {}, {} bookmark(s)",
                if self.rdp.0 { "on" } else { "off" },
                self.rdp.1,
                if self.ssh.0 { "on" } else { "off" },
                self.ssh.1,
                self.bookmarks.len()
            ),
            Page::Firewall => format!(
                "filter {}, profile {}, {} service(s), {} rule(s)",
                if self.fw.on { "on" } else { "off" },
                if self.fw.public { "public" } else { "private" },
                self.fw.services.len(),
                self.fw.rules.len()
            ),
            Page::Proton => format!(
                "proton {}, {} prefix(es), {} log(s)",
                if self.proton { "installed" } else { "not installed" },
                self.prefixes.len(),
                self.logs.len()
            ),
        };
        println(&format!("admtools: page {}: {summary}", page.key()));
    }

    fn reload(&mut self) {
        match self.page {
            Page::Tools => self.reload_connections(),
            Page::Remote => {
                let rdp = read_text("/etc/rdp.cfg", 4096).unwrap_or_default();
                self.rdp = (
                    key_of(&rdp, "enabled").is_some_and(|v| matches!(v.as_str(), "1" | "yes" | "on")),
                    key_of(&rdp, "port").and_then(|v| v.parse().ok()).unwrap_or(3389),
                );
                let ssh = read_text("/etc/sshd.cfg", 4096).unwrap_or_default();
                self.ssh = (
                    !key_of(&ssh, "enabled").is_some_and(|v| matches!(v.as_str(), "0" | "no" | "off")),
                    key_of(&ssh, "port").and_then(|v| v.parse().ok()).unwrap_or(22),
                );
                self.bookmarks = load_bookmarks();
                self.bm_selected = self.bm_selected.min(self.bookmarks.len().saturating_sub(1));
                self.reload_connections();
            }
            Page::Firewall => {
                match kernel("netfw show") {
                    Ok(text) => self.fw = parse_firewall(&text),
                    Err(why) => self.note = Some((format!("Правила не прочитаны: {why}"), false)),
                }
                self.fw_selected = self.fw_selected.min(self.fw.rules.len().saturating_sub(1));
            }
            Page::Proton => {
                self.proton = proton_installed();
                self.prefixes = find_prefixes();
                self.px_selected = self.px_selected.min(self.prefixes.len().saturating_sub(1));
                self.logs = proton_logs();
                self.walk = None;
                self.next_walk();
            }
        }
    }

    fn reload_connections(&mut self) {
        self.connections = match kernel("tcp") {
            Ok(text) => text.lines().map(str::trim).filter(|line| !line.is_empty()).map(String::from).collect(),
            Err(why) => vec![format!("таблица не прочитана: {why}")],
        };
    }

    /// Слушает ли кто-то порт (по таблице `tcp`).
    fn listening(&self, port: u16) -> bool {
        let needle = format!("port {port}");
        self.connections.iter().any(|line| line.contains("listen") && line.ends_with(&needle))
    }

    fn say(&mut self, text: String, ok: bool) {
        println(&format!("admtools: {} {text}", if ok { "ok" } else { "error" }));
        self.note = Some((text, ok));
    }

    // --- «Сетевые инструменты» --------------------------------------------

    fn target(&self) -> Option<String> {
        let target = self.fields[F_TARGET].trim().to_string();
        (!target.is_empty() && plain(&target)).then_some(target)
    }

    fn dns(&mut self) -> Option<String> {
        let Some(target) = self.target() else {
            self.say(String::from("Введите адрес или имя: буквы, цифры, точки и дефисы"), false);
            return None;
        };
        if is_address(&target) {
            return Some(target);
        }
        match kernel(&format!("resolve {target}")) {
            Ok(text) => {
                let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("").to_string();
                println(&format!("admtools: dns {line}"));
                match line.rsplit_once(" is ") {
                    Some((_, address)) if is_address(address.trim()) => {
                        let address = address.trim().to_string();
                        self.results.push((format!("{target} → {address} (DNS)"), Tone::Ok));
                        Some(address)
                    }
                    _ => {
                        self.results.push((format!("{target}: имя не найдено ({line})"), Tone::Bad));
                        None
                    }
                }
            }
            Err(why) => {
                self.results.push((format!("{target}: {why}"), Tone::Bad));
                None
            }
        }
    }

    fn ping(&mut self) {
        let Some(address) = self.dns() else { return };
        self.results.push((format!("Проверка связи с {address}: 4 запроса"), Tone::Muted));
        self.pings = (1..=4).map(|n| (address.clone(), n)).collect();
        println(&format!("admtools: ping {address}"));
    }

    fn ping_one(&mut self) {
        if self.pings.is_empty() {
            return;
        }
        let (address, n) = self.pings.remove(0);
        let line = match kernel(&format!("ping {address} 1")) {
            Ok(text) => {
                let reply = text.lines().map(str::trim).find(|line| line.starts_with("reply from") || line.starts_with("no reply"));
                match reply {
                    Some(reply) if reply.starts_with("reply from") => {
                        let ms = reply.rsplit(", ").next().unwrap_or("");
                        (format!("Ответ от {address}: запрос {n}, {ms}"), Tone::Ok)
                    }
                    Some(reply) => (format!("Нет ответа от {address}: запрос {n} ({})", reply.split(": ").nth(1).unwrap_or("")), Tone::Bad),
                    None => (format!("{address}: {}", text.trim()), Tone::Bad),
                }
            }
            Err(why) => (format!("{address}: {why}"), Tone::Bad),
        };
        println(&format!("admtools: {}", line.0));
        self.results.push(line);
        if self.pings.is_empty() {
            let answered = self.results.iter().rev().take(4).filter(|(text, tone)| *tone == Tone::Ok && text.starts_with("Ответ")).count();
            println(&format!("admtools: ping done, {answered} of 4 answered"));
            self.results.push((format!("Ответили {answered} из 4"), if answered > 0 { Tone::Ok } else { Tone::Bad }));
        }
        let excess = self.results.len().saturating_sub(40);
        self.results.drain(..excess);
    }

    // --- «Удалённый доступ» -----------------------------------------------

    fn add_bookmark(&mut self) {
        let host = self.fields[F_BM_HOST].trim().to_string();
        let user = self.fields[F_BM_USER].trim().to_string();
        let mut name = self.fields[F_BM_NAME].trim().chars().filter(|ch| *ch != '\t').collect::<String>();
        let (addr, port) = host.split_once(':').map_or((host.as_str(), None), |(a, p)| (a, Some(p)));
        if !plain(addr) || port.is_some_and(|p| p.parse::<u16>().map_or(true, |p| p == 0)) {
            self.say(String::from("Адрес: имя или IP и, если нужно, :порт"), false);
            return;
        }
        if !user.is_empty() && !plain(&user) {
            self.say(String::from("Логин: буквы, цифры, точка, дефис, подчёркивание"), false);
            return;
        }
        if name.is_empty() {
            name = host.clone();
        }
        self.bookmarks.push(Bookmark { kind: self.kind, name: name.clone(), host, user });
        if save_bookmarks(&self.bookmarks) {
            self.bm_selected = self.bookmarks.len() - 1;
            for field in [F_BM_NAME, F_BM_HOST, F_BM_USER] {
                self.fields[field].clear();
            }
            self.say(format!("Закладка «{name}» ({}) добавлена", self.kind.label()), true);
        } else {
            self.bookmarks.pop();
            self.say(format!("Не удалось сохранить {}", bookmarks_path()), false);
        }
    }

    fn connect(&mut self) {
        let Some(bm) = self.bookmarks.get(self.bm_selected) else {
            self.say(String::from("Закладок нет: добавьте внизу"), false);
            return;
        };
        let (addr, port) = bm.host.split_once(':').map_or((bm.host.as_str(), None), |(a, p)| (a, Some(p)));
        let who = if bm.user.is_empty() { addr.to_string() } else { format!("{}@{addr}", bm.user) };
        let name = bm.name.clone();
        let result = match bm.kind {
            Kind::Rdp => {
                let mut line = format!("/bin/mstsc /v:{}", bm.host);
                if !bm.user.is_empty() {
                    line.push_str(&format!(" /u:{}", bm.user));
                }
                start(&line).map(|()| format!("«{name}»: mstsc подключается к {}", bm.host))
            }
            Kind::Ssh | Kind::Sftp => {
                let flag = if bm.kind == Kind::Ssh { "-p" } else { "-P" };
                let line = match port {
                    Some(port) => format!("ui open {} {flag} {port} {who}", bm.kind.word()),
                    None => format!("ui open {} {who}", bm.kind.word()),
                };
                println(&format!("admtools: connect '{line}'"));
                kernel(&line).map(|_| format!("«{name}»: {} {who} — в терминале", bm.kind.word()))
            }
        };
        match result {
            Ok(text) => self.say(text, true),
            Err(why) => self.say(format!("«{name}»: {why}"), false),
        }
    }

    fn delete_bookmark(&mut self) {
        if self.bm_selected >= self.bookmarks.len() {
            return;
        }
        let bm = self.bookmarks.remove(self.bm_selected);
        save_bookmarks(&self.bookmarks);
        self.bm_selected = self.bm_selected.min(self.bookmarks.len().saturating_sub(1));
        self.say(format!("Закладка «{}» удалена", bm.name), true);
    }

    // --- «Сетевой фильтр» -------------------------------------------------

    fn netfw(&mut self, args: &str) {
        let line = format!("netfw {args}");
        println(&format!("admtools: asks '{line}'"));
        match kernel(&line) {
            Ok(text) => {
                let done = text.lines().map(str::trim).find_map(|line| line.strip_prefix("netfw: ")).map_or_else(|| String::from("готово"), done_words);
                self.fw = parse_firewall(&text);
                self.fw_selected = self.fw_selected.min(self.fw.rules.len().saturating_sub(1));
                self.say(format!("Сетевой фильтр: {done}"), true);
            }
            Err(why) => self.say(format!("Сетевой фильтр: {why}"), false),
        }
    }

    fn add_rule(&mut self) {
        let port = self.fields[F_FW_PORT].trim().to_string();
        let from = match self.fields[F_FW_FROM].trim() {
            "" | "любой" | "любая" | "any" => String::from("any"),
            "своя" | "lan" => String::from("lan"),
            other => other.to_string(),
        };
        let name: String = self.fields[F_FW_NAME].chars().filter(|ch| !ch.is_control()).collect();
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            self.say(String::from("Порт: число 1-65535 или диапазон 6000-6010"), false);
            return;
        }
        if !from.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'/') {
            self.say(String::from("Откуда: любой, lan или адрес 10.0.2.2 / сеть 10.0.2.0/24"), false);
            return;
        }
        let args = format!("add {} {} {port} {from} on {}", if self.fw_allow { "allow" } else { "deny" }, PROTOS[self.fw_proto], name.trim());
        self.netfw(args.trim_end());
        if self.note.as_ref().is_some_and(|(_, ok)| *ok) {
            self.fields[F_FW_PORT].clear();
            self.fields[F_FW_NAME].clear();
            self.fw_selected = self.fw.rules.len().saturating_sub(1);
        }
    }

    // --- «Игры и Proton» --------------------------------------------------

    fn next_walk(&mut self) {
        if self.walk.is_some() {
            return;
        }
        if let Some(index) = self.prefixes.iter().position(|p| p.size.is_none()) {
            self.walk = Some(Walk { prefix: index, stack: vec![self.prefixes[index].path.clone()], bytes: 0, files: 0, seen: Vec::new() });
        }
    }

    /// Кусочек подсчёта размера. `true` — префикс досчитан.
    fn walk_step(&mut self) -> bool {
        let Some(walk) = self.walk.as_mut() else { return false };
        let mut budget = 400usize;
        while budget > 0 {
            let Some(dir) = walk.stack.pop() else {
                let index = walk.prefix;
                let (bytes, files) = (walk.bytes, walk.files);
                self.walk = None;
                if let Some(prefix) = self.prefixes.get_mut(index) {
                    prefix.size = Some((bytes, files));
                    println(&format!("admtools: prefix {} {} file(s), {} KiB", prefix.path, files, bytes / 1024));
                }
                self.next_walk();
                return true;
            };
            // Каталог, увиденный второй раз (ссылка), не обходится.
            if let Some(info) = stat_of(&dir) {
                if info.ino != 0 {
                    if walk.seen.contains(&info.ino) {
                        continue;
                    }
                    walk.seen.push(info.ino);
                }
            }
            for (name, sub, size, _) in list_dir(&dir) {
                budget = budget.saturating_sub(1);
                if sub {
                    // `dosdevices` — ссылки на диски (z: → /): не внутрь.
                    if name != "dosdevices" {
                        walk.stack.push(format!("{dir}/{name}"));
                    }
                } else {
                    walk.bytes += size;
                    walk.files += 1;
                }
            }
        }
        false
    }

    fn delete_prefix(&mut self) {
        let Some(prefix) = self.prefixes.get(self.px_selected) else { return };
        let path = prefix.path.clone();
        let home = home();
        if !path.starts_with(&format!("{home}/")) || path.contains(' ') || path.contains("..") || !exists(&format!("{path}/system.reg")) {
            self.say(format!("{path}: удаляются только префиксы в домашней папке"), false);
            return;
        }
        if self.confirm_delete.as_deref() != Some(path.as_str()) {
            self.confirm_delete = Some(path.clone());
            self.say(format!("Удалить {path}? Программы и сохранения в нём пропадут. Нажмите «Удалить» ещё раз"), false);
            return;
        }
        self.confirm_delete = None;
        // Родной `rm -rf` (uutils): ссылки dosdevices он не проходит насквозь.
        match start(&format!("/bin/coreutils rm -rf {path}")) {
            Ok(()) => {
                self.deleting = Some(path.clone());
                self.say(format!("Удаляется {path}; при следующем запуске Proton создаст новый из шаблона"), true);
            }
            Err(why) => self.say(why, false),
        }
    }

    // --- Действия ---------------------------------------------------------

    fn act(&mut self, act: Act) {
        match act {
            Act::Tab(page) => self.enter(page),
            Act::Focus(field) => self.focus = Some(field),
            Act::Ping => self.ping(),
            Act::Dns => {
                let _ = self.dns();
            }
            Act::OpenPorts => {
                let _ = start("/bin/taskmgr --page ports").map_err(|why| self.say(why, false));
            }
            Act::RemoteSettings => match kernel("ui open settings remote") {
                Ok(_) => self.say(String::from("Открыто: «Параметры › Удалённый рабочий стол»"), true),
                Err(why) => self.say(why, false),
            },
            Act::Mstsc => {
                let _ = start("/bin/mstsc").map_err(|why| self.say(why, false));
            }
            Act::BmKind => self.kind = self.kind.next(),
            Act::BmAdd => self.add_bookmark(),
            Act::BmSelect(index) => self.bm_selected = index,
            Act::BmConnect => self.connect(),
            Act::BmDelete => self.delete_bookmark(),
            Act::FwToggle => self.netfw(if self.fw.on { "off" } else { "on" }),
            Act::FwProfile => self.netfw(if self.fw.public { "profile private" } else { "profile public" }),
            Act::FwAllow => self.fw_allow = !self.fw_allow,
            Act::FwProto => self.fw_proto = (self.fw_proto + 1) % PROTOS.len(),
            Act::FwAdd => self.add_rule(),
            Act::FwSelect(index) => self.fw_selected = index,
            Act::FwRuleToggle => {
                if let Some(rule) = self.fw.rules.get(self.fw_selected) {
                    let args = format!("{} {}", if rule.on { "disable" } else { "enable" }, rule.number);
                    self.netfw(&args);
                }
            }
            Act::FwRuleDelete => {
                if let Some(rule) = self.fw.rules.get(self.fw_selected) {
                    let args = format!("del {}", rule.number);
                    self.netfw(&args);
                }
            }
            Act::PxInstall => match kernel("ui open settings components") {
                Ok(_) => self.say(String::from("«Параметры › Сетевые компоненты»: отметьте Proton и нажмите «Установить»"), true),
                Err(why) => self.say(why, false),
            },
            Act::PxSelect(index) => {
                self.px_selected = index;
                self.confirm_delete = None;
            }
            Act::PxOpen => {
                if let Some(prefix) = self.prefixes.get(self.px_selected) {
                    let line = format!("/bin/files {}", prefix.path);
                    let _ = start(&line).map_err(|why| self.say(why, false));
                }
            }
            Act::PxDelete => self.delete_prefix(),
            Act::PxLog(index) => {
                if let Some((path, _, _)) = self.logs.get(index) {
                    let line = format!("/bin/notepad {path}");
                    let _ = start(&line).map_err(|why| self.say(why, false));
                }
            }
            Act::EventLog => {
                let _ = start("/bin/eventlog").map_err(|why| self.say(why, false));
            }
        }
    }

    /// Enter: главное действие страницы (поле в фокусе или выбранная строка).
    fn primary(&mut self) {
        match (self.page, self.focus) {
            (Page::Tools, _) => self.ping(),
            (Page::Remote, Some(_)) => self.add_bookmark(),
            (Page::Remote, None) => self.connect(),
            (Page::Firewall, Some(_)) => self.add_rule(),
            (Page::Firewall, None) => self.act(Act::FwRuleToggle),
            (Page::Proton, _) => self.act(Act::PxOpen),
        }
    }

    // --- Рисование --------------------------------------------------------

    fn hit(&self, rect: Rect, act: Act) {
        self.hits.borrow_mut().push((rect, act));
    }

    fn hovered(&self, rect: Rect) -> bool {
        let (x, y) = self.hover.get();
        rect.contains(x, y)
    }

    fn button(&self, ctx: Ctx, s: &mut Surface, x: i32, y: i32, label: &str, weight: Weight, act: Act) -> i32 {
        let w = ctx.face(Role::Body).width(label) + ctx.px(28);
        let rect = Rect::new(x, y, w, ctx.px(32));
        paint::button(ctx, s, rect, weight, label, self.hovered(rect));
        self.hit(rect, act);
        rect.right() + ctx.px(8) as i32
    }

    fn field(&self, ctx: Ctx, s: &mut Surface, x: i32, y: i32, w: u32, index: usize) -> i32 {
        let p = ctx.palette;
        let rect = Rect::new(x, y, w, ctx.px(32));
        paint::sunk(ctx, s, rect, ctx.px(6));
        let focused = self.focus == Some(index);
        if focused {
            draw::rounded_stroke(s, rect, ctx.px(6), p.acc, 255);
        }
        let tx = rect.x + ctx.px(10) as i32;
        let room = rect.w.saturating_sub(ctx.px(20));
        let base = paint::baseline(ctx, Role::Body, rect);
        let text = &self.fields[index];
        if text.is_empty() {
            paint::text_clipped(ctx, s, Role::Body, tx, base, room, HINTS[index], p.ink4);
        } else {
            paint::text_clipped(ctx, s, Role::Body, tx, base, room, text, p.ink);
        }
        if focused {
            let caret = tx + ctx.face(Role::Body).width(text).min(room) as i32;
            s.fill(Rect::new(caret + 1, rect.y + ctx.px(8) as i32, ctx.px(2).max(1), rect.h.saturating_sub(ctx.px(16))), p.acc);
        }
        self.hit(rect, Act::Focus(index));
        rect.right() + ctx.px(8) as i32
    }

    fn heading(ctx: Ctx, s: &mut Surface, x: i32, y: i32, w: u32, text: &str) -> i32 {
        let p = ctx.palette;
        paint::text_clipped(ctx, s, Role::Strong, x, y, w, text, p.ink);
        y + ctx.px(30) as i32
    }

    fn line(ctx: Ctx, s: &mut Surface, x: i32, y: i32, w: u32, text: &str, color: Color) -> i32 {
        paint::text_clipped(ctx, s, Role::Body, x, y, w, text, color);
        y + ctx.px(24) as i32
    }

    fn caption(ctx: Ctx, s: &mut Surface, x: i32, y: i32, w: u32, text: &str) -> i32 {
        paint::text_clipped(ctx, s, Role::Caption, x, y, w, text, ctx.palette.ink4);
        y + ctx.px(22) as i32
    }

    /// Строка списка с выбором.
    fn list_row(&self, ctx: Ctx, s: &mut Surface, x: i32, y: i32, w: u32, selected: bool, act: Act, parts: &[(&str, Color)]) -> i32 {
        let rect = Rect::new(x, y, w, ctx.px(ROW_H) - ctx.px(2));
        let state = if selected { RowState::Selected } else if self.hovered(rect) { RowState::Hover } else { RowState::Idle };
        paint::row(ctx, s, rect, state);
        let mut tx = rect.x + ctx.px(12) as i32;
        let base = paint::baseline(ctx, Role::Body, rect);
        for (text, color) in parts {
            let room = (rect.right() - tx - ctx.px(8) as i32).max(0) as u32;
            paint::text_clipped(ctx, s, Role::Body, tx, base, room, text, *color);
            tx += ctx.face(Role::Body).width(text) as i32 + ctx.px(18) as i32;
        }
        self.hit(rect, act);
        y + ctx.px(ROW_H) as i32
    }

    fn tone_color(ctx: Ctx, tone: Tone) -> Color {
        let p = ctx.palette;
        match tone {
            Tone::Ok => p.ok,
            Tone::Bad => p.bad,
            Tone::Warn => p.warn,
            Tone::Accent => p.acc,
            Tone::Muted => p.ink3,
        }
    }

    fn draw_tools(&self, ctx: Ctx, s: &mut Surface, x: i32, mut y: i32, w: u32) -> i32 {
        let p = ctx.palette;
        y = Self::heading(ctx, s, x, y, w, "Проверка связи и DNS");
        let fw = w.saturating_sub(ctx.px(260)).clamp(ctx.px(160), ctx.px(420));
        let bx = self.field(ctx, s, x, y, fw, F_TARGET);
        let bx = self.button(ctx, s, bx, y, "Проверить связь", Weight::Primary, Act::Ping);
        self.button(ctx, s, bx, y, "Адрес по имени", Weight::Normal, Act::Dns);
        y += ctx.px(42) as i32;
        if self.results.is_empty() {
            y = Self::caption(ctx, s, x, y, w, "Enter — 4 эхо-запроса ICMP (имя сначала разрешается через DNS).");
        }
        for (text, tone) in self.results.iter().rev().take(10).collect::<Vec<_>>().into_iter().rev() {
            y = Self::line(ctx, s, x + ctx.px(8) as i32, y, w, text, Self::tone_color(ctx, *tone));
        }
        y += ctx.px(14) as i32;
        y = Self::heading(ctx, s, x, y, w, "Порты и соединения");
        y = Self::caption(ctx, s, x, y, w, "Сокеты TCP стека; какой процесс держит порт — в Диспетчере задач, вкладка «Сеть и порты».");
        self.button(ctx, s, x, y, "Открыть «Сеть и порты»", Weight::Normal, Act::OpenPorts);
        y += ctx.px(42) as i32;
        if self.connections.is_empty() {
            y = Self::line(ctx, s, x + ctx.px(8) as i32, y, w, "Соединений нет", p.ink3);
        }
        for line in self.connections.iter().take(24) {
            let text = describe_connection(line);
            y = Self::line(ctx, s, x + ctx.px(8) as i32, y, w, &text, p.ink2);
        }
        y += ctx.px(14) as i32;
        y = Self::heading(ctx, s, x, y, w, "Трассировка маршрута");
        Self::caption(ctx, s, x, y, w, "Пока нет: стек не разбирает ответ ICMP «время жизни истекло» (запись в ROADMAP).")
    }

    fn draw_remote(&self, ctx: Ctx, s: &mut Surface, x: i32, mut y: i32, w: u32) -> i32 {
        let p = ctx.palette;
        y = Self::heading(ctx, s, x, y, w, "Этот компьютер");
        let rdp = format!("Удалённый рабочий стол (RDP): {}, порт TCP {}", if self.rdp.0 { "включён" } else { "выключен" }, self.rdp.1);
        y = Self::line(ctx, s, x, y, w, &rdp, if self.rdp.0 { p.ok } else { p.ink3 });
        let ssh_state = if self.listening(self.ssh.1) { "работает" } else if self.ssh.0 { "включён, но порт не слушается" } else { "выключен" };
        let ssh = format!("SSH-сервер (ssh, sftp, scp): {ssh_state}, порт TCP {}", self.ssh.1);
        y = Self::line(ctx, s, x, y, w, &ssh, if self.ssh.0 { p.ok } else { p.ink3 });
        y += ctx.px(4) as i32;
        let bx = self.button(ctx, s, x, y, "Настроить RDP и SSH", Weight::Normal, Act::RemoteSettings);
        self.button(ctx, s, bx, y, "Подключение к удалённому рабочему столу", Weight::Normal, Act::Mstsc);
        y += ctx.px(48) as i32;
        y = Self::heading(ctx, s, x, y, w, "Закладки подключений");
        y = Self::caption(ctx, s, x, y, w, "RDP открывает mstsc; SSH и SFTP — терминал с клиентом OpenSSH (пакет nodejs).");
        if self.bookmarks.is_empty() {
            y = Self::line(ctx, s, x + ctx.px(8) as i32, y, w, "Закладок пока нет", p.ink3);
        }
        for (index, bm) in self.bookmarks.iter().enumerate() {
            let target = if bm.user.is_empty() { bm.host.clone() } else { format!("{}@{}", bm.user, bm.host) };
            let selected = index == self.bm_selected && self.focus.is_none();
            y = self.list_row(ctx, s, x, y, w, selected || index == self.bm_selected, Act::BmSelect(index), &[(bm.kind.label(), p.acc), (&bm.name, p.ink), (&target, p.ink3)]);
        }
        if !self.bookmarks.is_empty() {
            y += ctx.px(6) as i32;
            let bx = self.button(ctx, s, x, y, "Подключить", Weight::Primary, Act::BmConnect);
            self.button(ctx, s, bx, y, "Удалить закладку", Weight::Danger, Act::BmDelete);
            y += ctx.px(42) as i32;
        }
        y += ctx.px(8) as i32;
        y = Self::heading(ctx, s, x, y, w, "Новая закладка");
        let bx = self.button(ctx, s, x, y, self.kind.label(), Weight::Normal, Act::BmKind);
        let room = (x + w as i32 - bx).max(0) as u32;
        let fw = (room.saturating_sub(ctx.px(24)) / 3).max(ctx.px(90));
        let bx = self.field(ctx, s, bx, y, fw, F_BM_NAME);
        let bx = self.field(ctx, s, bx, y, fw, F_BM_HOST);
        self.field(ctx, s, bx, y, fw, F_BM_USER);
        y += ctx.px(42) as i32;
        self.button(ctx, s, x, y, "Добавить закладку", Weight::Primary, Act::BmAdd);
        y + ctx.px(42) as i32
    }

    fn draw_firewall(&self, ctx: Ctx, s: &mut Surface, x: i32, mut y: i32, w: u32) -> i32 {
        let p = ctx.palette;
        let fw = &self.fw;
        y = Self::heading(ctx, s, x, y, w, "Состояние");
        let state = if !fw.loaded {
            String::from("Правила не прочитаны")
        } else if fw.on {
            format!("Фильтр включён · профиль: {} · отброшено пакетов: {}", if fw.public { "общественная сеть" } else { "частная сеть" }, fw.dropped)
        } else {
            String::from("Фильтр выключен: из сети доступен любой слушающий порт")
        };
        y = Self::line(ctx, s, x, y, w, &state, if fw.on { p.ok } else { p.bad });
        let profile = if fw.public {
            "Общественная: входящие TCP — только к включённым службам и по правилам «разрешить»."
        } else {
            "Частная: входящие — к любому слушающему порту, кроме запрещённых правилами."
        };
        y = Self::caption(ctx, s, x, y, w, profile);
        let bx = self.button(ctx, s, x, y, if fw.on { "Выключить фильтр" } else { "Включить фильтр" }, if fw.on { Weight::Danger } else { Weight::Primary }, Act::FwToggle);
        self.button(ctx, s, bx, y, if fw.public { "Сделать сеть частной" } else { "Сделать сеть общественной" }, Weight::Normal, Act::FwProfile);
        y += ctx.px(48) as i32;
        y = Self::heading(ctx, s, x, y, w, "Службы");
        for service in &fw.services {
            let title = match service.name.as_str() {
                "rdp" => "Удалённый рабочий стол",
                "ssh" => "SSH-сервер",
                other => other,
            };
            let text = format!("{title} — TCP {} — {}", service.port, if service.enabled { "включена: входящие разрешены" } else { "выключена: порт закрыт" });
            y = Self::line(ctx, s, x + ctx.px(8) as i32, y, w, &text, if service.enabled { p.ok } else { p.ink3 });
        }
        y = Self::caption(ctx, s, x, y, w, "Сервера SMB (порт 445) в системе нет: «Файлы» только подключаются к чужим папкам.");
        y += ctx.px(10) as i32;
        y = Self::heading(ctx, s, x, y, w, "Правила входящих");
        if fw.rules.is_empty() {
            y = Self::line(ctx, s, x + ctx.px(8) as i32, y, w, "Правил нет", p.ink3);
        }
        for (index, rule) in fw.rules.iter().enumerate() {
            let action = if rule.allow { "Разрешить" } else { "Запретить" };
            let what = format!("{} {} {}", rule.proto.to_uppercase(), rule.ports, from_words(&rule.from));
            let state = format!("{} · срабатываний: {}", if rule.on { "вкл." } else { "выкл." }, rule.hits);
            let name = if rule.name.is_empty() { format!("№{}", rule.number) } else { rule.name.clone() };
            y = self.list_row(
                ctx,
                s,
                x,
                y,
                w,
                index == self.fw_selected,
                Act::FwSelect(index),
                &[(action, if rule.allow { p.ok } else { p.bad }), (&what, p.ink), (&name, p.ink2), (&state, p.ink4)],
            );
        }
        if !fw.rules.is_empty() {
            y += ctx.px(6) as i32;
            let on = fw.rules.get(self.fw_selected).is_some_and(|r| r.on);
            let bx = self.button(ctx, s, x, y, if on { "Выключить правило" } else { "Включить правило" }, Weight::Normal, Act::FwRuleToggle);
            self.button(ctx, s, bx, y, "Удалить правило", Weight::Danger, Act::FwRuleDelete);
            y += ctx.px(42) as i32;
        }
        y += ctx.px(8) as i32;
        y = Self::heading(ctx, s, x, y, w, "Новое правило");
        let bx = self.button(ctx, s, x, y, if self.fw_allow { "Разрешить" } else { "Запретить" }, Weight::Normal, Act::FwAllow);
        let bx = self.button(ctx, s, bx, y, &PROTOS[self.fw_proto].to_uppercase(), Weight::Normal, Act::FwProto);
        let room = (x + w as i32 - bx).max(0) as u32;
        let fwid = (room.saturating_sub(ctx.px(24)) / 3).max(ctx.px(90));
        let bx = self.field(ctx, s, bx, y, fwid, F_FW_PORT);
        let bx = self.field(ctx, s, bx, y, fwid, F_FW_FROM);
        self.field(ctx, s, bx, y, fwid, F_FW_NAME);
        y += ctx.px(42) as i32;
        self.button(ctx, s, x, y, "Добавить правило", Weight::Primary, Act::FwAdd);
        y += ctx.px(42) as i32;
        Self::caption(ctx, s, x, y, w, "Изменения — с подтверждением администратора; правила лежат в /etc/firewall.cfg (команда оболочки netfw).")
    }

    fn draw_proton(&self, ctx: Ctx, s: &mut Surface, x: i32, mut y: i32, w: u32) -> i32 {
        let p = ctx.palette;
        y = Self::heading(ctx, s, x, y, w, "Proton");
        if self.proton {
            y = Self::line(ctx, s, x, y, w, "Proton (GE-Proton с Wine, DXVK и VKD3D-Proton) установлен: /opt/proton", p.ok);
            y = Self::caption(ctx, s, x, y, w, "Программы Windows (.exe, .msi, .lnk) открываются им; DXVK включается сам, когда есть видеокарта (узел NVK).");
        } else {
            y = Self::line(ctx, s, x, y, w, "Proton не установлен: программы и игры Windows не запустятся", p.warn);
            self.button(ctx, s, x, y, "Установить Proton", Weight::Primary, Act::PxInstall);
            y += ctx.px(44) as i32;
        }
        y += ctx.px(6) as i32;
        y = Self::heading(ctx, s, x, y, w, "Префиксы Wine");
        y = Self::caption(ctx, s, x, y, w, "Префикс — свой «диск C:» с реестром. По умолчанию ~/.proton; удалённый создаётся заново из шаблона при запуске.");
        if self.prefixes.is_empty() {
            y = Self::line(ctx, s, x + ctx.px(8) as i32, y, w, "Префиксов нет: их создаст первый запуск программы Windows", p.ink3);
        }
        for (index, prefix) in self.prefixes.iter().enumerate() {
            let size = match prefix.size {
                Some((bytes, files)) => format!("{} · файлов: {files}", size_text(bytes)),
                None => String::from("считается…"),
            };
            let dxvk = match prefix.dxvk {
                Some(true) => "DXVK: включён",
                Some(false) => "DXVK: нет (wined3d)",
                None => "DXVK: не узнать без Proton",
            };
            let deleting = self.deleting.as_deref() == Some(prefix.path.as_str());
            y = self.list_row(
                ctx,
                s,
                x,
                y,
                w,
                index == self.px_selected,
                Act::PxSelect(index),
                &[(&prefix.path, p.ink), (if deleting { "удаляется…" } else { &size }, p.ink3), (dxvk, if prefix.dxvk == Some(true) { p.ok } else { p.ink4 })],
            );
        }
        if !self.prefixes.is_empty() {
            y += ctx.px(6) as i32;
            let bx = self.button(ctx, s, x, y, "Открыть папку", Weight::Normal, Act::PxOpen);
            self.button(ctx, s, bx, y, "Удалить (сбросить) префикс", Weight::Danger, Act::PxDelete);
            y += ctx.px(42) as i32;
        }
        y += ctx.px(8) as i32;
        y = Self::heading(ctx, s, x, y, w, "Журнал запуска");
        y = Self::caption(ctx, s, x, y, w, "Журналы DXVK и VKD3D — ~/.cache/fossai-proton/log; главное (ошибки, видеокарта, кадры) — строки «proton:» журнала событий.");
        if self.logs.is_empty() {
            y = Self::line(ctx, s, x + ctx.px(8) as i32, y, w, "Журналов DXVK нет: игры через DXVK ещё не запускались", p.ink3);
        }
        for (index, (path, _, fresh)) in self.logs.iter().enumerate() {
            let name = path.rsplit('/').next().unwrap_or(path);
            y = self.list_row(ctx, s, x, y, w, false, Act::PxLog(index), &[(name, p.ink), (if *fresh { "последний запуск" } else { "раньше" }, if *fresh { p.ok } else { p.ink4 })]);
        }
        y += ctx.px(6) as i32;
        self.button(ctx, s, x, y, "Журнал событий", Weight::Normal, Act::EventLog);
        y + ctx.px(42) as i32
    }
}

/// Ответ `netfw` словами: `rule 2 added: deny tcp 2001 any on` →
/// `правило №2 добавлено: deny tcp 2001 any on`.
fn done_words(done: &str) -> String {
    match done {
        "filter on" => return String::from("включён"),
        "filter off" => return String::from("выключен"),
        "profile public" => return String::from("профиль «Общественная сеть»"),
        "profile private" => return String::from("профиль «Частная сеть»"),
        _ => {}
    }
    let (head, rule) = done.split_once(": ").unwrap_or((done, ""));
    let mut words = head.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some("rule"), Some(n), Some(what)) => {
            let what = match what {
                "added" => "добавлено",
                "deleted" => "удалено",
                "enabled" => "включено",
                "disabled" => "выключено",
                other => other,
            };
            format!("правило №{n} {what}: {rule}")
        }
        _ => done.to_string(),
    }
}

/// Строка таблицы `tcp` словами.
fn describe_connection(line: &str) -> String {
    // `#3  listen         port 22` / `#4  established    port 22 <-> 10.0.2.2:51000, 0 to send, 0 to read`
    let words: Vec<&str> = line.split_whitespace().collect();
    match words.as_slice() {
        [_, "listen", "port", port] => format!("Слушает порт {port}"),
        [_, state, "port", local, "<->", remote, ..] => format!("Порт {local} ↔ {} ({state})", remote.trim_end_matches(',')),
        _ => line.to_string(),
    }
}

impl App for Tools {
    fn size_limits(&self) -> app::SizeLimits {
        app::SizeLimits::min(720, 480)
    }

    fn title(&self) -> Option<String> {
        let english = match self.page {
            Page::Tools => "Network tools",
            Page::Remote => "Remote access",
            Page::Firewall => "Network filter",
            Page::Proton => "Games and Proton",
        };
        Some(format!("{english}\x1f{}", self.page.title()))
    }

    fn quits_on_q(&self) -> bool {
        false
    }

    fn tick(&mut self, _info: &SysInfo) -> bool {
        match self.page {
            Page::Tools if self.pings.is_empty() => {
                self.reload_connections();
                true
            }
            Page::Proton => {
                if let Some(path) = self.deleting.clone() {
                    if !exists(&path) {
                        self.deleting = None;
                        println(&format!("admtools: prefix {path} deleted"));
                        self.say(format!("Префикс {path} удалён"), true);
                        self.reload();
                        return true;
                    }
                }
                self.logs = proton_logs();
                true
            }
            _ => false,
        }
    }

    fn step(&mut self) -> bool {
        if !self.pings.is_empty() {
            self.ping_one();
            return true;
        }
        self.walk_step()
    }

    /// Ctrl+1..3 — вкладки сетевых страниц (F1 у стола — «Пуск»).
    fn key_with(&mut self, code: u32, mods: i32, latin: u32) -> bool {
        if self.tabs && mods & user_abi::WIN_MOD_CTRL != 0 {
            let digit = if (u32::from(b'1')..=u32::from(b'3')).contains(&latin) { latin } else { code };
            if (u32::from(b'1')..=u32::from(b'3')).contains(&digit) {
                self.enter(NET_PAGES[(digit - u32::from(b'1')) as usize]);
                return true;
            }
        }
        self.key(code)
    }

    fn key(&mut self, code: u32) -> bool {
        match code {
            ENTER => self.primary(),
            TAB => {
                let fields = self.page.fields();
                self.focus = match self.focus.and_then(|f| fields.iter().position(|x| *x == f)) {
                    None => fields.first().copied(),
                    Some(i) if i + 1 < fields.len() => Some(fields[i + 1]),
                    Some(_) => None,
                };
            }
            ESCAPE if self.focus.is_some() => self.focus = None,
            ESCAPE => return false,
            BACKSPACE => {
                if let Some(field) = self.focus {
                    self.fields[field].pop();
                }
            }
            WIN_KEY_DOWN | WIN_KEY_UP => {
                let down = code == WIN_KEY_DOWN;
                let (count, at) = match self.page {
                    Page::Remote => (self.bookmarks.len(), &mut self.bm_selected),
                    Page::Firewall => (self.fw.rules.len(), &mut self.fw_selected),
                    Page::Proton => (self.prefixes.len(), &mut self.px_selected),
                    Page::Tools => return false,
                };
                if count > 0 {
                    *at = if down { (*at + 1).min(count - 1) } else { at.saturating_sub(1) };
                }
            }
            WIN_KEY_DELETE if self.focus.is_none() => match self.page {
                Page::Remote => self.delete_bookmark(),
                Page::Firewall => self.act(Act::FwRuleDelete),
                Page::Proton => self.delete_prefix(),
                Page::Tools => return false,
            },
            code if code < 0x0100_0000 => match (self.focus, char::from_u32(code)) {
                (Some(field), Some(ch)) if !ch.is_control() && self.fields[field].chars().count() < MAX_FIELD => self.fields[field].push(ch),
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    fn click(&mut self, _area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        let body = self.body.get();
        if let Some(bar) = ScrollBar::vertical(ctx, body, self.content_h.get(), &self.scroll) {
            if bar.press(&self.scroll, x, y) {
                return true;
            }
        }
        let act = self.hits.borrow().iter().rev().find(|(rect, _)| rect.contains(x, y)).map(|(_, act)| *act);
        match act {
            Some(act) => {
                if !matches!(act, Act::Focus(_)) && !matches!(act, Act::BmKind | Act::FwAllow | Act::FwProto) {
                    self.focus = None;
                }
                self.act(act);
                true
            }
            None => {
                self.focus = None;
                true
            }
        }
    }

    fn drag(&mut self, _area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        ScrollBar::vertical(ctx, self.body.get(), self.content_h.get(), &self.scroll).is_some_and(|bar| bar.drag(&self.scroll, x, y))
    }

    fn release(&mut self, _area: Rect, _ctx: Ctx, _x: i32, _y: i32) -> bool {
        self.scroll.release()
    }

    fn hover(&mut self, _area: Rect, _ctx: Ctx, x: i32, y: i32) -> bool {
        let before = self.hits.borrow().iter().rev().find(|(rect, _)| self.hovered(*rect)).map(|(_, act)| *act);
        self.hover.set((x, y));
        let after = self.hits.borrow().iter().rev().find(|(rect, _)| rect.contains(x, y)).map(|(_, act)| *act);
        before != after
    }

    fn leave(&mut self) -> bool {
        self.hover.set((-1, -1));
        true
    }

    fn wheel_at(&mut self, _area: Rect, ctx: Ctx, clicks: i32) -> bool {
        self.scroll.wheel(clicks, self.body.get().h, self.content_h.get(), ctx.px(ROW_H))
    }

    fn draw(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        let p = ctx.palette;
        self.hits.borrow_mut().clear();
        s.fill(area, theme::window_bg());
        let pad = ctx.px(PAD) as i32;
        let head_h = ctx.px(if self.tabs { 120 } else { 84 });
        let status_h = ctx.px(theme::STATUS_H);
        let body = Rect::new(area.x, area.y + head_h as i32, area.w, area.h.saturating_sub(head_h + status_h));
        self.body.set(body);
        let w = body.w.saturating_sub(pad as u32 * 2 + ctx.px(12));
        // Тело первым: уехавшее под шапку шапка закроет.
        let top = body.y + ctx.px(12) as i32 - self.scroll.offset();
        let end = match self.page {
            Page::Tools => self.draw_tools(ctx, s, body.x + pad, top, w),
            Page::Remote => self.draw_remote(ctx, s, body.x + pad, top, w),
            Page::Firewall => self.draw_firewall(ctx, s, body.x + pad, top, w),
            Page::Proton => self.draw_proton(ctx, s, body.x + pad, top, w),
        };
        self.content_h.set((end - top).max(0) as u32 + ctx.px(16));
        self.scroll.clamp(body.h, self.content_h.get());
        // Попадания вне тела (под шапкой и строкой состояния) не считаются.
        self.hits.borrow_mut().retain(|(rect, _)| rect.y >= body.y && rect.bottom() <= body.bottom());
        // Шапка.
        let head = Rect::new(area.x, area.y, area.w, head_h);
        s.fill(head, theme::window_bg());
        let tile = Rect::new(head.x + pad, head.y + ctx.px(18) as i32, ctx.px(44), ctx.px(44));
        draw::rounded(s, tile, ctx.px(10), p.acc, 255);
        let icon = match self.page {
            Page::Tools => Fi::Activity,
            Page::Remote => Fi::Terminal,
            Page::Firewall => Fi::Shield,
            Page::Proton => Fi::Image,
        };
        let g = ctx.px(24);
        iconset::draw(s, icon, tile.x + (tile.w - g) as i32 / 2, tile.y + (tile.h - g) as i32 / 2, g, Color::rgb(0xFF, 0xFF, 0xFF), 255);
        let tx = tile.right() + ctx.px(14) as i32;
        let room = (head.right() - tx - pad).max(0) as u32;
        paint::text_clipped(ctx, s, Role::Heading, tx, tile.y, room, self.page.title(), p.ink);
        paint::text_clipped(ctx, s, Role::Caption, tx, tile.y + ctx.px(28) as i32, room, self.page.about(), p.ink4);
        if self.tabs {
            let mut x = head.x + pad;
            let y = head.bottom() - ctx.px(40) as i32;
            for (index, page) in NET_PAGES.iter().enumerate() {
                let label = format!("{}  Ctrl+{}", page.title(), index + 1);
                let rect = Rect::new(x, y, ctx.face(Role::Body).width(&label) + ctx.px(28), ctx.px(32));
                let state = if *page == self.page { RowState::Selected } else if self.hovered(rect) { RowState::Hover } else { RowState::Idle };
                paint::row(ctx, s, rect, state);
                paint::text_clipped(ctx, s, Role::Body, rect.x + ctx.px(14) as i32, paint::baseline(ctx, Role::Body, rect), rect.w, &label, if *page == self.page { p.ink } else { p.ink2 });
                self.hit(rect, Act::Tab(*page));
                x = rect.right() + ctx.px(6) as i32;
            }
        }
        draw::hline(s, head.x, head.bottom() - 1, head.w, p.line.color, p.line.alpha);
        if let Some(bar) = ScrollBar::vertical(ctx, body, self.content_h.get(), &self.scroll) {
            bar.draw(ctx, s, &self.scroll);
        }
        let status = Rect::new(area.x, area.bottom() - status_h as i32, area.w, status_h);
        let text = match &self.note {
            Some((text, _)) => text.clone(),
            None => String::from("Tab — по полям · Enter — главное действие · Esc — к списку · ↑↓ — выбор · Delete — удалить"),
        };
        kit::status_bar(ctx, s, status, &text);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: значения пришли от ядра в `_start`.
    let args = unsafe { Args::new(argc, argv) };
    let mut page = Page::Tools;
    for index in 1..args.len() {
        if args.get(index) == Some("--page") {
            page = Page::parse(args.get(index + 1).unwrap_or(""));
        }
    }
    let tabs = page != Page::Proton;
    let info = app::start(&SPEC);
    let size = app::window_size(&info, (980, 700));
    println(&format!("admtools: ready, page {}", page.key()));
    app::run(&SPEC, &info, size, move |_, _| Tools::new(page, tabs))
}
