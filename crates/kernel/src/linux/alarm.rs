//! Timers that end in a signal (29.11.2026): `alarm`, `setitimer` /
//! `getitimer` (`ITIMER_REAL`), `timer_create` / `timer_settime` /
//! `timer_gettime` / `timer_getoverrun` / `timer_delete`.
//!
//! Found by the AI agents: Debian's `timeout` arms its limit with
//! `timer_create` and falls back to `alarm`; both answered `ENOSYS`, so
//! `timeout 900 claude --version` never ended a hung program - the agents'
//! self-check (`fossai-ai-check`) waited forever on one of them.
//!
//! One table for the whole system and one kernel task, `lx-timers`, that
//! sleeps until the nearest deadline (at most a second) and sends the signals
//! that are due. It starts with the first armed timer. A timer of a process
//! that is gone is dropped when it fires.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use super::{PageFlags, e, space};
use crate::sched;
use crate::sync::SpinLock;

const SIGALRM: u8 = 14;
/// `sigev_notify`.
const SIGEV_SIGNAL: i32 = 0;
const SIGEV_NONE: i32 = 1;
const SIGEV_THREAD_ID: i32 = 4;
/// `timer_settime` flag: the time is absolute on the timer's clock.
const TIMER_ABSTIME: usize = 1;
const CLOCK_REALTIME: usize = 0;
/// The id `alarm` and `setitimer(ITIMER_REAL)` share (POSIX timers count
/// from zero).
const REAL: i32 = -1;
/// Timers one process may hold.
const PER_PROCESS: usize = 64;

struct Timer {
    /// Process (`linux_pid`) the timer belongs to.
    pid: u32,
    id: i32,
    /// Thread to signal (`SIGEV_THREAD_ID`); zero - the process.
    thread: u32,
    /// Signal; zero - no signal (`SIGEV_NONE`).
    sig: u8,
    /// Deadline in nanoseconds of uptime; zero - disarmed.
    due: u64,
    interval: u64,
    /// Expirations missed before the last signal was taken.
    overrun: u32,
}

static TIMERS: SpinLock<Vec<Timer>> = SpinLock::new(Vec::new());
/// The kernel task that fires the timers (0 - not started yet).
static WORKER: AtomicU32 = AtomicU32::new(0);

fn now_ns() -> u64 {
    crate::time::uptime_ns()
}

fn own_pid() -> u32 {
    crate::user::with_current(|program| program.linux_pid).unwrap_or(0)
}

/// The task that fires the timers.
fn worker() {
    loop {
        let now = now_ns();
        let mut fire: Vec<(u32, u32, u8)> = Vec::new();
        let mut next = now + 1_000_000_000;
        {
            let mut timers = TIMERS.lock();
            for timer in timers.iter_mut().filter(|timer| timer.due != 0) {
                if timer.due <= now {
                    if timer.sig != 0 {
                        let _ = fire.try_reserve(1);
                        fire.push((timer.pid, timer.thread, timer.sig));
                    }
                    if timer.interval > 0 {
                        let missed = (now - timer.due) / timer.interval;
                        timer.overrun = u32::try_from(missed).unwrap_or(u32::MAX);
                        timer.due += (missed + 1) * timer.interval;
                    } else {
                        timer.due = 0;
                    }
                }
                if timer.due != 0 {
                    next = next.min(timer.due);
                }
            }
        }
        let mut gone: Vec<u32> = Vec::new();
        for (pid, thread, sig) in fire {
            if super::signal::find_process(pid).is_none() {
                gone.push(pid);
                continue;
            }
            if thread != 0 {
                super::signal::tgkill(pid as usize, thread as usize, usize::from(sig));
            } else {
                super::signal::send_to_process(pid, usize::from(sig), false);
            }
        }
        if !gone.is_empty() {
            TIMERS.lock().retain(|timer| !gone.contains(&timer.pid));
        }
        sched::sleep_until(next.div_ceil(1_000_000));
    }
}

/// Start the worker if needed and wake it: a new deadline may be nearer than
/// the one it sleeps to.
fn kick() {
    let mut task = WORKER.load(Ordering::Acquire);
    if task == 0 {
        match sched::spawn("lx-timers", worker) {
            Ok(id) => {
                if WORKER.compare_exchange(0, id.as_u32(), Ordering::AcqRel, Ordering::Acquire).is_err() {
                    // Another thread started one at the same time; ours
                    // fires the same table and is harmless.
                }
                task = WORKER.load(Ordering::Acquire);
            }
            Err(_) => return,
        }
    }
    sched::wake(sched::TaskId::new(task));
}

/// Arm (or disarm with `value == 0`) the timer `id` of the current process;
/// the previous remaining time and interval come back.
fn arm(id: i32, value: u64, interval: u64) -> Option<(u64, u64)> {
    let pid = own_pid();
    let now = now_ns();
    let old = {
        let mut timers = TIMERS.lock();
        let timer = match timers.iter_mut().find(|timer| timer.pid == pid && timer.id == id) {
            Some(timer) => timer,
            None if id == REAL => {
                if timers.try_reserve(1).is_err() {
                    return None;
                }
                timers.push(Timer { pid, id, thread: 0, sig: SIGALRM, due: 0, interval: 0, overrun: 0 });
                timers.last_mut()?
            }
            None => return None,
        };
        let old = (if timer.due == 0 { 0 } else { timer.due.saturating_sub(now).max(1) }, timer.interval);
        timer.due = if value == 0 { 0 } else { now.saturating_add(value) };
        timer.interval = if value == 0 { 0 } else { interval };
        timer.overrun = 0;
        old
    };
    if value != 0 {
        kick();
    }
    Some(old)
}

/// The remaining time and interval of the timer `id` of the current process.
fn remaining(id: i32) -> Option<(u64, u64)> {
    let pid = own_pid();
    let now = now_ns();
    let timers = TIMERS.lock();
    match timers.iter().find(|timer| timer.pid == pid && timer.id == id) {
        Some(timer) => Some((if timer.due == 0 { 0 } else { timer.due.saturating_sub(now).max(1) }, timer.interval)),
        None if id == REAL => Some((0, 0)),
        None => None,
    }
}

fn read<T: Copy>(at: usize) -> Option<T> {
    if !space::user_can(at, core::mem::size_of::<T>(), PageFlags::READ) {
        return None;
    }
    // SAFETY: checked for reading in the running program's space.
    Some(unsafe { core::ptr::read_unaligned(at as *const T) })
}

fn write<T: Copy>(at: usize, value: T) -> bool {
    if !space::user_can(at, core::mem::size_of::<T>(), PageFlags::WRITE) {
        return false;
    }
    // SAFETY: checked for writing in the running program's space.
    unsafe { core::ptr::write_unaligned(at as *mut T, value) };
    true
}

/// `[seconds, micro- or nanoseconds]` to nanoseconds (`None` - out of range).
fn to_ns(pair: [i64; 2], unit: i64, limit: i64) -> Option<u64> {
    let [seconds, part] = pair;
    if seconds < 0 || !(0..limit).contains(&part) {
        return None;
    }
    Some((seconds as u64).saturating_mul(1_000_000_000).saturating_add((part * unit) as u64))
}

fn timeval(ns: u64) -> [i64; 2] {
    [(ns / 1_000_000_000) as i64, ((ns % 1_000_000_000) / 1000) as i64]
}

fn timespec(ns: u64) -> [i64; 2] {
    [(ns / 1_000_000_000) as i64, (ns % 1_000_000_000) as i64]
}

/// `alarm(seconds)`: the seconds left of the previous one (rounded up).
pub fn alarm(seconds: usize) -> i64 {
    let value = (seconds as u64).saturating_mul(1_000_000_000);
    match arm(REAL, value, 0) {
        Some((left, _)) => left.div_ceil(1_000_000_000) as i64,
        None => -e::ENOMEM,
    }
}

/// `setitimer(which, new, old)`: `ITIMER_REAL` only; the other two count
/// CPU time, which this layer does not measure per timer - `EINVAL`.
pub fn setitimer(which: usize, new: usize, old: usize) -> i64 {
    if which != 0 {
        return -e::EINVAL;
    }
    let Some([interval, value]) = read::<[[i64; 2]; 2]>(new) else {
        return -e::EFAULT;
    };
    let (Some(interval), Some(value)) = (to_ns(interval, 1000, 1_000_000), to_ns(value, 1000, 1_000_000)) else {
        return -e::EINVAL;
    };
    let Some((left, every)) = arm(REAL, value, interval) else {
        return -e::ENOMEM;
    };
    if old != 0 && !write(old, [timeval(every), timeval(left)]) {
        return -e::EFAULT;
    }
    0
}

/// `getitimer(which, out)`.
pub fn getitimer(which: usize, out: usize) -> i64 {
    if which != 0 {
        return -e::EINVAL;
    }
    let (left, every) = remaining(REAL).unwrap_or((0, 0));
    if write(out, [timeval(every), timeval(left)]) { 0 } else { -e::EFAULT }
}

/// `timer_create(clock, sevp, id)`: any clock this layer knows (the
/// deadline runs on uptime; `CLOCK_REALTIME` absolute times are converted).
pub fn timer_create(clock: usize, event: usize, out: usize) -> i64 {
    if !matches!(clock, 0 | 1 | 4 | 5 | 6 | 7 | 8 | 9) {
        return -e::EINVAL;
    }
    let (sig, notify, thread) = if event == 0 {
        (i32::from(SIGALRM), SIGEV_SIGNAL, 0)
    } else {
        // `struct sigevent`: value (8), signo, notify, then the thread id.
        let Some((signo, notify, thread)) = read::<[i32; 3]>(event + 8).map(|[a, b, c]| (a, b, c)) else {
            return -e::EFAULT;
        };
        (signo, notify, thread)
    };
    let (sig, thread) = match notify {
        SIGEV_NONE => (0, 0),
        SIGEV_SIGNAL if (1..=64).contains(&sig) => (sig as u8, 0),
        SIGEV_THREAD_ID if (1..=64).contains(&sig) && thread > 0 => (sig as u8, thread as u32),
        _ => return -e::EINVAL,
    };
    let pid = own_pid();
    let id = {
        let mut timers = TIMERS.lock();
        if timers.iter().filter(|timer| timer.pid == pid).count() >= PER_PROCESS || timers.try_reserve(1).is_err() {
            return -e::EAGAIN;
        }
        let id = (0..).find(|id| !timers.iter().any(|timer| timer.pid == pid && timer.id == *id)).unwrap_or(0);
        timers.push(Timer { pid, id, thread, sig, due: 0, interval: 0, overrun: 0 });
        id
    };
    if !write(out, id) {
        TIMERS.lock().retain(|timer| !(timer.pid == pid && timer.id == id));
        return -e::EFAULT;
    }
    // Realtime timers keep their clock for absolute times.
    if clock == CLOCK_REALTIME || clock == 5 || clock == 8 {
        REALTIME_IDS.lock().push((pid, id));
    }
    0
}

/// Timers created on `CLOCK_REALTIME` - an absolute time on them is a wall
/// clock time.
static REALTIME_IDS: SpinLock<Vec<(u32, i32)>> = SpinLock::new(Vec::new());

/// `timer_settime(id, flags, new, old)`.
pub fn timer_settime(id: usize, flags: usize, new: usize, old: usize) -> i64 {
    let id = id as i32;
    if id < 0 {
        return -e::EINVAL;
    }
    let Some([interval, value]) = read::<[[i64; 2]; 2]>(new) else {
        return -e::EFAULT;
    };
    let (Some(interval), Some(mut value)) = (to_ns(interval, 1, 1_000_000_000), to_ns(value, 1, 1_000_000_000)) else {
        return -e::EINVAL;
    };
    if flags & TIMER_ABSTIME != 0 && value != 0 {
        let pid = own_pid();
        let wall = REALTIME_IDS.lock().contains(&(pid, id));
        let now = if wall { crate::time::realtime_ns().unwrap_or(0) } else { now_ns() };
        // Already past - fire at once (one nanosecond from now).
        value = value.saturating_sub(now).max(1);
    }
    let Some((left, every)) = arm(id, value, interval) else {
        return -e::EINVAL;
    };
    if old != 0 && !write(old, [timespec(every), timespec(left)]) {
        return -e::EFAULT;
    }
    0
}

/// `timer_gettime(id, out)`.
pub fn timer_gettime(id: usize, out: usize) -> i64 {
    let Some((left, every)) = remaining(id as i32).filter(|_| (id as i32) >= 0) else {
        return -e::EINVAL;
    };
    if write(out, [timespec(every), timespec(left)]) { 0 } else { -e::EFAULT }
}

/// `timer_getoverrun(id)`.
pub fn timer_getoverrun(id: usize) -> i64 {
    let pid = own_pid();
    let timers = TIMERS.lock();
    match timers.iter().find(|timer| timer.pid == pid && timer.id == id as i32 && timer.id >= 0) {
        Some(timer) => i64::from(timer.overrun.min(i32::MAX as u32)),
        None => -e::EINVAL,
    }
}

/// `timer_delete(id)`.
pub fn timer_delete(id: usize) -> i64 {
    let pid = own_pid();
    let id = id as i32;
    let mut timers = TIMERS.lock();
    let before = timers.len();
    timers.retain(|timer| !(timer.pid == pid && timer.id == id && id >= 0));
    if timers.len() == before {
        return -e::EINVAL;
    }
    drop(timers);
    REALTIME_IDS.lock().retain(|entry| *entry != (pid, id));
    0
}
