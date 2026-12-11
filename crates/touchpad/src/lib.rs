//! Тачпад Synaptics по PS/2: опознание, абсолютный режим, пакеты, жесты.
//!
//! Крейт - чистая логика без доступа к портам: порты читает `i8042` в ядре и
//! скармливает сюда байты, а здесь решается, что байты значат. Поэтому всё
//! проверяется на хосте (`cargo test -p touchpad`).
//!
//! Протокол - по «Synaptics PS/2 TouchPad Interfacing Guide»; код Linux
//! (`drivers/input/mouse/synaptics.c`, GPL-2.0) использовался как справочник
//! по значениям битов, не копировался.
//!
//! # Как с тачпадом разговаривают
//!
//! Особые команды - это четыре «Set Resolution» (`0xE8`) по два бита аргумента,
//! старшие пары первыми, и затем «Status Request» (`0xE9`), ответ которого -
//! три байта данных. Перед ними идёт «Set Scaling 1:1» (`0xE6`). Команда `0x00`
//! («Identify») отвечает: второй байт - магия `0x47`. Режим пишется той же
//! цепочкой с последующим «Set Sample Rate 20» (`0xF3 0x14`).
//!
//! # Что делает режим
//!
//! В абсолютном режиме пакет - шесть байт: положение пальца, давление `z` и
//! ширина `w`. При `w` равном 0 на панели два пальца, при 1 - три и больше (на
//! панели с признаком многопальцевости); положение в таком пакете - общая точка
//! пальцев, и этого достаточно для прокрутки двумя пальцами.

#![no_std]

/// Вторая половина ответа «Identify».
pub const MAGIC: u8 = 0x47;

/// Запросы (аргумент особой команды).
pub mod query {
    pub const IDENTIFY: u8 = 0x00;
    pub const MODES: u8 = 0x01;
    pub const CAPABILITIES: u8 = 0x02;
    pub const RESOLUTION: u8 = 0x08;
    pub const EXT_CAPS: u8 = 0x09;
    pub const EXT_CAPS_0C: u8 = 0x0C;
    pub const MAX_COORDS: u8 = 0x0D;
    pub const MIN_COORDS: u8 = 0x0F;
}

/// Биты байта режима.
pub mod mode {
    pub const ABSOLUTE: u8 = 0x80;
    pub const HIGH_RATE: u8 = 0x40;
    pub const DISABLE_GESTURE: u8 = 0x04;
    pub const W_MODE: u8 = 0x01;
}

/// Скорость, которой записывается режим (`0xF3`, 20).
pub const MODE_RATE: u8 = 0x14;
/// Скорость-метка «следующая команда - гостевому устройству» (TrackPoint).
pub const GUEST_RATE: u8 = 0x28;

/// Четыре пары битов особой команды, старшая первой.
#[must_use]
pub const fn slices(byte: u8) -> [u8; 4] {
    [byte >> 6, (byte >> 4) & 3, (byte >> 2) & 3, byte & 3]
}

/// Три байта ответа как число.
#[must_use]
pub const fn word(resp: [u8; 3]) -> u32 {
    ((resp[0] as u32) << 16) | ((resp[1] as u32) << 8) | resp[2] as u32
}

/// Что известно о тачпаде.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub minor: u8,
    pub major: u8,
    /// Ответ `MODES` (идентификатор модели).
    pub model: u32,
    /// Ответ `CAPABILITIES`.
    pub caps: u32,
    /// Ответ `EXT_CAPS_0C` (0, если не спрашивали).
    pub ext_0c: u32,
    /// Разрешение, точек на миллиметр (0 - неизвестно).
    pub x_res: u32,
    pub y_res: u32,
    /// Границы координат (0/0 - неизвестны).
    pub x_min: i32,
    pub x_max: i32,
    pub y_min: i32,
    pub y_max: i32,
}

impl Info {
    /// Разобрать ответ «Identify»: `None`, если это не Synaptics.
    #[must_use]
    pub fn identify(resp: [u8; 3]) -> Option<Self> {
        if resp[1] != MAGIC {
            return None;
        }
        Some(Self { minor: resp[0], major: resp[2] & 0x0F, ..Self::default() })
    }

    /// Сколько ещё расширенных запросов умеет панель (биты 22:20 `caps`).
    #[must_use]
    pub const fn ext_requests(&self) -> u32 {
        (self.caps >> 20) & 7
    }

    /// Есть расширенный режим `W` (бит 23).
    #[must_use]
    pub const fn extended(&self) -> bool {
        self.caps & (1 << 23) != 0
    }

    /// Панель сообщает о двух и трёх пальцах (бит 1) - расширенную тоже
    /// считаем, на ней `w` 0 и 1 означают то же.
    #[must_use]
    pub const fn multifinger(&self) -> bool {
        self.caps & (1 << 1) != 0 || self.extended()
    }

    /// Есть средняя кнопка (бит 18).
    #[must_use]
    pub const fn middle_button(&self) -> bool {
        self.caps & (1 << 18) != 0
    }

    /// Гостевое устройство (TrackPoint) за панелью (бит 7).
    #[must_use]
    pub const fn pass_through(&self) -> bool {
        self.caps & (1 << 7) != 0
    }

    /// Панель-кнопка (clickpad): нажатие - сама панель.
    #[must_use]
    pub const fn clickpad(&self) -> bool {
        self.ext_0c & 0x10_0000 != 0
    }

    /// Новый абсолютный формат (бит 7 модели).
    #[must_use]
    pub const fn new_abs(&self) -> bool {
        self.model & 0x80 != 0
    }

    /// Нужны ли запросы границ (`0x0D`) и (`0x0F`).
    #[must_use]
    pub const fn has_max(&self) -> bool {
        self.ext_0c & 0x02_0000 != 0
    }

    #[must_use]
    pub const fn has_min(&self) -> bool {
        self.ext_0c & 0x00_2000 != 0
    }

    /// Байт режима, который надо записать.
    #[must_use]
    pub const fn mode_byte(&self) -> u8 {
        let mut mode = mode::ABSOLUTE | mode::HIGH_RATE;
        if self.major >= 4 {
            mode |= mode::DISABLE_GESTURE;
        }
        if self.extended() {
            mode |= mode::W_MODE;
        }
        mode
    }

    /// Ответ запроса границ -> (x, y).
    #[must_use]
    pub const fn coords(resp: [u8; 3]) -> (i32, i32) {
        let x = ((resp[0] as i32) << 5) | (((resp[1] & 0x0F) as i32) << 1);
        let y = ((resp[2] as i32) << 5) | (((resp[1] & 0xF0) as i32) >> 3);
        (x, y)
    }

    /// Ответ запроса разрешения: `(x, y)` точек на миллиметр, если верен.
    #[must_use]
    pub const fn resolution(resp: [u8; 3]) -> Option<(u32, u32)> {
        if resp[0] != 0 && resp[1] & 0x80 != 0 && resp[2] != 0 { Some((resp[0] as u32, resp[2] as u32)) } else { None }
    }
}

/// Настройки жестов - их меняют в «Параметрах».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Прокрутка двумя пальцами.
    pub scroll: bool,
    /// Направление «как на телефоне»: пальцы вниз - страница вниз к началу.
    pub natural: bool,
    /// Касание - щелчок (два пальца - правая кнопка).
    pub tap: bool,
}

impl Settings {
    pub const DEFAULT: Self = Self { scroll: true, natural: false, tap: true };
}

/// Один отчёт для очереди указателя.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub dx: i32,
    pub dy: i32,
    /// Колесо: положительное - от себя (страница едет к началу).
    pub wheel: i32,
    /// Горизонтальное колесо: положительное - вправо.
    pub hwheel: i32,
    /// Кнопки: бит 0 левая, 1 правая, 2 средняя.
    pub buttons: u8,
}

/// Давление, с которого палец считается лежащим на панели.
pub const Z_TOUCH: i32 = 25;
/// Дольше этого касание - не щелчок.
pub const TAP_MS: u64 = 250;
/// Пикселей на миллиметр хода пальца.
const PX_PER_MM: i32 = 12;
/// Миллиметров пальцев на один щелчок колеса.
const SCROLL_MM: i32 = 4;
/// Миллиметров, в пределах которых касание ещё щелчок.
const TAP_MM: i32 = 2;
/// Если разрешение неизвестно.
const DEFAULT_RES: i32 = 50;
/// Скачок больше этого (в миллиметрах) - не движение, а новая посадка пальца.
const JUMP_MM: i32 = 40;

/// Разбор потока байт тачпада и жесты.
pub struct Pad {
    info: Info,
    buf: [u8; 6],
    len: usize,
    /// Идёт обычный трёхбайтовый пакет (панель вернулась в относительный режим).
    plain: bool,
    /// Уже пришёл хотя бы один настоящий абсолютный пакет.
    abs_seen: bool,
    touching: bool,
    fingers: u8,
    max_fingers: u8,
    last_x: i32,
    last_y: i32,
    start_t: u64,
    travel: i32,
    button_in_touch: bool,
    rem_x: i32,
    rem_y: i32,
    scroll_x: i32,
    scroll_y: i32,
    pad_buttons: u8,
    guest_buttons: u8,
    /// Сколько пакетов разобрано (для журнала).
    pub packets: u32,
    /// Сколько байт отброшено при выравнивании.
    pub dropped: u32,
}

impl Pad {
    #[must_use]
    pub const fn new(info: Info) -> Self {
        Self {
            info,
            buf: [0; 6],
            len: 0,
            plain: false,
            abs_seen: false,
            touching: false,
            fingers: 0,
            max_fingers: 0,
            last_x: 0,
            last_y: 0,
            start_t: 0,
            travel: 0,
            button_in_touch: false,
            rem_x: 0,
            rem_y: 0,
            scroll_x: 0,
            scroll_y: 0,
            pad_buttons: 0,
            guest_buttons: 0,
            packets: 0,
            dropped: 0,
        }
    }

    #[must_use]
    pub const fn info(&self) -> &Info {
        &self.info
    }

    fn res_x(&self) -> i32 {
        if self.info.x_res == 0 { DEFAULT_RES } else { self.info.x_res as i32 }
    }

    fn res_y(&self) -> i32 {
        if self.info.y_res == 0 { DEFAULT_RES } else { self.info.y_res as i32 }
    }

    /// Принять байт. `now_ms` - время в миллисекундах от запуска; готовые
    /// отчёты отдаются в `emit` (щелчок - два отчёта подряд).
    pub fn feed(&mut self, byte: u8, now_ms: u64, set: Settings, mut emit: impl FnMut(Report)) {
        if self.len == 0 {
            if byte & 0xC8 == 0x80 {
                self.plain = false;
            } else if !self.abs_seen && byte & 0x08 != 0 && byte & 0xC0 == 0 {
                // Обычный пакет: панель не перешла в абсолютный режим. Пока не
                // пришёл ни один абсолютный пакет, это единственный способ
                // остаться с рабочей мышью; потом такой байт - мусор.
                self.plain = true;
            } else {
                self.dropped = self.dropped.wrapping_add(1);
                return;
            }
        } else if !self.plain && self.len == 3 && byte & 0xC8 != 0xC0 {
            // Четвёртый байт абсолютного пакета не сошёлся - пакет сбит.
            self.dropped = self.dropped.wrapping_add(1);
            self.len = 0;
            return self.feed(byte, now_ms, set, emit);
        }
        self.buf[self.len] = byte;
        self.len += 1;
        let need = if self.plain { 3 } else { 6 };
        if self.len < need {
            return;
        }
        self.len = 0;
        self.packets = self.packets.wrapping_add(1);
        let buf = self.buf;
        if self.plain {
            self.relative([buf[0], buf[1], buf[2]], &mut emit);
        } else if buf[0] & 0xFC == 0x84 && buf[3] & 0xCC == 0xC4 {
            // Пакет гостя (TrackPoint): обычный пакет лежит в байтах 1, 4, 5.
            self.relative([buf[1], buf[4], buf[5]], &mut emit);
        } else {
            self.abs_seen = true;
            self.absolute(&buf, now_ms, set, &mut emit);
        }
    }

    fn merged(&self) -> u8 {
        self.pad_buttons | self.guest_buttons
    }

    /// Обычный пакет мыши: гость или панель вне абсолютного режима.
    fn relative(&mut self, packet: [u8; 3], emit: &mut impl FnMut(Report)) {
        let [flags, x, y] = packet;
        if flags & 0xC0 != 0 {
            return;
        }
        let dx = i32::from(x) - if flags & 0x10 != 0 { 256 } else { 0 };
        let dy = i32::from(y) - if flags & 0x20 != 0 { 256 } else { 0 };
        self.guest_buttons = flags & 0x07;
        emit(Report { dx, dy: -dy, wheel: 0, hwheel: 0, buttons: self.merged() });
    }

    fn absolute(&mut self, b: &[u8; 6], now: u64, set: Settings, emit: &mut impl FnMut(Report)) {
        let w = ((b[0] & 0x30) >> 2) | ((b[0] & 0x04) >> 1) | ((b[3] & 0x04) >> 2);
        let x = (i32::from(b[3] & 0x10) << 8) | (i32::from(b[1] & 0x0F) << 8) | i32::from(b[4]);
        let y = (i32::from(b[3] & 0x20) << 7) | (i32::from(b[1] & 0xF0) << 4) | i32::from(b[5]);
        let z = i32::from(b[2]);

        let mut buttons = 0u8;
        let xor = (b[0] ^ b[3]) & 1 != 0;
        if self.info.clickpad() {
            // Нажатие панели приходит как «средняя» - это основная кнопка.
            if xor {
                buttons |= 1;
            }
            // Нижний правый угол панели - правая кнопка, как в Windows.
            if xor && self.in_right_zone(x, y) {
                buttons = 2;
            }
        } else {
            if b[0] & 1 != 0 {
                buttons |= 1;
            }
            if self.info.middle_button() && xor {
                buttons |= 4;
            }
        }
        if b[0] & 2 != 0 {
            buttons |= 2;
        }

        let touching = z >= Z_TOUCH;
        let multi = self.info.multifinger();
        let fingers: u8 = if !touching {
            0
        } else if multi && w == 0 {
            2
        } else if multi && w == 1 {
            3
        } else {
            1
        };

        let mut report = Report::default();
        let changed_buttons = buttons != self.pad_buttons;
        if changed_buttons && touching {
            self.button_in_touch = true;
        }

        if !touching {
            if self.touching {
                self.lift(now, set, buttons, emit);
            }
            self.touching = false;
            self.fingers = 0;
        } else if !self.touching {
            self.touching = true;
            self.fingers = fingers;
            self.max_fingers = fingers;
            self.last_x = x;
            self.last_y = y;
            self.start_t = now;
            self.travel = 0;
            self.button_in_touch = changed_buttons || buttons != 0;
            self.rem_x = 0;
            self.rem_y = 0;
            self.scroll_x = 0;
            self.scroll_y = 0;
        } else if fingers != self.fingers {
            // Число пальцев сменилось: точка - другая, ход от неё, а не от
            // прежней (иначе курсор или страница прыгнут).
            self.fingers = fingers;
            self.max_fingers = self.max_fingers.max(fingers);
            self.last_x = x;
            self.last_y = y;
            self.rem_x = 0;
            self.rem_y = 0;
            self.scroll_x = 0;
            self.scroll_y = 0;
        } else {
            let dxu = x - self.last_x;
            let dyu = y - self.last_y;
            self.last_x = x;
            self.last_y = y;
            let (rx, ry) = (self.res_x(), self.res_y());
            if dxu.abs() > JUMP_MM * rx || dyu.abs() > JUMP_MM * ry {
                // Палец переставили: ход не считается.
            } else {
                self.travel += dxu.abs() * 10 / rx + dyu.abs() * 10 / ry;
                if fingers == 2 && set.scroll {
                    self.scroll(dxu, dyu, set, &mut report);
                } else if fingers == 1 || fingers == 2 {
                    let num_x = dxu * PX_PER_MM + self.rem_x;
                    let num_y = dyu * PX_PER_MM + self.rem_y;
                    report.dx = num_x / rx;
                    self.rem_x = num_x % rx;
                    // Ось Y панели растёт вверх, экрана - вниз.
                    report.dy = -(num_y / ry);
                    self.rem_y = num_y % ry;
                }
            }
        }

        self.pad_buttons = buttons;
        report.buttons = self.merged();
        if report.dx != 0 || report.dy != 0 || report.wheel != 0 || report.hwheel != 0 || changed_buttons {
            emit(report);
        }
    }

    fn scroll(&mut self, dxu: i32, dyu: i32, set: Settings, report: &mut Report) {
        // Ось выбирается по более длинному ходу: вертикальная прокрутка не
        // должна сыпать горизонтальной от дрожи пальцев.
        let sign = if set.natural { -1 } else { 1 };
        if dyu.abs() * self.res_x() >= dxu.abs() * self.res_y() {
            self.scroll_y += dyu;
            let step = SCROLL_MM * self.res_y();
            let notches = self.scroll_y / step;
            self.scroll_y -= notches * step;
            report.wheel = notches * sign;
        } else {
            self.scroll_x += dxu;
            let step = SCROLL_MM * self.res_x();
            let notches = self.scroll_x / step;
            self.scroll_x -= notches * step;
            // Пальцы вправо - вид едет вправо (как колесо), естественный ход
            // - наоборот.
            report.hwheel = notches * sign;
        }
    }

    /// Палец поднят: был ли это щелчок.
    fn lift(&mut self, now: u64, set: Settings, buttons: u8, emit: &mut impl FnMut(Report)) {
        let quick = now.wrapping_sub(self.start_t) <= TAP_MS;
        let still = self.travel <= TAP_MM * 10 * 2;
        if !(set.tap && quick && still && !self.button_in_touch) {
            return;
        }
        let tap = match self.max_fingers {
            1 => 1,
            2 => 2,
            _ => return,
        };
        let held = buttons | self.guest_buttons;
        emit(Report { buttons: held | tap, ..Report::default() });
        emit(Report { buttons: held, ..Report::default() });
    }

    fn in_right_zone(&self, x: i32, y: i32) -> bool {
        let (x0, x1, y0, y1) = (self.info.x_min, self.info.x_max, self.info.y_min, self.info.y_max);
        if x1 <= x0 || y1 <= y0 {
            return false;
        }
        // Правые 40 % ширины и нижние 25 % высоты.
        x >= x0 + (x1 - x0) * 6 / 10 && y <= y0 + (y1 - y0) / 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> Info {
        Info { major: 8, caps: (1 << 23) | (1 << 1), model: 0x80, x_res: 50, y_res: 50, ..Info::default() }
    }

    /// Шесть байт абсолютного пакета.
    fn packet(x: i32, y: i32, z: i32, w: u8, left: bool) -> [u8; 6] {
        let b0 = 0x80 | (((w >> 2) & 3) << 4) | (((w >> 1) & 1) << 2) | u8::from(left);
        let b3 = 0xC0 | ((w & 1) << 2) | ((((x >> 12) & 1) as u8) << 4) | ((((y >> 12) & 1) as u8) << 5);
        let b1 = ((((y >> 8) & 0xF) as u8) << 4) | (((x >> 8) & 0xF) as u8);
        [b0, b1, z as u8, b3, (x & 0xFF) as u8, (y & 0xFF) as u8]
    }

    fn run(pad: &mut Pad, bytes: &[u8], now: u64, set: Settings) -> Vec<Report> {
        let mut out = Vec::new();
        for &b in bytes {
            pad.feed(b, now, set, |r| out.push(r));
        }
        out
    }

    extern crate std;
    use std::vec::Vec;

    #[test]
    fn identify_needs_magic() {
        assert!(Info::identify([0x00, 0x47, 0x08]).is_some_and(|i| i.major == 8));
        assert!(Info::identify([0x00, 0x00, 0x00]).is_none());
        assert_eq!(slices(0b1110_0100), [3, 2, 1, 0]);
    }

    #[test]
    fn mode_byte_for_modern_pad() {
        assert_eq!(info().mode_byte(), 0x80 | 0x40 | 0x04 | 0x01);
        assert_eq!(Info::coords([0x2C, 0x35, 0x25]), ((0x2C << 5) | (5 << 1), (0x25 << 5) | (3 << 1)));
    }

    #[test]
    fn one_finger_moves() {
        let mut pad = Pad::new(info());
        let set = Settings::DEFAULT;
        run(&mut pad, &packet(2000, 2000, 60, 5, false), 0, set);
        let out = run(&mut pad, &packet(2050, 2000, 60, 5, false), 10, set);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].dx, 12);
        assert_eq!(out[0].dy, 0);
        let out = run(&mut pad, &packet(2050, 2050, 60, 5, false), 20, set);
        assert_eq!(out[0].dy, -12);
    }

    #[test]
    fn two_fingers_scroll() {
        let mut pad = Pad::new(info());
        let set = Settings::DEFAULT;
        run(&mut pad, &packet(2000, 2000, 60, 0, false), 0, set);
        let mut wheel = 0;
        for step in 1..=6 {
            for r in run(&mut pad, &packet(2000, 2000 + step * 100, 60, 0, false), step as u64 * 10, set) {
                assert_eq!(r.dx, 0);
                assert_eq!(r.dy, 0);
                wheel += r.wheel;
            }
        }
        // 600 точек при шаге 200 - три щелчка вверх.
        assert_eq!(wheel, 3);
        let mut natural = Pad::new(info());
        let set = Settings { natural: true, ..set };
        run(&mut natural, &packet(2000, 2000, 60, 0, false), 0, set);
        let out = run(&mut natural, &packet(2000, 2400, 60, 0, false), 10, set);
        assert_eq!(out[0].wheel, -2);
    }

    #[test]
    fn two_fingers_scroll_sideways() {
        let mut pad = Pad::new(info());
        let set = Settings::DEFAULT;
        run(&mut pad, &packet(2000, 2000, 60, 0, false), 0, set);
        let out = run(&mut pad, &packet(2400, 2000, 60, 0, false), 10, set);
        assert_eq!(out[0].hwheel, 2);
        assert_eq!(out[0].wheel, 0);
    }

    #[test]
    fn tap_clicks_only_when_short_and_still() {
        let mut pad = Pad::new(info());
        let set = Settings::DEFAULT;
        run(&mut pad, &packet(2000, 2000, 60, 5, false), 0, set);
        let out = run(&mut pad, &packet(2000, 2000, 0, 0, false), 100, set);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].buttons, 1);
        assert_eq!(out[1].buttons, 0);
        // Долго - не щелчок.
        run(&mut pad, &packet(2000, 2000, 60, 5, false), 1000, set);
        assert!(run(&mut pad, &packet(2000, 2000, 0, 0, false), 1600, set).is_empty());
        // Выключено - не щелчок.
        let off = Settings { tap: false, ..set };
        run(&mut pad, &packet(2000, 2000, 60, 5, false), 2000, off);
        assert!(run(&mut pad, &packet(2000, 2000, 0, 0, false), 2050, off).is_empty());
    }

    #[test]
    fn two_finger_tap_is_right_click() {
        let mut pad = Pad::new(info());
        let set = Settings::DEFAULT;
        run(&mut pad, &packet(2000, 2000, 60, 0, false), 0, set);
        let out = run(&mut pad, &packet(2000, 2000, 0, 0, false), 80, set);
        assert_eq!(out[0].buttons, 2);
    }

    #[test]
    fn lost_byte_resyncs() {
        let mut pad = Pad::new(info());
        let set = Settings::DEFAULT;
        run(&mut pad, &packet(2000, 2000, 60, 5, false), 0, set);
        // Пакет потерял четыре байта: байты соседа не должны стать курсором.
        let mut stream = Vec::new();
        stream.extend_from_slice(&packet(2050, 2000, 60, 5, false)[..2]);
        stream.extend_from_slice(&packet(2100, 2000, 60, 5, false));
        let out = run(&mut pad, &stream, 10, set);
        assert!(pad.dropped > 0);
        assert!(out.iter().all(|r| r.dx.abs() <= 24 && r.buttons == 0));
        // Не позже второго следующего пакета разбор снова в такте.
        let mut seen = 0;
        for step in 0..3 {
            seen += run(&mut pad, &packet(2200 + step * 50, 2000, 60, 5, false), 20, set).len();
        }
        assert!(seen >= 1);
    }

    #[test]
    fn plain_packets_still_work() {
        let mut pad = Pad::new(info());
        let out = run(&mut pad, &[0x09, 5, 3], 0, Settings::DEFAULT);
        assert_eq!(out[0].dx, 5);
        assert_eq!(out[0].dy, -3);
        assert_eq!(out[0].buttons, 1);
    }

    #[test]
    fn guest_packet_is_forwarded() {
        let mut pad = Pad::new(info());
        // Гость: байты 1, 4, 5 - обычный пакет (левая, dx 4, dy 2).
        let out = run(&mut pad, &[0x84, 0x09, 0, 0xC4, 4, 2], 0, Settings::DEFAULT);
        assert_eq!(out[0].dx, 4);
        assert_eq!(out[0].dy, -2);
        assert_eq!(out[0].buttons, 1);
    }

    #[test]
    fn clickpad_button_and_zone() {
        let mut i = info();
        i.ext_0c = 0x10_0000;
        i.x_min = 1000;
        i.x_max = 5000;
        i.y_min = 1000;
        i.y_max = 4000;
        let mut pad = Pad::new(i);
        let set = Settings::DEFAULT;
        // Палец в левой части, панель нажата: b0 бит 0 = 0, b3 бит 0 = 1 -> xor.
        let mut p = packet(2000, 3000, 60, 5, false);
        p[3] |= 1;
        let out = run(&mut pad, &p, 0, set);
        assert_eq!(out.last().map(|r| r.buttons), Some(1));
        let mut p = packet(4800, 1100, 60, 5, false);
        p[3] |= 1;
        let out = run(&mut pad, &p, 10, set);
        assert_eq!(out.last().map(|r| r.buttons), Some(2));
    }
}
