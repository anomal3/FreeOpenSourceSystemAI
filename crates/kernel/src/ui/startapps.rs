//! Манифест программ «Пуска» (20.11.2026).
//!
//! До этого «Пуск» знал программы по двум местам: окна стола — строками в
//! `Menu::new`, программы из `/bin` — таблицей `PROGRAMS` в `panel.rs`, а
//! панель, рабочий стол и «Параметры» спрашивали подписи и значки каждый
//! своим путём. Новая программа требовала правки во всех. Теперь всё, что
//! «Пуск» показывает, кроме пакетов, — строка здесь: ключ, подпись, папка,
//! значок и чем запускать. Пакеты (`/var/lib/pkg`) приходят своим манифестом и
//! ключом `pkg:имя`.
//!
//! Папка — тоже строка манифеста, а не свойство программы: «Системные
//! утилиты» и «SDK C#» закрепляются, открепляются и стоят в списке «Все
//! программы» как одна строка, раскрывающая своё содержимое.

use mini_ui::glyphicon::Icon;

use super::window::App;

/// Чем запускается строка.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Launch {
    /// Окно, которое открывает сам стол.
    App(App),
    /// Программа из `/bin` и хвост её команды (сборка для `dotnet`).
    Program(&'static str, &'static str),
}

/// Программа в манифесте.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    /// Ключ — по нему строка закрепляется (`start_pins=`, `taskbar_pins=`).
    pub key: &'static str,
    pub caption: &'static str,
    pub about: &'static str,
    /// Папка (ключ из [`FOLDERS`]) или пусто — строка верхнего уровня.
    pub folder: &'static str,
    /// Значок макета (`assets/icons/app`), если есть.
    pub art: &'static str,
    /// Значок набора — когда значка макета нет.
    pub icon: Icon,
    pub launch: Launch,
    /// Файл, без которого строка не показывается (сборка примера). Пусто —
    /// хватает самой программы в `/bin`.
    pub needs: &'static str,
    /// Ключ группы окон на панели задач: по нему закреплённая кнопка
    /// узнаёт открытое окно своей программы.
    pub group: &'static str,
}

/// Папка «Пуска».
#[derive(Debug, PartialEq, Eq)]
pub struct Folder {
    pub key: &'static str,
    pub caption: &'static str,
    pub about: &'static str,
}

/// Папка программ Windows (21.11): ярлыки из префиксов Wine/Proton
/// (`ui::winapps`) встают сюда, пока человек не перенесёт их сам.
pub const WINDOWS_FOLDER: &str = "folder:windows";

pub static FOLDERS: [Folder; 4] = [
    Folder { key: WINDOWS_FOLDER, caption: "Программы Windows", about: "поставленные в Wine и Proton" },
    Folder { key: "folder:utils", caption: "Стандартные программы", about: "калькулятор, блокнот и другие" },
    Folder { key: "folder:sdk", caption: "SDK C#", about: "примеры WinForms и .NET" },
    // 23.12, `docs/UX_STRUCTURE.md`: девять вещей, за которыми лезут, когда
    // что-то не так. Остальные инструменты - в «Панели управления» и в поиске.
    Folder { key: "folder:admin", caption: "Служебные", about: "диспетчеры, реестр, журнал, панель управления" },
];

/// «Папка» строк, которых нет в списке: их находит поиск «Пуска» и открывает
/// «Панель управления» (23.12) - второй папки с инструментами не нужно.
pub const SEARCH_ONLY: &str = "search";

/// Всё, что ставит в «Пуск» сама система. Порядок — порядок клавиатурного
/// обхода: первые четыре строки («Терминал», «Параметры», «О системе»,
/// «Файлы») стоят на своих местах с фазы С3 — на них считают нажатия
/// сценарии стенда.
pub static ENTRIES: [Entry; 26] = [
    Entry {
        key: "terminal",
        caption: "Терминал",
        about: "командная строка",
        folder: "folder:admin",
        art: "terminal",
        icon: Icon::Terminal,
        launch: Launch::App(App::Terminal),
        needs: "",
        group: "Terminal",
    },
    Entry {
        key: "settings",
        caption: "Параметры",
        about: "система, экран, панель задач",
        folder: "",
        art: "settings",
        icon: Icon::Settings,
        launch: Launch::App(App::Settings),
        needs: "",
        group: "Settings",
    },
    Entry {
        key: "about",
        caption: "О системе",
        about: "версия и сведения",
        folder: "",
        art: "about",
        icon: Icon::Info,
        launch: Launch::App(App::About),
        needs: "",
        group: "About",
    },
    Entry {
        key: "files",
        caption: "Файлы",
        about: "папки и файлы на дисках",
        folder: "",
        art: "files",
        icon: Icon::Folder,
        launch: Launch::Program("files", ""),
        needs: "",
        group: "/bin/files",
    },
    // Диспетчер задач, а не монитор системы (фаза С5): `sysmon` остался в
    // `/bin` ради стенда, но человеку нужен тот, из которого задачу снимают.
    Entry {
        key: "taskmgr",
        caption: "Диспетчер задач",
        about: "процессы, память и службы",
        folder: "folder:admin",
        art: "task-manager",
        icon: Icon::Chart,
        launch: Launch::Program("taskmgr", ""),
        needs: "",
        group: "/bin/taskmgr",
    },
    Entry {
        key: "devmgr",
        caption: "Диспетчер устройств",
        about: "устройства и их драйверы",
        folder: "folder:admin",
        art: "device-manager",
        icon: Icon::Devices,
        launch: Launch::Program("devmgr", ""),
        needs: "",
        group: "/bin/devmgr",
    },
    Entry {
        key: "notepad",
        caption: "Блокнот",
        about: "простой текстовый редактор",
        folder: "folder:utils",
        art: "notepad",
        icon: Icon::File,
        launch: Launch::Program("notepad", ""),
        needs: "",
        group: "/bin/notepad",
    },
    Entry {
        key: "calc",
        caption: "Калькулятор",
        about: "обычный калькулятор",
        folder: "folder:utils",
        art: "calculator",
        icon: Icon::Grid,
        launch: Launch::Program("calc", ""),
        needs: "",
        group: "/bin/calc",
    },
    // Витрина своей среды .NET (примеры Mono сняты 21.12). Строки нет, если
    // нет файла примера.
    Entry {
        key: "gallery",
        caption: "Примеры .NET",
        about: "формы WinForms своей среды",
        folder: "folder:sdk",
        art: "code-editor",
        icon: Icon::Grid,
        launch: Launch::Program("dotnet", "/usr/share/dotnet/samples/gallery.dll"),
        needs: "/usr/share/dotnet/samples/gallery.dll",
        group: "",
    },
    // Системные инструменты (фаза П1/П2, 20.11): в «Стандартные программы» —
    // то, что нужно каждому, в «Служебные» — остальное.
    Entry {
        key: "run",
        caption: "Выполнить",
        about: "открыть программу, папку или файл по имени (Win+R)",
        folder: "folder:admin",
        art: "",
        icon: Icon::Prompt,
        launch: Launch::Program("run", ""),
        needs: "",
        group: "/bin/run",
    },
    Entry {
        key: "charmap",
        caption: "Таблица символов",
        about: "знаки шрифтов системы, копирование",
        folder: "folder:utils",
        art: "",
        icon: Icon::Keyboard,
        launch: Launch::Program("charmap", ""),
        needs: "",
        group: "/bin/charmap",
    },
    Entry {
        key: "sysinfo",
        caption: "Сведения о системе",
        about: "процессор, память, устройства, диски, сеть",
        folder: "folder:utils",
        art: "",
        icon: Icon::Computer,
        launch: Launch::Program("sysinfo", ""),
        needs: "",
        group: "/bin/sysinfo",
    },
    // «Архиватор 7-Zip» (24.11): окно над `/bin/7zz`; строки нет без `7zz`.
    Entry {
        key: "archiver",
        caption: "Архиватор 7-Zip",
        about: "архивы 7z, zip, rar, tar, gz и другие",
        folder: "folder:utils",
        art: "",
        icon: Icon::Package,
        launch: Launch::Program("archiver", ""),
        needs: "/bin/7zz",
        group: "/bin/archiver",
    },
    // «Подключение к удалённому рабочему столу» (03.12): RDP-клиент, mstsc.
    Entry {
        key: "mstsc",
        caption: "Подключение к удалённому рабочему столу",
        about: "RDP: Windows 10/11 и Server, xrdp, другой FossAi",
        folder: "folder:utils",
        art: "",
        icon: Icon::Computer,
        launch: Launch::Program("mstsc", ""),
        needs: "",
        group: "/bin/mstsc",
    },
    // «Панель управления» (23.12, прежде «Администрирование» - ключ прежний,
    // по нему она закреплена у человека) — центр, из которого открывается всё
    // остальное (ещё кнопка у питания и Win+X).
    Entry {
        key: "admin",
        caption: "Панель управления",
        about: "все инструменты компьютера по категориям",
        folder: "folder:admin",
        art: "",
        icon: Icon::Settings,
        launch: Launch::Program("control", ""),
        needs: "",
        group: "/bin/control",
    },
    Entry {
        key: "compmgmt",
        caption: "Управление компьютером",
        about: "журнал, службы, устройства, диски, пользователи",
        folder: SEARCH_ONLY,
        art: "",
        icon: Icon::Computer,
        launch: Launch::Program("compmgmt", ""),
        needs: "",
        group: "/bin/compmgmt",
    },
    Entry {
        key: "eventlog",
        caption: "Журнал событий",
        about: "журнал загрузки и прошлого сбоя",
        folder: "folder:admin",
        art: "",
        icon: Icon::Log,
        launch: Launch::Program("eventlog", ""),
        needs: "",
        group: "/bin/eventlog",
    },
    Entry {
        key: "services",
        caption: "Службы",
        about: "службы системы: состояние, перезапуск",
        folder: SEARCH_ONLY,
        art: "",
        icon: Icon::Service,
        launch: Launch::Program("services", ""),
        needs: "",
        group: "/bin/services",
    },
    Entry {
        key: "cleanmgr",
        caption: "Очистка диска",
        about: "временные файлы, корзина, кэши",
        folder: SEARCH_ONLY,
        art: "",
        icon: Icon::Disk,
        launch: Launch::Program("cleanmgr", ""),
        needs: "",
        group: "/bin/cleanmgr",
    },
    Entry {
        key: "startup",
        caption: "Автозагрузка",
        about: "программы при входе и службы при запуске",
        folder: SEARCH_ONLY,
        art: "",
        icon: Icon::Power,
        launch: Launch::Program("startup", ""),
        needs: "",
        group: "/bin/startup",
    },
    Entry {
        key: "cfgedit",
        caption: "Редактор конфигурации",
        about: "файлы /etc с проверкой",
        folder: SEARCH_ONLY,
        art: "",
        icon: Icon::File,
        launch: Launch::Program("cfgedit", ""),
        needs: "",
        group: "/bin/cfgedit",
    },
    // Запись экрана (22.11) — последней в «Системных утилитах», чтобы не
    // сдвигать строки, на которые считают нажатия сценарии стенда.
    Entry {
        key: "screenrec",
        caption: "Запись экрана",
        about: "видео экрана в файл (Win+Alt+R)",
        folder: "folder:utils",
        art: "",
        icon: Icon::Camera,
        launch: Launch::Program("screenrec", ""),
        needs: "",
        group: "/bin/screenrec",
    },
    // «Фотографии» (24.11) — top level, as in Windows; last in the table so
    // the rows the bench counts stay where they were.
    Entry {
        key: "photos",
        caption: "Фотографии",
        about: "просмотр фото и картинок",
        folder: "",
        art: "doc-image",
        icon: Icon::Camera,
        launch: Launch::Program("photos", ""),
        needs: "",
        group: "/bin/photos",
    },
    // «Служебные» (23.12): в конце таблицы - порядок прежних строк не меняется.
    Entry {
        key: "appwiz",
        caption: "Программы и компоненты",
        about: "удаление программ",
        folder: "folder:admin",
        art: "packages",
        icon: Icon::Package,
        launch: Launch::Program("appwiz", ""),
        needs: "",
        group: "/bin/appwiz",
    },
    Entry {
        key: "regedit",
        caption: "Редактор реестра",
        about: "настройки программ и системы",
        folder: "folder:admin",
        art: "doc-config",
        icon: Icon::File,
        launch: Launch::Program("regedit", ""),
        needs: "",
        group: "/bin/regedit",
    },
    Entry {
        key: "diskmgmt",
        caption: "Управление дисками",
        about: "разделы: создать, изменить, форматировать",
        folder: "folder:admin",
        art: "disk-manager",
        icon: Icon::Disk,
        launch: Launch::Program("compmgmt", "--page disks"),
        needs: "",
        group: "/bin/compmgmt",
    },
];

/// Закреплённое в «Пуске», пока человек ничего не менял.
/// Браузер OBSOS (`pkg:obsos`, 20.11: Роман — «браузер мне в сборку») стоит
/// плиткой и кнопкой панели, когда пакет установлен (на живой флешке — сам
/// с `\FREEOS\PKG\OBSOS.FPK`); без пакета ключ молча пропускается.
pub static DEFAULT_PINS: [&str; 8] = ["terminal", "settings", "about", "files", "pkg:obsos", "folder:utils", "folder:admin", "folder:sdk"];

/// Закреплённое на панели задач по умолчанию.
pub static DEFAULT_TASK_PINS: [&str; 4] = ["files", "pkg:obsos", "terminal", "settings"];

/// Строка манифеста по ключу.
#[must_use]
pub fn entry(key: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|entry| entry.key == key)
}

/// Папка по ключу.
#[must_use]
pub fn folder(key: &str) -> Option<&'static Folder> {
    FOLDERS.iter().find(|folder| folder.key == key)
}

/// Значок строки: картинка макета, если есть, иначе знак набора на плитке.
#[must_use]
pub fn art(entry: &Entry) -> super::appicon::Art {
    // Системные утилиты (20.11) — тем же значком, что их окна на панели.
    if let Launch::Program(program, "") = entry.launch {
        if let Some(art) = super::appicon::tool_art(program) {
            return art;
        }
    }
    // По имени, а не картинкой (22.11): тема значков меняется на ходу.
    match super::appicon::design(entry.art) {
        Some(_) => super::appicon::Art::Named(entry.art, entry.icon, mini_ui::paint::Tone::Accent),
        None => super::appicon::Art::glyph(entry.icon),
    }
}
