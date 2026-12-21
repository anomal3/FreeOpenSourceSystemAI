//! Запасные глифы терминала (21.12, TUI ИИ-агентов).
//!
//! # Почему был `?`
//!
//! Сетка терминала рисует начертанием `Mono` из `mini_ui::typeface` — это
//! JetBrains Mono, растеризованный заранее (`tools/font/genfont.py`) для
//! набора знаков интерфейса: латиница, кириллица, пара десятков стрелок и
//! рамок. Знака вне набора у начертания нет, и `Face::glyph` отдавал глиф
//! `?`. Claude Code (Ink) ставит в приглашение и меню `❯` (U+276F), в
//! спиннер `✢✳✶✻✽`, в дерево `⎿` — всё мимо набора; `●` и `…` в набор
//! входили, `└` рисует `boxdraw`, поэтому они и были видны.
//!
//! # Что вместо
//!
//! Знак, которого нет в начертании, растеризуется здесь же, на ходу, из
//! TrueType системы (`crates/ttf`) — по цепочке JetBrains Mono (тот же
//! шрифт, что у сетки: `❯❮⇧⌘⌥◆■▶`), DejaVu Sans Mono (стрелки, Dingbats,
//! Misc Technical, геометрия, `★☐☑☒`), DejaVu Sans (то, чего нет в
//! моноширинных: `⋮`, часть Dingbats) — в размер ячейки: высота строки
//! шрифта = высота ячейки, шире ячейки (двух у широкого знака) — уменьшается,
//! ставится по середине на базовую линию сетки. Шрифты лежат в
//! `/usr/share/fonts/fossai` всегда (`cbuild::SYSTEM_FONTS`); лицензии:
//! JetBrains Mono — SIL OFL 1.1, DejaVu — свободная лицензия Bitstream Vera
//! с дополнениями DejaVu (public domain), обе разрешают встраивание и
//! распространение. Брайль (спиннеры `⠋⠙⠹`) и блоки рисует `boxdraw`, знаки,
//! которых нет нигде (`⎿⏺⏵⏸❗`), — близким знаком (`boxdraw::substitute`).
//!
//! Растр кэшируется по знаку и размеру ячейки. Знака нет ни в одном шрифте —
//! сетка рисует пустую рамку, а в журнале один раз на знак
//! `terminal    : no glyph for U+XXXX` (сценарий `term-tui` проверяет, что
//! таких строк нет).

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};

use mini_ui::{Color, Rect, Surface};

use crate::kprintln;
use crate::sync::SpinLock;

/// Шрифты по порядку: файл и имя для журнала.
const FONTS: [(&str, &str); 3] = [
    ("/usr/share/fonts/fossai/JetBrainsMono.ttf", "JetBrains Mono"),
    ("/usr/share/fonts/fossai/DejaVuSansMono.ttf", "DejaVu Sans Mono"),
    ("/usr/share/fonts/fossai/DejaVuSans.ttf", "DejaVu Sans"),
];

struct Fonts(Vec<(ttf::Font, &'static str)>);

/// Загруженные шрифты (раз и навсегда: 1,3 МБ на машину, а не на окно).
static FONTS_LOADED: AtomicPtr<Fonts> = AtomicPtr::new(core::ptr::null_mut());

/// Растр знака в ячейке: смещение от левого верхнего угла места, размер,
/// покрытие 0..255.
struct Cached {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    coverage: Vec<u8>,
}

/// Кэш: (знак, ширина места, высота, базовая линия) -> растр; `None` —
/// глифа нет нигде.
static CACHE: SpinLock<BTreeMap<u64, Option<Box<Cached>>>> = SpinLock::new(BTreeMap::new());

/// Больше стольких растров кэш не держит (сменили масштаб — старые прочь).
const CACHE_MAX: usize = 4096;

/// Знаков, нарисованных запасным шрифтом, и знаков без глифа (разных).
static FROM_FONT: AtomicU32 = AtomicU32::new(0);
static MISSING: AtomicU32 = AtomicU32::new(0);
/// Последние знаки без глифа — для `term glyphs`.
static MISSING_LIST: SpinLock<Vec<char>> = SpinLock::new(Vec::new());

/// Когда загрузка пробовалась последний раз (мс) и сколько раз.
static TRIED_AT: AtomicU64 = AtomicU64::new(0);
static TRIES: AtomicU32 = AtomicU32::new(0);

/// Строк журнала о знаках не больше стольких — дальше только счётчики.
const LOG_LINES: u32 = 64;
static LOGGED: AtomicU32 = AtomicU32::new(0);

fn fonts() -> Option<&'static Fonts> {
    let raw = FONTS_LOADED.load(Ordering::Acquire);
    // SAFETY: указатель — `Box::leak` из [`load`], не освобождается никогда.
    (!raw.is_null()).then(|| unsafe { &*raw })
}

/// Загрузить шрифты и отдать сетке запасной рисовальщик. Зовут подъём стола
/// и (если файлов тогда ещё не было — том не смонтирован) шаг терминала,
/// не чаще раза в 5 с и не больше 12 раз. Вне замка стола: чтение файла.
pub fn load() {
    if fonts().is_some() {
        return;
    }
    let now = crate::time::uptime_ms();
    let tries = TRIES.load(Ordering::Relaxed);
    if tries >= 12 || (tries > 0 && now.saturating_sub(TRIED_AT.load(Ordering::Relaxed)) < 5_000) {
        return;
    }
    TRIES.fetch_add(1, Ordering::Relaxed);
    TRIED_AT.store(now, Ordering::Relaxed);
    let mut list = Vec::new();
    let mut bytes = 0usize;
    for (path, name) in FONTS {
        if let Some(Ok((data, _))) = crate::fs::read(path, 4 << 20) {
            let size = data.len();
            if let Some(font) = ttf::Font::parse(data) {
                bytes += size;
                list.push((font, name));
            }
        }
    }
    if list.is_empty() {
        if tries == 0 {
            kprintln!("  terminal    : no fallback fonts yet in /usr/share/fonts/fossai, retrying");
        }
        return;
    }
    let names: Vec<&str> = list.iter().map(|(_, name)| *name).collect();
    let leaked: &'static mut Fonts = Box::leak(Box::new(Fonts(list)));
    FONTS_LOADED.store(leaked, Ordering::Release);
    mini_ui::text::set_glyph_fallback(draw);
    kprintln!("  terminal    : fallback glyphs from {} ({} KiB)", names.join(", "), bytes / 1024);
}

/// Запасной рисовальщик сетки ([`mini_ui::text::GlyphFallback`]).
fn draw(surface: &mut Surface, place: Rect, ascent: u32, ch: char, color: Color) -> bool {
    if place.w == 0 || place.h == 0 {
        return false;
    }
    let key = (u64::from(ch as u32) << 40) | (u64::from(place.w.min(0xFFF)) << 28) | (u64::from(place.h.min(0xFFF)) << 16) | u64::from(ascent.min(0xFFFF));
    {
        let cache = CACHE.lock();
        if let Some(found) = cache.get(&key) {
            return match found {
                Some(glyph) => {
                    blit(surface, place, glyph, color);
                    true
                }
                None => false,
            };
        }
    }
    // Растеризация — без замка кэша: шрифты неизменны и общие.
    let made = rasterize(ch, place.w, place.h, ascent);
    let drawn = match &made {
        Some((glyph, _)) => {
            blit(surface, place, glyph, color);
            true
        }
        None => false,
    };
    let from = made.as_ref().map(|(_, from)| *from);
    let fresh = {
        let mut cache = CACHE.lock();
        if cache.len() >= CACHE_MAX {
            cache.clear();
        }
        cache.insert(key, made.map(|(glyph, _)| Box::new(glyph))).is_none()
    };
    if fresh {
        note(ch, from);
    }
    drawn
}

/// Записать в журнал и счётчики первый раз встреченный знак.
fn note(ch: char, from: Option<&'static str>) {
    let first = !seen_before(ch);
    if !first {
        return;
    }
    match from {
        Some(name) => {
            FROM_FONT.fetch_add(1, Ordering::Relaxed);
            if LOGGED.fetch_add(1, Ordering::Relaxed) < LOG_LINES {
                kprintln!("  terminal    : glyph U+{:04X} from {name}", ch as u32);
            }
        }
        None => {
            MISSING.fetch_add(1, Ordering::Relaxed);
            {
                let mut list = MISSING_LIST.lock();
                if list.len() < 32 {
                    list.push(ch);
                }
            }
            if LOGGED.fetch_add(1, Ordering::Relaxed) < LOG_LINES {
                kprintln!("  terminal    : no glyph for U+{:04X}", ch as u32);
            }
        }
    }
}

/// Встречался ли знак раньше (в любом размере). Счётчики — по знакам, а не
/// по размерам ячеек.
fn seen_before(ch: char) -> bool {
    static SEEN: SpinLock<Vec<u32>> = SpinLock::new(Vec::new());
    let mut seen = SEEN.lock();
    match seen.binary_search(&(ch as u32)) {
        Ok(_) => true,
        Err(at) => {
            if seen.len() < 8192 {
                seen.insert(at, ch as u32);
            }
            false
        }
    }
}

/// Растр знака для места `w`×`h` с базовой линией `ascent` от верха: из
/// первого шрифта, где знак есть.
fn rasterize(ch: char, w: u32, h: u32, ascent: u32) -> Option<(Cached, &'static str)> {
    let fonts = fonts()?;
    for (font, name) in &fonts.0 {
        if font.glyph_index(ch) == 0 {
            continue;
        }
        let line = font.line_metrics(1.0).line;
        if line <= 0.0 {
            continue;
        }
        // Высота строки шрифта — высота ячейки.
        let mut px = h as f32 / line;
        let mut bitmap = font.rasterize(ch, px);
        if bitmap.width == 0 || bitmap.height == 0 {
            // Пробельный знак шрифта: рисовать нечего, но знак есть.
            return Some((Cached { x: 0, y: 0, w: 0, h: 0, coverage: Vec::new() }, name));
        }
        // Не влезает в ширину места (или в высоту) — меньше кегль.
        let room_w = w.saturating_sub(1).max(1) as f32;
        let fit = (room_w / bitmap.width as f32).min(h as f32 / bitmap.height as f32);
        if fit < 1.0 {
            px *= fit * 0.98;
            bitmap = font.rasterize(ch, px);
            if bitmap.width == 0 || bitmap.height == 0 {
                continue;
            }
        }
        let bw = bitmap.width.min(w);
        let bh = bitmap.height.min(h);
        let x = ((w - bw) / 2) as i32;
        // На базовую линию сетки, но внутри ячейки.
        let mut y = ascent as i32 + bitmap.top;
        if y + bh as i32 > h as i32 {
            y = h as i32 - bh as i32;
        }
        y = y.max(0);
        let mut coverage = Vec::with_capacity((bw * bh) as usize);
        for row in 0..bh {
            let start = (row * bitmap.width) as usize;
            coverage.extend_from_slice(&bitmap.coverage[start..start + bw as usize]);
        }
        return Some((Cached { x, y, w: bw, h: bh, coverage }, name));
    }
    None
}

fn blit(surface: &mut Surface, place: Rect, glyph: &Cached, color: Color) {
    for row in 0..glyph.h {
        let py = place.y + glyph.y + row as i32;
        if py < 0 || py >= surface.height() as i32 {
            continue;
        }
        for col in 0..glyph.w {
            let px = place.x + glyph.x + col as i32;
            if px < 0 || px >= surface.width() as i32 {
                continue;
            }
            let level = glyph.coverage[(row * glyph.w + col) as usize];
            if level == 0 {
                continue;
            }
            let (px, py) = (px as u32, py as u32);
            let under = Color::from_pixel(surface.get(px, py));
            surface.put(px, py, under.mix(color, level).pixel());
        }
    }
}

/// Сводка для `term glyphs`: шрифты, сколько знаков взято из них, каких нет.
#[must_use]
pub fn summary() -> String {
    let fonts = fonts().map_or_else(|| String::from("not loaded"), |fonts| fonts.0.iter().map(|(_, name)| *name).collect::<Vec<_>>().join(", "));
    let missing: String = MISSING_LIST.lock().iter().map(|ch| alloc::format!(" U+{:04X}", *ch as u32)).collect();
    alloc::format!(
        "fallback fonts: {fonts}; {} symbol(s) from them, {} without a glyph{}",
        FROM_FONT.load(Ordering::Relaxed),
        MISSING.load(Ordering::Relaxed),
        if missing.is_empty() { String::new() } else { alloc::format!(":{missing}") }
    )
}


/// Знаки TUI ИИ-агентов и CLI, которые терминал обязан рисовать (21.12):
/// спиннеры Claude Code (`·✢✳✶✻✽`) и Брайля, полосы прогресса, приглашение
/// и меню Ink (`❯`), отметки, стрелки, Misc Technical (`⎿⏺⏵⏸`), рамки.
pub const TEST_LINES: [(&str, &str); 8] = [
    ("spinner", "· ✢ ✳ ✶ ✻ ✽  ⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏ ⣾ ⣽ ⣻ ⢿ ⡿ ⣟ ⣯ ⣷"),
    ("progress", "█ ▉ ▊ ▋ ▌ ▍ ▎ ▏ ░ ▒ ▓ ▀ ▄ ▐ ▖ ▗ ▘ ▝"),
    ("prompt", "❯ ❮ › ‹ ● ○ ◆ ◇ ◉ ◯ ■ □ ▪ ▫ ▲ ▶ ▼ ◀ ★ ☆ • ⋮ ⋯ …"),
    ("marks", "✓ ✔ ✗ ✘ ✕ ✖ ☐ ☑ ☒ ❗ ✅ ❌ ⚠ ✦ ✧ ※"),
    ("arrows", "← ↑ → ↓ ↔ ↕ ↖ ↗ ↘ ↙ ↵ ↳ ⇧ ⇥ ⇤ ⇐ ⇒ ⏎"),
    ("technical", "⎿ ⏺ ⏵ ⏴ ⏸ ⏹ ⏶ ⏷ ⌘ ⌥ ⌃ ⌫ ⌦ ⎋ ⏏ ⌛ ⏳"),
    ("box", "┌─┬─┐ ╭─╮ ╔═╦═╗ ├─┼─┤ ║ │ ╰─╯ ╚═╩═╝ └─┴─┘ ┄ ┆"),
    ("math", "≤ ≥ ≠ ± × ÷ ∞ √ ∑ ≈ ∈ ∀ ∃ ¬ ∧ ∨"),
];

/// Есть ли у знака рисунок в терминале: рамки и Брайль рисует `boxdraw`,
/// остальное — начертание сетки или запасной шрифт (после замены
/// `boxdraw::substitute`).
#[must_use]
pub fn covered(ch: char) -> bool {
    if ch == ' ' {
        return true;
    }
    let ch = mini_ui::boxdraw::substitute(ch);
    if mini_ui::boxdraw::covers(ch) || (mini_ui::typeface::data::MONONORMAL.has(ch) && !matches!(ch, '✓' | '✗' | '○')) {
        return true;
    }
    fonts().is_some_and(|fonts| fonts.0.iter().any(|(font, _)| font.glyph_index(ch) != 0))
}
