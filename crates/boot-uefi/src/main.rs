// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! FreeOS UEFI bootloader.
//!
//! Загрузчик доводит машину от прошивки до первой инструкции ядра:
//!
//!   1. Диагностика прошивки, GOP-фреймбуфер и тестовая картинка ([`graphics`]).
//!   2. Чтение `\kernel.elf` с того же тома, с которого стартовал сам загрузчик
//!      ([`volume`], [`kernel_image`]).
//!   3. Разбор ELF64, размещение PIE-образа в физической памяти и применение
//!      релокаций ([`elf`]).
//!   4. Загрузка необязательного образа ФС `\initrd.img` ([`initrd`]).
//!   5. Снятие карты памяти, `ExitBootServices` и прыжок в ядро ([`handoff`]).
//!
//! Шаги 1–4 полностью обратимы: при любой ошибке загрузчик печатает, что именно
//! не сошлось, и возвращает управление прошивке. Шаг 5 — точка невозврата, и
//! всё, что нужно сказать пользователю, сказано до неё.
//!
//! Весь текст, который уходит в консоль, намеренно ASCII: прошивка выводит
//! stdout ещё и на последовательный порт, преобразуя UCS-2 в однобайтовую
//! кодировку, и не-ASCII символы превращаются там в мусор или в `?`.

#![no_std]
#![no_main]

extern crate alloc;

/// `uefi::println!`, except in the quiet start from the release ISO's start
/// window (see [`splash`]): there the line goes to the serial port only, so
/// the firmware console does not draw over the "Preparing FossAi" picture.
macro_rules! println {
    () => {
        println!("")
    };
    ($($arg:tt)*) => {
        if $crate::splash::quiet() {
            $crate::splash::log(format_args!($($arg)*));
        } else {
            uefi::println!($($arg)*);
        }
    };
}

mod clock;
mod elf;
mod graphics;
mod handoff;
mod initrd;
mod isovol;
mod kernel_image;
mod live_keys;
#[cfg(target_arch = "x86")]
mod long_mode;
mod menu;
mod slot;
mod splash;
mod volume;

use core::convert::Infallible;
use core::time::Duration;

use boot_info::{Arch, BootInfo, Initrd, KernelImage, KernelSegment, MemoryKind};
use uefi::table::cfg::ConfigTableEntry;
use uefi::{Status, boot, entry, system};

use handoff::{Handoff, Override};

/// Единственная арх-специфичная строчка в крейте: всё остальное обязано быть
/// общим для `x86_64-unknown-uefi` и `aarch64-unknown-uefi`. Сборка под
/// `i686-unknown-uefi` (19.12, `BOOTIA32.EFI` для машин с 32-битной прошивкой
/// и 64-битным процессором, Atom Cherry Trail) грузит то же ядро x86-64: её
/// архитектура для ядра - x86-64, а в long mode её переводит [`long_mode`].
const ARCH: Arch = if cfg!(any(target_arch = "x86_64", target_arch = "x86")) {
    Arch::X86_64
} else {
    Arch::AArch64
};

/// `ARCH` молча схлопывается в `AArch64` на любой третьей архитектуре, поэтому
/// запрещаем сборку под неё явно.
const _: () = assert!(
    cfg!(target_arch = "x86_64") || cfg!(target_arch = "aarch64") || cfg!(target_arch = "x86"),
    "boot-uefi supports only the x86_64-, i686- and aarch64-unknown-uefi targets"
);

/// The hand-off block must look the same to the 64-bit kernel whatever width
/// the loader has (`BootInfo` has only fixed-width fields; this catches a
/// `usize` or a pointer slipping in).
const _: () = assert!(core::mem::size_of::<BootInfo>() == 2224);

/// Сколько секунд держать сообщение об ошибке на экране, прежде чем вернуть
/// управление прошивке: иначе меню boot manager'а затрёт диагностику мгновенно.
const ERROR_LINGER_SECONDS: u32 = 10;

/// Ядро и initrd читаются кусками такого размера: после каждого куска
/// двигается полоса заставки (10.12, P52).
pub(crate) const READ_CHUNK: usize = 4 * 1024 * 1024;

/// Короткая пауза перед точкой невозврата, чтобы тестовая картинка и сводка
/// успели попасться на глаза. Держать здесь десятки секунд больше незачем —
/// загрузка должна идти дальше, а не ждать человека.
const HANDOFF_LINGER: Duration = Duration::from_millis(1500);

/// Та же пауза, когда в меню выбран пятый пункт — разбор чёрного экрана.
const DIAGNOSTIC_LINGER: Duration = Duration::from_secs(8);

/// Провал шага загрузки. Значение намеренно пустое: подробности уже напечатаны
/// там, где они были известны, а вызывающему остаётся только свернуть загрузку.
#[derive(Debug, Clone, Copy)]
pub struct Aborted;

#[entry]
fn main() -> Status {
    // До успешного init() нет ни println!, ни глобального аллокатора, поэтому
    // сообщить о провале некуда — остаётся вернуть код ошибки прошивке.
    if uefi::helpers::init().is_err() {
        return Status::ABORTED;
    }
    // The boot manager's 5-minute UEFI watchdog (spec 7.5) would cold-reset
    // the machine if someone sits in the boot menu or the stick is slow;
    // same fix as in the installer (25.11).
    let _ = boot::set_watchdog_timer(0, 0x1_0000, None);

    // Started by the release ISO's start window with its picture: quiet.
    splash::init();
    if !splash::quiet() {
        let _ = system::with_stdout(|stdout| stdout.clear());
    }

    print_banner();

    let mut info = BootInfo::new(ARCH);
    // Спрашивается до всего остального: если что-то не так с диском или с
    // графикой, человек обязан успеть сказать об этом раньше, чем загрузчик
    // до них доберётся.
    // The quiet start has no menu: the person has just chosen in the start
    // window, and a key still held from that choice must not open it.
    let choice = if splash::quiet() || splash::verbose_live() { menu::Choice::default() } else { menu::choose() };
    info.boot_flags = choice.flags | unattended_flag() | live_flag() | boot_cfg_flag() | console_flag();
    if splash::verbose_live() {
        println!("  [live] verbose start from the start window: the boot log follows on the screen");
        info.boot_flags |= boot_info::BOOT_VERBOSE;
    }
    if choice.keep_display {
        info.boot_flags |= boot_info::BOOT_FIRMWARE_DISPLAY;
    }
    // Разрешение, выбранное человеком в «Параметрах», лежит файлом на этом же
    // томе: сменить режим экрана можно только здесь, до `ExitBootServices`, и
    // ядро может лишь попросить об этом заранее. Пятый пункт меню обходит и
    // эту просьбу: он для машины, у которой экран от смены режима гаснет.
    let policy = if choice.keep_display {
        graphics::show_modes();
        menu::pause();
        graphics::Policy::Keep
    } else {
        let requested = graphics::requested_mode();
        if let Some((width, height)) = requested {
            info.requested_width = width as u32;
            info.requested_height = height as u32;
        }
        graphics::Policy::Choose(requested)
    };
    info.framebuffer = graphics::probe_framebuffer(policy);
    // A mode switch above cleared the screen: the picture goes back.
    splash::show();
    info.acpi_rsdp = find_acpi_rsdp();
    info.set_smbios_entry(find_smbios());
    // Ключи SSH для живой системы — с любой флешки, какую видит прошивка.
    live_keys::find(&mut info);
    info.build = graphics::build_number();

    print_boot_info(&info);

    // С пятым пунктом тестовая картинка стоит дольше: по ней человек, у
    // которого гас экран, видит, что экран жив до прыжка в ядро, — и успевает
    // это сфотографировать.
    let handoff_pause = if choice.keep_display {
        DIAGNOSTIC_LINGER
    } else if splash::quiet() {
        // Nobody reads the summary in the quiet start: only the full bar.
        Duration::from_millis(200)
    } else {
        HANDOFF_LINGER
    };
    match boot_kernel(info, handoff_pause) {
        // Ok несёт `Infallible`: успешный путь заканчивается прыжком в ядро.
        Ok(never) => match never {},
        Err(Aborted) => {
            println!("");
            println!("!! boot aborted: the kernel was NOT started, returning to firmware");
            // The start window says it itself when we come back.
            if !splash::quiet() {
                linger(ERROR_LINGER_SECONDS);
            }
            // No system on the medium at all (14.12): the start window shows
            // the advice about the way the stick was written.
            if volume::NO_SYSTEM.load(core::sync::atomic::Ordering::Relaxed) {
                Status::NOT_FOUND
            } else {
                Status::LOAD_ERROR
            }
        }
    }
}

/// Метка «за машиной никого нет», если стенд положил её на раздел.
///
/// Файл, а не пункт меню: меню требует, чтобы кто-то нажал клавишу, а весь
/// смысл метки в том, что нажимать некому.
fn unattended_flag() -> u64 {
    let Ok(mut volume) = volume::BootVolume::open() else {
        return 0;
    };
    match volume.open_regular(uefi::cstr16!("\\FREEOS\\AUTORUN.CFG")) {
        Ok(Some(_)) => {
            println!("  [cfg] unattended run: the shell will close an idle session");
            boot_info::BOOT_UNATTENDED
        }
        _ => 0,
    }
}

/// Живой носитель: на загрузочном томе лежит `\FREEOS\LIVE` (0.8).
fn live_flag() -> u64 {
    let Ok(mut volume) = volume::BootVolume::open() else {
        return 0;
    };
    match volume.open_regular(uefi::cstr16!("\\FREEOS\\LIVE")) {
        Ok(Some(_)) => {
            println!("  [cfg] live medium: the system on this stick runs, installed roots stay untouched");
            boot_info::BOOT_LIVE
        }
        _ => 0,
    }
}

/// The harness asks for the console window at boot (25.11): `\FREEOS\CONSOLE`.
fn console_flag() -> u64 {
    let Ok(mut volume) = volume::BootVolume::open() else {
        return 0;
    };
    match volume.open_regular(uefi::cstr16!("\\FREEOS\\CONSOLE")) {
        Ok(Some(_)) => {
            println!("  [cfg] console window at boot (test harness)");
            boot_info::BOOT_CONSOLE
        }
        _ => 0,
    }
}

/// Verbose boot chosen in «Параметры» (24.11): the first line of
/// `\FREEOS\BOOT.CFG` is `verbose` (the kernel writes it; a live stick
/// carries it pre-allocated as `normal`).
fn boot_cfg_flag() -> u64 {
    let Ok(mut volume) = volume::BootVolume::open() else {
        return 0;
    };
    let Ok(Some(mut file)) = volume.open_regular(uefi::cstr16!("\\FREEOS\\BOOT.CFG")) else {
        return 0;
    };
    let mut buffer = [0u8; 32];
    let Ok(read) = file.read(&mut buffer) else {
        return 0;
    };
    let text = core::str::from_utf8(&buffer[..read]).unwrap_or("");
    if text.lines().next().map(str::trim) == Some("verbose") {
        println!("  [cfg] verbose boot: the boot log on the screen");
        boot_info::BOOT_VERBOSE
    } else {
        0
    }
}

/// Загружает ядро и передаёт ему управление. Возвращается только при ошибке:
/// успешный путь заканчивается прыжком, поэтому `Ok` несёт [`Infallible`].
fn boot_kernel(mut info: BootInfo, linger: Duration) -> Result<Infallible, Aborted> {
    println!("");
    println!("---- kernel load ------------------------------------------------");

    // Том открывается один раз на оба файла и закрывается сразу, как только
    // всё прочитано: держать хендлы до ExitBootServices незачем.
    let mut volume = volume::BootVolume::open()?;

    // Слот выбирается **до** чтения ядра: от него зависит, какое ядро читать, а
    // счётчик попыток обязан уменьшиться даже тогда, когда прочитать не удастся.
    let mut choice = slot::choose(&mut volume)?;
    let mut fell_back = false;
    let (kernel, initrd) = loop {
        info.boot_slot = choice.slot.map_or(0, slots::Slot::code);
        info.slot_tries = choice.tries_left;
        info.rolled_back = u8::from(choice.rolled_back);
        print_slot(&info);

        let loaded = (|| -> Result<_, Aborted> {
            // Образ читается в пул прошивки и живёт ровно до конца размещения:
            // держать его дольше — значит занимать место в карте памяти,
            // которую увидит ядро.
            let image = kernel_image::read(&mut volume, kernel_image::path_for(choice.slot))?;
            let kernel = elf::load(&image)?;
            drop(image);
            // Образ ФС грузится после того, как пул из-под ELF освобождён: он
            // на два порядка крупнее, и лишние мегабайты занятого пула тут
            // заметны. Его отсутствие — не отказ, см. модуль `initrd`.
            let initrd = initrd::load(&mut volume, initrd::path_for(choice.slot))?;
            Ok((kernel, initrd))
        })();
        match loaded {
            Ok(both) => break both,
            // Ядро или initrd слота не читаются: ждать три перезагрузки
            // незачем, попытки отдаются сразу и грузится прежний слот.
            Err(Aborted) if choice.slot.is_some() && !fell_back => {
                fell_back = true;
                println!("  [slot] the kernel or initrd of this slot cannot be loaded -- trying the other slot");
                match slot::fallback(&mut volume)? {
                    Some(next) => choice = next,
                    None => return Err(Aborted),
                }
            }
            Err(aborted) => return Err(aborted),
        }
    };
    info.initrd = initrd;
    drop(volume);

    // Куда лёг образ, ядро само выяснить не может: адрес выбрала прошивка, а
    // права сегментов остались в program headers, которых в памяти уже нет.
    // Указатель на карту сегментов проставит `Handoff::allocate` — она же её и
    // копирует в память, переживающую ExitBootServices.
    info.kernel = KernelImage {
        base: kernel.base,
        size: kernel.size,
        segments_ptr: 0,
        segments_len: 0,
    };

    // Последний шанс попросить меню. Нажатие, сделанное **пока грузилось
    // ядро**, до сих пор лежало бы в буфере прошивки невостребованным: на
    // машине с USB-клавиатурой нажать раньше нашего первого опроса просто
    // некуда. Стоит этот шанс одного чтения буфера.
    // A verbose boot from `BOOT.CFG` is not a menu choice: the late menu
    // still gets its chance.
    if info.boot_flags & !boot_info::BOOT_VERBOSE == 0 && !splash::quiet() {
        info.boot_flags |= menu::choose_late();
    }

    // Карта памяти оценивается до выделения hand-off блока, но снимается
    // окончательно только внутри ExitBootServices — см. модуль `handoff`.
    let capacity = Handoff::estimate_capacity()?;
    let handoff = Handoff::allocate(&info, capacity, kernel.segments())?;

    // Диапазоны, тип которых прошивка не знает. Образ ядра лежит в LOADER_DATA
    // и без подмены выглядел бы для ядра как reclaimable-память, которую можно
    // затереть под собой. Пустые override'ы (например, при headless-загрузке)
    // на разбиение диапазонов не влияют.
    //
    // Образ ФС помечается Reserved, а не Kernel и не BootloaderReclaimable:
    // ядро читает из него всё время работы, но памятью этой не владеет — ни
    // выделять из неё кадры, ни возвращать её после разбора хэндоффа нельзя.
    let overrides = [
        Override::new(kernel.base, kernel.size, MemoryKind::Kernel),
        Override::new(
            info.framebuffer.base,
            info.framebuffer.size,
            MemoryKind::Framebuffer,
        ),
        Override::new(info.initrd.base, info.initrd.size, MemoryKind::Reserved),
    ];

    println!("");
    println!("---- hand-off ---------------------------------------------------");
    println!("  BootInfo        : {:#018x}", handoff.info_address());
    println!(
        "  kernel image    : {:#018x}..{:#018x} -> MemoryKind::Kernel",
        kernel.base,
        kernel.end()
    );
    println!("  entry point     : {:#018x}", kernel.entry);
    print_initrd(&info.initrd);
    print_kernel_segments(&handoff, kernel.segments());
    println!("-----------------------------------------------------------------");

    // Пауза до чтения часов, а не после: полторы секунды, простоявшие между
    // замером и выходом, стали бы отставанием системных часов.
    boot::stall(linger);

    handoff::exit_and_jump(handoff, kernel.entry, &overrides)
}

fn arch_name() -> &'static str {
    match ARCH {
        Arch::X86_64 => "x86_64",
        Arch::AArch64 => "aarch64",
    }
}

fn print_banner() {
    println!("================================================================");
    println!("  FossAi bootloader (boot-uefi)");
    println!("================================================================");
    println!("  target arch     : {}", arch_name());
    println!("  UEFI revision   : {}", system::uefi_revision());
    println!("  firmware vendor : {}", system::firmware_vendor());
    println!("  firmware rev    : {:#010x}", system::firmware_revision());
    println!("");
}

/// Физический адрес ACPI RSDP из UEFI configuration table, либо `0`.
///
/// ACPI 2.0+ RSDP предпочтительнее: он содержит XSDT с 64-битными указателями,
/// тогда как RSDP версии 1.0 знает только 32-битный RSDT. Обе записи могут
/// присутствовать одновременно, поэтому 1.0 берём лишь как запасной вариант.
fn find_acpi_rsdp() -> u64 {
    system::with_config_table(|entries| {
        let mut legacy = 0u64;
        for entry in entries {
            if entry.guid == ConfigTableEntry::ACPI2_GUID {
                return entry.address as usize as u64;
            }
            if entry.guid == ConfigTableEntry::ACPI_GUID {
                legacy = entry.address as usize as u64;
            }
        }
        legacy
    })
}

/// Physical address of the SMBIOS entry point, or `0` (29.11: the board in
/// the hardware profile of bug reports). The 64-bit `_SM3_` is preferred; the
/// 32-bit `_SM_` is the fallback, as with the two RSDPs above.
fn find_smbios() -> u64 {
    system::with_config_table(|entries| {
        let mut legacy = 0u64;
        for entry in entries {
            if entry.guid == ConfigTableEntry::SMBIOS3_GUID {
                return entry.address as usize as u64;
            }
            if entry.guid == ConfigTableEntry::SMBIOS_GUID {
                legacy = entry.address as usize as u64;
            }
        }
        legacy
    })
}

fn print_boot_info(info: &BootInfo) {
    println!("");
    println!("---- BootInfo hand-off ------------------------------------------");
    println!("  address         : {info:p}");
    println!(
        "  magic / rev     : {:#018x} / {} (valid: {})",
        info.magic,
        info.revision,
        info.is_valid()
    );
    println!("  arch            : {:?}", info.arch);

    let fb = &info.framebuffer;
    if fb.is_present() {
        println!("  fb base / size  : {:#018x} / {} bytes", fb.base, fb.size);
        println!(
            "  fb geometry     : {}x{} px, stride {} px, format {:?}",
            fb.width, fb.height, fb.stride, fb.format
        );
    } else {
        println!("  framebuffer     : absent (headless)");
    }

    if info.acpi_rsdp != 0 {
        println!("  ACPI RSDP       : {:#018x}", info.acpi_rsdp);
    } else {
        println!("  ACPI RSDP       : not found");
    }
    println!("  device tree     : {:#018x}", info.device_tree);
    println!("-----------------------------------------------------------------");
}

/// Печатает выбранный слот — строкой, которую читает и человек, и стенд.
///
/// Отдельно от [`print_boot_info`] потому, что печатается **после** выбора: до
/// него в структуре стоят нули, и напечатать их значило бы сообщить «слотов
/// нет» на машине, где они есть.
fn print_slot(info: &BootInfo) {
    match slots::slot_from_code(info.boot_slot) {
        None => println!("  [slot] no A/B slots on this volume"),
        Some(slot) => println!(
            "  [slot] booting slot {}{}",
            slot.name(),
            if info.came_back() { " after a rollback" } else { "" }
        ),
    }
}

/// Печатает диапазон образа ФС, который уходит в `BootInfo::initrd`.
///
/// Это единственное место, где его адрес виден человеку: после выхода из boot
/// services консоли уже нет, а само ядро сообщит о нём далеко не сразу.
fn print_initrd(initrd: &Initrd) {
    if initrd.is_present() {
        println!(
            "  initrd image    : {:#018x}..{:#018x} -> MemoryKind::Reserved ({} bytes)",
            initrd.base,
            initrd.base + initrd.size,
            initrd.size
        );
    } else {
        println!("  initrd image    : absent -- the kernel will boot without a filesystem");
    }
}

/// Печатает карту прав, которая уходит в `BootInfo::kernel`.
///
/// Это единственное место, где видно, что именно ядро получит для W^X: после
/// выхода из boot services консоли уже нет, а ядро на этом этапе умеет
/// печатать далеко не сразу.
fn print_kernel_segments(handoff: &Handoff, segments: &[KernelSegment]) {
    if segments.is_empty() {
        println!("  kernel segments : none -- the kernel will not be able to apply W^X");
        return;
    }

    println!(
        "  kernel segments : {} at {:#018x}",
        segments.len(),
        handoff.segments_address()
    );
    for (index, seg) in segments.iter().enumerate() {
        println!(
            "    seg {index}        : {:#018x}..{:#018x} {} ({} bytes)",
            seg.base,
            seg.base + seg.len,
            elf::perms(seg.flags),
            seg.len
        );
    }

    // Страница, оказавшаяся одновременно записываемой и исполняемой, сводит
    // W^X на нет. Причины и разбор конфликта — в `elf::build_segments`; здесь
    // остаётся только итог, чтобы он не потерялся среди строк выше.
    let violations = segments
        .iter()
        .filter(|seg| seg.is_writable() && seg.is_executable())
        .count();
    if violations > 0 {
        println!("  !! {violations} segment(s) are both writable and executable -- W^X is degraded");
    }
}

/// Держит сообщение об ошибке на экране, не блокируя автоматический прогон.
fn linger(seconds: u32) {
    println!("");
    println!("Returning to the firmware in {seconds}s");
    boot::stall(Duration::from_secs(u64::from(seconds)));
}

// --- Заглушки, которые требует кодогенерация -------------------------------

/// Реализация `wcslen` для оптимизатора.
///
/// В release-сборке LLVM распознаёт цикл вычисления длины UTF-16 строки (крейт
/// `uefi` повсеместно работает с `CStr16`) и заменяет его вызовом libc-функции
/// `wcslen`. В bare-metal окружении libc нет, и линковка падает с `undefined
/// symbol: wcslen` — причём только в release, debug эту замену не делает.
/// В UEFI символ строки всегда 16-битный, поэтому реализация тривиальна.
#[unsafe(no_mangle)]
extern "C" fn wcslen(s: *const u16) -> usize {
    let mut len = 0;
    // SAFETY: контракт C-функции обязывает вызывающего передать указатель на
    // нуль-терминированную строку; за терминатор мы не читаем.
    unsafe {
        while *s.add(len) != 0 {
            len += 1;
        }
    }
    len
}
