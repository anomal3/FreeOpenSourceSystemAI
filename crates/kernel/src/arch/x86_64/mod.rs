//! x86_64: UART 16550 на COM1, остановка процессора, страничная трансляция,
//! таблицы дескрипторов, прерывания и ввод с клавиатуры.

pub mod acpi;
mod power;
pub mod apic;
pub mod context;
pub mod fpu;
pub mod gdt;
pub mod i8042;
pub mod input;
pub mod interrupts;
pub mod ioapic;
pub mod kvm;
pub mod paging;
pub mod sensors;
pub mod smp;
pub mod tsc;
pub mod user;

pub use paging::{PageTable, build_kernel_address_space, switch_stack};

// Управление прерываниями наружу отдаёт модуль [`interrupts`]: там же лежат
// `init`, `enable`, `disable`, `enabled` и `without_interrupts`. Отдельных
// псевдонимов здесь нет намеренно — `interrupts::enable()` читается однозначно,
// а `enable_interrupts()` в общем пространстве имён арх-модуля — нет.

use crate::serial::SerialDevice;
use boot_info::Arch;
use core::arch::asm;

pub const ARCH_NAME: &str = "x86_64";

/// Та же архитектура в кодировке хэндоффа — для сверки с тем, что заявил
/// загрузчик.
pub const ARCH_ID: Arch = Arch::X86_64;

/// Базовый порт COM1. На PC-совместимых машинах (включая QEMU `-machine q35`)
/// он зафиксирован архитектурой платформы ещё со времён IBM PC, и прошивка его
/// не переносит — в отличие от aarch64, здесь константа не является допущением
/// про конкретную плату.
const COM1: u16 = 0x3F8;

// Регистры 16550 адресуются как смещения от базового порта.
const REG_DATA: u16 = 0; // RBR/THR, а при DLAB=1 — младший байт делителя
const REG_IER: u16 = 1; // Interrupt Enable, а при DLAB=1 — старший байт делителя
const REG_FCR: u16 = 2; // FIFO Control (запись)
const REG_LCR: u16 = 3; // Line Control
const REG_MCR: u16 = 4; // Modem Control
const REG_LSR: u16 = 5; // Line Status
const REG_SCR: u16 = 7; // Scratch — восемь бит, которые 16550 просто хранит
/// Петля: передатчик замкнут на приёмник внутри микросхемы.
const MCR_LOOPBACK: u8 = 0x10;

/// Есть ли UART на COM1 (0.8). У ноутбука ASUS K53SD порта нет, а регистр
/// состояния читался мусором: каждый байт печати ждал передатчика сто тысяч
/// опросов (до 24 мс с запрещёнными прерываниями), приём насчитал полтора
/// миллиона «потерянных» байт. Проверка — как в Linux: регистр-черновик и
/// петля.
static UART_PRESENT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

/// Есть ли на машине COM1.
#[must_use]
pub fn serial_present() -> bool {
    UART_PRESENT.load(core::sync::atomic::Ordering::Relaxed)
}

const LCR_DLAB: u8 = 0x80; // открывает доступ к делителю вместо IER/RBR
const LCR_8N1: u8 = 0x03; // 8 бит данных, без чётности, 1 стоп-бит
const LSR_DATA_READY: u8 = 0x01; // в приёмном буфере есть байт
const LSR_OVERRUN: u8 = 0x02; // байт пришёл в полное FIFO и потерян
const LSR_THR_EMPTY: u8 = 0x20; // регистр передатчика готов принять байт

const FCR_ENABLE: u8 = 0x01; // включить оба FIFO
const FCR_CLEAR_RX: u8 = 0x02; // очистить приёмное
const FCR_CLEAR_TX: u8 = 0x04; // очистить передающее

/// Порог приёмного FIFO: прерывать на **каждом** байте.
///
/// Здесь стоял порог в 14 байт (`0xC0`) — «как принято», ради меньшего числа
/// прерываний. Цена такого умолчания видна, только если посчитать: на пороге 14
/// до переполнения остаётся два байта, то есть 170 мкс линии. Ядро же печатает
/// строку с запрещёнными прерываниями, и строка оболочки — это до 512 байт,
/// сорок миллисекунд. Порог 14 означал, что прерывание приходит тогда, когда
/// спасать уже почти нечего.
///
/// На пороге 1 запас — пятнадцать байт вместо двух, а лишние прерывания стоят
/// ровно столько же, сколько символ, набранный человеком, то есть ничего.
const FCR_TRIGGER_1: u8 = 0x00;

/// `IER`, бит 0: прерывание по приходу байта. Остальные биты (передатчик
/// освободился, изменение состояния линии и модема) не нужны: передача идёт
/// опросом, а на ошибки линии ядру всё равно ответить нечем.
const IER_DATA_AVAILABLE: u8 = 0x01;

/// Делитель тактовой частоты 1.8432 МГц: 115200 бод = 1843200 / (16 * 1).
const BAUD_DIVISOR: u16 = 1;

/// Сколько раз опросить LSR перед тем, как признать порт неработающим.
///
/// Без этого ограничения ядро на машине без COM1 (LSR читается как 0xFF или
/// 0x00) зависло бы в первом же `println` — а это единственная диагностика,
/// которая у нас есть. Лучше потерять байт, чем всё ядро.
const TX_SPIN_LIMIT: u32 = 100_000;

/// Запись байта в порт ввода-вывода.
///
/// # Safety
///
/// Запись в порт — это обращение к устройству: вызывающий обязан гарантировать,
/// что по адресу `port` находится именно тот регистр, который он собирается
/// изменить, и что запись в него не нарушит работу остальной системы.
unsafe fn outb(port: u16, value: u8) {
    // SAFETY: инструкция `out` не трогает память (`nomem`) и стек (`nostack`)
    // и не меняет флаги (`preserves_flags`); корректность самого адреса порта —
    // на совести вызывающего, см. контракт функции.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
    }
}

/// Порт отладочного журнала VirtualBox (VMMDev, `RTLOG_DEBUG_PORT`): байты,
/// записанные сюда, попадают в `VBox.log` хоста строками «Guest Log:».
const VBOX_LOG_PORT: u16 = 0x504;

/// Отдать строку в журнал гипервизора (11.11).
///
/// Канал без локов, очередей и прерываний: им печатается аварийный дамп
/// планировщика, когда экран занят зависшим столом, а линия VirtualBox
/// встала. Вне VirtualBox порт пуст — запись в него ничего не делает.
pub fn hypervisor_log(text: &[u8]) {
    for &byte in text {
        // SAFETY: порт 0x504 — только журнал VMMDev; на машине без него
        // запись в пустой порт ввода-вывода безвредна.
        unsafe { outb(VBOX_LOG_PORT, byte) };
    }
}

/// Запись слова в порт ввода-вывода.
///
/// # Safety
///
/// См. [`outb`]. Регистры ACPI шириной в слово (`PM1_CNT`) обязаны писаться
/// одним обращением: два байтовых дадут два разных состояния регистра, из
/// которых первое может оказаться командой.
unsafe fn outw(port: u16, value: u16) {
    // SAFETY: те же условия, что и в `outb`.
    unsafe {
        asm!("out dx, ax", in("dx") port, in("ax") value, options(nomem, nostack, preserves_flags));
    }
}

/// Чтение байта из порта ввода-вывода.
///
/// # Safety
///
/// См. [`outb`]. Дополнительно: у некоторых устройств чтение регистра имеет
/// побочный эффект (сброс флага, извлечение байта из FIFO), поэтому читать
/// произвольные порты «на пробу» нельзя.
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: те же условия, что и в `outb`.
    unsafe {
        asm!("in al, dx", out("al") value, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    value
}

/// Чтение слова из порта ввода-вывода.
///
/// # Safety
///
/// См. [`inb`]. Регистры фиксированных событий ACPI (`PM1_STS`, `PM1_EN`,
/// `PM1_CNT`) объявлены шириной в слово, и читать их по байту нельзя: между
/// двумя обращениями чипсет может изменить второй байт, а признак события —
/// это то, что меняется само.
unsafe fn inw(port: u16) -> u16 {
    let value: u16;
    // SAFETY: те же условия, что и в `outb`.
    unsafe {
        asm!("in ax, dx", out("ax") value, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    value
}

/// Чтение двойного слова из порта ввода-вывода.
///
/// # Safety
///
/// См. [`inb`]. Ширина обращения обязана совпадать с той, которую объявляет
/// устройство: таймер ACPI — единственный, кто читается так, и его регистр
/// ровно четырёхбайтовый.
unsafe fn inl(port: u16) -> u32 {
    let value: u32;
    // SAFETY: те же условия, что и в `outb`.
    unsafe {
        asm!("in eax, dx", out("eax") value, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    value
}

/// Переждать такт шины ввода-вывода.
///
/// Старые контроллеры (в первую очередь 8259) не успевают принять следующую
/// команду сразу за предыдущей: между записями в их регистры нужна пауза
/// порядка микросекунды. Канонический для PC способ её получить — запись в
/// порт 0x80, который на всех машинах отдан под POST-код и не имеет побочных
/// эффектов; сама запись стоит примерно один цикл шины.
fn io_wait() {
    // SAFETY: порт 0x80 (диагностический POST-код) на PC-совместимых машинах
    // никем не читается, и запись в него ни на что не влияет.
    unsafe { outb(0x80, 0) };
}

/// Результат инструкции `CPUID`.
#[derive(Clone, Copy)]
struct Cpuid {
    eax: u32,
    #[allow(dead_code)] // нужен не всем листам, но выкидывать поле — терять смысл
    ebx: u32,
    ecx: u32,
    edx: u32,
}

/// `CPUID` для листа `leaf` с подлистом `subleaf`.
fn cpuid(leaf: u32, subleaf: u32) -> Cpuid {
    let (eax, ebx, ecx, edx);
    // SAFETY: `cpuid` — инструкция без побочных эффектов, доступная на любом
    // x86-64 и в любом кольце. Единственная тонкость — `RBX`: Rust не отдаёт
    // этот регистр inline-ассемблеру (LLVM держит его как возможный base
    // pointer), поэтому его значение сохраняется в свободный регистр и
    // возвращается на место через `xchg`. Так обходимся без стека, в отличие от
    // варианта с `push rbx`/`pop rbx`.
    unsafe {
        asm!(
            "mov {tmp:r}, rbx",
            "cpuid",
            "xchg {tmp:r}, rbx",
            tmp = out(reg) ebx,
            inlateout("eax") leaf => eax,
            inlateout("ecx") subleaf => ecx,
            lateout("edx") edx,
            options(nomem, nostack, preserves_flags),
        );
    }
    Cpuid { eax, ebx, ecx, edx }
}

/// Чтение MSR.
///
/// # Safety
///
/// Номер регистра должен быть реализован на этом процессоре: чтение
/// несуществующего MSR даёт #GP.
unsafe fn rdmsr(msr: u32) -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: инструкция читает MSR в EDX:EAX, память и стек не затрагивает,
    // флаги не меняет; корректность номера — на вызывающем.
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags),
        );
    }
    (u64::from(high) << 32) | u64::from(low)
}

/// Запись MSR.
///
/// # Safety
///
/// Помимо требований [`rdmsr`]: записываемое значение должно быть допустимым
/// для этого MSR (резервированные биты дают #GP), а изменение — не ломать
/// работающий код. `IA32_EFER` управляет режимом трансляции целиком, а
/// `IA32_APIC_BASE` — местом и режимом работы локального APIC.
/// `IA32_FS_BASE` — база, от которой третье кольцо адресует своё хранилище.
///
/// Ядро сегмент `FS` не использует вовсе, поэтому регистр принадлежит целиком
/// программе. Он один на процессор, а не один на задачу, — значит переставлять
/// его обязано переключение контекста.
const IA32_FS_BASE: u32 = 0xC000_0100;

/// Что записано в `IA32_FS_BASE` на каждом процессоре прямо сейчас.
///
/// Нужно, чтобы не писать MSR на каждом переключении: запись в него стоит на
/// порядок дороже сравнения, а у подавляющего большинства задач база нулевая и
/// не меняется. Кеш по процессору, а не по задаче: регистр принадлежит железу.
///
/// `u64::MAX` — «неизвестно» (20.11): первая запись идёт в MSR всегда, а не
/// сравнивается с нулём, которого в регистре после прошивки может и не быть.
static FS_BASE_NOW: [core::sync::atomic::AtomicU64; crate::smp::MAX_CPUS] =
    [const { core::sync::atomic::AtomicU64::new(u64::MAX) }; crate::smp::MAX_CPUS];

/// CR4.FSGSBASE включён (20.11). Тогда программа меняет базы `FS` и `GS`
/// сама — `wrfsbase`/`wrgsbase`, без `arch_prctl` (Wine — на каждом переходе
/// PE <-> unix, до 900 тыс. вызовов в секунду на игре). Кеши `*_BASE_NOW`
/// при этом не истина: база читается из процессора, а при переключении
/// задачи сохраняется в задачу ([`live_user_bases`]). Ядро `GS` не адресует
/// (заглушка `syscall` меняет базы `swapgs` лишь на две команды и возвращает),
/// так что база, записанная программой, ядру ничего не портит.
static FSGSBASE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Сообщать ли программам `HWCAP2_FSGSBASE` в `AT_HWCAP2` (`fsgsbase on|off`
/// в оболочке — сравнить с путём через `arch_prctl` в одной загрузке).
static FSGSBASE_ADVERTISED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

const CR4_FSGSBASE: u64 = 1 << 16;

/// Включить FSGSBASE на этом процессоре, если он её знает
/// (CPUID.(EAX=7,ECX=0):EBX[0]). Загрузочный решает за всех; проснувшиеся
/// получают `CR4` от трамплина и подтверждают бит [`fsgsbase_secondary`].
pub fn enable_fsgsbase() -> bool {
    if cpuid(0, 0).eax < 7 || cpuid(7, 0).ebx & 1 == 0 {
        return false;
    }
    set_cr4_bits(CR4_FSGSBASE);
    FSGSBASE.store(true, core::sync::atomic::Ordering::Relaxed);
    true
}

/// То же на проснувшемся процессоре: бит обязан быть на всех, иначе задача,
/// переехавшая на процессор без него, получит `#UD` на `wrfsbase`.
pub fn fsgsbase_secondary() {
    if fsgsbase() {
        set_cr4_bits(CR4_FSGSBASE);
    }
}

fn set_cr4_bits(bits: u64) {
    // SAFETY: кольцо ноль; бит объявлен процессором (проверено CPUID), прочие
    // биты `CR4` остаются как были.
    unsafe {
        let mut cr4: u64;
        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
        cr4 |= bits;
        asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack));
    }
}

/// Включён ли FSGSBASE.
#[must_use]
pub fn fsgsbase() -> bool {
    FSGSBASE.load(core::sync::atomic::Ordering::Relaxed)
}

/// `AT_HWCAP2` для вспомогательного вектора программы Linux: бит 1 —
/// `HWCAP2_FSGSBASE` (Wine по нему выбирает `wrfsbase` вместо `arch_prctl`).
#[must_use]
pub fn hwcap2() -> usize {
    if fsgsbase() && FSGSBASE_ADVERTISED.load(core::sync::atomic::Ordering::Relaxed) { 2 } else { 0 }
}

/// Объявлять ли `HWCAP2_FSGSBASE` новым программам; `None` — только узнать.
pub fn fsgsbase_advertised(set: Option<bool>) -> bool {
    if let Some(on) = set {
        FSGSBASE_ADVERTISED.store(on, core::sync::atomic::Ordering::Relaxed);
    }
    FSGSBASE_ADVERTISED.load(core::sync::atomic::Ordering::Relaxed)
}

// Команды FSGSBASE байтами: ассемблер LLVM без `target-feature=+fsgsbase` их
// не принимает. Регистр — всегда RAX (ModRM 0xc0 | (номер << 3)).
fn rdfsbase() -> u64 {
    let value: u64;
    // SAFETY: зовётся только при включённом CR4.FSGSBASE; читает базу `FS`.
    unsafe { asm!(".byte 0xf3, 0x48, 0x0f, 0xae, 0xc0", out("rax") value, options(nomem, nostack, preserves_flags)) };
    value
}

fn rdgsbase() -> u64 {
    let value: u64;
    // SAFETY: как у `rdfsbase`; в ядре в `IA32_GS_BASE` — база программы.
    unsafe { asm!(".byte 0xf3, 0x48, 0x0f, 0xae, 0xc8", out("rax") value, options(nomem, nostack, preserves_flags)) };
    value
}

fn wrfsbase(value: u64) {
    // SAFETY: CR4.FSGSBASE включён; база `FS` ядром не используется.
    unsafe { asm!(".byte 0xf3, 0x48, 0x0f, 0xae, 0xd0", in("rax") value, options(nomem, nostack, preserves_flags)) };
}

fn wrgsbase(value: u64) {
    // SAFETY: CR4.FSGSBASE включён; ядро `GS` не адресует (см. `IA32_GS_BASE`).
    unsafe { asm!(".byte 0xf3, 0x48, 0x0f, 0xae, 0xd8", in("rax") value, options(nomem, nostack, preserves_flags)) };
}

/// Базы `FS` и `GS` программы на этом процессоре прямо сейчас — их
/// переключение задачи кладёт в уходящую задачу, а `ARCH_GET_*` и `clone`
/// читают для текущей (20.11). `None` — база не из MSR (селектор TLS у
/// 32-битного кода Wine) или неизвестна.
#[must_use]
pub fn live_user_bases() -> (Option<u64>, Option<u64>) {
    use core::sync::atomic::Ordering::Relaxed;
    let cpu = crate::smp::cpu();
    let known = |value: u64| (value != u64::MAX).then_some(value);
    // С FSGSBASE база FS — своё состояние, независимое от селектора, как у
    // Linux (`x86_fsgsbase_load`): Wine в WoW64 входит в unix-часть с
    // селектором TEB32 в FS и ставит базу pthread `wrfsbase`. Сохранять её
    // надо и при ненулевом селекторе, иначе после переключения селектор
    // вернул бы базу TEB32, и glibc читал бы мимо (TMNF setup, 20.11:
    // page fault at 0x308).
    let fs = if fsgsbase() {
        Some(rdfsbase())
    } else if user_fs_selector() != 0 {
        None
    } else {
        known(FS_BASE_NOW[cpu].load(Relaxed))
    };
    let gs_selector: u16;
    // SAFETY: чтение сегментного регистра — ни памяти, ни флагов.
    unsafe { asm!("mov {0:x}, gs", out(reg) gs_selector, options(nomem, nostack, preserves_flags)) };
    let gs = if gs_selector != 0 {
        None
    } else if fsgsbase() {
        Some(rdgsbase())
    } else {
        known(GS_BASE_NOW[cpu].load(Relaxed))
    };
    (fs, gs)
}

/// База хранилища потока программы, которая сейчас на этом процессоре
/// (`arch_prctl(ARCH_GET_FS)` программы Linux, фаза 71a).
#[must_use]
pub fn user_tls() -> u64 {
    if fsgsbase() {
        return rdfsbase();
    }
    FS_BASE_NOW[crate::smp::cpu()].load(core::sync::atomic::Ordering::Relaxed)
}

/// Поставить базу хранилища потока, если она отличается от нынешней.
pub fn set_user_tls(base: u64) {
    let cpu = crate::smp::cpu();
    if fsgsbase() {
        // Сравнение — с регистром: программа могла сменить базу сама.
        FS_BASE_NOW[cpu].store(base, core::sync::atomic::Ordering::Relaxed);
        if rdfsbase() != base {
            wrfsbase(base);
        }
        return;
    }
    if FS_BASE_NOW[cpu].swap(base, core::sync::atomic::Ordering::Relaxed) == base {
        return;
    }
    // SAFETY: `IA32_FS_BASE` существует на всяком x86-64; запись в него меняет
    // только базу сегмента `FS`, которым ядро не пользуется.
    unsafe { wrmsr(IA32_FS_BASE, base) };
}

/// Селектор в `FS` прямо сейчас (12.11.2026). Ненулевой он у потока Wine,
/// уходящего в 32-битный код (WoW64): там база `FS` — 32-битный TEB из
/// дескриптора TLS, а не `IA32_FS_BASE`.
#[must_use]
pub fn user_fs_selector() -> u16 {
    let selector: u16;
    // SAFETY: чтение сегментного регистра — ни памяти, ни флагов.
    unsafe { asm!("mov {0:x}, fs", out(reg) selector, options(nomem, nostack, preserves_flags)) };
    selector
}

/// Загрузить селектор в `FS`. База из дескриптора (или — у нулевого — та, что
/// процессор оставит) перекрывает `IA32_FS_BASE`, поэтому кеш его значения
/// сбрасывается: следующая [`set_user_tls`] запишет MSR заново.
fn load_fs_selector(selector: u16) {
    // SAFETY: селектор — нулевой или TLS-запись GDT этого процессора с DPL 3,
    // описанная `set_thread_area`; ядро сегмент `FS` не использует.
    unsafe { asm!("mov fs, {0:x}", in(reg) selector, options(nostack, preserves_flags)) };
    FS_BASE_NOW[crate::smp::cpu()].store(u64::MAX, core::sync::atomic::Ordering::Relaxed);
}

/// Сегменты третьего кольца задачи, которая сейчас получит процессор: её
/// дескрипторы TLS — в GDT этого процессора, затем `FS` — её селектор (с
/// базой из дескриптора) или нулевой с базой `tls` в `IA32_FS_BASE`.
pub fn enter_user_segments(tls: u64, fs_selector: u16, tls_entries: &[u64; 3]) {
    for (slot, descriptor) in tls_entries.iter().enumerate() {
        gdt::set_tls_entry(slot, *descriptor);
    }
    if fs_selector != 0 {
        load_fs_selector(fs_selector);
        // База — та, что была при уходе (см. `live_user_bases`): загрузка
        // селектора поставила базу дескриптора.
        if fsgsbase() {
            wrfsbase(tls);
            FS_BASE_NOW[crate::smp::cpu()].store(tls, core::sync::atomic::Ordering::Relaxed);
        }
        return;
    }
    if user_fs_selector() != 0 {
        load_fs_selector(0);
    }
    set_user_tls(tls);
}

/// Обнулить селектор `FS` исполняющейся задачи — `arch_prctl(ARCH_SET_FS)`,
/// как у Linux: база отныне из `IA32_FS_BASE`.
pub fn clear_fs_selector() {
    if user_fs_selector() != 0 {
        load_fs_selector(0);
    }
}

/// Записать дескриптор TLS `slot` в GDT этого процессора (`set_thread_area`).
pub fn set_tls_entry(slot: usize, descriptor: u64) {
    gdt::set_tls_entry(slot, descriptor);
}

/// Первая запись TLS в GDT (селектор записи `slot` — `(первая + slot) << 3 | 3`).
pub const TLS_ENTRY_MIN: usize = gdt::TLS_ENTRY_MIN;

/// `IA32_GS_BASE` — база `GS` третьего кольца. Ядро `GS` не адресует: заглушка
/// входа `syscall` берёт стек через `swapgs` и тут же меняет базы обратно,
/// так что всё время в ядре в этом MSR лежит база программы. Программы Linux
/// ставят её `arch_prctl(ARCH_SET_GS)` — так Wine держит блок потока Windows
/// (TEB, `gs:[0x30]`), фаза 71j.
const IA32_GS_BASE: u32 = 0xC000_0101;

/// Что записано в `IA32_GS_BASE` на каждом процессоре (как [`FS_BASE_NOW`]).
static GS_BASE_NOW: [core::sync::atomic::AtomicU64; crate::smp::MAX_CPUS] =
    [const { core::sync::atomic::AtomicU64::new(u64::MAX) }; crate::smp::MAX_CPUS];

/// База `GS` программы, которая сейчас на этом процессоре.
#[must_use]
pub fn user_gs() -> u64 {
    if fsgsbase() {
        return rdgsbase();
    }
    GS_BASE_NOW[crate::smp::cpu()].load(core::sync::atomic::Ordering::Relaxed)
}

/// Поставить базу `GS` программы, если она отличается от нынешней.
///
/// Селектор в `GS` (13.11): 32-битный код WoW64 вправе загрузить его сам, и
/// загрузка меняет базу мимо `IA32_GS_BASE`-кеша (QEMU TCG — в ноль). Тогда
/// селектор обнуляется, а база пишется заново: у 64-битной программы Linux
/// селектор `GS` всегда нулевой, база — только из MSR.
pub fn set_user_gs(base: u64) {
    let selector: u16;
    // SAFETY: чтение сегментного регистра — ни памяти, ни флагов.
    unsafe { asm!("mov {0:x}, gs", out(reg) selector, options(nomem, nostack, preserves_flags)) };
    if selector != 0 {
        // SAFETY: нулевой селектор; ядро `GS` не адресует (см. выше).
        unsafe { asm!("mov gs, {0:x}", in(reg) 0u16, options(nostack, preserves_flags)) };
        GS_BASE_NOW[crate::smp::cpu()].store(u64::MAX, core::sync::atomic::Ordering::Relaxed);
    }
    let cpu = crate::smp::cpu();
    if fsgsbase() {
        GS_BASE_NOW[cpu].store(base, core::sync::atomic::Ordering::Relaxed);
        if rdgsbase() != base {
            wrgsbase(base);
        }
        return;
    }
    if GS_BASE_NOW[cpu].swap(base, core::sync::atomic::Ordering::Relaxed) == base {
        return;
    }
    // SAFETY: в ядре (вне двух инструкций заглушки `syscall`, где прерывания
    // запрещены) в `IA32_GS_BASE` лежит база программы — её и меняем.
    unsafe { wrmsr(IA32_GS_BASE, base) };
}

unsafe fn wrmsr(msr: u32, value: u64) {
    // SAFETY: см. контракт функции.
    unsafe {
        asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") value as u32,
            in("edx") (value >> 32) as u32,
            options(nomem, nostack, preserves_flags),
        );
    }
}

// ---------------------------------------------------------------------------
// Конфигурационное пространство PCI через порты
// ---------------------------------------------------------------------------

/// Есть ли на этой платформе доступ к PCI через порты ввода-вывода.
///
/// Есть, и это единственный способ добраться до шины на машине, которая не
/// объявила MCFG. VirtualBox с чипсетом PIIX3 — а это его умолчание — именно
/// такая: ECAM там нет вовсе, и ядро, знающее только его, не видело ни xHCI, ни
/// мыши, ни диска. Устройства при этом были на месте.
pub const HAS_PCI_PORTS: bool = true;

/// Порт адреса и порт данных механизма конфигурации №1.
const PCI_CONFIG_ADDRESS: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;

/// Прочитать двойное слово конфигурационного пространства через порты.
///
/// `address` — уже собранное значение для порта 0xCF8: бит 31 разрешает
/// обращение, дальше идут номера шины, устройства, функции и смещение,
/// выровненное на четыре байта.
///
/// # Safety
///
/// Чтение конфигурационного пространства побочных эффектов не имеет, но
/// вызывающий обязан гарантировать, что между записью адреса и чтением данных
/// никто не влезет с другим адресом — то есть что вызовы не пересекаются.
pub unsafe fn pci_config_read32(address: u32) -> u32 {
    // SAFETY: порты 0xCF8/0xCFC закреплены за конфигурационным механизмом №1 на
    // всех PC-совместимых машинах и больше ничем не заняты.
    unsafe {
        outl(PCI_CONFIG_ADDRESS, address);
        inl(PCI_CONFIG_DATA)
    }
}

/// Записать двойное слово конфигурационного пространства через порты.
///
/// # Safety
///
/// См. [`pci_config_read32`]; запись меняет поведение устройства на шине.
pub unsafe fn pci_config_write32(address: u32, value: u32) {
    // SAFETY: см. выше.
    unsafe {
        outl(PCI_CONFIG_ADDRESS, address);
        outl(PCI_CONFIG_DATA, value);
    }
}

/// Прочитать двойное слово из порта устройства (фаза 68h, VMSVGA).
///
/// # Safety
///
/// Порт обязан принадлежать устройству, найденному на шине (его BAR ввода-
/// вывода), и чтение не должно пересекаться с другим обращением к паре
/// «номер — значение» того же устройства.
pub unsafe fn port_read32(port: u16) -> u32 {
    // SAFETY: контракт функции.
    unsafe { inl(port) }
}

/// Записать двойное слово в порт устройства (фаза 68h, VMSVGA).
///
/// # Safety
///
/// См. [`port_read32`]; запись меняет состояние устройства.
pub unsafe fn port_write32(port: u16, value: u32) {
    // SAFETY: контракт функции.
    unsafe { outl(port, value) }
}

/// Read a port of a device, 1, 2 or 4 bytes wide (13.12, `SYS_DEVICE_PORT`
/// of the Linux driver host).
///
/// # Safety
///
/// As [`port_read32`]: the port lies in an I/O BAR of a device found on the
/// bus, whose driver asked for the access; `width` is 1, 2 or 4.
pub unsafe fn port_read(port: u16, width: usize) -> u32 {
    // SAFETY: contract of the function.
    unsafe {
        match width {
            1 => u32::from(inb(port)),
            2 => u32::from(inw(port)),
            _ => inl(port),
        }
    }
}

/// Write a port of a device, 1, 2 or 4 bytes wide (13.12).
///
/// # Safety
///
/// See [`port_read`]; the write changes the state of the device.
pub unsafe fn port_write(port: u16, width: usize, value: u32) {
    // SAFETY: contract of the function.
    unsafe {
        match width {
            1 => outb(port, value as u8),
            2 => outw(port, value as u16),
            _ => outl(port, value),
        }
    }
}

/// Порты интерфейса Bochs VBE: номер регистра и его значение.
const VBE_INDEX: u16 = 0x1CE;
const VBE_DATA: u16 = 0x1CF;

/// Прочитать регистр Bochs VBE — стандартного VGA QEMU (фаза С6a).
///
/// # Safety
///
/// За портами `0x1CE/0x1CF` обязан стоять адаптер Bochs VBE: на машине без
/// него они могут принадлежать чужому устройству. Пара «номер — значение» не
/// должна пересекаться с другим обращением к тем же портам.
pub unsafe fn vbe_read(index: u16) -> u16 {
    // SAFETY: контракт функции.
    unsafe {
        outw(VBE_INDEX, index);
        inw(VBE_DATA)
    }
}

/// Записать регистр Bochs VBE.
///
/// # Safety
///
/// См. [`vbe_read`]; запись меняет режим экрана.
pub unsafe fn vbe_write(index: u16, value: u16) {
    // SAFETY: контракт функции.
    unsafe {
        outw(VBE_INDEX, index);
        outw(VBE_DATA, value);
    }
}

/// Запись двойного слова в порт.
///
/// # Safety
///
/// См. [`outb`]; ширина обращения обязана совпадать с той, которую объявляет
/// устройство.
unsafe fn outl(port: u16, value: u32) {
    // SAFETY: те же условия, что и в `outb`.
    unsafe {
        asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags));
    }
}

/// Адрес порта в **памяти**. Ноль: на этой платформе UART адресуется портами
/// ввода-вывода, а не памятью, и перепутать его с оперативной памятью нельзя в
/// принципе — пространство ввода-вывода отдельное. Проверка, ради которой
/// константа существует на AArch64 (см. `arch::aarch64::SERIAL_MMIO`), здесь
/// поэтому всегда проходит.
pub const SERIAL_MMIO: u64 = 0;

/// UART 16550, адресуемый через порты ввода-вывода.
pub struct Serial {
    base: u16,
}

impl Serial {
    /// UART, с которого ядро начинает говорить на этой платформе.
    pub const PLATFORM: Self = Self { base: COM1 };
}

/// Завести служебные задачи, которые нужны поднятому вводу.
///
/// На этой архитектуре их нет: и клавиатура, и манипулятор приходят по
/// прерыванию — от i8042 или от контроллера USB, — и опрашивать некого.
/// Функция существует ради общего интерфейса с AArch64, где тачскрин телефона
/// читается опросом.
pub fn spawn_input_services() {}

/// Прокрутить обмен с устройствами, которым нельзя дождаться планировщика.
///
/// На этой архитектуре таких нет. Функция существует ради общего интерфейса с
/// AArch64, где телефон в первые секунды жизни отвечает хосту по USB сам, без
/// планировщика: линии наружу у него нет, и этот кабель — единственный способ
/// узнать, чем кончилась загрузка.
pub fn poll_boot_devices() {}

/// Досказать в журнал то, что стало известно только к концу загрузки.
///
/// На этой архитектуре досказывать нечего: журнал никуда не денется, его можно
/// перечитать в файле serial когда угодно. Функция существует ради общего
/// интерфейса с AArch64, где журнал живёт на экране считаные секунды.
pub fn report_boot_devices() -> bool {
    true
}

/// Запомнить порт, в который ядро говорит сейчас.
///
/// На этой архитектуре запоминать нечего: COM1 закреплён за портом 0x3F8
/// платформой, и другого адреса у консоли не бывает. Функция существует ради
/// общего интерфейса с AArch64, где адрес UART не закреплён ничем и приезжает
/// из ACPI или из дерева устройств.
pub fn remember_serial(_device: &Serial) {}

/// Тот же порт, но без взятия лока, — для печати из обработчика отказа.
#[must_use]
pub fn serial_fallback() -> Serial {
    Serial::PLATFORM
}

impl SerialDevice for Serial {
    fn init(&mut self) {
        let base = self.base;
        // SAFETY: `base` — COM1, стандартный для PC диапазон портов 0x3F8..0x3FF;
        // последовательность соответствует даташиту 16550: запретить прерывания,
        // открыть делитель (DLAB=1), задать скорость, вернуть DLAB=0 вместе с
        // форматом 8N1, включить и очистить FIFO, поднять DTR/RTS/OUT2.
        // Никакое другое устройство в системе эти порты не использует, поэтому
        // записи ни на что больше не влияют.
        // Есть ли тут 16550: черновик хранит записанное, петля возвращает
        // отправленный байт. У отсутствующего порта шина отвечает 0xFF.
        // SAFETY: те же порты COM1; запись в черновик и петля ни на что, кроме
        // самого UART, не влияют.
        let present = unsafe {
            outb(base + REG_SCR, 0x5A);
            let first = inb(base + REG_SCR) == 0x5A;
            outb(base + REG_SCR, 0xA5);
            let second = inb(base + REG_SCR) == 0xA5;
            outb(base + REG_MCR, MCR_LOOPBACK | 0x0E);
            outb(base + REG_DATA, 0xAE);
            let mut echoed = false;
            for _ in 0..1000 {
                if inb(base + REG_LSR) & LSR_DATA_READY != 0 {
                    echoed = inb(base + REG_DATA) == 0xAE;
                    break;
                }
            }
            // Хватает одной из двух: VirtualBox (вывод в файл) петли не
            // изображает, а у отсутствующего порта шина отвечает 0xFF — и
            // черновик, и петля проваливаются вместе.
            (first && second) || echoed
        };
        UART_PRESENT.store(present, core::sync::atomic::Ordering::Relaxed);
        if !present {
            return;
        }
        unsafe {
            outb(base + REG_IER, 0x00);
            outb(base + REG_LCR, LCR_DLAB);
            outb(base + REG_DATA, (BAUD_DIVISOR & 0xFF) as u8);
            outb(base + REG_IER, (BAUD_DIVISOR >> 8) as u8);
            outb(base + REG_LCR, LCR_8N1);
            outb(base + REG_FCR, FCR_ENABLE | FCR_CLEAR_RX | FCR_CLEAR_TX | FCR_TRIGGER_1);
            // 0x0B = DTR | RTS | OUT2. OUT2 нужен, чтобы линия прерывания UART
            // вообще доходила до PIC; прерывания мы не включаем, но состояние
            // порта оставляем каноническим для следующих фаз.
            outb(base + REG_MCR, 0x0B);
        }
    }

    fn write_byte(&mut self, byte: u8) {
        if !serial_present() {
            return;
        }
        let base = self.base;
        let mut spins = 0u32;
        loop {
            // SAFETY: чтение LSR (0x3FD) не имеет побочных эффектов — это
            // регистр состояния, и его опрос является штатным способом дождаться
            // освобождения передатчика.
            let status = unsafe { inb(base + REG_LSR) };
            if status & LSR_THR_EMPTY != 0 {
                break;
            }
            spins += 1;
            if spins >= TX_SPIN_LIMIT {
                return; // порта нет либо он завис — молча теряем байт
            }
        }
        // SAFETY: THR свободен (проверено выше), запись байта в 0x3F8 при DLAB=0
        // отправляет его в линию и ничего больше не затрагивает.
        unsafe { outb(base + REG_DATA, byte) };
    }

    fn try_send(&mut self, bytes: &[u8]) -> usize {
        if !serial_present() {
            return bytes.len();
        }
        let base = self.base;
        // SAFETY: чтение LSR без побочных эффектов (см. `write_byte`).
        if unsafe { inb(base + REG_LSR) } & LSR_THR_EMPTY == 0 {
            return 0;
        }
        // FIFO включено при `init`, и «передатчик пуст» значит пусто всё
        // FIFO — шестнадцать байт ложатся без ожидания.
        let take = bytes.len().min(16);
        for &byte in &bytes[..take] {
            // SAFETY: см. `write_byte`; в пустое FIFO на 16 байт.
            unsafe { outb(base + REG_DATA, byte) };
        }
        take
    }
}

/// Разрешить прерывание по приходу байта на COM1.
///
/// Функция работает с портом напрямую, минуя [`crate::serial`], и это осознанно:
/// тот держит UART под локом ради целостности **вывода**, а приём — независимый
/// путь. Взять тот же лок в обработчике прерывания значило бы уметь ждать
/// освобождения в контексте, в котором ждать нельзя.
///
/// # Safety
///
/// Порт должен быть уже проинициализирован (`DLAB = 0`, иначе запись уйдёт в
/// старший байт делителя и испортит скорость), а вход IRQ 4 — маршрутизирован в
/// вектор с установленным обработчиком.
pub unsafe fn enable_serial_rx() {
    if !serial_present() {
        return;
    }
    // SAFETY: 0x3F9 — регистр разрешения прерываний COM1; условия делегированы
    // вызывающему контрактом функции.
    unsafe { outb(COM1 + REG_IER, IER_DATA_AVAILABLE) };
}

/// Забрать из приёмника COM1 всё, что там есть. Возвращает число байт в `out`.
///
/// Вычитывается весь буфер, а не один байт: FIFO у 16550 глубиной 16, и
/// прерывание выставляется по достижению порога, а не на каждый байт.
///
/// Байты только вынимаются, но не разбираются: разбор кончается пробуждением
/// планировщика, а звать эту функцию приходится в том числе изнутри печати, где
/// планировщик может быть уже занят нами же. Разводит одно с другим
/// [`crate::input::ascii`], там же и разбор.
pub fn drain_serial_rx(out: &mut [u8]) -> usize {
    if !serial_present() {
        return 0;
    }
    let mut taken = 0;
    while taken < out.len() {
        // SAFETY: чтение LSR (0x3FD) — регистр состояния, побочных эффектов не
        // имеет.
        let status = unsafe { inb(COM1 + REG_LSR) };
        // Переполнение приёмника: байт пришёл, когда FIFO было полно, и он
        // потерян безвозвратно. Замечать это обязательно — потерянный байт
        // выглядит как «система не приняла команду», и без счётчика отличить
        // это от неисправности разбора нечем. Ровно так и вышло: команда
        // `kill 11` доходила как `kill`, сценарий падал, и три захода ушли на
        // то, чтобы понять, что виноват не он.
        if status & LSR_OVERRUN != 0 {
            crate::input::ascii::note_overrun();
        }
        if status == 0xFF || status & LSR_DATA_READY == 0 {
            break;
        }
        // SAFETY: байт есть; чтение RBR извлекает его из FIFO — ровно то, что
        // нужно, иначе прерывание никогда не снялось бы.
        out[taken] = unsafe { inb(COM1 + REG_DATA) };
        taken += 1;
    }
    taken
}

/// Остановить процессор до ближайшего прерывания.
///
/// В отличие от [`halt`], прерывания **не** запрещаются: смысл вызова ровно в
/// том, чтобы дождаться одного из них. Вызывать поэтому можно только с
/// разрешёнными прерываниями — иначе процессор остановится навсегда.
///
/// Единственный вызывающий — холостая задача планировщика, которой нечего
/// исполнять до ближайшего события.
pub fn wait_for_interrupt_unless(flag: &core::sync::atomic::AtomicBool) {
    // `cli` до проверки, `sti; hlt` одной парой (20.11): прерывание,
    // пришедшее после проверки, ждёт `sti` и будит `hlt` — пинок не теряется
    // до следующего тика. Без `nomem`: обе вставки — барьер для компилятора.
    // SAFETY: зовёт холостой цикл с разрешёнными прерываниями; на выходе они
    // разрешены снова.
    unsafe { asm!("cli", options(nostack, preserves_flags)) };
    if flag.load(core::sync::atomic::Ordering::SeqCst) {
        // SAFETY: см. выше.
        unsafe { asm!("sti", options(nostack, preserves_flags)) };
        return;
    }
    // SAFETY: см. выше.
    unsafe { asm!("sti", "hlt", options(nostack, preserves_flags)) };
}

/// Остановка до прерывания (см. [`wait_for_interrupt_unless`]).
pub fn wait_for_interrupt() {
    // SAFETY: `hlt` не трогает ни память, ни стек. При разрешённых прерываниях
    // процессор просыпается на первом же из них; при запрещённых остановился бы
    // навсегда, и это записано в контракте функции.
    unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) };
}

/// Остановить процессор навсегда.
///
/// `hlt` переводит ядро в спящее состояние до следующего прерывания, поэтому
/// цикл `cli; hlt` не потребляет ни такта — в отличие от `loop {}`, который
/// крутил бы CPU на 100% и грел хост под QEMU. `cli` обязателен: таблицы
/// прерываний ещё нет, и любое пришедшее прерывание превратилось бы в
/// тройную ошибку с перезагрузкой машины.
pub fn halt() -> ! {
    // SAFETY: возврата из этой функции не предусмотрено, поэтому запрет
    // прерываний ничего не ломает — никакой код после неё не выполнится.
    unsafe { asm!("cli", options(nomem, nostack, preserves_flags)) };
    // Тиков больше не будет: очередь линии дописывается сейчас, иначе
    // последние строки (паника, отказ) остались бы в памяти.
    crate::serial::drain_and_stop_queue();
    loop {
        // SAFETY: `hlt` при запрещённых прерываниях лишь останавливает конвейер;
        // память и стек не затрагиваются.
        unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) };
    }
}

pub use power::{power_off, reboot, reboot_on_key, reboot_on_key_or_after};
