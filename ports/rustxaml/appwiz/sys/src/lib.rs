// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Вызовы `user_progs` (crates/user-progs/src/lib.rs), которыми пользуется
//! логика «Программ и компонентов», — для программы на std Rust
//! (`x86_64-unknown-freeos`). Те же номера вызовов и те же раскладки
//! (`user-abi`): логика `act.rs`, `fsops.rs`, `inv.rs`, `scan.rs` перенесена из
//! программы на `mini_ui` без правок.

pub use user_abi::{Dirent, ERR_AGAIN, ERR_PERMISSION, KIND_DIRECTORY, SEEK_END, Stat};
use user_abi::{
    FDCTL_SYNC, O_CREATE, O_TRUNC, O_WRITE, REG_REMOVE, SPAWN_INHERIT, SYS_CHMOD, SYS_CLOSE, SYS_FDCTL, SYS_GETPID,
    SYS_GETUID, SYS_KERNEL_COMMAND, SYS_MKDIR, SYS_OPEN, SYS_READ, SYS_READDIR, SYS_REGISTRY, SYS_REMOVE, SYS_RENAME,
    SYS_SEEK, SYS_SPAWN, SYS_STAT, SYS_STATX, SYS_TIME, SYS_TZINFO, SYS_UPTIME, SYS_WAIT, SYS_WRITE, WAIT_NOHANG,
};

/// Ловушка ядра: номер и три аргумента (как `syscall` в `user_progs`).
///
/// # Safety
/// Адреса среди аргументов должны быть верны для вызова `number`.
pub unsafe fn syscall(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
    let result: i64;
    // SAFETY: договор ловушки FossAi; адреса проверяет вызывающий.
    unsafe {
        #[cfg(target_arch = "x86_64")]
        core::arch::asm!("int 0x80", inlateout("rax") number as i64 => result,
            in("rdi") a0, in("rsi") a1, in("rdx") a2, options(nostack));
        #[cfg(target_arch = "aarch64")]
        core::arch::asm!("svc #0", in("x8") number, inlateout("x0") a0 as i64 => result,
            in("x1") a1, in("x2") a2, options(nostack));
    }
    result
}

/// Строка в журнал (стандартный вывод программы).
pub fn println(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

pub fn open(path: &str) -> i64 {
    // SAFETY: строка живёт до конца вызова.
    unsafe { syscall(SYS_OPEN, path.as_ptr() as usize, path.len(), 0) }
}

pub fn open_write(path: &str, create: bool, truncate: bool) -> i64 {
    let mut flags = O_WRITE;
    if create {
        flags |= O_CREATE;
    }
    if truncate {
        flags |= O_TRUNC;
    }
    // SAFETY: строка живёт до конца вызова.
    unsafe { syscall(SYS_OPEN, path.as_ptr() as usize, path.len(), flags) }
}

pub fn read(fd: i64, buffer: &mut [u8]) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: буфер наш, длина — его.
    unsafe { syscall(SYS_READ, fd as usize, buffer.as_mut_ptr() as usize, buffer.len()) }
}

pub fn write(fd: i64, data: &[u8]) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: данные живут до конца вызова.
    unsafe { syscall(SYS_WRITE, fd as usize, data.as_ptr() as usize, data.len()) }
}

pub fn close(fd: i64) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_CLOSE, fd as usize, 0, 0) }
}

pub fn readdir_raw(fd: i64, out: &mut Dirent) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: запись своя, размер — её.
    unsafe { syscall(SYS_READDIR, fd as usize, core::ptr::from_mut(out) as usize, size_of::<Dirent>()) }
}

pub fn readdir(fd: i64, out: &mut Dirent) -> bool {
    readdir_raw(fd, out) == 1
}

pub fn remove(path: &str) -> i64 {
    // SAFETY: строка живёт до конца вызова.
    unsafe { syscall(SYS_REMOVE, path.as_ptr() as usize, path.len(), 0) }
}

pub fn rename(old: &str, new: &str) -> i64 {
    const MAX_PATH: usize = 255;
    let mut buffer = [0u8; 2 * MAX_PATH];
    let total = old.len() + new.len();
    if old.is_empty() || new.is_empty() || total > buffer.len() {
        return user_abi::ERR_BAD_PATH;
    }
    buffer[..old.len()].copy_from_slice(old.as_bytes());
    buffer[old.len()..total].copy_from_slice(new.as_bytes());
    // SAFETY: буфер свой и живёт до конца вызова.
    unsafe { syscall(SYS_RENAME, buffer.as_ptr() as usize, old.len(), total) }
}

pub fn stat(path: &str, out: &mut Stat) -> i64 {
    // SAFETY: строка и структура живут до конца вызова.
    unsafe { syscall(SYS_STAT, path.as_ptr() as usize, path.len(), core::ptr::from_mut(out) as usize) }
}

pub fn mkdir(path: &str, mode: u32) -> i64 {
    // SAFETY: строка живёт до конца вызова.
    unsafe { syscall(SYS_MKDIR, path.as_ptr() as usize, path.len(), mode as usize) }
}

pub fn seek(fd: i64, offset: i64, whence: usize) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_SEEK, fd as usize, offset as usize, whence) }
}

pub fn chmod(path: &str, mode: u32) -> i64 {
    // SAFETY: строка живёт до конца вызова.
    unsafe { syscall(SYS_CHMOD, path.as_ptr() as usize, path.len(), mode as usize) }
}

pub fn mtime_of(path: &str) -> i64 {
    if path.is_empty() {
        return 0;
    }
    let mut info = user_abi::StatX::default();
    // SAFETY: строка и структура живут до конца вызова.
    let code = unsafe { syscall(SYS_STATX, path.as_ptr() as usize, path.len(), core::ptr::from_mut(&mut info) as usize) };
    if code < 0 { 0 } else { info.mtime }
}

pub fn kernel_command(line: &str, out: &mut [u8]) -> i64 {
    if out.len() < user_abi::KERNEL_COMMAND_OUT {
        return user_abi::ERR_BAD_ADDRESS;
    }
    // SAFETY: строка и буфер свои, длины — их.
    unsafe { syscall(SYS_KERNEL_COMMAND, line.as_ptr() as usize, line.len(), out.as_mut_ptr() as usize) }
}

fn registry_call(action: usize, input: &[u8]) -> Result<Vec<u8>, i64> {
    let mut buffer = vec![0u8; input.len().max(4096)];
    loop {
        buffer[..input.len()].copy_from_slice(input);
        // SAFETY: буфер свой, длина — его.
        let result = unsafe { syscall(SYS_REGISTRY, action | (input.len() << 32), buffer.as_mut_ptr() as usize, buffer.len()) };
        if result < 0 {
            return Err(result);
        }
        let total = result as usize;
        if total <= buffer.len() {
            buffer.truncate(total);
            return Ok(buffer);
        }
        if total > (4 << 20) {
            return Err(user_abi::ERR_NO_SPACE);
        }
        buffer.resize(total, 0);
    }
}

/// Кто работает из пакета (`user_progs::package_users`, 23.12).
pub fn package_users(name: &str) -> Vec<(u32, String)> {
    let mut buffer = vec![0u8; 8192];
    if name.is_empty() || name.len() > buffer.len() {
        return Vec::new();
    }
    buffer[..name.len()].copy_from_slice(name.as_bytes());
    // SAFETY: буфер свой, длина — его.
    let got = unsafe {
        syscall(user_abi::SYS_PROCINFO, user_abi::PROCINFO_PACKAGE_USERS | (name.len() << 8), buffer.as_mut_ptr() as usize, buffer.len())
    };
    let text = String::from_utf8_lossy(&buffer[..usize::try_from(got).unwrap_or(0)]).into_owned();
    text.lines().filter_map(|line| line.split_once('\t')).filter_map(|(task, path)| Some((task.parse().ok()?, path.to_string()))).collect()
}

pub fn reg_remove(scope: &str, key: &str) -> Result<(), i64> {
    registry_call(REG_REMOVE, format!("{scope}\t{key}").as_bytes()).map(|_| ())
}

pub fn pid() -> u64 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_GETPID, 0, 0, 0) }.max(0) as u64
}

pub fn uid() -> u32 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_GETUID, 0, 0, 0) }.max(0) as u32
}

pub fn uptime_ms() -> u64 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_UPTIME, 0, 0, 0) }.max(0) as u64
}

pub fn time_now() -> u64 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_TIME, 0, 0, 0) }.max(0) as u64
}

pub fn tz_offset_minutes() -> i32 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_TZINFO, 0, 0, 0) as i32 }
}

pub fn sleep_ms(ms: u64) {
    std::thread::sleep(std::time::Duration::from_millis(ms));
}

pub fn spawn(line: &str) -> i64 {
    // SAFETY: строка живёт до конца вызова.
    unsafe { syscall(SYS_SPAWN, line.as_ptr() as usize, line.len(), SPAWN_INHERIT) }
}

pub fn wait(task: i64) -> i64 {
    if task < 0 {
        return task;
    }
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_WAIT, task as usize, 0, 0) }
}

pub fn wait_now(task: i64) -> i64 {
    if task < 0 {
        return task;
    }
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_WAIT, task as usize, WAIT_NOHANG, 0) }
}

pub fn sync() -> bool {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_FDCTL, 0, FDCTL_SYNC, 1) == 0 }
}

pub mod filedlg {
    use super::{Dirent, KIND_DIRECTORY, Stat, close, open, readdir_raw, stat};

    /// Домашний каталог того, кто запустил программу (как `user_progs::filedlg::home_dir`).
    pub fn home_dir() -> String {
        let me = crate::uid();
        if me == 0 {
            return String::from("/root");
        }
        let fd = open("/home");
        if fd >= 0 {
            let mut entry = Dirent::default();
            while readdir_raw(fd, &mut entry) > 0 {
                let len = (entry.name_len as usize).min(entry.name.len());
                let Ok(name) = core::str::from_utf8(&entry.name[..len]) else { continue };
                if name.starts_with('.') || entry.kind != KIND_DIRECTORY {
                    continue;
                }
                let path = format!("/home/{name}");
                let mut info = Stat::default();
                if stat(&path, &mut info) >= 0 && info.uid == me {
                    close(fd);
                    return path;
                }
            }
            close(fd);
        }
        String::from("/home")
    }
}
