// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! `ddk` — набор для драйверов прямо в системе (21.12): перенести драйвер
//! Linux на C (или написать по шаблону), собрать его вместе с драйвер-хостом
//! Linux, запустить на этой машине, проверить и прислать разработчикам.
//!
//! ```text
//!   ddk new <имя> --pci vvvv:dddd [--from <каталог> --path drivers/...]
//!                 [--template net|empty] [--module <модуль>] [--wifi]
//!                 [--lang c|rust]  (rust - этап 2: крейт fossai-driver, компонент ddk-rust)
//!   ddk build [<имя>]     clang/ld.lld пакета: файлы драйвера + готовый хост;
//!                         у проекта на Rust - cargo ddk-rust офлайн
//!   ddk run [<имя>]       пакет ddk-<имя>, подписанный ключом разработчика
//!                         этой машины; drvd ставит его и запускает для карты
//!   ddk stop [<имя>]      убрать его, карта возвращается прежнему драйверу
//!   ddk log [<имя>]       журнал хоста и drvd по устройству
//!   ddk test [<имя>]      probe прошёл, интерфейс есть, DHCP и ping (сеть)
//!   ddk submit [<имя>] [--server <url>]  отправить драйвер (с согласия
//!                         человека: окно подтверждения системы)
//!   ddk devmode on|off|status  режим разработчика драйверов (с подтверждением)
//!   ddk list              проекты
//! ```
//!
//! Проект — `~/ddk/<имя>`: `driver.cfg`, `linux/<путь в дереве Linux>/`
//! (исходники драйвера как есть) или `src/` (по шаблону), необязательные
//! `ddk_shim.c`/`ddk_shim.h` (чего не хватает слою linux-compat) и
//! `include/` (однострочные заголовки), сборка — в `build/`.
//!
//! Компилятор — родные clang/ld.lld FossAi (LLVM 23.1, одна программа
//! `/opt/ddk/llvm/bin/llvm`, `ports/llvm`; до 21.12 — clang 19 Debian в слое
//! Linux). Сама эта программа — GPL-3.0 и
//! ничего из драйвер-хоста (GPL-2.0-only) в себя не линкует: она только
//! зовёт компилятор и раскладывает файлы.
//!
//! # Rust (этап 2, 21.12)
//!
//! `ddk new <имя> --pci vvvv:dddd --lang rust [--template net|empty]` — проект
//! cargo (`Cargo.toml`, `src/main.rs`, `driver.cfg` с `lang=rust`) по шаблону
//! `/opt/ddk-rust/share/templates/rust-*`; драйвер — своя программа поверх
//! крейта `fossai-driver` (MIT OR Apache-2.0, без драйвер-хоста). `ddk build`
//! зовёт `bash /opt/ddk-rust/bin/ddk-cargo <проект> build --release`: rustc и
//! cargo официального дистрибутива в слое Linux, цель `x86_64-unknown-none` с
//! готовыми core/alloc, `fossai-driver` из `/opt/ddk-rust/vendor`, без сети.
//! `run/test/submit` — те же; пакет `ddk-<имя>` несёт `bin/<имя>`.
//!
//! # Подпись и режим разработчика
//!
//! Пакету с правом `devices` система верит, только если он подписан ключом
//! из `/os-keys`. Ключа выпуска на машине нет и быть не может, поэтому
//! `ddk devmode on` делает ключ этой машины (`~/.config/ddk/devkey`, 0600) и
//! просит ядро доверять ему: ядро спрашивает человека окном подтверждения
//! (UAC; программа ввести за человека ничего не может) и пишет
//! `/etc/ddk.cfg` (`devmode=1`, `key=`). `pkg` верит этому ключу только для
//! пакетов `ddk-*` и только пока режим включён; ключ на другой машине не
//! признан — пакет ставится только здесь.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use user_progs::{
    Args, Dirent, NetInfo, chmod, close, create, devices, exit, http, kernel_command, launch, mkdir, mtime_of, netinfo,
    open, pipe, print, println, random, read, readdir, remove, rename, sleep_ms, system_text, time_now, uid,
    uptime_ms, wait, write,
};

const DDK: &str = "/opt/ddk";
/// The native clang/ld.lld (ports/llvm): `llvm --stderr-to-stdout clang ...`
/// - the diagnostics into the pipe of `run_tool`, not the kernel log.
const LLVM: &str = "/opt/ddk/llvm/bin/llvm --stderr-to-stdout";
/// The component ddk-rust (stage 2): rustc, cargo, fossai-driver.
const DDK_RUST: &str = "/opt/ddk-rust";
/// The target of drivers in Rust.
const RUST_TARGET: &str = "x86_64-unknown-none";
const BASH: &str = "/opt/debian/bin/bash";
const CFG: &str = "/etc/ddk.cfg";
const SPOOL: &str = "/var/spool/ddk";
const ASK_DIR: &str = "/var/lib/drvd/ask";
const DRVD_STATUS: &str = "/var/lib/drvd/status";
const VERSION: &str = "1.0";

/// The tracker: `bugreport.cfg` servers (as `bugreport`).
const BUG_CONFIG: &str = "bugreport.cfg";
const DEFAULT_SERVERS: &str = "server=https://game.blueboxproduction.ru/bugs/\nserver=http://game.blueboxproduction.ru/bugs/\n";

#[cfg(report_key)]
const REPORT_KEY: &[u8] = include_bytes!("../../../../build/keys/report-hmac.bin");
#[cfg(not(report_key))]
const REPORT_KEY: &[u8] = &[];
const REPORT_KEY_ID: u16 = 1;
/// A submission is bigger than a bug report: the sources of the driver.
const SUBMIT_MAX: usize = 8 * 1024 * 1024;

static mut TLS_IO: tls::Buffers = tls::Buffers::new();
static mut CA_TEXT: [u8; 16 * 1024] = [0; 16 * 1024];
static mut CA_DER: [u8; 12 * 1024] = [0; 12 * 1024];
static mut WIRE: [u8; 4 * 1024] = [0; 4 * 1024];
static mut BODY: [u8; 8 * 1024] = [0; 8 * 1024];

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: (argc, argv) приходят от ядра как есть.
    let args = unsafe { Args::new(argc, argv) };
    // The sources of a driver, its objects (the pci_device_id tables) and the
    // submission (base64 + deflate) do not fit the megabyte of a program.
    user_progs::heap_size(64 * 1024 * 1024);
    let mut words: Vec<String> = Vec::new();
    let mut index = 1;
    while let Some(word) = args.get(index) {
        words.push(word.to_string());
        index += 1;
    }
    let code = main(&words);
    exit(code)
}

fn main(words: &[String]) -> i64 {
    let verb = words.first().map_or("help", String::as_str);
    let rest = if words.is_empty() { &[][..] } else { &words[1..] };
    let result = match verb {
        "new" => new(rest),
        "build" => project(rest).and_then(|p| build(&p)),
        "run" => project(rest).and_then(|p| run(&p)),
        "stop" => project(rest).and_then(|p| stop(&p)),
        "log" => project(rest).and_then(|p| log(&p)),
        "test" => project(rest).and_then(|p| test(&p)),
        "submit" => project(rest).and_then(|p| submit(&p, option(rest, "--server"))),
        "devmode" => devmode(rest.first().map_or("status", String::as_str)),
        "list" | "status" => list(),
        "devices" | "lspci" => devices_list(),
        "help" | "--help" | "-h" => {
            usage();
            Ok(())
        }
        other => Err(format!("unknown command '{other}' (ddk help)")),
    };
    match result {
        Ok(()) => 0,
        Err(text) => {
            println(&format!("ddk: error: {text}"));
            1
        }
    }
}

fn usage() {
    println("FossAi DDK 1.0 - drivers of Linux (C) and drivers in Rust built, run and tested on this machine");
    println("  ddk new <name> --pci vvvv:dddd [--from <dir> --path drivers/...] [--template net|empty] [--module <m>] [--wifi] [--force]");
    println("  ddk new <name> --pci vvvv:dddd --lang rust [--template net|empty] [--force]   (component ddk-rust: crate fossai-driver)");
    println("  ddk build|run|stop|log|test [<name>]");
    println("  ddk submit [<name>] [--server <tracker url>]");
    println("  ddk devmode on|off|status");
    println("  ddk devices          the PCI cards of this machine (lspci), those without a driver marked");
    println("  ddk list");
    println("Instructions for an AI agent: /opt/ddk/AGENTS.md");
}

type Res<T = ()> = Result<T, String>;

fn option<'a>(words: &'a [String], name: &str) -> Option<&'a str> {
    words.iter().position(|w| w == name).and_then(|at| words.get(at + 1)).map(String::as_str)
}

fn flag(words: &[String], name: &str) -> bool {
    words.iter().any(|w| w == name)
}

// ── Files ───────────────────────────────────────────────────────────────────

fn read_file(path: &str) -> Option<Vec<u8>> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let got = read(fd, &mut chunk);
        if got <= 0 {
            break;
        }
        out.extend_from_slice(&chunk[..got as usize]);
    }
    close(fd);
    Some(out)
}

fn read_text(path: &str) -> Option<String> {
    read_file(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Write a file whole (through `.new` and a rename).
fn write_file(path: &str, data: &[u8], mode: u16) -> Res {
    let fresh = format!("{path}.new");
    let _ = remove(&fresh);
    let fd = create(&fresh, mode);
    if fd < 0 {
        return Err(format!("cannot create {path} ({fd})"));
    }
    let mut done = 0usize;
    while done < data.len() {
        let wrote = write(fd, &data[done..]);
        if wrote <= 0 {
            close(fd);
            let _ = remove(&fresh);
            return Err(format!("cannot write {path} ({wrote})"));
        }
        done += wrote as usize;
    }
    close(fd);
    if rename(&fresh, path) < 0 {
        let _ = remove(path);
        if rename(&fresh, path) < 0 {
            return Err(format!("cannot replace {path}"));
        }
    }
    Ok(())
}

fn append_file(path: &str, text: &str) {
    let mut old = read_file(path).unwrap_or_default();
    old.extend_from_slice(text.as_bytes());
    let _ = write_file(path, &old, 0o644);
}

fn mkdir_p(path: &str) -> Res {
    let mut at = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        at.push('/');
        at.push_str(part);
        let _ = mkdir(&at, 0o755);
    }
    if is_dir(path) { Ok(()) } else { Err(format!("cannot create the directory {path}")) }
}

/// Entries of a directory: `(name, is_dir)`, sorted.
fn list_dir(path: &str) -> Vec<(String, bool)> {
    let fd = open(path);
    if fd < 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut entry = Dirent::default();
    while readdir(fd, &mut entry) {
        if let Some(name) = entry.name().filter(|n| *n != "." && *n != "..") {
            out.push((name.to_string(), entry.kind == user_abi::KIND_DIRECTORY));
        }
    }
    close(fd);
    out.sort();
    out
}

fn is_dir(path: &str) -> bool {
    let mut stat = user_abi::Stat::default();
    user_progs::stat(path, &mut stat) >= 0 && stat.kind == user_abi::KIND_DIRECTORY
}

fn exists(path: &str) -> bool {
    let mut stat = user_abi::Stat::default();
    user_progs::stat(path, &mut stat) >= 0
}

/// Every file under `dir`, as paths relative to it.
fn walk(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        let at = if rel.is_empty() { dir.to_string() } else { format!("{dir}/{rel}") };
        for (name, sub) in list_dir(&at) {
            let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if sub {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Remove a directory with everything in it.
fn remove_tree(dir: &str) {
    for rel in walk(dir) {
        let _ = remove(&format!("{dir}/{rel}"));
    }
    // Directories, deepest first.
    let mut dirs = Vec::new();
    let mut stack = vec![dir.to_string()];
    while let Some(at) = stack.pop() {
        for (name, sub) in list_dir(&at) {
            if sub {
                stack.push(format!("{at}/{name}"));
            }
        }
        dirs.push(at);
    }
    for at in dirs.iter().rev() {
        let _ = remove(at);
    }
}

fn copy_tree(from: &str, to: &str) -> Res<usize> {
    let files = walk(from);
    for rel in &files {
        let target = format!("{to}/{rel}");
        if let Some((parent, _)) = target.rsplit_once('/') {
            mkdir_p(parent)?;
        }
        let data = read_file(&format!("{from}/{rel}")).ok_or_else(|| format!("cannot read {from}/{rel}"))?;
        write_file(&target, &data, 0o644)?;
    }
    Ok(files.len())
}

fn home() -> String {
    if uid() == 0 {
        return String::from("/root");
    }
    match system_text(user_abi::SYSTEXT_USER).filter(|u| !u.is_empty() && !u.contains('/')) {
        Some(user) => format!("/home/{user}"),
        None => String::from("/root"),
    }
}

fn cwd() -> String {
    system_text(user_abi::SYSTEXT_CWD).unwrap_or_default()
}

/// A config value (`key=value` lines).
fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().map(str::trim).filter(|l| !l.starts_with('#')).find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('='))).map(str::trim)
}

// ── Running the tools ───────────────────────────────────────────────────────

/// Run a line, its output (stdout and, through the scripts, stderr) printed
/// and kept; the exit code.
fn run_tool(line: &str, out: &mut String) -> i64 {
    let Ok((reader, writer)) = pipe() else {
        return user_progs::wait(user_progs::spawn(line));
    };
    let task = launch(line, None, user_progs::KEEP, writer);
    close(writer);
    if task < 0 {
        close(reader);
        return task;
    }
    let mut buffer = vec![0u8; 8192];
    loop {
        let got = read(reader, &mut buffer);
        if got <= 0 {
            break;
        }
        let text = String::from_utf8_lossy(&buffer[..got as usize]).into_owned();
        print(&text);
        out.push_str(&text);
    }
    close(reader);
    wait(task)
}

/// The lines of a kernel command (`dmesg`, `ping`): needs the driver
/// developer mode for a person who is not root.
fn kernel_lines(command: &str) -> Vec<String> {
    let mut buffer = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    for _ in 0..50 {
        let got = kernel_command(command, &mut buffer);
        if got == user_abi::ERR_AGAIN {
            sleep_ms(200);
            continue;
        }
        if got <= 0 {
            return Vec::new();
        }
        return String::from_utf8_lossy(&buffer[..got as usize]).lines().map(|l| l.trim_end().to_string()).collect();
    }
    Vec::new()
}

/// A kernel command that the person confirms on the desktop (`devmode on`,
/// `consent`): asked again while the card is up.
fn confirmed(command: &str) -> Res<String> {
    let mut buffer = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let started = uptime_ms();
    let mut told = false;
    loop {
        let got = kernel_command(command, &mut buffer);
        if got == user_abi::ERR_AGAIN {
            if !told {
                println("ddk: waiting for the person at this computer to confirm on the screen...");
                told = true;
            }
            if uptime_ms().saturating_sub(started) > 300_000 {
                return Err(String::from("nobody confirmed in 5 minutes"));
            }
            sleep_ms(300);
            continue;
        }
        if got == user_abi::ERR_PERMISSION {
            return Err(String::from("the person did not confirm (or this system refuses the command)"));
        }
        if got < 0 {
            return Err(format!("the kernel refused '{}' ({got})", command.split_whitespace().next().unwrap_or("")));
        }
        return Ok(String::from_utf8_lossy(&buffer[..got as usize]).into_owned());
    }
}

// ── Projects ────────────────────────────────────────────────────────────────

struct Project {
    dir: String,
    name: String,
    pci: Vec<(u16, u16)>,
    /// `MODULES` lines, directories relative to the project.
    modules: Vec<String>,
    wifi: bool,
    /// `net` — a network card (test: interface, DHCP, ping).
    kind: String,
    /// `c` (the Linux driver host) or `rust` (a program on fossai-driver).
    lang: String,
}

impl Project {
    fn package(&self) -> String {
        format!("ddk-{}", self.name.replace('_', "-"))
    }
    fn build_dir(&self) -> String {
        format!("{}/build", self.dir)
    }
    fn binary(&self) -> String {
        if self.rust() {
            format!("{}/build/target/{RUST_TARGET}/release/{}", self.dir, self.name)
        } else {
            format!("{}/build/ldhost-{}", self.dir, self.name)
        }
    }
    fn rust(&self) -> bool {
        self.lang == "rust"
    }
    /// The program inside the package `ddk-<name>`.
    fn program(&self) -> String {
        if self.rust() { format!("bin/{}", self.name) } else { String::from("bin/ldhost") }
    }
    /// The word of its lines in the kernel log.
    fn log_word(&self) -> &str {
        if self.rust() { &self.name } else { "ldhost" }
    }
    fn ids(&self) -> String {
        self.pci.iter().map(|(v, d)| format!("{v:04x}:{d:04x}")).collect::<Vec<_>>().join(" ")
    }
}

fn parse_pci(text: &str) -> Option<(u16, u16)> {
    let (v, d) = text.split_once(':')?;
    if v.len() != 4 || d.len() != 4 {
        return None;
    }
    Some((u16::from_str_radix(v, 16).ok()?, u16::from_str_radix(d, 16).ok()?))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 24 && name.as_bytes()[0].is_ascii_lowercase() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn load(dir: &str) -> Res<Project> {
    let text = read_text(&format!("{dir}/driver.cfg")).ok_or_else(|| format!("{dir}/driver.cfg is missing (ddk new)"))?;
    let name = value(&text, "name").unwrap_or("").to_string();
    if !valid_name(&name) {
        return Err(format!("{dir}/driver.cfg: name= must be a C identifier of lower case letters, digits and _"));
    }
    let pci: Vec<(u16, u16)> = value(&text, "pci").unwrap_or("").split_whitespace().filter_map(parse_pci).collect();
    if pci.is_empty() {
        return Err(format!("{dir}/driver.cfg: pci= vvvv:dddd is missing"));
    }
    let modules = text.lines().map(str::trim).filter_map(|l| l.strip_prefix("module=")).map(|l| l.trim().to_string()).collect::<Vec<_>>();
    let lang = value(&text, "lang").unwrap_or("c").to_string();
    if !matches!(lang.as_str(), "c" | "rust") {
        return Err(format!("{dir}/driver.cfg: lang= is c or rust"));
    }
    if modules.is_empty() && lang == "c" {
        return Err(format!("{dir}/driver.cfg: no module= line"));
    }
    Ok(Project {
        dir: dir.to_string(),
        name,
        pci,
        modules,
        wifi: value(&text, "wifi") == Some("1"),
        kind: value(&text, "kind").unwrap_or("other").to_string(),
        lang,
    })
}

/// The project named in the arguments, the one of the current directory, or
/// the only one in `~/ddk`.
fn project(words: &[String]) -> Res<Project> {
    if let Some(name) = words.first().filter(|w| !w.starts_with('-')) {
        let dir = if name.starts_with('/') { name.clone() } else { format!("{}/ddk/{name}", home()) };
        return load(&dir);
    }
    let here = cwd();
    if !here.is_empty() {
        let mut dir = here.trim_end_matches('/').to_string();
        loop {
            if exists(&format!("{dir}/driver.cfg")) {
                return load(&dir);
            }
            match dir.rsplit_once('/') {
                Some((parent, _)) if !parent.is_empty() => dir = parent.to_string(),
                _ => break,
            }
        }
    }
    let root = format!("{}/ddk", home());
    let all: Vec<String> = list_dir(&root).into_iter().filter(|(_, d)| *d).map(|(n, _)| n).collect();
    match all.as_slice() {
        [one] => load(&format!("{root}/{one}")),
        [] => Err(String::from("no project: ddk new <name> --pci vvvv:dddd")),
        _ => Err(format!("several projects in {root}; name one: {}", all.join(", "))),
    }
}

fn new(words: &[String]) -> Res {
    let name = words.first().filter(|w| !w.starts_with('-')).ok_or("ddk new <name> --pci vvvv:dddd")?.clone();
    if !valid_name(&name) {
        return Err(String::from("the name must be a C identifier: lower case letters, digits and _, up to 24"));
    }
    let pci = option(words, "--pci").and_then(parse_pci).ok_or("--pci vvvv:dddd is needed: the card this driver is for (devmgr / lspci)")?;
    let lang = option(words, "--lang").unwrap_or("c");
    if !matches!(lang, "c" | "rust") {
        return Err(String::from("--lang is c (a driver of Linux in the driver host) or rust (fossai-driver)"));
    }
    if lang == "rust" && !exists(&format!("{DDK_RUST}/share/cargo-config.toml")) {
        return Err(String::from(
            "Rust for drivers is not installed (/opt/ddk-rust): Settings -> System -> For developers -> «Установить Rust», or `ui components add ddk-rust`",
        ));
    }
    let dir = format!("{}/ddk/{name}", home());
    if exists(&format!("{dir}/driver.cfg")) {
        if !flag(words, "--force") {
            return Err(format!("{dir} already exists (--force makes it anew)"));
        }
        remove_tree(&dir);
    }
    mkdir_p(&dir)?;
    if lang == "rust" {
        return new_rust(&name, pci, &dir, option(words, "--template").unwrap_or("empty"));
    }
    let module = option(words, "--module").unwrap_or(&name).to_string();
    let wifi = flag(words, "--wifi");
    let (module_line, kind) = if let Some(from) = option(words, "--from") {
        let path = option(words, "--path").ok_or("--from needs --path: where the driver lies in the Linux tree (drivers/net/ethernet/intel/e1000)")?;
        let path = path.trim_matches('/');
        if path.contains("..") || !path.starts_with("drivers/") {
            return Err(String::from("--path is a directory of the Linux tree under drivers/"));
        }
        let count = copy_tree(from.trim_end_matches('/'), &format!("{dir}/linux/{path}"))?;
        if count == 0 {
            return Err(format!("{from}: no files"));
        }
        println(&format!("ddk: copied {count} files of {from} into {dir}/linux/{path}"));
        let kind = if path.starts_with("drivers/net/") { "net" } else { "other" };
        (format!("{module} linux/{path}"), kind)
    } else {
        let template = option(words, "--template").unwrap_or("empty");
        if !matches!(template, "net" | "empty") {
            return Err(String::from("--template is net or empty"));
        }
        let from = format!("{DDK}/share/templates/{template}-pci");
        let mut objects = Vec::new();
        for rel in walk(&from) {
            let text = read_text(&format!("{from}/{rel}")).unwrap_or_default();
            let text = text
                .replace("@NAME@", &module)
                .replace("@VENDOR@", &format!("0x{:04x}", pci.0))
                .replace("@DEVICE@", &format!("0x{:04x}", pci.1));
            let rel = rel.replace("TEMPLATE", &module);
            if let Some(stem) = rel.strip_prefix("src/").and_then(|r| r.strip_suffix(".c")) {
                objects.push(format!("{stem}.o"));
            }
            let target = format!("{dir}/{rel}");
            if let Some((parent, _)) = target.rsplit_once('/') {
                mkdir_p(parent)?;
            }
            write_file(&target, text.as_bytes(), 0o644)?;
        }
        if objects.is_empty() {
            return Err(format!("the template {from} is empty (is the DDK installed?)"));
        }
        println(&format!("ddk: template {template}-pci -> {dir}/src"));
        (format!("{module} src {}", objects.join(" ")), if template == "net" { "net" } else { "other" })
    };
    let cfg = format!(
        "# FossAi DDK project (ddk help, /opt/ddk/AGENTS.md)\nname={name}\npci={:04x}:{:04x}\nkind={kind}\nwifi={}\n\
         # module=<module> <directory in the project> [CONFIG_X ...] [file.o ...] [+file.o] [-file.o]\n\
         # - the syntax of tools/ldhost/linux/MODULES; several lines for several modules (a library first)\n\
         module={module_line}\n",
        pci.0,
        pci.1,
        u8::from(wifi)
    );
    write_file(&format!("{dir}/driver.cfg"), cfg.as_bytes(), 0o644)?;
    println(&format!("ddk: project {dir} for {:04x}:{:04x}; next: ddk build {name}", pci.0, pci.1));
    Ok(())
}

/// `ddk new --lang rust`: a cargo project from the template of ddk-rust.
fn new_rust(name: &str, pci: (u16, u16), dir: &str, template: &str) -> Res {
    if !matches!(template, "net" | "empty") {
        return Err(String::from("--template is net or empty"));
    }
    let from = format!("{DDK_RUST}/share/templates/rust-{template}");
    let files = walk(&from);
    if files.is_empty() {
        return Err(format!("the template {from} is empty (is ddk-rust installed?)"));
    }
    for rel in files {
        let text = read_text(&format!("{from}/{rel}")).unwrap_or_default();
        let text = text
            .replace("@NAME@", name)
            .replace("@VENDOR_HEX@", &format!("{:04x}", pci.0))
            .replace("@DEVICE_HEX@", &format!("{:04x}", pci.1))
            .replace("@VENDOR@", &format!("0x{:04x}", pci.0))
            .replace("@DEVICE@", &format!("0x{:04x}", pci.1));
        let target = format!("{dir}/{rel}");
        if let Some((parent, _)) = target.rsplit_once('/') {
            mkdir_p(parent)?;
        }
        write_file(&target, text.as_bytes(), 0o644)?;
    }
    let kind = if template == "net" { "net" } else { "other" };
    let cfg = format!(
        "# FossAi DDK project in Rust (ddk help, /opt/ddk/AGENTS.md - \"Rust\")\nname={name}\npci={:04x}:{:04x}\nkind={kind}\nlang=rust\n\
         # the driver: Cargo.toml and src/ (crate fossai-driver); ddk build runs cargo offline\n",
        pci.0, pci.1
    );
    write_file(&format!("{dir}/driver.cfg"), cfg.as_bytes(), 0o644)?;
    println(&format!("ddk: template rust-{template} -> {dir}/src (Rust, crate fossai-driver)"));
    println(&format!("ddk: project {dir} for {:04x}:{:04x}; next: ddk build {name}", pci.0, pci.1));
    Ok(())
}

/// The PCI devices of this machine (`lspci` of the DDK): place, id, class,
/// driver, state; a card without a driver is marked.
fn devices_list() -> Res {
    let mut buffer = vec![0u8; 16 * 1024];
    let got = devices(&mut buffer);
    let text = String::from_utf8_lossy(&buffer[..(got.max(0) as usize).min(buffer.len())]).into_owned();
    println("place         id         class  driver / state");
    for line in text.lines().filter(|l| l.starts_with("pci\t")) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 6 {
            continue;
        }
        let none = f[4] == "-";
        println(&format!("{:<13} {:<10} {:<6} {} / {}{}", f[1], f[2], f[3], f[4], f[5], if none { "   <- no driver: a job for the DDK" } else { "" }));
    }
    println("(the drivers of Linux the system already has: /opt/ddk/share/ddk/MODULES, MODULES.wifi)");
    Ok(())
}

fn list() -> Res {
    let mode = read_text(CFG).unwrap_or_default();
    println(&format!(
        "ddk: driver developer mode is {}",
        if value(&mode, "devmode") == Some("1") { "on" } else { "off (ddk devmode on)" }
    ));
    let root = format!("{}/ddk", home());
    for (name, dir) in list_dir(&root) {
        if !dir {
            continue;
        }
        match load(&format!("{root}/{name}")) {
            Ok(p) => println(&format!(
                "  {name}: pci {}, {} module(s), {}",
                p.ids(),
                p.modules.len(),
                if exists(&p.binary()) { "built" } else { "not built" }
            )),
            Err(e) => println(&format!("  {name}: {e}")),
        }
    }
    Ok(())
}

// ── Build ───────────────────────────────────────────────────────────────────

struct Module {
    name: String,
    dir: String,
    sources: Vec<String>,
    includes: Vec<String>,
}

/// `<module>-objs`/`-y`/`-$(CONFIG_X)` of a Kbuild Makefile (as xtask's
/// `ldhost_c::makefile_sources`).
fn makefile_sources(text: &str, module: &str, configs: &[String]) -> Vec<String> {
    let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut objects = Vec::new();
    for line in joined.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((left, right)) = line.split_once(":=").or_else(|| line.split_once("+=")) else { continue };
        let left = left.trim();
        let wanted = left == format!("{module}-objs")
            || left == format!("{module}-y")
            || configs.iter().any(|c| left == format!("{module}-$({c})"));
        if wanted {
            objects.extend(right.split_whitespace().filter_map(|w| w.strip_suffix(".o")).map(|s| format!("{s}.c")));
        }
    }
    if objects.is_empty() {
        let one = format!("{module}.o");
        let single = joined.lines().any(|line| {
            let line = line.split('#').next().unwrap_or("").trim();
            line.starts_with("obj-") && line.split_once("+=").or_else(|| line.split_once(":=")).is_some_and(|(_, r)| r.split_whitespace().any(|w| w == one))
        });
        if single {
            objects.push(format!("{module}.c"));
        }
    }
    objects
}

fn makefile_includes(text: &str, dir: &str) -> Vec<String> {
    let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut out = Vec::new();
    for line in joined.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((left, right)) = line.split_once(":=").or_else(|| line.split_once("+=")) else { continue };
        if !matches!(left.trim(), "ccflags-y" | "subdir-ccflags-y") {
            continue;
        }
        let mut words = right.split_whitespace();
        while let Some(word) = words.next() {
            let path = match word.strip_prefix("-I") {
                Some("") => words.next().unwrap_or(""),
                Some(p) => p,
                None => continue,
            };
            if let Some(rest) = path.strip_prefix("$(src)") {
                let rest = rest.trim_matches('/');
                if !rest.is_empty() {
                    let full = format!("{dir}/{rest}");
                    if !out.contains(&full) {
                        out.push(full);
                    }
                }
            }
        }
    }
    out
}

fn modules_of(p: &Project) -> Res<Vec<Module>> {
    let mut out = Vec::new();
    for line in &p.modules {
        let mut words = line.split_whitespace();
        let (Some(name), Some(dir)) = (words.next(), words.next()) else {
            return Err(format!("module={line}: <module> <directory> ..."));
        };
        if !valid_name(name) {
            return Err(format!("module {name}: a C identifier is needed"));
        }
        if dir.contains("..") {
            return Err(format!("module {name}: the directory stays inside the project"));
        }
        let dir = format!("{}/{}", p.dir, dir.trim_matches('/'));
        let words: Vec<&str> = words.collect();
        let added: Vec<&str> = words.iter().filter_map(|w| w.strip_prefix('+')).collect();
        let dropped: Vec<&str> = words.iter().filter_map(|w| w.strip_prefix('-')).collect();
        let objects: Vec<&str> = words.iter().copied().filter(|w| !w.starts_with('+') && !w.starts_with('-') && w.ends_with(".o")).collect();
        let configs: Vec<String> = words.iter().copied().filter(|w| !w.starts_with('+') && !w.starts_with('-') && !w.ends_with(".o")).map(str::to_string).collect();
        let makefile = read_text(&format!("{dir}/Makefile")).unwrap_or_default();
        let mut files: Vec<String> = if objects.is_empty() {
            makefile_sources(&makefile, name, &configs)
        } else {
            objects.iter().map(|o| format!("{}.c", o.trim_end_matches(".o"))).collect()
        };
        files.retain(|f| !dropped.iter().any(|d| format!("{}.c", d.trim_end_matches(".o")) == *f));
        files.extend(added.iter().map(|a| format!("{}.c", a.trim_end_matches(".o"))));
        if files.is_empty() {
            return Err(format!("module {name}: the Makefile of {dir} names no object of it; list them on the module= line"));
        }
        let sources: Vec<String> = files.into_iter().map(|f| format!("{dir}/{f}")).collect();
        for source in &sources {
            if !exists(source) {
                return Err(format!("module {name}: no {source}"));
            }
        }
        out.push(Module { name: name.to_string(), includes: makefile_includes(&makefile, &dir), dir, sources });
    }
    Ok(out)
}

/// `<module>-<stem>.o`; a source in a subdirectory carries it in the name.
fn object_of(out: &str, module: &Module, source: &str) -> String {
    let rel = source.strip_prefix(&module.dir).unwrap_or(source).trim_start_matches('/');
    let stem = rel.strip_suffix(".c").unwrap_or(rel).replace('/', "_");
    format!("{out}/{}-{stem}.o", module.name)
}

/// One word of a response file of clang/lld, quoted.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn newest_header(dir: &str) -> i64 {
    walk(dir).iter().filter(|f| f.ends_with(".h")).map(|f| mtime_of(&format!("{dir}/{f}"))).max().unwrap_or(0)
}

fn host_lib(p: &Project) -> String {
    format!("{DDK}/host/lib/{}", if p.wifi { "wifi" } else { "net" })
}

fn compile(p: &Project, rsp_dir: &str, source: &str, object: &str, args: &[String], log: &mut String) -> Res {
    let stem = object.rsplit('/').next().unwrap_or("x").trim_end_matches(".o");
    let rsp = format!("{rsp_dir}/{stem}.rsp");
    let mut text = String::new();
    for arg in args {
        text.push_str(&quoted(arg));
        text.push('\n');
    }
    text.push_str("-c\n");
    text.push_str(&quoted(source));
    text.push_str("\n-o\n");
    text.push_str(&quoted(object));
    text.push('\n');
    write_file(&rsp, text.as_bytes(), 0o644)?;
    let short = source.strip_prefix(&p.dir).unwrap_or(source).trim_start_matches('/');
    println(&format!("ddk: cc {short}"));
    log.push_str(&format!("== cc {short}\n"));
    let code = run_tool(&format!("{LLVM} clang @{rsp}"), log);
    if code != 0 {
        let _ = remove(object);
        return Err(format!("{short} did not compile (clang {code}); the full log: {}/build.log", p.build_dir()));
    }
    Ok(())
}

fn build(p: &Project) -> Res {
    if p.rust() {
        return build_rust(p);
    }
    if !exists(&format!("{DDK}/host/cflags")) {
        return Err(String::from("the DDK is not installed (/opt/ddk): Settings -> Apps -> Network components -> DDK, or `ui components add ddk`"));
    }
    let out = p.build_dir();
    let objects_dir = format!("{out}/obj");
    let rsp_dir = format!("{out}/rsp");
    mkdir_p(&objects_dir)?;
    mkdir_p(&rsp_dir)?;
    let mut log = format!("ddk build {} at {}\n", p.name, time_now());
    let build_started = uptime_ms();
    let modules = modules_of(p)?;
    let cflags: Vec<String> = read_text(&format!("{DDK}/host/cflags"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect();
    let mut common = cflags.clone();
    common.push(format!("-I{DDK}/host/include/compat"));
    if is_dir(&format!("{}/include", p.dir)) {
        common.push(format!("-I{}/include", p.dir));
    }
    common.push(format!("-I{DDK}/host/include/linux"));
    common.push(format!("-I{DDK}/host/include/linux/uapi"));
    let shim_h = format!("{}/ddk_shim.h", p.dir);
    if exists(&shim_h) {
        common.push(String::from("-include"));
        common.push(shim_h.clone());
    }
    // A changed header of the project (or the DDK) rebuilds everything.
    let newest = newest_header(&p.dir).max(mtime_of(&format!("{DDK}/host/cflags"))).max(mtime_of(&format!("{}/driver.cfg", p.dir)));
    let fresh = |object: &str, source: &str| {
        let o = mtime_of(object);
        o > 0 && o >= mtime_of(source) && o >= newest
    };
    let mut objects = Vec::new();
    let mut compiled = 0;
    for module in &modules {
        for source in &module.sources {
            let object = object_of(&objects_dir, module, source);
            objects.push(object.clone());
            if fresh(&object, source) {
                continue;
            }
            let mut args = common.clone();
            args.push(String::from("-w"));
            args.push(format!("-I{}", module.dir));
            for include in &module.includes {
                args.push(format!("-I{include}"));
            }
            let stem = source.rsplit('/').next().unwrap_or("x").trim_end_matches(".c");
            args.push(format!("-DKBUILD_MODNAME=\"{}\"", module.name));
            args.push(format!("-DKBUILD_BASENAME=\"{stem}\""));
            args.push(format!("-DLDH_MODULE={}", module.name));
            compile(p, &rsp_dir, source, &object, &args, &mut log)?;
            compiled += 1;
        }
    }
    // The shim: what the layer lacks, the driver's own (GPL-2.0).
    let shim = format!("{}/ddk_shim.c", p.dir);
    if exists(&shim) {
        let object = format!("{objects_dir}/ddk_shim.o");
        objects.push(object.clone());
        if !fresh(&object, &shim) {
            let mut args = common.clone();
            args.extend(["-Wall", "-Wno-pointer-sign", "-Wno-unused-function"].map(String::from));
            args.push(format!("-DKBUILD_MODNAME=\"{}\"", modules[0].name));
            compile(p, &rsp_dir, &shim, &object, &args, &mut log)?;
            compiled += 1;
        }
    }
    // The table of module_init()s (as xtask's ldhost_c::build): the stack of
    // Wi-Fi first when the driver is one.
    let mut names: Vec<String> = Vec::new();
    if p.wifi {
        names.extend(read_text(&format!("{DDK}/host/lib/wifi/modules")).unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string));
    }
    names.extend(modules.iter().map(|m| m.name.clone()));
    let mut table = String::from("// Generated by ddk build. SPDX-License-Identifier: GPL-2.0-only\n");
    for name in &names {
        table.push_str(&format!("__attribute__((weak)) int ldh_module_init_{name}(void) {{ return 0; }}\n"));
    }
    table.push_str("int (*const ldh_module_inits[])(void) = {\n");
    for name in &names {
        table.push_str(&format!("\tldh_module_init_{name},\n"));
    }
    table.push_str("\t0\n};\nconst char *const ldh_module_names[] = {\n");
    for name in &names {
        table.push_str(&format!("\t\"{name}\",\n"));
    }
    table.push_str("\t0\n};\n");
    for name in &names {
        table.push_str(&format!("int ldh_late_init_{name}(void) __attribute__((weak));\n"));
    }
    table.push_str("int (*const ldh_module_late_inits[])(void) = {\n");
    for name in &names {
        table.push_str(&format!("\tldh_late_init_{name},\n"));
    }
    table.push_str(&format!("\t0\n}};\nconst int ldh_module_late_count = {};\n", names.len()));
    // The firmware of the project (`firmware/`), laid into the package by `ddk run`.
    table.push_str(&format!("const char *const ldh_firmware_dir_extra = \"/opt/{}/firmware/\";\n", p.package()));
    let table_c = format!("{out}/modules.c");
    let table_o = format!("{objects_dir}/modules.o");
    if read_text(&table_c).as_deref() != Some(table.as_str()) || !exists(&table_o) {
        write_file(&table_c, table.as_bytes(), 0o644)?;
        compile(p, &rsp_dir, &table_c, &table_o, &cflags, &mut log)?;
    }
    objects.push(table_o);

    // Link: the Rust part of the host, the layer, the driver, compiler_builtins.
    let lib = host_lib(p);
    let mut link = String::new();
    for flag in read_text(&format!("{DDK}/host/link-flags")).unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        link.push_str(&quoted(flag));
        link.push('\n');
    }
    // No dynamic linker: an undefined weak symbol (`ldh_late_init_<module>`
    // of a module without late_initcall) resolves to 0 instead of a dynamic
    // relocation against it - the self-relocation of the host knows only
    // RELATIVE ones (lld makes R_X86_64_64 for it in a plain -pie).
    link.push_str("--no-dynamic-linker\n");
    link.push_str(&format!("--script\n{}\n-o\n{}\n", quoted(&format!("{DDK}/host/ldhost.ld")), quoted(&p.binary())));
    for (name, _) in list_dir(&format!("{DDK}/host/lib/rust")) {
        if name.ends_with(".o") {
            link.push_str(&quoted(&format!("{DDK}/host/lib/rust/{name}")));
            link.push('\n');
        }
    }
    for (name, _) in list_dir(&lib) {
        if name.ends_with(".o") {
            link.push_str(&quoted(&format!("{lib}/{name}")));
            link.push('\n');
        }
    }
    for object in &objects {
        link.push_str(&quoted(object));
        link.push('\n');
    }
    link.push_str(&quoted(&format!("{DDK}/host/lib/rust/libcompiler_builtins.rlib")));
    link.push('\n');
    let link_rsp = format!("{rsp_dir}/link.rsp");
    write_file(&link_rsp, link.as_bytes(), 0o644)?;
    println(&format!("ddk: ld ldhost-{}", p.name));
    log.push_str("== ld\n");
    let _ = remove(&p.binary());
    let code = run_tool(&format!("{LLVM} ld.lld @{link_rsp}"), &mut log);
    append_file(&format!("{out}/build.log"), &log);
    if code != 0 || !exists(&p.binary()) {
        return Err(format!(
            "the host did not link (ld.lld {code}): an undefined symbol is a function of the kernel the layer lacks - write it in {}/ddk_shim.c (/opt/ddk/AGENTS.md, step 4)",
            p.dir
        ));
    }
    // The cards the driver claims: its pci_device_id tables.
    let mut claims: Vec<(u16, u16)> = Vec::new();
    for object in &objects {
        if let Some(bytes) = read_file(object) {
            for id in pci_ids(&bytes) {
                if !claims.contains(&id) {
                    claims.push(id);
                }
            }
        }
    }
    let text: Vec<String> = claims.iter().map(|(v, d)| format!("{v:04x}:{d:04x}")).collect();
    write_file(&format!("{out}/claims"), format!("{}\n", text.join(" ")).as_bytes(), 0o644)?;
    let size = read_file(&p.binary()).map_or(0, |b| b.len());
    println(&format!(
        "ddk: built {} ({} KiB, {compiled} file(s) compiled in {} s); the driver claims {} card(s)",
        p.binary(),
        size / 1024,
        uptime_ms().saturating_sub(build_started) / 1000,
        claims.len()
    ));
    for id in &p.pci {
        if !claims.contains(id) {
            return Err(format!(
                "the pci_device_id tables of the driver do not name {:04x}:{:04x}: the host would not give it this card (add the id to the table, or check --pci)",
                id.0, id.1
            ));
        }
    }
    println(&format!("ddk: next: ddk run {}", p.name));
    Ok(())
}

/// `ddk build` of a driver in Rust: cargo of ddk-rust, offline, in the
/// project (`build/target`, `build/cargo-home`); the cards it claims are the
/// `pci=` of `driver.cfg`.
fn build_rust(p: &Project) -> Res {
    if !exists(&format!("{DDK_RUST}/bin/ddk-cargo")) {
        return Err(String::from("Rust for drivers is not installed (/opt/ddk-rust): `ui components add ddk-rust` or Settings -> System -> For developers"));
    }
    if !exists(&format!("{}/Cargo.toml", p.dir)) {
        return Err(format!("{}/Cargo.toml is missing (ddk new --lang rust)", p.dir));
    }
    let out = p.build_dir();
    mkdir_p(&out)?;
    let mut log = format!("ddk build {} (rust) at {}\n", p.name, time_now());
    let started = uptime_ms();
    println(&format!("ddk: cargo build --release ({RUST_TARGET}, offline; Rust {})", read_text(&format!("{DDK_RUST}/share/rust-version")).unwrap_or_default().trim()));
    let old = mtime_of(&p.binary());
    let mut quiet = String::new();
    let code = run_tool(&format!("{BASH} {DDK_RUST}/bin/ddk-cargo {} build --release", p.dir), &mut quiet);
    // cargo writes into build/cargo.log (see ddk-cargo of ddk-rust).
    let cargo_log = read_text(&format!("{out}/cargo.log")).unwrap_or_default();
    print(&cargo_log);
    log.push_str(&quiet);
    log.push_str(&cargo_log);
    append_file(&format!("{out}/build.log"), &log);
    if code != 0 || !exists(&p.binary()) {
        return Err(format!(
            "cargo did not build the driver (cargo {code}): the error is above and in {out}/build.log - fix src/, then ddk build again (/opt/ddk/AGENTS.md, «Rust»)"
        ));
    }
    let ids = p.ids();
    write_file(&format!("{out}/claims"), format!("{ids}\n").as_bytes(), 0o644)?;
    let size = read_file(&p.binary()).map_or(0, |b| b.len());
    let fresh = if mtime_of(&p.binary()) != old { "built" } else { "up to date" };
    println(&format!(
        "ddk: built {} ({} KiB, {fresh}, {} s); the driver serves {} card(s): {ids}",
        p.binary(),
        size / 1024,
        uptime_ms().saturating_sub(started) / 1000,
        p.pci.len()
    ));
    println(&format!("ddk: next: ddk run {}", p.name));
    Ok(())
}

/// `(vendor, device)` of the `pci_device_id` tables of an object: symbols
/// `__ldh_devtable_pci_*` of the layer, 40-byte entries (as xtask's
/// `ldhost_c::pci_ids`).
fn pci_ids(bytes: &[u8]) -> Vec<(u16, u16)> {
    const PREFIX: &[u8] = b"__ldh_devtable_pci_";
    let u16_at = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let u64_at = |at: usize| bytes.get(at..at + 8).map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]));
    let mut out = Vec::new();
    if bytes.get(0..4) != Some(b"\x7fELF".as_slice()) || bytes.get(4) != Some(&2) {
        return out;
    }
    let (Some(shoff), Some(shentsize), Some(shnum)) = (u64_at(0x28), u16_at(0x3A), u16_at(0x3C)) else { return out };
    let section = |index: usize| -> Option<(u32, u64, u64, u32, u64)> {
        let at = shoff as usize + index * usize::from(shentsize);
        Some((u32_at(at + 4)?, u64_at(at + 0x18)?, u64_at(at + 0x20)?, u32_at(at + 0x28)?, u64_at(at + 0x38)?))
    };
    for index in 0..usize::from(shnum) {
        let Some((kind, offset, size, link, entsize)) = section(index) else { continue };
        if kind != 2 || entsize == 0 {
            continue;
        }
        let Some((_, str_off, str_size, _, _)) = section(link as usize) else { continue };
        let Some(strings) = bytes.get(str_off as usize..(str_off + str_size) as usize) else { continue };
        for sym in 0..(size / entsize) as usize {
            let at = offset as usize + sym * entsize as usize;
            let (Some(name), Some(shndx), Some(value), Some(len)) = (u32_at(at), u16_at(at + 6), u64_at(at + 8), u64_at(at + 16)) else { continue };
            let name = &strings[(name as usize).min(strings.len())..];
            let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
            if !name.starts_with(PREFIX) || shndx == 0 || shndx >= 0xFF00 {
                continue;
            }
            let Some((_, sec_off, sec_size, _, _)) = section(usize::from(shndx)) else { continue };
            if value + len > sec_size {
                continue;
            }
            let start = (sec_off + value) as usize;
            let Some(table) = bytes.get(start..start + len as usize) else { continue };
            for entry in table.chunks_exact(40) {
                let word = |at: usize| u32::from_le_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]]);
                let (vendor, device, class) = (word(0), word(4), word(16));
                if vendor == 0 && device == 0 && class == 0 {
                    break;
                }
                if vendor <= 0xFFFF && device <= 0xFFFF && !out.contains(&(vendor as u16, device as u16)) {
                    out.push((vendor as u16, device as u16));
                }
            }
        }
    }
    out
}

// ── Developer mode and the package ─────────────────────────────────────────

fn key_path() -> String {
    format!("{}/.config/ddk/devkey", home())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex32(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (at, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[at * 2..at * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn signing_key() -> Option<ed25519_dalek::SigningKey> {
    unhex32(&read_text(&key_path())?).map(|seed| ed25519_dalek::SigningKey::from_bytes(&seed))
}

fn devmode_state() -> (bool, String) {
    let text = read_text(CFG).unwrap_or_default();
    (value(&text, "devmode") == Some("1"), value(&text, "key").unwrap_or("").to_string())
}

fn devmode(verb: &str) -> Res {
    match verb {
        "status" => {
            let (on, key) = devmode_state();
            let mine = signing_key().map(|k| hex(k.verifying_key().as_bytes())).unwrap_or_default();
            println(&format!("ddk: driver developer mode: {}", if on { "on" } else { "off" }));
            if on {
                println(&format!("ddk: trusted developer key {}{}", &key[..key.len().min(16)], if !mine.is_empty() && mine == key { " (yours)" } else { " (not this account's key)" }));
            }
            Ok(())
        }
        "on" => {
            let key = match signing_key() {
                Some(key) => key,
                None => {
                    let mut seed = [0u8; 32];
                    if !random(&mut seed) {
                        return Err(String::from("no random numbers"));
                    }
                    mkdir_p(&format!("{}/.config/ddk", home()))?;
                    write_file(&key_path(), format!("{}\n", hex(&seed)).as_bytes(), 0o600)?;
                    let _ = chmod(&key_path(), 0o600);
                    println(&format!("ddk: made the developer key of this machine: {} (keep it to yourself)", key_path()));
                    ed25519_dalek::SigningKey::from_bytes(&seed)
                }
            };
            let public = hex(key.verifying_key().as_bytes());
            let answer = confirmed(&format!("devmode on {public}"))?;
            print(&answer);
            let (on, trusted) = devmode_state();
            if !on || trusted != public {
                return Err(String::from("the system did not turn the mode on"));
            }
            println("ddk: driver developer mode is on: packages ddk-* signed by your key install on this machine only");
            Ok(())
        }
        "off" => {
            let answer = confirmed("devmode off")?;
            print(&answer);
            println("ddk: driver developer mode is off: packages ddk-* are no longer trusted or started");
            Ok(())
        }
        _ => Err(String::from("ddk devmode on|off|status")),
    }
}

fn package(p: &Project, key: &ed25519_dalek::SigningKey) -> Res<Vec<u8>> {
    use ed25519_dalek::Signer;
    let binary = read_file(&p.binary()).ok_or("no build: ddk build first")?;
    let mut builder = fpk::build::Builder::new(fpk::Kind::Package, &p.package(), &format!("1.{}", time_now()));
    builder.field("summary", &format!("Driver {} built by the DDK on this machine (developer build, not from FossAi)", p.name));
    builder.field("permissions", "devices");
    builder.field("drives", &p.ids());
    builder.field("driver", &p.program());
    builder.field("devbuild", "1");
    builder.file(&fpk::build::Entry { path: p.program(), mode: 0o755, uid: 0, gid: 0, data: binary });
    let cfg = read_file(&format!("{}/driver.cfg", p.dir)).unwrap_or_default();
    builder.file(&fpk::build::Entry { path: String::from("share/ddk/driver.cfg"), mode: 0o644, uid: 0, gid: 0, data: cfg });
    // Firmware the driver asks for (`request_firmware("vendor/x.bin")`): the
    // project's `firmware/vendor/x.bin` -> /opt/ddk-<name>/firmware/vendor/x.bin.
    let firmware = format!("{}/firmware", p.dir);
    for rel in walk(&firmware) {
        let data = read_file(&format!("{firmware}/{rel}")).ok_or_else(|| format!("cannot read firmware/{rel}"))?;
        builder.file(&fpk::build::Entry { path: format!("firmware/{rel}"), mode: 0o644, uid: 0, gid: 0, data });
    }
    let mut bytes = builder.finish();
    let digest = fpk::build::digest_of(&bytes);
    let signature = key.sign(&digest);
    fpk::build::seal(&mut bytes, fpk::SIGNATURE_ED25519, &signature.to_bytes());
    Ok(bytes)
}

fn ask_drvd(request: &str) -> Res {
    let path = format!("{ASK_DIR}/{request}");
    let _ = remove(&path);
    let fd = create(&path, 0o644);
    if fd < 0 {
        return Err(format!("cannot leave the request in {ASK_DIR} ({fd}); is drvd running?"));
    }
    close(fd);
    Ok(())
}

/// Lines of the kernel log with `word`, the last `count`.
fn klog(word: &str, count: usize) -> Vec<String> {
    kernel_lines(&format!("dmesg {word} {count}"))
}

fn run(p: &Project) -> Res {
    let (on, trusted) = devmode_state();
    if !on {
        return Err(String::from("the driver developer mode is off: ddk devmode on (the person confirms it on the screen)"));
    }
    let key = signing_key().ok_or("no developer key of this account: ddk devmode on")?;
    if hex(key.verifying_key().as_bytes()) != trusted {
        return Err(String::from("the system trusts another developer key: ddk devmode on (again, from this account)"));
    }
    if !exists(&p.binary()) {
        build(p)?;
    }
    let bytes = package(p, &key)?;
    let spool = format!("{SPOOL}/{}.fpk", p.package());
    write_file(&spool, &bytes, 0o644).map_err(|e| format!("{e} (drvd makes {SPOOL})"))?;
    write_file(&format!("{}/{}.fpk", p.build_dir(), p.package()), &bytes, 0o644)?;
    let since = klog("drvd", 400).len();
    let _ = since;
    let started_at = uptime_ms();
    let marker = format!("drvd: started /opt/{}/{} for", p.package(), p.program());
    ask_drvd(&format!("devrun-{}", p.package()))?;
    println(&format!("ddk: asked drvd to install {} and start it for {}", p.package(), p.ids()));
    let mut started = false;
    while uptime_ms().saturating_sub(started_at) < 90_000 {
        sleep_ms(1_000);
        let lines = klog("drvd", 60);
        if lines.iter().any(|l| l.contains(&marker)) {
            started = true;
            break;
        }
        if let Some(line) = lines.iter().rev().find(|l| l.contains(&p.package()) && (l.contains("refus") || l.contains("cannot") || l.contains("not "))) {
            return Err(format!("drvd: {line}"));
        }
    }
    if !started {
        return Err(String::from("drvd did not start the driver in 90 s (ddk log)"));
    }
    println(&format!("ddk: the driver runs; its log for 15 s:"));
    sleep_ms(15_000);
    let text = collect_log(p);
    print(&text);
    write_file(&format!("{}/run.log", p.build_dir()), text.as_bytes(), 0o644)?;
    // The host died after the start (a crash, a refused call): say so here,
    // not only in `ddk test`.
    let lines = klog("drvd", 60);
    let from = lines.iter().rposition(|l| l.contains(&marker)).unwrap_or(0);
    if let Some(line) = lines[from..].iter().find(|l| l.contains(&format!("/opt/{}/{} for", p.package(), p.program())) && l.contains("stopped")) {
        return Err(format!("the driver stopped after the start: {line} (the reason is above the line in {}/run.log, ddk log)", p.build_dir()));
    }
    println(&format!("ddk: kept in {}/run.log; next: ddk test {}", p.build_dir(), p.name));
    Ok(())
}

fn collect_log(p: &Project) -> String {
    let mut text = String::new();
    let ids: Vec<String> = p.pci.iter().map(|(v, d)| format!("{v:04x}:{d:04x}")).collect();
    for line in klog("drvd", 80) {
        if line.contains(&p.package()) || ids.iter().any(|id| line.contains(id.as_str())) {
            text.push_str(&line);
            text.push('\n');
        }
    }
    text.push_str(&format!("-- {} --\n", p.log_word()));
    for line in klog(p.log_word(), 300) {
        text.push_str(&line);
        text.push('\n');
    }
    text
}

fn stop(p: &Project) -> Res {
    ask_drvd(&format!("devstop-{}", p.package()))?;
    println(&format!("ddk: asked drvd to remove {}; the card goes back to its usual driver", p.package()));
    Ok(())
}

fn log(p: &Project) -> Res {
    let text = collect_log(p);
    if text.trim() == format!("-- {} --", p.log_word()) {
        println("ddk: nothing in the kernel log (is the driver developer mode on? ddk devmode status)");
    }
    print(&text);
    let _ = write_file(&format!("{}/log.txt", p.build_dir()), text.as_bytes(), 0o644);
    Ok(())
}

// ── Test ────────────────────────────────────────────────────────────────────

fn ip(address: u32) -> String {
    format!("{}.{}.{}.{}", address >> 24, (address >> 16) & 255, (address >> 8) & 255, address & 255)
}

fn test(p: &Project) -> Res {
    let mut report = format!("ddk test {} ({}) at {}\n", p.name, p.ids(), time_now());
    let mut passed = 0;
    let mut failed = 0;
    let mut check = |report: &mut String, ok: bool, what: &str| {
        let line = format!("ddk test: {} {what}\n", if ok { "ok  " } else { "FAIL" });
        print(&line);
        report.push_str(&line);
        if ok {
            passed += 1;
        } else {
            failed += 1;
        }
    };
    let status = read_text(DRVD_STATUS).unwrap_or_default();
    let running = status.lines().any(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        f.len() >= 6 && f[0] == "device" && p.ids().contains(f[2]) && f[3] == "running" && f[5] == p.package()
    });
    check(&mut report, running, &format!("drvd runs {} for the card", p.package()));
    let host = klog(p.log_word(), 400);
    if p.rust() {
        // fossai-driver: `<name>: vvvv:dddd taken (handle N)`, a panic or a
        // failed start is `<name>: panic at` / `<name>: stopped:`.
        let own = |l: &String| l.contains(&format!("{}: ", p.name));
        let taken = host.iter().any(|l| own(l) && l.contains(" taken (handle ") && p.pci.iter().any(|(v, d)| l.contains(&format!("{v:04x}:{d:04x}"))));
        check(&mut report, taken, "the driver took the card (SYS_DEVICE_OPEN)");
        let broke = host.iter().any(|l| own(l) && (l.contains(": panic at") || l.contains(": stopped:") || l.contains("did not start")));
        check(&mut report, !broke, "no panic and no failed start in the log");
    } else {
        let first = p.modules.first().and_then(|m| m.split_whitespace().next()).unwrap_or("");
        let claimed = host.iter().any(|l| l.contains("linux driver ") && l.contains(" claims ") && p.pci.iter().any(|(v, d)| l.contains(&format!("{v:04x}:{d:04x}"))));
        check(&mut report, claimed, &format!("the host gave the card to the driver (probe of {first})"));
        let failed_probe = host.iter().any(|l| l.contains("probe") && (l.contains("failed") || l.contains("error -")));
        check(&mut report, !failed_probe, "no failed probe in the log");
    }
    if p.kind == "net" {
        let registered = host.iter().any(|l| l.contains("registered eth") || l.contains("is a network interface"));
        check(&mut report, registered, "the driver registered a network interface");
        let mut info = NetInfo::default();
        let mut lease = false;
        let started = uptime_ms();
        while uptime_ms().saturating_sub(started) < 60_000 {
            if netinfo(&mut info) >= 0 && info.present != 0 && info.address != 0 {
                lease = true;
                break;
            }
            sleep_ms(1_000);
        }
        check(&mut report, lease, &format!("DHCP gave an address ({})", ip(info.address)));
        let gateway = if info.gateway != 0 { info.gateway } else { info.address & 0xFFFF_FF00 | 2 };
        let replies = if lease { kernel_lines(&format!("ping {} 3", ip(gateway))) } else { Vec::new() };
        let answered = replies.iter().any(|l| l.contains("reply from"));
        check(&mut report, answered, &format!("ping {} answers", ip(gateway)));
        sleep_ms(1_000);
        let status = read_text(DRVD_STATUS).unwrap_or_default();
        let alive = status.lines().any(|l| l.starts_with("device\t") && l.contains(&p.package()) && l.contains("\trunning\t"));
        check(&mut report, alive, if p.rust() { "the driver still runs after the traffic" } else { "the host still runs after the traffic" });
    }
    let total = passed + failed;
    let tail = format!("ddk test: {} of {total} passed\n", passed);
    print(&tail);
    report.push_str(&tail);
    report.push_str("-- log --\n");
    report.push_str(&collect_log(p));
    write_file(&format!("{}/test.log", p.build_dir()), report.as_bytes(), 0o644)?;
    if failed > 0 {
        return Err(format!("{failed} check(s) failed; {}/test.log, ddk log", p.build_dir()));
    }
    println(&format!("ddk: all checks passed; next: ddk submit {}", p.name));
    Ok(())
}

// ── Submit ──────────────────────────────────────────────────────────────────

/// Licences a driver may carry: GPL-2.0 in any form, or one that GPL-2.0
/// takes in (the host is GPL-2.0-only).
fn license_ok(expression: &str) -> bool {
    const GPL2: [&str; 4] = ["GPL-2.0", "GPL-2.0-only", "GPL-2.0-or-later", "GPL-2.0+"];
    const PERMISSIVE: [&str; 7] = ["MIT", "BSD-2-Clause", "BSD-3-Clause", "ISC", "BSD-3-Clause-Clear", "X11", "Zlib"];
    let ids: Vec<&str> = expression
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .filter(|w| !w.is_empty() && !matches!(*w, "OR" | "AND" | "WITH" | "or" | "and") && !w.ends_with("-note") && !w.ends_with("-exception"))
        .collect();
    !ids.is_empty() && (ids.iter().any(|id| GPL2.contains(id)) || ids.iter().all(|id| PERMISSIVE.contains(id)))
}

/// Licences a driver in Rust may carry: it is a program of its own on
/// fossai-driver (MIT OR Apache-2.0) and goes into the tree of FossAi
/// (GPL-3.0) as `drivers/contrib/<name>` - any free licence that tree takes.
fn license_ok_rust(expression: &str) -> bool {
    const FREE: [&str; 17] = [
        "GPL-2.0", "GPL-2.0-only", "GPL-2.0-or-later", "GPL-2.0+", "GPL-3.0", "GPL-3.0-only", "GPL-3.0-or-later", "GPL-3.0+",
        "LGPL-2.1-or-later", "LGPL-3.0-or-later", "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "MPL-2.0",
    ];
    let ids: Vec<&str> = expression
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '/')
        .filter(|w| !w.is_empty() && !matches!(*w, "OR" | "AND" | "WITH" | "or" | "and") && !w.ends_with("-exception"))
        .collect();
    let any_or = expression.contains(" OR ") || expression.contains('/');
    !ids.is_empty() && if any_or { ids.iter().any(|id| FREE.contains(id)) } else { ids.iter().all(|id| FREE.contains(id)) }
}

/// `license = "..."` of the `[package]` of a Cargo.toml.
fn cargo_license(text: &str) -> Option<String> {
    let mut in_package = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if in_package {
            if let Some(rest) = line.strip_prefix("license") {
                let rest = rest.trim_start();
                if let Some(value) = rest.strip_prefix('=') {
                    return Some(value.trim().trim_matches('"').to_string());
                }
            }
        }
    }
    None
}

fn spdx(text: &str) -> Option<String> {
    text.lines().take(12).find_map(|l| l.split_once("SPDX-License-Identifier:").map(|(_, r)| r.trim().trim_end_matches("*/").trim().to_string()))
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// The files that go: everything of the driver, none of the build.
fn submitted_files(p: &Project) -> Vec<String> {
    let mut out = Vec::new();
    if p.rust() {
        for rel in walk(&format!("{}/src", p.dir)) {
            out.push(format!("src/{rel}"));
        }
        for one in ["Cargo.toml", "Cargo.lock", "driver.cfg", "README.md", "NOTES.md", "LICENSE", "LICENSE-MIT", "LICENSE-APACHE", "COPYING"] {
            if exists(&format!("{}/{one}", p.dir)) {
                out.push(one.to_string());
            }
        }
        return out;
    }
    for top in ["linux", "src", "include"] {
        for rel in walk(&format!("{}/{top}", p.dir)) {
            out.push(format!("{top}/{rel}"));
        }
    }
    for one in ["ddk_shim.c", "ddk_shim.h", "driver.cfg", "README.md", "NOTES.md"] {
        if exists(&format!("{}/{one}", p.dir)) {
            out.push(one.to_string());
        }
    }
    out
}

fn census_text() -> String {
    let mut buffer = vec![0u8; 16 * 1024];
    let got = devices(&mut buffer);
    let text = String::from_utf8_lossy(&buffer[..(got.max(0) as usize).min(buffer.len())]).into_owned();
    // Only the kind, place, id, class, driver and state: no names, no serials.
    text.lines()
        .filter(|l| l.starts_with("pci\t"))
        .map(|l| l.split('\t').take(6).collect::<Vec<_>>().join("\t"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn fbr(json: &str) -> Res<Vec<u8>> {
    if REPORT_KEY.is_empty() {
        return Err(String::from("this build of FossAi has no report key; a submission file cannot be made"));
    }
    let mut nonce = [0u8; 16];
    let _ = random(&mut nonce);
    let body = json.trim_start().strip_prefix('{').ok_or("bad JSON")?;
    let payload = format!("{{\"nonce\":\"{}\",\"created\":{},{body}", hex(&nonce), time_now());
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(payload.as_bytes(), 9);
    let mut out = Vec::with_capacity(packed.len() + 48);
    out.extend_from_slice(b"FBR1");
    out.push(1);
    out.push(1);
    out.extend_from_slice(&REPORT_KEY_ID.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    out.extend_from_slice(&packed);
    let tag = tls::hkdf::hmac(REPORT_KEY, &[&out]);
    out.extend_from_slice(&tag);
    if out.len() > SUBMIT_MAX {
        return Err(format!("the submission is {} bytes, more than {SUBMIT_MAX}", out.len()));
    }
    Ok(out)
}

fn servers(over: Option<&str>) -> Vec<String> {
    if let Some(url) = over {
        return vec![if url.ends_with('/') { url.to_string() } else { format!("{url}/") }];
    }
    let text = user_progs::config_path(BUG_CONFIG).and_then(|p| read_text(p.as_str())).unwrap_or_else(|| String::from(DEFAULT_SERVERS));
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("server=").map(str::trim))
        .filter(|v| v.starts_with("http://") || v.starts_with("https://"))
        .map(|v| if v.ends_with('/') { v.to_string() } else { format!("{v}/") })
        .collect()
}

fn trust() -> Option<http::Trust<'static>> {
    let path = user_progs::config_path("ca.pem")?;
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
    Some(http::Trust { buffers, roots, now: time_now() as i64 })
}

fn post(file: &[u8], over: Option<&str>) -> Option<String> {
    let mut trust = trust();
    for base in servers(over) {
        let url = format!("{base}api/driver-submit");
        let secure = url.starts_with("https://");
        if secure && trust.is_none() {
            println(&format!("ddk: {url}: skipped, no root certificates (ca.pem)"));
            continue;
        }
        let mut answer = vec![0u8; 4096];
        // SAFETY: the statics belong to this single-threaded program.
        let (wire, body) = unsafe { (&mut *core::ptr::addr_of_mut!(WIRE), &mut *core::ptr::addr_of_mut!(BODY)) };
        let mut io = http::Buffers { wire, body };
        match http::post(&url, "application/octet-stream", file, if secure { trust.as_mut() } else { None }, &mut io, &mut answer) {
            Ok(response) if matches!(response.status, 200 | 201 | 202) => {
                return Some(String::from_utf8_lossy(&answer[..(response.length as usize).min(answer.len())]).into_owned());
            }
            Ok(response) => println(&format!("ddk: {url}: {}", response.status)),
            Err(err) => println(&format!("ddk: {url}: {}", err.text())),
        }
    }
    None
}

fn submit(p: &Project, server: Option<&str>) -> Res {
    let test_log = read_text(&format!("{}/test.log", p.build_dir())).unwrap_or_default();
    let passed = test_log.lines().find(|l| l.starts_with("ddk test: ") && l.contains(" passed")).is_some_and(|l| {
        let mut w = l.trim_start_matches("ddk test: ").split_whitespace();
        let (a, _, b) = (w.next(), w.next(), w.next());
        a.is_some() && a == b
    });
    if !passed {
        return Err(String::from("no passed ddk test: run ddk run and ddk test first (a driver goes to FossAi only after it worked here)"));
    }
    // Licence: every source carries SPDX, and the licence fits GPL-2.0.
    let files = submitted_files(p);
    let mut bad = Vec::new();
    let mut licenses: Vec<(String, String)> = Vec::new();
    let mut bodies: Vec<(String, Vec<u8>)> = Vec::new();
    let mut bytes = 0usize;
    for rel in &files {
        let data = read_file(&format!("{}/{rel}", p.dir)).ok_or_else(|| format!("cannot read {rel}"))?;
        bytes += data.len();
        if p.rust() && rel == "Cargo.toml" {
            match cargo_license(&String::from_utf8_lossy(&data)) {
                Some(id) if license_ok_rust(&id) => licenses.push((rel.clone(), id)),
                Some(id) => bad.push(format!("Cargo.toml: license = \"{id}\" - not a free licence FossAi takes")),
                None => bad.push(String::from("Cargo.toml: no license = \"...\" in [package]")),
            }
        }
        let source = if p.rust() { rel.ends_with(".rs") } else { rel.ends_with(".c") || rel.ends_with(".h") };
        if source {
            let ok = |id: &str| if p.rust() { license_ok_rust(id) } else { license_ok(id) };
            match spdx(&String::from_utf8_lossy(&data[..data.len().min(2048)])) {
                Some(id) if ok(&id) => licenses.push((rel.clone(), id)),
                Some(id) if p.rust() => bad.push(format!("{rel}: SPDX-License-Identifier: {id} - not a free licence FossAi takes")),
                Some(id) => bad.push(format!("{rel}: SPDX-License-Identifier: {id} - not compatible with GPL-2.0")),
                None => bad.push(format!("{rel}: no SPDX-License-Identifier line")),
            }
        }
        bodies.push((rel.clone(), data));
    }
    if !bad.is_empty() {
        for line in &bad {
            println(&format!("ddk: license: {line}"));
        }
        if p.rust() {
            return Err(String::from(
                "refused: Cargo.toml needs license = \"...\" and every .rs an SPDX line, with a free licence (GPL-2.0, GPL-3.0, LGPL, MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0); the template's is `// SPDX-License-Identifier: MIT OR Apache-2.0`",
            ));
        }
        return Err(String::from(
            "refused: every .c/.h must carry an SPDX line with GPL-2.0 (or MIT/BSD/ISC) - the driver host is GPL-2.0-only. Your own files: put `// SPDX-License-Identifier: GPL-2.0-only` as the first line; files of Linux carry theirs already (do not edit them)",
        ));
    }
    let claims = read_text(&format!("{}/claims", p.build_dir())).unwrap_or_default();
    let run_log = read_text(&format!("{}/run.log", p.build_dir())).unwrap_or_default();
    let version = kernel_lines("version").join(" ");
    let cfg = read_text(&format!("{}/driver.cfg", p.dir)).unwrap_or_default();
    let module_lines: Vec<String> = p.modules.iter().map(|l| {
        let mut w: Vec<&str> = l.split_whitespace().collect();
        if w.len() > 1 {
            w[1] = w[1].strip_prefix("linux/").unwrap_or(w[1]);
        }
        w.join(" ")
    }).collect();
    let mut json = String::from("{");
    json.push_str("\"kind\":\"driver-submission\",\"format\":1,");
    json.push_str(&format!("\"name\":\"{}\",", json_escape(&p.name)));
    json.push_str(&format!("\"pci\":\"{}\",", p.ids()));
    json.push_str(&format!("\"claims\":\"{}\",", json_escape(claims.trim())));
    json.push_str(&format!("\"wifi\":{},", p.wifi));
    json.push_str(&format!("\"driver_kind\":\"{}\",", json_escape(&p.kind)));
    json.push_str(&format!("\"lang\":\"{}\",", json_escape(&p.lang)));
    json.push_str(&format!("\"modules\":\"{}\",", json_escape(&module_lines.join("\n"))));
    json.push_str(&format!("\"config\":\"{}\",", json_escape(&cfg)));
    json.push_str(&format!("\"os\":{{\"version\":\"{}\",\"arch\":\"x86_64\"}},", json_escape(version.trim())));
    json.push_str(&format!("\"ddk\":\"{VERSION}\",\"linux\":\"{}\",", json_escape(read_text(&format!("{DDK}/share/ddk/linux-version")).unwrap_or_default().trim())));
    json.push_str(&format!("\"census\":\"{}\",", json_escape(&census_text())));
    json.push_str(&format!("\"test\":\"{}\",", json_escape(&test_log)));
    json.push_str(&format!("\"run_log\":\"{}\",", json_escape(&run_log)));
    json.push_str("\"licenses\":{");
    json.push_str(&licenses.iter().map(|(f, l)| format!("\"{}\":\"{}\"", json_escape(f), json_escape(l))).collect::<Vec<_>>().join(","));
    json.push_str("},\"files\":{");
    json.push_str(&bodies.iter().map(|(f, d)| format!("\"{}\":\"{}\"", json_escape(f), base64(d))).collect::<Vec<_>>().join(","));
    json.push_str("}}");

    // What goes, in the open: a preview file and the summary.
    let mut preview = format!("ddk submit {}: what goes to the FossAi developers\n", p.name);
    preview.push_str(&format!("  driver {}, card(s) {}, claims {}\n  module lines: {}\n  FossAi {}\n", p.name, p.ids(), claims.trim(), module_lines.join("; "), version.trim()));
    preview.push_str("  device census (ids, classes, drivers - no names, no serials):\n");
    for line in census_text().lines() {
        preview.push_str(&format!("    {line}\n"));
    }
    preview.push_str(&format!("  logs: test.log ({} bytes), run.log ({} bytes)\n  files ({}, {} bytes):\n", test_log.len(), run_log.len(), files.len(), bytes));
    for (f, l) in &licenses {
        preview.push_str(&format!("    {f}  [{l}]\n"));
    }
    for (f, _) in bodies.iter().filter(|(f, _)| !licenses.iter().any(|(n, _)| n == f)) {
        preview.push_str(&format!("    {f}\n"));
    }
    let preview_path = format!("{}/submit-preview.txt", p.build_dir());
    write_file(&preview_path, preview.as_bytes(), 0o644)?;
    print(&preview);
    println(&format!("ddk: the same is in {preview_path}"));
    let kib = (json.len() / 1024).max(1);
    confirmed(&format!("consent Отправить драйвер {} разработчикам FossAi: {} файлов, {kib} КБ", p.name, files.len()))?;
    println("ddk: the person agreed");
    let file = fbr(&json)?;
    let name = format!("FossAi-driver-{}-{}.fbr", p.name, time_now());
    let kept = format!("{}/{name}", p.build_dir());
    write_file(&kept, &file, 0o644)?;
    println(&format!("ddk: submission file {kept} ({} bytes)", file.len()));
    match post(&file, server) {
        Some(answer) => {
            println(&format!("ddk: sent; the tracker answered: {}", answer.trim()));
            append_file(&format!("{}/submitted", p.build_dir()), &format!("{} {name} {}\n", time_now(), answer.trim().replace('\n', " ")));
            Ok(())
        }
        None => {
            let desktop = format!("{}/Desktop", home());
            let _ = mkdir_p(&desktop);
            let target = format!("{desktop}/{name}");
            write_file(&target, &file, 0o644)?;
            println(&format!(
                "ddk: no tracker answered; the file is on the Desktop: {target} - upload it at https://game.blueboxproduction.ru/bugs/driver-submissions (button «Загрузить файл»)"
            ));
            Ok(())
        }
    }
}
