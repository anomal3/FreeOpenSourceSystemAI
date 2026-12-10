//! Input events.
//!
//! Events arrive as methods of [`App`](crate::app::App): `key`/`key_with`
//! (keyboard), `click`/`click_right`/`click_middle`/`drag`/`release`/`hover`
//! (pointer, coordinates relative to the content rectangle), `wheel`. This
//! module names the keys and modifiers.
//!
//! A key code is either a Unicode character (the key together with the
//! modifiers, so Shift+A arrives as `'A'`) or one of the named keys; use
//! [`Key::from_code`] to tell them apart.

/// Shift is held (`mods` argument of `key_with`, `click_with`).
pub const MOD_SHIFT: i32 = user_abi::WIN_MOD_SHIFT;
/// Ctrl is held.
pub const MOD_CTRL: i32 = user_abi::WIN_MOD_CTRL;
/// Alt is held.
pub const MOD_ALT: i32 = user_abi::WIN_MOD_ALT;

/// A key as the program sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Key {
    /// A character: letters, digits, punctuation, Space, Enter (`'\n'`),
    /// Backspace (`'\u{8}'`), Escape (`'\u{1b}'`), Tab (`'\t'`).
    Char(char),
    /// Arrow left.
    Left,
    /// Arrow right.
    Right,
    /// Arrow up.
    Up,
    /// Arrow down.
    Down,
    /// Home.
    Home,
    /// End.
    End,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// Delete.
    Delete,
    /// Insert.
    Insert,
    /// A function key `F1`..`F12` (the number).
    Function(u8),
    /// A key this version of the SDK does not name; the raw code.
    Other(u32),
}

impl Key {
    /// Translate the code given to [`App::key`](crate::app::App::key).
    #[must_use]
    pub fn from_code(code: u32) -> Self {
        use user_abi::{
            WIN_KEY_DELETE, WIN_KEY_DOWN, WIN_KEY_END, WIN_KEY_F1, WIN_KEY_F12, WIN_KEY_HOME, WIN_KEY_INSERT,
            WIN_KEY_LEFT, WIN_KEY_NAMED, WIN_KEY_PAGE_DOWN, WIN_KEY_PAGE_UP, WIN_KEY_RIGHT, WIN_KEY_UP,
        };
        match code {
            WIN_KEY_LEFT => Self::Left,
            WIN_KEY_RIGHT => Self::Right,
            WIN_KEY_UP => Self::Up,
            WIN_KEY_DOWN => Self::Down,
            WIN_KEY_HOME => Self::Home,
            WIN_KEY_END => Self::End,
            WIN_KEY_PAGE_UP => Self::PageUp,
            WIN_KEY_PAGE_DOWN => Self::PageDown,
            WIN_KEY_DELETE => Self::Delete,
            WIN_KEY_INSERT => Self::Insert,
            WIN_KEY_F1..=WIN_KEY_F12 => Self::Function((code - WIN_KEY_F1 + 1) as u8),
            c if c >= WIN_KEY_NAMED => Self::Other(c),
            c => char::from_u32(c).map_or(Self::Other(c), Self::Char),
        }
    }
}
