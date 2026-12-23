//! Первая настройка после установки (29.11, Роман: «как OOBE Windows 11»).
//!
//! До неё «начальное окно настроек» было только у установщика (UEFI-экраны
//! язык → учётная запись → раскладка → часовой пояс, `crates/installer`);
//! внутри системы первого запуска не было. Теперь при первой загрузке
//! установленной системы (есть `/etc/passwd`, нет `/etc/oobe.cfg` с
//! `done=1`) стол закрыт этим экраном — он живёт на месте экрана блокировки
//! (`ui::lock`), поэтому всё прочее (клавиши, щелчки, перерисовка) идёт тем
//! же путём.
//!
//! Шаги: регион и раскладка (только если установщик их не передал), имя
//! компьютера, учётная запись (имя и полное имя), пароль (с повтором и
//! подсказкой), ПИН-код (можно пропустить), конфиденциальность
//! (диагностические данные — да/нет), «Всё готово». Применяется всё разом
//! при переходе к «Всё готово» (`user::signin`), итог виден на нём же.
//!
//! Вид — как у Windows 11: обои, крупная карточка по центру; слева картинка
//! шага, крупный заголовок и пояснение, справа поля; внизу «Назад» и
//! «Далее», над карточкой — индикатор шагов.
//!
//! Стенд (`xtask`, сценарий `oobe`) целится по строкам `oobe spot <имя> at
//! X,Y WxH`: они печатаются при каждом показе шага.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use mini_ui::iconset::{self, Fi};
use mini_ui::paint::{self, Ctx, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Scale, Surface, draw};

use crate::input::KeyCode;
use crate::input::keymap::{self, Layout};
use crate::kprintln;
use crate::user::signin;

/// Шаг первой настройки.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Region,
    Computer,
    Account,
    Password,
    Pin,
    Privacy,
    Done,
}

impl Step {
    const fn tag(self) -> &'static str {
        match self {
            Step::Region => "region",
            Step::Computer => "computer",
            Step::Account => "account",
            Step::Password => "password",
            Step::Pin => "pin",
            Step::Privacy => "privacy",
            Step::Done => "done",
        }
    }

    /// Подпись в индикаторе шагов.
    const fn short(self) -> &'static str {
        match self {
            Step::Region => "Регион",
            Step::Computer => "Компьютер",
            Step::Account => "Учётная запись",
            Step::Password => "Пароль",
            Step::Pin => "ПИН-код",
            Step::Privacy => "Конфиденциальность",
            Step::Done => "Готово",
        }
    }

    const fn icon(self) -> Fi {
        match self {
            Step::Region => Fi::Globe,
            Step::Computer => Fi::Laptop,
            Step::Account => Fi::User,
            Step::Password => Fi::Lock,
            Step::Pin => Fi::Keyboard,
            Step::Privacy => Fi::ShieldCheck,
            Step::Done => Fi::Check,
        }
    }
}

/// Поле ввода.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    Host,
    User,
    Full,
    Password,
    Repeat,
    Hint,
    Pin,
    PinRepeat,
}

impl Field {
    const fn secret(self) -> bool {
        matches!(self, Field::Password | Field::Repeat | Field::Pin | Field::PinRepeat)
    }

    const fn limit(self) -> usize {
        match self {
            Field::Host => signin::HOST_MAX,
            Field::User => signin::USER_MAX,
            Field::Pin | Field::PinRepeat => signin::PIN_MAX,
            Field::Password | Field::Repeat => signin::PASSWORD_MAX,
            Field::Full | Field::Hint => 48,
        }
    }

    const fn tag(self) -> &'static str {
        match self {
            Field::Host => "host",
            Field::User => "user",
            Field::Full => "fullname",
            Field::Password => "password",
            Field::Repeat => "repeat",
            Field::Hint => "hint",
            Field::Pin => "pin",
            Field::PinRepeat => "pin-repeat",
        }
    }
}

/// Куда можно нажать.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Spot {
    Next,
    Back,
    Skip,
    Field(Field),
    Zone(i32),
    Keys(Layout),
    Diagnostics(bool),
}

impl Spot {
    fn name(self) -> String {
        match self {
            Spot::Next => String::from("next"),
            Spot::Back => String::from("back"),
            Spot::Skip => String::from("skip"),
            Spot::Field(field) => String::from(field.tag()),
            Spot::Zone(minutes) => format!("zone{minutes}"),
            Spot::Keys(layout) => format!("keys-{}", layout.tag()),
            Spot::Diagnostics(on) => String::from(if on { "diag-on" } else { "diag-off" }),
        }
    }
}

/// Чем кончилось нажатие.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Redraw,
    /// «Начать» на последнем шаге: открыть стол.
    Finished,
    Nothing,
}

pub struct Oobe {
    steps: Vec<Step>,
    at: usize,
    zone: i32,
    layout: Layout,
    host: String,
    user: String,
    full: String,
    password: String,
    repeat: String,
    hint: String,
    pin: String,
    pin_repeat: String,
    pin_skipped: bool,
    diagnostics: Option<bool>,
    /// Поле с кареткой.
    focus: Option<Field>,
    error: Option<String>,
    /// Итог применения: удача и строка.
    results: Vec<(bool, String)>,
    had_password: bool,
    spots: Vec<(Spot, Rect)>,
    /// Шаг, места которого уже напечатаны.
    logged: Option<usize>,
    /// После «Начать» поставить программы из `packages=` (30.11).
    packages: bool,
    /// Учётной записи ещё нет: эта настройка её создаёт и в конце
    /// перезагружает машину (службы читают `/etc/passwd` при запуске).
    creates: bool,
}

/// Нужна ли первая настройка на этой загрузке. Стенд (`\FREEOS\CONSOLE`,
/// окно оболочки на загрузке) её не получает сам: его сценарии ждут стол;
/// сценарий `oobe` открывает её командой `ui oobe`.
#[must_use]
pub fn wanted(boot_flags: u64) -> bool {
    if mini_ui::theme::is_mobile() || !signin::oobe_pending() {
        return false;
    }
    if boot_flags & boot_info::BOOT_CONSOLE != 0 {
        kprintln!("  oobe        : first-run setup pending, not shown on a console boot (`ui oobe` opens it)");
        return false;
    }
    true
}

impl Oobe {
    /// `all` — показать и шаг региона, даже если установщик его передал;
    /// `packages` — после «Начать» поставить выбранные в установщике программы.
    #[must_use]
    pub fn new(all: bool, packages: bool) -> Self {
        let account = signin::account();
        let mut steps = Vec::new();
        if all || !signin::installer_set_region() {
            steps.push(Step::Region);
        }
        steps.extend([Step::Computer, Step::Account, Step::Password, Step::Pin, Step::Privacy, Step::Done]);
        let host = signin::hostname();
        // No account yet: the installer does not ask for one (06.12), this
        // setup creates it - and restarts the machine at the end.
        let creates = signin::account_needed();
        let oobe = Self {
            steps,
            at: 0,
            zone: crate::time::offset_minutes(),
            layout: keymap::layout(),
            // Like Windows: DESKTOP-XXXXXXX (7 random upper-case letters or
            // digits, 15 characters - the NetBIOS limit), unless a name was
            // already chosen.
            host: if host == "fossai" { signin::generated_hostname() } else { host },
            user: account.as_ref().map(|account| account.name.clone()).unwrap_or_default(),
            full: signin::full_name(),
            password: String::new(),
            repeat: String::new(),
            hint: signin::password_hint(),
            pin: String::new(),
            pin_repeat: String::new(),
            pin_skipped: false,
            diagnostics: signin::diagnostics(),
            focus: None,
            error: None,
            results: Vec::new(),
            had_password: account.is_some_and(|account| account.has_password),
            spots: Vec::new(),
            logged: None,
            packages,
            creates,
        };
        let names: Vec<&str> = oobe.steps.iter().map(|step| step.tag()).collect();
        kprintln!("  oobe        : first-run setup, steps {}", names.join(" "));
        kprintln!("  oobe        : default computer name {}", oobe.host);
        let mut oobe = oobe;
        oobe.enter();
        oobe
    }

    fn step(&self) -> Step {
        self.steps[self.at]
    }

    /// Поля шага по порядку.
    fn fields(&self) -> &'static [Field] {
        match self.step() {
            Step::Computer => &[Field::Host],
            Step::Account => &[Field::User, Field::Full],
            Step::Password => &[Field::Password, Field::Repeat, Field::Hint],
            Step::Pin => &[Field::Pin, Field::PinRepeat],
            _ => &[],
        }
    }

    fn text(&self, field: Field) -> &str {
        match field {
            Field::Host => &self.host,
            Field::User => &self.user,
            Field::Full => &self.full,
            Field::Password => &self.password,
            Field::Repeat => &self.repeat,
            Field::Hint => &self.hint,
            Field::Pin => &self.pin,
            Field::PinRepeat => &self.pin_repeat,
        }
    }

    fn text_mut(&mut self, field: Field) -> &mut String {
        match field {
            Field::Host => &mut self.host,
            Field::User => &mut self.user,
            Field::Full => &mut self.full,
            Field::Password => &mut self.password,
            Field::Repeat => &mut self.repeat,
            Field::Hint => &mut self.hint,
            Field::Pin => &mut self.pin,
            Field::PinRepeat => &mut self.pin_repeat,
        }
    }

    /// Вошли на шаг: каретка в первое поле.
    fn enter(&mut self) {
        self.focus = self.fields().first().copied();
        self.error = None;
        kprintln!("  oobe        : step {} of {}: {}", self.at + 1, self.steps.len(), self.step().tag());
    }

    /// Клавиша. `ch` — символ в текущей раскладке.
    pub fn key(&mut self, code: KeyCode, ch: Option<char>) -> Outcome {
        match code {
            KeyCode::Enter | KeyCode::KeypadEnter => return self.next(),
            KeyCode::Escape => return self.back(),
            KeyCode::Tab | KeyCode::Down if !self.fields().is_empty() => {
                let fields = self.fields();
                let index = self.focus.and_then(|focus| fields.iter().position(|field| *field == focus)).map_or(0, |i| (i + 1) % fields.len());
                self.focus = Some(fields[index]);
                return Outcome::Redraw;
            }
            KeyCode::Up if !self.fields().is_empty() => {
                let fields = self.fields();
                let index = self.focus.and_then(|focus| fields.iter().position(|field| *field == focus)).map_or(0, |i| (i + fields.len() - 1) % fields.len());
                self.focus = Some(fields[index]);
                return Outcome::Redraw;
            }
            _ => {}
        }
        match self.step() {
            Step::Region => {
                let zones = crate::time::TIMEZONES;
                let index = zones.iter().position(|zone| *zone == self.zone).unwrap_or(0);
                match code {
                    KeyCode::Left => self.zone = zones[index.saturating_sub(1)],
                    KeyCode::Right => self.zone = zones[(index + 1).min(zones.len() - 1)],
                    KeyCode::Up | KeyCode::Down | KeyCode::Tab => self.layout = self.layout.other(),
                    _ => return Outcome::Nothing,
                }
                return Outcome::Redraw;
            }
            Step::Privacy => {
                match code {
                    KeyCode::Up | KeyCode::Left => self.diagnostics = Some(true),
                    KeyCode::Down | KeyCode::Right | KeyCode::Tab => self.diagnostics = Some(false),
                    _ => return Outcome::Nothing,
                }
                self.error = None;
                return Outcome::Redraw;
            }
            _ => {}
        }
        let Some(field) = self.focus else { return Outcome::Nothing };
        if code == KeyCode::Backspace {
            self.text_mut(field).pop();
            self.error = None;
            return Outcome::Redraw;
        }
        // Имена — латиницей при любой раскладке: клавиша, а не символ.
        let typed = match field {
            Field::User => keymap::latin(code).map(|ch| ch.to_ascii_lowercase()).filter(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '-' || *ch == '_'),
            Field::Host => {
                let shifted = ch.is_some_and(|ch| ch.is_ascii_uppercase() || (ch.is_alphabetic() && ch.is_uppercase()));
                keymap::latin(code).filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-').map(|ch| if shifted { ch.to_ascii_uppercase() } else { ch })
            }
            Field::Pin | Field::PinRepeat => ch.filter(char::is_ascii_digit).or_else(|| digit(code)),
            Field::Password | Field::Repeat => ch.filter(|ch| !ch.is_control()),
            Field::Full | Field::Hint => ch.filter(|ch| !ch.is_control()),
        };
        let Some(typed) = typed else { return Outcome::Nothing };
        let limit = field.limit();
        let text = self.text_mut(field);
        if text.chars().count() >= limit {
            return Outcome::Nothing;
        }
        text.push(typed);
        self.error = None;
        Outcome::Redraw
    }

    /// Щелчок (координаты экрана блокировки).
    pub fn click(&mut self, x: i32, y: i32) -> Outcome {
        let Some((spot, _)) = self.spots.iter().find(|(_, rect)| rect.contains(x, y)).copied() else {
            return Outcome::Nothing;
        };
        match spot {
            Spot::Next => self.next(),
            Spot::Back => self.back(),
            Spot::Skip => {
                self.pin.clear();
                self.pin_repeat.clear();
                self.pin_skipped = true;
                kprintln!("  oobe        : PIN skipped");
                self.forward()
            }
            Spot::Field(field) => {
                self.focus = Some(field);
                Outcome::Redraw
            }
            Spot::Zone(minutes) => {
                self.zone = minutes;
                Outcome::Redraw
            }
            Spot::Keys(layout) => {
                self.layout = layout;
                Outcome::Redraw
            }
            Spot::Diagnostics(on) => {
                self.diagnostics = Some(on);
                self.error = None;
                kprintln!("  oobe        : diagnostics {}", if on { "on" } else { "off" });
                Outcome::Redraw
            }
        }
    }

    fn back(&mut self) -> Outcome {
        if self.at == 0 || self.step() == Step::Done {
            return Outcome::Nothing;
        }
        self.at -= 1;
        self.enter();
        Outcome::Redraw
    }

    fn forward(&mut self) -> Outcome {
        if self.at + 1 < self.steps.len() {
            self.at += 1;
            if self.step() == Step::Done {
                self.apply();
            }
            self.enter();
        }
        Outcome::Redraw
    }

    /// «Далее»: проверить шаг и перейти.
    fn next(&mut self) -> Outcome {
        if let Err(why) = self.check() {
            kprintln!("  oobe        : step {} refused: {why}", self.step().tag());
            self.error = Some(why);
            return Outcome::Redraw;
        }
        if self.step() == Step::Done {
            kprintln!("  oobe        : finished, desktop opens");
            if self.creates {
                // The account is new: services read /etc/passwd when they
                // start and the session runs as root until then. The
                // programs of the installer are started by the next boot
                // (`resume_packages`).
                kprintln!("  oobe        : restarting to start the session of '{}'", self.user);
                crate::power::request(true, crate::power::Source::Desktop);
                return Outcome::Finished;
            }
            if self.packages {
                if let Err(err) = start_packages() {
                    kprintln!("  oobe        : packages not started: {err}");
                }
                // 21.12: the network components chosen in the installer
                // download meanwhile (installed after `firstpkgs`).
                if let Err(err) = super::netcomp::start("first-run setup done") {
                    kprintln!("  oobe        : network components not started: {err}");
                }
            }
            return Outcome::Finished;
        }
        if self.step() == Step::Pin {
            self.pin_skipped = self.pin.is_empty();
        }
        self.forward()
    }

    /// Можно ли уйти с шага.
    fn check(&self) -> Result<(), String> {
        match self.step() {
            Step::Region | Step::Done => Ok(()),
            Step::Computer => {
                if signin::valid_hostname(&self.host) {
                    Ok(())
                } else {
                    Err(String::from("Имя компьютера: латинские буквы, цифры и дефис, до 15 знаков; не только цифры."))
                }
            }
            Step::Account => {
                if !signin::valid_user(&self.user) {
                    return Err(String::from("Имя пользователя: строчные латинские буквы, цифры, «-» и «_», первая — буква."));
                }
                let current = signin::account().map(|account| account.name).unwrap_or_default();
                if self.user != current && self.user == "root" {
                    return Err(String::from("Имя «root» занято системой."));
                }
                Ok(())
            }
            Step::Password => {
                if self.password.is_empty() && self.repeat.is_empty() {
                    return if self.had_password { Ok(()) } else { Err(String::from("Придумайте пароль.")) };
                }
                if self.password != self.repeat {
                    return Err(String::from("Пароли не совпадают."));
                }
                if !self.hint.is_empty() && self.hint.contains(self.password.as_str()) {
                    return Err(String::from("Подсказка не должна содержать сам пароль."));
                }
                Ok(())
            }
            Step::Pin => {
                if self.pin.is_empty() && self.pin_repeat.is_empty() {
                    return Ok(());
                }
                if !signin::valid_pin(&self.pin) {
                    return Err(format!("ПИН-код — от {} до {} цифр.", signin::PIN_MIN, signin::PIN_MAX));
                }
                if self.pin != self.pin_repeat {
                    return Err(String::from("ПИН-коды не совпадают."));
                }
                Ok(())
            }
            Step::Privacy => {
                if self.diagnostics.is_some() {
                    Ok(())
                } else {
                    Err(String::from("Выберите: отправлять диагностические данные или нет."))
                }
            }
        }
    }

    /// Применить всё выбранное.
    fn apply(&mut self) {
        fn push(results: &mut Vec<(bool, String)>, result: Result<String, String>) {
            match result {
                Ok(text) => results.push((true, text)),
                Err(text) => results.push((false, text)),
            }
        }
        let mut results: Vec<(bool, String)> = Vec::new();
        if self.steps.contains(&Step::Region) {
            keymap::set_layout(self.layout);
            push(&mut results, keymap::store_layout(self.layout).map(|()| format!("Раскладка: {}", self.layout.name())).map_err(|err| format!("Раскладка не записана: {err:?}")));
            let zone = self.zone;
            push(&mut results, crate::time::set_timezone(zone).map(|()| format!("Часовой пояс: {}", crate::time::zone_text(zone))).map_err(|err| format!("Часовой пояс не записан: {err:?}")));
        }
        if self.creates {
            let password = self.password.clone();
            let made = signin::create_account(&self.user, &password);
            if made.is_err() {
                // Nothing to restart into: the person must see the failure.
                self.creates = false;
            }
            push(&mut results, made.map(|()| format!("Учётная запись создана: {}", self.user)));
        }
        push(&mut results, signin::set_hostname(&self.host).map(|()| format!("Имя компьютера: {}", self.host)));
        if !self.creates {
            push(&mut results, signin::rename_account(&self.user).map(|()| format!("Учётная запись: {}", self.user)));
        }
        if !self.full.trim().is_empty() || !signin::full_name().is_empty() {
            push(&mut results, signin::set_full_name(self.full.trim()).map(|()| format!("Полное имя: {}", self.full.trim())));
        }
        if self.password.is_empty() {
            results.push((true, String::from("Пароль: прежний")));
        } else {
            let password = core::mem::take(&mut self.password);
            self.repeat.clear();
            push(&mut results, signin::set_password(&password).map(|()| String::from("Пароль: задан (и для удалённого рабочего стола)")));
        }
        push(&mut results, signin::set_password_hint(&self.hint).map(|()| if self.hint.is_empty() { String::from("Подсказка к паролю: нет") } else { String::from("Подсказка к паролю: задана") }));
        if self.pin.is_empty() {
            results.push((true, String::from("ПИН-код: не задан (вход паролем)")));
        } else {
            let pin = core::mem::take(&mut self.pin);
            self.pin_repeat.clear();
            push(&mut results, signin::set_pin(&pin).map(|()| String::from("ПИН-код: задан — при блокировке спрашивается он")));
        }
        let on = self.diagnostics.unwrap_or(false);
        push(&mut results, signin::set_diagnostics(on).map(|()| String::from(if on { "Диагностические данные: отправлять" } else { "Диагностические данные: не отправлять" })));
        push(&mut results, signin::mark_oobe_done().map(|()| String::from("Первая настройка запомнена")));
        let failed = results.iter().filter(|(ok, _)| !ok).count();
        kprintln!("  oobe        : applied, {} done, {failed} failed", results.len() - failed);
        for (ok, line) in &results {
            if !ok {
                kprintln!("  oobe        : FAILED {line}");
            }
        }
        self.results = results;
    }

    // ── Рисование ────────────────────────────────────────────────────────────

    /// Нарисовать экран целиком (обои уже под ним).
    pub fn draw(&mut self, s: &mut Surface, scale: Scale) {
        let ctx = Ctx::scaled(scale);
        let p = ctx.palette;
        let px = |value: u32| ctx.px(value);
        let screen = s.bounds();
        self.spots.clear();
        // Обои притушены — карточка главная.
        draw::blend_rect(s, screen, Color::rgb(0x03, 0x07, 0x12), 150);

        // Карточка: крупная, по центру, как у Windows 11.
        let cw = screen.w.saturating_sub(px(64)).min(px(1040));
        let ch = screen.h.saturating_sub(px(120)).min(px(620));
        let card = Rect::new((screen.w as i32 - cw as i32) / 2, (screen.h as i32 - ch as i32) / 2 + px(14) as i32, cw, ch);
        let fill = ctx.flat(p.win);
        draw::shadow(s, card, px(16), px(28), Color::rgb(0, 0, 0), 120);
        draw::rounded(s, card, px(16), fill, 255);
        draw::rounded_stroke(s, card, px(16), p.line2.color, p.line2.alpha);
        let on = ctx.on(fill);

        self.stepper(on, s, card);

        // Слева — картинка, крупный заголовок и пояснение.
        let pad = px(44) as i32;
        let left_w = cw * 2 / 5;
        let left = Rect::new(card.x + pad, card.y + pad, left_w.saturating_sub(pad as u32 + px(12)), ch.saturating_sub(pad as u32 * 2));
        let step = self.step();
        let badge = px(84);
        draw::rounded_gradient(s, Rect::new(left.x, left.y, badge, badge), badge / 2, p.acc, p.acc2, 255);
        let glyph = px(42);
        iconset::draw(s, step.icon(), left.x + (badge - glyph) as i32 / 2, left.y + (badge - glyph) as i32 / 2, glyph, Color::rgb(0xFF, 0xFF, 0xFF), 255);
        let mut ty = left.y + badge as i32 + px(28) as i32;
        let big = title_ctx(scale).on(fill);
        for line in wrap(big, Role::Heading, self.title(), left.w) {
            paint::text(big, s, Role::Heading, left.x, ty, &line, p.ink);
            ty += i32::from(big.face(Role::Heading).line) + px(2) as i32;
        }
        ty += px(14) as i32;
        for line in wrap(on, Role::Body, &self.subtitle(), left.w) {
            paint::text(on, s, Role::Body, left.x, ty, &line, p.ink3);
            ty += line_h(on, Role::Body) + px(3) as i32;
        }

        // Справа — содержимое шага.
        let rx = card.x + left_w as i32 + px(20) as i32;
        let right = Rect::new(rx, card.y + pad + px(6) as i32, (card.right() - pad - rx).max(0) as u32, ch.saturating_sub(pad as u32 * 2 + px(64)));
        draw::vline(s, rx - px(24) as i32, card.y + pad, ch.saturating_sub(pad as u32 * 2), p.line.color, p.line.alpha);
        match step {
            Step::Region => self.region(on, s, right),
            Step::Computer => {
                let y = self.field(on, s, right.x, right.y, right.w, Field::Host, "Имя компьютера");
                note(on, s, right.x, y, right.w, "До 15 знаков: латинские буквы, цифры и дефис. Например, ROMAN-PC. Сменить можно в Параметрах → Система → О системе.");
            }
            Step::Account => {
                let mut y = self.field(on, s, right.x, right.y, right.w, Field::User, "Имя пользователя (для входа)");
                y = note(on, s, right.x, y, right.w, "Строчные латинские буквы, цифры, «-» и «_». Домашняя папка — /home/<имя>.");
                y += px(10) as i32;
                let y = self.field(on, s, right.x, y, right.w, Field::Full, "Полное имя (как к вам обращаться)");
                note(on, s, right.x, y, right.w, "Показывается на экране входа и в меню «Пуск». Можно по-русски.");
            }
            Step::Password => {
                let mut y = right.y;
                if self.had_password {
                    y = note(on, s, right.x, y, right.w, "Пароль уже задан при установке. Оставьте поля пустыми, чтобы его не менять.");
                }
                y = self.field(on, s, right.x, y, right.w, Field::Password, "Пароль");
                y = self.field(on, s, right.x, y, right.w, Field::Repeat, "Повторите пароль");
                y = self.field(on, s, right.x, y, right.w, Field::Hint, "Подсказка к паролю (необязательно)");
                note(on, s, right.x, y, right.w, "Подсказку покажет экран входа после неверного пароля. Новый пароль действует и для удалённого рабочего стола (RDP).");
            }
            Step::Pin => {
                let mut y = self.field(on, s, right.x, right.y, right.w, Field::Pin, "ПИН-код");
                y = self.field(on, s, right.x, y, right.w, Field::PinRepeat, "Повторите ПИН-код");
                note(
                    on,
                    s,
                    right.x,
                    y,
                    right.w,
                    "От 4 до 8 цифр. Хранится только на этом компьютере, не открытым текстом, а медленным хешем с солью. После 5 неверных попыток вход задерживается. Войти паролем можно всегда: «Параметры входа» на экране блокировки.",
                );
            }
            Step::Privacy => self.privacy(on, s, right),
            Step::Done => self.summary(on, s, right),
        }

        // Ошибка шага — над кнопками.
        let bar_y = card.bottom() - pad - px(36) as i32;
        if let Some(error) = &self.error {
            let mut y = bar_y - px(14) as i32 - line_h(on, Role::Body) * 2;
            for line in wrap(on, Role::Body, error, right.w).into_iter().take(2) {
                paint::text(on, s, Role::Body, right.x, y, &line, p.bad_ink);
                y += line_h(on, Role::Body);
            }
        }

        // Кнопки.
        let bh = px(36);
        let next_label = match step {
            Step::Done => "Начать",
            Step::Privacy => "Принять",
            _ => "Далее",
        };
        let nw = button_w(on, next_label);
        let next = Rect::new(card.right() - pad - nw as i32, bar_y, nw, bh);
        paint::button(on, s, next, Weight::Primary, next_label, false);
        self.spots.push((Spot::Next, next));
        if step == Step::Pin {
            let label = "Пропустить";
            let w = button_w(on, label);
            let skip = Rect::new(next.x - px(12) as i32 - w as i32, bar_y, w, bh);
            paint::button(on, s, skip, Weight::Normal, label, false);
            self.spots.push((Spot::Skip, skip));
        }
        if self.at > 0 && step != Step::Done {
            let label = "Назад";
            let w = button_w(on, label);
            let back = Rect::new(rx, bar_y, w, bh);
            paint::button(on, s, back, Weight::Normal, label, false);
            self.spots.push((Spot::Back, back));
        }

        if self.logged != Some(self.at) {
            self.logged = Some(self.at);
            for (spot, rect) in &self.spots {
                kprintln!("  oobe        : oobe spot {} at {},{} {}x{}", spot.name(), rect.x, rect.y, rect.w, rect.h);
            }
        }
    }

    fn title(&self) -> &'static str {
        match self.step() {
            Step::Region => "Регион и раскладка клавиатуры",
            Step::Computer => "Назовите этот компьютер",
            Step::Account => "Кто будет пользоваться этим компьютером?",
            Step::Password if self.had_password => "Пароль учётной записи",
            Step::Password => "Придумайте надёжный пароль",
            Step::Pin => "Создайте ПИН-код",
            Step::Privacy => "Конфиденциальность",
            Step::Done => "Всё готово",
        }
    }

    fn subtitle(&self) -> String {
        match self.step() {
            Step::Region => String::from("Установщик не передал часовой пояс и раскладку — выберите их здесь. Позже: Параметры → Время и язык."),
            Step::Computer => String::from("Так компьютер увидят другие машины в сети и клиенты удалённого рабочего стола."),
            Step::Account => String::from("Учётная запись этого компьютера: имя для входа и то, как к вам обращаться."),
            Step::Password => String::from("Пароль защищает вход, экран блокировки, SSH и удалённый рабочий стол."),
            Step::Pin => String::from("Быстрый вход на этом компьютере: при блокировке (Win+L) система спросит ПИН-код вместо пароля. Шаг можно пропустить."),
            Step::Privacy => String::from("Выберите, помогать ли делать FossAi лучше. Выбор можно изменить в Параметрах → Конфиденциальность."),
            Step::Done => {
                let name = if self.full.trim().is_empty() { self.user.clone() } else { self.full.trim().to_string() };
                format!("FossAi настроена. Добро пожаловать, {name}!")
            }
        }
    }

    /// Индикатор шагов над карточкой: кружки с номерами и подписи.
    fn stepper(&self, ctx: Ctx, s: &mut Surface, card: Rect) {
        let p = ctx.palette;
        let shown: Vec<Step> = self.steps.clone();
        let d = ctx.px(22);
        let gap = ctx.px(10);
        let labels: Vec<u32> = shown.iter().map(|step| ctx.face(Role::Caption).width(step.short())).collect();
        let total: u32 = labels.iter().map(|w| d + ctx.px(6) + w).sum::<u32>() + gap * 3 * (shown.len() as u32 - 1);
        let y = card.y - ctx.px(40) as i32;
        let mut x = card.x + (card.w as i32 - total as i32) / 2;
        let white = Color::rgb(0xFF, 0xFF, 0xFF);
        for (index, step) in shown.iter().enumerate() {
            let cx = x + d as i32 / 2;
            let cy = y + d as i32 / 2;
            let (fill, ink) = if index < self.at {
                (p.acc, white)
            } else if index == self.at {
                (p.acc, white)
            } else {
                (Color::rgb(0x3A, 0x44, 0x58), Color::rgb(0xC8, 0xD0, 0xDE))
            };
            draw::circle(s, cx, cy, d / 2, fill, 255);
            if index < self.at {
                let g = d * 2 / 3;
                iconset::draw(s, Fi::Check, cx - g as i32 / 2, cy - g as i32 / 2, g, white, 255);
            } else {
                let number = format!("{}", index + 1);
                paint::text_centered(ctx.on(fill), s, Role::Caption, Rect::new(x, y, d, d), &number, ink);
            }
            let tx = x + d as i32 + ctx.px(6) as i32;
            let label_ink = if index == self.at { white } else { Color::rgb(0xB8, 0xC2, 0xD4) };
            paint::text(ctx.on(Color::rgb(0x10, 0x16, 0x24)), s, Role::Caption, tx, paint::baseline(ctx, Role::Caption, Rect::new(tx, y, 1, d)), step.short(), label_ink);
            x = tx + labels[index] as i32 + gap as i32 * 3;
            if index + 1 < shown.len() {
                draw::hline(s, x - gap as i32 * 2, cy, gap, Color::rgb(0x6A, 0x74, 0x88), 255);
            }
        }
    }

    /// Поле с подписью. Возвращает `y` под ним.
    #[allow(clippy::too_many_arguments)]
    fn field(&mut self, ctx: Ctx, s: &mut Surface, x: i32, y: i32, w: u32, field: Field, label: &str) -> i32 {
        let p = ctx.palette;
        paint::text(ctx, s, Role::Caption, x, y, label, p.ink3);
        let top = y + line_h(ctx, Role::Caption) + ctx.px(6) as i32;
        let rect = Rect::new(x, top, w.min(ctx.px(440)), ctx.px(38));
        let focused = self.focus == Some(field);
        paint::sunk(ctx, s, rect, ctx.px(6));
        if focused {
            draw::rounded_stroke(s, rect, ctx.px(6), p.acc, 255);
            draw::hline(s, rect.x + ctx.px(6) as i32, rect.bottom() - 2, rect.w.saturating_sub(ctx.px(12)), p.acc, 255);
        }
        let inner = ctx.on(ctx.flat(p.sunk));
        let text = self.text(field);
        let tx = rect.x + ctx.px(12) as i32;
        let base = paint::baseline(inner, Role::Body, rect);
        let width = if field.secret() {
            let count = text.chars().count().min(32) as i32;
            let step = ctx.px(12) as i32;
            for index in 0..count {
                draw::circle(s, tx + ctx.px(4) as i32 + index * step, rect.y + rect.h as i32 / 2, ctx.px(4), p.ink, 255);
            }
            (count * step) as u32
        } else {
            paint::text_clipped(inner, s, Role::Body, tx, base, rect.w.saturating_sub(ctx.px(24)), text, p.ink)
        };
        if focused {
            let caret = Rect::new(tx + width as i32 + ctx.px(2) as i32, rect.y + ctx.px(9) as i32, ctx.px(2).max(1), rect.h.saturating_sub(ctx.px(18)));
            mini_ui::caret::draw(s, caret, p.acc);
        }
        self.spots.push((Spot::Field(field), rect));
        rect.bottom() + ctx.px(14) as i32
    }

    fn region(&mut self, ctx: Ctx, s: &mut Surface, area: Rect) {
        let p = ctx.palette;
        paint::text(ctx, s, Role::Strong, area.x, area.y, "Часовой пояс", p.ink);
        let mut y = area.y + line_h(ctx, Role::Strong) + ctx.px(8) as i32;
        let columns = 3u32;
        let gap = ctx.px(8);
        let pill_w = (area.w.saturating_sub(gap * (columns - 1))) / columns;
        let pill_h = ctx.px(32);
        for (index, minutes) in crate::time::TIMEZONES.iter().enumerate() {
            let column = index as u32 % columns;
            let row = index as u32 / columns;
            let rect = Rect::new(area.x + (column * (pill_w + gap)) as i32, y + (row * (pill_h + gap)) as i32, pill_w, pill_h);
            let label = format!("UTC{}", crate::time::zone_text(*minutes).trim_start_matches("UTC"));
            pill(ctx, s, rect, &label, *minutes == self.zone);
            self.spots.push((Spot::Zone(*minutes), rect));
        }
        let rows = crate::time::TIMEZONES.len().div_ceil(columns as usize) as u32;
        y += (rows * (pill_h + gap)) as i32 + ctx.px(14) as i32;
        paint::text(ctx, s, Role::Strong, area.x, y, "Раскладка клавиатуры", p.ink);
        y += line_h(ctx, Role::Strong) + ctx.px(8) as i32;
        for (index, layout) in [Layout::Ru, Layout::Us].into_iter().enumerate() {
            let rect = Rect::new(area.x + (index as u32 * (pill_w + gap)) as i32, y, pill_w, pill_h);
            pill(ctx, s, rect, layout.name(), layout == self.layout);
            self.spots.push((Spot::Keys(layout), rect));
        }
        y += (pill_h + ctx.px(10)) as i32;
        note(ctx, s, area.x, y, area.w, "Вторая раскладка всегда под рукой: Alt+Shift.");
    }

    fn privacy(&mut self, ctx: Ctx, s: &mut Surface, area: Rect) {
        let p = ctx.palette;
        let mut y = area.y;
        for (on, title, desc) in [
            (
                true,
                "Отправлять диагностические данные",
                "Собирая данные, мы видим ошибки, которых вы могли не заметить, выпускаем исправления и новые драйверы.",
            ),
            (false, "Не отправлять", "Сведения о работе компьютера останутся только на нём."),
        ] {
            let lines = wrap(ctx, Role::Caption, desc, area.w.saturating_sub(ctx.px(64)));
            let h = ctx.px(22) + line_h(ctx, Role::Body) as u32 + (lines.len() as u32) * (line_h(ctx, Role::Caption) as u32 + ctx.px(2)) + ctx.px(6);
            let rect = Rect::new(area.x, y, area.w, h);
            let chosen = self.diagnostics == Some(on);
            draw::rounded(s, rect, ctx.px(10), ctx.flat(p.card), 255);
            draw::rounded_stroke(s, rect, ctx.px(10), if chosen { p.acc } else { p.line2.color }, if chosen { 255 } else { p.line2.alpha });
            let d = ctx.px(18);
            let cx = rect.x + ctx.px(16) as i32 + d as i32 / 2;
            let cy = rect.y + ctx.px(12) as i32 + line_h(ctx, Role::Body) / 2;
            if chosen {
                draw::circle(s, cx, cy, d / 2, p.acc, 255);
                draw::circle(s, cx, cy, d / 4, ctx.flat(p.card), 255);
            } else {
                draw::circle_outline(s, cx, cy, d / 2, ctx.px(2), p.ink4, 255);
            }
            let inner = ctx.on(ctx.flat(p.card));
            let tx = rect.x + ctx.px(48) as i32;
            let mut ty = rect.y + ctx.px(12) as i32;
            paint::text(inner, s, Role::Body, tx, ty, title, p.ink);
            ty += line_h(ctx, Role::Body) + ctx.px(4) as i32;
            for line in lines {
                paint::text(inner, s, Role::Caption, tx, ty, &line, p.ink3);
                ty += line_h(ctx, Role::Caption) + ctx.px(2) as i32;
            }
            self.spots.push((Spot::Diagnostics(on), rect));
            y = rect.bottom() + ctx.px(10) as i32;
        }
        y += ctx.px(4) as i32;
        paint::text(ctx, s, Role::Strong, area.x, y, "Что попадает в диагностические данные", p.ink);
        y += line_h(ctx, Role::Strong) + ctx.px(6) as i32;
        for line in [
            "• Оборудование: материнская плата, ОЗУ, процессор, видеокарта и их PCI ID (VID/PID).",
            "• Версия ОС.",
            "• Журналы ошибок и дампы сбоев.",
            "Конфиденциальных и личных данных — файлов, паролей, переписки, истории браузера — мы не собираем.",
        ] {
            for part in wrap(ctx, Role::Caption, line, area.w) {
                paint::text(ctx, s, Role::Caption, area.x, y, &part, p.ink3);
                y += line_h(ctx, Role::Caption) + ctx.px(2) as i32;
            }
            y += ctx.px(2) as i32;
        }
    }

    fn summary(&mut self, ctx: Ctx, s: &mut Surface, area: Rect) {
        let p = ctx.palette;
        let mut y = area.y;
        for (ok, line) in &self.results {
            let size = ctx.px(18);
            let (icon, ink) = if *ok { (Fi::Check, p.ok) } else { (Fi::Warning, p.bad) };
            iconset::draw(s, icon, area.x, y + (line_h(ctx, Role::Body) - size as i32) / 2, size, ink, 255);
            for part in wrap(ctx, Role::Body, line, area.w.saturating_sub(ctx.px(30))) {
                paint::text(ctx, s, Role::Body, area.x + ctx.px(30) as i32, y, &part, if *ok { p.ink } else { p.bad_ink });
                y += line_h(ctx, Role::Body) + ctx.px(2) as i32;
            }
            y += ctx.px(6) as i32;
        }
        let mut y = y;
        if self.creates {
            y = note(ctx, s, area.x, y + ctx.px(2) as i32, area.w, "После «Начать» компьютер перезагрузится один раз, чтобы запустить сеанс новой учётной записи.");
        }
        note(ctx, s, area.x, y + ctx.px(6) as i32, area.w, "Всё это меняется потом в Параметрах: Учётные записи → Параметры входа, Конфиденциальность.");
    }
}

/// Контекст крупного заголовка: вдвое крупнее обычного (не больше 200 %).
fn title_ctx(scale: Scale) -> Ctx {
    let pct = (scale.pct() * 2).clamp(scale.pct(), 200.max(scale.pct()));
    Ctx::scaled(Scale::percent(pct))
}

fn line_h(ctx: Ctx, role: Role) -> i32 {
    i32::from(ctx.face(role).line)
}

fn button_w(ctx: Ctx, label: &str) -> u32 {
    (ctx.face(Role::Body).width(label) + ctx.px(40)).max(ctx.px(120))
}

/// Перенос по словам в ширину.
fn wrap(ctx: Ctx, role: Role, text: &str, width: u32) -> Vec<String> {
    let face = ctx.face(role);
    super::tray::wrap_px(text, width.max(1), |part| face.width(part)).into_iter().map(String::from).collect()
}

/// Мелкое пояснение с переносом. Возвращает `y` под ним.
fn note(ctx: Ctx, s: &mut Surface, x: i32, y: i32, w: u32, text: &str) -> i32 {
    let mut y = y;
    for line in wrap(ctx, Role::Caption, text, w) {
        paint::text(ctx, s, Role::Caption, x, y, &line, ctx.palette.ink4);
        y += line_h(ctx, Role::Caption) + ctx.px(2) as i32;
    }
    y + ctx.px(6) as i32
}

/// Плашка выбора (часовой пояс, раскладка).
fn pill(ctx: Ctx, s: &mut Surface, rect: Rect, label: &str, chosen: bool) {
    let p = ctx.palette;
    let fill = if chosen { p.acctint.over(ctx.flat(p.card)) } else { ctx.flat(p.card) };
    draw::rounded(s, rect, ctx.px(8), fill, 255);
    draw::rounded_stroke(s, rect, ctx.px(8), if chosen { p.acc } else { p.line2.color }, if chosen { 255 } else { p.line2.alpha });
    paint::text_centered(ctx.on(fill), s, Role::Body, rect, label, if chosen { p.ink } else { p.ink2 });
}

/// Цифра клавиши (верхний ряд и цифровой блок) — для ПИН-кода при любой
/// раскладке.
fn digit(code: KeyCode) -> Option<char> {
    keymap::latin(code).filter(char::is_ascii_digit)
}

// ── Программы, выбранные в установщике (30.11) ───────────────────────────────
//
// Установщик кладёт в `/media` только выбранные пакеты и пишет в
// `/etc/install.cfg` `packages=` (файлы в порядке установки: debian раньше
// proton и т. д.) и `installed=0`. После «Начать» (и на следующих загрузках,
// пока `installed=0`) задача `firstpkgs` ставит их по одному через
// `/bin/pkg install <имя>`, стол показывает уведомления о ходе, в конце —
// `installed=1`. Стенд (`\FREEOS\CONSOLE`) этого сам не делает: его сценарии
// ставят и снимают пакеты сами; `ui oobe packages` запускает вручную.

static PACKAGES_RUNNING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Уведомления для стола: заголовок и текст.
static NOTICES: crate::sync::SpinLock<Vec<(String, String)>> = crate::sync::SpinLock::new(Vec::new());

/// Следующее уведомление о ходе установки (забирает стол в своём такте).
pub fn take_notice() -> Option<(String, String)> {
    let mut queue = NOTICES.lock();
    if queue.is_empty() { None } else { Some(queue.remove(0)) }
}

fn notice(title: &str, text: String) {
    NOTICES.lock().push((String::from(title), text));
}

/// Пакеты из `packages=`, если `installed=0`.
fn pending_packages() -> Vec<String> {
    let text = crate::config::text("install.cfg", 8192);
    let installed = text.lines().any(|line| line.trim() == "installed=1");
    if installed {
        return Vec::new();
    }
    text.lines()
        .find_map(|line| line.trim().strip_prefix("packages="))
        .map(|list| list.split_whitespace().map(String::from).collect())
        .unwrap_or_default()
}

/// Имя пакета по файлу `name-1.2.fpk` (как его ищет `pkg`).
fn package_name(file: &str) -> String {
    let stem = file.rsplit('/').next().unwrap_or(file);
    let stem = stem.strip_suffix(".fpk").unwrap_or(stem);
    stem.rsplit_once('-').map_or(stem, |(name, _)| name).to_string()
}

/// Запустить установку выбранных программ, если она нужна и ещё не идёт.
/// `Ok(n)` — сколько пакетов в очереди.
pub fn start_packages() -> Result<usize, String> {
    let list = pending_packages();
    if list.is_empty() {
        return Ok(0);
    }
    if PACKAGES_RUNNING.swap(true, core::sync::atomic::Ordering::AcqRel) {
        return Err(String::from("установка уже идёт"));
    }
    if let Err(err) = crate::sched::spawn("firstpkgs", install_packages) {
        PACKAGES_RUNNING.store(false, core::sync::atomic::Ordering::Release);
        return Err(format!("задача не создана: {err:?}"));
    }
    kprintln!("  oobe        : installing {} package(s) chosen in the installer", list.len());
    Ok(list.len())
}

/// На загрузке установленной системы: первая настройка пройдена, а
/// программы ещё не поставлены (выключили посередине) — продолжить.
pub fn resume_packages(boot_flags: u64) {
    if boot_flags & boot_info::BOOT_CONSOLE != 0 || mini_ui::theme::is_mobile() || !signin::oobe_done() {
        return;
    }
    let _ = start_packages();
}

/// Задача `firstpkgs`.
fn install_packages() {
    let list = pending_packages();
    let total = list.len();
    notice("Установка программ", format!("Устанавливаются выбранные программы: {total}. Можно работать — это идёт фоном."));
    let mut failed: Vec<String> = Vec::new();
    for (index, file) in list.iter().enumerate() {
        let name = package_name(file);
        // По имени — `pkg` ставит и зависимости из `/media`; без имени — файлом.
        let line = if name.is_empty() { format!("/bin/pkg install /media/{file}") } else { format!("/bin/pkg install {name}") };
        kprintln!("  oobe        : package {}/{total}: {line}", index + 1);
        match crate::user::spawn(&line, crate::vfs::perm::Credentials::ROOT) {
            Ok(id) => {
                let started = crate::time::uptime_ms();
                while matches!(crate::sched::lookup(id), Some((_, state)) if state != crate::sched::TaskState::Finished) {
                    crate::sched::sleep_ms(500);
                }
                kprintln!("  oobe        : package {name} finished in {} s", (crate::time::uptime_ms() - started) / 1000);
            }
            Err(err) => {
                kprintln!("  oobe        : package {name} not started: {err}");
                failed.push(name.clone());
                continue;
            }
        }
        notice("Установка программ", format!("Готово {} из {total}: {name}", index + 1));
    }
    let text = crate::config::text("install.cfg", 8192);
    let marked = crate::config::write("install.cfg", &crate::config::replace_key(&text, "installed", "1")).is_ok();
    kprintln!("  oobe        : packages done, {} failed, installed=1 {}", failed.len(), if marked { "written" } else { "NOT written" });
    if failed.is_empty() {
        notice("Установка программ", format!("Все выбранные программы установлены ({total}). Они в меню «Пуск»."));
    } else {
        notice("Установка программ", format!("Не установились: {}. Поставить можно в Параметрах → Приложения.", failed.join(", ")));
    }
    PACKAGES_RUNNING.store(false, core::sync::atomic::Ordering::Release);
}
