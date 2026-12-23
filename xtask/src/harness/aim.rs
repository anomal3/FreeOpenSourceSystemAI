//! Наведение мыши: куда стенд везёт указатель.
//!
//! # Почему цели не заданы числами
//!
//! Потому что экран разный: у каждой архитектуры свой режим от загрузчика (на
//! 14.09.2026 — 1280×720 у OVMF и 1024×768 у `ramfb` на `virt`), а с фазы С6a
//! он ещё и меняется на ходу. От размера экрана зависит всё: масштаб шрифта,
//! высота панели, размеры и положение окон. Сценарий, написанный в точках,
//! работал бы ровно на одной архитектуре, а на второй молча щёлкал бы по фону.
//!
//! Поэтому цель описывается смыслом («заголовок окна `System`»), а координаты
//! берутся из **журнала самого гостя**: ядро печатает размер экрана и
//! прямоугольник каждого окна именно для этого. Так проверка остаётся честной —
//! стенд целится туда, где система сама сказала, что у неё что-то есть.
//!
//! # Почему стенд считает положение указателя сам
//!
//! Мышь относительная: абсолютных координат у неё нет, и «поставить курсор в
//! точку» невозможно — можно только сдвинуть его на приращение. Значит, стенд
//! обязан знать, где курсор сейчас. Начальное положение — середина экрана (так
//! его ставит ядро), дальше оно складывается из отправленных приращений.

use anyhow::{Context, Result, bail};

/// Прямоугольник в координатах экрана гостя.
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Куда навести указатель.
#[derive(Clone, Copy, Debug)]
pub enum Aim {
    /// Левый верхний угол экрана. Заодно проверяет ограничение по краю:
    /// доехать туда можно только упёршись в него.
    Corner,
    /// Кнопка меню — левый нижний угол, где панель начинается всегда.
    MenuButton,
    /// Полоса заголовка окна, мимо кнопки закрытия.
    Title(&'static str),
    /// Кнопка закрытия окна.
    Close(&'static str),
    /// Кнопка «свернуть» — третья справа в полосе заголовка.
    Minimize(&'static str),
    /// Кнопка «развернуть» — вторая справа.
    Maximize(&'static str),
    /// Кнопки окна без рамки стола (Chromium рисует их сам): своя геометрия
    /// — квадраты 30 с зазором 6 и полем 10, середина на высоте 22. Номер
    /// справа налево, как у [`Aim::Close`] / [`Aim::Maximize`].
    Frameless(&'static str, i32),
    /// Уголок изменения размера — правый нижний угол окна.
    Grip(&'static str),
    /// Точка внутри окна: смещение в точках **поверхности** программы от
    /// левого верхнего угла содержимого (под полосой заголовка). Для программ,
    /// которые рисуют свой интерфейс сами (OBSOS: вкладки, адресная строка), —
    /// их геометрия известна только им, и сценарий берёт числа из их кода.
    Content(&'static str, i32, i32),
    /// Значок рабочего стола по его номеру сверху, считая с нуля.
    Icon(usize),
    /// Значок стола с конца (0 — последний) по числу из последней строки
    /// стола `icons N, M from …` (24.11): файлы каталога стола идут после
    /// системных значков, значков пакетов и ярлыков Wine, и их номер сверху
    /// зависел от того, что поставлено (ярлык FossDemo из `winapps-real`).
    IconFromEnd(usize),
    /// Пустое место стола — правее значков и выше панели.
    Empty,
    /// Середина места, которое «Пуск» напечатал строкой `start spot <имя> at
    /// X,Y WxH` (20.11): плитка, папка, кнопка пользователя, строка меню.
    Spot(&'static str),
    /// Под местом «Пуска» `.0` — на его середине по горизонтали, у нижнего
    /// края места `.1` (например, плитка и поле закреплённых). Отсюда указатель
    /// доезжает до плитки по вертикали и не задевает по пути соседние
    /// плитки-папки: наведение на любую из них раскрывает её поверх нужной
    /// (21.11, «Средства администрирования» закрывали «Системные утилиты»).
    SpotBelow(&'static str, &'static str),
    /// В месте `.1` у его левого края, на высоте места `.0`: отсюда указатель
    /// подъезжает к плитке по горизонтали, вдоль её ряда (например, из списка
    /// всех программ к плитке первого ряда — мимо плиток-папок второго).
    SpotLevel(&'static str, &'static str),
    /// Пустое место ниже [`Aim::Empty`]: туда не попадает меню, открытое в нём.
    EmptyBelow,
    /// Трей: часы у правого края панели задач. Область попадания часов
    /// тянется до края плашки, и тридцать точек от правого края экрана — это
    /// ещё часы при любой их ширине.
    Tray,
    /// Колокол трея: уведомления и быстрые настройки.
    TrayBell,
    /// Кнопка окна номер `n` на панели задач (без подписей, 72b): «Пуск» 44,
    /// черта, затем кнопки 44 с шагом 48.
    TaskButton(i32),
    /// Строка списка в окне «Files» с таким номером сверху.
    ///
    /// Геометрия окна программы: заголовок 44, панель инструментов 48, шапка
    /// столбцов около 27, строка 32 с зазором 2. Прицел — середина строки, и
    /// запас в шестнадцать точек покрывает разницу в высоте шапки между
    /// начертаниями. По ширине — 340 точек от левого края: и с боковой
    /// колонкой (240), и без неё это список.
    FilesRow(i32),
    /// Пустое место списка того же окна — середина по высоте.
    FilesBody,
    /// Строка таблицы процессов в окне «Task Manager» с таким номером сверху
    /// в первой группе (фаза 69c).
    TaskRow(i32),
    /// Точка содержимого окна программы с таким заголовком: `(x, y)` от левого
    /// верхнего угла под полосой заголовка — в тех же координатах, в каких
    /// программа получает щелчок (фаза N6a: форма WinForms).
    Program(&'static str, i32, i32),
    /// A point the program printed itself (29.11): the last line with
    /// `<key>[ ...] at X,Y` gives the point in its window's content (the column
    /// border of «Файлы», the buttons of the progress window).
    ProgramSpot(&'static str, &'static str),
    /// Точка содержимого окна программы, отсчитанная от его правого нижнего
    /// угла: `(dx, dy)` левее и выше. Так стенд попадает в кнопки окна
    /// сообщения (фаза N7c): размер окна зависит от ширины текста, а место
    /// кнопок от угла — нет.
    ProgramCorner(&'static str, i32, i32),
    /// Point of a program window counted from its top right corner (27.11):
    /// `dx` left of the right edge, `y` below the top of the logged window -
    /// Chromium's "Restore pages?" bubble hangs under the app menu.
    ProgramTopRight(&'static str, i32, i32),
    /// Пустое место правее любого окна из раскладки по умолчанию.
    ///
    /// Нужно там, где окна открыты: [`Aim::Empty`] стоит в середине экрана, а
    /// середину занимает первое же окно, и правый щелчок достаётся ему, а не
    /// столу.
    EmptyRight,
    /// Пункт меню стола: номер сверху и сколько разделительных черт лежит
    /// **над** ним.
    ///
    /// Число черт задаётся здесь, а не считается: группы пунктов живут в
    /// `Action::group` на стороне гостя, и стенд о них не знает. Ошибка в этом
    /// числе видна сразу — щелчок попадает в соседний пункт, и прогон валится
    /// на строке, которой не дождался.
    ContextItem(usize, i32),
    /// Пункт открытого подменю (›) меню стола — так же: номер и черты над
    /// ним. Место подменю — из строки `desktop     : submenu at`.
    SubItem(usize, i32),
    /// Пункт меню стола по началу подписи (25.11): номер и черты над ним —
    /// из строки `desktop     : context rows:` (` | ` между пунктами, ` || `
    /// там, где черта). Новый пункт меню не сдвигает такой прицел.
    ContextLabel(&'static str),
    /// То же для открытого подменю (`desktop     : submenu rows:`).
    SubLabel(&'static str),
    /// Середина окна.
    Middle(&'static str),
    /// Середина плитки значка стола с этой подписью (22.12, сетку можно
    /// выключить — место по номеру не считается): из последней строки
    /// `icon '<подпись>' at X,Y WxH` (стол после переноса и `ui deskicons
    /// where`). Значки обычного размера.
    DeskIcon(&'static str),
    /// Вкладка терминала в полосе-заголовке окна с таким именем (20.11):
    /// номер слева с нуля и сколько вкладок в полосе - ширина вкладки
    /// зависит от их числа (как `Window::strip_layout`).
    Tab(&'static str, i32, i32),
    /// Крестик той же вкладки (21.12): 16×16 у правого края вкладки с
    /// отступом 6 (`Window::strip_layout`).
    TabClose(&'static str, i32, i32),
    /// Кнопка окна на панели задач - место из строки `desktop     : button of
    /// '<имя>' at` (её печатает стол, когда уносят вкладку в новое окно).
    Button(&'static str),
    /// Карточка номер `n` открытых миниатюр над панелью - место полосы из
    /// строки `desktop     : thumbnails at` (карточка 216, поле 8, макет 04).
    Thumb(i32),
    /// Точка экрана как есть. Для раскладок, которые стенд не пересчитывает, —
    /// экранной клавиатуры телефона: её место зависит только от размера экрана,
    /// а сценарий `mobile` задаёт его сам.
    Point(i32, i32),
}

/// Строка `desktop     : 1280x800, ui scale 1, panel 80 px`.
///
/// Последняя, а не первая: с фазы С6a режим меняется на ходу, и стол печатает
/// строку заново. Первая описывала бы экран, которого уже нет.
fn desktop_line(log: &str) -> Result<&str> {
    log.lines()
        // `, ui scale` — с запятой: строки смены масштаба (`ui scale 1.5
        // (was 2)`, `scale 150 -> ui scale 1.5`, 20.11) размера экрана не несут.
        .filter(|line| line.contains("desktop     : ") && line.contains(", ui scale"))
        .last()
        .context("в журнале нет строки с размером экрана")
}

/// Размер экрана гостя из строки `desktop     : 1280x800, ...`.
pub fn screen(log: &str) -> Result<(i32, i32)> {
    let line = desktop_line(log)?;
    let rest = line
        .split("desktop     : ")
        .nth(1)
        .context("строка размера экрана разобрана неверно")?;
    let dims = rest.split(',').next().unwrap_or_default();
    let (width, height) = dims
        .trim()
        .split_once('x')
        .context("размер экрана не вида ШИРИНАxВЫСОТА")?;
    Ok((width.trim().parse()?, height.trim().parse()?))
}

/// Число, стоящее в строке стола за подписью.
fn field(log: &str, label: &str) -> Result<i32> {
    let line = desktop_line(log)?;
    let rest = line
        .split(label)
        .nth(1)
        .with_context(|| format!("в строке стола нет '{label}'"))?;
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits
        .parse()
        .with_context(|| format!("за '{label}' не оказалось числа"))
}

/// Сколько значков на столе: число из последней строки `icons N, M from …`
/// (`desktop     : icons …` и `desktop folder changed, icons …`).
fn icon_total(log: &str) -> Result<usize> {
    log.lines()
        .filter(|line| line.contains("desktop     : ") && line.contains(" from "))
        .filter_map(|line| line.split("icons ").nth(1))
        .filter_map(|rest| rest.split_once(", ").and_then(|(total, _)| total.trim().parse().ok()))
        .last()
        .context("в журнале нет строки стола `icons N, M from …`")
}

/// Высота полосы заголовка окна. `theme::TITLE_H`.
const TITLE_H: i32 = 32;
/// Ширина кнопки заголовка. `theme::TITLE_BTN`.
const TITLE_BTN: i32 = 46;
/// Зазор между кнопками заголовка. `theme::TITLE_GAP`.
const TITLE_GAP: i32 = 0;
/// Отступ ряда кнопок от правого края окна: с 72b кнопки вплотную к краю.
const TITLE_MARGIN: i32 = 0;

/// Высота панели задач. `theme::PANEL_H`.
const PANEL_H: i32 = 48;
/// Отступ панели задач от краёв экрана. `theme::PANEL_INSET`.
const PANEL_INSET: i32 = 0;

/// Сетка значков стола. Всё — из `theme.rs`.
const ICON_CELL_W: i32 = 110;
const ICON_CELL_H: i32 = 100;
const ICON_GAP: i32 = 12;
const ICON_MARGIN: i32 = 28;
const ICON_TILE: i32 = 46;

/// Строка меню стола и поле вокруг списка.
/// `theme::MENU_ITEM_H` (25.11: compact menus).
const CONTEXT_ROW_H: i32 = 28;
const CONTEXT_ROW_GAP: i32 = 0;
const CONTEXT_PAD: i32 = 4;
/// Поле разделительной черты сверху и снизу.
const CONTEXT_SEP_PAD: i32 = 3;

/// Классика (22.11, набор «Простой»): по последней строке `look` в журнале
/// (`desktop     : look simple [outline,classic] depth 32`, «Параметры» и
/// загрузка из `desktop.cfg` пишут так же).
fn classic(log: &str) -> bool {
    log.lines().filter(|line| line.contains(": look ")).last().is_some_and(|line| line.contains("classic"))
}

/// Высота панели задач: у классики — 28 (`panel::CLASSIC_H`, 22.11).
fn panel_h(log: &str) -> i32 {
    if classic(log) { 28 } else { PANEL_H }
}

/// Высота полосы заголовка: у классики — 23 (`window::CLASSIC_TITLE`: рамка
/// 4 + заголовок 18 + 1, 23.11).
fn title_h(log: &str) -> i32 {
    if classic(log) { 23 } else { TITLE_H }
}

/// 23.12: the window draws its own title band (`WIN_STYLE_OWN_TITLE`): the
/// last `'<title>' content WxH frame F bar B` line says `bar 0` while the
/// window is not frameless - the program pixels start at the window corner.
fn own_band(log: &str, title: &str) -> bool {
    let key = format!("window      : '{title}' content ");
    log.lines().rev().find(|line| line.contains(&key)).is_some_and(|line| line.trim_end().ends_with("bar 0"))
}

/// Середина кнопки заголовка, считая справа налево.
fn title_button(log: &str, title: &str, from_right: i32) -> Result<(i32, i32)> {
    let rect = window(log, title)?;
    let scale = ui_scale(log)?;
    if classic(log) {
        // Классика: кнопки 16 группой, закрыть — в 6 от края (рамка 4 и 2
        // внутри заголовка; у развёрнутого — 2) и на 2 правее остальных
        // (`Window::title_button`).
        let right = rect.x + rect.w - 6 * scale;
        let x = if from_right == 0 { right - 8 * scale } else { right - 16 * scale - 2 * scale - 16 * scale * from_right + 8 * scale };
        return Ok((x, rect.y + 12 * scale));
    }
    let step = (TITLE_BTN + TITLE_GAP) * scale;
    let right = rect.x + rect.w - TITLE_MARGIN * scale;
    Ok((
        right - from_right * step - TITLE_BTN * scale / 2,
        rect.y + TITLE_H * scale / 2,
    ))
}

/// Множитель геометрии стола.
///
/// Печатается той же строкой, что и раньше печатался масштаб глифа: шрифт
/// масштабировать перестали — под каждый размерный ряд он растеризован
/// отдельно, — а геометрию по-прежнему надо, и число в строке теперь означает
/// именно её.
///
/// С 20.11 масштаб дробный: в строке `ui scale 1.5` — множитель с точкой,
/// здесь он хранится в процентах, и `точки_макета * scale` округляет до
/// целой точки так же, как `mini_ui::Scale`.
fn ui_scale(log: &str) -> Result<Pct> {
    let line = desktop_line(log)?;
    let rest = line.split("ui scale").nth(1).context("в строке стола нет 'ui scale'")?;
    let word: String = rest.trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let value: f64 = word.parse().with_context(|| format!("за 'ui scale' не число: '{word}'"))?;
    Ok(Pct((value * 100.0).round() as i32))
}

/// Масштаб в процентах (см. [`ui_scale`]).
#[derive(Clone, Copy)]
struct Pct(i32);

impl std::ops::Mul<Pct> for i32 {
    type Output = i32;
    fn mul(self, scale: Pct) -> i32 {
        if self == 1 {
            return scale.0 / 100;
        }
        let v = self * scale.0;
        if v >= 0 { (v + 50) / 100 } else { -((-v + 50) / 100) }
    }
}

/// Высота панели задач в точках.
fn panel_height(log: &str) -> Result<i32> {
    field(log, "panel")
}

/// Прямоугольник окна из строк журнала.
///
/// Берётся **последнее** упоминание: окно могли открыть заново или перетащить, и
/// первое упоминание описывало бы то, чего на экране уже нет. Строка о
/// перетаскивании несёт только новое начало — размер у окна не меняется.
pub fn window(log: &str, title: &str) -> Result<Rect> {
    let placed = format!("'{title}' at ");
    let moved = format!("moved '{title}' to ");
    let mut rect: Option<Rect> = None;

    for line in log.lines() {
        // `button of 'X' at` — кнопка окна на панели, не само окно (20.11).
        if line.contains("button of '") {
            continue;
        }
        if let Some(rest) = line.split(&placed).nth(1) {
            if let Some(found) = parse_placement(rest) {
                rect = Some(found);
            }
            continue;
        }
        if let Some(rest) = line.split(&moved).nth(1) {
            if let (Some(origin), Some(current)) = (parse_origin(rest), rect) {
                rect = Some(Rect { x: origin.0, y: origin.1, ..current });
            }
        }
    }

    rect.with_context(|| format!("в журнале нет окна '{title}'"))
}

/// Где стоит меню рабочего стола — из **последней** строки о его открытии.
///
/// Последней, потому что меню открывают не раз за сценарий, и первое открытие
/// описывает место, которого на экране уже нет.
fn context_menu(log: &str) -> Result<Rect> {
    let marker = "context menu at ";
    log.lines()
        .filter_map(|line| line.split(marker).nth(1))
        .filter_map(parse_placement)
        .last()
        .context("в журнале нет открытого меню рабочего стола")
}

/// Где открыто подменю меню стола.
fn context_submenu(log: &str) -> Result<Rect> {
    let marker = "desktop     : submenu at ";
    log.lines()
        .filter_map(|line| line.split(marker).nth(1))
        .filter_map(parse_placement)
        .last()
        .context("в журнале нет открытого подменю")
}

/// Row of the last menu log line `marker` (`a | b || c`) whose label starts
/// with `label`: its number and the separator lines above it (25.11).
fn row_by_label(log: &str, marker: &str, label: &str) -> Result<(usize, i32)> {
    let line = log
        .lines()
        .filter_map(|line| line.split(marker).nth(1))
        .last()
        .with_context(|| format!("в журнале нет строки '{marker}'"))?;
    let mut row = 0usize;
    for (breaks, group) in (0i32..).zip(line.split(" || ")) {
        for item in group.split(" | ") {
            if item.trim_end().starts_with(label) {
                return Ok((row, breaks));
            }
            row += 1;
        }
    }
    bail!("в меню нет пункта '{label}': {line}")
}

/// `53,48 800x576 (focused)` → прямоугольник.
fn parse_placement(rest: &str) -> Option<Rect> {
    let mut parts = rest.split_whitespace();
    let (x, y) = parse_origin(parts.next()?)?;
    let (w, h) = parts.next()?.split_once('x')?;
    Some(Rect { x, y, w: w.parse().ok()?, h: h.parse().ok()? })
}

/// `53,48` → пара чисел.
fn parse_origin(text: &str) -> Option<(i32, i32)> {
    let text = text.split_whitespace().next()?;
    let (x, y) = text.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// 13.12: the top left point of the content (under the title bar) of the
/// window `title`, in screen points.
pub fn content_origin(log: &str, title: &str) -> Result<(i32, i32)> {
    let rect = window(log, title)?;
    let scale = ui_scale(log)?;
    let frame = if classic(log) { 4 * scale } else { 0 };
    Ok((rect.x + frame, rect.y + title_h(log) * scale))
}

/// Куда именно везти указатель.
///
/// Числа-отступы подобраны так, чтобы попадать при **любом** масштабе шрифта.
/// Полоса заголовка не ниже шестнадцати точек даже при масштабе 1, а кнопка
/// закрытия — квадрат той же высоты у правого края; поэтому шесть точек от
/// верхнего края и восемь от правого попадают в них всегда.
pub fn resolve(aim: Aim, log: &str) -> Result<(i32, i32)> {
    let (width, height) = screen(log)?;
    let point = match aim {
        Aim::Corner => (0, 0),
        // Прицел — середина кнопки «Пуск»: с 72b это квадрат 44×40 со знаком
        // FossAi у самого левого края панели (поле плашки 4).
        Aim::MenuButton => (
            PANEL_INSET + 4 + 22,
            height - PANEL_INSET - panel_h(log) / 2,
        ),
        // Пустое место полосы перед кнопками окна: с 72h у терминала слева в
        // заголовке — вкладки и «+», а за них окно не таскают.
        Aim::Title(title) => {
            let rect = window(log, title)?;
            let scale = ui_scale(log)?;
            (rect.x + rect.w - (3 * TITLE_BTN + 40) * scale, rect.y + title_h(log) * scale / 2)
        }
        // Кнопки заголовка стоят справа налево вплотную к краю: ширина 46,
        // во всю высоту полосы (72b). Числа те же, что в `theme.rs`, и
        // разойтись им нельзя — прицел, посчитанный по старой геометрии, молча
        // попадает в кнопку соседа, а это «свернул вместо закрыл».
        Aim::Close(title) => title_button(log, title, 0)?,
        Aim::Frameless(title, from_right) => {
            let rect = window(log, title)?;
            let scale = ui_scale(log)?;
            let right = rect.x + rect.w - 10 * scale;
            (right - from_right * 36 * scale - 15 * scale, rect.y + 22 * scale)
        }
        Aim::Maximize(title) => title_button(log, title, 1)?,
        Aim::Minimize(title) => title_button(log, title, 2)?,
        // Классика (23.11): уголка нет — тянут за угол рамки 4 точки.
        Aim::Grip(title) => {
            let rect = window(log, title)?;
            let inset = if classic(log) { 2 } else { 8 };
            (rect.x + rect.w - inset, rect.y + rect.h - inset)
        }
        // От угла содержимого: у классики оно внутри рамки 4 точки.
        Aim::Content(title, dx, dy) => {
            let rect = window(log, title)?;
            let scale = ui_scale(log)?;
            let frame = if classic(log) { 4 * scale } else { 0 };
            let bar = if own_band(log, title) { 0 } else { title_h(log) * scale };
            (rect.x + frame + dx, rect.y + bar + dy)
        }
        // Пустое место: середина экрана по ширине и треть по высоте — там нет
        // ни значков (они слева), ни панели (она внизу). Окна к этому моменту
        // сценарий обязан убрать сам.
        // Колокол — крайний справа в трее (02.11, макет 05).
        Aim::TrayBell => (width - PANEL_INSET - 12, height - PANEL_INSET - panel_h(log) / 2),
        // Часы трея: правее них с 02.11 колокол (значок 14 и шаг 14).
        Aim::Tray => (width - PANEL_INSET - 30 - 28, height - PANEL_INSET - panel_h(log) / 2),
        Aim::TaskButton(n) => (PANEL_INSET + 79 + n * 48, height - PANEL_INSET - panel_h(log) / 2),
        Aim::FilesRow(n) => {
            let rect = window(log, "Files")?;
            // Полоса вкладок (38, с 20.11), панель (48), команды (40), шапка
            // столбцов (27), строки по 34.
            // 23.12: the tabs stand in the title band - one band of the title height.
            let top = if own_band(log, "Files") { title_h(log) } else { title_h(log) + 38 };
            (rect.x + 340, rect.y + top + 48 + 40 + 27 + n * 34 + 16)
        }
        Aim::FilesBody => {
            let rect = window(log, "Files")?;
            (rect.x + 340, rect.y + rect.h / 2)
        }
        // С фазы 69c: слева разделы (210), сверху шапка (58), строка итогов
        // и имён колонок (46) и заголовок первой группы «Приложения» (36);
        // строки по 37 точек.
        Aim::TaskRow(n) => {
            let rect = window(log, "Task Manager")?;
            // Шапка 56 (макет 17), заголовок таблицы 46, секция 36, строка 34.
            (rect.x + 400, rect.y + title_h(log) + 56 + 46 + 36 + n * 34 + 17)
        }
        Aim::Program(title, x, y) => {
            let rect = window(log, title)?;
            let bar = if own_band(log, title) { 0 } else { title_h(log) };
            (rect.x + x, rect.y + bar + y)
        }
        Aim::ProgramSpot(title, key) => {
            let rect = window(log, title)?;
            // `<key>[ anything] at X,Y`: the line may name more after the key
            // (`taskmgr: column border 1 at 430,79`).
            let (x, y) = log
                .lines()
                .filter_map(|line| {
                    let after = line.split(key).nth(1)?;
                    let rest = after.split(" at ").nth(1)?;
                    let (x, rest) = rest.split_once(',')?;
                    let y: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
                    Some((x.trim().parse::<i32>().ok()?, y.parse::<i32>().ok()?))
                })
                .last()
                .with_context(|| format!("в журнале нет места '{key}'"))?;
            let bar = if own_band(log, title) { 0 } else { title_h(log) };
            (rect.x + x, rect.y + bar + y)
        }
        // Высота окна из журнала уже включает полосу заголовка, поэтому низ
        // прямоугольника — низ содержимого.
        Aim::ProgramCorner(title, dx, dy) => {
            let rect = window(log, title)?;
            (rect.x + rect.w - dx, rect.y + rect.h - dy)
        }
        Aim::ProgramTopRight(title, dx, y) => {
            let rect = window(log, title)?;
            (rect.x + rect.w - dx, rect.y + y)
        }
        Aim::Empty => (width / 2, height / 3),
        Aim::EmptyBelow => (width / 2, height * 3 / 4),
        Aim::EmptyRight => (width * 7 / 8, height / 4),
        // Меню стола стоит там, где сказал сам гость: у края экрана оно
        // сдвигается, чтобы не выехать, и прицел по точке щелчка попадал бы
        // мимо. Строка — высота глифа на масштаб меню плюс отступы по четыре
        // точки; масштаб меню ограничен двойкой самим столом.
        Aim::ContextLabel(label) | Aim::SubLabel(label) => {
            let sub = matches!(aim, Aim::SubLabel(_));
            let (index, breaks) = row_by_label(log, if sub { "desktop     : submenu rows: " } else { "desktop     : context rows: " }, label)?;
            return resolve(if sub { Aim::SubItem(index, breaks) } else { Aim::ContextItem(index, breaks) }, log);
        }
        Aim::ContextItem(index, breaks) | Aim::SubItem(index, breaks) => {
            let rect = if matches!(aim, Aim::SubItem(..)) { context_submenu(log)? } else { context_menu(log)? };
            let scale = ui_scale(log)?;
            let row = (CONTEXT_ROW_H + CONTEXT_ROW_GAP) * scale;
            let gap = (CONTEXT_SEP_PAD * 2 + 1) * scale;
            (
                rect.x + rect.w / 4,
                rect.y + CONTEXT_PAD * scale + index as i32 * row + row / 2 + breaks * gap,
            )
        }
        // Значки лежат столбцами слева: отступ 12 точек на масштаб, ячейка
        // 112×64 на масштаб. Столбец кончается у панели задач — ровно так же,
        // как его считает сам стол, и по той же формуле: разойдись они, прицел
        // молча уехал бы в соседнюю ячейку.
        Aim::Icon(_) | Aim::IconFromEnd(_) => {
            let index = match aim {
                Aim::IconFromEnd(back) => {
                    let total = icon_total(log)?;
                    total.checked_sub(back + 1).with_context(|| format!("на столе {total} значков, с конца {back} нет"))?
                }
                Aim::Icon(index) => index,
                _ => unreachable!(),
            };
            let scale = ui_scale(log)?;
            let step_x = (ICON_CELL_W + ICON_GAP) * scale;
            let step_y = (ICON_CELL_H + ICON_GAP) * scale;
            let margin = ICON_MARGIN * scale;
            let work_bottom = height - panel_height(log)?;
            let rows = ((work_bottom - margin) / step_y).max(1);
            let column = index as i32 / rows;
            let row = index as i32 % rows;
            // Прицел — середина плитки, а не ячейки: подпись под плиткой
            // занимает нижнюю треть ячейки, и щелчок по ней тоже попадает в
            // значок, но по середине плитки промахнуться нечем.
            (
                margin + column * step_x + ICON_CELL_W * scale / 2,
                margin + row * step_y + (10 + ICON_TILE / 2) * scale,
            )
        }
        Aim::Middle(title) => {
            let rect = window(log, title)?;
            (rect.x + rect.w / 2, rect.y + rect.h / 2)
        }
        Aim::DeskIcon(label) => {
            let marker = format!("icon '{label}' at ");
            let rect = log
                .lines()
                .filter_map(|line| line.split(marker.as_str()).nth(1))
                .filter_map(parse_placement)
                .last()
                .with_context(|| format!("в журнале нет места значка '{label}'"))?;
            let scale = ui_scale(log)?;
            (rect.x + rect.w / 2, rect.y + (10 + ICON_TILE / 2) * scale)
        }
        Aim::Tab(title, index, count) => {
            let rect = window(log, title)?;
            let scale = ui_scale(log)?;
            // Полоса от 8 до левого края «свернуть» минус 8; справа «+» 28
            // и зазор 4; вкладка не шире 200 и не уже 60, шаг - ширина + 2.
            let right = rect.w - 3 * TITLE_BTN * scale - 8 * scale;
            let room = right - (8 + 28 + 4) * scale;
            let tab = (room / count.max(1)).min(200 * scale).max(60 * scale);
            (rect.x + 8 * scale + index * (tab + 2 * scale) + tab / 3, rect.y + TITLE_H * scale / 2 + 2 * scale)
        }
        Aim::TabClose(title, index, count) => {
            let rect = window(log, title)?;
            let scale = ui_scale(log)?;
            let right = rect.w - 3 * TITLE_BTN * scale - 8 * scale;
            let room = right - (8 + 28 + 4) * scale;
            let tab = (room / count.max(1)).min(200 * scale).max(60 * scale);
            let left = rect.x + 8 * scale + index * (tab + 2 * scale);
            (left + tab - (6 + 8) * scale, rect.y + TITLE_H * scale / 2 + 2 * scale)
        }
        Aim::Button(title) => {
            let marker = format!("button of '{title}' at ");
            let rect = log
                .lines()
                .filter_map(|line| line.split(marker.as_str()).nth(1))
                .filter_map(parse_placement)
                .last()
                .with_context(|| format!("в журнале нет кнопки окна '{title}'"))?;
            (rect.x + rect.w / 2, rect.y + rect.h / 2)
        }
        Aim::Thumb(n) => {
            let rect = log
                .lines()
                .filter_map(|line| line.split("thumbnails at ").nth(1))
                .filter_map(parse_placement)
                .last()
                .context("в журнале нет открытых миниатюр")?;
            let scale = ui_scale(log)?;
            (rect.x + (8 + n * 224 + 108) * scale, rect.y + (8 + 90) * scale)
        }
        Aim::Point(x, y) => (x, y),
        Aim::Spot(name) => {
            // `snap:L.C` — зона макета прилипания (20.11).
            // `share:` - the picker «Демонстрация экрана» (28.11): its
            // cards `monitor-N` / `window-N`, `pointer`, `share`, `cancel`.
            // `snip:` - the bar of «Ножницы» (28.11): `rect`, `window`,
            // `screen`, `free`, `close`.
            // `oobe:` - the first-run setup (29.11): `next`, `back`, `skip`,
            // fields `host`/`user`/`fullname`/`password`/`repeat`/`hint`/
            // `pin`/`pin-repeat`, `diag-on`/`diag-off`, `zoneN`, `keys-ru`.
            // `lock:` - the sign-in card: `options`, `pin`, `password`.
            // `mstsc:` - the connection bar of a full-screen remote session
            // (13.12): `pin`, `signal`, `minimize`, `restore`, `close`.
            let key = match (name.strip_prefix("snap:"), name.strip_prefix("share:"), name.strip_prefix("snip:")) {
                (Some(zone), _, _) => format!("snap spot {zone} at "),
                (_, Some(spot), _) => format!("share spot {spot} at "),
                (_, _, Some(spot)) => format!("snip spot {spot} at "),
                _ if name.starts_with("mstsc:") => format!("mstsc spot {} at ", &name[6..]),
                _ => match (name.strip_prefix("oobe:"), name.strip_prefix("lock:")) {
                    (Some(spot), _) => format!("oobe spot {spot} at "),
                    (_, Some(spot)) => format!("lock spot {spot} at "),
                    _ => format!("start spot {name} at "),
                },
            };
            let rect = log
                .lines()
                .filter_map(|line| line.split(&key).nth(1).and_then(parse_placement))
                .last()
                .with_context(|| format!("в журнале нет места «Пуска» '{name}'"))?;
            (rect.x + rect.w / 2, rect.y + rect.h / 2)
        }
        Aim::SpotBelow(name, area) | Aim::SpotLevel(name, area) => {
            let spot = |name: &str| {
                let key = format!("start spot {name} at ");
                log.lines()
                    .filter_map(|line| line.split(&key).nth(1).and_then(parse_placement))
                    .last()
                    .with_context(|| format!("в журнале нет места «Пуска» '{name}'"))
            };
            let (rect, area) = (spot(name)?, spot(area)?);
            match aim {
                Aim::SpotBelow(..) => (rect.x + rect.w / 2, (area.y + area.h - 6).max(rect.y + rect.h / 2)),
                _ => (area.x + 6, rect.y + rect.h / 2),
            }
        }
    };

    // Мониторов несколько (20.11, `multihead-ui`) — предел весь стол
    // (`desktop     : 2 outputs, desktop 2560x800`), а не основной монитор.
    let (width, height) = desk_extent(log).map_or((width, height), |(w, h)| (w.max(width), h.max(height)));
    if point.0 < 0 || point.1 < 0 || point.0 >= width || point.1 >= height {
        bail!("цель {aim:?} оказалась за экраном {width}x{height}: {point:?}");
    }
    Ok(point)
}

/// Размер всего стола из последней строки `N outputs, desktop WxH`.
fn desk_extent(log: &str) -> Option<(i32, i32)> {
    let line = log.lines().filter(|line| line.contains(" outputs, desktop ")).last()?;
    let dims = line.split(" outputs, desktop ").nth(1)?.split_whitespace().next()?;
    let (w, h) = dims.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}
