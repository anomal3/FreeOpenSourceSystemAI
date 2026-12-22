//! «Редактор реестра» (`/bin/regedit`, 22.12): всё, что окно решает без
//! файловой системы и ядра, — дерево разделов, типы значений, адресная
//! строка, поиск, переименование, экспорт и импорт. Проверяется на хосте.
//!
//! # Что такое раздел
//!
//! В хранилище ([`crate::store`]) нет разделов — есть ключи `улей/путь` со
//! строками. Редактор показывает их как regedit Windows: `/` в ключе делит
//! путь на разделы, последний кусок — имя параметра. `filetypes/.txt/default`
//! — параметр `default` в разделе `filetypes\.txt`. Улей (`filetypes`) —
//! раздел верхнего уровня. Раздел без параметров в хранилище не живёт: новый
//! пустой раздел держится в окне ([`Keys::empty`]), пока в нём не появится
//! параметр.
//!
//! # Корни
//!
//! * `HKEY_CURRENT_USER` — область пользователя (`~/.config/registry`);
//! * `HKEY_LOCAL_MACHINE` — системная (`/etc/registry`, пишет root);
//! * `HKEY_FOSSAI_DEFAULTS` — встроенные значения ядра
//!   ([`crate::store::BUILTIN`]), только чтение.
//!
//! # Типы
//!
//! Значение всегда строка — тип лишь способ её показать и править, как
//! редактор его угадает ([`kind_of`]):
//!
//! * многострочное (`REG_MULTI_SZ`) — в строке есть перевод строки;
//! * двоичное (`REG_BINARY`) — `hex:01,02,ff`, как в `.reg` Windows;
//! * число (`REG_DWORD`, больше 32 бит — `REG_QWORD`) — десятичное целое без
//!   лишних нулей, `1`, `-5`, `600`: так система и хранит флажки и числа
//!   (`explorer/show_hidden=1`);
//! * строка (`REG_SZ`) — всё прочее.
//!
//! # Экспорт и импорт
//!
//! Тот же текст, что пишет резервной копией «Программы и компоненты»
//! (`appwiz`): `# примечание` и строки `reg set <user|system> <ключ>
//! <значение>` со значением в записи [`crate::store::escape`]; их можно и
//! выполнить в терминале. Ключ с пробелом — в кавычках. Импорт понимает ещё
//! `reg rm <область> <ключ>` и пропускает часть «Реестр Wine» резервной копии
//! (её возвращает `wine regedit`).

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::store;

// ---------------------------------------------------------------------------
// Корни
// ---------------------------------------------------------------------------

/// Корень дерева: область хранилища.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Root {
    User,
    System,
    Builtin,
}

impl Root {
    pub const ALL: [Self; 3] = [Self::User, Self::System, Self::Builtin];

    /// Имя в духе Windows.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::User => "HKEY_CURRENT_USER",
            Self::System => "HKEY_LOCAL_MACHINE",
            Self::Builtin => "HKEY_FOSSAI_DEFAULTS",
        }
    }

    /// Короткое имя (`HKCU`).
    #[must_use]
    pub const fn short(self) -> &'static str {
        match self {
            Self::User => "HKCU",
            Self::System => "HKLM",
            Self::Builtin => "HKFD",
        }
    }

    /// Что это, словами.
    #[must_use]
    pub const fn caption(self) -> &'static str {
        match self {
            Self::User => "Параметры пользователя (~/.config/registry)",
            Self::System => "Параметры системы (/etc/registry), правит администратор",
            Self::Builtin => "Встроенные значения системы, только чтение",
        }
    }

    /// Слово области для `reg set` и `SYS_REGISTRY`; у встроенных его нет.
    #[must_use]
    pub const fn scope(self) -> Option<&'static str> {
        match self {
            Self::User => Some("user"),
            Self::System => Some("system"),
            Self::Builtin => None,
        }
    }

    /// Корень по имени: полное, короткое или слово области, без учёта регистра.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        let word = word.trim();
        Self::ALL.into_iter().find(|root| {
            word.eq_ignore_ascii_case(root.name()) || word.eq_ignore_ascii_case(root.short()) || root.scope().is_some_and(|scope| word.eq_ignore_ascii_case(scope))
        }).or_else(|| {
            if word.eq_ignore_ascii_case("sys") {
                Some(Self::System)
            } else if word.eq_ignore_ascii_case("builtin") || word.eq_ignore_ascii_case("defaults") {
                Some(Self::Builtin)
            } else {
                None
            }
        })
    }
}

// ---------------------------------------------------------------------------
// Типы значений
// ---------------------------------------------------------------------------

/// Как показать и править значение.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Multi,
    Number,
    Binary,
}

impl Kind {
    /// Что создаёт меню «Создать», по порядку.
    pub const NEW: [Self; 4] = [Self::Text, Self::Number, Self::Binary, Self::Multi];

    /// Подпись пункта «Создать» и заголовок окна правки.
    #[must_use]
    pub const fn caption(self) -> &'static str {
        match self {
            Self::Text => "Строковый параметр",
            Self::Multi => "Мультистроковый параметр",
            Self::Number => "Числовой параметр",
            Self::Binary => "Двоичный параметр",
        }
    }

    /// Значение нового параметра этого типа.
    #[must_use]
    pub const fn empty(self) -> &'static str {
        match self {
            Self::Text => "",
            Self::Multi => "\n",
            Self::Number => "0",
            Self::Binary => "hex:",
        }
    }
}

/// Тип значения, как его видит редактор.
#[must_use]
pub fn kind_of(value: &str) -> Kind {
    if value.contains('\n') {
        Kind::Multi
    } else if binary_bytes(value).is_some() {
        Kind::Binary
    } else if number_of(value).is_some() {
        Kind::Number
    } else {
        Kind::Text
    }
}

/// Имя типа в столбце «Тип».
#[must_use]
pub fn type_name(value: &str) -> &'static str {
    match kind_of(value) {
        Kind::Text => "REG_SZ",
        Kind::Multi => "REG_MULTI_SZ",
        Kind::Binary => "REG_BINARY",
        Kind::Number => match number_of(value) {
            Some(n) if (0..=i64::from(u32::MAX)).contains(&n) => "REG_DWORD",
            _ => "REG_QWORD",
        },
    }
}

/// Число из значения: десятичное целое ровно в том виде, в каком его
/// записали бы (`7`, `-5`; не `007`, не `+5`, не ` 7`).
#[must_use]
pub fn number_of(value: &str) -> Option<i64> {
    if value.is_empty() || value.len() > 20 {
        return None;
    }
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number: i64 = value.parse().ok()?;
    (number.to_string() == value).then_some(number)
}

/// Байты двоичного значения `hex:01,02,ff` (`hex:` — пусто).
#[must_use]
pub fn binary_bytes(value: &str) -> Option<Vec<u8>> {
    let rest = value.strip_prefix("hex:")?;
    if rest.is_empty() {
        return Some(Vec::new());
    }
    rest.split(',').map(|pair| if pair.len() == 2 && pair.bytes().all(|b| b.is_ascii_hexdigit()) { u8::from_str_radix(pair, 16).ok() } else { None }).collect()
}

/// Значение из байтов: `hex:01,02,ff`.
#[must_use]
pub fn binary_value(bytes: &[u8]) -> String {
    let mut out = String::from("hex:");
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Байты, набранные человеком: `01 02 FF`, `01,02,ff`, `0102ff`.
#[must_use]
pub fn parse_hex_text(text: &str) -> Option<Vec<u8>> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace() && *c != ',' && *c != '-').collect();
    if digits.len() % 2 != 0 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..digits.len()).step_by(2).map(|at| u8::from_str_radix(&digits[at..at + 2], 16).ok()).collect()
}

/// Байты для окна правки: `01 02 FF`.
#[must_use]
pub fn hex_text(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{byte:02X}"));
    }
    out
}

/// Число, набранное человеком: десятичное или шестнадцатеричное (`0x`
/// можно писать и в шестнадцатеричном режиме).
#[must_use]
pub fn parse_number(text: &str, hex: bool) -> Option<i64> {
    let text = text.trim();
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let lower = text.to_ascii_lowercase();
    let number = if let Some(digits) = lower.strip_prefix("0x") {
        i64::from_str_radix(digits, 16).ok()?
    } else if hex {
        i64::from_str_radix(&lower, 16).ok()?
    } else {
        lower.parse::<i64>().ok()?
    };
    Some(if negative { -number } else { number })
}

/// Число для поля ввода в выбранной системе.
#[must_use]
pub fn number_text(number: i64, hex: bool) -> String {
    if hex {
        if number < 0 { format!("-{:x}", number.unsigned_abs()) } else { format!("{number:x}") }
    } else {
        number.to_string()
    }
}

/// Столбец «Значение»: как regedit Windows.
#[must_use]
pub fn shown_value(value: &str) -> String {
    const MAX: usize = 240;
    let text = match kind_of(value) {
        Kind::Text => {
            if value.is_empty() {
                String::from("(пустая строка)")
            } else {
                String::from(value)
            }
        }
        Kind::Multi => value.lines().filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" "),
        Kind::Binary => {
            let bytes = binary_bytes(value).unwrap_or_default();
            if bytes.is_empty() { String::from("(двоичное значение нулевой длины)") } else { hex_text(&bytes).to_ascii_lowercase() }
        }
        Kind::Number => match number_of(value) {
            Some(n) if (0..=i64::from(u32::MAX)).contains(&n) => format!("0x{n:08x} ({n})"),
            Some(n) if n >= 0 => format!("0x{n:016x} ({n})"),
            Some(n) => format!("{n}"),
            None => String::from(value),
        },
    };
    if text.chars().count() > MAX {
        let mut cut: String = text.chars().take(MAX).collect();
        cut.push('…');
        cut
    } else {
        text
    }
}

// ---------------------------------------------------------------------------
// Имена
// ---------------------------------------------------------------------------

/// Имя раздела или параметра (кусок ключа между `/`).
#[must_use]
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && !name.contains('/') && store::valid_rest(name)
}

/// Почему имя не подходит; `None` — подходит. `top` — раздел верхнего
/// уровня (улей: имя файла).
#[must_use]
pub fn name_problem(name: &str, top: bool) -> Option<&'static str> {
    if name.trim().is_empty() {
        return Some("Имя не может быть пустым.");
    }
    if top {
        return (!store::valid_hive(name)).then_some("Раздел верхнего уровня — файл улья: только строчные латинские буквы, цифры, «-» и «_», до 32 знаков.");
    }
    if name.contains('/') || name.contains('=') {
        return Some("В имени не может быть знаков «/» и «=».");
    }
    if name.trim() != name {
        return Some("Имя не может начинаться или кончаться пробелом.");
    }
    if !valid_name(name) {
        return Some("Имя слишком длинное или с управляющими знаками.");
    }
    None
}

/// Последний кусок пути (`a/b/c` → `c`).
#[must_use]
pub fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Родитель пути (`a/b/c` → `a/b`, `a` → пусто).
#[must_use]
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(head, _)| head)
}

/// `раздел/имя`; у корня (пустой раздел) — само имя.
#[must_use]
pub fn join(section: &str, name: &str) -> String {
    if section.is_empty() { String::from(name) } else { format!("{section}/{name}") }
}

/// Свободное имя `<основа> #N` (как «Новый раздел #1» Windows); для улья —
/// `<основа>-N`.
#[must_use]
pub fn free_name(taken: &[String], base: &str, top: bool) -> String {
    for n in 1.. {
        let name = if top { format!("{base}-{n}") } else { format!("{base} #{n}") };
        if !taken.iter().any(|have| have.eq_ignore_ascii_case(&name)) {
            return name;
        }
    }
    unreachable!()
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
    names
}

// ---------------------------------------------------------------------------
// Дерево одной области
// ---------------------------------------------------------------------------

/// Все ключи одной области: полный ключ (`улей/путь`) → значение, и пустые
/// разделы, созданные в окне.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    pub map: BTreeMap<String, String>,
    pub empty: BTreeSet<String>,
}

impl Keys {
    /// Добавить улей по тексту его файла.
    pub fn add_hive(&mut self, hive: &str, text: &str) {
        for (rest, value) in store::parse(text) {
            self.map.insert(join(hive, &rest), value);
        }
    }

    /// Встроенные значения ядра.
    #[must_use]
    pub fn builtin() -> Self {
        let mut out = Self::default();
        for (key, value) in store::BUILTIN {
            out.map.entry(String::from(*key)).or_insert_with(|| String::from(*value));
        }
        out
    }

    /// Ключи под разделом (полные), по порядку.
    #[must_use]
    pub fn keys_under(&self, section: &str) -> Vec<String> {
        if section.is_empty() {
            return self.map.keys().cloned().collect();
        }
        let head = format!("{section}/");
        self.map.range(head.clone()..).take_while(|(key, _)| key.starts_with(&head)).map(|(key, _)| key.clone()).collect()
    }

    /// Есть ли такой раздел (с параметрами, подразделами или пустой).
    #[must_use]
    pub fn has_section(&self, section: &str) -> bool {
        if section.is_empty() {
            return true;
        }
        let head = format!("{section}/");
        self.map.range(head.clone()..).next().is_some_and(|(key, _)| key.starts_with(&head))
            || self.empty.iter().any(|empty| empty == section || empty.starts_with(&head))
    }

    /// Подразделы (имена) раздела; у корня (`""`) — ульи.
    #[must_use]
    pub fn subsections(&self, section: &str) -> Vec<String> {
        let head = if section.is_empty() { String::new() } else { format!("{section}/") };
        let mut names: BTreeSet<String> = BTreeSet::new();
        for (key, _) in self.map.range(head.clone()..).take_while(|(key, _)| key.starts_with(&head)) {
            if let Some((child, _)) = key[head.len()..].split_once('/') {
                names.insert(String::from(child));
            }
        }
        for empty in self.empty.iter().filter(|empty| empty.starts_with(&head) && empty.len() > head.len()) {
            let rest = &empty[head.len()..];
            names.insert(String::from(rest.split('/').next().unwrap_or(rest)));
        }
        sorted(names.into_iter().collect())
    }

    /// Параметры раздела: имя и значение, по имени.
    #[must_use]
    pub fn values(&self, section: &str) -> Vec<(String, String)> {
        if section.is_empty() {
            return Vec::new();
        }
        let head = format!("{section}/");
        let mut out: Vec<(String, String)> = self
            .map
            .range(head.clone()..)
            .take_while(|(key, _)| key.starts_with(&head))
            .filter(|(key, _)| !key[head.len()..].contains('/'))
            .map(|(key, value)| (String::from(&key[head.len()..]), value.clone()))
            .collect();
        out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then_with(|| a.0.cmp(&b.0)));
        out
    }

    /// Значение параметра `name` раздела `section`.
    #[must_use]
    pub fn value(&self, section: &str, name: &str) -> Option<&String> {
        self.map.get(&join(section, name))
    }

    /// Самый глубокий существующий раздел на пути `section`.
    #[must_use]
    pub fn deepest(&self, section: &str) -> String {
        let mut at = String::from(section);
        while !at.is_empty() && !self.has_section(&at) {
            at = String::from(parent(&at));
        }
        at
    }

    /// Разделы и параметры по порядку дерева: раздел, его параметры, его
    /// подразделы (так ищет regedit).
    #[must_use]
    pub fn walk(&self) -> Vec<(String, Option<String>)> {
        let mut out = Vec::new();
        self.walk_from("", &mut out);
        out
    }

    fn walk_from(&self, section: &str, out: &mut Vec<(String, Option<String>)>) {
        for child in self.subsections(section) {
            let path = join(section, &child);
            out.push((path.clone(), None));
            for (name, _) in self.values(&path) {
                out.push((path.clone(), Some(name)));
            }
            self.walk_from(&path, out);
        }
    }

    /// Пустые разделы, у которых появилось содержимое, больше не нужны.
    pub fn forget_filled(&mut self) {
        let map = &self.map;
        self.empty.retain(|empty| {
            let head = format!("{empty}/");
            !map.range(head.clone()..).next().is_some_and(|(key, _)| key.starts_with(&head))
        });
    }
}

// ---------------------------------------------------------------------------
// Переименование и удаление
// ---------------------------------------------------------------------------

/// Одна правка хранилища.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Set { root: Root, key: String, value: String },
    Remove { root: Root, key: String },
}

impl Change {
    #[must_use]
    pub fn root(&self) -> Root {
        match self {
            Self::Set { root, .. } | Self::Remove { root, .. } => *root,
        }
    }

    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Set { key, .. } | Self::Remove { key, .. } => key,
        }
    }

    /// Применить к копии области в окне.
    pub fn apply(&self, keys: &mut Keys) {
        match self {
            Self::Set { key, value, .. } => {
                keys.map.insert(key.clone(), value.clone());
            }
            Self::Remove { key, .. } => {
                keys.map.remove(key);
            }
        }
    }
}

/// Правки, переносящие раздел `from` в `to` (вместе с подразделами); ключи
/// — полные. Сначала все новые, потом удаление старых: оборвись запись на
/// середине — значение останется хотя бы под одним именем.
#[must_use]
pub fn move_section(keys: &Keys, root: Root, from: &str, to: &str) -> Vec<Change> {
    let mut sets = Vec::new();
    let mut removes = Vec::new();
    for key in keys.keys_under(from) {
        let rest = &key[from.len()..];
        let value = keys.map.get(&key).cloned().unwrap_or_default();
        sets.push(Change::Set { root, key: format!("{to}{rest}"), value });
        removes.push(Change::Remove { root, key });
    }
    sets.extend(removes);
    sets
}

/// Правки, удаляющие раздел `section` целиком.
#[must_use]
pub fn remove_section(keys: &Keys, root: Root, section: &str) -> Vec<Change> {
    keys.keys_under(section).into_iter().map(|key| Change::Remove { root, key }).collect()
}

/// Подходит ли полный ключ хранилищу (улей, длина, знаки).
#[must_use]
pub fn valid_key(key: &str) -> bool {
    store::split_key(key).is_some()
}

// ---------------------------------------------------------------------------
// Адресная строка
// ---------------------------------------------------------------------------

/// Слово перед корнями в адресной строке.
pub const COMPUTER: &str = "Компьютер";

/// Адрес раздела: `Компьютер\HKEY_CURRENT_USER\filetypes\.txt`; без корня —
/// `Компьютер`.
#[must_use]
pub fn address(root: Option<Root>, section: &str) -> String {
    let Some(root) = root else { return String::from(COMPUTER) };
    let mut out = format!("{COMPUTER}\\{}", root.name());
    for part in section.split('/').filter(|part| !part.is_empty()) {
        out.push('\\');
        out.push_str(part);
    }
    out
}

/// Разобрать адрес: `Компьютер\HKCU\filetypes`, `HKEY_LOCAL_MACHINE/net`,
/// `user/explorer`. `Some((None, ""))` — сам «Компьютер».
#[must_use]
pub fn parse_address(text: &str) -> Option<(Option<Root>, String)> {
    let mut parts: Vec<&str> = text.trim().split(['\\', '/']).map(str::trim).filter(|part| !part.is_empty()).collect();
    if parts.first().is_some_and(|first| first.eq_ignore_ascii_case("Computer") || *first == COMPUTER || first.to_lowercase() == COMPUTER.to_lowercase()) {
        parts.remove(0);
    }
    let Some(first) = parts.first() else { return Some((None, String::new())) };
    let root = Root::parse(first)?;
    Some((Some(root), parts[1..].join("/")))
}

// ---------------------------------------------------------------------------
// Поиск
// ---------------------------------------------------------------------------

/// Что искать («Найти», Ctrl+F).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Find {
    pub what: String,
    pub sections: bool,
    pub names: bool,
    pub data: bool,
    pub whole: bool,
}

impl Default for Find {
    fn default() -> Self {
        Self { what: String::new(), sections: true, names: true, data: true, whole: false }
    }
}

impl Find {
    fn hit(&self, text: &str) -> bool {
        let what = self.what.to_lowercase();
        let text = text.to_lowercase();
        if self.whole { text == what } else { text.contains(&what) }
    }

    /// Подходит ли место: раздел (`name == None`) или параметр.
    #[must_use]
    pub fn matches(&self, section: &str, name: Option<&str>, value: Option<&str>) -> bool {
        if self.what.is_empty() {
            return false;
        }
        match name {
            None => self.sections && self.hit(leaf(section)),
            Some(name) => (self.names && self.hit(name)) || (self.data && value.is_some_and(|value| self.hit(value))),
        }
    }
}

/// Место в дереве: корень, раздел, параметр.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub root: Root,
    pub section: String,
    pub name: Option<String>,
}

/// Три области вместе — то, что видно в окне.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    pub user: Keys,
    pub system: Keys,
    pub builtin: Keys,
}

impl Registry {
    #[must_use]
    pub fn keys(&self, root: Root) -> &Keys {
        match root {
            Root::User => &self.user,
            Root::System => &self.system,
            Root::Builtin => &self.builtin,
        }
    }

    pub fn keys_mut(&mut self, root: Root) -> &mut Keys {
        match root {
            Root::User => &mut self.user,
            Root::System => &mut self.system,
            Root::Builtin => &mut self.builtin,
        }
    }

    /// Следующее найденное после `from` (`None` — сначала) до конца дерева;
    /// `None` — поиск завершён.
    #[must_use]
    pub fn find_next(&self, find: &Find, from: Option<&Spot>) -> Option<Spot> {
        let mut passed = from.is_none();
        for root in Root::ALL {
            // Начало с самого корня: весь он - после.
            if from.is_some_and(|from| from.root == root && from.section.is_empty() && from.name.is_none()) {
                passed = true;
            }
            let keys = self.keys(root);
            for (section, name) in keys.walk() {
                if !passed {
                    if let Some(from) = from {
                        if from.root == root && from.section == section && from.name == name {
                            passed = true;
                        }
                    }
                    continue;
                }
                let value = name.as_deref().and_then(|name| keys.value(&section, name)).map(String::as_str);
                if find.matches(&section, name.as_deref(), value) {
                    return Some(Spot { root, section, name });
                }
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Экспорт и импорт
// ---------------------------------------------------------------------------

/// Ключ в строке `reg set`: в кавычках, если в нём пробел или он начинается
/// с кавычки.
fn quoted_key(key: &str) -> String {
    if !key.contains(' ') && !key.starts_with('"') {
        return String::from(key);
    }
    let mut out = String::from("\"");
    for ch in key.chars() {
        if ch == '"' || ch == '\\' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

/// Текст файла экспорта: `title` — что выгружено (адрес раздела);
/// `entries` — область, полный ключ, значение.
#[must_use]
pub fn export(title: &str, entries: &[(Root, String, String)]) -> String {
    let mut out = format!("# Реестр FossAi: {title} (Редактор реестра, FossAi)\n");
    out.push_str("# Ключи FossAi: вернуть - «Импорт» в редакторе реестра или выполнить строки в терминале (system - от root)\n");
    for (root, key, value) in entries {
        let Some(scope) = root.scope() else { continue };
        out.push_str(&format!("reg set {scope} {} {}\n", quoted_key(key), store::escape(value)));
    }
    out
}

/// Что нашлось в файле импорта.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub changes: Vec<Change>,
    /// Строки, которых импорт не понял (или ключ не подходит хранилищу).
    pub skipped: usize,
    /// Разделы реестра Wine (часть резервной копии «Программ и компонентов»).
    pub wine: usize,
}

/// Ключ в начале `text`: в кавычках или до пробела; ответ — ключ и остаток
/// после него.
fn take_key(text: &str) -> Option<(String, &str)> {
    if let Some(rest) = text.strip_prefix('"') {
        let mut key = String::new();
        let mut chars = rest.char_indices();
        while let Some((at, ch)) = chars.next() {
            match ch {
                '\\' => key.push(chars.next()?.1),
                '"' => return Some((key, &rest[at + 1..])),
                _ => key.push(ch),
            }
        }
        return None;
    }
    let end = text.find(' ').unwrap_or(text.len());
    Some((String::from(&text[..end]), &text[end..]))
}

/// Разобрать файл экспорта (или резервную копию «Программ и компонентов»).
#[must_use]
pub fn import(text: &str) -> Imported {
    let mut out = Imported::default();
    let mut wine = false;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        let bare = line.trim();
        if bare.is_empty() || bare.starts_with('#') || bare.starts_with(";;") {
            continue;
        }
        if bare.starts_with("WINE REGISTRY") {
            wine = true;
            continue;
        }
        let Some(rest) = line.trim_start().strip_prefix("reg ") else {
            if wine {
                if bare.starts_with('[') {
                    out.wine += 1;
                }
            } else {
                out.skipped += 1;
            }
            continue;
        };
        wine = false;
        let rest = rest.trim_start();
        let (verb, rest) = rest.split_once(' ').unwrap_or((rest, ""));
        let rest = rest.trim_start();
        let (root, rest) = match rest.split_once(' ').and_then(|(word, tail)| Some((Root::parse(word)?, tail))) {
            Some((root, tail)) if root != Root::Builtin => (root, tail.trim_start()),
            Some(_) => {
                out.skipped += 1;
                continue;
            }
            None => (Root::User, rest),
        };
        let Some((key, tail)) = take_key(rest) else {
            out.skipped += 1;
            continue;
        };
        if !valid_key(&key) {
            out.skipped += 1;
            continue;
        }
        match verb {
            "set" => {
                let value = store::unescape(tail.strip_prefix(' ').unwrap_or(tail));
                if value.len() > store::MAX_VALUE {
                    out.skipped += 1;
                    continue;
                }
                out.changes.push(Change::Set { root, key, value });
            }
            "rm" | "remove" | "del" if tail.trim().is_empty() => out.changes.push(Change::Remove { root, key }),
            _ => out.skipped += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Keys {
        let mut keys = Keys::default();
        keys.add_hive("explorer", "# c\nshow_hidden=1\npinned=/home/r|/tmp\n");
        keys.add_hive("filetypes", ".txt/default=/bin/notepad\n.txt/openwith/np=/bin/notepad\n.md/default=/bin/notepad\n");
        keys.add_hive("apps", "Demo App/caption=Демо\nlist=a\\nb\nraw=hex:01,ff\n");
        keys
    }

    #[test]
    fn the_tree_is_cut_by_slashes() {
        let keys = sample();
        assert_eq!(keys.subsections(""), ["apps", "explorer", "filetypes"]);
        assert_eq!(keys.subsections("filetypes"), [".md", ".txt"]);
        assert_eq!(keys.subsections("filetypes/.txt"), ["openwith"]);
        assert_eq!(keys.values("filetypes/.txt"), [(String::from("default"), String::from("/bin/notepad"))]);
        assert!(keys.values("filetypes").is_empty());
        assert_eq!(keys.values("explorer").len(), 2);
        assert!(keys.has_section("filetypes/.txt/openwith"));
        assert!(!keys.has_section("filetypes/.tx"));
        assert_eq!(keys.deepest("filetypes/.txt/nothing/deeper"), "filetypes/.txt");
        assert_eq!(keys.keys_under("filetypes/.txt"), ["filetypes/.txt/default", "filetypes/.txt/openwith/np"]);
    }

    #[test]
    fn empty_sections_live_until_filled() {
        let mut keys = sample();
        keys.empty.insert(String::from("filetypes/.txt/Новый раздел #1"));
        keys.empty.insert(String::from("newhive"));
        assert_eq!(keys.subsections("filetypes/.txt"), ["openwith", "Новый раздел #1"]);
        assert!(keys.subsections("").contains(&String::from("newhive")));
        assert!(keys.has_section("filetypes/.txt/Новый раздел #1"));
        keys.map.insert(String::from("newhive/x"), String::from("1"));
        keys.forget_filled();
        assert!(!keys.empty.contains("newhive"));
        assert!(keys.empty.contains("filetypes/.txt/Новый раздел #1"));
    }

    #[test]
    fn types_are_guessed_from_the_text() {
        assert_eq!(kind_of("1"), Kind::Number);
        assert_eq!(kind_of("-5"), Kind::Number);
        assert_eq!(kind_of("007"), Kind::Text);
        assert_eq!(kind_of("+5"), Kind::Text);
        assert_eq!(kind_of(""), Kind::Text);
        assert_eq!(kind_of("a\nb"), Kind::Multi);
        assert_eq!(kind_of("hex:01,ff"), Kind::Binary);
        assert_eq!(kind_of("hex:"), Kind::Binary);
        assert_eq!(kind_of("hex:1,ff"), Kind::Text);
        assert_eq!(type_name("1"), "REG_DWORD");
        assert_eq!(type_name("99999999999"), "REG_QWORD");
        assert_eq!(type_name("/bin/notepad"), "REG_SZ");
        assert_eq!(shown_value("1"), "0x00000001 (1)");
        assert_eq!(shown_value("hex:01,ff"), "01 ff");
        assert_eq!(shown_value("a\nb\n"), "a b");
        assert_eq!(shown_value(""), "(пустая строка)");
        for kind in Kind::NEW {
            assert_eq!(kind_of(kind.empty()), kind, "{kind:?}");
        }
    }

    #[test]
    fn numbers_and_bytes_round_trip() {
        assert_eq!(parse_number("ff", true), Some(255));
        assert_eq!(parse_number("0x10", false), Some(16));
        assert_eq!(parse_number("12", false), Some(12));
        assert_eq!(parse_number("-12", false), Some(-12));
        assert_eq!(parse_number("zz", true), None);
        assert_eq!(number_text(255, true), "ff");
        assert_eq!(number_text(-255, true), "-ff");
        assert_eq!(parse_number(&number_text(-255, true), true), Some(-255));
        assert_eq!(parse_hex_text("01 02 FF"), Some(alloc::vec![1, 2, 255]));
        assert_eq!(parse_hex_text("0102ff"), Some(alloc::vec![1, 2, 255]));
        assert_eq!(parse_hex_text("1"), None);
        assert_eq!(binary_value(&[1, 2, 255]), "hex:01,02,ff");
        assert_eq!(binary_bytes(&binary_value(&[0, 9])), Some(alloc::vec![0, 9]));
        assert_eq!(hex_text(&[10, 255]), "0A FF");
    }

    #[test]
    fn names_follow_the_store() {
        assert_eq!(name_problem("Новый раздел #1", false), None);
        assert!(name_problem("a/b", false).is_some());
        assert!(name_problem("a=b", false).is_some());
        assert!(name_problem(" a", false).is_some());
        assert!(name_problem("", false).is_some());
        assert_eq!(name_problem("my-hive", true), None);
        assert!(name_problem("My Hive", true).is_some());
        let taken = [String::from("Новый раздел #1")];
        assert_eq!(free_name(&taken, "Новый раздел", false), "Новый раздел #2");
        assert_eq!(free_name(&[], "new", true), "new-1");
    }

    #[test]
    fn moving_and_removing_sections() {
        let keys = sample();
        let plan = move_section(&keys, Root::User, "filetypes/.txt", "filetypes/.text");
        assert_eq!(plan.len(), 4);
        assert_eq!(plan[0], Change::Set { root: Root::User, key: String::from("filetypes/.text/default"), value: String::from("/bin/notepad") });
        assert!(matches!(&plan[3], Change::Remove { key, .. } if key == "filetypes/.txt/openwith/np"));
        // `.txt` не задевает соседа с тем же началом.
        let mut keys = keys;
        keys.map.insert(String::from("filetypes/.txtx/default"), String::from("x"));
        assert_eq!(remove_section(&keys, Root::User, "filetypes/.txt").len(), 2);
        for change in &plan {
            change.apply(&mut keys);
        }
        assert!(!keys.has_section("filetypes/.txt"));
        assert_eq!(keys.value("filetypes/.text", "default").map(String::as_str), Some("/bin/notepad"));
    }

    #[test]
    fn the_address_bar_reads_windows_and_store_paths() {
        assert_eq!(address(Some(Root::User), "filetypes/.txt"), "Компьютер\\HKEY_CURRENT_USER\\filetypes\\.txt");
        assert_eq!(address(None, ""), "Компьютер");
        assert_eq!(parse_address("Компьютер\\HKEY_CURRENT_USER\\filetypes\\.txt"), Some((Some(Root::User), String::from("filetypes/.txt"))));
        assert_eq!(parse_address("hklm/net"), Some((Some(Root::System), String::from("net"))));
        assert_eq!(parse_address("computer\\HKCU"), Some((Some(Root::User), String::new())));
        assert_eq!(parse_address("system\\explorer\\"), Some((Some(Root::System), String::from("explorer"))));
        assert_eq!(parse_address("  "), Some((None, String::new())));
        assert_eq!(parse_address("HKEY_NOWHERE\\x"), None);
        let (root, section) = parse_address(&address(Some(Root::Builtin), "shell/file")).unwrap();
        assert_eq!((root, section.as_str()), (Some(Root::Builtin), "shell/file"));
    }

    #[test]
    fn find_walks_in_tree_order_and_stops_at_the_end() {
        let registry = Registry { user: sample(), system: Keys::default(), builtin: Keys::builtin() };
        let find = Find { what: String::from("notepad"), ..Find::default() };
        let first = registry.find_next(&find, None).unwrap();
        assert_eq!((first.root, first.section.as_str(), first.name.as_deref()), (Root::User, "filetypes/.md", Some("default")));
        let second = registry.find_next(&find, Some(&first)).unwrap();
        assert_eq!((second.section.as_str(), second.name.as_deref()), ("filetypes/.txt", Some("default")));
        let third = registry.find_next(&find, Some(&second)).unwrap();
        assert_eq!((third.section.as_str(), third.name.as_deref()), ("filetypes/.txt/openwith", Some("np")));
        // Дальше встроенных с «notepad» нет — поиск завершён.
        assert_eq!(registry.find_next(&find, Some(&third)), None);
        // С корня HKEY_CURRENT_USER (адресная строка `HKCU`) - его же разделы.
        let root = Spot { root: Root::User, section: String::new(), name: None };
        assert_eq!(registry.find_next(&find, Some(&root)), Some(first.clone()));
        let sections = Find { what: String::from("openwith"), names: false, data: false, ..Find::default() };
        let hit = registry.find_next(&sections, None).unwrap();
        assert_eq!((hit.section.as_str(), hit.name), ("filetypes/.txt/openwith", None));
        let whole = Find { what: String::from("archiver"), whole: true, sections: false, data: false, ..Find::default() };
        let hit = registry.find_next(&whole, None).unwrap();
        assert_eq!(hit.root, Root::Builtin);
        assert_eq!(hit.name.as_deref(), Some("archiver"));
    }

    #[test]
    fn export_and_import_round_trip() {
        let entries = alloc::vec![
            (Root::User, String::from("apps/Demo App/caption"), String::from("Демо")),
            (Root::User, String::from("apps/list"), String::from("a\nb\\c")),
            (Root::System, String::from("explorer/empty"), String::new()),
            (Root::Builtin, String::from("apps/x"), String::from("skipped")),
        ];
        let text = export("Компьютер\\HKEY_CURRENT_USER\\apps", &entries);
        assert!(text.starts_with("# "));
        assert!(text.contains("reg set user \"apps/Demo App/caption\" Демо\n"));
        assert!(text.contains("reg set user apps/list a\\nb\\\\c\n"));
        let back = import(&text);
        assert_eq!(back.skipped, 0);
        assert_eq!(back.changes.len(), 3);
        for (change, (root, key, value)) in back.changes.iter().zip(&entries) {
            assert_eq!(change, &Change::Set { root: *root, key: key.clone(), value: value.clone() });
        }
    }

    /// Резервная копия «Программ и компонентов» (appwiz `registry_backup`):
    /// ключи FossAi возвращаются, реестр Wine только считается.
    #[test]
    fn the_appwiz_backup_imports() {
        let backup = "# Резервная копия реестра: «Демо» (Программы и компоненты, FossAi)\n\
# Ключи FossAi: вернуть - выполнить строки в терминале (system - от root)\n\
reg set system apps/demo/caption Демо программа\n\
reg set user filetypes/.dem/default /opt/demo/bin/demo\n\
# Реестр Wine: вернуть - wine regedit <этот файл> (по одному разделу на префикс)\n\
;; /home/r/.proton/system.reg\n\
WINE REGISTRY Version 2\n\
[Software\\\\Demo] 1700000000\n\
\"x\"=\"y\"\n\
\n\
[Software\\\\Demo\\\\Sub] 1700000000\n";
        let got = import(backup);
        assert_eq!(got.skipped, 0);
        assert_eq!(got.wine, 2);
        assert_eq!(
            got.changes,
            [
                Change::Set { root: Root::System, key: String::from("apps/demo/caption"), value: String::from("Демо программа") },
                Change::Set { root: Root::User, key: String::from("filetypes/.dem/default"), value: String::from("/opt/demo/bin/demo") },
            ]
        );
        let other = import("reg rm system apps/demo/caption\nreg set Bad/key v\nnonsense\nreg set defaults apps/x 1\nreg set explorer/x 1\n");
        assert_eq!(other.changes, [Change::Remove { root: Root::System, key: String::from("apps/demo/caption") }, Change::Set { root: Root::User, key: String::from("explorer/x"), value: String::from("1") }]);
        assert_eq!(other.skipped, 3);
    }
}
