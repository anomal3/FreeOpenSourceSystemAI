//! «Завершение работы» / «Перезагрузка» (24.11; заново 23.12): the desktop
//! dims on every monitor and a calm card stands in the middle of the main one
//! - what is going on, a running ring, and, when a program does not close,
//! its name, a countdown and the buttons «Отменить» / «Завершить
//! принудительно».
//!
//! # Who draws
//!
//! A task of its own ([`task`]), sixty times a second, and it does nothing
//! else. Before 23.12 the frames were drawn by the task that shuts the
//! machine down, between its other steps: while it waited for the lock of a
//! program writing to the disk or for the volumes to be flushed, the picture
//! stood still - a person saw a frozen machine (Roman, 0.9.1425). Now
//! `power::graceful` only says what to show ([`say`], [`block`]), and the
//! frames touch no volume and no program.
//!
//! The same task takes the keyboard and the mouse while the screen is up (the
//! shell's loop leaves them, see [`up`]): the pointer and the buttons answer
//! whatever the shell or a volume is doing.
//!
//! # What a frame costs
//!
//! Under the card lies a picture of the desktop taken once and dimmed once,
//! so a frame is the ring - a few thousand points. The whole screen is drawn
//! only while it dims (a fifth of a second), and on a machine that takes long
//! for a full frame it dims in one step.
//!
//! No floating point in the kernel: the circle is a table of 64 points
//! (cos, sin × 1024) with the points between them interpolated.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

use mini_ui::paint::{self, Ctx, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Surface, draw, theme};

use crate::input::{Buttons, KeyCode, KeyEvent, PointerEvent};
use crate::sync::SpinLock;

/// The circle: 64 points from the top clockwise, ×1024.
const CIRCLE: [(i32, i32); 64] = [
    (0, -1024), (100, -1019), (200, -1004), (297, -980), (392, -946), (483, -903), (569, -851), (650, -792), (724, -724), (792, -650), (851, -569),
    (903, -483), (946, -392), (980, -297), (1004, -200), (1019, -100), (1024, 0), (1019, 100), (1004, 200), (980, 297), (946, 392), (903, 483),
    (851, 569), (792, 650), (724, 724), (650, 792), (569, 851), (483, 903), (392, 946), (297, 980), (200, 1004), (100, 1019), (0, 1024),
    (-100, 1019), (-200, 1004), (-297, 980), (-392, 946), (-483, 903), (-569, 851), (-650, 792), (-724, 724), (-792, 650), (-851, 569),
    (-903, 483), (-946, 392), (-980, 297), (-1004, 200), (-1019, 100), (-1024, 0), (-1019, -100), (-1004, -200), (-980, -297), (-946, -392),
    (-903, -483), (-851, -569), (-792, -650), (-724, -724), (-650, -792), (-569, -851), (-483, -903), (-392, -946), (-297, -980), (-200, -1004),
    (-100, -1019),
];

// ── Pace: how evenly the frames come ─────────────────────────────────────────

/// How evenly the frames of the ending screen come (23.12): the intervals
/// between them, by stage, into the log - `shutdown-busy` checks the numbers.
pub struct Pace {
    stage: &'static str,
    began_ns: u64,
    last_ns: u64,
    frames: u32,
    worst_ns: u64,
    late: u32,
    /// What drawing the frames took.
    spent_ns: u64,
    /// Keys and mouse reports taken and the longest one waited, ms.
    inputs: u32,
    answer_ms: u64,
    /// Intervals by whole ms, the last bucket - everything longer.
    by_ms: [u32; 129],
}

impl Pace {
    const fn new(stage: &'static str, now: u64) -> Self {
        Self { stage, began_ns: now, last_ns: now, frames: 0, worst_ns: 0, late: 0, spent_ns: 0, inputs: 0, answer_ms: 0, by_ms: [0; 129] }
    }

    fn add(&mut self, now: u64) {
        let gap = now.saturating_sub(self.last_ns);
        self.last_ns = now;
        self.worst_ns = self.worst_ns.max(gap);
        self.late += u32::from(gap > LATE_NS);
        self.by_ms[((gap / 1_000_000) as usize).min(128)] += 1;
    }
}

static PACE: SpinLock<Pace> = SpinLock::new(Pace::new("", 0));

/// An interval longer than this is a visible jerk (two frames of 60 Hz lost).
const LATE_NS: u64 = 50_000_000;

/// A frame of the ending screen, begun at `began`, is on the monitors.
fn note_frame(began: u64) {
    let now = crate::time::uptime_ns();
    let mut pace = PACE.lock();
    pace.spent_ns += now.saturating_sub(began);
    pace.add(now);
    pace.frames += 1;
}

fn note_input(waited_ms: u64) {
    let mut pace = PACE.lock();
    pace.inputs += 1;
    pace.answer_ms = pace.answer_ms.max(waited_ms);
}

/// The next stage of the shutdown begins: the numbers of the last one go to
/// the log (`""` - the end).
pub fn stage(name: &'static str) {
    if !up() {
        return;
    }
    let now = crate::time::uptime_ns();
    let mut pace = core::mem::replace(&mut *PACE.lock(), Pace::new(name, now));
    if pace.stage.is_empty() {
        return;
    }
    // The tail with no frame counts: a frozen screen is a long interval.
    pace.add(now);
    let count: u32 = pace.by_ms.iter().sum();
    let mut seen = 0;
    let p95 = pace.by_ms.iter().position(|n| {
        seen += n;
        seen * 100 >= count * 95
    });
    let spent = now.saturating_sub(pace.began_ns) / 1_000_000;
    crate::kprintln!(
        "  ending      : {}: {} frames in {spent} ms, every {} ms, 95% within {} ms, worst {} ms, {} late, a frame takes {} us",
        pace.stage,
        pace.frames,
        spent / u64::from(pace.frames.max(1)),
        p95.unwrap_or(128),
        pace.worst_ns / 1_000_000,
        pace.late,
        pace.spent_ns / 1000 / u64::from(pace.frames.max(1))
    );
    if pace.inputs > 0 {
        crate::kprintln!("  ending      : {}: {} key and mouse report(s), the longest wait {} ms", pace.stage, pace.inputs, pace.answer_ms);
    }
}

// ── What to show ─────────────────────────────────────────────────────────────

/// A program window the shutdown waits for.
#[derive(Clone)]
pub struct Program {
    pub task: u32,
    /// The title of its window.
    pub name: String,
    pub state: State,
}

/// Why a program is still there, as far as the desktop knows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// It read the request to close and has not gone: asks or saves.
    Busy,
    /// The same, and its title carries the mark «●»: there are changes.
    Unsaved,
    /// It has not even read the request.
    Hung,
}

/// What the card says.
#[derive(Clone, PartialEq, Eq)]
struct Face {
    note: String,
    /// Per cent of a long step (the update being written).
    percent: Option<u32>,
    /// Programs that do not close: the name and why.
    blocked: Vec<(String, State)>,
    /// Seconds to the end without an answer.
    left: u64,
}

impl Face {
    const NONE: Self = Self { note: String::new(), percent: None, blocked: Vec::new(), left: 0 };

    /// Differs by more than a running number: the card fades over.
    fn other(&self, new: &Self) -> bool {
        self.blocked != new.blocked || self.percent.is_some() != new.percent.is_some() || (self.note != new.note && new.percent.is_none())
    }
}

static WANTED: SpinLock<Face> = SpinLock::new(Face::NONE);
static WANTED_SEQ: AtomicU32 = AtomicU32::new(0);
/// The screen is up: input and frames belong to [`task`].
static UP: AtomicBool = AtomicBool::new(false);
/// [`task`] draws; off just before the power goes ([`hold`]).
static DRAWING: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The answer of the person: none yet, «Отменить», «Завершить принудительно».
static ANSWER: AtomicU8 = AtomicU8::new(0);
const CANCEL: u8 = 1;
const FORCE: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Cancel,
    Force,
}

/// Is the ending screen up (no lock: the shell asks before every event).
#[must_use]
pub fn up() -> bool {
    UP.load(Ordering::Relaxed)
}

fn want(face: Face) {
    let mut wanted = WANTED.lock();
    if *wanted != face {
        *wanted = face;
        WANTED_SEQ.fetch_add(1, Ordering::Release);
    }
}

/// Say under the title what is being done; `percent` - with a bar.
pub fn say(note: &str, percent: Option<u32>) {
    want(Face { note: String::from(note), percent, blocked: Vec::new(), left: 0 });
}

/// These programs do not close; without an answer the machine goes down in
/// `left` seconds.
pub fn block(programs: &[Program], left: u64) {
    want(Face { note: String::new(), percent: None, blocked: programs.iter().map(|p| (p.name.clone(), p.state)).collect(), left });
}

/// What the person answered, once.
pub fn answer() -> Option<Answer> {
    match ANSWER.swap(0, Ordering::AcqRel) {
        CANCEL => Some(Answer::Cancel),
        FORCE => Some(Answer::Force),
        _ => None,
    }
}

/// The screen is on the desktop: draw it from now on. Called without the
/// desktop's lock.
pub fn start() {
    ANSWER.store(0, Ordering::Release);
    if !UP.swap(true, Ordering::AcqRel) {
        SHOWN_MS.store(crate::time::uptime_ms(), Ordering::Release);
    }
    DRAWING.store(true, Ordering::Release);
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    match crate::sched::spawn_daemon("ending", task) {
        Ok(id) => {
            // A frame is late by a slice of whatever else computes otherwise.
            if let Some((slot, _)) = crate::sched::lookup(id) {
                crate::sched::prio::set_nice(slot, -15);
            }
        }
        Err(err) => {
            RUNNING.store(false, Ordering::Release);
            crate::kprintln!("  ending      : the screen will not move: {err}");
        }
    }
}

/// The screen goes away (cancelled).
pub fn stop() {
    DRAWING.store(false, Ordering::Release);
    UP.store(false, Ordering::Release);
    want(Face::NONE);
}

/// No more frames: the processors are about to stop, and one of them must
/// not stop in the middle of a frame with the desktop in its hands.
pub fn hold() {
    if !up() {
        return;
    }
    // Nothing to wait for - and still the screen is not a flash: it appears
    // to the end.
    while crate::time::uptime_ms().saturating_sub(SHOWN_MS.load(Ordering::Acquire)) < SHOWN_LEAST_MS {
        crate::sched::sleep_ms(5);
    }
    DRAWING.store(false, Ordering::Release);
    let deadline = crate::time::uptime_ms() + 300;
    while RUNNING.load(Ordering::Acquire) && crate::time::uptime_ms() < deadline {
        crate::sched::sleep_ms(2);
    }
}

/// When the screen came up, and how long it stands at least.
static SHOWN_MS: AtomicU64 = AtomicU64::new(0);
const SHOWN_LEAST_MS: u64 = 500;

/// Time between frames, and with animations turned off.
const FRAME_NS: u64 = 16_000_000;
const STILL_NS: u64 = 500_000_000;

/// Draws the ending screen and answers the keyboard and the mouse.
fn task() {
    let mut points: Vec<PointerEvent> = Vec::new();
    let mut keys: Vec<KeyEvent> = Vec::new();
    let mut next = crate::time::uptime_ns();
    loop {
        while DRAWING.load(Ordering::Acquire) {
            let began = crate::time::uptime_ns();
            while points.len() < 64 {
                let next = if theme::is_mobile() { crate::input::next_pointer() } else { crate::input::next_pointer_merged() };
                let Some(event) = next else { break };
                points.push(event);
            }
            while keys.len() < 64 {
                let Some(event) = crate::input::next_event() else { break };
                keys.push(event);
            }
            let some = !points.is_empty() || !keys.is_empty();
            let drawn = super::with_desktop(|desktop| {
                for event in points.drain(..) {
                    note_input(crate::time::uptime_ms().saturating_sub(event.at_ms));
                    desktop.ending_pointer(event);
                }
                for event in keys.drain(..) {
                    note_input(0);
                    if event.pressed {
                        desktop.ending_key(event.code);
                    }
                }
                let moved = desktop.ending_step(crate::time::uptime_ns());
                if moved || some {
                    desktop.present();
                }
                moved
            });
            match drawn {
                Some(true) => note_frame(began),
                Some(false) => {}
                // Somebody else has the desktop for this moment.
                None => {
                    crate::sched::sleep_ms(1);
                    continue;
                }
            }
            // The frames keep step with the clock, not with each other: what
            // one frame took longer, the next wait is shorter.
            let now = crate::time::uptime_ns();
            next = (next + FRAME_NS).max(now + 1_000_000).min(now + FRAME_NS);
            if crate::sched::hrsleep::enabled() {
                crate::sched::hrsleep::sleep_until_ns(next, 0, 0, || false);
            } else {
                crate::sched::sleep_ms((next - now) / 1_000_000);
            }
        }
        RUNNING.store(false, Ordering::Release);
        // Asked again while this one was on its way out.
        if !DRAWING.load(Ordering::Acquire) || RUNNING.swap(true, Ordering::AcqRel) {
            return;
        }
    }
}

// ── The card ─────────────────────────────────────────────────────────────────

/// «Целиком» for the fractions here.
const ONE: i64 = 1024;
const APPEAR_NS: u64 = 220_000_000;
const CHANGE_NS: u64 = 180_000_000;
/// A full frame dearer than this - the desktop dims in one step.
const FADE_BUDGET_NS: u64 = 25_000_000;

/// Sizes at scale 1.
const CARD_W: u32 = 460;
const PAD: u32 = 24;
const RING: u32 = 32;
const CALM_H: u32 = 104;
const ROW_H: u32 = 46;
const MAX_ROWS: usize = 4;

pub struct Screen {
    restart: bool,
    scale: mini_ui::Scale,
    /// Animations are off («Параметры», «Экономия энергии»): nothing slides
    /// or fades, the ring steps twice a second.
    still: bool,
    fade: bool,
    /// The clock runs from the first frame: the picture of the desktop taken
    /// before it must not eat the beginning.
    started_ns: u64,
    /// The desktop as it was, and where it lay; dimmed for good once `baked`.
    under: Option<Surface>,
    area: Rect,
    baked: bool,
    primary: Rect,
    face: Face,
    seq: u32,
    /// The card as it is and as it was before the last change.
    art: Surface,
    old: Option<Surface>,
    changed_ns: u64,
    from_h: u32,
    /// Where the card stands now and how far it has appeared, `0..=ONE`.
    shown: Rect,
    seen: i64,
    /// Coverage of the rounded corner, `radius × radius`, the top left one.
    corner: Vec<u8>,
    radius: u32,
    ring_step: u64,
    buttons: [Rect; 2],
    hover: Option<usize>,
    pressed: Option<usize>,
    focus: usize,
    down: bool,
    spots: bool,
    dirty: bool,
    damage: Vec<Rect>,
}

/// Cubic deceleration, as of the notification centre.
fn ease_out(t: i64) -> i64 {
    let left = ONE - t.clamp(0, ONE);
    ONE - left * left * left / (ONE * ONE)
}

fn ease(t: i64) -> i64 {
    let t = t.clamp(0, ONE);
    t * t * (3 * ONE - 2 * t) / (ONE * ONE)
}

fn part(now: u64, from: u64, whole: u64) -> i64 {
    (now.saturating_sub(from).min(whole) as i64 * ONE) / whole as i64
}

/// `keep` of 256 of every channel of a point.
#[inline]
fn dim(point: u32, keep: u32) -> u32 {
    0xFF00_0000 | (((point & 0x00FF_00FF) * keep >> 8) & 0x00FF_00FF) | (((point >> 8) & 0xFF) * keep & 0xFF00)
}

/// `a` of 256 of `over`, the rest - of `under`.
#[inline]
fn mix(over: u32, under: u32, a: u32) -> u32 {
    let keep = 256 - a;
    0xFF00_0000
        | (((over & 0x00FF_00FF) * a + (under & 0x00FF_00FF) * keep) >> 8 & 0x00FF_00FF)
        | (((over >> 8) & 0xFF) * a + ((under >> 8) & 0xFF) * keep) & 0xFF00
}

fn copy_of(surface: &Surface) -> Option<Surface> {
    let mut copy = Surface::new(surface.width(), surface.height(), Color::rgb(0, 0, 0))?;
    copy.blit_from(surface, (0, 0), surface.bounds());
    Some(copy)
}

/// The desktop keeps this much of its light: less in the dark theme.
fn keep() -> i64 {
    if theme::is_dark() { 100 } else { 140 }
}

/// The card's own colour.
fn paper() -> Color {
    theme::window_bg()
}

impl Screen {
    /// `under` - the picture of the desktop (`area`); none - a plain ground.
    #[must_use]
    pub fn new(restart: bool, scale: mini_ui::Scale, primary: Rect, under: Option<Surface>, area: Rect) -> Option<Self> {
        let still = !super::animations_enabled() || crate::power::saving();
        let fade = !still && under.is_some() && super::animations_allowed() && super::SCREEN_FRAME_NS.load(Ordering::Relaxed) <= FADE_BUDGET_NS;
        let radius = super::look::corner(theme::R_WINDOW * scale);
        let mut screen = Self {
            restart,
            scale,
            still,
            fade,
            started_ns: 0,
            under,
            area,
            baked: false,
            primary,
            face: WANTED.lock().clone(),
            seq: WANTED_SEQ.load(Ordering::Acquire),
            art: Surface::new(1, 1, paper())?,
            old: None,
            changed_ns: 0,
            from_h: 0,
            shown: Rect::EMPTY,
            seen: 0,
            corner: corner_table(radius),
            radius,
            ring_step: u64::MAX,
            buttons: [Rect::EMPTY; 2],
            hover: None,
            pressed: None,
            focus: 0,
            down: false,
            spots: false,
            dirty: false,
            damage: Vec::new(),
        };
        screen.redraw();
        screen.from_h = screen.art.height();
        Some(screen)
    }

    const fn title(&self) -> &'static str {
        match (self.face.blocked.is_empty(), self.restart) {
            (true, false) => "Завершение работы",
            (true, true) => "Перезагрузка",
            (false, _) => "Программы ещё не закрылись",
        }
    }

    fn width(&self) -> u32 {
        (CARD_W * self.scale).min(self.primary.w.saturating_sub(32u32 * self.scale)).max(1)
    }

    fn height(&self) -> u32 {
        let rows = self.face.blocked.len();
        if rows == 0 {
            return CALM_H * self.scale;
        }
        let more = u32::from(rows > MAX_ROWS) * 24;
        (PAD + RING + 16 + ROW_H * rows.min(MAX_ROWS) as u32 + more + 12 + 42 + 14 + 36 + PAD) * self.scale
    }

    fn ring_rect(&self) -> Rect {
        let (pad, side) = (PAD * self.scale, RING * self.scale);
        // In the calm card - in the middle of its height.
        let y = if self.face.blocked.is_empty() { (self.art.height().saturating_sub(side)) / 2 } else { pad };
        Rect::new(pad as i32, y as i32, side, side)
    }

    /// Draw the card anew (all but the ring).
    fn redraw(&mut self) {
        let (w, h) = (self.width(), self.height());
        if (self.art.width(), self.art.height()) != (w, h) {
            // No memory for a bigger card: the words stay as they were.
            let Some(art) = Surface::new(w, h, paper()) else { return };
            self.art = art;
        }
        let paper = paper();
        let bounds = self.art.bounds();
        self.art.fill(bounds, paper);
        let ctx = Ctx::scaled(self.scale).on(paper);
        let p = ctx.palette;
        let px = |value: u32| value * self.scale;
        draw::rounded_stroke(&mut self.art, bounds, self.radius, p.line3.color, p.line3.alpha);
        let left = px(PAD + RING + 18) as i32;
        let room = w.saturating_sub(left as u32 + px(PAD));
        let title = self.title();
        let line = |s: &mut Surface, role: Role, area: Rect, text: &str, color: Color| {
            paint::text_clipped(ctx, s, role, area.x, paint::baseline(ctx, role, area), area.w, text, color);
        };
        self.buttons = [Rect::EMPTY; 2];
        if self.face.blocked.is_empty() {
            let (lines, _) = super::notecenter::wrap(ctx.face(Role::Body), &self.face.note, room, 2);
            let bar = self.face.percent.is_some();
            // The title alone, with one line, with two: always in the middle.
            let body = 30 + 21 * lines.len() as u32 + if bar { 14 } else { 0 };
            let mut y = (h.saturating_sub(px(body)) / 2) as i32;
            line(&mut self.art, Role::Heading, Rect::new(left, y, room, px(30)), title, p.ink);
            y += px(30) as i32;
            for text in &lines {
                line(&mut self.art, Role::Body, Rect::new(left, y, room, px(21)), text, p.ink3);
                y += px(21) as i32;
            }
            if let Some(percent) = self.face.percent {
                paint::progress(ctx, &mut self.art, Rect::new(left, y + px(8) as i32, room, px(5)), percent.min(100), 100, paint::Tone::Accent);
            }
            return;
        }
        line(&mut self.art, Role::Heading, Rect::new(left, px(PAD) as i32, room, px(RING)), title, p.ink);
        let x = px(PAD) as i32;
        let inner = w.saturating_sub(px(PAD * 2));
        let mut y = px(PAD + RING + 16) as i32;
        for (name, state) in self.face.blocked.iter().take(MAX_ROWS) {
            let row = Rect::new(x, y, inner, px(ROW_H - 6));
            draw::rounded(&mut self.art, row, px(theme::R_ROW), ctx.flat(p.card), 255);
            draw::rounded_stroke(&mut self.art, row, px(theme::R_ROW), p.line2.color, p.line2.alpha);
            let (tx, tw) = (x + px(12) as i32, inner.saturating_sub(px(24)));
            line(&mut self.art, Role::Body, Rect::new(tx, y + px(3) as i32, tw, px(18)), name, p.ink);
            let (why, ink) = match state {
                State::Hung => ("Не отвечает", p.warn),
                State::Unsaved => ("Есть несохранённые изменения", p.warn),
                State::Busy => ("Ждёт вашего ответа или сохраняет данные", p.ink4),
            };
            line(&mut self.art, Role::Caption, Rect::new(tx, y + px(21) as i32, tw, px(16)), why, ink);
            y += px(ROW_H) as i32;
        }
        if let Some(more) = self.face.blocked.len().checked_sub(MAX_ROWS).filter(|more| *more > 0) {
            line(&mut self.art, Role::Caption, Rect::new(x, y, inner, px(20)), &alloc::format!("и ещё {more}"), p.ink4);
            y += px(24) as i32;
        }
        y += px(12) as i32;
        let when = alloc::format!("{} через {} с.", if self.restart { "Перезагрузка" } else { "Завершение" }, self.face.left);
        line(&mut self.art, Role::Body, Rect::new(x, y, inner, px(21)), &when, p.ink2);
        line(&mut self.art, Role::Body, Rect::new(x, y + px(21) as i32, inner, px(21)), "Несохранённое в этих программах будет потеряно.", p.ink3);
        y += px(42 + 14) as i32;
        let gap = px(12);
        let side = (inner - gap) / 2;
        self.buttons = [Rect::new(x, y, side, px(36)), Rect::new(x + (side + gap) as i32, y, side, px(36))];
        for (index, (area, label, weight)) in [(self.buttons[0], "Отменить", Weight::Primary), (self.buttons[1], "Завершить принудительно", Weight::Normal)].into_iter().enumerate() {
            paint::button(ctx, &mut self.art, area, weight, label, self.hover == Some(index));
            if self.focus == index {
                let ring = Rect::new(area.x - px(3) as i32, area.y - px(3) as i32, area.w + px(6), area.h + px(6));
                draw::rounded_stroke(&mut self.art, ring, px(theme::R_ROW + 2), p.acc, 255);
            }
        }
    }

    /// The running ring: an arc that grows, catches up with itself and turns.
    fn draw_ring(&mut self, now: u64) {
        let area = self.ring_rect();
        self.art.fill(area, paper());
        let ms = now.saturating_sub(self.started_ns) / 1_000_000;
        const PERIOD: u64 = 1_700;
        const SWEEP: i64 = 49_152;
        let phase = (ms % PERIOD) as i64 * 2 * ONE / PERIOD as i64;
        let (head, tail) = (ease(phase), ease(phase - ONE));
        let turn = (ms / PERIOD % 4) as i64 * SWEEP + (ms * 65_536 / 2_600 % 65_536) as i64;
        let from = turn + tail * SWEEP / ONE;
        let length = 5_461 + (head - tail) * SWEEP / ONE;
        // Sixteenths of a point from here on.
        let side = area.w as i32;
        let thick = (side * 16 * 11 / 100).max(32);
        let radius = side * 8 - thick / 2 - 8;
        let Some(mut cover) = zeroed((side * side) as usize) else { return };
        // A disc every three quarters of a point along the arc.
        let steps = (length * i64::from(radius) * 7 / 65_536 / 12).max(1);
        for step in 0..=steps {
            let at = (from + length * step / steps) as u32 & 0xFFFF;
            let (index, frac) = ((at >> 10) as usize, (at & 1023) as i32);
            let (a, b) = (CIRCLE[index], CIRCLE[(index + 1) % 64]);
            let (dx, dy) = (a.0 + (b.0 - a.0) * frac / 1024, a.1 + (b.1 - a.1) * frac / 1024);
            let (cx, cy) = (side * 8 + dx * radius / 1024, side * 8 + dy * radius / 1024);
            let reach = thick / 2 + 16;
            for y in ((cy - reach) / 16).max(0)..((cy + reach) / 16 + 1).min(side) {
                for x in ((cx - reach) / 16).max(0)..((cx + reach) / 16 + 1).min(side) {
                    let (ex, ey) = (x * 16 + 8 - cx, y * 16 + 8 - cy);
                    let far = ((ex * ex + ey * ey) as u32).isqrt() as i32;
                    let value = ((thick / 2 + 8 - far) * 16).clamp(0, 255) as u8;
                    let cell = &mut cover[(y * side + x) as usize];
                    *cell = (*cell).max(value);
                }
            }
        }
        let ink = theme::palette().acc.pixel();
        let ground = paper().pixel();
        for y in 0..side {
            let row = self.art.row_mut((area.y + y) as u32);
            for x in 0..side {
                let value = u32::from(cover[(y * side + x) as usize]);
                if value > 0 {
                    if let Some(point) = row.get_mut((area.x + x) as usize) {
                        *point = mix(ink, ground, value + u32::from(value > 127));
                    }
                }
            }
        }
    }

    /// The place the card takes with its shadow.
    fn with_shadow(&self, card: Rect) -> Rect {
        let halo = (super::compositor::SHADOW_SPREAD + super::compositor::SHADOW_DROP) * self.scale;
        Rect::new(card.x - halo as i32, card.y - halo as i32, card.w + halo * 2, card.h + halo * 2)
    }

    /// The next moment of the screen; `false` - nothing changed.
    pub fn step(&mut self, now: u64, primary: Rect) -> bool {
        let first = self.started_ns == 0;
        if first {
            self.started_ns = now;
            crate::kprintln!(
                "  ending      : shown ({}, {})",
                if self.still { "still" } else if self.fade { "fading in" } else { "dimmed at once" },
                if self.under.is_some() { "over the desktop" } else { "no memory for the desktop's picture" }
            );
        }
        let mut whole = first;
        if primary != self.primary {
            self.primary = primary;
            self.dirty = true;
            whole = true;
        }
        let seq = WANTED_SEQ.load(Ordering::Acquire);
        if seq != self.seq {
            self.seq = seq;
            let new = WANTED.lock().clone();
            let other = self.face.other(&new);
            if other && !self.still && !first {
                self.from_h = self.shown.h;
                self.old = copy_of(&self.art);
                self.changed_ns = now;
            }
            if self.face.blocked.is_empty() != new.blocked.is_empty() {
                self.focus = 0;
                self.hover = None;
                self.pressed = None;
                self.spots = false;
            }
            self.face = new;
            self.dirty = true;
        }
        let mut card = core::mem::take(&mut self.dirty);
        if card {
            self.redraw();
            self.ring_step = u64::MAX;
        }
        // The card and the ground come.
        let was = self.seen;
        self.seen = if self.still { ONE } else { ease_out(part(now, self.started_ns, APPEAR_NS)) };
        card |= self.seen != was;
        if !self.baked {
            whole |= self.fade;
            if self.seen == ONE || !self.fade {
                let keep = keep() as u32;
                if let Some(under) = self.under.as_mut() {
                    for y in 0..under.height() {
                        for point in under.row_mut(y) {
                            *point = dim(*point, keep);
                        }
                    }
                }
                self.baked = true;
                whole = true;
            }
        }
        // The change of the words.
        let mut height = self.art.height();
        if self.old.is_some() {
            card = true;
            let t = part(now, self.changed_ns, CHANGE_NS);
            if t == ONE {
                self.old = None;
            } else {
                height = (i64::from(self.from_h) + (i64::from(height) - i64::from(self.from_h)) * ease_out(t) / ONE) as u32;
            }
        }
        let before = self.shown;
        let (w, slide) = (self.art.width(), (ONE - self.seen) * i64::from(18u32 * self.scale) / ONE);
        self.shown = Rect::new(
            primary.x + (primary.w as i32 - w as i32) / 2,
            primary.y + (primary.h as i32 - height as i32) / 2 + slide as i32,
            w,
            height,
        );
        // The ring.
        let step = if self.still { now / STILL_NS } else { now };
        let ring = step != self.ring_step;
        if ring {
            self.ring_step = step;
            self.draw_ring(if self.still { step * STILL_NS } else { now });
        }
        if whole {
            self.damage.clear();
            self.damage.push(self.area);
        } else if card || before != self.shown {
            self.damage.push(self.with_shadow(before).union(&self.with_shadow(self.shown)));
        } else if ring {
            self.damage.push(self.ring_rect().translate(self.shown.x, self.shown.y));
        }
        if !self.spots && !self.face.blocked.is_empty() && self.old.is_none() && self.seen == ONE {
            self.spots = true;
            for (name, rect) in [("cancel", self.buttons[0]), ("force", self.buttons[1])] {
                crate::kprintln!("  desktop     : start spot ending:{name} at {},{} {}x{}", self.shown.x + rect.x, self.shown.y + rect.y, rect.w, rect.h);
            }
        }
        whole || card || ring || before != self.shown
    }

    /// What must be drawn in this frame.
    pub fn take_damage(&mut self) -> Vec<Rect> {
        core::mem::take(&mut self.damage)
    }

    /// A place that changed under the pointer.
    pub fn touch(&mut self, rect: Rect) {
        self.damage.push(rect);
    }

    fn answer(&mut self, index: usize) {
        crate::kprintln!("  ending      : {}", if index == 0 { "the person cancelled" } else { "the person ends the programs" });
        ANSWER.store(if index == 0 { CANCEL } else { FORCE }, Ordering::Release);
    }

    /// The pointer is at `x`, `y` of the desktop.
    pub fn pointer(&mut self, x: i32, y: i32, down: bool) {
        let (x, y) = (x - self.shown.x, y - self.shown.y);
        let over = self.buttons.iter().position(|area| area.contains(x, y));
        if over != self.hover {
            self.hover = over;
            self.dirty = true;
        }
        if down && !self.down {
            self.pressed = over;
        }
        if !down && self.down {
            if let Some(index) = self.pressed.take().filter(|index| over == Some(*index)) {
                self.answer(index);
            }
        }
        self.down = down;
    }

    pub fn key(&mut self, code: KeyCode) {
        if self.face.blocked.is_empty() {
            return;
        }
        match code {
            KeyCode::Escape => self.answer(0),
            KeyCode::Enter | KeyCode::KeypadEnter | KeyCode::Space => self.answer(self.focus),
            KeyCode::Tab | KeyCode::Left | KeyCode::Right => {
                self.focus = 1 - self.focus;
                self.dirty = true;
            }
            _ => {}
        }
    }

    /// Compose the band `band` (desktop coordinates) into `back` at `dy`.
    pub fn compose(&self, back: &mut Surface, band: Rect, dy: i32) {
        let card = self.shown;
        let inset = self.radius as i32;
        let inner = Rect::new(card.x + inset, card.y + inset, card.w.saturating_sub(self.radius * 2), card.h.saturating_sub(self.radius * 2));
        let solid = self.seen == ONE && band.intersect(&inner) == band;
        if !solid {
            self.ground(back, band, dy);
            if !theme::is_mobile() && super::look::on(super::look::Flag::Shadows) {
                let (spread, drop) = (super::compositor::SHADOW_SPREAD * self.scale, super::compositor::SHADOW_DROP * self.scale);
                let ink = theme::palette().shadow;
                let shape = Rect::new(card.x, card.y + drop as i32 + dy, card.w, card.h.saturating_sub(drop).max(1));
                draw::shadow(back, shape, self.radius, spread, ink.color, (i64::from(ink.alpha) * self.seen / ONE) as u8);
            }
        }
        let seen = band.intersect(&card);
        if seen.is_empty() {
            return;
        }
        let alpha = (self.seen * 256 / ONE) as u32;
        let old = self.old.as_ref().map(|old| (old, (ease_out(part(crate::time::uptime_ns(), self.changed_ns, CHANGE_NS)) * 256 / ONE) as u32));
        let ground = paper().pixel();
        let (left, width) = ((seen.x - card.x) as usize, seen.w as usize);
        for y in seen.y..seen.bottom() {
            let at = (y - card.y) as u32;
            let art: &[u32] = if at < self.art.height() { self.art.row(at) } else { &[] };
            let row = back.row_mut((y + dy) as u32);
            let Some(row) = row.get_mut(seen.x as usize..seen.x as usize + width) else { continue };
            // Depth into the corners: from the top or from the bottom.
            let deep = at.min(card.h - 1 - at);
            if alpha == 256 && old.is_none() && deep >= self.radius {
                if let Some(art) = art.get(left..left + width) {
                    row.copy_from_slice(art);
                    continue;
                }
            }
            let before: Option<(&[u32], u32)> = old.map(|(old, a)| (if at < old.height() { old.row(at) } else { &[] }, a));
            for (offset, point) in row.iter_mut().enumerate() {
                let x = left + offset;
                let mut over = art.get(x).copied().unwrap_or(ground);
                if let Some((before, a)) = before {
                    over = mix(over, before.get(x).copied().unwrap_or(ground), a);
                }
                let mut a = alpha;
                let side = (x as u32).min(card.w - 1 - x as u32);
                if deep < self.radius && side < self.radius {
                    a = a * u32::from(self.corner[(deep * self.radius + side) as usize]) / 255;
                }
                *point = if a == 256 { over } else { mix(over, *point, a) };
            }
        }
    }

    /// The dimmed desktop.
    fn ground(&self, back: &mut Surface, band: Rect, dy: i32) {
        let at = Rect::new(band.x, band.y + dy, band.w, band.h);
        let Some(under) = self.under.as_ref() else {
            back.fill(at, if theme::is_dark() { Color::rgb(0x14, 0x16, 0x1B) } else { Color::rgb(0x5A, 0x60, 0x6C) });
            return;
        };
        if band.intersect(&self.area) != band {
            back.fill(at, Color::rgb(0, 0, 0));
        }
        let seen = band.intersect(&self.area);
        if seen.is_empty() {
            return;
        }
        let from = seen.translate(-self.area.x, -self.area.y);
        if self.baked {
            back.blit_from(under, (seen.x, seen.y + dy), from);
            return;
        }
        let keep = (256 - (256 - keep()) * self.seen / ONE) as u32;
        for y in 0..seen.h {
            let source = &under.row(from.y as u32 + y)[from.x as usize..][..seen.w as usize];
            let row = back.row_mut((seen.y + dy) as u32 + y);
            if let Some(row) = row.get_mut(seen.x as usize..seen.x as usize + seen.w as usize) {
                for (point, was) in row.iter_mut().zip(source) {
                    *point = dim(*was, keep);
                }
            }
        }
    }
}

fn zeroed(len: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).ok()?;
    out.resize(len, 0);
    Some(out)
}

/// Coverage of the points of the top left corner, 4×4 samples each.
fn corner_table(radius: u32) -> Vec<u8> {
    let r = radius as i32 * 8;
    let mut out = Vec::new();
    for y in 0..radius as i32 {
        for x in 0..radius as i32 {
            let mut inside = 0;
            for sample in 0..16 {
                let (dx, dy) = (r - (x * 8 + 1 + sample % 4 * 2), r - (y * 8 + 1 + sample / 4 * 2));
                inside += i32::from(dx * dx + dy * dy <= r * r);
            }
            out.push((inside * 255 / 16) as u8);
        }
    }
    out
}

/// Input of the ending screen: is the left button down.
#[must_use]
pub fn left(event: &PointerEvent) -> bool {
    event.buttons.contains(Buttons::LEFT)
}
