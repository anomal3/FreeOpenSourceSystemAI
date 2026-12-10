// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Своя среда выполнения .NET: интерпретатор IL (веха v0.7c, фазы N2–N3).
//!
//! # Что умеет
//!
//! Фаза N2 — программа без объектов: статические методы, арифметика
//! `int32`/`int64`/`native int`/`float64` по таблицам ECMA-335, ветвления и
//! `switch`, строки из кучи `#US`, одномерные массивы.
//!
//! Фаза N3a — объекты: классы и поля, конструкторы, виртуальные вызовы и
//! интерфейсы (явная реализация, повторная реализация в наследнике, члены по
//! умолчанию), статические конструкторы, структуры с копированием по значению,
//! упаковка, `is`/`as`/приведения, инициализаторы массивов из данных сборки.
//!
//! Фаза N3b — исключения: `throw`, `catch` по типу, фильтры `when`, `finally`
//! и `fault`, `rethrow`, исключения самой среды, которые программа ловит
//! ([`eh`]).
//!
//! Фаза N3c — обобщения, специализированные значимыми типами, делегаты,
//! замыкания и события. Фаза N3d — точный сборщик мусора ([`gc`]).
//!
//! Фаза N4 — базовая библиотека: строки, коллекции, дробные числа, Linq,
//! перечисления. Печать и разбор чисел повторяют .NET до символа
//! ([`number`]), а `float32` на стеке — отдельный вид значения, потому что
//! .NET считает его в одинарной точности. Массив примитивов хранит числа своей
//! ширины (`heap::Items`), имена перечислений берутся из метаданных ([`enums`]).
//!
//! Фаза N5a — файлы: `System.IO` на C# поверх файловых членов [`Host`]; на
//! машине разработчика хост — каталог-песочница ([`sandbox`]).
//!
//! Фаза N5b — время и окружение: `DateTime`, `TimeSpan`, `Stopwatch` и
//! `Environment` на C#; часы, сон, число процессоров у [`Host`], командная
//! строка и `Environment.Exit` — у самой среды ([`VmError::Exit`]).
//!
//! Фаза N7g — `decimal`: 96-битная мантисса с масштабом и округлением к чётному
//! ([`decimal`]), печать — тем же форматером, что у остальных чисел.
//!
//! Фаза N9 — `System.Drawing` как в GDI+: пути, перья, кисти, сглаживание,
//! `Bitmap`, преобразования и отсечение. Рисует крейт `raster` ([`gdi`]) прямо
//! в точки окна ([`Host::window_pixels`]) или в массив картинки.
//!
//! Чего нет — потоков. Встреча с неподдержанным — не падение и не
//! молчание, а [`VmError`] с полным именем члена или кодом инструкции и местом.
//!
//! # Базовая библиотека
//!
//! Программа ссылается на `System.Runtime` и `System.Console` от Microsoft, а
//! работает поверх своей библиотеки на C# (`tools/dotnet/corelib`), в которую
//! ссылки разрешаются по имени типа и члена ([`loader`]). То, что нельзя
//! написать на C#, библиотека объявляет `InternalCall`, и это член в Rust
//! ([`natives`]).
//!
//! # Почему явный стек кадров, а не рекурсия
//!
//! Вызов метода C# не вызывает функцию Rust: кадр кладётся в вектор, и цикл
//! исполнения продолжает уже его. Даже статический конструктор, который нужен
//! посреди инструкции, запускается кадром, после которого инструкция
//! выполняется заново. У программы на FreeOS стек небольшой и фиксированный,
//! и рекурсивный интерпретатор падал бы на глубине, до которой настоящий
//! `dotnet` доходит спокойно. Здесь глубину ограничивает [`vm::MAX_FRAMES`].
//!
//! # Почему `no_std`
//!
//! Один и тот же крейт работает в `/bin/dotnet` на FreeOS и в
//! `cargo xtask clr-check` на машине разработчика, где его вывод сравнивается с
//! выводом настоящего `dotnet` на тех же сборках. Всё, что нужно ему снаружи, —
//! куда печатать ([`Host`]).

#![no_std]

extern crate alloc;

#[cfg(any(test, feature = "std"))]
extern crate std;

mod dispatch;
mod eh;
mod enums;
mod gc;
mod gdi;
mod heap;
mod loader;
mod natives;
pub mod decimal;
pub mod number;
#[cfg(any(test, feature = "std"))]
pub mod sandbox;
mod objects;
mod ops;
mod places;
mod types;
mod value;
pub mod vm;

#[cfg(test)]
mod tests;

use alloc::string::String;
use core::fmt;

pub use value::{ObjRef, Pointer, Value};

use alloc::vec::Vec;
pub use vm::Vm;

/// Имена сборок, на которые ссылается сборка `data` (таблица `AssemblyRef`):
/// по ним хост находит библиотеки программы рядом с ней.
pub fn assembly_references(data: &[u8]) -> Result<Vec<String>, VmError> {
    use clr_meta::tables::id;
    let assembly = clr_meta::Assembly::parse(data)?;
    let mut names = Vec::new();
    for row in 1..=assembly.tables.rows(id::ASSEMBLY_REF) {
        let name = assembly.root.strings.get(assembly.tables.column(id::ASSEMBLY_REF, row, 6)?)?;
        names.push(String::from(name));
    }
    Ok(names)
}

/// То, что среда берёт у системы, на которой работает.
///
/// Файловые члены (фаза N5a) получают путь уже полным и разобранным — с `/`,
/// без `.` и `..`: относительные пути, текущий каталог и разделители решает
/// `System.IO.Path` на C#. По умолчанию файлов у хоста нет, и программа
/// получает исключение, а не падение среды.
pub trait Host {
    /// Напечатать текст в стандартный вывод программы.
    fn write_out(&mut self, text: &str);

    /// Текущий каталог программы — полный путь, от него считаются относительные.
    fn current_dir(&mut self) -> String {
        String::from("/")
    }

    /// Прочитать файл целиком.
    fn read_file(&mut self, path: &str) -> Result<Vec<u8>, IoError> {
        let _ = path;
        Err(IoError::Unsupported)
    }

    /// Записать файл целиком, создав его; `append` — дописать в конец.
    fn write_file(&mut self, path: &str, data: &[u8], append: bool) -> Result<(), IoError> {
        let _ = (path, data, append);
        Err(IoError::Unsupported)
    }

    /// Удалить файл (не каталог).
    fn remove_file(&mut self, path: &str) -> Result<(), IoError> {
        let _ = path;
        Err(IoError::Unsupported)
    }

    /// Создать один каталог; родитель обязан существовать.
    fn create_dir(&mut self, path: &str) -> Result<(), IoError> {
        let _ = path;
        Err(IoError::Unsupported)
    }

    /// Удалить пустой каталог.
    fn remove_dir(&mut self, path: &str) -> Result<(), IoError> {
        let _ = path;
        Err(IoError::Unsupported)
    }

    /// Переименовать или перенести файл либо каталог.
    fn rename(&mut self, from: &str, to: &str) -> Result<(), IoError> {
        let _ = (from, to);
        Err(IoError::Unsupported)
    }

    /// Что лежит по пути и сколько в нём байт.
    fn stat(&mut self, path: &str) -> Result<(FileKind, u64), IoError> {
        let _ = path;
        Err(IoError::Unsupported)
    }

    /// Имена в каталоге, без `.` и `..`, в порядке файловой системы.
    fn list_dir(&mut self, path: &str) -> Result<Vec<String>, IoError> {
        let _ = path;
        Err(IoError::Unsupported)
    }

    /// Работает ли среда внутри FossAi (10.12.2026): `FossAi.Sdk` по этому
    /// знает, что системные вызовы настоящие.
    fn is_fossai(&mut self) -> bool {
        false
    }

    /// Карточка уведомления на столе (`FossAi.Notifications.Toast`): её
    /// номер или `None`.
    fn notify(&mut self, title: &str, body: &str) -> Option<u32> {
        let _ = (title, body);
        None
    }

    /// Строка о системе (`user_abi::SYSTEXT_*`) для `FossAi.SystemInfo`.
    fn system_text(&mut self, key: u32) -> Option<String> {
        let _ = key;
        None
    }

    /// Сырой системный вызов (`FossAi.Native.Syscall`): ответ ядра или
    /// `None`, если у хоста вызовов нет.
    fn raw_syscall(&mut self, number: i32, args: [i64; 3]) -> Option<i64> {
        let _ = (number, args);
        None
    }

    /// Время суток (фаза N5b): тики по 100 нс от начала эпохи Unix, UTC.
    fn utc_now(&mut self) -> i64 {
        0
    }

    /// На сколько минут местное время впереди UTC.
    fn local_offset_minutes(&mut self) -> i32 {
        0
    }

    /// Монотонные часы: наносекунды от произвольной точки, не убывают.
    fn monotonic_nanos(&mut self) -> u64 {
        0
    }

    /// Уснуть на столько миллисекунд.
    fn sleep(&mut self, milliseconds: u32) {
        let _ = milliseconds;
    }

    /// Сколько процессоров у машины.
    fn processor_count(&mut self) -> u32 {
        1
    }

    /// Открыть окно с содержимым `width`×`height` (фаза N6a). Номер окна или
    /// `None`, если окон у хоста нет.
    fn window_open(&mut self, title: &str, width: u32, height: u32) -> Option<u32> {
        let _ = (title, width, height);
        None
    }

    /// Залить прямоугольник окна цветом ARGB. Прямоугольник уже отсечён C#.
    fn window_fill(&mut self, window: u32, area: WindowRect, argb: u32) {
        let _ = (window, area, argb);
    }

    /// Написать строку системным шрифтом: `(x, y)` — левый верхний угол
    /// строки, рисовать можно только внутри `clip`.
    fn window_text(&mut self, window: u32, x: i32, y: i32, text: &str, argb: u32, clip: WindowRect) {
        let _ = (window, x, y, text, argb, clip);
    }

    /// Ширина строки системным шрифтом, точки.
    fn text_width(&mut self, text: &str) -> u32 {
        text.chars().count() as u32 * 8
    }

    /// Высота строки системного шрифта, точки.
    fn text_height(&mut self) -> u32 {
        16
    }

    /// Показать нарисованное.
    fn window_present(&mut self, window: u32) {
        let _ = window;
    }

    /// Следующее событие окна, не дожидаясь его.
    fn window_event(&mut self, window: u32) -> Option<WindowEvent> {
        let _ = window;
        None
    }

    /// Закрыть окно.
    fn window_close(&mut self, window: u32) {
        let _ = window;
    }

    /// Точки окна на запись (фаза N9): `System.Drawing` рисует в них сам.
    /// `None` — окна нет или хост не даёт его точек; рисование тогда молча
    /// ничего не делает, как в закрытое окно.
    fn window_pixels(&mut self, window: u32) -> Option<WindowPixels<'_>> {
        let _ = window;
        None
    }

    /// Глиф системного шрифта (фаза N9c): покрытие знака в том же кегле, что у
    /// [`Host::text_width`]. `None` — у хоста шрифта нет; `System.Drawing`
    /// тогда рисует на месте знака прямоугольник, чтобы текст не пропадал
    /// молча.
    fn glyph(&mut self, ch: char) -> Option<GlyphBitmap> {
        let _ = ch;
        None
    }

    /// Сменить размер содержимого окна (фаза N7d): форма выросла из кода.
    /// `false` — окно осталось прежним.
    fn window_resize(&mut self, window: u32, width: u32, height: u32) -> bool {
        let _ = (window, width, height);
        false
    }

    /// Открыть системное окно выбора файла или папки (20.11, `OpenFileDialog`,
    /// `SaveFileDialog`, `FolderBrowserDialog`): `request` — строки
    /// `ключ\tзначение` договора `/bin/filedlg`, `owner` — окно формы, над
    /// которой оно встанет модальным. Номер окна выбора или `None` — у хоста
    /// такого окна нет.
    fn file_dialog_start(&mut self, request: &str, owner: Option<u32>) -> Option<u32> {
        let _ = (request, owner);
        None
    }

    /// Чем кончилось окно выбора, не дожидаясь: `None` — ещё открыто,
    /// `Some(None)` — отмена, `Some(Some(путь))` — выбран путь.
    fn file_dialog_poll(&mut self, dialog: u32) -> Option<Option<String>> {
        let _ = dialog;
        Some(None)
    }
}

/// Глиф: покрытие `width × height` уровнями 0..=255 и где оно стоит
/// относительно пера — `left` вправо, `top` вниз от верхней линии строки.
pub struct GlyphBitmap {
    pub advance: u32,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub coverage: Vec<u8>,
}

/// Точки окна: строками сверху вниз, `width × height`.
pub struct WindowPixels<'a> {
    pub pixels: &'a mut [u32],
    pub width: u32,
    pub height: u32,
    /// Красный в младшем байте слова (`mini_ui::PIXEL_RGB`); иначе в третьем.
    pub red_low: bool,
}

/// Прямоугольник в точках окна.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Событие окна программы (фаза N6a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEvent {
    /// Клавиша: символ, маска модификаторов (1 Shift, 2 Ctrl, 4 Alt) и
    /// латинская буква клавиши или ноль — фаза N7h, см. `user_abi::WinEvent`.
    Key { symbol: u32, mods: u32, latin: u32 },
    /// Щелчок в точке содержимого; `buttons` — 1 левая, 2 правая.
    Pointer { x: i32, y: i32, buttons: u32 },
    /// Указатель сдвинулся над содержимым (фаза N7h).
    Move { x: i32, y: i32, buttons: u32 },
    /// Указатель ушёл с содержимого.
    Leave,
    /// Окно просят закрыть.
    Close,
}

/// Почему файловая операция не удалась. Какое исключение из этого выйдет,
/// решает `System.IO` на C#.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoError {
    NotFound,
    Exists,
    NotEmpty,
    Denied,
    NoSpace,
    /// Каталог там, где ждали файл, или наоборот.
    WrongKind,
    /// Файлов у этого хоста нет вовсе.
    Unsupported,
    Other,
}

impl IoError {
    /// Код для `System.IO.FileSystem` (см. `tools/dotnet/corelib/IO.cs`).
    pub(crate) const fn code(self) -> i32 {
        match self {
            Self::NotFound => 1,
            Self::Exists => 2,
            Self::NotEmpty => 3,
            Self::Denied => 4,
            Self::NoSpace => 5,
            Self::WrongKind => 6,
            Self::Unsupported => 7,
            Self::Other => 8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    File,
    Directory,
}

/// Почему программа не выполнилась до конца.
#[derive(Debug)]
pub enum VmError {
    /// Сборка повреждена или не разбирается.
    Meta(clr_meta::Error),
    /// У сборки нет точки входа — это библиотека, а не программа.
    NoEntryPoint,
    /// Программа просит то, чего среда пока не умеет.
    Unsupported { what: String },
    /// Член базовой библиотеки, которого ещё нет.
    MissingMember { name: String },
    /// Тип, которого нет ни в программе, ни в базовой библиотеке.
    MissingType { name: String },
    /// IL, которого не пропустил бы верификатор: стек пуст, типы не сходятся.
    Invalid { what: &'static str, at: String },
    /// Исключение, которое бросает сама среда (`System.NullReferenceException`
    /// и подобные). Цикл исполнения превращает его в объект и бросает в
    /// программу; наружу оно выходит, только если бросить некуда.
    Exception { name: &'static str, at: String },
    /// Исключение, которое программа не поймала.
    Unhandled { name: String, message: String, at: String },
    /// Кончилась память.
    OutOfMemory,
    /// Вызовы вложены глубже, чем разрешено.
    StackOverflow,
    /// Программа вызвала `Environment.Exit`. Летит мимо `finally` до
    /// [`Vm::run_main`], и тот возвращает код как обычный итог.
    Exit { code: i32 },
}

impl fmt::Display for VmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Meta(error) => write!(f, "malformed assembly: {error:?}"),
            Self::NoEntryPoint => write!(f, "the assembly has no entry point"),
            Self::Unsupported { what } => write!(f, "not supported yet: {what}"),
            Self::MissingMember { name } => {
                write!(f, "missing member {name} (not in the base library yet)")
            }
            Self::MissingType { name } => write!(f, "missing type {name} (not in the base library yet)"),
            Self::Invalid { what, at } => write!(f, "invalid IL: {what} in {at}"),
            Self::Exception { name, at } => write!(f, "unhandled exception {name} in {at}"),
            Self::Unhandled { name, message, at } => write!(f, "unhandled exception {name}: {message} in {at}"),
            Self::OutOfMemory => write!(f, "out of memory"),
            Self::Exit { code } => write!(f, "the program called Environment.Exit({code})"),
            Self::StackOverflow => {
                write!(f, "stack overflow: more than {} nested calls", vm::MAX_FRAMES)
            }
        }
    }
}

impl From<clr_meta::Error> for VmError {
    fn from(error: clr_meta::Error) -> Self {
        Self::Meta(error)
    }
}
