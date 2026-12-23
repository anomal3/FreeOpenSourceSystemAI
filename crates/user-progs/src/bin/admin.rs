//! Меню Win+X и прежнее имя «Панели управления» (фаза П3, 20.11; 23.12).
//!
//! До 23.12 здесь был центр «Администрирование». Его заменила «Панель
//! управления» (`/bin/control`, `ports/rustxaml/control`): `/bin/admin` без
//! аргументов открывает её, так что старые ярлыки, автозагрузка и привычка
//! работают.
//!
//! # Win+X
//!
//! `admin --winx` — меню опытного пользователя у кнопки «Пуск», как Win+X в
//! Windows: короткий список самого нужного (стол запускает его по Win+X).
//! Пункт открывается, меню закрывается; Esc — закрыть.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use mini_ui::draw;
use mini_ui::iconset::{self, Fi};
use mini_ui::paint::{self, Ctx, RowState};
use mini_ui::typeface::Role;
use mini_ui::{Rect, Surface, theme};
use user_progs::app::{self, App, Spec};
use user_progs::{Args, WIN_KEY_DOWN, WIN_KEY_HOME, WIN_KEY_UP, kernel_command, println, spawn};

const WINX_SPEC: Spec = Spec { name: "admin", title: "Power User Menu", period_ms: 5_000 };

const ENTER: u32 = '\n' as u32;
const ESCAPE: u32 = 0x1B;

/// Куда ведёт пункт.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Go {
    /// Программа из `/bin` с хвостом команды.
    Prog(&'static str),
    /// Страница «Параметров» стола (`ui open settings <страница>`).
    Page(&'static str),
    /// Окно стола: `terminal`.
    Window(&'static str),
}

/// Пункты: подпись, значок, куда; `None` — черта. Порядок — как в Windows 11.
static WINX: [Option<(&str, Fi, Go)>; 16] = [
    Some(("Программы и компоненты", Fi::Package, Go::Prog("appwiz"))),
    Some(("Электропитание", Fi::Power, Go::Page("power"))),
    Some(("Журнал событий", Fi::FileText, Go::Prog("eventlog"))),
    Some(("Система", Fi::Info, Go::Page("about"))),
    Some(("Диспетчер устройств", Fi::Layers, Go::Prog("devmgr"))),
    Some(("Сетевые подключения", Fi::NetworkWired, Go::Prog("ncpa"))),
    Some(("Управление дисками", Fi::Drive, Go::Prog("compmgmt --page disks"))),
    Some(("Управление компьютером", Fi::Laptop, Go::Prog("compmgmt"))),
    Some(("Панель управления", Fi::ShieldAdmin, Go::Prog("control"))),
    None,
    Some(("Терминал", Fi::Terminal, Go::Window("terminal"))),
    Some(("Диспетчер задач", Fi::Cpu, Go::Prog("taskmgr"))),
    None,
    Some(("Параметры", Fi::Sliders, Go::Page("home"))),
    Some(("Файлы", Fi::Folder, Go::Prog("files"))),
    Some(("Выполнить", Fi::OpenTerminal, Go::Prog("run"))),
];

/// Открыть пункт.
fn open(caption: &str, go: Go) {
    match go {
        Go::Prog(command) => {
            let line = format!("/bin/{command}");
            let id = spawn(&line);
            if id < 0 {
                println(&format!("admin: cannot start '{line}': {id}"));
            } else {
                println(&format!("admin: open '{caption}' -> started '{line}' as {id}"));
            }
        }
        Go::Page(page) => desktop(caption, &format!("ui open settings {page}")),
        Go::Window(window) => desktop(caption, &format!("ui open {window}")),
    }
}

/// Окно стола по просьбе `ui open …`.
fn desktop(caption: &str, request: &str) {
    let mut buffer = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let got = kernel_command(request, &mut buffer);
    if got < 0 {
        println(&format!("admin: '{request}' refused: {got}"));
        return;
    }
    let answer = String::from_utf8_lossy(&buffer[..got as usize]).trim().to_string();
    println(&format!("admin: open '{caption}' -> {answer}"));
}

// ---------------------------------------------------------------------------
// Меню Win+X
// ---------------------------------------------------------------------------

const WINX_ROW: u32 = 34;
const WINX_SEP: u32 = 13;
const WINX_PAD: u32 = 8;

struct WinX {
    selected: usize,
    hover: Option<usize>,
    done: bool,
}

impl WinX {
    fn new() -> Self {
        println(&format!("admin: win+x menu ready, {} item(s)", WINX.iter().flatten().count()));
        Self { selected: 0, hover: None, done: false }
    }

    fn rows(ctx: Ctx, area: Rect) -> Vec<(usize, Rect)> {
        let mut y = area.y + ctx.px(WINX_PAD) as i32;
        let mut out = Vec::new();
        for (index, entry) in WINX.iter().enumerate() {
            if entry.is_some() {
                let h = ctx.px(WINX_ROW);
                out.push((index, Rect::new(area.x + ctx.px(6) as i32, y, area.w.saturating_sub(ctx.px(12)), h)));
                y += h as i32;
            } else {
                y += ctx.px(WINX_SEP) as i32;
            }
        }
        out
    }

    fn height() -> u32 {
        WINX.iter().map(|entry| if entry.is_some() { WINX_ROW } else { WINX_SEP }).sum::<u32>() + WINX_PAD * 2
    }

    fn step(&mut self, forward: bool) {
        let count = WINX.len();
        let mut at = self.selected;
        for _ in 0..count {
            at = if forward { (at + 1) % count } else { (at + count - 1) % count };
            if WINX[at].is_some() {
                break;
            }
        }
        self.selected = at;
    }

    fn activate(&mut self, index: usize) {
        if let Some(Some((caption, _, go))) = WINX.get(index) {
            println(&format!("admin: win+x '{caption}'"));
            open(caption, *go);
            self.done = true;
        }
    }
}

impl App for WinX {
    fn key(&mut self, code: u32) -> bool {
        match code {
            ENTER => self.activate(self.selected),
            ESCAPE => {
                println("admin: win+x closed");
                self.done = true;
            }
            WIN_KEY_DOWN => self.step(true),
            WIN_KEY_UP => self.step(false),
            WIN_KEY_HOME => self.selected = 0,
            _ => return false,
        }
        true
    }

    fn click(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        if let Some((index, _)) = Self::rows(ctx, area).into_iter().find(|(_, rect)| rect.contains(x, y)) {
            self.selected = index;
            self.activate(index);
            return true;
        }
        false
    }

    fn hover(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        let hover = Self::rows(ctx, area).into_iter().find(|(_, rect)| rect.contains(x, y)).map(|(index, _)| index);
        let changed = hover != self.hover;
        self.hover = hover;
        changed
    }

    fn leave(&mut self) -> bool {
        self.hover.take().is_some()
    }

    fn wants_quit(&self) -> bool {
        self.done
    }

    fn quits_on_q(&self) -> bool {
        false
    }

    fn resizable(&self) -> bool {
        false
    }

    fn window_style(&self) -> u32 {
        // 29.11: a click outside or the focus leaving closes it, as a menu.
        user_abi::WIN_STYLE_DIALOG | user_abi::WIN_STYLE_AT_START | user_abi::WIN_STYLE_TRANSIENT
    }

    fn title(&self) -> Option<String> {
        Some(String::from("Power User Menu\x1fБыстрое меню"))
    }

    fn draw(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        let p = ctx.palette;
        s.fill(area, theme::window_bg());
        let mut last_bottom = area.y + ctx.px(WINX_PAD) as i32;
        for (index, rect) in Self::rows(ctx, area) {
            // Черта на месте пропуска.
            if rect.y > last_bottom + ctx.px(4) as i32 {
                let mid = last_bottom + (rect.y - last_bottom) / 2;
                draw::hline(s, area.x + ctx.px(14) as i32, mid, area.w.saturating_sub(ctx.px(28)), p.line2.color, p.line2.alpha);
            }
            last_bottom = rect.bottom();
            let Some(Some((caption, icon, _))) = WINX.get(index) else { continue };
            let state = if index == self.selected { RowState::Selected } else if self.hover == Some(index) { RowState::Hover } else { RowState::Idle };
            paint::row(ctx, s, rect, state);
            let g = ctx.px(16);
            iconset::draw(s, *icon, rect.x + ctx.px(12) as i32, rect.y + (rect.h - g) as i32 / 2, g, if index == self.selected { p.acc_ink } else { p.ink3 }, 255);
            let lx = rect.x + ctx.px(40) as i32;
            paint::text_clipped(ctx, s, Role::Body, lx, paint::baseline(ctx, Role::Body, rect), (rect.right() - lx).max(0) as u32, caption, p.ink);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: значения пришли от ядра в `_start`.
    let args = unsafe { Args::new(argc, argv) };
    // 29.11: `admin --settings <страница>` — straight to a page of
    // «Параметры» (the button of the remote desktop notification).
    if args.get(1) == Some("--settings") {
        let mut buffer = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
        let request = format!("ui open settings {}", args.get(2).unwrap_or("home"));
        kernel_command(&request, &mut buffer);
        user_progs::exit(0);
    }
    let winx = (1..args.len()).any(|index| args.get(index) == Some("--winx"));
    if winx {
        let info = app::start(&WINX_SPEC);
        let scale = app::ui_scale(&info);
        let width = (300u32 * scale).min(info.screen_w);
        let height = (WinX::height() * scale).min(info.screen_h);
        // At the Start button from the first frame, as «Выполнить» (23.12).
        app::open_style(user_abi::WIN_STYLE_DIALOG | user_abi::WIN_STYLE_AT_START | user_abi::WIN_STYLE_TRANSIENT);
        app::run(&WINX_SPEC, &info, (width, height), |_, _| WinX::new())
    }
    // The former name of «Панель управления» (23.12).
    let id = spawn("/bin/control");
    println(&format!("admin: '/bin/control' started as {id}"));
    user_progs::exit(i64::from(id < 0))
}
