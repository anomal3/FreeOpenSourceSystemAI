/* SPDX-License-Identifier: MIT OR Apache-2.0
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * Layout of a FossAi driver written in Rust (crate `fossai-driver`): a
 * position-independent program linked from address 0. The kernel puts the
 * image at a random address and jumps to `fossai_driver_entry`, which applies
 * the RELATIVE relocations (src/start.rs) and calls the driver's `main`.
 *
 * What the loader of the kernel wants: a page holds code or data, never both
 * (each output section below starts on a page of its own). Linked with
 *   -T fossai-driver.ld -z max-page-size=0x1000 -e fossai_driver_entry
 * (`ddk build`, `cargo xtask driver-pkg`). */

ENTRY(fossai_driver_entry)

SECTIONS
{
    . = 0;

    .text ALIGN(0x1000) : {
        __fossai_driver_image_base = .;
        *(.text.fossai_driver_entry)
        *(.text .text.*)
        *(.ltext .ltext.*)
    }

    .rodata ALIGN(0x1000) : {
        *(.rodata .rodata.*)
        *(.lrodata .lrodata.*)
    }

    .rela.dyn : { *(.rela.dyn .rela.*) }
    .dynsym : { *(.dynsym) }
    .dynstr : { *(.dynstr) }
    .hash : { *(.hash) }
    .gnu.hash : { *(.gnu.hash) }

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
