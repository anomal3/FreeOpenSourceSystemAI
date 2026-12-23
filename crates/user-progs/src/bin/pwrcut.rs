//! `pwrcut` (18.12) - обрыв питания посреди фиксации btrfs.
//!
//! CI 50325562008: после того как стенд выключил зависшую машину, на следующей
//! загрузке `/opt/proton/lib/wine/x86_64-unix/wine` не запускался (ENOEXEC).
//! Copy-on-write том после обрыва обязан показывать либо старое дерево, либо
//! новое; файл, которого никто не писал, - байт в байт тот же. Программа даёт
//! стенду проверить это на настоящем диске (сценарий `btrfs-powercut`):
//!
//! - `pwrcut keep <путь> <МиБ>` - файл поколения 0 и `sync`; потом его никто не
//!   трогает (как `wine`).
//! - `pwrcut churn <путь> <МиБ>` - без конца: поколение N в `<путь>.new`,
//!   `sync`, `rename` поверх `<путь>`, `sync`, строка `pwrcut: round N`. Почти
//!   всё время машина внутри фиксации - туда и приходится сброс стенда.
//! - `pwrcut check <путь> <МиБ> [поколение]` - файл целиком одного поколения
//!   (заданного или любого): `pwrcut: <путь> is generation N, M MiB intact`.
//!
//! - `pwrcut tree <каталог> <штук>` (23.12) - много мелких файлов разной длины
//!   в подкаталогах; `pwrcut sum <каталог> <файл>` - SHA-256 всего дерева (путь,
//!   размер, права, владелец, время и содержимое каждого файла) в `<файл>`;
//!   `pwrcut same <каталог> <файл>` - то же посчитать заново и сверить.
//!
//! Первые 8 байт файла - номер поколения, дальше узор, зависящий от смещения и
//! поколения: смесь двух поколений, чужие данные или нули проверка находит.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use user_abi::{Dirent, KIND_DIRECTORY};
use user_progs::{Args, Line, close, exit, mkdir, open, open_write, read_at, readdir, remove, rename, sync, write};

const MIB: u64 = 1024 * 1024;
const CHUNK: usize = 64 * 1024;

fn byte_at(offset: u64, generation: u64) -> u8 {
    if offset < 8 {
        return generation.to_le_bytes()[offset as usize];
    }
    ((offset.wrapping_mul(0x9E37_79B1) >> 24) as u8) ^ ((offset >> 20) as u8) ^ (generation as u8).wrapping_mul(29)
}

fn fail(what: &str, path: &str, value: i64) -> ! {
    Line::to_log().str("pwrcut: FAILED ").str(what).str(" ").str(path).str(" (").signed(value).str(")").end();
    exit(1)
}

fn number(text: Option<&str>) -> Option<u64> {
    text?.parse().ok()
}

fn write_generation(path: &str, mib: u64, generation: u64) {
    let fd = open_write(path, true, true);
    if fd < 0 {
        fail("open for write", path, fd);
    }
    let mut buffer = [0u8; CHUNK];
    let mut at = 0u64;
    while at < mib * MIB {
        for (index, byte) in buffer.iter_mut().enumerate() {
            *byte = byte_at(at + index as u64, generation);
        }
        let wrote = write(fd, &buffer);
        if wrote != CHUNK as i64 {
            fail("write", path, wrote);
        }
        at += CHUNK as u64;
    }
    close(fd);
}

/// `count` файлов по 1..6000 байт в `<dir>/sNN`, у каждого седьмого свои права.
fn make_tree(dir: &str, count: u64) -> ! {
    let _ = mkdir(dir, 0o755);
    let mut data = Vec::new();
    for index in 0..count {
        let sub = format!("{dir}/s{}", index / 256);
        if index % 256 == 0 {
            let _ = mkdir(&sub, 0o711);
        }
        let path = format!("{sub}/f{index}");
        let fd = open_write(&path, true, true);
        if fd < 0 {
            fail("create", &path, fd);
        }
        data.clear();
        data.extend((0..1 + index * 37 % 6000).map(|at| byte_at(at + 8, index)));
        let wrote = write(fd, &data);
        if wrote != data.len() as i64 {
            fail("write", &path, wrote);
        }
        close(fd);
        if index % 7 == 0 {
            let _ = user_progs::chmod(&path, 0o640);
        }
    }
    if !sync() {
        fail("sync", dir, 0);
    }
    Line::to_log().str("pwrcut: tree ").str(dir).str(", ").num(count).str(" files").end();
    exit(0)
}

/// Дерево по порядку имён: `(файлов, байт, сумма)`.
fn sum_tree(root: &str) -> (u64, u64, String) {
    let mut hasher = fpk::Hasher::new();
    let (mut files, mut bytes) = (0u64, 0u64);
    let mut stack = Vec::from([String::from(root)]);
    let mut buffer = alloc::vec![0u8; CHUNK];
    while let Some(dir) = stack.pop() {
        let fd = open(&dir);
        if fd < 0 {
            fail("open directory", &dir, fd);
        }
        let mut entries = Vec::new();
        let mut entry = Dirent::default();
        while readdir(fd, &mut entry) {
            let name = String::from_utf8_lossy(&entry.name[..entry.name_len as usize]).into_owned();
            if name != "." && name != ".." {
                entries.push((name, entry.kind, entry.mode, entry.uid, entry.gid, entry.size, entry.mtime));
            }
        }
        close(fd);
        entries.sort();
        for (name, kind, mode, uid, gid, size, mtime) in entries {
            let path = format!("{dir}/{name}");
            if kind == KIND_DIRECTORY {
                hasher.update(format!("d {path} {mode:o} {uid} {gid}\n").as_bytes());
                stack.push(path);
                continue;
            }
            hasher.update(format!("f {path} {mode:o} {uid} {gid} {size} {mtime}\n").as_bytes());
            let fd = open(&path);
            if fd < 0 {
                fail("open", &path, fd);
            }
            let mut at = 0u64;
            loop {
                let got = read_at(fd, at, &mut buffer);
                if got < 0 {
                    fail("read", &path, got);
                }
                if got == 0 {
                    break;
                }
                hasher.update(&buffer[..got as usize]);
                at += got as u64;
            }
            close(fd);
            files += 1;
            bytes += at;
        }
    }
    (files, bytes, hasher.finish().iter().map(|byte| format!("{byte:02x}")).collect())
}

fn sum(root: &str, file: &str, compare: bool) -> ! {
    let (files, bytes, digest) = sum_tree(root);
    let line = format!("{files} files, {bytes} bytes, sha256 {digest}");
    if compare {
        let fd = open(file);
        let mut known = [0u8; 256];
        let got = if fd < 0 { fd } else { read_at(fd, 0, &mut known) };
        if got <= 0 || &known[..got as usize] != line.as_bytes() {
            Line::to_log().str("pwrcut: FAILED the tree differs: ").str(&line).end();
            exit(1)
        }
        Line::to_log().str("pwrcut: same tree: ").str(&line).end();
        exit(0)
    }
    let fd = open_write(file, true, true);
    if fd < 0 || write(fd, line.as_bytes()) != line.len() as i64 {
        fail("write", file, fd);
    }
    close(fd);
    sync();
    Line::to_log().str("pwrcut: sum of ").str(root).str(": ").str(&line).end();
    exit(0)
}

fn check(path: &str, mib: u64, want: Option<u64>) -> ! {
    let mut fd = open(path);
    let mut spare = [0u8; 256];
    if fd < 0 && path.len() + 4 <= spare.len() {
        // Cut between `remove` and `rename` of `churn`: `.new` was written and
        // synced before the old file went.
        spare[..path.len()].copy_from_slice(path.as_bytes());
        spare[path.len()..path.len() + 4].copy_from_slice(b".new");
        let new = core::str::from_utf8(&spare[..path.len() + 4]).unwrap_or(path);
        fd = open(new);
        if fd >= 0 {
            Line::to_log().str("pwrcut: ").str(path).str(" is missing, checking ").str(new).end();
        }
    }
    if fd < 0 {
        fail("open for read", path, fd);
    }
    let mut buffer = [0u8; CHUNK];
    let mut at = 0u64;
    let mut generation = None;
    loop {
        let got = read_at(fd, at, &mut buffer);
        if got < 0 {
            fail("read", path, got);
        }
        if got == 0 {
            break;
        }
        let got = got as usize;
        if generation.is_none() {
            if got < 8 {
                fail("short header", path, got as i64);
            }
            let mut head = [0u8; 8];
            head.copy_from_slice(&buffer[..8]);
            generation = Some(u64::from_le_bytes(head));
        }
        let generation = generation.unwrap_or(0);
        for (index, byte) in buffer[..got].iter().enumerate() {
            let offset = at + index as u64;
            if *byte != byte_at(offset, generation) {
                Line::to_log()
                    .str("pwrcut: FAILED ")
                    .str(path)
                    .str(" generation ")
                    .num(generation)
                    .str(": byte at ")
                    .num(offset)
                    .str(" is ")
                    .num(u64::from(*byte))
                    .str(", expected ")
                    .num(u64::from(byte_at(offset, generation)))
                    .end();
                exit(1);
            }
        }
        at += got as u64;
    }
    close(fd);
    let generation = generation.unwrap_or(0);
    if at != mib * MIB {
        fail("size", path, at as i64);
    }
    if want.is_some_and(|want| want != generation) {
        fail("generation", path, generation as i64);
    }
    Line::to_log()
        .str("pwrcut: ")
        .str(path)
        .str(" is generation ")
        .num(generation)
        .str(", ")
        .num(mib)
        .str(" MiB intact")
        .end();
    exit(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: значения пришли от ядра в том виде, в каком их описывает модуль.
    let args = unsafe { Args::new(argc, argv) };
    if let (Some(mode @ ("sum" | "same")), Some(root), Some(file)) = (args.get(1), args.get(2), args.get(3)) {
        sum(root, file, mode == "same");
    }
    let (Some(mode), Some(path), Some(mib)) = (args.get(1), args.get(2), number(args.get(3))) else {
        Line::to_log().str("pwrcut: usage: pwrcut keep|churn|check <path> <MiB> [generation] | tree <dir> <count> | sum|same <dir> <file>").end();
        exit(2)
    };
    match mode {
        "keep" => {
            write_generation(path, mib, 0);
            if !sync() {
                fail("sync", path, 0);
            }
            Line::to_log().str("pwrcut: kept ").str(path).str(", ").num(mib).str(" MiB").end();
            exit(0)
        }
        "churn" => {
            let mut new = [0u8; 256];
            let suffix = b".new";
            if path.len() + suffix.len() > new.len() {
                fail("path too long", path, 0);
            }
            new[..path.len()].copy_from_slice(path.as_bytes());
            new[path.len()..path.len() + suffix.len()].copy_from_slice(suffix);
            let new = core::str::from_utf8(&new[..path.len() + suffix.len()]).unwrap_or(path);
            let mut generation = 1u64;
            loop {
                let _ = remove(new);
                write_generation(new, mib, generation);
                sync();
                // The native rename does not replace (ERR_EXISTS): remove, then
                // rename - one commit as a rule; a cut between them leaves the whole
                // `.new`, and `check` takes it.
                let _ = remove(path);
                let moved = rename(new, path);
                if moved < 0 {
                    fail("rename", new, moved);
                }
                sync();
                Line::to_log().str("pwrcut: round ").num(generation).end();
                generation += 1;
            }
        }
        "tree" => make_tree(path, mib),
        "check" => check(path, mib, number(args.get(4))),
        _ => {
            Line::to_log().str("pwrcut: unknown mode ").str(mode).end();
            exit(2)
        }
    }
}
