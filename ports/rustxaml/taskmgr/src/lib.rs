// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Диспетчер задач FossAi на RustXaml (22.12) — по образцу Argus
//! (github.com/Ray-lea/Argus: диспетчер задач для Windows на Rust и GPUI).
//! Код Argus не переносится (он на Windows API, лицензия AGPL) — взяты
//! функции и подача:
//!
//! * «Процессы» — виды «Приложения» (по программе и окну), «Дерево»,
//!   «Список»; поиск, сортировка щелчком по столбцу, «Снять задачу»,
//!   «Завершить дерево», несколько строк сразу (Ctrl/Shift), приоритет,
//!   подробности процесса (потоки, открытые файлы, пакет `.fpk` и его права,
//!   командная строка, пользователь), пометки «Не отвечает» и
//!   «Родная / Слой Linux / Proton»;
//! * «Производительность» — живые графики ЦП (и каждого ядра), памяти,
//!   диска, сети; модель и частота процессора, видеокарты;
//! * «История» — по минутам: кто ел ЦП и память (`history.rs`; только пока
//!   окно открыто — «ноль в простое»);
//! * «Автозагрузка и службы» (`startup.rs`), «Сеть и порты» (какой процесс
//!   слушает порт или держит соединение, разорвать), «Кто держит файл».
//!
//! Данные — `SYS_TASKS` и `SYS_PROCINFO` (`model.rs`, `sys.rs`). Чужие
//! процессы снимает и чужие соединения рвёт только администратор: окно UAC
//! и помощник `taskmgr --system …` от root.
//!
//! Ключи запуска (их любит стенд): `--page processes|performance|history|
//! startup|ports|files`, `--view apps|tree|list`, `--select <имя>`,
//! `--find <часть пути>`, `--minute <секунд>` (длина «минуты» истории).

mod history;
mod model;
mod startup;
mod sys;

use std::time::Duration;

use rustxaml::TimerId;
use rustxaml::prelude::*;
use user_abi::PrioClass;

use crate::history::History;
use crate::model::{Flavor, Monitor, Process, rate_text, size_text};
use crate::sys::println;

/// Имя окна для стола и стенда и подпись в заголовке (`Имя\x1fПодпись`).
const TITLE: &str = "Task Manager\x1fДиспетчер задач";
/// Сколько точек у живого графика: две минуты при обновлении раз в секунду.
const POINTS: usize = 120;

const PAGES: [(&str, &str, &str); 6] = [
    ("processes", "M4,6 H20 M4,12 H20 M4,18 H20", "Процессы"),
    ("performance", "M2,13 H7 L10,5 L14,19 L17,11 H22", "Производительность"),
    ("history", "M12,3 A9,9 0 1 0 12.01,3 Z M12,7 V12 L15,14", "История"),
    ("startup", "M12,3 V12 M6.3,6.8 A8,8 0 1 0 17.7,6.8", "Автозагрузка и службы"),
    ("ports", "M4,8 H19 M15,4 L19,8 L15,12 M20,16 H5 M9,12 L5,16 L9,20", "Сеть и порты"),
    ("files", "M6,3 H14 L19,8 V21 H6 Z M14,3 V8 H19", "Кто держит файл"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum View {
    #[default]
    Apps,
    Tree,
    List,
}

impl View {
    fn name(self) -> &'static str {
        match self {
            View::Apps => "apps",
            View::Tree => "tree",
            View::List => "list",
        }
    }
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct NavRow {
    /// Значок раздела: контур 24 x 24 (общий набор линейных значков).
    icon: String,
    title: String,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct ProcRow {
    /// Значок строки: буква и цвет по роду процесса.
    badge: String,
    badge_color: String,
    /// Настоящий значок программы (`Window::add_image`), если он у неё есть: тогда буквы нет.
    icon: String,
    /// Строка-заголовок группы: полужирная, со своим фоном (стиль строки в разметке).
    head: bool,
    /// Стрелка заголовка группы.
    chevron: String,
    name: String,
    pid: String,
    pid_v: f64,
    status: String,
    kind: String,
    cpu: String,
    cpu_v: f64,
    mem: String,
    mem_v: f64,
    disk: String,
    disk_v: f64,
    net: String,
    net_v: f64,
    threads: String,
    threads_v: f64,
    prio: String,
    user: String,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct FileLine {
    fd: String,
    kind: String,
    path: String,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct MeterRow {
    title: String,
    value: String,
    /// Последние значения для `Chart`, сколько их было всего и верх шкалы.
    spark: String,
    count: f64,
    top: f64,
    color: String,
    fill: String,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct StatRow {
    label: String,
    value: String,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct VolumeRow {
    name: String,
    detail: String,
    used: f64,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct CoreRow {
    name: String,
    value: String,
    graph: String,
    count: f64,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct LeaderRow {
    name: String,
    cpu: String,
    cpu_v: f64,
    mem: String,
    mem_v: f64,
    minutes: String,
    minutes_v: f64,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct MinuteRow {
    time: String,
    cpu: String,
    cpu_v: f64,
    mem: String,
    mem_v: f64,
    top_cpu: String,
    top_mem: String,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct StartRow {
    state: String,
    kind: String,
    name: String,
    command: String,
    user: String,
    running: String,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct PortRow {
    proto: String,
    port: String,
    port_v: f64,
    remote: String,
    state: String,
    process: String,
    pid: String,
    queue: String,
}

#[derive(Default, PartialEq, Clone, ViewModel)]
struct HolderRow {
    process: String,
    pid: String,
    fd: String,
    path: String,
}

#[derive(Default, ViewModel)]
struct TaskModel {
    nav_rows: Vec<NavRow>,
    page: i32,
    heading: String,
    summary: String,
    search_hint: String,
    query: String,
    has_search: bool,
    status: String,
    page_processes: bool,
    page_performance: bool,
    page_history: bool,
    page_startup: bool,
    page_ports: bool,
    page_files: bool,
    // Процессы.
    view_apps: String,
    view_tree: String,
    view_list: String,
    proc_rows: Vec<ProcRow>,
    proc_selected: i32,
    detail_shown: bool,
    detail_title: String,
    detail_text: String,
    detail_files_title: String,
    detail_files: Vec<FileLine>,
    // Производительность.
    meters: Vec<MeterRow>,
    meter: i32,
    meter_title: String,
    meter_model: String,
    meter_axis: String,
    meter_values: String,
    meter_count: f64,
    meter_top: f64,
    meter_color: String,
    meter_fill: String,
    stats: Vec<StatRow>,
    volumes: Vec<VolumeRow>,
    volumes_shown: bool,
    cores_title: String,
    cores_shown: bool,
    cores: Vec<CoreRow>,
    // История.
    hours1: String,
    hours6: String,
    hours24: String,
    history_info: String,
    history_cpu_title: String,
    history_mem_title: String,
    history_cpu: String,
    history_mem: String,
    leaders: Vec<LeaderRow>,
    minute_rows: Vec<MinuteRow>,
    // Автозагрузка.
    startup_hint: String,
    toggle_text: String,
    start_rows: Vec<StartRow>,
    // Порты и файлы.
    port_rows: Vec<PortRow>,
    files_hint: String,
    holder_rows: Vec<HolderRow>,
    // Карточка.
    dialog_shown: bool,
    dialog_title: String,
    dialog_text: String,
    run_shown: bool,
    run_text: String,
    primary_text: String,
}

/// Что спрашивает карточка.
#[derive(Clone, Debug, PartialEq, Default)]
enum Ask {
    #[default]
    None,
    /// «Запустить задачу».
    Run,
    /// Снять процессы (дерево или несколько строк).
    End(Vec<u32>, String),
    /// Нужен администратор: строка для помощника и что сказать.
    Elevate(String, String),
}

#[xaml("taskmgr.xaml")]
struct TaskmgrWindow {
    vm: TaskModel,
    mon: Monitor,
    history: History,
    view: View,
    /// PID каждой строки таблицы процессов (в порядке модели).
    pids: Vec<u32>,
    /// Номер группы у строки-заголовка «Приложений» (иначе `None`).
    headers: Vec<Option<usize>>,
    /// Свёрнутые группы «Приложений».
    collapsed: Vec<usize>,
    /// Строки «Приложений»: группа процессов на строку.
    groups: Vec<Vec<u32>>,
    detail_pid: Option<u32>,
    sockets: Vec<model::Socket>,
    holders: Vec<(u32, u32, usize, String)>,
    entries: Vec<startup::Entry>,
    accounts: Vec<(String, u32)>,
    cpu_model: (String, u32),
    /// Датчики процессора (`PROCINFO_SENSORS`): только то, что отдал процессор.
    sensors: Vec<(String, String)>,
    net: Option<user_abi::NetInfo>,
    gpus: Vec<String>,
    graphs: [Vec<f64>; 4],
    /// Значки программ: путь и имя картинки окна (пусто - значка нет).
    icons: std::cell::RefCell<Vec<(String, String)>>,
    cores: Vec<Vec<f64>>,
    /// Сколько значений получили графики с открытия окна.
    samples: u64,
    hours: u64,
    ask: Ask,
    /// Строка помощника, которую ядро ещё держит в окне UAC.
    elevating: Option<String>,
    select_name: Option<String>,
    last_summary: String,
    last_ports: String,
    shown_page: i32,
    timer: Option<TimerId>,
    ticks: u64,
    was_minimized: bool,
    /// Снимок идёт от таймера (а не от действия человека).
    timed: bool,
    /// Мс за последние десять снимков: сбор данных, сборка модели.
    spent: [u64; 2],
    /// Выбранный процесс, о котором уже сказано в журнал.
    said_selected: u32,
    /// Выбранные процессы (PID) — выбор переживает смену строк.
    wanted: Vec<u32>,
    /// Строка, которую выбрал сам Диспетчер под `wanted` (`-1` — нет).
    shown_index: i32,
}

/// Область графика для `Path` с `Stretch="Fill"`: многоугольник от нуля;
/// крошечный треугольник в (0,0) держит верх шкалы на `max`.
fn area(values: &[f64], max: f64, points: usize) -> String {
    let n = points.max(2);
    let pad = n.saturating_sub(values.len());
    let tail = &values[values.len().saturating_sub(n)..];
    let max = if max > 0.0 { max } else { 1.0 };
    let mut out = String::from("M0,0 L0.01,0 L0.01,0.01 Z M0,100");
    for i in 0..n {
        let v = if i < pad { 0.0 } else { tail[i - pad] };
        let y = 100.0 - (v / max * 100.0).clamp(0.0, 100.0);
        out.push_str(&format!(" L{i},{y:.1}"));
    }
    out.push_str(&format!(" L{},100 Z", n - 1));
    out
}

/// Последние `points` значений для живого графика (`Chart`): через пробел, новое в конце.
fn series(values: &[f64], points: usize) -> String {
    use std::fmt::Write;
    // Одно значение про запас: левый край графика - между двумя.
    let tail = &values[values.len().saturating_sub(points + 2)..];
    let mut out = String::with_capacity(tail.len() * 5);
    for v in tail {
        let _ = if v.fract() == 0.0 { write!(out, "{v} ") } else { write!(out, "{v:.1} ") };
    }
    out
}

/// Цвет заливки под линией: тот же оттенок, прозрачнее.
fn faint(color: &str, alpha: u8) -> String {
    format!("#{alpha:02X}{}", color.trim_start_matches('#'))
}

fn push(history: &mut Vec<f64>, value: f64) {
    history.push(value);
    if history.len() > POINTS + 2 {
        history.remove(0);
    }
}

/// Скорость в ячейке таблицы: ноль - прочерк (строка из нулей - шум).
fn rate_cell(bytes_per_s: u64) -> String {
    if bytes_per_s == 0 { String::from("—") } else { rate_text(bytes_per_s) }
}

fn pct(v: f64) -> String {
    if v < 0.05 {
        String::from("0 %")
    } else if v >= 9.95 {
        format!("{v:.0} %")
    } else {
        format!("{v:.1} %").replace('.', ",")
    }
}

/// Время минуты по местному часовому поясу: `ДД.ММ ЧЧ:ММ`.
fn minute_text(at: u64) -> String {
    let local = at as i64 + i64::from(sys::tz_offset_minutes()) * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    let (_, month, day) = civil(days);
    format!("{day:02}.{month:02} {:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

/// Дни от 1970-01-01 в год, месяц, день (алгоритм Говарда Хиннанта).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

impl TaskmgrWindow {
    fn user_name(&self, uid: Option<u32>) -> String {
        match uid {
            None => String::from("система"),
            Some(0) if !self.accounts.iter().any(|(_, u)| *u == 0) => String::from("root"),
            Some(uid) => self.accounts.iter().find(|(_, u)| *u == uid).map_or_else(|| uid.to_string(), |(n, _)| n.clone()),
        }
    }

    fn page_name(&self) -> &'static str {
        PAGES.as_slice().get(self.vm.page.max(0) as usize).map_or("processes", |p| p.0)
    }

    /// Снимок раз в секунду: данные, история, модель.
    fn tick_timer(&mut self) {
        self.timed = true;
        self.tick();
        self.timed = false;
    }

    fn tick(&mut self) {
        self.ticks += 1;
        let began = sys::uptime_ms();
        self.mon.refresh();
        self.spent[0] += sys::uptime_ms() - began;
        // Датчики и сеть — только пока открыта «Производительность» (ноль в простое).
        let minimized = self.window.is_minimized();
        if self.page_name() == "performance" && !minimized {
            self.sensors = sys::sensors();
            self.net = sys::netinfo();
        }
        self.samples += 1;
        push(&mut self.graphs[0], self.mon.cpu_total);
        let total = self.mon.info.frames_total.max(1) as f64;
        push(&mut self.graphs[1], self.mon.mem_used() as f64 * 100.0 / total);
        push(&mut self.graphs[2], self.mon.disk_rate as f64);
        push(&mut self.graphs[3], self.mon.net_rate as f64);
        self.cores.resize(self.mon.per_cpu.len(), Vec::new());
        for (i, load) in self.mon.per_cpu.iter().enumerate() {
            push(&mut self.cores[i], *load);
        }
        if let Some(minute) = self.history.sample(&self.mon, sys::time_now()) {
            println(&format!(
                "taskmgr: history minute {} stored: cpu {:.1}%, top {}",
                minute.at,
                minute.cpu,
                minute.top_cpu.first().map_or("-", |(n, _)| n.as_str())
            ));
        }
        if minimized != self.was_minimized {
            self.was_minimized = minimized;
            println(if minimized { "taskmgr: minimized, only the history goes on" } else { "taskmgr: shown again" });
        }
        // Свёрнутому окну нужны только история и ряды графиков: ни строк, ни надписей.
        if self.timed && minimized {
            return;
        }
        if self.page_name() == "ports" {
            self.sockets = model::sockets();
        }
        if let Some(name) = self.select_name.take() {
            self.select_by_name(&name);
        }
        self.drive_elevation();
        let projected = sys::uptime_ms();
        // «Процессы» по таймеру - раз в две секунды (как «Обычная» скорость
        // в Windows): таблица - самое дорогое место окна; данные и история
        // собираются каждую секунду, действия человека обновляют сразу.
        if !(self.timed && self.page_name() == "processes" && self.ticks % 2 == 1) {
            self.project();
        }
        self.spent[1] += sys::uptime_ms() - projected;
        // Своя цена за десять снимков: сбор данных и сборка модели, мс (для стенда).
        if self.ticks % 10 == 0 {
            println(&format!("taskmgr: cost of 10 ticks on page {}: refresh {} ms, project {} ms", self.page_name(), self.spent[0], self.spent[1]));
            self.spent = [0; 2];
        }
    }

    // ------------------------------------------------------------------
    // Модель
    // ------------------------------------------------------------------

    fn project(&mut self) {
        let page = self.page_name();
        let vm = &mut self.vm;
        vm.page_processes = page == "processes";
        vm.page_performance = page == "performance";
        vm.page_history = page == "history";
        vm.page_startup = page == "startup";
        vm.page_ports = page == "ports";
        vm.page_files = page == "files";
        vm.has_search = page == "processes" || page == "files";
        vm.search_hint =
            String::from(if page == "files" { "Часть пути: /home/user/doc.txt" } else { "Поиск: имя, PID, путь" });
        if self.shown_page != vm.page {
            self.shown_page = vm.page;
            println(&format!("taskmgr: page {page}"));
            if page == "startup" {
                self.entries = startup::read();
            }
            if page == "ports" {
                self.sockets = model::sockets();
            }
        }
        let apps = self.mon.processes.iter().filter(|p| p.window.is_some()).count();
        let kernel = self.mon.processes.iter().filter(|p| p.flavor == Flavor::Kernel).count();
        let summary = format!(
            "taskmgr: {} task(s): {} process(es), {apps} app(s), {} background, {kernel} kernel",
            self.mon.tasks.len(),
            self.mon.processes.len(),
            self.mon.processes.len() - apps - kernel
        );
        if summary != self.last_summary {
            println(&summary);
            if self.mon.processes.iter().any(|p| p.hung()) {
                let hung: Vec<String> = self.mon.processes.iter().filter(|p| p.hung()).map(|p| format!("#{} '{}'", p.pid, p.label())).collect();
                println(&format!("taskmgr: not responding: {}", hung.join(", ")));
            }
            self.last_summary = summary;
        }
        match page {
            "processes" => self.project_processes(),
            "performance" => self.project_performance(),
            "history" => self.project_history(),
            "startup" => self.project_startup(),
            "ports" => self.project_ports(),
            _ => self.project_files(),
        }
        let vm = &mut self.vm;
        vm.heading = PAGES.as_slice().get(vm.page.max(0) as usize).map_or("", |p| p.2).to_string();
        if !matches!(self.ask, Ask::None) {
            self.project_dialog();
        } else {
            self.vm.dialog_shown = false;
        }
    }

    /// Процессы, прошедшие поиск.
    fn matches(&self, p: &Process) -> bool {
        let q = self.vm.query.trim().to_lowercase();
        if q.is_empty() || self.page_name() != "processes" {
            return true;
        }
        p.label().to_lowercase().contains(&q)
            || p.path.to_lowercase().contains(&q)
            || p.pid.to_string() == q
            || p.window.as_ref().is_some_and(|(t, _)| t.to_lowercase().contains(&q))
    }

    /// Имя картинки со значком программы `path`; пусто - своего значка у неё нет.
    /// Ядро спрашивается раз на программу, картинки держит окно.
    fn icon_of(&self, path: &str) -> String {
        if path.is_empty() {
            return String::new();
        }
        let mut icons = self.icons.borrow_mut();
        if let Some((_, name)) = icons.iter().find(|(known, _)| known == path) {
            return name.clone();
        }
        // 48 точек: при 100 % идёт уменьшенная вдвое копия, при 200 % - сама.
        let name = match sys::program_icon(path, 48) {
            Some(rgba) => {
                let name = format!("program:{path}");
                self.window.add_image(&name, rustxaml::ImageData::from_rgba(48, 48, rgba));
                name
            }
            None => String::new(),
        };
        println(&format!("taskmgr: icon of {path}: {}", if name.is_empty() { "none" } else { "ok" }));
        icons.push((path.to_string(), name.clone()));
        name
    }

    fn row_of(&self, p: &Process, name: String) -> ProcRow {
        let status = if p.hung() {
            String::from("Не отвечает")
        } else {
            match p.state.as_str() {
                "running" => "Работает",
                "ready" => "Готов",
                "blocked" => "Ожидает",
                _ => "—",
            }
            .to_string()
        };
        let kind = if p.service && p.flavor == Flavor::Native { String::from("Служба") } else { p.flavor.title().to_string() };
        let badge_color = match (p.flavor, p.service) {
            (Flavor::Kernel, _) => "#6B7280",
            (Flavor::Linux, _) => "#E59A3C",
            (Flavor::Proton, _) => "#9B6BDF",
            (Flavor::Native, true) => "#3FB37F",
            (Flavor::Native, false) => "#4C9AE6",
        };
        let badge = p.label().chars().next().map_or_else(String::new, |c| c.to_uppercase().collect());
        let icon = self.icon_of(&p.path);
        ProcRow {
            badge: if icon.is_empty() { badge } else { String::new() },
            badge_color: String::from(if icon.is_empty() { badge_color } else { "Transparent" }),
            icon,
            head: false,
            chevron: String::new(),
            name,
            pid: p.pid.to_string(),
            pid_v: f64::from(p.pid),
            status,
            kind,
            cpu: pct(p.cpu),
            cpu_v: p.cpu,
            mem: if p.mem_bytes > 0 { size_text(p.mem_bytes) } else { String::from("—") },
            mem_v: p.mem_bytes as f64,
            disk: rate_cell(p.disk_rate),
            disk_v: p.disk_rate as f64,
            net: rate_cell(p.net_rate),
            net_v: p.net_rate as f64,
            threads: p.threads.len().to_string(),
            threads_v: p.threads.len() as f64,
            prio: if p.flavor == Flavor::Kernel { String::from("—") } else { PrioClass::of(p.nice, p.policy).title().to_string() },
            user: self.user_name(p.uid),
        }
    }

    fn project_processes(&mut self) {
        let mut rows = Vec::new();
        let mut pids = Vec::new();
        let mut groups = Vec::new();
        match self.view {
            View::List => {
                for p in self.mon.processes.iter().filter(|p| self.matches(p)) {
                    let name = match &p.window {
                        Some((title, _)) if !title.is_empty() => format!("{} — {title}", p.label()),
                        _ => p.label(),
                    };
                    rows.push(self.row_of(p, name));
                    pids.push(p.pid);
                    groups.push(vec![p.pid]);
                }
            }
            View::Tree => {
                for (index, depth, last) in self.mon.tree_order() {
                    let p = &self.mon.processes[index];
                    if !self.matches(p) {
                        continue;
                    }
                    let indent = if depth == 0 {
                        String::new()
                    } else {
                        format!("{}{} ", "   ".repeat(depth - 1), if last { "└" } else { "├" })
                    };
                    rows.push(self.row_of(p, format!("{indent}{}", p.label())));
                    pids.push(p.pid);
                    groups.push(self.mon.tree_of(p.pid));
                }
            }
            View::Apps => {
                // Приложение — процесс с окном и все его потомки; остальное —
                // «фоновые» по программе (один файл — одна строка), ядро — само.
                let mut taken: Vec<u32> = Vec::new();
                let mut app_rows = Vec::new();
                for p in self.mon.processes.iter().filter(|p| p.window.is_some()) {
                    if taken.contains(&p.pid) {
                        continue;
                    }
                    let members = self.mon.tree_of(p.pid);
                    taken.extend(&members);
                    app_rows.push((p.pid, members));
                }
                let mut background: Vec<(String, Vec<u32>)> = Vec::new();
                for p in &self.mon.processes {
                    if taken.contains(&p.pid) {
                        continue;
                    }
                    let key = if p.flavor == Flavor::Kernel { format!("kernel:{}", p.pid) } else { p.path.clone() };
                    match background.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, members)) => members.push(p.pid),
                        None => background.push((key, vec![p.pid])),
                    }
                }
                let lead_pids: Vec<(u32, Vec<u32>)> = app_rows
                    .into_iter()
                    .chain(background.into_iter().map(|(_, m)| (m[0], m)))
                    .collect();
                for (lead, members) in lead_pids {
                    let Some(p) = self.mon.process(lead).cloned() else { continue };
                    let all: Vec<&Process> = members.iter().filter_map(|pid| self.mon.process(*pid)).collect();
                    if !all.iter().any(|m| self.matches(m)) {
                        continue;
                    }
                    let mut sum = p.clone();
                    sum.cpu = all.iter().map(|m| m.cpu).sum();
                    sum.mem_bytes = all.iter().map(|m| m.mem_bytes).sum();
                    sum.disk_rate = all.iter().map(|m| m.disk_rate).sum();
                    sum.net_rate = all.iter().map(|m| m.net_rate).sum();
                    sum.threads = all.iter().flat_map(|m| m.threads.clone()).collect();
                    if all.iter().any(|m| m.hung()) {
                        sum.window = Some((String::new(), true));
                    }
                    let group = if p.window.is_some() {
                        "Приложение"
                    } else if p.flavor == Flavor::Kernel {
                        "Ядро"
                    } else {
                        "Фоновый"
                    };
                    // Имя по-русски, без имени файла в скобках (файл - в подробностях).
                    let title = p.window.as_ref().map(|(t, _)| t.clone()).filter(|t| !t.is_empty());
                    let mut name = match model::app_title(&p.label()) {
                        Some(known) => known.to_string(),
                        None => title.unwrap_or_else(|| p.label()),
                    };
                    if all.len() > 1 {
                        name = format!("{name} ({})", all.len());
                    }
                    let mut row = self.row_of(&sum, name);
                    row.kind = match p.flavor {
                        Flavor::Linux => format!("{group} · Linux"),
                        Flavor::Proton => format!("{group} · Proton"),
                        _ if p.service && group == "Фоновый" => String::from("Служба"),
                        _ => group.to_string(),
                    };
                    rows.push(row);
                    pids.push(lead);
                    groups.push(members);
                }
            }
        }
        // «Приложения» и «Список» — самые прожорливые сверху (как в Windows):
        // приложения раньше фоновых, ядро в конце; ЦП с шагом 0,5 %, чтобы
        // строки не прыгали от шума, при равенстве — по PID.
        if self.view != View::Tree {
            let rank = |row: &ProcRow| -> u8 {
                if row.kind.starts_with("Приложение") {
                    0
                } else if row.kind.starts_with("Ядро") {
                    2
                } else {
                    1
                }
            };
            let mut order: Vec<usize> = (0..rows.len()).collect();
            order.sort_by(|&a, &b| {
                let (ra, rb) = (&rows[a], &rows[b]);
                let step = |v: f64| (v * 2.0).round() as i64;
                rank(ra).cmp(&rank(rb)).then(step(rb.cpu_v).cmp(&step(ra.cpu_v))).then(pids[a].cmp(&pids[b]))
            });
            rows = order.iter().map(|&i| rows[i].clone()).collect();
            pids = order.iter().map(|&i| pids[i]).collect();
            groups = order.iter().map(|&i| groups[i].clone()).collect();
        }
        // «Приложения», «Фоновые», «Система» со сворачиванием: строка-заголовок
        // (PID 0) перед каждой непустой группой; свёрнутая группа - только заголовок.
        let mut headers: Vec<Option<usize>> = vec![None; rows.len()];
        if self.view == View::Apps && self.vm.query.trim().is_empty() {
            const TITLES: [&str; 3] = ["Приложения", "Фоновые процессы", "Система"];
            let rank = |row: &ProcRow| -> usize {
                if row.kind.starts_with("Приложение") {
                    0
                } else if row.kind.starts_with("Ядро") {
                    2
                } else {
                    1
                }
            };
            let (mut out_rows, mut out_pids, mut out_groups, mut out_heads) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for group in 0..3 {
                let members: Vec<usize> = (0..rows.len()).filter(|&i| rank(&rows[i]) == group).collect();
                if members.is_empty() {
                    continue;
                }
                let closed = self.collapsed.contains(&group);
                let mut head = ProcRow::default();
                head.head = true;
                head.badge_color = String::from("Transparent");
                head.chevron = String::from(if closed { "M3,1 L7,5 L3,9" } else { "M1,3 L5,7 L9,3" });
                head.name = format!("{} ({})", TITLES[group], members.len());
                head.cpu = pct(members.iter().map(|&i| rows[i].cpu_v).sum());
                head.mem = size_text(members.iter().map(|&i| rows[i].mem_v as u64).sum());
                out_rows.push(head);
                out_pids.push(0);
                out_groups.push(Vec::new());
                out_heads.push(Some(group));
                if !closed {
                    for i in members {
                        out_rows.push(rows[i].clone());
                        out_pids.push(pids[i]);
                        out_groups.push(groups[i].clone());
                        out_heads.push(None);
                    }
                }
            }
            rows = out_rows;
            pids = out_pids;
            groups = out_groups;
            headers = out_heads;
        }
        let vm = &mut self.vm;
        let mark = |on: bool, text: &str| if on { format!("● {text}") } else { text.to_string() };
        vm.view_apps = mark(self.view == View::Apps, "Приложения");
        vm.view_tree = mark(self.view == View::Tree, "Дерево");
        vm.view_list = mark(self.view == View::List, "Список");
        let hung = self.mon.processes.iter().filter(|p| p.hung()).count();
        vm.summary = format!(
            "Процессов: {} · ЦП {} · память {} из {} · ядер: {}{}",
            self.mon.processes.len(),
            pct(self.mon.cpu_total),
            size_text(self.mon.mem_used()),
            size_text(self.mon.info.frames_total),
            self.mon.cpus,
            if hung > 0 { format!(" · не отвечают: {hung}") } else { String::new() }
        );
        // Выбор держится за PID, а не за номер строки: строки приходят,
        // уходят и меняются местами. Строка выбора — в модели
        // (`SelectedIndex` таблицы привязан к `proc_selected`): сменилась не
        // нами (щелчок, стрелки) — это выбор человека; несколько строк
        // (Ctrl/Shift) — из таблицы.
        self.sync_selection();
        self.wanted.retain(|pid| pids.contains(pid));
        if self.vm.proc_rows != rows {
            self.vm.proc_rows = rows;
            self.pids = pids;
            self.groups = groups;
        }
        self.headers = headers;
        let index = self.wanted.first().and_then(|pid| self.pids.iter().position(|p| p == pid)).map_or(-1, |i| i as i32);
        self.vm.proc_selected = index;
        self.shown_index = index;
        if self.vm.status.is_empty() {
            self.vm.status = String::from(
                "Delete — снять задачу · Ctrl+Delete — дерево · Enter — подробности · F2 — вид · F5 — обновить · Ctrl+1…6 — разделы",
            );
        }
        let selected = self.wanted.first().copied().unwrap_or(0);
        if selected != 0 && selected != self.said_selected {
            self.said_selected = selected;
            let name = self.mon.process(selected).map_or_else(String::new, Process::label);
            println(&format!("taskmgr: selected #{selected} '{name}'"));
        }
        if let Some(pid) = self.detail_pid
            && self.ticks % 3 == 0
        {
            self.fill_details(pid);
        }
    }

    fn fill_details(&mut self, pid: u32) {
        let Some(p) = self.mon.process(pid).cloned() else {
            self.vm.detail_title = format!("#{pid} завершился");
            return;
        };
        let mut lines = vec![
            format!("PID {} · {} · {}", p.pid, p.flavor.title(), self.user_name(p.uid)),
            format!("Файл: {}", if p.path.is_empty() { "— (задача ядра)" } else { p.path.as_str() }),
        ];
        if let Some((title, hung)) = &p.window {
            lines.push(format!("Окно: «{title}»{}", if *hung { " — не отвечает" } else { "" }));
        }
        if let Some((name, version, rights)) = model::package_of(&p.path) {
            lines.push(format!("Пакет: {name} {version} · права: {}", if rights.is_empty() { "нет" } else { rights.as_str() }));
        }
        lines.push(format!(
            "ЦП {} · всего {:.1} с · память {} · потоков {}",
            pct(p.cpu),
            p.cpu_ms as f64 / 1000.0,
            size_text(p.mem_bytes),
            p.threads.len()
        ));
        let mut files = Vec::new();
        match model::detail(p.pid) {
            Ok(d) => {
                if !d.cmdline.is_empty() {
                    lines.push(format!("Командная строка: {}", d.cmdline));
                }
                if p.flavor != Flavor::Native && !d.cwd.is_empty() {
                    lines.push(format!("Каталог: {}", d.cwd));
                }
                lines.push(format!("uid {} · gid {} · права программы: {}", d.uid, d.gid, if d.rights.is_empty() { "нет" } else { d.rights.as_str() }));
                let threads: Vec<String> = d.threads.iter().map(|t| format!("#{t}")).collect();
                lines.push(format!("Потоки: {}", threads.join(" ")));
                files = d
                    .files
                    .iter()
                    .map(|(fd, kind, path)| FileLine { fd: fd.to_string(), kind: kind.clone(), path: if path.is_empty() { String::from("—") } else { path.clone() } })
                    .collect();
                self.vm.detail_files_title = format!("Открыто: {}", d.files.len());
            }
            Err(user_abi::ERR_PERMISSION) => {
                lines.push(String::from("Открытые файлы и командная строка чужого процесса видны только администратору."));
                self.vm.detail_files_title = String::new();
            }
            Err(_) if p.flavor == Flavor::Kernel => {
                lines.push(String::from("Задача ядра: файлов и командной строки у неё нет."));
                self.vm.detail_files_title = String::new();
            }
            Err(code) => {
                lines.push(format!("Подробностей нет (код {code}): ядро старше 22.12?"));
                self.vm.detail_files_title = String::new();
            }
        }
        self.vm.detail_title = format!("{} — подробности", p.label());
        self.vm.detail_text = lines.join("\n");
        if self.vm.detail_files != files {
            self.vm.detail_files = files;
        }
    }

    fn project_performance(&mut self) {
        let m = &self.mon;
        let total = m.info.frames_total.max(1);
        let max_disk = self.graphs[2].iter().copied().fold(1.0, f64::max);
        let max_net = self.graphs[3].iter().copied().fold(1.0, f64::max);
        let count = self.samples as f64;
        const COLORS: [&str; 4] = ["#4C9AE6", "#9B6BDF", "#3FB37F", "#E59A3C"];
        let tops = [100.0, 100.0, max_disk, max_net];
        let row = |i: usize, title: &str, value: String| MeterRow {
            title: String::from(title),
            value,
            spark: series(&self.graphs[i], 40),
            count,
            top: tops[i],
            color: String::from(COLORS[i]),
            fill: faint(COLORS[i], 0x73),
        };
        let used = m.mem_used();
        let meters = vec![
            row(0, "ЦП", format!("{} · {}", pct(m.cpu_total), self.cpu_now_text())),
            row(1, "Память", format!("{} из {} ({:.0} %)", size_text(used), size_text(total), used as f64 * 100.0 / total as f64)),
            row(2, "Диск", rate_text(m.disk_rate)),
            row(3, "Сеть", rate_text(m.net_rate)),
        ];
        let meter = self.vm.meter.clamp(0, 3) as usize;
        let mut stats: Vec<StatRow> = Vec::new();
        let mut volumes: Vec<VolumeRow> = Vec::new();
        let stat = |stats: &mut Vec<StatRow>, label: &str, value: String| stats.push(StatRow { label: label.to_string(), value });
        let vm = &mut self.vm;
        if vm.meters != meters {
            vm.meters = meters;
        }
        vm.summary = format!("Обновление раз в секунду · график — последние {} с", POINTS);
        vm.cores_shown = meter == 0;
        match meter {
            0 => {
                vm.meter_title = String::from("ЦП");
                let (name, mhz) = &self.cpu_model;
                vm.meter_model = if name.is_empty() { String::from("Процессор") } else { name.clone() };
                vm.meter_axis = format!("Загрузка всех ядер, % — последние {POINTS} с");
                stat(&mut stats, "Загрузка", pct(m.cpu_total));
                // Датчики — только те, что процессор сам отдал; нет данных — нет строки.
                for (key, value) in &self.sensors {
                    let Ok(n) = value.parse::<f64>() else { continue };
                    match key.as_str() {
                        "freq_mhz" => stat(&mut stats, "Частота сейчас", ghz_text(n)),
                        "temp_core" => stat(&mut stats, "Температура ядра", celsius_text(n / 10.0)),
                        "temp_package" => stat(&mut stats, "Температура процессора", celsius_text(n / 10.0)),
                        "volt_mv" => stat(&mut stats, "Напряжение", format!("{:.3} В", n / 1000.0).replace('.', ",")),
                        _ => {}
                    }
                }
                if *mhz > 0 {
                    stat(&mut stats, "Базовая частота", ghz_text(f64::from(*mhz)));
                }
                stat(&mut stats, "Ядер", m.cpus.to_string());
                stat(&mut stats, "Процессов", m.processes.len().to_string());
                stat(&mut stats, "Потоков", m.tasks.len().to_string());
                stat(&mut stats, "Время работы", uptime_text(m.info.uptime_ms));
                vm.cores_title = format!("Загрузка по ядрам ({})", m.cpus);
                let cores: Vec<CoreRow> = self
                    .cores
                    .iter()
                    .enumerate()
                    .map(|(i, h)| CoreRow { name: format!("Ядро {i}"), value: pct(h.last().copied().unwrap_or(0.0)), graph: series(h, 60), count })
                    .collect();
                if vm.cores != cores {
                    vm.cores = cores;
                }
            }
            1 => {
                vm.meter_title = String::from("Память");
                vm.meter_model = size_text(total);
                vm.meter_axis = format!("Занято, % — последние {POINTS} с");
                let heap = m.info.heap_size.saturating_sub(m.info.heap_free);
                stat(&mut stats, "Занято", size_text(m.mem_used()));
                stat(&mut stats, "Свободно", size_text(m.info.frames_free));
                stat(&mut stats, "Куча ядра", format!("{} из {}", size_text(heap), size_text(m.info.heap_size)));
                stat(&mut stats, "Память устройств (DMA)", format!("{} из {}", size_text(m.info.dma_used), size_text(m.info.dma_total)));
                stat(&mut stats, "Тома в памяти", size_text(m.mem.ram_volumes));
                stat(&mut stats, "Пакеты Live в памяти", size_text(m.mem.live_packages));
                let mut top: Vec<&Process> = m.processes.iter().filter(|p| p.mem_bytes > 0).collect();
                top.sort_by(|a, b| b.mem_bytes.cmp(&a.mem_bytes));
                for p in top.iter().take(5) {
                    stat(&mut stats, &format!("  {}", p.label()), size_text(p.mem_bytes));
                }
            }
            2 => {
                vm.meter_title = String::from("Диск");
                vm.meter_model = String::from("все носители");
                vm.meter_axis = format!("Чтение и запись программ, шкала до {}", rate_text(max_disk as u64));
                stat(&mut stats, "Сейчас", rate_text(m.disk_rate));
                let mut top: Vec<&Process> = m.processes.iter().filter(|p| p.disk_rate > 0).collect();
                top.sort_by(|a, b| b.disk_rate.cmp(&a.disk_rate));
                for p in top.iter().take(5) {
                    stat(&mut stats, &format!("  {}", p.label()), rate_text(p.disk_rate));
                }
                volumes = model::volumes()
                    .into_iter()
                    .map(|v| {
                        let name = if v.label.is_empty() { v.point.clone() } else { format!("{} ({})", v.label, v.point) };
                        match (v.total, v.free) {
                            (Some(total), Some(free)) if total > 0 => VolumeRow {
                                name,
                                detail: format!("{} · свободно {} из {}", v.fs, size_text(free), size_text(total)),
                                used: (total - free.min(total)) as f64 * 100.0 / total as f64,
                            },
                            _ => VolumeRow { name, detail: format!("{} · размер не сообщается", v.fs), used: 0.0 },
                        }
                    })
                    .collect();
            }
            _ => {
                vm.meter_title = String::from("Сеть");
                vm.meter_model = String::from("TCP и UDP программ");
                vm.meter_axis = format!("Отправлено и получено, шкала до {}", rate_text(max_net as u64));
                stat(&mut stats, "Сейчас", rate_text(m.net_rate));
                if let Some(net) = &self.net {
                    let ip = |v: u32| if v == 0 { String::from("—") } else { std::net::Ipv4Addr::from(v).to_string() };
                    let mac = net.mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
                    stat(&mut stats, "Адрес", if net.address == 0 { String::from("не получен") } else { ip(net.address) });
                    stat(&mut stats, "Маска", ip(net.netmask));
                    stat(&mut stats, "Шлюз", ip(net.gateway));
                    stat(&mut stats, "DNS", ip(net.dns));
                    stat(&mut stats, "Физический адрес", mac);
                } else {
                    stat(&mut stats, "Сетевая карта", String::from("не найдена"));
                }
                let mut top: Vec<&Process> = m.processes.iter().filter(|p| p.net_rate > 0).collect();
                top.sort_by(|a, b| b.net_rate.cmp(&a.net_rate));
                for p in top.iter().take(5) {
                    stat(&mut stats, &format!("  {}", p.label()), rate_text(p.net_rate));
                }
            }
        }
        vm.meter_values = series(&self.graphs[meter], POINTS);
        vm.meter_count = count;
        vm.meter_top = tops[meter];
        vm.meter_color = String::from(COLORS[meter]);
        vm.meter_fill = faint(COLORS[meter], 0x4D);
        if !self.gpus.is_empty() && meter == 0 {
            stat(&mut stats, "Видеокарты", self.gpus.join("; "));
        }
        vm.volumes_shown = !volumes.is_empty();
        if vm.stats != stats {
            vm.stats = stats;
        }
        if vm.volumes != volumes {
            vm.volumes = volumes;
        }
        if self.ticks % 10 == 1 {
            let loads: Vec<String> = self.mon.per_cpu.iter().map(|l| format!("{l:.0}")).collect();
            println(&format!("taskmgr: cpu {} core(s), total {:.1}%, per core [{}]", self.mon.cpus, self.mon.cpu_total, loads.join(" ")));
            if meter == 0 {
                let keys: Vec<&str> = self.sensors.iter().map(|(k, _)| k.as_str()).collect();
                println(&format!("taskmgr: sensors [{}]", keys.join(" ")));
            }
        }
    }

    /// Краткая сводка процессора для списка слева: текущая частота, если есть.
    fn cpu_now_text(&self) -> String {
        match self.sensors.iter().find(|(k, _)| k == "freq_mhz").and_then(|(_, v)| v.parse::<f64>().ok()) {
            Some(mhz) => ghz_text(mhz),
            None => format!("ядер {}", self.mon.cpus),
        }
    }

    fn project_history(&mut self) {
        let now = sys::time_now();
        let minutes = self.history.since(now, self.hours);
        let cpu: Vec<f64> = minutes.iter().map(|m| m.cpu).collect();
        let total = self.mon.info.frames_total.max(1) as f64;
        let mem: Vec<f64> = minutes.iter().map(|m| m.mem as f64 * 100.0 / total).collect();
        let points = (self.hours * 60) as usize;
        let leaders: Vec<LeaderRow> = history::leaders(&minutes)
            .into_iter()
            .take(50)
            .map(|(name, cpu, mem, k)| LeaderRow {
                name,
                cpu: pct(cpu),
                cpu_v: cpu,
                mem: size_text(mem),
                mem_v: mem as f64,
                minutes: k.to_string(),
                minutes_v: k as f64,
            })
            .collect();
        let rows: Vec<MinuteRow> = minutes
            .iter()
            .rev()
            .take(24 * 60)
            .map(|m| MinuteRow {
                time: minute_text(m.at),
                cpu: pct(m.cpu),
                cpu_v: m.cpu,
                mem: size_text(m.mem),
                mem_v: m.mem as f64,
                top_cpu: m.top_cpu.iter().map(|(n, v)| format!("{n} {v:.1}%")).collect::<Vec<_>>().join(", "),
                top_mem: m.top_mem.iter().map(|(n, v)| format!("{n} {}", size_text(*v))).collect::<Vec<_>>().join(", "),
            })
            .collect();
        let path = self.history.path().unwrap_or("/var/lib/taskmgr/history.log").to_string();
        let vm = &mut self.vm;
        let mark = |on: bool, text: &str| if on { format!("● {text}") } else { text.to_string() };
        vm.hours1 = mark(self.hours == 1, "1 час");
        vm.hours6 = mark(self.hours == 6, "6 часов");
        vm.hours24 = mark(self.hours == 24, "24 часа");
        vm.summary = format!("Записано минут: {} за {} ч · файл {path}", minutes.len(), self.hours);
        vm.history_info = String::from(
            "История пишется, только пока Диспетчер открыт (ноль в простое): закрытое окно — пропуск в графике.",
        );
        vm.history_cpu_title = format!("ЦП по минутам — {} ч", self.hours);
        vm.history_mem_title = format!("Память по минутам — {} ч", self.hours);
        vm.history_cpu = area(&cpu, 100.0, points);
        vm.history_mem = area(&mem, 100.0, points);
        if vm.leaders != leaders {
            vm.leaders = leaders;
        }
        if vm.minute_rows != rows {
            vm.minute_rows = rows;
        }
    }

    fn project_startup(&mut self) {
        let root = sys::uid() == 0;
        let rows: Vec<StartRow> = self
            .entries
            .iter()
            .map(|e| {
                let running = if e.service {
                    self.mon
                        .processes
                        .iter()
                        .find(|p| p.path == e.command)
                        .map_or_else(|| String::from("не запущена"), |p| format!("работает, PID {}", p.pid))
                } else {
                    String::new()
                };
                StartRow {
                    state: String::from(if e.on { "Включено" } else { "Выключено" }),
                    kind: String::from(if e.service { "Служба (init)" } else { "Программа при входе" }),
                    name: e.name.clone(),
                    command: e.command.clone(),
                    user: if e.service {
                        match e.uid.as_str() {
                            "" => String::from("—"),
                            "0" => String::from("root"),
                            uid => self.user_name(uid.parse().ok()),
                        }
                    } else {
                        String::from("вошедший")
                    },
                    running,
                }
            })
            .collect();
        let selected = self.startup.selected_index().and_then(|i| self.entries.as_slice().get(i));
        let vm = &mut self.vm;
        vm.summary = format!(
            "Программ при входе: {} · служб: {}",
            self.entries.iter().filter(|e| !e.service).count(),
            self.entries.iter().filter(|e| e.service).count()
        );
        vm.startup_hint = format!(
            "Программы при входе — {} (их открывает служба autorun), службы — {} (их поднимает /bin/init). Изменения действуют со следующей загрузки. {}",
            startup::AUTOSTART,
            startup::SERVICES,
            if root { "" } else { "Менять может администратор — Диспетчер спросит подтверждение (UAC)." }
        );
        vm.toggle_text = String::from(match selected {
            Some(e) if e.on => "Выключить",
            Some(_) => "Включить",
            None => "Включить / выключить",
        });
        if vm.start_rows != rows {
            vm.start_rows = rows;
        }
    }

    fn project_ports(&mut self) {
        let rows: Vec<PortRow> = self
            .sockets
            .iter()
            .map(|s| {
                let pid = self.mon.owner.get(&s.owner).copied();
                let process = pid.and_then(|pid| self.mon.process(pid)).map(|p| p.label());
                PortRow {
                    proto: String::from(if s.tcp { "TCP" } else { "UDP" }),
                    port: s.port.to_string(),
                    port_v: f64::from(s.port),
                    remote: if s.remote_port == 0 { String::from("—") } else { format!("{}:{}", s.remote, s.remote_port) },
                    state: match s.state.as_str() {
                        "listen" | "LISTEN" | "Listen" => String::from("Слушает"),
                        "established" | "ESTABLISHED" | "Established" => String::from("Установлено"),
                        other => other.to_string(),
                    },
                    process: process.unwrap_or_else(|| if s.owner == 0 { String::from("(чужой — только администратору)") } else { format!("задача #{}", s.owner) }),
                    pid: pid.map_or_else(|| String::from("—"), |p| p.to_string()),
                    queue: format!("{} / {}", s.send, s.recv),
                }
            })
            .collect();
        let listening = self.sockets.iter().filter(|s| s.tcp && s.state.eq_ignore_ascii_case("listen")).count();
        let text = format!(
            "taskmgr: ports: {} socket(s), {listening} listening: {}",
            self.sockets.len(),
            self.sockets
                .iter()
                .filter(|s| s.state.eq_ignore_ascii_case("listen"))
                .map(|s| format!("{}:{}", s.port, self.mon.owner.get(&s.owner).and_then(|pid| self.mon.process(*pid)).map_or_else(|| String::from("?"), |p| p.label())))
                .collect::<Vec<_>>()
                .join(", ")
        );
        if text != self.last_ports {
            println(&text);
            self.last_ports = text;
        }
        let vm = &mut self.vm;
        vm.summary = format!("Сокетов: {} · TCP слушают: {listening}", self.sockets.len());
        if vm.port_rows != rows {
            vm.port_rows = rows;
        }
    }

    fn project_files(&mut self) {
        let rows: Vec<HolderRow> = self
            .holders
            .iter()
            .map(|(pid, _, fd, path)| HolderRow {
                process: self.mon.process(*pid).map_or_else(|| String::from("?"), |p| p.label()),
                pid: pid.to_string(),
                fd: fd.to_string(),
                path: path.clone(),
            })
            .collect();
        let vm = &mut self.vm;
        vm.files_hint = String::from(
            "Какой процесс держит файл открытым (файл не удаляется, флешка не извлекается). Введите часть пути и нажмите Enter. Чужие процессы видны только администратору.",
        );
        vm.summary = if vm.query.trim().is_empty() {
            String::from("Введите часть пути")
        } else {
            format!("Найдено: {} по «{}»", rows.len(), vm.query.trim())
        };
        if vm.holder_rows != rows {
            vm.holder_rows = rows;
        }
    }

    fn project_dialog(&mut self) {
        let vm = &mut self.vm;
        vm.dialog_shown = true;
        vm.run_shown = matches!(self.ask, Ask::Run);
        match &self.ask {
            Ask::Run => {
                vm.dialog_title = String::from("Запустить новую задачу");
                vm.dialog_text = String::from("Имя программы из /bin или полный путь, с аргументами.");
                vm.primary_text = String::from("Запустить");
            }
            Ask::End(pids, what) => {
                vm.dialog_title = format!("Завершить {what}?");
                vm.dialog_text = format!(
                    "Будут сняты процессы: {}. Несохранённые данные этих программ пропадут.",
                    pids.iter().map(|p| format!("#{p}")).collect::<Vec<_>>().join(", ")
                );
                vm.primary_text = String::from("Завершить");
            }
            Ask::Elevate(_, text) => {
                vm.dialog_title = String::from("Нужны права администратора");
                vm.dialog_text = text.clone();
                vm.primary_text = String::from("Продолжить");
            }
            Ask::None => {}
        }
    }

    // ------------------------------------------------------------------
    // Действия
    // ------------------------------------------------------------------

    /// Выбранные строки таблицы процессов (номера в модели); таблица
    /// потеряла выбор на смене строк — тот, что помнится по PID.
    fn chosen_rows(&mut self) -> Vec<usize> {
        self.sync_selection();
        self.pids.iter().enumerate().filter(|(_, pid)| self.wanted.contains(pid)).map(|(i, _)| i).collect()
    }

    /// Выбор человека из таблицы в `wanted`: строка модели сменилась не нами.
    fn sync_selection(&mut self) {
        let user = self.vm.proc_selected;
        let many = self.procs.selected_indices();
        if (user >= 0 && user != self.shown_index) || many.len() > 1 {
            self.wanted = if many.len() > 1 {
                many.iter().filter_map(|i| self.pids.as_slice().get(*i).copied()).collect()
            } else {
                self.pids.as_slice().get(user as usize).copied().into_iter().collect()
            };
            self.shown_index = user;
        }
    }

    fn select_by_name(&mut self, name: &str) {
        let lower = name.to_lowercase();
        let found = self.mon.processes.iter().find(|p| p.label().to_lowercase() == lower || p.path.to_lowercase().ends_with(&lower)).map(|p| p.pid);
        if let Some(pid) = found {
            self.wanted = vec![pid];
            self.project_processes();
            if let Some(index) = self.pids.iter().position(|p| *p == pid) {
                self.window.after(Duration::from_millis(0), move |me: &mut TaskmgrWindow| me.procs.scroll_into_view(index));
            }
        } else {
            println(&format!("taskmgr: no process '{name}' to select"));
        }
    }

    /// Снять процессы; чужие — через администратора.
    fn end_pids(&mut self, pids: &[u32], what: &str) {
        let mut denied = Vec::new();
        let mut done = Vec::new();
        for &pid in pids {
            let Some(p) = self.mon.process(pid).cloned() else { continue };
            if p.flavor == Flavor::Kernel {
                println(&format!("taskmgr: #{pid} is a kernel task, not stopping it"));
                continue;
            }
            // Снимается процесс целиком: просьба — главной задаче, ядро снимает потоки.
            let code = sys::kill(p.threads.first().copied().unwrap_or(pid));
            if code == user_abi::ERR_PERMISSION {
                denied.push(pid);
            } else if code < 0 {
                println(&format!("taskmgr: cannot stop #{pid}: {code}"));
            } else {
                println(&format!("taskmgr: asked #{pid} '{}' to stop", p.label()));
                done.push(p.label());
            }
        }
        if pids.len() > 1 {
            println(&format!("taskmgr: {what}: {} process(es) asked to stop", done.len()));
        }
        self.vm.status = if done.is_empty() {
            String::from("Ничего не снято")
        } else {
            format!("Попросили остановиться: {}", done.join(", "))
        };
        if !denied.is_empty() {
            let list: Vec<String> = denied.iter().map(u32::to_string).collect();
            self.ask = Ask::Elevate(
                format!("/bin/taskmgr --system kill {}", list.join(" ")),
                format!("Процессы {} принадлежат другому пользователю или системе. Снять их от имени администратора?", list.join(", ")),
            );
        }
        self.detail_pid = self.detail_pid.filter(|pid| !pids.contains(pid));
        self.vm.detail_shown = self.detail_pid.is_some();
        std::thread::sleep(Duration::from_millis(100));
        self.tick();
    }

    fn set_prio(&mut self, class: PrioClass) {
        let rows = self.chosen_rows();
        let mut denied = Vec::new();
        for index in rows {
            let Some(&pid) = self.pids.as_slice().get(index) else { continue };
            let Some(p) = self.mon.process(pid).cloned() else { continue };
            if p.flavor == Flavor::Kernel {
                continue;
            }
            let code = sys::set_priority(p.threads.first().copied().unwrap_or(pid), class.nice());
            if code == user_abi::ERR_PERMISSION {
                denied.push(pid.to_string());
            } else if code >= 0 {
                println(&format!("taskmgr: priority of #{pid} '{}' set to {:?} (nice {})", p.label(), class, class.nice()));
                self.vm.status = format!("«{}»: приоритет «{}»", p.label(), class.title());
            }
        }
        if !denied.is_empty() {
            self.ask = Ask::Elevate(
                format!("/bin/taskmgr --system prio {} {}", class.nice(), denied.join(" ")),
                format!("Повысить приоритет (или изменить чужой процесс {}) может только администратор. Продолжить?", denied.join(", ")),
            );
        }
        self.tick();
    }

    /// Просьба к ядру запустить помощника от root (окно UAC); пока человек
    /// не ответил — спрашивать снова на каждом обновлении.
    fn drive_elevation(&mut self) {
        let Some(line) = self.elevating.clone() else { return };
        if sys::uid() == 0 {
            let id = sys::spawn(&line);
            println(&format!("taskmgr: helper '{line}' started as #{id}"));
            self.elevating = None;
            return;
        }
        match sys::kernel_command(&format!("elevate {line}")) {
            Err(user_abi::ERR_AGAIN) => {}
            Err(code) => {
                self.elevating = None;
                println(&format!("taskmgr: elevation refused: {code}"));
                self.vm.status = String::from("Отменено: нужны права администратора");
            }
            Ok(text) => {
                self.elevating = None;
                println(&format!("taskmgr: helper '{line}' elevated: {}", text.trim()));
                self.vm.status = String::from("Сделано от имени администратора");
                if line.contains(" toggle ") {
                    std::thread::sleep(Duration::from_millis(300));
                    self.entries = startup::read();
                }
            }
        }
    }

    fn open_details(&mut self) {
        // Строка-заголовок группы: Enter и двойной щелчок сворачивают и разворачивают.
        self.sync_selection();
        let at = self.vm.proc_selected;
        if at >= 0
            && let Some(Some(group)) = self.headers.as_slice().get(at as usize).copied()
        {
            match self.collapsed.iter().position(|g| *g == group) {
                Some(i) => {
                    self.collapsed.remove(i);
                }
                None => self.collapsed.push(group),
            }
            self.project();
            return;
        }
        let rows = self.chosen_rows();
        let Some(&pid) = rows.first().and_then(|i| self.pids.as_slice().get(*i)) else { return };
        self.detail_pid = Some(pid);
        self.vm.detail_shown = true;
        self.fill_details(pid);
        println(&format!("taskmgr: details of #{pid}: {} file(s)", self.vm.detail_files.len()));
    }

    fn find_holders(&mut self) {
        let q = self.vm.query.trim().to_string();
        self.holders = if q.is_empty() { Vec::new() } else { model::open_files().into_iter().filter(|(_, _, _, path)| path.contains(&q)).collect() };
        let names: Vec<String> = self
            .holders
            .iter()
            .map(|(pid, _, fd, _)| format!("#{pid} {} fd {fd}", self.mon.process(*pid).map_or_else(|| String::from("?"), |p| p.label())))
            .collect();
        println(&format!("taskmgr: holders of '{q}': {} [{}]", self.holders.len(), names.join(", ")));
        self.project();
    }

    fn go_to_process(&mut self, pid: u32) {
        self.wanted = vec![pid];
        self.vm.page = 0;
        self.vm.query.clear();
        self.view = View::List;
        self.select_name = None;
        self.project();
        if let Some(index) = self.pids.iter().position(|p| *p == pid) {
            self.window.after(Duration::from_millis(0), move |me: &mut TaskmgrWindow| me.procs.scroll_into_view(index));
        }
    }

    fn set_view(&mut self, view: View) {
        self.view = view;
        if view == View::Tree {
            self.procs.clear_sort();
        }
        println(&format!("taskmgr: view {}", view.name()));
        self.project();
    }

    // ------------------------------------------------------------------
    // События разметки
    // ------------------------------------------------------------------

    fn loaded(&mut self, _: &RoutedArgs) {
        self.tick();
        // Клавиатура сразу ходит по процессам (стрелки, Delete), как в Windows.
        if self.page_name() == "processes" {
            self.procs.focus();
        }
        self.timer = Some(self.window.every(Duration::from_millis(1000), |me: &mut TaskmgrWindow| me.tick_timer()));
    }

    fn nav_changed(&mut self, _: &RoutedArgs) {
        self.project();
    }

    fn meter_changed(&mut self, _: &RoutedArgs) {
        self.project();
    }

    fn search_changed(&mut self, _: &RoutedArgs) {
        let text = self.search.text();
        if text != self.vm.query {
            self.vm.query = text;
            if self.page_name() == "processes" {
                self.project();
            }
        }
    }

    fn view_apps(&mut self, _: &RoutedArgs) {
        self.set_view(View::Apps);
    }

    fn view_tree(&mut self, _: &RoutedArgs) {
        self.set_view(View::Tree);
    }

    fn view_list(&mut self, _: &RoutedArgs) {
        self.set_view(View::List);
    }

    fn end_task(&mut self, _: &RoutedArgs) {
        self.end_chosen();
    }

    fn end_chosen(&mut self) {
        let rows = self.chosen_rows();
        if rows.is_empty() {
            println("taskmgr: end task: nothing selected");
        }
        let mut pids: Vec<u32> = rows.iter().filter_map(|i| self.groups.as_slice().get(*i)).flatten().copied().collect();
        pids.dedup();
        if rows.len() > 1 {
            self.ask = Ask::End(pids, format!("{} выбранных", rows.len()));
            self.project();
        } else if !pids.is_empty() {
            self.end_pids(&pids, "end task");
        }
    }

    fn end_tree(&mut self, _: &RoutedArgs) {
        self.end_chosen_tree();
    }

    fn end_chosen_tree(&mut self) {
        let rows = self.chosen_rows();
        let mut pids: Vec<u32> = Vec::new();
        for index in rows {
            if let Some(&pid) = self.pids.as_slice().get(index) {
                for member in self.mon.tree_of(pid) {
                    if !pids.contains(&member) {
                        pids.push(member);
                    }
                }
            }
        }
        if pids.is_empty() {
            return;
        }
        let what = self.mon.process(pids[pids.len() - 1]).map_or_else(|| String::from("дерево"), |p| format!("дерево «{}»", p.label()));
        println(&format!("taskmgr: tree asked: {} process(es)", pids.len()));
        self.ask = Ask::End(pids, what);
        self.project();
    }

    fn prio_high(&mut self, _: &RoutedArgs) {
        self.set_prio(PrioClass::High);
    }

    fn prio_above(&mut self, _: &RoutedArgs) {
        self.set_prio(PrioClass::AboveNormal);
    }

    fn prio_normal(&mut self, _: &RoutedArgs) {
        self.set_prio(PrioClass::Normal);
    }

    fn prio_below(&mut self, _: &RoutedArgs) {
        self.set_prio(PrioClass::BelowNormal);
    }

    fn prio_low(&mut self, _: &RoutedArgs) {
        self.set_prio(PrioClass::Low);
    }

    fn show_details(&mut self, _: &RoutedArgs) {
        self.open_details();
    }

    fn toggle_details(&mut self, _: &RoutedArgs) {
        if self.detail_pid.is_some() {
            self.detail_pid = None;
            self.vm.detail_shown = false;
        } else {
            self.open_details();
        }
    }

    fn row_double(&mut self, _: &RoutedArgs) {
        self.open_details();
    }

    fn open_location(&mut self, _: &RoutedArgs) {
        let rows = self.chosen_rows();
        let Some(p) = rows.first().and_then(|i| self.pids.as_slice().get(*i)).and_then(|pid| self.mon.process(*pid)).cloned() else { return };
        if p.path.is_empty() {
            self.vm.status = String::from("У задачи ядра нет файла на диске");
            return;
        }
        let dir = p.path.rsplit_once('/').map_or("/", |(d, _)| if d.is_empty() { "/" } else { d }).to_string();
        let code = sys::spawn(&format!("/bin/files {dir}"));
        println(&format!("taskmgr: opened location {dir} for #{} as #{code}", p.pid));
        self.vm.status = format!("Открыто «{dir}» в «Файлах»");
    }

    fn refresh_now(&mut self, _: &RoutedArgs) {
        if self.page_name() == "startup" {
            self.entries = startup::read();
        }
        self.sockets = model::sockets();
        self.tick();
    }

    fn run_new(&mut self, _: &RoutedArgs) {
        self.ask = Ask::Run;
        self.vm.run_text.clear();
        self.project();
        self.run_line.focus();
    }

    fn dialog_primary(&mut self, _: &RoutedArgs) {
        self.confirm();
    }

    fn dialog_cancel(&mut self, _: &RoutedArgs) {
        self.ask = Ask::None;
        self.project();
    }

    fn confirm(&mut self) {
        match std::mem::replace(&mut self.ask, Ask::None) {
            Ask::Run => {
                let raw = self.run_line.text().trim().to_string();
                if raw.is_empty() {
                    self.ask = Ask::Run;
                    return;
                }
                let line = if raw.starts_with('/') { raw } else { format!("/bin/{raw}") };
                let code = sys::spawn(&line);
                println(&format!("taskmgr: started '{line}' as #{code}"));
                self.vm.status = if code < 0 { format!("Не удаётся запустить «{line}» (код {code})") } else { format!("«{line}» запущена как #{code}") };
            }
            Ask::End(pids, what) => self.end_pids(&pids, &what),
            Ask::Elevate(line, _) => {
                println(&format!("taskmgr: asking for elevation: {line}"));
                self.elevating = Some(line);
                self.drive_elevation();
            }
            Ask::None => {}
        }
        self.project();
    }

    fn meter_pick(&mut self, index: i32) {
        self.vm.meter = index;
        self.project();
    }

    fn hours_1(&mut self, _: &RoutedArgs) {
        self.hours = 1;
        self.project();
    }

    fn hours_6(&mut self, _: &RoutedArgs) {
        self.hours = 6;
        self.project();
    }

    fn hours_24(&mut self, _: &RoutedArgs) {
        self.hours = 24;
        self.project();
    }

    fn startup_toggle(&mut self, _: &RoutedArgs) {
        let Some(entry) = self.startup.selected_index().and_then(|i| self.entries.as_slice().get(i)).cloned() else {
            self.vm.status = String::from("Выберите строку");
            return;
        };
        if let Some(why) = startup::locked(&entry) {
            self.vm.status = why.to_string();
            return;
        }
        let on = !entry.on;
        if sys::uid() == 0 {
            match startup::set(entry.service, entry.line, on) {
                Ok(()) => {
                    println(&format!("taskmgr: startup '{}' {}", entry.name, if on { "on" } else { "off" }));
                    self.vm.status = format!("«{}» {} со следующей загрузки", entry.name, if on { "включено" } else { "выключено" });
                }
                Err(e) => self.vm.status = e,
            }
            self.entries = startup::read();
        } else {
            self.ask = Ask::Elevate(
                format!("/bin/taskmgr --system toggle {} {} {}", u8::from(entry.service), entry.line, u8::from(on)),
                format!("Чтобы {} «{}», нужны права администратора.", if on { "включить" } else { "выключить" }, entry.name),
            );
        }
        self.project();
    }

    fn open_startup(&mut self, _: &RoutedArgs) {
        let code = sys::spawn("/bin/startup");
        println(&format!("taskmgr: opened /bin/startup as #{code}"));
    }

    fn close_connection(&mut self, _: &RoutedArgs) {
        let Some(s) = self.ports.selected_index().and_then(|i| self.sockets.as_slice().get(i)).cloned() else {
            self.vm.status = String::from("Выберите соединение");
            return;
        };
        if !s.tcp {
            self.vm.status = String::from("У UDP нет соединения, которое можно разорвать: снимите процесс");
            return;
        }
        let code = sys::close_connection(s.index);
        if code == user_abi::ERR_PERMISSION {
            self.ask = Ask::Elevate(
                format!("/bin/taskmgr --system close {}", s.index),
                format!("Соединение порта {} принадлежит другому пользователю. Разорвать от имени администратора?", s.port),
            );
        } else if code < 0 {
            self.vm.status = format!("Не удалось разорвать (код {code})");
        } else {
            println(&format!("taskmgr: connection {} (port {} -> {}:{}) reset", s.index, s.port, s.remote, s.remote_port));
            self.vm.status = format!("Соединение порта {} разорвано", s.port);
        }
        self.sockets = model::sockets();
        self.project();
    }

    fn port_process(&mut self, _: &RoutedArgs) {
        let pid = self.ports.selected_index().and_then(|i| self.sockets.as_slice().get(i)).and_then(|s| self.mon.owner.get(&s.owner)).copied();
        if let Some(pid) = pid {
            self.go_to_process(pid);
        }
    }

    fn end_holder(&mut self, _: &RoutedArgs) {
        let pid = self.holders.as_slice().get(self.holders_grid_index()).map(|h| h.0);
        if let Some(pid) = pid {
            self.end_pids(&[pid], "holder");
            self.find_holders();
        }
    }

    fn holder_process(&mut self, _: &RoutedArgs) {
        if let Some(pid) = self.holders.as_slice().get(self.holders_grid_index()).map(|h| h.0) {
            self.go_to_process(pid);
        }
    }

    fn holders_grid_index(&self) -> usize {
        self.holder_grid.selected_index().unwrap_or(0)
    }

    /// Клавиши окна — раньше полей.
    fn key(&mut self, e: &RoutedArgs) {
        let key = e.key();
        let name = e.key_name().to_owned();
        let ctrl = e.modifiers().command;
        if !matches!(self.ask, Ask::None) {
            match key {
                Some(Key::Enter) => self.confirm(),
                Some(Key::Escape) => {
                    self.ask = Ask::None;
                    self.project();
                }
                _ => return,
            }
            e.set_handled();
            return;
        }
        if ctrl && let Some(page) = name.parse::<usize>().ok().filter(|n| (1..=PAGES.len()).contains(n)) {
            self.vm.page = page as i32 - 1;
            self.project();
            e.set_handled();
            return;
        }
        let page = self.page_name();
        // В поле поиска Delete и Enter — его клавиши (кроме Enter «Кто держит файл»).
        if self.search.is_focused() && matches!(key, Some(Key::Delete)) {
            return;
        }
        let page = if self.search.is_focused() && page == "processes" { "search" } else { page };
        let handled = match (key, name.as_str()) {
            (_, "F5") => {
                self.tick();
                true
            }
            (Some(Key::Delete), _) if page == "processes" && ctrl => {
                self.end_chosen_tree();
                true
            }
            (Some(Key::Delete), _) if page == "processes" => {
                self.end_chosen();
                true
            }
            (Some(Key::Enter), _) if page == "processes" => {
                self.open_details();
                true
            }
            (Some(Key::Enter), _) if page == "files" => {
                self.find_holders();
                true
            }
            (_, "F2") if page == "processes" => {
                let next = match self.view {
                    View::Apps => View::Tree,
                    View::Tree => View::List,
                    View::List => View::Apps,
                };
                self.set_view(next);
                true
            }
            // Ctrl+↑ / Ctrl+↓ — приоритет на ступень выше или ниже.
            (Some(Key::Up | Key::Down), _) if page == "processes" && ctrl => {
                let up = key == Some(Key::Up);
                let pid = self.chosen_rows().first().and_then(|i| self.pids.as_slice().get(*i)).copied();
                if let Some(p) = pid.and_then(|pid| self.mon.process(pid)) {
                    let now = PrioClass::of(p.nice, p.policy);
                    let order = [PrioClass::High, PrioClass::AboveNormal, PrioClass::Normal, PrioClass::BelowNormal, PrioClass::Low];
                    let at = order.iter().position(|c| *c == now).unwrap_or(2);
                    let next = if up { at.saturating_sub(1) } else { (at + 1).min(order.len() - 1) };
                    self.set_prio(order[next]);
                }
                true
            }
            (Some(Key::Escape), _) if self.detail_pid.is_some() => {
                self.detail_pid = None;
                self.vm.detail_shown = false;
                true
            }
            (Some(Key::Up | Key::Down), _) if page == "performance" && !ctrl => {
                let by = if key == Some(Key::Up) { -1 } else { 1 };
                self.meter_pick((self.vm.meter + by).clamp(0, 3));
                true
            }
            _ => false,
        };
        if handled {
            e.set_handled();
        }
    }
}

fn ghz_text(mhz: f64) -> String {
    format!("{:.2} ГГц", mhz / 1000.0).replace('.', ",")
}

fn celsius_text(c: f64) -> String {
    format!("{c:.1} °C").replace('.', ",")
}

fn uptime_text(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}:{:02}:{:02}", s / 86_400, (s % 86_400) / 3600, (s % 3600) / 60, s % 60)
}

/// `taskmgr --system <что> …` — помощник от root (после окна UAC).
fn run_system(args: &[String]) -> i32 {
    if sys::uid() != 0 {
        println("taskmgr: --system wants root");
        return 2;
    }
    let numbers = |from: usize| -> Vec<u32> { args.iter().skip(from).filter_map(|a| a.parse().ok()).collect() };
    match args.first().map(String::as_str) {
        Some("kill") => {
            for pid in numbers(1) {
                println(&format!("taskmgr: system kill #{pid}: {}", sys::kill(pid)));
            }
            0
        }
        Some("prio") => {
            let Some(nice) = args.get(1).and_then(|a| a.parse::<i32>().ok()) else { return 2 };
            for pid in numbers(2) {
                println(&format!("taskmgr: system priority #{pid} nice {nice}: {}", sys::set_priority(pid, nice)));
            }
            0
        }
        Some("close") => {
            let Some(index) = args.get(1).and_then(|a| a.parse::<usize>().ok()) else { return 2 };
            println(&format!("taskmgr: system reset connection {index}: {}", sys::close_connection(index)));
            0
        }
        Some("toggle") => {
            let n = numbers(1);
            if n.len() != 3 {
                return 2;
            }
            match startup::set(n[0] == 1, n[1] as usize, n[2] == 1) {
                Ok(()) => {
                    println(&format!("taskmgr: system startup line {} {}", n[1], if n[2] == 1 { "on" } else { "off" }));
                    0
                }
                Err(e) => {
                    println(&format!("taskmgr: system startup FAILED {e}"));
                    1
                }
            }
        }
        _ => 2,
    }
}

/// Программа целиком: `args` - аргументы после имени (`/bin/rxapps` выбрал
/// её по заглушке `/bin/taskmgr`).
pub fn main(args: Vec<String>) {
    if args.first().map(String::as_str) == Some("--system") {
        std::process::exit(run_system(&args[1..]));
    }
    let value = |key: &str| args.iter().position(|a| a == key).and_then(|i| args.as_slice().get(i + 1)).cloned();
    let mut window = TaskmgrWindow::load();
    window.window.set_title(TITLE);
    window.mon = Monitor::new();
    window.history = History::open();
    if let Some(seconds) = value("--minute").and_then(|s| s.parse().ok()) {
        window.history.period = seconds;
    }
    window.view = match value("--view").as_deref() {
        Some("tree") => View::Tree,
        Some("list") => View::List,
        _ => View::Apps,
    };
    window.hours = 1;
    window.shown_page = -1;
    window.ask = Ask::None;
    window.accounts = model::accounts();
    window.cpu_model = sys::cpu_model();
    window.gpus = model::gpus();
    window.select_name = value("--select");
    window.vm.nav_rows = PAGES.iter().map(|(_, g, t)| NavRow { icon: (*g).to_string(), title: (*t).to_string() }).collect();
    window.vm.page = value("--page").and_then(|p| PAGES.iter().position(|(n, _, _)| *n == p)).unwrap_or(0) as i32;
    if let Some(find) = value("--find") {
        window.vm.query = find;
    }
    if window.vm.page == 5 && !window.vm.query.is_empty() {
        window.mon.refresh();
        window.find_holders();
    }
    window.project();
    println(&format!(
        "taskmgr: window '{}' opened (RustXaml), cpu '{}' {} MHz, history {} minute(s)",
        TITLE.split('\x1f').next().unwrap_or(TITLE),
        window.cpu_model.0,
        window.cpu_model.1,
        window.history.minutes.len()
    ));
    if let Err(error) = App::new().run(window) {
        println(&format!("taskmgr: FAILED {error}"));
        std::process::exit(1);
    }
    println("taskmgr: closing on request");
}
