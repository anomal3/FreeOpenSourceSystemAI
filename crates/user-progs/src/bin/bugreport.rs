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
//!   bugreport usb             a USB device was not recognised (14.12): the
//!                             USB log and failure details; sent if the
//!                             network works, always saved as a signed .fbr
//!                             to the Desktop and to a mounted USB stick
//! ```
//!
//! Manual and hardware reports carry `log` (14.12): the tail of the kernel
//! log, scrubbed, at most [`KLOG_MAX`] bytes. Without it a report from
//! "Settings → Privacy" told the developer nothing about what had happened.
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
//! # Machine id, dedup, rate limit (06.12)
//!
//! Every report carries `machine` (a GUID made once, MD5 over the computer
//! name, the first account name, the SMBIOS UUID and serials, the CPU model,
//! the PCI ids, the disks and the MAC: no password, no hash of one; the
//! lines themselves are never sent) and `hash` (MD5 of the report without
//! volatile parts: no times, no numbers of the crash lines, no dump). The
//! tracker keeps one record per (machine, hash). The button of Settings
//! (`report`) sends at most once an hour per machine and never the same
//! content twice; the answer for the person is `/var/lib/bugreport/ui`.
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
const MACHINE_FILE: &str = "/var/lib/bugreport/machine";
/// `<unix time> <content hash>` of the last report the tracker has.
const LAST_FILE: &str = "/var/lib/bugreport/last";
/// The same for the last `.fbr` file made on this machine.
const LAST_FILE_SAVED: &str = "/var/lib/bugreport/last-file";
/// What Settings shows (read by the kernel, `panicdump::bug_ui`).
const UI_FILE: &str = "/var/lib/bugreport/ui";
/// One report from the button per machine per hour.
const RATE_SECS: u64 = 3600;
const LOG: &str = "/var/log/bugreport.log";
const PANIC: &str = "/var/crash/panic.txt";
const PANIC_SENT: &str = "/var/crash/panic.sent";

/// The server's limit is 512 KiB; the dump is cut to leave room for the rest.
const DUMP_MAX: usize = 400 * 1024;
/// The log of what was sent keeps its tail.
const LOG_MAX: usize = 256 * 1024;
/// The kernel log a report carries (14.12). The kernel's ring is 32 KiB, so
/// this is a cap, not a target; the tracker clips stored text at 64 KiB.
const KLOG_MAX: usize = 256 * 1024;
/// `<unix time>` of the last USB report sent (its own gate, 14.12: the hour
/// of the Settings button must not block it).
const LAST_USB: &str = "/var/lib/bugreport/last-usb";
/// The USB report goes to the tracker at most this often; the file is
/// always written.
const USB_RATE_SECS: u64 = 60;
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
        // Report without a network (07.12): a signed .fbr file for the Desktop.
        "save" => save_file(args.get(2)),
        "usb" => usb_report(),
        "fbr-check" => fbr_check(args.get(2).unwrap_or("")),
        "fbr-hex" => fbr_hex(args.get(2).unwrap_or("")),
        "machineid" => {
            println(&machine_id());
            0
        }
        "selftest" => selftest(),
        // Test hook for the Settings scenario: write the state a result would.
        "uistate" => ui_test(args.get(2).unwrap_or("ok"), args.get(3).and_then(|n| n.parse().ok()).unwrap_or(42)),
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
        Outcome::Dup => {
            println("bugreport: the tracker already has it");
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
/// and a report with the hardware and the recent crashes of programs. At most
/// once an hour, never the same content twice; the answer for the person is
/// written to [`UI_FILE`] (Settings shows it and greys the button).
fn report_now() -> i64 {
    let started = user_progs::time_now();
    ui_write(true, started, 0, "", "");
    report_gated()
}

fn report_gated() -> i64 {
    if read_text(PANIC, 16).is_some() {
        let _ = send_panic();
    }
    let rep = settings_report();
    let now = user_progs::time_now();
    let (last_time, last_hash) = read_last();
    let done = |kind: &str, next: u64, said: &str| {
        println(&format!("bugreport: {said}"));
        ui_write(false, now, next, kind, said);
    };
    match gate(now, last_time, &last_hash, &rep.hash) {
        Gate::Wait(minutes) => {
            done("wait", last_time + RATE_SECS, &format!("Следующий отчёт можно отправить через {minutes} мин"));
            0
        }
        Gate::Dup => {
            save_last(now, &rep.hash);
            done("dup", now + RATE_SECS, MSG_DUP);
            0
        }
        Gate::Go => match post(&rep.json) {
            Outcome::Sent(answer) => {
                println(&format!("bugreport: sent {} '{}' ({answer})", rep.kind.name(), rep.title));
                log_sent(&rep, &answer);
                save_last(now, &rep.hash);
                let _ = flush();
                done("ok", now + RATE_SECS, "Отправлено");
                0
            }
            Outcome::Dup => {
                save_last(now, &rep.hash);
                done("dup", now + RATE_SECS, MSG_DUP);
                0
            }
            Outcome::Refused(code) => {
                done("error", 0, &format!("Ошибка: сервер не принял отчёт ({code})"));
                1
            }
            Outcome::Offline | Outcome::Later => {
                let path = enqueue(&rep);
                println(&format!("bugreport: queued as {path}"));
                done("error", 0, "Нет связи с сервером: отчёт ждёт в очереди и уйдёт позже");
                1
            }
        },
    }
}

/// The report of the Settings page (the button and the file): the hardware
/// and the recent crashes of programs, as a manual report.
fn settings_report() -> Report {
    let mut crashes = kernel_lines("dmesg crashed");
    crashes.extend(kernel_lines("dmesg killed by"));
    crashes.retain(|line| line.contains("crashed:") || line.contains("killed by"));
    let skip = crashes.len().saturating_sub(20);
    let mut text = String::from("Отчёт создан в «Параметры → Конфиденциальность».");
    if crashes.is_empty() {
        text.push_str("\nСбоев программ в журнале этой загрузки нет.");
    } else {
        text.push_str("\nПоследние сбои программ:");
        for line in &crashes[skip..] {
            text.push('\n');
            text.push_str(&scrub(line));
        }
    }
    report(Kind::Manual, Some(&text))
}

const MSG_DUP: &str = "Такой отчёт уже есть — повторно не отправляем";
const MSG_SAVED: &str = "Отчёт сохранён на рабочем столе. Скопируйте его на флешку и отправьте с другого компьютера на https://game.blueboxproduction.ru/bugs/ (кнопка «Прикрепить отчёт»)";

#[derive(Debug, PartialEq, Eq)]
enum Gate {
    Go,
    /// Minutes to wait.
    Wait(u64),
    Dup,
}

/// May a report go now? The hour first, then the content.
fn gate(now: u64, last_time: u64, last_hash: &str, hash: &str) -> Gate {
    if now > 0 && last_time > 0 && now >= last_time && now - last_time < RATE_SECS {
        return Gate::Wait((RATE_SECS - (now - last_time)).div_ceil(60));
    }
    if !hash.is_empty() && last_hash == hash {
        return Gate::Dup;
    }
    Gate::Go
}

fn read_last() -> (u64, String) {
    let text = read_text(LAST_FILE, 128).unwrap_or_default();
    let mut words = text.split_whitespace();
    let time = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    (time, words.next().unwrap_or("").to_string())
}

/// The same record for the last file made by `save`.
fn read_last_file() -> (u64, String) {
    let text = read_text(LAST_FILE_SAVED, 128).unwrap_or_default();
    let mut words = text.split_whitespace();
    let time = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    (time, words.next().unwrap_or("").to_string())
}

fn save_last(now: u64, hash: &str) {
    make_dirs();
    let _ = save(LAST_FILE, format!("{now} {hash}").as_bytes());
}

/// The file Settings reads: `state=sending|idle`, `at`, `next` (when the
/// send button works again, 0 = now), `fnext` (the same for the file button),
/// `what=send|file` (which button the line belongs to),
/// `kind=ok|dup|wait|error|saved`, `text`.
fn ui_put(sending: bool, at: u64, next: u64, fnext: u64, what: &str, kind: &str, text: &str) {
    make_dirs();
    let body = format!(
        "state={}\nat={at}\nnext={next}\nfnext={fnext}\nwhat={what}\nkind={kind}\ntext={text}\n",
        if sending { "sending" } else { "idle" }
    );
    let _ = save(UI_FILE, body.as_bytes());
}

/// Until when the button of the other kind stays grey (0 = not at all).
fn next_after(record: (u64, String)) -> u64 {
    let now = user_progs::time_now();
    if record.0 > 0 && record.0 + RATE_SECS > now { record.0 + RATE_SECS } else { 0 }
}

fn ui_write(sending: bool, at: u64, next: u64, kind: &str, text: &str) {
    ui_put(sending, at, next, next_after(read_last_file()), "send", kind, text);
}

fn ui_write_file(sending: bool, at: u64, fnext: u64, kind: &str, text: &str) {
    ui_put(sending, at, next_after(read_last()), fnext, "file", kind, text);
}

fn ui_test(kind: &str, minutes: u64) -> i64 {
    let now = user_progs::time_now();
    match kind {
        "sending" => ui_write(true, now, 0, "", ""),
        "ok" => ui_write(false, now, now + RATE_SECS, "ok", "Отправлено"),
        "dup" => ui_write(false, now, now + RATE_SECS, "dup", MSG_DUP),
        "wait" => ui_write(false, now, now + minutes * 60, "wait", &format!("Следующий отчёт можно отправить через {minutes} мин")),
        "error" => ui_write(false, now, 0, "error", "Ошибка: нет связи с сервером"),
        "fsaved" => ui_write_file(false, now, now + RATE_SECS, "saved", MSG_SAVED),
        "fsaving" => ui_write_file(true, now, 0, "", ""),
        "ferror" => ui_write_file(false, now, 0, "error", "Не удалось записать файл на рабочий стол"),
        _ => return usage(),
    }
    println(&format!("bugreport: ui state '{kind}' written"));
    0
}

// ── Identity ─────────────────────────────────────────────────────────────────

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn md5_hex(data: &[u8]) -> String {
    hex(&rdp::crypto::md5(&[data]))
}

/// MD5 as a GUID (version 3 layout): `xxxxxxxx-xxxx-3xxx-[89ab]xxx-xxxxxxxxxxxx`.
fn guid_of(data: &[u8]) -> String {
    let mut d = rdp::crypto::md5(&[data]);
    d[6] = (d[6] & 0x0f) | 0x30;
    d[8] = (d[8] & 0x3f) | 0x80;
    let h = hex(&d);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// The machine id: made once from what names the machine, kept in
/// [`MACHINE_FILE`]. Nothing secret goes in: no password, no hash of one.
fn machine_id() -> String {
    if let Some(id) = read_text(MACHINE_FILE, 64).map(|t| t.trim().to_string()).filter(|id| id.len() == 36 && id.as_bytes()[8] == b'-') {
        return id;
    }
    let mut seed = String::new();
    let first_line = |name: &str| config_path(name).and_then(|p| read_text(p.as_str(), 256)).and_then(|t| t.lines().next().map(|l| l.trim().to_string())).unwrap_or_default();
    seed.push_str(&format!("host={}\n", first_line("hostname")));
    // The first account: its name only, never the fields behind it.
    let passwd = config_path("passwd").and_then(|p| read_text(p.as_str(), 8 * 1024)).unwrap_or_default();
    let user = passwd.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).and_then(|l| l.split(':').next()).unwrap_or("");
    seed.push_str(&format!("user={user}\n"));
    for line in kernel_lines("hwident") {
        seed.push_str(&line);
        seed.push('\n');
    }
    let census = call_text(user_progs::devices, 32 * 1024);
    for line in census.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f.first().copied() {
            Some("pci") => seed.push_str(&format!("pci={}\n", f.get(2).copied().unwrap_or(""))),
            Some("disk") => seed.push_str(&format!("disk={}\n", f.get(1..5).map(|s| s.join("/")).unwrap_or_default())),
            _ => {}
        }
    }
    let mut net = user_progs::NetInfo::default();
    if user_progs::netinfo(&mut net) >= 0 && net.present != 0 {
        seed.push_str(&format!("mac={}\n", hex(&net.mac)));
    }
    let id = guid_of(seed.as_bytes());
    make_dirs();
    let _ = save(MACHINE_FILE, id.as_bytes());
    id
}

/// Checks that need no network: MD5 vectors, the GUID layout, the gate.
fn selftest() -> i64 {
    let mut bad = 0;
    let mut check = |name: &str, ok: bool| {
        if !ok {
            println(&format!("bugreport: selftest FAILED: {name}"));
            bad += 1;
        }
    };
    check("md5 abc", md5_hex(b"abc") == "900150983cd24fb0d6963f7d28e17f72");
    check("md5 empty", md5_hex(b"") == "d41d8cd98f00b204e9800998ecf8427e");
    let g = guid_of(b"x");
    check("guid layout", g.len() == 36 && g.as_bytes()[14] == b'3' && matches!(g.as_bytes()[19], b'8' | b'9' | b'a' | b'b') && g == guid_of(b"x") && g != guid_of(b"y"));
    check("machine id stable", machine_id() == machine_id());
    make_dirs();
    let probe = format!("{LIB_DIR}/probe");
    let wrote = save(&probe, b"x");
    if let Err(code) = wrote {
        println(&format!("bugreport: cannot write {probe}: error {code}; mkdir /var/lib/bugreport says {}", user_progs::mkdir(LIB_DIR, 0o755)));
    }
    check("state dir writable", wrote.is_ok() && read_text(&probe, 8).as_deref() == Some("x"));
    let _ = user_progs::remove(&probe);
    check("gate first", gate(1000, 0, "", "h") == Gate::Go);
    check("gate wait", gate(1000 + 600, 1000, "h", "h2") == Gate::Wait(50));
    check("gate wait first", gate(1000 + 10, 1000, "h", "h") == Gate::Wait(60));
    check("gate dup", gate(1000 + RATE_SECS, 1000, "h", "h") == Gate::Dup);
    check("gate new content", gate(1000 + RATE_SECS, 1000, "h", "h2") == Gate::Go);
    check("gate no clock", gate(0, 1000, "h", "h2") == Gate::Go);
    if bad == 0 {
        println("bugreport: selftest ok");
        0
    } else {
        1
    }
}

fn usage() -> i64 {
    println("usage: bugreport [boot] | hw | panic | crash <line> | manual <text> | report | save [dir] | usb | fbr-check <file> | fbr-hex <file> | ping | machineid | selftest | uistate <sending|ok|dup|wait|error> | show [hw|panic|crash|manual] | flush");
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
    /// MD5 of the content without the volatile parts (empty for a queued one).
    hash: String,
    /// Bytes of kernel log in the JSON (14.12; shown as a size in the log of
    /// what was sent and in `show`).
    log_len: usize,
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
    let hw_from = j.out.len();
    hardware(&mut j);
    let hw_text = j.out[hw_from..].to_string();
    j.key("components");
    j.array_open();
    for component in &os.components {
        j.item_str(component);
    }
    j.array_close();
    // The content hash: what the report says, not when or how often. No
    // digits in the free text (times of a log, numbers of tasks), no dump.
    let plain: String = text.chars().filter(|c| !c.is_ascii_digit()).collect();
    let basis = format!("{}|{}|{}|{}|{}|{}|{}|{}", kind.name(), os.version, os.edition, ARCH, title, plain, hw_text, os.components.join(","));
    let hash = md5_hex(basis.as_bytes());
    j.str("machine", &machine_id());
    j.str("hash", &hash);
    let dump_len = dump.as_ref().map_or(0, String::len);
    if let Some(dump) = &dump {
        j.str("dump", dump);
    }
    // The kernel log (14.12) - the last field, after the hash: it changes
    // with every second of uptime and must not make every report new.
    let log = if matches!(kind, Kind::Manual | Kind::Hardware) { kernel_log_tail() } else { String::new() };
    let log_len = log.len();
    if !log.is_empty() {
        j.str("log", &log);
    }
    j.close();
    Report { kind, title, json: j.out, dump_len, hash, log_len }
}

/// The tail of the kernel log for a report (14.12): scrubbed like the free
/// text, lines that may name the machine itself (serials, UUIDs) left out,
/// MAC addresses cut to the vendor prefix, at most [`KLOG_MAX`] bytes.
fn kernel_log_tail() -> String {
    let mut text = String::new();
    for line in kernel_lines("dmesg 100000") {
        let lower = line.to_lowercase();
        if lower.contains("serial") || lower.contains("uuid") {
            continue;
        }
        text.push_str(&scrub(&line));
        text.push('\n');
    }
    if text.len() > KLOG_MAX {
        let mut cut = text.len() - KLOG_MAX;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text = text[cut..].to_string();
    }
    text
}

/// The report as people read it (the log of what was sent, `show`): the
/// dump and the kernel log by their size.
fn json_for_people(report: &Report) -> String {
    let mut json = report.json.clone();
    if report.log_len > 0 {
        if let Some((head, _)) = json.split_once("\"log\":\"") {
            json = format!("{head}\"log\":\"<{} bytes of the kernel log>\"\n}}", report.log_len);
        }
    }
    if report.dump_len > 0 {
        if let Some((head, _)) = json.split_once("\"dump\":\"") {
            json = format!("{head}\"dump\":\"<{} bytes of the kernel's panic dump>\"}}", report.dump_len);
        }
    }
    json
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
    for (bus, key) in [("pci", "pci"), ("usb", "usb"), ("input", "input"), ("disk", "disks")] {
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
                    // 11.12: what the tracker needs to say "no driver for
                    // <this>" and to search for it: the human name and the kind
                    // from the tables of `devnames`, the subsystem, the class
                    // code, and where the driver's code comes from.
                    j.str("origin", field(7));
                    j.str("subsystem", field(8));
                    j.str("class_code", field(9));
                    if let Some(named) = devnames::describe_text(field(2), field(9), field(3)) {
                        j.str("name", &format!("{named}"));
                        j.str("model", named.model.unwrap_or(""));
                        j.str("vendor_name", named.vendor.unwrap_or(""));
                        j.str("device_kind", named.kind);
                    }
                }
                "usb" => {
                    j.str("id", field(2));
                    j.str("kind", field(3));
                    j.str("driver", field(4));
                    j.str("origin", field(7));
                }
                // PS/2 pointer, I2C-HID of the ACPI tables (11.12): the touchpad
                // is one of them, and the driver to write differs.
                "input" => {
                    j.str("place", field(1));
                    j.str("id", field(2));
                    j.str("what", field(3));
                    j.str("driver", field(4));
                    j.str("state", field(5));
                    j.str("origin", field(7));
                    j.str("note", field(8));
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
    // A MAC address keeps only its vendor prefix (14.12: the kernel log
    // goes with reports now).
    let core = word.trim_matches(|c: char| !c.is_ascii_hexdigit() && c != ':' && c != '-');
    if looks_like_mac(core) {
        if let Some(at) = word.find(core) {
            return format!("{}{}:xx:xx:xx{}", &word[..at], &core[..8], &word[at + core.len()..]);
        }
    }
    word.to_string()
}

fn looks_like_mac(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 17
        && bytes.iter().enumerate().all(|(i, b)| if i % 3 == 2 { matches!(b, b':' | b'-') } else { b.is_ascii_hexdigit() })
}

fn looks_like_ipv4(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 4 && parts.iter().all(|part| !part.is_empty() && part.len() <= 3 && part.parse::<u16>().is_ok_and(|n| n < 256))
}

// ── Report file (.fbr, 07.12) ────────────────────────────────────────────────
//
// `FBR1` | version u8 (1) | flags u8 (bit 0: zlib) | key id u16 LE |
// inflated length u32 LE | packed length u32 LE | packed JSON | HMAC-SHA256
// (32 bytes) over everything before it. The JSON is the report that would be
// sent, plus `nonce` (16 random bytes, hex) and `created` (unix time). The key
// is made at build time (`build/keys/report-hmac.bin`, xtask) and compiled in:
// every image carries it, so the tag keeps out edited and hand-made files, not
// a person who takes the key out of an image.

#[cfg(report_key)]
const REPORT_KEY: &[u8] = include_bytes!("../../../../build/keys/report-hmac.bin");
#[cfg(not(report_key))]
const REPORT_KEY: &[u8] = &[];
const REPORT_KEY_ID: u16 = 1;
const FBR_HEAD: usize = 16;
const FBR_MAX: usize = 256 * 1024;
const FBR_INFLATED_MAX: usize = 2 * 1024 * 1024;

/// The file for a JSON report, or `None` without a build key or when too large.
fn fbr_encode(json: &str, nonce: &[u8; 16], created: u64) -> Option<Vec<u8>> {
    if REPORT_KEY.is_empty() {
        return None;
    }
    let body = json.trim_start().strip_prefix('{')?;
    let payload = format!("{{\"nonce\":\"{}\",\"created\":{created},{body}", hex(nonce));
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(payload.as_bytes(), 9);
    let mut out = Vec::with_capacity(FBR_HEAD + packed.len() + 32);
    out.extend_from_slice(b"FBR1");
    out.push(1);
    out.push(1);
    out.extend_from_slice(&REPORT_KEY_ID.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    out.extend_from_slice(&packed);
    let tag = tls::hkdf::hmac(REPORT_KEY, &[&out]);
    out.extend_from_slice(&tag);
    (out.len() <= FBR_MAX).then_some(out)
}

/// Check a file the way the tracker does; the JSON inside, or what is wrong.
fn fbr_decode(bytes: &[u8]) -> Result<String, &'static str> {
    if REPORT_KEY.is_empty() {
        return Err("no key in this build");
    }
    if bytes.len() < FBR_HEAD + 32 || &bytes[..4] != b"FBR1" || bytes[4] != 1 || bytes[5] & 1 == 0 {
        return Err("not a report file");
    }
    if u16::from_le_bytes([bytes[6], bytes[7]]) != REPORT_KEY_ID {
        return Err("unknown key id");
    }
    let raw = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let packed = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    if bytes.len() != FBR_HEAD + packed + 32 || raw > FBR_INFLATED_MAX {
        return Err("lengths do not match");
    }
    let (body, tag) = bytes.split_at(FBR_HEAD + packed);
    let want = tls::hkdf::hmac(REPORT_KEY, &[body]);
    if want.iter().zip(tag).fold(0u8, |acc, (a, b)| acc | (a ^ b)) != 0 {
        return Err("bad tag");
    }
    let json = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&body[FBR_HEAD..], FBR_INFLATED_MAX).map_err(|_| "bad deflate")?;
    if json.len() != raw {
        return Err("inflated length differs");
    }
    String::from_utf8(json).map_err(|_| "not UTF-8")
}

fn read_bytes(path: &str, limit: usize) -> Option<Vec<u8>> {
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
    Some(buffer)
}

/// A file, or the first `.fbr` of a directory.
fn fbr_path(path: &str) -> String {
    let mut names = list(path);
    names.sort();
    match names.iter().find(|name| name.ends_with(".fbr")) {
        Some(name) => format!("{}/{name}", path.trim_end_matches('/')),
        None => path.to_string(),
    }
}

/// `bugreport fbr-check <file>`: the tag, the inflate and the fields.
fn fbr_check(path: &str) -> i64 {
    let path = fbr_path(path);
    let path = path.as_str();
    let Some(bytes) = read_bytes(path, FBR_MAX + 1) else {
        println(&format!("bugreport: cannot read {path}"));
        return 1;
    };
    let magic = String::from_utf8_lossy(&bytes[..bytes.len().min(4)]).to_string();
    match fbr_decode(&bytes) {
        Ok(json) => {
            let ok = json.contains("\"nonce\":\"") && json.contains("\"created\":") && json.contains("\"machine\":\"");
            println(&format!("bugreport: file ok, magic {magic}, {} bytes, {} bytes of JSON, fields {}", bytes.len(), json.len(), if ok { "ok" } else { "MISSING" }));
            0
        }
        Err(why) => {
            println(&format!("bugreport: file FAILED ({why}), magic {magic}"));
            1
        }
    }
}

/// `bugreport fbr-hex <file>`: the file as hex lines (the QEMU harness reads
/// the serial log; used to hand a real file to the tracker's test).
fn fbr_hex(path: &str) -> i64 {
    let path = fbr_path(path);
    let path = path.as_str();
    let Some(bytes) = read_bytes(path, FBR_MAX + 1) else {
        println(&format!("bugreport: cannot read {path}"));
        return 1;
    };
    println("FBRHEX-BEGIN");
    for chunk in bytes.chunks(48) {
        println(&format!("FBRHEX {}", hex(chunk)));
    }
    println("FBRHEX-END");
    0
}

fn mkdir_all(path: &str) {
    let mut at = 0;
    while let Some(next) = path[at + 1..].find('/') {
        at += 1 + next;
        let _ = user_progs::mkdir(&path[..at], 0o755);
    }
    let _ = user_progs::mkdir(path, 0o755);
}

/// `FossAi-report-<machine8>-<YYYYMMDD-HHMM>.fbr` (UTC).
fn fbr_name(machine: &str, now: u64) -> String {
    let (y, m, d) = calendar::civil_from_days((now / 86_400) as i64);
    let secs = now % 86_400;
    format!("FossAi-report-{}-{y:04}{m:02}{d:02}-{:02}{:02}.fbr", machine.get(..8).unwrap_or("unknown"), secs / 3600, secs % 3600 / 60)
}

/// "Settings → Privacy → Save the report to a file": the same report that the
/// button sends, as a `.fbr` file in `dir` (the Desktop). One per hour, never
/// the same content twice, and not what the tracker already has.
fn save_file(dir: Option<&str>) -> i64 {
    // By default the Desktop of whoever runs it (23.12: `/root/Desktop` was
    // «error -5» for everyone else).
    let own = format!("{}/Desktop", user_progs::filedlg::home_dir().trim_end_matches('/'));
    let dir = dir.map(|d| d.trim_end_matches('/')).filter(|d| d.starts_with('/')).unwrap_or(&own);
    let started = user_progs::time_now();
    ui_write_file(true, started, 0, "", "");
    let rep = settings_report();
    let now = user_progs::time_now();
    let (last_time, last_hash) = read_last_file();
    let (_, sent_hash) = read_last();
    let done = |kind: &str, next: u64, said: &str| {
        println(&format!("bugreport: {said}"));
        ui_write_file(false, now, next, kind, said);
    };
    match gate(now, last_time, &last_hash, &rep.hash) {
        Gate::Wait(minutes) => {
            done("wait", last_time + RATE_SECS, &format!("Следующий файл можно сохранить через {minutes} мин"));
            return 0;
        }
        Gate::Dup => {
            done("dup", now + RATE_SECS, "Такой отчёт уже сохранён в файл — повторно не сохраняем");
            return 0;
        }
        Gate::Go => {}
    }
    if !rep.hash.is_empty() && sent_hash == rep.hash {
        done("dup", now + RATE_SECS, "Такой отчёт уже отправлен на сервер — файл не нужен");
        return 0;
    }
    let mut nonce = [0u8; 16];
    if !user_progs::random(&mut nonce) {
        nonce = md5_hex(format!("{now}{}", rep.json.len()).as_bytes()).as_bytes()[..16].try_into().unwrap_or([7; 16]);
    }
    let Some(file) = fbr_encode(&rep.json, &nonce, now) else {
        done("error", 0, "Не удалось подготовить файл отчёта");
        return 1;
    };
    mkdir_all(dir);
    let path = format!("{dir}/{}", fbr_name(&machine_id(), now));
    if let Err(code) = save(&path, &file) {
        println(&format!("bugreport: cannot write {path}: error {code}"));
        done("error", 0, "Не удалось записать файл на рабочий стол");
        return 1;
    }
    let _ = user_progs::chmod(&path, 0o666);
    println(&format!("bugreport: file {path} ({} bytes)", file.len()));
    let _ = save(LAST_FILE_SAVED, format!("{now} {}", rep.hash).as_bytes());
    done("saved", now + RATE_SECS, MSG_SAVED);
    0
}

// ── USB report (14.12) ───────────────────────────────────────────────────────

/// `bugreport usb`: the button of the notification "Устройство USB не
/// опознано". What the kernel knows about the USB failures (`usb`: bus
/// events and the kept failure details, `dmesg usb 150`), as a manual report
/// with the kernel log; sent when the network works (its own one-minute
/// gate, not the hour of Settings), and always saved as a signed `.fbr` on
/// the Desktop and on every mounted USB stick - the machine where USB fails
/// is often the one without a network.
fn usb_report() -> i64 {
    let usb = kernel_lines("usb");
    let failed: Vec<&String> = usb.iter().filter(|line| line.starts_with("change") && line.contains(" failed ")).collect();
    // `change #11 failed xhci failed 0406:2814 root port 1 addressing ...`
    let mut ids: Vec<String> = Vec::new();
    for line in &failed {
        if let Some(id) = line.split_whitespace().find(|w| w.len() == 9 && w.as_bytes()[4] == b':') {
            if !ids.iter().any(|known| known == id) {
                ids.push(id.to_string());
            }
        }
    }
    let first = match ids.last() {
        Some(id) => format!("USB-устройство не опознано: {id}"),
        None => String::from("USB-устройство не опознано"),
    };
    let mut text = first;
    text.push_str("\nОтчёт кнопки «Сохранить отчёт» уведомления «Устройство USB не опознано» (bugreport usb).");
    if let Some(last) = failed.last() {
        text.push_str("\nОшибка: ");
        text.push_str(&scrub(last));
    }
    if !ids.is_empty() {
        text.push_str("\nУстройства: ");
        text.push_str(&ids.join(", "));
    }
    text.push_str("\n\n== usb ==");
    for line in &usb {
        text.push('\n');
        text.push_str(&scrub(line));
    }
    text.push_str("\n\n== dmesg usb ==");
    for line in kernel_lines("dmesg usb 150") {
        text.push('\n');
        text.push_str(&scrub(&line));
    }
    // The tracker keeps 64 KiB of text.
    if text.len() > 60 * 1024 {
        let mut cut = 60 * 1024;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
    }
    let rep = report(Kind::Manual, Some(&text));
    let now = user_progs::time_now();

    // To the tracker, if it answers.
    let last = read_text(LAST_USB, 32).and_then(|t| t.trim().parse::<u64>().ok()).unwrap_or(0);
    let sent = if now > 0 && last > 0 && now >= last && now - last < USB_RATE_SECS {
        println("bugreport: a USB report went less than a minute ago; only the file this time");
        String::from("не отправлен (меньше минуты с прошлого)")
    } else {
        match post(&rep.json) {
            Outcome::Sent(answer) => {
                println(&format!("bugreport: sent {} '{}' ({answer})", rep.kind.name(), rep.title));
                log_sent(&rep, &answer);
                make_dirs();
                let _ = save(LAST_USB, format!("{now}").as_bytes());
                format!("отправлен ({answer})")
            }
            Outcome::Dup => {
                println("bugreport: the tracker already has this USB report");
                String::from("такой уже есть на сервере")
            }
            Outcome::Refused(code) => {
                println(&format!("bugreport: the tracker refused the USB report ({code})"));
                format!("сервер не принял ({code})")
            }
            Outcome::Offline | Outcome::Later => {
                println("bugreport: no answer from the tracker; the USB report is saved as a file only");
                String::from("нет сети")
            }
        }
    };

    // Always as a file: the Desktop, then each mounted USB stick.
    let mut nonce = [0u8; 16];
    if !user_progs::random(&mut nonce) {
        nonce = md5_hex(format!("{now}{}", rep.json.len()).as_bytes()).as_bytes()[..16].try_into().unwrap_or([7; 16]);
    }
    let Some(file) = fbr_encode(&rep.json, &nonce, now) else {
        println("bugreport: the USB report file could not be made (no build key, or too large)");
        let _ = user_progs::notify_post("Отчёт USB не сохранён", &format!("Файл отчёта не удалось подготовить. На сервер: {sent}."));
        return 1;
    };
    let name = fbr_name(&machine_id(), now).replacen("FossAi-report-", "FossAi-usb-report-", 1);
    let mut saved: Vec<String> = Vec::new();
    let desktop = format!("{}/Desktop", user_progs::filedlg::home_dir().trim_end_matches('/'));
    mkdir_all(&desktop);
    let path = format!("{desktop}/{name}");
    match save(&path, &file) {
        Ok(()) => {
            let _ = user_progs::chmod(&path, 0o666);
            println(&format!("bugreport: USB report file {path} ({} bytes)", file.len()));
            saved.push(path);
        }
        Err(code) => println(&format!("bugreport: cannot write {path}: error {code}")),
    }
    for stick in ["/usb", "/usb1", "/usb2", "/usb3"] {
        let fd = open(stick);
        if fd < 0 {
            continue;
        }
        close(fd);
        let path = format!("{stick}/{name}");
        match save(&path, &file) {
            Ok(()) => {
                println(&format!("bugreport: USB report file {path} ({} bytes)", file.len()));
                saved.push(path);
            }
            Err(code) => println(&format!("bugreport: the stick {stick} took no file (error {code}; read-only?)")),
        }
    }
    if saved.is_empty() {
        let _ = user_progs::notify_post("Отчёт USB не сохранён", &format!("Не удалось записать файл. На сервер: {sent}."));
        return 1;
    }
    println(&format!("bugreport: USB report saved: {}; tracker: {sent}", saved.join(", ")));
    let _ = user_progs::notify_post(
        "Отчёт USB сохранён",
        &format!("{}. На сервер: {sent}. Файл можно прикрепить на https://game.blueboxproduction.ru/bugs/", saved.join(", ")),
    );
    0
}

// ── Sending ──────────────────────────────────────────────────────────────────

enum Outcome {
    /// The tracker took it: its answer (`id`, `url`).
    Sent(String),
    /// The tracker already has this content from this machine.
    Dup,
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
        Outcome::Dup => {
            println(&format!("bugreport: the tracker already has this {} report", report.kind.name()));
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
                if text.contains("\"duplicate\":true") || text.contains("\"duplicate\": true") {
                    return Outcome::Dup;
                }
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
        let log_len = json.split_once("\"log\":\"").map_or(0, |(_, rest)| rest.len());
        let report = Report { kind, title, json, dump_len, hash: String::new(), log_len };
        match post(&report.json) {
            Outcome::Sent(answer) => {
                println(&format!("bugreport: queued {} '{}' sent ({answer})", kind.name(), report.title));
                log_sent(&report, &answer);
                let _ = user_progs::remove(&path);
                sent += 1;
            }
            Outcome::Dup => {
                let _ = user_progs::remove(&path);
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
    let json = json_for_people(report);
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
    for dir in ["/var", "/var/lib", LIB_DIR, "/var/spool", SPOOL, "/var/log", "/var/crash"] {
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
    for line in json_for_people(&report).lines() {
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
