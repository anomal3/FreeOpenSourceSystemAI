//! Меню по правому щелчку: то, что можно сделать со столом и с тем, что на нём
//! лежит.
//!
//! # Почему это отдельный слой, а не меню запуска в другом месте
//!
//! Меню запуска знает свой список программ и своё место у панели; это меню
//! появляется там, где щёлкнули, и его пункты — действия, а не программы.
//! Общая структура на двоих означала бы одно перечисление, половина вариантов
//! которого не имеет смысла для второй половины случаев.
//!
//! # Почему пунктов то четыре, то четыре других
//!
//! Меню, открытое на пустом месте стола, предлагает создать; меню, открытое на
//! значке, — открыть, переименовать и удалить. Показывать всё сразу и гасить
//! половину пунктов было бы честнее ровно до первого вопроса «а почему
//! „удалить“ серое»: ответ на него — «вы ни во что не целились», и его дешевле
//! не задавать.
//!
//! # Почему имя набирается прямо в меню
//!
//! Диалогового окна с полем ввода в системе нет, и заводить его ради одной
//! строки — это оконный класс, фокус ввода и модальность, то есть половина
//! оконного менеджера заново. Меню уже забирает себе весь ввод, пока открыто,
//! поэтому строка набирается в нём же: одна дополнительная строка на экране
//! против отдельного вида окна.
//!
//! # Почему тени и углов здесь нет
//!
//! Меню — плавающая стеклянная карточка, но тень под ней и срез её углов
//! рисует композитор: он один знает, что лежит под слоем, а обои у него
//! радиальные, с цветными пятнами и сеткой точек. Повторить их внутри
//! поверхности нельзя даже приблизительно — прямоугольник другого оттенка
//! выдал бы себя сразу. Поэтому поверхность здесь ровно размером с карточку, а
//! заливка сводится к непрозрачному цвету поверх усреднённых обоев: всё, кроме
//! углов, композитор копирует как есть.
//!
//! # Почему раскладка считается одной функцией
//!
//! Потому что нарисованное и нажимаемое обязаны совпадать: [`plan`] отвечает,
//! где лежит какая строка, и её спрашивают и отрисовка, и поиск пункта под
//! указателем. Пока это были две формулы, они сходились ровно до первой правки
//! отступа.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use mini_ui::draw;
use mini_ui::glyphicon::{self, Icon};
use mini_ui::iconset::{self, Fi};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Surface};

use mini_ui::paint::{self, Ctx, RowState};
use mini_ui::theme;
use crate::input::{KeyCode, KeyEvent};
use crate::vfs::perm::Access;

/// Поле внутри карточки (макет 07–12: 4).
const CARD_PAD: u32 = 4;
/// Высота строки меню (25.11: compact like Windows 11 — was 32).
const ROW_H: u32 = mini_ui::theme::MENU_ITEM_H;
/// Зазор между строками.
const ROW_GAP: u32 = 0;
/// Поле для ответа и вопроса — шире, чем у строки.
const ROW_PAD: u32 = 10;
/// Поле строки слева и справа (макет: 8 и 10).
const ROW_PAD_L: u32 = 8;
const ROW_PAD_R: u32 = 10;
/// Сторона значка в строке.
const ICON: u32 = 16;
/// Просвет между подписью и сочетанием клавиш справа.
const KEYS_GAP: u32 = 32;
/// Место под стрелку подменю.
const ARROW: u32 = 24;
/// Widest «7-Zip ▸» submenu (25.11): file names in its items.
const ZIP_SUB_W: u32 = 440;
/// Скругление карточки меню — как у меню Windows 11, меньше, чем у окон.
pub const MENU_RADIUS: u32 = 6;
/// Просвет между значком и подписью.
const ICON_GAP: u32 = 10;
/// Поле разделителя сверху и снизу.
const SEP_PAD: u32 = 3;
/// How long the pointer rests on another row of the card before the open
/// submenu closes (25.11; Windows: `MenuShowDelay` 400 ms).
const SUB_CLOSE_MS: u64 = 400;
/// Подсказка под вопросом об удалении — она же задаёт наименьшую ширину меню.
const CONFIRM_HINT: &str = "Enter или Y — удалить    Esc или N — отмена";

/// Что предлагает меню.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    /// Открыть выбранный значок — то же, что двойной щелчок по нему.
    Open,
    /// Переименовать выбранное.
    Rename,
    /// Удалить выбранное.
    Delete,
    /// Создать каталог в каталоге стола.
    NewFolder,
    /// Создать пустой текстовый файл там же.
    NewTextFile,
    /// Переключить тему на противоположную.
    Theme,
    /// Открыть «Параметры» на разделе экрана.
    DisplaySettings,
    /// Перечитать стол и перерисовать его целиком.
    Refresh,
    /// Переключить раскладку на другую из двух.
    SwitchLayout,
    /// Открыть «Параметры» на разделе сети.
    NetworkSettings,
    /// Открыть «Параметры» на разделе часов.
    ClockSettings,
    /// Диспетчер задач — программа `/bin/taskmgr` (фаза С5). До неё пункт
    /// стоял с пометкой «функция запланирована»: правило дома — нереализованное
    /// показывать, а не прятать.
    TaskManager,
    /// Открыть файлом программу из списка «Открыть с помощью» (номер в
    /// [`ContextMenu::handlers`]).
    OpenWith(u8),
    /// Открыть в «Файлах» каталог, где лежит программа ярлыка.
    OpenLocation,
    /// Убрать ярлык программы со стола (сама программа остаётся).
    DeleteShortcut,
    /// Терминал в этом каталоге.
    OpenInTerminal,
    /// Окно номер `n` группы на панели задач: список окон одной программы
    /// над её кнопкой (как в Windows 11), подписи — в [`ContextMenu::handlers`].
    Window(u8),
    /// Крестик в строке окна `n` того же списка — закрыть это окно, как в
    /// списке окон Windows 11. Отдельной строкой не рисуется: это правый край
    /// строки [`Action::Window`].
    CloseWindow(u8),
    /// «Закрыть окно» в меню кнопки панели задач (правая кнопка).
    CloseOne,
    /// «Закрыть все окна» — то же для кнопки, за которой их несколько.
    CloseAll,
    /// «Очистить корзину» — стереть её содержимое безвозвратно.
    EmptyTrash,
    /// «Свойства» корзины: сколько в ней и сколько места занимает.
    Properties,
    /// «Выбрать другую программу…» — окно «Как открыть этот файл?».
    ChooseProgram,
    /// Заголовок «Недавние» в меню кнопки панели (макет 11) — серый.
    RecentHeader,
    /// Недавний файл номер `n` программы кнопки (подпись — в `handlers`).
    Recent(u8),
    /// Пункт с подменю (›).
    Submenu(Sub),
    /// «Персонализация» — «Параметры» на разделе оформления.
    Personalize,
    /// «Открыть в новом окне» — «Файлы» на этой папке.
    OpenNewWindow,
    /// «По имени» — значки стола по порядку, без запомненных мест.
    SortName,
    // Дальше — то, чего в системе пока нет: пункты стоят серыми (правило
    // дома — нереализованное показывать, а не прятать).
    NewShortcut,
    ViewLarge,
    ViewMedium,
    ViewSmall,
    SortType,
    SortDate,
    /// «Сортировка › По размеру» (22.12).
    SortSize,
    /// «Вид › Упорядочить значки автоматически» — флажок (22.12).
    ViewAutoArrange,
    /// «Вид › Выровнять значки по сетке» — флажок (22.12).
    ViewAlignGrid,
    /// «Вид › Отображать значки рабочего стола» — флажок (22.12).
    ViewShowIcons,
    RunAsAdmin,
    PinTaskbar,
    PinStart,
    PinQuick,
    Compress,
    Cut,
    Copy,
    /// Вставить файлы из буфера обмена на стол (24.11).
    Paste,
    /// Меню вкладки терминала (20.11): переименовать её прямо в полосе.
    TabRename,
    /// Ещё одна вкладка в той же папке (23.12).
    TabDuplicate,
    /// Цвет вкладки (23.12, как в Windows Terminal) — номер в
    /// [`TAB_COLORS`]; [`TAB_COLOR_NONE`] — сбросить.
    TabColor(u8),
    /// Закрыть вкладку.
    TabClose,
    /// Закрыть все вкладки окна, кроме этой.
    TabCloseOthers,
    /// Унести вкладку в новое окно терминала.
    TabDetach,
    /// «Скрыть с рабочего стола» — a system icon (24.11, `deskicons`).
    HideIcon,
    /// «Управление» of «Этот компьютер» — `/bin/compmgmt` (24.11).
    Manage,
    /// Verb `n` from the settings store (`shell` hive, 25.11,
    /// `sysconf::store::verbs`): caption in [`ContextMenu::set_verbs`].
    Verb(u8),
    /// An item of the «7-Zip ▸» submenu (25.11).
    Zip(Zip),
}

/// Какое подменю открывает пункт.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sub {
    View,
    Sort,
    New,
    OpenWith,
    /// «7-Zip ▸» (25.11, as the 7-Zip shell extension of Windows).
    SevenZip,
    /// «Открыть архив ▸» — by type, inside «7-Zip ▸».
    ZipOpenAs,
    /// «CRC SHA ▸» inside «7-Zip ▸».
    ZipHash,
    /// «Цвет вкладки ▸» терминала (23.12).
    TabColor,
}

/// Цвета вкладок терминала (23.12): набор Windows Terminal, без повторов.
pub const TAB_COLORS: [(&str, mini_ui::Color); 10] = [
    ("Красный", mini_ui::Color::rgb(0xC4, 0x2B, 0x2B)),
    ("Оранжевый", mini_ui::Color::rgb(0xD9, 0x6A, 0x1B)),
    ("Жёлтый", mini_ui::Color::rgb(0xE0, 0xB0, 0x1E)),
    ("Зелёный", mini_ui::Color::rgb(0x2E, 0x8B, 0x3D)),
    ("Бирюзовый", mini_ui::Color::rgb(0x12, 0x85, 0x85)),
    ("Голубой", mini_ui::Color::rgb(0x3F, 0x9B, 0xD8)),
    ("Синий", mini_ui::Color::rgb(0x2F, 0x57, 0xC8)),
    ("Фиолетовый", mini_ui::Color::rgb(0x7A, 0x45, 0xC0)),
    ("Розовый", mini_ui::Color::rgb(0xC8, 0x4B, 0x95)),
    ("Серый", mini_ui::Color::rgb(0x6B, 0x72, 0x80)),
];

/// «Сбросить цвет».
pub const TAB_COLOR_NONE: u8 = u8::MAX;

/// What an item of «7-Zip ▸» does (25.11): `/bin/archiver` with the picked
/// icons ([`Zip::command`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zip {
    Open,
    /// «Открыть архив ▸ тип» — index in [`ZIP_TYPES`].
    OpenAs(u8),
    Extract,
    ExtractHere,
    ExtractTo,
    Test,
    Add,
    Add7z,
    AddZip,
    /// «CRC SHA ▸ метод» — index in [`ZIP_HASHES`].
    Hash(u8),
}

/// Types of «Открыть архив ▸» (7-Zip: `*` — any, `#` — parser).
pub const ZIP_TYPES: [&str; 7] = ["*", "#", "7z", "zip", "tar", "rar", "iso"];

/// «CRC SHA ▸»: menu words and `-scrc` methods.
pub const ZIP_HASHES: [(&str, &str); 5] = [("CRC-32", "CRC32"), ("CRC-64", "CRC64"), ("SHA-1", "SHA1"), ("SHA-256", "SHA256"), ("*", "*")];

/// What the «7-Zip ▸» submenu needs to know of the picked icons.
#[derive(Clone, Default, Debug)]
pub struct ZipInfo {
    /// Every picked entry is an archive (by extension).
    pub archive: bool,
    /// File names of «Добавить к "…7z"» and «Добавить к "…zip"».
    pub add_7z: String,
    pub add_zip: String,
    /// Folder name of «Распаковать в "…\"».
    pub folder: String,
}

impl Zip {
    /// `/bin/archiver` arguments before the paths.
    #[must_use]
    pub fn command(self) -> String {
        match self {
            Zip::Open => String::new(),
            Zip::OpenAs(index) => alloc::format!("--type {}", ZIP_TYPES.get(usize::from(index)).copied().unwrap_or("*")),
            Zip::Extract => String::from("--extract"),
            Zip::ExtractHere => String::from("--extract-here"),
            Zip::ExtractTo => String::from("--extract-to"),
            Zip::Test => String::from("--test"),
            Zip::Add => String::from("--add"),
            Zip::Add7z => String::from("--7z"),
            Zip::AddZip => String::from("--zip"),
            Zip::Hash(index) => alloc::format!("--hash {}", ZIP_HASHES.get(usize::from(index)).map_or("CRC32", |(_, key)| *key)),
        }
    }
}

/// Is 7-Zip in the system (the submenu is shown only then).
#[must_use]
pub fn zip_available() -> bool {
    exists("/bin/7zz") && exists("/bin/archiver")
}

impl Action {
    /// Все пункты, какие бывают, — по ним считается размер поверхности.
    const ALL: [Action; 50] = [
        Action::Submenu(Sub::TabColor),
        Action::TabDuplicate,
        Action::Submenu(Sub::SevenZip),
        Action::HideIcon,
        Action::Manage,
        Action::TabRename,
        Action::TabClose,
        Action::TabCloseOthers,
        Action::TabDetach,
        Action::Open,
        Action::Rename,
        Action::Delete,
        Action::NewFolder,
        Action::NewTextFile,
        Action::Theme,
        Action::DisplaySettings,
        Action::Refresh,
        Action::SwitchLayout,
        Action::NetworkSettings,
        Action::ClockSettings,
        Action::TaskManager,
        Action::OpenLocation,
        Action::DeleteShortcut,
        Action::OpenInTerminal,
        Action::EmptyTrash,
        Action::Properties,
        Action::ChooseProgram,
        Action::Submenu(Sub::OpenWith),
        Action::Personalize,
        Action::OpenNewWindow,
        Action::SortName,
        Action::NewShortcut,
        Action::ViewLarge,
        Action::ViewMedium,
        Action::ViewSmall,
        Action::SortType,
        Action::SortDate,
        Action::SortSize,
        Action::ViewAutoArrange,
        Action::ViewAlignGrid,
        Action::ViewShowIcons,
        Action::RunAsAdmin,
        Action::PinTaskbar,
        Action::PinStart,
        Action::PinQuick,
        Action::Compress,
        Action::Cut,
        Action::Copy,
        Action::Paste,
        Action::RecentHeader,
    ];

    /// Меню корзины (макет 12): открыть, очистить, свойства; 24.11 —
    /// переименовать и скрыть, как у Windows.
    pub const ON_TRASH: [Action; 5] = [Action::Open, Action::EmptyTrash, Action::Rename, Action::HideIcon, Action::Properties];

    /// «Этот компьютер» (24.11, as in Windows): open, «Управление», rename,
    /// hide, «Свойства» — the system page of «Параметры».
    pub const ON_COMPUTER: [Action; 5] = [Action::Open, Action::Manage, Action::Rename, Action::HideIcon, Action::Properties];

    /// The user's files and «Сеть» (24.11).
    pub const ON_PLACE: [Action; 4] = [Action::Open, Action::Rename, Action::HideIcon, Action::Properties];

    /// «Панель управления», «Терминал», «О системе» (24.11).
    pub const ON_SYSTEM: [Action; 3] = [Action::Open, Action::Rename, Action::HideIcon];

    /// Пункты меню, открытого на пустом месте стола.
    /// Пункты меню, открытого на пустом месте стола.
    ///
    /// Тема стоит здесь, а не только в «Параметрах», по той же причине, по
    /// которой обои меняют щелчком по столу: это свойство самого стола, и идти
    /// за ним в окно настроек человек не должен.
    ///
    /// Макет 07: вид, сортировка, обновить; «Создать ›»; экран и
    /// персонализация; терминал. Тема — сверх макета, третьей в группе
    /// оформления.
    pub const ON_DESKTOP: [Action; 9] = [
        Action::Submenu(Sub::View),
        Action::Submenu(Sub::Sort),
        Action::Refresh,
        Action::Submenu(Sub::New),
        Action::DisplaySettings,
        Action::Personalize,
        Action::Theme,
        Action::OpenInTerminal,
        // В конце (24.11): номера пунктов выше знают сценарии стенда.
        Action::Paste,
    ];

    /// Пункты меню, открытого на файле или каталоге стола.
    pub const ON_ENTRY: [Action; 4] = [
        Action::Open,
        Action::Rename,
        Action::Delete,
        Action::Refresh,
    ];

    /// Меню папки на столе — как в Windows: открыть, терминал здесь, затем
    /// правка.
    /// Макет 09. 25.11: «7-Zip ▸» in the upper block, where the 7-Zip shell
    /// extension puts it in Windows (it replaced the grey «Сжать в архив»).
    pub const ON_FOLDER: [Action; 10] = [
        Action::Open,
        Action::OpenNewWindow,
        Action::OpenInTerminal,
        Action::PinQuick,
        Action::Submenu(Sub::SevenZip),
        Action::Cut,
        Action::Copy,
        Action::Rename,
        Action::Delete,
        Action::Properties,
    ];

    /// Меню файла (макет 10): «Открыть с помощью ›» — подменю; 25.11 —
    /// «7-Zip ›» under it.
    pub const ON_FILE: [Action; 8] = [
        Action::Open,
        Action::Submenu(Sub::OpenWith),
        Action::Submenu(Sub::SevenZip),
        Action::Cut,
        Action::Copy,
        Action::Rename,
        Action::Delete,
        Action::Properties,
    ];

    /// Меню кнопки панели задач (макет 11).
    pub const ON_BUTTON: [Action; 3] = [Action::PinTaskbar, Action::CloseOne, Action::CloseAll];

    /// Меню вкладки терминала (20.11, как в Windows Terminal).
    pub const ON_TAB: [Action; 6] =
        [Action::Submenu(Sub::TabColor), Action::TabRename, Action::TabDuplicate, Action::TabDetach, Action::TabClose, Action::TabCloseOthers];

    /// Меню ярлыка программы из пакета: открыть, где лежит, убрать ярлык.
    /// «Обновить» на значке программы не нужен (Роман, 24.10).
    /// Макет 08.
    pub const ON_PROGRAM: [Action; 7] = [
        Action::Open,
        Action::RunAsAdmin,
        Action::OpenLocation,
        Action::PinTaskbar,
        Action::PinStart,
        Action::DeleteShortcut,
        Action::Properties,
    ];

    /// Пункты меню, открытого на системном значке: переименовать «Settings»
    /// нечем, а открыть его — можно.
    pub const ON_APP: [Action; 1] = [Action::Open];

    /// Пункты меню, открытого правой кнопкой на трее и пустом месте панели.
    ///
    /// То, что у Windows разбросано по трём значкам трея, здесь в одном меню:
    /// значков пока три, и меню на каждый было бы тремя меню из одного пункта.
    pub const ON_TRAY: [Action; 5] = [
        Action::SwitchLayout,
        Action::NetworkSettings,
        Action::ClockSettings,
        Action::DisplaySettings,
        Action::TaskManager,
    ];

    fn title(self) -> &'static str {
        match self {
            Action::Open => "Открыть",
            Action::Rename => "Переименовать",
            Action::Delete => "Удалить",
            Action::NewFolder => "Папку",
            Action::NewTextFile => "Текстовый документ",
            // Пункт называется тем, что произойдёт, а не тем, что есть сейчас:
            // «Тёмная тема» при включённой тёмной читается как признак, а не
            // как действие, и человек нажимает её, чтобы «включить», получая
            // обратное.
            Action::Theme => {
                if theme::is_dark() {
                    "Светлая тема"
                } else {
                    "Тёмная тема"
                }
            }
            Action::DisplaySettings => "Параметры экрана",
            Action::Refresh => "Обновить",
            // Как и тема: пункт назван тем, что произойдёт.
            Action::SwitchLayout => match crate::input::keymap::layout().other() {
                crate::input::keymap::Layout::Ru => "Раскладка: русская",
                crate::input::keymap::Layout::Us => "Раскладка: English",
            },
            Action::NetworkSettings => "Параметры сети",
            Action::ClockSettings => "Дата и время",
            Action::TaskManager => "Диспетчер задач",
            // Подпись с именем программы даёт меню: см. [`ContextMenu::label`].
            Action::OpenWith(_) => "Открыть с помощью",
            Action::OpenLocation => "Открыть расположение файла",
            Action::DeleteShortcut => "Удалить ярлык",
            Action::OpenInTerminal => "Открыть в терминале",
            Action::Window(_) => "Окно",
            Action::CloseWindow(_) => "Закрыть",
            Action::CloseOne => "Закрыть окно",
            Action::CloseAll => "Закрыть все окна",
            Action::EmptyTrash => "Очистить корзину",
            Action::Properties => "Свойства",
            Action::ChooseProgram => "Выбрать другую программу…",
            Action::RecentHeader => "Недавние",
            Action::Recent(_) => "Недавний файл",
            Action::Submenu(Sub::View) => "Вид",
            Action::Submenu(Sub::Sort) => "Сортировка",
            Action::Submenu(Sub::New) => "Создать",
            Action::Submenu(Sub::OpenWith) => "Открыть с помощью",
            Action::Personalize => "Персонализация",
            Action::OpenNewWindow => "Открыть в новом окне",
            Action::SortName => "По имени",
            Action::NewShortcut => "Ярлык",
            Action::ViewLarge => "Крупные значки",
            Action::ViewMedium => "Обычные значки",
            Action::ViewSmall => "Мелкие значки",
            Action::SortType => "По типу",
            Action::SortDate => "По дате изменения",
            Action::SortSize => "По размеру",
            Action::ViewAutoArrange => "Упорядочить значки автоматически",
            Action::ViewAlignGrid => "Выровнять значки по сетке",
            Action::ViewShowIcons => "Отображать значки рабочего стола",
            Action::RunAsAdmin => "Запуск от имени администратора",
            Action::PinTaskbar => "Закрепить на панели задач",
            Action::PinStart => "Закрепить в «Пуске»",
            Action::PinQuick => "Закрепить в панели быстрого доступа",
            Action::Compress => "Сжать в архив",
            Action::Cut => "Вырезать",
            Action::Copy => "Копировать",
            Action::Paste => "Вставить",
            Action::TabRename => "Переименовать",
            Action::TabClose => "Закрыть",
            Action::TabCloseOthers => "Закрыть остальные",
            Action::TabDuplicate => "Дублировать",
            Action::TabColor(TAB_COLOR_NONE) => "Сбросить цвет",
            Action::TabColor(index) => TAB_COLORS.get(usize::from(index)).map_or("Цвет", |(name, _)| *name),
            Action::Submenu(Sub::TabColor) => "Цвет вкладки",
            Action::TabDetach => "Переместить в новое окно",
            Action::HideIcon => "Скрыть с рабочего стола",
            Action::Manage => "Управление",
            Action::Verb(_) => "Команда",
            // 7-Zip (25.11); the labels with names come from `label`.
            Action::Submenu(Sub::SevenZip) => "7-Zip",
            Action::Submenu(Sub::ZipOpenAs) | Action::Zip(Zip::Open) => "Открыть архив",
            Action::Submenu(Sub::ZipHash) => "CRC SHA",
            Action::Zip(Zip::OpenAs(_)) => "Тип архива",
            Action::Zip(Zip::Extract) => "Распаковать",
            Action::Zip(Zip::ExtractHere) => "Распаковать здесь",
            Action::Zip(Zip::ExtractTo) => "Распаковать в папку",
            Action::Zip(Zip::Test) => "Тестировать",
            Action::Zip(Zip::Add) => "Добавить к архиву…",
            Action::Zip(Zip::Add7z) => "Добавить к 7z",
            Action::Zip(Zip::AddZip) => "Добавить к zip",
            Action::Zip(Zip::Hash(_)) => "Контрольная сумма",
        }
    }

    /// К какой группе относится пункт — между группами идёт черта.
    ///
    /// Группа, а не список разделителей: пункты собираются по три разных
    /// набора, и разделитель, заданный номером строки, съезжал бы в каждом из
    /// них по-своему.
    const fn group(self) -> u8 {
        match self {
            Action::Open
            | Action::OpenWith(_)
            | Action::Submenu(Sub::OpenWith)
            | Action::OpenNewWindow
            | Action::RunAsAdmin
            | Action::PinQuick
            | Action::OpenLocation
            | Action::OpenInTerminal
            | Action::Window(_)
            | Action::CloseWindow(_) => 0,
            Action::Rename | Action::Delete | Action::DeleteShortcut | Action::CloseOne | Action::CloseAll | Action::EmptyTrash | Action::HideIcon => 5,
            Action::Manage => 0,
            Action::Properties => 6,
            Action::NewFolder | Action::NewTextFile | Action::NewShortcut | Action::Submenu(Sub::New) => 1,
            Action::Theme | Action::DisplaySettings | Action::Personalize => 2,
            Action::Refresh | Action::Submenu(Sub::View) | Action::Submenu(Sub::Sort) => 7,
            Action::Cut | Action::Copy | Action::Paste => 8,
            Action::Compress => 9,
            Action::PinTaskbar | Action::PinStart => 10,
            Action::ChooseProgram => 11,
            Action::RecentHeader | Action::Recent(_) => 13,
            Action::ViewLarge | Action::ViewMedium | Action::ViewSmall => 12,
            Action::SortName | Action::SortSize | Action::SortType | Action::SortDate => 12,
            Action::ViewAutoArrange | Action::ViewAlignGrid => 20,
            Action::ViewShowIcons => 21,
            Action::SwitchLayout => 3,
            Action::NetworkSettings | Action::ClockSettings => 2,
            Action::TaskManager => 4,
            Action::TabRename | Action::TabDetach | Action::TabDuplicate | Action::Submenu(Sub::TabColor) => 14,
            Action::TabColor(TAB_COLOR_NONE) => 23,
            Action::TabColor(_) => 22,
            Action::TabClose | Action::TabCloseOthers => 15,
            Action::Verb(_) => 16,
            Action::Submenu(Sub::SevenZip) => 18,
            Action::Submenu(Sub::ZipOpenAs | Sub::ZipHash) | Action::Zip(_) => 19,
        }
    }

    /// Значок пункта. `None` — подходящего в наборе нет.
    ///
    /// «Переименовать» остаётся без значка намеренно: карандаша в наборе нет, а
    /// подобрать «что-нибудь похожее» значит поставить в строку картинку,
    /// которая говорит не то. Отступ подписи от этого не меняется — иначе одна
    /// строка выехала бы левее остальных.
    fn icon(self) -> Option<Icon> {
        match self {
            Action::Open => Some(Icon::ChevronRight),
            Action::OpenWith(_) => Some(Icon::File),
            Action::OpenLocation => Some(Icon::Folder),
            Action::OpenInTerminal => Some(Icon::Terminal),
            Action::Window(_) => Some(Icon::Display),
            Action::Rename => None,
            Action::Delete | Action::DeleteShortcut | Action::CloseWindow(_) | Action::CloseOne | Action::CloseAll => {
                Some(Icon::Close)
            }
            Action::NewFolder => Some(Icon::Folder),
            Action::NewTextFile => Some(Icon::File),
            Action::Theme => Some(if theme::is_dark() { Icon::Sun } else { Icon::Moon }),
            Action::DisplaySettings => Some(Icon::Display),
            Action::Refresh => Some(Icon::Update),
            Action::SwitchLayout => Some(Icon::Keyboard),
            Action::NetworkSettings => Some(Icon::Network),
            Action::ClockSettings => Some(Icon::Clock),
            Action::TaskManager => Some(Icon::Chart),
            Action::EmptyTrash => Some(Icon::Close),
            Action::Properties => Some(Icon::Info),
            Action::ChooseProgram | Action::RecentHeader => None,
            Action::Recent(_) => Some(Icon::File),
            Action::Submenu(Sub::View) => Some(Icon::Grid),
            Action::Submenu(Sub::Sort) => Some(Icon::ChevronDown),
            Action::Submenu(Sub::New) => Some(Icon::Folder),
            Action::Submenu(Sub::OpenWith) => Some(Icon::File),
            Action::Personalize => Some(Icon::Settings),
            Action::OpenNewWindow => Some(Icon::Maximize),
            Action::NewShortcut => Some(Icon::Forward),
            // Точка у выбранного размера и галки флажков рисует меню
            // (`ContextMenu::icon_of`, `redraw_sub`), 22.12.
            Action::ViewLarge | Action::ViewMedium | Action::ViewSmall => None,
            Action::ViewAutoArrange | Action::ViewAlignGrid | Action::ViewShowIcons => None,
            Action::SortName | Action::SortSize | Action::SortType | Action::SortDate => None,
            Action::RunAsAdmin => Some(Icon::Shield),
            Action::PinTaskbar | Action::PinStart | Action::PinQuick => None,
            Action::Compress => Some(Icon::Package),
            Action::Cut | Action::Copy | Action::Paste => None,
            Action::TabRename | Action::TabDuplicate | Action::TabColor(_) | Action::Submenu(Sub::TabColor) => None,
            Action::TabDetach => Some(Icon::Maximize),
            Action::TabClose | Action::TabCloseOthers => Some(Icon::Close),
            Action::HideIcon => None,
            Action::Manage => Some(Icon::Computer),
            Action::Verb(_) => None,
            Action::Submenu(Sub::SevenZip) => Some(Icon::Package),
            Action::Submenu(Sub::ZipOpenAs | Sub::ZipHash) | Action::Zip(_) => None,
        }
    }

    /// Значок из набора макета (02.11) — для пунктов, у которых в старом
    /// наборе своего нет. Есть — рисуется вместо [`Action::icon`].
    const fn line_icon(self) -> Option<Fi> {
        match self {
            Action::Cut => Some(Fi::Cut),
            Action::Copy | Action::TabDuplicate => Some(Fi::Copy),
            Action::Submenu(Sub::TabColor) => Some(Fi::Palette),
            Action::Paste => Some(Fi::Paste),
            Action::Rename | Action::TabRename => Some(Fi::Rename),
            Action::Delete | Action::EmptyTrash | Action::DeleteShortcut => Some(Fi::Trash),
            Action::PinTaskbar | Action::PinStart | Action::PinQuick => Some(Fi::Pin),
            Action::Submenu(Sub::Sort) => Some(Fi::Sort),
            Action::Compress | Action::Submenu(Sub::SevenZip) => Some(Fi::Compress),
            Action::RunAsAdmin => Some(Fi::ShieldAdmin),
            Action::OpenInTerminal => Some(Fi::OpenTerminal),
            Action::Personalize => Some(Fi::Palette),
            Action::Refresh => Some(Fi::Refresh),
            Action::HideIcon => Some(Fi::EyeOff),
            _ => None,
        }
    }

    /// Сочетание клавиш справа от подписи (макет: серым, мельче).
    const fn keys(self) -> Option<&'static str> {
        match self {
            Action::Refresh => Some("F5"),
            Action::Rename => Some("F2"),
            Action::Delete => Some("Del"),
            Action::Cut => Some("Ctrl+X"),
            Action::Copy => Some("Ctrl+C"),
            Action::Paste => Some("Ctrl+V"),
            Action::Properties => Some("Alt+Enter"),
            _ => None,
        }
    }

    /// The default item of the menu — bold (25.11).
    const fn is_default(self) -> bool {
        matches!(self, Action::Open)
    }

    /// Есть ли за пунктом действие. Нет — пункт серый и не нажимается.
    #[must_use]
    pub const fn enabled(self) -> bool {
        !matches!(
            self,
            Action::NewShortcut
                | Action::RunAsAdmin
                | Action::PinStart
                | Action::PinQuick
                | Action::Compress
                | Action::RecentHeader
        )
    }
}

/// «Вид ›» стола (22.12, как в Windows 11): размеры, черта, «Упорядочить» и
/// «Выровнять», черта, «Отображать значки».
const VIEW_ITEMS: [Action; 6] = [
    Action::ViewLarge,
    Action::ViewMedium,
    Action::ViewSmall,
    Action::ViewAutoArrange,
    Action::ViewAlignGrid,
    Action::ViewShowIcons,
];

/// Пункты «Цвет вкладки ▸»: цвета, черта, «Сбросить цвет».
fn tab_color_items() -> Vec<Action> {
    (0..TAB_COLORS.len()).map(|index| Action::TabColor(index as u8)).chain([Action::TabColor(TAB_COLOR_NONE)]).collect()
}

/// Цвет вкладки, для которой открыто меню, — он отмечен в палитре.
pub static TAB_COLOR_NOW: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(TAB_COLOR_NONE);

/// Отмечен ли пункт «Вида» точкой (размер значков) или галкой (флажок).
#[must_use]
pub fn view_checked(action: Action) -> bool {
    use super::icons;
    match action {
        Action::ViewLarge => icons::icon_size() == 2,
        Action::ViewMedium => icons::icon_size() == 1,
        Action::ViewSmall => icons::icon_size() == 0,
        Action::ViewAutoArrange => icons::auto_arrange(),
        Action::ViewAlignGrid => icons::align_grid(),
        Action::ViewShowIcons => icons::icons_shown(),
        _ => false,
    }
}

/// Пункт «Закрепить на панели задач» открытого меню открепляет: кнопка уже
/// закреплена (ставит стол перед открытием меню кнопки, 20.11).
pub static UNPIN_TASKBAR: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Чем меню занято прямо сейчас.
enum Mode {
    /// Обычный список пунктов.
    Menu,
}

/// Что меню просит сделать в ответ на клавишу.
///
/// Имя значку дают не здесь, а на месте подписи (02.11, `icons::Edit`).
pub enum Reply {
    /// Клавиша меню не понадобилась — пусть её разбирает кто-нибудь ещё.
    Ignored,
    /// Меню разобралось само, перерисовалось; делать больше нечего.
    Handled,
    /// Закрыть меню.
    Close,
    /// Выполнить пункт.
    Run(Action),
}

/// Меню стола: где оно, что в нём выбрано и чем оно занято.
pub struct ContextMenu {
    surface: Surface,
    pub rect: Rect,
    scale: mini_ui::Scale,
    /// Пункты этого открытия — они зависят от того, куда щёлкнули.
    items: Vec<Action>,
    selected: usize,
    open: bool,
    mode: Mode,
    damage: Rect,
    /// Рабочая область монитора, на котором открыто меню (низ — верх панели
    /// задач): за неё карточке выезжать нельзя.
    ///
    /// Запоминается при открытии, потому что подгонять размер приходится и
    /// позже — когда меню сменило список пунктов на поле ввода имени, а
    /// расширенная карточка не должна уехать за край монитора.
    /// Ответ последнего действия — показывается строкой внизу меню.
    note: Option<String>,
    /// Программы «Открыть с помощью» для файла этого открытия: подпись и
    /// команда, к которой допишется путь.
    handlers: Vec<(String, String)>,
    area: Rect,
    /// Указатель стоит на крестике выбранной строки окна.
    cross: bool,
    /// Пункты, погашенные этим открытием (у одного окна «Закрыть все окна»).
    off: Vec<Action>,
    /// Verbs from the store for this opening (25.11): caption and icon name.
    verbs: Vec<(String, Option<String>)>,
    /// A plain card row under the pointer while a submenu is open, and
    /// since when (25.11): resting there [`SUB_CLOSE_MS`] closes the
    /// submenu, as in Windows — passing over it on the way does not.
    stray: Option<(usize, u64)>,
    /// Подменю (›): своя поверхность рядом с карточкой. Заводится вместе с
    /// меню, а не при открытии подменю — память в разборе ввода не просят.
    sub_surface: Surface,
    sub_items: Vec<Action>,
    /// Где подменю на экране.
    pub sub_rect: Rect,
    /// Номер пункта карточки, чьё подменю открыто.
    sub_parent: Option<usize>,
    sub_selected: usize,
    /// Клавиши идут в подменю (вошли в него стрелкой вправо).
    sub_focus: bool,
    /// Что перерисовать на экране под подменю: оно появилось, сменилось или
    /// ушло. В координатах экрана.
    sub_damage: Rect,
    /// The picked icons for «7-Zip ▸» (25.11, [`ContextMenu::set_zip`]).
    zip: ZipInfo,
    /// The second level (25.11): «7-Zip ▸ CRC SHA ▸», «7-Zip ▸ Открыть
    /// архив ▸» — a surface of its own next to the submenu; its damage goes
    /// with the submenu's.
    sub2_surface: Surface,
    sub2_items: Vec<Action>,
    sub2_rect: Rect,
    /// Row of the submenu whose submenu is open.
    sub2_parent: Option<usize>,
    sub2_selected: usize,
    sub2_focus: bool,
}

impl ContextMenu {
    #[must_use]
    pub fn new(scale: mini_ui::Scale) -> Option<Self> {
        let ctx = Ctx::scaled(scale);
        // Ширина считается по самому длинному пункту и по самой длинной
        // подсказке: меню, которое меняет ширину вместе с содержимым, прыгало
        // бы под рукой.
        let mut widest = 0;
        for action in Action::ALL {
            widest = widest.max(ctx.face(Role::Body).width(action.title()));
        }
        let keys = ctx.face(Role::Caption).width("Alt+Enter") + ctx.px(KEYS_GAP);
        let content = ctx.px(ICON + ICON_GAP) + widest + keys;
        let hint = ctx.face(Role::Caption).width(CONFIRM_HINT);
        let width = content.max(hint) + ctx.px((CARD_PAD + ROW_PAD) * 2);

        // Поверхность — на самое длинное меню, какое бывает; показывается из
        // неё столько строк, сколько пунктов у этого открытия. Растить и
        // сжимать поверхность на каждый щелчок значило бы просить память в
        // обработчике события ввода — и остаться без меню, когда её не дали.
        let height = height_for(ctx, &Action::ON_ENTRY)
            .max(height_for(ctx, &Action::ON_DESKTOP))
            .max(height_for(ctx, &Action::ON_FOLDER))
            .max(height_for(ctx, &Action::ON_PROGRAM))
            .max(height_for(ctx, &Action::ON_TRAY))
            // Список окон группы на панели задач — до двенадцати строк.
            .max(height_for(ctx, &[Action::Window(0); 12]))
            // Файл с шестью программами «Открыть с помощью».
            .max(height_for(ctx, &[Action::Open; 9]))
            // 25.11: the longest list with all the store verbs after it, and
            // two rows of reserve for items other menus add.
            .max(height_for(ctx, &{
                let mut list = [Action::Verb(0); Action::ON_FOLDER.len() + sysconf::store::MAX_VERBS + 2];
                list[..Action::ON_FOLDER.len()].copy_from_slice(&Action::ON_FOLDER);
                list
            }));
        let surface = Surface::new(width, height, theme::wall_average(theme::palette()))?;
        // Подменю: до шести программ «Открыть с помощью» и «Выбрать другую».
        let mut longest_sub = [Action::OpenWith(0); 7];
        longest_sub[6] = Action::ChooseProgram;
        // 25.11: «7-Zip ▸» of an archive has ten rows with file names in
        // them — wider and longer than «Открыть с помощью».
        let sub_h = rows_height(ctx, &longest_sub).max(rows_height(ctx, &[Action::Zip(Zip::Open); 10])).max(rows_height(ctx, &VIEW_ITEMS)).max(rows_height(ctx, &tab_color_items()));
        let sub_surface = Surface::new(width.max(ctx.px(ZIP_SUB_W)), sub_h, theme::wall_average(theme::palette()))?;
        let sub2_surface = Surface::new(ctx.px(220), rows_height(ctx, &[Action::Zip(Zip::Open); ZIP_TYPES.len()]), theme::wall_average(theme::palette()))?;
        Some(Self {
            surface,
            rect: Rect::new(0, 0, width, height),
            scale,
            items: Action::ON_DESKTOP.to_vec(),
            selected: 0,
            open: false,
            mode: Mode::Menu,
            damage: Rect::EMPTY,
            area: Rect::new(0, 0, (i32::MAX / 2) as u32, (i32::MAX / 2) as u32),
            note: None,
            handlers: Vec::new(),
            cross: false,
            off: Vec::new(),
            verbs: Vec::new(),
            stray: None,
            sub_surface,
            sub_items: Vec::new(),
            sub_rect: Rect::EMPTY,
            sub_parent: None,
            sub_selected: usize::MAX,
            sub_focus: false,
            sub_damage: Rect::EMPTY,
            zip: ZipInfo::default(),
            sub2_surface,
            sub2_items: Vec::new(),
            sub2_rect: Rect::EMPTY,
            sub2_parent: None,
            sub2_selected: usize::MAX,
            sub2_focus: false,
        })
    }

    /// What «7-Zip ▸» of this opening offers (25.11).
    pub fn set_zip(&mut self, zip: ZipInfo) {
        self.zip = zip;
    }

    /// Погасить пункты этого открытия (их действие сейчас ни к чему).
    pub fn set_off(&mut self, off: Vec<Action>) {
        self.off = off;
        self.redraw();
    }

    /// Нажимается ли пункт.
    #[must_use]
    pub fn is_enabled(&self, action: Action) -> bool {
        action.enabled() && !self.off.contains(&action)
    }

    /// Пункты подменю.
    fn sub_items_for(&self, sub: Sub) -> Vec<Action> {
        match sub {
            // Как в Windows 11 (22.12): размеры точкой, флажки галкой.
            Sub::View => VIEW_ITEMS.to_vec(),
            Sub::TabColor => tab_color_items(),
            Sub::Sort => alloc::vec![Action::SortName, Action::SortSize, Action::SortType, Action::SortDate],
            Sub::New => alloc::vec![Action::NewFolder, Action::NewTextFile, Action::NewShortcut],
            Sub::OpenWith => {
                let mut items: Vec<Action> = (0..self.handlers.len().min(6)).map(|index| Action::OpenWith(index as u8)).collect();
                items.push(Action::ChooseProgram);
                items
            }
            // As the 7-Zip shell extension (25.11): an archive — open,
            // extract, test, then add; anything else — add; «CRC SHA ▸» last.
            Sub::SevenZip if self.zip.archive => alloc::vec![
                Action::Zip(Zip::Open),
                Action::Submenu(Sub::ZipOpenAs),
                Action::Zip(Zip::Extract),
                Action::Zip(Zip::ExtractHere),
                Action::Zip(Zip::ExtractTo),
                Action::Zip(Zip::Test),
                Action::Zip(Zip::Add),
                Action::Zip(Zip::Add7z),
                Action::Zip(Zip::AddZip),
                Action::Submenu(Sub::ZipHash),
            ],
            Sub::SevenZip => alloc::vec![Action::Zip(Zip::Add), Action::Zip(Zip::Add7z), Action::Zip(Zip::AddZip), Action::Submenu(Sub::ZipHash)],
            Sub::ZipOpenAs => (0..ZIP_TYPES.len()).map(|index| Action::Zip(Zip::OpenAs(index as u8))).collect(),
            Sub::ZipHash => (0..ZIP_HASHES.len()).map(|index| Action::Zip(Zip::Hash(index as u8))).collect(),
        }
    }

    /// Width of a submenu card (25.11: up to its own surface, which is wider
    /// than the menu — «Добавить к "длинное имя.7z"»).
    fn sub_width(&self, ctx: Ctx, items: &[Action], limit: u32) -> u32 {
        let face = ctx.face(Role::Body);
        let small = ctx.face(Role::Caption);
        let widest = items
            .iter()
            .map(|action| {
                let tail = match (action.keys(), action) {
                    (Some(keys), _) => small.width(keys) + ctx.px(KEYS_GAP),
                    (None, Action::Submenu(_)) => ctx.px(ARROW + 12),
                    _ => 0,
                };
                face.width(&self.label(*action)) + tail
            })
            .max()
            .unwrap_or(0);
        let width = widest + ctx.px(ICON + ICON_GAP) + ctx.px(CARD_PAD * 2 + ROW_PAD_L + ROW_PAD_R) + ctx.px(12);
        width.clamp(ctx.px(160).min(limit), limit)
    }

    /// Open the submenu of row `index` of the submenu (25.11) — to its right
    /// (no room — to its left), first row level with the item.
    fn open_sub2(&mut self, index: usize) {
        let Some(Action::Submenu(sub)) = self.sub_items.get(index).copied() else {
            return;
        };
        if self.sub2_parent == Some(index) {
            return;
        }
        self.close_sub2();
        let ctx = self.ctx();
        let items = self.sub_items_for(sub);
        let width = self.sub_width(ctx, &items, self.sub2_surface.width());
        let height = rows_height(ctx, &items).min(self.sub2_surface.height());
        let layout = plan(ctx, Rect::new(0, 0, self.sub_rect.w, self.sub_rect.h), &self.sub_items);
        let row_y = layout.rows.get(index).map_or(0, |slot| slot.rect.y);
        let gap = ctx.px(CARD_PAD) as i32;
        let mut x = self.sub_rect.right() + gap;
        if x + width as i32 > self.area.right() {
            x = self.sub_rect.x - gap - width as i32;
        }
        let y = (self.sub_rect.y + row_y - ctx.px(CARD_PAD) as i32).clamp(self.area.y, (self.area.bottom() - height as i32).max(self.area.y));
        self.sub2_items = items;
        self.sub2_rect = Rect::new(x.max(self.area.x), y, width, height);
        self.sub2_parent = Some(index);
        self.sub2_selected = usize::MAX;
        self.sub2_focus = false;
        // The row of the open submenu stays lit.
        self.sub_selected = index;
        self.redraw_sub();
        self.redraw_sub2();
        crate::kprintln!("  desktop     : submenu 2 '{}' at {},{} {}x{}", self.label(Action::Submenu(sub)), self.sub2_rect.x, self.sub2_rect.y, self.sub2_rect.w, self.sub2_rect.h);
    }

    fn close_sub2(&mut self) {
        if self.sub2_parent.take().is_some() {
            self.sub_damage = self.sub_damage.union(&self.sub2_rect);
            self.sub2_focus = false;
        }
    }

    /// The second-level submenu on screen, if open.
    #[must_use]
    pub fn sub2_layer(&self) -> Option<(&Surface, Rect)> {
        self.sub2_parent.filter(|_| self.open && self.sub_parent.is_some()).map(|_| (&self.sub2_surface, self.sub2_rect))
    }

    fn redraw_sub2(&mut self) {
        let ctx = self.ctx();
        let p = ctx.palette;
        let card = Rect::new(0, 0, self.sub2_rect.w, self.sub2_rect.h);
        let glass = theme::menu_bg();
        let inner = ctx.on(glass);
        let radius = ctx.px(MENU_RADIUS);
        let layout = plan(ctx, card, &self.sub2_items);
        let labels: Vec<String> = self.sub2_items.iter().map(|action| self.label(*action)).collect();
        let s = &mut self.sub2_surface;
        s.fill(Rect::new(0, 0, s.width(), card.h), glass);
        if theme::is_classic() {
            mini_ui::classic::raised(s, card, mini_ui::classic::unit(ctx.scale));
        } else {
            draw::rounded_stroke(s, card, radius, p.line3.color, p.line3.alpha);
            draw::crown(s, card, radius, p.crown.color, p.crown.alpha);
        }
        draw_lines(inner, s, card, &layout.lines);
        for (index, slot) in layout.rows.iter().enumerate() {
            draw_row(inner, s, slot, &labels[index], None, index == self.sub2_selected, true);
        }
        self.sub_damage = self.sub_damage.union(&self.sub2_rect);
    }

    /// Открыть подменю пункта `index` — справа от карточки, первая строка
    /// вровень с пунктом (макет: `left: 100% + 8`, `top: −5`); не влезает
    /// справа — слева.
    fn open_sub(&mut self, index: usize) {
        let Some(Action::Submenu(sub)) = self.items.get(index).copied() else {
            return;
        };
        if self.sub_parent == Some(index) {
            return;
        }
        self.close_sub();
        let ctx = self.ctx();
        let items = self.sub_items_for(sub);
        let width = self.sub_width(ctx, &items, self.sub_surface.width());
        let height = rows_height(ctx, &items).min(self.sub_surface.height());
        let layout = plan(ctx, self.card(), &self.items);
        let row_y = layout.rows.get(index).map_or(0, |slot| slot.rect.y);
        let gap = ctx.px(CARD_PAD) as i32;
        let mut x = self.rect.right() + gap;
        if x + width as i32 > self.area.right() {
            x = self.rect.x - gap - width as i32;
        }
        let y = (self.rect.y + row_y - ctx.px(CARD_PAD) as i32)
            .clamp(self.area.y, (self.area.bottom() - height as i32).max(self.area.y));
        self.sub_items = items;
        self.sub_rect = Rect::new(x.max(self.area.x), y, width, height);
        self.sub_parent = Some(index);
        self.sub_selected = usize::MAX;
        self.sub_focus = false;
        self.redraw_sub();
        crate::kprintln!(
            "  desktop     : submenu at {},{} {}x{}",
            self.sub_rect.x,
            self.sub_rect.y,
            self.sub_rect.w,
            self.sub_rect.h
        );
        crate::kprintln!("  desktop     : submenu rows: {}", self.rows_line(&self.sub_items));
    }

    /// The pointer rested on a plain row of the card (25.11): the open
    /// submenu goes after [`SUB_CLOSE_MS`]. Called from the desktop tick.
    pub fn hover_tick(&mut self) {
        let Some((row, since)) = self.stray else { return };
        if !self.open || self.sub_parent.is_none() || self.sub_focus {
            self.stray = None;
            return;
        }
        if crate::time::uptime_ms().saturating_sub(since) >= SUB_CLOSE_MS {
            self.stray = None;
            self.close_sub();
            if row != self.selected {
                self.selected = row;
            }
            self.redraw();
            crate::kprintln!("  desktop     : submenu closed (pointer on row {row})");
        }
    }

    /// Закрыть подменю, оставив карточку.
    fn close_sub(&mut self) {
        self.stray = None;
        self.close_sub2();
        if self.sub_parent.take().is_some() {
            self.sub_damage = self.sub_damage.union(&self.sub_rect);
            self.sub_focus = false;
        }
    }

    /// Подменю на экране, если открыто: поверхность и место.
    #[must_use]
    pub fn sub_layer(&self) -> Option<(&Surface, Rect)> {
        self.sub_parent.filter(|_| self.open).map(|_| (&self.sub_surface, self.sub_rect))
    }

    /// Забрать изменившееся под подменю — в координатах экрана.
    pub fn take_sub_damage(&mut self) -> Rect {
        core::mem::replace(&mut self.sub_damage, Rect::EMPTY)
    }

    /// Накрывает ли меню (с подменю) точку экрана.
    #[must_use]
    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.open
            && (self.rect.contains(x, y)
                || (self.sub_parent.is_some() && self.sub_rect.contains(x, y))
                || self.sub2_layer().is_some_and(|(_, rect)| rect.contains(x, y)))
    }

    fn redraw_sub(&mut self) {
        let ctx = self.ctx();
        let p = ctx.palette;
        let card = Rect::new(0, 0, self.sub_rect.w, self.sub_rect.h);
        // 25.11: the menu tone — a raised step off the window colour.
        let glass = theme::menu_bg();
        let inner = ctx.on(glass);
        let radius = ctx.px(MENU_RADIUS);
        let layout = plan(ctx, card, &self.sub_items);
        let labels: Vec<String> = self.sub_items.iter().map(|action| self.label(*action)).collect();
        let enabled: Vec<bool> = self.sub_items.iter().map(|action| self.is_enabled(*action)).collect();
        let glyphs: Vec<Option<Icon>> = self.sub_items.iter().map(|action| self.icon_of(*action)).collect();
        let s = &mut self.sub_surface;
        s.fill(Rect::new(0, 0, s.width(), card.h), glass);
        if theme::is_classic() {
            // Классика (22.11): меню Windows 98 — серая карточка с кромкой.
            mini_ui::classic::raised(s, card, mini_ui::classic::unit(ctx.scale));
        } else {
            draw::rounded_stroke(s, card, radius, p.line3.color, p.line3.alpha);
            draw::crown(s, card, radius, p.crown.color, p.crown.alpha);
        }
        draw_lines(inner, s, card, &layout.lines);
        for (index, slot) in layout.rows.iter().enumerate() {
            draw_row(inner, s, slot, &labels[index], glyphs[index], index == self.sub_selected, enabled[index]);
            // Размер значков сейчас — точка на месте значка (22.12).
            if matches!(slot.action, Action::ViewLarge | Action::ViewMedium | Action::ViewSmall) && view_checked(slot.action) {
                let side = ctx.px(ICON) as i32;
                let r = ctx.px(3).max(2) as i32;
                let (cx, cy) = (slot.rect.x + ctx.px(ROW_PAD_L) as i32 + side / 2, slot.rect.y + slot.rect.h as i32 / 2);
                let ink = if index == self.sub_selected { p.ink } else { p.ink2 };
                draw::rounded(s, Rect::new(cx - r, cy - r, (r * 2) as u32, (r * 2) as u32), r as u32, ink, 255);
            }
            // Образец цвета вкладки (23.12); нынешний — с ободком.
            if let Action::TabColor(at) = slot.action {
                if let Some((_, color)) = TAB_COLORS.get(usize::from(at)) {
                    let side = ctx.px(ICON);
                    let swatch = Rect::new(slot.rect.x + ctx.px(ROW_PAD_L) as i32, slot.rect.y + (slot.rect.h as i32 - side as i32) / 2, side, side);
                    if TAB_COLOR_NOW.load(core::sync::atomic::Ordering::Relaxed) == at {
                        let ring = Rect::new(swatch.x - ctx.px(3) as i32, swatch.y - ctx.px(3) as i32, side + ctx.px(6), side + ctx.px(6));
                        draw::rounded_stroke(s, ring, ctx.px(6), p.ink, 255);
                    }
                    draw::rounded(s, swatch, ctx.px(4), *color, 255);
                }
            }
        }
        self.sub_damage = self.sub_damage.union(&self.sub_rect);
    }

    /// Verbs of the store for the next opening (25.11): caption and icon
    /// name, in the order of their [`Action::Verb`] numbers.
    pub fn set_verbs(&mut self, verbs: Vec<(String, Option<String>)>) {
        self.verbs = verbs;
    }

    /// Icon of a row: a verb's from its name, the rest — their own.
    fn icon_of(&self, action: Action) -> Option<Icon> {
        match action {
            Action::Verb(index) => match self.verbs.get(usize::from(index)).and_then(|(_, icon)| icon.as_deref()) {
                Some("folder") => Some(Icon::Folder),
                Some("file") => Some(Icon::File),
                Some("terminal") => Some(Icon::Terminal),
                Some("delete" | "trash" | "close") => Some(Icon::Close),
                Some("settings") => Some(Icon::Settings),
                Some("info") => Some(Icon::Info),
                Some("package" | "archive") => Some(Icon::Package),
                _ => None,
            },
            Action::ViewAutoArrange | Action::ViewAlignGrid | Action::ViewShowIcons => view_checked(action).then_some(Icon::Check),
            other => other.icon(),
        }
    }

    /// Программы «Открыть с помощью» для следующего открытия.
    pub fn set_handlers(&mut self, handlers: Vec<(String, String)>) {
        self.handlers = handlers;
    }

    /// Команда программы `index` из «Открыть с помощью».
    #[must_use]
    pub fn handler(&self, index: u8) -> Option<&str> {
        self.handlers.get(usize::from(index)).map(|(_, command)| command.as_str())
    }

    /// Подпись пункта: у «Открыть с помощью» — с именем программы.
    fn label(&self, action: Action) -> String {
        match action {
            // Кнопка уже закреплена — пункт открепляет (20.11).
            Action::PinTaskbar if UNPIN_TASKBAR.load(core::sync::atomic::Ordering::Relaxed) => String::from("Открепить от панели задач"),
            Action::OpenWith(index) | Action::Window(index) | Action::Recent(index) => match self.handlers.get(usize::from(index)) {
                Some((name, _)) => name.clone(),
                None => String::from(action.title()),
            },
            Action::Verb(index) => match self.verbs.get(usize::from(index)) {
                Some((caption, _)) => caption.clone(),
                None => String::from(action.title()),
            },
            // 7-Zip (25.11): the names, as the shell extension writes them.
            Action::Zip(Zip::ExtractTo) => alloc::format!("Распаковать в \"{}\\\"", self.zip.folder),
            Action::Zip(Zip::Add7z) => alloc::format!("Добавить к \"{}\"", self.zip.add_7z),
            Action::Zip(Zip::AddZip) => alloc::format!("Добавить к \"{}\"", self.zip.add_zip),
            Action::Zip(Zip::OpenAs(index)) => String::from(ZIP_TYPES.get(usize::from(index)).copied().unwrap_or("*")),
            Action::Zip(Zip::Hash(index)) => String::from(ZIP_HASHES.get(usize::from(index)).map_or("*", |(word, _)| *word)),
            _ => String::from(action.title()),
        }
    }

    /// Ширина карточки под эти пункты: по самой длинной подписи, без пустоты
    /// справа (Роман, 24.10: «к чему такие отступы справа»).
    fn width_of(&self, ctx: Ctx, items: &[Action]) -> u32 {
        let face = ctx.face(Role::Body);
        let small = ctx.face(Role::Caption);
        let widest = items
            .iter()
            .map(|action| {
                let tail = match (action.keys(), action) {
                    (Some(keys), _) => small.width(keys) + ctx.px(KEYS_GAP),
                    (None, Action::Submenu(_)) => ctx.px(ARROW + 12),
                    _ => 0,
                };
                let face = if action.is_default() { ctx.face(Role::Title) } else { face };
                face.width(&self.label(*action)) + tail
            })
            .max()
            .unwrap_or(0);
        let cross = if items.iter().any(|action| matches!(action, Action::Window(_))) { ctx.px(CROSS) } else { 0 };
        let width = widest + ctx.px(ICON + ICON_GAP) + ctx.px(CARD_PAD * 2 + ROW_PAD_L + ROW_PAD_R) + ctx.px(12) + cross;
        // Макет: наименьшая ширина меню — 200.
        width.clamp(ctx.px(200), self.surface.width())
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// Занято ли меню вводом — тогда щелчок внутри него не пункт, а промах.
    #[must_use]
    pub const fn is_editing(&self) -> bool {
        !matches!(self.mode, Mode::Menu)
    }

    /// Контекст отрисовки. Подложка — обои: карточка лежит на них.
    fn ctx(&self) -> Ctx {
        Ctx::scaled(self.scale).on(theme::wall_average(theme::palette()))
    }

    /// Открыть меню в точке стола, не выпуская его за края `area` — рабочей
    /// области монитора под точкой.
    pub fn open_at(&mut self, x: i32, y: i32, area: Rect, items: &[Action]) {
        self.items.clear();
        self.items.extend_from_slice(items);
        self.area = area;
        let ctx = self.ctx();
        self.rect.w = self.width_of(ctx, &self.items);
        self.rect.h = rows_height(ctx, &self.items).min(self.surface.height());
        let max_x = (area.right() - self.rect.w as i32).max(area.x);
        let max_y = (area.bottom() - self.rect.h as i32).max(area.y);
        self.rect.x = x.clamp(area.x, max_x);
        self.rect.y = y.clamp(area.y, max_y);
        self.selected = 0;
        self.cross = false;
        self.mode = Mode::Menu;
        self.note = None;
        self.close_sub();
        self.open = true;
        self.redraw();
        crate::kprintln!("  desktop     : context rows: {}", self.rows_line(&self.items));
    }

    /// The labels of `items` for the log (25.11): ` | ` between rows, ` || `
    /// where a separator line stands — the stand aims at a row by its label
    /// (`Aim::ContextLabel`), not by a number that every new item shifts.
    fn rows_line(&self, items: &[Action]) -> String {
        let mut out = String::new();
        for (index, action) in items.iter().enumerate() {
            if index > 0 {
                out.push_str(if items[index - 1].group() != action.group() { " || " } else { " | " });
            }
            out.push_str(&self.label(*action));
        }
        out
    }

    pub fn close(&mut self) {
        self.close_sub();
        self.open = false;
        self.mode = Mode::Menu;
        self.off.clear();
    }

    /// Пункт под точкой экрана.
    #[must_use]
    pub fn action_at(&self, x: i32, y: i32) -> Option<Action> {
        if self.is_editing() {
            return None;
        }
        if let Some((_, rect)) = self.sub2_layer().filter(|(_, rect)| rect.contains(x, y)) {
            let layout = plan(self.ctx(), Rect::new(0, 0, rect.w, rect.h), &self.sub2_items);
            return layout.rows.iter().find(|slot| slot.rect.contains(x - rect.x, y - rect.y)).map(|slot| slot.action);
        }
        if self.sub_parent.is_some() && self.sub_rect.contains(x, y) {
            let local = (x - self.sub_rect.x, y - self.sub_rect.y);
            let layout = plan(self.ctx(), Rect::new(0, 0, self.sub_rect.w, self.sub_rect.h), &self.sub_items);
            return layout.rows.iter().find(|slot| slot.rect.contains(local.0, local.1)).map(|slot| slot.action);
        }
        if !self.rect.contains(x, y) {
            return None;
        }
        let local = (x - self.rect.x, y - self.rect.y);
        let ctx = self.ctx();
        let layout = plan(ctx, self.card(), &self.items);
        let slot = layout.rows.iter().find(|slot| slot.rect.contains(local.0, local.1))?;
        Some(match slot.action {
            Action::Window(number) if cross_rect(ctx, slot.rect).contains(local.0, local.1) => Action::CloseWindow(number),
            action => action,
        })
    }

    /// Карточка — вся поверхность целиком.
    ///
    /// Отдельный метод, а не `Rect::new(0, 0, w, h)` по месту: раскладку
    /// спрашивают из трёх мест, и «где начинается карточка» обязано быть одним
    /// ответом.
    fn card(&self) -> Rect {
        Rect::new(0, 0, self.rect.w, self.rect.h)
    }


    /// Подогнать карточку под новую высоту, не дав ей выехать вниз.
    ///
    /// Меню открылось у нижнего края и стало ниже — оно обязано остаться там,
    /// где стояло; стало выше — обязано подняться, а не уехать под панель.
    fn fit(&mut self, height: u32) {
        let before = self.rect.h;
        self.rect.h = height.min(self.surface.height());
        if self.rect.h > before {
            let limit = self.area.bottom() - self.rect.h as i32;
            self.rect.y = self.rect.y.min(limit.max(self.area.y));
        }
    }

    /// Разобрать клавишу, пока меню открыто.
    pub fn handle_key(&mut self, event: KeyEvent) -> Reply {
        if !event.pressed {
            return Reply::Ignored;
        }
        match &mut self.mode {
            Mode::Menu => self.menu_key(event.code),
        }
    }

    fn menu_key(&mut self, code: KeyCode) -> Reply {
        // The second level (25.11): «CRC SHA ▸», «Открыть архив ▸».
        if self.sub2_focus && self.sub2_parent.is_some() {
            let count = self.sub2_items.len().max(1);
            return match code {
                KeyCode::Up => {
                    self.sub2_selected = if self.sub2_selected >= count { count - 1 } else { (self.sub2_selected + count - 1) % count };
                    self.redraw_sub2();
                    Reply::Handled
                }
                KeyCode::Down => {
                    self.sub2_selected = if self.sub2_selected >= count { 0 } else { (self.sub2_selected + 1) % count };
                    self.redraw_sub2();
                    Reply::Handled
                }
                KeyCode::Enter => match self.sub2_items.get(self.sub2_selected).copied() {
                    Some(action) => Reply::Run(action),
                    None => Reply::Handled,
                },
                KeyCode::Left | KeyCode::Escape => {
                    self.close_sub2();
                    self.redraw_sub();
                    Reply::Handled
                }
                _ => Reply::Ignored,
            };
        }
        if self.sub_focus && self.sub_parent.is_some() {
            if let (KeyCode::Right | KeyCode::Enter, Some(Action::Submenu(_))) = (code, self.sub_items.get(self.sub_selected).copied()) {
                let row = self.sub_selected;
                self.open_sub2(row);
                self.sub2_focus = true;
                self.sub2_selected = 0;
                self.redraw_sub2();
                return Reply::Handled;
            }
            let count = self.sub_items.len().max(1);
            return match code {
                KeyCode::Up => {
                    self.sub_selected = if self.sub_selected >= count { count - 1 } else { (self.sub_selected + count - 1) % count };
                    self.redraw_sub();
                    Reply::Handled
                }
                KeyCode::Down => {
                    self.sub_selected = if self.sub_selected >= count { 0 } else { (self.sub_selected + 1) % count };
                    self.redraw_sub();
                    Reply::Handled
                }
                KeyCode::Enter => match self.sub_items.get(self.sub_selected).copied() {
                    Some(action) if self.is_enabled(action) => Reply::Run(action),
                    _ => Reply::Handled,
                },
                KeyCode::Left | KeyCode::Escape => {
                    self.close_sub();
                    self.redraw();
                    Reply::Handled
                }
                _ => Reply::Ignored,
            };
        }
        // Подменю — стрелкой вправо или Enter: войти в него.
        if let (KeyCode::Right | KeyCode::Enter, Some(Action::Submenu(_))) = (code, self.items.get(self.selected).copied()) {
            self.open_sub(self.selected);
            self.sub_focus = true;
            self.sub_selected = 0;
            self.redraw_sub();
            return Reply::Handled;
        }
        match code {
            // Подсветки может не быть вовсе — указатель ушёл с карточки
            // ([`Self::select_none`]); тогда стрелки начинают с края.
            KeyCode::Up => {
                let count = self.items.len().max(1);
                self.selected = if self.selected >= count { count - 1 } else { (self.selected + count - 1) % count };
                self.redraw();
                Reply::Handled
            }
            KeyCode::Down => {
                let count = self.items.len().max(1);
                self.selected = if self.selected >= count { 0 } else { (self.selected + 1) % count };
                self.redraw();
                Reply::Handled
            }
            KeyCode::Enter => match self.items.get(self.selected).copied() {
                Some(action) if self.is_enabled(action) => Reply::Run(action),
                Some(_) => Reply::Handled,
                None => Reply::Close,
            },
            KeyCode::Escape => Reply::Close,
            _ => Reply::Ignored,
        }
    }

    /// Поставить выделение на пункт под указателем.
    pub fn select_action(&mut self, action: Action) {
        // A row of the second level (25.11): lit there; its parents stay lit.
        if self.sub2_parent.is_some() {
            if let Some(index) = self.sub2_items.iter().position(|item| *item == action) {
                self.stray = None;
                if index != self.sub2_selected {
                    self.sub2_selected = index;
                    self.redraw_sub2();
                }
                if let Some(parent) = self.sub2_parent.filter(|parent| *parent != self.sub_selected) {
                    self.sub_selected = parent;
                    self.redraw_sub();
                }
                return;
            }
        }
        // Пункт подменю — подсветить там; карточка остаётся как есть.
        if self.sub_parent.is_some() {
            if let Some(index) = self.sub_items.iter().position(|item| *item == action) {
                self.stray = None;
                if index != self.sub_selected {
                    self.sub_selected = index;
                    self.redraw_sub();
                }
                // 25.11: a row with its own submenu opens it; another row of
                // this submenu closes the one that was open.
                if matches!(action, Action::Submenu(_)) {
                    self.open_sub2(index);
                } else {
                    self.close_sub2();
                }
                // В карточке подсвечен пункт этого подменю, а не тот, над
                // которым указатель прошёл по дороге.
                if let Some(parent) = self.sub_parent.filter(|parent| *parent != self.selected) {
                    self.selected = parent;
                    self.redraw();
                }
                return;
            }
        }
        // Указатель на пункте с подменю открывает его. На обычном пункте
        // подменю не закрывается сразу: по дороге к нему указатель проходит
        // над соседними строками; задержался на строке — закроется
        // ([`ContextMenu::hover_tick`], 25.11, как в Windows).
        if let Some(index) = self.items.iter().position(|item| *item == action) {
            if matches!(action, Action::Submenu(_)) {
                self.open_sub(index);
                self.stray = None;
            } else if self.sub_parent.is_some() && self.stray.map(|(row, _)| row) != Some(index) {
                self.stray = Some((index, crate::time::uptime_ms()));
            }
        }
        let (row, cross) = match action {
            Action::CloseWindow(number) => (Action::Window(number), true),
            other => (other, false),
        };
        if let Some(index) = self.items.iter().position(|item| *item == row) {
            if index != self.selected || cross != self.cross {
                self.selected = index;
                self.cross = cross;
                self.redraw();
            }
        }
    }

    /// Убрать подсветку: указатель ушёл с карточки.
    pub fn select_none(&mut self) {
        if self.sub2_selected != usize::MAX && self.sub2_parent.is_some() {
            self.sub2_selected = usize::MAX;
            self.redraw_sub2();
        }
        if self.sub_selected != usize::MAX && self.sub_parent.is_some() && self.sub2_parent.is_none() {
            self.sub_selected = usize::MAX;
            self.redraw_sub();
        }
        if self.selected != usize::MAX {
            self.selected = usize::MAX;
            self.cross = false;
            self.redraw();
        }
    }

    /// Перерисовать меню под текущую тему.
    ///
    /// У меню своя поверхность, и цвета в неё уже вписаны: смена темы не
    /// перекрашивает нарисованное, её надо нарисовать заново. Закрытое меню
    /// изменившимся не помечается — его на экране нет, и просить композитор
    /// перерисовать место, где его нет, значит тратить кадр впустую.
    pub fn restyle(&mut self) {
        self.redraw();
        if self.sub_parent.is_some() {
            self.redraw_sub();
        }
        if self.sub2_parent.is_some() {
            self.redraw_sub2();
        }
        if !self.open {
            self.damage = Rect::EMPTY;
        }
    }

    /// Показать ответ действия, не закрывая меню.
    pub fn set_note(&mut self, note: impl Into<String>) {
        self.note = Some(note.into());
        self.mode = Mode::Menu;
        let full = height_for(self.ctx(), &self.items);
        self.fit(full);
        self.redraw();
    }

    fn redraw(&mut self) {
        let ctx = self.ctx();
        let p = ctx.palette;
        let bounds = Rect::new(0, 0, self.surface.width(), self.rect.h);
        let card = self.card();

        // Внутренности карточки лежат на стекле, а не на обоях: сведи их поверх
        // обоев — и строка под указателем окажется на полтона мимо той
        // подложки, на которой она нарисована.
        // Своя подложка — цвет окна, а не обоев под стеклом (Роман, 24.10:
        // меню сливалось со столом), и скругление меньше, как у меню
        // Windows 11.
        // 25.11 (Roman, Windows 11 menus): not the window colour either —
        // the menu tone, a raised step off it (`theme::menu_bg`).
        let glass = theme::menu_bg();
        let inner = ctx.on(glass);
        let radius = ctx.px(MENU_RADIUS);
        let layout = plan(ctx, card, &self.items);

        {
            let s = &mut self.surface;
            // Заливка идёт по всей поверхности, а не по скруглённой фигуре:
            // углы срезает композитор, а точки, оставшиеся от прошлой
            // отрисовки, просвечивали бы сквозь его сглаживание.
            s.fill(bounds, glass);
            if theme::is_classic() {
                // Классика (22.11): меню Windows 98 — серая карточка с кромкой.
                mini_ui::classic::raised(s, card, mini_ui::classic::unit(ctx.scale));
            } else {
                draw::rounded_stroke(s, card, radius, p.line3.color, p.line3.alpha);
                draw::crown(s, card, radius, p.crown.color, p.crown.alpha);
            }
        }

        match &self.mode {
            Mode::Menu => {
                // Без подсветки под указателем — подсвечен пункт, чьё подменю
                // открыто.
                let selected = if self.selected < self.items.len() { self.selected } else { self.sub_parent.unwrap_or(usize::MAX) };
                let labels: Vec<String> = self.items.iter().map(|action| self.label(*action)).collect();
                let enabled: Vec<bool> = self.items.iter().map(|action| self.is_enabled(*action)).collect();
                let glyphs: Vec<Option<Icon>> = self.items.iter().map(|action| self.icon_of(*action)).collect();
                let s = &mut self.surface;
                draw_lines(inner, s, card, &layout.lines);
                for (index, slot) in layout.rows.iter().enumerate() {
                    draw_row(inner, s, slot, &labels[index], glyphs[index], index == selected, enabled[index]);
                    if matches!(slot.action, Action::Window(_)) {
                        draw_cross(inner, s, slot.rect, index == selected, index == selected && self.cross);
                    }
                }
            }
        }

        if let Some(note) = &self.note {
            let s = &mut self.surface;
            paint::text_clipped(
                inner,
                s,
                Role::Caption,
                layout.note.x,
                layout.note.y,
                layout.note.w,
                note,
                p.ink4,
            );
        }

        self.damage = bounds;
    }

    #[must_use]
    pub const fn surface(&self) -> &Surface {
        &self.surface
    }

    pub fn take_damage(&mut self) -> Rect {
        core::mem::replace(&mut self.damage, Rect::EMPTY)
    }
}

/// Одна строка меню и место, которое она занимает.
struct Slot {
    action: Action,
    rect: Rect,
}

/// Где что лежит в карточке.
struct Plan {
    rows: Vec<Slot>,
    /// Высоты, на которых идут черты между группами.
    lines: Vec<i32>,
    /// Место под ответ действия внизу карточки.
    note: Rect,
}

/// Разложить пункты по карточке.
///
/// Одна функция на отрисовку и на поиск пункта под указателем — см. заголовок
/// модуля.
fn plan(ctx: Ctx, card: Rect, items: &[Action]) -> Plan {
    let pad = ctx.px(CARD_PAD);
    let row_h = ctx.px(ROW_H);
    let gap = ctx.px(ROW_GAP);
    let sep = ctx.px(SEP_PAD * 2) + 1;
    let mut y = card.y + pad as i32;
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    let mut previous: Option<Action> = None;

    for action in items {
        if previous.is_some_and(|before| before.group() != action.group()) {
            lines.push(y + ctx.px(SEP_PAD) as i32);
            y += sep as i32;
        }
        rows.push(Slot {
            action: *action,
            rect: Rect::new(
                card.x + pad as i32,
                y,
                card.w.saturating_sub(pad * 2),
                row_h,
            ),
        });
        y += (row_h + gap) as i32;
        previous = Some(*action);
    }

    let note_pad = ctx.px(CARD_PAD + ROW_PAD);
    let note = Rect::new(
        card.x + note_pad as i32,
        y + ctx.px(4) as i32,
        card.w.saturating_sub(note_pad * 2),
        u32::from(ctx.face(Role::Caption).line),
    );
    Plan { rows, lines, note }
}

/// Высота поверхности, нужная меню с такими пунктами.
///
/// Считается по той же раскладке, что и рисуется: разойдись формулы — и
/// последний пункт оказался бы за нижним краем поверхности, то есть невидимым и
/// недостижимым мышью.
fn height_for(ctx: Ctx, items: &[Action]) -> u32 {
    let card = Rect::new(0, 0, 0, 0);
    let layout = plan(ctx, card, items);
    let bottom = layout.note.bottom() + ctx.px(CARD_PAD) as i32;
    bottom.max(0) as u32
}

/// Высота карточки без строки ответа внизу: пока ответа нет, пустая полоса
/// под пунктами выглядела бы недорисованной (24.10).
fn rows_height(ctx: Ctx, items: &[Action]) -> u32 {
    let layout = plan(ctx, Rect::new(0, 0, 0, 0), items);
    let last = layout.rows.last().map_or(0, |slot| slot.rect.bottom());
    (last + ctx.px(CARD_PAD) as i32).max(0) as u32
}

/// Ширина места под крестик в строке окна.
const CROSS: u32 = 28;

/// Где в строке окна крестик «закрыть».
fn cross_rect(ctx: Ctx, row: Rect) -> Rect {
    let side = ctx.px(CROSS);
    Rect::new(row.right() - side as i32, row.y, side, row.h)
}

/// Крестик «закрыть» в строке окна: виден у строки под указателем, на самом
/// крестике — красной плашкой, как у кнопки закрытия окна.
fn draw_cross(ctx: Ctx, s: &mut Surface, row: Rect, shown: bool, hot: bool) {
    if !shown {
        return;
    }
    let p = ctx.palette;
    let zone = cross_rect(ctx, row);
    let pad = ctx.px(3);
    let chip = Rect::new(zone.x + pad as i32, zone.y + pad as i32, zone.w - pad * 2, zone.h - pad * 2);
    let ink = if hot {
        draw::rounded(s, chip, ctx.px(theme::R_CHIP), ctx.flat(p.badbg), 255);
        p.bad_ink
    } else {
        paint::row_ink(ctx, RowState::Selected)
    };
    let icon = ctx.px(12);
    glyphicon::draw(
        s,
        Icon::Close,
        chip.x + (chip.w as i32 - icon as i32) / 2,
        chip.y + (chip.h as i32 - icon as i32) / 2,
        icon,
        ink,
        255,
    );
}

/// Черты между группами — от края пункта до края пункта.
fn draw_lines(ctx: Ctx, s: &mut Surface, card: Rect, lines: &[i32]) {
    let inset = ctx.px(CARD_PAD + ROW_PAD_L);
    for y in lines {
        if theme::is_classic() {
            let t = mini_ui::classic::unit(ctx.scale);
            mini_ui::classic::groove_h(s, card.x + ctx.px(3) as i32, *y, card.w.saturating_sub(ctx.px(6)), t);
        } else {
            paint::separator(ctx, s, card.x + inset as i32, *y, card.w.saturating_sub(inset * 2));
        }
    }
}

/// Нарисовать строку меню (макет 07–12): значок 16, подпись, справа —
/// сочетание клавиш серым или стрелка подменю. Подсветка — плоская, как
/// `--hov` макета; погашенный пункт — серый и без подсветки.
fn draw_row(ctx: Ctx, s: &mut Surface, slot: &Slot, label: &str, icon_glyph: Option<Icon>, selected: bool, enabled: bool) {
    let p = ctx.palette;
    let lit = selected && enabled;
    let classic = theme::is_classic();
    if selected {
        // 25.11: the shared menu plate (neutral, accent pill; a disabled
        // item gets the plate without the pill). Classic (22.11): navy.
        mini_ui::kit::menu_highlight(ctx, s, slot.rect, enabled);
    }
    let ink = if !enabled {
        if classic { theme::win98::SHADE } else { p.ink6 }
    } else if lit && classic {
        Color::rgb(0xFF, 0xFF, 0xFF)
    } else if lit {
        p.ink
    } else {
        p.ink2
    };

    let pad_l = ctx.px(ROW_PAD_L);
    let pad_r = ctx.px(ROW_PAD_R);
    let icon = ctx.px(ICON);
    if let Some(line) = slot.action.line_icon() {
        iconset::draw(s, line, slot.rect.x + pad_l as i32, slot.rect.y + (slot.rect.h as i32 - icon as i32) / 2, icon, ink, 255);
    } else if let Some(glyph) = icon_glyph {
        glyphicon::draw(s, glyph, slot.rect.x + pad_l as i32, slot.rect.y + (slot.rect.h as i32 - icon as i32) / 2, icon, ink, 255);
    }
    // Справа: сочетание или стрелка подменю.
    let mut right = if matches!(slot.action, Action::Window(_)) { cross_rect(ctx, slot.rect).x } else { slot.rect.right() - pad_r as i32 };
    if let Some(keys) = slot.action.keys() {
        let face = ctx.face(Role::Caption);
        let width = face.width(keys);
        let kx = right - width as i32;
        paint::text_clipped(ctx, s, Role::Caption, kx, paint::baseline(ctx, Role::Caption, slot.rect), width, keys, p.ink4);
        right = kx - ctx.px(KEYS_GAP) as i32 + ctx.px(8) as i32;
    } else if matches!(slot.action, Action::Submenu(_)) {
        let arrow = ctx.px(12);
        glyphicon::draw(s, Icon::ChevronRight, right - arrow as i32, slot.rect.y + (slot.rect.h as i32 - arrow as i32) / 2, arrow, p.ink4, 255);
        right -= ctx.px(ARROW) as i32;
    }
    // Отступ подписи один и тот же со значком и без него: строка без картинки,
    // подтянутая к краю, ломает колонку подписей.
    let x = slot.rect.x + (pad_l + icon + ctx.px(ICON_GAP)) as i32;
    // The default item (what a double click does) is bold, as in Windows.
    let role = if slot.action.is_default() { Role::Title } else { Role::Body };
    paint::text_clipped(ctx, s, role, x, paint::baseline(ctx, role, slot.rect), (right - x).max(0) as u32, label, ink);
}

/// Каталог стола — там появляется всё, что создаётся его меню.
///
/// `~/Desktop` у того, кто вошёл, а если имени нет — `/root/Desktop`. Каталог
/// создаётся при первой надобности: требовать, чтобы установщик завёл его
/// заранее, значит получить систему, где меню не работает на всех машинах,
/// поставленных раньше.
pub fn desktop_dir() -> String {
    alloc::format!("{}/Desktop", home_dir())
}

/// Домашний каталог того, кто вошёл, — `/root`, если имени нет.
#[must_use]
pub fn home_dir() -> String {
    crate::user::session::with_name(|name| {
        if name.is_empty() || name == "root" {
            "/root".to_string()
        } else {
            alloc::format!("/home/{name}")
        }
    })
}

/// Создать в каталоге стола каталог или пустой файл с незанятым именем.
///
/// Возвращает имя того, что получилось, либо объяснение отказа. Имя
/// подбирается с номером в скобках, как в Windows, — «Новая папка», «Новая
/// папка (2)» и так далее: молча писать поверх уже существующего нельзя, а
/// имя человек сразу правит на месте подписи.
pub fn create_entry(directory: bool) -> Result<String, String> {
    let base = desktop_dir();
    ensure_dir(&base)?;

    let (stem, extension) = if directory { ("Новая папка", "") } else { ("Новый текстовый документ", ".txt") };
    for attempt in 1..=256u32 {
        let name = if attempt == 1 {
            alloc::format!("{stem}{extension}")
        } else {
            alloc::format!("{stem} ({attempt}){extension}")
        };
        let path = alloc::format!("{base}/{name}");
        if exists(&path) {
            continue;
        }
        let done = if directory {
            crate::fs::mkdir_as(crate::user::session::credentials(), &path, 0o755)
        } else {
            crate::fs::create_as(crate::user::session::credentials(), &path, 0o644)
                .map(|r| r.map(|_| ()))
        };
        return match done {
            Some(Ok(())) => Ok(name),
            Some(Err(err)) => Err(alloc::format!("{err}")),
            None => Err("no filesystem is mounted".to_string()),
        };
    }
    Err("too many entries with that name".to_string())
}

/// Переименовать запись каталога стола. Возвращает её **новый путь**.
///
/// Новое имя — именно имя, а не путь: каталог берётся у прежнего пути, и увести
/// файл в чужой каталог набором «../» здесь нельзя. Проверка занятости идёт до
/// переименования: `rename` в ext2 перезаписал бы чужую запись молча, а на
/// рабочем столе это выглядело бы как исчезнувший файл.
///
/// Путь возвращается целиком, а не одно имя, потому что зовущему он нужен: по
/// нему стол снова находит значок после перечитывания каталога. Собирать его
/// заново на стороне вызывающего значило бы иметь две склейки пути, которые
/// однажды разойдутся.
pub fn rename_entry(path: &str, new_name: &str) -> Result<String, String> {
    let name = new_name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err("that is not a name".to_string());
    }
    let parent = match path.rfind('/') {
        Some(0) | None => String::new(),
        Some(index) => path[..index].to_string(),
    };
    let target = alloc::format!("{parent}/{name}");
    if target == path {
        return Ok(target);
    }
    if exists(&target) {
        return Err(alloc::format!("{name} already exists"));
    }
    match crate::fs::rename_as(crate::user::session::credentials(), path, &target) {
        Some(Ok(())) => Ok(target),
        Some(Err(err)) => Err(alloc::format!("{err}")),
        None => Err("no filesystem is mounted".to_string()),
    }
}

/// Имя в конце пути.
#[must_use]
pub fn base_name(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) => &path[index + 1..],
        None => path,
    }
}

/// Есть ли уже что-нибудь по этому пути.
fn exists(path: &str) -> bool {
    crate::fs::resolve_as(crate::user::session::credentials(), path, Access::NONE)
        .is_some_and(|result| result.is_ok())
}

/// Каталог стола существует — создать вместе с родителями, если его нет.
///
/// Родителей приходится создавать своими руками: у живого носителя корень —
/// образ initrd, в котором нет ни `/root`, ни `/home`, и создание одного лишь
/// последнего звена кончалось отказом «нет такого файла» — верным по сути и
/// бесполезным для человека, который просто нажал «создать папку».
pub(crate) fn ensure_dir(path: &str) -> Result<(), String> {
    let mut built = String::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        built.push('/');
        built.push_str(part);
        if exists(&built) {
            continue;
        }
        match crate::fs::mkdir_as(crate::user::session::credentials(), &built, 0o755) {
            Some(Ok(())) => {}
            // Живой носитель — это образ initrd в FAT, где каталогов не
            // заводят вовсе. Сказать об этом словами человека дешевле, чем
            // оставить ему «operation not supported by this filesystem»:
            // ошибка верная, а делать с ней нечего, пока система не поставлена
            // на диск.
            Some(Err(crate::vfs::VfsError::Unsupported)) => {
                return Err("the live system cannot store files; install it first".to_string());
            }
            Some(Err(err)) => return Err(alloc::format!("{built}: {err}")),
            None => return Err("no filesystem is mounted".to_string()),
        }
    }
    Ok(())
}
