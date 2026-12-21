// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! Errors: the negative answers of the kernel, and the driver's own.
//! Ошибки: отрицательные ответы ядра и свои ошибки драйвера.

use core::fmt;

/// An error of a call of the kernel (its negative code) or of the driver.
/// Ошибка вызова ядра (его отрицательный код) или самого драйвера.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The kernel answered with this negative code (`sys::ERR_*`).
    /// Ядро ответило этим отрицательным кодом.
    Kernel(i64),
    /// The driver's own failure, with a word on it.
    /// Своя ошибка драйвера, с пояснением.
    Driver(&'static str),
}

/// `Result` with [`Error`].
pub type Result<T, E = Error> = core::result::Result<T, E>;

impl Error {
    /// The answer of a system call: a non-negative value, or the error.
    /// Ответ вызова: неотрицательное значение или ошибка.
    pub fn check(answer: i64) -> Result<u64> {
        if answer < 0 { Err(Self::Kernel(answer)) } else { Ok(answer as u64) }
    }

    /// The kernel's code, if it is one.
    #[must_use]
    pub const fn code(&self) -> Option<i64> {
        match self {
            Self::Kernel(code) => Some(*code),
            Self::Driver(_) => None,
        }
    }

    /// A short name of the kernel's code (`not found`, `taken`...).
    /// Короткое имя кода ядра.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        use crate::sys::*;
        match self {
            Self::Driver(text) => text,
            Self::Kernel(code) => match *code {
                ERR_NO_SYSCALL => "no such system call (an older kernel)",
                ERR_BAD_ADDRESS => "bad address",
                ERR_NOT_FOUND => "not found",
                ERR_PERMISSION => "not allowed (the package needs permissions=devices)",
                ERR_BAD_FD => "bad handle",
                ERR_IO => "input/output error",
                ERR_UNSUPPORTED => "not supported (no MSI and no INTx line?)",
                ERR_EXISTS => "taken (another driver holds the device)",
                ERR_NO_SPACE => "no memory (below the DMA limit)",
                ERR_AGAIN => "try again",
                ERR_LIMIT => "limit reached (devices, DMA memory, interrupt places)",
                _ => "error",
            },
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kernel(code) => write!(f, "{} ({code})", self.name()),
            Self::Driver(text) => f.write_str(text),
        }
    }
}
