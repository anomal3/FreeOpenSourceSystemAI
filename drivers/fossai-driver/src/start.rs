// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! The entry: relocate the image, call `main`; the command line; the panic.
//! Вход: перемещения образа, вызов `main`; командная строка; паника.
//!
//! The driver is linked position-independent from address 0
//! (`fossai-driver.ld`); the kernel puts it at a random address and jumps to
//! `e_entry` with argc and argv in the first two argument registers. Every
//! stored address still holds its link-time value: the linker listed those
//! places in `.rela.dyn` as `RELATIVE` relocations, and the entry adds the
//! real start of the image to each. Until that is done no Rust code may run
//! (the compiler may reach `core` through the GOT), so the loop is assembly
//! ending with a jump to `fossai_driver_main` of [`driver_main!`](crate::driver_main).
//! Another kind of relocation, or a packed `DT_RELR` table, ends the program
//! with 127 and a line on standard output.

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
core::arch::global_asm!(
    ".pushsection .rodata.fossai_driver_entry, \"a\"",
    "fossai_driver_bad_text:",
    ".ascii \"fossai-driver: cannot relocate the image (not a RELATIVE relocation, or DT_RELR)\\n\"",
    "fossai_driver_bad_text_end:",
    ".popsection",
    "",
    ".pushsection .text.fossai_driver_entry, \"ax\", @progbits",
    ".globl fossai_driver_entry",
    ".type fossai_driver_entry, @function",
    "fossai_driver_entry:",
    "    push rdi",
    "    push rsi",
    // r8 - the image, r9 - the dynamic table.
    "    lea r8, [rip + __fossai_driver_image_base]",
    "    lea r9, [rip + _DYNAMIC]",
    // r10 - DT_RELA, r11 - DT_RELASZ, rcx - DT_RELAENT.
    "    xor r10d, r10d",
    "    xor r11d, r11d",
    "    mov ecx, 24",
    "2:",
    "    mov rax, [r9]",
    "    mov rdx, [r9 + 8]",
    "    add r9, 16",
    "    test rax, rax",
    "    jz 3f",
    "    cmp rax, 7",
    "    cmove r10, rdx",
    "    cmp rax, 8",
    "    cmove r11, rdx",
    "    cmp rax, 9",
    "    cmove rcx, rdx",
    "    cmp rax, 36",
    "    je 6f",
    "    jmp 2b",
    "3:",
    "    test r10, r10",
    "    jz 5f",
    "    test rcx, rcx",
    "    jz 6f",
    "    add r10, r8",
    "    add r11, r10",
    "4:",
    "    cmp r10, r11",
    "    jae 5f",
    // R_X86_64_RELATIVE = 8, the low half of r_info.
    "    cmp dword ptr [r10 + 8], 8",
    "    jne 6f",
    "    mov rax, [r10]",
    "    mov rdx, [r10 + 16]",
    "    add rdx, r8",
    "    mov [r8 + rax], rdx",
    "    add r10, rcx",
    "    jmp 4b",
    "5:",
    "    pop rsi",
    "    pop rdi",
    // The stack is 16-byte aligned again, as at the entry.
    "    jmp fossai_driver_main",
    "6:",
    "    mov eax, 1",
    "    mov edi, 1",
    "    lea rsi, [rip + fossai_driver_bad_text]",
    "    lea rdx, [rip + fossai_driver_bad_text_end]",
    "    sub rdx, rsi",
    "    int 0x80",
    "    mov eax, 2",
    "    mov edi, 127",
    "    int 0x80",
    "    ud2",
    ".size fossai_driver_entry, . - fossai_driver_entry",
    ".popsection",
);

/// What `main` may return: `()`, `Result<()>`, an exit code.
/// Что может вернуть `main`.
pub trait Finish {
    /// The exit code; an error is logged first.
    fn finish(self) -> i64;
}

impl Finish for () {
    fn finish(self) -> i64 {
        0
    }
}

impl Finish for i64 {
    fn finish(self) -> i64 {
        self
    }
}

impl Finish for crate::Result<()> {
    fn finish(self) -> i64 {
        match self {
            Ok(()) => 0,
            Err(error) => {
                crate::log!("stopped: {error}");
                1
            }
        }
    }
}

/// Longest argument looked at.
const MAX_ARG_LEN: usize = 4096;

/// The command line as the kernel passed it. `drvd` starts a driver as
/// `<program> vvvv:dddd <place>` - see [`Args::pci_id`], [`Args::place`].
///
/// Командная строка от ядра. `drvd` запускает драйвер как
/// `<программа> vvvv:dddd <место>`.
pub struct Args {
    argc: usize,
    argv: *const *const u8,
}

impl Args {
    /// # Safety
    ///
    /// Only with the values the kernel gave the entry.
    #[doc(hidden)]
    #[must_use]
    pub const unsafe fn new(argc: usize, argv: *const *const u8) -> Self {
        Self { argc, argv }
    }

    /// How many, the program's path included.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.argc
    }

    /// No arguments at all.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.argc == 0
    }

    /// Argument `index` (0 - the path), if there is one and it is UTF-8.
    /// Аргумент номер `index` (0 - путь программы).
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&str> {
        if index >= self.argc || self.argv.is_null() {
            return None;
        }
        // SAFETY: `index < argc`, the array is the kernel's (see `new`).
        let text = unsafe { self.argv.add(index).read_unaligned() };
        if text.is_null() {
            return None;
        }
        let mut len = 0;
        // SAFETY: inside the string the kernel put on the stack; the limit
        // keeps the search there even without a zero.
        while len < MAX_ARG_LEN && unsafe { text.add(len).read() } != 0 {
            len += 1;
        }
        // SAFETY: `len` bytes from `text` were just read.
        core::str::from_utf8(unsafe { core::slice::from_raw_parts(text, len) }).ok()
    }

    /// `vvvv:dddd` of the first argument (the card `drvd` gives the driver).
    /// Карта из первого аргумента.
    #[must_use]
    pub fn pci_id(&self) -> Option<(u16, u16)> {
        parse_pci(self.get(1)?)
    }

    /// The place on the bus, `0000:00:04.0` (second argument).
    #[must_use]
    pub fn place(&self) -> &str {
        self.get(2).unwrap_or("0000:00:00.0")
    }
}

/// `vvvv:dddd` (hex) -> `(vendor, device)`.
#[must_use]
pub fn parse_pci(text: &str) -> Option<(u16, u16)> {
    let (vendor, device) = text.split_once(':')?;
    if vendor.len() != 4 || device.len() != 4 {
        return None;
    }
    Some((u16::from_str_radix(vendor, 16).ok()?, u16::from_str_radix(device, 16).ok()?))
}

/// A panic of a driver: say where, and end the process. The kernel takes the
/// card back (bus mastering off first), `drvd` sees the driver stop.
#[cfg(target_os = "none")]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    let mut line = crate::log::Line::new();
    let _ = core::fmt::Write::write_str(&mut line, "panic");
    if let Some(at) = info.location() {
        let _ = core::fmt::write(&mut line, format_args!(" at {}:{}:{}", at.file(), at.line(), at.column()));
    }
    let _ = core::fmt::write(&mut line, format_args!(": {}", info.message()));
    line.end();
    crate::sys::exit(101)
}

#[cfg(test)]
mod tests {
    use super::parse_pci;

    #[test]
    fn pci_ids() {
        assert_eq!(parse_pci("8086:100e"), Some((0x8086, 0x100e)));
        assert_eq!(parse_pci("8086:100"), None);
        assert_eq!(parse_pci("zzzz:100e"), None);
    }
}
