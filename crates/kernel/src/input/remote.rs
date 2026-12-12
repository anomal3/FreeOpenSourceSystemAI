//! Input of a remote desktop session (29.11, `/bin/rdpd`): keys and the
//! pointer of an RDP client go into the same queues as those of a real
//! keyboard and mouse ([`super::post`], [`super::post_pointer_at`]), so the
//! desktop, the lock screen and the programs cannot tell them apart.
//! 12.12: with the computer locked during the session the console's own
//! devices are marked instead ([`super::set_console_held`]); these never are.
//!
//! RDP sends keys as scancodes of set 1 (the PC/AT keyboard with the `E0`
//! prefix as a flag), the same set `arch/x86_64/i8042.rs` reads; the table is
//! repeated here because this module is for every architecture (a phone or
//! an ARM board serves RDP too), and the PS/2 driver is x86 only.

use user_abi::{ERR_NOT_FOUND, ERR_PERMISSION, ERR_UNSUPPORTED};

use super::keymap;
use super::{Buttons, KeyCode, Modifiers};

/// Last state of the lock-key toggles the client reported (sync events).
static TOGGLES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// `SYS_REMOTE` (see `user_abi`): root only — it types into the desktop of
/// whoever sits at it.
pub fn syscall(action: usize, a1: usize, a2: usize) -> i64 {
    if crate::user::credentials().uid != 0 {
        return ERR_PERMISSION;
    }
    // 12.12: the person at the computer signed in while the session was
    // locked out of the console — the session's input goes nowhere now.
    if crate::ui::capture::remote_taken() {
        return ERR_PERMISSION;
    }
    match action {
        user_abi::REMOTE_KEY => {
            let code = (a1 & 0xFF) as u8;
            let extended = a1 & user_abi::REMOTE_KEY_EXTENDED != 0;
            let pressed = a1 & user_abi::REMOTE_KEY_RELEASED == 0;
            match if extended { extended_key(code) } else { plain_key(code) } {
                Some(key) => {
                    super::post_remote(key, pressed);
                    0
                }
                None => ERR_NOT_FOUND,
            }
        }
        user_abi::REMOTE_UNICODE => {
            let Some(ch) = char::from_u32(a1 as u32) else { return ERR_NOT_FOUND };
            // A whole press + release on the press; the release is ignored.
            if a2 != 0 {
                return 0;
            }
            let layout = keymap::layout();
            let Some((code, shift)) = keymap::code_for(ch, layout) else {
                return ERR_UNSUPPORTED;
            };
            let shifted = super::modifiers().contains(Modifiers::SHIFT);
            if shift && !shifted {
                super::post_remote(KeyCode::LeftShift, true);
            }
            super::post_remote(code, true);
            super::post_remote(code, false);
            if shift && !shifted {
                super::post_remote(KeyCode::LeftShift, false);
            }
            0
        }
        user_abi::REMOTE_POINTER => {
            let x = (a1 & 0xFFFF) as u16;
            let y = ((a1 >> 16) & 0xFFFF) as u16;
            let buttons = Buttons::from_bits((a2 & 0x7) as u8);
            let wheel = i32::from(((a2 >> 16) & 0xFFFF) as u16 as i16);
            if super::post_pointer_at_remote(x, y, wheel, buttons) { 0 } else { user_abi::ERR_AGAIN }
        }
        user_abi::REMOTE_SYNC => {
            TOGGLES.store(a1 as u32, core::sync::atomic::Ordering::Relaxed);
            0
        }
        _ => ERR_UNSUPPORTED,
    }
}

/// Set-1 code without the prefix.
const fn plain_key(code: u8) -> Option<KeyCode> {
    Some(match code {
        0x01 => KeyCode::Escape,
        0x02 => KeyCode::Digit1,
        0x03 => KeyCode::Digit2,
        0x04 => KeyCode::Digit3,
        0x05 => KeyCode::Digit4,
        0x06 => KeyCode::Digit5,
        0x07 => KeyCode::Digit6,
        0x08 => KeyCode::Digit7,
        0x09 => KeyCode::Digit8,
        0x0A => KeyCode::Digit9,
        0x0B => KeyCode::Digit0,
        0x0C => KeyCode::Minus,
        0x0D => KeyCode::Equal,
        0x0E => KeyCode::Backspace,
        0x0F => KeyCode::Tab,
        0x10 => KeyCode::Q,
        0x11 => KeyCode::W,
        0x12 => KeyCode::E,
        0x13 => KeyCode::R,
        0x14 => KeyCode::T,
        0x15 => KeyCode::Y,
        0x16 => KeyCode::U,
        0x17 => KeyCode::I,
        0x18 => KeyCode::O,
        0x19 => KeyCode::P,
        0x1A => KeyCode::LeftBracket,
        0x1B => KeyCode::RightBracket,
        0x1C => KeyCode::Enter,
        0x1D => KeyCode::LeftCtrl,
        0x1E => KeyCode::A,
        0x1F => KeyCode::S,
        0x20 => KeyCode::D,
        0x21 => KeyCode::F,
        0x22 => KeyCode::G,
        0x23 => KeyCode::H,
        0x24 => KeyCode::J,
        0x25 => KeyCode::K,
        0x26 => KeyCode::L,
        0x27 => KeyCode::Semicolon,
        0x28 => KeyCode::Apostrophe,
        0x29 => KeyCode::Grave,
        0x2A => KeyCode::LeftShift,
        0x2B => KeyCode::Backslash,
        0x2C => KeyCode::Z,
        0x2D => KeyCode::X,
        0x2E => KeyCode::C,
        0x2F => KeyCode::V,
        0x30 => KeyCode::B,
        0x31 => KeyCode::N,
        0x32 => KeyCode::M,
        0x33 => KeyCode::Comma,
        0x34 => KeyCode::Period,
        0x35 => KeyCode::Slash,
        0x36 => KeyCode::RightShift,
        0x37 => KeyCode::KeypadAsterisk,
        0x38 => KeyCode::LeftAlt,
        0x39 => KeyCode::Space,
        0x3A => KeyCode::CapsLock,
        0x3B => KeyCode::F1,
        0x3C => KeyCode::F2,
        0x3D => KeyCode::F3,
        0x3E => KeyCode::F4,
        0x3F => KeyCode::F5,
        0x40 => KeyCode::F6,
        0x41 => KeyCode::F7,
        0x42 => KeyCode::F8,
        0x43 => KeyCode::F9,
        0x44 => KeyCode::F10,
        0x45 => KeyCode::NumLock,
        0x46 => KeyCode::ScrollLock,
        0x47 => KeyCode::Keypad7,
        0x48 => KeyCode::Keypad8,
        0x49 => KeyCode::Keypad9,
        0x4A => KeyCode::KeypadMinus,
        0x4B => KeyCode::Keypad4,
        0x4C => KeyCode::Keypad5,
        0x4D => KeyCode::Keypad6,
        0x4E => KeyCode::KeypadPlus,
        0x4F => KeyCode::Keypad1,
        0x50 => KeyCode::Keypad2,
        0x51 => KeyCode::Keypad3,
        0x52 => KeyCode::Keypad0,
        0x53 => KeyCode::KeypadPeriod,
        0x54 => KeyCode::PrintScreen,
        0x57 => KeyCode::F11,
        0x58 => KeyCode::F12,
        _ => return None,
    })
}

/// Set-1 code after `E0`.
const fn extended_key(code: u8) -> Option<KeyCode> {
    Some(match code {
        0x1C => KeyCode::KeypadEnter,
        0x1D => KeyCode::RightCtrl,
        0x35 => KeyCode::KeypadSlash,
        0x37 => KeyCode::PrintScreen,
        0x38 => KeyCode::RightAlt,
        0x47 => KeyCode::Home,
        0x48 => KeyCode::Up,
        0x49 => KeyCode::PageUp,
        0x4B => KeyCode::Left,
        0x4D => KeyCode::Right,
        0x4F => KeyCode::End,
        0x50 => KeyCode::Down,
        0x51 => KeyCode::PageDown,
        0x52 => KeyCode::Insert,
        0x53 => KeyCode::Delete,
        0x5B => KeyCode::LeftMeta,
        0x5C => KeyCode::RightMeta,
        0x5D => KeyCode::Menu,
        _ => return None,
    })
}
