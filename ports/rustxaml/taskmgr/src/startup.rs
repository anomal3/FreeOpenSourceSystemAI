// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! «Автозагрузка и службы»: что запускается само.
//!
//! Те же два файла, что у окна «Автозагрузка» (`/bin/startup`):
//! `/etc/autostart` — программы при входе (`on|off <команда>`, исполняет
//! служба `autorun`), `/etc/services` — службы `/bin/init` (выключенная —
//! `#off <строка>`; пока файла нет, читается эталон образа). Пишет их только
//! root: у остальных переключение идёт через окно UAC и помощника
//! `taskmgr --system` (как у «Программ и компонентов»). Действует со
//! следующей загрузки — окно говорит это словами.
//!
//! Плюс то, что поднимается по событию, а не при загрузке: `drvd`
//! (драйверы при подключении устройства) — строкой из `/etc/services`, а не
//! отдельным списком.

pub const AUTOSTART: &str = "/etc/autostart";
pub const SERVICES: &str = "/etc/services";
pub const SERVICES_DEFAULT: &str = "/usr/share/defaults/etc/services";
const OFF_MARK: &str = "#off ";

/// Строка автозагрузки или служба — для таблицы.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Служба `/etc/services` (иначе — программа `/etc/autostart`).
    pub service: bool,
    /// Номер строки в своём файле.
    pub line: usize,
    pub name: String,
    pub command: String,
    pub uid: String,
    pub on: bool,
}

/// Оба списка.
pub fn read() -> Vec<Entry> {
    let mut out = Vec::new();
    for (line, text) in std::fs::read_to_string(AUTOSTART).unwrap_or_default().lines().enumerate() {
        let trimmed = text.trim();
        let entry = trimmed.strip_prefix("on ").map(|r| (true, r)).or_else(|| trimmed.strip_prefix("off ").map(|r| (false, r)));
        if let Some((on, command)) = entry
            && !command.trim().is_empty()
        {
            let program = command.split_whitespace().next().unwrap_or(command);
            out.push(Entry {
                service: false,
                line,
                name: program.rsplit('/').next().unwrap_or(program).to_string(),
                command: command.trim().to_string(),
                uid: String::new(),
                on,
            });
        }
    }
    for (line, text) in services_text().0.lines().enumerate() {
        let trimmed = text.trim();
        let (on, body) = match trimmed.strip_prefix(OFF_MARK) {
            Some(rest) => (false, rest.trim()),
            None if trimmed.starts_with('#') || trimmed.is_empty() => continue,
            None => (true, trimmed),
        };
        let mut f = body.split_whitespace();
        let (Some(name), Some(exec)) = (f.next(), f.next()) else { continue };
        if !exec.starts_with('/') {
            continue;
        }
        out.push(Entry {
            service: true,
            line,
            name: name.to_string(),
            command: exec.to_string(),
            uid: f.next().unwrap_or("").to_string(),
            on,
        });
    }
    out
}

/// Текст служб и прочитан ли он из эталона.
fn services_text() -> (String, bool) {
    match std::fs::read_to_string(SERVICES) {
        Ok(text) => (text, false),
        Err(_) => (std::fs::read_to_string(SERVICES_DEFAULT).unwrap_or_default(), true),
    }
}

/// Почему переключать нельзя совсем (а не «нужен администратор»).
pub fn locked(entry: &Entry) -> Option<&'static str> {
    (entry.service && entry.name == "logger")
        .then_some("«logger» собирает журналы остальных служб: без него их сообщения пропадут — выключать нельзя")
}

/// Переключить строку `line` (служба или программа) в `on`. Делает тот, у
/// кого есть право писать `/etc` (root или помощник после UAC).
pub fn set(service: bool, line: usize, on: bool) -> Result<(), String> {
    let (path, text) = if service {
        (SERVICES, services_text().0)
    } else {
        (AUTOSTART, std::fs::read_to_string(AUTOSTART).map_err(|e| format!("{AUTOSTART}: {e}"))?)
    };
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let Some(current) = lines.get(line).cloned() else {
        return Err(format!("{path}: нет строки {}", line + 1));
    };
    let trimmed = current.trim();
    lines[line] = if service {
        let body = trimmed.strip_prefix(OFF_MARK).unwrap_or(trimmed).trim();
        if body.split_whitespace().next() == Some("logger") && !on {
            return Err(String::from("logger выключать нельзя"));
        }
        if on { body.to_string() } else { format!("{OFF_MARK}{body}") }
    } else {
        let command = trimmed.strip_prefix("on ").or_else(|| trimmed.strip_prefix("off ")).unwrap_or(trimmed).trim();
        format!("{} {command}", if on { "on" } else { "off" })
    };
    let mut out = lines.join("\n");
    out.push('\n');
    std::fs::write(path, out).map_err(|e| format!("{path}: {e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn off_mark_round_trip() {
        let body = "sshd /bin/sshd 0 0";
        let off = format!("{}{body}", super::OFF_MARK);
        assert_eq!(off.strip_prefix(super::OFF_MARK), Some(body));
    }
}
