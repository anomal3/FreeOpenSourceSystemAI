// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! # fossai-driver
//!
//! **EN.** Drivers of FossAi written in Rust. A driver is an ordinary program
//! of the system: `drvd` starts it for a PCI card (`<driver> vvvv:dddd
//! <place>`), the program takes the card through the system calls of the
//! kernel, works it from user space and, when it dies, the kernel takes
//! everything back - the system carries on. This crate is the whole runtime of
//! such a program: entry, panic, heap, log, time, and safe wrappers over the
//! driver calls of the kernel.
//!
//! **RU.** Драйверы FossAi на Rust. Драйвер - обычная программа системы:
//! `drvd` запускает её для карты PCI (`<драйвер> vvvv:dddd <место>`),
//! программа берёт карту системными вызовами ядра и ведёт её из пространства
//! пользователя; если она упала, ядро забирает всё назад, а система работает
//! дальше. Этот крейт - вся среда такой программы: вход, паника, куча,
//! журнал, время и безопасные обёртки над вызовами ядра для драйверов.
//!
//! | What / Что | Where / Где |
//! |---|---|
//! | the card, its configuration space, BARs, interrupts / карта, конфигурационное пространство, BAR, прерывания | [`pci::Device`] |
//! | registers (MMIO, volatile) / регистры | [`mmio::Mmio`] |
//! | I/O ports / порты ввода-вывода | [`pci::Ports`] |
//! | DMA memory (physical + virtual address) / память для DMA | [`dma::Dma`] |
//! | a network interface of the system / сетевой интерфейс системы | [`net::NetCard`], [`net::serve`], [`net::NetRing`] |
//! | log / журнал | [`log!`], [`log::Line`] |
//! | time, sleep, delays / время, сон, задержки | [`time`] |
//! | raw system calls / сырые вызовы | [`sys`] |
//!
//! # A driver / Драйвер
//!
//! ```ignore
//! #![no_std]
//! #![no_main]
//! use fossai_driver::prelude::*;
//!
//! fossai_driver::driver_main!(main);
//!
//! fn main(args: Args) -> Result<()> {
//!     let dev = Device::from_args(&args)?;          // the card drvd gave us
//!     log!("revision {:#x}", dev.config_read8(0x08)?);
//!     let regs = dev.map_bar(0)?;                    // BAR 0, uncached
//!     log!("status {:#010x}", regs.read32(0x08));
//!     loop {
//!         if dev.wait_irq(1000)? > 0 { /* the card interrupted */ }
//!     }
//! }
//! ```
//!
//! # Build / Сборка
//!
//! Target `x86_64-unknown-none` with its prebuilt `core` and `alloc` (stable
//! Rust, no `-Zbuild-std`), linked with `fossai-driver.ld` of this crate:
//! `ddk build` on the machine (component `ddk-rust`), `cargo xtask
//! driver-pkg <name>` in the tree of FossAi (`drivers/contrib`). No floating
//! point registers (the target is soft-float), one thread, a stack of 64 KiB
//! - big buffers go to the heap (`alloc::vec!`) or DMA memory.
//!
//! Цель - `x86_64-unknown-none` с готовыми `core` и `alloc` (стабильный
//! Rust, без `-Zbuild-std`), компоновка - `fossai-driver.ld` этого крейта.
//! Один поток, стек 64 КиБ: большие буферы - в кучу или память DMA.
//!
//! # Licence / Лицензия
//!
//! MIT OR Apache-2.0: a driver built on this crate may carry any licence the
//! owner of FossAi takes into the tree (GPL-2.0, GPL-3.0, MIT, Apache-2.0,
//! BSD...). It links no crate of FossAi under GPL-3.0: the numbers of the
//! system calls are written out in [`sys`] (an interface, not code).
//!
//! MIT OR Apache-2.0: драйвер поверх крейта может нести любую лицензию,
//! которую FossAi берёт в дерево. Крейтов FossAi под GPL-3.0 он не
//! линкует: номера вызовов выписаны в [`sys`].

#![no_std]
#![cfg_attr(not(test), deny(unsafe_op_in_unsafe_fn))]

extern crate alloc;

pub mod dma;
pub mod error;
mod heap;
pub mod log;
pub mod mmio;
pub mod net;
pub mod pci;
mod start;
pub mod sys;
pub mod time;

pub use error::{Error, Result};
pub use start::Args;

/// Everything a driver usually needs, in one `use`.
/// Всё, что обычно нужно драйверу, одним `use`.
pub mod prelude {
    pub use crate::dma::Dma;
    pub use crate::error::{Error, Result};
    pub use crate::log;
    pub use crate::mmio::Mmio;
    pub use crate::net::{NetCard, NetRing};
    pub use crate::pci::{Device, Irq, Ports};
    pub use crate::start::Args;
    pub use crate::time::{Deadline, delay_us, sleep_ms, uptime_ms};
    pub use alloc::boxed::Box;
    pub use alloc::string::String;
    pub use alloc::vec;
    pub use alloc::vec::Vec;
}

/// Define the entry of the driver: `fossai_driver::driver_main!(main);` with
/// `fn main(args: Args) -> Result<()>` (or `-> ()`, `-> i64`). The log prefix is the
/// package name; an `Err` is logged and the program exits with 1 (`drvd`
/// sees the driver stop).
///
/// Вход драйвера: `fossai_driver::driver_main!(main);`, где
/// `fn main(args: Args) -> Result<()>` (или `-> ()`, `-> i64`). Приставка журнала - имя
/// пакета; `Err` пишется в журнал, программа выходит с кодом 1.
#[macro_export]
macro_rules! driver_main {
    ($main:path) => {
        /// Called by `fossai_driver_entry` once the image is relocated.
        #[unsafe(no_mangle)]
        pub extern "C" fn fossai_driver_main(argc: usize, argv: *const *const u8) -> ! {
            $crate::log::set_name(env!("CARGO_PKG_NAME"));
            // SAFETY: argc and argv are what the kernel passed to the entry.
            let args = unsafe { $crate::Args::new(argc, argv) };
            let code = $crate::__private::Finish::finish($main(args));
            $crate::sys::exit(code)
        }
    };
}

#[doc(hidden)]
pub mod __private {
    pub use crate::start::Finish;
}
