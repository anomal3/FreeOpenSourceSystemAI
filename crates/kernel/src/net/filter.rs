//! Сетевой фильтр входящих (23.12, «Панель управления › Сетевой фильтр»).
//!
//! # Что он делает
//!
//! Решает, пустить ли **входящее**: `SYN` к слушающему порту TCP и
//! датаграмму UDP к открытому порту. Исходящее и ответы на него не трогает
//! (соединение, которое начали мы, уже есть в таблице потоков, и его сегменты
//! сюда не доходят). Ноль в простое: службы нет, это проверка в ядре на пути
//! пакета, по списку в памяти; файл читается при загрузке и после правки.
//!
//! # Как решает (как брандмауэр Windows)
//!
//! 0. Датаграмма UDP — ответ на нашу (мы недавно писали этому собеседнику с
//!    этого порта: DNS, DHCP, время) — пустить при любых правилах, как ответы
//!    по начатому нами TCP. Иначе «запретить udp 1-65535» оставляло машину
//!    без адреса и имён.
//! 1. Фильтр выключен или пакет с петли (`127.0.0.0/8`) — пустить.
//! 2. Подходит правило «запретить» — отбросить (запрет сильнее разрешения).
//! 3. Подходит правило «разрешить» — пустить.
//! 4. Порт включённой системной службы (удалённый рабочий стол — порт из
//!    `/etc/rdp.cfg`, SSH — из `/etc/sshd.cfg`) — пустить. Выключенная служба
//!    порт не слушает, так что входящее к ней не пройдёт и так.
//! 5. Иначе — по профилю сети: «Частная» пускает к любому слушающему порту,
//!    «Общественная» отбрасывает входящие TCP и непрошеные датаграммы UDP.
//!
//! Нет файла или строка в нём не разобралась — фильтр включён с профилем
//! «Частная»: удалённый рабочий стол и SSH доступны, как были до фильтра.
//!
//! Отброшенный `SYN` не получает `RST` (как у Windows: порт «молчит»).
//!
//! # Файл
//!
//! `/etc/firewall.cfg`:
//!
//! ```text
//! enabled=1
//! profile=private
//! rule=deny tcp 2000 any on Эхо-сервер
//! rule=allow tcp 8080-8090 lan on Веб для своей сети
//! rule=allow udp 5000 10.0.2.2/32 off
//! ```
//!
//! Правка — командой оболочки `netfw` (окно `/bin/admtools --page firewall`
//! просит её через `SYS_KERNEL_COMMAND`, изменение — только после окна UAC).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::ipv4::Ipv4;
use crate::sync::SpinLock;

/// Файл в `/etc`.
pub const CONFIG: &str = "firewall.cfg";
/// Предел числа правил: список проверяется на каждом входящем `SYN`.
pub const MAX_RULES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Proto {
    Tcp,
    Udp,
    Any,
}

impl Proto {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "tcp" | "TCP" => Self::Tcp,
            "udp" | "UDP" => Self::Udp,
            "any" | "all" | "*" => Self::Any,
            _ => return None,
        })
    }

    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
            Self::Any => "any",
        }
    }

    const fn covers(self, other: Self) -> bool {
        matches!(self, Self::Any) || self as u8 == other as u8
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Any,
    /// Своя сеть: тот же префикс, что у адреса карты.
    Lan,
    /// Адрес или сеть `A.B.C.D/N`.
    Net(Ipv4, u8),
}

impl Source {
    fn parse(word: &str) -> Option<Self> {
        match word {
            "any" | "*" | "all" => return Some(Self::Any),
            "lan" | "local" | "localsubnet" => return Some(Self::Lan),
            _ => {}
        }
        let (addr, bits) = match word.split_once('/') {
            Some((addr, bits)) => (addr, bits.parse::<u8>().ok().filter(|b| *b <= 32)?),
            None => (word, 32),
        };
        Some(Self::Net(Ipv4::parse(addr)?, bits))
    }

    fn text(self) -> String {
        match self {
            Self::Any => String::from("any"),
            Self::Lan => String::from("lan"),
            Self::Net(addr, 32) => format!("{addr}"),
            Self::Net(addr, bits) => format!("{addr}/{bits}"),
        }
    }

    fn covers(self, from: Ipv4, ours: Ipv4, mask: Ipv4) -> bool {
        match self {
            Self::Any => true,
            Self::Lan => !ours.is_unspecified() && ours.same_network(from, mask),
            Self::Net(net, bits) => {
                let mask = Ipv4::from_prefix(u32::from(bits)).unwrap_or(Ipv4(u32::MAX));
                net.same_network(from, mask)
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rule {
    pub allow: bool,
    pub proto: Proto,
    pub low: u16,
    pub high: u16,
    pub from: Source,
    pub on: bool,
    pub name: String,
    /// Сколько раз правило решило судьбу пакета (с загрузки).
    pub hits: u64,
}

impl Rule {
    /// `allow|deny tcp|udp|any PORT[-PORT] [any|lan|ADDR[/N] [on|off] [имя…]]`.
    /// Слово после порта — всегда «откуда»: описка («lam») прежде становилась
    /// именем, а правило — «откуда угодно».
    fn parse(text: &str) -> Result<Self, String> {
        let mut words = text.split_whitespace().peekable();
        let allow = match words.next() {
            Some("allow" | "разрешить") => true,
            Some("deny" | "block" | "запретить") => false,
            other => return Err(format!("действие '{}': allow или deny", other.unwrap_or(""))),
        };
        let proto = words.next().and_then(Proto::parse).ok_or_else(|| String::from("протокол: tcp, udp или any"))?;
        let ports = words.next().ok_or_else(|| String::from("нет порта"))?;
        let (low, high) = match ports.split_once('-') {
            Some((a, b)) => (a.parse::<u16>().ok(), b.parse::<u16>().ok()),
            None => (ports.parse::<u16>().ok(), ports.parse::<u16>().ok()),
        };
        let (Some(low), Some(high)) = (low, high) else {
            return Err(format!("порт '{ports}': число 1-65535 или диапазон 100-200"));
        };
        if low == 0 || high < low {
            return Err(format!("порт '{ports}': число 1-65535 или диапазон 100-200"));
        }
        let mut from = Source::Any;
        if let Some(&word) = words.peek() {
            if !matches!(word, "on" | "off") {
                from = Source::parse(&word.to_ascii_lowercase()).ok_or_else(|| format!("откуда '{word}': any, lan или адрес A.B.C.D[/N]"))?;
                words.next();
            }
        }
        let mut on = true;
        if let Some(&word) = words.peek() {
            if matches!(word, "on" | "off") {
                on = word == "on";
                words.next();
            }
        }
        let name: Vec<&str> = words.collect();
        let name = name.join(" ").chars().filter(|ch| !ch.is_control()).take(48).collect();
        Ok(Self { allow, proto, low, high, from, on, name, hits: 0 })
    }

    fn ports(&self) -> String {
        if self.low == self.high { format!("{}", self.low) } else { format!("{}-{}", self.low, self.high) }
    }

    /// Правило словами - для карточки UAC.
    fn words(&self) -> String {
        let from = match self.from {
            Source::Any => String::from("откуда угодно"),
            Source::Lan => String::from("из своей сети"),
            Source::Net(..) => format!("с {}", self.from.text()),
        };
        let proto = match self.proto {
            Proto::Tcp => "TCP",
            Proto::Udp => "UDP",
            Proto::Any => "TCP и UDP",
        };
        let name = if self.name.is_empty() { String::new() } else { format!(" «{}»", self.name) };
        format!("{} {proto}, порт {}, {from}{name}", if self.allow { "разрешить" } else { "запретить" }, self.ports())
    }

    /// Строка файла (и вывода `netfw`) без счётчика.
    #[must_use]
    pub fn line(&self) -> String {
        let mut out = format!(
            "{} {} {} {} {}",
            if self.allow { "allow" } else { "deny" },
            self.proto.word(),
            self.ports(),
            self.from.text(),
            if self.on { "on" } else { "off" }
        );
        if !self.name.is_empty() {
            out.push(' ');
            out.push_str(&self.name);
        }
        out
    }

    fn matches(&self, proto: Proto, port: u16, from: Ipv4, ours: Ipv4, mask: Ipv4) -> bool {
        self.on && self.proto.covers(proto) && (self.low..=self.high).contains(&port) && self.from.covers(from, ours, mask)
    }
}

/// Системная служба с портом: имя, порт, включена ли в своём файле.
#[derive(Clone, Copy)]
pub struct Service {
    pub name: &'static str,
    pub port: u16,
    pub enabled: bool,
}

struct State {
    on: bool,
    public: bool,
    rules: Vec<Rule>,
    services: [Service; 2],
    dropped: u64,
    logged: u64,
}

static STATE: SpinLock<State> = SpinLock::new(State {
    on: true,
    public: false,
    rules: Vec::new(),
    services: [
        Service { name: "rdp", port: 3389, enabled: false },
        Service { name: "ssh", port: 22, enabled: true },
    ],
    dropped: 0,
    logged: 0,
});

/// Кому мы писали по UDP: свой порт, собеседник и его порт, когда (мс).
#[derive(Clone, Copy)]
struct Flow {
    port: u16,
    peer: Ipv4,
    peer_port: u16,
    at: u64,
}

/// Сколько разговоров UDP помнить; вытесняется самый давний.
const FLOWS: usize = 64;
/// Сколько после последней датаграммы ждать ответа (как у Windows, 2 мин).
const FLOW_MS: u64 = 120_000;

static TALKS: SpinLock<[Flow; FLOWS]> = SpinLock::new([Flow { port: 0, peer: Ipv4(0), peer_port: 0, at: 0 }; FLOWS]);

/// Ушла датаграмма UDP: ответ на неё — не непрошеное входящее.
pub fn note_sent(port: u16, peer: Ipv4, peer_port: u16) {
    let now = crate::time::uptime_ms();
    let mut talks = TALKS.lock();
    let mut oldest = 0;
    for index in 0..FLOWS {
        let flow = talks[index];
        if flow.port == port && flow.peer == peer && flow.peer_port == peer_port {
            talks[index].at = now;
            return;
        }
        if flow.at < talks[oldest].at {
            oldest = index;
        }
    }
    talks[oldest] = Flow { port, peer, peer_port, at: now };
}

/// Ответ ли это на нашу датаграмму. Мы писали «всем» (DHCP, поиск в сети) —
/// ответить может любой, с того же порта.
fn answers(port: u16, from: Ipv4, from_port: u16, mask: Ipv4) -> bool {
    let now = crate::time::uptime_ms();
    let mut talks = TALKS.lock();
    for flow in talks.iter_mut() {
        if flow.port != port || flow.port == 0 || flow.peer_port != from_port || now.saturating_sub(flow.at) > FLOW_MS {
            continue;
        }
        let to_all = flow.peer.is_broadcast()
            || flow.peer.to_bytes()[0] & 0xF0 == 224
            || (!mask.is_unspecified() && flow.peer.0 | mask.0 == u32::MAX);
        if flow.peer == from {
            flow.at = now;
            return true;
        }
        if to_all {
            return true;
        }
    }
    false
}

/// Пустить ли входящее: `SYN` (TCP) или датаграмму (UDP) от `from`:`from_port`
/// к порту `port`. Вызывается на пути пакета под замком интерфейса: только
/// память, строки — лишь для отброшенного.
pub fn admits(proto: Proto, port: u16, from: Ipv4, from_port: u16, ours: Ipv4, mask: Ipv4) -> bool {
    if from.is_loopback() || (from == ours && !ours.is_unspecified()) {
        return true;
    }
    if proto == Proto::Udp && answers(port, from, from_port, mask) {
        return true;
    }
    let mut state = STATE.lock();
    if !state.on {
        return true;
    }
    let mut verdict: Option<(bool, usize)> = None;
    for (index, rule) in state.rules.iter().enumerate() {
        if rule.matches(proto, port, from, ours, mask) {
            if !rule.allow {
                verdict = Some((false, index));
                break;
            }
            if verdict.is_none() {
                verdict = Some((true, index));
            }
        }
    }
    let pass = match verdict {
        Some((pass, index)) => {
            state.rules[index].hits += 1;
            pass
        }
        None if proto == Proto::Tcp && state.services.iter().any(|s| s.enabled && s.port == port) => true,
        None => !state.public,
    };
    if !pass {
        state.dropped += 1;
        state.logged += 1;
        // Первые 20 отказов и дальше каждый сотый: строка для стенда и
        // журнала событий, но не поток на каждый пакет сканера.
        if state.logged <= 20 || state.logged % 100 == 0 {
            drop(state);
            let why = verdict.map_or_else(|| String::from("public profile"), |(_, index)| format!("rule #{}", index + 1));
            crate::kprintln!("  netfw       : dropped {} {from} -> port {port} ({why})", proto.word());
        }
    }
    pass
}

/// Ключ `key=` файла службы.
fn service_value(file: &str, key: &str) -> Option<String> {
    let text = crate::config::text(file, 4096);
    text.lines().map(str::trim).find_map(|line| line.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')).map(|v| v.trim().to_string()))
}

/// Перечитать порты и включённость служб (`/etc/rdp.cfg`, `/etc/sshd.cfg`).
pub fn refresh_services() {
    let rdp_on = service_value("rdp.cfg", "enabled").is_some_and(|v| matches!(v.as_str(), "1" | "yes" | "on"));
    let rdp_port = service_value("rdp.cfg", "port").and_then(|v| v.parse::<u16>().ok()).filter(|p| *p > 0).unwrap_or(3389);
    // sshd: нет файла или `enabled=1` — служит (как в `sshd.rs`).
    let ssh_on = !service_value("sshd.cfg", "enabled").is_some_and(|v| matches!(v.as_str(), "0" | "no" | "off"));
    let ssh_port = service_value("sshd.cfg", "port").and_then(|v| v.parse::<u16>().ok()).filter(|p| *p > 0).unwrap_or(22);
    let mut state = STATE.lock();
    state.services[0] = Service { name: "rdp", port: rdp_port, enabled: rdp_on };
    state.services[1] = Service { name: "ssh", port: ssh_port, enabled: ssh_on };
}

/// Прочитать `/etc/firewall.cfg` (при загрузке и по `netfw reload`).
pub fn load() {
    let text = crate::config::text(CONFIG, 16 * 1024);
    let mut on = true;
    let mut public = false;
    let mut rules = Vec::new();
    let mut bad = 0usize;
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("enabled=") {
            on = !matches!(v.trim(), "0" | "no" | "off");
        } else if let Some(v) = line.strip_prefix("profile=") {
            public = v.trim().eq_ignore_ascii_case("public");
        } else if let Some(v) = line.strip_prefix("rule=") {
            match Rule::parse(v) {
                Ok(rule) if rules.len() < MAX_RULES => rules.push(rule),
                _ => bad += 1,
            }
        }
    }
    let count = rules.len();
    {
        let mut state = STATE.lock();
        // Счётчики переживают перечитывание у тех же правил.
        for rule in &mut rules {
            if let Some(old) = state.rules.iter().find(|old| old.line() == rule.line()) {
                rule.hits = old.hits;
            }
        }
        state.on = on;
        state.public = public;
        state.rules = rules;
    }
    refresh_services();
    crate::kprintln!(
        "  netfw       : {}, profile {}, {count} rule(s){}",
        if on { "on" } else { "off" },
        if public { "public" } else { "private" },
        if bad > 0 { format!(", {bad} bad line(s) skipped") } else { String::new() }
    );
}

fn store() -> Result<(), String> {
    let (on, public, rules) = {
        let state = STATE.lock();
        (state.on, state.public, state.rules.iter().map(Rule::line).collect::<Vec<_>>())
    };
    let mut text = String::from(
        "# Сетевой фильтр входящих FossAi (netfw, «Панель управления › Сетевой фильтр»).\n\
         # rule=allow|deny tcp|udp|any ПОРТ[-ПОРТ] any|lan|АДРЕС[/N] on|off [имя]\n",
    );
    text.push_str(&format!("enabled={}\nprofile={}\n", u8::from(on), if public { "public" } else { "private" }));
    for rule in rules {
        text.push_str("rule=");
        text.push_str(&rule);
        text.push('\n');
    }
    crate::config::write(CONFIG, &text).map_err(|err| format!("не удалось сохранить /etc/{CONFIG}: {err}"))
}

/// Только посмотреть: `netfw`, `netfw show` — каждому.
#[must_use]
pub fn is_read_only(command: &str) -> bool {
    matches!(command.split_whitespace().collect::<Vec<_>>().as_slice(), ["netfw"] | ["netfw", "show"])
}

/// Изменение: спрашивается окном UAC (у root тоже — программа не открывает
/// порт сама).
#[must_use]
pub fn is_change(command: &str) -> bool {
    let mut words = command.split_whitespace();
    words.next() == Some("netfw") && words.next().is_some_and(|w| w != "show")
}

/// Строка карточки UAC.
#[must_use]
pub fn describe(command: &str) -> Option<String> {
    let mut words = command.split_whitespace();
    if words.next() != Some("netfw") {
        return None;
    }
    let rest: Vec<&str> = words.collect();
    Some(match rest.as_slice() {
        ["on"] => String::from("Сетевой фильтр: включить"),
        ["off"] => String::from("Сетевой фильтр: выключить — все слушающие порты станут доступны из сети"),
        ["profile", "public"] => String::from("Сетевой фильтр: профиль «Общественная сеть» (входящие TCP только к включённым службам и по правилам)"),
        ["profile", _] => String::from("Сетевой фильтр: профиль «Частная сеть»"),
        ["add", rule @ ..] => {
            let text = rule.join(" ");
            format!("Сетевой фильтр: новое правило - {}", Rule::parse(&text).map_or(text, |rule| rule.words()))
        }
        ["del", n] => format!("Сетевой фильтр: удалить правило №{n}{}", named(n)),
        ["enable", n] => format!("Сетевой фильтр: включить правило №{n}{}", named(n)),
        ["disable", n] => format!("Сетевой фильтр: выключить правило №{n}{}", named(n)),
        _ => String::from("Изменить сетевой фильтр"),
    })
}

/// Само правило — для карточки UAC: по одному номеру не понять, на что
/// соглашаешься.
fn named(n: &str) -> String {
    let state = STATE.lock();
    n.parse::<usize>().ok().and_then(|n| state.rules.get(n.checked_sub(1)?)).map_or_else(String::new, |rule| format!(" - {}", rule.words()))
}

/// Вывод `netfw show`: строки для оболочки и окна.
#[must_use]
pub fn show() -> Vec<String> {
    let state = STATE.lock();
    let mut out = Vec::new();
    out.push(format!("netfw {} profile {} dropped {}", if state.on { "on" } else { "off" }, if state.public { "public" } else { "private" }, state.dropped));
    for service in &state.services {
        out.push(format!("service {} tcp {} {}", service.name, service.port, if service.enabled { "enabled" } else { "disabled" }));
    }
    for (index, rule) in state.rules.iter().enumerate() {
        out.push(format!("rule {} hits {} {}", index + 1, rule.hits, rule.line()));
    }
    out
}

fn rule_index(word: &str) -> Result<usize, String> {
    let count = STATE.lock().rules.len();
    word.parse::<usize>().ok().filter(|n| (1..=count).contains(n)).map(|n| n - 1).ok_or_else(|| format!("нет правила №{word}"))
}

/// Команда оболочки `netfw …`: строки ответа (ошибка — `error …`).
pub fn command(argument: &str) -> Vec<String> {
    let words: Vec<&str> = argument.split_whitespace().collect();
    let before = {
        let state = STATE.lock();
        (state.on, state.public, state.rules.clone())
    };
    let result: Result<String, String> = (|| {
        let done = match words.as_slice() {
            [] | ["show"] => return Ok(String::new()),
            ["reload"] => {
                load();
                String::from("reloaded")
            }
            ["on"] | ["off"] => {
                STATE.lock().on = words[0] == "on";
                format!("filter {}", words[0])
            }
            ["profile", which @ ("public" | "private")] => {
                STATE.lock().public = *which == "public";
                format!("profile {which}")
            }
            ["add", ..] => {
                let rule = Rule::parse(&words[1..].join(" "))?;
                let mut state = STATE.lock();
                if state.rules.len() >= MAX_RULES {
                    return Err(format!("правил уже {MAX_RULES}"));
                }
                let line = rule.line();
                state.rules.push(rule);
                format!("rule {} added: {line}", state.rules.len())
            }
            ["del", n] => {
                let index = rule_index(n)?;
                let rule = STATE.lock().rules.remove(index);
                format!("rule {n} deleted: {}", rule.line())
            }
            ["enable" | "disable", n] => {
                let index = rule_index(n)?;
                let mut state = STATE.lock();
                state.rules[index].on = words[0] == "enable";
                format!("rule {n} {}: {}", if words[0] == "enable" { "enabled" } else { "disabled" }, state.rules[index].line())
            }
            _ => return Err(String::from("usage: netfw [show|on|off|reload|profile private|public|add allow|deny tcp|udp|any PORT[-PORT] [any|lan|ADDR[/N]] [on|off] [name]|del N|enable N|disable N]")),
        };
        if words.first() != Some(&"reload") {
            if let Err(why) = store() {
                // Не записалось — и не действует: после перезагрузки правила
                // были бы другими, чем видел человек.
                let mut state = STATE.lock();
                (state.on, state.public, state.rules) = before;
                return Err(why);
            }
        }
        Ok(done)
    })();
    let mut out = Vec::new();
    match result {
        Ok(done) if done.is_empty() => {}
        Ok(done) => {
            crate::kprintln!("  netfw       : {done}");
            out.push(format!("netfw: {done}"));
        }
        Err(why) => {
            out.push(format!("error {why}"));
            return out;
        }
    }
    out.extend(show());
    out
}
