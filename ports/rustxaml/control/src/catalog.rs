// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Что есть в «Панели управления». Строка здесь - ссылка: сама панель ничего
//! не настраивает. Инструмент машины - программа из `/bin`; то, что человек
//! меняет для себя, живёт в «Параметрах», и ссылка ведёт на их страницу
//! (`docs/UX_STRUCTURE.md`, раздел 2). Чего в системе нет, того здесь нет.

/// Куда ведёт ссылка.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Go {
    /// Программа из `/bin` с аргументами. Нет файла - нет и строки.
    Prog(&'static str),
    /// Страница «Параметров».
    Page(&'static str),
    /// Окно стола: `terminal`, `about`, `deskicons`.
    Window(&'static str),
}

/// Ссылка-задача под пунктом: что человек хочет сделать.
pub struct Task {
    pub caption: &'static str,
    pub go: Go,
}

pub struct Item {
    pub caption: &'static str,
    pub hint: &'static str,
    /// Имя значка темы стола.
    pub icon: &'static str,
    pub go: Go,
    /// Ключи категорий; первая - своя (её имя видно в поиске).
    pub places: &'static [&'static str],
    /// Слова поиска сверх подписи: бытовые и имена Windows.
    pub keys: &'static str,
    pub tasks: &'static [Task],
}

pub struct Category {
    pub key: &'static str,
    pub caption: &'static str,
    pub icon: &'static str,
    /// Задачи карточки главной страницы.
    pub tasks: &'static [Task],
}

const fn task(caption: &'static str, go: Go) -> Task {
    Task { caption, go }
}

const fn item(caption: &'static str, hint: &'static str, icon: &'static str, go: Go, places: &'static [&'static str], keys: &'static str, tasks: &'static [Task]) -> Item {
    Item { caption, hint, icon, go, places, keys, tasks }
}

use Go::{Page, Prog, Window};

pub static CATEGORIES: [Category; 8] = [
    Category {
        key: "system",
        caption: "Система и безопасность",
        icon: "dlg-shield",
        tasks: &[
            task("Обновление системы", Page("update")),
            task("Журнал событий", Prog("eventlog")),
            task("Снять зависшую программу", Prog("taskmgr")),
            task("Освободить место на диске", Prog("cleanmgr")),
        ],
    },
    Category {
        key: "programs",
        caption: "Программы",
        icon: "packages",
        tasks: &[
            task("Удаление программы", Prog("appwiz")),
            task("Загружаемые программы", Page("components")),
            task("Программы по умолчанию", Page("defaultapps")),
        ],
    },
    Category {
        key: "network",
        caption: "Сеть и Интернет",
        icon: "network",
        tasks: &[
            task("Сетевые подключения", Prog("ncpa")),
            task("Проверка связи", Prog("admtools --page tools")),
            task("Закрыть или открыть порт", Prog("admtools --page firewall")),
        ],
    },
    Category {
        key: "accounts",
        caption: "Учётные записи",
        icon: "user",
        tasks: &[task("Добавить пользователя", Page("accounts")), task("Пароль и вход в систему", Page("accounts")), task("Экран блокировки", Page("lockscreen"))],
    },
    Category {
        key: "hardware",
        caption: "Оборудование и звук",
        icon: "device-manager",
        tasks: &[
            task("Диспетчер устройств", Prog("devmgr")),
            task("Управление дисками", Prog("compmgmt --page disks")),
            task("Громкость и микрофон", Page("sound")),
        ],
    },
    Category {
        key: "appearance",
        caption: "Оформление",
        icon: "display",
        tasks: &[
            task("Тема и цвета", Page("personal")),
            task("Фон рабочего стола", Page("wallpaper")),
            task("Панель задач и «Пуск»", Page("dock")),
        ],
    },
    Category {
        key: "clock",
        caption: "Часы и язык ввода",
        icon: "clock",
        tasks: &[task("Дата, время и часовой пояс", Page("time")), task("Раскладки клавиатуры", Page("keyboard"))],
    },
    Category {
        key: "access",
        caption: "Специальные возможности",
        icon: "search",
        tasks: &[task("Увеличить текст и значки", Page("display")), task("Отключить анимацию", Page("appearance"))],
    },
];

pub static ITEMS: &[Item] = &[
    // --- Система и безопасность ---
    item("Сведения о системе", "Процессор, память, устройства, версия", "sysinfo", Prog("sysinfo"), &["system"], "msinfo32 system information характеристики компьютера", &[]),
    item("Обновление системы", "Проверить и поставить обновления", "system-update", Page("update"), &["system"], "update windowsupdate обновить", &[]),
    item("Восстановление", "Вернуть прежнюю версию системы", "restore", Page("recovery"), &["system"], "recovery rollback откат сброс", &[]),
    item(
        "Диспетчер задач",
        "Что запущено и сколько занимает",
        "task-manager",
        Prog("taskmgr"),
        &["system"],
        "taskmgr processes процессы зависла память процессор resmon perfmon монитор ресурсов",
        &[task("Производительность", Prog("taskmgr --page performance")), task("Автозагрузка и службы", Prog("taskmgr --page startup"))],
    ),
    item(
        "Журнал событий",
        "Что происходило в системе, причины сбоев",
        "eventlog",
        Prog("eventlog"),
        &["system"],
        "eventvwr event viewer log dmesg ошибка сбой журнал",
        &[task("Отчёты об ошибках", Page("privacy"))],
    ),
    item("Службы", "Запустить, остановить, перезапустить", "services", Prog("services"), &["system"], "services.msc init daemons демон", &[]),
    item(
        "Управление компьютером",
        "Журнал, службы, устройства, диски и пользователи в одном окне",
        "compmgmt",
        Prog("compmgmt"),
        &["system"],
        "compmgmt.msc computer management mmc оснастка",
        &[],
    ),
    item("Очистка диска", "Временные файлы, корзина, кэш", "cleanmgr", Prog("cleanmgr"), &["system", "hardware"], "cleanmgr disk cleanup место мусор освободить", &[]),
    item("Редактор реестра", "Все сохранённые настройки программ и системы", "doc-config", Prog("regedit"), &["system"], "regedit registry hkcu hklm реестр", &[]),
    item("Редактор конфигурации", "Файлы настроек служб с проверкой", "cfgedit", Prog("cfgedit"), &["system"], "config etc cfgedit конфиг", &[]),
    item("Для разработчиков", "Режим разработчика, свои драйверы", "code-editor", Page("developers"), &["system"], "developer devmode ddk sdk", &[]),
    item("Терминал", "Командная строка", "terminal", Window("terminal"), &["system"], "terminal cmd powershell shell console консоль", &[]),
    // --- Программы ---
    item(
        "Программы и компоненты",
        "Удалить программу вместе со следами",
        "packages",
        Prog("appwiz"),
        &["programs"],
        "appwiz.cpl programs features uninstall удалить удаление деинсталляция",
        &[task("Удаление программы", Prog("appwiz")), task("Найти остатки удалённых", Prog("appwiz --leftovers"))],
    ),
    item("Загружаемые программы", "Proton, Chromium, OBS, VLC, .NET", "archiver", Page("components"), &["programs"], "components скачать установить proton chromium obs vlc dotnet браузер", &[]),
    item("Программы по умолчанию", "Чем открывать файлы каждого типа", "files", Page("defaultapps"), &["programs"], "default apps associations ассоциации открывать", &[]),
    item("Автозагрузка", "Что запускается при входе", "startup", Prog("taskmgr --page startup"), &["programs"], "msconfig startup autostart autorun автозапуск", &[]),
    item("Игры и Proton", "Папки игр Windows, журналы запуска", "windows-apps", Prog("admtools --page proton"), &["programs"], "games proton wine dxvk prefix игры windows", &[]),
    // --- Сеть ---
    item(
        "Сетевые подключения",
        "Адаптеры: включить, отключить, адрес, DNS",
        "network",
        Prog("ncpa"),
        &["network"],
        "ncpa.cpl network connections adapter ethernet ip dns dhcp адрес сеть интернет",
        &[task("Состояние сети", Page("network"))],
    ),
    item("Wi-Fi", "Подключиться к сети, известные сети", "wifi", Page("wifi"), &["network"], "wifi wireless wlan беспроводная вайфай", &[]),
    item("Проверка связи", "Отвечает ли узел, адрес по имени", "browser", Prog("admtools --page tools"), &["network"], "ping nslookup dns netstat пинг нет интернета", &[]),
    item("Порты и соединения", "Какая программа с кем связана", "system-monitor", Prog("taskmgr --page ports"), &["network"], "netstat tcp udp ports порт занят", &[]),
    item("Сетевой фильтр", "Кого пускать к этому компьютеру", "dlg-shield", Prog("admtools --page firewall"), &["network", "system"], "firewall wf.msc netfw ports брандмауэр файрвол порт", &[]),
    item(
        "Удалённый доступ",
        "Закладки RDP, SSH и SFTP",
        "place-network-folder",
        Prog("admtools --page remote"),
        &["network"],
        "remote ssh sftp rdp bookmarks удаленный",
        &[task("Разрешить вход на этот компьютер", Page("remote"))],
    ),
    item("Удалённый рабочий стол", "Экран другого компьютера в окне", "compmgmt", Prog("mstsc"), &["network"], "mstsc rdp remote desktop удаленный рабочий стол", &[]),
    item("Общий доступ", "Видимость этого компьютера в сети", "folder-user", Page("sharing"), &["network"], "sharing smb общие папки обнаружение", &[]),
    // --- Учётные записи ---
    item("Учётные записи", "Люди на этом компьютере, пароль, ПИН", "user", Page("accounts"), &["accounts"], "accounts users password netplwiz пользователь пароль добавить пин", &[task("Добавить пользователя", Page("accounts"))]),
    item("Пользователи и группы", "Подробный список с группами", "folder-user", Prog("compmgmt --page users"), &["accounts"], "lusrmgr.msc users groups passwd группы", &[]),
    item("Экран блокировки", "Свой фон, заставка", "lock", Page("lockscreen"), &["accounts", "appearance"], "lock screen screensaver заставка", &[]),
    // --- Оборудование ---
    item("Диспетчер устройств", "Устройства и их драйверы", "device-manager", Prog("devmgr"), &["hardware"], "devmgmt.msc device manager drivers драйвер", &[]),
    item("Управление дисками", "Разделы: создать, изменить, форматировать", "disk-manager", Prog("compmgmt --page disks"), &["hardware", "system"], "diskmgmt.msc disks volumes partitions раздел том форматировать", &[]),
    item("Видеокарта", "Модель, драйвер, мониторы", "display", Prog("compmgmt --page gpu"), &["hardware"], "gpu nvidia amd intel vulkan dxdiag video видео", &[]),
    item("Звук", "Громкость, выход, микрофон", "sound", Page("sound"), &["hardware"], "sound audio volume громкость микрофон колонки наушники", &[]),
    item("Экран", "Разрешение, масштаб, несколько мониторов", "display", Page("display"), &["hardware", "appearance", "access"], "display screen resolution scale monitor монитор разрешение масштаб крупный", &[]),
    item("Мышь и подключённые устройства", "Что подключено к компьютеру", "folder-tools", Page("devices"), &["hardware"], "mouse devices gamepad мышь геймпад", &[]),
    item("Клавиатура", "Раскладки, переключение, тачпад", "keyboard", Page("keyboard"), &["hardware", "clock"], "keyboard layout touchpad раскладка язык тачпад", &[]),
    item("USB и съёмные носители", "Флешки и что делать при подключении", "place-usb-stick", Page("usb"), &["hardware"], "usb autoplay removable флешка", &[]),
    item("Электропитание", "Когда гасить экран, кнопка питания", "battery", Page("power"), &["hardware"], "powercfg.cpl power sleep battery питание батарея", &[]),
    // --- Оформление ---
    item("Персонализация", "Тема и цвет", "settings", Page("personal"), &["appearance"], "personalization theme тема оформление", &[]),
    item("Фон рабочего стола", "Картинка или цвет", "doc-image", Page("wallpaper"), &["appearance"], "wallpaper background обои", &[]),
    item("Анимация и эффекты", "Движение окон, тени, прозрачность", "folder-pictures", Page("appearance"), &["appearance", "access"], "effects animations shadows reduce motion эффекты анимация", &[]),
    item(
        "Панель задач и «Пуск»",
        "Место панели, закреплённые программы",
        "folder-desktop",
        Page("dock"),
        &["appearance"],
        "taskbar dock start menu панель пуск",
        &[task("Меню «Пуск»", Page("start"))],
    ),
    item("Значки рабочего стола", "Какие показывать и как они выглядят", "place-this-pc", Window("deskicons"), &["appearance"], "desktop icons корзина этот компьютер", &[]),
    item("Параметры папок", "Скрытые файлы, расширения", "folder-open", Page("explorer"), &["appearance"], "folder options explorer проводник скрытые", &[]),
    item("Шрифты и символы", "Знаки каждого шрифта системы", "doc-font", Prog("charmap"), &["appearance"], "fonts ttf charmap шрифт", &[]),
    // --- Часы ---
    item("Дата и время", "Часы, часовой пояс", "clock", Page("time"), &["clock"], "timedate.cpl date time timezone ntp часы пояс", &[]),
];

pub fn category(key: &str) -> Option<usize> {
    CATEGORIES.iter().position(|c| c.key == key)
}

pub fn lower(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(|ch| if ch == 'ё' { 'е' } else { ch }).collect()
}

/// Все ли слова запроса есть в пункте; меньше - лучше: подпись, задачи,
/// ключевые слова, пояснение.
pub fn rank(item: &Item, query: &str) -> Option<u32> {
    let query = lower(query);
    let caption = lower(item.caption);
    let tasks = lower(&item.tasks.iter().map(|t| t.caption).collect::<Vec<_>>().join(" "));
    let keys = lower(item.keys);
    let hint = lower(item.hint);
    let mut total = 0;
    let mut any = false;
    for word in query.split_whitespace() {
        any = true;
        total += if caption.starts_with(word) {
            0
        } else if caption.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(word)) {
            1
        } else if keys.split_whitespace().any(|w| w == word) {
            2
        } else if tasks.contains(word) || keys.contains(word) {
            3
        } else if caption.contains(word) {
            4
        } else if hint.contains(word) {
            6
        } else {
            return None;
        };
    }
    any.then_some(total)
}
