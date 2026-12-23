// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Вызовы ядра: запуск программы, просьба столу открыть окно, тема значков.

use user_abi::{SYS_KERNEL_COMMAND, SYS_SPAWN, SYS_SYSINFO};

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

/// Запустить программу (строка команды): номер задачи.
pub fn spawn(line: &str) -> Result<i64, String> {
    // SAFETY: строка живёт до конца вызова.
    let id = unsafe { syscall(SYS_SPAWN, line.as_ptr() as usize, line.len(), user_abi::SPAWN_INHERIT) };
    match id {
        id if id >= 0 => Ok(id),
        user_abi::ERR_NOT_FOUND => Err(String::from("программы нет в этой системе")),
        user_abi::ERR_PERMISSION => Err(String::from("недостаточно прав")),
        code => Err(format!("не удалось запустить, код {code}")),
    }
}

/// Попросить стол открыть окно (`ui open …`). Занят - ещё раз, до секунды.
pub fn desktop(request: &str) -> Result<String, String> {
    let mut out = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    for _ in 0..50 {
        // SAFETY: строка и буфер свои, длины - их.
        let got = unsafe { syscall(SYS_KERNEL_COMMAND, request.as_ptr() as usize, request.len(), out.as_mut_ptr() as usize) };
        if got == user_abi::ERR_AGAIN {
            std::thread::sleep(std::time::Duration::from_millis(20));
            continue;
        }
        if got < 0 {
            return Err(format!("окно не открылось, код {got}"));
        }
        let answer = String::from_utf8_lossy(&out[..got as usize]).trim().to_string();
        if answer.is_empty() || answer.contains("FAILED") {
            return Err(String::from("окно не открылось"));
        }
        return Ok(answer);
    }
    Err(String::from("рабочий стол занят, попробуйте ещё раз"))
}

/// Номер темы значков стола и широкий ли экран.
pub fn icon_theme() -> (u8, bool) {
    let mut info = user_abi::SysInfo::default();
    // SAFETY: структура своя, выравнивание от типа.
    let got = unsafe { syscall(SYS_SYSINFO, core::ptr::from_mut(&mut info) as usize, 0, 0) };
    if got == 0 { (user_abi::sysinfo_icon_theme(info.flags), info.screen_w > 2000) } else { (0, false) }
}
