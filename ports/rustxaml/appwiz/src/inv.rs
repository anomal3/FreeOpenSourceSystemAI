//! Что установлено: пакеты `.fpk` (`/var/lib/pkg`), сетевые компоненты
//! (`/etc/components.cfg`, `/var/lib/components/status`) и программы Windows
//! в префиксах Wine/Proton (`…\CurrentVersion\Uninstall` в `system.reg` и
//! `user.reg` префикса).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sysconf::uninstall::{self as un, WineProgram};

use crate::fsops::{self, entries, exists, join, read_text};

pub const REGISTRY: &str = "/var/lib/pkg";
pub const COMPONENTS_STATUS: &str = "/var/lib/components/status";
/// Пакеты, которые снял `pkg remove` (имя и версия) — для «Найти остатки».
pub const REMOVED_LOG: &str = "/var/lib/pkg/removed.log";

#[derive(Clone)]
pub enum Kind {
    Package,
    /// Сетевой компонент: id в `components.cfg` и имя пакета.
    Component(String),
    /// Программа Windows: префикс и её запись Uninstall.
    Wine { prefix: String, program: WineProgram },
}

#[derive(Clone)]
pub struct Program {
    pub kind: Kind,
    /// Имя пакета (или id записи Uninstall).
    pub name: String,
    pub caption: String,
    pub version: String,
    /// Издатель Windows или подпись пакета.
    pub publisher: String,
    pub bytes: u64,
    /// Дата установки, секунды Unix (0 — неизвестно).
    pub date: i64,
    /// Дата словами, если секунд нет (`InstallDate` Wine).
    pub date_text: String,
    pub about: String,
}

impl Program {
    pub fn kind_text(&self) -> &'static str {
        match self.kind {
            Kind::Package => "Пакет",
            Kind::Component(_) => "Сетевой компонент",
            Kind::Wine { .. } => "Программа Windows",
        }
    }

    pub fn is_package(&self) -> bool {
        !matches!(self.kind, Kind::Wine { .. })
    }
}

/// Имена пакетов, стоящих сейчас.
pub fn installed_names() -> Vec<String> {
    let mut out: Vec<String> = entries(REGISTRY).into_iter().filter_map(|e| e.name.strip_suffix(".pkg").map(String::from)).collect();
    out.sort();
    out
}

/// Значение поля манифеста.
pub fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    sysconf::value(text, key)
}

/// Сумма размеров файлов манифеста (`file=<права> <uid> <gid> <смещ> <длина> <crc> <путь>`).
fn manifest_bytes(text: &str) -> u64 {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("file="))
        .filter_map(|rest| rest.split_whitespace().nth(4).and_then(|size| size.parse::<u64>().ok()))
        .sum()
}

fn signature_text(name: &str) -> String {
    match read_text(&format!("{REGISTRY}/{name}.sig"), 256).as_deref().map(str::trim) {
        Some("trusted") => String::from("Подписан ключом системы"),
        Some("developer") => String::from("Подписан ключом разработчика"),
        Some("unsigned") => String::from("Без подписи"),
        _ => String::from("Подпись не записана"),
    }
}

/// `want=` и установленные службой компоненты: id, пакет, версия.
pub fn components() -> (Vec<String>, Vec<(String, String, String)>) {
    let text = read_text("/etc/components.cfg", 8192).or_else(|| read_text("/usr/share/defaults/etc/components.cfg", 8192)).unwrap_or_default();
    let want: Vec<String> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("want="))
        .flat_map(|list| list.split([' ', ',']).filter(|id| !id.is_empty()).map(String::from).collect::<Vec<_>>())
        .collect();
    let mut pairs = Vec::new();
    for line in read_text(COMPONENTS_STATUS, 16384).unwrap_or_default().lines() {
        let (mut id, mut package, mut state, mut version) = (String::new(), String::new(), String::new(), String::new());
        for field in line.split('\t') {
            match field.split_once('=') {
                Some(("id", v)) => id = v.to_string(),
                Some(("package", v)) => package = v.to_string(),
                Some(("state", v)) => state = v.to_string(),
                Some(("version", v)) => version = v.to_string(),
                _ => {}
            }
        }
        if !id.is_empty() && state == "installed" {
            if package.is_empty() {
                package = id.clone();
            }
            pairs.push((id, package, version));
        }
    }
    (want, pairs)
}

/// Пакеты и сетевые компоненты.
pub fn packages() -> Vec<Program> {
    let (want, pairs) = components();
    let mut out = Vec::new();
    for name in installed_names() {
        let path = format!("{REGISTRY}/{name}.pkg");
        let Some(text) = read_text(&path, fpk::MAX_MANIFEST) else { continue };
        // Компонент — то, что поставила служба: та же версия, что в
        // реестре (пакет того же имени, поставленный руками, — просто пакет).
        let version = field(&text, "version").unwrap_or("");
        let component = pairs.iter().find(|(id, package, v)| *package == name && v == version && want.iter().any(|w| w == id)).map(|(id, _, _)| id.clone());
        let caption = field(&text, "caption").filter(|c| !c.is_empty()).unwrap_or(&name).to_string();
        out.push(Program {
            kind: component.map_or(Kind::Package, Kind::Component),
            caption,
            version: field(&text, "version").unwrap_or("").to_string(),
            publisher: signature_text(&name),
            bytes: manifest_bytes(&text),
            date: user_progs::mtime_of(&path),
            date_text: String::new(),
            about: field(&text, "about").or_else(|| field(&text, "summary")).unwrap_or("").to_string(),
            name,
        });
    }
    out
}

/// Дома, где ищутся префиксы: свой и его двойник в корне Debian.
pub fn homes(home: &str) -> Vec<String> {
    let mut out = alloc::vec![String::from(home)];
    let shadow = format!("/opt/debian{home}");
    if fsops::is_dir(&shadow) {
        out.push(shadow);
    }
    out
}

/// Префиксы Wine: каталоги с точкой в доме, где есть `system.reg` и `drive_c`.
pub fn prefixes(home: &str) -> Vec<String> {
    let mut out = Vec::new();
    for dir in homes(home) {
        for e in entries(&dir) {
            if !e.dir || !e.name.starts_with('.') || e.name.len() < 2 {
                continue;
            }
            let prefix = join(&dir, &e.name);
            if exists(&join(&prefix, "system.reg")) && fsops::is_dir(&join(&prefix, "drive_c")) {
                out.push(prefix);
            }
        }
    }
    out.sort();
    out
}

/// Большой файл реестра читается целиком: `system.reg` Wine — единицы МБ.
pub const REG_LIMIT: usize = 32 << 20;

/// Программы Windows всех префиксов.
pub fn wine(home: &str) -> Vec<Program> {
    let mut out = Vec::new();
    for prefix in prefixes(home) {
        for file in ["system.reg", "user.reg"] {
            let Some(text) = read_text(&join(&prefix, file), REG_LIMIT) else { continue };
            for program in un::wine_programs(&un::wine_sections(&text)) {
                if program.hidden {
                    continue;
                }
                let date_text = if program.date.len() == 8 { format!("{}.{}.{}", &program.date[6..8], &program.date[4..6], &program.date[0..4]) } else { String::new() };
                out.push(Program {
                    caption: program.name.clone(),
                    name: program.id.clone(),
                    version: program.version.clone(),
                    publisher: program.publisher.clone(),
                    bytes: program.size_kib * 1024,
                    date: 0,
                    date_text,
                    about: format!("префикс {prefix}, {}", if file == "system.reg" { "HKLM" } else { "HKCU" }),
                    kind: Kind::Wine { prefix: prefix.clone(), program },
                });
            }
        }
    }
    out
}

/// Каталог программы Windows в префиксе, если он есть на диске.
pub fn wine_dir(prefix: &str, program: &WineProgram) -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(rel) = un::wine_path(&program.location) {
        candidates.push(rel);
    }
    if let Some(rel) = un::uninstall_dir(&program.uninstall) {
        candidates.push(rel);
    }
    if let Some(rel) = un::wine_path(&program.icon) {
        if let Some((dir, _)) = rel.rsplit_once('/') {
            candidates.push(String::from(dir));
        }
    }
    candidates.into_iter().filter(|rel| rel.matches('/').count() >= 2).find_map(|rel| fsops::walk_nocase(prefix, &rel))
}
