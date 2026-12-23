//! Каретка полей ввода (23.12): одна на все поля — программ, «Параметров»,
//! «Пуска», экрана входа.
//!
//! Роман: «в полях ввода не видно каретки». Каждое поле рисовало её само:
//! где-то ровной чертой в точку, где-то (вход, запрос прав) — никак, а при
//! выделенном тексте — нигде. Здесь — как в Windows: мигает раз в
//! [`PERIOD_MS`], после нажатия или щелчка горит и начинает фазу заново, а
//! если человек [`REST_MS`] ничего не делал — горит ровно, и перерисовывать
//! стоящее без дела окно незачем (в простое — ноль работы).
//!
//! Рисующий зовёт [`draw`]; цикл окна — [`begin_frame`] перед кадром, [`due`]
//! на каждом витке (пора ли новый кадр ради каретки) и [`touch`] после ввода.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use crate::{Color, Rect, Surface};

/// Сколько каретка горит и сколько погашена, мс (как в Windows).
pub const PERIOD_MS: u64 = 530;

/// Через сколько без ввода каретка перестаёт мигать и горит ровно, мс.
pub const REST_MS: u64 = PERIOD_MS * 40;

static CLOCK: AtomicUsize = AtomicUsize::new(0);
/// Когда был последний ввод.
static SINCE: AtomicU64 = AtomicU64::new(0);
/// Есть ли каретка в последнем кадре и горела ли она в нём.
static LIVE: AtomicBool = AtomicBool::new(false);
static SHOWN: AtomicBool = AtomicBool::new(true);
/// Окно без фокуса: каретки нет.
static BLURRED: AtomicBool = AtomicBool::new(false);

/// Часы (миллисекунды). Без них каретка горит ровно.
pub fn set_clock(now_ms: fn() -> u64) {
    CLOCK.store(now_ms as usize, Ordering::Relaxed);
}

fn now() -> Option<u64> {
    let raw = CLOCK.load(Ordering::Relaxed);
    if raw == 0 {
        return None;
    }
    // SAFETY: число положил `set_clock` из указателя на функцию ровно этого типа.
    let clock = unsafe { core::mem::transmute::<usize, fn() -> u64>(raw) };
    Some(clock())
}

/// Горит ли каретка через `passed` мс после последнего ввода.
const fn lit(passed: u64) -> bool {
    passed >= REST_MS || passed / PERIOD_MS % 2 == 0
}

/// Человек нажал клавишу или кнопку: каретка горит, фаза — с начала.
pub fn touch() {
    if let Some(now) = now() {
        SINCE.store(now, Ordering::Relaxed);
    }
}

/// Окно получило (`true`) или потеряло фокус. `true` в ответе — кадр с
/// кареткой надо перерисовать.
pub fn set_focused(on: bool) -> bool {
    let changed = BLURRED.swap(!on, Ordering::Relaxed) == on;
    if on {
        touch();
    }
    changed && LIVE.load(Ordering::Relaxed)
}

/// Горит ли каретка сейчас.
#[must_use]
pub fn on() -> bool {
    if BLURRED.load(Ordering::Relaxed) {
        return false;
    }
    now().is_none_or(|now| lit(now.saturating_sub(SINCE.load(Ordering::Relaxed))))
}

/// Начинается новый кадр: есть ли в нём каретка, скажет [`draw`].
pub fn begin_frame() {
    LIVE.store(false, Ordering::Relaxed);
}

/// В кадре есть каретка, и её пора погасить или зажечь.
#[must_use]
pub fn due() -> bool {
    LIVE.load(Ordering::Relaxed) && SHOWN.load(Ordering::Relaxed) != on()
}

/// Нарисовать каретку поля с фокусом (в погашенной фазе — только запомнить,
/// что она есть).
pub fn draw(s: &mut Surface, rect: Rect, color: Color) {
    let on = on();
    LIVE.store(true, Ordering::Relaxed);
    SHOWN.store(on, Ordering::Relaxed);
    if on {
        s.fill(rect, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blinks_then_rests() {
        assert!(lit(0));
        assert!(lit(PERIOD_MS - 1));
        assert!(!lit(PERIOD_MS));
        assert!(lit(2 * PERIOD_MS));
        assert!(!lit(REST_MS - 1));
        assert!(lit(REST_MS));
        assert!(lit(REST_MS + PERIOD_MS));
    }
}
