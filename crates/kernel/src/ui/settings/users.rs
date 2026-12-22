//! «Другие пользователи» на странице «Учётные записи» (23.12, Роман: «нельзя
//! создать нового пользователя»): добавить, сменить тип и пароль, удалить с
//! вопросом о файлах.
//!
//! Само изменение делает `user::accounts` отдельной задачей — после окна
//! контроля учётных записей (`uac::ask_local`). Окно отвечает за своим
//! щелчком, а страница узнаёт об этом тактом ([`SettingsView::people_tick`]).

use alloc::format;
use alloc::string::String;

use mini_ui::iconset::Fi;
use mini_ui::paint::Weight;

use crate::kprintln;
use crate::ui::uac;
use crate::user::accounts::{self, Entry, Job};

use super::kit::{Ctl, Pass, row};
use super::signin::{Form, SignDeed};
use super::{Deed, Report, SettingsView};

/// Что сделать, когда человек ответит «Продолжить».
pub(super) enum Await {
    Account(Job),
    /// Изменение для всего компьютера, которое нажала обычная запись.
    Deed(Deed),
}

/// Меняет ли действие компьютер для всех (тогда обычной учётной записи нужен
/// администратор) — и что это, для окна подтверждения.
pub(super) fn system_wide(deed: &Deed, form: Option<Form>) -> Option<&'static str> {
    Some(match deed {
        Deed::Remote(_) => "удалённый доступ к этому компьютеру",
        Deed::Share(..) => "общий доступ в сети",
        Deed::RtcLocal(_) | Deed::Timezone(_) => "дата и время",
        Deed::BootLog(_) => "экран загрузки",
        Deed::InstallUpdate => "установка обновления системы",
        Deed::DriverOffer(_) => "установка драйвера",
        Deed::CompGet(_) | Deed::CompRemove(_) => "загружаемые программы",
        Deed::Sign(SignDeed::Diagnostics(_)) => "отправка диагностических данных",
        Deed::Sign(SignDeed::Apply) if form == Some(Form::Host) => "имя компьютера",
        _ => return None,
    })
}

impl SettingsView {
    /// Группа «Другие пользователи».
    pub(super) fn people(&self, pass: &mut Pass, x: i32, y: i32, w: u32) {
        let me = super::pages::session_name();
        let mut y = pass.group(x, y, w, "Другие пользователи");
        for (index, entry) in accounts::list().into_iter().enumerate().filter(|(_, entry)| entry.name != me) {
            let open = self.net.person.as_deref() == Some(entry.name.as_str());
            let shown = crate::user::signin::display_name_of(&entry.name);
            let kind = accounts::kind_title(entry.admin);
            let desc = if shown == entry.name { String::from(kind) } else { format!("{} · {kind}", entry.name) };
            y = row(pass, x, y, w, Some(Fi::User), &shown, &desc, Ctl::Fold("", open), Some(Deed::Sign(SignDeed::Person(index as u8))));
            if open {
                y = self.person_rows(pass, x, y, w, &entry);
            }
        }
        let adding = self.net.sign == Some(Form::AddUser);
        y = row(
            pass,
            x,
            y,
            w,
            Some(Fi::Plus),
            "Добавить пользователя",
            "Своё имя, пароль, рабочий стол и папка, закрытая от других",
            Ctl::Button("Добавить", if adding { Weight::Normal } else { Weight::Primary }),
            Some(Deed::Sign(SignDeed::Open(Form::AddUser))),
        );
        if adding {
            y = self.form_rows(pass, x, y, w, Form::AddUser);
        }
        pass.note(x, y + pass.ctx.px(4) as i32, w, "Стандартная учётная запись меняет только своё; для изменений компьютера система спросит пароль администратора.");
    }

    fn person_rows(&self, pass: &mut Pass, x: i32, y: i32, w: u32, entry: &Entry) -> i32 {
        let kinds = [("Стандартная", Deed::Sign(SignDeed::Kind(false)), !entry.admin), ("Администратор", Deed::Sign(SignDeed::Kind(true)), entry.admin)];
        let mut y = super::pages::seg_row(pass, x, y, w, Fi::ShieldCheck, "Тип учётной записи", "Администратор может менять весь компьютер", &kinds);
        y = row(pass, x, y, w, Some(Fi::Lock), "Пароль", "Задать новый; ПИН-код пользователь создаст заново", Ctl::Button("Сменить", Weight::Normal), Some(Deed::Sign(SignDeed::Open(Form::UserPassword))));
        if self.net.sign == Some(Form::UserPassword) {
            y = self.form_rows(pass, x, y, w, Form::UserPassword);
        }
        y = row(pass, x, y, w, Some(Fi::Trash), "Удалить пользователя", "Что сделать с его файлами, система спросит", Ctl::Button("Удалить", Weight::Normal), Some(Deed::Sign(SignDeed::Open(Form::RemoveUser))));
        if self.net.sign == Some(Form::RemoveUser) {
            let keep = format!("Перейдут в вашу домашнюю папку, в «Файлы {}»", entry.name);
            y = row(pass, x, y, w, Some(Fi::Folder), "Оставить файлы", &keep, Ctl::Button("Удалить, оставив файлы", Weight::Primary), Some(Deed::Sign(SignDeed::Remove(false))));
            y = row(pass, x, y, w, Some(Fi::Warning), "Удалить и файлы", "Документы, загрузки и настройки пользователя пропадут навсегда", Ctl::Button("Удалить вместе с файлами", Weight::Danger), Some(Deed::Sign(SignDeed::Remove(true))));
            y = row(pass, x, y, w, None, "Не удалять", "", Ctl::Button("Отмена", Weight::Normal), Some(Deed::Sign(SignDeed::Close)));
        }
        y
    }

    /// Тип нового пользователя в его форме.
    pub(super) fn role_row(&self, pass: &mut Pass, x: i32, y: i32, w: u32) -> i32 {
        let admin = self.net.user_admin;
        let kinds = [("Стандартная", Deed::Sign(SignDeed::Role(false)), !admin), ("Администратор", Deed::Sign(SignDeed::Role(true)), admin)];
        super::pages::seg_row(pass, x, y, w, Fi::ShieldCheck, "Тип учётной записи", "Администратор может менять весь компьютер", &kinds)
    }

    /// Строка пользователя, его тип, удаление.
    pub(super) fn person(&mut self, deed: SignDeed) {
        match deed {
            SignDeed::Person(index) => {
                let name = accounts::list().get(usize::from(index)).map(|entry| entry.name.clone());
                self.clear_form();
                self.net.person = if self.net.person == name { None } else { name };
                self.report = None;
                kprintln!("  settings    : user '{}' {}", self.net.person.as_deref().unwrap_or("-"), if self.net.person.is_some() { "opened" } else { "folded" });
                if self.net.person.is_some() {
                    self.lift(&Deed::Sign(deed));
                } else {
                    self.settle();
                }
            }
            SignDeed::Role(admin) => self.net.user_admin = admin,
            SignDeed::Kind(admin) => {
                let Some(name) = self.net.person.clone() else { return };
                if accounts::info(&name).admin != admin {
                    self.ask_account(Job::Type { name, admin });
                }
            }
            SignDeed::Remove(files) => {
                let Some(name) = self.net.person.clone() else { return };
                self.ask_account(Job::Remove { name, files });
            }
            _ => {}
        }
    }

    /// «Добавить» и «Сохранить» форм этой страницы.
    pub(super) fn apply_person(&mut self) {
        let password = self.net.sign_new.clone();
        let form = self.net.sign;
        let problem = match form {
            Some(Form::AddUser) => accounts::name_problem(&self.net.user),
            _ => None,
        }
        .or_else(|| accounts::password_problem(&password))
        .or_else(|| (password != self.net.sign_repeat).then(|| String::from("Пароли не совпадают")));
        if let Some(problem) = problem {
            kprintln!("  settings    : form '{}' refused: {problem}", form.map_or("", Form::tag));
            self.report = Some(Report::bad(problem));
            return;
        }
        let job = match (form, self.net.person.clone()) {
            (Some(Form::AddUser), _) => Job::Create { name: self.net.user.clone(), password, admin: self.net.user_admin },
            (Some(Form::UserPassword), Some(name)) => Job::Password { name, password },
            _ => return,
        };
        self.ask_account(job);
    }

    fn ask_account(&mut self, job: Job) {
        let command = job.command();
        self.ask(&command, Await::Account(job));
    }

    /// Спросить подтверждение; ответ разбирает [`Self::people_tick`].
    pub(super) fn ask(&mut self, command: &str, what: Await) {
        self.report = match uac::ask_local(command) {
            Ok(()) => {
                self.awaiting = Some(what);
                None
            }
            Err(err) => Some(Report::bad(err)),
        };
    }

    /// Строк на странице стало меньше: фокус и прокрутка — в её пределах.
    pub(super) fn settle(&mut self) {
        let layout = self.layout();
        self.action = self.action.min(layout.order.len().saturating_sub(1));
        self.clamp_scroll(&layout);
    }

    /// Такт окна: ответ человека и конец начатого изменения. `true` — страницу
    /// пора перерисовать.
    pub(super) fn people_tick(&mut self) -> bool {
        if self.awaiting.is_some() {
            if let Some(yes) = uac::take_local() {
                match self.awaiting.take() {
                    _ if !yes => self.report = Some(Report::bad(String::from("Отменено, ничего не изменилось"))),
                    Some(Await::Account(job)) => {
                        self.report = Some(match accounts::start(job) {
                            Ok(()) => Report::ok(String::from("Выполняется…")),
                            Err(err) => Report::bad(err),
                        });
                    }
                    Some(Await::Deed(deed)) => self.perform_now(deed),
                    None => {}
                }
                return true;
            }
        }
        let Some(result) = accounts::take_result() else { return false };
        self.report = Some(match result {
            Ok(text) => {
                self.clear_form();
                let gone = self.net.person.as_ref().is_some_and(|name| !accounts::list().iter().any(|entry| entry.name == *name));
                if gone {
                    self.net.person = None;
                }
                self.settle();
                Report::ok(text)
            }
            Err(text) => Report::bad(text),
        });
        true
    }
}
