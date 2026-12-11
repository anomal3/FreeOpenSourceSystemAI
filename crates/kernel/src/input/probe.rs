//! What the PS/2 controller found on its two ports, for the device census.
//!
//! The i8042 driver (`arch/x86_64/i8042.rs`) leaves here what it learned at
//! start-up: whether the keyboard port answered, and what sits on the second
//! port (a Synaptics touchpad it drives, an Elantech or ALPS one it only
//! names, or an ordinary mouse). `devices::report` prints it as `input`
//! lines; the bug report and the device manager show them. Nothing here talks
//! to hardware.

use crate::sync::SpinLock;

/// The pointer on the second PS/2 port.
#[derive(Clone, Copy)]
pub struct Ps2Pointer {
    /// `Synaptics`, `Elantech`, `ALPS`, or empty for an ordinary mouse.
    pub kind: &'static str,
    /// Device ID after the reset (0 ordinary, 3 wheel, 4 five buttons).
    pub mouse_id: u8,
}

/// What the PS/2 controller serves.
#[derive(Clone, Copy)]
pub struct Ps2 {
    /// The keyboard port was set up.
    pub keyboard: bool,
    pub pointer: Option<Ps2Pointer>,
}

static PS2: SpinLock<Ps2> = SpinLock::new(Ps2 { keyboard: false, pointer: None });

/// The i8042 driver set the keyboard port up.
pub fn set_keyboard(present: bool) {
    PS2.lock().keyboard = present;
}

/// The i8042 driver found a pointer on the second port.
pub fn set_pointer(kind: &'static str, mouse_id: u8) {
    PS2.lock().pointer = Some(Ps2Pointer { kind, mouse_id });
}

/// What the i8042 driver reported (nothing on a machine without PS/2).
#[must_use]
pub fn ps2() -> Ps2 {
    *PS2.lock()
}
