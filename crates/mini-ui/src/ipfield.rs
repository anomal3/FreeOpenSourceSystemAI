//! Поле адреса IPv4 из четырёх ячеек — как «IP-адрес» в окне Windows
//! «Свойства: IP версии 4 (TCP/IPv4)» (11.12, Роман на ThinkPad P52: поле
//! принимало «583.123.743.875», точки приходилось печатать самому).
//!
//! # Как ведёт себя
//!
//! Четыре ячейки по 0–255, точки между ними нарисованы. Три цифры в ячейке —
//! каретка сама уходит в следующую (и точка сразу за этим не уводит ещё
//! дальше: человек, печатающий «255.255.255.0», ставит точку по привычке).
//! Точка, запятая или пробел — к следующей ячейке. Backspace в начале
//! ячейки — к предыдущей, стирая её последнюю цифру; стрелки и Home/End
//! ходят через ячейки. Число больше 255 не принимается: в ячейке остаётся
//! 255 и появляется предупреждение «… укажите значение от 0 до 255» (как
//! в Windows). Вставка целого адреса (`10.0.2.15`, `10.0.2.15/24`) заполняет
//! все ячейки; Ctrl+A выделяет всё — следующая цифра начинает адрес заново.
//!
//! Поле общее: «Сетевые подключения» (`/bin/ncpa`, коды клавиш договора окна —
//! [`IpField::key`]) и «Параметры › Сеть» в ядре (там свои коды клавиш, и
//! оно зовёт [`IpField::digit`], [`IpField::dot`] и остальные напрямую).
//! Рамку поля рисует программа (у каждой своя); здесь — содержимое
//! ([`IpField::draw`]) и попадание щелчка ([`IpField::click`]).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::filedlg::{KEY_DELETE, KEY_END, KEY_HOME, KEY_LEFT, KEY_NAMED, KEY_RIGHT, MOD_CTRL, MOD_SHIFT};
use crate::paint::{self, Ctx};
use crate::typeface::Role;
use crate::{Color, Rect, Surface, draw};

const BACKSPACE: u32 = 0x08;
/// `Insert` из договора клавиш (Shift+Insert — вставить).
const KEY_INSERT: u32 = KEY_NAMED + 11;

/// Четыре ячейки адреса, каретка и выделение.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct IpField {
    /// Цифры ячеек (не больше трёх, только ASCII-цифры).
    cells: [String; 4],
    /// Ячейка с кареткой.
    cell: usize,
    /// Каретка внутри ячейки, в цифрах.
    caret: usize,
    /// Выделено всё поле (Ctrl+A): цифра начинает адрес заново.
    all: bool,
    /// Выделена вся ячейка (в неё перешли): цифра заменяет её.
    whole: bool,
    /// В ячейку перешли сами после третьей цифры: точка сразу за этим —
    /// привычка, а не просьба уйти ещё дальше.
    advanced: bool,
    /// Последнее предупреждение (число больше 255) — забирает программа.
    warning: Option<String>,
}

/// Значение ячейки (пустая — `None`).
fn number(cell: &str) -> Option<u32> {
    if cell.is_empty() {
        return None;
    }
    cell.parse::<u32>().ok()
}

fn too_big(value: u32) -> String {
    format!("{value} — неверное значение. Укажите значение от 0 до 255.")
}

impl IpField {
    /// Пустое поле.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Поле с адресом из текста (`10.0.2.15`, `10.0.2.15/24`; пусто — пустое).
    #[must_use]
    pub fn from_text(text: &str) -> Self {
        let mut field = Self::new();
        field.set_text(text);
        field
    }

    /// Поле с адресом.
    #[must_use]
    pub fn from_octets(octets: [u8; 4]) -> Self {
        let mut field = Self::new();
        for (cell, octet) in field.cells.iter_mut().zip(octets) {
            *cell = format!("{octet}");
        }
        field.caret = field.cells[0].len();
        field
    }

    /// Заменить адрес текстом: числа по порядку, всё прочее — разделители;
    /// больше 255 — 255, лишнее (длина префикса `/24`) отбрасывается.
    pub fn set_text(&mut self, text: &str) {
        *self = Self::new();
        for (cell, group) in self.cells.iter_mut().zip(groups(text)) {
            *cell = clamp_group(&group).0;
        }
        self.caret = self.cells[0].len();
    }

    /// Стереть всё.
    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// Пусто ли поле целиком.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cells.iter().all(String::is_empty)
    }

    /// Все четыре ячейки заполнены.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.value().is_some()
    }

    /// Адрес, если заполнены все четыре ячейки.
    #[must_use]
    pub fn value(&self) -> Option<[u8; 4]> {
        let mut out = [0u8; 4];
        for (slot, cell) in out.iter_mut().zip(&self.cells) {
            *slot = u8::try_from(number(cell)?).ok()?;
        }
        Some(out)
    }

    /// Адрес как текст: `10.0.2.15`; пустое поле — пустая строка; незаполненные
    /// ячейки пустые (`10..2.15`) — так видно, чего не хватает.
    #[must_use]
    pub fn text(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let parts: Vec<String> = self.cells.iter().map(|cell| number(cell).map_or_else(String::new, |n| format!("{n}"))).collect();
        parts.join(".")
    }

    /// Цифры ячейки `index` (для проверок и снимков).
    #[must_use]
    pub fn cell_text(&self, index: usize) -> &str {
        self.cells.get(index).map_or("", String::as_str)
    }

    /// Ячейка с кареткой.
    #[must_use]
    pub fn cell(&self) -> usize {
        self.cell
    }

    /// Забрать предупреждение (число больше 255), если оно было.
    pub fn take_warning(&mut self) -> Option<String> {
        self.warning.take()
    }

    /// Фокус пришёл в поле (Tab, щелчок по подписи): каретка — в первую
    /// ячейку, её цифры выделены.
    pub fn enter(&mut self) {
        self.cell = 0;
        self.caret = self.cells[0].len();
        self.all = false;
        self.whole = !self.cells[0].is_empty();
        self.advanced = false;
    }

    /// Выделить всё (Ctrl+A).
    pub fn select_all(&mut self) {
        self.all = !self.is_empty();
        self.whole = false;
        self.advanced = false;
        self.cell = 0;
        self.caret = self.cells[0].len();
    }

    /// Выделенное снять перед правкой: `true` — что-то стёрто.
    fn take_selection(&mut self) -> bool {
        if self.all {
            self.cells = Default::default();
            self.cell = 0;
            self.caret = 0;
            self.all = false;
            self.whole = false;
            return true;
        }
        if self.whole {
            self.cells[self.cell].clear();
            self.caret = 0;
            self.whole = false;
            return true;
        }
        false
    }

    /// Перейти в ячейку `index` с кареткой в конце; её цифры выделены.
    fn go(&mut self, index: usize) {
        self.cell = index;
        self.caret = self.cells[index].len();
        self.whole = !self.cells[index].is_empty();
        self.all = false;
    }

    /// Цифра. `true` — поле изменилось.
    pub fn digit(&mut self, digit: u8) -> bool {
        if digit > 9 {
            return false;
        }
        self.take_selection();
        self.advanced = false;
        if self.cells[self.cell].len() >= 3 {
            // Полная ячейка с кареткой в конце: цифра — уже в следующую.
            if self.caret >= 3 && self.cell < 3 {
                self.cell += 1;
                self.cells[self.cell].clear();
                self.caret = 0;
            } else {
                return false;
            }
        }
        let caret = self.caret.min(self.cells[self.cell].len());
        self.cells[self.cell].insert(caret, char::from(b'0' + digit));
        self.caret = caret + 1;
        if let Some(value) = number(&self.cells[self.cell]).filter(|value| *value > 255) {
            self.cells[self.cell] = String::from("255");
            self.caret = 3;
            self.warning = Some(too_big(value));
        }
        if self.cells[self.cell].len() == 3 && self.caret == 3 && self.cell < 3 {
            self.go(self.cell + 1);
            self.advanced = true;
        }
        true
    }

    /// Точка (запятая, пробел): к следующей ячейки. `true` — каретка ушла.
    pub fn dot(&mut self) -> bool {
        if self.advanced {
            self.advanced = false;
            return false;
        }
        self.all = false;
        if self.cells[self.cell].is_empty() || self.cell >= 3 {
            return false;
        }
        self.go(self.cell + 1);
        true
    }

    /// Backspace. `true` — поле изменилось.
    pub fn backspace(&mut self) -> bool {
        self.advanced = false;
        if self.take_selection() {
            return true;
        }
        if self.caret > 0 {
            self.caret -= 1;
            self.cells[self.cell].remove(self.caret);
            return true;
        }
        if self.cell > 0 {
            // В начале ячейки — к предыдущей, стирая её последнюю цифру: так
            // адрес стирается подряд, как обычная строка.
            self.cell -= 1;
            self.caret = self.cells[self.cell].len();
            if self.caret > 0 {
                self.caret -= 1;
                self.cells[self.cell].remove(self.caret);
                return true;
            }
        }
        false
    }

    /// Delete. `true` — поле изменилось.
    pub fn delete(&mut self) -> bool {
        self.advanced = false;
        if self.take_selection() {
            return true;
        }
        if self.caret < self.cells[self.cell].len() {
            self.cells[self.cell].remove(self.caret);
            return true;
        }
        false
    }

    /// Стрелка влево.
    pub fn left(&mut self) {
        let was = self.all || self.whole;
        self.all = false;
        self.whole = false;
        self.advanced = false;
        if was {
            self.caret = 0;
        } else if self.caret > 0 {
            self.caret -= 1;
        } else if self.cell > 0 {
            self.cell -= 1;
            self.caret = self.cells[self.cell].len();
        }
    }

    /// Стрелка вправо.
    pub fn right(&mut self) {
        let was = self.all || self.whole;
        self.all = false;
        self.whole = false;
        self.advanced = false;
        if was {
            self.caret = self.cells[self.cell].len();
        } else if self.caret < self.cells[self.cell].len() {
            self.caret += 1;
        } else if self.cell < 3 {
            self.cell += 1;
            self.caret = 0;
        }
    }

    /// Home — в начало адреса.
    pub fn home(&mut self) {
        self.all = false;
        self.whole = false;
        self.advanced = false;
        self.cell = 0;
        self.caret = 0;
    }

    /// End — в конец адреса.
    pub fn end(&mut self) {
        self.all = false;
        self.whole = false;
        self.advanced = false;
        self.cell = 3;
        self.caret = self.cells[3].len();
    }

    /// Вставить текст. Целый адрес (два числа и больше) заполняет поле с
    /// первой ячейки; одно число печатается в ячейку с каретки, как цифры.
    /// `true` — поле изменилось.
    pub fn paste(&mut self, text: &str) -> bool {
        let found = groups(text);
        match found.len() {
            0 => false,
            1 => {
                let mut changed = false;
                for ch in found[0].bytes() {
                    changed |= self.digit(ch - b'0');
                }
                changed
            }
            _ => {
                *self = Self { warning: self.warning.take(), ..Self::new() };
                for (cell, group) in self.cells.iter_mut().zip(found.iter()) {
                    let (digits, over) = clamp_group(group);
                    if let Some(value) = over {
                        self.warning = Some(too_big(value));
                    }
                    *cell = digits;
                }
                let last = found.len().min(4) - 1;
                self.cell = last;
                self.caret = self.cells[last].len();
                true
            }
        }
    }

    /// Клавиша по договору окна (`user_abi::WIN_KEY_*`, как у
    /// [`crate::filedlg::Line::key`]): `None` — не своя (Tab, Enter, Esc,
    /// стрелки вверх-вниз); `Some(changed)` — разобрана. Буквы поле
    /// съедает молча: в адрес их не напечатать.
    pub fn key(&mut self, code: u32, mods: i32, latin: u32) -> Option<bool> {
        let ctrl = mods & MOD_CTRL != 0;
        let shift = mods & MOD_SHIFT != 0;
        let letter = |want: char| char::from_u32(latin).is_some_and(|ch| ch.to_ascii_lowercase() == want);
        if (ctrl && letter('v')) || (shift && !ctrl && code == KEY_INSERT) {
            let text = crate::filedlg::clipboard_text().unwrap_or_default();
            return Some(self.paste(&text));
        }
        if ctrl && (letter('c') || code == KEY_INSERT) {
            let text = self.text();
            if !text.is_empty() {
                crate::filedlg::set_clipboard_text(&text);
            }
            return Some(false);
        }
        if ctrl && letter('a') {
            self.select_all();
            return Some(false);
        }
        match code {
            BACKSPACE => Some(self.backspace()),
            KEY_DELETE => Some(self.delete()),
            KEY_LEFT => {
                self.left();
                Some(false)
            }
            KEY_RIGHT => {
                self.right();
                Some(false)
            }
            KEY_HOME => {
                self.home();
                Some(false)
            }
            KEY_END => {
                self.end();
                Some(false)
            }
            code if code < KEY_NAMED && !ctrl => {
                let ch = char::from_u32(code)?;
                if ch.is_control() {
                    return None;
                }
                if let Some(digit) = ch.to_digit(10).filter(|_| ch.is_ascii_digit()) {
                    return Some(self.digit(digit as u8));
                }
                // Точка на русской раскладке — «ю» той же клавиши: смотрим и
                // на латинскую букву клавиши.
                if matches!(ch, '.' | ',' | ' ') || char::from_u32(latin) == Some('.') {
                    self.dot();
                    return Some(false);
                }
                Some(false)
            }
            _ => None,
        }
    }

    /// Ширина точки-разделителя и ячейки в прямоугольнике `inner`.
    fn slots(ctx: Ctx, role: Role, inner: Rect) -> (u32, u32) {
        let dot = ctx.face(role).width(".").max(1) + ctx.px(4);
        let cell = inner.w.saturating_sub(dot * 3) / 4;
        (cell, dot)
    }

    /// Прямоугольник ячейки `index` внутри `inner`.
    fn slot(ctx: Ctx, role: Role, inner: Rect, index: usize) -> Rect {
        let (cell, dot) = Self::slots(ctx, role, inner);
        Rect::new(inner.x + (index as u32 * (cell + dot)) as i32, inner.y, cell, inner.h)
    }

    /// Щелчок в точке `x` прямоугольника `inner` (тот же, что у
    /// [`IpField::draw`]): каретка — в ячейку под ним, в конец.
    pub fn click(&mut self, ctx: Ctx, role: Role, inner: Rect, x: i32) {
        let index = (0..4).find(|&n| x < Self::slot(ctx, role, inner, n).right() + (Self::slots(ctx, role, inner).1 / 2) as i32).unwrap_or(3);
        self.all = false;
        self.whole = false;
        self.advanced = false;
        self.cell = index;
        self.caret = self.cells[index].len();
    }

    /// Нарисовать ячейки, точки и каретку внутри `inner` (рамку и заливку
    /// рисует программа). `ink` — цифры, `dots` — точки; `focused` — с
    /// кареткой и выделением.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, ctx: Ctx, s: &mut Surface, inner: Rect, role: Role, focused: bool, ink: Color, dots: Color, mark: Color) {
        let face = ctx.face(role);
        let y = paint::baseline(ctx, role, inner);
        let line = u32::from(face.line);
        let (_, dot) = Self::slots(ctx, role, inner);
        for index in 0..4 {
            let slot = Self::slot(ctx, role, inner, index);
            let text = &self.cells[index];
            let width = face.width(text);
            let x = slot.x + (slot.w as i32 - width as i32) / 2;
            let selected = focused && !text.is_empty() && (self.all || (self.whole && index == self.cell));
            if selected {
                let pad = ctx.px(1) as i32;
                draw::blend_rect(s, Rect::new(x - pad, y, width + 2 * pad as u32, line), mark, 90);
            }
            paint::text(ctx, s, role, x, y, text, ink);
            if index < 3 {
                let dx = slot.right() + (dot as i32 - face.width(".") as i32) / 2;
                paint::text(ctx, s, role, dx, y, ".", dots);
            }
            if focused && index == self.cell && !self.all && !self.whole {
                let before = face.width(&text[..self.caret.min(text.len())]);
                let cx = if text.is_empty() { slot.x + slot.w as i32 / 2 } else { x + before as i32 };
                crate::caret::draw(s, Rect::new(cx, y, ctx.px(1).max(1) + ctx.px(1) / 2, line), mark);
            }
        }
    }
}

/// Группы цифр текста по порядку (не больше пяти).
fn groups(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            current.push(ch);
        } else if !current.is_empty() {
            out.push(core::mem::take(&mut current));
        }
        if out.len() >= 5 {
            return out;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Группа цифр — в ячейку: без лишних нулей впереди, не больше 255.
/// Второе — исходное число, если оно было больше 255.
fn clamp_group(group: &str) -> (String, Option<u32>) {
    let trimmed = group.trim_start_matches('0');
    if trimmed.len() > 3 {
        return (String::from("255"), Some(trimmed.parse().unwrap_or(u32::MAX)));
    }
    let value: u32 = trimmed.parse().unwrap_or(0);
    if value > 255 { (String::from("255"), Some(value)) } else { (format!("{value}"), None) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> IpField {
        let mut field = IpField::new();
        for ch in text.chars() {
            match ch {
                '0'..='9' => {
                    field.digit(ch as u8 - b'0');
                }
                _ => {
                    field.dot();
                }
            }
        }
        field
    }

    #[test]
    fn typing_with_dots() {
        assert_eq!(typed("10.0.2.15").text(), "10.0.2.15");
        assert_eq!(typed("10.0.2.15").value(), Some([10, 0, 2, 15]));
    }

    #[test]
    fn three_digits_advance_and_a_dot_after_is_habit() {
        assert_eq!(typed("255.255.255.0").text(), "255.255.255.0");
        assert_eq!(typed("2552552550").text(), "255.255.255.0");
        assert_eq!(typed("192168001001").value(), Some([192, 168, 1, 1]));
    }

    #[test]
    fn no_value_over_255() {
        let mut field = typed("583.123.743.875");
        assert!(field.take_warning().is_some());
        let value = field.value().expect("four cells");
        assert!(value.iter().all(|octet| u32::from(*octet) <= 255));
        assert_eq!(field.text(), "255.123.255.255");
        // Каждая цифра сверх 255 не попадает: «58» и дальше.
        let mut one = IpField::new();
        one.digit(5);
        one.digit(8);
        assert_eq!(one.cell_text(0), "58");
        one.digit(3);
        assert_eq!(one.cell_text(0), "255");
        assert_eq!(one.cell(), 1);
    }

    #[test]
    fn backspace_goes_back() {
        let mut field = typed("10.0.2.15");
        for _ in 0..3 {
            field.backspace();
        }
        assert_eq!(field.text(), "10.0..");
        assert_eq!(field.cell(), 2);
        field.backspace();
        assert_eq!(field.text(), "10...");
        field.backspace();
        field.backspace();
        field.backspace();
        assert!(field.is_empty());
        assert!(!field.backspace());
    }

    #[test]
    fn dot_in_an_empty_cell_stays() {
        let mut field = IpField::new();
        assert!(!field.dot());
        assert_eq!(field.cell(), 0);
    }

    #[test]
    fn paste_whole_address() {
        let mut field = IpField::new();
        assert!(field.paste("10.0.2.15/24"));
        assert_eq!(field.value(), Some([10, 0, 2, 15]));
        assert!(field.paste(" 583.1.2.3 "));
        assert_eq!(field.text(), "255.1.2.3");
        assert!(field.take_warning().is_some());
    }

    #[test]
    fn select_all_then_type() {
        let mut field = IpField::from_text("192.168.1.1");
        field.select_all();
        for ch in "10.0.2.2".chars() {
            if ch == '.' {
                field.dot();
            } else {
                field.digit(ch as u8 - b'0');
            }
        }
        assert_eq!(field.text(), "10.0.2.2");
    }

    #[test]
    fn window_keys() {
        let mut field = IpField::new();
        for ch in "10.0.2.15".chars() {
            field.key(ch as u32, 0, ch as u32);
        }
        assert_eq!(field.text(), "10.0.2.15");
        // Буква съедена, не напечатана.
        assert_eq!(field.key('x' as u32, 0, 'x' as u32), Some(false));
        assert_eq!(field.text(), "10.0.2.15");
        // Tab и Enter — программе.
        assert_eq!(field.key('\t' as u32, 0, 0), None);
        assert_eq!(field.key('\n' as u32, 0, 0), None);
    }

    #[test]
    fn leading_zeros_and_text() {
        assert_eq!(IpField::from_text("010.000.002.015").text(), "10.0.2.15");
        assert_eq!(IpField::from_text("").text(), "");
        assert_eq!(IpField::from_octets([10, 0, 2, 3]).text(), "10.0.2.3");
    }
}
