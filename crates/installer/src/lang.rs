//! Строки интерфейса на двух языках.
//!
//! # Ограничение, которое видно прямо здесь
//!
//! Все русские строки набраны **только** буквами кириллицы и знаками ASCII: ни
//! длинного тире, ни угловых кавычек, ни неразрывного пробела. Причина
//! механическая — растровый шрифт 8x8 покрывает ASCII и кириллицу
//! ([`mini_ui::font`]), и любой другой знак вышел бы на экране вопросительным.
//! Проверить это глазами в исходнике проще, чем на экране установщика, поэтому
//! правило записано здесь.
//!
//! # Почему таблица строк, а не подстановка на месте
//!
//! Строк немного, и все они статические. Структура с полями даёт то, чего не
//! даёт словарь: забытый перевод не компилируется. Формат сообщения с числами
//! собирается на месте из отдельных слов — это дешевле, чем тащить в
//! UEFI-приложение подстановку по шаблону ради четырёх строк.

/// Язык интерфейса.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Russian,
}

impl Language {
    /// Как язык называется на самом себе — единственный способ подписать его
    /// в списке так, чтобы человек узнал свой.
    #[must_use]
    pub const fn endonym(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Russian => "Русский",
        }
    }

    /// Метка для файла настроек.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Russian => "ru",
        }
    }

    #[must_use]
    pub const fn strings(self) -> &'static Strings {
        match self {
            Language::English => &ENGLISH,
            Language::Russian => &RUSSIAN,
        }
    }
}

/// Всё, что установщик говорит человеку.
pub struct Strings {
    pub step: &'static str,
    pub of: &'static str,

    pub hint_select: &'static str,
    pub hint_next: &'static str,
    pub hint_fields: &'static str,
    pub hint_wait: &'static str,
    pub hint_finish: &'static str,

    pub language_heading: &'static str,
    pub language_body: &'static str,

    pub welcome_heading: &'static str,
    pub welcome_body: &'static str,
    pub welcome_payload: &'static str,

    pub disk_heading: &'static str,
    pub disk_body: &'static str,
    pub disk_none: &'static str,
    pub disk_install_media: &'static str,
    pub disk_read_only: &'static str,
    pub disk_too_small: &'static str,
    pub disk_no_room: &'static str,
    pub no_room_need: &'static str,
    pub no_room_have: &'static str,

    pub confirm_heading: &'static str,
    pub confirm_warning: &'static str,
    pub confirm_scheme: &'static str,
    pub confirm_esp: &'static str,
    pub confirm_root: &'static str,
    pub confirm_no: &'static str,
    pub confirm_yes: &'static str,

    pub account_heading: &'static str,
    pub account_body: &'static str,
    pub account_name: &'static str,
    pub account_password: &'static str,
    pub account_repeat: &'static str,
    pub account_err_name: &'static str,
    pub account_err_password: &'static str,
    pub account_err_mismatch: &'static str,

    pub keyboard_heading: &'static str,
    pub keyboard_body: &'static str,

    pub timezone_heading: &'static str,
    pub timezone_body: &'static str,

    pub install_heading: &'static str,
    pub step_wipe: &'static str,
    pub step_gpt: &'static str,
    pub step_format_esp: &'static str,
    pub step_copy: &'static str,
    pub step_format_root: &'static str,
    pub step_config: &'static str,
    pub step_flush: &'static str,

    pub done_heading: &'static str,
    pub done_body: &'static str,

    pub failed_heading: &'static str,
    pub failed_body: &'static str,

    pub error_no_payload: &'static str,
    pub error_disk: &'static str,
    pub error_memory: &'static str,
    pub error_root_fs: &'static str,
}

pub static ENGLISH: Strings = Strings {
    step: "Step",
    of: "of",

    hint_select: "Up/Down  select      Enter  continue      Esc  back",
    hint_next: "Enter  continue      Esc  back",
    hint_fields: "Tab  next field      Enter  continue      Esc  back",
    hint_wait: "Installing, please wait",
    hint_finish: "Enter  reboot",

    language_heading: "Language",
    language_body: "Choose the language of the installer.",

    welcome_heading: "FossAi installation",
    welcome_body: "This installer erases one disk of your choice, writes a GPT partition table \
                   with an EFI system partition and a root partition, and copies FreeOS onto \
                   the EFI partition.\nNothing is written until you confirm the disk.",
    welcome_payload: "To be installed:",

    disk_heading: "Target disk",
    disk_body: "Everything on the disk you pick will be destroyed.",
    disk_none: "No disk is available for installation. Attach one and restart the installer.",
    disk_install_media: "install media",
    disk_read_only: "read-only",
    disk_too_small: "too small",
    disk_no_room: "not enough space",
    no_room_need: "Not enough space for the system on this disk: needs",
    no_room_have: "available",

    confirm_heading: "Confirm",
    confirm_warning: "The disk below will be erased completely. This cannot be undone.",
    confirm_scheme: "Partition layout:",
    confirm_esp: "EFI system partition, FAT32",
    confirm_root: "FossAi root partition, ext2",
    confirm_no: "No, go back",
    confirm_yes: "Yes, erase this disk and install",

    account_heading: "User account",
    account_body: "The account is recorded on the installed system. Names are lowercase \
                   letters, digits, dash and underscore, up to 16 characters.",
    account_name: "User name",
    account_password: "Password",
    account_repeat: "Repeat password",
    account_err_name: "The name must be 1 to 16 characters: a-z, 0-9, dash, underscore.",
    account_err_password: "The password must not be empty.",
    account_err_mismatch: "The two passwords differ.",

    keyboard_heading: "Keyboard layout",
    keyboard_body: "The layout the system starts with. Alt+Shift or Win+Space switches \
                    between US and RU at any time.",

    timezone_heading: "Time zone",
    timezone_body: "Recorded in the configuration file as an offset from UTC.",

    install_heading: "Installing",
    step_wipe: "Erasing the old partition table",
    step_gpt: "Writing the GPT partition table",
    step_format_esp: "Formatting the EFI system partition",
    step_copy: "Copying",
    step_format_root: "Creating the root filesystem",
    step_config: "Writing the account and the configuration",
    step_flush: "Flushing the disk",

    done_heading: "Done",
    done_body: "FreeOS is installed. Remove the installation medium, then press Enter to \
                reboot into the installed system.",

    failed_heading: "Installation failed",
    failed_body: "Nothing more was written. The details are on the serial console.",

    error_no_payload: "The installation medium is incomplete: a required file is missing.",
    error_disk: "The disk refused the operation.",
    error_memory: "Not enough memory to read the file being installed.",
    error_root_fs: "The root filesystem could not be created on that partition.",
};

pub static RUSSIAN: Strings = Strings {
    step: "Шаг",
    of: "из",

    hint_select: "Вверх/вниз  выбор      Enter  далее      Esc  назад",
    hint_next: "Enter  далее      Esc  назад",
    hint_fields: "Tab  следующее поле      Enter  далее      Esc  назад",
    hint_wait: "Идет установка, подождите",
    hint_finish: "Enter  перезагрузка",

    language_heading: "Язык",
    language_body: "Выберите язык установщика.",

    welcome_heading: "Установка FossAi",
    welcome_body: "Установщик стирает один выбранный вами диск, создает на нем таблицу \
                   разделов GPT с системным разделом EFI и корневым разделом, а затем \
                   переносит FreeOS на системный раздел.\nДо подтверждения выбора диска на \
                   него ничего не пишется.",
    welcome_payload: "Будет установлено:",

    disk_heading: "Целевой диск",
    disk_body: "Все, что есть на выбранном диске, будет уничтожено.",
    disk_none: "Ни одного пригодного диска не найдено. Подключите диск и запустите \
                установщик заново.",
    disk_install_media: "носитель установки",
    disk_read_only: "только чтение",
    disk_too_small: "слишком мал",
    disk_no_room: "мало места",
    no_room_need: "Не хватает места для системы на этом диске: нужно",
    no_room_have: "есть",

    confirm_heading: "Подтверждение",
    confirm_warning: "Диск ниже будет стерт полностью. Отменить это будет нельзя.",
    confirm_scheme: "Разметка:",
    confirm_esp: "системный раздел EFI, FAT32",
    confirm_root: "корневой раздел FossAi, ext2",
    confirm_no: "Нет, вернуться назад",
    confirm_yes: "Да, стереть этот диск и установить",

    account_heading: "Учетная запись",
    account_body: "Запись сохраняется в установленной системе. Имя: строчные латинские буквы, \
                   цифры, дефис и подчеркивание, до 16 знаков.",
    account_name: "Имя пользователя",
    account_password: "Пароль",
    account_repeat: "Повторите пароль",
    account_err_name: "Имя: от 1 до 16 знаков, только a-z, 0-9, дефис и подчеркивание.",
    account_err_password: "Пароль не может быть пустым.",
    account_err_mismatch: "Введенные пароли различаются.",

    keyboard_heading: "Раскладка клавиатуры",
    keyboard_body: "Раскладка, с которой система стартует. Alt+Shift или Win+Пробел \
                    переключают между US и RU в любой момент.",

    timezone_heading: "Часовой пояс",
    timezone_body: "Записывается в файл настроек как смещение от UTC.",

    install_heading: "Установка",
    step_wipe: "Стирание прежней таблицы разделов",
    step_gpt: "Запись таблицы разделов GPT",
    step_format_esp: "Форматирование системного раздела EFI",
    step_copy: "Копирование",
    step_format_root: "Создание корневой файловой системы",
    step_config: "Запись учетной записи и настроек",
    step_flush: "Сброс данных на диск",

    done_heading: "Готово",
    done_body: "FreeOS установлена. Извлеките носитель установки и нажмите Enter, чтобы \
                перезагрузиться в установленную систему.",

    failed_heading: "Установка не удалась",
    failed_body: "Больше ничего не записано. Подробности - в серийной консоли.",

    error_no_payload: "Носитель установки неполон: нужного файла на нем нет.",
    error_disk: "Диск отказал в операции.",
    error_memory: "Не хватило памяти, чтобы прочитать устанавливаемый файл.",
    error_root_fs: "Не удалось создать корневую файловую систему на этом разделе.",
};

// ── The wizard (29.11) ───────────────────────────────────────────────────────
//
// The windowed setup draws with the system's proportional font (Inter, see
// `mini_ui::typeface`), which has the guillemets, dashes, the ellipsis and the
// check mark - unlike the 8x8 font of the text mode above.

impl Language {
    /// Texts of the windowed setup.
    #[must_use]
    pub const fn wiz(self) -> &'static Wiz {
        match self {
            Language::English => &WIZ_ENGLISH,
            Language::Russian => &WIZ_RUSSIAN,
        }
    }
}

/// Everything the windowed setup says.
pub struct Wiz {
    pub title: &'static str,
    pub next: &'static str,
    pub back: &'static str,
    pub ok: &'static str,
    pub cancel: &'static str,
    pub yes: &'static str,
    pub no: &'static str,
    pub step: &'static str,
    pub of: &'static str,
    pub no_mouse: &'static str,
    pub text_mode: &'static str,

    pub lang_heading: &'static str,
    pub lang_hint: &'static str,
    pub lang_label: &'static str,
    pub zone_label: &'static str,
    pub keyboard_label: &'static str,

    pub start_tagline: &'static str,
    pub start_install: &'static str,
    pub start_note: &'static str,

    pub key_heading: &'static str,
    pub key_body: &'static str,
    pub key_label: &'static str,
    pub key_none: &'static str,
    pub key_bad: &'static str,
    pub key_privacy: &'static str,

    pub edition_heading: &'static str,
    pub edition_cols: [&'static str; 3],
    pub edition_names: [&'static str; 2],
    pub edition_soon: &'static str,
    pub edition_desc: [&'static str; 2],

    pub license_heading: &'static str,
    pub license_text: &'static str,
    pub license_accept: &'static str,
    pub license_must: &'static str,

    pub type_heading: &'static str,
    pub type_upgrade: &'static str,
    pub type_upgrade_body: &'static str,
    pub type_upgrade_found: &'static str,
    pub type_upgrade_none: &'static str,
    pub type_custom: &'static str,
    pub type_custom_body: &'static str,

    pub disk_heading: &'static str,
    pub disk_cols: [&'static str; 4],
    pub disk_ops: [&'static str; 5],
    pub disk_word: &'static str,
    pub part_word: &'static str,
    pub free_space: &'static str,
    pub kinds: [&'static str; 10],
    pub planned: [&'static str; 4],
    pub kind_free: &'static str,
    pub kind_media: &'static str,
    pub kind_mbr: &'static str,
    pub kind_unreadable: &'static str,
    pub formatted_mark: &'static str,
    pub disk_none: &'static str,
    pub disk_pending: &'static str,
    pub w_media: &'static str,
    pub w_read_only: &'static str,
    pub w_small: &'static str,
    pub w_occupied: &'static str,
    pub w_erase: &'static str,
    pub d_create: &'static str,
    pub d_delete: &'static str,
    pub d_format: &'static str,
    pub d_format_planned: &'static str,
    pub d_extend: &'static str,

    pub comp_heading: &'static str,
    pub comp_body: &'static str,
    pub comp_presets: [&'static str; 3],
    pub comp_required: &'static str,
    pub comp_recommended: &'static str,
    pub comp_missing: &'static str,
    pub comp_base: &'static str,
    pub comp_base_desc: &'static str,
    pub comp_linux: &'static str,
    pub comp_total: &'static str,
    pub comp_room: &'static str,
    pub comp_no_room: &'static str,
    /// Name and description of every `components::CATALOG` entry.
    pub components: [(&'static str, &'static str); 13],

    pub account_heading: &'static str,

    pub ready_heading: &'static str,
    pub ready_edition: &'static str,
    pub ready_disk: &'static str,
    pub ready_components: &'static str,
    pub ready_account: &'static str,
    pub ready_region: &'static str,
    pub ready_warning: &'static str,

    pub progress_heading: &'static str,
    pub stages: [&'static str; 5],
    pub progress_status: &'static str,
    pub progress_note: &'static str,

    pub done_heading: &'static str,
    pub done_body: &'static str,
    pub done_seconds: &'static str,
    pub done_now: &'static str,

    pub failed_heading: &'static str,
    pub failed_reboot: &'static str,

    pub quit_question: &'static str,
}

pub static WIZ_RUSSIAN: Wiz = Wiz {
    title: "Установка FossAi",
    next: "Далее",
    back: "Назад",
    ok: "ОК",
    cancel: "Отмена",
    yes: "Да",
    no: "Нет",
    step: "Шаг",
    of: "из",
    no_mouse: "Мышь не найдена: Tab — переход, стрелки — выбор, Пробел — отметить, Enter — далее, Esc — назад.",
    text_mode: "Текстовый режим (F2)",

    lang_heading: "Язык и регион",
    lang_hint: "Выберите язык и другие параметры, а затем нажмите «Далее».",
    lang_label: "Устанавливаемый язык",
    zone_label: "Часовой пояс",
    keyboard_label: "Раскладка клавиатуры",

    start_tagline: "Свободная операционная система",
    start_install: "Установить",
    start_note: "FossAi разрабатывается открыто под лицензией GPL-3.0.",

    key_heading: "Активация FossAi",
    key_body: "Если это первая установка FossAi на этом компьютере или вы ставите другой выпуск, \
               введите ключ продукта. Ключ выглядит так: XXXXX-XXXXX-XXXXX-XXXXX-XXXXX.\n\n\
               Ключ нужен только для будущих платных выпусков. FossAi Standard работает без ключа.",
    key_label: "Ключ продукта",
    key_none: "У меня нет ключа продукта",
    key_bad: "Этот ключ не подходит: ключи FossAi пока не выпускаются. Нажмите «У меня нет ключа продукта» — система работает и без него.",
    key_privacy: "Ключ не отправляется никуда: в установщике нет сети.",

    edition_heading: "Выберите выпуск, который хотите установить",
    edition_cols: ["Операционная система", "Архитектура", "Версия"],
    edition_names: ["FossAi Standard", "FossAi Pro"],
    edition_soon: "скоро",
    edition_desc: [
        "Описание: полная система для дома и работы — рабочий стол, браузер OBSOS, офисные приложения Craft, \
         терминал, пакеты и игры Windows через Proton. Бесплатно и без ключа.",
        "Описание: выпуск для организаций с расширенными средствами администрирования. Появится позже, \
         пока недоступен для установки.",
    ],

    license_heading: "Применимые уведомления и условия лицензии",
    license_text: "FossAi — свободная операционная система. Она разрабатывается открыто и распространяется \
                   на условиях GNU General Public License версии 3 (GPL-3.0).\n\n\
                   Что это значит для вас:\n\
                   • Вы можете бесплатно запускать систему на любом числе компьютеров и для любых целей.\n\
                   • Вы можете изучать, как она устроена: весь исходный код открыт.\n\
                   • Вы можете изменять систему и распространять копии, в том числе изменённые, — если \
                   передаёте их на тех же условиях GPL-3.0 вместе с исходным кодом.\n\
                   • Система предоставляется «как есть», без гарантий: авторы не отвечают за возможную \
                   потерю данных.\n\n\
                   Исходный код и полный текст лицензии:\n\
                   github.com/anomal3/FreeOpenSourceSystemAI\n\
                   Текст GPL-3.0: www.gnu.org/licenses/gpl-3.0",
    license_accept: "Я принимаю условия лицензии",
    license_must: "Чтобы продолжить, примите условия лицензии.",

    type_heading: "Выберите тип установки",
    type_upgrade: "Обновление: установка FossAi с сохранением файлов, параметров и приложений",
    type_upgrade_body: "Файлы, параметры и приложения переносятся в новую версию.",
    type_upgrade_found: "Найдена установленная FossAi на диске {disk}. Обновление с сохранением данных \
                         делается из самой системы через слот обновлений: загрузите её и откройте \
                         «Параметры» → «Обновление». Установщик ставит систему только начисто.",
    type_upgrade_none: "Установленная FossAi на этом компьютере не найдена — обновлять нечего.",
    type_custom: "Выборочная: только установка FossAi (для опытных пользователей)",
    type_custom_body: "Файлы, параметры и приложения не переносятся. Вы сами выбираете диск; выбранный диск \
                       будет очищен целиком.",

    disk_heading: "Где вы хотите установить FossAi?",
    disk_cols: ["Имя", "Полный размер", "Свободно", "Тип"],
    disk_ops: ["Обновить", "Удалить", "Форматировать", "Создать", "Расширить"],
    disk_word: "Диск",
    part_word: "Раздел",
    free_space: "Незанятое пространство на диске",
    kinds: ["Система", "MSR (резерв)", "Основной", "Восстановление", "FossAi", "FossAi (резерв)",
            "Данные FossAi", "Данные FossAi", "Linux", "Другой"],
    planned: ["Система EFI", "FossAi: слот A", "FossAi: слот обновлений", "FossAi: данные"],
    kind_free: "Незанятое",
    kind_media: "Носитель установки",
    kind_mbr: "Разметка MBR",
    kind_unreadable: "Неизвестно",
    formatted_mark: " (будет отформатирован)",
    disk_none: "Диски не найдены. Подключите диск и нажмите «Обновить».",
    disk_pending: "Изменения разметки применяются только при установке и только к выбранному диску.",
    w_media: "С этого носителя запущена установка — на него ставить нельзя.",
    w_read_only: "Этот диск доступен только для чтения.",
    w_small: "Этот диск слишком мал для FossAi.",
    w_occupied: "FossAi ставится на весь диск. Удалите разделы этого диска (кнопка «Удалить»), чтобы получить \
                 незанятое пространство, или выберите другой диск.",
    w_erase: "Все данные на этом диске будут удалены при установке.",
    d_create: "Чтобы обеспечить работу всех своих функций, FossAi создаст на диске четыре раздела: системный \
               раздел EFI, два слота системы (рабочий и для обновлений) и раздел ваших данных.",
    d_delete: "Этот раздел может содержать важные данные. Раздел будет стёрт при установке, и восстановить \
               данные с него будет нельзя.",
    d_format: "При форматировании будут удалены все данные этого раздела. Раздел будет отформатирован при установке.",
    d_format_planned: "Этот раздел создаёт FossAi — он будет отформатирован при установке и так.",
    d_extend: "Раздел займёт соседнее незанятое пространство.",

    comp_heading: "Выберите компоненты",
    comp_body: "Отметьте, что установить вместе с системой. Остальное можно доустановить позже из «Установки программ».",
    comp_presets: ["Рекомендуемые", "Только обязательные", "Выбрать всё"],
    comp_required: "обязательно",
    comp_recommended: "рекомендуется",
    comp_missing: "нет на носителе",
    comp_base: "Система FossAi",
    comp_base_desc: "Ядро, рабочий стол, программы, драйверы и шрифты.",
    comp_linux: "Вместе с ним ставится слой Linux (Debian)",
    comp_total: "Будет установлено:",
    comp_room: "на диске есть",
    comp_no_room: "Не хватает места на выбранном диске: снимите часть отметок или вернитесь и выберите другой диск.",
    components: [
        ("Браузер OBSOS", "Свой браузер FossAi на движке Servo: вкладки, закладки, пароли. Без него не открыть ни одного сайта."),
        ("SSH-сервер", "Удалённый вход по SSH и передача файлов по SFTP — для Bluegent и удалённой работы."),
        ("PdfCraft", "Просмотр и правка PDF-документов."),
        ("WordCraft", "Текстовые документы: набор, оформление, сохранение в PDF."),
        ("GridCraft", "Электронные таблицы с формулами."),
        ("MailCraft", "Почтовый клиент."),
        ("Chromium", "Браузер Chromium из Debian — для сайтов, которые OBSOS пока не открывает."),
        ("Proton (игры Windows)", "Proton и Wine: игры и программы Windows."),
        ("Trackmania Nations Forever", "Пример игры Windows на Proton — бесплатная гонка."),
        ("OBS Studio", "Запись экрана и трансляции."),
        ("VLC", "Проигрыватель видео и музыки."),
        ("Node.js и ИИ-агенты", "Node.js 24, npm, git и ripgrep для Claude Code, Codex, OpenCode и Gemini CLI."),
        ("Дополнительные программы", "Что ещё есть на носителе: Freedoom, Sopwith, NetSurf, llama.cpp, Wine, Java, Rupor."),
    ],

    account_heading: "Кто будет использовать этот компьютер?",

    ready_heading: "Всё готово к установке",
    ready_edition: "Выпуск",
    ready_disk: "Диск",
    ready_components: "Компоненты",
    ready_account: "Учётная запись",
    ready_region: "Язык и регион",
    ready_warning: "Диск будет очищен полностью. Отменить это будет нельзя.",

    progress_heading: "Установка FossAi",
    stages: [
        "Копирование файлов FossAi",
        "Подготовка файлов для установки",
        "Установка компонентов",
        "Настройка системы",
        "Завершение",
    ],
    progress_status: "Состояние",
    progress_note: "Компьютер перезагрузится сам, когда установка завершится. Не выключайте его.",

    done_heading: "FossAi установлена",
    done_body: "Извлеките установочный носитель. Пакеты выбранных компонентов скопированы на диск, в /media.",
    done_seconds: "Перезагрузка через",
    done_now: "Перезагрузить сейчас",

    failed_heading: "Установка не удалась",
    failed_reboot: "Перезагрузить",

    quit_question: "Прервать установку FossAi? Компьютер будет перезагружен.",
};

pub static WIZ_ENGLISH: Wiz = Wiz {
    title: "FossAi Setup",
    next: "Next",
    back: "Back",
    ok: "OK",
    cancel: "Cancel",
    yes: "Yes",
    no: "No",
    step: "Step",
    of: "of",
    no_mouse: "No mouse found: Tab moves, arrows choose, Space checks, Enter continues, Esc goes back.",
    text_mode: "Text mode (F2)",

    lang_heading: "Language and region",
    lang_hint: "Choose your language and other preferences, then click Next.",
    lang_label: "Language to install",
    zone_label: "Time zone",
    keyboard_label: "Keyboard layout",

    start_tagline: "A free operating system",
    start_install: "Install now",
    start_note: "FossAi is developed in the open under the GPL-3.0 license.",

    key_heading: "Activate FossAi",
    key_body: "If this is the first time you are installing FossAi on this PC, or you are installing a different \
               edition, enter a product key. It looks like XXXXX-XXXXX-XXXXX-XXXXX-XXXXX.\n\n\
               Keys are only for future paid editions. FossAi Standard needs no key.",
    key_label: "Product key",
    key_none: "I don't have a product key",
    key_bad: "This key does not work: FossAi keys are not issued yet. Click \"I don't have a product key\" - the system works without one.",
    key_privacy: "The key is sent nowhere: the installer has no network.",

    edition_heading: "Select the edition you want to install",
    edition_cols: ["Operating system", "Architecture", "Version"],
    edition_names: ["FossAi Standard", "FossAi Pro"],
    edition_soon: "coming soon",
    edition_desc: [
        "Description: the full system for home and work - desktop, the OBSOS browser, the Craft office apps, \
         terminal, packages and Windows games through Proton. Free, no key.",
        "Description: the edition for organisations with extended administration tools. Coming later, \
         not available for installation yet.",
    ],

    license_heading: "Applicable notices and license terms",
    license_text: "FossAi is a free operating system. It is developed in the open and distributed under the \
                   GNU General Public License version 3 (GPL-3.0).\n\n\
                   What this means for you:\n\
                   • You may run the system for free on any number of computers, for any purpose.\n\
                   • You may study how it works: all of the source code is open.\n\
                   • You may change the system and share copies, changed ones too, as long as you pass them on \
                   under the same GPL-3.0 terms together with the source code.\n\
                   • The system comes \"as is\", without warranty: the authors are not liable for lost data.\n\n\
                   Source code and the full license:\n\
                   github.com/anomal3/FreeOpenSourceSystemAI\n\
                   GPL-3.0 text: www.gnu.org/licenses/gpl-3.0",
    license_accept: "I accept the license terms",
    license_must: "To continue, accept the license terms.",

    type_heading: "Which type of installation do you want?",
    type_upgrade: "Upgrade: Install FossAi and keep files, settings and applications",
    type_upgrade_body: "Files, settings and applications are moved to the new version.",
    type_upgrade_found: "An installed FossAi was found on disk {disk}. Upgrading with your data kept is done \
                         from the system itself through its update slot: boot it and open Settings -> Update. \
                         The installer only installs from scratch.",
    type_upgrade_none: "No installed FossAi was found on this PC - there is nothing to upgrade.",
    type_custom: "Custom: Install FossAi only (advanced)",
    type_custom_body: "Files, settings and applications are not moved. You choose the disk; the chosen disk is \
                       erased completely.",

    disk_heading: "Where do you want to install FossAi?",
    disk_cols: ["Name", "Total size", "Free space", "Type"],
    disk_ops: ["Refresh", "Delete", "Format", "New", "Extend"],
    disk_word: "Drive",
    part_word: "Partition",
    free_space: "Unallocated space on drive",
    kinds: ["System", "MSR (Reserved)", "Primary", "Recovery", "FossAi", "FossAi (spare)",
            "FossAi data", "FossAi data", "Linux", "Other"],
    planned: ["EFI system", "FossAi: slot A", "FossAi: update slot", "FossAi: data"],
    kind_free: "Unallocated",
    kind_media: "Installation media",
    kind_mbr: "MBR partitioning",
    kind_unreadable: "Unknown",
    formatted_mark: " (to be formatted)",
    disk_none: "No drives were found. Attach a drive and click Refresh.",
    disk_pending: "Partitioning changes are applied only during installation and only to the chosen drive.",
    w_media: "Setup runs from this drive - it cannot be the target.",
    w_read_only: "This drive is read-only.",
    w_small: "This drive is too small for FossAi.",
    w_occupied: "FossAi is installed onto a whole drive. Delete the partitions of this drive (the Delete button) \
                 to get unallocated space, or choose another drive.",
    w_erase: "Everything on this drive will be erased during installation.",
    d_create: "To ensure that all of its features work correctly, FossAi will create four partitions: the EFI \
               system partition, two system slots (working and for updates) and the partition for your data.",
    d_delete: "This partition might contain important data. It will be erased during installation and its data \
               cannot be recovered.",
    d_format: "Formatting erases all data on this partition. It will be formatted during installation.",
    d_format_planned: "FossAi creates this partition - it is formatted during installation anyway.",
    d_extend: "The partition will take the free space next to it.",

    comp_heading: "Select components",
    comp_body: "Check what to install with the system. Everything else can be added later from Programs.",
    comp_presets: ["Recommended", "Required only", "Select all"],
    comp_required: "required",
    comp_recommended: "recommended",
    comp_missing: "not on the medium",
    comp_base: "FossAi system",
    comp_base_desc: "Kernel, desktop, programs, drivers and fonts.",
    comp_linux: "Comes with the Linux layer (Debian)",
    comp_total: "To install:",
    comp_room: "the drive has",
    comp_no_room: "Not enough space on the chosen drive: uncheck something or go back and choose another drive.",
    components: [
        ("OBSOS browser", "FossAi's own browser on the Servo engine: tabs, bookmarks, passwords. Without it no web site opens."),
        ("SSH server", "Remote login over SSH and file transfer over SFTP - for Bluegent and remote work."),
        ("PdfCraft", "View and edit PDF documents."),
        ("WordCraft", "Text documents: writing, formatting, saving to PDF."),
        ("GridCraft", "Spreadsheets with formulas."),
        ("MailCraft", "E-mail client."),
        ("Chromium", "The Chromium browser from Debian - for sites OBSOS cannot open yet."),
        ("Proton (Windows games)", "Proton and Wine: Windows games and programs."),
        ("Trackmania Nations Forever", "A Windows game on Proton as an example - a free racer."),
        ("OBS Studio", "Screen recording and streaming."),
        ("VLC", "Video and music player."),
        ("Node.js and AI agents", "Node.js 24, npm, git and ripgrep for Claude Code, Codex, OpenCode and Gemini CLI."),
        ("More programs", "Whatever else the medium carries: Freedoom, Sopwith, NetSurf, llama.cpp, Wine, Java, Rupor."),
    ],

    account_heading: "Who is going to use this PC?",

    ready_heading: "Ready to install",
    ready_edition: "Edition",
    ready_disk: "Drive",
    ready_components: "Components",
    ready_account: "Account",
    ready_region: "Language and region",
    ready_warning: "The drive will be erased completely. This cannot be undone.",

    progress_heading: "Installing FossAi",
    stages: [
        "Copying FossAi files",
        "Getting files ready for installation",
        "Installing components",
        "Setting up the system",
        "Finishing up",
    ],
    progress_status: "Status",
    progress_note: "Your PC restarts by itself when installation completes. Do not turn it off.",

    done_heading: "FossAi is installed",
    done_body: "Remove the installation medium. The packages of the chosen components are on the drive, in /media.",
    done_seconds: "Restarting in",
    done_now: "Restart now",

    failed_heading: "Installation failed",
    failed_reboot: "Restart",

    quit_question: "Cancel FossAi installation? The PC will restart.",
};
