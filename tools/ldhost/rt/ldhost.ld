/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * Layout of the Linux driver host (`ldhost`), a position-independent program.
 *
 * Linked from address 0; the kernel puts the image at a random address and the
 * entry (`ldhost_rt_entry`, `src/start.rs`) applies the RELATIVE relocations.
 *
 * What the kernel's loader wants (ABI ядра FossAi):
 * - a page holds code or data, never both: code, read-only data and writable
 *   data start on their own pages (the alignment is an attribute of the output
 *   section, so the linker cannot pull a section back into the page before);
 * - `__stack_chk_guard` - the first word of the process page, a read-only page
 *   the kernel maps into every program at 0x8060c00000 and fills with random
 *   bytes before the entry (`abi::PROCESS_PAGE`).
 *
 * Both `.x` and `.lx` names are caught: with a large code model the compiler
 * puts things into `.ltext`, `.lrodata`, `.lbss`. Anything left as an orphan
 * would be placed by the linker's own rules. */

ENTRY(ldhost_rt_entry)

__stack_chk_guard = 0x0000008060c00000;

SECTIONS
{
    . = 0;

    .text ALIGN(0x1000) : {
        /* The start of the image, for the entry's relocation loop. */
        __ldhost_image_base = .;
        *(.text.ldhost_rt_entry)
        *(.text .text.*)
        *(.ltext .ltext.*)
    }

    .rodata ALIGN(0x1000) : {
        *(.rodata .rodata.*)
        *(.lrodata .lrodata.*)
    }

    /* What `-pie` leaves; only the entry reads it. */
    .rela.dyn : { *(.rela.dyn .rela.*) }
    .dynsym : { *(.dynsym) }
    .dynstr : { *(.dynstr) }
    .hash : { *(.hash) }
    .gnu.hash : { *(.gnu.hash) }

    /* Everything the entry writes (the GOT, vtables, pointers) and the rest of
     * the writable data. */
    .data ALIGN(0x1000) : {
        *(.data .data.*)
        *(.ldata .ldata.*)
        *(.got .got.plt)
    }
    .data.rel.ro : { *(.data.rel.ro .data.rel.ro.*) }
    .dynamic : { *(.dynamic) }
    .init_array : { KEEP(*(.init_array .init_array.*)) }
    .fini_array : { KEEP(*(.fini_array .fini_array.*)) }
    .tdata : { *(.tdata .tdata.*) }
    .tbss : { *(.tbss .tbss.*) }

    .bss ALIGN(0x10) : {
        *(.bss .bss.*)
        *(.lbss .lbss.*)
        *(COMMON)
    }

    /DISCARD/ : {
        *(.eh_frame)
        *(.eh_frame_hdr)
        *(.comment)
        *(.note .note.*)
    }
}
