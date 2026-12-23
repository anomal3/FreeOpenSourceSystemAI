// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Копирование и перенос кусками для окна «Копирование» (23.12).
//!
//! Поверх `std::fs`, без `user-progs`: окно - отдельная программа
//! `/bin/filecopy` в `rxapps`. Шаг - кусок по [`COPY_STEP`]; окно двигает
//! задачу по тактам своего таймера, «Пауза» и «Отмена» нажимаются между ними.
//!
//! Защиты: отмена стирает недописанный файл; медленный носитель (маркер
//! `/tmp/.files-slow-copy`) идёт кусками по 16 КиБ; ошибка - остановка с
//! текстом, «Продолжить» пропускает файл.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

/// Шаг копирования: завести папку или скопировать файл.
pub enum Op {
    Dir(String),
    File { src: String, dst: String, size: u64 },
}

/// Ответ на вопрос «файл уже есть».
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    /// Заменить: новый файл пишется на место старого.
    Replace,
    /// Пропустить: назначение не меняется.
    Skip,
    /// Оставить оба: новый получает имя «… — копия».
    Both,
}

/// Сколько байт копировать за такт.
pub const COPY_STEP: usize = 512 * 1024;

/// Миллисекунды от старта программы (для истории скорости).
pub fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Задача копирования (или переноса между томами).
pub struct CopyJob {
    ops: Vec<Op>,
    next: usize,
    /// Открытые файлы текущего шага: откуда и куда.
    files: Option<(File, File)>,
    pub total: u64,
    pub done: u64,
    pub paused: bool,
    /// Перенос: что стереть, когда всё скопировано.
    pub remove_after: Vec<String>,
    pub items: usize,
    /// Подписи мест (для текста окна): откуда и куда.
    pub from: String,
    pub to: String,
    /// Папка назначения (полный путь).
    pub dest: String,
    /// Имя файла, который сейчас копируется.
    pub current: String,
    /// Ошибка, на которой задача стоит: «Продолжить» пропустит файл.
    pub error: Option<String>,
    /// Вопрос о замене: путь файла в папке назначения, который уже есть.
    pub question: Option<String>,
    /// Откуда копируется файл, о котором вопрос (для сравнения размера и даты).
    pub question_from: Option<String>,
    pending: Option<Answer>,
    policy: Option<Answer>,
    /// История скорости (окно берёт из неё «Скорость» и «Осталось времени»).
    pub meter: mini_ui::transfer::Meter,
    /// Медленный носитель: шаги по 16 КиБ.
    pub slow: bool,
}

impl CopyJob {
    /// Копирование (`cut` - перенос) `paths` в `dir`. Переименования на том
    /// же томе делаются сразу (их число - во втором значении), остальное -
    /// задача; `None` - копировать нечего.
    pub fn plan(paths: &[String], dir: &str, cut: bool, from: String, to: String) -> (Option<CopyJob>, usize) {
        let mut ops = Vec::new();
        let mut remove_after = Vec::new();
        let mut moved = 0usize;
        for src in paths {
            let name = src.rsplit('/').next().unwrap_or(src).to_string();
            if cut && parent_of(src) == dir {
                continue;
            }
            // Копия в той же папке получает «— копия»; в другую - то же имя,
            // и если его там нет - тогда и вопрос при шаге.
            let dst = if parent_of(src) == dir { unique_name(dir, &name) } else { join(dir, &name) };
            if cut && !exists(&dst) && fs::rename(src, &dst).is_ok() {
                moved += 1;
                continue;
            }
            expand(src, &dst, &mut ops, 0);
            if cut {
                remove_after.push(src.clone());
            }
        }
        if ops.is_empty() {
            return (None, moved);
        }
        let total = ops.iter().map(|op| if let Op::File { size, .. } = op { *size } else { 0 }).sum();
        let job = CopyJob {
            ops,
            next: 0,
            files: None,
            total,
            done: 0,
            paused: false,
            remove_after,
            items: paths.len(),
            from,
            to,
            dest: String::from(dir),
            current: String::new(),
            error: None,
            question: None,
            question_from: None,
            pending: None,
            policy: None,
            meter: mini_ui::transfer::Meter::new(now_ms()),
            slow: Path::new("/tmp/.files-slow-copy").exists(),
        };
        (Some(job), moved)
    }

    /// Всё скопировано.
    pub fn finished(&self) -> bool {
        self.next >= self.ops.len()
    }

    /// Ответ на вопрос о замене. `all` - на все следующие совпадения.
    pub fn answer(&mut self, answer: Answer, all: bool) {
        if self.question.take().is_some() {
            if all {
                self.policy = Some(answer);
            } else {
                self.pending = Some(answer);
            }
        }
    }

    /// Кусок копирования. `true` - перерисовать.
    pub fn advance(&mut self) -> bool {
        if self.paused || self.error.is_some() || self.question.is_some() || self.finished() {
            return false;
        }
        let mut budget = if self.slow { 16 * 1024 } else { COPY_STEP };
        let mut buffer = vec![0u8; 64 * 1024];
        while budget > 0 {
            let Some(op) = self.ops.get(self.next) else {
                break;
            };
            match op {
                Op::Dir(dst) => {
                    if let Err(error) = fs::create_dir(dst) {
                        if error.kind() != std::io::ErrorKind::AlreadyExists {
                            self.error = Some(format!("Не создать папку {dst}: {}", error_text(&error)));
                            return true;
                        }
                    }
                    self.next += 1;
                }
                Op::File { src, dst, .. } => {
                    if self.files.is_none() {
                        // Имя уже есть в папке назначения - вопрос (или ответ, данный раньше).
                        if Path::new(dst).exists() {
                            match self.policy.or_else(|| self.pending.take()) {
                                None => {
                                    self.question_from = Some(src.clone());
                                    self.question = Some(dst.clone());
                                    return true;
                                }
                                Some(Answer::Skip) => {
                                    self.next += 1;
                                    continue;
                                }
                                Some(Answer::Both) => {
                                    let name = dst.rsplit('/').next().unwrap_or(dst).to_string();
                                    let fresh = unique_name(&parent_of(dst), &name);
                                    if let Some(Op::File { dst, .. }) = self.ops.get_mut(self.next) {
                                        *dst = fresh;
                                    }
                                    continue;
                                }
                                Some(Answer::Replace) => {}
                            }
                        }
                        self.current = src.rsplit('/').next().unwrap_or(src).to_string();
                        let from = match File::open(src) {
                            Ok(file) => file,
                            Err(error) => {
                                self.error = Some(format!("Не открыть {src}: {}", error_text(&error)));
                                return true;
                            }
                        };
                        let to = match File::create(dst) {
                            Ok(file) => file,
                            Err(error) => {
                                self.error = Some(format!("Не записать {dst}: {}", error_text(&error)));
                                return true;
                            }
                        };
                        self.files = Some((from, to));
                    }
                    let Some((from, to)) = self.files.as_mut() else {
                        return true;
                    };
                    let want = budget.min(buffer.len());
                    let got = match from.read(&mut buffer[..want]) {
                        Ok(got) => got,
                        Err(error) => {
                            self.error = Some(format!("Ошибка чтения {}: {}", self.current, error_text(&error)));
                            return true;
                        }
                    };
                    if got == 0 {
                        self.files = None;
                        self.next += 1;
                        continue;
                    }
                    if let Err(error) = to.write_all(&buffer[..got]) {
                        self.error = Some(format!("Ошибка записи {}: {}", self.current, error_text(&error)));
                        return true;
                    }
                    self.done += got as u64;
                    budget = budget.saturating_sub(got);
                }
            }
        }
        true
    }

    /// Пауза; после ошибки - «Пропустить» (файл, на котором встала задача).
    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused && self.error.is_none();
        if self.error.is_some() {
            self.error = None;
            self.files = None;
            self.next += 1;
        }
    }

    /// Всё скопировано: перенос стирает источники.
    pub fn finish(&mut self) {
        for src in std::mem::take(&mut self.remove_after) {
            remove_tree(&src);
        }
    }

    /// Отмена: открытое закрыть, недописанный файл стереть.
    pub fn cancel(&mut self) {
        if self.files.take().is_some() {
            if let Some(Op::File { dst, .. }) = self.ops.get(self.next) {
                let _ = fs::remove_file(dst);
            }
        }
    }

    /// Файлов всего и уже скопировано (для «Осталось элементов»).
    pub fn files_count(&self) -> (usize, usize) {
        let total = self.ops.iter().filter(|op| matches!(op, Op::File { .. })).count();
        let done = self.ops.iter().take(self.next).filter(|op| matches!(op, Op::File { .. })).count();
        (total, done)
    }
}

/// Путь есть (файл, папка, ссылка).
fn exists(path: &str) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Путь в папке.
pub fn join(dir: &str, name: &str) -> String {
    if dir == "/" { format!("/{name}") } else { format!("{dir}/{name}") }
}

/// Папка, в которой лежит путь.
pub fn parent_of(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => String::from("/"),
        Some(index) => path[..index].to_string(),
    }
}

/// Свободное имя в папке: `имя`, потом `имя — копия`, `имя — копия (2)`.
pub fn unique_name(dir: &str, name: &str) -> String {
    let first = join(dir, name);
    if !exists(&first) {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(at) if at > 0 => (&name[..at], &name[at..]),
        _ => (name, ""),
    };
    for attempt in 1..1000u32 {
        let candidate = if attempt == 1 { format!("{stem} — копия{ext}") } else { format!("{stem} — копия ({attempt}){ext}") };
        let path = join(dir, &candidate);
        if !exists(&path) {
            return path;
        }
    }
    first
}

/// Разложить копирование `src` в `dst` на шаги.
fn expand(src: &str, dst: &str, ops: &mut Vec<Op>, depth: u32) {
    let Ok(meta) = fs::metadata(src) else {
        return;
    };
    if meta.is_dir() {
        ops.push(Op::Dir(dst.to_string()));
        if depth > 64 {
            return;
        }
        if let Ok(entries) = fs::read_dir(src) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                expand(&join(src, &name), &join(dst, &name), ops, depth + 1);
            }
        }
    } else {
        ops.push(Op::File { src: src.to_string(), dst: dst.to_string(), size: meta.len() });
    }
}

/// Стереть путь вместе с содержимым.
fn remove_tree(path: &str) {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            let _ = fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = fs::remove_file(path);
        }
        Err(_) => {}
    }
}

/// Текст ошибки по-русски.
pub fn error_text(error: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match error.kind() {
        NotFound => String::from("нет такого файла"),
        PermissionDenied => String::from("нет прав"),
        AlreadyExists => String::from("такое имя уже есть"),
        StorageFull => String::from("нет места"),
        _ => format!("{error}"),
    }
}

/// «элемент» / «элемента» / «элементов».
pub fn items_word(n: usize) -> &'static str {
    match (n % 10, n % 100) {
        (1, rem) if rem != 11 => "элемент",
        (2..=4, rem) if !(12..=14).contains(&rem) => "элемента",
        _ => "элементов",
    }
}
