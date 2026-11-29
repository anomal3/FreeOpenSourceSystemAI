//! `bugreport` — error reports and the hardware profile, to the open bug
//! tracker (29.11).
//!
//! ```text
//!   bugreport                 the service (`/etc/services`): what `boot` does
//!   bugreport boot            if diagnostics=on: hardware profile once per
//!                             version, the dump of a kernel panic, the queue;
//!                             then watch the kernel log for crashed programs
//!   bugreport hw              send the hardware profile now
//!   bugreport panic           send /var/crash/panic.txt (then .sent)
//!   bugreport crash <line>    send one crash line of the log
//!   bugreport manual <text>   send a report written by a person
//!   bugreport report          Settings' "send now": the panic, if unsent,
//!                             and the recent crashes of programs
//!   bugreport ping            a test report: the tracker answers, keeps nothing
//!   bugreport show [kind]     print the JSON that would be sent, send nothing
//!   bugreport flush           send what waits in /var/spool/bugreport
//! ```
//!
//! # Where to and why there
//!
//! `https://game.blueboxproduction.ru/bugs/api/report`, a small service of our
//! own with an open web page of every report. GitHub Issues would need a token,
//! and a token in an open image is everybody's token. The address comes from
//! `bugreport.cfg` (`/etc` first, then the image defaults), `server=` lines
//! tried in order; https uses the roots of `ca.pem`, as `sysupdate` does.
//!
//! # Who decides
//!
//! The person: `/etc/privacy.cfg` `diagnostics=on|off` (the OOBE asks,
//! "Settings → Privacy" changes it). No file means off. The service sends
//! nothing on its own while it is off; a command typed or a button pressed by
//! the person sends what was asked.
//!
//! # What is never sent
//!
//! Names of people and files, addresses, serial numbers. The hardware profile
//! is the model of each part (`hwprofile` of the kernel leaves out SMBIOS
//! serials, the UUID and the EDID serial), the MAC address only as its vendor
//! prefix, paths of programs under `/home` as "user program". The install id
//! is random, made once, and says only "these reports came from one machine".
//!
//! # What was sent
//!
//! `/var/log/bugreport.log`: when, what kind, the id the tracker gave and the
//! JSON itself (a panic dump by its size). "Settings → Privacy → View sent
//! data" opens it. Without a network a report waits in `/var/spool/bugreport`.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use user_progs::{Args, close, config_path, exit, http, kernel_command, open, open_write, println, read, write};

const CONFIG: &str = "bugreport.cfg";
const CA: &str = "ca.pem";
const PRIVACY: &str = "/etc/privacy.cfg";
const LIB_DIR: &str = "/var/lib/bugreport";
const ID_FILE: &str = "/var/lib/bugreport/id";
const HW_SENT: &str = "/var/lib/bugreport/hw-sent";
const WATCH_STAMP: &str = "/var/lib/bugreport/watch";
const SPOOL: &str = "/var/spool/bugreport";
const LOG: &str = "/var/log/bugreport.log";
const PANIC: &str = "/var/crash/panic.txt";
const PANIC_SENT: &str = "/var/crash/panic.sent";

/// The server's limit is 512 KiB; the dump is cut to leave room for the rest.
const DUMP_MAX: usize = 400 * 1024;
/// The log of what was sent keeps its tail.
const LOG_MAX: usize = 256 * 1024;
/// Crash reports per boot at most: a program crashing in a loop is one
/// problem, not a hundred reports.
const CRASHES_PER_BOOT: usize = 10;
/// How often the service looks at the log.
const WATCH_MS: u64 = 5_000;

#[cfg(target_arch = "x86_64")]
const ARCH: &str = "x86_64";
#[cfg(target_arch = "aarch64")]
const ARCH: &str = "aarch64";

// TLS state lives in statics, as in `sysupdate`: it is sixty kilobytes and
// the stack is sixty-four.
static mut TLS_IO: tls::Buffers = tls::Buffers::new();
static mut CA_TEXT: [u8; 16 * 1024] = [0; 16 * 1024];
static mut CA_DER: [u8; 12 * 1024] = [0; 12 * 1024];
static mut WIRE: [u8; 4 * 1024] = [0; 4 * 1024];
static mut BODY: [u8; 8 * 1024] = [0; 8 * 1024];

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: (argc, argv) come from the kernel as they are.
    let args = unsafe { Args::new(argc, argv) };
    let rest = |from: usize| -> String {
        let mut words = Vec::new();
        for index in from..args.len() {
            if let Some(word) = args.get(index) {
                words.push(word.to_string());
            }
        }
        words.join(" ")
    };
    let code = match args.get(1).unwrap_or("boot") {
        "boot" => boot(),
        "hw" => send_now(&report(Kind::Hardware, None)),
        "panic" => send_panic(),
        "crash" => {
            let line = rest(2);
            if line.is_empty() {
                usage()
            } else {
                send_now(&report(Kind::Crash, Some(&line)))
            }
        }
        "manual" => {
            let text = rest(2);
            if text.trim().is_empty() {
                usage()
            } else {
                send_now(&report(Kind::Manual, Some(&text)))
            }
        }
        "report" => report_now(),
        "ping" => ping(),
        "show" => show(args.get(2).unwrap_or("hw")),
        "flush" => {
            let (sent, left) = flush();
            println(&format!("bugreport: queue flushed, {sent} sent, {left} waiting"));
            0
        }
        _ => usage(),
    };
    exit(code);
}

/// The whole road to the tracker (DNS, TLS, POST, the answer) with a report
/// the tracker checks and does not keep (`"test": true`, answered with 202).
fn ping() -> i64 {
    let mut probe = report(Kind::Hardware, None);
    probe.json.insert_str(1, "\n\"test\":true,");
    match post(&probe.json) {
        Outcome::Sent(answer) => {
            println(&format!("bugreport: the tracker answered ({answer}); a test report, not stored"));
            0
        }
        Outcome::Refused(code) => {
            println(&format!("bugreport: the tracker refused the test report ({code})"));
            1
        }
        Outcome::Offline | Outcome::Later => {
            println("bugreport: no answer from the tracker");
            1
        }
    }
}

/// "Settings → Privacy → Send a report now": the unsent panic dump, if any,
/// and a report with the hardware and the recent crashes of programs.
fn report_now() -> i64 {
    if read_text(PANIC, 16).is_some() {
        let _ = send_panic();
    }
    let mut crashes = kernel_lines("dmesg crashed");
    crashes.extend(kernel_lines("dmesg killed by"));
    crashes.retain(|line| line.contains("crashed:") || line.contains("killed by"));
    let skip = crashes.len().saturating_sub(20);
    let mut text = String::from("Отчёт отправлен из «Параметры → Конфиденциальность».");
    if crashes.is_empty() {
        text.push_str("\nСбоев программ в журнале этой загрузки нет.");
    } else {
        text.push_str("\nПоследние сбои программ:");
        for line in &crashes[skip..] {
            text.push('\n');
            text.push_str(&scrub(line));
        }
    }
    send_now(&report(Kind::Manual, Some(&text)))
}

fn usage() -> i64 {
    println("usage: bugreport [boot] | hw | panic | crash <line> | manual <text> | report | ping | show [hw|panic|crash|manual] | flush");
    println("  reports go to the server= of /etc/bugreport.cfg (or the image defaults)");
    2
}

// ── Reports ──────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Hardware,
    Crash,
    Panic,
    Manual,
}

impl Kind {
    const fn name(self) -> &'static str {
        match self {
            Self::Hardware => "hardware",
            Self::Crash => "crash",
            Self::Panic => "panic",
            Self::Manual => "manual",
        }
    }
}

/// A report ready to go: its kind and title (for the log) and the JSON.
struct Report {
    kind: Kind,
    title: String,
    json: String,
    /// Bytes of dump in the JSON (shown in the log instead of the dump).
    dump_len: usize,
}

/// Build a report. `detail` is the crash line or the person's text.
fn report(kind: Kind, detail: Option<&str>) -> Report {
    let os = os_info();
    let (title, text, dump) = match kind {
        Kind::Hardware => (format!("hardware profile {} {}", os.version, ARCH), String::new(), None),
        Kind::Crash => {
            let line = detail.unwrap_or("");
            (crash_title(line), scrub(line), None)
        }
        Kind::Manual => {
            let text = detail.unwrap_or("");
            let first = text.lines().next().unwrap_or("").chars().take(120).collect::<String>();
            (format!("manual: {first}"), text.to_string(), None)
        }
        Kind::Panic => match read_text(PANIC, DUMP_MAX) {
            Some(dump) => {
                let field = |key: &str| {
                    dump.lines()
                        .take_while(|line| !line.trim().is_empty())
                        .find_map(|line| line.split_once(':').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_string()))
                        .unwrap_or_default()
                };
                let reason = field("reason");
                let location = field("location");
                let code = field("code");
                let title = match (location.is_empty(), reason.is_empty()) {
                    (false, false) => format!("panic at {}: {}", strip_numbers(&location), strip_addresses(&reason)),
                    (true, false) => format!("panic: {}", strip_addresses(&reason)),
                    _ => String::from("panic: reason unknown"),
                };
                let text = format!("reason: {reason}\nlocation: {location}\ncode: {code}");
                (title, text, Some(scrub(&dump)))
            }
            None => (String::from("panic: no dump"), String::from("bugreport show panic: /var/crash/panic.txt does not exist"), None),
        },
    };

    let mut j = Json::new();
    j.open();
    j.num("schema", 1);
    j.str("kind", kind.name());
    j.str("install", &install_id());
    j.key("os");
    j.open();
    j.str("version", &os.version);
    j.str("build", &os.build);
    j.str("edition", &os.edition);
    j.str("arch", ARCH);
    j.close();
    j.str("title", &title);
    j.str("text", &text);
    j.key("hardware");
    hardware(&mut j);
    j.key("components");
    j.array_open();
    for component in &os.components {
        j.item_str(component);
    }
    j.array_close();
    let dump_len = dump.as_ref().map_or(0, String::len);
    if let Some(dump) = &dump {
        j.str("dump", dump);
    }
    j.close();
    Report { kind, title, json: j.out, dump_len }
}

struct Os {
    version: String,
    build: String,
    edition: String,
    components: Vec<String>,
}

/// Version from the kernel (`FossAi 0.9.1154 x86_64`: version and build
/// number in one), edition and components from the installer's
/// `/etc/install.cfg` (a live system has none).
fn os_info() -> Os {
    let full = kernel_lines("version")
        .into_iter()
        .find_map(|line| line.strip_prefix("FossAi ").and_then(|rest| rest.split_whitespace().next()).map(String::from))
        .or_else(|| read_text("/os-release", 4096)?.lines().find_map(|line| line.trim().strip_prefix("version=").map(|v| v.trim().to_string())))
        .unwrap_or_else(|| String::from("unknown"));
    // `0.9.1154`: the third number is the build when the kernel knows it.
    let build = full.rsplit('.').next().filter(|_| full.matches('.').count() >= 2).unwrap_or("").to_string();
    let mut edition = String::new();
    let mut components = Vec::new();
    let install = read_text("/etc/install.cfg", 8 * 1024).unwrap_or_default();
    for line in install.lines().map(str::trim).filter(|line| !line.starts_with('#')) {
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        if key == "edition" {
            edition = value.to_string();
        } else if key.contains("component") {
            for item in value.split([',', ' ']).map(str::trim).filter(|item| !item.is_empty()) {
                components.push(item.to_string());
            }
        }
    }
    if edition.is_empty() {
        edition = String::from(if install.is_empty() { "live" } else { "unknown" });
    }
    Os { version: full, build, edition, components }
}

/// The hardware object: the kernel's profile and its device census.
fn hardware(j: &mut Json) {
    let profile = kernel_lines("hwprofile");
    let get = |key: &str| -> String {
        profile.iter().find_map(|line| line.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v.to_string())).unwrap_or_default()
    };
    let all = |key: &str| -> Vec<String> {
        profile.iter().filter_map(|line| line.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v.to_string())).collect()
    };
    j.open();
    j.key("cpu");
    j.open();
    j.str("model", &get("cpu.model"));
    j.str("smbios", &get("cpu.smbios"));
    j.num("count", get("cpu.count").parse().unwrap_or(0));
    j.close();
    j.num("memory_mib", get("memory.mib").parse().unwrap_or(0));
    j.key("memory_modules");
    j.array_open();
    for module in all("memory.module") {
        j.item_str(&module);
    }
    j.array_close();
    for (name, prefix) in [("board", "board"), ("system", "system"), ("bios", "bios")] {
        j.key(name);
        j.open();
        let mut any = false;
        for line in &profile {
            if let Some((key, value)) = line.split_once('=') {
                if let Some(field) = key.strip_prefix(prefix).and_then(|rest| rest.strip_prefix('.')) {
                    j.str(field, value);
                    any = true;
                }
            }
        }
        if !any {
            j.str("vendor", "unknown");
        }
        j.close();
    }
    j.key("monitors");
    j.array_open();
    for monitor in all("monitor") {
        j.item_str(&monitor);
    }
    j.array_close();
    j.str("screen", &get("screen"));
    j.str("display_driver", &get("display.driver"));

    // The census: buses as the kernel names them, no places that would say
    // more than the model (USB ports and PCI addresses are fine: they are
    // the board's, not the person's).
    let census = call_text(user_progs::devices, 32 * 1024);
    for (bus, key) in [("pci", "pci"), ("usb", "usb"), ("disk", "disks")] {
        j.key(key);
        j.array_open();
        for line in census.lines().filter(|line| line.split('\t').next() == Some(bus)) {
            let fields: Vec<&str> = line.split('\t').collect();
            let field = |index: usize| fields.get(index).copied().unwrap_or("");
            j.item_open();
            match bus {
                "pci" => {
                    j.str("address", field(1));
                    j.str("id", field(2));
                    j.str("class", field(3));
                    j.str("driver", field(4));
                    j.str("state", field(5));
                }
                "usb" => {
                    j.str("id", field(2));
                    j.str("kind", field(3));
                    j.str("driver", field(4));
                }
                _ => {
                    j.str("kind", field(4));
                    j.str("size", field(2));
                }
            }
            j.close();
        }
        j.array_close();
    }
    // The network card: only the vendor half of its address.
    let mut net = user_progs::NetInfo::default();
    if user_progs::netinfo(&mut net) >= 0 && net.present != 0 {
        let m = net.mac;
        j.str("network_oui", &format!("{:02x}:{:02x}:{:02x}:xx:xx:xx", m[0], m[1], m[2]));
    }
    j.close();
}

/// Title of a crash line: the program and what happened, without the
/// addresses, process and task numbers that make every crash unique.
fn crash_title(line: &str) -> String {
    let body = line.trim();
    // `  linux       : <who> crashed: ...` / `  user        : killed by ...`
    let body = body.split_once(" : ").map_or(body, |(_, rest)| rest).trim();
    let mut title = strip_addresses(&strip_numbers(body));
    if let Some(task) = line.rsplit_once("task ").and_then(|(_, n)| n.trim().parse::<u64>().ok()) {
        if let Some(program) = task_program(task) {
            title = format!("{program}: {title}");
        }
    }
    title.chars().take(200).collect()
}

/// Program of a task by its number, as the base name only; programs of a
/// person (under `/home`) are not named.
fn task_program(task: u64) -> Option<String> {
    let text = call_text(user_progs::tasks, 64 * 1024);
    let line = text.lines().find(|line| line.split('\t').next().and_then(|id| id.trim().parse::<u64>().ok()) == Some(task))?;
    let exec = line.split('\t').nth(6)?.trim();
    if exec.is_empty() {
        return None;
    }
    if exec.starts_with("/home") || exec.starts_with("/root") {
        return Some(String::from("user program"));
    }
    Some(exec.rsplit('/').next().unwrap_or(exec).to_string())
}

/// `0x1234abcd` → `0x?`.
fn strip_addresses(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("0x") {
        out.push_str(&rest[..at]);
        out.push_str("0x?");
        rest = rest[at + 2..].trim_start_matches(|c: char| c.is_ascii_hexdigit());
    }
    out.push_str(rest);
    out
}

/// Numbers after `#`, `task `, `pid ` and in `:line:column` go: they differ
/// from run to run of one and the same failure.
fn strip_numbers(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    let mut previous = ' ';
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() && (previous == '#' || out.ends_with("task ") || out.ends_with("pid ") || out.ends_with("process ")) {
            while chars.peek().is_some_and(char::is_ascii_digit) {
                chars.next();
            }
            out.push('N');
            previous = 'N';
            continue;
        }
        out.push(c);
        previous = c;
    }
    out
}

/// Remove what could name a person from free text: paths under the home
/// folders (and the user name in them), IPv4 addresses.
fn scrub(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let mut words = Vec::new();
        for word in line.split(' ') {
            words.push(scrub_word(word));
        }
        out.push_str(&words.join(" "));
    }
    out
}

fn scrub_word(word: &str) -> String {
    for home in ["/home/", "/Users/"] {
        // The user name and everything under it - file names included.
        if let Some(at) = word.find(home) {
            return format!("{}{home}<user>/…", &word[..at]);
        }
    }
    if looks_like_ipv4(word.trim_matches(|c: char| !c.is_ascii_digit() && c != '.')) {
        return String::from("<address>");
    }
    word.to_string()
}

fn looks_like_ipv4(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 4 && parts.iter().all(|part| !part.is_empty() && part.len() <= 3 && part.parse::<u16>().is_ok_and(|n| n < 256))
}

// ── Sending ──────────────────────────────────────────────────────────────────

enum Outcome {
    /// The tracker took it: its answer (`id`, `url`).
    Sent(String),
    /// Nobody answered: keep it for later.
    Offline,
    /// The tracker said no (too big, malformed): keep it out of the queue.
    Refused(u16),
    /// Too many reports from this address for now: keep it for later.
    Later,
}

/// Send now; without a network or on "later", into the queue.
fn send_now(report: &Report) -> i64 {
    match post(&report.json) {
        Outcome::Sent(answer) => {
            println(&format!("bugreport: sent {} '{}' ({answer})", report.kind.name(), report.title));
            log_sent(report, &answer);
            let _ = flush();
            0
        }
        Outcome::Refused(code) => {
            println(&format!("bugreport: the tracker refused the {} report ({code})", report.kind.name()));
            1
        }
        Outcome::Offline | Outcome::Later => {
            let path = enqueue(report);
            println(&format!("bugreport: no answer from the tracker; queued {} '{}' as {path}", report.kind.name(), report.title));
            0
        }
    }
}

fn send_panic() -> i64 {
    if read_text(PANIC, 16).is_none() {
        println("bugreport: no /var/crash/panic.txt, nothing to send");
        return 1;
    }
    let code = send_now(&report(Kind::Panic, None));
    if code == 0 {
        let _ = user_progs::remove(PANIC_SENT);
        let _ = user_progs::rename(PANIC, PANIC_SENT);
    }
    code
}

/// POST the JSON to each server in turn.
fn post(json: &str) -> Outcome {
    let servers = servers();
    if servers.is_empty() {
        println("bugreport: no server= in bugreport.cfg");
        return Outcome::Offline;
    }
    let mut trust = trust();
    for base in servers {
        let url = format!("{base}api/report");
        let secure = url.starts_with("https://");
        if secure && trust.is_none() {
            println(&format!("bugreport: {url}: no ca.pem, https skipped"));
            continue;
        }
        let mut answer = vec![0u8; 2048];
        // SAFETY: the statics belong to this single-threaded program.
        let (wire, body) = unsafe { (&mut *core::ptr::addr_of_mut!(WIRE), &mut *core::ptr::addr_of_mut!(BODY)) };
        let mut io = http::Buffers { wire, body };
        let result = http::post(&url, "application/json", json.as_bytes(), if secure { trust.as_mut() } else { None }, &mut io, &mut answer);
        match result {
            Ok(response) if matches!(response.status, 200 | 201 | 202) => {
                let text = String::from_utf8_lossy(&answer[..response.length as usize]).to_string();
                return Outcome::Sent(answer_summary(&text));
            }
            Ok(response) if response.status == 429 || response.status >= 500 => {
                println(&format!("bugreport: {url}: {} (later)", response.status));
                if response.status == 429 {
                    return Outcome::Later;
                }
            }
            Ok(response) => {
                println(&format!("bugreport: {url}: refused with {}", response.status));
                return Outcome::Refused(response.status);
            }
            Err(err) => println(&format!("bugreport: {url}: {}", err.text())),
        }
    }
    Outcome::Offline
}

/// `{"id":12,"group":"ab..","url":"..."}` → `id 12, https://...`.
fn answer_summary(text: &str) -> String {
    let id = text.split_once("\"id\"").and_then(|(_, rest)| {
        let rest = rest.trim_start().strip_prefix(':')?.trim_start();
        Some(rest.chars().take_while(char::is_ascii_digit).collect::<String>())
    });
    let url = text.split_once("\"url\"").and_then(|(_, rest)| {
        let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        Some(rest.split('"').next()?.to_string())
    });
    match (id, url) {
        (Some(id), Some(url)) => format!("id {id}, {url}"),
        (Some(id), None) => format!("id {id}"),
        _ => String::from("accepted"),
    }
}

/// The tracker when no `bugreport.cfg` is found (a system installed before
/// the file existed): the same two lines as the image default.
const DEFAULT_SERVERS: &str = "server=https://game.blueboxproduction.ru/bugs/\nserver=http://game.blueboxproduction.ru/bugs/\n";

fn servers() -> Vec<String> {
    let text = config_path(CONFIG)
        .and_then(|path| read_text(path.as_str(), 8 * 1024))
        .unwrap_or_else(|| String::from(DEFAULT_SERVERS));
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.strip_prefix("server=").map(str::trim))
        .filter(|value| value.starts_with("http://") || value.starts_with("https://"))
        .map(|value| if value.ends_with('/') { value.to_string() } else { format!("{value}/") })
        .collect()
}

fn trust() -> Option<http::Trust<'static>> {
    let path = config_path(CA)?;
    let fd = open(path.as_str());
    if fd < 0 {
        return None;
    }
    // SAFETY: the statics belong to this single-threaded program.
    let text_buffer = unsafe { &mut *core::ptr::addr_of_mut!(CA_TEXT) };
    let got = read(fd, text_buffer);
    close(fd);
    let text = core::str::from_utf8(&text_buffer[..got.max(0) as usize]).ok()?;
    // SAFETY: as above.
    let der = unsafe { &mut *core::ptr::addr_of_mut!(CA_DER) };
    let roots = x509::Store::parse_pem(text, der).ok().filter(|store| !store.is_empty())?;
    // SAFETY: as above.
    let buffers = unsafe { &mut *core::ptr::addr_of_mut!(TLS_IO) };
    Some(http::Trust { buffers, roots, now: user_progs::time_now() as i64 })
}

// ── Queue and log ────────────────────────────────────────────────────────────

fn enqueue(report: &Report) -> String {
    make_dirs();
    let mut bytes = [0u8; 4];
    let _ = user_progs::random(&mut bytes);
    let path = format!("{SPOOL}/{}-{:08x}-{}.json", user_progs::time_now(), u32::from_le_bytes(bytes), report.kind.name());
    if save(&path, report.json.as_bytes()).is_err() {
        println(&format!("bugreport: cannot write {path}"));
    }
    path
}

/// Send what waits. Returns (sent, still waiting).
fn flush() -> (usize, usize) {
    let mut names = list(SPOOL);
    names.sort();
    let mut sent = 0;
    let mut left = 0;
    let mut offline = false;
    for name in names.iter().filter(|name| name.ends_with(".json")) {
        if offline {
            left += 1;
            continue;
        }
        let path = format!("{SPOOL}/{name}");
        let Some(json) = read_text(&path, 1024 * 1024) else { continue };
        let kind = [Kind::Hardware, Kind::Crash, Kind::Panic, Kind::Manual]
            .into_iter()
            .find(|kind| json.contains(&format!("\"kind\":\"{}\"", kind.name())))
            .unwrap_or(Kind::Manual);
        let title = json
            .split_once("\"title\":\"")
            .and_then(|(_, rest)| rest.split('"').next())
            .unwrap_or("")
            .to_string();
        let dump_len = json.split_once("\"dump\":\"").map_or(0, |(_, rest)| rest.len());
        let report = Report { kind, title, json, dump_len };
        match post(&report.json) {
            Outcome::Sent(answer) => {
                println(&format!("bugreport: queued {} '{}' sent ({answer})", kind.name(), report.title));
                log_sent(&report, &answer);
                let _ = user_progs::remove(&path);
                sent += 1;
            }
            Outcome::Refused(code) => {
                println(&format!("bugreport: queued {name} refused ({code}), dropped"));
                let _ = user_progs::remove(&path);
            }
            Outcome::Offline | Outcome::Later => {
                offline = true;
                left += 1;
            }
        }
    }
    (sent, left)
}

fn log_sent(report: &Report, answer: &str) {
    make_dirs();
    let old = read_text(LOG, LOG_MAX * 2).unwrap_or_default();
    let json = if report.dump_len > 0 {
        match report.json.split_once("\"dump\":\"") {
            Some((head, _)) => format!("{head}\"dump\":\"<{} bytes of the kernel's panic dump>\"}}", report.dump_len),
            None => report.json.clone(),
        }
    } else {
        report.json.clone()
    };
    let entry = format!(
        "==== {} · {} · {} · {answer}\n{json}\n\n",
        date_text(),
        report.kind.name(),
        report.title
    );
    let mut text = old + &entry;
    if text.len() > LOG_MAX {
        let mut cut = text.len() - LOG_MAX;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text = text[cut..].to_string();
    }
    let _ = save(LOG, text.as_bytes());
}

fn date_text() -> String {
    let lines = kernel_lines("date");
    lines.into_iter().next().unwrap_or_else(|| format!("unix {}", user_progs::time_now()))
}

fn make_dirs() {
    for dir in ["/var/lib", LIB_DIR, "/var/spool", SPOOL, "/var/log", "/var/crash"] {
        let _ = user_progs::mkdir(dir, 0o755);
    }
}

/// The install id: 128 random bits, made once.
fn install_id() -> String {
    if let Some(id) = read_text(ID_FILE, 64).map(|text| text.trim().to_string()).filter(|id| id.len() == 32) {
        return id;
    }
    let mut bytes = [0u8; 16];
    if !user_progs::random(&mut bytes) {
        return String::from("00000000000000000000000000000000");
    }
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    make_dirs();
    let _ = save(ID_FILE, id.as_bytes());
    id
}

// ── The service ──────────────────────────────────────────────────────────────

fn diagnostics_on() -> bool {
    read_text(PRIVACY, 4096).is_some_and(|text| {
        text.lines().any(|line| {
            line.trim().split_once('=').is_some_and(|(key, value)| key.trim() == "diagnostics" && matches!(value.trim(), "on" | "1" | "yes" | "true"))
        })
    })
}

fn boot() -> i64 {
    if !diagnostics_on() {
        println("bugreport: diagnostics are off (/etc/privacy.cfg); nothing is sent");
        return 0;
    }
    // One watcher: Settings start one when diagnostics are switched on, and
    // the service may already be running.
    let now = user_progs::time_now();
    if now > 0 {
        if let Some(stamp) = read_text(WATCH_STAMP, 32).and_then(|text| text.trim().parse::<u64>().ok()) {
            if stamp <= now && now - stamp < 20 {
                println("bugreport: a watcher is already running");
                return 0;
            }
        }
    }
    make_dirs();
    println("bugreport: diagnostics are on; watching for errors");
    // The network comes up a few seconds after the services start.
    wait_for_network(60_000);

    let version = os_info().version;
    let sent_for = read_text(HW_SENT, 256).map(|text| text.trim().to_string()).unwrap_or_default();
    if sent_for != version {
        let _ = send_now(&report(Kind::Hardware, None));
        let _ = save(HW_SENT, version.as_bytes());
    }
    if read_text(PANIC, 16).is_some() {
        let _ = send_panic();
    }
    let (sent, left) = flush();
    if sent + left > 0 {
        println(&format!("bugreport: queue: {sent} sent, {left} waiting"));
    }

    let mut previous: Vec<String> = Vec::new();
    let mut titles: Vec<String> = Vec::new();
    let mut last_flush = user_progs::uptime_ms();
    loop {
        if user_progs::time_now() > 0 {
            let _ = save(WATCH_STAMP, format!("{}", user_progs::time_now()).as_bytes());
        }
        if !diagnostics_on() {
            println("bugreport: diagnostics switched off; the watcher stops");
            let _ = user_progs::remove(WATCH_STAMP);
            return 0;
        }
        let mut current = kernel_lines("dmesg crashed");
        current.extend(kernel_lines("dmesg killed by"));
        current.retain(|line| line.contains("crashed:") || line.contains("killed by"));
        for line in fresh(&previous, &current) {
            if titles.len() >= CRASHES_PER_BOOT {
                break;
            }
            let report = report(Kind::Crash, Some(line));
            if titles.contains(&report.title) {
                continue;
            }
            titles.push(report.title.clone());
            let _ = send_now(&report);
        }
        previous = current;
        if user_progs::uptime_ms().saturating_sub(last_flush) > 60_000 {
            last_flush = user_progs::uptime_ms();
            if !list(SPOOL).is_empty() {
                let _ = flush();
            }
        }
        user_progs::sleep_ms(WATCH_MS);
    }
}

/// Lines of `current` that were not in `previous`: the log is a ring, so the
/// old lines leave from the front and the new ones come at the back.
fn fresh<'a>(previous: &[String], current: &'a [String]) -> Vec<&'a String> {
    let longest = previous.len().min(current.len());
    for overlap in (0..=longest).rev() {
        if previous[previous.len() - overlap..] == current[..overlap] {
            return current[overlap..].iter().collect();
        }
    }
    current.iter().collect()
}

fn wait_for_network(limit_ms: u64) {
    let start = user_progs::uptime_ms();
    loop {
        let mut net = user_progs::NetInfo::default();
        if user_progs::netinfo(&mut net) >= 0 && net.present != 0 && net.address != 0 {
            return;
        }
        if net.present == 0 || user_progs::uptime_ms().saturating_sub(start) > limit_ms {
            return;
        }
        user_progs::sleep_ms(1000);
    }
}

fn show(kind: &str) -> i64 {
    let kind = match kind {
        "hw" | "hardware" => Kind::Hardware,
        "panic" => Kind::Panic,
        "crash" => Kind::Crash,
        "manual" => Kind::Manual,
        _ => return usage(),
    };
    let sample = match kind {
        Kind::Crash => Some("  user        : killed by page fault at 0x0000000000401000 (address 0x0000000000000000), task 42"),
        Kind::Manual => Some("(your text)"),
        _ => None,
    };
    let report = report(kind, sample);
    println(&format!("bugreport: this {} report would be sent ({} bytes):", kind.name(), report.json.len()));
    for line in report.json.lines() {
        println(line);
    }
    println(&format!("bugreport: diagnostics are {}", if diagnostics_on() { "on" } else { "off" }));
    0
}

// ── JSON ─────────────────────────────────────────────────────────────────────

/// A JSON writer: objects one key per line (the report is read by people
/// too, in the log and in `show`).
struct Json {
    out: String,
    /// Whether the current object or array already has a member.
    first: Vec<bool>,
}

impl Json {
    fn new() -> Self {
        Self { out: String::new(), first: Vec::new() }
    }

    fn sep(&mut self) {
        if let Some(first) = self.first.last_mut() {
            if !*first {
                self.out.push(',');
            }
            *first = false;
            if self.first.len() <= 2 {
                self.out.push('\n');
            }
        }
    }

    fn key(&mut self, key: &str) {
        self.sep();
        escape(&mut self.out, key);
        self.out.push(':');
    }

    fn open(&mut self) {
        self.out.push('{');
        self.first.push(true);
    }

    fn item_open(&mut self) {
        self.sep();
        self.open();
    }

    fn close(&mut self) {
        self.first.pop();
        self.out.push('}');
    }

    fn array_open(&mut self) {
        self.out.push('[');
        self.first.push(true);
    }

    fn array_close(&mut self) {
        self.first.pop();
        self.out.push(']');
    }

    fn str(&mut self, key: &str, value: &str) {
        self.key(key);
        escape(&mut self.out, value);
    }

    fn num(&mut self, key: &str, value: u64) {
        self.key(key);
        self.out.push_str(&format!("{value}"));
    }

    fn item_str(&mut self, value: &str) {
        self.sep();
        escape(&mut self.out, value);
    }
}

fn escape(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

// ── Files ────────────────────────────────────────────────────────────────────

fn kernel_lines(line: &str) -> Vec<String> {
    let mut buffer = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let got = kernel_command(line, &mut buffer);
    if got <= 0 {
        return Vec::new();
    }
    String::from_utf8_lossy(&buffer[..got as usize]).lines().map(|line| line.trim().to_string()).filter(|line| !line.is_empty()).collect()
}

fn call_text(call: impl FnOnce(&mut [u8]) -> i64, size: usize) -> String {
    let mut buffer = vec![0u8; size];
    let got = call(&mut buffer);
    if got <= 0 {
        return String::new();
    }
    String::from_utf8_lossy(&buffer[..(got as usize).min(size)]).to_string()
}

fn read_text(path: &str, limit: usize) -> Option<String> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut buffer = vec![0u8; limit];
    let mut got = 0usize;
    while got < buffer.len() {
        let step = read(fd, &mut buffer[got..]);
        if step <= 0 {
            break;
        }
        got += step as usize;
    }
    close(fd);
    buffer.truncate(got);
    Some(String::from_utf8_lossy(&buffer).to_string())
}

fn save(path: &str, bytes: &[u8]) -> Result<(), i64> {
    let fd = open_write(path, true, true);
    if fd < 0 {
        return Err(fd);
    }
    let mut done = 0usize;
    while done < bytes.len() {
        let wrote = write(fd, &bytes[done..]);
        if wrote <= 0 {
            close(fd);
            return Err(wrote);
        }
        done += wrote as usize;
    }
    close(fd);
    Ok(())
}

fn list(path: &str) -> Vec<String> {
    let fd = open(path);
    if fd < 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut entry = user_progs::Dirent::default();
    while user_progs::readdir(fd, &mut entry) {
        let len = (entry.name_len as usize).min(entry.name.len());
        let name = String::from_utf8_lossy(&entry.name[..len]).to_string();
        if name != "." && name != ".." {
            out.push(name);
        }
    }
    close(fd);
    out
}
