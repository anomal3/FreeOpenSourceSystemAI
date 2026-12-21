//! The windowed setup (29.11, Roman: "like Windows 11 Setup").
//!
//! The steps follow Windows Setup: language and region, "Install now", the
//! product key ("I don't have a product key"), the edition (Standard; Pro is
//! shown and greyed out), the license terms (GPL-3.0, "I accept"), the type of
//! installation, the drive table with Refresh / Delete / Format / New /
//! Extend, then FossAi's own "Components" step, a summary, the copying (a
//! slideshow, a status line and a progress bar) and the restart. There is no
//! account page: the first start of the installed system asks for the name
//! and the password (06.12).
//!
//! Mouse and keyboard both work everywhere. The mouse comes from the firmware
//! (`pointer`); the keyboard: Tab moves the focus over the controls, Enter
//! presses the focused one (or the page's main button when nothing has the
//! focus), Space checks boxes, Esc goes back, arrows choose in lists, F2 drops
//! to the old text mode (`ui.rs`), which stays as the fallback.
//!
//! For the test bench every control is printed once per change of the page:
//! `[setup] spot <name> at X,Y WxH` (see `gui::Ctl::name`), together with a
//! `desktop     : WxH, ui scale 1` line - the format the desktop's spots use,
//! ready for aiming the mouse by name. QEMU's OVMF has no USB or PS/2 mouse
//! driver (only the console splitter's empty virtual pointers show up), so
//! the scenarios drive the wizard from the keyboard.
//!
//! What is written: only the chosen components' packages go to `/media`
//! (`components::keep_flags`), and `/etc/install.cfg` on the state partition
//! keeps the edition and the choice for the first start (OOBE).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;

use mini_ui::iconset::{self, Fi};
use mini_ui::typeface::{self, Role, Tier};
use mini_ui::{Color, Rect, draw};
use uefi::boot;

use crate::activity::{self, Phase};
use crate::components::{self, CATALOG};
use crate::disks::{self, Disk};
use crate::gui::{Btn, Ctl, Hit, P, Ui, size_text, wrap_lines};
use crate::install::{self, Plan};
use crate::keys::{self, Key};
use crate::lang::{Language, Wiz};
use crate::parts::{self, Kind, Row, Table, View, What};
use crate::payload::Payload;
use crate::pointer::{Pointers, Update};
use crate::screen::Display;
use crate::slidepic::SlidePic;
use crate::slides::{self, Slide};
use crate::{Failure, logln};

/// The pages, in order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Language,
    Start,
    Key,
    Edition,
    License,
    Kind,
    Disk,
    Components,
    Ready,
    Progress,
    Done,
    Failed,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Language => "language",
            Page::Start => "start",
            Page::Key => "key",
            Page::Edition => "edition",
            Page::License => "license",
            Page::Kind => "kind",
            Page::Disk => "disk",
            Page::Components => "components",
            Page::Ready => "ready",
            Page::Progress => "progress",
            Page::Done => "done",
            Page::Failed => "failed",
        }
    }

    /// The page "Back" leads to.
    fn back(self) -> Option<Page> {
        Some(match self {
            Page::Start => Page::Language,
            Page::Key => Page::Start,
            Page::Edition => Page::Key,
            Page::License => Page::Edition,
            Page::Kind => Page::License,
            Page::Disk => Page::Kind,
            Page::Components => Page::Disk,
            Page::Ready => Page::Components,
            Page::Failed => Page::Disk,
            _ => return None,
        })
    }
}

/// A message box over the page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dialog {
    /// "Cancel the installation?" (the window's close button).
    Quit,
    /// Confirm deleting the partition of this table row.
    Delete(usize),
    /// Confirm formatting the partition of this table row.
    Format(usize),
    /// Just a text with OK.
    Info(&'static str),
}

/// Language choices (index 0 is the default: the test bench and every older
/// scenario install an English system).
const LANGUAGES: [Language; 2] = [Language::English, Language::Russian];
/// Product keys: none are issued yet, every key typed is refused politely.
const KEY_MAX: usize = 29;
/// Seconds on the "Done" page before the restart.
const RESTART_SECONDS: u32 = 15;
/// Heartbeat ticks (50 ms) of the fade-in of a new slide.
const FADE_FRAMES: u32 = 8;
/// How far an arrow key of the window-move shortcut moves the window.
const MOVE_STEP: i32 = 40;

/// The whole state of the wizard (the payload and the screen live apart: the
/// installation borrows them while this is drawn).
struct St {
    page: Page,
    lang: usize,
    zone: usize,
    keyboard: usize,
    open_drop: Option<u8>,
    drop_first: usize,

    key: String,
    key_error: bool,

    accepted: bool,
    license_skip: usize,
    license_lines: usize,
    license_warn: bool,

    disks: Vec<Disk>,
    views: Vec<View>,
    plans: Vec<Result<Plan, install::Error>>,
    rows: Vec<Row>,
    row: usize,
    row_first: usize,

    choice: Vec<bool>,
    comp_focus: usize,
    sizes: Vec<u64>,
    /// Bytes each component downloads after the installation (21.12).
    downloads: Vec<u64>,
    available: Vec<bool>,
    total: u64,
    debian: u64,

    progress_permille: u32,
    seconds_left: u32,
    failure: Option<Failure>,

    /// Where the window is: the offset from the centre (06.12, the title bar
    /// drags it), the last drawn frame, the centred position and the screen.
    win_off: (i32, i32),
    frame: Rect,
    base: (i32, i32),
    screen: (u32, u32),
    /// Grab point of a drag in progress, relative to the window's corner.
    drag: Option<(i32, i32)>,
    /// The slideshow of the installation and its state: the slide shown, the
    /// firmware second it appeared at, the frames of its fade-in, the
    /// heartbeat tick counter (animation), and the last status line logged.
    slides: Vec<Slide>,
    slide: usize,
    slide_since: u32,
    /// The screenshot of the slide shown, scaled for the current size of the
    /// card (rebuilt when the slide or the size changes; `None` = the icon).
    pic: Option<SlidePic>,
    fade: u32,
    ticks: u32,
    status_logged: String,
    /// The bottom strip of the progress page (status line and bar), for the
    /// partial redraws of the heartbeat.
    strip: Rect,
    progress_logged: bool,

    dialog: Option<Dialog>,
    hover: Option<Ctl>,
    focus: Option<Ctl>,
    pressed: Option<Ctl>,
    hits: Vec<Hit>,
    /// Hits from this index on belong to the dialog (the rest is inert).
    modal_from: usize,
    has_mouse: bool,
    /// What the last `[setup] spot` print described.
    logged: String,
    /// "Text mode" was clicked.
    text_mode: bool,
}

impl St {
    fn language(&self) -> Language {
        LANGUAGES[self.lang.min(LANGUAGES.len() - 1)]
    }

    fn w(&self) -> &'static Wiz {
        self.language().wiz()
    }

    fn russian(&self) -> bool {
        self.language() == Language::Russian
    }

    /// The disk of the selected table row.
    fn disk_index(&self) -> Option<usize> {
        self.rows.get(self.row).map(|row| row.disk)
    }

    /// Can FossAi go onto this disk as the model stands.
    fn disk_ok(&self, index: usize) -> bool {
        self.disks.get(index).is_some_and(Disk::is_usable)
            && self.plans.get(index).is_some_and(Result::is_ok)
            && self.views.get(index).is_some_and(|view| !view.occupied())
    }

    fn rebuild_rows(&mut self) {
        let old = self.rows.get(self.row).copied();
        self.rows = parts::rows(&self.disks, &self.views, &self.plans);
        // Keep the selection on the same disk (and row kind) where possible.
        self.row = old
            .and_then(|old| {
                self.rows
                    .iter()
                    .position(|row| row.disk == old.disk && row.what == old.what)
                    .or_else(|| self.rows.iter().position(|row| row.disk == old.disk))
            })
            .unwrap_or(0)
            .min(self.rows.len().saturating_sub(1));
    }

    /// Recompute the room check of every disk for the current choice.
    fn replan(&mut self, payload: &Payload) {
        let keep = components::keep_flags(payload, &self.choice);
        self.plans = self
            .disks
            .iter()
            .map(|disk| if disk.is_usable() { Plan::for_disk(disk, payload, &keep) } else { Err(install::Error::Disk) })
            .collect();
        self.total = components::total_size(payload, &self.choice);
        self.rebuild_rows();
    }

    fn set_choice(&mut self, choice: Vec<bool>, payload: &Payload) {
        // Only what the medium carries can be chosen; the required stays.
        self.choice = choice
            .iter()
            .zip(&self.available)
            .zip(CATALOG.iter())
            .map(|((&on, &have), c)| c.required || (on && have))
            .collect();
        self.replan(payload);
    }
}

/// Run the wizard. Returns `None` when the person asked for the text mode
/// (the caller runs the old screens with the same payload); every other way
/// out restarts the machine.
pub fn run(display: &mut Display, payload: Payload, disks: Vec<Disk>) -> Option<(Payload, Vec<Disk>)> {
    let (width, height) = display.size();
    let mut pointers = Pointers::open(width, height);
    // The line the test bench reads the screen size from (`aim::screen`).
    logln!("[setup] desktop     : {width}x{height}, ui scale 1, panel 0 px");
    logln!("[setup] windowed setup, mouse {}", if pointers.present() { "found" } else { "not found" });

    let available: Vec<bool> = CATALOG.iter().map(|c| components::available(&payload, c)).collect();
    let sizes: Vec<u64> = CATALOG.iter().map(|c| components::size_of(&payload, c)).collect();
    let downloads: Vec<u64> = CATALOG.iter().map(|c| components::download_of(&payload, c)).collect();
    let views = disks.iter().map(View::read).collect();
    let mut st = St {
        page: Page::Language,
        // The language picked in the start window of the release ISO (0 = English
        // when there was none).
        lang: crate::choice::start_lang().min(LANGUAGES.len() - 1),
        // UTC+03:00: what the test bench chose before (three steps down from
        // UTC) and Moscow time.
        zone: (3 - crate::ui::TIMEZONE_MIN) as usize,
        keyboard: 0,
        open_drop: None,
        drop_first: 0,
        key: String::new(),
        key_error: false,
        accepted: false,
        license_skip: 0,
        license_lines: 0,
        license_warn: false,
        disks,
        views,
        plans: Vec::new(),
        rows: Vec::new(),
        row: 0,
        row_first: 0,
        choice: Vec::new(),
        comp_focus: 0,
        sizes,
        downloads,
        available,
        total: 0,
        debian: components::hidden_size(&payload, "debian"),
        progress_permille: 0,
        seconds_left: RESTART_SECONDS,
        failure: None,
        win_off: (0, 0),
        frame: Rect::new(0, 0, 0, 0),
        base: (0, 0),
        screen: (width, height),
        drag: None,
        slides: slides::all(),
        slide: 0,
        slide_since: 0,
        pic: None,
        fade: FADE_FRAMES,
        ticks: 0,
        status_logged: String::new(),
        strip: Rect::new(0, 0, 0, 0),
        progress_logged: false,
        dialog: None,
        hover: None,
        focus: None,
        pressed: None,
        hits: Vec::new(),
        modal_from: 0,
        has_mouse: pointers.present(),
        logged: String::new(),
        text_mode: false,
    };
    st.set_choice(components::recommended(), &payload);
    // The first disk FossAi can go onto is selected, as in the text mode.
    st.row = st.rows.iter().position(|row| st.disk_ok(row.disk)).unwrap_or(0);

    let mut payload = Some(payload);
    let mut dirty = true;
    let mut last_second = now_second();
    loop {
        if dirty {
            render(display, &mut st);
            if st.has_mouse {
                display.set_cursor(Some((pointers.x, pointers.y)));
            }
            dirty = false;
        }

        let mut idle = true;
        if let Some(key) = keys::poll() {
            idle = false;
            if key == Key::F2 && !matches!(st.page, Page::Progress | Page::Done) {
                logln!("[setup] text mode asked for");
                display.set_cursor(None);
                return payload.map(|p| (p, st.disks));
            }
            if let Key::Move(dx, dy) = key {
                // The keyboard way to move the window (F5-F8, F9 centres it).
                let (x, y) = (st.frame.x + dx * MOVE_STEP, st.frame.y + dy * MOVE_STEP);
                drag_to(&mut st, x, y);
                logln!("[setup] window moved to {},{}", st.base.0 + st.win_off.0, st.base.1 + st.win_off.1);
            } else if key == Key::Center {
                st.win_off = (0, 0);
                logln!("[setup] window centred");
            } else if key == Key::Report {
                // The screen report for a photo (8.12).
                display.show_report();
            } else if let Some(opened) = payload.as_ref() {
                on_key(&mut st, key, opened);
            } else {
                on_key_late(&mut st, key);
            }
            dirty = true;
        }

        let update = pointers.poll();
        if update.moved {
            idle = false;
            if !dirty {
                display.set_cursor(Some((pointers.x, pointers.y)));
            }
        }
        if update.moved || update.pressed || update.released {
            idle = false;
            let (changed, clicked) = handle_pointer(&mut st, update, pointers.x, pointers.y);
            dirty |= changed;
            if let Some(ctl) = clicked {
                st.focus = None;
                match payload.as_ref() {
                    Some(opened) => activate(&mut st, ctl, opened),
                    None => activate_late(&mut st, ctl),
                }
            }
        }
        if update.wheel != 0 {
            idle = false;
            wheel(&mut st, update.wheel);
            dirty = true;
        }

        if st.text_mode {
            logln!("[setup] text mode asked for");
            display.set_cursor(None);
            return payload.map(|p| (p, st.disks));
        }

        // The installation itself: started by `activate`/`on_key` turning the
        // page to Progress, run here where the screen and payload are free.
        if st.page == Page::Progress {
            let ok = match payload.as_mut() {
                Some(opened) => perform(display, &mut st, opened, &mut pointers),
                None => false,
            };
            if ok {
                // Close the medium before "remove the medium" (see main.rs).
                payload = None;
                logln!("[payload] installation medium closed, it can be removed");
                st.page = Page::Done;
                st.seconds_left = RESTART_SECONDS;
                last_second = now_second();
            } else {
                st.page = Page::Failed;
            }
            dirty = true;
            continue;
        }

        if st.page == Page::Done {
            let second = now_second();
            if second != last_second {
                last_second = second;
                st.seconds_left = st.seconds_left.saturating_sub(1);
                if st.seconds_left == 0 {
                    crate::reboot();
                }
                dirty = true;
            }
        }

        if idle && !dirty {
            boot::stall(Duration::from_millis(8));
        }
    }
}

/// Seconds of the firmware clock (for the countdown); a missing clock counts
/// nothing and the button still restarts.
fn now_second() -> u8 {
    uefi::runtime::get_time().map_or(0, |time| time.second())
}

fn hit_at(st: &St, x: i32, y: i32) -> Option<Hit> {
    let from = if st.dialog.is_some() { st.modal_from } else { 0 };
    st.hits[from.min(st.hits.len())..]
        .iter()
        .rev()
        .find(|hit| {
            let r = hit.rect;
            x >= r.x && y >= r.y && x < r.x + r.w as i32 && y < r.y + r.h as i32
        })
        .copied()
}

/// Move the window so that its corner is at (`x`, `y`), keeping the title bar
/// on the screen.
fn drag_to(st: &mut St, x: i32, y: i32) {
    let (sw, sh) = (st.screen.0 as i32, st.screen.1 as i32);
    let w = st.frame.w as i32;
    let x = x.clamp(-(w - 160), sw - 160);
    let y = y.clamp(0, (sh - 48).max(0));
    st.win_off = (x - st.base.0, y - st.base.1);
}

/// The mouse for the window itself: hovering, pressing, dragging the title
/// bar, releasing. Returns whether the screen must be redrawn and the control
/// that was clicked (press and release on the same enabled control).
fn handle_pointer(st: &mut St, update: Update, x: i32, y: i32) -> (bool, Option<Ctl>) {
    let mut dirty = false;
    let mut clicked = None;
    if update.moved {
        if let Some((gx, gy)) = st.drag {
            drag_to(st, x - gx, y - gy);
            dirty = true;
        } else {
            let hover = hit_at(st, x, y).map(|hit| hit.ctl);
            if hover != st.hover {
                st.hover = hover;
                dirty = true;
            }
        }
    }
    if update.pressed {
        st.pressed = hit_at(st, x, y).filter(|hit| hit.enabled).map(|hit| hit.ctl);
        match st.pressed {
            Some(Ctl::Title) => st.drag = Some((x - st.frame.x, y - st.frame.y)),
            // A click on nothing closes an open list.
            None => st.open_drop = None,
            _ => {}
        }
        dirty = true;
    }
    if update.released {
        if st.drag.take().is_some() {
            logln!("[setup] window moved to {},{}", st.frame.x, st.frame.y);
        } else {
            let under = hit_at(st, x, y).filter(|hit| hit.enabled).map(|hit| hit.ctl);
            if let (Some(down), Some(up)) = (st.pressed, under) {
                if down == up {
                    clicked = Some(up);
                }
            }
        }
        st.pressed = None;
        dirty = true;
    }
    (dirty, clicked)
}

// ── input ────────────────────────────────────────────────────────────────────

/// Keys after the installation (the medium is closed).
fn on_key_late(st: &mut St, key: Key) {
    if key == Key::Enter {
        crate::reboot();
    }
    let _ = st;
}

fn activate_late(_st: &mut St, ctl: Ctl) {
    if matches!(ctl, Ctl::Reboot | Ctl::Next) {
        crate::reboot();
    }
}

fn on_key(st: &mut St, key: Key, payload: &Payload) {
    // A dialog takes every key.
    if let Some(dialog) = st.dialog {
        match key {
            Key::Enter => activate(st, if st.focus == Some(Ctl::No) { Ctl::No } else { Ctl::Yes }, payload),
            Key::Escape => activate(st, Ctl::No, payload),
            Key::Tab | Key::Left | Key::Right => {
                if !matches!(dialog, Dialog::Info(_)) {
                    st.focus = Some(if st.focus == Some(Ctl::No) { Ctl::Yes } else { Ctl::No });
                }
            }
            _ => {}
        }
        return;
    }
    // An open drop-down list.
    if let Some(which) = st.open_drop {
        let (count, value) = drop_state(st, which);
        match key {
            Key::Up => set_drop(st, which, value.saturating_sub(1)),
            Key::Down => set_drop(st, which, (value + 1).min(count - 1)),
            Key::Enter | Key::Escape | Key::Tab => st.open_drop = None,
            _ => {}
        }
        return;
    }

    match key {
        Key::Tab => {
            move_focus(st);
            return;
        }
        Key::Escape => {
            if let Some(back) = st.page.back() {
                go(st, back);
            }
            return;
        }
        _ => {}
    }

    match st.page {
        Page::Language => match key {
            Key::Up | Key::Down => {
                let which = match st.focus {
                    Some(Ctl::Drop(i)) => i,
                    _ => 0,
                };
                let (count, value) = drop_state(st, which);
                let next = if key == Key::Up { value.saturating_sub(1) } else { (value + 1).min(count - 1) };
                set_drop(st, which, next);
            }
            // Space opens the focused list; Enter on a closed list is the
            // page's default button, as in a Windows dialog.
            Key::Char(' ') => {
                if let Some(Ctl::Drop(which)) = st.focus {
                    activate(st, Ctl::Drop(which), payload);
                }
            }
            Key::Enter => {
                if matches!(st.focus, Some(Ctl::Drop(_))) {
                    st.focus = None;
                }
                enter(st, Ctl::Next, payload);
            }
            _ => {}
        },
        Page::Start => {
            if key == Key::Enter {
                enter(st, Ctl::Install, payload);
            }
        }
        Page::Key => match key {
            Key::Char(ch) if st.focus.is_none() || st.focus == Some(Ctl::KeyField) => {
                if (ch.is_ascii_alphanumeric() || ch == '-') && st.key.len() < KEY_MAX {
                    st.key.push(ch.to_ascii_uppercase());
                    st.key_error = false;
                }
            }
            Key::Backspace => {
                st.key.pop();
                st.key_error = false;
            }
            // Enter with an empty field is "I don't have a key".
            Key::Enter => enter(st, if st.key.is_empty() { Ctl::NoKey } else { Ctl::Next }, payload),
            _ => {}
        },
        Page::Edition => {
            if key == Key::Enter {
                enter(st, Ctl::Next, payload);
            }
        }
        Page::License => match key {
            Key::Char(' ') => {
                if st.focus.is_none() || st.focus == Some(Ctl::Accept) {
                    activate(st, Ctl::Accept, payload);
                } else if let Some(ctl) = st.focus {
                    activate(st, ctl, payload);
                }
            }
            Key::Up => st.license_skip = st.license_skip.saturating_sub(1),
            Key::Down => st.license_skip = (st.license_skip + 1).min(st.license_lines.saturating_sub(1)),
            Key::Enter => enter(st, Ctl::Next, payload),
            _ => {}
        },
        Page::Kind => match key {
            Key::Up => st.focus = Some(Ctl::Kind(0)),
            Key::Down => st.focus = Some(Ctl::Kind(1)),
            Key::Enter => enter(st, Ctl::Kind(1), payload),
            _ => {}
        },
        Page::Disk => match key {
            Key::Up => select_row(st, st.row.saturating_sub(1)),
            Key::Down => select_row(st, (st.row + 1).min(st.rows.len().saturating_sub(1))),
            Key::Enter => enter(st, Ctl::Next, payload),
            // Letters for the table's commands (no text field on this page):
            // R refresh, D delete, F format, N new, E extend.
            Key::Char(ch) => {
                let op = match ch.to_ascii_lowercase() {
                    'r' => Some(0),
                    'd' => Some(1),
                    'f' => Some(2),
                    'n' => Some(3),
                    'e' => Some(4),
                    _ => None,
                };
                if let Some(op) = op {
                    if op_enabled(st, op) {
                        activate(st, Ctl::Op(op), payload);
                    }
                }
            }
            _ => {}
        },
        Page::Components => match key {
            Key::Up => st.comp_focus = st.comp_focus.saturating_sub(1),
            Key::Down => st.comp_focus = (st.comp_focus + 1).min(CATALOG.len() - 1),
            Key::Left if st.comp_focus >= COLUMN => st.comp_focus -= COLUMN,
            Key::Right if st.comp_focus + COLUMN < CATALOG.len() => st.comp_focus += COLUMN,
            Key::Char(' ') => match st.focus {
                Some(ctl) if !matches!(ctl, Ctl::Comp(_)) => activate(st, ctl, payload),
                _ => activate(st, Ctl::Comp(st.comp_focus as u8), payload),
            },
            // R recommended, M required only, A all (the test bench's "as
            // before": everything the medium has).
            Key::Char(ch) => match ch.to_ascii_lowercase() {
                'r' => activate(st, Ctl::Preset(0), payload),
                'm' => activate(st, Ctl::Preset(1), payload),
                'a' => activate(st, Ctl::Preset(2), payload),
                _ => {}
            },
            Key::Enter => enter(st, Ctl::Next, payload),
            _ => {}
        },
        Page::Ready => {
            if key == Key::Enter {
                enter(st, Ctl::Install, payload);
            }
        }
        Page::Failed => match key {
            Key::Enter => crate::reboot(),
            _ => {}
        },
        Page::Progress | Page::Done => {}
    }
}

/// Enter: the focused control if there is one, else the page's own.
fn enter(st: &mut St, default: Ctl, payload: &Payload) {
    let ctl = match st.focus {
        Some(ctl) if st.hits.iter().any(|hit| hit.ctl == ctl && hit.enabled) => ctl,
        _ => default,
    };
    if st.hits.iter().any(|hit| hit.ctl == ctl && !hit.enabled) {
        // A disabled main button: say why where the page can.
        if st.page == Page::License {
            st.license_warn = true;
        }
        return;
    }
    activate(st, ctl, payload);
}

/// Tab: the next enabled control of the page.
fn move_focus(st: &mut St) {
    let order: Vec<Ctl> = st
        .hits
        .iter()
        .filter(|hit| hit.enabled && !matches!(hit.ctl, Ctl::Close | Ctl::Title | Ctl::DropItem(..) | Ctl::Row(_)))
        .map(|hit| hit.ctl)
        .collect();
    if order.is_empty() {
        return;
    }
    let at = st.focus.and_then(|focus| order.iter().position(|&ctl| ctl == focus));
    st.focus = match at {
        Some(index) if index + 1 < order.len() => Some(order[index + 1]),
        Some(_) => None,
        None => Some(order[0]),
    };
    if let Some(Ctl::Comp(i)) = st.focus {
        st.comp_focus = i as usize;
    }
}

fn wheel(st: &mut St, clicks: i32) {
    if st.open_drop.is_some() {
        let (count, _) = drop_state(st, st.open_drop.unwrap_or(0));
        let first = st.drop_first as i32 - clicks;
        st.drop_first = first.clamp(0, (count.saturating_sub(DROP_VISIBLE)) as i32) as usize;
        return;
    }
    match st.page {
        Page::License => {
            let skip = st.license_skip as i32 - clicks * 3;
            st.license_skip = skip.clamp(0, st.license_lines.saturating_sub(1) as i32) as usize;
        }
        Page::Disk => {
            let first = st.row_first as i32 - clicks;
            st.row_first = first.clamp(0, st.rows.len().saturating_sub(1) as i32) as usize;
        }
        _ => {}
    }
}

fn go(st: &mut St, page: Page) {
    st.page = page;
    st.focus = None;
    st.hover = None;
    st.open_drop = None;
    st.license_warn = false;
    logln!("[setup] page {}", page.name());
}

const DROP_VISIBLE: usize = 8;

fn drop_items(which: u8) -> Vec<String> {
    match which {
        0 => LANGUAGES.iter().map(|l| String::from(l.endonym())).collect(),
        1 => (crate::ui::TIMEZONE_MIN..=crate::ui::TIMEZONE_MAX).map(crate::ui::timezone_text).collect(),
        _ => crate::ui::KEYBOARDS.iter().map(|(_, label)| String::from(*label)).collect(),
    }
}

/// (number of items, selected) of a drop-down.
fn drop_state(st: &St, which: u8) -> (usize, usize) {
    match which {
        0 => (LANGUAGES.len(), st.lang),
        1 => ((crate::ui::TIMEZONE_MAX - crate::ui::TIMEZONE_MIN + 1) as usize, st.zone),
        _ => (crate::ui::KEYBOARDS.len(), st.keyboard),
    }
}

fn set_drop(st: &mut St, which: u8, value: usize) {
    match which {
        0 => {
            st.lang = value.min(LANGUAGES.len() - 1);
            // The layout follows the language unless chosen by hand.
            st.keyboard = st.lang.min(crate::ui::KEYBOARDS.len() - 1);
        }
        1 => st.zone = value,
        _ => st.keyboard = value,
    }
    // Keep the chosen item in the visible part of an open list.
    if st.drop_first > value {
        st.drop_first = value;
    } else if value >= st.drop_first + DROP_VISIBLE {
        st.drop_first = value + 1 - DROP_VISIBLE;
    }
}

fn select_row(st: &mut St, row: usize) {
    st.row = row;
    if st.row < st.row_first {
        st.row_first = st.row;
    }
}

/// Is a command of the drive table available for the selected row.
fn op_enabled(st: &St, op: u8) -> bool {
    if op == 0 {
        return true;
    }
    let Some(row) = st.rows.get(st.row) else { return false };
    let Some(disk) = st.disks.get(row.disk) else { return false };
    let Some(view) = st.views.get(row.disk) else { return false };
    if disk.is_install_media || disk.read_only {
        return false;
    }
    match (op, row.what) {
        (1, What::Part(_) | What::Planned(_)) => true,
        (1, What::Whole) => matches!(view.table, Table::Mbr | Table::Unreadable) && !view.cleared,
        (2, What::Part(_) | What::Planned(_)) => true,
        (3, What::Free) => !view.created && view.live().next().is_none() && st.plans.get(row.disk).is_some_and(Result::is_ok),
        // "Extend" is not implemented (14.12): it only changed this model and
        // nothing on the disk - greyed, with a note under the buttons.
        _ => false,
    }
}

fn activate(st: &mut St, ctl: Ctl, payload: &Payload) {
    logln!("[setup] press {}", ctl.name());
    if let Some(dialog) = st.dialog {
        st.dialog = None;
        st.focus = None;
        if ctl == Ctl::Yes {
            match dialog {
                Dialog::Quit => crate::reboot(),
                Dialog::Delete(row) => delete_row(st, row),
                Dialog::Format(row) => {
                    if let Some(Row { disk, what: What::Part(index), .. }) = st.rows.get(row).copied() {
                        if let Some(part) = st.views[disk].parts.get_mut(index) {
                            part.format = true;
                        }
                    }
                }
                Dialog::Info(_) => {}
            }
            st.rebuild_rows();
        }
        return;
    }
    match ctl {
        Ctl::Close => st.dialog = Some(Dialog::Quit),
        Ctl::TextMode => st.text_mode = true,
        Ctl::Drop(which) => {
            st.open_drop = if st.open_drop == Some(which) { None } else { Some(which) };
            let (_, value) = drop_state(st, which);
            st.drop_first = value.saturating_sub(DROP_VISIBLE / 2);
            let (count, _) = drop_state(st, which);
            st.drop_first = st.drop_first.min(count.saturating_sub(DROP_VISIBLE));
        }
        Ctl::DropItem(which, index) => {
            set_drop(st, which, index as usize);
            st.open_drop = None;
        }
        Ctl::Back => {
            if let Some(back) = st.page.back() {
                go(st, back);
            }
        }
        Ctl::Install if st.page == Page::Start => go(st, Page::Key),
        Ctl::Install if st.page == Page::Ready => {
            go(st, Page::Progress);
        }
        Ctl::KeyField => st.focus = Some(Ctl::KeyField),
        Ctl::NoKey => {
            st.key.clear();
            st.key_error = false;
            go(st, Page::Edition);
        }
        Ctl::Edition(1) => st.dialog = Some(Dialog::Info(st.w().edition_desc[1])),
        Ctl::Accept => {
            st.accepted = !st.accepted;
            st.license_warn = false;
        }
        Ctl::Kind(0) => {
            let found = st.views.iter().position(View::has_fossai);
            st.dialog = Some(Dialog::Info(if found.is_some() { st.w().type_upgrade_found } else { st.w().type_upgrade_none }));
        }
        Ctl::Kind(_) => go(st, Page::Disk),
        Ctl::Row(row) => select_row(st, row as usize),
        Ctl::Op(op) => disk_op(st, op, payload),
        Ctl::Comp(index) => {
            let index = index as usize;
            st.comp_focus = index;
            if !CATALOG[index].required && st.available.get(index).copied().unwrap_or(false) {
                let mut choice = st.choice.clone();
                choice[index] = !choice[index];
                // TMNF stands on Proton: checking it checks Proton too.
                if choice[index] {
                    for need in CATALOG[index].needs {
                        if let Some(i) = components::index_of(need) {
                            choice[i] = true;
                        }
                    }
                } else {
                    // Unchecking Proton unchecks what needs it.
                    for (i, c) in CATALOG.iter().enumerate() {
                        if c.needs.contains(&CATALOG[index].id) {
                            choice[i] = false;
                        }
                    }
                }
                st.set_choice(choice, payload);
            }
        }
        Ctl::Preset(preset) => {
            let choice = match preset {
                0 => components::recommended(),
                1 => components::minimal(),
                _ => components::all(payload),
            };
            st.set_choice(choice, payload);
            logln!("[setup] components: {}", chosen_ids(st));
        }
        Ctl::Reboot => crate::reboot(),
        Ctl::Next => next(st),
        _ => {}
    }
}

/// `obsos,sshd,pdfcraft (3 chosen)` - for the log and the test bench.
fn chosen_ids(st: &St) -> String {
    let ids: Vec<&str> = CATALOG.iter().zip(&st.choice).filter(|(_, on)| **on).map(|(c, _)| c.id).collect();
    format!("{} ({} chosen)", ids.join(","), ids.len())
}

fn next(st: &mut St) {
    match st.page {
        Page::Language => go(st, Page::Start),
        Page::Start => go(st, Page::Key),
        Page::Key => {
            if st.key.is_empty() {
                go(st, Page::Edition);
            } else {
                // No keys are issued yet; Standard needs none.
                st.key_error = true;
                logln!("[setup] product key refused");
            }
        }
        Page::Edition => go(st, Page::License),
        Page::License => {
            if st.accepted {
                logln!("[setup] license accepted");
                go(st, Page::Kind);
            } else {
                st.license_warn = true;
            }
        }
        Page::Kind => go(st, Page::Disk),
        Page::Disk => {
            let Some(disk) = st.disk_index() else { return };
            if st.disk_ok(disk) {
                // Next on unallocated space lays FossAi out there, as Windows
                // does without "New".
                st.views[disk].created = true;
                st.rebuild_rows();
                logln!("[setup] target disk {} {}", st.disks[disk].bus, st.disks[disk].size_text());
                go(st, Page::Components);
            }
        }
        Page::Components => {
            if st.disk_index().is_some_and(|disk| st.plans.get(disk).is_some_and(Result::is_ok)) {
                logln!("[setup] components: {}", chosen_ids(st));
                // 21.12: the chosen ones the medium lacks come from the network.
                let online: Vec<&str> = CATALOG
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| st.choice.get(*i).copied().unwrap_or(false) && st.downloads.get(*i).copied().unwrap_or(0) > 0)
                    .map(|(_, c)| c.id)
                    .collect();
                if !online.is_empty() {
                    logln!("[setup] from the internet after the installation: {}", online.join(","));
                }
                go(st, Page::Ready);
            }
        }
        Page::Ready => go(st, Page::Progress),
        _ => {}
    }
}

fn disk_op(st: &mut St, op: u8, payload: &Payload) {
    let w = st.w();
    match op {
        0 => {
            // Refresh: the drives again (a stick plugged in meanwhile), and
            // every pending change forgotten.
            st.disks = disks::enumerate();
            st.views = st.disks.iter().map(View::read).collect();
            st.replan(payload);
            st.row = st.rows.iter().position(|row| st.disk_ok(row.disk)).unwrap_or(0);
            st.row_first = 0;
        }
        1 => {
            let Some(row) = st.rows.get(st.row).copied() else { return };
            match row.what {
                // Undo "New": the planned layout goes, the disk is empty again.
                What::Planned(_) => {
                    st.views[row.disk].created = false;
                    st.rebuild_rows();
                }
                _ => st.dialog = Some(Dialog::Delete(st.row)),
            }
        }
        2 => {
            let Some(row) = st.rows.get(st.row).copied() else { return };
            st.dialog = Some(match row.what {
                What::Planned(_) => Dialog::Info(w.d_format_planned),
                _ => Dialog::Format(st.row),
            });
        }
        3 => {
            let Some(row) = st.rows.get(st.row).copied() else { return };
            st.views[row.disk].created = true;
            st.rebuild_rows();
            st.dialog = Some(Dialog::Info(w.d_create));
        }
        // "Extend" is greyed (`op_enabled`): FossAi takes the whole disk.
        4 => st.dialog = Some(Dialog::Info(w.d_extend)),
        _ => {}
    }
}

fn delete_row(st: &mut St, row: usize) {
    let Some(row) = st.rows.get(row).copied() else { return };
    let view = &mut st.views[row.disk];
    match row.what {
        What::Part(index) => {
            if let Some(part) = view.parts.get_mut(index) {
                part.deleted = true;
            }
        }
        What::Whole => view.cleared = true,
        _ => {}
    }
    st.rebuild_rows();
}

// ── installation ─────────────────────────────────────────────────────────────

/// Copy the system with the progress page; `true` on success.
fn perform(display: &mut Display, st: &mut St, payload: &mut Payload, pointers: &mut Pointers) -> bool {
    let Some(disk) = st.disk_index() else {
        st.failure = Some(Failure::Install(install::Error::Disk));
        return false;
    };
    let target = st.disks[disk].clone();
    let plan = match st.plans.get(disk) {
        Some(Ok(plan)) => *plan,
        Some(Err(err)) => {
            st.failure = Some(Failure::Install(*err));
            return false;
        }
        None => {
            st.failure = Some(Failure::Install(install::Error::TooSmall));
            return false;
        }
    };
    let keep = components::keep_flags(payload, &st.choice);
    let install_cfg = components::install_cfg("standard", &st.choice, payload);
    // In the log too: the installed system's first start covers the desktop
    // with its setup, and the test bench reads the choice here.
    for line in install_cfg.lines().filter(|line| !line.starts_with('#')) {
        logln!("[setup] install.cfg: {line}");
    }
    let mut extra: Vec<(&str, String)> = vec![("etc/install.cfg", install_cfg)];
    // 21.12: what the installed system downloads after the first-run setup.
    if let Some(cfg) = components::components_cfg(payload, &st.choice) {
        logln!("[setup] components.cfg: {}", cfg.lines().find(|line| line.starts_with("want=")).unwrap_or(""));
        extra.push(("etc/components.cfg", cfg));
    }
    let sshd = components::index_of("sshd").is_some_and(|i| st.choice.get(i).copied().unwrap_or(false));
    if !sshd {
        // `/bin/sshd` reads it first and ends with 0 (29.11): the service list
        // itself stays the reference one, updates keep changing it.
        extra.push((
            "etc/sshd.cfg",
            String::from("# Written by the installer: SSH was not chosen.\n# enabled=1 (or deleting this file) turns the SSH server on.\nenabled=0\n"),
        ));
    }
    logln!("[setup] installing edition=standard components={}", chosen_ids(st));
    // The total the bar counts: every payload item that will be written.
    let total: u64 = payload.items.iter().zip(&keep).filter(|(_, k)| **k).map(|(item, _)| item.size).sum::<u64>().max(1);

    let zone = crate::ui::timezone_text(crate::ui::TIMEZONE_MIN + st.zone as i32);
    let settings = install::Settings {
        language: st.language(),
        keyboard: crate::ui::KEYBOARDS[st.keyboard.min(crate::ui::KEYBOARDS.len() - 1)].0,
        timezone: &zone,
        entropy: crate::entropy(&target),
        unix_time: install::unix_now(),
        state_ext2: payload.has(uefi::cstr16!("\\FREEOS\\STATEEXT.CFG")),
        keep: &keep,
        extra_state: &extra,
    };
    st.progress_permille = 0;
    st.dialog = None;
    st.slide = 0;
    st.fade = FADE_FRAMES;
    st.slide_since = now_seconds();
    st.progress_logged = false;
    activity::set(Phase::Disk, "");
    render(display, st);
    let mut bytes = 0u64;
    let result = {
        // The progress callback, the heartbeat hook of the disk layer and
        // this function share the screen, the state and the mouse.
        let live = RefCell::new(Live { display: &mut *display, st: &mut *st, pointers: &mut *pointers });
        let hook = || {
            if let Ok(mut live) = live.try_borrow_mut() {
                pump(&mut live, true);
            }
        };
        activity::run_with(&hook, || {
            install::run(&target, &plan, payload, &settings, |_done, _step, copied| {
                if copied != u64::MAX {
                    bytes = copied;
                }
                if let Ok(mut live) = live.try_borrow_mut() {
                    live.st.progress_permille = (bytes.min(total) * 1000 / total) as u32;
                    pump(&mut live, false);
                }
            })
        })
    };
    match result {
        Ok(()) => {
            st.progress_permille = 1000;
            logln!("[setup] installation done");
            true
        }
        Err(err) => {
            logln!("[install] failed");
            st.failure = Some(Failure::Install(err));
            false
        }
    }
}

/// What the installation function shares with its callbacks.
struct Live<'a> {
    display: &'a mut Display,
    st: &'a mut St,
    pointers: &'a mut Pointers,
}

/// Seconds of the day by the firmware clock (the slides count real time).
fn now_seconds() -> u32 {
    uefi::runtime::get_time().map_or(0, |time| u32::from(time.hour()) * 3600 + u32::from(time.minute()) * 60 + u32::from(time.second()))
}

/// Seconds since `since` (a value of [`now_seconds`]), across midnight.
fn seconds_since(since: u32) -> u32 {
    (now_seconds() + 86_400 - since) % 86_400
}

/// Show slide `index` (a new fade-in, the 18 seconds start over).
fn slide_set(st: &mut St, index: usize, manual: bool) {
    let count = st.slides.len();
    if count == 0 {
        return;
    }
    st.slide = index % count;
    st.fade = 0;
    st.slide_since = now_seconds();
    let (title, _) = st.slides[st.slide].texts(st.russian());
    logln!("[setup] slide {}/{} {}{}", st.slide + 1, count, title, if manual { " (by hand)" } else { "" });
}

fn slide_step(st: &mut St, by: i32, manual: bool) {
    let count = st.slides.len() as i32;
    if count > 1 {
        slide_set(st, ((st.slide as i32 + by).rem_euclid(count)) as usize, manual);
    }
}

/// The status line: what is being done now, in the setup's language.
fn status_label(phase: Phase, russian: bool) -> &'static str {
    match (phase, russian) {
        (Phase::Disk, true) => "Подготовка диска…",
        (Phase::Disk, false) => "Preparing the disk…",
        (Phase::Copy, true) => "Копирование файлов…",
        (Phase::Copy, false) => "Copying files…",
        (Phase::Bootloader, true) => "Запись загрузчика…",
        (Phase::Bootloader, false) => "Writing the boot loader…",
        (Phase::Config, true) => "Настройка системы…",
        (Phase::Config, false) => "Setting up the system…",
        (Phase::Finish, true) => "Завершение записи на диск…",
        (Phase::Finish, false) => "Finishing the write to the disk…",
    }
}

/// One turn of the installation window: the mouse and the keys (dragging the
/// window, the slide arrows), the heartbeat (`tick`: the animation, the
/// slide timer) and the redraw. Called by the disk layer's hook on every
/// timer tick and by the progress callback when a step or a percent changed.
fn pump(live: &mut Live, tick: bool) {
    let Live { display, st, pointers } = live;
    let update = pointers.poll();
    let (mut full, clicked) = handle_pointer(st, update, pointers.x, pointers.y);
    match clicked {
        Some(Ctl::SlideNext) => slide_step(st, 1, true),
        Some(Ctl::SlidePrev) => slide_step(st, -1, true),
        Some(Ctl::Dot(index)) => slide_set(st, usize::from(index), true),
        _ => {}
    }
    if clicked.is_some() {
        full = true;
    }
    while let Some(key) = keys::poll() {
        match key {
            Key::Right | Key::Down => slide_step(st, 1, true),
            Key::Left | Key::Up => slide_step(st, -1, true),
            Key::Move(dx, dy) => {
                let (x, y) = (st.frame.x + dx * MOVE_STEP, st.frame.y + dy * MOVE_STEP);
                drag_to(st, x, y);
                logln!("[setup] window moved to {},{}", st.base.0 + st.win_off.0, st.base.1 + st.win_off.1);
            }
            Key::Center => {
                st.win_off = (0, 0);
                logln!("[setup] window centred");
            }
            _ => continue,
        }
        full = true;
    }
    if tick {
        st.ticks = st.ticks.wrapping_add(1);
        if st.fade < FADE_FRAMES {
            st.fade += 1;
            full = true;
        }
        if st.slides.len() > 1 && seconds_since(st.slide_since) >= slides::SECONDS {
            slide_step(st, 1, false);
            full = true;
        }
    }
    let (phase, detail) = activity::current();
    let line = format!("{} {detail}", status_label(phase, st.russian()));
    if line != st.status_logged {
        logln!("[setup] status {line}");
        st.status_logged = line;
    }
    if full {
        render(display, st);
    } else {
        render_strip(display, st);
    }
    if st.has_mouse {
        display.set_cursor(Some((pointers.x, pointers.y)));
    }
}

// ── drawing ──────────────────────────────────────────────────────────────────

/// Components per column on the components page.
const COLUMN: usize = 7;

fn render(display: &mut Display, st: &mut St) {
    let (sw, sh) = display.size();
    let w = st.w();
    let mut ui = Ui::new(display.surface(), st.hover, st.focus, st.pressed);
    ui.backdrop();

    let ww = ui.uu(1000).min(sw.saturating_sub(32));
    let wh = ui.uu(680).min(sh.saturating_sub(24));
    // Centred plus the offset of the drag, with the title bar kept on screen.
    st.base = ((sw as i32 - ww as i32) / 2, (sh as i32 - wh as i32) / 2);
    let fx = (st.base.0 + st.win_off.0).clamp(-(ww as i32 - 160), sw as i32 - 160);
    let fy = (st.base.1 + st.win_off.1).clamp(0, (sh as i32 - 48).max(0));
    st.win_off = (fx - st.base.0, fy - st.base.1);
    let frame = Rect::new(fx, fy, ww, wh);
    st.frame = frame;
    // No close button while the system is being written (nothing to abort
    // half-way) or the restart counts down.
    let closable = !matches!(st.page, Page::Progress | Page::Done);
    let client = ui.window_ex(frame, w.title, closable, true);

    match st.page {
        Page::Language => page_language(&mut ui, st, w, client),
        Page::Start => page_start(&mut ui, st, w, client),
        Page::Key => page_key(&mut ui, st, w, client),
        Page::Edition => page_edition(&mut ui, st, w, client),
        Page::License => page_license(&mut ui, st, w, client),
        Page::Kind => page_kind(&mut ui, st, w, client),
        Page::Disk => page_disk(&mut ui, st, w, client),
        Page::Components => page_components(&mut ui, st, w, client),
        Page::Ready => page_ready(&mut ui, st, w, client),
        Page::Progress => {
            page_progress(&mut ui, st, w, client);
            if !st.progress_logged {
                st.progress_logged = true;
                let has = |want: Ctl| ui.hits.iter().any(|hit| hit.ctl == want);
                logln!(
                    "[setup] progress window: title bar draggable={}, close button={}, slides={}, arrows={}",
                    has(Ctl::Title),
                    if has(Ctl::Close) { "present" } else { "absent" },
                    st.slides.len(),
                    has(Ctl::SlideNext)
                );
            }
        }
        Page::Done => page_done(&mut ui, st, w, client),
        Page::Failed => page_failed(&mut ui, st, w, client),
    }

    // Below the window: how to work without a mouse / the text mode.
    if !st.has_mouse && closable {
        let face_h = i32::from(ui.face(Role::Caption).line);
        let y = frame.bottom() + ui.u(6);
        if y + face_h < sh as i32 {
            ui.text(Role::Caption, frame.x, y, w.no_mouse, P.ink3);
        }
    }

    // Open drop-down list on top of everything.
    if let (Some(which), Page::Language) = (st.open_drop, st.page) {
        if let Some(under) = ui.hits.iter().find(|hit| hit.ctl == Ctl::Drop(which)).map(|hit| hit.rect) {
            let items = drop_items(which);
            let (_, value) = drop_state(st, which);
            ui.drop_list(under, which, &items, value, st.drop_first, DROP_VISIBLE);
        }
    }

    let modal_from = ui.hits.len();
    if let Some(dialog) = st.dialog {
        draw_dialog(&mut ui, w, dialog, sw, sh, st.russian());
    }

    let hits = core::mem::take(&mut ui.hits);
    drop(ui);
    st.hits = hits;
    st.modal_from = modal_from;
    display.present();
    log_spots(st);
}

/// Print the controls once per change of what is on the screen.
fn log_spots(st: &mut St) {
    let signature = format!(
        "{} {:?} {:?} {} {} {} {}",
        st.page.name(),
        st.dialog,
        st.open_drop,
        st.hits.len(),
        st.rows.len(),
        st.lang,
        st.drop_first
    );
    if signature == st.logged || st.page == Page::Progress {
        return;
    }
    st.logged = signature;
    let mut line = String::new();
    for hit in &st.hits {
        let r = hit.rect;
        line.clear();
        line.push_str(&format!("[setup] spot {} at {},{} {}x{}", hit.ctl.name(), r.x, r.y, r.w, r.h));
        if !hit.enabled {
            line.push_str(" disabled");
        }
        logln!("{line}");
    }
    logln!("[setup] shown {}", st.page.name());
}

/// Padding of the client area.
fn pad(ui: &Ui) -> i32 {
    ui.u(32)
}

/// The page heading; returns the y below it.
fn heading(ui: &mut Ui, client: Rect, text: &str) -> i32 {
    let x = client.x + pad(ui);
    let y = client.y + ui.u(22);
    let face = ui.face(Role::Heading);
    let line = i32::from(face.line);
    ui.wrap(Role::Heading, x, y, client.w - 2 * pad(ui) as u32, text, P.ink);
    y + line + ui.u(14)
}

/// The bottom bar: Back and the main button on the right. Returns its top.
fn footer(ui: &mut Ui, client: Rect, w: &Wiz, back: bool, next_label: &str, next_ctl: Ctl, next_enabled: bool) -> i32 {
    let bar_h = ui.u(64);
    let top = client.bottom() - bar_h;
    mini_ui::draw::blend_rect(ui.s, Rect::new(client.x + 1, top, client.w - 2, 1), P.line2.color, P.line2.alpha);
    let bh = ui.uu(34);
    let bw = ui.uu(120);
    let y = top + (bar_h - bh as i32) / 2;
    let right = client.right() - pad(ui);
    // The main button grows with its label ("Restart now").
    let nw = bw.max(ui.face(Role::Label).width(next_label) + ui.uu(36));
    let next = Rect::new(right - nw as i32, y, nw, bh);
    ui.button(next, next_label, next_ctl, Btn::Primary, next_enabled);
    if back {
        let r = Rect::new(next.x - ui.u(10) - bw as i32, y, bw, bh);
        ui.button(r, w.back, Ctl::Back, Btn::Normal, true);
    }
    top
}

/// The small text-mode link in the bottom left of the footer.
fn text_mode_link(ui: &mut Ui, client: Rect, w: &Wiz) {
    let bar_h = ui.u(64);
    let top = client.bottom() - bar_h;
    let face = ui.face(Role::Body);
    let width = face.width(w.text_mode) + ui.uu(4);
    let r = Rect::new(client.x + pad(ui), top + (bar_h - ui.u(30)) / 2, width, ui.uu(30));
    ui.button(r, w.text_mode, Ctl::TextMode, Btn::Link, true);
}

fn logo(ui: &mut Ui, x: i32, y: i32, size: u32) {
    let tile = Rect::new(x, y, size, size);
    mini_ui::draw::horizontal_gradient(ui.s, tile, size / 4, P.acc2, P.acc, 255);
    let face = mini_ui::typeface::display_face(size * 2 / 3);
    mini_ui::typeface::draw_centered(ui.s, face, tile, "F", Color::rgb(0xFF, 0xFF, 0xFF), 255);
}

fn page_language(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let x = client.x + pad(ui);
    logo(ui, x, client.y + ui.u(26), ui.uu(44));
    let face = mini_ui::typeface::face(Role::Heading, mini_ui::typeface::Tier::Large);
    let ty = client.y + ui.u(26) + (ui.u(44) - i32::from(face.line)) / 2;
    mini_ui::typeface::draw(ui.s, face, x + ui.u(58), ty, "FossAi", P.ink, 255);
    let mut y = client.y + ui.u(96);
    ui.text(Role::Heading, x, y, w.lang_heading, P.ink);
    y += i32::from(ui.face(Role::Heading).line) + ui.u(6);
    ui.text(Role::Body, x, y, w.lang_hint, P.ink3);
    y += ui.u(44);

    let label_w = ui.uu(260);
    let drop_w = ui.uu(360).min(client.w.saturating_sub(label_w + 2 * pad(ui) as u32));
    let labels = [w.lang_label, w.zone_label, w.keyboard_label];
    for (i, label) in labels.iter().enumerate() {
        let row_h = ui.uu(34);
        let face = ui.face(Role::Body);
        let ty = y + (row_h as i32 - i32::from(face.line)) / 2;
        ui.text(Role::Body, x, ty, label, P.ink2);
        let items = drop_items(i as u8);
        let (_, value) = drop_state(st, i as u8);
        let r = Rect::new(x + label_w as i32, y, drop_w, row_h);
        ui.dropdown(r, items.get(value).map_or("", String::as_str), Ctl::Drop(i as u8));
        y += row_h as i32 + ui.u(16);
    }
    footer(ui, client, w, false, w.next, Ctl::Next, true);
    text_mode_link(ui, client, w);
}

fn page_start(ui: &mut Ui, _st: &St, w: &Wiz, client: Rect) {
    let cx = client.x + client.w as i32 / 2;
    let size = ui.uu(96);
    let mut y = client.y + client.h as i32 / 2 - ui.u(170);
    logo(ui, cx - size as i32 / 2, y, size);
    y += size as i32 + ui.u(20);
    let face = mini_ui::typeface::face(Role::Heading, mini_ui::typeface::Tier::Large);
    let title = "FossAi";
    let tw = face.width(title) as i32;
    mini_ui::typeface::draw(ui.s, face, cx - tw / 2, y, title, P.ink, 255);
    y += i32::from(face.line) + ui.u(6);
    let tag = ui.face(Role::Body).width(w.start_tagline) as i32;
    ui.text(Role::Body, cx - tag / 2, y, w.start_tagline, P.ink3);
    y += ui.u(48);
    let bw = ui.uu(220);
    let bh = ui.uu(46);
    ui.button(Rect::new(cx - bw as i32 / 2, y, bw, bh), w.start_install, Ctl::Install, Btn::Primary, true);
    let note = ui.face(Role::Caption).width(w.start_note) as i32;
    ui.text(Role::Caption, cx - note / 2, client.bottom() - ui.u(80), w.start_note, P.ink4);
    let bar_h = ui.u(64);
    mini_ui::draw::blend_rect(ui.s, Rect::new(client.x + 1, client.bottom() - bar_h, client.w - 2, 1), P.line2.color, P.line2.alpha);
    text_mode_link(ui, client, w);
}

fn page_key(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let mut y = heading(ui, client, w.key_heading);
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    y += ui.wrap(Role::Body, x, y, width, w.key_body, P.ink2) + ui.u(22);
    ui.text(Role::Label, x, y, w.key_label, P.ink2);
    y += i32::from(ui.face(Role::Label).line) + ui.u(6);
    let field = Rect::new(x, y, ui.uu(420).min(width), ui.uu(34));
    ui.field(field, &st.key, false, Ctl::KeyField, "XXXXX-XXXXX-XXXXX-XXXXX-XXXXX");
    y += field.h as i32 + ui.u(12);
    if st.key_error {
        ui.note(Rect::new(x, y, width, ui.uu(34)), w.key_bad, true);
    } else {
        ui.text(Role::Caption, x, y, w.key_privacy, P.ink4);
    }
    let top = footer(ui, client, w, true, w.next, Ctl::Next, !st.key.is_empty());
    // "I don't have a product key" sits bottom left, as in Windows Setup.
    let face = ui.face(Role::Body);
    let lw = face.width(w.key_none) + ui.uu(4);
    let r = Rect::new(x, top + (ui.u(64) - ui.u(30)) / 2, lw, ui.uu(30));
    ui.button(r, w.key_none, Ctl::NoKey, Btn::Link, true);
}

fn page_edition(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let mut y = heading(ui, client, w.edition_heading);
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    let cols = [x + ui.u(12), x + ui.u(400), x + ui.u(560)];
    ui.round(Rect::new(x, y, width, ui.uu(30)), ui.uu(4), P.panel.color, 255);
    let fh = i32::from(ui.face(Role::Label).line);
    for (i, col) in cols.iter().enumerate() {
        ui.text(Role::Label, *col, y + (ui.u(30) - fh) / 2, w.edition_cols[i], P.ink3);
    }
    y += ui.u(34);
    let arch = if cfg!(target_arch = "aarch64") { "ARM64" } else { "x64" };
    for i in 0..2u8 {
        let r = Rect::new(x, y, width, ui.uu(36));
        let enabled = i == 0;
        ui.hit(r, Ctl::Edition(i), true);
        if enabled {
            ui.round(r, ui.uu(4), P.sel1.color, P.sel1.alpha);
            ui.stroke(r, ui.uu(4), P.accline.color, P.accline.alpha);
        } else if st.hover == Some(Ctl::Edition(i)) {
            ui.round(r, ui.uu(4), P.hover2.color, P.hover2.alpha);
        }
        let ink = if enabled { P.ink } else { P.ink5 };
        let ty = r.y + (r.h as i32 - i32::from(ui.face(Role::Body).line)) / 2;
        let nw = ui.text(Role::Body, cols[0], ty, w.edition_names[i as usize], ink) as i32;
        if !enabled {
            // A "coming soon" pill.
            let pw = ui.face(Role::Caption).width(w.edition_soon) + ui.uu(16);
            let pill = Rect::new(cols[0] + nw + ui.u(10), r.y + (r.h as i32 - ui.u(20)) / 2, pw, ui.uu(20));
            ui.round(pill, pill.h / 2, P.warnbg.color, P.warnbg.alpha.max(70));
            ui.text_centered(Role::Caption, pill, w.edition_soon, P.warn);
        }
        ui.text(Role::Body, cols[1], ty, arch, ink);
        ui.text(Role::Body, cols[2], ty, env!("CARGO_PKG_VERSION"), ink);
        y += r.h as i32 + ui.u(4);
    }
    y += ui.u(16);
    ui.wrap(Role::Body, x, y, width, w.edition_desc[0], P.ink2);
    footer(ui, client, w, true, w.next, Ctl::Next, true);
}

fn page_license(ui: &mut Ui, st: &mut St, w: &Wiz, client: Rect) {
    let y = heading(ui, client, w.license_heading);
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    let bar_h = ui.u(64);
    let box_h = (client.bottom() - bar_h - ui.u(70) - y).max(ui.u(80)) as u32;
    let area = Rect::new(x, y, width, box_h);
    ui.round(area, ui.uu(6), P.sunk.color, 255);
    ui.stroke(area, ui.uu(6), P.line3.color, P.line3.alpha.max(40));
    let inner = Rect::new(area.x + ui.u(16), area.y + ui.u(12), area.w - ui.uu(36), area.h - ui.uu(24));
    let lines = ui.wrap_window(Role::Body, inner, w.license_text, st.license_skip, P.ink2);
    st.license_lines = lines;
    let fits = (inner.h as usize) / usize::from(ui.face(Role::Body).line).max(1);
    if lines > fits {
        let track = area.h - ui.uu(16);
        let thumb = (track as usize * fits / lines).max(ui.uu(20) as usize) as u32;
        let top = (track - thumb) as usize * st.license_skip.min(lines - fits) / (lines - fits).max(1);
        ui.round(Rect::new(area.right() - ui.u(10), area.y + ui.u(8) + top as i32, ui.uu(4), thumb), 2, P.ink4, 160);
    }
    let cy = area.bottom() + ui.u(14);
    ui.checkbox(Rect::new(x, cy, width / 2, ui.uu(30)), w.license_accept, st.accepted, true, Ctl::Accept);
    if st.license_warn {
        ui.text(Role::Body, x + width as i32 / 2, cy + ui.u(5), w.license_must, P.warn);
    }
    footer(ui, client, w, true, w.next, Ctl::Next, st.accepted);
}

fn page_kind(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let mut y = heading(ui, client, w.type_heading) + ui.u(8);
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    let found = st.views.iter().any(View::has_fossai);
    let cards = [(w.type_upgrade, w.type_upgrade_body), (w.type_custom, w.type_custom_body)];
    for (i, (title, body)) in cards.iter().enumerate() {
        let ctl = Ctl::Kind(i as u8);
        let face = ui.face(Role::Body);
        let body_lines = crate::gui::wrap_lines(face, width - ui.uu(40), body).len() as i32;
        let h = (ui.u(18) + i32::from(ui.face(Role::Strong).line) + ui.u(6) + body_lines * i32::from(face.line) + ui.u(16)) as u32;
        let r = Rect::new(x, y, width, h);
        ui.hit(r, ctl, true);
        let hover = st.hover == Some(ctl) || st.focus == Some(ctl);
        let fill = if hover { P.hover2 } else { P.card };
        ui.round(r, ui.uu(8), fill.color, fill.alpha.max(14));
        ui.stroke(r, ui.uu(8), if hover { P.accline.color } else { P.line3.color }, 120);
        let dim = i == 0 && !found;
        let ty = r.y + ui.u(16);
        ui.text(Role::Strong, r.x + ui.u(20), ty, title, if dim { P.ink4 } else { P.ink });
        ui.wrap(Role::Body, r.x + ui.u(20), ty + i32::from(ui.face(Role::Strong).line) + ui.u(6), width - ui.uu(40), body, P.ink3);
        y += h as i32 + ui.u(16);
    }
    footer(ui, client, w, true, w.next, Ctl::Next, true);
}

fn kind_text(w: &Wiz, kind: Kind) -> &'static str {
    let i = match kind {
        Kind::Esp => 0,
        Kind::Msr => 1,
        Kind::Basic => 2,
        Kind::Recovery => 3,
        Kind::FossRoot => 4,
        Kind::FossRootB => 5,
        Kind::FossState => 6,
        Kind::FossData => 7,
        Kind::Linux => 8,
        Kind::Other => 9,
    };
    w.kinds[i]
}

fn page_disk(ui: &mut Ui, st: &mut St, w: &Wiz, client: Rect) {
    let mut y = heading(ui, client, w.disk_heading);
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    let ru = st.russian();
    let cols = [x + ui.u(44), x + width as i32 * 58 / 100, x + width as i32 * 74 / 100, x + width as i32 * 78 / 100];
    // Header.
    let hh = ui.uu(30);
    ui.round(Rect::new(x, y, width, hh), ui.uu(4), P.panel.color, 255);
    let fh = i32::from(ui.face(Role::Label).line);
    let hy = y + (hh as i32 - fh) / 2;
    ui.text(Role::Label, cols[0], hy, w.disk_cols[0], P.ink3);
    ui.text_right(Role::Label, cols[1], hy, w.disk_cols[1], P.ink3);
    ui.text_right(Role::Label, cols[2], hy, w.disk_cols[2], P.ink3);
    ui.text(Role::Label, cols[3], hy, w.disk_cols[3], P.ink3);
    y += hh as i32 + ui.u(2);

    let row_h = ui.uu(32);
    let bar_h = ui.u(64);
    // Room below the table: the commands and two notes.
    let below = ui.u(44) + ui.u(110);
    let room = (client.bottom() - bar_h - below - y).max(row_h as i32);
    let visible = (room / row_h as i32).max(1) as usize;
    if st.row >= st.row_first + visible {
        st.row_first = st.row + 1 - visible;
    }
    st.row_first = st.row_first.min(st.rows.len().saturating_sub(visible));
    if st.rows.is_empty() {
        ui.text(Role::Body, cols[0], y + ui.u(8), w.disk_none, P.ink3);
    }
    let body_line = i32::from(ui.face(Role::Body).line);
    for (index, row) in st.rows.iter().enumerate().skip(st.row_first).take(visible) {
        let r = Rect::new(x, y, width, row_h);
        let ctl = Ctl::Row(index as u16);
        ui.hit(r, ctl, true);
        if index == st.row {
            ui.round(r, ui.uu(4), P.sel1.color, P.sel1.alpha);
            ui.stroke(r, ui.uu(4), P.accline.color, P.accline.alpha);
        } else if st.hover == Some(ctl) {
            ui.round(r, ui.uu(4), P.hover2.color, P.hover2.alpha);
        }
        let disk = &st.disks[row.disk];
        let view = &st.views[row.disk];
        let free = matches!(row.what, What::Free);
        // A drive glyph: a flat box with a light.
        let icon = Rect::new(x + ui.u(12), r.y + (row_h as i32 - ui.u(14)) / 2, ui.uu(22), ui.uu(14));
        if free {
            mini_ui::draw::rounded_stroke(ui.s, icon, ui.uu(3), P.ink4, 200);
        } else {
            ui.round(icon, ui.uu(3), P.ink4, 255);
            ui.fill(Rect::new(icon.right() - ui.u(6), icon.y + icon.h as i32 / 2 - 1, ui.uu(3), 2), P.ok);
        }
        let (name, total, avail, kind) = match row.what {
            What::Part(i) => {
                let part = &view.parts[i];
                let mut name = format!("{} {} {} {}", w.disk_word, row.disk, w.part_word, i + 1);
                if !part.name.is_empty() {
                    name.push_str(": ");
                    name.push_str(&part.name);
                }
                if part.format {
                    name.push_str(w.formatted_mark);
                }
                let avail = if part.format { size_text(row.bytes, ru) } else { String::from("—") };
                (name, size_text(row.bytes, ru), avail, String::from(kind_text(w, part.kind)))
            }
            What::Planned(k) => {
                let name = format!("{} {} {} {}: {}", w.disk_word, row.disk, w.part_word, k + 1, w.planned[k as usize]);
                let kind = [w.kinds[0], w.kinds[4], w.kinds[5], w.kinds[6]][k as usize];
                (name, size_text(row.bytes, ru), size_text(row.bytes, ru), String::from(kind))
            }
            What::Free => (
                format!("{} {}", w.free_space, row.disk),
                size_text(row.bytes, ru),
                size_text(row.bytes, ru),
                String::from(w.kind_free),
            ),
            What::Whole => {
                let kind = if disk.is_install_media {
                    w.kind_media
                } else if view.table == Table::Mbr {
                    w.kind_mbr
                } else {
                    w.kind_unreadable
                };
                (format!("{} {} ({})", w.disk_word, row.disk, disk.bus), size_text(row.bytes, ru), String::from("—"), String::from(kind))
            }
        };
        let ty = r.y + (row_h as i32 - body_line) / 2;
        let ink = if disk.is_install_media || disk.read_only { P.ink4 } else { P.ink };
        ui.text_clipped(Role::Body, cols[0], ty, &name, (cols[1] - cols[0] - ui.u(110)).max(40) as u32, ink);
        ui.text_right(Role::Body, cols[1], ty, &total, ink);
        ui.text_right(Role::Body, cols[2], ty, &avail, ink);
        ui.text_clipped(Role::Body, cols[3], ty, &kind, (x + width as i32 - cols[3]).max(20) as u32, P.ink3);
        y += row_h as i32;
    }
    if st.rows.len() > visible {
        let more = format!("{}–{} / {}", st.row_first + 1, (st.row_first + visible).min(st.rows.len()), st.rows.len());
        ui.text_right(Role::Caption, x + width as i32, y + ui.u(2), &more, P.ink4);
    }

    // Commands, as in Windows Setup: Refresh, Delete, Format, New, Extend.
    let mut oy = client.bottom() - bar_h - below + ui.u(6);
    let mut ox = x;
    for op in 0..5u8 {
        let label = String::from(w.disk_ops[op as usize]);
        let face = ui.face(Role::Label);
        let bw = face.width(&label) + ui.uu(20);
        let r = Rect::new(ox, oy, bw, ui.uu(30));
        let enabled = op_enabled(st, op);
        ui.button(r, &label, Ctl::Op(op), Btn::Ghost, enabled);
        ox += bw as i32 + ui.u(8);
    }
    // Why "Extend" is grey (14.12): said, not hidden.
    let room = (x + width as i32 - ox).max(20) as u32;
    ui.text_clipped(Role::Caption, ox, oy + ui.u(8), w.d_extend, room, P.ink4);
    oy += ui.u(40);

    // What the selected disk means.
    if let Some(index) = st.disk_index() {
        let disk = &st.disks[index];
        let warn: Option<String> = if disk.is_install_media {
            Some(w.w_media.to_string())
        } else if disk.read_only {
            Some(w.w_read_only.to_string())
        } else {
            match st.plans.get(index) {
                Some(Err(install::Error::NoRoom { need, have })) => {
                    let s = st.language().strings();
                    Some(format!("{} {}, {} {}.", s.no_room_need, size_text(*need, ru), s.no_room_have, size_text(*have, ru)))
                }
                Some(Err(_)) | None => Some(w.w_small.to_string()),
                Some(Ok(_)) if st.views[index].occupied() => Some(w.w_occupied.to_string()),
                Some(Ok(_)) => None,
            }
        };
        let note_rect = Rect::new(x, oy, width, ui.uu(34));
        match warn {
            Some(text) => {
                ui.note(note_rect, &text, true);
            }
            None => {
                let h = ui.note(note_rect, w.w_erase, false);
                ui.text(Role::Caption, x, oy + h + ui.u(6), w.disk_pending, P.ink4);
            }
        }
    }
    let ok = st.disk_index().is_some_and(|d| st.disk_ok(d));
    footer(ui, client, w, true, w.next, Ctl::Next, ok);
}

fn page_components(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    let mut y = client.y + ui.u(20);
    ui.text(Role::Heading, x, y, w.comp_heading, P.ink);
    y += i32::from(ui.face(Role::Heading).line) + ui.u(4);
    ui.text_clipped(Role::Body, x, y, w.comp_body, width * 62 / 100, P.ink3);
    // Presets as links on the right of the same line.
    let mut px = x + width as i32;
    for preset in (0..3u8).rev() {
        let label = w.comp_presets[preset as usize];
        let lw = ui.face(Role::Body).width(label) + ui.uu(4);
        px -= lw as i32;
        let r = Rect::new(px, y - ui.u(4), lw, ui.uu(28));
        ui.button(r, label, Ctl::Preset(preset), Btn::Link, true);
        px -= ui.u(18);
    }
    y += i32::from(ui.face(Role::Body).line) + ui.u(12);

    let bar_h = ui.u(64);
    let total_h = ui.u(34);
    let room = client.bottom() - bar_h - total_h - y;
    let col_gap = ui.u(16);
    let col_w = (width as i32 - col_gap) / 2;
    let card_h = (room / COLUMN as i32).min(ui.u(66));
    let ru = st.russian();
    let caption = ui.face(Role::Caption);
    let cap_line = i32::from(caption.line);
    let body_line = i32::from(ui.face(Role::Body).line);
    for (i, c) in CATALOG.iter().enumerate() {
        let col = (i / COLUMN) as i32;
        let r = Rect::new(x + col * (col_w + col_gap), y + (i % COLUMN) as i32 * card_h, col_w as u32, (card_h - ui.u(4)) as u32);
        let have = st.available[i];
        let on = st.choice.get(i).copied().unwrap_or(false);
        let enabled = have && !c.required;
        let ctl = Ctl::Comp(i as u8);
        ui.hit(r, ctl, enabled);
        let focused = st.focus == Some(ctl) || (st.focus.is_none() && st.comp_focus == i && !st.has_mouse);
        let hover = st.hover == Some(ctl) && enabled;
        let fill = if hover { P.hover2 } else { P.card };
        ui.round(r, ui.uu(6), fill.color, fill.alpha.max(14));
        if focused {
            ui.stroke(r, ui.uu(6), P.accline.color, 255);
        }
        let box_size = ui.uu(18);
        let bx = r.x + ui.u(10);
        let by = r.y + ui.u(8);
        ui.check_mark(Rect::new(bx, by, box_size, box_size), on, enabled, hover);
        let tx = bx + box_size as i32 + ui.u(10);
        let (name, desc) = w.components[i];
        let ink = if have { P.ink } else { P.ink5 };
        let nw = ui.text(Role::Body, tx, r.y + ui.u(6), name, ink) as i32;
        let tag = if c.required {
            Some((w.comp_required, P.acc_ink, P.acctint))
        } else if !have {
            Some((w.comp_missing, P.ink4, P.hover2))
        } else if st.downloads[i] > 0 && st.sizes[i] == 0 {
            // 21.12: downloaded after the installation.
            Some((w.comp_online, P.acc_ink, P.acctint))
        } else if c.recommended {
            Some((w.comp_recommended, P.ok_ink, P.okbg))
        } else {
            None
        };
        if let Some((text, ink, bg)) = tag {
            let pw = caption.width(text) + ui.uu(12);
            let pill = Rect::new(tx + nw + ui.u(8), r.y + ui.u(7), pw, (cap_line + ui.u(2)) as u32);
            ui.round(pill, pill.h / 2, bg.color, bg.alpha.max(120));
            ui.text_centered(Role::Caption, pill, text, ink);
        }
        let size = st.sizes[i];
        if st.downloads[i] > 0 {
            // A bundle partly on the medium (a package of it from the network).
            let mut text = if size > 0 { format!("{} + ", size_text(size, ru)) } else { String::new() };
            text.push_str(&format!("~{}", size_text(st.downloads[i], ru)));
            ui.text_right(Role::Caption, r.right() - ui.u(10), r.y + ui.u(8), &text, P.ink3);
        } else if size > 0 {
            ui.text_right(Role::Caption, r.right() - ui.u(10), r.y + ui.u(8), &size_text(size, ru), P.ink3);
        }
        // Description: as many caption lines as the card holds.
        let dy = r.y + ui.u(6) + body_line + ui.u(2);
        let lines = crate::gui::wrap_lines(caption, (r.w as i32 - (tx - r.x) - ui.u(10)).max(40) as u32, desc);
        let fit = ((r.bottom() - dy - ui.u(2)) / cap_line.max(1)).max(0) as usize;
        for (n, line) in lines.iter().take(fit).enumerate() {
            let mut text = line.clone();
            if n + 1 == fit && lines.len() > fit {
                text.push('…');
            }
            ui.text(Role::Caption, tx, dy + n as i32 * cap_line, &text, P.ink3);
        }
    }

    // The total and the room on the chosen disk.
    let ty = client.bottom() - bar_h - total_h + ui.u(6);
    let disk = st.disk_index();
    let plan = disk.and_then(|d| st.plans.get(d));
    let uses_debian = CATALOG.iter().zip(&st.choice).any(|(c, on)| *on && c.needs.contains(&"debian"));
    let mut text = format!("{} {} ", w.comp_total, size_text(st.total, ru));
    if uses_debian && st.debian > 0 {
        text.push_str(&format!("({} — {}) ", w.comp_linux, size_text(st.debian, ru)));
    }
    let ok = match plan {
        Some(Ok(plan)) => {
            // Packages go to the state partition (14.12), so its size is the room.
            text.push_str(&format!("· {} {}", w.comp_room, size_text(plan.state_bytes, ru)));
            ui.text(Role::Body, x, ty, &text, P.ink2);
            true
        }
        Some(Err(install::Error::NoRoom { .. })) => {
            ui.text(Role::Body, x, ty, w.comp_no_room, P.warn);
            false
        }
        _ => {
            ui.text(Role::Body, x, ty, &text, P.ink2);
            false
        }
    };
    footer(ui, client, w, true, w.next, Ctl::Next, ok);
}

fn page_ready(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let mut y = heading(ui, client, w.ready_heading);
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    let ru = st.russian();
    let disk = st.disk_index().and_then(|d| st.disks.get(d));
    let names: Vec<&str> = CATALOG
        .iter()
        .enumerate()
        .filter(|(i, _)| st.choice.get(*i).copied().unwrap_or(false))
        .map(|(i, _)| w.components[i].0)
        .collect();
    let region = format!(
        "{}, {}, {}",
        st.language().endonym(),
        crate::ui::timezone_text(crate::ui::TIMEZONE_MIN + st.zone as i32),
        crate::ui::KEYBOARDS[st.keyboard.min(crate::ui::KEYBOARDS.len() - 1)].1
    );
    let rows = [
        (w.ready_edition, String::from(w.edition_names[0])),
        (w.ready_disk, disk.map_or_else(String::new, |d| format!("{} {}, {}", d.bus, d.size_text(), size_text(st.total, ru)))),
        (w.ready_components, names.join(", ")),
        (w.ready_region, region),
    ];
    let label_w = ui.uu(200);
    for (label, value) in rows {
        ui.text(Role::Label, x, y, label, P.ink3);
        let h = ui.wrap(Role::Body, x + label_w as i32, y, width - label_w, &value, P.ink);
        y += h.max(i32::from(ui.face(Role::Body).line)) + ui.u(12);
    }
    y += ui.u(6);
    ui.note(Rect::new(x, y, width, ui.uu(34)), w.ready_warning, true);
    footer(ui, client, w, true, w.start_install, Ctl::Install, true);
}

/// The base colours of the slide cards (06.12): each slide has its own tint,
/// the list repeats when there are more slides than tints.
const TINTS: [(u8, u8, u8); 7] =
    [(0x24, 0x4F, 0x9E), (0x5B, 0x2F, 0x8F), (0x0F, 0x6B, 0x70), (0x8E, 0x3A, 0x34), (0x2F, 0x6A, 0x3C), (0x7C, 0x2F, 0x69), (0x1E, 0x5A, 0x86)];

/// The installation page: the slideshow card in the middle, the status line
/// and the progress bar at the very bottom.
fn page_progress(ui: &mut Ui, st: &mut St, w: &Wiz, client: Rect) {
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    let strip_h = ui.u(92);
    let strip = Rect::new(x, client.bottom() - strip_h - ui.u(16), width, strip_h as u32);
    let top = client.y + ui.u(18);
    let card = Rect::new(x, top, width, (strip.y - ui.u(16) - top).max(ui.u(120)) as u32);
    st.strip = strip;
    slide_card(ui, st, card);
    ui.fill(strip, P.win.color);
    progress_strip(ui, st, w, strip);
}

/// The slideshow card: a title, a few plain sentences and a picture drawn
/// from the icon kit, with the arrows and the dots (Ubuntu's idea, our look).
fn slide_card(ui: &mut Ui, st: &mut St, card: Rect) {
    let radius = ui.uu(14);
    let Some(slide) = st.slides.get(st.slide).copied() else {
        ui.round(card, radius, P.card.color, 255);
        return;
    };
    let (tr, tg, tb) = TINTS[st.slide % TINTS.len()];
    let top = Color::rgb(tr, tg, tb);
    let bottom = Color::rgb(tr / 3, tg / 3, tb / 3);
    draw::rounded_gradient(ui.s, card, radius, top, bottom, 255);
    ui.stroke(card, radius, Color::rgb(0xFF, 0xFF, 0xFF), 40);

    let white = Color::rgb(0xFF, 0xFF, 0xFF);
    let fade = st.fade.min(FADE_FRAMES);
    let alpha = (255 * fade / FADE_FRAMES).max(1) as u8;
    // The content slides in from the right while it fades in.
    let shift = (FADE_FRAMES - fade) as i32 * ui.u(7);
    let (title, text) = slide.texts(st.russian());

    // Left: the title and the sentences.
    // Clear of the arrow at the left edge.
    let pad_x = ui.u(84);
    let text_w = (card.w as i32 * 50 / 100 - pad_x).max(80) as u32;
    let left = card.x + pad_x + shift;
    // The large faces whatever the screen: this is the one place of the
    // setup that is read from a distance while the copy runs. The block is
    // centred vertically against the picture.
    let big = typeface::face(Role::Heading, Tier::Large);
    let body = typeface::face(Role::Body, Tier::Large);
    let title_lines = wrap_lines(big, text_w, title);
    let body_lines = wrap_lines(body, text_w, text);
    let block = title_lines.len() as i32 * (i32::from(big.line) + ui.u(2))
        + ui.u(16)
        + body_lines.len() as i32 * (i32::from(body.line) + ui.u(6));
    let mut y = (card.y + (card.h as i32 - block) / 2 - ui.u(14)).max(card.y + ui.u(24));
    for line in title_lines {
        typeface::draw(ui.s, big, left, y, &line, white, alpha);
        y += i32::from(big.line) + ui.u(2);
    }
    y += ui.u(16);
    for line in body_lines {
        typeface::draw(ui.s, body, left, y, &line, Color::rgb(0xE6, 0xEC, 0xF6), alpha);
        y += i32::from(body.line) + ui.u(6);
    }

    // Right: the picture. A slide with a screenshot shows it in a rounded
    // frame; the others (and a screenshot that does not decode) show soft
    // circles and a badge with the icon of the slide, in the same area.
    let cx = card.x + card.w as i32 * 73 / 100 + shift / 2;
    let cy = card.y + card.h as i32 / 2 - ui.u(14);
    if !slide_screenshot(ui, st, &slide, card, (cy, shift), alpha) {
        let r = ui.u(150).min(card.h as i32 / 2 - ui.u(40)).max(ui.u(60));
        slide_icon(ui, slide.icon, (cx, cy, r), alpha);
    }

    // The arrows at the edges and the dots under the picture.
    let count = st.slides.len();
    if count > 1 {
        let d = ui.u(44);
        let mid = card.y + card.h as i32 / 2;
        for (ctl, ax, icon) in [(Ctl::SlideNext, card.right() - d - ui.u(14), Fi::ChevronRight), (Ctl::SlidePrev, card.x + ui.u(14), Fi::ChevronLeft)] {
            let rect = Rect::new(ax, mid - d / 2, d as u32, d as u32);
            ui.hit(rect, ctl, true);
            let lit = ui.hover == Some(ctl);
            let (fill, fa) = if ctl == Ctl::SlideNext { (white, if lit { 255 } else { 225 }) } else { (white, if lit { 200 } else { 70 }) };
            draw::circle(ui.s, ax + d / 2, mid, (d / 2) as u32, fill, fa);
            let g = (d * 5 / 11) as u32;
            let ink = if ctl == Ctl::SlideNext || lit { Color::rgb(0x1B, 0x22, 0x33) } else { white };
            iconset::draw(ui.s, icon, ax + (d - g as i32) / 2, mid - g as i32 / 2, g, ink, 255);
        }
        let gap = ui.u(22);
        let total = gap * (count as i32 - 1);
        let mut dx = card.x + card.w as i32 / 2 - total / 2;
        let dy = card.bottom() - ui.u(26);
        for index in 0..count {
            let active = index == st.slide;
            let hit = Rect::new(dx - gap / 2, dy - ui.u(10), gap as u32, ui.uu(20));
            ui.hit(hit, Ctl::Dot(index as u8), true);
            if active {
                let pill = Rect::new(dx - ui.u(9), dy - ui.u(4), ui.uu(18), ui.uu(8));
                ui.round(pill, pill.h / 2, white, 255);
            } else {
                draw::circle(ui.s, dx, dy, ui.uu(4), white, 110);
            }
            dx += gap;
        }
    }
}

/// The screenshot of a slide in a rounded frame with a soft shadow, between
/// the text and the arrow, 16:9. `false` when the slide has no picture or it
/// does not decode (the caller then draws the icon).
fn slide_screenshot(ui: &mut Ui, st: &mut St, slide: &Slide, card: Rect, (cy, shift): (i32, i32), alpha: u8) -> bool {
    if slide.image.is_empty() {
        st.pic = None;
        return false;
    }
    let left = card.x + card.w as i32 / 2 + ui.u(4);
    let right = card.right() - ui.u(68);
    let room_h = (card.h as i32 - ui.u(84)).max(ui.u(60));
    let pw = (right - left).max(ui.u(80)).min(room_h * 16 / 9);
    let ph = pw * 9 / 16;
    let stale = st.pic.as_ref().is_none_or(|pic| pic.slide != st.slide || pic.w != pw as u32 || pic.h != ph as u32);
    if stale {
        st.pic = SlidePic::new(st.slide, slide.image, pw as u32, ph as u32);
        if st.pic.is_none() {
            logln!("[setup] slide {} picture does not decode, the icon is shown", st.slide + 1);
        }
    }
    let Some(pic) = &st.pic else { return false };
    let px = (left + right) / 2 - pw / 2 + shift / 2;
    let py = cy - ph / 2;
    let shadow = (u32::from(alpha) * 90 / 255) as u8;
    draw::shadow(ui.s, Rect::new(px, py + ui.u(4), pw as u32, ph as u32), ui.uu(10), ui.uu(18), Color::rgb(0, 0, 0), shadow);
    pic.draw(ui.s, px, py, ui.uu(10), alpha);
    true
}

/// The icon art of a slide: soft circles and a badge with the glyph.
fn slide_icon(ui: &mut Ui, icon: Fi, (cx, cy, r): (i32, i32, i32), alpha: u8) {
    let white = Color::rgb(0xFF, 0xFF, 0xFF);
    let a = |value: u32| (value * u32::from(alpha) / 255) as u8;
    draw::circle(ui.s, cx, cy, r as u32, white, a(22));
    draw::circle_outline(ui.s, cx, cy, (r - ui.u(22)) as u32, 16, white, a(60));
    draw::circle(ui.s, cx - r * 8 / 10, cy - r * 3 / 10, ui.uu(9), white, a(70));
    draw::circle(ui.s, cx + r * 7 / 10, cy + r * 5 / 10, ui.uu(14), white, a(55));
    draw::circle(ui.s, cx + r * 3 / 10, cy - r * 8 / 10, ui.uu(6), white, a(90));
    let badge = (r * 9 / 10).max(ui.u(60)) as u32;
    let rect = Rect::new(cx - badge as i32 / 2, cy - badge as i32 / 2, badge, badge);
    draw::horizontal_gradient(ui.s, rect, badge / 4, P.acc2, P.acc, alpha);
    draw::rounded_stroke(ui.s, rect, badge / 4, white, a(70));
    let glyph = badge * 55 / 100;
    iconset::draw(ui.s, icon, cx - glyph as i32 / 2, cy - glyph as i32 / 2, glyph, white, alpha);
}

/// The bottom of the installation page: what is going on (a spinner, the
/// step and the file or package name), the percent, the bar with the moving
/// highlight, and the reminder not to switch the machine off.
fn progress_strip(ui: &mut Ui, st: &St, w: &Wiz, strip: Rect) {
    let (phase, detail) = activity::current();
    let label = status_label(phase, st.russian());
    let line_h = i32::from(ui.face(Role::Strong).line);
    let percent = format!("{}%", st.progress_permille / 10);

    // The spinner: eight dots, the bright one runs round by the heartbeat.
    let d = ui.u(11);
    let (sx, sy) = (strip.x + d + ui.u(2), strip.y + line_h / 2 + ui.u(1));
    const ROUND: [(i32, i32); 8] = [(0, -1000), (707, -707), (1000, 0), (707, 707), (0, 1000), (-707, 707), (-1000, 0), (-707, -707)];
    for (index, (rx, ry)) in ROUND.iter().enumerate() {
        let age = (st.ticks as usize / 2 + 8 - index) % 8;
        let alpha = 255u32.saturating_sub(age as u32 * 32).max(50) as u8;
        draw::circle(ui.s, sx + rx * d / 1000, sy + ry * d / 1000, ui.uu(2).max(2), P.acc_ink, alpha);
    }

    let tx = strip.x + ui.u(36);
    let right = strip.right();
    let pw = ui.face(Role::Strong).width(&percent) as i32;
    ui.text_right(Role::Strong, right, strip.y, &percent, P.ink);
    let lw = ui.text(Role::Strong, tx, strip.y, label, P.ink) as i32;
    if !detail.is_empty() {
        let room = (right - pw - ui.u(16) - (tx + lw + ui.u(10))).max(0) as u32;
        ui.text_clipped(Role::Body, tx + lw + ui.u(10), strip.y + (line_h - i32::from(ui.face(Role::Body).line)) / 2, detail, room, P.ink3);
    }
    let bar = Rect::new(strip.x, strip.y + line_h + ui.u(14), strip.w, ui.uu(10));
    ui.progress_live(bar, st.progress_permille, st.ticks);
    ui.text(Role::Caption, strip.x, bar.bottom() + ui.u(12), w.progress_note, P.ink4);
}

/// Redraw only the bottom strip (the heartbeat's frame): the card is not
/// touched, so the 50 ms animation costs a few small fills, not a whole frame.
fn render_strip(display: &mut Display, st: &mut St) {
    if st.page != Page::Progress || st.strip.w == 0 {
        return;
    }
    let strip = st.strip;
    let w = st.w();
    {
        let mut ui = Ui::new(display.surface(), st.hover, st.focus, st.pressed);
        ui.fill(strip, P.win.color);
        progress_strip(&mut ui, st, w, strip);
    }
    display.present_rect(strip);
}

fn page_done(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let mut y = heading(ui, client, w.done_heading) + ui.u(6);
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    let mark = Rect::new(x, y, ui.uu(48), ui.uu(48));
    ui.round(mark, mark.w / 2, P.ok, 255);
    ui.tick(mark, Color::rgb(0xFF, 0xFF, 0xFF));
    y += mark.h as i32 + ui.u(18);
    y += ui.wrap(Role::Body, x, y, width, w.done_body, P.ink2) + ui.u(20);
    let unit = if st.russian() { "с" } else { "s" };
    ui.text(Role::Strong, x, y, &format!("{} {} {unit}", w.done_seconds, st.seconds_left), P.ink);
    y += ui.u(36);
    ui.progress(Rect::new(x, y, width / 2, ui.uu(6)), (RESTART_SECONDS - st.seconds_left.min(RESTART_SECONDS)) * 1000 / RESTART_SECONDS);
    footer(ui, client, w, false, w.done_now, Ctl::Reboot, true);
}

fn page_failed(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let mut y = heading(ui, client, w.failed_heading) + ui.u(6);
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    let s = st.language().strings();
    let text = match st.failure {
        Some(Failure::Install(install::Error::NoRoom { need, have })) => {
            format!("{} {}, {} {}.", s.no_room_need, size_text(need, st.russian()), s.no_room_have, size_text(have, st.russian()))
        }
        Some(reason) => String::from(reason.text(s)),
        None => String::new(),
    };
    y += ui.note(Rect::new(x, y, width, ui.uu(34)), &text, true) + ui.u(14);
    ui.wrap(Role::Body, x, y, width, s.failed_body, P.ink3);
    footer(ui, client, w, true, w.failed_reboot, Ctl::Reboot, true);
}

fn draw_dialog(ui: &mut Ui, w: &Wiz, dialog: Dialog, sw: u32, sh: u32, _russian: bool) {
    // Dim the whole screen.
    mini_ui::draw::blend_rect(ui.s, Rect::new(0, 0, sw, sh), Color::rgb(0, 0, 0), 110);
    let (text, confirm) = match dialog {
        Dialog::Quit => (w.quit_question, true),
        Dialog::Delete(_) => (w.d_delete, true),
        Dialog::Format(_) => (w.d_format, true),
        Dialog::Info(text) => (text, false),
    };
    let dw = ui.uu(520).min(sw.saturating_sub(40));
    let face = ui.face(Role::Body);
    let lines = crate::gui::wrap_lines(face, dw - ui.uu(48), text).len() as i32;
    let dh = (ui.u(40) + ui.u(24) + lines * i32::from(face.line) + ui.u(24) + ui.u(56)) as u32;
    let r = Rect::new((sw as i32 - dw as i32) / 2, (sh as i32 - dh as i32) / 2, dw, dh);
    let client = ui.window(r, w.title, false);
    ui.wrap(Role::Body, client.x + ui.u(24), client.y + ui.u(20), dw - ui.uu(48), text, P.ink);
    let bw = ui.uu(110);
    let bh = ui.uu(32);
    let by = r.bottom() - ui.u(18) - bh as i32;
    let right = r.right() - ui.u(20);
    if confirm {
        ui.button(Rect::new(right - bw as i32, by, bw, bh), w.cancel, Ctl::No, Btn::Normal, true);
        ui.button(Rect::new(right - 2 * bw as i32 - ui.u(10), by, bw, bh), w.ok, Ctl::Yes, Btn::Primary, true);
    } else {
        ui.button(Rect::new(right - bw as i32, by, bw, bh), w.ok, Ctl::Yes, Btn::Primary, true);
    }
}
