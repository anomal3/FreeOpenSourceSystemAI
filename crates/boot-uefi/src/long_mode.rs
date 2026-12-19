//! From the 32-bit firmware into the 64-bit kernel (19.12, `BOOTIA32.EFI`).
//!
//! Machines like the Intel Compute Stick STK1AW32SC (Atom x5-Z8300) have a
//! 64-bit processor but a 32-bit (IA32) UEFI: the firmware only starts
//! `\EFI\BOOT\BOOTIA32.EFI` and runs it in 32-bit protected mode. The loader
//! built for `i686-unknown-uefi` does everything the 64-bit one does, and at
//! the very end, after `ExitBootServices`, switches the processor to long
//! mode itself - what Linux calls the EFI mixed mode - and jumps to the
//! kernel exactly as the 64-bit loader calls it (`extern "sysv64"`, the
//! `BootInfo` address in RDI).
//!
//! The kernel starts on the page tables it finds (the identity map of the
//! 64-bit firmware, `kernel/src/arch/x86_64/paging.rs`) and builds its own
//! soon after. So here: an identity map of 2 MiB pages over all of the
//! physical address space the memory map names (at least 4 GiB: RAM, the
//! framebuffer, ACPI, MMIO), allocated below 4 GiB before the exit, plus a
//! GDT with a 64-bit code segment. UEFI runtime services are 32-bit here and
//! the kernel never calls them (the clock is read before the exit).

use uefi::boot::{self, AllocateType, MemoryType, PAGE_SIZE};
use uefi::mem::memory_map::MemoryMap;

use crate::Aborted;

const GIB: u64 = 1 << 30;
const TWO_MIB: u64 = 2 << 20;
/// Present, writable.
const TABLE: u64 = 0b11;
/// Present, writable, 2 MiB page.
const LARGE: u64 = 0x83;
/// One PDPT: 512 GiB.
const MAX_GIB: u64 = 512;

/// The GDT of the switch: null, 64-bit code (0x08), data (0x10). The kernel
/// loads its own right away.
static GDT: [u64; 3] = [0, 0x00AF_9A00_0000_FFFF, 0x00CF_9200_0000_FFFF];

#[repr(C, packed)]
struct Gdtr {
    limit: u16,
    base: u32,
}

/// Page tables ready for the switch.
pub struct LongMode {
    pml4: u32,
    gib: u64,
}

impl LongMode {
    /// Builds the identity map. Must run before `ExitBootServices` (it
    /// allocates) - it may print.
    pub fn prepare() -> Result<Self, Aborted> {
        let top = match boot::memory_map(MemoryType::LOADER_DATA) {
            Ok(map) => map
                .entries()
                .map(|d| d.phys_start.saturating_add(d.page_count.saturating_mul(PAGE_SIZE as u64)))
                .max()
                .unwrap_or(0),
            Err(err) => {
                println!("  [ia32] cannot read the memory map ({err:?})");
                return Err(Aborted);
            }
        };
        let gib = top.div_ceil(GIB).clamp(4, MAX_GIB);
        // PML4 + PDPT + one page directory per GiB, all below 4 GiB: the
        // switch writes CR3 from a 32-bit register.
        let pages = 2 + gib as usize;
        let block = match boot::allocate_pages(AllocateType::MaxAddress(0xFFFF_F000), MemoryType::LOADER_DATA, pages) {
            Ok(block) => block,
            Err(err) => {
                println!("  [ia32] cannot allocate {pages} pages for the page tables ({err:?})");
                return Err(Aborted);
            }
        };
        let base = block.as_ptr() as usize;
        let table = |n: usize| (base + n * PAGE_SIZE) as *mut u64;
        // SAFETY: `pages` pages of our own, identity-mapped (UEFI), 4 KiB
        // aligned; every table is one page of 512 entries.
        unsafe {
            core::ptr::write_bytes(block.as_ptr(), 0, pages * PAGE_SIZE);
            table(0).write(table(1) as usize as u64 | TABLE);
            for g in 0..gib as usize {
                table(1).add(g).write(table(2 + g) as usize as u64 | TABLE);
                for m in 0..512u64 {
                    table(2 + g).add(m as usize).write(g as u64 * GIB + m * TWO_MIB | LARGE);
                }
            }
        }
        println!("  [ia32] 32-bit firmware: identity map of {gib} GiB at {base:#010x}, switching to long mode at the jump");
        Ok(Self { pml4: base as u32, gib })
    }

    /// Switches to long mode and enters the kernel. After `ExitBootServices`:
    /// no output, no allocation.
    pub fn enter(self, entry: u64, info: u64) -> ! {
        let _ = self.gib;
        let gdtr = Gdtr { limit: (core::mem::size_of_val(&GDT) - 1) as u16, base: GDT.as_ptr() as usize as u32 };
        // SAFETY: the tables map everything the kernel touches first (see the
        // module); `entry` and `info` are below 4 GiB (the 32-bit firmware
        // gives nothing higher, checked by the caller); the GDT and its
        // register live in this image / on this stack, identity-mapped.
        unsafe { switch(self.pml4, info as u32, entry as u32, &raw const gdtr) }
    }
}

/// cdecl: `[esp+4]` PML4, `+8` BootInfo, `+12` kernel entry, `+16` GDTR.
#[unsafe(naked)]
unsafe extern "C" fn switch(pml4: u32, info: u32, entry: u32, gdtr: *const Gdtr) -> ! {
    core::arch::naked_asm!(
        "cli",
        "mov esi, [esp + 4]",
        "mov edi, [esp + 8]",
        "mov ebx, [esp + 12]",
        "mov edx, [esp + 16]",
        "lgdt [edx]",
        // Paging off (EFER.LME may only change with CR0.PG clear).
        "mov eax, cr0",
        "and eax, 0x7FFFFFFF",
        "mov cr0, eax",
        // PAE on, our tables.
        "mov eax, cr4",
        "or eax, 0x20",
        "mov cr4, eax",
        "mov cr3, esi",
        // EFER.LME.
        "mov ecx, 0xC0000080",
        "rdmsr",
        "or eax, 0x100",
        "wrmsr",
        // Paging on: long mode, compatibility submode.
        "mov eax, cr0",
        "or eax, 0x80000001",
        "mov cr0, eax",
        // Far return into the 64-bit code segment, position-independent: the
        // `call` pushes the address of the 64-bit code right after it, and
        // `retf` at 2 takes it together with the selector pushed before.
        "push 0x08",
        "call 2f",
        ".code64",
        "mov ax, 0x10",
        "mov ds, ax",
        "mov es, ax",
        "mov ss, ax",
        "mov fs, ax",
        "mov gs, ax",
        // Zero-extend the stack, align it as after a `call` (SysV).
        "mov esp, esp",
        "and rsp, -16",
        "push 0",
        "mov edi, edi",
        "mov eax, ebx",
        "jmp rax",
        ".code32",
        "2:",
        "retf",
    )
}
