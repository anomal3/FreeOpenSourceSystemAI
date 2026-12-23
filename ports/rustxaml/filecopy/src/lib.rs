// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Окно «Копирование» на RustXaml (23.12): `/bin/filecopy СПИСОК`.
//!
//! Одно окно, как в Windows 11: что копируется и откуда, имя текущего
//! файла, полоса хода, скорость, сколько осталось, «Пауза» и «Отмена». Если
//! в папке назначения уже есть такое имя, окно спрашивает: заменить,
//! пропустить или оставить оба, и можно запомнить ответ для всех.
//!
//! Копирование - [`copyjob`], та же задача, что у «Файлов» без
//! окна. Короткое копирование (меньше секунды) кончается без окна: как в
//! Windows, окно появляется, только если работа идёт дольше мгновения.
//! Список - файлом, его стирает сам вызов: первая строка `c` или `m`
//! (перенос), вторая - папка назначения, третья и четвёртая - подписи мест
//! (откуда и куда), дальше пути источников по строке.
//!
//! `/bin/filecopy` - заглушка `#!/bin/rxapps`; `rxapps` выбирает программу по
//! её имени.

use std::time::Duration;

use rustxaml::TimerId;
use rustxaml::prelude::*;
use crate::job::{Answer, CopyJob, items_word, now_ms};

mod job;

/// Сколько копировать без окна (мс).
const QUIET_MS: u64 = 500;
/// Как часто окно двигает задачу (мс) и сколько копирует за один такт.
const TICK_MS: u64 = 50;
const SLICE_MS: u64 = 40;

#[derive(Default, PartialEq, Clone, ViewModel)]
struct CopyModel {
    verb: String,
    what: String,
    current: String,
    percent: f64,
    percent_text: String,
    speed: String,
    left_time: String,
    left_items: String,
    pause_text: String,
    show_ask: bool,
    show_progress: bool,
    ask_text: String,
    ask_new: String,
    ask_old: String,
    show_error: bool,
    error: String,
}

#[xaml("filecopy.xaml")]
struct CopyWindow {
    vm: CopyModel,
    job: Option<CopyJob>,
    timer: Option<TimerId>,
    /// Заголовок окна сейчас (меняется с процентом).
    caption: String,
}

/// Строка в журнал (стандартный вывод программы).
fn say(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

/// «6 Б, 23.12.2026 01:33» - размер и дата файла (UTC) для вопроса о замене.
fn describe(path: &str) -> String {
    let Ok(meta) = std::fs::metadata(path) else {
        return String::from("нет сведений");
    };
    let secs = meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    // Гражданская дата по дням от 1970 (алгоритм Говарда Хиннанта).
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{}, {day:02}.{month:02}.{year} {:02}:{:02}", mini_ui::transfer::size_text(meta.len()), rest / 3_600, rest % 3_600 / 60)
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Продвинуть задачу на такт: копировать, пока не выйдет время или не
/// встретится вопрос/ошибка/пауза.
fn step(job: &mut CopyJob) {
    let until = now_ms() + SLICE_MS;
    loop {
        job.meter.tick(now_ms(), job.done, job.paused || job.error.is_some());
        if !job.advance() || job.finished() || job.question.is_some() || job.error.is_some() {
            break;
        }
        // Медленный носитель стенда: один шаг на такт, ход виден.
        if job.slow {
            break;
        }
        if now_ms() >= until {
            break;
        }
    }
}

impl CopyWindow {
    fn project(&mut self) {
        let Some(job) = self.job.as_ref() else {
            return;
        };
        let now = now_ms();
        let (files_total, files_done) = job.files_count();
        let left = job.total.saturating_sub(job.done);
        let percent = if job.total == 0 { 100.0 } else { job.done as f64 * 100.0 / job.total as f64 };
        self.vm.verb = String::from(if job.remove_after.is_empty() { "Копирование" } else { "Перемещение" });
        self.vm.what = format!("{} {} {} из «{}» в «{}»", self.vm.verb, job.items, items_word(job.items), job.from, job.to);
        self.vm.current = if job.current.is_empty() { String::new() } else { format!("Имя: {}", job.current) };
        self.vm.percent = percent;
        self.vm.percent_text = format!("{:.0}% завершено", percent);
        // В заголовке окна - ход: «19 % - Копирование» (только когда процент сменился).
        let caption = format!("Copying\x1f{:.0} % \u{2014} {}", percent, self.vm.verb);
        if self.caption != caption {
            self.window.set_title(&caption);
            self.caption = caption;
        }
        self.vm.speed = match job.meter.speed() {
            Some(bps) if !job.paused && job.error.is_none() => format!("Скорость: {}/с", mini_ui::transfer::size_text(bps)),
            _ => String::new(),
        };
        self.vm.left_time = match job.meter.left_ms(now, job.done, left) {
            _ if job.paused => String::from("Пауза"),
            Some(ms) => format!("Осталось времени: {}", mini_ui::transfer::time_left(ms)),
            None => String::from("Осталось времени: подсчёт…"),
        };
        self.vm.left_items = format!(
            "Осталось элементов: {} из {} ({})",
            files_total.saturating_sub(files_done),
            files_total,
            mini_ui::transfer::size_text(left)
        );
        self.vm.pause_text = String::from(if job.error.is_some() {
            "Пропустить"
        } else if job.paused {
            "Продолжить"
        } else {
            "Пауза"
        });
        match job.question.as_deref() {
            Some(path) => {
                self.vm.show_ask = true;
                self.vm.ask_text = format!("Файл «{}» уже есть в «{}». Заменить его?", name_of(path), job.to);
                // Что сравниваем: размер и дата нового и старого файла (как в Windows).
                self.vm.ask_new = format!("Новый:   {}", describe(job.question_from.as_deref().unwrap_or("")));
                self.vm.ask_old = format!("Старый: {}", describe(path));
            }
            None => self.vm.show_ask = false,
        }
        // Пока ждём ответа - ни хода, ни скорости, ни «Паузы».
        self.vm.show_progress = !self.vm.show_ask;
        self.vm.show_error = job.error.is_some() && job.question.is_none();
        self.vm.error = job.error.clone().unwrap_or_default();
    }

    /// Один такт: задача идёт, окно обновляется; конец - окно закрывается.
    fn tick(&mut self) {
        let Some(job) = self.job.as_mut() else {
            return;
        };
        step(job);
        if job.finished() {
            let mut job = self.job.take().expect("задача есть: только что ею пользовались");
            job.finish();
            say(&format!("files: pasted {} item(s) into {}", job.items, job.dest));
            self.window.close();
            return;
        }
        self.project();
    }

    fn answer(&mut self, answer: Answer) {
        let all = self.for_all.is_checked();
        if let Some(job) = self.job.as_mut() {
            job.answer(answer, all);
            say(&format!("filecopy: {answer:?}{}", if all { " for all" } else { "" }));
        }
        self.project();
    }

    fn cancel(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.cancel();
            say("files: copying cancelled");
        }
    }
}

pub fn main(args: Vec<String>) {
    let Some(file) = args.first().filter(|file| !file.is_empty()) else {
        say("filecopy: needs a list file");
        std::process::exit(2);
    };
    let text = std::fs::read_to_string(file).ok();
    let _ = std::fs::remove_file(file);
    let Some(text) = text else {
        say(&format!("filecopy: cannot read {file}"));
        std::process::exit(2);
    };
    let mut lines = text.lines();
    let cut = lines.next() == Some("m");
    let dir = lines.next().unwrap_or("").to_string();
    let from = lines.next().unwrap_or("").to_string();
    let to = lines.next().unwrap_or("").to_string();
    let paths: Vec<String> = lines.filter(|line| line.starts_with('/')).map(String::from).collect();
    if dir.is_empty() || paths.is_empty() {
        say("filecopy: nothing to copy");
        std::process::exit(2);
    }
    let (job, moved) = CopyJob::plan(&paths, &dir, cut, from, to);
    let Some(mut job) = job else {
        say(&format!("files: pasted {moved} item(s) into {dir}"));
        std::process::exit(0);
    };
    say(&format!("files: copying {} item(s), {} byte(s) into {dir}", paths.len(), job.total));
    // Без окна - пока коротко: меньше секунды и без вопроса (медленный
    // носитель стенда - сразу с окном).
    let until = now_ms() + QUIET_MS;
    while !job.slow && !job.finished() && job.error.is_none() && job.question.is_none() && now_ms() < until {
        job.advance();
    }
    if job.finished() {
        job.finish();
        say(&format!("files: pasted {} item(s) into {}", job.items, job.dest));
        std::process::exit(0);
    }
    let mut window = CopyWindow::load();
    window.job = Some(job);
    window.project();
    // Имя для стенда и подпись в заголовке (`Имя\x1fПодпись`), как у «Панели управления».
    window.window.set_title(if cut { "Copying\x1fПеремещение" } else { "Copying\x1fКопирование" });
    if let Err(error) = App::new().run(window) {
        say(&format!("filecopy: FAILED {error}"));
        std::process::exit(1);
    }
    say("filecopy: closing");
}

impl CopyWindow {
    fn loaded(&mut self, _: &RoutedArgs) {
        self.tick();
        self.timer = Some(self.window.every(Duration::from_millis(TICK_MS), |me: &mut CopyWindow| me.tick()));
    }

    fn replace_click(&mut self, _: &RoutedArgs) {
        self.answer(Answer::Replace);
    }

    fn skip_click(&mut self, _: &RoutedArgs) {
        self.answer(Answer::Skip);
    }

    fn both_click(&mut self, _: &RoutedArgs) {
        self.answer(Answer::Both);
    }

    /// «Пауза», «Продолжить», а после ошибки - «Пропустить» (файл, на котором встала задача).
    fn pause_click(&mut self, _: &RoutedArgs) {
        if let Some(job) = self.job.as_mut() {
            let failed = job.error.is_some();
            job.toggle_pause();
            say(&if failed { String::from("files: file skipped") } else { format!("files: copying {}", if job.paused { "paused" } else { "resumed" }) });
        }
        self.project();
    }

    fn cancel_click(&mut self, _: &RoutedArgs) {
        self.cancel();
        self.window.close();
    }

    /// Крестик - тоже отмена: недописанный файл не остаётся.
    fn closing(&mut self, _: &RoutedArgs) {
        self.cancel();
    }

    fn key(&mut self, e: &RoutedArgs) {
        // Вопрос о замене - с клавиатуры: Enter или З/R - заменить, П/S -
        // пропустить, О/B - оставить оба.
        if self.vm.show_ask {
            let name = e.key_name().to_uppercase();
            let answer = match (e.key(), name.as_str()) {
                (Some(Key::Enter), _) | (_, "R" | "З") => Some(Answer::Replace),
                (_, "S" | "П") => Some(Answer::Skip),
                (_, "B" | "О") => Some(Answer::Both),
                _ => None,
            };
            if let Some(answer) = answer {
                self.answer(answer);
                e.set_handled();
                return;
            }
        }
        if e.key() == Some(Key::Escape) {
            self.cancel_click(e);
            e.set_handled();
        }
    }
}
