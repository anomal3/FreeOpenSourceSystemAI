// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Вызовы ядра, которых нет в std: хранилище настроек (`SYS_REGISTRY`),
//! команда ядра (`elevate` — окно UAC), владелец процесса. Файлы — через std.

use user_abi::{REG_REMOVE, REG_SET, SYS_CHMOD, SYS_GETPID, SYS_GETUID, SYS_KERNEL_COMMAND, SYS_REGISTRY, SYS_SPAWN};

/// Проверки окна на хосте (`cargo test`): ядра нет - любой вызов отказывает.
#[cfg(not(target_os = "freeos"))]
unsafe fn syscall(_number: usize, _a0: usize, _a1: usize, _a2: usize) -> i64 {
    user_abi::ERR_UNSUPPORTED
}

/// Ловушка ядра: номер и три аргумента.
///
/// # Safety
/// Адреса среди аргументов должны быть верны для вызова `number`.
#[cfg(target_os = "freeos")]
unsafe fn syscall(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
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

/// Записать `key` в области `scope` (`user`/`system`).
pub fn reg_set(scope: &str, key: &str, value: &str) -> Result<(), i64> {
    registry_call(REG_SET, format!("{scope}\t{key}\t{value}").as_bytes()).map(|_| ())
}

/// Убрать `key` из области `scope`.
pub fn reg_remove(scope: &str, key: &str) -> Result<(), i64> {
    registry_call(REG_REMOVE, format!("{scope}\t{key}").as_bytes()).map(|_| ())
}

/// Команда ядра (`elevate …`); ответ — текст или код ошибки.
pub fn kernel_command(line: &str) -> Result<String, i64> {
    let mut out = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    // SAFETY: строка и буфер свои, длины — их.
    let got = unsafe { syscall(SYS_KERNEL_COMMAND, line.as_ptr() as usize, line.len(), out.as_mut_ptr() as usize) };
    if got < 0 {
        return Err(got);
    }
    Ok(String::from_utf8_lossy(&out[..got as usize]).into_owned())
}

/// Запустить программу (строка команды); ответ — номер задачи.
pub fn spawn(line: &str) -> i64 {
    // SAFETY: строка живёт до конца вызова.
    unsafe { syscall(SYS_SPAWN, line.as_ptr() as usize, line.len(), user_abi::SPAWN_INHERIT) }
}

/// Права файла (ответ помощника читает и убирает запустивший его человек).
pub fn chmod(path: &str, mode: u32) {
    // SAFETY: строка живёт до конца вызова.
    unsafe { syscall(SYS_CHMOD, path.as_ptr() as usize, path.len(), mode as usize) };
}

pub fn uid() -> u32 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_GETUID, 0, 0, 0) }.max(0) as u32
}

pub fn pid() -> u64 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_GETPID, 0, 0, 0) }.max(0) as u64
}

/// Сообщение об ошибке ядра словами.
pub fn error_text(code: i64) -> String {
    match code {
        user_abi::ERR_PERMISSION => String::from("нет прав"),
        user_abi::ERR_BAD_PATH => String::from("ключ не подходит хранилищу"),
        user_abi::ERR_NOT_FOUND => String::from("не найдено"),
        user_abi::ERR_NO_SPACE => String::from("нет места"),
        _ => format!("код {code}"),
    }
}
