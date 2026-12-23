//! Вкладки терминала: у каждой — своя оболочка (задача), свой ввод.
//!
//! Первая вкладка (сессия 0) — оболочка, что была всегда: она же разбирает
//! весь ввод стола и раздаёт клавиши видимой вкладке. Остальные — задачи
//! `shell`, заведённые по Ctrl+Shift+T или «+»: каждая читает только свою
//! очередь клавиш, а её каталог, история, программа переднего плана и
//! терминал — свои (`sched::session`, `tty`).

use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::input::KeyEvent;
use crate::sched::{self, MAX_SESSIONS};
use crate::sync::SpinLock;

/// Сколько клавиш вкладка держит непрочитанными (14.12: было 64 — вставка
/// в вкладку теряла хвост; вставку подают с оглядкой на [`room`]).
const KEYS_MAX: usize = 512;

static KEYS: [SpinLock<VecDeque<KeyEvent>>; MAX_SESSIONS] = [const { SpinLock::new(VecDeque::new()) }; MAX_SESSIONS];
static SEQ: [AtomicU64; MAX_SESSIONS] = [const { AtomicU64::new(0) }; MAX_SESSIONS];
/// Оболочка вкладки работает.
static ALIVE: [AtomicBool; MAX_SESSIONS] = [const { AtomicBool::new(false) }; MAX_SESSIONS];
/// Вкладку попросили закрыть.
static CLOSING: [AtomicBool; MAX_SESSIONS] = [const { AtomicBool::new(false) }; MAX_SESSIONS];
/// Вкладка заведена, а её задача ещё не забрала номер.
static STARTING: [AtomicBool; MAX_SESSIONS] = [const { AtomicBool::new(false) }; MAX_SESSIONS];

/// Отдать клавишу оболочке вкладки `session`.
pub fn push(session: usize, event: KeyEvent) {
    {
        let mut keys = KEYS[session].lock();
        if keys.len() < KEYS_MAX && keys.try_reserve(1).is_ok() {
            keys.push_back(event);
        }
    }
    SEQ[session].fetch_add(1, Ordering::Release);
    crate::power::note_input();
    sched::wake_input();
}

/// Сколько клавиш ещё примет вкладка `session`.
#[must_use]
pub fn room(session: usize) -> usize {
    if session >= MAX_SESSIONS {
        return 0;
    }
    KEYS_MAX.saturating_sub(KEYS[session].lock().len())
}

/// Следующая клавиша вкладки `session`.
pub fn next(session: usize) -> Option<KeyEvent> {
    KEYS[session].lock().pop_front()
}

/// Счётчик клавиш вкладки: изменился — есть что разбирать.
#[must_use]
pub fn seq(session: usize) -> u64 {
    SEQ[session].load(Ordering::Acquire)
}

/// Работает ли оболочка вкладки.
#[must_use]
pub fn alive(session: usize) -> bool {
    session < MAX_SESSIONS && ALIVE[session].load(Ordering::Acquire)
}

/// Попросили ли вкладку закрыться.
#[must_use]
pub fn closing(session: usize) -> bool {
    CLOSING[session].load(Ordering::Acquire)
}

/// Открыть вкладку: завести её номер, сетку в окне и задачу оболочки.
pub fn open() {
    open_from(None);
}

/// То же в папке вкладки `from` (23.12, «Дублировать»).
pub fn open_from(from: Option<usize>) {
    let Some(session) = (1..MAX_SESSIONS).find(|&session| !ALIVE[session].load(Ordering::Acquire) && !STARTING[session].load(Ordering::Acquire)) else {
        crate::kprintln!("  terminal    : no room for another tab ({MAX_SESSIONS} at most)");
        return;
    };
    KEYS[session].lock().clear();
    super::start_dir(session, from);
    crate::ui::forget_tab_color(session);
    CLOSING[session].store(false, Ordering::Release);
    ALIVE[session].store(true, Ordering::Release);
    if !crate::ui::add_tab(session) {
        ALIVE[session].store(false, Ordering::Release);
        return;
    }
    STARTING[session].store(true, Ordering::Release);
    if let Err(err) = sched::spawn("shell", tab_task) {
        crate::kprintln!("  terminal    : cannot start the tab shell: {err}");
        STARTING[session].store(false, Ordering::Release);
        ALIVE[session].store(false, Ordering::Release);
        crate::ui::remove_tab(session);
    }
}

/// Закрыть вкладку `session` (21.12, как в Windows Terminal): программы
/// вкладки получают SIGHUP (родная программа переднего плана — просьбу о
/// снятии), через [`HUP_GRACE_MS`] оставшиеся — SIGKILL ([`tick`]); вкладка
/// уходит из окна сразу, не дожидаясь их (прежде она ждала конца оболочки, и
/// вкладка с программой, не отвечающей на снятие, не закрывалась). Последняя
/// вкладка окна закрывает окно. Первая вкладка (её оболочка разбирает ввод
/// стола и живёт всегда) тоже закрывается: оболочка остаётся без окна, а
/// новое окно терминала получает чистый экран и свежее приглашение.
pub fn close(session: usize) {
    if session >= MAX_SESSIONS || (session != 0 && !alive(session)) {
        return;
    }
    // Окно, ушедшее с последней вкладкой, просит закрыть её ещё раз
    // (`forget_terminal`): второй раз — ничего.
    let now = crate::time::uptime_ms();
    let before = CLOSED_AT[session].swap(now.max(1), Ordering::AcqRel);
    if before != 0 && now.saturating_sub(before) < 3_000 {
        return;
    }
    if session != 0 {
        CLOSING[session].store(true, Ordering::Release);
    }
    end_programs(session);
    crate::ui::remove_tab(session);
    SEQ[session].fetch_add(1, Ordering::Release);
    sched::wake_input();
}

/// Когда вкладку закрывали последний раз (мс), см. [`close`].
static CLOSED_AT: [AtomicU64; MAX_SESSIONS] = [const { AtomicU64::new(0) }; MAX_SESSIONS];

/// Сколько программы вкладки ждут после SIGHUP, мс.
pub const HUP_GRACE_MS: u64 = 1_500;

/// Вкладки, чьи программы снимаются: срок, вкладка, шаг (0 — пора SIGKILL,
/// 1 — пора сказать, сколько осталось).
static ENDING: SpinLock<alloc::vec::Vec<(u64, usize, u8)>> = SpinLock::new(alloc::vec::Vec::new());

/// SIGHUP процессам Linux вкладки, просьба о снятии родной программе
/// переднего плана.
fn end_programs(session: usize) {
    let foreground = crate::tty::foreground_of(session);
    #[cfg(target_arch = "x86_64")]
    let pids = crate::user::tab_linux_processes(session);
    #[cfg(not(target_arch = "x86_64"))]
    let pids: alloc::vec::Vec<u32> = alloc::vec::Vec::new();
    if foreground.is_none() && pids.is_empty() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    for pid in &pids {
        crate::linux::signal::send_to_process(*pid, 1, false);
    }
    if let Some(task) = foreground {
        if !pids.contains(&task.as_u32()) {
            let _ = crate::user::request_kill(task);
        }
    }
    crate::kprintln!("  terminal    : ending tab {}: {} Linux process(es) got SIGHUP", session + 1, pids.len());
    ENDING.lock().push((crate::time::uptime_ms() + HUP_GRACE_MS, session, 0));
}

/// Шаг снятия программ закрытых вкладок (зовут циклы первой оболочки):
/// не кончившиеся за [`HUP_GRACE_MS`] получают SIGKILL, ещё через секунду —
/// строка журнала, сколько осталось.
pub fn tick() {
    let now = crate::time::uptime_ms();
    let due: alloc::vec::Vec<(usize, u8)> = {
        let mut ending = ENDING.lock();
        let due = ending.iter().filter(|(at, _, _)| *at <= now).map(|(_, session, step)| (*session, *step)).collect();
        ending.retain(|(at, _, _)| *at > now);
        due
    };
    for (session, step) in due {
        #[cfg(target_arch = "x86_64")]
        let left = crate::user::tab_linux_processes(session);
        #[cfg(not(target_arch = "x86_64"))]
        let left: alloc::vec::Vec<u32> = alloc::vec::Vec::new();
        if step == 0 {
            if !left.is_empty() {
                #[cfg(target_arch = "x86_64")]
                for pid in &left {
                    crate::linux::signal::send_to_process(*pid, 9, false);
                }
                crate::kprintln!("  terminal    : tab {}: {} process(es) did not end on SIGHUP, SIGKILL", session + 1, left.len());
            }
            if let Some(task) = crate::tty::foreground_of(session) {
                let _ = crate::user::request_kill(task);
            }
            ENDING.lock().push((now + 1_000, session, 1));
        } else {
            crate::kprintln!("  terminal    : tab {}: {} process(es) left", session + 1, left.len());
        }
    }
}

/// Закрыть все вкладки, кроме первой (сеанс кончается).
pub fn close_all() {
    for session in 1..MAX_SESSIONS {
        close(session);
    }
}

/// Тело задачи оболочки вкладки.
fn tab_task() {
    let Some(session) = (1..MAX_SESSIONS).find(|&session| STARTING[session].swap(false, Ordering::AcqRel)) else {
        return;
    };
    sched::set_session(session);
    super::run(false);
    ALIVE[session].store(false, Ordering::Release);
    KEYS[session].lock().clear();
    crate::ui::remove_tab(session);
}
