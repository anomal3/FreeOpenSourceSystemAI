//! The connection window: «Компьютер», «Пользователь», «Показать параметры»
//! (screen, colours, sound, keys, input, security, clipboard, slow network,
//! open and save `.rdp`), and the credentials page («Введите учётные
//! данные»), as in mstsc.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use mini_ui::draw;
use mini_ui::iconset::{self, Fi};
use mini_ui::paint::{self, Ctx, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Scale, Surface, theme};
use rdp_client::rdpfile::{self, RdpFile};
use user_progs::app;
use user_progs::filedlg::{Dialog as FileDialog, Filter, Options, Outcome};
use user_progs::{Window, WinEvent, monotonic_ms, nanosleep, println};

use crate::{Choice, check, input, wrap};

const ENTER: u32 = '\n' as u32;
const RETURN: u32 = '\r' as u32;
const ESCAPE: u32 = 0x1B;
const BACKSPACE: u32 = 0x08;
const TAB: u32 = '\t' as u32;
const SPACE: u32 = ' ' as u32;
const CTRL_V: u32 = 0x16;
const MAX_FIELD: usize = 200;

/// Screen sizes of the list (as mstsc's «Параметры экрана»); the
/// monitor's own size is added, sizes bigger than it are left out.
const SIZES: [(u32, u32); 18] = [
    (640, 480),
    (800, 600),
    (1024, 768),
    (1152, 864),
    (1280, 720),
    (1280, 768),
    (1280, 800),
    (1280, 1024),
    (1360, 768),
    (1366, 768),
    (1440, 900),
    (1600, 900),
    (1600, 1200),
    (1680, 1050),
    (1920, 1080),
    (1920, 1200),
    (2560, 1440),
    (3840, 2160),
];

/// The entries of the screen list: (0, 0) — full screen first, then the
/// sizes up to the monitor's (and the monitor's own one), small to big.
fn screen_entries(monitor: (u32, u32)) -> Vec<(u32, u32)> {
    let (mw, mh) = (monitor.0.max(1024), monitor.1.max(768));
    let mut list: Vec<(u32, u32)> = SIZES.iter().copied().filter(|&(w, h)| w <= mw && h <= mh).collect();
    if monitor.0 >= 640 && monitor.1 >= 480 && !list.contains(&monitor) {
        list.push(monitor);
    }
    list.sort_by_key(|&(w, h)| (u64::from(w) * u64::from(h), w));
    list.insert(0, (0, 0));
    list
}

fn screen_label(entry: (u32, u32), monitor: (u32, u32)) -> String {
    match entry {
        (0, 0) => format!("Во весь экран ({} × {})", monitor.0, monitor.1),
        e if e == monitor => format!("{} × {} — как этот экран", e.0, e.1),
        (w, h) => format!("{w} × {h}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Main,
    Credentials,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    Host,
    User,
    Password,
    Remember,
}

/// A row of the options: what the arrows change.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Opt {
    Screen,
    Colors,
    Sound,
    Keys,
    Input,
    Security,
}

const OPTS: [Opt; 6] = [Opt::Screen, Opt::Colors, Opt::Sound, Opt::Keys, Opt::Input, Opt::Security];

struct Plan {
    host: Rect,
    drop: Rect,
    user: Rect,
    hint: Rect,
    message: Rect,
    options: Rect,
    rows: [Rect; 6],
    clipboard: Rect,
    slow: Rect,
    /// «Графический конвейер (RemoteFX)» (14.12).
    gfx: Rect,
    open: Rect,
    save: Rect,
    toggle: Rect,
    connect: Rect,
    // credentials page
    password: Rect,
    remember: Rect,
    ok: Rect,
    cancel: Rect,
}

fn plan(ctx: Ctx, area: Rect, expanded: bool, page: Page) -> Plan {
    let pad = ctx.px(24) as i32;
    let label_w = ctx.px(140) as i32;
    let fh = ctx.px(34);
    let fx = area.x + pad + label_w;
    let fw = (area.right() - pad - fx).max(0) as u32;
    let top = area.y + ctx.px(84) as i32;
    let host = Rect::new(fx, top, fw, fh);
    let drop = Rect::new(host.right() - ctx.px(34) as i32, host.y, ctx.px(34), fh);
    let user = Rect::new(fx, host.bottom() + ctx.px(10) as i32, fw, fh);
    let hint = Rect::new(area.x + pad, user.bottom() + ctx.px(8) as i32, area.w.saturating_sub(2 * pad as u32), ctx.px(22));
    let message = Rect::new(hint.x, hint.bottom() + ctx.px(4) as i32, hint.w, ctx.px(60));
    let options = Rect::new(area.x, message.bottom() + ctx.px(4) as i32, area.w, if expanded { ctx.px(384) } else { 0 });
    let row_h = ctx.px(36) as i32;
    let mut rows = [Rect::new(0, 0, 0, 0); 6];
    for (i, row) in rows.iter_mut().enumerate() {
        *row = Rect::new(fx, options.y + ctx.px(8) as i32 + i as i32 * row_h, fw, ctx.px(30));
    }
    let clipboard = Rect::new(area.x + pad, rows[5].bottom() + ctx.px(10) as i32, area.w.saturating_sub(2 * pad as u32), ctx.px(28));
    let slow = Rect::new(clipboard.x, clipboard.bottom() + ctx.px(4) as i32, clipboard.w, ctx.px(28));
    let gfx = Rect::new(clipboard.x, slow.bottom() + ctx.px(4) as i32, clipboard.w, ctx.px(28));
    let bh = ctx.px(34);
    let bw = ctx.px(150);
    let open = Rect::new(area.x + pad, gfx.bottom() + ctx.px(10) as i32, bw, bh);
    let save = Rect::new(open.right() + ctx.px(10) as i32, open.y, bw + ctx.px(20), bh);
    let by = area.bottom() - pad - bh as i32;
    let connect = Rect::new(area.right() - pad - ctx.px(140) as i32, by, ctx.px(140), bh);
    let toggle = Rect::new(area.x + pad, by, ctx.px(220), bh);
    // Credentials page.
    let password = Rect::new(fx, user.bottom() + ctx.px(10) as i32, fw, fh);
    let remember = Rect::new(area.x + pad, password.bottom() + ctx.px(12) as i32, area.w.saturating_sub(2 * pad as u32), ctx.px(28));
    let cancel = Rect::new(area.right() - pad - ctx.px(120) as i32, by, ctx.px(120), bh);
    let ok = Rect::new(cancel.x - ctx.px(10) as i32 - ctx.px(120) as i32, by, ctx.px(120), bh);
    let _ = page;
    Plan { host, drop, user, hint, message, options, rows, clipboard, slow, gfx, open, save, toggle, connect, password, remember, ok, cancel }
}

struct State {
    file: RdpFile,
    page: Page,
    focus: Focus,
    host: String,
    user: String,
    password: String,
    remember: bool,
    expanded: bool,
    message: Option<String>,
    recent: Vec<String>,
    recent_open: bool,
    /// The monitor's size (the «как этот экран» entry and the full screen).
    monitor: (u32, u32),
    /// The screen size list is open: the entry under the mouse or the
    /// arrows, and the first entry shown.
    screens_open: bool,
    screens_hot: usize,
    screens_top: usize,
    file_dialog: Option<(FileDialog, bool)>,
    done: Option<Choice>,
}

impl State {
    fn field(&mut self) -> Option<&mut String> {
        match self.focus {
            Focus::Host => Some(&mut self.host),
            Focus::User => Some(&mut self.user),
            Focus::Password => Some(&mut self.password),
            Focus::Remember => None,
        }
    }

    fn insert(&mut self, ch: char) {
        if let Some(field) = self.field() {
            if field.chars().count() < MAX_FIELD {
                field.push(ch);
            }
        }
        self.message = None;
    }

    fn user_parts(&self) -> (String, String) {
        let user = self.user.trim();
        match user.split_once('\\') {
            Some((domain, name)) => (domain.to_string(), name.to_string()),
            None => (String::new(), user.to_string()),
        }
    }

    fn sync_file(&mut self) {
        self.file.address = self.host.trim().to_string();
        let (domain, user) = self.user_parts();
        self.file.domain = domain;
        self.file.user = user;
    }

    /// «Подключить».
    fn connect(&mut self) {
        if self.host.trim().is_empty() {
            self.message = Some(String::from("Введите имя или адрес удалённого компьютера."));
            self.focus = Focus::Host;
            return;
        }
        self.sync_file();
        self.page = Page::Credentials;
        self.focus = if self.user.trim().is_empty() { Focus::User } else { Focus::Password };
        self.password.clear();
        println(&format!("mstsc: credentials asked for {}", self.file.address));
    }

    /// «ОК» on the credentials page.
    fn submit(&mut self) {
        self.sync_file();
        let nla_only = self.file.credssp && self.file.authentication_level != 0 && security(&self.file) == 1;
        if self.file.user.is_empty() && nla_only {
            self.message = Some(String::from("Для проверки подлинности на уровне сети нужно имя пользователя."));
            self.focus = Focus::User;
            return;
        }
        if self.remember && !self.user.trim().is_empty() {
            crate::remember_user(&self.file.address, self.user.trim());
        }
        println(&format!("mstsc: connect to {} as '{}'", self.file.address, self.user.trim()));
        self.done = Some(Choice::Connect { file: self.file.clone(), password: core::mem::take(&mut self.password) });
    }

    fn cancel(&mut self) {
        if self.page == Page::Credentials {
            self.page = Page::Main;
            self.focus = Focus::Host;
            self.password.clear();
        } else {
            self.done = Some(Choice::Quit);
        }
    }

    fn cycle(&mut self, opt: Opt, step: i32) {
        if opt == Opt::Screen {
            // The list opens instead (see `open_screens`); this steps
            // through its entries.
            let entries = screen_entries(self.monitor);
            let now = self.screen_index(&entries);
            let next = ((now as i32 + step).rem_euclid(entries.len() as i32)) as usize;
            self.choose_screen(entries[next]);
            return;
        }
        let f = &mut self.file;
        let turn = |value: usize, len: usize| ((value as i32 + step).rem_euclid(len as i32)) as usize;
        match opt {
            Opt::Screen => {}
            Opt::Colors => f.bpp = if f.bpp == 16 { 32 } else { 16 },
            Opt::Sound => f.audio_mode = turn(f.audio_mode as usize, 3) as u32,
            Opt::Keys => f.keyboard_hook = if f.keyboard_hook == 0 { 2 } else { 0 },
            Opt::Input => f.unicode_input = !f.unicode_input,
            Opt::Security => {
                let next = turn(security(f) as usize, 3);
                match next {
                    0 => (f.credssp, f.authentication_level) = (true, 2),
                    1 => (f.credssp, f.authentication_level) = (true, 1),
                    _ => (f.credssp, f.authentication_level) = (false, 2),
                }
            }
        }
    }

    /// Where the current choice is in `entries`.
    fn screen_index(&self, entries: &[(u32, u32)]) -> usize {
        let f = &self.file;
        if f.screen_mode == 2 {
            return 0;
        }
        entries.iter().position(|&(w, h)| w == f.width && h == f.height).unwrap_or(0)
    }

    fn choose_screen(&mut self, entry: (u32, u32)) {
        let f = &mut self.file;
        if entry == (0, 0) {
            f.screen_mode = 2;
        } else {
            f.screen_mode = 1;
            (f.width, f.height) = entry;
        }
        println(&format!("mstsc: screen size {}", if entry == (0, 0) { String::from("full screen") } else { format!("{}x{}", entry.0, entry.1) }));
    }

    fn open_screens(&mut self, ctx: Ctx, area: Rect) {
        let entries = screen_entries(self.monitor);
        self.screens_hot = self.screen_index(&entries);
        self.screens_top = 0;
        self.screens_open = true;
        let p = plan(ctx, area, self.expanded, self.page);
        let (list, row_h, rows) = self.screens_plan(ctx, area, p.rows[0]);
        self.scroll_to_hot(rows);
        println(&format!("mstsc: screen size list opened, {} entries, {rows} shown", entries.len()));
        // Where the entries are (content points): the test stand aims at them.
        for i in 0..rows {
            let index = self.screens_top + i;
            println(&format!("mstsc: screens entry {index} at {},{}", list.x + list.w as i32 / 2, list.y + i as i32 * row_h + row_h / 2));
        }
    }

    /// The open list: its rectangle, row height, rows that fit and where.
    fn screens_plan(&self, ctx: Ctx, area: Rect, row: Rect) -> (Rect, i32, usize) {
        let count = screen_entries(self.monitor).len();
        let row_h = ctx.px(28) as i32;
        let below = (area.bottom() - row.bottom() - ctx.px(8) as i32).max(0);
        let above = (row.y - area.y - ctx.px(8) as i32).max(0);
        let fit_below = (below / row_h) as usize;
        let fit_above = (above / row_h) as usize;
        let (rows, down) = if fit_below >= count.min(8) || fit_below >= fit_above { (count.min(fit_below.max(1)), true) } else { (count.min(fit_above.max(1)), false) };
        let h = rows as i32 * row_h;
        let y = if down { row.bottom() } else { row.y - h };
        (Rect::new(row.x, y, row.w, h as u32), row_h, rows)
    }

    /// Keep the highlighted entry inside the shown rows.
    fn scroll_to_hot(&mut self, rows: usize) {
        if self.screens_hot < self.screens_top {
            self.screens_top = self.screens_hot;
        } else if self.screens_hot >= self.screens_top + rows {
            self.screens_top = self.screens_hot + 1 - rows;
        }
    }

    fn start_file_dialog(&mut self, save: bool) {
        let filters = alloc::vec![Filter::new("Подключения к удалённому рабочему столу", &["rdp"]), Filter::all()];
        let options = if save {
            let name = if self.host.trim().is_empty() { String::from("Подключение.rdp") } else { format!("{}.rdp", self.host.trim().replace(':', "_")) };
            Options::save(&name).filters(filters)
        } else {
            Options::open().filters(filters)
        };
        match FileDialog::start(&options, "mstsc") {
            Ok(dialog) => self.file_dialog = Some((dialog, save)),
            Err(why) => self.message = Some(format!("Окно выбора файла не открылось: {why}")),
        }
    }

    fn poll_file_dialog(&mut self) -> bool {
        let Some((dialog, save)) = self.file_dialog.as_mut() else { return false };
        let save = *save;
        let Some(outcome) = dialog.poll() else { return false };
        self.file_dialog = None;
        if let Outcome::Chosen(path) = outcome {
            if save {
                self.sync_file();
                let ok = crate::write_file(&path, &self.file.to_bytes());
                println(&format!("mstsc: saved '{path}': {ok}"));
                self.message = Some(if ok { format!("Подключение сохранено: {path}") } else { format!("Не удалось сохранить {path}") });
            } else if let Some(bytes) = crate::read_file(&path) {
                self.file = RdpFile::parse(&rdpfile::text_of(&bytes));
                self.host = self.file.address.clone();
                self.user = joined_user(&self.file);
                println(&format!("mstsc: opened '{path}' ({})", self.file.address));
            }
        }
        true
    }

    fn key(&mut self, code: u32, mods: i32, latin: u32) {
        let ctrl = mods & user_abi::WIN_MOD_CTRL != 0;
        let shift = mods & user_abi::WIN_MOD_SHIFT != 0;
        if self.screens_open {
            let count = screen_entries(self.monitor).len();
            match code {
                user_abi::WIN_KEY_DOWN => self.screens_hot = (self.screens_hot + 1).min(count - 1),
                user_abi::WIN_KEY_UP => self.screens_hot = self.screens_hot.saturating_sub(1),
                user_abi::WIN_KEY_HOME => self.screens_hot = 0,
                user_abi::WIN_KEY_END => self.screens_hot = count - 1,
                ENTER | RETURN | SPACE => {
                    let entry = screen_entries(self.monitor)[self.screens_hot];
                    self.choose_screen(entry);
                    self.screens_open = false;
                }
                _ => self.screens_open = false,
            }
            return;
        }
        if self.recent_open && code != user_abi::WIN_KEY_DOWN {
            self.recent_open = false;
            if code == ESCAPE {
                return;
            }
        }
        match code {
            ENTER | RETURN => match (self.page, self.focus) {
                (Page::Main, Focus::Host) if self.user.trim().is_empty() && !self.host.trim().is_empty() => self.focus = Focus::User,
                (Page::Main, _) => self.connect(),
                (Page::Credentials, _) => self.submit(),
            },
            ESCAPE => self.cancel(),
            TAB => {
                self.focus = match (self.page, self.focus, shift) {
                    (Page::Main, Focus::Host, _) => Focus::User,
                    (Page::Main, _, _) => Focus::Host,
                    (Page::Credentials, Focus::User, false) | (Page::Credentials, Focus::Remember, true) => Focus::Password,
                    (Page::Credentials, Focus::Password, false) | (Page::Credentials, Focus::User, true) => Focus::Remember,
                    (Page::Credentials, _, _) => Focus::User,
                };
            }
            SPACE if self.focus == Focus::Remember => self.remember = !self.remember,
            BACKSPACE => {
                if let Some(field) = self.field() {
                    field.pop();
                }
            }
            user_abi::WIN_KEY_DOWN if self.page == Page::Main && self.focus == Focus::Host => {
                if self.recent_open {
                    let at = self.recent.iter().position(|r| *r == self.host).map_or(0, |i| (i + 1) % self.recent.len().max(1));
                    if let Some(next) = self.recent.get(at).cloned() {
                        self.choose_recent(&next);
                    }
                }
                self.recent_open = !self.recent.is_empty();
            }
            CTRL_V => self.paste(),
            _ if ctrl && (latin == 'v' as u32 || latin == 'V' as u32) => self.paste(),
            code if code < user_abi::WIN_KEY_NAMED => {
                if let Some(ch) = char::from_u32(code).filter(|c| !c.is_control()) {
                    self.insert(ch);
                }
            }
            _ => {}
        }
    }

    fn paste(&mut self) {
        for ch in user_progs::clipboard_get().chars().filter(|ch| !ch.is_control()) {
            self.insert(ch);
        }
    }

    fn choose_recent(&mut self, address: &str) {
        self.host = address.to_string();
        if let Some(user) = crate::remembered_user(address) {
            self.user = user;
        }
    }

    fn click(&mut self, ctx: Ctx, area: Rect, x: i32, y: i32) {
        let p = plan(ctx, area, self.expanded, self.page);
        if self.screens_open {
            self.screens_open = false;
            let (list, row_h, rows) = self.screens_plan(ctx, area, p.rows[0]);
            if list.contains(x, y) {
                let index = self.screens_top + ((y - list.y) / row_h) as usize;
                if index < (self.screens_top + rows).min(screen_entries(self.monitor).len()) {
                    let entry = screen_entries(self.monitor)[index];
                    self.choose_screen(entry);
                }
            }
            return;
        }
        if self.recent_open {
            self.recent_open = false;
            let row_h = ctx.px(30) as i32;
            if x >= p.host.x && x < p.host.right() && y >= p.host.bottom() {
                let index = ((y - p.host.bottom()) / row_h) as usize;
                if let Some(address) = self.recent.get(index).cloned() {
                    self.choose_recent(&address);
                    println(&format!("mstsc: recent '{address}' chosen"));
                    return;
                }
            }
        }
        match self.page {
            Page::Main => {
                if p.drop.contains(x, y) {
                    self.recent_open = !self.recent.is_empty();
                    self.focus = Focus::Host;
                } else if p.host.contains(x, y) {
                    self.focus = Focus::Host;
                } else if p.user.contains(x, y) {
                    self.focus = Focus::User;
                } else if p.connect.contains(x, y) {
                    self.connect();
                } else if p.toggle.contains(x, y) {
                    self.expanded = !self.expanded;
                    println(&format!("mstsc: options {}", if self.expanded { "shown" } else { "hidden" }));
                    if self.expanded {
                        let row = plan(ctx, area, true, self.page).rows[0];
                        println(&format!("mstsc: screens row at {},{}", row.x + row.w as i32 / 2, row.y + row.h as i32 / 2));
                    }
                } else if self.expanded {
                    for (i, row) in p.rows.iter().enumerate() {
                        if row.contains(x, y) {
                            if OPTS[i] == Opt::Screen {
                                self.open_screens(ctx, area);
                                continue;
                            }
                            let step = if x < row.x + ctx.px(36) as i32 { -1 } else { 1 };
                            self.cycle(OPTS[i], step);
                        }
                    }
                    if p.clipboard.contains(x, y) {
                        self.file.clipboard = !self.file.clipboard;
                    } else if p.slow.contains(x, y) {
                        self.file.slow_network = !self.file.slow_network;
                    } else if p.gfx.contains(x, y) {
                        self.file.gfx = !self.file.gfx;
                        println(&format!("mstsc: graphics pipeline {}", if self.file.gfx { "on" } else { "off" }));
                    } else if p.open.contains(x, y) {
                        self.start_file_dialog(false);
                    } else if p.save.contains(x, y) {
                        self.start_file_dialog(true);
                    }
                }
            }
            Page::Credentials => {
                if p.user.contains(x, y) {
                    self.focus = Focus::User;
                } else if p.password.contains(x, y) {
                    self.focus = Focus::Password;
                } else if p.remember.contains(x, y) {
                    self.focus = Focus::Remember;
                    self.remember = !self.remember;
                } else if p.ok.contains(x, y) {
                    self.submit();
                } else if p.cancel.contains(x, y) {
                    self.cancel();
                }
            }
        }
    }

    /// The mouse moved: light the entry of the open list under it.
    fn hover(&mut self, ctx: Ctx, area: Rect, x: i32, y: i32) -> bool {
        if !self.screens_open {
            return false;
        }
        let p = plan(ctx, area, self.expanded, self.page);
        let (list, row_h, _) = self.screens_plan(ctx, area, p.rows[0]);
        if !list.contains(x, y) {
            return false;
        }
        let index = (self.screens_top + ((y - list.y) / row_h) as usize).min(screen_entries(self.monitor).len() - 1);
        let changed = index != self.screens_hot;
        self.screens_hot = index;
        changed
    }

    /// The wheel over the open list scrolls it.
    fn wheel(&mut self, ctx: Ctx, area: Rect, clicks: i32) -> bool {
        if !self.screens_open {
            return false;
        }
        let p = plan(ctx, area, self.expanded, self.page);
        let (_, _, rows) = self.screens_plan(ctx, area, p.rows[0]);
        let count = screen_entries(self.monitor).len();
        let top = (self.screens_top as i32 - clicks).clamp(0, count.saturating_sub(rows) as i32) as usize;
        let changed = top != self.screens_top;
        self.screens_top = top;
        changed
    }

    fn draw(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        let p = ctx.palette;
        s.fill(area, theme::window_bg());
        let pl = plan(ctx, area, self.expanded, self.page);
        // Header band.
        let band = Rect::new(area.x, area.y, area.w, ctx.px(68));
        s.fill(band, ctx.flat(p.acctint));
        let g = ctx.px(36);
        let icon = Rect::new(area.x + ctx.px(22) as i32, area.y + ctx.px(16) as i32, g, g);
        draw::rounded(s, icon, ctx.px(8), p.acc, 255);
        if self.page == Page::Main {
            crate::monitor_icon(s, ctx, icon.shrink(ctx.px(7)), p.acc_ink, p.acc);
        } else {
            iconset::draw(s, Fi::Lock, icon.x + ctx.px(7) as i32, icon.y + ctx.px(7) as i32, g - ctx.px(14), p.acc_ink, 255);
        }
        let tx = icon.right() + ctx.px(14) as i32;
        let room = (area.right() - tx - ctx.px(16) as i32).max(0) as u32;
        let (title, sub) = match self.page {
            Page::Main => ("Подключение к удалённому", "рабочему столу"),
            Page::Credentials => ("Введите учётные данные", ""),
        };
        let line = i32::from(ctx.face(Role::Title).line);
        if sub.is_empty() {
            paint::text_clipped(ctx, s, Role::Title, tx, area.y + (ctx.px(68) as i32 - line) / 2, room, title, p.ink);
        } else {
            paint::text_clipped(ctx, s, Role::Title, tx, area.y + ctx.px(10) as i32, room, title, p.ink);
            paint::text_clipped(ctx, s, Role::Title, tx, area.y + ctx.px(10) as i32 + line, room, sub, p.ink);
        }
        let label = |s: &mut Surface, rect: Rect, text: &str| {
            paint::text_clipped(ctx, s, Role::Body, area.x + ctx.px(24) as i32, paint::baseline(ctx, Role::Body, rect), ctx.px(136), text, p.ink2);
        };
        match self.page {
            Page::Main => {
                label(s, pl.host, "Компьютер:");
                input(ctx, s, pl.host, &self.host, "например, 192.168.1.10 или win11.local", self.focus == Focus::Host);
                let gx = pl.drop.x + (pl.drop.w as i32 - ctx.px(10) as i32) / 2;
                paint::text_clipped(ctx, s, Role::Body, gx, paint::baseline(ctx, Role::Body, pl.drop), ctx.px(16), "▾", p.ink3);
                label(s, pl.user, "Пользователь:");
                input(ctx, s, pl.user, &self.user, "ДОМЕН\\имя или имя", self.focus == Focus::User);
                paint::text_clipped(ctx, s, Role::Caption, pl.hint.x, paint::baseline(ctx, Role::Caption, pl.hint), pl.hint.w, "При подключении будут запрошены учётные данные.", p.ink3);
                self.draw_message(s, ctx, pl.message);
                if self.expanded {
                    self.draw_options(s, ctx, area, &pl);
                }
                let toggle = if self.expanded { "▴ Скрыть параметры" } else { "▾ Показать параметры" };
                paint::button(ctx, s, pl.toggle, Weight::Normal, toggle, false);
                paint::button(ctx, s, pl.connect, Weight::Primary, "Подключить", false);
                if self.expanded && self.screens_open {
                    self.draw_screens(s, ctx, area, pl.rows[0]);
                }
                if self.recent_open {
                    let row_h = ctx.px(30);
                    let list = Rect::new(pl.host.x, pl.host.bottom(), pl.host.w, row_h * self.recent.len() as u32);
                    s.fill(list, theme::window_bg());
                    draw::rounded_stroke(s, list, ctx.px(4), p.ink4, 255);
                    for (i, address) in self.recent.iter().enumerate() {
                        let row = Rect::new(list.x, list.y + (i as u32 * row_h) as i32, list.w, row_h);
                        if *address == self.host {
                            s.fill(row.shrink(2), ctx.flat(p.acctint));
                        }
                        paint::text_clipped(ctx, s, Role::Body, row.x + ctx.px(10) as i32, paint::baseline(ctx, Role::Body, row), row.w.saturating_sub(ctx.px(20)), address, p.ink);
                    }
                }
            }
            Page::Credentials => {
                let target = format!("Для подключения к {}", self.host.trim());
                paint::text_clipped(ctx, s, Role::Body, area.x + ctx.px(24) as i32, pl.host.y + ctx.px(6) as i32, area.w.saturating_sub(ctx.px(48)), &target, p.ink3);
                label(s, pl.user, "Пользователь:");
                input(ctx, s, pl.user, &self.user, "ДОМЕН\\имя или имя", self.focus == Focus::User);
                label(s, pl.password, "Пароль:");
                let stars: String = "●".repeat(self.password.chars().count());
                input(ctx, s, pl.password, &stars, "Пароль", self.focus == Focus::Password);
                check(ctx, s, pl.remember, self.remember, "Запомнить пользователя", self.focus == Focus::Remember);
                let note = Rect::new(pl.remember.x, pl.remember.bottom(), pl.remember.w, ctx.px(44));
                let mut y = note.y + ctx.px(2) as i32;
                for part in wrap(ctx, Role::Caption, "Пароль не сохраняется: в FossAi пока нет защищённого хранилища паролей — его спросят при каждом подключении.", note.w) {
                    paint::text_clipped(ctx, s, Role::Caption, note.x, y, note.w, &part, p.ink3);
                    y += i32::from(ctx.face(Role::Caption).line);
                }
                let msg = Rect::new(note.x, note.bottom() + ctx.px(6) as i32, note.w, ctx.px(44));
                self.draw_message(s, ctx, msg);
                paint::button(ctx, s, pl.ok, Weight::Primary, "ОК", false);
                paint::button(ctx, s, pl.cancel, Weight::Normal, "Отмена", false);
            }
        }
    }

    fn draw_message(&self, s: &mut Surface, ctx: Ctx, rect: Rect) {
        let Some(message) = &self.message else { return };
        let p = ctx.palette;
        let g = ctx.px(16);
        iconset::draw(s, Fi::Warning, rect.x, rect.y + ctx.px(2) as i32, g, p.bad_ink, 255);
        let mut y = rect.y;
        let line = i32::from(ctx.face(Role::Caption).line);
        for part in wrap(ctx, Role::Caption, message, rect.w.saturating_sub(ctx.px(24))).into_iter().take(3) {
            paint::text_clipped(ctx, s, Role::Caption, rect.x + ctx.px(24) as i32, y, rect.w.saturating_sub(ctx.px(24)), &part, p.bad_ink);
            y += line;
        }
    }

    /// The open list of screen sizes, as a drop-down under (or over) its row.
    fn draw_screens(&self, s: &mut Surface, ctx: Ctx, area: Rect, row: Rect) {
        let p = ctx.palette;
        let (list, row_h, rows) = self.screens_plan(ctx, area, row);
        let entries = screen_entries(self.monitor);
        draw::shadow(s, list, ctx.px(6), ctx.px(10), Color::rgb(0, 0, 0), 60);
        draw::rounded(s, list, ctx.px(6), theme::window_bg(), 255);
        draw::rounded_stroke(s, list, ctx.px(6), p.ink4, 255);
        let current = self.screen_index(&entries);
        for i in 0..rows {
            let index = self.screens_top + i;
            let Some(&entry) = entries.get(index) else { break };
            let r = Rect::new(list.x, list.y + i as i32 * row_h, list.w, row_h as u32);
            if index == self.screens_hot {
                draw::rounded(s, r.shrink(ctx.px(3)), ctx.px(4), ctx.flat(p.acctint), 255);
            }
            if index == current {
                iconset::draw(s, Fi::Check, r.x + ctx.px(8) as i32, r.y + (row_h - ctx.px(14) as i32) / 2, ctx.px(14), p.acc, 255);
            }
            let label = screen_label(entry, self.monitor);
            paint::text_clipped(ctx, s, Role::Body, r.x + ctx.px(30) as i32, paint::baseline(ctx, Role::Body, r), r.w.saturating_sub(ctx.px(40)), &label, p.ink);
        }
        // More above or below: a small arrow at the edge.
        if self.screens_top > 0 {
            paint::text_clipped(ctx, s, Role::Caption, list.right() - ctx.px(20) as i32, list.y + ctx.px(2) as i32, ctx.px(16), "▴", p.ink3);
        }
        if self.screens_top + rows < entries.len() {
            paint::text_clipped(ctx, s, Role::Caption, list.right() - ctx.px(20) as i32, list.bottom() - ctx.px(18) as i32, ctx.px(16), "▾", p.ink3);
        }
    }

    fn draw_options(&self, s: &mut Surface, ctx: Ctx, area: Rect, pl: &Plan) {
        let p = ctx.palette;
        s.fill(Rect::new(area.x + ctx.px(24) as i32, pl.options.y, area.w.saturating_sub(ctx.px(48)), 1), p.ink4);
        let f = &self.file;
        for (i, opt) in OPTS.iter().enumerate() {
            let row = pl.rows[i];
            let (name, value) = match opt {
                Opt::Screen => (
                    "Экран:",
                    if f.screen_mode == 2 { screen_label((0, 0), self.monitor) } else { screen_label((f.width, f.height), self.monitor) },
                ),
                Opt::Colors => ("Цвета:", String::from(if f.bpp == 16 { "Среднее качество (16 бит)" } else { "Наилучшее качество (32 бит)" })),
                Opt::Sound => (
                    "Звук:",
                    String::from(match f.audio_mode {
                        0 => "Воспроизводить на этом компьютере",
                        1 => "Оставить на удалённом компьютере",
                        _ => "Не воспроизводить",
                    }),
                ),
                Opt::Keys => ("Клавиши Windows:", String::from(if f.keyboard_hook == 0 { "На этом компьютере" } else { "Удалённо — в полноэкранном режиме" })),
                Opt::Input => ("Ввод:", String::from(if f.unicode_input { "Символы (раскладка этого компьютера)" } else { "Клавиши (раскладка удалённого)" })),
                Opt::Security => (
                    "Защита:",
                    String::from(match security(f) {
                        0 => "Авто: NLA или TLS",
                        1 => "Только NLA (CredSSP)",
                        _ => "Только TLS, вход на удалённом",
                    }),
                ),
            };
            paint::text_clipped(ctx, s, Role::Body, area.x + ctx.px(24) as i32, paint::baseline(ctx, Role::Body, row), ctx.px(136), name, p.ink2);
            paint::sunk(ctx, s, row, ctx.px(6));
            let arrow = ctx.px(30);
            if *opt == Opt::Screen {
                // A drop-down list, as in mstsc.
                draw::rounded_stroke(s, row, ctx.px(6), if self.screens_open { p.acc } else { p.ink4 }, 255);
                paint::text_clipped(ctx, s, Role::Body, row.x + ctx.px(12) as i32, paint::baseline(ctx, Role::Body, row), row.w.saturating_sub(ctx.px(48)), &value, p.ink);
                iconset::draw(s, Fi::ChevronDown, row.right() - ctx.px(26) as i32, row.y + (row.h as i32 - ctx.px(14) as i32) / 2, ctx.px(14), p.ink2, 255);
                continue;
            }
            paint::text_clipped(ctx, s, Role::Body, row.x + ctx.px(10) as i32, paint::baseline(ctx, Role::Body, row), arrow, "◀", p.acc);
            paint::text_clipped(ctx, s, Role::Body, row.right() - ctx.px(22) as i32, paint::baseline(ctx, Role::Body, row), arrow, "▶", p.acc);
            paint::text_clipped(ctx, s, Role::Body, row.x + ctx.px(36) as i32, paint::baseline(ctx, Role::Body, row), row.w.saturating_sub(ctx.px(72)), &value, p.ink);
        }
        check(ctx, s, pl.clipboard, f.clipboard, "Буфер обмена (текст в обе стороны)", false);
        check(ctx, s, pl.slow, f.slow_network, "Медленная сеть: без фона и анимации", false);
        check(ctx, s, pl.gfx, f.gfx, "Графический конвейер (RemoteFX)", false);
        paint::button(ctx, s, pl.open, Weight::Normal, "Открыть…", false);
        paint::button(ctx, s, pl.save, Weight::Normal, "Сохранить как…", false);
    }
}

/// 0 — auto, 1 — NLA only, 2 — TLS only.
#[must_use]
pub fn security(file: &RdpFile) -> u32 {
    if !file.credssp {
        2
    } else if file.authentication_level == 1 {
        1
    } else {
        0
    }
}

fn joined_user(file: &RdpFile) -> String {
    if file.domain.is_empty() { file.user.clone() } else { format!("{}\\{}", file.domain, file.user) }
}

fn size(scale: Scale, expanded: bool) -> (u32, u32) {
    (520u32 * scale, (if expanded { 752u32 } else { 380u32 }) * scale)
}

fn open_window(width: u32, height: u32) -> Window {
    let deadline = monotonic_ms() + 30_000;
    loop {
        match Window::open_styled("Подключение к удалённому столу", width, height, user_abi::WIN_STYLE_DIALOG) {
            Ok(window) => return window,
            Err(code) if code != user_abi::ERR_AGAIN || monotonic_ms() > deadline => {
                println(&format!("mstsc: FAILED opening the window: {code}"));
                user_progs::exit(1);
            }
            Err(_) => {
                nanosleep(0, 30_000_000);
            }
        }
    }
}

/// Show the connection window until the person connects or leaves.
pub fn run(file: &mut RdpFile, message: Option<String>, direct: bool) -> Choice {
    let spec = app::Spec { name: "mstsc", title: "Подключение к удалённому столу", period_ms: 5_000 };
    let info = app::start(&spec);
    theme::set_form(theme::form_for(info.screen_w.max(1), info.screen_h.max(1)));
    let scale = app::ui_scale(&info);
    let mut state = State {
        file: file.clone(),
        page: if direct { Page::Credentials } else { Page::Main },
        focus: if direct { Focus::Password } else { Focus::Host },
        host: file.address.clone(),
        user: joined_user(file),
        password: String::new(),
        remember: true,
        expanded: false,
        message,
        recent: crate::recent(),
        recent_open: false,
        monitor: (info.screen_w, info.screen_h),
        screens_open: false,
        screens_hot: 0,
        screens_top: 0,
        file_dialog: None,
        done: None,
    };
    if direct && state.user.trim().is_empty() {
        state.focus = Focus::User;
    }
    let mut expanded = state.expanded;
    let (mut w, mut h) = size(scale, expanded);
    let (w0, h0) = (w.min(info.screen_w.max(320)), h.min(info.screen_h.max(240)));
    let mut window = open_window(w0, h0);
    w = w0;
    h = h0;
    let mut surface = surface_of(&mut window, w, h);
    println(&format!("mstsc: window 'Подключение к удалённому столу' opened, {w}x{h}{}", if direct { ", credentials" } else { "" }));
    let mut dirty = true;
    loop {
        while let Some(event) = window.next_event() {
            let ctx = Ctx::scaled(scale);
            let area = Rect::new(0, 0, w, h);
            match event.kind {
                user_abi::WIN_KEY | user_abi::WIN_POINTER => mini_ui::caret::touch(),
                user_abi::WIN_FOCUS => dirty |= mini_ui::caret::set_focused(event.code != 0),
                _ => {}
            }
            dirty |= handle(&mut state, event, ctx, area);
            if state.screens_open {
                let p = plan(ctx, area, state.expanded, state.page);
                let (_, _, rows) = state.screens_plan(ctx, area, p.rows[0]);
                state.scroll_to_hot(rows);
            }
        }
        if state.poll_file_dialog() {
            dirty = true;
        }
        if let Some(choice) = state.done.take() {
            if let Choice::Connect { file: chosen, .. } = &choice {
                *file = chosen.clone();
            }
            window.close();
            return choice;
        }
        if state.expanded != expanded {
            expanded = state.expanded;
            let (nw, nh) = size(scale, expanded);
            let (nw, nh) = (nw.min(info.screen_w.max(320)), nh.min(info.screen_h.max(240)));
            if window.resize(nw, nh).is_ok() {
                w = nw;
                h = nh;
                surface = surface_of(&mut window, w, h);
            }
            dirty = true;
        }
        if dirty || mini_ui::caret::due() {
            mini_ui::caret::begin_frame();
            state.draw(&mut surface, Rect::new(0, 0, w, h), Ctx::scaled(scale));
            if window.commit() >= 0 {
                dirty = false;
            }
        }
        nanosleep(0, 30_000_000);
    }
}

fn surface_of(window: &mut Window, w: u32, h: u32) -> Surface {
    let base = window.pixels().as_mut_ptr();
    // SAFETY: the kernel mapped exactly `w * h` pixels there for this window
    // and keeps them while it lives; nothing else holds a reference.
    match unsafe { Surface::from_raw(base, w, h) } {
        Some(surface) => surface,
        None => {
            println("mstsc: FAILED the surface the kernel gave makes no sense");
            user_progs::exit(1)
        }
    }
}

fn handle(state: &mut State, event: WinEvent, ctx: Ctx, area: Rect) -> bool {
    match event.kind {
        user_abi::WIN_CLOSE => {
            state.done = Some(Choice::Quit);
            true
        }
        user_abi::WIN_KEY => {
            state.key(event.code, event.x, event.y.max(0) as u32);
            true
        }
        user_abi::WIN_POINTER if event.code == 1 => {
            state.click(ctx, area, event.x, event.y);
            true
        }
        user_abi::WIN_MOVE => state.hover(ctx, area, event.x, event.y),
        user_abi::WIN_WHEEL => state.wheel(ctx, area, event.x),
        user_abi::WIN_FOCUS => true,
        _ => false,
    }
}
