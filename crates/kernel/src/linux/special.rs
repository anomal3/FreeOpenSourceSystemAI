//! Особые файлы программ Linux (фаза 71c): `/dev/null`, `/dev/zero`,
//! `/dev/urandom`, `/proc/self/*`, `/proc/cpuinfo`, `/proc/meminfo` и
//! `/sys/devices/system/cpu/*`; файлы сети (`/proc/net`, `/sys/class/net`)
//! собирает `netdev`, `/dev/dri` и sysfs узла DRM — `drm::sysfs`.
//!
//! Это не файловая система, а ответы на несколько путей, которые glibc и
//! большие программы читают на каждом запуске: `sysconf(_SC_NPROCESSORS_ONLN)`
//! — `/sys/devices/system/cpu/online`, границы стека главного потока —
//! `/proc/self/maps`. Содержимое `/proc` собирается в момент открытия, как
//! снимок; устройства отвечают на каждое чтение сами.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::vfs::{DirEntry, Metadata, Node, NodeKind, VfsError, VfsResult};

/// Устройство из `/dev`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Device {
    Null,
    Zero,
    Random,
    /// `/dev/kmsg` (20.11): строка программы — в журнал ядра. Так fps игры
    /// (`fossai-proton` сводит `+fps` Wine раз в 5 с) попадает в журнал на
    /// флешке, даже если игру запустили со стола без терминала.
    Kmsg,
}

/// Не больше стольких строк `/dev/kmsg` в секунду на всех: болтливая
/// программа не должна вытеснить из кольца журнала всё остальное.
const KMSG_LINES_PER_SECOND: u64 = 20;

fn kmsg_write(data: &[u8]) {
    use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static SECOND: AtomicU64 = AtomicU64::new(0);
    static LINES: AtomicU64 = AtomicU64::new(0);
    static DROPPED: AtomicU64 = AtomicU64::new(0);
    let now = crate::time::uptime_ms() / 1000;
    if SECOND.swap(now, Relaxed) != now {
        LINES.store(0, Relaxed);
        let dropped = DROPPED.swap(0, Relaxed);
        if dropped != 0 {
            crate::kprintln!("  kmsg        : {dropped} line(s) dropped (more than {KMSG_LINES_PER_SECOND} per second)");
        }
    }
    // Номер задачи, а не процесса: запись идёт под замком программы
    // (`files.write`), и `user::with_current` здесь ждал бы сам себя.
    let pid = crate::sched::current().as_u32();
    for line in data.split(|&byte| byte == b'\n') {
        // Приоритет `<N>` в начале строки, как его пишут в Linux, — прочь.
        let mut line = line;
        if line.first() == Some(&b'<') {
            if let Some(end) = line.iter().take(5).position(|&byte| byte == b'>') {
                line = &line[end + 1..];
            }
        }
        let text = String::from_utf8_lossy(&line[..line.len().min(240)]);
        let text = text.trim_end();
        if text.is_empty() {
            continue;
        }
        if LINES.fetch_add(1, Relaxed) >= KMSG_LINES_PER_SECOND {
            DROPPED.fetch_add(1, Relaxed);
            continue;
        }
        crate::kprintln!("  kmsg        : #{pid} {text}");
    }
}

struct DeviceNode(Device);

impl Node for DeviceNode {
    fn metadata(&self) -> Metadata {
        Metadata { kind: NodeKind::File, size: 0, mode: 0o666, uid: 0, gid: 0, mtime: 0 }
    }
    fn read_at(&self, _offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        match self.0 {
            Device::Null | Device::Kmsg => Ok(0),
            Device::Zero => {
                buf.fill(0);
                Ok(buf.len())
            }
            Device::Random => {
                let _ = crate::random::fill(buf);
                Ok(buf.len())
            }
        }
    }
    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        Err(VfsError::WrongKind)
    }
    fn lookup(&self, _name: &str) -> VfsResult<Box<dyn Node>> {
        Err(VfsError::WrongKind)
    }
    /// Запись в любое из трёх принимается и забывается; в `/dev/kmsg` —
    /// уходит в журнал.
    fn write_at(&self, _offset: u64, data: &[u8]) -> VfsResult<usize> {
        if self.0 == Device::Kmsg {
            kmsg_write(data);
        }
        Ok(data.len())
    }
}

/// Снимок, собранный при открытии.
struct TextNode(Vec<u8>);

impl Node for TextNode {
    fn metadata(&self) -> Metadata {
        // Размер — ноль, как у файлов `/proc` в Linux: читают их до конца, а не
        // по `st_size`.
        Metadata { kind: NodeKind::File, size: 0, mode: 0o444, uid: 0, gid: 0, mtime: 0 }
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        let start = (offset as usize).min(self.0.len());
        let len = buf.len().min(self.0.len() - start);
        buf[..len].copy_from_slice(&self.0[start..start + len]);
        Ok(len)
    }
    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        Err(VfsError::WrongKind)
    }
    fn lookup(&self, _name: &str) -> VfsResult<Box<dyn Node>> {
        Err(VfsError::WrongKind)
    }
}

/// `/proc/<номер>` и `/proc/<номер>/<файл>` процесса Linux, не своего
/// (21.12): номер и остаток пути (пустой — сам каталог).
fn other_pid(path: &str) -> Option<(u32, &str)> {
    let rest = path.strip_prefix("/proc/")?;
    let (number, rest) = rest.split_once('/').unwrap_or((rest, ""));
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let pid = number.parse::<u32>().ok()?;
    let own = crate::user::with_current(|program| program.linux_pid).unwrap_or(0);
    if pid == own {
        return None;
    }
    if rest.is_empty() && crate::user::linux_proc_info(Some(pid)).is_empty() {
        return None;
    }
    Some((pid, rest))
}

/// Файл `/proc/<pid>/…` процесса по сведениям таблицы (21.12): поля, которые
/// читают procps (`ps aux`, `pgrep -f`, `top`) и libuv; времени ЦП и старта
/// ядро не считает — нули.
fn process_file(info: &crate::user::LinuxProcInfo, rest: &str) -> Option<String> {
    let name = info.path.rsplit('/').next().unwrap_or(&info.path);
    let short: String = name.chars().take(15).collect();
    let state = if info.sleeping { 'S' } else { 'R' };
    let pages = info.pages;
    let (pid, ppid, pgrp, uid, gid, threads) = (info.pid, info.ppid, info.pgrp, info.uid, info.gid, info.threads);
    match rest {
        "stat" => {
            let vsize = pages * crate::mm::PAGE_SIZE;
            let mut line = format!(
                "{pid} ({short}) {state} {ppid} {pgrp} {pgrp} 0 -1 0 0 0 0 0 0 0 0 0 20 0 {threads} 0 0 {vsize} 0"
            );
            for _ in 25..=52 {
                line.push_str(" 0");
            }
            line.push('\n');
            Some(line)
        }
        "status" => Some(format!(
            "Name:\t{short}\nState:\t{state} ({})\nTgid:\t{pid}\nPid:\t{pid}\nPPid:\t{ppid}\n\
             Uid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{gid}\t{gid}\t{gid}\t{gid}\n\
             VmSize:\t{} kB\nVmRSS:\t0 kB\nThreads:\t{threads}\n",
            if info.sleeping { "sleeping" } else { "running" },
            pages * 4
        )),
        // Resident pages are not counted (most of `pages` is reserved, not
        // backed): 0, not «99.9 %MEM».
        "statm" => Some(format!("{pages} 0 0 0 0 {pages} 0\n")),
        "cmdline" => Some(if info.cmdline.is_empty() {
            format!("{}\0", info.path)
        } else {
            String::from_utf8_lossy(&info.cmdline).into_owned()
        }),
        "comm" => Some(format!("{short}\n")),
        _ => None,
    }
}

/// `/proc/<свой номер>/…` — то же, что `/proc/self/…`.
fn self_relative(path: &str) -> Option<&str> {
    if let Some(rest) = path.strip_prefix("/proc/self/") {
        return Some(rest);
    }
    if let Some(rest) = path.strip_prefix("/proc/thread-self/") {
        return Some(rest);
    }
    let rest = path.strip_prefix("/proc/")?;
    let (number, rest) = rest.split_once('/')?;
    let pid = crate::user::with_current(|program| program.linux_pid)?;
    (number.parse::<u32>().ok()? == pid).then_some(rest)
}

/// Узел для пути Linux `path`, если он особый. `None` — путь обычный.
pub fn node(path: &str) -> Option<(Arc<dyn Node>, bool)> {
    let device = match path {
        "/dev/null" => Some(Device::Null),
        "/dev/zero" => Some(Device::Zero),
        "/dev/urandom" | "/dev/random" => Some(Device::Random),
        "/dev/kmsg" => Some(Device::Kmsg),
        _ => None,
    };
    if let Some(device) = device {
        return Some((Arc::new(DeviceNode(device)), true));
    }
    if let Some(names) = directory(path) {
        return Some((Arc::new(DirNode(names)), false));
    }
    let text = text(path)?;
    Some((Arc::new(TextNode(text.into_bytes())), false))
}

/// Каталог в памяти: имена — снимок в момент открытия (фаза 71h).
struct DirNode(Vec<(String, NodeKind)>);

impl Node for DirNode {
    fn metadata(&self) -> Metadata {
        Metadata { kind: NodeKind::Directory, size: 0, mode: 0o555, uid: 0, gid: 0, mtime: 0 }
    }
    fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> VfsResult<usize> {
        Err(VfsError::WrongKind)
    }
    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        Ok(self
            .0
            .iter()
            .map(|(name, kind)| DirEntry { name: name.clone(), kind: *kind, size: 0, mode: 0o555, uid: 0, gid: 0, mtime: 0 })
            .collect())
    }
    fn lookup(&self, _name: &str) -> VfsResult<Box<dyn Node>> {
        Err(VfsError::NotFound)
    }
}

/// Есть ли такой особый каталог (`stat`, фаза 71h).
pub fn is_directory(path: &str) -> bool {
    directory(path).is_some()
}

/// Каталоги `/proc` (фаза 71h): Chromium открывает `/proc` и
/// `/proc/self/task` дескриптором каталога, а `/proc/self/fd` перечисляет,
/// чтобы закрыть лишнее в ребёнке.
fn directory(path: &str) -> Option<Vec<(String, NodeKind)>> {
    let file = |name: &str| (String::from(name), NodeKind::File);
    let dir = |name: &str| (String::from(name), NodeKind::Directory);
    match path {
        // Каталоги процессов (21.12): `ps aux`, `pgrep`, `top` procps
        // перечисляют `/proc` и читают `/proc/<pid>/stat`, `status`,
        // `cmdline` каждого процесса Linux.
        "/proc" => {
            let mut names = alloc::vec![
                dir("self"),
                dir("net"),
                file("cpuinfo"),
                file("meminfo"),
                file("mounts"),
                file("version"),
                file("stat"),
                file("uptime"),
                file("loadavg")
            ];
            for info in crate::user::linux_proc_info(None) {
                names.push((format!("{}", info.pid), NodeKind::Directory));
            }
            Some(names)
        }
        _ if other_pid(path).is_some_and(|(_, rest)| rest.is_empty()) => Some(alloc::vec![
            file("status"),
            file("stat"),
            file("statm"),
            file("cmdline"),
            file("comm"),
            dir("task")
        ]),
        "/proc/self" | "/proc/thread-self" => Some(alloc::vec![
            file("maps"),
            file("status"),
            file("stat"),
            file("cmdline"),
            file("comm"),
            file("statm"),
            file("exe"),
            dir("fd"),
            dir("task")
        ]),
        "/proc/self/fd" => {
            let fds = crate::user::with_current(|program| {
                (0..1024 + 3).filter(|fd| program.files.is_open(*fd)).collect::<Vec<usize>>()
            })?;
            Some(fds.into_iter().map(|fd| (format!("{fd}"), NodeKind::File)).collect())
        }
        "/proc/self/task" => {
            let tid = crate::sched::current().as_u32();
            Some(alloc::vec![(format!("{tid}"), NodeKind::Directory)])
        }
        // `/proc/<pid>/root` of any process (28.11.2026): PipeWire's
        // module-access opens it to look for `.flatpak-info`; failing to
        // open it makes every client a sandboxed one that waits for
        // permissions forever. Empty: the file is not there, the client
        // runs on the host (the root is the same for every process).
        _ if proc_root(path) => Some(Vec::new()),
        // `/proc/net`, `/sys/class/net/<имя>` (16.11.2026); `/dev/dri` и
        // каталоги sysfs узла DRM (NVK, 18.11.2026).
        // `/dev/input` and sysfs of the gamepads (24.11.2026); `/sys/class`
        // gets `input` next to `net` while a pad is connected.
        _ => {
            let mut found = super::netdev::directory(path).or_else(|| super::drm::sysfs::directory(path));
            if path == "/sys/class" && super::evdev::directory("/sys/class/input").is_some() {
                found.get_or_insert_with(Vec::new).push((String::from("input"), NodeKind::Directory));
            }
            found.or_else(|| super::evdev::directory(path))
        }
    }
}

/// `/proc/self/root`, `/proc/<pid>/root`.
fn proc_root(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/proc/").and_then(|rest| rest.strip_suffix("/root")) else {
        return false;
    };
    rest == "self" || rest == "thread-self" || (!rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Есть ли такой особый путь — для `stat` и `access`.
pub fn exists(path: &str) -> bool {
    matches!(path, "/dev/null" | "/dev/zero" | "/dev/urandom" | "/dev/random" | "/dev/kmsg")
        || text(path).is_some()
        || super::drm::sysfs::exists(path)
        || super::evdev::exists(path)
}

/// Содержимое файла `/proc` или `/sys`.
fn text(path: &str) -> Option<String> {
    // Настройки сети для резолвера glibc (фаза 71f).
    if let Some(bytes) = super::net::special_file(path) {
        return String::from_utf8(bytes).ok();
    }
    // Интерфейсы сети: `/proc/net/*`, `/proc/sys/net/*`,
    // `/sys/class/net/<имя>/*` (16.11.2026, `nsiproxy.sys` Wine).
    if let Some(text) = super::netdev::special_file(path) {
        return Some(text);
    }
    // `/sys/dev/char/226:128/device/*` для libdrm (NVK, 18.11.2026).
    if let Some(text) = super::drm::sysfs::text(path) {
        return Some(text);
    }
    // `/sys/devices/virtual/input/inputN/…` (gamepads, 24.11.2026).
    if let Some(text) = super::evdev::text(path) {
        return Some(text);
    }
    let cpus = crate::smp::online().max(1);
    // Чужой процесс (21.12): то же, что `/proc/self`, по таблице процессов.
    if let Some((pid, rest)) = other_pid(path) {
        let info = crate::user::linux_proc_info(Some(pid)).into_iter().next()?;
        return process_file(&info, rest);
    }
    if let Some(rest) = self_relative(path) {
        if rest == "statm" || rest == "cmdline" || rest == "stat" || rest == "status" {
            let pid = crate::user::with_current(|program| program.linux_pid)?;
            if let Some(info) = crate::user::linux_proc_info(Some(pid)).into_iter().next() {
                if let Some(text) = process_file(&info, rest) {
                    return Some(text);
                }
            }
        }
        let (pid, name, maps, uid, gid) = crate::user::with_current(|program| {
            let shown = String::from(crate::linux_path::shown(&program.path));
            (program.linux_pid, shown, program.linux_maps(), program_cred(program).0, program_cred(program).1)
        })?;
        let short = name.rsplit('/').next().unwrap_or(&name).chars().take(15).collect::<String>();
        return match rest {
            "maps" => Some(maps),
            "status" => Some(format!(
                "Name:\t{short}\nState:\tR (running)\nTgid:\t{pid}\nPid:\t{pid}\nPPid:\t1\n\
                 Uid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{gid}\t{gid}\t{gid}\t{gid}\n\
                 Threads:\t1\nVmRSS:\t0 kB\n"
            )),
            "stat" => {
                let mut line = format!("{pid} ({short}) R 1 {pid} {pid} 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 0 0 0");
                // Остальные поля до 52-го — нули: читающие берут нужные по
                // номеру.
                for _ in 24..=52 {
                    line.push_str(" 0");
                }
                line.push('\n');
                Some(line)
            }
            "cmdline" => Some(format!("{name}\0")),
            "comm" => Some(format!("{short}\n")),
            "mounts" => Some(mounts_text()),
            _ => None,
        };
    }
    match path {
        "/proc/cpuinfo" => {
            let mut out = String::new();
            // `physical id`, `siblings`, `core id` (23.11): libobs считает ядра
            // по парам `physical id` + `cpu cores` и без `physical id` падал
            // (`strstr` с NULL). Один корпус, каждый ЦП — своё ядро; `siblings`
            // = `cpu cores` — без SMT, как и прежде для `fossai-proton`.
            for cpu in 0..cpus {
                out.push_str(&format!(
                    "processor\t: {cpu}\nvendor_id\t: FossAi\nmodel name\t: FossAi virtual CPU\n\
                     cpu MHz\t\t: 0.000\nphysical id\t: 0\nsiblings\t: {cpus}\ncore id\t\t: {cpu}\n\
                     cpu cores\t: {cpus}\nflags\t\t: {}\n\n",
                    cpu_flags()
                ));
            }
            Some(out)
        }
        // `/proc/stat` (29.11): libuv's `uv_cpu_info` (Node `os.cpus()`) counts
        // the processors by its `cpuN` lines - without the file Node saw 0
        // CPUs, and agents sizing their worker pools by it got none. Times in
        // USER_HZ (1/100 s): idle from the scheduler's idle ticks, the rest
        // of the uptime as `user`.
        "/proc/stat" => {
            let uptime_cs = crate::time::uptime_ms() / 10;
            let mut lines = String::new();
            let (mut all_user, mut all_idle) = (0u64, 0u64);
            for cpu in 0..cpus {
                let idle = (crate::sched::idle_ms(cpu) / 10).min(uptime_cs);
                let user = uptime_cs - idle;
                all_user += user;
                all_idle += idle;
                lines.push_str(&format!("cpu{cpu} {user} 0 0 {idle} 0 0 0 0 0 0\n"));
            }
            let boot = crate::time::now_unix().map_or(0, |now| now.saturating_sub(uptime_cs / 100));
            Some(format!(
                "cpu  {all_user} 0 0 {all_idle} 0 0 0 0 0 0\n{lines}intr 0\nctxt 0\nbtime {boot}\nprocesses 0\n\
                 procs_running 1\nprocs_blocked 0\nsoftirq 0 0 0 0 0 0 0 0 0 0 0\n"
            ))
        }
        "/proc/meminfo" => {
            let frames = crate::mm::frame::stats();
            let kib = |frames: usize| frames * crate::mm::PAGE_SIZE / 1024;
            Some(format!(
                "MemTotal:       {} kB\nMemFree:        {} kB\nMemAvailable:   {} kB\nBuffers:        0 kB\n\
                 Cached:         0 kB\nSwapTotal:      0 kB\nSwapFree:       0 kB\n",
                kib(frames.total),
                kib(frames.free),
                kib(frames.free)
            ))
        }
        // Учётные записи в формате Linux (фаза 74). Свой `/etc/passwd`
        // системы — другого формата, с отпечатками паролей и правами `0640`:
        // `getpwuid` glibc получал `EACCES`, и .NET (`dotnet new`) крутил
        // попытки узнать домашний каталог. Здесь — без отпечатков, для всех.
        "/etc/passwd" | "/etc/group" => Some(accounts_text(path == "/etc/group")),
        "/proc/mounts" => Some(mounts_text()),
        "/proc/version" => Some(String::from("Linux version 6.1.0-fossai (FossAi) #1 SMP\n")),
        // `uptime`, `top`, `w` и время старта в `ps` (21.12).
        "/proc/uptime" => {
            let ms = crate::time::uptime_ms();
            let idle: u64 = (0..cpus).map(|cpu| crate::sched::idle_ms(cpu)).sum();
            Some(format!("{}.{:02} {}.{:02}\n", ms / 1000, ms % 1000 / 10, idle / 1000, idle % 1000 / 10))
        }
        "/proc/loadavg" => {
            let all = crate::user::linux_proc_info(None);
            let last = all.iter().map(|info| info.pid).max().unwrap_or(1);
            Some(format!("0.00 0.00 0.00 1/{} {last}\n", all.len().max(1)))
        }
        "/proc/sys/kernel/pid_max" => Some(String::from("4194304\n")),
        "/proc/sys/kernel/osrelease" => Some(String::from("6.1.0-fossai\n")),
        // Пределы `inotify` (31.10): `fsnotifier` Rider читает предел
        // наблюдений первым делом и без файла выходит с кодом 2. Числа — как у
        // Linux 6.x; своих пределов у нашего `inotify` нет.
        "/proc/sys/fs/inotify/max_user_watches" => Some(String::from("524288\n")),
        "/proc/sys/fs/inotify/max_user_instances" => Some(String::from("128\n")),
        "/proc/sys/fs/inotify/max_queued_events" => Some(String::from("16384\n")),
        "/sys/devices/system/cpu/online" | "/sys/devices/system/cpu/possible" | "/sys/devices/system/cpu/present" => {
            Some(if cpus == 1 { String::from("0\n") } else { format!("0-{}\n", cpus - 1) })
        }
        _ => None,
    }
}

/// `/proc/mounts` (20.11.2026): тома в формате Linux (`устройство точка тип
/// права 0 0`, пробелы — `\040`). Устройство — `/dev/disk/by-label/МЕТКА`, если
/// у тома есть метка (`Z7S` у exFAT-диска Романа), иначе имя файловой системы:
/// по метке `fossai-proton` закрепляет за томом букву диска Wine.
fn mounts_text() -> String {
    let esc = |s: &str| s.replace('\\', "\\134").replace(' ', "\\040").replace('\t', "\\011").replace('\n', "\\012");
    let mut out = String::new();
    for (point, kind, _, label) in crate::fs::mounted_space() {
        let point = if point.is_empty() { "/" } else { point };
        let device = match label.filter(|label| !label.trim().is_empty()) {
            Some(label) => format!("/dev/disk/by-label/{}", esc(label.trim())),
            None => String::from(kind),
        };
        out.push_str(&format!("{device} {} {kind} rw 0 0\n", esc(point)));
    }
    out
}

/// `/etc/passwd` (или `/etc/group`) Linux из учётных записей системы: `root`
/// и записи `/etc/passwd` системы (`имя:uid:gid:права:дом:…`).
fn accounts_text(group: bool) -> String {
    let mut out = if group { String::from("root:x:0:\n") } else { String::from("root:x:0:0:root:/root:/bin/sh\n") };
    let Some((bytes, _)) = crate::config::read("passwd", 8 * 1024) else {
        return out;
    };
    let Ok(text) = core::str::from_utf8(&bytes) else {
        return out;
    };
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let fields: Vec<&str> = line.split(':').collect();
        let (Some(name), Some(uid), Some(gid)) = (fields.first(), fields.get(1), fields.get(2)) else {
            continue;
        };
        if name.is_empty() || *name == "root" || uid.parse::<u32>().is_err() || gid.parse::<u32>().is_err() {
            continue;
        }
        let home = fields.get(4).copied().filter(|home| home.starts_with('/')).unwrap_or("/");
        if group {
            out.push_str(&format!("{name}:x:{gid}:\n"));
        } else {
            out.push_str(&format!("{name}:x:{uid}:{gid}:{name}:{home}:/bin/sh\n"));
        }
    }
    out
}

fn program_cred(program: &crate::user::Program) -> (u32, u32) {
    let cred = program.credentials();
    (cred.uid, cred.gid)
}

/// Флаги процессора для `/proc/cpuinfo` — по CPUID.
fn cpu_flags() -> String {
    let leaf1 = core::arch::x86_64::__cpuid(1);
    let leaf7 = core::arch::x86_64::__cpuid_count(7, 0);
    let mut flags = String::from("fpu tsc cx8 cmov mmx fxsr sse sse2");
    for (present, name) in [
        (leaf1.ecx & 1 != 0, "pni"),
        (leaf1.ecx & (1 << 9) != 0, "ssse3"),
        (leaf1.ecx & (1 << 12) != 0, "fma"),
        (leaf1.ecx & (1 << 19) != 0, "sse4_1"),
        (leaf1.ecx & (1 << 20) != 0, "sse4_2"),
        (leaf1.ecx & (1 << 23) != 0, "popcnt"),
        (leaf1.ecx & (1 << 25) != 0, "aes"),
        (leaf1.ecx & (1 << 28) != 0, "avx"),
        (leaf1.ecx & (1 << 29) != 0, "f16c"),
        (leaf7.ebx & (1 << 5) != 0, "avx2"),
        (leaf7.ebx & (1 << 8) != 0, "bmi2"),
    ] {
        if present {
            flags.push(' ');
            flags.push_str(name);
        }
    }
    flags
}
