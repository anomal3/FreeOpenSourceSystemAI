//! Символьные ссылки родных программ (22.12, `SYS_SYMLINK`).
//!
//! Своих ссылок у файловых систем нет: ссылки программ Linux с фазы 71i живут
//! в таблице ядра по абсолютному пути Linux (`linux::links`, на диске
//! `/etc/linux-links`). Родные программы ходят в ту же таблицу: `ln -s`
//! родных утилит (`/bin/coreutils`), запущенный из bash, кладёт ссылку, которую
//! читает `readlink` Debian, и наоборот.
//!
//! Путь Linux (ключ таблицы) — тот, что назвала программа: у программы с
//! видом Linux (`Program::linux_view`) он и есть путь Linux, у остальных —
//! системный путь глазами Linux (`/opt/debian/X` — `/X`, `/var/tmp` — `/tmp`).
//!
//! По ссылкам ходит только программа, которая о них знает
//! (`Program::native_links`, ставит её libc при старте): программы на
//! `user_progs` («Файлы», `mc`) обходят деревья по `stat` и, увидев каталог
//! за ссылкой `dosdevices/z:` → `/`, ушли бы стирать корень.

use alloc::string::String;

use user_abi::{
    ERR_BAD_ADDRESS, ERR_BAD_PATH, ERR_EXISTS, ERR_IO, ERR_NO_PROGRAM, ERR_NOT_FOUND, ERR_PERMISSION, ERR_UNSUPPORTED,
    LinkRequest, SYMLINK_CREATE, SYMLINK_FOLLOW, SYMLINK_READ,
};

#[cfg(target_arch = "x86_64")]
use crate::linux::{links, normalize};

/// Слоя Linux (и его таблицы ссылок) на aarch64 нет: ссылок нет вовсе.
#[cfg(not(target_arch = "x86_64"))]
mod links {
    use alloc::string::String;
    use alloc::vec::Vec;

    pub fn follow(key: &str) -> String {
        String::from(key)
    }
    pub fn target(_: &str) -> Option<String> {
        None
    }
    pub fn children(_: &str) -> Vec<(String, u64)> {
        Vec::new()
    }
    pub fn remove(_: &str) -> bool {
        false
    }
    pub fn forget_under(_: &str) {}
    pub fn rename(_: &str, _: &str) -> bool {
        false
    }
    pub fn rename_under(_: &str, _: &str) {}
    pub fn refused_on(_: &str) -> bool {
        true
    }
    pub fn add(_: String, _: String) -> bool {
        false
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn normalize(path: &str) -> String {
    String::from(path)
}
use crate::mm::PageFlags;
use crate::vfs::perm::Access;
use crate::vfs::{NodeKind, VfsError};

use super::space;

/// Самый длинный путь вызова — тот же, что у остальных (`syscall::MAX_PATH`).
const MAX_PATH: usize = 255;
/// Самый длинный текст ссылки (`PATH_MAX` Linux без нуля).
const MAX_TEXT: usize = 4095;

/// Путь вызова программы, пропущенный через ссылки.
pub struct Seen {
    /// Системный путь — тот, что уходит в файловую систему.
    pub system: String,
    /// Путь Linux после ссылок (последнее имя — по запросу): ключ таблицы для
    /// `remove`/`rename` и каталог для перечисления ссылок.
    pub key: String,
}

/// Путь Linux (ключ таблицы) абсолютного пути `path` родной программы.
fn key_of(path: &str, linux_view: bool) -> String {
    let path = normalize(path);
    if linux_view {
        return path;
    }
    let shown = crate::linux_path::shown(&path);
    match shown.strip_prefix("/var/tmp") {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => alloc::format!("/tmp{rest}"),
        _ => String::from(shown),
    }
}

/// Пройти ссылки пути `key`; последнее имя — только если `follow_last`
/// (`remove`, `rename`, `mkdir`, сама ссылка — нет, как у Linux).
fn follow(key: &str, follow_last: bool) -> String {
    if follow_last {
        return links::follow(key);
    }
    match key.rsplit_once('/') {
        Some((parent, name)) if !name.is_empty() => {
            let parent = links::follow(if parent.is_empty() { "/" } else { parent });
            let mut out = parent;
            if !out.ends_with('/') {
                out.push('/');
            }
            out.push_str(name);
            out
        }
        _ => String::from(key),
    }
}

/// Путь `path` (абсолютный) так, как его видит программа: ключ после ссылок и
/// системный путь. Ссылок на пути нет — у программы без вида Linux системный
/// путь тот же, что она назвала.
fn see(path: &str, follow_last: bool, linux_view: bool) -> Seen {
    let key = key_of(path, linux_view);
    let followed = follow(&key, follow_last);
    let system = if followed != key || linux_view {
        crate::linux_path::resolve(&followed, super::credentials())
    } else {
        String::from(path)
    };
    Seen { system, key: followed }
}

/// Путь вызова с путём (`syscall::copy_fs_path`) для программы, понимающей
/// ссылки; `None` — программа о ссылках не знает или путь не абсолютный.
pub fn through(path: &str, follow_last: bool) -> Option<Seen> {
    if !path.starts_with('/') {
        return None;
    }
    let (on, view) = super::with_current(|program| (program.native_links, program.linux_view))?;
    on.then(|| see(path, follow_last, view))
}

/// Дописать к только что открытому каталогу `fd` (путь Linux `key`) его ссылки.
pub fn list_into(fd: usize, key: &str) {
    let names = links::children(key);
    if !names.is_empty() {
        super::with_current(|program| program.files.add_links(fd, names));
    }
}

/// Ссылка `key` убрана из таблицы (`SYS_REMOVE` по ссылке).
pub fn remove(key: &str) -> bool {
    links::remove(key)
}

/// Каталог `key` стёрт: ссылки внутри уходят с ним.
pub fn forget_under(key: &str) {
    links::forget_under(key);
}

/// Есть ли ссылка `key`.
pub fn is_link(key: &str) -> bool {
    links::target(key).is_some()
}

/// `SYS_RENAME` программы, понимающей ссылки: ссылка переносится в таблице
/// (`Some`), иначе `None` — переименовать на диске и потом [`renamed`].
pub fn rename(old: &Seen, new: &Seen) -> Option<i64> {
    if !is_link(&old.key) {
        // Файл встаёт на место ссылки — ссылка уходит.
        links::remove(&new.key);
        return None;
    }
    let cred = super::credentials();
    // Linux заменяет цель: файл — снимается, каталог — отказ.
    match crate::fs::resolve_as(cred, &new.system, Access::NONE) {
        Some(Ok(node)) if node.metadata().kind == NodeKind::Directory => return Some(ERR_EXISTS),
        Some(Ok(_)) => {
            if let Some(Err(err)) = crate::fs::remove_as(cred, &new.system) {
                return Some(vfs_code(err));
            }
        }
        _ => {}
    }
    links::rename(&old.key, &new.key);
    Some(0)
}

/// Каталог переименован: его ссылки едут с ним.
pub fn renamed(old: &Seen, new: &Seen) {
    links::rename_under(&old.key, &new.key);
}

fn vfs_code(err: VfsError) -> i64 {
    match err {
        VfsError::NotFound => ERR_NOT_FOUND,
        VfsError::PermissionDenied | VfsError::ReadOnly => ERR_PERMISSION,
        VfsError::Exists => ERR_EXISTS,
        VfsError::WrongKind => ERR_NOT_FOUND,
        VfsError::Unsupported => ERR_UNSUPPORTED,
        _ => ERR_IO,
    }
}

/// Скопировать строку `ptr`/`len` из памяти программы.
fn user_text(ptr: u64, len: u64, limit: usize) -> Result<String, i64> {
    let (ptr, len) = (ptr as usize, len as usize);
    if len == 0 || len > limit {
        return Err(ERR_BAD_PATH);
    }
    if !space::user_can(ptr, len, PageFlags::READ) {
        return Err(ERR_BAD_ADDRESS);
    }
    // SAFETY: диапазон проверен по таблицам программы и доступен ей на чтение.
    let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
    core::str::from_utf8(bytes).map(String::from).map_err(|_| ERR_BAD_PATH)
}

/// `SYS_SYMLINK(действие, a1, a2)`.
pub fn call(op: usize, a1: usize, _a2: usize) -> i64 {
    match op {
        SYMLINK_FOLLOW => super::with_current(|program| program.native_links = a1 != 0).map_or(ERR_NO_PROGRAM, |()| 0),
        SYMLINK_CREATE | SYMLINK_READ => {
            let size = core::mem::size_of::<LinkRequest>();
            if !space::user_can(a1, size, PageFlags::READ) {
                return ERR_BAD_ADDRESS;
            }
            // SAFETY: проверено строкой выше; запрос может быть невыровнен.
            let request = unsafe { core::ptr::read_unaligned(a1 as *const LinkRequest) };
            let path = match user_text(request.path, request.path_len, MAX_PATH) {
                Ok(path) if path.starts_with('/') => path,
                Ok(_) => return ERR_BAD_PATH,
                Err(err) => return err,
            };
            let view = super::with_current(|program| program.linux_view).unwrap_or(false);
            let seen = see(&path, false, view);
            if op == SYMLINK_READ {
                read(&seen.key, request.text as usize, request.text_len as usize)
            } else {
                match user_text(request.text, request.text_len, MAX_TEXT) {
                    Ok(text) => create(&seen, text),
                    Err(err) => err,
                }
            }
        }
        _ => ERR_UNSUPPORTED,
    }
}

/// [`SYMLINK_READ`]: текст ссылки в буфер программы.
fn read(key: &str, buf: usize, size: usize) -> i64 {
    let Some(text) = links::target(key) else { return ERR_UNSUPPORTED };
    let len = text.len().min(size);
    if !space::copy_to_user(buf, &text.as_bytes()[..len]) {
        return ERR_BAD_ADDRESS;
    }
    len as i64
}

/// [`SYMLINK_CREATE`]: имя свободно, каталог есть и в него можно писать.
fn create(seen: &Seen, text: String) -> i64 {
    if is_link(&seen.key) {
        return ERR_EXISTS;
    }
    let cred = super::credentials();
    if matches!(crate::fs::resolve_as(cred, &seen.system, Access::NONE), Some(Ok(_))) {
        return ERR_EXISTS;
    }
    let parent = match seen.system.rsplit_once('/') {
        Some(("", _)) | None => "/",
        Some((parent, _)) => parent,
    };
    match crate::fs::resolve_as(cred, parent, Access::WRITE) {
        Some(Ok(node)) if node.metadata().kind == NodeKind::Directory => {}
        Some(Ok(_)) => return ERR_NOT_FOUND,
        Some(Err(err)) => return vfs_code(err),
        None => return ERR_NOT_FOUND,
    }
    if links::refused_on(&seen.system) {
        return ERR_UNSUPPORTED;
    }
    if links::add(seen.key.clone(), text) { 0 } else { ERR_EXISTS }
}
