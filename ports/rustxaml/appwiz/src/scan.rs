//! Поиск следов программы: что осталось после неё в домашнем каталоге, в
//! реестре FossAi (`sysconf`), в `/var`, `/etc`, `/opt`, на столе, в «Пуске»,
//! на панели задач, в автозапуске, а у программы Windows — в её префиксе.
//!
//! Правило одно: след — только то, что **названо** программой (каталог с её
//! именем, ключ с её именем, команда, ведущая в `/opt/<имя>`). Общие места
//! (`sysconf::uninstall::protected`) не предлагаются никогда, а спорное
//! (документы человека внутри каталога программы, папка издателя) — без
//! отметки.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sysconf::uninstall::{self as un, WineProgram};

use crate::fsops::{self, entries, exists, join, read_text};
use crate::inv;

/// Что именно удалить.
#[derive(Clone)]
pub enum What {
    /// Файл или каталог; вложенные `skip` остаются на месте.
    Path { path: String, skip: Vec<String> },
    /// Ключи реестра FossAi одной области (`user`/`system`); `file` — файл
    /// раздела, который снять, если он опустеет.
    Reg { scope: &'static str, keys: Vec<(String, String)>, file: String },
    /// Разделы реестра префикса Wine (`system.reg`/`user.reg`).
    WineReg { file: String, roots: Vec<String> },
    /// Закрепление в «Пуске» и на панели задач (`pkg:<имя>`).
    Pin(String),
    /// Строка `/etc/autostart`.
    Autostart(String),
}

#[derive(Clone)]
pub struct Trace {
    pub what: What,
    /// Что это — словами.
    pub title: String,
    /// Где: полный путь или ключи.
    pub place: String,
    pub bytes: u64,
    pub checked: bool,
    /// Нужны права администратора (окно UAC).
    pub root: bool,
    /// Почему не отмечено и прочие пояснения.
    pub note: String,
    /// Чья: подпись программы (для «Найти остатки» — несколько программ).
    pub owner: String,
}

/// Где искать.
pub struct Places {
    pub home: String,
    pub installed: Vec<String>,
    pub prefixes: Vec<String>,
}

impl Places {
    pub fn now(home: &str) -> Self {
        Self { home: String::from(home), installed: inv::installed_names(), prefixes: inv::prefixes(home) }
    }

    fn protected(&self, path: &str, own: &str) -> bool {
        let prefixes: Vec<&str> = self.prefixes.iter().map(String::as_str).collect();
        let installed: Vec<&str> = self.installed.iter().map(String::as_str).collect();
        un::protected(path, &self.home, &prefixes, &installed, own)
    }

    /// Путь для показа: `~/…` вместо домашнего каталога.
    pub fn show(&self, path: &str) -> String {
        match path.strip_prefix(&self.home) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
            _ => String::from(path),
        }
    }
}

/// Подпапки, в которых люди держат своё: их внутри каталога программы не
/// трогают без спроса.
const PERSONAL_SUBDIRS: [&str; 10] = ["Документы", "Documents", "Saves", "Сохранения", "Projects", "Проекты", "Мои документы", "My Documents", "Backups", "Резервные копии"];
/// Расширения документов человека.
const DOC_EXT: [&str; 14] = [".docx", ".doc", ".odt", ".xlsx", ".xls", ".ods", ".pptx", ".pdf", ".jpg", ".jpeg", ".mp4", ".mkv", ".psd", ".rtf"];

fn has_doc_ext(name: &str) -> bool {
    let lower = name.to_lowercase();
    DOC_EXT.iter().any(|ext| lower.ends_with(ext))
}

/// Каталоги программы под `.config`, `.local/share`, `.cache`, `.local/state`.
const HOME_PLACES: [(&str, &str); 4] = [
    (".config", "Настройки программы"),
    (".local/share", "Данные программы"),
    (".cache", "Кэш программы"),
    (".local/state", "Состояние программы"),
];

fn path_trace(places: &Places, owner: &str, title: &str, path: &str, docs_check: bool) -> Vec<Trace> {
    let mut out = Vec::new();
    let (bytes, files) = fsops::measure(path);
    let root = !fsops::mine(path);
    let mut skip = Vec::new();
    if fsops::is_dir(path) {
        for e in entries(path) {
            if e.dir && PERSONAL_SUBDIRS.iter().any(|dir| dir.eq_ignore_ascii_case(&e.name)) {
                let child = join(path, &e.name);
                let (cb, cf) = fsops::measure(&child);
                out.push(Trace {
                    what: What::Path { path: child.clone(), skip: Vec::new() },
                    title: String::from("Ваши файлы в папке программы"),
                    place: places.show(&child),
                    bytes: cb,
                    checked: false,
                    root,
                    note: format!("не отмечено: похоже на ваши документы ({cf} файл.)"),
                    owner: String::from(owner),
                });
                skip.push(child);
            }
        }
    }
    let mut checked = true;
    let mut note = if files > 1 { format!("файлов: {files}") } else { String::new() };
    if docs_check {
        let mut found = Vec::new();
        fsops::walk_files(path, 4096, &mut found);
        let docs = found.iter().filter(|file| has_doc_ext(file) && !skip.iter().any(|s| file.starts_with(s.as_str()))).count();
        if docs > 0 {
            checked = false;
            note = format!("не отмечено: внутри документы ({docs} файл.)");
        }
    }
    if !skip.is_empty() && checked {
        note = format!("{note}; ваши папки внутри останутся");
    }
    out.insert(0, Trace {
        what: What::Path { path: String::from(path), skip: skip.clone() },
        title: String::from(title),
        place: places.show(path),
        bytes: bytes.saturating_sub(skip.iter().map(|s| fsops::measure(s).0).sum()),
        checked,
        root,
        note: String::from(note.trim_start_matches("; ")),
        owner: String::from(owner),
    });
    out
}

/// Хвост имени файла `/etc/<имя>…` годится: `demo.cfg`, `demo-x.conf`, `demo`.
fn etc_name_matches(entry: &str, name: &str, installed: &[String]) -> bool {
    let Some(rest) = entry.strip_prefix(name) else { return false };
    if !(rest.is_empty() || rest.starts_with(['.', '-', '_'])) {
        return false;
    }
    // `/etc/demo-tools.cfg` — пакета `demo-tools`, если он стоит.
    !installed.iter().any(|other| other.len() > name.len() && other.starts_with(name) && entry.starts_with(other.as_str()))
}

/// Ключи реестра FossAi с именем программы или командой из её `/opt`.
fn registry_traces(places: &Places, owner: &str, name: &str, out: &mut Vec<Trace>) {
    for (scope, dir) in [("user", format!("{}/.config/registry", places.home)), ("system", String::from("/etc/registry"))] {
        for e in entries(&dir) {
            let Some(hive) = e.name.strip_suffix(".reg") else { continue };
            let file = join(&dir, &e.name);
            let Some(text) = read_text(&file, 4 << 20) else { continue };
            let map = sysconf::store::parse(&text);
            let root = scope == "system" && user_progs::uid() != 0;
            let where_ = if scope == "system" { "системный" } else { "пользователя" };
            if hive == name {
                if map.is_empty() {
                    continue;
                }
                let keys: Vec<(String, String)> = map.iter().map(|(k, v)| (format!("{hive}/{k}"), v.clone())).collect();
                out.push(Trace {
                    title: format!("Раздел реестра «{hive}» ({where_})"),
                    place: format!("{} · ключей: {}", places.show(&file), keys.len()),
                    bytes: e.size,
                    checked: true,
                    root,
                    note: String::from("резервная копия — в корзину"),
                    owner: String::from(owner),
                    what: What::Reg { scope, keys, file },
                });
                continue;
            }
            // Ключи с именем программы отдельным звеном или со значением,
            // ведущим в её `/opt`.
            let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
            for (key, value) in &map {
                let named = key.split('/').any(|part| part == name);
                if !named && !un::mentions_package(value, name) {
                    continue;
                }
                let group = if hive == "filetypes" { key.split('/').next().unwrap_or("").to_string() } else { String::new() };
                let full = format!("{hive}/{key}");
                match groups.iter_mut().find(|(g, _)| *g == group) {
                    Some((_, keys)) => keys.push((full, value.clone())),
                    None => groups.push((group, alloc::vec![(full, value.clone())])),
                }
            }
            for (group, keys) in groups {
                let title = if hive == "filetypes" { format!("Связь с файлами {group} ({where_})") } else { format!("Ключи реестра {hive}/… ({where_})") };
                let shown: Vec<&str> = keys.iter().map(|(k, _)| k.as_str()).collect();
                out.push(Trace {
                    title,
                    place: shown.join(", "),
                    bytes: 0,
                    checked: true,
                    root,
                    note: if hive == "filetypes" { String::from("«Открыть с помощью» и программа по умолчанию") } else { String::new() },
                    owner: String::from(owner),
                    what: What::Reg { scope, keys, file: String::new() },
                });
            }
        }
    }
}

/// Ярлыки `.desktop`, запускающие программу из `/opt/<имя>`.
fn shortcut_traces(places: &Places, owner: &str, name: &str, out: &mut Vec<Trace>) {
    let home = &places.home;
    let dirs = [
        (format!("{home}/Desktop"), "Значок на рабочем столе"),
        (format!("{home}/Рабочий стол"), "Значок на рабочем столе"),
        (format!("{home}/.local/share/applications"), "Пункт меню «Пуск»"),
        (format!("{home}/.config/autostart"), "Автозапуск при входе"),
    ];
    for (dir, title) in dirs {
        for e in entries(&dir) {
            if e.dir || !e.name.to_lowercase().ends_with(".desktop") {
                continue;
            }
            let path = join(&dir, &e.name);
            let Some(exec) = read_text(&path, 64 * 1024).and_then(|text| un::desktop_exec(&text)) else { continue };
            if un::mentions_package(&exec, name) {
                out.push(Trace {
                    what: What::Path { path: path.clone(), skip: Vec::new() },
                    title: String::from(title),
                    place: places.show(&path),
                    bytes: e.size,
                    checked: true,
                    root: !fsops::mine(&path),
                    note: format!("запускает {exec}"),
                    owner: String::from(owner),
                });
            }
        }
    }
}

/// Закрепления `pkg:<имя>` в «Пуске» и на панели — у стола (`ui pins`).
pub fn pins() -> Vec<String> {
    pins_and_defaults().0
}

/// Закрепления и закрепления по умолчанию (`defaults:`): последние — не след
/// удалённой программы, а умолчание образа.
pub fn pins_and_defaults() -> (Vec<String>, Vec<String>) {
    let mut buffer = alloc::vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let got = user_progs::kernel_command("ui pins", &mut buffer);
    let text = if got > 0 { String::from_utf8_lossy(&buffer[..got as usize]).into_owned() } else { String::new() };
    let (mut out, mut defaults): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let list = if line.contains("defaults:") { &mut defaults } else { &mut out };
        for pin in line.split_whitespace().filter(|pin| pin.starts_with("pkg:")) {
            if !list.iter().any(|have| have == pin) {
                list.push(String::from(pin));
            }
        }
    }
    (out, defaults)
}

fn pin_traces(owner: &str, name: &str, out: &mut Vec<Trace>) {
    for pin in pins() {
        let Some(rest) = pin.strip_prefix("pkg:") else { continue };
        if rest == name || rest.strip_suffix(":2") == Some(name) {
            out.push(Trace {
                title: String::from("Закреплено в «Пуске» или на панели задач"),
                place: pin.clone(),
                bytes: 0,
                checked: true,
                root: false,
                note: String::new(),
                owner: String::from(owner),
                what: What::Pin(pin),
            });
        }
    }
}

/// Строки `/etc/autostart`, запускающие программу.
pub fn autostart_lines() -> Vec<String> {
    read_text("/etc/autostart", 64 * 1024).unwrap_or_default().lines().filter(|line| line.starts_with("on ") || line.starts_with("off ")).map(String::from).collect()
}

fn autostart_traces(owner: &str, name: &str, out: &mut Vec<Trace>) {
    for line in autostart_lines() {
        if un::mentions_package(&line, name) {
            out.push(Trace {
                title: String::from("Автозапуск (служба autorun)"),
                place: format!("/etc/autostart: {line}"),
                bytes: 0,
                checked: true,
                root: !fsops::mine("/etc/autostart"),
                note: String::new(),
                owner: String::from(owner),
                what: What::Autostart(line),
            });
        }
    }
}

/// Следы пакета `name` (после `pkg remove` или для «Найти остатки»).
pub fn package(places: &Places, name: &str, caption: &str, orphan: bool) -> Vec<Trace> {
    let mut out = Vec::new();
    let home = places.home.clone();
    for (base, title) in HOME_PLACES {
        let dir = format!("{home}/{base}");
        for e in entries(&dir) {
            if !(e.name == name || un::same_name(&e.name, name)) {
                continue;
            }
            let path = join(&dir, &e.name);
            if places.protected(&path, name) {
                continue;
            }
            out.extend(path_trace(places, caption, title, &path, base == ".local/share" || base == ".config"));
        }
    }
    registry_traces(places, caption, name, &mut out);
    for base in ["/var/lib", "/var/cache", "/var/log"] {
        let path = join(base, name);
        if exists(&path) && !places.protected(&path, name) {
            let title = match base {
                "/var/lib" => "Данные программы в системе",
                "/var/cache" => "Системный кэш программы",
                _ => "Журналы программы",
            };
            out.extend(path_trace(places, caption, title, &path, false));
        }
    }
    for e in entries("/etc") {
        if e.name == "registry" || !etc_name_matches(&e.name, name, &places.installed) {
            continue;
        }
        let path = join("/etc", &e.name);
        if !places.protected(&path, name) {
            out.extend(path_trace(places, caption, "Настройки в /etc (не из пакета)", &path, false));
        }
    }
    let opt = join("/opt", name);
    if fsops::is_dir(&opt) && !places.installed.iter().any(|have| have == name) {
        let mut found = Vec::new();
        fsops::walk_files(&opt, 4096, &mut found);
        let mut traces = path_trace(places, caption, "Файлы в /opt вне описи пакета", &opt, true);
        if let Some(first) = traces.first_mut() {
            if first.checked {
                first.note = format!("файлов: {} (их создала сама программа)", found.len());
            }
            // Каталог без записи реестра, изменённый только что: возможно,
            // пакет ставится прямо сейчас (`pkg` пишет реестр последним).
            let fresh = entries("/opt").iter().find(|e| e.name == name).map_or(0, |e| e.mtime);
            let now = user_progs::time_now() as u32;
            if orphan && fresh > 0 && now > fresh && now - fresh < 600 && first.checked {
                first.checked = false;
                first.note = String::from("не отмечено: изменён меньше 10 минут назад — может быть, пакет ставится");
            }
        }
        out.extend(traces);
    }
    shortcut_traces(places, caption, name, &mut out);
    pin_traces(caption, name, &mut out);
    autostart_traces(caption, name, &mut out);
    out
}

/// Следы программы Windows в её префиксе.
pub fn wine(places: &Places, prefix: &str, program: &WineProgram) -> Vec<Trace> {
    let mut out: Vec<Trace> = Vec::new();
    let owner = program.name.as_str();
    let bare = un::bare_name(&program.name);
    let publisher = program.publisher.trim();
    let mut seen: Vec<String> = Vec::new();
    let mut add = |out: &mut Vec<Trace>, title: &str, path: String, checked: bool, note: &str| {
        if seen.iter().any(|s| path == *s || path.starts_with(&format!("{s}/"))) || places.protected(&path, "") {
            return;
        }
        let mut traces = path_trace(places, owner, title, &path, false);
        if let Some(first) = traces.first_mut() {
            if !checked {
                first.checked = false;
            }
            if !note.is_empty() {
                first.note = String::from(note);
            }
        }
        seen.push(path);
        out.extend(traces);
    };
    if let Some(dir) = inv::wine_dir(prefix, program) {
        add(&mut out, "Каталог программы", dir, true, "");
    }
    let matches = |name: &str| un::same_name(name, bare) || un::same_name(name, &program.id);
    for root in ["drive_c/Program Files", "drive_c/Program Files (x86)", "drive_c/ProgramData"] {
        let Some(base) = fsops::walk_nocase(prefix, root) else { continue };
        for e in entries(&base) {
            if !e.dir {
                continue;
            }
            let path = join(&base, &e.name);
            if matches(&e.name) {
                add(&mut out, "Каталог программы", path, true, "");
            } else if !publisher.is_empty() && un::same_name(&e.name, publisher) {
                let inner = entries(&path);
                let ours: Vec<&fsops::Ent> = inner.iter().filter(|i| matches(&i.name)).collect();
                if !ours.is_empty() && ours.len() == inner.len() {
                    add(&mut out, "Папка издателя (только эта программа)", path, true, "");
                } else {
                    for i in ours {
                        add(&mut out, "Каталог программы", join(&path, &i.name), true, "");
                    }
                }
            }
        }
    }
    let users = fsops::walk_nocase(prefix, "drive_c/users");
    if let Some(users) = users {
        for user in entries(&users) {
            if !user.dir {
                continue;
            }
            let uhome = join(&users, &user.name);
            for data in ["AppData/Roaming", "AppData/Local", "AppData/LocalLow", "Application Data", "Local Settings/Application Data"] {
                let Some(base) = fsops::walk_nocase(&uhome, data) else { continue };
                for e in entries(&base) {
                    if !e.dir {
                        continue;
                    }
                    let path = join(&base, &e.name);
                    if matches(&e.name) {
                        add(&mut out, "Данные программы (AppData)", path, true, "");
                    } else if !publisher.is_empty() && un::same_name(&e.name, publisher) {
                        for i in entries(&path).iter().filter(|i| matches(&i.name)) {
                            add(&mut out, "Данные программы (AppData)", join(&path, &i.name), true, "");
                        }
                    }
                }
            }
            for menu in ["AppData/Roaming/Microsoft/Windows/Start Menu/Programs", "Desktop"] {
                let Some(base) = fsops::walk_nocase(&uhome, menu) else { continue };
                shortcut_lnk(&base, menu == "Desktop", &matches, &mut |title, path| add(&mut out, title, path, true, ""));
            }
        }
    }
    if let Some(base) = fsops::walk_nocase(prefix, "drive_c/ProgramData/Microsoft/Windows/Start Menu/Programs") {
        shortcut_lnk(&base, false, &matches, &mut |title, path| add(&mut out, title, path, true, ""));
    }
    if let Some(base) = fsops::walk_nocase(prefix, "drive_c/proton_shortcuts") {
        for e in entries(&base) {
            if !e.dir && e.name.to_lowercase().ends_with(".desktop") && matches(e.name.trim_end_matches(".desktop")) {
                add(&mut out, "Ярлык Proton (winemenubuilder)", join(&base, &e.name), true, "");
            }
        }
    }
    // Реестр префикса.
    let mut roots: Vec<String> = alloc::vec![program.key.clone()];
    for base in ["Software", "Software\\Wow6432Node"] {
        if !publisher.is_empty() {
            roots.push(format!("{base}\\{publisher}\\{bare}"));
        }
        roots.push(format!("{base}\\{bare}"));
    }
    for file in ["system.reg", "user.reg"] {
        let path = join(prefix, file);
        let Some(text) = read_text(&path, inv::REG_LIMIT) else { continue };
        let sections = un::wine_sections(&text);
        let present: Vec<String> = roots.iter().filter(|root| un::wine_has(&sections, root) > 0).cloned().collect();
        if present.is_empty() {
            continue;
        }
        let count: usize = present.iter().map(|root| un::wine_has(&sections, root)).sum();
        let hive = if file == "system.reg" { "HKLM" } else { "HKCU" };
        out.push(Trace {
            title: format!("Ключи реестра Windows ({hive})"),
            place: format!("{}: {} · разделов: {count}", places.show(&path), present.join(", ")),
            bytes: 0,
            checked: true,
            root: !fsops::mine(&path),
            note: String::from("резервная копия — в корзину; закройте программы Windows"),
            owner: String::from(owner),
            what: What::WineReg { file: path, roots: present },
        });
    }
    out
}

/// Ярлыки `.lnk` и папки «Пуска» Windows с именем программы.
fn shortcut_lnk(base: &str, desktop: bool, matches: &dyn Fn(&str) -> bool, add: &mut dyn FnMut(&str, String)) {
    for e in entries(base) {
        let lower = e.name.to_lowercase();
        let stem = if lower.ends_with(".lnk") { &e.name[..e.name.len() - 4] } else { e.name.as_str() };
        if (e.dir && !desktop && matches(&e.name)) || (!e.dir && lower.ends_with(".lnk") && matches(stem)) {
            add(if desktop { "Ярлык на рабочем столе Windows" } else { "Ярлык в меню «Пуск» Windows" }, join(base, &e.name));
        }
    }
}

/// «Найти остатки удалённых программ»: имена, о которых известно, что их
/// пакета больше нет, — и их следы.
pub fn leftovers(places: &Places) -> Vec<Trace> {
    let mut names: Vec<String> = Vec::new();
    let note = |name: &str, names: &mut Vec<String>| {
        let ok = !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) && !name.starts_with('.');
        if ok && !places.installed.iter().any(|have| have == name) && !names.iter().any(|have| have == name) {
            names.push(String::from(name));
        }
    };
    for line in read_text(inv::REMOVED_LOG, 256 * 1024).unwrap_or_default().lines() {
        if let Some(name) = line.split_whitespace().next() {
            note(name, &mut names);
        }
    }
    for line in read_text(&history_path(&places.home), 256 * 1024).unwrap_or_default().lines() {
        note(line.trim(), &mut names);
    }
    for e in entries("/opt") {
        if e.dir && !matches!(e.name.as_str(), "lost+found") {
            note(&e.name, &mut names);
        }
    }
    for dir in [format!("{}/.config/registry", places.home), String::from("/etc/registry")] {
        for e in entries(&dir) {
            let Some(text) = read_text(&join(&dir, &e.name), 4 << 20) else { continue };
            for (_, value) in sysconf::store::parse(&text) {
                if let Some(name) = un::package_in(&value) {
                    if !exists(&join("/opt", name)) {
                        note(name, &mut names);
                    }
                }
            }
        }
    }
    for dir in [format!("{}/Desktop", places.home), format!("{}/.local/share/applications", places.home), format!("{}/.config/autostart", places.home)] {
        for e in entries(&dir) {
            if let Some(exec) = read_text(&join(&dir, &e.name), 64 * 1024).and_then(|t| un::desktop_exec(&t)) {
                if let Some(name) = un::package_in(&exec) {
                    if !exists(&join("/opt", name)) {
                        note(name, &mut names);
                    }
                }
            }
        }
    }
    let (pinned, defaults) = pins_and_defaults();
    for pin in pinned.iter().filter(|pin| !defaults.contains(pin)) {
        let name = pin.trim_start_matches("pkg:");
        note(name.strip_suffix(":2").unwrap_or(name), &mut names);
    }
    for line in autostart_lines() {
        if let Some(name) = un::package_in(&line) {
            if !exists(&join("/opt", name)) {
                note(name, &mut names);
            }
        }
    }
    let mut out = Vec::new();
    for name in &names {
        out.extend(package(places, name, name, true));
    }
    // Программы Windows, у которых осталась только запись удаления.
    for prefix in &places.prefixes {
        for file in ["system.reg", "user.reg"] {
            let path = join(prefix, file);
            let Some(text) = read_text(&path, inv::REG_LIMIT) else { continue };
            for program in un::wine_programs(&un::wine_sections(&text)) {
                if program.hidden || program.uninstall.is_empty() || program.uninstall.to_ascii_lowercase().contains("msiexec") {
                    continue;
                }
                let has_dir = inv::wine_dir(prefix, &program).is_some();
                if has_dir {
                    continue;
                }
                out.push(Trace {
                    title: String::from("Запись «Установка и удаление» без программы"),
                    place: format!("{}: {}", places.show(&path), program.key),
                    bytes: 0,
                    checked: true,
                    root: !fsops::mine(&path),
                    note: String::from("каталога программы на диске нет"),
                    owner: program.name.clone(),
                    what: What::WineReg { file: path.clone(), roots: alloc::vec![program.key.clone()] },
                });
            }
        }
    }
    out
}

/// Список удалённых этим окном программ (для «Найти остатки»).
pub fn history_path(home: &str) -> String {
    format!("{home}/.local/share/appwiz/removed")
}

pub fn remember_removed(home: &str, name: &str) {
    let path = history_path(home);
    fsops::make_dirs(fsops::parent(&path));
    let known = read_text(&path, 256 * 1024).unwrap_or_default();
    if !known.lines().any(|line| line.trim() == name) {
        fsops::append_text(&path, &format!("{name}\n"));
    }
}

/// Строка для журнала: `[x] title: place (size)`.
pub fn log_line(trace: &Trace) -> String {
    format!("[{}] {}{}: {} ({})", if trace.checked { 'x' } else { ' ' }, trace.title, if trace.root { " [admin]" } else { "" }, trace.place, un::size_text(trace.bytes))
}
