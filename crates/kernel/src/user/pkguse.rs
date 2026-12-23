//! Кто работает из пакета и чьи файлы сейчас меняют (23.12).
//!
//! `sysupdate refresh` заменял программу, пока человек в ней работал: страницы
//! кода приходят из файла по обращению, а файл был уже другой — WordCraft
//! погиб на `#PF` вместе с несохранённым документом. Правила теперь такие:
//!
//! * **занят** — пакет, из каталога `/opt/<имя>` которого работает хоть один
//!   процесс ([`users`]): его файл, его библиотеки, программа из `/bin` с
//!   файлом пакета в аргументах (`/bin/dotnet /opt/x/x.dll`). `pkg` такой не
//!   трогает: само обновление откладывается, человеку — «сначала закройте»;
//! * **заменяется** — `pkg` взял имя ([`claim`]) на время перестановки файлов.
//!   Программа, запущенная в этот миг, ждёт ([`enter`]) и стартует из новых
//!   файлов целиком, а не из половины старых. Между вопросом «свободен?» и
//!   взятием имени запуститься нельзя: оба под одним замком;
//! * **отложено** — скачанный пакет лежит в [`PENDING`], и ядро запускает
//!   `pkg settle`, когда последняя программа пакета закрылась
//!   ([`process_ended`]), или на следующей загрузке ([`boot`], [`resume`]).
//!   Ничего не опрашивается: проверка идёт только на конце процесса и только
//!   пока есть отложенное;
//! * **оборвано** — выключили посреди перестановки: осталась запись
//!   `<имя>.commit` или `<имя>.removing`, и `pkg settle` доводит начатое до
//!   запуска служб; программы пакета до этого ждут.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use user_abi::{ERR_AGAIN, ERR_BAD_PATH, ERR_EXISTS, ERR_PERMISSION};

use super::{Program, Source};
use crate::kprintln;
use crate::sched;
use crate::sync::Mutex;
use crate::vfs::perm::{Access, Credentials};
use crate::vfs::{Node, NodeKind};

const REGISTRY: &str = "/var/lib/pkg";
/// Скачанные, но ещё не поставленные обновления: `<имя>.fpk` и его манифест
/// `<имя>.manifest`.
const PENDING: &str = "/var/lib/pkg/pending";

/// Сколько программа ждёт, пока её пакет заменяют.
const WAIT_MS: u64 = 120_000;

/// Имя, взятое на время замены. `owner` 0 — взяло ядро на загрузке, для
/// `pkg settle`.
struct Claim {
    name: String,
    owner: u32,
}

struct State {
    claims: Vec<Claim>,
    /// Программы между «можно» и записью в таблицу процессов.
    starting: Vec<(u32, String)>,
    pending: Vec<String>,
    /// Что было свободно, когда `pkg settle` запускался в последний раз, и
    /// сколько раз подряд он запускался при том же.
    last_free: Vec<String>,
    tries: u32,
}

static STATE: Mutex<State> =
    Mutex::new(State { claims: Vec::new(), starting: Vec::new(), pending: Vec::new(), last_free: Vec::new(), tries: 0 });

/// Есть ли отложенное: на конце каждого процесса спрашивается только это.
static HAVE_PENDING: AtomicBool = AtomicBool::new(false);
static CHECKING: AtomicBool = AtomicBool::new(false);
static AGAIN: AtomicBool = AtomicBool::new(false);
/// Задача `pkg settle` этой загрузки (0 — не запускалась).
static SETTLE: AtomicU32 = AtomicU32::new(0);
/// `pkg settle`, запущенный задачей `pkgwait`: его конец — не повод смотреть
/// снова.
static CHILD: AtomicU32 = AtomicU32::new(0);

/// Пакет, которому принадлежит путь.
fn package_of(path: &str) -> Option<&str> {
    let (name, _) = path.strip_prefix("/opt/")?.split_once('/')?;
    fpk::is_safe_component(name).then_some(name)
}

fn inside(path: &str, name: &str) -> bool {
    package_of(path) == Some(name)
}

/// Один процесс, работающий из пакета.
pub struct User {
    pub task: u32,
    pub path: String,
    /// Уже кончается (главный поток вышел).
    ending: bool,
}

impl Program {
    /// Работает ли процесс из пакета `name`.
    fn runs_from(&self, name: &str) -> bool {
        // `pkg` раскладывает файлы пакета, а не работает из него; между собой
        // два `pkg` договариваются сами (`operation` в `pkg.rs`).
        if self.path == "/bin/pkg" {
            return false;
        }
        if inside(&self.path, name) {
            return true;
        }
        // Аргументы: программа пакета, которую исполняет чужая (`dotnet`,
        // `bash`).
        if self.linux_cmdline.split(|byte| *byte == 0).any(|arg| core::str::from_utf8(arg).is_ok_and(|arg| inside(arg, name)))
        {
            return true;
        }
        #[cfg(target_arch = "x86_64")]
        {
            // Библиотеки: имена помнит `linux::mapnames` так, как их назвала
            // программа Linux; `/usr/lib/…` у неё — корень Debian.
            let named = |path: &str| inside(path, name) || (name == "debian" && self.linux && (path.starts_with("/lib") || path.starts_with("/usr/")));
            let mut last: *const () = core::ptr::null();
            for region in &self.mappings {
                let Source::Image(image) = &region.source else { continue };
                let key = Arc::as_ptr(&image.node) as *const ();
                if key == last {
                    continue;
                }
                last = key;
                if crate::linux::mapnames::name_of(&image.node).is_some_and(|path| named(&path)) {
                    return true;
                }
            }
            if self.files.open_list().iter().any(|(_, _, path)| named(path)) {
                return true;
            }
        }
        false
    }
}

/// Процессы, работающие из пакета, кроме спросившего.
#[must_use]
pub fn users(name: &str) -> Vec<User> {
    let me = super::current_process();
    super::live_processes()
        .into_iter()
        .filter(|(_, process)| !me.as_ref().is_some_and(|me| Arc::ptr_eq(me, process)))
        .filter_map(|(slot, process)| {
            let program = process.lock();
            if !program.runs_from(name) {
                return None;
            }
            let task = if program.linux && program.linux_pid != 0 { program.linux_pid } else { sched::slot_task_id(slot)? };
            Some(User { task, path: program.path.clone(), ending: program.ending })
        })
        .collect()
}

/// Имя программы для человека — `caption` манифеста до тире.
#[must_use]
pub fn caption(name: &str) -> String {
    crate::fs::read(&format!("{REGISTRY}/{name}.pkg"), fpk::MAX_MANIFEST)
        .and_then(Result::ok)
        .and_then(|(bytes, _)| {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            sysconf::value(&text, "caption").and_then(|caption| caption.split(" — ").next()).filter(|caption| !caption.is_empty()).map(ToString::to_string)
        })
        .unwrap_or_else(|| name.to_string())
}

/// Менять пакеты вправе тот, кто вправе писать их реестр.
fn may_change() -> bool {
    matches!(crate::fs::resolve_as(super::credentials(), REGISTRY, Access::WRITE), Some(Ok(_)))
}

/// Взять имя пакета на время замены. `0` — взято; [`ERR_EXISTS`] — из пакета
/// работает программа (`force` не спрашивает); [`ERR_AGAIN`] — имя уже у
/// другого `pkg`.
pub fn claim(name: &str, force: bool) -> i64 {
    if !fpk::is_safe_component(name) {
        return ERR_BAD_PATH;
    }
    if !may_change() {
        return ERR_PERMISSION;
    }
    let me = sched::current().as_u32();
    let mut state = STATE.lock();
    if let Some(claim) = state.claims.iter().find(|claim| claim.name == name) {
        if claim.owner == me {
            return 0;
        }
        if claim.owner != 0 {
            return ERR_AGAIN;
        }
    }
    if !force && (state.starting.iter().any(|(_, starting)| starting == name) || !users(name).is_empty()) {
        return ERR_EXISTS;
    }
    state.claims.retain(|claim| claim.name != name);
    state.claims.push(Claim { name: name.to_string(), owner: me });
    0
}

/// Отдать имя.
pub fn release(name: &str) -> i64 {
    let me = sched::current().as_u32();
    STATE.lock().claims.retain(|claim| !(claim.name == name && claim.owner == me));
    0
}

/// Программа между разрешением стартовать и таблицей процессов: пока жива,
/// её пакет не заменят.
pub struct Starting {
    task: u32,
}

impl Drop for Starting {
    fn drop(&mut self) {
        STATE.lock().starting.retain(|(task, _)| *task != self.task);
    }
}

/// Программа `path` с аргументами стартует: подождать, если её пакет сейчас
/// заменяют. `None` — не дождались (или замена оборвана и не доведена).
pub fn enter<'a>(path: &str, args: impl Iterator<Item = &'a str>) -> Option<Starting> {
    let task = sched::current().as_u32();
    let mut names: Vec<String> = package_of(path).map(ToString::to_string).into_iter().collect();
    if path != "/bin/pkg" {
        for name in args.filter_map(package_of) {
            if !names.iter().any(|have| have == name) {
                names.push(name.to_string());
            }
        }
    }
    if names.is_empty() {
        return Some(Starting { task });
    }
    let started = crate::time::uptime_ms();
    let mut told = false;
    loop {
        let (busy, owner) = {
            let mut state = STATE.lock();
            match state.claims.iter().find(|claim| claim.owner != task && names.contains(&claim.name)) {
                Some(claim) => (claim.name.clone(), claim.owner),
                None => {
                    state.starting.extend(names.into_iter().map(|name| (task, name)));
                    return Some(Starting { task });
                }
            }
        };
        let waited = crate::time::uptime_ms().saturating_sub(started);
        if waited < 200 {
            kprintln!("  packages    : #{task} '{path}' waits: {busy} is being replaced");
        }
        if waited >= WAIT_MS || (owner == 0 && settle_ended()) {
            kprintln!("  packages    : #{task} '{path}' not started: {busy} is being replaced");
            crate::ui::appnote::post_program(
                "Обновление программ",
                &format!("«{}» сейчас не запустить", caption(&busy)),
                if owner == 0 { "Её обновление оборвалось. Установите программу заново." } else { "Программа обновляется. Откройте её ещё раз через минуту." },
            );
            return None;
        }
        if !told && owner != 0 && waited >= 1_500 {
            told = true;
            crate::ui::appnote::post_program("Обновление программ", &format!("«{}» обновляется", caption(&busy)), "Запустится сама, как только обновление закончится.");
        }
        sched::sleep_ms(200);
    }
}

fn settle_ended() -> bool {
    let id = SETTLE.load(Ordering::Acquire);
    id != 0 && !matches!(sched::lookup(sched::TaskId::new(id)), Some((_, state)) if state != sched::TaskState::Finished)
}

fn names_in(dir: &str, suffix: &str) -> Vec<String> {
    let Some(Ok(entries)) = crate::fs::list(dir) else { return Vec::new() };
    entries
        .into_iter()
        .filter(|entry| entry.kind == NodeKind::File)
        .filter_map(|entry| entry.name.strip_suffix(suffix).map(ToString::to_string))
        .filter(|name| fpk::is_safe_component(name))
        .collect()
}

/// Перечитать отложенное: `pkg` положил или убрал.
pub fn reload() -> i64 {
    let names = names_in(PENDING, ".fpk");
    HAVE_PENDING.store(!names.is_empty(), Ordering::Release);
    let mut state = STATE.lock();
    if state.pending != names {
        state.tries = 0;
    }
    state.pending = names;
    0
}

/// Оборванные замены и удаления.
fn broken() -> Vec<String> {
    let mut names = names_in(REGISTRY, ".commit");
    names.extend(names_in(REGISTRY, ".removing"));
    names
}

/// На загрузке, как только смонтирован раздел состояния и до первой программы:
/// что оборвалось и что отложено. Программы этих пакетов ждут `pkg settle`:
/// оборванные — все, отложенные — только драйверы (`drvd` запускает их на
/// каждой загрузке, и иначе их пакет не освободился бы никогда).
pub fn boot() {
    let mut names = broken();
    if !names.is_empty() {
        kprintln!("  packages    : interrupted: {}", names.join(" "));
    }
    reload();
    let pending = STATE.lock().pending.clone();
    if !pending.is_empty() {
        kprintln!("  packages    : waiting to be installed: {}", pending.join(" "));
    }
    for name in pending {
        let text = crate::fs::read(&format!("{PENDING}/{name}.manifest"), fpk::MAX_MANIFEST).and_then(Result::ok).map(|(bytes, _)| bytes);
        if text.is_some_and(|text| text.split(|byte| *byte == b'\n').any(|line| line.starts_with(b"drives=") || line.starts_with(b"drives ="))) && !names.contains(&name) {
            names.push(name);
        }
    }
    let mut state = STATE.lock();
    state.claims.extend(names.into_iter().map(|name| Claim { name, owner: 0 }));
}

/// Перед службами: довести до конца то, что нашёл [`boot`].
pub fn resume() {
    {
        let state = STATE.lock();
        if state.claims.is_empty() && state.pending.is_empty() {
            return;
        }
    }
    match super::spawn_with("/bin/pkg settle", Credentials::ROOT, true) {
        Ok(id) => {
            SETTLE.store(id.as_u32(), Ordering::Release);
            kprintln!("  packages    : '/bin/pkg settle' started as {id} (boot)");
        }
        Err(err) => {
            kprintln!("  packages    : pkg settle not started: {err}");
            STATE.lock().claims.clear();
        }
    }
}

/// Процесс задачи `task` разобран.
pub fn process_ended(task: u32) {
    {
        let mut state = STATE.lock();
        if !state.claims.is_empty() {
            state.claims.retain(|claim| claim.owner != task);
        }
    }
    if task == SETTLE.load(Ordering::Acquire) {
        // Не доведённое так и не запускается: файлы двух версий вперемешку.
        let left = broken();
        STATE.lock().claims.retain(|claim| claim.owner != 0 || left.contains(&claim.name));
    }
    if !HAVE_PENDING.load(Ordering::Acquire) || task == CHILD.load(Ordering::Acquire) {
        return;
    }
    AGAIN.store(true, Ordering::Release);
    if CHECKING.swap(true, Ordering::AcqRel) {
        return;
    }
    if sched::spawn("pkgwait", check).is_err() {
        CHECKING.store(false, Ordering::Release);
    }
}

/// Отложенные пакеты, из которых никто не работает; второе — есть ли занятые
/// только кончающимися процессами.
fn free() -> (Vec<String>, bool) {
    let pending = STATE.lock().pending.clone();
    let mut ending = false;
    let free = pending
        .into_iter()
        .filter(|name| {
            let users = users(name);
            ending |= !users.is_empty() && users.iter().all(|user| user.ending);
            users.is_empty()
        })
        .collect();
    (free, ending)
}

/// Задача `pkgwait`: закрылась программа, а обновления ждут.
fn check() {
    // Чего ждёт пакет, который свободен, а не ставится (файл держит кто-то
    // ещё, нужный ему пакет занят), ядро не знает: несколько попыток.
    const TRIES: u32 = 5;
    loop {
        while AGAIN.swap(false, Ordering::AcqRel) {
            // Процессы одной программы уходят не разом.
            sched::sleep_ms(1_000);
            let mut found = free();
            for _ in 0..20 {
                if !found.1 {
                    break;
                }
                sched::sleep_ms(500);
                found = free();
            }
            let run = {
                let mut state = STATE.lock();
                let same = state.last_free == found.0;
                state.tries = if same { state.tries + 1 } else { 0 };
                !found.0.is_empty() && (!same || state.tries < TRIES)
            };
            if !run {
                continue;
            }
            kprintln!("  packages    : {} closed, installing what waited", found.0.join(" "));
            match super::spawn_with("/bin/pkg settle", Credentials::ROOT, true) {
                Ok(id) => {
                    CHILD.store(id.as_u32(), Ordering::Release);
                    let _ = sched::wait(id);
                }
                Err(err) => kprintln!("  packages    : pkg settle not started: {err}"),
            }
            reload();
            let now = free().0;
            STATE.lock().last_free = now;
        }
        CHECKING.store(false, Ordering::Release);
        // Процесс, кончившийся между двумя строками, задачи не запустил.
        if !AGAIN.load(Ordering::Acquire) || CHECKING.swap(true, Ordering::AcqRel) {
            return;
        }
    }
}

/// Держит ли кто-нибудь файл `path` открытым или отображённым.
#[must_use]
pub fn held(path: &str) -> bool {
    let Some(Ok(node)) = crate::fs::resolve_as(Credentials::ROOT, path, Access::NONE) else { return false };
    let node: &dyn Node = &*node;
    crate::fs::orphan::is_held(node)
}

/// Ответ `PROCINFO_PACKAGE_USERS`: `<процесс>\t<путь>` на строку.
#[must_use]
pub fn users_text(name: &str) -> String {
    let mut text = String::new();
    for user in users(name) {
        text.push_str(&format!("{}\t{}\n", user.task, user.path.replace(['\t', '\n'], " ")));
    }
    text
}
