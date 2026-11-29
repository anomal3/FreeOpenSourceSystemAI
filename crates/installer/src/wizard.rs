//! The windowed setup (29.11, Roman: "like Windows 11 Setup").
//!
//! The steps follow Windows Setup: language and region, "Install now", the
//! product key ("I don't have a product key"), the edition (Standard; Pro is
//! shown and greyed out), the license terms (GPL-3.0, "I accept"), the type of
//! installation, the drive table with Refresh / Delete / Format / New /
//! Extend, then FossAi's own "Components" step, the account, a summary, the
//! copying with its stages and the restart.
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
use core::time::Duration;

use mini_ui::typeface::Role;
use mini_ui::{Color, Rect};
use uefi::boot;

use crate::account::{self, Draft, Invalid};
use crate::components::{self, CATALOG};
use crate::disks::{self, Disk};
use crate::gui::{Btn, Ctl, Hit, P, Ui, size_text};
use crate::install::{self, Plan, Step};
use crate::keys::{self, Key};
use crate::lang::{Language, Wiz};
use crate::parts::{self, Kind, Row, Table, View, What};
use crate::payload::{self, Payload};
use crate::pointer::Pointers;
use crate::screen::Display;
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
    Account,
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
            Page::Account => "account",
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
            Page::Account => Page::Components,
            Page::Ready => Page::Account,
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
    available: Vec<bool>,
    total: u64,
    debian: u64,

    account: Draft,
    field: u8,
    account_error: Option<Invalid>,

    progress_stage: usize,
    progress_permille: u32,
    seconds_left: u32,
    failure: Option<Failure>,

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
    let views = disks.iter().map(View::read).collect();
    let mut st = St {
        page: Page::Language,
        lang: 0,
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
        available,
        total: 0,
        debian: components::hidden_size(&payload, "debian"),
        account: Draft::default(),
        field: 0,
        account_error: None,
        progress_stage: 0,
        progress_permille: 0,
        seconds_left: RESTART_SECONDS,
        failure: None,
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
            if let Some(opened) = payload.as_ref() {
                on_key(&mut st, key, opened);
            } else {
                on_key_late(&mut st, key);
            }
            dirty = true;
        }

        let update = pointers.poll();
        if update.moved {
            idle = false;
            let hover = hit_at(&st, pointers.x, pointers.y).map(|hit| hit.ctl);
            if hover != st.hover {
                st.hover = hover;
                dirty = true;
            }
            if !dirty {
                display.set_cursor(Some((pointers.x, pointers.y)));
            }
        }
        if update.pressed {
            idle = false;
            st.pressed = hit_at(&st, pointers.x, pointers.y).filter(|hit| hit.enabled).map(|hit| hit.ctl);
            if st.pressed.is_none() {
                // A click on nothing closes an open list.
                st.open_drop = None;
            }
            dirty = true;
        }
        if update.released {
            idle = false;
            let under = hit_at(&st, pointers.x, pointers.y).filter(|hit| hit.enabled).map(|hit| hit.ctl);
            if let (Some(down), Some(up)) = (st.pressed, under) {
                if down == up {
                    st.focus = None;
                    match payload.as_ref() {
                        Some(opened) => activate(&mut st, up, opened),
                        None => activate_late(&mut st, up),
                    }
                }
            }
            st.pressed = None;
            dirty = true;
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
        Page::Account => account_key(st, key, payload),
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

fn account_key(st: &mut St, key: Key, payload: &Payload) {
    match key {
        Key::Down => st.field = (st.field + 1) % 3,
        Key::Up => st.field = (st.field + 2) % 3,
        Key::Backspace => {
            field_mut(st).pop();
            st.account_error = None;
        }
        Key::Char(ch) => {
            let (limit, allowed) = if st.field == 0 {
                (account::MAX_NAME, account::is_name_char(ch))
            } else {
                (account::MAX_PASSWORD, !ch.is_control())
            };
            let field = field_mut(st);
            if allowed && field.chars().count() < limit {
                field.push(ch);
                st.account_error = None;
            }
        }
        Key::Enter => enter(st, Ctl::Next, payload),
        _ => {}
    }
}

fn field_mut(st: &mut St) -> &mut String {
    match st.field {
        0 => &mut st.account.name,
        1 => &mut st.account.password,
        _ => &mut st.account.repeat,
    }
}

/// Tab: the next enabled control of the page (the account page moves between
/// its fields, as before).
fn move_focus(st: &mut St) {
    if st.page == Page::Account && !matches!(st.focus, Some(Ctl::Next | Ctl::Back)) {
        if st.field < 2 {
            st.field += 1;
            st.focus = None;
            return;
        }
        st.field = 0;
    }
    let order: Vec<Ctl> = st
        .hits
        .iter()
        .filter(|hit| hit.enabled && !matches!(hit.ctl, Ctl::Close | Ctl::DropItem(..) | Ctl::Row(_)))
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
    if let Some(Ctl::Field(i)) = st.focus {
        st.field = i;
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
        (4, What::Part(index)) => extend_room(st, row.disk, index).is_some(),
        _ => false,
    }
}

/// The last sector a partition can grow to, if there is free space after it.
fn extend_room(st: &St, disk: usize, index: usize) -> Option<u64> {
    let view = st.views.get(disk)?;
    let part = view.parts.get(index)?;
    let next = view.live().map(|(_, p)| p.first).filter(|&first| first > part.last).min();
    let sectors = st.disks.get(disk)?.sectors;
    // The backup GPT takes the last 33 sectors.
    let end = next.map_or(sectors.saturating_sub(34), |first| first - 1);
    let bytes = end.saturating_sub(part.last) * u64::from(st.disks[disk].block_size);
    (bytes > 16 * 1024 * 1024).then_some(end)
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
                _ => components::everything(payload),
            };
            st.set_choice(choice, payload);
            logln!("[setup] components: {}", chosen_ids(st));
        }
        Ctl::Field(i) => st.field = i,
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
                go(st, Page::Account);
            }
        }
        Page::Account => match st.account.validate() {
            Ok(()) => {
                st.account_error = None;
                go(st, Page::Ready);
            }
            Err(problem) => {
                st.field = match problem {
                    Invalid::Name => 0,
                    Invalid::Password => 1,
                    Invalid::Mismatch => 2,
                };
                st.account_error = Some(problem);
            }
        },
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
        4 => {
            let Some(Row { disk, what: What::Part(index), .. }) = st.rows.get(st.row).copied() else { return };
            if let Some(end) = extend_room(st, disk, index) {
                st.views[disk].parts[index].last = end;
                st.rebuild_rows();
                st.dialog = Some(Dialog::Info(w.d_extend));
            }
        }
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

    let account = core::mem::take(&mut st.account);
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
    st.progress_stage = 0;
    st.progress_permille = 0;
    st.dialog = None;
    render(display, st);
    let mut bytes = 0u64;
    let result = install::run(&target, &plan, payload, &account, &settings, |done, step, copied| {
        if copied != u64::MAX {
            bytes = copied;
        }
        let stage = match (done, step) {
            (0..=3, _) => 0,
            (5, Step::Copy(payload::What::Package)) => 2,
            (5, Step::Config) if copied == u64::MAX => 3,
            (4 | 5, _) => 1,
            _ => 4,
        }
        .max(st.progress_stage);
        let permille = (bytes.min(total) * 1000 / total) as u32;
        let update = pointers.poll();
        if update.moved {
            display.set_cursor(Some((pointers.x, pointers.y)));
        }
        // Whole percents only: a full frame per 8 MiB chunk would cost more
        // than the copying of small files.
        if stage != st.progress_stage || permille / 10 != st.progress_permille / 10 {
            st.progress_stage = stage;
            st.progress_permille = permille;
            render(display, st);
            if st.has_mouse {
                display.set_cursor(Some((pointers.x, pointers.y)));
            }
        }
    });
    st.account = account;
    match result {
        Ok(()) => {
            st.progress_stage = 5;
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
    let frame = Rect::new((sw as i32 - ww as i32) / 2, (sh as i32 - wh as i32) / 2, ww, wh);
    let closable = !matches!(st.page, Page::Progress | Page::Done);
    let client = ui.window(frame, w.title, closable);

    match st.page {
        Page::Language => page_language(&mut ui, st, w, client),
        Page::Start => page_start(&mut ui, st, w, client),
        Page::Key => page_key(&mut ui, st, w, client),
        Page::Edition => page_edition(&mut ui, st, w, client),
        Page::License => page_license(&mut ui, st, w, client),
        Page::Kind => page_kind(&mut ui, st, w, client),
        Page::Disk => page_disk(&mut ui, st, w, client),
        Page::Components => page_components(&mut ui, st, w, client),
        Page::Account => page_account(&mut ui, st, w, client),
        Page::Ready => page_ready(&mut ui, st, w, client),
        Page::Progress => page_progress(&mut ui, st, w, client),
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
        if size > 0 {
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
            text.push_str(&format!("· {} {}", w.comp_room, size_text(plan.root_bytes, ru)));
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

fn page_account(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let mut y = heading(ui, client, w.account_heading);
    let x = client.x + pad(ui);
    let s = st.language().strings();
    let width = client.w - 2 * pad(ui) as u32;
    y += ui.wrap(Role::Body, x, y, width, s.account_body, P.ink3) + ui.u(16);
    let labels = [s.account_name, s.account_password, s.account_repeat];
    let values = [&st.account.name, &st.account.password, &st.account.repeat];
    let fw = ui.uu(380).min(width);
    // The text cursor lives in the field being typed into (unless Tab took
    // the focus on to the buttons).
    let saved = ui.focus;
    if !matches!(saved, Some(Ctl::Next | Ctl::Back)) {
        ui.focus = Some(Ctl::Field(st.field));
    }
    for i in 0..3u8 {
        ui.text(Role::Label, x, y, labels[i as usize], P.ink2);
        y += i32::from(ui.face(Role::Label).line) + ui.u(4);
        let r = Rect::new(x, y, fw, ui.uu(34));
        ui.field(r, values[i as usize], i > 0, Ctl::Field(i), "");
        y += r.h as i32 + ui.u(14);
    }
    ui.focus = saved;
    if let Some(problem) = st.account_error {
        let text = match problem {
            Invalid::Name => s.account_err_name,
            Invalid::Password => s.account_err_password,
            Invalid::Mismatch => s.account_err_mismatch,
        };
        ui.note(Rect::new(x, y, width, ui.uu(34)), text, true);
    }
    footer(ui, client, w, true, w.next, Ctl::Next, true);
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
        (w.ready_account, st.account.name.clone()),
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

fn page_progress(ui: &mut Ui, st: &St, w: &Wiz, client: Rect) {
    let mut y = heading(ui, client, w.progress_heading) + ui.u(6);
    let x = client.x + pad(ui);
    let width = client.w - 2 * pad(ui) as u32;
    ui.text(Role::Label, x, y, w.progress_status, P.ink3);
    y += i32::from(ui.face(Role::Label).line) + ui.u(12);
    let percent = st.progress_permille / 10;
    for (i, stage) in w.stages.iter().enumerate() {
        let line = i32::from(ui.face(Role::Body).line);
        let mark = Rect::new(x, y + (line - ui.u(18)) / 2, ui.uu(18), ui.uu(18));
        if i < st.progress_stage {
            ui.round(mark, mark.w / 2, P.ok, 255);
            ui.tick(mark, Color::rgb(0xFF, 0xFF, 0xFF));
            ui.text(Role::Body, x + ui.u(30), y, stage, P.ink2);
        } else if i == st.progress_stage {
            ui.round(mark, mark.w / 2, P.acc, 255);
            ui.text(Role::Strong, x + ui.u(30), y, &format!("{stage} ({percent}%)"), P.ink);
        } else {
            mini_ui::draw::circle_outline(ui.s, mark.x + mark.w as i32 / 2, mark.y + mark.h as i32 / 2, mark.w / 2, 14, P.ink5, 255);
            ui.text(Role::Body, x + ui.u(30), y, stage, P.ink4);
        }
        y += line + ui.u(14);
    }
    y += ui.u(16);
    ui.progress(Rect::new(x, y, width, ui.uu(8)), st.progress_permille);
    y += ui.u(24);
    ui.wrap(Role::Body, x, y, width, w.progress_note, P.ink3);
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
