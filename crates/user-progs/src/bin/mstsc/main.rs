//! «Подключение к удалённому рабочему столу» (03.12): the RDP client of
//! FossAi, `mstsc` as in Windows.
//!
//! ```text
//! mstsc                         the connection window
//! mstsc файл.rdp                connect with a saved connection
//! mstsc /edit файл.rdp          open it in the connection window
//! mstsc /v:host[:port] [/f] [/w:1280 /h:720] [/u:user] [/gfx:0]
//!       [/sec:tls|nla|auto] [/gfxdump[:N]]
//! ```
//!
//! `/gfxdump` (14.12): the first N (8) messages of the graphics pipeline as
//! the server sent them go to `/tmp/mstsc-gfx-NN.bin` (and the home folder)
//! and, in base64, into the log — real servers' traffic for tests.
//!
//! The protocol is `rdp_client` (no I/O); here are the windows, the socket,
//! the sound thread and what the person keeps: recent computers, remembered
//! user names and server certificates (the registry, `apps/mstsc/…`). The
//! password is never kept: the system has no secret store yet (ROADMAP).

#![no_std]
#![no_main]

extern crate alloc;

mod dialog;
mod keys;
mod session;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use mini_ui::draw;
use mini_ui::paint::{self, Ctx};
use mini_ui::typeface::Role;
use mini_ui::{Rect, Surface};
use rdp_client::rdpfile::{self, RdpFile};
use user_progs::{Args, close, file_size, open, open_write, println, read, write};

/// What the connection window decided.
pub enum Choice {
    Connect { file: RdpFile, password: String },
    Quit,
}

/// How a session ended.
pub enum Ended {
    /// The person closed it: the program ends.
    Closed,
    /// It failed or was cut: back to the connection window with this text.
    Error(String),
}

/// `/gfxdump[:N]`: how many messages of the graphics pipeline to keep.
pub static GFX_DUMP: AtomicU32 = AtomicU32::new(0);

/// Registry keys (per user).
const RECENT: &str = "apps/mstsc/recent";
const LAST: &str = "apps/mstsc/last";

/// A host as a registry key part.
fn key_part(host: &str) -> String {
    host.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect()
}

/// Recent computers, newest first.
#[must_use]
pub fn recent() -> Vec<String> {
    user_progs::reg_get(RECENT)
        .unwrap_or_default()
        .split(';')
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .collect()
}

pub fn remember_recent(address: &str) {
    let mut list = recent();
    list.retain(|a| !a.eq_ignore_ascii_case(address));
    list.insert(0, address.to_string());
    list.truncate(10);
    let _ = user_progs::reg_set("user", RECENT, &list.join(";"));
}

/// The user name last used for this computer.
#[must_use]
pub fn remembered_user(address: &str) -> Option<String> {
    user_progs::reg_get(&format!("apps/mstsc/users/{}", key_part(address))).filter(|u| !u.is_empty())
}

pub fn remember_user(address: &str, user: &str) {
    let _ = user_progs::reg_set("user", &format!("apps/mstsc/users/{}", key_part(address)), user);
}

/// SHA-256 of the certificate the person trusted for this computer.
#[must_use]
pub fn known_certificate(host: &str) -> Option<String> {
    user_progs::reg_get(&format!("apps/mstsc/certs/{}", key_part(host))).filter(|c| !c.is_empty())
}

pub fn remember_certificate(host: &str, sha256: &str) {
    let _ = user_progs::reg_set("user", &format!("apps/mstsc/certs/{}", key_part(host)), sha256);
}

/// The settings of the last connection (the window opens with them).
#[must_use]
pub fn last_settings() -> RdpFile {
    let text = user_progs::reg_get(LAST).unwrap_or_default().replace('|', "\n");
    let mut file = RdpFile::parse(&text);
    if text.is_empty() {
        file.screen_mode = 1;
        file.width = 1280;
        file.height = 720;
    }
    file
}

/// Keep the settings for the next time; `gfx_switch` — the graphics
/// pipeline came from `/gfx:` (one comparison, not every next connection:
/// the remembered choice of the check box stays).
pub fn save_last(file: &RdpFile, gfx_switch: bool) {
    let mut copy = file.clone();
    copy.other.clear();
    if gfx_switch {
        copy.gfx = last_settings().gfx;
    }
    copy.view_only = false;
    let text: String = copy.to_text().replace("\r\n", "|");
    let _ = user_progs::reg_set("user", LAST, text.trim_end_matches('|'));
}

/// Read a whole (small) file.
#[must_use]
pub fn read_file(path: &str) -> Option<Vec<u8>> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let size = file_size(fd).clamp(0, 1 << 20) as usize;
    let mut bytes = alloc::vec![0u8; size];
    let mut got = 0;
    while got < size {
        let n = read(fd, &mut bytes[got..]);
        if n <= 0 {
            break;
        }
        got += n as usize;
    }
    close(fd);
    bytes.truncate(got);
    Some(bytes)
}

#[must_use]
pub fn write_file(path: &str, bytes: &[u8]) -> bool {
    let fd = open_write(path, true, true);
    if fd < 0 {
        return false;
    }
    let ok = write(fd, bytes) == bytes.len() as i64;
    close(fd);
    ok
}

/// Words of `text` in lines no wider than `width`.
#[must_use]
pub fn wrap(ctx: Ctx, role: Role, text: &str, width: u32) -> Vec<String> {
    let face = ctx.face(role);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut current = String::new();
        for word in paragraph.split(' ') {
            let candidate = if current.is_empty() { word.to_string() } else { format!("{current} {word}") };
            if face.width(&candidate) > width && !current.is_empty() {
                lines.push(core::mem::replace(&mut current, word.to_string()));
            } else {
                current = candidate;
            }
        }
        lines.push(current);
    }
    lines
}

/// An input box with a grey hint while empty and a caret when focused.
pub fn input(ctx: Ctx, s: &mut Surface, rect: Rect, text: &str, hint: &str, focused: bool) {
    let p = ctx.palette;
    paint::sunk(ctx, s, rect, ctx.px(6));
    draw::rounded_stroke(s, rect, ctx.px(6), if focused { p.acc } else { p.ink4 }, 255);
    let x = rect.x + ctx.px(10) as i32;
    let room = rect.w.saturating_sub(ctx.px(20));
    let y = paint::baseline(ctx, Role::Body, rect);
    let face = ctx.face(Role::Body);
    if text.is_empty() {
        paint::text_clipped(ctx, s, Role::Body, x, y, room, hint, p.ink4);
    } else {
        let mut shown = text;
        while face.width(shown) > room.saturating_sub(ctx.px(4)) && !shown.is_empty() {
            let mut chars = shown.chars();
            chars.next();
            shown = chars.as_str();
        }
        paint::text_clipped(ctx, s, Role::Body, x, y, room, shown, p.ink);
    }
    if focused {
        let cx = x + face.width(text).min(room) as i32;
        mini_ui::caret::draw(s, Rect::new(cx + 1, rect.y + ctx.px(8) as i32, ctx.px(2).max(1), rect.h.saturating_sub(ctx.px(16))), p.acc);
    }
}

/// A check box with its label.
pub fn check(ctx: Ctx, s: &mut Surface, rect: Rect, on: bool, label: &str, focused: bool) {
    let p = ctx.palette;
    let b = ctx.px(18);
    let bx = Rect::new(rect.x, rect.y + (rect.h as i32 - b as i32) / 2, b, b);
    if on {
        draw::rounded(s, bx, ctx.px(4), p.acc, 255);
        mini_ui::iconset::draw(s, mini_ui::iconset::Fi::Check, bx.x + ctx.px(2) as i32, bx.y + ctx.px(2) as i32, b - ctx.px(4), p.acc_ink, 255);
    } else {
        draw::rounded_stroke(s, bx, ctx.px(4), p.ink3, 255);
    }
    if focused {
        draw::rounded_stroke(s, Rect::new(bx.x - 3, bx.y - 3, bx.w + 6, bx.h + 6), ctx.px(6), p.acc, 255);
    }
    let tx = bx.right() + ctx.px(10) as i32;
    paint::text_clipped(ctx, s, Role::Body, tx, paint::baseline(ctx, Role::Body, rect), rect.w.saturating_sub(b + ctx.px(10)), label, p.ink);
}

/// A monitor drawn with rectangles (the icon of the program).
pub fn monitor_icon(s: &mut Surface, ctx: Ctx, rect: Rect, color: mini_ui::Color, ink: mini_ui::Color) {
    let screen = Rect::new(rect.x, rect.y, rect.w, rect.h * 3 / 4);
    draw::rounded(s, screen, ctx.px(3), color, 255);
    s.fill(screen.shrink(ctx.px(3)), ink);
    let stand_w = rect.w / 3;
    s.fill(Rect::new(rect.x + (rect.w as i32 - ctx.px(4) as i32) / 2, screen.bottom(), ctx.px(4), rect.h / 8), color);
    s.fill(Rect::new(rect.x + (rect.w - stand_w) as i32 / 2, rect.bottom() - ctx.px(3) as i32, stand_w, ctx.px(3)), color);
}

/// Two copies of the remote screen (the protocol's and the window's), the
/// decoders and the sound ring do not fit the default megabyte: take a big
/// heap before the first allocation, as much as the machine gives (as rdpd).
fn take_heap() {
    for mib in [96usize, 64, 48, 32] {
        let bytes = mib << 20;
        let base = user_progs::mmap(bytes, 0);
        if base >= 0 {
            user_progs::munmap(base as usize, bytes);
            user_progs::heap_size(bytes);
            return;
        }
    }
}

fn usage() -> ! {
    println("usage: mstsc [file.rdp] [/edit file.rdp] [/v:host[:port]] [/u:user] [/f] [/w:width /h:height] [/gfx:0] [/sec:tls|nla|auto] [/gfxdump[:N]] [/viewonly]");
    user_progs::exit(2)
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    take_heap();
    // SAFETY: values as the kernel passed them to `_start`.
    let args = unsafe { Args::new(argc, argv) };
    let mut file = last_settings();
    let mut direct = false;
    let mut edit = false;
    let mut words: Vec<String> = Vec::new();
    // Switches win over a file given with them, as in Windows
    // (`mstsc work.rdp /w:1280 /h:720`).
    let mut address: Option<String> = None;
    let mut user: Option<String> = None;
    let mut full_screen = false;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    // 13.12: `/gfx:0` — bitmap updates instead of the graphics pipeline
    // (for comparison; `/gfx:1` — the pipeline, the default).
    let mut gfx: Option<bool> = None;
    // 14.12: `/sec:tls` — TLS only (the logon screen of the remote computer,
    // no NLA), `/sec:nla`, `/sec:auto`.
    let mut sec: Option<String> = None;
    let mut view_only = false;
    for index in 1..args.len() {
        let Some(arg) = args.get(index) else { continue };
        let lower = arg.to_ascii_lowercase();
        if let Some(v) = arg.strip_prefix("/v:").or_else(|| arg.strip_prefix("-v:")) {
            address = Some(v.to_string());
        } else if let Some(u) = arg.strip_prefix("/u:") {
            user = Some(u.to_string());
        } else if lower == "/f" {
            full_screen = true;
        } else if let Some(w) = lower.strip_prefix("/w:") {
            width = w.parse().ok();
        } else if let Some(h) = lower.strip_prefix("/h:") {
            height = h.parse().ok();
        } else if let Some(g) = lower.strip_prefix("/gfx:") {
            gfx = Some(g != "0");
        } else if let Some(v) = lower.strip_prefix("/sec:") {
            sec = Some(v.to_string());
        } else if lower == "/gfxdump" {
            GFX_DUMP.store(8, Ordering::Relaxed);
        } else if let Some(n) = lower.strip_prefix("/gfxdump:") {
            GFX_DUMP.store(n.parse::<u32>().unwrap_or(8).min(200), Ordering::Relaxed);
        } else if lower == "/viewonly" {
            view_only = true;
        } else if lower == "/edit" {
            edit = true;
        } else if lower == "/?" || lower == "--help" {
            usage();
        } else {
            words.push(arg.to_string());
        }
    }
    // The kernel splits the command line at spaces: a path with spaces
    // arrives in pieces.
    let path = words.join(" ");
    if !path.is_empty() {
        match read_file(&path) {
            Some(bytes) => {
                file = RdpFile::parse(&rdpfile::text_of(&bytes));
                println(&format!("mstsc: opened '{path}' ({})", file.address));
                direct = !edit;
            }
            None => {
                println(&format!("mstsc: cannot open '{path}'"));
                usage();
            }
        }
    }
    if let Some(address) = address {
        file.address = address;
        file.user = String::new();
        direct = true;
    }
    if let Some(user) = user {
        file.user = user;
    }
    if let Some(width) = width {
        file.width = width;
        file.screen_mode = 1;
    }
    if let Some(height) = height {
        file.height = height;
        file.screen_mode = 1;
    }
    if full_screen {
        file.screen_mode = 2;
    }
    if let Some(gfx) = gfx {
        file.gfx = gfx;
    }
    match sec.as_deref() {
        Some("tls") => file.credssp = false,
        Some("nla") => (file.credssp, file.authentication_level) = (true, 1),
        Some("auto") => (file.credssp, file.authentication_level) = (true, 2),
        Some(other) => println(&format!("mstsc: /sec:{other} unknown (tls, nla, auto)")),
        None => {}
    }
    file.view_only = view_only;
    if file.user.is_empty() && !file.address.is_empty() {
        file.user = remembered_user(&file.address).unwrap_or_default();
    }

    let mut message: Option<String> = None;
    loop {
        let choice = dialog::run(&mut file, message.take(), direct);
        direct = false;
        let Choice::Connect { file: chosen, password } = choice else {
            println("mstsc: closed");
            user_progs::exit(0);
        };
        file = chosen;
        save_last(&file, gfx.is_some());
        remember_recent(&file.address);
        match session::run(&file, &password) {
            Ended::Closed => {
                println("mstsc: session closed");
                user_progs::exit(0);
            }
            Ended::Error(text) => {
                println(&format!("mstsc: error: {text}"));
                message = Some(text);
            }
        }
    }
}
