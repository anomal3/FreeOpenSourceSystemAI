//! Оформление, которое переживает выключение.
//!
//! # Что здесь чинится
//!
//! Тему можно было переключить с фазы 7 — правым щелчком по столу или в
//! «Параметрах». Но жила она в `AtomicBool` внутри `mini-ui` и пропадала с
//! выключением: человек, выбравший светлую тему, получал тёмную при каждой
//! загрузке. Настройка, которую надо задавать заново после каждого включения, —
//! это не настройка, а привычка мириться.
//!
//! # Почему свой файл, а не строка в `system.cfg`
//!
//! Потому что `system.cfg` пишет установщик, и в нём лежит то, что выбирали
//! **до** первой загрузки: язык, раскладка, пояс, имя пользователя. Оформление
//! выбирают потом и меняют часто. Разные файлы — разная судьба при «сбросе к
//! заводским»: вернуть вид стола, не тронув учётную запись, иначе было бы
//! нельзя.

use crate::config;

/// Имя файла настроек.
pub const CONFIG: &str = "desktop.cfg";

/// Какой программой открывать файлы — строка `open_with=` (см.
/// `sysconf::filetypes`): нужна на каждом двойном щелчке, читать файл на
/// каждый незачем.
static OPEN_WITH: crate::sync::SpinLock<alloc::string::String> = crate::sync::SpinLock::new(alloc::string::String::new());

/// Сколько байт читать. Строки короткие, кроме мест значков стола (путь на
/// значок, до [`super::icons`] сотни штук) — им и нужен запас.
const LIMIT: usize = 16 * 1024;

// ── Свой вид у каждой учётной записи (23.12) ────────────────────────────────

/// То, что в `desktop.cfg` относится к машине, а не к человеку: одно на всех,
/// всегда в `/etc/desktop.cfg`.
const MACHINE: [&str; 5] = ["outputs", "boot_log", "volume", "screen_off", "power_saving"];

/// Вид «из коробки», каким он был до первого чтения настроек: тот, кто входит
/// после другого человека, не должен получить его тему и обои.
static BUILTIN: crate::sync::SpinLock<alloc::string::String> = crate::sync::SpinLock::new(alloc::string::String::new());

fn builtin() -> alloc::string::String {
    use super::settings::PanelPref;
    use alloc::format;
    use mini_ui::theme;
    let on = |value: bool| if value { "on" } else { "off" };
    let mut out = alloc::string::String::new();
    let touch = crate::arch::touch_settings();
    for (key, value) in [
        ("theme", format!("{}", if theme::chosen_dark() { "dark" } else { "light" })),
        ("accent", format!("{}", theme::accent().tag())),
        ("wallpaper", format!("{}", theme::wallpaper().tag())),
        ("background", format!("preset")),
        ("background_color", format!("{:06x}", super::wallpaper::color())),
        ("background_fit", format!("{}", super::wallpaper::fit().tag())),
        ("lock_background_same", format!("on")),
        ("lock_background", format!("fossai")),
        ("scale", format!("{}", theme::scale_choice_tag(theme::scale_choice()))),
        ("titlebar", format!("{}", theme::title_h())),
        ("icon_places", format!("")),
        ("icon_size", format!("{}", super::icons::ICON_SIZE_TAGS[usize::from(super::icons::icon_size().min(2))])),
        ("icon_grid", format!("{}", on(super::icons::align_grid()))),
        ("icon_auto", format!("{}", on(super::icons::auto_arrange()))),
        ("icons_shown", format!("{}", on(super::icons::icons_shown()))),
        ("hidden_shortcuts", format!("")),
        ("open_with", format!("")),
        ("quiet", format!("off")),
        ("system_sounds", format!("{}", on(super::sounds::enabled()))),
        ("panel_uptime", format!("{}", on(super::panel::shows(PanelPref::Uptime)))),
        ("panel_date", format!("{}", on(super::panel::shows(PanelPref::Date)))),
        ("panel_labels", format!("{}", on(super::panel::shows(PanelPref::Labels)))),
        ("look", super::look::format_flags()),
        ("depth", format!("{}", super::look::depth())),
        ("icon_theme", format!("{}", mini_ui::image::icon_theme_id())),
        ("taskbar", super::deskcfg::describe()),
        ("start", super::deskcfg::describe_start()),
        ("start_folders", format!("")),
        ("touch_scroll", format!("{}", on(touch.scroll))),
        ("touch_natural", format!("{}", on(touch.natural))),
        ("touch_tap", format!("{}", on(touch.tap))),
        ("saver", format!("off")),
        ("saver_after", format!("{}", super::saver::DEFAULT_AFTER)),
        ("saver_kind", format!("photo")),
        ("saver_source", format!("")),
        ("saver_clock", format!("on")),
        ("saver_info", format!("off")),
        ("saver_lock", format!("off")),
    ] {
        out.push_str(&format!("{key}={value}\n"));
    }
    out
}

/// Файл вида того, кто вошёл: `None` — `/etc/desktop.cfg` (первая запись
/// машины, живая система), иначе — в его домашней папке.
fn own_path() -> Option<alloc::string::String> {
    let me = crate::user::session::with_name(|name| alloc::string::String::from(name));
    (!crate::user::accounts::is_first(&me)).then(|| alloc::format!("/home/{me}/.config/{CONFIG}"))
}

/// Настройки сеанса целиком: своё, затем общее машины, затем вид «из коробки»
/// (первая встреченная строка ключа главнее).
fn session_text() -> (alloc::string::String, alloc::string::String) {
    let etc = config::text(CONFIG, LIMIT);
    let Some(path) = own_path() else {
        return (alloc::format!("{etc}\n{}", *BUILTIN.lock()), alloc::format!("{}/{CONFIG}", config::ETC));
    };
    let own = match crate::fs::read(&path, LIMIT) {
        Some(Ok((bytes, _))) => alloc::string::String::from_utf8(bytes).unwrap_or_default(),
        _ => alloc::string::String::new(),
    };
    let mut text = alloc::format!("{own}\n");
    for line in etc.lines().filter(|line| MACHINE.iter().any(|key| line.split('=').next().map(str::trim) == Some(*key))) {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&BUILTIN.lock());
    (text, path)
}

/// Прочитать тему при загрузке и применить её.
///
/// Отсутствие файла — обычное состояние только что установленной системы, а не
/// отказ: тема остаётся той, что зашита умолчанием.
pub fn adopt() {
    {
        let fresh = BUILTIN.lock().is_empty().then(builtin);
        if let Some(fresh) = fresh {
            *BUILTIN.lock() = fresh;
        }
    }
    if own_path().is_some() {
        adopt_session();
        return;
    }
    let Some((bytes, source)) = config::read(CONFIG, LIMIT) else {
        return;
    };
    let Ok(text) = core::str::from_utf8(&bytes) else {
        return;
    };
    apply(text, config::path(CONFIG, source));
}

/// Вошёл другой человек (23.12, `ui::logon`): его вид вместо прежнего.
pub fn adopt_session() {
    super::deskcfg::forget_pins();
    super::deskicons::forget();
    let (text, path) = session_text();
    apply(&text, path);
    super::wallpaper::session_changed();
}

fn apply(text: &str, path: alloc::string::String) {
    if let Some(dark) = sysconf::theme_dark(text) {
        mini_ui::theme::set_dark(dark);
        crate::kprintln!(
            "  desktop     : theme {} from {}",
            if dark { "dark" } else { "light" },
            path
        );
    }
    // Персонализация (фаза С6): акцент, обои, высота заголовка. Каждый ключ
    // читается отдельно и молча пропускается, если его нет или он испорчен —
    // опечатка в одном не обязана отменять остальные.
    if let Some(accent) = sysconf::value(text, "accent").and_then(mini_ui::theme::Accent::from_tag) {
        mini_ui::theme::set_accent(accent);
        crate::kprintln!("  desktop     : accent {} from {}", accent.tag(), path);
    }
    if let Some(wall) = sysconf::value(text, "wallpaper").and_then(mini_ui::theme::Wallpaper::from_tag)
    {
        mini_ui::theme::set_wallpaper(wall);
        crate::kprintln!("  desktop     : wallpaper {} from {}", wall.tag(), path);
    }
    // Фон: картинка, цвет, расположение (22.11, `wallpaper`).
    super::wallpaper::adopt(text, &path);
    // Электропитание: через сколько гаснет экран. Здесь же, а не в своём файле,
    // потому что это настройка того же рода — её выбирают потом и меняют часто,
    // а установщик о ней ничего не знает.
    if let Some(seconds) = sysconf::screen_off_seconds(text) {
        crate::power::set_screen_off_after(seconds);
        if seconds == 0 {
            crate::kprintln!("  power       : screen never turns off, from {path}");
        } else {
            crate::kprintln!("  power       : screen off after {seconds} s, from {path}");
        }
    }
    // «Экономия энергии» и «Не беспокоить» центра уведомлений (23.12).
    if let Some(on) = sysconf::value(text, "power_saving").map(|value| value.trim() == "on") {
        crate::power::adopt_saving(on);
        crate::kprintln!("  power       : power saving {} from {path}", if on { "on" } else { "off" });
    }
    if let Some(on) = sysconf::value(text, "quiet").map(|value| value.trim() == "on") {
        super::toast::adopt_quiet(on);
        if on {
            crate::kprintln!("  desktop     : do not disturb on from {path}");
        }
    }
    // Масштаб стола, выбранный вручную (01.11).
    if let Some(choice) = sysconf::value(text, "scale").and_then(mini_ui::theme::scale_choice_from_tag) {
        mini_ui::theme::set_scale_choice(choice);
        crate::kprintln!("  desktop     : scale {} from {}", mini_ui::theme::scale_choice_tag(choice), path);
    }
    // Места значков на столе (01.11).
    if let Some(places) = sysconf::value(text, "icon_places") {
        super::icons::set_places(places);
    }
    // Size of the desktop icons (29.11, Ctrl+wheel over the desktop).
    if let Some(size) = sysconf::value(text, "icon_size").and_then(|tag| super::icons::ICON_SIZE_TAGS.iter().position(|t| *t == tag.trim())) {
        super::icons::set_icon_size(size as u8);
        crate::kprintln!("  desktop     : icon size {} from {}", super::icons::ICON_SIZE_TAGS[size], path);
    }
    // «Вид ›» стола (22.12): сетка, «Упорядочить автоматически», «Отображать
    // значки».
    let flag = |key: &str| sysconf::value(text, key).and_then(|value| match value.trim() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    });
    let (grid, auto, shown) = (flag("icon_grid"), flag("icon_auto"), flag("icons_shown"));
    if grid.is_some() || auto.is_some() || shown.is_some() {
        super::icons::adopt_view(grid, auto, shown);
        let on = |value: bool| if value { "on" } else { "off" };
        crate::kprintln!(
            "  desktop     : icon view grid {} auto {} shown {} from {}",
            on(super::icons::align_grid()),
            on(super::icons::auto_arrange()),
            on(super::icons::icons_shown()),
            path
        );
    }
    // Громкость (02.11, трей).
    if let Some(volume) = sysconf::value(text, "volume").and_then(|value| value.trim().parse::<u8>().ok()) {
        crate::sound::set_volume(volume);
    }
    // Звуки системы (29.11, `sounds`).
    super::sounds::adopt(text, &path);
    // Программы для типов файлов (02.11, «Всегда открывать этой программой»).
    if let Some(list) = sysconf::value(text, "open_with") {
        *OPEN_WITH.lock() = alloc::string::String::from(list);
    }
    // Раскладка мониторов (16.11, «Параметры → Дисплей»): только в память —
    // мониторов в реестре ещё нет, стол переезжает на неё, когда их узнает
    // (`ui::attach_outputs`, автозапуск NVIDIA).
    if let Some(list) = sysconf::value(text, "outputs") {
        let saved = crate::display::outputs::parse_saved(list);
        crate::kprintln!("  desktop     : monitor layout for {} monitor(s) from {}", saved.len(), path);
        crate::display::outputs::set_saved(saved);
    }
    // Ярлыки, убранные со стола «Удалить ярлык» (24.10).
    if let Some(list) = sysconf::value(text, "hidden_shortcuts") {
        super::icons::set_hidden(list);
    }
    // System desktop icons: shown, names, pictures (24.11, `deskicons`).
    super::deskicons::adopt(text);
    // Что показывает панель рядом с часами (фаза 69b).
    for (pref, key) in [
        (super::settings::PanelPref::Uptime, "panel_uptime"),
        (super::settings::PanelPref::Date, "panel_date"),
        (super::settings::PanelPref::Labels, "panel_labels"),
        (super::settings::PanelPref::Animations, "animations"),
    ] {
        match sysconf::value(text, key) {
            Some("on") => super::panel::set_shows(pref, true),
            Some("off") => super::panel::set_shows(pref, false),
            _ => continue,
        }
        crate::kprintln!("  desktop     : {key} {} from {}", sysconf::value(text, key).unwrap_or(""), path);
    }
    // «Оформление» и глубина цвета (20.11, см. `look`) — после `animations=`:
    // строка `look=` новее и главнее.
    super::look::adopt(text, &path);
    // Тема значков (22.11, `appicon`).
    super::appicon::adopt(text, &path);
    // Панель задач и «Пуск» одним набором (20.11, см. `deskcfg`).
    super::deskcfg::adopt(text, &path);
    // Жесты тачпада (11.12, <Клавиатура>): ключи touch_scroll, touch_natural,
    // touch_tap; нет ключа - остаётся умолчание.
    let mut touch = crate::arch::touch_settings();
    for (key, slot) in [("touch_scroll", &mut touch.scroll), ("touch_natural", &mut touch.natural), ("touch_tap", &mut touch.tap)] {
        match sysconf::value(text, key) {
            Some("on") => *slot = true,
            Some("off") => *slot = false,
            _ => {}
        }
    }
    crate::arch::set_touch_settings(touch);
    // Заставка (22.11, `saver`).
    super::saver::adopt(text, &path);
    // Подробная загрузка (24.11): what «Восстановление» shows; the loader
    // itself reads `\FREEOS\BOOT.CFG`.
    if let Some(mode) = sysconf::value(text, "boot_log") {
        BOOT_VERBOSE.store(mode.trim() == "verbose", core::sync::atomic::Ordering::Relaxed);
    }
    if let Some(height) = sysconf::title_bar(text) {
        if mini_ui::theme::set_title_h(height) {
            crate::kprintln!("  desktop     : title bar {height} px from {path}");
        }
    }
}

/// «Подробная загрузка» chosen in «Параметрах» (24.11).
static BOOT_VERBOSE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Is the verbose boot chosen for the next boots.
#[must_use]
pub fn boot_verbose() -> bool {
    BOOT_VERBOSE.load(core::sync::atomic::Ordering::Relaxed)
}

/// Choose the normal (logo and bar) or verbose (log) boot for the next
/// boots: `\FREEOS\BOOT.CFG` for the loader and `boot_log=` here. `Ok` -
/// what to tell the person.
pub fn set_boot_verbose(on: bool) -> Result<alloc::string::String, alloc::string::String> {
    BOOT_VERBOSE.store(on, core::sync::atomic::Ordering::Relaxed);
    let mode = if on { "verbose" } else { "normal" };
    crate::kprintln!("  settings    : boot {mode}");
    let said = alloc::string::String::from(if on { "со следующей загрузки — журнал вместо логотипа" } else { "со следующей загрузки — логотип и полоса" });
    let loader = crate::slot::request_boot_log(on);
    let stored = store_line("boot_log", mode);
    match (loader, stored) {
        (Ok(()), Ok(())) => Ok(said),
        (Err(err), _) => Err(alloc::format!("{said}: загрузчику не записано ({err})")),
        (_, Err(err)) => Err(alloc::format!("{said}, но не запомнено: {err}")),
    }
}

/// Запомнить тему.
///
/// Зовётся из обоих мест, где тему меняют, — из окна «Параметры» и из меню
/// стола. Двух дорог к одному действию быть не должно, а раз уж они есть,
/// записывать обязаны обе: тема, сохраняющаяся только из окна, — это ошибка,
/// которую человек обнаружит через сутки и не свяжет с тем, как он её менял.
pub fn store_theme(dark: bool) -> Result<(), crate::vfs::VfsError> {
    store_key("theme", if dark { "dark" } else { "light" })
}

/// Запомнить акцент.
pub fn store_accent(accent: mini_ui::theme::Accent) -> Result<(), crate::vfs::VfsError> {
    store_key("accent", accent.tag())
}

/// Запомнить обои.
pub fn store_wallpaper(wall: mini_ui::theme::Wallpaper) -> Result<(), crate::vfs::VfsError> {
    store_key("wallpaper", wall.tag())
}

/// Запомнить срок гашения экрана. Ноль — не гасить.
pub fn store_screen_off(seconds: u32) -> Result<(), crate::vfs::VfsError> {
    if seconds == 0 {
        store_key("screen_off", "never")
    } else {
        store_key("screen_off", &alloc::format!("{seconds}"))
    }
}

/// Запомнить высоту заголовка.
pub fn store_title_bar(height: u32) -> Result<(), crate::vfs::VfsError> {
    store_key("titlebar", &alloc::format!("{height}"))
}

/// Запомнить выбор масштаба.
pub fn store_scale(choice: u32) -> Result<(), crate::vfs::VfsError> {
    store_key("scale", mini_ui::theme::scale_choice_tag(choice))
}

/// Remember the size of the desktop icons (29.11).
pub fn store_icon_size(size: u8) -> Result<(), crate::vfs::VfsError> {
    store_key("icon_size", super::icons::ICON_SIZE_TAGS[usize::from(size.min(2))])
}

/// Remember the view of the desktop icons (22.12, «Вид ›»).
pub fn store_icon_view(grid: bool, auto: bool, shown: bool) -> Result<(), crate::vfs::VfsError> {
    let on = |value: bool| if value { "on" } else { "off" };
    store_key("icon_grid", on(grid))?;
    store_key("icon_auto", on(auto))?;
    store_key("icons_shown", on(shown))
}

/// Запомнить места значков стола (`место=ключ` через `|`).
pub fn store_icon_places(list: &str) -> Result<(), crate::vfs::VfsError> {
    store_key("icon_places", list)
}

/// Запомнить ярлыки, убранные со стола (подписи через `|`).
pub fn store_hidden_shortcuts(list: &str) -> Result<(), crate::vfs::VfsError> {
    store_key("hidden_shortcuts", list)
}

/// Программа для расширения `ext`: выбор человека (с 24.11 — в хранилище
/// настроек, `filetypes/.ext/default` области пользователя), прежняя строка
/// `open_with=` этого файла, затем умолчание системы (OBSOS для `.html`).
#[must_use]
pub fn open_with(ext: &str) -> Option<alloc::string::String> {
    use crate::config::registry::{self, Scope};
    if ext.is_empty() {
        return None;
    }
    let key = sysconf::store::default_key(ext);
    if let Some(command) = registry::get_in(Scope::User, &key).filter(|command| registry::program_exists(command)) {
        return Some(command);
    }
    if let Some(command) = sysconf::filetypes::chosen(&OPEN_WITH.lock(), ext) {
        return Some(alloc::string::String::from(command));
    }
    registry::default_program(ext)
}

/// Выбрал ли программу для `ext` сам человек (а не умолчание системы).
#[must_use]
pub fn chosen_by_person(ext: &str) -> bool {
    use crate::config::registry::{self, Scope};
    registry::get_in(Scope::User, &sysconf::store::default_key(ext)).is_some() || sysconf::filetypes::chosen(&OPEN_WITH.lock(), ext).is_some()
}

/// Запомнить программу для расширения — в хранилище настроек человека
/// (24.11; `desktop.cfg` больше не пишется).
pub fn store_open_with(ext: &str, command: &str) -> Result<(), crate::vfs::VfsError> {
    use crate::config::registry::{self, RegError, Scope};
    match registry::set(Scope::User, &sysconf::store::default_key(ext), Some(command.trim())) {
        Ok(()) => Ok(()),
        Err(RegError::Fs(err)) => Err(err),
        Err(RegError::BadKey) => Err(crate::vfs::VfsError::BadPath),
    }
}

/// Запомнить раскладку мониторов: и в файл, и в память (её же берёт
/// `outputs restore` и автозапуск NVIDIA без перезагрузки).
pub fn store_outputs(list: alloc::vec::Vec<crate::display::outputs::Saved>) -> Result<alloc::string::String, crate::vfs::VfsError> {
    let text = crate::display::outputs::format_saved(&list);
    crate::display::outputs::set_saved(list);
    if let Err(err) = store_key("outputs", &text) {
        // Живая система: корень только для чтения — на флешку (16.11).
        if crate::usb::stick_log::store_layout(&alloc::format!("outputs={text}\n")) {
            crate::kprintln!("  desktop     : monitor layout saved on the stick (\\FREEOS\\LAYOUT.TXT)");
            return Ok(text);
        }
        return Err(err);
    }
    Ok(text)
}

/// Запомнить громкость.
pub fn store_volume(volume: u8) -> Result<(), crate::vfs::VfsError> {
    store_key("volume", &alloc::format!("{volume}"))
}

/// Запомнить, что показывает панель.
pub fn store_panel(pref: super::settings::PanelPref, on: bool) -> Result<(), crate::vfs::VfsError> {
    let key = match pref {
        super::settings::PanelPref::Uptime => "panel_uptime",
        super::settings::PanelPref::Date => "panel_date",
        super::settings::PanelPref::Labels => "panel_labels",
        super::settings::PanelPref::Animations => {
            // Обе анимации «Оформления» (20.11): строка `look=` главнее.
            return super::look::store();
        }
    };
    store_key(key, if on { "on" } else { "off" })
}

/// Записать строку `key=value` (для `deskcfg`: панель и «Пуск»).
pub fn store_line(key: &str, value: &str) -> Result<(), crate::vfs::VfsError> {
    store_key(key, value)
}

/// То же в файле самого человека (23.12): его права, его папка.
fn store_own(path: &str, key: &str, value: &str) -> Result<(), crate::vfs::VfsError> {
    use crate::vfs::VfsError;
    use crate::vfs::perm::Access;
    let cred = crate::user::session::credentials();
    let text = match crate::fs::read(path, LIMIT) {
        Some(Ok((bytes, _))) => alloc::string::String::from_utf8(bytes).unwrap_or_default(),
        _ => alloc::string::String::new(),
    };
    let updated = config::replace_key(&text, key, value);
    if let Some((folder, _)) = path.rsplit_once('/') {
        let _ = crate::fs::mkdir_as(cred, folder, 0o755);
    }
    let node = match crate::fs::resolve_as(cred, path, Access::WRITE).ok_or(VfsError::NotFound)? {
        Ok(node) => {
            node.truncate(0)?;
            node
        }
        Err(VfsError::NotFound) => crate::fs::create_as(cred, path, 0o644).ok_or(VfsError::NotFound)??,
        Err(err) => return Err(err),
    };
    node.write_at(0, updated.as_bytes())?;
    let _ = crate::fs::sync_all();
    Ok(())
}

/// Правится одна строка файла, остальные остаются как были.
fn store_key(key: &str, value: &str) -> Result<(), crate::vfs::VfsError> {
    if !MACHINE.contains(&key) {
        if let Some(path) = own_path() {
            return store_own(&path, key, value);
        }
    }
    let text = config::text(CONFIG, LIMIT);
    let updated = config::replace_key(&text, key, value);
    config::write(CONFIG, &updated)
}

// Разбор строки `theme=` и его тесты — в `sysconf`: ядро под хост не
// собирается, и `#[cfg(test)]` здесь никогда бы не запустился.
