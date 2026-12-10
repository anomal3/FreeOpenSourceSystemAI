//! A window and its event loop.
//!
//! A program describes what it draws and how it reacts by implementing [`App`];
//! [`run`] opens the window, waits for the desktop, keeps the loop going and
//! closes the program when the window is closed. The loop redraws after any
//! handler that returns `true`.
//!
//! All sizes are in **layout points** (what [`Ctx::px`](crate::ui::Ctx::px)
//! takes): the desktop multiplies them by the scale of the screen, so a window
//! looks the same on a 1280 and on a 2560 monitor.

pub use user_progs::app::{App, SizeLimits};

use mini_ui::Rect;
use mini_ui::paint::Ctx;
use user_progs::app::{self as frame, Spec};

/// Open a window of about `size` (width, height) layout points and run `app`
/// until the window is closed; never returns.
///
/// * `name` - the short Latin name of the program for the system log;
/// * `title` - the title of the window;
/// * `make` - builds the state of the program once the window is open; it gets
///   the drawing context and the content rectangle of the first frame.
///
/// The size is a wish: on a small screen the window is smaller (never more
/// than about two thirds of the work area).
pub fn run<A: App>(name: &'static str, title: &'static str, size: (u32, u32), make: impl FnOnce(Ctx, Rect) -> A) -> ! {
    run_with_period(name, title, size, 1_000, make)
}

/// Like [`run`], with the period (milliseconds) of [`App::tick`]: how often the
/// program gets fresh system counters and a chance to refresh its data.
pub fn run_with_period<A: App>(
    name: &'static str,
    title: &'static str,
    size: (u32, u32),
    period_ms: u64,
    make: impl FnOnce(Ctx, Rect) -> A,
) -> ! {
    let spec = Spec { name, title, period_ms };
    let info = frame::start(&spec);
    let size = frame::window_size(&info, size);
    frame::run(&spec, &info, size, make)
}

/// Write a line into the system log (the serial line and `dmesg`-like views).
/// Use it for diagnostics; the user does not see it.
pub fn log(line: &str) {
    user_progs::println(line);
}
