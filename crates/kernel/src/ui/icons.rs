//! Значки рабочего стола: системные и то, что лежит в `~/Desktop`.
//!
//! # Почему значки — не окна и не поверхность
//!
//! Окно держит собственную поверхность в памяти, потому что его содержимое
//! меняется само по себе: терминал печатает, список файлов листается. Значок не
//! меняется вовсе — он рисуется поверх фона теми же примитивами, что и фон, и
//! стоит ровно столько же. Отдельная поверхность на каждый значок означала бы
//! мегабайты памяти под картинку, которую можно нарисовать плиткой и подписью.
//!
//! # Почему подсветка смешивается, а не сводится
//!
//! Значок лежит **прямо на обоях**, и полоса кадра, в которую он рисует, обои
//! уже содержит. Значит цвет под каждой точкой известен по-настоящему, и
//! полупрозрачные токены (`hover1`, `hover2`) можно смешать честно, а не
//! свести заранее к непрозрачному поверх усреднённых обоев. Сведение здесь
//! выдало бы себя сразу: прямоугольник подсветки оказался бы чуть светлее или
//! темнее фона по краям градиента.
//!
//! # Почему открытие по двойному щелчку
//!
//! Потому что одиночный нужен, чтобы значок выбрать, а выбранный значок —
//! единственный способ показать человеку, что система вообще заметила его
//! щелчок. Так это устроено везде, где человек уже видел рабочий стол, и
//! придумывать здесь своё — значит заставлять переучиваться ради ничего.
//!
//! # Почему содержимое каталога перечитывается целиком, а не следится
//!
//! Каталог стола меняют четыре разные дороги: меню стола, файловый менеджер,
//! оболочка и любая программа третьего кольца. Следить за ними всеми означало
//! бы завести в файловой системе оповещение об изменениях — устройство размером
//! с сам рабочий стол ради каталога, в котором десяток записей. Список
//! перечитывается там, где стол и так знает, что что-то произошло, и по пункту
//! «Обновить» — как в любом обозревателе файлов.
//!
//! С 20.11 оповещение есть ([`crate::fs::notify`]): каталог стола
//! перечитывается и тогда, когда его поменял кто угодно другой — см.
//! [`desktop_folder_changed`].

use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use mini_ui::draw;
use mini_ui::glyphicon::Icon;
use mini_ui::typeface::Role;
use mini_ui::{Rect, Surface};

use mini_ui::paint::{self, Ctx, Tone};
use mini_ui::theme;
use super::window::App;
use crate::vfs::NodeKind;

/// Поле внутри ячейки: слева, справа и сверху.
///
/// Остальная сетка живёт в [`theme`] и только там: по тем же числам стенд
/// наводит указатель на значок, и второй набор констант здесь означал бы, что
/// проверка целится не туда, куда нарисовано.
const CELL_PAD: u32 = 10;

/// Size of the desktop icons (29.11, Roman: Ctrl+wheel over the desktop, as
/// in Windows): 0 — small, 1 — medium (the theme's grid, the default the
/// bench aims by), 2 — large. Kept as `icon_size` in the desktop settings.
static ICON_SIZE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(1);

/// Names of the sizes for the log and the settings.
pub const ICON_SIZE_TAGS: [&str; 3] = ["small", "medium", "large"];

/// The icon size now (0..=2).
#[must_use]
pub fn icon_size() -> u8 {
    ICON_SIZE.load(core::sync::atomic::Ordering::Relaxed)
}

/// Set the icon size (clamped to 0..=2); the grid follows at the next
/// `set_area`. `true` — it changed.
pub fn set_icon_size(size: u8) -> bool {
    ICON_SIZE.swap(size.min(2), core::sync::atomic::Ordering::Relaxed) != size.min(2)
}

/// «Вид › Выровнять значки по сетке» (22.12, Роман: «вдруг в куче я хочу
/// их использовать»): выключено — значок лежит там, куда его бросили, с
/// точностью до точки (в точках макета от угла сетки, `@x,y=ключ` в
/// `icon_places`), может перекрывать соседей. Kept as `icon_grid`.
static ALIGN_GRID: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);
/// «Вид › Упорядочить значки автоматически» (22.12): значки идут подряд с
/// первой ячейки, перенос только меняет их порядок. Включает и сетку, как в
/// Windows. Kept as `icon_auto`.
static AUTO_ARRANGE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// «Вид › Отображать значки рабочего стола» (22.12). Kept as `icons_shown`.
static SHOW_ICONS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

/// Значки стоят по сетке.
#[must_use]
pub fn align_grid() -> bool {
    ALIGN_GRID.load(core::sync::atomic::Ordering::Relaxed) || auto_arrange()
}

/// Значки упорядочиваются сами.
#[must_use]
pub fn auto_arrange() -> bool {
    AUTO_ARRANGE.load(core::sync::atomic::Ordering::Relaxed)
}

/// Значки стола видны.
#[must_use]
pub fn icons_shown() -> bool {
    SHOW_ICONS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Флажки «Вида» из настроек при загрузке (без пересчёта мест: стол ещё не
/// собран). `None` — ключа нет.
pub fn adopt_view(grid: Option<bool>, auto: Option<bool>, shown: Option<bool>) {
    use core::sync::atomic::Ordering;
    if let Some(on) = grid {
        ALIGN_GRID.store(on, Ordering::Relaxed);
    }
    if let Some(on) = auto {
        AUTO_ARRANGE.store(on, Ordering::Relaxed);
    }
    if let Some(on) = shown {
        SHOW_ICONS.store(on, Ordering::Relaxed);
    }
}

/// «Сортировка ›» стола (22.12): по имени, размеру, типу, дате изменения.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortBy {
    Name,
    Size,
    Type,
    Date,
}

impl SortBy {
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            SortBy::Name => "name",
            SortBy::Size => "size",
            SortBy::Type => "type",
            SortBy::Date => "date",
        }
    }
}

/// Cell width of the grid at the icon size (layout points).
fn cell_w() -> u32 {
    [86, theme::ICON_CELL_W, 140][usize::from(icon_size())]
}

/// Cell height of the grid at the icon size (layout points).
fn cell_h() -> u32 {
    [84, theme::ICON_CELL_H, 136][usize::from(icon_size())]
}

/// Icon side at the icon size (layout points).
fn tile() -> u32 {
    [32, theme::ICON_TILE, 76][usize::from(icon_size())]
}

/// Сколько записей каталога стола показывается.
///
/// Предел не косметический: имена приходят с носителя, и каталог с тысячей
/// файлов означал бы тысячу строк в куче и сетку значков поверх всего экрана.
/// Лишнее не пропадает — оно видно в файловом менеджере, который открывает
/// значок «Файлы».
const MAX_ENTRIES: usize = 48;

/// Что лежит на столе от системы и в каком порядке — сверху вниз.
///
/// Порядок не алфавитный и не случайный: сначала то, чем человек пользуется,
/// открыв систему впервые («здесь мои файлы»), затем инструменты. Список
/// короткий намеренно — стол, засыпанный значками, ничем не лучше пустого.
/// «Параметров» здесь нет с 21.11 (Роман): они в «Пуске» и в меню стола.
const SYSTEM: [App; 2] = [App::Terminal, App::About];

/// Файловый менеджер — первым значком на столе, как и был.
///
/// Отдельно от [`SYSTEM`], потому что с фазы 47c это **программа**, а не окно
/// ядра: значок её запускает. Порядок при этом не изменился — «здесь мои
/// файлы» остаётся первым, что человек видит, открыв систему.
const FILES_COMMAND: &str = "/bin/files";
const FILES_LABEL: &str = "Файлы";
/// Значок стола (22.11, Роман): «Мой компьютер», как у Windows 98, — «Файлы»
/// сразу на странице «Этот компьютер» (диски и папки дома).
const COMPUTER_COMMAND: &str = "/bin/files computer:";
const COMPUTER_LABEL: &str = "Мой компьютер";

/// Что за значок стоит в ячейке.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Системный значок: открывает окно ядра.
    App(App),
    /// Окно ядра со своим значком — когда одно окно открывается с разных
    /// плиток: «Пакеты» на телефоне открывают «Параметры», но нарисованы
    /// коробкой, как в макете.
    Shortcut(App, Icon),
    /// Значок, за которым программы на этой машине пока нет: нажатие говорит
    /// об этом словами (`what` — то же имя, что у кнопок дока).
    Missing(&'static str, Icon),
    /// Значок, запускающий программу третьего кольца.
    ///
    /// Команду держит поле `path` записи — то же, в котором у файла лежит его
    /// путь. Два поля под одно «что открыть» разошлись бы при первой правке.
    Program(Icon),
    /// Корзина (`ui::trash`); `true` — в ней что-то лежит.
    Trash(bool),
    /// Каталог в каталоге стола.
    Folder,
    /// Файл там же.
    File,
}

/// Один значок: картинка, подпись и то, что за ней стоит.
pub struct Item {
    pub kind: Kind,
    pub label: String,
    /// Полный путь — только у того, что лежит в каталоге стола.
    ///
    /// У системного значка пути нет вовсе, и это не пропуск: «Параметры» — не
    /// файл, переименовать и удалить его нечем. По отсутствию пути меню и
    /// решает, что предлагать человеку.
    pub path: Option<String>,
    /// Ярлык программы из пакета: её собственный значок (картинка или
    /// значок набора) и стрелка ярлыка в углу, как в Windows. `None` — значок
    /// системы, папка или файл.
    pub shortcut: Option<super::appicon::Art>,
}

/// Правка подписи значка на месте.
pub struct Edit {
    /// Номер значка в [`Icons::items`].
    pub index: usize,
    /// Что набрано.
    pub text: String,
    /// Каретка — номер символа (24.11: правят и в середине имени).
    pub caret: usize,
    /// Другой конец выделения; `None` — выделения нет. Сначала выделено
    /// имя без расширения (как F2 в Проводнике): первая же буква заменяет
    /// его, расширение остаётся.
    pub anchor: Option<usize>,
    /// Скрытое расширение известного типа (24.11, «Параметры папок»): в поле
    /// его нет, к имени оно допишется.
    pub suffix: String,
}

impl Edit {
    /// Выделенное: от и до (символы).
    fn range(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        (anchor != self.caret).then(|| (anchor.min(self.caret), anchor.max(self.caret)))
    }

    fn byte(&self, at: usize) -> usize {
        self.text.char_indices().nth(at).map_or(self.text.len(), |(index, _)| index)
    }

    /// Стереть выделенное; `true` — было что.
    fn take_selection(&mut self) -> bool {
        let range = self.range();
        self.anchor = None;
        let Some((from, to)) = range else { return false };
        let (a, b) = (self.byte(from), self.byte(to));
        self.text.replace_range(a..b, "");
        self.caret = from;
        true
    }
}

/// Чем кончилась клавиша в поле имени.
pub enum EditReply {
    /// Клавиша не для поля.
    Ignored,
    /// Набрано или стёрто — перерисовать.
    Changed,
    /// Enter: принять имя (может совпадать с прежним).
    Commit(String),
    /// Esc: оставить как было.
    Cancel,
}

/// A drag ghost (27.11, hw-log20): the picture of what is dragged, drawn
/// half-transparent under the pointer over all layers. Points of the `key`
/// colour are not drawn (the picture is painted on that colour, the average
/// wallpaper, as the icon grid is).
pub struct Ghost {
    pub face: Surface,
    pub key: u32,
    /// The point of the picture under the pointer.
    pub hot: (i32, i32),
    /// A part drawn opaque (the counter: half-transparent it was unreadable
    /// on the dark wallpaper), in the picture's coordinates.
    pub solid: Rect,
}

impl Ghost {
    /// Where the picture stands with the pointer at `x, y`.
    #[must_use]
    pub fn rect_at(&self, x: i32, y: i32) -> Rect {
        Rect::new(x - self.hot.0, y - self.hot.1, self.face.width(), self.face.height())
    }

    /// Blend the picture into the band of the frame at `at` (screen), `alpha`
    /// of 255.
    pub fn blit(&self, back: &mut Surface, band: Rect, dy: i32, at: Rect, alpha: u8) {
        let visible = at.intersect(&band);
        if visible.is_empty() {
            return;
        }
        let from_x = (visible.x - at.x) as usize;
        let width = visible.w as usize;
        let screen_x = visible.x.max(0) as usize;
        for row in 0..visible.h {
            let src_y = (visible.y - at.y) as u32 + row;
            let dst_y = (visible.y + dy) as u32 + row;
            let (Some(source), Some(target)) = (
                self.face.row(src_y).get(from_x..from_x + width),
                back.row_mut(dst_y).get_mut(screen_x..screen_x + width),
            ) else {
                continue;
            };
            for (column, (dst, src)) in target.iter_mut().zip(source).enumerate() {
                if *src == self.key {
                    continue;
                }
                let a = if self.solid.contains((from_x + column) as i32, src_y as i32) { 255 } else { u32::from(alpha) };
                let mut out = *dst & 0xFF00_0000;
                for shift in [0u32, 8, 16] {
                    let s = (*src >> shift) & 0xFF;
                    let d = (*dst >> shift) & 0xFF;
                    out |= ((s * a + d * (255 - a)) / 255) << shift;
                }
                *dst = out;
            }
        }
    }
}

/// Значки стола: их места и то, какой из них выбран.
pub struct Icons {
    /// Масштаб — тот же, что у всего стола.
    scale: mini_ui::Scale,
    /// Системные значки и содержимое каталога стола, в порядке показа.
    items: Vec<Item>,
    /// Выбранный значок — номер в [`Icons::items`]: тот, по которому щёлкнули
    /// последним (к нему относится меню и «Открыть»).
    selected: Option<usize>,
    /// Выделенные значки, по одному признаку на значок (01.11): рамкой,
    /// Ctrl+щелчком, а переносятся они вместе.
    marked: Vec<bool>,
    /// Место каждого значка в сетке (номер ячейки по столбцам). Значки не
    /// обязаны идти подряд: человек ставит их, куда перетащил, как в Windows.
    slots: Vec<usize>,
    /// Рамка выделения, пока её тянут.
    band: Option<Rect>,
    /// Насколько сдвинуты выделенные значки, пока их несут: они рисуются
    /// поверх готовой картинки сетки, а в ней их нет.
    lift: Option<(i32, i32)>,
    /// Подпись, которую правят на месте (02.11: «Создать → Папку» и F2, как в
    /// Windows): поле вместо подписи, имя выделено целиком.
    edit: Option<Edit>,
    /// Сколько значков помещается в столбец.
    ///
    /// Считается от рабочей области, а не задано числом: на 800×600 в столбец
    /// входит меньше ячеек, чем на 1080p, и сетка, посчитанная под один экран,
    /// на другом уехала бы под панель задач.
    rows: u32,
    /// Готовая картинка сетки: рисуется при изменении, в кадр копируется.
    ///
    /// # Зачем она появилась
    ///
    /// Измерено на телефоне: значки стоили 48 мс на кадр при перетаскивании
    /// окна. Причина не в сложности плитки, а в числе повторов — кадр режется
    /// на полосы, и `draw` вызывался для каждой, пересчитывая заново скруглённую
    /// заливку, градиент, обводку, штриховой значок и две строки подписи. При
    /// восьми полосах это тридцать две отрисовки плитки на один кадр.
    ///
    /// Панель и меню так не делают с самого начала: у них своя поверхность, а в
    /// кадр они копируются. Здесь то же самое.
    ///
    /// `None` — поверхность ещё не собрана или не хватило памяти; тогда значки
    /// рисуются прямо в полосу, как раньше. Это не запасной путь на всякий
    /// случай: сетка бывает шире экрана, и на машине без памяти под неё стол
    /// обязан работать по-прежнему.
    face: Option<Surface>,
    /// Что нарисовано на [`Icons::face`]: сама она об этом не знает.
    face_at: Rect,
    /// Ширина экрана и верх сетки — на телефоне (см. [`Icons::set_span`]).
    width: u32,
    top: u32,
    /// Левый верхний угол основного монитора на столе: сетка значков стоит на
    /// нём (мониторов несколько — стол начинается не с основного). На одном
    /// мониторе — (0, 0).
    origin: (i32, i32),
    /// Имена записей реестра пакетов при последнем перечитывании: сменились —
    /// значки пакетов пора перечитать (см. [`Icons::packages_changed`]).
    packages: String,
    /// Icons took cells they were dropped on (27.11): the places are to be
    /// saved (see [`Icons::take_places`]).
    places_changed: bool,
    /// Свободные места значков (22.12, сетка выключена): левый верхний угол
    /// ячейки в точках макета от [`Icons::origin`]. `None` — значок стоит в
    /// своей ячейке [`Icons::slots`]. При включённой сетке все `None`.
    free: Vec<Option<(i32, i32)>>,
    /// Видимые области мониторов (рабочие, без панелей) в координатах стола:
    /// свободный значок не уходит за них — после смены разрешения или
    /// монитора он поджимается к краю ближайшего (22.12).
    screens: Vec<Rect>,
}

/// Запомненное место значка в `icon_places`: ячейка (`5=ключ`) или точка
/// (`@x,y=ключ`, 22.12, сетка выключена).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Saved {
    Slot(usize),
    At(i32, i32),
}

fn parse_saved(text: &str) -> Option<Saved> {
    if let Some(point) = text.strip_prefix('@') {
        let (x, y) = point.split_once(',')?;
        let (x, y) = (x.trim().parse::<i32>().ok()?, y.trim().parse::<i32>().ok()?);
        // Испорченная запись не уводит значок за тридевять земель.
        return (x.abs() < 100_000 && y.abs() < 100_000).then_some(Saved::At(x, y));
    }
    text.parse::<usize>().ok().filter(|slot| *slot < MAX_SLOT).map(Saved::Slot)
}

/// Места значков, запомненные в `desktop.cfg` (`место=ключ` через `|`).
static PLACES: crate::sync::SpinLock<String> = crate::sync::SpinLock::new(String::new());

/// Дальше этой ячейки значок не ставится: запись в файле настроек могла
/// испортиться, а сетка в тысячи столбцов — это картинка шире любой памяти.
const MAX_SLOT: usize = 4096;

/// Места значков — из настроек при загрузке.
pub fn set_places(list: &str) {
    *PLACES.lock() = String::from(list);
}

/// Files dropped on the desktop (27.11, hw-log20): the paths they will have
/// in the desktop folder and the cell they were dropped on. The copy (or the
/// move) is done by the program that dragged them and may take a while; the
/// icon takes its cell when it appears (see [`Icons::place_items`]).
static EXPECTED: crate::sync::SpinLock<Vec<(String, usize)>> = crate::sync::SpinLock::new(Vec::new());

/// Renames inside the desktop folder seen by [`desktop_folder_changed`]:
/// old and new path. [`Icons::reload`] moves their places.
static MOVED: crate::sync::SpinLock<Vec<(String, String)>> = crate::sync::SpinLock::new(Vec::new());

/// Re-read the desktop at the next tick even if the folder did not change
/// (a move inside the desktop folder only moves icons).
static RELOAD_SOON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The icons of `paths` go to the cells from `slot` on, in this order.
pub fn expect_at(paths: &[String], slot: usize) {
    let mut expected = EXPECTED.lock();
    expected.retain(|(path, _)| !paths.contains(path));
    for path in paths {
        expected.push((path.clone(), slot.min(MAX_SLOT - 1)));
    }
    // A mistaken drop must not keep a list forever.
    let extra = expected.len().saturating_sub(64);
    expected.drain(..extra);
    drop(expected);
    RELOAD_SOON.store(true, core::sync::atomic::Ordering::Relaxed);
}

/// По чему значок узнаётся в файле мест: путь (файл стола, команда ярлыка),
/// у системного — подпись.
fn key_of(item: &Item) -> &str {
    // System icons by their default name (24.11): a renamed one keeps its
    // place.
    match item.kind {
        Kind::Trash(_) => super::trash::LABEL,
        Kind::App(app) if item.path.is_none() => app.caption(),
        _ => item.path.as_deref().unwrap_or(&item.label),
    }
}

/// Подписи ярлыков, убранных со стола «Удалить ярлык», через `|`.
static HIDDEN: crate::sync::SpinLock<String> = crate::sync::SpinLock::new(String::new());

/// Список убранных ярлыков — из настроек при загрузке.
pub fn set_hidden(list: &str) {
    *HIDDEN.lock() = String::from(list);
}

/// Убрать ярлык с подписью `label` со стола; вернуть новый список.
pub fn hide(label: &str) -> String {
    let mut hidden = HIDDEN.lock();
    if !hidden.split('|').any(|item| item == label) {
        if !hidden.is_empty() {
            hidden.push('|');
        }
        hidden.push_str(label);
    }
    hidden.clone()
}

fn is_hidden(label: &str) -> bool {
    HIDDEN.lock().split('|').any(|item| !item.is_empty() && item == label)
}

/// «Параметры папок» (24.11, хранилище настроек, `explorer/…`), которые
/// касаются стола: показывать ли скрытые файлы и расширения известных типов.
static SHOW_HIDDEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static HIDE_EXT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Счётчик хранилища, при котором они прочитаны.
static OPTIONS_SEQ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Перечитать «Параметры папок». `true` — сменились.
fn refresh_folder_options() -> bool {
    use core::sync::atomic::Ordering;
    let seq = crate::config::registry::seq();
    if OPTIONS_SEQ.swap(seq, Ordering::Relaxed) == seq {
        return false;
    }
    let options = sysconf::store::FolderOptions::read(crate::config::registry::get);
    let hidden = SHOW_HIDDEN.swap(options.show_hidden, Ordering::Relaxed) != options.show_hidden;
    let ext = HIDE_EXT.swap(options.hide_known_ext, Ordering::Relaxed) != options.hide_known_ext;
    hidden || ext
}

fn hide_known_ext() -> bool {
    HIDE_EXT.load(core::sync::atomic::Ordering::Relaxed)
}

/// Наблюдение за каталогом стола (20.11, [`crate::fs::notify`]): каталог и
/// очередь событий; `true` — событие пришло, а перечитать ещё не удалось.
static DESK_WATCH: crate::sync::SpinLock<Option<(String, Arc<crate::fs::notify::Queue>, bool)>> = crate::sync::SpinLock::new(None);

/// The desktop watch was set again after its folder appeared (23.12).
static WATCH_RESET: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Сменилось ли что-то в каталоге стола с прошлого раза (Роман, 20.11: файл,
/// сохранённый на Рабочий стол Блокнотом, появлялся только после «Обновить»).
/// Спрашивает [`crate::ui::tick`] раз в полсекунды — заодно и пауза, за
/// которую пачка событий (запись кусками, копирование папки) сливается в одно
/// перечитывание. `can` — можно ли перечитать сейчас (не идёт правка
/// подписи): нельзя — перемена ждёт следующего раза.
pub fn desktop_folder_changed(can: bool) -> bool {
    let dir = super::context::desktop_dir();
    let mut watch = DESK_WATCH.lock();
    // Вошёл другой человек — другой каталог.
    if watch.as_ref().is_none_or(|(known, ..)| *known != dir) {
        let Some(queue) = crate::fs::notify::Queue::new() else {
            return false;
        };
        let mask = crate::fs::notify::CREATE | crate::fs::notify::DELETE | crate::fs::notify::MOVED_FROM | crate::fs::notify::MOVED_TO | crate::fs::notify::CLOSE_WRITE;
        let _ = queue.add(&dir, mask);
        // Сам стол и его родитель: каталог стола создают и удаляют целиком.
        let _ = queue.add(&super::context::home_dir(), crate::fs::notify::CREATE | crate::fs::notify::DELETE | crate::fs::notify::MOVED_TO);
        // After a re-set (the folder was just created) the next look reloads
        // once: what was made while there was no watch is not lost.
        *watch = Some((dir, queue, WATCH_RESET.swap(false, core::sync::atomic::Ordering::Relaxed)));
        return false;
    }
    let Some((dir, queue, pending)) = watch.as_mut() else {
        return false;
    };
    let events = queue.drain();
    // «Параметры папок» сменили (24.11): стол перечитывается тем же путём.
    if refresh_folder_options() {
        *pending = true;
    }
    // Files dropped on the desktop wait for their cells (27.11).
    if RELOAD_SOON.swap(false, core::sync::atomic::Ordering::Relaxed) {
        *pending = true;
    }
    // A name changed inside the desktop folder by anyone («Файлы», the
    // shell; 27.11): the icon keeps its cell under the new name.
    for from in events.iter().filter(|event| event.wd == 1 && event.cookie != 0 && event.mask & crate::fs::notify::MOVED_FROM != 0) {
        if let Some(to) = events.iter().find(|event| event.wd == 1 && event.cookie == from.cookie && event.mask & crate::fs::notify::MOVED_TO != 0) {
            let base = dir.trim_end_matches('/');
            MOVED.lock().push((alloc::format!("{base}/{}", from.name), alloc::format!("{base}/{}", to.name)));
        }
    }
    let leaf = dir.rsplit('/').next().unwrap_or("");
    // Каталог стола наблюдается первым (номер 1); у родителя — только
    // события о самом каталоге стола.
    if events.iter().any(|event| event.wd == 1 || event.name == leaf || event.mask & crate::fs::notify::OVERFLOW != 0) {
        *pending = true;
    }
    // 23.12: the desktop folder itself was created just now (the shell, a
    // test): the watch on it could not be set before - set both again, the
    // folder first, or the files made in it are never seen.
    let created = events.iter().any(|event| event.name == leaf && event.mask & crate::fs::notify::CREATE != 0);
    let reload = *pending && can;
    if reload {
        *pending = false;
    }
    if created {
        *watch = None;
        WATCH_RESET.store(true, core::sync::atomic::Ordering::Relaxed);
    }
    reload
}

/// Имена и длины записей реестра пакетов одной строкой — дешёвая подпись
/// «что установлено». Длина — потому что `pkg` заводит запись раньше, чем
/// дописывает её: по одному имени стол прочёл бы её пустой и больше не
/// перечитал.
fn package_signature() -> String {
    let mut out = String::new();
    if let Some(Ok(entries)) = crate::fs::list(super::panel::REGISTRY) {
        for entry in entries {
            out.push_str(&entry.name);
            out.push_str(&alloc::format!(":{}/", entry.size));
        }
    }
    // Ярлыки программ Windows в префиксах Wine (21.11): установщик положил
    // ярлык на стол префикса — значок появляется сам.
    out.push_str(&super::winapps::signature());
    out
}

/// The last [`package_signature`], computed by the `icon-watch` task
/// (24.11.2026). `ui::tick` asked for it every half second WITH the desktop
/// taken: a directory listing of the package registry and of every Wine
/// prefix's Start menu and desktop. With the file system busy - `pkg
/// install`, Wine writing its prefix while a game starts - one listing
/// waited up to 1.4 s (QEMU, the new `desktop : held` lines at
/// `ui/mod.rs` tick), and no frame was composed meanwhile: the "whole UI
/// freezes when a game starts" of hw-log17. Now the tick only compares
/// strings.
static SIGNATURE: crate::sync::SpinLock<Option<String>> = crate::sync::SpinLock::new(None);
static WATCHING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn icon_watch() {
    loop {
        let signature = package_signature();
        *SIGNATURE.lock() = Some(signature);
        crate::sched::sleep_ms(1_000);
    }
}

/// The current signature: the watcher's, or computed here when the watcher
/// has not produced one yet (first look at boot).
fn current_signature() -> String {
    if !WATCHING.swap(true, core::sync::atomic::Ordering::AcqRel)
        && crate::sched::spawn_daemon("icon-watch", icon_watch).is_err()
    {
        WATCHING.store(false, core::sync::atomic::Ordering::Release);
    }
    let cached = SIGNATURE.lock().clone();
    cached.unwrap_or_else(package_signature)
}

impl Icons {
    /// Поставили или сняли пакет с тех пор, как значки читались (фаза 71i:
    /// значок Chromium появляется после `pkg install` сам). Спрашивает
    /// [`crate::ui::tick`] раз в секунду.
    #[must_use]
    pub fn packages_changed(&self) -> bool {
        current_signature() != self.packages
    }

    /// Масштаб стола сменился (20.11). Сетку перерисует следующий
    /// [`Self::set_area`].
    pub fn set_scale(&mut self, scale: mini_ui::Scale) {
        self.scale = scale;
        self.edit = None;
    }

    #[must_use]
    pub fn new(scale: mini_ui::Scale) -> Self {
        let mut icons = Self {
            scale,
            items: Vec::new(),
            selected: None,
            marked: Vec::new(),
            slots: Vec::new(),
            band: None,
            lift: None,
            edit: None,
            rows: 1,
            face: None,
            face_at: Rect::EMPTY,
            width: 0,
            top: 0,
            origin: (0, 0),
            packages: String::new(),
            places_changed: false,
            free: Vec::new(),
            screens: Vec::new(),
        };
        icons.items = system_items();
        icons.place_items();
        icons
    }

    /// Расставить значки: каждому — его запомненное место, если оно свободно,
    /// остальным — первые свободные ячейки по порядку. Выделение сбрасывается
    /// до длины списка.
    fn place_items(&mut self) {
        let count = self.items.len();
        self.marked.resize(count, false);
        self.marked.truncate(count);
        self.slots = alloc::vec![usize::MAX; count];
        if theme::is_mobile() {
            // На телефоне сетка рядами по порядку: перетаскивания там нет.
            self.slots = (0..count).collect();
            return;
        }
        let mut taken: Vec<usize> = Vec::new();
        // Files just dropped on the desktop (27.11): their cells first, the
        // first free from the one they were dropped on.
        let mut placed_new = false;
        {
            let mut expected = EXPECTED.lock();
            for (index, item) in self.items.iter().enumerate() {
                let Some(path) = item.path.as_deref().filter(|_| matches!(item.kind, Kind::Folder | Kind::File)) else {
                    continue;
                };
                let Some(at) = expected.iter().position(|(wanted, _)| wanted == path) else {
                    continue;
                };
                let (_, mut slot) = expected.remove(at);
                while taken.contains(&slot) && slot < MAX_SLOT - 1 {
                    slot += 1;
                }
                self.slots[index] = slot;
                taken.push(slot);
                placed_new = true;
            }
        }
        let places = PLACES.lock();
        let grid = align_grid();
        // Точки свободных значков (22.12): при сетке они станут ячейками
        // ниже, когда известна вся раскладка.
        let mut points: Vec<Option<(i32, i32)>> = alloc::vec![None; count];
        for (index, item) in self.items.iter().enumerate() {
            if self.slots[index] != usize::MAX {
                continue;
            }
            let key = key_of(item);
            let saved = places.split('|').find_map(|entry| {
                let (place, name) = entry.split_once('=')?;
                (name == key).then(|| parse_saved(place)).flatten()
            });
            match saved {
                Some(Saved::Slot(slot)) if !taken.contains(&slot) => {
                    self.slots[index] = slot;
                    taken.push(slot);
                }
                Some(Saved::At(x, y)) => points[index] = Some((x, y)),
                _ => {}
            }
        }
        drop(places);
        self.places_changed |= placed_new;
        self.free = alloc::vec![None; count];
        if grid {
            // Точка — в ячейку под серединой значка (сетку включили, а места
            // остались свободными с прошлого раза).
            for index in 0..count {
                let Some((x, y)) = points[index] else { continue };
                let mut slot = self.slot_near(self.free_rect((x, y)));
                while taken.contains(&slot) && slot < MAX_SLOT - 1 {
                    slot += 1;
                }
                self.slots[index] = slot;
                taken.push(slot);
            }
        } else {
            // Без сетки: точка — как была; ячейка из файла — её угол.
            for index in 0..count {
                if let Some(point) = points[index] {
                    self.free[index] = Some(point);
                } else if self.slots[index] != usize::MAX {
                    self.free[index] = Some(self.point_of(self.place(self.slots[index])));
                }
            }
        }
        let mut next = 0;
        for index in 0..count {
            if self.slots[index] != usize::MAX || self.free[index].is_some() {
                continue;
            }
            if grid {
                while taken.contains(&next) {
                    next += 1;
                }
                self.slots[index] = next;
                taken.push(next);
            } else {
                // Новый значок без сетки — в первую ячейку, которую не
                // задевает ни один значок (не поверх чужих).
                let slot = self.first_clear_slot();
                self.slots[index] = slot;
                self.free[index] = Some(self.point_of(self.place(slot)));
                self.places_changed = true;
            }
        }
        for index in 0..count {
            if self.slots[index] == usize::MAX {
                self.slots[index] = index;
            }
        }
        if auto_arrange() {
            self.compact();
        }
    }

    /// «Упорядочить автоматически» (22.12): значки подряд с первой ячейки в
    /// порядке их ячеек.
    fn compact(&mut self) {
        let mut order: Vec<usize> = (0..self.items.len()).collect();
        order.sort_by_key(|index| self.slots[*index]);
        for (slot, index) in order.into_iter().enumerate() {
            if self.slots[index] != slot {
                self.slots[index] = slot;
                self.places_changed = true;
            }
        }
    }

    /// Первая ячейка, которую не задевает ни один значок со свободным местом
    /// (22.12).
    fn first_clear_slot(&self) -> usize {
        let placed: Vec<Rect> = (0..self.items.len()).filter(|index| self.free.get(*index).is_some_and(Option::is_some)).map(|index| self.cell(index)).collect();
        (0..MAX_SLOT).find(|slot| {
            let cell = self.place(*slot);
            placed.iter().all(|rect| rect.intersect(&cell).is_empty())
        }).unwrap_or(0)
    }

    /// Точка макета (от угла сетки) левого верхнего угла прямоугольника.
    fn point_of(&self, rect: Rect) -> (i32, i32) {
        let pct = self.scale.pct().max(1) as i32;
        let to = |v: i32| if v < 0 { -((-v * 100 + pct / 2) / pct) } else { (v * 100 + pct / 2) / pct };
        (to(rect.x - self.origin.0), to(rect.y - self.origin.1))
    }

    /// Ячейка на столе для свободной точки (до поджатия к мониторам).
    fn free_rect(&self, (x, y): (i32, i32)) -> Rect {
        let ctx = self.ctx();
        Rect::new(self.origin.0 + self.scale.pxi(x), self.origin.1 + self.scale.pxi(y), ctx.px(cell_w()), ctx.px(cell_h()))
    }

    /// Ячейка сетки под серединой прямоугольника; левее и выше сетки — с края.
    fn slot_near(&self, rect: Rect) -> usize {
        let ctx = self.ctx();
        let margin = ctx.px(theme::ICON_MARGIN) as i32;
        let step_x = ctx.px(cell_w() + theme::ICON_GAP).max(1) as i32;
        let step_y = ctx.px(cell_h() + theme::ICON_GAP).max(1) as i32;
        let (cx, cy) = (rect.x + rect.w as i32 / 2 - self.origin.0 - margin, rect.y + rect.h as i32 / 2 - self.origin.1 - margin);
        let rows = self.rows.max(1) as i32;
        let column = (cx.max(0) / step_x).max(0);
        let row = (cy.max(0) / step_y).min(rows - 1);
        usize::try_from(column * rows + row).unwrap_or(0).min(MAX_SLOT - 1)
    }

    /// Поджать прямоугольник значка в видимую часть монитора под его
    /// серединой; середина вне мониторов — к ближайшему (22.12).
    fn fit(&self, rect: Rect) -> Rect {
        let (cx, cy) = (rect.x + rect.w as i32 / 2, rect.y + rect.h as i32 / 2);
        let distance = |s: &Rect| -> i64 {
            let dx = i64::from((s.x - cx).max(0).max(cx - s.right()));
            let dy = i64::from((s.y - cy).max(0).max(cy - s.bottom()));
            dx * dx + dy * dy
        };
        let Some(screen) = self.screens.iter().filter(|s| !s.is_empty()).min_by_key(|s| distance(s)) else {
            return rect;
        };
        let x = rect.x.min(screen.right() - rect.w as i32).max(screen.x);
        let y = rect.y.min(screen.bottom() - rect.h as i32).max(screen.y);
        Rect::new(x, y, rect.w, rect.h)
    }

    /// Видимые области мониторов (22.12): основной — без панели. Зовётся до
    /// [`Self::set_area`].
    pub fn set_screens(&mut self, screens: Vec<Rect>) {
        self.screens = screens;
    }

    /// Порядок рисования (22.12): выделенные — поверх остальных, иначе
    /// значок из кучи нельзя было бы увидеть выбранным.
    fn order(&self) -> Vec<usize> {
        let count = self.items.len();
        let mut order: Vec<usize> = (0..count).filter(|at| !self.is_marked(*at)).collect();
        order.extend((0..count).filter(|at| self.is_marked(*at)));
        order
    }

    /// Включить или выключить «Выровнять значки по сетке» (22.12). Сетка
    /// включена — каждый значок встаёт в ячейку под своей серединой (занятая
    /// — следующая свободная); выключена — значки остаются, где стояли, но
    /// дальше лежат с точностью до точки. Возвращает строку мест.
    pub fn set_align(&mut self, on: bool) -> String {
        ALIGN_GRID.store(on, core::sync::atomic::Ordering::Relaxed);
        if !on {
            AUTO_ARRANGE.store(false, core::sync::atomic::Ordering::Relaxed);
        }
        self.apply_layout();
        self.places_text()
    }

    /// Включить или выключить «Упорядочить значки автоматически» (22.12);
    /// включение включает и сетку. Возвращает строку мест.
    pub fn set_auto(&mut self, on: bool) -> String {
        AUTO_ARRANGE.store(on, core::sync::atomic::Ordering::Relaxed);
        if on {
            ALIGN_GRID.store(true, core::sync::atomic::Ordering::Relaxed);
        }
        self.apply_layout();
        self.places_text()
    }

    /// Свести места к нынешнему режиму: свободные — в ячейки (по
    /// середине, по очереди рисования), ячейки — в точки, подряд при
    /// «Упорядочить».
    fn apply_layout(&mut self) {
        if theme::is_mobile() {
            return;
        }
        let count = self.items.len();
        self.free.resize(count, None);
        if align_grid() {
            let mut taken: Vec<usize> = (0..count).filter(|at| self.free[*at].is_none()).map(|at| self.slots[at]).collect();
            // Сначала значки, стоящие ближе к углу: куча раскладывается по
            // порядку, а не случайно.
            let mut loose: Vec<usize> = (0..count).filter(|at| self.free[*at].is_some()).collect();
            loose.sort_by_key(|at| {
                let rect = self.cell(*at);
                (rect.x, rect.y)
            });
            let wanted: Vec<(usize, usize)> = loose.iter().map(|at| (*at, self.slot_near(self.cell(*at)))).collect();
            for (at, mut slot) in wanted {
                while taken.contains(&slot) && slot < MAX_SLOT - 1 {
                    slot += 1;
                }
                self.slots[at] = slot;
                self.free[at] = None;
                taken.push(slot);
            }
            if auto_arrange() {
                self.compact();
            }
        } else {
            for at in 0..count {
                if self.free[at].is_none() {
                    self.free[at] = Some(self.point_of(self.place(self.slots[at])));
                }
            }
        }
        self.rebuild();
    }

    /// «Отображать значки рабочего стола» (22.12).
    pub fn set_shown(&mut self, on: bool) {
        SHOW_ICONS.store(on, core::sync::atomic::Ordering::Relaxed);
        if !on {
            self.band = None;
            self.lift = None;
            self.edit = None;
            self.selected = None;
            self.marked.iter_mut().for_each(|mark| *mark = false);
        }
        self.rebuild();
    }

    /// «Сортировка ›» (22.12): системные значки и ярлыки программ — первыми,
    /// как стояли; затем папки и файлы стола (папки впереди) по имени,
    /// размеру, типу (расширению) или дате изменения (новые первыми) — подряд
    /// с первой ячейки. Без сетки значки тоже встают в ячейки (точками).
    /// Возвращает строку мест.
    pub fn sort(&mut self, by: SortBy) -> String {
        let count = self.items.len();
        // Размер и дата — из каталога стола одним списком.
        let mut facts: Vec<(String, u64, u32)> = Vec::new();
        if matches!(by, SortBy::Size | SortBy::Date) {
            if let Some(Ok(entries)) = crate::fs::list(&super::context::desktop_dir()) {
                facts = entries.into_iter().map(|entry| (entry.name, entry.size, entry.mtime)).collect();
            }
        }
        let fact = |item: &Item| facts.iter().find(|(name, ..)| *name == item.label).map_or((0, 0), |(_, size, mtime)| (*size, *mtime));
        let mut system: Vec<usize> = (0..count).filter(|at| !matches!(self.items[*at].kind, Kind::Folder | Kind::File)).collect();
        system.sort_by_key(|at| self.slots[*at]);
        let mut entries: Vec<usize> = (0..count).filter(|at| matches!(self.items[*at].kind, Kind::Folder | Kind::File)).collect();
        let lower = |at: usize| self.items[at].label.to_lowercase();
        let ext = |at: usize| match self.items[at].label.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && matches!(self.items[at].kind, Kind::File) => ext.to_lowercase(),
            _ => String::new(),
        };
        entries.sort_by(|a, b| {
            let folders = matches!(self.items[*b].kind, Kind::Folder).cmp(&matches!(self.items[*a].kind, Kind::Folder));
            let (fa, fb) = (fact(&self.items[*a]), fact(&self.items[*b]));
            let key = match by {
                SortBy::Name => core::cmp::Ordering::Equal,
                SortBy::Size => fa.0.cmp(&fb.0),
                SortBy::Type => ext(*a).cmp(&ext(*b)),
                SortBy::Date => fb.1.cmp(&fa.1),
            };
            folders.then(key).then_with(|| lower(*a).cmp(&lower(*b)))
        });
        let grid = align_grid();
        self.free.resize(count, None);
        for (slot, at) in system.into_iter().chain(entries).enumerate() {
            self.slots[at] = slot;
            self.free[at] = (!grid).then(|| self.point_of(self.place(slot)));
        }
        self.rebuild();
        self.places_text()
    }

    /// Где стоит значок (22.12, стенд и журнал): подпись и ячейка на столе.
    #[must_use]
    pub fn spots(&self) -> Vec<(String, Rect)> {
        (0..self.items.len()).map(|at| (self.items[at].label.clone(), self.cell(at))).collect()
    }

    /// The places to save when dropped files took their cells or renamed
    /// ones kept theirs (27.11).
    pub fn take_places(&mut self) -> Option<String> {
        core::mem::take(&mut self.places_changed).then(|| self.places_text())
    }

    /// The places of all icons with the icon of `old` (a path) kept under
    /// the name `new` (27.11, hw-log20: an icon renamed on the second
    /// monitor jumped to the first free cell of the primary - places are
    /// remembered by path, and the new path had none). `None` - no such icon.
    #[must_use]
    pub fn places_renamed(&self, old: &str, new: &str) -> Option<String> {
        let at = self.index_of_path(old)?;
        Some(self.places_with(&[(at, new)]))
    }

    /// The cell of the icon with this path (for the log).
    #[must_use]
    pub fn slot_of_path(&self, path: &str) -> Option<usize> {
        self.index_of_path(path).and_then(|at| self.slots.get(at).copied())
    }

    /// The grid cell under the point `x, y` of the desktop; `None` left of or
    /// above the grid (a monitor left of the primary has no grid).
    #[must_use]
    pub fn slot_at(&self, x: i32, y: i32) -> Option<usize> {
        if theme::is_mobile() {
            return None;
        }
        let ctx = self.ctx();
        let margin = ctx.px(theme::ICON_MARGIN) as i32;
        let step_x = ctx.px(cell_w() + theme::ICON_GAP).max(1) as i32;
        let step_y = ctx.px(cell_h() + theme::ICON_GAP).max(1) as i32;
        let (fx, fy) = (x - self.origin.0 - margin, y - self.origin.1 - margin);
        if fx < 0 || fy < 0 {
            return None;
        }
        let rows = self.rows.max(1) as i32;
        let slot = (fx / step_x) * rows + (fy / step_y).min(rows - 1);
        usize::try_from(slot).ok().filter(|slot| *slot < MAX_SLOT)
    }

    /// Места значков строкой для файла настроек: `место=ключ` через `|`.
    fn places_text(&self) -> String {
        self.places_with(&[])
    }

    /// [`Self::places_text`], each icon `.0` of `renamed` under the key `.1`.
    fn places_with(&self, renamed: &[(usize, &str)]) -> String {
        let mut text = String::new();
        for (index, item) in self.items.iter().enumerate() {
            let key = renamed.iter().find(|(at, _)| *at == index).map_or_else(|| key_of(item), |(_, key)| *key);
            if key.contains('|') || key.contains('\n') {
                continue;
            }
            if !text.is_empty() {
                text.push('|');
            }
            match self.free.get(index).copied().flatten() {
                Some((x, y)) => text.push_str(&alloc::format!("@{x},{y}={key}")),
                None => text.push_str(&alloc::format!("{}={key}", self.slots[index])),
            }
        }
        text
    }

    /// Контекст отрисовки.
    ///
    /// Подложка — усреднённые обои: значок лежит на них, и всё, что у него
    /// сводится к непрозрачному (заливка плитки), обязано сводиться поверх них,
    /// а не поверх окна. Берётся среднее, а не цвет под самой ячейкой, — иначе
    /// один и тот же значок менял бы оттенок при переносе сетки.
    fn ctx(&self) -> Ctx {
        let palette = theme::palette();
        Ctx::scaled(self.scale).on(theme::wall_average(palette))
    }

    /// Перечитать цвета под текущую тему.
    ///
    /// Тело пустое, и это не заглушка: значки не держат ни одной поверхности и
    /// ни одного сведённого цвета — палитра спрашивается заново на каждой
    /// отрисовке (см. [`Icons::ctx`]). Метод существует потому, что вызывающему
    /// не положено знать, у кого из слоёв есть что перекрашивать; появись у
    /// значков кеш — перекраска окажется здесь, а стол править не придётся.
    pub fn restyle(&mut self) {
        // Кеша цветов у значков по-прежнему нет, но картинка сетки теперь есть,
        // и она нарисована прежней палитрой.
        self.rebuild();
    }

    /// Поставить сетку на основной монитор: его левый верхний угол на столе.
    /// Зовётся до [`Self::set_area`], которая и перерисует сетку.
    pub fn set_origin(&mut self, x: i32, y: i32) {
        self.origin = (x, y);
    }

    /// Задать высоту рабочей области (от верха основного монитора) — от неё
    /// считается длина столбца.
    pub fn set_area(&mut self, work_bottom: i32) {
        let ctx = self.ctx();
        let usable = (work_bottom - ctx.px(theme::ICON_MARGIN) as i32).max(0) as u32;
        let rows = (usable / ctx.px(cell_h() + theme::ICON_GAP).max(1)).max(1);
        let changed = rows != self.rows;
        self.rows = rows;
        // Столбец стал другой длины (22.12): свободные места из файла,
        // поставленные в ячейки при другом числе строк, — заново (ячейки по
        // номеру остаются теми же, что и раньше).
        if changed && !theme::is_mobile() && !self.items.is_empty() {
            self.place_items();
        }
        self.rebuild();
    }

    /// Задать ширину экрана и верх сетки — только для телефона.
    ///
    /// На столе ни то, ни другое не нужно: сетка начинается от поля и растёт
    /// вправо, сколько бы её ни было. На телефоне она начинается **под строкой
    /// состояния** и делит ширину экрана поровну, поэтому оба числа приходят
    /// снаружи — сама сетка экрана не знает.
    pub fn set_span(&mut self, width: u32, top: u32) {
        self.width = width;
        self.top = top;
        self.rebuild();
    }

    /// Перечитать каталог стола.
    ///
    /// Выделение переезжает **по пути**, а не по номеру. Номер после
    /// перечитывания означает уже другую запись — созданная папка встаёт в
    /// середину списка и сдвигает всё, что за ней, — и выделение, оставленное
    /// числом, подсвечивало бы соседа. А «удалить» относилось бы к нему же.
    pub fn reload(&mut self) {
        let keep = self
            .selected
            .and_then(|index| self.items.get(index))
            .and_then(|item| item.path.clone());
        let keep_marked: Vec<String> = self
            .items
            .iter()
            .zip(&self.marked)
            .filter(|(_, marked)| **marked)
            .map(|(item, _)| String::from(key_of(item)))
            .collect();
        // Files renamed in the desktop folder (27.11): their cells - and the
        // cells of all others, which a new name order would shuffle - are
        // kept under the new names.
        let moved = core::mem::take(&mut *MOVED.lock());
        let renamed: Vec<(usize, &str)> = moved
            .iter()
            .filter_map(|(old, new)| Some((self.index_of_path(old)?, new.as_str())))
            .collect();
        if !renamed.is_empty() && !theme::is_mobile() {
            set_places(&self.places_with(&renamed));
            self.places_changed = true;
        }

        self.items = system_items();
        self.selected = None;
        self.marked.clear();
        self.band = None;
        self.lift = None;
        self.edit = None;
        // Программы установленных пакетов, попросившие значок (`desktop=yes`
        // в манифесте, фаза 71i): после системных, до файлов стола.
        self.packages = current_signature();
        // Пакет могли поставить заново с другим значком.
        super::appicon::forget();
        for launcher in super::panel::list_packages().into_iter().filter(|launcher| launcher.desktop && !is_hidden(&launcher.caption)) {
            self.items.push(Item {
                kind: Kind::Program(super::appicon::named(&launcher.icon)),
                label: launcher.caption,
                path: Some(launcher.start),
                shortcut: Some(super::appicon::of_manifest(&launcher.icon)),
            });
        }

        // Ярлыки, которые установщик программы Windows положил на стол
        // префикса Wine (`C:\users\Public\Desktop\Notepad++.lnk`, 21.11).
        // Программу удалили — ярлыка или его цели нет, и значка тоже.
        for app in super::winapps::scan().into_iter().filter(|app| app.desktop && !app.uninstall && !is_hidden(&app.caption)) {
            let command = super::panel::proton_line(&app.args());
            let icon = if app.icon.is_empty() { String::from("windows-apps") } else { app.icon };
            self.items.push(Item {
                kind: Kind::Program(Icon::Package),
                label: app.caption,
                path: Some(command),
                shortcut: Some(super::appicon::of_manifest(&icon)),
            });
        }

        let base = super::context::desktop_dir();
        let Some(Ok(entries)) = crate::fs::list(&base) else {
            // Каталога стола может не быть вовсе — его заводят при первой
            // надобности. Это не ошибка и говорить о ней нечего: стол просто
            // показывает системные значки и значки пакетов, как до появления
            // файлов. Картинку сетки собрать заново и здесь: без этого на
            // свежей установке значки пакетов (Chromium, Rider) числились, но
            // не рисовались — выход был раньше `rebuild` (VirtualBox, 27.10).
            self.settle(keep.as_deref(), &keep_marked);
            return;
        };

        // Скрытые (имя с точки) — только если так выбрано в «Параметрах
        // папок» (24.11).
        refresh_folder_options();
        let show_hidden = SHOW_HIDDEN.load(core::sync::atomic::Ordering::Relaxed);
        let mut rows: Vec<(bool, String)> = entries
            .into_iter()
            .filter(|entry| entry.name != "." && entry.name != "..")
            .filter(|entry| show_hidden || !entry.name.starts_with('.'))
            .map(|entry| (entry.kind == NodeKind::Directory, entry.name))
            .collect();
        // Каталоги наверх, дальше по имени: порядок записей в ext2 — это
        // порядок вставки, то есть для человека случайный.
        rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

        for (directory, name) in rows.into_iter().take(MAX_ENTRIES) {
            let path = if base.ends_with('/') {
                alloc::format!("{base}{name}")
            } else {
                alloc::format!("{base}/{name}")
            };
            // Ярлык Windows (`.lnk`) на столе — значок его программы со
            // стрелкой, как в Проводнике (21.11).
            let shortcut = (!directory && name.to_ascii_lowercase().ends_with(".lnk")).then(|| {
                let icon = super::winapps::icon_of_lnk(&path);
                super::appicon::of_manifest(if icon.is_empty() { "windows-apps" } else { &icon })
            });
            // A Linux shortcut (`.desktop`, 29.11: Chromium's web apps): its picture.
            let shortcut = shortcut.or_else(|| {
                (!directory && super::xdgentry::is_entry(&name))
                    .then(|| super::xdgentry::read(&path))
                    .flatten()
                    .map(|entry| entry.icon.map_or(super::appicon::Art::glyph(Icon::Network), super::appicon::Art::Image))
            });
            self.items.push(Item {
                kind: if directory { Kind::Folder } else { Kind::File },
                label: name,
                path: Some(path),
                shortcut,
            });
        }

        self.settle(keep.as_deref(), &keep_marked);
    }

    /// Конец перечитывания: места, выделение по ключам, картинка сетки.
    fn settle(&mut self, keep: Option<&str>, keep_marked: &[String]) {
        self.place_items();
        if let Some(path) = keep {
            self.selected = self.index_of_path(path);
        }
        for index in 0..self.items.len() {
            self.marked[index] = keep_marked.iter().any(|key| key == key_of(&self.items[index]));
        }
        if let Some(index) = self.selected {
            self.marked[index] = true;
        }
        self.rebuild();
    }

    /// Номер значка с этим путём.
    #[must_use]
    pub fn index_of_path(&self, path: &str) -> Option<usize> {
        self.items
            .iter()
            .position(|item| item.path.as_deref() == Some(path))
    }

    /// Сколько всего значков и сколько из них пришло из каталога стола.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        // Считаются записи **каталога стола**, а не всё, у чего есть путь.
        // Разница появилась в 47c и тогда же осталась незамеченной: значок
        // «Файлы» стал `Kind::Program` с командой в поле `path`, и строка
        // журнала «N из ~/Desktop» начала врать на единицу. Ловил её только
        // сценарий стенда, и ловил как несовпадение числа, а не как ошибку в
        // словах — то есть выглядело это как сломанный сценарий.
        let entries = self
            .items
            .iter()
            .filter(|item| matches!(item.kind, Kind::Folder | Kind::File))
            .count();
        (self.items.len(), entries)
    }

    /// Прямоугольник ячейки значка с номером `index`.
    ///
    /// Сетка заполняется **по столбцам**: значки идут сверху вниз, дойдя до
    /// панели задач — переходят в следующий столбец. Так это устроено на всех
    /// рабочих столах, и причина у всех одна — вниз экрана меньше, чем вправо,
    /// и столбец кончается предсказуемо.
    fn cell(&self, index: usize) -> Rect {
        let ctx = self.ctx();
        if theme::is_mobile() {
            return self.cell_mobile(index, ctx);
        }
        // Без сетки (22.12) — своя точка, поджатая к видимому.
        if let Some(point) = self.free.get(index).copied().flatten() {
            return self.fit(self.free_rect(point));
        }
        self.place(self.slots.get(index).copied().unwrap_or(index))
    }

    /// Прямоугольник ячейки сетки с номером `slot` (по столбцам).
    fn place(&self, slot: usize) -> Rect {
        let ctx = self.ctx();
        let margin = ctx.px(theme::ICON_MARGIN) as i32;
        let step_x = ctx.px(cell_w() + theme::ICON_GAP);
        let step_y = ctx.px(cell_h() + theme::ICON_GAP);
        let column = slot as u32 / self.rows.max(1);
        let row = slot as u32 % self.rows.max(1);
        Rect::new(
            self.origin.0 + margin + (column * step_x) as i32,
            self.origin.1 + margin + (row * step_y) as i32,
            ctx.px(cell_w()),
            ctx.px(cell_h()),
        )
    }

    /// Ячейка значка на телефоне: сетка по строкам, четыре в ряд.
    ///
    /// По строкам, а не по столбцам, и это не вкус: у экрана в ладони вниз
    /// места вдесятеро больше, чем вправо, а палец ведёт список сверху вниз.
    /// Столбцами здесь заполнялся бы один столбец на весь экран.
    ///
    /// Ширина ячейки делится поровну между колонками, а не берётся из макета:
    /// панель бывает 720 точек шириной, а бывает 1080, и сетка, посчитанная
    /// числом, на второй оставила бы полосу пустоты справа.
    fn cell_mobile(&self, index: usize, ctx: Ctx) -> Rect {
        let inset = ctx.px(theme::M_INSET);
        let columns = theme::M_COLUMNS.max(1);
        let usable = self.width.saturating_sub(inset * 2).max(columns);
        let cell_w = usable / columns;
        let cell_h = ctx.px(theme::M_CELL_H);
        let gap = ctx.px(theme::M_CELL_GAP);
        let column = index as u32 % columns;
        let row = index as u32 / columns;
        Rect::new(
            (inset + column * cell_w) as i32,
            (self.top + row * (cell_h + gap)) as i32,
            cell_w,
            cell_h,
        )
    }

    /// Все ячейки вместе — область, которую занимает сетка значков.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        // На телефоне сетка идёт рядами во всю ширину экрана и начинается под
        // строкой состояния: её границы считаются по ячейкам, а не по
        // настольной формуле со столбцами.
        if theme::is_mobile() {
            let count = self.items.len().max(1);
            let rows = (count as u32).div_ceil(theme::M_COLUMNS.max(1));
            let ctx = self.ctx();
            let cell_h = ctx.px(theme::M_CELL_H);
            let gap = ctx.px(theme::M_CELL_GAP);
            return Rect::new(
                ctx.px(theme::M_INSET) as i32,
                self.top as i32,
                self.width.saturating_sub(ctx.px(theme::M_INSET) * 2).max(1),
                rows * cell_h + gap * rows.saturating_sub(1),
            );
        }
        if !icons_shown() {
            return Rect::EMPTY;
        }
        // Без сетки (22.12) — всё, что занимают значки.
        if self.free.iter().any(Option::is_some) {
            return (0..self.items.len()).fold(Rect::EMPTY, |area, at| area.union(&self.cell(at)));
        }
        let ctx = self.ctx();
        // По самому дальнему занятому месту, а не по числу значков: значок,
        // перенесённый в пятый столбец, тоже должен попасть в картинку сетки.
        let last = self.slots.iter().copied().max().unwrap_or(0).max(self.items.len().saturating_sub(1));
        let columns = (last as u32 + 1).div_ceil(self.rows.max(1)).max(1);
        Rect::new(
            self.origin.0 + ctx.px(theme::ICON_MARGIN) as i32,
            self.origin.1 + ctx.px(theme::ICON_MARGIN) as i32,
            columns * ctx.px(cell_w() + theme::ICON_GAP),
            self.rows * ctx.px(cell_h() + theme::ICON_GAP),
        )
    }

    /// Плитка значка этой программы — откуда её окно вырастает при открытии.
    ///
    /// Своя плитка программы важнее ярлыка: «Пакеты» тоже открывают
    /// «Параметры», но окно «Параметров» должно расти из «Настроек».
    #[must_use]
    pub fn tile_of(&self, app: App) -> Option<Rect> {
        let own = self.items.iter().position(|item| matches!(item.kind, Kind::App(a) if a == app));
        let index = own.or_else(|| {
            self.items.iter().position(|item| matches!(item.kind, Kind::Shortcut(a, _) if a == app))
        })?;
        let cell = self.cell(index);
        let ctx = self.ctx();
        let side = ctx.px(if theme::is_mobile() { theme::M_TILE } else { tile() });
        Some(Rect::new(cell.x + (cell.w as i32 - side as i32) / 2, cell.y + ctx.px(CELL_PAD) as i32, side, side))
    }

    /// Какой значок лежит под точкой экрана.
    #[must_use]
    pub fn at(&self, x: i32, y: i32) -> Option<usize> {
        if !icons_shown() {
            return None;
        }
        // Верхний из кучи (22.12): последний в порядке рисования.
        self.order().into_iter().rev().find(|index| self.cell(*index).contains(x, y))
    }

    /// Значок с этим номером.
    #[must_use]
    pub fn item(&self, index: usize) -> Option<&Item> {
        self.items.get(index)
    }

    /// Что выбрано сейчас.
    #[must_use]
    pub const fn selection(&self) -> Option<usize> {
        self.selected
    }

    /// Выбрать значок. Возвращает область, которую надо перерисовать.
    pub fn select(&mut self, index: Option<usize>) -> Rect {
        let index = index.filter(|index| *index < self.items.len());
        let only = |marked: &[bool]| marked.iter().enumerate().all(|(at, on)| *on == (Some(at) == index));
        if self.selected == index && only(&self.marked) {
            return Rect::EMPTY;
        }
        self.selected = index;
        // Перерисовать надо и то, что перестало быть выбранным: подсветка
        // снимается ровно так же, как ставится.
        let mut damage = Rect::EMPTY;
        for at in 0..self.items.len() {
            let on = Some(at) == index;
            if self.marked[at] != on {
                self.marked[at] = on;
                damage = damage.union(&self.cell(at));
            }
        }
        if let Some(at) = index {
            damage = damage.union(&self.cell(at));
        }
        self.rebuild();
        damage
    }

    /// Ctrl+щелчок: добавить значок к выделению или убрать из него.
    pub fn toggle(&mut self, index: usize) -> Rect {
        if index >= self.items.len() {
            return Rect::EMPTY;
        }
        self.marked[index] = !self.marked[index];
        self.selected = if self.marked[index] {
            Some(index)
        } else {
            self.marked.iter().position(|on| *on)
        };
        self.rebuild();
        self.cell(index)
    }

    /// Начать правку подписи значка `index`: поле с его именем, выделенным
    /// целиком. Значок становится единственным выделенным.
    pub fn start_edit(&mut self, index: usize) -> Rect {
        let Some(item) = self.items.get(index) else {
            return Rect::EMPTY;
        };
        let label = item.label.clone();
        let directory = matches!(item.kind, Kind::Folder);
        // Скрытое расширение (24.11) в поле не показывается.
        let shown = sysconf::store::shown_name(&label, directory, hide_known_ext());
        let (text, suffix) = (String::from(shown), String::from(&label[shown.len()..]));
        let stem = if suffix.is_empty() { sysconf::store::stem_chars(&text, directory) } else { text.chars().count() };
        let mut damage = self.select(Some(index));
        self.edit = Some(Edit { index, text, caret: stem, anchor: (stem > 0).then_some(0), suffix });
        self.rebuild();
        damage = damage.union(&self.cell(index));
        damage
    }

    /// Что правится: номер значка и набранное.
    #[must_use]
    pub fn editing(&self) -> Option<(usize, &str)> {
        self.edit.as_ref().map(|edit| (edit.index, edit.text.as_str()))
    }

    /// Закончить правку (имя уже принято или отменено). Возвращает, что
    /// перерисовать.
    pub fn end_edit(&mut self) -> Rect {
        let Some(edit) = self.edit.take() else {
            return Rect::EMPTY;
        };
        self.rebuild();
        self.cell(edit.index)
    }

    /// Клавиша в поле имени.
    pub fn edit_key(&mut self, code: crate::input::KeyCode, ch: Option<char>, ctrl: bool) -> EditReply {
        use crate::input::KeyCode;
        let Some(edit) = self.edit.as_mut() else {
            return EditReply::Ignored;
        };
        let reply = match code {
            KeyCode::Enter => return EditReply::Commit(alloc::format!("{}{}", edit.text.trim(), edit.suffix)),
            KeyCode::Escape => return EditReply::Cancel,
            KeyCode::Backspace => {
                if !edit.take_selection() && edit.caret > 0 {
                    let (a, b) = (edit.byte(edit.caret - 1), edit.byte(edit.caret));
                    edit.text.replace_range(a..b, "");
                    edit.caret -= 1;
                }
                EditReply::Changed
            }
            KeyCode::Delete => {
                if !edit.take_selection() && edit.caret < edit.text.chars().count() {
                    let (a, b) = (edit.byte(edit.caret), edit.byte(edit.caret + 1));
                    edit.text.replace_range(a..b, "");
                }
                EditReply::Changed
            }
            // Ctrl+U — стереть всё, Ctrl+A — выделить всё, как в оболочке и
            // в полях Windows.
            KeyCode::U if ctrl => {
                edit.text.clear();
                edit.caret = 0;
                edit.anchor = None;
                EditReply::Changed
            }
            KeyCode::A if ctrl => {
                edit.anchor = Some(0);
                edit.caret = edit.text.chars().count();
                EditReply::Changed
            }
            // Стрелки снимают выделение и двигают каретку (24.11).
            KeyCode::Left => {
                edit.caret = match edit.range() {
                    Some((from, _)) => from,
                    None => edit.caret.saturating_sub(1),
                };
                edit.anchor = None;
                EditReply::Changed
            }
            KeyCode::Right => {
                edit.caret = match edit.range() {
                    Some((_, to)) => to,
                    None => (edit.caret + 1).min(edit.text.chars().count()),
                };
                edit.anchor = None;
                EditReply::Changed
            }
            KeyCode::Home => {
                edit.caret = 0;
                edit.anchor = None;
                EditReply::Changed
            }
            KeyCode::End => {
                edit.caret = edit.text.chars().count();
                edit.anchor = None;
                EditReply::Changed
            }
            _ => match ch {
                // Косая черта — это путь, а не имя.
                Some(ch) if !ctrl && ch != '/' && !ch.is_control() => {
                    edit.take_selection();
                    if edit.text.chars().count() < 255 {
                        let at = edit.byte(edit.caret);
                        edit.text.insert(at, ch);
                        edit.caret += 1;
                    }
                    EditReply::Changed
                }
                // Прочее (Tab, F-клавиши) полю не нужно, но и мимо не идёт:
                // пока правят имя, клавиатура принадлежит полю.
                _ => EditReply::Changed,
            },
        };
        self.rebuild();
        reply
    }

    /// Ячейка правимого значка — что перерисовать после клавиши.
    #[must_use]
    pub fn edit_area(&self) -> Rect {
        self.edit.as_ref().map_or(Rect::EMPTY, |edit| self.cell(edit.index))
    }

    /// Сделать выделенный значок главным (к нему — «Открыть», «Переименовать»),
    /// не трогая остального выделения.
    pub fn focus(&mut self, index: usize) {
        if self.is_marked(index) {
            self.selected = Some(index);
        }
    }

    /// Выделен ли значок.
    #[must_use]
    pub fn is_marked(&self, index: usize) -> bool {
        self.marked.get(index).copied().unwrap_or(false)
    }

    /// Номера выделенных значков.
    #[must_use]
    pub fn marked(&self) -> Vec<usize> {
        (0..self.items.len()).filter(|at| self.marked[*at]).collect()
    }

    /// Рамка выделения: выделены ровно значки, которых она касается
    /// (`add` — к прежнему выделению, с Ctrl). `None` — рамку отпустили.
    /// Возвращает, что перерисовать.
    pub fn set_band(&mut self, band: Option<Rect>, add: &[usize]) -> Rect {
        let mut damage = self.band.unwrap_or(Rect::EMPTY);
        self.band = band;
        if let Some(band) = band {
            damage = damage.union(&band);
            let mut changed = false;
            for at in (0..self.items.len()).filter(|_| icons_shown()) {
                let on = add.contains(&at) || !self.cell(at).intersect(&band).is_empty();
                if self.marked[at] != on {
                    self.marked[at] = on;
                    changed = true;
                    damage = damage.union(&self.cell(at));
                }
            }
            if changed {
                self.selected = self.marked.iter().position(|on| *on);
                self.rebuild();
            }
        }
        damage
    }

    /// Нести выделенные значки: сдвиг от точки, где их взяли.
    ///
    /// 27.11 (Roman, hw-log20: "I see no shadow of what I drag"): the icons
    /// stay in their cells, as in Windows, and a half-transparent copy goes
    /// under the pointer over all layers (see [`Self::lift_ghost`] and the
    /// compositor's drag ghost). Before they were taken out of the grid and
    /// drawn shifted in the icon layer - under every window and opaque.
    pub fn lift(&mut self, dx: i32, dy: i32) -> Rect {
        self.lift = Some((dx, dy));
        Rect::EMPTY
    }

    /// The half-transparent copy of the carried (marked) icons: up to three
    /// stacked, a counter when more than one.
    #[must_use]
    pub fn lift_ghost(&self) -> Option<Ghost> {
        let marked = self.marked();
        let items: Vec<&Item> = marked.iter().filter_map(|at| self.items.get(*at)).collect();
        self.ghost(&items, items.len())
    }

    /// A drag ghost for `items` (the first is in front), `count` things in
    /// all. The picture is a cell with the icon and its label, up to two more
    /// tiles behind it up and to the right, and a counter on the tile when
    /// `count` is above one; the pointer holds it by the middle of the tile.
    #[must_use]
    pub fn ghost(&self, items: &[&Item], count: usize) -> Option<Ghost> {
        let front = items.first()?;
        let ctx = self.ctx();
        let p = ctx.palette;
        let shift = ctx.px(7) as i32;
        let (w, h) = (ctx.px(cell_w()), ctx.px(cell_h()));
        let under = ctx.under;
        let mut face = Surface::new(w + shift as u32 * 2, h + shift as u32 * 2, under)?;
        let cell = Rect::new(0, shift * 2, w, h);
        // Behind first, the farthest first.
        for (depth, item) in items.iter().enumerate().skip(1).take(2).rev() {
            let back = cell.translate(shift * depth as i32, -shift * depth as i32);
            let tile = self.tile_in(back);
            self.draw_tile(&mut face, tile, item);
        }
        let r = ctx.px(theme::R_CARD);
        draw::rounded(&mut face, cell, r, p.hover2.color, p.hover2.alpha);
        draw::rounded_stroke(&mut face, cell, r, p.accline.color, p.accline.alpha);
        let tile = self.tile_in(cell);
        self.draw_tile(&mut face, tile, front);
        let ink = if super::wallpaper::white_labels() { mini_ui::Color::rgb(0xFF, 0xFF, 0xFF) } else { p.ink };
        self.draw_label(&mut face, cell, tile, usize::MAX, front, ink);
        let mut solid = Rect::EMPTY;
        if count > 1 {
            let text = alloc::format!("{count}");
            let label = ctx.face(Role::Label);
            let side = ctx.px(22).max(label.width(&text) + ctx.px(12));
            let badge = Rect::new(tile.right() - side as i32 / 2, tile.y - ctx.px(6) as i32, side, ctx.px(22));
            draw::rounded(&mut face, badge, badge.h / 2, p.acc, 255);
            let x = badge.x + (badge.w as i32 - label.width(&text) as i32) / 2;
            paint::text(ctx, &mut face, Role::Label, x, paint::baseline(ctx, Role::Label, badge), &text, mini_ui::Color::rgb(0xFF, 0xFF, 0xFF));
            solid = badge;
        }
        let hot = (cell.x + w as i32 / 2, tile.y + tile.h as i32 / 2);
        Some(Ghost { face, key: under.pixel(), hot, solid })
    }

    /// The carried icons were released over a program window (27.11): they
    /// stay in their cells (the window takes the files).
    pub fn cancel_lift(&mut self) -> Rect {
        let damage = self.lifted_area();
        self.lift = None;
        damage
    }

    /// Где сейчас нарисованы несомые значки (с поправкой на сдвиг).
    fn lifted_area(&self) -> Rect {
        let Some((dx, dy)) = self.lift else {
            return Rect::EMPTY;
        };
        let mut area = Rect::EMPTY;
        for at in self.marked() {
            area = area.union(&self.cell(at).translate(dx, dy));
            area = area.union(&self.cell(at));
        }
        area
    }

    /// Положить несомые значки: каждый встаёт в ячейку под тем местом, куда
    /// его донесли; занятая чужим значком — ближайшая свободная за ней.
    /// Возвращает, что перерисовать, и строку мест для настроек, если места
    /// изменились.
    pub fn drop_lifted(&mut self) -> (Rect, Option<String>) {
        let damage = self.lifted_area();
        let Some((dx, dy)) = self.lift.take() else {
            return (damage, None);
        };
        let ctx = self.ctx();
        let step_x = ctx.px(cell_w() + theme::ICON_GAP) as i32;
        let step_y = ctx.px(cell_h() + theme::ICON_GAP) as i32;
        let rows = self.rows.max(1) as i32;
        // Сдвиг в ячейках — по ближайшей, как прилипание к сетке у Windows.
        let shift_c = (dx + dx.signum() * step_x / 2) / step_x.max(1);
        let shift_r = (dy + dy.signum() * step_y / 2) / step_y.max(1);
        let moving = self.marked();
        // Без сетки (22.12): каждый значок — ровно туда, куда донесли
        // (поджатым к видимому), поверх соседей, если так бросили.
        if !align_grid() && !theme::is_mobile() {
            if moving.is_empty() || (dx == 0 && dy == 0) {
                self.rebuild();
                return (damage, None);
            }
            self.free.resize(self.items.len(), None);
            let mut area = damage;
            for &at in &moving {
                let target = self.fit(self.cell(at).translate(dx, dy));
                self.free[at] = Some(self.point_of(target));
                area = area.union(&self.cell(at));
            }
            self.rebuild();
            return (area, Some(self.places_text()));
        }
        if moving.is_empty() || (shift_c == 0 && shift_r == 0) {
            self.rebuild();
            return (damage, None);
        }
        let mut taken: Vec<usize> = (0..self.items.len()).filter(|at| !self.marked[*at]).map(|at| self.slots[at]).collect();
        for &at in &moving {
            let slot = self.slots[at] as i32;
            let column = (slot / rows + shift_c).max(0);
            let row = (slot % rows + shift_r).clamp(0, rows - 1);
            let mut target = (column * rows + row) as usize;
            while !auto_arrange() && taken.contains(&target) && target < MAX_SLOT {
                target += 1;
            }
            self.slots[at] = target.min(MAX_SLOT - 1);
            taken.push(self.slots[at]);
        }
        // «Упорядочить автоматически» (22.12): перенос меняет только порядок.
        // Брошенный на занятую ячейку встаёт перед её хозяином.
        if auto_arrange() {
            let mut order: Vec<usize> = (0..self.items.len()).collect();
            order.sort_by_key(|at| (self.slots[*at], !self.marked[*at]));
            for (slot, at) in order.into_iter().enumerate() {
                self.slots[at] = slot;
            }
        }
        self.rebuild();
        let mut area = damage;
        for &at in &moving {
            area = area.union(&self.cell(at));
        }
        (area, Some(self.places_text()))
    }

    /// Нарисовать значки, попадающие в полосу кадра.
    ///
    /// Значок — часть стола: он ложится в буфер между фоном и окнами, и окно,
    /// наехавшее на него, перекрывает его само. Обрезать себя значку больше не
    /// нужно — этим занимается порядок слоёв. Пока слои шли прямо на экран,
    /// обрезка была обязательной: нарисованный целиком ради задетого края,
    /// значок ложился поверх закрывающего его окна.
    pub fn draw(&self, back: &mut Surface, band: Rect, dy: i32) {
        self.draw_grid(back, band, dy);
        // Несомые значки (27.11) — призраком над всеми слоями, у указателя
        // (`Compositor::set_drag_ghost`); здесь они стоят на своих местах.
        // Рамка выделения: полупрозрачная заливка и обводка цветом акцента.
        if let Some(rect) = self.band {
            let visible = rect.intersect(&band);
            if !visible.is_empty() {
                let p = self.ctx().palette;
                draw::blend_rect(back, visible.translate(0, dy), p.hover2.color, p.hover2.alpha);
                draw::rounded_stroke(back, rect.translate(0, dy), 0, p.accline.color, p.accline.alpha);
            }
        }
    }

    /// Сетка значков (без несомых) — в полосу кадра.
    fn draw_grid(&self, back: &mut Surface, band: Rect, dy: i32) {
        // Готовая картинка — одним копированием той части, что попала в полосу.
        if let Some(face) = self.face.as_ref() {
            let visible = self.face_at.intersect(&band);
            if visible.is_empty() {
                return;
            }
            // Точки цвета подложки не копируются: подложка — это средний цвет
            // обоев, а обои — переход с точками, и скопированная целиком
            // картинка ложилась на стол тёмным прямоугольником (видно на
            // телефоне, снимок стенда `mobile`). Сглаженные края плиток сведены
            // с тем же средним цветом, и отличие от настоящего фона под ними —
            // доли процента яркости, глазом не различимые.
            let key = self.ctx().under.pixel();
            let from_x = (visible.x - self.face_at.x) as usize;
            let width = visible.w as usize;
            let screen_x = visible.x.max(0) as usize;
            for row in 0..visible.h {
                let src_y = (visible.y - self.face_at.y) as u32 + row;
                let dst_y = (visible.y + dy) as u32 + row;
                let source = face.row(src_y);
                let target = back.row_mut(dst_y);
                let (Some(source), Some(target)) =
                    (source.get(from_x..from_x + width), target.get_mut(screen_x..screen_x + width))
                else {
                    continue;
                };
                for (dst, src) in target.iter_mut().zip(source) {
                    if *src != key {
                        *dst = *src;
                    }
                }
            }
            return;
        }
        if !icons_shown() {
            return;
        }
        for index in self.order() {
            let cell = self.cell(index);
            if cell.intersect(&band).is_empty() {
                continue;
            }
            let item = &self.items[index];
            self.draw_one(back, cell, dy, index, item, self.is_marked(index));
        }
    }

    /// Собрать картинку сетки заново.
    ///
    /// Зовётся во всех местах, где сетка меняется: перечитан каталог, выбран
    /// другой значок, сменилась рабочая область или тема. Забыть одно из них —
    /// значит оставить на экране прошлую картинку, поэтому список этих мест
    /// короткий и весь на виду (см. вызовы [`Icons::rebuild`]).
    pub fn rebuild(&mut self) {
        let area = self.bounds();
        self.face = None;
        self.face_at = Rect::EMPTY;
        if area.w == 0 || area.h == 0 {
            return;
        }
        // Подложка — усреднённые обои: поверх них сводится всё полупрозрачное в
        // плитке, ровно как при рисовании прямо в кадр.
        let under = self.ctx().under;
        let Some(mut face) = Surface::new(area.w, area.h, under) else {
            return;
        };
        for index in self.order() {
            let cell = self.cell(index);
            let local = cell.translate(-area.x, -area.y);
            let item = &self.items[index];
            self.draw_one(&mut face, local, 0, index, item, self.is_marked(index));
        }
        self.face = Some(face);
        self.face_at = area;
    }

    /// Нарисовать один значок в полосе кадра.
    fn draw_one(&self, back: &mut Surface, cell: Rect, dy: i32, index: usize, item: &Item, selected: bool) {
        // Всё считается в координатах экрана, а в полосу переводится одним
        // сдвигом здесь: две системы координат внутри рисующего кода — это две
        // возможности перепутать, и обе выглядят как значок, уехавший на
        // полполосы.
        let cell = cell.translate(0, dy);
        let ctx = self.ctx();
        let p = ctx.palette;

        if selected {
            // Подсветка — по всей ячейке, а не по плитке: человек целится в
            // значок вместе с подписью, и выделять надо то, во что он целился.
            let r = ctx.px(theme::R_CARD);
            draw::rounded(back, cell, r, p.hover2.color, p.hover2.alpha);
            draw::rounded_stroke(back, cell, r, p.accline.color, p.accline.alpha);
        }

        let tile = self.tile_in(cell);
        self.draw_tile(back, tile, item);

        // Подпись — до двух строк. Одна строка обрезала бы «This computer» на
        // «This comp…», а три сделали бы сетку неровной: высота ячейки задана
        // числом, и третья строка выехала бы на соседнюю ячейку.
        // На картинке FossAi подпись белая при любой теме — картинка тёмная и
        // одна на обе темы (как подписи на обоях Windows).
        let ink = if super::wallpaper::white_labels() {
            mini_ui::Color::rgb(0xFF, 0xFF, 0xFF)
        } else if selected {
            p.ink
        } else {
            p.ink2
        };
        self.draw_label(back, cell, tile, index, item, ink);
    }

    /// Where the tile stands in a cell (screen coordinates of the cell).
    fn tile_in(&self, cell: Rect) -> Rect {
        let ctx = self.ctx();
        // Плитка на телефоне крупнее: в неё целятся пальцем, а не курсором.
        // Сорок шесть точек — это девять миллиметров на мониторе и четыре с
        // половиной на панели телефона, то есть вдвое меньше подушечки пальца.
        let side = ctx.px(if theme::is_mobile() { theme::M_TILE } else { tile() });
        Rect::new(cell.x + (cell.w as i32 - side as i32) / 2, cell.y + ctx.px(CELL_PAD) as i32, side, side)
    }

    /// The picture of an icon in its tile (without the label).
    fn draw_tile(&self, back: &mut Surface, tile: Rect, item: &Item) {
        let ctx = self.ctx();
        match &item.shortcut {
            // Ярлык программы: её значок — картинка без плитки, как в Windows,
            // или значок набора на плитке — и стрелка ярлыка в углу.
            Some(art) => {
                art.draw(ctx, back, tile);
                mini_ui::image::draw_shortcut_arrow(back, tile);
            }
            // «О системе» — логотип FossAi на плитке (фаза 72a).
            None if matches!(item.kind, Kind::App(App::About)) && super::appicon::logo_tile().is_some() && super::deskicons::chosen_art(super::deskicons::Special::About).is_none() => {
                if let Some(logo) = super::appicon::logo_tile() {
                    logo.draw(back, tile);
                }
            }
            None => {
                // Значки макета (72d): у программы — свой, у папки и файла —
                // по имени и расширению; нет такого — плитка со знаком.
                // A system icon (24.11) — the picture chosen in «Параметры
                // значков рабочего стола», or its own.
                let chosen = super::deskicons::of_item(&item.kind, item.path.as_deref()).and_then(super::deskicons::art);
                // 23.12: программа Windows - свой значок из `.exe`; пока он не
                // дочитан, рисуется общий (`exeicon`).
                if chosen.is_none() && matches!(item.kind, Kind::File) {
                    if let Some(path) = item.path.as_deref().filter(|path| super::exeicon::has_own_icon(path)) {
                        if super::exeicon::draw(path, back, tile, ctx) {
                            return;
                        }
                    }
                }
                let design = match &item.kind {
                    _ if chosen.is_some() => chosen.as_deref().and_then(super::appicon::design),
                    Kind::Folder => super::appicon::file_icon(&item.label, true),
                    Kind::File => super::appicon::file_icon(&item.label, false),
                    Kind::App(app) => super::appicon::design_for(app.icon()),
                    // «Мой компьютер» — значок «Этот компьютер» из «Файлов».
                    Kind::Program(_) if item.path.as_deref() == Some(COMPUTER_COMMAND) => super::appicon::design("place-this-pc"),
                    Kind::Program(icon) => item
                        .path
                        .as_deref()
                        .and_then(super::appicon::opt_icon)
                        .or_else(|| super::appicon::design_for(*icon)),
                    Kind::Trash(full) => super::appicon::design(if *full { "place-trash-full" } else { "place-trash-empty" }),
                    _ => None,
                };
                match design {
                    Some(image) => image.draw(back, tile),
                    None => {
                        let (icon, tone, filled) = art(&item.kind);
                        paint::icon_tile(ctx, back, tile, icon, tone, filled);
                    }
                }
            }
        }
    }

    /// The label under the tile (or the name field while it is edited).
    fn draw_label(&self, back: &mut Surface, cell: Rect, tile: Rect, index: usize, item: &Item, ink: mini_ui::Color) {
        let ctx = self.ctx();
        let p = ctx.palette;
        let pad = ctx.px(CELL_PAD);
        let room = cell.w.saturating_sub(pad * 2);
        let step = u32::from(ctx.face(Role::Label).line);
        let mut y = tile.bottom() + ctx.px(theme::ICON_LABEL_GAP) as i32;
        // Подпись правят на месте: поле на всю ширину ячейки, набранное — с
        // конца, если не влезает; выделенное целиком — на заливке акцента.
        if let Some(edit) = self.edit.as_ref().filter(|edit| edit.index == index) {
            let face = ctx.face(Role::Label);
            let inset = ctx.px(2) as i32;
            let field = Rect::new(cell.x + inset, y - inset, cell.w.saturating_sub(inset as u32 * 2), step + inset as u32 * 2);
            draw::rounded(back, field, ctx.px(3), p.sunk.color, 255);
            draw::rounded_stroke(back, field, ctx.px(3), p.acc, 255);
            let room = field.w.saturating_sub(ctx.px(8));
            // Не влезает — сдвинуть так, чтобы каретка была видна.
            let chars: Vec<char> = edit.text.chars().collect();
            let width_of = |from: usize, to: usize| -> u32 { face.width(&chars[from.min(to)..to].iter().collect::<String>()) };
            let mut first = 0;
            while first < edit.caret && width_of(first, edit.caret.min(chars.len())) > room {
                first += 1;
            }
            let shown: String = chars[first.min(chars.len())..].iter().collect();
            let text_x = field.x + ctx.px(4) as i32;
            let x_of = |at: usize| text_x + width_of(first, at.max(first).min(chars.len())).min(room) as i32;
            match edit.range() {
                Some((from, to)) => {
                    let (a, b) = (x_of(from), x_of(to));
                    if b > a {
                        draw::blend_rect(back, Rect::new(a - 1, y, (b - a) as u32 + 2, step), p.acc, 200);
                    }
                    // До выделения и после — обычным цветом, выделенное —
                    // светлым по акценту.
                    let (from, to) = (from.max(first).min(chars.len()), to.max(first).min(chars.len()));
                    let part = |at: usize, until: usize| -> String { chars[at..until].iter().collect() };
                    paint::text_clipped(ctx, back, Role::Label, text_x, y, (a - text_x).max(0) as u32 + 1, &part(first.min(chars.len()), from), p.ink);
                    paint::text_clipped(ctx, back, Role::Label, a, y, (b - a).max(0) as u32 + 1, &part(from, to), p.acc_ink);
                    paint::text_clipped(ctx, back, Role::Label, b, y, (text_x + room as i32 - b).max(0) as u32, &part(to, chars.len()), p.ink);
                }
                None => {
                    paint::text_clipped(ctx, back, Role::Label, text_x, y, room, &shown, p.ink);
                }
            }
            // Каретка — и при выделенном имени: у подвижного его конца.
            let wide = ctx.px(1).max(1);
            mini_ui::caret::draw(back, Rect::new(x_of(edit.caret) + 1, y, wide, step), p.ink);
            return;
        }
        // A Linux shortcut (29.11) is shown by its `Name=`.
        let entry_name = (matches!(item.kind, Kind::File) && super::xdgentry::is_entry(&item.label)).then(|| item.path.as_deref().and_then(super::xdgentry::read)).flatten().map(|entry| entry.name);
        // У ярлыка Windows расширения `.lnk` не видно, как в Проводнике.
        let label = match item.kind {
            Kind::File if entry_name.is_some() => entry_name.as_deref().unwrap_or(&item.label),
            Kind::File if item.shortcut.is_some() => item.label.strip_suffix(".lnk").or_else(|| item.label.strip_suffix(".LNK")).unwrap_or(&item.label),
            // «Скрывать расширения для известных типов файлов» (24.11).
            Kind::File => sysconf::store::shown_name(&item.label, false, hide_known_ext()),
            _ => item.label.as_str(),
        };
        let (first, second) = wrap(ctx, label, room);
        centered(ctx, back, cell, y, room, &first, ink);
        if let Some(second) = second {
            y += step as i32;
            centered(ctx, back, cell, y, room, &second, ink);
        }
    }
}

/// Плитка значка: что на ней нарисовано и залита ли она цветом.
///
/// Картинка и оттенок берутся у самой программы: значок в заголовке окна, в
/// меню запуска и на столе обязан быть одним и тем же, а три списка соответствий
/// разошлись бы в первый же день.
///
/// Залиты только два значка из всех. Заливка — это «сюда смотреть в первую
/// очередь», и если залить всё, она перестаёт что-либо значить.
fn art(kind: &Kind) -> (Icon, Tone, bool) {
    match kind {
        Kind::App(app) => (app.icon(), app.tone(), matches!(app, App::Terminal)),
        // Плитка залита, как была у окна ядра: снаружи переезд менеджера в
        // программу не должен быть заметен ничем, включая цвет значка.
        // На телефоне залиты только «Телефон» и «Терминал», как в макете; на
        // столе «Файлы» остаются залитыми, как были у окна ядра.
        Kind::Program(icon) => (*icon, Tone::Accent, !theme::is_mobile()),
        // Телефон в макете залит акцентом: это первое, что на нём ищут.
        Kind::Shortcut(app, icon) => (*icon, app.tone(), false),
        Kind::Missing(what, icon) => (*icon, Tone::Accent, *what == "phone"),
        Kind::Folder => (Icon::Folder, Tone::Muted, false),
        Kind::File => (Icon::File, Tone::Muted, false),
        Kind::Trash(_) => (Icon::Close, Tone::Muted, false),
    }
}

/// Написать строку подписи по центру ячейки.
fn centered(
    ctx: Ctx,
    s: &mut Surface,
    cell: Rect,
    y: i32,
    room: u32,
    line: &str,
    ink: mini_ui::Color,
) {
    let width = ctx.face(Role::Label).width(line).min(room);
    let x = cell.x + (cell.w as i32 - width as i32) / 2;
    // Тень под подписью на картинке: светлые места обоев иначе съедают буквы.
    if super::wallpaper::white_labels() {
        let shift = ctx.px(1) as i32;
        mini_ui::typeface::draw_clipped(s, ctx.face(Role::Label), x + shift, y + shift, line, room, mini_ui::Color::rgb(0, 0, 0), 150);
    }
    paint::text_clipped(ctx, s, Role::Label, x, y, room, line, ink);
}

/// Разложить подпись на одну-две строки.
///
/// Перенос ищется по границе слова: «New folder 2», разорванное на «New fold» и
/// «er 2», читается как испорченное имя, а не как перенос. Слова, которое не
/// помещается целиком, это не спасает — тогда рвём где придётся, а хвост второй
/// строки обрежет многоточие.
fn wrap(ctx: Ctx, label: &str, room: u32) -> (String, Option<String>) {
    let face = ctx.face(Role::Label);
    if face.width(label) <= room {
        return (label.to_string(), None);
    }
    let fits = face.fits(label, room);
    let head: String = label.chars().take(fits).collect();
    match head.rfind(' ') {
        Some(at) if at > 0 => {
            let first: String = head[..at].to_string();
            let rest: String = label.chars().skip(first.chars().count() + 1).collect();
            (first, Some(rest))
        }
        _ => {
            let rest: String = label.chars().skip(fits).collect();
            (head, Some(rest))
        }
    }
}

/// Системные значки — те, что есть на столе всегда.
fn system_items() -> Vec<Item> {
    if theme::is_mobile() {
        return mobile_items();
    }
    // System icons (24.11, «Параметры значков рабочего стола»): each shown or
    // hidden, renamed, with its own picture — `deskicons`.
    use super::deskicons::{self, Special};
    let mut out = Vec::new();
    for special in [Special::Computer, Special::User, Special::Network] {
        if let Some(command) = special.command().filter(|_| deskicons::shown(special)) {
            let icon = match special {
                Special::Computer => Icon::Disk,
                Special::User => Icon::Folder,
                _ => Icon::Network,
            };
            out.push(Item { kind: Kind::Program(icon), label: deskicons::label(special), path: Some(command), shortcut: None });
        }
    }
    let _ = (COMPUTER_LABEL, SYSTEM);
    for (special, app) in [(Special::Terminal, App::Terminal), (Special::About, App::About), (Special::Control, App::Settings)] {
        if deskicons::shown(special) {
            out.push(Item { kind: Kind::App(app), label: deskicons::label(special), path: None, shortcut: None });
        }
    }
    // Корзина — последней из системных; её место запоминается по подписи.
    if deskicons::shown(Special::Trash) {
        out.push(Item {
            kind: Kind::Trash(!super::trash::is_empty()),
            label: deskicons::label(Special::Trash),
            path: None,
            shortcut: None,
        });
    }
    // Браузер OBSOS (21.11, Роман: «браузер мне в сборку»): ярлык на столе,
    // когда пакет стоит (на живой флешке он встаёт сам после запуска стола —
    // значки перечитываются по `packages_changed`). После корзины: места
    // прежних значков не сдвигаются.
    if matches!(crate::fs::list("/opt/obsos/bin"), Some(Ok(_))) {
        out.push(Item {
            kind: Kind::Program(Icon::Network),
            // BETA (Roman, 26.11.2026): the browser is marked everywhere a
            // user sees it (title bar - user/syscall.rs `beta_title`).
            label: String::from("Браузер (BETA)"),
            path: Some(OBSOS_COMMAND.to_string()),
            shortcut: None,
        });
    }
    out
}

/// Значки домашнего экрана телефона — восемь из макета (экран 01).
///
/// За двумя из них программы пока нет, и они всё равно стоят, как кнопки
/// телефона и камеры в доке: раскладка — решение, а нажатие честно говорит,
/// чего нет. «Пакеты» открывают «Параметры», где пакеты и живут; «Диски» —
/// диспетчер устройств, где видны носители.
/// Номеронабиратель — значок на главном экране и трубка в доке телефона.
pub const PHONE_COMMAND: &str = "/bin/phone";

/// Браузер телефона — OBSOS с тома раздела `cache` (`arch::mtk_store`);
/// значок — его `/opt/obsos/icon.fimg`. NetSurf с телефона убран 10.11.
pub const OBSOS_COMMAND: &str = "/opt/obsos/bin/obsos";

fn mobile_items() -> Vec<Item> {
    let program = |icon, label: &str, command: &str| Item {
        kind: Kind::Program(icon),
        label: label.to_string(),
        path: Some(command.to_string()),
        shortcut: None,
    };
    let app = |app: App, label: &str| Item { kind: Kind::App(app), label: label.to_string(), path: None, shortcut: None };
    let missing = |what, icon, label: &str| Item { kind: Kind::Missing(what, icon), label: label.to_string(), path: None, shortcut: None };
    let mut out = Vec::new();
    // «Телефон» — номеронабиратель (03.11); звонить станет, когда появится
    // модем, а набрать номер можно уже сейчас.
    out.push(program(Icon::Phone, "Телефон", PHONE_COMMAND));
    // Браузер — OBSOS (10.11.2026): Servo с JavaScript, лежит на разделе `cache`.
    out.push(program(Icon::Network, "OBSOS (BETA)", OBSOS_COMMAND));
    out.push(app(App::Terminal, "Терминал"));
    out.push(app(App::Settings, "Настройки"));
    out.push(program(Icon::Folder, FILES_LABEL, FILES_COMMAND));
    out.push(program(Icon::Disk, "Диски", "/bin/devmgr"));
    out.push(Item { kind: Kind::Shortcut(App::Settings, Icon::Package), label: "Пакеты".to_string(), path: None, shortcut: None });
    out.push(program(Icon::Chart, "Монитор", "/bin/sysmon"));
    out.push(missing("log", Icon::Log, "Журнал"));
    // Витрина образцов .NET: все формы WinForms и консольные образцы одной
    // программой (`tools/dotnet/samples/gallery`). В макете её нет — плитка
    // встаёт следующей строкой сетки.
    out.push(program(Icon::Grid, "Примеры", GALLERY_COMMAND));
    out
}

/// Чем открывается витрина образцов .NET с домашнего экрана телефона.
pub const GALLERY_COMMAND: &str = "/bin/dotnet /usr/share/dotnet/samples/gallery.dll";
