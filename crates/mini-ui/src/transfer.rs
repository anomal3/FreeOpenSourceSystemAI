//! The window of a long file operation — copying, moving, extracting (29.11,
//! Roman: «красивее и информативнее, как в Windows 11»).
//!
//! # What it shows
//!
//! «37% завершено» in big letters, what goes where, and then, with
//! «Подробнее» (the person's choice, kept by the program):
//!
//! * the speed graph — the part done is tinted, the speed of every moment is
//!   an area in the accent colour over it, the line of the current speed with
//!   «Скорость: 41,2 МБ/с»;
//! * «Имя», «Осталось времени: примерно 2 мин 10 с», «Осталось элементов:
//!   12 (310 МБ)».
//!
//! «Меньше» folds it to a progress bar. «Пауза» / «Продолжить» and «Отмена»
//! are always there (a program that cannot pause says so: `can_pause`).
//!
//! The card is drawn by the program in its own window (a card over the list
//! in «Файлы», over the archive in 7-Zip); [`plan`] gives the places of the
//! buttons for its clicks.

use alloc::format;
use alloc::string::String;

use crate::paint::{self, Ctx, Weight};
use crate::typeface::Role;
use crate::{Rect, Surface, draw, kit};

/// What the card says. Sizes in bytes, times in milliseconds.
pub struct Transfer<'a> {
    /// «Копирование», «Перемещение», «Извлечение».
    pub verb: &'a str,
    /// What goes where: «3 элемента из «Загрузки» в «Документы»».
    pub what: &'a str,
    /// Done, in tenths of a percent (0..=1000).
    pub permille: u32,
    /// Speed now (bytes per second), `None` — not known yet.
    pub speed: Option<u64>,
    /// The speed history, oldest first (bytes per second); it is spread over
    /// the done part of the graph.
    pub samples: &'a [u64],
    /// Time left, `None` — not known yet.
    pub left_ms: Option<u64>,
    /// Items left of all, `None` — not counted.
    pub items_left: Option<(usize, usize)>,
    /// Bytes left, `None` — not known.
    pub bytes_left: Option<u64>,
    /// The item being worked on now.
    pub current: &'a str,
    pub paused: bool,
    /// The operation can be paused at all.
    pub can_pause: bool,
    /// What went wrong (then «Продолжить» skips it).
    pub error: Option<&'a str>,
    /// «Подробнее» opened.
    pub expanded: bool,
}

/// Where the card and its buttons are.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub card: Rect,
    /// «Подробнее» / «Меньше».
    pub toggle: Rect,
    pub pause: Rect,
    pub cancel: Rect,
    /// The graph (expanded) or the bar (folded).
    pub graph: Rect,
}

const PAD: u32 = 20;
const W: u32 = 540;
const H_FOLDED: u32 = 168;
const H_EXPANDED: u32 = 352;
const GRAPH_H: u32 = 120;

/// The card in the middle of `area` (a third from the top).
#[must_use]
pub fn plan(ctx: Ctx, area: Rect, expanded: bool) -> Plan {
    let w = ctx.px(W).min(area.w.saturating_sub(ctx.px(24)));
    let h = ctx.px(if expanded { H_EXPANDED } else { H_FOLDED }).min(area.h.saturating_sub(ctx.px(16)));
    let card = Rect::new(area.x + (area.w as i32 - w as i32) / 2, area.y + (area.h as i32 - h as i32) / 3, w, h);
    let pad = ctx.px(PAD) as i32;
    let bh = ctx.px(32);
    let by = card.bottom() - pad - bh as i32;
    let bw = ctx.px(116);
    let cancel = Rect::new(card.right() - pad - bw as i32, by, bw, bh);
    let pause = Rect::new(cancel.x - ctx.px(8) as i32 - bw as i32, by, bw, bh);
    let toggle = Rect::new(card.x + pad - ctx.px(6) as i32, by, ctx.px(132), bh);
    let top = card.y + pad + ctx.px(34 + 26) as i32;
    let graph = if expanded {
        Rect::new(card.x + pad, top + ctx.px(4) as i32, card.w.saturating_sub(ctx.px(PAD * 2)), ctx.px(GRAPH_H))
    } else {
        Rect::new(card.x + pad, top + ctx.px(8) as i32, card.w.saturating_sub(ctx.px(PAD * 2)), ctx.px(8))
    };
    Plan { card, toggle, pause, cancel, graph }
}

/// Draw the card (`plan` from [`plan`] with the same `expanded`).
pub fn draw(ctx: Ctx, s: &mut Surface, plan: &Plan, t: &Transfer) {
    let inner = kit::card(ctx, s, plan.card);
    let p = inner.palette;
    let pad = ctx.px(PAD) as i32;
    let x = plan.card.x + pad;
    let room = plan.card.w.saturating_sub(ctx.px(PAD * 2));
    let permille = t.permille.min(1000);
    let mut y = plan.card.y + pad;
    let head = if t.paused {
        format!("{}: приостановлено, {}%", t.verb, permille / 10)
    } else {
        format!("{}% завершено", permille / 10)
    };
    paint::text_clipped(inner, s, Role::Title, x, y, room, &head, p.ink);
    y += ctx.px(34) as i32;
    paint::text_clipped(inner, s, Role::Body, x, y, room, &format!("{} {}", t.verb, t.what), p.ink3);

    let g = plan.graph;
    if t.expanded {
        graph(inner, s, g, permille, t.samples, t.speed, t.paused);
        let mut y = g.bottom() + ctx.px(12) as i32;
        let line = i32::from(ctx.face(Role::Body).line) + ctx.px(4) as i32;
        let label_w = ctx.px(150);
        let mut row = |s: &mut Surface, label: &str, value: &str, ink| {
            paint::text(inner, s, Role::Body, x, y, label, p.ink4);
            paint::text_clipped(inner, s, Role::Body, x + label_w as i32, y, room.saturating_sub(label_w), value, ink);
            y += line;
        };
        match t.error {
            Some(error) => row(s, "Ошибка:", error, p.bad_ink),
            None => row(s, "Имя:", t.current, p.ink),
        }
        let left = match (t.paused, t.left_ms) {
            (true, _) => String::from("приостановлено"),
            (false, Some(ms)) => time_left(ms),
            (false, None) => String::from("вычисляется…"),
        };
        row(s, "Осталось времени:", &left, p.ink2);
        let items = match (t.items_left, t.bytes_left) {
            (Some((left, all)), Some(bytes)) => format!("{left} из {all} ({})", size_text(bytes)),
            (Some((left, all)), None) => format!("{left} из {all}"),
            (None, Some(bytes)) => size_text(bytes),
            (None, None) => String::from("—"),
        };
        row(s, "Осталось элементов:", &items, p.ink2);
    } else {
        paint::progress(inner, s, g, permille, 1000, if t.paused { paint::Tone::Warn } else { paint::Tone::Accent });
        let y = g.bottom() + ctx.px(10) as i32;
        let facts = match (t.error, t.paused, t.left_ms, t.speed) {
            (Some(error), ..) => String::from(error),
            (None, true, ..) => String::from("Приостановлено"),
            (None, false, Some(ms), Some(speed)) => format!("{} · {}/с", time_left(ms), size_text(speed)),
            (None, false, Some(ms), None) => time_left(ms),
            _ => String::from("Осталось времени: вычисляется…"),
        };
        paint::text_clipped(inner, s, Role::Caption, x, y, room, &facts, if t.error.is_some() { p.bad_ink } else { p.ink3 });
    }

    // «Подробнее ⌄» / «Меньше ⌃» — a flat button, as in Windows.
    paint::button(inner, s, plan.toggle, Weight::Ghost, "", false);
    let chevron = ctx.px(12);
    let cx = plan.toggle.x + ctx.px(8) as i32;
    let cy = plan.toggle.y + (plan.toggle.h as i32 - chevron as i32) / 2;
    crate::iconset::draw(s, if t.expanded { crate::iconset::Fi::ChevronUp } else { crate::iconset::Fi::ChevronDown }, cx, cy, chevron, p.ink2, 255);
    let label = if t.expanded { "Меньше" } else { "Подробнее" };
    paint::text(inner, s, Role::Body, cx + chevron as i32 + ctx.px(8) as i32, paint::baseline(inner, Role::Body, plan.toggle), label, p.ink2);
    if t.can_pause {
        let pause = if t.paused || t.error.is_some() { "Продолжить" } else { "Пауза" };
        paint::button(inner, s, plan.pause, Weight::Normal, pause, false);
    }
    paint::button(inner, s, plan.cancel, Weight::Normal, "Отмена", false);
}

/// The speed graph: the done part tinted, the speed history as an area over
/// it, the line of the current speed and its value.
fn graph(ctx: Ctx, s: &mut Surface, g: Rect, permille: u32, samples: &[u64], speed: Option<u64>, paused: bool) {
    let p = ctx.palette;
    draw::rounded(s, g, ctx.px(4), p.sunk.color, p.sunk.alpha.max(60));
    draw::rounded_stroke(s, g, ctx.px(4), p.line3.color, p.line3.alpha);
    let done_w = (u64::from(g.w) * u64::from(permille) / 1000) as u32;
    if done_w > 0 {
        let tone = if paused { p.warn } else { p.acc };
        draw::blend_rect(s, Rect::new(g.x, g.y, done_w, g.h), tone, 36);
    }
    // Room for «Скорость: …» above the peak.
    let top = g.y + ctx.px(22) as i32;
    let floor = g.bottom() - 1;
    let span = (floor - top).max(1) as u64;
    let peak = samples.iter().copied().chain(speed).max().unwrap_or(0).max(1);
    if samples.len() >= 2 && done_w > 1 {
        let last = samples.len() - 1;
        for dx in 0..done_w {
            // The sample under this column, linearly between two neighbours.
            let at = u64::from(dx) * last as u64 * 1000 / u64::from(done_w - 1).max(1);
            let (i, frac) = ((at / 1000) as usize, at % 1000);
            let a = samples[i.min(last)];
            let b = samples[(i + 1).min(last)];
            let value = (a * (1000 - frac) + b * frac) / 1000;
            let h = (value * span / peak) as u32;
            if h > 0 {
                draw::vline(s, g.x + dx as i32, floor - h as i32 + 1, h, p.acc, 110);
                draw::vline(s, g.x + dx as i32, floor - h as i32 + 1, ctx.px(2).min(h), p.acc, 255);
            }
        }
    }
    if let Some(speed) = speed.filter(|_| !paused) {
        let y = floor - (speed * span / peak) as i32;
        draw::hline(s, g.x, y, g.w, p.ink3, 140);
        let label = format!("Скорость: {}/с", size_text(speed));
        let ly = (y - i32::from(ctx.face(Role::Caption).line) - ctx.px(2) as i32).max(g.y + ctx.px(2) as i32);
        paint::text_right(ctx, s, Role::Caption, g.right() - ctx.px(8) as i32, ly, &label, p.ink2);
    }
}

/// «примерно 2 мин 10 с», as Windows says it.
#[must_use]
pub fn time_left(ms: u64) -> String {
    let seconds = ms.div_ceil(1000);
    match seconds {
        0..=4 => String::from("менее 5 с"),
        5..=59 => format!("примерно {seconds} с"),
        60..=3599 => {
            let (m, s) = (seconds / 60, seconds % 60);
            if s == 0 || m >= 10 { format!("примерно {m} мин") } else { format!("примерно {m} мин {s} с") }
        }
        _ => {
            let (h, m) = (seconds / 3600, seconds % 3600 / 60);
            format!("примерно {h} ч {m} мин")
        }
    }
}

/// «12,3 МБ».
#[must_use]
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["КБ", "МБ", "ГБ", "ТБ"];
    if bytes < 1024 {
        return format!("{bytes} байт");
    }
    let mut tenths = bytes * 10 / 1024;
    let mut unit = 0;
    while tenths >= 10 * 1024 && unit + 1 < UNITS.len() {
        tenths /= 1024;
        unit += 1;
    }
    if tenths >= 1000 {
        format!("{} {}", tenths / 10, UNITS[unit])
    } else {
        format!("{},{} {}", tenths / 10, tenths % 10, UNITS[unit])
    }
}

/// Speed history of an operation: a sample every [`Meter::PERIOD_MS`], the
/// time on pause left out.
#[derive(Clone, Debug, Default)]
pub struct Meter {
    pub samples: alloc::vec::Vec<u64>,
    last_ms: u64,
    last_done: u64,
    /// Time on pause so far and since when it is paused now.
    paused_ms: u64,
    pause_since: Option<u64>,
    started: u64,
}

impl Meter {
    pub const PERIOD_MS: u64 = 400;
    /// The graph keeps this many samples (the oldest are thinned).
    pub const KEEP: usize = 240;

    #[must_use]
    pub fn new(now: u64) -> Self {
        Self { last_ms: now, started: now, ..Self::default() }
    }

    /// Tell the meter how much is done at `now`; `true` — a sample was taken.
    pub fn tick(&mut self, now: u64, done: u64, paused: bool) -> bool {
        match (paused, self.pause_since) {
            (true, None) => self.pause_since = Some(now),
            (false, Some(since)) => {
                self.paused_ms += now.saturating_sub(since);
                self.pause_since = None;
                self.last_ms = now;
                self.last_done = done;
            }
            _ => {}
        }
        if paused || now < self.last_ms + Self::PERIOD_MS {
            return false;
        }
        let dt = now - self.last_ms;
        let speed = done.saturating_sub(self.last_done) * 1000 / dt.max(1);
        self.samples.push(speed);
        if self.samples.len() > Self::KEEP {
            // Thin the oldest half: the graph keeps the whole run.
            let thinned: alloc::vec::Vec<u64> = self.samples.chunks(2).map(|pair| pair.iter().sum::<u64>() / pair.len() as u64).collect();
            self.samples = thinned;
        }
        self.last_ms = now;
        self.last_done = done;
        true
    }

    /// Speed now: the mean of the last few samples.
    #[must_use]
    pub fn speed(&self) -> Option<u64> {
        let tail = &self.samples[self.samples.len().saturating_sub(5)..];
        (!tail.is_empty()).then(|| tail.iter().sum::<u64>() / tail.len() as u64)
    }

    /// Time left for `left` bytes at the mean speed of the whole run (steadier
    /// than the speed now, as Windows does); `None` — too early.
    #[must_use]
    pub fn left_ms(&self, now: u64, done: u64, left: u64) -> Option<u64> {
        let running = now.saturating_sub(self.started).saturating_sub(self.paused_ms + self.pause_since.map_or(0, |since| now.saturating_sub(since)));
        if running < 800 || done == 0 {
            return None;
        }
        Some(left.saturating_mul(running) / done)
    }
}
