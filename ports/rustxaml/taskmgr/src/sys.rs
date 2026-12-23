// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Вызовы ядра, которыми живёт Диспетчер задач: задачи (`SYS_TASKS`),
//! процессы, окна, сокеты и открытые файлы (`SYS_PROCINFO`), счётчики
//! системы, снятие, приоритет, запуск. Те же номера и раскладки, что у
//! программ на `user_progs` (`user-abi`); файлы — через std.

use user_abi::{
    KERNEL_COMMAND_OUT, MemInfo, SPAWN_INHERIT, SYS_GETUID, SYS_KERNEL_COMMAND, SYS_KILL, SYS_PRIORITY, SYS_PROCINFO,
    SYS_SPAWN, SYS_SYSINFO, SYS_TASKS, SYS_TIME, SYS_TZINFO, SYS_UPTIME, SYSINFO_MEMORY, SysInfo,
};

/// Ловушка ядра: номер и три аргумента.
///
/// # Safety
/// Адреса среди аргументов должны быть верны для вызова `number`.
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

/// Строка в журнал (стандартный вывод программы): её читает стенд.
pub fn println(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

/// Текстовый ответ ядра в растущий буфер: вызов отбрасывает не поместившееся
/// по границе строки, поэтому полный буфер — повод спросить с бо́льшим.
fn text_call(mut call: impl FnMut(&mut [u8]) -> i64, start: usize) -> Result<String, i64> {
    let mut size = start;
    loop {
        let mut buffer = vec![0u8; size];
        let got = call(&mut buffer);
        if got < 0 {
            return Err(got);
        }
        let got = got as usize;
        if got + 256 < size || size >= (4 << 20) {
            buffer.truncate(got.min(size));
            return Ok(String::from_utf8_lossy(&buffer).into_owned());
        }
        size *= 2;
    }
}

/// `SYS_TASKS` текстом.
pub fn tasks_text() -> String {
    // SAFETY: буфер свой, длина — его.
    text_call(|b| unsafe { syscall(SYS_TASKS, b.as_mut_ptr() as usize, b.len(), 0) }, 32 * 1024).unwrap_or_default()
}

/// `SYS_PROCINFO` текстом; `Err` — код ядра (нет вызова — старое ядро).
pub fn procinfo(op: usize, arg: usize) -> Result<String, i64> {
    let a0 = op | (arg << 8);
    // SAFETY: буфер свой, длина — его.
    text_call(|b| unsafe { syscall(SYS_PROCINFO, a0, b.as_mut_ptr() as usize, b.len()) }, 16 * 1024)
}

/// Разорвать соединение TCP `index`.
pub fn close_connection(index: usize) -> i64 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_PROCINFO, user_abi::PROCINFO_SOCKET_CLOSE | ((index * 2 + 1) << 8), 0, 0) }
}

/// Датчики процессора: пары `ключ`, `значение` (см. `PROCINFO_SENSORS`).
/// Пусто — старое ядро, виртуальная машина или процессор не отдаёт.
pub fn sensors() -> Vec<(String, String)> {
    procinfo(user_abi::PROCINFO_SENSORS, 0)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t').map(|(k, v)| (k.to_string(), v.trim().to_string())))
        .collect()
}

/// Тома: `SYS_MOUNTS`, строки `точка\tФС\tвсего\tсвободно[\tметка]`.
pub fn mounts_text() -> String {
    // SAFETY: буфер свой, длина — его.
    text_call(|b| unsafe { syscall(user_abi::SYS_MOUNTS, b.as_mut_ptr() as usize, b.len(), 0) }, 4 * 1024).unwrap_or_default()
}

/// Сетевая карта (`SYS_NETINFO`); `None` — карты нет.
pub fn netinfo() -> Option<user_abi::NetInfo> {
    let mut out = user_abi::NetInfo::default();
    // SAFETY: структура своя, длина — её.
    let code = unsafe { syscall(user_abi::SYS_NETINFO, core::ptr::from_mut(&mut out) as usize, core::mem::size_of::<user_abi::NetInfo>(), 0) };
    (code >= 0 && out.present != 0).then_some(out)
}

pub fn sysinfo() -> Option<SysInfo> {
    let mut out = SysInfo::default();
    // SAFETY: структура своя.
    let code = unsafe { syscall(SYS_SYSINFO, core::ptr::from_mut(&mut out) as usize, 0, 0) };
    (code == 0).then_some(out)
}

pub fn meminfo() -> Option<MemInfo> {
    let mut out = MemInfo::default();
    // SAFETY: структура своя.
    let code = unsafe { syscall(SYS_SYSINFO, core::ptr::from_mut(&mut out) as usize, SYSINFO_MEMORY, 0) };
    (code == 0).then_some(out)
}

/// Устройства (`SYS_DEVICES`) текстом — видеокарты для «Производительности».
pub fn devices_text() -> String {
    // SAFETY: буфер свой, длина — его.
    text_call(|b| unsafe { syscall(user_abi::SYS_DEVICES, b.as_mut_ptr() as usize, b.len(), 0) }, 16 * 1024)
        .unwrap_or_default()
}

pub fn kill(task: u32) -> i64 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_KILL, task as usize, 0, 0) }
}

/// Приоритет процесса задачи (nice всем потокам).
pub fn set_priority(task: u32, nice: i32) -> i64 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_PRIORITY, user_abi::PRIO_SET_PROCESS, task as usize, nice as isize as usize) }
}

pub fn spawn(line: &str) -> i64 {
    // SAFETY: строка живёт до конца вызова.
    unsafe { syscall(SYS_SPAWN, line.as_ptr() as usize, line.len(), SPAWN_INHERIT) }
}

pub fn kernel_command(line: &str) -> Result<String, i64> {
    let mut out = vec![0u8; KERNEL_COMMAND_OUT];
    // SAFETY: строка и буфер свои, длины — их.
    let got = unsafe { syscall(SYS_KERNEL_COMMAND, line.as_ptr() as usize, line.len(), out.as_mut_ptr() as usize) };
    if got < 0 {
        return Err(got);
    }
    out.truncate(got as usize);
    Ok(String::from_utf8_lossy(&out).into_owned())
}

pub fn uid() -> u32 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_GETUID, 0, 0, 0) }.max(0) as u32
}

pub fn uptime_ms() -> u64 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_UPTIME, 0, 0, 0) }.max(0) as u64
}

/// Секунды Unix; ноль — время суток неизвестно.
pub fn time_now() -> u64 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_TIME, 0, 0, 0) }.max(0) as u64
}

pub fn tz_offset_minutes() -> i32 {
    // SAFETY: вызов без адресов.
    unsafe { syscall(SYS_TZINFO, 0, 0, 0) as i32 }
}

/// Имя процессора из CPUID (`0x8000_0002..4`) и базовая частота, МГц
/// (лист `0x16`, иначе из имени «@ 2.60GHz»). Читается в третьем кольце:
/// ядро тут не нужно.
pub fn cpu_model() -> (String, u32) {
    #[cfg(target_arch = "x86_64")]
    {
        use core::arch::x86_64::__cpuid;
        let top = __cpuid(0x8000_0000).eax;
        let mut name = String::new();
        if top >= 0x8000_0004 {
            let mut bytes = Vec::with_capacity(48);
            for leaf in 0x8000_0002u32..=0x8000_0004 {
                let r = __cpuid(leaf);
                for word in [r.eax, r.ebx, r.ecx, r.edx] {
                    bytes.extend_from_slice(&word.to_le_bytes());
                }
            }
            name = String::from_utf8_lossy(&bytes).trim_matches(char::from(0)).trim().to_string();
        }
        let base = __cpuid(0).eax;
        let mut mhz = if base >= 0x16 {
            __cpuid(0x16).eax & 0xFFFF
        } else {
            0
        };
        if mhz == 0 {
            mhz = name
                .rsplit('@')
                .next()
                .filter(|_| name.contains('@'))
                .and_then(|tail| tail.trim().trim_end_matches("GHz").trim().parse::<f32>().ok())
                .map_or(0, |ghz| (ghz * 1000.0) as u32);
        }
        (name, mhz)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        (String::new(), 0)
    }
}

/// Значок программы `path` от стола: `size * size` точек R,G,B,A (`OPENWITH_PROGRAM_ICON`).
/// `None` - своего значка у программы нет или ядро старше 23.12.
pub fn program_icon(path: &str, size: u32) -> Option<Vec<u8>> {
    let input = format!("{size}\t{path}");
    let mut buffer = vec![0u8; input.len().max((size * size * 4) as usize)];
    buffer[..input.len()].copy_from_slice(input.as_bytes());
    let action = user_abi::OPENWITH_PROGRAM_ICON | (input.len() << 32);
    // SAFETY: буфер свой, длина - его; ответ не длиннее буфера.
    let got = unsafe { syscall(user_abi::SYS_OPEN_WITH, action, buffer.as_mut_ptr() as usize, buffer.len()) };
    if got != i64::from(size * size * 4) {
        return None;
    }
    buffer.truncate(got as usize);
    Some(buffer)
}
