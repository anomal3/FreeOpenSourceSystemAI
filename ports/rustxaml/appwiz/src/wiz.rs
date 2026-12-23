// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Состояние «Программ и компонентов» без рисования: список, удаление, окно
//! следов, работа помощника от root. Перенесено из программы на `mini_ui`
//! (21.12) — те же шаги и те же строки журнала (по ним идёт сценарий
//! `appwiz-traces`); рисует теперь RustXaml (`main.rs`, `appwiz.xaml`).

use sysconf::uninstall::size_text;
use user_progs::println;

use crate::act::{self, Outcome};
use crate::fsops;
use crate::inv::{self, Kind, Program};
use crate::scan::{self, Places, Trace, What};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    Size,
    Date,
}

/// Окно следов.
pub struct TraceView {
    pub owner: String,
    pub traces: Vec<Trace>,
    pub leftovers: bool,
    /// Что уже сделано до следов («Пакет удалён»).
    pub intro: String,
}

impl TraceView {
    pub fn checked(&self) -> (usize, u64) {
        let on: Vec<&Trace> = self.traces.iter().filter(|t| t.checked).collect();
        (on.len(), on.iter().map(|t| t.bytes).sum())
    }
}

#[derive(Default)]
pub enum Mode {
    #[default]
    List,
    Confirm(Program),
    Busy { title: String, lines: Vec<String> },
    Traces(TraceView),
    Done { title: String, lines: Vec<String> },
}

/// Что сделать, когда помощник или деинсталлятор закончит.
enum Next {
    AfterRemove(Program),
    AfterApply(Apply),
}

struct Apply {
    view: TraceView,
    results: Vec<Option<Outcome>>,
    backup: Option<String>,
}

#[derive(Default)]
enum Work {
    #[default]
    Idle,
    Elevate { job: String, next: Next, last: u64 },
    WaitJob { job: String, next: Next, since: u64, last: u64 },
    WaitTask { task: i64, next: Next },
}

#[derive(Default)]
pub struct Wiz {
    pub home: String,
    trash: String,
    pub programs: Vec<Program>,
    /// Номера `programs` в показанном порядке.
    pub view: Vec<usize>,
    pub query: String,
    pub sort: Sort,
    pub descending: bool,
    pub selected: usize,
    pub mode: Mode,
    work: Work,
    pub status: String,
}

pub fn lower(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(|ch| if ch == 'ё' { 'е' } else { ch }).collect()
}

pub fn date_text(program: &Program) -> String {
    if program.date > 0 {
        let t = calendar::DateTime::from_unix(program.date + i64::from(user_progs::tz_offset_minutes()) * 60);
        return format!("{:02}.{:02}.{}", t.day, t.month, t.year);
    }
    program.date_text.clone()
}

impl Wiz {
    pub fn new() -> Self {
        let home = user_progs::filedlg::home_dir();
        let trash = act::trash_dir(&home);
        let mut wiz = Self { home, trash, ..Self::default() };
        wiz.reload();
        wiz
    }

    pub fn reload(&mut self) {
        let mut programs = inv::packages();
        let wine = inv::wine(&self.home);
        programs.extend(wine);
        let components = programs.iter().filter(|p| matches!(p.kind, Kind::Component(_))).count();
        let windows = programs.iter().filter(|p| matches!(p.kind, Kind::Wine { .. })).count();
        println(&format!(
            "appwiz: list: {} program(s) (packages {}, components {components}, windows {windows})",
            programs.len(),
            programs.len() - components - windows
        ));
        for p in &programs {
            println(&format!("appwiz: item '{}' {} {} {} bytes {} [{}]", p.name, p.caption, p.version, p.bytes, p.kind_text(), p.publisher));
        }
        self.programs = programs;
        self.refilter();
    }

    pub fn refilter(&mut self) {
        let query = lower(self.query.trim());
        let mut view: Vec<usize> = (0..self.programs.len())
            .filter(|&i| {
                let p = &self.programs[i];
                query.is_empty()
                    || [&p.caption, &p.name, &p.publisher, &p.about].iter().any(|text| lower(text).contains(&query))
                    || lower(p.kind_text()).contains(&query)
            })
            .collect();
        let programs = &self.programs;
        view.sort_by(|&a, &b| {
            let (a, b) = (&programs[a], &programs[b]);
            let order = match self.sort {
                Sort::Name => lower(&a.caption).cmp(&lower(&b.caption)),
                Sort::Size => a.bytes.cmp(&b.bytes),
                Sort::Date => a.date.cmp(&b.date).then_with(|| a.date_text.cmp(&b.date_text)),
            };
            if self.descending { order.reverse() } else { order }
        });
        self.view = view;
        self.selected = self.selected.min(self.view.len().saturating_sub(1));
    }

    /// Набран поиск.
    pub fn search(&mut self, query: &str) {
        if query == self.query {
            return;
        }
        self.query = query.chars().take(60).collect();
        self.selected = 0;
        self.refilter();
        println(&format!("appwiz: search '{}', {} shown", self.query, self.view.len()));
    }

    pub fn current(&self) -> Option<&Program> {
        self.view.get(self.selected).and_then(|&i| self.programs.get(i))
    }

    pub fn set_sort(&mut self, sort: Sort) {
        if self.sort == sort {
            self.descending = !self.descending;
        } else {
            self.sort = sort;
            self.descending = sort != Sort::Name;
        }
        let name = match sort {
            Sort::Name => "name",
            Sort::Size => "size",
            Sort::Date => "date",
        };
        println(&format!("appwiz: sort by {name} {}", if self.descending { "desc" } else { "asc" }));
        self.refilter();
    }

    pub fn next_sort(&mut self) {
        self.set_sort(match self.sort {
            Sort::Name => Sort::Size,
            Sort::Size => Sort::Date,
            Sort::Date => Sort::Name,
        });
    }

    pub fn ask_remove(&mut self) {
        let Some(program) = self.current().cloned() else {
            self.status = String::from("Выберите программу в списке");
            return;
        };
        println(&format!("appwiz: remove '{}' ({}) asked", program.name, program.kind_text()));
        self.mode = Mode::Confirm(program);
    }

    pub fn ask_remove_named(&mut self, name: &str) {
        // «Удалить» in Start (23.12) knows a Windows program by the caption of
        // its shortcut; its Uninstall record often adds a version to it.
        let wanted = lower(name);
        let known = |test: &dyn Fn(&Program) -> bool| self.view.iter().position(|&i| test(&self.programs[i]));
        let found = known(&|p| p.name == name)
            .or_else(|| known(&|p| lower(&p.caption) == wanted))
            .or_else(|| known(&|p| !p.is_package() && !wanted.is_empty() && lower(&p.caption).starts_with(&wanted)));
        if let Some(at) = found {
            self.selected = at;
            self.ask_remove();
        } else {
            self.status = format!("Пакет «{name}» не установлен");
            println(&format!("appwiz: '{name}' is not installed"));
        }
    }

    fn busy(&mut self, title: &str, line: &str) {
        self.mode = Mode::Busy { title: String::from(title), lines: vec![String::from(line)] };
    }

    fn busy_line(&mut self, line: String) {
        if let Mode::Busy { lines, .. } = &mut self.mode {
            lines.push(line);
            if lines.len() > 6 {
                lines.remove(0);
            }
        }
    }

    pub fn cancel(&mut self) {
        if matches!(self.mode, Mode::Confirm(_)) {
            println("appwiz: removal cancelled");
        }
        self.mode = Mode::List;
    }

    /// «Удалить» в вопросе.
    pub fn confirm(&mut self) {
        let Mode::Confirm(program) = std::mem::take(&mut self.mode) else { return };
        // 23.12: открытую программу не убивают и не удаляют из-под неё.
        if program.is_package() {
            let users = user_progs::package_users(&program.name);
            if !users.is_empty() {
                println(&format!("appwiz: '{}' is running ({}), not removed", program.name, users.iter().map(|(task, _)| format!("#{task}")).collect::<Vec<_>>().join(" ")));
                self.mode = Mode::Done {
                    title: format!("Сначала закройте {}", program.caption.split(" — ").next().unwrap_or(&program.caption)),
                    lines: vec![String::from("Программа сейчас работает. Сохраните в ней документы, закройте её и повторите удаление.")],
                };
                return;
            }
        }
        println(&format!("appwiz: confirmed removal of '{}'", program.name));
        match &program.kind {
            Kind::Package | Kind::Component(_) => {
                let line = match &program.kind {
                    Kind::Component(id) => format!("0\tcomp\t{id}\t{}", program.name),
                    _ => format!("0\tpkg\t{}", program.name),
                };
                let Some(job) = act::write_job(&[line], &self.trash) else {
                    self.finish_failed(&program.caption, String::from("не удалось записать задание в /tmp"));
                    return;
                };
                self.busy(&format!("Удаление «{}»", program.caption), "Подтвердите действие администратора…");
                self.work = Work::Elevate { job, next: Next::AfterRemove(program), last: 0 };
            }
            Kind::Wine { prefix, program: wine, .. } => match act::wine_uninstaller(prefix, &wine.id) {
                Some(task) => {
                    self.busy(&format!("Удаление «{}»", program.caption), "Работает деинсталлятор программы в Wine — следуйте его окнам…");
                    self.work = Work::WaitTask { task, next: Next::AfterRemove(program) };
                }
                None => {
                    println("appwiz: no Wine uninstaller here, the files and keys go as traces");
                    self.after_remove(program, true, String::from("Деинсталлятора нет (Wine/Proton не установлен) — программа удаляется вместе со следами"));
                }
            },
        }
    }

    fn finish_failed(&mut self, caption: &str, why: String) {
        println(&format!("appwiz: removal of '{caption}' failed: {why}"));
        self.mode = Mode::Done { title: format!("«{caption}» не удалена"), lines: vec![why] };
        self.work = Work::Idle;
    }

    /// Программы нет — ищем следы.
    fn after_remove(&mut self, program: Program, ok: bool, note: String) {
        if !ok {
            self.finish_failed(&program.caption, note);
            self.reload();
            return;
        }
        let places = Places::now(&self.home);
        let traces = match &program.kind {
            Kind::Wine { prefix, program: wine, .. } => scan::wine(&places, prefix, wine),
            _ => {
                if fsops::exists(&format!("{}/{}.pkg", inv::REGISTRY, program.name)) {
                    self.finish_failed(&program.caption, String::from("pkg remove оставил пакет установленным (файлы заняты?) — подробности в журнале"));
                    self.reload();
                    return;
                }
                println(&format!("appwiz: package '{}' removed", program.name));
                scan::remember_removed(&self.home, &program.name);
                scan::package(&places, &program.name, &program.caption, false)
            }
        };
        self.show_traces(program.caption.clone(), traces, false, note);
        self.reload();
    }

    fn show_traces(&mut self, owner: String, traces: Vec<Trace>, leftovers: bool, intro: String) {
        let checked = traces.iter().filter(|t| t.checked).count();
        println(&format!("appwiz: traces of '{owner}': {} found, {checked} checked", traces.len()));
        for trace in &traces {
            println(&format!("appwiz: trace {}", scan::log_line(trace)));
        }
        if traces.is_empty() {
            self.mode = Mode::Done {
                title: if leftovers { String::from("Остатков не найдено") } else { format!("«{owner}» удалена") },
                lines: vec![
                    if intro.is_empty() { String::from("Следов на диске и в реестре не найдено.") } else { intro },
                    String::from("Следов на диске и в реестре не осталось."),
                ],
            };
            return;
        }
        self.mode = Mode::Traces(TraceView { owner, traces, leftovers, intro });
    }

    pub fn leftovers(&mut self) {
        println("appwiz: looking for leftovers of removed programs");
        let places = Places::now(&self.home);
        let traces = scan::leftovers(&places);
        println(&format!("appwiz: leftovers: {} found", traces.len()));
        self.show_traces(String::from("Остатки удалённых программ"), traces, true, String::new());
    }

    /// Флажок следа `index` (`on` — новое значение; `None` — наоборот).
    pub fn toggle(&mut self, index: usize, on: Option<bool>) {
        if let Mode::Traces(view) = &mut self.mode
            && let Some(trace) = view.traces.get_mut(index)
        {
            let want = on.unwrap_or(!trace.checked);
            if want == trace.checked {
                return;
            }
            trace.checked = want;
            println(&format!("appwiz: toggled {} -> {}: {} {}", index + 1, if trace.checked { "on" } else { "off" }, trace.title, trace.place));
        }
    }

    pub fn keep_all(&mut self) {
        if let Mode::Traces(view) = &self.mode {
            println(&format!("appwiz: kept all traces of '{}'", view.owner));
            let title = if view.leftovers { String::from("Остатки оставлены") } else { format!("«{}» удалена", view.owner) };
            let mut lines = Vec::new();
            if !view.intro.is_empty() {
                lines.push(view.intro.clone());
            }
            lines.push(format!("Следы оставлены: {}", view.traces.len()));
            self.mode = Mode::Done { title, lines };
        }
    }

    /// «Удалить выбранное».
    pub fn apply(&mut self) {
        let Mode::Traces(view) = std::mem::take(&mut self.mode) else { return };
        let (count, bytes) = view.checked();
        println(&format!("appwiz: deleting {count} checked trace(s) of '{}', {bytes} bytes", view.owner));
        if count == 0 {
            self.mode = Mode::Traces(view);
            self.keep_all();
            return;
        }
        // Корзина — своя: помощник от root иначе создал бы её каталоги
        // своими, и человек не смог бы её очистить.
        fsops::make_dirs(&format!("{}/files", self.trash));
        fsops::make_dirs(&format!("{}/info", self.trash));
        // Резервная копия реестра — до первого удаления.
        let backup_text = act::registry_backup(&view.traces, &view.owner);
        let backup = if backup_text.is_empty() {
            None
        } else {
            let origin = format!("{}/Резервная копия реестра — {} {}.reg", self.home, view.owner.replace('/', "-"), act::now_text());
            let name = fsops::trash_file(&self.trash, &origin, backup_text.as_bytes());
            println(&format!("appwiz: registry backup to the trash as '{}'", name.as_deref().unwrap_or("?")));
            name
        };
        let mut results: Vec<Option<Outcome>> = vec![None; view.traces.len()];
        let mut job = Vec::new();
        // Закрепления — первыми (22.12): перенос значка со стола в корзину
        // заставляет стол перечитать папку стола, и на это время `ui unpin`
        // отвечает «no framebuffer».
        let pins_first = view.traces.iter().enumerate().filter(|(_, t)| matches!(t.what, What::Pin(_)));
        let rest = view.traces.iter().enumerate().filter(|(_, t)| !matches!(t.what, What::Pin(_)));
        for (index, trace) in pins_first.chain(rest) {
            if !trace.checked {
                continue;
            }
            if trace.root
                && let Some(line) = act::job_line(index, trace)
            {
                job.push(line);
                continue;
            }
            results[index] = Some(act::apply_here(trace, &self.trash));
        }
        let mut apply = Apply { view, results, backup };
        if job.is_empty() {
            self.finish_apply(&mut apply);
            return;
        }
        match act::write_job(&job, &self.trash) {
            Some(path) => {
                println(&format!("appwiz: {} system trace(s) need the administrator", job.len()));
                self.busy("Удаление системных следов", "Подтвердите действие администратора…");
                self.work = Work::Elevate { job: path, next: Next::AfterApply(apply), last: 0 };
            }
            None => {
                for slot in apply.results.iter_mut().zip(apply.view.traces.iter()).filter(|(_, t)| t.checked && t.root) {
                    if slot.0.is_none() {
                        *slot.0 = Some(Outcome::Failed(String::from("задание не записалось")));
                    }
                }
                self.finish_apply(&mut apply);
            }
        }
    }

    fn finish_apply(&mut self, apply: &mut Apply) {
        let (mut done, mut failed, mut freed, mut trashed) = (0usize, Vec::new(), 0u64, 0usize);
        for (index, trace) in apply.view.traces.iter().enumerate() {
            if !trace.checked {
                continue;
            }
            match apply.results.get(index).cloned().flatten() {
                Some(Outcome::Done { bytes, trash }) => {
                    done += 1;
                    freed += bytes.max(trace.bytes);
                    if !trash.is_empty() {
                        trashed += 1;
                    }
                    println(&format!("appwiz: removed {}", scan::log_line(trace)));
                }
                Some(Outcome::Failed(why)) => {
                    println(&format!("appwiz: not removed {}: {why}", scan::log_line(trace)));
                    failed.push(format!("{}: {why}", trace.place));
                }
                None => failed.push(format!("{}: не дошло до удаления", trace.place)),
            }
        }
        let total = done + failed.len();
        let kept = apply.view.traces.iter().filter(|t| !t.checked).count();
        println(&format!(
            "appwiz: removed {done} of {total} trace(s), freed {freed} bytes, {trashed} to the trash, {kept} kept, registry backup {}",
            if apply.backup.is_some() { "in the trash" } else { "none" }
        ));
        let mut lines = Vec::new();
        if !apply.view.intro.is_empty() {
            lines.push(apply.view.intro.clone());
        }
        lines.push(format!("Удалено следов: {done} из {total} · освобождено {}", size_text(freed)));
        lines.push(format!(
            "В корзине: {trashed}{}",
            apply.backup.as_ref().map_or(String::new(), |name| format!(" и резервная копия реестра «{name}»"))
        ));
        if kept > 0 {
            lines.push(format!("Оставлено без отметки: {kept}"));
        }
        for why in failed.iter().take(4) {
            lines.push(format!("Не удалено — {why}"));
        }
        let title = if apply.view.leftovers { String::from("Остатки удалены") } else { format!("«{}» удалена со следами", apply.view.owner) };
        self.mode = Mode::Done { title, lines };
        user_progs::sync();
        self.reload();
    }

    /// Идёт фоновая работа (окно UAC, помощник, деинсталлятор).
    pub fn working(&self) -> bool {
        !matches!(self.work, Work::Idle)
    }

    /// Шаг фоновой работы. `true` — что-то изменилось.
    pub fn drive(&mut self) -> bool {
        let now = user_progs::uptime_ms();
        match std::mem::take(&mut self.work) {
            Work::Idle => false,
            Work::Elevate { job, next, last } => {
                if now.saturating_sub(last) < 400 {
                    self.work = Work::Elevate { job, next, last };
                    return false;
                }
                match act::elevate(&job) {
                    Ok(true) => {
                        println("appwiz: the system helper started");
                        self.busy_line(String::from("Подтверждено, работает помощник от имени администратора…"));
                        self.work = Work::WaitJob { job, next, since: now, last: now };
                    }
                    Ok(false) => self.work = Work::Elevate { job, next, last: now },
                    Err(why) => {
                        println(&format!("appwiz: elevation refused: {why}"));
                        user_progs::remove(&job);
                        self.after_job(next, None, why);
                    }
                }
                true
            }
            Work::WaitJob { job, next, since, last } => {
                if now.saturating_sub(last) < 300 {
                    self.work = Work::WaitJob { job, next, since, last };
                    return false;
                }
                match act::read_answer(&job) {
                    Some(answer) => {
                        self.after_job(next, Some(answer), String::new());
                        true
                    }
                    None if now.saturating_sub(since) > 15 * 60_000 => {
                        self.after_job(next, None, String::from("помощник не ответил за 15 минут"));
                        true
                    }
                    None => {
                        self.work = Work::WaitJob { job, next, since, last: now };
                        false
                    }
                }
            }
            Work::WaitTask { task, next } => {
                let code = user_progs::wait_now(task);
                if code == user_progs::ERR_AGAIN {
                    self.work = Work::WaitTask { task, next };
                    return false;
                }
                println(&format!("appwiz: the uninstaller finished, code {code}"));
                if let Next::AfterRemove(program) = next {
                    self.after_remove(program, true, format!("Деинсталлятор закончил (код {code})"));
                }
                true
            }
        }
    }

    fn after_job(&mut self, next: Next, answer: Option<Vec<(usize, Outcome)>>, why: String) {
        match next {
            Next::AfterRemove(program) => {
                let result = answer.as_ref().and_then(|a| a.iter().find(|(i, _)| *i == 0)).map(|(_, o)| o.clone());
                match result {
                    Some(Outcome::Done { .. }) => {
                        let note = format!("Пакет «{}» удалён", program.name);
                        self.after_remove(program, true, note);
                    }
                    Some(Outcome::Failed(reason)) => self.after_remove(program, false, reason),
                    None => self.after_remove(program, false, if why.is_empty() { String::from("помощник ничего не ответил") } else { why }),
                }
            }
            Next::AfterApply(mut apply) => {
                for (index, trace) in apply.view.traces.iter().enumerate() {
                    if !(trace.checked && trace.root) || apply.results[index].is_some() {
                        continue;
                    }
                    let outcome = answer.as_ref().and_then(|a| a.iter().find(|(i, _)| *i == index)).map(|(_, o)| o.clone());
                    apply.results[index] = Some(outcome.unwrap_or_else(|| Outcome::Failed(if why.is_empty() { String::from("помощник не ответил") } else { why.clone() })));
                }
                self.finish_apply(&mut apply);
            }
        }
    }
}
