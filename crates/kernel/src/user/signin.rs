//! Вход в систему и первая настройка (29.11, Роман: «как OOBE Windows 11»):
//! пароль и ПИН-код учётной записи, имя компьютера, полное имя, подсказка к
//! паролю, выбор «отправлять диагностические данные», сведения установщика.
//!
//! # Где что лежит
//!
//! * `/etc/passwd` (0640) — строка установщика `name:uid:gid:mode:home:
//!   fnv1a64-4096:salt:digest` (см. `crates/installer/src/account.rs`). Смена
//!   пароля пишет ту же строку с новой солью: формат читают ядро
//!   ([`super::session::verify_password`]), `sshd` и `rdpd`.
//! * `/etc/pin` (0600, только root) — `name:pbkdf2-sha256-<раунды>:<соль
//!   hex>:<ключ hex>`. ПИН — четыре–восемь цифр, перебор их мал, поэтому хеш
//!   медленный (PBKDF2-HMAC-SHA256, 10 000 раундов, соль 16 случайных байт),
//!   а неверные попытки задерживают вход ([`attempt_allowed`]).
//! * `/etc/rdp-ntlm` (0600) — NT-хеш для NLA удалённого рабочего стола
//!   (`/bin/rdpd`, 2de9fff). Новый пароль сразу даёт новый хеш: иначе старый
//!   пароль продолжал бы пускать по RDP.
//! * `/etc/hostname` — имя компьютера ([`hostname`]): его отдают `uname`,
//!   `/etc/hosts` программ Linux, NetBIOS/LLMNR (`net::lan`), «О системе».
//! * `/etc/system.cfg` — `fullname=` и `password_hint=` (открытые сведения, как
//!   имя на экране входа Windows), `user=`/`home=` при переименовании.
//! * `/etc/privacy.cfg` — `diagnostics=on|off`. Сбор и отправку делает другая
//!   часть системы; здесь — только выбор человека.
//! * `/etc/install.cfg` — пишет установщик: `edition=`, `components=`.
//! * `/etc/oobe.cfg` — `done=1`: первая настройка пройдена.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::config;
use crate::fs;
use crate::kprintln;
use crate::sync::SpinLock;
use crate::vfs::perm::Credentials;

const PASSWD: &str = "passwd";
const PIN_FILE: &str = "pin";
const NTLM_FILE: &str = "rdp-ntlm";
const SYSTEM: &str = "system.cfg";
const PRIVACY: &str = "privacy.cfg";
const INSTALL: &str = "install.cfg";
const OOBE: &str = "oobe.cfg";
const HOSTNAME: &str = "hostname";

/// Раунды FNV пароля — как у установщика (`fnv1a64-4096`).
const PASSWORD_ROUNDS: u32 = 4096;
/// Раунды PBKDF2 у ПИН-кода.
const PIN_ROUNDS: u32 = 10_000;
/// Длина ПИН-кода.
pub const PIN_MIN: usize = 4;
pub const PIN_MAX: usize = 8;
/// Наибольшая длина пароля (как у установщика).
pub const PASSWORD_MAX: usize = 32;
/// Имя учётной записи — до 16 знаков (`useradd`).
pub const USER_MAX: usize = 16;
/// Имя компьютера — до 15 знаков (NetBIOS, как в Windows).
pub const HOST_MAX: usize = 15;
/// Сколько неверных попыток подряд проходит без задержки.
pub const FREE_ATTEMPTS: u32 = 5;
/// Задержка после них: 30 с, дальше вдвое за каждую ошибку, не больше 5 мин.
const LOCKOUT_MS: u64 = 30_000;
const LOCKOUT_MAX_MS: u64 = 300_000;

// ── Учётная запись ───────────────────────────────────────────────────────────

/// Строка учётной записи сеанса.
#[derive(Clone)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    /// Есть ли отпечаток пароля (у строки без него пароль не спрашивается).
    pub has_password: bool,
}

pub(super) fn passwd_text() -> Option<String> {
    let (bytes, _) = config::read(PASSWD, 8 * 1024)?;
    String::from_utf8(bytes).ok()
}

fn session_name() -> String {
    super::session::with_name(|name| String::from(name))
}

/// Учётная запись того, кто вошёл. `None` — живая система (root, файла нет).
#[must_use]
pub fn account() -> Option<Account> {
    account_of(&session_name())
}

/// Учётная запись по имени (23.12).
#[must_use]
pub fn account_of(me: &str) -> Option<Account> {
    if me.is_empty() {
        return None;
    }
    let text = passwd_text()?;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 5 || fields[0] != me {
            continue;
        }
        return Some(Account {
            name: fields[0].to_string(),
            uid: fields[1].parse().unwrap_or(1000),
            gid: fields[2].parse().unwrap_or(1000),
            home: fields[4].to_string(),
            has_password: fields.len() >= 8 && !fields[7].is_empty(),
        });
    }
    None
}

/// Допустимо ли имя учётной записи — те же правила, что у установщика.
#[must_use]
pub fn valid_user(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false };
    name.len() <= USER_MAX
        && first.is_ascii_lowercase()
        && name.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_')
}

/// Переписать строку учётной записи `me`: `edit` получает поля строки.
fn edit_passwd(me: &str, edit: impl FnOnce(&mut Vec<String>)) -> Result<(), String> {
    let text = passwd_text().ok_or_else(|| String::from("учётных записей нет: система загружена с носителя"))?;
    let mut out = String::new();
    let mut found = false;
    let mut edit = Some(edit);
    for line in text.lines() {
        let trimmed = line.trim();
        let fields: Vec<String> = trimmed.split(':').map(String::from).collect();
        if !found && !trimmed.starts_with('#') && fields.len() >= 5 && fields[0] == me {
            found = true;
            let mut fields = fields;
            while fields.len() < 8 {
                fields.push(String::new());
            }
            if let Some(edit) = edit.take() {
                edit(&mut fields);
            }
            out.push_str(&fields.join(":"));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    if !found {
        return Err(format!("учётной записи «{me}» нет в /etc/passwd"));
    }
    write_safely(PASSWD, &out, 0o640)
}

/// Записать настройку так, чтобы пропавшее питание не оставило пустой файл:
/// сначала `<имя>.new`, потом переименование поверх. Файловая система, не
/// умеющая заменить файл переименованием, получает обычную запись.
pub(super) fn write_safely(name: &str, text: &str, mode: u16) -> Result<(), String> {
    let fresh = format!("{}/{name}.new", config::ETC);
    let full = format!("{}/{name}", config::ETC);
    let _ = fs::remove_as(Credentials::ROOT, &fresh);
    let staged = match fs::create_as(Credentials::ROOT, &fresh, mode) {
        Some(Ok(node)) => {
            let _ = node.chmod(mode);
            node.write_at(0, text.as_bytes()).is_ok()
        }
        _ => false,
    };
    if staged && matches!(fs::rename_as(Credentials::ROOT, &fresh, &full), Some(Ok(()))) {
        let _ = fs::sync_root();
        return Ok(());
    }
    let _ = fs::remove_as(Credentials::ROOT, &fresh);
    let result = if mode == 0o600 { config::write_private(name, text) } else { config::write(name, text) };
    result.map_err(|err| format!("/etc/{name} не записан: {err:?}"))
}

pub(super) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    let _ = crate::random::fill(&mut out);
    out
}

/// Сменить пароль. Пустой — пароль убрать нельзя: у установленной системы он
/// обязателен (вход по RDP/SSH без пароля был бы открытой дверью).
pub fn set_password(password: &str) -> Result<(), String> {
    set_password_of(&session_name(), password)
}

/// Поля `алгоритм:соль:отпечаток` строки `/etc/passwd` для нового пароля.
pub(super) fn password_fields(password: &str) -> [String; 3] {
    let salt = u64::from_le_bytes(random_bytes::<8>());
    let digest = super::session::derive(password, salt, PASSWORD_ROUNDS);
    [format!("fnv1a64-{PASSWORD_ROUNDS}"), format!("{salt:016x}"), format!("{digest:016x}")]
}

/// Сменить пароль учётной записи `me` (23.12: и чужой — администратором).
pub fn set_password_of(me: &str, password: &str) -> Result<(), String> {
    if password.is_empty() {
        return Err(String::from("пароль не может быть пустым"));
    }
    if password.chars().count() > PASSWORD_MAX {
        return Err(format!("пароль длиннее {PASSWORD_MAX} знаков"));
    }
    let [algorithm, salt, digest] = password_fields(password);
    edit_passwd(me, |fields| {
        fields[5] = algorithm;
        fields[6] = salt;
        fields[7] = digest;
    })?;
    // RDP (NLA) proves the password by its NT hash: the new one goes in at
    // once, the old one must stop working.
    store_nt_hash(me, Some(smb::ntlm::nt_hash(password)));
    kprintln!("  signin      : password of '{me}' changed (passwd, rdp-ntlm)");
    Ok(())
}

/// Строки `name:hex` файла `/etc/rdp-ntlm`.
fn ntlm_lines() -> Vec<(String, String)> {
    config::text(NTLM_FILE, 64 * 1024)
        .lines()
        .filter_map(|line| line.trim().split_once(':').map(|(name, hex)| (name.to_string(), hex.to_string())))
        .collect()
}

fn write_ntlm(lines: &[(String, String)]) -> Result<(), String> {
    let mut text = String::new();
    for (name, hex) in lines {
        text.push_str(name);
        text.push(':');
        text.push_str(hex);
        text.push('\n');
    }
    write_safely(NTLM_FILE, &text, 0o600)
}

/// Записать (или стереть) NT-хеш пользователя для `rdpd`.
pub(super) fn store_nt_hash(user: &str, hash: Option<[u8; 16]>) {
    let mut lines: Vec<(String, String)> = ntlm_lines().into_iter().filter(|(name, _)| !name.eq_ignore_ascii_case(user)).collect();
    if let Some(hash) = hash {
        lines.push((user.to_string(), hex(&hash)));
    }
    if let Err(err) = write_ntlm(&lines) {
        // Не записать новый хеш хуже, чем оставить старый: стереть файл —
        // rdpd спросит пароль по TLS и запишет хеш сам (2de9fff).
        kprintln!("  signin      : {err}; /etc/rdp-ntlm removed");
        let _ = config::reset(NTLM_FILE);
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

/// Переименовать учётную запись сеанса (OOBE). Домашний каталог
/// `/home/<старое>` переезжает в `/home/<новое>`: стол и программы выводят
/// его из имени. Права и uid не меняются.
pub fn rename_account(new: &str) -> Result<(), String> {
    let Some(account) = account() else {
        return Err(String::from("учётной записи нет: система загружена с носителя"));
    };
    let old = account.name.clone();
    if new == old {
        return Ok(());
    }
    if !valid_user(new) {
        return Err(String::from("имя: строчные латинские буквы, цифры, «-» и «_», первая — буква, до 16 знаков"));
    }
    let taken = passwd_text().unwrap_or_default().lines().any(|line| line.split(':').next() == Some(new));
    if taken || new == "root" {
        return Err(format!("имя «{new}» уже занято"));
    }
    let old_home = format!("/home/{old}");
    let new_home = format!("/home/{new}");
    let home = if account.home == old_home {
        match fs::rename_as(Credentials::ROOT, &old_home, &new_home) {
            Some(Ok(())) => new_home.clone(),
            Some(Err(err)) => return Err(format!("домашний каталог не переименован: {err:?}")),
            None => return Err(String::from("файловой системы нет")),
        }
    } else {
        account.home.clone()
    };
    if let Err(err) = edit_passwd(&old, |fields| {
        fields[0] = new.to_string();
        fields[4] = home.clone();
    }) {
        if home != account.home {
            let _ = fs::rename_as(Credentials::ROOT, &new_home, &old_home);
        }
        return Err(err);
    }
    super::session::rename(new);
    let mut system = config::text(SYSTEM, 4096);
    if system.lines().any(|line| line.starts_with("user=")) {
        system = config::replace_key(&system, "user", new);
        system = config::replace_key(&system, "home", &home);
        let _ = config::write(SYSTEM, &system);
    }
    // The PIN and the NT hash belong to the account, not to its old name.
    let pins: Vec<(String, String)> =
        pin_lines().into_iter().map(|(name, rest)| if name == old { (new.to_string(), rest) } else { (name, rest) }).collect();
    if !pins.is_empty() {
        let _ = write_pins(&pins);
    }
    let ntlm: Vec<(String, String)> =
        ntlm_lines().into_iter().map(|(name, hex)| if name.eq_ignore_ascii_case(&old) { (new.to_string(), hex) } else { (name, hex) }).collect();
    if !ntlm.is_empty() {
        let _ = write_ntlm(&ntlm);
    }
    let rdp = config::text("rdp.cfg", 4096);
    if let Some(users) = rdp.lines().find_map(|line| line.strip_prefix("users=")) {
        let renamed: Vec<&str> = users.split(',').map(|user| if user.trim() == old { new } else { user }).collect();
        let _ = config::write("rdp.cfg", &config::replace_key(&rdp, "users", &renamed.join(",")));
    }
    super::accounts::renamed(&old, new);
    kprintln!("  signin      : account '{old}' renamed to '{new}', home {home}");
    Ok(())
}

// ── Полное имя и подсказка ───────────────────────────────────────────────────

fn system_key(key: &str) -> String {
    let prefix = format!("{key}=");
    config::text(SYSTEM, 4096).lines().find_map(|line| line.trim().strip_prefix(prefix.as_str()).map(String::from)).unwrap_or_default()
}

fn set_system_key(key: &str, value: &str) -> Result<(), String> {
    // Одна строка: перевод строки в значении разорвал бы файл.
    let value: String = value.chars().filter(|ch| !ch.is_control()).take(64).collect();
    let text = config::text(SYSTEM, 4096);
    config::write(SYSTEM, &config::replace_key(&text, key, value.trim())).map_err(|err| format!("/etc/system.cfg не записан: {err:?}"))
}

/// Полное имя («Роман Кощеев») — показывается на экране входа и в «Пуске».
#[must_use]
pub fn full_name() -> String {
    full_name_of(&session_name())
}

/// Полное имя учётной записи `me` (23.12): первая запись машины держит его в
/// `/etc/system.cfg`, остальные — в `/etc/accounts.cfg`.
#[must_use]
pub fn full_name_of(me: &str) -> String {
    if super::accounts::is_first(me) { system_key("fullname") } else { super::accounts::info(me).full }
}

pub fn set_full_name(name: &str) -> Result<(), String> {
    let me = session_name();
    if !super::accounts::is_first(&me) {
        return super::accounts::change(&me, |info| info.full = name.trim().to_string());
    }
    set_system_key("fullname", name)
}

/// Подсказка к паролю: экран входа показывает её после неверного пароля.
#[must_use]
pub fn password_hint() -> String {
    password_hint_of(&session_name())
}

/// Подсказка учётной записи `me`.
#[must_use]
pub fn password_hint_of(me: &str) -> String {
    if super::accounts::is_first(me) { system_key("password_hint") } else { super::accounts::info(me).hint }
}

pub fn set_password_hint(hint: &str) -> Result<(), String> {
    let me = session_name();
    if !super::accounts::is_first(&me) {
        return super::accounts::change(&me, |info| info.hint = hint.trim().to_string());
    }
    set_system_key("password_hint", hint)
}

/// Как назвать того, кто вошёл: полное имя, а без него — имя учётной записи.
#[must_use]
pub fn display_name() -> String {
    display_name_of(&session_name())
}

/// То же для учётной записи `me`.
#[must_use]
pub fn display_name_of(me: &str) -> String {
    let full = full_name_of(me);
    if full.is_empty() { me.to_string() } else { full }
}

// ── ПИН-код ──────────────────────────────────────────────────────────────────

/// ПИН-код: только цифры, от четырёх до восьми.
#[must_use]
pub fn valid_pin(pin: &str) -> bool {
    (PIN_MIN..=PIN_MAX).contains(&pin.len()) && pin.bytes().all(|byte| byte.is_ascii_digit())
}

/// PBKDF2-HMAC-SHA256, один блок (32 байта).
fn pbkdf2(secret: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut u = smb::crypto::hmac_sha256(secret, &[salt, &1u32.to_be_bytes()]);
    let mut out = u;
    for _ in 1..rounds {
        u = smb::crypto::hmac_sha256(secret, &[&u]);
        for (o, b) in out.iter_mut().zip(u.iter()) {
            *o ^= *b;
        }
    }
    out
}

/// Строки `name:алгоритм:соль:ключ` файла `/etc/pin`: имя и остальное.
fn pin_lines() -> Vec<(String, String)> {
    config::text(PIN_FILE, 16 * 1024)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once(':').map(|(name, rest)| (name.to_string(), rest.to_string())))
        .collect()
}

fn write_pins(lines: &[(String, String)]) -> Result<(), String> {
    if lines.is_empty() {
        return config::reset(PIN_FILE).map(|_| ()).map_err(|err| format!("/etc/pin не удалён: {err:?}"));
    }
    let mut text = String::from("# PIN codes: name:pbkdf2-sha256-<rounds>:<salt hex>:<key hex> (user/signin.rs)\n");
    for (name, rest) in lines {
        text.push_str(name);
        text.push(':');
        text.push_str(rest);
        text.push('\n');
    }
    write_safely(PIN_FILE, &text, 0o600)
}

/// Задан ли ПИН у того, кто вошёл.
#[must_use]
pub fn has_pin() -> bool {
    has_pin_of(&session_name())
}

/// Задан ли ПИН у учётной записи `me`.
#[must_use]
pub fn has_pin_of(me: &str) -> bool {
    !me.is_empty() && pin_lines().iter().any(|(name, _)| name == me)
}

/// Задать или сменить ПИН.
pub fn set_pin(pin: &str) -> Result<(), String> {
    if !valid_pin(pin) {
        return Err(format!("ПИН-код — от {PIN_MIN} до {PIN_MAX} цифр"));
    }
    let me = session_name();
    if me.is_empty() || account().is_none() {
        return Err(String::from("ПИН задаётся учётной записи, а система загружена с носителя"));
    }
    let salt = random_bytes::<16>();
    let started = crate::time::uptime_ms();
    let key = pbkdf2(pin.as_bytes(), &salt, PIN_ROUNDS);
    let mut lines: Vec<(String, String)> = pin_lines().into_iter().filter(|(name, _)| *name != me).collect();
    lines.push((me.clone(), format!("pbkdf2-sha256-{PIN_ROUNDS}:{}:{}", hex(&salt), hex(&key))));
    write_pins(&lines)?;
    kprintln!("  signin      : PIN of '{me}' set ({} digits, PBKDF2 {PIN_ROUNDS} rounds in {} ms)", pin.len(), crate::time::uptime_ms() - started);
    Ok(())
}

/// Удалить ПИН: вход снова только паролем.
pub fn remove_pin() -> Result<(), String> {
    remove_pin_of(&session_name())
}

/// Удалить ПИН учётной записи `me`.
pub(super) fn remove_pin_of(me: &str) -> Result<(), String> {
    let lines: Vec<(String, String)> = pin_lines().into_iter().filter(|(name, _)| name != me).collect();
    write_pins(&lines)?;
    kprintln!("  signin      : PIN of '{me}' removed");
    Ok(())
}

/// Проверить ПИН учётной записи `me`. `None` — ПИН не задан.
#[must_use]
pub fn verify_pin_of(me: &str, pin: &str) -> Option<bool> {
    let (_, rest) = pin_lines().into_iter().find(|(name, _)| name == me)?;
    let mut parts = rest.split(':');
    let rounds = parts.next()?.strip_prefix("pbkdf2-sha256-")?.parse::<u32>().ok()?.clamp(1, 1_000_000);
    let salt = unhex(parts.next()?)?;
    let key = unhex(parts.next()?)?;
    if !valid_pin(pin) {
        return Some(false);
    }
    let derived = pbkdf2(pin.as_bytes(), &salt, rounds);
    // Без раннего выхода: время сравнения не подсказывает, сколько байт сошлось.
    let diff = derived.iter().zip(key.iter()).fold(u8::from(key.len() != 32), |acc, (a, b)| acc | (a ^ b));
    Some(diff == 0)
}

// ── Неверные попытки ─────────────────────────────────────────────────────────

/// Неверных попыток подряд и до какого мгновения вход закрыт.
static ATTEMPTS: SpinLock<(u32, u64)> = SpinLock::new((0, 0));

/// Можно ли пробовать сейчас. `Err(секунды)` — сколько ещё ждать.
pub fn attempt_allowed() -> Result<(), u64> {
    let (_, until) = *ATTEMPTS.lock();
    let now = crate::time::uptime_ms();
    if now < until { Err((until - now).div_ceil(1000)) } else { Ok(()) }
}

/// Неверный ПИН или пароль. Возвращает задержку в секундах, если она началась.
pub fn record_failure() -> Option<u64> {
    let mut guard = ATTEMPTS.lock();
    guard.0 += 1;
    let failures = guard.0;
    if failures < FREE_ATTEMPTS {
        return None;
    }
    let delay = (LOCKOUT_MS << (failures - FREE_ATTEMPTS).min(4)).min(LOCKOUT_MAX_MS);
    guard.1 = crate::time::uptime_ms() + delay;
    drop(guard);
    kprintln!("  signin      : {failures} wrong attempts in a row, sign-in delayed {} s", delay / 1000);
    Some(delay / 1000)
}

/// Вошли — счёт ошибок с начала.
pub fn record_success() {
    *ATTEMPTS.lock() = (0, 0);
}

/// Сколько неверных попыток подряд сейчас.
#[must_use]
pub fn failures() -> u32 {
    ATTEMPTS.lock().0
}

// ── Имя компьютера ───────────────────────────────────────────────────────────

/// Имя по умолчанию — то, что `uname` отдавал до 29.11.
const DEFAULT_HOST: &str = "fossai";

static HOST: SpinLock<Option<String>> = SpinLock::new(None);

/// Допустимо ли имя компьютера: латиница, цифры и дефис, до 15 знаков, не
/// только цифры, без дефиса по краям (правила Windows и DNS).
#[must_use]
pub fn valid_hostname(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= HOST_MAX
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.bytes().all(|byte| byte.is_ascii_digit())
}

/// Имя этого компьютера (`/etc/hostname`, иначе `fossai`).
#[must_use]
pub fn hostname() -> String {
    if let Some(name) = HOST.lock().clone() {
        return name;
    }
    let name = config::text(HOSTNAME, 256).lines().next().map(str::trim).filter(|name| valid_hostname(name)).unwrap_or(DEFAULT_HOST).to_string();
    *HOST.lock() = Some(name.clone());
    name
}

/// Сменить имя компьютера: файл и всё, что его отдаёт, — сразу.
pub fn set_hostname(name: &str) -> Result<(), String> {
    if !valid_hostname(name) {
        return Err(String::from("имя компьютера: латинские буквы, цифры и дефис, до 15 знаков"));
    }
    config::write(HOSTNAME, &format!("{name}\n")).map_err(|err| format!("/etc/hostname не записан: {err:?}"))?;
    *HOST.lock() = Some(name.to_string());
    kprintln!("  signin      : computer name '{name}'");
    Ok(())
}

// ── Конфиденциальность ───────────────────────────────────────────────────────

/// Выбор «Отправлять диагностические данные». `None` — ещё не спрашивали.
#[must_use]
pub fn diagnostics() -> Option<bool> {
    let text = config::text(PRIVACY, 4096);
    text.lines().find_map(|line| match line.trim().strip_prefix("diagnostics=")? {
        "on" | "1" | "yes" => Some(true),
        "off" | "0" | "no" => Some(false),
        _ => None,
    })
}

pub fn set_diagnostics(on: bool) -> Result<(), String> {
    let mut text = config::text(PRIVACY, 4096);
    if text.is_empty() {
        text = String::from(
            "# Конфиденциальность (Параметры, первая настройка).\n\
             # diagnostics=on - отправлять диагностические данные: оборудование (материнская плата,\n\
             # ОЗУ, процессор, видеокарта, их PCI ID), версия ОС, журналы ошибок и дампы сбоев.\n",
        );
    }
    let text = config::replace_key(&text, "diagnostics", if on { "on" } else { "off" });
    config::write(PRIVACY, &text).map_err(|err| format!("/etc/privacy.cfg не записан: {err:?}"))?;
    kprintln!("  signin      : diagnostics={}", if on { "on" } else { "off" });
    Ok(())
}

// ── Сведения установщика ─────────────────────────────────────────────────────

fn install_key(key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    config::text(INSTALL, 4096).lines().find_map(|line| line.trim().strip_prefix(prefix.as_str()).map(String::from)).filter(|value| !value.is_empty())
}

/// Редакция, выбранная в установщике (`edition=` в `/etc/install.cfg`).
#[must_use]
pub fn edition() -> Option<String> {
    install_key("edition")
}

/// Название редакции по-русски.
#[must_use]
pub fn edition_title(tag: &str) -> String {
    match tag {
        "standard" => String::from("Стандартная"),
        "minimal" => String::from("Минимальная"),
        "full" => String::from("Полная"),
        "developer" | "dev" => String::from("Для разработчиков"),
        "gaming" | "games" => String::from("Игровая"),
        other => other.to_string(),
    }
}

/// Компоненты, выбранные в установщике (`components=`).
#[must_use]
pub fn components() -> Option<String> {
    install_key("components")
}

/// Передал ли установщик раскладку (`keyboard=` в `/etc/system.cfg`).
#[must_use]
pub fn installer_set_region() -> bool {
    !system_key("keyboard").is_empty() && !system_key("timezone").is_empty()
}

// ── Первая настройка ─────────────────────────────────────────────────────────

/// Пройдена ли первая настройка.
#[must_use]
pub fn oobe_done() -> bool {
    config::text(OOBE, 256).lines().any(|line| line.trim() == "done=1")
}

/// Нужна ли первая настройка: система установлена (есть учётная запись или её
/// ещё предстоит создать), а настройку ещё не проходили.
#[must_use]
pub fn oobe_pending() -> bool {
    (account().is_some() || account_needed()) && !oobe_done()
}

/// Установлена ли система, в которой учётной записи ещё нет (06.12, Роман:
/// «аккаунт спрашивать в одном месте»): установщик больше не спрашивает имя и
/// пароль, он пишет только `/etc/install.cfg`, а запись заводит первая
/// настройка. Живая система (нет ни `install.cfg`, ни `passwd`) и система,
/// где запись уже есть, сюда не попадают.
#[must_use]
pub fn account_needed() -> bool {
    session_name().is_empty() && passwd_text().is_none() && !config::text(INSTALL, 256).trim().is_empty()
}

/// Имя компьютера по умолчанию, как у Windows: `DESKTOP-` и семь случайных
/// заглавных латинских букв или цифр (15 знаков — предел NetBIOS).
#[must_use]
pub fn generated_hostname() -> String {
    const ALPHABET: &[u8; 36] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let bytes = random_bytes::<7>();
    let mut name = String::from("DESKTOP-");
    for byte in bytes {
        name.push(char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]));
    }
    name
}

/// Завести учётную запись первой настройки: строка в `/etc/passwd` в формате
/// установщика (uid 1000, `fnv1a64-4096`), домашний каталог `/home/<имя>` с
/// владельцем 1000:1000 и `notes.txt`, `user=`/`home=` в `/etc/system.cfg`,
/// NT-хеш для RDP. Личность сеанса меняется на новую, но права процессов — нет:
/// настройка кончается перезагрузкой, и службы (`sshd`, `rdpd`) читают
/// `/etc/passwd` заново.
pub fn create_account(name: &str, password: &str) -> Result<(), String> {
    if !account_needed() {
        return Err(String::from("учётная запись уже есть или система не установлена"));
    }
    if !valid_user(name) || name == "root" {
        return Err(String::from("имя: строчные латинские буквы, цифры, «-» и «_», первая — буква, до 16 знаков"));
    }
    if password.is_empty() || password.chars().count() > PASSWORD_MAX {
        return Err(format!("пароль: от 1 до {PASSWORD_MAX} знаков"));
    }
    let salt = u64::from_le_bytes(random_bytes::<8>());
    let digest = super::session::derive(password, salt, PASSWORD_ROUNDS);
    let text = format!(
        "# FossAi accounts, written by the first-run setup (ui/oobe.rs)\n\
         # name:uid:gid:mode:home:algorithm:salt:digest\n\
         # The digest is NOT produced by a key derivation function; see\n\
         # crates/installer/src/account.rs for what it is and what it is not.\n\
         {name}:{FIRST_UID}:{FIRST_UID}:0750:/home/{name}:fnv1a64-{PASSWORD_ROUNDS}:{salt:016x}:{digest:016x}\n"
    );
    write_safely(PASSWD, &text, 0o640)?;
    super::session::rename(name);
    let home = format!("/home/{name}");
    make_home(name, FIRST_UID, 0o750)?;
    let mut system = config::text(SYSTEM, 4096);
    system = config::replace_key(&system, "user", name);
    system = config::replace_key(&system, "home", &home);
    config::write(SYSTEM, &system).map_err(|err| format!("/etc/system.cfg не записан: {err:?}"))?;
    store_nt_hash(name, Some(smb::ntlm::nt_hash(password)));
    kprintln!("  signin      : account '{name}' created (uid {FIRST_UID}, home {home})");
    Ok(())
}

/// Первый uid обычного пользователя — как в установщике.
pub(super) const FIRST_UID: u32 = 1000;

/// `/home/<имя>` (`mode`, `uid`:`uid`) и `notes.txt` (0600) — то, что раньше
/// делал установщик. Владелец ставится при создании: `/home` принадлежит root,
/// поэтому узлы создаются прямо у родителя, мимо проверки прав.
pub(super) fn make_home(name: &str, uid: u32, mode: u16) -> Result<(), String> {
    use crate::vfs::VfsError;
    use crate::vfs::perm::Access;
    let parent = match fs::resolve_as(Credentials::ROOT, "/home", Access::NONE) {
        Some(Ok(node)) => node,
        Some(Err(err)) => return Err(format!("/home недоступен: {err:?}")),
        None => return Err(String::from("файловой системы нет")),
    };
    let home = match parent.mkdir(name, mode, uid, uid) {
        Ok(node) => node,
        Err(VfsError::Exists) => return Ok(()),
        Err(err) => return Err(format!("/home/{name} не создан: {err:?}")),
    };
    let _ = home.chmod(mode);
    let notes = format!(
        "Hello, {name}.\n\
         This file belongs to you and to nobody else: mode 0600.\n\
         A program running as you can read it; one running as anyone else cannot.\n"
    );
    if let Ok(file) = home.create("notes.txt", 0o600, uid, uid) {
        let _ = file.chmod(0o600);
        let _ = file.write_at(0, notes.as_bytes());
    }
    let _ = fs::sync_root();
    Ok(())
}

/// Test bench (`ui oobe reset`): forget the first-run choices - the "done"
/// mark, the computer name and the privacy choice - so that the setup is
/// pending again. The account stays. A session of an ordinary user cannot
/// remove files in `/etc` from the shell, the kernel can.
pub fn reset_first_run() {
    for name in [OOBE, HOSTNAME, PRIVACY] {
        let _ = config::reset(name);
    }
    *HOST.lock() = None;
    // /etc lives on the state partition: its changes are on the disk only
    // after the flush (the bench ends the machine without a shutdown).
    let _ = fs::sync_all();
    kprintln!("  signin      : first-run choices reset (oobe.cfg, hostname, privacy.cfg)");
}

pub fn mark_oobe_done() -> Result<(), String> {
    let when = crate::time::now_local().map(|now| format!("{now}")).unwrap_or_default();
    config::write(OOBE, &format!("# First-run setup (ui/oobe.rs)\ndone=1\nwhen={when}\n")).map_err(|err| format!("/etc/oobe.cfg не записан: {err:?}"))
}
