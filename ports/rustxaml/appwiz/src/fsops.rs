//! Файлы для «Программ и компонентов»: обход, размер, перенос в корзину
//! (переименованием на одном томе, копией и стиранием между томами), чтение
//! и запись текстов.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use user_progs::{Dirent, KIND_DIRECTORY, close, mkdir, open, open_write, read, readdir, remove, rename, stat, write};

const S_IFMT: u32 = 0o170_000;
const S_IFLNK: u32 = 0o120_000;
/// Глубина обхода: ссылка на предка внутри каталога иначе крутила бы обход.
const MAX_DEPTH: usize = 32;

/// Запись каталога.
pub struct Ent {
    pub name: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    pub mtime: u32,
}

pub fn entries(path: &str) -> Vec<Ent> {
    let fd = open(path);
    if fd < 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut entry = Dirent::default();
    while readdir(fd, &mut entry) {
        let len = (entry.name_len as usize).min(entry.name.len());
        let name = String::from_utf8_lossy(&entry.name[..len]).to_string();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let link = entry.mode & S_IFMT == S_IFLNK;
        out.push(Ent { name, dir: entry.kind == KIND_DIRECTORY && !link, link, size: entry.size, mtime: entry.mtime });
    }
    close(fd);
    out
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub fn parent(path: &str) -> &str {
    match path.trim_end_matches('/').rsplit_once('/') {
        Some(("", _)) => "/",
        Some((dir, _)) => dir,
        None => ".",
    }
}

pub fn base(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

pub fn info(path: &str) -> Option<user_abi::Stat> {
    let mut out = user_abi::Stat::default();
    (stat(path, &mut out) >= 0).then_some(out)
}

pub fn exists(path: &str) -> bool {
    info(path).is_some()
}

pub fn is_dir(path: &str) -> bool {
    info(path).is_some_and(|i| i.kind == KIND_DIRECTORY)
}

/// Байты и файлы под `path` (файл — он сам).
pub fn measure(path: &str) -> (u64, u64) {
    match info(path) {
        Some(i) if i.kind == KIND_DIRECTORY => measure_dir(path, 0),
        Some(i) => (i.size, 1),
        None => (0, 0),
    }
}

fn measure_dir(path: &str, depth: usize) -> (u64, u64) {
    let (mut bytes, mut files) = (0u64, 0u64);
    for e in entries(path) {
        if e.dir && depth < MAX_DEPTH {
            let (b, f) = measure_dir(&join(path, &e.name), depth + 1);
            bytes += b;
            files += f;
        } else {
            bytes += e.size;
            files += 1;
        }
    }
    (bytes, files)
}

/// Файлы под `path`, путями, до `limit` штук.
pub fn walk_files(path: &str, limit: usize, out: &mut Vec<String>) {
    walk(path, 0, limit, out);
}

fn walk(path: &str, depth: usize, limit: usize, out: &mut Vec<String>) {
    for e in entries(path) {
        if out.len() >= limit {
            return;
        }
        let child = join(path, &e.name);
        if e.dir && depth < MAX_DEPTH {
            walk(&child, depth + 1, limit, out);
        } else {
            out.push(child);
        }
    }
}

pub fn read_text(path: &str, limit: usize) -> Option<String> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut chunk = alloc::vec![0u8; 64 * 1024];
    loop {
        let got = read(fd, &mut chunk);
        if got <= 0 {
            break;
        }
        out.extend_from_slice(&chunk[..got as usize]);
        if out.len() >= limit {
            out.truncate(limit);
            break;
        }
    }
    close(fd);
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// Записать файл целиком (создать или заменить). `false` — не вышло.
pub fn write_bytes(path: &str, data: &[u8]) -> bool {
    let fd = open_write(path, true, true);
    if fd < 0 {
        return false;
    }
    let mut at = 0;
    while at < data.len() {
        let wrote = write(fd, &data[at..]);
        if wrote <= 0 {
            close(fd);
            return false;
        }
        at += wrote as usize;
    }
    close(fd);
    true
}

/// Дописать в конец файла (создать, если нет).
pub fn append_text(path: &str, text: &str) -> bool {
    let fd = open_write(path, true, false);
    if fd < 0 {
        return false;
    }
    user_progs::seek(fd, 0, user_progs::SEEK_END);
    let ok = write(fd, text.as_bytes()) == text.len() as i64;
    close(fd);
    ok
}

pub fn make_dirs(path: &str) {
    let mut built = String::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        built.push('/');
        built.push_str(part);
        if !exists(&built) {
            mkdir(&built, 0o755);
        }
    }
}

/// Скопировать дерево `src` в `dst` (каталог создаётся), кроме путей `skip`.
fn copy_tree(src: &str, dst: &str, skip: &[String], depth: usize) -> Result<(), i64> {
    let Some(i) = info(src) else { return Err(user_abi::ERR_NOT_FOUND) };
    if i.kind != KIND_DIRECTORY {
        return copy_file(src, dst, (i.mode & 0o777) as u16);
    }
    if depth > MAX_DEPTH {
        return Err(user_abi::ERR_LIMIT);
    }
    let code = mkdir(dst, 0o755);
    if code < 0 && !is_dir(dst) {
        return Err(code);
    }
    for e in entries(src) {
        let child = join(src, &e.name);
        if skip.iter().any(|s| *s == child) || e.link {
            continue;
        }
        copy_tree(&child, &join(dst, &e.name), skip, depth + 1)?;
    }
    Ok(())
}

fn copy_file(src: &str, dst: &str, mode: u16) -> Result<(), i64> {
    let from = open(src);
    if from < 0 {
        return Err(from);
    }
    let to = open_write(dst, true, true);
    if to < 0 {
        close(from);
        return Err(to);
    }
    let mut chunk = alloc::vec![0u8; 128 * 1024];
    let mut result = Ok(());
    loop {
        let got = read(from, &mut chunk);
        if got < 0 {
            result = Err(got);
            break;
        }
        if got == 0 {
            break;
        }
        if write(to, &chunk[..got as usize]) != got {
            result = Err(user_abi::ERR_NO_SPACE);
            break;
        }
    }
    close(from);
    close(to);
    user_progs::chmod(dst, u32::from(mode.max(0o600)));
    result
}

/// Стереть `path` целиком, кроме путей `skip` (их родители остаются).
/// Ответ — освобождено байт и сколько не удалось.
pub fn erase(path: &str, skip: &[String]) -> (u64, u64) {
    erase_at(path, skip, 0)
}

fn erase_at(path: &str, skip: &[String], depth: usize) -> (u64, u64) {
    if skip.iter().any(|s| s == path) {
        return (0, 0);
    }
    let Some(i) = info(path) else { return (0, 0) };
    if i.kind != KIND_DIRECTORY {
        return if remove(path) >= 0 { (i.size, 0) } else { (0, 1) };
    }
    let (mut freed, mut left) = (0u64, 0u64);
    if depth <= MAX_DEPTH {
        for e in entries(path) {
            let child = join(path, &e.name);
            if e.link {
                if remove(&child) < 0 {
                    left += 1;
                }
                continue;
            }
            let (f, l) = erase_at(&child, skip, depth + 1);
            freed += f;
            left += l;
        }
    }
    let kept = skip.iter().any(|s| s.starts_with(path) && s.as_bytes().get(path.len()) == Some(&b'/'));
    if !kept && remove(path) < 0 {
        left += 1;
    }
    (freed, left)
}

/// Права, с которыми всё перенесённое в корзину root'ом может стереть человек.
pub fn open_up(path: &str, depth: usize) {
    let Some(i) = info(path) else { return };
    if i.kind == KIND_DIRECTORY {
        user_progs::chmod(path, 0o777);
        if depth < MAX_DEPTH {
            for e in entries(path) {
                if !e.link {
                    open_up(&join(path, &e.name), depth + 1);
                }
            }
        }
    } else {
        user_progs::chmod(path, 0o666);
    }
}

/// Путь в процентной записи `.trashinfo` (freedesktop, как у «Файлов»).
fn percent_encode(path: &str) -> String {
    let mut out = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Свободное имя в корзине для `base`.
fn free_name(trash: &str, base: &str) -> Option<String> {
    let (files, info_dir) = (join(trash, "files"), join(trash, "info"));
    let (stem, ext) = match base.rfind('.') {
        Some(at) if at > 0 => (&base[..at], &base[at..]),
        _ => (base, ""),
    };
    (1..=1000u32)
        .map(|n| if n == 1 { base.to_string() } else { format!("{stem} ({n}){ext}") })
        .find(|name| !exists(&join(&files, name)) && !exists(&format!("{info_dir}/{name}.trashinfo")))
}

fn trash_info(trash: &str, name: &str, origin: &str) -> String {
    let path = format!("{}/{name}.trashinfo", join(trash, "info"));
    let mut text = format!("[Trash Info]\nPath={}\n", percent_encode(origin));
    let now = user_progs::time_now();
    if now > 0 {
        let t = calendar::DateTime::from_unix(now as i64 + i64::from(user_progs::tz_offset_minutes()) * 60);
        text.push_str(&format!("DeletionDate={:04}-{:02}-{:02}T{:02}:{:02}:{:02}\n", t.year, t.month, t.day, t.hour, t.minute, t.second));
    }
    write_bytes(&path, text.as_bytes());
    path
}

/// Перенести `path` в корзину `trash` (кроме вложенных `skip`: они остаются
/// на месте). Ответ — имя в корзине и освобождённые байты.
pub fn to_trash(path: &str, trash: &str, skip: &[String], opened: bool) -> Result<(String, u64), String> {
    let files = join(trash, "files");
    make_dirs(&files);
    make_dirs(&join(trash, "info"));
    let (bytes, _) = measure(path);
    let name = free_name(trash, base(path)).ok_or_else(|| String::from("в корзине нет свободного имени"))?;
    let info_path = trash_info(trash, &name, path);
    let target = join(&files, &name);
    // Тот же том и ничего не оставлять — одно переименование.
    if skip.is_empty() && rename(path, &target) >= 0 {
        if opened {
            open_up(&target, 0);
            user_progs::chmod(&info_path, 0o666);
        }
        return Ok((name, bytes));
    }
    // Другой том (`/opt`, `/var`, `/etc` - свои точки монтирования): копия и
    // стирание.
    if let Err(code) = copy_tree(path, &target, skip, 0) {
        let _ = erase(&target, &[]);
        remove(&info_path);
        return Err(format!("копия в корзину не удалась (код {code})"));
    }
    let (_, left) = erase(path, skip);
    if opened {
        open_up(&target, 0);
        user_progs::chmod(&info_path, 0o666);
    }
    if left > 0 {
        return Err(format!("в корзине копия, но {left} объект(ов) на месте не удалились"));
    }
    let kept: u64 = skip.iter().map(|s| measure(s).0).sum();
    Ok((name, bytes.saturating_sub(kept)))
}

/// Положить в корзину новый файл (резервную копию реестра) под видом файла
/// `origin` — «Восстановить» вернёт его туда.
pub fn trash_file(trash: &str, origin: &str, data: &[u8]) -> Option<String> {
    let files = join(trash, "files");
    make_dirs(&files);
    make_dirs(&join(trash, "info"));
    let name = free_name(trash, base(origin))?;
    if !write_bytes(&join(&files, &name), data) {
        return None;
    }
    trash_info(trash, &name, origin);
    Some(name)
}

/// Можно ли менять `path` без прав администратора: свой файл в каталоге,
/// куда можно писать.
pub fn mine(path: &str) -> bool {
    let me = user_progs::uid();
    if me == 0 {
        return true;
    }
    let writable = |i: &user_abi::Stat| (i.uid == me && i.mode & 0o200 != 0) || i.mode & 0o002 != 0;
    let Some(dir) = info(parent(path)) else { return false };
    if !writable(&dir) {
        return false;
    }
    match info(path) {
        Some(i) if i.kind == KIND_DIRECTORY => i.uid == me || i.mode & 0o002 != 0,
        Some(_) => true,
        None => true,
    }
}

/// Найти в каталоге `dir` запись `name` без учёта регистра (NTFS префикса).
pub fn child_nocase(dir: &str, name: &str) -> Option<String> {
    let exact = join(dir, name);
    if exists(&exact) {
        return Some(exact);
    }
    let lower = name.to_lowercase();
    entries(dir).into_iter().find(|e| e.name.to_lowercase() == lower).map(|e| join(dir, &e.name))
}

/// Путь по частям без учёта регистра.
pub fn walk_nocase(base: &str, rel: &str) -> Option<String> {
    let mut at = String::from(base);
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        at = child_nocase(&at, part)?;
    }
    Some(at)
}
