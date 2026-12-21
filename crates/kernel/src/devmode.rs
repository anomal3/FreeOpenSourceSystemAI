//! Режим разработчика драйверов (21.12, DDK): машина доверяет ключу
//! разработчика, сделанному на ней самой (`ddk devmode on`), — только для
//! пакетов `ddk-*`, которые собирает `ddk run`.
//!
//! Включает его только человек за этим компьютером: команда ядра
//! `devmode on <ключ>` идёт через окно подтверждения (`ui::uac`, для всех,
//! root тоже — программа сама себе режим не включит), и ядро пишет
//! `/etc/ddk.cfg`:
//!
//! ```text
//!   devmode=1
//!   key=<64 hex, открытый ключ Ed25519>
//!   uid=<кто включил>
//!   since=<время>
//! ```
//!
//! Что режим даёт: `pkg` ставит пакет `ddk-*` с правом `devices`, если он
//! подписан этим ключом (ключа выпуска на машине нет); `drvd` запускает такие
//! пакеты раньше прочих; человек без root читает журнал ядра (`dmesg`) и
//! шлёт `ping` — так `ddk log`/`ddk test` видят свой драйвер. Выключение
//! (`devmode off`) с 21.12 тоже подтверждается окном: переключатель
//! «Параметры › Система › Для разработчиков» (`ui::settings`) запускает
//! тот же `ddk devmode on|off`, и человек должен видеть, что режим
//! меняется, в обе стороны.
//!
//! `consent <текст>` — второй вопрос человеку через то же окно: «отправить
//! драйвер разработчикам FossAi» (`ddk submit`).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const FILE: &str = "ddk.cfg";

/// Включён ли режим.
#[must_use]
pub fn enabled() -> bool {
    crate::config::read(FILE, 1024)
        .is_some_and(|(bytes, _)| String::from_utf8_lossy(&bytes).lines().any(|line| line.trim() == "devmode=1"))
}

/// Что записано в `/etc/ddk.cfg` - для «Параметров › Для разработчиков».
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Mode {
    pub on: bool,
    /// Открытый ключ разработчика, 64 hex.
    pub key: String,
    /// Кто включил.
    pub uid: Option<u32>,
    /// Когда включён (время Unix, 0 - неизвестно).
    pub since: u64,
}

/// Состояние режима одним чтением файла.
#[must_use]
pub fn mode() -> Mode {
    let text = crate::config::read(FILE, 1024).map(|(bytes, _)| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
    let value = |key: &str| text.lines().find_map(|line| line.trim().strip_prefix(key).and_then(|rest| rest.strip_prefix('='))).map(str::trim);
    Mode {
        on: value("devmode") == Some("1"),
        key: value("key").unwrap_or("").into(),
        uid: value("uid").and_then(|uid| uid.parse().ok()),
        since: value("since").and_then(|since| since.parse().ok()).unwrap_or(0),
    }
}

/// Команды, которые человек подтверждает окном (для всех, root тоже).
#[must_use]
pub fn needs_consent(command: &str) -> bool {
    let mut words = command.split_whitespace();
    match words.next() {
        Some("devmode") => matches!(words.next(), Some("on" | "off")),
        Some("consent") => true,
        _ => false,
    }
}

/// Что из закрытого для не-root открывает режим: журнал ядра и `ping`.
#[must_use]
pub fn opens(command: &str) -> bool {
    let first = command.split_whitespace().next().unwrap_or("");
    matches!(first, "dmesg" | "ping") && enabled()
        || matches!(command.trim(), "devmode" | "devmode status" | "devmode off")
}

/// Строка карточки подтверждения.
#[must_use]
pub fn describe(command: &str) -> Option<String> {
    let mut words = command.split_whitespace();
    match words.next() {
        Some("devmode") if words.next() == Some("off") => {
            Some(String::from("Выключить режим разработчика драйверов: пакеты ddk-* больше не ставятся и не запускаются"))
        }
        Some("devmode") => Some(String::from("Включить режим разработчика драйверов: доверять пакетам ddk-*, подписанным ключом этой машины")),
        Some("consent") => Some(String::from(command.trim().trim_start_matches("consent").trim())),
        _ => None,
    }
}

/// `devmode [status|on <ключ>|off]`, `consent <текст>`.
pub fn command(line: &str, uid: u32) -> Vec<String> {
    let mut words = line.split_whitespace();
    let verb = words.next().unwrap_or("");
    if verb == "consent" {
        crate::kprintln!("  ddk         : the person agreed: {}", line.trim().trim_start_matches("consent").trim());
        return alloc::vec![String::from("consent: given")];
    }
    match words.next().unwrap_or("status") {
        "status" => {
            let text = crate::config::read(FILE, 1024).map(|(bytes, _)| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
            let key = text.lines().find_map(|line| line.trim().strip_prefix("key=")).unwrap_or("");
            alloc::vec![format!(
                "devmode: {}{}",
                if enabled() { "on" } else { "off" },
                if enabled() { format!(", key {}", &key[..key.len().min(16)]) } else { String::new() }
            )]
        }
        "on" => {
            let key = words.next().unwrap_or("");
            if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
                return alloc::vec![String::from("devmode: on <64 hex of the public key>")];
            }
            let text = format!(
                "# Driver developer mode (DDK, 21.12): written by the kernel after the person confirmed it.\ndevmode=1\nkey={}\nuid={uid}\nsince={}\n",
                key.to_ascii_lowercase(),
                crate::time::now_unix().unwrap_or(0)
            );
            match crate::config::write(FILE, &text) {
                Ok(()) => {
                    crate::kprintln!("  ddk         : driver developer mode on (key {}, uid {uid})", &key[..16]);
                    alloc::vec![String::from("devmode: on")]
                }
                Err(_) => alloc::vec![String::from("devmode: cannot write /etc/ddk.cfg")],
            }
        }
        "off" => {
            let _ = crate::config::write(FILE, "# Driver developer mode (DDK): off.\ndevmode=0\n");
            crate::kprintln!("  ddk         : driver developer mode off");
            alloc::vec![String::from("devmode: off")]
        }
        other => alloc::vec![format!("devmode: '{other}'? devmode [status|on <key>|off]")],
    }
}
