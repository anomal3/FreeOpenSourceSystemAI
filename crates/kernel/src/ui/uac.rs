//! Confirmation of an administrator action, as Windows UAC (04.12, Roman:
//! «на правах где нужны права ROOT подставлять типа UAC окошко»). Only the
//! network adapter for now (`netcfg` changes, see ROADMAP).
//!
//! # The flow
//!
//! A program that is not root runs a change through `SYS_KERNEL_COMMAND`. The
//! kernel asks [`gate`]: the first call leaves a request and answers
//! [`Verdict::Wait`] (the program gets `ERR_AGAIN` and asks again). The desktop
//! picks the request up ([`wanted`]), dims the screen and shows the card:
//! the password of the session's account if it has one, otherwise only
//! «Продолжить». The answer comes back through [`answer`]; an approval lets
//! that program change the adapter for [`GRANT_MS`] without asking again.
//!
//! Only the keyboard and the pointer of the desktop reach the card: programs
//! cannot inject input, and the serial line stays the shell's.

use alloc::string::String;

use mini_ui::paint::{self, Ctx, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Surface, draw, theme};

use crate::input::KeyCode;
use crate::sync::SpinLock;

/// How long an approval covers further changes of the same program.
const GRANT_MS: u64 = 60_000;
/// A request nobody has asked about for this long is dropped (the program
/// is gone).
const STALE_MS: u64 = 3_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Approved,
    Denied,
}

struct Ask {
    program: u32,
    command: String,
    state: State,
    seen_ms: u64,
}

static ASK: SpinLock<Option<Ask>> = SpinLock::new(None);
/// `(program, until)`.
static GRANT: SpinLock<Option<(u32, u64)>> = SpinLock::new(None);

/// What the system call does with the command.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Run,
    Wait,
    Refused,
}

/// May `program` run `command` now.
pub fn gate(program: u32, command: &str) -> Verdict {
    let now = crate::time::uptime_ms();
    // Каждое изменение дисков спрашивается отдельно (21.12): согласие на
    // «расширить» не разрешает «удалить» следом.
    let each_time = command.starts_with("diskpart ");
    if !each_time && GRANT.lock().is_some_and(|(who, until)| who == program && now < until) {
        return Verdict::Run;
    }
    let mut ask = ASK.lock();
    if ask.as_ref().is_some_and(|ask| now.saturating_sub(ask.seen_ms) > STALE_MS) {
        *ask = None;
    }
    match ask.as_mut() {
        Some(pending) if pending.program == program => {
            pending.seen_ms = now;
            match pending.state {
                State::Pending => Verdict::Wait,
                State::Approved => {
                    *ask = None;
                    if !each_time {
                        *GRANT.lock() = Some((program, now + GRANT_MS));
                    }
                    Verdict::Run
                }
                State::Denied => {
                    *ask = None;
                    Verdict::Refused
                }
            }
        }
        // Another program's question is on the screen.
        Some(_) => Verdict::Wait,
        None => {
            crate::kprintln!("  uac         : confirmation asked for '{command}'");
            *ask = Some(Ask { program, command: String::from(command), state: State::Pending, seen_ms: now });
            Verdict::Wait
        }
    }
}

/// «Параметры» themselves ask (23.12: accounts, and what a standard account
/// may not change alone): there is no program behind the question.
const LOCAL: u32 = u32::MAX;

/// Put the question of the desktop itself on the screen; the answer is
/// [`take_local`]. `Err` - another question waits for the person.
pub fn ask_local(command: &str) -> Result<(), String> {
    let now = crate::time::uptime_ms();
    let mut ask = ASK.lock();
    if ask.as_ref().is_some_and(|ask| ask.program != LOCAL && ask.state == State::Pending && now.saturating_sub(ask.seen_ms) <= STALE_MS) {
        return Err(String::from("Сначала ответьте на предыдущий вопрос"));
    }
    crate::kprintln!("  uac         : confirmation asked for '{command}'");
    *ask = Some(Ask { program: LOCAL, command: String::from(command), state: State::Pending, seen_ms: u64::MAX });
    Ok(())
}

/// The answer to [`ask_local`], once.
pub fn take_local() -> Option<bool> {
    let mut ask = ASK.lock();
    let state = ask.as_ref().filter(|ask| ask.program == LOCAL && ask.state != State::Pending)?.state;
    *ask = None;
    Some(state == State::Approved)
}

/// Is the typed password one of an administrator (23.12: a standard account
/// confirms with an administrator's password, as in Windows). The live
/// system and a session without accounts - as before.
fn fits(typed: &str) -> bool {
    let me = crate::user::session::with_name(|name| String::from(name));
    let admins = crate::user::accounts::admins();
    if me.is_empty() || admins.is_empty() {
        return crate::user::session::verify_password(typed) == Some(true);
    }
    admins.iter().any(|name| crate::user::session::verify_password_of(name, typed) == Some(true))
}

/// Must a password be typed at all.
fn password_needed() -> bool {
    let me = crate::user::session::with_name(|name| String::from(name));
    if me.is_empty() {
        return crate::user::session::verify_password("").is_some_and(|empty_fits| !empty_fits);
    }
    let session = crate::user::session::verify_password("");
    if crate::user::accounts::session_is_admin() { session.is_some_and(|empty_fits| !empty_fits) } else { true }
}

/// The command waiting for an answer, if a live program waits for it.
#[must_use]
pub fn wanted() -> Option<String> {
    let now = crate::time::uptime_ms();
    let ask = ASK.lock();
    ask.as_ref()
        .filter(|ask| ask.state == State::Pending && now.saturating_sub(ask.seen_ms) <= STALE_MS)
        .map(|ask| ask.command.clone())
}

/// The person's answer.
fn answer(yes: bool) {
    if let Some(ask) = ASK.lock().as_mut() {
        ask.state = if yes { State::Approved } else { State::Denied };
        crate::kprintln!("  uac         : {}", if yes { "confirmed" } else { "cancelled" });
    }
}

/// `elevate /bin/appwiz --system /tmp/appwiz-<N>.job` (21.12, «Программы и
/// компоненты»): run the helper of the window as root once the person said
/// yes - it removes a package and the traces in system folders. Always asked
/// (as `devmode on`), and nothing but this one program line is accepted.
#[must_use]
pub fn is_elevate(command: &str) -> bool {
    command.split_whitespace().next() == Some("elevate")
}

/// The program line `elevate` runs, if it is one of the allowed: the helper
/// of «Программы и компоненты» or (22.12) of «Редактор реестра»
/// (`/bin/regedit --system /tmp/regedit-<N>.job` - writes the system scope).
fn elevate_line(argument: &str) -> Option<&str> {
    let line = argument.trim();
    let job = line
        .strip_prefix("/bin/appwiz --system /tmp/appwiz-")
        .or_else(|| line.strip_prefix("/bin/regedit --system /tmp/regedit-"))?
        .strip_suffix(".job")?;
    (!job.is_empty() && job.len() <= 12 && job.bytes().all(|b| b.is_ascii_digit())).then_some(line)
}

/// `elevate <line>` of the shell: start the line as root (the card was
/// already answered, `user::syscall`).
pub fn elevate(argument: &str) -> String {
    let Some(line) = elevate_line(argument) else {
        return String::from("elevate: FAILED only '/bin/appwiz|regedit --system /tmp/<program>-<N>.job' is allowed");
    };
    match crate::user::spawn(line, crate::vfs::perm::Credentials::ROOT) {
        Ok(id) => {
            crate::kprintln!("  uac         : '{line}' started as root, task {id}");
            alloc::format!("elevate: started as {id}")
        }
        Err(err) => alloc::format!("elevate: FAILED {err}"),
    }
}

/// What the card says the command does.
fn describe(command: &str) -> alloc::borrow::Cow<'static, str> {
    if is_elevate(command) {
        if command.contains("/bin/regedit ") {
            return alloc::borrow::Cow::Borrowed("«Редактор реестра»: изменить системные параметры (HKEY_LOCAL_MACHINE, /etc/registry)");
        }
        return alloc::borrow::Cow::Borrowed("«Программы и компоненты»: удалить программу или её следы в системных папках и реестре");
    }
    // 21.12: the DDK's driver developer mode and «send the driver».
    if let Some(text) = crate::devmode::describe(command) {
        return alloc::borrow::Cow::Owned(text);
    }
    // 21.12: «Управление дисками» — что станет с диском.
    if let Some(text) = crate::diskmgr::describe(command) {
        return alloc::borrow::Cow::Owned(text);
    }
    // 23.12: accounts, and a system-wide change of «Параметры».
    if let Some(text) = crate::user::accounts::describe(command) {
        return alloc::borrow::Cow::Owned(text);
    }
    if let Some(what) = command.strip_prefix("settings ") {
        return alloc::borrow::Cow::Owned(alloc::format!("Изменить параметры компьютера: {what}"));
    }
    // 23.12: «Сетевой фильтр» — что станет с правилами.
    if let Some(text) = crate::net::filter::describe(command) {
        return alloc::borrow::Cow::Owned(text);
    }
    alloc::borrow::Cow::Borrowed(describe_network(command))
}

fn describe_network(command: &str) -> &'static str {
    let mut words = command.split_whitespace().skip(1);
    match words.next().unwrap_or("") {
        "enable" | "on" => "Включить сетевой адаптер",
        "disable" | "off" => "Отключить сетевой адаптер",
        "ipv4" => "Изменить IP-адрес сетевого адаптера",
        "dns" => "Изменить DNS-серверы",
        "rename" => "Переименовать сетевой адаптер",
        "renew" => "Запросить новый адрес у сервера DHCP",
        _ => "Изменить параметры сети",
    }
}

/// Outcome of a key or a click on the card.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Redraw,
    Close,
    Nothing,
}

/// The card on the dimmed desktop.
pub struct Prompt {
    command: String,
    password: bool,
    typed: String,
    wrong: Option<String>,
    /// The dimmed desktop under the card.
    under: Surface,
    yes: Rect,
    no: Rect,
    logged: bool,
    /// What the command does, worked out once (21.12: the disk manager
    /// reads the disk for «было → станет», not on every frame).
    summary: String,
    /// Whose password is asked (23.12).
    placeholder: String,
}

impl Prompt {
    /// `under` — a picture of the primary monitor; it is dimmed here.
    #[must_use]
    pub fn new(command: String, mut under: Surface) -> Self {
        let bounds = under.bounds();
        draw::blend_rect(&mut under, bounds, Color::rgb(0, 0, 0), 150);
        let password = password_needed();
        let summary = String::from(describe(&command));
        let placeholder = match crate::user::accounts::admins().first() {
            Some(admin) if !crate::user::accounts::session_is_admin() => alloc::format!("Пароль администратора ({admin})"),
            _ => String::from("Пароль учётной записи"),
        };
        Self { placeholder, command, password, typed: String::new(), wrong: None, under, yes: Rect::EMPTY, no: Rect::EMPTY, logged: false, summary }
    }

    fn submit(&mut self) -> Outcome {
        use crate::user::signin;
        if self.password {
            if let Err(seconds) = signin::attempt_allowed() {
                self.typed.clear();
                self.wrong = Some(alloc::format!("Слишком много попыток. Повторите через {seconds} с."));
                return Outcome::Redraw;
            }
            let fits = fits(&self.typed);
            self.typed.clear();
            if !fits {
                let _ = signin::record_failure();
                crate::kprintln!("  uac         : wrong password");
                self.wrong = Some(String::from("Неверный пароль. Попробуйте ещё раз."));
                return Outcome::Redraw;
            }
            signin::record_success();
        }
        answer(true);
        Outcome::Close
    }

    pub fn key(&mut self, code: KeyCode, ch: Option<char>) -> Outcome {
        match code {
            KeyCode::Escape => {
                answer(false);
                Outcome::Close
            }
            KeyCode::Enter | KeyCode::KeypadEnter => self.submit(),
            KeyCode::Backspace => {
                self.typed.pop();
                Outcome::Redraw
            }
            _ => match ch.filter(|ch| !ch.is_control()) {
                Some(ch) if self.password && self.typed.chars().count() < 64 => {
                    self.typed.push(ch);
                    self.wrong = None;
                    Outcome::Redraw
                }
                _ => Outcome::Nothing,
            },
        }
    }

    /// A click in the picture's own coordinates.
    pub fn click(&mut self, x: i32, y: i32) -> Outcome {
        if self.yes.contains(x, y) {
            return self.submit();
        }
        if self.no.contains(x, y) {
            answer(false);
            return Outcome::Close;
        }
        Outcome::Nothing
    }

    /// Draw the dimmed desktop and the card into `s` (the primary monitor).
    pub fn draw(&mut self, s: &mut Surface, scale: mini_ui::Scale) {
        let bounds = s.bounds();
        s.blit_from(&self.under, (0, 0), bounds);
        let ctx = Ctx::scaled(scale);
        let p = ctx.palette;
        let px = |value: u32| value * scale;
        let (w, h) = (px(460).min(bounds.w), px(if self.password { 300 } else { 230 }));
        let card = Rect::new((bounds.w as i32 - w as i32) / 2, (bounds.h as i32 - h as i32) / 2, w, h);
        let fill = ctx.flat(p.win);
        draw::rounded(s, card, px(theme::R_ROW), fill, 255);
        draw::rounded_stroke(s, card, px(theme::R_ROW), p.acc, 255);
        let on = ctx.on(fill);
        let x = card.x + px(24) as i32;
        let inner = w.saturating_sub(px(48));
        let line = |y: u32, height: u32| Rect::new(x, card.y + px(y) as i32, inner, px(height));
        let put = |s: &mut Surface, role: Role, area: Rect, text: &str, color: Color| {
            paint::text_clipped(on, s, role, area.x, paint::baseline(on, role, area), area.w, text, color);
        };
        put(s, Role::Caption, line(16, 20), "Контроль учётных записей", p.ink4);
        put(s, Role::Heading, line(40, 34), "Разрешить это действие?", p.ink);
        // «Что: подробности» — двумя строками (21.12, диски: было → станет).
        match self.summary.split_once(": ") {
            Some((what, detail)) if ["diskpart ", "netfw ", "account ", "settings "].iter().any(|verb| self.command.starts_with(verb)) => {
                put(s, Role::Body, line(86, 24), what, p.ink);
                put(s, Role::Caption, line(110, 22), detail, p.ink2);
            }
            _ => {
                put(s, Role::Body, line(86, 24), &self.summary, p.ink);
                put(s, Role::Caption, line(112, 20), "Нужны права администратора.", p.ink4);
            }
        }
        if self.password {
            let field = line(146, 38);
            draw::rounded(s, field, px(theme::R_ROW), fill, 255);
            draw::rounded_stroke(s, field, px(theme::R_ROW), if self.wrong.is_some() { p.bad } else { p.acc }, 255);
            if self.typed.is_empty() {
                let hint = Rect::new(field.x + px(16) as i32, field.y, field.w.saturating_sub(px(28)), field.h);
                put(s, Role::Body, hint, &self.placeholder, p.ink4);
                mini_ui::caret::draw(s, Rect::new(field.x + px(12) as i32, field.y + px(9) as i32, px(1).max(2), field.h - px(18)), p.acc);
            } else {
                let count = self.typed.chars().count().min(32) as i32;
                for index in 0..count {
                    draw::circle(s, field.x + px(18) as i32 + index * px(12) as i32, field.y + field.h as i32 / 2, px(3), p.ink, 255);
                }
                let after = field.x + px(18) as i32 + (count - 1) * px(12) as i32 + px(7) as i32;
                mini_ui::caret::draw(s, Rect::new(after, field.y + px(9) as i32, px(1).max(2), field.h - px(18)), p.acc);
            }
            if let Some(wrong) = &self.wrong {
                put(s, Role::Caption, line(190, 20), wrong, p.bad_ink);
            }
        }
        let bw = (inner.saturating_sub(px(12))) / 2;
        let by = card.bottom() - px(24 + 36) as i32;
        self.yes = Rect::new(x, by, bw, px(36));
        self.no = Rect::new(x + (bw + px(12)) as i32, by, bw, px(36));
        paint::button(on, s, self.yes, Weight::Primary, "Продолжить", false);
        paint::button(on, s, self.no, Weight::Normal, "Отмена", false);
        if !self.logged {
            self.logged = true;
            for (name, rect) in [("yes", self.yes), ("no", self.no)] {
                crate::kprintln!("  uac         : uac spot {name} at {},{} {}x{}", rect.x, rect.y, rect.w, rect.h);
            }
            crate::kprintln!("  uac         : shown, {}", if self.password { "password asked" } else { "no password" });
        }
    }
}
