//! Hardware profile for bug reports (29.11): the `hwprofile` shell command.
//!
//! # Why
//!
//! A crash report without the machine it happened on is half a report. The
//! device census (`SYS_DEVICES`) already names every PCI, USB and disk device
//! by vendor:device; what it lacks is the board, the firmware, the processor
//! model, the memory modules and the monitors. `/bin/bugreport` asks this
//! command for them and puts them next to the census in the JSON it sends.
//!
//! # What is deliberately left out
//!
//! Everything that identifies *this* machine rather than its model: SMBIOS
//! serial numbers, the system UUID, asset tags, SKU strings, the EDID serial
//! number and serial string. The command is open to every user for the same
//! reason - there is nothing in it that a person could be found by.
//!
//! # Where the board comes from
//!
//! SMBIOS. The bootloader finds its entry point in the UEFI configuration
//! table and passes it in `BootInfo` (see `boot_info::BootInfo::smbios_entry`);
//! a loader older than 29.11 passes zero, and then the board is "unknown".
//!
//! # Format
//!
//! One `key=value` per line; keys may repeat (`memory.module`, `monitor`).
//! The order is stable, the parser in `/bin/bugreport` does not depend on it.

use alloc::string::String;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicU64, Ordering};

/// Physical address of the SMBIOS entry point, 0 if none.
static SMBIOS: AtomicU64 = AtomicU64::new(0);

/// Longest SMBIOS structure table read; real ones are a few KiB.
const TABLE_MAX: usize = 64 * 1024;

/// Remember where SMBIOS is (from `BootInfo`).
pub fn set_smbios(address: u64) {
    SMBIOS.store(address, Ordering::Relaxed);
}

/// The profile as text.
#[must_use]
pub fn text() -> String {
    let mut out = String::new();
    let _ = writeln!(out, "os.version={}", crate::version_text());
    let _ = writeln!(out, "os.arch={}", crate::arch::ARCH_NAME);
    if let Some(model) = cpu_model() {
        let _ = writeln!(out, "cpu.model={model}");
    }
    let _ = writeln!(out, "cpu.count={}", crate::smp::online());
    let (_, total_mib) = crate::ui::memory_mib();
    let _ = writeln!(out, "memory.mib={total_mib}");
    let _ = writeln!(out, "display.driver={}", crate::display::driver());
    smbios(&mut out);
    for output in crate::display::outputs::list() {
        let (w, h, refresh) = output.current.unwrap_or((0, 0, 0));
        match &output.monitor {
            Some(m) => {
                let _ = writeln!(
                    out,
                    "monitor={} {:04x} '{}' {}x{}@{} {}x{}mm{}",
                    m.maker_str(),
                    m.product,
                    clean(&m.name),
                    w,
                    h,
                    refresh / 1000,
                    m.width_mm,
                    m.height_mm,
                    if output.enabled { "" } else { " off" }
                );
            }
            None => {
                let _ = writeln!(out, "monitor=- - '{}' {}x{}@{}", clean(&output.name), w, h, refresh / 1000);
            }
        }
    }
    let (sw, sh) = crate::ui::screen_size();
    let _ = writeln!(out, "screen={sw}x{sh}");
    out
}

/// What names THIS machine (06.12, the `hwident` command, root only): the
/// SMBIOS system UUID and serials, the CPU model, the video adapters' PCI ids
/// and the disks. `/bin/bugreport` hashes it with MD5 into the machine id and
/// never sends the lines themselves: only the hash leaves the machine.
#[must_use]
pub fn identity_text() -> String {
    let mut out = String::new();
    if let Some(model) = cpu_model() {
        let _ = writeln!(out, "cpu.model={model}");
    }
    if let Some((formatted, strings)) = structure(1) {
        let text = |index: u8| -> String {
            if index == 0 {
                return String::new();
            }
            strings.get(usize::from(index) - 1).map(|raw| clean(&String::from_utf8_lossy(raw))).unwrap_or_default()
        };
        if formatted.len() >= 0x18 {
            let _ = writeln!(out, "system.serial={}", text(formatted[0x07]));
            let _ = write!(out, "system.uuid=");
            for byte in &formatted[0x08..0x18] {
                let _ = write!(out, "{byte:02x}");
            }
            let _ = writeln!(out);
        }
    }
    if let Some((formatted, strings)) = structure(2) {
        if let Some(&index) = formatted.get(0x07) {
            if index != 0 {
                let serial = strings.get(usize::from(index) - 1).map(|raw| clean(&String::from_utf8_lossy(raw))).unwrap_or_default();
                let _ = writeln!(out, "board.serial={serial}");
            }
        }
    }
    out
}

/// Printable ASCII only, trimmed, at most 64 characters: SMBIOS strings are
/// whatever the vendor typed, including control bytes and trailing blanks.
fn clean(text: &str) -> String {
    let out: String = text.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(64).collect();
    String::from(out.trim())
}

#[cfg(target_arch = "x86_64")]
fn cpu_model() -> Option<String> {
    // SAFETY: CPUID exists on every x86-64 processor and only reads.
    #[allow(unused_unsafe)]
    let max = unsafe { core::arch::x86_64::__cpuid(0x8000_0000) }.eax;
    if max < 0x8000_0004 {
        return None;
    }
    let mut bytes = [0u8; 48];
    for (index, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
        // SAFETY: see above; the leaf is within the reported maximum.
        #[allow(unused_unsafe)]
        let r = unsafe { core::arch::x86_64::__cpuid(leaf) };
        for (word, value) in [r.eax, r.ebx, r.ecx, r.edx].into_iter().enumerate() {
            bytes[index * 16 + word * 4..index * 16 + word * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    let text = clean(&String::from_utf8_lossy(&bytes[..end]));
    (!text.is_empty()).then_some(text)
}

#[cfg(not(target_arch = "x86_64"))]
fn cpu_model() -> Option<String> {
    None
}

/// The structure table: (physical address, length).
fn table() -> Option<(u64, usize)> {
    let entry = SMBIOS.load(Ordering::Relaxed);
    if entry == 0 {
        return None;
    }
    // SAFETY: the address came from the firmware's configuration table, the
    // entry point is at most 32 bytes and lies in memory the kernel never
    // hands out (firmware-reserved or ACPI); `phys_slice` reads through the
    // direct map, as for the ACPI tables.
    let head = unsafe { crate::acpi::phys_slice(entry, 32) };
    if head.starts_with(b"_SM3_") {
        let len = u32::from_le_bytes([head[12], head[13], head[14], head[15]]) as usize;
        let address = u64::from_le_bytes([head[16], head[17], head[18], head[19], head[20], head[21], head[22], head[23]]);
        Some((address, len.min(TABLE_MAX)))
    } else if head.starts_with(b"_SM_") {
        let len = u16::from_le_bytes([head[0x16], head[0x17]]) as usize;
        let address = u64::from(u32::from_le_bytes([head[0x18], head[0x19], head[0x1a], head[0x1b]]));
        Some((address, len.min(TABLE_MAX)))
    } else {
        None
    }
}

/// The first SMBIOS structure of `kind`: its formatted area (header
/// included) and its strings (03.12, `net::ath12k` reads type 0xF8 for the
/// Wi-Fi board data variant, as Linux `ath12k_core_check_smbios` does).
pub fn structure(kind: u8) -> Option<(alloc::vec::Vec<u8>, alloc::vec::Vec<alloc::vec::Vec<u8>>)> {
    let (address, len) = table().filter(|(address, len)| *address != 0 && *len >= 4)?;
    // SAFETY: see `table`; the length is the firmware's, capped.
    let bytes = unsafe { crate::acpi::phys_slice(address, len) };
    let mut at = 0usize;
    while at + 4 <= bytes.len() {
        let size = usize::from(bytes[at + 1]);
        if size < 4 || at + size > bytes.len() {
            return None;
        }
        let mut end = at + size;
        while end + 1 < bytes.len() && !(bytes[end] == 0 && bytes[end + 1] == 0) {
            end += 1;
        }
        if bytes[at] == kind {
            let strings = bytes[at + size..end.min(bytes.len())]
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .map(<[u8]>::to_vec)
                .collect();
            return Some((bytes[at..at + size].to_vec(), strings));
        }
        if bytes[at] == 127 {
            return None;
        }
        at = end + 2;
    }
    None
}

fn smbios(out: &mut String) {
    let Some((address, len)) = table().filter(|(address, len)| *address != 0 && *len >= 4) else {
        let _ = writeln!(out, "board=unknown (no SMBIOS from the loader)");
        return;
    };
    // SAFETY: see `table`; the length is the firmware's, capped.
    let bytes = unsafe { crate::acpi::phys_slice(address, len) };
    let mut at = 0usize;
    let mut modules = 0usize;
    while at + 4 <= bytes.len() {
        let kind = bytes[at];
        let size = usize::from(bytes[at + 1]);
        if size < 4 || at + size > bytes.len() {
            break;
        }
        let formatted = &bytes[at..at + size];
        // Strings: after the formatted area, each NUL-terminated, the set
        // ends with an empty string.
        let mut end = at + size;
        while end + 1 < bytes.len() && !(bytes[end] == 0 && bytes[end + 1] == 0) {
            end += 1;
        }
        let strings = &bytes[at + size..end.min(bytes.len())];
        let string = |offset: usize| -> String {
            let Some(&index) = formatted.get(offset) else { return String::new() };
            if index == 0 {
                return String::new();
            }
            strings
                .split(|b| *b == 0)
                .nth(usize::from(index) - 1)
                .map(|raw| clean(&String::from_utf8_lossy(raw)))
                .unwrap_or_default()
        };
        let word = |offset: usize| -> Option<u16> {
            Some(u16::from_le_bytes([*formatted.get(offset)?, *formatted.get(offset + 1)?]))
        };
        match kind {
            0 => {
                let _ = writeln!(out, "bios.vendor={}", string(0x04));
                let _ = writeln!(out, "bios.version={}", string(0x05));
                let _ = writeln!(out, "bios.date={}", string(0x08));
            }
            // Serial (0x07), UUID (0x08..0x18) and SKU (0x19) are skipped on
            // purpose: they name the machine, not the model.
            1 => {
                let _ = writeln!(out, "system.vendor={}", string(0x04));
                let _ = writeln!(out, "system.product={}", string(0x05));
                let _ = writeln!(out, "system.version={}", string(0x06));
                if size > 0x1a {
                    let _ = writeln!(out, "system.family={}", string(0x1a));
                }
            }
            // Serial (0x07) and asset tag (0x08) skipped.
            2 => {
                let _ = writeln!(out, "board.vendor={}", string(0x04));
                let _ = writeln!(out, "board.product={}", string(0x05));
                let _ = writeln!(out, "board.version={}", string(0x06));
            }
            4 => {
                let version = string(0x10);
                if !version.is_empty() {
                    let _ = writeln!(out, "cpu.smbios={version}");
                }
            }
            17 => {
                let Some(raw) = word(0x0c) else { continue_after(&mut at, end); continue };
                let mib = match raw {
                    0 | 0xffff => 0,
                    0x7fff => formatted.get(0x1c..0x20).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64),
                    raw if raw & 0x8000 != 0 => u64::from(raw & 0x7fff) / 1024,
                    raw => u64::from(raw),
                };
                if mib > 0 {
                    modules += 1;
                    let speed = if size > 0x16 { word(0x15).unwrap_or(0) } else { 0 };
                    let _ = writeln!(
                        out,
                        "memory.module={mib} MiB, {}, {speed} MT/s, {} {}",
                        memory_type(formatted.get(0x12).copied().unwrap_or(0)),
                        if size > 0x17 { string(0x17) } else { String::new() },
                        if size > 0x1a { string(0x1a) } else { String::new() }
                    );
                }
            }
            127 => break,
            _ => {}
        }
        continue_after(&mut at, end);
    }
    let _ = writeln!(out, "memory.modules={modules}");
}

/// Next structure: past the double NUL that closes the strings.
fn continue_after(at: &mut usize, end: usize) {
    *at = end + 2;
}

fn memory_type(code: u8) -> &'static str {
    match code {
        0x12 => "DDR",
        0x13 => "DDR2",
        0x18 => "DDR3",
        0x1a => "DDR4",
        0x1b => "LPDDR",
        0x1c => "LPDDR2",
        0x1d => "LPDDR3",
        0x1e => "LPDDR4",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        0x07 => "RAM",
        _ => "other",
    }
}
