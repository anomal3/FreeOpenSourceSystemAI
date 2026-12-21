//! Двойной щелчок — одно правило на весь стол (21.12).
//!
//! До 21.12 каждое место считало двойной щелчок по-своему, и значки рабочего
//! стола помнили время **каждого** щелчка, но не начинали серию заново после
//! «открыть»: третий быстрый щелчок открывал значок второй раз, а одиночные
//! щелчки с паузой меньше порога (там было 700 мс) после двойного открывали
//! с одного раза (Роман на настоящей машине: «с одного клика продолжает
//! открываться то, что открывал»).
//!
//! Правило как в Windows:
//! * двойной — два нажатия по **одному и тому же** элементу не дальше
//!   [`DOUBLE_CLICK_MS`] друг от друга (время второго минус время первого);
//! * указатель между ними сдвинулся не больше чем на [`DOUBLE_CLICK_SLOP`]
//!   пикселя по каждой оси (у Windows `SM_CXDOUBLECLK` = 4);
//! * после распознанного двойного следующий щелчок начинает новую серию:
//!   третий быстрый щелчок — снова первый, не второй «двойной».
//!
//! Время — того, кто зовёт (мс от запуска): у стола это время прихода
//! нажатия (`PointerEvent::at_ms`), у программ — монотонные часы в миг
//! разбора. Часы назад (время меньше запомненного) двойного не дают: иначе
//! `saturating_sub` дал бы 0 и «двойной» из ничего.

/// Порог двойного щелчка, мс — как в Windows по умолчанию.
pub const DOUBLE_CLICK_MS: u64 = 500;

/// Насколько указатель может уйти между щелчками пары, пикселей по оси (при
/// масштабе 100 %; см. [`slop`]).
pub const DOUBLE_CLICK_SLOP: i32 = 4;

/// [`DOUBLE_CLICK_SLOP`] при масштабе интерфейса `pct` (100, 125, …, 200).
#[must_use]
pub fn slop(pct: u32) -> i32 {
    (DOUBLE_CLICK_SLOP * pct.max(100) as i32 / 100).max(DOUBLE_CLICK_SLOP)
}

/// Распознаватель двойного щелчка. `K` — чем один элемент отличается от
/// другого (номер строки, значок, окно).
#[derive(Clone, Copy, Debug)]
pub struct Clicks<K> {
    /// Первый щелчок открытой серии: элемент, время, точка.
    last: Option<(K, u64, i32, i32)>,
    /// Допуск по осям, пикселей.
    slop: i32,
}

impl<K: PartialEq + Copy> Default for Clicks<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: PartialEq + Copy> Clicks<K> {
    /// Пустой распознаватель с допуском [`DOUBLE_CLICK_SLOP`].
    #[must_use]
    pub const fn new() -> Self {
        Self { last: None, slop: DOUBLE_CLICK_SLOP }
    }

    /// С допуском `slop` пикселей (масштаб стола, см. [`slop`]).
    #[must_use]
    pub const fn with_slop(slop: i32) -> Self {
        Self { last: None, slop }
    }

    /// Поменять допуск (масштаб сменился).
    pub fn set_slop(&mut self, slop: i32) {
        self.slop = slop;
    }

    /// Нажатие по `key` в точке (`x`, `y`) в `now_ms`. Ответ — номер щелчка
    /// в серии: 1 — одиночный (выбрать), 2 — двойной (открыть). После 2
    /// серия закрыта: следующий щелчок снова 1.
    pub fn press(&mut self, key: K, x: i32, y: i32, now_ms: u64) -> u8 {
        let double = self.last.is_some_and(|(was, at, lx, ly)| {
            was == key
                && now_ms >= at
                && now_ms - at <= DOUBLE_CLICK_MS
                && (x - lx).abs() <= self.slop
                && (y - ly).abs() <= self.slop
        });
        if double {
            self.last = None;
            2
        } else {
            self.last = Some((key, now_ms, x, y));
            1
        }
    }

    /// [`Self::press`] == 2.
    pub fn double(&mut self, key: K, x: i32, y: i32, now_ms: u64) -> bool {
        self.press(key, x, y, now_ms) == 2
    }

    /// Забыть серию: щелчок мимо, Ctrl+щелчок, полоса прокрутки, новый
    /// каталог — следующий щелчок будет первым.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Время после последнего щелчка открытой серии по `key` (для журнала
    /// «второй щелчок не засчитан»), если она есть.
    #[must_use]
    pub fn since(&self, key: K, now_ms: u64) -> Option<u64> {
        self.last.filter(|(was, ..)| *was == key).map(|(_, at, ..)| now_ms.saturating_sub(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Щелчок за щелчком: (элемент, x, y, время) -> сколько раз «открыть».
    fn opens(clicks: &[(u32, i32, i32, u64)]) -> usize {
        let mut c = Clicks::new();
        clicks.iter().filter(|&&(k, x, y, t)| c.double(k, x, y, t)).count()
    }

    #[test]
    fn two_quick_clicks_are_a_double() {
        assert_eq!(opens(&[(1, 10, 10, 1000), (1, 10, 10, 1200)]), 1);
        assert_eq!(opens(&[(1, 10, 10, 1000), (1, 10, 10, 1500)]), 1);
    }

    #[test]
    fn single_clicks_after_a_double_do_not_open() {
        // Двойной, потом одиночные с паузой 600 мс — ни одного «открыть».
        let seq = [(1, 10, 10, 1000), (1, 10, 10, 1150), (1, 10, 10, 1750), (1, 10, 10, 2350), (1, 10, 10, 2950)];
        assert_eq!(opens(&seq), 1);
    }

    #[test]
    fn a_quick_triple_opens_once() {
        assert_eq!(opens(&[(1, 10, 10, 1000), (1, 10, 10, 1100), (1, 10, 10, 1200)]), 1);
        // Четвёртый быстрый — пара с третьим: так и у Windows.
        assert_eq!(opens(&[(1, 10, 10, 1000), (1, 10, 10, 1100), (1, 10, 10, 1200), (1, 10, 10, 1300)]), 2);
    }

    #[test]
    fn different_items_are_not_a_double() {
        assert_eq!(opens(&[(1, 10, 10, 1000), (2, 10, 10, 1100)]), 0);
        // Второй по другому, третий — пара со вторым.
        assert_eq!(opens(&[(1, 10, 10, 1000), (2, 10, 10, 1100), (2, 10, 10, 1200)]), 1);
    }

    #[test]
    fn moving_more_than_the_slop_is_not_a_double() {
        assert_eq!(opens(&[(1, 10, 10, 1000), (1, 15, 10, 1100)]), 0);
        assert_eq!(opens(&[(1, 10, 10, 1000), (1, 10, 5, 1100)]), 0);
        assert_eq!(opens(&[(1, 10, 10, 1000), (1, 14, 6, 1100)]), 1);
    }

    #[test]
    fn slow_second_click_starts_over() {
        assert_eq!(opens(&[(1, 10, 10, 1000), (1, 10, 10, 1501)]), 0);
        assert_eq!(opens(&[(1, 10, 10, 1000), (1, 10, 10, 1700), (1, 10, 10, 1900)]), 1);
    }

    #[test]
    fn a_clock_going_back_is_not_a_double() {
        assert_eq!(opens(&[(1, 10, 10, 5000), (1, 10, 10, 4900)]), 0);
    }

    #[test]
    fn reset_forgets_the_series() {
        let mut c = Clicks::new();
        assert!(!c.double(1u32, 0, 0, 100));
        c.reset();
        assert!(!c.double(1, 0, 0, 200));
        assert!(c.double(1, 0, 0, 300));
    }

    #[test]
    fn slop_grows_with_scale() {
        assert_eq!(slop(100), 4);
        assert_eq!(slop(200), 8);
        assert_eq!(slop(0), 4);
    }
}
