//! Confirmation of an administrator action, as Windows UAC (04.12, Roman:
//! «на правах где нужны права ROOT подставлять типа UAC окошко»). The network
//! adapter (`netcfg` changes, see ROADMAP) and, since 14.12, an update of the
//! system from a file (`update-file`, a double click in «Файлы»).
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
    if GRANT.lock().is_some_and(|(who, until)| who == program && now < until) {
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
                    *GRANT.lock() = Some((program, now + GRANT_MS));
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

/// What the card says the command does.
fn describe(command: &str) -> String {
    if let Some(path) = command.strip_prefix("update-file ").and_then(crate::shell::update_file_path) {
        return match update_version(path) {
            Some(version) => alloc::format!("Установить обновление FossAi {version}?"),
            None => String::from("Установить обновление FossAi из файла?"),
        };
    }
    let mut words = command.split_whitespace().skip(1);
    String::from(match words.next().unwrap_or("") {
        "enable" | "on" => "Включить сетевой адаптер",
        "disable" | "off" => "Отключить сетевой адаптер",
        "ipv4" => "Изменить IP-адрес сетевого адаптера",
        "dns" => "Изменить DNS-серверы",
        "rename" => "Переименовать сетевой адаптер",
        "renew" => "Запросить новый адрес у сервера DHCP",
        _ => "Изменить параметры сети",
    })
}

/// The version named by the manifest of a system update file (the signature
/// is the kernel's to check later; this only names it on the card).
pub fn update_version(path: &str) -> Option<String> {
    let (head, _) = crate::fs::read(path, fpk::HEADER_SIZE)?.ok()?;
    let header = fpk::Header::parse(&head).ok()?;
    if header.kind != fpk::Kind::System || header.manifest_len > 64 * 1024 {
        return None;
    }
    let (bytes, _) = crate::fs::read(path, fpk::HEADER_SIZE + header.manifest_len as usize)?.ok()?;
    let manifest = fpk::Manifest::parse(&header, bytes.get(fpk::HEADER_SIZE..)?).ok()?;
    manifest.version().ok().map(String::from)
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
    /// What the command does, in words (read once: an update names its
    /// version from the file).
    what: String,
    password: bool,
    typed: String,
    wrong: Option<String>,
    /// The dimmed desktop under the card.
    under: Surface,
    yes: Rect,
    no: Rect,
    logged: bool,
}

impl Prompt {
    /// `under` — a picture of the primary monitor; it is dimmed here.
    #[must_use]
    pub fn new(command: String, mut under: Surface) -> Self {
        let bounds = under.bounds();
        draw::blend_rect(&mut under, bounds, Color::rgb(0, 0, 0), 150);
        let password = crate::user::session::verify_password("").is_some_and(|empty_fits| !empty_fits);
        let what = describe(&command);
        Self { what, password, typed: String::new(), wrong: None, under, yes: Rect::EMPTY, no: Rect::EMPTY, logged: false }
    }

    fn submit(&mut self) -> Outcome {
        use crate::user::signin;
        if self.password {
            if let Err(seconds) = signin::attempt_allowed() {
                self.typed.clear();
                self.wrong = Some(alloc::format!("Слишком много попыток. Повторите через {seconds} с."));
                return Outcome::Redraw;
            }
            let fits = crate::user::session::verify_password(&self.typed) == Some(true);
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
        let mut put = |s: &mut Surface, role: Role, area: Rect, text: &str, color: Color| {
            paint::text_clipped(on, s, role, area.x, paint::baseline(on, role, area), area.w, text, color);
        };
        put(s, Role::Caption, line(16, 20), "Контроль учётных записей", p.ink4);
        put(s, Role::Heading, line(40, 34), "Разрешить это действие?", p.ink);
        put(s, Role::Body, line(86, 24), &self.what, p.ink);
        put(s, Role::Caption, line(112, 20), "Нужны права администратора.", p.ink4);
        if self.password {
            let field = line(146, 38);
            draw::rounded(s, field, px(theme::R_ROW), fill, 255);
            draw::rounded_stroke(s, field, px(theme::R_ROW), if self.wrong.is_some() { p.bad } else { p.acc }, 255);
            if self.typed.is_empty() {
                let hint = Rect::new(field.x + px(12) as i32, field.y, field.w.saturating_sub(px(24)), field.h);
                put(s, Role::Body, hint, "Пароль учётной записи", p.ink4);
            } else {
                for index in 0..self.typed.chars().count().min(32) as i32 {
                    draw::circle(s, field.x + px(18) as i32 + index * px(12) as i32, field.y + field.h as i32 / 2, px(3), p.ink, 255);
                }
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
            crate::kprintln!("  uac         : asks «{}»", self.what);
        }
    }
}
