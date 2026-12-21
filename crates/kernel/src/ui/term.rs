//! Разбор управляющих последовательностей: то, что делает из окна терминал.
//!
//! # Что понимает и чего не понимает
//!
//! Подмножество ANSI X3.64 (оно же — то, что умеет любой VT100-совместимый
//! терминал): перемещение курсора, очистка экрана и строки, шестнадцать цветов,
//! показ и скрытие курсора; с 29.11 (TUI ИИ-агентов) — области прокрутки
//! (DECSTBM, IND/RI, SU/SD), вставка и удаление строк и знаков (IL/DL,
//! ICH/DCH) и настоящий второй экран (`?1049`). Мыши нет: невыполненная
//! последовательность хуже неизвестной — она обещает поведение, которого не
//! будет.
//!
//! Неизвестная последовательность **проглатывается целиком** и не печатается.
//! Это важнее, чем кажется: программа, попросившая то, чего мы не умеем, иначе
//! получила бы её текст на экране вперемешку со своим выводом — и выглядело бы
//! это как испорченный вывод программы, а не как незнакомая команда терминала.
//!
//! # Почему разбор в ядре, а не в `mini-ui`
//!
//! Потому что у него есть побочный эффект, которого крейт рисования иметь не
//! может: разобранное **называется в журнале**. Проверить эту фазу иначе нечем
//! — картинка с очищенным экраном и картинка с экраном, который никто не
//! очищал, отличаются только тем, что на них нарисовано, а снимок экрана
//! доказательством не является (правило дома, см. README).
//!
//! # Почему журнал не заливается
//!
//! Полноэкранная программа шлёт последовательности сотнями в секунду, и печатать
//! каждую значило бы сделать журнал нечитаемым ровно тогда, когда он нужен.
//! Поэтому называются первые [`LOG_LIMIT`] — этого хватает, чтобы увидеть, что
//! разбор работает, — а дальше терминал говорит об этом один раз и замолкает.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::kprintln;
use crate::sync::SpinLock;

use super::window::Window;

/// Сколько разобранных последовательностей называется в журнале.
const LOG_LIMIT: u64 = 32;

/// Сколько числовых параметров помещается в одной последовательности.
///
/// С фазы С9 цвет задаётся и номером палитры в 256 цветов: `ESC [ 38 ; 5 ; 18 ;
/// 48 ; 5 ; 30 m` — уже шесть, а с `38 ; 2 ; r ; g ; b` для обеих половин —
/// десять. Лишние параметры отбрасываются, а не роняют разбор: поток приходит
/// от программы, то есть из-за границы доверия.
const MAX_PARAMS: usize = 16;

/// Состояние автомата разбора.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Обычный текст.
    Ground,
    /// Получен `ESC`, ждём `[` или `O`.
    Escape,
    /// Получен `ESC [`, копим параметры до финального байта.
    Csi,
    /// Получен `ESC ]` — команда операционной системы (OSC) до `BEL` или
    /// `ESC \`. Терминал T4: метки оболочки `OSC 133` (начало приглашения,
    /// начало ввода — как shell integration у Windows Terminal); на экран
    /// ничего не выводят и глотаются целиком.
    Osc,
    /// `ESC` внутри OSC: если следом `\` — конец.
    OscEscape,
    /// `ESC (`, `ESC )`, `ESC #` and the like (29.11): one more byte (the
    /// character set) belongs to the sequence and is eaten, not printed.
    EscapeArg,
}

struct Parser {
    state: State,
    params: [u32; MAX_PARAMS],
    count: usize,
    /// Была ли у последовательности приватная приставка `?` — ею отмечены
    /// режимы DEC (`ESC [ ? 25 h` — показать курсор).
    private: bool,
    /// Another prefix, `>`, `<` or `=` (29.11: `CSI > c`, `CSI > 4 ; 1 m`,
    /// `CSI < u` of TUIs) - such sequences are swallowed, not taken for ours.
    other: bool,
    /// Cursor saved by `ESC 7` / `CSI s` (and by the alternate screen).
    saved: Option<(u32, u32)>,
    /// Промежуточный пробел (`CSI n SP q` — DECSCUSR, форма курсора, 21.12).
    space: bool,
    /// Текст команды OSC (21.12: `OSC 0;заголовок BEL` — подпись вкладки).
    osc: [u8; OSC_MAX],
    osc_len: usize,
}

/// Сколько байт команды OSC запоминается (заголовок длиннее обрезается).
const OSC_MAX: usize = 160;

impl Parser {
    const fn new() -> Self {
        Self { state: State::Ground, params: [0; MAX_PARAMS], count: 0, private: false, other: false, saved: None, space: false, osc: [0; OSC_MAX], osc_len: 0 }
    }

    fn reset(&mut self) {
        self.state = State::Ground;
        self.params = [0; MAX_PARAMS];
        self.count = 0;
        self.private = false;
        self.other = false;
        self.space = false;
        self.osc_len = 0;
    }

    /// Параметр по номеру; `default`, если его не было или он ноль.
    ///
    /// Ноль и отсутствие — одно и то же по спецификации: `ESC [ 0 A` и
    /// `ESC [ A` обе означают «на одну строку вверх».
    fn param(&self, index: usize, default: u32) -> u32 {
        match self.params.get(index) {
            Some(0) | None => default,
            Some(value) => *value,
        }
    }
}

/// Свой разбор у каждой вкладки: последовательность, начатая программой
/// одной вкладки, не должна доедать вывод другой.
static PARSER: [SpinLock<Parser>; crate::sched::MAX_SESSIONS] =
    [const { SpinLock::new(Parser::new()) }; crate::sched::MAX_SESSIONS];

/// Забыть недоразобранную последовательность вкладки (21.12: окно
/// терминала открыто заново — новая сессия).
pub fn reset(session: usize) {
    let mut parser = PARSER[session.min(crate::sched::MAX_SESSIONS - 1)].lock();
    parser.reset();
    parser.saved = None;
}

/// Сколько последовательностей уже названо в журнале.
static LOGGED: AtomicU64 = AtomicU64::new(0);

/// Разобрать поток и применить его к окну.
///
/// Печатаемый текст уходит в сетку символов как раньше; управляющие
/// последовательности выполняются. `window` равное `None` означает, что
/// показать сейчас негде — стол занят перерисовкой или графики нет вовсе. Разбор
/// при этом идёт как обычно, и это существенно: состояние автомата принадлежит
/// терминалу, а не окну, и последовательность, разорванная пополам чужой
/// перерисовкой, обязана доехать целой.
pub fn feed(session: usize, mut window: Option<&mut Window>, text: &str) {
    // hw-log17: a whole chunk of kernel-log text was parsed and drawn under
    // the parser's spin lock - 4.4 ms with interrupts off. Now in pieces of
    // [`FEED_PIECE`] bytes (cut at character boundaries), the lock taken per
    // piece; the parser keeps its state between them, as between calls.
    let mut rest = text;
    while !rest.is_empty() {
        let mut cut = rest.len().min(FEED_PIECE);
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        let (piece, tail) = rest.split_at(cut);
        feed_piece(session, window.as_deref_mut(), piece);
        rest = tail;
    }
}

/// See [`feed`].
const FEED_PIECE: usize = 1024;

fn feed_piece(session: usize, mut window: Option<&mut Window>, text: &str) {
    let mut parser = PARSER[session.min(crate::sched::MAX_SESSIONS - 1)].lock();

    // Печатаемые куски копятся и уходят в окно одной строкой: вывод по символу
    // означал бы снятие и возврат курсора на каждый знак, то есть три записи в
    // поверхность вместо одной.
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut at = 0;

    while at < bytes.len() {
        let byte = bytes[at];

        if parser.state == State::Ground && byte != 0x1B {
            at += 1;
            continue;
        }

        // Дошли до управляющего байта: сначала выводим накопленное перед ним.
        if start < at {
            // Границы среза — байтовые, но резать по ним UTF-8 безопасно: и
            // `ESC`, и всё, что автомат ест дальше, — байты ASCII, а они не
            // бывают продолжением многобайтного символа.
            if let Some(window) = window.as_deref_mut() {
                window.write_str(&text[start..at]);
            }
        }
        at += 1;
        start = at;

        match parser.state {
            State::Ground => {
                parser.state = State::Escape;
                parser.params = [0; MAX_PARAMS];
                parser.count = 0;
                parser.private = false;
                parser.other = false;
                parser.space = false;
                parser.osc_len = 0;
            }
            State::Escape => match byte {
                b'[' => parser.state = State::Csi,
                b']' => parser.state = State::Osc,
                // `ESC O …` — последовательности VT100 в «прикладном» режиме
                // клавиатуры. На выводе они не значат ничего, но пришедшую
                // печатать нельзя: это команда, а не текст.
                b'O' => parser.reset(),
                // Character sets and line sizes: one byte more (29.11).
                b'(' | b')' | b'*' | b'+' | b'#' | b'%' => parser.state = State::EscapeArg,
                // Save and restore the cursor (DECSC/DECRC), reverse index
                // (RI: up a row, the scroll region moves down at its top),
                // index (IND) and next line (NEL) - TUIs (29.11).
                b'7' | b'8' | b'M' | b'D' | b'E' => {
                    if let Some(window) = window.as_deref_mut() {
                        match byte {
                            b'7' => parser.saved = window.term_cursor(),
                            b'8' => {
                                if let Some((row, col)) = parser.saved {
                                    window.term_move_to(row, col);
                                }
                            }
                            b'D' => window.term_edit(|grid, surface| grid.index(surface)),
                            b'E' => window.term_edit(|grid, surface| {
                                grid.write_str(surface, "\r");
                                grid.index(surface);
                            }),
                            _ => window.term_edit(|grid, surface| grid.reverse_index(surface)),
                        }
                    }
                    parser.reset();
                }
                // Что угодно ещё после ESC — короткая последовательность из
                // двух байтов; ни одна из них здесь не выполняется.
                _ => parser.reset(),
            },
            State::EscapeArg => parser.reset(),
            State::Osc => match byte {
                0x07 => {
                    osc(session, window.as_deref_mut(), &parser);
                    parser.reset();
                }
                0x1B => parser.state = State::OscEscape,
                _ => {
                    if parser.osc_len < OSC_MAX {
                        let at = parser.osc_len;
                        parser.osc[at] = byte;
                        parser.osc_len += 1;
                    }
                }
            },
            State::OscEscape => {
                if byte == b'\\' {
                    osc(session, window.as_deref_mut(), &parser);
                    parser.reset();
                } else {
                    parser.state = State::Osc;
                }
            }
            State::Csi => {
                match byte {
                    b'0'..=b'9' => {
                        let digit = u32::from(byte - b'0');
                        if parser.count == 0 {
                            parser.count = 1;
                        }
                        let index = parser.count - 1;
                        // Предел на значение параметра: он приходит от
                        // программы, и без него `value * 10 + digit`
                        // переполнится — то есть в отладочной сборке уронит
                        // ядро мусором из третьего кольца.
                        parser.params[index] = (parser.params[index] * 10 + digit).min(9999);
                    }
                    b';' => {
                        if parser.count == 0 {
                            parser.count = 1;
                        }
                        if parser.count < MAX_PARAMS {
                            parser.count += 1;
                        }
                    }
                    b'?' => parser.private = true,
                    b'<' | b'=' | b'>' => parser.other = true,
                    b' ' => parser.space = true,
                    // Промежуточные байты спецификации: их содержимое нас не
                    // касается, но доесть последовательность до финального
                    // байта обязательно.
                    0x20..=0x2F => {}
                    _ => {
                        apply(session, window.as_deref_mut(), &mut parser, byte);
                        parser.reset();
                    }
                }
            }
        }
    }

    if start < bytes.len() {
        if let Some(window) = window.as_deref_mut() {
            window.write_str(&text[start..]);
        }
    }
}

/// Выполнить разобранную последовательность.
///
/// Названа она в журнале в любом случае — даже когда применять её некуда: то,
/// что терминал **понял** команду, и то, что кадр в этот момент рисовался, —
/// разные утверждения, и проверяется снаружи первое.
fn apply(session: usize, window: Option<&mut Window>, parser: &mut Parser, final_byte: u8) {
    // `CSI > …`, `CSI < …`, `CSI = …` (secondary attributes, keyboard
    // protocols, xterm modifiers): not ours, swallowed (29.11).
    if parser.other {
        return;
    }
    // DECSCUSR (21.12): `CSI n SP q` - 0/1 мигающий блок, 2 блок, 3/4
    // подчёркивание, 5/6 черта; нечётные мигают. Программы (vim, Claude
    // Code в режиме ввода) задают так форму курсора.
    if parser.space {
        if final_byte == b'q' && !parser.private {
            use mini_ui::text::CursorShape;
            let n = parser.params[0];
            let (shape, blinks) = match n {
                0 | 1 => (CursorShape::Block, true),
                2 => (CursorShape::Block, false),
                3 => (CursorShape::Underline, true),
                4 => (CursorShape::Underline, false),
                5 => (CursorShape::Bar, true),
                _ => (CursorShape::Bar, false),
            };
            if let Some(window) = window {
                window.term_edit(|grid, surface| {
                    grid.set_cursor_style(surface, shape, blinks);
                });
            }
            // Not through `log`: its first 32 lines go to the start-up of TUIs.
            kprintln!("  term        : CSI {n} SP q (cursor {shape:?}{})", if blinks { ", blinking" } else { "" });
        }
        return;
    }
    // Queries of TUIs (29.11: crossterm, Ink) - the answer goes into the
    // terminal's input as if typed; without it they wait seconds or fail.
    if !parser.private && (final_byte == b'n' || final_byte == b'c') {
        let mut reply = [0u8; 24];
        let len = match (final_byte, parser.params[0]) {
            // Cursor position report.
            (b'n', 6) => {
                let (row, col) = window.as_deref().and_then(Window::term_cursor).unwrap_or((0, 0));
                let mut out = Cursor { buf: &mut reply, len: 0 };
                let _ = core::fmt::write(&mut out, format_args!("\x1b[{};{}R", row + 1, col + 1));
                out.len
            }
            // Status: fine.
            (b'n', 5) => {
                reply[..4].copy_from_slice(b"\x1b[0n");
                4
            }
            // Primary device attributes: a VT220-class terminal.
            (b'c', 0) => {
                reply[..9].copy_from_slice(b"\x1b[?62;22c");
                9
            }
            _ => 0,
        };
        if len > 0 {
            crate::tty::push_to(session, &reply[..len]);
            log(format_args!("CSI {}{} answered", parser.params[0], final_byte as char));
        }
        return;
    }
    let Some(window) = window else {
        log_only(parser, final_byte);
        return;
    };
    let (row, col) = window.term_cursor().unwrap_or((0, 0));
    match (parser.private, final_byte) {
        // Column (CHA, HPA) and row (VPA) alone, the next or previous line's
        // start (CNL, CPL) - Ink and ratatui place lines this way (29.11).
        (false, b'G' | b'`') => window.term_move_to(row, parser.param(0, 1) - 1),
        (false, b'd') => window.term_move_to(parser.param(0, 1) - 1, col),
        (false, b'E') => window.term_move_to(row + parser.param(0, 1), 0),
        (false, b'F') => window.term_move_to(row.saturating_sub(parser.param(0, 1)), 0),
        (false, b's') => parser.saved = Some((row, col)),
        (false, b'u') => {
            if let Some((row, col)) = parser.saved {
                window.term_move_to(row, col);
            }
        }
        // Erase characters (ECH): blanks from the cursor, the cursor stays.
        (false, b'X') => {
            let cols = window.size_in_cells().0;
            let n = parser.param(0, 1).min(cols.saturating_sub(col)) as usize;
            const BLANKS: &str = "                                                                ";
            let mut left = n;
            while left > 0 {
                let piece = left.min(BLANKS.len());
                window.write_str(&BLANKS[..piece]);
                left -= piece;
            }
            window.term_move_to(row, col);
        }
        // Alternate screen (1049, 1047, 47): the main screen with its cursor
        // is kept and comes back when the program leaves (29.11).
        (true, b'h' | b'l') if matches!(parser.params[0], 1049 | 1047 | 47) => {
            let on = final_byte == b'h';
            window.term_edit(|grid, surface| grid.set_alternate(surface, on));
            log(format_args!("CSI ?{}{}", parser.params[0], final_byte as char));
        }
        // Scroll region (DECSTBM): rows from one, inclusive; no parameters -
        // the whole screen (29.11: ratatui's inline viewport, Ink).
        (false, b'r') => {
            let rows = window.size_in_cells().1;
            let top = parser.param(0, 1) - 1;
            let bottom = parser.param(1, rows).saturating_sub(1);
            window.term_edit(|grid, surface| grid.set_scroll_region(surface, top, bottom));
            log(format_args!("CSI {};{}r", top + 1, bottom + 1));
        }
        // Insert/delete lines (IL, DL), characters (ICH, DCH), scroll the
        // region up/down (SU, SD).
        (false, b'L' | b'M' | b'@' | b'P' | b'S' | b'T') => {
            let n = parser.param(0, 1).min(1000) as i32;
            window.term_edit(|grid, surface| match final_byte {
                b'L' => grid.insert_lines(surface, n),
                b'M' => grid.insert_lines(surface, -n),
                b'@' => grid.insert_chars(surface, n),
                b'P' => grid.insert_chars(surface, -n),
                b'S' => grid.scroll_region(surface, n),
                _ => grid.scroll_region(surface, -n),
            });
            log(format_args!("CSI {n}{}", final_byte as char));
        }
        // Курсор в заданное место. Нумерация в последовательности — с единицы
        // (так её задал DEC), внутри сетки — с нуля.
        (false, b'H' | b'f') => {
            let row = parser.param(0, 1).saturating_sub(1);
            let col = parser.param(1, 1).saturating_sub(1);
            window.term_move_to(row, col);
            log(format_args!("CSI {};{}H", row + 1, col + 1));
        }
        (false, b'A') => {
            let n = parser.param(0, 1) as i32;
            window.term_move_by(-n, 0);
            log(format_args!("CSI {n}A"));
        }
        (false, b'B') => {
            let n = parser.param(0, 1) as i32;
            window.term_move_by(n, 0);
            log(format_args!("CSI {n}B"));
        }
        (false, b'C') => {
            let n = parser.param(0, 1) as i32;
            window.term_move_by(0, n);
            log(format_args!("CSI {n}C"));
        }
        (false, b'D') => {
            let n = parser.param(0, 1) as i32;
            window.term_move_by(0, -n);
            log(format_args!("CSI {n}D"));
        }
        // Очистка экрана. Умолчание здесь — ноль, а не единица: `ESC [ J` без
        // параметра означает «от курсора до конца».
        (false, b'J') => {
            let mode = parser.params[0];
            window.term_erase_display(mode as u8);
            log(format_args!("CSI {mode}J"));
        }
        (false, b'K') => {
            let mode = parser.params[0];
            window.term_erase_line(mode as u8);
            log(format_args!("CSI {mode}K"));
        }
        (false, b'm') => {
            let count = parser.count.max(1);
            let mut index = 0;
            while index < count {
                index += sgr(window, &parser.params[index..count]);
            }
            log(format_args!("CSI {}m", parser.params[0]));
        }
        // Режимы DEC. Из всех нужен ровно один — видимость курсора.
        (true, b'h' | b'l') => {
            if parser.params[0] == 25 {
                let show = final_byte == b'h';
                window.set_cursor(show);
                log(format_args!("CSI ?25{}", if show { 'h' } else { 'l' }));
            }
        }
        // Всё остальное проглочено: см. заголовок модуля.
        _ => {}
    }
}

/// Команда OSC закончилась (21.12): `0;текст` и `2;текст` — заголовок,
/// он становится подписью вкладки (как в Windows Terminal), пока программа
/// идёт. Остальные (`133` — метки оболочки, `8` — ссылки) проглатываются.
fn osc(session: usize, window: Option<&mut Window>, parser: &Parser) {
    let text = &parser.osc[..parser.osc_len];
    let Some(title) = text.strip_prefix(b"0;").or_else(|| text.strip_prefix(b"2;")) else {
        return;
    };
    let title = alloc::string::String::from_utf8_lossy(title);
    let title: alloc::string::String = title.chars().filter(|ch| !ch.is_control()).take(60).collect();
    let fresh = super::set_program_title(session, &title);
    if let Some(window) = window {
        if window.has_tabs() {
            window.set_tab_title(session, &title);
        }
    }
    // Программы ставят заголовок часто (спиннер в заголовке): в журнал —
    // только новый.
    if fresh {
        kprintln!("  terminal    : tab {} title '{title}' (OSC {})", session + 1, text[0] as char);
    }
}

/// A small text buffer for the terminal's answers (no allocation under the
/// parser's lock).
struct Cursor<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl core::fmt::Write for Cursor<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let end = self.len + bytes.len();
        if end > self.buf.len() {
            return Err(core::fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }
}

/// Назвать последовательность, которую применять некуда.
fn log_only(parser: &Parser, final_byte: u8) {
    if parser.private {
        if parser.params[0] == 25 {
            log(format_args!(
                "CSI ?25{}",
                if final_byte == b'h' { 'h' } else { 'l' }
            ));
        }
        return;
    }
    match final_byte {
        b'H' | b'f' => log(format_args!(
            "CSI {};{}H",
            parser.param(0, 1),
            parser.param(1, 1)
        )),
        b'A' | b'B' | b'C' | b'D' => log(format_args!(
            "CSI {}{}",
            parser.param(0, 1),
            final_byte as char
        )),
        // Цвет (`m`) не называется. Лимит строк журнала общий, а приглашение
        // оболочки с тех пор, как оно зелёное, шлёт по два цвета на каждую
        // команду: через полтора десятка команд лимит был бы съеден, и
        // программа, ради которой журнал и заведён (стирание экрана `mc`),
        // осталась бы без единой строки. Цвет виден на снимке, раскладка — нет.
        b'J' | b'K' => log(format_args!(
            "CSI {}{}",
            parser.params[0], final_byte as char
        )),
        _ => {}
    }
}

/// Одна команда `ESC [ … m`. Возвращает, сколько параметров она заняла.
///
/// Команд длиннее одного параметра две — `38` и `48`: за ними идёт `5 ; n`
/// (номер 256-цветной палитры) или `2 ; r ; g ; b`. Их хвост обязан быть съеден
/// вместе с ними: иначе `5` из `38 ; 5 ; 18` разобралось бы отдельной командой
/// «мигание», а `18` — ничем, и цвет молча не встал бы.
fn sgr(window: &mut Window, params: &[u32]) -> usize {
    let value = params[0];
    match value {
        0 => window.term_reset_attr(),
        7 => window.term_set_inverse(true),
        27 => window.term_set_inverse(false),
        30..=37 => window.term_set_fg((value - 30) as u8),
        // Яркая половина палитры: те же восемь цветов, сдвинутые на восемь.
        90..=97 => window.term_set_fg((value - 90 + 8) as u8),
        40..=47 => window.term_set_bg((value - 40) as u8),
        100..=107 => window.term_set_bg((value - 100 + 8) as u8),
        39 => window.term_default_fg(),
        49 => window.term_default_bg(),
        38 | 48 => {
            let (index, used) = match params.get(1) {
                Some(5) => (params.get(2).map(|n| (*n).min(255) as u8), 3),
                Some(2) => {
                    let channel = |at: usize| params.get(at).map_or(0, |v| (*v).min(255));
                    (Some(nearest_cube(channel(2), channel(3), channel(4))), 5)
                }
                // Неизвестный вид цвета: съедается одна команда, остальное
                // разбирается как есть — лучшего предположения нет.
                _ => (None, 1),
            };
            if let Some(index) = index {
                if value == 38 {
                    window.term_set_fg(index);
                } else {
                    window.term_set_bg(index);
                }
            }
            return used.min(params.len());
        }
        // Жирный (1) изобразить нечем — начертание одно, — и подменять его
        // яркостью значило бы решать за программу, какой у неё цвет.
        _ => {}
    }
    1
}

/// Ближайший к цвету номер из куба 6×6×6 палитры xterm.
///
/// Цвет ячейки хранится номером палитры, а не тремя байтами (см. `TextGrid`),
/// поэтому `38 ; 2 ; r ; g ; b` приближается кубом. Точность — шаг в 40 единиц
/// на канал; программам, которым этого мало, в текстовом терминале тесно и так.
fn nearest_cube(r: u32, g: u32, b: u32) -> u8 {
    let step = |v: u32| {
        if v < 48 {
            0
        } else if v < 115 {
            1
        } else {
            ((v - 35) / 40).min(5)
        }
    };
    (16 + 36 * step(r) + 6 * step(g) + step(b)) as u8
}

/// Назвать разобранное в журнале — пока их не стало слишком много.
fn log(args: core::fmt::Arguments<'_>) {
    let seen = LOGGED.fetch_add(1, Ordering::Relaxed);
    if seen < LOG_LIMIT {
        kprintln!("  term        : {args}");
    } else if seen == LOG_LIMIT {
        kprintln!("  term        : further sequences are parsed but no longer named");
    }
}
