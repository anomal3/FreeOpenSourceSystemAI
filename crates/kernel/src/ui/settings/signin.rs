//! «Параметры входа», имя компьютера и диагностические данные (29.11, Роман:
//! «OOBE как Windows 11» — всё, что спросила первая настройка, меняется потом
//! здесь).
//!
//! * «Учётные записи» → «Параметры входа»: задать, сменить и удалить ПИН-код,
//!   сменить пароль (новый NT-хеш для RDP пишется сразу, `user::signin`).
//!   Каждое действие подтверждается текущим паролем, неверный пароль идёт в
//!   тот же счёт ошибок, что и на экране блокировки (задержка после пяти).
//! * «О системе» → «Этот компьютер»: имя компьютера, редакция и компоненты,
//!   выбранные в установщике (`/etc/install.cfg`).
//! * «Конфиденциальность»: «Отправлять диагностические данные» да/нет
//!   (`/etc/privacy.cfg`, `diagnostics=on|off`).

use alloc::format;
use alloc::string::String;

use mini_ui::iconset::Fi;
use mini_ui::paint::Weight;

use crate::input::KeyCode;
use crate::input::keymap;
use crate::kprintln;
use crate::user::signin;

use super::kit::{Ctl, Pass, row};
use super::{Deed, Field, Report, SettingsView};

/// Открытая форма.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Form {
    /// Задать или сменить ПИН-код.
    Pin,
    /// Удалить ПИН-код.
    RemovePin,
    /// Сменить пароль.
    Password,
    /// Переименовать компьютер.
    Host,
    /// Добавить пользователя (23.12, `users`).
    AddUser,
    /// Новый пароль другому пользователю.
    UserPassword,
    /// Удалить пользователя: что делать с файлами.
    RemoveUser,
}

impl Form {
    /// Поля формы по порядку (Tab ходит по ним).
    pub(super) const fn fields(self) -> &'static [Field] {
        match self {
            Form::Pin => &[Field::SignCurrent, Field::SignNew, Field::SignRepeat],
            Form::RemovePin => &[Field::SignCurrent],
            Form::Password => &[Field::SignCurrent, Field::SignNew, Field::SignRepeat, Field::SignHint],
            Form::Host => &[Field::Host],
            Form::AddUser => &[Field::User, Field::SignNew, Field::SignRepeat],
            Form::UserPassword => &[Field::SignNew, Field::SignRepeat],
            Form::RemoveUser => &[],
        }
    }

    pub(super) const fn tag(self) -> &'static str {
        match self {
            Form::Pin => "pin",
            Form::RemovePin => "remove-pin",
            Form::Password => "password",
            Form::Host => "hostname",
            Form::AddUser => "add-user",
            Form::UserPassword => "user-password",
            Form::RemoveUser => "remove-user",
        }
    }
}

/// Что нажали.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SignDeed {
    Open(Form),
    Apply,
    Close,
    Diagnostics(bool),
    /// Раскрыть строку пользователя (номер в `accounts::list`, 23.12).
    Person(u8),
    /// Тип раскрытого пользователя: администратор ли.
    Kind(bool),
    /// Тип нового пользователя.
    Role(bool),
    /// Удалить раскрытого пользователя: и файлы (`true`) или только запись.
    Remove(bool),
}

impl SettingsView {
    // ── Страницы ─────────────────────────────────────────────────────────────

    pub(super) fn accounts(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let mut y = super::pages::accounts_head(pass, x, y, w);
        if signin::account().is_none() {
            pass.note(x, y, w, "Система запущена с носителя: пользователи и пароли появятся после установки на диск.");
            return;
        }
        y = pass.group(x, y, w, "Вход");
        let form = self.net.sign;
        let has_pin = signin::has_pin();
        let (pin_desc, pin_button) = if has_pin {
            ("Задан: вход и экран блокировки спрашивают его", "Сменить")
        } else {
            ("Быстрый вход 4–8 цифрами вместо пароля", "Добавить")
        };
        y = row(pass, x, y, w, Some(Fi::Keyboard), "ПИН-код", pin_desc, Ctl::Button(pin_button, Weight::Normal), Some(Deed::Sign(SignDeed::Open(Form::Pin))));
        if form == Some(Form::Pin) {
            y = self.form_rows(pass, x, y, w, Form::Pin);
        }
        if has_pin {
            y = row(pass, x, y, w, None, "Удалить ПИН-код", "Вход снова только паролем", Ctl::Button("Удалить", Weight::Normal), Some(Deed::Sign(SignDeed::Open(Form::RemovePin))));
            if form == Some(Form::RemovePin) {
                y = self.form_rows(pass, x, y, w, Form::RemovePin);
            }
        }
        y = row(pass, x, y, w, Some(Fi::Lock), "Пароль", "Для входа, подтверждений и удалённого подключения", Ctl::Button("Изменить", Weight::Normal), Some(Deed::Sign(SignDeed::Open(Form::Password))));
        if form == Some(Form::Password) {
            y = self.form_rows(pass, x, y, w, Form::Password);
        }
        self.people(pass, x, y, w);
    }

    /// Группа «Этот компьютер» вверху «О системе». Возвращает `y` под ней.
    pub(super) fn identity(&self, pass: &mut Pass, x: i32, y: i32, w: u32) -> i32 {
        let mut y = pass.group(x, y, w, "Этот компьютер");
        let host = signin::hostname();
        y = row(pass, x, y, w, Some(Fi::Laptop), &host, "Имя компьютера в сети", Ctl::Button("Переименовать", Weight::Normal), Some(Deed::Sign(SignDeed::Open(Form::Host))));
        if self.net.sign == Some(Form::Host) {
            y = self.form_rows(pass, x, y, w, Form::Host);
        }
        if let Some(edition) = signin::edition() {
            y = row(pass, x, y, w, Some(Fi::Package), "Редакция", "Выбрана в установщике", Ctl::Value(&signin::edition_title(&edition)), None);
        }
        if let Some(components) = signin::components() {
            let list = components.replace(',', ", ");
            y = row(pass, x, y, w, Some(Fi::Layers), "Компоненты", &list, Ctl::None, None);
        }
        y
    }

    pub(super) fn privacy(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let ctx = pass.ctx;
        let mut y = pass.group(x, y, w, "Диагностические данные");
        let chosen = signin::diagnostics();
        y = row(
            pass,
            x,
            y,
            w,
            Some(Fi::ShieldCheck),
            "Отправлять диагностические данные",
            "Помогает находить ошибки и выпускать исправления и драйверы",
            Ctl::Radio(chosen == Some(true)),
            Some(Deed::Sign(SignDeed::Diagnostics(true))),
        );
        y = row(pass, x, y, w, Some(Fi::EyeOff), "Не отправлять", "Сведения останутся только на этом компьютере", Ctl::Radio(chosen == Some(false)), Some(Deed::Sign(SignDeed::Diagnostics(false))));
        y = pass.note(
            x,
            y + ctx.px(4) as i32,
            w,
            "Отправляются модель оборудования, версия системы и журналы ошибок. Файлы, пароли и переписка — никогда.",
        );
        super::pages::bug_reports(pass, x, y, w);
    }

    /// Поля открытой формы и её кнопки.
    pub(super) fn form_rows(&self, pass: &mut Pass, x: i32, y: i32, w: u32, form: Form) -> i32 {
        let mut y = y;
        for field in form.fields() {
            let (label, note) = match (form, field) {
                (_, Field::SignCurrent) => ("Текущий пароль", "Подтвердите, что это вы"),
                (Form::Pin, Field::SignNew) => ("Новый ПИН-код", "От 4 до 8 цифр"),
                (Form::Pin, _) => ("Повторите ПИН-код", ""),
                (_, Field::SignNew) => ("Новый пароль", "До 32 знаков"),
                (_, Field::SignRepeat) => ("Повторите пароль", ""),
                (_, Field::SignHint) => ("Подсказка к паролю", "Необязательно; видна после неверного пароля"),
                (_, Field::User) => ("Имя пользователя", "Маленькие латинские буквы, цифры, «-» и «_»"),
                _ => ("Новое имя", "Латинские буквы, цифры и дефис, до 15 знаков"),
            };
            y = self.field_row(pass, x, y, w, *field, label, note);
        }
        if form == Form::AddUser {
            y = self.role_row(pass, x, y, w);
        }
        let label = match form {
            Form::RemovePin => "Удалить",
            Form::AddUser => "Добавить",
            _ => "Сохранить",
        };
        y = row(pass, x, y, w, None, "Применить", "Enter в поле — то же", Ctl::Button(label, Weight::Primary), Some(Deed::Sign(SignDeed::Apply)));
        row(pass, x, y, w, None, "Не менять", "Esc в поле — то же", Ctl::Button("Отмена", Weight::Normal), Some(Deed::Sign(SignDeed::Close)))
    }

    // ── Ввод ─────────────────────────────────────────────────────────────────

    /// Клавиша в поле формы. `true` — использована.
    pub(super) fn type_sign(&mut self, field: Field, code: KeyCode, ch: Option<char>) -> bool {
        let form = self.net.sign;
        match code {
            KeyCode::Enter | KeyCode::KeypadEnter => {
                self.sign(SignDeed::Apply);
                return true;
            }
            KeyCode::Escape => {
                self.sign(SignDeed::Close);
                return true;
            }
            KeyCode::Tab | KeyCode::Down | KeyCode::Up => {
                if let Some(form) = form {
                    let fields = form.fields();
                    let at = fields.iter().position(|f| *f == field).unwrap_or(0);
                    let next = if code == KeyCode::Up { (at + fields.len() - 1) % fields.len() } else { (at + 1) % fields.len() };
                    self.net.editing = Some(fields[next]);
                }
                return true;
            }
            KeyCode::Backspace => {
                self.net.text_mut(field).pop();
                self.report = None;
                return true;
            }
            _ => {}
        }
        let pin = form == Some(Form::Pin) && matches!(field, Field::SignNew | Field::SignRepeat);
        let (typed, limit) = if pin {
            (ch.filter(char::is_ascii_digit).or_else(|| keymap::latin(code).filter(char::is_ascii_digit)), signin::PIN_MAX)
        } else if field == Field::Host {
            let upper = ch.is_some_and(char::is_uppercase);
            (keymap::latin(code).filter(|c| c.is_ascii_alphanumeric() || *c == '-').map(|c| if upper { c.to_ascii_uppercase() } else { c }), signin::HOST_MAX)
        } else if field == Field::User {
            // Имя латинское при любой раскладке; «_» — только набранный.
            let typed = ch.filter(char::is_ascii).or_else(|| keymap::latin(code));
            (typed.map(|c| c.to_ascii_lowercase()).filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_')), signin::USER_MAX)
        } else if field == Field::SignHint {
            (ch.filter(|c| !c.is_control()), 48)
        } else {
            (ch.filter(|c| !c.is_control()), signin::PASSWORD_MAX)
        };
        // Буква не в поле — всё равно не в поиск: каретка в форме.
        let Some(typed) = typed else { return ch.is_some() };
        let text = self.net.text_mut(field);
        if text.chars().count() < limit {
            text.push(typed);
        }
        self.report = None;
        true
    }

    /// Нажатие в «Параметрах входа», «О системе», «Конфиденциальности».
    pub(super) fn sign(&mut self, deed: SignDeed) {
        match deed {
            SignDeed::Open(form) => {
                if self.net.sign == Some(form) {
                    self.sign(SignDeed::Close);
                    return;
                }
                self.clear_form();
                self.net.sign = Some(form);
                if form == Form::Host {
                    self.net.host = signin::hostname();
                }
                self.net.editing = form.fields().first().copied();
                self.report = None;
                kprintln!("  settings    : sign-in form '{}' opened", form.tag());
                self.lift(&Deed::Sign(SignDeed::Open(form)));
            }
            SignDeed::Close => {
                self.clear_form();
                self.report = None;
                self.settle();
            }
            SignDeed::Person(_) | SignDeed::Kind(_) | SignDeed::Role(_) | SignDeed::Remove(_) => self.person(deed),
            SignDeed::Apply if matches!(self.net.sign, Some(Form::AddUser | Form::UserPassword | Form::RemoveUser)) => self.apply_person(),
            SignDeed::Apply => {
                let Some(form) = self.net.sign else { return };
                match self.apply_form(form) {
                    Ok(text) => {
                        kprintln!("  settings    : sign-in form '{}' applied", form.tag());
                        self.clear_form();
                        self.report = Some(Report::ok(text));
                    }
                    Err(text) => {
                        kprintln!("  settings    : sign-in form '{}' refused: {text}", form.tag());
                        self.net.sign_current.clear();
                        self.report = Some(Report::bad(text));
                    }
                }
            }
            SignDeed::Diagnostics(on) => {
                self.report = Some(match signin::set_diagnostics(on) {
                    Ok(()) => Report::ok(String::from(if on { "диагностические данные будут отправляться" } else { "диагностические данные не отправляются" })),
                    Err(err) => Report::bad(err),
                });
            }
        }
    }

    pub(super) fn clear_form(&mut self) {
        self.net.sign = None;
        if self.net.editing.is_some_and(Field::sign) {
            self.net.editing = None;
        }
        self.net.sign_current.clear();
        self.net.sign_new.clear();
        self.net.sign_repeat.clear();
        self.net.sign_hint.clear();
        self.net.host.clear();
        self.net.user.clear();
        self.net.user_admin = false;
    }

    /// Проверить текущий пароль (с тем же счётом ошибок, что у экрана
    /// блокировки).
    fn confirm_password(&self) -> Result<(), String> {
        if let Err(seconds) = signin::attempt_allowed() {
            return Err(format!("слишком много неверных попыток, повторите через {seconds} с"));
        }
        match crate::user::session::verify_password(&self.net.sign_current) {
            None | Some(true) => {
                signin::record_success();
                Ok(())
            }
            Some(false) => Err(match signin::record_failure() {
                Some(seconds) => format!("неверный текущий пароль; следующая попытка через {seconds} с"),
                None => String::from("неверный текущий пароль"),
            }),
        }
    }

    fn apply_form(&mut self, form: Form) -> Result<String, String> {
        match form {
            // Их ведёт `users`: с окном подтверждения и отдельной задачей.
            Form::AddUser | Form::UserPassword | Form::RemoveUser => Err(String::new()),
            Form::Host => {
                let name = self.net.host.clone();
                signin::set_hostname(&name)?;
                Ok(format!("компьютер называется {name}"))
            }
            Form::Pin => {
                if !signin::valid_pin(&self.net.sign_new) {
                    return Err(format!("ПИН-код — от {} до {} цифр", signin::PIN_MIN, signin::PIN_MAX));
                }
                if self.net.sign_new != self.net.sign_repeat {
                    return Err(String::from("ПИН-коды не совпадают"));
                }
                self.confirm_password()?;
                let had = signin::has_pin();
                signin::set_pin(&self.net.sign_new)?;
                Ok(String::from(if had { "ПИН-код изменён" } else { "ПИН-код задан: экран блокировки спросит его" }))
            }
            Form::RemovePin => {
                self.confirm_password()?;
                signin::remove_pin()?;
                Ok(String::from("ПИН-код удалён, вход паролем"))
            }
            Form::Password => {
                if self.net.sign_new.is_empty() {
                    return Err(String::from("новый пароль пуст"));
                }
                if self.net.sign_new != self.net.sign_repeat {
                    return Err(String::from("пароли не совпадают"));
                }
                if !self.net.sign_hint.is_empty() && self.net.sign_hint.contains(self.net.sign_new.as_str()) {
                    return Err(String::from("подсказка не должна содержать сам пароль"));
                }
                self.confirm_password()?;
                signin::set_password(&self.net.sign_new)?;
                signin::set_password_hint(&self.net.sign_hint)?;
                Ok(String::from("пароль изменён (и для удалённого рабочего стола)"))
            }
        }
    }
}
