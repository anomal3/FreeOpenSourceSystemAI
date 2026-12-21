//! «Программы и компоненты» (`appwiz.cpl`, 21.12): установленное и его
//! удаление **со следами**.
//!
//! Роман: «утилита установки/удаления программ, но так чтобы не только пакет
//! удалялся, а и его следы в реестре и на диске, и показывалось бы — вот
//! следы, удалить, и где, с выбором checkbox».
//!
//! # Что в окне
//!
//! * Список: пакеты `.fpk` (версия, размер по описи, дата установки, подпись),
//!   сетевые компоненты, программы Windows из префиксов Wine/Proton (по их
//!   `HKLM`/`HKCU\…\Uninstall`). Набор — поиск, Tab или щелчок по заголовку
//!   столбца — сортировка.
//! * «Удалить» (Enter, Delete): вопрос -> пакет снимает `pkg remove` от root
//!   после окна UAC, программу Windows — её деинсталлятор в Wine префикса ->
//!   поиск следов (`scan.rs`) -> окно следов с флажками: что это, где, размер,
//!   нужны ли права администратора. Точно принадлежащее программе отмечено,
//!   спорное (ваши документы в её каталоге, папка издателя) — нет.
//! * «Удалить выбранное» (Enter): файлы и каталоги — в корзину, ключи реестра
//!   — резервной копией в корзину; следы в домашнем каталоге удаляются сразу,
//!   системные — помощником от root после окна UAC (`act.rs`). «Оставить всё»
//!   (Esc). Итог: сколько удалено и сколько освобождено.
//! * «Найти остатки удалённых программ» (F3, `--leftovers`): следы программ,
//!   которых уже нет (`/var/lib/pkg/removed.log`, каталоги `/opt` без записи
//!   реестра, ключи и ярлыки, ведущие в несуществующий `/opt/<имя>`, записи
//!   Uninstall Wine без каталога программы).
//!
//! `appwiz --remove <пакет>` — сразу вопрос об удалении (так зовут «Параметры
//! › Приложения › Пакеты»); `appwiz --system <задание>` — помощник от root.

#![no_std]
#![no_main]

extern crate alloc;

mod act;
mod fsops;
mod inv;
mod scan;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use mini_ui::draw;
use mini_ui::iconset::{self, Fi};
use mini_ui::kit;
use mini_ui::paint::{self, Ctx, RowState, Tone, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Surface, theme};
use sysconf::uninstall::size_text;
use user_progs::app::{self, App, Spec};
use user_progs::{Args, WIN_KEY_DELETE, WIN_KEY_DOWN, WIN_KEY_END, WIN_KEY_HOME, WIN_KEY_PAGE_DOWN, WIN_KEY_PAGE_UP, WIN_KEY_UP, println};

use crate::act::Outcome;
use crate::inv::{Kind, Program};
use crate::scan::{Places, Trace};

const SPEC: Spec = Spec { name: "appwiz", title: "Programs and Features", period_ms: 5_000 };

const ENTER: u32 = '\n' as u32;
const ESCAPE: u32 = 0x1B;
const BACKSPACE: u32 = 0x08;
const TAB: u32 = '\t' as u32;
const SPACE: u32 = ' ' as u32;
const CTRL_U: u32 = 0x15;
const F3: u32 = user_abi::WIN_KEY_F1 + 2;
const F5: u32 = user_abi::WIN_KEY_F1 + 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Size,
    Date,
}

/// Окно следов.
struct TraceView {
    owner: String,
    traces: Vec<Trace>,
    selected: usize,
    first: usize,
    leftovers: bool,
    /// Что уже сделано до следов («Пакет удалён»).
    intro: String,
}

impl TraceView {
    fn checked(&self) -> (usize, u64) {
        let on: Vec<&Trace> = self.traces.iter().filter(|t| t.checked).collect();
        (on.len(), on.iter().map(|t| t.bytes).sum())
    }
}

enum Mode {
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

enum Work {
    Idle,
    Elevate { job: String, next: Next, last: u64 },
    WaitJob { job: String, next: Next, since: u64, last: u64 },
    WaitTask { task: i64, next: Next },
}

struct Wiz {
    home: String,
    trash: String,
    programs: Vec<Program>,
    view: Vec<usize>,
    query: String,
    sort: Sort,
    descending: bool,
    selected: usize,
    first: usize,
    mode: Mode,
    work: Work,
    status: String,
    rows_shown: core::cell::Cell<usize>,
}

/// Раскладка окна.
struct Plan {
    head: Rect,
    search: Rect,
    columns: Rect,
    list: Rect,
    row_h: u32,
    left: Rect,
    right: Rect,
    status: Rect,
    /// Столбцы: имя, издатель/подпись, дата, размер.
    cols: [Rect; 4],
}

impl Plan {
    fn new(ctx: Ctx, area: Rect) -> Self {
        let pad = ctx.px(20) as i32;
        let status_h = ctx.px(theme::STATUS_H);
        let status = Rect::new(area.x, area.bottom() - status_h as i32, area.w, status_h);
        let inner_w = area.w.saturating_sub(pad as u32 * 2);
        let head = Rect::new(area.x + pad, area.y + ctx.px(14) as i32, inner_w, ctx.px(56));
        let sw = ctx.px(300).min(inner_w / 2);
        let search = Rect::new(head.right() - sw as i32, head.y + ctx.px(10) as i32, sw, ctx.px(34));
        let columns = Rect::new(area.x + pad, head.bottom() + ctx.px(6) as i32, inner_w, ctx.px(28));
        let bh = ctx.px(34);
        let by = status.y - ctx.px(12) as i32 - bh as i32;
        let body = ctx.face(Role::Body);
        let rw = body.width("Удалить выбранное") + ctx.px(40);
        let right = Rect::new(area.right() - pad - rw as i32, by, rw, bh);
        let lw = body.width("Найти остатки удалённых программ") + ctx.px(40);
        let left = Rect::new(area.x + pad, by, lw, bh);
        let list = Rect::new(columns.x, columns.bottom() + ctx.px(4) as i32, inner_w, (by - columns.bottom() - ctx.px(16) as i32).max(0) as u32);
        let (wp, wd, ws) = (ctx.px(230), ctx.px(110), ctx.px(96));
        let wn = inner_w.saturating_sub(wp + wd + ws);
        let x0 = columns.x;
        let cols = [
            Rect::new(x0, columns.y, wn, columns.h),
            Rect::new(x0 + wn as i32, columns.y, wp, columns.h),
            Rect::new(x0 + (wn + wp) as i32, columns.y, wd, columns.h),
            Rect::new(x0 + (wn + wp + wd) as i32, columns.y, ws, columns.h),
        ];
        Self { head, search, columns, list, row_h: ctx.px(52), left, right, status, cols }
    }

    fn shown(&self) -> usize {
        (self.list.h / self.row_h.max(1)) as usize
    }

    fn row(&self, ctx: Ctx, slot: usize) -> Rect {
        Rect::new(self.list.x, self.list.y + (slot as u32 * self.row_h) as i32, self.list.w, self.row_h.saturating_sub(ctx.px(4)))
    }

    /// Кнопки карточки по центру (вопрос, итог).
    fn card(&self, ctx: Ctx, area: Rect, lines: usize) -> (Rect, Rect, Rect) {
        let w = ctx.px(620).min(area.w.saturating_sub(ctx.px(40)));
        let h = ctx.px(150) + ctx.px(22) * lines as u32;
        let card = Rect::new(area.x + (area.w as i32 - w as i32) / 2, area.y + (area.h as i32 - h as i32) / 2, w, h);
        let bh = ctx.px(34);
        let by = card.bottom() - ctx.px(18) as i32 - bh as i32;
        let bw = ctx.px(150);
        let yes = Rect::new(card.right() - ctx.px(20) as i32 - bw as i32, by, bw, bh);
        let no = Rect::new(yes.x - ctx.px(10) as i32 - bw as i32, by, bw, bh);
        (card, yes, no)
    }
}

fn lower(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(|ch| if ch == 'ё' { 'е' } else { ch }).collect()
}

fn date_text(program: &Program) -> String {
    if program.date > 0 {
        let t = calendar::DateTime::from_unix(program.date + i64::from(user_progs::tz_offset_minutes()) * 60);
        return format!("{:02}.{:02}.{}", t.day, t.month, t.year);
    }
    program.date_text.clone()
}

impl Wiz {
    fn new() -> Self {
        let home = user_progs::filedlg::home_dir();
        let trash = act::trash_dir(&home);
        let mut wiz = Self {
            home,
            trash,
            programs: Vec::new(),
            view: Vec::new(),
            query: String::new(),
            sort: Sort::Name,
            descending: false,
            selected: 0,
            first: 0,
            mode: Mode::List,
            work: Work::Idle,
            status: String::new(),
            rows_shown: core::cell::Cell::new(8),
        };
        wiz.reload();
        wiz
    }

    fn reload(&mut self) {
        let mut programs = inv::packages();
        let wine = inv::wine(&self.home);
        programs.extend(wine);
        let components = programs.iter().filter(|p| matches!(p.kind, Kind::Component(_))).count();
        let windows = programs.iter().filter(|p| matches!(p.kind, Kind::Wine { .. })).count();
        println(&format!("appwiz: list: {} program(s) (packages {}, components {components}, windows {windows})", programs.len(), programs.len() - components - windows));
        for p in &programs {
            println(&format!("appwiz: item '{}' {} {} {} bytes {} [{}]", p.name, p.caption, p.version, p.bytes, p.kind_text(), p.publisher));
        }
        self.programs = programs;
        self.refilter();
    }

    fn refilter(&mut self) {
        let query = lower(self.query.trim());
        let mut view: Vec<usize> = (0..self.programs.len())
            .filter(|&i| {
                let p = &self.programs[i];
                query.is_empty() || [&p.caption, &p.name, &p.publisher, &p.about].iter().any(|text| lower(text).contains(&query)) || lower(p.kind_text()).contains(&query)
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
        self.first = self.first.min(self.selected);
    }

    fn current(&self) -> Option<&Program> {
        self.view.get(self.selected).and_then(|&i| self.programs.get(i))
    }

    fn set_sort(&mut self, sort: Sort) {
        if self.sort == sort {
            self.descending = !self.descending;
        } else {
            self.sort = sort;
            self.descending = sort != Sort::Name;
        }
        println(&format!("appwiz: sort by {} {}", match sort { Sort::Name => "name", Sort::Size => "size", Sort::Date => "date" }, if self.descending { "desc" } else { "asc" }));
        self.refilter();
    }

    fn ask_remove(&mut self) {
        let Some(program) = self.current().cloned() else {
            self.status = String::from("Выберите программу в списке");
            return;
        };
        println(&format!("appwiz: remove '{}' ({}) asked", program.name, program.kind_text()));
        self.mode = Mode::Confirm(program);
    }

    fn ask_remove_named(&mut self, name: &str) {
        if let Some(at) = self.view.iter().position(|&i| self.programs[i].name == name) {
            self.selected = at;
            self.ask_remove();
        } else {
            self.status = format!("Пакет «{name}» не установлен");
            println(&format!("appwiz: '{name}' is not installed"));
        }
    }

    fn busy(&mut self, title: &str, line: &str) {
        self.mode = Mode::Busy { title: String::from(title), lines: alloc::vec![String::from(line)] };
    }

    fn busy_line(&mut self, line: String) {
        if let Mode::Busy { lines, .. } = &mut self.mode {
            lines.push(line);
            if lines.len() > 6 {
                lines.remove(0);
            }
        }
    }

    fn confirmed(&mut self, program: Program) {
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
        self.mode = Mode::Done { title: format!("«{caption}» не удалена"), lines: alloc::vec![why] };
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
                lines: alloc::vec![if intro.is_empty() { String::from("Следов на диске и в реестре не найдено.") } else { intro }, String::from("Следов на диске и в реестре не осталось.")],
            };
            return;
        }
        self.mode = Mode::Traces(TraceView { owner, traces, selected: 0, first: 0, leftovers, intro });
    }

    fn leftovers(&mut self) {
        println("appwiz: looking for leftovers of removed programs");
        let places = Places::now(&self.home);
        let traces = scan::leftovers(&places);
        println(&format!("appwiz: leftovers: {} found", traces.len()));
        self.show_traces(String::from("Остатки удалённых программ"), traces, true, String::new());
    }

    fn toggle(&mut self, index: usize) {
        if let Mode::Traces(view) = &mut self.mode {
            if let Some(trace) = view.traces.get_mut(index) {
                trace.checked = !trace.checked;
                println(&format!("appwiz: toggled {} -> {}: {} {}", index + 1, if trace.checked { "on" } else { "off" }, trace.title, trace.place));
            }
        }
    }

    fn keep_all(&mut self) {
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

    fn apply(&mut self) {
        let Mode::Traces(view) = core::mem::replace(&mut self.mode, Mode::List) else { return };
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
        let mut results: Vec<Option<Outcome>> = alloc::vec![None; view.traces.len()];
        let mut job = Vec::new();
        for (index, trace) in view.traces.iter().enumerate() {
            if !trace.checked {
                continue;
            }
            if trace.root {
                if let Some(line) = act::job_line(index, trace) {
                    job.push(line);
                    continue;
                }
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
        lines.push(format!("В корзине: {trashed}{}", apply.backup.as_ref().map_or(String::new(), |name| format!(" и резервная копия реестра «{name}»"))));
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

    /// Шаг фоновой работы: окно UAC, ответ помощника, деинсталлятор.
    fn drive(&mut self) -> bool {
        let now = user_progs::uptime_ms();
        match core::mem::replace(&mut self.work, Work::Idle) {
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
                if code == user_abi::ERR_AGAIN {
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

    fn move_selection(&mut self, step: i32, count: usize) -> usize {
        if count == 0 {
            return 0;
        }
        let current = match &self.mode {
            Mode::Traces(view) => view.selected,
            _ => self.selected,
        };
        (current as i32 + step).clamp(0, count as i32 - 1) as usize
    }

    fn list_key(&mut self, code: u32) -> bool {
        let page = self.rows_shown.get().max(1) as i32;
        let count = self.view.len();
        match code {
            WIN_KEY_UP => self.selected = self.move_selection(-1, count),
            WIN_KEY_DOWN => self.selected = self.move_selection(1, count),
            WIN_KEY_PAGE_UP => self.selected = self.move_selection(-page, count),
            WIN_KEY_PAGE_DOWN => self.selected = self.move_selection(page, count),
            WIN_KEY_HOME => self.selected = 0,
            WIN_KEY_END => self.selected = count.saturating_sub(1),
            ENTER | WIN_KEY_DELETE => self.ask_remove(),
            TAB => self.set_sort(match self.sort { Sort::Name => Sort::Size, Sort::Size => Sort::Date, Sort::Date => Sort::Name }),
            F3 => self.leftovers(),
            F5 => self.reload(),
            ESCAPE if !self.query.is_empty() => {
                self.query.clear();
                self.refilter();
            }
            BACKSPACE => {
                self.query.pop();
                self.refilter();
            }
            CTRL_U => {
                self.query.clear();
                self.refilter();
            }
            code if code >= 0x20 && code < user_abi::WIN_KEY_NAMED && code != 0x7F => {
                if let Some(ch) = char::from_u32(code) {
                    if self.query.chars().count() < 60 {
                        self.query.push(ch);
                        self.selected = 0;
                        self.first = 0;
                        self.refilter();
                        println(&format!("appwiz: search '{}', {} shown", self.query, self.view.len()));
                    }
                }
            }
            _ => return false,
        }
        self.keep_visible();
        true
    }

    fn keep_visible(&mut self) {
        let shown = self.rows_shown.get().max(1);
        match &mut self.mode {
            Mode::Traces(view) => {
                if view.selected < view.first {
                    view.first = view.selected;
                } else if view.selected >= view.first + shown {
                    view.first = view.selected + 1 - shown;
                }
            }
            _ => {
                if self.selected < self.first {
                    self.first = self.selected;
                } else if self.selected >= self.first + shown {
                    self.first = self.selected + 1 - shown;
                }
            }
        }
    }

    fn traces_key(&mut self, code: u32) -> bool {
        let Mode::Traces(view) = &self.mode else { return false };
        let count = view.traces.len();
        let page = self.rows_shown.get().max(1) as i32;
        let selected = view.selected;
        let target = match code {
            WIN_KEY_UP => Some(self.move_selection(-1, count)),
            WIN_KEY_DOWN => Some(self.move_selection(1, count)),
            WIN_KEY_PAGE_UP => Some(self.move_selection(-page, count)),
            WIN_KEY_PAGE_DOWN => Some(self.move_selection(page, count)),
            WIN_KEY_HOME => Some(0),
            WIN_KEY_END => Some(count.saturating_sub(1)),
            _ => None,
        };
        if let Some(target) = target {
            if let Mode::Traces(view) = &mut self.mode {
                view.selected = target;
            }
            self.keep_visible();
            return true;
        }
        match code {
            SPACE => self.toggle(selected),
            ENTER => self.apply(),
            ESCAPE => self.keep_all(),
            _ => return false,
        }
        true
    }

    // ── Рисование ───────────────────────────────────────────────────────────

    fn draw_head(&self, ctx: Ctx, s: &mut Surface, plan: &Plan, title: &str, sub: &str, search: bool) {
        let p = ctx.palette;
        let tile = Rect::new(plan.head.x, plan.head.y + ctx.px(4) as i32, ctx.px(44), ctx.px(44));
        draw::rounded(s, tile, ctx.px(10), ctx.flat(p.acctint), 255);
        draw::rounded_stroke(s, tile, ctx.px(10), p.accedge, 255);
        let g = ctx.px(24);
        iconset::draw(s, if search { Fi::Package } else { Fi::Trash }, tile.x + (tile.w - g) as i32 / 2, tile.y + (tile.h - g) as i32 / 2, g, p.acc_ink, 255);
        let tx = tile.right() + ctx.px(14) as i32;
        let room = ((if search { plan.search.x } else { plan.head.right() }) - tx - ctx.px(12) as i32).max(0) as u32;
        paint::text_clipped(ctx, s, Role::Heading, tx, plan.head.y, room, title, p.ink);
        paint::text_clipped(ctx, s, Role::Caption, tx, plan.head.y + i32::from(ctx.face(Role::Heading).line) + ctx.px(6) as i32, room, sub, p.ink4);
        if !search {
            return;
        }
        let field = plan.search;
        paint::sunk(ctx, s, field, ctx.px(8));
        if !self.query.is_empty() {
            draw::rounded_stroke(s, field, ctx.px(8), p.acc, 255);
        }
        let g = ctx.px(16);
        iconset::draw(s, Fi::Search, field.x + ctx.px(12) as i32, field.y + (field.h - g) as i32 / 2, g, p.ink3, 255);
        let qx = field.x + ctx.px(36) as i32;
        let qroom = field.w.saturating_sub(ctx.px(46));
        let base = paint::baseline(ctx, Role::Body, field);
        if self.query.is_empty() {
            paint::text_clipped(ctx, s, Role::Body, qx, base, qroom, "Поиск программ", p.ink4);
        } else {
            paint::text_clipped(ctx, s, Role::Body, qx, base, qroom, &self.query, p.ink);
            let caret = qx + ctx.face(Role::Body).width(&self.query).min(qroom) as i32;
            s.fill(Rect::new(caret + 1, field.y + ctx.px(9) as i32, ctx.px(2).max(1), field.h.saturating_sub(ctx.px(18))), p.acc);
        }
    }

    fn draw_list(&self, ctx: Ctx, s: &mut Surface, plan: &Plan) {
        let p = ctx.palette;
        let total: u64 = self.programs.iter().map(|p| p.bytes).sum();
        let sub = if self.query.is_empty() {
            format!("Установлено: {} · занимают {} · Enter — удалить со следами", self.programs.len(), size_text(total))
        } else {
            format!("Найдено: {} из {}", self.view.len(), self.programs.len())
        };
        self.draw_head(ctx, s, plan, "Программы и компоненты", &sub, true);
        // Заголовки столбцов.
        let titles = ["Имя", "Издатель / подпись", "Установлено", "Размер"];
        for (index, (col, title)) in plan.cols.iter().zip(titles).enumerate() {
            let sort = match index { 0 => Some(Sort::Name), 2 => Some(Sort::Date), 3 => Some(Sort::Size), _ => None };
            let active = sort == Some(self.sort);
            let label = if active { format!("{title} {}", if self.descending { "↓" } else { "↑" }) } else { String::from(title) };
            paint::text_clipped(ctx, s, Role::Caption, col.x + ctx.px(10) as i32, paint::baseline(ctx, Role::Caption, *col), col.w.saturating_sub(ctx.px(12)), &label, if active { p.ink } else { p.ink3 });
        }
        draw::hline(s, plan.columns.x, plan.columns.bottom() - 1, plan.columns.w, p.line.color, p.line.alpha);
        let shown = plan.shown();
        self.rows_shown.set(shown);
        if self.view.is_empty() {
            let text = if self.programs.is_empty() { "Ничего не установлено" } else { "Ничего не найдено" };
            paint::text_clipped(ctx, s, Role::Body, plan.list.x + ctx.px(10) as i32, plan.list.y + ctx.px(16) as i32, plan.list.w, text, p.ink4);
        }
        for slot in 0..shown {
            let index = self.first + slot;
            let Some(program) = self.view.get(index).and_then(|&i| self.programs.get(i)) else { break };
            let row = plan.row(ctx, slot);
            let state = if index == self.selected { RowState::Selected } else { RowState::Idle };
            paint::row(ctx, s, row, state);
            let ink = paint::row_ink(ctx, state);
            let icon = match program.kind { Kind::Wine { .. } => Fi::Monitor, Kind::Component(_) => Fi::Download, Kind::Package => Fi::Package };
            let g = ctx.px(22);
            iconset::draw(s, icon, row.x + ctx.px(10) as i32, row.y + (row.h - g) as i32 / 2, g, p.ink2, 255);
            let line = i32::from(ctx.face(Role::Body).line);
            let ty = row.y + (row.h as i32 - line * 2 - ctx.px(2) as i32) / 2;
            let nx = row.x + ctx.px(44) as i32;
            let nroom = (plan.cols[1].x - nx - ctx.px(8) as i32).max(0) as u32;
            paint::text_clipped(ctx, s, Role::Body, nx, ty, nroom, &program.caption, ink);
            let mut sub = String::from(program.kind_text());
            if !program.version.is_empty() {
                sub = format!("{} · {sub}", program.version);
            }
            if program.caption != program.name && program.is_package() {
                sub = format!("{sub} · {}", program.name);
            }
            paint::text_clipped(ctx, s, Role::Caption, nx, ty + line + ctx.px(2) as i32, nroom, &sub, p.ink4);
            let cy = paint::baseline(ctx, Role::Caption, row);
            let publisher_ink = if program.publisher.starts_with("Без") { p.ink4 } else { p.ink3 };
            paint::text_clipped(ctx, s, Role::Caption, plan.cols[1].x + ctx.px(10) as i32, cy, plan.cols[1].w.saturating_sub(ctx.px(14)), &program.publisher, publisher_ink);
            paint::text_clipped(ctx, s, Role::Caption, plan.cols[2].x + ctx.px(10) as i32, cy, plan.cols[2].w.saturating_sub(ctx.px(14)), &date_text(program), p.ink3);
            let size = if program.bytes > 0 { size_text(program.bytes) } else { String::from("—") };
            paint::text_right(ctx, s, Role::Caption, plan.cols[3].right() - ctx.px(10) as i32, cy, &size, ink);
        }
        overflow(ctx, s, plan, self.first, shown, self.view.len());
        paint::button(ctx, s, plan.left, Weight::Normal, "Найти остатки удалённых программ", false);
        paint::button(ctx, s, plan.right, Weight::Danger, "Удалить", false);
    }

    fn draw_traces(&self, ctx: Ctx, s: &mut Surface, plan: &Plan, view: &TraceView) {
        let p = ctx.palette;
        let (count, bytes) = view.checked();
        let title = if view.leftovers { String::from("Остатки удалённых программ") } else { format!("Следы «{}»", view.owner) };
        let sub = format!(
            "{}Найдено: {} · отмечено {count} ({}) · Пробел — отметить, Enter — удалить выбранное, Esc — оставить всё",
            if view.intro.is_empty() { String::new() } else { format!("{} · ", view.intro) },
            view.traces.len(),
            size_text(bytes)
        );
        self.draw_head(ctx, s, plan, &title, &sub, false);
        let titles = ["Что это и где", "", "", "Размер"];
        for (col, t) in plan.cols.iter().zip(titles) {
            paint::text_clipped(ctx, s, Role::Caption, col.x + ctx.px(10) as i32, paint::baseline(ctx, Role::Caption, *col), col.w, t, p.ink3);
        }
        draw::hline(s, plan.columns.x, plan.columns.bottom() - 1, plan.columns.w, p.line.color, p.line.alpha);
        let shown = plan.shown();
        self.rows_shown.set(shown);
        for slot in 0..shown {
            let index = view.first + slot;
            let Some(trace) = view.traces.get(index) else { break };
            let row = plan.row(ctx, slot);
            let state = if index == view.selected { RowState::Selected } else { RowState::Idle };
            paint::row(ctx, s, row, state);
            let ink = paint::row_ink(ctx, state);
            let side = ctx.px(20);
            let check = Rect::new(row.x + ctx.px(12) as i32, row.y + (row.h - side) as i32 / 2, side, side);
            if trace.checked {
                draw::rounded(s, check, ctx.px(4), p.acc, 255);
                iconset::draw(s, Fi::Check, check.x + ctx.px(3) as i32, check.y + ctx.px(3) as i32, side - ctx.px(6), Color::rgb(0xFF, 0xFF, 0xFF), 255);
            } else {
                draw::rounded_stroke(s, check, ctx.px(4), p.line3.color, 255);
            }
            let tx = check.right() + ctx.px(14) as i32;
            let chip = if trace.root { Some("Администратор") } else { None };
            let chip_w = chip.map_or(0, |label| paint::chip_width(ctx, label) + ctx.px(10));
            let room = (plan.cols[3].x - tx - chip_w as i32 - ctx.px(8) as i32).max(0) as u32;
            let line = i32::from(ctx.face(Role::Body).line);
            let ty = row.y + (row.h as i32 - line * 2 - ctx.px(2) as i32) / 2;
            let head = if view.leftovers { format!("{} — {}", trace.owner, trace.title) } else { trace.title.clone() };
            let head = if trace.note.is_empty() { head } else { format!("{head} · {}", trace.note) };
            paint::text_clipped(ctx, s, Role::Body, tx, ty, room, &head, ink);
            paint::text_clipped(ctx, s, Role::Caption, tx, ty + line + ctx.px(2) as i32, room, &trace.place, p.ink4);
            if let Some(label) = chip {
                let ch = ctx.px(22);
                let area = Rect::new(plan.cols[3].x - chip_w as i32, row.y + (row.h - ch) as i32 / 2, chip_w - ctx.px(10), ch);
                paint::chip(ctx, s, area, label, Tone::Warn);
            }
            let size = if trace.bytes > 0 { size_text(trace.bytes) } else { String::from("—") };
            paint::text_right(ctx, s, Role::Caption, plan.cols[3].right() - ctx.px(10) as i32, paint::baseline(ctx, Role::Caption, row), &size, ink);
        }
        overflow(ctx, s, plan, view.first, shown, view.traces.len());
        paint::button(ctx, s, plan.left, Weight::Normal, "Оставить всё", false);
        paint::button(ctx, s, plan.right, Weight::Danger, "Удалить выбранное", false);
    }

    fn draw_card(&self, ctx: Ctx, s: &mut Surface, area: Rect, plan: &Plan, title: &str, lines: &[String], buttons: Option<(&str, &str)>) {
        let p = ctx.palette;
        let (card, yes, no) = plan.card(ctx, area, lines.len());
        let inner = kit::card(ctx, s, card);
        let pad = ctx.px(22) as i32;
        let room = card.w.saturating_sub(pad as u32 * 2);
        paint::text_clipped(inner, s, Role::Heading, card.x + pad, card.y + ctx.px(20) as i32, room, title, p.ink);
        let mut y = card.y + ctx.px(20) as i32 + i32::from(ctx.face(Role::Heading).line) + ctx.px(14) as i32;
        for line in lines {
            paint::text_clipped(inner, s, Role::Body, card.x + pad, y, room, line, p.ink2);
            y += ctx.px(22) as i32;
        }
        match buttons {
            Some((primary, secondary)) => {
                paint::button(inner, s, yes, if secondary.is_empty() { Weight::Primary } else { Weight::Danger }, primary, false);
                if !secondary.is_empty() {
                    paint::button(inner, s, no, Weight::Normal, secondary, false);
                }
            }
            None => {
                let bar = Rect::new(card.x + pad, yes.y + ctx.px(12) as i32, card.w.saturating_sub(pad as u32 * 2), ctx.px(8));
                let phase = (user_progs::uptime_ms() / 120 % 20) as u32;
                paint::progress(inner, s, bar, phase, 20, Tone::Accent);
            }
        }
    }
}

/// Сколько строк выше и ниже видимого.
fn overflow(ctx: Ctx, s: &mut Surface, plan: &Plan, first: usize, shown: usize, total: usize) {
    if total <= shown {
        return;
    }
    let p = ctx.palette;
    let track = Rect::new(plan.list.right() - ctx.px(4) as i32, plan.list.y, ctx.px(4), plan.list.h);
    draw::rounded(s, track, ctx.px(2), p.line.color, p.line.alpha);
    let h = (plan.list.h as u64 * shown as u64 / total as u64).max(u64::from(ctx.px(20))) as u32;
    let y = plan.list.y + ((plan.list.h - h.min(plan.list.h)) as u64 * first as u64 / (total - shown).max(1) as u64) as i32;
    draw::rounded(s, Rect::new(track.x, y, track.w, h), ctx.px(2), p.ink4, 255);
}

impl App for Wiz {
    fn size_limits(&self) -> app::SizeLimits {
        app::SizeLimits::min(720, 460)
    }

    fn title(&self) -> Option<String> {
        Some(String::from("Programs and Features\x1fПрограммы и компоненты"))
    }

    fn quits_on_q(&self) -> bool {
        false
    }

    fn step(&mut self) -> bool {
        let busy = matches!(self.mode, Mode::Busy { .. });
        self.drive() || busy
    }

    fn key(&mut self, code: u32) -> bool {
        match core::mem::replace(&mut self.mode, Mode::List) {
            Mode::List => self.list_key(code),
            Mode::Confirm(program) => {
                match code {
                    ENTER => self.confirmed(program),
                    ESCAPE => {
                        println("appwiz: removal cancelled");
                        self.mode = Mode::List;
                    }
                    _ => self.mode = Mode::Confirm(program),
                }
                true
            }
            mode @ Mode::Busy { .. } => {
                self.mode = mode;
                false
            }
            Mode::Traces(view) => {
                self.mode = Mode::Traces(view);
                self.traces_key(code)
            }
            Mode::Done { title, lines } => {
                if matches!(code, ENTER | ESCAPE | SPACE) {
                    self.mode = Mode::List;
                } else {
                    self.mode = Mode::Done { title, lines };
                }
                true
            }
        }
    }

    fn click(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        let plan = Plan::new(ctx, area);
        match &self.mode {
            Mode::List => {
                if plan.right.contains(x, y) {
                    self.ask_remove();
                } else if plan.left.contains(x, y) {
                    self.leftovers();
                } else if plan.columns.contains(x, y) {
                    if plan.cols[0].contains(x, y) {
                        self.set_sort(Sort::Name);
                    } else if plan.cols[2].contains(x, y) {
                        self.set_sort(Sort::Date);
                    } else if plan.cols[3].contains(x, y) {
                        self.set_sort(Sort::Size);
                    }
                } else if plan.list.contains(x, y) {
                    let index = self.first + ((y - plan.list.y) as u32 / plan.row_h) as usize;
                    if index < self.view.len() {
                        self.selected = index;
                    }
                } else {
                    return false;
                }
                true
            }
            Mode::Traces(view) => {
                let count = view.traces.len();
                let first = view.first;
                if plan.right.contains(x, y) {
                    self.apply();
                } else if plan.left.contains(x, y) {
                    self.keep_all();
                } else if plan.list.contains(x, y) {
                    let index = first + ((y - plan.list.y) as u32 / plan.row_h) as usize;
                    if index < count {
                        if let Mode::Traces(view) = &mut self.mode {
                            view.selected = index;
                        }
                        self.toggle(index);
                    }
                } else {
                    return false;
                }
                true
            }
            Mode::Confirm(program) => {
                let (_, yes, no) = plan.card(ctx, area, 4);
                if yes.contains(x, y) {
                    let program = program.clone();
                    self.confirmed(program);
                } else if no.contains(x, y) {
                    println("appwiz: removal cancelled");
                    self.mode = Mode::List;
                }
                true
            }
            Mode::Done { lines, .. } => {
                let (_, yes, _) = plan.card(ctx, area, lines.len());
                if yes.contains(x, y) {
                    self.mode = Mode::List;
                }
                true
            }
            Mode::Busy { .. } => false,
        }
    }

    fn wheel(&mut self, clicks: i32) -> bool {
        let shown = self.rows_shown.get().max(1);
        let step = -clicks * 3;
        match &mut self.mode {
            Mode::Traces(view) => {
                let max = view.traces.len().saturating_sub(shown);
                view.first = (view.first as i32 + step).clamp(0, max as i32) as usize;
            }
            Mode::List => {
                let max = self.view.len().saturating_sub(shown);
                self.first = (self.first as i32 + step).clamp(0, max as i32) as usize;
            }
            _ => return false,
        }
        true
    }

    fn draw(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        s.fill(area, theme::window_bg());
        let plan = Plan::new(ctx, area);
        match &self.mode {
            Mode::List => self.draw_list(ctx, s, &plan),
            Mode::Traces(view) => self.draw_traces(ctx, s, &plan, view),
            Mode::Confirm(program) => {
                self.draw_list(ctx, s, &plan);
                let lines = match &program.kind {
                    Kind::Wine { prefix, .. } => alloc::vec![
                        format!("Программа Windows в префиксе {prefix}"),
                        String::from("Сначала её деинсталлятор в Wine, потом поиск следов:"),
                        String::from("каталог программы, AppData, ярлыки, ключи реестра префикса."),
                        String::from("Что удалить из найденного — выберете флажками."),
                    ],
                    _ => alloc::vec![
                        format!("{} {} · /opt/{} · {}", program.kind_text(), program.version, program.name, size_text(program.bytes)),
                        String::from("Пакет снимет pkg remove (нужно подтверждение администратора),"),
                        String::from("потом поиск следов: настройки, кэш, реестр, значки, /var, /etc."),
                        String::from("Что удалить из найденного — выберете флажками."),
                    ],
                };
                self.draw_card(ctx, s, area, &plan, &format!("Удалить «{}»?", program.caption), &lines, Some(("Удалить", "Отмена")));
            }
            Mode::Busy { title, lines } => {
                self.draw_list(ctx, s, &plan);
                self.draw_card(ctx, s, area, &plan, title, lines, None);
            }
            Mode::Done { title, lines } => {
                self.draw_list(ctx, s, &plan);
                self.draw_card(ctx, s, area, &plan, title, lines, Some(("Готово", "")));
            }
        }
        let status = if self.status.is_empty() {
            match &self.mode {
                Mode::List => String::from("Enter — удалить · Tab — сортировка · F3 — найти остатки · F5 — обновить"),
                Mode::Traces(_) => String::from("Удалённое уходит в корзину; ключи реестра — резервной копией туда же"),
                _ => String::new(),
            }
        } else {
            self.status.clone()
        };
        kit::status_bar(ctx, s, plan.status, &status);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: значения пришли от ядра в том виде, в каком их описывает договор.
    let args = unsafe { Args::new(argc, argv) };
    if args.get(1) == Some("--system") {
        let code = args.get(2).map_or(2, act::run_system);
        user_progs::exit(code);
    }
    let remove = (args.get(1) == Some("--remove")).then(|| args.get(2).unwrap_or("").to_string());
    let leftovers = args.get(1) == Some("--leftovers");
    let info = app::start(&SPEC);
    let scale = app::ui_scale(&info);
    let width = (940u32 * scale).min(info.screen_w);
    let height = (620u32 * scale).min(info.screen_h.saturating_sub(60u32 * scale)).max(460);
    app::run(&SPEC, &info, (width, height), move |_, _| {
        let mut wiz = Wiz::new();
        if let Some(name) = &remove {
            wiz.ask_remove_named(name);
        } else if leftovers {
            wiz.leftovers();
        }
        wiz
    })
}
