//! Удаление программ со следами (21.12): то, что окно «Программы и
//! компоненты» (`/bin/appwiz`) решает без файловой системы, — и потому
//! проверяется тестами на хосте.
//!
//! * Реестр префикса Wine (`system.reg` — HKLM, `user.reg` — HKCU): разбор
//!   разделов, программы из `…\CurrentVersion\Uninstall`, вырезка разделов с
//!   резервной копией в том же формате (её можно вернуть `regedit`).
//! * Список «никогда не трогать»: домашний каталог, «Документы», «Рабочий
//!   стол» и прочие папки человека целиком, `/etc`, `/var`, `/opt` целиком,
//!   общие каталоги настроек. Следом может быть только то, что **внутри**
//!   них и названо программой.
//! * Как узнать, что строка (команда, путь, `Exec=` ярлыка) ведёт в
//!   каталог пакета `/opt/<имя>`.

use alloc::string::String;
use alloc::vec::Vec;

/// Папки человека в домашнем каталоге: их не удаляют целиком никогда.
pub const PERSONAL: [&str; 16] = [
    "Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos", "Templates", "Public",
    "Рабочий стол", "Документы", "Загрузки", "Изображения", "Музыка", "Видео", "Шаблоны", "Общедоступные",
];

/// Общие каталоги под домашним, которые принадлежат всем программам сразу.
pub const SHARED_HOME: [&str; 12] = [
    ".config", ".cache", ".local", ".local/share", ".local/bin", ".local/state", ".config/registry",
    ".local/share/Trash", ".local/share/applications", ".local/share/icons", ".config/autostart", ".ssh",
];

/// Системные каталоги, которые не удаляются целиком.
pub const SHARED_SYSTEM: [&str; 16] = [
    "/", "/etc", "/var", "/var/lib", "/var/cache", "/var/log", "/var/tmp", "/opt", "/home", "/root", "/tmp",
    "/media", "/var/lib/pkg", "/etc/registry", "/var/lib/components", "/var/cache/components",
];

/// Каталоги внутри префикса Wine, которые общие для всех его программ.
pub const SHARED_WINE: [&str; 16] = [
    "drive_c", "drive_c/Program Files", "drive_c/Program Files (x86)", "drive_c/ProgramData", "drive_c/users",
    "drive_c/windows", "drive_c/users/Public", "drive_c/users/Public/Desktop", "AppData", "AppData/Roaming",
    "AppData/Local", "AppData/LocalLow", "Start Menu", "Start Menu/Programs", "Desktop", "Documents",
];

/// `path` без хвостовых `/` (корень остаётся `/`).
#[must_use]
pub fn trim_path(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() { "/" } else { trimmed }
}

/// Нельзя удалять целиком: корень, общие каталоги, домашний каталог и папки
/// человека, сам префикс Wine и его общие папки (`prefixes`), а также каталоги
/// других установленных пакетов (`/opt/<имя>` из `installed`, кроме `own`).
#[must_use]
pub fn protected(path: &str, home: &str, prefixes: &[&str], installed: &[&str], own: &str) -> bool {
    let path = trim_path(path);
    let home = trim_path(home);
    if path.is_empty() || !path.starts_with('/') || path.split('/').any(|part| part == ".." || part == ".") {
        return true;
    }
    if SHARED_SYSTEM.contains(&path) || path == home {
        return true;
    }
    if let Some(rest) = path.strip_prefix(home).and_then(|rest| rest.strip_prefix('/')) {
        if PERSONAL.contains(&rest) || SHARED_HOME.contains(&rest) {
            return true;
        }
        // Внутри папок человека — его файлы. Кроме стола: там бывают ярлыки
        // программ (их и только их ищет `appwiz`).
        if PERSONAL.iter().filter(|dir| !matches!(**dir, "Desktop" | "Рабочий стол" | "Public" | "Общедоступные")).any(|dir| rest.starts_with(dir) && rest[dir.len()..].starts_with('/')) {
            return true;
        }
    }
    for prefix in prefixes {
        let prefix = trim_path(prefix);
        if path == prefix {
            return true;
        }
        if let Some(rest) = path.strip_prefix(prefix).and_then(|rest| rest.strip_prefix('/')) {
            // `drive_c/users/<имя>` и его общие папки.
            let tail = rest.rsplit_once("drive_c/users/").map_or(rest, |(_, user)| user);
            let after_user = tail.split_once('/').map_or("", |(_, more)| more);
            if SHARED_WINE.contains(&rest) || (rest.starts_with("drive_c/users/") && (!tail.contains('/') || SHARED_WINE.contains(&after_user))) {
                return true;
            }
            // Документы и стол пользователя Windows в префиксе — его, а не программы.
            let first = after_user.split('/').next().unwrap_or("");
            if rest.starts_with("drive_c/users/") && ["Documents", "My Documents", "Pictures", "Music", "Videos", "Downloads", "Saved Games"].iter().any(|dir| dir.eq_ignore_ascii_case(first)) {
                return true;
            }
        }
    }
    if let Some(name) = path.strip_prefix("/opt/") {
        let top = name.split('/').next().unwrap_or(name);
        if top != own && installed.contains(&top) {
            return true;
        }
    }
    false
}

/// Ведёт ли строка (команда, путь, `Exec=`) в каталог пакета `/opt/<name>`.
#[must_use]
pub fn mentions_package(text: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let needle = alloc::format!("/opt/{name}");
    let mut from = 0;
    while let Some(at) = text[from..].find(&needle) {
        let end = from + at + needle.len();
        let before_ok = from + at == 0 || matches!(text.as_bytes()[from + at - 1], b' ' | b'"' | b'\'' | b'=' | b'\t' | b':');
        let after_ok = end == text.len() || matches!(text.as_bytes()[end], b'/' | b' ' | b'"' | b'\'' | b'\t');
        if before_ok && after_ok {
            return true;
        }
        from = end;
    }
    false
}

/// Пакет `/opt/<имя>`, в который ведёт строка, — первый упомянутый.
#[must_use]
pub fn package_in(text: &str) -> Option<&str> {
    let mut from = 0;
    while let Some(at) = text[from..].find("/opt/") {
        let start = from + at + 5;
        let name: &str = text[start..].split(['/', ' ', '"', '\'', '\t']).next().unwrap_or("");
        if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.') {
            return Some(name);
        }
        from = start;
    }
    None
}

/// `Exec=` ярлыка freedesktop (`.desktop`), без кодов полей (`%U`).
#[must_use]
pub fn desktop_exec(text: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(value) = line.strip_prefix("Exec=") {
            let words: Vec<&str> = value.split_whitespace().filter(|word| !(word.len() == 2 && word.starts_with('%'))).collect();
            return Some(words.join(" "));
        }
    }
    None
}

/// Похоже ли имя каталога на имя программы: без учёта регистра, пробелы,
/// `-` и `_` равны (`Notepad++` = `notepad++`, `My App` = `my-app`).
#[must_use]
pub fn same_name(a: &str, b: &str) -> bool {
    let norm = |text: &str| -> String {
        text.chars().filter_map(|ch| match ch {
            ' ' | '-' | '_' => None,
            ch => Some(ch.to_lowercase().next().unwrap_or(ch)),
        }).collect()
    };
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && a == b
}

/// Имя программы без хвоста разрядности: `Notepad++ (64-bit x64)` -> `Notepad++`.
#[must_use]
pub fn bare_name(display: &str) -> &str {
    let mut name = display.trim();
    if let Some(at) = name.rfind(" (") {
        if name.ends_with(')') {
            name = name[..at].trim();
        }
    }
    name
}

// ── Реестр Wine ─────────────────────────────────────────────────────────────

/// Раздел файла реестра Wine: `[Software\\Vendor\\App] 1700000000`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WineSection {
    /// Путь ключа без экранирования: `Software\Vendor\App`.
    pub key: String,
    /// Байты раздела в тексте: от `[` до начала следующего раздела.
    pub start: usize,
    pub end: usize,
    /// Значения: имя (`@` — по умолчанию) и разобранное значение.
    pub values: Vec<(String, String)>,
}

/// Снять экранирование строки реестра Wine: `\\`, `\"`, `\n`, `\t`, `\r`,
/// `\0`, `\xHHHH`.
#[must_use]
pub fn wine_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('x') => {
                let mut value = 0u32;
                let mut count = 0;
                while count < 4 {
                    match chars.peek().and_then(|c| c.to_digit(16)) {
                        Some(digit) => {
                            value = value * 16 + digit;
                            chars.next();
                            count += 1;
                        }
                        None => break,
                    }
                }
                out.push(char::from_u32(value).unwrap_or('?'));
            }
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Значение строки `"имя"=…`: строка (`"…"`, `str(2):"…"`), `dword:…`
/// (десятичным числом), остальное как есть.
fn wine_value(raw: &str) -> String {
    let raw = raw.trim();
    let quoted = raw.strip_prefix("str(2):").or_else(|| raw.strip_prefix("str(7):")).unwrap_or(raw);
    if let Some(inner) = quoted.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
        return wine_unescape(inner);
    }
    if let Some(hex) = raw.strip_prefix("dword:") {
        return u32::from_str_radix(hex.trim(), 16).map_or_else(|_| String::from(raw), |value| alloc::format!("{value}"));
    }
    String::from(raw)
}

/// Имя значения в начале строки: `"DisplayName"=` или `@=`; ответ — имя и
/// остаток после `=`.
fn wine_name(line: &str) -> Option<(String, &str)> {
    if let Some(rest) = line.strip_prefix("@=") {
        return Some((String::from("@"), rest));
    }
    let rest = line.strip_prefix('"')?;
    let mut escaped = false;
    for (at, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => {
                let name = wine_unescape(&rest[..at]);
                let after = rest[at + 1..].strip_prefix('=')?;
                return Some((name, after));
            }
            _ => {}
        }
    }
    None
}

/// Ключ из заголовка раздела `[A\\B\\C] 123`.
fn wine_header(line: &str) -> Option<String> {
    let rest = line.strip_prefix('[')?;
    let mut escaped = false;
    for (at, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ']' => return Some(wine_unescape(&rest[..at])),
            _ => {}
        }
    }
    None
}

/// Разделы файла реестра Wine по порядку.
#[must_use]
pub fn wine_sections(text: &str) -> Vec<WineSection> {
    let mut out: Vec<WineSection> = Vec::new();
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\n', '\r']);
        if line.starts_with('[') {
            if let Some(last) = out.last_mut() {
                last.end = offset;
            }
            if let Some(key) = wine_header(line) {
                out.push(WineSection { key, start: offset, end: text.len(), values: Vec::new() });
            }
        } else if let Some(section) = out.last_mut() {
            if let Some((name, value)) = wine_name(line) {
                section.values.push((name, wine_value(value)));
            }
        }
        offset += raw.len();
    }
    out
}

impl WineSection {
    /// Значение по имени без учёта регистра.
    #[must_use]
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.iter().find(|(have, _)| have.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// Программа Windows из `…\CurrentVersion\Uninstall\<id>`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WineProgram {
    /// Имя раздела Uninstall (`Notepad++`, `{GUID}`).
    pub id: String,
    /// Полный ключ раздела.
    pub key: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    /// `InstallLocation` (путь Windows), пусто — не сказано.
    pub location: String,
    pub uninstall: String,
    /// `DisplayIcon` без `,номер`.
    pub icon: String,
    /// `EstimatedSize`, КиБ.
    pub size_kib: u64,
    /// `InstallDate` (`ГГГГММДД`).
    pub date: String,
    /// `SystemComponent=1`: Windows такую программу в списке не показывает.
    pub hidden: bool,
}

/// Программы из разделов `Uninstall` (и `Wow6432Node`) одного файла.
#[must_use]
pub fn wine_programs(sections: &[WineSection]) -> Vec<WineProgram> {
    let mut out = Vec::new();
    for section in sections {
        let lower = section.key.to_ascii_lowercase();
        let Some(at) = lower.find("microsoft\\windows\\currentversion\\uninstall\\") else { continue };
        let id = &section.key[at + "microsoft\\windows\\currentversion\\uninstall\\".len()..];
        if id.is_empty() || id.contains('\\') {
            continue;
        }
        let Some(name) = section.value("DisplayName").filter(|name| !name.trim().is_empty()) else { continue };
        let icon = section.value("DisplayIcon").unwrap_or("");
        let icon = icon.rsplit_once(',').filter(|(_, n)| n.trim().parse::<i32>().is_ok()).map_or(icon, |(path, _)| path);
        out.push(WineProgram {
            id: String::from(id),
            key: section.key.clone(),
            name: String::from(name.trim()),
            version: String::from(section.value("DisplayVersion").unwrap_or("")),
            publisher: String::from(section.value("Publisher").unwrap_or("")),
            location: String::from(section.value("InstallLocation").unwrap_or("").trim_matches('"')),
            uninstall: String::from(section.value("UninstallString").unwrap_or("")),
            icon: String::from(icon.trim_matches('"')),
            size_kib: section.value("EstimatedSize").and_then(|size| size.parse().ok()).unwrap_or(0),
            date: String::from(section.value("InstallDate").unwrap_or("")),
            hidden: section.value("SystemComponent") == Some("1"),
        });
    }
    out
}

/// Совпадает ли ключ `key` с `root` или лежит под ним (без учёта регистра).
#[must_use]
pub fn under_key(key: &str, root: &str) -> bool {
    key.len() >= root.len()
        && key[..root.len()].eq_ignore_ascii_case(root)
        && (key.len() == root.len() || key.as_bytes()[root.len()] == b'\\')
}

/// Вырезать из текста реестра Wine разделы `roots` и всё под ними. Ответ —
/// новый текст и вырезанное (для резервной копии); пусто — ничего не нашлось.
#[must_use]
pub fn wine_cut(text: &str, roots: &[&str]) -> (String, String) {
    let sections = wine_sections(text);
    let mut kept = String::with_capacity(text.len());
    let mut removed = String::new();
    let mut at = 0;
    for section in &sections {
        if roots.iter().any(|root| under_key(&section.key, root)) {
            kept.push_str(&text[at..section.start]);
            removed.push_str(&text[section.start..section.end]);
            at = section.end;
        }
    }
    kept.push_str(&text[at..]);
    (kept, removed)
}

/// Ключи, которые есть в файле: `roots`, у которых нашёлся хоть один раздел.
#[must_use]
pub fn wine_has(sections: &[WineSection], root: &str) -> usize {
    sections.iter().filter(|section| under_key(&section.key, root)).count()
}

/// Путь Windows (`C:\Program Files\X`) — путь внутри префикса
/// (`drive_c/Program Files/X`); другая буква — `dosdevices/d:/…`.
#[must_use]
pub fn wine_path(path: &str) -> Option<String> {
    let path = path.trim().trim_matches('"');
    let bytes = path.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let rest = path[2..].trim_start_matches(['\\', '/']).replace('\\', "/");
    let rest = rest.trim_end_matches('/');
    let letter = (bytes[0] as char).to_ascii_lowercase();
    let base = if letter == 'c' { String::from("drive_c") } else { alloc::format!("dosdevices/{letter}:") };
    Some(if rest.is_empty() { base } else { alloc::format!("{base}/{rest}") })
}

/// Каталог исполняемого файла из `UninstallString` (`"C:\X\uninst.exe" /S`).
#[must_use]
pub fn uninstall_dir(command: &str) -> Option<String> {
    let command = command.trim();
    let exe = if let Some(rest) = command.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        let lower = command.to_ascii_lowercase();
        let end = lower.find(".exe").map_or(command.len(), |at| at + 4);
        &command[..end]
    };
    if exe.to_ascii_lowercase().contains("msiexec") || exe.to_ascii_lowercase().contains("\\windows\\") {
        return None;
    }
    let (dir, _) = exe.rsplit_once('\\')?;
    wine_path(dir)
}

/// Строка заголовка резервной копии в формате `regedit` Wine.
pub const WINE_BACKUP_HEAD: &str = "WINE REGISTRY Version 2\n";

/// Размер словами: `12 КБ`, `3,4 МБ`.
#[must_use]
pub fn size_text(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = KIB * 1024;
    const GIB: u64 = MIB * 1024;
    if bytes >= GIB {
        alloc::format!("{},{} ГБ", bytes / GIB, bytes % GIB * 10 / GIB)
    } else if bytes >= MIB {
        alloc::format!("{},{} МБ", bytes / MIB, bytes % MIB * 10 / MIB)
    } else if bytes >= KIB {
        alloc::format!("{} КБ", bytes / KIB)
    } else {
        alloc::format!("{bytes} Б")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSTEM_REG: &str = "WINE REGISTRY Version 2\n;; All keys relative to \\\\Machine\n\n#arch=win64\n\n\
[Software\\\\Microsoft\\\\Windows\\\\CurrentVersion\\\\Uninstall\\\\Notepad++] 1700000000\n#time=1da\n\
\"DisplayIcon\"=\"C:\\\\Program Files\\\\Notepad++\\\\notepad++.exe\"\n\
\"DisplayName\"=\"Notepad++ (64-bit x64)\"\n\"DisplayVersion\"=\"8.6.2\"\n\"EstimatedSize\"=dword:00001000\n\
\"Publisher\"=\"Notepad++ Team\"\n\"UninstallString\"=\"\\\"C:\\\\Program Files\\\\Notepad++\\\\uninstall.exe\\\"\"\n\n\
[Software\\\\Microsoft\\\\Windows\\\\CurrentVersion\\\\Uninstall\\\\Wine Mono] 1700000000\n\"DisplayName\"=\"Wine Mono\"\n\"SystemComponent\"=dword:00000001\n\n\
[Software\\\\Notepad++] 1700000001\n@=\"C:\\\\Program Files\\\\Notepad++\"\n\n\
[Software\\\\Notepad++\\\\Plugins] 1700000001\n\"x\"=\"\\x0444\"\n\n\
[Software\\\\Notepad++Extra] 1700000002\n\"keep\"=\"me\"\n";

    #[test]
    fn uninstall_entries_are_read() {
        let sections = wine_sections(SYSTEM_REG);
        let programs = wine_programs(&sections);
        assert_eq!(programs.len(), 2);
        let npp = &programs[0];
        assert_eq!(npp.id, "Notepad++");
        assert_eq!(npp.name, "Notepad++ (64-bit x64)");
        assert_eq!(npp.version, "8.6.2");
        assert_eq!(npp.publisher, "Notepad++ Team");
        assert_eq!(npp.size_kib, 4096);
        assert_eq!(npp.icon, "C:\\Program Files\\Notepad++\\notepad++.exe");
        assert_eq!(npp.uninstall, "\"C:\\Program Files\\Notepad++\\uninstall.exe\"");
        assert!(!npp.hidden);
        assert!(programs[1].hidden);
        assert_eq!(bare_name(&npp.name), "Notepad++");
        assert_eq!(uninstall_dir(&npp.uninstall).as_deref(), Some("drive_c/Program Files/Notepad++"));
        assert_eq!(sections.iter().find(|s| s.key == "Software\\Notepad++\\Plugins").and_then(|s| s.value("x")), Some("ф"));
    }

    #[test]
    fn cutting_a_key_takes_its_subkeys_and_nothing_else() {
        let (kept, removed) = wine_cut(SYSTEM_REG, &["Software\\notepad++"]);
        assert!(removed.contains("[Software\\\\Notepad++] 1700000001"));
        assert!(removed.contains("[Software\\\\Notepad++\\\\Plugins]"));
        assert!(!removed.contains("Notepad++Extra"));
        assert!(kept.contains("[Software\\\\Notepad++Extra]"));
        assert!(kept.contains("Uninstall\\\\Notepad++]"));
        assert!(!kept.contains("[Software\\\\Notepad++] "));
        assert_eq!(kept.len() + removed.len(), SYSTEM_REG.len());
        let (same, none) = wine_cut(SYSTEM_REG, &["Software\\Absent"]);
        assert_eq!(same, SYSTEM_REG);
        assert!(none.is_empty());
    }

    #[test]
    fn windows_paths_map_into_the_prefix() {
        assert_eq!(wine_path("C:\\Program Files\\X\\").as_deref(), Some("drive_c/Program Files/X"));
        assert_eq!(wine_path("\"c:\\\"").as_deref(), Some("drive_c"));
        assert_eq!(wine_path("D:\\Games").as_deref(), Some("dosdevices/d:/Games"));
        assert_eq!(wine_path("relative"), None);
        assert_eq!(uninstall_dir("MsiExec.exe /X{123}"), None);
        assert_eq!(uninstall_dir("C:\\Games\\App\\unins000.exe /SILENT").as_deref(), Some("drive_c/Games/App"));
    }

    #[test]
    fn never_touch_the_persons_folders_and_shared_places() {
        let home = "/home/roman";
        let prefixes = ["/home/roman/.proton"];
        let installed = ["debian", "demo", "vlc"];
        for path in [
            "/", "/etc", "/etc/", "/var/lib", "/opt", "/home/roman", "/home/roman/Documents", "/home/roman/Desktop",
            "/home/roman/Документы", "/home/roman/Рабочий стол", "/home/roman/Documents/demo", "/home/roman/.config",
            "/home/roman/.cache", "/home/roman/.local/share", "/home/roman/.config/registry", "/home/roman/.proton",
            "/home/roman/.proton/drive_c", "/home/roman/.proton/drive_c/Program Files", "/home/roman/.proton/drive_c/users/steamuser",
            "/home/roman/.proton/drive_c/users/steamuser/AppData/Roaming", "/opt/vlc", "/opt/debian/bin", "/home/roman/../x", "relative",
        ] {
            assert!(protected(path, home, &prefixes, &installed, "demo"), "{path} must be protected");
        }
        for path in [
            "/home/roman/.config/demo", "/home/roman/.cache/demo", "/var/lib/demo", "/etc/demo.cfg", "/opt/demo/data", "/opt/demo",
            "/home/roman/.proton/drive_c/Program Files/Notepad++", "/home/roman/.proton/drive_c/users/steamuser/AppData/Roaming/Notepad++",
            "/home/roman/Desktop/demo.desktop",
        ] {
            assert!(!protected(path, home, &prefixes, &installed, "demo"), "{path} is a trace");
        }
    }

    #[test]
    fn package_references_are_whole_names() {
        assert!(mentions_package("/opt/demo/bin/demo %f", "demo"));
        assert!(mentions_package("Exec=\"/opt/demo/bin/demo\"", "demo"));
        assert!(mentions_package("on /opt/demo", "demo"));
        assert!(!mentions_package("/opt/demon/bin/x", "demo"));
        assert!(!mentions_package("/home/x/opt/demo/bin", "demo"));
        assert_eq!(package_in("on /opt/vlc/bin/vlc --x"), Some("vlc"));
        assert_eq!(package_in("/bin/files"), None);
        assert_eq!(desktop_exec("[Desktop Entry]\nName=Demo\nExec=/opt/demo/bin/demo %U\n").as_deref(), Some("/opt/demo/bin/demo"));
        assert_eq!(desktop_exec("[Other]\nExec=x\n"), None);
        assert!(same_name("My App", "my-app"));
        assert!(!same_name("demo", "demo2"));
    }
}
