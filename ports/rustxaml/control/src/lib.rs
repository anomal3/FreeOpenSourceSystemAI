// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! «Панель управления» на RustXaml, 23.12: замена «Администрирования».
//!
//! Одно окно, из которого находится любой инструмент машины: категории со
//! ссылками-задачами, вид «Значки» (всё по алфавиту, как «Все элементы» в
//! Windows) и поиск - по бытовому слову и по имени Windows (`appwiz.cpl`).
//! Сама ничего не настраивает: открывает программу или страницу
//! «Параметров» ([`catalog`]).
//!
//! `control` - главная; `control --page <категория>`; `control --search
//! <слово>`. Запускает её `/bin/rxapps` по заглушке `/bin/control`;
//! `/bin/admin` (прежнее имя) открывает её же.

mod catalog;
mod icons;
mod sys;

use rustxaml::prelude::*;
use rustxaml::Value;

use crate::catalog::{CATEGORIES, Go, ITEMS, Item};
use crate::icons::Icons;
use crate::sys::println;

/// Имя окна для стола и стенда и подпись в заголовке (`Имя\x1fПодпись`).
const TITLE: &str = "Control Panel\x1fПанель управления";

#[derive(Default, PartialEq, Clone, ViewModel)]
struct Link {
    text: String,
    go: String,
    here: bool,
}

/// Категория или инструмент. `go` - адрес ссылки: `c<категория>`,
/// `i<пункт>`, `i<пункт>.<задача>`, `t<категория>.<задача>`.
#[derive(Default, PartialEq, Clone, ViewModel)]
struct Card {
    icon: String,
    title: String,
    about: String,
    place: String,
    go: String,
    links: Vec<Link>,
}

#[derive(Default, ViewModel)]
struct ControlModel {
    crumb: String,
    heading: String,
    query: String,
    status: String,
    has_status: bool,
    can_back: bool,
    can_up: bool,
    back_ink: f32,
    up_ink: f32,
    show_view: bool,
    view_index: i32,
    show_home: bool,
    show_icons: bool,
    show_page: bool,
    show_found: bool,
    show_empty: bool,
    home: Vec<Card>,
    all: Vec<Card>,
    page: Vec<Card>,
    nav: Vec<Link>,
    results: Vec<Card>,
    picked: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Place {
    #[default]
    Home,
    Category(usize),
}

#[xaml("control.xaml")]
struct ControlWindow {
    vm: ControlModel,
    icons: Option<Icons>,
    place: Place,
    back: Vec<Place>,
    /// Вид «Значки» вместо «Категорий».
    flat: bool,
    /// Есть ли программа: спрашивается один раз.
    present: Vec<bool>,
}

/// Файл, где помнится вид.
fn view_file() -> Option<std::path::PathBuf> {
    Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config/control.view"))
}

fn exists(go: Go) -> bool {
    match go {
        Go::Prog(line) => {
            let name = line.split(' ').next().unwrap_or(line);
            cfg!(not(target_os = "freeos")) || std::path::Path::new("/bin").join(name).exists()
        }
        Go::Page(_) | Go::Window(_) => true,
    }
}

fn open(caption: &str, go: Go) -> Result<(), String> {
    let done = match go {
        Go::Prog(line) => sys::spawn(&format!("/bin/{line}")).map(|id| format!("started '/bin/{line}' as {id}")),
        Go::Page(page) => sys::desktop(&format!("ui open settings {page}")),
        Go::Window(window) => sys::desktop(&format!("ui open {window}")),
    };
    match done {
        Ok(what) => {
            println(&format!("control: open '{caption}' -> {what}"));
            Ok(())
        }
        Err(why) => {
            println(&format!("control: cannot open '{caption}': {why}"));
            Err(format!("«{caption}»: {why}"))
        }
    }
}

impl ControlWindow {
    fn icon(&self, name: &str) -> String {
        // Снимки на хосте (`cargo test`): значки из assets вместо пачки системы.
        #[cfg(test)]
        if let Ok(dir) = std::env::var("CONTROL_ICONS") {
            return format!("{dir}/{name}.png");
        }
        self.icons.as_ref().map_or_else(String::new, |icons| icons.path(name))
    }

    fn card(&self, index: usize, item: &Item) -> Card {
        let links = item
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, task)| exists(task.go))
            .map(|(at, task)| Link { text: String::from(task.caption), go: format!("i{index}.{at}"), here: false })
            .collect();
        let own = item.places.first().and_then(|key| catalog::category(key)).map_or("", |at| CATEGORIES[at].caption);
        Card { icon: self.icon(item.icon), title: String::from(item.caption), about: String::from(item.hint), place: String::from(own), go: format!("i{index}"), links }
    }

    fn items(&self) -> impl Iterator<Item = (usize, &'static Item)> + '_ {
        ITEMS.iter().enumerate().filter(|(index, _)| self.present.as_slice().get(*index).copied().unwrap_or(true))
    }

    /// Строки, которые не меняются, пока окно открыто.
    fn fill(&mut self) {
        self.present = ITEMS.iter().map(|item| exists(item.go)).collect();
        self.vm.home = CATEGORIES
            .iter()
            .enumerate()
            .map(|(at, category)| Card {
                icon: self.icon(category.icon),
                title: String::from(category.caption),
                go: format!("c{at}"),
                links: category
                    .tasks
                    .iter()
                    .enumerate()
                    .filter(|(_, task)| exists(task.go))
                    .map(|(n, task)| Link { text: String::from(task.caption), go: format!("t{at}.{n}"), here: false })
                    .collect(),
                ..Card::default()
            })
            .collect();
        let mut all: Vec<Card> = self.items().map(|(index, item)| self.card(index, item)).collect();
        all.sort_by_key(|card| catalog::lower(&card.title));
        self.vm.all = all;
    }

    fn project(&mut self) {
        let query = self.vm.query.trim().to_string();
        let searching = !query.is_empty();
        if searching {
            let mut found: Vec<(u32, String, Card)> = self
                .items()
                .filter_map(|(index, item)| catalog::rank(item, &query).map(|rank| (rank, catalog::lower(item.caption), self.card(index, item))))
                .collect();
            found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
            let results: Vec<Card> = found.into_iter().map(|(_, _, card)| card).collect();
            if self.vm.results != results {
                let picked = if results.is_empty() { -1 } else { 0 };
                self.vm.results = results;
                self.vm.picked = picked;
            }
        }
        let mut page = String::new();
        if let Place::Category(at) = self.place {
            let key = CATEGORIES[at].key;
            page = String::from(CATEGORIES[at].caption);
            let cards: Vec<Card> = self.items().filter(|(_, item)| item.places.contains(&key)).map(|(index, item)| self.card(index, item)).collect();
            if self.vm.page != cards {
                self.vm.page = cards;
            }
            self.vm.nav = CATEGORIES.iter().enumerate().map(|(n, c)| Link { text: String::from(c.caption), go: format!("c{n}"), here: n == at }).collect();
        }
        let vm = &mut self.vm;
        let empty = searching && vm.results.as_slice().is_empty();
        let home = self.place == Place::Home;
        vm.show_found = searching && !empty;
        vm.show_empty = empty;
        vm.show_page = !searching && !home;
        vm.show_home = !searching && home && !self.flat;
        vm.show_icons = !searching && home && self.flat;
        vm.show_view = !searching && home;
        vm.view_index = i32::from(self.flat);
        vm.can_up = searching || !home;
        vm.can_back = searching || !self.back.is_empty();
        // Стрелка выключенной кнопки бледнее: у `Path` цвет свой, не кнопки.
        vm.back_ink = if vm.can_back { 1.0 } else { 0.35 };
        vm.up_ink = if vm.can_up { 1.0 } else { 0.35 };
        vm.crumb = if searching {
            String::from("Панель управления  ›  Поиск")
        } else if home {
            String::from(if self.flat { "Панель управления  ›  Все элементы" } else { "Панель управления" })
        } else {
            format!("Панель управления  ›  {page}")
        };
        vm.heading = if searching {
            format!("Найдено: {}", vm.results.as_slice().len())
        } else if home {
            String::from("Настройка параметров компьютера")
        } else {
            page
        };
        vm.has_status = !vm.status.is_empty();
    }

    fn visit(&mut self, place: Place) {
        if place != self.place {
            self.back.push(self.place);
            self.place = place;
        }
        self.vm.query.clear();
        self.vm.status.clear();
        self.project();
        match place {
            Place::Home => println("control: home"),
            Place::Category(at) => println(&format!("control: page {}: {} item(s)", CATEGORIES[at].key, self.vm.page.as_slice().len())),
        }
    }

    /// Ссылка по адресу (см. [`Card`]).
    fn go(&mut self, address: &str) {
        let Some(kind) = address.get(..1) else { return };
        let mut numbers = address[1..].split('.').map(|n| n.parse::<usize>().unwrap_or(usize::MAX));
        let first = numbers.next().unwrap_or(usize::MAX);
        let second = numbers.next();
        let target = match (kind, second) {
            ("c", _) if first < CATEGORIES.len() => return self.visit(Place::Category(first)),
            ("t", Some(at)) => CATEGORIES.get(first).and_then(|c| c.tasks.get(at)).map(|t| (t.caption, t.go)),
            ("i", Some(at)) => ITEMS.get(first).and_then(|i| i.tasks.get(at)).map(|t| (t.caption, t.go)),
            ("i", None) => ITEMS.get(first).map(|i| (i.caption, i.go)),
            _ => None,
        };
        if let Some((caption, go)) = target {
            self.vm.status = open(caption, go).err().unwrap_or_default();
            self.project();
        }
    }

    fn loaded(&mut self, _: &RoutedArgs) {
        self.search.focus();
    }

    fn go_click(&mut self, e: &RoutedArgs) {
        let address = match e.sender().get("Tag") {
            Value::Text(text) => text.to_string(),
            Value::Data(data) => data.1.to_text(),
            _ => return,
        };
        self.go(&address);
    }

    fn back_click(&mut self, _: &RoutedArgs) {
        self.go_back();
    }

    fn go_back(&mut self) {
        if !self.vm.query.is_empty() {
            self.vm.query.clear();
        } else if let Some(place) = self.back.pop() {
            self.place = place;
        }
        self.vm.status.clear();
        self.project();
    }

    fn home_click(&mut self, _: &RoutedArgs) {
        self.visit(Place::Home);
    }

    fn view_changed(&mut self, _: &RoutedArgs) {
        let flat = self.view.selected_index() == Some(1);
        if flat == self.flat {
            return;
        }
        self.flat = flat;
        if let Some(file) = view_file() {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(file, if flat { "icons\n" } else { "categories\n" });
        }
        println(&format!("control: view {}", if flat { "icons" } else { "categories" }));
        self.project();
    }

    fn search_changed(&mut self, _: &RoutedArgs) {
        // Событие приходит раньше, чем привязка обновит модель.
        self.vm.query = self.search.text();
        self.vm.status.clear();
        self.project();
        let query = self.vm.query.trim().to_string();
        if !query.is_empty() {
            let first = self.vm.results.as_slice().first().map_or("", |card| card.title.as_str());
            println(&format!("control: search '{query}' -> {} item(s), first '{first}'", self.vm.results.as_slice().len()));
        }
    }

    fn open_picked(&mut self) {
        let at = usize::try_from(self.vm.picked).unwrap_or(usize::MAX);
        if let Some(address) = self.vm.results.as_slice().get(at).map(|card| card.go.clone()) {
            self.go(&address);
        }
    }

    fn found_click(&mut self, e: &RoutedArgs) {
        if let Some(at) = e.index() {
            self.vm.picked = at as i32;
            self.open_picked();
        }
    }

    fn key(&mut self, e: &RoutedArgs) {
        let count = self.vm.results.as_slice().len() as i32;
        let searching = self.vm.show_found;
        let name = e.key_name().to_ascii_uppercase();
        let handled = match (e.key(), name.as_str()) {
            (Some(Key::Escape), _) if self.vm.can_back => {
                self.go_back();
                self.search.focus();
                true
            }
            (Some(Key::Enter), _) if searching && (self.search.is_focused() || self.found.is_focused()) => {
                self.open_picked();
                true
            }
            (Some(Key::Down), _) if searching && self.search.is_focused() => {
                self.vm.picked = (self.vm.picked + 1).min(count - 1);
                true
            }
            (Some(Key::Up), _) if searching && self.search.is_focused() => {
                self.vm.picked = (self.vm.picked - 1).max(0);
                true
            }
            (_, "F") if e.modifiers().command => {
                self.search.focus();
                self.search.select_all();
                true
            }
            _ => false,
        };
        if handled {
            if searching && self.vm.picked >= 0 {
                self.found.scroll_into_view(self.vm.picked as usize);
            }
            e.set_handled();
        }
    }
}

fn window(args: &[String]) -> ControlWindow {
    let mut window = ControlWindow::load();
    window.icons = Some(Icons::new(CATEGORIES.iter().map(|c| c.icon).chain(ITEMS.iter().map(|i| i.icon))));
    window.flat = view_file().and_then(|file| std::fs::read_to_string(file).ok()).is_some_and(|text| text.trim() == "icons");
    window.fill();
    let value = args.get(1).map(|_| args[1..].join(" ")).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("--page") => match catalog::category(&value) {
            Some(at) => window.place = Place::Category(at),
            None => println(&format!("control: no category '{value}'")),
        },
        Some("--search") => window.vm.query = value,
        _ => {}
    }
    window.project();
    window
}

/// Программа целиком: `args` - аргументы после имени.
pub fn main(args: Vec<String>) {
    let window = window(&args);
    window.window.set_title(TITLE);
    println(&format!("control: ready, {} item(s) of {} in {} categories", window.vm.all.as_slice().len(), ITEMS.len(), CATEGORIES.len()));
    if let Err(error) = App::new().run(window) {
        println(&format!("control: FAILED {error}"));
        std::process::exit(1);
    }
    println("control: closing on request");
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustxaml::{Backend, Host};

    fn host(args: &[&str], flat: bool) -> Host {
        let args: Vec<String> = args.iter().map(|a| String::from(*a)).collect();
        let mut window = window(&args);
        window.flat = flat;
        window.project();
        let mut host = Host::new(window);
        host.resize(1040.0, 700.0, 1.0);
        host
    }

    fn snapshot(host: &mut Host, name: &str) {
        if let Ok(dir) = std::env::var("CONTROL_SNAPSHOT") {
            std::fs::write(format!("{dir}/{name}.png"), host.render(Backend::Cpu).to_png()).unwrap();
        }
    }

    #[test]
    fn every_link_leads_somewhere() {
        for item in ITEMS {
            assert!(!item.places.is_empty(), "{}", item.caption);
            for key in item.places {
                assert!(catalog::category(key).is_some(), "{}: {key}", item.caption);
            }
            let twins = ITEMS.iter().filter(|other| other.go == item.go).count();
            assert_eq!(twins, 1, "{}: та же ссылка дважды", item.caption);
        }
    }

    #[test]
    fn plain_words_and_windows_names_find_the_tool_first() {
        let first = |query: &str| {
            let mut found: Vec<_> = ITEMS.iter().filter_map(|i| catalog::rank(i, query).map(|r| (r, i.caption))).collect();
            found.sort();
            found.first().map_or("", |f| f.1)
        };
        assert_eq!(first("appwiz.cpl"), "Программы и компоненты");
        assert_eq!(first("удалить программу"), "Программы и компоненты");
        assert_eq!(first("громкость"), "Звук");
        assert_eq!(first("пароль"), "Учётные записи");
        assert_eq!(first("учетные"), "Учётные записи");
        assert_eq!(first("брандмауэр"), "Сетевой фильтр");
        assert_eq!(first("обои"), "Фон рабочего стола");
        assert_eq!(first("zzz"), "");
    }

    #[test]
    fn the_pages_draw() {
        let mut home = host(&[], false);
        assert_eq!(home.window::<ControlWindow>().vm.home.len(), 8);
        snapshot(&mut home, "home");
        let mut icons = host(&[], true);
        snapshot(&mut icons, "icons");
        assert!(icons.window::<ControlWindow>().vm.show_icons);
        let mut page = host(&["--page", "network"], false);
        assert!(page.window::<ControlWindow>().vm.show_page);
        snapshot(&mut page, "network");
        let mut found = host(&["--search", "диск"], false);
        snapshot(&mut found, "search");
        assert!(found.window::<ControlWindow>().vm.show_found);
        assert_eq!(found.window::<ControlWindow>().vm.picked, 0);
    }
}
