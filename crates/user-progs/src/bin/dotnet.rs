//! `/bin/dotnet` — своя среда .NET (веха v0.7c, фаза N2).
//!
//! `dotnet /usr/share/dotnet/samples/hello.dll` запускает сборку, собранную
//! обычным `dotnet build` на Windows, без переделки. Программа — обёртка:
//! прочитать файл, отдать его интерпретатору (`clr-vm`), напечатать итог. Всё
//! исполнение в крейте, и тот же код в `cargo xtask clr-check` сравнивается с
//! настоящим `dotnet` на тех же сборках.
//!
//! # Что пишет в журнал
//!
//! Дескриптор 2: `dotnet: <файл>: N bytes, T type(s), M method(s)` при загрузке
//! и `dotnet: <файл>: Main returned C after K instruction(s), O object(s)` по
//! завершении — по этим строкам стенд и проверяет, что программа не просто
//! что-то напечатала, а дошла до конца. Отказ среды — `dotnet: error: …` с
//! полным именем того, чего не хватило.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use clr_vm::{FileKind, GlyphBitmap, Host, IoError, Vm, WindowEvent, WindowPixels, WindowRect};
use mini_ui::typeface::{self, Face, Role};
use mini_ui::{Color, Rect, Surface};
use user_abi::{CLOCK_MONOTONIC, CLOCK_REALTIME};
use user_progs::{
    Args, Dirent, ERR_AGAIN, KIND_DIRECTORY, SEEK_END, SYSINFO_DARK, WIN_CLOSE, WIN_KEY, WIN_LEAVE, WIN_MOVE, WIN_POINTER, Window, clock, close,
    error, exit, file_size, heap_size, mkdir, monotonic_ms, nanosleep, open, open_write, print, read, readdir_raw, remove,
    rename, seek, sleep_ms, stat, sysinfo, uid, write,
};

/// Сколько ждать графики (фаза N6a) — как `user_progs::app`: стол поднимает ядро,
/// и программа, запущенная при загрузке, может его опередить.
const WAIT_GRAPHICS_MS: u64 = 10_000;

/// Сколько ждать окна у занятого стола — как `user_progs::app`.
const OPEN_WAIT_MS: u64 = 30_000;

/// Пауза между попытками.
const POLL_NS: u32 = 30_000_000;

/// Окно формы WinForms: окно ядра и поверхность поверх его страниц.
struct ProgramWindow {
    window: Window,
    surface: Surface,
    width: u32,
    height: u32,
    title: String,
    frames: u64,
}

/// Куча программы. Сборка, разобранные методы, кадры и все объекты программы
/// живут в ней; мегабайта, который достаётся остальным программам, не хватает.
const HEAP_BYTES: usize = 16 * 1024 * 1024;

/// Базовая библиотека своей среды: на неё разрешаются ссылки программы на
/// `System.Runtime` и `System.Console` (фаза N3a).
const CORELIB: &str = "/usr/share/dotnet/FreeOs.CoreLib.dll";

/// Самая большая сборка, которую программа читает.
///
/// Двести пятьдесят шесть мегабайт — половина того, что задаче полагается по
/// запросу (`MMAP_MAX_BYTES` в ядре): сборка читается в кучу целиком, и
/// вторая половина остаётся самой программе. Было четыре мегабайта — с запасом
/// от нашей CoreLib в полмегабайта; Роман: «программы могут быть большие».
const FILE_MAX: usize = 256 * 1024 * 1024;

/// Код выхода, когда среда не довела программу до конца.
///
/// 134 — «прервано», как у процесса, получившего `SIGABRT`: ноль и единица
/// заняты кодами, которые программа вправе вернуть сама.
const RUNTIME_FAILED: i64 = 134;

/// Стандартный вывод программы — терминал, файлы — файловая система FreeOS
/// (фаза N5a), часы — часы ядра (фаза N5b).
///
/// Текущий каталог программы (14.12) - каталог вкладки терминала, из
/// которой её запустили (`SYSTEXT_CWD`: `cd /opt/x && dotnet X.dll`); у
/// запущенной со стола его нет, и тогда это домашний каталог пользователя (см.
/// [`home_directory`]). От него считаются относительные пути.
struct Console {
    dir: String,
    /// Смещение местного времени из строки `timezone=` настроек, минуты.
    offset_minutes: i32,
    /// Окна форм по номерам, которые видит C#; закрытое — `None`.
    windows: Vec<Option<ProgramWindow>>,
    /// Шрифт форм, когда графика уже приготовлена.
    face: Option<&'static Face>,
    /// Масштаб стола, под который выбран `face`, и когда его сверяли (мс):
    /// масштаб меняется на ходу (20.11), и шрифт форм идёт за ним.
    scale: mini_ui::Scale,
    scale_checked: u64,
    /// Имя программы без `.dll` — заголовок окна, которому C# не дал своего.
    program: String,
    /// Окна выбора файла (20.11, `/bin/filedlg`) по номерам, которые видит C#.
    dialogs: Vec<Option<user_progs::filedlg::Dialog>>,
    /// Начатая, но не законченная строка вывода.
    ///
    /// `Console.Write` за `Console.Write` уходили ядру отдельными `write`, и
    /// строку, собранную из нескольких, разрывал вывод соседней задачи:
    /// `blend: 128,0,0,255init: started 'sshd' as #14` (полный прогон 15.10).
    /// Атомарен один `write`, поэтому ядру уходят только целые строки — как у
    /// stdout в Unix, буферизованного по строкам.
    pending: String,
}

impl Console {
    /// Отдать ядру начатую строку, не дожидаясь её конца: перед паузой, перед
    /// ожиданием окна и на выходе, иначе подсказка без перевода строки молчала бы.
    fn flush_out(&mut self) {
        if !self.pending.is_empty() {
            print(&self.pending);
            self.pending.clear();
        }
    }

    /// Приготовить рисование при первом окне: формат точки, тема и шрифт.
    /// `None` — графики у машины нет.
    fn graphics(&mut self) -> Option<&'static Face> {
        if let Some(face) = self.face {
            // Свой цикл, не `app::run`: масштаб стола сверяется здесь, не
            // чаще раза в секунду — следующая перерисовка формы уже новым
            // кеглем (раскладка форм — в точках самой программы, как у
            // WinForms без AutoScale).
            let now = monotonic_ms();
            if now < self.scale_checked + 1000 {
                return Some(face);
            }
            self.scale_checked = now;
            let Some(info) = sysinfo() else { return Some(face) };
            let scale = user_progs::app::ui_scale(&info);
            if scale == self.scale {
                return Some(face);
            }
            self.scale = scale;
            let face = typeface::face(Role::Body, mini_ui::paint::Ctx::scaled(scale).tier);
            self.face = Some(face);
            error(&format!("dotnet: forms font follows ui scale {scale}\n"));
            return Some(face);
        }
        let deadline = monotonic_ms() + WAIT_GRAPHICS_MS;
        let info = loop {
            match sysinfo() {
                Some(info) if info.pixel_format != 0 && info.screen_w != 0 => break info,
                Some(_) if monotonic_ms() < deadline => {
                    nanosleep(0, POLL_NS);
                }
                _ => return None,
            }
        };
        mini_ui::use_raw_format(info.pixel_format);
        mini_ui::theme::set_dark(info.flags & SYSINFO_DARK != 0);
        self.scale = user_progs::app::ui_scale(&info);
        self.scale_checked = monotonic_ms();
        let face = typeface::face(Role::Body, mini_ui::paint::Ctx::scaled(self.scale).tier);
        self.face = Some(face);
        Some(face)
    }

    fn window_mut(&mut self, window: u32) -> Option<&mut ProgramWindow> {
        self.windows.get_mut(window as usize).and_then(Option::as_mut)
    }
}

impl Host for Console {
    fn write_out(&mut self, text: &str) {
        self.pending.push_str(text);
        if let Some(end) = self.pending.rfind('\n') {
            print(&self.pending[..=end]);
            self.pending.drain(..=end);
        }
    }

    fn current_dir(&mut self) -> String {
        self.dir.clone()
    }

    // `FossAi.Sdk` (10.12.2026): уведомления, сведения и сырой вызов.
    fn is_fossai(&mut self) -> bool {
        true
    }

    fn notify(&mut self, title: &str, body: &str) -> Option<u32> {
        self.flush_out();
        user_progs::notify_post_as(&self.program, title, body)
    }

    fn system_text(&mut self, key: u32) -> Option<String> {
        user_progs::system_text(key as usize)
    }

    fn raw_syscall(&mut self, number: i32, args: [i64; 3]) -> Option<i64> {
        let number = usize::try_from(number).ok()?;
        // SAFETY: это и есть «сырой» вызов: числа программа выбрала сама, ядро
        // проверяет адреса и права по таблицам этой задачи.
        Some(unsafe { user_progs::raw_syscall(number, args[0] as usize, args[1] as usize, args[2] as usize) })
    }

    fn read_file(&mut self, path: &str) -> Result<Vec<u8>, IoError> {
        if self.stat(path)?.0 == FileKind::Directory {
            return Err(IoError::WrongKind);
        }
        let fd = open(path);
        if fd < 0 {
            return Err(io_error(fd));
        }
        let size = file_size(fd);
        if size < 0 {
            close(fd);
            return Err(io_error(size));
        }
        let mut data = Vec::new();
        if data.try_reserve_exact(size as usize).is_err() {
            close(fd);
            return Err(IoError::Other);
        }
        data.resize(size as usize, 0);
        let mut filled = 0;
        while filled < data.len() {
            let got = read(fd, &mut data[filled..]);
            if got < 0 {
                close(fd);
                return Err(io_error(got));
            }
            if got == 0 {
                break;
            }
            filled += got as usize;
        }
        close(fd);
        data.truncate(filled);
        Ok(data)
    }

    fn write_file(&mut self, path: &str, data: &[u8], append: bool) -> Result<(), IoError> {
        if let Ok((FileKind::Directory, _)) = self.stat(path) {
            return Err(IoError::WrongKind);
        }
        let fd = open_write(path, true, !append);
        if fd < 0 {
            return Err(io_error(fd));
        }
        if append {
            let end = seek(fd, 0, SEEK_END);
            if end < 0 {
                close(fd);
                return Err(io_error(end));
            }
        }
        let mut written = 0;
        while written < data.len() {
            let count = write(fd, &data[written..]);
            if count <= 0 {
                close(fd);
                return Err(if count < 0 { io_error(count) } else { IoError::NoSpace });
            }
            written += count as usize;
        }
        let closed = close(fd);
        if closed < 0 { Err(io_error(closed)) } else { Ok(()) }
    }

    fn remove_file(&mut self, path: &str) -> Result<(), IoError> {
        if self.stat(path)?.0 == FileKind::Directory {
            return Err(IoError::WrongKind);
        }
        code(remove(path))
    }

    fn create_dir(&mut self, path: &str) -> Result<(), IoError> {
        code(mkdir(path, 0o755))
    }

    fn remove_dir(&mut self, path: &str) -> Result<(), IoError> {
        if self.stat(path)?.0 == FileKind::File {
            return Err(IoError::WrongKind);
        }
        code(remove(path))
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), IoError> {
        code(rename(from, to))
    }

    fn stat(&mut self, path: &str) -> Result<(FileKind, u64), IoError> {
        let mut info = user_abi::Stat::default();
        code(stat(path, &mut info))?;
        Ok((if info.kind == KIND_DIRECTORY { FileKind::Directory } else { FileKind::File }, info.size))
    }

    fn list_dir(&mut self, path: &str) -> Result<Vec<String>, IoError> {
        let fd = open(path);
        if fd < 0 {
            return Err(io_error(fd));
        }
        let mut names = Vec::new();
        loop {
            let mut entry = Dirent::default();
            let got = readdir_raw(fd, &mut entry);
            if got < 0 {
                close(fd);
                return Err(io_error(got));
            }
            if got == 0 {
                break;
            }
            let length = (entry.name_len as usize).min(entry.name.len());
            let name = String::from_utf8_lossy(&entry.name[..length]).into_owned();
            if name != "." && name != ".." {
                names.push(name);
            }
        }
        close(fd);
        Ok(names)
    }

    fn utc_now(&mut self) -> i64 {
        clock(CLOCK_REALTIME).map_or(0, |time| time.seconds as i64 * 10_000_000 + i64::from(time.nanos / 100))
    }

    fn local_offset_minutes(&mut self) -> i32 {
        self.offset_minutes
    }

    fn monotonic_nanos(&mut self) -> u64 {
        clock(CLOCK_MONOTONIC).map_or(0, |time| time.seconds * 1_000_000_000 + u64::from(time.nanos))
    }

    fn sleep(&mut self, milliseconds: u32) {
        self.flush_out();
        sleep_ms(u64::from(milliseconds));
    }

    fn processor_count(&mut self) -> u32 {
        sysinfo().map_or(1, |info| info.cpus.max(1))
    }

    fn window_open(&mut self, title: &str, width: u32, height: u32) -> Option<u32> {
        self.graphics()?;
        // Пустой заголовок ядро не принимает: у кнопки на панели задач должно быть
        // имя. Окно без заголовка — например, окно сообщения — называется
        // именем программы.
        let program = self.program.clone();
        let title = if title.is_empty() { program.as_str() } else { title };
        let deadline = monotonic_ms() + OPEN_WAIT_MS;
        let mut window = loop {
            match Window::open(title, width, height) {
                Ok(window) => break window,
                Err(code) if code != ERR_AGAIN || monotonic_ms() >= deadline => {
                    error(&format!("dotnet: window '{title}' was refused (code {code})\n"));
                    return None;
                }
                Err(_) => {
                    nanosleep(0, POLL_NS);
                }
            }
        };
        let base = window.pixels().as_mut_ptr();
        // SAFETY: страницы окна отображены ядром, пока живо `window`, а
        // поверхность лежит в той же структуре и умирает вместе с ним.
        let Some(surface) = (unsafe { Surface::from_raw(base, width, height) }) else {
            window.close();
            return None;
        };
        error(&format!("dotnet: window '{title}' opened, {width}x{height}\n"));
        self.windows.push(Some(ProgramWindow { window, surface, width, height, title: String::from(title), frames: 0 }));
        u32::try_from(self.windows.len() - 1).ok()
    }

    // Прозрачность не смешивается: форма N6a рисует непрозрачными кистями.
    fn window_fill(&mut self, window: u32, area: WindowRect, argb: u32) {
        let Some(target) = self.window_mut(window) else { return };
        let color = Color::rgb((argb >> 16) as u8, (argb >> 8) as u8, argb as u8);
        target.surface.fill(Rect::new(area.x, area.y, area.width, area.height), color);
    }

    // Отсечения у шрифта нет, поэтому оно честное, но снаружи: точки строки
    // вне элемента запоминаются до рисования и возвращаются после (фаза N7a —
    // текст, уехавший за край поля ввода, не ложится на соседей).
    fn window_text(&mut self, window: u32, x: i32, y: i32, text: &str, argb: u32, clip: WindowRect) {
        let Some(face) = self.graphics() else { return };
        let Some(target) = self.window_mut(window) else { return };
        let width = face.width(text) as i32;
        let height = i32::from(face.line);
        let clip_right = clip.x + clip.width as i32;
        let clip_bottom = clip.y + clip.height as i32;
        if x >= clip_right || y >= clip_bottom || x + width <= clip.x || y + height <= clip.y {
            return;
        }
        let mut saved = Vec::new();
        for py in y.max(0)..(y + height).min(target.height as i32) {
            for px in x.max(0)..(x + width).min(target.width as i32) {
                if px < clip.x || px >= clip_right || py < clip.y || py >= clip_bottom {
                    saved.push((px as u32, py as u32, target.surface.get(px as u32, py as u32)));
                }
            }
        }
        let color = Color::rgb((argb >> 16) as u8, (argb >> 8) as u8, argb as u8);
        typeface::draw(&mut target.surface, face, x, y, text, color, 255);
        for (px, py, pixel) in saved {
            target.surface.put(px, py, pixel);
        }
    }

    // Глиф шрифта форм четырьмя битами на точку (фаза N9c) — развёрнутый в
    // байты: растеризатору `System.Drawing` нужна маска, а не рисование в окно.
    fn glyph(&mut self, ch: char) -> Option<GlyphBitmap> {
        let face = self.graphics()?;
        let glyph = face.glyph(ch)?;
        let (width, height) = (u32::from(glyph.w), u32::from(glyph.h));
        let stride = usize::from(glyph.w).div_ceil(2);
        let mut coverage = Vec::new();
        coverage.try_reserve_exact(width as usize * height as usize).ok()?;
        for row in 0..usize::from(glyph.h) {
            for column in 0..usize::from(glyph.w) {
                let byte = face.coverage.get(glyph.off as usize + row * stride + column / 2).copied().unwrap_or(0);
                let level = if column % 2 == 0 { byte & 0x0F } else { byte >> 4 };
                coverage.push(level * 17);
            }
        }
        Some(GlyphBitmap {
            advance: u32::from(glyph.adv),
            left: i32::from(glyph.left),
            top: i32::from(glyph.top),
            width,
            height,
            coverage,
        })
    }

    fn text_width(&mut self, text: &str) -> u32 {
        self.graphics().map_or(text.chars().count() as u32 * 8, |face| face.width(text))
    }

    fn text_height(&mut self) -> u32 {
        self.graphics().map_or(16, |face| u32::from(face.line))
    }

    fn window_present(&mut self, window: u32) {
        let Some(target) = self.window_mut(window) else { return };
        // Отказ занятого стола — не сбой: следующая перерисовка покажет то же.
        if target.window.commit() >= 0 {
            target.frames += 1;
        }
    }

    fn window_event(&mut self, window: u32) -> Option<WindowEvent> {
        self.flush_out();
        let event = self.window_mut(window)?.window.next_event()?;
        match event.kind {
            WIN_KEY => Some(WindowEvent::Key { symbol: event.code, mods: event.x as u32, latin: event.y as u32 }),
            WIN_POINTER => Some(WindowEvent::Pointer { x: event.x, y: event.y, buttons: event.code }),
            WIN_MOVE => Some(WindowEvent::Move { x: event.x, y: event.y, buttons: event.code }),
            WIN_LEAVE => Some(WindowEvent::Leave),
            WIN_CLOSE => Some(WindowEvent::Close),
            _ => None,
        }
    }

    fn window_close(&mut self, window: u32) {
        let Some(slot) = self.windows.get_mut(window as usize) else { return };
        if let Some(ProgramWindow { window, surface, title, frames, .. }) = slot.take() {
            drop(surface);
            window.close();
            error(&format!("dotnet: window '{title}' closed after {frames} frame(s)\n"));
        }
    }

    // Точки окна для `System.Drawing` (фаза N9). Порядок байтов — тот, что
    // ядро назвало при первом окне (`graphics`); у окна без известного формата
    // точек не даём вовсе: растеризатор перепутал бы красный с синим.
    fn window_pixels(&mut self, window: u32) -> Option<WindowPixels<'_>> {
        let red_low = match mini_ui::format_code() {
            mini_ui::PIXEL_RGB => true,
            mini_ui::PIXEL_BGR => false,
            _ => return None,
        };
        let target = self.window_mut(window)?;
        let (width, height) = (target.width, target.height);
        Some(WindowPixels { pixels: target.window.pixels(), width, height, red_low })
    }

    // Окно выбора файла (20.11): отдельная программа `/bin/filedlg`, модальная
    // к окну формы. Запрос C# уже собрал строками договора.
    fn file_dialog_start(&mut self, request: &str, owner: Option<u32>) -> Option<u32> {
        let owner_id = owner.and_then(|window| self.window_mut(window)).map_or(0, |target| target.window.id());
        let (mut options, _, _) = user_progs::filedlg::parse_request(request);
        // Пустой фильтр C# — «все файлы».
        if options.filters.is_empty() {
            options.filters = alloc::vec![user_progs::filedlg::Filter::all()];
        }
        self.flush_out();
        match user_progs::filedlg::Dialog::start_owned(&options, owner_id, "dotnet") {
            Ok(dialog) => {
                let index = self.dialogs.iter().position(Option::is_none).unwrap_or(self.dialogs.len());
                if index == self.dialogs.len() {
                    self.dialogs.push(None);
                }
                self.dialogs[index] = Some(dialog);
                Some(index as u32)
            }
            Err(why) => {
                error(&format!("dotnet: file dialog failed: {why}\n"));
                None
            }
        }
    }

    fn file_dialog_poll(&mut self, dialog: u32) -> Option<Option<String>> {
        let Some(slot) = self.dialogs.get_mut(dialog as usize) else { return Some(None) };
        let Some(active) = slot.as_mut() else { return Some(None) };
        let outcome = active.poll()?;
        *slot = None;
        Some(match outcome {
            user_progs::filedlg::Outcome::Chosen(path) => Some(path),
            _ => None,
        })
    }

    fn window_resize(&mut self, window: u32, width: u32, height: u32) -> bool {
        let Some(target) = self.window_mut(window) else { return false };
        if target.width == width && target.height == height {
            return true;
        }
        if let Err(code) = target.window.resize(width, height) {
            error(&format!("dotnet: window '{}' kept its size, the resize was refused (code {code})\n", target.title));
            return false;
        }
        let base = target.window.pixels().as_mut_ptr();
        // SAFETY: как при открытии — страницы новой поверхности отображены ядром,
        // пока живо окно; прежняя поверхность заменяется, не будучи прочитана.
        let Some(surface) = (unsafe { Surface::from_raw(base, width, height) }) else { return false };
        target.surface = surface;
        target.width = width;
        target.height = height;
        error(&format!("dotnet: window '{}' resized to {width}x{height}\n", target.title));
        true
    }
}

/// Отказ ядра как отказ файловой операции среды.
fn io_error(code: i64) -> IoError {
    match code {
        user_abi::ERR_NOT_FOUND => IoError::NotFound,
        user_abi::ERR_EXISTS => IoError::Exists,
        user_abi::ERR_NOT_EMPTY => IoError::NotEmpty,
        user_abi::ERR_PERMISSION => IoError::Denied,
        user_abi::ERR_NO_SPACE => IoError::NoSpace,
        _ => IoError::Other,
    }
}

fn code(result: i64) -> Result<(), IoError> {
    if result < 0 { Err(io_error(result)) } else { Ok(()) }
}

/// Открытые настройки системы (`/etc/system.cfg`) текстом; нет файла — пусто.
fn system_settings() -> String {
    let Some(config) = user_progs::config_path("system.cfg") else { return String::new() };
    let Ok(data) = load(config.as_str()) else { return String::new() };
    String::from_utf8_lossy(&data).into_owned()
}

/// Домашний каталог того, от чьего имени запущена программа.
///
/// У `root` — `/root`. У пользователя — строка `home=` из настроек:
/// `/etc/passwd` закрыт от всех, кроме root (в нём отпечаток пароля), и
/// установщик нарочно дублирует имя и домашний каталог в открытых настройках.
/// Нет строки — корень.
fn home_directory(text: &str) -> String {
    if uid() == 0 {
        return String::from("/root");
    }
    for line in text.lines() {
        if let Some(home) = line.trim().strip_prefix("home=") {
            let home = home.trim();
            if home.starts_with('/') {
                return String::from(home);
            }
        }
    }
    String::from("/")
}

/// Стек среды: мегабайт вместо обычных 64 КиБ.
///
/// Загрузка типа в `clr-vm` рекурсивна по цепочке баз и полей-структур, по
/// 3–5 КиБ на уровень, и образец `objects` фазы N3a съедал около 90 КиБ —
/// `/bin/dotnet` снимался ядром на первой же сборке. Иерархии WinForms
/// (`Form` → … → `Object`, семь уровней) глубже. Мегабайт — с запасом на них и
/// на кадры AArch64, а тест `samples_fit_in_the_user_stack` в `clr-vm` держит
/// образцы в четверти этого.
const DOTNET_STACK_BYTES: usize = 1024 * 1024;

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // Первым делом, до любого выделения: и размер кучи, и место стека зависят
    // от того, что ещё ничего не выделено (см. `run_on_own_stack`).
    heap_size(HEAP_BYTES);
    let start = (argc, argv);
    let code = user_progs::run_on_own_stack(DOTNET_STACK_BYTES, run, core::ptr::from_ref(&start) as usize);
    error(&format!("dotnet: error: no memory for a {DOTNET_STACK_BYTES}-byte stack (code {code})\n"));
    exit(1)
}

/// Всё остальное — уже на стеке среды.
extern "C" fn run(start: usize) -> ! {
    // SAFETY: `start` — адрес пары в кадре `_start`, который не вернётся
    // никогда, так что пара жива до конца программы.
    let (argc, argv) = unsafe { *(start as *const (usize, *const *const u8)) };

    // SAFETY: значения пришли от ядра в том виде, в каком их описывает договор.
    let args = unsafe { Args::new(argc, argv) };
    // 21.12: `/bin/dotnet-lite` (the same file) and `dotnet --lite X.dll` are
    // always this runtime; plain `dotnet` hands everything (WinForms too, 22.12) over
    // to the real .NET of the `dotnet` component, when it is installed.
    let lite_name = args.get(0).is_some_and(|zero| zero.rsplit('/').next() == Some("dotnet-lite"));
    let first = if args.get(1) == Some("--lite") { 2 } else { 1 };
    if !lite_name && first == 1 {
        hand_over(&args);
    }
    let Some(given) = args.get(first) else {
        error("usage: dotnet <assembly.dll> [arguments]\n");
        exit(2)
    };
    // Каталог, откуда запустили (14.12): пусто - со стола (двойной щелчок по
    // `.dll`), там отказ виден только уведомлением.
    let cwd = user_progs::system_text(user_abi::SYSTEXT_CWD).unwrap_or_default();
    let from_desktop = cwd.is_empty();
    let settings = system_settings();
    let dir = if cwd.starts_with('/') { cwd } else { home_directory(&settings) };
    // `dotnet X.dll` - от текущего каталога (14.12: библиотеки искались в `/`).
    let full = absolute(given, &dir);
    let path = full.as_str();
    let name = path.rsplit('/').next().unwrap_or(path);

    let data = match load(path) {
        Ok(data) => data,
        Err(text) => fail(from_desktop, name, &format!("{path}: {text}")),
    };
    if !is_managed(&data) {
        fail(
            from_desktop,
            name,
            &format!("{path} is not a .NET assembly (no CLI header): a native library or program, /bin/dotnet runs only .NET"),
        );
    }

    let mut program_args = Vec::new();
    let mut index = first + 1;
    while let Some(arg) = args.get(index) {
        program_args.push(arg);
        index += 1;
    }

    let corelib = match load(CORELIB) {
        Ok(corelib) => corelib,
        Err(text) => {
            error(&format!("dotnet: error: {CORELIB}: {text}\n"));
            exit(1)
        }
    };

    // Пояс — тот же, что показывают часы стола: строка `timezone=` настроек.
    let console = Console {
        dir,
        offset_minutes: sysconf::timezone_minutes(&settings).unwrap_or(0),
        windows: Vec::new(),
        dialogs: Vec::new(),
        face: None,
        scale: mini_ui::Scale::ONE,
        scale_checked: 0,
        program: String::from(name.strip_suffix(".dll").unwrap_or(name)),
        pending: String::new(),
    };
    // Библиотеки программы рядом с ней (`FossAi.Sdk.dll` и другие): те ссылки
    // сборок, которых нет среди системных (`System*`, `mscorlib`, `netstandard`).
    let libraries = load_libraries(path, &data);
    let mut vm = match Vm::new(&data, &corelib, console) {
        Ok(vm) => vm,
        Err(failure) => {
            error(&format!("dotnet: error: {name}: {failure}\n"));
            exit(1)
        }
    };
    for (library_name, library) in &libraries {
        if let Err(failure) = vm.add_library(library) {
            error(&format!("dotnet: error: {library_name}: {failure}\n"));
            exit(1)
        }
        error(&format!("dotnet: library {library_name}: {} bytes\n", library.len()));
    }
    error(&format!(
        "dotnet: {name}: {} bytes, {} type(s), {} method(s)\n",
        data.len(),
        vm.type_count(),
        vm.method_count()
    ));

    vm.set_program_path(path);
    // Сводка снимается до того, как среда отдаст хоста: дописать начатую
    // строку программы нужно раньше, чем журнал скажет, чем она кончилась.
    let outcome = vm.run_main(&program_args).map(|code| {
        // `Environment.Exit` — не возврат из `Main`, и журнал это различает.
        let how = if vm.exited() { format!("Environment.Exit({code})") } else { format!("Main returned {code}") };
        let summary = format!(
            "dotnet: {name}: {how} after {} instruction(s), {} object(s), {} collection(s)\n",
            vm.instructions,
            vm.object_count(),
            vm.collections()
        );
        (code, summary)
    });
    vm.into_host().flush_out();
    match outcome {
        Ok((code, summary)) => {
            error(&summary);
            exit(i64::from(code))
        }
        Err(failure) => {
            error(&format!("dotnet: error: {name}: {failure}\n"));
            exit(RUNTIME_FAILED)
        }
    }
}

/// The real .NET (22.12): the native CoreCLR of the `dotnet` component
/// (`ports/dotnet-native`, `xtask/src/dotnet.rs`) - a FossAi program, started
/// straight, without bash or the Debian root.
const CORECLR_HOST: &str = "/opt/dotnet/dotnet";
/// The bridge `dotnet-linux` (CoreCLR linux-x64 through the Linux layer): bash
/// of the Debian root and the package's script that takes the directory first
/// (`share/fossai/from-native.sh`). Only for the SDK and programs with native
/// libraries of Linux.
const BRIDGE_HOST: &str = "/opt/dotnet-linux/dotnet";
const BRIDGE_BASH: &str = "/opt/debian/bin/bash";
const BRIDGE_FROM_NATIVE: &str = "/opt/dotnet-linux/share/fossai/from-native.sh";
/// The .NET SDK (`dotnet-sdk`, on the bridge).
const SDK_HOST: &str = "/opt/dotnet-sdk/dotnet";
/// Native libraries of NuGet packages the native `dotnet` carries itself
/// (`ports/dotnet-native`: e_sqlite3 of Microsoft.Data.Sqlite).
const BUILT_IN_LIBRARIES: [&str; 1] = ["libe_sqlite3.so"];

fn exists(path: &str) -> bool {
    let mut info = user_abi::Stat::default();
    user_progs::stat(path, &mut info) >= 0
}

/// Native libraries of Linux (`*.so`) a program brings next to itself or in
/// `runtimes/linux-x64/native` that the native `dotnet` does not have built
/// in - the first found (Avalonia: `libSkiaSharp.so`).
fn linux_library(dir: &str) -> Option<String> {
    for place in [String::from(dir), format!("{}/runtimes/linux-x64/native", dir.trim_end_matches('/'))] {
        let fd = user_progs::open(&place);
        if fd < 0 {
            continue;
        }
        let mut found = None;
        loop {
            let mut entry = Dirent::default();
            if readdir_raw(fd, &mut entry) <= 0 {
                break;
            }
            let length = (entry.name_len as usize).min(entry.name.len());
            let name = String::from_utf8_lossy(&entry.name[..length]).into_owned();
            let library = name.ends_with(".so") || name.contains(".so.");
            if library && !BUILT_IN_LIBRARIES.contains(&name.as_str()) {
                found = Some(name);
                break;
            }
        }
        close(fd);
        if found.is_some() {
            return found;
        }
    }
    None
}

/// `FossAi.Sdk.dll` next to the program is older than 1.1.0: no P/Invoke
/// entry `fossai_is_host` of the CoreCLR route in it.
fn old_sdk(program: &str) -> bool {
    let dir = program.rsplit_once('/').map_or("", |(head, _)| head);
    let Ok(data) = load(&format!("{dir}/FossAi.Sdk.dll")) else { return false };
    let needle = b"fossai_is_host";
    !data.windows(needle.len()).any(|window| window == needle)
}

/// 21.12/22.12: hand the command over to the real .NET and leave with its
/// code. Returns - this runtime runs the program: nothing real is installed
/// (and the command is a `.dll` or nothing), or the assembly is WinForms
/// (`System.Windows.Forms`) and the component has no FossAi WinForms
/// framework (`shared/Microsoft.WindowsDesktop.App`, 22.12).
///
/// * `dotnet X.dll` - the native CoreCLR `/opt/dotnet/dotnet`, started
///   straight (no bash); a program with native libraries of Linux (`.so`) -
///   the bridge `dotnet-linux`, if it is installed;
/// * SDK commands (`new`, `build`, `run`...) - the SDK on the bridge;
/// * `--info`, `--list-runtimes` - the native one.
fn hand_over(args: &Args) {
    let native = exists(CORECLR_HOST);
    let bridge = exists(BRIDGE_HOST);
    let command = args.get(1);
    let is_dll = command.is_some_and(|word| word.len() > 4 && word[word.len() - 4..].eq_ignore_ascii_case(".dll"));
    if !native && !bridge {
        if is_dll || command.is_none() {
            return;
        }
        error(&format!(
            "dotnet: error: `dotnet {}` needs the real .NET: install the network component dotnet (and dotnet-sdk for the SDK), `pkg install dotnet`\n",
            command.unwrap_or_default()
        ));
        exit(2)
    }
    let cwd = user_progs::system_text(user_abi::SYSTEXT_CWD).unwrap_or_default();
    let dir = if cwd.starts_with('/') { cwd.clone() } else { home_directory(&system_settings()) };
    let quote = |word: &str| -> Option<String> {
        if word.contains('"') {
            return None;
        }
        Some(if word.is_empty() || word.contains(char::is_whitespace) { format!("\"{word}\"") } else { String::from(word) })
    };
    // Through the bridge: SDK commands and programs with Linux libraries.
    let mut use_bridge = false;
    let mut app = None;
    if let (true, Some(given)) = (is_dll, command) {
        let full = absolute(given, &dir);
        if let Ok(data) = load(&full) {
            let winforms = is_managed(&data)
                && clr_vm::assembly_references(&data).is_ok_and(|names| names.iter().any(|name| name == "System.Windows.Forms"));
            // 22.12: WinForms goes to CoreCLR too - the FossAi WinForms framework
            // (`Microsoft.WindowsDesktop.App`, tools/dotnet-winforms) of the
            // package; only a package without it leaves the program to dotnet-lite.
            let framework = |root: &str| exists(&format!("{root}/shared/Microsoft.WindowsDesktop.App"));
            if winforms && !(native && framework("/opt/dotnet")) && !(!native && framework("/opt/dotnet-linux")) {
                error("dotnet: WinForms assembly, no Microsoft.WindowsDesktop.App in the dotnet component - dotnet-lite runs it\n");
                return;
            }
            // FossAi.Sdk before 1.1.0 knows only the own runtime (InternalCall):
            // on CoreCLR it would take itself for Windows (Environment.UserName,
            // a MessageBox instead of the toast). Such a package stays there.
            if winforms && old_sdk(&full) {
                error("dotnet: WinForms assembly with FossAi.Sdk 1.0 (no CoreCLR support) - dotnet-lite runs it\n");
                return;
            }
        }
        let app_dir = full.rsplit_once('/').map_or("/", |(head, _)| if head.is_empty() { "/" } else { head });
        if let Some(library) = linux_library(app_dir) {
            if !bridge {
                error(&format!(
                    "dotnet: error: {given} brings the Linux library {library}: install the network component dotnet-linux (.NET through the Linux layer), `pkg install dotnet-linux`\n"
                ));
                exit(2)
            }
            error(&format!("dotnet: {library} is a Linux library - the bridge dotnet-linux runs {given}\n"));
            use_bridge = true;
        }
        app = Some(full);
    } else if let Some(word) = command {
        let host_only = matches!(word, "--info" | "--list-runtimes" | "--version" | "exec" | "-h" | "--help");
        if !host_only || !native {
            if !exists(SDK_HOST) && !host_only {
                error(&format!(
                    "dotnet: error: `dotnet {word}` is a command of the .NET SDK: install the network component dotnet-sdk, `pkg install dotnet-sdk`\n"
                ));
                exit(2)
            }
            use_bridge = true;
        }
    }
    if !use_bridge && !native {
        use_bridge = true;
    }
    let mut line = if use_bridge {
        format!("{BRIDGE_BASH} {BRIDGE_FROM_NATIVE} {}", quote(&cwd).unwrap_or_default())
    } else {
        String::from(CORECLR_HOST)
    };
    let mut index = 1;
    while let Some(word) = args.get(index) {
        // The program itself by its full path: the native host starts in the
        // directory of the tab, but from the desktop there is none.
        let word = if index == 1 && !use_bridge { app.as_deref().unwrap_or(word) } else { word };
        let Some(word) = quote(word) else {
            error("dotnet: error: an argument with a double quote cannot be handed to the real .NET\n");
            exit(2)
        };
        line.push(' ');
        line.push_str(&word);
        index += 1;
    }
    if line.len() > 255 {
        error("dotnet: error: the command line is longer than 255 bytes, the limit of a start\n");
        exit(2)
    }
    let task = user_progs::spawn(&line);
    if task < 0 {
        error(&format!("dotnet: error: the real .NET did not start (code {task})\n"));
        exit(1)
    }
    exit(user_progs::wait(task))
}

/// Отказ до запуска программы: строка `dotnet: error: …`, а у запущенной со
/// стола - ещё и уведомление (её поток ошибок никто не видит).
fn fail(from_desktop: bool, name: &str, text: &str) -> ! {
    error(&format!("dotnet: error: {text}\n"));
    if from_desktop {
        let _ = user_progs::notify_post_as(".NET", &format!("«{name}» не запущен"), text);
    }
    exit(1)
}

/// Абсолютный путь из `path` от каталога `dir`, без `.` и `..`.
fn absolute(path: &str, dir: &str) -> String {
    let joined = if path.starts_with('/') { String::from(path) } else { format!("{}/{path}", dir.trim_end_matches('/')) };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let mut out = String::new();
    for part in parts {
        out.push('/');
        out.push_str(part);
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

/// Сборка .NET: PE с каталогом CLI (запись 14 каталогов данных, ECMA-335
/// II.25.2.3.3). Машинная `.dll` Windows - PE без него.
fn is_managed(data: &[u8]) -> bool {
    let u16_at = |at: usize| data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if data.get(..2) != Some(b"MZ") {
        return false;
    }
    let Some(pe) = u32_at(0x3c).map(|at| at as usize) else { return false };
    if data.get(pe..pe + 4) != Some(b"PE\0\0") {
        return false;
    }
    let optional = pe + 24;
    let directories = match u16_at(optional) {
        Some(0x10b) => optional + 96,
        Some(0x20b) => optional + 112,
        _ => return false,
    };
    let Some(count) = u32_at(directories - 4) else { return false };
    count > 14 && u32_at(directories + 14 * 8).is_some_and(|rva| rva != 0)
}

/// Библиотеки программы: сборки, на которые она (и они сами) ссылаются, кроме
/// системных, если файл `<имя>.dll` лежит рядом с программой.
fn load_libraries(program_path: &str, program: &[u8]) -> Vec<(String, Vec<u8>)> {
    let dir = program_path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let system = |name: &str| {
        name == "mscorlib" || name == "netstandard" || name == "FreeOs.CoreLib" || name.starts_with("System") || name.starts_with("Microsoft")
    };
    let mut libraries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut queue = clr_vm::assembly_references(program).unwrap_or_default();
    while let Some(name) = queue.pop() {
        if system(&name) || libraries.iter().any(|(known, _)| *known == name) {
            continue;
        }
        let Ok(bytes) = load(&format!("{dir}/{name}.dll")) else { continue };
        queue.extend(clr_vm::assembly_references(&bytes).unwrap_or_default());
        libraries.push((name, bytes));
    }
    libraries
}

/// Прочитать сборку целиком.
fn load(path: &str) -> Result<Vec<u8>, String> {
    let fd = open(path);
    if fd < 0 {
        return Err(format!("cannot open (code {fd})"));
    }
    let size = file_size(fd);
    if size < 0 {
        close(fd);
        return Err(format!("cannot read the size (code {size})"));
    }
    let size = size as usize;
    if size > FILE_MAX {
        close(fd);
        return Err(format!("{size} bytes is more than the {FILE_MAX} this runtime reads"));
    }
    let mut data = Vec::new();
    if data.try_reserve_exact(size).is_err() {
        close(fd);
        return Err(String::from("out of memory"));
    }
    data.resize(size, 0);
    let mut filled = 0;
    while filled < size {
        let got = read(fd, &mut data[filled..]);
        if got <= 0 {
            break;
        }
        filled += got as usize;
    }
    close(fd);
    if filled != size {
        return Err(format!("read {filled} of {size} bytes"));
    }
    Ok(data)
}
