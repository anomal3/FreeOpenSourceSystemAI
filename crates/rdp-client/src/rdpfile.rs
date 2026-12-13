//! `.rdp` files: what mstsc saves with «Сохранить как» and opens by double
//! click. Lines `name:type:value` (`s` — string, `i` — integer); mstsc
//! writes UTF-16 LE with a BOM, other tools UTF-8. Unknown lines are kept
//! and written back as they were.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The settings of one saved connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RdpFile {
    /// `full address`: host, maybe with `:port`.
    pub address: String,
    pub user: String,
    pub domain: String,
    /// 1 — window, 2 — full screen.
    pub screen_mode: u32,
    pub width: u32,
    pub height: u32,
    pub bpp: u32,
    /// 0 — play here, 1 — on the remote computer, 2 — do not play.
    pub audio_mode: u32,
    pub clipboard: bool,
    /// 0 — no server authentication, 1 — required, 2 — warn.
    pub authentication_level: u32,
    pub credssp: bool,
    /// 0 — keys stay local, 1 — remote, 2 — remote in full screen only.
    pub keyboard_hook: u32,
    pub smart_sizing: bool,
    pub slow_network: bool,
    /// Keys go as characters (Unicode input) instead of scancodes: the
    /// layout of this computer, not of the remote one (a FossAi line).
    pub unicode_input: bool,
    /// The graphics pipeline (13.12, a FossAi line; `0` — bitmap updates
    /// only, as before, for comparison).
    pub gfx: bool,
    /// Show only, send no keys and no mouse (13.12, `mstsc /viewonly`; not
    /// saved): the test stand connects to the computer itself, where every
    /// input sent would come back to the window.
    pub view_only: bool,
    /// Lines we do not interpret.
    pub other: Vec<String>,
}

impl Default for RdpFile {
    fn default() -> Self {
        Self {
            address: String::new(),
            user: String::new(),
            domain: String::new(),
            screen_mode: 2,
            width: 1920,
            height: 1080,
            bpp: 32,
            audio_mode: 0,
            clipboard: true,
            authentication_level: 2,
            credssp: true,
            keyboard_hook: 2,
            smart_sizing: true,
            slow_network: false,
            unicode_input: false,
            gfx: true,
            view_only: false,
            other: Vec::new(),
        }
    }
}

/// Bytes of a file as text: UTF-16 LE with a BOM, or UTF-8 (with or
/// without one).
#[must_use]
pub fn text_of(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect();
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

impl RdpFile {
    /// Read the text of a `.rdp` file.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut file = Self::default();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() {
                continue;
            }
            let mut parts = line.splitn(3, ':');
            let (Some(name), Some(kind), Some(value)) = (parts.next(), parts.next(), parts.next()) else {
                file.other.push(line.to_string());
                continue;
            };
            let name = name.trim().to_ascii_lowercase();
            let number = || value.trim().parse::<u32>().ok();
            match (name.as_str(), kind) {
                ("full address", "s") => file.address = value.trim().to_string(),
                ("username", "s") => {
                    let value = value.trim();
                    match value.split_once('\\') {
                        Some((domain, user)) => {
                            file.domain = domain.to_string();
                            file.user = user.to_string();
                        }
                        None => file.user = value.to_string(),
                    }
                }
                ("domain", "s") => file.domain = value.trim().to_string(),
                ("screen mode id", "i") => file.screen_mode = number().unwrap_or(2),
                ("desktopwidth", "i") => file.width = number().unwrap_or(file.width),
                ("desktopheight", "i") => file.height = number().unwrap_or(file.height),
                ("session bpp", "i") => file.bpp = number().unwrap_or(32),
                ("audiomode", "i") => file.audio_mode = number().unwrap_or(0),
                ("redirectclipboard", "i") => file.clipboard = number() != Some(0),
                ("authentication level", "i") => file.authentication_level = number().unwrap_or(2),
                ("enablecredsspsupport", "i") => file.credssp = number() != Some(0),
                ("keyboardhook", "i") => file.keyboard_hook = number().unwrap_or(2),
                ("smart sizing", "i") => file.smart_sizing = number() != Some(0),
                ("disable wallpaper", "i") => file.slow_network = number() == Some(1),
                ("fossai unicode input", "i") => file.unicode_input = number() == Some(1),
                ("fossai graphics pipeline", "i") => file.gfx = number() != Some(0),
                // Written by us every time.
                ("use multimon", _) | ("prompt for credentials", _) => {}
                _ => file.other.push(line.to_string()),
            }
        }
        file
    }

    /// Host and port of `full address` (3389 by default; `[v6]:port` too).
    #[must_use]
    pub fn host_port(&self) -> (String, u16) {
        split_address(&self.address)
    }

    /// The file's text (CRLF lines, as mstsc writes them).
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let mut line = |text: String| {
            out.push_str(&text);
            out.push_str("\r\n");
        };
        line(format!("screen mode id:i:{}", self.screen_mode));
        line(String::from("use multimon:i:0"));
        line(format!("desktopwidth:i:{}", self.width));
        line(format!("desktopheight:i:{}", self.height));
        line(format!("session bpp:i:{}", self.bpp));
        line(format!("smart sizing:i:{}", u32::from(self.smart_sizing)));
        line(format!("full address:s:{}", self.address));
        line(format!("audiomode:i:{}", self.audio_mode));
        line(format!("redirectclipboard:i:{}", u32::from(self.clipboard)));
        line(format!("keyboardhook:i:{}", self.keyboard_hook));
        line(format!("authentication level:i:{}", self.authentication_level));
        line(format!("enablecredsspsupport:i:{}", u32::from(self.credssp)));
        line(format!("disable wallpaper:i:{}", u32::from(self.slow_network)));
        line(String::from("prompt for credentials:i:0"));
        if self.unicode_input {
            line(String::from("fossai unicode input:i:1"));
        }
        if !self.gfx {
            line(String::from("fossai graphics pipeline:i:0"));
        }
        if !self.user.is_empty() {
            let user = if self.domain.is_empty() { self.user.clone() } else { format!("{}\\{}", self.domain, self.user) };
            line(format!("username:s:{user}"));
        }
        for other in &self.other {
            line(other.clone());
        }
        out
    }

    /// The text as mstsc stores it: UTF-16 LE with a BOM.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = alloc::vec![0xFF, 0xFE];
        for unit in self.to_text().encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }
}

/// `host[:port]` → `(host, port)`; `[::1]:3390` and bare IPv6 as well.
#[must_use]
pub fn split_address(address: &str) -> (String, u16) {
    let address = address.trim();
    if let Some(rest) = address.strip_prefix('[') {
        if let Some((host, tail)) = rest.split_once(']') {
            let port = tail.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(3389);
            return (host.to_string(), port);
        }
    }
    if address.matches(':').count() == 1 {
        if let Some((host, port)) = address.rsplit_once(':') {
            if let Ok(port) = port.parse() {
                return (host.to_string(), port);
            }
        }
    }
    (address.to_string(), 3389)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_settings_and_unknown_lines() {
        let text = "screen mode id:i:1\r\ndesktopwidth:i:1280\r\ndesktopheight:i:720\r\nsession bpp:i:16\r\nfull address:s:win11.local:3390\r\nusername:s:OFFICE\\roman\r\naudiomode:i:2\r\nredirectclipboard:i:0\r\ngatewayhostname:s:gw.example\r\n";
        let file = RdpFile::parse(text);
        assert_eq!(file.screen_mode, 1);
        assert_eq!((file.width, file.height, file.bpp), (1280, 720, 16));
        assert_eq!(file.host_port(), (String::from("win11.local"), 3390));
        assert_eq!((file.domain.as_str(), file.user.as_str()), ("OFFICE", "roman"));
        assert_eq!(file.audio_mode, 2);
        assert!(!file.clipboard);
        assert_eq!(file.other, alloc::vec![String::from("gatewayhostname:s:gw.example")]);
        let again = RdpFile::parse(&text_of(&file.to_bytes()));
        assert_eq!(again, file);
    }

    #[test]
    fn addresses() {
        assert_eq!(split_address("10.0.2.2"), (String::from("10.0.2.2"), 3389));
        assert_eq!(split_address("[fe80::1]:3390"), (String::from("fe80::1"), 3390));
        assert_eq!(split_address("fe80::1"), (String::from("fe80::1"), 3389));
    }
}
