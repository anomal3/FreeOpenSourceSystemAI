//! Keys of FossAi → scancodes of the PC keyboard (set 1), which is what RDP
//! carries.
//!
//! Two sources. A window with `WIN_STYLE_RAW_KEYS` gets every key as its
//! evdev code ([`evdev`]) — the normal mode, as mstsc: the remote computer
//! applies its own layout. Without it (the «Unicode» keyboard setting) keys
//! come as characters: printable ones go as Unicode input, the rest as the
//! scancode of their US key ([`named`], [`latin`]).

/// `(scancode, extended)` of an evdev key code.
#[must_use]
pub fn evdev(code: u32) -> Option<(u8, bool)> {
    Some(match code {
        // The main block, the function keys and the keypad: evdev numbers are
        // the set-1 scancodes there.
        1..=88 => (code as u8, false),
        89 => (0x73, false),
        96 => (0x1C, true),
        97 => (0x1D, true),
        98 => (0x35, true),
        99 => (0x37, true),
        100 => (0x38, true),
        102 => (0x47, true),
        103 => (0x48, true),
        104 => (0x49, true),
        105 => (0x4B, true),
        106 => (0x4D, true),
        107 => (0x4F, true),
        108 => (0x50, true),
        109 => (0x51, true),
        110 => (0x52, true),
        111 => (0x53, true),
        113 => (0x20, true),
        114 => (0x2E, true),
        115 => (0x30, true),
        125 => (0x5B, true),
        126 => (0x5C, true),
        127 => (0x5D, true),
        _ => return None,
    })
}

/// evdev codes the client itself watches.
pub mod code {
    pub const ESC: u32 = 1;
    pub const ENTER: u32 = 28;
    pub const LEFT_CTRL: u32 = 29;
    pub const LEFT_ALT: u32 = 56;
    pub const RIGHT_CTRL: u32 = 97;
    pub const RIGHT_ALT: u32 = 100;
    pub const HOME: u32 = 102;
    pub const PAUSE: u32 = 119;
    pub const Y: u32 = 21;
    pub const N: u32 = 49;
    pub const LEFT: u32 = 105;
    pub const RIGHT: u32 = 106;
    pub const TAB: u32 = 15;
}

/// Scancode of a named key or control character of a `WIN_KEY` event.
#[must_use]
pub fn named(code: u32) -> Option<(u8, bool)> {
    use user_abi::*;
    Some(match code {
        0x08 => (0x0E, false),
        0x09 => (0x0F, false),
        0x0A | 0x0D => (0x1C, false),
        0x1B => (0x01, false),
        WIN_KEY_LEFT => (0x4B, true),
        WIN_KEY_RIGHT => (0x4D, true),
        WIN_KEY_UP => (0x48, true),
        WIN_KEY_DOWN => (0x50, true),
        WIN_KEY_HOME => (0x47, true),
        WIN_KEY_END => (0x4F, true),
        WIN_KEY_PAGE_UP => (0x49, true),
        WIN_KEY_PAGE_DOWN => (0x51, true),
        WIN_KEY_DELETE => (0x53, true),
        WIN_KEY_INSERT => (0x52, true),
        WIN_KEY_MENU => (0x5D, true),
        WIN_KEY_SHIFT => (0x2A, false),
        WIN_KEY_CTRL => (0x1D, false),
        WIN_KEY_ALT => (0x38, false),
        c if (WIN_KEY_F1..WIN_KEY_F1 + 10).contains(&c) => ((0x3B + (c - WIN_KEY_F1)) as u8, false),
        c if c == WIN_KEY_F1 + 10 => (0x57, false),
        c if c == WIN_KEY_F12 => (0x58, false),
        _ => return None,
    })
}

/// Scancode of the US key that gives `latin` without Shift.
#[must_use]
pub fn latin(latin: u32) -> Option<u8> {
    let ch = char::from_u32(latin)?.to_ascii_lowercase();
    const ROW_Q: &[u8] = b"qwertyuiop";
    const ROW_A: &[u8] = b"asdfghjkl";
    const ROW_Z: &[u8] = b"zxcvbnm";
    let b = u8::try_from(ch).ok()?;
    if let Some(i) = ROW_Q.iter().position(|&c| c == b) {
        return Some(0x10 + i as u8);
    }
    if let Some(i) = ROW_A.iter().position(|&c| c == b) {
        return Some(0x1E + i as u8);
    }
    if let Some(i) = ROW_Z.iter().position(|&c| c == b) {
        return Some(0x2C + i as u8);
    }
    Some(match b {
        b'1'..=b'9' => 0x02 + (b - b'1'),
        b'0' => 0x0B,
        b'-' => 0x0C,
        b'=' => 0x0D,
        b'[' => 0x1A,
        b']' => 0x1B,
        b';' => 0x27,
        b'\'' => 0x28,
        b'`' => 0x29,
        b'\\' => 0x2B,
        b',' => 0x33,
        b'.' => 0x34,
        b'/' => 0x35,
        b' ' => 0x39,
        _ => return None,
    })
}
