//! Уведомления: карточка над треем и список, который открывает колокол.
//!
//! Карточка (72h-2, макет 19) выезжает справа, висит [`LIFETIME_MS`] и уезжает
//! обратно. Длинный текст переносится по словам; что не уместилось в
//! [`CARD_LINES`] строк — по щелчку открывается целиком в центре уведомлений
//! ([`super::notecenter`]).
//!
//! Запись списка (23.12) хранит всё, что было в карточке: текст целиком,
//! значок и действие. У записи о ходе работы есть ключ — номер уведомления
//! программы: новое с тем же ключом меняет её, а не добавляет ещё одну.
//!
//! Размеры из таблицы макета: ширина 364, скругление 8, поле 16, до панели и
//! до края 12; шапка — значок 16, «Пакеты», «сейчас» и крестик; заголовок
//! 14 полужирным, текст приглушённый; кнопки высотой 32 с зазором 8.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use mini_ui::glyphicon::{self, Icon};
use mini_ui::paint::{self, Ctx, Tone, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Rect, Surface, draw, theme};

use super::appicon::Art;
use super::notecenter::{Slide, wrap};

/// Сколько уведомление висит само; длинное — дольше ([`lifetime`]).
pub const LIFETIME_MS: u64 = 10_000;
/// Строк текста в карточке, не больше.
const CARD_LINES: usize = 6;

/// Время на чтение: 10 с и ещё по 50 мс на каждый знак сверх сотни, до 30 с.
fn lifetime(text: &str) -> u64 {
    (LIFETIME_MS + (text.chars().count() as u64).saturating_sub(100) * 50).min(30_000)
}

/// Что нажали.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Open,
    Close,
    Inside,
    /// The second button (29.11, [`Toast::with_more`]).
    More,
    /// «Показать полностью» (23.12).
    Expand,
}

/// Карточка на экране.
pub struct Toast {
    pub rect: Rect,
    surface: Surface,
    /// Командная строка программы и её права — для «Открыть».
    pub start: String,
    pub rights: fpk::Rights,
    pub until_ms: u64,
    open: Rect,
    close: Rect,
    cross: Rect,
    /// A Linux program's notification (29.11, `appnote`): clicks go back to it.
    pub note: Option<u32>,
    /// The second button, if any (29.11, [`Toast::with_more`]).
    more: Option<Rect>,
    /// Текст не уместился: строка «Показать полностью».
    expand: Option<Rect>,
    /// Её запись в списке.
    pub record: u32,
    /// Показать и при «Не беспокоить» (23.12): отказ диска, чужой на экране.
    pub important: bool,
    pub slide: Option<Slide>,
    pub offset: i32,
}

// ── Список ───────────────────────────────────────────────────────────────────

/// Действие записи: подпись кнопки и что запустить.
#[derive(Clone)]
pub struct Act {
    pub label: String,
    pub start: String,
    pub rights: fpk::Rights,
}

/// Уведомление в списке.
#[derive(Clone)]
pub struct Note {
    /// Номер записи — свой у каждой.
    pub id: u32,
    /// Номер уведомления программы (`appnote`), 0 — без него.
    pub key: u32,
    /// Чья запись о ходе: корень таблиц процесса; ноль — не о ходе работы.
    ongoing: u64,
    pub head: String,
    pub title: String,
    pub text: String,
    pub art: Art,
    pub action: Option<Act>,
    /// Вторая кнопка («Подробнее»).
    pub more: Option<String>,
    pub at_ms: u64,
    /// Раскрыта ли в списке.
    pub open: bool,
    seen: bool,
}

impl Note {
    /// Подпись действия, если оно ещё возможно.
    #[must_use]
    pub fn action_label(&self) -> Option<String> {
        let act = self.action.as_ref()?;
        (!act.start.is_empty() || super::appnote::alive(self.key)).then(|| act.label.clone())
    }
}

/// Что записать в список ([`record`]).
pub struct Entry<'a> {
    pub key: u32,
    /// Запись о ходе работы процесса (корень его таблиц), иначе ноль.
    pub ongoing: u64,
    pub head: &'a str,
    pub title: &'a str,
    pub text: &'a str,
    pub art: Art,
    pub action: Option<Act>,
    /// Тихая правка: запись остаётся на месте и не становится «новой».
    pub silent: bool,
}

/// Сколько уведомлений помнить.
const NOTES_MAX: usize = 50;

struct List {
    notes: Vec<Note>,
    next: u32,
}

/// История уведомлений — новые первыми.
static NOTES: crate::sync::SpinLock<List> = crate::sync::SpinLock::new(List { notes: Vec::new(), next: 1 });
/// Растёт с каждой переменой списка и режима: стол перерисовывает по ней
/// колокол и открытую панель.
static GENERATION: AtomicU32 = AtomicU32::new(1);
/// «Не беспокоить».
static QUIET: AtomicBool = AtomicBool::new(false);

fn changed() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

#[must_use]
pub fn generation() -> u32 {
    GENERATION.load(Ordering::Relaxed)
}

/// Записать уведомление; с ключом, который уже есть, — обновить ту запись.
/// Ответ — номер записи.
pub fn record(entry: Entry) -> u32 {
    let mut pushed_out = None;
    let id = {
        let mut list = NOTES.lock();
        let now = crate::time::uptime_ms();
        // То же самое ещё раз (накопитель вставили снова, обновление всё ещё
        // ждёт) — та же запись, а не вторая. Запись, ответа на которую ждёт её
        // программа, чужому номеру не отдаётся.
        let same = |note: &Note| {
            note.head == entry.head && note.title == entry.title && note.text == entry.text && !super::appnote::alive(note.key) && !super::appnote::alive(entry.key)
        };
        let found = list.notes.iter().position(|note| entry.key != 0 && note.key == entry.key).or_else(|| list.notes.iter().position(same));
        if let Some(at) = found {
            let note = &mut list.notes[at];
            note.key = entry.key;
            note.ongoing = entry.ongoing;
            note.head = String::from(entry.head);
            note.title = String::from(entry.title);
            note.text = String::from(entry.text);
            note.art = entry.art;
            note.action = entry.action;
            note.at_ms = now;
            let id = note.id;
            if !entry.silent {
                note.seen = false;
                let note = list.notes.remove(at);
                list.notes.insert(0, note);
            }
            id
        } else {
            if list.notes.try_reserve(1).is_err() {
                return 0;
            }
            let id = list.next;
            list.next = list.next.wrapping_add(1).max(1);
            let note = Note {
                id,
                key: entry.key,
                ongoing: entry.ongoing,
                head: String::from(entry.head),
                title: String::from(entry.title),
                text: String::from(entry.text),
                art: entry.art,
                action: entry.action,
                more: None,
                at_ms: now,
                open: false,
                seen: false,
            };
            list.notes.insert(0, note);
            if list.notes.len() > NOTES_MAX {
                pushed_out = list.notes.pop();
            }
            id
        }
    };
    if let Some(note) = pushed_out {
        super::appnote::dismissed(note.key);
    }
    changed();
    id
}

/// Уведомления, новые первыми.
#[must_use]
pub fn notes() -> Vec<Note> {
    NOTES.lock().notes.clone()
}

/// Сколько ещё не видели.
#[must_use]
pub fn unread() -> usize {
    NOTES.lock().notes.iter().filter(|note| !note.seen).count()
}

/// Человек открыл список.
pub fn mark_seen() {
    let mut fresh = false;
    for note in &mut NOTES.lock().notes {
        fresh |= !note.seen;
        note.seen = true;
    }
    if fresh {
        changed();
    }
}

/// Есть ли запись уведомления `key`.
#[must_use]
pub fn has_key(key: u32) -> bool {
    key != 0 && NOTES.lock().notes.iter().any(|note| note.key == key)
}

/// Раскрыть или свернуть запись. Ответ — раскрыта ли.
pub fn toggle(id: u32) -> bool {
    let mut list = NOTES.lock();
    list.notes.iter_mut().find(|note| note.id == id).is_some_and(|note| {
        note.open = !note.open;
        note.open
    })
}

/// Раскрыть запись.
pub fn expand(id: u32) {
    if let Some(note) = NOTES.lock().notes.iter_mut().find(|note| note.id == id) {
        note.open = true;
    }
}

/// Забрать запись из списка.
pub fn take(id: u32) -> Option<Note> {
    let note = {
        let mut list = NOTES.lock();
        let at = list.notes.iter().position(|note| note.id == id)?;
        list.notes.remove(at)
    };
    changed();
    Some(note)
}

/// Убрать запись уведомления `key` — просит его программа.
pub fn drop_key(key: u32) {
    let gone = {
        let mut list = NOTES.lock();
        list.notes.iter().position(|note| key != 0 && note.key == key).map(|at| list.notes.remove(at))
    };
    if gone.is_some() {
        changed();
    }
}

/// Процесс кончился: записи о ходе его работы больше никто не закончит —
/// кроме тех, чей итог (`results`) уже ждёт стола.
pub fn owner_ended(owner: u64, results: &[u32]) {
    let gone: Vec<Note> = {
        let mut list = NOTES.lock();
        for note in &mut list.notes {
            if results.contains(&note.key) {
                note.ongoing = 0;
            }
        }
        let mut gone = Vec::new();
        while let Some(at) = list.notes.iter().position(|note| owner != 0 && note.ongoing == owner) {
            gone.push(list.notes.remove(at));
        }
        gone
    };
    for note in &gone {
        crate::kprintln!("  notify      : #{} '{}' removed: its program ended", note.key, note.title);
    }
    if !gone.is_empty() {
        changed();
    }
}

/// Забыть все («Очистить всё», выход из сеанса).
pub fn clear_notes() {
    let gone = core::mem::take(&mut NOTES.lock().notes);
    for note in &gone {
        super::appnote::dismissed(note.key);
    }
    changed();
}

/// Включено ли «Не беспокоить».
#[must_use]
pub fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

/// `quiet=` настроек (`prefs::apply`).
pub fn adopt_quiet(on: bool) {
    if QUIET.swap(on, Ordering::Relaxed) != on {
        changed();
    }
}

/// Переключить «Не беспокоить» и запомнить.
pub fn set_quiet(on: bool) {
    adopt_quiet(on);
    crate::kprintln!("  desktop     : do not disturb {}", if on { "on" } else { "off" });
    if let Err(err) = super::prefs::store_line("quiet", if on { "on" } else { "off" }) {
        crate::kprintln!("  desktop     : do not disturb not saved: {err}");
    }
}

/// «сейчас», «5 мин назад», «2 ч назад», «3 дн назад».
#[must_use]
pub fn ago(at_ms: u64) -> String {
    let minutes = crate::time::uptime_ms().saturating_sub(at_ms) / 60_000;
    match minutes {
        0 => String::from("сейчас"),
        1..=59 => alloc::format!("{minutes} мин назад"),
        60..=1439 => alloc::format!("{} ч назад", minutes / 60),
        _ => alloc::format!("{} дн назад", minutes / 1440),
    }
}

// ── Карточка ─────────────────────────────────────────────────────────────────

/// Что нарисовать слева от текста.
enum Picture<'a> {
    Program(&'a Art),
    Thumb(&'a Surface),
}

/// Кнопка, которая ничего не открывает, а лишь убирает карточку.
fn action_of(label: &str, start: &str, rights: fpk::Rights) -> Option<Act> {
    (!start.is_empty()).then(|| Act { label: String::from(label), start: String::from(start), rights })
}

impl Toast {
    #[must_use]
    pub fn new(caption: &str, art: &Art, start: String, rights: fpk::Rights, area: Rect, panel_top: i32, scale: mini_ui::Scale) -> Option<Self> {
        let title = alloc::format!("{caption} установлен");
        Self::notice("Пакеты", &title, "Программа готова к запуску.", "Открыть", art, start, rights, area, panel_top, scale)
    }

    /// Any notification with one action (22.11, «Запись сохранена» —
    /// «Открыть папку»): `head` over the card, `title` and `text` beside the
    /// program icon, `open` runs `start` with `rights`. Goes to the list too.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn notice(head: &str, title: &str, text: &str, open: &str, art: &Art, start: String, rights: fpk::Rights, area: Rect, panel_top: i32, scale: mini_ui::Scale) -> Option<Self> {
        let record = record(Entry { key: 0, ongoing: 0, head, title, text, art: art.clone(), action: action_of(open, &start, rights), silent: false });
        Self::card(record, head, title, text, open, art, start, rights, area, panel_top, scale)
    }

    /// The card alone, of the entry `record` already in the list.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn card(record: u32, head: &str, title: &str, text: &str, open: &str, art: &Art, start: String, rights: fpk::Rights, area: Rect, panel_top: i32, scale: mini_ui::Scale) -> Option<Self> {
        Self::build(record, art, head, title, text, open, &Picture::Program(art), start, rights, area, panel_top, scale)
    }

    /// A notification with a picture (28.11, «Ножницы»: <Снимок скопирован
    /// в буфер обмена>): a small header with a camera, then a miniature of
    /// the snip on the left (`thumb`, already small) with `title` and `text`
    /// beside it; the button `open` and a click on the card run `start`.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn picture(head: &str, title: &str, text: &str, open_label: &str, thumb: &Surface, start: String, area: Rect, panel_top: i32, scale: mini_ui::Scale) -> Option<Self> {
        let rights = fpk::Rights::ALL;
        let art = Art::Tile(Icon::Camera, Tone::Accent);
        let record = record(Entry { key: 0, ongoing: 0, head, title, text, art: art.clone(), action: action_of(open_label, &start, rights), silent: false });
        Self::build(record, &art, head, title, text, open_label, &Picture::Thumb(thumb), start, rights, area, panel_top, scale)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        record: u32,
        head_art: &Art,
        head_text: &str,
        title: &str,
        text: &str,
        open_label: &str,
        picture: &Picture,
        start: String,
        rights: fpk::Rights,
        area: Rect,
        panel_top: i32,
        scale: mini_ui::Scale,
    ) -> Option<Self> {
        let ctx = Ctx::scaled(scale);
        let p = ctx.palette;
        let px = |value: u32| value * scale;
        let w = px(364).min(area.w.saturating_sub(px(24))).max(px(200));
        let left = px(16) as i32;
        let (pw, ph) = match picture {
            Picture::Program(_) => (px(36), px(40)),
            Picture::Thumb(thumb) => (thumb.width(), thumb.height().max(px(40))),
        };
        let tx = left + (pw + px(14)) as i32;
        let room = (w as i32 - px(16) as i32 - tx).max(px(60) as i32) as u32;
        let title_h = u32::from(ctx.face(Role::Label).line) + px(2);
        let line_h = u32::from(ctx.face(Role::Caption).line) + px(2);
        let (title_lines, cut_title) = wrap(ctx.face(Role::Label), title, room, 2);
        let (lines, cut_text) = wrap(ctx.face(Role::Caption), text, room, CARD_LINES);
        let cut = cut_title || cut_text;
        let words_h = title_lines.len() as u32 * title_h + px(2) + (lines.len() as u32 + u32::from(cut)) * line_h;
        let body_h = ph.max(words_h);
        let h = px(16 + 20 + 12) + body_h + px(16 + 32 + 16);
        let rect = Rect::new(area.right() - px(12) as i32 - w as i32, panel_top - px(12) as i32 - h as i32, w, h);
        let fill = p.tb1.over(p.tb2.color);
        let mut surface = Surface::new(w, h, fill)?;
        let ctx = ctx.on(fill);
        let bounds = surface.bounds();
        draw::rounded_stroke(&mut surface, bounds, px(theme::R_WINDOW), p.line3.color, p.line3.alpha);
        let s = &mut surface;

        // Шапка: значок, кто говорит, «сейчас», крестик.
        let head = Rect::new(left, px(16) as i32, w - px(32), px(20));
        let small = Rect::new(left, head.y + px(2) as i32, px(16), px(16));
        match (head_text, super::appicon::design("packages")) {
            ("Пакеты", Some(image)) => image.draw(s, small),
            _ => head_art.draw(ctx, s, small),
        }
        let cross = Rect::new(head.right() - px(24) as i32, head.y - px(2) as i32, px(24), px(24));
        let glyph = px(10);
        glyphicon::draw(s, Icon::Close, cross.x + (cross.w as i32 - glyph as i32) / 2, cross.y + (cross.h as i32 - glyph as i32) / 2, glyph, p.ink3, 255);
        let now = "сейчас";
        let now_x = cross.x - px(8) as i32;
        paint::text_right(ctx, s, Role::Caption, now_x, paint::baseline(ctx, Role::Caption, head), now, p.ink4);
        let hx = left + px(24) as i32;
        let head_room = (now_x - ctx.face(Role::Caption).width(now) as i32 - px(8) as i32 - hx).max(0) as u32;
        paint::text_clipped(ctx, s, Role::Caption, hx, paint::baseline(ctx, Role::Caption, head), head_room, head_text, p.ink3);

        // Тело: картинка слева, заголовок и текст по словам.
        let body_y = head.bottom() + px(12) as i32;
        match picture {
            Picture::Program(art) => art.draw(ctx, s, Rect::new(left, body_y + px(2) as i32, px(36), px(36))),
            Picture::Thumb(thumb) => {
                s.fill(Rect::new(left - 1, body_y - 1, thumb.width() + 2, thumb.height() + 2), p.line3.color);
                s.blit_from(thumb, (left, body_y), thumb.bounds());
            }
        }
        let mut y = body_y;
        for line in &title_lines {
            paint::text(ctx, s, Role::Label, tx, y, line, p.ink);
            y += title_h as i32;
        }
        y += px(2) as i32;
        for line in &lines {
            paint::text(ctx, s, Role::Caption, tx, y, line, p.ink3);
            y += line_h as i32;
        }
        let expand = cut.then(|| {
            let label = "Показать полностью";
            paint::text(ctx, s, Role::Caption, tx, y, label, p.acc_ink);
            Rect::new(tx, y, ctx.face(Role::Caption).width(label), line_h)
        });

        // Кнопки. Открывать нечего — одна «Закрыть».
        let by = body_y + body_h as i32 + px(16) as i32;
        let face = ctx.face(Role::Label);
        let idle = open_label.is_empty() || (start.is_empty() && matches!(open_label, "Понятно" | "OK"));
        let (open, close) = if idle {
            (Rect::new(left, by, 0, 0), Rect::new(left, by, face.width("Закрыть") + px(32), px(32)))
        } else {
            let open = Rect::new(left, by, face.width(open_label) + px(32), px(32));
            paint::button(ctx, s, open, Weight::Primary, open_label, false);
            (open, Rect::new(open.right() + px(8) as i32, by, face.width("Закрыть") + px(32), px(32)))
        };
        paint::button(ctx, s, close, Weight::Normal, "Закрыть", false);

        let at = |r: Rect| r.translate(rect.x, rect.y);
        Some(Self {
            rect,
            surface,
            start,
            rights,
            until_ms: crate::time::uptime_ms() + lifetime(text),
            open: at(open),
            close: at(close),
            cross: at(cross),
            note: None,
            more: None,
            expand: expand.map(at),
            record,
            important: false,
            slide: None,
            offset: 0,
        })
    }

    /// Показать и при «Не беспокоить».
    #[must_use]
    pub fn important(mut self) -> Self {
        self.important = true;
        self
    }

    /// A second button in place of «Закрыть» (29.11, «Подробнее» of «Система
    /// перезапустилась после ошибки»); the cross in the header still closes.
    /// What it does is the caller's: [`Hit::More`].
    #[must_use]
    pub fn with_more(mut self, label: &str, scale: mini_ui::Scale) -> Self {
        let ctx = Ctx::scaled(scale);
        let p = ctx.palette;
        let px = |value: u32| value * scale;
        let fill = p.tb1.over(p.tb2.color);
        let ctx = ctx.on(fill);
        let (ox, oy) = (self.rect.x, self.rect.y);
        let old = self.close.translate(-ox, -oy);
        self.surface.fill(old, fill);
        let more = Rect::new(old.x, old.y, ctx.face(Role::Label).width(label) + px(32), px(32));
        paint::button(ctx, &mut self.surface, more, Weight::Normal, label, false);
        self.more = Some(more.translate(ox, oy));
        self.close = Rect::new(0, 0, 0, 0);
        if let Some(note) = NOTES.lock().notes.iter_mut().find(|note| note.id == self.record) {
            note.more = Some(String::from(label));
        }
        self
    }

    /// The card of a program's notification `id` (29.11, `appnote`).
    #[must_use]
    pub fn with_note(mut self, id: u32) -> Self {
        self.note = Some(id);
        self
    }

    /// Move the card (and its buttons) to `rect.x, rect.y`.
    pub fn move_to(&mut self, rect: Rect) {
        let (dx, dy) = (rect.x - self.rect.x, rect.y - self.rect.y);
        self.rect = self.rect.translate(dx, dy);
        self.open = self.open.translate(dx, dy);
        self.close = self.close.translate(dx, dy);
        self.cross = self.cross.translate(dx, dy);
        self.more = self.more.map(|more| more.translate(dx, dy));
        self.expand = self.expand.map(|expand| expand.translate(dx, dy));
    }

    #[must_use]
    pub const fn surface(&self) -> &Surface {
        &self.surface
    }

    /// Где карточка нарисована сейчас, на пути выезда.
    #[must_use]
    pub fn shown(&self) -> Rect {
        self.rect.translate(self.offset, 0)
    }

    /// Места карточки для стенда.
    #[must_use]
    pub fn spots(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut push = |name: &str, r: Rect| out.push(alloc::format!("toast:{name} at {},{} {}x{}", r.x, r.y, r.w, r.h));
        push("card", self.rect);
        push(if self.open.w == 0 { "close" } else { "open" }, if self.open.w == 0 { self.close } else { self.open });
        push("cross", self.cross);
        if let Some(rect) = self.expand {
            push("expand", rect);
        }
        out
    }

    #[must_use]
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        if self.open.contains(x, y) {
            Some(Hit::Open)
        } else if self.more.is_some_and(|more| more.contains(x, y)) {
            Some(Hit::More)
        } else if self.close.contains(x, y) || self.cross.contains(x, y) {
            Some(Hit::Close)
        } else if self.rect.contains(x, y) {
            // Обрезанную карточку раскрывает щелчок в любом её месте.
            Some(if self.expand.is_some() { Hit::Expand } else { Hit::Inside })
        } else {
            None
        }
    }
}
