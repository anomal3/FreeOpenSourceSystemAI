//! Датчики процессора для Диспетчера задач (23.12, `PROCINFO_SENSORS`):
//! текущая частота, температура и напряжение.
//!
//! # Правило: нет данных - нет строки
//!
//! Каждое значение отдаётся, только если процессор сам заявил, что оно есть
//! (бит `CPUID`), регистр прочитался без отказа и число правдоподобно. В
//! виртуальной машине регистров обычно нет (или они возвращают чужое и
//! нулевое) - там не отдаётся ничего: «0 °C» хуже, чем пустое место.
//!
//! # Защита от #GP
//!
//! Чтение MSR, которого нет, даёт #GP. [`read_msr`] читает его командой,
//! адрес которой известен обработчику отказа: он продолжает с исправления, и
//! чтение возвращает «нет». Обычное `rdmsr` ядра ([`super::rdmsr`]) так не
//! умеет и здесь не используется.
//!
//! # Откуда что
//!
//! * частота - `IA32_APERF`/`IA32_MPERF` (Intel, AMD): `TSC x dAPERF / dMPERF`
//!   за промежуток между двумя вызовами на том же процессоре;
//! * температура Intel - `IA32_THERM_STATUS` (ядро) и
//!   `IA32_PACKAGE_THERM_STATUS` (корпус) от `Tj max`
//!   (`MSR_TEMPERATURE_TARGET`, иначе 100 °C);
//! * температура AMD Zen - SMN `THM_TCON_CUR_TMP` (0x59800) через пару 0x60/0x64
//!   хост-моста; на железе не проверено;
//! * напряжение Intel - `IA32_PERF_STATUS`, биты 47:32, шаг 1/8192 В.

use alloc::string::String;
use core::arch::{asm, global_asm};
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::cpuid;

const IA32_MPERF: u32 = 0xE7;
const IA32_APERF: u32 = 0xE8;
const IA32_PERF_STATUS: u32 = 0x198;
const IA32_THERM_STATUS: u32 = 0x19C;
const MSR_TEMPERATURE_TARGET: u32 = 0x1A2;
const IA32_PACKAGE_THERM_STATUS: u32 = 0x1B1;

global_asm!(
    ".pushsection .text.sensors, \"ax\", @progbits",
    ".balign 16",
    // RDI - номер MSR, RSI - куда положить 64 бита; EAX - 1, если прочитано.
    ".globl fossai_rdmsr_safe",
    ".hidden fossai_rdmsr_safe",
    "fossai_rdmsr_safe:",
    "mov ecx, edi",
    ".globl fossai_rdmsr_safe_insn",
    ".hidden fossai_rdmsr_safe_insn",
    "fossai_rdmsr_safe_insn:",
    "rdmsr",
    "shl rdx, 32",
    "or rax, rdx",
    "mov [rsi], rax",
    "mov eax, 1",
    "ret",
    ".globl fossai_rdmsr_safe_fixup",
    ".hidden fossai_rdmsr_safe_fixup",
    "fossai_rdmsr_safe_fixup:",
    "xor eax, eax",
    "ret",
    ".popsection",
);

unsafe extern "C" {
    fn fossai_rdmsr_safe(msr: u32, out: *mut u64) -> u32;
    #[link_name = "fossai_rdmsr_safe_insn"]
    static RDMSR_INSN: [u8; 0];
    #[link_name = "fossai_rdmsr_safe_fixup"]
    static RDMSR_FIXUP: [u8; 0];
}

/// Куда продолжить после #GP в команде `rip`, если это чтение из [`read_msr`].
pub fn msr_fixup(rip: u64) -> Option<u64> {
    let insn = (&raw const RDMSR_INSN).cast::<u8>() as u64;
    (rip == insn).then(|| (&raw const RDMSR_FIXUP).cast::<u8>() as u64)
}

/// Прочитать MSR; `None` - его нет (получен #GP).
fn read_msr(msr: u32) -> Option<u64> {
    let mut value = 0u64;
    // SAFETY: отказ команды разбирает `msr_fixup`; указатель - на свою переменную.
    let ok = unsafe { fossai_rdmsr_safe(msr, &mut value) };
    (ok == 1).then_some(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Vendor {
    Intel,
    Amd,
    Other,
}

fn vendor() -> Vendor {
    // EBX:EDX:ECX листа 0 - «GenuineIntel» / «AuthenticAMD».
    let leaf = cpuid(0, 0);
    match leaf.ebx {
        0x756e_6547 => Vendor::Intel,
        0x6874_7541 => Vendor::Amd,
        _ => Vendor::Other,
    }
}

/// `(семейство, модель)` с расширениями.
fn family_model() -> (u32, u32) {
    let eax = cpuid(1, 0).eax;
    let base_family = (eax >> 8) & 0xF;
    let base_model = (eax >> 4) & 0xF;
    let family = if base_family == 0xF { base_family + ((eax >> 20) & 0xFF) } else { base_family };
    let model = if base_family == 0xF || base_family == 6 { base_model | (((eax >> 16) & 0xF) << 4) } else { base_model };
    (family, model)
}

fn on_hypervisor() -> bool {
    cpuid(1, 0).ecx & (1 << 31) != 0
}

/// Последние отсчёты APERF/MPERF каждого процессора и частота, посчитанная
/// по ним (МГц). Счётчики у каждого процессора свои, а вызов приходит с того,
/// на котором оказался.
static LAST_APERF: [AtomicU64; crate::smp::MAX_CPUS] = [const { AtomicU64::new(0) }; crate::smp::MAX_CPUS];
static LAST_MPERF: [AtomicU64; crate::smp::MAX_CPUS] = [const { AtomicU64::new(0) }; crate::smp::MAX_CPUS];
static LAST_MHZ: [AtomicU32; crate::smp::MAX_CPUS] = [const { AtomicU32::new(0) }; crate::smp::MAX_CPUS];

fn frequency_mhz(max_leaf: u32) -> Option<u32> {
    if max_leaf < 6 || cpuid(6, 0).ecx & 1 == 0 {
        return None;
    }
    let cpu = super::gdt::current_cpu().min(crate::smp::MAX_CPUS - 1);
    let aperf = read_msr(IA32_APERF)?;
    let mperf = read_msr(IA32_MPERF)?;
    let (was_a, was_m) = (LAST_APERF[cpu].swap(aperf, Ordering::Relaxed), LAST_MPERF[cpu].swap(mperf, Ordering::Relaxed));
    let (da, dm) = (aperf.wrapping_sub(was_a), mperf.wrapping_sub(was_m));
    // Первый вызов на процессоре или слишком короткий промежуток: нечем мерить.
    if was_m != 0 && dm > 1_000_000 && da > 0 && da < (1 << 62) && dm < (1 << 62) {
        let tsc_mhz = super::tsc::frequency() / 1_000_000;
        let mhz = (u128::from(tsc_mhz) * u128::from(da) / u128::from(dm)) as u32;
        // 100 МГц..10 ГГц - правдоподобно; иное - счётчики не те.
        if (100..10_000).contains(&mhz) {
            LAST_MHZ[cpu].store(mhz, Ordering::Relaxed);
        }
    }
    LAST_MHZ.iter().map(|m| m.load(Ordering::Relaxed)).filter(|m| *m != 0).max()
}

/// Температура Intel в десятых градуса: `(ядро, корпус)`.
fn intel_temperature(max_leaf: u32) -> (Option<i32>, Option<i32>) {
    if max_leaf < 6 {
        return (None, None);
    }
    let power = cpuid(6, 0).eax;
    let tjmax = read_msr(MSR_TEMPERATURE_TARGET)
        .map(|v| ((v >> 16) & 0xFF) as i32)
        .filter(|t| (60..=130).contains(t))
        .unwrap_or(100);
    let decode = |status: u64| -> Option<i32> {
        // Бит 31 - показание действительно; 22:16 - градусов ниже Tj max.
        (status & (1 << 31) != 0).then(|| (tjmax - ((status >> 16) & 0x7F) as i32) * 10)
    };
    let core = if power & 1 != 0 { read_msr(IA32_THERM_STATUS).and_then(decode) } else { None };
    let package = if power & (1 << 6) != 0 { read_msr(IA32_PACKAGE_THERM_STATUS).and_then(decode) } else { None };
    let plausible = |t: Option<i32>| t.filter(|t| (0..=1300).contains(t));
    (plausible(core), plausible(package))
}

/// Напряжение Intel в милливольтах (`IA32_PERF_STATUS`, биты 47:32 / 8192 В).
fn intel_voltage_mv() -> Option<u32> {
    let raw = (read_msr(IA32_PERF_STATUS)? >> 32) & 0xFFFF;
    let mv = (raw * 1000 / 8192) as u32;
    (300..=2000).contains(&mv).then_some(mv)
}

/// Замок пары 0xCF8/0xCFC: чужое обращение между записью адреса и чтением
/// данных испортило бы оба.
static SMN_BUSY: AtomicBool = AtomicBool::new(false);

/// Температура AMD Zen (семейства 17h, 19h, 1Ah) в десятых градуса.
fn amd_temperature() -> Option<i32> {
    let (family, _) = family_model();
    if !matches!(family, 0x17 | 0x19 | 0x1A) {
        return None;
    }
    // Хост-мост 00:00.0 должен быть от AMD, иначе пара 0x60/0x64 - не SMN.
    // SAFETY: чтение конфигурационного пространства без побочных эффектов.
    let id = unsafe { super::pci_config_read32(0x8000_0000) };
    if id & 0xFFFF != 0x1022 {
        return None;
    }
    if SMN_BUSY.swap(true, Ordering::Acquire) {
        return None;
    }
    // SAFETY: SMN - индекс в 0x60, данные в 0x64 хост-моста AMD; замок и
    // запрет прерываний держат пару целой.
    let raw = unsafe {
        let flags: u64;
        asm!("pushfq", "pop {}", "cli", out(reg) flags, options(nomem));
        super::pci_config_write32(0x8000_0060, 0x0005_9800);
        let value = super::pci_config_read32(0x8000_0064);
        if flags & 0x200 != 0 {
            asm!("sti", options(nomem, nostack));
        }
        value
    };
    SMN_BUSY.store(false, Ordering::Release);
    if raw == 0 || raw == u32::MAX {
        return None;
    }
    // Биты 31:21 - температура с шагом 0,125 °C; бит 19 - шкала -49..+206 °C.
    let mut tenths = ((raw >> 21) * 125 / 100) as i32;
    if raw & (1 << 19) != 0 {
        tenths -= 490;
    }
    (0..=1300).contains(&tenths).then_some(tenths)
}

/// Строки `ключ\tзначение` для `PROCINFO_SENSORS`; пустой ответ - датчиков нет.
///
/// * `freq_mhz` - текущая частота;
/// * `temp_core`, `temp_package` - температура, десятые градуса;
/// * `volt_mv` - напряжение, милливольты.
pub fn text() -> String {
    let mut out = String::new();
    if on_hypervisor() {
        return out;
    }
    let vendor = vendor();
    if vendor == Vendor::Other {
        return out;
    }
    let max_leaf = cpuid(0, 0).eax;
    if let Some(mhz) = frequency_mhz(max_leaf) {
        let _ = writeln!(out, "freq_mhz\t{mhz}");
    }
    match vendor {
        Vendor::Intel => {
            let (core, package) = intel_temperature(max_leaf);
            if let Some(t) = core {
                let _ = writeln!(out, "temp_core\t{t}");
            }
            if let Some(t) = package {
                let _ = writeln!(out, "temp_package\t{t}");
            }
            if family_model().0 == 6 {
                if let Some(mv) = intel_voltage_mv() {
                    let _ = writeln!(out, "volt_mv\t{mv}");
                }
            }
        }
        Vendor::Amd => {
            if let Some(t) = amd_temperature() {
                let _ = writeln!(out, "temp_package\t{t}");
            }
        }
        Vendor::Other => {}
    }
    out
}
