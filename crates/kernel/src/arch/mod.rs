//! Архитектурно-зависимый слой — зачаток будущего HAL.
//!
//! Всё, что различается между x86_64 и aarch64, живёт здесь и наружу отдаётся
//! единым набором имён:
//!
//! | имя          | что это                                             |
//! |--------------|-----------------------------------------------------|
//! | [`ARCH_NAME`]| человекочитаемое имя архитектуры для баннера         |
//! | [`ARCH_ID`]  | та же архитектура в терминах `boot_info::Arch`       |
//! | [`Serial`]   | конкретный UART платформы, реализует `SerialDevice`  |
//! | [`halt`]     | необратимая остановка процессора                     |
//! | [`power_off`]| погасить машину: регистры ACPI или PSCI              |
//! | [`reboot`]   | перезагрузить её же                                  |
//! | [`poll_boot_devices`] | обмен с теми, кто не дождётся планировщика  |
//! | [`report_boot_devices`] | их итог, пока журнал ещё виден человеку   |
//! | [`drain_serial_rx`] | вынуть принятое из приёмника, не разбирая     |
//!
//! Остальной код ядра не содержит ни одного `#[cfg(target_arch)]`: выбор
//! реализации происходит ровно один раз, вот в этом модуле.

use crate::mm::VirtAddr;

#[cfg(target_arch = "x86_64")]
mod x86_64;
#[cfg(target_arch = "x86_64")]
pub use x86_64::{
    ARCH_ID, ARCH_NAME, HAS_PCI_PORTS, SERIAL_MMIO, Serial, drain_serial_rx, halt,
    set_user_gs, set_user_tls, user_gs, user_tls, live_user_bases, fsgsbase, fsgsbase_advertised, hwcap2,
    pci_config_read32, pci_config_write32, poll_boot_devices, power_off, reboot, reboot_on_key,
    remember_serial, report_boot_devices, serial_fallback, spawn_input_services, wait_for_interrupt,
    hypervisor_log, enter_user_segments, clear_fs_selector, set_tls_entry, user_fs_selector, TLS_ENTRY_MIN,
    wait_for_interrupt_unless,
};

/// Touchpad gestures (11.12): two-finger scroll, tap, direction. Only the
/// PS/2 Synaptics pad of x86-64 has them; elsewhere the page stays hidden.
#[cfg(target_arch = "x86_64")]
pub use x86_64::i8042::{set_touch_settings, touch_settings, touchpad_present};
#[cfg(not(target_arch = "x86_64"))]
#[must_use]
pub fn touchpad_present() -> bool {
    false
}
#[cfg(not(target_arch = "x86_64"))]
#[must_use]
pub fn touch_settings() -> touchpad::Settings {
    touchpad::Settings::DEFAULT
}
#[cfg(not(target_arch = "x86_64"))]
pub fn set_touch_settings(_: touchpad::Settings) {}

/// The panic screen's countdown (29.11): a key restarts at once, after
/// `seconds` the machine restarts by itself; `tick` gets the seconds left.
///
/// # Safety
///
/// Only from the panic handler, the other processors stopped.
#[cfg(target_arch = "x86_64")]
pub unsafe fn reboot_after(rsdp: u64, seconds: u64, tick: &mut dyn FnMut(u64)) {
    // SAFETY: the caller's contract.
    let _ = unsafe { x86_64::reboot_on_key_or_after(rsdp, seconds, true, tick) };
}

/// AArch64: no keyboard to poll in the panic handler; the old way.
///
/// # Safety
///
/// Only from the panic handler.
#[cfg(target_arch = "aarch64")]
pub unsafe fn reboot_after(rsdp: u64, _seconds: u64, _tick: &mut dyn FnMut(u64)) {
    // SAFETY: the caller's contract.
    let _ = unsafe { reboot_on_key(rsdp) };
}

/// Fire this CPU's timer in `ns` instead of at its next tick (hrsleep);
/// `false` - not armed (no one-shot, or the tick comes first). Interrupts
/// off.
#[cfg(target_arch = "x86_64")]
pub fn arm_short_timer(ns: u64) -> bool {
    x86_64::apic::arm_short(ns)
}

/// No one-shot on AArch64 yet: fine sleeps end on the 1 ms tick.
#[cfg(target_arch = "aarch64")]
pub fn arm_short_timer(_ns: u64) -> bool {
    false
}

/// `wfi`, если `flag` не поднят. `wfi` просыпается и на замаскированном
/// прерывании, так что окна между проверкой и остановкой тут нет.
#[cfg(target_arch = "aarch64")]
pub fn wait_for_interrupt_unless(flag: &core::sync::atomic::AtomicBool) {
    if !flag.load(core::sync::atomic::Ordering::SeqCst) {
        wait_for_interrupt();
    }
}

/// Строка в журнал гипервизора — на AArch64 такого канала нет.
#[cfg(target_arch = "aarch64")]
pub fn hypervisor_log(_text: &[u8]) {}

// Сегменты x86 (12.11, 32-битный код Wine) — на AArch64 их нет: база TLS
// одна (`TPIDR_EL0`), её и ставим.
#[cfg(target_arch = "aarch64")]
pub fn enter_user_segments(tls: u64, _fs_selector: u16, _tls_entries: &[u64; 3]) {
    set_user_tls(tls);
}
#[cfg(target_arch = "aarch64")]
pub fn clear_fs_selector() {}
#[cfg(target_arch = "aarch64")]
pub fn set_tls_entry(_slot: usize, _descriptor: u64) {}
#[cfg(target_arch = "aarch64")]
#[must_use]
pub fn user_fs_selector() -> u16 {
    0
}
#[cfg(target_arch = "aarch64")]
pub const TLS_ENTRY_MIN: usize = 12;
// FSGSBASE (20.11) — только x86-64: базы задачи у AArch64 — лишь `TPIDR_EL0`,
// и пишет её ядро.
#[cfg(target_arch = "aarch64")]
#[must_use]
pub fn live_user_bases() -> (Option<u64>, Option<u64>) {
    (None, None)
}
#[cfg(target_arch = "aarch64")]
#[must_use]
pub fn fsgsbase() -> bool {
    false
}
#[cfg(target_arch = "aarch64")]
pub fn fsgsbase_advertised(_set: Option<bool>) -> bool {
    false
}
#[cfg(target_arch = "aarch64")]
#[must_use]
pub fn hwcap2() -> usize {
    0
}

/// Копирование между ядром и памятью программы, переживающее отказ страницы
/// (20.11.2026); обёртки — `user::space::{put_user, get_user, …}`.
#[cfg(target_arch = "x86_64")]
pub use x86_64::interrupts::user_copy;

/// На AArch64 слоя Linux нет, и отказ ядра по памяти программы не ловится —
/// простое копирование (вызывающие проверяют буфер `user_can`, как прежде).
///
/// # Safety
///
/// Обе стороны — действительная память на `len` байт.
#[cfg(target_arch = "aarch64")]
pub unsafe fn user_copy(dst: *mut u8, src: *const u8, len: usize) -> usize {
    // SAFETY: контракт функции.
    unsafe { core::ptr::copy(src, dst, len) };
    0
}

#[cfg(target_arch = "aarch64")]
mod aarch64;
#[cfg(target_arch = "aarch64")]
pub use aarch64::{
    ARCH_ID, ARCH_NAME, HAS_PCI_PORTS, set_user_gs, set_user_tls, SERIAL_MMIO, Serial, drain_serial_rx, halt,
    pci_config_read32, pci_config_write32, poll_boot_devices, power_off, reboot, reboot_on_key,
    remember_serial, report_boot_devices, serial_fallback, spawn_input_services, wait_for_interrupt,
};

/// Умеет ли машина выключиться сама — см. `power::can_power_off`.
#[cfg(target_arch = "aarch64")]
#[must_use]
pub fn can_power_off() -> bool {
    !aarch64::mtk::present()
}
#[cfg(target_arch = "x86_64")]
#[must_use]
pub const fn can_power_off() -> bool {
    true
}

/// Вход по договору Linux: дерево устройств в `x0`, MMU выключен.
///
/// Существует только в сборке для телефона — там, где ядро запускает чужой
/// загрузчик. См. [`aarch64::linux_boot`].
#[cfg(all(target_arch = "aarch64", feature = "phone"))]
pub use aarch64::linux_boot;
#[cfg(all(target_arch = "aarch64", feature = "phone"))]
pub use aarch64::mtk_store;
#[cfg(all(target_arch = "aarch64", feature = "phone"))]
pub use aarch64::mtk::watchdog_tick;

/// Адресное пространство ядра — реализация [`crate::mm::AddressSpace`] для
/// текущей архитектуры. На x86-64 это дерево от PML4, на AArch64 — пара
/// деревьев под `TTBR0_EL1` и `TTBR1_EL1`.
#[cfg(target_arch = "x86_64")]
pub use x86_64::PageTable as KernelSpace;
#[cfg(target_arch = "aarch64")]
pub use aarch64::PageTables as KernelSpace;

/// Почему не удалось собрать адресное пространство.
///
/// Тип различается по архитектурам: на x86-64 к ошибкам отображения добавляется
/// «загрузчик не передал карту памяти», выразить которое через
/// [`crate::mm::MapError`] нечем.
#[cfg(target_arch = "x86_64")]
pub use x86_64::paging::BuildError as SpaceError;
#[cfg(target_arch = "aarch64")]
pub type SpaceError = crate::mm::MapError;

#[cfg(target_arch = "x86_64")]
pub use x86_64::build_kernel_address_space;
#[cfg(target_arch = "aarch64")]
pub use aarch64::build_kernel_address_space;

/// Уйти в пользовательский режим и вернуться с кодом завершения программы.
///
/// Стек, на который программа вернётся, хранит задача (см.
/// [`crate::sched::remember_return_stack`]): до фазы 43 он лежал в глобальной
/// переменной арх-слоя, а на двух процессорах такая переменная одна на двух
/// исполняющих программы.
#[cfg(target_arch = "x86_64")]
pub use x86_64::user::{enter_linux_user, enter_user, enter_user_regs, return_to_kernel};
#[cfg(target_arch = "x86_64")]
pub use x86_64::interrupts::TrapFrame;
#[cfg(target_arch = "aarch64")]
pub use aarch64::user::{enter_user, return_to_kernel};

/// Запуск и остановка остальных процессоров, номер текущего.
///
/// Обе реализации выставляют один набор имён: `current_index`, `discover`,
/// `prepare`, `start_cpu`, `stop_others` и `ID_NAME`. Общий порядок запуска —
/// в [`crate::smp`].
#[cfg(target_arch = "x86_64")]
pub use x86_64::smp;
#[cfg(target_arch = "x86_64")]
pub use x86_64::kvm;
/// Датчики процессора для Диспетчера задач (`PROCINFO_SENSORS`); на aarch64 нет.
#[cfg(target_arch = "x86_64")]
pub use x86_64::sensors;
#[cfg(target_arch = "aarch64")]
pub use aarch64::smp;

/// Куда процессор переключит стек при входе в ядро из третьего кольца.
///
/// На x86-64 это поле `RSP0` в TSS. На AArch64 отдельного поля нет вовсе:
/// ловушка приходит на `SP_EL1`, а он и есть стек текущей задачи в кольце ядра,
/// и переставляет его само переключение контекста. Поэтому здесь пусто — но имя
/// существует, чтобы планировщик не знал об этой разнице.
#[cfg(target_arch = "x86_64")]
pub use x86_64::gdt::set_trap_stack;

/// См. документацию x86-64 варианта выше.
#[cfg(target_arch = "aarch64")]
pub fn set_trap_stack(_top: usize) {}

/// Добавить отображение в уже активное адресное пространство ядра.
///
/// Всё, что появляется после инициализации памяти, отображается через эту точку:
/// окна регистров PCI и xHCI, буферы DMA. Экземпляр [`KernelSpace`], собранный
/// при запуске, до этих потребителей не доживает — он локален для инициализации
/// памяти, а хранить его глобально означало бы завести ещё один изменяемый
/// синглтон ради нескольких записей в таблицу.
#[cfg(target_arch = "x86_64")]
pub use x86_64::{port_read, port_read32, port_write, port_write32, vbe_read, vbe_write};

#[cfg(target_arch = "x86_64")]
pub use x86_64::paging::map_active;
#[cfg(target_arch = "x86_64")]
pub use x86_64::paging::ensure_direct;
/// Ядро — в верхнюю половину адресов (только x86-64, см. `paging`).
#[cfg(target_arch = "x86_64")]
pub use x86_64::paging::{drop_identity, move_kernel_high};
#[cfg(target_arch = "aarch64")]
pub use aarch64::paging::map_active;

/// Адресные пространства программ. Один и тот же набор имён на обеих
/// архитектурах, за которым скрываются довольно разные вещи: на x86-64
/// переключается `CR3` и вместе с ним обе половины адресного пространства, на
/// AArch64 — только `TTBR0_EL1`, потому что верхняя половина у ядра и программы
/// общая по построению.
///
/// | имя                      | что делает                                      |
/// |--------------------------|-------------------------------------------------|
/// | [`kernel_root`]          | корень таблиц ядра                              |
/// | [`new_user_space`]       | клон корня ядра с пустым окном под программу    |
/// | [`space_at`]             | дерево с заданным корнем — чтобы его наполнить  |
/// | [`translate`]            | чем отображён адрес в дереве, и отображён ли    |
/// | [`activate_space`]       | переключить процессор на дерево программы       |
/// | [`activate_kernel_space`]| вернуться на дерево ядра                        |
/// | [`free_user_space`]      | разобрать окно программы и вернуть кадры в пул  |
/// | [`unmap`]                | снять страницу и забрать её кадры обратно       |
/// | [`flush_user_translations`] | сбросить трансляции программ на всех процессорах |
/// | [`sync_instructions`]    | сделать записанное в кадр видимым как код       |
#[cfg(target_arch = "x86_64")]
pub use x86_64::paging::{
    activate_kernel_space, activate_space, flush_user_translations, free_user_space, free_user_space_part,
    kernel_root, new_user_space, space_at, sync_instructions, translate, unmap, unmapped_run,
};
#[cfg(target_arch = "aarch64")]
pub use aarch64::paging::{
    activate_kernel_space, activate_space, flush_user_translations, free_user_space, free_user_space_part,
    kernel_root, new_user_space, space_at, sync_instructions, translate, unmap, unmapped_run,
};

/// Прерывания и исключения. Обе реализации выставляют один набор имён:
/// `init`, `enable`, `disable`, `enabled`, `without_interrupts`.
#[cfg(target_arch = "x86_64")]
pub use x86_64::interrupts;
#[cfg(target_arch = "aarch64")]
pub use aarch64::interrupts;

/// Устройства ввода. Обе реализации выставляют одно имя — `init(&BootInfo) ->
/// crate::input::Sources` — и складывают события в общую очередь
/// [`crate::input`].
///
/// Содержимое у них при этом разное настолько, насколько вообще возможно: на
/// x86-64 это i8042 с маршрутизацией через I/O APIC и разбором ACPI, на AArch64 —
/// приём по PL011, потому что клавиатуры на этой машине не существует. Ровно для
/// того граница здесь и проведена.
#[cfg(target_arch = "x86_64")]
pub use x86_64::input;
#[cfg(target_arch = "aarch64")]
pub use aarch64::input;

/// Блок связи MediaTek (Wi-Fi) — для `crate::wifi` (03.11).
#[cfg(target_arch = "aarch64")]
pub use aarch64::mtk_consys;
#[cfg(target_arch = "aarch64")]
pub use aarch64::mtk_wlan;
/// Модем (06.11): звонилке — через `SYS_MODEM`.
#[cfg(target_arch = "aarch64")]
pub use aarch64::mtk_ccci;

/// Зажечь или погасить подсветку экрана, если машина это умеет (03.11).
///
/// Телефон MediaTek — командой яркости панели; у ПК подсветкой
/// управляет монитор, а DPMS у нас нет — там ничего не делается.
pub fn backlight(on: bool) {
    #[cfg(target_arch = "aarch64")]
    if aarch64::mtk::present() {
        aarch64::mtk_regs::backlight(on);
    }
    #[cfg(not(target_arch = "aarch64"))]
    let _ = on;
}

/// Телефон ли это (MediaTek, ядро `xtask phone`).
#[must_use]
pub fn is_phone() -> bool {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::mtk::present()
    }
    #[cfg(not(target_arch = "aarch64"))]
    false
}

/// Коротко прогудеть вибромотором (отклик клавиш), если он есть.
pub fn vibrate(ms: u32) {
    #[cfg(target_arch = "aarch64")]
    if aarch64::mtk::present() {
        aarch64::mtk_regs::vibrate(ms);
    }
    #[cfg(not(target_arch = "aarch64"))]
    let _ = ms;
}

/// Монотонный счётчик: время, которое идёт само, без участия прерываний.
///
/// Обе реализации выставляют одно и то же: `counter()` — текущее значение,
/// `frequency()` — сколько его единиц в секунде (ноль, если неизвестна), и
/// `calibrate(rsdp)` — то, что нужно сделать один раз при загрузке.
///
/// Разница между ними ровно в последнем. На AArch64 частота лежит в
/// `CNTFRQ_EL0`, куда её обязана записать прошивка, — мерить нечего, и
/// `calibrate` там пустая. На x86-64 спросить частоту `rdtsc` не у кого:
/// `CPUID` отвечает на это далеко не всегда, а под эмуляцией тем более, — и её
/// приходится измерять по внешнему эталону, таймеру ACPI.
pub mod monotonic {
    #[cfg(target_arch = "x86_64")]
    pub use super::x86_64::tsc::{calibrate, counter, frequency, refine_sample, reported, set_frequency};

    #[cfg(target_arch = "aarch64")]
    pub use super::aarch64::timer::{counter, frequency};

    /// Частота уже известна из `CNTFRQ_EL0` — измерять нечего, остаётся
    /// сказать, чем система будет считать время.
    ///
    /// # Safety
    ///
    /// Ничего не делает с аргументом, поэтому безопасна при любом его значении;
    /// `unsafe` стоит лишь ради того, чтобы обе архитектуры вызывались
    /// одинаково.
    #[cfg(target_arch = "aarch64")]
    pub unsafe fn calibrate(_rsdp: u64) {
        let hz = frequency();
        if hz == 0 {
            // Прошивка обязана заполнить `CNTFRQ_EL0`, но обязана — не значит
            // заполнила: регистр доступен на запись только с EL3, и на плате с
            // урезанным загрузчиком там остаётся ноль.
            crate::kprintln!("  monotonic   : CNTFRQ_EL0 is zero; time will follow ticks");
            return;
        }
        crate::kprintln!("  monotonic   : CNTPCT_EL0 at {} MHz from CNTFRQ_EL0", hz / 1_000_000);
    }
}

/// Переключение контекста задач: тип сохранённого состояния и сам примитив.
#[cfg(target_arch = "x86_64")]
pub use x86_64::context::{Context, switch_context};
#[cfg(target_arch = "aarch64")]
pub use aarch64::context::{Context, switch_context};

/// Векторное состояние задачи.
///
/// Отдельно от [`Context`] по существу, а не по удобству: целочисленный контекст
/// умещается в семь слов и живёт внутри задачи, а векторный — от полукилобайта
/// до двух с половиной, требует выравнивания на 64 байта и его размер на
/// x86-64 выясняется у процессора во время работы. Класть такое в каждую
/// структуру задачи значило бы платить максимальным размером за задачи, которые
/// векторов не трогают вовсе.
#[cfg(target_arch = "x86_64")]
pub use x86_64::fpu;
#[cfg(target_arch = "aarch64")]
pub use aarch64::fpu;

/// Продолжение, получающее управление уже на собственном стеке ядра.
///
/// Аргумент — физический адрес `BootInfo`, а не ссылка: всё, что лежало на
/// старом стеке, после переключения недействительно, поэтому передавать туда
/// можно только то, что помещается в регистр.
pub type StackEntry = extern "C" fn(usize) -> !;

/// Переключить процессор на стек ядра и передать управление `entry`.
///
/// # Safety
///
/// `stack_top` обязан указывать на вершину отображённой на запись области, а
/// `entry` — на исполняемый код. Возврата не происходит: кадр текущей функции
/// остаётся на покинутом стеке.
#[cfg(target_arch = "x86_64")]
pub unsafe fn switch_stack(stack_top: VirtAddr, entry: StackEntry, arg: usize) -> ! {
    // На `x86_64-unknown-none` соглашение `extern "C"` и есть System V, поэтому
    // приведение ниже согласует только имена типов, но не сами соглашения о
    // вызове. Арх-модуль объявляет продолжение через `sysv64` намеренно — там
    // это утверждение не должно зависеть от настроек таргета.
    let entry: extern "sysv64" fn(*mut u8) -> ! =
        // SAFETY: оба типа — указатели на функцию с одним и тем же ABI, одним
        // аргументом указательной ширины и расходящимся результатом.
        unsafe { core::mem::transmute(entry) };
    // SAFETY: условия переданы вызывающим через контракт этой функции.
    unsafe { x86_64::switch_stack(stack_top, entry, arg as *mut u8) }
}

/// См. документацию x86-64 варианта выше.
///
/// # Safety
///
/// Те же требования.
#[cfg(target_arch = "aarch64")]
pub unsafe fn switch_stack(stack_top: VirtAddr, entry: StackEntry, arg: usize) -> ! {
    // SAFETY: условия переданы вызывающим через контракт этой функции.
    unsafe { aarch64::switch_stack(stack_top, entry, arg) }
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!(
    "kernel supports only x86_64-unknown-none and aarch64-unknown-none; \
     add an src/arch/<arch>.rs module to port it"
);
