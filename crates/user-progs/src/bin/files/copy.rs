//! «Копирование» — отдельное окно (14.12): `files --copy СПИСОК`.
//!
//! Роман (0.9.1251, п.19): файл из сетевой папки (SMB), брошенный на стол,
//! вешал «Файлы», окно «(Не отвечает)», помогало только «Завершить».
//! Копирование шло кусками в цикле окна «Файлов» (программа однопоточная), а
//! чтение с общей папки отвечает медленно — окно не успевало читать события.
//! Теперь, как в Windows, копирование — своя задача со своим окном: ход,
//! пауза, отмена; «Файлы» и стол его не ждут.
//!
//! СПИСОК — файл: первая строка `c` (копировать) или `m` (перенести), вторая
//! — папка назначения, дальше пути источников по строке. Файл стирается,
//! как только прочитан.

use super::*;

/// Паспорт окна: имя латиницей — для стенда.
const SPEC: Spec = Spec { name: "filecopy", title: "Copying", period_ms: 1_000 };

/// Размер окна в точках макета: карточка хода (`mini_ui::transfer`) с
/// подробностями.
const SIZE: (u32, u32) = (564, 372);

/// Сколько копировать без окна (мс).
const QUIET_MS: u64 = 1_000;

struct CopyWindow {
    job: Option<CopyJob>,
    expanded: bool,
    quit: bool,
    /// Где кнопки — сказано стенду.
    said: Cell<(i32, i32)>,
}

pub fn run(list: Option<&str>) -> ! {
    let Some(file) = list.filter(|file| !file.is_empty()) else {
        println("files: --copy needs a list file");
        user_progs::exit(2);
    };
    let text = read_small_limit(file, 256 * 1024);
    remove(file);
    let Some(text) = text else {
        println(&format!("files: --copy: cannot read {file}"));
        user_progs::exit(2);
    };
    let mut lines = text.lines();
    let cut = lines.next() == Some("m");
    let dir = lines.next().unwrap_or("").to_string();
    let paths: Vec<String> = lines.filter(|line| line.starts_with('/')).map(String::from).collect();
    if dir.is_empty() || paths.is_empty() {
        println("files: --copy: nothing to copy");
        user_progs::exit(2);
    }
    let (job, moved) = CopyJob::plan(&paths, &dir, cut, &home_dir());
    let Some(mut job) = job else {
        println(&format!("files: pasted {moved} item(s) into {dir}"));
        user_progs::exit(0);
    };
    println(&format!("files: copying {} item(s), {} byte(s) into {dir}", paths.len(), job.total));
    // Как в Windows: окно хода — только если копирование идёт дольше
    // мгновения; короткое кончается без окна (и фокус остаётся у «Файлов»).
    if !job.slow {
        let until = monotonic_ms() + QUIET_MS;
        while !job.finished() && job.error.is_none() && monotonic_ms() < until {
            job.advance();
        }
        if job.finished() {
            job.finish();
            println(&format!("files: pasted {} item(s) into {}", job.items, job.dest));
            user_progs::exit(0);
        }
    }
    let info = app::start(&SPEC);
    let size = app::window_size(&info, SIZE);
    app::run(&SPEC, &info, size, move |_, _| CopyWindow { job: Some(job), expanded: true, quit: false, said: Cell::new((i32::MIN, 0)) })
}

impl CopyWindow {
    fn plan(&self, ctx: Ctx, area: Rect) -> mini_ui::transfer::Plan {
        mini_ui::transfer::plan(ctx, area, self.expanded)
    }

    fn cancel(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.cancel();
        }
        println("files: copying cancelled");
        self.quit = true;
    }
}

impl App for CopyWindow {
    fn draw(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        s.fill(area, theme::window_bg());
        let plan = self.plan(ctx, area);
        if let Some(job) = &self.job {
            job.draw(ctx, s, &plan, self.expanded);
        }
        let centre = |r: Rect| (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2);
        if self.job.is_some() && self.said.get() != centre(plan.cancel) {
            self.said.set(centre(plan.cancel));
            for (name, rect) in [("toggle", plan.toggle), ("pause", plan.pause), ("cancel", plan.cancel)] {
                let (x, y) = centre(rect);
                println(&format!("files: progress {name} at {x},{y}"));
            }
        }
    }

    fn step(&mut self) -> bool {
        let Some(job) = self.job.as_mut() else {
            return false;
        };
        let sampled = job.meter.tick(monotonic_ms(), job.done, job.paused || job.error.is_some());
        let changed = job.advance();
        if job.finished() {
            job.finish();
            println(&format!("files: pasted {} item(s) into {}", job.items, job.dest));
            self.job = None;
            self.quit = true;
            return true;
        }
        sampled | changed
    }

    fn click(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        let plan = self.plan(ctx, area);
        if plan.toggle.contains(x, y) {
            self.expanded = !self.expanded;
            println(&format!("files: progress window {}", if self.expanded { "details shown" } else { "folded" }));
            return true;
        }
        if plan.pause.contains(x, y) {
            if let Some(job) = self.job.as_mut() {
                job.toggle_pause();
                println(&format!("files: copying {}", if job.paused { "paused" } else { "resumed" }));
            }
            return true;
        }
        if plan.cancel.contains(x, y) {
            self.cancel();
            return true;
        }
        false
    }

    fn key(&mut self, code: u32) -> bool {
        // Esc — «Отмена», как у окна копирования Windows.
        if code == ESCAPE {
            self.cancel();
            return true;
        }
        false
    }

    /// Крестик — тоже отмена: недописанный файл не остаётся.
    fn close_requested(&mut self) -> bool {
        if self.job.is_some() {
            self.cancel();
        }
        true
    }

    fn title(&self) -> Option<String> {
        // Без процентов: заголовок меняется редко (ход — в самом окне).
        let verb = if self.job.as_ref().is_some_and(|job| !job.remove_after.is_empty()) { "Перемещение" } else { "Копирование" };
        Some(String::from(verb))
    }

    fn wants_quit(&self) -> bool {
        self.quit
    }

    fn quits_on_q(&self) -> bool {
        false
    }

    fn resizable(&self) -> bool {
        false
    }
}
