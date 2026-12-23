//! Оболочка ядра: приглашение, разбор команд, вывод.
//!
//! # Одна оболочка на два экрана
//!
//! Оболочка не знает, есть ли графика. Её вывод уходит в [`Out`], а тот сам
//! решает: если композитор поднят — в окно, если нет — в консоль ядра. Поэтому
//! на машине без фреймбуфера (или с прошивкой, не отдавшей GOP) всё работает
//! точно так же, только текст идёт в серийный порт.
//!
//! Дублирование в serial сохраняется всегда и намеренно: это единственный канал,
//! который можно прочитать снаружи, и именно им проверяется, что ядро делает то,
//! что должно. Оболочка, чей вывод видно только глазами на картинке, была бы
//! непроверяемой.
//!
//! # Почему оболочка — задача, а не цикл в конце загрузки
//!
//! Потому что она обязана уступать процессор: пока пользователь думает,
//! исполняться должно всё остальное — опрос контроллера USB, обновление окна
//! состояния. И потому что она обязана уметь закончиться: на этом заканчивается
//! загрузка, и без этого автоматический прогон висел бы вечно.

use core::fmt::{self, Write};

use alloc::string::String;

use crate::input::line::{Edit, LineEditor};
use crate::input::{self, KeyCode, KeyEvent};
use crate::sync::Mutex;
use crate::vfs::perm::Access;
use crate::vfs::{NodeKind, VfsError};
use crate::{fs, irq, kprint, mm, sched, time, tty, ui, usb, user};

mod complete;
mod history;
pub mod session;

/// Метки оболочки для терминала — shell integration, как у Windows Terminal
/// (`OSC 133`): начало приглашения, начало ввода, начало выполнения команды и
/// её конец с кодом. На экране их не видно (терминал их глотает), а стенд
/// ждёт приглашение по метке начала ввода: текст приглашения теперь меняется
/// вместе с каталогом и пользователем (терминал T4).
const MARK_PROMPT: &str = "\x1b]133;A\x07";
pub const MARK_INPUT: &str = "\x1b]133;B\x07";
const MARK_RUN: &str = "\x1b]133;C\x07";

/// Текущий каталог оболочки (`cd`, `pwd`, относительные пути).
static CWD: [Mutex<String>; sched::MAX_SESSIONS] = [const { Mutex::new(String::new()) }; sched::MAX_SESSIONS];

/// История команд — общая для приглашения и команды `history`.
static HISTORY: [Mutex<history::History>; sched::MAX_SESSIONS] =
    [const { Mutex::new(history::History::new()) }; sched::MAX_SESSIONS];

/// Следующее событие указателя. На столе подряд идущие движения сливаются в
/// одно (кадр на пачку, а не на каждое); на телефоне — нет: путь пальца по
/// экранной клавиатуре и есть набранное слово.
fn next_pointer() -> Option<input::PointerEvent> {
    // «Завершение работы» забирает мышь и клавиатуру сама (23.12): её задача
    // отвечает, даже когда эта ждёт диска.
    if ui::ending::up() {
        return None;
    }
    if mini_ui::theme::is_mobile() { input::next_pointer() } else { input::next_pointer_merged() }
}

/// Код возврата последней команды (терминал T4): ненулевой приглашение
/// показывает красным `[N]`, как это делают темы bash и PowerShell.
static LAST_EXIT: [core::sync::atomic::AtomicI64; sched::MAX_SESSIONS] =
    [const { core::sync::atomic::AtomicI64::new(0) }; sched::MAX_SESSIONS];

/// Чем закончилась последняя программа: её задача и код. Программа кладёт
/// сюда код сама, уходя ([`note_exit`]), а оболочка забирает его, если это
/// была её программа переднего плана.
static EXITED: [crate::sync::SpinLock<Option<(sched::TaskId, i64)>>; sched::MAX_SESSIONS] =
    [const { crate::sync::SpinLock::new(None) }; sched::MAX_SESSIONS];

/// Программа текущей задачи закончилась с кодом `code`.
pub fn note_exit(code: i64) {
    *EXITED[sched::session()].lock() = Some((sched::current(), code));
}

/// Текущий каталог; пустой — домашний того, кто вошёл.
fn cwd() -> String {
    let now = CWD[sched::session()].lock().clone();
    if now.is_empty() { ui::context::home_dir() } else { now }
}

/// Папка новой вкладки `session`: домашняя или та, где стоит вкладка `from`
/// (23.12; номера вкладок используются снова, и папка прежней не должна
/// доставаться новой).
fn start_dir(session: usize, from: Option<usize>) {
    let dir = from.and_then(|from| CWD.get(from)).map(|slot| slot.lock().clone()).unwrap_or_default();
    *CWD[session].lock() = dir;
}

/// Another person signed in (23.12): every shell starts in their home.
pub fn forget_dirs() {
    for slot in &CWD {
        slot.lock().clear();
    }
}

/// The current directory of the terminal tab of the calling task (14.12,
/// `SYSTEXT_CWD`: `cd /opt/x && dotnet X.dll`).
pub fn current_dir() -> String {
    cwd()
}

/// Ширина окна оболочки в символах; ноль — окна нет (серийная консоль).
fn shell_cols() -> usize {
    if ui::is_active() { ui::shell_size().0 as usize } else { 0 }
}

/// Сколько секунд ждать ввода, прежде чем закончить сеанс, когда набирать
/// некому.
///
/// Предел обязателен, а не удобен: без него запуск в CI (где никто ничего не
/// набирает) висел бы вечно, и «ядро ждёт ввод» стало бы неотличимо от «ядро
/// зависло».
const IDLE_TIMEOUT_SECONDS: u64 = 20;

// Для человека за машиной предела простоя нет вовсе. Раньше было полчаса, и
// это выглядело как зависание: первая вкладка разбирает ввод всего рабочего
// стола, и с её концом стол переставал отвечать на мышь и клавиши, хотя
// картинка оставалась. За забытую включённой машину отвечает гашение экрана
// (`power::idle_tick`), а не конец сеанса.

/// Как часто обновлять окно состояния.
const STATUS_PERIOD_MS: u64 = 500;

/// На сколько оболочка засыпает, не дождавшись ввода.
///
/// Это не период опроса — ввод будит задачу сам (см. [`input::sequence`]). Это
/// предел, после которого она просыпается в любом случае: чтобы шли часы в окне
/// состояния и чтобы сработал предел простоя. Сто миллисекунд — вдвое чаще
/// обновления окна, то есть часы не отстают, а спящая машина просыпается
/// десять раз в секунду вместо ста.
const POLL_PERIOD_MS: u64 = 100;

/// Шаг цикла, пока на столе идёт анимация: около шестидесяти кадров в секунду.
const FRAME_PERIOD_MS: u64 = 16;

/// Шаг цикла, пока экран погашен.
///
/// Две секунды вместо ста миллисекунд — в двадцать раз меньше пробуждений.
/// Ноль был бы честнее по расходу, но тогда перестал бы работать предел
/// простоя сеанса: ввод будит задачу сам, а срок — некому.
const DARK_POLL_PERIOD_MS: u64 = 2_000;

/// Сколько байт файла показывает `cat`.
///
/// Предел не косметический: файл на носителе может быть любого размера, а окно
/// прокручивается символ за символом. Без предела `cat` на образе в сорок
/// мегабайт занял бы машину надолго и вытеснил бы из окна всё остальное.
const CAT_LIMIT: usize = 4096;

/// Лок вывода оболочки: то, что напечатано одним вызовом, печатается целиком.
///
/// До Phase 13b он был не нужен: задача, начавшая печатать строку, доводила её
/// до конца, потому что процессор у неё никто не отбирал. С вытеснением
/// `write!` из нескольких кусков (а таков любой `write!` с подстановкой) стал
/// разрываться посередине чужим выводом — в журнале появлялись строки вида
/// `freeos> echo shell-count 9: tick 2 of 5`. Читать такой журнал неприятно
/// человеку и невозможно стенду, который ищет в нём подстроки.
///
/// Лок закрывает ровно то, что зависит от ядра. Программа, печатающая строку
/// шестью системными вызовами, по-прежнему может быть вытеснена между ними — и
/// это правильно: в Unix `write` атомарен сам по себе, а не в компании соседних.
static OUT: Mutex<()> = Mutex::new(());

/// Приёмник вывода оболочки.
///
/// Реализует [`fmt::Write`], поэтому годится и для `write!`, и для эха редактора
/// строки. Каждый вызов атомарен; чтобы был атомарен `write!` целиком, есть
/// [`print`].
pub struct Out;

impl fmt::Write for Out {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let _guard = OUT.lock();
        write_raw(text);
        Ok(())
    }
}

/// Напечатать в оболочку одним куском.
///
/// Аргумент — уже собранный `format_args!`, поэтому лок берётся один раз на всю
/// строку, а не на каждую её часть. Строку собирает [`Line`] и отдаёт в вывод
/// одним куском.
///
/// Лока, однако, мало, и это выяснилось на первом же полном прогоне стенда в
/// четыре потока. Он держит только тех, кто печатает **сюда**; `kprintln!`
/// пишет мимо него, из ядра, и с вытеснением врезается в середину строки:
///
/// ```text
///   volume      :   user        : #10 '/bin/sshd' as uid 0 ...
/// / flushed and marked clean
/// ```
///
/// Четыре сценария из восьмидесяти девяти упали именно так — не потому, что
/// система сделала не то, а потому, что о сделанном не удалось прочесть.
///
/// Лечится это тем, что строка собирается целиком ([`Line`]) и уходит одним
/// вызовом: в serial — под его `SpinLock`, при закрытых прерываниях, в окно —
/// одним `ui::write`. Разорвать такой вызов вытеснение не может.
///
/// # Чего здесь больше нет, и почему
///
/// До 25.09.2026 на время строки задача ещё и просила не отбирать у неё
/// процессор. Просьба пришла раньше [`Line`], когда строка уходила кусками, и
/// стояла на допущении «строка печатается миллисекунды». Оно перестало быть
/// верным, когда печать в оболочку стала рисовать окно терминала: замер
/// (`kernel::latency`) показал **961 мс** просьбы в отладочной сборке на
/// x86-64. Счётчик просьб был один на машину, так что всё это время не
/// вытеснялся никто, — и задача драйвера USB, разбуженная отпусканием
/// клавиши, ждала процессора до 448 мс. Автоповтор честно считал клавишу
/// зажатой: это и был открытый с 21.09 дефект «задача USB готова, но не
/// получает процессора».
pub fn print(args: fmt::Arguments<'_>) {
    if capture(args) {
        return;
    }
    let _guard = OUT.lock();
    let mut line = Line::new();
    let _ = line.write_fmt(args);
    line.flush();
}

/// Вывод команды, исполняемой по просьбе программы (`SYS_KERNEL_COMMAND`,
/// фаза 68o): чья задача и что она уже напечатала.
///
/// Нужен затем, чтобы по SSH были видны `dmesg`, `pci`, `usb`, `irq` — то, чем
/// разбирают драйвер на чужой машине, где экрана не видно. Печатает команда
/// как обычно; печать **этой** задачи уходит в буфер, а не в окно.
static CAPTURE: crate::sync::SpinLock<Option<(sched::TaskId, String)>> = crate::sync::SpinLock::new(None);

/// Сколько вывода одной команды сохраняется.
const CAPTURE_MAX: usize = 256 * 1024;

/// Положить напечатанное в буфер захвата, если печатает захватывающая задача.
fn capture(args: fmt::Arguments<'_>) -> bool {
    let mut capture = CAPTURE.lock();
    let Some((task, text)) = capture.as_mut() else {
        return false;
    };
    if *task != sched::current() {
        return false;
    }
    if text.len() < CAPTURE_MAX {
        let _ = text.write_fmt(args);
    }
    true
}

/// Исполнить команду оболочки ядра и вернуть её вывод. `None` — другая
/// программа исполняет свою прямо сейчас.
pub fn run_captured(line: &str) -> Option<String> {
    {
        let mut capture = CAPTURE.lock();
        if capture.is_some() {
            return None;
        }
        *capture = Some((sched::current(), String::new()));
    }
    let _ = run_command(line);
    CAPTURE.lock().take().map(|(_, text)| text)
}

/// Строка, собранная целиком прежде, чем уйти в вывод.
///
/// На одном процессоре хватало лока и просьбы не вытеснять: `write_fmt` пишет
/// кусками (текст, подстановка, снова текст), и чужой вывод мог попасть между
/// ними только через переключение задач. На двух процессорах соседний печатает
/// в serial в тот же миг, и строка рвётся посреди подстановки — «started as» на
/// одной строке, номер задачи на другой, — а стенд ищет их вместе. Лок serial
/// держит целым каждый **вызов**, поэтому куски складываются здесь и уходят
/// одним.
///
/// Буфер на стеке, а не `String`: печатают и там, где кучи может не хватить.
/// Кусок длиннее буфера уходит отдельно — строка при этом может разорваться, но
/// не потеряется.
struct Line {
    bytes: [u8; LINE_BYTES],
    len: usize,
}

/// Сколько байт строки собирается перед выводом.
const LINE_BYTES: usize = 512;

impl Line {
    const fn new() -> Self {
        Self { bytes: [0; LINE_BYTES], len: 0 }
    }

    /// Отдать собранное в вывод.
    fn flush(&mut self) {
        if self.len == 0 {
            return;
        }
        // Буфер наполняется только целыми кусками `&str`, поэтому граница
        // символа не разрезана, и разбор не откажет.
        if let Ok(text) = core::str::from_utf8(&self.bytes[..self.len]) {
            write_raw(text);
        }
        self.len = 0;
    }
}

impl fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.len + text.len() > LINE_BYTES {
            self.flush();
        }
        if text.len() > LINE_BYTES {
            write_raw(text);
            return Ok(());
        }
        self.bytes[self.len..self.len + text.len()].copy_from_slice(text.as_bytes());
        self.len += text.len();
        Ok(())
    }
}


/// Куда на самом деле уходит вывод оболочки.
fn write_raw(text: &str) {
    // Условие — «есть ли графика вообще», а не «свободен ли стол прямо сейчас».
    // Разница появилась в Phase 29: разбор управляющих последовательностей
    // живёт за [`ui::write`], и пропускать его потому, что в этот момент
    // рисовался кадр, значит терять команды терминала через раз.
    if ui::graphics() {
        // Композитор поднят: на экране окна, и загрузочная консоль экран уже
        // отдала. В serial при этом пишем сами — `kprint!` туда бы написал,
        // но заодно попытался бы рисовать.
        crate::serial::_print(format_args!("{text}"));
        ui::write(text);
    } else {
        kprint!("{text}");
    }
}

/// Напечатать в оболочку.
macro_rules! sprint {
    ($($arg:tt)*) => {{
        $crate::shell::print(::core::format_args!($($arg)*));
    }};
}

/// Напечатать в оболочку с переводом строки.
///
/// Перевод строки — часть **того же** вызова, а не отдельный: два вызова подряд
/// это две разные атомарные записи, и чужая строка, попавшая между ними,
/// приклеивается к нашей. Ровно тот же приём, что у `kprintln!`.
macro_rules! sprintln {
    () => { sprint!("\n") };
    ($($arg:tt)*) => {{
        sprint!("{}\n", ::core::format_args!($($arg)*));
    }};
}

/// Тело задачи-оболочки.
///
/// Возвращается, когда сеанс закончен: по команде `exit`, по Ctrl+D или по
/// истечении времени без ввода.
pub fn task() {
    run(true);
    // Сеанс кончился - зафиксировать тома сразу (18.12, CI 50325562008 persist):
    // после последней задачи планировщик останавливает машину, и служебная
    // фиксация раз в 5 с уже не наступит. `writeback` после каждой команды
    // фиксирует btrfs не чаще раза в секунду, поэтому `rm` сразу за `echo`
    // терялся: после перезагрузки удалённый файл был на месте.
    crate::fs::flush_all();
    // Сеанс кончился — вкладки уходят вместе с ним.
    session::close_all();
}

/// Когда первая вкладка последний раз взяла клавишу из очереди стола — в том
/// числе ту, что стол отдал окну программы (05.11): набор в адресной строке
/// NetSurf — тоже человек за машиной, и сеанс без ввода не кончается посреди
/// него.
static LAST_KEY_MS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Следующая клавиша оболочки. Первая вкладка (`primary`) разбирает весь
/// ввод стола и раздаёт клавиши видимой вкладке; остальные читают только
/// свою очередь.
fn next_key(primary: bool, me: usize) -> Option<KeyEvent> {
    if !primary {
        return session::next(me);
    }
    loop {
        if ui::ending::up() {
            return None;
        }
        let Some(event) = input::next_event() else {
            // Очередь пуста — следующая порция вставки (14.12): столько,
            // сколько примут очередь ввода, очередь видимой вкладки и
            // терминал её программы.
            let active = ui::active_session();
            let mut room = input::queue_free();
            if active != 0 && session::alive(active) {
                room = room.min(session::room(active));
            }
            room = room.min(tty::room(active));
            if ui::feed_paste(room) {
                continue;
            }
            return None;
        };
        LAST_KEY_MS.store(time::uptime_ms(), core::sync::atomic::Ordering::Relaxed);
        let Some(event) = ui::dispatch(event) else {
            continue;
        };
        let active = ui::active_session();
        if active != 0 && session::alive(active) {
            session::push(active, event);
            continue;
        }
        return Some(event);
    }
}

/// Счётчик, по которому оболочка просыпается: ввод стола у первой
/// вкладки, своя очередь у остальных.
fn input_seq(primary: bool, me: usize) -> u64 {
    if primary { input::sequence() } else { session::seq(me) }
}

/// Тело оболочки вкладки. Возвращается, когда сеанс вкладки закончен.
fn run(primary: bool) {
    let me = sched::session();
    // Дать демонстрационным задачам договорить: их вывод и набираемая строка
    // идут в одну консоль, и перемешивать их незачем.
    //
    // Ждём **их**, а не «пока не останусь одна». Прежнее условие звучало как
    // «жива только эта задача» и было верно ровно до тех пор, пока обычными
    // задачами были лишь приглашение да демонстрация. На телефоне обычной стала
    // ещё и задача USB — намеренно, чтобы планировщик не гасил машину, пока
    // кабель остаётся единственным входом, — и условие перестало выполняться
    // когда-либо. Приглашение не выходило из ожидания, а значит не разбирало ни
    // одного события указателя и не обновляло часы: стол стоял нарисованным и
    // мёртвым, хотя тачскрин исправно слал координаты.
    while sched::demo_running() > 0 {
        sched::sleep_ms(POLL_PERIOD_MS);
    }

    if primary {
        banner();
    }
    ui::set_cursor(true);

    let mut editor = LineEditor::new();
    HISTORY[sched::session()].lock().load();
    let mut tabs = 0u32;
    let mut search: Option<Search> = None;
    show_prompt(&mut editor);
    let mut idle_since = time::uptime_ms();
    let mut status_at = 0u64;

    loop {
        // Значение счётчика читается **до** разбора очередей: всё, что придёт
        // после этой строки, изменит его и не даст задаче уснуть в конце витка.
        // Прочитать его после разбора значило бы оставить окно, в котором
        // событие уже пришло, а спящий его проспал.
        let seen = input_seq(primary, me);
        if !primary && session::closing(me) {
            ui::set_cursor(false);
            return;
        }

        let now = time::uptime_ms();
        // Пока идёт анимация, стол собирает кадр на каждом витке: полёт окна
        // живёт по часам, а не по событиям, и без этого кадров между двумя
        // касаниями не было бы вовсе.
        if primary && (ui::animating() || now.saturating_sub(status_at) >= STATUS_PERIOD_MS) {
            status_at = now;
            update_status();
        }
        // Указатель стоит на кнопке панели задач: список окон над ней
        // открывается по времени, а не по событию (см. `ui::hover_tick`).
        if primary && ui::is_active() && ui::hover_pending() {
            ui::hover_tick();
        }
        // Выделение тянут за край терминала — вид едет (14.12).
        if primary && ui::select_scroll_pending() {
            ui::select_scroll_tick();
        }
        // Курсор мигает, программы закрытых вкладок снимаются (21.12).
        if primary {
            ui::terminal_tick();
            session::tick();
        }
        if primary {
            for request in ui::take_tab_requests() {
                match request {
                    ui::TabRequest::New => session::open(),
                    ui::TabRequest::Duplicate(tab) => session::open_from(Some(tab)),
                    ui::TabRequest::Close(tab) => session::close(tab),
                }
            }
        }
        // The terminal window was opened anew (25.11: there is none at boot):
        // its grid is empty, the prompt goes there again.
        if primary && ui::take_reprompt() {
            // Новое окно — новая сессия (21.12): недонабранная в прежнем
            // окне строка в приглашение не переезжает.
            editor.clear();
            show_prompt(&mut editor);
        }

        // Отчёты мыши разбираются перед клавишами: они меняют, какое окно
        // активно, и разобрать их после значило бы отдать нажатие тому окну,
        // которое было активным до щелчка.
        // Указатель разбирает только первая вкладка — он общий на стол.
        while let Some(event) = if primary { next_pointer() } else { None } {
            idle_since = time::uptime_ms();
            ui::dispatch_pointer(event);
        }

        // Рабочий стол смотрит на событие первым: меню, переключение и
        // перемещение окон, а также ввод в окно другой программы — всё это
        // до оболочки не доходит (см. [`next_key`]).
        while let Some(event) = next_key(primary, me) {
            idle_since = time::uptime_ms();
            // Поиск по истории (Ctrl+R) разбирает клавиши сам, пока не кончится.
            if let Some(state) = search.as_mut() {
                if !event.pressed {
                    continue;
                }
                let outcome = search_key(state, event, &mut editor, &HISTORY[sched::session()].lock());
                match outcome {
                    SearchEnd::Continue => continue,
                    SearchEnd::Edit => {
                        search = None;
                        continue;
                    }
                    SearchEnd::Run => search = None,
                }
            }
            let tab = event.pressed && event.code == KeyCode::Tab;
            let result = editor.handle(event, &mut Out);
            if event.pressed && !matches!(event.code, KeyCode::LeftShift | KeyCode::RightShift | KeyCode::LeftCtrl | KeyCode::RightCtrl | KeyCode::LeftAlt | KeyCode::RightAlt) {
                tabs = if tab { tabs + 1 } else { 0 };
            }
            match result {
                Edit::Submitted => {
                    HISTORY[sched::session()].lock().add(editor.as_str());
                    LAST_EXIT[sched::session()].store(0, core::sync::atomic::Ordering::Relaxed);
                    sprint!("{MARK_RUN}");
                    let done = run_command(editor.as_str());
                    editor.clear();
                    // Отсчёт простоя начинается **после** команды, а не до неё.
                    // Иначе долгая программа переднего плана съедает весь срок
                    // сама: `sysupdate get` качает образ двадцать семь минут, и
                    // сеанс заканчивался ровно в тот миг, когда оболочка
                    // возвращала себе терминал, — «никто ничего не набирал»
                    // засчитывалось за время, когда набирать было некуда.
                    idle_since = time::uptime_ms();
                    if done {
                        ui::set_cursor(false);
                        return;
                    }
                    // Программа переднего плана могла оставить в терминале
                    // начало следующей команды — забрать его надо **здесь**, а
                    // не на следующем витке. Разбор очереди событий продолжится
                    // сразу за этой строкой, и хвост той же команды приехал бы
                    // в пустой редактор: `run /bin/crash` разъезжался на
                    // `run /bin` и `/crash`, и выполнялся второй.
                    match replay_pending(&mut editor) {
                        Replay::Finished => {
                            ui::set_cursor(false);
                            return;
                        }
                        Replay::Ran => {}
                        Replay::Nothing => show_prompt(&mut editor),
                    }
                    // И ещё раз — **после** отложенных команд, по той же
                    // причине, по которой отсчёт сдвинут выше. Отложенная
                    // команда — такая же команда: `sysupdate get` качает образ
                    // двадцать минут, и если он приехал не через редактор, а из
                    // остатка терминала, то к его концу отсчёт простоя старше
                    // предела — сеанс кончался в тот самый миг, когда оболочка
                    // печатала приглашение. Со стороны это выглядело как
                    // «система не приняла следующую команду»: стенд отправлял
                    // её через сто семьдесят восемь миллисекунд и не получал ни
                    // эха, ни ответа.
                    //
                    // Почему это видно только на x86-64: туда команда и попадает
                    // в остаток терминала. Уборка за программой печатает четыре
                    // строки, каждая перерисовывает окно 1280×800 в отладочной
                    // сборке, и следующая команда успевает прийти раньше, чем
                    // оболочка вернёт себе ввод. На ARM окно меньше, уборка
                    // быстрее, и та же команда идёт обычным путём.
                    idle_since = time::uptime_ms();
                }
                Edit::Cancelled => show_prompt(&mut editor),
                Edit::EndOfInput => {
                    sprintln!("  end of input");
                    ui::set_cursor(false);
                    return;
                }
                Edit::Full => {
                    // Вставка длиннее строки: остаток не набирается (иначе
                    // по сообщению на каждый лишний знак).
                    ui::cancel_paste();
                    sprintln!();
                    sprintln!("  the line is full ({} bytes)", input::line::MAX_LINE);
                    show_prompt(&mut editor);
                }
                Edit::Unhandled(event) => {
                    let started = handle_key(event, &mut editor, &mut HISTORY[sched::session()].lock(), tabs);
                    if let Some(started) = started {
                        search = Some(started);
                    }
                }
                Edit::Inserted | Edit::Erased => HISTORY[sched::session()].lock().reset(),
                Edit::Ignored | Edit::Moved => {}
            }
            // Серая подсказка из истории — после каждой клавиши, пока курсор в
            // конце строки.
            if search.is_none() {
                let hint = HISTORY[sched::session()].lock().suggest(editor.as_str()).map(|line| String::from(&line[editor.as_str().len()..]));
                editor.set_hint(hint.as_deref(), &mut Out);
            }
        }

        // Кто за машиной — решает не наличие клавиатуры, а метка прогона:
        // клавиатура есть и у гостя стенда, а сценарий ею как раз и набирает.
        // Метку ставит загрузчик по файлу на разделе, который собирает стенд
        // (см. `boot_info::BOOT_UNATTENDED`).
        let last_input = idle_since.max(LAST_KEY_MS.load(core::sync::atomic::Ordering::Relaxed));
        // 29.11: a remote desktop client is a person at the machine too.
        let remote = crate::ui::capture::remote_client().is_some();
        if primary && crate::unattended() && !remote && time::uptime_ms().saturating_sub(last_input) >= IDLE_TIMEOUT_SECONDS * 1000 {
            sprintln!();
            sprintln!("  no input for {IDLE_TIMEOUT_SECONDS} s, finishing the session");
            ui::set_cursor(false);
            return;
        }

        // Спим, а не уступаем: пока пользователь думает, процессору положено
        // стоять. Уступка вернула бы управление сюда же на ближайшем витке
        // планировщика, и оболочка — задача, которая девяносто девять процентов
        // времени ничего не делает, — не давала бы машине простаивать ни такта.
        //
        // Срок сна — до ближайшего обновления окна состояния: часы в нём должны
        // идти и тогда, когда никто ничего не набирает.
        // Во время анимации — кадр в шестнадцать миллисекунд, иначе прежний
        // опрос: будить стол чаще без дела значит отнимать процессор у всех.
        // Бездействие проверяется здесь, а не таймером: это единственное место
        // в системе, которое просыпается само и при этом вправе брать замки.
        if primary {
            crate::power::idle_tick();
        }

        // Пока экран погашен, часы в окне состояния не видит никто, и будить
        // машину десять раз в секунду ради них — трата, ради устранения
        // которой всё это и написано. Раз в две секунды — чтобы предел простоя
        // сеанса всё-таки срабатывал.
        let period = if ui::animating() || ui::paste_pending() || ui::select_scroll_pending() {
            FRAME_PERIOD_MS
        } else if crate::power::screen_is_off() {
            DARK_POLL_PERIOD_MS
        } else {
            POLL_PERIOD_MS
        };
        // Срок — во времени, а не в тиках: тики теряются (см.
        // `sched::block_on_irq_until`).
        let deadline = time::uptime_ms() + period;
        if primary {
            sched::block_on_input(deadline, || input::sequence() != seen);
        } else {
            sched::block_on_input(deadline, || session::seq(me) != seen);
        }
    }
}

/// Команда `power`: показать и задать, когда гаснет экран.
///
/// # Почему команда, а не только окно «Параметры»
///
/// Потому что настройка обязана быть доступна там, где есть только серийная
/// линия: на машине без стола окна нет вовсе, а погасший экран — единственное,
/// что человек по этой линии увидеть не может. Окно при этом тоже есть: два
/// пути к одной настройке пишут в один и тот же файл.
fn power_settings(argument: &str) {
    let argument = argument.trim();
    // Заставка (22.11): `power saver …`.
    if let Some(rest) = argument.strip_prefix("saver") {
        ui::saver::command(rest);
        return;
    }
    if argument.is_empty() {
        sprintln!("  saver     : {}", ui::saver::describe());
        let after = crate::power::screen_off_after();
        if after == 0 {
            sprintln!("  screen off: never");
        } else {
            sprintln!("  screen off: after {after} s without input");
        }
        sprintln!("  idle now  : {} s", crate::power::idle_seconds());
        sprintln!(
            "  screen    : {}",
            if crate::power::screen_is_off() { "off" } else { "on" }
        );
        sprintln!("  usage: power <seconds>|never");
        return;
    }

    let seconds = if argument == "never" || argument == "off" {
        Some(0)
    } else {
        argument.parse::<u32>().ok()
    };
    let Some(seconds) = seconds else {
        sprintln!("  power: '{argument}' is neither a number of seconds nor 'never'");
        return;
    };
    crate::power::set_screen_off_after(seconds);
    // Записывается туда же, откуда читается при загрузке. Настройка, которую
    // надо задавать заново после каждого включения, — это не настройка.
    match ui::prefs::store_screen_off(seconds) {
        Ok(()) => {
            if seconds == 0 {
                sprintln!("  screen off: never (saved)");
            } else {
                sprintln!("  screen off: after {seconds} s without input (saved)");
            }
        }
        Err(err) => {
            // «Живая» система пишет в образ в памяти, и записи там не переживают
            // выключения — а чаще всего файла просто нет. Сказать об этом надо:
            // «сохранено» о несохранённом — худшее, что может ответить
            // настройка.
            if seconds == 0 {
                sprintln!("  screen off: never, but not saved: {err}");
            } else {
                sprintln!("  screen off: after {seconds} s without input, but not saved: {err}");
            }
        }
    }
}

/// Приветствие: что здесь есть и куда нажимать.
///
/// Строки короткие не случайно: окно оболочки — это 52–72 символа в зависимости
/// от экрана, а перенос длинной фразы посередине слова читается как сбой вывода,
/// хотя это правильное поведение.
fn banner() {
    sprintln!("FossAi shell. 'help' for commands, 'exit' to finish.");
    if ui::is_active() {
        let (cols, rows) = ui::shell_size();
        sprintln!("Window {cols}x{rows}. Alt+Tab raises the window below; Tab completes.");
    }
    // Перечисляем только то, что действительно поднялось. Обещать клавиатуру на
    // машине, где её нет, — это заставить человека искать неисправность там, где
    // её не бывает.
    let sources = input::sources();
    match (sources.keyboard, sources.serial) {
        (true, true) => sprintln!("Input: keyboard and serial line."),
        (true, false) => sprintln!("Input: keyboard."),
        (false, true) => sprintln!("Input: serial line."),
        (false, false) => sprintln!("Input: none available."),
    }
    if sources.mouse {
        sprintln!("Mouse: click to focus, drag the title bar to move.");
    }
    // Чем ядро сочло каждое устройство на шине — здесь, а не только в журнале.
    //
    // Причина конкретная: на машине без последовательного порта журнала нет
    // вовсе, а экранная консоль к этому моменту уже закрыта рабочим столом. На
    // VirtualBox ARM это выглядело так: «Input: none available» при двух
    // поднятых USB-устройствах, и понять, чем они оказались, было нечем — ни
    // одной строки диагностики человек в этот момент не видит.
    if let Some(usb) = usb::xhci::summary() {
        if usb.occupied > 0 {
            // За хабом устройств бывает больше, чем занятых корневых портов
            // (фаза 68l): тогда это сказано в конце строки.
            sprintln!(
                "USB: {} of {} port(s) brought up, {} keyboard(s), {} pointer(s){}.",
                usb.devices,
                usb.occupied,
                usb.keyboards,
                usb.mice,
                if usb.hubs > 0 { alloc::format!(", behind {} hub(s)", usb.hubs) } else { alloc::string::String::new() }
            );
            // Причина отказа — тут же. «Порт занят, а устройства нет» без неё
            // означает ровно одно: садиться разбираться заново, уже с журналом,
            // которого на этой машине не бывает.
            for device in usb.attached.iter().filter(|device| device.port != 0) {
                // Накопителю (фаза 68n) интерфейсы HID и протокол не к лицу.
                if device.kind == "storage" {
                    sprintln!(
                        "     port {}: {:04x}:{:04x} mass storage",
                        device.port,
                        device.vendor,
                        device.product
                    );
                    continue;
                }
                sprintln!(
                    "     port {}: {:04x}:{:04x} {} on interface {} of {}, {}",
                    device.port,
                    device.vendor,
                    device.product,
                    device.kind,
                    device.interface,
                    device.interfaces,
                    match device.descriptor {
                        0 => "boot protocol",
                        _ => "own report descriptor",
                    }
                );
            }
            if let Some((port, stage, err)) = usb.last_error {
                sprintln!("     port {port} stopped while {stage}: {err}");
            }
        }
    }
    // И про EHCI: на ноутбуке, ради которого писался драйвер, это единственный
    // путь к клавиатуре, а строка о нём — единственный ответ на «почему не
    // печатается», который человек увидит на экране.
    if let Some(usb) = usb::ehci::summary() {
        if usb.occupied > 0 {
            sprintln!(
                "EHCI: {} device(s) on {} of {} port(s), {} hub(s), {} keyboard(s), {} pointer(s).",
                usb.devices,
                usb.occupied,
                usb.ports,
                usb.hubs,
                usb.keyboards,
                usb.mice
            );
            if let Some((port, stage, err)) = usb.last_error {
                sprintln!("     root port {port} stopped while {stage}: {err}");
            }
        }
    }
    // То же самое про OHCI, и по той же причине: на машине, где ввод не
    // заработал, единственный доступный человеку ответ — эта строка. Драйверов
    // два, и молчать о втором значило бы вернуть ровно ту неисправность, из-за
    // которой писалась перепись.
    if let Some(usb) = usb::ohci::summary() {
        if usb.occupied > 0 {
            sprintln!(
                "OHCI: {} of {} port(s) brought up, {} keyboard(s), {} pointer(s).",
                usb.devices,
                usb.occupied,
                usb.keyboards,
                usb.mice
            );
            for device in usb.attached.iter().filter(|device| device.port != 0) {
                // Накопителю (фаза 68n) интерфейсы HID и протокол не к лицу.
                if device.kind == "storage" {
                    sprintln!(
                        "     port {}: {:04x}:{:04x} mass storage",
                        device.port,
                        device.vendor,
                        device.product
                    );
                    continue;
                }
                sprintln!(
                    "     port {}: {:04x}:{:04x} {} on interface {} of {}, {}",
                    device.port,
                    device.vendor,
                    device.product,
                    device.kind,
                    device.interface,
                    device.interfaces,
                    match device.descriptor {
                        0 => "boot protocol",
                        _ => "own report descriptor",
                    }
                );
            }
            if let Some((port, stage, err)) = usb.last_error {
                sprintln!("     port {port} stopped while {stage}: {err}");
            }
        }
    }
    sprintln!();
}

/// Клавиши, которые не относятся к правке строки: история (↑, ↓, Ctrl+P,
/// Ctrl+N), дополнение (Tab), экран (Ctrl+L), поиск (Ctrl+R — ответ: начать
/// его). `tabs` — сколько раз подряд нажат Tab, считая этот.
///
/// Сочетаний рабочего стола здесь нет и быть не должно: их разобрал
/// [`ui::dispatch`] до того, как событие дошло до оболочки.
fn handle_key(event: KeyEvent, editor: &mut LineEditor, history: &mut history::History, tabs: u32) -> Option<Search> {
    let ch = event.to_char();
    match (event.code, ch) {
        (KeyCode::Up, _) | (_, Some('\u{10}')) => {
            if let Some(line) = history.older(editor.as_str()).map(String::from) {
                editor.replace(&line, &mut Out);
            }
        }
        (KeyCode::Down, _) | (_, Some('\u{e}')) => {
            if let Some(line) = history.newer(editor.as_str()) {
                editor.replace(&line, &mut Out);
            }
        }
        (KeyCode::Tab, _) => complete_word(editor, tabs),
        (_, Some('\u{c}')) => {
            ui::clear_shell();
            show_prompt(editor);
        }
        (_, Some('\u{12}')) => {
            let state = Search { query: String::new(), index: history.len(), found: None, saved: String::from(editor.as_str()) };
            draw_search(&state, editor);
            return Some(state);
        }
        _ => {}
    }
    None
}

/// Tab: единственный вариант — подставить, несколько — общее начало, второй
/// Tab подряд — список колонками под строкой.
fn complete_word(editor: &mut LineEditor, tabs: u32) {
    let before = String::from(editor.before_cursor());
    let found = complete::complete(&before, &cwd());
    match found.candidates.len() {
        0 => {}
        1 => {
            let (text, dir) = &found.candidates[0];
            let mut text = text.clone();
            text.push(if *dir { '/' } else { ' ' });
            editor.replace_word(found.start, &text, &mut Out);
        }
        _ => {
            let common = found.common_prefix();
            if common.len() > before.len() - found.start {
                editor.replace_word(found.start, &common, &mut Out);
            } else if tabs >= 2 {
                list_candidates(&found);
                show_prompt(editor);
            }
        }
    }
}

/// Варианты колонками, как у bash: каталоги — синим со `/`.
fn list_candidates(found: &complete::Completion) {
    sprintln!();
    let names: alloc::vec::Vec<String> = found
        .candidates
        .iter()
        .map(|(text, dir)| {
            let name = text.rsplit('/').find(|part| !part.is_empty()).unwrap_or(text);
            if *dir { alloc::format!("{name}/") } else { String::from(name) }
        })
        .collect();
    let widest = names.iter().map(|name| name.chars().count()).max().unwrap_or(1) + 2;
    let per_row = (shell_cols().max(40) / widest).max(1);
    for (index, name) in names.iter().enumerate() {
        let pad = widest - name.chars().count();
        if name.ends_with('/') {
            sprint!("\x1b[94m{name}\x1b[0m{:pad$}", "");
        } else {
            sprint!("{name}{:pad$}", "");
        }
        if (index + 1) % per_row == 0 || index + 1 == names.len() {
            sprintln!();
        }
    }
}

/// Поиск по истории (Ctrl+R), как `reverse-i-search` в bash.
struct Search {
    query: String,
    /// Искать старше этой команды.
    index: usize,
    found: Option<usize>,
    /// Строка до поиска — вернётся по Esc.
    saved: String,
}

/// Чем кончилась клавиша в поиске.
enum SearchEnd {
    Continue,
    /// Поиск окончен, найденное — в строке для правки.
    Edit,
    /// Поиск окончен, Enter — выполнить (его разберёт главный цикл).
    Run,
}

/// Перерисовать строку поиска: `(поиск 'запрос'): найденное`.
fn draw_search(state: &Search, editor: &mut LineEditor) {
    editor.to_prompt_start(&mut Out);
    let label = alloc::format!("(поиск '{}'): ", state.query);
    sprint!("\x1b[J\x1b[93m{label}\x1b[0m");
    let width = label.chars().count();
    editor.reprint(width, shell_cols(), &mut Out);
}

fn search_key(state: &mut Search, event: KeyEvent, editor: &mut LineEditor, history: &history::History) -> SearchEnd {
    let ch = event.to_char();
    match (event.code, ch) {
        (KeyCode::Enter | KeyCode::KeypadEnter, _) => {
            finish_search(editor);
            return SearchEnd::Run;
        }
        (KeyCode::Escape, _) | (_, Some('\u{7}')) => {
            let saved = core::mem::take(&mut state.saved);
            editor.clear();
            editor.preload(saved.as_bytes());
            finish_search(editor);
            return SearchEnd::Edit;
        }
        (KeyCode::Backspace, _) => {
            state.query.pop();
            state.index = history.len();
        }
        (_, Some('\u{12}')) => {
            // Следующая, ещё старше.
            if let Some(found) = state.found {
                state.index = found;
            }
        }
        (_, Some(ch)) if (ch as u32) >= 0x20 => {
            state.query.push(ch);
            state.index = history.len();
        }
        // Стрелки и прочее — выйти в правку с найденным.
        (KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End | KeyCode::Up | KeyCode::Down, _) => {
            finish_search(editor);
            return SearchEnd::Edit;
        }
        _ => return SearchEnd::Continue,
    }
    let found = history.search(&state.query, state.index);
    state.found = found.map(|(index, _)| index);
    let text = found.map_or_else(String::new, |(_, line)| String::from(line));
    editor.clear();
    editor.preload(text.as_bytes());
    draw_search(state, editor);
    SearchEnd::Continue
}

/// Вернуть обычное приглашение с найденным в строке.
fn finish_search(editor: &mut LineEditor) {
    editor.to_prompt_start(&mut Out);
    sprint!("\x1b[J");
    show_prompt(editor);
}

/// Обновить панель задач.
///
/// Окно состояния отсюда ушло. С фазы 47b счётчики показывает программа
/// `/bin/sysmon`: она спрашивает их системным вызовом и рисует сама, а оболочке
/// больше нечего ей рассказывать. Осталось то, что принадлежит столу, — часы и
/// память на панели; заводить им отдельный источник времени значило бы рисовать
/// из обработчика прерывания.
fn update_status() {
    if !ui::is_active() {
        return;
    }
    ui::tick();
}


/// Путь, который набрал человек: `C:\etc` здесь означает `/etc`.
///
/// `None` — путь назвал том, которого в этой системе нет; об этом уже сказано, и
/// команде делать нечего.
///
/// # Почему перевод здесь, а не в разборе пути
///
/// Потому что переводить можно только то, что набрал человек. Всё остальное —
/// путь, который система сложила сама (`/mnt/` + аргумент), имя в журнале, имя
/// в сообщении об ошибке — обязано работать с настоящими именами: иначе два
/// написания одного пути разойдутся, и отличить их будет не по чему. Оболочка —
/// ровно та граница, за которой начинается набранное человеком.
///
/// Возвращается `String`, а не `Cow`: юниксовый путь тут копируется зря, но
/// команда оболочки и так печатает его в строку, а `Cow` в сигнатуре стоил бы
/// времени жизни у каждого места вызова.
fn human_path(argument: &str) -> Option<String> {
    // `~` — дом, относительный путь — от текущего каталога (терминал T4).
    let home = ui::context::home_dir();
    let expanded = if argument == "~" {
        home
    } else if let Some(rest) = argument.strip_prefix("~/") {
        alloc::format!("{home}/{rest}")
    } else if !argument.starts_with('/') && !argument.contains(':') && !argument.contains('\\') {
        alloc::format!("{}/{argument}", cwd())
    } else {
        String::from(argument)
    };
    let argument = normalize(&expanded);
    let argument = argument.as_str();
    match sysconf::winpath::accept(argument) {
        sysconf::winpath::Accepted::AsIs(path) => Some(String::from(path)),
        sysconf::winpath::Accepted::Translated(path) => Some(path),
        sysconf::winpath::Accepted::NoSuchDrive(letter) => {
            sprintln!(
                "  there is no drive {letter}: in this system. \
                 It has a single root, and it is {}:",
                sysconf::winpath::DRIVE
            );
            None
        }
    }
}

/// Свернуть `.` и `..` в абсолютном пути.
fn normalize(path: &str) -> String {
    if !path.starts_with('/') {
        return String::from(path);
    }
    let mut parts: alloc::vec::Vec<&str> = alloc::vec::Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let mut out = String::new();
    for part in parts {
        out.push('/');
        out.push_str(part);
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

/// `cd [каталог]`: без аргумента — домой.
fn change_dir(argument: &str) {
    let target = if argument.is_empty() { Some(ui::context::home_dir()) } else { human_path(argument) };
    let Some(target) = target else {
        return;
    };
    match fs::resolve_as(user::session::credentials(), &target, Access::SEARCH) {
        Some(Ok(node)) if node.metadata().kind == NodeKind::Directory => *CWD[sched::session()].lock() = target,
        Some(Ok(_)) => sprintln!("  cd: {argument}: not a directory"),
        Some(Err(err)) => sprintln!("  cd: {argument}: {err}"),
        None => sprintln!("  cd: {argument}: no such directory"),
    }
}

/// Выполнить команду. Возвращает `true`, если сеанс пора закончить.
fn run_command(line: &str) -> bool {
    let done = run_builtin(line);
    // Команда человека — как правка родной программы (фаза 74): написанное
    // ею на диске сразу, а не через пять секунд. Чистый том это не трогает.
    crate::fs::writeback_all();
    done
}

fn run_builtin(line: &str) -> bool {
    let line = line.trim();
    let (command, argument) = match line.split_once(' ') {
        Some((command, rest)) => (command, rest.trim()),
        None => (line, ""),
    };

    // `VAR=значение программа …` — окружение для одного запуска (10.12).
    if is_assignment(command) {
        run_program(line);
        return false;
    }

    match command {
        "" => {}
        "cd" => change_dir(argument),
        "pwd" => sprintln!("{}", cwd()),
        "history" => show_history(),
        "help" => help(),
        "uptime" => sprintln!("  {} ms, {} timer ticks", time::uptime_ms(), irq::ticks()),
        // Версия и номер сборки (20.11): «Сведения о системе» спрашивают её
        // через SYS_KERNEL_COMMAND — эта команда разрешена и не root.
        "version" => sprintln!("FossAi {} {}", crate::version_text(), crate::arch::ARCH_NAME),
        // Hardware profile for bug reports (29.11, `/bin/bugreport`): board,
        // firmware, processor, memory modules, monitors - no serial numbers.
        "hwprofile" => {
            for line in crate::hwprofile::text().lines() {
                sprintln!("{line}");
            }
        }
        // Machine identity for the report id (06.12): root only (the syscall
        // whitelist does not list it), the caller hashes it and sends no line.
        "hwident" => {
            for line in crate::hwprofile::identity_text().lines() {
                sprintln!("{line}");
            }
        }
        "date" => date(),
        // `free` — привычное имя из Unix, и под ним команда стоит на быстрой
        // кнопке экранной клавиатуры телефона.
        "mem" | "free" => {
            // `mem drop` (18.12) - like Linux `drop_caches`: the pages of
            // files only the page cache holds go back first, then the same
            // report. Without it «frames used» before and after a big
            // `mmap` differ by the cache (`filemap-big`), not by a leak.
            if argument.trim() == "drop" {
                let freed = mm::pagecache::shrink(usize::MAX);
                sprintln!("  cache    {freed} page(s) dropped");
            }
            memory();
        }
        "input" => {
            let stats = input::stats();
            sprintln!(
                "  events   {} posted, {} dropped, {} queued; modifiers {:?}",
                stats.posted,
                stats.dropped,
                stats.queued,
                input::modifiers()
            );
            // Вторая строка отвечает на другой вопрос: сколько ввода дошло до
            // **программ**. Событие, доехавшее до ядра, и байт, прочитанный
            // третьим кольцом, — разные утверждения, и различать их нужно ровно
            // тогда, когда программа «не видит клавиатуру».
            // Третья строка — про то, что до ядра **не** дошло. Приёмник UART
            // теряет байт, когда тот приходит в полное FIFO, и потерянный байт
            // ввода снаружи выглядит как «система не приняла команду»: эхо
            // обрывается на середине, ответа нет. Без этого счётчика такое
            // неотличимо от ошибки в разборе или в оболочке — на выяснение
            // ушло три полных прогона стенда.
            sprintln!("  serial   {} byte(s) lost to receiver overrun", input::ascii::overruns());
            // Следующие две строки — про то, чем предыдущая держится у нуля.
            // Пока ядро печатает, оно вычитывает приёмник само, байт за байтом;
            // эти байты и есть «спасённые». Вторая строка — сколько из них не
            // влезло в кольцо: потеря уже наша, не аппаратная, и чинится она
            // размером кольца, а не порогом FIFO. Одним числом их не сложить —
            // по сумме нельзя решить, что чинить; и строки две, а не одна, чтобы
            // каждое число проверялось стендом по своему началу строки.
            let (rescued, spilled) = input::ascii::rescued();
            sprintln!("  rescued  {rescued} byte(s) taken from the receiver while printing");
            sprintln!("  spilled  {spilled} byte(s) lost because the rescue ring was full");
            // И строка про причину, а не про следствие: сколько длилась самая
            // долгая печать с запрещёнными прерываниями. Это и есть промежуток,
            // в который приёмник переполняется, — а заодно и тот, в который не
            // идут часы и не работает вытеснение. Дефект открытый; строка стоит
            // здесь, чтобы его не потеряли.
            let (longest, at) = crate::print::longest_silence();
            let hz = crate::arch::monotonic::frequency();
            let us = if hz == 0 { 0 } else { longest * 1_000_000 / hz };
            sprintln!(
                "  deafest  {us} us, the longest print with interrupts disabled (at tick {at})"
            );
            sprintln!(
                "  terminal {} mode, {} byte(s) read by programs, {} dropped, foreground {}",
                if tty::is_raw() { "raw" } else { "line" },
                tty::read_bytes(),
                tty::dropped(),
                match tty::foreground() {
                    Some(id) => alloc::format!("{id}"),
                    None => alloc::string::String::from("none"),
                }
            );
        }
        "usb" => usb_command(argument),
        "dmesg" => kernel_log(argument),
        // System sounds (29.11, `ui::sounds`): on/off as in «Параметрах»,
        // or play one now.
        "syssound" => {
            use crate::ui::sounds::{self, Cue};
            match argument {
                "on" | "off" => match sounds::set_enabled(argument == "on") {
                    Ok(said) | Err(said) => sprintln!("  syssound: {said}"),
                },
                "boot" => sounds::play(Cue::Boot),
                "folder" => sounds::play(Cue::Folder),
                "volume" => sounds::play(Cue::Volume),
                "shutdown" => sounds::play(Cue::Shutdown),
                _ => sprintln!("  syssound on|off|boot|folder|volume|shutdown (now {})", if sounds::enabled() { "on" } else { "off" }),
            }
        }
        "lastpanic" => last_panic(argument),
        // Нарочная паника: иначе путь снимка проверить нечем. Слово `now`
        // обязательно — опечатка в `pa<Tab>` не должна ронять машину.
        "panic" if argument == "now" => {
            // Строка в журнал ядра, а не в окно оболочки: снимок — это хвост
            // журнала, и по ней видно, что в нём не одно сообщение паники.
            crate::kprintln!("  shell       : stopping the machine on request");
            panic!("requested from the shell")
        }
        "panic" => sprintln!("  panic: type `panic now` to stop this machine on purpose"),
        "pci" => {
            for line in crate::devices::census_text().lines() {
                sprintln!("  {line}");
            }
        }
        // `devices fake vvvv:dddd[/ssss:ssss]` (03.12, harness; the subsystem
        // since 21.12): a driverless device in the census for `drvd`, nothing
        // behind it.
        "devices" => {
            let pair = |text: &str| {
                let (vendor, device) = text.split_once(':')?;
                Some((u16::from_str_radix(vendor, 16).ok()?, u16::from_str_radix(device, 16).ok()?))
            };
            match argument.strip_prefix("fake ").map(str::trim) {
                Some(text) => {
                    let (id, subsystem) = match text.split_once('/') {
                        Some((id, subsystem)) => (id, Some(pair(subsystem))),
                        None => (text, None),
                    };
                    match (pair(id), subsystem) {
                        (Some((vendor, device)), None) => crate::devices::add_fake(vendor, device, None),
                        (Some((vendor, device)), Some(Some(subsystem))) => {
                            crate::devices::add_fake(vendor, device, Some(subsystem));
                        }
                        _ => sprintln!("  devices fake vvvv:dddd[/ssss:ssss] (hex)"),
                    }
                }
                None => sprintln!("  devices fake vvvv:dddd[/ssss:ssss] - a driverless device in the census (for the harness)"),
            }
        }
        // Intel Wi-Fi (03.12): status, scan.
        "iwlwifi" => {
            for line in crate::net::iwlwifi::shell(argument) {
                sprintln!("  {line}");
            }
        }
        // Qualcomm WCN7850 Wi-Fi (03.12): status, start, diag.
        "ath12k" => {
            for line in crate::net::ath12k::shell(argument) {
                sprintln!("  {line}");
            }
        }
        "ui" => ui_status(argument),
        "tasks" => tasks(),
        "gpu" => gpu(argument),
        "amd" => amd(argument),
        "outputs" => outputs(argument),
        #[cfg(target_arch = "x86_64")]
        "lxstat" => linux_stat(argument),
        // Вызовы программ Linux и (N4) родных программ — на обеих архитектурах.
        "lxtrace" => {
            crate::user::trace::set(argument);
            sprintln!("  lxtrace: {}", if argument.is_empty() || argument == "off" { "off" } else { argument });
        }
        // System clipboard (24.11): `clip` - show it, `clip set TEXT`,
        // `clip files PATH...` (copied files), `clip cut PATH...`.
        "clip" => clip_command(argument),
        // 28.11, «Ножницы»: the overlay and PrtScr from the console (the stand).
        "snip" => sprintln!("  {}", crate::ui::snip::shell(argument)),
        // Settings store (24.11): `reg get|set|rm|list|path`.
        "reg" => {
            for line in crate::config::registry::shell_command(argument) {
                sprintln!("{line}");
            }
        }
        // Запросы и события сервера Wayland — в серийную линию (`on`/`off`).
        #[cfg(target_arch = "x86_64")]
        "wltrace" => {
            let on = argument == "on";
            crate::linux::wayland::set_trace(on);
            sprintln!("  wltrace: {}", if on { "on" } else { "off" });
        }
        // `/dev/ntsync` для Wine (16.11.2026): `off` прячет устройство
        // (`ENOENT`), и следующий запуск Wine/Proton уйдёт на fsync; уже
        // открытые устройства работают дальше.
        #[cfg(target_arch = "x86_64")]
        "ntsync" => {
            match argument.trim() {
                "on" => crate::linux::ntsync::set_enabled(true),
                "off" => crate::linux::ntsync::set_enabled(false),
                "" => {}
                _ => sprintln!("  ntsync: usage `ntsync [on|off]`"),
            }
            sprintln!(
                "  ntsync: /dev/ntsync {} (boot default {})",
                if crate::linux::ntsync::enabled() { "on" } else { "off" },
                if crate::linux::ntsync::DEFAULT_ENABLED { "on" } else { "off" }
            );
        }
        // Узел DRM для Mesa NVK (18.11.2026): `nvk soft on` — программная
        // видеокарта SoftGpu (QEMU, пробы), `nvk hw on` — показать узел
        // настоящей карты (по умолчанию скрыт, пока NVK на ней не работает),
        // `nvk trace on` — каждый ioctl в журнал.
        #[cfg(target_arch = "x86_64")]
        "nvk" => {
            let mut words = argument.split_whitespace();
            match (words.next(), words.next()) {
                (Some("soft"), Some(on @ ("on" | "off"))) => {
                    if !crate::linux::drm::set_soft(on == "on") {
                        sprintln!("  nvk: SoftGpu is not available");
                    }
                }
                (Some("hw"), Some(on @ ("on" | "off"))) => crate::linux::drm::set_hw(on == "on"),
                (Some("trace"), Some(on @ ("on" | "off"))) => crate::linux::drm::set_trace(on == "on"),
                (Some("local"), Some(at @ ("vram" | "sys"))) => crate::linux::drm::set_local_in_vram(at == "vram"),
                (None, None) => {}
                _ => sprintln!("  nvk: usage `nvk [soft|hw|trace on|off]`, `nvk local vram|sys`"),
            }
            sprintln!("  nvk: local memory in {}", if crate::linux::drm::local_in_vram() { "VRAM (not shared buffers)" } else { "system RAM" });
            let (real, soft) = crate::linux::drm::backend_state();
            sprintln!(
                "  nvk: /dev/dri/renderD128 {} (real backend {}, hw {}, soft {}, trace {})",
                if crate::linux::drm::node_visible() { "present" } else { "absent" },
                if real { "registered" } else { "none" },
                if crate::linux::drm::hw() { "on" } else { "off" },
                if soft { "on" } else { "off" },
                if crate::linux::drm::trace() { "on" } else { "off" }
            );
        }
        // Узел DRM для Mesa RADV (22.11.2026): `amdnode soft on` — программный
        // узел AMD (QEMU, пробы `amdprobe`); пока он включён, `renderD128` его.
        #[cfg(target_arch = "x86_64")]
        "amdnode" => {
            let mut words = argument.split_whitespace();
            match (words.next(), words.next()) {
                (Some("soft"), Some(on @ ("on" | "off"))) => crate::linux::drm::amdgpu::set_soft(on == "on"),
                (Some("hw"), Some(on @ ("on" | "off"))) => {
                    for line in crate::linux::drm::amdgpu::set_hw(on == "on") {
                        sprintln!("  amdnode: {line}");
                    }
                }
                (None, None) => {}
                _ => sprintln!("  amdnode: usage `amdnode soft|hw on|off`"),
            }
            sprintln!(
                "  amdnode: /dev/dri/renderD128 {} ({})",
                if crate::linux::drm::node_visible() { "present" } else { "absent" },
                crate::linux::drm::amdgpu::status()
            );
        }
        // Способ `memcpy`/`memset` ядра (19.11.2026): без аргумента — замер
        // всех и выбор лучшего, с именем — задать руками для сравнения.
        "copybench" => match argument.trim() {
            "" | "auto" => {
                crate::mm::copy::force(None);
                crate::user::shm::bench_frame();
            }
            name => match crate::mm::copy::parse(name) {
                Some(method) => crate::mm::copy::force(Some(method)),
                None => sprintln!("  copybench: usage `copybench [auto|rep-q|rep-b|words|sse]`"),
            },
        },
        // Отчёт `perf-diag` в журнал раз в 30 с, пока работают программы
        // Linux (P1, 18.11.2026); `now` — напечатать накопленное сразу.
        #[cfg(target_arch = "x86_64")]
        "perfdiag" => {
            match argument.trim() {
                "on" => crate::linux::perfdiag::set_enabled(true),
                "off" => crate::linux::perfdiag::set_enabled(false),
                "now" => crate::linux::perfdiag::request_now(),
                "" => {}
                _ => sprintln!("  perfdiag: usage `perfdiag [on|off|now]`"),
            }
            sprintln!("  perfdiag: {}", crate::linux::perfdiag::status());
        }
        // Темп ответов на `wl_surface.frame` (P8) и `ping` клиентам Wayland
        // (P4), RWX поверх разделяемой памяти (P5) — включаемы для сравнения.
        #[cfg(target_arch = "x86_64")]
        // Адресный сброс TLB и непрозрачные строки подповерхностей (19.11) —
        // тоже: `off` — как до них, для сравнения на одном образе.
        // `wlpace on|auto|off|unlimited|<Гц>` (D4, 20.11): темп по монитору.
        "wlpace" => sprintln!("{}", crate::linux::wayland::pace_command(argument)),
        // G3 (21.11): `wldirect on|off` - fullscreen window straight to the
        // screen (no compose), for A/B.
        "wldirect" => sprintln!("{}", crate::ui::direct_command(argument)),
        #[cfg(target_arch = "x86_64")]
        "wlping" | "lxshrwx" | "lxcfr" | "tlbtarget" | "wlopaque" | "wlzerocopy" | "lxirq" | "yieldfast" | "mprotlazy" | "fileio" => {
            use core::sync::atomic::Ordering::Relaxed;
            let on = match argument.trim() {
                "on" => Some(true),
                "off" => Some(false),
                _ => None,
            };
            if let Some(on) = on {
                match command {
                    // hw-log14: Linux calls with interrupts on; `off` - as before (A/B).
                    "lxirq" => crate::arch::interrupts::LINUX_SYSCALL_IRQS.store(on, Relaxed),
                    "yieldfast" => crate::sched::FAST_YIELD.store(on, Relaxed),
                    "mprotlazy" => crate::user::LAZY_WIDEN.store(on, Relaxed),
                    // File read/write/open outside the process lock; `off` - under it.
                    "fileio" => crate::user::files::UNLOCKED_IO.store(on, Relaxed),
                    "wlzerocopy" => crate::linux::wayland::ZERO_COPY.store(on, Relaxed),
                    "wlping" => crate::linux::wayland::set_ping(on),
                    "lxcfr" => crate::linux::COPY_FILE_RANGE_ON.store(on, Relaxed),
                    "tlbtarget" => crate::arch::smp::FLUSH_TARGETED.store(on, Relaxed),
                    "wlopaque" => crate::linux::wayland::OPAQUE_ROWS.store(on, Relaxed),
                    _ => crate::user::set_shared_rwx(on),
                }
            }
            let now = match command {
                "lxirq" => crate::arch::interrupts::LINUX_SYSCALL_IRQS.load(Relaxed),
                "yieldfast" => crate::sched::FAST_YIELD.load(Relaxed),
                "mprotlazy" => crate::user::LAZY_WIDEN.load(Relaxed),
                "fileio" => crate::user::files::UNLOCKED_IO.load(Relaxed),
                "wlzerocopy" => crate::linux::wayland::ZERO_COPY.load(Relaxed),
                "wlping" => crate::linux::wayland::ping(),
                "lxcfr" => crate::linux::COPY_FILE_RANGE_ON.load(Relaxed),
                "tlbtarget" => crate::arch::smp::FLUSH_TARGETED.load(Relaxed),
                "wlopaque" => crate::linux::wayland::OPAQUE_ROWS.load(Relaxed),
                _ => crate::user::shared_rwx(),
            };
            sprintln!("  {command}: {}", if now { "on" } else { "off" });
        }
        // HWCAP2_FSGSBASE новым программам (20.11): `off` — Wine снова ставит
        // базы FS/GS через `arch_prctl` (сравнение в одной загрузке).
        "fsgsbase" => {
            match argument.trim() {
                "on" => _ = crate::arch::fsgsbase_advertised(Some(true)),
                "off" => _ = crate::arch::fsgsbase_advertised(Some(false)),
                "" => {}
                _ => sprintln!("  fsgsbase: usage `fsgsbase [on|off]`"),
            }
            sprintln!(
                "  fsgsbase: cpu {}, advertised to new programs {}",
                if crate::arch::fsgsbase() { "on" } else { "off (no CPUID.7 EBX bit 0)" },
                if crate::arch::hwcap2() & 2 != 0 { "yes" } else { "no" }
            );
        }
        // Ожидание пинка холостым процессором до `hlt` (20.11), мкс.
        "idlepoll" => {
            match argument.trim() {
                "" => {}
                "off" => crate::sched::set_idle_poll_us(0),
                value => match value.parse::<u64>() {
                    Ok(us) => crate::sched::set_idle_poll_us(us),
                    Err(_) => sprintln!("  idlepoll: usage `idlepoll [MICROSECONDS|off]`"),
                },
            }
            sprintln!("  idlepoll: {} us", crate::sched::idle_poll_us());
        }
        // DRM fence waits poll the GPU this long before 1 ms sleeps (hw-log14), us.
        #[cfg(target_arch = "x86_64")]
        "fencespin" => {
            use core::sync::atomic::Ordering::Relaxed;
            match argument.trim() {
                "" => {}
                "off" => crate::linux::drm::FENCE_SPIN_US.store(0, Relaxed),
                value => match value.parse::<u64>() {
                    Ok(us) => crate::linux::drm::FENCE_SPIN_US.store(us.min(5_000), Relaxed),
                    Err(_) => sprintln!("  fencespin: usage `fencespin [MICROSECONDS|off]`"),
                },
            }
            sprintln!("  fencespin: {} us", crate::linux::drm::FENCE_SPIN_US.load(Relaxed));
        }
        // hw-log15: first fine sleep step of a fence wait after the poll, us
        // (doubles up to 4x); 0/off - 1 ms tick sleeps as before.
        #[cfg(target_arch = "x86_64")]
        "fencestep" => {
            use core::sync::atomic::Ordering::Relaxed;
            match argument.trim() {
                "" => {}
                "off" => crate::linux::drm::FENCE_STEP_US.store(0, Relaxed),
                value => match value.parse::<u64>() {
                    Ok(us) => crate::linux::drm::FENCE_STEP_US.store(us.min(1_000), Relaxed),
                    Err(_) => sprintln!("  fencestep: usage `fencestep [MICROSECONDS|off]`"),
                },
            }
            sprintln!("  fencestep: {} us", crate::linux::drm::FENCE_STEP_US.load(Relaxed));
        }
        // hw-log17: the GPU fence interrupt (nonstall -> wakes fence waiters);
        // `off` - fence waits poll in fine steps as before.
        "fenceirq" => sprintln!("  {}", crate::display::nvidia_rm_intr::command(argument)),
        // hw-log17: desktop frame gaps / long desktop holds > 50 ms in the log.
        "framegap" => {
            match argument.trim() {
                "on" => crate::ui::framegap::set_enabled(true),
                "off" => crate::ui::framegap::set_enabled(false),
                _ => {}
            }
            let (gaps, holds, worst) = crate::ui::framegap::stats();
            sprintln!(
                "  framegap: {}, {gaps} gap(s) and {holds} long hold(s) since boot, worst gap {} ms",
                if crate::ui::framegap::enabled() { "on" } else { "off" },
                worst / 1_000_000
            );
        }
        // hw-log15: a Linux thread spinning on sched_yield naps N us (0 - off).
        #[cfg(target_arch = "x86_64")]
        "yieldnap" => {
            use core::sync::atomic::Ordering::Relaxed;
            match argument.trim() {
                "" => {}
                "off" => crate::linux::thread::YIELD_NAP_US.store(0, Relaxed),
                value => match value.parse::<u64>() {
                    Ok(us) => crate::linux::thread::YIELD_NAP_US.store(us.min(1_000), Relaxed),
                    Err(_) => sprintln!("  yieldnap: usage `yieldnap [MICROSECONDS|off]`"),
                },
            }
            sprintln!(
                "  yieldnap: {} us, {} naps since boot",
                crate::linux::thread::YIELD_NAP_US.load(Relaxed),
                crate::linux::thread::YIELD_NAPS.load(Relaxed)
            );
        }
        // hw-log15: how late sleeps and fence waits end - fine (hrsleep)
        // against the tick way, in one boot (scenario `hrsleep`).
        #[cfg(target_arch = "x86_64")]
        "hrbench" => {
            for us in [100u64, 400, 1000] {
                let (fine_avg, fine_worst) = crate::sched::hrsleep::sleep_bench(us, 100, true);
                let (tick_avg, tick_worst) = crate::sched::hrsleep::sleep_bench(us, 100, false);
                sprintln!(
                    "  hrbench: sleep {us} us: fine {fine_avg} us avg ({fine_worst} worst), tick {tick_avg} us avg ({tick_worst} worst)"
                );
            }
            let step = crate::linux::drm::FENCE_STEP_US.load(core::sync::atomic::Ordering::Relaxed).max(1);
            for us in [300u64, 700, 1500] {
                let (fine_avg, fine_worst) = crate::linux::drm::fence_bench(us, 100, step);
                let (tick_avg, tick_worst) = crate::linux::drm::fence_bench(us, 100, 0);
                sprintln!(
                    "  hrbench: fence signalled after {us} us: fine steps {fine_avg} us avg ({fine_worst} worst), tick sleeps {tick_avg} us avg ({tick_worst} worst)"
                );
            }
            let (sleeps, by_deadline, by_event, shots, shot_irqs, late) = crate::sched::hrsleep::stats();
            sprintln!(
                "  hrbench: done; hrsleep {sleeps} sleeps, {by_deadline} by deadline ({} us late avg), {by_event} by event, {shots} one-shots, {shot_irqs} fired",
                late / 1000
            );
        }
        // hw-log15: sub-tick sleeps (one-shot APIC timer) for fence waits,
        // short nanosleeps and USB disk waits; off - tick sleeps as before.
        "hrsleep" => {
            match argument.trim() {
                "" => {}
                "on" => crate::sched::hrsleep::set_enabled(true),
                "off" => crate::sched::hrsleep::set_enabled(false),
                _ => sprintln!("  hrsleep: usage `hrsleep [on|off]`"),
            }
            let (sleeps, by_deadline, by_event, shots, shot_irqs, late) = crate::sched::hrsleep::stats();
            sprintln!(
                "  hrsleep: {}; {sleeps} sleeps, {by_deadline} ended by deadline ({} us late on average), {by_event} by an event; {shots} one-shots armed, {shot_irqs} fired",
                if crate::sched::hrsleep::enabled() { "on" } else { "off" },
                late / 1000
            );
        }
        // Ожидание занятого мьютекса ядра в цикле до сна (20.11), мкс.
        "mutexspin" => {
            use core::sync::atomic::Ordering::Relaxed;
            match argument.trim() {
                "" => {}
                "off" => crate::sync::MUTEX_SPIN_NS.store(0, Relaxed),
                value => match value.parse::<u64>() {
                    Ok(us) => crate::sync::MUTEX_SPIN_NS.store(us.min(1000) * 1000, Relaxed),
                    Err(_) => sprintln!("  mutexspin: usage `mutexspin [MICROSECONDS|off]`"),
                },
            }
            sprintln!(
                "  mutexspin: {} us, {} lock(s) taken while spinning",
                crate::sync::MUTEX_SPIN_NS.load(Relaxed) / 1000,
                crate::sync::MUTEX_SPIN_WINS.load(Relaxed)
            );
        }
        // Пинок простаивающих процессоров при пробуждении (P9, 18.11.2026).
        "schedkick" => {
            match argument.trim() {
                "on" => crate::sched::set_kicks(true),
                "off" => crate::sched::set_kicks(false),
                "" => {}
                _ => sprintln!("  schedkick: usage `schedkick [on|off]`"),
            }
            sprintln!("  schedkick: {}", if crate::sched::kicks() { "on" } else { "off" });
        }
        // Ready queues per CPU with work stealing, or the one global queue
        // under the scheduler lock (22.11.2026, A/B in one boot).
        "schedq" => {
            match argument.trim() {
                "percpu" => crate::sched::set_percpu(true),
                "global" => crate::sched::set_percpu(false),
                "" => {}
                _ => sprintln!("  schedq: usage `schedq [percpu|global]`"),
            }
            let (on, local, stolen, lost, locked) = crate::sched::percpu_stats();
            sprintln!(
                "  schedq: {} (per-cpu picks: {local} own queue, {stolen} elsewhere, {lost} lost claims, {locked} with the global lock)",
                if on { "percpu" } else { "global" }
            );
        }
        // Task priorities (25.11.2026, `sched/prio.rs`): nice by weight and
        // the foreground boost; `prio` alone - the CPU share by nice since
        // the last look.
        "prio" => {
            let mut words = argument.split_whitespace();
            match (words.next(), words.next(), words.next()) {
                (Some("on"), None, _) => crate::sched::prio::set_enabled(true),
                (Some("off"), None, _) => crate::sched::prio::set_enabled(false),
                (Some("rr"), None, _) => crate::sched::prio::set_round_robin(),
                (Some("fg"), Some("on"), None) => crate::sched::prio::set_fg_enabled(true),
                (Some("fg"), Some("off"), None) => crate::sched::prio::set_fg_enabled(false),
                (Some("reset"), None, _) => {
                    let _ = crate::sched::prio::take_shares();
                }
                // `prio set <task id> <nice>` - every thread of its program.
                (Some("set"), Some(id), Some(nice)) => match (id.parse::<u32>(), nice.parse::<i32>()) {
                    (Ok(id), Ok(nice)) => match crate::sched::prio::set_process_nice(id, nice) {
                        Ok(count) => sprintln!("  prio: #{id}: nice {nice} for {count} thread(s)"),
                        Err(err) => sprintln!("  prio: #{id}: {err}"),
                    },
                    _ => sprintln!("  prio: usage `prio set <task id> <nice -20..19>`"),
                },
                (None, ..) => {}
                _ => sprintln!("  prio: usage `prio [on|off|rr|reset|fg on|fg off|set <task id> <nice>]`"),
            }
            sprintln!("  prio: {}", crate::sched::prio::diag_line());
        }
        // Право `jit` проверочным программам Linux из `/compat/linux/bin`
        // (P5, 18.11.2026): там нет пакета, который назвал бы его, а проба
        // `rwxprobe` проверяет именно память «на запись и исполнение».
        #[cfg(target_arch = "x86_64")]
        "lxjit" => {
            match argument.trim() {
                "on" => crate::user::set_probe_jit(true),
                "off" => crate::user::set_probe_jit(false),
                "" => {}
                _ => sprintln!("  lxjit: usage `lxjit [on|off]`"),
            }
            sprintln!("  lxjit: /compat/linux/bin programs {} the jit right", if crate::user::probe_jit() { "have" } else { "do not have" });
        }
        "irq" => interrupt_wakes(argument),
        "beep" => beep(argument),
        "mic" => mic(argument),
        // 21.12: `term glyphs` - the symbols of TUI agents drawn in the
        // terminal and which of them have no glyph; `term wide` - double
        // cells of wide characters.
        "term" => term_command(argument),
        "clear" => {
            ui::clear_shell();
            if !ui::is_active() {
                sprintln!("  (no window to clear; output goes to the serial console)");
            }
        }
        // 14.12: `ls -l` (also `-la`, `-al`, `-a`) - a long listing in the
        // Unix form; before, `-l` was taken for a name.
        "ls" => {
            let (flags, rest) = split_flags(argument);
            if let Some(bad) = flags.chars().find(|flag| !matches!(flag, 'l' | 'a' | 'h')) {
                sprintln!("  ls: unknown option -{bad} (known: -l, -a, -h)");
                return false;
            }
            // 21.12: several paths, as coreutils (`ls -l /a /b` was one
            // path «/a /b»); a directory among several gets its name above.
            let names = if rest.is_empty() { alloc::vec![String::from(".")] } else { path_names(rest) };
            let many = names.len() > 1;
            for name in &names {
                let Some(path) = human_path(name) else {
                    continue;
                };
                let directory = matches!(fs::resolve_as(user::session::credentials(), &path, Access::NONE), Some(Ok(node)) if node.metadata().kind == NodeKind::Directory);
                if many && directory {
                    sprintln!("  {name}:");
                }
                if flags.contains('l') {
                    list_long(&path);
                } else {
                    list(&path);
                }
            }
        }
        "stat" => {
            if argument.is_empty() {
                sprintln!("  usage: stat <path>...");
            }
            for name in path_names(argument) {
                if let Some(path) = human_path(&name) {
                    stat(&path);
                }
            }
        }
        // `sum <путь>` — длина и CRC-32 файла (20.11: сверка файлов exFAT-диска
        // со стендом); `cp <откуда> <куда>` — копия файла (пути без пробелов).
        "sum" => {
            if argument.is_empty() {
                sprintln!("  usage: sum <path>");
            } else if let Some(path) = human_path(argument) {
                checksum(&path);
            }
        }
        "fsbench" => {
            if argument.is_empty() {
                sprintln!("  usage: fsbench <file>");
            } else if let Some(path) = human_path(argument) {
                fsbench(&path);
            }
        }
        // `exfatcache on|off` (21.11) — быстрый путь exFAT (кэш блоков, чтение
        // мимо замка тома, кэш каталогов); `off` — как до 21.11, для замера.
        // hw-log15: read-ahead after a random miss on exFAT, KiB.
        "exfatra" => {
            use core::sync::atomic::Ordering::Relaxed;
            // hw-log17: `exfatra async KIB` - asynchronous read-ahead of
            // sequential readers (0 = off).
            match argument.trim().split_once(' ').map_or((argument.trim(), ""), |(a, b)| (a, b.trim())) {
                ("", _) => {}
                ("async", value) => match value.parse::<u64>() {
                    Ok(kib) => fs::exfatfs::READAHEAD_ASYNC.store(kib.min(64 * 1024) * 1024, Relaxed),
                    Err(_) => sprintln!("  exfatra: usage `exfatra async KIB`"),
                },
                (value, _) => match value.parse::<u64>() {
                    Ok(kib) => fs::exfatfs::READAHEAD_RANDOM.store(kib.min(1024) * 1024, Relaxed),
                    Err(_) => sprintln!("  exfatra: usage `exfatra [KIB]` or `exfatra async KIB`"),
                },
            }
            let (requests, bytes, waits, wait_ns) = fs::exfatfs::ahead_stats();
            sprintln!(
                "  exfatra: {} KiB, async {} KiB; {requests} async requests, {} KiB, {waits} waits ({} us each)",
                fs::exfatfs::READAHEAD_RANDOM.load(Relaxed) / 1024,
                fs::exfatfs::READAHEAD_ASYNC.load(Relaxed) / 1024,
                bytes / 1024,
                wait_ns / waits.max(1) / 1000
            );
        }
        // Gamepads (24.11.2026): the pads and their live state, `log on` -
        // every change into the journal, `fake ...` - a test pad.
        "gamepad" => {
            for line in crate::usb::gamepad::shell(argument) {
                sprintln!("{line}");
            }
        }
        // hw-log17: `usbwin KIB` caps a USB disk command (0 = the device's
        // whole window: 1 MiB on SuperSpeed); `usbwin big|small` - the
        // buffer of a disk plugged from now on (1 MiB or 128 KiB).
        "usbwin" => {
            use core::sync::atomic::Ordering::Relaxed;
            match argument.trim() {
                "" => {}
                "big" => crate::usb::xhci::STORAGE_BIG.store(true, Relaxed),
                "small" => crate::usb::xhci::STORAGE_BIG.store(false, Relaxed),
                value => match value.parse::<usize>() {
                    Ok(kib) => crate::usb::storage::WINDOW_CAP.store(kib.min(4096) * 1024, Relaxed),
                    Err(_) => sprintln!("  usbwin: usage `usbwin [KIB|big|small]`"),
                },
            }
            let (commands, ns) = crate::usb::xhci::storage_data_stats();
            sprintln!(
                "  usbwin: cap {} KiB (0 = whole window), new disks {}; {commands} commands, {} us each",
                crate::usb::storage::WINDOW_CAP.load(Relaxed) / 1024,
                if crate::usb::xhci::STORAGE_BIG.load(Relaxed) { "big" } else { "small" },
                ns / commands.max(1) / 1000
            );
        }
        // hw-log17 (tests): `usbslow FIXED_US MBPS` - a USB disk read command
        // lasts at least that long (a QEMU disk answers at once); `0 0` off.
        "usbslow" => {
            use core::sync::atomic::Ordering::Relaxed;
            let mut words = argument.split_whitespace().map(str::parse::<u64>);
            match (words.next(), words.next()) {
                (None, _) => {}
                (Some(Ok(fixed)), Some(Ok(rate))) => {
                    crate::usb::storage::SLOW_US.store(fixed.min(100_000), Relaxed);
                    crate::usb::storage::SLOW_MBPS.store(rate, Relaxed);
                }
                _ => sprintln!("  usbslow: usage `usbslow FIXED_US MBPS`"),
            }
            sprintln!(
                "  usbslow: {} us + {} MB/s per read command",
                crate::usb::storage::SLOW_US.load(Relaxed),
                crate::usb::storage::SLOW_MBPS.load(Relaxed)
            );
        }
        "seqbench" => {
            let mut words = argument.split_whitespace();
            match (words.next().and_then(human_path), words.next().map(str::parse::<u64>)) {
                (Some(path), None) => seqbench(&path, 0),
                (Some(path), Some(Ok(think))) => seqbench(&path, think),
                _ => sprintln!("  usage: seqbench <file> [think_us]"),
            }
        }
        // hw-log15: USB disk transfers wait for the xHCI interrupt (`irq`) or
        // poll and yield as before 22.11 (`poll`).
        "usbwait" => {
            use core::sync::atomic::Ordering::Relaxed;
            match argument.trim() {
                "" => {}
                "irq" => crate::usb::xhci::STORAGE_IRQ_WAIT.store(true, Relaxed),
                "poll" => crate::usb::xhci::STORAGE_IRQ_WAIT.store(false, Relaxed),
                _ => sprintln!("  usbwait: usage `usbwait [irq|poll]`"),
            }
            let (bulks, ns, bytes, sleeps) = crate::usb::xhci::storage_stats();
            sprintln!(
                "  usbwait: {}; {bulks} disk transfers, {} us each, {} KiB, {sleeps} sleeps for the interrupt",
                if crate::usb::xhci::STORAGE_IRQ_WAIT.load(Relaxed) { "irq" } else { "poll" },
                ns / bulks.max(1) / 1000,
                bytes / 1024
            );
        }
        "exfatcache" => match argument {
            "drop" => {
                let volumes = fs::exfatfs::drop_caches();
                sprintln!("  exfat: clean cache dropped on {volumes} volume(s)");
            }
            "on" | "off" => {
                fs::exfatfs::set_fast(argument == "on");
                sprintln!("  exfat: fast path {argument}");
            }
            _ => sprintln!("  exfat: fast path {} (usage: exfatcache on|off)", if fs::exfatfs::fast() { "on" } else { "off" }),
        },
        // 21.12: `cp a b`, `cp a b c dir/` (into a directory), paths in
        // quotes with spaces.
        "cp" => {
            let names = shell_words(argument);
            match names.split_last() {
                Some((to, from)) if !from.is_empty() => {
                    let Some(target) = human_path(to) else {
                        return false;
                    };
                    let into = matches!(fs::resolve_as(user::session::credentials(), &target, Access::NONE), Some(Ok(node)) if node.metadata().kind == NodeKind::Directory);
                    if from.len() > 1 && !into {
                        sprintln!("  cp: target '{to}' is not a directory");
                        return false;
                    }
                    for name in from {
                        let Some(source) = human_path(name) else {
                            continue;
                        };
                        let dest = if into {
                            alloc::format!("{}/{}", target.trim_end_matches('/'), source.rsplit('/').next().unwrap_or(&source))
                        } else {
                            target.clone()
                        };
                        copy(&source, &dest);
                    }
                }
                _ => sprintln!("  usage: cp <from>... <to>"),
            }
        }
        // `winapps` (21.11) — программы Windows, найденные в префиксах Wine
        // (то, что показывают «Пуск» и стол); `winapps assume-proton` —
        // считать пакет `proton` стоящим (стенд, живая система без `/opt`).
        "winapps" => {
            if argument == "assume-proton" {
                crate::ui::winapps::assume_proton();
                sprintln!("  winapps: proton assumed");
            }
            let apps = crate::ui::winapps::scan();
            for app in &apps {
                sprintln!(
                    "  winapps: '{}' {} -> {}{}{}{}",
                    app.caption,
                    app.file,
                    if app.target.is_empty() { "?" } else { &app.target },
                    if app.desktop { " [desktop]" } else { "" },
                    if app.uninstall { " [uninstall]" } else { "" },
                    if app.icon.is_empty() { "" } else { " [icon]" }
                );
            }
            sprintln!("  winapps: {} shortcut(s) in {} prefix(es)", apps.len(), crate::ui::winapps::prefixes().len());
        }
        // `openwith <путь>` (22.11) — что «Открыть с помощью» предложит для
        // файла: `d` выбрана, `f` подходит, `o` прочие (то же, что видят
        // «Файлы» и стол).
        "openwith" => {
            if argument.is_empty() {
                sprintln!("  usage: openwith <file>");
            } else if let Some(path) = human_path(argument) {
                let text = crate::ui::openwith::list_text(&path);
                for line in text.lines() {
                    let mut parts = line.split('\t');
                    let (mark, caption, command) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                    sprintln!("  openwith: {mark} '{caption}' {command}");
                }
                sprintln!("  openwith: {} program(s) for {path}", text.lines().count());
            }
        }
        // `mklnk C:\путь\программа.exe > /путь/Имя.lnk` (21.11) — ярлык
        // Windows, как его пишет Wine: «Программы Windows» проверяются на
        // префиксе без установки Proton (сценарий `winapps`).
        "mklnk" => match argument.split_once('>') {
            Some((target, path)) if !target.trim().is_empty() => {
                if let Some(path) = human_path(path.trim()) {
                    let bytes = crate::ui::winapps::build_lnk(target.trim());
                    match fs::create_as(user::session::credentials(), &path, 0o644) {
                        Some(Ok(node)) => match node.write_at(0, &bytes) {
                            Ok(_) => sprintln!("  mklnk: {} bytes to {path}", bytes.len()),
                            Err(err) => sprintln!("  mklnk {path}: {err}"),
                        },
                        Some(Err(err)) => sprintln!("  mklnk {path}: {err}"),
                        None => sprintln!("  no filesystem is mounted"),
                    }
                }
            }
            _ => sprintln!("  usage: mklnk <C:\\target.exe> > <file.lnk>"),
        },
        "cat" => {
            if argument.is_empty() {
                sprintln!("  usage: cat <path>...");
            }
            for name in path_names(argument) {
                if let Some(path) = human_path(&name) {
                    show(&path);
                }
            }
        }
        // `echo текст > путь` — единственное перенаправление, какое здесь
        // есть, и оно живёт внутри команды, а не в разборе строки. Настоящее
        // перенаправление означает, что вывод команды — это дескриптор, который
        // оболочка вправе подменить; дескрипторов у команд оболочки нет, они
        // печатают напрямую. Обещать `>` для всех команд, сделав его для одной,
        // было бы хуже, чем не обещать вовсе.
        // 12.12: `echo текст >> путь` — дописать строку в конец (второй
        // ключ в `/etc/rdp.cfg`, вторая учётная запись в `/etc/passwd`).
        "echo" if argument.contains(">>") => {
            if let Some((text, path)) = argument.split_once(">>") {
                if let Some(path) = human_path(path.trim()) {
                    let mut all = match fs::read(&path, CAT_LIMIT) {
                        Some(Ok((bytes, _))) => String::from_utf8_lossy(&bytes).trim_end_matches('\n').into(),
                        _ => String::new(),
                    };
                    if !all.is_empty() {
                        all.push('\n');
                    }
                    all.push_str(text.trim_end());
                    save(&path, &all);
                }
            }
        }
        "echo" => match argument.split_once('>') {
            // Переводится **только цель перенаправления**: текст слева от `>` —
            // это текст, и `echo C:\Windows` обязан напечатать то, что набрали.
            Some((text, path)) => {
                if let Some(path) = human_path(path.trim()) {
                    save(&path, text.trim_end());
                }
            }
            None => sprintln!("  {argument}"),
        },
        // 14.12: `mkdir -p` and `rm -f`/`-r`/`-R`, several names, names in
        // quotes; before, the flags were taken for names (`rm /home/x/-f`).
        // Without flags and quotes the rest of the line is one name, as
        // before (`mkdir /home/roman/My Videos`).
        "mkdir" => {
            let (flags, names) = flags_and_names(argument);
            if let Some(bad) = flags.chars().find(|flag| *flag != 'p') {
                sprintln!("  mkdir: unknown option -{bad} (known: -p)");
            } else if names.is_empty() {
                sprintln!("  usage: mkdir [-p] <path>...");
            } else {
                for name in &names {
                    if let Some(path) = human_path(name) {
                        make_dir(&path, flags.contains('p'));
                    }
                }
            }
        }
        "rm" => {
            let (flags, names) = flags_and_names(argument);
            if let Some(bad) = flags.chars().find(|flag| !matches!(flag, 'f' | 'r' | 'R')) {
                sprintln!("  rm: unknown option -{bad} (known: -f, -r, -R)");
            } else if names.is_empty() {
                if !flags.contains('f') {
                    sprintln!("  usage: rm [-f] [-r] <path>...");
                }
            } else {
                // `rm a b` without flags: one name with a space when there is
                // such a file, else two names.
                let names = if flags.is_empty() && names.len() == 1 && names[0].contains(' ') && !argument.contains('"') {
                    match human_path(&names[0]) {
                        Some(path) if !matches!(fs::resolve_as(user::session::credentials(), &path, Access::NONE), Some(Ok(_))) => {
                            names[0].split_whitespace().map(String::from).collect()
                        }
                        _ => names,
                    }
                } else {
                    names
                };
                for name in &names {
                    if let Some(path) = human_path(name) {
                        remove_path(&path, flags.contains('f'), flags.contains('r') || flags.contains('R'));
                    }
                }
            }
        }
        "whoami" => whoami(),
        // 21.12, the DDK: the driver developer mode and the person's consent
        // (both asked on the screen first, `ui::uac`, `user::syscall`).
        // 21.12: «Программы и компоненты» - its helper as root (asked on
        // the screen first, `ui::uac`).
        "elevate" => sprintln!("  {}", crate::ui::uac::elevate(argument)),
        "devmode" | "consent" => {
            for line in crate::devmode::command(&alloc::format!("{command} {argument}"), user::session::credentials().uid) {
                sprintln!("  {line}");
            }
        }
        "run" => {
            if argument.is_empty() {
                sprintln!("  usage: run [-b] <path> [args]");
            } else {
                run_program(argument);
            }
        }
        "kill" => {
            if argument.is_empty() {
                sprintln!("  usage: kill <task>");
            } else {
                kill(argument);
            }
        }
        "ip" => ip(argument),
        // Intel e1000e/igb card diagnostics (11.12, I219 on the ThinkPad P52):
        // link, registers, card counters, what the bring-up saw.
        // 14.12: Atheros atl1c too — negotiated speed/duplex and why.
        "nic" => match argument.trim() {
            "" => {
                let atheros = crate::net::atl1c::report();
                let lines = if atheros.is_empty() { crate::net::intel_gbe::report() } else { atheros };
                for line in lines {
                    sprintln!("{line}");
                }
            }
            "reset" | "reset mac" => {
                if crate::net::intel_gbe::request_reset(argument.trim() == "reset mac") {
                    sprintln!("  restart requested; look at `nic` in a few seconds");
                } else {
                    sprintln!("  no e1000e/igb card running");
                }
            }
            _ => sprintln!("  usage: nic [reset [mac]]"),
        },
        // Wi-Fi (03.12): status, scan, list, connect, forget, auto, on/off.
        "wifi" => {
            for line in crate::wifi::command(argument) {
                sprintln!("{line}");
            }
        }
        // Per-adapter settings (25.11, «Сетевые подключения», `/bin/ncpa`).
        // «Управление дисками» (21.12): то же ядро логики, что у окна.
        "diskpart" => {
            for line in crate::diskmgr::command(argument) {
                sprintln!("{line}");
            }
        }
        "netcfg" => {
            for line in crate::net::adapter::command(argument) {
                sprintln!("{line}");
            }
        }
        // 23.12: the filter of incoming connections («Сетевой фильтр»).
        "netfw" => {
            for line in crate::net::filter::command(argument) {
                sprintln!("  {line}");
            }
        }
        "ping" => {
            if argument.is_empty() {
                sprintln!("  usage: ping <address> [count]");
            } else {
                ping(argument);
            }
        }
        "arp" => arp_table(),
        "tcp" => connections(),
        "resolve" => {
            if argument.is_empty() {
                sprintln!("  usage: resolve <name>");
            } else {
                resolve(argument);
            }
        }
        "fsck" => fsck(),
        "acpidump" => acpidump(argument),
        "mounts" => mounts(),
        "slots" => slots(),
        // Test builds only (09.12): fault injection for the update scenarios.
        "fault" => sprintln!("  {}", crate::slot::fault_command(argument)),
        #[cfg(target_arch = "x86_64")]
        "intel" => intel(argument),
        "sysupdate" => sysupdate(argument),
        "power" => power_settings(argument),
        "guard" => guard_command(argument),
        "shutdown" | "poweroff" => {
            crate::power::shut_down(false);
            // Сюда возвращаются, только если машина отказалась гаснуть: она
            // об этом уже сказала, а сеанс всё равно заканчивается — иначе
            // приглашение вернулось бы так, будто команды и не было.
            return true;
        }
        "reboot" | "restart" => {
            crate::power::shut_down(true);
            return true;
        }
        "exit" | "quit" => {
            sprintln!("  finishing the session");
            return true;
        }
        // Не команда — может быть программой. Оболочка ищет её в `/bin`, а
        // потом в `bin` пакетов (`/opt/<pkg>/bin`, 24.11), как это делает
        // всякая оболочка со своим `PATH` (см. [`find_program`]).
        //
        // Написать `mc` вместо `run /bin/mc` — не удобство ради удобства:
        // человек, знающий имя программы, не обязан знать ещё и путь к ней и
        // слово `run`. Отказ при этом остаётся честным: если файла нет, так и
        // говорится, и говорится про **имя**, а не про придуманный путь.
        other => {
            if let Some(path) = find_program(other) {
                let line = if argument.is_empty() {
                    path
                } else {
                    alloc::format!("{path} {argument}")
                };
                run_program(&line);
            } else {
                sprintln!("  unknown command '{other}'; try 'help'");
            }
        }
    }
    false
}

/// Leading `-xyz` words of a builtin's argument (14.12): the letters, and
/// the rest of the line. `--` ends the flags.
fn split_flags(argument: &str) -> (String, &str) {
    let mut flags = String::new();
    let mut rest = argument.trim_start();
    while let Some(word) = rest.strip_prefix('-') {
        let (word, tail) = word.split_once(char::is_whitespace).unwrap_or((word, ""));
        rest = tail.trim_start();
        if word == "-" {
            break;
        }
        if word.is_empty() {
            // A lone `-` is a name.
            return (flags, argument.trim_start());
        }
        flags.push_str(word);
    }
    (flags, rest)
}

/// Flags and names of `mkdir`/`rm` (14.12). Names: the rest of the line as
/// one name when it has no flags and no quotes (as before), else words -
/// `"…"` one word (empty kept), `~` expanded.
fn flags_and_names(argument: &str) -> (String, alloc::vec::Vec<String>) {
    let (flags, rest) = split_flags(argument);
    if rest.is_empty() {
        return (flags, alloc::vec::Vec::new());
    }
    (flags, path_names(rest))
}

/// Paths of a command line (21.12, as coreutils): words, `"…"` and `'…'`
/// keep spaces. The whole line without quotes that names an existing file
/// stays one path (`ls /home/roman/My Videos`, as before).
fn path_names(rest: &str) -> alloc::vec::Vec<String> {
    let rest = rest.trim();
    if rest.is_empty() {
        return alloc::vec::Vec::new();
    }
    if !rest.contains(['"', '\'']) && rest.contains(char::is_whitespace) {
        let whole = human_path(rest).is_some_and(|path| fs::resolve_as(user::session::credentials(), &path, Access::NONE).is_some_and(|found| found.is_ok()));
        if whole {
            return alloc::vec![String::from(rest)];
        }
    }
    shell_words(rest).into_iter().filter(|word| !word.is_empty()).collect()
}

/// Words of a line as sh splits them (14.12): whitespace between words,
/// `"…"` keeps spaces and may be empty (`-N ""`), an unquoted `~` or `~/…`
/// at the start of a word is the home directory.
fn shell_words(line: &str) -> alloc::vec::Vec<String> {
    let mut words = alloc::vec::Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut single = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' if !quoted => {
                single = !single;
                in_word = true;
            }
            ch if single => word.push(ch),
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            ch if ch.is_whitespace() && !quoted => {
                if in_word {
                    words.push(core::mem::take(&mut word));
                    in_word = false;
                }
            }
            '~' if !quoted && !in_word && chars.peek().is_none_or(|next| *next == '/' || next.is_whitespace()) => {
                let home = ui::context::home_dir();
                let home = home.trim_end_matches('/');
                word.push_str(if home.is_empty() { "/" } else { home });
                in_word = true;
            }
            ch => {
                word.push(ch);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// The launch line with `~` expanded (14.12): an unquoted `~` or `~/…` at
/// the start of a word becomes the home directory, as in sh. Before, a
/// program got `~/.ssh/id_ed25519` as is (ssh-keygen: "Saving key
/// "~/.ssh/id_ed25519" failed"). Quotes and spacing stay as they were:
/// the line is still split by the task that runs the program.
fn expand_tilde(line: &str) -> String {
    let home = ui::context::home_dir();
    let home = home.trim_end_matches('/');
    let home = if home.is_empty() { "/" } else { home };
    let mut out = String::new();
    let mut quoted = false;
    let mut at_start = true;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                quoted = !quoted;
                at_start = false;
                out.push(ch);
            }
            '~' if !quoted && at_start && chars.peek().is_none_or(|next| *next == '/' || next.is_whitespace() || *next == '|') => {
                out.push_str(home);
                at_start = false;
            }
            ch => {
                at_start = ch.is_whitespace() && !quoted || ch == '|' && !quoted || ch == '=' && !quoted && at_assignment(&out);
                out.push(ch);
            }
        }
    }
    out
}

/// Is the text after the last space a `NAME` of `NAME=value` (`VAR=~/x`)?
fn at_assignment(out: &str) -> bool {
    let word = out.rsplit(char::is_whitespace).next().unwrap_or("");
    is_assignment(&alloc::format!("{word}="))
}

/// `mkdir [-p]` of one path (14.12).
fn make_dir(path: &str, parents: bool) {
    let cred = user::session::credentials();
    if parents {
        // Every missing directory from the root; an existing one is fine.
        let mut done = String::new();
        for part in path.split('/').filter(|part| !part.is_empty()) {
            done.push('/');
            done.push_str(part);
            match fs::resolve_as(cred, &done, Access::NONE) {
                Some(Ok(node)) if node.metadata().kind == NodeKind::Directory => continue,
                Some(Ok(_)) => {
                    sprintln!("  mkdir {done}: not a directory");
                    return;
                }
                _ => {}
            }
            match fs::mkdir_as(cred, &done, 0o755) {
                Some(Ok(())) | Some(Err(VfsError::Exists)) => {}
                Some(Err(err)) => {
                    sprintln!("  mkdir {done}: {err}");
                    return;
                }
                None => {
                    sprintln!("  no filesystem is mounted");
                    return;
                }
            }
        }
        sprintln!("  created {path}");
        return;
    }
    match fs::mkdir_as(cred, path, 0o755) {
        Some(Ok(())) => sprintln!("  created {path}"),
        Some(Err(err)) => sprintln!("  mkdir {path}: {err}"),
        None => sprintln!("  no filesystem is mounted"),
    }
}

/// `rm [-f] [-r]` of one path (14.12): `-f` - a missing name is not an
/// error; `-r` - a directory with everything in it.
fn remove_path(path: &str, force: bool, recursive: bool) {
    let cred = user::session::credentials();
    let kind = match fs::resolve_as(cred, path, Access::NONE) {
        Some(Ok(node)) => node.metadata().kind,
        Some(Err(VfsError::NotFound)) if force => return,
        Some(Err(err)) => {
            sprintln!("  rm {path}: {err}");
            return;
        }
        None => {
            sprintln!("  no filesystem is mounted");
            return;
        }
    };
    if kind == NodeKind::Directory && recursive {
        if let Err(err) = remove_tree(cred, path, 0) {
            sprintln!("  rm {path}: {err}");
            return;
        }
        sprintln!("  removed {path}");
        return;
    }
    match fs::remove_as(cred, path) {
        Some(Ok(())) => sprintln!("  removed {path}"),
        Some(Err(VfsError::NotFound)) if force => {}
        Some(Err(err)) => sprintln!("  rm {path}: {err}"),
        None => sprintln!("  no filesystem is mounted"),
    }
}

/// A directory and everything in it, children first.
fn remove_tree(cred: crate::vfs::perm::Credentials, path: &str, depth: usize) -> Result<(), VfsError> {
    if depth > 64 {
        return Err(VfsError::Unsupported);
    }
    let entries = fs::list(path).ok_or(VfsError::NotFound)??;
    for entry in entries {
        if entry.name == "." || entry.name == ".." {
            continue;
        }
        let child = alloc::format!("{}/{}", path.trim_end_matches('/'), entry.name);
        if entry.kind == NodeKind::Directory {
            remove_tree(cred, &child, depth + 1)?;
        } else {
            fs::remove_as(cred, &child).ok_or(VfsError::NotFound)??;
        }
    }
    fs::remove_as(cred, path).ok_or(VfsError::NotFound)?
}

/// Программа по имени (24.11): `/bin/<name>`, затем `bin` пакетов —
/// `/opt/<pkg>/bin/<name>` по алфавиту пакетов (свой `PATH`: `fossai-obs`,
/// `fossai-proton`, `obs` набираются именем, без `run` и пути). Ответ —
/// начало командной строки: сценарий с `#!` (`fossai-obs` — сценарий bash)
/// запускается своим интерпретатором, `/bin/bash` и `/bin/sh` сценариев
/// Linux — это bash корня Debian (`/opt/debian/bin/bash`): у ядра `#!`
/// разбирает только `execve` слоя Linux, а не запуск из оболочки.
fn find_program(name: &str) -> Option<String> {
    // По пути (21.12): `/opt/bluegent/bin/bluegent`, `./x.sh`, `~/bin/y` —
    // так же, как по имени: ELF сам, `#!` — своим интерпретатором. Прежде
    // имя с `/` не искалось вовсе («unknown command»).
    if name.contains('/') {
        let cred = user::session::credentials();
        let path = human_path(name)?;
        let is_file = matches!(fs::resolve_as(cred, &path, Access::NONE), Some(Ok(node)) if node.metadata().kind == NodeKind::File);
        return is_file.then(|| with_interpreter(path));
    }
    if name.is_empty() || name.starts_with('.') {
        return None;
    }
    // `7z` и `7za` — привычные имена 7-Zip; программа в образе одна, `7zz`
    // (24.11): все форматы внутри.
    let name = match name {
        "7z" | "7za" | "7zr" => "7zz",
        other => other,
    };
    let cred = user::session::credentials();
    let exists = |path: &str| fs::resolve_as(cred, path, Access::NONE).is_some_and(|result| result.is_ok());
    let native = alloc::format!("/bin/{name}");
    if exists(&native) {
        return Some(native);
    }
    // 21.12: the native shell utilities - names of `/bin/coreutils`
    // (`#!/bin/coreutils` stubs, `xtask/src/nativeutils.rs`).
    let utility = alloc::format!("/usr/lib/coreutils/bin/{name}");
    if exists(&utility) {
        return Some(with_interpreter(utility));
    }
    // 21.12: отдельного пакета Wine нет - `wine ...` идёт в Proton со всем
    // его окружением (префикс `~/.proton`, `wine` без слов - Блокнот), а не
    // в голый загрузчик `/opt/proton/bin/wine`.
    if matches!(name, "wine" | "wine64") && exists("/opt/proton/bin/fossai-proton") && exists("/opt/debian/bin/bash") {
        return Some(String::from("/opt/debian/bin/bash /opt/proton/bin/fossai-proton"));
    }
    let mut packages: alloc::vec::Vec<String> = match fs::list("/opt") {
        Some(Ok(entries)) => entries.into_iter().filter(|entry| entry.kind == NodeKind::Directory).map(|entry| entry.name).collect(),
        _ => alloc::vec::Vec::new(),
    };
    packages.sort();
    // Then the user's own programs, `~/.local/bin` (29.11): the scripts the
    // nodejs package writes there for `npm install -g` (claude, codex, ...).
    let local = alloc::format!("{}/.local/bin/{name}", crate::ui::context::home_dir().trim_end_matches('/'));
    // 10.12: the Debian root has `usr/bin` too (`env`, `mktemp`, `tr`...):
    // `VAR=1 cmd` and the pipes of site installers need them by name.
    let debian_usr = alloc::format!("{}/usr/bin/{name}", crate::linux_path::LINUX_ROOT);
    let path = packages
        .iter()
        .map(|pkg| alloc::format!("/opt/{pkg}/bin/{name}"))
        .chain(core::iter::once(debian_usr))
        .chain(core::iter::once(local))
        .find(|path| exists(path))?;
    Some(with_interpreter(path))
}

/// Начало командной строки для файла программы `path`: сам файл (ELF) или
/// `интерпретатор файл` для сценария с `#!` (`/bin/sh` и `/bin/bash` — bash
/// корня Debian).
fn with_interpreter(path: String) -> String {
    let cred = user::session::credentials();
    let exists = |path: &str| fs::resolve_as(cred, path, Access::NONE).is_some_and(|result| result.is_ok());
    let head = match fs::read(&path, 128) {
        Some(Ok((bytes, _))) => bytes,
        _ => return path,
    };
    let Some(first) = head.strip_prefix(b"#!") else {
        return path;
    };
    let first = core::str::from_utf8(first.split(|&b| b == b'\n').next().unwrap_or(&[])).unwrap_or("").trim();
    let interp = first.split_whitespace().next().unwrap_or("");
    let interp = match interp {
        "/bin/bash" | "/bin/sh" | "/usr/bin/bash" | "/usr/bin/sh" if exists("/opt/debian/bin/bash") => String::from("/opt/debian/bin/bash"),
        // `#!/usr/bin/env node` and the like: the program by name.
        "/usr/bin/env" => match first.split_whitespace().nth(1).and_then(find_program) {
            Some(found) => found,
            None => String::from(interp),
        },
        "" => return path,
        other => String::from(other),
    };
    alloc::format!("{interp} {path}")
}

/// Канарейка стека ядра: показать состояние и — по отдельному слову —
/// проверить её единственным способом, каким её можно проверить.
///
/// # Почему команда, ломающая ядро, есть в готовой системе, а не только в
/// отладочной сборке
///
/// Потому что проверка, которой нет в приёмочном прогоне, ничего не
/// доказывает. У программ в ring-3 канарейку проверяют `smash` и `csmash`, и
/// первый же их прогон показал, что **в отладке и в оптимизации кадр устроен
/// по-разному**: там, где в отладке до канарейки далеко, в оптимизации буфер
/// лежит у самой вершины. Команда, существующая только в `debug`, проверяла бы
/// ровно то расположение кадра, которое не поедет к человеку.
///
/// Цена названа честно: у сеанса за консолью появляется способ уронить ядро.
/// Способ этот не новый — рядом стоит `shutdown`, — и разница лишь в том, что
/// том останется незакрытым. Ровно для этого случая в суперблоке и заведён
/// признак чистого размонтирования (фаза 27): следующая загрузка **знает**,
/// что произошло. Слово `smash` набирается целиком и не сокращается: команда,
/// которую можно вызвать опечаткой, рано или поздно будет вызвана опечаткой.
fn guard_command(argument: &str) {
    let argument = argument.trim();
    if argument.is_empty() {
        sprintln!(
            "  kernel guard : {}",
            if crate::guard::is_armed() {
                "armed with a random value"
            } else {
                "still the built-in constant"
            }
        );
        // Вторая защита стека, которая была раньше этой и делает другое:
        // канарейка ловит переполнение **буфера внутри кадра**, а краска на
        // дне стека задачи — выход за стек целиком. Названы обе, потому что
        // «стек защищён» без уточнения — это два разных обещания в одном.
        sprintln!("  task stacks  : painted below the bottom, checked on every switch");
        sprintln!("  usage: guard smash   (deliberately overflows a kernel buffer)");
        return;
    }
    if argument != "smash" {
        sprintln!("  guard: '{argument}' is not a word this command knows; try 'guard smash'");
        return;
    }
    sprintln!("  guard: smashing a kernel stack buffer on purpose; the kernel must panic");
    // Отметка в кадре **этой** функции: переполнять надо до неё, а не на
    // выбранное наперёд число байт. Так проверка не зависит от того, каким
    // вышел кадр в этой сборке, — тот же приём, что в `smash` и `csmash`
    // после красного прогона, где длинное переполнение улетало за вершину
    // стека и отказ страницы приходил раньше проверки канарейки.
    let marker = 0u8;
    overflow_until(&raw const marker as usize);
    // Сюда не возвращаются: у `overflow_until` есть массив в кадре, значит и
    // канарейка, и её эпилог обязан позвать `__stack_chk_fail`.
    sprintln!("  guard: the overflow went unnoticed — THE CANARY IS NOT WORKING");
}

/// Залить буфер буквами `A` до отметки в кадре вызвавшего.
///
/// Заливка одним `write_bytes`, а не циклом, и это не стиль: у цикла счётчик
/// живёт в **этом** кадре и в отладочной сборке однажды лёг прямо над буфером
/// — заливка делала из счётчика число из букв, цикл кончался раньше канарейки,
/// и выглядело это как «канарейки нет». Состояние `write_bytes` лежит в её
/// собственном кадре, ниже нашего буфера.
#[inline(never)]
fn overflow_until(marker: usize) {
    let mut buffer = [0u8; 32];
    let from = buffer.as_mut_ptr() as usize;
    if marker > from {
        // SAFETY: небезопасно намеренно — в этом вся команда. Запись идёт
        // вверх по стеку до кадра вызвавшего, то есть по своей же стековой
        // памяти; канарейка этого кадра лежит на пути и обязана не пережить.
        unsafe { core::ptr::write_bytes(buffer.as_mut_ptr(), b'A', marker - from) };
    }
    core::hint::black_box(&mut buffer);
}

/// Показать интерфейс или задать ему адрес.
///
/// Адрес задаётся командой, а не берётся откуда-то сам: DHCP появится службой в
/// следующей фазе, и до тех пор единственный способ сказать системе, кто она в
/// этой сети, — сказать это руками.
fn ip(argument: &str) {
    use crate::net::ipv4::Ipv4;

    if !crate::net::is_present() {
        sprintln!("  no network card in this machine");
        return;
    }

    if !argument.is_empty() {
        let mut parts = argument.split_whitespace();
        let Some(address) = parts.next() else {
            sprintln!("  usage: ip <address>/<bits> [gateway]");
            return;
        };
        // Маска записывается длиной префикса, а не четырьмя числами: `/24`
        // невозможно написать так, чтобы получилась дырявая маска, а
        // `255.255.0.255` — можно, и обнаруживается такое потом и не сразу.
        let (address, bits) = match address.split_once('/') {
            Some((address, bits)) => (address, bits),
            None => {
                sprintln!("  usage: ip <address>/<bits> [gateway]  (for example 10.0.2.15/24)");
                return;
            }
        };
        let (Some(address), Ok(bits)) = (Ipv4::parse(address), bits.parse::<u32>()) else {
            sprintln!("  that is not an address: {argument}");
            return;
        };
        let Some(netmask) = Ipv4::from_prefix(bits) else {
            sprintln!("  a prefix is 0 to 32 bits, not {bits}");
            return;
        };
        let gateway = match parts.next() {
            Some(text) => match Ipv4::parse(text) {
                Some(gateway) => gateway,
                None => {
                    sprintln!("  that is not a gateway address: {text}");
                    return;
                }
            },
            None => Ipv4::UNSPECIFIED,
        };
        match crate::net::configure(address, netmask, gateway) {
            Ok(()) => sprintln!("  address {address}/{bits} set"),
            Err(err) => {
                sprintln!("  ip: {err}");
                return;
            }
        }
    }

    let Some(status) = crate::net::status() else {
        sprintln!("  no network card in this machine");
        return;
    };
    sprintln!("  link     {} {}", status.name, crate::net::eth::Display(status.mac));
    if status.address.is_unspecified() {
        sprintln!("  address  none yet");
    } else {
        sprintln!(
            "  address  {}/{}",
            status.address,
            status.netmask.prefix().unwrap_or(0)
        );
    }
    if status.gateway.is_unspecified() {
        sprintln!("  gateway  none");
    } else {
        sprintln!("  gateway  {}", status.gateway);
    }
    if status.dns.is_unspecified() {
        sprintln!("  dns      none");
    } else {
        sprintln!("  dns      {}", status.dns);
    }
    sprintln!(
        "  frames   {} in, {} out, {} dropped in, {} dropped out",
        status.link.rx_frames,
        status.link.tx_frames,
        status.link.rx_dropped,
        status.link.tx_dropped
    );
    sprintln!(
        "  arp      {} requests out, {} replies in, {} requests in, {} replies out",
        status.counters.arp_requests_out,
        status.counters.arp_replies_in,
        status.counters.arp_requests_in,
        status.counters.arp_replies_out
    );
    sprintln!(
        "  icmp     {} echo out, {} replies in, {} echo in, {} replies out",
        status.counters.echo_requests_out,
        status.counters.echo_replies_in,
        status.counters.echo_requests_in,
        status.counters.echo_replies_out
    );
    // Датаграммы, пришедшие на порт, который никто не слушает, считаются
    // отдельно от непонятых кадров: это разные неисправности. Первая — служба
    // не запустилась, вторая — стек чего-то не умеет.
    sprintln!(
        "  udp      {} in, {} out, {} with nobody listening",
        status.counters.udp_in,
        status.counters.udp_out,
        status.counters.udp_no_listener
    );
    sprintln!(
        "  sockets  {} open, {} datagram(s) dropped by a slow reader",
        status.sockets.0,
        status.sockets.1
    );
    // Whose sockets they are (17.12): the kernel's own `lan` keeps three for
    // good (discovery, NetBIOS, LLMNR), a leak shows as an extra line.
    for (port, owner) in crate::net::socket_owners() {
        sprintln!("  socket   udp {port} task #{}", owner.as_u32());
    }
    sprintln!(
        "  tcp      {} in, {} out, {} retransmitted, {} reset, {} timed out",
        status.counters.tcp_in,
        status.counters.tcp_out,
        status.counters.tcp_retransmits,
        status.counters.tcp_resets,
        status.counters.tcp_timeouts
    );
    sprintln!(
        "  streams  {} open, {} established",
        status.streams.0,
        status.streams.1
    );
}

/// Соединения TCP и их состояния.
///
/// Нужна ровно затем, зачем в чужих системах нужен `netstat`: «программа не
/// отвечает» и «соединение висит в `close-wait`» — это один и тот же симптом с
/// двумя разными причинами, и различить их можно только списком.
fn connections() {
    if !crate::net::is_present() {
        sprintln!("  no network card in this machine");
        return;
    }
    let table = crate::net::stream_table();
    if table.is_empty() {
        sprintln!("  no connections");
        return;
    }
    for (index, state, local, remote, port, send, recv) in table {
        if remote.is_unspecified() {
            sprintln!("  #{index:<2} {state:<14} port {local}");
        } else {
            sprintln!(
                "  #{index:<2} {state:<14} port {local} <-> {remote}:{port}, {send} to send, {recv} to read"
            );
        }
    }
}

/// Спросить у сервера имён адрес.
fn resolve(name: &str) {
    /// Сколько ждать ответа.
    const TIMEOUT_MS: u64 = 5_000;

    match crate::net::resolve(name, TIMEOUT_MS) {
        Ok(address) => sprintln!("  {name} is {address}"),
        Err(err) => sprintln!("  {name}: {err}"),
    }
}

/// Отправить эхо-запросы и подождать ответы.
fn ping(argument: &str) {
    use crate::net::ipv4::Ipv4;

    /// Сколько ждать одного ответа.
    const TIMEOUT_MS: u64 = 3_000;
    /// Сколько запросов по умолчанию.
    const DEFAULT_COUNT: u16 = 3;
    /// Предел на число запросов: оболочка на время `ping` занята, и запрос,
    /// повторяемый тысячу раз, — это тысяча раз по три секунды ожидания.
    const MAX_COUNT: u16 = 16;

    let mut parts = argument.split_whitespace();
    let Some(target) = parts.next().and_then(Ipv4::parse) else {
        sprintln!("  that is not an address: {argument}");
        return;
    };
    let count = match parts.next() {
        Some(text) => match text.parse::<u16>() {
            Ok(count) if count >= 1 && count <= MAX_COUNT => count,
            _ => {
                sprintln!("  the count is 1 to {MAX_COUNT}, not '{text}'");
                return;
            }
        },
        None => DEFAULT_COUNT,
    };

    let mut answered = 0u16;
    for sequence in 1..=count {
        match crate::net::ping(target, sequence, TIMEOUT_MS) {
            Ok(rtt) => {
                answered += 1;
                sprintln!("  reply from {target}, seq {sequence}, {rtt} ms");
            }
            // Отдельной строкой на каждую попытку, а не одной в конце: молчание
            // на третьем запросе после двух ответов и молчание на всех трёх —
            // разные неисправности.
            Err(err) => sprintln!("  no reply from {target}, seq {sequence}: {err}"),
        }
    }
    sprintln!("  {answered} of {count} answered");
}

/// Кого система знает в лицо.
fn arp_table() {
    if !crate::net::is_present() {
        sprintln!("  no network card in this machine");
        return;
    }
    let table = crate::net::arp_table();
    if table.is_empty() {
        sprintln!("  nobody yet");
        return;
    }
    for (ip, mac, left_ms) in table {
        sprintln!(
            "  {:<15} {} valid for {} s",
            alloc::format!("{ip}"),
            crate::net::eth::Display(mac),
            left_ms / 1000
        );
    }
}

/// Проверить корневой том и рассказать, что нашлось.
///
/// Только смотрит. Чинит система при монтировании — до того, как у тома
/// появился редактор со счётчиками в памяти; починка из-под работающей системы
/// оставила бы его с числами, которых на диске уже нет. Сказать это человеку
/// важнее, чем предложить кнопку «починить»: он должен знать, что для ремонта
/// машину надо перезагрузить.
fn fsck() {
    let volumes = crate::fs::check_all();
    if volumes.is_empty() {
        sprintln!("  nothing is mounted");
        return;
    }

    // Проверяются **все** тома, а не один корень. С фазы 32 корень смонтирован
    // только на чтение, а всё, что пишется, живёт на разделе состояния: проверка,
    // смотрящая только на корень, с этого момента смотрит ровно на тот том, с
    // которым ничего не может случиться.
    for (where_at, result) in volumes {
        let Some(result) = result else {
            sprintln!("  {where_at}: this filesystem does not know how to check itself");
            continue;
        };
        let summary = match result {
            Ok(summary) => summary,
            Err(err) => {
                sprintln!("  {where_at}: fsck failed: {err}");
                continue;
            }
        };

        for problem in &summary.problems {
            sprintln!("  {where_at}: {problem}");
        }
        if summary.dropped > 0 {
            sprintln!("  {where_at}: and {} more", summary.dropped);
        }
        sprintln!(
            "  {where_at}: {} inode(s) and {} block(s) in use",
            summary.inodes_used,
            summary.blocks_used
        );
        if summary.problems.is_empty() && summary.dropped == 0 {
            sprintln!("  {where_at}: the volume is consistent");
        } else if summary.needs_attention {
            sprintln!("  {where_at}: some of it needs a decision; the rest is repaired at the next boot");
        } else {
            sprintln!("  {where_at}: all of it is repaired automatically at the next boot");
        }
    }
}

/// Что откуда взялось: точки монтирования и файловые системы под ними.
///
/// Нужна потому, что с фазы 32 «файл прочитался» перестало означать «файл на
/// корневом томе»: `/home` и `/etc` живут на разделе состояния, и человек,
/// выясняющий, что переживёт обновление, обязан видеть это списком.
fn mounts() {
    let list = crate::fs::mounted();
    if list.is_empty() {
        sprintln!("  nothing is mounted");
        return;
    }
    for (prefix, name) in list {
        sprintln!("  {:<8} {name}", if prefix.is_empty() { "/" } else { prefix });
    }
}

/// Состояние слотов системы.
fn slots() {
    for line in crate::slot::describe() {
        sprintln!("  {line}");
    }
}

/// Где живёт программа обновления.
const SYSUPDATE: &str = "/bin/sysupdate";

/// Обновление системы: запустить [`SYSUPDATE`] от имени root.
///
/// # Почему команда есть, хотя вся работа в программе
///
/// Потому что права. Обновление — это запись в чужой раздел и смена того, с
/// чего машина загрузится; ядро принимает такой заказ только от root
/// (`SYS_UPDATE`), а сеанс за терминалом идёт от имени человека, у которого
/// `uid` не нулевой. Без этой команды владелец машины не смог бы обновить её
/// вовсе — притом что `fsck`, `shutdown` и разметка ему доступны прямо здесь.
///
/// # Почему это не дыра
///
/// Потому что от имени root запускается **ровно одна** программа, названная
/// здесь строкой, а не любая по выбору набравшего. И потому что этот терминал и
/// так распоряжается машиной целиком: входа в систему в ней нет, а `sysupdate`
/// до фазы 39 был встроенной командой, то есть кодом ядра, — те же самые права
/// с тем же самым доступом. По сети сюда не попасть: `sshd` исполняет команды
/// сам и от имени вошедшего, до оболочки ядра они не доходят.
///
/// # Почему сама работа уехала в программу
///
/// Скачивание — это HTTP, разбор чужого текста и ожидание сети; место такому в
/// третьем кольце. А запись в слот идёт мимо файловой системы и осталась в ядре
/// — просто вызывается теперь системным вызовом, а не отсюда напрямую. Путь
/// один, и его проверяет каждый сценарий стенда, а не только сетевой.
fn sysupdate(argument: &str) {
    let argument = argument.trim();
    if argument.is_empty() {
        sprintln!("  использование: sysupdate check|get|install [путь в репозитории]");
        sprintln!("                 sysupdate apply [файл.fpk]");
        sprintln!("                 sysupdate driver vvvv:dddd [путь в репозитории]");
        sprintln!("  новая система пишется в свободный слот и применяется при перезапуске");
        return;
    }

    let mut line = alloc::string::String::from(SYSUPDATE);
    line.push(' ');
    line.push_str(argument);

    match user::spawn(&line, crate::vfs::perm::Credentials::ROOT) {
        Ok(id) => foreground(id, "sysupdate"),
        Err(err) => {
            sprintln!("  sysupdate: {SYSUPDATE}: {err}");
            sprintln!("  sysupdate: this system image has no update program");
        }
    }
}

/// Последние строки журнала ядра.
///
/// На машине без последовательной линии журнал видно только на экране, а
/// строку, напечатанную в миг отказа, никто не успевает прочитать: так было с
/// USB-клавиатурой ноутбука, гаснущей при входе в стол. Кольцо (`klog`) хранит
/// её, и после переподключения её можно увидеть этой командой.
fn kernel_log(argument: &str) {
    // `dmesg 100` — сколько строк, `dmesg usb` — только строки со словом
    // (0.8): на машине без сети журнал снимают фотографией, и нужное должно
    // помещаться на один экран.
    let (wanted, word): (usize, &str) = if argument.is_empty() {
        (40, "")
    } else {
        match argument.parse() {
            Ok(n) if n > 0 => (n, ""),
            // `dmesg usb 150` (14.12): слово и сколько строк.
            _ => match argument.rsplit_once(' ').map(|(word, n)| (word.trim(), n.parse::<usize>())) {
                Some((word, Ok(n))) if n > 0 && !word.is_empty() => (n, word),
                _ => (40, argument),
            },
        }
    };
    // Снимок до печати: то, что команда напечатает сама, в него уже не войдёт.
    let end = crate::klog::written();
    let mut bytes = alloc::vec![0u8; crate::klog::CAPACITY];
    let (count, _) = crate::klog::read(end.saturating_sub(crate::klog::CAPACITY as u64), &mut bytes);
    let text = alloc::string::String::from_utf8_lossy(&bytes[..count]);
    // Первая строка кольца может быть обрезана перезаписью — её не показываем.
    let skip_torn = usize::from(end > crate::klog::CAPACITY as u64);
    let lines: alloc::vec::Vec<&str> = text
        .lines()
        .skip(skip_torn)
        .filter(|line| word.is_empty() || line.to_lowercase().contains(&word.to_lowercase()))
        .collect();
    let start = lines.len().saturating_sub(wanted);
    for line in &lines[start..] {
        sprintln!("{line}");
    }
    // `dmesg usb` (14.12): подробные строки отказов USB живут отдельно от
    // кольца журнала — оно перезаписывается быстрее, чем их успевают снять.
    if word.eq_ignore_ascii_case("usb") {
        let failures = usb::events::failures();
        if !failures.is_empty() {
            sprintln!("  usb-failures: {} kept, newest last", failures.len());
            for line in failures {
                sprintln!("  usb-failure : {line}");
            }
        }
    }
}

/// Хвост журнала прошлой загрузки, если она кончилась паникой.
fn last_panic(argument: &str) {
    let wanted: usize = argument.parse().unwrap_or(40).max(1);
    let Some(text) = crate::crashlog::previous() else {
        sprintln!("  lastpanic: the previous boot left no panic snapshot");
        return;
    };
    let text = alloc::string::String::from_utf8_lossy(&text);
    let lines: alloc::vec::Vec<&str> = text.lines().collect();
    for line in &lines[lines.len().saturating_sub(wanted)..] {
        sprintln!("{line}");
    }
}

/// Выгрузить таблицу ACPI шестнадцатеричными строками в журнал ядра (фаза
/// 68i).
///
/// Тесты крейта `aml` стоят на байтах, снятых с настоящих машин; снимать их
/// с машины, где разбор не удался, — первое, что нужно, и до этой команды
/// снимать было нечем. Строки идут в журнал (и последовательную линию), а не
/// в окно терминала: таблица — десятки килобайт.
fn acpidump(argument: &str) {
    // `acpidump DSDT 0 24576` — кусок таблицы в вывод команды, а не в журнал
    // (0.8): журнал — 32 КиБ, и DSDT ноутбука в нём не помещается; по SSH её
    // снимают кусками (`kernel acpidump DSDT <смещение> <длина>`).
    let mut words = argument.split_whitespace();
    let name = words.next().unwrap_or("");
    let window = match (words.next().map(str::parse::<usize>), words.next().map(str::parse::<usize>)) {
        (Some(Ok(offset)), Some(Ok(length))) => Some((offset, length)),
        (Some(Ok(offset)), None) => Some((offset, 24 * 1024)),
        _ => None,
    };
    let argument = name;
    let Ok(signature) = <[u8; 4]>::try_from(argument.as_bytes()) else {
        sprintln!("  usage: acpidump SIG [offset [length]]   (four letters: DSDT, FACP, APIC, MCFG...)");
        return;
    };
    let rsdp = crate::acpi::rsdp();
    if rsdp == 0 {
        sprintln!("  acpidump: no ACPI tables on this machine");
        return;
    }
    // SAFETY: адрес RSDP запомнен из хэндоффа, прямое отображение активно;
    // поиск только читает таблицы.
    // DSDT в корневой таблице нет — на неё ссылается FADT.
    let found = if &signature == b"DSDT" {
        unsafe { crate::acpi::dsdt(rsdp) }
    } else {
        unsafe { crate::acpi::find_table(rsdp, &signature) }
    };
    let table = match found {
        Ok(table) => table,
        Err(err) => {
            sprintln!("  acpidump: {argument}: {err:?}");
            return;
        }
    };
    if let Some((offset, length)) = window {
        let start = offset.min(table.len());
        let end = (start + length).min(table.len());
        sprintln!("acpidump {argument} {} bytes, {start}..{end}", table.len());
        for (index, chunk) in table[start..end].chunks(32).enumerate() {
            let mut line = alloc::string::String::with_capacity(80);
            for byte in chunk {
                line.push_str(&alloc::format!("{byte:02x}"));
            }
            sprintln!("{:06x} {line}", start + index * 32);
        }
        return;
    }
    crate::kprintln!("acpidump {argument} {} bytes", table.len());
    for (index, chunk) in table.chunks(32).enumerate() {
        let mut line = alloc::string::String::with_capacity(80);
        for byte in chunk {
            line.push_str(&alloc::format!("{byte:02x}"));
        }
        crate::kprintln!("acpidump {:06x} {line}", index * 32);
    }
    crate::kprintln!("acpidump {argument} end");
    sprintln!("  acpidump: {} bytes of {argument} went to the kernel log", table.len());
}

fn help() {
    sprintln!("  help          this list");
    sprintln!("  uptime        time since the timer started");
    sprintln!("  date          the wall clock, local and UTC");
    sprintln!("  mem, free     physical frames, heap and DMA window");
    sprintln!("  input         key event counters");
    sprintln!("  usb           xHCI controller state");
    sprintln!("  dmesg [n]     the last n lines of the kernel log (40 by default)");
    sprintln!("  lastpanic [n] the last n lines of the log of a boot that panicked");
    #[cfg(target_arch = "x86_64")]
    sprintln!("  intel [native|peek|poke]  Intel graphics: panel, pipes, native mode");
    sprintln!("  panic now     stop this machine with a kernel panic (to test the snapshot)");
    sprintln!("  pci           every device on the bus, with its identifiers");
    sprintln!("  acpidump SIG  an ACPI table (DSDT, FACP, APIC...) in hex to the kernel log");
    sprintln!("  amd [vbios|smc [start]|ucode|ring|gart|cs|shader]  AMD graphics card: PCI, IP discovery or Polaris registers; vbios reads the ROM, smc the power controller");
    sprintln!("  ui [reset]    compositor state and frame timing; reset zeroes it");
    sprintln!("  tasks         scheduler state");
    sprintln!("  ls [path]     list a directory of the mounted filesystem");
    sprintln!("  stat <path>   size, mode, owner and modification time");
    sprintln!("  cat <path>    print a file, up to {CAT_LIMIT} bytes");
    sprintln!("  echo <text>   print the text back; 'echo t > path' writes a file");
    sprintln!("  mkdir <path>  create a directory");
    sprintln!("  rm <path>     delete a file or an empty directory");
    sprintln!("  whoami        the identity programs are run with");
    sprintln!("  run [-b] <p>  run a program with arguments; -b does not wait");
    sprintln!("  kill <task>   stop a running program by its task number");
    sprintln!("  clear         clear the window");
    sprintln!("  ip [a/b [gw]] show the interface, or give it an address");
    sprintln!("  nic [reset [mac]]  Intel card: link, counters, bring-up; restart it");
    sprintln!("  ping <addr>   send an echo request and wait for the answer");
    sprintln!("  netfw [add|del|on|off|profile]  the filter of incoming connections (/etc/firewall.cfg)");
    sprintln!("  arp           addresses learned from the wire");
    sprintln!("  resolve <n>   ask the name server for an address");
    sprintln!("  fsck          check every mounted volume");
    sprintln!("  mounts        what is mounted where");
    sprintln!("  slots         which system slot booted, and its state");
    sprintln!("  sysupdate <cmd>  check, get or apply a system update (runs as root)");
    sprintln!("  power [s]     when the screen goes dark by itself, or 'never'");
    sprintln!("  guard         the kernel's own stack canary");
    sprintln!("  irq [name]    which devices wake the system by interrupt");
    sprintln!("  beep [hz] [ms]  play a tone (virtio-snd)");
    sprintln!("  shutdown      switch the machine off");
    sprintln!("  reboot        restart the machine");
    sprintln!("  exit          finish the boot and halt");

    // Программы из `/bin` — здесь же. С фазы С3 в меню «Пуск» только те, у
    // которых есть окно, а остальные запускаются по имени, и узнать эти имена
    // человеку больше негде.
    if let Some(Ok(entries)) = fs::list("/bin") {
        let mut names: alloc::vec::Vec<alloc::string::String> = entries
            .into_iter()
            .filter(|entry| entry.kind == crate::vfs::NodeKind::File)
            .map(|entry| entry.name)
            .collect();
        names.sort();
        sprintln!();
        sprintln!("  programs in /bin, run by name ({}):", names.len());
        for line in names.chunks(8) {
            sprintln!("    {}", line.join("  "));
        }
    }
}

/// Который час.
///
/// Печатается и местное время, и UTC с числом секунд эпохи. Первое нужно
/// человеку, второе — тому, кто сверяет часы системы с внешними: строка со
/// смещением и строка без него позволяют отличить неверно выставленные часы от
/// неверно прочитанного часового пояса, а число секунд не зависит ни от того,
/// ни от другого.
fn date() {
    match time::now_local() {
        Some(local) => {
            let utc = time::now_utc().unwrap_or(local);
            sprintln!("  local  {local} UTC{}", time::offset_text());
            sprintln!("  utc    {utc}");
            sprintln!("  epoch  {} s", time::now_unix().unwrap_or(0));
        }
        // Часы прошивки не ответили. Выдумывать дату здесь нечем и незачем:
        // система работает и без неё, а файлы честно помечаются нулём.
        None => sprintln!("  the wall clock is unknown: the firmware had no clock to read"),
    }
}

fn memory() {
    let frames = mm::frame::stats();
    // Кэш блоков (фаза 74) — как `buff/cache` у Linux: в «занято» не входит,
    // показывается отдельно.
    let cached = crate::block::cache::held_frames();
    sprintln!(
        "  frames   {} of {} used, {} MiB free, {} MiB block cache",
        // Кэш страниц файлов (18.12) - туда же, как `Cached` у Linux: это
        // строка `cache` ниже, отдаётся по требованию (`mem drop`). Иначе
        // «занято» до и после `mmap` большого файла расходилось на кэш, а не
        // на утечку (`filemap-big`: 15221 -> 15222 при кэше 92 -> 93).
        frames.used().saturating_sub(cached).saturating_sub(mm::pagecache::pages()),
        frames.total,
        frames.free_bytes() / (1024 * 1024),
        cached * 4 / 1024
    );
    // Общие страницы файлов программ: прочитаны один раз на все процессы.
    sprintln!("  cache    {} page(s) of program files shared", mm::pagecache::pages());
    let heap = mm::heap::stats();
    sprintln!("  heap     {} bytes free of {}", heap.free, mm::heap_size());
    let (used, total) = mm::dma::stats();
    // Пик печатается рядом с текущим потому, что именно их расхождение
    // отвечает на вопрос «течёт ли»: устройство, воткнутое и вынутое десять
    // раз, оставляет текущее значение прежним, а пик — нет.
    sprintln!(
        "  dma      {used} of {total} bytes in use, {} peak",
        crate::mm::dma::peak()
    );
}

/// `usb` — сводка; `usb fault N` (14.12, тест) — следующие N попыток выдать
/// адрес на xHCI «не удаются» с ошибкой транзакции.
fn usb_command(argument: &str) {
    let mut words = argument.split_whitespace();
    match words.next() {
        Some("fault") => {
            let count = words.next().and_then(|n| n.parse().ok()).unwrap_or(1);
            usb::xhci::inject_faults(count);
            sprintln!("  usb      the next {count} xHCI addressing attempt(s) will fail (test)");
        }
        // 21.12: safe removal of a USB disk - `usb eject /usb`.
        Some("eject") => match usb::storage::eject(words.next().unwrap_or("/usb")) {
            Ok(label) => sprintln!("  usb      '{label}' ejected: the disk may be pulled out"),
            Err(why) => sprintln!("  usb      eject: {why}"),
        },
        _ => usb_status(),
    }
}

fn usb_status() {
    // Изменения шины (03.12): счётчик и последние события — то же, что видят
    // уведомления стола и перепись устройств.
    let generation = usb::events::generation();
    sprintln!("  bus      generation {generation}");
    for event in usb::events::since(generation.wrapping_sub(4)) {
        sprintln!(
            "  change   #{} {} {} {} {:04x}:{:04x} {} {}",
            event.generation,
            event.change.name(),
            event.source,
            event.kind,
            event.vendor,
            event.product,
            event.place,
            event.detail
        );
    }
    // Подробности отказов (14.12): по строке на попытку.
    for line in usb::events::failures() {
        sprintln!("  failure  {line}");
    }
    match usb::xhci::summary() {
        Some(usb) => {
            sprintln!(
                "  xhci     {} devices, {} hub(s), first slot {} on port {}, {} controller(s)",
                usb.devices,
                usb.hubs,
                usb.slot,
                usb.port,
                usb.controllers
            );
            sprintln!("  reports  {} parsed", usb.reports);
            sprintln!("  events   {} seen, {} transfer errors", usb.events, usb.errors);
            // Печатается только когда случилось: строка «floods 0» ничего не
            // сообщает, а вот отличное от нуля значение означает, что контроллер
            // отдаёт события быстрее, чем драйвер успевает их забирать, — или
            // что кольцо испорчено и разбор не сходится сам.
            if usb.event_floods != 0 {
                sprintln!("  events   {} drains hit the per-pass limit", usb.event_floods);
            }
            // Ноль здесь при работающей клавиатуре означает опрос: контроллер
            // либо не объявил MSI-X, либо на этой машине их некуда направить.
            if usb.interrupts == 0 {
                sprintln!("  irqs     none, events are polled on a timer");
            } else {
                sprintln!("  irqs     {} delivered by {}", usb.interrupts, usb.delivery);
            }
            // Пробуждения — цена опроса, выраженная числом. При опросе их сто в
            // секунду, независимо от того, происходит ли что-нибудь; по
            // прерываниям — ровно столько, сколько было событий.
            sprintln!("  wakeups  {} of the service task", usb.services);
        }
        None => sprintln!("  xhci     no controller"),
    }
    match usb::ehci::summary() {
        Some(usb) => {
            sprintln!(
                "  ehci     {} controller(s), {} devices and {} hub(s) on {} of {} port(s)",
                usb.controllers,
                usb.devices,
                usb.hubs,
                usb.occupied,
                usb.ports
            );
            if usb.disks > 0 {
                sprintln!("  ehci     {} disk(s)", usb.disks);
            }
            sprintln!("  reports  {} parsed, {} transfer errors", usb.reports, usb.errors);
            sprintln!("  wakeups  {} of the ehci service task", usb.services);
            if usb.unrecoverable {
                sprintln!("  ehci     a controller reported a host system error");
            }
            if let Some((port, stage, err)) = usb.last_error {
                sprintln!("  ehci     root port {port} stopped while {stage}: {err}");
            }
        }
        None => sprintln!("  ehci     no controller"),
    }
    match usb::ohci::summary() {
        Some(usb) => {
            sprintln!(
                "  ohci     {} devices on {} of {} port(s)",
                usb.devices,
                usb.occupied,
                usb.ports
            );
            sprintln!("  reports  {} parsed, {} transfer errors", usb.reports, usb.errors);
            // Пробуждения — цена опроса, выраженная числом. Прерываний у этого
            // драйвера нет вовсе, поэтому строки «irqs» здесь и не будет: она
            // сообщала бы ноль всегда.
            sprintln!("  wakeups  {} of the ohci service task", usb.services);
            if usb.unrecoverable {
                sprintln!("  ohci     the controller reported an unrecoverable error");
            }
            if let Some((port, stage, err)) = usb.last_error {
                sprintln!("  ohci     port {port} stopped while {stage}: {err}");
            }
        }
        None => sprintln!("  ohci     no controller"),
    }
}

/// Состояние стола, а с ним — во что обходится кадр.
///
/// Время кадра — те же строки, что телефон отдаёт по кабелю (`oem ui`): замер
/// в QEMU и замер на телефоне читаются одинаково. `ui reset` обнуляет счётчики
/// перед жестом — они накопительные, и без сброса жест делился бы на кадры
/// загрузки.
fn ui_status(argument: &str) {
    // 21.12, «Программы и компоненты»: `ui pins`, `ui pin start|taskbar KEY`,
    // `ui unpin KEY`. Стол им не нужен — только его настройки, поэтому и
    // проверка `graphics`, а не `is_active` (22.12): та отвечает «нет», пока
    // стол занят кадром или перечитывает папку рабочего стола, и `ui unpin`
    // из `appwiz` получал «no framebuffer».
    if matches!(argument.trim().split_whitespace().next(), Some("pins" | "pin" | "unpin")) {
        if !ui::graphics() {
            sprintln!("  ui       no framebuffer; the shell runs on the serial console");
            return;
        }
        for line in ui::deskcfg::pin_command(argument.trim()) {
            sprintln!("  ui {line}");
        }
        return;
    }
    if !ui::is_active() {
        sprintln!("  ui       no framebuffer; the shell runs on the serial console");
        return;
    }
    // Вид панели и «Пуска» (20.11): `ui taskbar dock left autohide`,
    // `ui start wide`.
    if let Some(words) = argument.trim().strip_prefix("taskbar") {
        ui::taskbar_command(words);
        return;
    }
    // «Оформление» и глубина цвета (20.11): `ui look simple`, `ui look depth 8`.
    if let Some(words) = argument.trim().strip_prefix("look") {
        ui::look::command(words);
        return;
    }
    // System desktop icons (24.11): `ui deskicons [show|hide|icon|label KEY …]`.
    if let Some(words) = argument.trim().strip_prefix("deskicons") {
        ui::deskicons::command(words);
        return;
    }
    // Тема значков (22.11): `ui icons glossy|crisp`.
    if let Some(words) = argument.trim().strip_prefix("icons") {
        ui::appicon::command(words);
        return;
    }
    if let Some(words) = argument.trim().strip_prefix("start") {
        ui::start_command(words);
        return;
    }
    // Фон экрана блокировки (24.11): `ui lockbg same|fossai|color RRGGBB|image PATH`.
    if let Some(words) = argument.trim().strip_prefix("lockbg") {
        ui::wallpaper::lock_command(words);
        return;
    }
    // 12.12: `ui rdplock 0|1` — the switch «Блокировать этот компьютер во
    // время удалённого сеанса» of Параметры (the same deed, `/etc/rdp.cfg`).
    if let Some(words) = argument.trim().strip_prefix("rdplock") {
        let on = !matches!(words.trim(), "0" | "off" | "no");
        match ui::settings::remote::apply(ui::settings::remote::RemoteDeed::Lock(on)) {
            Ok(what) => sprintln!("  ui rdplock: {what}"),
            Err(why) => sprintln!("  ui rdplock: FAILED {why}"),
        }
        return;
    }
    // Окно стола по просьбе программы (П3, 20.11): `ui open settings
    // network`, `ui open terminal` — «Администрирование», «Выполнить».
    if let Some(words) = argument.trim().strip_prefix("open") {
        match ui::open_command(words) {
            Ok(what) => sprintln!("  ui open: {what}"),
            Err(why) => sprintln!("  ui open: FAILED {why}"),
        }
        return;
    }
    // Notification centre (23.12): `ui notes [add|start|step|done|close|quiet|saving|hold …]`.
    if let Some(words) = argument.trim().strip_prefix("notes") {
        for line in ui::notes_command(words) {
            sprintln!("  ui notes: {line}");
        }
        return;
    }
    // The graceful ending as from «Пуск» (23.12, `shutdown-busy`): `ui power shutdown|restart`.
    if let Some(words) = argument.trim().strip_prefix("power ") {
        match words.trim() {
            "shutdown" => crate::power::request_graceful(false),
            "restart" => crate::power::request_graceful(true),
            _ => sprintln!("  ui power: shutdown|restart"),
        }
        return;
    }
    // Network components (21.12): `ui components [status|start|add <id>|remove <id>]`.
    if let Some(words) = argument.trim().strip_prefix("components") {
        match ui::netcomp::command(words) {
            Ok(what) => sprintln!("  ui components: {what}"),
            Err(why) => sprintln!("  ui components: FAILED {why}"),
        }
        return;
    }
    // First-run setup (29.11): `ui oobe [all]`.
    if let Some(words) = argument.trim().strip_prefix("oobe") {
        match ui::oobe_command(words) {
            Ok(()) => sprintln!("  ui oobe: ok"),
            Err(why) => sprintln!("  ui oobe: FAILED {why}"),
        }
        return;
    }
    // Keyboard layout now and in /etc/system.cfg (29.11): `ui keyboard us|ru`.
    if let Some(word) = argument.trim().strip_prefix("keyboard") {
        let layout = match word.trim() {
            "us" | "en" => crate::input::keymap::Layout::Us,
            "ru" => crate::input::keymap::Layout::Ru,
            _ => {
                sprintln!("  usage: ui keyboard us|ru (now {})", crate::input::keymap::layout().tag());
                return;
            }
        };
        crate::input::keymap::set_layout(layout);
        match crate::input::keymap::store_layout(layout) {
            Ok(()) => sprintln!("  ui keyboard: {} stored", layout.tag()),
            Err(err) => sprintln!("  ui keyboard: {} now, not stored: {err:?}", layout.tag()),
        }
        return;
    }
    // «Определить» (24.11): `ui identify [ms]` — number plates on the monitors.
    if let Some(word) = argument.trim().strip_prefix("identify") {
        ui::identify_monitors(word.trim().parse().unwrap_or(0));
        return;
    }
    // Масштаб стола на ходу (20.11): `ui scale auto|100|125|150|175|200`.
    if let Some(word) = argument.trim().strip_prefix("scale") {
        ui::scale_command(word.trim());
        return;
    }
    if argument.trim() == "reset" {
        ui::reset_timing();
        sprintln!("  ui       frame counters reset");
        return;
    }
    let (composed, rects, windows) = ui::stats();
    let (cols, rows) = ui::shell_size();
    sprintln!("  ui       {windows} windows, {composed} frames, {rects} rects");
    sprintln!("  shell    {cols}x{rows} characters");
    if let Some((x, y, visible)) = ui::pointer_state() {
        let (moves, merged) = input::pointer_stats();
        sprintln!(
            "  pointer  {x},{y} {}, {moves} reports, {merged} merged",
            if visible { "visible" } else { "hidden" }
        );
    }
    for line in ui::timing_lines() {
        sprintln!("  frame    {line}");
    }
}

/// Сыграть тон (фаза 67e): `beep [Гц] [мс]`, по умолчанию 440 Гц и секунда.
fn beep(argument: &str) {
    let mut words = argument.split_whitespace();
    let hz = words.next().and_then(|word| word.parse::<u32>().ok()).unwrap_or(440);
    let ms = words.next().and_then(|word| word.parse::<u32>().ok()).unwrap_or(1000);
    if !(20..=20_000).contains(&hz) || ms == 0 || ms > 10_000 {
        sprintln!("  beep     usage: beep [20..20000 Hz] [1..10000 ms]");
        return;
    }
    if !crate::sound::present() {
        sprintln!("  beep     no sound device on this machine");
        return;
    }
    let started = crate::time::uptime_ms();
    match crate::sound::play_tone(hz, ms) {
        Ok(()) => sprintln!(
            "  beep     played {hz} Hz for {ms} ms in {} ms",
            crate::time::uptime_ms().saturating_sub(started)
        ),
        Err(err) => sprintln!("  beep     failed: {err}"),
    }
}

/// Записать с микрофона (28.11): `mic [1..30 с] [файл.wav]` — вход HDA, по
/// умолчанию три секунды; в журнал — сколько кадров пришло, пик и RMS, файл —
/// WAV 48 кГц 16 бит стерео.
fn mic(argument: &str) {
    let mut words = argument.split_whitespace();
    let seconds = words.next().and_then(|word| word.parse::<u32>().ok()).unwrap_or(3);
    let target = words.next();
    if !(1..=30).contains(&seconds) {
        sprintln!("  mic      usage: mic [1..30 s] [file.wav]");
        return;
    }
    if !crate::sound::hda::capture_present() {
        sprintln!("  mic      no microphone or line input on this machine");
        return;
    }
    let want = seconds as usize * 48_000 * 4;
    let mut data = alloc::vec::Vec::new();
    if data.try_reserve_exact(want).is_err() {
        sprintln!("  mic      no memory for {seconds} s");
        return;
    }
    let slot = match crate::sound::hda::capture_start() {
        Ok(slot) => slot,
        Err(err) => {
            sprintln!("  mic      cannot start: {err}");
            return;
        }
    };
    let started = crate::time::uptime_ms();
    let deadline = started + u64::from(seconds) * 1000 + 2000;
    let mut chunk = [0u8; 4096];
    while data.len() < want && crate::time::uptime_ms() < deadline {
        let room = (want - data.len()).min(chunk.len());
        let got = crate::sound::hda::capture_read(slot, &mut chunk[..room]);
        if got == 0 {
            crate::sched::sleep_ms(10);
            continue;
        }
        data.extend_from_slice(&chunk[..got]);
    }
    crate::sound::hda::capture_stop(slot);
    let ms = crate::time::uptime_ms().saturating_sub(started);
    let frames = data.len() / 4;
    let (mut peak, mut squares) = (0u16, 0u64);
    for pair in data.chunks_exact(2) {
        let sample = i16::from_le_bytes([pair[0], pair[1]]);
        peak = peak.max(sample.unsigned_abs());
        squares += (i64::from(sample) * i64::from(sample)) as u64;
    }
    let rms = (squares / (frames as u64 * 2).max(1)).isqrt();
    sprintln!(
        "  mic      recorded {frames} frames ({}.{} s) in {ms} ms, peak {peak}, rms {rms}",
        frames / 48_000,
        frames % 48_000 * 10 / 48_000
    );
    let Some(target) = target else { return };
    let Some(path) = human_path(target) else { return };
    let mut wav = alloc::vec::Vec::with_capacity(44 + data.len());
    let size = data.len() as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&2u16.to_le_bytes()); // channels
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&size.to_le_bytes());
    wav.extend_from_slice(&data);
    let cred = user::session::credentials();
    let node = match fs::resolve_as(cred, &path, Access::WRITE) {
        Some(Ok(node)) => node.truncate(0).map(|()| node),
        Some(Err(VfsError::NotFound)) => match fs::create_as(cred, &path, 0o644) {
            Some(result) => result,
            None => return sprintln!("  no filesystem is mounted"),
        },
        Some(Err(err)) => Err(err),
        None => return sprintln!("  no filesystem is mounted"),
    };
    match node.and_then(|node| node.write_at(0, &wav).map(|_| ())) {
        Ok(()) => {
            fs::writeback_all();
            sprintln!("  mic      {} bytes of WAV written to {path}", wav.len());
        }
        Err(err) => sprintln!("  {path}: {err}"),
    }
}

/// Команда `lxstat [reset]`: на что программы Linux тратят время — системные
/// вызовы по убыванию суммарного времени (`crate::linux::profile`).
#[cfg(target_arch = "x86_64")]
fn linux_stat(argument: &str) {
    let reset = argument.trim() == "reset";
    let rows = crate::linux::profile::report(reset);
    let total: u64 = rows.iter().map(|row| row.2).sum();
    sprintln!("  linux calls: {} kinds, {} ms in all", rows.len(), total / 1_000_000);
    sprintln!(
        "  caches: blocks {} MiB, program pages {} MiB; kernel heap {} KiB free",
        crate::block::cache::held_frames() * 4 / 1024,
        crate::mm::pagecache::pages() * 4 / 1024,
        crate::mm::heap::stats().free / 1024
    );
    let poll = crate::linux::profile::POLL_LAST.load(core::sync::atomic::Ordering::Relaxed);
    sprintln!(
        "  last ready poll: pid {} fd {} ({}) events {:#x} revents {:#x}",
        poll >> 48,
        (poll >> 32) & 0xffff,
        *crate::linux::ipc::POLL_KIND.lock(),
        (poll >> 16) & 0xffff,
        poll & 0xffff
    );
    let (pipe, readers, writers) = *crate::linux::ipc::POLL_PIPE.lock();
    if pipe != 0 {
        sprintln!("  its pipe: {pipe:#x}, readers {readers}, writers {writers}");
    }
    sprintln!("     nr name               calls        ms   us/call  last");
    for (number, calls, nanos) in rows.iter().take(30) {
        sprintln!(
            "  {number:5} {:<16} {calls:9} {:9} {:9}  #{}",
            crate::linux::profile::name(*number),
            nanos / 1_000_000,
            nanos / 1_000 / (*calls).max(1),
            crate::linux::profile::last_caller(*number)
        );
    }
    if reset {
        sprintln!("  (counters reset)");
    }
}

/// Видеокарта NVIDIA, если есть (13.11): что за чип и в каком состоянии —
/// в терминал, чтобы на настоящей машине не нужна была серийная линия.
/// Мониторы (16.11): `outputs` — реестр выходов и раскладка стола;
/// `outputs set <номер> <w>x<h>[@<гц>] <x> <y>` — выставить выходу режим и
/// место (координаты реестра: основной в 0,0), `outputs off <номер>` —
/// погасить, `outputs primary <номер>` — сделать основным, `outputs restore`
/// — вернуть раскладку, сохранённую в «Параметрах». Заказ исполняет
/// стол; итог — строкой `desktop : layout applied` в журнале.
fn outputs(argument: &str) {
    use crate::display::outputs::{self as reg, default_mode};
    let list = reg::list();
    let mut words = argument.split_whitespace();
    let verb = words.next().unwrap_or("");
    if verb.is_empty() {
        if list.is_empty() {
            sprintln!("  outputs: none in the registry (one firmware screen)");
        }
        for (i, o) in list.iter().enumerate() {
            let (w, h, r) = o.current.unwrap_or((0, 0, 0));
            sprintln!(
                "  {i}: {:?} '{}' {}x{}@{}.{:03} at {},{}{}{}, {} mode(s)",
                o.backend,
                o.name,
                w,
                h,
                r / 1000,
                r % 1000,
                o.x,
                o.y,
                if o.enabled { "" } else { " off" },
                if o.primary { " primary" } else { "" },
                o.modes.len()
            );
        }
        let (dw, dh) = crate::ui::desktop_size();
        let (sw, sh) = crate::ui::screen_size();
        sprintln!("  desktop {dw}x{dh}, primary {sw}x{sh}");
        return;
    }
    // Сохранённая раскладка («Параметры → Дисплей → Сохранить») — та же,
    // что стол берёт при запуске.
    if verb == "restore" {
        match crate::ui::saved_layout() {
            Some(plan) => {
                sprintln!("  outputs: saved layout ({} output(s)) sent to the desktop", plan.len());
                crate::ui::apply_layout(plan);
            }
            None => sprintln!("  outputs: no saved layout for these monitors"),
        }
        return;
    }
    let index: Option<usize> = words.next().and_then(|n| n.parse().ok());
    let Some(index) = index.filter(|i| *i < list.len()) else {
        sprintln!("  outputs: which output? (see `outputs`)");
        return;
    };
    // План — вся раскладка: что не меняется, остаётся как в реестре.
    let mut plan: alloc::vec::Vec<crate::ui::LayoutEntry> = list
        .iter()
        .map(|o| {
            let (w, h, refresh_mhz) = default_mode(o);
            crate::ui::LayoutEntry {
                backend: o.backend,
                x: o.x,
                y: o.y,
                w,
                h,
                refresh_mhz,
                enabled: o.enabled && (o.surface.is_some() || o.primary),
                primary: o.primary,
            }
        })
        .collect();
    match verb {
        "set" => {
            let mode = words.next().unwrap_or("");
            let (size, hz) = mode.split_once('@').unwrap_or((mode, ""));
            let parsed = size.split_once('x').and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)));
            let Some((w, h)) = parsed else {
                sprintln!("  outputs: set <index> <w>x<h>[@<hz>] [<x> <y>]");
                return;
            };
            let entry = &mut plan[index];
            entry.w = w;
            entry.h = h;
            entry.refresh_mhz = hz.parse::<u32>().map_or(0, |hz| hz * 1000);
            entry.enabled = true;
            if let (Some(x), Some(y)) = (words.next().and_then(|v| v.parse().ok()), words.next().and_then(|v| v.parse().ok())) {
                entry.x = x;
                entry.y = y;
            }
        }
        "off" => plan[index].enabled = false,
        "primary" => {
            for (i, entry) in plan.iter_mut().enumerate() {
                entry.primary = i == index;
            }
            plan[index].enabled = true;
        }
        _ => {
            sprintln!("  outputs: unknown '{verb}' (set, off, primary)");
            return;
        }
    }
    sprintln!("  outputs: layout sent to the desktop");
    crate::ui::apply_layout(plan);
}

/// `amd`: что разведка (этап A1) узнала о видеокарте AMD — те же строки,
/// что ушли в журнал на загрузке.
fn amd(argument: &str) {
    // `amd vbios` — прочитать VBIOS Polaris из ПЗУ карты (пишет индексные
    // регистры SMC, поэтому не на загрузке, а по команде).
    // `amd smc` — состояние микроконтроллера питания Polaris (только чтение;
    // пишет лишь индекс косвенного доступа).
    // `amd smc start` — залить образ в SMC и запустить (ПИШЕТ в карту; только
    // по команде, образ берётся с флешки `FREEOS/AMD/SMC.BIN`).
    // `amd ucode` — загрузить микрокод RLC/CP/SDMA через SMC (ПИШЕТ в
    // видеопамять и просит SMC загрузить блоки; нужна работающая SMC).
    // `amd ring` — запустить CP и проверить кольцо GFX (ПИШЕТ в регистры CP и
    // видеопамять; нужны SMC, микрокод и апертура MC: `amd smc start`, `amd ucode`).
    // `amd gart` — включить GART для VMID0 и проверить доступ GPU к системной
    // памяти (ПИШЕТ в регистры MC/VM и видеопамять; нужно работающее кольцо).
    // `amd hw` — самопроверка бэкенда DRM: IB и compute-шейдер в VMID 1, видеопамять, очередь отправок.
    if argument.trim() == "hw" {
        for line in crate::display::amd::hw::selftest() {
            sprintln!("  amd: {line}");
        }
        return;
    }
    if argument.trim() == "gart" {
        for line in crate::display::amd::polaris_gart() {
            sprintln!("  amd: {line}");
        }
        return;
    }
    if argument.trim() == "ring" {
        for line in crate::display::amd::polaris_ring() {
            sprintln!("  amd: {line}");
        }
        return;
    }
    if argument.trim() == "ucode" {
        for line in crate::display::amd::polaris_ucode() {
            sprintln!("  amd: {line}");
        }
        return;
    }
    if argument.trim() == "smc start" {
        for line in crate::display::amd::polaris_smc_start() {
            sprintln!("  amd: {line}");
        }
        return;
    }
    if argument.trim() == "smc" {
        for line in crate::display::amd::polaris_smc() {
            sprintln!("  amd: {line}");
            crate::kprintln!("  amdgpu      : smc: {line}");
        }
        return;
    }
    if argument.trim() == "vbios" {
        for line in crate::display::amd::polaris_vbios() {
            sprintln!("  amd: {line}");
            // И в журнал ядра: он попадает в `\FREEOS\LOG.TXT` живой флешки, а
            // вывод оболочки после перезагрузки пропадает (19.11, Роман).
            crate::kprintln!("  amdgpu      : vbios: {line}");
        }
        return;
    }
    let lines = crate::display::amd::report();
    if lines.is_empty() {
        sprintln!("  amd: no AMD display card found");
        return;
    }
    for line in lines {
        sprintln!("  amd: {line}");
    }
    crate::kprintln!("  amdgpu      : (amd command run: report shown on screen)");
}

fn gpu(argument: &str) {
    // Этап 5 (15.11): запуск GSP-RM; число — размер кучи WPR2 в МиБ,
    // `check` — только разобрать прошивку (работает и без карты).
    // Этап 6 (16.11): свой режим на мониторах DisplayPort через GSP-RM, затем
    // стол переезжает на картинку основного монитора.
    if argument == "display" {
        for line in crate::display::nvidia_disp::modeset(&[]) {
            sprintln!("  gpu: {line}");
        }
        if let Some((w, h)) = crate::display::nvidia_disp::primary_size() {
            crate::ui::request_mode(w, h);
            sprintln!("  gpu: desktop moves to {w}x{h}");
        }
        return;
    }
    // 18.11: выгрузить GSP-RM и снять WPR2 — то же, что делает перезагрузка
    // (проверка без перезагрузки). 19.11: следом GSP-RM поднимается снова
    // и мониторы зажигаются (иначе экран чёрный — головы разобрал RM);
    // `gpu unload off` — оставить выгруженным (дальше `gpu gsp`, `gpu display`).
    if argument == "unload" || argument == "unload off" {
        if let Some((lo, hi)) = crate::display::nvidia::wpr2_now() {
            sprintln!("  gpu: before: WPR2 {lo:#010x}..{hi:#010x}, GSP-RM {}", if crate::display::nvidia_gsp::running() { "running" } else { "not running" });
        }
        for line in crate::display::nvidia_gsp::unload("gpu unload") {
            sprintln!("  gpu: {line}");
        }
        if let Some((lo, hi)) = crate::display::nvidia::wpr2_now() {
            sprintln!("  gpu: after: WPR2 {lo:#010x}..{hi:#010x} ({})", if hi >> 4 == 0 { "not set" } else { "SET" });
        }
        if argument == "unload" {
            for line in crate::display::nvidia_gsp::restart("gpu unload") {
                sprintln!("  gpu: {line}");
            }
        }
        crate::usb::stick_log::flush_now();
        return;
    }
    // 20.11: проверка игры на видеокарте одной командой (GSP, мониторы,
    // каналы, узел DRM, vkprobe/vkcube/D3D9/TMNF на NVK) — в фоне, итог —
    // строки `gametest:` в журнале.
    if argument == "gametest" || argument.starts_with("gametest ") {
        let rest = argument.trim_start_matches("gametest");
        sprintln!("  gpu: {}", crate::display::nvidia_gametest::start(rest));
        // Без `bg` — ждать и печатать ход проверки в это окно. Первая
        // вкладка разбирает весь ввод стола, поэтому, пока ждём, ввод
        // раздаётся как в `foreground` (иначе мышь и клавиатура стола
        // замерли бы на всю проверку); Ctrl+C — перестать ждать (проверка
        // идёт дальше в фоне).
        if !rest.split_whitespace().any(|w| w == "bg") {
            let me = sched::session();
            let primary = me == 0;
            let mut status_at = 0u64;
            'wait: loop {
                for line in crate::display::nvidia_gametest::drain() {
                    sprintln!("  {line}");
                }
                if !crate::display::nvidia_gametest::running() {
                    break;
                }
                let seen = input_seq(primary, me);
                if primary && ui::is_active() && ui::hover_pending() {
                    ui::hover_tick();
                }
                let now = time::uptime_ms();
                if ui::animating() || now.saturating_sub(status_at) >= STATUS_PERIOD_MS {
                    status_at = now;
                    if primary {
                        update_status();
                    }
                    ui::shell_status(Some("gpu gametest · идёт"));
                }
                while let Some(event) = if primary { next_pointer() } else { None } {
                    ui::dispatch_pointer(event);
                }
                while let Some(event) = next_key(primary, me) {
                    if tty::is_interrupt(event) {
                        sprintln!("^C");
                        sprintln!("  gpu: gametest goes on in the background ('gametest:' lines in the log)");
                        break 'wait;
                    }
                }
                let period = if ui::animating() { FRAME_PERIOD_MS } else { POLL_PERIOD_MS };
                let deadline = time::uptime_ms() + period;
                if primary {
                    sched::block_on_input(deadline, || input::sequence() != seen);
                } else {
                    sched::block_on_input(deadline, || session::seq(me) != seen);
                }
            }
            ui::shell_status(None);
            for line in crate::display::nvidia_gametest::drain() {
                sprintln!("  {line}");
            }
        }
        return;
    }
    if argument == "gsp" || argument.starts_with("gsp ") {
        for line in crate::display::nvidia_gsp::boot_gsp(argument.trim_start_matches("gsp")) {
            sprintln!("  gpu: {line}");
        }
        return;
    }
    // NVK поверх GSP-RM (18.11, WP-A): `gpu info` — веха M1 (арены
    // видеопамяти, движки, GPC/TPC, PTIMER); `gpu nvktest [ce|gr]
    // [skip-pdes]` — веха M2 (канал, объект копирования, копия 1 МиБ через
    // GPU). Строки `nvgpu:` идут и в журнал на флешке.
    if argument == "info" || argument == "nvktest" || argument.starts_with("nvktest ") {
        let log = if argument == "info" {
            crate::display::nvidia_rm_chan::info_report()
        } else {
            crate::display::nvidia_rm_chan::nvktest(argument.trim_start_matches("nvktest"))
        };
        for line in log {
            sprintln!("  gpu: {line}");
        }
        crate::usb::stick_log::flush_now();
        return;
    }
    let Some(card) = crate::display::nvidia::found() else {
        sprintln!("  gpu: no NVIDIA card found");
        return;
    };
    // Этап 4 (15.11): первая запись в карту — только по прямой просьбе.
    if argument == "boot" {
        for line in crate::display::nvidia::boot_fwsec() {
            sprintln!("  gpu: {line}");
        }
        return;
    }
    if !argument.is_empty() {
        sprintln!("  usage: gpu [boot | gsp [heap MiB] | unload [off] | display | info | nvktest [ce|gr] [skip-pdes] [token-rm|token-calc|token-dbcfg] | gametest [force|kernel] [-- script args]]   (boot = FWSEC-FRTS; gsp = start GSP-RM; unload = stop GSP-RM, release WPR2 and start it again; info/nvktest = NVK self-tests; gametest = the whole GPU game check into the log)");
        return;
    }
    let (chip, revision) = crate::display::nvidia::chip_of(card.boot0, card.boot42);
    sprintln!(
        "  gpu: NVIDIA {} {} rev {:02x}, PCI {:02x}:{:02x}.{} device {:04x} rev {:02x}",
        crate::display::nvidia::family(chip >> 4),
        crate::display::nvidia::chip_name(chip),
        revision,
        card.bus,
        card.slot,
        card.function,
        card.device,
        card.revision
    );
    sprintln!("  gpu: BOOT_0 {:#010x}, BOOT_42 {:#010x}, BAR0 {:#x}", card.boot0, card.boot42, card.bar0);
    sprintln!("  gpu: local memory range {:#010x}, WPR2 {:#010x}..{:#010x}", card.memory_range, card.wpr2.0, card.wpr2.1);
    if let Some(bytes) = crate::display::nvidia::vram_bytes(card.memory_range) {
        sprintln!("  gpu: video memory {} MiB", bytes >> 20);
    }
    for line in crate::display::nvidia::vbios_report() {
        sprintln!("  gpu: {line}");
    }
}

fn tasks() {
    // Планировщик печатает сам, через `kprintln!`, то есть в serial и (пока
    // композитор не поднят) на экран. Дублировать его вывод в окно здесь нечем:
    // формат он держит внутри себя, а отдавать его строками наружу ради одной
    // команды — менять контракт планировщика под оболочку.
    sprintln!("  (task list goes to the serial console)");
    sched::dump();
}

/// Кто из устройств будит систему прерыванием, а кто только обещал.
///
/// Команда отвечает на вопрос, на который зелёный сценарий не отвечает: строка
/// в журнале говорит лишь, что вектор **настроен**, а пришёл ли по нему хоть
/// один сигнал — видно только здесь. Источник без прерываний работает: ожидание
/// у него живёт на сроке, то есть ровно так же, как жил бы опрос, — и стоит
/// сказать это словами, а не оставить нулём в столбике.
///
/// Без аргумента печатаются все занятые источники, с аргументом — один
/// названный. Второе нужно стенду: проверять одну строку про один источник
/// надёжнее, чем вычитывать таблицу.
fn interrupt_wakes(argument: &str) {
    let wanted = argument.trim();
    let mut shown = 0;
    for (source, calls, woken) in irq::wakes() {
        let name = irq::source::name(source);
        // Незанятые номера пропускаются: печатать пустые строки ради симметрии
        // значит прятать занятые среди них.
        if name == "unknown" {
            continue;
        }
        if !wanted.is_empty() && wanted != name {
            continue;
        }
        shown += 1;
        if calls == 0 {
            sprintln!("  irq         : {name} never interrupted; waiting there falls back to the deadline");
        } else {
            sprintln!("  irq         : {name} woke the system {calls} time(s), {woken} task wake-up(s)");
        }
    }
    if shown == 0 {
        sprintln!("  irq         : no such interrupt source");
    }
    if !wanted.is_empty() {
        return;
    }
    // Линии отдельной строкой: у них есть вопрос, которого нет у MSI, — сколько
    // раз линия сработала **вообще**, считая разы, когда никто не признал
    // сигнал своим. Разойтись эти числа могут только в одну сторону, зато в
    // самую опасную.
    for (gsi, users, calls) in crate::irq::routing::shared_lines() {
        sprintln!("  irq         : line GSI {gsi}: {users} device(s), {calls} interrupt(s)");
        // Вход I/O APIC как есть (фаза 68i): вектор, полярность, уровень,
        // маска, `Remote IRR` (бит 14) и признак доставки (бит 12).
        #[cfg(target_arch = "x86_64")]
        if let Some((low, high)) = crate::arch::input::gsi_entry(gsi) {
            sprintln!(
                "                vector {:#04x}, {}, active {}, {}{}{}, destination {:#04x} ({low:#010x} {high:#010x})",
                low & 0xFF,
                if low & (1 << 15) != 0 { "level" } else { "edge" },
                if low & (1 << 13) != 0 { "low" } else { "high" },
                if low & (1 << 16) != 0 { "masked" } else { "unmasked" },
                if low & (1 << 14) != 0 { ", remote IRR set" } else { "" },
                if low & (1 << 12) != 0 { ", delivery pending" } else { "" },
                high >> 24
            );
        }
    }
}

/// От чьего имени система запускает программы.
///
/// Оболочка при этом исполняется в кольце ноль, и её собственные `cat` и `ls`
/// никаких прав не спрашивают. Так и должно быть: проверять код, который в
/// любом случае может прочитать диск сектор за сектором, значит изображать
/// границу там, где её нет. Настоящая граница — системный вызов, и она видна по
/// тому, что `run /bin/perms` получает отказы там, где `cat` их не получает.
fn whoami() {
    let cred = user::session::credentials();
    user::session::with_name(|name| {
        if name.is_empty() {
            sprintln!("  root ({cred}); no account was read from /etc/passwd");
        } else {
            sprintln!("  {name} ({cred})");
        }
    });
    sprintln!("  programs run with these credentials; the shell itself runs in the kernel");
}

/// Слово вида `NAME=значение` в начале команды (как в sh: переменная
/// окружения для одной программы).
fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            !name.is_empty() && !name.starts_with(|ch: char| ch.is_ascii_digit()) && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        }
        None => false,
    }
}

/// Первая `|` строки вне двойных кавычек (их понимает и разбор аргументов
/// программы, `user::launch_words`).
fn split_pipe(line: &str) -> Option<(&str, &str)> {
    let mut quoted = false;
    for (at, ch) in line.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            '|' if !quoted => return Some((&line[..at], &line[at + 1..])),
            _ => {}
        }
    }
    None
}

/// Команда как строка запуска (10.12): имя без пути ищется так же, как у
/// одиночной команды ([`find_program`]), а `NAME=значение` в начале становится
/// окружением программы — через `env` корня Debian (`VAR=1 bash` = `env VAR=1
/// /opt/debian/bin/bash`), как в sh. Что не программа, остаётся как есть.
fn resolve_command(command: &str) -> String {
    let mut rest = command.trim();
    let mut assigns: alloc::vec::Vec<&str> = alloc::vec::Vec::new();
    loop {
        let (word, tail) = rest.split_once(' ').unwrap_or((rest, ""));
        if is_assignment(word) {
            assigns.push(word);
            rest = tail.trim_start();
        } else {
            break;
        }
    }
    let (name, tail) = rest.split_once(' ').map_or((rest, ""), |(name, tail)| (name, tail.trim_start()));
    let program = if name.is_empty() || name.contains('/') {
        String::from(rest)
    } else {
        match find_program(name) {
            Some(path) if tail.is_empty() => path,
            Some(path) => alloc::format!("{path} {tail}"),
            None => String::from(rest),
        }
    };
    if assigns.is_empty() {
        return program;
    }
    match find_program("env") {
        Some(env) => alloc::format!("{env} {} {program}", assigns.join(" ")),
        None => String::from(command),
    }
}

/// Запустить программу вне ядра.
///
/// Программа исполняется отдельной задачей, поэтому «в фоне» — это не режим, а
/// просто отсутствие ожидания: с `-b` оболочка возвращает приглашение сразу и
/// продолжает отвечать, пока программа считает. Без `-b` она ждёт завершения,
/// уступая процессор, — то есть ждёт так же, как ждала бы любая другая задача.
///
/// Строку об окончании печатает сама задача программы, а не оболочка: у
/// фоновой программы к тому моменту никакой оболочки может уже и не быть.
fn run_program(argument: &str) {
    let expanded = expand_tilde(argument);
    let argument = expanded.as_str();
    let (line, background) = match argument.strip_prefix("-b ") {
        Some(rest) => (rest.trim(), true),
        None => (argument, false),
    };
    if line.is_empty() {
        sprintln!("  usage: run [-b] <path> [args]");
        return;
    }
    // Вертикальная черта — это канал, и разбирает её оболочка, а не ядро:
    // ядру предъявляют уже готовые концы. Черта внутри кавычек (`bash -c
    // "curl … | bash"`) принадлежит программе, а не оболочке (10.12). Одна
    // черта, а не сколько угодно: конвейер из трёх звеньев потребовал бы держать
    // список задач и их концов, а проверять его было бы нечем.
    //
    // `run -b fossai-obs --gpu`: имя без пути ищется, как у команды (24.11), и
    // у **обоих** звеньев конвейера (`curl … | bash`, 10.12): `bash` — это
    // `/opt/debian/bin/bash`, а не `/bin/bash`, которого у системы нет.
    if let Some((left, right)) = split_pipe(line) {
        run_pipeline(&resolve_command(left.trim()), &resolve_command(right.trim()), background);
        return;
    }
    let resolved = resolve_command(line);
    let line = resolved.as_str();
    // Всё, что после пути, уезжает программе как аргументы; разбирает строку
    // сама задача, которой предстоит их получить. Оболочка здесь ничего не
    // разбирает намеренно: путь ей нужен только для сообщения об ошибке.
    let path = line.split_whitespace().next().unwrap_or(line);

    match user::spawn(line, user::session::credentials()) {
        Ok(id) => {
            if background {
                sprintln!("  {path}: started as {id}");
            } else {
                foreground(id, line);
            }
        }
        Err(err) => sprintln!("  {path}: {err}"),
    }
}

/// `clip`: the system clipboard (24.11) - show, set text, set files.
fn clip_command(argument: &str) {
    let (verb, rest) = argument.split_once(' ').unwrap_or((argument, ""));
    match verb {
        "" => {
            let text = crate::ui::clipboard::text();
            let shown: String = text.chars().take(200).map(|ch| if ch == '\n' { '|' } else { ch }).collect();
            sprintln!("  clip text: {shown} ({} chars)", text.chars().count());
            match crate::ui::clipboard::files() {
                Some((files, cut)) => sprintln!("  clip files: {} ({}){}", files.join(" "), files.len(), if cut { " cut" } else { "" }),
                None => sprintln!("  clip files: none"),
            }
            // 28.11, «Ножницы»: a picture (PNG).
            match (crate::ui::clipboard::image_size(), crate::ui::clipboard::image_png()) {
                (Some((w, h)), Some(png)) => sprintln!("  clip image: {w}x{h}, {} bytes PNG", png.len()),
                _ => sprintln!("  clip image: none"),
            }
        }
        "check" => sprintln!("  {}", crate::ui::snip::shell("check")),
        "set" => {
            crate::ui::set_clipboard(String::from(rest));
            sprintln!("  clip: text set ({} chars)", rest.chars().count());
        }
        "files" | "cut" => {
            let paths: alloc::vec::Vec<String> = rest.split_whitespace().map(String::from).collect();
            sprintln!("  clip: {} file(s) {}", paths.len(), if verb == "cut" { "cut" } else { "copied" });
            crate::ui::clipboard::set_files(paths, verb == "cut");
        }
        _ => sprintln!("  usage: clip | clip set TEXT | clip files PATH... | clip cut PATH... | clip check"),
    }
}

/// Запустить две программы, соединив вывод первой со вводом второй.
///
/// # Почему оболочка не держит концов
///
/// Потому что конец канала жив, пока жив хоть один его дескриптор. Оболочка,
/// оставившая себе пишущий конец, была бы тем самым живым писателем, которого
/// ждёт `wc`, — и `wc` не дождался бы конца файла никогда. Здесь концы
/// **отдаются** задачам целиком, поэтому забыть их закрыть невозможно: у
/// оболочки их просто нет.
fn run_pipeline(left: &str, right: &str, background: bool) {
    if left.is_empty() || right.is_empty() {
        sprintln!("  usage: run <path> [args] | <path> [args]");
        return;
    }

    let (reader, writer) = match user::pipe::create() {
        Ok(ends) => ends,
        Err(_) => {
            sprintln!("  pipe: not enough memory");
            return;
        }
    };

    let cred = user::session::credentials();
    let producer = match user::spawn_streams(left, cred, false, None, Some(writer)) {
        Ok(id) => id,
        Err(err) => {
            sprintln!("  {}: {err}", first_word(left));
            return;
        }
    };
    let consumer = match user::spawn_streams(right, cred, false, Some(reader), None) {
        Ok(id) => id,
        Err(err) => {
            // Первая уже запущена и пишет в канал, у которого не стало
            // читателя. Она об этом узнает — запись вернёт ей отказ, — и это
            // лучше, чем оставить её писать в пустоту молча.
            sprintln!("  {}: {err}", first_word(right));
            sprintln!("  {producer}: its output has nowhere to go now");
            return;
        }
    };

    if background {
        sprintln!("  pipeline: {producer} | {consumer}");
        return;
    }
    // Ждём **вторую**: она печатает то, ради чего конвейер и запущен. Первая
    // закончится сама — либо дописав, либо получив отказ, когда читателя не
    // станет.
    foreground(consumer, right);
}

/// Первое слово строки — для сообщения об ошибке.
fn first_word(line: &str) -> &str {
    line.split_whitespace().next().unwrap_or(line)
}

/// Дождаться программы переднего плана, отдавая ей всё, что набирают.
///
/// # Почему нельзя просто `sched::wait`
///
/// Потому что ждущая задача не разбирает очередь ввода, а разбирает её только
/// оболочка. Уснув на завершении программы, она перестала бы доставлять
/// нажатия — и программа, попросившая строку, не получила бы ни байта. До этой
/// фазы это было незаметно ровно потому, что читать программа не умела.
///
/// Поэтому оболочка остаётся на посту: разбирает очередь, отдаёт разобранное
/// терминалу и засыпает — но на **вводе**, а не на задаче, и с коротким сроком,
/// чтобы заметить, что программа закончилась.
///
/// # Кому достаётся нажатие
///
/// Сначала рабочему столу: его сочетания (`Alt+Tab`, `Alt+F4`, меню) работают и
/// поверх программы, потому что окна — это система, а не собственность
/// программы. Дальше — только если фокус на окне терминала: клавиша, набранная
/// в окне файлового менеджера, к программе отношения не имеет.
///
/// `label` — что выполняется: пока ждём, оно стоит в заголовке окна
/// терминала и на кнопке панели вместе с секундами (терминал T4), а после
/// долгой команды её время печатается серым.
fn foreground(id: sched::TaskId, label: &str) {
    tty::set_foreground(Some(id));
    let started = time::uptime_ms();
    // Имя — программа без пути и первый аргумент: `pkg install`, а не весь
    // путь к пакету.
    let short = {
        let mut words = label.split_whitespace();
        let program = words.next().unwrap_or(label);
        let program = program.rsplit('/').next().unwrap_or(program);
        match words.next() {
            Some(argument) => alloc::format!("{program} {argument}"),
            None => String::from(program),
        }
    };
    // Строка редактора нужна только в построчном режиме; в прямом байты уезжают
    // в терминал сразу.
    let mut editor = LineEditor::new();
    let mut status_at = 0u64;

    let me = sched::session();
    let primary = me == 0;
    let mut killed = false;
    while running(id) {
        let seen = input_seq(primary, me);
        if !primary && session::closing(me) && !killed {
            killed = true;
            let _ = user::request_kill(id);
        }

        let now = time::uptime_ms();
        // Пока идёт анимация, стол собирает кадр на каждом витке: полёт окна
        // живёт по часам, а не по событиям, и без этого кадров между двумя
        // касаниями не было бы вовсе.
        if primary && ui::is_active() && ui::hover_pending() {
            ui::hover_tick();
        }
        if primary && ui::select_scroll_pending() {
            ui::select_scroll_tick();
        }
        if primary {
            ui::terminal_tick();
            session::tick();
        }
        if ui::animating() || now.saturating_sub(status_at) >= STATUS_PERIOD_MS {
            status_at = now;
            if primary {
                update_status();
            }
            // Без счётчика секунд: подпись, меняющаяся раз в секунду, —
            // перестройка панели и кадр стола каждую секунду, пока идёт
            // программа, а программе (игре со звуком) нужен процессор.
            // Сколько шло, оболочка скажет после.
            ui::shell_status(Some(&alloc::format!("{short} · идёт")));
        }

        if primary {
            for request in ui::take_tab_requests() {
                match request {
                    ui::TabRequest::New => session::open(),
                    ui::TabRequest::Duplicate(tab) => session::open_from(Some(tab)),
                    ui::TabRequest::Close(tab) => session::close(tab),
                }
            }
        }
        while let Some(event) = if primary { next_pointer() } else { None } {
            ui::dispatch_pointer(event);
        }

        while let Some(event) = next_key(primary, me) {
            // Ctrl+C проверяется до всего остального и в обоих режимах:
            // полноэкранная программа, ушедшая в цикл, иначе не снималась бы
            // ничем, кроме перезагрузки.
            if tty::is_interrupt(event) {
                sprintln!("^C");
                let _ = user::request_kill(id);
                continue;
            }

            if tty::is_raw() {
                let mut bytes = [0u8; tty::MAX_ENCODED];
                let len = tty::encode(event, &mut bytes);
                // Enter of a Linux program without ICRNL (Node raw mode) is `\r`.
                if len == 1 && bytes[0] == b'\n' && tty::enter_is_cr() {
                    bytes[0] = b'\r';
                }
                if len > 0 {
                    tty::push(&bytes[..len]);
                }
                continue;
            }

            match editor.handle(event, &mut Out) {
                Edit::Submitted => {
                    // Перевод строки уезжает вместе со строкой: программа,
                    // читающая построчно, отличает конец строки именно по нему,
                    // а не по тому, что байты кончились.
                    // В куче (14.12): строка до 4 КиБ на стеке задачи в 64 КиБ.
                    let mut line = alloc::vec::Vec::with_capacity(editor.len() + 1);
                    line.extend_from_slice(editor.as_str().as_bytes());
                    line.push(b'\n');
                    tty::push(&line);
                    editor.clear();
                }
                Edit::EndOfInput => tty::push_eof(),
                Edit::Full => {
                    ui::cancel_paste();
                    sprintln!();
                    sprintln!("  the line is full ({} bytes)", input::line::MAX_LINE);
                }
                Edit::Cancelled | Edit::Unhandled(_) | Edit::Ignored | Edit::Inserted
                | Edit::Erased | Edit::Moved => {}
            }
        }

        // Срок сна короткий и намеренно: программа могла закончиться, пока
        // никто ничего не набирал, и узнать об этом можно только проснувшись.
        //
        // Условие спрашивает **только** про ввод, хотя проснуться хочется и на
        // завершении программы. Причина жёсткая: замыкание исполняется под
        // локом планировщика, а `running` берёт тот же лок — и `SpinLock` здесь
        // не перевходим, то есть это была бы не задержка, а вечное зависание с
        // запрещёнными прерываниями. Цена отказа — до `POLL_PERIOD_MS`
        // задержки перед возвратом приглашения, и она незаметна.
        // Во время анимации — кадр в шестнадцать миллисекунд, иначе прежний
        // опрос: будить стол чаще без дела значит отнимать процессор у всех.
        let period = if ui::animating() || ui::paste_pending() || ui::select_scroll_pending() { FRAME_PERIOD_MS } else { POLL_PERIOD_MS };
        // Срок — во времени, а не в тиках: тики теряются (см.
        // `sched::block_on_irq_until`).
        let deadline = time::uptime_ms() + period;
        if primary {
            sched::block_on_input(deadline, || input::sequence() != seen);
        } else {
            sched::block_on_input(deadline, || session::seq(me) != seen);
        }
    }

    // Строка, набранная наполовину к моменту, когда программа закончилась,
    // уезжает в терминал — оттуда её заберёт оболочка и допишет то, что человек
    // ещё набирает. Редактор здесь свой, локальный, и бросить его вместе с
    // набранным значило бы съесть начало следующей команды: хвост приехал бы
    // уже в редактор оболочки, и `run /bin/crash` превратился бы в `/crash`.
    // Ровно это и происходило.
    if !editor.is_empty() {
        tty::push(editor.as_str().as_bytes());
    }
    tty::set_foreground(None);
    ui::shell_status(None);
    // Код — как его показывает bash: снятая программа — 130 (Ctrl+C), убитая
    // ядром — 139 (как от SIGSEGV).
    let exited = EXITED[sched::session()].lock().filter(|(task, _)| *task == id).map(|(_, code)| code);
    if let Some(code) = exited {
        let shown = match code {
            user_abi::EXIT_KILLED => 130,
            user_abi::EXIT_FAULTED => 139,
            code => code,
        };
        LAST_EXIT[sched::session()].store(shown, core::sync::atomic::Ordering::Relaxed);
    }
    let spent = time::uptime_ms().saturating_sub(started);
    if spent >= 2000 {
        sprintln!("\x1b[90m  {short}: {}.{} с\x1b[0m", spent / 1000, spent % 1000 / 100);
    }
}

/// Чем кончился разбор остатка терминала.
enum Replay {
    /// Ничего не осталось — приглашение печатает вызывающий.
    Nothing,
    /// Что-то выполнено, приглашение уже напечатано.
    Ran,
    /// Одна из команд закончила сеанс.
    Finished,
}

/// Разобрать то, что осталось в терминале от программы переднего плана.
///
/// Законченные строки исполняются как команды, незаконченный хвост уезжает в
/// редактор — без повторного эха: на экране эти байты уже есть, их напечатал
/// редактор, когда человек их набирал.
/// # Почему это цикл
///
/// Отложенная команда может сама оказаться программой переднего плана, и пока
/// та работает, в терминал успевает лечь следующая строка. Разобрав остаток
/// один раз, оболочка оставила бы её лежать до ближайшего Enter — которого
/// человек уже нажал, а стенд не нажмёт вовсе. Поэтому после каждой выполненной
/// команды терминал спрашивается заново.
fn replay_pending(editor: &mut LineEditor) -> Replay {
    let mut ran = false;

    loop {
        let mut pending = alloc::vec![0u8; input::line::MAX_LINE];
        let taken = tty::take_all(&mut pending);
        if taken == 0 {
            break;
        }

        let mut executed = false;
        let mut start = 0;
        for at in 0..taken {
            if pending[at] != b'\n' {
                continue;
            }
            // Хвост, набранный до этой строки, — её начало: человек набирал
            // одну команду, а прервало её только то, что программа в этот
            // момент закончилась.
            let head = editor.as_str();
            let mut line = alloc::vec![0u8; input::line::MAX_LINE];
            let mut len = head.len().min(line.len());
            line[..len].copy_from_slice(&head.as_bytes()[..len]);
            let tail = &pending[start..at];
            let room = line.len() - len;
            let copy = tail.len().min(room);
            line[len..len + copy].copy_from_slice(&tail[..copy]);
            len += copy;
            editor.clear();

            let text = core::str::from_utf8(&line[..len]).unwrap_or("");
            executed = true;
            if run_command(text) {
                return Replay::Finished;
            }
            show_prompt(editor);
            start = at + 1;
        }

        // Незаконченный хвост уезжает в редактор: следующий виток либо допишет
        // его набранным, либо снова возьмёт отсюда, если команда была
        // выполнена и терминал успел наполниться заново.
        editor.preload(&pending[start..taken]);
        if !executed {
            break;
        }
        ran = true;
    }

    if ran { Replay::Ran } else { Replay::Nothing }
}

/// Исполняется ли ещё задача с этим номером.
///
/// Отсутствие задачи считается завершением: слот мог быть уже переиспользован,
/// и ждать её дольше значило бы ждать вечно.
fn running(id: sched::TaskId) -> bool {
    matches!(
        sched::lookup(id),
        Some((_, state)) if state != sched::TaskState::Finished
    )
}

/// Записать строку в файл, создав его или заменив содержимое.
///
/// Права проверяются как у программы — от имени сеанса, а не от имени ядра.
/// Оболочка исполняется в кольце ноль и могла бы писать мимо проверок; делать
/// так значило бы, что `echo > /root/x` от обычного пользователя проходит там,
/// где `run /bin/save` получает отказ.
fn save(path: &str, text: &str) {
    if path.is_empty() {
        sprintln!("  usage: echo <text> > <path>");
        return;
    }
    let cred = user::session::credentials();

    // Существующий файл открывается и обрезается, отсутствующий создаётся.
    // Порядок именно такой: `create` на существующем имени — это отказ
    // «занято», и подменять им «перезаписать» значило бы врать про причину.
    let node = match fs::resolve_as(cred, path, Access::WRITE) {
        Some(Ok(node)) => Some(node),
        Some(Err(VfsError::NotFound)) => None,
        Some(Err(err)) => {
            sprintln!("  {path}: {err}");
            return;
        }
        None => {
            sprintln!("  no filesystem is mounted");
            return;
        }
    };

    let node = match node {
        Some(node) => match node.truncate(0) {
            Ok(()) => node,
            Err(err) => {
                sprintln!("  {path}: {err}");
                return;
            }
        },
        None => match fs::create_as(cred, path, 0o644) {
            Some(Ok(node)) => node,
            Some(Err(err)) => {
                sprintln!("  {path}: {err}");
                return;
            }
            None => {
                sprintln!("  no filesystem is mounted");
                return;
            }
        },
    };

    // Перевод строки дописывается: файл без него — это строка, которую всякая
    // читающая программа склеит со следующей.
    let mut line = String::from(text);
    line.push('\n');
    match node.write_at(0, line.as_bytes()) {
        Ok(written) => {
            // На носитель сразу, как у родных программ (`syscall::settled`):
            // отложенная запись тома (фаза 74) иначе держала бы строку в
            // памяти до пяти секунд, и сброс машины её терял (сценарий
            // `power`, 31.10).
            fs::writeback_all();
            sprintln!("  wrote {written} bytes to {path}");
        }
        Err(err) => sprintln!("  {path}: {err}"),
    }
}

/// Снять программу по номеру задачи.
///
/// Номер принимается и с решёткой, и без: `tasks` печатает `#5`, и требовать от
/// человека стирать символ, который система сама же и показала, — придирка.
///
/// Оболочка сообщает только о том, что просьба принята. О том, что программа
/// снята, скажет ядро, и скажет тогда, когда это действительно произойдёт: между
/// просьбой и снятием — возврат снимаемой задачи в третье кольцо, то есть
/// событие, которого оболочка не ждёт.
fn kill(argument: &str) {
    let text = argument.strip_prefix('#').unwrap_or(argument);
    let Ok(raw) = text.parse::<u32>() else {
        // По имени программы (03.12): `kill edudrv` — номер задачи заранее не
        // знает ни человек, ни стенд, а снять упавший драйвер и посмотреть,
        // как `drvd` его поднимет, надо обоим. Снимаются все с таким именем.
        let mut asked = 0usize;
        for task in sched::snapshot() {
            let Some((path, _)) = user::program_facts(task.slot) else { continue };
            if path.rsplit('/').next() == Some(text) && user::request_kill(task.id).is_ok() {
                sprintln!("  kill: {} ({path}) asked to stop", task.id);
                asked += 1;
            }
        }
        if asked == 0 {
            sprintln!("  kill: '{argument}' is neither a task number nor a running program");
        }
        return;
    };

    let id = sched::TaskId::new(raw);
    match user::request_kill(id) {
        Ok(()) => sprintln!("  kill: {id} asked to stop"),
        Err(err) => sprintln!("  kill: task {id} {err}"),
    }
}

/// Перечислить каталог.
fn list(path: &str) {
    match fs::list(path) {
        Some(Ok(entries)) => {
            if entries.is_empty() {
                sprintln!("  {path}: empty");
                return;
            }
            // Права и владелец печатаются всегда, а не только там, где они
            // настоящие: на FAT32 они выдуманы значениями по умолчанию, и
            // одинаковые числа во всех строках — это и есть видимая разница
            // между двумя файловыми системами.
            for entry in entries {
                let name = match entry.kind {
                    NodeKind::Directory => alloc::format!("{}/", entry.name),
                    NodeKind::File => entry.name.clone(),
                };
                sprintln!(
                    "  {:04o} {:>4}:{:<4} {:>9}  {}  {}",
                    entry.mode,
                    entry.uid,
                    entry.gid,
                    entry.size,
                    time::stamp_text(entry.mtime),
                    name,
                );
            }
        }
        Some(Err(err)) => sprintln!("  {path}: {err}"),
        None => sprintln!("  no filesystem is mounted"),
    }
}

/// `ls -l` (14.12): type and permission letters, owner, size, date, name -
/// the Unix long form.
fn list_long(path: &str) {
    match fs::list(path) {
        Some(Ok(mut entries)) => {
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            sprintln!("  total {}", entries.len());
            for entry in entries {
                sprintln!(
                    "  {} {:>5} {:>5} {:>9} {} {}",
                    mode_text(entry.kind, entry.mode),
                    entry.uid,
                    entry.gid,
                    entry.size,
                    time::stamp_text(entry.mtime),
                    entry.name,
                );
            }
        }
        // A file, not a directory: its own line.
        Some(Err(VfsError::WrongKind)) => match fs::resolve_as(user::session::credentials(), path, Access::NONE) {
            Some(Ok(node)) => {
                let meta = node.metadata();
                let name = path.rsplit('/').next().unwrap_or(path);
                sprintln!(
                    "  {} {:>5} {:>5} {:>9} {} {}",
                    mode_text(meta.kind, meta.mode),
                    meta.uid,
                    meta.gid,
                    meta.size,
                    time::stamp_text(meta.mtime),
                    name,
                );
            }
            Some(Err(err)) => sprintln!("  {path}: {err}"),
            None => sprintln!("  no filesystem is mounted"),
        },
        Some(Err(err)) => sprintln!("  {path}: {err}"),
        None => sprintln!("  no filesystem is mounted"),
    }
}

/// `drwxr-xr-x` of a kind and mode.
fn mode_text(kind: NodeKind, mode: u16) -> String {
    let mut text = String::from(if kind == NodeKind::Directory { "d" } else { "-" });
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 7;
        text.push(if bits & 4 != 0 { 'r' } else { '-' });
        text.push(if bits & 2 != 0 { 'w' } else { '-' });
        text.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    text
}

/// Напечатать файл.
/// Метаданные одного файла — то же, что показывает `ls`, но по одному имени и
/// с временем в обоих видах.
///
/// Секунды эпохи печатаются рядом с датой не для человека: дату можно
/// напечатать правдоподобной, не зная времени, а число сверяется с внешними
/// часами. Ровно это и делает стенд с файлом, созданным секунду назад.
fn stat(path: &str) {
    let node = match fs::resolve_as(user::session::credentials(), path, Access::NONE) {
        Some(Ok(node)) => node,
        Some(Err(err)) => {
            sprintln!("  {path}: {err}");
            return;
        }
        None => {
            sprintln!("  no filesystem is mounted");
            return;
        }
    };

    let meta = node.metadata();
    let kind = match meta.kind {
        NodeKind::Directory => "directory",
        NodeKind::File => "file",
    };
    sprintln!("  path   {path}");
    sprintln!("  kind   {kind}, {} bytes", meta.size);
    sprintln!("  mode   {:04o}, uid {}, gid {}", meta.mode, meta.uid, meta.gid);
    if meta.mtime == 0 {
        // Ноль — не 1970 год. Так помечены файлы на ФС, которая времени не
        // хранит, и файлы, созданные системой, у которой не было часов.
        sprintln!("  mtime  unknown");
    } else {
        sprintln!("  mtime  {} s = {}", meta.mtime, time::stamp_text(meta.mtime));
        // Возраст — то же самое, сказанное так, чтобы не зависеть от внешних
        // часов. Именно он отвечает на вопрос «файл помечен временем своего
        // создания или временем, доставшимся от установщика»: у только что
        // созданного файла здесь ноль, а у файла с диска, помеченного меткой
        // тома, — минуты. Часы хоста для такого сравнения не нужны.
        if let Some(now) = time::now_unix() {
            sprintln!("  age    {} s", now.saturating_sub(u64::from(meta.mtime)));
        }
    }
}

/// `sum`: длина файла и его CRC-32 (IEEE, как у `crc32` и zlib).
fn checksum(path: &str) {
    let node = match fs::resolve_as(user::session::credentials(), path, Access::READ) {
        Some(Ok(node)) => node,
        Some(Err(err)) => return sprintln!("  {path}: {err}"),
        None => return sprintln!("  no filesystem is mounted"),
    };
    let mut buf = alloc::vec![0u8; 1 << 20];
    let mut crc = disk::crc32::Crc32::new();
    let mut offset = 0u64;
    loop {
        match node.read_at(offset, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                crc.update(&buf[..n]);
                offset += n as u64;
            }
            Err(err) => return sprintln!("  {path}: {err} at byte {offset}"),
        }
    }
    sprintln!("  sum: {path} {offset} bytes crc32 {:08x}", crc.finish());
}

/// `fsbench <файл>` (21.11): задержки файловой системы — поиск пути (то, что
/// делает `openat`), чтение подряд кусками по 64 КиБ (первое и повторное) и
/// 4-КиБ чтения вразброс. Замер exFAT-диска (D2R читает с /usb1 так).
fn fsbench(path: &str) {
    let cred = user::session::credentials();
    let t = time::uptime_ns();
    let node = match fs::resolve_as(cred, path, Access::READ) {
        Some(Ok(node)) => node,
        Some(Err(err)) => return sprintln!("  {path}: {err}"),
        None => return sprintln!("  no filesystem is mounted"),
    };
    let first_open = time::uptime_ns() - t;
    const OPENS: u64 = 200;
    let t = time::uptime_ns();
    for _ in 0..OPENS {
        if let Some(Err(err)) = fs::resolve_as(cred, path, Access::READ) {
            return sprintln!("  {path}: {err}");
        }
    }
    let open_avg = (time::uptime_ns() - t) / OPENS;
    let size = node.metadata().size;
    let mut buf = alloc::vec![0u8; 64 << 10];
    let mut seq = [(0u64, 0u64); 2];
    for pass in &mut seq {
        let t = time::uptime_ns();
        let mut offset = 0u64;
        loop {
            match node.read_at(offset, &mut buf) {
                Ok(0) => break,
                Ok(n) => offset += n as u64,
                Err(err) => return sprintln!("  {path}: {err} at byte {offset}"),
            }
        }
        *pass = (offset, (time::uptime_ns() - t).max(1));
    }
    const RANDOM: u64 = 500;
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let t = time::uptime_ns();
    for _ in 0..RANDOM {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let at = ((x >> 16) % size.max(1)) & !4095;
        if let Err(err) = node.read_at(at, &mut buf[..4096]) {
            return sprintln!("  {path}: {err} at byte {at}");
        }
    }
    let random_avg = (time::uptime_ns() - t) / RANDOM;
    let mbs = |(bytes, ns): (u64, u64)| bytes * 1000 / ns;
    sprintln!(
        "  fsbench: {path} open {} us first, {} us avg; read 64K cold {} MB/s ({} ms), warm {} MB/s ({} ms); random 4K {} us avg",
        first_open / 1000,
        open_avg / 1000,
        mbs(seq[0]),
        seq[0].1 / 1_000_000,
        mbs(seq[1]),
        seq[1].1 / 1_000_000,
        random_avg / 1000
    );
}

/// `seqbench <file> [think_us]` (hw-log17): a cold sequential read of a file
/// in 64 KiB pieces with `think_us` of work after each (a game decoding what
/// it streams): MB/s, how many reads waited for the disk (> 300 us) and for
/// how long, the longest read. The clean exFAT cache is dropped first.
fn seqbench(path: &str, think_us: u64) {
    let cred = user::session::credentials();
    let node = match fs::resolve_as(cred, path, Access::READ) {
        Some(Ok(node)) => node,
        Some(Err(err)) => return sprintln!("  {path}: {err}"),
        None => return sprintln!("  no filesystem is mounted"),
    };
    fs::exfatfs::drop_caches();
    let mut buf = alloc::vec![0u8; 64 << 10];
    let (mut offset, mut reads, mut stalls, mut stall_ns, mut worst) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let started = time::uptime_ns();
    loop {
        let t = time::uptime_ns();
        let n = match node.read_at(offset, &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => return sprintln!("  {path}: {err} at byte {offset}"),
        };
        let took = time::uptime_ns() - t;
        reads += 1;
        worst = worst.max(took);
        if took > 300_000 {
            stalls += 1;
            stall_ns += took;
        }
        offset += n as u64;
        let until = time::uptime_ns() + think_us * 1000;
        while think_us > 0 && time::uptime_ns() < until {
            core::hint::spin_loop();
        }
    }
    let total = (time::uptime_ns() - started).max(1);
    sprintln!(
        "  seqbench: {path} {offset} bytes, think {think_us} us: {} MB/s ({} ms), {reads} reads, {stalls} waited for the disk ({} ms), worst {} us",
        offset * 1000 / total,
        total / 1_000_000,
        stall_ns / 1_000_000,
        worst / 1000
    );
}

/// `cp`: копия файла кусками по мегабайту; цель создаётся или обрезается.
fn copy(from: &str, to: &str) {
    let cred = user::session::credentials();
    let source = match fs::resolve_as(cred, from, Access::READ) {
        Some(Ok(node)) => node,
        Some(Err(err)) => return sprintln!("  {from}: {err}"),
        None => return sprintln!("  no filesystem is mounted"),
    };
    let target = match fs::resolve_as(cred, to, Access::WRITE) {
        Some(Ok(node)) => node.truncate(0).map(|()| node),
        Some(Err(VfsError::NotFound)) => match fs::create_as(cred, to, 0o644) {
            Some(result) => result,
            None => return sprintln!("  no filesystem is mounted"),
        },
        Some(Err(err)) => Err(err),
        None => return sprintln!("  no filesystem is mounted"),
    };
    let target = match target {
        Ok(node) => node,
        Err(err) => return sprintln!("  {to}: {err}"),
    };
    let mut buf = alloc::vec![0u8; 1 << 20];
    let mut offset = 0u64;
    loop {
        let n = match source.read_at(offset, &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => return sprintln!("  {from}: {err} at byte {offset}"),
        };
        if let Err(err) = target.write_at(offset, &buf[..n]) {
            return sprintln!("  {to}: {err} at byte {offset}");
        }
        offset += n as u64;
    }
    fs::writeback_all();
    sprintln!("  cp: {offset} bytes copied to {to}");
}

fn show(path: &str) {
    match fs::read(path, CAT_LIMIT) {
        Some(Ok((bytes, total))) => {
            match core::str::from_utf8(&bytes) {
                Ok(text) => sprint!("{text}"),
                // Двоичный файл в окно выводить нельзя: управляющие байты
                // испортят и сетку символов, и терминал на другом конце линии.
                Err(_) => sprintln!("  {path}: not valid UTF-8, {} bytes", bytes.len()),
            }
            if total > bytes.len() as u64 {
                sprintln!();
                sprintln!("  ... {} of {total} bytes shown", bytes.len());
            }
        }
        Some(Err(err)) => sprintln!("  {path}: {err}"),
        None => sprintln!("  no filesystem is mounted"),
    }
}

/// `intel`: что видит драйвер встроенной графики Intel (фаза 70c);
/// `intel native` — перевести экран в родное разрешение панели.
#[cfg(target_arch = "x86_64")]
fn intel(argument: &str) {
    let current = crate::ui::framebuffer();
    if argument.trim() == "native" {
        match crate::display::intel::native(&current) {
            Some((w, h)) => {
                crate::ui::request_mode(w, h);
                sprintln!("  intel: {w}x{h} requested; the desktop switches on its next tick");
            }
            None => sprintln!("  intel: nothing to switch: no stretched firmware picture on Intel graphics"),
        }
        return;
    }
    for line in crate::display::intel::command(&current, argument) {
        sprintln!("  {line}");
    }
}

/// `history`: команды с номерами, как в bash.
fn show_history() {
    let history = HISTORY[sched::session()].lock();
    for index in 0..history.len() {
        if let Some(line) = history.get(index) {
            sprintln!("{:>5}  {line}", index + 1);
        }
    }
}

/// Напечатать приглашение `пользователь@fossai:каталог$` и уже набранное,
/// как в bash, и сказать редактору, где начинается ввод.
/// `term glyphs | wide | status` (21.12).
fn term_command(argument: &str) {
    match argument.trim() {
        "glyphs" => {
            ui::glyphs::load();
            let mut total = 0usize;
            let mut missing = String::new();
            for (name, line) in ui::glyphs::TEST_LINES {
                sprintln!("  {name:<10}{line}");
                for ch in line.chars().filter(|ch| *ch != ' ') {
                    total += 1;
                    if !ui::glyphs::covered(ch) {
                        missing.push_str(&alloc::format!(" U+{:04X}", ch as u32));
                    }
                }
            }
            let count = missing.split_whitespace().count();
            sprintln!("  term: glyph test: {total} symbols, {count} without a glyph{}", if count == 0 { String::new() } else { alloc::format!(":{missing}") });
            sprintln!("  term: {}", ui::glyphs::summary());
        }
        "wide" => {
            let text = "中文 한국 😀 ✅ ❗|";
            let cells: u32 = text.chars().map(mini_ui::wcwidth::width).sum();
            sprintln!("  wide      {text}");
            sprintln!("  term: '{text}' is {cells} cells ({} characters)", text.chars().count());
        }
        "" | "status" => sprintln!("  term: {}", ui::glyphs::summary()),
        other => sprintln!("  term: unknown '{other}' (glyphs, wide, status)"),
    }
}

fn show_prompt(editor: &mut LineEditor) {
    // Режимы, брошенные программой (21.12): спрятанный курсор, второй
    // экран, форма курсора — до приглашения.
    ui::term_reset_modes();
    let user = user::session::with_name(|name| if name.is_empty() || name == "?" { String::from("root") } else { String::from(name) });
    let dir = cwd();
    let home = ui::context::home_dir();
    let shown = if dir == home {
        String::from("~")
    } else if let Some(rest) = dir.strip_prefix(home.as_str()).filter(|rest| rest.starts_with('/')) {
        alloc::format!("~{rest}")
    } else {
        dir
    };
    let mark = if user == "root" { '#' } else { '$' };
    let last = LAST_EXIT[sched::session()].load(core::sync::atomic::Ordering::Relaxed);
    let status = if last == 0 { String::new() } else { alloc::format!("[{last}] ") };
    let red = if last == 0 { "" } else { "\x1b[91m" };
    sprint!(
        "{MARK_PROMPT}{red}{status}\x1b[92m{user}@fossai\x1b[0m:\x1b[94m{shown}\x1b[0m{mark} {MARK_INPUT}{}",
        editor.as_str()
    );
    let width = status.chars().count() + user.chars().count() + 7 + 1 + shown.chars().count() + 2;
    editor.begin(width, shell_cols());
    // The prompt is on the screen now: a terminal window opened while a
    // command ran (`ui open terminal`) does not need it a second time.
    if sched::session() == 0 {
        let _ = ui::take_reprompt();
    }
}
