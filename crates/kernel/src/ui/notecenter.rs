// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Виталий Ардашов (gerzoid), Роман Кощеев (anomal3)

//! Центр уведомлений (23.12): панель у правого края рабочей области во всю её
//! высоту, которую открывает колокол трея.
//!
//! Сверху — список уведомлений ([`super::toast`]) с прокруткой: свёрнутая
//! запись показывает до двух строк, щелчок раскрывает её целиком вместе с
//! кнопкой действия. Снизу — быстрые настройки: только то, что на этой машине
//! работает; чего нет (Bluetooth, яркость без регулятора), того и не рисуем.
//!
//! Окно — обычное окно трея ([`super::traypop::TrayPop`], `Kind::Quick`):
//! щелчок мимо, Esc и повторный щелчок по колоколу его закрывают. Здесь —
//! его содержимое и движение, которым выезжают и эта панель, и карточки
//! ([`Slide`]). Кадры движения просит сам стол, пока оно идёт; в простое
//! панель не рисуется.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use mini_ui::glyphicon::{self, Icon};
use mini_ui::iconset::{self, Fi};
use mini_ui::kit::{Scroll, ScrollBar};
use mini_ui::paint::{self, Ctx, Weight};
use mini_ui::typeface::{Face, Role};
use mini_ui::{Rect, Surface, draw, theme};

use super::toast::{self, Note};
use super::traypop::Action;

// ── Движение ─────────────────────────────────────────────────────────────────

/// Сколько панель и карточка выезжают и сколько уезжают.
const IN_NS: u64 = 280_000_000;
const OUT_NS: u64 = 200_000_000;

/// «Целиком» в неподвижной точке (ядро без FPU).
const ONE: i64 = 1024;

/// Стенд (`ui notes hold N`): остановить движение на `N` тысячных пути по
/// времени — снимок ловит середину. Ноль — не останавливать.
static HOLD: AtomicU32 = AtomicU32::new(0);

/// `ui notes hold N|off`.
pub fn set_hold(permille: u32) {
    HOLD.store(permille.min(999), Ordering::Relaxed);
}

/// Сдвиг слоя вправо от своего места: от `from` точек к `to`, с торможением в
/// конце.
pub struct Slide {
    from: i32,
    to: i32,
    /// Начало; ноль — ещё не показан ни один кадр: часы идут с первого, а не
    /// с открытия, иначе долгая первая отрисовка съела бы начало пути.
    started_ns: u64,
    frames: u32,
}

impl Slide {
    #[must_use]
    pub const fn new(from: i32, to: i32) -> Self {
        Self { from, to, started_ns: 0, frames: 0 }
    }

    /// Сдвиг в этот миг и закончилось ли движение.
    fn at(&mut self, now_ns: u64) -> (i32, bool) {
        if self.started_ns == 0 {
            self.started_ns = now_ns.max(1);
        }
        self.frames += 1;
        let total = if self.to == 0 { IN_NS } else { OUT_NS };
        let mut spent = now_ns.saturating_sub(self.started_ns);
        let hold = u64::from(HOLD.load(Ordering::Relaxed));
        if hold != 0 && spent > total * hold / 1000 {
            spent = total * hold / 1000;
            self.started_ns = now_ns.saturating_sub(spent).max(1);
        }
        if spent >= total {
            return (self.to, true);
        }
        let left = ONE - (spent as i64 * ONE) / total as i64;
        // Кубическое торможение: 1 − (1 − t)³.
        let eased = ONE - left * left * left / (ONE * ONE);
        (self.from + (i64::from(self.to - self.from) * eased / ONE) as i32, false)
    }
}

/// Шаг движения слоя с местом `rect`. `Some((что перерисовать, едет ли ещё))`;
/// `None` — слой стоит.
pub fn step(slide: &mut Option<Slide>, offset: &mut i32, rect: Rect, now_ns: u64) -> Option<(Rect, bool)> {
    let moving = slide.as_mut()?;
    let was = rect.translate(*offset, 0);
    let (at, done) = moving.at(now_ns);
    *offset = at;
    if done {
        if rect.h > 400 {
            crate::kprintln!(
                "  desktop     : notification centre {} in {} frames, {} ms",
                if moving.to == 0 { "slid in" } else { "slid out" },
                moving.frames,
                now_ns.saturating_sub(moving.started_ns) / 1_000_000
            );
        }
        *slide = None;
    }
    Some((was.union(&rect.translate(at, 0)), !done))
}

// ── Перенос текста ───────────────────────────────────────────────────────────

/// Разбить `text` по словам на строки не шире `room`, не больше `max` строк.
/// Второе — не уместилось: последняя строка кончается многоточием.
#[must_use]
pub fn wrap(face: &Face, text: &str, room: u32, max: usize) -> (Vec<String>, bool) {
    let mut lines: Vec<String> = Vec::new();
    'text: for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let mut word = word;
            while !word.is_empty() {
                let joined = if line.is_empty() { String::from(word) } else { alloc::format!("{line} {word}") };
                if face.width(&joined) <= room {
                    line = joined;
                    break;
                }
                if !line.is_empty() {
                    lines.push(core::mem::take(&mut line));
                } else {
                    // Слово длиннее строки (путь, адрес): режется по месту.
                    let fits = face.fits(word, room).max(1);
                    let cut = word.char_indices().nth(fits).map_or(word.len(), |(at, _)| at);
                    lines.push(String::from(&word[..cut]));
                    word = &word[cut..];
                }
                if lines.len() > max {
                    break 'text;
                }
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        if lines.len() > max {
            break;
        }
    }
    let more = lines.len() > max;
    if more {
        lines.truncate(max);
        if let Some(last) = lines.last_mut() {
            while !last.is_empty() && face.width(last) + face.width("…") > room {
                last.pop();
            }
            let kept = last.trim_end_matches([' ', ',', '.', ':', ';']).len();
            last.truncate(kept);
            last.push('…');
        }
    }
    (lines, more)
}

// ── Панель ───────────────────────────────────────────────────────────────────

/// Ширина панели, точки при масштабе 1.
pub const WIDTH: u32 = 384;
/// Отступ панели от краёв рабочей области.
pub const GAP: u32 = 12;
const PAD: u32 = 16;
/// Поле списка: карточки чуть шире заголовка.
const EDGE: u32 = 12;
/// Поле внутри карточки.
const IN: u32 = 12;

/// Состояние открытой панели.
pub struct Center {
    scroll: Scroll,
    /// Видимая часть списка в координатах панели и высота всего списка.
    view: Rect,
    content: u32,
    line: u32,
    bar: Option<ScrollBar>,
    /// Запись, которую надо показать целиком при следующей отрисовке.
    reveal: Option<u32>,
    /// Записи в порядке списка: по ним стенд называет места.
    order: Vec<u32>,
}

impl Default for Center {
    fn default() -> Self {
        Self { scroll: Scroll::new(), view: Rect::EMPTY, content: 0, line: 0, bar: None, reveal: None, order: Vec::new() }
    }
}

/// Раскладка одной записи.
struct Card {
    title: Vec<String>,
    text: Vec<String>,
    can_open: bool,
    open: bool,
    /// Подписи кнопок раскрытой записи: действие и второе.
    action: Option<String>,
    more: Option<String>,
    h: u32,
}

fn line_h(ctx: Ctx, role: Role) -> u32 {
    u32::from(ctx.face(role).line) + ctx.px(2)
}

fn measure(ctx: Ctx, note: &Note, w: u32) -> Card {
    let room = w.saturating_sub(ctx.px(IN * 2));
    let (short_title, cut_title) = wrap(ctx.face(Role::Label), &note.title, room, 2);
    let (short_text, cut_text) = wrap(ctx.face(Role::Caption), &note.text, room, 2);
    let action = note.action_label();
    let can_open = cut_title || cut_text || action.is_some();
    let open = note.open && can_open;
    let (title, text) = if open {
        (wrap(ctx.face(Role::Label), &note.title, room, 40).0, wrap(ctx.face(Role::Caption), &note.text, room, 200).0)
    } else {
        (short_title, short_text)
    };
    let mut h = ctx.px(8 + 24 + 4) + title.len() as u32 * line_h(ctx, Role::Label) + ctx.px(IN);
    if !text.is_empty() {
        h += ctx.px(2) + text.len() as u32 * line_h(ctx, Role::Caption);
    }
    let (action, more) = if open { (action, note.more.clone()) } else { (None, None) };
    if action.is_some() {
        h += ctx.px(10 + 32);
    }
    Card { title, text, can_open, open, action, more, h }
}

impl Center {
    /// Колесо над панелью: список едет.
    pub fn wheel(&mut self, clicks: i32) -> bool {
        self.scroll.wheel(clicks, self.view.h, self.content, self.line.max(1))
    }

    /// Нажатие на полосу прокрутки (координаты панели).
    pub fn press_bar(&mut self, x: i32, y: i32) {
        if let Some(bar) = self.bar {
            bar.press(&self.scroll, x, y);
        }
    }

    /// Полосу тянут. `true` — список сдвинулся.
    pub fn drag_bar(&mut self, x: i32, y: i32) -> bool {
        let before = self.scroll.offset();
        self.bar.is_some_and(|bar| bar.drag(&self.scroll, x, y)) && self.scroll.offset() != before
    }

    /// Отпустили.
    pub fn release_bar(&mut self) -> bool {
        self.scroll.release()
    }

    /// Показать запись `id` целиком.
    pub fn show(&mut self, id: u32) {
        self.reveal = Some(id);
    }

    /// Имя места для стенда: `center:note:0`, `center:quiet`.
    pub fn spot_name(&self, action: Action) -> Option<String> {
        let nth = |id: u32| self.order.iter().position(|note| *note == id).unwrap_or(0);
        Some(match action {
            Action::NoteToggle(id) => alloc::format!("center:note:{}", nth(id)),
            Action::NoteDrop(id) => alloc::format!("center:drop:{}", nth(id)),
            Action::NoteOpen(id) => alloc::format!("center:open:{}", nth(id)),
            Action::NoteMore(id) => alloc::format!("center:more:{}", nth(id)),
            Action::NoteBar => String::from("center:bar"),
            Action::ClearNotes => String::from("center:clear"),
            Action::Quiet => String::from("center:quiet"),
            Action::PowerSaving => String::from("center:saving"),
            Action::WifiSwitch => String::from("center:wifi"),
            Action::Mute => String::from("center:mute"),
            Action::Settings => String::from("center:settings"),
            _ => return None,
        })
    }

    /// Нарисовать панель целиком. `rows` и `slider` — места в координатах
    /// экрана (`origin` — левый верхний угол панели).
    pub fn draw(&mut self, ctx: Ctx, s: &mut Surface, origin: (i32, i32), rows: &mut Vec<(Rect, Action)>, slider: &mut Option<Rect>) {
        let p = ctx.palette;
        let px = |v: u32| ctx.px(v);
        let bounds = s.bounds();
        let (ox, oy) = origin;
        let left = px(PAD) as i32;
        let inner_w = bounds.w.saturating_sub(px(PAD * 2));

        let foot = footer(ctx, s, origin, rows, slider);

        // Заголовок и «Очистить всё».
        let notes = toast::notes();
        let head = Rect::new(left, px(12) as i32, inner_w, px(32));
        paint::text(ctx, s, Role::Title, left, paint::baseline(ctx, Role::Title, head), "Уведомления", p.ink);
        if !notes.is_empty() {
            let label = "Очистить всё";
            let w = ctx.face(Role::Body).width(label) + px(20);
            let clear = Rect::new(bounds.right() - px(EDGE) as i32 - w as i32, head.y, w, px(32));
            paint::button(ctx, s, clear, Weight::Ghost, "", false);
            paint::text_centered(ctx, s, Role::Body, clear, label, p.acc_ink);
            rows.push((clear.translate(ox, oy), Action::ClearNotes));
        }

        // Список — всё, что между заголовком и быстрыми настройками.
        let top = head.bottom() + px(8) as i32;
        let view = Rect::new(0, top, bounds.w, (foot - top).max(0) as u32);
        self.view = view;
        self.line = px(20);
        self.order = notes.iter().map(|note| note.id).collect();
        self.bar = None;
        if notes.is_empty() {
            self.content = 0;
            self.scroll.reset();
            let icon = px(28);
            let text_h = line_h(ctx, Role::Body);
            let y = view.y + (view.h.saturating_sub(icon + px(10) + text_h) / 2) as i32;
            iconset::draw(s, Fi::Bell, (bounds.w - icon) as i32 / 2, y, icon, p.ink5, 255);
            let line = Rect::new(left, y + (icon + px(10)) as i32, inner_w, text_h);
            paint::text_centered(ctx, s, Role::Body, line, "Новых уведомлений нет", p.ink4);
            return;
        }
        let gap = px(8);
        let total = |cards: &[Card]| cards.iter().map(|card| card.h + gap).sum::<u32>();
        let mut w = bounds.w.saturating_sub(px(EDGE * 2));
        let mut cards: Vec<Card> = notes.iter().map(|note| measure(ctx, note, w)).collect();
        if total(&cards) > view.h {
            // Место полосе прокрутки.
            w = w.saturating_sub(px(6));
            cards = notes.iter().map(|note| measure(ctx, note, w)).collect();
        }
        self.content = total(&cards);
        if let Some(id) = self.reveal.take() {
            let mut at = 0;
            for (note, card) in notes.iter().zip(&cards) {
                if note.id == id {
                    self.scroll.reveal(at, card.h.min(view.h), view.h);
                }
                at += (card.h + gap) as i32;
            }
        }
        self.scroll.clamp(view.h, self.content);
        self.bar = ScrollBar::vertical(ctx, view, self.content, &self.scroll);
        if let Some(bar) = self.bar {
            bar.draw(ctx, s, &self.scroll);
            // Раньше карточек: полоса ловит щелчок первой.
            rows.insert(0, (bar.track.translate(ox, oy), Action::NoteBar));
        }
        let mut y = view.y - self.scroll.offset();
        for (note, card) in notes.iter().zip(&cards) {
            let place = Rect::new(px(EDGE) as i32, y, w, card.h);
            y += (card.h + gap) as i32;
            let seen = place.intersect(&view);
            if seen.is_empty() {
                continue;
            }
            // Карточка рисуется отдельно: у края списка от неё видна часть, а
            // обрезать текст по высоте поверхность не умеет.
            let Some(mut own) = Surface::new(place.w, place.h, ctx.under) else { continue };
            for (rect, action) in draw_card(ctx, &mut own, note, card) {
                let on_panel = rect.translate(place.x, place.y).intersect(&view);
                if !on_panel.is_empty() {
                    rows.push((on_panel.translate(ox, oy), action));
                }
            }
            s.blit_from(&own, (seen.x, seen.y), seen.translate(-place.x, -place.y));
        }
    }
}

/// Одна запись на своей поверхности; места — внутри неё.
fn draw_card(ctx: Ctx, s: &mut Surface, note: &Note, card: &Card) -> Vec<(Rect, Action)> {
    let p = ctx.palette;
    let px = |v: u32| ctx.px(v);
    let bounds = s.bounds();
    let mut rows = Vec::new();
    let r = px(theme::R_CARD);
    let fill = p.btn.over(ctx.under);
    draw::rounded(s, bounds, r, fill, 255);
    draw::rounded_stroke(s, bounds, r, p.line2.color, p.line2.alpha);
    let ctx = ctx.on(fill);
    let left = px(IN) as i32;

    // Шапка: значок, кто и когда, «раскрыть», крестик.
    let head = Rect::new(left, px(8) as i32, bounds.w - px(IN * 2), px(24));
    let icon = px(16);
    note.art.draw(ctx, s, Rect::new(left, head.y + (head.h - icon) as i32 / 2, icon, icon));
    let button = px(24);
    let cross = Rect::new(bounds.right() - px(8) as i32 - button as i32, head.y, button, button);
    let glyph = px(10);
    glyphicon::draw(s, Icon::Close, cross.x + (button - glyph) as i32 / 2, cross.y + (button - glyph) as i32 / 2, glyph, p.ink3, 255);
    rows.push((cross, Action::NoteDrop(note.id)));
    let mut right = cross.x;
    if card.can_open {
        let chevron = Rect::new(right - button as i32, head.y, button, button);
        let glyph = px(14);
        let icon = if card.open { Fi::ChevronUp } else { Fi::ChevronDown };
        iconset::draw(s, icon, chevron.x + (button - glyph) as i32 / 2, chevron.y + (button - glyph) as i32 / 2, glyph, p.ink2, 255);
        right = chevron.x;
    }
    let tx = left + px(24) as i32;
    let when = toast::ago(note.at_ms);
    let when_w = ctx.face(Role::Caption).width(&when);
    let line = paint::baseline(ctx, Role::Caption, head);
    paint::text(ctx, s, Role::Caption, right - px(6) as i32 - when_w as i32, line, &when, p.ink4);
    let room = (right - px(6) as i32 - when_w as i32 - px(8) as i32 - tx).max(0) as u32;
    paint::text_clipped(ctx, s, Role::Caption, tx, line, room, &note.head, p.ink3);

    let mut y = head.bottom() + px(4) as i32;
    for line in &card.title {
        paint::text(ctx, s, Role::Label, left, y, line, p.ink);
        y += line_h(ctx, Role::Label) as i32;
    }
    if !card.text.is_empty() {
        y += px(2) as i32;
        for line in &card.text {
            paint::text(ctx, s, Role::Caption, left, y, line, p.ink2);
            y += line_h(ctx, Role::Caption) as i32;
        }
    }
    if let Some(label) = card.action.as_deref() {
        y += px(10) as i32;
        let face = ctx.face(Role::Label);
        let open = Rect::new(left, y, face.width(label) + px(28), px(32));
        paint::button(ctx, s, open, Weight::Primary, label, false);
        rows.push((open, Action::NoteOpen(note.id)));
        if let Some(label) = card.more.as_deref() {
            let more = Rect::new(open.right() + px(8) as i32, y, face.width(label) + px(28), px(32));
            paint::button(ctx, s, more, Weight::Normal, label, false);
            rows.push((more, Action::NoteMore(note.id)));
        }
    }
    if card.can_open {
        rows.push((bounds, Action::NoteToggle(note.id)));
    }
    rows
}

/// Быстрые настройки, прижатые к низу. Возвращает, где кончается список.
fn footer(ctx: Ctx, s: &mut Surface, (ox, oy): (i32, i32), rows: &mut Vec<(Rect, Action)>, slider: &mut Option<Rect>) -> i32 {
    let p = ctx.palette;
    let px = |v: u32| ctx.px(v);
    let bounds = s.bounds();
    let left = px(PAD) as i32;
    let inner_w = bounds.w.saturating_sub(px(PAD * 2));

    // Снизу вверх: питание и «Параметры», громкость, Wi-Fi, плитки.
    let mut y = bounds.h as i32 - px(8 + 36) as i32;
    let bottom = Rect::new(left, y, inner_w, px(36));
    let g = px(18);
    let (icon, power) = match crate::battery::get() {
        Some(state) => {
            let how = if state.charging {
                " · заряжается"
            } else if state.charger {
                " · от сети"
            } else {
                ""
            };
            (Fi::Battery, alloc::format!("Батарея {} %{how}", state.percent))
        }
        None => (Fi::Power, String::from("Питание от сети")),
    };
    iconset::draw(s, icon, left, bottom.y + (bottom.h - g) as i32 / 2, g, p.ink3, 255);
    paint::text(ctx, s, Role::Caption, left + px(32) as i32, paint::baseline(ctx, Role::Caption, bottom), &power, p.ink3);
    let label = "Параметры";
    let w = ctx.face(Role::Body).width(label) + px(18 + 8 + 20);
    let gear = Rect::new(bounds.right() - px(EDGE) as i32 - w as i32, bottom.y + px(2) as i32, w, px(32));
    glyphicon::draw(s, Icon::Settings, gear.x + px(10) as i32, gear.y + (gear.h - g) as i32 / 2, g, p.ink2, 255);
    paint::text(ctx, s, Role::Body, gear.x + px(10 + 18 + 8) as i32, paint::baseline(ctx, Role::Body, gear), label, p.ink2);
    rows.push((gear.translate(ox, oy), Action::Settings));

    if crate::sound::present() {
        y -= px(40) as i32;
        let row = Rect::new(left, y, inner_w, px(36));
        let track = super::traypop::volume_row(ctx, s, row, crate::sound::volume(), true, Fi::Volume);
        *slider = Some(track.translate(ox, oy));
        rows.push((Rect::new(row.x, row.y, px(24), row.h).translate(ox, oy), Action::Mute));
    }

    if crate::wifi::has_adapter() {
        y -= px(48 + 8) as i32;
        let on = crate::wifi::enabled();
        let tile = Rect::new(left, y, inner_w, px(48));
        let ctx = tile_back(ctx, s, tile, on);
        let look = super::wifiart::Look::of(crate::wifi::tray());
        super::wifiart::draw(s, tile.x + px(12) as i32, tile.y + px(13) as i32, px(22), look, if on { p.acc_ink } else { p.ink3 });
        let name = crate::wifi::connected().unwrap_or_else(|| String::from(if on { "Wi-Fi: не подключено" } else { "Wi-Fi выключен" }));
        let pill = switch(ctx, s, tile, tile.y + (tile.h - px(20)) as i32 / 2, on);
        let tx = tile.x + px(12 + 22 + 10) as i32;
        paint::text_clipped(ctx, s, Role::Label, tx, paint::baseline(ctx, Role::Label, tile), (pill.x - tx - px(8) as i32).max(0) as u32, &name, p.ink);
        rows.push((tile.translate(ox, oy), Action::WifiSwitch));
    }

    // Две плитки; на низком экране (150 % на 720 строк) — без пояснений.
    let brief = bounds.h < px(560);
    let tile_h = px(12 + 20 + 8 + 12) + line_h(ctx, Role::Label) + if brief { 0 } else { line_h(ctx, Role::Caption) * 2 };
    y -= (tile_h + px(8)) as i32;
    let gap = px(8);
    let tile_w = inner_w.saturating_sub(gap) / 2;
    let saving = crate::power::saving();
    let minutes = crate::power::SAVING_SCREEN_OFF_SECONDS / 60;
    let tiles = [
        (Fi::DoNotDisturb, "Не беспокоить", String::from("Карточки не всплывают, копятся здесь"), toast::quiet(), Action::Quiet),
        (Fi::BatterySaver, "Экономия энергии", alloc::format!("Экран гаснет через {minutes} мин, без анимации"), saving, Action::PowerSaving),
    ];
    for (n, (icon, label, note, on, action)) in tiles.into_iter().enumerate() {
        let tile = Rect::new(left + (n as u32 * (tile_w + gap)) as i32, y, tile_w, tile_h);
        let ctx = tile_back(ctx, s, tile, on);
        let tx = tile.x + px(12) as i32;
        let mut ty = tile.y + px(12) as i32;
        iconset::draw(s, icon, tx, ty, px(20), if on { p.acc_ink } else { p.ink2 }, 255);
        switch(ctx, s, tile, ty, on);
        ty += px(20 + 8) as i32;
        let room = tile.w - px(20);
        paint::text_clipped(ctx, s, Role::Label, tx, ty, room, label, p.ink);
        ty += line_h(ctx, Role::Label) as i32;
        if !brief {
            for line in wrap(ctx.face(Role::Caption), &note, room, 2).0 {
                paint::text(ctx, s, Role::Caption, tx, ty, &line, p.ink3);
                ty += line_h(ctx, Role::Caption) as i32;
            }
        }
        rows.push((tile.translate(ox, oy), action));
    }
    y -= px(12) as i32;
    draw::hline(s, px(1) as i32, y, bounds.w - px(2), p.line2.color, p.line2.alpha);
    y - px(4) as i32
}

/// Подложка плитки: включённая — с оттенком акцента.
fn tile_back(ctx: Ctx, s: &mut Surface, tile: Rect, on: bool) -> Ctx {
    let p = ctx.palette;
    let (fill, edge) = if on { (p.acctint, p.accline) } else { (p.btn, p.btnline) };
    let fill = fill.over(ctx.under);
    draw::rounded(s, tile, ctx.px(theme::R_CARD), fill, 255);
    draw::rounded_stroke(s, tile, ctx.px(theme::R_CARD), edge.color, edge.alpha);
    ctx.on(fill)
}

/// Переключатель у правого края плитки.
fn switch(ctx: Ctx, s: &mut Surface, tile: Rect, y: i32, on: bool) -> Rect {
    let pill = Rect::new(tile.right() - ctx.px(12 + 36) as i32, y, ctx.px(36), ctx.px(20));
    super::traypop::toggle(ctx, s, pill, on);
    pill
}
