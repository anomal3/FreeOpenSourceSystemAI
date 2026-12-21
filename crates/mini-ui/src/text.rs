//! Текст на поверхности: глифы и сетка символов с прокруткой.
//!
//! Растровый шрифт — [`crate::font`]: массив из восьми байт на глиф, по байту
//! на строку. Рисуется он не в фреймбуфер, а в [`Surface`], и из этого следует
//! всё остальное — прокрутку можно сделать сдвигом пикселей, потому что
//! поверхность, в отличие от экрана, читается.
//!
//! # Учёт изменённого
//!
//! [`TextGrid`] запоминает, какая область поверхности изменилась с прошлого
//! [`TextGrid::take_damage`]. Это не преждевременная оптимизация: набор одной
//! строки меняет одну строку ячеек, и вывести на экран 900×16 пикселей вместо
//! 900×520 — разница в тридцать раз на каждое нажатие клавиши. Разница
//! чувствуется руками: экран — память устройства, и запись в него стоит дорого.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::boxdraw;
use crate::font;
use crate::typeface::{self, Face};
use crate::wcwidth;
use crate::{Color, Rect, Surface};

/// Вторая ячейка широкого знака (21.12): иероглиф и эмодзи занимают две
/// ячейки, как у `wcwidth` Linux; во второй лежит этот знак, рисует её
/// первая. Управляющие знаки в ячейки не попадают (см. `write_char`), так
/// что с напечатанным его не спутать.
const WIDE_TAIL: char = '\0';

/// Запасной рисовальщик знака, которого нет в растровом начертании сетки
/// (21.12): ядро растеризует его из TrueType системы (`DejaVu Sans Mono`,
/// `DejaVu Sans`) в ячейку. Аргументы: поверхность, место (одна или две
/// ячейки), расстояние от верха ячейки до базовой линии сетки, знак, цвет.
/// `false` — знака нет и там: сетка рисует пустую рамку, а не `?`.
pub type GlyphFallback = fn(&mut Surface, Rect, u32, char, Color) -> bool;

/// [`GlyphFallback`] как число; ноль — не задан.
static FALLBACK: AtomicUsize = AtomicUsize::new(0);

/// Задать запасной рисовальщик знаков сетки (ядро — при подъёме стола).
pub fn set_glyph_fallback(fallback: GlyphFallback) {
    FALLBACK.store(fallback as usize, Ordering::Release);
}

fn glyph_fallback() -> Option<GlyphFallback> {
    let raw = FALLBACK.load(Ordering::Acquire);
    // SAFETY: в `FALLBACK` кладётся только `GlyphFallback` (см.
    // [`set_glyph_fallback`]), и функции ядра не выгружаются.
    (raw != 0).then(|| unsafe { core::mem::transmute::<usize, GlyphFallback>(raw) })
}

/// [`TextGrid::reset_modes`]: курсор был спрятан.
pub const RESET_CURSOR: u8 = 1;
/// … форма курсора была не та.
pub const RESET_SHAPE: u8 = 2;
/// … программа осталась на втором экране.
pub const RESET_ALTERNATE: u8 = 4;
/// … осталась область прокрутки.
pub const RESET_REGION: u8 = 8;

/// Форма курсора (21.12, DECSCUSR `CSI n SP q`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorShape {
    /// Заливка ячейки, знак под ней — цветом фона (как в Windows Terminal
    /// «Заполненный блок»). Умолчание.
    Block,
    /// Черта под ячейкой.
    Underline,
    /// Вертикальная черта у левого края.
    Bar,
}

/// Размер глифа в таблице шрифта.
pub const GLYPH_W: u32 = font::GLYPH_W;
pub const GLYPH_H: u32 = font::GLYPH_H;

/// Ширина строки в пикселях при заданном масштабе.
///
/// Считается по символам, а не по байтам: в UTF-8 кириллическая буква занимает
/// два байта, и надпись, отцентрованная по длине строки в байтах, уехала бы
/// ровно вдвое.
#[must_use]
pub fn width_of(text: &str, scale: u32) -> u32 {
    text.chars().count() as u32 * GLYPH_W * scale
}

/// Нарисовать один глиф.
///
/// `bg` равное `None` означает прозрачный фон: рисуются только точки самого
/// глифа. Нужно для надписей поверх уже нарисованного (заголовок окна), тогда
/// как ячейка терминала обязана закрашивать фон — иначе прежний символ
/// просвечивал бы сквозь новый.
pub fn draw_glyph(
    surface: &mut Surface,
    x: u32,
    y: u32,
    ch: char,
    scale: u32,
    fg: Color,
    bg: Option<Color>,
) {
    draw_glyph_at(surface, x as i32, y as i32, ch, scale, fg, bg);
}

/// То же, но координаты со знаком.
///
/// Отрицательное начало — законное состояние, а не ошибка: кадр собирается
/// полосами, и надпись, начавшаяся выше полосы, попадает в неё нижней частью.
/// Считать её «не попавшей» значило бы терять верхнюю строку подписи всякий
/// раз, когда граница полосы прошла по букве.
pub fn draw_glyph_at(
    surface: &mut Surface,
    x: i32,
    y: i32,
    ch: char,
    scale: u32,
    fg: Color,
    bg: Option<Color>,
) {
    let glyph = font::glyph(ch);
    let fg_pixel = fg.pixel();
    let bg_pixel = bg.map(Color::pixel);

    for (gy, bits) in glyph.iter().copied().enumerate() {
        for gx in 0..GLYPH_W {
            // Младший бит байта — самый ЛЕВЫЙ пиксель строки (формат
            // унаследован от C-заголовка font8x8_basic.h), поэтому сдвигаем
            // вправо на номер столбца, а не на 7 - столбец.
            let lit = (bits >> gx) & 1 != 0;
            let pixel = if lit {
                fg_pixel
            } else {
                match bg_pixel {
                    Some(bg) => bg,
                    None => continue,
                }
            };
            for sy in 0..scale {
                for sx in 0..scale {
                    put(
                        surface,
                        x + (gx * scale + sx) as i32,
                        y + (gy as u32 * scale + sy) as i32,
                        pixel,
                    );
                }
            }
        }
    }

    if scale >= 2 {
        smooth_glyph(surface, x, y, &glyph, scale, fg, bg);
    }
}

/// Поставить точку по координатам со знаком; отрицательные отбрасываются.
fn put(surface: &mut Surface, x: i32, y: i32, pixel: u32) {
    if x < 0 || y < 0 {
        return;
    }
    surface.put(x as u32, y as u32, pixel);
}

/// Сгладить ступеньки увеличенного глифа.
///
/// # Зачем
///
/// Шрифт растровый, 8×8, и на экране он показывается увеличенным вдвое или
/// втрое. Наклонная черта в такой картинке — это лесенка из квадратов размером
/// с масштаб, и именно она делает экран «пиксельным»: буква `S` при масштабе 2
/// состоит из ступенек в четыре точки. Никакого второго шрифта у системы нет и
/// взяться ему неоткуда — кириллица здесь нарисована руками, — поэтому
/// сглаживается тот, который есть.
///
/// # Как
///
/// Правило то же, что у Scale2x/EPX, и оно про углы: если две соседние точки
/// (сверху и слева) горят, а противоположные им — нет, то угол между ними
/// принадлежит наклонной, а не квадрату. У EPX такой угол просто закрашивается
/// цветом соседей, отчего лесенка превращается в скос; здесь он закрашивается
/// **полутоном** — смесью цвета буквы и того, что под ней. Полутон дешевле
/// целого закрашивания по внешнему виду: скос из чистого цвета сам выглядит
/// ступенькой, просто вдвое мельче.
///
/// # Почему это работает только на поверхности
///
/// Полутон надо с чем-то смешивать. Когда фон задан (`bg`), он известен; когда
/// надпись рисуется поверх готового (заголовок окна, подпись значка) — цвет
/// берётся **чтением точки**, а прочитать можно только обычную память. Именно
/// поэтому кадр теперь собирается в буфере, а не сразу на экране: сглаживание
/// поверх фреймбуфера невозможно в принципе.
fn smooth_glyph(
    surface: &mut Surface,
    x: i32,
    y: i32,
    glyph: &[u8; 8],
    scale: u32,
    fg: Color,
    bg: Option<Color>,
) {
    // Сторона уголка: половина квадрата, но не меньше точки. При масштабе 2 это
    // ровно тот подпиксель, который переставляет EPX, при масштабе 3 — четыре
    // из девяти.
    let corner = (scale / 2).max(1);
    let lit = |gx: i32, gy: i32| -> bool {
        if !(0..8).contains(&gx) || !(0..8).contains(&gy) {
            return false;
        }
        (glyph[gy as usize] >> gx) & 1 != 0
    };

    for gy in 0..8i32 {
        for gx in 0..8i32 {
            let here = lit(gx, gy);
            let up = lit(gx, gy - 1);
            let down = lit(gx, gy + 1);
            let left = lit(gx - 1, gy);
            let right = lit(gx + 1, gy);

            // Четыре угла квадрата: каждый описан парой соседей, которые его
            // образуют, и парой противоположных, которые обязаны молчать.
            // Условие `сосед != противоположный` — то самое место, где EPX
            // отличает наклонную от сплошного края: у сплошного края соседи
            // одинаковы с обеих сторон, и сглаживать там нечего.
            for (near_a, near_b, far_a, far_b, dx, dy) in [
                (up, left, down, right, 0, 0),
                (up, right, down, left, 1, 0),
                (down, left, up, right, 0, 1),
                (down, right, up, left, 1, 1),
            ] {
                // Два соседа, образующих угол, горят одинаково и **не так**,
                // как точка между ними; каждый из них при этом отличается от
                // противоположного ему. Последние два условия и отделяют
                // наклонную от сплошного края: у сплошного края соседи
                // одинаковы с обеих сторон, и сглаживать там нечего.
                //
                // Порядок сравнений здесь не вкусовщина: первая запись этого
                // правила сравнивала `near_a` с `far_a`, а не с `far_b`, — то
                // есть верх с низом вместо верха с правым, — и не срабатывала
                // ни разу. Выглядело это в точности как отсутствие сглаживания.
                if near_a != near_b || near_a == here || near_a == far_b || near_b == far_a {
                    continue;
                }
                let px = x + (gx * scale as i32) + if dx == 1 { (scale - corner) as i32 } else { 0 };
                let py = y + (gy * scale as i32) + if dy == 1 { (scale - corner) as i32 } else { 0 };
                paint_corner(surface, px, py, corner, here, fg, bg);
            }
        }
    }
}

/// Закрасить уголок полутоном между цветом буквы и тем, что под ней.
fn paint_corner(
    surface: &mut Surface,
    x: i32,
    y: i32,
    side: u32,
    lit: bool,
    fg: Color,
    bg: Option<Color>,
) {
    for oy in 0..side as i32 {
        for ox in 0..side as i32 {
            let (px, py) = (x + ox, y + oy);
            if px < 0 || py < 0 {
                continue;
            }
            let (px, py) = (px as u32, py as u32);
            // Что под точкой: заданный фон, а если фона нет — то, что уже
            // нарисовано. Читать приходится каждую точку отдельно: под
            // заголовком окна лежит полоса одного цвета, а под подписью значка
            // — градиент стола, и один прочитанный цвет на весь уголок дал бы
            // на нём видимую ступеньку вместо сглаженной.
            let under = match bg {
                Some(color) => color,
                None => Color::from_pixel(surface.get(px, py)),
            };
            // Горящая точка гасится наполовину, погашенная — наполовину
            // зажигается. Направление смешивания одно и то же, меняется только
            // то, что считать началом.
            let mixed = if lit { fg.mix(under, 128) } else { under.mix(fg, 128) };
            surface.put(px, py, mixed.pixel());
        }
    }
}

/// Нарисовать строку. Возвращает занятую ею область.
pub fn draw_text(
    surface: &mut Surface,
    x: u32,
    y: u32,
    text: &str,
    scale: u32,
    fg: Color,
    bg: Option<Color>,
) -> Rect {
    draw_text_at(surface, x as i32, y as i32, text, scale, fg, bg)
}

/// То же, но координаты со знаком — см. [`draw_glyph_at`].
pub fn draw_text_at(
    surface: &mut Surface,
    x: i32,
    y: i32,
    text: &str,
    scale: u32,
    fg: Color,
    bg: Option<Color>,
) -> Rect {
    let mut cursor = x;
    for ch in text.chars() {
        draw_glyph_at(surface, cursor, y, ch, scale, fg, bg);
        cursor += (GLYPH_W * scale) as i32;
    }
    Rect::new(x, y, (cursor - x).max(0) as u32, GLYPH_H * scale)
}

/// Шестнадцать цветов терминала — те самые, которые ANSI нумерует от 30 до 37 и
/// от 90 до 97.
///
/// Схема Campbell — та, что у Windows Terminal и консоли Windows 10 по
/// умолчанию (терминал T5): почти чёрный фон, светло-серый текст, цвета,
/// подобранные под этот фон. Свою схему, подогнанную под синеватую заливку
/// окон, сменила она: терминал — не окно стола, у него свой фон.
pub const PALETTE: [Color; 16] = [
    Color::rgb(0x0C, 0x0C, 0x0C), // 0 чёрный
    Color::rgb(0xC5, 0x0F, 0x1F), // 1 красный
    Color::rgb(0x13, 0xA1, 0x0E), // 2 зелёный
    Color::rgb(0xC1, 0x9C, 0x00), // 3 жёлтый
    Color::rgb(0x00, 0x37, 0xDA), // 4 синий
    Color::rgb(0x88, 0x17, 0x98), // 5 пурпурный
    Color::rgb(0x3A, 0x96, 0xDD), // 6 голубой
    Color::rgb(0xCC, 0xCC, 0xCC), // 7 белый
    Color::rgb(0x76, 0x76, 0x76), // 8 яркий чёрный (серый)
    Color::rgb(0xE7, 0x48, 0x56), // 9 яркий красный
    Color::rgb(0x16, 0xC6, 0x0C), // 10 яркий зелёный
    Color::rgb(0xF9, 0xF1, 0xA5), // 11 яркий жёлтый
    Color::rgb(0x3B, 0x78, 0xFF), // 12 яркий синий
    Color::rgb(0xB4, 0x00, 0x9E), // 13 яркий пурпурный
    Color::rgb(0x61, 0xD6, 0xD6), // 14 яркий голубой
    Color::rgb(0xF2, 0xF2, 0xF2), // 15 яркий белый
];

/// Фон терминала (Campbell).
pub const TERM_BG: Color = PALETTE[0];
/// Текст терминала по умолчанию (Campbell).
pub const TERM_FG: Color = PALETTE[7];

/// Цвет из 256-цветной палитры xterm по номеру.
///
/// Первые шестнадцать — [`PALETTE`], дальше куб 6×6×6 и 24 ступени серого. Куб
/// и серые считаются, а не хранятся таблицей: их значения заданы формулой
/// xterm, и таблица в 720 байт была бы той же формулой, записанной длиннее.
///
/// Зачем терминалу больше шестнадцати цветов (фаза С9): «синий» палитры
/// подобран под текст на тёмном фоне окна и для фона панели Far слишком светел,
/// а сделать его тёмным значило бы спрятать синий текст всех остальных
/// программ. Программа, которой нужен именно тёмно-синий, просит его номером.
#[must_use]
pub const fn color256(index: u8) -> Color {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match index {
        0..=15 => PALETTE[index as usize],
        16..=231 => {
            let n = index - 16;
            Color::rgb(
                LEVELS[(n / 36) as usize],
                LEVELS[((n / 6) % 6) as usize],
                LEVELS[(n % 6) as usize],
            )
        }
        _ => {
            let level = 8 + 10 * (index - 232);
            Color::rgb(level, level, level)
        }
    }
}

/// Цвета одной ячейки.
///
/// Цвет текста и цвет фона помнят каждый своё «не назначен»: такая половина
/// ячейки берёт цвет окна, то есть темы, и перекрашивается вместе с ней. До
/// фазы С9 «не назначен» был один на всю ячейку, и `ESC [ 31 m` красил фон в
/// «чёрный» палитры — на светлой теме это была тёмная полоса под каждым цветным
/// словом.
///
/// Три байта на ячейку против прежнего одного: 36 КиБ на экран 200×60, и столько
/// стоят 256 цветов и инверсия.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Attr {
    fg: u8,
    bg: u8,
    flags: u8,
}

/// [`Attr::flags`]: цвет текста назначен программой.
const FG_SET: u8 = 1;
/// [`Attr::flags`]: цвет фона назначен программой.
const BG_SET: u8 = 2;
/// [`Attr::flags`]: текст и фон меняются местами (`ESC [ 7 m`).
const INVERSE: u8 = 4;

impl Attr {
    /// Цвета окна: ничего не назначено.
    const DEFAULT: Self = Self { fg: 0, bg: 0, flags: 0 };
}

/// Сетка символов внутри поверхности: то, что делает из окна терминал.
pub struct TextGrid {
    /// Где в поверхности начинается сетка.
    origin: (u32, u32),
    cols: u32,
    rows: u32,
    /// Начертание ячейки. Моноширинное — иначе колонки не сойдутся.
    face: &'static Face,
    /// Размер ячейки: ширина знака и высота строки этого начертания.
    ///
    /// Хранится, а не пересчитывается: она нужна на каждую ячейку, а достать её
    /// из начертания — это поиск глифа нуля в таблице.
    cell: (u32, u32),
    /// Что сейчас в каждой ячейке. Нужно для прокрутки и для восстановления
    /// того, что было под курсором.
    ///
    /// Символы, а не байты. Сетка начиналась с байта на ячейку — терминал
    /// работал с потоком ASCII, — и это держалось ровно до русской раскладки:
    /// буква, набранная в терминале, приезжала на экран знаком вопроса. Четыре
    /// байта на ячейку — это 48 КиБ на экран 200×60, и столько стоит право
    /// печатать не только латиницу.
    cells: Vec<char>,
    /// Цвета каждой ячейки — номера 256-цветной палитры, а не сами цвета: два
    /// `Color` на ячейку стоили бы шесть байт за экран, где почти все ячейки
    /// одного цвета, и не перекрашивались бы вместе с темой.
    attrs: Vec<Attr>,
    /// Строка экрана продолжается в следующей: её перенесло по правому
    /// краю, а не концом строки (25.11). По этим меткам [`Self::rebind`]
    /// собирает строки заново и переносит их по новой ширине, как Windows
    /// Terminal, — сужение окна больше не отрезает напечатанное справа.
    wraps: Vec<bool>,
    /// Цвет, которым печатается следующий символ.
    attr: Attr,
    col: u32,
    row: u32,
    fg: Color,
    bg: Color,
    /// Нарисован ли курсор прямо сейчас.
    cursor_drawn: bool,
    /// Показывать ли курсор вообще.
    cursor_enabled: bool,
    /// Форма курсора и мигает ли он (DECSCUSR, 21.12).
    cursor_shape: CursorShape,
    cursor_blinks: bool,
    /// Окно в фокусе: курсор залит и мигает; без фокуса — контур.
    focused: bool,
    /// Фаза мигания «погашен» (только в фокусе).
    blink_off: bool,
    /// Сколько шагов мигания курсор ещё горит ровно после вывода или
    /// движения: набирающий видит, где он, а не пропуск.
    blink_hold: u8,
    /// Что изменилось с прошлого [`TextGrid::take_damage`].
    damage: Rect,
    /// Строки, ушедшие за верхний край (терминал T5): колесо и Shift+PgUp
    /// показывают их снова. Старые — в начале.
    scrollback: VecDeque<Line>,
    /// Сколько строк ушло за верх за всё время. Вместе с номером строки на
    /// экране даёт сквозной номер строки, который не меняется, пока она
    /// едет вверх, — по нему держится выделение.
    scrolled: u64,
    /// На сколько строк вид поднят над живым экраном; ноль — смотрим на
    /// живой экран и рисуем вывод сразу.
    view: u32,
    /// Выделение мышью: откуда начали и докуда дотянули — сквозная строка и
    /// столбец.
    selection: Option<((u64, u32), (u64, u32))>,
    /// Сетка не на экране — вкладка терминала, которую сейчас не видно:
    /// вывод в неё копится в теневом буфере и прокрутке, а в поверхность не
    /// рисуется ничего. Показывает её [`TextGrid::show`].
    hidden: bool,
    /// Scroll region (DECSTBM, 29.11: ratatui, Ink): rows `top..=bottom`
    /// from zero; `None` - the whole screen (lines leaving it go to the
    /// scrollback, lines leaving a region do not).
    region: Option<(u32, u32)>,
    /// The main screen while a full-screen program draws on the alternate
    /// one (`CSI ?1049h`, 29.11): it comes back on `CSI ?1049l`.
    alternate: Option<SavedScreen>,
}

/// The main screen kept under the alternate one.
struct SavedScreen {
    cells: Vec<char>,
    attrs: Vec<Attr>,
    wraps: Vec<bool>,
    cols: u32,
    rows: u32,
    row: u32,
    col: u32,
}

/// Строка прокрутки: знаки и цвета без пробелов в конце.
struct Line {
    cells: Vec<char>,
    attrs: Vec<Attr>,
    /// Продолжается в следующей строке (перенос по краю, см. `wraps`).
    wrapped: bool,
}

/// Сколько строк помнит прокрутка. Строки хранятся без хвостовых пробелов, и
/// обычный вывод — это десяток-другой знаков на строку: пять тысяч строк
/// обходятся в сотни килобайт, а не в мегабайты полной ширины окна.
pub const SCROLLBACK: usize = 5000;

/// Свежий экран сетки: ячейки, цвета и метки переноса.
struct Screen {
    cells: Vec<char>,
    attrs: Vec<Attr>,
    wraps: Vec<bool>,
}

impl Screen {
    fn blank(len: usize, rows: usize) -> Option<Self> {
        let mut cells = Vec::new();
        cells.try_reserve_exact(len).ok()?;
        cells.resize(len, ' ');
        let mut attrs = Vec::new();
        attrs.try_reserve_exact(len).ok()?;
        attrs.resize(len, Attr::DEFAULT);
        let mut wraps = Vec::new();
        wraps.try_reserve_exact(rows).ok()?;
        wraps.resize(rows, false);
        Some(Self { cells, attrs, wraps })
    }
}

/// Шаг табуляции в символах.
const TAB_STOP: u32 = 8;

impl TextGrid {
    /// Создать сетку, занимающую область `area` поверхности.
    ///
    /// Возвращает `None`, если в область не помещается ни одна ячейка или не
    /// хватило памяти под теневой буфер.
    #[must_use]
    pub fn new(area: Rect, face: &'static Face, fg: Color, bg: Color) -> Option<Self> {
        let (cell_w, cell_h) = typeface::cell(face);
        let cols = area.w / cell_w;
        let rows = area.h / cell_h;
        if cols == 0 || rows == 0 || area.x < 0 || area.y < 0 {
            return None;
        }

        let len = (cols as usize).checked_mul(rows as usize)?;
        let mut cells = Vec::new();
        cells.try_reserve_exact(len).ok()?;
        cells.resize(len, ' ');
        let mut attrs = Vec::new();
        attrs.try_reserve_exact(len).ok()?;
        attrs.resize(len, Attr::DEFAULT);
        let mut wraps = Vec::new();
        wraps.try_reserve_exact(rows as usize).ok()?;
        wraps.resize(rows as usize, false);

        Some(Self {
            origin: (area.x as u32, area.y as u32),
            cols,
            rows,
            face,
            cell: (cell_w, cell_h),
            cells,
            attrs,
            wraps,
            attr: Attr::DEFAULT,
            col: 0,
            row: 0,
            fg,
            bg,
            cursor_drawn: false,
            cursor_enabled: false,
            cursor_shape: CursorShape::Block,
            cursor_blinks: true,
            focused: true,
            blink_off: false,
            blink_hold: 0,
            damage: Rect::EMPTY,
            scrollback: VecDeque::new(),
            scrolled: 0,
            view: 0,
            selection: None,
            hidden: false,
            region: None,
            alternate: None,
        })
    }

    /// Убрать сетку с экрана: дальше она только копит вывод.
    pub fn hide(&mut self) {
        self.hidden = true;
        self.cursor_drawn = false;
    }

    /// Показать сетку снова — нарисовать всё, что накопилось.
    pub fn show(&mut self, surface: &mut Surface) {
        self.hidden = false;
        self.repaint(surface);
    }

    /// Не на экране ли сетка.
    #[must_use]
    pub const fn is_hidden(&self) -> bool {
        self.hidden
    }

    #[must_use]
    pub const fn cols(&self) -> u32 {
        self.cols
    }

    #[must_use]
    pub const fn rows(&self) -> u32 {
        self.rows
    }

    /// Область поверхности, занимаемая сеткой.
    #[must_use]
    pub const fn area(&self) -> Rect {
        Rect {
            x: self.origin.0 as i32,
            y: self.origin.1 as i32,
            w: self.cols * self.cell.0,
            h: self.rows * self.cell.1,
        }
    }

    /// Перекрасить сетку и нарисовать её заново из теневого буфера.
    ///
    /// Нужно смене темы: цвета окна меняются, а напечатанное — нет, и стирать
    /// вывод оболочки ради новой палитры значило бы наказывать за смену темы.
    /// Перерисовка идёт из теневого буфера, который сетка и так ведёт ради
    /// прокрутки, — второго хранилища для этого не потребовалось.
    pub fn recolor(&mut self, surface: &mut Surface, fg: Color, bg: Color) {
        self.fg = fg;
        self.bg = bg;
        self.repaint(surface);
    }

    /// Нарисовать всё видимое заново: живой экран или поднятый вид, с
    /// выделением, и курсор, если смотрим на живой экран.
    fn repaint(&mut self, surface: &mut Surface) {
        if self.hidden {
            return;
        }
        let area = self.area();
        surface.fill(area, self.bg);
        self.cursor_drawn = false;
        self.repaint_rows(surface, 0, self.rows);
        self.mark(area);
        if self.view == 0 && self.cursor_enabled {
            self.draw_cursor(surface);
        }
    }

    /// Перерисовать строки вида `from..to` (номера строк на экране).
    fn repaint_rows(&mut self, surface: &mut Surface, from: u32, to: u32) {
        for row in from..to.min(self.rows) {
            let line = self.line_of_row(row);
            for col in 0..self.cols {
                // Вторую ячейку широкого знака рисует первая (вместе с ней).
                if self.cell_at(line, col).0 == WIDE_TAIL && col > 0 && self.is_wide_head(line, col - 1) {
                    continue;
                }
                self.paint_at(surface, line, row, col);
            }
        }
    }

    /// Первая ли это ячейка широкого знака (за ней — [`WIDE_TAIL`]).
    fn is_wide_head(&self, line: u64, col: u32) -> bool {
        col + 1 < self.cols && self.cell_at(line, col + 1).0 == WIDE_TAIL && wcwidth::width(self.cell_at(line, col).0) == 2
    }

    /// Нарисовать ячейку `col` сквозной строки `line`, видимую в строке
    /// экрана `row`: широкий знак — на две ячейки, его вторая половина —
    /// перерисовкой первой.
    fn paint_at(&mut self, surface: &mut Surface, line: u64, row: u32, col: u32) {
        let (ch, attr) = self.cell_at(line, col);
        if ch == WIDE_TAIL {
            if col > 0 && self.is_wide_head(line, col - 1) {
                let (head, head_attr) = self.cell_at(line, col - 1);
                let selected = self.is_selected(line, col - 1);
                self.paint_cell(surface, col - 1, row, head, head_attr, selected, 2);
            } else {
                let selected = self.is_selected(line, col);
                self.paint_cell(surface, col, row, ' ', attr, selected, 1);
            }
            return;
        }
        let span = if self.is_wide_head(line, col) { 2 } else { 1 };
        let selected = self.is_selected(line, col);
        self.paint_cell(surface, col, row, ch, attr, selected, span);
    }

    /// Сквозной номер строки, которая видна в строке экрана `row`.
    fn line_of_row(&self, row: u32) -> u64 {
        (self.scrolled + u64::from(row)).saturating_sub(u64::from(self.view))
    }

    /// Знак и цвет по сквозному номеру строки — с экрана или из прокрутки.
    fn cell_at(&self, line: u64, col: u32) -> (char, Attr) {
        if line >= self.scrolled {
            let row = (line - self.scrolled) as u32;
            if row < self.rows && col < self.cols {
                let index = (row * self.cols + col) as usize;
                return (self.cells[index], self.attrs[index]);
            }
            return (' ', Attr::DEFAULT);
        }
        let first = self.scrolled - self.scrollback.len() as u64;
        let Some(stored) = line.checked_sub(first).and_then(|index| self.scrollback.get(index as usize)) else {
            return (' ', Attr::DEFAULT);
        };
        match (stored.cells.get(col as usize), stored.attrs.get(col as usize)) {
            (Some(&ch), Some(&attr)) => (ch, attr),
            _ => (' ', Attr::DEFAULT),
        }
    }

    fn is_selected(&self, line: u64, col: u32) -> bool {
        let Some((from, to)) = self.selection_bounds() else {
            return false;
        };
        (line, col) >= from && (line, col) < to
    }

    /// Выделение по порядку: начало включительно, конец — нет.
    fn selection_bounds(&self) -> Option<((u64, u32), (u64, u32))> {
        let (anchor, head) = self.selection?;
        let (from, to) = if anchor <= head { (anchor, head) } else { (head, anchor) };
        // Ячейка, на которой стоит мышь, входит в выделение: тянут «до этой
        // буквы включительно».
        let to = (to.0, to.1 + 1);
        (from != to).then_some((from, to))
    }

    /// Сколько строк помнит прокрутка сейчас.
    #[must_use]
    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    /// На сколько строк вид поднят над живым экраном.
    #[must_use]
    pub const fn view_offset(&self) -> u32 {
        self.view
    }

    /// Поднять вид на `delta` строк (отрицательное — опустить). `true`, если
    /// вид сдвинулся.
    pub fn scroll_view(&mut self, surface: &mut Surface, delta: i32) -> bool {
        let limit = self.scrollback.len().min(u32::MAX as usize) as i64;
        let wanted = (i64::from(self.view) + i64::from(delta)).clamp(0, limit) as u32;
        if wanted == self.view {
            return false;
        }
        if self.view == 0 {
            self.erase_cursor(surface);
        }
        self.view = wanted;
        self.repaint(surface);
        true
    }

    /// Вернуть вид к живому экрану.
    pub fn scroll_to_bottom(&mut self, surface: &mut Surface) -> bool {
        self.scroll_view(surface, -(self.view.min(i32::MAX as u32) as i32))
    }

    /// Ячейка под точкой поверхности: сквозная строка и столбец. Точка за
    /// краем сетки прижимается к нему — выделение тянут и за пределы окна.
    #[must_use]
    pub fn point_to_cell(&self, x: i32, y: i32) -> (u64, u32) {
        let col = ((x - self.origin.0 as i32).max(0) as u32 / self.cell.0).min(self.cols - 1);
        let row = ((y - self.origin.1 as i32).max(0) as u32 / self.cell.1).min(self.rows - 1);
        (self.line_of_row(row), col)
    }

    /// Начать или продолжить выделение: `anchor` — где нажали, `head` — где
    /// мышь сейчас. Перерисовываются только строки, где оно изменилось.
    pub fn select(&mut self, surface: &mut Surface, anchor: (u64, u32), head: (u64, u32)) {
        let before = self.selection_bounds();
        self.selection = Some((anchor, head));
        let after = self.selection_bounds();
        self.repaint_lines(surface, before, after);
    }

    /// Снять выделение. `true`, если оно было.
    pub fn clear_selection(&mut self, surface: &mut Surface) -> bool {
        let before = self.selection_bounds();
        self.selection = None;
        if before.is_none() {
            return false;
        }
        self.repaint_lines(surface, before, None);
        true
    }

    /// Перерисовать строки, которые задевает хоть одно из двух выделений.
    fn repaint_lines(
        &mut self,
        surface: &mut Surface,
        a: Option<((u64, u32), (u64, u32))>,
        b: Option<((u64, u32), (u64, u32))>,
    ) {
        let lines = [a, b].into_iter().flatten().flat_map(|(from, to)| [from.0, to.0]);
        let (Some(low), Some(high)) = (lines.clone().min(), lines.max()) else {
            return;
        };
        let top = self.line_of_row(0);
        let from = low.saturating_sub(top).min(u64::from(self.rows)) as u32;
        let to = (high + 1).saturating_sub(top).min(u64::from(self.rows)) as u32;
        let had_cursor = self.cursor_drawn;
        self.erase_cursor(surface);
        self.repaint_rows(surface, from, to);
        if had_cursor {
            self.draw_cursor(surface);
        }
    }

    /// Выделенный текст: строки через `\n`, без пробелов в конце строк.
    #[must_use]
    pub fn selected_text(&self) -> String {
        let mut text = String::new();
        let Some((from, to)) = self.selection_bounds() else {
            return text;
        };
        for line in from.0..=to.0 {
            let first = if line == from.0 { from.1 } else { 0 };
            let last = if line == to.0 { to.1.min(self.cols) } else { self.cols };
            let start = text.len();
            for col in first..last {
                let ch = self.cell_at(line, col).0;
                if ch != WIDE_TAIL {
                    text.push(ch);
                }
            }
            let trimmed = text[start..].trim_end().len();
            text.truncate(start + trimmed);
            if line != to.0 {
                text.push('\n');
            }
        }
        text
    }

    /// Уложить строку экрана в прокрутку, когда она уходит за верх.
    fn keep_line(&mut self, row: u32) {
        let start = (row * self.cols) as usize;
        let cells = &self.cells[start..start + self.cols as usize];
        let attrs = &self.attrs[start..start + self.cols as usize];
        let wrapped = self.wraps.get(row as usize).copied().unwrap_or(false);
        // Перенесённая строка хранится во всю ширину: пробелы в её конце —
        // часть текста, который продолжается ниже.
        let len = if wrapped {
            cells.len()
        } else {
            (0..cells.len())
                .rev()
                .find(|&at| cells[at] != ' ' || attrs[at] != Attr::DEFAULT)
                .map_or(0, |at| at + 1)
        };
        let mut line = Line { cells: Vec::new(), attrs: Vec::new(), wrapped };
        // Памяти не хватило — строка просто не запоминается: прокрутка —
        // удобство, и ронять из-за неё вывод нельзя.
        if line.cells.try_reserve_exact(len).is_err() || line.attrs.try_reserve_exact(len).is_err() {
            self.scrollback.clear();
            self.scrolled += 1;
            return;
        }
        line.cells.extend_from_slice(&cells[..len]);
        line.attrs.extend_from_slice(&attrs[..len]);
        if self.scrollback.len() >= SCROLLBACK {
            self.scrollback.pop_front();
        }
        if self.scrollback.try_reserve(1).is_ok() {
            self.scrollback.push_back(line);
        } else {
            self.scrollback.clear();
        }
        self.scrolled += 1;
    }

    /// Забрать накопленную область изменений и начать копить заново.
    pub fn take_damage(&mut self) -> Rect {
        core::mem::replace(&mut self.damage, Rect::EMPTY)
    }

    fn mark(&mut self, rect: Rect) {
        self.damage = self.damage.union(&rect);
    }

    fn cell_rect(&self, col: u32, row: u32) -> Rect {
        Rect::new(
            (self.origin.0 + col * self.cell.0) as i32,
            (self.origin.1 + row * self.cell.1) as i32,
            self.cell.0,
            self.cell.1,
        )
    }

    /// Сменить шрифт сетки (смена масштаба стола на ходу, 20.11). Знаки и
    /// прокрутка остаются; размер ячейки новый, и раскладка в строки и
    /// столбцы пересчитывается следующим [`Self::rebind`] — звать его сразу
    /// после.
    pub fn set_face(&mut self, face: &'static Face) {
        self.face = face;
        self.cell = typeface::cell(face);
    }

    /// Пересадить сетку в область другого размера, сохранив написанное.
    ///
    /// Нужно окну, которое человек тянет за угол: сетка привязана к пикселям
    /// поверхности, а поверхность при этом создаётся заново. Без переноса
    /// содержимого изменение размера стирало бы всё, что напечатано, — то есть
    /// вело бы себя как очистка экрана, чего от рамки окна никто не ждёт.
    ///
    /// С 25.11 — как в Windows Terminal: строки (вместе с прокруткой)
    /// собираются по меткам переноса в целые и переносятся заново по новой
    /// ширине ([`Self::reflow`]); при увеличении высоты строки возвращаются
    /// из прокрутки на экран, при уменьшении уходят в неё. Прежде сужение
    /// отрезало текст справа навсегда, а уменьшение высоты уносило верх в
    /// прокрутку, откуда он уже не возвращался — после «развернуть» и
    /// «восстановить» напечатанное пропадало (замечание Романа, 25.11).
    ///
    /// `false`, если в новую область не влезает ни одна ячейка или не
    /// хватило памяти: сетка при этом остаётся прежней, и вызывающий вправе
    /// отказаться от изменения размера.
    pub fn rebind(&mut self, surface: &mut Surface, area: Rect) -> bool {
        let (cell_w, cell_h) = self.cell;
        let cols = area.w / cell_w;
        let rows = area.h / cell_h;
        if cols == 0 || rows == 0 || area.x < 0 || area.y < 0 {
            return false;
        }
        let Some(len) = (cols as usize).checked_mul(rows as usize) else {
            return false;
        };
        let Some(mut screen) = Screen::blank(len, rows as usize) else {
            return false;
        };

        let reflowed = if cols == self.cols && rows == self.rows {
            None
        } else {
            self.reflow(cols, rows)
        };
        match reflowed {
            Some((scrollback, lines, (row, col))) => {
                for (index, line) in lines.iter().enumerate() {
                    let to = index * cols as usize;
                    let n = line.cells.len().min(cols as usize);
                    screen.cells[to..to + n].copy_from_slice(&line.cells[..n]);
                    screen.attrs[to..to + n].copy_from_slice(&line.attrs[..n]);
                    screen.wraps[index] = line.wrapped;
                }
                let base = self.scrolled - self.scrollback.len() as u64;
                self.scrolled = base + scrollback.len() as u64;
                self.scrollback = scrollback;
                self.row = row;
                self.col = col;
            }
            // Тот же размер (сменилось только место) или памяти на перенос
            // не хватило — прежний перенос: строки с начала, что не влезает,
            // обрезается.
            None => {
                let shift = (self.row + 1).saturating_sub(rows);
                for row in 0..shift {
                    self.keep_line(row);
                }
                let keep_cols = cols.min(self.cols) as usize;
                let keep_rows = rows.min(self.rows - shift) as usize;
                for row in 0..keep_rows {
                    let from = (row + shift as usize) * self.cols as usize;
                    let to = row * cols as usize;
                    screen.cells[to..to + keep_cols].copy_from_slice(&self.cells[from..from + keep_cols]);
                    screen.attrs[to..to + keep_cols].copy_from_slice(&self.attrs[from..from + keep_cols]);
                    screen.wraps[row] = cols == self.cols && self.wraps[row + shift as usize];
                }
                self.col = self.col.min(cols - 1);
                self.row = (self.row - shift).min(rows - 1);
            }
        }

        self.origin = (area.x as u32, area.y as u32);
        self.cols = cols;
        self.rows = rows;
        self.cells = screen.cells;
        self.attrs = screen.attrs;
        self.wraps = screen.wraps;
        self.col = self.col.min(cols);
        self.row = self.row.min(rows - 1);
        self.view = 0;
        self.selection = None;
        self.region = None;
        // Курсор нарисован на прежней поверхности, которой больше нет.
        self.cursor_drawn = false;

        if !self.hidden {
            surface.fill(self.area(), self.bg);
        }
        for row in 0..rows {
            for col in 0..cols {
                let ch = self.cells[(row * cols + col) as usize];
                if ch != ' ' || self.attrs[(row * cols + col) as usize] != Attr::DEFAULT {
                    self.draw_cell(surface, col, row, ch);
                }
            }
        }
        if !self.hidden {
            self.damage = self.area();
        }
        true
    }

    /// Перенести прокрутку и экран по ширине `cols`: собрать строки по
    /// меткам переноса и разрезать заново. Возвращает новую прокрутку,
    /// строки экрана (не больше `rows`) и место курсора; `None` — не
    /// хватило памяти (прежнее состояние не тронуто).
    ///
    /// Экран берётся до строки курсора или последней непустой, что ниже;
    /// пустые строки под ними — не текст. Низ текста встаёт к низу окна,
    /// если всё не помещается, иначе текст — сверху, как был.
    #[allow(clippy::type_complexity)]
    fn reflow(&self, cols: u32, rows: u32) -> Option<(VecDeque<Line>, Vec<Line>, (u32, u32))> {
        let width = cols as usize;
        let old = self.cols as usize;
        let last_text = (0..self.rows as usize)
            .rev()
            .find(|&row| {
                let at = row * old;
                self.cells[at..at + old].iter().zip(&self.attrs[at..at + old]).any(|(c, a)| *c != ' ' || *a != Attr::DEFAULT)
            })
            .unwrap_or(0);
        let end = last_text.max(self.row as usize) + 1;

        let mut out: Vec<Line> = Vec::new();
        out.try_reserve(self.scrollback.len() + end).ok()?;
        let mut acc = Line { cells: Vec::new(), attrs: Vec::new(), wrapped: false };
        // Курсор: сквозное место в собираемой строке, пока её не выпустили;
        // потом — строка и столбец в `out`.
        let mut cursor_in_acc: Option<usize> = None;
        let mut cursor: Option<(usize, u32)> = None;

        let emit = |acc: &mut Line, cursor_in_acc: &mut Option<usize>, out: &mut Vec<Line>, cursor: &mut Option<(usize, u32)>| -> Option<()> {
            let content = acc.cells.len();
            let mut chunks = content.div_ceil(width).max(1);
            if let Some(off) = *cursor_in_acc {
                // Курсор сразу за полной строкой стоит «в ожидании переноса»
                // (столбец = ширина), а не в начале следующей.
                let (row, col) = if off > 0 && off % width == 0 && off >= content {
                    (off / width - 1, width as u32)
                } else {
                    (off / width, (off % width) as u32)
                };
                chunks = chunks.max(row + 1);
                *cursor = Some((out.len() + row, col));
                *cursor_in_acc = None;
            }
            out.try_reserve(chunks).ok()?;
            for chunk in 0..chunks {
                let from = (chunk * width).min(content);
                let to = ((chunk + 1) * width).min(content);
                let mut line = Line { cells: Vec::new(), attrs: Vec::new(), wrapped: chunk + 1 < chunks };
                line.cells.try_reserve_exact(to - from).ok()?;
                line.attrs.try_reserve_exact(to - from).ok()?;
                line.cells.extend_from_slice(&acc.cells[from..to]);
                line.attrs.extend_from_slice(&acc.attrs[from..to]);
                out.push(line);
            }
            acc.cells.clear();
            acc.attrs.clear();
            Some(())
        };

        let take = |acc: &mut Line, cells: &[char], attrs: &[Attr], wrapped: bool| -> Option<()> {
            // Конец строки — без пробелов цвета окна; у перенесённой — целиком.
            let len = if wrapped {
                cells.len()
            } else {
                (0..cells.len()).rev().find(|&at| cells[at] != ' ' || attrs[at] != Attr::DEFAULT).map_or(0, |at| at + 1)
            };
            acc.cells.try_reserve(len).ok()?;
            acc.attrs.try_reserve(len).ok()?;
            acc.cells.extend_from_slice(&cells[..len]);
            acc.attrs.extend_from_slice(&attrs[..len]);
            Some(())
        };

        for line in &self.scrollback {
            take(&mut acc, &line.cells, &line.attrs, line.wrapped)?;
            if !line.wrapped {
                emit(&mut acc, &mut cursor_in_acc, &mut out, &mut cursor)?;
            }
        }
        for row in 0..end {
            let at = row * old;
            let wrapped = self.wraps[row] && row + 1 < end;
            let start = acc.cells.len();
            take(&mut acc, &self.cells[at..at + old], &self.attrs[at..at + old], wrapped)?;
            if row == self.row as usize {
                cursor_in_acc = Some(start + self.col as usize);
            }
            if !wrapped {
                emit(&mut acc, &mut cursor_in_acc, &mut out, &mut cursor)?;
            }
        }

        let total = out.len();
        let (cursor_line, cursor_col) = cursor.unwrap_or((total.saturating_sub(1), 0));
        let mut top = total.saturating_sub(rows as usize);
        if cursor_line < top {
            top = cursor_line;
        }
        let mut screen: Vec<Line> = out.split_off(top);
        screen.truncate(rows as usize);
        // Прокрутка помнит не больше [`SCROLLBACK`] строк: старые — прочь.
        let drop = out.len().saturating_sub(SCROLLBACK);
        let mut scrollback = VecDeque::new();
        scrollback.try_reserve(out.len() - drop).ok()?;
        for mut line in out.into_iter().skip(drop) {
            if !line.wrapped {
                let len = (0..line.cells.len())
                    .rev()
                    .find(|&at| line.cells[at] != ' ' || line.attrs[at] != Attr::DEFAULT)
                    .map_or(0, |at| at + 1);
                line.cells.truncate(len);
                line.attrs.truncate(len);
            }
            scrollback.push_back(line);
        }
        let row = (cursor_line - top).min(rows as usize - 1) as u32;
        Some((scrollback, screen, (row, cursor_col.min(cols))))
    }

    /// Очистить сетку и залить её область фоном.
    pub fn clear(&mut self, surface: &mut Surface) {
        self.cells.fill(' ');
        self.attrs.fill(Attr::DEFAULT);
        self.wraps.fill(false);
        self.col = 0;
        self.row = 0;
        self.cursor_drawn = false;
        self.view = 0;
        self.selection = None;
        if self.hidden {
            return;
        }
        let area = self.area();
        surface.fill(area, self.bg);
        self.mark(area);
    }

    /// Set the scroll region (DECSTBM, `CSI top ; bottom r`, rows from
    /// zero, inclusive); the whole screen or a wrong one - no region. The
    /// cursor goes home, as in xterm.
    pub fn set_scroll_region(&mut self, surface: &mut Surface, top: u32, bottom: u32) {
        let bottom = bottom.min(self.rows - 1);
        self.region = if top < bottom && (top > 0 || bottom < self.rows - 1) { Some((top, bottom)) } else { None };
        self.move_to(surface, 0, 0);
    }

    /// Rows of the scroll region (the whole screen without one).
    fn region_rows(&self) -> (u32, u32) {
        self.region.unwrap_or((0, self.rows - 1))
    }

    /// Move rows `top..=bottom` up by `n` (negative - down); the rows let
    /// free are blank in the current background (as erasing is). Nothing
    /// goes to the scrollback: this is the program's own picture.
    fn shift_rows(&mut self, surface: &mut Surface, top: u32, bottom: u32, n: i32) {
        if top > bottom || bottom >= self.rows || n == 0 {
            return;
        }
        let had_cursor = self.cursor_drawn;
        self.erase_cursor(surface);
        let cols = self.cols as usize;
        let (t, b) = (top as usize, bottom as usize);
        let count = (n.unsigned_abs() as usize).min(b - t + 1);
        let blank = Attr { fg: 0, bg: self.attr.bg, flags: self.attr.flags & BG_SET };
        let (free_from, free_to) = if n > 0 {
            self.cells.copy_within((t + count) * cols..(b + 1) * cols, t * cols);
            self.attrs.copy_within((t + count) * cols..(b + 1) * cols, t * cols);
            self.wraps.copy_within(t + count..b + 1, t);
            (b + 1 - count, b + 1)
        } else {
            self.cells.copy_within(t * cols..(b + 1 - count) * cols, (t + count) * cols);
            self.attrs.copy_within(t * cols..(b + 1 - count) * cols, (t + count) * cols);
            self.wraps.copy_within(t..b + 1 - count, t + count);
            (t, t + count)
        };
        self.cells[free_from * cols..free_to * cols].fill(' ');
        self.attrs[free_from * cols..free_to * cols].fill(blank);
        self.wraps[free_from..free_to].fill(false);
        if self.view == 0 && !self.hidden {
            self.repaint_rows(surface, top, bottom + 1);
        }
        if had_cursor || self.cursor_enabled {
            self.draw_cursor(surface);
        }
    }

    /// Scroll the region up (`n > 0`, SU, `CSI n S`) or down (SD, `CSI n T`);
    /// the cursor stays.
    pub fn scroll_region(&mut self, surface: &mut Surface, n: i32) {
        let (top, bottom) = self.region_rows();
        self.shift_rows(surface, top, bottom, n);
    }

    /// Up a row in the same column (RI, `ESC M`): at the top of the scroll
    /// region the region moves down instead.
    pub fn reverse_index(&mut self, surface: &mut Surface) {
        let (top, bottom) = self.region_rows();
        if self.row == top {
            self.shift_rows(surface, top, bottom, -1);
        } else {
            self.move_by(surface, -1, 0);
        }
    }

    /// Insert (`n > 0`, IL, `CSI n L`) or delete (DL, `CSI n M`) lines at the
    /// cursor's row: the rows below it down to the region's bottom move.
    /// Outside the region - nothing, as in xterm. The cursor goes to the
    /// row's start.
    pub fn insert_lines(&mut self, surface: &mut Surface, n: i32) {
        let (top, bottom) = self.region_rows();
        if self.row < top || self.row > bottom {
            return;
        }
        self.shift_rows(surface, self.row, bottom, -n);
        let row = self.row;
        self.move_to(surface, row, 0);
    }

    /// Insert blanks (`n > 0`, ICH, `CSI n @`) or delete characters (DCH,
    /// `CSI n P`) at the cursor: the rest of the row moves right or left.
    pub fn insert_chars(&mut self, surface: &mut Surface, n: i32) {
        if self.col >= self.cols || n == 0 {
            return;
        }
        let had_cursor = self.cursor_drawn;
        self.erase_cursor(surface);
        let start = (self.row * self.cols) as usize;
        let (from, end) = (start + self.col as usize, start + self.cols as usize);
        let count = (n.unsigned_abs() as usize).min(end - from);
        let blank = Attr { fg: 0, bg: self.attr.bg, flags: self.attr.flags & BG_SET };
        if n > 0 {
            self.cells.copy_within(from..end - count, from + count);
            self.attrs.copy_within(from..end - count, from + count);
            self.cells[from..from + count].fill(' ');
            self.attrs[from..from + count].fill(blank);
        } else {
            self.cells.copy_within(from + count..end, from);
            self.attrs.copy_within(from + count..end, from);
            self.cells[end - count..end].fill(' ');
            self.attrs[end - count..end].fill(blank);
        }
        if self.view == 0 && !self.hidden {
            self.repaint_rows(surface, self.row, self.row + 1);
        }
        if had_cursor || self.cursor_enabled {
            self.draw_cursor(surface);
        }
    }

    /// Switch to the alternate screen (`CSI ?1049h`) and back (`l`): the
    /// main screen with its cursor is kept and comes back as it was; the
    /// alternate one starts blank and adds nothing to the scrollback.
    pub fn set_alternate(&mut self, surface: &mut Surface, on: bool) {
        if on == self.alternate.is_some() {
            return;
        }
        if on {
            let saved = SavedScreen {
                cells: self.cells.clone(),
                attrs: self.attrs.clone(),
                wraps: self.wraps.clone(),
                cols: self.cols,
                rows: self.rows,
                row: self.row,
                col: self.col,
            };
            self.alternate = Some(saved);
            self.region = None;
            self.cells.fill(' ');
            self.attrs.fill(Attr::DEFAULT);
            self.wraps.fill(false);
            self.row = 0;
            self.col = 0;
        } else if let Some(saved) = self.alternate.take() {
            self.region = None;
            if saved.cols == self.cols && saved.rows == self.rows {
                self.cells = saved.cells;
                self.attrs = saved.attrs;
                self.wraps = saved.wraps;
                self.row = saved.row.min(self.rows - 1);
                self.col = saved.col.min(self.cols);
            } else {
                // The window was resized meanwhile: the kept screen no
                // longer fits; a clean one is honest.
                self.cells.fill(' ');
                self.attrs.fill(Attr::DEFAULT);
                self.wraps.fill(false);
                self.row = 0;
                self.col = 0;
            }
        }
        self.view = 0;
        self.selection = None;
        self.repaint(surface);
    }

    /// Цвета ячейки по её атрибуту: текст и фон.
    fn colors(&self, attr: Attr) -> (Color, Color) {
        let fg = if attr.flags & FG_SET != 0 { color256(attr.fg) } else { self.fg };
        let bg = if attr.flags & BG_SET != 0 { color256(attr.bg) } else { self.bg };
        if attr.flags & INVERSE != 0 { (bg, fg) } else { (fg, bg) }
    }

    /// Поставить цвет текста для последующего вывода.
    ///
    /// Индекс — из 256-цветной палитры ([`color256`]). Фон при этом сохраняется
    /// тот, что был: `ESC [ 31 m` в терминале означает «красный текст», а не
    /// «красный текст на чёрном».
    pub fn set_fg(&mut self, index: u8) {
        self.attr.fg = index;
        self.attr.flags |= FG_SET;
    }

    /// Поставить цвет фона для последующего вывода.
    pub fn set_bg(&mut self, index: u8) {
        self.attr.bg = index;
        self.attr.flags |= BG_SET;
    }

    /// Вернуть тексту цвет окна — `ESC [ 39 m`.
    pub fn default_fg(&mut self) {
        self.attr.flags &= !FG_SET;
    }

    /// Вернуть фону цвет окна — `ESC [ 49 m`.
    pub fn default_bg(&mut self) {
        self.attr.flags &= !BG_SET;
    }

    /// Поменять местами текст и фон — `ESC [ 7 m` и `ESC [ 27 m`.
    ///
    /// Флагом, а не обменом номеров: у ячейки с цветами окна номеров нет, а
    /// инверсия цветов окна — самый частый случай (выделенная строка списка).
    pub fn set_inverse(&mut self, on: bool) {
        if on {
            self.attr.flags |= INVERSE;
        } else {
            self.attr.flags &= !INVERSE;
        }
    }

    /// Вернуть цвета окна — то, что делает `ESC [ 0 m`.
    pub fn reset_attr(&mut self) {
        self.attr = Attr::DEFAULT;
    }

    /// Где стоит курсор: строка и столбец, считая с нуля.
    #[must_use]
    pub const fn cursor_at(&self) -> (u32, u32) {
        (self.row, self.col)
    }

    /// Поставить курсор в заданную ячейку.
    ///
    /// Координаты за пределами сетки прижимаются к её краю, а не отвергаются:
    /// так же ведёт себя всякий терминал, а программа, попросившая
    /// восьмидесятую строку у окна из двадцати четырёх, обычно просто не знала
    /// размера.
    pub fn move_to(&mut self, surface: &mut Surface, row: u32, col: u32) {
        let had_cursor = self.cursor_drawn;
        self.erase_cursor(surface);
        self.wake_cursor();
        self.row = row.min(self.rows - 1);
        self.col = col.min(self.cols - 1);
        if had_cursor || self.cursor_enabled {
            self.draw_cursor(surface);
        }
    }

    /// Сдвинуть курсор на заданное число строк и столбцов.
    pub fn move_by(&mut self, surface: &mut Surface, rows: i32, cols: i32) {
        let row = (self.row as i32 + rows).max(0) as u32;
        let col = (self.col as i32 + cols).max(0) as u32;
        self.move_to(surface, row, col);
    }

    /// Стереть часть экрана: `0` — от курсора вниз, `1` — сверху до курсора,
    /// `2` — весь.
    ///
    /// Курсор при этом **не** двигается — в отличие от [`TextGrid::clear`]. Это
    /// не тонкость: программы очищают экран последовательностью из двух команд,
    /// вторая из которых ставит курсор, и очистка, двигающая его сама, ломала бы
    /// вывод тех, кто обходится одной.
    pub fn erase_display(&mut self, surface: &mut Surface, mode: u8) {
        let position = (self.row * self.cols + self.col) as usize;
        let total = self.cells.len();
        let (from, to) = match mode {
            0 => (position, total),
            1 => (0, position + 1),
            _ => (0, total),
        };
        // Стёртые целиком строки больше ничего не продолжают.
        let (first, last) = match mode {
            0 => (self.row as usize, self.rows as usize),
            1 => (0, self.row as usize),
            _ => (0, self.rows as usize),
        };
        for flag in self.wraps.iter_mut().take(last).skip(first) {
            *flag = false;
        }
        self.erase_range(surface, from, to.min(total));
    }

    /// Стереть часть строки: `0` — от курсора вправо, `1` — слева до курсора,
    /// `2` — всю строку.
    pub fn erase_line(&mut self, surface: &mut Surface, mode: u8) {
        let start = (self.row * self.cols) as usize;
        let position = start + self.col as usize;
        let end = start + self.cols as usize;
        let (from, to) = match mode {
            0 => (position, end),
            1 => (start, position + 1),
            _ => (start, end),
        };
        if mode != 1 {
            if let Some(flag) = self.wraps.get_mut(self.row as usize) {
                *flag = false;
            }
        }
        self.erase_range(surface, from, to.min(end));
    }

    /// Залить диапазон ячеек пробелами текущего цвета фона.
    ///
    /// Фон — текущий, а не окна: так стирает xterm и всякий терминал за ним
    /// (background color erase), и программа, закрасившая экран синим парой
    /// `ESC [ 44 m ESC [ 2 J`, вправе получить синий экран. Цвет текста и
    /// инверсия стиранию не передаются — пробел их не показывает.
    fn erase_range(&mut self, surface: &mut Surface, from: usize, to: usize) {
        let had_cursor = self.cursor_drawn;
        self.erase_cursor(surface);
        let blank = Attr { fg: 0, bg: self.attr.bg, flags: self.attr.flags & BG_SET };
        for index in from..to {
            let col = (index as u32) % self.cols;
            let row = (index as u32) / self.cols;
            if self.cells[index] == ' ' && self.attrs[index] == blank {
                continue;
            }
            self.cells[index] = ' ';
            self.attrs[index] = blank;
            self.draw_cell(surface, col, row, ' ');
        }
        if had_cursor || self.cursor_enabled {
            self.draw_cursor(surface);
        }
    }

    /// Показывать или не показывать курсор.
    pub fn set_cursor(&mut self, surface: &mut Surface, visible: bool) {
        self.cursor_enabled = visible;
        if visible {
            self.blink_off = false;
            self.draw_cursor(surface);
        } else {
            self.erase_cursor(surface);
        }
    }

    /// Вернуть режимы, брошенные программой (21.12, см. ядро
    /// `Window::term_reset_modes`). Ответ — биты `RESET_*` того, что было
    /// не по умолчанию.
    pub fn reset_modes(&mut self, surface: &mut Surface) -> u8 {
        let mut changed = 0;
        if self.alternate.is_some() {
            self.set_alternate(surface, false);
            changed |= RESET_ALTERNATE;
        }
        if self.region.take().is_some() {
            changed |= RESET_REGION;
        }
        self.attr = Attr::DEFAULT;
        if self.set_cursor_style(surface, CursorShape::Block, true) {
            changed |= RESET_SHAPE;
        }
        if !self.cursor_enabled {
            self.set_cursor(surface, true);
            changed |= RESET_CURSOR;
        }
        changed
    }

    /// Показан ли курсор (не спрятан программой `CSI ?25l`).
    #[must_use]
    pub const fn cursor_visible(&self) -> bool {
        self.cursor_enabled
    }

    /// Форма курсора и мигает ли он.
    #[must_use]
    pub const fn cursor_style(&self) -> (CursorShape, bool) {
        (self.cursor_shape, self.cursor_blinks)
    }

    /// Задать форму курсора (DECSCUSR). `true` — что-то поменялось.
    pub fn set_cursor_style(&mut self, surface: &mut Surface, shape: CursorShape, blinks: bool) -> bool {
        if self.cursor_shape == shape && self.cursor_blinks == blinks {
            return false;
        }
        self.erase_cursor(surface);
        self.cursor_shape = shape;
        self.cursor_blinks = blinks;
        self.blink_off = false;
        self.draw_cursor(surface);
        true
    }

    /// Окно получило или потеряло фокус: в фокусе курсор залит и мигает,
    /// без фокуса — контур (как в Windows Terminal). `true` — перерисован.
    pub fn set_focus(&mut self, surface: &mut Surface, focused: bool) -> bool {
        if self.focused == focused {
            return false;
        }
        self.erase_cursor(surface);
        self.focused = focused;
        self.blink_off = false;
        self.draw_cursor(surface);
        true
    }

    /// Шаг мигания (раз в ~0,5 с, его зовёт стол): курсор гаснет и
    /// загорается, пока окно в фокусе. Сразу после вывода или движения он
    /// горит ровно ([`Self::blink_hold`]). `true` — картинка поменялась.
    pub fn blink(&mut self, surface: &mut Surface) -> bool {
        let can = self.cursor_enabled && self.focused && self.cursor_blinks && !self.hidden && self.view == 0;
        if !can || self.blink_hold > 0 {
            self.blink_hold = self.blink_hold.saturating_sub(1);
            if self.blink_off {
                self.blink_off = false;
                self.draw_cursor(surface);
                return true;
            }
            return false;
        }
        self.erase_cursor(surface);
        self.blink_off = !self.blink_off;
        self.draw_cursor(surface);
        true
    }

    /// Курсор только что сдвинулся или под ним что-то напечатали: гореть.
    fn wake_cursor(&mut self) {
        self.blink_off = false;
        self.blink_hold = 1;
    }

    /// Курсор: в фокусе — залитая ячейка (знак под ней цветом фона), черта
    /// снизу или слева (DECSCUSR); без фокуса — контур ячейки. До 21.12 он
    /// был чертой в точку-две под ячейкой, и на снимке Романа в строке ввода
    /// его было не найти.
    fn draw_cursor(&mut self, surface: &mut Surface) {
        if !self.cursor_enabled
            || self.cursor_drawn
            || self.view > 0
            || self.hidden
            || self.col >= self.cols
            || self.row >= self.rows
        {
            return;
        }
        if self.focused && self.blink_off {
            return;
        }
        let line = self.scrolled + u64::from(self.row);
        let span = if self.is_wide_head(line, self.col) { 2 } else { 1 };
        let mut cell = self.cell_rect(self.col, self.row);
        cell.w *= span;
        // Цвет — текста этой ячейки, а не окна: курсор в поле редактора на
        // синем фоне цветом темы был бы тёмной чертой на тёмном.
        let index = (self.row * self.cols + self.col) as usize;
        let (ink, back) = self.colors(self.attrs[index]);
        let thin = (self.cell.1 / 16).max(1);
        if !self.focused {
            surface.fill(Rect::new(cell.x, cell.y, cell.w, thin), ink);
            surface.fill(Rect::new(cell.x, cell.bottom() - thin as i32, cell.w, thin), ink);
            surface.fill(Rect::new(cell.x, cell.y, thin, cell.h), ink);
            surface.fill(Rect::new(cell.right() - thin as i32, cell.y, thin, cell.h), ink);
        } else {
            match self.cursor_shape {
                CursorShape::Block => {
                    surface.fill(cell, ink);
                    let ch = self.cells[index];
                    if ch != ' ' && ch != WIDE_TAIL {
                        self.paint_glyph(surface, cell, ch, back);
                    }
                }
                CursorShape::Underline => {
                    let thick = (self.cell.1 / 8).max(2);
                    surface.fill(Rect::new(cell.x, cell.bottom() - thick as i32, cell.w, thick), ink);
                }
                CursorShape::Bar => {
                    let thick = (self.cell.0 / 6).max(2);
                    surface.fill(Rect::new(cell.x, cell.y, thick, cell.h), ink);
                }
            }
        }
        self.mark(cell);
        self.cursor_drawn = true;
    }

    fn erase_cursor(&mut self, surface: &mut Surface) {
        if !self.cursor_drawn {
            return;
        }
        self.cursor_drawn = false;
        if self.col >= self.cols || self.row >= self.rows {
            return;
        }
        // Перерисовываем ячейку целиком из теневого буфера: след курсора при
        // этом исчезает вместе с фоном, и знать, что именно было под ним, не
        // требуется.
        let ch = self.cells[(self.row * self.cols + self.col) as usize];
        self.draw_cell(surface, self.col, self.row, ch);
    }

    /// Нарисовать ячейку живого экрана. Пока вид поднят, живой экран не
    /// виден, и рисовать его некуда: он перерисуется целиком, когда вид
    /// опустят.
    fn draw_cell(&mut self, surface: &mut Surface, col: u32, row: u32, _ch: char) {
        if self.view > 0 || self.hidden {
            return;
        }
        self.paint_at(surface, self.scrolled + u64::from(row), row, col);
    }

    /// Нарисовать ячейку в строке экрана `row` знаком и цветом, какие даны;
    /// выделенная — с обменом текста и фона. `span` — сколько ячеек знак
    /// занимает (широкий — две).
    #[allow(clippy::too_many_arguments)]
    fn paint_cell(&mut self, surface: &mut Surface, col: u32, row: u32, ch: char, attr: Attr, selected: bool, span: u32) {
        let mut cell = self.cell_rect(col, row);
        cell.w *= span;
        let (fg, bg) = self.colors(attr);
        let (fg, bg) = if selected { (bg, fg) } else { (fg, bg) };
        // Фон заливается всегда, а не только под непробельным знаком: ячейка
        // рисуется поверх прежней, и остаток старого глифа иначе просвечивал бы
        // сквозь новый — сглаженный знак не закрывает собой всю ячейку.
        surface.fill(cell, bg);
        if ch != ' ' {
            self.paint_glyph(surface, cell, ch, fg);
        }
        self.mark(cell);
    }

    /// Положить знак в ячейку (фон уже залит): псевдографика и Брайль —
    /// прямоугольниками (см. [`boxdraw`]), знак начертания — им, остальное —
    /// запасным шрифтом ([`set_glyph_fallback`]), а не знаком вопроса (21.12:
    /// `❯` Claude Code рисовался `?`). Нет и там — пустая рамка.
    fn paint_glyph(&self, surface: &mut Surface, cell: Rect, ch: char, fg: Color) {
        let ch = boxdraw::substitute(ch);
        if (ch as u32) >= 0x2500 && boxdraw::draw(surface, Rect::new(cell.x, cell.y, self.cell.0, cell.h), ch, fg) {
            return;
        }
        // `✓✗○` есть в наборе генератора, но не в JetBrains Mono: в таблице у
        // них рамка `.notdef` (видно на снимке `term-tui`) — их рисует
        // запасной шрифт.
        if self.face.has(ch) && !matches!(ch, '✓' | '✗' | '○') {
            // Широкий знак из начертания (такого почти нет) — посередине.
            let x = cell.x + (cell.w.saturating_sub(self.cell.0) / 2) as i32;
            let mut buffer = [0u8; 4];
            typeface::draw(surface, self.face, x, cell.y, ch.encode_utf8(&mut buffer), fg, 255);
            return;
        }
        if let Some(fallback) = glyph_fallback() {
            if fallback(surface, cell, u32::from(self.face.ascent), ch, fg) {
                return;
            }
            // Пустая рамка: знак есть, глифа нет (в журнале ядра - раз на
            // знак).
            let t = (self.cell.1 / 16).max(1);
            let inner = Rect::new(cell.x + 1, cell.y + (cell.h / 6) as i32, cell.w.saturating_sub(2), cell.h - cell.h / 3);
            surface.fill(Rect::new(inner.x, inner.y, inner.w, t), fg);
            surface.fill(Rect::new(inner.x, inner.bottom() - t as i32, inner.w, t), fg);
            surface.fill(Rect::new(inner.x, inner.y, t, inner.h), fg);
            surface.fill(Rect::new(inner.right() - t as i32, inner.y, t, inner.h), fg);
            return;
        }
        let mut buffer = [0u8; 4];
        typeface::draw(surface, self.face, cell.x, cell.y, ch.encode_utf8(&mut buffer), fg, 255);
    }

    fn put_cell(&mut self, surface: &mut Surface, col: u32, row: u32, ch: char) {
        let index = (row * self.cols + col) as usize;
        // Сравнивается и символ, и цвет: ячейка, перекрашенная под тем же
        // символом, изменилась ровно так же, как ячейка с новым символом.
        if self.cells[index] == ch && self.attrs[index] == self.attr {
            return;
        }
        // Запись поверх половины широкого знака разрушает его целиком: вторая
        // половина без первой (и первая без второй) — пробел, как в xterm.
        let old = self.cells[index];
        if old == WIDE_TAIL && ch != WIDE_TAIL && col > 0 && self.cells[index - 1] != WIDE_TAIL {
            self.cells[index - 1] = ' ';
            self.cells[index] = ch;
            self.attrs[index] = self.attr;
            self.draw_cell(surface, col - 1, row, ' ');
        }
        if col + 1 < self.cols && self.cells[index + 1] == WIDE_TAIL && old != WIDE_TAIL {
            self.cells[index + 1] = ' ';
            self.cells[index] = ch;
            self.attrs[index] = self.attr;
            self.draw_cell(surface, col + 1, row, ' ');
        }
        self.cells[index] = ch;
        self.attrs[index] = self.attr;
        self.draw_cell(surface, col, row, ch);
    }

    /// Сдвинуть содержимое на строку вверх.
    fn scroll(&mut self, surface: &mut Surface) {
        let cols = self.cols as usize;
        if self.alternate.is_none() {
            self.keep_line(0);
        }
        self.cells.copy_within(cols.., 0);
        self.attrs.copy_within(cols.., 0);
        self.wraps.copy_within(1.., 0);
        if let Some(flag) = self.wraps.last_mut() {
            *flag = false;
        }
        let last = (self.rows as usize - 1) * cols;
        self.cells[last..].fill(' ');
        // Освободившаяся строка получает цвета окна, а не последний
        // назначенный: `scroll_up` заливает её именно фоном окна, и разойтись с
        // ним значило бы, что теневой буфер описывает не то, что на экране.
        self.attrs[last..].fill(Attr::DEFAULT);

        if self.hidden {
            // Не на экране — сдвигать нечего.
        } else if self.view > 0 {
            // Вид поднят: те же строки остаются на месте — он поднимается
            // вместе с ними, как в Windows Terminal, и вывод не уносит из-под
            // глаз то, что читают.
            // Упёрлись в начало прокрутки — самая старая строка ушла, и вид
            // всё-таки меняется.
            let limit = self.scrollback.len() as u32;
            if self.view < limit {
                self.view += 1;
            } else {
                self.view = limit;
                self.repaint(surface);
            }
        } else {
            // Пиксели сдвигаются сдвигом, а не перерисовкой глифов:
            // копирование внутри обычной памяти на порядок дешевле, чем
            // нарисовать заново несколько тысяч ячеек.
            let area = self.area();
            surface.scroll_up(area, self.cell.1, self.bg);
            self.mark(area);
        }

        self.col = 0;
        self.row = self.rows - 1;
    }

    fn newline(&mut self, surface: &mut Surface) {
        self.col = 0;
        self.index(surface);
    }

    /// Down a row in the same column (IND, `ESC D`): at the bottom of the
    /// scroll region the region moves up instead.
    pub fn index(&mut self, surface: &mut Surface) {
        if let Some((top, bottom)) = self.region {
            if self.row == bottom {
                self.shift_rows(surface, top, bottom, 1);
                return;
            }
        }
        if self.row + 1 < self.rows {
            self.row += 1;
        } else {
            let col = self.col;
            self.scroll(surface);
            self.col = col;
        }
    }

    fn tab(&mut self, surface: &mut Surface) {
        let stop = (self.col / TAB_STOP + 1) * TAB_STOP;
        if stop >= self.cols {
            self.newline(surface);
            return;
        }
        while self.col < stop {
            self.put_cell(surface, self.col, self.row, ' ');
            self.col += 1;
        }
    }

    /// Напечатать строку.
    pub fn write_str(&mut self, surface: &mut Surface, text: &str) {
        let had_cursor = self.cursor_drawn;
        self.erase_cursor(surface);
        self.wake_cursor();
        for ch in text.chars() {
            self.write_char(surface, ch);
        }
        if had_cursor || self.cursor_enabled {
            self.draw_cursor(surface);
        }
    }

    fn write_char(&mut self, surface: &mut Surface, ch: char) {
        match ch {
            '\n' => {
                // Конец строки, а не перенос: строка больше не продолжается.
                if let Some(flag) = self.wraps.get_mut(self.row as usize) {
                    *flag = false;
                }
                self.newline(surface);
                return;
            }
            '\r' => {
                self.col = 0;
                return;
            }
            '\t' => {
                self.tab(surface);
                return;
            }
            // Возврат на позицию. Символ не стирается — так же, как в любом
            // терминале: стирание делает последовательность «возврат, пробел,
            // возврат», и решает это тот, кто печатает.
            '\u{8}' => {
                self.col = self.col.saturating_sub(1);
                return;
            }
            _ => {}
        }
        // Ширина как у `wcwidth` (21.12): комбинирующие знаки и селекторы
        // вариантов ячейки не занимают (их не хранить — иначе они сдвигают
        // строку против того, как её считает программа), широкие — две.
        let width = wcwidth::width(ch);
        if width == 0 {
            return;
        }
        // Широкому знаку нужны две ячейки: последней в строке не хватает —
        // он переносится целиком (её — пробелом), как в xterm.
        if width == 2 && self.cols >= 2 && self.col + 1 == self.cols {
            self.put_cell(surface, self.col, self.row, ' ');
            self.col += 1;
        }
        // Перенос по правому краю: строка длиннее сетки продолжается снизу и
        // может утащить за собой прокрутку, поэтому проверка идёт до вывода.
        if self.col >= self.cols {
            if let Some(flag) = self.wraps.get_mut(self.row as usize) {
                *flag = true;
            }
            self.newline(surface);
        }
        // Управляющие знаки, кроме разобранных выше, в ячейку не попадают: у
        // них нет глифа, и хранить их значило бы рисовать `?` там, где
        // программа ничего не печатала. Всё остальное хранится как есть — знак
        // не из шрифта заменит на `?` уже начертание, а не сетка.
        let ch = if (ch as u32) < 0x20 || ch == '\u{7F}' { '?' } else { ch };
        self.put_cell(surface, self.col, self.row, ch);
        self.col += 1;
        if width == 2 && self.cols >= 2 {
            // Вторая половина; её запись перерисовывает первую на две ячейки.
            self.put_cell(surface, self.col, self.row, WIDE_TAIL);
            self.col += 1;
        }
    }
}

#[cfg(test)]
mod reflow_tests {
    use super::*;

    fn grid(cols: u32, rows: u32) -> (TextGrid, Surface) {
        let face = &typeface::data::MONONORMAL;
        let (cw, ch) = typeface::cell(face);
        let surface = Surface::new(cw * 200, ch * 100, Color::rgb(0, 0, 0)).unwrap();
        let grid = TextGrid::new(Rect::new(0, 0, cw * cols, ch * rows), face, Color::rgb(255, 255, 255), Color::rgb(0, 0, 0)).unwrap();
        (grid, surface)
    }

    fn resize(grid: &mut TextGrid, surface: &mut Surface, cols: u32, rows: u32) {
        let (cw, ch) = grid.cell;
        assert!(grid.rebind(surface, Rect::new(0, 0, cw * cols, ch * rows)));
    }

    /// Every line, scrollback then screen, joined by wrap marks.
    fn text(grid: &TextGrid) -> String {
        let mut out = String::new();
        let first = grid.scrolled - grid.scrollback.len() as u64;
        for line in first..grid.scrolled + u64::from(grid.rows) {
            let row: String = (0..grid.cols).map(|col| grid.cell_at(line, col).0).collect();
            let wrapped = if line < grid.scrolled {
                grid.scrollback[(line - first) as usize].wrapped
            } else {
                grid.wraps[(line - grid.scrolled) as usize]
            };
            if wrapped {
                out.push_str(&row);
            } else {
                out.push_str(row.trim_end());
                out.push('\n');
            }
        }
        out.trim_end().into()
    }

    #[test]
    fn narrow_then_wide_keeps_text() {
        let (mut grid, mut surface) = grid(20, 5);
        grid.write_str(&mut surface, "0123456789abcdefghij-tail\nline two\n$ ");
        let before = text(&grid);
        resize(&mut grid, &mut surface, 7, 3);
        assert_eq!(text(&grid), before);
        resize(&mut grid, &mut surface, 40, 10);
        assert_eq!(text(&grid), before);
        // All of it is back on the screen, the cursor after the prompt.
        assert_eq!(grid.scrollback.len(), 0);
        assert_eq!(grid.cursor_at(), (2, 2));
    }

    #[test]
    fn shrink_then_grow_brings_lines_back() {
        let (mut grid, mut surface) = grid(30, 10);
        for n in 0..8 {
            grid.write_str(&mut surface, &alloc::format!("line {n}\n"));
        }
        resize(&mut grid, &mut surface, 30, 3);
        assert_eq!(grid.cursor_at().0, 2);
        resize(&mut grid, &mut surface, 30, 10);
        assert_eq!(grid.cell_at(grid.scrolled, 0).0, 'l');
        assert_eq!(grid.cursor_at(), (8, 0));
    }

    /// Rows of the screen only, trimmed.
    fn screen(grid: &TextGrid) -> alloc::vec::Vec<String> {
        (0..grid.rows)
            .map(|row| (0..grid.cols).map(|col| grid.cells[(row * grid.cols + col) as usize]).collect::<String>().trim_end().into())
            .collect()
    }

    #[test]
    fn scroll_region_keeps_rows_outside() {
        let (mut grid, mut surface) = grid(10, 5);
        grid.write_str(&mut surface, "head\na\nb\nc\nfoot");
        // Region rows 2..4 (from one): newlines at its bottom move only it.
        grid.set_scroll_region(&mut surface, 1, 3);
        grid.move_to(&mut surface, 3, 0);
        grid.write_str(&mut surface, "\nd");
        assert_eq!(screen(&grid), ["head", "b", "c", "d", "foot"]);
        assert_eq!(grid.scrollback.len(), 0);
        // Reverse index at the region's top moves it down.
        grid.move_to(&mut surface, 1, 0);
        grid.reverse_index(&mut surface);
        assert_eq!(screen(&grid), ["head", "", "b", "c", "foot"]);
        // SU / SD.
        grid.scroll_region(&mut surface, 1);
        assert_eq!(screen(&grid), ["head", "b", "c", "", "foot"]);
        grid.scroll_region(&mut surface, -2);
        assert_eq!(screen(&grid), ["head", "", "", "b", "foot"]);
    }

    #[test]
    fn insert_delete_lines_and_chars() {
        let (mut grid, mut surface) = grid(10, 4);
        grid.write_str(&mut surface, "one\ntwo\nthree\nfour");
        grid.move_to(&mut surface, 1, 0);
        grid.insert_lines(&mut surface, 1);
        assert_eq!(screen(&grid), ["one", "", "two", "three"]);
        grid.insert_lines(&mut surface, -2);
        assert_eq!(screen(&grid), ["one", "three", "", ""]);
        grid.move_to(&mut surface, 0, 1);
        grid.insert_chars(&mut surface, 2);
        assert_eq!(screen(&grid)[0], "o  ne");
        grid.insert_chars(&mut surface, -3);
        assert_eq!(screen(&grid)[0], "oe");
    }

    #[test]
    fn alternate_screen_gives_the_main_one_back() {
        let (mut grid, mut surface) = grid(10, 3);
        grid.write_str(&mut surface, "$ top");
        grid.set_alternate(&mut surface, true);
        assert_eq!(screen(&grid), ["", "", ""]);
        grid.write_str(&mut surface, "1\n2\n3\n4\n5");
        assert_eq!(grid.scrollback.len(), 0);
        grid.set_alternate(&mut surface, false);
        assert_eq!(screen(&grid), ["$ top", "", ""]);
        assert_eq!(grid.cursor_at(), (0, 5));
    }

    /// 21.12: wide characters take two cells (as wcwidth), combining marks
    /// none; writing over half of a wide one breaks it to blanks.
    #[test]
    fn wide_characters_take_two_cells() {
        let (mut grid, mut surface) = grid(10, 3);
        grid.write_str(&mut surface, "a中b\u{301}❯");
        assert_eq!(grid.cursor_at(), (0, 5));
        assert_eq!(grid.cells[1], '中');
        assert_eq!(grid.cells[2], WIDE_TAIL);
        assert_eq!(grid.cells[3], 'b');
        assert_eq!(grid.cells[4], '❯');
        grid.select(&mut surface, (0, 0), (0, 4));
        assert_eq!(grid.selected_text(), "a中b❯");
        // Over the second half: the first goes too.
        grid.move_to(&mut surface, 0, 2);
        grid.write_str(&mut surface, "x");
        assert_eq!(&grid.cells[0..4], &['a', ' ', 'x', 'b']);
        // A wide one at the last column wraps whole.
        grid.move_to(&mut surface, 1, 9);
        grid.write_str(&mut surface, "中");
        assert_eq!(grid.cursor_at(), (2, 2));
        assert_eq!(grid.cells[20], '中');
    }

    /// 21.12: the cursor a program hid comes back with the modes.
    #[test]
    fn reset_modes_shows_the_cursor() {
        let (mut grid, mut surface) = grid(10, 3);
        grid.set_cursor(&mut surface, true);
        grid.set_cursor(&mut surface, false);
        grid.set_cursor_style(&mut surface, CursorShape::Bar, false);
        grid.set_alternate(&mut surface, true);
        let changed = grid.reset_modes(&mut surface);
        assert_eq!(changed, RESET_CURSOR | RESET_SHAPE | RESET_ALTERNATE);
        assert!(grid.cursor_visible());
        assert_eq!(grid.cursor_style(), (CursorShape::Block, true));
        assert_eq!(grid.reset_modes(&mut surface), 0);
    }
}
