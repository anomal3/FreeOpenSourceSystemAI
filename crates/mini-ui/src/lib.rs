// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Рисование поверх линейного фреймбуфера: прямоугольники, поверхности в
//! памяти, текст и простые элементы интерфейса.
//!
//! Крейт выделен из ядра, когда у той же графики появился второй потребитель —
//! установщик. Общий код здесь не ради экономии строк: композитор ядра и
//! установщик показывают человеку **одну и ту же** систему, и расхождение в
//! шрифте или в палитре между ними выглядело бы как две разные программы.
//!
//! Работает и до `ExitBootServices` (установщик берёт адрес буфера у GOP), и
//! после (ядро — из `BootInfo`): для рисования фреймбуфер — просто память с
//! известной геометрией, и что происходит вокруг, ему безразлично.
//!
//! # Две разные памяти
//!
//! Фреймбуфер — память устройства. Писать в него дорого, а **читать**
//! катастрофически дорого: это write-combining область, и чтение сбрасывает
//! буфер записи, чтобы отдать значение. Именно поэтому здесь нет ни одной
//! операции, читающей экран, и именно поэтому окна живут не на экране, а в
//! обычной памяти — в [`Surface`], откуда их можно читать, сравнивать и
//! перерисовывать сколько угодно.
//!
//! # Почему поверхности хранят уже упакованные пиксели
//!
//! Формат пикселя (порядок каналов) задаёт прошивка, и он один на всю машину.
//! Если поверхность хранит цвет в виде (R, G, B), то каждый вывод на экран —
//! это упаковка миллиона пикселей; если она хранит уже упакованные слова,
//! вывод становится копированием. Поэтому формат запоминается один раз при
//! создании [`Screen`], а [`Color::pixel`] обращается к нему.
//!
//! Цена — глобальное состояние. Плата за альтернативу выше: формат пришлось бы
//! протаскивать в каждую функцию рисования и в каждую структуру, которая
//! рисует.

#![no_std]

extern crate alloc;

/// Псевдографика по ячейке терминала: рамки и блоки от края до края (фаза С9).
pub mod boxdraw;
/// Классика — кромки и элементы Windows 98 (22.11).
pub mod classic;
/// Двойной щелчок — одно правило для стола и программ (21.12).
pub mod click;
pub mod draw;
/// Окно «Открыть» / «Сохранить как» — одно на все программы (20.11).
pub mod caret;
pub mod filedlg;
pub mod font;
pub mod glyphicon;
/// Картинки FIMG — значки программ из пакетов.
pub mod image;
pub mod iconset;
/// Поле адреса IPv4 из четырёх ячеек 0–255, как в Windows (11.12).
pub mod ipfield;
pub mod iconset_data;
/// Общий набор элементов программ с окнами: панели, вкладки, таблица, меню
/// (фаза С8).
pub mod kit;
/// Словарь элементов рабочего стола: строка списка, кнопка, плитка значка.
///
/// Переехал сюда из ядра в фазе 47c вместе с [`theme`]. Причина в том, что
/// окна перестали быть частью ядра: файловый менеджер рисует список,
/// а монитор — свои строки, и оба обязаны выглядеть так же, как рисует
/// стол. Оставить словарь в ядре значило бы либо второй словарь у программ,
/// либо интерфейс, собранный из двух разных.
pub mod paint;
/// Картинки QOI — обои стола (фаза 72a).
pub mod qoi;
/// Масштаб интерфейса в процентах (100/125/150/175/200, 20.11).
pub mod scale;
pub use scale::Scale;
/// Подсветка синтаксиса Блокнота (02.11).
pub mod syntax;
pub mod text;
/// The window of a long file operation (29.11): speed graph, time left.
pub mod transfer;
/// Палитра и размеры. См. [`paint`] — переехала оттуда же и по той же причине.
pub mod theme;
pub mod typeface;
/// Ширина знака в ячейках терминала, как `wcwidth` Linux (21.12).
pub mod wcwidth;
pub mod widget;
/// Word steps of text editing (29.11): Ctrl+arrows, Ctrl+Backspace/Delete.
pub mod words;

use core::sync::atomic::{AtomicU32, Ordering};

use alloc::vec::Vec;
use boot_info::{Framebuffer as FbInfo, PixelFormat};

/// Формат пикселя, запомненный при создании [`Screen`].
///
/// Ноль означает «не инициализирован»; варианты кодируются числами ниже.
static FORMAT: AtomicU32 = AtomicU32::new(FORMAT_UNSET);

const FORMAT_UNSET: u32 = 0;
const FORMAT_RGB: u32 = 1;
const FORMAT_BGR: u32 = 2;

/// Старший байт точки: непрозрачно. См. [`Color::pixel`].
const OPAQUE: u32 = 0xFF00_0000;

/// Запомнить формат пикселя машины.
fn set_format(format: PixelFormat) {
    let value = match format {
        PixelFormat::Rgb => FORMAT_RGB,
        PixelFormat::Bgr => FORMAT_BGR,
        PixelFormat::Unknown => FORMAT_UNSET,
    };
    FORMAT.store(value, Ordering::Release);
}

/// Формат «красный в младшем байте» — значение для [`use_raw_format`].
pub const PIXEL_RGB: u32 = FORMAT_RGB;
/// Формат «синий в младшем байте».
pub const PIXEL_BGR: u32 = FORMAT_BGR;

/// Формат пикселя этой машины числом. Ноль — ещё не известен.
///
/// Нужен ядру, чтобы сказать его программе: окно с фазы 47a есть и у неё, а
/// [`Screen`] — только у ядра.
#[must_use]
pub fn format_code() -> u32 {
    FORMAT.load(Ordering::Acquire)
}

/// Принять формат пикселя числом — так его узнаёт программа.
///
/// Программа рисует в поверхность своего окна, но [`Screen`] не создаёт: экран
/// принадлежит ядру, и приватный путь через [`Screen::new`] ей недоступен. Без
/// этого вызова [`Color::pixel`] отвечала бы нулём, и окно программы вышло бы
/// сплошь чёрным — при совершенно исправной отрисовке, что и делает такую
/// ошибку особенно дорогой в поисках.
///
/// Значение берётся из ответа ядра, а не выдумывается. Всё, что не [`PIXEL_RGB`]
/// и не [`PIXEL_BGR`], означает «формат неизвестен»: чёрное окно честнее, чем
/// нарисованное наугад, где красное перепутано с синим.
pub fn use_raw_format(code: u32) {
    let known = match code {
        FORMAT_RGB | FORMAT_BGR => code,
        _ => FORMAT_UNSET,
    };
    FORMAT.store(known, Ordering::Release);
}

/// Цвет в виде, не зависящем от машины.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Упакованное значение пикселя для этой машины.
    ///
    /// До создания [`Screen`] возвращает ноль: рисовать ещё некуда, и чёрный —
    /// самый безобидный ответ.
    ///
    /// Старший байт — прозрачность, и он всегда единицы. В описании UEFI он
    /// назван зарезервированным и никем не читается; у телефона кадровый буфер
    /// — слой наложения, который контроллер смешивает с фоном, и ноль там
    /// означает чёрный экран при исправно идущей отрисовке.
    #[must_use]
    pub fn pixel(self) -> u32 {
        let (r, g, b) = (u32::from(self.r), u32::from(self.g), u32::from(self.b));
        match FORMAT.load(Ordering::Acquire) {
            // Little-endian: `Rgb` означает «байт 0 — красный», то есть красный
            // попадает в младшие восемь бит слова. Перепутать Rgb и Bgr —
            // классическая ошибка, после которой синий интерфейс краснеет.
            FORMAT_RGB => OPAQUE | r | (g << 8) | (b << 16),
            FORMAT_BGR => OPAQUE | b | (g << 8) | (r << 16),
            _ => 0,
        }
    }

    /// Разобрать упакованный пиксель обратно в цвет.
    ///
    /// Обратна [`Color::pixel`] и нужна ровно одному: сглаживанию шрифта.
    /// Надпись, нарисованная без фона (заголовок окна, подпись значка),
    /// смешивается с тем, что под ней, — а узнать это «что» можно только
    /// прочитав точку. Поверхность читать можно; экран — нет, и поэтому
    /// сглаживание работает только там, где рисуют в память.
    #[must_use]
    pub fn from_pixel(pixel: u32) -> Self {
        let (a, b, c) = (
            (pixel & 0xFF) as u8,
            ((pixel >> 8) & 0xFF) as u8,
            ((pixel >> 16) & 0xFF) as u8,
        );
        match FORMAT.load(Ordering::Acquire) {
            FORMAT_RGB => Self { r: a, g: b, b: c },
            FORMAT_BGR => Self { r: c, g: b, b: a },
            _ => Self { r: 0, g: 0, b: 0 },
        }
    }

    /// Смешать два цвета в заданной пропорции: `weight = 0` — целиком `self`,
    /// `255` — целиком `other`.
    ///
    /// Нужно для затенения: рамка неактивного окна — это его цвет, приглушённый
    /// к фону, а не отдельно подобранный третий цвет.
    #[must_use]
    pub const fn mix(self, other: Self, weight: u8) -> Self {
        Self {
            r: blend(self.r, other.r, weight),
            g: blend(self.g, other.g, weight),
            b: blend(self.b, other.b, weight),
        }
    }
}

/// Точка `src` поверх `dst`: альфа в старшем байте, цвет заранее умножен на
/// неё (как у Wayland). Порядок красного и синего не важен — каналы
/// считаются одинаково; альфа результата — по тому же правилу.
#[must_use]
#[inline]
pub fn over(src: u32, dst: u32) -> u32 {
    let alpha = src >> 24;
    if alpha == 0xff {
        return src;
    }
    if alpha == 0 {
        return dst;
    }
    let inverse = 255 - alpha;
    let channel = |shift: u32| {
        let s = (src >> shift) & 0xff;
        let d = (dst >> shift) & 0xff;
        (s + (d * inverse + 127) / 255).min(255) << shift
    };
    channel(0) | channel(8) | channel(16) | channel(24)
}

/// Смешать два значения канала. Отдельная функция, а не замыкание внутри
/// [`Color::mix`]: в `const fn` замыкания вызывать нельзя.
const fn blend(a: u8, b: u8, weight: u8) -> u8 {
    let a = a as u16;
    let b = b as u16;
    let w = weight as u16;
    ((a * (255 - w) + b * w) / 255) as u8
}

/// Прямоугольник. Начало со знаком: окно вправе выехать за край экрана, и
/// отрицательная координата — законное состояние, а не ошибка.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const EMPTY: Self = Self { x: 0, y: 0, w: 0, h: 0 };

    #[must_use]
    pub const fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// Правая граница (исключающая).
    #[must_use]
    pub const fn right(&self) -> i32 {
        self.x + self.w as i32
    }

    /// Нижняя граница (исключающая).
    #[must_use]
    pub const fn bottom(&self) -> i32 {
        self.y + self.h as i32
    }

    /// Пересечение. Пустой прямоугольник, если пересечения нет.
    #[must_use]
    pub fn intersect(&self, other: &Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= x || bottom <= y {
            return Self::EMPTY;
        }
        Self { x, y, w: (right - x) as u32, h: (bottom - y) as u32 }
    }

    /// Наименьший прямоугольник, содержащий оба.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self { x, y, w: (right - x) as u32, h: (bottom - y) as u32 }
    }

    /// Сдвинуть.
    #[must_use]
    pub const fn translate(&self, dx: i32, dy: i32) -> Self {
        Self { x: self.x + dx, y: self.y + dy, w: self.w, h: self.h }
    }

    /// Уменьшить со всех сторон на `margin`.
    #[must_use]
    pub fn shrink(&self, margin: u32) -> Self {
        let twice = margin.saturating_mul(2);
        if self.w <= twice || self.h <= twice {
            return Self::EMPTY;
        }
        Self {
            x: self.x + margin as i32,
            y: self.y + margin as i32,
            w: self.w - twice,
            h: self.h - twice,
        }
    }

    #[must_use]
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// Поверхность в обычной памяти: то, во что рисуют окна и экраны установщика.
///
/// Пиксели хранятся уже упакованными под формат машины — см. заголовок модуля.
/// Где лежат пиксели поверхности.
///
/// Появилось в фазе 47a, и вот зачем. Окно программы рисует сама программа, то
/// есть пиксели обязаны лежать в страницах, отображённых в её адресное
/// пространство, — а такие страницы заводит ядро и адресует сырым указателем.
/// Куча для них не годится: она не выровнена по странице и не лежит на кадрах,
/// которые можно кому-то отобразить.
///
/// Перечисление приватное, и это главное его свойство: снаружи [`Surface`]
/// осталась ровно той же — те же методы, те же подписи, — поэтому ни один из
/// десяти её потребителей в ядре и ни один в установщике не заметил перемены.
enum Pixels {
    /// Своя память. Так живут все поверхности, кроме окон программ.
    Owned(Vec<u32>),
    /// Чужая память: кадры, которые завёл и которыми владеет кто-то другой.
    ///
    /// Поверхность здесь — только окно наружу, и освобождать эту память при
    /// разрушении она не имеет права: у кадров есть владелец, и он один знает,
    /// когда их вернуть.
    Borrowed { base: *mut u32, len: usize },
}

pub struct Surface {
    pixels: Pixels,
    width: u32,
    height: u32,
}

// SAFETY: единственное, что мешает вывести `Send` автоматически, — сырой
// указатель в [`Pixels::Borrowed`]. Он адресует кадры, выданные аллокатором
// ядра под одну эту поверхность; ни на какой поток они не завязаны, а владелец
// у них ровно один — тот, кто их завёл. Ровно тем же рассуждением и по той же
// причине `Send` объявлен у [`Screen`].
unsafe impl Send for Surface {}

impl Surface {
    /// Поверхность без единой точки.
    ///
    /// Нужна одному: композитор вынимает буфер кадра из себя на время сборки,
    /// потому что иначе он занят изменяемой ссылкой, пока читаются все
    /// остальные слои. Место, откуда его вынули, обязано чем-то быть заполнено,
    /// и пустая поверхность дешевле `Option`, который пришлось бы разворачивать
    /// на каждом обращении.
    pub const EMPTY: Self = Self { pixels: Pixels::Owned(Vec::new()), width: 0, height: 0 };

    /// Поверхность поверх чужой памяти.
    ///
    /// Заведена ради окна программы: пиксели лежат в кадрах, которые ядро
    /// отобразило программе, и рисует в них она сама.
    ///
    /// # Safety
    ///
    /// `base` обязан адресовать не меньше `width * height` пикселей по четыре
    /// байта, быть выровненным под `u32` и оставаться живым **дольше**, чем эта
    /// поверхность. Освобождать эту память поверхность не будет: у неё есть
    /// владелец, и разрушение здесь ничего не возвращает в пул.
    #[must_use]
    pub unsafe fn from_raw(base: *mut u32, width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 || base.is_null() {
            return None;
        }
        let len = (width as usize).checked_mul(height as usize)?;
        Some(Self { pixels: Pixels::Borrowed { base, len }, width, height })
    }

    /// Пиксели на чтение.
    fn as_slice(&self) -> &[u32] {
        match &self.pixels {
            Pixels::Owned(pixels) => pixels,
            // SAFETY: условие [`Surface::from_raw`] — указатель адресует `len`
            // пикселей и жив дольше поверхности.
            Pixels::Borrowed { base, len } => unsafe {
                core::slice::from_raw_parts(*base as *const u32, *len)
            },
        }
    }

    /// Пиксели на запись.
    fn as_mut_slice(&mut self) -> &mut [u32] {
        match &mut self.pixels {
            Pixels::Owned(pixels) => pixels,
            // SAFETY: то же условие; изменяемая ссылка на саму поверхность
            // здесь одна, значит и на её пиксели тоже.
            Pixels::Borrowed { base, len } => unsafe {
                core::slice::from_raw_parts_mut(*base, *len)
            },
        }
    }

    /// Создать поверхность, залитую цветом.
    ///
    /// Возвращает `None`, если памяти не хватило: поверхность размером с экран —
    /// это несколько мегабайт, и отказ здесь совершенно реален. Паниковать
    /// из-за этого нельзя — и ядро, и установщик обязаны продолжить работу без
    /// графики.
    #[must_use]
    pub fn new(width: u32, height: u32, fill: Color) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let len = (width as usize).checked_mul(height as usize)?;
        let mut pixels = Vec::new();
        // `try_reserve_exact`, а не `vec![]`: отказ аллокатора обязан вернуться
        // ошибкой, а не уйти в `handle_alloc_error` и остановить систему.
        pixels.try_reserve_exact(len).ok()?;
        pixels.resize(len, fill.pixel());
        Some(Self { pixels: Pixels::Owned(pixels), width, height })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Границы поверхности в её собственных координатах.
    #[must_use]
    pub const fn bounds(&self) -> Rect {
        Rect { x: 0, y: 0, w: self.width, h: self.height }
    }

    /// All pixels, row after row (width * height words), for handing the whole
    /// surface to the firmware's Blt.
    #[must_use]
    pub fn pixels(&self) -> &[u32] {
        self.as_slice()
    }

    /// Одна строка пикселей — для вывода на экран без промежуточных копий.
    #[must_use]
    pub fn row(&self, y: u32) -> &[u32] {
        let start = (y as usize) * (self.width as usize);
        let width = self.width as usize;
        &self.as_slice()[start..start + width]
    }

    /// Прочитать пиксель. За пределами поверхности — ноль.
    ///
    /// Поверхность живёт в обычной памяти, и это единственная причина, по
    /// которой чтение здесь вообще есть: у экрана такого метода нет и быть не
    /// может — чтение write-combining памяти сбрасывает буфер записи.
    #[must_use]
    pub fn get(&self, x: u32, y: u32) -> u32 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        let at = (y as usize) * (self.width as usize) + (x as usize);
        self.as_slice()[at]
    }

    /// Одна строка пикселей на запись.
    ///
    /// Нужна тем, кто заполняет строку целиком и считает цвет каждой точки сам:
    /// обоям рабочего стола. Через [`Surface::put`] это стоило бы проверки
    /// границ на каждую из миллиона точек кадра, а в эмуляторе без ускорения
    /// такая проверка — не «немного дороже», а разница между мгновенной
    /// перерисовкой и отстающей на секунду картинкой.
    ///
    /// Пустой срез за пределами поверхности: вызывающий и так пишет в цикле по
    /// строкам, и отдельная проверка у него была бы третьей подряд.
    pub fn row_mut(&mut self, y: u32) -> &mut [u32] {
        if y >= self.height {
            return &mut [];
        }
        let start = (y as usize) * (self.width as usize);
        let width = self.width as usize;
        &mut self.as_mut_slice()[start..start + width]
    }

    /// Вывести часть другой поверхности в эту.
    ///
    /// То же, что [`Screen::blit`], но между двумя кусками обычной памяти:
    /// нужно сборке кадра, которая складывает слои в буфер, а не сразу на
    /// экран. Обрезка по обеим границам — здесь, вызывающему ею заниматься не
    /// нужно.
    pub fn blit_from(&mut self, source: &Self, dst: (i32, i32), src_rect: Rect) {
        let src = src_rect.intersect(&source.bounds());
        if src.is_empty() {
            return;
        }
        let placed = Rect::new(dst.0, dst.1, src.w, src.h);
        let visible = placed.intersect(&self.bounds());
        if visible.is_empty() {
            return;
        }
        let skip_x = (visible.x - placed.x) as u32;
        let skip_y = (visible.y - placed.y) as u32;
        let stride = self.width as usize;
        for row in 0..visible.h {
            let line = source.row(src.y as u32 + skip_y + row);
            let from = (src.x as u32 + skip_x) as usize;
            let slice = &line[from..from + visible.w as usize];
            let start = ((visible.y as u32 + row) as usize) * stride + visible.x as usize;
            let len = slice.len();
            self.as_mut_slice()[start..start + len].copy_from_slice(slice);
        }
    }

    /// Положить часть другой поверхности поверх этой — по альфе её точек.
    ///
    /// Альфа источника — в старшем байте, цвет заранее умножен на неё (так у
    /// Wayland). Нужно окнам с прозрачными тенью и углами, которые рисует
    /// сама программа: они ложатся на то, что под ними, а не на подложку.
    /// Результат непрозрачен — это кадр, под ним ничего нет.
    pub fn blend_from(&mut self, source: &Self, dst: (i32, i32), src_rect: Rect) {
        let src = src_rect.intersect(&source.bounds());
        if src.is_empty() {
            return;
        }
        let placed = Rect::new(dst.0, dst.1, src.w, src.h);
        let visible = placed.intersect(&self.bounds());
        if visible.is_empty() {
            return;
        }
        let skip_x = (visible.x - placed.x) as u32;
        let skip_y = (visible.y - placed.y) as u32;
        let stride = self.width as usize;
        for row in 0..visible.h {
            let line = source.row(src.y as u32 + skip_y + row);
            let from = (src.x as u32 + skip_x) as usize;
            let slice = &line[from..from + visible.w as usize];
            let start = ((visible.y as u32 + row) as usize) * stride + visible.x as usize;
            let target = &mut self.as_mut_slice()[start..start + slice.len()];
            for (pixel, &top) in target.iter_mut().zip(slice) {
                *pixel = over(top, *pixel) | OPAQUE;
            }
        }
    }

    /// Нарисовать однобитную картинку: точка ставится там, где в маске единица.
    ///
    /// Тот же формат маски, что у [`Screen::draw_bitmap`], и заведён он ради
    /// того же — указателя мыши, который обязан пропускать сквозь себя то, что
    /// под ним.
    pub fn draw_bitmap(&mut self, at: (i32, i32), rows: &[u16], width: u32, color: Color) {
        let width = width.min(16);
        let pixel = color.pixel();
        for (row, bits) in rows.iter().copied().enumerate() {
            let y = at.1 + row as i32;
            if y < 0 {
                continue;
            }
            for column in 0..width {
                if bits & (1 << (width - 1 - column)) == 0 {
                    continue;
                }
                let x = at.0 + column as i32;
                if x < 0 {
                    continue;
                }
                self.put(x as u32, y as u32, pixel);
            }
        }
    }

    /// Поставить пиксель. Координаты за пределами поверхности игнорируются:
    /// рисующий код обрезкой заниматься не должен.
    pub fn put(&mut self, x: u32, y: u32, pixel: u32) {
        if x >= self.width || y >= self.height {
            return;
        }
        let at = (y as usize) * (self.width as usize) + (x as usize);
        self.as_mut_slice()[at] = pixel;
    }

    /// Залить прямоугольник.
    pub fn fill(&mut self, rect: Rect, color: Color) {
        let rect = rect.intersect(&self.bounds());
        if rect.is_empty() {
            return;
        }
        let pixel = color.pixel();
        let width = self.width as usize;
        for y in rect.y..rect.bottom() {
            let start = (y as usize) * width + rect.x as usize;
            let w = rect.w as usize;
            self.as_mut_slice()[start..start + w].fill(pixel);
        }
    }

    /// Обвести прямоугольник рамкой толщиной `thickness` внутрь.
    pub fn frame(&mut self, rect: Rect, thickness: u32, color: Color) {
        if rect.is_empty() || thickness == 0 {
            return;
        }
        let t = thickness;
        self.fill(Rect::new(rect.x, rect.y, rect.w, t), color);
        self.fill(Rect::new(rect.x, rect.bottom() - t as i32, rect.w, t), color);
        self.fill(Rect::new(rect.x, rect.y, t, rect.h), color);
        self.fill(Rect::new(rect.right() - t as i32, rect.y, t, rect.h), color);
    }

    /// Сдвинуть содержимое прямоугольника вверх на `lines` строк, освободившееся
    /// снизу залить цветом.
    ///
    /// Существует ради прокрутки текста: сдвиг внутри обычной памяти стоит на
    /// порядки дешевле перерисовки всех глифов заново, и — в отличие от сдвига на
    /// экране — вообще возможен, потому что поверхность можно читать.
    pub fn scroll_up(&mut self, rect: Rect, lines: u32, fill: Color) {
        let rect = rect.intersect(&self.bounds());
        if rect.is_empty() || lines == 0 {
            return;
        }
        if lines >= rect.h {
            self.fill(rect, fill);
            return;
        }
        let stride = self.width as usize;
        let x = rect.x as usize;
        let w = rect.w as usize;
        for y in 0..(rect.h - lines) {
            let dst = ((rect.y as u32 + y) as usize) * stride + x;
            let src = ((rect.y as u32 + y + lines) as usize) * stride + x;
            // `copy_within` на всём буфере, а не построчная копия срезов: две
            // непересекающиеся строки одного среза иначе не одолжить.
            self.as_mut_slice().copy_within(src..src + w, dst);
        }
        let cleared = Rect::new(rect.x, rect.bottom() - lines as i32, rect.w, lines);
        self.fill(cleared, fill);
    }
}

/// Экран: линейный фреймбуфер, полученный от прошивки.
pub struct Screen {
    base: *mut u32,
    width: u32,
    height: u32,
    /// Пикселей на строку развёртки; может быть больше `width`.
    stride: u32,
}

// SAFETY: единственное, что мешает вывести `Send` автоматически, — сырой
// указатель. Он адресует память устройства, не привязанную ни к какому потоку и
// не имеющую владельца, которого можно было бы бросить.
unsafe impl Send for Screen {}

impl Screen {
    /// Создать экран по описанию фреймбуфера.
    ///
    /// Возвращает `None`, если фреймбуфера нет, формат пикселя неизвестен или
    /// заявленный размер не сходится с геометрией.
    #[must_use]
    pub fn new(fb: &FbInfo) -> Option<Self> {
        if !fb.is_present() || fb.format == PixelFormat::Unknown {
            return None;
        }
        // Геометрия приходит из-за границы доверия: проверяем, что заявленный
        // размер действительно вмещает stride * height 32-битных пикселей.
        let needed = u64::from(fb.stride) * u64::from(fb.height) * 4;
        if fb.width == 0 || fb.height == 0 || fb.stride < fb.width || needed > fb.size {
            return None;
        }
        set_format(fb.format);
        Some(Self {
            base: fb.base as *mut u32,
            width: fb.width,
            height: fb.height,
            stride: fb.stride,
        })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub const fn bounds(&self) -> Rect {
        Rect { x: 0, y: 0, w: self.width, h: self.height }
    }

    /// Залить прямоугольник экрана.
    pub fn fill(&self, rect: Rect, color: Color) {
        let rect = rect.intersect(&self.bounds());
        if rect.is_empty() {
            return;
        }
        let pixel = color.pixel();
        for y in rect.y..rect.bottom() {
            let start = (y as usize) * (self.stride as usize) + rect.x as usize;
            // Строка целиком, а не пиксель за пикселем. Разница не
            // косметическая: `write_volatile` компилятор не вправе ни объединить,
            // ни векторизовать, и заливка шла по четыре байта за раз. На экране
            // 1920×1080 это превращало обычное переключение окон в четверть
            // секунды работы — за это время терялось следующее нажатие клавиши,
            // потому что клавиатуру некому было опросить.
            //
            // SAFETY: `start + rect.w` не выходит за `stride * height` пикселей —
            // это проверено в `new` против заявленного `fb.size`, а
            // прямоугольник обрезан по границам экрана. Ссылка живёт только
            // внутри этой итерации, и другой ссылки на те же пиксели нет:
            // фреймбуфер трогает один рабочий стол из одной задачи.
            let row = unsafe { core::slice::from_raw_parts_mut(self.base.add(start), rect.w as usize) };
            row.fill(pixel);
        }
    }

    /// Нарисовать однобитную картинку: точка ставится там, где в маске единица.
    ///
    /// Заведено ради указателя мыши, и другого способа его нарисовать нет.
    /// [`Surface`] выводится прямоугольником целиком, а курсор обязан пропускать
    /// сквозь себя то, что под ним: непрозрачный прямоугольник вокруг стрелки
    /// закрывал бы текст, над которым она стоит.
    ///
    /// Строка маски — `u16`, старший используемый бит слева; ширина не больше 16
    /// точек. Ограничение не мешает: курсор шире шестнадцати точек не бывает, а
    /// произвольная ширина потребовала бы срезов срезов ради одной картинки.
    pub fn draw_bitmap(&self, at: (i32, i32), rows: &[u16], width: u32, color: Color) {
        let width = width.min(16);
        let pixel = color.pixel();
        let bounds = self.bounds();

        for (row, bits) in rows.iter().copied().enumerate() {
            let y = at.1 + row as i32;
            if y < 0 || y >= bounds.h as i32 {
                continue;
            }
            for column in 0..width {
                if bits & (1 << (width - 1 - column)) == 0 {
                    continue;
                }
                let x = at.0 + column as i32;
                if x < 0 || x >= bounds.w as i32 {
                    continue;
                }
                let offset = (y as usize) * (self.stride as usize) + x as usize;
                // SAFETY: координаты обрезаны по границам экрана, а `stride *
                // height` пикселей проверено в `new` против заявленного размера
                // буфера. `write_volatile` — как и в `fill`.
                unsafe { self.base.add(offset).write_volatile(pixel) };
            }
        }
    }

    /// Вывести часть поверхности на экран.
    ///
    /// `dst` задаёт, куда на экране попадёт начало `src_rect` поверхности. Всё,
    /// что не попадает в экран, отсекается здесь — вызывающему обрезкой
    /// заниматься не нужно.
    pub fn blit(&self, surface: &Surface, dst: (i32, i32), src_rect: Rect) {
        let src = src_rect.intersect(&surface.bounds());
        if src.is_empty() {
            return;
        }
        // Прямоугольник на экране, куда это ляжет, и то, что от него осталось
        // после обрезки по краям.
        let placed = Rect::new(dst.0, dst.1, src.w, src.h);
        let visible = placed.intersect(&self.bounds());
        if visible.is_empty() {
            return;
        }
        // На сколько обрезка съела слева и сверху — на столько же сдвигается
        // начало чтения из поверхности.
        let skip_x = (visible.x - placed.x) as u32;
        let skip_y = (visible.y - placed.y) as u32;

        for row in 0..visible.h {
            let source = surface.row(src.y as u32 + skip_y + row);
            let from = (src.x as u32 + skip_x) as usize;
            let slice = &source[from..from + visible.w as usize];
            let start =
                ((visible.y as u32 + row) as usize) * (self.stride as usize) + visible.x as usize;
            // SAFETY: см. `fill`; и строка поверхности, и место на экране
            // обрезаны по своим границам выше, а копия идёт строкой — по той же
            // причине, по которой залив­ка перестала идти по пикселю.
            let target =
                unsafe { core::slice::from_raw_parts_mut(self.base.add(start), slice.len()) };
            target.copy_from_slice(slice);
        }
    }
}
