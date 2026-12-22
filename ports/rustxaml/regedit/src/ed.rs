// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Состояние «Редактора реестра»: что загружено, где стоит выбор, какое окно
//! правки открыто, что ждёт администратора. Решения без файлов —
//! `sysconf::regedit`; здесь чтение ульев, запись через ядро и помощник от
//! root для системной области.

use std::collections::BTreeSet;
use std::fs;

use sysconf::regedit::{self as re, Change, Find, Keys, Kind, Registry, Root, Spot};
use sysconf::store;

use crate::sys::{self, println};

/// Системные ульи и эталоны образа.
const SYSTEM_DIR: &str = "/etc/registry";
const DEFAULTS_DIR: &str = "/usr/share/defaults/etc/registry";
/// Самый большой файл улья, который читается (как у ядра).
const LIMIT: u64 = 1 << 20;

/// Что спрашивает окно поверх.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Dialog {
    #[default]
    None,
    /// Правка значения.
    Edit { root: Root, section: String, name: String, kind: Kind },
    /// Имя нового или переименуемого.
    Name(Naming),
    /// «Да / Нет».
    Confirm { purpose: Confirming, title: String, text: String },
    Find,
    Message { title: String, text: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Naming {
    NewSection,
    NewValue(Kind),
    RenameSection,
    RenameValue(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirming {
    DeleteSection,
    DeleteValue(String),
}

/// Правки системной области, ждущие администратора.
pub struct Pending {
    job: String,
    started: bool,
    after: Option<Spot>,
    what: String,
}

#[derive(Default)]
pub struct Ed {
    pub registry: Registry,
    /// Раскрытые ветки: корень (`None` — «Компьютер») и раздел.
    pub open: BTreeSet<(Option<Root>, String)>,
    /// Выбранный корень (`None` — «Компьютер») и раздел.
    pub root: Option<Root>,
    pub section: String,
    /// Выбранный параметр справа.
    pub value: Option<String>,
    pub find: Find,
    found: Option<Spot>,
    pub status: String,
    pub dialog: Dialog,
    pending: Option<Pending>,
    /// Дереву нужно показать выбранное (переход не мышью).
    pub reveal: bool,
    home: String,
}

/// Улья одного каталога: `<имя>.reg` (или недописанный `.reg.new`).
fn read_dir_hives(dir: &str, keys: &mut Keys, skip: &BTreeSet<String>) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let Ok(entries) = fs::read_dir(dir) else { return seen };
    let mut names: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for name in &names {
        let hive = if let Some(hive) = name.strip_suffix(".reg") {
            hive
        } else if let Some(hive) = name.strip_suffix(".reg.new") {
            if names.iter().any(|n| n == &format!("{hive}.reg")) {
                continue;
            }
            hive
        } else {
            continue;
        };
        if !store::valid_hive(hive) || skip.contains(hive) || seen.contains(hive) {
            continue;
        }
        let path = format!("{dir}/{name}");
        if fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > LIMIT {
            println(&format!("regedit: {path} is larger than 1 MiB, skipped"));
            continue;
        }
        if let Ok(text) = fs::read_to_string(&path) {
            keys.add_hive(hive, &text);
            seen.insert(String::from(hive));
        }
    }
    seen
}

impl Ed {
    pub fn new() -> Self {
        let home = std::env::var("HOME").ok().filter(|h| h.starts_with('/')).unwrap_or_else(|| String::from(if sys::uid() == 0 { "/root" } else { "/home" }));
        let mut ed = Self {
            registry: Registry::default(),
            open: BTreeSet::new(),
            root: Some(Root::User),
            section: String::new(),
            value: None,
            find: Find::default(),
            found: None,
            status: String::new(),
            dialog: Dialog::None,
            pending: None,
            reveal: true,
            home,
        };
        ed.open.insert((None, String::new()));
        ed.open.insert((Some(Root::User), String::new()));
        ed.reload();
        ed
    }

    /// Перечитать области с диска; пустые разделы окна остаются.
    pub fn reload(&mut self) {
        let mut user = Keys { empty: std::mem::take(&mut self.registry.user.empty), ..Keys::default() };
        read_dir_hives(&format!("{}/.config/registry", self.home), &mut user, &BTreeSet::new());
        let mut system = Keys { empty: std::mem::take(&mut self.registry.system.empty), ..Keys::default() };
        let have = read_dir_hives(SYSTEM_DIR, &mut system, &BTreeSet::new());
        read_dir_hives(DEFAULTS_DIR, &mut system, &have);
        user.forget_filled();
        system.forget_filled();
        self.registry = Registry { user, system, builtin: Keys::builtin() };
        if let Some(root) = self.root {
            let keys = self.registry.keys(root);
            if !keys.has_section(&self.section) {
                self.section = keys.deepest(&self.section);
                self.value = None;
            }
        }
        if let (Some(root), Some(name)) = (self.root, &self.value) {
            if self.registry.keys(root).value(&self.section, name).is_none() {
                self.value = None;
            }
        }
        println(&format!(
            "regedit: loaded user {} key(s), system {}, built in {}",
            self.registry.user.map.len(),
            self.registry.system.map.len(),
            self.registry.builtin.map.len()
        ));
    }

    pub fn is_open(&self, root: Option<Root>, section: &str) -> bool {
        self.open.contains(&(root, String::from(section)))
    }

    pub fn set_open(&mut self, root: Option<Root>, section: &str, on: bool) {
        if on {
            self.open.insert((root, String::from(section)));
        } else {
            self.open.remove(&(root, String::from(section)));
        }
    }

    /// Адрес выбранного раздела.
    pub fn address(&self) -> String {
        re::address(self.root, &self.section)
    }

    /// Выбрать раздел (и раскрыть путь к нему); в журнал — если он другой.
    pub fn select(&mut self, root: Option<Root>, section: &str) {
        if self.select_quiet(root, section) {
            println(&format!("regedit: at {} ({} value(s))", self.address(), self.values().len()));
        }
    }

    /// Выбрать раздел без строки журнала; `true` — он другой.
    fn select_quiet(&mut self, root: Option<Root>, section: &str) -> bool {
        let changed = self.root != root || self.section != section;
        self.root = root;
        self.section = String::from(section);
        self.set_open(None, "", true);
        if let Some(root) = root {
            self.set_open(Some(root), "", true);
            let mut at = String::from(re::parent(section));
            while !at.is_empty() {
                self.set_open(Some(root), &at, true);
                at = String::from(re::parent(&at));
            }
        }
        if changed {
            self.value = None;
        }
        changed
    }

    /// Перейти по адресной строке; `false` — такого корня нет.
    pub fn go(&mut self, text: &str) -> bool {
        let Some((root, section)) = re::parse_address(text) else {
            self.status = format!("Нет такого корня: «{}»", text.trim());
            println(&format!("regedit: address '{}' not found", text.trim()));
            return false;
        };
        let found = root.map_or(String::new(), |root| self.registry.keys(root).deepest(&section));
        if found != section {
            self.status = format!("Раздела «{section}» нет — открыт ближайший существующий");
        } else {
            self.status.clear();
        }
        self.select_quiet(root, &found);
        println(&format!("regedit: at {} ({} value(s))", self.address(), self.values().len()));
        self.reveal = true;
        true
    }

    /// Параметры выбранного раздела.
    pub fn values(&self) -> Vec<(String, String)> {
        match self.root {
            Some(root) => self.registry.keys(root).values(&self.section),
            None => Vec::new(),
        }
    }

    pub fn writable(&self) -> bool {
        matches!(self.root, Some(Root::User | Root::System))
    }

    /// Работа идёт (окно UAC, помощник).
    pub fn working(&self) -> bool {
        self.pending.is_some()
    }

    /// Нельзя править здесь: сказать почему. `true` — можно.
    fn may_change(&mut self) -> bool {
        if self.working() {
            self.status = String::from("Подождите: предыдущее изменение ещё не записано");
            return false;
        }
        match self.root {
            Some(Root::User | Root::System) => true,
            Some(Root::Builtin) => {
                self.dialog = Dialog::Message {
                    title: String::from("Только чтение"),
                    text: String::from("Встроенные значения меняются не здесь: создайте параметр с тем же путём в HKEY_CURRENT_USER или HKEY_LOCAL_MACHINE — он перекроет встроенный."),
                };
                false
            }
            None => {
                self.status = String::from("Выберите раздел в HKEY_CURRENT_USER или HKEY_LOCAL_MACHINE");
                false
            }
        }
    }

    // ---- Окна вопросов ----

    pub fn ask_new_section(&mut self) {
        if !self.may_change() {
            return;
        }
        self.dialog = Dialog::Name(Naming::NewSection);
    }

    pub fn ask_new_value(&mut self, kind: Kind) {
        if !self.may_change() {
            return;
        }
        if self.section.is_empty() {
            self.status = String::from("Параметр живёт в разделе: сначала выберите или создайте раздел");
            return;
        }
        self.dialog = Dialog::Name(Naming::NewValue(kind));
    }

    /// Имя, которое окно предлагает сначала.
    pub fn suggested_name(&self) -> String {
        let Some(root) = self.root else { return String::new() };
        let keys = self.registry.keys(root);
        match &self.dialog {
            Dialog::Name(Naming::NewSection) => re::free_name(&keys.subsections(&self.section), if self.section.is_empty() { "new" } else { "Новый раздел" }, self.section.is_empty()),
            Dialog::Name(Naming::NewValue(_)) => {
                let taken: Vec<String> = keys.values(&self.section).into_iter().map(|(n, _)| n).collect();
                re::free_name(&taken, "Новый параметр", false)
            }
            Dialog::Name(Naming::RenameSection) => String::from(re::leaf(&self.section)),
            Dialog::Name(Naming::RenameValue(name)) => name.clone(),
            _ => String::new(),
        }
    }

    pub fn ask_rename(&mut self, value_pane: bool) {
        if !self.may_change() {
            return;
        }
        match (&self.value, value_pane) {
            (Some(name), true) => self.dialog = Dialog::Name(Naming::RenameValue(name.clone())),
            _ if self.section.is_empty() => self.status = String::from("Корень не переименовывается"),
            _ => self.dialog = Dialog::Name(Naming::RenameSection),
        }
    }

    pub fn ask_delete(&mut self, value_pane: bool) {
        if !self.may_change() {
            return;
        }
        match (&self.value, value_pane) {
            (Some(name), true) => {
                self.dialog = Dialog::Confirm {
                    purpose: Confirming::DeleteValue(name.clone()),
                    title: String::from("Подтверждение удаления параметра"),
                    text: format!("Удаление некоторых параметров может нарушить работу системы. Удалить параметр «{name}»?"),
                };
            }
            _ if self.section.is_empty() => self.status = String::from("Корень не удаляется"),
            _ => {
                let count = self.registry.keys(self.root.expect("may_change")).keys_under(&self.section).len();
                self.dialog = Dialog::Confirm {
                    purpose: Confirming::DeleteSection,
                    title: String::from("Подтверждение удаления раздела"),
                    text: format!("Удалить раздел «{}» со всеми подразделами? Параметров в нём: {count}.", re::leaf(&self.section)),
                };
            }
        }
    }

    pub fn ask_edit(&mut self) {
        let (Some(root), Some(name)) = (self.root, self.value.clone()) else { return };
        let Some(value) = self.registry.keys(root).value(&self.section, &name) else { return };
        let kind = re::kind_of(value);
        self.dialog = Dialog::Edit { root, section: self.section.clone(), name, kind };
    }

    pub fn ask_find(&mut self) {
        self.dialog = Dialog::Find;
    }

    pub fn close_dialog(&mut self) {
        self.dialog = Dialog::None;
    }

    // ---- Ответы окон ----

    /// Имя введено. `Err` — сказать в окне, почему не подходит.
    pub fn named(&mut self, name: &str) -> Result<(), String> {
        let Dialog::Name(naming) = self.dialog.clone() else { return Ok(()) };
        let Some(root) = self.root else { return Ok(()) };
        let top = match naming {
            Naming::NewSection => self.section.is_empty(),
            Naming::RenameSection => re::parent(&self.section).is_empty(),
            _ => false,
        };
        if let Some(problem) = re::name_problem(name, top) {
            return Err(String::from(problem));
        }
        let keys = self.registry.keys(root).clone();
        match naming {
            Naming::NewSection => {
                let path = re::join(&self.section, name);
                if keys.has_section(&path) {
                    return Err(format!("Раздел «{name}» уже есть."));
                }
                if !re::valid_key(&re::join(&path, "x")) {
                    return Err(String::from("Путь получится слишком длинным."));
                }
                self.dialog = Dialog::None;
                self.registry.keys_mut(root).empty.insert(path.clone());
                println(&format!("regedit: new section {}", re::address(Some(root), &path)));
                self.status = String::from("Раздел сохранится, когда в нём появится параметр");
                self.select(Some(root), &path);
                self.reveal = true;
            }
            Naming::NewValue(kind) => {
                let key = re::join(&self.section, name);
                if keys.map.contains_key(&key) {
                    return Err(format!("Параметр «{name}» уже есть."));
                }
                if !re::valid_key(&key) {
                    return Err(String::from("Ключ получится слишком длинным."));
                }
                self.dialog = Dialog::None;
                self.value = Some(String::from(name));
                let after = Spot { root, section: self.section.clone(), name: Some(String::from(name)) };
                self.commit(root, vec![Change::Set { root, key, value: String::from(kind.empty()) }], Some(after), &format!("new {:?} value '{name}'", kind));
            }
            Naming::RenameValue(old) => {
                if old == name {
                    self.dialog = Dialog::None;
                    return Ok(());
                }
                let key = re::join(&self.section, name);
                if keys.map.contains_key(&key) {
                    return Err(format!("Параметр «{name}» уже есть."));
                }
                if !re::valid_key(&key) {
                    return Err(String::from("Ключ получится слишком длинным."));
                }
                let value = keys.value(&self.section, &old).cloned().unwrap_or_default();
                self.dialog = Dialog::None;
                let changes = vec![Change::Set { root, key, value }, Change::Remove { root, key: re::join(&self.section, &old) }];
                self.value = Some(String::from(name));
                let after = Spot { root, section: self.section.clone(), name: Some(String::from(name)) };
                self.commit(root, changes, Some(after), &format!("rename value '{old}' -> '{name}'"));
            }
            Naming::RenameSection => {
                let from = self.section.clone();
                let to = re::join(re::parent(&from), name);
                if to == from {
                    self.dialog = Dialog::None;
                    return Ok(());
                }
                if keys.has_section(&to) {
                    return Err(format!("Раздел «{name}» уже есть."));
                }
                let plan = re::move_section(&keys, root, &from, &to);
                if plan.iter().any(|c| !re::valid_key(c.key())) {
                    return Err(String::from("Ключи получатся слишком длинными."));
                }
                self.dialog = Dialog::None;
                // Пустые разделы окна — тоже под новое имя.
                let head = format!("{from}/");
                let empties: Vec<String> = keys.empty.iter().filter(|e| **e == from || e.starts_with(&head)).cloned().collect();
                let target = self.registry.keys_mut(root);
                for e in empties {
                    target.empty.remove(&e);
                    target.empty.insert(format!("{to}{}", &e[from.len()..]));
                }
                let after = Spot { root, section: to.clone(), name: None };
                if plan.is_empty() {
                    println(&format!("regedit: renamed empty section to {}", re::address(Some(root), &to)));
                    self.select(Some(root), &to);
                    self.reveal = true;
                } else {
                    self.commit(root, plan, Some(after), &format!("rename section '{from}' -> '{to}'"));
                }
            }
        }
        Ok(())
    }

    /// Новое значение из окна правки (уже в виде строки хранилища).
    pub fn edited(&mut self, value: String) -> Result<(), String> {
        let Dialog::Edit { root, section, name, .. } = self.dialog.clone() else { return Ok(()) };
        if value.len() > store::MAX_VALUE {
            return Err(format!("Значение длиннее {} байт.", store::MAX_VALUE));
        }
        self.dialog = Dialog::None;
        if self.registry.keys(root).value(&section, &name) == Some(&value) {
            return Ok(());
        }
        let key = re::join(&section, &name);
        let after = Spot { root, section, name: Some(name.clone()) };
        self.commit(root, vec![Change::Set { root, key, value }], Some(after), &format!("set '{name}'"));
        Ok(())
    }

    pub fn confirmed(&mut self) {
        let Dialog::Confirm { purpose, .. } = self.dialog.clone() else { return };
        self.dialog = Dialog::None;
        let Some(root) = self.root else { return };
        match purpose {
            Confirming::DeleteValue(name) => {
                let after = Spot { root, section: self.section.clone(), name: None };
                self.value = None;
                self.commit(root, vec![Change::Remove { root, key: re::join(&self.section, &name) }], Some(after), &format!("delete value '{name}'"));
            }
            Confirming::DeleteSection => {
                let section = self.section.clone();
                let keys = self.registry.keys(root).clone();
                let plan = re::remove_section(&keys, root, &section);
                let head = format!("{section}/");
                self.registry.keys_mut(root).empty.retain(|e| *e != section && !e.starts_with(&head));
                let parent = String::from(re::parent(&section));
                let after = Spot { root, section: parent.clone(), name: None };
                if plan.is_empty() {
                    println(&format!("regedit: deleted empty section {}", re::address(Some(root), &section)));
                    self.select(Some(root), &parent);
                    self.reveal = true;
                } else {
                    self.commit(root, plan, Some(after), &format!("delete section '{section}'"));
                }
            }
        }
    }

    // ---- Запись ----

    /// Записать правки. Пользовательская область и root — сразу; системная
    /// без root — заданием помощнику после окна UAC.
    pub fn commit(&mut self, root: Root, changes: Vec<Change>, after: Option<Spot>, what: &str) {
        let Some(scope) = root.scope() else { return };
        if root == Root::System && sys::uid() != 0 {
            match write_job(&changes) {
                Some(job) => {
                    println(&format!("regedit: {what}: {} system change(s) need the administrator", changes.len()));
                    self.status = String::from("Нужны права администратора: подтвердите в окне контроля учётных записей");
                    self.pending = Some(Pending { job, started: false, after, what: String::from(what) });
                    self.drive();
                }
                None => self.status = String::from("Не удалось записать задание в /tmp"),
            }
            return;
        }
        let mut failed = Vec::new();
        for change in &changes {
            let result = match change {
                Change::Set { key, value, .. } => sys::reg_set(scope, key, value),
                Change::Remove { key, .. } => sys::reg_remove(scope, key),
            };
            if let Err(code) = result {
                failed.push(format!("{}: {}", change.key(), sys::error_text(code)));
            }
        }
        self.finish(what, changes.len(), &failed, after);
    }

    fn finish(&mut self, what: &str, total: usize, failed: &[String], after: Option<Spot>) {
        self.reload();
        if failed.is_empty() {
            println(&format!("regedit: {what}: {total} change(s) written"));
            self.status = format!("Записано изменений: {total}");
        } else {
            println(&format!("regedit: {what}: {} of {total} change(s) FAILED: {}", failed.len(), failed.join("; ")));
            self.dialog = Dialog::Message { title: String::from("Не удалось записать"), text: failed.join("\n") };
        }
        if let Some(spot) = after {
            self.select(Some(spot.root), &self.registry.keys(spot.root).deepest(&spot.section));
            self.value = spot.name.filter(|n| self.registry.keys(spot.root).value(&self.section, n).is_some());
            self.reveal = true;
        }
    }

    /// Шаг фоновой работы (таймер окна). `true` — что-то изменилось.
    pub fn drive(&mut self) -> bool {
        let Some(pending) = self.pending.as_mut() else { return false };
        if !pending.started {
            match elevate(&pending.job) {
                Ok(true) => {
                    pending.started = true;
                    println("regedit: the system helper started");
                    self.status = String::from("Записывается…");
                    return true;
                }
                Ok(false) => return false,
                Err(why) => {
                    let _ = fs::remove_file(&pending.job);
                    println(&format!("regedit: {}: refused: {why}", pending.what));
                    self.status = format!("Не записано: {why}");
                    self.pending = None;
                    return true;
                }
            }
        }
        let out = format!("{}.out", pending.job);
        let Ok(text) = fs::read_to_string(&out) else { return false };
        if !text.lines().any(|l| l == "done") {
            return false;
        }
        let _ = fs::remove_file(&out);
        let pending = self.pending.take().expect("есть");
        let total = text.lines().filter(|l| l.starts_with("ok\t") || l.starts_with("fail\t")).count();
        let failed: Vec<String> = text.lines().filter_map(|l| l.strip_prefix("fail\t")).map(|l| l.replace('\t', ": ")).collect();
        self.finish(&pending.what, total, &failed, pending.after);
        true
    }

    // ---- Поиск ----

    /// Найти далее (F3). `true` — нашлось.
    pub fn find_next(&mut self) -> bool {
        if self.find.what.is_empty() {
            self.dialog = Dialog::Find;
            return false;
        }
        let from = match self.root {
            Some(root) => Some(Spot { root, section: self.section.clone(), name: self.value.clone() }),
            None => self.found.clone(),
        };
        match self.registry.find_next(&self.find, from.as_ref()) {
            Some(spot) => {
                self.select(Some(spot.root), &spot.section);
                self.value = spot.name.clone();
                self.reveal = true;
                println(&format!("regedit: found {}{}", re::address(Some(spot.root), &spot.section), spot.name.as_deref().map(|n| format!(" [{n}]")).unwrap_or_default()));
                self.status = format!("Найдено: «{}»", self.find.what);
                self.found = Some(spot);
                true
            }
            None => {
                println(&format!("regedit: search for '{}' finished", self.find.what));
                self.found = None;
                self.dialog = Dialog::Message { title: String::from("Редактор реестра"), text: String::from("Поиск в реестре завершён.") };
                false
            }
        }
    }

    // ---- Экспорт и импорт ----

    /// Что выгружается: выбранная ветвь (у «Компьютера» — обе области).
    pub fn export_entries(&self) -> Vec<(Root, String, String)> {
        let mut out = Vec::new();
        let roots: Vec<Root> = match self.root {
            Some(Root::Builtin) => Vec::new(),
            Some(root) => vec![root],
            None => vec![Root::User, Root::System],
        };
        for root in roots {
            let keys = self.registry.keys(root);
            let section = if self.root.is_some() { self.section.as_str() } else { "" };
            for key in keys.keys_under(section) {
                let value = keys.map.get(&key).cloned().unwrap_or_default();
                out.push((root, key, value));
            }
        }
        out
    }

    /// Выгрузить в файл; ответ — сколько ключей.
    pub fn export_to(&mut self, path: &str) -> Result<usize, String> {
        let entries = self.export_entries();
        let text = re::export(&self.address(), &entries);
        fs::write(path, text).map_err(|e| format!("файл не записался: {e}"))?;
        println(&format!("regedit: exported {} key(s) of {} to {path}", entries.len(), self.address()));
        self.status = format!("Выгружено ключей: {} → {path}", entries.len());
        Ok(entries.len())
    }

    /// Загрузить файл: пользовательское — сразу, системное — через администратора.
    pub fn import_from(&mut self, path: &str) -> Result<(), String> {
        let text = fs::read_to_string(path).map_err(|e| format!("файл не читается: {e}"))?;
        let got = re::import(&text);
        println(&format!("regedit: import {path}: {} change(s), {} skipped, {} Wine section(s)", got.changes.len(), got.skipped, got.wine));
        if got.changes.is_empty() {
            return Err(String::from("В файле нет ключей FossAi (строк reg set)."));
        }
        let mut notes = Vec::new();
        if got.skipped > 0 {
            notes.push(format!("непонятных строк пропущено: {}", got.skipped));
        }
        if got.wine > 0 {
            notes.push(format!("разделов реестра Wine: {} — их возвращает wine regedit", got.wine));
        }
        let (user, system): (Vec<Change>, Vec<Change>) = got.changes.into_iter().partition(|c| c.root() == Root::User);
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        if !user.is_empty() {
            self.commit(Root::User, user, None, &format!("import user part of {name}"));
        }
        if !system.is_empty() {
            self.commit(Root::System, system, None, &format!("import system part of {name}"));
        }
        if !notes.is_empty() {
            self.status = format!("{} · {}", self.status, notes.join(" · "));
        }
        Ok(())
    }

    /// Запомнить последний раздел (`regedit/lastkey`, как LastKey Windows).
    pub fn remember(&self) {
        let _ = sys::reg_set("user", "regedit/lastkey", &self.address());
    }
}

// ---------------------------------------------------------------------------
// Помощник от root
// ---------------------------------------------------------------------------

/// Задание помощнику: `set\tключ\tзначение` (значение — `store::escape`) и
/// `rm\tключ` по строке.
fn write_job(changes: &[Change]) -> Option<String> {
    let job = format!("/tmp/regedit-{}.job", sys::pid());
    let mut text = String::new();
    for change in changes {
        match change {
            Change::Set { key, value, .. } => text.push_str(&format!("set\t{key}\t{}\n", store::escape(value))),
            Change::Remove { key, .. } => text.push_str(&format!("rm\t{key}\n")),
        }
    }
    let _ = fs::remove_file(format!("{job}.out"));
    fs::write(&job, text).ok()?;
    Some(job)
}

/// Попросить ядро запустить помощника от root. `Ok(false)` — человек ещё не
/// ответил.
fn elevate(job: &str) -> Result<bool, String> {
    let line = format!("/bin/regedit --system {job}");
    if sys::uid() == 0 {
        let id = sys::spawn(&line);
        return if id >= 0 { Ok(true) } else { Err(format!("помощник не запустился (код {id})")) };
    }
    match sys::kernel_command(&format!("elevate {line}")) {
        Err(user_abi::ERR_AGAIN) => Ok(false),
        Err(user_abi::ERR_PERMISSION) => Err(String::from("отменено: нужны права администратора")),
        Err(code) => Err(format!("ядро отказало (код {code})")),
        Ok(text) if text.contains("FAILED") => Err(text.trim().to_string()),
        Ok(_) => Ok(true),
    }
}

/// `regedit --system <задание>`: записать системные ключи от root.
pub fn run_system(job: &str) -> i32 {
    let digits = job.strip_prefix("/tmp/regedit-").and_then(|r| r.strip_suffix(".job"));
    if sys::uid() != 0 || !digits.is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())) {
        println("regedit: --system wants /tmp/regedit-<N>.job and root");
        return 2;
    }
    let Ok(text) = fs::read_to_string(job) else {
        println("regedit: --system: the job is not readable");
        return 2;
    };
    let mut answer = String::new();
    for line in text.lines() {
        let mut fields = line.splitn(3, '\t');
        let (verb, key) = (fields.next().unwrap_or(""), fields.next().unwrap_or(""));
        if !re::valid_key(key) {
            answer.push_str(&format!("fail\t{key}\tключ не подходит\n"));
            continue;
        }
        let result = match verb {
            "set" => sys::reg_set("system", key, &store::unescape(fields.next().unwrap_or(""))),
            "rm" => sys::reg_remove("system", key),
            _ => Err(user_abi::ERR_BAD_PATH),
        };
        match result {
            Ok(()) => answer.push_str(&format!("ok\t{key}\n")),
            Err(code) => answer.push_str(&format!("fail\t{key}\t{}\n", sys::error_text(code))),
        }
    }
    answer.push_str("done\n");
    let out = format!("{job}.out");
    let _ = fs::write(&out, answer);
    sys::chmod(&out, 0o666);
    let _ = fs::remove_file(job);
    println("regedit: system job done");
    0
}
