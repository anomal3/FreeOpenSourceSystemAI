// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! «Редактор реестра» (`regedit.exe` Windows) на RustXaml, 22.12: разделы и
//! параметры хранилища настроек FossAi (`sysconf::store`, ядро —
//! `config::registry`).
//!
//! Слева дерево: «Компьютер» → `HKEY_CURRENT_USER` (`~/.config/registry`),
//! `HKEY_LOCAL_MACHINE` (`/etc/registry`) и `HKEY_FOSSAI_DEFAULTS`
//! (встроенное, только чтение). Справа параметры: имя, тип, значение. Сверху
//! адресная строка (Enter — переход). Создать, изменить, переименовать,
//! удалить, найти (Ctrl+F, F3), экспорт и импорт в формате резервной копии
//! «Программ и компонентов». Системная область пишется помощником от root
//! (`regedit --system <задание>`) после окна UAC; пользовательская — сразу,
//! через `SYS_REGISTRY`, и читатели (стол, «Файлы», «Открыть с помощью»)
//! видят правку по счётчику изменений, как после «Параметров».
//!
//! Библиотека: запускает её `/bin/rxapps` (`ports/rustxaml/rxapps`) по
//! заглушке `/bin/regedit`.
//!
//! Командная строка, как у Windows: `regedit <адрес>` — открыть раздел;
//! `regedit /e <файл> [<адрес>]` — выгрузить без окна; `regedit /s <файл>` —
//! загрузить без окна.

mod ed;
mod sys;

use std::time::Duration;

use rustxaml::TimerId;
use rustxaml::prelude::*;
use sysconf::regedit::{self as re, Kind, Root};

use crate::ed::{Dialog, Ed, Naming};
use crate::sys::println;

/// Имя окна для стола и стенда и подпись в заголовке (`Имя\x1fПодпись`).
const TITLE: &str = "Registry Editor\x1fРедактор реестра";

#[derive(Default, PartialEq, Clone, ViewModel)]
struct Node {
    title: String,
    open: bool,
    selected: bool,
    inner: Vec<Node>,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct ValueRow {
    textual: bool,
    name: String,
    kind: String,
    data: String,
}

#[derive(Default, ViewModel)]
struct RegeditModel {
    nodes: Vec<Node>,
    rows: Vec<ValueRow>,
    picked: i32,
    has_value: bool,
    writable: bool,
    place: String,
    status: String,
    dlg_shown: bool,
    dlg_title: String,
    dlg_text: String,
    has_dlg_text: bool,
    show_name: bool,
    dlg_name: String,
    field_label: String,
    show_label: bool,
    show_field: bool,
    show_multi: bool,
    dlg_value: String,
    show_radix: bool,
    hex: bool,
    dec: bool,
    show_find: bool,
    find_sections: bool,
    find_names: bool,
    find_data: bool,
    find_whole: bool,
    dlg_error: String,
    has_dlg_error: bool,
    primary_text: String,
    secondary_text: String,
    has_secondary: bool,
}

/// Корень и раздел ветки дерева — рядом с моделью, теми же номерами.
#[derive(Clone)]
struct Id {
    root: Option<Root>,
    section: String,
    inner: Vec<Id>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Pane {
    #[default]
    Tree,
    Values,
}

#[xaml("regedit.xaml")]
struct RegeditWindow {
    vm: RegeditModel,
    ed: Ed,
    ids: Vec<Id>,
    pane: Pane,
    /// Адрес, последний раз показанный в строке (набранное не затирается).
    shown_address: String,
    /// Окно поверх, последний раз показанное (поля заполняются при открытии).
    shown_dialog: Dialog,
    timer: Option<TimerId>,
}

fn branch(ed: &Ed, root: Root, section: &str) -> (Node, Id) {
    let keys = ed.registry.keys(root);
    let mut nodes = Vec::new();
    let mut ids = Vec::new();
    for child in keys.subsections(section) {
        let (node, id) = branch(ed, root, &re::join(section, &child));
        nodes.push(node);
        ids.push(id);
    }
    let title = if section.is_empty() { String::from(root.name()) } else { String::from(re::leaf(section)) };
    let node = Node {
        title,
        open: ed.is_open(Some(root), section),
        selected: ed.root == Some(root) && ed.section == section,
        inner: nodes,
    };
    (node, Id { root: Some(root), section: String::from(section), inner: ids })
}

fn tree(ed: &Ed) -> (Vec<Node>, Vec<Id>) {
    let mut nodes = Vec::new();
    let mut ids = Vec::new();
    for root in Root::ALL {
        let (node, id) = branch(ed, root, "");
        nodes.push(node);
        ids.push(id);
    }
    let computer = Node { title: String::from(re::COMPUTER), open: ed.is_open(None, ""), selected: ed.root.is_none(), inner: nodes };
    (vec![computer], vec![Id { root: None, section: String::new(), inner: ids }])
}

/// Номера ветки `root`/`section` в дереве.
fn path_of(ids: &[Id], root: Option<Root>, section: &str) -> Option<Vec<usize>> {
    for (index, id) in ids.iter().enumerate() {
        if id.root == root && id.section == section {
            return Some(vec![index]);
        }
        let inside = id.root.is_none() || (root == id.root && (id.section.is_empty() || section.starts_with(&format!("{}/", id.section))));
        if inside {
            if let Some(mut rest) = path_of(&id.inner, root, section) {
                rest.insert(0, index);
                return Some(rest);
            }
        }
    }
    None
}

/// Значение для окна правки.
fn field_text(value: &str, kind: Kind) -> String {
    match kind {
        Kind::Text => String::from(value),
        Kind::Multi => String::from(value.trim_end_matches('\n')),
        Kind::Number => re::number_of(value).map_or_else(|| String::from(value), |n| re::number_text(n, true)),
        Kind::Binary => re::hex_text(&re::binary_bytes(value).unwrap_or_default()),
    }
}

fn edit_title(kind: Kind, value: &str) -> &'static str {
    match kind {
        Kind::Text => "Изменение строкового параметра",
        Kind::Multi => "Изменение мультистрокового параметра",
        Kind::Binary => "Изменение двоичного параметра",
        Kind::Number => {
            if re::type_name(value) == "REG_QWORD" {
                "Изменение параметра QWORD"
            } else {
                "Изменение параметра DWORD"
            }
        }
    }
}

impl RegeditWindow {
    /// Модель из состояния.
    fn project(&mut self) {
        let (nodes, ids) = tree(&self.ed);
        if self.vm.nodes != nodes {
            self.vm.nodes = nodes;
        }
        self.ids = ids;
        let values = self.ed.values();
        let rows: Vec<ValueRow> = values
            .iter()
            .map(|(name, value)| ValueRow {
                textual: matches!(re::kind_of(value), Kind::Text | Kind::Multi),
                name: name.clone(),
                kind: String::from(re::type_name(value)),
                data: re::shown_value(value),
            })
            .collect();
        if self.vm.rows != rows {
            self.vm.rows = rows;
        }
        let picked = self.ed.value.as_ref().and_then(|name| values.iter().position(|(n, _)| n == name));
        self.vm.picked = picked.map_or(-1, |at| at as i32);
        self.vm.has_value = picked.is_some();
        self.vm.writable = self.ed.writable();
        let address = self.ed.address();
        self.vm.place = address.clone();
        if address != self.shown_address {
            self.address.set_text(address.clone());
            self.shown_address = address;
        }
        self.vm.status = if self.ed.status.is_empty() {
            match self.ed.root {
                Some(Root::Builtin) => String::from("Только чтение"),
                Some(Root::System) if sys::uid() != 0 => String::from("Изменения — с подтверждением администратора"),
                _ => String::from("Ctrl+F — найти · F3 — далее · F2 — переименовать · Del — удалить"),
            }
        } else {
            self.ed.status.clone()
        };
        self.project_dialog();
        if self.ed.reveal {
            self.ed.reveal = false;
            if let Some(path) = path_of(&self.ids, self.ed.root, &self.ed.section) {
                self.tree.select_path(&path);
            }
            if let Some(at) = picked {
                self.values.scroll_into_view(at);
            }
        }
        self.drive_timer();
    }

    fn project_dialog(&mut self) {
        let dialog = self.ed.dialog.clone();
        let fresh = dialog != self.shown_dialog;
        let vm = &mut self.vm;
        vm.dlg_shown = dialog != Dialog::None;
        if !fresh {
            return;
        }
        vm.dlg_error.clear();
        vm.has_dlg_error = false;
        vm.dlg_text.clear();
        vm.show_name = false;
        vm.show_label = false;
        vm.show_field = false;
        vm.show_multi = false;
        vm.show_radix = false;
        vm.show_find = false;
        vm.primary_text = String::from("ОК");
        vm.secondary_text = String::from("Отмена");
        vm.has_secondary = true;
        let mut focus_field = false;
        match &dialog {
            Dialog::None => {}
            Dialog::Edit { root, section, name, kind } => {
                let value = self.ed.registry.keys(*root).value(section, name).cloned().unwrap_or_default();
                vm.dlg_title = String::from(edit_title(*kind, &value));
                vm.show_name = true;
                vm.dlg_name = name.clone();
                vm.show_label = true;
                vm.field_label = String::from(if *kind == Kind::Binary { "Значение (байты в шестнадцатеричном виде):" } else { "Значение:" });
                vm.dlg_value = field_text(&value, *kind);
                if *kind == Kind::Multi {
                    vm.show_multi = true;
                } else {
                    vm.show_field = true;
                    focus_field = true;
                }
                if *kind == Kind::Number {
                    vm.show_radix = true;
                    vm.hex = true;
                    vm.dec = false;
                }
            }
            Dialog::Name(naming) => {
                vm.dlg_title = String::from(match naming {
                    Naming::NewSection => "Новый раздел",
                    Naming::NewValue(kind) => kind.caption(),
                    Naming::RenameSection => "Переименование раздела",
                    Naming::RenameValue(_) => "Переименование параметра",
                });
                if let Naming::NewValue(_) = naming {
                    vm.dlg_text = format!("Новый параметр в разделе {}", self.ed.address());
                }
                vm.show_label = true;
                vm.field_label = String::from("Имя:");
                vm.show_field = true;
                vm.dlg_value = self.ed.suggested_name();
                focus_field = true;
            }
            Dialog::Confirm { title, text, .. } => {
                vm.dlg_title = title.clone();
                vm.dlg_text = text.clone();
                vm.primary_text = String::from("Да");
                vm.secondary_text = String::from("Нет");
            }
            Dialog::Find => {
                vm.dlg_title = String::from("Поиск");
                vm.show_label = true;
                vm.field_label = String::from("Найти:");
                vm.show_field = true;
                vm.dlg_value = self.ed.find.what.clone();
                vm.show_find = true;
                vm.find_sections = self.ed.find.sections;
                vm.find_names = self.ed.find.names;
                vm.find_data = self.ed.find.data;
                vm.find_whole = self.ed.find.whole;
                vm.primary_text = String::from("Найти далее");
                focus_field = true;
            }
            Dialog::Message { title, text } => {
                vm.dlg_title = title.clone();
                vm.dlg_text = text.clone();
                vm.has_secondary = false;
            }
        }
        vm.has_dlg_text = !vm.dlg_text.is_empty();
        self.shown_dialog = dialog.clone();
        let _ = focus_field;
        // Поле карточки видно только после разметки: фокус - следующим ходом.
        self.focus_dialog();
        self.window.after(Duration::from_millis(40), |me: &mut RegeditWindow| me.focus_dialog());
        if dialog != Dialog::None {
            println(&format!("regedit: dialog '{}' shown", self.vm.dlg_title));
        }
    }

    /// Фокус на панель - после обработчика клавиши (из него фокус уходит обратно
    /// в поле, где клавишу нажали).
    fn focus_later(&mut self, pane: Pane) {
        self.pane = pane;
        self.focus_dialog();
        self.window.after(Duration::from_millis(1), |me: &mut RegeditWindow| me.focus_dialog());
    }

    /// Фокус туда, где сейчас работают: поле карточки, её кнопка или панель окна.
    fn focus_dialog(&mut self) {
        match &self.ed.dialog {
            Dialog::None => match self.pane {
                Pane::Values if !self.vm.rows.is_empty() => self.values.focus(),
                _ => self.tree.focus(),
            },
            Dialog::Edit { kind: Kind::Multi, .. } => self.multi_field.focus(),
            Dialog::Edit { .. } | Dialog::Name(_) | Dialog::Find => {
                if !self.field.is_focused() {
                    self.field.focus();
                    self.field.select_all();
                }
            }
            _ => self.dialog_primary.focus(),
        }
    }

    fn drive_timer(&mut self) {
        match (self.ed.working(), self.timer) {
            (true, None) => {
                self.timer = Some(self.window.every(Duration::from_millis(150), |me: &mut RegeditWindow| {
                    if me.ed.drive() {
                        me.project();
                    }
                }));
            }
            (false, Some(timer)) => {
                self.window.stop(timer);
                self.timer = None;
            }
            _ => {}
        }
    }

    /// Раскрытые ветки — из модели (их меняет мышь и клавиши дерева).
    fn pull(&mut self) {
        fn walk(ed: &mut Ed, nodes: &[Node], ids: &[Id]) {
            for (node, id) in nodes.iter().zip(ids) {
                ed.set_open(id.root, &id.section, node.open);
                walk(ed, &node.inner, &id.inner);
            }
        }
        let nodes = self.vm.nodes.clone();
        walk(&mut self.ed, &nodes, &self.ids);
    }

    fn act(&mut self, action: impl FnOnce(&mut Ed)) {
        self.pull();
        if self.ed.dialog != Dialog::None {
            return;
        }
        action(&mut self.ed);
        self.project();
    }

    fn loaded(&mut self, _: &RoutedArgs) {
        self.ed.reveal = true;
        self.project();
        self.tree.focus();
    }

    fn closing(&mut self, _: &RoutedArgs) {
        self.ed.remember();
        println("regedit: closing");
    }

    fn tree_selected(&mut self, _: &RoutedArgs) {
        self.pull();
        let Some(path) = self.tree.selected_path() else { return };
        let mut ids = &self.ids;
        let mut at: Option<&Id> = None;
        for index in path {
            let Some(id) = ids.get(index) else { return };
            at = Some(id);
            ids = &id.inner;
        }
        let Some(id) = at.cloned() else { return };
        if id.root != self.ed.root || id.section != self.ed.section {
            self.ed.status.clear();
            self.ed.select(id.root, &id.section);
            self.project();
        }
    }

    fn value_selected(&mut self, _: &RoutedArgs) {
        self.pane = Pane::Values;
        let picked = self.values.selected_index();
        let name = picked.and_then(|at| self.vm.rows.as_slice().get(at)).map(|row| row.name.clone());
        if name != self.ed.value {
            self.ed.value = name;
            self.vm.has_value = self.ed.value.is_some();
        }
    }

    fn tree_focus(&mut self, _: &RoutedArgs) {
        self.pane = Pane::Tree;
    }

    fn values_focus(&mut self, _: &RoutedArgs) {
        self.pane = Pane::Values;
    }

    fn address_focus(&mut self, _: &RoutedArgs) {
        self.address.select_all();
    }

    fn value_double(&mut self, _: &RoutedArgs) {
        self.value_selected_now();
        self.act(Ed::ask_edit);
    }

    fn value_selected_now(&mut self) {
        if let Some(row) = self.values.selected_index().and_then(|at| self.vm.rows.as_slice().get(at)) {
            self.ed.value = Some(row.name.clone());
        }
    }

    // ---- Меню ----

    fn exit_click(&mut self, _: &RoutedArgs) {
        self.ed.remember();
        self.window.close();
    }

    fn edit_click(&mut self, _: &RoutedArgs) {
        self.value_selected_now();
        self.act(Ed::ask_edit);
    }

    fn new_section(&mut self, _: &RoutedArgs) {
        self.act(Ed::ask_new_section);
    }

    fn new_text(&mut self, _: &RoutedArgs) {
        self.act(|ed| ed.ask_new_value(Kind::Text));
    }

    fn new_number(&mut self, _: &RoutedArgs) {
        self.act(|ed| ed.ask_new_value(Kind::Number));
    }

    fn new_binary(&mut self, _: &RoutedArgs) {
        self.act(|ed| ed.ask_new_value(Kind::Binary));
    }

    fn new_multi(&mut self, _: &RoutedArgs) {
        self.act(|ed| ed.ask_new_value(Kind::Multi));
    }

    fn delete_click(&mut self, _: &RoutedArgs) {
        let values = self.pane == Pane::Values;
        if values {
            self.value_selected_now();
        }
        self.act(|ed| ed.ask_delete(values));
    }

    fn rename_click(&mut self, _: &RoutedArgs) {
        let values = self.pane == Pane::Values;
        if values {
            self.value_selected_now();
        }
        self.act(|ed| ed.ask_rename(values));
    }

    fn delete_section_click(&mut self, _: &RoutedArgs) {
        self.act(|ed| ed.ask_delete(false));
    }

    fn rename_section_click(&mut self, _: &RoutedArgs) {
        self.act(|ed| ed.ask_rename(false));
    }

    fn delete_value_click(&mut self, _: &RoutedArgs) {
        self.value_selected_now();
        self.act(|ed| ed.ask_delete(true));
    }

    fn rename_value_click(&mut self, _: &RoutedArgs) {
        self.value_selected_now();
        self.act(|ed| ed.ask_rename(true));
    }

    fn find_click(&mut self, _: &RoutedArgs) {
        self.act(Ed::ask_find);
    }

    fn find_next_click(&mut self, _: &RoutedArgs) {
        self.act(|ed| {
            ed.find_next();
        });
    }

    fn address_click(&mut self, _: &RoutedArgs) {
        if self.ed.dialog == Dialog::None {
            self.address.focus();
            self.address.select_all();
        }
    }

    fn refresh_click(&mut self, _: &RoutedArgs) {
        self.act(|ed| {
            ed.reload();
            ed.status = String::from("Обновлено");
        });
    }

    fn export_click(&mut self, _: &RoutedArgs) {
        self.export();
    }

    fn export(&mut self) {
        self.pull();
        if self.ed.dialog != Dialog::None {
            return;
        }
        if self.ed.root == Some(Root::Builtin) {
            self.ed.dialog = Dialog::Message { title: String::from("Экспорт"), text: String::from("Встроенные значения не выгружаются: они и так есть в каждой системе.") };
            self.project();
            return;
        }
        let name = match self.ed.root {
            Some(_) if !self.ed.section.is_empty() => format!("{}.reg", re::leaf(&self.ed.section).replace(['/', ' '], "_")),
            _ => String::from("registry.reg"),
        };
        println(&format!("regedit: export of {} asked", self.ed.address()));
        let path = self.window.save_file(&name, &[("Файлы реестра", &["reg"]), ("Все файлы", &["*"])]);
        if let Some(path) = path {
            if let Err(why) = self.ed.export_to(&path.to_string_lossy()) {
                self.ed.dialog = Dialog::Message { title: String::from("Экспорт"), text: why };
            }
        }
        self.project();
    }

    fn import_click(&mut self, _: &RoutedArgs) {
        self.import();
    }

    fn import(&mut self) {
        self.pull();
        if self.ed.dialog != Dialog::None || self.ed.working() {
            return;
        }
        println("regedit: import asked");
        let path = self.window.open_file(&[("Файлы реестра", &["reg"]), ("Все файлы", &["*"])]);
        if let Some(path) = path {
            if let Err(why) = self.ed.import_from(&path.to_string_lossy()) {
                self.ed.dialog = Dialog::Message { title: String::from("Импорт"), text: why };
            }
        }
        self.project();
    }

    // ---- Окно поверх ----

    fn radix_hex(&mut self, _: &RoutedArgs) {
        self.radix(true);
    }

    fn radix_dec(&mut self, _: &RoutedArgs) {
        self.radix(false);
    }

    /// Сменить систему счисления: число в поле переводится.
    fn radix(&mut self, hex: bool) {
        let was_hex = !hex;
        if self.vm.hex == hex && self.vm.dec == !hex && self.vm.dlg_value.is_empty() {
            return;
        }
        if let Some(number) = re::parse_number(&self.vm.dlg_value, was_hex) {
            self.vm.dlg_value = re::number_text(number, hex);
        }
        self.vm.hex = hex;
        self.vm.dec = !hex;
    }

    fn error(&mut self, text: String) {
        println(&format!("regedit: refused: {text}"));
        self.vm.dlg_error = text;
        self.vm.has_dlg_error = true;
    }

    fn dialog_primary(&mut self, _: &RoutedArgs) {
        self.dialog_ok();
    }

    fn dialog_secondary(&mut self, _: &RoutedArgs) {
        self.ed.close_dialog();
        self.project();
    }

    fn dialog_ok(&mut self) {
        self.pull();
        let text = self.vm.dlg_value.clone();
        match self.ed.dialog.clone() {
            Dialog::None => return,
            Dialog::Edit { kind, .. } => {
                let value = match kind {
                    Kind::Text => Ok(text.replace(['\r', '\n'], "")),
                    Kind::Multi => {
                        let body = text.replace('\r', "");
                        Ok(format!("{}\n", body.trim_end_matches('\n')))
                    }
                    Kind::Number => match re::parse_number(&text, self.vm.hex) {
                        Some(n) => Ok(n.to_string()),
                        None => Err(String::from(if self.vm.hex { "Введите шестнадцатеричное число (0-9, a-f)." } else { "Введите десятичное число." })),
                    },
                    Kind::Binary => match re::parse_hex_text(&text) {
                        Some(bytes) => Ok(re::binary_value(&bytes)),
                        None => Err(String::from("Введите байты парами шестнадцатеричных цифр: 01 02 FF.")),
                    },
                };
                match value.and_then(|value| self.ed.edited(value)) {
                    Ok(()) => {}
                    Err(why) => return self.error(why),
                }
            }
            Dialog::Name(naming) => {
                if let Err(why) = self.ed.named(text.trim()) {
                    return self.error(why);
                }
                // Новый параметр выбран справа: Enter сразу правит его.
                if matches!(naming, Naming::NewValue(_)) {
                    self.pane = Pane::Values;
                }
            }
            Dialog::Confirm { .. } => self.ed.confirmed(),
            Dialog::Find => {
                if text.is_empty() {
                    return self.error(String::from("Введите, что искать."));
                }
                if !(self.vm.find_sections || self.vm.find_names || self.vm.find_data) {
                    return self.error(String::from("Отметьте, где искать."));
                }
                self.ed.find = re::Find {
                    what: text,
                    sections: self.vm.find_sections,
                    names: self.vm.find_names,
                    data: self.vm.find_data,
                    whole: self.vm.find_whole,
                };
                self.ed.close_dialog();
                println(&format!("regedit: find '{}'", self.ed.find.what));
                self.ed.find_next();
            }
            Dialog::Message { .. } => self.ed.close_dialog(),
        }
        self.project();
    }

    /// Клавиши окна — раньше полей: окно поверх, адресная строка, Enter в списке.
    fn key(&mut self, e: &RoutedArgs) {
        let key = e.key();
        let name = e.key_name().to_owned();
        let mods = e.modifiers();
        let function = name.len() > 1 && name.starts_with('F') && name[1..].bytes().all(|b| b.is_ascii_digit());
        if self.ed.dialog != Dialog::None {
            let multi = matches!(self.ed.dialog, Dialog::Edit { kind: Kind::Multi, .. }) && self.multi_field.is_focused();
            match key {
                Some(Key::Enter) if !multi => self.dialog_ok(),
                Some(Key::Escape) => {
                    self.ed.close_dialog();
                    self.project();
                }
                _ => {
                    let editing = mods.command && ["A", "C", "V", "X", "Z", "Y"].contains(&name.to_ascii_uppercase().as_str());
                    if !(function || (mods.command && !editing)) {
                        return;
                    }
                }
            }
            e.set_handled();
            return;
        }
        if self.address.is_focused() {
            match key {
                Some(Key::Enter) => {
                    let text = self.address.text();
                    self.pull();
                    let went = self.ed.go(&text);
                    if went {
                        self.shown_address.clear();
                        self.pane = Pane::Tree;
                    }
                    self.project();
                    if went {
                        self.focus_later(Pane::Tree);
                    }
                    e.set_handled();
                }
                Some(Key::Escape) => {
                    self.shown_address.clear();
                    self.project();
                    self.focus_later(Pane::Tree);
                    e.set_handled();
                }
                // Tab из адресной строки - в дерево.
                Some(Key::Tab) => {
                    self.focus_later(Pane::Tree);
                    e.set_handled();
                }
                _ => {}
            }
            return;
        }
        // Сочетания меню - здесь, раньше меню: действие и перерисовка сразу.
        let values = self.pane == Pane::Values;
        let letter = name.to_ascii_uppercase();
        let done = match (mods.command, mods.shift, letter.as_str(), key) {
            (true, true, "N", _) => {
                self.act(Ed::ask_new_section);
                true
            }
            (true, false, "N", _) => {
                self.act(|ed| ed.ask_new_value(Kind::Text));
                true
            }
            (true, false, "F", _) => {
                self.act(Ed::ask_find);
                true
            }
            (true, false, "L", _) => {
                self.address.focus();
                self.address.select_all();
                true
            }
            (true, false, "E", _) => {
                self.export();
                true
            }
            (true, false, "O", _) => {
                self.import();
                true
            }
            (false, _, "F3", _) => {
                self.act(|ed| {
                    ed.find_next();
                });
                true
            }
            (false, _, "F2", _) => {
                if values {
                    self.value_selected_now();
                }
                self.act(|ed| ed.ask_rename(values));
                true
            }
            (false, _, "F5", _) => {
                self.act(|ed| {
                    ed.reload();
                    ed.status = String::from("Обновлено");
                });
                true
            }
            // Tab - между деревом и таблицей (разделитель между ними не в счёт).
            (false, false, _, Some(Key::Tab)) if !values => {
                self.pane = Pane::Values;
                if !self.vm.rows.is_empty() && self.values.selected_index().is_none() {
                    self.vm.picked = 0;
                    self.ed.value = self.vm.rows.as_slice().first().map(|row| row.name.clone());
                }
                self.focus_later(Pane::Values);
                true
            }
            (false, true, _, Some(Key::Tab)) if values => {
                self.focus_later(Pane::Tree);
                true
            }
            (false, false, _, Some(Key::Delete)) => {
                if values {
                    self.value_selected_now();
                }
                self.act(|ed| ed.ask_delete(values));
                true
            }
            (false, false, _, Some(Key::Enter)) if values && (self.values.selected_index().is_some() || self.ed.value.is_some()) => {
                self.value_selected_now();
                self.act(Ed::ask_edit);
                true
            }
            _ => false,
        };
        if done {
            e.set_handled();
        }
    }
}

/// Программа целиком: `args` - аргументы после имени (`/bin/rxapps` выбрал
/// её по заглушке `/bin/regedit`).
pub fn main(args: Vec<String>) {
    let first = args.first().map(String::as_str).unwrap_or("");
    match first {
        "--system" => std::process::exit(args.iter().nth(1).map_or(2, |job| ed::run_system(job))),
        "/e" | "-e" | "/E" => std::process::exit(silent_export(&args[1..])),
        "/s" | "-s" | "/S" => std::process::exit(silent_import(&args[1..])),
        _ => {}
    }
    let mut window = RegeditWindow::load();
    window.window.set_title(TITLE);
    window.ed = Ed::new();
    window.pane = Pane::Tree;
    let start = if first.is_empty() { window.ed.registry.user.value("regedit", "lastkey").cloned() } else { Some(args.join(" ")) };
    if let Some(address) = start {
        window.ed.go(&address);
    }
    window.ed.status.clear();
    window.project();
    println(&format!("regedit: window '{}' opened (RustXaml)", TITLE.split('\x1f').next().unwrap_or(TITLE)));
    if let Err(error) = App::new().run(window) {
        println(&format!("regedit: FAILED {error}"));
        std::process::exit(1);
    }
}

/// `regedit /e <файл> [<адрес>]`.
fn silent_export(args: &[String]) -> i32 {
    let Some(file) = args.first() else {
        println("regedit: usage /e <file> [<address>]");
        return 2;
    };
    let mut ed = Ed::new();
    if args.len() > 1 {
        if !ed.go(&args[1..].join(" ")) {
            return 1;
        }
    } else {
        ed.select(None, "");
    }
    match ed.export_to(file) {
        Ok(_) => 0,
        Err(why) => {
            println(&format!("regedit: export FAILED: {why}"));
            1
        }
    }
}

/// `regedit /s <файл>`: системная часть — после окна UAC (ждём до 2 минут).
fn silent_import(args: &[String]) -> i32 {
    let Some(file) = args.first() else {
        println("regedit: usage /s <file>");
        return 2;
    };
    let mut ed = Ed::new();
    if let Err(why) = ed.import_from(file) {
        println(&format!("regedit: import FAILED: {why}"));
        return 1;
    }
    let mut waited = 0;
    while ed.working() && waited < 120_000 {
        std::thread::sleep(Duration::from_millis(200));
        waited += 200;
        ed.drive();
    }
    if ed.working() { 1 } else { 0 }
}

/// Окно на хосте без ядра (`cargo test` на Windows/Linux): клавиши, карточка,
/// модель. `REGEDIT_SNAPSHOT=<папка>` - снимки PNG.
#[cfg(test)]
mod tests {
    use super::*;
    use rustxaml::{Backend, Host, Modifiers};

    fn host() -> Host {
        let mut window = RegeditWindow::load();
        window.ed = Ed::default();
        window.ed.open.insert((None, String::new()));
        window.ed.open.insert((Some(Root::User), String::new()));
        window.ed.registry.user.add_hive("explorer", "show_hidden=1\npinned=/home/r\n");
        window.ed.registry.builtin = re::Keys::builtin();
        window.ed.select(Some(Root::User), "explorer");
        window.ed.reveal = true;
        let mut host = Host::new(window);
        host.resize(1040.0, 660.0, 1.0);
        host.window::<RegeditWindow>().project();
        host
    }

    fn snapshot(host: &mut Host, name: &str) {
        if let Ok(dir) = std::env::var("REGEDIT_SNAPSHOT") {
            std::fs::write(format!("{dir}/{name}.png"), host.render(Backend::Cpu).to_png()).unwrap();
        }
    }

    thread_local!(static CLOCK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) });

    fn keys(host: &mut Host, ctrl: bool, shift: bool, key: Option<Key>, name: &str) {
        host.set_modifiers(Modifiers { shift, command: ctrl });
        host.key_down(key, name);
        host.key_up(key, name);
        host.set_modifiers(Modifiers::default());
        let now = CLOCK.with(|c| {
            c.set(c.get() + 0.1);
            c.get()
        });
        host.tick(now);
    }

    #[test]
    fn the_new_section_card_shows_and_takes_the_name() {
        let mut host = host();
        assert_eq!(host.warnings(), Vec::<String>::new());
        snapshot(&mut host, "start");
        assert_eq!(host.window::<RegeditWindow>().vm.rows.len(), 2);
        keys(&mut host, true, true, None, "N");
        assert!(host.window::<RegeditWindow>().vm.dlg_shown);
        snapshot(&mut host, "card");
        assert!(host.element("field").is_visible(), "поле имени не видно");
        assert!(host.element("field").is_focused(), "поле имени без фокуса");
        host.text_input("sub");
        keys(&mut host, false, false, Some(Key::Enter), "Enter");
        let me = host.window::<RegeditWindow>();
        assert_eq!(me.ed.section, "explorer/sub");
        assert!(!me.vm.dlg_shown);
    }

    /// Сколько стоит кадр целиком процессором (`cargo test -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn full_frame_cost() {
        let mut host = host();
        let started = std::time::Instant::now();
        for _ in 0..20 {
            let _ = host.render(Backend::Cpu);
        }
        eprintln!("full frame 1040x660: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0 / 20.0);
    }

    #[test]
    fn find_the_address_bar_and_the_edit_card() {
        let mut host = host();
        // Ctrl+F, слово, Enter - найден встроенный параметр.
        keys(&mut host, true, false, None, "F");
        assert!(host.element("field").is_focused());
        host.text_input("archiver");
        keys(&mut host, false, false, Some(Key::Enter), "Enter");
        {
            let me = host.window::<RegeditWindow>();
            assert_eq!(me.ed.root, Some(Root::Builtin));
            assert_eq!(me.ed.section, "apps/archiver");
            assert!(!me.vm.dlg_shown);
        }
        snapshot(&mut host, "found");
        // Адресная строка: Ctrl+L, путь, Enter.
        keys(&mut host, true, false, None, "L");
        assert!(host.element("address").is_focused());
        host.set_modifiers(Modifiers { shift: false, command: true });
        host.key_down(Some(Key::SelectAll), "A");
        host.set_modifiers(Modifiers::default());
        host.text_input("hkcu/explorer");
        keys(&mut host, false, false, Some(Key::Enter), "Enter");
        assert_eq!(host.window::<RegeditWindow>().ed.section, "explorer");
        // Таблица параметров: Tab из дерева, Enter - карточка правки.
        keys(&mut host, false, false, Some(Key::Tab), "Tab");
        assert_eq!(host.window::<RegeditWindow>().pane, Pane::Values);
        keys(&mut host, false, false, Some(Key::Down), "ArrowDown");
        keys(&mut host, false, false, Some(Key::Enter), "Enter");
        let me = host.window::<RegeditWindow>();
        assert!(me.vm.dlg_shown, "карточка правки не открылась");
        assert!(matches!(me.ed.dialog, Dialog::Edit { .. }));
        snapshot(&mut host, "edit");
    }
}
