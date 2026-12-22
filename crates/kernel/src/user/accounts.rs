//! Несколько учётных записей (23.12, Роман: «нельзя создать нового
//! пользователя»): список, тип «Администратор» / «Обычная», создание, смена
//! типа и пароля, удаление с вопросом о файлах.
//!
//! # Где что лежит
//!
//! * `/etc/passwd` — по строке на запись, формат прежний (`user::signin`);
//!   его же читают `sshd` и `rdpd`.
//! * `/etc/accounts.cfg` (0644) — то, чему в `passwd` места нет:
//!   `account=<имя>:<admin|standard>:<полное имя>:<подсказка>`, `last=` — кто
//!   входил последним, `last_uid=` — наибольший выданный номер: номер
//!   удалённой записи второй раз не выдаётся, иначе новый человек получил бы
//!   чужие файлы.
//!
//! Записи без строки здесь — машины, поставленные раньше: первая запись
//! `passwd` — администратор, остальные — обычные.
//!
//! # Кто это меняет
//!
//! Только ядро, после окна контроля учётных записей (`ui::uac`): пароль
//! администратора. Работа идёт отдельной задачей ([`start`]): обход большой
//! домашней папки под замком стола его бы остановил.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::signin;
use crate::config;
use crate::fs;
use crate::kprintln;
use crate::sync::SpinLock;
use crate::vfs::NodeKind;
use crate::vfs::perm::{Access, Credentials};

const FILE: &str = "accounts.cfg";
const LIMIT: usize = 16 * 1024;
/// Больше записей экран входа не покажет.
pub const MAX_ACCOUNTS: usize = 16;

/// Учётная запись для списков.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub admin: bool,
}

/// Сведения из `accounts.cfg`.
#[derive(Clone, Default)]
pub struct Info {
    pub admin: bool,
    pub full: String,
    pub hint: String,
}

/// Что сделать с записью ([`start`]).
#[derive(Clone, PartialEq, Eq)]
pub enum Job {
    Create { name: String, password: String, admin: bool },
    Password { name: String, password: String },
    Type { name: String, admin: bool },
    /// `files` — удалить и домашнюю папку; иначе она переходит тому, кто вошёл.
    Remove { name: String, files: bool },
}

impl Job {
    /// Строка для окна UAC (`ui::uac::describe`) и журнала; пароля в ней нет.
    #[must_use]
    pub fn command(&self) -> String {
        match self {
            Job::Create { name, admin, .. } => format!("account add {name} {}", tag(*admin)),
            Job::Password { name, .. } => format!("account password {name}"),
            Job::Type { name, admin } => format!("account type {name} {}", tag(*admin)),
            Job::Remove { name, files } => format!("account remove {name} {}", if *files { "files" } else { "keep" }),
        }
    }
}

const fn tag(admin: bool) -> &'static str {
    if admin { "admin" } else { "standard" }
}

/// Тип записи словами.
#[must_use]
pub const fn kind_title(admin: bool) -> &'static str {
    if admin { "Администратор" } else { "Стандартная учётная запись" }
}

/// Что сделает команда — для окна UAC. `None` — команда не наша.
#[must_use]
pub fn describe(command: &str) -> Option<String> {
    let mut words = command.strip_prefix("account ")?.split_whitespace();
    let (verb, name, rest) = (words.next()?, words.next()?, words.next().unwrap_or(""));
    Some(match verb {
        "add" => format!("Добавить пользователя «{name}»: {}", kind_title(rest == "admin")),
        "password" => format!("Сменить пароль пользователя «{name}»"),
        "type" => format!("Изменить тип записи «{name}»: {}", kind_title(rest == "admin")),
        "remove" if rest == "files" => format!("Удалить пользователя «{name}»: вместе с файлами из /home/{name}"),
        "remove" => format!("Удалить пользователя «{name}»: файлы перейдут в вашу домашнюю папку"),
        _ => return None,
    })
}

// ── Чтение ───────────────────────────────────────────────────────────────────

/// Все учётные записи машины, в порядке `/etc/passwd`. Живая система — пусто.
#[must_use]
pub fn list() -> Vec<Entry> {
    let text = config::text(FILE, LIMIT);
    let mut out: Vec<Entry> = Vec::new();
    for line in signin::passwd_text().unwrap_or_default().lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let mut fields = line.split(':');
        let (Some(name), Some(uid), Some(gid)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let (Ok(uid), Ok(gid)) = (uid.parse::<u32>(), gid.parse::<u32>()) else { continue };
        if name.is_empty() || uid == 0 {
            continue;
        }
        let admin = parse(&text, name).map_or(out.is_empty(), |info| info.admin);
        out.push(Entry { name: name.to_string(), uid, gid, admin });
    }
    out
}

/// Первая ли это запись машины (или живой сеанс без записей): её полное имя,
/// подсказка и вид стола лежат там же, где лежали, пока запись была одна.
#[must_use]
pub fn is_first(name: &str) -> bool {
    name.is_empty() || list().first().is_none_or(|first| first.name == name)
}

/// Администратор ли тот, кто вошёл. Живая система (root) — да.
#[must_use]
pub fn session_is_admin() -> bool {
    let me = session_name();
    me.is_empty() || list().into_iter().find(|entry| entry.name == me).is_none_or(|entry| entry.admin)
}

/// Имена администраторов: сначала тот, кто вошёл, если он администратор.
#[must_use]
pub fn admins() -> Vec<String> {
    let me = session_name();
    let mut names: Vec<String> = list().into_iter().filter(|entry| entry.admin).map(|entry| entry.name).collect();
    names.sort_by_key(|name| *name != me);
    names
}

fn session_name() -> String {
    super::session::with_name(|name| String::from(name))
}

fn parse(text: &str, name: &str) -> Option<Info> {
    text.lines().filter_map(|line| line.trim().strip_prefix("account=")).find_map(|line| {
        let mut fields = line.splitn(4, ':');
        if fields.next()? != name {
            return None;
        }
        Some(Info {
            admin: fields.next() == Some("admin"),
            full: fields.next().unwrap_or("").to_string(),
            hint: fields.next().unwrap_or("").to_string(),
        })
    })
}

/// Сведения о записи `name`.
#[must_use]
pub fn info(name: &str) -> Info {
    let admin = list().into_iter().find(|entry| entry.name == name).is_some_and(|entry| entry.admin);
    Info { admin, ..parse(&config::text(FILE, LIMIT), name).unwrap_or_default() }
}

/// Кто входил последним (пусто — ещё не записано).
#[must_use]
pub fn last() -> String {
    sysconf::value(&config::text(FILE, LIMIT), "last").unwrap_or("").to_string()
}

/// Запомнить, кто вошёл.
pub fn note_last(name: &str) {
    if last() != name {
        let text = config::replace_key(&file_text(), "last", name);
        let _ = config::write(FILE, &text);
    }
}

// ── Запись ───────────────────────────────────────────────────────────────────

fn file_text() -> String {
    let text = config::text(FILE, LIMIT);
    if text.is_empty() {
        String::from("# Accounts of this computer: account=name:admin|standard:full name:password hint\n")
    } else {
        text
    }
}

/// Заменить строку записи `name` (`None` — убрать).
fn store(name: &str, info: Option<&Info>) -> Result<(), String> {
    let mut out = String::new();
    for line in file_text().lines() {
        let mine = line.trim().strip_prefix("account=").is_some_and(|rest| rest.split(':').next() == Some(name));
        if !mine {
            out.push_str(line);
            out.push('\n');
        }
    }
    if let Some(info) = info {
        // Двоеточие и перевод строки разорвали бы строку файла.
        let clean = |text: &str| text.chars().filter(|ch| !ch.is_control() && *ch != ':').take(64).collect::<String>();
        out.push_str(&format!("account={name}:{}:{}:{}\n", tag(info.admin), clean(&info.full), clean(&info.hint)));
    }
    signin::write_safely(FILE, &out, 0o644)
}

/// Изменить сведения записи `name`.
pub fn change(name: &str, edit: impl FnOnce(&mut Info)) -> Result<(), String> {
    let mut now = info(name);
    edit(&mut now);
    store(name, Some(&now))
}

/// Запись переименовали (первая настройка).
pub(super) fn renamed(old: &str, new: &str) {
    if let Some(info) = parse(&config::text(FILE, LIMIT), old) {
        let _ = store(old, None);
        let _ = store(new, Some(&info));
    }
}

/// Что не так с именем новой записи (`None` — годится).
#[must_use]
pub fn name_problem(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some(String::from("Введите имя пользователя"));
    }
    if !signin::valid_user(name) {
        return Some(String::from("Имя: маленькие латинские буквы, цифры, «-» и «_»; первая — буква"));
    }
    let known = list();
    if name == "root" || known.iter().any(|entry| entry.name == name) {
        return Some(format!("Имя «{name}» уже занято"));
    }
    if known.len() >= MAX_ACCOUNTS {
        return Some(format!("На этом компьютере уже {MAX_ACCOUNTS} учётных записей"));
    }
    if matches!(fs::resolve_as(Credentials::ROOT, &format!("/home/{name}"), Access::NONE), Some(Ok(_))) {
        return Some(format!("Папка /home/{name} уже есть — выберите другое имя"));
    }
    None
}

/// Что не так с паролем.
#[must_use]
pub fn password_problem(password: &str) -> Option<String> {
    if password.is_empty() {
        return Some(String::from("Введите пароль"));
    }
    (password.chars().count() > signin::PASSWORD_MAX).then(|| format!("Пароль длиннее {} знаков", signin::PASSWORD_MAX))
}

fn next_uid() -> u32 {
    let used = sysconf::value(&config::text(FILE, LIMIT), "last_uid").and_then(|value| value.parse::<u32>().ok()).unwrap_or(0);
    list().iter().map(|entry| entry.uid).chain([used, signin::FIRST_UID]).max().unwrap_or(signin::FIRST_UID) + 1
}

fn create(name: &str, password: &str, admin: bool) -> Result<String, String> {
    if list().is_empty() {
        return Err(String::from("Учётные записи есть у установленной системы, а эта работает с носителя"));
    }
    if let Some(problem) = name_problem(name).or_else(|| password_problem(password)) {
        return Err(problem);
    }
    let uid = next_uid();
    // Номер занят раньше, чем запись появится: обрыв питания между двумя
    // файлами оставит дыру в номерах, а не два человека с одним номером.
    let text = config::replace_key(&file_text(), "last_uid", &format!("{uid}"));
    signin::write_safely(FILE, &text, 0o644)?;
    store(name, Some(&Info { admin, ..Info::default() }))?;
    signin::make_home(name, uid, 0o700)?;
    let mut passwd = signin::passwd_text().ok_or_else(|| String::from("/etc/passwd не прочитан"))?;
    if !passwd.ends_with('\n') {
        passwd.push('\n');
    }
    let [algorithm, salt, digest] = signin::password_fields(password);
    passwd.push_str(&format!("{name}:{uid}:{uid}:0700:/home/{name}:{algorithm}:{salt}:{digest}\n"));
    if let Err(err) = signin::write_safely("passwd", &passwd, 0o640) {
        let _ = store(name, None);
        let _ = remove_tree(&format!("/home/{name}"), 0);
        return Err(err);
    }
    signin::store_nt_hash(name, Some(smb::ntlm::nt_hash(password)));
    kprintln!("  accounts    : '{name}' created (uid {uid}, {}, home /home/{name} 0700)", tag(admin));
    Ok(format!("Пользователь «{name}» добавлен"))
}

/// Останется ли администратор, если `name` им быть перестанет.
fn other_admin(name: &str) -> bool {
    list().iter().any(|entry| entry.admin && entry.name != name)
}

fn set_type(name: &str, admin: bool) -> Result<String, String> {
    if !list().iter().any(|entry| entry.name == name) {
        return Err(format!("Учётной записи «{name}» нет"));
    }
    if !admin && !other_admin(name) {
        return Err(String::from("Это единственный администратор: сначала сделайте администратором другого"));
    }
    change(name, |info| info.admin = admin)?;
    kprintln!("  accounts    : '{name}' is {} now", tag(admin));
    Ok(format!("«{name}» — {}", if admin { "администратор" } else { "стандартная учётная запись" }))
}

fn set_password(name: &str, password: &str) -> Result<String, String> {
    if let Some(problem) = password_problem(password) {
        return Err(problem);
    }
    signin::set_password_of(name, password)?;
    // ПИН выбирал прежний хозяин пароля: по нему вошли бы мимо нового.
    if signin::has_pin_of(name) {
        signin::remove_pin_of(name)?;
    }
    Ok(format!("Пароль пользователя «{name}» изменён"))
}

fn remove(name: &str, files: bool) -> Result<String, String> {
    let me = session_name();
    if name == me {
        return Err(String::from("Нельзя удалить учётную запись, под которой вы вошли"));
    }
    let Some(entry) = list().into_iter().find(|entry| entry.name == name) else {
        return Err(format!("Учётной записи «{name}» нет"));
    };
    if entry.admin && !other_admin(name) {
        return Err(String::from("Это единственный администратор"));
    }
    // Сначала войти становится нельзя, потом снимаются его программы (вход по
    // SSH), потом трогаются файлы.
    let passwd: String = signin::passwd_text()
        .unwrap_or_default()
        .lines()
        .filter(|line| line.trim().split(':').next() != Some(name))
        .flat_map(|line| [line, "\n"])
        .collect();
    signin::write_safely("passwd", &passwd, 0o640)?;
    store(name, None)?;
    if last() == name {
        note_last(&me);
    }
    signin::store_nt_hash(name, None);
    if signin::has_pin_of(name) {
        signin::remove_pin_of(name)?;
    }
    let rdp = config::text("rdp.cfg", 4096);
    if let Some(users) = sysconf::value(&rdp, "users").filter(|users| users.split(',').any(|user| user.trim() == name)) {
        let left: Vec<&str> = users.split(',').map(str::trim).filter(|user| *user != name && !user.is_empty()).collect();
        // Пустой список означает «все»: удаление последнего из списка не
        // должно открыть вход остальным.
        let left = if left.is_empty() { me.clone() } else { left.join(",") };
        let _ = config::write("rdp.cfg", &config::replace_key(&rdp, "users", &left));
    }
    let ended = end_programs(entry.uid, 1_500);
    let home = format!("/home/{name}");
    let said = if files {
        remove_tree(&home, 0).map_err(|err| format!("Учётная запись удалена, но не все файлы: {err}"))?;
        #[cfg(target_arch = "x86_64")]
        crate::linux::links::forget_under(&home);
        format!("Пользователь «{name}» и его файлы удалены")
    } else {
        let folder = hand_over(&home, name, &me)?;
        format!("Пользователь «{name}» удалён, его файлы — в {folder}")
    };
    let _ = fs::sync_root();
    kprintln!("  accounts    : '{name}' removed ({}, {ended} program(s) ended)", if files { "with files" } else { "files kept" });
    Ok(said)
}

/// Домашняя папка удалённого — `Файлы <имя>` в папке `me`, с его владельцем.
fn hand_over(home: &str, name: &str, me: &str) -> Result<String, String> {
    let owner = super::session::credentials();
    let base = if me.is_empty() { String::from("/root") } else { format!("/home/{me}") };
    let mut target = format!("{base}/Файлы {name}");
    for n in 2..100 {
        if !matches!(fs::resolve_as(Credentials::ROOT, &target, Access::NONE), Some(Ok(_))) {
            break;
        }
        target = format!("{base}/Файлы {name} ({n})");
    }
    change_owner(home, owner, 0).map_err(|err| format!("Учётная запись удалена, но файлы остались в {home}: {err}"))?;
    match fs::rename_as(Credentials::ROOT, home, &target) {
        Some(Ok(())) => {
            #[cfg(target_arch = "x86_64")]
            crate::linux::links::rename_under(home, &target);
            Ok(target)
        }
        Some(Err(err)) => Err(format!("Учётная запись удалена, файлы остались в {home}: {err:?}")),
        None => Err(String::from("файловой системы нет")),
    }
}

/// Глубже каталоги не обходятся (стек задачи ядра).
const DEPTH: usize = 48;

fn change_owner(path: &str, owner: Credentials, depth: usize) -> Result<(), String> {
    if depth > DEPTH {
        return Err(format!("{path}: слишком глубоко"));
    }
    let node = match fs::resolve_as(Credentials::ROOT, path, Access::NONE) {
        Some(Ok(node)) => node,
        Some(Err(err)) => return Err(format!("{path}: {err:?}")),
        None => return Err(String::from("файловой системы нет")),
    };
    let directory = node.metadata().kind == NodeKind::Directory;
    node.chown(owner.uid, owner.gid).map_err(|err| format!("{path}: {err:?}"))?;
    drop(node);
    if directory {
        for name in children(path)? {
            change_owner(&format!("{path}/{name}"), owner, depth + 1)?;
        }
    }
    Ok(())
}

fn children(path: &str) -> Result<Vec<String>, String> {
    match fs::list(path) {
        Some(Ok(entries)) => Ok(entries.into_iter().map(|entry| entry.name).filter(|name| name != "." && name != "..").collect()),
        Some(Err(err)) => Err(format!("{path}: {err:?}")),
        None => Err(String::from("файловой системы нет")),
    }
}

fn remove_tree(path: &str, depth: usize) -> Result<(), String> {
    if depth > DEPTH {
        return Err(format!("{path}: слишком глубоко"));
    }
    if matches!(fs::resolve_as(Credentials::ROOT, path, Access::NONE), Some(Ok(node)) if node.metadata().kind == NodeKind::Directory) {
        for name in children(path)? {
            remove_tree(&format!("{path}/{name}"), depth + 1)?;
        }
    }
    match fs::remove_as(Credentials::ROOT, path) {
        Some(Ok(()) | Err(crate::vfs::VfsError::NotFound)) => Ok(()),
        Some(Err(err)) => Err(format!("{path}: {err:?}")),
        None => Err(String::from("файловой системы нет")),
    }
}

/// Снять все программы пользователя `uid`: процессам Linux — `SIGTERM`, через
/// `grace_ms` — `SIGKILL`; родным — просьба о снятии. Ждёт, пока уйдут (не
/// дольше срока и ещё секунды). Ответ — сколько снималось. Ждать под замком
/// стола нельзя: зовут из задач.
pub fn end_programs(uid: u32, grace_ms: u64) -> usize {
    let asked = super::programs_of(uid);
    if asked.is_empty() {
        return 0;
    }
    let ask = |id: crate::sched::TaskId, linux: bool, signal: u8| {
        #[cfg(target_arch = "x86_64")]
        if linux {
            crate::linux::signal::send_to_process(id.as_u32(), usize::from(signal), false);
            return;
        }
        let _ = (linux, signal);
        let _ = super::request_kill(id);
    };
    for &(id, linux) in &asked {
        ask(id, linux, 15);
    }
    for (signal, wait) in [(9u8, grace_ms), (0, 1_000)] {
        let started = crate::time::uptime_ms();
        while crate::time::uptime_ms() - started < wait {
            if super::programs_of(uid).is_empty() {
                return asked.len();
            }
            crate::sched::sleep_ms(50);
        }
        if signal != 0 {
            for (id, linux) in super::programs_of(uid) {
                ask(id, linux, signal);
            }
        }
    }
    let left = super::programs_of(uid).len();
    if left > 0 {
        kprintln!("  accounts    : {left} program(s) of uid {uid} did not end");
    }
    asked.len()
}

// ── Задача ───────────────────────────────────────────────────────────────────

static JOB: SpinLock<Option<Job>> = SpinLock::new(None);
static RESULT: SpinLock<Option<Result<String, String>>> = SpinLock::new(None);

/// Выполнить `job` отдельной задачей; ответ — [`take_result`].
pub fn start(job: Job) -> Result<(), String> {
    {
        let mut slot = JOB.lock();
        if slot.is_some() {
            return Err(String::from("Предыдущее изменение ещё выполняется"));
        }
        *slot = Some(job);
    }
    RESULT.lock().take();
    if let Err(err) = crate::sched::spawn_daemon("accounts", task) {
        JOB.lock().take();
        return Err(format!("Не удалось начать: {err:?}"));
    }
    Ok(())
}

fn task() {
    let Some(job) = JOB.lock().clone() else { return };
    let result = match &job {
        Job::Create { name, password, admin } => create(name, password, *admin),
        Job::Password { name, password } => set_password(name, password),
        Job::Type { name, admin } => set_type(name, *admin),
        Job::Remove { name, files } => remove(name, *files),
    };
    if let Err(err) = &result {
        kprintln!("  accounts    : '{}' failed: {err}", job.command());
    }
    *RESULT.lock() = Some(result);
    JOB.lock().take();
}

/// Идёт ли изменение.
#[must_use]
pub fn busy() -> bool {
    JOB.lock().is_some()
}

/// Чем кончилось последнее изменение (один раз).
pub fn take_result() -> Option<Result<String, String>> {
    RESULT.lock().take()
}
