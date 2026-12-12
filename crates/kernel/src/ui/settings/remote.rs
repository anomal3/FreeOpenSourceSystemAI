//! «Удалённый рабочий стол» (29.11): Параметры → Система, как в Windows 11.
//!
//! The page writes `/etc/rdp.cfg`, the service `/bin/rdpd` reads it every
//! second: `enabled=1` opens the port, `nla=0` lets clients in without
//! Network Level Authentication, `port=` moves it, `users=a,b` narrows who
//! may connect (empty — every account with a password).
//!
//! 12.12: `lock=1` (the default) — «Блокировать этот компьютер во время
//! удалённого сеанса», as Windows does: while a client works on its own
//! session screen, the physical monitors show the lock screen with who is
//! connected, the computer's keyboard and mouse reach only that lock screen
//! (`input::set_console_held`, `ui::compositor::remote`); a sign-in there
//! ends the session, a disconnected session leaves the computer locked.
//! `lock=0` — as before: «Удалённый сеанс» on the monitors and the local
//! input goes to the desktop too.

use alloc::format;
use alloc::string::String;

use mini_ui::iconset::Fi;
use mini_ui::paint::Weight;

use super::Deed;
use super::kit::{Ctl, Pass, row};

/// The file of the service.
const FILE: &str = "rdp.cfg";

/// Settings as the page shows them.
pub struct RemoteConfig {
    pub enabled: bool,
    pub nla: bool,
    pub port: u16,
    pub users: String,
    /// 12.12: lock the computer during a remote session (`lock=`, default 1).
    pub lock: bool,
}

#[must_use]
pub fn config() -> RemoteConfig {
    let mut config = RemoteConfig { enabled: false, nla: true, port: 3389, users: String::new(), lock: true };
    let Some((bytes, _)) = crate::config::read(FILE, 4096) else { return config };
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("enabled=") {
            config.enabled = matches!(v, "1" | "yes" | "on");
        } else if let Some(v) = line.strip_prefix("nla=") {
            config.nla = v != "0";
        } else if let Some(v) = line.strip_prefix("port=") {
            config.port = v.parse().ok().filter(|&p| p > 0).unwrap_or(3389);
        } else if let Some(v) = line.strip_prefix("users=") {
            config.users = String::from(v);
        } else if let Some(v) = line.strip_prefix("lock=") {
            config.lock = !matches!(v, "0" | "no" | "off");
        }
    }
    config
}

/// Store the settings (the service picks them up within a second).
/// 12.12: keys the page does not show (`follow=`, `trace=`) stay as they are.
pub fn store(config: &RemoteConfig) -> Result<(), crate::vfs::VfsError> {
    let old = crate::config::read(FILE, 4096).map(|(bytes, _)| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
    let mut text = if old.trim().is_empty() { String::from("# Удалённый рабочий стол (RDP), /bin/rdpd. Пишет «Параметры».\n") } else { old };
    for (key, value) in [
        ("enabled", format!("{}", u8::from(config.enabled))),
        ("nla", format!("{}", u8::from(config.nla))),
        ("port", format!("{}", config.port)),
        ("users", config.users.clone()),
        ("lock", format!("{}", u8::from(config.lock))),
    ] {
        text = crate::config::replace_key(&text, key, &value);
    }
    crate::config::write(FILE, &text)
}

/// What the page's buttons do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RemoteDeed {
    Enable(bool),
    Nla(bool),
    /// 12.12: «Блокировать этот компьютер во время удалённого сеанса».
    Lock(bool),
}

/// Apply a deed; the line for the report.
pub fn apply(deed: RemoteDeed) -> Result<&'static str, String> {
    let mut config = config();
    let text = match deed {
        RemoteDeed::Enable(on) => {
            config.enabled = on;
            if on { "удалённый рабочий стол включён: порт открыт для mstsc" } else { "удалённый рабочий стол выключен, порт закрыт" }
        }
        RemoteDeed::Nla(on) => {
            config.nla = on;
            if on { "подключение только с проверкой подлинности на уровне сети (NLA)" } else { "NLA не требуется: пароль проверяется после TLS" }
        }
        RemoteDeed::Lock(on) => {
            config.lock = on;
            if on {
                "во время удалённого сеанса компьютер будет заблокирован"
            } else {
                "во время удалённого сеанса экран и ввод этого компьютера остаются доступны"
            }
        }
    };
    store(&config).map_err(|err| format!("не удалось сохранить /etc/{FILE}: {err}"))?;
    crate::kprintln!("  settings    : remote desktop enabled={} nla={} lock={}", config.enabled, config.nla, config.lock);
    Ok(text)
}

pub(super) fn page(pass: &mut Pass, x: i32, y: i32, w: u32) {
    let config = config();
    let mut y = row(
        pass,
        x,
        y,
        w,
        Some(Fi::Monitor),
        "Удалённый рабочий стол",
        "Подключаться к этому компьютеру с другого клиентом RDP (mstsc)",
        Ctl::Toggle(config.enabled),
        Some(Deed::Remote(RemoteDeed::Enable(!config.enabled))),
    );
    // 12.12: next to the switch, only while it is on (as Windows asks).
    if config.enabled {
        y = row(
            pass,
            x,
            y,
            w,
            Some(Fi::Lock),
            "Блокировать этот компьютер во время удалённого сеанса",
            "Рекомендуется. Пока подключены удалённо, экран здесь заблокирован",
            Ctl::Toggle(config.lock),
            Some(Deed::Remote(RemoteDeed::Lock(!config.lock))),
        );
        y = pass.note(x, y, w, "Клавиатура и мышь этого компьютера служат только для входа: никто не сможет действовать здесь от вашего имени.");
        y = pass.note(x, y, w, "Вход на этом компьютере завершает удалённый сеанс; после отключения компьютер остаётся заблокированным.");
    }
    y = row(
        pass,
        x,
        y,
        w,
        Some(Fi::ShieldCheck),
        "Требовать проверку подлинности на уровне сети",
        "NLA (CredSSP, NTLMv2) — пароль проверяется до показа экрана",
        Ctl::Toggle(config.nla),
        Some(Deed::Remote(RemoteDeed::Nla(!config.nla))),
    );
    let port = format!("{}", config.port);
    y = row(pass, x, y, w, Some(Fi::Server), "Порт удалённого рабочего стола", "TCP; брандмауэра нет — порт открыт, только пока включено", Ctl::Mono(&port), None);
    y = pass.group(x, y, w, "Как подключиться");
    let address = crate::net::status()
        .filter(|status| !status.address.is_unspecified())
        .map_or_else(|| String::from("адрес ещё не получен"), |status| format!("{}", status.address));
    let target = if config.port == 3389 { address.clone() } else { format!("{address}:{}", config.port) };
    y = row(pass, x, y, w, Some(Fi::Globe), "Имя этого компьютера в mstsc", "Win+R → mstsc → это имя, затем имя и пароль учётной записи", Ctl::Mono(&target), None);
    let who = if config.users.is_empty() { String::from("Все учётные записи с паролем (root — никогда)") } else { config.users.replace(',', ", ") };
    y = row(pass, x, y, w, Some(Fi::User), "Кто может подключаться", &who, Ctl::Button("Учётные записи", Weight::Normal), Some(Deed::Open(super::Section::Accounts)));
    y = pass.group(x, y, w, "Сейчас");
    let now = crate::ui::capture::remote_client().map_or_else(|| String::from("Никто не подключён"), |who| format!("Подключён: {who}"));
    let how = if config.lock {
        "Сеанс один; на время сеанса этот компьютер заблокирован, вход здесь завершает сеанс"
    } else {
        "Сеанс один; экран и ввод здесь остаются доступны, о подключении скажет уведомление"
    };
    y = row(pass, x, y, w, Some(Fi::Info), &now, how, Ctl::Value(""), None);
    let ntlm = crate::config::exists("rdp-ntlm").is_some();
    pass.note(
        x,
        y,
        w,
        if ntlm {
            "Хеши NT для NLA лежат в /etc/rdp-ntlm (только root) — как SAM в Windows."
        } else {
            "Хеш NT для NLA появится после первого входа паролем; до того вход идёт по TLS с паролем."
        },
    );
}
