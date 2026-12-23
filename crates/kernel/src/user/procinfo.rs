//! Сведения о процессах для Диспетчера задач (22.12, `SYS_PROCINFO`).
//!
//! `SYS_TASKS` отдаёт задачи — потоки ядра и программ — плоским списком: ни
//! процесса, ни родителя, ни окна. Диспетчер задач по образцу Argus
//! (виды «Приложения», «Дерево», подробности, порты, «Кто держит файл»)
//! спрашивает остальное здесь. Ответы — текст, как у `SYS_TASKS`: строк
//! переменное число и длина у них переменная.
//!
//! # Права
//!
//! Список процессов, окон и сокетов виден всем, как `SYS_TASKS` и `netstat`.
//! Открытые файлы, аргументы и каталог чужого процесса — только root:
//! это личное (`/proc/<pid>/fd` у Linux закрыт так же). Разорвать чужое
//! соединение — тоже root; Диспетчер просит его через окно UAC.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::Write;

use user_abi::{
    ERR_BAD_ADDRESS, ERR_NOT_FOUND, ERR_PERMISSION, ERR_UNSUPPORTED, PROCINFO_DETAIL, PROCINFO_FILES, PROCINFO_LIST,
    PACKAGE_FORCE, PROCINFO_FILE_HELD, PROCINFO_PACKAGE_CLAIM, PROCINFO_PACKAGE_PENDING, PROCINFO_PACKAGE_RELEASE,
    PROCINFO_PACKAGE_USERS, PROCINFO_SENSORS, PROCINFO_SOCKETS, PROCINFO_SOCKET_CLOSE,
};

use crate::mm::PageFlags;
use crate::sched;
use crate::sync::Mutex;

use super::{Program, PROGRAMS, space};

/// Сколько строк «file» отдаётся на процесс: программа Linux держит их до
/// тысяч, а окну хватит первых.
const FILES_PER_PROCESS: usize = 512;

/// Вход вызова: `a0 = op | (arg << 8)`, `a1`/`a2` — буфер ответа.
pub fn call(a0: usize, ptr: usize, len: usize) -> i64 {
    let op = a0 & 0xFF;
    let arg = a0 >> 8;
    if op == PROCINFO_SOCKET_CLOSE {
        return close_socket(arg);
    }
    if op == PROCINFO_PACKAGE_PENDING {
        return super::pkguse::reload();
    }
    if len == 0 {
        return 0;
    }
    if !space::user_can(ptr, len, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let text = match op {
        PROCINFO_LIST => list(),
        PROCINFO_DETAIL => match detail(arg) {
            Ok(text) => text,
            Err(code) => return code,
        },
        PROCINFO_SOCKETS => sockets(),
        PROCINFO_FILES => files(),
        PROCINFO_SENSORS => sensors(),
        PROCINFO_PACKAGE_USERS | PROCINFO_PACKAGE_CLAIM | PROCINFO_PACKAGE_RELEASE | PROCINFO_FILE_HELD => {
            let size = arg & (PACKAGE_FORCE - 1);
            if size == 0 || size > len {
                return ERR_BAD_ADDRESS;
            }
            // SAFETY: диапазон проверен выше; `size` не больше `len`.
            let name = unsafe { core::slice::from_raw_parts(ptr as *const u8, size) };
            // Копия: ответ ляжет в тот же буфер.
            let name = String::from_utf8_lossy(name).into_owned();
            match op {
                PROCINFO_PACKAGE_USERS => super::pkguse::users_text(&name),
                PROCINFO_PACKAGE_CLAIM => return super::pkguse::claim(&name, arg & PACKAGE_FORCE != 0),
                PROCINFO_PACKAGE_RELEASE => return super::pkguse::release(&name),
                _ => return i64::from(super::pkguse::held(&name)),
            }
        }
        _ => return ERR_UNSUPPORTED,
    };
    // SAFETY: диапазон проверен по таблицам программы (как у `SYS_TASKS`).
    let out = unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len) };
    let mut written = 0usize;
    for line in text.split_inclusive('\n') {
        let bytes = line.as_bytes();
        if written + bytes.len() > len {
            break;
        }
        out[written..written + bytes.len()].copy_from_slice(bytes);
        written += bytes.len();
    }
    written as i64
}

/// Процессы таблицы: слот и ссылка. Ссылки клонируются под замком таблицы,
/// а читаются без него.
fn programs() -> Vec<(usize, Arc<Mutex<Program>>)> {
    let table = PROGRAMS.lock();
    table.iter().enumerate().filter_map(|(slot, entry)| entry.as_ref().map(|process| (slot, Arc::clone(process)))).collect()
}

/// Номер процесса для каждого слота: у программы Linux — её `pid`, у родной —
/// наименьший номер задачи среди потоков.
fn leaders(table: &[(usize, Arc<Mutex<Program>>)]) -> Vec<(usize, u32)> {
    let mut out = Vec::with_capacity(table.len());
    for (slot, process) in table {
        let linux_pid = {
            let program = process.lock();
            if program.linux { program.linux_pid } else { 0 }
        };
        let leader = if linux_pid != 0 {
            linux_pid
        } else {
            table
                .iter()
                .filter(|(_, other)| Arc::ptr_eq(other, process))
                .filter_map(|(other, _)| sched::slot_task_id(*other))
                .min()
                .unwrap_or(0)
        };
        out.push((*slot, leader));
    }
    out
}

fn list() -> String {
    let table = programs();
    let leaders = leaders(&table);
    let windows = crate::ui::taskmgr_windows();
    let mut text = String::new();
    for ((slot, process), (_, leader)) in table.iter().zip(leaders.iter()) {
        let Some(task) = sched::slot_task_id(*slot) else {
            continue;
        };
        let (linux, ppid) = {
            let program = process.lock();
            (program.linux, program.linux_ppid)
        };
        let parent = if linux && ppid != 0 { ppid } else { sched::parent_of(*slot) };
        let window = windows.iter().find(|(owner, _, _)| *owner == task);
        let (mark, title) = match window {
            Some((_, true, title)) => ("h", title.as_str()),
            Some((_, false, title)) => ("w", title.as_str()),
            None => ("-", ""),
        };
        let title: String = title.chars().filter(|c| *c != '\t' && *c != '\n').collect();
        let _ = writeln!(text, "{task}\t{leader}\t{parent}\t{}\t{mark}\t{title}", if linux { "linux" } else { "native" });
    }
    text
}

/// Процесс задачи `task` и номера всех его потоков.
fn process_of(task: usize) -> Option<(Arc<Mutex<Program>>, Vec<u32>)> {
    let task = u32::try_from(task).ok()?;
    let (slot, _) = sched::lookup(sched::TaskId::new(task))?;
    let table = programs();
    let process = table.iter().find(|(other, _)| *other == slot).map(|(_, process)| Arc::clone(process))?;
    let threads = table
        .iter()
        .filter(|(_, other)| Arc::ptr_eq(other, &process))
        .filter_map(|(slot, _)| sched::slot_task_id(*slot))
        .collect();
    Some((process, threads))
}

fn detail(task: usize) -> Result<String, i64> {
    let (process, threads) = process_of(task).ok_or(ERR_NOT_FOUND)?;
    let who = super::credentials();
    let program = process.lock();
    if !who.is_root() && program.cred.uid != who.uid {
        return Err(ERR_PERMISSION);
    }
    let mut text = String::new();
    let clean = |value: &str| -> String { value.chars().map(|c| if c == '\t' || c == '\n' { ' ' } else { c }).collect() };
    let _ = writeln!(text, "path\t{}", clean(&program.path));
    let cmdline: Vec<String> = program
        .linux_cmdline
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    let _ = writeln!(text, "cmdline\t{}", clean(&cmdline.join(" ")));
    let _ = writeln!(text, "cwd\t{}", clean(&program.linux_cwd));
    let _ = writeln!(text, "uid\t{}", program.cred.uid);
    let _ = writeln!(text, "gid\t{}", program.cred.gid);
    let mut names = [0u8; 32];
    let _ = writeln!(text, "rights\t{}", program.rights.write_names(&mut names));
    let _ = writeln!(text, "linux\t{}", u8::from(program.linux));
    for thread in &threads {
        let _ = writeln!(text, "thread\t{thread}");
    }
    for (fd, kind, path) in program.files.open_list().into_iter().take(FILES_PER_PROCESS) {
        let _ = writeln!(text, "file\t{fd}\t{kind}\t{}", clean(&path));
    }
    Ok(text)
}

fn sockets() -> String {
    let who = super::credentials();
    // Хозяева сокетов — по uid их программ; таблицу программ стек не знает.
    let table = programs();
    let owner_uid = |task: sched::TaskId| -> Option<u32> {
        let (slot, _) = sched::lookup(task)?;
        let process = table.iter().find(|(other, _)| *other == slot).map(|(_, process)| Arc::clone(process))?;
        let uid = process.lock().cred.uid;
        Some(uid)
    };
    let mut text = String::new();
    for (tcp, index, owner, state, port, remote, remote_port, send, recv) in crate::net::sockets_table() {
        let visible = who.is_root() || owner_uid(owner) == Some(who.uid);
        let owner = if visible { owner.as_u32() } else { 0 };
        let _ = writeln!(
            text,
            "{}\t{index}\t{owner}\t{state}\t{port}\t{remote}\t{remote_port}\t{send}\t{recv}",
            if tcp { "tcp" } else { "udp" }
        );
    }
    text
}

fn close_socket(arg: usize) -> i64 {
    if arg & 1 == 0 {
        // У UDP обрывать нечего: собеседника, которому сказать, нет.
        return ERR_UNSUPPORTED;
    }
    let index = arg >> 1;
    let Some(owner) = crate::net::stream_owner(index) else {
        return ERR_NOT_FOUND;
    };
    let who = super::credentials();
    if !who.is_root() {
        let mine = sched::lookup(owner)
            .and_then(|(slot, _)| super::program_facts(slot))
            .is_some_and(|(_, uid)| uid == who.uid);
        if !mine {
            return ERR_PERMISSION;
        }
    }
    match crate::net::stream_abort(owner, index) {
        Ok(()) => {
            crate::kprintln!("  procinfo    : connection {index} of #{} reset on request", owner.as_u32());
            0
        }
        Err(_) => ERR_NOT_FOUND,
    }
}

/// Датчики процессора: считаются при каждом вопросе (пока окно открыто),
/// ничего в ядре не висит. Нет датчиков или не x86-64 - пустой ответ.
fn sensors() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        crate::arch::sensors::text()
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        String::new()
    }
}

fn files() -> String {
    let who = super::credentials();
    let table = programs();
    let leaders = leaders(&table);
    let mut text = String::new();
    let mut seen: Vec<*const Mutex<Program>> = Vec::new();
    for ((slot, process), (_, leader)) in table.iter().zip(leaders.iter()) {
        // Потоки делят таблицу: процесс — один раз.
        let key = Arc::as_ptr(process);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let task = sched::slot_task_id(*slot).unwrap_or(0);
        let program = process.lock();
        if !who.is_root() && program.cred.uid != who.uid {
            continue;
        }
        for (fd, _, path) in program.files.open_list() {
            if path.is_empty() {
                continue;
            }
            let path: String = path.chars().map(|c| if c == '\t' || c == '\n' { ' ' } else { c }).collect();
            let _ = writeln!(text, "{leader}\t{task}\t{fd}\t{path}");
        }
    }
    text
}
