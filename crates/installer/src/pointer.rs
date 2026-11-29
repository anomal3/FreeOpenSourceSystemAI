//! Mouse, touchpad and touch screen through the firmware (29.11).
//!
//! The same idea as `keys`: the firmware already has a driver for whatever
//! pointer the machine has, and the installer only asks it. Two protocols:
//!
//! * `EFI_SIMPLE_POINTER_PROTOCOL` - a mouse or a touchpad, relative counts.
//!   One count is taken as one screen point: the firmware's "counts per mm"
//!   differs from mouse to mouse and makes no difference to someone pointing at
//!   a button, while a fixed scale is what the test bench relies on (it moves
//!   the pointer by exact deltas, `xtask/src/harness/aim.rs`).
//! * `EFI_ABSOLUTE_POINTER_PROTOCOL` - a touch screen or a tablet: the position
//!   is scaled from the device's range onto the screen.
//!
//! Firmware connects only the console devices at boot, and a USB mouse is not
//! always one of them: before looking for the protocols every controller is
//! connected recursively, so drivers that exist get bound. A machine without
//! any pointer is fine - the wizard works from the keyboard as well.

use alloc::vec::Vec;

use uefi::boot::{self, ScopedProtocol};
use uefi::proto::console::pointer::Pointer as SimplePointer;
use uefi::proto::unsafe_protocol;
use uefi::{Handle, Status};

use crate::logln;

/// `EFI_ABSOLUTE_POINTER_MODE`.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct AbsoluteMode {
    min_x: u64,
    min_y: u64,
    min_z: u64,
    max_x: u64,
    max_y: u64,
    max_z: u64,
    attributes: u32,
}

/// `EFI_ABSOLUTE_POINTER_STATE`.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct AbsoluteState {
    x: u64,
    y: u64,
    z: u64,
    buttons: u32,
}

/// `EFI_ABSOLUTE_POINTER_PROTOCOL` (uefi-rs 0.39 has only the raw struct,
/// which the installer cannot name without one more dependency).
#[repr(C)]
#[unsafe_protocol("8d59d32b-c655-4ae9-9b15-f25904992a43")]
struct AbsolutePointer {
    reset: unsafe extern "efiapi" fn(this: *mut AbsolutePointer, extended: u8) -> Status,
    get_state: unsafe extern "efiapi" fn(this: *const AbsolutePointer, state: *mut AbsoluteState) -> Status,
    wait_for_input: *mut core::ffi::c_void,
    mode: *const AbsoluteMode,
}

/// What happened since the last poll.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Update {
    pub moved: bool,
    /// The left button went down / up.
    pub pressed: bool,
    pub released: bool,
    /// Wheel clicks, positive away from the user.
    pub wheel: i32,
}

/// All pointers of the machine and where the pointer is.
pub struct Pointers {
    simple: Vec<ScopedProtocol<SimplePointer>>,
    absolute: Vec<(ScopedProtocol<AbsolutePointer>, AbsoluteMode)>,
    pub x: i32,
    pub y: i32,
    width: i32,
    height: i32,
    /// Left button as last seen, per device kind (a touch and a mouse can be
    /// held at the same time; any of them counts).
    down: bool,
    wheel_rest: i32,
}

impl Pointers {
    /// Find the pointers. The position starts in the middle of the screen, as
    /// the system desktop puts it (and as the test bench assumes).
    pub fn open(width: u32, height: u32) -> Self {
        connect_all();
        // The console splitter puts a virtual pointer of each kind on the
        // ConIn handle, next to the keyboard: it is there with no mouse at all
        // (QEMU's OVMF has no mouse driver) and reports nothing once the real
        // devices are opened exclusively here - only real devices count.
        let consoles = handles::<uefi::proto::console::text::Input>();
        let mut simple = Vec::new();
        for handle in handles::<SimplePointer>().into_iter().filter(|h| !consoles.contains(h)) {
            match boot::open_protocol_exclusive::<SimplePointer>(handle) {
                Ok(mut pointer) => {
                    let _ = pointer.reset(false);
                    let mode = *pointer.mode();
                    logln!(
                        "[pointer] mouse: resolution {}x{}x{}, buttons {:?}",
                        mode.resolution[0],
                        mode.resolution[1],
                        mode.resolution[2],
                        mode.has_button
                    );
                    simple.push(pointer);
                }
                Err(err) => logln!("[pointer] cannot open a simple pointer: {err:?}"),
            }
        }
        let mut absolute = Vec::new();
        for handle in handles::<AbsolutePointer>().into_iter().filter(|h| !consoles.contains(h)) {
            match boot::open_protocol_exclusive::<AbsolutePointer>(handle) {
                Ok(pointer) => {
                    // SAFETY: the firmware owns `mode` for as long as the
                    // protocol is open; it is only read here.
                    let mode = unsafe { pointer.mode.as_ref() }.copied().unwrap_or_default();
                    logln!(
                        "[pointer] absolute: x {}..{}, y {}..{}",
                        mode.min_x,
                        mode.max_x,
                        mode.min_y,
                        mode.max_y
                    );
                    if mode.max_x > mode.min_x && mode.max_y > mode.min_y {
                        absolute.push((pointer, mode));
                    }
                }
                Err(err) => logln!("[pointer] cannot open an absolute pointer: {err:?}"),
            }
        }
        logln!("[pointer] {} mouse(s), {} absolute pointer(s)", simple.len(), absolute.len());
        Self {
            simple,
            absolute,
            x: (width / 2) as i32,
            y: (height / 2) as i32,
            width: width as i32,
            height: height as i32,
            down: false,
            wheel_rest: 0,
        }
    }

    /// Is there anything to point with.
    #[must_use]
    pub fn present(&self) -> bool {
        !self.simple.is_empty() || !self.absolute.is_empty()
    }

    /// Read every device once.
    pub fn poll(&mut self) -> Update {
        let mut update = Update::default();
        let mut any_down = None::<bool>;
        for pointer in &mut self.simple {
            let Ok(Some(state)) = pointer.read_state() else { continue };
            let [dx, dy, dz] = state.relative_movement;
            if dx != 0 || dy != 0 {
                self.x = (self.x + dx).clamp(0, self.width - 1);
                self.y = (self.y + dy).clamp(0, self.height - 1);
                update.moved = true;
            }
            if dz != 0 {
                // USB wheels report single clicks; a precise touchpad can send
                // many small steps, collected here into whole clicks.
                self.wheel_rest += dz;
                update.wheel += self.wheel_rest;
                self.wheel_rest = 0;
            }
            any_down = Some(any_down.unwrap_or(false) || state.button[0]);
        }
        for (pointer, mode) in &mut self.absolute {
            let mut state = AbsoluteState::default();
            // SAFETY: the protocol is open exclusively and `state` is a valid
            // place for the firmware to write into.
            let status = unsafe { (pointer.get_state)(&**pointer, &mut state) };
            if status != Status::SUCCESS {
                continue;
            }
            let x = scale(state.x, mode.min_x, mode.max_x, self.width);
            let y = scale(state.y, mode.min_y, mode.max_y, self.height);
            if x != self.x || y != self.y {
                self.x = x;
                self.y = y;
                update.moved = true;
            }
            any_down = Some(any_down.unwrap_or(false) || state.buttons & 1 != 0);
        }
        if let Some(down) = any_down {
            if down && !self.down {
                update.pressed = true;
            }
            if !down && self.down {
                update.released = true;
            }
            self.down = down;
        }
        update
    }
}

fn scale(value: u64, min: u64, max: u64, span: i32) -> i32 {
    let value = value.clamp(min, max) - min;
    let range = (max - min).max(1);
    ((value * (span.max(1) as u64 - 1)) / range) as i32
}

fn handles<P: uefi::proto::ProtocolPointer + ?Sized>() -> Vec<Handle> {
    boot::find_handles::<P>().unwrap_or_default()
}

/// Bind every driver the firmware has to every controller (the boot manager
/// connects only what it needs for the boot device and the consoles).
fn connect_all() {
    let Ok(all) = boot::locate_handle_buffer(boot::SearchType::AllHandles) else { return };
    let mut connected = 0usize;
    for &handle in all.iter() {
        if boot::connect_controller(handle, &[], None, true).is_ok() {
            connected += 1;
        }
    }
    logln!("[pointer] connected drivers to {connected} of {} handle(s)", all.len());
}

/// The arrow, drawn in two colours so it shows on light and dark: `X` is the
/// outline, `.` the fill.
const ARROW: [&str; 19] = [
    "X",
    "XX",
    "X.X",
    "X..X",
    "X...X",
    "X....X",
    "X.....X",
    "X......X",
    "X.......X",
    "X........X",
    "X.........X",
    "X......XXXXX",
    "X...X..X",
    "X..XX..X",
    "X.X X..X",
    "XX   X..X",
    "X    X..X",
    "      X..X",
    "       XX",
];

const fn arrow_mask(mark: u8) -> [u16; 19] {
    let mut out = [0u16; 19];
    let mut row = 0;
    while row < ARROW.len() {
        let bytes = ARROW[row].as_bytes();
        let mut column = 0;
        while column < bytes.len() && column < 16 {
            if bytes[column] == mark {
                out[row] |= 1 << (15 - column);
            }
            column += 1;
        }
        row += 1;
    }
    out
}

/// Masks for `Screen::draw_bitmap` with width 16.
pub const ARROW_OUTLINE: [u16; 19] = arrow_mask(b'X');
pub const ARROW_FILL: [u16; 19] = arrow_mask(b'.');
/// The box the arrow occupies (what is restored under it when it moves).
pub const ARROW_W: u32 = 12;
pub const ARROW_H: u32 = 19;
