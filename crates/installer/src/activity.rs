//! What the installation is doing right now, and a heartbeat that keeps the
//! window alive (06.12).
//!
//! The installer is one thread of one firmware application: while a file is
//! being written nothing else runs, so the window used to look frozen between
//! two progress reports (the 40 MiB initrd is one report for many seconds).
//! Two pieces fix it without a second thread:
//!
//! * a periodic firmware timer (`EVT_TIMER`, 50 ms) that is only *polled*;
//! * a hook the disk layer calls on every transfer (`UefiDisk::read/write`)
//!   and the payload reader calls between chunks - whenever the timer has
//!   fired the hook redraws the moving parts (spinner, shimmer on the bar,
//!   the slideshow) and looks at the mouse (dragging the window).
//!
//! So the animation is driven by the clock, not by the copy loop: the loop
//! only gives the hook a chance to run, as often as it does I/O.

use core::cell::{Cell, RefCell};
use core::time::Duration;

use uefi::boot::{self, EventType, TimerTrigger, Tpl};
use uefi::Event;

/// What the status line says, in the installer's words.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// Partition table, formatting.
    Disk,
    /// Copying files; the detail names the file or package.
    Copy,
    /// The boot loader and the boot entry.
    Bootloader,
    /// Settings of the new system.
    Config,
    /// Flushing to the medium.
    Finish,
}

/// Single-threaded cell for a `static` (the installer never runs a second
/// thread, and the firmware timer is polled, not a callback).
struct Local<T>(T);

// SAFETY: UEFI boot services run on one processor at the application level;
// nothing here is touched from an interrupt or a notification function.
unsafe impl<T> Sync for Local<T> {}

static PHASE: Local<Cell<(Phase, &'static str)>> = Local(Cell::new((Phase::Disk, "")));
static TIMER: Local<RefCell<Option<Event>>> = Local(RefCell::new(None));
static HOOK: Local<Cell<Option<&'static dyn Fn()>>> = Local(Cell::new(None));
static BUSY: Local<Cell<bool>> = Local(Cell::new(false));

/// Say what is being done now; `detail` names the file or package (or "").
pub fn set(phase: Phase, detail: &'static str) {
    PHASE.0.set((phase, detail));
}

/// What is being done now.
#[must_use]
pub fn current() -> (Phase, &'static str) {
    PHASE.0.get()
}

/// Has the heartbeat timer fired since the last call.
#[must_use]
pub fn fired() -> bool {
    let guard = TIMER.0.borrow();
    guard.as_ref().is_some_and(|event| boot::check_event(event).unwrap_or(false))
}

/// A chance for the window to move: called by the disk layer and the payload
/// reader. Cheap when the timer has not fired (one firmware call).
pub fn tick() {
    let Some(hook) = HOOK.0.get() else { return };
    if BUSY.0.get() || !fired() {
        return;
    }
    BUSY.0.set(true);
    hook();
    BUSY.0.set(false);
}

/// Run `body` with the heartbeat on: the timer is armed and `hook` is called
/// by [`tick`] every time the timer has fired.
pub fn run_with<R>(hook: &dyn Fn(), body: impl FnOnce() -> R) -> R {
    // SAFETY: the reference is removed again before this function returns,
    // so it never outlives `hook`; only `tick` calls it, on this thread.
    let hook: &'static dyn Fn() = unsafe { core::mem::transmute::<&dyn Fn(), &'static dyn Fn()>(hook) };
    // SAFETY: a plain timer event without a notification function.
    let event = unsafe { boot::create_event(EventType::TIMER, Tpl::APPLICATION, None, None) };
    match event {
        Ok(event) => {
            if boot::set_timer(&event, TimerTrigger::Periodic(Duration::from_millis(50))).is_ok() {
                *TIMER.0.borrow_mut() = Some(event);
                HOOK.0.set(Some(hook));
            } else {
                let _ = boot::close_event(event);
            }
        }
        Err(err) => crate::logln!("[setup] no heartbeat timer ({err:?})"),
    }
    let result = body();
    HOOK.0.set(None);
    if let Some(event) = TIMER.0.borrow_mut().take() {
        let _ = boot::close_event(event);
    }
    result
}
