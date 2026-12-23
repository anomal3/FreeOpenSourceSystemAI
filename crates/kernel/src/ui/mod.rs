//! Рабочий стол: окна, панель задач, меню запуска и оконный менеджер.
//!
//! # Чем это не является
//!
//! Ни X11, ни Wayland. Здесь нет ни протокола, ни клиентов, ни сервера: окно —
//! это структура в том же ядре, у него есть поверхность в памяти и место на
//! экране. Смысл всей затеи ровно в этом: оконная система, которая помещается в
//! голову целиком, а не в несколько сотен тысяч строк.
//!
//! # Из чего состоит стол
//!
//! * [`compositor`] — порядок слоёв, учёт изменённого, сборка кадра, фон;
//! * [`window`] — окно с рамкой, заголовком, кнопкой закрытия и содержимым;
//! * [`panel`] — панель задач и меню запуска;
//! * [`files`] — файловый менеджер;
//! * этот модуль — глобальное состояние и **оконный менеджер**: он первым видит
//!   каждое нажатие и решает, кому оно достанется.
//!
//! # Кто получает клавишу
//!
//! Порядок разбора, сверху вниз:
//!
//! 1. открытое меню — пока оно открыто, оно забирает всё;
//! 2. сочетания оконного менеджера (Meta, Alt+Tab, Alt+F4, Win+стрелки);
//! 3. активное окно, если оно умеет обрабатывать клавиши (файловый менеджер);
//! 4. оболочка — но только если активно именно её окно.
//!
//! Последний пункт — то, чего до этой фазы не было вовсе: раньше ввод всегда
//! уходил в оболочку, а «переключение окон» переставляло их по глубине, ничего
//! не меняя во вводе. Теперь фокус — это фокус.
//!
//! # Почему менеджер живёт здесь, а не в задаче оболочки
//!
//! Потому что оболочка — одна из программ, а не хозяин экрана. Задача оболочки
//! отдаёт каждое событие в [`dispatch`] и получает обратно либо `None` («стол
//! разобрался сам»), либо событие, которое действительно предназначено ей.
//! Когда появится пользовательское пространство, на месте этого вызова окажется
//! доставка события процессу — а не переписанный оконный менеджер.

// Словарь элементов (`paint`) и палитра (`theme`) с фазы 47c живут в
// `mini_ui`, а не здесь. Переезд не косметический: окно перестало быть частью
// ядра, и рисовать теми же цветами обязаны обе стороны границы привилегий —
// иначе файловый менеджер выглядит на этом столе чужой программой. Зависимостей
// от ядра у них не было ни одной, так что переезд свёлся к переносу двух файлов.
pub mod appicon;
pub mod appnote;
pub mod capture;
pub mod clipboard;
pub mod compositor;
pub mod context;
pub mod deskcfg;
pub mod deskicons;
pub mod dialog;
pub mod dragdrop;
pub mod ending;
pub mod icons;
pub mod lock;
/// Signing out and signing in as another user (23.12).
pub mod logon;
pub mod uac;
/// First-run setup after the installation (29.11).
pub mod oobe;
// 21.12: network components (Proton, Wine, Chromium, OBS, VLC after the installation).
pub mod netcomp;
pub mod look;
pub mod panel;
pub mod powersheet;
pub mod pointer;
pub mod png;
pub mod prefs;
pub mod saver;
pub mod settings;
pub mod sharepick;
pub mod snip;
pub mod sounds;
pub mod flight;
pub mod framegap;
/// Запасные глифы терминала из TrueType системы (21.12).
pub mod glyphs;
pub mod gesture;
pub mod home;
pub mod keyboard;
pub mod shade;
pub mod start;
pub mod startapps;
pub mod tray;
pub mod statusbar;
pub mod term;
pub mod thumbs;
pub mod snaplay;
pub mod snapassist;
pub mod notecenter;
pub mod toast;
pub mod usbnote;
pub mod launch;
mod exeicon;
pub mod origin;
pub mod traypop;
pub mod trash;
pub mod wallart;
pub mod wallpaper;
pub mod wifiart;
pub mod window;
pub mod winapps;
pub mod openwith;
pub mod xdgentry;

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use mini_ui::theme;
use mini_ui::{Rect, Screen, Surface};
use user_abi::{
    WIN_CLOSE, WIN_FOCUS, WIN_KEY, WIN_KEYUP, WIN_LEAVE, WIN_MOVE, WIN_POINTER, WIN_RELEASE, WIN_WHEEL, WinEvent,
};

use crate::input::keymap;
use crate::input::{Buttons, KeyCode, KeyEvent, Modifiers, PointerEvent};
use crate::sync::SpinLock;
use crate::{arch, kprintln, mm};

use compositor::Compositor;
use panel::{NetState, PanelHit, Status, TrayItem};
use settings::Section;
pub use window::App;
use dialog::{AboutFacts, Answer, Dialog};
use window::{Hit, RenameStep, Window};

/// Насколько сдвигается окно за одно нажатие Ctrl+стрелка.
///
/// Крупный шаг, а не пиксель: без мыши перетаскивание — это серия нажатий, и
/// шагом в точку окно двигали бы минуту. Каждый шаг — это два прямоугольника
/// перерисовки, то есть цена тоже не нулевая.
const MOVE_STEP: i32 = 32;

// Двойной щелчок — `mini_ui::click` (21.12): 500 мс и 4 px, как в Windows;
// время — прихода нажатия (`PointerEvent::at_ms`), поэтому запас 700 мс
// (24.10, время разбора под нагрузкой) больше не нужен.

/// The desktop lives in the heap (12.12): [`with_desktop`] takes it out of the
/// lock for the time of the action, and a `Compositor` by value (~21 KiB with
/// the remote session) copied into the frame of every caller overflowed the
/// 64 KiB stack of the `power` task on restart (`shut_down` -> `ending_note`).
/// Boxed, only the pointer moves.
static DESKTOP: SpinLock<Option<alloc::boxed::Box<Compositor>>> = SpinLock::new(None);

/// Фреймбуфер, на котором стол рисует сейчас: от прошивки или от последней
/// смены режима. Драйвер сверяет с ним, тот ли адаптер показывает картинку.
static FRAMEBUFFER: SpinLock<boot_info::Framebuffer> = SpinLock::new(boot_info::Framebuffer::NONE);

/// Фреймбуфер, на котором стол рисует сейчас (для снимка экрана по кабелю).
#[must_use]
pub fn framebuffer() -> boot_info::Framebuffer {
    *FRAMEBUFFER.lock()
}

/// Когда был прошлый щелчок по значку и по какому именно.
///
/// Обычные статики, а не поле стола: стол вынимается из-под замка на время
/// работы, и класть в него состояние, которое нужно **между** двумя вызовами,
/// значит гадать, тот ли это стол.
/// Окна группы, показанные списком над кнопкой панели задач, — по номерам
/// пунктов меню.
static GROUP: SpinLock<alloc::vec::Vec<App>> = SpinLock::new(alloc::vec::Vec::new());

/// Кнопка панели задач под указателем и с какого мига он на ней стоит.
///
/// Список окон над кнопкой открывается наведением, как в Windows (24.10:
/// «Файлы приходится нажимать, а в Windows при наведении работает»), но не
/// сразу: указатель, проезжающий по панели, открывал бы по списку на кнопку.
static HOVER_BUTTON: SpinLock<Option<(App, u64)>> = SpinLock::new(None);

/// Список окон открыт наведением — тогда здесь кнопка, над которой он стоит:
/// указатель ушёл и с неё, и со списка — список закрывается сам.
static HOVER_LIST: SpinLock<Option<Rect>> = SpinLock::new(None);

/// Сколько держать указатель на кнопке до списка — как у Windows.
const HOVER_OPEN_MS: u64 = 400;

/// Ждёт ли стол, не откроется ли список окон по наведению: оболочке тогда
/// надо будить его чаще (см. [`hover_tick`]).
#[must_use]
pub fn hover_pending() -> bool {
    HOVER_BUTTON.lock().is_some()
}

/// Открыть список окон над кнопкой, если указатель простоял на ней
/// [`HOVER_OPEN_MS`]: движений мыши в это время нет, и проверить больше
/// некому.
pub fn hover_tick() {
    let status = status_now();
    with_desktop(|desktop| {
        let (x, y) = desktop.pointer_position();
        hover_button(desktop, x, y, &status);
        desktop.present();
    });
}

/// Указатель над панелью задач без открытых меню: отсчитать наведение на
/// кнопку и, когда пора, открыть над ней список окон.
fn hover_button(desktop: &mut Compositor, x: i32, y: i32, status: &Status) {
    let over = match desktop.panel_at(x, y) {
        Some(PanelHit::Window(app))
            if !desktop.context_open() && !desktop.menu_open() && !desktop.thumbs_open() && desktop.dragging().is_none() =>
        {
            Some(app)
        }
        _ => None,
    };
    let now = crate::time::uptime_ms();
    let due = {
        let mut hover = HOVER_BUTTON.lock();
        match (over, *hover) {
            (None, _) => {
                *hover = None;
                None
            }
            (Some(app), Some((was, since))) if app == was => {
                (now.saturating_sub(since) >= HOVER_OPEN_MS).then_some(app)
            }
            (Some(app), _) => {
                *hover = Some((app, now));
                None
            }
        }
    };
    if let Some(app) = due {
        *HOVER_BUTTON.lock() = None;
        open_thumbs_for(desktop, app, status, true, (x, y));
    }
}

/// Миниатюры окон программы над её кнопкой (72e, макет 04). `hovered` —
/// открыты наведением и закроются, когда указатель уйдёт.
/// `at` — указатель: полоса встаёт над кнопкой панели под ним (22.11).
fn open_thumbs_for(desktop: &mut Compositor, app: App, status: &Status, hovered: bool, at: (i32, i32)) {
    let mut members = if panel::labels() { alloc::vec::Vec::new() } else { desktop.group_members(app) };
    if members.is_empty() {
        members.push(app);
    }
    if let Some(rect) = desktop.open_thumbs_at(members, app, Some(at)) {
        *HOVER_LIST.lock() = hovered.then(|| desktop.thumbs_area().map_or(rect, |(_, button)| button));
        kprintln!(
            "  desktop     : thumbnails at {},{} {}x{}{}",
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            if hovered { " (hover)" } else { "" }
        );
    }
    desktop.refresh_panel(status);
}

/// Указатель над открытыми миниатюрами: подсветка карточки; открытые
/// наведением закрываются, когда указатель ушёл и с них, и с кнопки.
fn hover_thumbs(desktop: &mut Compositor, x: i32, y: i32, status: &Status) {
    let hover_list = *HOVER_LIST.lock();
    if let (Some(button), Some((strip, _))) = (hover_list, desktop.thumbs_area()) {
        let keep = strip.union(&button);
        let margin = 8;
        let inside = x >= keep.x - margin && x < keep.right() + margin && y >= keep.y - margin && y < keep.bottom() + margin;
        if !inside {
            *HOVER_LIST.lock() = None;
            desktop.close_thumbs();
            kprintln!("  desktop     : thumbnails closed");
            desktop.refresh_panel(status);
            return;
        }
    }
    desktop.thumbs_hover(x, y);
}

/// Щелчок при открытых миниатюрах. `true` — щелчок забран.
fn press_thumbs(desktop: &mut Compositor, x: i32, y: i32, status: &Status) -> bool {
    let hovered = HOVER_LIST.lock().is_some();
    match desktop.thumbs_hit(x, y) {
        // Крестик: окно закрывается, полоса остаётся с оставшимися.
        Some((app, true)) => {
            let rest: alloc::vec::Vec<App> = desktop.thumbs_apps().into_iter().filter(|other| *other != app).collect();
            // Над той же кнопкой, над которой полоса стояла (22.11).
            let at = desktop.thumbs_area().map(|(_, button)| (button.x + button.w as i32 / 2, button.y + button.h as i32 / 2));
            close_from_panel(desktop, app);
            let rest: alloc::vec::Vec<App> = rest.into_iter().filter(|other| desktop.index_of(*other).is_some()).collect();
            match rest.first().copied() {
                Some(anchor) => {
                    desktop.open_thumbs_at(rest, anchor, at);
                }
                None => {
                    *HOVER_LIST.lock() = None;
                    desktop.close_thumbs();
                }
            }
            desktop.refresh_panel(status);
            true
        }
        Some((app, false)) => {
            *HOVER_LIST.lock() = None;
            desktop.close_thumbs();
            launch(desktop, app);
            desktop.refresh_panel(status);
            true
        }
        None => {
            *HOVER_LIST.lock() = None;
            desktop.close_thumbs();
            kprintln!("  desktop     : thumbnails closed");
            // Открытые наведением щелчка мимо себя не съедают.
            !hovered
        }
    }
}

/// Список окон `members` строками над кнопкой окна `anchor` (меню стола; с
/// 72e над кнопкой панели — миниатюры, см. [`open_thumbs_for`]).
fn open_list_of(
    desktop: &mut Compositor,
    anchor: App,
    members: alloc::vec::Vec<App>,
    status: &Status,
    hovered: bool,
    with_close: bool,
) {
    let labels = members.iter().map(|member| (name_of(desktop, *member), String::new())).collect::<alloc::vec::Vec<_>>();
    let mut items: alloc::vec::Vec<context::Action> =
        (0..members.len()).map(|index| context::Action::Window(index as u8)).collect();
    if with_close {
        items.push(if members.len() > 1 { context::Action::CloseAll } else { context::Action::CloseOne });
    }
    let (x, y) = desktop.pointer_position();
    let button = desktop.button_under(anchor, x, y).unwrap_or(Rect::new(x, y, 1, 1));
    *GROUP.lock() = members;
    desktop.context_handlers(labels);
    desktop.open_context(button.x, button.y, &items);
    // Подсветка — у строки под указателем, а не у первой: список открылся
    // под рукой, и указатель стоит на кнопке, а не в нём.
    desktop.context_select_none();
    *HOVER_LIST.lock() = hovered.then_some(button);
    if let Some(rect) = desktop.context_rect() {
        kprintln!(
            "  desktop     : context menu at {},{} {}x{} for group{}",
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            if hovered { " (hover)" } else { "" }
        );
    }
    desktop.refresh_panel(status);
}

/// Меню кнопки панели правой кнопкой (макет 11): «Закрепить на панели
/// задач», «Закрыть окно», «Закрыть все окна».
fn open_close_menu(desktop: &mut Compositor, app: App, status: &Status) {
    let mut members = if panel::labels() { alloc::vec::Vec::new() } else { desktop.group_members(app) };
    if members.is_empty() {
        members.push(app);
    }
    // Окно кнопки — первым: «Закрыть окно» закрывает его, «Закрыть все
    // окна» — всю группу (у одного окна второй пункт погашен).
    if let Some(at) = members.iter().position(|member| *member == app) {
        let first = members.remove(at);
        members.insert(0, first);
    }
    let single = members.len() < 2;
    let (x, y) = desktop.pointer_position();
    // The button that was clicked - on the taskbar under the pointer (29.11).
    let button = desktop.button_under(app, x, y).unwrap_or(Rect::new(x, y, 1, 1));
    *GROUP.lock() = members;
    // «Недавние» этой программы (макет 11) — над закреплением и закрытием.
    let group = desktop.find(app).map(|window| window.group.clone()).unwrap_or_default();
    let recent: alloc::vec::Vec<(String, String)> = RECENT
        .lock()
        .iter()
        .filter(|(command, _)| !group.is_empty() && command.split_whitespace().any(|word| word == group))
        .take(5)
        .cloned()
        .collect();
    let mut items = alloc::vec::Vec::new();
    if !recent.is_empty() {
        items.push(context::Action::RecentHeader);
        items.extend((0..recent.len()).map(|index| context::Action::Recent(index as u8)));
    }
    items.extend_from_slice(&context::Action::ON_BUTTON);
    desktop.context_handlers(recent.iter().map(|(_, path)| (String::from(context::base_name(path)), path.clone())).collect());
    *RECENT_MENU.lock() = recent;
    // «Закрепить на панели задач» (20.11): ключ программы окна; без ключа
    // (окно .NET, задача без пути) пункт серый.
    let key = pin_key_of_group(&group);
    context::UNPIN_TASKBAR.store(key.as_deref().is_some_and(deskcfg::task_pinned), Ordering::Relaxed);
    let unkeyed = key.is_none();
    *PIN_KEY.lock() = key;
    desktop.open_context(button.x, button.y, &items);
    let mut off = alloc::vec::Vec::new();
    if single {
        off.push(context::Action::CloseAll);
    }
    if unkeyed {
        off.push(context::Action::PinTaskbar);
    }
    if !off.is_empty() {
        desktop.context_set_off(off);
    }
    desktop.context_select_none();
    if let Some(rect) = desktop.context_rect() {
        kprintln!("  desktop     : context menu at {},{} {}x{} for button", rect.x, rect.y, rect.w, rect.h);
    }
    desktop.refresh_panel(status);
}

/// Ключ закрепления программы, чьи окна собираются в группу `group`
/// (`deskcfg`, 20.11): строка манифеста «Пуска» или пакет из `/opt`.
fn pin_key_of_group(group: &str) -> Option<String> {
    if group.is_empty() {
        return None;
    }
    if let Some(entry) = startapps::ENTRIES.iter().find(|entry| entry.group == group) {
        return Some(String::from(entry.key));
    }
    let name = group.strip_prefix("/opt/")?.split('/').next()?;
    Some(alloc::format!("pkg:{name}"))
}

/// Ключ закрепления ярлыка программы на столе (27.11) по его команде:
/// пакет с этой строкой запуска (`pkg:<имя>`), иначе программа манифеста
/// «Пуска» или пакет из `/opt` по первому слову команды.
fn pin_key_of_command(command: &str) -> Option<String> {
    let command = command.trim();
    if let Some(launcher) = panel::list_packages().into_iter().find(|launcher| launcher.start.trim() == command) {
        return Some(alloc::format!("pkg:{}", launcher.name));
    }
    pin_key_of_group(command.split_whitespace().next()?)
}

/// Ключ программы, для которой открыто меню кнопки панели.
static PIN_KEY: SpinLock<Option<String>> = SpinLock::new(None);

/// Меню закреплённой кнопки без окон: только «Открепить».
fn open_pin_menu(desktop: &mut Compositor, index: usize, x: i32, y: i32, status: &Status) {
    let Some(key) = desktop.panel_pin_key(index) else {
        return;
    };
    context::UNPIN_TASKBAR.store(true, Ordering::Relaxed);
    *PIN_KEY.lock() = Some(key);
    desktop.open_context(x, y, &[context::Action::PinTaskbar]);
    desktop.context_select_none();
    if let Some(rect) = desktop.context_rect() {
        kprintln!("  desktop     : context menu at {},{} {}x{} for pinned button", rect.x, rect.y, rect.w, rect.h);
    }
    desktop.refresh_panel(status);
}

/// Файлы, открытые столом (команда программы и путь), — новые первыми.
static RECENT: SpinLock<alloc::vec::Vec<(String, String)>> = SpinLock::new(alloc::vec::Vec::new());
/// Недавние файлы для «Пуска» (команда и путь), новые первыми.
pub(crate) fn recent_files() -> alloc::vec::Vec<(String, String)> {
    RECENT.lock().iter().take(8).cloned().collect()
}

/// «Недавние» открытого меню кнопки.
static RECENT_MENU: SpinLock<alloc::vec::Vec<(String, String)>> = SpinLock::new(alloc::vec::Vec::new());

/// Открыть файл программой и запомнить его в «Недавних».
fn open_file(desktop: &mut Compositor, command: &str, path: &str) {
    {
        let mut recent = RECENT.lock();
        recent.retain(|(c, p)| !(c == command && p == path));
        if recent.try_reserve(1).is_ok() {
            recent.insert(0, (String::from(command), String::from(path)));
            recent.truncate(30);
        }
    }
    // Программа Windows (22.11) — с правами пакета `proton`, путь с `%20`.
    if command.contains(panel::PROTON_SCRIPT) {
        run_choice(desktop, panel::proton_choice(openwith::line(command, path)));
        return;
    }
    start(desktop, &openwith::line(command, path));
}

/// Закрыть окно так же, как его крестик: окно программы закрывает она сама.
fn close_from_panel(desktop: &mut Compositor, app: App) {
    // Имя — до закрытия: у окна программы оно живёт в самом окне.
    let name = name_of(desktop, app);
    if request_close(desktop, app) {
        kprintln!("  desktop     : close requested of '{name}'");
    } else if desktop.close(app) {
        kprintln!("  desktop     : closed '{name}'");
    }
    log_focus(desktop);
}

/// Указатель над открытым меню стола: подсветить пункт под ним, у списка
/// окон — показать окно строки поверх всех; список, открытый наведением,
/// закрыть, когда указатель ушёл и с него, и с кнопки.
fn hover_context(desktop: &mut Compositor, x: i32, y: i32, status: &Status) {
    if desktop.context_editing() {
        return;
    }
    let hover_list = *HOVER_LIST.lock();
    if let (Some(button), Some(list)) = (hover_list, desktop.context_rect()) {
        let keep = list.union(&button);
        let margin = 8;
        let inside = x >= keep.x - margin && x < keep.right() + margin && y >= keep.y - margin && y < keep.bottom() + margin;
        if !inside {
            *HOVER_LIST.lock() = None;
            desktop.close_context();
            kprintln!("  desktop     : context menu closed");
            desktop.refresh_panel(status);
            return;
        }
    }
    match desktop.context_action_at(x, y) {
        Some(action) => {
            desktop.context_select(action);
            let peek = match action {
                context::Action::Window(number) | context::Action::CloseWindow(number) => {
                    GROUP.lock().get(usize::from(number)).copied()
                }
                _ => None,
            };
            desktop.set_peek(peek);
        }
        None => {
            desktop.context_select_none();
            desktop.set_peek(None);
        }
    }
}

/// Текст буфера обмена — копией (`SYS_CLIPBOARD`). Буфер один на систему,
/// с Wayland вместе (24.11, [`clipboard`]).
#[must_use]
pub fn clipboard() -> String {
    clipboard::text()
}

/// Положить текст в буфер обмена (`SYS_CLIPBOARD`).
pub fn set_clipboard(text: String) {
    clipboard::set_text(text);
}

/// Левую кнопку нажали в терминале и держат: движение мыши тянет выделение.
static SELECTING: AtomicBool = AtomicBool::new(false);

/// Самое длинное, что вставка набирает за раз (14.12: было 1000, длинная
/// команда `curl … | bash` или ключ API должны помещаться целиком).
const PASTE_LIMIT: usize = 16384;

/// Вставка в терминал (14.12): знаки ждут здесь и уходят в очередь ввода
/// порциями, пока в ней (и в очереди вкладки) есть место — см. [`feed_paste`].
/// Раньше весь текст набирался сразу, очередь ввода в 128 событий
/// переполнялась, и строка обрывалась на ~58-м знаке.
static PASTE: SpinLock<alloc::collections::VecDeque<char>> = SpinLock::new(alloc::collections::VecDeque::new());

/// Последняя точка указателя, пока тянут выделение в терминале (14.12).
static SELECT_POINT: SpinLock<(i32, i32)> = SpinLock::new((0, 0));
/// Указатель с выделением ушёл за верх или низ текста терминала: вид
/// прокручивается сам (см. [`select_scroll_tick`]).
static SELECT_EDGE: AtomicBool = AtomicBool::new(false);
/// Когда вид последний раз прокручен за выделением, мс.
static SELECT_SCROLL_MS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// Вид уже прокручивался за этим выделением (журнал — раз на жест).
static SELECT_SCROLLED: AtomicBool = AtomicBool::new(false);

/// Двойной щелчок по значку стола (21.12: общее правило `mini_ui::click` —
/// до него время запоминалось на каждом щелчке и серия после «открыть» не
/// начиналась заново, и одиночные щелчки после двойного открывали значок).
static ICON_CLICKS: SpinLock<mini_ui::click::Clicks<usize>> = SpinLock::new(mini_ui::click::Clicks::new());
/// Двойной щелчок по заголовку окна (20.11): развернуть окно или вернуть.
static TITLE_CLICKS: SpinLock<mini_ui::click::Clicks<App>> = SpinLock::new(mini_ui::click::Clicks::new());

/// Что делает левая кнопка, нажатая на столе, пока её держат (01.11).
enum IconGesture {
    /// Нажали на значок: дальше его (и всё выделенное) несут.
    Carry { x0: i32, y0: i32, moved: bool },
    /// Нажали на пустое место: тянут рамку; `keep` — выделенное до неё (Ctrl).
    Band { x0: i32, y0: i32, keep: alloc::vec::Vec<usize> },
}

/// Жест левой кнопки на столе; кончается отпусканием.
static ICON_GESTURE: SpinLock<Option<IconGesture>> = SpinLock::new(None);

/// С какого сдвига нажатие на значок становится переносом, а не щелчком.
const CARRY_THRESHOLD: i32 = 4;

/// Палец на значке телефона (04.11, как у Android): отпустили быстро —
/// открыть; держат [`ICON_HOLD_MS`] не сдвигая — значок поднят (вибро) и
/// идёт за пальцем; сдвинули раньше — это смахивание, значок не трогаем.
#[derive(Clone, Copy)]
struct IconHold {
    index: usize,
    x0: i32,
    y0: i32,
    at: u64,
    lifted: bool,
}

static ICON_HOLD: SpinLock<Option<IconHold>> = SpinLock::new(None);
const ICON_HOLD_MS: u64 = 450;
/// Насколько палец может дрогнуть, пока ждут долгое нажатие.
const ICON_HOLD_SLOP: i32 = 14;

/// Ждут ли долгое нажатие — стол тогда будит себя кадрами.
pub fn icon_holding() -> bool {
    ICON_HOLD.lock().is_some_and(|hold| !hold.lifted)
}

/// Шаг кадра: палец продержали достаточно — поднять значок.
pub fn check_icon_hold(desktop: &mut Compositor) {
    let mut hold = ICON_HOLD.lock();
    let Some(state) = hold.as_mut() else { return };
    if state.lifted || crate::time::uptime_ms().saturating_sub(state.at) < ICON_HOLD_MS {
        return;
    }
    state.lifted = true;
    drop(hold);
    crate::arch::vibrate(30);
    desktop.lift_icons(0, 0);
    kprintln!("  desktop     : icon lifted by a long press");
}

/// Палец на полоске жеста телефона (04.11, см. [`gesture`]): от нажатия у
/// низа экрана до отпускания.
static SWIPE: SpinLock<Option<gesture::Swipe>> = SpinLock::new(None);

/// Палец на карточке переключателя (или строке листа свёрнутых): отпустили на
/// месте — открыть программу, увели вверх — закрыть. Программа и `y` нажатия.
static CARD: SpinLock<Option<(App, i32)>> = SpinLock::new(None);

/// Ждут ли задержку пальца на полоске — стол тогда будит себя кадрами.
pub fn gesture_holding() -> bool {
    SWIPE.lock().is_some_and(|swipe| !swipe.done && swipe.rise() > 0)
}

/// Шаг `tick`: поднятый палец простоял [`gesture::HOLD_MS`] — переключатель.
fn check_gesture_hold(desktop: &mut Compositor, status: &Status) {
    let now = crate::time::uptime_ms();
    let held = {
        let mut swipe = SWIPE.lock();
        match swipe.as_mut() {
            Some(state) if state.held(now, desktop.scale()) => {
                state.done = true;
                true
            }
            _ => false,
        }
    };
    if held {
        kprintln!("  desktop     : gesture swipe up and hold");
        open_switcher(desktop, status);
    }
}

/// Домой: всё, что на экране, уходит в стопку дока полётом. Сворачивается
/// снизу вверх, чтобы видимый полёт достался верхнему окну — тому, что
/// человек и видел.
fn go_home(desktop: &mut Compositor, status: &Status) -> usize {
    let mut count = 0;
    for app in desktop.front_apps() {
        let name = name_of(desktop, app);
        if desktop.minimize(app) {
            kprintln!("  desktop     : minimized '{name}'");
            count += 1;
        }
    }
    log_focus(desktop);
    desktop.refresh_panel(status);
    count
}

/// Переключатель программ: программа на экране уходит в стопку, над доком
/// встаёт лист со всеми открытыми.
fn open_switcher(desktop: &mut Compositor, status: &Status) {
    go_home(desktop, status);
    let count = desktop.open_switcher();
    if count > 0 {
        kprintln!("  desktop     : app switcher opened with {count} app(s)");
    }
    desktop.refresh_panel(status);
    desktop.present();
}

/// Жест вбок: соседняя программа встаёт на место той, что на экране.
/// `previous` — вправо, к программе, ушедшей с экрана последней; влево — к
/// самой давней, так листание идёт по кругу.
fn switch_app(desktop: &mut Compositor, previous: bool, status: &Status) {
    let Some(from) = desktop.front_apps().last().copied() else {
        return;
    };
    let others = desktop.recent_minimized();
    let to = if previous { others.first() } else { others.last() };
    let Some(&to) = to else {
        kprintln!("  desktop     : no other app to switch to");
        return;
    };
    let (from_name, to_name) = (name_of(desktop, from), name_of(desktop, to));
    if desktop.switch_to(from, to) {
        kprintln!(
            "  desktop     : switched {} from '{from_name}' to '{to_name}'",
            if previous { "back" } else { "forward" }
        );
        log_focus(desktop);
    }
    desktop.refresh_panel(status);
}

/// Палец отпустили после жеста по полоске.
fn gesture_end(desktop: &mut Compositor, swipe: gesture::Swipe, status: &Status) {
    match swipe.outcome(desktop.screen_height(), desktop.scale()) {
        gesture::Outcome::Home => {
            let count = go_home(desktop, status);
            kprintln!("  desktop     : home gesture, {count} app(s) minimized");
        }
        gesture::Outcome::Switcher => {
            kprintln!("  desktop     : gesture swipe up past the switcher line");
            open_switcher(desktop, status);
        }
        gesture::Outcome::Previous => switch_app(desktop, true, status),
        gesture::Outcome::Next => switch_app(desktop, false, status),
        gesture::Outcome::Nothing => {}
    }
}

/// Отпустили карточку переключателя: на месте — открыть, увели вверх —
/// закрыть программу.
fn card_end(desktop: &mut Compositor, app: App, y0: i32, y: i32, status: &Status) {
    desktop.close_tray();
    let rise = mini_ui::paint::Ctx::scaled(desktop.scale()).px(gesture::CARD_RISE) as i32;
    if y0 - y >= rise {
        let name = name_of(desktop, app);
        kprintln!("  desktop     : card of '{name}' swiped away");
        if request_close(desktop, app) {
            kprintln!("  desktop     : close requested of '{name}'");
        } else if desktop.close(app) {
            kprintln!("  desktop     : closed '{name}'");
        }
        log_focus(desktop);
    } else {
        launch(desktop, app);
    }
    desktop.refresh_panel(status);
    desktop.present();
}

/// Последний щелчок был по столу (значку или пустому месту), а не по окну:
/// F2 тогда переименовывает значок.
static DESK_FOCUS: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------------------
// Запуск
// ---------------------------------------------------------------------------

/// Поднять рабочий стол на этом фреймбуфере.
///
/// Возвращает `false`, если экрана нет или памяти под окна не хватило. Ядро в
/// этом случае продолжает работать с оболочкой в серийной консоли — графика не
/// является условием работы системы.
/// Масштаб, которым рисует стол, в процентах (100…200; 0 — стола ещё нет): его получают
/// программы в `SysInfo::flags`. Один источник правды (20.11): раньше здесь
/// лежал выбор человека («Авто» = 0), и программа считала «авто» от ширины
/// экрана сама — после смены режима NVIDIA 1280 → 2560 стол остался в 100 %,
/// а «Файлы» рисовали в 200 %.
static APPLIED_SCALE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Масштаб стола для программ в процентах (0 — стола нет, программа
/// считает сама).
pub fn applied_scale_choice() -> u32 {
    APPLIED_SCALE.load(Ordering::Relaxed)
}

/// Ряд шрифта для дробного масштаба (20.11): кегли под 125/150/175/200 %
/// лежат файлами `ui-NNN.fnt` в `/usr/share/fonts/fossai` (в каждый бинарь
/// их не вшить — это ~0,6 МБ на программу). Читается один раз и остаётся в
/// памяти. Файла нет — рисуется ближайший встроенный ряд.
pub fn load_font_pack(scale: mini_ui::Scale) {
    use mini_ui::typeface;
    let pct = scale.pct();
    if theme::is_mobile() || !typeface::pack_wanted(pct) {
        return;
    }
    let Some(path) = typeface::pack_path(pct) else {
        return;
    };
    match crate::fs::read(&path, 2 * 1024 * 1024) {
        Some(Ok((bytes, _))) => {
            let size = bytes.len();
            let bytes: &'static [u8] = alloc::boxed::Box::leak(bytes.into_boxed_slice());
            if typeface::install_pack(bytes).is_some() {
                kprintln!("  desktop     : font tier {pct}% from {path} ({} KiB)", size / 1024);
            } else {
                kprintln!("  desktop     : font tier {pct}%: {path} damaged, nearest built-in");
            }
        }
        _ => kprintln!("  desktop     : font tier {pct}%: no {path}, nearest built-in"),
    }
}

pub fn init(fb: &boot_info::Framebuffer, boot_flags: u64) -> bool {
    let Some(screen) = Screen::new(fb) else {
        return false;
    };
    *FRAMEBUFFER.lock() = *fb;
    mini_ui::caret::set_clock(crate::time::uptime_ms);

    // Форма машины запоминается **до** масштаба и до палитры: от неё зависят и
    // множитель геометрии, и раскладка стола, и то, как открываются окна.
    // Спрашивается она у экрана, а не у настройки: человек, включивший систему
    // на телефоне, не должен сначала объяснять ей, что это телефон.
    theme::set_form(theme::form_for(screen.width(), screen.height()));
    // Тема читается **до** создания композитора: палитра выбирается один раз,
    // при сборке первого кадра, и тема, применённая после, потребовала бы
    // перекрасить всё заново — то есть показать человеку вспышку чужого цвета
    // на каждой загрузке. Масштаб — после неё: выбор человека лежит там же.
    prefs::adopt();
    let choice = theme::scale_choice();
    let scale = theme::geometry_scale_for(choice, screen.width(), screen.height());
    load_font_pack(scale);
    // Знаки, которых нет в растровом начертании терминала (21.12: `❯`).
    glyphs::load();
    APPLIED_SCALE.store(scale.pct(), Ordering::Relaxed);
    // Буфер кадра — условие работы стола, а не украшение: без него собирать
    // картинку негде. Не хватило памяти — система работает в серийной линии,
    // ровно как на машине без фреймбуфера.
    // Стол поднимается на одном экране — основном; остальные мониторы
    // подключаются, когда реестр их узнает (см. [`attach_outputs`]).
    let primary = compositor::OutputSlot {
        rect: mini_ui::Rect::new(0, 0, screen.width(), screen.height()),
        screen,
        backend: primary_backend(),
        primary: true,
    };
    let Some(mut desktop) = Compositor::new(alloc::vec![primary], scale) else {
        return false;
    };

    // Окно оболочки обязательно: без него системе негде принять команду.
    //
    // Второго окна ядро больше не заводит. До фазы 47b здесь открывалось окно
    // состояния — оно перекрывало оболочку и тем показывало, что композитор
    // складывает слои, а не рисует два независимых прямоугольника. Теперь
    // монитор системы это программа (`/bin/sysmon`), её поднимает супервизор, и
    // перекрытие получается то же самое — только окно приходит снаружи ядра.
    //
    // С 25.11 окно оболочки на загрузке не открывается (Роман: «при загрузке
    // открывается терминал и сыплет журналом»): оболочка работает и без
    // него — читает серийную линию и разбирает ввод стола, — а окно
    // открывается по просьбе («Пуск» → «Терминал», Win+R `cmd`). Журнал —
    // в «Журнале событий» и в файле журнала. Стенд просит окно меткой
    // `\FREEOS\CONSOLE` ([`boot_info::BOOT_CONSOLE`]): его сценарии набирают в
    // оболочку и смотрят на неё. Телефон — как был: там окно оболочки и есть
    // экран разработчика.
    if boot_flags & boot_info::BOOT_CONSOLE != 0 || theme::is_mobile() {
        let Some(terminal) = build(&desktop, App::Terminal) else {
            return false;
        };
        desktop.push(terminal);
    } else {
        kprintln!("  desktop     : no console window at boot (Start -> Terminal opens the shell)");
    }
    // First-run setup after the installation (29.11, `oobe`): it covers the
    // desktop like the lock screen until «Начать».
    // Then the programs chosen in the installer are installed in the
    // background; a boot after an interrupted install resumes them.
    if oobe::wanted(boot_flags) {
        desktop.setup_screen(false, true);
    } else {
        // 23.12: several people use this computer - who signs in now.
        if logon::boot() {
            desktop.lock_screen();
        }
        oobe::resume_packages(boot_flags);
        // 21.12: what the installer left to the network (`/etc/components.cfg`).
        netcomp::resume(boot_flags);
    }

    desktop.refresh_panel(&status_now());
    desktop.present();

    kprintln!(
        "  desktop     : {}x{}, ui scale {}, panel {} px",
        desktop.screen_width(),
        desktop.screen_height(),
        desktop.scale(),
        desktop.primary_rect().bottom() - desktop.work_bottom(),
    );
    for entry in desktop.buttons() {
        log_window(&desktop, entry.app, entry.focused);
    }
    log_icons(&desktop);
    // Сколько программ нашлось в `/bin` — единственное, чем список меню видно
    // снаружи: сам он рисуется, а нарисованное доказательством не считается.
    // Два числа, а не одно, и печатаются они **всегда**, даже когда совпадают.
    //
    // Сначала здесь стоял хвост «столько-то не поместилось», дописываемый по
    // условию, — и это была ошибка: строка получалась разной на разных машинах,
    // потому что помещается на них разное. На AArch64 с его разрешением влезают
    // все, на x86-64 — нет, и сценарий, один на обе архитектуры, проверить такое
    // не может. Два числа рядом читаются одинаково везде, а неполнота списка
    // видна их несовпадением.
    // С фазы С3 в меню только то, у чего есть окно, а остальное из `/bin`
    // запускается в терминале. Оба числа в одной строке: «в меню семь строк»
    // без числа программ не говорит, сколько осталось за его пределами.
    kprintln!(
        "  desktop     : start menu lists {} items; /bin holds {} programs, the rest run from the terminal",
        desktop.menu_items(),
        desktop.menu_bin_programs()
    );

    // Размер сетки хранится отдельно от стола: спрашивают его программы — в том
    // числе тогда, когда стол занят перерисовкой. Обновляется он при каждом
    // возврате стола (см. `remember_shell_size`): окно можно растянуть.
    let cells = match desktop.front_terminal().and_then(|app| desktop.find(app)) {
        Some(window) => window.size_in_cells(),
        None => (0, 0),
    };
    SHELL_CELLS.store(
        (u64::from(cells.0) << 32) | u64::from(cells.1),
        core::sync::atomic::Ordering::Relaxed,
    );
    SCREEN_SIZE.store(
        (u64::from(desktop.screen_width()) << 32) | u64::from(desktop.screen_height()),
        core::sync::atomic::Ordering::Relaxed,
    );
    {
        let (w, h) = desktop.desktop_size();
        DESKTOP_SIZE.store((u64::from(w) << 32) | u64::from(h), core::sync::atomic::Ordering::Relaxed);
    }

    // Родное разрешение панели, которое прошивка не дала (фаза 70c), — сразу,
    // до первого окна программы: переезжать столу потом дороже.
    if let Some(native) = crate::display::probe(fb, boot_flags) {
        let status = status_now();
        change_mode(&mut desktop, native, &status);
    }

    *DESKTOP.lock() = Some(alloc::boxed::Box::new(desktop));
    GRAPHICS.store(true, core::sync::atomic::Ordering::Relaxed);
    true
}

/// Кто показывает основной экран: virtio-gpu — его выход 0 (туда стол
/// поставил свой экран при запуске), остальное — один экран, который
/// обновляется прежним [`crate::display::flush`].
fn primary_backend() -> crate::display::outputs::Backend {
    if crate::virtio::gpu::active() {
        crate::display::outputs::Backend::Virtio(0)
    } else {
        crate::display::outputs::Backend::Firmware
    }
}

/// Доступен ли стол **прямо сейчас**.
///
/// Отвечает «нет» и тогда, когда стол вынут из-под замка на время работы (см.
/// [`with_desktop`]), — то есть это вопрос «можно ли сию секунду нарисовать», а
/// не «есть ли на машине графика». На второй отвечает [`graphics`], и путать их
/// нельзя: вывод, отданный в окно в момент перерисовки, просто пропал бы.
#[must_use]
pub fn is_active() -> bool {
    DESKTOP.lock().is_some()
}

/// Поднята ли графика вообще.
///
/// В отличие от [`is_active`], ответ не зависит от того, занят ли стол
/// перерисовкой. Разница появилась в Phase 29 и она существенная: разбор
/// управляющих последовательностей — состояние **терминала**, а не окна, и
/// пропустить `ESC [ 2 J` потому, что в этот момент рисовался кадр, значит
/// получить программу, которая ведёт себя по-разному в зависимости от того,
/// успел ли стол.
#[must_use]
pub fn graphics() -> bool {
    GRAPHICS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Поднята ли графика. Ставится один раз, при запуске стола.
static GRAPHICS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Размер окна оболочки в знаках, упакованный в одно слово.
///
/// Живёт отдельно от стола намеренно: это **свойство**, а не операция, и
/// спрашивать его через захват стола значило бы возвращать нули всякий раз,
/// когда стол занят перерисовкой. Программа, спросившая размер окна и
/// получившая `0x0`, нарисовала бы рамку шириной ноль — и виновата была бы
/// гонка, а не программа.
static SHELL_CELLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Размер экрана в точках, упакованный в одно слово. Нули — графики нет.
///
/// Живёт здесь по той же причине, что и [`SHELL_CELLS`], и спрашивают его те
/// же: программа, открывающая окно, выбирает по нему и свой размер, и
/// множитель геометрии. Спросить его через захват стола значило бы отдать нули
/// тому, кто спросил во время перерисовки, — то есть окно в ноль точек, и
/// виновата была бы гонка, а не программа.
static SCREEN_SIZE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Размер всего стола — прямоугольника, охватывающего все мониторы (16.11).
/// На одном мониторе — то же, что [`screen_size`].
static DESKTOP_SIZE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Размер всего стола в точках (см. [`DESKTOP_SIZE`]).
#[must_use]
pub fn desktop_size() -> (u32, u32) {
    let packed = DESKTOP_SIZE.load(core::sync::atomic::Ordering::Relaxed);
    ((packed >> 32) as u32, packed as u32)
}

/// Размер **основного** монитора в точках. `(0, 0)` — графики на этой
/// машине нет. Весь стол — [`desktop_size`].
#[must_use]
pub fn screen_size() -> (u32, u32) {
    let packed = SCREEN_SIZE.load(core::sync::atomic::Ordering::Relaxed);
    ((packed >> 32) as u32, packed as u32)
}

/// Поработать со столом — **вне** замка.
///
/// Стол вынимается из-под замка на время работы, а не удерживается под ним, и
/// это не стилистика. [`SpinLock`] держится с запрещёнными прерываниями, а
/// сборка кадра — это до полутора миллионов записей в память устройства, то есть
/// сотни миллисекунд в отладочной сборке. Рисование под замком означало бы
/// ровно такую задержку прерываний.
///
/// Чем это вылезло: после Ctrl+W клавиша Ctrl оставалась «нажатой», и следующая
/// набранная команда молча пропадала. Причина — не в клавиатуре: пока стол
/// перерисовывал экран целиком, отпускание Ctrl ждало в контроллере, а байты из
/// UART пришли позже, но по вектору с бо́льшим приоритетом, и обогнали его.
/// Порядок событий ввода оказался не тем, в котором они произошли.
///
/// Пока стол вынут, [`is_active`] отвечает «нет», и вывод уходит только в
/// серийную линию. Это безопасно: стол трогают из одной задачи, а обработчики
/// прерываний к нему не обращаются вовсе.
#[track_caller]
fn with_desktop<R>(action: impl FnOnce(&mut Compositor) -> R) -> Option<R> {
    let mut desktop = DESKTOP.lock().take()?;
    let _held = Held::start(core::panic::Location::caller());
    DESKTOP_HOLDER.store(u64::from(crate::sched::current().as_u32()) + 1, Ordering::Release);
    // Вывод, отложенный, пока стол был у другого, — раньше своего действия:
    // иначе строки программы встали бы на экран не в том порядке, в каком она
    // их напечатала.
    flush_deferred(&mut desktop);
    // И действия, отложенные тем же путём (22.12, [`with_desktop_later`]).
    run_later(&mut desktop);
    // A program the desktop starts (Start, a shortcut, a file opened) has no
    // terminal: its output goes to the kernel log, not into the first tab
    // of the terminal (29.11, `sched::detached`).
    crate::sched::set_detach_children(true);
    let result = action(&mut *desktop);
    crate::sched::set_detach_children(false);
    // Окно оболочки могли растянуть или развернуть — а всё, что двигает окна,
    // проходит здесь.
    remember_shell_size(&mut desktop);
    // И фокус меняет только то, что проходит здесь.
    report_focus(&mut desktop);
    report_shown(&mut desktop);
    // Whose program is in the foreground - the scheduler lifts it (25.11).
    crate::sched::prio::note_focus(match desktop.focused_app() {
        Some(App::Program(task, _)) => task,
        _ => 0,
    });
    // Where the focused window is - the monitor of a keyboard launch (25.11).
    origin::note_focus(desktop.focused_app().and_then(|app| desktop.find(app)).map(|window| {
        let r = window.rect;
        (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2)
    }));
    // Возвращать стол можно только с пустой очередью, и проверка идёт под тем
    // же замком, под которым пишущий кладёт в неё текст (см. [`write`]). Иначе
    // текст, положенный между «очередь пуста» и «стол на месте», ждал бы в
    // очереди до следующего кадра — а следующего могло и не быть.
    loop {
        let mut slot = DESKTOP.lock();
        if !LATER.lock().is_empty() {
            drop(slot);
            run_later(&mut desktop);
            continue;
        }
        let Some((session, text)) = take_deferred() else {
            DESKTOP_HOLDER.store(0, Ordering::Release);
            *slot = Some(desktop);
            return Some(result);
        };
        drop(slot);
        feed_session(&mut desktop, session, &text);
        desktop.present();
    }
}

/// Действие со столом, отложенное до его возврата ([`with_desktop_later`]).
type Later = alloc::boxed::Box<dyn FnOnce(&mut Compositor) + Send>;

/// Действия человека, пришедшие, пока стол был у другой задачи (22.12).
///
/// [`with_desktop`] при занятом столе отвечает `None`, и действие, чей
/// ответ никто не проверял, пропадало молча: Ctrl+Shift+W в сценарии
/// `terminal` не закрывал вторую вкладку, пока её оболочка печатала
/// приглашение (та тоже задача `shell` и тоже берёт стол). Теперь такое
/// действие ждёт здесь, и исполняет его тот, кто стол вернёт, — как вывод
/// в [`DEFERRED`].
static LATER: SpinLock<alloc::vec::Vec<Later>> = SpinLock::new(alloc::vec::Vec::new());

/// Больше отложенных действий не копить: стола нет так долго, что дело не в
/// гонке.
const LATER_MAX: usize = 256;

/// Задача, у которой сейчас стол: номер + 1 (0 — ни у кого). Ставит и
/// снимает [`with_desktop`] (снимает под замком стола, до возврата).
static DESKTOP_HOLDER: AtomicU64 = AtomicU64::new(0);

/// Стол сейчас у этой же задачи: ждать его нельзя — не дождётся.
fn desktop_held_by_me() -> bool {
    DESKTOP_HOLDER.load(Ordering::Acquire) == u64::from(crate::sched::current().as_u32()) + 1
}

/// Исполнить отложенные действия.
fn run_later(desktop: &mut Compositor) {
    loop {
        let batch = core::mem::take(&mut *LATER.lock());
        if batch.is_empty() {
            return;
        }
        for action in batch {
            action(desktop);
        }
    }
}

/// [`with_desktop`] для действия человека, которое нельзя потерять (22.12):
/// стол свободен — сразу, занят — в очередь [`LATER`], исполнит вернувший
/// стол (или следующий взявший). Не ждёт, поэтому годится и задаче, которая
/// сама держит стол. Проверка «стол вынут» и постановка в очередь — под
/// замком стола, как в [`write`]: вернувший стол смотрит очередь под ним же.
fn with_desktop_later(action: impl FnOnce(&mut Compositor) + Send + 'static) {
    let mut action = Some(action);
    loop {
        if with_desktop(|desktop| (action.take().expect("действие"))(desktop)).is_some() {
            return;
        }
        if !graphics() {
            return;
        }
        let slot = DESKTOP.lock();
        if slot.is_some() {
            // Стол вернули, пока мы шли сюда: ещё раз самим.
            continue;
        }
        let mut later = LATER.lock();
        let waiting = later.len();
        if waiting < LATER_MAX && later.try_reserve(1).is_ok() {
            later.push(alloc::boxed::Box::new(action.take().expect("действие")));
            return;
        }
        // Печатать — без замков: вывод сам берёт стол.
        drop(later);
        drop(slot);
        kprintln!("  desktop     : {waiting} deferred action(s) waiting, one dropped");
        return;
    }
}

/// Самое долгое удержание стола (нс) и кем — задача по имени (фаза 74,
/// 30.10: «стол замирает, пока открывается программа Linux» — чтобы искать
/// числом, а не на глаз). Видно в команде `ui`.
static HELD_WORST_NS: AtomicU64 = AtomicU64::new(0);
static HELD_WORST_BY: SpinLock<&'static str> = SpinLock::new("");
/// Дольше всего ввод ждал свободного стола (нс).
static INPUT_WAIT_WORST_NS: AtomicU64 = AtomicU64::new(0);

/// Засекает удержание стола от взятия до возврата.
struct Held(u64, &'static core::panic::Location<'static>);

impl Held {
    fn start(at: &'static core::panic::Location<'static>) -> Self {
        Self(crate::time::uptime_ns(), at)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let now = crate::time::uptime_ns();
        let spent = now.saturating_sub(self.0);
        if HELD_WORST_NS.fetch_max(spent, Ordering::Relaxed) < spent {
            *HELD_WORST_BY.lock() = crate::sched::current_name();
        }
        framegap::desktop_returned(self.0, now, self.1);
    }
}

/// Учесть, сколько событие ввода ждало стол.
fn note_input_wait(ns: u64) {
    INPUT_WAIT_WORST_NS.fetch_max(ns, Ordering::Relaxed);
}

/// Событие ввода вынуто из очереди и ждёт свободного стола (см.
/// [`crate::sched`]: пока так, стол и Wayland идут вне очереди программ).
static INPUT_WAITING: AtomicBool = AtomicBool::new(false);

/// Ждёт ли ввод стол прямо сейчас.
#[must_use]
pub fn input_waiting() -> bool {
    INPUT_WAITING.load(Ordering::Relaxed)
}

/// Снимает [`INPUT_WAITING`], когда событие дошло (или сдалось).
struct InputWaiting;

impl Drop for InputWaiting {
    fn drop(&mut self) {
        INPUT_WAITING.store(false, Ordering::Relaxed);
    }
}

/// Вывод в окно оболочки, пришедший, пока стол был вынут другой задачей.
///
/// # Дефект, ради которого очередь заведена (фаза С9)
///
/// [`write`] раньше в этом случае только разбирал текст — управляющие
/// последовательности применялись к состоянию терминала, а печатаемое
/// **пропадало**. Пока программы перерисовывали экран целиком на каждое
/// нажатие, потерю закрывал следующий кадр, и её никто не видел. `mc` фазы С9
/// шлёт только изменившиеся строки — и на x86_64 в отладочной сборке, где кадр
/// стола рисуется дольше, от панелей на экране оставалось три строки из
/// тридцати, при зелёном стенде.
///
/// Ждать стол в [`write`] нельзя: печатающий держит замок вывода оболочки и
/// просьбу не вытеснять его, и на одном процессоре задача, которая стол
/// вернёт, так и не получила бы времени. Поэтому текст кладётся сюда, а вливает
/// его тот, кто стол возвращает.
static DEFERRED: [SpinLock<String>; crate::sched::MAX_SESSIONS] =
    [const { SpinLock::new(String::new()) }; crate::sched::MAX_SESSIONS];

/// Отложенный вывод какой-нибудь вкладки — забрать целиком.
fn take_deferred() -> Option<(usize, String)> {
    for (session, queue) in DEFERRED.iter().enumerate() {
        let text = core::mem::take(&mut *queue.lock());
        if !text.is_empty() {
            return Some((session, text));
        }
    }
    None
}

/// Вывод вкладки `session` — в её сетку (видимую или нет).
fn feed_session(desktop: &mut Compositor, session: usize, text: &str) {
    match desktop.terminal_of(session) {
        Some(window) => window.with_session(session, |window| term::feed(session, Some(window), text)),
        None => term::feed(session, None, text),
    }
}

/// Вкладка терминала на экране — ввод с клавиатуры уходит её оболочке.
static ACTIVE_SESSION: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Что попросили сделать со вкладками терминала. Исполняет оболочка первой
/// вкладки вне стола: новая вкладка — это новая задача, а заводить её под
/// замком стола нельзя.
#[derive(Clone, Copy, Debug)]
pub enum TabRequest {
    New,
    /// Новая вкладка в папке этой (23.12, «Дублировать»).
    Duplicate(usize),
    Close(usize),
}

static TAB_REQUESTS: SpinLock<alloc::vec::Vec<TabRequest>> = SpinLock::new(alloc::vec::Vec::new());

fn request_tab(request: TabRequest) {
    TAB_REQUESTS.lock().push(request);
    crate::sched::wake_input();
}

/// Цвет вкладок терминала (23.12): номер в `context::TAB_COLORS` плюс один,
/// ноль — без цвета. По номеру оболочки, а не окна: вкладка, унесённая в
/// другое окно, остаётся своего цвета. Живёт, пока живёт вкладка.
static TAB_COLOR: [core::sync::atomic::AtomicU8; crate::sched::MAX_SESSIONS] =
    [const { core::sync::atomic::AtomicU8::new(0) }; crate::sched::MAX_SESSIONS];

/// Цвет вкладки `session` и светлый ли он (подпись на нём тёмная); `None` —
/// обычная.
#[must_use]
pub fn tab_color(session: usize) -> Option<(mini_ui::Color, bool)> {
    let at = TAB_COLOR.get(session)?.load(Ordering::Relaxed).checked_sub(1)?;
    context::TAB_COLORS.get(usize::from(at)).map(|(name, color)| (*color, *name == "Жёлтый"))
}

/// Вкладка завелась заново: цвет прежней с этим номером ушёл с ней.
pub fn forget_tab_color(session: usize) {
    if let Some(slot) = TAB_COLOR.get(session) {
        slot.store(0, Ordering::Relaxed);
    }
}

/// Вкладка, закрыть которую спрашивает окно «Закрытие вкладки» (21.12).
static TAB_CLOSE_ASKED: SpinLock<Option<usize>> = SpinLock::new(None);

/// Крестик вкладки, Ctrl+Shift+W, «Закрыть вкладку» (21.12, как в Windows
/// Terminal): во вкладке идёт программа — сначала вопрос «Закрыть вкладку?
/// Будет завершена работающая программа …»; нет — закрыть сразу. Закрывает
/// [`crate::shell::session::close`]: SIGHUP программам вкладки, через 1,5 с
/// SIGKILL оставшимся, вкладка уходит сразу.
fn ask_close_tab(desktop: &mut Compositor, session: usize) {
    let running = crate::tty::foreground_of(session);
    let linux = crate::user::tab_linux_processes(session);
    if running.is_none() && linux.is_empty() {
        request_tab(TabRequest::Close(session));
        return;
    }
    let name = running
        .and_then(|task| crate::user::path_of_task(task.as_u32()))
        .map(|path| String::from(path.rsplit('/').next().unwrap_or(&path)))
        .unwrap_or_else(|| String::from("программа"));
    *TAB_CLOSE_ASKED.lock() = Some(session);
    let _ = desktop.close(App::TabCloseAsk);
    let rect = layout(desktop, App::TabCloseAsk);
    let question = alloc::format!("Будет завершена работающая программа «{name}»{}.", if linux.len() > 1 { alloc::format!(" и ещё процессов: {}", linux.len() - 1) } else { String::new() });
    if let Some(window) = Window::dialog(App::TabCloseAsk, rect, desktop.scale(), Dialog::CloseTab { question }) {
        desktop.push(window);
        kprintln!("  desktop     : opened '{}' for tab {} ({name}, {} process(es))", App::TabCloseAsk.title(), session + 1, linux.len());
        log_focus(desktop);
    } else {
        request_tab(TabRequest::Close(session));
    }
}

/// В какое окно терминала встанет новая вкладка (20.11: окон бывает
/// несколько - «+» нажимают в одном из них). `None` - в ближайшее.
static NEW_TAB_IN: SpinLock<Option<App>> = SpinLock::new(None);

/// Номер следующего окна, в которое уносят вкладку ([`App::TermWin`]).
static NEXT_TERM_WIN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);

/// Новая вкладка в окне `app`.
fn request_new_tab(app: Option<App>) {
    *NEW_TAB_IN.lock() = app;
    request_tab(TabRequest::New);
}

/// Забрать просьбы о вкладках (их исполняет оболочка).
pub fn take_tab_requests() -> alloc::vec::Vec<TabRequest> {
    core::mem::take(&mut *TAB_REQUESTS.lock())
}

/// Сессия видимой вкладки терминала.
#[must_use]
pub fn active_session() -> usize {
    ACTIVE_SESSION.load(Ordering::Relaxed)
}

/// Сколько отложенного вывода держится, прежде чем лишнее отбрасывается.
///
/// Мегабайт — десятки полных экранов. Больше может набраться, только если стол
/// не возвращается вовсе, и тогда держать память бесполезно.
const DEFERRED_MAX: usize = 1024 * 1024;

/// Сколько байт вывода пришлось отбросить — с начала работы.
static DROPPED_OUTPUT: AtomicU64 = AtomicU64::new(0);

/// Запомнить размер окна оболочки в знаках — и назвать его, если он изменился.
///
/// # Дефект, ради которого это здесь (фаза С9)
///
/// Размер запоминался один раз, при запуске стола: «окна не меняют размера».
/// С тех пор окна научились и растягиваться за угол, и разворачиваться, а
/// [`shell_size`] продолжал отдавать размер от загрузки — `mc`, открытый в
/// развёрнутом терминале, рисовал панели в его левой трети.
fn remember_shell_size(desktop: &mut Compositor) {
    let cells = desktop.front_terminal().and_then(|app| desktop.find(app)).map_or((0, 0), |window| window.size_in_cells());
    let packed = (u64::from(cells.0) << 32) | u64::from(cells.1);
    let before = SHELL_CELLS.swap(packed, Ordering::Relaxed);
    if before != packed && before != 0 && packed != 0 {
        kprintln!("  term        : window is now {}x{} cells", cells.0, cells.1);
        // The programs in the terminals' foreground hear of it (SIGWINCH,
        // 29.11) and ask the size again.
        #[cfg(target_arch = "x86_64")]
        for session in 0..crate::sched::MAX_SESSIONS {
            if let Some(task) = crate::tty::foreground_of(session) {
                crate::linux::signal::window_resized(task);
            }
        }
    }
}

/// Сказать окнам программ, что активное окно сменилось (фаза 62c,
/// `user_abi::WIN_FOCUS`): прежнему — `code` 0, новому — 1. Окна ядра событий
/// не читают и не получают.
fn report_focus(desktop: &mut Compositor) {
    let Some((was, now)) = desktop.take_focus_change() else {
        return;
    };
    for (app, code) in [(was, 0), (now, 1)] {
        let Some(window) = app.and_then(|app| desktop.find(app)) else {
            continue;
        };
        if window.is_program() {
            window.push_event(WinEvent { kind: WIN_FOCUS, code, x: 0, y: 0 });
            // A menu-like window (Win+X, 29.11) closes when the focus leaves.
            if code == 0 && window.transient {
                window.transient = false;
                window.push_event(WinEvent { kind: WIN_CLOSE, code: 0, x: 0, y: 0 });
                if let Some(app) = app {
                    let name = name_of(desktop, app);
                    kprintln!("  desktop     : '{name}' closed: focus went away");
                }
            }
        }
    }
}

/// Сказать программам, что их окно свернули или вернули (23.12,
/// `user_abi::WIN_SHOWN`): свёрнутому рисовать не для кого.
fn report_shown(desktop: &mut Compositor) {
    for window in desktop.windows_mut() {
        if window.minimized != window.told_minimized && window.is_program() {
            window.told_minimized = window.minimized;
            let code = u32::from(!window.minimized);
            window.push_event(WinEvent { kind: user_abi::WIN_SHOWN, code, x: 0, y: 0 });
        }
    }
}

/// A button went down at `x, y` (29.11): menu-like windows
/// (`WIN_STYLE_TRANSIENT`, Win+X) not under the point are asked to close,
/// as a menu closes on a click outside it - on the desktop or the taskbar
/// too, where the focus does not move.
fn close_transients(desktop: &mut Compositor, x: i32, y: i32) {
    for app in desktop.program_apps() {
        let Some(window) = desktop.find(app) else {
            continue;
        };
        if window.transient && !window.rect.contains(x, y) {
            window.transient = false;
            window.push_event(WinEvent { kind: WIN_CLOSE, code: 0, x: 0, y: 0 });
            let name = name_of(desktop, app);
            kprintln!("  desktop     : '{name}' closed: click outside");
        }
    }
}

/// Win+R / Win+X (29.11): with no focused window the launch comes from the
/// monitor under the pointer (`origin`), not the primary.
fn note_keyboard_origin(desktop: &Compositor) {
    if desktop.focused_app().is_none() {
        let (x, y) = desktop.pointer_position();
        origin::note_click(x, y);
    }
}

/// Влить отложенный вывод в окно оболочки.
fn flush_deferred(desktop: &mut Compositor) {
    while let Some((session, text)) = take_deferred() {
        feed_session(desktop, session, &text);
        desktop.present();
    }
}

/// Где на экране стоит окно программы.
///
/// Новые окна открываются на основном мониторе: раскладка считается в его
/// координатах и сдвигается на его место на столе.
fn layout(desktop: &Compositor, app: App) -> Rect {
    if theme::is_mobile() {
        return desktop.mobile_rect();
    }
    // От угла рабочей области: панель может стоять сверху или слева (20.11).
    // The monitor the launch came from (25.11, `origin`): the click, the
    // focused window, else the primary.
    let p = desktop.work_at(origin::current());
    let rect = layout_local(desktop, app, p).translate(p.x, p.y);
    // Окна-программы встают каскадом; диалоги — строго по центру.
    match app {
        App::Terminal | App::Settings => desktop.cascade(rect),
        _ => rect,
    }
}

/// [`layout`] в координатах основного монитора.
fn layout_local(desktop: &Compositor, app: App, area: Rect) -> Rect {
    // Раскладка считается от размера экрана, а не задана числами: прошивка
    // вправе дать и 800×600, и 1920×1080, и окно, не помещающееся на экран,
    // выглядело бы как испорченная графика.
    let width = area.w;
    let work = area.h.max(1);

    // На телефоне окно занимает экран целиком — от строки состояния до
    // полоски жеста у низа (04.11, как у iPhone): дока под программой нет,
    // домой уводит жест (см. [`gesture`]).
    //
    // Не «так красивее»: окно в половину экрана на телефоне нельзя ни читать,
    // ни двигать. Двигать нечем — пальцем за полосу заголовка шириной в палец
    // же; читать нечего — в четверти экрана помещается три строки. Все
    // мобильные системы пришли к одному и тому же, и пришли не от вкуса.
    if theme::is_mobile() {
        return desktop.mobile_rect();
    }

    // Терминал и «Параметры» (20.11): размер в точках макета, умноженный на
    // множитель, но не больше доли рабочей области ([`theme::window_share`]) —
    // как окна программ ([`open_window`] берёт размер у программы, а та — у
    // `app::window_size`). Прежние 5/8 × 3/4 и 7/8 × 9/10 экрана на
    // 2560×1440 давали окна почти во весь экран. Окно — по центру.
    let centered = |w: u32, h: u32| {
        Rect::new(((width.saturating_sub(w)) / 2) as i32, ((work.saturating_sub(h)) / 2) as i32, w, h)
    };
    let screen_w = desktop.screen_width();
    match app {
        App::Terminal | App::TermWin(_) => {
            let (w, h) = theme::default_window((900, 560), desktop.scale(), (width, work), screen_w);
            centered(w.max(320.min(width)), h.max(200.min(work)))
        }
        // «Параметры» — окно из двух колонок: разделы слева, страница справа.
        // Высота — не меньше, чем нужно боковой колонке: прокрутки у неё нет,
        // и все тринадцать разделов обязаны поместиться (520 точек макета).
        App::Settings => {
            let scale = desktop.scale();
            let (w, h) = theme::default_window((1100, 760), scale, (width, work), screen_w);
            let w = w.max(560.min(width));
            let h = h.max((520u32 * scale).min(work * 9 / 10)).max(360.min(work));
            centered(w, h)
        }
        // Размер диалога — от его содержимого, а не доля экрана: текст и
        // кнопки те же на любом мониторе, и на 1920 окно в половину ширины
        // было бы пустым полем с кнопками в дальнем углу.
        App::About => {
            let scale = desktop.scale();
            let w = (540u32 * scale).min(width);
            let h = (440u32 * scale).min(work);
            Rect::new(
                ((width - w) / 2) as i32,
                ((work.saturating_sub(h)) / 2) as i32,
                w,
                h,
            )
        }
        // Подтверждение встаёт по центру и заметно меньше остальных: это вопрос
        // с двумя кнопками, и окно размером с терминал выглядело бы как ещё одна
        // программа, а не как «система ждёт от вас ответа».
        // «Программа не отвечает» и «Удаление файла» — по макету 18.
        App::Hung | App::DeleteAsk | App::TabCloseAsk | App::SharePick => {
            let scale = desktop.scale();
            let w = (480u32 * scale).min(width);
            let h = (230u32 * scale).min(work);
            Rect::new(((width.saturating_sub(w)) / 2) as i32, ((work.saturating_sub(h)) / 2) as i32, w, h)
        }
        // «Как открыть этот файл?» — по макету 18: 480 на 500.
        App::OpenWith => {
            let scale = desktop.scale();
            let w = (480u32 * scale).min(width);
            let h = (500u32 * scale).min(work);
            Rect::new(
                ((width.saturating_sub(w)) / 2) as i32,
                ((work.saturating_sub(h)) / 2) as i32,
                w,
                h,
            )
        }
        App::Shutdown | App::Restart => {
            let scale = desktop.scale();
            let w = (500u32 * scale).min(width);
            let h = (260u32 * scale).min(work);
            Rect::new(
                ((width.saturating_sub(w)) / 2) as i32,
                ((work.saturating_sub(h)) / 2) as i32,
                w,
                h,
            )
        }
        // Окно программы сюда не приходит: его прямоугольник считается от
        // поверхности, которую заказала сама программа ([`open_window`]), а не
        // от размера экрана. Ветка стоит ради полноты разбора, и ответ у неё
        // осмысленный, а не нулевой, — на случай, если однажды придёт.
        App::Program(..) => {
            let w = (width / 2).max(320);
            let h = (work / 2).max(200);
            Rect::new(
                ((width.saturating_sub(w)) / 2) as i32,
                ((work.saturating_sub(h)) / 2) as i32,
                w,
                h,
            )
        }
    }
}

/// Создать окно программы.
fn build(desktop: &Compositor, app: App) -> Option<Window> {
    let rect = layout(desktop, app);
    let scale = desktop.scale();
    match app {
        App::Settings => Window::settings(
            rect,
            scale,
            (desktop.screen_width(), desktop.screen_height()),
        ),
        App::About => Window::dialog(App::About, rect, scale, Dialog::About(about_facts(desktop))),
        App::Shutdown | App::Restart => {
            Window::dialog(app, rect, scale, Dialog::Power { restart: app == App::Restart })
        }
        // Окну выбора программы нужен файл — его строит [`choose_program`].
        // «Демонстрация экрана» строит [`sharepick`] по просьбе портала.
        App::OpenWith | App::Hung | App::DeleteAsk | App::TabCloseAsk | App::SharePick => None,
        // Окно программы строится не здесь, и построить его столу нечем: ему
        // нужны кадры, которые выдаёт [`crate::user`]. Сюда приходят с меню и с
        // панели задач, а там окно программы к этому времени уже существует —
        // кнопка на панели без окна не рисуется.
        App::Program(..) => None,
        // Унесённое окно терминала заново не строится: его вкладка живёт
        // только в нём, и пустое такое окно повторило бы первую вкладку.
        App::TermWin(_) => None,
        other => {
            // Терминал открывается заново — с одной вкладкой; оболочки
            // прежних вкладок закрываются (их сеток больше нет). Вкладки,
            // унесённые в свои окна (20.11), живут дальше.
            if other == App::Terminal {
                ACTIVE_SESSION.store(0, Ordering::Relaxed);
                let held = desktop.terminal_sessions();
                for session in 1..crate::sched::MAX_SESSIONS {
                    if crate::shell::session::alive(session) && !held.contains(&session) {
                        request_tab(TabRequest::Close(session));
                    }
                }
            }
            Window::text(other, rect, scale)
        }
    }
}

/// Память на момент последнего обновления панели, в МиБ.
///
/// Копия, а не вопрос к пулу кадров: окно строится под замком стола, а пул
/// кадров живёт за своим замком, и под ним бывает вывод, который доходит до
/// терминала на столе. Спросить пул отсюда — значит взять два замка в порядке,
/// обратном тому, в каком их берёт вывод. [`status_now`] спрашивает его вне
/// замка стола при каждом обновлении панели и оставляет числа здесь.
static LAST_FREE_MIB: AtomicU64 = AtomicU64::new(0);
static LAST_TOTAL_MIB: AtomicU64 = AtomicU64::new(0);

/// Сведения для окна «О системе» — на момент его открытия.
fn about_facts(desktop: &Compositor) -> AboutFacts {
    AboutFacts {
        version: crate::version_text(),
        arch: arch::ARCH_NAME,
        screen: (desktop.screen_width(), desktop.screen_height()),
        free_mib: LAST_FREE_MIB.load(Ordering::Relaxed),
        total_mib: LAST_TOTAL_MIB.load(Ordering::Relaxed),
        uptime_ms: crate::time::uptime_ms(),
    }
}


/// Что показывает панель справа.
///
/// Считается **до** захвата замка стола: счётчики памяти живут за своим замком,
/// и брать два замка во вложенном порядке — это способ однажды получить
/// взаимную блокировку.
/// Сколько памяти свободно и сколько её всего, в мегабайтах.
///
/// Из атомиков, а не из [`mm::frame::stats`], и это важно: спрашивают их при
/// сборке кадра, то есть под замком стола, а `stats` берёт свой. Числа кладёт
/// сюда [`status_now`], который вызывается снаружи всех замков стола.
#[must_use]
pub fn memory_mib() -> (u64, u64) {
    (
        LAST_FREE_MIB.load(Ordering::Relaxed),
        LAST_TOTAL_MIB.load(Ordering::Relaxed),
    )
}

/// Часы, а если их нет — время работы.
///
/// Машина без часов реального времени (телефон — ровно такая: прошивка времени
/// не отдаёт) знает только, сколько она работает. Показать это честнее, чем
/// оставить пустое место или нарисовать выдуманное время.
#[must_use]
pub fn clock_or_uptime() -> String {
    crate::time::clock_text().unwrap_or_else(|| statusbar::uptime_text(crate::time::uptime_ms()))
}

fn status_now() -> Status {
    let frames = mm::frame::stats();
    let free_mib = (frames.free_bytes() / (1024 * 1024)) as u64;
    let total_mib = (frames.total_bytes() / (1024 * 1024)) as u64;
    LAST_FREE_MIB.store(free_mib, Ordering::Relaxed);
    LAST_TOTAL_MIB.store(total_mib, Ordering::Relaxed);
    let uptime_ms = crate::time::uptime_ms();
    Status {
        clock: crate::time::clock_text(),
        uptime_ms,
        net: net_state(),
        wifi: wifi_tray(),
        home: home::Facts {
            // С шагом в 4 МиБ: карточка входит в картинку под окнами, и память,
            // гуляющая на мебибайт при каждой команде, пересобирала бы её на
            // каждом наборе в терминале.
            used_mib: total_mib.saturating_sub(free_mib) / 4 * 4,
            total_mib,
            // Планировщик и разметка слотов — под своими замками, и спросить их
            // можно только здесь, до замка стола.
            tasks: crate::sched::alive(),
            slot: crate::slot::booted().map(|slot| match slot {
                slots::Slot::A => 'A',
                slots::Slot::B => 'B',
            }),
            // До минуты: карточка входит в картинку под окнами, и секунды
            // пересобирали бы её каждую секунду.
            uptime_s: uptime_ms / 60_000 * 60,
        },
    }
}

/// Сеть для значка в трее — по двум флагам без замка.
///
/// Первая версия спрашивала `net::status()` и брала замок сети на каждое
/// событие ввода. С сетевой картой машина вставала намертво посреди набора
/// адреса в «Параметрах»: замок сети держит и сетевая задача, и встреча двух
/// задач на нём с выключенными прерываниями — это остановка всего.
fn net_state() -> NetState {
    if !crate::net::is_present() {
        NetState::Absent
    } else if crate::net::has_address() {
        NetState::Up
    } else {
        NetState::NoAddress
    }
}

/// The Wi-Fi icon of the tray (03.12): there is an adapter, and Wi-Fi
/// carries the network or nothing does. A wired card with an address keeps
/// the wired icon, as in Windows. Atomics and a short look at the Wi-Fi
/// snapshot — no network lock (see [`net_state`]).
fn wifi_tray() -> crate::wifi::Tray {
    if theme::is_mobile() {
        return crate::wifi::Tray::Absent;
    }
    let look = crate::wifi::tray();
    if look != crate::wifi::Tray::Absent && crate::net::has_address() && !crate::net::on_wifi() {
        return crate::wifi::Tray::Absent;
    }
    look
}

/// Клавиша с логотипом нажата, и с тех пор не нажимали ничего другого.
///
/// Меню открывает её **отпускание**, как в Windows: нажатие само по себе
/// ничего не значит, потому что за ним может идти Пробел (раскладка) — и
/// открывать меню, чтобы тут же закрыть, значило бы мигать им на каждое
/// Win+Пробел.
static META_ARMED: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------------------
// Вывод программ
// ---------------------------------------------------------------------------

/// Напечатать в окно оболочки и собрать кадр.
///
/// Текст проходит через разбор управляющих последовательностей: с Phase 29
/// программа вправе не только печатать, но и управлять терминалом — двигать
/// курсор, очищать экран, менять цвет. Всё, что не последовательность,
/// попадает в сетку символов как раньше.
pub fn write(text: &str) {
    let session = crate::sched::session();
    let shown = with_desktop(|desktop| {
        feed_session(desktop, session, text);
        desktop.present();
    });
    if shown.is_some() {
        return;
    }

    // Стол у другой задачи: текст ждёт в очереди, и вольёт его тот, кто стол
    // вернёт (см. [`DEFERRED`]). Проверка «стол всё ещё вынут» и запись в
    // очередь — под одним замком стола: если стол успели вернуть, пока мы шли
    // сюда, очередь уже никто не опустошит, и надо рисовать самим.
    let slot = DESKTOP.lock();
    if slot.is_some() {
        drop(slot);
        write(text);
        return;
    }
    let mut queue = DEFERRED[session].lock();
    if queue.len() + text.len() <= DEFERRED_MAX && queue.try_reserve(text.len()).is_ok() {
        queue.push_str(text);
        return;
    }
    drop(queue);
    drop(slot);
    // Разбор всё равно идёт: терминал обязан помнить, что ему сказали, иначе
    // последовательность, разрезанная потерей, испортила бы и следующий вывод.
    term::feed(session, None, text);
    let before = DROPPED_OUTPUT.fetch_add(text.len() as u64, Ordering::Relaxed);
    if before == 0 {
        // Прямо в серийную линию: `kprintln!` при поднятой графике попробовал бы
        // ещё и нарисовать — а стол сейчас у другого.
        crate::serial::_print(format_args!(
            "  term        : dropped output while the desktop was away (queue full)\n"
        ));
    }
}

/// Очистить окно оболочки.
pub fn clear_shell() {
    let session = crate::sched::session();
    with_session_window(session, |window| window.with_session(session, Window::clear));
}

/// Показывать ли курсор в окне оболочки.
pub fn set_cursor(visible: bool) {
    let session = crate::sched::session();
    with_session_window(session, |window| window.with_session(session, |window| window.set_cursor(visible)));
}

/// Сделать что-нибудь с окном терминала, в котором вкладка `session`.
fn with_session_window(session: usize, action: impl FnOnce(&mut Window)) {
    with_desktop(|desktop| {
        if let Some(window) = desktop.terminal_of(session) {
            action(window);
        }
        desktop.present();
    });
}

/// Открыть в окне терминала вкладку сессии `session` и показать её: в том
/// окне, где нажали «+» (Ctrl+Shift+T), иначе в ближайшем.
pub fn add_tab(session: usize) -> bool {
    let wanted = NEW_TAB_IN.lock().take();
    // Стол бывает занят оболочкой другой вкладки (печатает приглашение):
    // подождать его (22.12) - иначе Ctrl+Shift+T пропадал молча.
    with_desktop_waiting(|desktop| {
        let target = wanted.filter(|app| desktop.index_of(*app).is_some()).or_else(|| desktop.front_terminal());
        let Some(window) = target.and_then(|app| desktop.find(app)) else {
            return false;
        };
        let added = window.add_tab(session);
        if added {
            ACTIVE_SESSION.store(session, Ordering::Relaxed);
            kprintln!("  terminal    : tab {} opened", session + 1);
            // Вкладку завели под консольную программу пакета (14.12).
            if let Some(line) = TERMINAL_RUN.lock().take() {
                queue_typing(&line);
            }
            desktop.refresh_panel(&status_now());
            desktop.present();
        }
        added
    })
    .unwrap_or(false)
}

/// Убрать вкладку сессии `session` (её оболочка закончилась). Окно, в
/// котором она была последней, уходит вместе с ней (20.11: так кончается
/// унесённое окно, когда в нём набрали `exit`). Стол занят — вкладка
/// уходит, как только его вернут (22.12, [`with_desktop_later`]): прежде
/// закрытие пропадало молча.
pub fn remove_tab(session: usize) {
    with_desktop_later(move |desktop| {
        let app = desktop.terminal_app_of(session);
        if let Some(window) = desktop.terminal_of(session) {
            if window.remove_tab(session) {
                let focused = desktop.front_terminal() == app;
                if focused {
                    if let Some(window) = app.and_then(|app| desktop.find(app)) {
                        ACTIVE_SESSION.store(window.active_session(), Ordering::Relaxed);
                    }
                }
                kprintln!("  terminal    : tab {} closed", session + 1);
            } else if window.tab_sessions().len() <= 1 {
                if let Some(app) = app {
                    desktop.close(app);
                    kprintln!("  terminal    : tab {} closed with its window", session + 1);
                    log_focus(desktop);
                }
            }
        }
        desktop.refresh_panel(&status_now());
        desktop.present();
    });
}

/// Показать вкладку сессии `session` в её окне.
fn switch_tab(desktop: &mut Compositor, session: usize) {
    if let Some(window) = desktop.terminal_of(session) {
        if window.switch_tab(session) {
            ACTIVE_SESSION.store(session, Ordering::Relaxed);
            kprintln!("  terminal    : tab {} active", session + 1);
        }
    }
    desktop.refresh_panel(&status_now());
    desktop.present();
}

/// Соседняя вкладка активного окна терминала (`forward` - правее, по кругу).
fn cycle_tab(desktop: &mut Compositor, forward: bool) {
    let next = desktop.front_terminal().and_then(|app| desktop.find(app)).and_then(|window| {
        let order = window.tab_sessions();
        let at = order.iter().position(|item| *item == window.active_session())?;
        let count = order.len();
        (count > 1).then(|| order[if forward { (at + 1) % count } else { (at + count - 1) % count }])
    });
    if let Some(next) = next {
        switch_tab(desktop, next);
    }
}

/// Вкладку тянут мышью (20.11): из какого окна, какую и откуда начали.
#[derive(Clone, Copy)]
struct TabDrag {
    app: App,
    session: usize,
    y0: i32,
}

static TAB_DRAG: SpinLock<Option<TabDrag>> = SpinLock::new(None);

/// Насколько (точек до масштаба) вкладку надо увести от полосы по
/// вертикали, чтобы она оторвалась в своё окно - как в Windows Terminal.
const TEAR_OFF: i32 = 40;

/// Окно терминала несут за вкладку (а не за заголовок): отпущенное над
/// полосой другого окна, оно отдаёт туда свою вкладку.
static CARRY_TAB: AtomicBool = AtomicBool::new(false);

/// Вкладка, над которой открыто меню вкладки: окно и сессия.
static TAB_MENU: SpinLock<Option<(App, usize)>> = SpinLock::new(None);

/// Нажали на вкладку: показать её и начать слежку за перетаскиванием. У
/// окна с одной вкладкой вкладку тянут вместе с окном - так её бросают на
/// полосу другого окна (см. [`drop_on_strip`]).
fn press_tab(desktop: &mut Compositor, app: Option<App>, session: usize, y: i32) {
    switch_tab(desktop, session);
    let Some(app) = app else {
        return;
    };
    let single = desktop.find(app).is_some_and(|window| window.tab_sessions().len() < 2);
    if single || theme::is_mobile() {
        if !theme::is_mobile() {
            desktop.set_drag(Some(app));
            CARRY_TAB.store(true, Ordering::Relaxed);
        }
        return;
    }
    *TAB_DRAG.lock() = Some(TabDrag { app, session, y0: y });
}

/// Указатель с зажатой кнопкой, пока тянут вкладку: вдоль полосы - она
/// меняется местами с соседними, далеко вверх или вниз - отрывается в
/// новое окно, которое дальше едет за указателем.
fn drag_tab(desktop: &mut Compositor, x: i32, y: i32) {
    let Some(drag) = *TAB_DRAG.lock() else {
        return;
    };
    let scale = desktop.scale();
    let Some(window) = desktop.find(drag.app) else {
        *TAB_DRAG.lock() = None;
        return;
    };
    let top = window.rect.y;
    let bottom = top + Window::title_height(scale) as i32;
    let away = if y < top { top - y } else if y >= bottom { y - bottom + 1 } else { 0 };
    if away > TEAR_OFF * scale && (y - drag.y0).abs() > TEAR_OFF * scale {
        *TAB_DRAG.lock() = None;
        tear_off(desktop, drag.app, drag.session, x, y, true);
        return;
    }
    if let Some(slot) = window.tab_slot_at(x) {
        if window.move_tab(drag.session, slot) {
            desktop.present();
        }
    }
}

/// Отпустили кнопку: слежка за вкладкой кончилась.
fn end_tab_drag() {
    *TAB_DRAG.lock() = None;
}

/// Унести вкладку `session` окна `from` в новое окно терминала (20.11).
/// Новое окно встаёт так, чтобы точка `(x, y)` пришлась на его вкладку;
/// `carry` - оно дальше едет за указателем (вкладку тянут мышью). Оболочка
/// сессии не замечает переезда: её вывод находит окно по номеру вкладки.
fn tear_off(desktop: &mut Compositor, from: App, session: usize, x: i32, y: i32, carry: bool) -> Option<App> {
    let scale = desktop.scale();
    let ctx = mini_ui::paint::Ctx::scaled(scale);
    let source = desktop.find(from)?;
    if source.tab_sessions().len() < 2 {
        return None;
    }
    let size = layout(desktop, App::TermWin(0));
    let source = desktop.find(from)?;
    // Размер - как у окна, из которого унесли, если оно не развёрнуто.
    let (w, h) = if source.is_maximized() { (size.w, size.h) } else { (source.rect.w, source.rect.h) };
    let tab = source.take_tab(session)?;
    let title_h = Window::title_height(scale) as i32;
    let union = desktop.union_rect();
    let rx = (x - ctx.px(60) as i32).clamp(union.x, (union.right() - w as i32).max(union.x));
    let ry = (y - title_h / 2).clamp(union.y, (desktop.work_bottom() - title_h).max(union.y));
    let app = App::TermWin(NEXT_TERM_WIN.fetch_add(1, Ordering::Relaxed));
    let Some(mut window) = Window::text(app, Rect::new(rx, ry, w, h), scale) else {
        if let Some(source) = desktop.find(from) {
            let _ = source.put_tab(tab);
        }
        kprintln!("  terminal    : not enough memory for a new window");
        return None;
    };
    // Одна кнопка на панели с первым окном терминала.
    window.group = String::from(App::Terminal.title());
    if let Err(tab) = window.adopt_only(tab) {
        if let Some(source) = desktop.find(from) {
            let _ = source.put_tab(tab);
        }
        return None;
    }
    window.draw_decorations(true);
    desktop.push(window);
    ACTIVE_SESSION.store(session, Ordering::Relaxed);
    kprintln!("  terminal    : tab {} moved to a new window", session + 1);
    log_window(desktop, app, true);
    log_window(desktop, from, false);
    log_focus(desktop);
    if carry {
        desktop.set_drag(Some(app));
        CARRY_TAB.store(true, Ordering::Relaxed);
    }
    desktop.refresh_panel(&status_now());
    // Где кнопка нового окна на панели: стенд наводит на неё указатель,
    // чтобы открыть миниатюры.
    if let Some(button) = desktop.button_of(app) {
        kprintln!("  desktop     : button of '{}' at {},{} {}x{}", app.title(), button.x, button.y, button.w, button.h);
    }
    desktop.present();
    Some(app)
}

/// Окно терминала с одной вкладкой отпустили над полосой вкладок другого:
/// вкладка переезжает туда, окно уходит (20.11). `true` - переехала.
fn drop_on_strip(desktop: &mut Compositor, dragged: App, x: i32, y: i32) -> bool {
    if !dragged.is_terminal() || theme::is_mobile() {
        return false;
    }
    let Some(target) = desktop.terminal_strip_at(x, y, dragged) else {
        return false;
    };
    let Some(window) = desktop.find(dragged) else {
        return false;
    };
    if window.tab_sessions().len() != 1 {
        return false;
    }
    let session = window.active_session();
    let Some(tab) = window.take_last_tab() else {
        return false;
    };
    let Some(into) = desktop.find(target) else {
        if let Some(window) = desktop.find(dragged) {
            let _ = window.adopt_only(tab);
        }
        return false;
    };
    if let Err(tab) = into.put_tab(tab) {
        if let Some(window) = desktop.find(dragged) {
            let _ = window.adopt_only(tab);
        }
        return false;
    }
    desktop.set_drag(None);
    desktop.close(dragged);
    if let Some(index) = desktop.index_of(target) {
        desktop.raise(index);
    }
    ACTIVE_SESSION.store(session, Ordering::Relaxed);
    kprintln!("  terminal    : tab {} merged into '{}'", session + 1, target.title());
    log_window(desktop, target, true);
    log_focus(desktop);
    desktop.refresh_panel(&status_now());
    desktop.present();
    true
}

/// Меню вкладки по правой кнопке (20.11): «Переименовать», «Закрыть»,
/// «Закрыть другие», «Переместить в новое окно».
fn open_tab_menu(desktop: &mut Compositor, app: App, session: usize, x: i32, y: i32) {
    switch_tab(desktop, session);
    let count = desktop.find(app).map_or(0, |window| window.tab_sessions().len());
    *TAB_MENU.lock() = Some((app, session));
    let color = TAB_COLOR[session.min(crate::sched::MAX_SESSIONS - 1)].load(Ordering::Relaxed);
    context::TAB_COLOR_NOW.store(color.checked_sub(1).unwrap_or(context::TAB_COLOR_NONE), Ordering::Relaxed);
    desktop.open_context(x, y, &context::Action::ON_TAB);
    let mut off = alloc::vec::Vec::new();
    // Первую вкладку (оболочку сеанса) не закрывают: она живёт всегда.
    if session == 0 {
        off.push(context::Action::TabClose);
    }
    if count < 2 {
        off.extend([context::Action::TabCloseOthers, context::Action::TabDetach]);
    }
    if color == 0 {
        off.push(context::Action::TabColor(context::TAB_COLOR_NONE));
    }
    if !off.is_empty() {
        desktop.context_set_off(off);
    }
    if let Some(rect) = desktop.context_rect() {
        kprintln!("  desktop     : context menu at {},{} {}x{} for tab", rect.x, rect.y, rect.w, rect.h);
    }
}

/// Пункт меню вкладки.
fn tab_action(desktop: &mut Compositor, action: context::Action) {
    desktop.close_context();
    let Some((app, session)) = TAB_MENU.lock().take() else {
        return;
    };
    match action {
        context::Action::TabRename => {
            if desktop.find(app).is_some_and(|window| window.begin_rename(session)) {
                kprintln!("  terminal    : renaming tab {}", session + 1);
            }
        }
        context::Action::TabColor(at) => {
            let name = context::TAB_COLORS.get(usize::from(at)).map(|(name, _)| *name);
            TAB_COLOR[session.min(crate::sched::MAX_SESSIONS - 1)].store(if name.is_some() { at + 1 } else { 0 }, Ordering::Relaxed);
            kprintln!("  terminal    : tab {} colour {}", session + 1, name.unwrap_or("reset"));
            if let Some(window) = desktop.find(app) {
                window.redraw_tabs();
            }
        }
        context::Action::TabDuplicate => {
            *NEW_TAB_IN.lock() = Some(app);
            kprintln!("  terminal    : duplicating tab {}", session + 1);
            request_tab(TabRequest::Duplicate(session));
        }
        context::Action::TabClose => ask_close_tab(desktop, session),
        context::Action::TabCloseOthers => {
            let others: alloc::vec::Vec<usize> =
                desktop.find(app).map(|window| window.tab_sessions().iter().copied().filter(|item| *item != session).collect()).unwrap_or_default();
            for other in others {
                request_tab(TabRequest::Close(other));
            }
        }
        context::Action::TabDetach => {
            let rect = desktop.rect_of(app).unwrap_or(Rect::new(0, 0, 1, 1));
            let scale = desktop.scale();
            let (x, y) = (rect.x + 96 * scale, rect.y + 48 * scale);
            tear_off(desktop, app, session, x, y, false);
        }
        _ => {}
    }
    desktop.present();
}

/// Принять имя вкладки, которое правили, если щёлкнули мимо него.
fn commit_tab_rename(desktop: &mut Compositor) {
    let Some(app) = desktop.front_terminal() else {
        return;
    };
    if let Some((session, name)) = desktop.find(app).filter(|window| window.renaming()).and_then(Window::commit_rename) {
        kprintln!("  terminal    : tab {} named '{}'", session + 1, name);
        desktop.refresh_panel(&status_now());
    }
}

/// Размер окна оболочки в символах. Нули — графики нет.
#[must_use]
pub fn shell_size() -> (u32, u32) {
    let packed = SHELL_CELLS.load(core::sync::atomic::Ordering::Relaxed);
    ((packed >> 32) as u32, packed as u32)
}

/// Где сейчас указатель и виден ли он.
///
/// `None`, если графики нет. Существует ради команды `ui` в оболочке, и это не
/// украшение вывода: положение курсора — единственное, что мышь меняет в
/// системе видимым снаружи образом, и без этой строки проверить драйвер можно
/// было бы только глазами по снимку экрана.
#[must_use]
pub fn pointer_state() -> Option<(i32, i32, bool)> {
    with_desktop(|desktop| {
        let (x, y) = desktop.pointer_position();
        (x, y, desktop.pointer_visible())
    })
}

/// Во что обходятся кадры: кадры, полосы, наносекунды сборки и вывода, точки.
///
/// # Почему атомики, а не поля стола
///
/// Потому что спрашивают об этом **тогда, когда стол занят**, и только тогда
/// это и интересно. [`with_desktop`] стол не одалживает, а **вынимает** из-под
/// замка на всё время работы — пока идёт разбор касания и сборка кадра, любой
/// другой спрашивающий получает `None`. Первая версия замера жила полями
/// композитора, и по кабелю она отвечала «стола на этой машине нет» ровно в те
/// мгновения, ради которых её и заводили.
///
/// Те же грабли уже обошли числа памяти в строке состояния — см.
/// [`memory_mib`].
static FRAMES: AtomicU64 = AtomicU64::new(0);
static BANDS: AtomicU64 = AtomicU64::new(0);
static DRAW_NS: AtomicU64 = AtomicU64::new(0);
static BLIT_NS: AtomicU64 = AtomicU64::new(0);
static POINTS: AtomicU64 = AtomicU64::new(0);
/// Перенос собранного к хосту (virtio-gpu, фаза 67a) — отдельно от вывода:
/// у stdvga и ramfb его нет вовсе, и в одной цифре с `blit` разница между
/// адаптерами пряталась бы.
static FLUSH_NS: AtomicU64 = AtomicU64::new(0);

/// Записать, во что обошёлся перенос прямоугольника к хосту.
pub fn note_flush(ns: u64) {
    FLUSH_NS.fetch_add(ns, Ordering::Relaxed);
}

/// Перенос к хосту, наносекунды с загрузки (`perf-diag`).
#[must_use]
pub fn flush_ns() -> u64 {
    FLUSH_NS.load(Ordering::Relaxed)
}

/// Мониторов, о которых ведётся счёт вывода порознь.
pub const OUTPUT_STATS: usize = 4;
/// Вывод полос на каждый монитор: наносекунды и точки (P1, 18.11.2026) —
/// на ПК Романа два монитора 2560x1440, и общий `blit` не говорил, какой
/// из них дорог (сканаут во VRAM через BAR1 против обычной памяти).
static OUTPUT_BLIT_NS: [AtomicU64; OUTPUT_STATS] = [const { AtomicU64::new(0) }; OUTPUT_STATS];
static OUTPUT_POINTS: [AtomicU64; OUTPUT_STATS] = [const { AtomicU64::new(0) }; OUTPUT_STATS];

/// Записать вывод куска полосы на монитор `index`.
pub fn note_output_blit(index: usize, ns: u64, points: u64) {
    if let (Some(time), Some(count)) = (OUTPUT_BLIT_NS.get(index), OUTPUT_POINTS.get(index)) {
        time.fetch_add(ns, Ordering::Relaxed);
        count.fetch_add(points, Ordering::Relaxed);
    }
}

/// Вывод на монитор `index`: наносекунды и точки с загрузки.
#[must_use]
pub fn output_blit(index: usize) -> (u64, u64) {
    match (OUTPUT_BLIT_NS.get(index), OUTPUT_POINTS.get(index)) {
        (Some(time), Some(count)) => (time.load(Ordering::Relaxed), count.load(Ordering::Relaxed)),
        _ => (0, 0),
    }
}

/// Худший кадр с прошлого вопроса — и забыть его (`perf-diag` спрашивает раз
/// в полминуты и хочет худший именно за них).
#[must_use]
pub fn take_worst_frame_ns() -> u64 {
    WORST_FRAME_NS.swap(0, Ordering::Relaxed)
}

/// G3 (21.11): outputs filled straight from a fullscreen window's pixels -
/// pieces, nanoseconds (copy + pointer patch + flush) and points.
static DIRECT_PIECES: AtomicU64 = AtomicU64::new(0);
static DIRECT_NS: AtomicU64 = AtomicU64::new(0);
static DIRECT_POINTS: AtomicU64 = AtomicU64::new(0);

/// Record one direct copy (compositor).
pub fn note_direct(ns: u64, points: u64) {
    DIRECT_PIECES.fetch_add(1, Ordering::Relaxed);
    DIRECT_NS.fetch_add(ns, Ordering::Relaxed);
    DIRECT_POINTS.fetch_add(points, Ordering::Relaxed);
}

/// G3: frames the display showed straight from a client buffer (flip).
static FLIPS: AtomicU64 = AtomicU64::new(0);

/// Record a frame scanned out of a client buffer.
pub fn note_flip() {
    FLIPS.fetch_add(1, Ordering::Relaxed);
}

/// Direct copies since boot: `(pieces, ns, points, flipped frames)`
/// (`perf-diag`).
#[must_use]
pub fn direct_stats() -> (u64, u64, u64, u64) {
    (
        DIRECT_PIECES.load(Ordering::Relaxed),
        DIRECT_NS.load(Ordering::Relaxed),
        DIRECT_POINTS.load(Ordering::Relaxed),
        FLIPS.load(Ordering::Relaxed),
    )
}

/// Записать, во что обошлась одна полоса кадра. Зовётся из композитора.
pub fn note_band(draw_ns: u64, blit_ns: u64, points: u64) {
    BANDS.fetch_add(1, Ordering::Relaxed);
    DRAW_NS.fetch_add(draw_ns, Ordering::Relaxed);
    BLIT_NS.fetch_add(blit_ns, Ordering::Relaxed);
    POINTS.fetch_add(points, Ordering::Relaxed);
}

/// Записать, что кадр собран.
pub fn note_frame() {
    FRAMES.fetch_add(1, Ordering::Relaxed);
}

/// Во что обошлись слои одной полосы: обои, значки, окна (из них тени), верх.
static WALL_NS: AtomicU64 = AtomicU64::new(0);
static ICONS_NS: AtomicU64 = AtomicU64::new(0);
static WINDOWS_NS: AtomicU64 = AtomicU64::new(0);
static SHADOW_NS: AtomicU64 = AtomicU64::new(0);
static TOP_NS: AtomicU64 = AtomicU64::new(0);

/// Записать, во что обошлись слои полосы.
pub fn note_layers(wall: u64, icons: u64, windows: u64, shadow: u64, top: u64) {
    WALL_NS.fetch_add(wall, Ordering::Relaxed);
    ICONS_NS.fetch_add(icons, Ordering::Relaxed);
    WINDOWS_NS.fetch_add(windows, Ordering::Relaxed);
    SHADOW_NS.fetch_add(shadow, Ordering::Relaxed);
    TOP_NS.fetch_add(top, Ordering::Relaxed);
}

/// Кадры целиком, кадры по кускам, переполнения учёта и сумма кусков.
static FULL_FRAMES: AtomicU64 = AtomicU64::new(0);
static PART_FRAMES: AtomicU64 = AtomicU64::new(0);
static OVERFLOWS: AtomicU64 = AtomicU64::new(0);
static PART_RECTS: AtomicU64 = AtomicU64::new(0);

/// Кадр перерисовал весь экран.
pub fn note_full_frame() {
    FULL_FRAMES.fetch_add(1, Ordering::Relaxed);
}

/// Кадр перерисовал `rects` кусков.
pub fn note_partial_frame(rects: u64) {
    PART_FRAMES.fetch_add(1, Ordering::Relaxed);
    PART_RECTS.fetch_add(rects, Ordering::Relaxed);
}

/// Площадь одного куска изменений — чтобы отличать «много мелких» от
/// «несколько во весь экран». Сумма точек уже есть, но она считается по
/// полосам, а полоса всегда во всю ширину экрана: по ней не видно, был ли сам
/// прямоугольник узким.
static RECT_POINTS: AtomicU64 = AtomicU64::new(0);

/// Записать площадь куска изменений.
pub fn note_rect(points: u64) {
    RECT_POINTS.fetch_add(points, Ordering::Relaxed);
}

/// Сколько точек всего пришлось на куски изменений.
#[must_use]
pub fn rect_points() -> u64 {
    RECT_POINTS.load(Ordering::Relaxed)
}

/// Учёт изменённого переполнился — дальше только полная перерисовка.
pub fn note_overflow() {
    OVERFLOWS.fetch_add(1, Ordering::Relaxed);
}

/// Полные кадры, частичные, переполнения, всего кусков в частичных.
#[must_use]
pub fn damage_timing() -> (u64, u64, u64, u64) {
    (
        FULL_FRAMES.load(Ordering::Relaxed),
        PART_FRAMES.load(Ordering::Relaxed),
        OVERFLOWS.load(Ordering::Relaxed),
        PART_RECTS.load(Ordering::Relaxed),
    )
}

/// Сколько полос кадра действительно задел док.
static DOCK_BANDS: AtomicU64 = AtomicU64::new(0);

/// Док скопирован в полосу.
pub fn note_dock_band() {
    DOCK_BANDS.fetch_add(1, Ordering::Relaxed);
}

/// Во что обошёлся док в этой полосе.
static DOCK_NS: AtomicU64 = AtomicU64::new(0);

/// Записать время дока.
pub fn note_dock_ns(ns: u64) {
    DOCK_NS.fetch_add(ns, Ordering::Relaxed);
}

/// Наносекунды, ушедшие на док.
#[must_use]
pub fn dock_ns() -> u64 {
    DOCK_NS.load(Ordering::Relaxed)
}

/// Сколько раз док копировался в полосу.
#[must_use]
pub fn dock_bands() -> u64 {
    DOCK_BANDS.load(Ordering::Relaxed)
}

/// Слои по отдельности — обои, значки, окна, из них тени, верхние слои.
#[must_use]
pub fn layer_timing() -> (u64, u64, u64, u64, u64) {
    (
        WALL_NS.load(Ordering::Relaxed),
        ICONS_NS.load(Ordering::Relaxed),
        WINDOWS_NS.load(Ordering::Relaxed),
        SHADOW_NS.load(Ordering::Relaxed),
        TOP_NS.load(Ordering::Relaxed),
    )
}

/// Кадры, полосы, наносекунды сборки и вывода, точки.
#[must_use]
pub fn timing() -> (u64, u64, u64, u64, u64) {
    (
        FRAMES.load(Ordering::Relaxed),
        BANDS.load(Ordering::Relaxed),
        DRAW_NS.load(Ordering::Relaxed),
        BLIT_NS.load(Ordering::Relaxed),
        POINTS.load(Ordering::Relaxed),
    )
}

/// Худший кадр с последнего сброса, в наносекундах — от начала `present` до
/// вывода последней полосы.
///
/// Среднее прячет ровно то, что человек называет «лагом»: сто кадров по 3 мс и
/// один на 200 мс дают в среднем 5 мс, а палец чувствует именно двести.
static WORST_FRAME_NS: AtomicU64 = AtomicU64::new(0);


/// Сколько стоит кадр во весь экран, наносекунды, — сглаженная оценка по
/// собранным кадрам. Ноль — ещё не мерили.
static SCREEN_FRAME_NS: AtomicU64 = AtomicU64::new(0);

/// Дороже — анимация не играется: за 240 мс полёта успело бы нарисоваться
/// меньше восьми кадров, и вместо движения вышли бы рывки (1080p в
/// VirtualBox: три кадра на открытие окна, 24.10). Так же поступает Windows
/// на медленной машине.
///
/// 14.12: было 30 мс — на ThinkPad P52 в Live (вывод через GOP, стол ~35
/// кадров в секунду) анимации не играли вовсе. 60 мс — это ещё четыре кадра
/// на полёт; включённые человеком явно («Оформление», `ui look`) отменяются
/// только при совсем плохом выводе, [`ANIMATION_FRAME_VETO_NS`].
const ANIMATION_FRAME_BUDGET_NS: u64 = 60_000_000;

/// Порог для анимаций, включённых человеком явно: дороже — кадр в 120 мс,
/// полёт из двух кадров, и анимация хуже её отсутствия.
const ANIMATION_FRAME_VETO_NS: u64 = 120_000_000;

/// Сколько первых больших кадров не идут в оценку (14.12): после запуска и
/// смены режима первые кадры собирают всё заново (значки, обои, шрифты) и
/// стоят в разы дороже обычных — оценка по ним выключала анимации надолго.
const SCREEN_COST_WARMUP: u32 = 30;

/// Сколько больших кадров пропущено с запуска или смены режима.
static SCREEN_COST_SKIPPED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Что [`animations_allowed`] ответило в последний раз: 0 — ещё не
/// спрашивали, 1 — да, 2 — нет (журнал на каждую смену).
static ANIMATIONS_VERDICT: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// Начать оценку цены кадра заново (смена режима экрана).
pub fn reset_screen_cost() {
    SCREEN_COST_SKIPPED.store(0, Ordering::Relaxed);
    SCREEN_FRAME_NS.store(0, Ordering::Relaxed);
}

/// Учесть кадр: `points` из `screen` точек собрано за `ns`. Кадры меньше
/// четверти экрана в оценку не идут — их цена складывается из постоянных
/// расходов больше, чем из площади.
pub fn note_screen_cost(ns: u64, points: u64, screen: u64) {
    if points == 0 || screen == 0 || points * 4 < screen {
        return;
    }
    if SCREEN_COST_SKIPPED.load(Ordering::Relaxed) < SCREEN_COST_WARMUP {
        SCREEN_COST_SKIPPED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let full = ns.saturating_mul(screen) / points;
    let old = SCREEN_FRAME_NS.load(Ordering::Relaxed);
    let new = if old == 0 { full } else { (old * 3 + full) / 4 };
    SCREEN_FRAME_NS.store(new, Ordering::Relaxed);
}

/// Играть ли анимации окон: включены и машина успевает их рисовать.
#[must_use]
pub fn animations_allowed() -> bool {
    // Телефону анимация — часть жестов (окно улетает в стопку дока), и
    // отключать её по цене кадра там нельзя.
    // Какая именно анимация — решает «Оформление» (`look`, 20.11): здесь
    // только «включена хоть одна и машина успевает».
    // «Экономия энергии» (23.12) выключает их, не трогая выбора человека.
    if !animations_enabled() || (crate::power::saving() && !theme::is_mobile()) {
        return false;
    }
    if theme::is_mobile() {
        return true;
    }
    let cost = SCREEN_FRAME_NS.load(Ordering::Relaxed);
    let budget = if look::chosen() { ANIMATION_FRAME_VETO_NS } else { ANIMATION_FRAME_BUDGET_NS };
    let allowed = cost <= budget;
    let verdict = if allowed { 1 } else { 2 };
    if ANIMATIONS_VERDICT.swap(verdict, Ordering::Relaxed) != verdict {
        kprintln!(
            "  desktop     : window animations {} (full frame {}.{} ms, limit {} ms{})",
            if allowed { "on" } else { "off" },
            cost / 1_000_000,
            cost / 100_000 % 10,
            budget / 1_000_000,
            if look::chosen() { ", chosen by the user" } else { "" }
        );
    }
    allowed
}

/// Включена ли анимация окон в «Параметрах» (хоть одна из двух в
/// «Оформлении»).
#[must_use]
pub fn animations_enabled() -> bool {
    look::on(look::Flag::MinMax) || look::on(look::Flag::OpenClose)
}

/// «Анимация окон» быстрых настроек — обе анимации «Оформления» сразу.
pub fn set_animations(on: bool) {
    look::set(look::Flag::MinMax, on);
    look::set(look::Flag::OpenClose, on);
}

/// Записать длительность кадра, если он хуже прежнего худшего.
pub fn note_frame_ns(ns: u64) {
    WORST_FRAME_NS.fetch_max(ns, Ordering::Relaxed);
}

/// Худший кадр, наносекунды.
#[must_use]
pub fn worst_frame_ns() -> u64 {
    WORST_FRAME_NS.load(Ordering::Relaxed)
}

/// Помечать переезд окна разностью, а не двумя прямоугольниками целиком.
///
/// Переключатель, а не просто новый код: сравнить оба пути надо на одной
/// прошивке и одном жесте (`oem ui move 0|1`, затем `oem drag`), иначе каждая
/// половина замера стоит перепрошивки и нажатия питания.
static EXACT_MOVES: AtomicBool = AtomicBool::new(true);

/// Включён ли новый учёт переезда.
#[must_use]
pub fn exact_moves() -> bool {
    EXACT_MOVES.load(Ordering::Relaxed)
}

/// Выбрать учёт переезда (`oem ui move 0|1`).
pub fn set_exact_moves(on: bool) {
    EXACT_MOVES.store(on, Ordering::Relaxed);
}

/// Идёт ли анимация — оболочке надо будить стол чаще (см. `shell::task`).
///
/// Атомиком, а не вопросом к столу: спрашивают на каждом витке цикла ввода,
/// а стол в этот миг может быть вынут из-под замка другой задачей.
static ANIMATING: AtomicBool = AtomicBool::new(false);

/// Идёт ли анимация прямо сейчас.
#[must_use]
pub fn animating() -> bool {
    ANIMATING.load(Ordering::Relaxed)
}

/// Отметить, идёт ли анимация. Зовёт композитор после каждого кадра.
pub fn set_animating(on: bool) {
    ANIMATING.store(on, Ordering::Relaxed);
}

/// Обнулить все счётчики кадров (`oem ui reset`).
///
/// Без этого соседние замеры смешиваются: счётчики накопительные, и жест,
/// измеренный вторым, делится на кадры первого.
pub fn reset_timing() {
    for counter in [
        &FRAMES, &BANDS, &DRAW_NS, &BLIT_NS, &POINTS, &WALL_NS, &ICONS_NS, &WINDOWS_NS,
        &SHADOW_NS, &TOP_NS, &FULL_FRAMES, &PART_FRAMES, &OVERFLOWS, &PART_RECTS,
        &RECT_POINTS, &DOCK_BANDS, &DOCK_NS, &WORST_FRAME_NS, &FLUSH_NS, &HELD_WORST_NS,
        &INPUT_WAIT_WORST_NS,
    ] {
        counter.store(0, Ordering::Relaxed);
    }
}

/// Во что обходится кадр — строками, как их печатают телефонная `oem ui` и
/// команда оболочки `ui`.
///
/// Одна функция на оба места, чтобы замер в QEMU и замер на телефоне по кабелю
/// читались одинаково и сравнивались построчно. Время — среднее на кадр в
/// микросекундах, сборка и вывод порознь (см. `Compositor::compose`), и рядом
/// худший кадр: среднее прячет именно то, что человек называет лагом.
#[must_use]
pub fn timing_lines() -> [alloc::string::String; 6] {
    let (frames, bands, draw_ns, blit_ns, points) = timing();
    let n = frames.max(1);
    let (full, part, overflows, rects) = damage_timing();
    let (wall, icons, windows, shadow, top) = layer_timing();
    [
        alloc::format!("{frames} frames, {bands} bands, {} Mpx", points / 1_000_000),
        alloc::format!(
            "per frame: draw {} us, blit {} us, flush {} us, worst {} us",
            draw_ns / n / 1000,
            blit_ns / n / 1000,
            FLUSH_NS.load(Ordering::Relaxed) / n / 1000,
            worst_frame_ns() / 1000,
        ),
        alloc::format!(
            "full {full}, partial {part} ({rects} rects, {} Kpx), overflow {overflows}",
            rect_points() / 1000,
        ),
        alloc::format!("dock in {} bands, {} us/frame", dock_bands(), dock_ns() / n / 1000),
        alloc::format!(
            "wall {} icons {} win {} (shadow {}) top {} us",
            wall / n / 1000,
            icons / n / 1000,
            windows / n / 1000,
            shadow / n / 1000,
            top / n / 1000,
        ),
        alloc::format!(
            "desktop held at most {} ms by {}, input waited at most {} ms",
            HELD_WORST_NS.load(Ordering::Relaxed) / 1_000_000,
            *HELD_WORST_BY.lock(),
            INPUT_WAIT_WORST_NS.load(Ordering::Relaxed) / 1_000_000,
        ),
    ]
}

/// Кадры, прямоугольники и число окон.
#[must_use]
pub fn stats() -> (u64, u64, usize) {
    with_desktop(|desktop| desktop.stats()).unwrap_or((0, 0, 0))
}

/// Обновить панель задач: часы и память.
///
/// Вызывается задачей оболочки раз в полсекунды — там же, где обновляется окно
/// состояния. Отдельного таймера у стола нет намеренно: перерисовка из
/// обработчика прерывания означала бы рисование под замком, взятым в
/// произвольном месте.
/// Погасить экран или зажечь его обратно.
///
/// Возвращает `false`, если стола нет вовсе: на машине в серийной консоли
/// гасить нечего, и говорить «экран погашен» было бы неправдой.
///
/// Зовётся из задачи, а не из обработчика прерывания, и иначе нельзя: и
/// заливка, и пересборка кадра берут замок стола.
/// Заблокировать стол (кнопка питания телефона, 03.11). `false` — стола нет.
pub fn lock_now() -> bool {
    with_desktop(|desktop| {
        if !desktop.locked() {
            desktop.lock_screen();
            kprintln!("  desktop     : locked by the power button");
        }
    })
    .is_some()
}

/// `with_desktop` for the shutdown task (24.11): it may wait — retries while
/// the desktop is busy composing, up to about two seconds.
fn with_desktop_waiting<T>(mut work: impl FnMut(&mut Compositor) -> T) -> Option<T> {
    for _ in 0..1000 {
        if let Some(answer) = with_desktop(&mut work) {
            return Some(answer);
        }
        // Стол у самой этой задачи (зовут из-под него): не дождаться (22.12).
        if !graphics() || desktop_held_by_me() {
            return None;
        }
        crate::sched::sleep_ms(2);
    }
    None
}

/// Program windows open now (`App::Program`): their apps.
fn program_windows(desktop: &Compositor) -> alloc::vec::Vec<App> {
    let mut apps = alloc::vec::Vec::new();
    let mut index = 0;
    while let Some(app) = desktop.app_at(index) {
        if matches!(app, App::Program(..)) {
            apps.push(app);
        }
        index += 1;
    }
    apps
}

/// The program windows a shutdown waits for: one line per program.
fn ending_list(desktop: &mut Compositor) -> alloc::vec::Vec<ending::Program> {
    let mut list: alloc::vec::Vec<ending::Program> = alloc::vec::Vec::new();
    for app in program_windows(desktop) {
        let App::Program(task, _) = app else { continue };
        let Some(window) = desktop.find(app) else { continue };
        // The words of its title bar, without the mark the card says itself.
        let mut name = window.label();
        if let Some(bare) = name.strip_suffix(" (Не отвечает)") {
            name = String::from(bare);
        }
        let mut state = if window.close_pending() { ending::State::Hung } else { ending::State::Busy };
        if let Some(bare) = name.strip_prefix('●').map(str::trim_start) {
            if state == ending::State::Busy {
                state = ending::State::Unsaved;
            }
            name = String::from(bare);
        }
        match list.iter_mut().find(|known| known.task == task) {
            // The window that says more names the program.
            Some(known) if known.state == ending::State::Busy && state != known.state => *known = ending::Program { task, name, state },
            Some(_) => {}
            None => list.push(ending::Program { task, name, state }),
        }
    }
    list
}

/// Graceful shutdown, first step (24.11, `power::graceful`): the
/// «Завершение работы» / «Перезагрузка» screen, and every program window
/// asked to close exactly as by its cross (native programs get `WIN_CLOSE`,
/// Wayland clients `xdg_toplevel.close`, Wine windows `WM_CLOSE` through it).
/// Answer — how many windows were asked and the programs they belong to;
/// `None` — no desktop.
pub fn begin_ending(restart: bool) -> Option<(usize, alloc::vec::Vec<ending::Program>)> {
    let answer = with_desktop_waiting(|desktop| {
        if desktop.menu_open() {
            if let Some(menu) = desktop.menu_mut() {
                menu.close();
            }
            desktop.mark_menu_area();
        }
        desktop.close_tray_pop();
        if desktop.context_open() {
            desktop.close_context();
        }
        desktop.begin_ending(restart);
        let apps = program_windows(desktop);
        for app in &apps {
            let name = name_of(desktop, *app);
            if request_close(desktop, *app) {
                kprintln!("  desktop     : ending: close requested of '{name}'");
            }
        }
        (apps.len(), ending_list(desktop))
    })?;
    ending::start();
    Some(answer)
}

/// The programs whose windows are still open; `None` - the desktop is busy
/// this moment (which says nothing about them).
pub fn ending_programs() -> Option<alloc::vec::Vec<ending::Program>> {
    with_desktop_waiting(ending_list)
}

/// «Выйти» (23.12, `logon`): every program window asked to close as by its
/// cross. Answer - how many were asked.
pub fn close_all_programs() -> usize {
    with_desktop_waiting(|desktop| {
        let apps = program_windows(desktop);
        for app in &apps {
            request_close(desktop, *app);
        }
        apps.len()
    })
    .unwrap_or(0)
}

/// Program windows open now.
pub fn open_programs() -> usize {
    with_desktop_waiting(|desktop| program_windows(desktop).len()).unwrap_or(0)
}

/// The sign-in screen (23.12, `logon`).
pub fn show_sign_in() {
    with_desktop_waiting(|desktop| {
        desktop.sign_in_screen();
        desktop.present();
    });
}

/// The windows of the session that ended (23.12).
pub fn forget_session_windows() {
    RECENT.lock().clear();
    RECENT_MENU.lock().clear();
    with_desktop_waiting(Compositor::forget_windows);
}

/// Another person signed in (23.12): their look, icons and panel, then the
/// lock goes.
pub fn finish_sign_in() {
    let status = status_now();
    // A frame may hold the desktop longer than one round of waiting.
    for _ in 0..10 {
        let done = with_desktop_waiting(|desktop| {
            apply_scale(desktop, &status);
            desktop.reload_icons();
            desktop.reload_menu();
            desktop.rebuild_taskbar();
            desktop.end_sign_in();
            desktop.retitle_all(&status);
            desktop.present();
        });
        if done.is_some() {
            return;
        }
    }
    kprintln!("  desktop     : the desktop is busy, sign-in not finished");
}

/// The machine refused to go down (24.11) or the person thought better of it
/// (23.12): the desktop comes back. A program that has not read the request
/// to close forgets it - it must not close by itself once it wakes up.
pub fn cancel_ending() {
    ending::stop();
    // The desktop may be in the hands of a frame longer than one wait.
    for _ in 0..10 {
        let done = with_desktop_waiting(|desktop| {
            desktop.cancel_ending();
            // The program that asks «Сохранить изменения?» comes in front.
            let asks = ending_list(desktop).into_iter().rev().find(|program| program.state != ending::State::Hung).map(|program| program.task);
            let app = program_windows(desktop).into_iter().rev().find(|app| matches!(app, App::Program(task, _) if Some(*task) == asks));
            if let Some(index) = app.and_then(|app| desktop.index_of(app)) {
                desktop.raise(index);
            }
            for app in program_windows(desktop) {
                if let Some(window) = desktop.find(app) {
                    window.forget_close();
                }
            }
            desktop.present();
        });
        if done.is_some() || !graphics() {
            return;
        }
    }
}

/// The ending screen for an update installed on the way down (03.12) when no
/// graceful ending put it up (`reboot` in the terminal, the power button).
/// `false` - no desktop to show it on.
pub fn show_ending(restart: bool) -> bool {
    let shown = with_desktop_waiting(|desktop| desktop.begin_ending(restart)).is_some();
    if shown {
        ending::start();
    }
    shown
}

pub fn set_screen_off(off: bool) -> bool {
    let status = if off { None } else { Some(status_now()) };
    with_desktop(|desktop| {
        if off {
            desktop.blank();
        } else {
            desktop.unblank();
            if let Some(status) = status.as_ref() {
                desktop.refresh_panel(status);
            }
            desktop.present();
        }
    })
    .is_some()
}

/// Какое состояние Wi-Fi стол показал последним (см. [`tick`]).
static WIFI_SHOWN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Тянут выделение в терминале за край текста (14.12): оболочке будить стол
/// чаще, вид едет по времени, а не по движению мыши.
#[must_use]
pub fn select_scroll_pending() -> bool {
    SELECT_EDGE.load(Ordering::Relaxed) && SELECTING.load(Ordering::Relaxed)
}

/// Как часто вид едет за выделением, мс.
const SELECT_SCROLL_PERIOD_MS: u64 = 50;

/// Шаг прокрутки за выделением (14.12): указатель с нажатой кнопкой выше
/// текста терминала — вид поднимается, ниже — опускается; чем дальше за
/// краем, тем больше строк за шаг (как в Windows Terminal). Выделение
/// тянется до строки у края. Зовёт цикл оболочки.
pub fn select_scroll_tick() {
    if !select_scroll_pending() {
        return;
    }
    let now = crate::time::uptime_ms();
    if now.saturating_sub(SELECT_SCROLL_MS.load(Ordering::Relaxed)) < SELECT_SCROLL_PERIOD_MS {
        return;
    }
    SELECT_SCROLL_MS.store(now, Ordering::Relaxed);
    let (x, y) = *SELECT_POINT.lock();
    with_desktop(|desktop| {
        let Some(window) = desktop.front_terminal().and_then(|app| desktop.find(app)) else {
            SELECT_EDGE.store(false, Ordering::Relaxed);
            return;
        };
        let beyond = window.term_beyond(y);
        if beyond == 0 {
            SELECT_EDGE.store(false, Ordering::Relaxed);
            return;
        }
        let rows = beyond.signum() * beyond.abs().min(10);
        if window.term_scroll(rows) {
            window.term_select_to(x, y);
            if !SELECT_SCROLLED.swap(true, Ordering::Relaxed) {
                kprintln!("  terminal    : selection scrolls the view {}", if rows > 0 { "up" } else { "down" });
            }
            desktop.present();
        }
    });
}

pub fn tick() {
    // The ending screen (23.12) is drawn by its own task; nothing else of the
    // desktop is looked after - and nothing may stand on a volume meanwhile.
    if ending::up() {
        crate::slot::health_desktop_tick();
        return;
    }
    // Запуски программ Windows (21.11): кончились ли, значки — вне замка
    // стола (см. `launch`).
    framegap::phase(&"tick: launches, status");
    launch::poll();
    sounds::tick();
    let status = status_now();
    framegap::phase_end();
    let mut request = MODE_REQUEST.swap(0, core::sync::atomic::Ordering::Relaxed);
    let mut layout = LAYOUT_REQUEST.lock().take();
    let mut remote_screen = REMOTE_SCREEN_REQUEST.lock().take();
    // Настройки живой флешки вернулись после запуска стола (21.11).
    let restored = PREFS_RESTORED.swap(false, Ordering::AcqRel);
    if restored {
        prefs::adopt();
    }
    let done = with_desktop(|desktop| {
        // The desktop answers (09.12): the health check of a new slot counts it.
        crate::slot::health_desktop_tick();
        if restored {
            apply_restored(desktop, &status);
        }
        // 11.12: the screen of a remote session (`rdpd`) comes or goes.
        if let Some(wanted) = remote_screen.take() {
            if !run_remote_screen(desktop, wanted.clone(), &status) {
                // No memory for the monitors' desktop this moment: next tick.
                REMOTE_SCREEN_REQUEST.lock().get_or_insert(wanted);
            }
            desktop.present();
        }
        // 12.12: the clock of the computer's lock screen during a session.
        desktop.console_tick();
        // While a session runs on its own screen, changes of the physical
        // monitors wait for its end (they would take the desktop from it).
        if desktop.remote_screen() {
            if request != 0 {
                let _ = MODE_REQUEST.compare_exchange(0, request, Ordering::Relaxed, Ordering::Relaxed);
                request = 0;
            }
            if let Some(plan) = layout.take() {
                LAYOUT_REQUEST.lock().get_or_insert(plan);
            }
        }
        if request != 0 {
            change_mode(desktop, ((request >> 32) as u32, request as u32), &status);
        }
        if let Some(plan) = layout.take() {
            match run_layout(desktop, plan, &status) {
                Ok(()) => kprintln!("  desktop     : layout applied"),
                Err(why) => kprintln!("  desktop     : layout refused: {why}"),
            }
            desktop.present();
        }
        // «Сохранить эти параметры дисплея?» считает секунды сам: без ответа
        // раскладка возвращается (как в Windows), а отсчёт на странице
        // перерисовывается раз в секунду.
        if let Some(window) = desktop.find(App::Settings) {
            framegap::step(&"settings tick", || window.settings_tick());
        }
        // Steps are timed (24.11, framegap): a long hold names the slowest.
        framegap::step(&"refresh panel", || desktop.refresh_panel(&status));
        check_gesture_hold(desktop, &status);
        // Том занят чужой долгой записью или удалением (09.12): шаги, которые
        // читают диск, ждут следующего кадра — стол не спит на замке тома.
        let volume_busy = crate::fs::any_busy();
        if !volume_busy {
            framegap::step(&"package icons", || desktop.reload_icons_if_packages_changed());
        }
        // Каталог стола поменяли (20.11): программа сохранила туда файл,
        // терминал удалил — значки следом, без «Обновить».
        if framegap::step(&"desktop folder", || icons::desktop_folder_changed(desktop.icon_editing().is_none() && !volume_busy)) {
            desktop.reload_icons();
            let (total, entries) = desktop.icon_counts();
            kprintln!("  desktop     : desktop folder changed, icons {total}, {entries} from {}", context::desktop_dir());
            desktop.repaint_all();
        }
        // Фон (22.11, `wallpaper`): картинка перевелась — стол и «Фон» заново.
        if !volume_busy && framegap::step(&"wallpaper", wallpaper::poll) {
            // Картинка экрана блокировки могла дойти, пока он на экране.
            if desktop.locked() {
                desktop.redraw_lock();
            }
            desktop.repaint_all();
            if let Some(window) = desktop.find(App::Settings) {
                window.refresh_settings();
            }
        }
        desktop.expire_toast();
        desktop.context_hover_tick();
        // «Определить» (24.11): plates asked by «Параметры» or OBS.
        let identify = IDENTIFY_MS.swap(0, Ordering::Relaxed);
        if identify != 0 {
            let numbers: Vec<_> = crate::display::outputs::list().into_iter().enumerate().map(|(i, o)| (o.backend, i as u32 + 1, o.name)).collect();
            if !desktop.start_identify(&numbers, identify) {
                kprintln!("  desktop     : identify: no monitor to show the numbers on");
            }
        }
        desktop.expire_identify();
        // Screen recorder (22.11): «Запись сохранена», a capture left behind.
        framegap::step(&"capture", || capture::tick(desktop));
        // Сообщения ядра человеку (26.11, ход проверки видеокарты AMD): карточка над треем и колокол.
        if let Some((title, text, ms)) = SYSTEM_NOTICE.lock().take() {
            let art = appicon::tool_art("eventlog").unwrap_or(appicon::Art::Glyph(mini_ui::glyphicon::Icon::Log, mini_ui::paint::Tone::Bad, true));
            let (area, panel_top) = desktop.toast_place();
            if let Some(mut toast) = toast::Toast::notice("Видеокарта", &title, &text, "Журнал событий", &art, String::from("/bin/eventlog"), fpk::Rights::ALL, area, panel_top, desktop.scale()) {
                toast.until_ms = crate::time::uptime_ms() + ms;
                desktop.show_toast(toast);
            }
        }
        // «Демонстрация экрана» (28.11): the picker the ScreenCast portal asked for.
        framegap::step(&"share picker", || sharepick::tick(desktop));
        // «Ножницы» (28.11): a snip encoded in the background - its notification.
        if !volume_busy {
            framegap::step(&"snip", || snip::tick(desktop));
        }
        // Notifications of Linux programs (29.11, org.freedesktop.Notifications).
        framegap::step(&"app notes", || appnote::tick(desktop));
        // USB (03.12): a stick plugged or pulled, a device the system did not bring up.
        framegap::step(&"usb notes", || usbnote::tick(desktop));
        // 23.12: once a day, newer versions of the installed programs.
        if !volume_busy {
            netcomp::daily();
            crate::diskmgr::auto_tick();
        }
        // A btrfs commit failed (24.11): the batch of changes is lost - say so.
        if let Some(text) = crate::fs::btrfsfs::take_commit_failure() {
            let art = appicon::tool_art("eventlog").unwrap_or(appicon::Art::Glyph(mini_ui::glyphicon::Icon::Log, mini_ui::paint::Tone::Bad, true));
            let (area, panel_top) = desktop.toast_place();
            if let Some(toast) = toast::Toast::notice("Диск", "Изменения не сохранены", &text, "Журнал событий", &art, String::from("/bin/eventlog"), fpk::Rights::ALL, area, panel_top, desktop.scale()) {
                desktop.show_toast(toast.important());
            }
            kprintln!("  desktop     : notification 'Изменения не сохранены' ({text})");
        }
        // The previous boot ended in a kernel panic (29.11, `panicdump`): said
        // once the person is at the desktop, not behind the lock screen.
        if !desktop.locked() {
            if let Some((code, _reason)) = crate::panicdump::take_notice() {
                let art = appicon::tool_art("eventlog").unwrap_or(appicon::Art::Glyph(mini_ui::glyphicon::Icon::Log, mini_ui::paint::Tone::Bad, true));
                let (area, panel_top) = desktop.toast_place();
                let text = alloc::format!("Код остановки: {code}. Отчёт можно отправить разработчикам.");
                let send = String::from(crate::panicdump::SEND_COMMAND);
                if let Some(mut card) = toast::Toast::notice("Система", "Система перезапустилась после ошибки", &text, "Отправить отчёт", &art, send, fpk::Rights::ALL, area, panel_top, desktop.scale()) {
                    card.until_ms = crate::time::uptime_ms() + 120_000;
                    let scale = desktop.scale();
                    desktop.show_toast(card.with_more("Подробнее", scale));
                }
                kprintln!("  desktop     : notification 'Система перезапустилась после ошибки' ({code})");
            }
        }
        // The update was cancelled and the previous version came back (09.12,
        // `slot::take_notice`): said once, when the person is at the desktop.
        if !desktop.locked() {
            if let Some((title, text)) = crate::slot::take_notice() {
                let art = appicon::tool_art("settings").unwrap_or(appicon::Art::Glyph(mini_ui::glyphicon::Icon::Log, mini_ui::paint::Tone::Bad, true));
                let (area, panel_top) = desktop.toast_place();
                if let Some(mut card) = toast::Toast::notice("Обновление системы", &title, &text, "Понятно", &art, String::new(), fpk::Rights::NONE, area, panel_top, desktop.scale()) {
                    card.until_ms = crate::time::uptime_ms() + 120_000;
                    desktop.show_toast(card);
                }
                kprintln!("  desktop     : notification '{title}' ({text})");
            }
        }
        // The disk job of the last boot (23.12, `relayout`): what came of it.
        if !desktop.locked() {
            if let Some((title, text)) = crate::relayout::take_notice() {
                let art = appicon::tool_art("compmgmt").unwrap_or(appicon::Art::Glyph(mini_ui::glyphicon::Icon::Partition, mini_ui::paint::Tone::Accent, true));
                let (area, panel_top) = desktop.toast_place();
                if let Some(mut card) = toast::Toast::notice("Управление дисками", &title, &text, "Показать", &art, String::from("/bin/compmgmt --page disks"), fpk::Rights::ALL, area, panel_top, desktop.scale()) {
                    card.until_ms = crate::time::uptime_ms() + 120_000;
                    desktop.show_toast(card);
                }
                kprintln!("  desktop     : notification '{title}' ({text})");
            }
        }
        // Programs chosen in the installer being installed (30.11, `oobe`).
        if !desktop.locked() {
            if let Some((title, text)) = oobe::take_notice() {
                let art = appicon::tool_art("settings").unwrap_or(appicon::Art::Glyph(mini_ui::glyphicon::Icon::Log, mini_ui::paint::Tone::Accent, true));
                let (area, panel_top) = desktop.toast_place();
                if let Some(toast) = toast::Toast::notice("FossAi", &title, &text, "Понятно", &art, String::new(), fpk::Rights::NONE, area, panel_top, desktop.scale()) {
                    desktop.show_toast(toast);
                }
                kprintln!("  desktop     : notification '{title}' ({text})");
            }
        }
        // The list of notifications changed (23.12): the bell and the open centre.
        framegap::step(&"notes", || notes_tick(desktop, &status));
        desktop.refresh_lock_clock();
        desktop.sync_uac();
        framegap::step(&"watch hung", || watch_hung(desktop));
        framegap::step(&"watch stalled", || watch_stalled(desktop));
        // Wi-Fi включается отдельной задачей: сменилось состояние —
        // перерисовать шторку и «Параметры», которые о нём говорят.
        // Адрес от DHCP — тоже повод: «Параметры» показывают IP подключения.
        let wifi = crate::wifi::generation() ^ (u32::from(crate::net::has_address()) << 31);
        if WIFI_SHOWN.swap(wifi, Ordering::Relaxed) != wifi {
            desktop.refresh_shade();
            if let Some(window) = desktop.find(App::Settings) {
                window.refresh_settings();
            }
            // «Доступные сети» and the Wi-Fi tile (03.12) follow the list,
            // the join and the switch.
            if matches!(desktop.tray_pop_kind(), Some(traypop::Kind::Network | traypop::Kind::Quick)) {
                desktop.tray_pop_refresh();
                log_tray_spots(desktop);
            }
        } else if desktop.tray_pop_waiting() {
            // A join asked from the flyout: looked at every tick until it
            // settles (the snapshot may show it a moment later).
            desktop.tray_pop_refresh();
            if !desktop.tray_pop_waiting() {
                log_tray_spots(desktop);
            }
        }
        framegap::step(&"present", || desktop.present());
    });
    if restored && done.is_none() {
        PREFS_RESTORED.store(true, Ordering::Release);
    }
    // Стол был занят (или ещё не поднят) — заказы не теряются, а ждут
    // следующего `tick` (23.11: второй монитор QEMU, подключённый при
    // загрузке, так и не попал на стол — заказ раскладки пропал).
    if done.is_none() {
        if let Some(plan) = layout.take() {
            let mut slot = LAYOUT_REQUEST.lock();
            if slot.is_none() {
                *slot = Some(plan);
            }
        }
        if request != 0 {
            let _ = MODE_REQUEST.compare_exchange(0, request, Ordering::Relaxed, Ordering::Relaxed);
        }
        if let Some(wanted) = remote_screen.take() {
            REMOTE_SCREEN_REQUEST.lock().get_or_insert(wanted);
        }
    }
    // «Завершить программу» — вне замка стола: снятие задачи берёт свои.
    let task = HUNG_KILL.swap(0, Ordering::Relaxed);
    if task != 0 {
        // Вместе с группой (P4): у игры под Wine это ещё `wineserver` и
        // служебные процессы префикса.
        match crate::user::end_program_group(crate::sched::TaskId::new(task)) {
            Ok(count) => kprintln!("  desktop     : killed #{task} ({count} process(es)), it did not respond"),
            Err(_) => kprintln!("  desktop     : #{task} could not be ended"),
        }
    }
}

/// Настройки живой флешки вернулись в `/etc` (21.11, `usb::stick_settings`):
/// стол перечитывает `desktop.cfg` в ближайшем [`tick`].
static PREFS_RESTORED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Заказать столу перечитать и применить восстановленные настройки.
pub fn settings_restored() {
    PREFS_RESTORED.store(true, Ordering::Release);
}

/// Применить перечитанный `desktop.cfg` (тема, масштаб, панель и «Пуск»,
/// значки) ко всему столу; раскладка мониторов — заказом, как при загрузке.
fn apply_restored(desktop: &mut Compositor, status: &Status) {
    apply_scale(desktop, status);
    desktop.reload_icons();
    // Высота заголовка, тема, акцент, обои, панель — и перерисовка всего.
    desktop.retitle_all(status);
    kprintln!(
        "  desktop     : settings from the stick applied (theme {}, scale {}, ui scale {})",
        if theme::is_dark() { "dark" } else { "light" },
        theme::scale_choice_tag(theme::scale_choice()),
        desktop.scale()
    );
    if let Some(plan) = saved_layout() {
        LAYOUT_REQUEST.lock().replace(Some(plan));
    }
}

/// Смена режима, заказанная не из «Параметров» — командой оболочки ядра
/// (`intel native`, фаза 70c). Ноль — заказа нет; исполняет [`tick`].
static MODE_REQUEST: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Заказать смену режима экрана столу.
pub fn request_mode(width: u32, height: u32) {
    MODE_REQUEST.store((u64::from(width) << 32) | u64::from(height), core::sync::atomic::Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// Оконный менеджер
// ---------------------------------------------------------------------------

/// Разобрать событие ввода.
///
/// Возвращает `None`, если событие забрал рабочий стол, и само событие — если
/// оно предназначено оболочке. Когда графики нет, события проходят насквозь:
/// система в серийной консоли работает ровно как раньше.
#[must_use]
pub fn dispatch(event: KeyEvent) -> Option<KeyEvent> {
    let status = status_now();
    // Следующее событие уже в очереди — кадр под это собирать незачем: его
    // никто не увидит, следующий всё равно соберётся поверх. Без этого каждое
    // нажатие в «Параметрах» стоило полной сборки окна 1120×588 вместе с
    // обоями под ним, в отладочной сборке дольше, чем стенд ждёт между
    // клавишами. Очередь росла, «Применить» доезжало через полминуты, и на
    // x86_64 сценарий `settings` выглядел зависшим — снимок регистров показал
    // процессор в `draw_background` при включённых прерываниях.
    //
    // Последнее событие очереди кадр собирает само, даже если ничего не
    // нарисовало: отложенное предыдущими иначе ждало бы полсекунды до
    // [`tick`]. Так бывает всякий раз — за нажатием едет его отпускание, а
    // отпускание окна не перерисовывает.
    let defer = crate::input::has_events();
    let since = crate::time::uptime_ns();
    let _waiting = InputWaiting;
    let mut attempt = 0;
    loop {
        let answer = with_desktop(|desktop| {
            desktop.set_deferred(defer);
            let answer = dispatch_on(desktop, event, &status);
            // A key of the keyboard bound for the shell while no window shows
            // it (no console window since 25.11, or it was closed): typed on
            // the bare desktop, it would run commands nobody sees. The serial
            // line (the harness, a cable) still types into the shell.
            let answer = answer.filter(|key| {
                key.mods.contains(crate::input::Modifiers::SERIAL) || desktop.terminal_app_of(active_session()).is_some()
            });
            desktop.set_deferred(false);
            if !defer {
                desktop.present();
            }
            answer
        });
        if let Some(answer) = answer {
            note_input_wait(crate::time::uptime_ns().saturating_sub(since));
            return answer;
        }
        // Графики нет вовсе — ждать нечего, событие идёт прямо в оболочку, как
        // и до появления стола.
        if !graphics() {
            return Some(event);
        }
        // Стол вынут из-под замка: кто-то собирает кадр. Ждём — см.
        // [`INPUT_TRIES`], — но только между попытками, а не после последней.
        // With Start open (24.11) a key is a letter of its search: it waits
        // for the desktop longer instead of landing in the window under Start
        // (Roman: Win, then typing — the letters went to the focused window).
        attempt += 1;
        // Ctrl+Shift+key (17.12) is the terminal window's own (new/close tab,
        // copy, paste, scroll): given to the shell it is a bare Ctrl+key of
        // the line editor and the shortcut is gone (CI: Ctrl+Shift+W right
        // after a tab printed its prompt never closed the tab).
        let window_key = event.mods.contains(Modifiers::CTRL) && event.mods.contains(Modifiers::SHIFT);
        let limit = if panel::start_open() || window_key { INPUT_TRIES * 8 } else { INPUT_TRIES };
        if attempt >= limit {
            break;
        }
        INPUT_WAITING.store(true, Ordering::Relaxed);
        crate::sched::sleep_ms(INPUT_PAUSE_MS);
    }
    // Не дождались. Событие всё-таки уходит оболочке: она есть всегда, а
    // потерять нажатие молча — худшее из возможного.
    if event.pressed {
        kprintln!(
            "  desktop     : busy for {} ms, key {:?} goes to the shell as is",
            crate::time::uptime_ns().saturating_sub(since) / 1_000_000,
            event.code
        );
    }
    Some(event)
}

/// Сколько раз ждать освободившийся стол, прежде чем отдать событие оболочке.
///
/// # Почему ждать вообще приходится
///
/// Потому что [`with_desktop`] отвечает `None` на **два разных** вопроса:
/// «графики нет» и «стол сейчас занят сборкой кадра». До фазы 47b разница не
/// проявлялась — фокус почти всегда был у оболочки, и «отдать оболочке»
/// случайно совпадало с правильным ответом.
///
/// С окнами программ совпадение кончилось. Монитор системы перерисовывает своё
/// окно раз в секунду, то есть стол занят заметную долю времени, и клавиша,
/// попавшая в этот промежуток, доставалась **не тому окну**: программа своих
/// событий не получала вовсе, а в командной строке появлялись буквы, которых
/// туда никто не набирал. В журнале это выглядело как `awinshow: waited 20011
/// ms, 0 event(s)` — буква `a`, отражённая эхом оболочки, приклеенная к строке
/// программы, которая так ничего и не дождалась.
///
/// Двести пятьдесят попыток по [`INPUT_PAUSE_MS`] — это полсекунды. Ста
/// миллисекунд, стоявших здесь сначала, не хватило: стол держат не только
/// сборкой кадра, но и **открытием окна** — выделить поверхность, нарисовать
/// украшения, переставить панель, вывести всё на экран, — а в отладочной сборке
/// это сотни миллисекунд. Щелчок, пришедшийся на такой момент, терялся.
const INPUT_TRIES: u32 = 250;

/// Пауза между попытками достучаться до стола.
const INPUT_PAUSE_MS: u64 = 2;

fn dispatch_on(desktop: &mut Compositor, event: KeyEvent, status: &Status) -> Option<KeyEvent> {
    // «Завершение работы» (24.11) takes no input.
    if desktop.ending() {
        return None;
    }
    // 12.12: the computer's own keyboard while a locked remote session runs
    // — the lock screen of its monitors, never the session.
    if event.mods.contains(Modifiers::CONSOLE) {
        if event.pressed {
            let outcome = desktop.console_key(event.code, keymap::char_for(event));
            console_outcome(desktop, outcome, status);
        }
        return None;
    }
    // The key that ends the screensaver or wakes the dark screen (22.11) is
    // not delivered, nor its release.
    let saver_up = desktop.saver_showing();
    if saver::swallow_key(desktop.blanked() || saver_up, event) {
        if saver_up {
            saver::end_on(desktop);
        }
        return None;
    }
    // Поле поиска «Пуска» телефона забирает клавиши раньше всех: пока оно в
    // фокусе, набранное — это запрос, а не команда оболочке под листом.
    if desktop.start_focused() {
        if event.pressed {
            match event.code {
                crate::input::KeyCode::Backspace => desktop.start_backspace(),
                crate::input::KeyCode::Escape => {
                    desktop.close_start();
                    kprintln!("  start       : closed");
                }
                crate::input::KeyCode::Enter => {
                    if let Some(target) = desktop.start_first() {
                        desktop.close_start();
                        launch_target(desktop, target);
                    }
                }
                _ => {
                    if let Some(ch) = keymap::char_for(event) {
                        desktop.start_type(ch);
                    }
                }
            }
            if let Some(sheet_query) = desktop.start_query() {
                kprintln!("  start       : query '{sheet_query}'");
            }
        }
        desktop.refresh_panel(status);
        return None;
    }
    // Экран блокировки (72h-4) забирает все клавиши. 30.11: but not the
    // serial line's - those are the shell's (`ui oobe skip` on a boot right
    // after a real installation, typed by the harness under the setup).
    if desktop.locked() && !event.mods.contains(Modifiers::SERIAL) {
        if event.pressed {
            let setup = desktop.in_setup();
            let outcome = desktop.lock_key(event.code, keymap::char_for(event));
            if outcome == lock::Outcome::Unlock {
                kprintln!("  desktop     : {}", if setup { "first-run setup done" } else { "unlocked" });
                desktop.refresh_panel(status);
            } else if desktop.locked() && !setup && event.code == KeyCode::Enter && outcome == lock::Outcome::Redraw {
                kprintln!("  desktop     : wrong password");
            }
        }
        return None;
    }
    // The administrator confirmation (04.12, `uac`) has the keyboard while it
    // is shown; the serial line stays the shell's.
    if desktop.confirming() && !event.mods.contains(Modifiers::SERIAL) {
        if event.pressed {
            desktop.uac_key(event.code, keymap::char_for(event));
        }
        META_ARMED.store(false, Ordering::Relaxed);
        return None;
    }
    // «Ножницы» (28.11): while the overlay is up every key is its own (Esc
    // cancels), the logo key's release opens no menu.
    if desktop.snipping() {
        if event.pressed {
            snip::key(desktop, event.code);
        }
        META_ARMED.store(false, Ordering::Relaxed);
        return None;
    }

    if event.pressed && !event.mods.contains(Modifiers::SERIAL) {
        mini_ui::caret::touch();
    }

    // 03.12: a fullscreen window that grabbed the keyboard (the RDP client,
    // `WIN_STYLE_GRAB_KEYS`) gets every key of the person — Win, Alt+Tab,
    // Alt+F4 and the layout switch too, as mstsc in full screen; the remote
    // computer acts on them. The serial line stays the shell's.
    if !event.mods.contains(Modifiers::SERIAL) {
        if let Some(app @ App::Program(..)) = desktop.focused_app() {
            if let Some(window) = desktop.find(app).filter(|window| window.grab_keys && window.raw_keys && window.fullscreen) {
                window.push_event(WinEvent { kind: WIN_RAWKEY, code: event.code.evdev(), x: i32::from(event.pressed), y: 0 });
                META_ARMED.store(false, Ordering::Relaxed);
                return None;
            }
        }
    }

    // Alt+Shift — раскладка, и раньше всего остального: сочетание из двух
    // модификаторов не значит ничего ни для меню, ни для окна, а трей обязан
    // показать новую раскладку в том же кадре.
    if keymap::observe(event) {
        desktop.refresh_panel(status);
        desktop.present();
        return None;
    }

    // The key field of «Доступные сети» (03.12) has the keyboard while it is
    // shown: the key, Enter — «Далее», Esc — «Отмена». The serial line stays
    // the shell's.
    if desktop.tray_pop_typing() && !event.mods.contains(Modifiers::SERIAL) {
        if event.pressed {
            let ch = keymap::char_for(event);
            let code = event.code;
            if desktop.with_tray_pop(|pop| pop.key(code, ch)) && matches!(code, KeyCode::Enter | KeyCode::Escape) {
                log_tray_spots(desktop);
            }
        }
        META_ARMED.store(false, Ordering::Relaxed);
        return None;
    }

    // Клавиша с логотипом — см. [`META_ARMED`]. Разбирается до отпусканий:
    // работает именно отпускание.
    if matches!(event.code, KeyCode::LeftMeta | KeyCode::RightMeta) {
        if event.pressed {
            META_ARMED.store(true, Ordering::Relaxed);
        } else if META_ARMED.swap(false, Ordering::Relaxed) {
            toggle_menu(desktop, status);
        }
        return None;
    }

    // Отпускания стол не использует: все его действия происходят по нажатию.
    // Пропускать их дальше всё равно нужно — редактор строки различает нажатие
    // и отпускание сам, и молчаливая потеря половины событий однажды вылезет.
    if !event.pressed {
        return route(desktop, event, status);
    }
    META_ARMED.store(false, Ordering::Relaxed);

    // «Ножницы» (28.11), as in Windows: Win+Shift+S - the overlay (rectangle,
    // window, screen, free form); PrtScr - the whole desktop, Alt+PrtScr -
    // the active window, Win+PrtScr - the whole desktop to a file. Before
    // menus and windows: a snip of an open menu is a snip of the menu.
    if event.code == KeyCode::S && event.mods.contains(Modifiers::META) && event.mods.contains(Modifiers::SHIFT) {
        snip::begin(desktop);
        return None;
    }
    if event.code == KeyCode::PrintScreen {
        snip::print_screen(desktop, event.mods.contains(Modifiers::ALT), event.mods.contains(Modifiers::META));
        return None;
    }

    // Имя значка правят на месте: пока поле открыто, клавиатура — его.
    if desktop.icon_editing().is_some() {
        let ctrl = event.mods.contains(Modifiers::CTRL);
        match desktop.icon_edit_key(event.code, keymap::char_for(event), ctrl) {
            icons::EditReply::Commit(name) => finish_icon_edit(desktop, Some(name)),
            icons::EditReply::Cancel => finish_icon_edit(desktop, None),
            icons::EditReply::Changed | icons::EditReply::Ignored => {}
        }
        desktop.present();
        return None;
    }
    // F2 — переименовать выделенный значок, если последний щелчок был по
    // столу: иначе F2 принадлежит окну (у `mc` это меню).
    if event.code == KeyCode::F2 && DESK_FOCUS.load(Ordering::Relaxed) {
        if let Some(index) = desktop.icon_selection() {
            if matches!(desktop.icon_kind(index), Some(icons::Kind::Folder | icons::Kind::File)) || selected_special(desktop).is_some() {
                desktop.start_icon_edit(index);
                kprintln!("  desktop     : naming '{}'", desktop.icon_label(index).unwrap_or_default());
                desktop.present();
                return None;
            }
        }
    }
    // Ctrl+C / Ctrl+X / Ctrl+V на столе (24.11): значки — в буфер обмена
    // системы, файлы из него — в каталог стола.
    if DESK_FOCUS.load(Ordering::Relaxed)
        && event.mods.contains(Modifiers::CTRL)
        && !event.mods.contains(Modifiers::SHIFT)
        && !event.mods.contains(Modifiers::ALT)
        && !desktop.context_open()
        && !desktop.menu_open()
        && matches!(event.code, KeyCode::C | KeyCode::X | KeyCode::V)
    {
        if event.code == KeyCode::V {
            desktop_paste();
        } else {
            desktop_to_clipboard(desktop, event.code == KeyCode::X);
        }
        return None;
    }
    // Delete на столе (24.11, Роман: «неизвестный файл не удалить») — меню
    // подписывало «Удалить  Del», а клавиши стол не знал.
    if event.code == KeyCode::Delete
        && DESK_FOCUS.load(Ordering::Relaxed)
        && !event.mods.contains(Modifiers::CTRL)
        && !event.mods.contains(Modifiers::ALT)
        && !desktop.context_open()
        && !desktop.menu_open()
        && desktop_delete_key(desktop, event.mods.contains(Modifiers::SHIFT))
    {
        desktop.present();
        return None;
    }

    // Ctrl+Shift+Esc - диспетчер задач откуда угодно, как в Windows (20.11):
    // открытый поднимается, а не открывается второй.
    if event.code == KeyCode::Escape && event.mods.contains(Modifiers::CTRL) && event.mods.contains(Modifiers::SHIFT) {
        open_task_manager(desktop);
        desktop.refresh_panel(status);
        desktop.present();
        return None;
    }

    // Win+Пробел — второе сочетание раскладки, то, к которому привыкли в
    // Windows 8 и позже. Alt+Shift выше — то, к которому привыкли раньше.
    if event.code == KeyCode::Space && event.mods.contains(Modifiers::META) {
        keymap::toggle_layout();
        desktop.refresh_panel(status);
        desktop.present();
        return None;
    }

    // Меню стола выше меню запуска и выше сочетаний оконного менеджера: пока в
    // нём набирают имя, Ctrl+W и Tab означают буквы этого имени, а не действия
    // над окнами.
    if desktop.context_open() {
        if handle_context_key(desktop, event, status) {
            return None;
        }
    }

    if desktop.menu_open() {
        // A program chosen with the keyboard opens on Start's monitor.
        if event.pressed && event.code == KeyCode::Enter {
            if let Some((x, y)) = desktop.menu_point() {
                origin::note_click(x, y);
            }
        }
        handle_menu(desktop, event, status);
        return None;
    }

    // Esc closes a tray popup and the notification centre (23.12).
    if event.code == KeyCode::Escape && !event.mods.contains(Modifiers::SERIAL) && desktop.tray_pop_kind().is_some() {
        desktop.close_tray_pop();
        kprintln!("  desktop     : tray popup closed");
        desktop.refresh_panel(status);
        desktop.present();
        return None;
    }

    // Snap Assist (29.11): Esc closes the offer, as in Windows.
    if event.pressed && event.code == KeyCode::Escape && desktop.snap_assist_open() {
        desktop.close_snap_assist();
        desktop.present();
        return None;
    }

    match event.code {
        // F1 — то же, что кнопка «FreeOS» на панели и клавиша с логотипом.
        // Продублирована не для удобства: Meta доходит не с каждой клавиатуры и
        // не через каждый эмулятор, а стол без меню — это набор окон.
        KeyCode::F1 => {
            toggle_menu(desktop, status);
            return None;
        }
        // Ctrl+Shift+Esc — диспетчер задач, как в Windows (20.11).
        KeyCode::Escape if event.mods.contains(Modifiers::CTRL) && event.mods.contains(Modifiers::SHIFT) => {
            run_choice(desktop, panel::Choice::Program("taskmgr", ""));
            desktop.refresh_panel(status);
            return None;
        }
        // Win+Alt+R — start/stop the screen recording, like the Game Bar
        // (22.11): a running capture is asked to stop, otherwise
        // `/bin/screenrec --record` starts with the saved settings.
        KeyCode::R if event.mods.contains(Modifiers::META) && event.mods.contains(Modifiers::ALT) => {
            // A program's screen source (OBS, 24.11) is not a recording.
            if capture::recording() {
                capture::request_stop();
            } else {
                run_choice(desktop, panel::Choice::Program("screenrec", "--record"));
            }
            desktop.refresh_panel(status);
            return None;
        }
        // Win+R — «Выполнить», как в Windows (фаза П1, 20.11): /bin/run.
        KeyCode::R if event.mods.contains(Modifiers::META) => {
            note_keyboard_origin(desktop);
            run_choice(desktop, panel::Choice::Program("run", ""));
            desktop.refresh_panel(status);
            return None;
        }
        // Win+X — меню опытного пользователя, как в Windows (П3, 20.11):
        // окно `/bin/admin --winx` у кнопки «Пуск».
        KeyCode::X if event.mods.contains(Modifiers::META) => {
            note_keyboard_origin(desktop);
            run_choice(desktop, panel::Choice::Program("admin", "--winx"));
            desktop.refresh_panel(status);
            return None;
        }
        // Win+L — заблокировать, как в Windows (72h-4).
        KeyCode::L if event.mods.contains(Modifiers::META) => {
            desktop.lock_screen();
            kprintln!("  desktop     : locked");
            return None;
        }
        // Alt+Tab по кругу поднимает окна. До фазы N7h это делал голый Tab, и
        // окну программы он не доставался вовсе: форма WinForms не могла
        // перейти от поля к кнопке — первое, что пробует человек, пришедший из
        // Windows. Там окна переключает Alt+Tab, и здесь теперь так же, а Tab
        // без Alt идёт окну, как любая другая клавиша.
        KeyCode::Tab if event.mods.contains(Modifiers::ALT) => {
            desktop.focus_next();
            log_focus(desktop);
            desktop.refresh_panel(status);
            desktop.present();
            return None;
        }
        // Alt+F4, как в Windows. До терминала T1 это был Ctrl+W, и окну он не
        // доставался: в терминале Ctrl+W стирает слово, в Chromium закрывает
        // вкладку, а стол закрывал им всё окно.
        KeyCode::F4 if event.mods.contains(Modifiers::ALT) => {
            // Окно программы закрывает сама программа, и Alt+F4 для неё —
            // такая же просьба, как крестик. Иначе сочетание отнимало бы у неё
            // и окно, и возможность спросить «сохранить?».
            let focused = desktop.focused_app();
            // Имя берётся до всякого закрытия — по той же причине, что и у
            // крестика: у окна программы оно живёт в самом окне.
            let name = focused.map(|app| name_of(desktop, app));
            if focused.is_some_and(|app| request_close(desktop, app)) {
                if let Some(name) = &name {
                    kprintln!("  desktop     : close requested of '{name}'");
                }
            } else if desktop.close_focused().is_some() {
                if let Some(name) = &name {
                    kprintln!("  desktop     : closed '{name}'");
                }
            }
            log_focus(desktop);
            desktop.refresh_panel(status);
            desktop.present();
            return None;
        }
        // Win+стрелки двигают окно (до T1 — Ctrl+стрелки: в терминале и
        // Chromium это переходы по словам).
        KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
            if event.mods.contains(Modifiers::META) =>
        {
            let (dx, dy) = match event.code {
                KeyCode::Left => (-MOVE_STEP, 0),
                KeyCode::Right => (MOVE_STEP, 0),
                KeyCode::Up => (0, -MOVE_STEP),
                _ => (0, MOVE_STEP),
            };
            desktop.move_focused(dx, dy);
            desktop.present();
            return None;
        }
        _ => {}
    }

    route(desktop, event, status)
}

/// Разобрать отчёт мыши.
///
/// Отдельный вход, а не общий с клавиатурой, потому что событие принципиально
/// другое: у клавиши есть код и адресат — активное окно, у указателя есть место
/// на экране, и адресата он выбирает сам, попадая в него. Общая точка входа
/// заставила бы одну из двух моделей притворяться другой.
pub fn dispatch_pointer(event: PointerEvent) {
    let status = status_now();
    // Ждут **все** события указателя, а не только нажатия, и это выяснилось
    // дорого. Казалось, что потерянное движение ничего не стоит: следующее
    // придёт через миллисекунды. На деле движения складываются — курсор ведут
    // приращениями, — и потерянное означает, что указатель не доехал. Щелчок
    // после этого приходит исправно, но мимо: в журнале это выглядит как
    // «не нажалась кнопка меню», а не как «потерялось движение мыши».
    let tries = INPUT_TRIES;
    let since = crate::time::uptime_ns();
    let _waiting = InputWaiting;

    for attempt in 0..tries {
        if with_desktop(|desktop| pointer_on(desktop, event, &status)).is_some() {
            note_input_wait(crate::time::uptime_ns().saturating_sub(since));
            return;
        }
        if !graphics() {
            return;
        }
        // Спим только между попытками, а не после последней. Разница
        // выглядит придиркой и стоила красного прогона: у движений попытка
        // одна, и сон в конце тела означал две миллисекунды сна на **каждое**
        // потерянное движение. У мыши их поток, задача ввода отставала — и
        // команда, набранная в серийную линию, терялась целиком, потому что
        // читает эту линию та же задача.
        if attempt + 1 < tries {
            INPUT_WAITING.store(true, Ordering::Relaxed);
            crate::sched::sleep_ms(INPUT_PAUSE_MS);
        }
    }
}

/// G3: raw mouse motion to the Wayland window that has the pointer: the
/// window of the active constraint, else the window holding the capture
/// (a button is down), else the one under the pointer. Only Wayland windows
/// ([`Window::raw_keys`]) understand [`WIN_RELMOTION`].
fn send_relative(desktop: &mut Compositor, (dx, dy): (i32, i32)) {
    let target = match desktop.active_constraint() {
        Some((app, _)) => Some(app),
        None => match desktop.captured() {
            Some((app, _)) => Some(app),
            None => {
                let (x, y) = desktop.pointer_position();
                desktop.program_under(x, y).map(|(app, _, _)| app)
            }
        },
    };
    if let Some(window) = target.and_then(|app| desktop.find(app)).filter(|window| window.raw_keys) {
        window.push_relative(dx, dy);
    }
}

/// Код средней кнопки в [`WIN_POINTER`] и [`WIN_RELEASE`] (20.11) — третий
/// бит маски кнопок, как у [`WIN_MOVE`]: 1 левая, 2 правая, 4 средняя.
const MIDDLE_BUTTON: u32 = 4;

/// Среднюю кнопку нажали (20.11): окну программы под указателем — нажатие с
/// кодом [`MIDDLE_BUTTON`] и захват до отпускания. Окно не поднимается и
/// фокус не меняется: вкладка, открытая средней кнопкой, открывается фоном.
/// Над окнами стола, панелью и меню средняя кнопка ничего не делает.
fn press_middle(desktop: &mut Compositor, x: i32, y: i32) {
    if desktop.menu_open() || desktop.context_open() || desktop.dragging().is_some() || desktop.captured().is_some() {
        return;
    }
    let Some((app, local_x, local_y)) = desktop.program_under(x, y) else {
        return;
    };
    let Some(window) = desktop.find(app) else {
        return;
    };
    window.push_event(WinEvent { kind: WIN_POINTER, code: MIDDLE_BUTTON, x: local_x, y: local_y });
    desktop.capture(app, MIDDLE_BUTTON);
    kprintln!("  desktop     : middle click at {local_x},{local_y} of '{}'", name_of(desktop, app));
}

/// Кнопку `button` (1 левая, 2 правая, 4 средняя) отпустили в точке `x, y` экрана.
///
/// Отпускание достаётся окну, над которым кнопку **нажали** (фаза 62b), и точка
/// тогда бывает за краем его поверхности. Когда отпущены все кнопки, захват
/// кончается, и окну под указателем говорится, что оно теперь его, — а
/// захватившему, если указатель ушёл, что ушёл: пока держали кнопку, ни того,
/// ни другого оно не слышало.
fn release_pointer(desktop: &mut Compositor, x: i32, y: i32, button: u32, status: &Status) {
    // A program's drag ends (27.11): its ghost goes, a release on the
    // desktop is remembered for `CLIP_DROP` - before the window hears it.
    if button == 1 && desktop.captured().is_some() {
        dragdrop::released(desktop, x, y);
    }
    let Some(app) = desktop.release_capture(button) else {
        return;
    };
    if let Some((local_x, local_y)) = desktop.program_point(app, x, y) {
        if let Some(window) = desktop.find(app) {
            window.push_event(WinEvent { kind: WIN_RELEASE, code: button, x: local_x, y: local_y });
        }
    }
    if desktop.captured().is_none() {
        // Прежнее окно под указателем — то, что захватило: над ним нажимали.
        desktop.set_hovered(Some(app));
        hover(desktop, x, y, Buttons::NONE, status);
    }
}

/// Сказать окну программы, что над его содержимым ходит указатель (фаза N7h).
///
/// Окну под указателем, а не окну в фокусе: подсказка у кнопки неактивного окна
/// всплывает и в Windows. Пока тащат окно или открыто меню стола, указатель
/// принадлежит им, и программе не достаётся ничего — иначе подсказка всплывала
/// бы под открытым меню запуска.
fn hover(desktop: &mut Compositor, x: i32, y: i32, buttons: Buttons, status: &Status) {
    // The scroll bar of the settings window grows under the pointer (11.12).
    if desktop.find(App::Settings).is_some() {
        let over = !desktop.menu_open() && !desktop.context_open() && desktop.window_under(x, y) == Some(App::Settings);
        let (hx, hy) = if over { (x, y) } else { (i32::MIN / 2, i32::MIN / 2) };
        if desktop.find(App::Settings).is_some_and(|window| window.settings_hover(hx, hy)) {
            desktop.present();
        }
    }
    let mut mask = 0;
    if buttons.contains(Buttons::LEFT) {
        mask |= 1;
    }
    if buttons.contains(Buttons::RIGHT) {
        mask |= 2;
    }
    // Кнопку нажали над окном программы и держат: указатель принадлежит ему,
    // где бы ни был (фаза 62b, `user_abi::WIN_RELEASE`). Окно под указателем
    // в это время ничего не узнаёт — ни движения, ни ухода: так ведёт себя
    // захват и у Windows, и у X11.
    if let Some((app, _)) = desktop.captured() {
        if let Some((local_x, local_y)) = desktop.program_point(app, x, y) {
            if let Some(window) = desktop.find(app) {
                window.push_move(WinEvent { kind: WIN_MOVE, code: mask, x: local_x, y: local_y });
            }
        }
        return;
    }
    // Автоскрытие панели: край экрана выдвигает её, уход — прячет (20.11).
    desktop.taskbar_pointer(x, y);
    if desktop.menu_open() && !desktop.context_open() {
        // Строку «Пуска» тащат (21.11) — подсветка цели и подсказка.
        let dragged = buttons.contains(Buttons::LEFT) && desktop.menu_mut().is_some_and(|menu| menu.drag(x, y));
        if dragged || desktop.menu_mut().is_some_and(|menu| !menu.dragging() && menu.hover(x, y)) {
            desktop.present();
        }
    }
    if desktop.context_open() {
        hover_context(desktop, x, y, status);
    } else if desktop.thumbs_open() {
        hover_thumbs(desktop, x, y, status);
    } else {
        hover_button(desktop, x, y, status);
    }
    // Кнопки заголовка подсвечиваются под указателем, пока его не держат
    // меню и перетаскивание.
    if desktop.dragging().is_none() && !desktop.menu_open() && !desktop.context_open() {
        desktop.hover_title(x, y);
    } else {
        desktop.hover_title(-1, -1);
    }
    // Макеты прилипания от кнопки «Развернуть» (20.11): подсветка зоны,
    // уход с плашки и кнопки — закрыть.
    if desktop.dragging().is_none() {
        desktop.snap_layouts_hover(x, y);
        desktop.snap_assist_hover(x, y);
    }
    // Форма курсора (72c): растяжка у уголка и пока тянут, текст над
    // терминалом, иначе стрелка.
    // 29.11: the lock screen and the first-run setup cover the windows - an
    // arrow, and the windows under them get no pointer moves.
    let shape = if desktop.locked() {
        pointer::Shape::Arrow
    } else if desktop.resizing() {
        resize_shape(desktop.resize_edges())
    } else if desktop.dragging().is_some() || desktop.menu_open() || desktop.context_open() {
        pointer::Shape::Arrow
    } else {
        match desktop.window_at(x, y) {
            Some((_, Hit::Resize(edges))) => resize_shape(edges),
            Some((index, Hit::Body)) if desktop.app_at(index).is_some_and(App::is_terminal) => pointer::Shape::Text,
            // Окно программы выбирает форму само (SYS_WINCURSOR): рука над
            // ссылкой браузера, текст над полем.
            Some((index, Hit::Body)) => match desktop.app_at(index) {
                Some(app @ App::Program(..)) => desktop.find(app).and_then(|w| w.program_cursor()).unwrap_or(pointer::Shape::Arrow),
                _ => pointer::Shape::Arrow,
            },
            _ => pointer::Shape::Arrow,
        }
    };
    desktop.set_pointer_shape(shape);
    let busy = desktop.locked() || desktop.dragging().is_some() || desktop.menu_open() || desktop.context_open();
    let under = if busy { None } else { desktop.program_under(x, y) };
    let now = under.map(|(app, _, _)| app);
    if let Some(was) = desktop.hovered().filter(|was| Some(*was) != now) {
        if let Some(window) = desktop.find(was) {
            window.push_event(WinEvent { kind: WIN_LEAVE, code: 0, x: 0, y: 0 });
        }
    }
    desktop.set_hovered(now);
    if let Some((app, local_x, local_y)) = under {
        if let Some(window) = desktop.find(app) {
            window.push_move(WinEvent { kind: WIN_MOVE, code: mask, x: local_x, y: local_y });
        }
    }
}

/// Курсор для краёв окна, за которые тянут.
fn resize_shape(edges: u8) -> pointer::Shape {
    use window::{EDGE_BOTTOM, EDGE_LEFT, EDGE_RIGHT, EDGE_TOP};
    let horizontal = edges & (EDGE_LEFT | EDGE_RIGHT) != 0;
    let vertical = edges & (EDGE_TOP | EDGE_BOTTOM) != 0;
    match (horizontal, vertical) {
        (true, false) => pointer::Shape::ResizeEw,
        (false, true) => pointer::Shape::ResizeNs,
        _ if edges & EDGE_LEFT != 0 && edges & EDGE_TOP != 0 => pointer::Shape::ResizeNwse,
        _ if edges & EDGE_RIGHT != 0 && edges & EDGE_BOTTOM != 0 => pointer::Shape::ResizeNwse,
        _ => pointer::Shape::ResizeNesw,
    }
}

/// Колесо мыши — окну программы под указателем, а пока кнопка, нажатая над
/// окном, держится, — ему (фаза 68c, `user_abi::WIN_WHEEL`). Окнам стола
/// колесо пока ничего не делает.
fn wheel(desktop: &mut Compositor, x: i32, y: i32, clicks: i32) {
    // The Wi-Fi flyout's list (03.12) scrolls under the pointer.
    if desktop.tray_pop_contains(x, y) {
        if desktop.with_tray_pop(|pop| pop.wheel(clicks)) {
            log_tray_spots(desktop);
            desktop.present();
        }
        return;
    }
    // Открытый «Пуск» прокручивает колонку под указателем (20.11).
    if desktop.menu_open() && !desktop.context_open() {
        if desktop.menu_mut().is_some_and(|menu| menu.wheel(x, y, clicks)) {
            desktop.present();
        }
        return;
    }
    let target = if let Some((app, _)) = desktop.captured() {
        Some(app)
    } else if desktop.dragging().is_some() || desktop.menu_open() || desktop.context_open() {
        None
    } else {
        // Окно, ждущее ответа модального окна (20.11), колесо не крутит.
        desktop.program_under(x, y).map(|(app, _, _)| app).filter(|app| !desktop.has_modal(*app))
    };
    if let Some(window) = target.and_then(|app| desktop.find(app)) {
        // code — the held modifiers (`WIN_MOD_*`, 29.11): Ctrl+wheel switches
        // the views of «Файлы» as in Windows Explorer.
        let mods = program_mods(crate::input::modifiers()) as u32;
        window.push_event(WinEvent { kind: WIN_WHEEL, code: mods, x: clicks, y: 0 });
        return;
    }
    // Ctrl+wheel over the bare desktop (29.11, Roman, as in Windows): the
    // size of the desktop icons, kept in the settings.
    if target.is_none()
        && desktop.dragging().is_none()
        && !desktop.menu_open()
        && !desktop.context_open()
        && desktop.window_under(x, y).is_none()
        && crate::input::modifiers().contains(Modifiers::CTRL)
    {
        desktop.step_icon_size(clicks.signum());
        desktop.present();
        return;
    }
    // Окно ядра под указателем — «Параметры» прокручиваются (фаза 69b).
    if target.is_none() && desktop.dragging().is_none() && !desktop.menu_open() && !desktop.context_open() {
        let moved = desktop.window_under(x, y).and_then(|app| desktop.find(app)).is_some_and(|window| {
            let moved = window.wheel(clicks);
            if moved && window.app.is_terminal() {
                log_terminal_view(window);
            }
            moved
        });
        if moved {
            desktop.present();
        }
    }
}

/// Левую кнопку, нажатую на столе, ведут: несут значки или тянут рамку.
fn icon_gesture_to(desktop: &mut Compositor, x: i32, y: i32) {
    let hold = *ICON_HOLD.lock();
    if let Some(state) = hold {
        if state.lifted {
            desktop.lift_icons(x - state.x0, y - state.y0);
        } else if (x - state.x0).abs() + (y - state.y0).abs() > ICON_HOLD_SLOP {
            // Палец поехал раньше срока — смахивание, а не нажатие.
            *ICON_HOLD.lock() = None;
        }
        return;
    }
    let mut gesture = ICON_GESTURE.lock();
    match gesture.as_mut() {
        Some(IconGesture::Carry { x0, y0, moved }) => {
            if !*moved && (x - *x0).abs() + (y - *y0).abs() < CARRY_THRESHOLD {
                return;
            }
            *moved = true;
            let (dx, dy) = (x - *x0, y - *y0);
            drop(gesture);
            desktop.lift_icons(dx, dy);
        }
        Some(IconGesture::Band { x0, y0, keep }) => {
            let band = Rect::new(
                (*x0).min(x),
                (*y0).min(y),
                (x - *x0).unsigned_abs().max(1),
                (y - *y0).unsigned_abs().max(1),
            );
            let keep = core::mem::take(keep);
            desktop.icon_band(Some(band), &keep);
            if let Some(IconGesture::Band { keep: slot, .. }) = gesture.as_mut() {
                *slot = keep;
            }
        }
        None => {}
    }
}

/// Левую кнопку отпустили: положить значки по сетке или убрать рамку.
fn icon_gesture_end(desktop: &mut Compositor, x: i32, y: i32) {
    if let Some(state) = ICON_HOLD.lock().take() {
        if state.lifted {
            if !icons_to_window(desktop, x, y) {
                desktop.drop_icons();
            }
        } else {
            open_icon(desktop, state.index);
        }
        return;
    }
    let Some(gesture) = ICON_GESTURE.lock().take() else {
        return;
    };
    match gesture {
        IconGesture::Carry { moved: true, .. } => {
            if !icons_to_window(desktop, x, y) {
                desktop.drop_icons();
                log_icon_spots(desktop);
            }
            // Перенос — не щелчок: следующий щелчок не должен стать вторым
            // щелчком двойного.
            ICON_CLICKS.lock().reset();
        }
        IconGesture::Carry { .. } => {}
        IconGesture::Band { .. } => {
            desktop.icon_band(None, &[]);
            let marked = desktop.marked_icons().len();
            if marked > 0 {
                kprintln!("  desktop     : {marked} icon(s) selected by the frame");
            }
        }
    }
}

/// Carried desktop icons released over a program window (27.11, ROADMAP:
/// "desktop icons cannot be dropped into Files"): they stay in their cells,
/// and the window under the pointer takes their files (`CLIP_TAKE`) - Files
/// moves or copies them into the folder under the pointer by the Windows
/// rule (the same volume moves, Ctrl copies, Shift moves). `false` - not
/// over a program window: lay them on the grid.
fn icons_to_window(desktop: &mut Compositor, x: i32, y: i32) -> bool {
    // Over a terminal window (14.12, ROADMAP 14.12 row 26): the icons stay,
    // their full paths are typed into its line.
    if dragdrop::focus_terminal_at(desktop, x, y) {
        let paths: alloc::vec::Vec<alloc::string::String> = desktop
            .marked_icons()
            .into_iter()
            .filter(|index| matches!(desktop.icon_kind(*index), Some(icons::Kind::File | icons::Kind::Folder)))
            .filter_map(|index| desktop.icon_path(index))
            .collect();
        desktop.cancel_icon_lift();
        kprintln!("  desktop     : {} icon(s) dropped on the terminal", paths.len());
        dragdrop::type_paths(&paths);
        log_focus(desktop);
        return true;
    }
    let Some((app, local_x, local_y)) = desktop.program_under(x, y) else {
        return false;
    };
    // Files and folders of the desktop only: a program shortcut keeps its
    // command in the same `path` field.
    let paths: alloc::vec::Vec<alloc::string::String> = desktop
        .marked_icons()
        .into_iter()
        .filter(|index| matches!(desktop.icon_kind(*index), Some(icons::Kind::File | icons::Kind::Folder)))
        .filter_map(|index| desktop.icon_path(index))
        .collect();
    desktop.cancel_icon_lift();
    if paths.is_empty() {
        kprintln!("  desktop     : icons released over a window, nothing to hand (no files)");
        return true;
    }
    // 23.12: a window of a Linux program (Chromium) - a Wayland drag.
    #[cfg(target_arch = "x86_64")]
    if let Some((task, slot, lx, ly)) = dragdrop::linux_window_at(desktop, x, y) {
        crate::linux::wayland::drop_files(task, slot, lx, ly, &paths);
        log_focus(desktop);
        return true;
    }
    let mods = crate::input::modifiers();
    let mode = if mods.contains(Modifiers::CTRL) {
        'c'
    } else if mods.contains(Modifiers::SHIFT) {
        'M'
    } else {
        'm'
    };
    dragdrop::hand_off(&paths, mode);
    kprintln!("  desktop     : {} icon(s) dropped on a program window (mode {mode})", paths.len());
    // The window hears the pointer at once (it may not move after the
    // release) and asks for the things.
    if let Some(window) = desktop.find(app) {
        window.push_move(WinEvent { kind: WIN_MOVE, code: 0, x: local_x, y: local_y });
    }
    desktop.set_hovered(Some(app));
    true
}

/// Касание, разбудившее экран: до отпускания пальца оно только будит — как на
/// смартфоне, тап по тёмному экрану не нажимает то, что под ним.
static WAKE_TOUCH: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Экран разбудил ввод (не кнопка питания): касание, что сейчас идёт,
/// проглотить до отпускания.
pub fn swallow_wake_touch() {
    WAKE_TOUCH.store(true, core::sync::atomic::Ordering::Relaxed);
}

fn pointer_on(desktop: &mut Compositor, event: PointerEvent, status: &Status) {
    // «Завершение работы» (24.11) takes no input.
    if desktop.ending() {
        return;
    }
    // 12.12: the computer's own pointer while a locked remote session runs.
    if event.console {
        let outcome = desktop.console_pointer(event);
        console_outcome(desktop, outcome, status);
        return;
    }
    // A program asked for (or took away) its drag ghost (27.11).
    dragdrop::apply(desktop);
    // The screensaver (22.11) ends on the first motion or click, which goes
    // no further.
    let saver_up = desktop.saver_showing();
    if saver_up {
        saver::end_on(desktop);
    }
    if desktop.blanked() || saver_up {
        WAKE_TOUCH.store(true, core::sync::atomic::Ordering::Relaxed);
    }
    if WAKE_TOUCH.load(core::sync::atomic::Ordering::Relaxed) {
        if !event.buttons.contains(Buttons::LEFT) {
            WAKE_TOUCH.store(false, core::sync::atomic::Ordering::Relaxed);
        }
        if let Some((x, y)) = event.absolute {
            desktop.move_pointer_to(x, y);
        }
        return;
    }
    // На сколько сдвинулся курсор. У мыши это приехало в отчёте, у планшета
    // приходится вычесть одно положение из другого: устройство сообщило точку,
    // а окно можно тащить только на разницу.
    // G3 (21.11): a game may lock the pointer (it stays and hides) or confine
    // it to its window; the raw motion goes to it as relative motion either
    // way (`zwp_relative_pointer_v1`), without our pointer acceleration.
    let mut relative = (0, 0);
    let (dx, dy) = match event.absolute {
        Some((x, y)) => {
            relative = desktop.tablet_step(x, y);
            match desktop.constrain_motion(relative.0, relative.1) {
                None => desktop.move_pointer_to(x, y),
                Some((mx, my)) => {
                    if mx != 0 || my != 0 {
                        desktop.move_pointer(mx, my);
                    }
                    (mx, my)
                }
            }
        }
        None if event.dx != 0 || event.dy != 0 => {
            relative = (event.dx, event.dy);
            let (mx, my) = desktop.constrain_motion(event.dx, event.dy).unwrap_or((event.dx, event.dy));
            // A dragged window stops at the edge between monitors (29.11).
            let (mx, my) = desktop.edge_resist(mx, my);
            if mx != 0 || my != 0 {
                desktop.move_pointer(mx, my);
            }
            (mx, my)
        }
        None => (0, 0),
    };
    // «Ножницы» (28.11): the overlay takes the pointer.
    if desktop.snipping() {
        let (x, y) = desktop.pointer_position();
        snip::pointer(desktop, x, y, event.buttons.contains(Buttons::LEFT));
        return;
    }
    if relative != (0, 0) {
        send_relative(desktop, relative);
    }
    // A click is where a launch comes from (25.11, `origin`): a double-click
    // on the right monitor opens the program there.
    if event.buttons.contains(Buttons::LEFT) || event.buttons.contains(Buttons::RIGHT) {
        let (x, y) = desktop.pointer_position();
        origin::note_click(x, y);
    }

    if dx != 0 || dy != 0 {
        // Перетаскивание — это движение окна вслед за указателем на то же
        // приращение. Запоминать смещение точки захвата не нужно: приращения
        // складываются сами, а окно, упёршееся в край экрана, отстаёт от
        // курсора ровно на столько, на сколько его не пустили.
        if desktop.dragging().is_some() && event.buttons.contains(Buttons::LEFT) {
            desktop.drag_by(dx, dy);
        }
    }

    let (x, y) = desktop.pointer_position();
    if (dx != 0 || dy != 0) && event.buttons.contains(Buttons::LEFT) {
        // Монитор в «Параметрах → Дисплей» тянут мышью: он едет за ней и
        // прилипает к краю соседнего.
        if let Some(window) = desktop.find(App::Settings).filter(|w| w.settings_dragging()) {
            if window.settings_drag(x, y) {
                // Ползунок размера Dock (20.11): Dock пересобирается живьём.
                desktop.refresh_panel(status);
                desktop.present();
            }
        }
        // Палец ведут по экранной клавиатуре: путь копится до отпускания.
        desktop.keyboard_stroke_to(x, y);
    }
    if (dx != 0 || dy != 0) && event.buttons.contains(Buttons::LEFT) {
        // Палец ведут по полоске жеста — запомнить, где он и когда сдвинулся.
        if let Some(swipe) = SWIPE.lock().as_mut() {
            swipe.move_to(x, y, crate::time::uptime_ms());
        }
        icon_gesture_to(desktop, x, y);
        if VOLUME_DRAG.load(Ordering::Relaxed) {
            drag_volume(desktop, x, status);
        }
        // The scroll bar of the notification centre (23.12).
        if NOTE_BAR_DRAG.load(Ordering::Relaxed) {
            desktop.with_tray_pop(|pop| pop.center.drag_bar(x - pop.rect.x, y - pop.rect.y));
        }
        // Палец ведут по окну ядра — прокрутить его содержимое за пальцем.
        let dragged = *CONTENT_DRAG.lock();
        if let Some((app, last)) = dragged {
            if y != last {
                *CONTENT_DRAG.lock() = Some((app, y));
                if desktop.find(app).is_some_and(|window| window.drag_scroll(y - last)) {
                    desktop.present();
                }
            }
        }
        // Палец, начавший с строки состояния, тянут вниз — выдвинуть шторку.
        let pull = SHADE_PULL.load(Ordering::Relaxed);
        if pull != 0 && y - (pull - 1) > mini_ui::paint::Ctx::scaled(desktop.scale()).px(40) as i32 {
            SHADE_PULL.store(0, Ordering::Relaxed);
            if !desktop.shade_open() && desktop.toggle_shade() == Some(true) {
                kprintln!("  desktop     : shade pulled down");
                desktop.present();
            }
        }
        // Полоса звука в шторке телефона тянется так же (03.11).
        if SHADE_VOLUME_DRAG.load(Ordering::Relaxed) {
            if let Some(percent) = desktop.shade_volume_at(x) {
                if percent != crate::sound::volume() {
                    crate::sound::set_volume(percent);
                    desktop.refresh_shade();
                    desktop.present();
                }
            }
        }
    }
    // Snap Assist closes on the right or middle button (29.11); the left
    // one is weighed in `press` - it may hit a card.
    if (event.pressed(Buttons::RIGHT) || event.pressed(Buttons::MIDDLE)) && desktop.snap_assist_open() {
        desktop.close_snap_assist();
        desktop.present();
    }
    if dx != 0 || dy != 0 {
        hover(desktop, x, y, event.buttons, status);
        if event.buttons.contains(Buttons::LEFT) && SELECTING.load(Ordering::Relaxed) {
            *SELECT_POINT.lock() = (x, y);
            if let Some(window) = desktop.front_terminal().and_then(|app| desktop.find(app)) {
                window.term_select_to(x, y);
                // За краем текста вид едет сам (14.12), см. `select_scroll_tick`.
                SELECT_EDGE.store(window.term_beyond(y) != 0, Ordering::Relaxed);
            }
        }
        if event.buttons.contains(Buttons::LEFT) {
            drag_tab(desktop, x, y);
        }
    }
    if event.wheel != 0 {
        wheel(desktop, x, y, event.wheel);
        // Колесо во время выделения (14.12): вид уехал — выделение тянется
        // до строки, что теперь под указателем.
        if event.buttons.contains(Buttons::LEFT) && SELECTING.load(Ordering::Relaxed) {
            if let Some(window) = desktop.front_terminal().and_then(|app| desktop.find(app)) {
                window.term_select_to(x, y);
                desktop.present();
            }
        }
    }

    if event.pressed(Buttons::LEFT) || event.pressed(Buttons::RIGHT) || event.pressed(Buttons::MIDDLE) {
        close_transients(desktop, x, y);
    }
    if event.pressed(Buttons::LEFT) {
        press(desktop, x, y, status, event.at_ms);
    }
    // Правая кнопка: меню стола там, где щёлкнули. Пока оно открыто, левая
    // кнопка выбирает в нём пункт — этим и занимается `press`.
    if event.pressed(Buttons::RIGHT) {
        // Пункты зависят от того, во что целились. «Удалить», предложенное
        // тогда, когда ничего не выбрано, относилось бы неизвестно к чему —
        // а на столе это означало бы удалённый наугад файл. `None` — целились
        // в окно или в кнопку панели: у них своего меню пока нет.
        // «Открыть с помощью ›» у каждого файла свой — программы приходят
        // меню перед открытием (`context_handlers`).
        let in_start = desktop.menu_open() && desktop.menu_mut().is_some_and(|menu| menu.context(x, y));
        let target: Option<(&[context::Action], &str)> = if in_start {
            // Правая кнопка над «Пуском» — его собственное меню программы.
            desktop.present();
            None
        } else if desktop.context_open() {
            desktop.close_context();
            None
        } else if let Some(hit) = desktop.panel_at(x, y) {
            match hit {
                PanelHit::Tray(_) | PanelHit::Empty => Some((&context::Action::ON_TRAY[..], "tray")),
                // Меню кнопки окна, как в Windows: окна программы и
                // «Закрыть окно» («Закрыть все окна»).
                PanelHit::Window(app) => {
                    *HOVER_BUTTON.lock() = None;
                    if desktop.thumbs_open() {
                        *HOVER_LIST.lock() = None;
                        desktop.close_thumbs();
                    }
                    open_close_menu(desktop, app, status);
                    None
                }
                PanelHit::Pin(index) => {
                    open_pin_menu(desktop, index, x, y, status);
                    None
                }
                PanelHit::Menu
                | PanelHit::Missing(_)
                | PanelHit::Stack
                | PanelHit::Search => None,
            }
        } else if let Some((index, hit)) = desktop.window_at(x, y) {
            // Правая кнопка внутри окна программы доходит до неё событием с
            // кодом 2 — так у файлового менеджера появляется своё меню. Окно
            // при этом поднимается, как и от левой: меню над окном, которое
            // не в фокусе, читалось бы как меню чужого окна.
            if hit == Hit::Body {
                let app = desktop.app_at(index);
                desktop.raise(index);
                log_focus(desktop);
                // Фокус ушёл модальному подчинённому (фаза 62d) — щелчок по
                // владельцу дальше не идёт: он только вернул человека к вопросу.
                let popup = app.is_some_and(|app| desktop.is_popup(app));
                let redirected = desktop.focused_app() != app && !popup;
                let target = app.and_then(|app| desktop.find(app));
                if let Some(window) = target.filter(|_| !redirected) {
                    // Терминал: правая кнопка копирует выделенное, а без
                    // выделения вставляет — как в Windows Terminal и PuTTY.
                    if window.app.is_terminal() {
                        let selection = window.term_selection();
                        if selection.is_empty() {
                            paste_clipboard();
                        } else {
                            window.term_clear_selection();
                            kprintln!("  terminal    : copied {} chars", selection.chars().count());
                            clipboard::set_text(selection);
                        }
                    } else if window.is_program() && (!window.fit || window.on_pixels(x, y)) {
                        let local = window.program_local(x, y);
                        window.push_event(WinEvent { kind: user_abi::WIN_MODS, code: program_mods(crate::input::modifiers()) as u32, x: 0, y: 0 });
                        window.push_event(WinEvent {
                            kind: WIN_POINTER,
                            code: 2,
                            x: local.0,
                            y: local.1,
                        });
                        let app = window.app;
                        desktop.capture(app, 2);
                    }
                }
                desktop.refresh_panel(status);
                desktop.present();
            }
            // Правая кнопка по вкладке терминала - её меню (20.11).
            if let Hit::Tab(session) | Hit::TabClose(session) = hit {
                if let Some(app) = desktop.app_at(index) {
                    desktop.raise(index);
                    log_focus(desktop);
                    open_tab_menu(desktop, app, session, x, y);
                    desktop.present();
                }
            }
            None
        } else {
            Some(match desktop.icon_at(x, y) {
                Some(index) => {
                    // По выделенному — меню для всего выделенного (как в
                    // Windows), по невыделенному — выделить только его.
                    if desktop.icon_marked(index) {
                        desktop.focus_icon(index);
                    } else {
                        desktop.select_icon(Some(index));
                    }
                    // Меню по тому, во что целились (как в Windows): ярлык
                    // программы, системный значок, папка, файл.
                    // System icons (24.11): rename, hide, properties.
                    let special = desktop.icon_kind(index).and_then(|kind| deskicons::of_item(&kind, desktop.icon_path(index).as_deref()));
                    match desktop.icon_kind(index) {
                        _ if special == Some(deskicons::Special::Computer) => (&context::Action::ON_COMPUTER[..], "icon (computer)"),
                        _ if matches!(special, Some(deskicons::Special::User | deskicons::Special::Network)) => (&context::Action::ON_PLACE[..], "icon (place)"),
                        _ if matches!(special, Some(deskicons::Special::Control | deskicons::Special::Terminal | deskicons::Special::About)) => {
                            (&context::Action::ON_SYSTEM[..], "icon (system)")
                        }
                        Some(icons::Kind::Program(_)) if desktop.icon_is_shortcut(index) => {
                            (&context::Action::ON_PROGRAM[..], "icon")
                        }
                        Some(icons::Kind::App(_) | icons::Kind::Program(_)) => (&context::Action::ON_APP[..], "icon"),
                        Some(icons::Kind::Folder) => (&context::Action::ON_FOLDER[..], "entry"),
                        Some(icons::Kind::Trash(_)) => (&context::Action::ON_TRASH[..], "trash"),
                        Some(_) => {
                            // Файл: «Открыть» и «Открыть с помощью» —
                            // программы, которые умеют этот тип.
                            let handlers = desktop.icon_path(index).map(|path| file_handlers(&path)).unwrap_or_default();
                            desktop.context_handlers(handlers);
                            (&context::Action::ON_FILE[..], "entry")
                        }
                        None => (&context::Action::ON_DESKTOP[..], "desktop"),
                    }
                }
                None => {
                    desktop.select_icon(None);
                    (&context::Action::ON_DESKTOP[..], "desktop")
                }
            })
        };
        if let Some((items, what)) = target {
            // «Закрепить/Открепить на панели задач» у ярлыка программы (27.11;
            // до того серым): ключ — тот же, что у кнопки окна этой программы.
            let shortcut_pin = if items.contains(&context::Action::PinTaskbar) {
                let key = desktop.icon_selection().and_then(|index| desktop.icon_path(index)).and_then(|command| pin_key_of_command(&command));
                context::UNPIN_TASKBAR.store(key.as_deref().is_some_and(deskcfg::task_pinned), Ordering::Relaxed);
                let known = key.is_some();
                *PIN_KEY.lock() = key;
                known
            } else {
                true
            };
            // Открытое меню запуска закрывается: два меню разом — это два
            // ответа на один щелчок.
            if desktop.menu_open() {
                if let Some(menu) = desktop.menu_mut() {
                    menu.close();
                }
                kprintln!("  desktop     : menu closed");
                desktop.mark_menu_area();
                desktop.refresh_panel(status);
            }
            // 25.11: items from the settings store (`shell` hive) join the
            // menu of a file, a folder and the empty desktop.
            let items_with_verbs = with_store_verbs(desktop, items, what);
            desktop.open_context(x, y, &items_with_verbs);
            // «7-Zip ▸» (25.11): names of the picked icons for its items;
            // without 7-Zip in the system the item is grey.
            if items_with_verbs.contains(&context::Action::Submenu(context::Sub::SevenZip)) {
                if context::zip_available() {
                    let zip = zip_info(desktop);
                    kprintln!("  desktop     : 7-Zip menu for {} ({:?})", if zip.archive { "an archive" } else { "files" }, zip);
                    desktop.context_zip(zip);
                } else {
                    desktop.context_set_off(alloc::vec![context::Action::Submenu(context::Sub::SevenZip)]);
                }
            }
            // Ярлык программы, чей ключ закрепления неизвестен, — серым.
            if !shortcut_pin {
                desktop.context_set_off(alloc::vec![context::Action::PinTaskbar]);
            }
            // «Вставить» — серым, пока в буфере обмена нет файлов (24.11).
            if items.contains(&context::Action::Paste) && clipboard::files().is_none() {
                desktop.context_set_off(alloc::vec![context::Action::Paste]);
            }
            // Печатается **место, куда меню встало**, а не точка щелчка: у
            // края экрана оно сдвигается, чтобы не выехать, и стенд, целящийся
            // по точке щелчка, попадал бы мимо пунктов.
            if let Some(rect) = desktop.context_rect() {
                kprintln!(
                    "  desktop     : context menu at {},{} {}x{} for {what}",
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h
                );
            }
        }
    }
    if event.released(Buttons::RIGHT) {
        release_pointer(desktop, x, y, 2, status);
    }
    // Средняя кнопка (20.11) — окну программы под указателем, кодом 4
    // ([`MIDDLE_BUTTON`]): «Файлы» открывают по ней папку в новой вкладке и
    // закрывают вкладку, как Проводник.
    if event.pressed(Buttons::MIDDLE) {
        press_middle(desktop, x, y);
    }
    if event.released(Buttons::MIDDLE) {
        release_pointer(desktop, x, y, MIDDLE_BUTTON, status);
    }
    if event.released(Buttons::LEFT) && desktop.menu_open() {
        // Нажатая строка «Пуска» (21.11): на месте — запуск, перенесённая —
        // в папку, к закреплённым или ярлыком на стол.
        match desktop.menu_mut().and_then(|menu| menu.release(x, y)) {
            Some(panel::MenuClick::Launch(choice)) => {
                if let Some(menu) = desktop.menu_mut() {
                    menu.close();
                }
                kprintln!("  desktop     : menu closed");
                desktop.mark_menu_area();
                run_choice(desktop, choice);
                desktop.refresh_panel(status);
            }
            Some(panel::MenuClick::Close) => {
                if let Some(menu) = desktop.menu_mut() {
                    menu.close();
                }
                kprintln!("  desktop     : menu closed");
                desktop.mark_menu_area();
                desktop.reload_icons();
                log_icons(desktop);
                desktop.refresh_panel(status);
            }
            Some(panel::MenuClick::Stay) => desktop.refresh_panel(status),
            None => {}
        }
    }
    if event.released(Buttons::LEFT) {
        // Жест по полоске и карточка переключателя — раньше прочего: нажатие,
        // с которого они начались, дальше никуда не ходило.
        let swipe = SWIPE.lock().take();
        if let Some(mut swipe) = swipe {
            swipe.move_to(x, y, crate::time::uptime_ms());
            gesture_end(desktop, swipe, status);
        }
        let card = CARD.lock().take();
        if let Some((app, y0)) = card {
            card_end(desktop, app, y0, y, status);
        }
        icon_gesture_end(desktop, x, y);
        SHADE_PULL.store(0, Ordering::Relaxed);
        *CONTENT_DRAG.lock() = None;
        if let Some(window) = desktop.find(App::Settings).filter(|w| w.settings_dragging()) {
            window.settings_drop();
            desktop.present();
        }
        // Отложенное нажатие «Параметров»: палец не ушёл — это нажатие.
        let pending = PENDING_CLICK.lock().take();
        if let Some((px, py)) = pending {
            if (x - px).abs() < 12 && (y - py).abs() < 12 {
                FORCE_CLICK.store(true, Ordering::Relaxed);
                press(desktop, px, py, status, crate::time::uptime_ms());
                FORCE_CLICK.store(false, Ordering::Relaxed);
            }
        }
        if SHADE_VOLUME_DRAG.swap(false, Ordering::Relaxed) {
            let value = crate::sound::volume();
            kprintln!("  desktop     : volume {value} % from the shade");
            if let Err(err) = prefs::store_volume(value) {
                kprintln!("  desktop     : volume not saved: {err}");
            }
            sounds::play(sounds::Cue::Volume);
        }
        if NOTE_BAR_DRAG.swap(false, Ordering::Relaxed) && desktop.with_tray_pop(|pop| pop.center.release_bar()) {
            log_tray_spots(desktop);
        }
        if VOLUME_DRAG.swap(false, Ordering::Relaxed) {
            let value = crate::sound::volume();
            if let Err(err) = prefs::store_volume(value) {
                kprintln!("  desktop     : volume not saved: {err}");
            }
            kprintln!("  desktop     : volume {value} (dragged)");
            // The new loudness heard (29.11, as Windows' volume flyout).
            sounds::play(sounds::Cue::Volume);
        }
        release_pointer(desktop, x, y, 1, status);
        end_tab_drag();
        if SELECTING.swap(false, Ordering::Relaxed) {
            SELECT_EDGE.store(false, Ordering::Relaxed);
            let scrolled = SELECT_SCROLLED.swap(false, Ordering::Relaxed);
            if let Some(window) = desktop.front_terminal().and_then(|app| desktop.find(app)) {
                if scrolled {
                    log_terminal_view(window);
                }
                if let Some(text) = window.term_select_end() {
                    kprintln!("  terminal    : selected {} chars", text.chars().count());
                }
            }
        }
        match desktop.keyboard_release() {
            keyboard::Release::Nothing | keyboard::Release::Language => {}
            keyboard::Release::Key(action) => type_on_screen(desktop, action),
            keyboard::Release::Word { word, capital } => {
                type_text(word, capital);
                type_text(" ", false);
                if capital {
                    desktop.keyboard_consume_shift();
                }
            }
        }
        // Размер, отложенный до кадра, применяется до того, как спросят, где и
        // какого размера окно: иначе отпускание описывало бы окно на шаг назад.
        desktop.settle_drag();
        // Окно терминала с одной вкладкой бросили на полосу другого -
        // вкладка переезжает туда (20.11).
        let carried = CARRY_TAB.swap(false, Ordering::Relaxed);
        if let Some(app) = desktop.dragging().filter(|_| carried && !desktop.drag_resizes()) {
            if drop_on_strip(desktop, app, x, y) {
                desktop.set_drag(None);
            }
        }
        // Окно бросили у края экрана — прилипает к половине монитора или
        // разворачивается (20.11, как Snap в Windows).
        if let Some(app) = desktop.dragging().filter(|_| !desktop.drag_resizes()) {
            if let Some(zone) = desktop.drop_snap(app) {
                kprintln!("  desktop     : snapped '{}' {}", name_of(desktop, app), zone.name());
                log_window(desktop, app, true);
                // Snap Assist (29.11): the other windows on the other half.
                desktop.open_snap_assist(app, zone);
            }
        }
        // Где окно оказалось — в журнал: это единственное видимое снаружи
        // последствие перетаскивания, и без него проверить его можно было бы
        // только глазами по снимку экрана.
        //
        // Строка печатается, **только если окно действительно переехало**.
        // Щелчок по заголовку проходит через тот же захват и отпускание, и
        // раньше он писал «переехало туда, где стояло». Стенд ждёт переезда по
        // этой строке — и принимал за него щелчок, после чего целился в кнопку
        // закрытия по старому месту окна и промахивался мимо всего окна.
        if let Some(app) = desktop.dragging().filter(|_| desktop.drag_moved()) {
            if let Some(rect) = desktop.rect_of(app) {
                kprintln!(
                    "  desktop     : moved '{}' to {},{}",
                    name_of(desktop, app),
                    rect.x,
                    rect.y
                );
            }
            // Развёрнутое окно уменьшилось под указателем (20.11): у него
            // теперь другой размер, а не только место.
            if desktop.drag_unmaximized() {
                log_window(desktop, app, true);
            }
        }
        // Растяжение за уголок — так же, как разворот: новый прямоугольник в
        // журнал. Без него снаружи не видно, где теперь кнопки окна, и стенд
        // целился в «развернуть» по старому размеру (сценарий `lag`, фаза 67).
        if let Some(app) = desktop.dragging().filter(|_| desktop.drag_resizes()) {
            kprintln!("  desktop     : resized '{}'", name_of(desktop, app));
            log_window(desktop, app, true);
        }
        desktop.set_drag(None);
    }

    desktop.present();
}

/// Открыть то, на что указывает строка или плитка «Пуска».
fn launch_target(desktop: &mut Compositor, target: start::Target) {
    match target {
        start::Target::App(app) => launch(desktop, app),
        start::Target::Program(command) => start(desktop, command),
        start::Target::Missing(what) => {
            kprintln!("  desktop     : {what} -- no program for it on this machine yet");
        }
        start::Target::Command(command) => {
            // Команда набирается в терминале, но не исполняется: человек видит,
            // что будет сделано, и сам жмёт ↵.
            launch(desktop, App::Terminal);
            type_text(command, false);
            kprintln!("  start       : typed command '{command}'");
        }
    }
}

/// Набрать текст так, как его набрала бы клавиатура: знак за знаком, кодами
/// клавиш действующей раскладки (`capital` — первая буква заглавная).
///
/// Знака, которого в раскладке нет (латиница быстрой команды `free` в русской),
/// нет и на её клавишах. Тогда перед ним посылается Alt+Shift, а после текста —
/// ещё раз, обратно. Раскладку сочетание переключает там же, где знак
/// получается из кода, — у того, кто разбирает очередь, по порядку событий, —
/// поэтому переключение не обгоняет знаки и не отстаёт от них.
pub(crate) fn type_text(text: &str, capital: bool) {
    use crate::input::{self, KeyCode};
    let tap = |code: KeyCode, shift: bool| {
        if shift {
            input::post(KeyCode::LeftShift, true);
        }
        input::post(code, true);
        input::post(code, false);
        if shift {
            input::post(KeyCode::LeftShift, false);
        }
    };
    let chord = || {
        input::post(KeyCode::LeftAlt, true);
        input::post(KeyCode::LeftShift, true);
        input::post(KeyCode::LeftShift, false);
        input::post(KeyCode::LeftAlt, false);
    };
    let original = keymap::layout();
    let mut current = original;
    for (index, ch) in text.chars().enumerate() {
        // Перевод строки - Enter (14.12, команда пакета в терминале; вставка
        // буфера обмена переводов строк не несёт).
        if ch == '\n' {
            tap(KeyCode::Enter, false);
            continue;
        }
        let ch = if capital && index == 0 { ch.to_uppercase().next().unwrap_or(ch) } else { ch };
        let found = keymap::code_for(ch, current).map(|key| (key, current)).or_else(|| {
            let other = current.other();
            keymap::code_for(ch, other).map(|key| (key, other))
        });
        let Some(((code, shift), layout)) = found else {
            continue;
        };
        if layout != current {
            chord();
            current = layout;
        }
        tap(code, shift);
    }
    if current != original {
        chord();
    }
}

/// Напечатать то, что нажато на экранной клавиатуре.
///
/// Клавиши уходят в общую очередь ввода нажатием и отпусканием — так же, как их
/// кладёт USB-клавиатура (см. [`keyboard`] и [`type_text`]).
fn type_on_screen(desktop: &mut Compositor, action: keyboard::Action) {
    use crate::input::{self, KeyCode};
    let tap = |code: KeyCode| {
        input::post(code, true);
        input::post(code, false);
    };
    match action {
        keyboard::Action::Char(ch) => {
            type_text(ch.encode_utf8(&mut [0u8; 4]), false);
            if ch.is_alphabetic() {
                desktop.keyboard_consume_shift();
            }
        }
        keyboard::Action::Backspace => tap(KeyCode::Backspace),
        keyboard::Action::Space => tap(KeyCode::Space),
        keyboard::Action::Enter => tap(KeyCode::Enter),
        keyboard::Action::Tab => tap(KeyCode::Tab),
        keyboard::Action::Chip(word) => {
            type_text(word, false);
            kprintln!("  keyboard    : typed '{word}'");
        }
        keyboard::Action::Suggest(index) => {
            // Замена вставленного слова: стереть его вместе с пробелом и
            // набрать выбранное — тоже с пробелом.
            if let Some((old, new, capital)) = desktop.keyboard_suggest(index) {
                for _ in 0..=old.chars().count() {
                    tap(KeyCode::Backspace);
                }
                type_text(new, capital);
                tap(KeyCode::Space);
                kprintln!("  keyboard    : replaced '{old}' with '{new}'");
            }
        }
        keyboard::Action::EraseWord(count) => {
            for _ in 0..count {
                tap(KeyCode::Backspace);
            }
            kprintln!("  keyboard    : erased the swiped word");
        }
        // Состояние самой клавиатуры — уже учтено в `Keyboard::press`.
        keyboard::Action::Shift | keyboard::Action::Page => {}
    }
}

/// Разобрать нажатие левой кнопки.
///
/// Порядок проверок — сверху вниз по слоям кадра, и он обязан совпадать с
/// порядком рисования: щелчок должен доставаться тому, кого человек видит под
/// стрелкой. Обратный порядок означал бы, что кнопка, накрытая меню,
/// срабатывает сквозь него.
fn press(desktop: &mut Compositor, x: i32, y: i32, status: &Status, at_ms: u64) {
    mini_ui::caret::touch();
    // Щелчок мимо поля имени значка принимает набранное, как в Windows;
    // по самому значку — правка продолжается.
    if let Some((index, text)) = desktop.icon_editing() {
        if desktop.icon_at(x, y) == Some(index) {
            return;
        }
        finish_icon_edit(desktop, Some(text.trim().into()));
    }
    // Куда пришёлся щелчок — для F2 (см. [`DESK_FOCUS`]).
    DESK_FOCUS.store(desktop.window_at(x, y).is_none() && desktop.panel_at(x, y).is_none(), Ordering::Relaxed);
    // Телефон: палец, опущенный на окно ядра («Параметры»), дальше может
    // его прокручивать (см. [`CONTENT_DRAG`]).
    *CONTENT_DRAG.lock() = if theme::is_mobile() && !desktop.shade_open() {
        desktop.window_under(x, y).map(|app| (app, y))
    } else {
        None
    };

    // 0а. Шторка — поверх всего остального, и разбирается первой.
    //
    // Открытая шторка съедает нажатие целиком: нажатие мимо её закрывает
    // (пропустить его дальше значило бы открыть окно под шторкой, которую
    // человек всего лишь хотел убрать), нажатие внутрь — её плитки и полосы
    // (03.11, см. `ui::shade::Action`).
    if desktop.shade_open() {
        if !desktop.shade_contains(x, y) {
            desktop.toggle_shade();
            kprintln!("  desktop     : shade closed");
            desktop.present();
            return;
        }
        match desktop.shade_press(x, y) {
            Some(shade::Action::Close) => {
                desktop.toggle_shade();
                kprintln!("  desktop     : shade closed");
            }
            Some(shade::Action::Wifi) => {
                desktop.toggle_shade();
                kprintln!("  desktop     : shade -> wi-fi settings");
                open_settings(desktop, Section::Network, status);
            }
            Some(shade::Action::Lock) => {
                desktop.toggle_shade();
                desktop.lock_screen();
                kprintln!("  desktop     : locked from the shade");
            }
            Some(shade::Action::Volume(percent)) => {
                crate::sound::set_volume(percent);
                desktop.refresh_shade();
                // Дальше полосу тянут пальцем — до отпускания.
                SHADE_VOLUME_DRAG.store(true, Ordering::Relaxed);
            }
            None => {}
        }
        desktop.present();
        return;
    }

    // 0а-3. «Пуск» телефона. Нажатие мимо закрывает его и дальше не идёт.
    // Клавиатура под листом — не «мимо»: по ней в поле и печатают.
    if desktop.start_open() && !desktop.keyboard_contains(x, y) {
        match desktop.start_hit(x, y) {
            Some(start::Hit::Field) => desktop.focus_start(),
            Some(start::Hit::Launch(target)) => {
                desktop.close_start();
                launch_target(desktop, target);
            }
            Some(start::Hit::Settings) => {
                desktop.close_start();
                launch(desktop, App::Settings);
            }
            Some(start::Hit::Power) => {
                desktop.close_start();
                // Телефону — лист над доком (макет, экран 08), столу — окно.
                if theme::is_mobile() && desktop.open_power() {
                    kprintln!("  desktop     : power sheet opened");
                } else {
                    launch(desktop, App::Shutdown);
                }
            }
            Some(start::Hit::Inside) => {}
            None => {
                desktop.close_start();
                kprintln!("  start       : closed");
            }
        }
        desktop.refresh_panel(status);
        desktop.present();
        return;
    }

    // 0а'. Лист питания телефона. Нажатие мимо закрывает его и дальше не идёт.
    if desktop.power_open() {
        let hit = desktop.power_hit(x, y);
        if hit != Some(powersheet::Hit::Inside) {
            desktop.close_power();
        }
        match hit {
            Some(powersheet::Hit::PowerOff) => {
                kprintln!("  desktop     : power off chosen on the sheet");
                crate::power::request(false, crate::power::Source::Desktop);
            }
            Some(powersheet::Hit::Restart) => {
                kprintln!("  desktop     : restart chosen on the sheet");
                crate::power::request(true, crate::power::Source::Desktop);
            }
            Some(powersheet::Hit::Cancel) | None => kprintln!("  desktop     : power sheet closed"),
            Some(powersheet::Hit::Inside) => return,
        }
        desktop.refresh_panel(status);
        desktop.present();
        return;
    }

    // 0а''. Лист «Свёрнутые программы» — над доком. Нажатие мимо закрывает
    // его и дальше не идёт: иначе человек, просто убирающий лист, открыл бы
    // то, что под ним.
    if desktop.tray_open() {
        match desktop.tray_hit(x, y) {
            // Строка — карточка (04.11): что с ней делать, решает отпускание
            // — на месте открыть, вверх смахнуть и закрыть (см. [`card_end`]).
            Some(tray::Hit::Restore(app)) if theme::is_mobile() => {
                *CARD.lock() = Some((app, y));
                return;
            }
            Some(tray::Hit::Restore(app)) => {
                desktop.close_tray();
                launch(desktop, app);
            }
            Some(tray::Hit::Close(app)) => {
                desktop.close_tray();
                let name = name_of(desktop, app);
                if request_close(desktop, app) {
                    kprintln!("  desktop     : close requested of '{name}'");
                } else if desktop.close(app) {
                    kprintln!("  desktop     : closed '{name}'");
                }
                log_focus(desktop);
            }
            Some(tray::Hit::RestoreAll) => {
                desktop.close_tray();
                for app in desktop.minimized_apps() {
                    launch(desktop, app);
                }
            }
            Some(tray::Hit::Inside) => return,
            None => {
                desktop.close_tray();
                kprintln!("  desktop     : minimized list closed");
            }
        }
        desktop.refresh_panel(status);
        desktop.present();
        return;
    }

    // 0а-жест. Полоска жеста под программой телефона (04.11): нажатие у самого
    // низа — начало жеста, и дальше не идёт; итог решает отпускание (см.
    // [`gesture_end`]) или задержка пальца ([`check_gesture_hold`]). Раньше
    // клавиатуры: её поле у низа — не клавиша, а полоса жеста под ней.
    if desktop.app_in_front()
        && !desktop.locked()
        && gesture::in_zone(y, desktop.screen_height(), desktop.scale())
    {
        *SWIPE.lock() = Some(gesture::Swipe::new(x, y, crate::time::uptime_ms()));
        *CONTENT_DRAG.lock() = None;
        return;
    }

    // 0а'. Экранная клавиатура: нажатие в неё — клавиша, и дальше не идёт.
    if desktop.keyboard_contains(x, y) {
        if let Some(action) = desktop.keyboard_press(x, y) {
            type_on_screen(desktop, action);
        }
        desktop.present();
        return;
    }

    // 0б. Шторка — только жестом «потянуть сверху» (03.11, Роман: «шторка
    // сверху только по свайпу, а сейчас нажатие на батарею её открывает»).
    // Нажатие в строку состояния запоминает начало жеста; открывает её
    // протяжка вниз (см. [`SHADE_PULL`] в разборе движения).
    if theme::is_mobile() {
        let bar = statusbar::bounds(desktop.screen_width(), desktop.scale());
        if bar.contains(x, y) {
            SHADE_PULL.store(y + 1, Ordering::Relaxed);
            return;
        }
    }

    // 0-lock. Экран блокировки (72h-4) забирает щелчок.
    if desktop.locked() {
        // Кнопка питания на экране блокировки выключает сразу, как в
        // Windows: выключить машину вправе и тот, кто пароля не знает.
        let setup = desktop.in_setup();
        match desktop.lock_click(x, y) {
            lock::Outcome::Power => {
                kprintln!("  desktop     : shutdown from the lock screen");
                crate::power::request(false, crate::power::Source::Desktop);
            }
            // «Начать» of the first-run setup (29.11), the phone's tap.
            lock::Outcome::Unlock => {
                kprintln!("  desktop     : {}", if setup { "first-run setup done" } else { "unlocked" });
            }
            _ => {}
        }
        return;
    }

    // 0-uac (04.12). The confirmation takes every press.
    if desktop.confirming() {
        desktop.uac_click(x, y);
        return;
    }

    // 0-launch. Заставка запуска программы Windows (21.11): крестик и
    // «Закрыть» убирают её, «Подробнее» — журнал событий.
    if let Some(hit) = desktop.splash_hit(x, y) {
        match hit {
            launch::Hit::Details => {
                desktop.splash_dismiss();
                start(desktop, "/bin/eventlog");
            }
            launch::Hit::Close => desktop.splash_dismiss(),
            launch::Hit::Inside => {}
        }
        desktop.present();
        return;
    }

    // 0-toast. Уведомление (72h-2): «Открыть» запускает программу.
    if let Some(hit) = desktop.toast_hit(x, y) {
        let record = desktop.toast_record();
        // The text did not fit (23.12): the whole of it in the centre.
        if hit == toast::Hit::Expand {
            if desktop.open_center(record) {
                kprintln!("  desktop     : tray popup Quick opened for the card");
                log_tray_spots(desktop);
            }
            desktop.refresh_panel(status);
            return;
        }
        // A program's notification (29.11): the card or its button activates
        // it, the cross / «Закрыть» dismisses - the program is told.
        if let Some(id) = desktop.toast_note() {
            let activated = hit != toast::Hit::Close;
            appnote::clicked(id, activated);
            // 23.12: a native program does not wait for the answer - its card
            // opens the window it names itself (`appnote::opens`).
            let start = desktop.close_toast();
            // Acted upon — off the list; closed — it stays there.
            let done = hit == toast::Hit::Open || start.as_ref().is_some_and(|(start, _)| activated && !start.is_empty());
            if let Some(record) = record.filter(|_| done) {
                toast::take(record);
            }
            if let Some((start, rights)) = start.filter(|(start, _)| activated && !start.is_empty()) {
                run_note(desktop, start, rights, false);
            }
            desktop.refresh_panel(status);
            return;
        }
        match hit {
            toast::Hit::Open => {
                if let Some((start, rights)) = desktop.close_toast() {
                    if let Some(record) = record {
                        toast::take(record);
                    }
                    run_note(desktop, start, rights, false);
                }
            }
            toast::Hit::More => {
                if let Some((start, rights)) = desktop.close_toast() {
                    run_note(desktop, start, rights, true);
                }
            }
            toast::Hit::Close => {
                desktop.close_toast();
                kprintln!("  desktop     : notification closed");
            }
            toast::Hit::Inside | toast::Hit::Expand => {}
        }
        desktop.refresh_panel(status);
        return;
    }

    // 0-tray. Окно трея (72h-1).
    if desktop.tray_pop_kind().is_some() && press_tray_pop(desktop, x, y, status) {
        return;
    }

    // 0-assist. Snap Assist (29.11): a card puts its window on the empty
    // half; a click anywhere else closes it and goes on as usual.
    if desktop.snap_assist_open() {
        if let Some(app) = desktop.snap_assist_press(x, y) {
            kprintln!("  desktop     : snapped '{}' by snap assist", name_of(desktop, app));
            log_focus(desktop);
            log_window(desktop, app, true);
            desktop.refresh_panel(status);
            desktop.present();
            return;
        }
        desktop.present();
    }

    // 0-snap. Макеты прилипания (20.11, как Snap Layouts в Windows 11):
    // щелчок по зоне ставит окно в неё, мимо плашки — закрывает её.
    if desktop.snap_layouts_open() {
        if let Some((app, layout, cell)) = desktop.snap_layouts_press(x, y) {
            kprintln!("  desktop     : snapped '{}' to layout {}.{}", name_of(desktop, app), layout + 1, cell + 1);
            log_window(desktop, app, true);
            desktop.refresh_panel(status);
            desktop.present();
            return;
        }
        if desktop.snap_layouts_contains(x, y) {
            return;
        }
    }

    // 0-thumbs. Миниатюры окон над панелью (72e).
    if desktop.thumbs_open() && press_thumbs(desktop, x, y, status) {
        return;
    }

    // 0. Меню стола — оно поверх всего, включая меню запуска.
    if desktop.context_open() {
        // Пока в меню набирают имя или отвечают на вопрос об удалении, щелчок
        // внутрь него не пункт: пунктов там сейчас не нарисовано. Щелчок мимо
        // — отказ, как и Esc.
        if desktop.context_editing() {
            if !desktop.context_contains(x, y) {
                desktop.close_context();
                kprintln!("  desktop     : context menu closed");
            }
            return;
        }
        match desktop.context_action_at(x, y) {
            Some(action) => {
                desktop.context_select(action);
                context_action(desktop, action, status);
                return;
            }
            // Список, открытый наведением, щелчка мимо себя не съедает:
            // человек его не открывал, и щелчок по кнопке под ним обязан
            // сделать то, что сделал бы без списка.
            None if HOVER_LIST.lock().take().is_some() => {
                desktop.close_context();
                kprintln!("  desktop     : context menu closed");
            }
            None => {
                desktop.close_context();
                kprintln!("  desktop     : context menu closed");
                return;
            }
        }
    }

    // 1. Открытое меню. Щелчок внутри может и не запускать: раскрыть
    // папку, открыть меню пользователя, закрепить (20.11).
    if desktop.menu_open() {
        let click = desktop.menu_mut().map_or(panel::MenuClick::Close, |menu| menu.click(x, y));
        match click {
            panel::MenuClick::Launch(choice) => {
                if let Some(menu) = desktop.menu_mut() {
                    menu.close();
                }
                kprintln!("  desktop     : menu closed");
                desktop.mark_menu_area();
                run_choice(desktop, choice);
                desktop.refresh_panel(status);
                return;
            }
            panel::MenuClick::Stay => {
                desktop.refresh_panel(status);
                desktop.present();
                return;
            }
            // Щелчок мимо меню закрывает его и на этом заканчивается: это то,
            // чего человек ждёт от щелчка вне открытого меню, и заодно
            // единственный способ закрыть его мышью.
            panel::MenuClick::Close => {
                if let Some(menu) = desktop.menu_mut() {
                    menu.close();
                }
                kprintln!("  desktop     : menu closed");
                desktop.mark_menu_area();
                desktop.refresh_panel(status);
                return;
            }
        }
    }

    // 2. Панель задач.
    if let Some(hit) = desktop.panel_at(x, y) {
        match hit {
            // На телефоне «FreeOS» открывает лист «Пуск», а не меню ПК.
            PanelHit::Menu if theme::is_mobile() => {
                if desktop.open_start(false) {
                    kprintln!("  start       : opened");
                }
            }
            PanelHit::Menu => {
                // «Пуск» — у той панели, чью кнопку нажали (20.11).
                desktop.aim_menu_at(x, y);
                toggle_menu(desktop, status);
            }
            PanelHit::Search => {
                            if desktop.open_start(true) {
                    kprintln!("  start       : opened for search");
                }
            }
            PanelHit::Window(app) => {
                // Кнопка, за которой несколько окон одной программы (панель
                // без подписей): щелчок перебирает их по очереди, начиная с
                // того, что за активным, — как Ctrl+щелчок в Windows 11.
                *HOVER_BUTTON.lock() = None;
                let members = if panel::labels() { alloc::vec::Vec::new() } else { desktop.group_members(app) };
                if members.len() > 1 {
                    // Над кнопкой — список окон этой программы, щелчок
                    // выбирает нужное (как в Windows 11; 24.10: перебор по
                    // очереди не давал выбрать конкретное окно).
                    open_thumbs_for(desktop, app, status, false, (x, y));
                    return;
                }
                // Щелчок по кнопке активного окна сворачивает его — так ведёт
                // себя панель задач везде, где человек её видел, и другого
                // способа свернуть окно без мыши у кнопки нет.
                if desktop.focused_app() == Some(app) && !desktop.is_minimized(app) {
                    let name = name_of(desktop, app);
                    if desktop.minimize(app) {
                        kprintln!("  desktop     : minimized '{name}'");
                    }
                    log_focus(desktop);
                } else {
                    launch(desktop, app);
                }
                desktop.refresh_panel(status);
            }
            PanelHit::Tray(item) => tray_click(desktop, item, status),
            // Кнопка есть, программы за ней нет. Говорится это вслух и
            // называется своим именем: «нажатие никуда не привело» человек
            // прочитает как поломку, а не как отсутствующую возможность.
            // Стопка свёрнутых: показать их списком. Пока список — это меню
            // запуска, где свёрнутые окна и так перечислены; отдельное окно
            // «Свёрнутые программы» из макета будет следующим шагом.
            PanelHit::Stack => {
                if desktop.toggle_tray() {
                    kprintln!("  desktop     : minimized list opened");
                }
            }
            // Трубка в доке телефона — номеронабиратель (03.11).
            PanelHit::Missing("phone") => start(desktop, icons::PHONE_COMMAND),
            PanelHit::Missing(what) => {
                kprintln!("  desktop     : {what} -- no program for it on this machine yet");
            }
            // Закреплённая программа без окна — запустить (20.11).
            PanelHit::Pin(index) => {
                if let Some(choice) = desktop.panel_pin_choice(index) {
                    kprintln!("  desktop     : taskbar pin '{}' launched", desktop.panel_pin_caption(index));
                    run_choice(desktop, choice);
                }
                desktop.refresh_panel(status);
            }
            PanelHit::Empty => {}
        }
        return;
    }

    // 3. Значки на столе — ниже окон, но выше фона.
    if let Some(index) = desktop.icon_at(x, y) {
        let ctrl = crate::input::modifiers().contains(Modifiers::CTRL);
        if ctrl && !theme::is_mobile() {
            // Ctrl+щелчок — добавить к выделению или убрать, как в Windows;
            // двойным щелчком он не считается.
            desktop.toggle_icon(index);
            ICON_CLICKS.lock().reset();
            return;
        }
        // По выделенному значку — выделение остаётся: так его тянут
        // вместе с остальными. По невыделенному — выделен только он.
        if desktop.icon_marked(index) {
            desktop.focus_icon(index);
        } else {
            desktop.select_icon(Some(index));
        }
        if !theme::is_mobile() {
            *ICON_GESTURE.lock() = Some(IconGesture::Carry { x0: x, y0: y, moved: false });
        }
        // Второй щелчок по тому же значку в пределах
        // [`mini_ui::click::DOUBLE_CLICK_MS`] и 4 px открывает его; после
        // «открыть» серия начинается заново (21.12, `mini_ui::click`). Порог
        // во времени, а не «щелчок с Shift» и не «одиночный открывает»: так
        // это работает у всех, кто видел стол. Время прихода нажатия, а не
        // разбора (см. `PointerEvent::at_ms`).
        let now = if at_ms == 0 { crate::time::uptime_ms() } else { at_ms };
        let (clicks, since) = {
            let mut tracker = ICON_CLICKS.lock();
            tracker.set_slop(mini_ui::click::slop(desktop.scale().pct()));
            let since = tracker.since(index, now);
            (tracker.press(index, x, y, now), since)
        };
        // Пальцем открывают с одного раза. Двойной щелчок придуман мышью и для
        // мыши: там указатель стоит на месте между нажатиями, и второе попадает
        // туда же само собой. Палец между двумя нажатиями уходит с экрана, и
        // повторить попадание в ту же точку за полсекунды — задача, которую
        // человек не должен решать, чтобы открыть программу.
        // Второй щелчок по тому же значку, не засчитанный двойным, — в
        // журнал с зазором: иначе «двойной щелчок не работает» снаружи не
        // разобрать (VirtualBox, 24.10).
        if clicks == 1 && since.is_some_and(|ms| ms < 3_000) {
            kprintln!("  desktop     : second click on the icon after {} ms, not a double click", since.unwrap_or(0));
        }
        if theme::is_mobile() {
            // Открывает отпускание, а держание поднимает (см. [`IconHold`]).
            *ICON_HOLD.lock() = Some(IconHold { index, x0: x, y0: y, at: now, lifted: false });
            return;
        }
        if clicks == 2 {
            // Номер — для сценария `dblclick` (лишнее «открыть» видно по счёту).
            static OPENS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
            let n = OPENS.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
            kprintln!("  desktop     : icon double-click #{n}");
            open_icon(desktop, index);
            desktop.refresh_panel(status);
        }
        return;
    }
    // Щелчок по пустому столу снимает выделение: выбранным обязано оставаться
    // то, во что человек целился последним, а не то, что он выбрал минуту назад
    // и уже забыл. С Ctrl — остаётся, и рамка добавляет к нему.
    let on_desktop = desktop.window_at(x, y).is_none() && !theme::is_mobile();
    let ctrl = crate::input::modifiers().contains(Modifiers::CTRL);
    let keep = if on_desktop && ctrl { desktop.marked_icons() } else { alloc::vec::Vec::new() };
    if keep.is_empty() {
        desktop.select_icon(None);
    }
    if on_desktop {
        // Отсюда тянут рамку выделения (01.11).
        *ICON_GESTURE.lock() = Some(IconGesture::Band { x0: x, y0: y, keep });
    }

    // 4. Окна. Имя вкладки, которое правили, принимается щелчком мимо.
    commit_tab_rename(desktop);
    if let Some((index, hit)) = desktop.window_at(x, y) {
        let app = desktop.app_at(index);
        desktop.raise(index);
        log_focus(desktop);
        // Поднятие отдало фокус модальному подчинённому окну (фаза 62d): форма
        // ждёт ответа, и щелчок по ней только возвращает к вопросу. Дальше —
        // ни щелчка содержимому (оно досталось бы вопросу, в чужих
        // координатах), ни перетаскивания, ни уголка.
        let popup = app.is_some_and(|app| desktop.is_popup(app));
        // Окно ждёт ответа модального подчинённого (20.11, «Сохранить как»):
        // ни содержимое, ни заголовок с кнопками ввода не принимают, как в
        // Windows; поднятие уже вернуло человека к вопросу.
        if let Some(owner) = app.filter(|app| !popup && desktop.has_modal(*app)) {
            kprintln!("  desktop     : '{}' waits for its dialog", name_of(desktop, owner));
            desktop.present();
            return;
        }
        // Двойной щелчок по заголовку (20.11): развернуть или вернуть, как в
        // Windows. Первый щелчок мог прийтись на неактивное окно — он только
        // поднял его, но запомнить его надо и тогда.
        if let Some(app) = app.filter(|_| hit == Hit::Title && !popup) {
            let now = if at_ms == 0 { crate::time::uptime_ms() } else { at_ms };
            // Третий щелчок — снова первый, а не второй двойной.
            let double = {
                let mut tracker = TITLE_CLICKS.lock();
                tracker.set_slop(mini_ui::click::slop(desktop.scale().pct()));
                tracker.double(app, x, y, now)
            };
            if double {
                desktop.set_drag(None);
                let name = name_of(desktop, app);
                if desktop.find(app).is_some_and(|window| window.resizable() && !window.dialog) && desktop.toggle_maximize(app) {
                    kprintln!("  desktop     : title double-click on '{name}'");
                    kprintln!("  desktop     : resized '{name}'");
                    log_window(desktop, app, true);
                }
                desktop.present();
                return;
            }
        }
        if desktop.focused_app() != app && !popup && matches!(hit, Hit::Body | Hit::Title | Hit::Resize(_)) {
            desktop.present();
            return;
        }
        match hit {
            Hit::Close => {
                if let Some(app) = app {
                    // Имя спрашивается **до** закрытия: у окна программы оно
                    // живёт в самом окне, и после того, как окно убрано со
                    // стола, узнать его уже негде.
                    let name = name_of(desktop, app);
                    if request_close(desktop, app) {
                        kprintln!("  desktop     : close requested of '{name}'");
                    } else if desktop.close(app) {
                        kprintln!("  desktop     : closed '{name}'");
                    }
                    log_focus(desktop);
                }
            }
            Hit::Minimize => {
                if let Some(app) = app {
                    let name = name_of(desktop, app);
                    if desktop.minimize(app) {
                        kprintln!("  desktop     : minimized '{name}'");
                    }
                    log_focus(desktop);
                }
            }
            Hit::Maximize => {
                if let Some(app) = app {
                    let name = name_of(desktop, app);
                    if desktop.toggle_maximize(app) {
                        kprintln!("  desktop     : resized '{name}'");
                        // Новый прямоугольник — следом: без него снаружи не
                        // видно, куда уехало окно, и попасть в его кнопку
                        // второй раз можно только наугад.
                        log_window(desktop, app, true);
                    }
                }
            }
            // Клавиатура для окна программы (телефон, 05.11): видна, пока окно
            // активно; окно встаёт над ней (см. `Compositor::sync_keyboard`).
            Hit::Keyboard => {
                if let Some(app) = app {
                    let on = desktop.toggle_window_keyboard(app);
                    kprintln!("  desktop     : keyboard {} for '{}'", if on { "asked" } else { "dismissed" }, name_of(desktop, app));
                }
            }
            Hit::Resize(edges) => {
                if let Some(app) = app {
                    desktop.set_resize_drag(app, edges);
                    kprintln!("  desktop     : resizing '{}'", name_of(desktop, app));
                }
            }
            // Полоса вкладок терминала.
            // Нажатая вкладка - видимой; дальше её можно тянуть: вдоль
            // полосы, прочь из неё (новое окно) или на полосу другого окна.
            Hit::Tab(session) => press_tab(desktop, app, session, y),
            Hit::TabClose(session) => ask_close_tab(desktop, session),
            Hit::TabNew => request_new_tab(app),
            Hit::Title => {
                desktop.set_drag(app);
                if let Some(app) = app {
                    kprintln!("  desktop     : drag '{}'", name_of(desktop, app));
                }
            }
            // Щелчок по содержимому: его разбирает само содержимое — в
            // «Параметрах» им выбирают раздел и нажимают пункты.
            Hit::Body => {
                // Ответ диалога забирается здесь, а действует ниже: окно сейчас
                // заимствовано у стола, и закрыть его изнутри `match` нечем.
                let mut answer = None;
                let mut title_changed = false;
                let mut mode = None;
                let mut request = None;
                let mut pressed = None;
                // Окно, в которое попали, а не активное: у обычного окна после
                // поднятия это одно и то же, а всплывающее (фаза 62e) фокуса не
                // берёт, и щелчок по меню иначе достался бы форме под ним.
                let changed = match app.and_then(|app| desktop.find(app)) {
                    // Окно программы получает щелчок событием, а не
                    // перерисовкой: что нарисовать в ответ, решает она.
                    // Поле вокруг пикселей в рамке стола (телефон, 05.11) —
                    // ничьё: щелчок туда программе не уходит.
                    Some(window) if window.is_program() && window.fit && !window.on_pixels(x, y) => false,
                    Some(window) if window.is_program() => {
                        // Координаты переводятся в систему поверхности: окно
                        // двигают по столу, и программа, считающая в экранных,
                        // промахивалась бы мимо собственных кнопок всякий раз,
                        // когда окно сдвинули.
                        let local = window.program_local(x, y);
                        // Единица — левая кнопка; правая приходит двойкой из
                        // разбора правой кнопки ниже. Перед нажатием —
                        // модификаторы (Ctrl+щелчок в «Файлах», 02.11).
                        window.push_event(WinEvent { kind: user_abi::WIN_MODS, code: program_mods(crate::input::modifiers()) as u32, x: 0, y: 0 });
                        window.push_event(WinEvent {
                            kind: WIN_POINTER,
                            code: 1,
                            x: local.0,
                            y: local.1,
                        });
                        pressed = Some(window.app);
                        false
                    }
                    // Телефон: в «Параметрах» нажатие — при отпускании и
                    // только если палец не ушёл (03.11, Роман: «при скролле
                    // задеваю сеть — и сразу пароль просит»).
                    Some(window) if theme::is_mobile() && window.app == App::Settings && !FORCE_CLICK.load(Ordering::Relaxed) => {
                        *PENDING_CLICK.lock() = Some((x, y));
                        false
                    }
                    Some(window) => {
                        if window.app.is_terminal() && window.term_select_start(x, y) {
                            SELECTING.store(true, Ordering::Relaxed);
                            SELECT_EDGE.store(false, Ordering::Relaxed);
                            SELECT_SCROLLED.store(false, Ordering::Relaxed);
                            *SELECT_POINT.lock() = (x, y);
                        }
                        window.handle_click(x, y);
                        request = window.took_request();
                        answer = window.take_answer();
                        let title = window.took_title_change();
                        let look = window.took_theme_change();
                        title_changed = title;
                        mode = window.took_mode_request();
                        look
                    }
                    None => false,
                };
                if let Some(pressed) = pressed {
                    desktop.capture(pressed, 1);
                }
                if let (Some(answer), Some(app)) = (answer, app) {
                    answer_dialog(desktop, app, answer);
                    log_focus(desktop);
                }
                // Смена вида — единственное, что окно меняет за своими
                // границами. Перекрашивать стол изнутри окна оно не может:
                // остальные окна, панель и обои принадлежат композитору,
                // и окно о них не знает.
                apply_look_change(desktop, changed, title_changed, status);
                if let Some(mode) = mode {
                    change_mode(desktop, mode, status);
                }
                if let Some(request) = request {
                    settings_request(desktop, request, status);
                }
            }
        }
        desktop.refresh_panel(status);
    }
}

/// Ответить диалогу: закрыть окно и, если это было «да» на вопрос о питании,
/// поднять просьбу выключиться.
///
/// Строки журнала те же, что были у ответа буквами: по ним стенд узнаёт,
/// что окно закрыто и чем.
///
/// Само выключение здесь **не** происходит. Эта функция работает под замком
/// рабочего стола, взятым с запрещёнными прерываниями, а выключение сбрасывает
/// том на диск и ждёт ответа контроллера — то есть ждёт прерывания, которого в
/// этом состоянии не будет. Поэтому здесь поднимается просьба, а гасит систему
/// задача (см. [`crate::power`]).
fn answer_dialog(desktop: &mut Compositor, app: App, answer: Answer) {
    // «Демонстрация экрана» (28.11): ответ ждёт портал ScreenCast.
    if app == App::SharePick {
        sharepick::answer(desktop, answer == Answer::Confirm);
        return;
    }
    if app == App::TabCloseAsk {
        if desktop.close(app) {
            kprintln!("  desktop     : closed '{}'", app.title());
        }
        if let Some(session) = TAB_CLOSE_ASKED.lock().take() {
            if answer == Answer::Confirm {
                kprintln!("  terminal    : closing tab {} with its programs", session + 1);
                request_tab(TabRequest::Close(session));
            } else {
                kprintln!("  terminal    : closing tab {} cancelled", session + 1);
            }
        }
        return;
    }
    if app == App::DeleteAsk {
        if desktop.close(app) {
            kprintln!("  desktop     : closed '{}'", app.title());
        }
        let entries = core::mem::take(&mut *DELETE_PENDING.lock());
        if EMPTY_PENDING.swap(false, Ordering::Relaxed) {
            if answer == Answer::Confirm {
                empty_trash(desktop);
            } else {
                kprintln!("  desktop     : emptying the trash cancelled");
            }
        } else if answer == Answer::Confirm && ERASE_PENDING.swap(false, Ordering::Relaxed) {
            erase_entries(desktop, &entries);
        } else if answer == Answer::Confirm {
            trash_entries(desktop, &entries);
        } else {
            ERASE_PENDING.store(false, Ordering::Relaxed);
            kprintln!("  desktop     : delete cancelled");
        }
        return;
    }
    if app == App::Hung {
        let target = *HUNG.lock();
        if desktop.close(app) {
            kprintln!("  desktop     : closed '{}'", app.title());
        }
        if let Some(target) = target {
            match answer {
                // Завершить: снимает задачу [`tick`] — вне замка стола.
                Answer::Confirm => {
                    if let App::Program(task, _) = target {
                        HUNG_KILL.store(task, Ordering::Relaxed);
                    }
                    // Не спрашивать снова, пока задачу снимают.
                    if let Some(window) = desktop.find(target) {
                        window.close_asked = 0;
                    }
                    kprintln!("  desktop     : ending the program that does not respond");
                }
                // Подождать — ещё столько же.
                _ => {
                    if let Some(window) = desktop.find(target) {
                        window.close_asked = crate::time::uptime_ms();
                    }
                    kprintln!("  desktop     : waiting for the program");
                }
            }
        }
        *HUNG.lock() = None;
        // Пока вопрос был открыт, сервер Wayland мог сказать о том же окне
        // снова — ответ уже дан.
        *UNANSWERED.lock() = None;
        return;
    }
    let choice = if app == App::OpenWith && answer == Answer::Open {
        desktop.find(app).and_then(|window| window.open_with_choice())
    } else {
        None
    };
    if desktop.close(app) {
        kprintln!("  desktop     : closed '{}'", app.title());
    }
    match (app.confirms_power(), answer) {
        // Programs are asked to close first (24.11); Shift held — at once.
        (Some(restart), Answer::Confirm) => {
            if crate::input::modifiers().contains(Modifiers::SHIFT) {
                crate::power::request(restart, crate::power::Source::Desktop);
            } else {
                crate::power::request_graceful(restart);
            }
        }
        (Some(_), Answer::Close) => kprintln!("  desktop     : '{}' cancelled", app.title()),
        _ => {}
    }
    // «ОК» в «Как открыть этот файл?»: открыть и, если отмечено, запомнить.
    if let Some((path, ext, command, always)) = choice {
        if always && !ext.is_empty() {
            match prefs::store_open_with(&ext, &command) {
                Ok(()) => kprintln!("  desktop     : .{ext} files open with '{command}'"),
                Err(err) => kprintln!("  desktop     : cannot remember the program for .{ext}: {err}"),
            }
        }
        open_file(desktop, &command, &path);
    }
}

/// Окно «Как открыть этот файл?» для `path` (макет 18). Программ нет — сказать
/// об этом и открыть в «Файлах», как раньше.
fn choose_program(desktop: &mut Compositor, path: &str) {
    // Все программы (22.11): подходящие первыми, затем «Программы Windows» и
    // свои программы — как «Выбрать другое приложение» Windows.
    let choices: alloc::vec::Vec<(String, String)> = openwith::handlers(path, true).into_iter().map(|handler| (handler.caption, handler.command)).collect();
    if choices.is_empty() {
        kprintln!("  desktop     : no program opens '{path}'");
        start(desktop, &alloc::format!("/bin/files {path}"));
        return;
    }
    if desktop.close(App::OpenWith) {
        kprintln!("  desktop     : closed '{}'", App::OpenWith.title());
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = sysconf::filetypes::extension(name);
    let spare = dialog::open_with_spare(choices.len()) * desktop.scale();
    let dialog = Dialog::OpenWith(dialog::OpenWith {
        path: String::from(path),
        ext,
        kind: sysconf::filetypes::kind_of(name, false),
        choices,
        selected: 0,
        always: true,
    });
    // Высота по числу программ (27.11), по центру той же рабочей области.
    let mut rect = layout(desktop, App::OpenWith);
    let spare = spare.min(rect.h / 2);
    rect.h -= spare;
    rect.y += (spare / 2) as i32;
    if let Some(window) = Window::dialog(App::OpenWith, rect, desktop.scale(), dialog) {
        desktop.push(window);
        kprintln!("  desktop     : opened '{}' for '{path}'", App::OpenWith.title());
        log_focus(desktop);
    }
}

/// Клавиши самого окна терминала (терминал T5), а не оболочки: прокрутка
/// вывода, копирование и вставка. `true` — клавиша съедена.
///
/// Сочетания — как в Windows Terminal: Shift+PgUp/PgDn листают страницу,
/// Ctrl+Shift+↑/↓ — строку, Ctrl+Shift+Home/End — в начало и в конец;
/// Ctrl+Shift+C копирует (просто Ctrl+C — тоже, если есть выделение, иначе
/// это прерывание), Ctrl+Shift+V, Ctrl+V и Shift+Insert вставляют. Любая
/// другая клавиша возвращает вид к живому экрану: набирают там.
fn terminal_key(desktop: &mut Compositor, event: KeyEvent) -> bool {
    let shift = event.mods.contains(Modifiers::SHIFT);
    let ctrl = event.mods.contains(Modifiers::CTRL);
    let Some(app) = desktop.front_terminal() else {
        return false;
    };
    let Some(window) = desktop.find(app) else {
        return false;
    };
    // Имя вкладки правят в полосе (20.11): клавиатура - полю.
    if window.renaming() {
        match window.rename_key(event.code, keymap::char_for(event)) {
            RenameStep::Done(session, name) => {
                kprintln!("  terminal    : tab {} named '{}'", session + 1, name);
                desktop.refresh_panel(&status_now());
            }
            RenameStep::Cancelled => kprintln!("  terminal    : tab rename cancelled"),
            RenameStep::Typing => {}
        }
        desktop.present();
        return true;
    }
    // Вкладки, как в Windows Terminal: Ctrl+Shift+T — новая, Ctrl+Shift+W —
    // закрыть, Ctrl+Tab и Ctrl+Shift+Tab — соседняя.
    if ctrl && shift && event.code == KeyCode::T {
        request_new_tab(Some(app));
        return true;
    }
    if ctrl && shift && event.code == KeyCode::W {
        if window.tab_sessions().len() > 1 {
            let session = window.active_session();
            ask_close_tab(desktop, session);
        }
        return true;
    }
    if ctrl && event.code == KeyCode::Tab {
        cycle_tab(desktop, !shift);
        return true;
    }
    let page = window.size_in_cells().1.saturating_sub(1).max(1) as i32;
    let scroll = match event.code {
        KeyCode::PageUp if shift => Some(page),
        KeyCode::PageDown if shift => Some(-page),
        KeyCode::Up if ctrl && shift => Some(1),
        KeyCode::Down if ctrl && shift => Some(-1),
        KeyCode::Home if ctrl && shift => Some(i32::MAX / 2),
        KeyCode::End if ctrl && shift => Some(-(i32::MAX / 2)),
        _ => None,
    };
    if let Some(rows) = scroll {
        if window.term_scroll(rows) {
            log_terminal_view(window);
        }
        desktop.present();
        return true;
    }
    let selection = window.term_selection();
    if event.code == KeyCode::C && ctrl && (shift || !selection.is_empty()) {
        if !selection.is_empty() {
            window.term_clear_selection();
            kprintln!("  terminal    : copied {} chars", selection.chars().count());
            clipboard::set_text(selection);
        }
        desktop.present();
        return true;
    }
    if (event.code == KeyCode::V && ctrl) || (event.code == KeyCode::Insert && shift && !ctrl) {
        window.term_scroll_to_bottom();
        desktop.present();
        paste_clipboard();
        return true;
    }
    let modifier = matches!(
        event.code,
        KeyCode::LeftShift
            | KeyCode::RightShift
            | KeyCode::LeftCtrl
            | KeyCode::RightCtrl
            | KeyCode::LeftAlt
            | KeyCode::RightAlt
            | KeyCode::LeftMeta
            | KeyCode::RightMeta
    );
    if !modifier && window.term_scroll_to_bottom() {
        log_terminal_view(window);
        desktop.present();
    }
    false
}

/// Где сейчас вид терминала — в журнал: снаружи прокрутку иначе видно только
/// на снимке.
fn log_terminal_view(window: &Window) {
    let (back, kept) = window.term_view();
    kprintln!("  terminal    : view {back} lines back of {kept}");
}

/// Набрать содержимое буфера обмена в терминал — нажатиями, как с клавиатуры.
/// Переводы строк становятся пробелами: вставка не должна запускать команды,
/// которых человек не видел.
fn paste_clipboard() {
    let text: String = clipboard::text()
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(PASTE_LIMIT)
        .collect();
    let text = text.trim_end();
    if text.is_empty() {
        return;
    }
    kprintln!("  terminal    : pasted {} chars", text.chars().count());
    queue_typing(text);
}

/// Набрать `text` в видимую вкладку терминала нажатиями (вставка; 14.12 -
/// и команда консольной программы пакета, [`run_in_terminal`]: там `\n` -
/// это Enter).
pub(crate) fn queue_typing(text: &str) {
    // Знак без клавиши ни в одной раскладке набрать нечем: о нём говорится,
    // а не теряется молча.
    let layout = keymap::layout();
    let mut skipped = 0usize;
    let chars: alloc::collections::VecDeque<char> = text
        .chars()
        .filter(|&ch| {
            let typed = ch == '\n' || keymap::code_for(ch, layout).is_some() || keymap::code_for(ch, layout.other()).is_some();
            if !typed {
                skipped += 1;
            }
            typed
        })
        .collect();
    if skipped > 0 {
        kprintln!("  terminal    : paste skips {skipped} chars without a key");
    }
    // Ctrl и Shift от Ctrl+Shift+V ещё зажаты: без отпускания вставленные
    // буквы приехали бы сочетаниями — «r» открывала поиск по истории, «t» —
    // новую вкладку (72b: выделение стенда захватило другие слова).
    {
        use crate::input::{self, KeyCode};
        for key in [KeyCode::LeftCtrl, KeyCode::RightCtrl, KeyCode::LeftShift, KeyCode::RightShift, KeyCode::LeftAlt, KeyCode::RightAlt] {
            input::post(key, false);
        }
    }
    let mut paste = PASTE.lock();
    if paste.len() + chars.len() > PASTE_LIMIT {
        return;
    }
    paste.extend(chars);
}

/// Подать в очередь ввода следующую порцию вставки (14.12). `room` — сколько
/// событий ещё помещается у получателя (очередь ввода, очередь вкладки,
/// терминал программы). `true` — что-то подано.
///
/// Зовёт первая вкладка оболочки, когда очередь ввода опустела
/// (`shell::next_key`): раскладка к этому мигу та, что оставила прошлая
/// порция, — Alt+Shift из очереди уже разобраны.
pub fn feed_paste(room: usize) -> bool {
    // Худший знак — восемь событий (Alt+Shift туда и Shift), и четыре в
    // запасе на возврат раскладки после порции.
    if room < 12 {
        return false;
    }
    let portion: String = {
        let mut paste = PASTE.lock();
        if paste.is_empty() {
            return false;
        }
        let count = ((room - 4) / 8).min(paste.len());
        paste.drain(..count).collect()
    };
    type_text(&portion, false);
    if !paste_pending() {
        kprintln!("  terminal    : paste typed");
    }
    true
}

/// Ждёт ли вставка набора.
#[must_use]
pub fn paste_pending() -> bool {
    !PASTE.lock().is_empty()
}

/// Бросить недонабранную вставку (строка редактора полна).
pub fn cancel_paste() {
    let left = {
        let mut paste = PASTE.lock();
        let left = paste.len();
        paste.clear();
        left
    };
    if left > 0 {
        kprintln!("  terminal    : paste stopped, {left} chars left");
    }
}

/// Чем эта клавиша приедет в окно программы, и приедет ли вообще.
///
/// Символ — если он у клавиши есть; иначе имя из договора — если оно ей выдано.
/// `None` означает «эта клавиша программам не обещана», и таких большинство.
///
/// Порядок именно такой: сначала символ. Обратный сделал бы `Delete` именем
/// даже там, где клавиатура шлёт за него `0x7F`, — и программа получала бы одну
/// и ту же клавишу то так, то эдак, в зависимости от того, пришла она с
/// терминала или с настоящей клавиатуры.
fn program_key(event: KeyEvent) -> Option<u32> {
    if let Some(symbol) = event.to_char() {
        return Some(symbol as u32);
    }
    // Ctrl с цифрой управляющего символа не даёт, а сочетание `Ctrl+1` в
    // программах есть. Символом идёт сама цифра; что Ctrl был зажат, программа
    // узнаёт из маски (фаза N7h).
    if event.mods.contains(Modifiers::CTRL) {
        if let Some(plain) = keymap::latin(event.code) {
            return Some(plain as u32);
        }
    }
    Some(match event.code {
        // Backspace и Escape раскладка символом не отдаёт — намеренно, см.
        // `keymap`, — а договор окон обещает их программам символами `0x08`
        // и `0x1B`: так их шлёт всякий терминал, и так их ждёт «Файлы». До
        // фазы С4 обе клавиши здесь терялись, и «вверх» по Backspace в окне
        // программы не работал ни разу — заметно это стало только со стенда.
        KeyCode::Backspace => 0x08,
        KeyCode::Escape => 0x1B,
        KeyCode::Left => user_abi::WIN_KEY_LEFT,
        KeyCode::Right => user_abi::WIN_KEY_RIGHT,
        KeyCode::Up => user_abi::WIN_KEY_UP,
        KeyCode::Down => user_abi::WIN_KEY_DOWN,
        KeyCode::Home => user_abi::WIN_KEY_HOME,
        KeyCode::End => user_abi::WIN_KEY_END,
        KeyCode::PageUp => user_abi::WIN_KEY_PAGE_UP,
        KeyCode::PageDown => user_abi::WIN_KEY_PAGE_DOWN,
        KeyCode::Delete => user_abi::WIN_KEY_DELETE,
        KeyCode::Menu => user_abi::WIN_KEY_MENU,
        // Фаза 68c: то, без чего не обходятся игры и горячие клавиши.
        KeyCode::Insert => user_abi::WIN_KEY_INSERT,
        KeyCode::F1 => user_abi::WIN_KEY_F1,
        KeyCode::F2 => user_abi::WIN_KEY_F1 + 1,
        KeyCode::F3 => user_abi::WIN_KEY_F1 + 2,
        KeyCode::F4 => user_abi::WIN_KEY_F1 + 3,
        KeyCode::F5 => user_abi::WIN_KEY_F1 + 4,
        KeyCode::F6 => user_abi::WIN_KEY_F1 + 5,
        KeyCode::F7 => user_abi::WIN_KEY_F1 + 6,
        KeyCode::F8 => user_abi::WIN_KEY_F1 + 7,
        KeyCode::F9 => user_abi::WIN_KEY_F1 + 8,
        KeyCode::F10 => user_abi::WIN_KEY_F1 + 9,
        KeyCode::F11 => user_abi::WIN_KEY_F1 + 10,
        KeyCode::F12 => user_abi::WIN_KEY_F12,
        KeyCode::LeftShift | KeyCode::RightShift => user_abi::WIN_KEY_SHIFT,
        KeyCode::LeftCtrl | KeyCode::RightCtrl => user_abi::WIN_KEY_CTRL,
        KeyCode::LeftAlt | KeyCode::RightAlt => user_abi::WIN_KEY_ALT,
        _ => return None,
    })
}

/// Модификаторы клавиши так, как их обещает договор окон.
fn program_mods(mods: Modifiers) -> i32 {
    let mut mask = 0;
    if mods.contains(Modifiers::SHIFT) {
        mask |= user_abi::WIN_MOD_SHIFT;
    }
    if mods.contains(Modifiers::CTRL) {
        mask |= user_abi::WIN_MOD_CTRL;
    }
    if mods.contains(Modifiers::ALT) {
        mask |= user_abi::WIN_MOD_ALT;
    }
    mask
}

/// Отдать событие активному окну.
fn route(desktop: &mut Compositor, event: KeyEvent, status: &Status) -> Option<KeyEvent> {
    // A key from the serial line (the harness, a cable) is the kernel shell's,
    // whatever window has the focus (25.11): a program window that took the
    // focus - a Wine/Proton window above all, which stays open for good -
    // swallowed every serial line, and the shell looked dead. Only the keys of
    // the terminal window itself (tabs, scrollback) still apply.
    if event.mods.contains(Modifiers::SERIAL) {
        if !matches!(desktop.focused_app(), Some(App::Terminal | App::TermWin(_)) | None) {
            let session = desktop.front_terminal().and_then(|app| desktop.find(app)).map_or(0, |window| window.active_session());
            ACTIVE_SESSION.store(session, Ordering::Relaxed);
            return Some(event);
        }
    }
    // Отпускание клавиши, нажатие которой досталось окну программы, — ему же
    // (фаза 62c), где бы ни был фокус теперь, и больше никому: оболочке оно
    // ни к чему, а нажатия она и не видела.
    if !event.pressed {
        if let Some((app, mut key)) = desktop.release_key(event.code) {
            key.kind = WIN_KEYUP;
            key.x = program_mods(event.mods);
            if let Some(window) = desktop.find(app) {
                window.push_event(key);
            }
            return None;
        }
    }
    // Диалог разбирает клавиши раньше остальных окон: набирать в нём нечего, а
    // ответ закрывает окно, и закрыть его может только стол.
    if let Some(app) = desktop.focused_app() {
        if app == App::About || app == App::OpenWith || app == App::Hung || app == App::DeleteAsk || app == App::TabCloseAsk || app == App::SharePick || app.confirms_power().is_some() {
            if event.pressed {
                // `Y` и `N` у вопроса о питании остались с тех пор, когда кнопок
                // не было: на них стоит стенд, а человеку они не мешают.
                let answer = match event.code {
                    KeyCode::Y if app.confirms_power().is_some() || app == App::DeleteAsk || app == App::TabCloseAsk => Some(Answer::Confirm),
                    KeyCode::N if app.confirms_power().is_some() || app == App::DeleteAsk || app == App::TabCloseAsk => Some(Answer::Close),
                    code => desktop.focused_mut().and_then(|window| {
                        window.handle_key(code);
                        window.take_answer()
                    }),
                };
                if let Some(answer) = answer {
                    answer_dialog(desktop, app, answer);
                    log_focus(desktop);
                    desktop.refresh_panel(status);
                }
                desktop.present();
            }
            return None;
        }
    }

    match desktop.focused_app() {
        // Окна оболочки может не быть вовсе (его закрыли) — тогда ввод всё
        // равно уходит ей: иначе система осталась бы без единственного места,
        // где можно набрать команду.
        Some(App::Terminal | App::TermWin(_)) | None => {
            // Клавиши - видимой вкладке активного окна терминала (20.11: окон
            // терминала может быть несколько).
            let session = desktop.front_terminal().filter(|_| desktop.focused_app().is_some()).and_then(|app| desktop.find(app)).map_or(0, |window| window.active_session());
            ACTIVE_SESSION.store(session, Ordering::Relaxed);
            if event.pressed && terminal_key(desktop, event) {
                return None;
            }
            Some(event)
        }
        // Окно программы получает символ, а не код клавиши; отпускание —
        // выше, по таблице нажатий. Клавише без символа даётся имя из договора — но только той, которой
        // это имя выдано: остальные (F-ряд, цифровой блок) событий по-прежнему
        // не дают. См. [`WinEvent::code`], там сказано, почему это честнее.
        Some(app @ App::Program(..)) => {
            // Окно сервера Wayland (фаза 71i): каждая клавиша — кодом evdev,
            // и нажатие, и отпускание; символы считает сам клиент по раскладке.
            if let Some(window) = desktop.find(app).filter(|window| window.raw_keys) {
                let key = WinEvent { kind: WIN_RAWKEY, code: event.code.evdev(), x: i32::from(event.pressed), y: 0 };
                window.push_event(key);
                return None;
            }
            if event.pressed {
                if let Some(code) = program_key(event) {
                    // Модификаторы и буква клавиши — фаза N7h: без них сочетание
                    // `Ctrl+H` не отличить от Backspace, а `Ctrl+O` в русской
                    // раскладке — от `Ctrl+щ`. См. [`WinEvent::y`].
                    let latin = keymap::latin(event.code).map_or(0, |ch| ch as i32);
                    let key = WinEvent { kind: WIN_KEY, code, x: program_mods(event.mods), y: latin };
                    if let Some(window) = desktop.find(app) {
                        window.push_event(key);
                        desktop.hold_key(event.code, app, key);
                    }
                }
            }
            None
        }
        Some(_) => {
            if event.pressed {
                let ch = keymap::char_for(event);
                let outcome = desktop.focused_mut().map(|window| {
                    let handled = window.handle_typed(event.code, ch, event.mods.contains(Modifiers::CTRL));
                    (
                        handled,
                        window.took_theme_change(),
                        window.took_title_change(),
                        window.took_mode_request(),
                        window.took_request(),
                    )
                });
                if let Some((handled, look, title, mode, request)) = outcome {
                    if let Some(request) = request {
                        settings_request(desktop, request, status);
                    }
                    // С клавиатуры вид меняется так же, как мышью: раньше
                    // тема, выбранная стрелками и Enter, перекрашивала одно
                    // окно, а стол оставался прежним до следующего щелчка.
                    apply_look_change(desktop, look, title, status);
                    if let Some(mode) = mode {
                        change_mode(desktop, mode, status);
                    }
                    if handled {
                        desktop.present();
                    }
                }
            }
            None
        }
    }
}

/// Сменить режим экрана по просьбе «Параметров» (фаза С6a) и сказать окну,
/// чем кончилось.
fn change_mode(desktop: &mut Compositor, (width, height): (u32, u32), status: &Status) {
    let outcome = switch_mode(desktop, width, height, status);
    if outcome.is_ok() {
        reset_screen_cost();
    }
    if let Err(why) = &outcome {
        kprintln!("  display     : {width}x{height} not set now: {why}");
    }
    if let Some(window) = desktop.find(App::Settings) {
        window.mode_applied((width, height), outcome);
    }
    desktop.present();
}

/// Переключить адаптер и перевезти на новый экран стол.
///
/// Порядок — от того, что может отказать без последствий, к тому, что
/// отменить нельзя: слои нового размера, адаптер, переезд стола.
fn switch_mode(desktop: &mut Compositor, width: u32, height: u32, status: &Status) -> Result<(), String> {
    // Мониторов несколько — меняется основной, остальные стоят, где стояли
    // (те, что были правее или ниже, сдвигаются на разницу размеров).
    let current = *FRAMEBUFFER.lock();
    let old = (current.width, current.height);
    let main = desktop_plan(&current, None).first().map(|p| p.backend);
    shift_registry(main, old, (width, height));
    let plan = desktop_plan(&current, Some((width, height)));
    let rects: Vec<Rect> = plan.iter().map(|p| p.rect).collect();
    let attempt = (|| {
        let layers = desktop
            .prepare_layout(&rects, 0)
            .ok_or_else(|| String::from("no memory for the new frame buffer"))?;
        let fb = crate::display::set_mode(&current, width, height).map_err(|err| alloc::format!("{err}"))?;
        // Размер буфера посчитан драйвером от того же режима, поэтому отказ
        // здесь — ошибка в драйвере, а не свойство машины. Сказать о ней всё
        // равно надо.
        if Screen::new(&fb).is_none() {
            return Err(String::from("the new frame buffer does not add up"));
        }
        Ok((layers, fb))
    })();
    let (layers, fb) = match attempt {
        Ok(done) => done,
        Err(why) => {
            // Адаптер не тронут — раскладка в реестре обратно.
            shift_registry(main, (width, height), old);
            return Err(why);
        }
    };
    *FRAMEBUFFER.lock() = fb;
    crate::console::adopt(&fb);
    // Драйвер мог дать не совсем то (NVIDIA — режим из паспорта монитора).
    if (fb.width, fb.height) != (width, height) {
        shift_registry(main, (width, height), (fb.width, fb.height));
    }
    adopt_plan(desktop, desktop_plan(&fb, None), Some((rects, layers)), status)?;

    kprintln!("  display     : {width}x{height} set now by {}", crate::display::driver());
    // Та же строка, что при запуске: по последней такой стенд наводит мышь.
    kprintln!(
        "  desktop     : {}x{}, ui scale {}, panel {} px",
        desktop.screen_width(),
        desktop.screen_height(),
        desktop.scale(),
        desktop.primary_rect().bottom() - desktop.work_bottom(),
    );
    for entry in desktop.buttons() {
        log_window(desktop, entry.app, entry.focused);
    }
    Ok(())
}

/// Монитор в раскладке стола: кто его показывает, место на столе (от
/// левого верхнего угла охватывающего прямоугольника) и картинка.
struct PlanEntry {
    backend: crate::display::outputs::Backend,
    rect: Rect,
    fb: boot_info::Framebuffer,
}

/// Раскладка стола по реестру мониторов: основной — первым, с картинкой
/// `primary` (размер — `size`, если он только будет выставлен), за ним
/// включённые мониторы с картинками.
///
/// Реестра нет (экран прошивки, stdvga, VMSVGA, ramfb) — один монитор в
/// (0, 0), ровно как до мониторов.
fn desktop_plan(primary: &boot_info::Framebuffer, size: Option<(u32, u32)>) -> Vec<PlanEntry> {
    use crate::display::outputs;
    let (pw, ph) = size.unwrap_or((primary.width, primary.height));
    let registry = outputs::list();
    // Основной — тот, чья картинка и есть буфер стола (NVIDIA), иначе тот,
    // кого реестр так назвал (virtio-gpu: выход 0, его буфер у стола).
    let main = registry
        .iter()
        .position(|o| o.surface.is_some_and(|s| s.base == primary.base))
        .or_else(|| registry.iter().position(|o| o.primary && o.enabled));
    let mut plan = Vec::new();
    let (px, py) = main.map_or((0, 0), |i| (registry[i].x, registry[i].y));
    plan.push(PlanEntry {
        backend: main.map_or_else(primary_backend, |i| registry[i].backend),
        rect: Rect::new(px, py, pw, ph),
        fb: *primary,
    });
    for (i, o) in registry.iter().enumerate() {
        if Some(i) == main || !o.enabled || plan.len() >= compositor::MAX_OUTPUTS {
            continue;
        }
        // Та же память, что у основного, — второй раз её не выводить.
        let Some(fb) = o.surface.filter(|s| s.base != primary.base) else { continue };
        plan.push(PlanEntry { backend: o.backend, rect: Rect::new(o.x, o.y, fb.width, fb.height), fb });
    }
    // Мониторы не должны налезать друг на друга: налезли (раскладку не
    // задавали, а основной вырос) — остальные встают в ряд справа от него.
    let overlaps = plan.iter().enumerate().any(|(i, a)| plan.iter().skip(i + 1).any(|b| !a.rect.intersect(&b.rect).is_empty()));
    if overlaps {
        let mut x = plan[0].rect.right();
        for entry in plan.iter_mut().skip(1) {
            entry.rect.x = x;
            entry.rect.y = py;
            x += entry.rect.w as i32;
        }
    } else if plan.len() > 1 && plan.iter().enumerate().any(|(i, a)| !plan.iter().enumerate().any(|(j, b)| i != j && touches(a.rect, b.rect))) {
        // Щель между мониторами (железо Романа, 20.11: раскладка, сохранённая
        // при 1280×720 прошивки, после 2560×1440 оставила второй монитор в
        // 3840 — 1280 точек пустоты, куда уезжал Dock). Мониторы встают
        // вплотную в прежнем порядке слева направо, реестр — вместе с ними.
        let mut order: Vec<usize> = (0..plan.len()).collect();
        order.sort_by_key(|&i| (plan[i].rect.x, plan[i].rect.y));
        let mut x = plan[order[0]].rect.x;
        for &i in &order {
            plan[i].rect.x = x;
            plan[i].rect.y = py;
            x += plan[i].rect.w as i32;
            let (nx, ny, backend) = (plan[i].rect.x, plan[i].rect.y, plan[i].backend);
            outputs::update(backend, |out| {
                out.x = nx;
                out.y = ny;
            });
        }
        kprintln!("  desktop     : monitor layout had gaps -- packed edge to edge");
    }
    // Стол начинается в левом верхнем углу охватывающего прямоугольника.
    let min_x = plan.iter().map(|p| p.rect.x).min().unwrap_or(0);
    let min_y = plan.iter().map(|p| p.rect.y).min().unwrap_or(0);
    for entry in &mut plan {
        entry.rect = entry.rect.translate(-min_x, -min_y);
    }
    plan
}

/// Мониторы соприкасаются краями (общий отрезок стороны).
fn touches(a: Rect, b: Rect) -> bool {
    let side = (a.right() == b.x || b.right() == a.x) && a.y < b.bottom() && b.y < a.bottom();
    let stack = (a.bottom() == b.y || b.bottom() == a.y) && a.x < b.right() && b.x < a.right();
    side || stack
}

/// Основной монитор сменил размер `from` → `to`: мониторы правее и ниже
/// него сдвигаются на разницу, чтобы раскладка не разъехалась щелью или
/// наложением.
fn shift_registry(primary: Option<crate::display::outputs::Backend>, from: (u32, u32), to: (u32, u32)) {
    use crate::display::outputs;
    let Some(primary) = primary else { return };
    let registry = outputs::list();
    let Some(main) = registry.iter().find(|o| o.backend == primary) else { return };
    let (right, bottom) = (main.x + from.0 as i32, main.y + from.1 as i32);
    let (dx, dy) = (to.0 as i32 - from.0 as i32, to.1 as i32 - from.1 as i32);
    for o in &registry {
        if o.backend == primary {
            continue;
        }
        let (nx, ny) = (if o.x >= right { o.x + dx } else { o.x }, if o.y >= bottom { o.y + dy } else { o.y });
        if (nx, ny) != (o.x, o.y) {
            outputs::update(o.backend, |out| {
                out.x = nx;
                out.y = ny;
            });
        }
    }
    outputs::update(primary, |out| {
        let refresh = out.current.map_or(60_000, |c| c.2);
        out.current = Some((to.0, to.1, refresh));
    });
}

/// Перевезти стол на раскладку `plan`. `prepared` — слои, уже собранные под
/// какие-то места: подходят, если места те же, иначе собираются заново.
fn adopt_plan(
    desktop: &mut Compositor,
    plan: Vec<PlanEntry>,
    prepared: Option<(Vec<Rect>, compositor::Layers)>,
    status: &Status,
) -> Result<(), String> {
    let rects: Vec<Rect> = plan.iter().map(|p| p.rect).collect();
    let layers = match prepared {
        Some((was, layers)) if was == rects => layers,
        _ => desktop.prepare_layout(&rects, 0).ok_or_else(|| String::from("no memory for the desktop of these monitors"))?,
    };
    let mut slots = Vec::new();
    for (i, entry) in plan.into_iter().enumerate() {
        let screen = Screen::new(&entry.fb).ok_or_else(|| alloc::format!("the picture of {:?} does not add up", entry.backend))?;
        slots.push(compositor::OutputSlot { screen, rect: entry.rect, backend: entry.backend, primary: i == 0 });
    }
    let count = slots.len();
    desktop.adopt_outputs(slots, layers, status);
    // Основной монитор мог смениться размером (NVIDIA: 1280×720 прошивки →
    // 2560×1440) — масштаб «Авто» заново от него.
    apply_scale(desktop, status);
    remember_sizes(desktop);
    if count > 1 {
        log_outputs(desktop);
    }
    Ok(())
}

/// Масштаб стола по выбору человека («Авто» — от основного монитора) —
/// сразу, на всё: стол, окна ядра и программы (им — через `SysInfo`).
fn apply_scale(desktop: &mut Compositor, status: &Status) {
    let p = desktop.primary_rect();
    let scale = theme::geometry_scale_for(theme::scale_choice(), p.w, p.h);
    // Ряд шрифта под дробный масштаб — с диска, до перестройки окон: иначе
    // первый кадр нарисовал бы ближайшим встроенным.
    load_font_pack(scale);
    desktop.set_scale(scale, status);
    APPLIED_SCALE.store(desktop.scale().pct(), Ordering::Relaxed);
    remember_sizes(desktop);
}

/// Размеры, которые спрашивают без захвата стола: окно оболочки в знаках,
/// основной монитор, весь стол.
fn remember_sizes(desktop: &mut Compositor) {
    let cells = match desktop.front_terminal().and_then(|app| desktop.find(app)) {
        Some(window) => window.size_in_cells(),
        None => (0, 0),
    };
    SHELL_CELLS.store((u64::from(cells.0) << 32) | u64::from(cells.1), Ordering::Relaxed);
    SCREEN_SIZE.store(
        (u64::from(desktop.screen_width()) << 32) | u64::from(desktop.screen_height()),
        Ordering::Relaxed,
    );
    let (w, h) = desktop.desktop_size();
    DESKTOP_SIZE.store((u64::from(w) << 32) | u64::from(h), Ordering::Relaxed);
}

/// Мониторы стола — в журнал (по этим строкам стенд узнаёт раскладку).
fn log_outputs(desktop: &Compositor) {
    let (w, h) = desktop.desktop_size();
    let rects = desktop.output_rects();
    kprintln!("  desktop     : {} outputs, desktop {w}x{h}", rects.len());
    for (i, r) in rects.iter().enumerate() {
        kprintln!(
            "  desktop     : output {i} at {},{} {}x{}{}",
            r.x,
            r.y,
            r.w,
            r.h,
            if *r == desktop.primary_rect() { " (primary)" } else { "" }
        );
    }
}

/// Подключить к столу мониторы, которые реестр узнал после его запуска
/// (16.11): остальные выходы virtio-gpu получают картинки, и стол
/// растягивается на все. Зовётся при загрузке, когда реестр заполнен.
pub fn attach_outputs() {
    let attached = crate::display::outputs::attach_secondary();
    // Раскладка, подтверждённая в «Параметрах» (строка `outputs=`), — поверх
    // той, что выходы получили сами: сначала они зажигаются как обычно (если
    // сохранённая окажется негодной, стол всё равно на всех мониторах), потом
    // стол переезжает на сохранённую.
    if let Some(plan) = saved_layout() {
        kprintln!("  outputs     : saved layout for {} output(s)", plan.len());
        LAYOUT_REQUEST.lock().replace(Some(plan));
        return;
    }
    if attached == 0 {
        return;
    }
    LAYOUT_REQUEST.lock().replace(None);
}

/// План стола из сохранённой раскладки (`outputs=` в `desktop.cfg`) для
/// мониторов, которые сейчас в реестре. `None` — сохранённой раскладки нет,
/// ни один монитор в ней не узнан или из неё не выходит ровно один
/// включённый основной: тогда остаётся раскладка по умолчанию.
///
/// Монитор узнаётся по паспорту ([`crate::display::outputs::keys`]); режим —
/// сохранённый, если монитор его ещё предлагает, иначе родной. Монитор, о
/// котором в записи ничего нет (подключили новый), встаёт справа от
/// остальных.
#[must_use]
pub fn saved_layout() -> Option<Vec<LayoutEntry>> {
    use crate::display::outputs::{self, default_mode, mode_or_default};
    let saved = outputs::saved();
    if saved.is_empty() {
        return None;
    }
    let registry = outputs::list();
    let keys = outputs::keys(&registry);
    let mut plan: Vec<LayoutEntry> = Vec::new();
    let mut unknown: Vec<usize> = Vec::new();
    for (o, key) in registry.iter().zip(&keys) {
        match saved.iter().find(|s| s.key == *key) {
            Some(s) => {
                let (w, h, refresh_mhz) = mode_or_default(o, s.w, s.h, s.refresh_mhz);
                plan.push(LayoutEntry { backend: o.backend, x: s.x, y: s.y, w, h, refresh_mhz, enabled: s.enabled, primary: s.primary && s.enabled });
            }
            None => {
                let (w, h, refresh_mhz) = default_mode(o);
                unknown.push(plan.len());
                plan.push(LayoutEntry { backend: o.backend, x: 0, y: 0, w, h, refresh_mhz, enabled: o.enabled, primary: false });
            }
        }
    }
    if unknown.len() == plan.len() || plan.iter().filter(|e| e.primary).count() != 1 {
        return None;
    }
    for i in unknown {
        let me = plan[i].backend;
        let right = plan.iter().filter(|e| e.enabled && e.backend != me).map(|e| e.x + e.w as i32).max().unwrap_or(0);
        let top = plan.iter().find(|e| e.primary).map_or(0, |e| e.y);
        plan[i].x = right;
        plan[i].y = top;
    }
    Some(plan)
}

/// Монитор в раскладке, которую заказывают «Параметры» (или команда
/// `outputs set`): место в координатах реестра (основной в (0, 0), прочие
/// где угодно вокруг), режим, включён ли, основной ли.
#[derive(Clone, Copy, Debug)]
pub struct LayoutEntry {
    pub backend: crate::display::outputs::Backend,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub refresh_mhz: u32,
    pub enabled: bool,
    pub primary: bool,
}

/// Заказ раскладки столу: `Some(None)` — перечитать реестр как есть,
/// `Some(Some(план))` — выставить режимы и места. Исполняет [`tick`]: стол в
/// этот миг может быть занят, а режимы меняются только под ним.
static LAYOUT_REQUEST: SpinLock<Option<Option<Vec<LayoutEntry>>>> = SpinLock::new(None);

/// Заказать раскладку мониторов (см. [`LayoutEntry`]); итог — строкой в
/// журнале (`desktop : layout applied` или `layout refused: …`).
pub fn apply_layout(plan: Vec<LayoutEntry>) {
    LAYOUT_REQUEST.lock().replace(Some(plan));
}

/// 11.12: the screen of a remote desktop session asked by `rdpd`
/// (`CAP_REMOTE_SCREEN`): `Some(Some(monitors))` — the desktop onto virtual
/// monitors at these places (primary first), `Some(None)` — back to the
/// physical ones. Run by [`tick`], as a layout.
static REMOTE_SCREEN_REQUEST: SpinLock<Option<Option<Vec<Rect>>>> = SpinLock::new(None);

/// Ask the desktop for a remote session's screen (see [`REMOTE_SCREEN_REQUEST`]).
pub fn request_remote_screen(monitors: Option<Vec<Rect>>) {
    REMOTE_SCREEN_REQUEST.lock().replace(monitors);
}

/// 12.12: what the lock screen of a locked remote session answered. A
/// sign-in takes the computer back: the capture ends at once, `rdpd` ends
/// the session (`CAP_REMOTE_TAKEN`), the desktop returns to the monitors
/// unlocked.
fn console_outcome(desktop: &mut Compositor, outcome: lock::Outcome, status: &Status) {
    match outcome {
        lock::Outcome::Unlock => {
            kprintln!("  desktop     : signed in at the computer during the remote session: the session is taken over and ends");
            capture::take_over_remote();
            desktop.drop_console();
            if !run_remote_screen(desktop, None, status) {
                request_remote_screen(None);
            }
            desktop.refresh_panel(status);
            desktop.present();
        }
        lock::Outcome::Power => {
            kprintln!("  desktop     : shutdown from the lock screen of the remote session");
            crate::power::request(false, crate::power::Source::Desktop);
        }
        _ => {}
    }
}

/// Carry out a [`request_remote_screen`]; `false` — not possible this
/// moment (no memory for the desktop of the physical monitors), ask again.
fn run_remote_screen(desktop: &mut Compositor, wanted: Option<Vec<Rect>>, status: &Status) -> bool {
    match wanted {
        Some(rects) => {
            let format = if mini_ui::format_code() == mini_ui::PIXEL_RGB { boot_info::PixelFormat::Rgb } else { boot_info::PixelFormat::Bgr };
            let who = capture::remote_client().unwrap_or_default();
            match desktop.enter_remote(&rects, format, &who, status) {
                Ok(()) => {
                    apply_scale(desktop, status);
                    remember_sizes(desktop);
                    let (w, h) = desktop.desktop_size();
                    kprintln!(
                        "  desktop     : remote session screen {w}x{h}, {} monitor(s), panel {} px, ui scale {}",
                        rects.len(),
                        desktop.primary_rect().bottom() - desktop.work_bottom(),
                        desktop.scale()
                    );
                }
                Err(why) => kprintln!("  desktop     : remote session screen refused: {why}"),
            }
            true
        }
        None => {
            if !desktop.remote_screen() {
                return true;
            }
            if !desktop.leave_remote(status) {
                kprintln!("  desktop     : no memory to bring the monitors back yet, trying again");
                return false;
            }
            apply_scale(desktop, status);
            remember_sizes(desktop);
            let (w, h) = desktop.desktop_size();
            kprintln!("  desktop     : remote session screen closed, the monitors back: desktop {w}x{h}, ui scale {}", desktop.scale());
            true
        }
    }
}

/// Исполнить заказ раскладки.
fn run_layout(desktop: &mut Compositor, plan: Option<Vec<LayoutEntry>>, status: &Status) -> Result<(), String> {
    use crate::display::outputs::{self, Backend};
    let current = *FRAMEBUFFER.lock();
    let Some(plan) = plan else {
        return adopt_plan(desktop, desktop_plan(&current, None), None, status);
    };
    let enabled: Vec<&LayoutEntry> = plan.iter().filter(|e| e.enabled).collect();
    let primaries = enabled.iter().filter(|e| e.primary).count();
    if primaries != 1 {
        return Err(alloc::format!("{primaries} primary monitors enabled, need exactly one"));
    }
    if enabled.len() > compositor::MAX_OUTPUTS {
        return Err(String::from("too many monitors"));
    }
    // Память — до того, как тронут адаптер (как у смены режима): места
    // стола уже известны из плана.
    let min_x = enabled.iter().map(|e| e.x).min().unwrap_or(0);
    let min_y = enabled.iter().map(|e| e.y).min().unwrap_or(0);
    let mut ordered: Vec<&LayoutEntry> = enabled.iter().filter(|e| e.primary).copied().collect();
    ordered.extend(enabled.iter().filter(|e| !e.primary).copied());
    let rects: Vec<Rect> = ordered.iter().map(|e| Rect::new(e.x - min_x, e.y - min_y, e.w, e.h)).collect();
    let layers = desktop.prepare_layout(&rects, 0).ok_or_else(|| String::from("no memory for the desktop of these monitors"))?;

    let registry = outputs::list();
    // Сначала гасятся выключенные: их память нужна включаемым.
    for e in plan.iter().filter(|e| !e.enabled) {
        if registry.iter().any(|o| o.backend == e.backend && (o.enabled || o.surface.is_some())) {
            outputs::release_output(e.backend);
            kprintln!("  outputs     : {:?} switched off", e.backend);
        }
    }
    // Кто основной сейчас: его картинка — буфер стола, а в реестре у
    // virtio-gpu её нет (выход 0 заведён до реестра).
    let old_main = registry.iter().find(|o| o.primary && o.enabled).map_or_else(primary_backend, |o| o.backend);
    let mut primary_fb = current;
    for e in &ordered {
        let known = registry.iter().find(|o| o.backend == e.backend);
        // Та же частота — или её не просили. 16.11: 180 Гц из «Параметров»
        // сохранились, а карта осталась на 60 — сверялся только размер.
        let same_rate = e.refresh_mhz == 0
            || known.and_then(|o| o.current).is_none_or(|(_, _, r)| r.abs_diff(e.refresh_mhz) <= 20);
        let ready = known.and_then(|o| o.surface).filter(|s| (s.width, s.height) == (e.w, e.h) && same_rate);
        let fb = if let Some(fb) = ready {
            // Режим тот же — картинка та же.
            fb
        } else if e.backend == old_main && (current.width, current.height) == (e.w, e.h) && same_rate {
            current
        } else if e.backend == Backend::Firmware {
            // Экран без нескольких выходов (stdvga, VMSVGA, ramfb, Intel):
            // прежний путь смены режима.
            crate::display::set_mode(&current, e.w, e.h).map_err(|err| alloc::format!("{err}"))?
        } else {
            outputs::set_output_mode(e.backend, e.w, e.h, e.refresh_mhz).map_err(|err| alloc::format!("{:?}: {err}", e.backend))?
        };
        if e.primary {
            primary_fb = fb;
        }
        kprintln!("  outputs     : {:?} {}x{} at {},{}{}", e.backend, fb.width, fb.height, e.x, e.y, if e.primary { " (primary)" } else { "" });
    }
    // Реестр — новая раскладка; основной — один.
    for e in &plan {
        outputs::update(e.backend, |out| {
            out.x = e.x;
            out.y = e.y;
            out.primary = e.primary && e.enabled;
            if e.enabled {
                out.enabled = true;
            }
        });
    }
    if primary_fb.base != current.base || (primary_fb.width, primary_fb.height) != (current.width, current.height) {
        *FRAMEBUFFER.lock() = primary_fb;
        crate::console::adopt(&primary_fb);
    }
    adopt_plan(desktop, desktop_plan(&primary_fb, None), Some((rects, layers)), status)?;
    kprintln!(
        "  desktop     : {}x{}, ui scale {}, panel {} px",
        desktop.screen_width(),
        desktop.screen_height(),
        desktop.scale(),
        desktop.primary_rect().bottom() - desktop.work_bottom(),
    );
    Ok(())
}

/// Перекрасить стол после того, как «Параметры» сменили тему, акцент, обои или
/// высоту заголовка.
fn apply_look_change(desktop: &mut Compositor, look: bool, title: bool, status: &Status) {
    if title {
        kprintln!("  desktop     : title bar {} px", theme::title_h());
        desktop.retitle_all(status);
    } else if look {
        kprintln!(
            "  desktop     : theme {}, accent {}, wallpaper {}",
            if theme::is_dark() { "dark" } else { "light" },
            theme::accent().tag(),
            theme::wallpaper().tag()
        );
        desktop.restyle(status);
    }
}

/// `ui taskbar …` и `ui start …` оболочки (20.11): сменить вид панели и
/// «Пуска» без «Параметров» — так их меняет стенд.
pub fn taskbar_command(words: &str) {
    let status = status_now();
    if words.trim() == "settings" {
        with_desktop(|desktop| {
            open_settings(desktop, Section::Dock, &status);
            desktop.present();
        });
        return;
    }
    deskcfg::command(words);
    with_desktop(|desktop| {
        desktop.refresh_panel(&status);
        desktop.present();
        // Where the tray icons are now (24.11) — the bench aims at them.
        for spot in desktop.tray_spots() {
            kprintln!("  desktop     : start spot {spot}");
        }
    });
}

/// `ui scale auto|100|125|150|175|200`: выбрать масштаб, как в «Параметрах», и сразу
/// применить ко всему столу (стенд, 20.11).
pub fn scale_command(word: &str) {
    let Some(choice) = theme::scale_choice_from_tag(word) else {
        kprintln!("  desktop     : ui scale: auto, 100, 125, 150, 175 or 200");
        return;
    };
    theme::set_scale_choice(choice);
    if let Err(err) = prefs::store_scale(choice) {
        kprintln!("  desktop     : scale not saved: {err}");
    }
    let status = status_now();
    with_desktop(|desktop| {
        apply_scale(desktop, &status);
        kprintln!("  desktop     : scale {} -> ui scale {}", theme::scale_choice_tag(choice), desktop.scale());
        desktop.present();
    });
}

pub fn start_command(words: &str) {
    let status = status_now();
    // `ui start settings` — страница «Пуск»; `... display` — «Дисплей»
    // (масштаб, стенд scale-live 20.11).
    if let Some(rest) = words.trim().strip_prefix("settings") {
        let section = if rest.trim() == "display" { Section::Display } else { Section::Start };
        with_desktop(|desktop| {
            open_settings(desktop, section, &status);
            desktop.present();
        });
        return;
    }
    deskcfg::start_command(words);
    with_desktop(|desktop| {
        desktop.reload_menu();
    });
}

/// Страница «Параметров» по имени (П3, 20.11): наши ключи и привычные имена
/// `ms-settings:` Windows — для `ui open settings <имя>` и «Выполнить».
fn section_named(name: &str) -> Option<Section> {
    let name = name.trim().trim_start_matches("ms-settings:").trim_start_matches("settings:").to_ascii_lowercase();
    Some(match name.as_str() {
        "" | "home" => Section::Home,
        "system" => Section::System,
        "display" | "screen" | "easeofaccess" | "easeofaccess-display" => Section::Display,
        "power" | "powersleep" | "batterysaver" => Section::Power,
        "storage" | "storagesense" => Section::Storage,
        "about" => Section::About,
        // 29.11: ms-settings:remotedesktop.
        "remote" | "remotedesktop" | "rdp" => Section::Remote,
        // 21.12: «Для разработчиков» (ms-settings:developers).
        "developers" | "developer" | "devmode" | "ddk" => Section::Developers,
        "sound" | "sounds" | "apps-volume" => Section::Sound,
        "devices" | "mousetouchpad" | "mouse" | "bluetooth" | "printers" => Section::Devices,
        "keyboard" | "typing" | "regionlanguage" | "language" => Section::Keyboard,
        "usb" | "autoplay" => Section::Usb,
        "network" | "network-status" | "network-ethernet" | "network-proxy" => Section::Network,
        // 03.12: Wi-Fi of the PC; on the phone it stays on «Сеть».
        "network-wifi" | "wifi" if !theme::is_mobile() => Section::Wifi,
        "network-wifi" | "wifi" => Section::Network,
        "network-wifisettings" | "wifi-known" => Section::WifiKnown,
        "wifi-properties" | "wifi-hardware" => Section::WifiProps,
        "sharing" | "advancedsharing" | "network-advancedsharing" | "network-advancedsettings" => Section::Sharing,
        "personal" | "personalization" => Section::Personal,
        "wallpaper" | "personalization-background" | "background" => Section::Wallpaper,
        "colors" | "personalization-colors" => Section::Colors,
        "appearance" | "themes" | "personalization-themes" => Section::Appearance,
        "lockscreen" | "lock" | "personalization-lock" | "screensaver" => Section::LockScreen,
        "dock" | "taskbar" => Section::Dock,
        "start" | "personalization-start" => Section::Start,
        "explorer" | "folders" => Section::Explorer,
        "apps" | "appsfeatures" | "startupapps" => Section::Apps,
        "packages" | "optionalfeatures" => Section::Packages,
        // 21.12: network components (Proton, Wine, Chromium, OBS, VLC).
        "components" | "network-components" => Section::Components,
        "services" => Section::Services,
        "defaultapps" => Section::DefaultApps,
        "accounts" | "yourinfo" | "otherusers" | "signinoptions" => Section::Accounts,
        "time" | "dateandtime" | "region" => Section::Time,
        "privacy" => Section::Privacy,
        "update" | "windowsupdate" | "windowsupdate-optionalupdates" | "optionalupdates" | "drivers" => Section::Update,
        "recovery" => Section::Recovery,
        _ => return None,
    })
}

/// `ui open settings [страница]`, `ui open terminal`, `ui open about` —
/// окно стола по просьбе программы (П3, 20.11). Программа сама открыть окно
/// ядра не может; «Администрирование» и «Выполнить» просят об этом через
/// `SYS_KERNEL_COMMAND` (эта команда разрешена и не root: она лишь
/// показывает окно, то же, что щелчок в «Пуске»).
pub fn open_command(words: &str) -> Result<String, String> {
    let mut parts = words.split_whitespace();
    let what = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("");
    let status = status_now();
    match what {
        "settings" => {
            let Some(section) = section_named(rest) else {
                return Err(alloc::format!("no settings page '{rest}'"));
            };
            with_desktop(|desktop| {
                open_settings(desktop, section, &status);
                desktop.present();
            });
            Ok(alloc::format!("settings {section:?}"))
        }
        // «Параметры значков рабочего стола» (24.11).
        "deskicons" => {
            with_desktop(|desktop| open_desktop_icons_dialog(desktop));
            Ok(String::from(what))
        }
        // 23.12: «Панель управления» of the pages of «Параметры».
        "control" => {
            with_desktop(|desktop| {
                run_choice(desktop, panel::Choice::Program("control", ""));
                desktop.present();
            });
            Ok(String::from(what))
        }
        "terminal" | "about" => {
            let app = if what == "terminal" { App::Terminal } else { App::About };
            with_desktop(|desktop| {
                launch(desktop, app);
                kprintln!("  desktop     : {app:?} opened on request");
                desktop.refresh_panel(&status);
                desktop.present();
            });
            Ok(String::from(what))
        }
        // 23.12, «Удалённый доступ»: a bookmark opens the terminal with the
        // OpenSSH client of the nodejs package. Only the words of an address,
        // a login and a port reach the line (no spaces, quotes or `;`).
        "ssh" | "sftp" => {
            let args: Vec<&str> = core::iter::once(rest).chain(parts).filter(|word| !word.is_empty()).collect();
            let fine = |word: &&str| word.len() <= 128 && word.bytes().all(|b| b.is_ascii_alphanumeric() || b".@_:-".contains(&b));
            if args.is_empty() || !args.iter().all(fine) {
                return Err(alloc::format!("{what}: only an address, a login and -p PORT"));
            }
            let client = alloc::format!("/opt/nodejs/bin/{what}");
            if !matches!(crate::fs::read(&client, 1), Some(Ok(_))) {
                return Err(alloc::format!("{what}: no {client} (the OpenSSH client comes with the nodejs package)"));
            }
            let line = alloc::format!("{client} {}", args.join(" "));
            with_desktop(|desktop| {
                run_in_terminal(desktop, &line);
                desktop.present();
            });
            Ok(alloc::format!("{what} in the terminal"))
        }
        _ => Err(alloc::format!("unknown window '{what}' (settings [page] | terminal | about | ssh ARGS | sftp ARGS)")),
    }
}

/// Открыть или закрыть меню запуска.
fn toggle_menu(desktop: &mut Compositor, status: &Status) {
    // Открывается — значит пересобирается (фаза N8): пакет, поставленный после
    // запуска стола, обязан появиться в «Пуске» при следующем открытии, а не
    // после перезагрузки.
    if !desktop.menu_open() {
        desktop.reload_menu();
    }
    let Some(menu) = desktop.menu_mut() else {
        return;
    };
    let opened = menu.toggle();
    let packages = if opened { menu.package_names() } else { String::new() };
    kprintln!(
        "  desktop     : menu {}",
        if opened { "opened" } else { "closed" }
    );
    if !packages.is_empty() {
        kprintln!("  desktop     : start menu offers packages: {packages}");
    }
    // Где что стоит — для стенда (`Aim::Spot`).
    if opened {
        if let Some(menu) = desktop.menu_mut() {
            for spot in menu.spots() {
                kprintln!("  desktop     : start spot {spot}");
            }
        }
    }
    if !opened {
        // Закрытое меню надо стереть: под ним фон и окна, которые никто не
        // перерисовывал, — они не «изменились», но их снова видно.
        desktop.mark_menu_area();
    }
    desktop.refresh_panel(status);
    desktop.present();
}

/// Разобрать клавишу, пока меню открыто.
fn handle_menu(desktop: &mut Compositor, event: KeyEvent, status: &Status) {
    let code = event.code;
    let Some(menu) = desktop.menu_mut() else {
        return;
    };

    let mut launching = None;
    let mut closed = false;
    // Классика (22.11): каскад Windows 98 ходит стрелками по уровням.
    if menu.is_classic() {
        let ch = keymap::char_for(event).filter(|_| !event.mods.contains(Modifiers::CTRL) && !event.mods.contains(Modifiers::ALT));
        match menu.classic_key(code, ch) {
            panel::ClassicKey::Ignored => return,
            panel::ClassicKey::Stay => {}
            panel::ClassicKey::Launch(choice) => {
                menu.close();
                closed = true;
                launching = Some(choice);
            }
            panel::ClassicKey::Close => {
                menu.close();
                closed = true;
            }
        }
        if closed {
            kprintln!("  desktop     : menu closed");
            desktop.mark_menu_area();
        }
        if let Some(choice) = launching {
            run_choice(desktop, choice);
        }
        desktop.refresh_panel(status);
        desktop.present();
        return;
    }
    match code {
        KeyCode::Up | KeyCode::Left => menu.move_selection(false),
        KeyCode::Down | KeyCode::Right => menu.move_selection(true),
        // Поиск (72f): набранное отбирает программы, Backspace стирает.
        KeyCode::Backspace => {
            if menu.backspace() {
                kprintln!("  desktop     : menu search '{}'", menu.query());
            }
        }
        KeyCode::Enter => {
            launching = menu.selection();
            menu.close();
            closed = true;
        }
        // Escape сперва закрывает всплывшее над «Пуском» меню (20.11).
        KeyCode::Escape if menu.dismiss_popup() => {}
        KeyCode::Escape | KeyCode::LeftMeta | KeyCode::RightMeta | KeyCode::F1 => {
            menu.close();
            closed = true;
        }
        _ => match keymap::char_for(event) {
            Some(ch) if !event.mods.contains(Modifiers::CTRL) && !event.mods.contains(Modifiers::ALT) && menu.type_char(ch) => {
                kprintln!("  desktop     : menu search '{}'", menu.query());
            }
            _ => return,
        },
    }

    if closed {
        kprintln!("  desktop     : menu closed");
        desktop.mark_menu_area();
    }
    if let Some(choice) = launching {
        run_choice(desktop, choice);
    }
    desktop.refresh_panel(status);
    desktop.present();
}

/// Выполнить то, что выбрали в меню запуска.
///
/// Окно стола открывается здесь же, а программа третьего кольца запускается.
///
/// Терминал при этом **не** поднимается. До фазы С3 поднимался: в меню стояли
/// и консольные программы, которые говорят строками, и без поднятого терминала
/// их ответа не было видно. Теперь в меню только программы с окном, и терминал,
/// выскочивший поверх их окна, выглядел бы как ошибка. Ждать программу нельзя —
/// этот код работает внутри разбора события ввода.
fn run_choice(desktop: &mut Compositor, choice: panel::Choice) {
    match choice {
        panel::Choice::App(app) => launch(desktop, app),
        // Меню пользователя в «Пуске» (20.11).
        panel::Choice::Settings(section) => {
            launch(desktop, App::Settings);
            if let Some(window) = desktop.find(App::Settings) {
                window.show_settings(section);
            }
            kprintln!("  desktop     : settings opened on {section:?}");
        }
        panel::Choice::SignOut => logon::sign_out(),
        panel::Choice::Lock => {
            desktop.lock_screen();
            kprintln!("  desktop     : locked");
        }
        // Start's power menu (24.11): without Shift programs are asked to
        // close first (`power::request_graceful`); with Shift — at once.
        panel::Choice::Power { restart, force } => {
            let what = if restart { "restart" } else { "shut down" };
            if force {
                kprintln!("  desktop     : {what} at once (Shift)");
                crate::power::request(restart, crate::power::Source::Desktop);
            } else {
                kprintln!("  desktop     : {what} requested, closing programs first");
                crate::power::request_graceful(restart);
            }
        }
        panel::Choice::Recent(command, path) => {
            kprintln!("  desktop     : opening recent '{path}'");
            open_file(desktop, &command, &path);
        }
        panel::Choice::Program(name, args) => {
            let path = if args.is_empty() {
                alloc::format!("/bin/{name}")
            } else {
                alloc::format!("/bin/{name} {args}")
            };
            match crate::user::spawn(&path, crate::user::session::credentials()) {
                Ok(id) => kprintln!("  desktop     : started '{path}' as {id}"),
                Err(err) => kprintln!("  desktop     : cannot start '{path}': {err}"),
            }
        }
        // Строка пакета — командная строка целиком (`/bin/dotnet /opt/…`), от
        // имени того же сеанса, что и программы из `/bin`, но **с правами
        // пакета**: только тем, что он попросил в манифесте. Это единственное
        // место, где программа запускается не со всеми правами, и оно же —
        // единственный способ, которым человек запускает поставленную
        // программу.
        panel::Choice::Command(line, _) if is_terminal_command(&line) => run_in_terminal(desktop, &line),
        panel::Choice::Command(line, rights) => {
            let mut names = [0u8; 32];
            kprintln!("  desktop     : '{line}' may use {}", rights.write_names(&mut names));
            match crate::user::spawn_rights(
                &line,
                crate::user::session::credentials(),
                rights,
                false,
            ) {
                Ok(id) => kprintln!("  desktop     : started '{line}' as {id}"),
                Err(err) => kprintln!("  desktop     : cannot start '{line}': {err}"),
            }
        }
    }
}

/// The shell of the first tab should print its prompt again (its window was
/// just opened anew, see [`launch`]).
static REPROMPT: AtomicBool = AtomicBool::new(false);

/// Take the request to print the prompt again (the shell's loop asks).
pub fn take_reprompt() -> bool {
    REPROMPT.swap(false, Ordering::Relaxed)
}

/// Диспетчер задач: поднять его окно, если оно есть, иначе запустить
/// `/bin/taskmgr` (Ctrl+Shift+Esc).
fn open_task_manager(desktop: &mut Compositor) {
    let open = desktop.buttons().into_iter().find(|entry| entry.group.rsplit('/').next() == Some("taskmgr")).map(|entry| entry.app);
    match open {
        Some(app) => {
            kprintln!("  desktop     : task manager raised");
            launch(desktop, app);
        }
        None => run_choice(desktop, panel::Choice::Program("taskmgr", "")),
    }
}

/// Запустить программу: поднять её окно или создать новое.
fn launch(desktop: &mut Compositor, app: App) {
    // Первую вкладку унесли в своё окно (20.11) - «Терминал» поднимает его,
    // а не открывает её второй раз.
    if app == App::Terminal && desktop.index_of(app).is_none() {
        if let Some(index) = desktop.terminal_app_of(0).and_then(|holder| desktop.index_of(holder)) {
            desktop.raise(index);
            log_focus(desktop);
            return;
        }
    }
    if let Some(index) = desktop.index_of(app) {
        // Свёрнутое окно возвращается на экран, а не просто поднимается: иначе
        // кнопка в панели задач у свёрнутого окна не делала бы ничего видимого.
        // Имя — как у строки о сворачивании (`name_of`): у окна программы
        // `App::title` — общее «Program», и в журнале свернулось «Files», а
        // вернулось «Program» (замечено глазами 30.09).
        let name = name_of(desktop, app);
        if desktop.restore(app) {
            kprintln!("  desktop     : restored '{name}'");
        }
        desktop.raise(index);
        log_focus(desktop);
        return;
    }
    // Памяти под ещё одно окно может не хватить, и это не повод останавливать
    // систему: меню просто не откроет программу.
    if let Some(window) = build(desktop, app) {
        desktop.push(window);
        // A fresh terminal window has an empty grid while the shell of the
        // first tab waits at a prompt printed long ago (or never shown: no
        // console window at boot, 25.11) - it prints the prompt again.
        if app == App::Terminal {
            // Чистая сессия (21.12): вывод, отложенный для прежнего окна, и
            // недоразобранная последовательность — не сюда.
            DEFERRED[0].lock().clear();
            term::reset(0);
            REPROMPT.store(true, Ordering::Relaxed);
            crate::sched::wake_input();
        }
        kprintln!("  desktop     : opened '{}'", app.title());
        log_output(desktop, app);
        log_window(desktop, app, true);
        log_focus(desktop);
    } else {
        kprintln!("  desktop     : not enough memory for '{}'", app.title());
    }
}

/// Открыть значок: системный — окном ядра, программа и файл — запуском.
///
/// Отдельная функция, а не ветка внутри разбора щелчка, потому что открывают
/// значок двумя дорогами — двойным щелчком и пунктом «Open», — и разошедшиеся
/// дороги к одному действию расходятся окончательно в тот день, когда одну из
/// них поправят.
fn open_icon(desktop: &mut Compositor, index: usize) {
    match desktop.icon_kind(index) {
        Some(icons::Kind::App(app) | icons::Kind::Shortcut(app, _)) => launch(desktop, app),
        Some(icons::Kind::Missing(what, _)) => {
            kprintln!("  desktop     : {what} -- no program for it on this machine yet");
        }
        // Значок-запуск: команда лежит в пути записи. Так на столе живёт
        // файловый менеджер с фазы 47c — он программа, и открывать его окном
        // ядра больше нечем.
        Some(icons::Kind::Program(_)) => {
            let Some(command) = desktop.icon_path(index) else {
                return;
            };
            // «Сеть» on the desktop: «Файлы» at `/net` — the computers of
            // the network and their shared folders (SMB, 24.11), as Windows'
            // «Сеть» opens Explorer.
            if command == deskicons::NETWORK_COMMAND {
                start(desktop, deskicons::NETWORK_FILES);
                return;
            }
            // Ярлык программы Windows (21.11) — с правами пакета `proton`,
            // как из «Пуска».
            if command.contains(panel::PROTON_SCRIPT) {
                run_choice(desktop, panel::proton_choice(command));
                return;
            }
            start(desktop, &command);
        }
        // A Linux shortcut (`.desktop`, 29.11: Chromium's web apps) - its `Exec=`.
        Some(icons::Kind::File) if desktop.icon_path(index).is_some_and(|path| xdgentry::is_entry(&path)) => {
            let Some(path) = desktop.icon_path(index) else {
                return;
            };
            match xdgentry::read(&path).filter(|entry| !entry.command.is_empty()) {
                Some(entry) => {
                    kprintln!("  desktop     : shortcut '{}' ({path})", entry.name);
                    start(desktop, &entry.command);
                }
                None => start(desktop, &alloc::format!("/bin/notepad {path}")),
            }
        }
        // Ярлык или программа Windows в файле на столе (`.lnk`, `.exe`, 21.11)
        // — через Proton, префикс — где нашлась цель ярлыка.
        Some(icons::Kind::File) if desktop.icon_path(index).is_some_and(|path| winapps::is_windows_file(&path)) && winapps::proton_present() => {
            let Some(path) = desktop.icon_path(index) else {
                return;
            };
            if let Some(line) = winapps::open_line(&path) {
                run_choice(desktop, panel::proton_choice(line));
            }
        }
        // Корзина — «Файлы» в её каталоге (он заводится, если корзина ещё
        // ни разу не понадобилась: окно на несуществующем пути было бы пустым
        // местом без объяснений).
        Some(icons::Kind::Trash(_)) => {
            let files = trash::files_dir();
            let _ = context::ensure_dir(&files);
            start(desktop, &alloc::format!("/bin/files {files}"));
            kprintln!("  desktop     : opened the trash");
        }
        // Файл, для которого есть программа (текст — «Блокнот»), открывается
        // ею, как двойной щелчок в Windows. Выбрано «всегда» или программа одна — сразу ею; несколько и
        // выбора нет — спросить, как Windows («Как открыть этот файл?»).
        Some(icons::Kind::File) if desktop.icon_path(index).is_some_and(|path| !file_handlers(&path).is_empty()) => {
            let Some(path) = desktop.icon_path(index) else {
                return;
            };
            let name = path.rsplit('/').next().unwrap_or(&path);
            let chosen = prefs::open_with(&sysconf::filetypes::extension(name));
            let handlers = file_handlers(&path);
            match (chosen, handlers.len()) {
                (Some(command), _) => open_file(desktop, &command, &path),
                (None, 1) => open_file(desktop, &handlers[0].1, &path),
                (None, _) => choose_program(desktop, &path),
            }
        }
        // Файл, который ничем не открывается (14.12, Роман, п.22): «Как
        // открыть этот файл?» со всеми программами, как Windows, а не
        // «Файлы» на его папке.
        Some(icons::Kind::File) => {
            let Some(path) = desktop.icon_path(index) else {
                return;
            };
            kprintln!("  desktop     : no program opens '{path}', asking");
            choose_program(desktop, &path);
        }
        // Файл или каталог со стола. До 47c здесь поднималось окно ядра и ему
        // говорили `reveal`; теперь путь уезжает **аргументом** программе.
        // Разбор на слова делает сама задача, кавычек он не знает — имя с
        // пробелом приедет двумя аргументами, и это названный предел, а не
        // недосмотр: заводить разбор кавычек ради стола значит заводить его во
        // всей системе.
        Some(_) => {
            let Some(path) = desktop.icon_path(index) else {
                return;
            };
            start(desktop, &alloc::format!("/bin/files {path}"));
            kprintln!("  desktop     : opened '{path}'");
        }
        None => {}
    }
}

/// Программы, которые открывают файл `path`: подпись и команда (путь
/// допишется). Свои — «Блокнот» для текста; пакетные — по `opens=` их
/// манифеста (поставили Notepad++ — он появится здесь).
fn file_handlers(path: &str) -> alloc::vec::Vec<(String, String)> {
    // С 22.11 — общий список с «Файлами» (`openwith`): выбранная человеком
    // первой, «Блокнот», пакеты с `opens=` и программы Windows из реестра
    // префиксов Wine (Notepad++ для `.txt`).
    openwith::handlers(path, false).into_iter().map(|handler| (handler.caption, handler.command)).collect()
}

/// Консольная программа пакета (`terminal=yes` в манифесте, 14.12): строка
/// запуска - чья-то из «Пуска» с этим признаком.
fn is_terminal_command(line: &str) -> bool {
    let line = line.trim();
    panel::list_packages().iter().any(|launcher| launcher.terminal && launcher.start.trim() == line)
}

/// Команда, которую наберут в следующей открытой вкладке терминала (14.12).
static TERMINAL_RUN: SpinLock<Option<String>> = SpinLock::new(None);

/// Запустить консольную программу в терминале (14.12, Роман: из «Пуска» она
/// «ничего не показывала» - вывод уходил в журнал). Окно терминала есть -
/// новая вкладка, нет - окно; команда набирается там нажатиями, как человеком,
/// и после выхода программы вкладка остаётся с приглашением и её выводом.
fn run_in_terminal(desktop: &mut Compositor, line: &str) {
    // `run`: путь программой оболочка не запускает («unknown command»).
    let typed = alloc::format!("run {}\n", line.trim());
    match desktop.front_terminal() {
        Some(app) => {
            launch(desktop, app);
            *TERMINAL_RUN.lock() = Some(typed);
            request_new_tab(Some(app));
            kprintln!("  desktop     : '{}' runs in a new terminal tab", line.trim());
        }
        None => {
            launch(desktop, App::Terminal);
            queue_typing(&typed);
            kprintln!("  desktop     : '{}' runs in the terminal", line.trim());
        }
    }
}

/// Запустить программу третьего кольца по готовой командной строке.
///
/// Ждать её нельзя — этот код работает внутри разбора события ввода, — поэтому
/// «получилось» здесь означает «задача заведена», а не «окно появилось». Окно
/// программа откроет сама, и сама же о нём скажет.
fn start(desktop: &mut Compositor, command: &str) {
    if is_terminal_command(command) {
        run_in_terminal(desktop, command);
        return;
    }
    match crate::user::spawn(command, crate::user::session::credentials()) {
        Ok(id) => {
            kprintln!("  desktop     : started '{command}' as {id}");
            // Курсор «программа запускается» — пока не откроется окно, но не
            // дольше полуминуты (Chromium под эмулятором открывается долго).
            desktop.pointer_busy(30_000);
        }
        Err(err) => {
            kprintln!("  desktop     : cannot start '{command}': {err}");
            // Отказ виден только в журнале, а человек смотрит на стол. Поднять
            // оболочку — единственное, что можно сделать отсюда: там он
            // прочитает ту же строку.
            launch(desktop, App::Terminal);
        }
    }
}

/// Выполнить пункт меню стола.
///
/// Меню остаётся открытым и показывает ответ: «создал папку» и «отказано в
/// правах» — оба ответа человек обязан увидеть, а закрывшееся меню не сказало
/// бы ни того, ни другого.
fn context_action(desktop: &mut Compositor, action: context::Action, status: &Status) {
    // Серый пункт не нажимается: меню остаётся как было.
    if !desktop.context_enabled(action) {
        return;
    }
    match action {
        // Меню вкладки терминала (20.11).
        context::Action::TabRename
        | context::Action::TabClose
        | context::Action::TabCloseOthers
        | context::Action::TabDetach
        | context::Action::TabDuplicate
        | context::Action::TabColor(_) => {
            tab_action(desktop, action);
            desktop.refresh_panel(status);
        }
        // Пункт с подменю ничего не делает сам: подменю открыл указатель.
        context::Action::Submenu(_) | context::Action::RecentHeader => {}
        context::Action::Recent(number) => {
            desktop.close_context();
            let chosen = RECENT_MENU.lock().get(usize::from(number)).cloned();
            if let Some((command, path)) = chosen {
                kprintln!("  desktop     : opening recent '{path}'");
                open_file(desktop, &command, &path);
            }
            desktop.refresh_panel(status);
        }
        // «Вид ›» стола (22.12, как в Windows 11): размер значков и флажки,
        // всё запоминается в `desktop.cfg`.
        context::Action::ViewLarge | context::Action::ViewMedium | context::Action::ViewSmall => {
            desktop.close_context();
            let size = match action {
                context::Action::ViewLarge => 2,
                context::Action::ViewMedium => 1,
                _ => 0,
            };
            desktop.set_icon_size_to(size);
            desktop.present();
        }
        context::Action::ViewAutoArrange | context::Action::ViewAlignGrid | context::Action::ViewShowIcons => {
            desktop.close_context();
            let flip = !context::view_checked(action);
            match action {
                context::Action::ViewAutoArrange => desktop.set_icon_view(None, Some(flip), None),
                context::Action::ViewAlignGrid => desktop.set_icon_view(Some(flip), None, None),
                _ => desktop.set_icon_view(None, None, Some(flip)),
            }
            log_icon_spots(desktop);
            desktop.present();
        }
        context::Action::NewShortcut
        | context::Action::RunAsAdmin
        | context::Action::PinStart
        | context::Action::PinQuick
        | context::Action::Compress => {}
        // Буфер обмена системы (24.11): значки стола — списком файлов.
        context::Action::Cut | context::Action::Copy => {
            desktop.close_context();
            desktop_to_clipboard(desktop, action == context::Action::Cut);
            desktop.refresh_panel(status);
        }
        context::Action::Paste => {
            desktop.close_context();
            desktop_paste();
            desktop.refresh_panel(status);
        }
        context::Action::Personalize => {
            desktop.close_context();
            // Как в Windows: «Персонализация» открывается на «Фоне» (22.11).
            open_settings(desktop, Section::Wallpaper, status);
        }
        context::Action::OpenNewWindow => {
            desktop.close_context();
            if let Some((path, _)) = selected_entry(desktop) {
                start(desktop, &alloc::format!("/bin/files {path}"));
            }
            desktop.refresh_panel(status);
        }
        // «Сортировка ›» (22.12: по имени, размеру, типу, дате): значки
        // подряд с первой ячейки, системные первыми.
        context::Action::SortName | context::Action::SortSize | context::Action::SortType | context::Action::SortDate => {
            desktop.close_context();
            let by = match action {
                context::Action::SortSize => icons::SortBy::Size,
                context::Action::SortType => icons::SortBy::Type,
                context::Action::SortDate => icons::SortBy::Date,
                _ => icons::SortBy::Name,
            };
            desktop.sort_icons(by);
            log_icons(desktop);
            log_icon_spots(desktop);
            desktop.present();
        }
        context::Action::Open => {
            desktop.close_context();
            if let Some(index) = desktop.icon_selection() {
                open_icon(desktop, index);
            }
            desktop.refresh_panel(status);
        }
        // «Переименовать» и «удалить» ничего не делают сразу: первое просит
        // имя, второе — подтверждения. Действие происходит в ответе на
        // клавишу, см. [`handle_context_key`].
        // «Переименовать» — поле на месте подписи, как F2.
        // A system icon (24.11): its name lives in `desktop.cfg`.
        context::Action::Rename if selected_special(desktop).is_some() => {
            desktop.close_context();
            kprintln!("  desktop     : context menu closed");
            if let Some(index) = desktop.icon_selection() {
                desktop.start_icon_edit(index);
                kprintln!("  desktop     : naming '{}'", desktop.icon_label(index).unwrap_or_default());
            }
        }
        context::Action::HideIcon => {
            desktop.close_context();
            if let Some(special) = selected_special(desktop) {
                deskicons::set_shown(special, false);
                desktop.reload_icons();
                log_icons(desktop);
                desktop.repaint_all();
            }
        }
        context::Action::Manage => {
            desktop.close_context();
            run_choice(desktop, panel::Choice::Program("compmgmt", ""));
            desktop.refresh_panel(status);
        }
        // «Свойства» of a system icon (24.11): «Этот компьютер» — the system
        // page of «Параметры», «Сеть» — the network page, the user's files —
        // facts of the folder.
        context::Action::Properties if matches!(selected_special(desktop), Some(deskicons::Special::Computer | deskicons::Special::Network | deskicons::Special::User)) => {
            match selected_special(desktop) {
                Some(deskicons::Special::Computer) => {
                    desktop.close_context();
                    open_settings(desktop, Section::About, status);
                }
                Some(deskicons::Special::Network) => {
                    desktop.close_context();
                    open_settings(desktop, Section::Network, status);
                }
                _ => {
                    let home = deskicons::home_dir();
                    let label = desktop.icon_selection().and_then(|index| desktop.icon_label(index)).unwrap_or_default();
                    let note = entry_facts(&home, &label);
                    kprintln!("  desktop     : properties of '{home}': {note}");
                    desktop.context_note(&note);
                }
            }
        }
        context::Action::Rename => match selected_entry(desktop) {
            Some((_, label)) => {
                desktop.close_context();
                kprintln!("  desktop     : context menu closed");
                if let Some(index) = desktop.icon_selection() {
                    desktop.start_icon_edit(index);
                    kprintln!("  desktop     : naming '{label}'");
                }
            }
            None => desktop.context_note("nothing is selected"),
        },
        // «Удалить» — окном «Удаление файла» (макет 18), а не в меню.
        // 29.11 (Roman, as in Windows): straight to the Recycle Bin without
        // a question; Shift held — past the bin, asked first.
        context::Action::Delete => {
            let mut entries = selected_entries(desktop);
            if entries.is_empty() {
                entries.extend(selected_entry(desktop));
            }
            if entries.is_empty() {
                desktop.context_note("nothing is selected");
                return;
            }
            desktop.close_context();
            kprintln!("  desktop     : context menu closed");
            let forever = crate::input::modifiers().contains(Modifiers::SHIFT);
            delete_entries(desktop, entries, forever);
        }
        // «Очистить корзину» спрашивает тем же окном, что и удаление (21.11),
        // а не строкой в карточке меню: вопрос о безвозвратном стирании —
        // не место для мелкого шрифта.
        context::Action::EmptyTrash => match trash::usage() {
            (0, _) => desktop.context_note("Корзина пуста"),
            (count, _) => {
                desktop.close_context();
                kprintln!("  desktop     : context menu closed");
                DELETE_PENDING.lock().clear();
                EMPTY_PENDING.store(true, Ordering::Relaxed);
                let question = alloc::format!("Очистить корзину? Объектов: {count}");
                let rect = layout(desktop, App::DeleteAsk);
                if let Some(mut window) = Window::dialog(App::DeleteAsk, rect, desktop.scale(), Dialog::Delete { question, forever: true }) {
                    window.set_caption("Очистка корзины", true);
                    desktop.push(window);
                    kprintln!("  desktop     : opened '{}' to empty the trash", App::DeleteAsk.title());
                    log_focus(desktop);
                }
            }
        },
        context::Action::Properties => {
            let trash_selected = desktop.icon_selection().is_some_and(|index| matches!(desktop.icon_kind(index), Some(icons::Kind::Trash(_))));
            if trash_selected {
                let (count, bytes) = trash::usage();
                desktop.context_note(&alloc::format!("{}: объектов {count}, {}", trash::LABEL, human_size(bytes)));
                kprintln!("  desktop     : trash has {count} items, {bytes} bytes");
            } else if let Some((path, label)) = selected_entry(desktop) {
                // Окно «Свойства» «Файлов» (24.11): имя, тип, «Открывать с
                // помощью», размер, атрибуты — как у Проводника. Строка
                // запуска не длиннее 255 байт: что не влезло, не попадает.
                let mut entries = selected_entries(desktop);
                if entries.is_empty() {
                    entries.push((path.clone(), label.clone()));
                }
                let mut line = String::from("/bin/files --properties");
                for (path, _) in &entries {
                    let word = panel::pct(path);
                    if line.len() + word.len() + 1 > 250 {
                        break;
                    }
                    line.push(' ');
                    line.push_str(&word);
                }
                desktop.close_context();
                kprintln!("  desktop     : properties of '{path}' ({} item(s))", entries.len());
                start(desktop, &line);
            }
        }
        context::Action::NewFolder | context::Action::NewTextFile => {
            let directory = action == context::Action::NewFolder;
            match context::create_entry(directory) {
                Ok(name) => {
                    kprintln!(
                        "  desktop     : created '{}' in {}",
                        name,
                        context::desktop_dir()
                    );
                    // Меню закрывается, а новое сразу просит имя — на месте
                    // подписи, выделенным целиком (как в Windows, 02.11): Enter
                    // оставляет предложенное.
                    desktop.close_context();
                    kprintln!("  desktop     : context menu closed");
                    // Созданное обязано появиться и на столе, и в открытом
                    // менеджере: иначе «создал» видно только на слово.
                    desktop.reload_icons();
                    log_icons(desktop);
                    let path = alloc::format!("{}/{name}", context::desktop_dir());
                    desktop.select_icon_path(&path);
                    if let Some(index) = desktop.icon_selection() {
                        desktop.start_icon_edit(index);
                        kprintln!("  desktop     : naming '{name}'");
                    }
                }
                Err(err) => {
                    kprintln!("  desktop     : cannot create: {err}");
                    desktop.context_note(&err);
                }
            }
        }
        context::Action::Theme => {
            desktop.close_context();
            let dark = !theme::chosen_dark();
            theme::set_dark(dark);
            // Записывается здесь же, а не «когда-нибудь потом»: тема, выбранная
            // из меню и не пережившая перезагрузку, — та же ошибка, что тема,
            // выбранная из окна и не пережившая её. Отказ записи не отменяет
            // смену: вид уже другой, и молчать о том, что он не запомнен,
            // нельзя, а откатывать — значит спорить с человеком.
            let saved = prefs::store_theme(dark);
            kprintln!(
                "  desktop     : theme {}{}",
                if dark { "dark" } else { "light" },
                match saved {
                    Ok(()) => "",
                    Err(_) => " (not saved: the root is read-only)",
                }
            );
            desktop.restyle(status);
        }
        context::Action::DisplaySettings => {
            desktop.close_context();
            open_settings(desktop, Section::Display, status);
        }
        context::Action::NetworkSettings => {
            desktop.close_context();
            open_settings(desktop, Section::Network, status);
        }
        context::Action::ClockSettings => {
            desktop.close_context();
            open_settings(desktop, Section::Time, status);
        }
        context::Action::SwitchLayout => {
            desktop.close_context();
            keymap::toggle_layout();
            desktop.refresh_panel(status);
        }
        context::Action::TaskManager => {
            desktop.close_context();
            run_choice(desktop, panel::Choice::Program("taskmgr", ""));
            desktop.refresh_panel(status);
        }
        context::Action::Window(number) => {
            *HOVER_LIST.lock() = None;
            desktop.close_context();
            let chosen = GROUP.lock().get(usize::from(number)).copied();
            if let Some(app) = chosen {
                launch(desktop, app);
            }
            desktop.refresh_panel(status);
        }
        // Крестик в строке списка: окно закрывается, список остаётся с
        // оставшимися — как в Windows 11.
        context::Action::CloseWindow(number) => {
            let hovered = HOVER_LIST.lock().take().is_some();
            desktop.close_context();
            let mut members = GROUP.lock().clone();
            if usize::from(number) < members.len() {
                let app = members.remove(usize::from(number));
                close_from_panel(desktop, app);
            }
            members.retain(|member| desktop.index_of(*member).is_some());
            if let Some(anchor) = members.first().copied() {
                open_list_of(desktop, anchor, members, status, hovered, false);
            }
            desktop.refresh_panel(status);
        }
        // Закрепить или открепить программу кнопки (20.11).
        context::Action::PinTaskbar => {
            desktop.close_context();
            if let Some(key) = PIN_KEY.lock().take() {
                let pinned = deskcfg::toggle_task_pin(&key);
                kprintln!("  desktop     : taskbar {} '{key}'", if pinned { "pinned" } else { "unpinned" });
            }
            desktop.refresh_panel(status);
        }
        context::Action::CloseOne | context::Action::CloseAll => {
            *HOVER_LIST.lock() = None;
            desktop.close_context();
            let members = GROUP.lock().clone();
            let count = if action == context::Action::CloseOne { 1 } else { members.len() };
            for app in members.into_iter().take(count) {
                close_from_panel(desktop, app);
            }
            desktop.refresh_panel(status);
        }
        context::Action::ChooseProgram => {
            desktop.close_context();
            if let Some((path, _)) = selected_entry(desktop) {
                choose_program(desktop, &path);
            }
            desktop.refresh_panel(status);
        }
        context::Action::OpenWith(number) => {
            desktop.close_context();
            if let (Some(command), Some((path, _))) = (desktop.context_handler(number), selected_entry(desktop)) {
                open_file(desktop, &command, &path);
            }
            desktop.refresh_panel(status);
        }
        context::Action::Verb(index) => {
            run_verb(desktop, index);
            desktop.refresh_panel(status);
        }
        context::Action::Zip(zip) => {
            desktop.close_context();
            run_zip(desktop, zip);
            desktop.refresh_panel(status);
        }
        context::Action::OpenLocation => {
            desktop.close_context();
            // Ярлык пакета: команда запуска, и каталог программы в ней —
            // `/opt/<имя>/…`.
            if let Some((command, _)) = selected_entry(desktop) {
                let place = command
                    .split_whitespace()
                    .rev()
                    .find_map(|word| word.strip_prefix("/opt/").map(|rest| rest.split('/').next().unwrap_or("")))
                    .filter(|name| !name.is_empty())
                    .map(|name| alloc::format!("/opt/{name}"));
                match place {
                    Some(place) => start(desktop, &alloc::format!("/bin/files {place}")),
                    None => start(desktop, "/bin/files /bin"),
                }
            }
            desktop.refresh_panel(status);
        }
        context::Action::DeleteShortcut => {
            desktop.close_context();
            if let Some((_, label)) = selected_entry(desktop) {
                let list = icons::hide(&label);
                let _ = prefs::store_hidden_shortcuts(&list);
                kprintln!("  desktop     : shortcut '{label}' removed from the desktop");
                desktop.reload_icons();
                log_icons(desktop);
            }
        }
        context::Action::OpenInTerminal => {
            desktop.close_context();
            // На пустом месте стола — каталог стола.
            let target = selected_entry(desktop).map(|(path, _)| path).or_else(|| Some(context::desktop_dir()));
            if let Some(path) = target {
                launch(desktop, App::Terminal);
                type_text(&alloc::format!("cd {path}"), false);
                crate::input::post(KeyCode::Enter, true);
                crate::input::post(KeyCode::Enter, false);
            }
            desktop.refresh_panel(status);
        }
        context::Action::Refresh => {
            desktop.close_context();
            // «Обновить» на рабочем столе — это перечитать каталог, а не только
            // перерисовать пиксели: файл, созданный оболочкой, иначе появлялся
            // бы на столе неизвестно когда.
            desktop.reload_icons();
            log_icons(desktop);
            desktop.repaint_all();
            kprintln!("  desktop     : repainted");
        }
    }
}

/// Щелчок по значку трея.
///
/// Язык переключается щелчком, как в Windows; сеть и часы открывают свой
/// раздел «Параметров» — ровно тот, а не окно с первого раздела.
fn tray_click(desktop: &mut Compositor, item: TrayItem, status: &Status) {
    // Окно трея над значком (72h-1, макет 05); второй щелчок его закрывает.
    let kind = match item {
        TrayItem::Layout => traypop::Kind::Layout,
        TrayItem::Network => traypop::Kind::Network,
        TrayItem::Clock => traypop::Kind::Calendar,
        TrayItem::Volume => traypop::Kind::Volume,
        TrayItem::Bell => traypop::Kind::Quick,
        // The chevron (24.11): the icons kept off the taskbar.
        TrayItem::Overflow => traypop::Kind::Overflow,
        // The red recording indicator (22.11): a click stops the recording.
        TrayItem::Recording => {
            capture::request_stop();
            desktop.refresh_panel(status);
            return;
        }
    };
    let was = desktop.tray_pop_kind();
    desktop.close_tray_pop();
    if was != Some(kind) && desktop.open_tray_pop(kind, item) {
        kprintln!("  desktop     : tray popup {kind:?} opened");
        log_tray_spots(desktop);
    }
    desktop.refresh_panel(status);
}

/// Where the rows of the open tray popup are (`start spot traypop:N at …`,
/// and the Wi-Fi flyout's by name, `start spot wifi:connect at …`, 03.12).
fn log_tray_spots(desktop: &Compositor) {
    for spot in desktop.tray_pop_spots() {
        kprintln!("  desktop     : start spot {spot}");
    }
}

/// Ползунок громкости тянут: левую кнопку нажали на нём и держат.
static VOLUME_DRAG: AtomicBool = AtomicBool::new(false);
/// Тянут полосу прокрутки центра уведомлений (23.12).
static NOTE_BAR_DRAG: AtomicBool = AtomicBool::new(false);
/// Тянут полосу звука в шторке телефона (нажали на неё и не отпустили).
static SHADE_VOLUME_DRAG: AtomicBool = AtomicBool::new(false);
/// Нажатие в «Параметры» на телефоне, ждущее отпускания пальца.
static PENDING_CLICK: crate::sync::SpinLock<Option<(i32, i32)>> = crate::sync::SpinLock::new(None);
/// Сейчас разбирается отложенное нажатие — не откладывать его снова.
static FORCE_CLICK: AtomicBool = AtomicBool::new(false);
/// Палец на окне ядра (телефон): какое окно и где палец был в прошлый раз.
static CONTENT_DRAG: crate::sync::SpinLock<Option<(App, i32)>> = crate::sync::SpinLock::new(None);
/// Жест «потянуть шторку»: высота нажатия в строке состояния плюс один;
/// ноль — жеста нет.
static SHADE_PULL: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(0);

/// Тянут ползунок громкости — значение за указателем; запоминается при
/// отпускании.
fn drag_volume(desktop: &mut Compositor, x: i32, status: &Status) {
    if let Some(value) = desktop.tray_pop_volume_at(x) {
        if value != crate::sound::volume() {
            crate::sound::set_volume(value);
            desktop.tray_pop_refresh();
            desktop.repaint_panel(status);
        }
    }
}

/// Громкость до «выключить звук» — к ней возвращает второй щелчок.
static LAST_VOLUME: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(100);

/// Исполнить действие уведомления — с карточки или из списка (23.12);
/// `more` — вторая кнопка.
fn run_note(desktop: &mut Compositor, start: String, rights: fpk::Rights, more: bool) {
    if start == crate::panicdump::SEND_COMMAND {
        if more {
            kprintln!("  desktop     : panic details asked for");
            let line = alloc::format!("/bin/notepad {}", crate::panicdump::TEXT_PATH);
            run_choice(desktop, panel::Choice::Command(line, fpk::Rights::ALL));
        } else {
            // «Отправить отчёт» (29.11): bugreport runs as root.
            kprintln!("  desktop     : panic report asked for");
            let _ = crate::panicdump::spawn_bugreport("panic");
        }
    } else if let Some(section) = start.strip_prefix("settings:").filter(|_| !more).and_then(section_named) {
        open_settings(desktop, section, &status_now());
    } else if !start.is_empty() && !more {
        run_choice(desktop, panel::Choice::Command(start, rights));
    }
}

/// Есть ли такая страница «Параметров» (`settings:update`).
#[must_use]
pub fn is_settings_page(name: &str) -> bool {
    section_named(name).is_some()
}

/// Список уведомлений сменился или прошла минута («5 мин назад») —
/// перерисовать колокол и открытый центр (23.12). В простое — два сравнения.
fn notes_tick(desktop: &mut Compositor, status: &Status) {
    static SHOWN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    static MINUTE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    let open = desktop.tray_pop_kind() == Some(traypop::Kind::Quick);
    let minute = (crate::time::uptime_ms() / 60_000) as u32;
    let later = MINUTE.swap(minute, Ordering::Relaxed) != minute;
    if SHOWN.swap(toast::generation(), Ordering::Relaxed) == toast::generation() && !(open && later) {
        return;
    }
    if open {
        toast::mark_seen();
        SHOWN.store(toast::generation(), Ordering::Relaxed);
        desktop.tray_pop_refresh();
        log_tray_spots(desktop);
    }
    desktop.repaint_panel(status);
}

/// Щелчок внутри центра уведомлений (23.12). `false` — не его действие.
fn press_center(desktop: &mut Compositor, action: traypop::Action, (x, y): (i32, i32), status: &Status) -> bool {
    match action {
        traypop::Action::NoteBar => {
            NOTE_BAR_DRAG.store(true, Ordering::Relaxed);
            desktop.with_tray_pop(|pop| {
                pop.center.press_bar(x - pop.rect.x, y - pop.rect.y);
                true
            });
        }
        traypop::Action::NoteToggle(id) => {
            let open = toast::toggle(id);
            kprintln!("  desktop     : notification {}", if open { "unfolded" } else { "folded" });
            desktop.with_tray_pop(|pop| {
                pop.center.show(id);
                true
            });
        }
        traypop::Action::NoteDrop(id) => {
            if let Some(note) = toast::take(id) {
                appnote::dismissed(note.key);
                kprintln!("  desktop     : notification '{}' removed", note.title);
            }
            desktop.tray_pop_refresh();
        }
        traypop::Action::ClearNotes => {
            toast::clear_notes();
            kprintln!("  desktop     : notifications cleared");
            desktop.tray_pop_refresh();
        }
        traypop::Action::NoteOpen(id) | traypop::Action::NoteMore(id) => {
            let more = matches!(action, traypop::Action::NoteMore(_));
            // «Подробнее» оставляет запись: главное действие ещё впереди.
            let note = if more { toast::notes().into_iter().find(|note| note.id == id) } else { toast::take(id) };
            desktop.close_tray_pop();
            if let Some(note) = note {
                kprintln!("  desktop     : notification '{}' {}", note.title, if more { "details" } else { "acted upon" });
                if !more {
                    appnote::clicked(note.key, true);
                }
                if let Some(act) = note.action {
                    run_note(desktop, act.start, act.rights, more);
                }
            }
            desktop.refresh_panel(status);
            return true;
        }
        traypop::Action::Quiet => {
            toast::set_quiet(!toast::quiet());
            desktop.tray_pop_refresh();
        }
        traypop::Action::PowerSaving => {
            crate::power::set_saving(!crate::power::saving());
            desktop.tray_pop_refresh();
        }
        _ => return false,
    }
    log_tray_spots(desktop);
    desktop.refresh_panel(status);
    true
}

/// `ui notes …` (23.12) — список и режимы для стенда: без слов — что в списке;
/// `add|start APP|TITLE|TEXT`, `step|done N APP|TITLE|TEXT`, `close N` — как
/// программа; `quiet|saving on|off`; `hold N|off` — остановить выезд на `N`
/// тысячных времени.
pub fn notes_command(words: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (verb, rest) = words.trim().split_once(' ').unwrap_or((words.trim(), ""));
    let (over, card) = match verb {
        "step" | "done" => {
            let (n, card) = rest.split_once(' ').unwrap_or((rest, ""));
            (n.parse::<u32>().unwrap_or(0), card)
        }
        _ => (0, rest),
    };
    match verb {
        "add" | "start" | "step" | "done" => {
            let mut parts = card.split('|');
            let mut part = || parts.next().unwrap_or("").replace("\\n", "\n");
            let (app, title, text) = (part(), part(), part());
            // «TEXT|Подпись|settings:update» — с кнопкой.
            let act = match (parts.next(), parts.next()) {
                (Some(label), Some(open)) => Some(toast::Act { label: String::from(label), start: String::from(open), rights: fpk::Rights::ALL }),
                _ => None,
            };
            let change = appnote::Change { over, quiet: verb == "step", ongoing: false, action: act };
            let id = appnote::post_native(0, &app, &title, &text, change).unwrap_or(0);
            out.push(alloc::format!("posted #{id}"));
        }
        "close" => {
            appnote::close_own(0, rest.trim().parse().unwrap_or(0));
        }
        "quiet" => toast::set_quiet(rest.trim() == "on"),
        "saving" => crate::power::set_saving(rest.trim() == "on"),
        "hold" => notecenter::set_hold(rest.trim().parse().unwrap_or(0)),
        _ => {
            let notes = toast::notes();
            out.push(alloc::format!(
                "{} entries, {} unread, quiet {}, saving {}",
                notes.len(),
                toast::unread(),
                if toast::quiet() { "on" } else { "off" },
                if crate::power::saving() { "on" } else { "off" }
            ));
            for note in notes {
                out.push(alloc::format!("#{} '{}'{} - '{}'", note.key, note.title, if note.open { " (unfolded)" } else { "" }, note.text));
            }
        }
    }
    out
}

/// Щелчок при открытом окне трея. `true` — щелчок забран.
fn press_tray_pop(desktop: &mut Compositor, x: i32, y: i32, status: &Status) -> bool {
    if let Some(action) = desktop.tray_pop_hit(x, y) {
        // Громкость — окно остаётся открытым, перерисованным с новым значением.
        if let traypop::Action::Volume(_) | traypop::Action::Mute = action {
            let kind = desktop.tray_pop_kind();
            let value = match action {
                traypop::Action::Volume(value) => value,
                _ => {
                    // Выключить — запомнив прежнюю; включить — вернуть её.
                    let now = crate::sound::volume();
                    if now == 0 { LAST_VOLUME.load(Ordering::Relaxed).max(10) } else { LAST_VOLUME.store(now, Ordering::Relaxed); 0 }
                }
            };
            crate::sound::set_volume(value);
            if let Err(err) = prefs::store_volume(value) {
                kprintln!("  desktop     : volume not saved: {err}");
            }
            kprintln!("  desktop     : volume {value}");
            let _ = kind;
            // Нажали на ползунке — дальше его тянут (см. [`drag_volume`]).
            VOLUME_DRAG.store(matches!(action, traypop::Action::Volume(_)), Ordering::Relaxed);
            desktop.tray_pop_refresh();
            desktop.repaint_panel(status);
            return true;
        }
        if press_center(desktop, action, (x, y), status) {
            return true;
        }
        // Wi-Fi (03.12): the flyout does it and stays open, redrawn.
        if action.stays() {
            desktop.with_tray_pop(|pop| pop.act(action));
            log_tray_spots(desktop);
            desktop.refresh_panel(status);
            return true;
        }
        desktop.close_tray_pop();
        match action {
            // An icon of the chevron's popup (24.11): as its click on the
            // taskbar — its own window opens above the chevron.
            traypop::Action::Item(item) => {
                kprintln!("  desktop     : tray overflow item {item:?}");
                tray_click(desktop, item, status);
            }
            traypop::Action::Layout(layout) => {
                keymap::set_layout(layout);
                desktop.refresh_panel(status);
            }
            traypop::Action::LanguageSettings | traypop::Action::ClockSettings => open_settings(desktop, Section::Time, status),
            traypop::Action::NetworkSettings => open_settings(desktop, Section::Network, status),
            traypop::Action::WifiProps => open_settings(desktop, Section::WifiProps, status),
            traypop::Action::Settings => open_settings(desktop, Section::Home, status),
            // Done above, by `press_center`.
            traypop::Action::ClearNotes
            | traypop::Action::NoteToggle(_)
            | traypop::Action::NoteDrop(_)
            | traypop::Action::NoteOpen(_)
            | traypop::Action::NoteMore(_)
            | traypop::Action::NoteBar
            | traypop::Action::Quiet
            | traypop::Action::PowerSaving
            | traypop::Action::Volume(_)
            | traypop::Action::Mute
            | traypop::Action::WifiSwitch
            | traypop::Action::WifiNet(_)
            | traypop::Action::WifiConnect
            | traypop::Action::WifiCancel
            | traypop::Action::WifiDisconnect
            | traypop::Action::WifiAuto
            | traypop::Action::WifiField
            | traypop::Action::WifiForget
            | traypop::Action::WifiRescan => {}
        }
        return true;
    }
    if desktop.tray_pop_contains(x, y) {
        return true;
    }
    // Щелчок мимо закрывает окно; по значку трея — тоже, и дальше не идёт
    // (иначе окно открылось бы снова).
    let on_tray = matches!(desktop.panel_at(x, y), Some(PanelHit::Tray(_)));
    desktop.close_tray_pop();
    kprintln!("  desktop     : tray popup closed");
    desktop.refresh_panel(status);
    on_tray
}

/// Открыть «Параметры» на заданном разделе.
/// Выполнить просьбу «Параметров»: открыть вопрос о питании или
/// перерисовать панель.
fn settings_request(desktop: &mut Compositor, request: settings::Request, status: &Status) {
    match request {
        settings::Request::Shutdown => launch(desktop, App::Shutdown),
        settings::Request::Restart => launch(desktop, App::Restart),
        settings::Request::Panel => {}
        settings::Request::Scale => apply_scale(desktop, status),
        // «Персонализация → Значки рабочего стола»: the dialog of the
        // desktop shell (`/bin/deskicon`, `open_desktop_icons_dialog`).
        settings::Request::DesktopIcons => start(desktop, "/bin/deskicon"),
    }
    kprintln!("  desktop     : settings asked for {request:?}");
    desktop.refresh_panel(status);
    desktop.present();
}

fn open_settings(desktop: &mut Compositor, section: Section, status: &Status) {
    launch(desktop, App::Settings);
    if let Some(window) = desktop.find(App::Settings) {
        window.show_settings(section);
    }
    kprintln!("  desktop     : settings opened on {section:?}");
    desktop.refresh_panel(status);
}

/// Закончить правку подписи значка: `Some(имя)` — принять, `None` — отменить.
/// Имя, совпавшее с прежним (или пустое), — это «оставить как есть».
fn finish_icon_edit(desktop: &mut Compositor, accept: Option<String>) {
    let Some((index, _)) = desktop.icon_editing() else {
        return;
    };
    let (path, label) = (desktop.icon_path(index), desktop.icon_label(index).unwrap_or_default());
    // A system icon (24.11): the new name goes to `desktop.cfg`, nothing on
    // disk is renamed.
    let special = desktop.icon_kind(index).and_then(|kind| deskicons::of_item(&kind, path.as_deref()));
    desktop.end_icon_edit();
    if let Some(special) = special {
        match accept {
            Some(name) if !name.trim().is_empty() && name != label => {
                deskicons::set_label(special, Some(&name));
                desktop.reload_icons();
                log_icons(desktop);
            }
            Some(_) => kprintln!("  desktop     : named '{label}'"),
            None => kprintln!("  desktop     : naming '{label}' cancelled"),
        }
        return;
    }
    match (accept, path) {
        (Some(name), Some(path)) if !name.is_empty() && name != label => match context::rename_entry(&path, &name) {
            Ok(target) => {
                kprintln!("  desktop     : renamed '{path}' to '{}'", context::base_name(&target));
                // 27.11 (hw-log20): the icon keeps its cell under the new
                // name - places are remembered by path.
                let was = desktop.icon_slot_of(&path);
                desktop.keep_icon_place(&path, &target);
                desktop.reload_icons();
                desktop.select_icon_path(&target);
                log_icons(desktop);
                match (was, desktop.icon_slot_of(&target)) {
                    (Some(was), Some(now)) if was == now => kprintln!("  desktop     : renamed icon keeps its cell {now}"),
                    (was, now) => kprintln!("  desktop     : renamed icon moved from cell {was:?} to {now:?}"),
                }
            }
            Err(err) => kprintln!("  desktop     : cannot rename '{path}': {err}"),
        },
        (Some(_), _) => kprintln!("  desktop     : named '{label}'"),
        (None, _) => kprintln!("  desktop     : naming '{label}' cancelled"),
    }
}

/// Выделенные файлы и каталоги стола, когда выделено больше одного значка
/// (01.11: рамкой или Ctrl+щелчком); иначе пусто — работает [`selected_entry`].
fn selected_entries(desktop: &Compositor) -> alloc::vec::Vec<(String, String)> {
    let marked = desktop.marked_icons();
    if marked.len() < 2 {
        return alloc::vec::Vec::new();
    }
    marked
        .into_iter()
        .filter(|index| matches!(desktop.icon_kind(*index), Some(icons::Kind::Folder | icons::Kind::File)))
        .filter_map(|index| Some((desktop.icon_path(index)?, desktop.icon_label(index)?)))
        .collect()
}

/// Клавиша Delete на столе: выделенные файлы и каталоги. `false` — удалять
/// нечего (выделен системный значок или ярлык программы). `forever` —
/// Shift+Delete.
fn desktop_delete_key(desktop: &mut Compositor, forever: bool) -> bool {
    let mut entries = selected_entries(desktop);
    if entries.is_empty() && desktop.icon_selection().is_some_and(|index| matches!(desktop.icon_kind(index), Some(icons::Kind::Folder | icons::Kind::File))) {
        entries.extend(selected_entry(desktop));
    }
    if entries.is_empty() {
        return false;
    }
    kprintln!("  desktop     : {}Delete key on {} item(s)", if forever { "Shift+" } else { "" }, entries.len());
    delete_entries(desktop, entries, forever);
    true
}

/// Delete desktop entries as Windows does (29.11, Roman): to the Recycle Bin
/// at once, without a question; `forever` (Shift+Delete) — past the bin,
/// after the «Удаление файла» window asks.
fn delete_entries(desktop: &mut Compositor, entries: alloc::vec::Vec<(String, String)>, forever: bool) {
    if !forever {
        kprintln!("  desktop     : {} item(s) to the trash without asking", entries.len());
        trash_entries(desktop, &entries);
        return;
    }
    let question = match entries.as_slice() {
        [] => return,
        [(_, label)] => alloc::format!("Удалить «{label}» безвозвратно?"),
        many => alloc::format!("Удалить безвозвратно объекты ({})?", many.len()),
    };
    *DELETE_PENDING.lock() = entries;
    EMPTY_PENDING.store(false, Ordering::Relaxed);
    ERASE_PENDING.store(true, Ordering::Relaxed);
    let rect = layout(desktop, App::DeleteAsk);
    if let Some(window) = Window::dialog(App::DeleteAsk, rect, desktop.scale(), Dialog::Delete { question, forever: true }) {
        desktop.push(window);
        kprintln!("  desktop     : opened '{}' to erase past the trash", App::DeleteAsk.title());
        log_focus(desktop);
    }
}

/// The «Удаление файла» window asks about erasing past the bin (Shift+Delete).
static ERASE_PENDING: AtomicBool = AtomicBool::new(false);

/// Erase desktop entries past the Recycle Bin (Shift+Delete answered «Да»).
fn erase_entries(desktop: &mut Compositor, entries: &[(String, String)]) {
    let mut erased = 0usize;
    for (path, _) in entries {
        match trash::erase(path) {
            Ok(()) => {
                kprintln!("  desktop     : erased '{path}' past the trash");
                erased += 1;
            }
            Err(err) => {
                kprintln!("  desktop     : cannot erase '{path}': {err}");
                desktop.context_note(&err);
            }
        }
    }
    if erased > 0 {
        desktop.reload_icons();
        log_icons(desktop);
    }
}

/// Выделенные значки стола (файлы, каталоги) — в буфер обмена системы
/// списком файлов (24.11): «Вставить» в «Файлах», на столе, в Wine.
fn desktop_to_clipboard(desktop: &mut Compositor, cut: bool) {
    let mut paths: alloc::vec::Vec<String> = selected_entries(desktop).into_iter().map(|(path, _)| path).collect();
    if paths.is_empty() {
        if let Some((path, _)) = selected_entry(desktop) {
            if desktop.icon_selection().is_some_and(|index| matches!(desktop.icon_kind(index), Some(icons::Kind::Folder | icons::Kind::File))) {
                paths.push(path);
            }
        }
    }
    if paths.is_empty() {
        return;
    }
    kprintln!("  desktop     : {} {} item(s) to the clipboard", if cut { "cut" } else { "copied" }, paths.len());
    clipboard::set_files(paths, cut);
}

/// Файлы из буфера обмена — в каталог стола (24.11). Копирует «Файлы» без
/// окна (`files --paste`): большой файл не держит стол, а значки появятся
/// сами — каталог стола наблюдается.
fn desktop_paste() {
    let Some((paths, cut)) = clipboard::files() else {
        kprintln!("  desktop     : paste: no files on the clipboard");
        return;
    };
    let dir = context::desktop_dir();
    let _ = context::ensure_dir(&dir);
    let command = alloc::format!("/bin/files --paste {dir}");
    match crate::user::spawn(&command, crate::user::session::credentials()) {
        Ok(_) => kprintln!("  desktop     : pasting {} item(s){} into {dir}", paths.len(), if cut { " (cut)" } else { "" }),
        Err(err) => kprintln!("  desktop     : cannot paste: {err}"),
    }
}

/// «Параметры значков рабочего стола» (24.11): the dialog `/bin/deskicon`
/// — checkboxes of the system icons, a preview, «Сменить значок…» and
/// «Обычный значок». The entry point for «Персонализация».
pub fn open_desktop_icons_dialog(desktop: &mut Compositor) {
    start(desktop, "/bin/deskicon");
    kprintln!("  desktop     : desktop icons dialog requested");
}

/// The system icon selected on the desktop (24.11, `deskicons`).
fn selected_special(desktop: &Compositor) -> Option<deskicons::Special> {
    let index = desktop.icon_selection()?;
    deskicons::of_item(&desktop.icon_kind(index)?, desktop.icon_path(index).as_deref())
}

/// Что выбрано на столе, если это файл или каталог: путь и подпись.
///
/// Системный значок сюда не попадает: у него нет пути, а переименовать
/// «Settings» нечем.
fn selected_entry(desktop: &Compositor) -> Option<(String, String)> {
    let index = desktop.icon_selection()?;
    let path = desktop.icon_path(index)?;
    let label = desktop.icon_label(index)?;
    Some((path, label))
}

/// Разобрать клавишу, пока открыто меню стола.
///
/// Возвращает `true`, если клавиша меню понадобилась. `false` означает, что её
/// разберёт кто-нибудь ещё, — тогда меню остаётся открытым, и это намеренно:
/// закрывать его на всякую незнакомую клавишу значило бы терять набранное имя
/// от случайного нажатия.
fn handle_context_key(desktop: &mut Compositor, event: KeyEvent, status: &Status) -> bool {
    match desktop.context_key(event) {
        context::Reply::Ignored => false,
        context::Reply::Handled => {
            desktop.present();
            true
        }
        context::Reply::Close => {
            desktop.close_context();
            kprintln!("  desktop     : context menu closed");
            desktop.present();
            true
        }
        context::Reply::Run(action) => {
            context_action(desktop, action, status);
            desktop.refresh_panel(status);
            desktop.present();
            true
        }
    }
}

/// Стереть содержимое корзины — ответ «Удалить навсегда» на вопрос об очистке.
fn empty_trash(desktop: &mut Compositor) {
    match trash::empty() {
        Ok(count) => {
            kprintln!("  desktop     : emptied the trash, {count} items");
        }
        Err(err) => kprintln!("  desktop     : cannot empty the trash: {err}"),
    }
    desktop.reload_icons();
}

/// «Свойства» записи стола одной строкой: тип и размер (у ярлыка — команда).
fn entry_facts(path: &str, label: &str) -> String {
    // У ярлыка в пути — команда запуска: такого файла нет, и ответ — она сама.
    match crate::fs::resolve_as(crate::user::session::credentials(), path, crate::vfs::perm::Access::NONE) {
        Some(Ok(node)) => {
            let meta = node.metadata();
            let directory = meta.kind == crate::vfs::NodeKind::Directory;
            let kind = sysconf::filetypes::kind_of(label, directory);
            if directory {
                alloc::format!("{label} — {}", kind.name.to_lowercase())
            } else {
                alloc::format!("{label} — {}, {}", kind.name.to_lowercase(), human_size(meta.size))
            }
        }
        _ => alloc::format!("{label}: {path}"),
    }
}

/// The picked desktop icons (25.11, «7-Zip ▸»): the ones marked, else the
/// one the menu is open on.
fn zip_paths(desktop: &Compositor) -> alloc::vec::Vec<(String, String)> {
    let mut entries = selected_entries(desktop);
    if entries.is_empty() {
        entries.extend(selected_entry(desktop));
    }
    entries
}

/// What «7-Zip ▸» offers for the picked icons (25.11): archive items when
/// every one is an archive; the names 7-Zip would give.
fn zip_info(desktop: &Compositor) -> context::ZipInfo {
    let entries = zip_paths(desktop);
    let paths: alloc::vec::Vec<&str> = entries.iter().map(|(path, _)| path.as_str()).collect();
    let single_dir = paths.len() == 1 && desktop.icon_selection().is_some_and(|index| matches!(desktop.icon_kind(index), Some(icons::Kind::Folder)));
    let name = |ext: &str| String::from(context::base_name(&sysconf::filetypes::add_to_target(&paths, single_dir, ext)));
    context::ZipInfo {
        archive: !paths.is_empty() && !single_dir && paths.iter().all(|path| sysconf::filetypes::is_archive(path)),
        add_7z: name("7z"),
        add_zip: name("zip"),
        folder: paths.first().map(|path| sysconf::filetypes::archive_stem(context::base_name(path))).unwrap_or_default(),
    }
}

/// Run an item of «7-Zip ▸» (25.11): `/bin/archiver` with the picked icons
/// (an archive command — with the first archive). The launch line is at most
/// 255 bytes: what does not fit is left out, as for «Свойства».
fn run_zip(desktop: &mut Compositor, zip: context::Zip) {
    let entries = zip_paths(desktop);
    let one = matches!(zip, context::Zip::Open | context::Zip::OpenAs(_) | context::Zip::Extract);
    let mut line = String::from("/bin/archiver");
    let command = zip.command();
    if !command.is_empty() {
        line.push(' ');
        line.push_str(&command);
    }
    let mut count = 0;
    for (path, _) in entries.iter().take(if one { 1 } else { usize::MAX }) {
        let word = panel::pct(path);
        if line.len() + word.len() + 1 > 250 {
            break;
        }
        line.push(' ');
        line.push_str(&word);
        count += 1;
    }
    if count == 0 {
        return;
    }
    kprintln!("  desktop     : 7-Zip {zip:?} for {count} item(s)");
    start(desktop, &line);
}

/// Verbs of the open desktop menu (25.11): the verb and the path it acts on.
static VERBS: SpinLock<alloc::vec::Vec<(sysconf::store::Verb, String)>> = SpinLock::new(alloc::vec::Vec::new());

/// `items` with the verbs of the settings store for what the menu is opened
/// on (`what`: "entry" — a file or folder of the desktop, "desktop" — the
/// empty desktop): before «Свойства» when the menu ends with it, else at the
/// end. Extended verbs (`extended=1`) only while Shift is held.
fn with_store_verbs(desktop: &mut Compositor, items: &[context::Action], what: &str) -> alloc::vec::Vec<context::Action> {
    use sysconf::store;
    let mut out = items.to_vec();
    let target = match what {
        "entry" => selected_entry(desktop).map(|(path, label)| {
            let directory = desktop.icon_selection().is_some_and(|index| matches!(desktop.icon_kind(index), Some(icons::Kind::Folder)));
            (path, store::verb_types(&label, directory))
        }),
        "desktop" => Some((context::desktop_dir(), alloc::vec![String::from("desktop")])),
        _ => None,
    };
    let Some((path, types)) = target else {
        VERBS.lock().clear();
        desktop.context_verbs(alloc::vec::Vec::new());
        return out;
    };
    let shift = crate::input::modifiers().contains(crate::input::Modifiers::SHIFT);
    let pairs = crate::config::registry::list(None, "shell/");
    let refs: alloc::vec::Vec<&str> = types.iter().map(String::as_str).collect();
    let verbs = store::verbs(&pairs, &refs, shift);
    kprintln!(
        "  desktop     : menu verbs{} [{}]",
        if shift { " (shift)" } else { "" },
        verbs.iter().map(|verb| verb.id.as_str()).collect::<alloc::vec::Vec<_>>().join(", ")
    );
    desktop.context_verbs(verbs.iter().map(|verb| (verb.caption.clone(), verb.icon.clone())).collect());
    let at = if out.last() == Some(&context::Action::Properties) { out.len() - 1 } else { out.len() };
    for index in (0..verbs.len()).rev() {
        out.insert(at, context::Action::Verb(index as u8));
    }
    *VERBS.lock() = verbs.into_iter().map(|verb| (verb, path.clone())).collect();
    out
}

/// Run verb `index` of the open desktop menu (25.11).
fn run_verb(desktop: &mut Compositor, index: u8) {
    use sysconf::store;
    let Some((verb, path)) = VERBS.lock().get(usize::from(index)).cloned() else {
        desktop.close_context();
        return;
    };
    kprintln!("  desktop     : verb '{}' on '{path}'", verb.id);
    match verb.command.as_str() {
        store::VERB_LOCATION => {
            desktop.close_context();
            // «Файлы» on the folder with the item selected (`files <file>`).
            start(desktop, &alloc::format!("/bin/files {path}"));
        }
        store::VERB_COPY_AS_PATH => {
            desktop.close_context();
            clipboard::set_text(alloc::format!("\"{path}\""));
            kprintln!("  desktop     : copied as path \"{path}\"");
        }
        store::VERB_EMPTY_FOLDER => {
            let children: alloc::vec::Vec<(String, String)> = match crate::fs::list(&path) {
                Some(Ok(entries)) => entries
                    .into_iter()
                    .map(|entry| entry.name)
                    .filter(|name| name != "." && name != "..")
                    .map(|name| (alloc::format!("{}/{name}", path.trim_end_matches('/')), name))
                    .collect(),
                _ => alloc::vec::Vec::new(),
            };
            if children.is_empty() {
                desktop.context_note("Папка уже пуста");
                return;
            }
            desktop.close_context();
            let label = String::from(context::base_name(&path));
            let question = alloc::format!("Удалить содержимое папки «{label}»? Объектов: {}", children.len());
            *DELETE_PENDING.lock() = children;
            EMPTY_PENDING.store(false, Ordering::Relaxed);
            let rect = layout(desktop, App::DeleteAsk);
            if let Some(window) = Window::dialog(App::DeleteAsk, rect, desktop.scale(), Dialog::Delete { question, forever: false }) {
                desktop.push(window);
                kprintln!("  desktop     : opened '{}' to empty '{path}'", App::DeleteAsk.title());
                log_focus(desktop);
            }
        }
        command if command.starts_with('@') => desktop.context_note("Неизвестное действие"),
        _ => {
            desktop.close_context();
            start(desktop, &verb.command_for(&path));
        }
    }
}

/// Что ждёт ответа окна «Удаление файла»: путь и подпись.
static DELETE_PENDING: SpinLock<alloc::vec::Vec<(String, String)>> = SpinLock::new(alloc::vec::Vec::new());

/// Окно «Удаление» открыто вопросом об очистке корзины, а не об удалении
/// выделенного (21.11).
static EMPTY_PENDING: AtomicBool = AtomicBool::new(false);

/// Перенести записи стола в корзину; ответ — в меню (если открыто) и журнал.
fn trash_entries(desktop: &mut Compositor, entries: &[(String, String)]) {
    let (mut deleted, mut last_error) = (0usize, None);
    for (path, _) in entries {
        match trash::trash(path) {
            Ok(name) => {
                kprintln!("  desktop     : deleted '{path}' to the trash as '{name}'");
                deleted += 1;
            }
            Err(err) => {
                kprintln!("  desktop     : cannot delete '{path}': {err}");
                last_error = Some(err);
            }
        }
    }
    match (deleted, last_error) {
        (_, Some(err)) => desktop.context_note(&err),
        (1, None) => desktop.context_note(&alloc::format!("deleted {}", entries[0].1)),
        (n, None) if n > 1 => desktop.context_note(&alloc::format!("deleted {n} items")),
        _ => {}
    }
    if deleted > 0 {
        desktop.reload_icons();
        log_icons(desktop);
    }
}

/// Размер для человека: «12 КБ», «3,4 МБ».
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["КБ", "МБ", "ГБ", "ТБ"];
    if bytes < 1024 {
        return alloc::format!("{bytes} байт");
    }
    let mut value = bytes * 10 / 1024;
    let mut unit = 0;
    while value >= 10 * 1024 && unit + 1 < UNITS.len() {
        value /= 1024;
        unit += 1;
    }
    if value >= 100 {
        alloc::format!("{} {}", value / 10, UNITS[unit])
    } else {
        alloc::format!("{},{} {}", value / 10, value % 10, UNITS[unit])
    }
}

/// Записать в журнал, что сейчас лежит на столе.
///
/// Не украшение вывода: содержимое каталога стола видно только глазами, а
/// снимок экрана доказательством не считается — он показывает последний
/// нарисованный кадр. Эта строка — единственный способ проверить, что созданный
/// файл появился на столе, а удалённый исчез.
/// Где стоят значки стола (22.12, стенд `desk-freeplace` целится по этим
/// строкам): `desktop     : icon 'подпись' at X,Y WxH`.
fn log_icon_spots(desktop: &Compositor) {
    for (label, rect) in desktop.icon_spots() {
        kprintln!("  desktop     : icon '{label}' at {},{} {}x{}", rect.x, rect.y, rect.w, rect.h);
    }
}

fn log_icons(desktop: &Compositor) {
    let (total, entries) = desktop.icon_counts();
    kprintln!(
        "  desktop     : icons {total}, {entries} from {}",
        context::desktop_dir()
    );
}

/// Записать в журнал, какое окно стало активным.
///
/// Не украшение вывода: рабочий стол — единственная часть системы, у которой
/// нет собственного текстового вывода, и без этих строк проверить её мог бы
/// только человек, глядящий на экран. Снимок экрана доказательством не является
/// — он показывает последний нарисованный кадр, а не текущее состояние.
fn log_focus(desktop: &Compositor) {
    if let Some(app) = desktop.focused_app() {
        kprintln!("  desktop     : focus '{}'", name_of(desktop, app));
    }
}

// ---------------------------------------------------------------------------
// Окна пользовательских программ (фаза 47a)
// ---------------------------------------------------------------------------

/// Почему окно программе не досталось.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowError {
    /// Графики на машине нет вовсе — окну негде быть.
    NoDesktop,
    /// Стол занят сборкой кадра. Ответ временный: стоит попробовать ещё раз.
    ///
    /// Отдельно от [`WindowError::NoDesktop`] намеренно: «окна не будет
    /// никогда» и «окна нет сию секунду» — разные ответы, и программа,
    /// получившая на второй первый, зря закончила бы работу.
    Busy,
    /// Окно с этим номером у задачи уже есть — см. [`App::Program`].
    Exists,
    /// Окна с таким номером нет.
    NoWindow,
    /// Не хватило памяти под поверхность окна.
    NoMemory,
}

/// Чем ответить, когда стол не дался.
fn unavailable() -> WindowError {
    if graphics() { WindowError::Busy } else { WindowError::NoDesktop }
}

/// Попросить окно программы закрыться. `true` — просьба ушла в очередь.
///
/// `false` означает «это не окно программы», а не «не получилось»: обычное окно
/// закрывают на месте, спрашивать там некого.
fn request_close(desktop: &mut Compositor, app: App) -> bool {
    if !matches!(app, App::Program(..)) {
        return false;
    }
    let Some(window) = desktop.find(app) else {
        return false;
    };
    window.push_event(WinEvent { kind: WIN_CLOSE, code: 0, x: 0, y: 0 });
    // Время первой просьбы: пролежит непрочитанной — программа не отвечает.
    if window.close_asked == 0 {
        let now = crate::time::uptime_ms().max(1);
        // Окно уже помечено «Не отвечает»: ждать ещё десять секунд незачем,
        // «Завершить программу» спросят на ближайшем кадре (как в Windows).
        window.close_asked = if window.hung { now.saturating_sub(HUNG_AFTER_MS).max(1) } else { now };
    }
    true
}

/// Сколько молчания на события (щелчки, клавиши) делает окно «Не отвечает».
const STALLED_AFTER_MS: u64 = 5_000;

/// Сторож неотвечающих окон: программа, не забирающая события дольше
/// [`STALLED_AFTER_MS`], получает в заголовке «(Не отвечает)»; очнулась —
/// приписка снимается. Стол при этом ничего не ждёт: смотрится только очередь
/// событий окна, которую он сам же и наполняет.
fn watch_stalled(desktop: &mut Compositor) {
    let now = crate::time::uptime_ms();
    let focus = desktop.focused_app();
    for app in desktop.program_apps() {
        let Some(window) = desktop.find(app) else {
            continue;
        };
        let hung = window.stalled_ms(now) >= STALLED_AFTER_MS;
        if window.set_hung(hung, focus == Some(app)) {
            let name = String::from(window.caption());
            kprintln!("  desktop     : '{name}' {}", if hung { "stopped reading events (marked Not responding)" } else { "reads events again (Not responding removed)" });
            // Кнопка на панели задач носит то же имя.
            desktop.refresh_panel(&status_now());
        }
    }
    // Окна программ для Диспетчера задач (22.12, `SYS_PROCINFO`): снимок
    // собирается, только пока его спрашивают — в простое стол ничего не копит.
    if now < WINDOWS_WANTED_UNTIL.load(core::sync::atomic::Ordering::Relaxed) {
        let mut facts = Vec::new();
        for app in desktop.program_apps() {
            if let (App::Program(task, _), Some(window)) = (app, desktop.find(app)) {
                facts.push((task, window.hung, String::from(window.caption())));
            }
        }
        *WINDOWS_SEEN.lock() = facts;
    }
}

/// Окна программ, последний снимок стола: задача, «Не отвечает», заголовок.
static WINDOWS_SEEN: SpinLock<Vec<(u32, bool, String)>> = SpinLock::new(Vec::new());
/// До какого мгновения (мс работы) стол обновляет [`WINDOWS_SEEN`].
static WINDOWS_WANTED_UNTIL: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Окна программ для Диспетчера задач (22.12): задача, «Не отвечает»,
/// заголовок. Снимок стола не старше кадра; первый вопрос после тишины
/// получает прошлый снимок, а стол начинает собирать на десять секунд вперёд.
#[must_use]
pub fn taskmgr_windows() -> Vec<(u32, bool, String)> {
    WINDOWS_WANTED_UNTIL.store(crate::time::uptime_ms() + 10_000, core::sync::atomic::Ordering::Relaxed);
    WINDOWS_SEEN.lock().clone()
}

/// Через сколько молчания на просьбу закрыться спросить «Завершить?».
const HUNG_AFTER_MS: u64 = 10_000;

/// Окно, о котором открыт вопрос «Программа не отвечает».
static HUNG: SpinLock<Option<App>> = SpinLock::new(None);
/// Задача, которую велено снять, — снимает [`tick`] вне замка стола.
static HUNG_KILL: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Окно, о котором сервер Wayland сказал «не отвечает» (P4): задача, номер
/// окна, сколько секунд. Просьбу закрыться он читает сразу и передаёт
/// клиенту — непрочитанной в очереди окна она не лежит, и [`watch_hung`]
/// по очереди её бы не увидел никогда.
static UNANSWERED: SpinLock<Option<(u32, u32, u64)>> = SpinLock::new(None);

/// Сервер Wayland: окно `slot` задачи `task` не закрылось на просьбу за
/// `seconds` секунд или клиент не отвечает на `ping`. Стол спросит
/// «Программа не отвечает — Завершить / Подождать».
pub fn report_unresponsive(task: u32, slot: u32, seconds: u64) {
    *UNANSWERED.lock() = Some((task, slot, seconds));
}

/// Найти окно, не прочитавшее просьбу закрыться за [`HUNG_AFTER_MS`], и
/// спросить о нём (макет 18).
fn watch_hung(desktop: &mut Compositor) {
    let asked = *HUNG.lock();
    if let Some(target) = asked {
        // Программа очнулась и закрылась сама — вопрос больше не нужен.
        if desktop.find(target).is_none() {
            *HUNG.lock() = None;
            if desktop.close(App::Hung) {
                kprintln!("  desktop     : the program closed by itself");
            }
        }
        return;
    }
    let now = crate::time::uptime_ms();
    let mut found = None;
    if let Some((task, slot, seconds)) = UNANSWERED.lock().take() {
        let app = App::Program(task, slot);
        if desktop.find(app).is_some() {
            found = Some((app, seconds));
        }
    }
    let apps = if found.is_none() { desktop.program_apps() } else { Vec::new() };
    for app in apps {
        let Some(window) = desktop.find(app) else {
            continue;
        };
        if window.close_asked == 0 {
            continue;
        }
        if !window.close_pending() {
            // Прочитала: отвечает (может спрашивать «Сохранить?»).
            window.close_asked = 0;
            continue;
        }
        if now.saturating_sub(window.close_asked) >= HUNG_AFTER_MS {
            found = Some((app, now.saturating_sub(window.close_asked) / 1000));
            break;
        }
    }
    let Some((app, seconds)) = found else {
        return;
    };
    let name = name_of(desktop, app);
    let rect = layout(desktop, App::Hung);
    let dialog = Dialog::NotResponding { name: name.clone(), seconds };
    if let Some(window) = Window::dialog(App::Hung, rect, desktop.scale(), dialog) {
        *HUNG.lock() = Some(app);
        desktop.push(window);
        kprintln!("  desktop     : '{name}' is not responding");
        log_focus(desktop);
    }
}

/// Завести задаче `task` окно номер `slot` поверх её поверхности.
///
/// Пиксели принадлежат не окну: [`Surface`] здесь заимствованная, построенная
/// поверх кадров, которые выдал и которыми владеет [`crate::user`]. Окно живёт
/// ровно столько же, сколько они, и снимает их тот же путь, что снимает окно.
pub fn open_window(task: u32, slot: u32, title: &str, pixels: Surface) -> Result<(), WindowError> {
    open_window_with(task, slot, title, pixels, true, false)
}

/// How long a program window waits, unseen, for its first picture (23.12).
const VEIL_MS: u64 = 2_000;

/// То же, что [`open_window`], но окно может быть без рамки стола (`framed`
/// — `false`): заголовок и кнопки рисует сама программа (фаза 71i, окна
/// сервера Wayland).
pub fn open_window_framed(task: u32, slot: u32, title: &str, pixels: Surface, framed: bool) -> Result<(), WindowError> {
    open_window_with(task, slot, title, pixels, framed, true)
}

/// `painted` — the surface already holds a picture (Wayland). An empty one of
/// a native program is not shown before its first commit (23.12): a blank
/// frame flashed in the middle of the screen, and Win+X, dialogs over their
/// owner and others then jumped to their place.
fn open_window_with(task: u32, slot: u32, title: &str, pixels: Surface, framed: bool, painted: bool) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    let (w, h) = (pixels.width(), pixels.height());
    // Значок и группа на панели — по программе задачи. Считаются до стола:
    // путь программы лежит под её замком, а под замком стола его не берут.
    let (art, group) = appicon::of_task(task, title);
    // Задание процесса — для заставки запуска (21.11): окно ли это
    // запущенной игры. Тоже до стола.
    let job = crate::user::job_of_task(task);
    // Where it was launched from (25.11): its monitor, not the primary.
    let from = origin::of_task(task, job);
    let opened = with_desktop(|desktop| {
        if desktop.index_of(app).is_some() {
            return Err(WindowError::Exists);
        }
        let scale = desktop.scale();
        // Окно выше поверхности на полосу заголовка: программа просит место
        // **под содержимое**, а полосу рисует ядро. Считать иначе значило бы
        // отдавать ей окно, в котором её же рисунок наполовину под заголовком.
        // Classic (23.11): plus the Windows 98 frame on the sides and below.
        // 23.12: a program that draws the title band itself (`WIN_STYLE_OWN_TITLE`
        // at the opening) gets a window as big as its pixels - the band is
        // the first rows of them.
        let own_title = framed
            && Window::own_title_allowed()
            && OPEN_STYLE.lock().as_ref().is_some_and(|(owner, flags)| *owner == task && flags & user_abi::WIN_STYLE_OWN_TITLE != 0);
        let (chrome_w, chrome_h) = if own_title {
            (0, 0)
        } else if framed {
            Window::chrome_for(scale)
        } else {
            (0, 0)
        };
        let full_w = w.saturating_add(chrome_w);
        let full_h = h.saturating_add(chrome_h);
        // Окно программы открывается по центру рабочей области монитора, с
        // которого его запустили (25.11, `origin`); следующее окно той же
        // программы (диалог) — над её окном, на его мониторе.
        let parent = desktop.task_window_rect(task);
        let p = match parent {
            Some(rect) => desktop.work_at(Some((rect.x + rect.w as i32 / 2, rect.y + rect.h as i32 / 2))),
            None => desktop.work_at(from),
        };
        let screen = p.w;
        let work = p.h.max(1);
        // На телефоне окно программы открывается во весь экран, как у Android
        // (05.11): рамку держит стол, пиксели лежат в ней по центру или
        // срезаны (NetSurf просит 800×600 на экране шириной 720), а умеющей
        // менять размер программе уходит просьба заполнить рамку. Кнопка «на
        // весь экран» возвращает окно к обычному размеру телефона.
        let mobile = theme::is_mobile();
        let rect = if mobile {
            desktop.app_area()
        } else if let Some(over) = parent {
            // Над окном программы, в пределах его монитора.
            let x = over.x + (over.w as i32 - full_w as i32) / 2;
            let y = over.y + (over.h as i32 - full_h as i32) / 2;
            let x = x.min(p.right() - full_w as i32).max(p.x);
            let y = y.min(p.bottom() - full_h as i32).max(p.y);
            desktop.cascade(Rect::new(x, y, full_w, full_h))
        } else {
            // По центру; второе окно на том же месте — каскадом (20.11).
            desktop.cascade(Rect::new(
                p.x + ((screen.saturating_sub(full_w)) / 2) as i32,
                p.y + ((work.saturating_sub(full_h)) / 2) as i32,
                full_w,
                full_h,
            ))
        };
        let mut window = Window::program_with(app, rect, scale, title, pixels, own_title).ok_or(WindowError::NoMemory)?;
        window.art = Some(art);
        window.group = group;
        desktop.pointer_idle();
        if !framed {
            window.frameless = true;
        }
        if mobile {
            window.fit_frame(Some(desktop.mobile_rect()), true);
            kprintln!("  desktop     : '{title}' {w}x{h} fills the screen at {}x{}", rect.w, rect.h);
        } else if framed {
            // Заголовок нарисован при создании окна, до значка — перерисовать.
            window.draw_decorations(true);
        } else {
            window.redraw_content();
        }
        if !painted && !mobile {
            window.veiled_until = crate::time::uptime_ms() + VEIL_MS;
        }
        desktop.push(window);
        kprintln!(
            "  desktop     : opened '{title}' for {}",
            crate::sched::TaskId::new(task)
        );
        // Style flags given with the request (27.11): before the first frame.
        let style = OPEN_STYLE.lock().take().filter(|(owner, _)| *owner == task);
        if let Some((_, flags)) = style {
            kprintln!("  desktop     : '{title}' styled at its opening ({flags:#x})");
            let _ = apply_style(desktop, task, slot, flags, (0, 0));
        }
        log_output(desktop, app);
        log_window(desktop, app, true);
        desktop.refresh_panel(&status_now());
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()));
    if opened.is_ok() {
        launch::window_opened(task, job);
    }
    opened
}

/// Открыть всплывающее окно программы над её окном `owner` (фаза 62e,
/// `user_abi::SYS_WINPOPUP`): `anchor` — от угла содержимого владельца.
pub fn open_popup(
    task: u32,
    slot: u32,
    title: &str,
    pixels: Surface,
    owner: u32,
    anchor: (i32, i32),
) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    let owner = App::Program(task, owner);
    let (w, h) = (pixels.width(), pixels.height());
    with_desktop(|desktop| {
        if desktop.index_of(app).is_some() {
            return Err(WindowError::Exists);
        }
        let rect = desktop.popup_rect(owner, anchor, w, h).ok_or(WindowError::NoWindow)?;
        let mut window = Window::popup_program(app, rect, desktop.scale(), title, pixels)
            .ok_or(WindowError::NoMemory)?;
        window.anchor = anchor;
        desktop.push_popup(window, owner);
        kprintln!(
            "  desktop     : popup '{title}' for {} over '{}'",
            crate::sched::TaskId::new(task),
            name_of(desktop, owner)
        );
        log_window(desktop, app, false);
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Переставить всплывающее окно программы (фаза 62e, `user_abi::SYS_WINPLACE`).
pub fn place_window(task: u32, slot: u32, anchor: (i32, i32)) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        if !desktop.place_popup(app, anchor) {
            return Err(WindowError::NoWindow);
        }
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Показать на экране то, что программа нарисовала в своей поверхности.
///
/// `area` — в координатах поверхности, `None` — «всё окно». Вылезающее за её
/// край обрезается, а не отвергается: программа считает в своих координатах и о
/// полосе заголовка не знает ничего.
pub fn commit_window(task: u32, slot: u32, area: Option<Rect>) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        let Some(window) = desktop.find(app) else {
            return Err(WindowError::NoWindow);
        };
        window.commit(area);
        if window.veiled_until != 0 {
            desktop.reveal(app);
        }
        COMMITS.fetch_add(1, Ordering::Relaxed);
        // Кадр — не чаще раза в [`COMMIT_FRAME_MS`] (05.11): NetSurf сообщает
        // о каждом нарисованном куске страницы, и пересборка экрана на каждое
        // сообщение под замком стола на телефоне съедала всё — экран, касания
        // и USB стояли минутами. Отложенное соберёт ближайший кадр стола.
        let now = crate::time::uptime_ms();
        let last = LAST_COMMIT_FRAME.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= COMMIT_FRAME_MS {
            LAST_COMMIT_FRAME.store(now, Ordering::Relaxed);
            desktop.present();
        } else {
            set_animating(true);
            crate::sched::wake_input();
        }
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Сколько раз программы сообщали о нарисованном (для отладочной полосы).
pub static COMMITS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Когда кадр собирался по сообщению программы (мс) и как часто можно.
static LAST_COMMIT_FRAME: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
const COMMIT_FRAME_MS: u64 = 16;

/// Начать перетаскивание окна программы (фаза 71i, `xdg_toplevel.move`):
/// программа без рамки стола, нажав кнопку на своей полосе заголовка, просит
/// стол тащить окно, пока кнопка не отпущена. Захват указателя программой
/// снимается — дальше движения достаются столу.
pub fn begin_move(task: u32, slot: u32) -> Result<(), WindowError> {
    begin_drag(task, slot, None)
}

/// Начать изменение размера окна программы (`xdg_toplevel.resize`) за края
/// `edges` ([`window::EDGE_LEFT`] и прочие; 0 — правый нижний угол).
pub fn begin_resize(task: u32, slot: u32, edges: u8) -> Result<(), WindowError> {
    begin_drag(task, slot, Some(edges))
}

fn begin_drag(task: u32, slot: u32, resize: Option<u8>) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        if desktop.index_of(app).is_none() {
            return Err(WindowError::NoWindow);
        }
        desktop.drop_capture();
        if let Some(edges) = resize {
            desktop.set_resize_drag(app, edges);
            kprintln!("  desktop     : resizing '{}'", name_of(desktop, app));
        } else {
            desktop.set_drag(Some(app));
            kprintln!("  desktop     : drag '{}'", name_of(desktop, app));
        }
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Развернуть (`on`) или вернуть окно программы (`xdg_toplevel.set_maximized`
/// и `unset_maximized`). Уже в нужном состоянии — ничего.
pub fn maximize_window(task: u32, slot: u32, on: bool) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        let now = desktop.find(app).ok_or(WindowError::NoWindow)?.is_maximized();
        if now != on && desktop.toggle_maximize(app) {
            kprintln!("  desktop     : resized '{}'", name_of(desktop, app));
            log_window(desktop, app, true);
            desktop.present();
        }
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Открыть окно программы во весь монитор (`on`) или вернуть
/// (`xdg_toplevel.set_fullscreen` и `unset_fullscreen`, 20.11). Уже в нужном
/// состоянии — ничего.
pub fn fullscreen_window(task: u32, slot: u32, on: bool) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        let now = desktop.find(app).ok_or(WindowError::NoWindow)?.fullscreen;
        if now != on && desktop.set_fullscreen(app, on) {
            kprintln!("  desktop     : '{}' {} fullscreen", name_of(desktop, app), if on { "entered" } else { "left" });
            log_window(desktop, app, true);
            desktop.present();
        }
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// G5 (22.11): fullscreen on the monitor under the desktop point `at`
/// (`xdg_toplevel.set_fullscreen(output)`). A window fullscreen on another
/// monitor moves over.
pub fn fullscreen_window_at(task: u32, slot: u32, at: (i32, i32)) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        let window = desktop.find(app).ok_or(WindowError::NoWindow)?;
        let (now, rect) = (window.fullscreen, window.rect);
        if now && rect.contains(at.0, at.1) {
            return Ok(());
        }
        if now {
            desktop.set_fullscreen(app, false);
        }
        if desktop.set_fullscreen_at(app, true, Some(at)) {
            kprintln!("  desktop     : '{}' entered fullscreen on the monitor at {},{}", name_of(desktop, app), at.0, at.1);
            log_window(desktop, app, true);
            desktop.present();
        }
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Открыто ли окно программы во весь экран.
#[must_use]
pub fn window_fullscreen(task: u32, slot: u32) -> bool {
    with_desktop(|desktop| desktop.find(App::Program(task, slot)).is_some_and(|window| window.fullscreen)).unwrap_or(false)
}

/// Развёрнуто ли окно программы.
#[must_use]
pub fn window_maximized(task: u32, slot: u32) -> bool {
    with_desktop(|desktop| desktop.find(App::Program(task, slot)).is_some_and(|window| window.is_maximized())).unwrap_or(false)
}

/// Где окно программы стоит на экране — всплывающим окнам Wayland, чтобы
/// меню у края экрана открывалось в другую сторону (фаза 71i).
pub fn window_rect(task: u32, slot: u32) -> Option<Rect> {
    with_desktop(|desktop| desktop.rect_of(App::Program(task, slot))).flatten()
}

/// 26.11: the pointer in the pixels of a program window (from the corner
/// of its content) - where a pointer lock that moved the pointer in put it.
pub fn pointer_in_window(task: u32, slot: u32) -> Option<(i32, i32)> {
    with_desktop(|desktop| {
        let (x, y) = desktop.pointer_position();
        desktop.find(App::Program(task, slot)).map(|window| {
            let (ox, oy) = window.content_origin();
            (x - ox, y - oy)
        })
    })
    .flatten()
}

/// G5 (21.11): where a popup of the program window `slot` may go - the
/// corner of the window's pixels (popup anchors count from it) and the
/// monitor under `point` (relative to that corner; the popup's anchor). A
/// menu of a window on the right monitor stays there instead of being
/// pushed onto the primary one.
pub fn popup_bounds(task: u32, slot: u32, point: (i32, i32)) -> Option<((i32, i32), Rect)> {
    with_desktop(|desktop| desktop.popup_bounds(App::Program(task, slot), point)).flatten()
}

/// Свернуть окно программы (`xdg_toplevel.set_minimized`).
pub fn minimize_window(task: u32, slot: u32) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        if desktop.minimize(app) {
            kprintln!("  desktop     : minimized '{}'", name_of(desktop, app));
            log_focus(desktop);
            desktop.refresh_panel(&status_now());
            desktop.present();
        }
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Заголовок вкладки, заданный программой (`OSC 0;…`/`OSC 2;…`, 21.12):
/// держится, пока программа идёт, и уходит вместе с ней.
static PROGRAM_TITLE: [SpinLock<Option<String>>; crate::sched::MAX_SESSIONS] =
    [const { SpinLock::new(None) }; crate::sched::MAX_SESSIONS];

/// Запомнить заголовок программы вкладки `session`. `true` — он новый.
pub fn set_program_title(session: usize, title: &str) -> bool {
    let mut slot = PROGRAM_TITLE[session.min(crate::sched::MAX_SESSIONS - 1)].lock();
    if slot.as_deref() == Some(title) {
        return false;
    }
    *slot = Some(String::from(title));
    true
}

/// Как часто мигает курсор терминала, мс (как у Windows).
const BLINK_PERIOD_MS: u64 = 530;
static BLINK_AT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Шаг терминала (21.12), его зовут циклы первой оболочки: запасные шрифты,
/// если их не было при подъёме стола, фокус окон терминала (без фокуса —
/// курсор контуром) и мигание курсора в окне с фокусом.
pub fn terminal_tick() {
    glyphs::load();
    // Каретка полей ввода стола (23.12): «Параметры», «Пуск», вход.
    if mini_ui::caret::due() && !crate::power::screen_is_off() {
        with_desktop(|desktop| {
            mini_ui::caret::begin_frame();
            desktop.caret_tick();
            desktop.present();
        });
    }
    let now = crate::time::uptime_ms();
    if now.saturating_sub(BLINK_AT.load(Ordering::Relaxed)) < BLINK_PERIOD_MS || crate::power::screen_is_off() {
        return;
    }
    BLINK_AT.store(now, Ordering::Relaxed);
    with_desktop(|desktop| {
        let focused = desktop.focused_app();
        let mut changed = false;
        for app in desktop.terminal_apps() {
            if let Some(window) = desktop.find(app) {
                let mine = focused == Some(app);
                changed |= window.term_cursor_tick(mine, mine);
            }
        }
        if changed {
            desktop.present();
        }
    });
}

/// Перед приглашением (21.12): вернуть терминалу вкладки режимы, которые
/// оставила программа — спрятанный курсор (Ink прячет его `CSI ?25l`, и
/// снятая по ^C программа его не возвращала: в строке ввода курсора не было
/// видно), форму курсора, второй экран, область прокрутки, цвета.
pub fn term_reset_modes() {
    let session = crate::sched::session();
    with_session_window(session, |window| {
        let changed = window.with_session(session, Window::term_reset_modes);
        if changed & mini_ui::text::RESET_CURSOR != 0 {
            kprintln!("  terminal    : cursor shown again at the prompt (a program left it hidden)");
        }
        if changed & !mini_ui::text::RESET_CURSOR != 0 {
            kprintln!("  terminal    : modes reset at the prompt ({changed:#x}: shape/alternate/region)");
        }
    });
}

/// Подпись окна терминала: `Some` — что в нём сейчас выполняется (терминал
/// T4), `None` — обычная. Видна в заголовке и на кнопке панели задач.
pub fn shell_status(status: Option<&str>) {
    let session = crate::sched::session();
    // Заголовок, заданный программой (`OSC 0`), — пока она идёт (21.12).
    let titled = if status.is_some() { PROGRAM_TITLE[session].lock().clone() } else { None };
    if status.is_none() {
        *PROGRAM_TITLE[session].lock() = None;
    }
    let status = titled.as_deref().or(status);
    with_desktop(|desktop| {
        // Окно, в котором вкладка этой оболочки (20.11: их бывает несколько).
        let app = desktop.terminal_app_of(session);
        let mut visible = false;
        if let Some(window) = desktop.terminal_of(session) {
            if window.has_tabs() {
                let title = status.map_or_else(|| alloc::format!("Терминал {}", session + 1), String::from);
                window.set_tab_title(session, &title);
            }
            visible = window.active_session() == session;
        }
        if !visible {
            desktop.present();
            return;
        }
        let Some(app) = app else {
            desktop.present();
            return;
        };
        let focused = desktop.focused_app() == Some(app);
        let caption = match status {
            Some(status) => alloc::format!("{} — {status}", App::Terminal.caption()),
            None => String::from(App::Terminal.caption()),
        };
        let changed = desktop.find(app).is_some_and(|window| window.set_caption(&caption, focused));
        if changed {
            desktop.refresh_panel(&status_now());
            desktop.present();
        }
    });
}

/// Вид события окна, которого нет в договоре с программами: код клавиши
/// evdev (`code`) и нажатие (`x` = 1) или отпускание (`x` = 0). Получают
/// его только окна, попросившие [`raw_keys_window`], — окна сервера Wayland
/// в ядре (фаза 71i); родным программам он не приходит.
pub const WIN_RAWKEY: u32 = 0x100;

/// G3 (21.11): raw mouse motion (`x`, `y` - device delta, summed while
/// queued), only to Wayland windows ([`raw_keys_window`]).
pub const WIN_RELMOTION: u32 = 0x101;

/// G3: lock (`lock`) or confine the pointer for a program window, `region`
/// in its pixels (`None` - the whole window); `wanted == None` drops it.
pub fn constrain_pointer(task: u32, slot: u32, wanted: Option<(bool, Option<Rect>)>) {
    let app = App::Program(task, slot);
    // 26.11: waits for a busy desktop - a lost request left the desktop
    // confining while Wine had switched to a lock (no relative motion).
    with_desktop_waiting(|desktop| {
        desktop.set_constraint(app, wanted);
        desktop.present();
    });
}

/// G3: is the constraint of the window active now (`false` also when the
/// desktop holds none for it)? `None` - the desktop is busy, ask again.
#[must_use]
pub fn pointer_constrained(task: u32, slot: u32) -> Option<bool> {
    with_desktop(|desktop| {
        desktop.update_constraint();
        let state = desktop.constraint_active(App::Program(task, slot)).unwrap_or(false);
        desktop.present();
        state
    })
}

/// G3: where to put the pointer when the lock of this window ends.
pub fn constraint_hint(task: u32, slot: u32, x: i32, y: i32) {
    with_desktop(|desktop| desktop.set_constraint_hint(App::Program(task, slot), x, y));
}

/// G3: `ui direct on|off` - fullscreen fast path for A/B measurements.
pub fn direct_command(argument: &str) -> String {
    match argument.trim() {
        "on" => compositor::DIRECT.store(true, Ordering::Relaxed),
        "off" => compositor::DIRECT.store(false, Ordering::Relaxed),
        // NVIDIA: scan the game's buffer out directly (page flip, no copy);
        // `flip timed` - without the window notifier (two refresh periods).
        "flip on" | "flip timed" => {
            use crate::display::nvidia_disp::{FLIP, FLIP_STOPPED, FLIP_TIMED};
            FLIP_TIMED.store(argument.trim() == "flip timed", Ordering::Relaxed);
            FLIP_STOPPED.store(false, Ordering::Relaxed);
            FLIP.store(true, Ordering::Relaxed);
        }
        "flip off" => crate::display::nvidia_disp::FLIP.store(false, Ordering::Relaxed),
        // 25.11: game frame fences - waited for by the Wayland server before
        // the show (async, default) or in the game's present call (wait).
        #[cfg(target_arch = "x86_64")]
        "fence async" => crate::linux::drm::set_fence_async(true),
        #[cfg(target_arch = "x86_64")]
        "fence wait" => crate::linux::drm::set_fence_async(false),
        "" => {}
        _ => return String::from("  wldirect: usage `wldirect [on|off|flip on|flip timed|flip off|fence async|fence wait]`"),
    }
    with_desktop(|desktop| {
        desktop.repaint_all();
        desktop.present();
    });
    let (pieces, ns, points, flips) = direct_stats();
    let flip = if !crate::display::nvidia_disp::FLIP.load(Ordering::Relaxed) {
        "off (`wldirect flip on` turns it back on)"
    } else if crate::display::nvidia_disp::FLIP_STOPPED.load(Ordering::Relaxed) {
        "stopped after a display error (`wldirect flip on` tries again)"
    } else if crate::display::nvidia_disp::FLIP_TIMED.load(Ordering::Relaxed) {
        "on, timed (no notifier)"
    } else {
        "on"
    };
    #[cfg(target_arch = "x86_64")]
    let ((fence_async, noted), (held, held_us)) = (crate::linux::drm::fence_stats(), crate::linux::wayland::fence_held());
    #[cfg(not(target_arch = "x86_64"))]
    let ((fence_async, noted), (held, held_us)) = ((false, 0u64), (0u64, 0u64));
    let line = alloc::format!(
        "  wldirect: {} ({pieces} direct copies, {} us each, {} Kpx each; {flips} frames scanned out of client buffers since boot; scanout flip {flip}; frame fences {} - {noted} noted, {held} shows waited {} us each)",
        if compositor::DIRECT.load(Ordering::Relaxed) { "on" } else { "off" },
        ns / pieces.max(1) / 1000,
        points / pieces.max(1) / 1000,
        if fence_async { "async (the desktop waits)" } else { "wait (in the game's present)" },
        held_us / held.max(1),
    );
    // The owner's logs show what was switched (hw-log14: not visible).
    if !argument.trim().is_empty() {
        kprintln!("  desktop     : `wldirect {}` -> {}", argument.trim(), line.trim_start());
    }
    line
}

/// G3: `wl_pointer.set_cursor` - the program hides (`hidden`, null cursor
/// surface) or shows the pointer while it is over its window.
pub fn client_cursor(task: u32, slot: u32, hidden: bool) {
    with_desktop_waiting(|desktop| {
        desktop.set_client_cursor(App::Program(task, slot), hidden);
        desktop.present();
    });
}

/// 26.11: `wl_pointer.set_cursor` with a surface that has a buffer - the
/// program's own cursor image over its window (Wine: `SetCursor` with a
/// game's color cursor). `false` - the desktop was busy, try again.
pub fn client_cursor_image(task: u32, slot: u32, image: pointer::CustomCursor) -> bool {
    with_desktop(|desktop| {
        desktop.set_client_image(App::Program(task, slot), Some(image), false);
        desktop.present();
    })
    .is_some()
}

/// 28.11: `wp_cursor_shape_v1.set_shape` - one of our cursors over the
/// program window by name (`None` - the default: the desktop's own arrow).
pub fn client_cursor_shape(task: u32, slot: u32, shape: Option<pointer::Shape>) {
    with_desktop_waiting(|desktop| {
        let image = shape.and_then(|shape| desktop.pointer_shape_image(shape));
        desktop.set_client_image(App::Program(task, slot), image, false);
        desktop.present();
    });
}

/// 28.11: `wp_pointer_warp_v1` - the program puts the pointer at the content
/// point `(x, y)` of its focused window. `false` - refused.
pub fn warp_pointer(task: u32, slot: u32, x: i32, y: i32) -> bool {
    with_desktop_waiting(|desktop| {
        let done = desktop.warp_pointer(App::Program(task, slot), x, y);
        desktop.present();
        done
    })
    .unwrap_or(false)
}

/// G3: raise and focus a program window (`xdg_activation_v1.activate`).
pub fn activate_window(task: u32, slot: u32) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        desktop.index_of(app).ok_or(WindowError::NoWindow)?;
        if desktop.find(app).is_some_and(|window| window.minimized) {
            desktop.restore(app);
        }
        if let Some(index) = desktop.index_of(app) {
            desktop.raise(index);
        }
        kprintln!("  desktop     : '{}' activated", name_of(desktop, app));
        log_focus(desktop);
        desktop.refresh_panel(&status_now());
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Окну программы — коды клавиш вместо символов (фаза 71i).
pub fn raw_keys_window(task: u32, slot: u32) -> Result<(), WindowError> {
    with_desktop(|desktop| {
        let window = desktop.find(App::Program(task, slot)).ok_or(WindowError::NoWindow)?;
        window.raw_keys = true;
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Окно программы с прозрачными точками (альфа в старшем байте поверхности,
/// цвет умножен на неё): стол смешивает его с тем, что под ним; `shaped` —
/// тень и форму рисует программа, своей тени стол не кладёт. Так рисуют окна
/// сервера Wayland с буфером ARGB (Rider, подсказки JBR).
pub fn alpha_window(task: u32, slot: u32, translucent: bool, shaped: bool) -> Result<(), WindowError> {
    with_desktop(|desktop| {
        if !desktop.set_alpha(App::Program(task, slot), translucent, shaped) {
            return Err(WindowError::NoWindow);
        }
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Нарисовать в поверхности окна программы и показать `area` (фаза 71i):
/// так рисует сервер Wayland в ядре — у его окон нет кадров в чужом
/// адресном пространстве, поверхность принадлежит самому окну.
pub fn paint_window(task: u32, slot: u32, area: Rect, paint: impl FnOnce(&mut Surface)) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        let Some(window) = desktop.find(app) else {
            return Err(WindowError::NoWindow);
        };
        let Some(pixels) = window.program_pixels() else {
            return Err(WindowError::NoWindow);
        };
        paint(pixels);
        // G3: shown directly - no copy into the window surface.
        desktop.commit_program(app, Some(area));
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Подменить пиксели окна программы поверхностью того же размера и показать
/// `area` (D4, 20.11.2026): сервер Wayland кладёт сюда память dma-buf
/// клиента — кадр игры во весь экран больше не копируется в окно отдельно.
/// Ответ — прежняя поверхность; `Err` — вернуть переданную (стол занят, окна
/// нет, размер другой).
///
/// `phys` (G3): the physical address of `pixels` when they are a physically
/// contiguous client buffer - a display that scans out of system memory
/// shows them with no copy at all; `None` - ordinary memory.
pub fn swap_window_pixels(task: u32, slot: u32, pixels: Surface, area: Rect, phys: Option<u64>) -> Result<Surface, Surface> {
    let app = App::Program(task, slot);
    let mut pixels = Some(pixels);
    let swapped = with_desktop(|desktop| {
        let window = desktop.find(app)?;
        let current = window.program_pixels()?;
        let next = pixels.take()?;
        if (current.width(), current.height()) != (next.width(), next.height()) {
            pixels = Some(next);
            return None;
        }
        let at = next.row(0).as_ptr() as usize;
        let old = core::mem::replace(current, next);
        window.direct_phys = phys.map(|phys| (at, phys));
        // G3: a fullscreen window shown directly goes to the screen from
        // these pixels - no copy into the window surface, no compose.
        desktop.commit_program(app, Some(area));
        desktop.present();
        Some(old)
    })
    .flatten();
    match (swapped, pixels) {
        (Some(old), _) => Ok(old),
        (None, Some(back)) => Err(back),
        // Не бывает: поверхность ушла в окно только вместе с ответом.
        (None, None) => Err(Surface::EMPTY),
    }
}

/// Сменить окну программы размер (фаза N7d): `pixels` — новая поверхность той же
/// программы. Прежнюю [`crate::user`] снимает уже после этого вызова: до его
/// конца композитор вправе читать старые пиксели.
pub fn resize_window(task: u32, slot: u32, pixels: Surface) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        let focused = desktop.focused_app() == Some(app);
        let Some(window) = desktop.find(app) else {
            return Err(WindowError::NoWindow);
        };
        let size = (pixels.width(), pixels.height());
        // Где окно стояло до этого размера — туда «вернуть» из полного
        // экрана (D4, 20.11.2026).
        let before = window.rect;
        if !window.replace_pixels(pixels, focused) {
            return Err(WindowError::NoMemory);
        }
        // Программа сама стала размером с монитор (игра под Wine «на весь
        // экран»: 18.11, Trackmania на ПК Романа стала 2560x1440 там, где
        // стояла, — полосой через два монитора). Такое окно разворачивается
        // на свой монитор, а не висит между ними; «восстановить» вернёт его.
        //
        // 20.11: только размер, выбранный самой программой, — ответ на
        // просьбу стола («вернуть размер») так не толкуется, иначе выходил
        // круг. Окно без рамки стола (Wayland, игры Wine) становится окном во
        // весь экран — монитор целиком, без панели поверх; окно с рамкой
        // стола — развёрнутым, как раньше.
        let monitor_sized = desktop.output_rects().iter().any(|r| (r.w, r.h) == size);
        let (chosen, frameless, full, maximized) = desktop
            .find(app)
            .map_or((false, false, false, false), |w| (w.self_sized(), w.frameless, w.fullscreen, w.is_maximized()));
        if monitor_sized && chosen && !full {
            if frameless {
                if desktop.set_fullscreen(app, true) {
                    if let Some(window) = desktop.find(app) {
                        window.set_full_from(before);
                    }
                    kprintln!("  desktop     : '{}' is monitor-sized, fullscreen on its monitor", name_of(desktop, app));
                }
            } else if !maximized && desktop.toggle_maximize(app) {
                kprintln!("  desktop     : '{}' is monitor-sized, maximized on its monitor", name_of(desktop, app));
            }
        }
        log_window(desktop, app, focused);
        // Окно могло сжаться: открывшееся под ним место рисуется заново.
        desktop.repaint_all();
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Program windows that asked for fullscreen (`WIN_STYLE_FULLSCREEN`).
static FULL_ASKED: crate::sync::SpinLock<alloc::vec::Vec<(u32, u32)>> = crate::sync::SpinLock::new(alloc::vec::Vec::new());

/// Запомнить, что умеет окно программы (фаза 62b, `user_abi::SYS_WINSTYLE`).
pub fn style_window(task: u32, slot: u32, flags: u32, span: (i32, i32)) -> Result<(), WindowError> {
    with_desktop(|desktop| {
        apply_style(desktop, task, slot, flags, span)?;
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Style flags a program gave to `SYS_WINOPEN` itself (27.11): applied by
/// [`open_window_framed`] before the window is first shown - «Выполнить»
/// opened in the middle and then jumped to the Start button.
static OPEN_STYLE: SpinLock<Option<(u32, u32)>> = SpinLock::new(None);

/// The next window of `task` opens with style `flags` (`None` - forget).
pub fn set_open_style(task: u32, flags: Option<u32>) {
    *OPEN_STYLE.lock() = flags.map(|flags| (task, flags));
}

/// [`style_window`] inside the desktop lock (no present).
fn apply_style(desktop: &mut Compositor, task: u32, slot: u32, flags: u32, span: (i32, i32)) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    {
        let focused = desktop.focused_app() == Some(app);
        let Some(window) = desktop.find(app) else {
            return Err(WindowError::NoWindow);
        };
        // 23.12: the program draws the title band (tabs in the band).
        if window.set_own_title(flags & user_abi::WIN_STYLE_OWN_TITLE != 0, span, focused) {
            kprintln!("  desktop     : '{}' draws its own title band", name_of(desktop, app));
        }
        let Some(window) = desktop.find(app) else {
            return Err(WindowError::NoWindow);
        };
        // Диалог (20.11) — один крестик в заголовке; края тянутся, только если
        // он попросил это вместе с ним (окно выбора файла, как в Windows).
        let dialog = flags & user_abi::WIN_STYLE_DIALOG != 0;
        let resizable = flags & user_abi::WIN_STYLE_RESIZABLE != 0;
        if window.dialog != dialog {
            window.dialog = dialog;
            window.draw_decorations(focused);
        }
        window.set_resizable(resizable, focused);
        if resizable {
            kprintln!("  desktop     : '{}' is resizable", name_of(desktop, app));
        }
        if dialog {
            kprintln!("  desktop     : '{}' is a dialog", name_of(desktop, app));
        }
        // 03.12 (RDP client): keys as codes; the desktop's shortcuts to the
        // window while it is fullscreen. Raw keys stay once asked (Wayland
        // windows get them from the kernel, not from this call).
        if let Some(window) = desktop.find(app) {
            if flags & user_abi::WIN_STYLE_RAW_KEYS != 0 {
                window.raw_keys = true;
            }
            window.grab_keys = flags & user_abi::WIN_STYLE_GRAB_KEYS != 0;
        }
        let transient = flags & user_abi::WIN_STYLE_TRANSIENT != 0;
        let became = desktop.find(app).is_some_and(|window| !core::mem::replace(&mut window.transient, transient) && transient);
        if became {
            kprintln!("  desktop     : '{}' is transient", name_of(desktop, app));
        }
        // У кнопки «Пуск» (20.11, «Выполнить»): в угол рабочей области,
        // ближайший к кнопке, — у нижней панели это левый нижний. 29.11: of
        // the monitor the launch came from (`origin`: the click, the focused
        // window, the pointer for Win+R/Win+X), not always the primary.
        if flags & user_abi::WIN_STYLE_AT_START != 0 && !theme::is_mobile() {
            let (work, home) = desktop.start_corner_at(origin::of_task(task, None));
            let margin = (12u32 * desktop.scale()) as i32;
            let placed = desktop.find(app).map(|window| {
                let (w, h) = (window.rect.w as i32, window.rect.h as i32);
                let (cx, cy) = if home.is_empty() { (work.x, work.bottom()) } else { (home.x + home.w as i32 / 2, home.y + home.h as i32 / 2) };
                let left = cx - work.x <= work.right() - cx;
                let top = cy - work.y < work.bottom() - cy;
                let x = if left { work.x + margin } else { work.right() - margin - w };
                let y = if top { work.y + margin } else { work.bottom() - margin - h };
                window.rect.x = x.max(work.x);
                window.rect.y = y.max(work.y);
                (window.rect.x, window.rect.y)
            });
            if let Some((x, y)) = placed {
                kprintln!("  desktop     : '{}' placed at the Start button {x},{y}", name_of(desktop, app));
                log_window(desktop, app, focused);
            }
            desktop.repaint_all();
        }
        // Fullscreen asked by the program itself (24.11, F11 in «Фотографии»);
        // only a change of the request acts — the other style calls of a
        // window made fullscreen otherwise (monitor-sized) leave it so.
        let full = flags & user_abi::WIN_STYLE_FULLSCREEN != 0;
        let asked = FULL_ASKED.lock().contains(&(task, slot));
        if full != asked {
            if full {
                FULL_ASKED.lock().push((task, slot));
            } else {
                FULL_ASKED.lock().retain(|known| *known != (task, slot));
            }
            if desktop.set_fullscreen(app, full) {
                kprintln!("  desktop     : '{}' {} fullscreen at its request", name_of(desktop, app), if full { "is" } else { "left" });
                desktop.repaint_all();
            }
        }
        // 13.12: «свернуть» asked by the program (the bar of a full-screen
        // remote session has its own button).
        if flags & user_abi::WIN_STYLE_MINIMIZE != 0 && desktop.minimize(app) {
            kprintln!("  desktop     : minimized '{}' at its request", name_of(desktop, app));
            log_focus(desktop);
            desktop.refresh_panel(&status_now());
        }
        Ok(())
    }
}

/// «Определить» asked (24.11): how long to show the plates, ms; zero — not
/// asked. Taken by the next desktop tick — the caller may be inside the
/// desktop already («Параметры») or in a system call (OBS).
static IDENTIFY_MS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Show the number of every monitor on it for `ms` (0 — 3 s), like
/// «Определить» in Windows: «Параметры → Дисплей», OBS through
/// `/dev/fossai-capture` and `user_abi::CAP_IDENTIFY`.
/// `ui oobe [all] [packages]` (29.11): open the first-run setup now (test
/// harness, or to go through it again). `all` also shows the region step,
/// `packages` installs the installer's `packages=` after «Начать».
/// `ui oobe install` (30.11) only starts installing those packages.
pub fn oobe_command(words: &str) -> Result<(), String> {
    let words: alloc::vec::Vec<&str> = words.split_whitespace().collect();
    if words.contains(&"install") {
        return oobe::start_packages().map(|count| kprintln!("  oobe        : {count} package(s) queued"));
    }
    // `ui oobe reset` (06.12, the harness): the first-run choices are
    // forgotten, the setup is pending again (an ordinary session cannot `rm`
    // in /etc).
    // `ui oobe nopackages`: the installer's programs are marked installed, so
    // that the boot after the setup does not start `/bin/pkg` in the
    // background (the bench keeps the disk as the chain after `install`
    // expects it).
    if words.contains(&"nopackages") {
        let text = crate::config::text("install.cfg", 8192);
        crate::config::write("install.cfg", &crate::config::replace_key(&text, "installed", "1")).map_err(|err| alloc::format!("{err:?}"))?;
        kprintln!("  oobe        : the installer's programs marked installed (bench)");
        return Ok(());
    }
    if words.contains(&"reset") {
        crate::user::signin::reset_first_run();
        kprintln!("  oobe        : reset (setup pending again)");
        return Ok(());
    }
    // The harness after a real installation (no `\FREEOS\CONSOLE`): mark the
    // setup done and uncover the desktop, packages untouched.
    if words.contains(&"skip") {
        crate::user::signin::mark_oobe_done()?;
        let closed = with_desktop_waiting(|desktop| desktop.close_setup()).unwrap_or(false);
        kprintln!("  oobe        : skipped ({})", if closed { "setup closed" } else { "was not shown" });
        return Ok(());
    }
    let (all, packages) = (words.contains(&"all"), words.contains(&"packages"));
    with_desktop_waiting(|desktop| desktop.setup_screen(all, packages)).ok_or_else(|| String::from("no desktop"))
}

pub fn identify_monitors(ms: u64) {
    let ms = if ms == 0 { 3_000 } else { ms.clamp(500, 15_000) };
    IDENTIFY_MS.store(ms, Ordering::Relaxed);
    kprintln!("  desktop     : identify asked for {ms} ms");
}

/// Size limits of a program window (24.11, WM SDK: `user_abi::SYS_WINLIMITS`
/// and `xdg_toplevel.set_min_size/set_max_size`). A window outside the new
/// limits is resized into them at once (the program is asked to redraw).
pub fn limit_window(task: u32, slot: u32, limits: window::SizeLimits) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        let focused = desktop.focused_app() == Some(app);
        let name = name_of(desktop, app);
        let work = desktop.rect_of(app).map(|r| desktop.work_at(Some((r.x + r.w as i32 / 2, r.y + r.h as i32 / 2))));
        let Some(window) = desktop.find(app) else {
            return Err(WindowError::NoWindow);
        };
        window.room = work.map_or((0, 0), |work| (work.w, work.h));
        if !window.set_limits(limits) {
            return Ok(());
        }
        window.draw_decorations(focused);
        let l = window.limits();
        kprintln!(
            "  desktop     : '{name}' size limits min {}x{} max {}x{}{}{}",
            l.min.0,
            l.min.1,
            l.max.0,
            l.max.1,
            if l.logical { " points" } else { " px" },
            if l.fixed() { ", fixed size" } else { "" }
        );
        let before = window.rect;
        if !window.fullscreen && window.resizable() {
            let (w, h) = window.clamp_size(before.w, before.h);
            if (w, h) != (before.w, before.h) && window.resize(w, h) {
                // Grown into its limits - not over the edge (23.12).
                if let Some(work) = work {
                    window.rect.x = window.rect.x.min(work.right() - window.rect.w as i32).max(work.x);
                    window.rect.y = window.rect.y.min(work.bottom() - window.rect.h as i32).max(work.y);
                }
                window.draw_decorations(focused);
            }
        }
        if desktop.rect_of(app).is_some_and(|rect| rect != before) {
            kprintln!("  desktop     : '{name}' resized into its limits");
            log_window(desktop, app, focused);
            desktop.repaint_all();
        }
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Форма указателя над окном программы (09.11.2026, `user_abi::SYS_WINCURSOR`).
/// Указатель уже над окном — форма меняется сразу.
pub fn cursor_window(task: u32, slot: u32, shape: pointer::Shape) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        let Some(window) = desktop.find(app) else {
            return Err(WindowError::NoWindow);
        };
        window.set_program_cursor(shape);
        // 03.12: a shape of ours replaces the program's own image.
        desktop.set_client_image(app, None, false);
        if desktop.hovered() == Some(app) && desktop.dragging().is_none() && !desktop.resizing() && !desktop.menu_open() && !desktop.context_open() {
            desktop.set_pointer_shape(shape);
        }
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// A native program's own cursor image over its window (03.12, the RDP
/// client shows the remote computer's cursor), `None` — no pointer there.
pub fn cursor_image_window(task: u32, slot: u32, image: Option<pointer::CustomCursor>) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        if desktop.find(app).is_none() {
            return Err(WindowError::NoWindow);
        }
        let hidden = image.is_none();
        desktop.set_client_image(app, image, hidden);
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Сменить имя окна программы (фаза 62c, `user_abi::SYS_WINTITLE`).
pub fn title_window(task: u32, slot: u32, title: &str) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        let focused = desktop.focused_app() == Some(app);
        let Some(window) = desktop.find(app) else {
            return Err(WindowError::NoWindow);
        };
        if window.set_title(title, focused) {
            kprintln!("  desktop     : #{task} window is now called '{}'", title.replace('\x1f', " | "));
            // И место под новым именем: стенд наводит мышь по имени, а первое
            // имя у окна бывает разным (Chromium с zygote открывает окно уже
            // с адресом страницы, а не «Untitled»).
            log_window(desktop, app, focused);
            // Кнопка на панели задач носит то же имя.
            desktop.refresh_panel(&status_now());
            desktop.present();
        }
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Назначить окну программы владельца — её же окно `owner` (фаза 62d,
/// `user_abi::SYS_WINOWNER`); `None` снимает связь.
pub fn owner_window(task: u32, slot: u32, owner: Option<(u32, u32)>, modal: bool, center: bool) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    let owner = owner.map(|(task, slot)| App::Program(task, slot));
    with_desktop(|desktop| {
        if desktop.find(app).is_none() {
            return Err(WindowError::NoWindow);
        }
        if !desktop.set_owner(app, owner, modal) {
            return Err(WindowError::NoWindow);
        }
        // Посередине владельца (20.11, окно выбора файла), в пределах
        // рабочей области; владелец уже поднят вместе с ним (`set_owner`).
        if let Some(owner) = owner.filter(|_| center) {
            if desktop.center_over(app, owner) {
                log_window(desktop, app, desktop.focused_app() == Some(app));
            }
        }
        if let Some(owner) = owner {
            let kind = if modal { "modal over" } else { "owned by" };
            kprintln!(
                "  desktop     : '{}' is {kind} '{}'",
                name_of(desktop, app),
                name_of(desktop, owner)
            );
        }
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Забрать у окна самое старое событие.
///
/// `None` — событий нет **или** стол сейчас занят. Разница здесь неважна и
/// потому не возвращается: событие в очереди никуда не денется, а программа
/// спросит снова — она и так спрашивает в цикле.
pub fn next_window_event(task: u32, slot: u32) -> Option<WinEvent> {
    with_desktop(|desktop| desktop.find(App::Program(task, slot))?.pop_event()).flatten()
}

/// Убрать окно задачи со стола.
///
/// Пиксели после этого никто не читает — и только поэтому кадры под ними можно
/// возвращать в пул. Порядок обязателен: сначала окно уходит со стола, потом
/// освобождается память, а не наоборот.
pub fn close_window(task: u32, slot: u32) -> Result<(), WindowError> {
    let app = App::Program(task, slot);
    with_desktop(|desktop| {
        if !desktop.close(app) {
            return Err(WindowError::NoWindow);
        }
        kprintln!(
            "  desktop     : closed the window of {}",
            crate::sched::TaskId::new(task)
        );
        log_focus(desktop);
        desktop.refresh_panel(&status_now());
        desktop.present();
        Ok(())
    })
    .unwrap_or_else(|| Err(unavailable()))
}

/// Как окно называется в журнале.
///
/// У окон ядра это [`App::title`] — латиница, потому что журнал читает
/// разработчик, и по нему же наводит мышь автоматический стенд. У окна программы
/// имени в перечислении нет вовсе: оно своё и приехало из самой программы, а
/// печатать вместо него родовое «Program» значило бы, что два разных окна в
/// журнале неразличимы — и что стенд, целящийся по имени, не найдёт ни одного.
fn name_of(desktop: &Compositor, app: App) -> String {
    match app {
        App::Program(..) => desktop.caption_of(app).unwrap_or_else(|| String::from(app.title())),
        _ => String::from(app.title()),
    }
}

/// Записать в журнал, где стоит окно.
///
/// Координаты нужны не человеку: по ним автоматический прогон наводит мышь.
/// Без них сценарий с мышью пришлось бы писать в числах, подобранных под один
/// размер экрана, — то есть отдельно под каждую архитектуру, потому что режимы
/// у них разные (на 14.09.2026 загрузчик ставит 1280×720 на OVMF и 1024×768 на
/// ramfb), а с фазы С6a режим ещё и меняется на ходу.
/// Which monitor a new window opened on (25.11, `origin`; the
/// `launch-monitor` scenario waits for it).
fn log_output(desktop: &Compositor, app: App) {
    if desktop.output_rects().len() < 2 {
        return;
    }
    if let Some(rect) = desktop.rect_of(app) {
        let output = desktop.output_near(rect.x + rect.w as i32 / 2, rect.y + rect.h as i32 / 2);
        kprintln!("  desktop     : '{}' opens on output {output}", name_of(desktop, app));
    }
}

fn log_window(desktop: &Compositor, app: App, focused: bool) {
    let Some(rect) = desktop.rect_of(app) else {
        return;
    };
    // У окна программы имя своё, и в журнал едет именно оно: [`App::title`]
    // знает только родовое слово «Program», а стенд наводит мышь по имени.
    let own = match app {
        App::Program(..) => desktop.caption_of(app),
        _ => None,
    };
    kprintln!(
        "  window      : '{}' at {},{} {}x{}{}",
        own.as_deref().unwrap_or(app.title()),
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        if focused { " (focused)" } else { "" }
    );
    // A framed program window (23.11): the size of its content - the program
    // pixels - and the side frame around it (classic look: 4 px outside).
    if let Some(window) = desktop.peek(app).filter(|window| window.is_program() && !window.frameless && !window.popup) {
        let (w, h) = window.program_size();
        kprintln!(
            "  window      : '{}' content {w}x{h} frame {} bar {}",
            own.as_deref().unwrap_or(app.title()),
            window.frame(),
            window.bar()
        );
    }
}

/// Сообщение ядра, ждущее стола: (заголовок, текст, сколько держать, мс). Новое заменяет непоказанное.
static SYSTEM_NOTICE: crate::sync::SpinLock<Option<(String, String, u64)>> = crate::sync::SpinLock::new(None);

/// Показать человеку сообщение ядра карточкой на столе (и в списке уведомлений) на `ms` миллисекунд.
pub fn system_notice(title: &str, text: &str, ms: u64) {
    *SYSTEM_NOTICE.lock() = Some((String::from(title), String::from(text), ms));
}
