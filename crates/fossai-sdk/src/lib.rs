//! # FossAi SDK
//!
//! A thin, versioned facade over the libraries the system programs are built
//! with, for programs written by somebody else. Nothing here is a second
//! implementation: every function calls what `Files`, `Notepad` and the other
//! programs of the system already call. What the facade adds is a **name that
//! does not move** (see `docs/sdk/COMPAT.md`) and a smaller surface to learn.
//!
//! A program is `#![no_std]` + `#![no_main]`, names its entry with [`entry!`]
//! and opens a window with [`app::run`]:
//!
//! ```ignore
//! #![no_std]
//! #![no_main]
//! extern crate alloc;
//! use fossai_sdk::prelude::*;
//!
//! struct Hello;
//! impl App for Hello {
//!     fn draw(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
//!         s.fill(area, ui::window_background());
//!         ui::text(ctx, s, Role::Title, 16, 16, "Hello, FossAi", ctx.palette.ink);
//!     }
//! }
//! fossai_sdk::entry!(main);
//! fn main() { app::run("hello", "Hello", (480, 320), |_, _| Hello) }
//! ```
//!
//! Modules: [`app`] (window and event loop), [`ui`] (drawing), [`input`]
//! (keys), [`notify`], [`tray`], [`dialog`] (file dialog), [`fs`] (files),
//! [`permissions`], [`system`] (information), [`raw`] (not stable).

#![no_std]

extern crate alloc;

pub mod app;
pub mod dialog;
pub mod fs;
pub mod input;
pub mod notify;
pub mod permissions;
pub mod raw;
pub mod system;
pub mod tray;
pub mod ui;

/// Version of this API. It grows by one when something is **added** and never
/// changes while the old names keep their meaning; a break would be a new
/// major crate name (`docs/sdk/COMPAT.md`). A program may compare it with
/// [`system::api_version`] of the system it runs on.
pub const API_VERSION: u32 = 1;

/// Why a call of the SDK failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// No such file or directory.
    NotFound,
    /// The program has no right to do this (account or package permission).
    PermissionDenied,
    /// The name is taken.
    AlreadyExists,
    /// The disk is full.
    NoSpace,
    /// The system (or this version of it) cannot do this; see the module docs.
    Unsupported,
    /// The argument makes no sense (a bad path, not UTF-8).
    InvalidInput,
    /// Input/output error of the device.
    Io,
    /// Another error: the raw (negative) code of `user_abi`.
    Other(i64),
}

impl Error {
    /// Translate a negative result code of a system call.
    #[must_use]
    pub fn from_code(code: i64) -> Self {
        match code {
            user_abi::ERR_NOT_FOUND => Self::NotFound,
            user_abi::ERR_PERMISSION => Self::PermissionDenied,
            user_abi::ERR_EXISTS => Self::AlreadyExists,
            user_abi::ERR_NO_SPACE => Self::NoSpace,
            user_abi::ERR_UNSUPPORTED => Self::Unsupported,
            user_abi::ERR_IO => Self::Io,
            user_abi::ERR_BAD_PATH => Self::InvalidInput,
            other => Self::Other(other),
        }
    }

    /// A short English description.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::NotFound => "not found",
            Self::PermissionDenied => "permission denied",
            Self::AlreadyExists => "already exists",
            Self::NoSpace => "no space left",
            Self::Unsupported => "not supported by this system",
            Self::InvalidInput => "invalid input",
            Self::Io => "input/output error",
            Self::Other(_) => "system error",
        }
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Other(code) => write!(f, "system error {code}"),
            other => f.write_str(other.text()),
        }
    }
}

/// Result of the SDK calls.
pub type Result<T> = core::result::Result<T, Error>;

/// Name the entry function of the program: `fossai_sdk::entry!(main);` where
/// `fn main()` returns `()` (a program that returns exits with code 0) or
/// never returns (as [`app::run`] does).
///
/// The system starts a program at `_start`; the macro writes it. The crate of
/// the program must be `#![no_std]` and `#![no_main]`.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn _start(_argc: usize, _argv: *const *const u8) -> ! {
            let main: fn() = $main;
            main();
            $crate::system::exit(0)
        }
    };
}

/// Everything a window program usually needs.
pub mod prelude {
    pub use crate::app::{self, App, SizeLimits};
    pub use crate::input::Key;
    pub use crate::ui::{self, Color, Ctx, Rect, Role, Surface};
    pub use crate::{API_VERSION, Error, Result, fs, notify, permissions, system};
    pub use alloc::string::{String, ToString};
    pub use alloc::vec::Vec;
}
