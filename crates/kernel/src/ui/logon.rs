//! Выход из профиля и вход другого пользователя (23.12).
//!
//! Сеанс у стола один. Выход просит окна закрыться (программа с
//! несохранённым спросит сама), снимает остальные программы человека и
//! оставляет экран входа со всеми пользователями машины. Вход другого —
//! права и имя сеанса, его домашняя папка, его вид стола
//! (`prefs::adopt_session`).
//!
//! На машине с одной учётной записью загрузка входит сама, как прежде; с
//! двумя и больше — показывает экран входа ([`boot`]).
//!
//! Работа — отдельной задачей: ждать конца программ под замком стола нельзя.

use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::kprintln;
use crate::sync::SpinLock;
use crate::user::{accounts, session};

/// Никто не вошёл: стол закрыт, открывает его только пароль.
static SIGNED_OUT: AtomicBool = AtomicBool::new(false);

/// Что делает задача: `None` — выход, имя — вход этого пользователя.
static ORDER: SpinLock<Option<Option<String>>> = SpinLock::new(None);

/// Сколько ждать закрытия окон при выходе (там мог появиться вопрос
/// «Сохранить?») и сколько — программам после просьбы о снятии.
const WINDOWS_MS: u64 = 20_000;
const GRACE_MS: u64 = 3_000;

fn me() -> String {
    session::with_name(|name| String::from(name))
}

/// Чей сеанс открыт под экраном блокировки. `None` — никто не вошёл.
#[must_use]
pub fn session_open() -> Option<String> {
    (!SIGNED_OUT.load(Ordering::Acquire)).then(me).filter(|name| !name.is_empty())
}

/// Можно ли выйти: у живой системы учётных записей нет.
#[must_use]
pub fn can_sign_out() -> bool {
    !me().is_empty()
}

/// Загрузка: пользователей несколько — кто входит, решает человек.
#[must_use]
pub fn boot() -> bool {
    let count = accounts::list().len();
    if count < 2 {
        return false;
    }
    SIGNED_OUT.store(true, Ordering::Release);
    kprintln!("  logon       : {count} accounts, sign-in screen");
    true
}

/// Пароль `name` верен. `true` — это тот, чей сеанс уже открыт (или прочитан
/// при загрузке): стол открывается сразу; `false` — сеанс меняет задача,
/// замок пока остаётся.
pub fn entered(name: &str) -> bool {
    if name == me() {
        if SIGNED_OUT.swap(false, Ordering::AcqRel) {
            accounts::note_last(name);
            kprintln!("  logon       : '{name}' signed in");
        }
        return true;
    }
    order(Some(String::from(name)));
    false
}

/// «Выйти» в меню пользователя.
pub fn sign_out() {
    order(None);
}

fn order(what: Option<String>) {
    {
        let mut slot = ORDER.lock();
        if slot.is_some() {
            return;
        }
        *slot = Some(what);
    }
    if let Err(err) = crate::sched::spawn_daemon("logon", task) {
        ORDER.lock().take();
        kprintln!("  logon       : task not started: {err:?}");
    }
}

fn task() {
    let Some(what) = ORDER.lock().clone() else { return };
    match what {
        None => leave(),
        Some(name) => enter(&name),
    }
    ORDER.lock().take();
}

/// Выход: окна закрываются на глазах у человека — вопрос «Сохранить?» он ещё
/// видит. Не закрылись — выход отменяется, терять чужую работу нельзя.
fn leave() {
    let name = me();
    kprintln!("  logon       : '{name}' signs out");
    let asked = super::close_all_programs();
    let started = crate::time::uptime_ms();
    while super::open_programs() > 0 {
        if crate::time::uptime_ms() - started > WINDOWS_MS {
            let left = super::open_programs();
            kprintln!("  logon       : sign-out cancelled, {left} of {asked} window(s) still open");
            super::appnote::post_program("Система", "Выход отменён", &format!("Не закрылись окна: {left}. Закройте их и выйдите ещё раз."));
            return;
        }
        crate::sched::sleep_ms(100);
    }
    SIGNED_OUT.store(true, Ordering::Release);
    super::show_sign_in();
    end_session();
    kprintln!("  logon       : '{name}' signed out");
}

/// Всё, что осталось от сеанса: программы, вкладки терминала, окна стола,
/// буфер обмена.
fn end_session() {
    let uid = session::credentials().uid;
    let ended = accounts::end_programs(uid, GRACE_MS);
    super::forget_session_windows();
    super::clipboard::forget();
    super::toast::clear_notes();
    crate::shell::forget_dirs();
    kprintln!("  logon       : {ended} program(s) of uid {uid} ended");
}

fn enter(name: &str) {
    let Some(entry) = accounts::list().into_iter().find(|entry| entry.name == name) else {
        // Запись удалили, пока набирали пароль.
        super::show_sign_in();
        return;
    };
    end_session();
    session::switch_to(&entry.name, entry.uid, entry.gid);
    accounts::note_last(name);
    super::prefs::adopt_session();
    SIGNED_OUT.store(false, Ordering::Release);
    super::finish_sign_in();
    kprintln!("  logon       : desktop of '{name}' is ready");
}
