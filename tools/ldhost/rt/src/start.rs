// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! The entry of the host: relocate itself, then call the program's `main`.
//!
//! The host is linked position-independent from address 0 (`ldhost.ld`), and
//! the kernel puts it at a random address and jumps to `e_entry` with argc and
//! argv in the first two argument registers. Everything that holds an address
//! (the GOT, vtables, pointers in tables) still holds the link-time one; the
//! linker listed those places in `.rela.dyn` as `RELATIVE` relocations, and the
//! entry adds the real start of the image to each of them.
//!
//! Until the loop is done no GOT entry is right, so no Rust code may run: the
//! compiler is free to call `core` through the GOT even from a function made
//! of raw pointers. Hence assembly, a few dozen instructions per architecture,
//! that calls nothing and ends with a direct jump to `ldhost_rt_main` (made by
//! [`entry!`](crate::entry)).
//!
//! A relocation of any other kind, or a packed `DT_RELR` table, is not handled:
//! the entry says so on standard output and exits with 127.

/// `DT_RELA`, `DT_RELASZ`, `DT_RELAENT`, `DT_RELR` and the two `RELATIVE` kinds
/// as the assembly below spells them, checked against their names.
const _: () = {
    const DT_RELA: u64 = 7;
    const DT_RELASZ: u64 = 8;
    const DT_RELAENT: u64 = 9;
    const DT_RELR: u64 = 36;
    const R_X86_64_RELATIVE: u32 = 8;
    const R_AARCH64_RELATIVE: u32 = 1027;
    assert!(DT_RELA == 7 && DT_RELASZ == 8 && DT_RELAENT == 9 && DT_RELR == 36);
    assert!(R_X86_64_RELATIVE == 8 && R_AARCH64_RELATIVE == 1027);
    assert!(crate::abi::SYS_WRITE == 1 && crate::abi::SYS_EXIT == 2 && crate::abi::FD_STDOUT == 1);
};

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".pushsection .rodata.ldhost_rt_entry, \"a\"",
    "ldhost_rt_bad_text:",
    ".ascii \"ldhost: cannot relocate itself (not a RELATIVE relocation, or DT_RELR)\\n\"",
    "ldhost_rt_bad_text_end:",
    ".popsection",
    "",
    ".pushsection .text.ldhost_rt_entry, \"ax\", @progbits",
    ".globl ldhost_rt_entry",
    ".type ldhost_rt_entry, @function",
    "ldhost_rt_entry:",
    // argc (rdi) and argv (rsi) go to `ldhost_rt_main` untouched.
    "    push rdi",
    "    push rsi",
    // r8 - where the image is; r9 - walks the dynamic table.
    "    lea r8, [rip + __ldhost_image_base]",
    "    lea r9, [rip + _DYNAMIC]",
    // r10 - DT_RELA, r11 - DT_RELASZ, rcx - DT_RELAENT (24 unless said).
    "    xor r10d, r10d",
    "    xor r11d, r11d",
    "    mov ecx, 24",
    "ldhost_rt_dynamic:",
    "    mov rax, [r9]",
    "    mov rdx, [r9 + 8]",
    "    add r9, 16",
    "    test rax, rax",
    "    jz ldhost_rt_dynamic_end",
    "    cmp rax, 7",
    "    cmove r10, rdx",
    "    cmp rax, 8",
    "    cmove r11, rdx",
    "    cmp rax, 9",
    "    cmove rcx, rdx",
    "    cmp rax, 36",
    "    je ldhost_rt_bad",
    "    jmp ldhost_rt_dynamic",
    "ldhost_rt_dynamic_end:",
    "    test r10, r10",
    "    jz ldhost_rt_go",
    "    test rcx, rcx",
    "    jz ldhost_rt_bad",
    // r10 - the entry, r11 - the end of the table, both at the real address.
    "    add r10, r8",
    "    add r11, r10",
    "ldhost_rt_relocate:",
    "    cmp r10, r11",
    "    jae ldhost_rt_go",
    // The kind is the low half of r_info.
    "    cmp dword ptr [r10 + 8], 8",
    "    jne ldhost_rt_bad",
    "    mov rax, [r10]",
    "    mov rdx, [r10 + 16]",
    "    add rdx, r8",
    "    mov [r8 + rax], rdx",
    "    add r10, rcx",
    "    jmp ldhost_rt_relocate",
    "ldhost_rt_go:",
    "    pop rsi",
    "    pop rdi",
    "    jmp ldhost_rt_main",
    "ldhost_rt_bad:",
    "    mov eax, 1",
    "    mov edi, 1",
    "    lea rsi, [rip + ldhost_rt_bad_text]",
    "    lea rdx, [rip + ldhost_rt_bad_text_end]",
    "    sub rdx, rsi",
    "    int 0x80",
    "    mov eax, 2",
    "    mov edi, 127",
    "    int 0x80",
    "    ud2",
    ".size ldhost_rt_entry, . - ldhost_rt_entry",
    ".popsection",
);

#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".pushsection .rodata.ldhost_rt_entry, \"a\"",
    "ldhost_rt_bad_text:",
    ".ascii \"ldhost: cannot relocate itself (not a RELATIVE relocation, or DT_RELR)\\n\"",
    "ldhost_rt_bad_text_end:",
    ".popsection",
    "",
    ".pushsection .text.ldhost_rt_entry, \"ax\", %progbits",
    ".globl ldhost_rt_entry",
    ".type ldhost_rt_entry, %function",
    "ldhost_rt_entry:",
    // argc (x0) and argv (x1) are not touched at all.
    // x9 - where the image is; x10 - walks the dynamic table.
    "    adrp x9, __ldhost_image_base",
    "    add x9, x9, :lo12:__ldhost_image_base",
    "    adrp x10, _DYNAMIC",
    "    add x10, x10, :lo12:_DYNAMIC",
    // x11 - DT_RELA, x12 - DT_RELASZ, x13 - DT_RELAENT (24 unless said).
    "    mov x11, xzr",
    "    mov x12, xzr",
    "    mov x13, #24",
    "ldhost_rt_dynamic:",
    "    ldp x14, x15, [x10], #16",
    "    cbz x14, ldhost_rt_dynamic_end",
    "    cmp x14, #7",
    "    csel x11, x15, x11, eq",
    "    cmp x14, #8",
    "    csel x12, x15, x12, eq",
    "    cmp x14, #9",
    "    csel x13, x15, x13, eq",
    "    cmp x14, #36",
    "    b.eq ldhost_rt_bad",
    "    b ldhost_rt_dynamic",
    "ldhost_rt_dynamic_end:",
    "    cbz x11, ldhost_rt_go",
    "    cbz x13, ldhost_rt_bad",
    "    add x11, x11, x9",
    "    add x12, x12, x11",
    "ldhost_rt_relocate:",
    "    cmp x11, x12",
    "    b.hs ldhost_rt_go",
    "    ldr w14, [x11, #8]",
    "    cmp w14, #1027",
    "    b.ne ldhost_rt_bad",
    "    ldr x14, [x11]",
    "    ldr x15, [x11, #16]",
    "    add x15, x15, x9",
    "    str x15, [x9, x14]",
    "    add x11, x11, x13",
    "    b ldhost_rt_relocate",
    "ldhost_rt_go:",
    "    b ldhost_rt_main",
    "ldhost_rt_bad:",
    "    mov x0, #1",
    "    adrp x1, ldhost_rt_bad_text",
    "    add x1, x1, :lo12:ldhost_rt_bad_text",
    "    adrp x2, ldhost_rt_bad_text_end",
    "    add x2, x2, :lo12:ldhost_rt_bad_text_end",
    "    sub x2, x2, x1",
    "    mov x8, #1",
    "    svc #0",
    "    mov x0, #127",
    "    mov x8, #2",
    "    svc #0",
    "    brk #0",
    ".size ldhost_rt_entry, . - ldhost_rt_entry",
    ".popsection",
);

/// Define the host's entry: `ldhost_rt::entry!(main)` with
/// `fn main(args: ldhost_rt::Args) -> !`.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        /// Called by `ldhost_rt_entry` once the image is relocated.
        #[unsafe(no_mangle)]
        pub extern "C" fn ldhost_rt_main(argc: usize, argv: *const *const u8) -> ! {
            // SAFETY: argc and argv are what the kernel passed to the entry.
            let args = unsafe { $crate::Args::new(argc, argv) };
            $main(args)
        }
    };
}

/// Longest argument looked at when searching for its terminating zero.
const MAX_ARG_LEN: usize = 4096;

/// The command line as the kernel passed it: count and an array of pointers to
/// zero-terminated strings on the program's stack.
pub struct Args {
    argc: usize,
    argv: *const *const u8,
}

impl Args {
    /// # Safety
    ///
    /// Only with the values the kernel gave the entry: `argv` points to `argc`
    /// zero-terminated strings.
    #[must_use]
    pub const unsafe fn new(argc: usize, argv: *const *const u8) -> Self {
        Self { argc, argv }
    }

    /// How many, the zeroth (the path) included.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.argc
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.argc == 0
    }

    /// Argument `index`, if there is one and it is UTF-8.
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
        // SAFETY: inside the string the kernel put on the stack; the limit keeps
        // the search there even without a zero.
        while len < MAX_ARG_LEN && unsafe { text.add(len).read() } != 0 {
            len += 1;
        }
        // SAFETY: `len` bytes from `text` were just read.
        core::str::from_utf8(unsafe { core::slice::from_raw_parts(text, len) }).ok()
    }
}
