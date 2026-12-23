//! Экран блокировки и входа (фаза 72h-4, макет 20).
//!
//! Win+L закрывает стол: обои, крупные часы и дата, «Нажмите любую
//! клавишу». Клавиша или щелчок — карточка входа: буква имени в круге, имя,
//! поле пароля точками. Пароль сверяется с отпечатком из `/etc/passwd`
//! (`user::session::verify_password`); у учётной записи без пароля (живая
//! система) Enter просто открывает стол.
//!
//! При загрузке экран не показывается: сеанс входит сам, как и прежде.
//!
//! 29.11 (Роман): если у учётной записи задан ПИН-код (`user::signin`,
//! `/etc/pin`), карточка спрашивает ПИН; «Параметры входа» под полем дают
//! выбрать пароль. После пяти неверных попыток подряд вход задерживается
//! (30 с, дальше дольше), после неверного пароля видна подсказка. На этом же
//! месте живёт первая настройка (`ui::oobe`): пока она идёт, клавиши, щелчки
//! и рисование — её.
//!
//! Часы — начертанием `typeface::display`, растеризованным в размер часов
//! (24.11: увеличенный втрое заголовок выглядел размытым); буква имени в
//! круге — по-прежнему увеличенный заголовок.

use alloc::string::String;
use alloc::vec::Vec;

use mini_ui::glyphicon::{self, Icon};
use mini_ui::iconset::{self, Fi};
use mini_ui::paint::{self, Ctx};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Surface, draw, theme};

use crate::input::KeyCode;

/// Что на экране.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// Часы и подсказка.
    Clock,
    /// Карточка с полем пароля.
    Password,
}

/// Чем кончилось нажатие.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// Перерисовать.
    Redraw,
    /// Пароль верен — открыть стол.
    Unlock,
    /// Нажали «Выключение».
    Power,
    Nothing,
}

const WHITE: Color = Color::rgb(0xFF, 0xFF, 0xFF);
/// Во сколько раз часы крупнее заголовка.
const CLOCK_ZOOM: u32 = 3;

/// Чем входят.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    Pin,
    Password,
}

/// Куда можно нажать на карточке входа.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Spot {
    /// «Параметры входа».
    Options,
    /// Плитка «ПИН-код» среди параметров входа.
    Pin,
    /// Плитка «Пароль».
    Password,
    /// Другой пользователь (23.12) — номер в списке.
    User(usize),
}

pub struct Lock {
    pub phase: Phase,
    typed: String,
    wrong: bool,
    user: String,
    /// Часы, нарисованные в последний раз: сменились — перерисовать.
    pub shown_clock: String,
    power: Rect,
    method: Method,
    /// Раскрыты ли «Параметры входа».
    options: bool,
    spots: Vec<(Spot, Rect)>,
    /// Что сказать под полем (неверно, задержка).
    message: Option<String>,
    /// Показать подсказку к паролю.
    hint: bool,
    /// Первая настройка (29.11) на месте экрана блокировки.
    setup: Option<super::oobe::Oobe>,
    /// Секунды задержки, нарисованные в последний раз.
    shown_wait: Option<u64>,
    /// Места, уже напечатанные для стенда.
    logged: Vec<(Spot, Rect)>,
    /// Кто может войти: имя записи и как её показать (23.12). У замка одной
    /// записи — только она.
    users: Vec<(String, String)>,
    /// Кто выбран.
    who: usize,
    /// Пароль верен, стол готовится: ввода нет (`ui::logon`).
    busy: bool,
    /// Размытые обои под карточкой входа, пока она открыта.
    backdrop: Option<Surface>,
    /// Буква имени в круге: какая, размер, ширина, высота, покрытие.
    letter: Option<(String, u32, u32, u32, Vec<u8>)>,
}

impl Lock {
    /// Замок того, кто вошёл.
    #[must_use]
    pub fn new() -> Self {
        let me = crate::user::session::with_name(|name| String::from(name));
        let user = crate::user::signin::display_name();
        Self::for_users(alloc::vec![(me, user)], 0)
    }

    /// Замок со всеми пользователями машины; выбран тот, кто вошёл (или
    /// входил последним).
    #[must_use]
    pub fn choose() -> Self {
        let me = crate::user::session::with_name(|name| String::from(name));
        let users: Vec<(String, String)> =
            crate::user::accounts::list().into_iter().map(|entry| (entry.name.clone(), crate::user::signin::display_name_of(&entry.name))).collect();
        match users.iter().position(|(name, _)| *name == me) {
            Some(at) if users.len() > 1 => Self::for_users(users, at),
            _ => Self::new(),
        }
    }

    fn for_users(users: Vec<(String, String)>, who: usize) -> Self {
        let user = users[who].1.clone();
        let method = if crate::user::signin::has_pin_of(&users[who].0) { Method::Pin } else { Method::Password };
        Self {
            users,
            who,
            busy: false,
            letter: None,
            backdrop: None,
            phase: Phase::Clock,
            typed: String::new(),
            wrong: false,
            user,
            shown_clock: String::new(),
            power: Rect::EMPTY,
            method,
            options: false,
            spots: Vec::new(),
            message: None,
            hint: false,
            setup: None,
            shown_wait: None,
            logged: Vec::new(),
        }
    }

    /// Экран первой настройки (`ui::oobe`). `all` — с шагом региона.
    #[must_use]
    pub fn setup(all: bool, packages: bool) -> Self {
        let mut lock = Self::new();
        lock.setup = Some(super::oobe::Oobe::new(all, packages));
        lock
    }

    /// Имя выбранной записи (пусто — живая система).
    #[must_use]
    pub fn account(&self) -> String {
        self.users[self.who].0.clone()
    }

    /// Пароль верен, стол другого человека готовится.
    pub fn set_busy(&mut self) {
        self.busy = true;
        self.typed.clear();
        self.message = None;
        self.wrong = false;
    }

    fn has_pin(&self) -> bool {
        crate::user::signin::has_pin_of(&self.users[self.who].0)
    }

    /// Идёт ли первая настройка.
    #[must_use]
    pub fn in_setup(&self) -> bool {
        self.setup.is_some()
    }

    /// Нужна ли перерисовка раз в секунду (отсчёт задержки входа).
    #[must_use]
    pub fn ticking(&self) -> bool {
        let wait = crate::user::signin::attempt_allowed().err();
        self.setup.is_none() && self.phase == Phase::Password && wait != self.shown_wait
    }

    /// Нажатие клавиши: код и символ в текущей раскладке.
    pub fn key(&mut self, code: KeyCode, ch: Option<char>) -> Outcome {
        if let Some(setup) = self.setup.as_mut() {
            return match setup.key(code, ch) {
                super::oobe::Outcome::Redraw => Outcome::Redraw,
                super::oobe::Outcome::Finished => {
                    self.setup = None;
                    Outcome::Unlock
                }
                super::oobe::Outcome::Nothing => Outcome::Nothing,
            };
        }
        if self.busy {
            return Outcome::Nothing;
        }
        let (enter, backspace, escape) =
            (matches!(code, KeyCode::Enter | KeyCode::KeypadEnter), code == KeyCode::Backspace, code == KeyCode::Escape);
        if self.phase == Phase::Clock {
            self.open_card();
            return Outcome::Redraw;
        }
        if escape {
            if self.options {
                self.options = false;
                return Outcome::Redraw;
            }
            self.typed.clear();
            self.wrong = false;
            self.message = None;
            self.phase = Phase::Clock;
            return Outcome::Redraw;
        }
        if enter {
            return self.submit();
        }
        if backspace {
            self.typed.pop();
            return Outcome::Redraw;
        }
        let accepted = match self.method {
            // ПИН — цифры при любой раскладке.
            Method::Pin => ch.filter(char::is_ascii_digit).or_else(|| crate::input::keymap::latin(code).filter(char::is_ascii_digit)),
            Method::Password => ch.filter(|ch| !ch.is_control()),
        };
        let limit = if self.method == Method::Pin { crate::user::signin::PIN_MAX } else { 32 };
        match accepted {
            Some(ch) if self.typed.chars().count() < limit => {
                self.typed.push(ch);
                self.wrong = false;
                Outcome::Redraw
            }
            _ => Outcome::Nothing,
        }
    }

    /// Карточка входа: ПИН, если он задан.
    fn open_card(&mut self) {
        self.phase = Phase::Password;
        self.method = if self.has_pin() { Method::Pin } else { Method::Password };
        self.options = false;
        crate::kprintln!("  lock        : sign-in by {}", if self.method == Method::Pin { "PIN" } else { "password" });
    }

    /// Enter: проверить набранное.
    fn submit(&mut self) -> Outcome {
        use crate::user::signin;
        if let Err(seconds) = signin::attempt_allowed() {
            crate::kprintln!("  lock        : sign-in refused, wait {seconds} s");
            self.typed.clear();
            self.message = Some(alloc::format!("Слишком много неверных попыток. Повторите через {seconds} с."));
            return Outcome::Redraw;
        }
        let verdict = match self.method {
            Method::Pin => match signin::verify_pin_of(&self.users[self.who].0, &self.typed) {
                Some(ok) => Some(ok),
                // ПИН удалили, пока экран был закрыт: вход паролем.
                None => {
                    self.method = Method::Password;
                    self.typed.clear();
                    self.message = Some(String::from("ПИН-код не задан — войдите паролем."));
                    return Outcome::Redraw;
                }
            },
            Method::Password => crate::user::session::verify_password_of(&self.users[self.who].0, &self.typed),
        };
        self.typed.clear();
        match verdict {
            None | Some(true) => {
                signin::record_success();
                crate::kprintln!("  lock        : signed in by {}", if self.method == Method::Pin { "PIN" } else { "password" });
                Outcome::Unlock
            }
            Some(false) => {
                self.wrong = true;
                let what = if self.method == Method::Pin { "PIN" } else { "password" };
                crate::kprintln!("  lock        : wrong {what} (attempt {})", signin::failures() + 1);
                self.message = Some(match signin::record_failure() {
                    Some(seconds) => alloc::format!("Слишком много неверных попыток. Повторите через {seconds} с."),
                    None if self.method == Method::Pin => String::from("Неверный ПИН-код. Попробуйте ещё раз."),
                    None => String::from("Неверный пароль. Попробуйте ещё раз."),
                });
                self.hint = self.method == Method::Password;
                Outcome::Redraw
            }
        }
    }

    /// Щелчок.
    pub fn click(&mut self, x: i32, y: i32) -> Outcome {
        if let Some(setup) = self.setup.as_mut() {
            return match setup.click(x, y) {
                super::oobe::Outcome::Redraw => Outcome::Redraw,
                super::oobe::Outcome::Finished => {
                    self.setup = None;
                    Outcome::Unlock
                }
                super::oobe::Outcome::Nothing => Outcome::Nothing,
            };
        }
        if self.busy {
            return Outcome::Nothing;
        }
        if self.power.contains(x, y) {
            return Outcome::Power;
        }
        if self.phase == Phase::Clock {
            // Учётная запись без пароля (живая система, телефон): касание
            // открывает стол сразу — карточке с полем ждать нечего, а набрать
            // Enter на телефоне с экрана блокировки нечем (03.11).
            let me = &self.users[self.who].0;
            if self.users.len() == 1 && crate::user::session::verify_password_of(me, "").is_none() && !self.has_pin() {
                return Outcome::Unlock;
            }
            self.open_card();
            return Outcome::Redraw;
        }
        let Some((spot, _)) = self.spots.iter().find(|(_, rect)| rect.contains(x, y)).copied() else {
            return Outcome::Nothing;
        };
        match spot {
            Spot::Options => self.options = !self.options,
            Spot::User(index) => {
                if index != self.who {
                    self.who = index;
                    self.user = self.users[index].1.clone();
                    self.typed.clear();
                    self.wrong = false;
                    self.hint = false;
                    self.message = None;
                    crate::kprintln!("  lock        : user '{}' chosen", self.users[index].0);
                    self.open_card();
                }
            }
            Spot::Pin | Spot::Password => {
                let method = if spot == Spot::Pin { Method::Pin } else { Method::Password };
                if method != self.method {
                    self.method = method;
                    self.typed.clear();
                    self.wrong = false;
                    self.message = None;
                    crate::kprintln!("  lock        : sign-in by {}", if method == Method::Pin { "PIN" } else { "password" });
                }
                self.options = false;
            }
        }
        Outcome::Redraw
    }

    /// Нарисовать экран поверх уже нарисованных обоев в `s` (весь экран).
    pub fn draw(&mut self, s: &mut Surface, scale: mini_ui::Scale) {
        if let Some(setup) = self.setup.as_mut() {
            setup.draw(s, scale);
            return;
        }
        let ctx = Ctx::scaled(scale);
        let px = |value: u32| value * scale;
        let screen = s.bounds();
        // Обои притушены, как у Windows; под карточкой входа ещё и размыты
        // (23.12: имя и поле пароля лежали прямо на рисунке и читались плохо).
        if self.phase == Phase::Password {
            match &self.backdrop {
                Some(ready) if ready.width() == screen.w && ready.height() == screen.h => s.blit_from(ready, (0, 0), screen),
                _ => {
                    super::compositor::blur_whole(s);
                    draw::blend_rect(s, screen, Color::rgb(0x04, 0x08, 0x14), 150);
                    // Готовая подложка: карточка рисуется на каждую букву
                    // пароля. Нет памяти — размывается каждый раз.
                    self.backdrop = Surface::new(screen.w, screen.h, Color::rgb(0, 0, 0)).map(|mut ready| {
                        ready.blit_from(s, (0, 0), screen);
                        ready
                    });
                }
            }
        } else {
            self.backdrop = None;
            draw::blend_rect(s, screen, Color::rgb(0x04, 0x08, 0x14), 110);
        }
        let clock = crate::time::clock_text().unwrap_or_default();
        self.shown_clock.clone_from(&clock);
        let date = crate::time::now_local().map(|now| {
            const MONTHS: [&str; 12] = [
                "января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря",
            ];
            const DAYS: [&str; 7] = ["понедельник", "вторник", "среда", "четверг", "пятница", "суббота", "воскресенье"];
            let days = calendar::days_from_civil(i64::from(now.year), now.month, now.day);
            alloc::format!("{}, {} {}", DAYS[(days + 3).rem_euclid(7) as usize], now.day, MONTHS[usize::from(now.month.max(1) - 1) % 12])
        });
        self.spots.clear();

        match self.phase {
            Phase::Clock => {
                let x = px(88) as i32;
                let y = screen.h as i32 / 6;
                // Crisp (24.11, Roman: "pixelated, upscaled"): a face
                // rasterized at the clock's own size, not a zoomed heading.
                let face = clock_face(ctx, screen.h);
                mini_ui::typeface::draw(s, face, x, y, &clock, WHITE, 255);
                let line = i32::from(face.line);
                if let Some(date) = &date {
                    paint::text(ctx, s, Role::Heading, x + px(4) as i32, y + line, date, Color::rgb(0xD6, 0xDE, 0xEC));
                }
                let hint = Rect::new(0, screen.bottom() - px(64) as i32, screen.w, px(24));
                paint::text_centered(ctx, s, Role::Body, hint, "Нажмите любую клавишу", Color::rgb(0xC8, 0xD0, 0xDE));
            }
            Phase::Password => {
                self.card(ctx, s, screen, scale);
                self.people(ctx, s, screen, scale);
                self.log_spots();
            }
        }

        // Кнопка выключения справа внизу, как в макете.
        let side = px(44);
        self.power = Rect::new(screen.right() - px(24) as i32 - side as i32, screen.bottom() - px(24) as i32 - side as i32, side, side);
        draw::rounded(s, self.power, px(theme::R_ROW), Color::rgb(0x30, 0x3A, 0x55), 200);
        let glyph = px(18);
        glyphicon::draw(s, Icon::Power, self.power.x + (side as i32 - glyph as i32) / 2, self.power.y + (side as i32 - glyph as i32) / 2, glyph, WHITE, 255);
    }

    /// Карточка входа: буква имени, имя, поле ПИН-кода или пароля, под ним —
    /// сообщение, подсказка и «Параметры входа».
    fn card(&mut self, ctx: Ctx, s: &mut Surface, screen: Rect, scale: mini_ui::Scale) {
        use crate::user::signin;
        let p = ctx.palette;
        let px = |value: u32| value * scale;
        let soft = Color::rgb(0xC8, 0xD0, 0xDE);
        let cx = screen.w as i32 / 2;
        let top = screen.h as i32 / 2 - px(150) as i32;
        let avatar = Rect::new(cx - px(48) as i32, top, px(96), px(96));
        draw::rounded(s, avatar, px(48), p.acc, 255);
        let initial: String = self.user.chars().next().map(|ch| ch.to_uppercase().collect()).unwrap_or_default();
        self.big_letter(ctx, s, avatar, &initial, scale);
        let name = Rect::new(0, avatar.bottom() + px(16) as i32, screen.w, px(32));
        paint::text_centered(ctx, s, Role::Heading, name, &self.user, WHITE);
        if self.busy {
            let line = Rect::new(0, name.bottom() + px(20) as i32, screen.w, px(24));
            paint::text_centered(ctx, s, Role::Body, line, "Добро пожаловать", soft);
            return;
        }
        let field = Rect::new(cx - px(150) as i32, name.bottom() + px(20) as i32, px(300), px(40));
        draw::rounded(s, field, px(theme::R_ROW), Color::rgb(0x11, 0x15, 0x1D), 230);
        draw::rounded_stroke(s, field, px(theme::R_ROW), if self.wrong { p.bad } else { p.acc }, 255);
        // Пароль — точками (кружками: знака «•» в шрифте нет).
        let fctx = ctx.on(Color::rgb(0x11, 0x15, 0x1D));
        let pin = self.method == Method::Pin;
        if self.typed.is_empty() {
            let placeholder = if pin { "ПИН-код" } else { "Пароль" };
            let tx = field.x + px(14) as i32;
            paint::text_clipped(fctx, s, Role::Body, tx + px(4) as i32, paint::baseline(fctx, Role::Body, field), field.w - px(32), placeholder, p.ink4);
            mini_ui::caret::draw(s, Rect::new(tx, field.y + px(10) as i32, px(1).max(2), field.h - px(20)), WHITE);
        } else {
            let count = self.typed.chars().count().min(24) as i32;
            let step = if pin { px(18) as i32 } else { px(12) as i32 };
            let start = if pin { cx - (count - 1) * step / 2 } else { field.x + px(20) as i32 };
            for index in 0..count {
                draw::circle(s, start + index * step, field.y + field.h as i32 / 2, px(if pin { 4 } else { 3 }), WHITE, 255);
            }
            let after = start + (count - 1) * step + px(if pin { 10 } else { 7 }) as i32;
            mini_ui::caret::draw(s, Rect::new(after, field.y + px(10) as i32, px(1).max(2), field.h - px(20)), WHITE);
        }
        let wait = signin::attempt_allowed().err();
        self.shown_wait = wait;
        let mut y = field.bottom() + px(12) as i32;
        let note = Rect::new(0, y, screen.w, px(20));
        let (text, color) = match (wait, &self.message) {
            (Some(seconds), _) => (alloc::format!("Слишком много неверных попыток. Повторите через {seconds} с."), p.bad_ink),
            (None, Some(message)) if self.wrong => (message.clone(), p.bad_ink),
            (None, Some(message)) => (message.clone(), soft),
            (None, None) if pin => (String::from("Введите ПИН-код и нажмите Enter    Esc — назад"), soft),
            (None, None) => (String::from("Enter — войти    Esc — назад"), soft),
        };
        paint::text_centered(ctx, s, Role::Caption, note, &text, color);
        y = note.bottom() + px(6) as i32;
        // 23.12: сеанс у стола один — вход другого человека закрывает его.
        let other = super::logon::session_open().filter(|name| *name != self.users[self.who].0);
        if let Some(name) = other {
            let line = Rect::new(0, y, screen.w, px(20));
            paint::text_centered(ctx, s, Role::Caption, line, &alloc::format!("Программы пользователя {name} будут закрыты"), soft);
            y = line.bottom() + px(6) as i32;
        }
        let hint = signin::password_hint_of(&self.users[self.who].0);
        if self.hint && !pin && !hint.is_empty() {
            let line = Rect::new(0, y, screen.w, px(20));
            paint::text_centered(ctx, s, Role::Caption, line, &alloc::format!("Подсказка: {hint}"), soft);
            y = line.bottom() + px(6) as i32;
        }
        // «Параметры входа» — только когда есть из чего выбирать.
        if self.has_pin() {
            let label = "Параметры входа";
            let lw = ctx.face(Role::Body).width(label) + px(16);
            let link = Rect::new(cx - lw as i32 / 2, y + px(6) as i32, lw, px(28));
            paint::text_centered(ctx, s, Role::Body, link, label, WHITE);
            draw::hline(s, link.x + px(8) as i32, link.bottom() - px(4) as i32, lw - px(16), Color::rgb(0x9C, 0xA8, 0xBE), 255);
            self.spots.push((Spot::Options, link));
            if self.options {
                let side = px(48);
                let gap = px(16);
                let row_y = link.bottom() + px(10) as i32;
                for (index, (spot, icon, chosen)) in [(Spot::Pin, Fi::Keyboard, pin), (Spot::Password, Fi::Lock, !pin)].into_iter().enumerate() {
                    let x = cx - side as i32 - gap as i32 / 2 + index as i32 * (side + gap) as i32;
                    let tile = Rect::new(x, row_y, side, side);
                    draw::rounded(s, tile, px(8), Color::rgb(0x30, 0x3A, 0x55), if chosen { 255 } else { 190 });
                    if chosen {
                        draw::rounded_stroke(s, tile, px(8), p.acc, 255);
                    }
                    let g = px(22);
                    iconset::draw(s, icon, tile.x + (side - g) as i32 / 2, tile.y + (side - g) as i32 / 2, g, WHITE, 255);
                    self.spots.push((spot, tile));
                }
                let caption = Rect::new(0, row_y + side as i32 + px(6) as i32, screen.w, px(20));
                paint::text_centered(ctx, s, Role::Caption, caption, if pin { "Вход по ПИН-коду" } else { "Вход по паролю" }, soft);
            }
        }
    }

    /// Буква имени: Inter сразу нужного размера, растеризуется один раз
    /// (прежде — увеличенный втрое заголовок, с зубцами).
    fn big_letter(&mut self, ctx: Ctx, s: &mut Surface, area: Rect, text: &str, scale: mini_ui::Scale) {
        let size = area.h / 2;
        if !self.letter.as_ref().is_some_and(|(shown, at, ..)| shown == text && *at == size) {
            self.letter = super::saver::lettering(text, size).map(|(w, h, alpha)| (String::from(text), size, w, h, alpha));
        }
        let Some((_, _, w, h, alpha)) = &self.letter else {
            big_text_centered(ctx, s, area, text, scale);
            return;
        };
        let (x, y) = (area.x + (area.w as i32 - *w as i32) / 2, area.y + (area.h as i32 - *h as i32) / 2);
        for row in 0..*h {
            for column in 0..*w {
                let cover = alpha[(row * w + column) as usize];
                if cover > 0 {
                    draw::blend_pixel(s, x + column as i32, y + row as i32, WHITE, cover);
                }
            }
        }
    }

    /// Пользователи машины слева внизу, как в Windows 11 (23.12): щелчок —
    /// карточка этого человека.
    fn people(&mut self, ctx: Ctx, s: &mut Surface, screen: Rect, scale: mini_ui::Scale) {
        if self.users.len() < 2 || self.busy {
            return;
        }
        let p = ctx.palette;
        let px = |value: u32| value * scale;
        let row_h = px(48);
        let step = row_h + px(4);
        let room = (screen.h / 2 / step).max(1) as usize;
        let shown = self.users.len().min(room);
        let mut y = screen.bottom() - px(24) as i32 - (step * shown as u32) as i32;
        for index in 0..shown {
            let row = Rect::new(px(24) as i32, y, px(260), row_h);
            y += step as i32;
            let chosen = index == self.who;
            if chosen {
                draw::rounded(s, row, px(theme::R_ROW), Color::rgb(0x30, 0x3A, 0x55), 210);
            }
            let side = px(32);
            let avatar = Rect::new(row.x + px(8) as i32, row.y + (row_h - side) as i32 / 2, side, side);
            draw::rounded(s, avatar, side / 2, p.acc, 255);
            let initial: String = self.users[index].1.chars().next().map(|ch| ch.to_uppercase().collect()).unwrap_or_default();
            paint::text_centered(ctx.on(p.acc), s, Role::Title, avatar, &initial, WHITE);
            let text_x = avatar.right() + px(12) as i32;
            let on = ctx.on(Color::rgb(0x30, 0x3A, 0x55));
            paint::text_clipped(on, s, Role::Body, text_x, paint::baseline(on, Role::Body, row), (row.right() - text_x) as u32, &self.users[index].1, WHITE);
            self.spots.push((Spot::User(index), row));
        }
    }

    /// Места для стенда — в журнал, когда они сменились.
    fn log_spots(&mut self) {
        if self.spots == self.logged {
            return;
        }
        self.logged.clone_from(&self.spots);
        for (spot, rect) in &self.spots {
            let name = match spot {
                Spot::Options => "options",
                Spot::Pin => "pin",
                Spot::Password => "password",
                Spot::User(index) => self.users[*index].0.as_str(),
            };
            crate::kprintln!("  lock        : lock spot {name} at {},{} {}x{}", rect.x, rect.y, rect.w, rect.h);
        }
    }
}

impl Default for Lock {
    fn default() -> Self {
        Self::new()
    }
}

/// Face of the lock-screen clock: as tall as [`CLOCK_ZOOM`] headings of this
/// scale and at least a tenth of the screen (Windows-sized on 2560x1440 at
/// 100 %), rasterized at that size (`typeface::display`).
fn clock_face(ctx: Ctx, screen_h: u32) -> &'static mini_ui::typeface::Face {
    let line = (u32::from(ctx.face(Role::Heading).line) * CLOCK_ZOOM).max(screen_h / 10);
    mini_ui::typeface::display_face(line)
}

/// Текст заголовком, увеличенный в [`CLOCK_ZOOM`] раз со сглаживанием:
/// рисуется белым по чёрному в маску, яркость маски — прозрачность. Only
/// the avatar initial now (any letter; the display faces have digits only).
fn big_text(ctx: Ctx, s: &mut Surface, x: i32, y: i32, text: &str, scale: mini_ui::Scale) {
    let face = ctx.face(Role::Heading);
    let (w, h) = (face.width(text).max(1) + 2, u32::from(face.line).max(1));
    let Some(mut mask) = Surface::new(w, h, Color::rgb(0, 0, 0)) else {
        return;
    };
    paint::text(ctx.on(Color::rgb(0, 0, 0)), &mut mask, Role::Heading, 1, 0, text, WHITE);
    let alpha: Vec<u8> = (0..h).flat_map(|row| mask.row(row).iter().map(|pixel| Color::from_pixel(*pixel).g).collect::<Vec<_>>()).collect();
    let _ = scale;
    let zoom = CLOCK_ZOOM;
    let at = |cx: u32, cy: u32| -> u32 { u32::from(alpha[(cy.min(h - 1) * w + cx.min(w - 1)) as usize]) };
    for ty in 0..h * zoom {
        for tx in 0..w * zoom {
            // Билинейно в неподвижной точке 8.8.
            let fx = (tx * 256 + 128) / zoom;
            let fy = (ty * 256 + 128) / zoom;
            let (x0, y0) = (fx.saturating_sub(128) / 256, fy.saturating_sub(128) / 256);
            let (wx, wy) = (fx.saturating_sub(128) % 256, fy.saturating_sub(128) % 256);
            let top = at(x0, y0) * (256 - wx) + at(x0 + 1, y0) * wx;
            let bottom = at(x0, y0 + 1) * (256 - wx) + at(x0 + 1, y0 + 1) * wx;
            let a = ((top * (256 - wy) + bottom * wy) >> 16) as u8;
            if a > 0 {
                draw::blend_pixel(s, x + tx as i32, y + ty as i32, WHITE, a);
            }
        }
    }
}

/// То же по центру прямоугольника.
fn big_text_centered(ctx: Ctx, s: &mut Surface, area: Rect, text: &str, scale: mini_ui::Scale) {
    let face = ctx.face(Role::Heading);
    let (w, h) = (face.width(text) * CLOCK_ZOOM, u32::from(face.line) * CLOCK_ZOOM);
    big_text(ctx, s, area.x + (area.w as i32 - w as i32) / 2, area.y + (area.h as i32 - h as i32) / 2, text, scale);
}
