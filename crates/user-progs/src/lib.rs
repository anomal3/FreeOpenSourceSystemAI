// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Обвязка пользовательской программы: системные вызовы и то, без чего
//! `no_std`-бинарник не линкуется.
//!
//! # Что здесь важно понимать
//!
//! Этот код исполняется **не в ядре**. У него нет доступа ни к одной строчке
//! ядра, ни к его памяти, ни к его функциям: страницы ядра не помечены
//! доступными из третьего кольца (EL0), и обращение к ним даёт отказ. Всё, что
//! программа может сделать с системой, проходит через [`syscall`] — и это
//! ровно то, ради чего вся фаза затевалась.
//!
//! # Почему обвязка своя, а не `libc`
//!
//! Потому что связывать первый же запуск пользовательской программы с чужой
//! библиотекой значит отлаживать сразу и её. Здесь тридцать строк, целиком
//! видимых глазом: три инструкции на архитектуру и печать строки.

#![no_std]

// Куча появилась в фазе 47b, и не «для удобства»: рисовать своё окно программа
// обязана тем же `mini-ui`, которым рисует стол, а он объявляет `extern crate
// alloc`. Без глобального аллокатора крейт с ним не собирается вовсе — даже
// если ни одного `Vec` на пути исполнения нет.
extern crate alloc;

pub mod http;
/// Каркас программы с окном: окно, цикл событий, тема (фаза С8).
pub mod app;
/// Окно «Открыть» / «Сохранить как»: системная сторона (20.11).
pub mod filedlg;
/// Значки темы из `/usr/share/icons` (22.11).
pub mod icons;
/// Packages on the medium: `/media` and the tree of the Live medium (13.12).
pub mod medium;
/// Стартовый код позиционно-независимой программы: перемещения до `_start`.
mod start;

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::panic::PanicInfo;
use core::ptr::NonNull;

use linked_list_allocator::Heap;

use user_abi::{
    ERR_BAD_PATH, FD_STDERR, FD_STDOUT, SYS_CLOSE, SYS_EXIT, SYS_GETGID, SYS_GETPID,
    SYS_GETUID, SYS_OPEN, SYS_READ, O_CREATE, O_TRUNC, O_WRITE, SYS_MKDIR, SYS_MMAP,
    SYS_MMAP_FILE, SYS_MUNMAP, SYS_READDIR,
    SYS_REMOVE, SYS_RENAME, SYS_SEEK, SYS_SLEEP, SYS_SPAWN, SYS_STAT, SYS_TIME, SYS_TTYMODE,
    SYS_UPTIME, SYS_WAIT, SYS_WINSIZE, SYS_WRITE, SYS_YIELD, SPAWN_INHERIT, Stat, TTY_LINE,
    TTY_RAW, WAIT_NOHANG,
};

use user_abi::{LAUNCH_KEEP, Launch, SYS_LAUNCH, SYS_PIPE};

use user_abi::{FUTEX_CHANGED, SYS_FUTEX_WAIT, SYS_FUTEX_WAKE, SYS_SET_TLS, SYS_THREAD_CREATE, SYS_THREAD_EXIT};

use user_abi::SYS_UPDATE;

use user_abi::{
    SOCK_TCP, SOCK_UDP, SYS_ACCEPT, SYS_BIND, SYS_CLOSE_SOCKET, SYS_CONNECT, SYS_LISTEN,
    SYS_NETCONF, SYS_NETINFO, SYS_PEER, SYS_RECV, SYS_RESOLVE, SYS_SEND, SYS_SHUTDOWN,
    SYS_RANDOM, SYS_SOCKET, SYS_STREAMSTATE,
};

pub use user_abi::{
    Dirent, ERR_AGAIN, ERR_BROKEN_PIPE, ERR_LIMIT, ERR_NOT_FOUND, ERR_NO_NETWORK, ERR_NO_SPACE,
    ERR_NO_TASK, ERR_PERMISSION, ERR_UPDATE_REFUSED, FD_STDIN, KIND_DIRECTORY, KIND_FILE, MAP_HUGE,
    NetConfig, NetInfo, Peer, SEEK_CUR, SEEK_END, SEEK_SET, SLOT_A, SLOT_B, StreamState,
};

// `FD_STDOUT` здесь нет намеренно: он уже ввезён выше для собственных нужд
// обвязки, и второй `use` того же имени — ошибка сборки, а не удобство.
// Программе, которой он нужен, его отдаёт сам договор.
pub use user_abi::{
    ABI_VERSION, CLOCK_MONOTONIC, CLOCK_REALTIME, KIND_PIPE, POLL_BAD, POLL_FOREVER, POLL_HUP,
    POLL_IN, POLL_OUT, PollFd, Timespec, Times,
};

use user_abi::{
    DUP_ANY, SYS_CLOCK, SYS_DUP, SYS_FSTAT, SYS_ISATTY, SYS_NANOSLEEP, SYS_POLL, SYS_TIMES,
};

pub use user_abi::{
    MAX_TITLE, PIXEL_BGR, PIXEL_RGB, SYSINFO_DARK, SysInfo, WIN_CLOSE, WIN_KEY, WIN_KEY_DELETE,
    WIN_KEY_DOWN, WIN_KEY_END, WIN_KEY_HOME, WIN_KEY_LEFT, WIN_KEY_MENU, WIN_KEY_NAMED,
    WIN_KEY_PAGE_DOWN, WIN_KEY_PAGE_UP, WIN_KEY_RIGHT, WIN_KEY_UP, WIN_LEAVE, WIN_MOVE, WIN_POINTER,
    WIN_RESIZE, WIN_WHEEL, WinEvent,
};
use user_abi::{WIN_KEY_ALT, WIN_KEY_CTRL, WIN_KEY_F1, WIN_KEY_F12, WIN_KEY_INSERT, WIN_KEY_SHIFT};

/// Как эта клавиша называется в журнале — или `None`, если она пришла символом.
///
/// Существует ради того, чтобы имя клавиши было **видно строкой**. Число
/// `16777219` в журнале ничего не говорит ни человеку, ни стенду, а сверять
/// стенд с числом значило бы вписать границу диапазона ещё и в него.
#[must_use]
pub fn key_name(code: u32) -> Option<&'static str> {
    Some(match code {
        WIN_KEY_LEFT => "left",
        WIN_KEY_RIGHT => "right",
        WIN_KEY_UP => "up",
        WIN_KEY_DOWN => "down",
        WIN_KEY_HOME => "home",
        WIN_KEY_END => "end",
        WIN_KEY_PAGE_UP => "pageup",
        WIN_KEY_PAGE_DOWN => "pagedown",
        WIN_KEY_DELETE => "delete",
        WIN_KEY_MENU => "menu",
        // Фаза 68c.
        WIN_KEY_INSERT => "insert",
        WIN_KEY_F1..=WIN_KEY_F12 => {
            const F: [&str; 12] = ["f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12"];
            F[(code - WIN_KEY_F1) as usize]
        }
        WIN_KEY_SHIFT => "shift",
        WIN_KEY_CTRL => "ctrl",
        WIN_KEY_ALT => "alt",
        // Имя из будущего: договор обещает, что всё выше границы — имя, а не
        // символ, и программа, собранная до его выдачи, обязана это понимать, а
        // не принимать за букву.
        other if other >= WIN_KEY_NAMED => "unknown",
        _ => return None,
    })
}

use user_abi::SYS_SYSINFO;

use user_abi::{SYS_WINCLOSE, SYS_WINCOMMIT, SYS_WINEVENT, SYS_WINOPEN, WindowSpec};

/// Сколько раз повторять вызов окна, пока стол занят сборкой кадра.
///
/// Сорок попыток по [`BUSY_PAUSE_NS`] — две секунды, то есть заведомо больше
/// самой долгой перерисовки.
const BUSY_TRIES: u32 = 40;

/// Пауза между попытками, в наносекундах. Пятьдесят миллисекунд.
const BUSY_PAUSE_NS: u32 = 50_000_000;

/// Повторить вызов окна, пока стол занят сборкой кадра.
///
/// [`ERR_AGAIN`] от вызовов окна означает «ещё раз», а не «не вышло»: стол
/// вынимают из-под замка на время перерисовки, и попасть в этот промежуток —
/// обычное дело, а не редкость.
///
/// Повтор живёт здесь, в обвязке, а не в каждой программе, и это решение, а не
/// удобство: ждать занятый стол — свойство **договора**, одинаковое для всех, и
/// программа, забывшая о нём в одном вызове из четырёх, падает не всегда, а
/// через раз. Первый же прогон фазы 47a свалился ровно так — повтор стоял при
/// открытии окна и отсутствовал при `commit`.
fn insist(mut call: impl FnMut() -> i64) -> i64 {
    for _ in 0..BUSY_TRIES {
        let answer = call();
        if answer != ERR_AGAIN {
            return answer;
        }
        nanosleep(0, BUSY_PAUSE_NS);
    }
    ERR_AGAIN
}

/// Окно программы на рабочем столе (фаза 47a).
///
/// Владеет поверхностью — страницами, которые ядро отобразило в память
/// программы. Пиксели пишутся в них как в обычный массив: ни системного вызова,
/// ни копии на точку. На экран написанное попадает не само — пока не позван
/// [`Window::commit`], компоновщик о правке не знает.
pub struct Window {
    id: i64,
    base: *mut u32,
    width: u32,
    height: u32,
}

impl Window {
    /// Попросить окно. Ошибка — код отказа из договора.
    ///
    /// Занятый стол здесь уже переждан ([`insist`]): [`ERR_AGAIN`] возвращается
    /// только если он не освободился за две секунды, и это уже не «попробуйте
    /// ещё», а «что-то не так».
    pub fn open(title: &str, width: u32, height: u32) -> Result<Self, i64> {
        Self::open_styled(title, width, height, 0)
    }

    /// [`Window::open`] with `WIN_STYLE_*` flags applied before the window is
    /// first shown (27.11, third argument of `SYS_WINOPEN`): a dialog at the
    /// Start button does not flash in the middle of the screen first.
    pub fn open_styled(title: &str, width: u32, height: u32, flags: u32) -> Result<Self, i64> {
        let mut spec = WindowSpec {
            title: title.as_ptr() as u64,
            title_len: title.len() as u64,
            surface: 0,
            width,
            height,
            id: 0,
        };
        let result = insist(|| {
            // SAFETY: структура живёт в памяти программы и доступна ей на
            // запись; заголовок — живой срез, переживающий вызов.
            unsafe { syscall(SYS_WINOPEN, core::ptr::from_mut(&mut spec) as usize, flags as usize, 0) }
        });
        if result < 0 {
            return Err(result);
        }
        Ok(Self { id: spec.id, base: spec.surface as *mut u32, width, height })
    }

    /// Пиксели окна: строка за строкой, по четыре байта на точку.
    #[must_use]
    pub fn pixels(&mut self) -> &mut [u32] {
        let count = self.width as usize * self.height as usize;
        // SAFETY: ядро отобразило ровно `width * height` точек по этому адресу и
        // держит их, пока живо окно. Ссылка здесь одна: её выдаёт `&mut self`, а
        // второго `Window` с тем же адресом не бывает — его выдаёт только
        // `open`, и каждое окно получает свою поверхность.
        unsafe { core::slice::from_raw_parts_mut(self.base, count) }
    }

    /// Показать всё окно целиком.
    pub fn commit(&self) -> i64 {
        // SAFETY: аргументы — числа; нули означают «всё окно».
        insist(|| unsafe { syscall(SYS_WINCOMMIT, self.id as usize, 0, 0) })
    }

    /// Показать кусок окна.
    pub fn commit_area(&self, x: u32, y: u32, w: u32, h: u32) -> i64 {
        let point = ((x as usize) << 32) | y as usize;
        let size = ((w as usize) << 32) | h as usize;
        // SAFETY: аргументы — числа.
        insist(|| unsafe { syscall(SYS_WINCOMMIT, self.id as usize, point, size) })
    }

    /// Забрать событие. `None` — очередь пуста; вызов не ждёт.
    #[must_use]
    pub fn next_event(&self) -> Option<WinEvent> {
        let mut event = WinEvent::default();
        // SAFETY: структура живёт в памяти программы, выравнивание от типа.
        let result = unsafe {
            syscall(
                SYS_WINEVENT,
                self.id as usize,
                core::ptr::from_mut(&mut event) as usize,
                0,
            )
        };
        (result == 1).then_some(event)
    }

    /// Сказать столу, что окно умеет менять размер ([`user_abi::SYS_WINSTYLE`]):
    /// у него появляются уголок и «развернуть», а новый размер приходит
    /// событием [`user_abi::WIN_RESIZE`].
    pub fn set_resizable(&self, resizable: bool) -> i64 {
        let flags = if resizable { user_abi::WIN_STYLE_RESIZABLE as usize } else { 0 };
        // SAFETY: аргументы — числа.
        insist(|| unsafe { syscall(user_abi::SYS_WINSTYLE, self.id as usize, flags, 0) })
    }

    /// Сказать столу всё о виде окна разом ([`user_abi::SYS_WINSTYLE`]):
    /// флаги `WIN_STYLE_*` (диалог, место у «Пуска»).
    pub fn set_style(&self, flags: u32) -> i64 {
        // SAFETY: аргументы — числа.
        insist(|| unsafe { syscall(user_abi::SYS_WINSTYLE, self.id as usize, flags as usize, 0) })
    }

    /// [`Window::set_style`] of a window that draws its title band itself
    /// (23.12, `WIN_STYLE_OWN_TITLE`): `span` - where in the band the clicks
    /// are the program's (tabs, «+»), `from..to` in surface pixels; the rest
    /// of the band drags the window.
    pub fn set_style_span(&self, flags: u32, span: (u32, u32)) -> i64 {
        let span = ((span.0 as usize) << 32) | span.1 as usize;
        // SAFETY: аргументы — числа.
        insist(|| unsafe { syscall(user_abi::SYS_WINSTYLE, self.id as usize, flags as usize, span) })
    }

    /// Size limits of the window content (24.11, WM SDK,
    /// [`user_abi::SYS_WINLIMITS`]): `min` and `max` in layout points (what
    /// `ctx.px` takes), zero side — no limit, `min == max` — one fixed size.
    /// The desktop keeps the window inside them on resize, snap, maximize and
    /// scale changes. Programs of the [`app`] frame say it through
    /// [`app::App::size_limits`] instead.
    pub fn set_size_limits(&self, min: (u32, u32), max: (u32, u32)) -> i64 {
        let (min, max) = (user_abi::pack_size(min.0, min.1), user_abi::pack_size(max.0, max.1));
        // SAFETY: аргументы — числа.
        insist(|| unsafe { syscall(user_abi::SYS_WINLIMITS, self.id as usize, min, max) })
    }

    /// Назначить окну владельца ([`user_abi::SYS_WINOWNER`]): окно этой же
    /// программы или (20.11) другой программы того же пользователя; флаги —
    /// `WIN_OWNER_MODAL`, `WIN_OWNER_CENTER`.
    pub fn set_owner(&self, owner: i64, flags: u32) -> i64 {
        // SAFETY: аргументы — числа.
        insist(|| unsafe { syscall(user_abi::SYS_WINOWNER, self.id as usize, owner as usize, flags as usize) })
    }

    /// Сменить имя окна ([`user_abi::SYS_WINTITLE`]): кнопка на панели задач
    /// и миниатюра меняются вместе с ним. Имя длиннее
    /// [`user_abi::MAX_TITLE`] байт обрезается по границе знака — ядро такое
    /// отвергло бы целиком.
    pub fn set_title(&self, title: &str) -> i64 {
        let mut end = title.len().min(user_abi::MAX_TITLE);
        while !title.is_char_boundary(end) {
            end -= 1;
        }
        let title = &title[..end];
        if title.is_empty() {
            return user_abi::ERR_LIMIT;
        }
        // SAFETY: строка живёт в памяти программы, длина — её собственная.
        insist(|| unsafe { syscall(user_abi::SYS_WINTITLE, self.id as usize, title.as_ptr() as usize, title.len()) })
    }

    /// Сменить размер окна (фаза N7d). После успеха прежние пиксели
    /// недействительны: поверхность у окна новая, и [`Window::pixels`] отдаёт
    /// уже её. Ошибка — код отказа, и окно остаётся прежним.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), i64> {
        let size = ((width as usize) << 32) | height as usize;
        // SAFETY: аргументы — числа.
        let result = insist(|| unsafe { syscall(user_abi::SYS_WINRESIZE, self.id as usize, size, 0) });
        if result < 0 {
            return Err(result);
        }
        self.base = result as *mut u32;
        self.width = width;
        self.height = height;
        Ok(())
    }

    /// Закрыть окно. Поверхность после этого недействительна.
    ///
    /// Забирает `self` намеренно: обратиться к пикселям после закрытия — это
    /// отказ страницы, то есть конец программы, и лучше, когда такое не
    /// компилируется.
    pub fn close(self) -> i64 {
        // SAFETY: аргумент — число.
        insist(|| unsafe { syscall(SYS_WINCLOSE, self.id as usize, 0, 0) })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Номер окна: номер задачи и номер окна у неё — см. [`user_abi::window_id`].
    #[must_use]
    pub const fn id(&self) -> i64 {
        self.id
    }
}

/// Сколько памяти программа отводит под кучу.
///
/// Мегабайт. Число небольшое намеренно: куча берётся у ядра одним куском через
/// [`mmap`], и взять её с запасом «на всякий случай» значило бы, что **каждая**
/// программа в системе занимает этот запас независимо от того, нужен он ей.
/// Мегабайта хватает и монитору системы, и списку файлов; программе, которой
/// мало, число придётся поднять — и узнает она об этом сразу, отказом
/// выделения, а не тихой порчей чего-нибудь.
const HEAP_BYTES: usize = 1024 * 1024;

/// Сколько памяти возьмёт куча, когда её заведут.
///
/// Меняется [`heap_size`] до первого выделения. Нужно своей среде .NET (фаза
/// N2): интерпретатор с разобранной сборкой, кадрами и объектами программы в
/// мегабайт не помещается, а поднимать [`HEAP_BYTES`] всем программам ради одной
/// значило бы отнять память у каждой.
static HEAP_WANTED: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(HEAP_BYTES);

/// Попросить кучу другого размера. Действует только до первого выделения:
/// заведённую кучу не расширить — она берётся у ядра одним куском.
///
/// Возвращает `false`, если опоздали, и тогда куча остаётся какой была.
pub fn heap_size(bytes: usize) -> bool {
    // SAFETY: у программы один поток (см. `ProgramHeap`), и ссылка на кучу живёт
    // только внутри этого чтения.
    let started = unsafe { (*HEAP.inner.get()).size() != 0 };
    if started {
        return false;
    }
    HEAP_WANTED.store(bytes.max(HEAP_BYTES), core::sync::atomic::Ordering::Relaxed);
    true
}

/// How big the program heap is (or will be once started): caches size
/// themselves by it (24.11, theme icons).
#[must_use]
pub fn heap_capacity() -> usize {
    HEAP_WANTED.load(core::sync::atomic::Ordering::Relaxed)
}

/// Куча программы.
///
/// # Почему без замка
///
/// Потому что запирать нечего. У программы **одна** задача, и её адресное
/// пространство принадлежит ей одной: вытеснение переключает процессор на
/// другую задачу, но у той своя куча — другой объект по другому адресу в другом
/// пространстве. Обработчиков прерываний в третьем кольце нет вовсе, значит
/// вклиниться в середину правки списка свободных блоков некому.
///
/// Это и есть разница с кучей ядра, где `SpinLock` обязателен: тот аллокатор
/// зовут из любой точки системы, включая обработчик прерывания, и две
/// одновременные выдачи порвали бы ему список.
///
/// # Почему она заводится лениво
///
/// Потому что большинству программ она не нужна вовсе, а `mmap` — это кадры,
/// которые ядро отдаёт целиком и сразу. Программа, не выделившая ни байта, не
/// должна стоить системе мегабайта памяти.
struct ProgramHeap {
    inner: UnsafeCell<Heap>,
}

// SAFETY: у программы один поток исполнения (см. доккомментарий типа), поэтому
// двух одновременных обращений к этой куче не бывает.
unsafe impl Sync for ProgramHeap {}

#[global_allocator]
static HEAP: ProgramHeap = ProgramHeap { inner: UnsafeCell::new(Heap::empty()) };

// SAFETY: `alloc` возвращает либо null, либо блок, выданный `Heap` под
// запрошенные размер и выравнивание и не пересекающийся ни с одним живым;
// `dealloc` возвращает блок той же куче с тем же `Layout`. Гонок нет — см.
// [`ProgramHeap`].
unsafe impl GlobalAlloc for ProgramHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: ссылка одна, потому что поток в этом адресном пространстве
        // один, и живёт она только внутри этого вызова.
        let heap = unsafe { &mut *self.inner.get() };
        if heap.size() == 0 {
            // Просили больше обычного ([`heap_size`]) и столько уже нет -
            // вдвое меньше, до обычного мегабайта (17.12: `wallconv` мерил
            // кучу пробным `mmap`, отдавал его, и за это время кадры забирал
            // стол - на машине в 512 МБ куча не заводилась вовсе, и первое же
            // выделение в 39 байт роняло программу).
            let mut bytes = HEAP_WANTED.load(core::sync::atomic::Ordering::Relaxed);
            let mut base = mmap(bytes, 0);
            while base < 0 && bytes > HEAP_BYTES {
                bytes = (bytes / 2).max(HEAP_BYTES);
                base = mmap(bytes, 0);
            }
            if base < 0 {
                // Памяти нет — отказ, а не паника: решать, что делать без
                // кучи, обязан тот, кто её просил.
                return core::ptr::null_mut();
            }
            HEAP_WANTED.store(bytes, core::sync::atomic::Ordering::Relaxed);
            // SAFETY: ядро только что выдало эту область этой программе
            // целиком; она не пересекается ни с чем и живёт до её конца.
            unsafe { heap.init(base as usize as *mut u8, bytes) };
        }
        heap.allocate_first_fit(layout)
            .map_or(core::ptr::null_mut(), NonNull::as_ptr)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let Some(block) = NonNull::new(ptr) else {
            return;
        };
        // SAFETY: ссылка одна (см. выше); блок выдан этой же кучей с этим же
        // `Layout` — это условие договора `GlobalAlloc`, и держит его тот, кто
        // зовёт.
        unsafe { (*self.inner.get()).deallocate(block, layout) };
    }
}

/// Спросить у ядра счётчики системы.
///
/// Все числа снимаются одним вызовом и потому относятся к одному мгновению:
/// картина состояния, склеенная из нескольких снимков, врёт тем убедительнее,
/// чем быстрее меняется система.
#[must_use]
pub fn sysinfo() -> Option<SysInfo> {
    let mut out = SysInfo::default();
    // SAFETY: структура живёт в памяти программы, выравнивание от типа.
    let result = unsafe { syscall(SYS_SYSINFO, core::ptr::from_mut(&mut out) as usize, 0, 0) };
    (result == 0).then_some(out)
}

/// Where the occupied memory went (29.11, `user_abi::MemInfo`): RAM volumes,
/// on the live stick the packages unpacked into memory. `None` - an older
/// kernel.
#[must_use]
pub fn meminfo() -> Option<user_abi::MemInfo> {
    let mut out = user_abi::MemInfo::default();
    // SAFETY: структура живёт в памяти программы, выравнивание от типа.
    let result = unsafe { syscall(SYS_SYSINFO, core::ptr::from_mut(&mut out) as usize, user_abi::SYSINFO_MEMORY, 0) };
    (result == 0).then_some(out)
}

/// Точки монтирования текстом: по строке `точка<TAB>фс` на том.
///
/// Возвращает, сколько байт буфера занято, либо отрицательный код. См.
/// [`user_abi::SYS_MOUNTS`].
pub fn mounts(buffer: &mut [u8]) -> i64 {
    // SAFETY: буфер — живой срез программы, длина его собственная.
    unsafe { syscall(user_abi::SYS_MOUNTS, buffer.as_mut_ptr() as usize, buffer.len(), 0) }
}

/// Задачи текстом: по строке на задачу, поля через табуляцию. См.
/// [`user_abi::SYS_TASKS`].
pub fn tasks(buffer: &mut [u8]) -> i64 {
    // SAFETY: буфер — живой срез программы, длина его собственная.
    unsafe { syscall(user_abi::SYS_TASKS, buffer.as_mut_ptr() as usize, buffer.len(), 0) }
}

/// Устройства текстом: по строке на устройство, поля через табуляцию. См.
/// [`user_abi::SYS_DEVICES`].
pub fn devices(buffer: &mut [u8]) -> i64 {
    // SAFETY: буфер — живой срез программы, длина его собственная.
    unsafe { syscall(user_abi::SYS_DEVICES, buffer.as_mut_ptr() as usize, buffer.len(), 0) }
}

/// Ждать, пока перепись устройств изменится (поколение уйдёт от `seen`), но
/// не дольше `ms`; вернуть нынешнее поколение. Начинают с `seen = 1`. См.
/// [`user_abi::SYS_DEVICES`].
pub fn devices_changed(seen: u32, ms: u32) -> u32 {
    let packed = (usize::try_from(ms).unwrap_or(0) << 32) | seen.max(1) as usize;
    // SAFETY: аргументы — числа.
    let got = unsafe { syscall(user_abi::SYS_DEVICES, 0, 0, packed) };
    // Ядро до 03.12 ответило бы нулём байт сразу: тогда спать здесь, чтобы
    // ждущий не крутился впустую.
    if got <= 0 {
        sleep_ms(u64::from(ms));
        return seen;
    }
    got as u32
}

/// Взять устройство PCI `vendor:device` (которое `index`-е по счёту) себе —
/// драйвером. Возвращает номер устройства у программы или код ошибки. См.
/// [`user_abi::SYS_DEVICE_OPEN`].
pub fn device_open(vendor: u16, device: u16, index: usize) -> i64 {
    let id = (usize::from(vendor) << 16) | usize::from(device);
    // SAFETY: аргументы — числа.
    unsafe { syscall(user_abi::SYS_DEVICE_OPEN, id, index, 0) }
}

/// Отобразить окно регистров `bar` своего устройства; вернуть адрес. См.
/// [`user_abi::SYS_DEVICE_MAP`].
pub fn device_map(handle: usize, bar: usize) -> i64 {
    // SAFETY: аргументы — числа.
    unsafe { syscall(user_abi::SYS_DEVICE_MAP, handle, bar, 0) }
}

/// Ждать прерывания своего устройства не дольше `ms`; вернуть, сколько
/// пришло (ноль — срок вышел). См. [`user_abi::SYS_DEVICE_WAIT`].
pub fn device_wait(handle: usize, ms: u64) -> i64 {
    // SAFETY: аргументы — числа.
    unsafe { syscall(user_abi::SYS_DEVICE_WAIT, handle, ms as usize, 0) }
}

/// Память для DMA длиной `len`: вернуть адрес, физический положить в `phys`.
/// См. [`user_abi::SYS_DMA_ALLOC`].
pub fn dma_alloc(len: usize, phys: &mut u64) -> i64 {
    // SAFETY: `phys` — живая переменная программы, восемь байт.
    unsafe { syscall(user_abi::SYS_DMA_ALLOC, len, core::ptr::from_mut(phys) as usize, 0) }
}

/// Read `width` (1, 2 or 4) bytes of the PCI configuration space of the held
/// device `handle` at `offset`. See [`user_abi::SYS_DEVICE_CONFIG`].
pub fn device_config_read(handle: usize, offset: usize, width: usize) -> i64 {
    let arg = offset | (width << user_abi::DEVICE_CONFIG_WIDTH_SHIFT);
    // SAFETY: the arguments are numbers.
    unsafe { syscall(user_abi::SYS_DEVICE_CONFIG, handle, arg, 0) }
}

/// Write `width` bytes of the PCI configuration space of the held device.
pub fn device_config_write(handle: usize, offset: usize, width: usize, value: u32) -> i64 {
    let arg = offset | (width << user_abi::DEVICE_CONFIG_WIDTH_SHIFT) | user_abi::DEVICE_CONFIG_WRITE;
    // SAFETY: the arguments are numbers.
    unsafe { syscall(user_abi::SYS_DEVICE_CONFIG, handle, arg, value as usize) }
}

/// "Frames are in the network ring": wake the kernel's network task now.
/// See [`user_abi::NETDEV_DOORBELL`].
pub fn netdev_doorbell() -> i64 {
    // SAFETY: the arguments are numbers.
    unsafe { syscall(user_abi::SYS_NETDEV, user_abi::NETDEV_DOORBELL, 0, 0) }
}

/// Make the held device `handle` a network interface of the system; `ring` is
/// the physical address `dma_alloc` gave for the ring. See
/// [`user_abi::SYS_NETDEV`].
pub fn netdev_register(handle: usize, ring_phys: u64) -> i64 {
    // SAFETY: the arguments are numbers.
    unsafe { syscall(user_abi::SYS_NETDEV, user_abi::NETDEV_REGISTER, handle, ring_phys as usize) }
}

/// Попросить задачу остановиться. См. [`user_abi::SYS_KILL`].
pub fn kill(id: u32) -> i64 {
    // SAFETY: аргумент — число.
    unsafe { syscall(user_abi::SYS_KILL, id as usize, 0, 0) }
}

/// Nice (-20..19) and policy (`user_abi::PRIO_POLICY_*`) of a task (0 - the
/// caller); `Err(code)` - no such task. See [`user_abi::SYS_PRIORITY`].
pub fn priority(id: u32) -> Result<(i32, u32), i64> {
    // SAFETY: the arguments are numbers.
    let answer = unsafe { syscall(user_abi::SYS_PRIORITY, user_abi::PRIO_GET, id as usize, 0) };
    if answer < 0 {
        return Err(answer);
    }
    Ok(((answer & 0xFF) as i32 + user_abi::NICE_MIN, (answer >> 8) as u32))
}

/// Set nice (-20..19) for every thread of the program of task `id` (0 - the
/// caller's), or for this one thread (`thread`). 0 or an `ERR_*` code. See
/// [`user_abi::SYS_PRIORITY`].
pub fn set_priority(id: u32, nice: i32, thread: bool) -> i64 {
    let op = if thread { user_abi::PRIO_SET_THREAD } else { user_abi::PRIO_SET_PROCESS };
    // SAFETY: the arguments are numbers.
    unsafe { syscall(user_abi::SYS_PRIORITY, op, id as usize, nice as isize as usize) }
}

/// Продолжить программу на стеке в `bytes` байт, взятом у ядра, — для тех,
/// кому мало обычного.
///
/// Стек программы — 64 КиБ, и ядро поднимать его всем ради одной не станет
/// (см. `STACK_PAGES` в ядре: «программе, которой мало стека, есть что
/// попросить, но попросить она обязана вслух»). Своей среде .NET этого мало:
/// загрузка типа рекурсивна по цепочке баз и полей-структур.
///
/// # Где ложится стек и почему это важно
///
/// Звать **первым делом, до любого выделения памяти**. Тогда эта область —
/// первая выданная `SYS_MMAP`, ядро кладёт её в самое начало области по
/// запросу, и под ней остаются четыре мегабайта неотображённой полосы до
/// обычного стека. Переполнение нового стека упирается в неё отказом страницы,
/// как и у обычного. Позови после кучи — и под стеком оказалась бы куча,
/// которую переполнение тихо испортило бы.
///
/// Возвращается только при отказе ядра — с его кодом; `entry` не возвращается
/// никогда.
pub fn run_on_own_stack(bytes: usize, entry: extern "C" fn(usize) -> !, arg: usize) -> i64 {
    let base = mmap(bytes, 0);
    if base < 0 {
        return base;
    }
    let top = base as usize + bytes;
    // SAFETY: область только что выдана этой программе целиком и не
    // пересекается ни с чем; трамплин ставит указатель стека на её вершину
    // (с выравниванием) и зовёт `entry`, которая не возвращается, так что
    // старый стек больше не нужен никому, кроме уже лежащих на нём данных,
    // а они живы до конца программы.
    unsafe { user_progs_call_on_stack(arg, entry, top) }
}

unsafe extern "C" {
    /// Переключить стек на `top` и позвать `entry(arg)`. См. [`run_on_own_stack`].
    fn user_progs_call_on_stack(arg: usize, entry: extern "C" fn(usize) -> !, top: usize) -> !;
}

// Метки только именованные: числовая метка в `asm!` однажды уже стоила этому
// проекту тройной ошибки на загрузке.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".text",
    ".global user_progs_call_on_stack",
    "user_progs_call_on_stack:",
    // rdi = arg (так и остаётся первым аргументом), rsi = entry, rdx = top.
    "mov rsp, rdx",
    "and rsp, -16",
    "call rsi",
    "ud2",
);

#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".text",
    ".global user_progs_call_on_stack",
    "user_progs_call_on_stack:",
    // x0 = arg, x1 = entry, x2 = top.
    "bic x2, x2, #15",
    "mov sp, x2",
    "blr x1",
    "brk #0",
);

/// Выполнить системный вызов.
///
/// # Safety
///
/// Аргументы обязаны иметь смысл, которого ждёт вызов: указатель — указывать на
/// живую память программы, длина — не выходить за её пределы. Ядро проверяет
/// адреса, но проверка отвечает «этот адрес не мой», а не «эти байты те».
#[inline]
unsafe fn syscall(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
    let result: i64;

    #[cfg(target_arch = "x86_64")]
    // SAFETY: контракт функции. `int 0x80` — ловушка с DPL 3, ядро её ждёт.
    // rcx и r11 в списке испорченных не нужны (их портит `syscall`, а не
    // `int`), но перечисление лишнего безвредно, а пропуск нужного — нет.
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") number as i64 => result,
            in("rdi") a0,
            in("rsi") a1,
            in("rdx") a2,
            options(nostack),
        );
    }

    #[cfg(target_arch = "aarch64")]
    // SAFETY: контракт функции. `svc #0` — единственный способ попасть из EL0
    // в EL1.
    unsafe {
        core::arch::asm!(
            "svc #0",
            in("x8") number,
            inlateout("x0") a0 => result,
            in("x1") a1,
            in("x2") a2,
            options(nostack),
        );
    }

    result
}

/// Напечатать строку.
pub fn print(text: &str) {
    // SAFETY: срез живёт в памяти программы, длина — его собственная.
    unsafe {
        syscall(SYS_WRITE, FD_STDOUT, text.as_ptr() as usize, text.len());
    }
}

/// Напечатать строку и перевести строку — **одним** системным вызовом.
///
/// Через [`Line`], а не двумя `print`, и это не мелочь: между двумя вызовами
/// успевает напечататься соседняя программа, и перевод строки приклеивается к
/// её строке, а наша срастается со следующей. Читающему журнал это стоит
/// доверия к нему, а стенду — проверки, которая ищет строку целиком.
pub fn println(text: &str) {
    let mut line = Line::new();
    line.str(text);
    line.end();
}

/// Напечатать беззнаковое число.
///
/// Своё, а не `write!`: форматирование `core::fmt` тянет за собой заметный кусок
/// кода, а нужна одна десятичная запись.
pub fn print_u64(value: u64) {
    Line::new().num(value).send();
}

/// Напечатать знаковое число — вместе со знаком одним вызовом.
pub fn print_i64(value: i64) {
    Line::new().signed(value).send();
}

/// Напечатать число в восьмеричной записи с ведущими нулями до четырёх знаков —
/// то, как принято показывать права.
pub fn print_octal(value: u32) {
    Line::new().octal(value).send();
}

/// Строка, которая уходит ядру **одним** системным вызовом.
///
/// # Зачем
///
/// `write` атомарен сам по себе — и только сам по себе. Строка, собранная из
/// пяти вызовов (`print("perms: ")`, путь, `": "`, права, перевод строки),
/// между вызовами разрывается выводом соседней программы:
///
/// ```text
/// perms: /root/notes.txt: init: started 'sshd' as #12
/// permission denied
/// ```
///
/// Ни ядро, ни планировщик тут ни при чём: в Unix атомарен один `write`, и
/// правильный ответ — писать строку одним. Стенд ловит такое как «система не
/// сказала того, что сказала», и это худший род провала: доказательство
/// испорчено, а поведение исправно.
///
/// # Почему буфер, а не `write!`
///
/// Кучи у программы нет, а `core::fmt` тянет за собой килобайты кода ради одной
/// десятичной записи — по той же причине здесь своё [`print_u64`].
///
/// Переполнение не теряется: полный буфер уходит ядру досрочно. Строка при этом
/// снова становится разрываемой, но строк длиннее [`Line::MAX`] у нас нет.
pub struct Line {
    buffer: [u8; Self::MAX],
    used: usize,
    /// Куда уходит готовая строка: в поток ошибок вместо обычного вывода.
    ///
    /// Служба пишет в журнал, а не человеку на экран, и её строки обязаны быть
    /// такими же неразрываемыми: стенд читает серийную линию, где вывод всех
    /// задач перемешан, и строка, разорванная на три записи, ловится как «в
    /// журнале нет того, что в нём есть».
    stderr: bool,
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    pub const MAX: usize = 192;

    #[must_use]
    pub const fn new() -> Self {
        Self {
            buffer: [0; Self::MAX],
            used: 0,
            stderr: false,
        }
    }

    /// Такая же строка, но уходящая в поток ошибок, то есть в журнал.
    #[must_use]
    pub const fn to_log() -> Self {
        Self {
            buffer: [0; Self::MAX],
            used: 0,
            stderr: true,
        }
    }

    /// Дописать текст.
    pub fn str(&mut self, text: &str) -> &mut Self {
        // A full buffer is flushed on a character boundary (25.11): a write
        // cut inside a Cyrillic letter is not UTF-8, and the kernel drops
        // such a write whole — a long Russian log line vanished silently
        // («7-Zip submenu 1 opened: …» of «Файлы»).
        for ch in text.chars() {
            let mut utf8 = [0u8; 4];
            let bytes = ch.encode_utf8(&mut utf8).as_bytes();
            if self.used + bytes.len() > Self::MAX {
                self.flush();
            }
            self.buffer[self.used..self.used + bytes.len()].copy_from_slice(bytes);
            self.used += bytes.len();
        }
        self
    }

    /// Дописать десятичное число.
    pub fn num(&mut self, value: u64) -> &mut Self {
        let mut digits = [0u8; 20];
        let mut index = digits.len();
        let mut rest = value;
        loop {
            index -= 1;
            digits[index] = b'0' + (rest % 10) as u8;
            rest /= 10;
            if rest == 0 {
                break;
            }
        }
        // SAFETY: в буфер записаны только цифры ASCII.
        self.str(unsafe { core::str::from_utf8_unchecked(&digits[index..]) })
    }

    /// Дописать знаковое число.
    pub fn signed(&mut self, value: i64) -> &mut Self {
        if value < 0 {
            self.str("-");
            // `unsigned_abs`, а не `-value`: у самого младшего `i64`
            // противоположного значения не существует.
            return self.num(value.unsigned_abs());
        }
        self.num(value as u64)
    }

    /// Дописать восьмеричную запись прав с ведущими нулями до четырёх знаков.
    pub fn octal(&mut self, value: u32) -> &mut Self {
        let mut digits = [b'0'; 11];
        let mut index = digits.len();
        let mut rest = value;
        loop {
            index -= 1;
            digits[index] = b'0' + (rest % 8) as u8;
            rest /= 8;
            if rest == 0 {
                break;
            }
        }
        // Ведущие нули: `644` и `0644` — одно и то же число, но второе сразу
        // сообщает, что запись восьмеричная.
        let start = index.min(digits.len() - 4);
        // SAFETY: в буфер записаны только цифры ASCII.
        self.str(unsafe { core::str::from_utf8_unchecked(&digits[start..]) })
    }

    /// Четыре шестнадцатеричные цифры строчными — так пишут идентификаторы
    /// устройств PCI (`1234:11e8`).
    pub fn hex4(&mut self, value: u16) -> &mut Self {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let digits = [
            DIGITS[usize::from(value >> 12)],
            DIGITS[usize::from((value >> 8) & 0xf)],
            DIGITS[usize::from((value >> 4) & 0xf)],
            DIGITS[usize::from(value & 0xf)],
        ];
        // SAFETY: в буфер записаны только цифры ASCII.
        self.str(unsafe { core::str::from_utf8_unchecked(&digits) })
    }

    /// Дописать перевод строки и отдать всё ядру одним вызовом.
    pub fn end(&mut self) {
        self.str("\n");
        self.flush();
    }

    /// Отдать накопленное ядру одним вызовом **без** перевода строки — для
    /// приглашения перед вводом и для управляющих последовательностей экрана.
    pub fn send(&mut self) {
        self.flush();
    }

    fn flush(&mut self) {
        if self.used > 0 {
            // SAFETY: в буфер попадают только куски `&str` и цифры ASCII.
            let text = unsafe { core::str::from_utf8_unchecked(&self.buffer[..self.used]) };
            if self.stderr {
                error(text);
            } else {
                print(text);
            }
            self.used = 0;
        }
    }
}

/// Открыть файл на запись, при необходимости создав или обрезав его.
///
/// Два булевых аргумента вместо битовой маски: их здесь ровно столько, сколько
/// различает договор, и разбирать маску в каждой программе значило бы написать
/// тридцать строк библиотеки ради того, чтобы спрятать два вопроса.
pub fn open_write(path: &str, create: bool, truncate: bool) -> i64 {
    let mut flags = O_WRITE;
    if create {
        flags |= O_CREATE;
    }
    if truncate {
        flags |= O_TRUNC;
    }
    // SAFETY: срез живёт в памяти программы, длина — его собственная.
    unsafe { syscall(SYS_OPEN, path.as_ptr() as usize, path.len(), flags) }
}

/// Записать в дескриптор. Возвращает, сколько записано.
pub fn write(fd: i64, data: &[u8]) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: срез живёт в памяти программы, длина — его собственная.
    unsafe { syscall(SYS_WRITE, fd as usize, data.as_ptr() as usize, data.len()) }
}

/// Запись файла крупными кусками (фаза 65f).
///
/// Сеть отдаёт тело кусками по сегменту — полтора килобайта, меньше блока
/// ext2, — и каждый такой `write` стоил ядру частичного блока: прочитать блок,
/// записать его, переписать inode и сбросить счётчики тома. Здесь куски копятся
/// в буфере вызывающего (своей кучи у программ нет) и уходят целым буфером: при
/// буфере, кратном блоку, ядро пишет одни целые блоки.
pub struct FileWriter<'a> {
    fd: i64,
    buffer: &'a mut [u8],
    filled: usize,
}

impl<'a> FileWriter<'a> {
    pub fn new(fd: i64, buffer: &'a mut [u8]) -> Self {
        Self { fd, buffer, filled: 0 }
    }

    /// Принять кусок. `false` — запись не удалась (место кончилось).
    pub fn push(&mut self, mut data: &[u8]) -> bool {
        while !data.is_empty() {
            let take = (self.buffer.len() - self.filled).min(data.len());
            self.buffer[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled == self.buffer.len() && !self.flush() {
                return false;
            }
        }
        true
    }

    /// Отдать накопленное. Зовётся в конце — иначе хвост останется в буфере.
    pub fn flush(&mut self) -> bool {
        let mut done = 0usize;
        while done < self.filled {
            let wrote = write(self.fd, &self.buffer[done..self.filled]);
            if wrote <= 0 {
                return false;
            }
            done += wrote as usize;
        }
        self.filled = 0;
        true
    }
}

/// Создать каталог.
pub fn mkdir(path: &str, mode: u32) -> i64 {
    // SAFETY: срез живёт в памяти программы, длина — его собственная.
    unsafe { syscall(SYS_MKDIR, path.as_ptr() as usize, path.len(), mode as usize) }
}

/// Удалить файл или пустой каталог.
pub fn remove(path: &str) -> i64 {
    // SAFETY: срез живёт в памяти программы, длина — его собственная.
    unsafe { syscall(SYS_REMOVE, path.as_ptr() as usize, path.len(), 0) }
}

/// Создать файл с заданными правами и открыть его на запись.
///
/// Отличается от [`open_write`] тем, что права выбирает программа, а не ядро, и
/// тем, что занятое имя — отказ, а не «обрежу и открою». Нужно тому, кто
/// раскладывает чужие файлы: программа, положенная без бита исполнения, не
/// запустится, а положенная поверх существующей — испортит систему.
pub fn create(path: &str, mode: u16) -> i64 {
    // SAFETY: срез живёт в памяти программы, длина — его собственная.
    unsafe {
        syscall(
            user_abi::SYS_CREATE,
            path.as_ptr() as usize,
            path.len(),
            mode as usize,
        )
    }
}

/// Открыть файл на чтение. Отрицательный результат — код ошибки из `user_abi`.
///
/// Обёртки возвращают числа договора, а не `Result`: перевод кода в тип — это
/// уже библиотека, а здесь тридцать строк, целиком видимых глазом. Программа,
/// которой понадобится `Result`, построит его сама и там, где ей удобно.
pub fn open(path: &str) -> i64 {
    // SAFETY: срез живёт в памяти программы, длина — его собственная.
    unsafe { syscall(SYS_OPEN, path.as_ptr() as usize, path.len(), 0) }
}

/// Прочитать в буфер. Ноль означает конец файла.
pub fn read(fd: i64, buffer: &mut [u8]) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: буфер принадлежит программе и доступен ей на запись; ядро
    // проверит это ещё раз по своим таблицам.
    unsafe { syscall(SYS_READ, fd as usize, buffer.as_mut_ptr() as usize, buffer.len()) }
}

/// Прочитать из потока ввода. Ноль означает конец ввода, а не ошибку.
///
/// Вызов **останавливает программу** до тех пор, пока человек чего-нибудь не
/// наберёт: в этом и разница между потоком ввода и файлом, у которого конец
/// наступает сам. Неблокирующего чтения здесь нет, и обещать его сейчас значило
/// бы обещать поведение, которого не существует.
pub fn read_stdin(buffer: &mut [u8]) -> i64 {
    // SAFETY: буфер принадлежит программе и доступен ей на запись; ядро
    // проверит это ещё раз по своим таблицам.
    unsafe {
        syscall(
            SYS_READ,
            FD_STDIN,
            buffer.as_mut_ptr() as usize,
            buffer.len(),
        )
    }
}

/// Прочитать один байт ввода. `None` — ввод кончился.
///
/// Существует ради полноэкранных программ: в прямом режиме клавиша приезжает
/// последовательностью байтов, и разбирать её приходится по одному.
pub fn read_key() -> Option<u8> {
    let mut byte = [0u8; 1];
    match read_stdin(&mut byte) {
        1 => Some(byte[0]),
        _ => None,
    }
}

/// Прочитать строку без завершающего перевода.
///
/// `None` означает конец ввода до первого байта — это не то же самое, что
/// пустая строка, и различать их обязана программа: одно значит «человек нажал
/// Enter», другое — «спрашивать больше некого».
pub fn read_line(buffer: &mut [u8]) -> Option<&str> {
    let mut len = 0;
    while len < buffer.len() {
        let mut byte = [0u8; 1];
        if read_stdin(&mut byte) != 1 {
            // Ввод кончился. Если что-то уже набрано — это строка, и её надо
            // отдать; если нет — отдавать нечего.
            if len == 0 {
                return None;
            }
            break;
        }
        if byte[0] == b'\n' || byte[0] == b'\r' {
            break;
        }
        buffer[len] = byte[0];
        len += 1;
    }
    // Не-UTF-8 в строке — это байты, которых не набирала клавиатура: отдать их
    // как текст нельзя, а заменить вопросительными знаками значило бы соврать
    // про то, что было набрано.
    core::str::from_utf8(&buffer[..len]).ok()
}

/// Размер окна в знаках: столбцы и строки.
///
/// Нули означают, что окна нет вовсе — система работает в серийной консоли.
/// Программа, рисующая рамку, обязана этот случай различать: рамка шириной ноль
/// не рисуется, а не рисуется криво.
#[must_use]
pub fn window_size() -> (u32, u32) {
    // SAFETY: аргументов у вызова нет.
    let packed = unsafe { syscall(SYS_WINSIZE, 0, 0, 0) };
    if packed < 0 {
        return (0, 0);
    }
    let packed = packed as u64;
    ((packed >> 32) as u32, packed as u32)
}

/// Переключить терминал в прямой режим или вернуть в построчный.
///
/// В прямом режиме клавиша приезжает немедленно и без эха — так читает
/// клавиатуру всякая полноэкранная программа. Вернуть режим стоит самой
/// программе; ядро вернёт его и само, когда программа закончится, но полагаться
/// на уборку за собой — не то же самое, что убрать.
pub fn set_raw(raw: bool) -> i64 {
    let mode = if raw { TTY_RAW } else { TTY_LINE };
    // SAFETY: аргумент — число.
    unsafe { syscall(SYS_TTYMODE, mode, 0, 0) }
}

/// Напечатать в поток диагностики.
///
/// Отличается от [`print`] адресатом, а не оформлением: второй дескриптор идёт
/// в журнал системы, минуя окно. Полноэкранной программе это единственный
/// способ сказать слово, не испортив картинку.
pub fn error(text: &str) {
    // SAFETY: срез живёт в памяти программы, длина — его собственная.
    unsafe {
        syscall(SYS_WRITE, FD_STDERR, text.as_ptr() as usize, text.len());
    }
}

/// Напечатать число в поток диагностики.
pub fn error_num(value: i64) {
    Line::to_log().signed(value).send();
}

/// Переименовать файл или каталог.
///
/// Оба пути уезжают одним буфером: у системного вызова три аргумента, а нужно
/// четыре значения — два адреса и две длины. Почему выбрана склейка, а не
/// расширение соглашения о вызовах, сказано в договоре у `SYS_RENAME`.
pub fn rename(old: &str, new: &str) -> i64 {
    /// Столько же, сколько принимает ядро.
    const MAX_PATH: usize = 255;

    let mut buffer = [0u8; 2 * MAX_PATH];
    let total = old.len() + new.len();
    if old.is_empty() || new.is_empty() || total > buffer.len() {
        return ERR_BAD_PATH;
    }
    buffer[..old.len()].copy_from_slice(old.as_bytes());
    buffer[old.len()..total].copy_from_slice(new.as_bytes());
    // SAFETY: буфер живёт в памяти программы, длины — его собственные.
    unsafe { syscall(SYS_RENAME, buffer.as_ptr() as usize, old.len(), total) }
}

/// Закрыть дескриптор.
pub fn close(fd: i64) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: аргумент — число.
    unsafe { syscall(SYS_CLOSE, fd as usize, 0, 0) }
}

/// Спросить о файле, не открывая его.
pub fn stat(path: &str, out: &mut Stat) -> i64 {
    // SAFETY: и путь, и приёмник лежат в памяти программы; выравнивание `Stat`
    // обеспечено типом.
    unsafe {
        syscall(
            SYS_STAT,
            path.as_ptr() as usize,
            path.len(),
            core::ptr::from_mut(out) as usize,
        )
    }
}

/// Everything about a file, times included (24.11, `SYS_STATX`).
pub fn statx(path: &str, out: &mut user_abi::StatX) -> i64 {
    if path.is_empty() {
        return user_abi::ERR_BAD_PATH;
    }
    // SAFETY: the path and the answer are in the program's memory; `StatX`
    // is aligned by its type.
    unsafe { syscall(user_abi::SYS_STATX, path.as_ptr() as usize, path.len(), core::ptr::from_mut(out) as usize) }
}

/// Modification time of a file, Unix seconds UTC (0 — unknown or no file).
#[must_use]
pub fn mtime_of(path: &str) -> i64 {
    let mut info = user_abi::StatX::default();
    if statx(path, &mut info) < 0 { 0 } else { info.mtime }
}

/// Set the access/modification time of a file (24.11, `SYS_UTIMES`);
/// [`user_abi::TIME_NOW`] / [`user_abi::TIME_OMIT`] are understood.
pub fn set_times(path: &str, atime: i64, mtime: i64) -> i64 {
    if path.is_empty() {
        return user_abi::ERR_BAD_PATH;
    }
    let times = user_abi::FileTimes { atime, mtime };
    // SAFETY: the path and the times are in the program's memory.
    unsafe { syscall(user_abi::SYS_UTIMES, path.as_ptr() as usize, path.len(), core::ptr::from_ref(&times) as usize) }
}

/// От чьего имени исполняется программа.
#[must_use]
pub fn uid() -> u32 {
    // SAFETY: аргументов у вызова нет.
    let value = unsafe { syscall(SYS_GETUID, 0, 0, 0) };
    value.max(0) as u32
}

/// Номер этой программы — он же номер её задачи в ядре.
#[must_use]
pub fn pid() -> u64 {
    // SAFETY: аргументов у вызова нет.
    let value = unsafe { syscall(SYS_GETPID, 0, 0, 0) };
    value.max(0) as u64
}

/// На каком процессоре программа исполняется прямо сейчас.
///
/// Ответ устаревает сразу после возврата: ядро вправе перенести программу на
/// другой процессор в любой миг.
#[must_use]
pub fn cpu() -> u64 {
    // SAFETY: аргументов у вызова нет.
    let value = unsafe { syscall(user_abi::SYS_GETCPU, 0, 0, 0) };
    value.max(0) as u64
}

/// Группа, от имени которой исполняется программа.
#[must_use]
pub fn gid() -> u32 {
    // SAFETY: аргументов у вызова нет.
    let value = unsafe { syscall(SYS_GETGID, 0, 0, 0) };
    value.max(0) as u32
}

/// Уступить процессор, оставаясь готовой к исполнению.
pub fn yield_now() {
    // SAFETY: аргументов у вызова нет.
    unsafe {
        syscall(SYS_YIELD, 0, 0, 0);
    }
}

/// Уснуть на указанное число миллисекунд.
///
/// В отличие от [`yield_now`], спящая программа выходит из очереди на
/// исполнение: пока она спит, процессор достаётся другим — или не достаётся
/// никому, и тогда машина простаивает по-настоящему.
pub fn sleep_ms(ms: u64) {
    // SAFETY: аргумент — число.
    unsafe {
        syscall(SYS_SLEEP, ms as usize, 0, 0);
    }
}

/// Сколько миллисекунд работает система.
#[must_use]
pub fn uptime_ms() -> u64 {
    // SAFETY: аргументов у вызова нет; результат — беззнаковое число.
    let value = unsafe { syscall(SYS_UPTIME, 0, 0, 0) };
    value.max(0) as u64
}

/// Аргументы командной строки в том виде, в каком их передало ядро.
///
/// Программа получает их первыми двумя аргументами `_start`: число и адрес
/// массива указателей на строки с завершающим нулём. Строки лежат в её
/// собственном стеке — их положило туда ядро до входа в третье кольцо, — то
/// есть читаются как обычная память, без единого системного вызова.
///
/// Нулевой аргумент — путь, которым программу запустили; так это устроено во
/// всяком Unix, и программе, которая печатает своё имя в сообщении об ошибке,
/// взять его больше неоткуда.
pub struct Args {
    argc: usize,
    argv: *const *const u8,
}

impl Args {
    /// Обернуть то, что пришло в `_start`.
    ///
    /// # Safety
    ///
    /// Вызывать можно только с теми значениями, которые ядро передало в
    /// `_start`: указатель обязан вести на массив из `argc` строк, завершённых
    /// нулём. Сочинить их самому и получить чтение чужой памяти — ровно то, от
    /// чего эта пометка предостерегает.
    #[must_use]
    pub const unsafe fn new(argc: usize, argv: *const *const u8) -> Self {
        Self { argc, argv }
    }

    /// Сколько аргументов, включая нулевой.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.argc
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.argc == 0
    }

    /// Аргумент по номеру. `None`, если такого нет.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&str> {
        if index >= self.argc || self.argv.is_null() {
            return None;
        }
        // SAFETY: индекс проверен, массив построен ядром по контракту `new`.
        let pointer = unsafe { self.argv.add(index).read_unaligned() };
        if pointer.is_null() {
            return None;
        }

        // Длина ищется по завершающему нулю — с потолком: строка, у которой его
        // почему-то не оказалось, иначе увела бы поиск за пределы стека.
        let mut len = 0;
        while len < MAX_ARG_LEN {
            // SAFETY: читаем внутри строки, положенной ядром в стек этой
            // программы; предел не даёт выйти за него, даже если нуля нет.
            if unsafe { pointer.add(len).read() } == 0 {
                break;
            }
            len += 1;
        }

        // SAFETY: адрес и длина получены выше; строки приходят от ядра, которое
        // взяло их из командной строки — то есть из UTF-8.
        let bytes = unsafe { core::slice::from_raw_parts(pointer, len) };
        core::str::from_utf8(bytes).ok()
    }
}

/// Предел длины одного аргумента при поиске завершающего нуля.
const MAX_ARG_LEN: usize = 255;

/// Передвинуть позицию в открытом файле, вернуть новую.
///
/// `whence` — [`SEEK_SET`], [`SEEK_CUR`] или [`SEEK_END`]. Смещение знаковое:
/// `seek(fd, -16, SEEK_END)` — это «шестнадцать байт с конца», и именно так
/// читают хвост файла, не читая всего остального.
pub fn seek(fd: i64, offset: i64, whence: usize) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: аргументы — числа; ядро проверит дескриптор само.
    unsafe { syscall(SYS_SEEK, fd as usize, offset as usize, whence) }
}

/// Bring everything written to the disks (27.11, `FDCTL_SYNC` 1): call it
/// after writing a record that must survive a pulled plug (`pkg`'s registry).
pub fn sync() -> bool {
    // SAFETY: аргументы — числа.
    unsafe { syscall(user_abi::SYS_FDCTL, 0, user_abi::FDCTL_SYNC, 1) == 0 }
}

/// `fsync` of an open file (27.11, `FDCTL_SYNC` 0).
pub fn fsync(fd: usize) -> bool {
    // SAFETY: аргументы — числа.
    unsafe { syscall(user_abi::SYS_FDCTL, fd, user_abi::FDCTL_SYNC, 0) == 0 }
}

/// Размер открытого файла в байтах.
///
/// Написано через `seek`, а не через `stat`: `stat` спрашивает про имя, а имя
/// могло к этому моменту указывать уже на другой файл. Дескриптор указывает на
/// тот файл, который открыли.
pub fn file_size(fd: i64) -> i64 {
    let saved = seek(fd, 0, SEEK_CUR);
    if saved < 0 {
        return saved;
    }
    let size = seek(fd, 0, SEEK_END);
    // Позиция возвращается на место: измерение не должно менять состояние того,
    // что измеряют.
    seek(fd, saved, SEEK_SET);
    size
}

/// Прочитать очередную запись открытого каталога.
///
/// `true` — запись записана в `out`, `false` — каталог кончился. Отрицательный
/// код от ядра тоже даёт `false`: программе, перечисляющей каталог, отличать
/// «кончилось» от «сломалось» обычно нечем и незачем — а той, которой нужно,
/// доступен `readdir_raw`.
pub fn readdir(fd: i64, out: &mut Dirent) -> bool {
    readdir_raw(fd, out) == 1
}

/// То же, но с кодом ядра как есть: `1`, `0` или ошибка.
pub fn readdir_raw(fd: i64, out: &mut Dirent) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: структура принадлежит программе и доступна ей на запись; ядро
    // проверит это ещё раз по своим таблицам.
    unsafe {
        syscall(
            SYS_READDIR,
            fd as usize,
            core::ptr::from_mut(out) as usize,
            size_of::<Dirent>(),
        )
    }
}

/// Текущее время в секундах эпохи Unix, UTC.
///
/// Ноль означает «система не знает, который час», а не 1970 год: часов не было
/// ни у прошивки, ни у платы. Программе, ставящей метку, эти два случая
/// различать обязательно.
pub fn time_now() -> u64 {
    // SAFETY: аргументов у вызова нет; результат — беззнаковое число.
    let value = unsafe { syscall(SYS_TIME, 0, 0, 0) };
    value.max(0) as u64
}

/// Запустить программу отдельной задачей и вернуть её номер.
///
/// `line` — путь и аргументы одной строкой, как их набирают в оболочке. Права
/// достаются те же, что у запускающего; чтобы отдать другие, есть
/// [`spawn_as`].
pub fn spawn(line: &str) -> i64 {
    // SAFETY: строка живёт в памяти программы, длина — её собственная.
    unsafe { syscall(SYS_SPAWN, line.as_ptr() as usize, line.len(), SPAWN_INHERIT) }
}

/// То же, но от имени указанных `uid`/`gid`.
///
/// Снизить права вправе кто угодно, повысить — никто: ядро отвечает
/// `ERR_PERMISSION`, если запускающий не root, а просят чужие.
pub fn spawn_as(line: &str, uid: u32, gid: u32) -> i64 {
    let who = ((uid as usize) << 32) | gid as usize;
    // SAFETY: строка живёт в памяти программы, длина — её собственная.
    unsafe { syscall(SYS_SPAWN, line.as_ptr() as usize, line.len(), who) }
}

/// Завести канал. Возвращает пару `(читающий, пишущий)` или отказ.
///
/// Канал — это байты от одной задачи к другой. Тому, кто отдаёт конец
/// запускаемой программе, придётся закрыть свою копию: пока она жива, на другом
/// конце не наступит конца файла — живой писатель есть, значит данные ещё
/// могут прийти.
pub fn pipe() -> Result<(i64, i64), i64> {
    // SAFETY: аргументов нет, возврат — число.
    let packed = unsafe { syscall(SYS_PIPE, 0, 0, 0) };
    if packed < 0 {
        return Err(packed);
    }
    Ok((packed >> 32, packed & 0xFFFF_FFFF))
}

/// Запустить программу, назвав ей стандартный ввод и вывод.
///
/// `stdin`/`stdout` — дескрипторы концов канала либо [`LAUNCH_KEEP`], если поток
/// оставить как есть. `uid`/`gid` — от чьего имени; `None` означает «от того же,
/// от кого запускают».
///
/// Дескрипторы **не закрываются**: закрыть их — дело вызывающего, и сделать это
/// надо сразу после запуска, иначе конец файла не наступит никогда.
pub fn launch(line: &str, who: Option<(u32, u32)>, stdin: i64, stdout: i64) -> i64 {
    let who = match who {
        Some((uid, gid)) => (u64::from(uid) << 32) | u64::from(gid),
        None => SPAWN_INHERIT as u64,
    };
    let request = Launch {
        command: line.as_ptr() as u64,
        command_len: line.len() as u64,
        who,
        stdin,
        stdout,
    };
    // SAFETY: структура лежит в памяти этой программы и живёт до конца вызова;
    // ядро прочитает её и проверит адреса по своим таблицам.
    unsafe { syscall(SYS_LAUNCH, core::ptr::addr_of!(request) as usize, 0, 0) }
}

/// Оставить поток программы как есть — см. [`launch`].
pub const KEEP: i64 = LAUNCH_KEEP;

/// [`Window::set_owner`] по номеру окна (программы каркаса `app` своего
/// `Window` в руках не держат — номер даёт `app::window_id`).
pub fn set_window_owner(window: i64, owner: i64, flags: u32) -> i64 {
    // SAFETY: аргументы — числа.
    insist(|| unsafe { syscall(user_abi::SYS_WINOWNER, window as usize, owner as usize, flags as usize) })
}

/// Наблюдение за каталогами (20.11, [`user_abi::SYS_FSWATCH`]): очередь
/// событий — дескриптор; закрывается [`close`].
pub fn fswatch_open() -> i64 {
    // SAFETY: аргументы — числа.
    unsafe { syscall(user_abi::SYS_FSWATCH, user_abi::FSWATCH_OPEN << 32, 0, 0) }
}

/// Следить за каталогом `path` (маска `FSN_*`, ноль — всё). Номер наблюдения
/// или отказ.
pub fn fswatch_add(fd: i64, path: &str, mask: u32) -> i64 {
    if fd < 0 {
        return fd;
    }
    let packed = ((mask as usize) << 32) | path.len();
    // SAFETY: строка живёт в памяти программы, длина — её собственная.
    unsafe { syscall(user_abi::SYS_FSWATCH, (user_abi::FSWATCH_ADD << 32) | fd as usize, path.as_ptr() as usize, packed) }
}

/// Снять наблюдение.
pub fn fswatch_remove(fd: i64, wd: i64) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: аргументы — числа.
    unsafe { syscall(user_abi::SYS_FSWATCH, (user_abi::FSWATCH_REMOVE << 32) | fd as usize, wd as usize, 0) }
}

/// Событие наблюдения: номер, маска `FSN_*` и имя в каталоге.
#[derive(Clone, Debug)]
pub struct FsChange {
    pub wd: i32,
    pub mask: u32,
    pub name: alloc::string::String,
}

/// Забрать накопившиеся события (не ждёт; пусто — ничего не случилось).
#[must_use]
pub fn fswatch_read(fd: i64) -> alloc::vec::Vec<FsChange> {
    let mut out = alloc::vec::Vec::new();
    if fd < 0 {
        return out;
    }
    let mut buffer = [0u8; 4096];
    loop {
        // SAFETY: буфер — память программы, длина — его собственная.
        let got = unsafe { syscall(user_abi::SYS_FSWATCH, (user_abi::FSWATCH_READ << 32) | fd as usize, buffer.as_mut_ptr() as usize, buffer.len()) };
        if got <= 0 {
            break;
        }
        let got = got as usize;
        let mut at = 0usize;
        while at + 16 <= got {
            let word = |offset: usize| u32::from_ne_bytes([buffer[at + offset], buffer[at + offset + 1], buffer[at + offset + 2], buffer[at + offset + 3]]);
            let (wd, mask, len) = (word(0) as i32, word(4), word(12) as usize);
            let name_bytes = &buffer[(at + 16).min(got)..(at + 16 + len).min(got)];
            let end = name_bytes.iter().position(|byte| *byte == 0).unwrap_or(name_bytes.len());
            let name = core::str::from_utf8(&name_bytes[..end]).unwrap_or("").into();
            out.push(FsChange { wd, mask, name });
            at += 16 + len;
        }
        if got < buffer.len() / 2 {
            break;
        }
    }
    out
}

fn package_call(op: usize, name: &str, buffer: &mut [u8]) -> i64 {
    if name.is_empty() || name.len() > buffer.len() {
        return user_abi::ERR_BAD_PATH;
    }
    buffer[..name.len()].copy_from_slice(name.as_bytes());
    // SAFETY: буфер свой, длина — его.
    unsafe { syscall(user_abi::SYS_PROCINFO, op | (name.len() << 8), buffer.as_mut_ptr() as usize, buffer.len()) }
}

/// Кто работает из пакета `name` (23.12): номера и программы. Пусто — пакет
/// свободен.
#[must_use]
pub fn package_users(name: &str) -> alloc::vec::Vec<(u32, alloc::string::String)> {
    let mut buffer = alloc::vec![0u8; 8192];
    let got = package_call(user_abi::PROCINFO_PACKAGE_USERS, name, &mut buffer);
    let text = core::str::from_utf8(&buffer[..usize::try_from(got).unwrap_or(0)]).unwrap_or("");
    text.lines().filter_map(|line| line.split_once('\t')).filter_map(|(task, path)| Some((task.parse().ok()?, path.into()))).collect()
}

/// Взять имя пакета на время замены его файлов: `0`, `ERR_EXISTS` (из пакета
/// работают, `force` не спрашивает), `ERR_AGAIN` (имя у другого `pkg`).
pub fn package_claim(name: &str, force: bool) -> i64 {
    let mut buffer = [0u8; 256];
    let op = user_abi::PROCINFO_PACKAGE_CLAIM | if force { user_abi::PACKAGE_FORCE << 8 } else { 0 };
    package_call(op, name, &mut buffer)
}

/// Отдать взятое имя (конец программы отдаёт его сам).
pub fn package_release(name: &str) {
    let mut buffer = [0u8; 256];
    let _ = package_call(user_abi::PROCINFO_PACKAGE_RELEASE, name, &mut buffer);
}

/// Сказать ядру, что список отложенных пакетов другой.
pub fn package_pending_changed() {
    // SAFETY: аргументы — числа.
    let _ = unsafe { syscall(user_abi::SYS_PROCINFO, user_abi::PROCINFO_PACKAGE_PENDING, 0, 0) };
}

/// Держит ли кто-нибудь файл открытым или отображённым.
#[must_use]
pub fn file_held(path: &str) -> bool {
    let mut buffer = [0u8; 256];
    package_call(user_abi::PROCINFO_FILE_HELD, path, &mut buffer) == 1
}

/// Дождаться конца задачи и узнать её код возврата.
///
/// Останавливает программу до тех пор, пока та не закончится. `ERR_NO_TASK`
/// означает, что ждать нечего: такой задачи нет — и это не то же самое, что
/// «ещё работает».
pub fn wait(task: i64) -> i64 {
    if task < 0 {
        return task;
    }
    // SAFETY: аргументы — числа.
    unsafe { syscall(SYS_WAIT, task as usize, 0, 0) }
}

/// Спросить, не закончилась ли задача, **не** дожидаясь этого.
///
/// `ERR_AGAIN` — ещё работает. Именно так супервизор присматривает за
/// несколькими службами сразу: ожидание остановило бы его на первой.
pub fn wait_now(task: i64) -> i64 {
    if task < 0 {
        return task;
    }
    // SAFETY: аргументы — числа.
    unsafe { syscall(SYS_WAIT, task as usize, WAIT_NOHANG, 0) }
}

/// Прочитать кусок файла с указанного смещения.
///
/// Написано через [`seek`], а не отдельным вызовом: `pread` в ядре сегодня нет,
/// а программе, читающей контейнер по частям, эти две строки всё равно
/// пришлось бы писать у себя.
pub fn read_at(fd: i64, offset: u64, buffer: &mut [u8]) -> i64 {
    let moved = seek(fd, offset as i64, SEEK_SET);
    if moved < 0 {
        return moved;
    }
    read(fd, buffer)
}

// ---------------------------------------------------------------------------
// Сеть
// ---------------------------------------------------------------------------

/// Завести сокет UDP. Возвращает его номер или отрицательный код ошибки.
pub fn socket() -> i64 {
    // SAFETY: аргумент — число.
    unsafe { syscall(SYS_SOCKET, SOCK_UDP, 0, 0) }
}

/// Завести соединение TCP.
pub fn stream() -> i64 {
    // SAFETY: аргумент — число.
    unsafe { syscall(SYS_SOCKET, SOCK_TCP, 0, 0) }
}

/// Открыть сокет-дескриптор (фаза 65a): `tcp` — поток, иначе датаграммы;
/// `nonblock` — не ждать.
pub fn sockfd(tcp: bool, nonblock: bool) -> i64 {
    let kind = if tcp { SOCK_TCP } else { SOCK_UDP };
    let flags = if nonblock { user_abi::SOCK_NONBLOCK } else { 0 };
    // SAFETY: аргументы — числа.
    unsafe { syscall(user_abi::SYS_SOCKFD, kind, flags, 0) }
}

/// Действие над сокетом-дескриптором (фаза 65a): `user_abi::SOCKCTL_*`.
pub fn sockctl(fd: i64, op: usize, arg: usize) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: аргументы — числа; у `SOCKCTL_INFO` аргумент — адрес, его
    // проверяет ядро, и его даёт [`sock_info`].
    unsafe { syscall(user_abi::SYS_SOCKCTL, fd as usize, op, arg) }
}

/// Что известно о сокете-дескрипторе (фаза 65a).
pub fn sock_info(fd: i64, out: &mut user_abi::SockInfo) -> i64 {
    sockctl(fd, user_abi::SOCKCTL_INFO, out as *mut user_abi::SockInfo as usize)
}

/// Начать слушать входящие соединения.
pub fn listen(socket: i64) -> i64 {
    if socket < 0 {
        return socket;
    }
    // SAFETY: аргумент — число.
    unsafe { syscall(SYS_LISTEN, socket as usize, 0, 0) }
}

/// Забрать установленное соединение. `ERR_AGAIN` — очередь пуста.
pub fn accept(socket: i64) -> i64 {
    if socket < 0 {
        return socket;
    }
    // SAFETY: аргумент — число.
    unsafe { syscall(SYS_ACCEPT, socket as usize, 0, 0) }
}

/// Закрыть свою половину соединения: читать можно, писать больше нет.
pub fn shutdown(socket: i64) -> i64 {
    if socket < 0 {
        return socket;
    }
    // SAFETY: аргумент — число.
    unsafe { syscall(SYS_SHUTDOWN, socket as usize, 0, 0) }
}

/// Состояние соединения.
pub fn stream_state(socket: i64) -> Option<StreamState> {
    if socket < 0 {
        return None;
    }
    let mut out = StreamState::default();
    // SAFETY: структура живёт в памяти программы.
    let result = unsafe {
        syscall(SYS_STREAMSTATE, socket as usize, (&raw mut out) as usize, 0)
    };
    (result == 0).then_some(out)
}

/// Дождаться, пока соединение установится.
///
/// Возвращает `false`, если за отведённое время связь не поднялась или была
/// оборвана. Ожидание здесь, а не в ядре, намеренно: сколько ждать — решение
/// программы, и она же решает, чем заняться, пока ждёт.
pub fn wait_connected(socket: i64, timeout_ms: u64) -> bool {
    let deadline = uptime_ms() + timeout_ms;
    loop {
        match stream_state(socket) {
            Some(state) if state.reset != 0 => return false,
            Some(state) if state.open != 0 => return true,
            Some(_) => {}
            None => return false,
        }
        if uptime_ms() >= deadline {
            return false;
        }
        sleep_ms(5);
    }
}

/// Привязать сокет к порту; ноль означает «любой свободный».
pub fn bind(socket: i64, port: u16) -> i64 {
    if socket < 0 {
        return socket;
    }
    // SAFETY: аргументы — числа.
    unsafe { syscall(SYS_BIND, socket as usize, usize::from(port), 0) }
}

/// Запомнить, кому этот сокет отправляет.
pub fn connect(socket: i64, address: u32, port: u16) -> i64 {
    if socket < 0 {
        return socket;
    }
    // SAFETY: аргументы — числа.
    unsafe { syscall(SYS_CONNECT, socket as usize, address as usize, usize::from(port)) }
}

/// Отправить датаграмму. `ERR_AGAIN` означает «ещё выясняется адрес соседа».
pub fn send(socket: i64, data: &[u8]) -> i64 {
    if socket < 0 {
        return socket;
    }
    // SAFETY: срез живёт в памяти программы, длина — его собственная.
    unsafe { syscall(SYS_SEND, socket as usize, data.as_ptr() as usize, data.len()) }
}

/// Отправить датаграмму, повторяя попытки, пока выясняется адрес соседа.
///
/// Отдельно от [`send`] потому, что `ERR_AGAIN` при первой же отправке —
/// обычное дело (ARP ещё не ответил), и писать этот цикл у себя пришлось бы
/// каждому.
pub fn send_waiting(socket: i64, data: &[u8], attempts: u32) -> i64 {
    for _ in 0..attempts {
        let sent = send(socket, data);
        if sent != ERR_AGAIN {
            return sent;
        }
        sleep_ms(5);
    }
    ERR_AGAIN
}

/// Забрать датаграмму. `ERR_AGAIN` — очереди пока нет.
pub fn recv(socket: i64, buffer: &mut [u8]) -> i64 {
    if socket < 0 {
        return socket;
    }
    // SAFETY: буфер живёт в памяти программы, длина — его собственная.
    unsafe { syscall(SYS_RECV, socket as usize, buffer.as_mut_ptr() as usize, buffer.len()) }
}

/// Ждать датаграмму до `timeout_ms` миллисекунд.
pub fn recv_waiting(socket: i64, buffer: &mut [u8], timeout_ms: u64) -> i64 {
    let deadline = uptime_ms() + timeout_ms;
    loop {
        let got = recv(socket, buffer);
        if got != ERR_AGAIN {
            return got;
        }
        if uptime_ms() >= deadline {
            return ERR_AGAIN;
        }
        sleep_ms(5);
    }
}

/// Кто прислал последнюю принятую датаграмму.
pub fn peer(socket: i64) -> Option<Peer> {
    if socket < 0 {
        return None;
    }
    let mut out = Peer::default();
    // SAFETY: структура живёт в памяти программы.
    let result = unsafe {
        syscall(SYS_PEER, socket as usize, (&raw mut out) as usize, 0)
    };
    (result == 0).then_some(out)
}

/// Закрыть сокет.
pub fn close_socket(socket: i64) -> i64 {
    if socket < 0 {
        return socket;
    }
    // SAFETY: аргумент — число.
    unsafe { syscall(SYS_CLOSE_SOCKET, socket as usize, 0, 0) }
}

/// Apply a DHCP lease with its server, term and second DNS server (25.11).
/// Root only; `ERR_PERMISSION` also when the adapter is set by hand or off.
pub fn netconf_lease(lease: &user_abi::NetLease) -> i64 {
    // SAFETY: the structure lives in the program's memory, its own length.
    unsafe {
        syscall(
            SYS_NETCONF,
            (lease as *const user_abi::NetLease) as usize,
            core::mem::size_of::<user_abi::NetLease>(),
            0,
        )
    }
}

/// Задать настройки интерфейса. Только root.
pub fn netconf(config: &NetConfig) -> i64 {
    // SAFETY: структура живёт в памяти программы, длина — её собственная.
    unsafe {
        syscall(
            SYS_NETCONF,
            (config as *const NetConfig) as usize,
            core::mem::size_of::<NetConfig>(),
            0,
        )
    }
}

/// Заполнить буфер случайными байтами.
///
/// Возвращает `false`, только если ядро отказалось: с буфером программы этого
/// не случается, но проверять всё равно надо — ключ, собранный из
/// неинициализированного массива, выглядит как ключ.
pub fn random(buffer: &mut [u8]) -> bool {
    // SAFETY: буфер живёт в памяти программы, длина — его собственная.
    let result = unsafe {
        syscall(SYS_RANDOM, buffer.as_mut_ptr() as usize, buffer.len(), 0)
    };
    result == buffer.len() as i64
}

/// Ключи SSH живой системы, найденные загрузчиком на флешке (фаза 68o).
/// Возвращает, сколько байт записано в `buffer`; ноль — ключей нет.
pub fn live_keys(buffer: &mut [u8]) -> usize {
    // SAFETY: буфер живёт в памяти программы, длина — его собственная.
    let result = unsafe { syscall(user_abi::SYS_LIVE_KEYS, buffer.as_mut_ptr() as usize, buffer.len(), 0) };
    if result < 0 { 0 } else { result as usize }
}

/// Карточка уведомления на столе (10.12.2026, `SYS_NOTIFY`). Номер карточки
/// или `None` — ядро старее или отказало.
pub fn notify_post(title: &str, body: &str) -> Option<u32> {
    notify_post_as("", title, body)
}

/// То же с именем программы для шапки карточки (`""` — имя задачи).
pub fn notify_post_as(app: &str, title: &str, body: &str) -> Option<u32> {
    notify_wire(app, title, body, None, 0)
}

/// [`notify_update`] с кнопкой (23.12): `action` — её подпись и что открыть:
/// `settings:update`, `settings:components` (страница «Параметров») или `self`
/// (сама программа). Другого ядро не откроет. Без действия у карточки одна
/// кнопка — «Закрыть».
pub fn notify_with(over: Option<u32>, quiet: bool, app: &str, title: &str, body: &str, action: Option<(&str, &str)>) -> Option<u32> {
    let flags = if quiet { user_abi::NOTIFY_QUIET | user_abi::NOTIFY_ONGOING } else { 0 };
    notify_wire(app, title, body, action, flags | (over.unwrap_or(0) as usize) << user_abi::NOTIFY_OVER_SHIFT)
}

/// Начало долгой работы (23.12): карточка всплывает, а запись в списке живёт,
/// пока её не сменит итог ([`notify_update`]) или не кончится этот процесс.
pub fn notify_start(app: &str, title: &str, body: &str) -> Option<u32> {
    notify_wire(app, title, body, None, user_abi::NOTIFY_ONGOING)
}

/// Обновить карточку `over` и её запись в списке (`None` — новая).
///
/// `quiet` — ход работы: запись меняется на месте, карточка не всплывает, а
/// запись, которую человек убрал, не возвращается. Без `quiet` — итог: он
/// показывается карточкой, даже если запись о ходе уже убрали. Ответ — номер
/// для следующего вызова.
pub fn notify_update(over: Option<u32>, quiet: bool, app: &str, title: &str, body: &str) -> Option<u32> {
    notify_with(over, quiet, app, title, body, None)
}

/// Убрать карточку `id` и её запись.
pub fn notify_close(id: u32) {
    let flags = user_abi::NOTIFY_CLOSE | (id as usize) << user_abi::NOTIFY_OVER_SHIFT;
    // SAFETY: текста нет — адрес не читается.
    let _ = unsafe { syscall(user_abi::SYS_NOTIFY, 0, 0, flags) };
}

fn notify_wire(app: &str, title: &str, body: &str, action: Option<(&str, &str)>, flags: usize) -> Option<u32> {
    let app: alloc::string::String = app.chars().filter(|c| *c != '\n').take(48).collect();
    let mut wire = app.clone();
    let mut flags = flags;
    if let Some((label, open)) = action {
        flags |= user_abi::NOTIFY_ACTION;
        wire.push_str(&alloc::format!("{}\t{}\n", label.replace(['\n', '\t'], " "), open.replace(['\n', '\t'], " ")));
    }
    wire.push_str(&title.replace('\n', " "));
    wire.push('\n');
    wire.push_str(body);
    if wire.len() > user_abi::NOTIFY_MAX {
        let mut end = user_abi::NOTIFY_MAX;
        while !wire.is_char_boundary(end) {
            end -= 1;
        }
        wire.truncate(end);
    }
    // SAFETY: строка живёт в памяти программы, длина — её собственная.
    let id = unsafe { syscall(user_abi::SYS_NOTIFY, wire.as_ptr() as usize, wire.len(), app.len() | flags) };
    u32::try_from(id).ok().filter(|id| *id > 0)
}

/// Строка о системе (10.12.2026, `SYS_SYSTEXT`): `user_abi::SYSTEXT_*`.
#[must_use]
pub fn system_text(key: usize) -> Option<alloc::string::String> {
    let mut buffer = [0u8; 256];
    // SAFETY: буфер живёт в памяти программы, длина — его собственная.
    let total = unsafe { syscall(user_abi::SYS_SYSTEXT, key, buffer.as_mut_ptr() as usize, buffer.len()) };
    let total = usize::try_from(total).ok()?;
    Some(alloc::string::String::from_utf8_lossy(&buffer[..total.min(buffer.len())]).into_owned())
}

/// Сырой системный вызов с тремя числами (для `FossAi.Native.Syscall`).
///
/// # Safety
///
/// Как у любого вызова ядра: числа-адреса должны указывать на живую память
/// программы; `number` ядро проверяет само.
pub unsafe fn raw_syscall(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
    // SAFETY: контракт функции.
    unsafe { syscall(number, a0, a1, a2) }
}

/// Положить текст в буфер обмена стола (02.11).
pub fn clipboard_set(text: &str) -> bool {
    // SAFETY: строка живёт в памяти программы, длина — её собственная.
    let result = unsafe { syscall(user_abi::SYS_CLIPBOARD, user_abi::CLIP_SET, text.as_ptr() as usize, text.len()) };
    result == 0
}

/// Текст буфера обмена стола.
#[must_use]
pub fn clipboard_get() -> alloc::string::String {
    clipboard_read(user_abi::CLIP_GET)
}

/// Положить в буфер обмена файлы (24.11): `cut` — вырезаны (вставка их
/// переносит). Текстом буфера становятся пути; программы Wayland (Wine)
/// видят `text/uri-list`.
pub fn clipboard_set_files(paths: &[alloc::string::String], cut: bool) -> bool {
    if paths.is_empty() {
        return false;
    }
    let mut wire = alloc::string::String::from(if cut { "m" } else { "c" });
    for path in paths {
        wire.push('\n');
        wire.push_str(path);
    }
    // SAFETY: строка живёт в памяти программы, длина — её собственная.
    let result = unsafe { syscall(user_abi::SYS_CLIPBOARD, user_abi::CLIP_SET_FILES, wire.as_ptr() as usize, wire.len()) };
    result == 0
}

/// Файлы в буфере обмена (24.11): пути и «вырезаны ли». `None` — файлов нет.
#[must_use]
pub fn clipboard_get_files() -> Option<(alloc::vec::Vec<alloc::string::String>, bool)> {
    let wire = clipboard_read(user_abi::CLIP_GET_FILES);
    let mut lines = wire.split('\n');
    let cut = match lines.next()? {
        "m" => true,
        "c" => false,
        _ => return None,
    };
    let paths: alloc::vec::Vec<alloc::string::String> = lines.filter(|line| !line.is_empty()).map(alloc::string::String::from).collect();
    (!paths.is_empty()).then_some((paths, cut))
}

/// The desktop shows a half-transparent copy of dragged things under the
/// pointer (27.11, `CLIP_DRAG`): `items` - up to three `(is a folder, name)`,
/// the first in front; `count` - how many in all. Empty `items` - take it
/// away.
pub fn drag_ghost(items: &[(bool, &str)], count: usize) -> bool {
    let mut wire = alloc::string::String::new();
    if !items.is_empty() {
        wire.push_str(&alloc::format!("{count}"));
        for (folder, name) in items.iter().take(3) {
            wire.push('\n');
            wire.push_str(if *folder { "d " } else { "f " });
            wire.push_str(&name.replace('\n', " "));
        }
    }
    // SAFETY: строка живёт в памяти программы, длина — её собственная.
    let result = unsafe { syscall(user_abi::SYS_CLIPBOARD, user_abi::CLIP_DRAG, wire.as_ptr() as usize, wire.len()) };
    result == 0
}

/// Was the drag of `paths` released on the desktop (27.11, `CLIP_DROP`)?
/// The folder to put them in (the desktop folder or a folder icon there);
/// `None` - somewhere else.
#[must_use]
pub fn drop_target(paths: &[alloc::string::String]) -> Option<alloc::string::String> {
    let wire = paths.join("\n");
    let mut buffer = alloc::vec![0u8; wire.len().max(4096) + 1];
    buffer[..wire.len()].copy_from_slice(wire.as_bytes());
    // SAFETY: буфер живёт в памяти программы, длина — его собственная.
    let result = unsafe { syscall(user_abi::SYS_CLIPBOARD, user_abi::CLIP_DROP, buffer.as_mut_ptr() as usize, buffer.len()) };
    if result <= 0 {
        return None;
    }
    let count = (result as usize).min(buffer.len());
    core::str::from_utf8(&buffer[..count]).ok().map(alloc::string::String::from)
}

/// Desktop icons dropped on this program's window (27.11, `CLIP_TAKE`):
/// `(mode, paths)` - `'c'` copy (Ctrl), `'M'` move (Shift), `'m'` the
/// program's rule (the same volume moves, another copies). Asked when the
/// window hears the pointer; taken once.
#[must_use]
pub fn desktop_drop_take() -> Option<(char, alloc::vec::Vec<alloc::string::String>)> {
    let mut buffer = alloc::vec![0u8; 64 * 1024];
    // SAFETY: буфер живёт в памяти программы, длина — его собственная.
    let result = unsafe { syscall(user_abi::SYS_CLIPBOARD, user_abi::CLIP_TAKE, buffer.as_mut_ptr() as usize, buffer.len()) };
    if result <= 0 {
        return None;
    }
    let text = core::str::from_utf8(&buffer[..(result as usize).min(buffer.len())]).ok()?;
    let mut lines = text.split('\n');
    let mode = lines.next()?.chars().next()?;
    let paths: alloc::vec::Vec<alloc::string::String> = lines.filter(|line| !line.is_empty()).map(alloc::string::String::from).collect();
    (!paths.is_empty()).then_some((mode, paths))
}

/// The picture on the clipboard as a PNG (28.11, `CLIP_GET_IMAGE`); `None` -
/// no picture.
#[must_use]
pub fn clipboard_get_image() -> Option<alloc::vec::Vec<u8>> {
    // SAFETY: без памяти программы - спрашивается только длина.
    let total = unsafe { syscall(user_abi::SYS_CLIPBOARD, user_abi::CLIP_GET_IMAGE, 0, 0) };
    if total <= 0 {
        return None;
    }
    let mut buffer = alloc::vec::Vec::new();
    buffer.try_reserve_exact(total as usize).ok()?;
    buffer.resize(total as usize, 0);
    // SAFETY: буфер живёт в памяти программы, длина — его собственная.
    let got = unsafe { syscall(user_abi::SYS_CLIPBOARD, user_abi::CLIP_GET_IMAGE, buffer.as_mut_ptr() as usize, buffer.len()) };
    // The picture changed in between: take the shorter.
    if got <= 0 {
        return None;
    }
    buffer.truncate((got as usize).min(buffer.len()));
    Some(buffer)
}

/// Номер изменения буфера обмена (растёт при каждом, 24.11).
#[must_use]
pub fn clipboard_seq() -> u32 {
    // SAFETY: без памяти программы.
    let result = unsafe { syscall(user_abi::SYS_CLIPBOARD, user_abi::CLIP_SEQ, 0, 0) };
    if result < 0 { 0 } else { result as u32 }
}

fn clipboard_read(action: usize) -> alloc::string::String {
    let mut buffer = alloc::vec![0u8; 4096];
    loop {
        // SAFETY: буфер живёт в памяти программы, длина — его собственная.
        let result = unsafe { syscall(user_abi::SYS_CLIPBOARD, action, buffer.as_mut_ptr() as usize, buffer.len()) };
        if result < 0 {
            return alloc::string::String::new();
        }
        let total = result as usize;
        if total <= buffer.len() {
            buffer.truncate(total);
            return alloc::string::String::from_utf8(buffer).unwrap_or_default();
        }
        if total > user_abi::CLIP_MAX || buffer.try_reserve_exact(total - buffer.len()).is_err() {
            return alloc::string::String::new();
        }
        buffer.resize(total, 0);
    }
}

/// «Открыть с помощью» (22.11, [`user_abi::SYS_OPEN_WITH`]): действие и вход
/// — ответ целиком (буфер растёт, пока ответ не поместится); `None` — отказ.
fn open_with_call(action: usize, input: &[u8]) -> Option<alloc::vec::Vec<u8>> {
    let mut buffer = alloc::vec![0u8; input.len().max(16 * 1024)];
    loop {
        buffer[..input.len()].copy_from_slice(input);
        // SAFETY: буфер живёт в памяти программы, длина — его собственная.
        let result = unsafe { syscall(user_abi::SYS_OPEN_WITH, action | (input.len() << 32), buffer.as_mut_ptr() as usize, buffer.len()) };
        if result < 0 {
            return None;
        }
        let total = result as usize;
        if total <= buffer.len() {
            buffer.truncate(total);
            return Some(buffer);
        }
        if total > (8 << 20) {
            return None;
        }
        buffer.resize(total, 0);
    }
}

/// Программы для файла `path`: строки `признак\tподпись\tкоманда\tзначок`.
#[must_use]
pub fn open_with_list(path: &str) -> alloc::string::String {
    open_with_call(user_abi::OPENWITH_LIST, path.as_bytes()).map(|bytes| alloc::string::String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

/// Значок программы из [`open_with_list`] — картинка FIMG.
#[must_use]
pub fn open_with_icon(key: &str) -> Option<alloc::vec::Vec<u8>> {
    if key.is_empty() {
        return None;
    }
    open_with_call(user_abi::OPENWITH_ICON, key.as_bytes())
}

/// Значок программы (23.12, `OPENWITH_PROGRAM_ICON`): `path` - исполняемый файл
/// (`/bin/…`, `/opt/…`, `.exe`) или имя из `/bin`, `size` - сторона в точках
/// (8…256). Ответ - `size * size * 4` байт R,G,B,A; `None` - своего значка нет.
#[must_use]
pub fn program_icon(path: &str, size: u32) -> Option<alloc::vec::Vec<u8>> {
    open_with_call(user_abi::OPENWITH_PROGRAM_ICON, alloc::format!("{size}\t{path}").as_bytes())
        .filter(|pixels| pixels.len() == (size * size * 4) as usize)
}

/// Запомнить программу для расширения («всегда открывать этой программой»).
pub fn open_with_remember(ext: &str, command: &str) -> bool {
    open_with_call(user_abi::OPENWITH_REMEMBER, alloc::format!("{ext}\t{command}").as_bytes()).is_some()
}

// ---- Settings store, «реестр» (24.11, [`user_abi::SYS_REGISTRY`]) ----------
//
// Keys `hive/path`, scopes `user` and `system`; names and the file format —
// `sysconf::store`. Example (a port registering itself, as root):
// `reg_set("system", "filetypes/.7z/openwith/7zip", "/opt/7zip/bin/7zfm")`.

/// One call of the store: answer bytes or the error code.
fn registry_call(action: usize, input: &[u8]) -> Result<alloc::vec::Vec<u8>, i64> {
    let mut buffer = alloc::vec![0u8; input.len().max(4096)];
    loop {
        buffer[..input.len()].copy_from_slice(input);
        // SAFETY: буфер живёт в памяти программы, длина — его собственная.
        let result = unsafe { syscall(user_abi::SYS_REGISTRY, action | (input.len() << 32), buffer.as_mut_ptr() as usize, buffer.len()) };
        if result < 0 {
            return Err(result);
        }
        let total = result as usize;
        if total <= buffer.len() {
            buffer.truncate(total);
            return Ok(buffer);
        }
        if total > (4 << 20) {
            return Err(user_abi::ERR_NO_SPACE);
        }
        buffer.resize(total, 0);
    }
}

/// Play PCM (03.12, the RDP client's sound): S16 LE stereo at
/// `user_abi::SOUND_RATE`; waits for room in the card's queue. Bytes taken,
/// or an error (`ERR_UNSUPPORTED` — no sound card).
pub fn sound_write(pcm: &[u8]) -> i64 {
    // SAFETY: the slice lives in the program's memory, its length is its own.
    unsafe { syscall(user_abi::SYS_SOUND, user_abi::SOUND_WRITE, pcm.as_ptr() as usize, pcm.len()) }
}

/// Pointer over the window `window` (03.12): a `WIN_CURSOR_*` shape; with
/// `WIN_CURSOR_IMAGE` — the program's own `image` (the RDP client shows the
/// remote computer's cursor).
pub fn window_cursor(window: i64, shape: usize, image: Option<&user_abi::CursorImage>) -> i64 {
    let arg = image.map_or(0, |image| core::ptr::from_ref(image) as usize);
    // SAFETY: the structure and the pixels it names live in the program's
    // memory; the kernel checks both before reading.
    unsafe { syscall(user_abi::SYS_WINCURSOR, window as usize, shape, arg) }
}

/// The system's time zone in minutes east of UTC (Moscow: 180), 03.12.
#[must_use]
pub fn tz_offset_minutes() -> i32 {
    // SAFETY: no arguments, nothing read or written.
    unsafe { syscall(user_abi::SYS_TZINFO, 0, 0, 0) as i32 }
}

/// Value of `key`: the person's, else the system's, else built in.
#[must_use]
pub fn reg_get(key: &str) -> Option<alloc::string::String> {
    registry_call(user_abi::REG_GET, key.as_bytes()).ok().map(|bytes| alloc::string::String::from_utf8_lossy(&bytes).into_owned())
}

/// Value of `key` in one scope (`user` or `system`).
#[must_use]
pub fn reg_get_in(scope: &str, key: &str) -> Option<alloc::string::String> {
    registry_call(user_abi::REG_GET_IN, alloc::format!("{scope}\t{key}").as_bytes()).ok().map(|bytes| alloc::string::String::from_utf8_lossy(&bytes).into_owned())
}

/// Set `key` in `scope`; `Err` — the error code (no rights, bad key).
pub fn reg_set(scope: &str, key: &str, value: &str) -> Result<(), i64> {
    registry_call(user_abi::REG_SET, alloc::format!("{scope}\t{key}\t{value}").as_bytes()).map(|_| ())
}

/// Remove `key` from `scope`.
pub fn reg_remove(scope: &str, key: &str) -> Result<(), i64> {
    registry_call(user_abi::REG_REMOVE, alloc::format!("{scope}\t{key}").as_bytes()).map(|_| ())
}

/// Keys under `prefix` with values (merged as [`reg_get`] reads them).
#[must_use]
pub fn reg_list(prefix: &str) -> alloc::vec::Vec<(alloc::string::String, alloc::string::String)> {
    let Ok(bytes) = registry_call(user_abi::REG_LIST, prefix.as_bytes()) else {
        return alloc::vec::Vec::new();
    };
    alloc::string::String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|line| line.split_once('\t').map(|(key, value)| (alloc::string::String::from(key), alloc::string::String::from(value))))
        .collect()
}

/// Change counter of the store: re-read cached options when it moved.
#[must_use]
pub fn reg_seq() -> u64 {
    // SAFETY: вызов без памяти программы.
    let result = unsafe { syscall(user_abi::SYS_REGISTRY, user_abi::REG_SEQ, 0, 0) };
    result.max(0) as u64
}

/// Rights of a file (`chmod`): owner or root.
pub fn chmod(path: &str, mode: u32) -> i64 {
    // SAFETY: путь живёт в памяти программы на время вызова.
    unsafe { syscall(user_abi::SYS_CHMOD, path.as_ptr() as usize, path.len(), mode as usize) }
}

/// Screen capture (22.11, [`user_abi::SYS_SCREENCAP`]): `action` is one of
/// `CAP_*`, the arguments are as the contract says.
///
/// # Safety
///
/// Pointers in `a1`/`a2` must point at memory of this program of the size the
/// action expects (a whole frame for `CAP_GRAB`).
pub unsafe fn screencap(action: usize, a1: usize, a2: usize) -> i64 {
    // SAFETY: the caller keeps the contract; the kernel checks the pages.
    unsafe { syscall(user_abi::SYS_SCREENCAP, action, a1, a2) }
}

/// Remote desktop input (29.11, [`user_abi::SYS_REMOTE`], root only):
/// keys and pointer of an RDP client into the desktop's input queues.
pub fn remote_input(action: usize, a1: usize, a2: usize) -> i64 {
    // SAFETY: plain numbers, no memory is passed.
    unsafe { syscall(user_abi::SYS_REMOTE, action, a1, a2) }
}

/// System sound loopback (23.11, [`user_abi::SOUND_LOOP_READ`]): frames from
/// `request.from` (or from now, `u64::MAX`) into `out`, 4 bytes a frame.
/// Answer — frames read (`request` says from which frame and what is now),
/// negative — error.
pub fn sound_loop_read(request: &mut user_abi::SoundLoop, out: &mut [u8]) -> i64 {
    request.buf = out.as_mut_ptr() as u64;
    request.cap = (out.len() / 4).min(u32::MAX as usize) as u32;
    request.got = 0;
    // SAFETY: the structure and the buffer live in this program; the kernel
    // writes at most `cap` frames.
    let r = unsafe { syscall(user_abi::SYS_SOUND, user_abi::SOUND_LOOP_READ, core::ptr::from_mut(request) as usize, 0) };
    if r < 0 { r } else { i64::from(request.got) }
}

/// Microphone (28.11, [`user_abi::SOUND_MIC_OPEN`]): open the HDA input with
/// a cursor of its own. Answer - a handle, negative - error
/// (`ERR_UNSUPPORTED`: no input, `ERR_LIMIT`: too many recordings).
pub fn mic_open() -> i64 {
    // SAFETY: no program memory.
    unsafe { syscall(user_abi::SYS_SOUND, user_abi::SOUND_MIC_OPEN, 0, 0) }
}

/// Whole S16 LE stereo 48 kHz frames of the open `handle` into `out`
/// ([`user_abi::SOUND_MIC_READ`]). Answer - bytes read, zero - nothing
/// within ~20 ms, negative - error.
pub fn mic_read(handle: i64, out: &mut [u8]) -> i64 {
    let request = user_abi::SoundMic {
        buf: out.as_mut_ptr() as u64,
        len: out.len().min(u32::MAX as usize) as u32,
        handle: handle as u32,
    };
    // SAFETY: the structure and the buffer live in this program; the kernel
    // writes at most `len` bytes.
    unsafe { syscall(user_abi::SYS_SOUND, user_abi::SOUND_MIC_READ, core::ptr::from_ref(&request) as usize, 0) }
}

/// Close the open `handle` ([`user_abi::SOUND_MIC_CLOSE`]); the end of the
/// program closes its opens too.
pub fn mic_close(handle: i64) -> i64 {
    // SAFETY: no program memory.
    unsafe { syscall(user_abi::SYS_SOUND, user_abi::SOUND_MIC_CLOSE, handle as usize, 0) }
}

/// Name of the microphone input ([`user_abi::SOUND_MIC_INFO`]) into `out`;
/// answer - its whole length, negative - no input.
pub fn mic_info(out: &mut [u8]) -> i64 {
    // SAFETY: the buffer lives in this program; the kernel writes at most its length.
    unsafe { syscall(user_abi::SYS_SOUND, user_abi::SOUND_MIC_INFO, out.as_mut_ptr() as usize, out.len()) }
}

/// Ask the kernel for a system sound ([`user_abi::SOUND_CUE`], 29.11):
/// `cue` - `user_abi::CUE_*`. The kernel decides (setting, busy card).
pub fn sound_cue(cue: usize) {
    // SAFETY: two plain integers, no program memory.
    let _ = unsafe { syscall(user_abi::SYS_SOUND, user_abi::SOUND_CUE, cue, 0) };
}

/// Исполнить команду оболочки ядра (фаза 68o). `out` — не короче
/// [`user_abi::KERNEL_COMMAND_OUT`]; ответ — сколько байт вывода или ошибка.
pub fn kernel_command(line: &str, out: &mut [u8]) -> i64 {
    if out.len() < user_abi::KERNEL_COMMAND_OUT {
        return user_abi::ERR_BAD_ADDRESS;
    }
    // SAFETY: строка и буфер живут в памяти программы, длины — их собственные.
    unsafe {
        syscall(
            user_abi::SYS_KERNEL_COMMAND,
            line.as_ptr() as usize,
            line.len(),
            out.as_mut_ptr() as usize,
        )
    }
}

/// Спросить, что система знает о своей сети.
pub fn netinfo(out: &mut NetInfo) -> i64 {
    // SAFETY: структура живёт в памяти программы, длина — её собственная.
    unsafe {
        syscall(
            SYS_NETINFO,
            (out as *mut NetInfo) as usize,
            core::mem::size_of::<NetInfo>(),
            0,
        )
    }
}

/// Узнать адрес по имени.
pub fn resolve(name: &str) -> Option<u32> {
    let mut out = [0u8; 4];
    // SAFETY: имя и буфер живут в памяти программы.
    let result = unsafe {
        syscall(SYS_RESOLVE, name.as_ptr() as usize, name.len(), out.as_mut_ptr() as usize)
    };
    (result == 0).then(|| u32::from_be_bytes(out))
}

/// Где лежат правки человека.
pub const CONFIG_ETC: &str = "/etc";

/// Где лежит эталон настроек, приехавший с образом.
pub const CONFIG_DEFAULTS: &str = "/usr/share/defaults/etc";

/// Найти настройку: сначала правку в `/etc`, потом эталон образа.
///
/// Возвращает **готовый путь**, а не открытый дескриптор: читают настройки
/// по-разному (кто целиком, кто построчно), а сказать человеку, откуда файл
/// взят, обязаны все — и для этого нужен именно путь.
///
/// Ровно то же делает ядро (`kernel/src/config.rs`), и по той же причине живёт
/// отдельно: правило одно, а сторон границы две. Зачем правило нужно, сказано
/// там же — `/etc` лежит на разделе состояния, обновление до него не
/// дотягивается, и умолчание, приехавшее с новым образом, иначе не досталось бы
/// никому.
#[must_use]
pub fn config_path(name: &str) -> Option<Path> {
    for prefix in [CONFIG_ETC, CONFIG_DEFAULTS] {
        let mut path = Path::from(prefix)?;
        if !path.join(name) {
            continue;
        }
        let mut info = Stat::default();
        if stat(path.as_str(), &mut info) == 0 && info.kind == user_abi::KIND_FILE {
            return Some(path);
        }
    }
    None
}

/// Поставить обновление системы из контейнера.
///
/// Возвращает [`user_abi::SLOT_A`] или [`user_abi::SLOT_B`] — слот, который
/// станет активным, — либо отрицательный код. Работает **минутами**: внутри
/// перелив десятков мегабайт в чужой раздел, и задача всё это время стоит в
/// ядре.
pub fn apply_update(path: &str) -> i64 {
    // SAFETY: путь живёт в памяти программы, длина — его собственная.
    unsafe { syscall(SYS_UPDATE, path.as_ptr() as usize, path.len(), 0) }
}

/// Start writing the update into the free slot and return at once (03.12,
/// [`user_abi::UPDATE_START`]); progress - [`update_status`].
pub fn update_start(path: &str) -> i64 {
    // SAFETY: the path lives in the program's memory, the length is its own.
    unsafe { syscall(SYS_UPDATE, path.as_ptr() as usize, path.len(), user_abi::UPDATE_START) }
}

/// Where the update is ([`user_abi::UPDATE_STATUS`]): the packed answer;
/// `text` gets the failure or the version.
pub fn update_status(text: &mut [u8]) -> i64 {
    // SAFETY: the buffer is the program's own and writable.
    unsafe { syscall(SYS_UPDATE, text.as_mut_ptr() as usize, text.len(), user_abi::UPDATE_STATUS) }
}

/// Tell Settings what `sysupdate` does ([`user_abi::UPDATE_REPORT`]).
pub fn update_report(text: &str) -> i64 {
    // SAFETY: the text lives in the program's memory, the length is its own.
    unsafe { syscall(SYS_UPDATE, text.as_ptr() as usize, text.len(), user_abi::UPDATE_REPORT) }
}

// ---------------------------------------------------------------------------
// Память по запросу
// ---------------------------------------------------------------------------

/// Попросить у ядра `len` байт безымянной памяти.
///
/// Возвращает адрес начала области либо отрицательный код договора:
/// [`user_abi::ERR_NO_SPACE`] — у машины нет свободных кадров,
/// [`ERR_LIMIT`] — столько не дадут одной задаче, [`user_abi::ERR_BAD_ADDRESS`]
/// — просили ноль байт. Число, а не `Result`, по той же причине, что и у
/// [`open`]: перевод кода в тип — это уже библиотека, а тут одна строка.
///
/// # Откуда взялся `flags`
///
/// Здесь до фазы 42 стояло, что флагов у этого вызова нет **намеренно**, и довод
/// был такой: достижимых состояний ровно два — «читать и писать» и «ничего», — а
/// второе это не признак у области, а её отсутствие; слово признаков с одним
/// законным значением обещало бы выбор, которого не существует, и потом всю
/// жизнь принимало бы аргумент, обязанный быть нулём.
///
/// Довод не отменён — он исчерпан: изменилось не мнение, а предмет. Появилось
/// второе достижимое состояние. [`MAP_HUGE`] просит разложить область крупными
/// страницами, по 2 МиБ вместо 4 КиБ, и это выбор с настоящей ценой по обе
/// стороны: гигабайт обычными страницами — четверть миллиона записей трансляции
/// и обход, упирающийся в промахи TLB, а не в память; крупными — пятьсот
/// двенадцать записей, но каждая требует непрерывного и выровненного на два
/// мебибайта отрезка физической памяти, а на раздробленной машине его может не
/// быть. Ноль означает «как раньше», и это не заглушка: обычные страницы
/// остаются правильным ответом всякому, кто не берёт сотни мегабайт подряд.
///
/// Проверять, что вышло, вызывающему нечем и незачем. Отказа на [`MAP_HUGE`] не
/// бывает вовсе: не нашлось отрезка — ядро разложит обычными страницами и вернёт
/// тот же самый адрес. Со стороны программы два исхода неразличимы, и в этом
/// весь смысл флага, который можно не проверять; сказать, что досталось на самом
/// деле, может только ядро, и оно говорит это в журнале.
///
/// Длина округляется вверх до страницы **ядром**, и обвязка этого не повторяет:
/// сколько именно досталось, знает только та сторона, которая раскладывала
/// таблицы. Программе, которой важен размер страницы, придётся спросить о нём
/// отдельно — сейчас спрашивать нечем, и это названный предел, а не забытая
/// функция.
///
/// Адрес приходит выровненным на страницу — иначе он не был бы началом
/// отображения, — то есть годится под любой тип, какой бывает у нас.
pub fn mmap(len: usize, flags: usize) -> i64 {
    // SAFETY: оба аргумента — числа. Никакого указателя программы вызов не
    // читает: память он не берёт у программы, а отдаёт ей.
    unsafe { syscall(SYS_MMAP, len, flags, 0) }
}

/// Отобразить кусок открытого файла в память программы.
///
/// Возвращает адрес, по которому лежит содержимое файла, начиная со смещения
/// `offset`, либо отрицательный код договора: [`user_abi::ERR_BAD_FD`] — такого
/// дескриптора нет, [`user_abi::ERR_BAD_ADDRESS`] — нулевая длина или смещение
/// не по границе страницы, [`ERR_LIMIT`] — столько не дадут одной задаче,
/// [`user_abi::ERR_NO_SPACE`] — кадров нет у машины,
/// [`user_abi::ERR_UNSUPPORTED`] — такой файл отобразить нельзя (каталог,
/// канал). Число, а не `Result`, по той же причине, что у [`open`] и [`mmap`]:
/// перевод кода в тип — это уже библиотека.
///
/// # Что с этим адресом можно и чего нельзя
///
/// **Только читать.** Запись — отказ страницы, то есть конец программы; почему
/// записи нет и что для неё пришлось бы завести, сказано в договоре у
/// [`user_abi::SYS_MMAP_FILE`]. Обвязка тут ничем не помогает и помочь не может:
/// у неё нет типа, которым можно было бы отдать «указатель, в который нельзя
/// писать», — `*const u8` от `*mut u8` отличает только вызывающий.
///
/// Страницы подкладываются **по обращению**, а не при вызове. Значит, вызов
/// возвращается быстро даже на большом файле, а платит за содержимое тот, кто
/// его коснулся: первое чтение каждой страницы стоит похода на носитель, и на
/// медленном диске это видно. Тому, кому нужен весь файл подряд и сразу,
/// дешевле [`read`] в свой буфер — это не тот же вызов другими словами, а
/// другой обмен.
///
/// Дескриптор после успешного вызова можно закрывать: область держит файл
/// сама. `fd` был нужен, чтобы назвать файл и проверить право его читать.
///
/// Освобождается область обычным [`munmap`] — тем же адресом и той же длиной,
/// какие здесь просили.
pub fn mmap_file(fd: i64, offset: u64, len: usize) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: аргументы — числа, ни одного указателя программы вызов не читает:
    // память он не берёт у неё, а отдаёт ей. Дескриптор, выравнивание смещения
    // и длину проверяет ядро по своей таблице файлов — нашим числам оно на
    // слово не верит.
    unsafe { syscall(SYS_MMAP_FILE, fd as usize, offset as usize, len) }
}

/// Вернуть ядру область, взятую [`mmap`] или [`mmap_file`]. Ноль — вернули.
///
/// Один вызов на оба случая: какая из областей задачи откуда взялась, помнит
/// ядро, а не программа, — и второе имя для одного действия было бы вторым
/// способом ошибиться, ничего не добавив.
///
/// `addr` и `len` обязаны **в точности** повторять то, что вернул [`mmap`] и что
/// у него просили: половину области отдать нельзя, и на попытку ядро отвечает
/// [`user_abi::ERR_BAD_ADDRESS`]. Почему так — сказано в договоре у
/// [`user_abi::SYS_MUNMAP`].
///
/// После удачного возврата ни один адрес из области не читается и не пишется:
/// обращение туда — отказ страницы, то есть конец программы. Держать в
/// переменных указатели внутрь возвращённой области поэтому бессмысленно, и
/// обвязка тут ничем не поможет — она не видит, кто их себе переписал.
pub fn munmap(addr: usize, len: usize) -> i64 {
    // SAFETY: аргументы — числа. Ядро само проверит, что такая область у этой
    // задачи есть; соврать ему адресом чужой памяти нельзя — своей таблице
    // областей оно верит, а не нам.
    unsafe { syscall(SYS_MUNMAP, addr, len, 0) }
}

/// Поменять права страниц своей безымянной памяти (фаза 56). См.
/// [`user_abi::SYS_MPROTECT`]; `prot` — [`user_abi::PROT_READ`] и соседи.
pub fn mprotect(addr: usize, len: usize, prot: usize) -> i64 {
    // SAFETY: аргументы — числа; какие страницы программе принадлежат, ядро
    // проверяет по своей таблице областей.
    unsafe { syscall(user_abi::SYS_MPROTECT, addr, len, prot) }
}

/// Путь, собираемый по кусочкам в буфере на стеке.
///
/// Существует потому, что куча у программы появилась только в фазе 47b и берётся
/// у ядра целым мегабайтом, а склеивать пути приходится
/// всем, кто ходит по дереву: `/opt` + имя пакета + путь внутри него. Своя
/// длина у каждого куска, общий предел — тот же, что принимает ядро.
pub struct Path {
    buffer: [u8; MAX_PATH],
    len: usize,
}

/// Самый длинный путь, который принимает ядро.
pub const MAX_PATH: usize = 255;

impl Path {
    #[must_use]
    pub const fn new() -> Self {
        Self { buffer: [0; MAX_PATH], len: 0 }
    }

    /// Начать путь с готовой строки. `None`, если она длиннее предела.
    #[must_use]
    pub fn from(text: &str) -> Option<Self> {
        let mut path = Self::new();
        path.push(text).then_some(path)
    }

    /// Дописать в конец. `false` означает, что не поместилось, — и путь при
    /// этом остаётся прежним, а не обрезанным: обрезанный путь указывает на
    /// другой файл, и работать с ним хуже, чем отказаться.
    pub fn push(&mut self, text: &str) -> bool {
        if self.len + text.len() > MAX_PATH {
            return false;
        }
        self.buffer[self.len..self.len + text.len()].copy_from_slice(text.as_bytes());
        self.len += text.len();
        true
    }

    /// Дописать компонент, поставив перед ним `/`, если его там ещё нет.
    pub fn join(&mut self, name: &str) -> bool {
        if self.len > 0 && self.buffer[self.len - 1] != b'/' && !self.push("/") {
            return false;
        }
        self.push(name)
    }

    /// Сколько байт занято — чтобы потом вернуться к этой длине.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Отбросить всё после указанной длины.
    ///
    /// Так путь переиспользуется в цикле: собрали `/opt/hello/bin/greet`,
    /// поработали, вернулись к `/opt/hello` и собрали следующий.
    pub fn truncate(&mut self, len: usize) {
        if len <= self.len {
            self.len = len;
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        // SAFETY: в буфер попадают только байты из `&str`, то есть UTF-8.
        unsafe { core::str::from_utf8_unchecked(&self.buffer[..self.len]) }
    }
}

impl Default for Path {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Фаза 44: то, на что опирается libc
// ---------------------------------------------------------------------------

/// Продублировать дескриптор: тот же открытый файл под новым номером.
///
/// Позиция у копий **общая** — сдвинул через одну, сдвинулось у обеих. Закрытие
/// одной копии другую не трогает: файл закрывается, когда закрылась последняя.
pub fn dup(fd: i64) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: аргументы — числа; дескриптор проверит ядро по своей таблице.
    unsafe { syscall(SYS_DUP, fd as usize, DUP_ANY, 0) }
}

/// То же, но в заданный номер: занятый сначала закрывается.
///
/// В ноль, единицу и двойку продублировать нельзя — стандартные потоки не
/// являются местами таблицы. Перенаправляет их [`launch`], называя потоки у
/// запускаемой программы.
pub fn dup_to(fd: i64, to: i64) -> i64 {
    if fd < 0 {
        return fd;
    }
    if to < 0 {
        return to;
    }
    // SAFETY: аргументы — числа.
    unsafe { syscall(SYS_DUP, fd as usize, to as usize, 0) }
}

/// Спросить об **открытом** файле, а не об имени.
///
/// Отличается от [`stat`] тем, что имя между открытием и вопросом могло начать
/// указывать на другой файл. У канала `kind` равен [`KIND_PIPE`], а `size` —
/// ноль: длины у канала нет.
pub fn fstat(fd: i64, out: &mut Stat) -> i64 {
    if fd < 0 {
        return fd;
    }
    // SAFETY: приёмник лежит в памяти программы, выравнивание обеспечено типом.
    unsafe { syscall(SYS_FSTAT, fd as usize, core::ptr::from_mut(out) as usize, 0) }
}

/// Терминал ли за этим дескриптором.
///
/// `false` и для файла, и для канала, и для несуществующего номера: программе,
/// выбирающей способ буферизации, все три случая означают одно — «построчно не
/// надо». Кому нужна разница, у того есть [`fstat`].
#[must_use]
pub fn isatty(fd: i64) -> bool {
    if fd < 0 {
        return false;
    }
    // SAFETY: аргумент — число.
    unsafe { syscall(SYS_ISATTY, fd as usize, 0, 0) == 1 }
}

/// Который час — с долями секунды.
///
/// `kind` — [`CLOCK_REALTIME`] (время суток, вправе прыгнуть) либо
/// [`CLOCK_MONOTONIC`] (время работы, не убывает никогда). Мерить длительность
/// первыми — классическая ошибка: она даёт отрицательные промежутки ровно
/// тогда, когда часы поправили.
pub fn clock(kind: usize) -> Option<Timespec> {
    let mut out = Timespec::default();
    // SAFETY: структура живёт в памяти программы, выравнивание от типа.
    let result = unsafe { syscall(SYS_CLOCK, kind, core::ptr::from_mut(&mut out) as usize, 0) };
    (result == 0).then_some(out)
}

/// Состояние вызова и номер собеседника (06.11.2026, `SYS_MODEM`).
/// Состояние — `user_abi::CALL_*`; без модема — `CALL_NO_MODEM`.
pub fn modem_status() -> (u8, alloc::string::String) {
    let mut buf = [0u8; 32];
    // SAFETY: буфер живёт в памяти программы, длина — его.
    let r = unsafe { syscall(user_abi::SYS_MODEM, user_abi::MODEM_STATUS, buf.as_mut_ptr() as usize, buf.len()) };
    if r < 0 {
        return (user_abi::CALL_NO_MODEM, alloc::string::String::new());
    }
    let n = ((r >> 8) as usize & 0xff).min(buf.len());
    ((r & 0xff) as u8, alloc::string::String::from_utf8_lossy(&buf[..n]).into_owned())
}

/// Набрать номер (`SYS_MODEM`, `MODEM_DIAL`). Ноль — набор начат.
pub fn modem_dial(number: &str) -> i64 {
    // SAFETY: строка живёт в памяти программы, длина — её.
    unsafe { syscall(user_abi::SYS_MODEM, user_abi::MODEM_DIAL, number.as_ptr() as usize, number.len()) }
}

/// Принять входящий (`true`) или положить трубку (`false`).
pub fn modem_answer_or_hangup(answer: bool) -> i64 {
    let op = if answer { user_abi::MODEM_ANSWER } else { user_abi::MODEM_HANGUP };
    // SAFETY: без указателей.
    unsafe { syscall(user_abi::SYS_MODEM, op, 0, 0) }
}

/// Перевести часы системы (05.11.2026, `SYS_SETCLOCK`). Только root.
///
/// `at` — время суток **сейчас**; `source` — откуда оно, для журнала ядра
/// (длиннее [`user_abi::SETCLOCK_SOURCE_MAX`] обрезается). Ответ — ноль или
/// код отказа.
pub fn set_clock(at: &Timespec, source: &str) -> i64 {
    let mut len = source.len().min(user_abi::SETCLOCK_SOURCE_MAX);
    while !source.is_char_boundary(len) {
        len -= 1;
    }
    // SAFETY: структура и строка живут в памяти программы, длина — их.
    unsafe {
        syscall(
            user_abi::SYS_SETCLOCK,
            core::ptr::from_ref(at) as usize,
            source.as_ptr() as usize,
            len,
        )
    }
}

/// Время работы в миллисекундах по монотонным часам.
///
/// Обёртка над [`clock`] для тех, кому нужна разность двух показаний, а не
/// время как таковое.
#[must_use]
pub fn monotonic_ms() -> u64 {
    match clock(CLOCK_MONOTONIC) {
        Some(now) => now.seconds * 1_000 + u64::from(now.nanos) / 1_000_000,
        None => 0,
    }
}

/// Уснуть на заданное время.
///
/// Спит **не меньше** запрошенного, но с точностью до тика таймера: просьба
/// поспать микросекунду округляется вверх до целого тика. Вернуться раньше
/// срока значило бы нарушить единственное, что вызов обещает.
pub fn nanosleep(seconds: u64, nanos: u32) -> i64 {
    // SAFETY: аргументы — числа.
    unsafe { syscall(SYS_NANOSLEEP, seconds as usize, nanos as usize, 0) }
}

/// Подождать, пока хоть один дескриптор будет готов.
///
/// Возвращает число готовых; ноль означает, что вышел срок. `timeout_ms` в
/// миллисекундах, [`POLL_FOREVER`] — ждать сколько угодно, ноль — спросить и не
/// ждать. Ядро заполняет [`PollFd::ready`] у каждой записи.
///
/// Сокеты сюда передавать нельзя: их номера живут в своём пространстве, и этот
/// вызов их не знает. Состояние соединения спрашивают [`stream_state`].
pub fn poll(fds: &mut [PollFd], timeout_ms: i64) -> i64 {
    // SAFETY: массив принадлежит программе и доступен ей на запись; длина — его
    // собственная. Ядро проверит диапазон ещё раз по своим таблицам.
    unsafe {
        syscall(
            SYS_POLL,
            fds.as_mut_ptr() as usize,
            fds.len(),
            timeout_ms as usize,
        )
    }
}

/// Сколько процессорного времени истрачено этой программой.
///
/// Считается **настоящее** время на процессоре, а не время с запуска: программа,
/// проспавшая час, истратила ноль.
pub fn times() -> Option<Times> {
    let mut out = Times::default();
    // SAFETY: структура живёт в памяти программы, выравнивание от типа.
    let result = unsafe { syscall(SYS_TIMES, core::ptr::from_mut(&mut out) as usize, 0, 0) };
    (result == 0).then_some(out)
}

/// Завести поток: он начнёт с `entry(arg)` на своём стеке в `stack_bytes` байт.
///
/// Возвращает номер задачи нового потока или `None`. Стек выделяет ядро, и под
/// ним лежит сторожевая страница — переполнение кончается снятием программы, а
/// не порчей соседней области.
///
/// Всё, кроме стека и хранилища, у потока общее с тем, кто его завёл.
pub fn thread_create(entry: extern "C" fn(usize) -> !, arg: usize, stack_bytes: usize) -> Option<u32> {
    // SAFETY: вызов ничего не пишет в память программы; `entry` — адрес её
    // собственного кода.
    let result = unsafe { syscall(SYS_THREAD_CREATE, entry as usize, arg, stack_bytes) };
    (result > 0).then(|| result as u32)
}

/// Задать базу своего хранилища потока.
///
/// Ставит её себе сам поток. Ноль означает «хранилища нет».
pub fn set_tls(base: usize) -> bool {
    // SAFETY: вызов меняет только регистр базы, читаемый третьим кольцом.
    unsafe { syscall(SYS_SET_TLS, base, 0, 0) == 0 }
}

/// Завершить **поток**, не трогая остальных.
pub fn thread_exit(code: i64) -> ! {
    // SAFETY: вызов не возвращается.
    unsafe {
        syscall(SYS_THREAD_EXIT, code as usize, 0, 0);
    }
    loop {
        yield_now();
    }
}

/// Уснуть на адресе, если по нему лежит `expected`.
///
/// `Some(true)` — поспали и проснулись, `Some(false)` — по адресу лежало
/// другое число и спать было не о чем, `None` — адрес не годится.
pub fn futex_wait(word: &core::sync::atomic::AtomicU32, expected: u32) -> Option<bool> {
    let addr = core::ptr::from_ref(word) as usize;
    // SAFETY: вызов не пишет в память программы; адрес — её собственное слово.
    let result = unsafe { syscall(SYS_FUTEX_WAIT, addr, expected as usize, 0) };
    match result {
        0 => Some(true),
        FUTEX_CHANGED => Some(false),
        _ => None,
    }
}

/// [`futex_wait`] with a limit of `ms` milliseconds (23.11, the C runtime of
/// `/bin/screenrec`: `sem_timedwait`). `Some(true)` — woken, `Some(false)` —
/// the word was different or the time ran out.
pub fn futex_wait_for(word: &core::sync::atomic::AtomicU32, expected: u32, ms: u64) -> Option<bool> {
    let addr = core::ptr::from_ref(word) as usize;
    // SAFETY: the call does not write into the program; the address is its own word.
    let result = unsafe { syscall(SYS_FUTEX_WAIT, addr, expected as usize, ms.max(1) as usize) };
    match result {
        0 => Some(true),
        FUTEX_CHANGED | user_abi::FUTEX_TIMED_OUT => Some(false),
        _ => None,
    }
}

/// Разбудить ждущих на адресе. `count` в ноль — всех. Возвращает, скольких.
pub fn futex_wake(word: &core::sync::atomic::AtomicU32, count: usize) -> usize {
    let addr = core::ptr::from_ref(word) as usize;
    // SAFETY: вызов не пишет в память программы.
    let result = unsafe { syscall(SYS_FUTEX_WAKE, addr, count, 0) };
    if result < 0 { 0 } else { result as usize }
}

/// Замок для потоков одной программы.
///
/// Три состояния, а не два, и третье — не украшение: без него отпускающий не
/// знает, звать ли ядро, и звал бы его на **каждом** отпускании. Ноль —
/// свободен, единица — занят и никто не ждёт, двойка — занят и кто-то ждёт.
/// Ядро зовётся только на переходе из двойки.
pub struct Lock {
    state: core::sync::atomic::AtomicU32,
    /// Сколько раз замок и вправду укладывал спать. Нужно проверке: замок,
    /// который «работает», крутя процессор, выглядит снаружи так же.
    slept: core::sync::atomic::AtomicU32,
}

impl Default for Lock {
    fn default() -> Self {
        Self::new()
    }
}

impl Lock {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: core::sync::atomic::AtomicU32::new(0),
            slept: core::sync::atomic::AtomicU32::new(0),
        }
    }

    /// Сколько раз этот замок усыплял кого-нибудь.
    #[must_use]
    pub fn sleeps(&self) -> u32 {
        self.slept.load(core::sync::atomic::Ordering::Relaxed)
    }

    /// Занять замок, уснув, если он занят.
    pub fn acquire(&self) {
        use core::sync::atomic::Ordering;
        if self
            .state
            .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            return;
        }
        loop {
            // Объявляем, что ждём: с этого момента отпускающий обязан позвать
            // ядро. Обмен, а не проверка с записью: между ними отпускающий
            // успел бы освободить замок, и мы уснули бы на свободном.
            if self.state.swap(2, Ordering::Acquire) == 0 {
                return;
            }
            if futex_wait(&self.state, 2) == Some(true) {
                self.slept.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Отпустить замок и разбудить одного ждущего, если он есть.
    pub fn release(&self) {
        use core::sync::atomic::Ordering;
        if self.state.swap(0, Ordering::Release) == 2 {
            futex_wake(&self.state, 1);
        }
    }
}

/// Завершить программу.
pub fn exit(code: i64) -> ! {
    // SAFETY: вызов не возвращается.
    unsafe {
        syscall(SYS_EXIT, code as usize, 0, 0);
    }
    // Ядро сюда не возвращается. Если всё-таки вернулось — крутимся, уступая
    // процессор: свалиться за конец функции значило бы исполнять мусор.
    loop {
        yield_now();
    }
}

/// Обработчик паники программы.
///
/// Печатает и завершается, а не останавливает машину: паника **программы** —
/// это её дело, и система обязана её пережить. В этом и разница между кодом в
/// ядре и кодом здесь.
///
/// The place and the message go into the line (24.11): a bare «user: panic»
/// left nothing to look for. Formatted into a buffer on the stack — the
/// panic may be the heap running out.
#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    struct Line {
        bytes: [u8; 320],
        len: usize,
    }
    impl core::fmt::Write for Line {
        fn write_str(&mut self, text: &str) -> core::fmt::Result {
            let take = text.len().min(self.bytes.len() - self.len);
            self.bytes[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
            self.len += take;
            Ok(())
        }
    }
    let mut line = Line { bytes: [0; 320], len: 0 };
    let _ = core::fmt::Write::write_str(&mut line, "user: panic");
    if let Some(at) = info.location() {
        let _ = core::fmt::write(&mut line, format_args!(" at {}:{}:{}", at.file(), at.line(), at.column()));
    }
    let _ = core::fmt::write(&mut line, format_args!(": {}", info.message()));
    // A cut in the middle of a letter keeps the whole letters before it.
    let text = match core::str::from_utf8(&line.bytes[..line.len]) {
        Ok(text) => text,
        Err(error) => core::str::from_utf8(&line.bytes[..error.valid_up_to()]).unwrap_or("user: panic"),
    };
    println(text);
    exit(101)
}

/// Код завершения программы, у которой затёрта канарейка стека.
///
/// 134 — то, с чем заканчивается процесс, убитый `SIGABRT` в Unix
/// (128 + 6): туда же приходит `glibc`, обнаружив то же самое. Сигналов здесь
/// нет, число выбрано ради узнаваемости, и то же самое число печатает
/// `__stack_chk_fail` слоя C (`libc/freeos/crt0.c`).
pub const EXIT_STACK_SMASHED: i64 = 134;

/// Сюда приходит функция, чья канарейка стека не сошлась с эталоном.
///
/// Компилятор (`-Z stack-protector=strong`, см. `xtask::build`) ставит вызов
/// в эпилог каждой функции со стековым массивом: если значение, положенное в
/// кадр в прологе, отличается от эталона в странице процесса, возврат по
/// адресу из кадра — это прыжок туда, куда указало переполнение. Единственное
/// правильное действие — сказать и умереть, не возвращаясь: кадр уже
/// испорчен, и в нём нельзя верить ничему, включая адрес возврата.
///
/// Печать идёт во второй дескриптор — в журнал системы, а не в окно: строку
/// читает стенд, и полноэкранная программа не должна ради неё портить экран.
/// Без кучи и без форматирования: кадр испорчен, и чем меньше здесь сделано,
/// тем больше шансов, что сделанное дойдёт до ядра.
#[unsafe(no_mangle)]
pub extern "C" fn __stack_chk_fail() -> ! {
    error("stack smashing detected, aborting\n");
    exit(EXIT_STACK_SMASHED)
}
