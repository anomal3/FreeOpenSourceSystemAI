//! Drawing kit of the windowed setup (29.11): the system's own look - the
//! dark palette of `mini_ui::theme`, the Inter font, rounded shapes with soft
//! shadows - put together into the controls of Windows Setup: a window with a
//! title bar, buttons, check boxes, radio cards, drop-down lists, text fields
//! and tables.
//!
//! Every control that reacts to the mouse registers a [`Hit`]: where it is,
//! what it is, whether it is enabled. The wizard finds clicks in that list and
//! prints it to the log (`[setup] spot <name> at X,Y WxH`) for the test bench,
//! which aims the mouse at controls by name - the same way it aims at the
//! desktop's Start menu.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use mini_ui::draw;
use mini_ui::theme::{DARK, Palette};
use mini_ui::typeface::{self, Face, Role, Tier};
use mini_ui::{Color, Rect, Surface};

/// The palette: the system's dark theme.
pub const P: &Palette = &DARK;

/// A control the mouse and the keyboard can reach.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ctl {
    Next,
    Back,
    Close,
    TextMode,
    /// A drop-down field of the language page.
    Drop(u8),
    /// An item of the open drop-down list.
    DropItem(u8, u16),
    Install,
    KeyField,
    NoKey,
    Edition(u8),
    Accept,
    Kind(u8),
    Row(u16),
    Op(u8),
    Comp(u8),
    Preset(u8),
    /// The title bar of the window: drag to move.
    Title,
    /// The slideshow of the installation: previous, next, a dot.
    SlidePrev,
    SlideNext,
    Dot(u8),
    Yes,
    No,
    Reboot,
    /// The start window of the single release ISO (07.12): the two cards and
    /// the language switch.
    ChoiceLive,
    ChoiceInstall,
    ChoiceLang,
}

impl Ctl {
    /// Name in the log for the test bench.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Ctl::Next => "next".into(),
            Ctl::Back => "back".into(),
            Ctl::Close => "close".into(),
            Ctl::TextMode => "textmode".into(),
            Ctl::Drop(i) => format!("drop-{i}"),
            Ctl::DropItem(i, j) => format!("dropitem-{i}-{j}"),
            Ctl::Install => "install".into(),
            Ctl::KeyField => "keyfield".into(),
            Ctl::NoKey => "nokey".into(),
            Ctl::Edition(i) => format!("edition-{i}"),
            Ctl::Accept => "accept".into(),
            Ctl::Kind(i) => format!("kind-{i}"),
            Ctl::Row(i) => format!("row-{i}"),
            Ctl::Op(i) => format!("op-{}", ["refresh", "delete", "format", "new", "extend"].get(i as usize).copied().unwrap_or("?")),
            Ctl::Comp(i) => format!("comp-{i}"),
            Ctl::Preset(i) => format!("preset-{}", ["recommended", "minimal", "all"].get(i as usize).copied().unwrap_or("?")),
            Ctl::Title => "title".into(),
            Ctl::SlidePrev => "slide-prev".into(),
            Ctl::SlideNext => "slide-next".into(),
            Ctl::Dot(i) => format!("dot-{i}"),
            Ctl::Yes => "yes".into(),
            Ctl::No => "no".into(),
            Ctl::Reboot => "reboot".into(),
            Ctl::ChoiceLive => "choice-live".into(),
            Ctl::ChoiceInstall => "choice-install".into(),
            Ctl::ChoiceLang => "choice-lang".into(),
        }
    }
}

/// Where a control is.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub rect: Rect,
    pub ctl: Ctl,
    pub enabled: bool,
}

/// Button styles.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Normal,
    /// Text in the accent colour, like a link.
    Link,
    /// Flat button with a glyph (the disk step's commands).
    Ghost,
    /// The window's close button.
    Close,
}

/// One frame being drawn.
pub struct Ui<'a> {
    pub s: &'a mut Surface,
    /// Geometry scale in percent: 100 below 2560 points, 135 above (the
    /// ratio of the font's two size rows).
    pub sc: i32,
    pub tier: Tier,
    pub hits: Vec<Hit>,
    pub hover: Option<Ctl>,
    pub focus: Option<Ctl>,
    pub pressed: Option<Ctl>,
}

impl<'a> Ui<'a> {
    pub fn new(s: &'a mut Surface, hover: Option<Ctl>, focus: Option<Ctl>, pressed: Option<Ctl>) -> Self {
        let width = s.width();
        let large = width >= 2560;
        Self {
            s,
            sc: if large { 135 } else { 100 },
            tier: if large { Tier::Large } else { Tier::Normal },
            hits: Vec::new(),
            hover,
            focus,
            pressed,
        }
    }

    /// Scale a length.
    #[must_use]
    pub fn u(&self, value: i32) -> i32 {
        value * self.sc / 100
    }

    #[must_use]
    pub fn uu(&self, value: u32) -> u32 {
        value * self.sc as u32 / 100
    }

    #[must_use]
    pub fn face(&self, role: Role) -> &'static Face {
        typeface::face(role, self.tier)
    }

    pub fn hit(&mut self, rect: Rect, ctl: Ctl, enabled: bool) {
        self.hits.push(Hit { rect, ctl, enabled });
    }

    fn hovered(&self, ctl: Ctl) -> bool {
        self.hover == Some(ctl)
    }

    fn focused(&self, ctl: Ctl) -> bool {
        self.focus == Some(ctl)
    }

    // --- text -----------------------------------------------------------------

    pub fn text(&mut self, role: Role, x: i32, y: i32, text: &str, color: Color) -> u32 {
        let face = self.face(role);
        typeface::draw(self.s, face, x, y, text, color, 255)
    }

    pub fn text_clipped(&mut self, role: Role, x: i32, y: i32, text: &str, room: u32, color: Color) {
        let face = self.face(role);
        typeface::draw_clipped(self.s, face, x, y, text, room, color, 255);
    }

    pub fn text_right(&mut self, role: Role, right: i32, y: i32, text: &str, color: Color) {
        let face = self.face(role);
        typeface::draw_right(self.s, face, right, y, text, color, 255);
    }

    pub fn text_centered(&mut self, role: Role, area: Rect, text: &str, color: Color) {
        let face = self.face(role);
        typeface::draw_centered(self.s, face, area, text, color, 255);
    }

    /// Paragraphs wrapped to `width`; returns the height used.
    pub fn wrap(&mut self, role: Role, x: i32, y: i32, width: u32, text: &str, color: Color) -> i32 {
        let face = self.face(role);
        let lines = wrap_lines(face, width, text);
        let line = i32::from(face.line);
        for (index, row) in lines.iter().enumerate() {
            typeface::draw(self.s, face, x, y + index as i32 * line, row, color, 255);
        }
        lines.len() as i32 * line
    }

    /// Wrapped lines, skipping the first `skip`, at most `max` of them (a text
    /// box that scrolls).
    pub fn wrap_window(&mut self, role: Role, area: Rect, text: &str, skip: usize, color: Color) -> usize {
        let face = self.face(role);
        let lines = wrap_lines(face, area.w, text);
        let line = i32::from(face.line);
        let fits = (area.h as i32 / line.max(1)) as usize;
        for (index, row) in lines.iter().skip(skip).take(fits).enumerate() {
            typeface::draw(self.s, face, area.x, area.y + index as i32 * line, row, color, 255);
        }
        lines.len()
    }

    // --- shapes ---------------------------------------------------------------

    pub fn fill(&mut self, rect: Rect, color: Color) {
        self.s.fill(rect, color);
    }

    pub fn round(&mut self, rect: Rect, radius: u32, color: Color, alpha: u8) {
        draw::rounded(self.s, rect, radius, color, alpha);
    }

    pub fn stroke(&mut self, rect: Rect, radius: u32, color: Color, alpha: u8) {
        draw::rounded_stroke(self.s, rect, radius, color, alpha);
    }

    fn focus_ring(&mut self, rect: Rect, radius: u32) {
        let grow = self.u(3);
        let ring = Rect::new(rect.x - grow, rect.y - grow, rect.w + 2 * grow as u32, rect.h + 2 * grow as u32);
        draw::rounded_outline(self.s, ring, radius + grow as u32, 20, P.accline.color, 255);
    }

    // --- drawn signs (the UI font has no ✓ ✕ ▾) --------------------------------

    /// A check mark inside `rect`.
    pub fn tick(&mut self, rect: Rect, color: Color) {
        let (x, y, w, h) = (rect.x, rect.y, rect.w as i32, rect.h as i32);
        let weight = (w as u32 * 10 / 8).clamp(16, 60);
        let a = (x + w * 24 / 100, y + h * 52 / 100);
        let b = (x + w * 42 / 100, y + h * 70 / 100);
        let c = (x + w * 76 / 100, y + h * 32 / 100);
        draw::line(self.s, a, b, weight, color, 255);
        draw::line(self.s, b, c, weight, color, 255);
    }

    /// The close cross in the middle of `rect`.
    pub fn cross(&mut self, rect: Rect, color: Color) {
        let half = self.u(5);
        let (cx, cy) = (rect.x + rect.w as i32 / 2, rect.y + rect.h as i32 / 2);
        let weight = self.uu(13);
        draw::line(self.s, (cx - half, cy - half), (cx + half, cy + half), weight, color, 255);
        draw::line(self.s, (cx - half, cy + half), (cx + half, cy - half), weight, color, 255);
    }

    /// The drop-down arrow centred at (`cx`, `cy`).
    pub fn chevron(&mut self, cx: i32, cy: i32, color: Color) {
        let half = self.u(4);
        let weight = self.uu(14);
        draw::line(self.s, (cx - half, cy - half / 2), (cx, cy + half / 2), weight, color, 255);
        draw::line(self.s, (cx, cy + half / 2), (cx + half, cy - half / 2), weight, color, 255);
    }

    // --- the screen and the window ---------------------------------------------

    /// The background: the desktop's wallpaper gradient with its dot grid.
    pub fn backdrop(&mut self) {
        let (w, h) = (self.s.width(), self.s.height());
        draw::rounded_gradient(self.s, Rect::new(0, 0, w, h), 0, P.wall_top, P.wall_bottom, 255);
        let step = self.u(28).max(8);
        let dot = P.wall_dot;
        let mut y = step / 2;
        while y < h as i32 {
            let mut x = step / 2;
            while x < w as i32 {
                let under = Color::from_pixel(self.s.get(x as u32, y as u32));
                self.s.put(x as u32, y as u32, under.mix(dot.color, dot.alpha).pixel());
                x += step;
            }
            y += step;
        }
    }

    /// The setup window: shadow, title bar with the logo, title and the close
    /// button. Returns the client area (below the title).
    pub fn window(&mut self, rect: Rect, title: &str, close: bool) -> Rect {
        self.window_ex(rect, title, close, false)
    }

    /// [`Ui::window`]; with `movable` the title bar is a [`Ctl::Title`] hit:
    /// dragging it moves the window (06.12).
    pub fn window_ex(&mut self, rect: Rect, title: &str, close: bool, movable: bool) -> Rect {
        let radius = self.uu(10);
        let title_h = self.uu(40);
        draw::shadow(self.s, rect.translate(0, self.u(10)), radius, self.uu(28), P.shadow.color, P.shadow.alpha);
        draw::rounded(self.s, rect, radius, P.win.color, 255);
        draw::rounded_gradient(self.s, Rect::new(rect.x, rect.y, rect.w, title_h + radius), radius, P.tb1.color, P.tb2.color, 255);
        self.s.fill(Rect::new(rect.x, rect.y + title_h as i32, rect.w, radius), P.win.color);
        draw::blend_rect(self.s, Rect::new(rect.x, rect.y + title_h as i32, rect.w, 1), P.tbline.color, P.tbline.alpha);
        draw::rounded_stroke(self.s, rect, radius, P.line3.color, P.line3.alpha);

        // Logo: an accent tile with the letter F.
        let logo = self.uu(20);
        let lx = rect.x + self.u(14);
        let ly = rect.y + (title_h as i32 - logo as i32) / 2;
        let tile = Rect::new(lx, ly, logo, logo);
        draw::horizontal_gradient(self.s, tile, self.uu(5), P.acc2, P.acc, 255);
        self.text_centered(Role::Strong, tile, "F", Color::rgb(0xFF, 0xFF, 0xFF));
        let face = self.face(Role::Title);
        let ty = rect.y + (title_h as i32 - i32::from(face.line)) / 2;
        self.text(Role::Title, lx + logo as i32 + self.u(10), ty, title, P.ink);

        if movable {
            // Before the close button: the later hit wins where they overlap.
            self.hit(Rect::new(rect.x, rect.y, rect.w, title_h), Ctl::Title, true);
        }
        if close {
            let bw = self.uu(46);
            let r = Rect::new(rect.right() - bw as i32, rect.y, bw, title_h);
            self.button(r, "✕", Ctl::Close, Btn::Close, true);
        }
        Rect::new(rect.x, rect.y + title_h as i32, rect.w, rect.h - title_h)
    }

    // --- controls -------------------------------------------------------------

    pub fn button(&mut self, rect: Rect, label: &str, ctl: Ctl, style: Btn, enabled: bool) {
        self.hit(rect, ctl, enabled);
        let hover = enabled && self.hovered(ctl);
        let pressed = enabled && self.pressed == Some(ctl) && hover;
        let radius = self.uu(5);
        let white = Color::rgb(0xFF, 0xFF, 0xFF);
        match style {
            Btn::Primary => {
                let (fill, alpha) = if !enabled {
                    (P.acc, 90)
                } else if pressed {
                    (P.accedge, 255)
                } else if hover {
                    (P.acc2, 255)
                } else {
                    (P.acc, 255)
                };
                draw::rounded(self.s, rect, radius, fill, alpha);
                let ink = if enabled { white } else { P.ink4 };
                self.text_centered(Role::Label, rect, label, ink);
            }
            Btn::Normal => {
                let fill = if pressed { P.panel } else if hover { P.btnhov } else { P.btn };
                draw::rounded(self.s, rect, radius, fill.color, 255);
                draw::rounded_stroke(self.s, rect, radius, P.btnline.color, P.btnline.alpha);
                let ink = if enabled { P.ink } else { P.ink6 };
                self.text_centered(Role::Label, rect, label, ink);
            }
            Btn::Link => {
                let ink = if !enabled {
                    P.ink6
                } else if hover {
                    P.ink
                } else {
                    P.acc_ink
                };
                let face = self.face(Role::Body);
                let y = rect.y + (rect.h as i32 - i32::from(face.line)) / 2;
                let width = self.text(Role::Body, rect.x, y, label, ink);
                if hover {
                    let base = y + i32::from(face.ascent) + self.u(2);
                    self.fill(Rect::new(rect.x, base, width, 1), ink);
                }
            }
            Btn::Ghost => {
                if hover && enabled {
                    draw::rounded(self.s, rect, radius, P.hover2.color, P.hover2.alpha);
                }
                let ink = if enabled { P.acc_ink } else { P.ink6 };
                let face = self.face(Role::Label);
                let y = rect.y + (rect.h as i32 - i32::from(face.line)) / 2;
                self.text(Role::Label, rect.x + self.u(8), y, label, ink);
            }
            Btn::Close => {
                if hover {
                    draw::blend_rect(self.s, rect, P.bad, 255);
                }
                let ink = if hover { white } else { P.ink3 };
                let _ = label;
                self.cross(rect, ink);
            }
        }
        if self.focused(ctl) && enabled && style != Btn::Close {
            self.focus_ring(rect, radius);
        }
    }

    /// A check box with its label; the whole row is clickable.
    pub fn checkbox(&mut self, row: Rect, label: &str, checked: bool, enabled: bool, ctl: Ctl) {
        self.hit(row, ctl, enabled);
        let size = self.uu(18);
        let bx = row.x;
        let by = row.y + (row.h as i32 - size as i32) / 2;
        self.check_mark(Rect::new(bx, by, size, size), checked, enabled, self.hovered(ctl));
        let face = self.face(Role::Body);
        let ty = row.y + (row.h as i32 - i32::from(face.line)) / 2;
        let ink = if enabled { P.ink } else { P.ink4 };
        self.text(Role::Body, bx + size as i32 + self.u(10), ty, label, ink);
        if self.focused(ctl) {
            self.focus_ring(Rect::new(bx, by, size, size), self.uu(4));
        }
    }

    /// Just the box.
    pub fn check_mark(&mut self, rect: Rect, checked: bool, enabled: bool, hover: bool) {
        let radius = self.uu(4);
        if checked {
            let alpha = if enabled { 255 } else { 110 };
            draw::rounded(self.s, rect, radius, if hover && enabled { P.acc2 } else { P.acc }, alpha);
            self.tick(rect, Color::rgb(0xFF, 0xFF, 0xFF));
        } else {
            draw::rounded(self.s, rect, radius, P.sunk.color, 255);
            let line = if hover && enabled { P.accline } else { P.line3 };
            draw::rounded_stroke(self.s, rect, radius, line.color, if enabled { line.alpha.max(60) } else { 30 });
        }
    }

    /// A text field.
    pub fn field(&mut self, rect: Rect, value: &str, masked: bool, ctl: Ctl, placeholder: &str) {
        self.hit(rect, ctl, true);
        let radius = self.uu(5);
        let focused = self.focused(ctl);
        draw::rounded(self.s, rect, radius, P.sunk.color, 255);
        let line = if focused { P.accline } else { P.line3 };
        draw::rounded_stroke(self.s, rect, radius, line.color, line.alpha.max(50));
        if focused {
            draw::blend_rect(self.s, Rect::new(rect.x + radius as i32, rect.bottom() - 2, rect.w - 2 * radius, 2), P.acc, 255);
        }
        let shown: String = if masked { value.chars().map(|_| '•').collect() } else { value.into() };
        let face = self.face(Role::Body);
        let ty = rect.y + (rect.h as i32 - i32::from(face.line)) / 2;
        let x = rect.x + self.u(10);
        let width = if shown.is_empty() {
            if !placeholder.is_empty() {
                self.text(Role::Body, x, ty, placeholder, P.ink6);
            }
            0
        } else {
            self.text(Role::Body, x, ty, &shown, P.ink)
        };
        if focused {
            self.fill(Rect::new(x + width as i32 + 1, ty + 1, self.uu(2).max(1), u32::from(face.line) - 2), P.ink);
        }
    }

    /// A closed drop-down list.
    pub fn dropdown(&mut self, rect: Rect, value: &str, ctl: Ctl) {
        self.hit(rect, ctl, true);
        let radius = self.uu(5);
        let hover = self.hovered(ctl);
        draw::rounded(self.s, rect, radius, if hover { P.btnhov.color } else { P.sunk.color }, 255);
        draw::rounded_stroke(self.s, rect, radius, P.line3.color, P.line3.alpha.max(50));
        let face = self.face(Role::Body);
        let ty = rect.y + (rect.h as i32 - i32::from(face.line)) / 2;
        self.text_clipped(Role::Body, rect.x + self.u(10), ty, value, rect.w.saturating_sub(self.uu(40)), P.ink);
        let _ = ty;
        self.chevron(rect.right() - self.u(18), rect.y + rect.h as i32 / 2, P.ink3);
        if self.focused(ctl) {
            self.focus_ring(rect, radius);
        }
    }

    /// The open list of a drop-down: `items` from `first`, `visible` rows.
    #[allow(clippy::too_many_arguments)]
    pub fn drop_list(&mut self, under: Rect, which: u8, items: &[String], selected: usize, first: usize, visible: usize) {
        let row = self.uu(28);
        let count = items.len().min(visible);
        let list = Rect::new(under.x, under.bottom() + self.u(4), under.w, row * count as u32 + self.uu(8));
        draw::shadow(self.s, list.translate(0, self.u(4)), self.uu(6), self.uu(14), P.shadow.color, P.shadow.alpha);
        draw::rounded(self.s, list, self.uu(6), P.panel.color, 255);
        draw::rounded_stroke(self.s, list, self.uu(6), P.line3.color, P.line3.alpha);
        let face = self.face(Role::Body);
        for (slot, index) in (first..items.len()).take(count).enumerate() {
            let r = Rect::new(list.x + self.u(4), list.y + self.u(4) + (slot as u32 * row) as i32, list.w - self.uu(8), row);
            let ctl = Ctl::DropItem(which, index as u16);
            self.hit(r, ctl, true);
            if index == selected {
                draw::rounded(self.s, r, self.uu(4), P.sel1.color, P.sel1.alpha);
            } else if self.hovered(ctl) {
                draw::rounded(self.s, r, self.uu(4), P.hover2.color, P.hover2.alpha);
            }
            let ty = r.y + (r.h as i32 - i32::from(face.line)) / 2;
            self.text(Role::Body, r.x + self.u(8), ty, &items[index], P.ink);
        }
        if items.len() > visible {
            // A thin scroll thumb on the right.
            let track = list.h.saturating_sub(self.uu(8));
            let thumb = (track * visible as u32 / items.len() as u32).max(self.uu(16));
            let top = (track - thumb) * first as u32 / (items.len() - visible).max(1) as u32;
            draw::rounded(self.s, Rect::new(list.right() - self.u(6), list.y + self.u(4) + top as i32, self.uu(3), thumb), 2, P.ink4, 160);
        }
    }

    /// A progress bar, `permille` of 1000.
    pub fn progress(&mut self, rect: Rect, permille: u32) {
        let radius = rect.h / 2;
        draw::rounded(self.s, rect, radius, P.sunk.color, 255);
        let filled = (u64::from(rect.w) * u64::from(permille.min(1000)) / 1000) as u32;
        if filled > 0 {
            draw::horizontal_gradient(self.s, Rect::new(rect.x, rect.y, filled.max(rect.h), rect.h), radius, P.acc2, P.acc, 255);
        }
    }

    /// The progress bar of the installation with a moving highlight (06.12):
    /// a light band sweeps over the filled part every ~2 s, and while the bar
    /// is nearly empty a marquee sweeps over the whole track, so the bar is
    /// alive even when the percent does not change. `frame` counts the
    /// heartbeat ticks (50 ms).
    pub fn progress_live(&mut self, rect: Rect, permille: u32, frame: u32) {
        self.progress(rect, permille);
        let radius = rect.h as i32 / 2;
        let filled = (u64::from(rect.w) * u64::from(permille.min(1000)) / 1000) as i32;
        let band = rect.h as i32 * 6;
        let travel = rect.w as i32 + band;
        let step = (travel / 40).max(2);
        let pos = rect.x - band + (frame as i32 * step) % travel;
        let sweep = |ui: &mut Self, from: i32, to: i32, color: Color, alpha: u8| {
            let x0 = pos.max(from);
            let x1 = (pos + band).min(to);
            if x1 > x0 {
                draw::blend_rect(ui.s, Rect::new(x0, rect.y, (x1 - x0) as u32, rect.h), color, alpha);
            }
        };
        if filled > radius * 4 {
            sweep(self, rect.x + radius, rect.x + filled - radius, Color::rgb(0xFF, 0xFF, 0xFF), 70);
        } else {
            sweep(self, rect.x + radius, rect.right() - radius, P.acc, 220);
        }
    }

    /// A coloured note box (warnings under the disk table).
    pub fn note(&mut self, rect: Rect, text: &str, warn: bool) -> i32 {
        let (bg, line, ink) = if warn { (P.warnbg, P.warnline, P.warn) } else { (P.acctint, P.accedge, P.acc_ink) };
        let face = self.face(Role::Body);
        let lines = wrap_lines(face, rect.w.saturating_sub(self.uu(44)), text);
        let h = (lines.len() as u32 * u32::from(face.line) + self.uu(16)).max(rect.h);
        let r = Rect::new(rect.x, rect.y, rect.w, h);
        draw::rounded(self.s, r, self.uu(6), bg.color, bg.alpha);
        draw::rounded_stroke(self.s, r, self.uu(6), line, 255);
        self.text(Role::Strong, r.x + self.u(12), r.y + self.u(8), if warn { "!" } else { "i" }, ink);
        for (i, row) in lines.iter().enumerate() {
            self.text(Role::Body, r.x + self.u(32), r.y + self.u(8) + i as i32 * i32::from(face.line), row, P.ink2);
        }
        h as i32
    }
}

/// Greedy word wrap; `\n` starts a new line, an empty line stays empty.
#[must_use]
pub fn wrap_lines(face: &Face, width: u32, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        // A bullet line keeps its continuation indented under the text.
        let indent = if paragraph.starts_with("• ") { "   " } else { "" };
        for word in paragraph.split(' ') {
            if word.is_empty() {
                continue;
            }
            let candidate = if line.is_empty() || line == indent { format!("{line}{word}") } else { format!("{line} {word}") };
            if face.width(&candidate) <= width || line.is_empty() || line == indent {
                line = candidate;
            } else {
                out.push(core::mem::take(&mut line));
                line = format!("{indent}{word}");
            }
        }
        out.push(line);
    }
    out
}

/// Size for people: "512 МБ", "6,4 ГБ" (decimal comma in Russian).
#[must_use]
pub fn size_text(bytes: u64, russian: bool) -> String {
    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;
    let (gb, mb, sep) = if russian { ("ГБ", "МБ", ",") } else { ("GB", "MB", ".") };
    if bytes >= GIB {
        format!("{}{sep}{} {gb}", bytes / GIB, (bytes % GIB) * 10 / GIB)
    } else if bytes >= MIB {
        format!("{} {mb}", bytes / MIB)
    } else if bytes > 0 {
        format!("{} {}", bytes.div_ceil(1024), if russian { "КБ" } else { "KB" })
    } else {
        format!("0 {mb}")
    }
}
