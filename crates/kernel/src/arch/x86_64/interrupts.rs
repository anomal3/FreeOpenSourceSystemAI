//! IDT, заглушки векторов и разбор исключений x86-64.
//!
//! # Почему не `extern "x86-interrupt"`
//!
//! Специальное соглашение о вызове `x86-interrupt` умеет всё, что здесь нужно:
//! оно само сохраняет регистры, само снимает со стека код ошибки и заканчивает
//! функцию через `iretq`. Беда в том, что оно закрыто фичей `abi_x86_interrupt`,
//! а атрибуты `#![feature(...)]` действуют на крейт целиком и объявляются в
//! корне — то есть потребовали бы правки `main.rs`.
//!
//! Второй путь — написать пролог и эпилог самому. С Rust 1.88 для этого не
//! нужно вообще никаких фич: `naked`-функции и `core::arch::naked_asm`
//! стабильны, а `global_asm!` был стабилен и раньше. Взят он, и не только из-за
//! отсутствия feature-флага: ручной пролог даёт то, чего `x86-interrupt` не
//! даёт в принципе, — **единый кадр со всеми регистрами общего назначения**,
//! который можно напечатать при отказе. С `x86-interrupt` обработчик видит
//! только `rip`/`rsp`/`rflags`, а `rax`..`r15` компилятор сохраняет так, как
//! ему удобно, и добраться до них нельзя.
//!
//! # Как устроены заглушки
//!
//! На каждый из 256 векторов ассемблер порождает короткую заглушку. Все они
//! одинакового размера (16 байт), поэтому адрес заглушки вектора `v` — это
//! просто `isr_stub_table + v * 16`, и таблице указателей взяться неоткуда.
//! Заглушка приводит стек к единому виду и уходит в общий пролог:
//!
//! ```text
//!   +--------+ <- RSP на входе в общий пролог
//!   | vector |     номер вектора, положила заглушка
//!   | error  |     код ошибки: свой у 8/10-14/17/21/29/30, ноль у остальных
//!   | rip    |  \
//!   | cs     |   |
//!   | rflags |   |  положил процессор
//!   | rsp    |   |
//!   | ss     |  /
//!   +--------+
//! ```
//!
//! Ноль вместо отсутствующего кода ошибки кладётся именно затем, чтобы кадр был
//! один на все векторы: иначе `TrapFrame` пришлось бы разбирать двумя разными
//! способами, а эпилог — снимать со стека разное число слов.
//!
//! # Чего в прологе намеренно нет
//!
//! Состояния SSE/x87. Ядро собирается под `x86_64-unknown-none`, а этот таргет
//! объявляет `-mmx,-sse,...,+soft-float`: компилятор не порождает ни одной
//! инструкции, работающей с `xmm`/`st(i)`, поэтому сохранять там нечего.
//! Появится пользовательский режим — появится и `fxsave`, но уже при
//! переключении контекста, а не в каждом обработчике.

use super::apic;
use super::gdt::{self, DescriptorTablePointer, KERNEL_CODE_SELECTOR};
use crate::irq::fault::{self, Fault, TrapContext};
use crate::kprintln;
use crate::sync::Racy;
use core::arch::{asm, global_asm};
use core::mem::size_of;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Векторов в таблице. Меньше нельзя: процессор индексирует IDT номером
/// вектора, и отсутствующая запись для вектора, который всё-таки пришёл, — это
/// #GP, а из #GP без обработчика получается двойная ошибка.
const IDT_ENTRIES: usize = 256;

/// Размер одной заглушки. Должен совпадать с `.balign 16` в [`global_asm!`]
/// ниже: адрес заглушки считается умножением, а не берётся из таблицы.
const STUB_STRIDE: usize = 16;

/// Бит `IF` в `RFLAGS` — разрешены ли маскируемые прерывания.
const RFLAGS_IF: u64 = 1 << 9;

// --- Номера векторов ----------------------------------------------------------

const VECTOR_DIVIDE_ERROR: u8 = 0;
const VECTOR_BREAKPOINT: u8 = 3;
const VECTOR_INVALID_OPCODE: u8 = 6;
const VECTOR_DOUBLE_FAULT: u8 = 8;
const VECTOR_GENERAL_PROTECTION: u8 = 13;
const VECTOR_PAGE_FAULT: u8 = 14;

/// Первый вектор, свободный от архитектурных исключений. 0..31 зарезервированы
/// Intel, и назначать их устройствам нельзя.
const VECTOR_FIRST_EXTERNAL: u8 = 32;

/// Обработчики векторов MSI: по одному на вектор диапазона, ноль — свободен.
///
/// Атомики с указателем на функцию, а не замок со списком: таблица читается из
/// обработчика прерывания, и замок там — это остановленная машина, если он
/// окажется занят. Записывается она один раз на устройство, при поднятии
/// драйвера, и после этого только читается.
static MSI_HANDLERS: [AtomicUsize; apic::MSI_VECTORS] =
    [const { AtomicUsize::new(0) }; apic::MSI_VECTORS];

/// Обработчики линий `INTx`. Одна ячейка — одна линия, а не одно устройство:
/// кого именно звать на разделяемой линии, решает [`crate::irq::routing`].
static INTX_HANDLERS: [AtomicUsize; apic::INTX_VECTORS] =
    [const { AtomicUsize::new(0) }; apic::INTX_VECTORS];

// --- Биты кода ошибки #PF -----------------------------------------------------
//
// SDM, Vol. 3A, 4.7. Значение бита `P` инвертировано относительно интуиции:
// единица означает, что страница **есть**, а отказ произошёл по правам.

/// `P` — страница присутствует, значит отказ по правам, а не по отсутствию.
const PF_PRESENT: u64 = 1 << 0;
/// `W/R` — обращение было записью.
const PF_WRITE: u64 = 1 << 1;
/// `U/S` — обращение из пользовательского режима.
const PF_USER: u64 = 1 << 2;
/// `RSVD` — в записи таблицы страниц установлен зарезервированный бит.
const PF_RESERVED: u64 = 1 << 3;
/// `I/D` — отказ произошёл при выборке инструкции.
const PF_INSTRUCTION_FETCH: u64 = 1 << 4;

// --- Биты дескриптора вектора -------------------------------------------------

/// Тип «64-битные ворота прерывания».
///
/// Отличие от ворот ловушки (0xF) ровно одно и ровно то, что нужно: при входе
/// процессор сбрасывает `IF`. Обработчик исполняется с запрещёнными
/// прерываниями и не может быть прерван сам собой — а значит стек не растёт
/// неограниченно, и `crate::irq::on_timer_tick` выполняется без гонки.
const GATE_TYPE_INTERRUPT: u8 = 0xE;
/// Тип «64-битные ворота ловушки»: отличаются от ворот прерывания тем, что
/// `IF` при входе не сбрасывается.
const GATE_TYPE_TRAP: u8 = 0xF;
/// `DPL = 3` — воротами можно воспользоваться из третьего кольца.
const GATE_DPL3: u8 = 3 << 5;
/// `P` — дескриптор валиден.
const GATE_PRESENT: u8 = 1 << 7;

/// Вектор системного вызова.
///
/// 0x80 — тот же номер, что традиционно занимает системный вызов на x86: ему
/// не соответствует никакое исключение, и он лежит вне диапазона, который ядро
/// раздаёт контроллеру прерываний.
pub const VECTOR_SYSCALL: u8 = 0x80;

/// Номер «вектора» в кадре, сложенном входом `syscall` программы Linux (фаза
/// 71a). Шире байта нарочно: настоящий вектор так выглядеть не может, и
/// `dispatch` узнаёт вызов Linux раньше, чем отрежет номер до байта.
const LINUX_SYSCALL_MARK: u64 = 0x100;

/// Linux calls run with interrupts on (hw-log14, 21.11.2026); `lxirq off`
/// keeps them off for the whole call, as before - for A/B on one image.
pub static LINUX_SYSCALL_IRQS: AtomicBool = AtomicBool::new(true);

/// MSR входа `syscall` (SDM, Vol. 3A, 5.8.8).
const IA32_EFER: u32 = 0xC000_0080;
const IA32_STAR: u32 = 0xC000_0081;
const IA32_LSTAR: u32 = 0xC000_0082;
const IA32_FMASK: u32 = 0xC000_0084;
const IA32_KERNEL_GS_BASE: u32 = 0xC000_0102;
/// `EFER.SCE` — разрешить `syscall`/`sysret`.
const EFER_SCE: u64 = 1 << 0;
/// Флаги, которые `syscall` снимает при входе: TF, DF, IF, IOPL, AC, NT — как у
/// Linux. Главное здесь IF: до того как стек сменён, прерывание пришло бы на
/// стек программы.
const SYSCALL_FMASK: u64 = 0x47700;

/// Разрешить инструкцию `syscall` на этом процессоре (фаза 71a).
///
/// Родные программы входят в ядро `int 0x80`; `syscall` исполняют программы
/// Linux — по этому ядро и отличает одних от других, без признака у задачи.
/// Заглушка (`x86_linux_syscall_entry`) меняет стек сама: процессор при
/// `syscall` стек не трогает. Стек ядра она берёт из `RSP0` TSS этого
/// процессора — адрес TSS лежит в `KERNEL_GS_BASE`, и `swapgs` делает его
/// доступным на две инструкции. `GS` в остальном ядро не использует, а у
/// программы его база возвращается на место тут же.
///
/// # Safety
///
/// На процессоре `cpu`, после загрузки его TSS.
pub unsafe fn enable_linux_syscall(cpu: usize) {
    unsafe extern "C" {
        fn x86_linux_syscall_entry();
    }
    // `STAR`: селекторы ядра для входа (CS = 0x08, SS = 0x10) и база
    // пользовательских для `sysret` (SS = база + 8, CS = база + 16) — GDT
    // разложена именно так: данные пользователя перед кодом.
    let user_base = u64::from(gdt::USER_DATA_SELECTOR) - 8;
    let star = (user_base << 48) | (u64::from(KERNEL_CODE_SELECTOR) << 32);
    // SAFETY: запись архитектурных MSR этого процессора; `EFER` читается и
    // дописывается, остальные биты (LME, NXE) не трогаются.
    unsafe {
        super::wrmsr(IA32_STAR, star);
        super::wrmsr(IA32_LSTAR, x86_linux_syscall_entry as *const () as usize as u64);
        super::wrmsr(IA32_FMASK, SYSCALL_FMASK);
        super::wrmsr(IA32_KERNEL_GS_BASE, gdt::tss_address(cpu));
        super::wrmsr(IA32_EFER, super::rdmsr(IA32_EFER) | EFER_SCE);
    }
}

/// Одна запись IDT (SDM, Vol. 3A, 6.14.1).
///
/// Адрес обработчика разрезан на три куска — наследие 32-битного формата, в
/// который 64-битное смещение просто не помещалось.
#[repr(C)]
#[derive(Clone, Copy)]
struct GateDescriptor {
    offset_low: u16,
    selector: u16,
    /// Биты 0..2 — номер IST, остальные нули.
    ist: u8,
    /// `P`, `DPL`, тип.
    flags: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

const _: () = assert!(size_of::<GateDescriptor>() == 16);

impl GateDescriptor {
    /// Пустая запись: `P = 0`. Обращение к такому вектору даёт #GP, что честнее
    /// прыжка по нулевому адресу.
    const MISSING: Self = Self {
        offset_low: 0,
        selector: 0,
        ist: 0,
        flags: 0,
        offset_mid: 0,
        offset_high: 0,
        reserved: 0,
    };

    /// Ворота системного вызова: доступны из третьего кольца и **не** гасят
    /// прерывания.
    ///
    /// `DPL = 3` — иначе `int 0x80` из программы дал бы #GP: процессор
    /// сравнивает уровень вызывающего с уровнем ворот, а не с уровнем
    /// обработчика.
    ///
    /// Ворота ловушки, а не прерывания, — и это не мелочь. Системный вызов
    /// может печатать в окно, то есть работать миллисекунды; с закрытыми
    /// прерываниями на это время встал бы таймер, а с ним и всё, что от него
    /// зависит. Вложенности бояться нечего: программа в это время не
    /// исполняется и второй `int 0x80` устроить некому.
    fn syscall(handler: usize) -> Self {
        let mut gate = Self::new(handler, 0);
        gate.flags = GATE_PRESENT | GATE_DPL3 | GATE_TYPE_TRAP;
        gate
    }

    fn new(handler: usize, ist: u8) -> Self {
        let handler = handler as u64;
        Self {
            offset_low: handler as u16,
            selector: KERNEL_CODE_SELECTOR,
            ist: ist & 0b111,
            flags: GATE_PRESENT | GATE_TYPE_INTERRUPT,
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            reserved: 0,
        }
    }
}

/// Выравнивание на 16 — рекомендация SDM: так дескриптор не пересекает границу
/// строки кеша, а доставка прерывания не платит за лишнее чтение.
#[repr(C, align(16))]
struct Idt([GateDescriptor; IDT_ENTRIES]);

static IDT: Racy<Idt> = Racy::new(Idt([GateDescriptor::MISSING; IDT_ENTRIES]));

// --- Кадр прерывания ----------------------------------------------------------

/// Всё, что общий пролог кладёт на стек, в порядке возрастания адресов.
///
/// Порядок полей обязан совпадать с порядком `push` в [`global_asm!`] ниже,
/// прочитанным задом наперёд: первый `push` оказывается по старшему адресу.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    /// Номер вектора, положенный заглушкой.
    pub vector: u64,
    /// Код ошибки: свой у части исключений, ноль у остальных.
    pub error: u64,
    // Дальше — то, что положил процессор.
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

global_asm!(
    // Отдельная секция вида `.text.*` попадает в `.text` при линковке по
    // умолчанию, то есть получает права R+X от `map_kernel_image`.
    ".pushsection .text.isr, \"ax\", @progbits",
    ".balign 16",

    // --- общий пролог и эпилог ---
    //
    // Выравнивание стека: при входе в исключение процессор округляет RSP вниз
    // до 16, затем кладёт 5 слов (40 байт), заглушка добавляет ещё 2 (16), а
    // пролог — 15 регистров (120). Итого 176 байт, кратно 16, — ровно то, чего
    // System V требует от RSP в точке `call`.
    "isr_common:",
    "push rax",
    "push rbx",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push rbp",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    // System V требует DF = 0 на входе в функцию, а прерванный код мог оставить
    // флаг взведённым.
    "cld",
    "mov rdi, rsp",
    "call {dispatch}",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    "pop rax",
    // Снять номер вектора и код ошибки: `iretq` о них не знает и ожидает, что
    // на вершине лежит `rip`.
    "add rsp, 16",
    "iretq",

    // --- таблица заглушек ---
    ".balign 16",
    ".globl isr_stub_table",
    ".hidden isr_stub_table",
    "isr_stub_table:",
    ".set isr_vector, 0",
    ".rept 256",
    ".balign 16",
    // Код ошибки процессор кладёт сам только у #DF, #TS, #NP, #SS, #GP, #PF,
    // #AC, #CP, #HV и #VC. Для остальных векторов его подменяет ноль, чтобы
    // кадр был одинаковым.
    ".if (isr_vector != 8) && (isr_vector != 10) && (isr_vector != 11) && (isr_vector != 12) && (isr_vector != 13) && (isr_vector != 14) && (isr_vector != 17) && (isr_vector != 21) && (isr_vector != 29) && (isr_vector != 30)",
    "push 0",
    ".endif",
    "push isr_vector",
    "jmp isr_common",
    ".set isr_vector, isr_vector + 1",
    ".endr",

    // --- вход `syscall` программы Linux (фаза 71a) ---
    //
    // Процессор положил RIP в RCX, RFLAGS в R11 и снял IF; стек — всё ещё
    // программы. Здесь складывается тот же кадр, что у `int 0x80` из третьего
    // кольца (SS, RSP, RFLAGS, CS, RIP, код ошибки, «вектор»), и дальше путь
    // общий — `isr_common`, `dispatch`, `iretq`. Стек ядра — `RSP0` из TSS
    // (смещение 4), место для RSP программы на два слова — неиспользуемый
    // `RSP2` (смещение 20); TSS этого процессора — в `KERNEL_GS_BASE`.
    ".balign 16",
    ".globl x86_linux_syscall_entry",
    ".hidden x86_linux_syscall_entry",
    "x86_linux_syscall_entry:",
    "swapgs",
    "mov qword ptr gs:[20], rsp",
    "mov rsp, qword ptr gs:[4]",
    "push {user_ss}",
    "push qword ptr gs:[20]",
    "swapgs",
    "push r11",
    "push {user_cs}",
    "push rcx",
    "push 0",
    "push {linux_mark}",
    "jmp isr_common",
    ".popsection",
    dispatch = sym dispatch,
    user_ss = const gdt::USER_DATA_SELECTOR as u64,
    user_cs = const gdt::USER_CODE_SELECTOR as u64,
    linux_mark = const LINUX_SYSCALL_MARK,
);

unsafe extern "C" {
    /// Начало таблицы заглушек. Тип `[u8; 0]` — способ получить адрес символа,
    /// не обещая, что по нему что-то можно прочитать.
    #[link_name = "isr_stub_table"]
    static ISR_STUB_TABLE: [u8; 0];
}

/// Адрес заглушки вектора.
fn stub(vector: u8) -> usize {
    let base = (&raw const ISR_STUB_TABLE).cast::<u8>() as usize;
    base + usize::from(vector) * STUB_STRIDE
}

// --- Разбор исключений --------------------------------------------------------

/// Мнемоника и человекочитаемое имя вектора.
///
/// [`crate::irq::fault`] печатает только то, что умеет объяснить арх-независимо;
/// имя вектора добавляет к этому конкретику, ради которой иначе пришлось бы
/// лезть в SDM.
fn vector_name(vector: u8) -> &'static str {
    match vector {
        0 => "#DE divide error",
        1 => "#DB debug",
        2 => "NMI",
        3 => "#BP breakpoint",
        4 => "#OF overflow",
        5 => "#BR bound range exceeded",
        6 => "#UD invalid opcode",
        7 => "#NM device not available",
        8 => "#DF double fault",
        10 => "#TS invalid TSS",
        11 => "#NP segment not present",
        12 => "#SS stack-segment fault",
        13 => "#GP general protection fault",
        14 => "#PF page fault",
        16 => "#MF x87 floating-point error",
        17 => "#AC alignment check",
        18 => "#MC machine check",
        19 => "#XM SIMD floating-point error",
        20 => "#VE virtualization exception",
        21 => "#CP control protection exception",
        VECTOR_FIRST_EXTERNAL..=u8::MAX => "external interrupt",
        _ => "reserved vector",
    }
}

/// Точка, в которую приходят все 256 векторов.
///
/// Единственный вызывающий — `isr_common` из [`global_asm!`] выше; из Rust эту
/// функцию не зовёт никто, и ABI у неё `extern "C"` именно поэтому.
/// How many #NM the kernel absorbed (see `dispatch`).
static NM_SEEN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

extern "C" fn dispatch(frame: *mut TrapFrame) {
    // SAFETY: `isr_common` кладёт в RDI собственный RSP сразу после того, как
    // уложил на стек весь кадр в раскладке `TrapFrame`. Кадр живёт до `iretq`,
    // то есть заведомо дольше этой функции, и никакой другой ссылки на него в
    // это время не существует: обработчик исполняется с `IF = 0` (ворота
    // прерывания), а ядро однопоточно.
    let frame = unsafe { &mut *frame };
    // Маска — страховка от кодирования: `push imm8` знакорасширяет операнд до
    // 64 бит, и стоит ассемблеру выбрать эту форму для вектора больше 127, как
    // на стеке окажется 0xFFFF_FFFF_FFFF_FF80 вместо 0x80. Сейчас он выбирает
    // `push imm32` и такого не происходит, но зависеть от этого выбора не
    // хочется: номер вектора по определению не шире байта.
    // Вызов программы Linux (фаза 71a) — до маски: его «вектор» шире байта.
    if frame.vector == LINUX_SYSCALL_MARK {
        // Interrupts on for the whole call (hw-log14, 21.11.2026), like Linux
        // and like our own `int 0x80` (a trap gate): `syscall` masks IF only
        // so that nothing lands on the program's stack, and the entry stub has
        // already switched to this task's kernel stack and put GS back. Until
        // now a Linux call ran start to end with IF = 0 - a 2 ms read from
        // the stick or a long ioctl/mprotect left the CPU deaf to TLB flush
        // IPIs and to the timer, and D2R's 16 threads stalled 7-16 ms in
        // shootdowns waiting for it. The handlers are the native ones (run
        // with IF = 1 for native programs) plus the Linux layer, which holds
        // no `Racy` state and pins per-CPU work with `without_interrupts` or
        // the scheduler lock. Off again before the epilogue: `iretq` takes
        // IF from the saved user RFLAGS. `lxirq off` - the old way (A/B).
        if LINUX_SYSCALL_IRQS.load(Ordering::Relaxed) {
            enable();
        }
        // SAFETY: кадр сложен входом `syscall` из третьего кольца, то есть
        // `enter_user` исполняется и вернуться есть куда.
        unsafe { crate::linux::syscall(frame) };
        // SAFETY: см. тот же вызов у родного системного вызова ниже.
        unsafe { crate::user::check_kill() };
        disable();
        return;
    }
    let vector = (frame.vector & 0xFF) as u8;

    // #NM (11.12, ThinkPad P52): the kernel never uses lazy FPU switching, so
    // a #NM means CR0.TS/EM got set behind its back (the firmware). Print CR0
    // and CR4 so the cause is on the screen, clear TS/EM and retry the
    // instruction instead of halting.
    if vector == 7 {
        let (cr0, cr4): (u64, u64);
        // SAFETY: ring 0; only the FPU bits of CR0 change.
        unsafe {
            core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
            core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
            let fixed = (cr0 & !((1u64 << 2) | (1u64 << 3))) | 2;
            core::arch::asm!("mov cr0, {}", in(reg) fixed, options(nomem, nostack));
        }
        let count = NM_SEEN.fetch_add(1, Ordering::Relaxed);
        if count < 4 {
            kprintln!("  fpu         : #NM at {:#x}: cr0 {cr0:#x} (TS {}, EM {}), cr4 {cr4:#x} - TS/EM cleared, retrying", frame.rip, (cr0 >> 3) & 1, (cr0 >> 2) & 1);
        }
        if cr0 & ((1 << 2) | (1 << 3)) != 0 || count < 16 {
            return;
        }
    }

    // Системный вызов разбирается до всего остального: его номер лежит выше
    // границы внешних прерываний, и попав в ветку ниже, он был бы подтверждён
    // как чужое прерывание контроллера.
    // `int 0x80` программы Linux — системный вызов i386 (12.11.2026): Wine в
    // режиме WoW64 так заводит 32-битный `FS` (`set_thread_area`). Родной ABI
    // `int 0x80` ей не положен.
    if vector == VECTOR_SYSCALL && crate::user::current_is_linux() {
        frame.rax = crate::linux::i386_syscall(frame) as i32 as u32 as u64;
        // SAFETY: как у родного системного вызова ниже.
        unsafe { crate::user::check_kill() };
        return;
    }
    if vector == VECTOR_SYSCALL && frame.rax as usize == user_abi::SYS_SIGRETURN {
        // Выход из обработчика отказа родной программы: регистры — из её
        // `ucontext`, а не ответ системного вызова в `rax`.
        crate::linux::signal::sigreturn(frame);
        // SAFETY: как у системного вызова ниже.
        unsafe { crate::user::check_kill() };
        return;
    }
    if vector == VECTOR_SYSCALL {
        // SAFETY: ловушка пришла из пользовательского режима, то есть
        // `enter_user` действительно исполняется и вернуться есть куда.
        let result = unsafe {
            crate::user::syscall::handle(
                frame.rax as usize,
                frame.rdi as usize,
                frame.rsi as usize,
                frame.rdx as usize,
            )
        };
        frame.rax = result as u64;
        // Сигнал родной программе (22.12, `SYS_SIGCTL`: себе, соседнему
        // потоку, снятая блокировка) — на выходе из вызова, как у Linux.
        crate::linux::signal::deliver(frame);
        // Снятие программы проверяется и здесь, а не только на возврате из
        // внешнего прерывания. Разница видна на службе, которая спит по
        // полминуты: разбудить её `kill` теперь умеет (см.
        // [`crate::sched::wake`]), но проснувшаяся тратит на пользовательский
        // код десяток инструкций между двумя системными вызовами — и попасть в
        // это окно тиком таймера почти невозможно. Без этой строки `kill`
        // спящей службы срабатывал только к концу её сна.
        //
        // SAFETY: ловушка пришла из третьего кольца, то есть кадр `enter_user`
        // на стеке этой задачи цел; ни лока, ни начатой работы обработчик
        // системного вызова за собой не оставляет.
        unsafe { crate::user::check_kill() };
        return;
    }

    // Исключение в пользовательском коде снимает программу, а не машину. Этим
    // третье кольцо и отличается от нулевого: до его появления любое обращение
    // по нулевому адресу означало остановку машины.
    //
    // Проверяются оба условия сразу. Младшие два бита `CS` — уровень привилегий
    // прерванного кода, но сами по себе они ничего не доказывают: испорченный
    // кадр может содержать что угодно. Второе условие — что программа
    // действительно запущена, и только вместе они дают право уйти обратно в
    // ядро по сохранённому стеку.
    if vector < VECTOR_FIRST_EXTERNAL && frame.cs & 3 == 3 && crate::user::is_running() {
        let addr = if vector == VECTOR_PAGE_FAULT { read_cr2() } else { 0 };

        if vector == VECTOR_PAGE_FAULT {
            // Прерывания открываются до первого обращения к файловой системе, и
            // это обязательное условие, а не оптимизация: путь чтения берёт
            // засыпающие мьютексы, а засыпание с закрытым `IF` — это
            // переключение задач, которого никто не ждёт. Прерванный код —
            // третье кольцо, то есть `IF` у него был поднят; возвращаем как
            // было. Кадр лежит на стеке этой задачи (с фазы 41 #PF не на IST),
            // поэтому вытеснение здесь так же безопасно, как в системном
            // вызове, — тот и так исполняется с открытыми прерываниями.
            //
            // Восстанавливается ровно то состояние, в котором исполнялась
            // прерванная программа, и ни одного `SpinLock` этот путь не держит:
            // он пришёл прямо из третьего кольца.
            enable();

            let error = frame.error;
            // Выборка инструкции отличается от чтения с фазы 59: по ней
            // переключается память кода.
            let access = if error & PF_INSTRUCTION_FETCH != 0 {
                crate::user::Touch::Execute
            } else if error & PF_WRITE != 0 {
                crate::user::Touch::Write
            } else {
                crate::user::Touch::Read
            };
            if crate::user::fault_in(addr, access, error & PF_PRESENT != 0) {
                // Отображение достроено. Возврат из `dispatch` доходит до
                // `iretq`, и отказавшая инструкция повторяется — теперь удачно.
                return;
            }
        }

        // Программа Linux со своим обработчиком получает сигнал, как у Linux
        // (`SIGSEGV`, `SIGFPE`, `SIGILL`…): на этом держится Java. Возврат
        // отсюда войдёт в обработчик.
        if crate::linux::signal::deliver_fault(frame, vector, addr) {
            return;
        }

        // SAFETY: `is_running` подтвердил, что кадр `enter_user` на стеке ядра
        // цел.
        unsafe { crate::user::faulted(vector_name(vector), frame.rip as usize, addr) };
    }

    // Внешние прерывания и исключения разведены по разным `match` не ради
    // красоты: у них разный смысл по умолчанию. Неизвестное исключение — отказ,
    // после которого продолжать нельзя; неизвестное внешнее прерывание —
    // недоразумение, которое достаточно подтвердить и забыть.
    if vector >= VECTOR_FIRST_EXTERNAL {
        match vector {
            apic::VECTOR_TIMER => {
                // A one-shot of a fine sleeper (hrsleep) or the regular tick;
                // the one-shot runs the tick's work only when it is owed.
                let short = apic::timer_fired();
                if crate::sched::hrsleep::on_timer_interrupt(short) {
                    crate::irq::on_timer_tick();
                }
                apic::eoi();
            }
            // Клавиатура и приём по UART: оба обработчика вычитывают устройство
            // до конца и только потом подтверждают прерывание. Обратный порядок
            // (EOI, затем чтение) на доставке по фронту потерял бы байты,
            // пришедшие в промежутке, — а с ними и нажатия.
            // Клавиатура и мышь PS/2 делят один буфер контроллера: чей байт —
            // говорит бит состояния, поэтому обработчик у них общий.
            apic::VECTOR_KEYBOARD | apic::VECTOR_PS2_MOUSE => {
                super::i8042::on_interrupt();
                apic::eoi();
            }
            apic::VECTOR_SERIAL => {
                // Только вынуть из FIFO. Разбор — на возврате из ловушки
                // (`irq::on_trap_return`), потому что он будит планировщик, а
                // здесь прерывание ещё не подтверждено.
                crate::input::ascii::take();
                apic::eoi();
            }
            // MSI от устройства. Обработчик подтверждает прерывание у самого
            // устройства и будит его задачу — разбор колец делает она. Держать
            // разбор здесь было бы можно, но он занимает сотни микросекунд с
            // запрещёнными прерываниями, а прерывания на то и заведены, чтобы
            // их не запрещать.
            vector
                if vector >= apic::VECTOR_MSI_FIRST
                    && usize::from(vector - apic::VECTOR_MSI_FIRST) < apic::MSI_VECTORS =>
            {
                let index = usize::from(vector - apic::VECTOR_MSI_FIRST);
                let handler = MSI_HANDLERS[index].load(Ordering::Acquire);
                if handler != 0 {
                    // SAFETY: в таблице лежат только указатели на `fn()`,
                    // положенные `alloc_msi`; ноль означает пустую ячейку и
                    // отсеян выше. Функция объявлена `extern "Rust" fn()`, то
                    // есть без аргументов и без возвращаемого значения.
                    let handler: fn() = unsafe { core::mem::transmute(handler) };
                    handler();
                } else {
                    // Вектор из диапазона без обработчика — не «не бывает», а
                    // «устройство пишет туда, откуда драйвер уже ушёл».
                    // Подтвердить всё равно обязательно: без EOI APIC не
                    // доставит ничего следующего.
                    kprintln!("interrupts: MSI vector {vector:#04x} has no handler");
                }
                apic::eoi();
            }
            // Линия `INTx` от устройства PCI. От MSI отличается тем, что она
            // уровневая и общая: обработчик обязан снять признак у своего
            // устройства **до** подтверждения, иначе I/O APIC доставит то же
            // самое прерывание снова, и так без конца.
            vector
                if vector >= apic::VECTOR_INTX_FIRST
                    && usize::from(vector - apic::VECTOR_INTX_FIRST) < apic::INTX_VECTORS =>
            {
                let index = usize::from(vector - apic::VECTOR_INTX_FIRST);
                let handler = INTX_HANDLERS[index].load(Ordering::Acquire);
                if handler != 0 {
                    // SAFETY: в таблице лежат только указатели на `fn()`,
                    // положенные `route_line`; ноль означает пустую ячейку и
                    // отсеян выше.
                    let handler: fn() = unsafe { core::mem::transmute(handler) };
                    handler();
                } else {
                    kprintln!("interrupts: INTx vector {vector:#04x} has no handler");
                }
                apic::eoi();
            }
            // Событие ACPI: кнопка питания. Обработчик снимает признак у
            // чипсета и поднимает просьбу — гасит систему задача. Признак
            // обязан быть снят **до** EOI: вход заведён по уровню, и
            // подтверждение при всё ещё выставленном признаке вернуло бы то же
            // прерывание немедленно и навсегда.
            apic::VECTOR_SCI => {
                super::power::on_event();
                apic::eoi();
            }
            // Соседний процессор просит остановиться: паника, отказ или
            // выключение. Подтверждать нечего — процессор сюда не вернётся.
            apic::VECTOR_IPI_STOP => crate::smp::on_stop(),
            // Соседний процессор снял страницы многопоточной программы или
            // поменял им права и ждёт, пока все сбросят трансляции (фаза 56).
            apic::VECTOR_IPI_FLUSH => {
                super::smp::on_flush_interrupt();
                apic::eoi();
            }
            // Пинок планировщика (P9): работы здесь нет — после `hlt`
            // холостой цикл сам возьмёт готовую задачу.
            apic::VECTOR_IPI_KICK => {
                super::smp::on_kick();
                apic::eoi();
            }
            // Спурьёзное прерывание — способ APIC сказать «я собирался что-то
            // доставить, но передумал». Единственная особенность: EOI на него
            // посылать нельзя, иначе будет подтверждён чужой, ещё не
            // обработанный вектор.
            apic::VECTOR_SPURIOUS => {}
            _ => {
                // Молча проглотить нельзя: без EOI локальный APIC не доставит
                // ничего следующего, включая тик таймера.
                kprintln!("interrupts: unexpected external vector {vector:#04x}, acknowledged");
                apic::eoi();
            }
        }
        // Снятие программы и вытеснение — здесь и только здесь. EOI уже
        // отправлен всеми ветками выше, то есть локальный APIC снял бит ISR и
        // снова пропускает прерывания этого приоритета; уйди мы в другую задачу
        // раньше, она работала бы с закрытым таймером и вытеснить её было бы
        // нечем.
        //
        // Кадр прерывания остаётся на стеке этой задачи: вернуться в
        // прерванный код она сможет когда угодно потом, хоть из совсем другого
        // места ядра.
        //
        // Младшие два бита `CS` — уровень привилегий прерванного кода. Здесь их
        // достаточно самих по себе, в отличие от разбора отказов выше: там от
        // ответа зависело, куда уходить управлению, а здесь — только будет ли
        // задана вторая проверка, и та спрашивает у `user` ещё раз.
        crate::irq::on_trap_return(frame.cs & 3 == 3);
        // Сигнал программе Linux посреди её кода (12.11): поток, который не
        // входит в ядро, иначе не получил бы его никогда.
        if frame.cs & 3 == 3 {
            crate::linux::signal::deliver_async(frame);
        }
        return;
    }

    // Отказ страницы ядра по адресу программы (фаза 71h, переделано
    // 20.11.2026) — см. [`kernel_user_fault`].
    if vector == VECTOR_PAGE_FAULT && frame.cs & 3 == 0 && kernel_user_fault(frame) {
        return;
    }

    // Чтение MSR датчиков (`sensors::read_msr`): регистра нет - не авария,
    // чтение возвращает «нет данных».
    if vector == VECTOR_GENERAL_PROTECTION && frame.cs & 3 == 0 {
        if let Some(fixup) = super::sensors::msr_fixup(frame.rip) {
            frame.rip = fixup;
            return;
        }
    }

    match vector {
        VECTOR_PAGE_FAULT => page_fault(frame),
        VECTOR_BREAKPOINT => breakpoint(frame),
        VECTOR_DIVIDE_ERROR => fatal(frame, Fault::DivideByZero),
        VECTOR_INVALID_OPCODE => fatal(frame, Fault::InvalidOpcode),
        VECTOR_DOUBLE_FAULT => fatal(frame, Fault::DoubleFault),
        VECTOR_GENERAL_PROTECTION => general_protection(frame),
        _ => fatal(frame, Fault::Other(u64::from(vector))),
    }
}

// --- Обращения ядра к памяти программы (20.11.2026) ---------------------------
//
// Ядро проверяет буфер программы (`space::user_can`) и потом пишет в него
// своими правами. Между проверкой и записью соседний поток программы вправе
// сделать что угодно: `fork` (страница стала разделённой «только на чтение» —
// сбой TrackMania 20.11: запись `revents` в `linux::poll::wait`), `munmap`,
// `mprotect`. Проверять ещё раз бесполезно — сосед идёт параллельно. Поэтому,
// как у Linux, отказ ядра по адресу программы разбирается тем же путём, что
// отказ самой программы (копия при записи, подкачка, ленивая страница), а
// неразрешимый — если он пришёл из [`user_copy`] — возвращается ей ответом
// «не скопировано» (таблица исключений Linux, здесь из одной команды).

global_asm!(
    ".pushsection .text.uaccess, \"ax\", @progbits",
    ".balign 16",
    ".globl fossai_user_copy",
    ".hidden fossai_user_copy",
    // RDI — куда, RSI — откуда, RDX — сколько; RAX — сколько НЕ скопировано.
    // `rep movsb` прерываем и продолжаем: при отказе RCX — остаток, RSI/RDI —
    // где остановились. DF = 0 у ядра всегда (`cld` в `isr_common`).
    "fossai_user_copy:",
    "mov rcx, rdx",
    ".globl fossai_user_copy_insn",
    ".hidden fossai_user_copy_insn",
    "fossai_user_copy_insn:",
    "rep movsb",
    "xor eax, eax",
    "ret",
    ".globl fossai_user_copy_fixup",
    ".hidden fossai_user_copy_fixup",
    "fossai_user_copy_fixup:",
    "mov rax, rcx",
    "ret",
    ".popsection",
);

unsafe extern "C" {
    fn fossai_user_copy(dst: *mut u8, src: *const u8, len: usize) -> usize;
    #[link_name = "fossai_user_copy_insn"]
    static USER_COPY_INSN: [u8; 0];
    #[link_name = "fossai_user_copy_fixup"]
    static USER_COPY_FIXUP: [u8; 0];
}

/// Скопировать `len` байт между ядром и памятью программы, пережив отказ
/// страницы: отказ разбирается как у программы ([`kernel_user_fault`]), а
/// неразрешимый обрывает копирование. Ответ — сколько байт **не**
/// скопировано (0 — всё).
///
/// # Safety
///
/// Сторона ядра — действительная память ядра на `len` байт; сторона
/// программы проверена вызывающим на попадание в окно программы
/// (`user::owns`): по чужому адресу ядра отказ не ловится.
pub unsafe fn user_copy(dst: *mut u8, src: *const u8, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    // SAFETY: контракт функции.
    unsafe { fossai_user_copy(dst, src, len) }
}

/// Куда продолжить после неразрешимого отказа в команде `rip` — если это
/// команда копирования [`user_copy`].
fn user_copy_fixup(rip: u64) -> Option<u64> {
    let insn = (&raw const USER_COPY_INSN).cast::<u8>() as u64;
    (rip == insn).then(|| (&raw const USER_COPY_FIXUP).cast::<u8>() as u64)
}

/// Отказов ядра по памяти программы с загрузки: разобранных, оборванных
/// копированием, неразобранных. Первые [`KERNEL_FAULT_LOG`] каждого вида
/// пишутся в журнал строкой.
static KERNEL_USER_FAULTS: [core::sync::atomic::AtomicU64; 3] = [const { core::sync::atomic::AtomicU64::new(0) }; 3];
const KERNEL_FAULT_LOG: u64 = 8;

/// Отказ страницы в кольце 0 по адресу окна программы. `true` — разобран
/// (команда повторится) или оборван копированием (продолжит исправление
/// [`user_copy`]); `false` — остановка машины, как прежде.
///
/// До 20.11 разбиралась только запись в присутствующую страницу, и только
/// копией при записи; строки о причине отказа не было — сбой TrackMania не
/// говорил, какое из условий не сошлось. Теперь любой отказ данных (чтение и
/// запись, присутствующая страница и нет) идёт в `user::kernel_fault_in`, а
/// неразобранный пишет причину.
///
/// Флаг прерываний — как у прерванного кода (вызовы программ Linux с
/// 21.11.2026 исполняются с разрешёнными, см. `dispatch`); разбор может
/// уснуть на мьютексе — как и сам вызов.
fn kernel_user_fault(frame: &mut TrapFrame) -> bool {
    let addr = read_cr2();
    if frame.error & (PF_INSTRUCTION_FETCH | PF_RESERVED) != 0
        || !crate::user::is_running()
        || !crate::user::owns(addr, 1)
    {
        return false;
    }
    let write = frame.error & PF_WRITE != 0;
    let present = frame.error & PF_PRESENT != 0;
    let held = crate::sync::spin_held_count();
    let why = if held != 0 {
        // Разбор берёт мьютексы и может уснуть — под `SpinLock` нельзя.
        "a spin lock is held"
    } else {
        if frame.rflags & 0x200 != 0 {
            enable();
        }
        let access = if write { crate::user::Touch::Write } else { crate::user::Touch::Read };
        let result = crate::user::kernel_fault_in(addr, access, present);
        disable();
        match result {
            Ok(()) => {
                let n = KERNEL_USER_FAULTS[0].fetch_add(1, Ordering::Relaxed);
                if n < KERNEL_FAULT_LOG {
                    kprintln!(
                        "  user        : kernel {} fault at {addr:#x} ({}, rip {:#x}) resolved like the program's own",
                        if write { "write" } else { "read" },
                        if present { "present" } else { "not present" },
                        frame.rip
                    );
                }
                return true;
            }
            Err(why) => why,
        }
    };
    if let Some(fixup) = user_copy_fixup(frame.rip) {
        let n = KERNEL_USER_FAULTS[1].fetch_add(1, Ordering::Relaxed);
        // Под спинлоком печать могла бы ждать сама себя (замок вывода).
        if n < KERNEL_FAULT_LOG && held == 0 {
            kprintln!(
                "  user        : kernel {} fault at {addr:#x} ({}) not resolved ({why}), the copy returns EFAULT",
                if write { "write" } else { "read" },
                if present { "present" } else { "not present" }
            );
        }
        frame.rip = fixup;
        return true;
    }
    KERNEL_USER_FAULTS[2].fetch_add(1, Ordering::Relaxed);
    if held != 0 {
        if let Some(report) = crate::sync::switch_held_report() {
            kprintln!("  user        : spin lock count: {report}");
        }
    }
    kprintln!(
        "  user        : kernel {} fault at {addr:#x} ({}, rip {:#x}) in the program's memory not resolved: {why}; spin locks held {held}",
        if write { "write" } else { "read" },
        if present { "present" } else { "not present" },
        frame.rip
    );
    false
}

/// Отказ страницы: перевести аппаратные признаки в [`Fault::PageFault`].
fn page_fault(frame: &TrapFrame) -> ! {
    announce(frame);

    let addr = read_cr2();
    let error = frame.error;

    // Отдельная строка про зарезервированный бит: `fault::handle` о нём не
    // знает, а причина у такого отказа совсем другая — не права доступа, а
    // испорченная (или построенная не по правилам) запись таблицы страниц.
    if error & PF_RESERVED != 0 {
        kprintln!("  a page table entry for {addr:#018x} has a reserved bit set");
    }
    if error & PF_USER != 0 {
        kprintln!("  the faulting access came from user mode");
    }

    fault::handle(
        Fault::PageFault {
            addr,
            write: error & PF_WRITE != 0,
            fetch: error & PF_INSTRUCTION_FETCH != 0,
            protection: error & PF_PRESENT != 0,
        },
        context(frame),
    )
}

/// #GP: у кода ошибки здесь своя структура — это селектор, из-за которого всё
/// сломалось, либо ноль, если виноват не сегмент.
fn general_protection(frame: &TrapFrame) -> ! {
    announce(frame);
    if frame.error == 0 {
        kprintln!("  not caused by a segment selector; typical causes are a non-canonical");
        kprintln!("  address or a write to a reserved bit of a control register or MSR");
    } else {
        // Биты 0..1 — где искать дескриптор (0 = GDT, 1/3 = IDT, 2 = LDT),
        // биты 3..15 — его индекс.
        let table = match frame.error & 0b11 {
            0 => "GDT",
            2 => "LDT",
            _ => "IDT",
        };
        kprintln!("  offending descriptor: {table} #{}", (frame.error >> 3) & 0x1FFF);
    }
    fault::handle(
        Fault::Other(u64::from(VECTOR_GENERAL_PROTECTION)),
        context(frame),
    )
}

/// `int3` — единственное исключение, которое ядро переживает и продолжает
/// работу.
///
/// Так и задумано: точка останова — инструмент отладки, а не отказ.
/// [`fault::handle`] не возвращается по построению, поэтому здесь он не
/// вызывается: обработчик печатает состояние и делает `iretq` на инструкцию,
/// следующую за `int3` (её адрес процессор уже положил в `rip`).
fn breakpoint(frame: &TrapFrame) {
    kprintln!("x86_64: breakpoint at {:#018x}, resuming", frame.rip);
    registers(frame);
}

/// Отказ, после которого продолжать нельзя.
fn fatal(frame: &TrapFrame, kind: Fault) -> ! {
    announce(frame);
    fault::handle(kind, context(frame))
}

/// Заголовок диагностики: что за вектор и в каком состоянии был процессор.
fn announce(frame: &TrapFrame) {
    let vector = (frame.vector & 0xFF) as u8;
    kprintln!();
    kprintln!(
        "x86_64: exception {vector} ({}), error code {:#x}",
        vector_name(vector),
        frame.error
    );
    registers(frame);
}

fn registers(frame: &TrapFrame) {
    kprintln!("  rax {:#018x}  rbx {:#018x}  rcx {:#018x}", frame.rax, frame.rbx, frame.rcx);
    kprintln!("  rdx {:#018x}  rsi {:#018x}  rdi {:#018x}", frame.rdx, frame.rsi, frame.rdi);
    kprintln!("  rbp {:#018x}  r8  {:#018x}  r9  {:#018x}", frame.rbp, frame.r8, frame.r9);
    kprintln!("  r10 {:#018x}  r11 {:#018x}  r12 {:#018x}", frame.r10, frame.r11, frame.r12);
    kprintln!("  r13 {:#018x}  r14 {:#018x}  r15 {:#018x}", frame.r13, frame.r14, frame.r15);
    kprintln!(
        "  cs  {:#06x}          ss  {:#06x}          rflags {:#018x}",
        frame.cs,
        frame.ss,
        frame.rflags
    );
}

fn context(frame: &TrapFrame) -> TrapContext {
    TrapContext {
        pc: frame.rip as usize,
        sp: frame.rsp as usize,
        error: frame.error,
    }
}

/// Адрес, обращение к которому вызвало #PF.
fn read_cr2() -> usize {
    let value: usize;
    // SAFETY: чтение CR2 в ring 0 всегда разрешено и не имеет побочных
    // эффектов. `preserves_flags` не заявляем: SDM объявляет флаги после
    // `mov ..., cr2` неопределёнными.
    unsafe { asm!("mov {}, cr2", out(reg) value, options(nomem, nostack)) };
    value
}

// --- Инициализация ------------------------------------------------------------

static INITIALISED: AtomicBool = AtomicBool::new(false);

/// Поднять всё, что нужно для приёма прерываний: GDT с TSS, IDT, контроллер
/// прерываний и системный таймер.
///
/// Прерывания при выходе остаются **запрещёнными**: разрешать их — отдельное
/// решение вызывающего, принимаемое тогда, когда остальное ядро к ним готово.
/// Разница существенная: с момента `sti` любая критическая секция может быть
/// прервана, и всё, что до сих пор полагалось на однопоточность (в частности
/// [`crate::sync::Racy`]), обязано перейти на [`without_interrupts`].
pub fn init() {
    if INITIALISED.swap(true, Ordering::Relaxed) {
        return;
    }

    // Заголовок секции печатает вызывающий (`main.rs`), здесь — только детали:
    // иначе на одну секцию приходится две одинаковых шапки.
    gdt::init();
    kprintln!(
        "  gdt/tss     : cs {:#06x}, ds {:#06x}, ist{} = #DF",
        KERNEL_CODE_SELECTOR,
        super::gdt::KERNEL_DATA_SELECTOR,
        gdt::IST_DOUBLE_FAULT
    );

    load_idt();
    kprintln!("  idt         : {IDT_ENTRIES} vectors, interrupt gates at ring 0");

    apic::init();
}

/// Заполнить и загрузить IDT.
fn load_idt() {
    let idt = IDT.get();
    for vector in 0..IDT_ENTRIES {
        let vector = vector as u8;
        // Отдельный стек нужен там, где обычный может быть уже непригоден:
        // см. подробный разбор в доккомментарии `gdt`.
        // Отдельный стек остался только у двойного отказа. #PF его лишился в
        // фазе 41 и не по недосмотру: обработчик научился возвращаться, а
        // возвратный обработчик обязан исполняться на стеке **своей** задачи —
        // иначе вложенный отказ затрёт кадр внешнего (IST даёт один и тот же
        // RSP), а засыпание на общем стеке уведёт с него другую задачу.
        //
        // Цена названа и уплачена в другом месте: переполнение стека ядра
        // теперь приезжает двойным отказом, и распознаёт его `irq::fault` по
        // указателю стека, а не по адресу обращения.
        let ist = match vector {
            VECTOR_DOUBLE_FAULT => gdt::IST_DOUBLE_FAULT,
            _ => 0,
        };
        // SAFETY: `IDT` — статика этого модуля, а ядро на момент установки
        // однопоточно и работает с запрещёнными прерываниями (см. контракт
        // `init`), поэтому другой ссылки на таблицу сейчас нет. Индекс меньше
        // `IDT_ENTRIES` по построению цикла.
        unsafe {
            (*idt).0[usize::from(vector)] = if vector == VECTOR_SYSCALL {
                GateDescriptor::syscall(stub(vector))
            } else if vector == VECTOR_BREAKPOINT {
                // `int3` from a program (27.11.2026): DPL 3 as in Linux, so it
                // is #BP → SIGTRAP. With DPL 0 the CPU turned it into #GP
                // (error 0x1a = IDT vector 3) → SIGSEGV: every CHECK of
                // Chromium (`int3; ud2`) looked like a wild memory access,
                // and Wine saw breakpoints as access violations.
                let mut gate = GateDescriptor::new(stub(vector), ist);
                gate.flags = GATE_PRESENT | GATE_DPL3 | GATE_TYPE_INTERRUPT;
                gate
            } else {
                GateDescriptor::new(stub(vector), ist)
            };
        }
    }

    let pointer = DescriptorTablePointer {
        limit: (size_of::<Idt>() - 1) as u16,
        base: idt as u64,
    };
    // SAFETY: таблица заполнена целиком выше, все 256 записей ссылаются на
    // заглушки внутри образа ядра и используют селектор кода из только что
    // установленной GDT. Статика живёт всё время работы ядра, а процессор
    // обращается к ней при каждом прерывании.
    unsafe {
        asm!("lidt [{}]", in(reg) &raw const pointer, options(readonly, nostack, preserves_flags));
    }
}

/// Загрузить ту же IDT на проснувшемся процессоре.
///
/// Только `lidt`, без заполнения: таблица одна на все процессоры и заполнена
/// загрузочным. Переписывать её здесь значило бы править записи, по которым
/// загрузочный прямо сейчас доставляет прерывания.
pub fn load_idt_secondary() {
    let pointer = DescriptorTablePointer {
        limit: (size_of::<Idt>() - 1) as u16,
        base: IDT.get() as u64,
    };
    // SAFETY: таблица заполнена целиком при запуске загрузочного процессора и
    // живёт всё время работы ядра; её записи ссылаются на селектор кода из общей
    // GDT, которую этот процессор уже загрузил.
    unsafe {
        asm!("lidt [{}]", in(reg) &raw const pointer, options(readonly, nostack, preserves_flags));
    }
}

// --- Управление флагом IF -----------------------------------------------------

/// Разрешить маскируемые прерывания.
///
/// # Panics
///
/// Не паникует, но вызывать до [`init`] бессмысленно: IDT ещё нет, и первое же
/// прерывание превратится в тройную ошибку.
/// Выделить устройству вектор MSI и сказать, куда ему писать.
///
/// Возвращает пару «адрес, данные» для таблицы MSI-X устройства; `None` —
/// свободных векторов не осталось, и драйвер обязан остаться на опросе, а не
/// отказываться работать.
///
/// На x86-64 готовить почти нечего: все векторы уже стоят в IDT — таблица
/// заполняется целиком при загрузке, — и маршрут задаёт само устройство.
/// Работа здесь одна: запомнить, кого звать. Функция существует ещё и ради
/// второй архитектуры, где всё наоборот, и ради того, чтобы драйвер не
/// содержал ни одного `cfg`.
#[must_use]
pub fn alloc_msi(handler: fn()) -> Option<(u64, u32)> {
    for (index, slot) in MSI_HANDLERS.iter().enumerate() {
        // Обмен, а не проверка с последующей записью: два драйвера могут
        // подниматься одновременно, и «свободен» между чтением и записью
        // успело бы стать неправдой.
        if slot
            .compare_exchange(0, handler as usize, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let vector = apic::VECTOR_MSI_FIRST + index as u8;
            return Some(apic::msi_target(vector));
        }
    }
    None
}

/// Завести линию `INTx` и направить её в обработчик.
///
/// `gsi` — номер линии из таблицы маршрутизации прошивки, `level` и
/// `active_low` — оттуда же. Брать их из знания о том, как устроен PCI, было бы
/// спором с прошивкой, которая описывает свою плату.
///
/// Возвращает `false`, если векторы кончились или вход не удалось размаскировать
/// (нет I/O APIC, нет получателя). Драйвер в этом случае обязан остаться на
/// опросе, а не отказаться работать.
#[must_use]
pub fn route_line(gsi: u32, level: bool, active_low: bool, handler: fn()) -> bool {
    for (index, slot) in INTX_HANDLERS.iter().enumerate() {
        // Обмен, а не проверка с последующей записью: два драйвера могут
        // подниматься одновременно.
        if slot
            .compare_exchange(0, handler as usize, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            continue;
        }
        let vector = apic::VECTOR_INTX_FIRST + index as u8;
        // Обработчик уже лежит в таблице: вход размаскируется последним, и
        // прерывание, пришедшее в ту же секунду, найдёт кого позвать.
        if super::input::route_gsi(gsi, vector, level, active_low) {
            return true;
        }
        slot.store(0, Ordering::Release);
        return false;
    }
    false
}

pub fn enable() {
    // SAFETY: `sti` разрешает доставку прерываний. Память и стек не
    // затрагиваются; `preserves_flags` заявлять нельзя — инструкция меняет `IF`.
    unsafe { asm!("sti", options(nomem, nostack)) };
}

/// Запретить маскируемые прерывания.
pub fn disable() {
    // SAFETY: `cli` только сбрасывает `IF`.
    unsafe { asm!("cli", options(nomem, nostack)) };
}

/// Разрешены ли сейчас маскируемые прерывания.
#[must_use]
pub fn enabled() -> bool {
    let flags: u64;
    // SAFETY: `pushfq`/`pop` кладут и снимают одно слово с текущего стека —
    // отсюда отсутствие `nostack`. Сами флаги не меняются.
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    flags & RFLAGS_IF != 0
}

/// Выполнить `f` с запрещёнными прерываниями, вернув `IF` **ровно в то
/// состояние, в котором он был**.
///
/// Восстановление, а не безусловный `sti`, — принципиально. Иначе вложенный
/// вызов разрешил бы прерывания при выходе из внутренней критической секции,
/// хотя внешняя ещё не закончилась; ошибка при этом не проявляется на тестах и
/// ловится только по редкому повреждению состояния. По той же причине функция
/// не пытается «оптимизировать» повторный `cli`: он стоит несколько тактов, а
/// рассуждение остаётся простым.
///
/// Раскрутки стека в ядре нет (`panic = "abort"`, паника заканчивается
/// остановкой процессора), поэтому страж на случай паники внутри `f` не нужен:
/// восстанавливать `IF` будет уже некому и незачем.
///
/// `#[track_caller]` — ради замера глухоты: самый долгий такой участок
/// называет вызывающего (см. [`crate::latency`]).
#[track_caller]
pub fn without_interrupts<T>(f: impl FnOnce() -> T) -> T {
    let was_enabled = enabled();
    let since = if was_enabled {
        disable();
        // Where this CPU went deaf - for the TLB shootdown report (G2).
        crate::sync::mark_irq_off(core::ptr::from_ref(core::panic::Location::caller()) as usize);
        crate::latency::start()
    } else {
        0
    };
    let result = f();
    if was_enabled {
        crate::latency::irq_off_ended(since, core::panic::Location::caller());
        crate::sync::mark_irq_off(0);
        enable();
    }
    result
}
