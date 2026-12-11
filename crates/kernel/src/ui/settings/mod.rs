//! Окно «Параметры»: то, что человек настраивает, не набирая команд.
//!
//! # Почему это окно, а не набор команд оболочки
//!
//! Все разделы доступны и из терминала: версию печатает `about`, пакеты —
//! `pkg list`, обновление — `sysupdate`. Разница не в возможностях, а в том,
//! что человеку не приходится знать имена команд. Окно ничего не умеет сверх
//! того, что есть в системе, — и это осознанно: строка, за которой ничего не
//! стоит, — обещание, которого окно не выполнит. Поэтому разделы макета
//! Романа (фаза 69b) заполнены только тем, что действительно работает; чего
//! нет, того нет и в окне.
//!
//! # Как устроено с фазы 69b
//!
//! Слева — карточка сеанса, поле «Найти параметр» и тринадцать разделов с
//! цветными значками; справа — страница. Страница — это «герой» сверху
//! (карточка машины, образцы фона, круг обновления) и группы строк-карточек:
//! значок, подпись, пояснение, справа значение, переключатель, кнопка или
//! стрелка в подраздел. У подраздела над заголовком — хлебная крошка к
//! родителю. Содержимое прокручивается колесом и само едет за клавиатурным
//! фокусом.
//!
//! # Почему рисование и разбор щелчка — один проход
//!
//! Раскладка, посчитанная отдельно для отрисовки и отдельно для попадания,
//! расходится в первый же день. Поэтому окно проходится ровно один раз
//! ([`kit::Pass`]), и проход этот либо рисует, либо только запоминает, куда
//! можно нажать и в каком порядке по пунктам ходит клавиатура.

mod background;
mod displays;
mod kit;
mod pages;
// 03.12: «Wi-Fi», «Управление известными сетями», «Свойства оборудования».
mod wifi;
// 29.11: «Удалённый рабочий стол» (RDP, `/bin/rdpd`).
pub mod remote;
// 29.11: «Параметры входа» (ПИН, пароль), имя компьютера, диагностика.
mod signin;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::Cell;

use mini_ui::iconset::Fi;
use mini_ui::paint::{self, Ctx, Tone, Weight};
use mini_ui::theme;
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Surface};

use crate::input::KeyCode;
use crate::kprintln;

use kit::{Pass, Spot, line_h};

/// Страницы окна: тринадцать разделов бокового списка и их подразделы.
///
/// Открыт наружу ради трея и меню стола: «Параметры сети» обязаны открыть
/// окно сразу на сети.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Home,
    System,
    Display,
    /// «Звук» (29.11): громкость и звуки системы (`ui::sounds`).
    Sound,
    Power,
    Storage,
    About,
    /// «Удалённый рабочий стол» (29.11, RDP — `/bin/rdpd`).
    Remote,
    Devices,
    Keyboard,
    Usb,
    Network,
    /// «Параметры общего доступа» (24.11): network discovery, sharing.
    Sharing,
    /// «Wi-Fi» (03.12): the switch, networks around, joining.
    Wifi,
    /// «Управление известными сетями» (03.12).
    WifiKnown,
    /// «Свойства оборудования» of Wi-Fi (03.12): the connection and the adapter.
    WifiProps,
    Personal,
    Wallpaper,
    Colors,
    /// «Оформление» (20.11): наборы «Современный»/«Простой» и эффекты.
    Appearance,
    /// «Экран блокировки» (24.11): свой фон и заставка.
    LockScreen,
    Dock,
    /// «Пуск» (20.11): ширина, разделы, закреплённые.
    Start,
    Explorer,
    Apps,
    Packages,
    Services,
    /// Программы по умолчанию (02.11, макет 16): какой открывать типы файлов.
    DefaultApps,
    Accounts,
    Time,
    Privacy,
    Update,
    Recovery,
}

/// Боковой список — порядок макета. «Сеть» в макете не было (там нет
/// сетевых настроек вовсе); в системе она есть, и стоит сразу за
/// устройствами, как «Сеть и Интернет» в Windows.
const NAV: [Section; 13] = [
    Section::Home,
    Section::System,
    Section::Devices,
    Section::Network,
    Section::Personal,
    Section::Dock,
    Section::Explorer,
    Section::Apps,
    Section::Accounts,
    Section::Time,
    Section::Privacy,
    Section::Update,
    Section::Recovery,
];

/// Все страницы — для поиска.
const ALL: [Section; 33] = [
    Section::Home,
    Section::System,
    Section::Display,
    Section::Sound,
    Section::Power,
    Section::Storage,
    Section::About,
    Section::Remote,
    Section::Devices,
    Section::Keyboard,
    Section::Usb,
    Section::Network,
    Section::Sharing,
    Section::Wifi,
    Section::WifiKnown,
    Section::WifiProps,
    Section::Personal,
    Section::Wallpaper,
    Section::Colors,
    Section::Appearance,
    Section::LockScreen,
    Section::Dock,
    Section::Start,
    Section::Explorer,
    Section::Apps,
    Section::Packages,
    Section::Services,
    Section::DefaultApps,
    Section::Accounts,
    Section::Time,
    Section::Privacy,
    Section::Update,
    Section::Recovery,
];

impl Section {
    /// Имя в боковом списке и в журнале.
    pub const fn title(self) -> &'static str {
        match self {
            Section::Home => "Главная",
            Section::System => "Система",
            Section::Display => "Дисплей",
            Section::Sound => "Звук",
            Section::Power => "Питание",
            Section::Storage => "Хранилище",
            Section::About => "О системе",
            Section::Remote => "Удалённый рабочий стол",
            Section::Devices => "Устройства",
            Section::Keyboard => "Клавиатура",
            Section::Usb => "USB-устройства",
            Section::Network => "Сеть",
            Section::Sharing => "Параметры общего доступа",
            Section::Wifi => "Wi-Fi",
            Section::WifiKnown => "Управление известными сетями",
            Section::WifiProps => "Свойства оборудования",
            Section::Personal => "Персонализация",
            Section::Wallpaper => "Фон",
            Section::Colors => "Цвета",
            Section::Appearance => "Темы",
            Section::LockScreen => "Экран блокировки",
            Section::Dock => "Dock и панель задач",
            Section::Start => "Пуск",
            Section::Explorer => "Проводник",
            Section::Apps => "Приложения",
            Section::Packages => "Пакеты",
            Section::Services => "Службы",
            Section::DefaultApps => "Программы по умолчанию",
            Section::Accounts => "Учётные записи",
            Section::Time => "Время и язык",
            Section::Privacy => "Конфиденциальность",
            Section::Update => "Обновление системы",
            Section::Recovery => "Восстановление",
        }
    }

    /// Заголовок страницы — у одной он длиннее строки списка.
    const fn heading(self) -> &'static str {
        match self {
            Section::Privacy => "Конфиденциальность и безопасность",
            Section::Appearance => "Темы и оформление",
            other => other.title(),
        }
    }

    /// Чей это подраздел.
    pub const fn parent(self) -> Option<Section> {
        match self {
            Section::Display | Section::Sound | Section::Power | Section::Storage | Section::About | Section::Remote => {
                Some(Section::System)
            }
            Section::Keyboard | Section::Usb => Some(Section::Devices),
            Section::Sharing | Section::Wifi => Some(Section::Network),
            Section::WifiKnown | Section::WifiProps => Some(Section::Wifi),
            Section::Wallpaper | Section::Colors | Section::Appearance | Section::LockScreen => Some(Section::Personal),
            Section::Start => Some(Section::Dock),
            Section::Packages | Section::Services | Section::DefaultApps => Some(Section::Apps),
            _ => None,
        }
    }

    /// Раздел бокового списка, к которому относится страница (03.12: a
    /// page of a subpage — «Wi-Fi › Управление известными сетями»).
    const fn top(self) -> Section {
        let mut section = self;
        while let Some(parent) = section.parent() {
            section = parent;
        }
        section
    }

    pub const fn icon(self) -> Fi {
        match self {
            Section::Home => Fi::Home,
            Section::System => Fi::Cpu,
            Section::Display => Fi::Monitor,
            Section::Sound => Fi::Volume,
            Section::Power => Fi::Power,
            Section::Storage => Fi::Drive,
            Section::About => Fi::Info,
            Section::Remote => Fi::Monitor,
            Section::Devices | Section::Keyboard => Fi::Keyboard,
            Section::Usb => Fi::Usb,
            Section::Network => Fi::Globe,
            Section::Sharing => Fi::Server,
            Section::Wifi | Section::WifiKnown | Section::WifiProps => Fi::Wifi,
            Section::Personal | Section::Colors => Fi::Palette,
            Section::Wallpaper => Fi::Image,
            Section::Appearance => Fi::Sliders,
            Section::LockScreen => Fi::Lock,
            Section::Dock => Fi::Dock,
            Section::Start => Fi::Apps,
            Section::Explorer => Fi::Folder,
            Section::Apps => Fi::Apps,
            Section::Packages => Fi::Package,
            Section::Services => Fi::Server,
            Section::DefaultApps => Fi::Apps,
            Section::Accounts => Fi::User,
            Section::Time => Fi::Clock,
            Section::Privacy => Fi::Shield,
            Section::Update => Fi::Refresh,
            Section::Recovery => Fi::History,
        }
    }

    /// Цвет значка в боковом списке: `oklch(0.78 0.11 h)` макета на тёмной
    /// теме и `oklch(0.55 0.13 h)` на светлой — светлый пастельный значок на
    /// белом не читается.
    fn tint(self) -> Color {
        let (dark, light) = match self.top() {
            Section::Home => ((0x80, 0xBD, 0xFB), (0x2A, 0x75, 0xBA)),
            Section::System => ((0x59, 0xC8, 0xE8), (0x00, 0x81, 0xA5)),
            Section::Devices => ((0x51, 0xCE, 0xC7), (0x00, 0x88, 0x82)),
            Section::Network => ((0x6C, 0xCE, 0xA6), (0x00, 0x88, 0x5E)),
            Section::Personal => ((0xD7, 0xA0, 0xE3), (0x92, 0x56, 0xA0)),
            Section::Dock => ((0xA9, 0xB0, 0xFD), (0x64, 0x66, 0xBB)),
            Section::Explorer => ((0xE5, 0xAB, 0x66), (0xA1, 0x61, 0x00)),
            Section::Apps => ((0x82, 0xCB, 0x92), (0x29, 0x86, 0x46)),
            Section::Accounts => ((0xF6, 0x9B, 0x94), (0xB1, 0x4E, 0x49)),
            Section::Time => ((0xC8, 0xB9, 0x62), (0x84, 0x72, 0x00)),
            Section::Privacy => ((0xF1, 0x99, 0xB4), (0xAC, 0x4C, 0x6E)),
            Section::Update => ((0x6B, 0xC3, 0xF4), (0x00, 0x7B, 0xB2)),
            _ => ((0xF2, 0xA0, 0x7C), (0xAE, 0x55, 0x28)),
        };
        let (r, g, b) = if theme::is_dark() { dark } else { light };
        Color::rgb(r, g, b)
    }

    /// Одной строкой — пояснение в строке-ссылке и в результатах поиска.
    pub const fn blurb(self) -> &'static str {
        match self {
            Section::Home => "Обзор машины и быстрые настройки",
            Section::System => "Дисплей, питание, хранилище, сведения",
            Section::Display => "Мониторы, разрешение, частота, масштаб",
            Section::Sound => "Громкость, звуки системы",
            Section::Power => "Гашение экрана, выключение, перезагрузка",
            Section::Storage => "Диски, тома, проверка файловых систем",
            Section::About => "Версия, архитектура, оборудование",
            Section::Remote => "Подключение к этому компьютеру по RDP (mstsc)",
            Section::Devices => "Клавиатура и USB",
            Section::Keyboard => "Раскладка и горячие клавиши",
            Section::Usb => "Подключённые устройства и контроллеры",
            Section::Network => "Адрес: по DHCP или постоянный",
            Section::Sharing => "Сетевое обнаружение, общий доступ к файлам, парольная защита",
            Section::Wifi => "Сети поблизости, подключение, известные сети",
            Section::WifiKnown => "Сохранённые сети: автоподключение, забыть",
            Section::WifiProps => "SSID, протокол, защита, диапазон, канал, IP и MAC-адрес",
            Section::Personal => "Тема, фон, цвета, экран блокировки, панель задач",
            Section::Wallpaper => "Картинка, цвет и расположение",
            Section::Colors => "Тема, акцентный цвет, заголовок окна",
            Section::Appearance => "Современный, простой или классический вид, стиль значков, эффекты",
            Section::LockScreen => "Фон экрана блокировки, заставка",
            Section::Dock => "Вид, сторона экрана, автоскрытие, значки",
            Section::Start => "Ширина, разделы и закреплённые программы",
            Section::Explorer => "Файловый менеджер",
            Section::Apps => "Пакеты и службы",
            Section::Packages => "Установленные .fpk в /opt",
            Section::Services => "Что запускает /bin/init",
            Section::DefaultApps => "Какой программой открывать файлы",
            Section::Accounts => "Кто может входить в систему",
            Section::Time => "Часовой пояс, раскладка, язык",
            Section::Privacy => "Что система делает с вашими данными",
            Section::Update => "Слоты A/B, серверы, проверка",
            Section::Recovery => "Проверка тома и меню загрузки",
        }
    }

    /// Слова, по которым страницу находит поиск, — то, что на ней написано.
    const fn keywords(self) -> &'static str {
        match self {
            Section::Home => "главная обзор",
            Section::System => "система уведомления",
            Section::Display => "дисплей экран разрешение масштаб режим монитор мониторы частота основной расположение глубина цвета бит цветов",
            Section::Sound => "звук звуки системы громкость динамики колонки сигнал загрузка выключение папка",
            Section::Power => "питание выключить перезагрузить гасить экран сон",
            Section::Storage => "хранилище диск том проверка fsck смонтировано место",
            Section::About => "о системе версия архитектура процессор память время работы сборка",
            Section::Remote => "удалённый рабочий стол удаленный rdp mstsc remote desktop 3389 nla подключение терминал",
            Section::Devices => "устройства",
            Section::Keyboard => "клавиатура раскладка горячие клавиши alt shift тачпад touchpad прокрутка двумя пальцами касание",
            Section::Usb => "usb xhci ehci ohci контроллер мышь планшет",
            Section::Network => "сеть адрес dhcp шлюз ip mac dns",
            Section::Sharing => "общий доступ сетевое обнаружение компьютеры сети smb общие папки парольная защита netbios",
            Section::Wifi => "wi-fi wifi вайфай беспроводная сеть сети поблизости подключиться пароль ключ безопасности ssid",
            Section::WifiKnown => "известные сети сохранённые забыть подключаться автоматически wi-fi wifi",
            Section::WifiProps => "свойства оборудования wi-fi wifi протокол канал диапазон тип безопасности mac ip ssid адаптер",
            Section::Personal => "персонализация оформление тема темы",
            Section::Wallpaper => "фон обои градиент картинка цвет",
            Section::Colors => "цвета тема тёмная светлая акцент заголовок",
            Section::LockScreen => "экран блокировки фон заставка часы вход win+l картинка",
            Section::Appearance => "темы стиль значков значки оформление интерфейс вид эффекты анимация сворачивание открытие тени прозрачность размытие подсмотр контур перетаскивание простой классический современный быстродействие",
            Section::Dock => "панель задач dock аптайм дата часы расположение скрывать автоскрытие сверху слева справа значки мониторы дисплеи кнопки окон",
            Section::Start => "пуск меню закреплённые недавние все программы ширина широкий",
            Section::Explorer => "проводник файлы папки files",
            Section::Apps => "приложения программы",
            Section::Packages => "пакеты fpk установить удалить pkg",
            Section::Services => "службы init services",
            Section::DefaultApps => "программы по умолчанию открыть с помощью тип файла расширение блокнот",
            Section::Accounts => "учётные записи пользователь uid root",
            Section::Time => "время дата часовой пояс язык",
            Section::Privacy => "конфиденциальность безопасность телеметрия права w^x",
            Section::Update => "обновление sysupdate слот сервер откат драйверы драйвер необязательные",
            Section::Recovery => "восстановление безопасный режим меню загрузки fsck",
        }
    }
}

/// Разрешения, которые можно попросить у прошивки.
///
/// Первые три стоят на своих местах: сценарий `vmsvga` идёт по списку
/// клавишами (первый — 1024×768, третий — 1280×800). Выше 1920×1080 — с 01.11
/// (Роман: «2K нет»): VMSVGA и virtio-gpu умеют до 4096 по стороне, а
/// режим, которого адаптер не тянет, отклоняет сам драйвер со своей причиной.
pub const MODES: [(u32, u32); 14] = [
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1366, 768),
    (1440, 900),
    (1600, 900),
    (1680, 1050),
    (1920, 1080),
    (1920, 1200),
    (2560, 1080),
    (2560, 1440),
    (2560, 1600),
    (3440, 1440),
    (3840, 2160),
];

/// Что панель задач показывает рядом с часами (фаза 69b).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PanelPref {
    /// Время работы рядом с часами.
    Uptime,
    /// Дата рядом с часами.
    Date,
    /// Подписи на кнопках панели задач: кнопка на окно вместо значка на
    /// программу.
    Labels,
    /// Анимация окон (открытие, сворачивание, разворот).
    Animations,
}

/// Чего окно просит у стола: сделать это само оно не может.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    /// Открыть вопрос «Завершить работу?».
    Shutdown,
    /// Открыть вопрос «Перезагрузить?».
    Restart,
    /// Перерисовать панель задач: сменилось то, что она показывает.
    Panel,
    /// Сменился выбор масштаба — применить ко всему столу сразу (20.11).
    Scale,
    /// Открыть окно «Значки рабочего стола» (24.11, «Персонализация»).
    DesktopIcons,
}

/// Жест тачпада, который переключают в <Клавиатуре> (11.12).
#[derive(Clone, Copy, PartialEq, Eq)]
enum TouchDeed {
    Scroll(bool),
    Natural(bool),
    Tap(bool),
}

/// Что делает пункт, по которому нажали.
#[derive(Clone, PartialEq, Eq)]
enum Deed {
    /// Перейти на страницу (строка со стрелкой, результат поиска).
    Open(Section),
    Mode(u32, u32),
    /// Масштаб стола: 0 — по ширине экрана, 1 — 100 %, 2 — 200 %.
    Scale(u32),
    Theme(bool),
    Accent(theme::Accent),
    Wallpaper(theme::Wallpaper),
    /// Фон: картинка, «Обзор…», цвет, расположение (22.11, `wallpaper`).
    Background(super::wallpaper::WallDeed),
    TitleBar(u32),
    ScreenOff(u32),
    /// Заставка (22.11, `saver`).
    Saver(super::saver::Deed),
    /// «Подробная загрузка» (24.11): журнал вместо логотипа со следующей загрузки.
    BootLog(bool),
    /// «Звуки системы» (29.11, `ui::sounds`): вкл/выкл.
    SystemSounds(bool),
    /// «Прослушать» звук системы (29.11).
    HearSound(super::sounds::Cue),
    /// «Отправить отчёт сейчас» (29.11, `bugreport report` as root).
    SendReport,
    /// «Сохранить отчёт в файл» (07.12): `bugreport save <рабочий стол>`.
    SaveReport,
    /// «Что уже отправлено»: `/var/log/bugreport.log` in Notepad.
    ShowSent,
    /// «Последний сбой системы» → «Подробнее»: `/var/crash/panic.txt`.
    ShowDump,
    /// Плитка «Выберите тему» в «Персонализации» (24.11): номер в `pages::THEMES`.
    ThemeSet(u8),
    /// «Значки рабочего стола» (24.11): окно оболочки стола.
    DesktopIcons,
    Panel(PanelPref, bool),
    /// Панель задач и Dock (20.11, `deskcfg`).
    Taskbar(super::deskcfg::TaskbarDeed),
    /// «Пуск» (20.11).
    Start(super::deskcfg::StartDeed),
    /// «Оформление» и глубина цвета (20.11, `look`).
    Look(LookDeed),
    /// Тема значков (22.11, номер в `mini_ui::image::ICON_THEMES`).
    IconTheme(u8),
    Layout(crate::input::keymap::Layout),
    /// Жесты тачпада (11.12): прокрутка двумя пальцами, направление, касание.
    Touch(TouchDeed),
    Timezone(i32),
    /// «Аппаратные часы»: местное время (`true`) или UTC (24.11).
    RtcLocal(bool),
    /// «Получить IP-адрес автоматически» / «Использовать следующий IP-адрес»
    /// (11.12: выбор в форме; применяет «Применить», как ОК в Windows).
    NetDhcp,
    NetStatic,
    /// «Получить адрес DNS-сервера автоматически» / «Использовать следующие
    /// адреса DNS-серверов».
    NetDnsAuto,
    NetDnsManual,
    /// «Диагностика» (11.12): DHCP заново и причина словами.
    NetDiag,
    /// A switch of «Параметры общего доступа»: registry key and the new state.
    Share(&'static str, bool),
    /// «Удалённый рабочий стол» (29.11): включить, NLA.
    Remote(remote::RemoteDeed),
    /// Open a computer of the network (`/net/<name>`) — `netlogon --open`.
    NetOpen(String),
    /// Включить Wi-Fi (`crate::wifi::enable`, 03.11).
    WifiOn,
    /// Выключить Wi-Fi (04.11: включить было можно, выключить — нет).
    WifiOff,
    /// Искать сети заново.
    WifiScan,
    /// Выбрать сеть из списка — под ней поле пароля.
    WifiPick(String),
    /// Подключиться к выбранной сети.
    WifiConnect,
    /// Забыть сеть: пароль стереть, подключение разорвать.
    WifiForget(String),
    /// «Показать доступные сети» (03.12): open or fold the list.
    WifiList,
    /// «Подключаться автоматически» of the chosen network, before joining.
    WifiAutoDraft,
    /// «Подключаться автоматически» of a saved network.
    WifiAuto(String, bool),
    /// «Отключиться».
    WifiDisconnect,
    NetEdit(Field),
    NetApply,
    CheckDisks,
    CheckUpdates,
    /// «Скачать и установить» (03.12): `sysupdate install` от root, ход —
    /// на этой же странице.
    InstallUpdate,
    /// «Необязательные обновления драйверов» (03.12): поставить предложение
    /// каталога с этим номером (`drvd find|update`).
    DriverOffer(usize),
    /// Спросить каталог драйверов сейчас (`drvd check`).
    DriversCheck,
    ChooseFile,
    Install(String),
    AskRemove(String),
    Remove(String),
    BackToList,
    Shutdown,
    Restart,
    /// Запустить программу (проводник).
    Launch(&'static str),
    /// Запустить командную строку (удаление программы Windows, 18.11).
    Run(String),
    /// Следующая программа для расширения (программы по умолчанию).
    OpenWith(&'static str),
    // ── «Дисплей» с несколькими мониторами (16.11, см. `displays`) ──
    /// Монитор на холсте (номер в реестре): выбрать.
    PickOutput(usize),
    /// «Расширить эти экраны» (`None`) или «Показать только на N».
    Project(Option<usize>),
    /// Сделать выбранный монитор основным.
    MakePrimary,
    /// Открыть или закрыть список разрешений или частот.
    OutList(displays::List),
    /// Разрешение выбранного монитора.
    OutMode(u32, u32),
    /// Частота выбранного монитора, мГц.
    OutRate(u32),
    DisplaysApply,
    DisplaysCancel,
    /// «Сохранить» в «Сохранить эти параметры дисплея?».
    DisplaysKeep,
    /// «Отменить изменения» там же.
    DisplaysRevert,
    /// «Определить» (24.11): number plates on the monitors.
    DisplaysIdentify,
    /// «Параметры входа», имя компьютера, диагностика (29.11, `signin`).
    Sign(signin::SignDeed),
}

/// Что меняют на странице «Оформление» и в «Глубине цвета».
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LookDeed {
    Preset(super::look::Preset),
    Flag(super::look::Flag, bool),
    Depth(u32),
}

/// Какое поле правится.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    /// Адрес IPv4 «Параметров IPv4» (11.12): четыре ячейки 0–255, как в
    /// Windows — `IP_*` ниже: адрес, маска, шлюз, два DNS-сервера.
    Ip(usize),
    /// Пароль выбранной сети Wi-Fi (03.11) — любые знаки, показ точками.
    WifiPassword,
    /// «Параметры входа» (29.11, `signin`): текущий пароль, новый ПИН или
    /// пароль, повтор, подсказка; имя компьютера в «О системе».
    SignCurrent,
    SignNew,
    SignRepeat,
    SignHint,
    Host,
}

impl Field {
    /// Показывать звёздочками.
    const fn secret(self) -> bool {
        matches!(self, Field::WifiPassword | Field::SignCurrent | Field::SignNew | Field::SignRepeat)
    }

    /// Поле «Параметров входа» (свой разбор клавиш).
    const fn sign(self) -> bool {
        matches!(self, Field::SignCurrent | Field::SignNew | Field::SignRepeat | Field::SignHint | Field::Host)
    }
}

/// Поля «Параметров IPv4» по номерам (`Field::Ip`).
const IP_ADDRESS: usize = 0;
const IP_MASK: usize = 1;
const IP_GATEWAY: usize = 2;
const IP_DNS1: usize = 3;
const IP_DNS2: usize = 4;

/// Подписи полей «Параметров IPv4», как в окне Windows.
const IP_LABELS: [&str; 5] = ["IP-адрес", "Маска подсети", "Основной шлюз", "Предпочитаемый DNS-сервер", "Альтернативный DNS-сервер"];

/// Поля ввода раздела «Сеть».
#[derive(Clone)]
struct NetDraft {
    /// «Свойства: IP версии 4» (11.12): «Получить IP-адрес автоматически»
    /// и «… адрес DNS-сервера автоматически»; поля — адрес, маска, шлюз,
    /// предпочитаемый и альтернативный DNS.
    auto_ip: bool,
    auto_dns: bool,
    ip: [mini_ui::ipfield::IpField; 5],
    /// Форму правили: состояние адаптера её больше не перезаписывает (до
    /// «Применить» или ухода со страницы).
    ip_touched: bool,
    /// Пустая строка для `text_mut` полей адреса (они не строки).
    scratch: String,
    /// С какого состояния адаптера форма загружена ([`NetDraft::ip_mark`]):
    /// такт окна перечитывает её (и реестр) только когда оно сменилось.
    ip_seen: Option<[u32; 7]>,
    /// В каком поле каретка. `None` — ни в каком.
    editing: Option<Field>,
    /// Выбранная сеть Wi-Fi и набираемый к ней пароль.
    wifi_ssid: Option<String>,
    wifi_password: String,
    /// «Показать доступные сети» is open (03.12, the PC's Wi-Fi page).
    wifi_list: bool,
    /// «Подключаться автоматически» for the chosen network.
    wifi_auto: bool,
    /// The network joined from this window, until it connects or fails.
    wifi_asked: Option<String>,
    /// «Параметры входа» (29.11): открытая форма и её поля.
    sign: Option<signin::Form>,
    sign_current: String,
    sign_new: String,
    sign_repeat: String,
    sign_hint: String,
    host: String,
}

impl NetDraft {
    /// Начальное содержимое — то, что у машины сейчас.
    fn current() -> Self {
        let mut draft = Self {
            auto_ip: true,
            auto_dns: true,
            ip: Default::default(),
            ip_touched: false,
            scratch: String::new(),
            ip_seen: None,
            editing: None,
            wifi_ssid: None,
            wifi_password: String::new(),
            wifi_list: false,
            wifi_auto: true,
            wifi_asked: None,
            sign: None,
            sign_current: String::new(),
            sign_new: String::new(),
            sign_repeat: String::new(),
            sign_hint: String::new(),
            host: String::new(),
        };
        draft.load_ip();
        draft
    }

    /// «Параметры IPv4» — из адаптера: что действует сейчас, а для полей,
    /// которые при DHCP пусты, — что набирали руками в прошлый раз.
    fn load_ip(&mut self) {
        use mini_ui::ipfield::IpField;
        let Some(now) = crate::net::adapter::snapshot() else {
            return;
        };
        self.ip_seen = Some(Self::ip_mark(&now));
        let saved = crate::net::adapter::load(now.mac);
        let pick = |live: crate::net::ipv4::Ipv4, kept: crate::net::ipv4::Ipv4| {
            let value = if live.is_unspecified() { kept } else { live };
            if value.is_unspecified() { IpField::new() } else { IpField::from_octets(value.to_bytes()) }
        };
        self.auto_ip = now.dhcp;
        self.auto_dns = !now.dns_manual;
        let none = crate::net::ipv4::Ipv4::UNSPECIFIED;
        self.ip = [
            pick(now.address, saved.address),
            pick(now.netmask, saved.netmask),
            pick(now.gateway, saved.gateway),
            if self.auto_dns { pick(none, saved.dns1) } else { pick(now.dns1, saved.dns1) },
            if self.auto_dns { pick(none, saved.dns2) } else { pick(now.dns2, saved.dns2) },
        ];
        self.ip_touched = false;
    }

    /// Что из состояния адаптера показывает форма.
    fn ip_mark(now: &crate::net::adapter::Snapshot) -> [u32; 7] {
        [now.address.0, now.netmask.0, now.gateway.0, now.dns1.0, now.dns2.0, u32::from(now.dhcp), u32::from(now.dns_manual)]
    }

    /// Адаптер сменил адрес или режим с последней загрузки формы.
    fn ip_stale(&self) -> bool {
        crate::net::adapter::snapshot().is_some_and(|now| self.ip_seen != Some(Self::ip_mark(&now)))
    }

    /// Поле адреса доступно (при «автоматически» — серое).
    fn ip_enabled(&self, index: usize) -> bool {
        if index <= IP_GATEWAY { !self.auto_ip } else { !self.auto_dns }
    }

    fn text(&self, field: Field) -> &str {
        match field {
            Field::Ip(_) => "",
            Field::WifiPassword => &self.wifi_password,
            Field::SignCurrent => &self.sign_current,
            Field::SignNew => &self.sign_new,
            Field::SignRepeat => &self.sign_repeat,
            Field::SignHint => &self.sign_hint,
            Field::Host => &self.host,
        }
    }

    fn text_mut(&mut self, field: Field) -> &mut String {
        match field {
            Field::Ip(_) => &mut self.scratch,
            Field::WifiPassword => &mut self.wifi_password,
            Field::SignCurrent => &mut self.sign_current,
            Field::SignNew => &mut self.sign_new,
            Field::SignRepeat => &mut self.sign_repeat,
            Field::SignHint => &mut self.sign_hint,
            Field::Host => &mut self.host,
        }
    }
}

/// Наибольшая длина запроса поиска.
const SEARCH_LIMIT: usize = 32;

/// Чем занят раздел «Пакеты».
#[derive(Clone, PartialEq, Eq)]
enum Programs {
    List,
    /// Выбор файла — вместе с тем, что нашлось (искать при каждой
    /// перерисовке — обход трёх каталогов внутри разбора ввода).
    Choose(Vec<String>),
    Confirm(String),
}

/// Чем кончилось последнее действие.
struct Report {
    ok: bool,
    text: String,
}

impl Report {
    fn ok(text: String) -> Self {
        Self { ok: true, text }
    }

    fn bad(text: String) -> Self {
        Self { ok: false, text }
    }
}

/// То, что дорого спрашивать на каждой перерисовке: обход шины PCI, чтение
/// записи о слотах с ESP, реестр пакетов. Собирается при открытии страницы и
/// после действия, которое его меняет.
#[derive(Default)]
struct Cache {
    /// Перепись устройств (`devices::report`).
    devices: String,
    /// Запись о слотах.
    slots: Option<slots::State>,
    /// Установленные пакеты.
    packages: Option<Result<Vec<String>, String>>,
    /// Место на томах: точка, всего, свободно.
    space: Vec<(&'static str, u64, u64)>,
    /// Что каталог драйверов предлагает устройствам машины (03.12, файл
    /// службы `drvd`).
    drivers: pages::DriverOffers,
    /// Servers of `update.cfg` (03.12): read when the page opens, not on
    /// every redraw - the card redraws with each percent of an update, and
    /// a read of /etc under the desktop's lock waited for the disk.
    update_servers: Vec<String>,
}

/// Высота и ширина окна, которые оно видело последними: клавиатуре нужна
/// раскладка, а клавиша приходит без области окна.
#[derive(Clone, Copy)]
struct Seen {
    area: Rect,
    ctx: Ctx,
}

pub struct SettingsView {
    page: Section,
    /// Выбранный пункт справа — номер в порядке прохода.
    action: usize,
    /// Фокус на левом списке разделов, а не на пунктах справа.
    on_sections: bool,
    /// На сколько точек содержимое прокручено вниз.
    scroll: i32,
    /// Что набрано в «Найти параметр».
    search: String,
    report: Option<Report>,
    screen: (u32, u32),
    programs: Programs,
    net: NetDraft,
    theme_changed: bool,
    title_changed: bool,
    mode_request: Option<(u32, u32)>,
    remembered: Option<Result<(), String>>,
    request: Option<Request>,
    /// Телефон: открыта страница, а не список разделов.
    page_open: bool,
    cache: Cache,
    seen: Cell<Option<Seen>>,
    /// Черновик раскладки мониторов («Дисплей», 16.11).
    displays: displays::Displays,
    /// Ползунок размера значков Dock держат (20.11): его место в окне.
    dock_slider: Option<Rect>,
    /// Полоса прокрутки (11.12): захват бегунка и подсветка живут здесь,
    /// смещение - в `scroll` (копируется туда и обратно).
    bar_scroll: mini_ui::kit::Scroll,
    /// Последняя раскладка полосы: видимая часть и высота содержимого.
    bar_view: Cell<Option<(Rect, u32)>>,
    /// Для какой раскладки полосы в журнал уже записан бегунок.
    bar_logged: Cell<Option<(Rect, u32)>>,
    /// Where «Применить» of «Сеть» was last told to the log (11.12).
    apply_logged: Cell<Option<(i32, i32)>>,
    /// Пакет, поставленный из этого окна (28.11): его строка в «Установлено»
    /// получает фокус, когда в список заходят снова, - а не первая по
    /// алфавиту (чужой пакет под «Удалить»).
    fresh_package: Option<String>,
}

/// Что вернул проход.
struct Layout {
    hits: Vec<kit::Hit>,
    order: Vec<(Deed, Rect)>,
    top: i32,
    limit: i32,
    extent: i32,
    /// Прокрутка, с которой сделан проход.
    scroll: i32,
}

impl SettingsView {
    #[must_use]
    pub fn new(screen: (u32, u32)) -> Self {
        let mut view = Self {
            page: Section::Home,
            action: 0,
            on_sections: true,
            scroll: 0,
            search: String::new(),
            report: None,
            screen,
            programs: Programs::List,
            net: NetDraft::current(),
            theme_changed: false,
            title_changed: false,
            mode_request: None,
            remembered: None,
            request: None,
            page_open: false,
            cache: Cache::default(),
            seen: Cell::new(None),
            displays: displays::Displays::load(),
            dock_slider: None,
            bar_scroll: mini_ui::kit::Scroll::new(),
            bar_view: Cell::new(None),
            bar_logged: Cell::new(None),
            apply_logged: Cell::new(None),
            fresh_package: None,
        };
        view.refresh();
        view
    }

    /// Перейти на страницу — так окно открывают меню стола и трей.
    pub fn show(&mut self, section: Section) {
        self.page_open = true;
        self.on_sections = true;
        self.search.clear();
        self.go(section);
    }

    pub fn take_theme_change(&mut self) -> bool {
        core::mem::take(&mut self.theme_changed)
    }

    pub fn take_title_change(&mut self) -> bool {
        core::mem::take(&mut self.title_changed)
    }

    pub fn take_mode_request(&mut self) -> Option<(u32, u32)> {
        self.mode_request.take()
    }

    /// Чего окно просит у стола с прошлого вопроса.
    pub fn take_request(&mut self) -> Option<Request> {
        self.request.take()
    }

    /// Стол сказал, переключил ли он экран.
    pub fn mode_applied(&mut self, requested: (u32, u32), outcome: Result<(), String>) {
        let (width, height) = requested;
        let remembered = self.remembered.take().unwrap_or(Ok(()));
        if outcome.is_ok() {
            self.screen = requested;
        }
        self.report = Some(match (outcome, remembered) {
            (Ok(()), Ok(())) => Report::ok(format!("{width}×{height} включено и запомнено")),
            (Ok(()), Err(err)) => {
                Report::bad(format!("{width}×{height} включено до перезагрузки: не записано ({err})"))
            }
            (Err(why), Ok(())) => Report::ok(format!(
                "{width}×{height} — со следующего запуска: на ходу не переключить ({why})"
            )),
            (Err(why), Err(err)) => Report::bad(format!("режим не сменён ({why}) и не сохранён ({err})")),
        });
    }

    /// Открыть страницу: прокрутка в начало, разговоры «Пакетов» сброшены.
    fn go(&mut self, section: Section) {
        self.page = section;
        self.action = 0;
        self.scroll = 0;
        self.report = None;
        self.programs = Programs::List;
        self.net.editing = None;
        // A sign-in form (29.11) does not follow to another page.
        self.net.sign = None;
        // «Параметры IPv4» (11.12) — заново из адаптера: брошенная правка
        // не переживает уход со страницы.
        if section == Section::Network {
            self.net.load_ip();
        }
        self.refresh();
    }

    /// Пересобрать то, что дорого спрашивать, — только для этой страницы.
    fn refresh(&mut self) {
        match self.page {
            Section::Home | Section::Packages | Section::Apps => {
                self.cache.packages = Some(pages::packages());
                if self.page == Section::Home {
                    self.cache.space = crate::fs::space();
                }
            }
            Section::Storage => {
                self.cache.devices = crate::devices::report();
                self.cache.space = crate::fs::space();
            }
            Section::Usb | Section::About => self.cache.devices = crate::devices::report(),
            Section::Update | Section::Recovery => {
                self.cache.slots = crate::slot::state();
                self.cache.drivers = pages::driver_offers();
                self.cache.update_servers = pages::update_servers();
            }
            Section::Display => self.displays.reload(),
            Section::Privacy => {
                crate::panicdump::bug_ui_reload();
            }
            _ => {}
        }
    }

    /// Нажатие ведёт по разделам бокового списка.
    fn nav_index(&self) -> usize {
        let top = self.page.top();
        NAV.iter().position(|other| *other == top).unwrap_or(0)
    }

    /// Пройти окно без рисования — где что лежит.
    fn layout(&self) -> Layout {
        let seen = self.seen.get().unwrap_or(Seen {
            area: Rect::new(0, 0, self.screen.0 * 7 / 8, self.screen.1 * 8 / 10),
            ctx: Ctx::scaled(mini_ui::Scale::ONE),
        });
        self.run(seen.ctx, seen.area, None)
    }

    /// Пункты текущей страницы в порядке прохода.
    fn deeds(&self) -> Vec<Deed> {
        self.layout().order.into_iter().map(|(deed, _)| deed).collect()
    }

    /// Прокрутить так, чтобы пункт с фокусом был виден целиком.
    fn follow_focus(&mut self) {
        let layout = self.layout();
        if self.on_sections {
            return;
        }
        let Some((_, rect)) = layout.order.get(self.action) else {
            return;
        };
        let margin = 12;
        if rect.y < layout.top {
            self.scroll -= layout.top - rect.y + margin;
        } else if rect.bottom() > layout.limit {
            self.scroll += rect.bottom() - layout.limit + margin;
        }
        self.clamp_scroll(&layout);
    }

    fn clamp_scroll(&mut self, layout: &Layout) {
        // `extent` посчитан при прежней прокрутке: полная высота — это он плюс
        // то, на сколько уже прокручено.
        let full = layout.extent + layout.scroll;
        let room = layout.limit - layout.top;
        let content = full - layout.top;
        let most = (content - room + 16).max(0);
        self.scroll = self.scroll.clamp(0, most);
    }

    /// Колесо мыши над окном. `true` — содержимое сдвинулось.
    pub fn wheel(&mut self, clicks: i32) -> bool {
        let before = self.scroll;
        let step = self.seen.get().map_or(64, |seen| seen.ctx.px(64)) as i32;
        let layout = self.layout();
        // Положительное — от себя: содержимое едет вниз, то есть к началу.
        self.scroll -= clicks * step;
        self.clamp_scroll(&layout);
        self.scroll != before
    }

    /// Сдвинуть содержимое на `dy` точек экрана — палец тянут по странице
    /// (03.11: на телефоне колеса нет, а список сетей длиннее окна).
    /// Положительное — палец вниз, содержимое едет к началу.
    pub fn drag_scroll(&mut self, dy: i32) -> bool {
        let before = self.scroll;
        let layout = self.layout();
        self.scroll -= dy;
        self.clamp_scroll(&layout);
        self.scroll != before
    }

    /// Разобрать клавишу. `ch` — символ, который она даёт в текущей раскладке.
    /// `true` — окно её использовало.
    /// `ctrl` — зажат ли Ctrl (Ctrl+стрелки двигают монитор в «Дисплее»).
    pub fn handle(&mut self, code: KeyCode, ch: Option<char>, ctrl: bool) -> bool {
        if self.net.editing == Some(Field::WifiPassword) {
            return self.type_password(code, ch);
        }
        if let Some(field) = self.net.editing.filter(|field| field.sign()) {
            return self.type_sign(field, code, ch);
        }
        if let Some(Field::Ip(index)) = self.net.editing {
            if self.type_ip(index, code, ctrl) {
                // Tab к следующему полю: окно едет за ним.
                if code == KeyCode::Tab {
                    self.follow_focus();
                }
                return true;
            }
        }
        if ctrl && self.arrange(code) {
            return true;
        }
        let used = self.key(code, ch);
        if used {
            self.follow_focus();
            // «Сеть» (11.12): куда встал фокус — для сценариев стенда.
            if self.page == Section::Network && !self.on_sections {
                if let Some(deed) = self.deeds().into_iter().nth(self.action) {
                    let name = match deed {
                        Deed::NetDhcp => String::from("NetDhcp"),
                        Deed::NetStatic => String::from("NetStatic"),
                        Deed::NetDnsAuto => String::from("NetDnsAuto"),
                        Deed::NetDnsManual => String::from("NetDnsManual"),
                        Deed::NetDiag => String::from("NetDiag"),
                        Deed::NetApply => String::from("NetApply"),
                        Deed::NetEdit(Field::Ip(index)) => format!("NetEdit(Ip({index}))"),
                        Deed::Open(section) => format!("Open({section:?})"),
                        _ => String::from("other"),
                    };
                    kprintln!("  settings    : focus {name}");
                }
            }
        }
        used
    }

    /// Ctrl+стрелка на «Дисплее» с несколькими мониторами: выбранный монитор
    /// — к этой стороне остальных. `true` — клавиша использована.
    fn arrange(&mut self, code: KeyCode) -> bool {
        if self.page != Section::Display || !self.search.is_empty() || !self.displays.multi() || self.displays.confirming() {
            return false;
        }
        if !matches!(code, KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down) {
            return false;
        }
        if self.displays.nudge(code) {
            let index = self.displays.selected;
            let head = &self.displays.heads[index];
            kprintln!("  settings    : display {} moved to {},{}", index + 1, head.x, head.y);
            self.report = None;
        }
        true
    }

    /// Такт стола (раз в секунду): отсчёт «Сохранить эти параметры
    /// дисплея?». `true` — окно надо перерисовать.
    pub fn tick(&mut self) -> bool {
        // «Обновление системы» follows the update (03.12): redrawn when its
        // phase or percent moved, not every second.
        if self.page == Section::Update && pages::update_moved() {
            return true;
        }
        // «Отправить отчёт сейчас» (06.12): the answer of bugreport appears
        // in a file; look at it once a second while the page is open.
        if self.page == Section::Privacy && crate::panicdump::bug_ui_reload() {
            return true;
        }
        // «Сеть» (11.12): связь, адрес и счётчики меняются сами — раз в
        // секунду; нетронутая форма «Параметров IPv4» идёт за адаптером
        // (аренда пришла позже, чем открыли окно).
        if self.page == Section::Network && crate::net::is_present() {
            if !self.net.ip_touched && self.net.editing.is_none() && self.net.ip_stale() {
                self.net.load_ip();
            }
            return true;
        }
        match self.displays.tick(crate::time::uptime_ms()) {
            Some(true) => {
                kprintln!("  settings    : displays reverted (no answer in {} s)", displays::CONFIRM_MS / 1000);
                self.report = Some(Report::ok(String::from("прежние параметры дисплея возвращены")));
                self.action = 0;
                self.scroll = 0;
                self.page == Section::Display
            }
            Some(false) => self.page == Section::Display,
            None => false,
        }
    }

    /// Тянут ли монитор на холсте «Дисплея».
    #[must_use]
    pub fn dragging(&self) -> bool {
        self.displays.dragging() || self.dock_slider.is_some() || self.bar_scroll.dragging()
    }

    /// Полоса прокрутки по последней раскладке (`None` - страница помещается).
    fn bar(&self) -> Option<mini_ui::kit::ScrollBar> {
        let (view, content) = self.bar_view.get()?;
        let ctx = self.seen.get()?.ctx;
        mini_ui::kit::ScrollBar::vertical(ctx, view, content, &self.bar_scroll)
    }

    /// Бегунок тянут: указатель в точке окна `x`, `y`. `true` - страница сдвинулась.
    fn drag_bar(&mut self, x: i32, y: i32) -> bool {
        let Some(bar) = self.bar() else {
            return false;
        };
        if !bar.drag(&self.bar_scroll, x, y) {
            return false;
        }
        let at = self.bar_scroll.offset();
        let moved = at != self.scroll;
        self.scroll = at;
        moved
    }

    /// Указатель над окном (точка окна `x`, `y`): полоса под ним утолщается.
    /// `true` - подсветка сменилась и окно надо перерисовать.
    pub fn hover(&self, x: i32, y: i32) -> bool {
        let bar = self.bar();
        self.bar_scroll.hover(bar.as_ref(), x, y)
    }

    /// Монитор тянут: указатель в точке окна `x`, `y`.
    pub fn drag_to(&mut self, x: i32, y: i32) -> bool {
        if self.bar_scroll.dragging() {
            return self.drag_bar(x, y);
        }
        if let Some(track) = self.dock_slider {
            return self.slide_dock(track, x);
        }
        self.displays.drag_to(x, y)
    }

    /// Ползунок размера значков Dock в точке `x` (20.11): Dock меняется
    /// сразу и показан, пока его тянут. `true` — значение сменилось.
    fn slide_dock(&mut self, track: Rect, x: i32) -> bool {
        let scale = self.seen.get().map_or(mini_ui::Scale::ONE, |seen| seen.ctx.scale);
        let size = pages::slider_value(scale, track, x, super::deskcfg::ICON_MIN, super::deskcfg::ICON_MAX);
        if size == super::deskcfg::taskbar().icon {
            return false;
        }
        self.perform(Deed::Taskbar(super::deskcfg::TaskbarDeed::Icon(size)));
        true
    }

    /// Монитор отпустили.
    pub fn drop_drag(&mut self) {
        if self.bar_scroll.release() {
            kprintln!("  settings    : scroll bar released, page at {}", self.scroll);
        }
        if self.dock_slider.take().is_some() {
            kprintln!("  settings    : dock icon size {} (slider released)", super::deskcfg::taskbar().icon);
        }
        if let Some((index, x, y)) = self.displays.drop_drag() {
            kprintln!("  settings    : display {} moved to {x},{y}", index + 1);
        }
    }

    fn key(&mut self, code: KeyCode, ch: Option<char>) -> bool {
        // Набранная буква — в поиск, как в «Параметрах» Windows: начать
        // печатать можно сразу, не целясь в поле.
        // В списке найденных .fpk буква прыгает к первому файлу на неё, как
        // в «Проводнике» (11.12; сценарий `pkg` выбирает так `hello`, не
        // считая строк: набор файлов в /media от прогона к прогону разный).
        if let (Some(ch), Programs::Choose(_)) = (ch, &self.programs) {
            if ch.is_alphanumeric() && self.search.is_empty() {
                let wanted = ch.to_lowercase().next().unwrap_or(ch);
                let hit = self.deeds().iter().position(|deed| match deed {
                    Deed::Install(path) => path
                        .rsplit('/')
                        .next()
                        .and_then(|name| name.chars().next())
                        .is_some_and(|first| first.to_lowercase().next() == Some(wanted)),
                    _ => false,
                });
                kprintln!("  settings    : jump to '{wanted}' -> {hit:?}");
                if let Some(index) = hit {
                    self.on_sections = false;
                    self.action = index;
                    self.report = None;
                    return true;
                }
            }
        }
        if let Some(ch) = ch {
            let printable = !ch.is_control() && (ch.is_alphanumeric() || ch == ' ' || ch == '-' || ch == '+');
            let keys = matches!(code, KeyCode::Enter | KeyCode::Tab | KeyCode::Backspace | KeyCode::Escape);
            if printable && !keys && !(ch == ' ' && self.search.is_empty()) {
                if self.search.chars().count() < SEARCH_LIMIT {
                    self.search.push(ch);
                }
                self.searched();
                return true;
            }
        }
        if code == KeyCode::Escape && theme::is_mobile() && self.page_open {
            self.page_open = false;
            self.programs = Programs::List;
            return true;
        }
        match code {
            KeyCode::Backspace | KeyCode::Escape if !self.search.is_empty() => {
                if code == KeyCode::Escape {
                    self.search.clear();
                } else {
                    self.search.pop();
                }
                self.searched();
                true
            }
            KeyCode::Backspace | KeyCode::Escape => self.back(),
            KeyCode::Up => {
                if self.on_sections {
                    let index = self.nav_index().saturating_sub(1);
                    self.go(NAV[index]);
                } else {
                    self.action = self.action.saturating_sub(1);
                    self.report = None;
                }
                true
            }
            KeyCode::Down => {
                if self.on_sections {
                    let index = (self.nav_index() + 1).min(NAV.len() - 1);
                    self.search.clear();
                    self.go(NAV[index]);
                } else {
                    self.action = (self.action + 1).min(self.deeds().len().saturating_sub(1));
                    self.report = None;
                }
                true
            }
            KeyCode::Right | KeyCode::Tab => {
                let count = self.deeds().len();
                if count > 0 {
                    self.on_sections = false;
                    self.action = self.action.min(count - 1);
                    self.focus_fresh_package();
                }
                true
            }
            KeyCode::Left => {
                self.on_sections = true;
                true
            }
            KeyCode::Enter => {
                if self.on_sections {
                    if !self.deeds().is_empty() {
                        self.on_sections = false;
                        self.action = 0;
                        self.focus_fresh_package();
                    }
                } else {
                    self.activate();
                }
                true
            }
            _ => false,
        }
    }

    /// The list of packages shows the one just installed from this window:
    /// focus its row (once).
    fn focus_fresh_package(&mut self) {
        let Some(name) = self.fresh_package.take() else {
            return;
        };
        let wanted = Deed::AskRemove(name);
        match self.deeds().iter().position(|deed| *deed == wanted) {
            Some(index) => self.action = index,
            // Not installed yet (pkg still runs): try on the next visit.
            None if self.page == Section::Packages => {
                if let Deed::AskRemove(name) = wanted {
                    self.fresh_package = Some(name);
                }
            }
            None => {}
        }
    }

    /// Поиск изменился: страница результатов с начала.
    fn searched(&mut self) {
        self.action = 0;
        self.scroll = 0;
        self.on_sections = true;
        self.report = None;
        if !self.search.is_empty() {
            kprintln!("  settings    : search '{}'", self.search);
        }
    }

    /// Назад к родителю. Фокус встаёт на строку, которая этот подраздел
    /// открыла: человек возвращается туда, откуда ушёл.
    fn back(&mut self) -> bool {
        let Some(parent) = self.page.parent() else {
            return false;
        };
        let child = self.page;
        self.go(parent);
        self.on_sections = false;
        if let Some(index) = self.deeds().iter().position(|deed| *deed == Deed::Open(child)) {
            self.action = index;
        }
        kprintln!("  settings    : back to '{}'", parent.title());
        true
    }

    /// Клавиша в поле адреса IPv4 (11.12, `mini_ui::ipfield`): цифры,
    /// точка (запятая, пробел) — к следующей ячейке, Backspace, Delete,
    /// стрелки, Home/End, Ctrl+A/C/V; Tab — к следующему полю. Буквы поле
    /// съедает. `true` — клавиша использована.
    fn type_ip(&mut self, index: usize, code: KeyCode, ctrl: bool) -> bool {
        let digit = match code {
            KeyCode::Digit0 | KeyCode::Keypad0 => Some(0),
            KeyCode::Digit1 | KeyCode::Keypad1 => Some(1),
            KeyCode::Digit2 | KeyCode::Keypad2 => Some(2),
            KeyCode::Digit3 | KeyCode::Keypad3 => Some(3),
            KeyCode::Digit4 | KeyCode::Keypad4 => Some(4),
            KeyCode::Digit5 | KeyCode::Keypad5 => Some(5),
            KeyCode::Digit6 | KeyCode::Keypad6 => Some(6),
            KeyCode::Digit7 | KeyCode::Keypad7 => Some(7),
            KeyCode::Digit8 | KeyCode::Keypad8 => Some(8),
            KeyCode::Digit9 | KeyCode::Keypad9 => Some(9),
            _ => None,
        };
        let Some(field) = self.net.ip.get_mut(index) else {
            return false;
        };
        let changed = match code {
            _ if ctrl && code == KeyCode::A => {
                field.select_all();
                false
            }
            _ if ctrl && code == KeyCode::C => {
                let text = field.text();
                if !text.is_empty() {
                    super::clipboard::set_text(text);
                }
                false
            }
            _ if ctrl && code == KeyCode::V => field.paste(&super::clipboard::text()),
            _ if ctrl => return false,
            _ if digit.is_some() => field.digit(digit.unwrap_or(0)),
            // Точка — на обеих раскладках: «.» латиницы, «ю» и «.» русской
            // (Slash), запятая, пробел и точка цифрового блока.
            KeyCode::Period | KeyCode::Comma | KeyCode::Slash | KeyCode::Space | KeyCode::KeypadPeriod => {
                field.dot();
                false
            }
            KeyCode::Backspace => field.backspace(),
            KeyCode::Delete => field.delete(),
            KeyCode::Left => {
                field.left();
                false
            }
            KeyCode::Right => {
                field.right();
                false
            }
            KeyCode::Home => {
                field.home();
                false
            }
            KeyCode::End => {
                field.end();
                false
            }
            KeyCode::Tab => {
                // К следующему доступному полю; за последним — к пунктам.
                let next = (index + 1..5).find(|&n| self.net.ip_enabled(n));
                self.net.editing = next.map(Field::Ip);
                if let Some(n) = next {
                    self.net.ip[n].enter();
                    if let Some(at) = self.deeds().iter().position(|deed| *deed == Deed::NetEdit(Field::Ip(n))) {
                        self.action = at;
                    }
                }
                return true;
            }
            // Enter из поля — «поле готово», а не «применить»: адрес меняется
            // под тем, кто сидит по сети, и лишний Enter не должен обрывать ему
            // соединение.
            KeyCode::Enter | KeyCode::Escape => {
                self.net.editing = None;
                return true;
            }
            // Вверх-вниз — к другим пунктам страницы.
            KeyCode::Up | KeyCode::Down => {
                self.net.editing = None;
                return false;
            }
            // Буквы адресу не нужны и в поиск из поля не уходят.
            _ => return crate::input::keymap::latin(code).is_some(),
        };
        let warning = self.net.ip[index].take_warning();
        if changed {
            self.net.ip_touched = true;
            kprintln!("  settings    : ip field {index} = '{}'", self.net.ip[index].text());
            // Маска, которую предлагает Windows, когда адрес набран целиком.
            if index == IP_ADDRESS && self.net.ip[IP_MASK].is_empty() {
                if let Some([a, ..]) = self.net.ip[IP_ADDRESS].value() {
                    let mask = match a {
                        0..=127 => [255, 0, 0, 0],
                        128..=191 => [255, 255, 0, 0],
                        _ => [255, 255, 255, 0],
                    };
                    self.net.ip[IP_MASK] = mini_ui::ipfield::IpField::from_octets(mask);
                }
            }
        }
        self.report = match warning {
            Some(why) => {
                kprintln!("  settings    : ip field {index}: {why}");
                Some(Report::bad(why))
            }
            None if changed => None,
            None => self.report.take(),
        };
        true
    }

    /// Набрать пароль Wi-Fi: любой печатный знак (пароль WPA2 — от 8 до 63
    /// знаков ASCII), стирание, Enter — подключиться, Esc — бросить.
    fn type_password(&mut self, code: KeyCode, ch: Option<char>) -> bool {
        match code {
            KeyCode::Backspace => {
                self.net.wifi_password.pop();
            }
            KeyCode::Enter => {
                self.net.editing = None;
                self.wifi_connect();
            }
            KeyCode::Escape => {
                self.net.editing = None;
            }
            _ => match ch {
                Some(ch) if (' '..='~').contains(&ch) && self.net.wifi_password.len() < 63 => self.net.wifi_password.push(ch),
                _ => return false,
            },
        }
        self.report = None;
        true
    }

    /// «Подключиться» к выбранной сети с набранным паролем.
    fn wifi_connect(&mut self) {
        if !theme::is_mobile() {
            self.wifi_join();
            return;
        }
        let Some(ssid) = self.net.wifi_ssid.clone() else { return };
        let password = core::mem::take(&mut self.net.wifi_password);
        if !password.is_empty() && password.len() < 8 {
            self.report = Some(Report::bad(String::from("пароль Wi-Fi — не короче 8 знаков")));
            self.net.wifi_password = password;
            return;
        }
        kprintln!("  settings    : wi-fi connect to '{ssid}' asked");
        self.report = Some(match crate::wifi::connect(&ssid, &password) {
            Ok(()) => Report::ok(format!("подключаюсь к «{ssid}»…")),
            Err(err) => Report::bad(format!("к «{ssid}» не подключиться: {err}")),
        });
    }

    /// Ждёт ли окно текста — показать ли на телефоне экранную клавиатуру.
    #[must_use]
    pub fn wants_text(&self) -> bool {
        self.net.editing.is_some()
    }

    /// Щелчок по окну: координаты внутри поверхности окна.
    pub fn click(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        self.seen.set(Some(Seen { area, ctx }));
        let layout = self.run(ctx, area, None);
        // Полоса прокрутки (11.12) - раньше карточек: бегунок берут, дорожка
        // листает страницами.
        if let Some(bar) = self.bar() {
            if bar.press(&self.bar_scroll, x, y) {
                self.scroll = self.bar_scroll.offset();
                kprintln!("  settings    : scroll bar pressed at {x},{y}, page {}", self.scroll);
                return true;
            }
        }
        let Some(hit) = layout.hits.into_iter().find(|hit| hit.rect.contains(x, y)) else {
            return false;
        };
        match hit.spot {
            Spot::Back => {
                if theme::is_mobile() {
                    self.page_open = false;
                    self.programs = Programs::List;
                    self.report = None;
                    kprintln!("  settings    : back to the list");
                } else {
                    self.back();
                }
                true
            }
            Spot::Nav(section) => {
                if theme::is_mobile() {
                    self.page_open = true;
                }
                self.search.clear();
                self.on_sections = true;
                self.go(section);
                kprintln!("  settings    : opened '{}'", section.title());
                true
            }
            Spot::Search => {
                self.on_sections = true;
                true
            }
            Spot::Deed(deed) => {
                self.on_sections = false;
                if let Some(index) = self.deeds().iter().position(|other| *other == deed) {
                    self.action = index;
                }
                // Монитор на холсте не только выбирается, но и берётся:
                // дальше его тянут, пока кнопка зажата (`drag_to`).
                if let Deed::PickOutput(index) = deed {
                    self.displays.grab(index, x, y);
                }
                // Ползунок Dock: значение — по точке щелчка, дальше тянут.
                if let Deed::Taskbar(super::deskcfg::TaskbarDeed::Icon(_)) = deed {
                    self.dock_slider = Some(hit.rect);
                    self.slide_dock(hit.rect, x);
                    return true;
                }
                // Поле адреса (11.12): каретка — в ячейку под указателем.
                if let Deed::NetEdit(Field::Ip(index)) = deed {
                    self.perform(deed);
                    if self.net.editing == Some(Field::Ip(index)) {
                        self.net.ip[index].click(ctx, Role::Mono, pages::ip_inner(ctx, hit.rect), x);
                    }
                    return true;
                }
                self.perform(deed);
                true
            }
        }
    }

    /// «Применить» «Параметров IPv4» (11.12), как ОК окна Windows: проверка,
    /// затем `netcfg`-команды ядра — адрес, маршрут и DNS меняются сразу и
    /// запоминаются для этой карты (`net::adapter`, реестр); «автоматически»
    /// снова запускает DHCP.
    fn apply_network(&mut self) {
        use crate::net::ipv4::Ipv4;
        if let Err(why) = self.check_ip() {
            kprintln!("  settings    : ipv4 refused: {why}");
            self.report = Some(Report::bad(why));
            return;
        }
        let draft = &self.net;
        let ip = |index: usize| draft.ip[index].value().map_or(Ipv4::UNSPECIFIED, Ipv4::from_bytes);
        let word = |index: usize| draft.ip[index].value().map_or_else(|| String::from("-"), |v| format!("{}", Ipv4::from_bytes(v)));
        let dns_line = if draft.auto_dns { String::from("dns auto") } else { format!("dns {} {}", word(IP_DNS1), word(IP_DNS2)) };
        let ip_line = if draft.auto_ip {
            String::from("ipv4 dhcp")
        } else {
            format!("ipv4 static {} {} {}", word(IP_ADDRESS), word(IP_MASK), word(IP_GATEWAY))
        };
        let now = crate::net::adapter::snapshot();
        let (was_dhcp, was_auto_dns) = now.as_ref().map_or((true, true), |now| (now.dhcp, !now.dns_manual));
        // Порядок, как у «Сетевых подключений»: DNS вручную — пока адрес ещё
        // по DHCP нельзя снять, а «DNS автоматически» — только при DHCP.
        let steps = if draft.auto_ip { [ip_line, dns_line] } else { [dns_line, ip_line] };
        let (host, mask, gateway) = (ip(IP_ADDRESS), ip(IP_MASK), ip(IP_GATEWAY));
        let auto_ip = draft.auto_ip;
        for step in &steps {
            if (step == "ipv4 dhcp" && was_dhcp) || (step == "dns auto" && was_auto_dns && was_dhcp) {
                continue;
            }
            let answer = crate::net::adapter::command(step);
            if let Some(why) = answer.iter().find_map(|line| line.strip_prefix("error ")) {
                kprintln!("  settings    : netcfg {step}: error {why}");
                self.report = Some(Report::bad(String::from(why)));
                return;
            }
            kprintln!("  settings    : netcfg {step}: ok");
        }
        self.net.editing = None;
        self.net.load_ip();
        self.report = Some(if auto_ip {
            kprintln!("  settings    : ipv4 by DHCP, applied");
            Report::ok(String::from("адрес получается автоматически (DHCP) — запрос отправлен"))
        } else {
            let bits = mask.prefix().unwrap_or(0);
            kprintln!("  settings    : address {host}/{bits} static, saved");
            Report::ok(format!("адрес {host}/{bits}, шлюз {} применён и запомнен", if gateway.is_unspecified() { String::from("нет") } else { format!("{gateway}") }))
        });
    }

    /// Проверить форму до команд, словами окна Windows.
    fn check_ip(&self) -> Result<(), String> {
        use crate::net::ipv4::Ipv4;
        let draft = &self.net;
        if !draft.auto_ip {
            let Some(address) = draft.ip[IP_ADDRESS].value() else {
                return Err(String::from("введите IP-адрес полностью: четыре числа от 0 до 255"));
            };
            let Some(mask) = draft.ip[IP_MASK].value() else {
                return Err(String::from("укажите маску подсети, например 255.255.255.0"));
            };
            if Ipv4::from_bytes(mask).prefix().is_none_or(|bits| bits == 0) {
                return Err(format!("маска подсети {} недопустима: единицы слева подряд, например 255.255.255.0", draft.ip[IP_MASK].text()));
            }
            let gateway = if draft.ip[IP_GATEWAY].is_empty() {
                Ipv4::UNSPECIFIED
            } else {
                match draft.ip[IP_GATEWAY].value() {
                    Some(gateway) => Ipv4::from_bytes(gateway),
                    None => return Err(String::from("основной шлюз введён не полностью (или оставьте поле пустым)")),
                }
            };
            crate::net::adapter::check_static(Ipv4::from_bytes(address), Ipv4::from_bytes(mask), gateway)?;
        }
        if !draft.auto_dns {
            if draft.ip[IP_DNS1].value().is_none() {
                return Err(String::from("укажите предпочитаемый DNS-сервер: четыре числа от 0 до 255"));
            }
            if !draft.ip[IP_DNS2].is_empty() && draft.ip[IP_DNS2].value().is_none() {
                return Err(String::from("альтернативный DNS-сервер введён не полностью (или оставьте поле пустым)"));
            }
        }
        Ok(())
    }

    /// Поставить клавиатурный фокус на пункт (если он есть на странице).
    fn focus_on(&mut self, deed: &Deed) {
        if let Some(index) = self.deeds().iter().position(|other| other == deed) {
            self.action = index;
        }
    }

    fn activate(&mut self) {
        let Some(deed) = self.deeds().into_iter().nth(self.action) else {
            return;
        };
        self.perform(deed);
    }

    fn perform(&mut self, deed: Deed) {
        match deed {
            Deed::Sign(deed) => self.sign(deed),
            Deed::Open(section) => {
                kprintln!("  settings    : opened '{}'", section.title());
                self.search.clear();
                self.go(section);
                self.on_sections = false;
                if theme::is_mobile() {
                    self.page_open = true;
                }
            }
            Deed::Mode(width, height) => {
                self.remembered = Some(crate::slot::request_screen_mode(width, height));
                self.mode_request = Some((width, height));
            }
            Deed::Scale(choice) => {
                theme::set_scale_choice(choice);
                self.request = Some(Request::Scale);
                self.report = Some(match super::prefs::store_scale(choice) {
                    Ok(()) => {
                        kprintln!("  settings    : scale {} saved", theme::scale_choice_tag(choice));
                        Report::ok(String::from("масштаб применён и запомнен"))
                    }
                    Err(err) => Report::bad(format!("масштаб не запомнен: {err}")),
                });
            }
            Deed::Theme(dark) => {
                if theme::set_dark(dark) {
                    self.theme_changed = true;
                }
                self.report = Some(match super::prefs::store_theme(dark) {
                    Ok(()) => {
                        kprintln!("  settings    : theme {} saved", if dark { "dark" } else { "light" });
                        Report::ok(String::from("тема запомнена"))
                    }
                    Err(err) => Report::bad(format!("тема применена, но не запомнена: {err}")),
                });
            }
            Deed::Accent(accent) => {
                if theme::set_accent(accent) {
                    self.theme_changed = true;
                }
                self.report = Some(match super::prefs::store_accent(accent) {
                    Ok(()) => {
                        kprintln!("  settings    : accent {} saved", accent.tag());
                        Report::ok(format!("акцент «{}» запомнен", accent.title()))
                    }
                    Err(err) => Report::bad(format!("акцент применён, но не запомнен: {err}")),
                });
            }
            Deed::Wallpaper(wall) => {
                // Картинка и цвет фона уступают обоям темы (22.11).
                if super::wallpaper::use_preset() | theme::set_wallpaper(wall) {
                    self.theme_changed = true;
                }
                self.report = Some(match super::prefs::store_wallpaper(wall) {
                    Ok(()) => {
                        kprintln!("  settings    : wallpaper {} saved", wall.tag());
                        Report::ok(format!("обои «{}» запомнены", wall.title()))
                    }
                    Err(err) => Report::bad(format!("обои применены, но не запомнены: {err}")),
                });
            }
            Deed::Background(deed) => {
                let (text, result) = super::wallpaper::apply(deed);
                // Стол целиком: другой фон — другие подписи значков.
                self.theme_changed = true;
                self.report = Some(match result {
                    Ok(()) => Report::ok(text),
                    Err(err) => Report::bad(format!("применено, но не запомнено: {err}")),
                });
            }
            Deed::TitleBar(height) => {
                if theme::set_title_h(height) {
                    self.title_changed = true;
                }
                self.report = Some(match super::prefs::store_title_bar(height) {
                    Ok(()) => {
                        kprintln!("  settings    : title bar {height} saved");
                        Report::ok(format!("высота заголовка {height} запомнена"))
                    }
                    Err(err) => Report::bad(format!("высота применена, но не запомнена: {err}")),
                });
            }
            Deed::ScreenOff(seconds) => {
                crate::power::set_screen_off_after(seconds);
                self.report = Some(match super::prefs::store_screen_off(seconds) {
                    Ok(()) => {
                        if seconds == 0 {
                            kprintln!("  settings    : screen off never saved");
                            Report::ok(String::from("экран не будет гаснуть сам"))
                        } else {
                            kprintln!("  settings    : screen off after {seconds} s saved");
                            Report::ok(format!("экран будет гаснуть через {}", pages::screen_off_text(seconds)))
                        }
                    }
                    Err(err) => Report::bad(format!("срок применён, но не запомнен: {err}")),
                });
            }
            Deed::Saver(deed) => {
                self.report = Some(match super::saver::apply(deed) {
                    Ok(said) => Report::ok(said),
                    Err(said) => Report::bad(said),
                });
            }
            Deed::ThemeSet(index) => {
                let Some(&(wall, dark, accent, name)) = pages::THEMES.get(usize::from(index)) else {
                    return;
                };
                let mut changed = super::wallpaper::use_preset();
                changed |= theme::set_wallpaper(wall);
                changed |= theme::set_dark(dark);
                changed |= theme::set_accent(accent);
                if changed {
                    self.theme_changed = true;
                }
                let result = super::prefs::store_wallpaper(wall).and_then(|()| super::prefs::store_theme(dark)).and_then(|()| super::prefs::store_accent(accent));
                kprintln!("  settings    : theme '{name}' ({}, {}, {})", wall.tag(), if dark { "dark" } else { "light" }, accent.tag());
                self.report = Some(match result {
                    Ok(()) => Report::ok(format!("тема «{name}» применена и запомнена")),
                    Err(err) => Report::bad(format!("тема применена, но не запомнена: {err}")),
                });
            }
            Deed::DesktopIcons => {
                self.request = Some(Request::DesktopIcons);
            }
            Deed::Remote(deed) => {
                self.report = Some(match remote::apply(deed) {
                    Ok(text) => Report::ok(String::from(text)),
                    Err(text) => Report::bad(text),
                });
            }
            Deed::Share(key, on) => {
                crate::net::lan::set_flag(key, on);
                kprintln!("  settings    : {key} = {}", if on { "on" } else { "off" });
                self.report = Some(Report::ok(String::from(match (key, on) {
                    (crate::net::lan::KEY_DISCOVERY, true) => "сетевое обнаружение включено",
                    (crate::net::lan::KEY_DISCOVERY, false) => "сетевое обнаружение выключено: компьютер не ищет других и не отвечает на своё имя",
                    (crate::net::lan::KEY_PASSWORD_PROTECTED, true) => "парольная защита включена",
                    (crate::net::lan::KEY_PASSWORD_PROTECTED, false) => "парольная защита выключена",
                    _ => "сохранено",
                })));
            }
            Deed::SystemSounds(on) => {
                self.report = Some(match super::sounds::set_enabled(on) {
                    Ok(said) => Report::ok(said),
                    Err(said) => Report::bad(said),
                });
            }
            Deed::HearSound(cue) => {
                kprintln!("  settings    : hear the {} sound", cue.name());
                super::sounds::play(cue);
            }
            Deed::SendReport => {
                // The page shows the answer itself (greyed button + result
                // line, `panicdump::bug_ui`); a second press while it waits
                // does nothing.
                let ui = crate::panicdump::bug_ui();
                if ui.sending || ui.wait_minutes > 0 {
                    self.report = None;
                } else {
                    self.report = match crate::panicdump::spawn_bugreport("report") {
                        Ok(_) => {
                            crate::panicdump::bug_ui_mark_sending();
                            None
                        }
                        Err(err) => Some(Report::bad(format!("bugreport не запустился: {err}"))),
                    };
                }
            }
            Deed::SaveReport => {
                let ui = crate::panicdump::bug_ui();
                if ui.sending || ui.file_wait_minutes > 0 {
                    self.report = None;
                } else {
                    let line = format!("save {}", super::context::desktop_dir());
                    self.report = match crate::panicdump::spawn_bugreport(&line) {
                        Ok(_) => {
                            crate::panicdump::bug_ui_mark_saving();
                            None
                        }
                        Err(err) => Some(Report::bad(format!("bugreport не запустился: {err}"))),
                    };
                }
            }
            Deed::ShowSent => {
                self.report = Some(if crate::panicdump::file_exists(crate::panicdump::SENT_LOG) {
                    pages::run(&format!("/bin/notepad {}", crate::panicdump::SENT_LOG), "Блокнот")
                } else {
                    Report::ok(String::from("Пока ничего не отправлено"))
                });
            }
            Deed::ShowDump => {
                self.report = Some(pages::run(&format!("/bin/notepad {}", crate::panicdump::TEXT_PATH), "Блокнот"));
            }
            Deed::BootLog(on) => {
                self.report = Some(match super::prefs::set_boot_verbose(on) {
                    Ok(said) => Report::ok(said),
                    Err(said) => Report::bad(said),
                });
            }
            Deed::Panel(pref, on) => {
                super::panel::set_shows(pref, on);
                self.request = Some(Request::Panel);
                let tag = match pref {
                    PanelPref::Uptime => "uptime",
                    PanelPref::Date => "date",
                    PanelPref::Labels => "labels",
                    PanelPref::Animations => "animations",
                };
                self.report = Some(match super::prefs::store_panel(pref, on) {
                    Ok(()) => {
                        kprintln!("  settings    : panel {tag} {} saved", if on { "on" } else { "off" });
                        Report::ok(String::from("панель запомнила"))
                    }
                    Err(err) => Report::bad(format!("применено, но не запомнено: {err}")),
                });
            }
            Deed::Taskbar(deed) => {
                self.request = Some(Request::Panel);
                let (text, result) = super::deskcfg::apply_taskbar(deed);
                kprintln!("  settings    : taskbar {}", super::deskcfg::describe());
                self.report = Some(match result {
                    Ok(()) => Report::ok(text),
                    Err(err) => Report::bad(format!("применено, но не запомнено: {err}")),
                });
            }
            Deed::Look(deed) => {
                use super::look;
                let title_before = super::window::Window::chrome_key();
                let (text, result) = match deed {
                    LookDeed::Preset(preset) => {
                        look::apply_preset(preset);
                        (format!("набор «{}» применён и запомнен", pages::preset_title(preset)), look::store())
                    }
                    LookDeed::Flag(flag, on) => {
                        look::set(flag, on);
                        (String::from(if on { "включено и запомнено" } else { "выключено и запомнено" }), look::store())
                    }
                    LookDeed::Depth(bits) => {
                        look::set_depth(bits);
                        (format!("глубина цвета: {}", look::depth_title(look::depth())), look::store_depth())
                    }
                };
                // Перерисовать всё: рамки окон, тени, кадр в новой глубине.
                self.theme_changed = true;
                // Классика — другая высота заголовка (22.11): окна пересобрать.
                if super::window::Window::chrome_key() != title_before {
                    self.title_changed = true;
                }
                kprintln!("  settings    : look {}", look::describe());
                self.report = Some(match result {
                    Ok(()) => Report::ok(text),
                    Err(err) => Report::bad(format!("применено, но не запомнено: {err}")),
                });
            }
            Deed::IconTheme(index) => {
                super::appicon::set_theme(index);
                let result = super::appicon::store();
                // Перерисовать всё: стол, «Пуск», панель, окна программ.
                self.theme_changed = true;
                let title = mini_ui::image::ICON_THEMES.get(usize::from(index)).map_or("", |theme| theme.1);
                kprintln!("  settings    : icon theme {}", mini_ui::image::icon_theme_id());
                self.report = Some(match result {
                    Ok(()) => Report::ok(format!("значки «{title}» применены и запомнены")),
                    Err(err) => Report::bad(format!("применено, но не запомнено: {err}")),
                });
            }
            Deed::Start(deed) => {
                let (text, result) = super::deskcfg::apply_start(deed);
                kprintln!("  settings    : start {}", super::deskcfg::describe_start());
                self.report = Some(match result {
                    Ok(()) => Report::ok(text),
                    Err(err) => Report::bad(format!("применено, но не запомнено: {err}")),
                });
            }
            Deed::Layout(layout) => {
                crate::input::keymap::set_layout(layout);
                self.request = Some(Request::Panel);
                self.report = Some(match crate::input::keymap::store_layout(layout) {
                    Ok(()) => {
                        kprintln!("  settings    : keyboard {} saved", layout.tag());
                        Report::ok(format!("раскладка «{}» запомнена", layout.name()))
                    }
                    Err(err) => Report::bad(format!("раскладка включена, но не запомнена: {err}")),
                });
            }
            Deed::Touch(deed) => {
                let mut now = crate::arch::touch_settings();
                let (key, on) = match deed {
                    TouchDeed::Scroll(on) => {
                        now.scroll = on;
                        ("touch_scroll", on)
                    }
                    TouchDeed::Natural(on) => {
                        now.natural = on;
                        ("touch_natural", on)
                    }
                    TouchDeed::Tap(on) => {
                        now.tap = on;
                        ("touch_tap", on)
                    }
                };
                crate::arch::set_touch_settings(now);
                self.report = Some(match super::prefs::store_line(key, if on { "on" } else { "off" }) {
                    Ok(()) => {
                        kprintln!("  settings    : touchpad {key} {}", if on { "on" } else { "off" });
                        Report::ok(String::from("настройка тачпада запомнена"))
                    }
                    Err(err) => Report::bad(format!("настройка применена, но не запомнена: {err}")),
                });
            }
            Deed::RtcLocal(local) => {
                let what = if local { "местное время" } else { "UTC" };
                self.report = Some(match crate::time::set_rtc_local(local) {
                    Ok(()) => Report::ok(format!("аппаратные часы: {what} — запомнено")),
                    Err(err) => Report::bad(format!("аппаратные часы: {what} не записано: {err}")),
                });
                self.request = Some(Request::Panel);
            }
            Deed::Timezone(minutes) => {
                let text = crate::time::zone_text(minutes);
                self.report = Some(match crate::time::set_timezone(minutes) {
                    Ok(()) => Report::ok(format!("часовой пояс {text} применён и запомнен")),
                    Err(err) => Report::bad(format!("{text} не записан: {err}")),
                });
                self.request = Some(Request::Panel);
            }
            // The PC (03.12): a network opens under its row as in Windows —
            // «Подключаться автоматически», the key of a new secured one,
            // «Подключиться» or «Отключиться».
            Deed::WifiPick(ssid) if !theme::is_mobile() => self.wifi_pick(&ssid),
            Deed::WifiList => {
                self.net.wifi_list = !self.net.wifi_list;
                kprintln!("  settings    : wi-fi list {}", if self.net.wifi_list { "shown" } else { "folded" });
                if self.net.wifi_list {
                    crate::wifi::rescan();
                }
            }
            Deed::WifiAutoDraft => self.net.wifi_auto = !self.net.wifi_auto,
            Deed::WifiAuto(ssid, on) => {
                crate::wifi::set_auto(&ssid, on);
                kprintln!("  settings    : wi-fi '{ssid}' auto {}", u8::from(on));
                let what = if on { "подключаться автоматически" } else { "подключаться только вручную" };
                self.report = Some(Report::ok(format!("«{ssid}»: {what}")));
            }
            Deed::WifiDisconnect => {
                crate::wifi::disconnect();
                crate::wifi::bump();
                kprintln!("  settings    : wi-fi disconnect");
                self.report = Some(Report::ok(String::from("Wi-Fi отключён от сети")));
            }
            Deed::WifiPick(ssid) if crate::wifi::connected().as_deref() == Some(ssid.as_str()) => {
                self.report = Some(Report::ok(format!("уже подключено к «{ssid}»")));
            }
            Deed::WifiPick(ssid) if crate::wifi::saved_password(&ssid).is_some() => {
                // Запомненная сеть — без пароля, как у телефонов.
                let password = crate::wifi::saved_password(&ssid).unwrap_or_default();
                self.net.wifi_ssid = None;
                self.net.editing = None;
                kprintln!("  settings    : wi-fi connect to saved '{ssid}'");
                self.report = Some(match crate::wifi::connect(&ssid, &password) {
                    Ok(()) => Report::ok(format!("подключаюсь к «{ssid}»…")),
                    Err(err) => Report::bad(format!("к «{ssid}» не подключиться: {err}")),
                });
            }
            Deed::WifiForget(ssid) => {
                crate::wifi::forget(&ssid);
                kprintln!("  settings    : wi-fi forget '{ssid}'");
                self.report = Some(Report::ok(format!("сеть «{ssid}» забыта")));
            }
            Deed::WifiPick(ssid) => {
                // Та же сеть — свернуть; другая — открыть её поле пароля.
                if self.net.wifi_ssid.as_deref() == Some(ssid.as_str()) {
                    self.net.wifi_ssid = None;
                    self.net.editing = None;
                } else {
                    self.net.wifi_ssid = Some(ssid.clone());
                    self.net.wifi_password.clear();
                    self.net.editing = Some(Field::WifiPassword);
                }
                self.report = None;
            }
            Deed::WifiConnect => {
                self.net.editing = None;
                self.wifi_connect();
            }
            Deed::WifiScan => {
                crate::wifi::rescan();
                self.report = Some(Report::ok(String::from("ищу сети — список обновится сам")));
            }
            Deed::WifiOn => {
                crate::wifi::enable();
                kprintln!("  settings    : wi-fi enable requested");
                self.report = Some(Report::ok(String::from("Wi-Fi включается — страница обновится сама")));
            }
            Deed::WifiOff => {
                crate::wifi::disable();
                kprintln!("  settings    : wi-fi disable requested");
                self.report = Some(Report::ok(String::from("Wi-Fi выключен")));
            }
            Deed::NetDhcp => {
                self.net.auto_ip = true;
                self.net.ip_touched = true;
                self.net.editing = None;
                kprintln!("  settings    : ipv4 form auto_ip=true auto_dns={}", self.net.auto_dns);
                self.report = Some(Report::ok(String::from("выбрано «автоматически» — нажмите «Применить»")));
            }
            Deed::NetStatic => {
                self.net.auto_ip = false;
                // Адрес вручную — и DNS вручную, как в Windows: раздать его
                // больше некому.
                self.net.auto_dns = false;
                self.net.ip_touched = true;
                self.net.editing = Some(Field::Ip(IP_ADDRESS));
                self.net.ip[IP_ADDRESS].enter();
                kprintln!("  settings    : ipv4 form auto_ip=false auto_dns=false");
                self.report = None;
            }
            Deed::NetDnsAuto => {
                if self.net.auto_ip {
                    self.net.auto_dns = true;
                    self.net.ip_touched = true;
                    if matches!(self.net.editing, Some(Field::Ip(n)) if n >= IP_DNS1) {
                        self.net.editing = None;
                    }
                    kprintln!("  settings    : ipv4 form auto_ip=true auto_dns=true");
                } else {
                    self.report = Some(Report::bad(String::from("при IP-адресе вручную DNS-серверы тоже задаются вручную")));
                }
            }
            Deed::NetDnsManual => {
                self.net.auto_dns = false;
                self.net.ip_touched = true;
                self.net.editing = Some(Field::Ip(IP_DNS1));
                self.net.ip[IP_DNS1].enter();
                kprintln!("  settings    : ipv4 form auto_ip={} auto_dns=false", self.net.auto_ip);
                self.report = None;
            }
            Deed::NetDiag => {
                let (fine, why) = crate::net::adapter::diagnose_and_renew();
                kprintln!("  settings    : diagnostics: {}: {why}", if fine { "ok" } else { "problem" });
                self.report = Some(if fine { Report::ok(why) } else { Report::bad(why) });
            }
            Deed::NetEdit(field) => {
                if let Field::Ip(index) = field {
                    if !self.net.ip_enabled(index) {
                        return;
                    }
                    if self.net.editing != Some(field) {
                        self.net.ip[index].enter();
                    }
                }
                self.net.editing = Some(field);
                self.report = None;
            }
            Deed::NetApply => self.apply_network(),
            Deed::CheckDisks => {
                // Только проверка, без починки: чинить том под работающим
                // редактором нельзя — см. `fsck` в `shell.rs`.
                let mut problems = 0usize;
                let mut volumes = 0usize;
                for (point, result) in crate::fs::check_all() {
                    match result {
                        Some(Ok(summary)) => {
                            volumes += 1;
                            problems += summary.problems.len() + summary.dropped;
                            kprintln!(
                                "  settings    : fsck {point}: {} problem(s)",
                                summary.problems.len() + summary.dropped
                            );
                        }
                        Some(Err(err)) => {
                            volumes += 1;
                            problems += 1;
                            kprintln!("  settings    : fsck {point}: {err}");
                        }
                        None => {}
                    }
                }
                self.report = Some(if problems == 0 {
                    Report::ok(format!("проверено томов: {volumes}, замечаний нет"))
                } else {
                    Report::bad(format!("замечаний: {problems}. Починить можно только при загрузке"))
                });
            }
            // Windows Update (03.12): the program runs as root without a
            // terminal and tells the kernel what it does; the page shows it.
            Deed::CheckUpdates => self.report = pages::update_run("check", user_abi::UPDATE_PHASE_CHECKING),
            Deed::InstallUpdate => self.report = pages::update_run("install", user_abi::UPDATE_PHASE_DOWNLOADING),
            Deed::DriverOffer(index) => {
                self.report = Some(match self.cache.drivers.offers.get(index) {
                    Some(offer) => {
                        let verb = if offer.kind == "update" { "update" } else { "find" };
                        let said = format!(
                            "Служба drvd ставит {} {} для устройства {}; ход — в диспетчере устройств",
                            offer.package, offer.version, offer.id
                        );
                        pages::ask_drvd(verb, &offer.id, &said)
                    }
                    None => Report::bad(String::from("предложение устарело — откройте страницу заново")),
                });
            }
            Deed::DriversCheck => {
                self.report = Some(pages::ask_drvd(
                    "check",
                    "",
                    "Служба drvd спрашивает каталог драйверов; список обновится, когда он ответит",
                ));
            }
            Deed::ChooseFile => {
                let found = pages::available();
                let empty = found.is_empty();
                if self.page != Section::Packages {
                    self.go(Section::Packages);
                }
                self.programs = Programs::Choose(found);
                self.action = 0;
                self.report =
                    empty.then(|| Report::bad("файлов .fpk не нашлось ни в /media, ни дома".to_string()));
            }
            Deed::Install(path) => {
                // Пакет с носителя — по имени: так `pkg` сам ставит и его
                // зависимости (имя файла до последнего `-`, как его ищет `pkg`).
                let by_name = path
                    .strip_prefix("/media/")
                    .and_then(|file| file.strip_suffix(".fpk"))
                    .and_then(|stem| stem.rsplit_once('-').map(|(name, _)| name))
                    .filter(|name| !name.is_empty() && !name.contains('/'));
                let line = match by_name {
                    Some(name) => format!("/bin/pkg install {name}"),
                    None => format!("/bin/pkg install {path}"),
                };
                self.fresh_package = by_name.map(String::from);
                self.report = Some(pages::run(&line, "pkg install"));
                self.programs = Programs::List;
                self.action = 0;
            }
            Deed::AskRemove(name) => {
                kprintln!("  settings    : asks to remove '{name}'");
                self.programs = Programs::Confirm(name);
                self.action = 0;
                self.report = None;
            }
            Deed::Remove(name) => {
                let line = format!("/bin/pkg remove {name}");
                self.report = Some(pages::run(&line, "pkg remove"));
                self.programs = Programs::List;
                self.action = 0;
            }
            Deed::BackToList => {
                self.programs = Programs::List;
                self.action = 0;
                self.report = None;
                self.cache.packages = Some(pages::packages());
            }
            Deed::Shutdown => self.request = Some(Request::Shutdown),
            Deed::Restart => self.request = Some(Request::Restart),
            Deed::Launch(path) => self.report = Some(pages::run(path, path)),
            Deed::Run(line) => self.report = Some(pages::run(&line, "Proton")),
            Deed::NetOpen(path) => self.report = Some(pages::run(&format!("/bin/netlogon --open {path}"), "Обзор сети")),
            Deed::PickOutput(index) => {
                self.displays.select(index);
                kprintln!("  settings    : display {} selected", index + 1);
            }
            Deed::Project(only) => {
                self.displays.project(only);
                match only {
                    Some(index) => kprintln!("  settings    : show only on display {}", index + 1),
                    None => kprintln!("  settings    : extend to all displays"),
                }
            }
            Deed::MakePrimary => self.displays.make_primary(),
            Deed::OutList(list) => {
                self.displays.open = if self.displays.open == Some(list) { None } else { Some(list) };
                if self.displays.open.is_some() {
                    kprintln!("  settings    : display {} offers {}", self.displays.selected + 1, self.displays.offer());
                }
            }
            Deed::OutMode(w, h) => {
                self.displays.set_resolution(w, h);
                kprintln!("  settings    : display {} resolution {w}x{h}", self.displays.selected + 1);
                self.focus_on(&Deed::OutList(displays::List::Resolution));
            }
            Deed::OutRate(mhz) => {
                self.displays.set_refresh(mhz);
                kprintln!("  settings    : display {} refresh {}.{:03} Hz", self.displays.selected + 1, mhz / 1000, mhz % 1000);
                self.focus_on(&Deed::OutList(displays::List::Refresh));
            }
            Deed::DisplaysApply => {
                match self.displays.apply(crate::time::uptime_ms()) {
                    Ok(layout) => {
                        kprintln!("  settings    : displays applied: {layout}");
                        self.report = None;
                    }
                    Err(why) => self.report = Some(Report::bad(why)),
                }
                // Фокус — на «Сохранить»: Enter сразу отвечает «да».
                self.action = 0;
                self.scroll = 0;
            }
            Deed::DisplaysIdentify => {
                kprintln!("  settings    : identify displays");
                crate::ui::identify_monitors(0);
            }
            Deed::DisplaysCancel => {
                self.displays = displays::Displays::load();
                kprintln!("  settings    : display changes cancelled");
                self.report = None;
            }
            Deed::DisplaysKeep => {
                self.report = Some(match self.displays.keep() {
                    Ok(text) => {
                        kprintln!("  settings    : displays saved: outputs={text}");
                        Report::ok(String::from("параметры дисплея сохранены"))
                    }
                    Err((text, err)) => {
                        kprintln!("  settings    : displays saved until reboot only ({err}): outputs={text}");
                        Report::bad(format!("сохранено до перезагрузки: файл не записан ({err})"))
                    }
                });
                self.action = 0;
            }
            Deed::DisplaysRevert => {
                if self.displays.revert() {
                    kprintln!("  settings    : displays reverted");
                    self.report = Some(Report::ok(String::from("прежние параметры дисплея возвращены")));
                }
                self.action = 0;
            }
            Deed::OpenWith(ext) => {
                // По кругу — в порядке подписей, а не списка: выбранная
                // программа в списке всегда первая, и «следующая» по нему
                // ходила бы между двумя.
                let mut choices = super::file_handlers(&format!("file.{ext}"));
                let current = choices.first().map(|(_, command)| command.clone());
                choices.sort_by(|a, b| a.0.cmp(&b.0));
                let at = choices.iter().position(|(_, command)| Some(command) == current.as_ref()).unwrap_or(0);
                if let Some((name, command)) = choices.get((at + 1) % choices.len().max(1)).cloned() {
                    self.report = Some(match super::prefs::store_open_with(ext, &command) {
                        Ok(()) => {
                            kprintln!("  settings    : .{ext} files open with '{command}'");
                            Report::ok(format!(".{ext} — {name}"))
                        }
                        Err(err) => Report::bad(format!("не запомнено: {err}")),
                    });
                }
            }
        }
        self.scroll = self.scroll.max(0);
    }

    /// Нарисовать окно целиком.
    pub fn draw(&self, surface: &mut Surface, area: Rect, ctx: Ctx) {
        self.seen.set(Some(Seen { area, ctx }));
        let layout = self.run(ctx, area, Some(surface));
        // «Применить» «Сети» (11.12) — для сценариев стенда: где кнопка, в
        // точках содержимого окна; пишется, когда она сдвинулась.
        if self.page == Section::Network {
            if let Some(hit) = layout.hits.iter().find(|hit| matches!(hit.spot, Spot::Deed(Deed::NetApply))) {
                let at = (hit.rect.x + hit.rect.w as i32 / 2 - area.x, hit.rect.y + hit.rect.h as i32 / 2 - area.y);
                if self.apply_logged.get() != Some(at) {
                    self.apply_logged.set(Some(at));
                    kprintln!("  settings    : network apply at {},{}", at.0, at.1);
                }
            }
        }
    }

    // ── Один проход ──────────────────────────────────────────────────────────

    fn run(&self, ctx: Ctx, area: Rect, surface: Option<&mut Surface>) -> Layout {
        let mut pass = Pass {
            ctx,
            surface,
            hits: Vec::new(),
            focus: (!self.on_sections).then_some(self.action),
            order: Vec::new(),
            top: area.y,
            limit: area.bottom(),
            extent: area.y,
        };
        let mut top = area.y;
        if area.w != 0 && area.h != 0 {
            let background = ctx.under;
            pass.on(|s| s.fill(area, background));
            if theme::is_mobile() {
                if self.page_open {
                    let header_h = ctx.px(56);
                    self.mobile_header(&mut pass, Rect::new(area.x, area.y, area.w, header_h));
                    let body = Rect::new(area.x, area.y + header_h as i32, area.w, area.h.saturating_sub(header_h));
                    top = self.content(&mut pass, body);
                } else {
                    self.mobile_list(&mut pass, area);
                }
            } else {
                let side_w = ctx.px(270).min(area.w / 2);
                self.sidebar(&mut pass, Rect::new(area.x, area.y, side_w, area.h));
                let body = Rect::new(area.x + side_w as i32, area.y, area.w.saturating_sub(side_w), area.h);
                top = self.content(&mut pass, body);
            }
        }
        Layout { hits: pass.hits, order: pass.order, top, limit: pass.limit, extent: pass.extent, scroll: self.scroll }
    }

    /// Телефон: заголовок открытой страницы — стрелка назад и имя.
    fn mobile_header(&self, pass: &mut Pass, area: Rect) {
        let ctx = pass.ctx;
        let p = ctx.palette;
        let pad = ctx.px(16) as i32;
        let size = ctx.px(36);
        let back = Rect::new(area.x + pad, area.y + (area.h as i32 - size as i32) / 2, size, size);
        let radius = ctx.px(12);
        pass.on(|s| {
            mini_ui::draw::rounded(s, back, radius, p.btn.color, p.btn.alpha);
            mini_ui::draw::rounded_stroke(s, back, radius, p.btnline.color, p.btnline.alpha);
        });
        let glyph = ctx.px(18);
        pass.icon(Fi::ChevronLeft, back.x + (size - glyph) as i32 / 2, back.y + (size - glyph) as i32 / 2, glyph, p.ink2);
        pass.hit(Rect::new(area.x, area.y, ctx.px(160).min(area.w), area.h), Spot::Back);
        let text_x = back.right() + ctx.px(12) as i32;
        let room = (area.right() - pad - text_x).max(0) as u32;
        let y = paint::baseline(ctx, Role::Title, area);
        pass.text(Role::Title, text_x, y, room, self.page.title(), p.ink);
        let edge = p.line;
        pass.on(|s| mini_ui::draw::hline(s, area.x, area.bottom() - 1, area.w, edge.color, edge.alpha));
    }

    /// Телефон: список разделов — карточка сеанса и две группы.
    fn mobile_list(&self, pass: &mut Pass, area: Rect) {
        let ctx = pass.ctx;
        let p = ctx.palette;
        let pad = ctx.px(16) as i32;
        let x = area.x + pad;
        let w = area.w.saturating_sub(ctx.px(32));
        let mut y = area.y + ctx.px(18) as i32;

        pass.text(Role::Heading, x + ctx.px(4) as i32, y, w, "Настройки", p.ink);
        y += line_h(ctx, Role::Heading) + ctx.px(16) as i32;

        let card = Rect::new(x, y, w, ctx.px(64));
        let radius = ctx.px(18);
        pass.on(|s| {
            mini_ui::draw::horizontal_gradient(s, card, radius, ctx.flat(p.sel1), ctx.flat(p.sel2), 255);
            mini_ui::draw::rounded_stroke(s, card, radius, p.accedge, 255);
        });
        let avatar = Rect::new(card.x + ctx.px(14) as i32, card.y + ctx.px(14) as i32, ctx.px(36), ctx.px(36));
        let name = pages::session_name();
        let uid = crate::user::session::credentials().uid;
        pages::avatar(pass, avatar, &name);
        let text_x = avatar.right() + ctx.px(12) as i32;
        let room = (card.right() - ctx.px(36) as i32 - text_x).max(0) as u32;
        let lines = line_h(ctx, Role::Title) + line_h(ctx, Role::MonoSmall);
        let top = card.y + (card.h as i32 - lines) / 2;
        pass.text(Role::Title, text_x, top, room, &name, p.ink);
        let sub = format!("uid {uid} \u{00b7} {} {}", crate::arch::ARCH_NAME, crate::version_text());
        pass.text(Role::MonoSmall, text_x, top + line_h(ctx, Role::Title), room, &sub, p.ink4);
        pass.hit(card, Spot::Nav(Section::Accounts));
        y = card.bottom() + ctx.px(18) as i32;

        // Геометрия та же, что до 69b: на неё стоит прицел сценария `phone`.
        let groups: [(&str, &[Section]); 2] = [
            ("УСТРОЙСТВО", &[Section::Display, Section::Time, Section::Network]),
            (
                "СИСТЕМА",
                &[Section::Storage, Section::Packages, Section::Update, Section::Colors, Section::Power, Section::About],
            ),
        ];
        let row_h = ctx.px(46);
        for (caption, sections) in groups {
            pass.on(|s| {
                paint::caps(ctx, s, x + ctx.px(4) as i32, y, caption);
            });
            y += line_h(ctx, Role::MonoCaps) + ctx.px(10) as i32;
            for section in sections.iter().copied() {
                let rect = Rect::new(x, y, w, row_h);
                if !pass.visible(rect) {
                    break;
                }
                let r = ctx.px(16);
                pass.on(|s| {
                    mini_ui::draw::rounded(s, rect, r, p.card.color, p.card.alpha);
                    mini_ui::draw::rounded_stroke(s, rect, r, p.line2.color, p.line2.alpha);
                });
                let glyph = ctx.px(20);
                let tint = section.tint();
                pass.icon(section.icon(), rect.x + ctx.px(16) as i32, rect.y + (row_h - glyph) as i32 / 2, glyph, tint);
                let text_x = rect.x + ctx.px(54) as i32;
                let room = (rect.right() - ctx.px(36) as i32 - text_x).max(0) as u32;
                let lines = line_h(ctx, Role::Title) + line_h(ctx, Role::Caption);
                let top = rect.y + (rect.h as i32 - lines) / 2;
                pass.text(Role::Title, text_x, top, room, section.title(), p.ink);
                pass.text(Role::Caption, text_x, top + line_h(ctx, Role::Title), room, section.blurb(), p.ink4);
                let chev = ctx.px(16);
                pass.icon(Fi::ChevronRight, rect.right() - ctx.px(30) as i32, rect.y + (row_h - chev) as i32 / 2, chev, p.ink4);
                pass.hit(rect, Spot::Nav(section));
                y += (row_h + ctx.px(4)) as i32;
            }
            y += ctx.px(10) as i32;
        }
    }

    /// Боковая колонка: карточка сеанса, поиск, разделы.
    fn sidebar(&self, pass: &mut Pass, area: Rect) {
        let ctx = pass.ctx;
        let p = ctx.palette;
        let fill = ctx.flat(p.panel);
        pass.on(|s| s.fill(area, fill));
        let edge = p.line;
        let edge_x = area.right() - 1;
        pass.on(|s| mini_ui::draw::vline(s, edge_x, area.y, area.h, edge.color, edge.alpha));
        let inner = ctx.on(fill);

        let pad = ctx.px(12) as i32;
        let x = area.x + pad;
        let w = area.w.saturating_sub(ctx.px(24));

        // ── Сеанс ────────────────────────────────────────────────────────────
        let avatar_d = ctx.px(48);
        let avatar = Rect::new(x + ctx.px(6) as i32, area.y + ctx.px(20) as i32, avatar_d, avatar_d);
        let name = pages::session_name();
        pages::avatar(pass, avatar, &name);
        let text_x = avatar.right() + ctx.px(14) as i32;
        let room = (area.right() - pad - text_x).max(0) as u32;
        let lines = line_h(ctx, Role::Strong) + ctx.px(2) as i32 + line_h(ctx, Role::Caption);
        let ty = avatar.y + (avatar_d as i32 - lines) / 2;
        pass.text(Role::Strong, text_x, ty, room, &name, p.ink);
        let sub = if crate::user::session::credentials().uid == 0 {
            "Администратор системы"
        } else {
            "Локальная учётная запись"
        };
        pass.text(Role::Caption, text_x, ty + line_h(ctx, Role::Strong) + ctx.px(2) as i32, room, sub, p.ink4);
        pass.hit(Rect::new(x, avatar.y, w, avatar_d), Spot::Nav(Section::Accounts));

        // ── Найти параметр ───────────────────────────────────────────────────
        let field = Rect::new(x, avatar.bottom() + ctx.px(18) as i32, w, ctx.px(36));
        let radius = ctx.px(6);
        let searching = !self.search.is_empty();
        pass.on(|s| {
            mini_ui::draw::rounded(s, field, radius, inner.flat(p.sunk), 255);
            mini_ui::draw::rounded_stroke(s, field, radius, p.line2.color, p.line2.alpha);
            let ink = if searching || self.on_sections { p.acc } else { p.ink5 };
            mini_ui::draw::hline(s, field.x + 2, field.bottom() - 2, field.w.saturating_sub(4), ink, 255);
            mini_ui::draw::hline(s, field.x + 2, field.bottom() - 1, field.w.saturating_sub(4), ink, 255);
        });
        let glyph = ctx.px(16);
        pass.icon(Fi::Search, field.x + ctx.px(12) as i32, field.y + (field.h - glyph) as i32 / 2, glyph, p.ink4);
        let tx = field.x + ctx.px(38) as i32;
        let room = (field.right() - tx - ctx.px(8) as i32).max(0) as u32;
        if searching {
            pass.text(Role::Body, tx, paint::baseline(ctx, Role::Body, field), room, &self.search, p.ink);
            let width = ctx.face(Role::Body).width(&self.search).min(room);
            let caret = Rect::new(tx + width as i32 + 1, field.y + ctx.px(9) as i32, ctx.px(2), field.h.saturating_sub(ctx.px(18)));
            pass.on(|s| s.fill(caret, p.acc));
        } else {
            pass.text(Role::Body, tx, paint::baseline(ctx, Role::Body, field), room, "Найти параметр", p.ink5);
        }
        pass.hit(field, Spot::Search);

        // ── Разделы ──────────────────────────────────────────────────────────
        let bottom = area.bottom() - ctx.px(8) as i32;
        let mut y = field.bottom() + ctx.px(14) as i32;
        // Тринадцать строк обязаны поместиться все: прокрутки у колонки нет, и
        // раздел, уехавший под нижний край, не открыть ни мышью, ни глазами.
        // На экране в 720 точек строка сжимается с 38 до того, что влезает.
        let room = (bottom - y).max(0) as u32;
        let row_h = (room / NAV.len() as u32).saturating_sub(ctx.px(2)).clamp(ctx.px(26), ctx.px(38));
        let current = (!searching).then(|| self.page.top());
        for section in NAV {
            let rect = Rect::new(x, y, w, row_h);
            y += (row_h + ctx.px(2)) as i32;
            if rect.bottom() > bottom {
                continue;
            }
            let chosen = current == Some(section);
            if chosen {
                let r = kit::nav_radius(ctx);
                pass.on(|s| {
                    mini_ui::draw::rounded(s, rect, r, inner.flat(p.btn), 255);
                    if self.on_sections {
                        mini_ui::draw::rounded_stroke(s, rect, r, p.accedge, 255);
                    }
                    let mark = Rect::new(rect.x, rect.y + ctx.px(11) as i32, ctx.px(3), rect.h.saturating_sub(ctx.px(22)));
                    mini_ui::draw::rounded(s, mark, ctx.px(2), p.acc, 255);
                });
            }
            let glyph = ctx.px(20);
            let tint = section.tint();
            pass.icon(section.icon(), rect.x + ctx.px(14) as i32, rect.y + (row_h - glyph) as i32 / 2, glyph, tint);
            let text_x = rect.x + ctx.px(46) as i32;
            let room = (rect.right() - ctx.px(8) as i32 - text_x).max(0) as u32;
            let ink = if chosen { p.ink } else { p.ink2 };
            pass.text(Role::Body, text_x, paint::baseline(ctx, Role::Body, rect), room, section.title(), ink);
            pass.hit(rect, Spot::Nav(section));
        }
    }

    /// Правая часть: заголовок, страница, низ. Возвращает верх прокрутки.
    fn content(&self, pass: &mut Pass, area: Rect) -> i32 {
        let ctx = pass.ctx;
        let p = ctx.palette;
        let pad = ctx.px(32);
        if area.w <= pad * 2 || area.h <= pad * 2 {
            return area.y;
        }
        let full = Rect::new(area.x + pad as i32, area.y, area.w - pad * 2, area.h);
        // Колонка страницы: карточки тянутся во всю ширину, как у
        // «Параметров» Windows 11, но не шире 1100 точек макета — на окне во
        // весь развёрнутый экран 2560 строка в две тысячи точек отрывала бы
        // значение справа от подписи слева. Шире — колонка встаёт по центру
        // места страницы вместе с заголовком и низом (21.11, Роман: у
        // Windows 11 так, clip-1); на узком окне она его заполняет (clip-2).
        let w = full.w.min(ctx.px(1100));
        let main = Rect::new(full.x + ((full.w - w) / 2) as i32, full.y, w, full.h);

        // ── Заголовок (не прокручивается) ────────────────────────────────────
        let mut y = main.y + ctx.px(22) as i32;
        if !theme::is_mobile() {
            let heading = self.heading();
            let mut x = main.x;
            if let (Some(parent), true) = (self.page.parent(), self.search.is_empty()) {
                // Хлебная крошка: «Система › Дисплей». Щелчок по родителю — назад.
                let pw = ctx.face(Role::Heading).width(parent.heading());
                pass.text(Role::Heading, x, y, pw, parent.heading(), p.ink4);
                pass.hit(Rect::new(x, y, pw, line_h(ctx, Role::Heading) as u32), Spot::Back);
                x += pw as i32 + ctx.px(8) as i32;
                let glyph = ctx.px(20);
                pass.icon(Fi::ChevronRight, x, y + (line_h(ctx, Role::Heading) - glyph as i32) / 2, glyph, p.ink4);
                x += (glyph + ctx.px(8)) as i32;
            }
            let room = (main.right() - x).max(0) as u32;
            pass.text(Role::Heading, x, y, room, &heading, p.ink);
            y += line_h(ctx, Role::Heading) + ctx.px(14) as i32;
        } else {
            y = main.y + ctx.px(12) as i32;
        }

        // ── Низ: ответ последнего действия и кнопки разговора ────────────────
        let buttons = self.buttons();
        let bottom_h = if buttons.is_empty() && self.report.is_none() { ctx.px(8) } else { ctx.px(58) };
        let top = y;
        pass.top = top;
        pass.limit = main.bottom() - bottom_h as i32;

        // ── Страница ─────────────────────────────────────────────────────────
        let start = top - self.scroll;
        if self.search.is_empty() {
            self.page_body(pass, main.x, start, w);
        } else {
            self.search_results(pass, main.x, start, w);
        }
        let extent = pass.extent;

        // Полоса прокрутки — тонкая, у правого края, только когда есть куда.
        let room = pass.limit - top;
        let full = extent + self.scroll - top;
        // 11.12: общая полоса стола (`mini_ui::kit::ScrollBar`, как в «Файлах»
        // и «Пуске»): её берут мышью, щелчок по дорожке - страница, под
        // указателем она толще. Раскладка запоминается для щелчка и наведения.
        self.bar_view.set(None);
        if full > room && room > 0 {
            // Правые 6 точек окна - край для растяжки (`EDGE_GRAB`): полоса
            // стоит левее него, иначе щелчок по ней тянул бы окно.
            let view = Rect::new(area.x, top, area.w.saturating_sub(ctx.px(8)), room as u32);
            // Запас 16 точек внизу - тот же, что в `clamp_scroll`.
            let content = (full + 16) as u32;
            self.bar_view.set(Some((view, content)));
            self.bar_scroll.set(self.scroll);
            if let Some(bar) = mini_ui::kit::ScrollBar::vertical(ctx, view, content, &self.bar_scroll) {
                // Для сценариев (`settings-scrollbar`): где бегунок, в точках
                // содержимого окна; пишется, когда меняется раскладка.
                if self.bar_logged.get() != Some((view, content)) && !self.bar_scroll.dragging() {
                    self.bar_logged.set(Some((view, content)));
                    let origin = self.seen.get().map_or((0, 0), |seen| (seen.area.x, seen.area.y));
                    kprintln!(
                        "  settings    : scroll thumb at {},{} (track {}x{}, page {})",
                        bar.thumb.x + bar.thumb.w as i32 / 2 - origin.0,
                        bar.thumb.y + bar.thumb.h as i32 / 2 - origin.1,
                        bar.track.w,
                        bar.track.h,
                        self.scroll
                    );
                }
                pass.on(|s| bar.draw(ctx, s, &self.bar_scroll));
            }
        }

        let limit = pass.limit;
        pass.top = area.y;
        pass.limit = main.bottom();
        // Кнопки — у правого края карточек, а не окна: на широком окне
        // «Применить» иначе уезжала далеко от того, что применяет.
        self.draw_footer(pass, Rect::new(main.x, limit, w, bottom_h), &buttons);
        pass.extent = extent;
        pass.limit = limit;
        top
    }

    /// Заголовок страницы. В «Пакетах» он говорит, о чём спрашивают сейчас.
    fn heading(&self) -> String {
        if !self.search.is_empty() {
            return format!("Результаты: «{}»", self.search);
        }
        match (self.page, &self.programs) {
            (Section::Packages, Programs::Choose(_)) => "Установка пакета".to_string(),
            (Section::Packages, Programs::Confirm(name)) => format!("Удалить {name}?"),
            (section, _) => section.heading().to_string(),
        }
    }

    /// Результаты поиска: страницы, в названии или словах которых есть запрос.
    fn search_results(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let query = self.search.to_lowercase();
        let query = query.trim();
        let mut y = y;
        let mut found = 0;
        // Сначала страницы, в чьём имени есть запрос, потом — те, где он
        // нашёлся в пояснении и словах: «usb» обязано первым дать
        // «USB-устройства», а не «Устройства» с их «Клавиатура и USB».
        let named = ALL.into_iter().filter(|section| section.title().to_lowercase().contains(query));
        let rest = ALL.into_iter().filter(|section| {
            !section.title().to_lowercase().contains(query)
                && format!("{} {}", section.blurb(), section.keywords()).to_lowercase().contains(query)
        });
        for section in named.chain(rest) {
            found += 1;
            let desc = match section.parent() {
                Some(parent) => format!("{} › {}", parent.title(), section.blurb()),
                None => section.blurb().to_string(),
            };
            y = kit::row(pass, x, y, w, Some(section.icon()), section.title(), &desc, kit::Ctl::Nav, Some(Deed::Open(section)));
        }
        if found == 0 {
            pass.note(x, y, w, "Ничего не нашлось. Esc — очистить поиск.");
        }
    }

    /// Кнопки, прижатые к низу окна, — только там, где есть что подтверждать.
    fn buttons(&self) -> Vec<(Deed, &'static str, Weight)> {
        let mut out = Vec::new();
        if !self.search.is_empty() {
            return out;
        }
        if self.page == Section::Network && crate::net::is_present() {
            out.push((Deed::NetApply, "Применить", Weight::Primary));
            return out;
        }
        if self.page != Section::Packages {
            return out;
        }
        match &self.programs {
            Programs::List => {}
            Programs::Choose(_) => out.push((Deed::BackToList, "Вернуться к списку", Weight::Normal)),
            Programs::Confirm(name) => {
                out.push((Deed::Remove(name.clone()), "Удалить", Weight::Danger));
                out.push((Deed::BackToList, "Оставить", Weight::Normal));
            }
        }
        out
    }

    /// Низ окна: чем кончилось действие и кнопки разговора.
    fn draw_footer(&self, pass: &mut Pass, band: Rect, buttons: &[(Deed, &'static str, Weight)]) {
        let ctx = pass.ctx;
        let p = ctx.palette;
        let button_h = ctx.px(34);
        let top = band.y + (band.h as i32 - button_h as i32) / 2;
        if band.h < button_h {
            return;
        }
        pass.on(|s| paint::separator(ctx, s, band.x, band.y, band.w));

        let mut total = 0;
        let widths: Vec<u32> = buttons.iter().map(|(_, label, _)| kit::button_width(ctx, label)).collect();
        for width in &widths {
            total += width;
        }
        if !buttons.is_empty() {
            total += ctx.px(10) * (buttons.len() as u32 - 1);
        }
        let mut x = band.right() - total as i32;
        for ((deed, label, weight), width) in buttons.iter().zip(widths) {
            let rect = Rect::new(x, top, width, button_h);
            x += (width + ctx.px(10)) as i32;
            let focused = pass.deed(rect, deed.clone());
            if !pass.visible(rect) {
                continue;
            }
            let weight = *weight;
            pass.on(|s| paint::button(ctx, s, rect, weight, label, focused));
        }

        let Some(report) = &self.report else {
            return;
        };
        let (label, tone) = if report.ok { ("ГОТОВО", Tone::Ok) } else { ("ОШИБКА", Tone::Bad) };
        let chip_h = ctx.px(26);
        let chip = Rect::new(band.x, top + (button_h as i32 - chip_h as i32) / 2, paint::chip_width(ctx, label), chip_h);
        pass.on(|s| paint::chip(ctx, s, chip, label, tone));
        let text_x = chip.right() + ctx.px(10) as i32;
        let right = band.right() - total as i32 - ctx.px(16) as i32;
        let room = (right - text_x).max(0) as u32;
        let baseline = paint::baseline(ctx, Role::Caption, chip);
        pass.text(Role::Caption, text_x, baseline, room, &report.text, p.ink4);
    }
}
