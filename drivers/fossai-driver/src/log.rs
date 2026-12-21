// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! The log of the driver: lines on standard output, which `drvd` sends to the
//! kernel log (`dmesg <name>`, `ddk log`).
//!
//! Журнал драйвера: строки на стандартный вывод, их `drvd` отдаёт в журнал
//! ядра (`dmesg <имя>`, `ddk log`).
//!
//! A line goes out in **one** write: a line made of several writes would be cut
//! by the output of other programs. Every line starts with the name of the
//! driver (its package name, set by [`driver_main!`](crate::driver_main)).
//!
//! ```ignore
//! log!("link up, {} Mbit/s", mbit);
//! ```

use core::cell::UnsafeCell;
use core::fmt;

struct Name(UnsafeCell<&'static str>);
// SAFETY: one thread (the driver has no other), set once at the entry.
unsafe impl Sync for Name {}

static NAME: Name = Name(UnsafeCell::new("driver"));

/// The prefix of the lines (the entry sets the package name).
/// Приставка строк журнала (вход ставит имя пакета).
pub fn set_name(name: &'static str) {
    // SAFETY: one thread; called by the entry before anything else.
    unsafe { *NAME.0.get() = name };
}

/// The prefix of the lines.
#[must_use]
pub fn name() -> &'static str {
    // SAFETY: see `set_name`.
    unsafe { *NAME.0.get() }
}

/// A line of the log: `<name>: ` then what is written into it ([`fmt::Write`]),
/// sent by [`Line::end`]. Up to [`Line::MAX`] bytes; a longer one is sent in pieces.
///
/// Строка журнала: `<имя>: `, затем записанное в неё; уходит по [`Line::end`].
pub struct Line {
    buffer: [u8; Line::MAX],
    used: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    /// Bytes of one line.
    pub const MAX: usize = 240;

    /// A new line with the prefix.
    #[must_use]
    pub fn new() -> Self {
        let mut line = Self::bare();
        let _ = fmt::Write::write_str(&mut line, name());
        let _ = fmt::Write::write_str(&mut line, ": ");
        line
    }

    /// A line without the prefix.
    #[must_use]
    pub const fn bare() -> Self {
        Self { buffer: [0; Self::MAX], used: 0 }
    }

    /// End the line and send it.
    pub fn end(mut self) {
        if self.used == Self::MAX {
            self.flush();
        }
        self.buffer[self.used] = b'\n';
        self.used += 1;
        self.flush();
    }

    fn flush(&mut self) {
        if self.used > 0 {
            crate::sys::write(crate::sys::FD_STDOUT, &self.buffer[..self.used]);
            self.used = 0;
        }
    }
}

impl fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for ch in text.chars() {
            let mut utf8 = [0u8; 4];
            let bytes = ch.encode_utf8(&mut utf8).as_bytes();
            // One byte is kept for the line break of `end`.
            if self.used + bytes.len() > Self::MAX - 1 {
                self.flush();
            }
            self.buffer[self.used..self.used + bytes.len()].copy_from_slice(bytes);
            self.used += bytes.len();
        }
        Ok(())
    }
}

/// Write `args` as one line of the log (used by [`log!`]).
pub fn line(args: fmt::Arguments<'_>) {
    let mut line = Line::new();
    let _ = fmt::write(&mut line, args);
    line.end();
}

/// A line of the log, `format!` syntax: `log!("BAR0 {:#x}", base)`.
/// Строка журнала в синтаксисе `format!`.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::log::line(format_args!($($arg)*))
    };
}

/// `aa:bb:cc:dd:ee:ff` for `{}`: `log!("MAC {}", Mac(&mac))`.
pub struct Mac<'a>(pub &'a [u8; 6]);

impl fmt::Display for Mac<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.0;
        write!(f, "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
    }
}
