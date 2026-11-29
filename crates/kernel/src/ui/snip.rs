//! «Ножницы» (28.11, Roman: like Win+Shift+S in Windows 11).
//!
//! * **Win+Shift+S** - the desktop freezes (a picture of every monitor at
//!   the moment of the press, without the pointer) under a dark veil; at the
//!   top of the primary monitor a bar of modes: «Прямоугольник», «Окно»,
//!   «Весь экран», «Произвольная форма» and a cross (Esc does the same).
//!   - rectangle: drag a frame - inside it the picture is as it is, outside
//!     dimmed, its size in pixels beside it;
//!   - window: the window under the pointer lights up, a click takes it;
//!   - whole screen: the monitor under the pointer lights up, a click takes
//!     it;
//!   - free form: draw a closed shape; its bounding box is taken, what lies
//!     outside the shape is white (as Windows does).
//!   The mode is remembered for the next time, like Windows.
//! * **PrtScr** - the whole desktop (all monitors), **Alt+PrtScr** - the
//!   active window, **Win+PrtScr** - the whole desktop (Windows saves this one
//!   to a file; here every snip is saved, as Snipping Tool does).
//!
//! Every snip goes to the system clipboard as a PNG ([`super::clipboard`]:
//! `image/png`, `image/bmp` for Wayland and Wine) and is saved to
//! `~/Pictures/Screenshots/Снимок экрана YYYY-MM-DD HHMMSS.png`; a
//! notification with a miniature says «Снимок скопирован в буфер обмена»,
//! «Открыть» shows the file in «Фото».
//!
//! The overlay is a layer of the compositor (`Compositor::snip_*`): it
//! closes everything like the lock screen does, and the frozen picture is
//! drawn band by band from [`Snip::draw_back`]. Log lines `snip spot <name>
//! at X,Y WxH` (the bar's buttons) are for the test stand
//! (`Aim::Spot("snip:<name>")`).

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, Ordering};

use mini_ui::glyphicon::{self, Icon};
use mini_ui::paint::{self, Ctx};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Scale, Surface, draw, theme};

use super::compositor::Compositor;
use crate::kprintln;

/// How the snip is chosen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Rect,
    Window,
    Screen,
    Free,
}

impl Mode {
    const ALL: [Self; 4] = [Self::Rect, Self::Window, Self::Screen, Self::Free];

    const fn label(self) -> &'static str {
        match self {
            Self::Rect => "Прямоугольник",
            Self::Window => "Окно",
            Self::Screen => "Весь экран",
            Self::Free => "Произвольная форма",
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Rect => "rect",
            Self::Window => "window",
            Self::Screen => "screen",
            Self::Free => "free",
        }
    }
}

/// The mode of the last snip (Windows remembers it too).
static LAST_MODE: AtomicU8 = AtomicU8::new(0);

/// What the person chose.
pub enum Taken {
    /// A rectangle of the desktop.
    Area(Rect),
    /// A free shape: its bounding box and the outline.
    Shape(Rect, Vec<(i32, i32)>),
}

/// What a pointer event or a key did.
pub enum Outcome {
    Nothing,
    Take(Taken),
    Cancel,
}

/// The overlay.
pub struct Snip {
    /// The whole desktop (its rectangle starts at 0,0), frozen.
    frame: Surface,
    outputs: Vec<Rect>,
    windows: Vec<(Rect, String)>,
    mode: Mode,
    scale: Scale,
    primary: Rect,
    bar: Rect,
    bar_surface: Surface,
    /// The modes' buttons and the cross, in desktop coordinates.
    buttons: [Rect; 5],
    hot: Option<usize>,
    /// The pointer went down on the bar: the press is the bar's.
    bar_press: bool,
    down: bool,
    /// Window / screen mode: what lights up under the pointer.
    target: Option<Rect>,
    /// Rectangle mode: where the drag started and the frame now.
    anchor: Option<(i32, i32)>,
    sel: Option<Rect>,
    /// Free mode: the outline so far and its bounding box.
    path: Vec<(i32, i32)>,
    /// «1280 × 720» beside the frame.
    label: Option<(Surface, Rect)>,
    damage: Vec<Rect>,
}

impl Snip {
    /// The overlay over `frame` (the desktop as it was).
    #[must_use]
    pub fn new(frame: Surface, outputs: Vec<Rect>, primary: Rect, windows: Vec<(Rect, String)>, scale: Scale) -> Option<Self> {
        let mode = Mode::ALL[usize::from(LAST_MODE.load(Ordering::Relaxed)).min(3)];
        let mut snip = Self {
            frame,
            outputs,
            windows,
            mode,
            scale,
            primary,
            bar: Rect::new(0, 0, 0, 0),
            bar_surface: Surface::EMPTY,
            buttons: [Rect::new(0, 0, 0, 0); 5],
            hot: None,
            bar_press: false,
            down: false,
            target: None,
            anchor: None,
            sel: None,
            path: Vec::new(),
            label: None,
            damage: Vec::new(),
        };
        snip.build_bar()?;
        Some(snip)
    }

    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Damage since the last call.
    pub fn take_damage(&mut self) -> Vec<Rect> {
        core::mem::take(&mut self.damage)
    }

    fn px(&self, value: u32) -> u32 {
        self.scale.px(value)
    }

    fn whole(&self) -> Rect {
        self.frame.bounds()
    }

    /// Lay out and draw the bar of modes (top centre of the primary monitor).
    fn build_bar(&mut self) -> Option<()> {
        let ctx = Ctx::scaled(self.scale);
        let p = ctx.palette;
        let px = |value: u32| self.scale.px(value);
        let face = ctx.face(Role::Body);
        let pad = px(6);
        let bh = px(40);
        let mut widths = [0u32; 5];
        for (i, mode) in Mode::ALL.iter().enumerate() {
            widths[i] = px(12 + 18 + 8 + 12) + face.width(mode.label());
        }
        widths[4] = bh;
        let gap = px(4);
        let sep = px(13);
        let w = pad * 2 + widths.iter().sum::<u32>() + gap * 3 + sep;
        let h = bh + pad * 2;
        let x = self.primary.x + (self.primary.w as i32 - w as i32) / 2;
        let y = self.primary.y + px(16) as i32;
        self.bar = Rect::new(x, y, w, h);
        let mut cx = pad as i32;
        for i in 0..5 {
            if i == 4 {
                cx += sep as i32 - gap as i32;
            }
            self.buttons[i] = Rect::new(x + cx, y + pad as i32, widths[i], bh);
            cx += (widths[i] + gap) as i32;
        }
        let fill = p.tb1.over(p.tb2.color);
        let mut s = Surface::new(w, h, fill)?;
        let bounds = s.bounds();
        draw::rounded_stroke(&mut s, bounds, px(theme::R_WINDOW), p.line3.color, p.line3.alpha);
        let ctx = ctx.on(fill);
        for (i, button) in self.buttons.iter().enumerate() {
            let local = button.translate(-x, -y);
            let selected = i < 4 && Mode::ALL[i] == self.mode;
            let ink = if selected { Color::rgb(0xFF, 0xFF, 0xFF) } else { p.ink };
            if selected {
                draw::rounded(&mut s, local, px(theme::R_ROW), p.acc, 255);
            } else if self.hot == Some(i) {
                draw::rounded(&mut s, local, px(theme::R_ROW), p.ink, 28);
            }
            if i == 4 {
                let glyph = px(12);
                glyphicon::draw(&mut s, Icon::Close, local.x + (local.w as i32 - glyph as i32) / 2, local.y + (local.h as i32 - glyph as i32) / 2, glyph, p.ink, 255);
                continue;
            }
            let icon = Rect::new(local.x + px(12) as i32, local.y + (local.h as i32 - px(18) as i32) / 2, px(18), px(18));
            mode_icon(&mut s, Mode::ALL[i], icon, ink, self.scale);
            let tx = icon.right() + px(8) as i32;
            let under = if selected { p.acc } else { fill };
            paint::text(ctx.on(under), &mut s, Role::Body, tx, paint::baseline(ctx, Role::Body, local), Mode::ALL[i].label(), ink);
        }
        // The separator before the cross.
        let sx = self.buttons[4].x - x - (sep as i32 - gap as i32) / 2 - gap as i32;
        s.fill(Rect::new(sx, pad as i32 + px(8) as i32, 1, bh - px(16)), p.line3.color);
        self.bar_surface = s;
        Some(())
    }

    /// Log the bar's buttons for the stand.
    pub fn log_spots(&self) {
        for (i, button) in self.buttons.iter().enumerate() {
            let name = if i == 4 { "close" } else { Mode::ALL[i].key() };
            kprintln!("  snip        : snip spot {name} at {},{} {}x{}", button.x, button.y, button.w, button.h);
        }
    }

    /// Layers over the frozen desktop: the bar and the size label (surface,
    /// place, corner radius).
    #[must_use]
    pub fn layers(&self) -> Vec<(&Surface, Rect, u32)> {
        let mut out = Vec::new();
        if let Some((surface, rect)) = self.label.as_ref() {
            out.push((surface, *rect, self.px(4)));
        }
        out.push((&self.bar_surface, self.bar, self.px(theme::R_WINDOW)));
        out
    }

    /// What is shown undimmed.
    fn bright(&self) -> Option<Rect> {
        match self.mode {
            Mode::Rect => self.sel,
            Mode::Window | Mode::Screen => self.target,
            Mode::Free => None,
        }
    }

    /// The frozen desktop of one band, dimmed outside [`Self::bright`], the
    /// frame of the selection and the free outline.
    pub fn draw_back(&self, back: &mut Surface, band: Rect, dy: i32) {
        let part = band.intersect(&self.whole());
        if part.is_empty() {
            return;
        }
        let bright = self.bright().map(|r| r.intersect(&part));
        let (x0, x1) = (part.x as usize, part.right() as usize);
        for y in part.y..part.bottom() {
            let src = self.frame.row(y as u32);
            let dst = back.row_mut((y + dy) as u32);
            let (Some(src), Some(dst)) = (src.get(x0..x1), dst.get_mut(x0..x1)) else {
                continue;
            };
            match bright.filter(|b| !b.is_empty() && y >= b.y && y < b.bottom()) {
                Some(b) => {
                    let (bx0, bx1) = ((b.x as usize) - x0, (b.right() as usize) - x0);
                    for (i, (d, s)) in dst.iter_mut().zip(src).enumerate() {
                        *d = if i >= bx0 && i < bx1 { *s } else { dim(*s) };
                    }
                }
                None => {
                    for (d, s) in dst.iter_mut().zip(src) {
                        *d = dim(*s);
                    }
                }
            }
        }
        let white = Color::rgb(0xFF, 0xFF, 0xFF);
        let line = |back: &mut Surface, r: Rect, color: Color| {
            let r = r.intersect(&band);
            if !r.is_empty() {
                back.fill(r.translate(0, dy), color);
            }
        };
        if let Some(r) = self.bright() {
            let t = match self.mode {
                Mode::Rect => self.px(1).max(1),
                _ => self.px(3),
            };
            let color = if self.mode == Mode::Rect { white } else { theme::palette().acc };
            line(back, Rect::new(r.x, r.y, r.w, t), color);
            line(back, Rect::new(r.x, r.bottom() - t as i32, r.w, t), color);
            line(back, Rect::new(r.x, r.y, t, r.h), color);
            line(back, Rect::new(r.right() - t as i32, r.y, t, r.h), color);
        }
        if self.path.len() > 1 {
            let weight = 10 * self.px(2);
            let grow = self.px(3) as i32;
            for pair in self.path.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let seg = span(a, b, grow);
                if seg.intersect(&band).is_empty() {
                    continue;
                }
                draw::line(back, (a.0, a.1 + dy), (b.0, b.1 + dy), weight, white, 255);
            }
        }
    }

    fn damage_all(&mut self) {
        self.damage.push(self.whole());
    }

    fn damage_frame(&mut self, r: Option<Rect>) {
        if let Some(r) = r {
            let g = self.px(4) as i32;
            self.damage.push(Rect::new(r.x - g, r.y - g, r.w + 2 * g as u32, r.h + 2 * g as u32));
        }
    }

    fn set_label(&mut self) {
        if let Some((_, old)) = self.label.take() {
            self.damage_shadowed(old);
        }
        let Some(sel) = self.sel.filter(|_| self.mode == Mode::Rect) else {
            return;
        };
        let ctx = Ctx::scaled(self.scale);
        let text = alloc::format!("{} × {}", sel.w, sel.h);
        let face = ctx.face(Role::Caption);
        let (w, h) = (face.width(&text) + self.px(16), self.px(24));
        let fill = Color::rgb(0x20, 0x20, 0x24);
        let Some(mut s) = Surface::new(w, h, fill) else {
            return;
        };
        let b = s.bounds();
        paint::text_centered(ctx.on(fill), &mut s, Role::Caption, b, &text, Color::rgb(0xFF, 0xFF, 0xFF));
        // Under the frame's left edge; above it when there is no room below.
        let gap = self.px(6) as i32;
        let whole = self.whole();
        let mut y = sel.bottom() + gap;
        if y + h as i32 > whole.bottom() {
            y = (sel.y - gap - h as i32).max(whole.y);
        }
        let x = sel.x.clamp(whole.x, (whole.right() - w as i32).max(whole.x));
        let rect = Rect::new(x, y, w, h);
        self.damage_shadowed(rect);
        self.label = Some((s, rect));
    }

    fn damage_shadowed(&mut self, r: Rect) {
        let g = self.px(24) as i32;
        self.damage.push(Rect::new(r.x - g, r.y - g, r.w + 2 * g as u32, r.h + 2 * g as u32));
    }

    fn set_mode(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        LAST_MODE.store(Mode::ALL.iter().position(|m| *m == mode).unwrap_or(0) as u8, Ordering::Relaxed);
        self.sel = None;
        self.anchor = None;
        self.target = None;
        self.path.clear();
        self.label = None;
        let _ = self.build_bar();
        self.damage_all();
        kprintln!("  snip        : mode {}", mode.key());
    }

    /// Switch the mode from outside (the keyboard, the stand).
    pub fn choose(&mut self, mode: Mode) {
        self.set_mode(mode);
    }

    /// A key: Esc cancels.
    pub fn key(&mut self, code: crate::input::KeyCode) -> Outcome {
        use crate::input::KeyCode;
        match code {
            KeyCode::Escape => Outcome::Cancel,
            _ => Outcome::Nothing,
        }
    }

    /// The pointer at `x, y`, the left button `left`.
    pub fn pointer(&mut self, x: i32, y: i32, left: bool) -> Outcome {
        let pressed = left && !self.down;
        let released = !left && self.down;
        self.down = left;
        let x = x.clamp(0, self.whole().right() - 1);
        let y = y.clamp(0, self.whole().bottom() - 1);

        // The bar: hover, press, release on the same button.
        let over = self.buttons.iter().position(|b| b.contains(x, y));
        let busy = self.anchor.is_some() || (self.mode == Mode::Free && !self.path.is_empty() && self.down);
        if !busy && over != self.hot {
            self.hot = over;
            let _ = self.build_bar();
            self.damage.push(self.bar);
        }
        if pressed && self.bar.contains(x, y) {
            self.bar_press = true;
            return Outcome::Nothing;
        }
        if self.bar_press {
            if released {
                self.bar_press = false;
                match over {
                    Some(4) => return Outcome::Cancel,
                    Some(i) => self.set_mode(Mode::ALL[i]),
                    None => {}
                }
            }
            return Outcome::Nothing;
        }

        match self.mode {
            Mode::Rect => {
                if pressed {
                    self.anchor = Some((x, y));
                }
                if let Some((ax, ay)) = self.anchor {
                    let r = Rect::new(ax.min(x), ay.min(y), (ax - x).unsigned_abs() + 1, (ay - y).unsigned_abs() + 1);
                    if self.sel != Some(r) {
                        let old = self.sel;
                        let union = match old {
                            Some(old) => old.union(&r),
                            None => r,
                        };
                        self.sel = Some(r);
                        self.damage_frame(Some(union));
                        self.set_label();
                    }
                    if released {
                        self.anchor = None;
                        if r.w >= 2 && r.h >= 2 {
                            return Outcome::Take(Taken::Area(r));
                        }
                        let old = self.sel.take();
                        self.damage_frame(old);
                        self.set_label();
                    }
                }
            }
            Mode::Window | Mode::Screen => {
                let target = if self.mode == Mode::Window {
                    self.windows.iter().find(|(r, _)| r.contains(x, y)).map(|(r, _)| *r)
                } else {
                    self.outputs.iter().find(|r| r.contains(x, y)).copied()
                };
                if target != self.target {
                    let old = self.target;
                    self.target = target;
                    self.damage_frame(old);
                    self.damage_frame(target);
                }
                if released {
                    if let Some(r) = self.target {
                        if self.mode == Mode::Window {
                            if let Some((_, title)) = self.windows.iter().find(|(w, _)| *w == r) {
                                kprintln!("  snip        : window '{title}'");
                            }
                        }
                        return Outcome::Take(Taken::Area(r));
                    }
                }
            }
            Mode::Free => {
                if pressed {
                    self.path.clear();
                    self.path.push((x, y));
                } else if self.down && !self.path.is_empty() {
                    let last = *self.path.last().unwrap_or(&(x, y));
                    let step = self.px(2) as i32;
                    if (last.0 - x).abs() >= step || (last.1 - y).abs() >= step {
                        if self.path.try_reserve(1).is_ok() {
                            self.path.push((x, y));
                            self.damage.push(span(last, (x, y), self.px(4) as i32));
                        }
                    }
                }
                if released && !self.path.is_empty() {
                    let path = core::mem::take(&mut self.path);
                    let bbox = path_box(&path);
                    self.damage_frame(Some(bbox));
                    if path.len() >= 3 && bbox.w >= 4 && bbox.h >= 4 {
                        return Outcome::Take(Taken::Shape(bbox, path));
                    }
                }
            }
        }
        Outcome::Nothing
    }
}

/// Half brightness (the veil): both channel orders shift alike.
#[inline]
const fn dim(p: u32) -> u32 {
    (p & 0xFF00_0000) | ((p >> 1) & 0x007F_7F7F)
}

fn span(a: (i32, i32), b: (i32, i32), grow: i32) -> Rect {
    let (x0, x1) = (a.0.min(b.0) - grow, a.0.max(b.0) + grow);
    let (y0, y1) = (a.1.min(b.1) - grow, a.1.max(b.1) + grow);
    Rect::new(x0, y0, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32)
}

fn path_box(path: &[(i32, i32)]) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &(x, y) in path {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    Rect::new(x0, y0, (x1 - x0 + 1).max(1) as u32, (y1 - y0 + 1).max(1) as u32)
}

/// The mode's little picture on the bar.
fn mode_icon(s: &mut Surface, mode: Mode, r: Rect, ink: Color, scale: Scale) {
    let px = |v: u32| scale.px(v);
    let weight = 10 * px(1).max(1) + 4;
    match mode {
        Mode::Rect => {
            let b = Rect::new(r.x + px(1) as i32, r.y + px(3) as i32, r.w - px(2), r.h - px(6));
            draw::rounded_stroke(s, b, px(2), ink, 255);
            // The corner handle of a frame being dragged.
            s.fill(Rect::new(b.right() - px(4) as i32, b.bottom() - px(4) as i32, px(4), px(4)), ink);
        }
        Mode::Window => {
            let b = Rect::new(r.x + px(1) as i32, r.y + px(2) as i32, r.w - px(2), r.h - px(4));
            draw::rounded_stroke(s, b, px(2), ink, 255);
            s.fill(Rect::new(b.x, b.y, b.w, px(4)), ink);
        }
        Mode::Screen => glyphicon::draw(s, Icon::Display, r.x, r.y, r.w, ink, 255),
        Mode::Free => {
            let (cx, cy) = (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2);
            let k = |v: i32| scale.pxi(v);
            let pts = [(-7, -2), (-4, -7), (2, -6), (7, -3), (6, 3), (1, 5), (-3, 7), (-7, 3), (-7, -2)];
            for pair in pts.windows(2) {
                draw::line(s, (cx + k(pair[0].0), cy + k(pair[0].1)), (cx + k(pair[1].0), cy + k(pair[1].1)), weight, ink, 255);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The desktop side: start, input, finish
// ---------------------------------------------------------------------------

/// Win+Shift+S: freeze the desktop and show the overlay.
pub fn begin(desktop: &mut Compositor) {
    if desktop.snipping() {
        return;
    }
    THUMB_SCALE.store(desktop.scale().pct(), Ordering::Relaxed);
    let whole = desktop.desktop_rect();
    let started = crate::time::uptime_ms();
    let Some(frame) = desktop.grab(whole) else {
        kprintln!("  snip        : no memory for a picture of {}x{}", whole.w, whole.h);
        return;
    };
    let outputs: Vec<Rect> = desktop.output_rects().to_vec();
    let primary = desktop.primary_rect();
    let windows = desktop.snip_windows();
    let Some(snip) = Snip::new(frame, outputs, primary, windows, desktop.scale()) else {
        return;
    };
    let mode = snip.mode();
    snip.log_spots();
    desktop.snip_start(snip);
    desktop.set_pointer_shape(super::pointer::Shape::Arrow);
    desktop.present();
    kprintln!(
        "  snip        : overlay up, mode {}, desktop {}x{} frozen in {} ms",
        mode.key(),
        whole.w,
        whole.h,
        crate::time::uptime_ms().saturating_sub(started)
    );
}

/// A key while the overlay is up.
pub fn key(desktop: &mut Compositor, code: crate::input::KeyCode) {
    let outcome = desktop.snip_update(|snip| snip.key(code)).unwrap_or(Outcome::Nothing);
    settle(desktop, outcome);
}

/// The pointer while the overlay is up.
pub fn pointer(desktop: &mut Compositor, x: i32, y: i32, left: bool) {
    let outcome = desktop.snip_update(|snip| snip.pointer(x, y, left)).unwrap_or(Outcome::Nothing);
    settle(desktop, outcome);
}

/// Switch the mode of the open overlay (the shell's `snip mode ...`).
pub fn choose(desktop: &mut Compositor, mode: Mode) {
    desktop.snip_update(|snip| snip.choose(mode));
    desktop.present();
}

fn settle(desktop: &mut Compositor, outcome: Outcome) {
    match outcome {
        Outcome::Nothing => desktop.present(),
        Outcome::Cancel => {
            desktop.snip_end();
            desktop.present();
            kprintln!("  snip        : cancelled");
        }
        Outcome::Take(taken) => {
            let Some(snip) = desktop.snip_end() else {
                return;
            };
            desktop.present();
            let mode = snip.mode();
            let frame = snip.frame;
            let (area, shape) = match taken {
                Taken::Area(r) => (r, None),
                Taken::Shape(r, path) => (r, Some(path)),
            };
            let area = area.intersect(&frame.bounds());
            let Some(mut picture) = crop(&frame, area) else {
                kprintln!("  snip        : no memory for {}x{}", area.w, area.h);
                return;
            };
            drop(frame);
            if let Some(path) = shape {
                mask_outside(&mut picture, area, &path);
            }
            deliver(picture, area, mode.key());
        }
    }
}

/// PrtScr (the whole desktop), Alt+PrtScr (the active window), Win+PrtScr
/// (the whole desktop, "to a file" - every snip is saved anyway).
pub fn print_screen(desktop: &mut Compositor, window: bool, to_file: bool) {
    if desktop.snipping() {
        return;
    }
    THUMB_SCALE.store(desktop.scale().pct(), Ordering::Relaxed);
    let whole = desktop.desktop_rect();
    let area = if window {
        match desktop.focused_app().and_then(|app| desktop.find(app)).map(|w| w.rect.intersect(&whole)) {
            Some(rect) if !rect.is_empty() => rect,
            _ => whole,
        }
    } else {
        whole
    };
    let Some(picture) = desktop.grab(area) else {
        kprintln!("  snip        : no memory for a picture of {}x{}", area.w, area.h);
        return;
    };
    let how = match (window, to_file) {
        (true, _) => "alt-prtscr",
        (_, true) => "win-prtscr",
        _ => "prtscr",
    };
    deliver(picture, area, how);
}

/// A piece of the frozen desktop.
fn crop(frame: &Surface, area: Rect) -> Option<Surface> {
    if area.is_empty() {
        return None;
    }
    let mut out = Surface::new(area.w, area.h, Color::rgb(0, 0, 0))?;
    out.blit_from(frame, (0, 0), area);
    Some(out)
}

/// White outside the free outline (`path` in desktop coordinates, `area` -
/// its box), even-odd rule on every row's centre.
fn mask_outside(picture: &mut Surface, area: Rect, path: &[(i32, i32)]) {
    let white = Color::rgb(0xFF, 0xFF, 0xFF).pixel();
    let n = path.len();
    let mut xs: Vec<i32> = Vec::new();
    for row in 0..area.h {
        let yc = area.y as i64 * 2 + row as i64 * 2 + 1; // doubled: y + 0.5
        xs.clear();
        for i in 0..n {
            let (a, b) = (path[i], path[(i + 1) % n]);
            let (ay, by) = (i64::from(a.1) * 2, i64::from(b.1) * 2);
            if (ay <= yc) != (by <= yc) {
                // x where the edge crosses yc.
                let x = i64::from(a.0) + (yc - ay) * i64::from(b.0 - a.0) / (by - ay);
                xs.push(x as i32);
            }
        }
        xs.sort_unstable();
        let line = picture.row_mut(row);
        let mut inside_ranges = xs.chunks_exact(2).map(|p| (p[0] - area.x, p[1] - area.x));
        let mut next = inside_ranges.next();
        for (i, pixel) in line.iter_mut().enumerate() {
            let x = i as i32;
            while let Some((_, end)) = next {
                if x > end {
                    next = inside_ranges.next();
                } else {
                    break;
                }
            }
            let inside = next.is_some_and(|(start, end)| x >= start && x <= end);
            if !inside {
                *pixel = white;
            }
        }
    }
}

/// PNG of a picture of the desktop.
fn encode(picture: &Surface) -> Option<Vec<u8>> {
    let (w, h) = (picture.width(), picture.height());
    super::png::encode(w, h, 3, |y, out| {
        for (px, rgb) in picture.row(y).iter().zip(out.chunks_exact_mut(3)) {
            let c = Color::from_pixel(*px);
            rgb[0] = c.r;
            rgb[1] = c.g;
            rgb[2] = c.b;
        }
    })
}

/// A snip waiting for the encoder.
struct Job {
    picture: Surface,
    area: Rect,
    how: &'static str,
}

/// An encoded snip waiting for its notification: the miniature and where
/// the file went.
struct Done {
    thumb: Surface,
    saved: Result<String, String>,
}

/// Snips for the encoder task, oldest first.
static JOBS: crate::sync::SpinLock<Vec<Job>> = crate::sync::SpinLock::new(Vec::new());
/// Notifications to show (the desktop's tick).
static DONE: crate::sync::SpinLock<Vec<Done>> = crate::sync::SpinLock::new(Vec::new());
/// The encoder task runs (set and cleared under [`JOBS`]'s lock).
static WORKER: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// The desktop's scale for the miniature (the task has no desktop).
static THUMB_SCALE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(100);

/// To the clipboard, to `~/Pictures/Screenshots`, and the notification. The
/// PNG is made by a task of its own: a whole desktop of 5120x1440 takes
/// about a second, and the desktop must not stand still for it (the overlay
/// is already gone). Without a task (none can be made) - here.
fn deliver(picture: Surface, area: Rect, how: &'static str) {
    let job = Job { picture, area, how };
    let mut jobs = JOBS.lock();
    if jobs.try_reserve(1).is_err() {
        drop(jobs);
        work(job);
        return;
    }
    jobs.push(job);
    if !WORKER.swap(true, Ordering::AcqRel) && crate::sched::spawn("snip-encode", worker).is_err() {
        WORKER.store(false, Ordering::Release);
        let job = jobs.pop();
        drop(jobs);
        if let Some(job) = job {
            work(job);
        }
    }
}

fn worker() {
    loop {
        let job = {
            let mut jobs = JOBS.lock();
            if jobs.is_empty() {
                WORKER.store(false, Ordering::Release);
                return;
            }
            jobs.remove(0)
        };
        work(job);
    }
}

/// Encode, put on the clipboard, save, queue the notification.
fn work(job: Job) {
    let Job { picture, area, how } = job;
    let started = crate::time::uptime_ms();
    let Some(png) = encode(&picture) else {
        kprintln!("  snip        : cannot encode {}x{} (out of memory)", area.w, area.h);
        return;
    };
    let took = crate::time::uptime_ms().saturating_sub(started);
    let bytes = png.len();
    let saved = save(&png);
    super::clipboard::set_image(png, Some((area.x, area.y, area.w, area.h)));
    kprintln!("  snip        : {how} {}x{} at {},{} -> clipboard, {bytes} bytes PNG in {took} ms", area.w, area.h, area.x, area.y);
    match &saved {
        Ok(path) => kprintln!("  snip        : saved {path}"),
        Err(err) => kprintln!("  snip        : not saved: {err}"),
    }
    let scale = Scale::percent(THUMB_SCALE.load(Ordering::Relaxed));
    let Some(thumb) = thumbnail(&picture, scale.px(112), scale.px(72)) else {
        return;
    };
    drop(picture);
    let mut done = DONE.lock();
    if done.try_reserve(1).is_ok() {
        done.push(Done { thumb, saved });
    }
}

/// The desktop's tick: notifications of encoded snips.
pub fn tick(desktop: &mut Compositor) {
    THUMB_SCALE.store(desktop.scale().pct(), Ordering::Relaxed);
    let done = core::mem::take(&mut *DONE.lock());
    for snip in done {
        notify(desktop, &snip.thumb, snip.saved);
    }
}

/// `~/Pictures/Screenshots/Снимок экрана YYYY-MM-DD HHMMSS.png`, a number
/// added when the name is taken.
fn save(png: &[u8]) -> Result<String, String> {
    let dir = alloc::format!("{}/Pictures/Screenshots", super::context::home_dir());
    super::context::ensure_dir(&dir)?;
    let stem = match crate::time::now_local() {
        Some(t) => alloc::format!("Снимок экрана {:04}-{:02}-{:02} {:02}{:02}{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second),
        None => alloc::format!("Снимок экрана {}", crate::time::uptime_ms() / 1000),
    };
    let cred = crate::user::session::credentials();
    for attempt in 1..=100u32 {
        let path = if attempt == 1 { alloc::format!("{dir}/{stem}.png") } else { alloc::format!("{dir}/{stem} ({attempt}).png") };
        if crate::fs::resolve_as(cred, &path, crate::vfs::perm::Access::NONE).is_some_and(|r| r.is_ok()) {
            continue;
        }
        let node = match crate::fs::create_as(cred, &path, 0o644) {
            Some(Ok(node)) => node,
            Some(Err(err)) => return Err(alloc::format!("{err}")),
            None => return Err(String::from("no filesystem is mounted")),
        };
        return node.write_at(0, png).map(|_| path).map_err(|err| alloc::format!("{err}"));
    }
    Err(String::from("too many snips this second"))
}

/// «Снимок скопирован в буфер обмена» with a miniature.
fn notify(desktop: &mut Compositor, thumb: &Surface, saved: Result<String, String>) {
    let scale = desktop.scale();
    let (text, start) = match &saved {
        Ok(path) => (
            String::from("Сохранён в папке «Снимки экрана»"),
            super::openwith::line("/bin/photos", path),
        ),
        Err(_) => (String::from("Файл не сохранён"), String::new()),
    };
    let (area, panel_top) = desktop.toast_place();
    let open = if saved.is_ok() { "Открыть" } else { "OK" };
    if let Some(toast) = super::toast::Toast::picture("Ножницы", "Снимок скопирован в буфер обмена", &text, open, thumb, start, area, panel_top, scale) {
        desktop.show_toast(toast);
        desktop.present();
        kprintln!("  desktop     : notification 'Снимок скопирован в буфер обмена'");
    }
}

/// `picture` shrunk into `max_w` x `max_h` (box average), aspect kept.
fn thumbnail(picture: &Surface, max_w: u32, max_h: u32) -> Option<Surface> {
    let (w, h) = (picture.width().max(1), picture.height().max(1));
    let (tw, th) = if u64::from(w) * u64::from(max_h) > u64::from(h) * u64::from(max_w) {
        (max_w, ((u64::from(h) * u64::from(max_w) / u64::from(w)) as u32).max(1))
    } else {
        (((u64::from(w) * u64::from(max_h) / u64::from(h)) as u32).max(1), max_h)
    };
    let (tw, th) = (tw.min(w), th.min(h));
    let mut out = Surface::new(tw, th, Color::rgb(0, 0, 0))?;
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            // At most 8x8 samples a cell: a 5120-wide desktop into 112.
            let sy = ((y1 - y0) / 8).max(1);
            let sx = ((x1 - x0) / 8).max(1);
            let mut y = y0;
            while y < y1 {
                let row = picture.row(y);
                let mut x = x0;
                while x < x1 {
                    let c = Color::from_pixel(row[x as usize]);
                    r += u32::from(c.r);
                    g += u32::from(c.g);
                    b += u32::from(c.b);
                    n += 1;
                    x += sx;
                }
                y += sy;
            }
            let n = n.max(1);
            out.put(tx, ty, Color::rgb((r / n) as u8, (g / n) as u8, (b / n) as u8).pixel());
        }
    }
    Some(out)
}

/// `clip check` of the stand: the clipboard's image decoded and compared,
/// pixel by pixel, with the same place of the live desktop (nothing must
/// have moved since the snip). Returns a line for the serial console.
#[must_use]
pub fn check(desktop: &Compositor) -> String {
    let Some(png) = super::clipboard::image_png() else {
        return String::from("clip check: no image on the clipboard");
    };
    let picture = match super::png::decode(&png) {
        Ok(picture) => picture,
        Err(err) => return alloc::format!("clip check: PNG does not decode: {err}"),
    };
    let Some((x, y, w, h)) = super::clipboard::image_origin() else {
        return alloc::format!("clip check: image {}x{} decodes, origin unknown", picture.width, picture.height);
    };
    if (w, h) != (picture.width, picture.height) {
        return alloc::format!("clip check: image {}x{} but the snip was {w}x{h}", picture.width, picture.height);
    }
    let Some(live) = desktop.grab(Rect::new(x, y, w, h)) else {
        return String::from("clip check: no memory for the desktop");
    };
    let (mut same, mut differ, mut white) = (0u64, 0u64, 0u64);
    for row in 0..h {
        let line = live.row(row);
        for col in 0..w {
            let c = Color::from_pixel(line[col as usize]);
            let (r, g, b, _) = picture.get(col, row).unwrap_or((0, 0, 0, 0));
            if (c.r, c.g, c.b) == (r, g, b) {
                same += 1;
            } else if (r, g, b) == (255, 255, 255) {
                white += 1;
            } else {
                differ += 1;
            }
        }
    }
    let total = u64::from(w) * u64::from(h);
    alloc::format!(
        "clip check: image {w}x{h} at {x},{y}, {} bytes PNG: same {same} of {total}, same-percent {}, masked white {white}, differ {differ}",
        png.len(),
        (same + white) * 100 / total.max(1)
    )
}

/// The serial console (`snip`, `clip check`): `begin`, `mode <rect|window|
/// screen|free>`, `cancel`, `prtscr`, `alt-prtscr`, `win-prtscr`, `check`.
/// Returns what to print.
#[must_use]
pub fn shell(argument: &str) -> String {
    let argument = String::from(argument.trim());
    super::with_desktop_waiting(|desktop| {
        let mut words = argument.split_whitespace();
        match (words.next().unwrap_or("begin"), words.next()) {
            ("begin", _) => {
                begin(desktop);
                String::from(if desktop.snipping() { "snip: overlay up" } else { "snip: overlay did not open" })
            }
            ("mode", Some(name)) => match Mode::ALL.iter().find(|mode| mode.key() == name) {
                Some(&mode) if desktop.snipping() => {
                    choose(desktop, mode);
                    alloc::format!("snip: mode {name}")
                }
                Some(_) => String::from("snip: no overlay"),
                None => String::from("snip: modes are rect, window, screen, free"),
            },
            ("cancel", _) => {
                settle(desktop, Outcome::Cancel);
                String::from("snip: done")
            }
            ("prtscr", _) => {
                print_screen(desktop, false, false);
                String::from("snip: done")
            }
            ("alt-prtscr", _) => {
                print_screen(desktop, true, false);
                String::from("snip: done")
            }
            ("win-prtscr", _) => {
                print_screen(desktop, false, true);
                String::from("snip: done")
            }
            ("check", _) => check(desktop),
            _ => String::from("usage: snip [begin | mode rect|window|screen|free | cancel | prtscr | alt-prtscr | win-prtscr | check]"),
        }
    })
    .unwrap_or_else(|| String::from("snip: the desktop is busy or absent"))
}
