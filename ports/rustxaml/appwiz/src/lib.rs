// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! «Программы и компоненты» (`appwiz.cpl`): установленное и его удаление
//! **со следами** — первое приложение FossAi на RustXaml (22.12).
//!
//! Логика та же, что у прежней программы на `mini_ui` (21.12): список
//! (`inv.rs`), поиск следов (`scan.rs`), удаление и помощник от root
//! (`act.rs`, `fsops.rs`), правило «никогда не трогать» —
//! `sysconf::uninstall`. Меняется только вид: разметка `appwiz.xaml` и модель
//! [`AppwizModel`], которую [`AppwizWindow::project`] строит из состояния
//! [`wiz::Wiz`] после каждого действия.
//!
//! `appwiz --remove <пакет>` — сразу вопрос об удалении; `appwiz --leftovers`
//! — сразу «Найти остатки»; `appwiz --system <задание>` — помощник от root
//! (его запускает ядро после окна UAC, окна у него нет).

extern crate alloc;

mod act;
mod fsops;
mod inv;
mod scan;
mod wiz;

use std::time::Duration;

use rustxaml::prelude::*;
use rustxaml::TimerId;
use sysconf::uninstall::size_text;
use user_progs::println;

use crate::inv::Kind;
use crate::wiz::{Mode, Sort, Wiz, date_text};

/// Имя окна для стола и стенда и подпись в заголовке (`Имя\x1fПодпись`).
const TITLE: &str = "Programs and Features\x1fПрограммы и компоненты";

#[derive(Default, PartialEq, Clone, ViewModel)]
struct ProgramRow {
    initial: String,
    caption: String,
    sub: String,
    publisher: String,
    date: String,
    size: String,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct TraceRow {
    checked: bool,
    head: String,
    place: String,
    size: String,
    admin: bool,
}

#[derive(Default, ViewModel)]
struct AppwizModel {
    heading: String,
    summary: String,
    query: String,
    found: String,
    sort_name: String,
    sort_size: String,
    sort_date: String,
    list_page: bool,
    traces_page: bool,
    traces_hint: String,
    rows: Vec<ProgramRow>,
    selected: i32,
    empty: String,
    show_empty: bool,
    trace_rows: Vec<TraceRow>,
    trace_selected: i32,
    left_button: String,
    right_button: String,
    status: String,
    dialog_shown: bool,
    dialog_title: String,
    dialog_text: String,
    busy: bool,
    primary_text: String,
    secondary_text: String,
    has_secondary: bool,
}

#[xaml("appwiz.xaml")]
struct AppwizWindow {
    vm: AppwizModel,
    wiz: Wiz,
    /// Таймер фоновой работы — только пока она идёт.
    timer: Option<TimerId>,
    /// Что было на экране: при смене страницы фокус переходит.
    shown: u8,
}

fn sort_label(wiz: &Wiz, sort: Sort, name: &str) -> String {
    if wiz.sort == sort { format!("{name} {}", if wiz.descending { "↓" } else { "↑" }) } else { name.to_owned() }
}

impl AppwizWindow {
    /// Модель из состояния: всё, что видно в окне.
    fn project(&mut self) {
        let wiz = &self.wiz;
        let vm = &mut self.vm;
        let total: u64 = wiz.programs.iter().map(|p| p.bytes).sum();
        let traces = matches!(wiz.mode, Mode::Traces(_));
        vm.list_page = !traces;
        vm.traces_page = traces;
        vm.sort_name = sort_label(wiz, Sort::Name, "Имя");
        vm.sort_size = sort_label(wiz, Sort::Size, "Размер");
        vm.sort_date = sort_label(wiz, Sort::Date, "Дата");
        if vm.query != wiz.query {
            vm.query = wiz.query.clone();
        }
        let rows: Vec<ProgramRow> = wiz
            .view
            .iter()
            .map(|&i| {
                let p = &wiz.programs[i];
                let mut sub = String::from(p.kind_text());
                if !p.version.is_empty() {
                    sub = format!("{} · {sub}", p.version);
                }
                if p.caption != p.name && p.is_package() {
                    sub = format!("{sub} · {}", p.name);
                }
                ProgramRow {
                    initial: p.caption.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default(),
                    caption: p.caption.clone(),
                    sub,
                    publisher: p.publisher.clone(),
                    date: date_text(p),
                    size: if p.bytes > 0 { size_text(p.bytes) } else { String::from("—") },
                }
            })
            .collect();
        if vm.rows != rows {
            vm.rows = rows;
        }
        vm.selected = if wiz.view.is_empty() { -1 } else { wiz.selected as i32 };
        vm.found = if wiz.query.is_empty() {
            format!("Установлено: {}", wiz.programs.len())
        } else {
            format!("Найдено: {} из {}", wiz.view.len(), wiz.programs.len())
        };
        vm.show_empty = !traces && wiz.view.is_empty();
        vm.empty = String::from(if wiz.programs.is_empty() { "Ничего не установлено" } else { "Ничего не найдено" });
        match &wiz.mode {
            Mode::Traces(view) => {
                let (count, bytes) = view.checked();
                vm.heading = if view.leftovers { String::from("Остатки удалённых программ") } else { format!("Следы «{}»", view.owner) };
                vm.summary = format!(
                    "{}Найдено: {} · отмечено {count} ({})",
                    if view.intro.is_empty() { String::new() } else { format!("{} · ", view.intro) },
                    view.traces.len(),
                    size_text(bytes)
                );
                vm.traces_hint = String::from(
                    "Отмечено то, что точно принадлежит программе; ваши документы и спорное — без отметки. Пробел — отметить, Enter — удалить выбранное, Esc — оставить всё.",
                );
                let rows: Vec<TraceRow> = view
                    .traces
                    .iter()
                    .map(|t| {
                        let head = if view.leftovers { format!("{} — {}", t.owner, t.title) } else { t.title.clone() };
                        TraceRow {
                            checked: t.checked,
                            head: if t.note.is_empty() { head } else { format!("{head} · {}", t.note) },
                            place: t.place.clone(),
                            size: if t.bytes > 0 { size_text(t.bytes) } else { String::from("—") },
                            admin: t.root,
                        }
                    })
                    .collect();
                if vm.trace_rows != rows {
                    vm.trace_rows = rows;
                }
                if vm.trace_selected < 0 || vm.trace_selected as usize >= view.traces.len() {
                    vm.trace_selected = 0;
                }
                vm.left_button = String::from("Оставить всё");
                vm.right_button = String::from("Удалить выбранное");
            }
            _ => {
                vm.heading = String::from("Программы и компоненты");
                vm.summary = format!("Установлено: {} · занимают {} · Enter — удалить со следами", wiz.programs.len(), size_text(total));
                vm.trace_rows.clear();
                vm.left_button = String::from("Найти остатки удалённых программ");
                vm.right_button = String::from("Удалить");
            }
        }
        vm.status = if !wiz.status.is_empty() {
            wiz.status.clone()
        } else if traces {
            String::from("Удалённое уходит в корзину; ключи реестра — резервной копией туда же")
        } else {
            String::from("Enter — удалить · Tab — сортировка · F3 — найти остатки · F5 — обновить")
        };
        let (shown, title, text, busy, primary, secondary) = match &wiz.mode {
            Mode::Confirm(program) => {
                let lines = match &program.kind {
                    Kind::Wine { prefix, .. } => vec![
                        format!("Программа Windows в префиксе {prefix}."),
                        String::from("Сначала её деинсталлятор в Wine, потом поиск следов: каталог программы, AppData, ярлыки, ключи реестра префикса."),
                        String::from("Что удалить из найденного — выберете флажками."),
                    ],
                    _ => vec![
                        format!("{} {} · /opt/{} · {}", program.kind_text(), program.version, program.name, size_text(program.bytes)),
                        String::from("Пакет снимет pkg remove (нужно подтверждение администратора), потом поиск следов: настройки, кэш, реестр, значки, /var, /etc."),
                        String::from("Что удалить из найденного — выберете флажками."),
                    ],
                };
                (true, format!("Удалить «{}»?", program.caption), lines.join("\n"), false, "Удалить", "Отмена")
            }
            Mode::Busy { title, lines } => (true, title.clone(), lines.join("\n"), true, "", ""),
            Mode::Done { title, lines } => (true, title.clone(), lines.join("\n"), false, "Готово", ""),
            _ => (false, String::new(), String::new(), false, "", ""),
        };
        vm.dialog_shown = shown;
        vm.dialog_title = title;
        vm.dialog_text = text;
        vm.busy = busy;
        vm.primary_text = primary.to_owned();
        vm.secondary_text = secondary.to_owned();
        vm.has_secondary = !secondary.is_empty();
        self.place_focus();
        self.drive_timer();
    }

    /// Фокус — туда, где сейчас работают: поиск, список следов или кнопка карточки.
    fn place_focus(&mut self) {
        let now = match self.wiz.mode {
            Mode::List => 0,
            Mode::Traces(_) => 1,
            Mode::Busy { .. } => 3,
            _ => 2,
        };
        if now == self.shown {
            return;
        }
        self.shown = now;
        match now {
            0 => self.search.focus(),
            1 => self.traces.focus(),
            2 => self.dialog_primary.focus(),
            _ => {}
        }
    }

    /// Пока идёт фоновая работа (окно UAC, помощник, деинсталлятор) — таймер; без неё
    /// программа ничего не делает.
    fn drive_timer(&mut self) {
        match (self.wiz.working(), self.timer) {
            (true, None) => {
                self.timer = Some(self.window.every(Duration::from_millis(150), |me: &mut AppwizWindow| {
                    if me.wiz.drive() {
                        me.project();
                    }
                    if !me.wiz.working() {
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

    /// Выбор в списках — из модели в состояние (щелчок мышью меняет модель).
    fn pull(&mut self) {
        if self.vm.selected >= 0 {
            self.wiz.selected = (self.vm.selected as usize).min(self.wiz.view.len().saturating_sub(1));
        }
    }

    fn loaded(&mut self, _: &RoutedArgs) {
        self.shown = u8::MAX;
        self.project();
    }

    fn search_changed(&mut self, _: &RoutedArgs) {
        let query = self.search.text();
        if query != self.wiz.query && matches!(self.wiz.mode, Mode::List) {
            self.wiz.search(&query);
            self.project();
        }
    }

    fn sort_name(&mut self, _: &RoutedArgs) {
        self.wiz.set_sort(Sort::Name);
        self.project();
    }

    fn sort_size(&mut self, _: &RoutedArgs) {
        self.wiz.set_sort(Sort::Size);
        self.project();
    }

    fn sort_date(&mut self, _: &RoutedArgs) {
        self.wiz.set_sort(Sort::Date);
        self.project();
    }

    fn row_double(&mut self, _: &RoutedArgs) {
        self.pull();
        if matches!(self.wiz.mode, Mode::List) {
            self.wiz.ask_remove();
            self.project();
        }
    }

    fn check_click(&mut self, e: &RoutedArgs) {
        if let Some(index) = e.index() {
            self.vm.trace_selected = index as i32;
            let on = self.vm.trace_rows.iter().nth(index).map(|r| r.checked);
            self.wiz.toggle(index, on);
            self.project();
        }
    }

    fn left_click(&mut self, _: &RoutedArgs) {
        match self.wiz.mode {
            Mode::List => self.wiz.leftovers(),
            Mode::Traces(_) => self.wiz.keep_all(),
            _ => return,
        }
        self.project();
    }

    fn right_click(&mut self, _: &RoutedArgs) {
        self.pull();
        match self.wiz.mode {
            Mode::List => self.wiz.ask_remove(),
            Mode::Traces(_) => self.wiz.apply(),
            _ => return,
        }
        self.project();
    }

    fn dialog_primary(&mut self, _: &RoutedArgs) {
        match self.wiz.mode {
            Mode::Confirm(_) => self.wiz.confirm(),
            Mode::Done { .. } => self.wiz.mode = Mode::List,
            _ => return,
        }
        self.project();
    }

    fn dialog_secondary(&mut self, _: &RoutedArgs) {
        if matches!(self.wiz.mode, Mode::Confirm(_)) {
            self.wiz.cancel();
            self.project();
        }
    }

    /// Клавиши окна — раньше полей: Enter, Esc, стрелки, Tab, F3, F5, пробел.
    fn key(&mut self, e: &RoutedArgs) {
        self.pull();
        let key = e.key();
        let name = e.key_name().to_owned();
        let handled = match &self.wiz.mode {
            Mode::List => self.list_key(key, &name),
            Mode::Confirm(_) => match key {
                Some(Key::Enter) => {
                    self.wiz.confirm();
                    true
                }
                Some(Key::Escape) => {
                    self.wiz.cancel();
                    true
                }
                _ => false,
            },
            Mode::Done { .. } => {
                if matches!(key, Some(Key::Enter | Key::Escape)) {
                    self.wiz.mode = Mode::List;
                }
                true
            }
            Mode::Busy { .. } => true,
            Mode::Traces(view) => {
                let count = view.traces.len() as i32;
                let at = self.vm.trace_selected.clamp(0, (count - 1).max(0));
                let page = 8;
                let target = match (key, name.as_str()) {
                    (Some(Key::Up), _) => Some(at - 1),
                    (Some(Key::Down), _) => Some(at + 1),
                    (_, "PageUp") => Some(at - page),
                    (_, "PageDown") => Some(at + page),
                    (Some(Key::Home), _) => Some(0),
                    (Some(Key::End), _) => Some(count - 1),
                    _ => None,
                };
                if let Some(target) = target {
                    self.vm.trace_selected = target.clamp(0, (count - 1).max(0));
                    self.traces.scroll_into_view(self.vm.trace_selected as usize);
                    e.set_handled();
                    return;
                }
                match key {
                    Some(Key::Space) => self.wiz.toggle(at as usize, None),
                    Some(Key::Enter) => self.wiz.apply(),
                    Some(Key::Escape) => self.wiz.keep_all(),
                    _ => return,
                }
                true
            }
        };
        if handled {
            e.set_handled();
            self.project();
        }
    }

    fn list_key(&mut self, key: Option<Key>, name: &str) -> bool {
        let count = self.wiz.view.len();
        let step = |wiz: &mut Wiz, by: i32| {
            if count > 0 {
                wiz.selected = (wiz.selected as i32 + by).clamp(0, count as i32 - 1) as usize;
            }
        };
        match (key, name) {
            (Some(Key::Up), _) => step(&mut self.wiz, -1),
            (Some(Key::Down), _) => step(&mut self.wiz, 1),
            (_, "PageUp") => step(&mut self.wiz, -8),
            (_, "PageDown") => step(&mut self.wiz, 8),
            (Some(Key::Enter | Key::Delete), _) => self.wiz.ask_remove(),
            (Some(Key::Tab), _) => self.wiz.next_sort(),
            (_, "F3") => self.wiz.leftovers(),
            (_, "F5") => self.wiz.reload(),
            (Some(Key::Escape), _) if !self.wiz.query.is_empty() => {
                self.wiz.search("");
            }
            _ => return false,
        }
        if count > 0 && matches!(self.wiz.mode, Mode::List) {
            self.programs.scroll_into_view(self.wiz.selected);
        }
        true
    }
}

/// Программа целиком: `args` - аргументы после имени (`/bin/rxapps` выбрал
/// её по заглушке `/bin/appwiz`).
pub fn main(args: Vec<String>) {
    let mut args = args.into_iter();
    let first = args.next().unwrap_or_default();
    // Имя программы Windows бывает из нескольких слов.
    let rest: Vec<String> = args.collect();
    let second = (!rest.is_empty()).then(|| rest.join(" "));
    if first == "--system" {
        let code = second.as_deref().map_or(2, act::run_system);
        std::process::exit(code as i32);
    }
    let remove = (first == "--remove").then(|| second.clone().unwrap_or_default());
    let leftovers = first == "--leftovers";
    let mut window = AppwizWindow::load();
    window.window.set_title(TITLE);
    window.wiz = Wiz::new();
    if let Some(name) = &remove {
        window.wiz.ask_remove_named(name);
    } else if leftovers {
        window.wiz.leftovers();
    }
    window.project();
    println(&format!("appwiz: window '{}' opened (RustXaml)", TITLE.split('\x1f').next().unwrap_or(TITLE)));
    if let Err(error) = App::new().run(window) {
        println(&format!("appwiz: FAILED {error}"));
        std::process::exit(1);
    }
    println("appwiz: closing on request");
}
