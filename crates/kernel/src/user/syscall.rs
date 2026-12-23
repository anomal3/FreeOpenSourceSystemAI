//! Обработка системных вызовов — единственная дверь из программы в ядро.
//!
//! # Что здесь главное
//!
//! Проверка аргументов. Всё, что приходит сюда, выбрала программа, а она —
//! недоверенная сторона: номер вызова может быть любым, указатель может
//! указывать в ядро, длина может переполнять сложение. Ни одно из этих значений
//! не должно приводить ни к чему, кроме кода ошибки.
//!
//! Особенно указатели, и особенно те, **в которые ядро пишет**. Прочитать
//! память ядра программа не может сама — ей не дадут страницы, — но может
//! попросить об этом ядро, передав чужой адрес в `write`. А передав в `read`
//! адрес собственного кода, она заставила бы ядро писать в страницу, которую
//! сама изменить не вправе: ядру-то запись разрешена, и отказ пришёл бы уже в
//! кольце ноль, то есть остановил бы машину. Поэтому каждый адрес проверяется
//! по таблицам страниц самой программы ([`space::user_can`]) — правом,
//! спрошенным у той же записи, у которой его спросил бы процессор.
//!
//! # Права файлов
//!
//! Проверка `mode`/`uid`/`gid` живёт не здесь, а в [`crate::fs::resolve_as`],
//! и вызывается отсюда с личностью **программы** ([`super::credentials`]).
//! Здесь остаётся перевод отказов в числа договора: ядро не рассказывает
//! программе, какая именно структура на диске ей не понравилась.
//!
//! Личность программы, а не сеанса, — с Phase 33: службу запускает супервизор
//! от root, а исполняется она от своего пользователя, и общая на всех личность
//! сеанса означала бы, что описание службы врёт о том, от чьего имени она
//! работает.

use fpk::Rights;
use user_abi::{
    ERR_AGAIN, ERR_BAD_ADDRESS, ERR_BAD_FD, ERR_BAD_PATH, ERR_IO, ERR_NOT_FOUND,
    ERR_NO_FILESYSTEM, ERR_NO_PROGRAM, ERR_NO_SYSCALL, ERR_NO_TASK, ERR_PERMISSION,
    ERR_TOO_MANY_FILES, ERR_TOO_MANY_TASKS, ERR_UNSUPPORTED, FD_STDERR, FD_STDIN, FD_STDOUT,
    KIND_DIRECTORY, KIND_FILE, SYS_CLOSE, SYS_CREATE, SYS_EXIT, SYS_GETGID, SYS_GETPID,
    SYS_GETUID, SYS_OPEN, Dirent, ERR_EXISTS, ERR_NOT_EMPTY, ERR_NO_SPACE, MAX_NAME, SEEK_CUR,
    SEEK_END, SEEK_SET, SPAWN_INHERIT, SYS_MKDIR, SYS_READ, SYS_READDIR, SYS_REMOVE, SYS_RENAME,
    SYS_SEEK, SYS_SLEEP, SYS_SPAWN, SYS_STAT, SYS_TIME, SYS_TTYMODE, SYS_UPTIME, SYS_WAIT,
    SYS_WINSIZE, SYS_WRITE, SYS_YIELD, Stat, TTY_RAW, WAIT_NOHANG,
};
use user_abi::{ERR_BROKEN_PIPE, LAUNCH_KEEP, Launch, SYS_LAUNCH, SYS_PIPE};
use user_abi::{ERR_UPDATE_REFUSED, SYS_UPDATE};
use user_abi::{ERR_LIMIT, SYS_MMAP, SYS_MMAP_FILE, SYS_MUNMAP};
use user_abi::{
    CLOCK_MONOTONIC, CLOCK_REALTIME, KIND_PIPE, KIND_TERMINAL, POLL_BAD, POLL_FOREVER, POLL_HUP,
    POLL_IN, POLL_OUT, PollFd, SYS_CLOCK, SYS_DUP, SYS_FSTAT, SYS_ISATTY, SYS_NANOSLEEP, SYS_POLL,
    SYS_TIMES, Timespec, Times,
};
use mini_ui::Rect;
use user_abi::{
    MAX_TITLE, SYS_WINCLOSE, SYS_WINCOMMIT, SYS_WINEVENT, SYS_WINOPEN, WinEvent, WindowSpec,
};
use user_abi::{SYSINFO_DARK, SYS_DEVICES, SYS_KILL, SYS_MOUNTS, SYS_SYSINFO, SYS_TASKS, SysInfo};
use user_abi::{
    ERR_BAD_SOCKET, ERR_NO_NETWORK, NetConfig, NetInfo, Peer, SOCK_TCP, SOCK_UDP, STREAM_FIRST,
    StreamState, SYS_ACCEPT, SYS_BIND, SYS_CLOSE_SOCKET, SYS_CONNECT, SYS_LISTEN, SYS_NETCONF,
    SYS_NETINFO, SYS_PEER, SYS_RANDOM, SYS_RECV, SYS_RESOLVE, SYS_SEND, SYS_SHUTDOWN,
    SYS_SOCKET, SYS_STREAMSTATE,
};

use crate::net::{self, NetError};
use crate::net::ipv4::Ipv4;

use crate::mm::PageFlags;
use crate::vfs::perm::Access;
use crate::vfs::{NodeKind, VfsError};
use crate::{sched, time};

use super::files::{self, FileError};
use super::space;

/// Самый длинный путь, который ядро согласно принять от программы.
///
/// Не свойство файловой системы, а предел на разбор: путь копируется в буфер на
/// стеке ядра, и брать его размер из длины, которую выбрала программа, значило
/// бы отдать ей глубину ядерного стека.
const MAX_PATH: usize = 255;

/// Разобрать системный вызов. Возвращает то, что уедет в регистр результата.
///
/// # Safety
///
/// Вызывать только из обработчика ловушки, пришедшей из пользовательского
/// режима: [`SYS_EXIT`] не возвращается, а уходит в точку запуска программы.
pub unsafe fn handle(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
    // SAFETY: тот же договор, что у самой `handle`.
    let result = unsafe { dispatch(number, a0, a1, a2) };
    // Трассировка родных вызовов — тем же `lxtrace <имя>`, что у программ
    // Linux (N4: так искали, где SpiderMonkey крутится в `JS_Init`).
    super::trace::native(number, [a0, a1, a2], result);
    result
}

/// Сам разбор вызова (см. [`handle`]).
///
/// # Safety
///
/// Как у [`handle`].
unsafe fn dispatch(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
    match number {
        SYS_WRITE => write(a0, a1, a2),
        SYS_EXIT => {
            // Из потока, который не главный, — конец всего процесса (22.12).
            super::exit_process_from_thread(a0 as i64);
            // SAFETY: контракт функции.
            unsafe { crate::arch::return_to_kernel(a0 as i64) }
        }
        SYS_SLEEP => {
            // Спящая программа выходит из ротации до срока. Ограничения на
            // длительность нет намеренно: программа, попросившая проспать год,
            // не занимает ничего, кроме своего слота в таблице, — а слот у неё
            // и так есть.
            sched::sleep_ms(a0 as u64);
            0
        }
        SYS_YIELD => {
            // Уступка оставляет программу готовой к исполнению, в отличие от
            // `SYS_SLEEP`: она отдаёт очередь, а не выходит из неё. Своего
            // адресного пространства это не касается — с Phase 13a его
            // переставляет само переключение задач.
            sched::yield_now();
            0
        }
        SYS_UPTIME => time::uptime_ms() as i64,
        // Ноль — это «времени суток система не знает», а не 1970 год. Разница
        // видна только тому, кто её проверяет, поэтому она названа в договоре.
        SYS_TIME => time::now_unix().unwrap_or(0) as i64,
        SYS_OPEN => open(a0, a1, a2),
        SYS_CREATE => create(a0, a1, a2),
        SYS_SPAWN => spawn(a0, a1, a2),
        SYS_PIPE => make_pipe(),
        SYS_LAUNCH => launch(a0),
        SYS_WAIT => wait(a0, a1),
        SYS_READ => read(a0, a1, a2),
        SYS_SEEK => seek(a0, a1 as i64, a2),
        SYS_READDIR => readdir(a0, a1, a2),
        SYS_CLOSE => settled(close(a0)),
        SYS_STAT => stat(a0, a1, a2),
        SYS_MKDIR => settled(mkdir(a0, a1, a2)),
        SYS_REMOVE => settled(remove(a0, a1)),
        SYS_RENAME => settled(rename(a0, a1, a2)),
        user_abi::SYS_SYMLINK => settled(super::symlink::call(a0, a1, a2)),
        // Размер окна — два числа в одном: столбцы в старшей половине, строки в
        // младшей. Нули означают, что окна нет, и это честный ответ, а не
        // ошибка: система работает и в серийной консоли.
        SYS_WINSIZE => {
            let (cols, rows) = crate::ui::shell_size();
            ((i64::from(cols)) << 32) | i64::from(rows)
        }
        SYS_TTYMODE => {
            crate::tty::set_raw(a0 == TTY_RAW);
            0
        }
        SYS_GETUID => i64::from(super::credentials().uid),
        SYS_GETGID => i64::from(super::credentials().gid),
        // Программа — это задача, и её номер тот же, что видит `tasks` в
        // оболочке. Отдельного пространства номеров процессов не заводится:
        // второе пространство имён для тех же объектов пришлось бы всё время
        // сопоставлять с первым.
        SYS_GETPID => i64::from(sched::current().as_u32()),
        // Номер процессора верен ровно на миг ответа — см. договор.
        user_abi::SYS_GETCPU => crate::smp::cpu() as i64,
        SYS_SOCKET => socket(a0),
        SYS_BIND => bind(a0, a1),
        SYS_CONNECT => connect(a0, a1, a2),
        SYS_SEND => send(a0, a1, a2),
        SYS_RECV => recv(a0, a1, a2),
        SYS_PEER => peer(a0, a1),
        SYS_LISTEN => listen(a0),
        SYS_ACCEPT => accept(a0),
        SYS_SHUTDOWN => shutdown(a0),
        SYS_STREAMSTATE => streamstate(a0, a1),
        SYS_CLOSE_SOCKET => close_socket(a0),
        SYS_NETCONF => netconf(a0, a1),
        SYS_NETINFO => netinfo(a0, a1),
        SYS_RESOLVE => resolve(a0, a1, a2),
        SYS_RANDOM => random(a0, a1),
        SYS_UPDATE => update(a0, a1, a2),
        SYS_MMAP => mmap(a0, a1, a2),
        SYS_MUNMAP => munmap(a0, a1),
        user_abi::SYS_MPROTECT => mprotect(a0, a1, a2),
        SYS_MMAP_FILE => mmap_file(a0, a1, a2),
        // Фаза 44: то, без чего не встаёт libc.
        SYS_DUP => dup(a0, a1),
        SYS_FSTAT => fstat(a0, a1),
        SYS_ISATTY => isatty(a0),
        SYS_CLOCK => clock(a0, a1),
        SYS_NANOSLEEP => nanosleep(a0 as u64, a1 as u64),
        SYS_POLL => poll(a0, a1, a2 as i64),
        SYS_TIMES => times(a0),
        // Фаза 47a: окно у программы.
        SYS_WINOPEN => winopen(a0, a1),
        SYS_WINCOMMIT => wincommit(a0 as i64, a1, a2),
        SYS_WINEVENT => winevent(a0 as i64, a1),
        SYS_WINCLOSE => winclose(a0 as i64),
        // Фаза N7d: форма выросла из кода.
        user_abi::SYS_WINRESIZE => winresize(a0 as i64, a1),
        // Фаза 62b: окно говорит, что умеет, — размер у него меняет человек.
        user_abi::SYS_WINSTYLE => winstyle(a0 as i64, a1, a2),
        // 24.11: smallest and largest size of the window (WM SDK).
        user_abi::SYS_WINLIMITS => winlimits(a0 as i64, a1, a2),
        // 09.11.2026: форма указателя над окном (браузер: ссылки, поля).
        user_abi::SYS_WINCURSOR => wincursor(a0 as i64, a1, a2),
        // 09.11.2026: часовой пояс для программ (JavaScript `Date`).
        user_abi::SYS_TZINFO => i64::from(crate::time::offset_minutes()),
        // 09.11.2026: отказы процессора — сигналом и родной программе.
        user_abi::SYS_SIGACTION => native_sigaction(a0, a1, a2),
        // 22.12: сигналы родной программы — маска, запасной стек, сигнал потоку.
        user_abi::SYS_SIGCTL => sigctl(a0, a1, a2),
        // Фаза 62c: заголовок окна меняется на ходу.
        user_abi::SYS_WINTITLE => wintitle(a0 as i64, a1, a2),
        // Фаза 62d: у окна есть владелец.
        user_abi::SYS_WINOWNER => winowner(a0 as i64, a1 as i64, a2),
        // Фаза 62e: всплывающие окна — меню, списки и подсказки за краем формы.
        user_abi::SYS_WINPOPUP => winpopup(a0, a1 as i64, a2),
        user_abi::SYS_WINPLACE => winplace(a0 as i64, a1),
        // Фаза 65a: сокет — дескриптор.
        user_abi::SYS_SOCKFD => sockfd(a0, a1),
        user_abi::SYS_SOCKCTL => sockctl(a0, a1, a2),
        user_abi::SYS_FDCTL => fdctl(a0, a1, a2),
        // 08.11.2026: блокировки файлов (fcntl F_*LK, flock).
        user_abi::SYS_FLOCK => flock(a0, a1, a2),
        // 20.11: наблюдение за каталогами (стол, «Файлы», окно выбора файла).
        user_abi::SYS_FSWATCH => fswatch(a0, a1, a2),
        user_abi::SYS_SOUND => sound(a0, a1, a2),
        // Фаза 68o: вход по SSH в живую систему и команды ядра по сети.
        user_abi::SYS_LIVE_KEYS => live_keys(a0, a1),
        user_abi::SYS_KERNEL_COMMAND => kernel_command(a0, a1, a2),
        user_abi::SYS_CLIPBOARD => clipboard(a0, a1, a2),
        // 22.11: «Открыть с помощью» для «Файлов» (программы Windows из Wine).
        user_abi::SYS_OPEN_WITH => open_with(a0, a1, a2),
        // 24.11: settings store («реестр») and «Только чтение» of «Свойств».
        user_abi::SYS_REGISTRY => registry(a0, a1, a2),
        user_abi::SYS_CHMOD => chmod(a0, a1, a2),
        // 24.11: file times for programs (`st_mtime`, `utimensat`).
        user_abi::SYS_STATX => statx(a0, a1, a2),
        user_abi::SYS_UTIMES => utimes(a0, a1, a2),
        // 22.11: screen capture for the recorder (`/bin/screenrec`).
        user_abi::SYS_SCREENCAP => crate::ui::capture::syscall(a0, a1, a2),
        // 29.11: remote desktop input (`/bin/rdpd`).
        user_abi::SYS_REMOTE => crate::input::remote::syscall(a0, a1, a2),
        // 05.11.2026: время из сети (SNTP службы `dhcp`).
        user_abi::SYS_SETCLOCK => setclock(a0, a1, a2),
        user_abi::SYS_MODEM => modem(a0, a1, a2),
        // Фаза 47b: счётчики системы — их показывает программа, а не ядро.
        SYS_SYSINFO if a1 == user_abi::SYSINFO_MEMORY => meminfo(a0),
        SYS_SYSINFO => sysinfo(a0),
        // Фаза С4: тома для «Моего компьютера».
        SYS_MOUNTS => mounts(a0, a1),
        // Фаза С5: диспетчер задач.
        SYS_TASKS => tasks(a0, a1),
        SYS_KILL => kill(a0),
        // 22.12: процессы, окна, сокеты, открытые файлы (Диспетчер задач).
        user_abi::SYS_PROCINFO => super::procinfo::call(a0, a1, a2),
        // 25.11.2026: priorities (Task Manager «Задать приоритет»).
        user_abi::SYS_PRIORITY => priority(a0, a1, a2),
        // 10.12.2026: a card on the desktop from a native program.
        user_abi::SYS_NOTIFY => notify(a0, a1, a2),
        user_abi::SYS_SYSTEXT => systext(a0, a1, a2),
        // Фаза С7: диспетчер устройств.
        SYS_DEVICES => devices(a0, a1, a2),
        // Фаза 55b: потоки.
        user_abi::SYS_THREAD_CREATE => thread_create(a0, a1, a2),
        user_abi::SYS_SET_TLS => set_tls(a0),
        user_abi::SYS_THREAD_EXIT => thread_exit(a0 as i64),
        // Фаза 58b: номер и стек — чужой среде для сборщика мусора.
        user_abi::SYS_THREAD_INFO => thread_info(a0),
        // Фаза 55c: ожидание на адресе.
        user_abi::SYS_FUTEX_WAIT => futex_wait(a0, a1 as u32, a2),
        user_abi::SYS_FUTEX_WAKE => futex_wake(a0, a1),
        // Веха «драйверы по VID:PID», Д1: устройство — программе.
        user_abi::SYS_DEVICE_OPEN => device_open(a0, a1),
        user_abi::SYS_DEVICE_MAP => device_map(a0, a1),
        user_abi::SYS_DEVICE_WAIT => device_wait(a0, a1 as u64),
        user_abi::SYS_DMA_ALLOC => dma_alloc(a0, a1, a2 as u64),
        // 11.12.2026: the Linux driver host (`ldhost`).
        user_abi::SYS_DEVICE_CONFIG => device_config(a0, a1, a2),
        user_abi::SYS_NETDEV => netdev(a0, a1, a2),
        // 13.12: port I/O of the held device (`inb`/`outl` of the host).
        user_abi::SYS_DEVICE_PORT => device_port(a0, a1, a2),
        _ => ERR_NO_SYSCALL,
    }
}

/// `write(fd, ptr, len)`.
fn write(fd: usize, ptr: usize, len: usize) -> i64 {
    if len == 0 {
        return 0;
    }
    if !space::user_can(ptr, len, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }

    // SAFETY: диапазон проверен по таблицам самой программы: каждая его
    // страница отображена и доступна ей на чтение. Ядро и программа исполняются
    // на одном процессоре по очереди, поэтому изменить эти байты во время
    // чтения некому.
    let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };

    // Номер, уведённый `dup2` программы Linux, ведёт туда же, куда исходный
    // поток; занятый файлом ноль, единица или двойка — в таблицу (фаза 71d).
    let standard = standard(fd);
    if !matches!(standard, Some(FD_STDOUT | FD_STDERR)) {
        // Сокет ждёт места — вне замка программы (фаза 65a).
        if let Some(Some(socket)) = super::with_current(|program| program.files.socket(fd)) {
            return match socket.write(ptr, len) {
                Ok(written) => written as i64,
                Err(err) => err,
            };
        }
        // Ждущий канал — тоже вне замка (фаза 66b).
        if let Some(Some(waiting)) = super::with_current(|program| program.files.waiting_pipe(fd)) {
            return match waiting {
                super::files::Waiting::Write(writer) => pipe_write_waiting(&writer, ptr, len),
                super::files::Waiting::Read(_) => ERR_PERMISSION,
            };
        }
        // A UNIX socket of a Linux parent (23.12), outside the lock too.
        #[cfg(target_arch = "x86_64")]
        if let Some(done) = crate::linux::ipc::native_io(fd, ptr, len, true) {
            return done;
        }
        // A regular file: written outside the process lock (21.11.2026),
        // like `read`.
        if let Some(Some(file)) = super::with_current(|program| program.files.file_io(fd)) {
            // SAFETY: the range was checked readable above; no lock is held.
            return match unsafe { file.write_from_user(ptr, len) } {
                Ok(written) => written as i64,
                Err(err) => errno(err),
            };
        }
        // В файл уходят байты как есть: это данные, а не текст, и требовать от
        // них UTF-8 значило бы запретить программе сохранить что угодно, кроме
        // строки.
        return match super::with_current(|program| program.files.write(fd, bytes)) {
            Some(Ok(written)) => written as i64,
            Some(Err(err)) => errno(err),
            None => ERR_NO_PROGRAM,
        };
    }

    let fd = standard.unwrap_or(fd);
    // `dup2(1, 2)` of a native program (21.12): stderr goes where stdout goes.
    let fd = if fd == FD_STDERR && super::with_current(|program| program.stderr_to_stdout).unwrap_or(false) {
        FD_STDOUT
    } else {
        fd
    };
    // Диагностика уходит в журнал, минуя окно. Это не оформление, а разделение
    // каналов: программа, рисующая весь экран, обязана иметь место, куда сказать
    // слово, не испортив картинку, — а проверить её снаружи можно только по
    // журналу.
    if fd == FD_STDERR {
        return match core::str::from_utf8(bytes) {
            Ok(text) if text.starts_with(KMSG_PREFIX) => {
                kmsg_lines(text);
                len as i64
            }
            Ok(text) => {
                // Программа терминала (вывод не в канале) — stderr туда же,
                // куда stdout, как в любой консоли (11.11): иначе человек не
                // видел ни ошибок, ни логов консольной программы (llama.cpp).
                // Печать оболочки и так дублируется в журнал.
                let piped = super::with_current(|program| program.stdout.is_some()).unwrap_or(true);
                if !piped {
                    // Started from the desktop - into the log (29.11).
                    super::print_program(format_args!("{text}"));
                } else if crate::ui::is_active() {
                    crate::serial::_print(format_args!("{text}"));
                } else {
                    // Графики нет — значит и картинки, которую надо беречь, нет
                    // тоже, а экранная консоль остаётся единственным местом, где
                    // человек это увидит.
                    crate::kprint!("{text}");
                }
                len as i64
            }
            Err(_) => ERR_BAD_ADDRESS,
        };
    }

    // Вывод перенаправлен в канал — значит уходит туда целиком и как есть.
    // Байты, а не текст: на другом конце может стоять программа, которой нужны
    // именно байты, и требовать от них UTF-8 значило бы запретить `cat`
    // двоичный файл.
    //
    // Писатель берётся копией и лок программы отпускается до записи: запись в
    // полный канал **ждёт**, а ждать, удерживая таблицу программ, значит
    // остановить всех, кто в неё заглянет, — включая того, кто должен этот
    // канал вычерпать.
    if let Some(Some(stdout)) = super::with_current(|program| program.stdout.clone()) {
        return match stdout.write(bytes, true) {
            Ok(written) => written as i64,
            // Читателя не стало: программа пишет в никуда. Это тот самый
            // `EPIPE`, и молчать о нём нельзя — иначе вывод исчезает, а
            // программа считает, что напечатала.
            Err(_) => ERR_BROKEN_PIPE,
        };
    }

    // Двоичный мусор в окно оболочки не выводится: управляющие байты испортили
    // бы и сетку символов, и терминал на другом конце линии. Это ограничение
    // вывода, а не проверка программы, — поэтому не ошибка.
    match core::str::from_utf8(bytes) {
        Ok(text) => {
            // A program started from the desktop has no terminal: its
            // output goes to the kernel log, not the first tab (29.11).
            super::print_program(format_args!("{text}"));
            len as i64
        }
        Err(_) => ERR_BAD_ADDRESS,
    }
}

/// A native program's stderr line starting with this goes into the kernel log
/// (25.11, OBSOS: a browser started from the desktop has no terminal, and its
/// page errors must reach the journal on Roman's flash drive) — the native
/// counterpart of `/dev/kmsg` of the Linux layer.
const KMSG_PREFIX: &str = "kmsg: ";

/// Not more than this many such lines per second for all programs.
const KMSG_LINES_PER_SECOND: u64 = 20;

fn kmsg_lines(text: &str) {
    use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static SECOND: AtomicU64 = AtomicU64::new(0);
    static LINES: AtomicU64 = AtomicU64::new(0);
    static DROPPED: AtomicU64 = AtomicU64::new(0);
    let now = crate::time::uptime_ms() / 1000;
    if SECOND.swap(now, Relaxed) != now {
        LINES.store(0, Relaxed);
        let dropped = DROPPED.swap(0, Relaxed);
        if dropped != 0 {
            crate::kprintln!("  app log     : {dropped} line(s) dropped (more than {KMSG_LINES_PER_SECOND} per second)");
        }
    }
    let task = crate::sched::current().as_u32();
    for line in text.split('\n') {
        let line = line.strip_prefix(KMSG_PREFIX).unwrap_or(line).trim_end();
        if line.is_empty() {
            continue;
        }
        if LINES.fetch_add(1, Relaxed) >= KMSG_LINES_PER_SECOND {
            DROPPED.fetch_add(1, Relaxed);
            continue;
        }
        let end = line.char_indices().nth(300).map_or(line.len(), |(at, _)| at);
        crate::kprintln!("  app log     : #{task} {}", &line[..end]);
    }
}

/// `open(ptr, len, flags) -> fd`.
fn open(ptr: usize, len: usize, flags: usize) -> i64 {
    let mut buffer = [0u8; MAX_PATH];
    // Путь Linux после ссылок (22.12): каталогу — его ссылки в перечисление.
    let mut key = alloc::string::String::new();
    let path = match copy_fs_path_as(ptr, len, &mut buffer, true, &mut key) {
        Ok(path) => path,
        Err(err) => return err,
    };

    let cred = super::credentials();
    let mut opened = files::open_in_current(cred, path, flags);
    // 10.12: `/etc/<имя>` читается, а правки человека там нет, — берётся
    // эталон образа (`/usr/share/defaults/etc/<имя>`), как у `config::read`
    // (см. `config.rs`). Так родные программы, у которых путь зашит в сборку
    // (`/etc/ca.pem` у curl на mbedTLS), видят то же, что видят `fetch` и
    // `sysupdate`; на установленной системе в `/etc` этого файла нет. Только
    // чтение: запись и создание идут в `/etc`, в эталон — никогда.
    if let (Some(Err(files::FileError::Vfs(crate::vfs::VfsError::NotFound))), Some(name)) = (&opened, path.strip_prefix("/etc/")) {
        let read_only = flags & (user_abi::O_WRITE | user_abi::O_CREATE | user_abi::O_TRUNC) == 0;
        if read_only && !name.is_empty() {
            let mut fallback = alloc::string::String::from(crate::config::DEFAULTS);
            fallback.push('/');
            fallback.push_str(name);
            if let Some(Ok(fd)) = files::open_in_current(cred, &fallback, flags) {
                opened = Some(Ok(fd));
            }
        }
    }
    match opened {
        Some(Ok(fd)) => {
            if !key.is_empty() {
                super::symlink::list_into(fd, &key);
            }
            fd as i64
        }
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `create(ptr, len, mode) -> fd`.
fn create(ptr: usize, len: usize, mode: usize) -> i64 {
    let mut buffer = [0u8; MAX_PATH];
    let path = match copy_fs_path(ptr, len, &mut buffer) {
        Ok(path) => path,
        Err(err) => return err,
    };

    let cred = super::credentials();
    match super::with_current(|program| program.files.create(cred, path, mode as u16)) {
        Some(Ok(fd)) => fd as i64,
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `spawn(ptr, len, кто) -> номер задачи`.
///
/// # Почему проверка прав здесь, а не в [`super::spawn_with`]
///
/// Потому что здесь известно, **кто просит**. Понижение прав разрешено всем,
/// повышение — никому, кроме root, и вопрос «а кто такой этот root» имеет
/// смысл только на границе третьего кольца: внутри ядра эту функцию вызывает и
/// оболочка, которой проверять нечего.
fn spawn(ptr: usize, len: usize, who: usize) -> i64 {
    let mut buffer = [0u8; MAX_PATH];
    let line = match copy_path(ptr, len, &mut buffer) {
        Ok(line) => line,
        Err(err) => return err,
    };

    let cred = match requested_credentials(who) {
        Ok(cred) => cred,
        Err(err) => return err,
    };

    // Служба, запущенная службой, — тоже служба. Иначе перезапущенный
    // супервизором демон стал бы обычной задачей и начал бы удерживать систему
    // от остановки, хотя его родитель этого не делал.
    let daemon = sched::is_daemon();

    match super::spawn_with(line, cred, daemon) {
        Ok(id) => i64::from(id.as_u32()),
        Err(super::Error::TooManyTasks) => ERR_TOO_MANY_TASKS,
        Err(super::Error::OutOfMemory) => ERR_NO_SPACE,
        // Всё остальное — отказ разбора строки: она длиннее предела либо пуста.
        Err(_) => ERR_BAD_PATH,
    }
}

/// `pipe() -> (читающий << 32) | пишущий`.
///
/// Два дескриптора одним вызовом: канал с одним концом — это не канал, а
/// программа, которая успела получить только половину, не смогла бы даже
/// закрыть вторую.
fn make_pipe() -> i64 {
    let (reader, writer) = match super::pipe::create() {
        Ok(ends) => ends,
        Err(_) => return ERR_NO_SPACE,
    };
    // Оба места занимаются под одним взятием лока: между двумя вызовами
    // программу могут вытеснить, и второй мог бы не найти места — а первый уже
    // отдал бы дескриптор на конец канала, у которого нет пары.
    let result = super::with_current(|program| {
        let read_fd = program.files.install_read(reader)?;
        match program.files.install_write(writer) {
            Ok(write_fd) => Ok((read_fd, write_fd)),
            Err(err) => {
                // Место под первый конец возвращается: полканала в таблице —
                // это утечка, которую программе нечем даже заметить.
                let _ = program.files.close(read_fd);
                Err(err)
            }
        }
    });
    match result {
        Some(Ok((read_fd, write_fd))) => ((read_fd as i64) << 32) | write_fd as i64,
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `launch(ptr) -> номер задачи`.
///
/// # Почему структурой, а не аргументами
///
/// Потому что назвать надо пять вещей — строку, её длину, личность и два
/// дескриптора, — а аргументов у системного вызова три на обеих архитектурах.
/// Расширять соглашение ради одного вызова пришлось бы в четырёх местах, из
/// них два — вставки на ассемблере.
fn launch(ptr: usize) -> i64 {
    let size = core::mem::size_of::<Launch>();
    if !space::user_can(ptr, size, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: диапазон проверен по таблицам самой программы и доступен ей на
    // чтение; `Launch` — `repr(C)` из полей по восемь байт, поэтому чтение
    // невыровненным быть не может, а любое содержимое для него законно.
    let request = unsafe { (ptr as *const Launch).read_unaligned() };

    let Ok(command) = usize::try_from(request.command) else {
        return ERR_BAD_ADDRESS;
    };
    let Ok(command_len) = usize::try_from(request.command_len) else {
        return ERR_BAD_PATH;
    };
    let mut buffer = [0u8; MAX_PATH];
    let line = match copy_path(command, command_len, &mut buffer) {
        Ok(line) => line,
        Err(err) => return err,
    };

    let cred = match requested_credentials(request.who as usize) {
        Ok(cred) => cred,
        Err(err) => return err,
    };

    // Концы берутся копиями: дескрипторы остаются у того, кто запускает, и
    // закрывает их он сам. См. договор `SYS_PIPE` — там же сказано, чем грозит
    // забывчивость.
    let ends = super::with_current(|program| {
        // 23.12: the caller's own standard streams (0 and 1) are no places of
        // its table: a pipe it was started with goes on to the child, a
        // terminal stays one (`find -exec ... | tee` printed past the pipe).
        let stdin = if request.stdin == LAUNCH_KEEP {
            Ok(None)
        } else {
            match program.files.read_end(request.stdin as usize) {
                Err(_) if request.stdin == FD_STDIN as i64 => Ok(program.stdin.clone()),
                end => end.map(Some),
            }
        };
        let stdout = if request.stdout == LAUNCH_KEEP {
            Ok(None)
        } else {
            match program.files.write_end(request.stdout as usize) {
                Err(_) if request.stdout == FD_STDOUT as i64 => Ok(program.stdout.clone()),
                end => end.map(Some),
            }
        };
        stdin.and_then(|stdin| stdout.map(|stdout| (stdin, stdout)))
    });
    let (stdin, stdout) = match ends {
        Some(Ok(ends)) => ends,
        Some(Err(err)) => return errno(err),
        None => return ERR_NO_PROGRAM,
    };

    match super::spawn_streams(line, cred, sched::is_daemon(), stdin, stdout) {
        Ok(id) => i64::from(id.as_u32()),
        Err(super::Error::TooManyTasks) => ERR_TOO_MANY_TASKS,
        Err(super::Error::OutOfMemory) => ERR_NO_SPACE,
        Err(_) => ERR_BAD_PATH,
    }
}

/// От чьего имени запускать: разбор поля `кто` у [`SYS_SPAWN`] и [`SYS_LAUNCH`].
///
/// Правило одно на оба вызова и живёт в одном месте намеренно: два места, где
/// решается «можно ли этому uid», — это два места, где можно ошибиться, и одно
/// из них станет дырой.
fn requested_credentials(who: usize) -> Result<crate::vfs::perm::Credentials, i64> {
    let mine = super::credentials();
    if who == SPAWN_INHERIT {
        return Ok(mine);
    }
    let asked = crate::vfs::perm::Credentials::new((who >> 32) as u32, who as u32);
    // Тот же uid — не «повышение», даже если группа другая: сменить себе
    // группу вправе кто угодно, потому что чужих прав это не даёт.
    if !mine.is_root() && asked.uid != mine.uid {
        return Err(ERR_PERMISSION);
    }
    Ok(asked)
}

/// `wait(id, флаги) -> код возврата`.
///
/// # Почему ожидание не блокирует ничего, кроме спрашивающего
///
/// Потому что оно устроено сном планировщика, а не циклом: задача выходит из
/// очереди и возвращается в неё, когда ждущаяся закончится. Программа,
/// уснувшая на `wait`, не занимает процессор — в отличие от той, что спрашивала
/// бы `WAIT_NOHANG` в цикле.
fn wait(id: usize, flags: usize) -> i64 {
    let Ok(raw) = u32::try_from(id) else {
        return ERR_NO_TASK;
    };
    let task = sched::TaskId::new(raw);

    if flags & WAIT_NOHANG != 0 {
        return match sched::lookup(task) {
            Some((_, sched::TaskState::Finished)) => {
                sched::result_of(task).unwrap_or(ERR_NO_TASK)
            }
            Some(_) => ERR_AGAIN,
            None => ERR_NO_TASK,
        };
    }

    // Программу могли попросить остановиться, пока она ждала чужую. Проверка
    // до сна, а не после: снятие происходит на возврате в третье кольцо, а
    // ожидание задачи, которая не кончится, туда не возвращается никогда.
    if super::kill_pending() {
        return ERR_NO_TASK;
    }
    sched::wait(task).unwrap_or(ERR_NO_TASK)
}

/// `mkdir(ptr, len, mode) -> 0`.
/// Довести отложенные записи до носителя после правки, сделанной родной
/// программой (фаза 74).
///
/// Отложенная запись тома — ради программ Linux, пишущих тысячами мелких
/// кусков (Rider); у них есть `fsync`. Родные программы (`pkg`, «Параметры»,
/// «Файлы») написаны в расчёте на то, что закрытый файл и удалённое имя уже на
/// диске, — и выключение питания следом не должно их отменять. Сброс чистого
/// тома ничего не стоит.
fn settled(result: i64) -> i64 {
    if !crate::user::with_current(|program| program.linux).unwrap_or(true) {
        crate::fs::writeback_all();
    }
    result
}

fn mkdir(ptr: usize, len: usize, mode: usize) -> i64 {
    let mut buffer = [0u8; MAX_PATH];
    let mut key = alloc::string::String::new();
    let path = match copy_fs_path_as(ptr, len, &mut buffer, false, &mut key) {
        Ok(path) => path,
        Err(err) => return err,
    };
    // Имя занято ссылкой (22.12) — как у Linux.
    if !key.is_empty() && super::symlink::is_link(&key) {
        return ERR_EXISTS;
    }
    // Права обрезаются до девяти бит: тип узла задаёт ядро, и программа,
    // приславшая в этом аргументе что угодно, не должна получить каталог,
    // притворяющийся устройством.
    let mode = (mode as u16) & 0o777;
    match crate::fs::mkdir_as(super::credentials(), path, mode) {
        Some(Ok(())) => 0,
        Some(Err(err)) => vfs_errno(err),
        None => ERR_NO_FILESYSTEM,
    }
}

/// `remove(ptr, len) -> 0`.
fn remove(ptr: usize, len: usize) -> i64 {
    let mut buffer = [0u8; MAX_PATH];
    // Ссылка (22.12) стирается сама, а не то, на что она указывает.
    let mut key = alloc::string::String::new();
    let path = match copy_fs_path_as(ptr, len, &mut buffer, false, &mut key) {
        Ok(path) => path,
        Err(err) => return err,
    };
    if !key.is_empty() && super::symlink::remove(&key) {
        return 0;
    }
    // Файл, который кто-то держит открытым или исполняет, доживает до
    // последнего закрытия, как в Unix (23.12, `fs::orphan`).
    if crate::fs::orphan::unlink_open(super::credentials(), path) {
        return 0;
    }
    match crate::fs::remove_as(super::credentials(), path) {
        Some(Ok(())) => {
            // Стёртый каталог уносит ссылки, что были в нём.
            if !key.is_empty() {
                super::symlink::forget_under(&key);
            }
            0
        }
        Some(Err(err)) => vfs_errno(err),
        None => ERR_NO_FILESYSTEM,
    }
}

/// `read(fd, ptr, len) -> сколько прочитано`.
fn read(fd: usize, ptr: usize, len: usize) -> i64 {
    if len == 0 {
        return 0;
    }
    // Именно `WRITE`: сюда ядро пишет. Страница, которую программа отдала на
    // запись только себе на чтение, — это отказ в кольце ноль, см. заголовок.
    if !space::user_can(ptr, len, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }

    // SAFETY: диапазон проверен по таблицам программы и доступен ей на запись;
    // пока исполняется этот вызов, отображение не меняется — менять его может
    // только ядро, а оно сейчас здесь.
    let buffer = unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len) };

    if standard(fd) == Some(FD_STDIN) {
        // Ввод перенаправлен в канал — читаем оттуда и **ждём**, как ждал бы
        // терминал. Ноль означает конец: писателей у канала не осталось.
        if let Some(Some(stdin)) = super::with_current(|program| program.stdin.clone()) {
            return match stdin.read(buffer, true) {
                Ok(read) => read as i64,
                Err(_) => 0,
            };
        }
        return read_input(buffer);
    }

    // Сокет ждёт данных — вне замка программы (фаза 65a).
    if let Some(Some(socket)) = super::with_current(|program| program.files.socket(fd)) {
        return match socket.read(ptr, len) {
            Ok(read) => read as i64,
            Err(err) => err,
        };
    }
    // Ждущий канал — тоже вне замка (фаза 66b).
    if let Some(Some(waiting)) = super::with_current(|program| program.files.waiting_pipe(fd)) {
        return match waiting {
            super::files::Waiting::Read(reader) => pipe_read_waiting(&reader, ptr, len),
            super::files::Waiting::Write(_) => ERR_PERMISSION,
        };
    }

    #[cfg(target_arch = "x86_64")]
    if let Some(done) = crate::linux::ipc::native_io(fd, ptr, len, false) {
        return done;
    }

    // Страницы буфера — до замка процесса (см. `prepare_write`).
    super::prepare_write(ptr, len);
    // A regular file: read outside the process lock (21.11.2026) - only the
    // descriptor lookup is under it; the open file's own position lock keeps
    // `read` on a shared descriptor consistent.
    if let Some(Some(file)) = super::with_current(|program| program.files.file_io(fd)) {
        // SAFETY: the range was checked writable above; no lock is held here.
        return match unsafe { file.read_to_user(ptr, len) } {
            Ok(read) => read as i64,
            Err(err) => errno(err),
        };
    }
    match super::with_current(|program| program.files.read(fd, buffer)) {
        Some(Ok(read)) => read as i64,
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `read(0, …)`: чтение с терминала.
///
/// # Почему здесь есть цикл со сном
///
/// Потому что у ввода, в отличие от файла, нет содержимого, которое можно
/// отдать прямо сейчас. Программа, спросившая строку, обязана остановиться до
/// тех пор, пока человек её не наберёт, — и остановиться **правильно**: выйти из
/// очереди планировщика, а не крутиться, спрашивая. Уступка в цикле занимала бы
/// процессор ровно столько же, сколько занимал бы счёт.
///
/// Буфер наполняет задача оболочки (см. [`crate::tty`]), она же и будит эту.
/// Гонка «байт пришёл раньше, чем задача уснула» закрыта тем же счётчиком
/// событий, что и в оболочке: [`sched::block_on_input`] проверяет условие под
/// своим локом.
fn read_input(buffer: &mut [u8]) -> i64 {
    loop {
        let read = crate::tty::read(buffer);
        if read > 0 {
            return read as i64;
        }
        // Ноль байт при законченном вводе — это конец, а не «подожди ещё».
        if crate::tty::at_eof() {
            return 0;
        }
        // A Linux program reading its terminal without blocking (libuv
        // under epoll, 29.11): nothing typed yet is EAGAIN, not a wait.
        if crate::tty::nonblock() {
            return ERR_AGAIN;
        }
        // Программу могли попросить остановиться, пока она спала. Проверка
        // именно здесь: снимает её [`super::check_kill`] на возврате в третье
        // кольцо, а до возврата надо ещё дойти — то есть выйти из этого цикла.
        if super::kill_pending() {
            return 0;
        }

        // Срок у сна есть всегда, и это не перестраховка: событие ввода кладёт
        // в очередь обработчик прерывания, а он не имеет права ждать лока
        // планировщика — то есть пробуждение можно потерять. Со сроком потеря
        // стоит десятой доли секунды, без срока — всей программы.
        let deadline = crate::time::uptime_ms() + 100;
        let session = sched::session();
        sched::block_on_input(deadline, || crate::tty::ready_in(session));
    }
}

/// `rename(ptr, old_len, total_len)`.
///
/// Оба пути приходят одним буфером — см. `SYS_RENAME` в договоре.
fn rename(ptr: usize, old_len: usize, total: usize) -> i64 {
    if old_len == 0 || old_len >= total || total > 2 * MAX_PATH {
        return ERR_BAD_PATH;
    }
    if !space::user_can(ptr, total, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: диапазон проверен по таблицам программы и доступен ей на чтение.
    let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, total) };

    let mut buffer = [0u8; 2 * MAX_PATH];
    buffer[..total].copy_from_slice(bytes);
    let (Ok(old), Ok(new)) = (
        core::str::from_utf8(&buffer[..old_len]),
        core::str::from_utf8(&buffer[old_len..total]),
    ) else {
        return ERR_BAD_PATH;
    };

    // Программа, понимающая ссылки (22.12): ссылка переносится в таблице,
    // каталог берёт свои ссылки с собой.
    if let (Some(from), Some(to)) = (super::symlink::through(old, false), super::symlink::through(new, false)) {
        if let Some(answer) = super::symlink::rename(&from, &to) {
            return answer;
        }
        return match crate::fs::rename_as(super::credentials(), &from.system, &to.system) {
            Some(Ok(())) => {
                super::symlink::renamed(&from, &to);
                0
            }
            Some(Err(err)) => vfs_errno(err),
            None => ERR_NO_FILESYSTEM,
        };
    }
    let (old, new) = (viewed(old), viewed(new));
    match crate::fs::rename_as(super::credentials(), &old, &new) {
        Some(Ok(())) => 0,
        Some(Err(err)) => vfs_errno(err),
        None => ERR_NO_FILESYSTEM,
    }
}

/// `seek(fd, offset, whence)`.
///
/// Возвращает новую позицию. Смещение знаковое: назад двигаться можно, и
/// именно это отличает `seek` от «пропустить вперёд, читая в никуда».
fn seek(fd: usize, offset: i64, whence: usize) -> i64 {
    let whence = match whence {
        SEEK_SET => files::Whence::Set,
        SEEK_CUR => files::Whence::Current,
        SEEK_END => files::Whence::End,
        // Неизвестное значение — не «возьмём начало по умолчанию»: программа
        // просила не то, что получила бы, и молчаливая подстановка превратила
        // бы её ошибку в тихо неверные данные.
        _ => return ERR_UNSUPPORTED,
    };

    match super::with_current(|program| program.files.seek(fd, offset, whence)) {
        Some(Ok(position)) => position as i64,
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `readdir(fd, ptr, len) -> 1 | 0`.
///
/// Единица — запись положена по `ptr`, ноль — каталог кончился.
fn readdir(fd: usize, ptr: usize, len: usize) -> i64 {
    // Длина проверяется до всего остального: программа, приславшая буфер
    // меньше структуры, получит отказ, а не запись, обрезанную по чужой памяти.
    if len < size_of::<Dirent>() {
        return ERR_BAD_ADDRESS;
    }
    // Именно `WRITE`: сюда пишет ядро. И именно по таблицам программы — тем же
    // правом, которое спросил бы процессор, если бы писала она сама.
    if !space::user_can(ptr, size_of::<Dirent>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }

    let entry = match super::with_current(|program| program.files.next_entry(fd)) {
        Some(Ok(Some(entry))) => entry,
        // Каталог кончился. Ноль, а не ошибка: конец перечисления — обычное
        // событие, ровно как ноль байт в конце файла.
        Some(Ok(None)) => return 0,
        Some(Err(err)) => return errno(err),
        None => return ERR_NO_PROGRAM,
    };

    let mut out = Dirent {
        size: entry.size,
        mtime: entry.mtime,
        mode: u32::from(entry.mode),
        uid: entry.uid,
        gid: entry.gid,
        kind: match entry.kind {
            NodeKind::Directory => KIND_DIRECTORY,
            NodeKind::File => KIND_FILE,
        },
        name_len: 0,
        name: [0; MAX_NAME],
    };

    // Имя длиннее буфера обрезается, а не роняет вызов: предел здесь тот же,
    // что у имени в ext2, поэтому обрезать на самом деле нечего — но полагаться
    // на это в коде, который пишет в чужую память, нельзя.
    let name = entry.name.as_bytes();
    let copy = name.len().min(MAX_NAME);
    out.name[..copy].copy_from_slice(&name[..copy]);
    out.name_len = copy as u32;

    // Запись невыровненная — в отличие от `stat`, который требует выравнивания и
    // отказывает без него. Разница в том, что `Dirent` вчетверо крупнее и
    // программа, скорее всего, держит его в массиве или на стеке, где
    // выравнивание получится само; требовать его отдельно значило бы отказывать
    // из-за того, с чем ядро прекрасно справляется одной инструкцией.
    //
    // SAFETY: диапазон проверен по таблицам программы и доступен ей на запись;
    // пока исполняется вызов, отображение менять некому — ядро сейчас здесь.
    unsafe { core::ptr::write_unaligned(ptr as *mut Dirent, out) };
    1
}

/// `close(fd)`.
fn close(fd: usize) -> i64 {
    // 14.12: the file is let go after the process lock (`Table::take`): a
    // file on a network share is closed on the server, which may take long.
    match super::with_current(|program| program.files.take(fd)) {
        Some(Ok(file)) => {
            drop(file);
            0
        }
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `stat(ptr, len, out)`.
fn stat(ptr: usize, len: usize, out: usize) -> i64 {
    let mut buffer = [0u8; MAX_PATH];
    let path = match copy_fs_path(ptr, len, &mut buffer) {
        Ok(path) => path,
        Err(err) => return err,
    };

    // Выравнивание проверяется до всего остального: невыровненная запись
    // структуры — это отказ на AArch64 и молчаливая потеря скорости на x86-64,
    // и оба варианта хуже внятной ошибки.
    if out % align_of::<Stat>() != 0 {
        return ERR_BAD_ADDRESS;
    }
    if !space::user_can(out, size_of::<Stat>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }

    // Прав на сам файл не требуется — только проход по каталогам пути. Так же
    // устроен `stat` в Unix, и разница осмысленная: узнать размер файла и
    // прочитать его содержимое — разные вещи. Что скрывает каталог, тем не
    // менее скрыто: [`crate::fs::resolve_as`] спрашивает право пройти у каждого
    // каталога на пути.
    let node = match crate::fs::resolve_as(super::credentials(), path, Access::NONE) {
        Some(Ok(node)) => node,
        Some(Err(err)) => return vfs_errno(err),
        None => return ERR_NO_FILESYSTEM,
    };

    let meta = node.metadata();
    let value = Stat {
        size: meta.size,
        mode: u32::from(meta.mode),
        uid: meta.uid,
        gid: meta.gid,
        kind: match meta.kind {
            NodeKind::File => KIND_FILE,
            NodeKind::Directory => KIND_DIRECTORY,
        },
    };

    // SAFETY: адрес проверен на выравнивание и на то, что вся структура лежит в
    // страницах, доступных программе на запись.
    unsafe { core::ptr::write(out as *mut Stat, value) };
    0
}

/// Скопировать путь из памяти программы в буфер ядра.
///
/// Копия, а не срез поверх её памяти: путь уезжает в файловую систему, где
/// проживёт дольше одного обращения, а память программы всё это время остаётся
/// её памятью.
fn copy_path<'a>(ptr: usize, len: usize, buffer: &'a mut [u8; MAX_PATH]) -> Result<&'a str, i64> {
    if len == 0 || len > MAX_PATH {
        return Err(ERR_BAD_PATH);
    }
    if !space::user_can(ptr, len, PageFlags::READ) {
        return Err(ERR_BAD_ADDRESS);
    }
    // SAFETY: диапазон проверен по таблицам программы и доступен ей на чтение.
    let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
    buffer[..len].copy_from_slice(bytes);
    core::str::from_utf8(&buffer[..len]).map_err(|_| ERR_BAD_PATH)
}

/// A path of a file-system call (21.12): [`copy_path`], then, for a native
/// program in the Linux view of paths (`Program::linux_view`: `ls` run by
/// bash or Node), the system path the Linux parent meant - the Debian root
/// over the system, `/tmp` on the state partition (`linux_path::resolve`).
fn copy_fs_path<'a>(ptr: usize, len: usize, buffer: &'a mut [u8; MAX_PATH]) -> Result<&'a str, i64> {
    let mut key = alloc::string::String::new();
    copy_fs_path_as(ptr, len, buffer, true, &mut key)
}

/// [`copy_fs_path`] with symbolic links (22.12, `SYS_SYMLINK`): for a
/// program that understands them (`Program::native_links`) the path goes
/// through the kernel's link table - the last name only when `follow_last`
/// (not for `remove`, `rename`, `mkdir`) - and `key` gets the Linux path
/// after the links (empty for other programs).
fn copy_fs_path_as<'a>(
    ptr: usize,
    len: usize,
    buffer: &'a mut [u8; MAX_PATH],
    follow_last: bool,
    key: &mut alloc::string::String,
) -> Result<&'a str, i64> {
    let len = copy_path(ptr, len, buffer)?.len();
    let given = core::str::from_utf8(&buffer[..len]).map_err(|_| ERR_BAD_PATH)?;
    let system = match super::symlink::through(given, follow_last) {
        Some(seen) => {
            *key = seen.key;
            (seen.system != given && seen.system.len() <= MAX_PATH).then_some(seen.system)
        }
        None => match viewed(given) {
            alloc::borrow::Cow::Owned(system) if system.len() <= MAX_PATH => Some(system),
            _ => None,
        },
    };
    let len = match system {
        Some(system) => {
            buffer[..system.len()].copy_from_slice(system.as_bytes());
            system.len()
        }
        None => len,
    };
    core::str::from_utf8(&buffer[..len]).map_err(|_| ERR_BAD_PATH)
}

/// `path` as the file system names it for the current program (see
/// [`copy_fs_path`]).
fn viewed(path: &str) -> alloc::borrow::Cow<'_, str> {
    if !path.starts_with('/') || !super::with_current(|program| program.linux_view).unwrap_or(false) {
        return alloc::borrow::Cow::Borrowed(path);
    }
    let system = crate::linux_path::resolve(path, super::credentials());
    if system == path {
        alloc::borrow::Cow::Borrowed(path)
    } else {
        alloc::borrow::Cow::Owned(system)
    }
}

/// `update(ptr, len) -> номер слота`.
///
/// Вся работа — в [`crate::slot::apply`]: та же функция, которую зовёт команда
/// оболочки, с той же проверкой подписи внутри. Здесь только два решения,
/// которых у оболочки нет.
///
/// Первое: **только root**. Обновление — это запись в чужой раздел и смена
/// того, с чего машина загрузится; программа, работающая от имени человека, не
/// вправе такого заказывать, даже если файл ей читать разрешено.
///
/// Второе: причина отказа печатается **здесь**, а программе уходит один код.
/// Причину знает ядро, и знает целиком — вплоть до имени куска, чей хеш не
/// сошёлся; превращать её в число значило бы завести второй словарь отказов
/// ради того, чтобы программа перевела его обратно в слова, но хуже.
fn update(ptr: usize, len: usize, mode: usize) -> i64 {
    // Where the update is (03.12): anyone may ask, the answer is packed
    // into the result and the words go into the caller's buffer.
    if mode == user_abi::UPDATE_STATUS {
        let progress = crate::slot::progress();
        let text = if progress.phase == user_abi::UPDATE_PHASE_FAILED { &progress.error } else { &progress.version };
        if len > 0 {
            let mut cut = text.len().min(len);
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            if !space::copy_to_user(ptr, &text.as_bytes()[..cut]) {
                return ERR_BAD_ADDRESS;
            }
            if cut < len && !space::copy_to_user(ptr + cut, &[0]) {
                return ERR_BAD_ADDRESS;
            }
        }
        let slot_b = i64::from(progress.target == Some(slots::Slot::B));
        return (i64::from(progress.phase) << 56) | (i64::from(progress.part) << 48) | (slot_b << 16) | i64::from(progress.permille());
    }
    if !super::credentials().is_root() {
        return ERR_PERMISSION;
    }
    if mode == user_abi::UPDATE_REPORT {
        if len == 0 || len > 1024 || !space::user_can(ptr, len, PageFlags::READ) {
            return ERR_BAD_ADDRESS;
        }
        // SAFETY: the range was checked by the program's tables, readable to it.
        let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
        let mut copy = [0u8; 1024];
        copy[..len].copy_from_slice(bytes);
        let Ok(text) = core::str::from_utf8(&copy[..len]) else { return ERR_BAD_PATH };
        crate::slot::report(text);
        return 0;
    }
    let mut buffer = [0u8; MAX_PATH];
    let path = match copy_fs_path(ptr, len, &mut buffer) {
        Ok(path) => path,
        Err(err) => return err,
    };
    if mode == user_abi::UPDATE_START {
        return match crate::slot::start(path, super::credentials()) {
            Ok(()) => 0,
            Err(crate::slot::Error::Busy) => user_abi::ERR_IN_PROGRESS,
            Err(crate::slot::Error::AlreadyPending) => user_abi::ERR_EXISTS,
            Err(err) => {
                crate::kprintln!("  sysupdate   : {err}");
                ERR_UPDATE_REFUSED
            }
        };
    }
    if mode != user_abi::UPDATE_BLOCKING {
        return user_abi::ERR_UNSUPPORTED;
    }
    match crate::slot::apply(path) {
        // Номер, а не буква: через регистр результата уезжает число. Обратно в
        // букву его переводит программа — тем же соответствием, что записано в
        // договоре.
        Ok(slots::Slot::A) => 0,
        Ok(slots::Slot::B) => 1,
        Err(err) => {
            crate::kprintln!("  sysupdate   : {err}");
            ERR_UPDATE_REFUSED
        }
    }
}

/// Перевести отказ файловой системы в код договора.
// ---------------------------------------------------------------------------
// Сеть
// ---------------------------------------------------------------------------

/// Номер соединения TCP, если это он.
fn as_stream(index: usize) -> Option<usize> {
    index.checked_sub(STREAM_FIRST)
}

/// `socket(kind) -> номер сокета`.
/// `sockfd(вид, флаги) -> дескриптор` (фаза 65a).
fn sockfd(kind: usize, flags: usize) -> i64 {
    // Право — то же, что у старого `socket`, и проверяется там же: у открытия.
    if !super::allow(Rights::NET) {
        return ERR_PERMISSION;
    }
    if flags & !user_abi::SOCK_NONBLOCK != 0 {
        return ERR_UNSUPPORTED;
    }
    let tcp = match kind {
        SOCK_UDP => false,
        SOCK_TCP => true,
        _ => return ERR_UNSUPPORTED,
    };
    let socket = match super::sock::Sock::open(tcp, flags & user_abi::SOCK_NONBLOCK != 0) {
        Ok(socket) => socket,
        Err(err) => return err,
    };
    // Места в таблице не нашлось — сокет закроется сам, уходя из области.
    match super::with_current(|program| program.files.install_socket(socket)) {
        Some(Ok(fd)) => fd as i64,
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `sockctl(дескриптор, действие, аргумент) -> ответ` (фаза 65a).
fn sockctl(fd: usize, op: usize, arg: usize) -> i64 {
    let Some(Some(socket)) = super::with_current(|program| program.files.socket(fd)) else {
        return ERR_BAD_FD;
    };
    let done = |result: Result<(), i64>| result.map_or_else(|err| err, |()| 0);
    match op {
        user_abi::SOCKCTL_BIND => {
            let Ok(port) = u16::try_from(arg) else {
                return ERR_BAD_ADDRESS;
            };
            socket.bind(port).map_or_else(|err| err, i64::from)
        }
        user_abi::SOCKCTL_CONNECT => {
            let address = (arg >> 16) as u32;
            let port = (arg & 0xffff) as u16;
            done(socket.connect(address, port))
        }
        user_abi::SOCKCTL_LISTEN => done(socket.listen()),
        user_abi::SOCKCTL_ACCEPT => {
            let accepted = match socket.accept() {
                Ok(accepted) => accepted,
                Err(err) => return err,
            };
            match super::with_current(|program| program.files.install_socket(accepted)) {
                Some(Ok(fd)) => fd as i64,
                Some(Err(err)) => errno(err),
                None => ERR_NO_PROGRAM,
            }
        }
        user_abi::SOCKCTL_SHUTDOWN => done(socket.shutdown()),
        user_abi::SOCKCTL_NONBLOCK => {
            socket.set_nonblock(arg != 0);
            0
        }
        user_abi::SOCKCTL_RCVTIMEO | user_abi::SOCKCTL_SNDTIMEO => {
            socket.set_timeout(op == user_abi::SOCKCTL_SNDTIMEO, arg as u64);
            0
        }
        user_abi::SOCKCTL_TIMEOUT => socket.timeout(arg != 0).min(i64::MAX as u64) as i64,
        // 22.12: `MSG_PEEK` - байты остаются в сокете.
        user_abi::SOCKCTL_PEEK => {
            if arg % align_of::<user_abi::SockPeek>() != 0
                || !space::user_can(arg, size_of::<user_abi::SockPeek>(), PageFlags::READ)
            {
                return ERR_BAD_ADDRESS;
            }
            // SAFETY: адрес проверен на выравнивание и на чтение.
            let request = unsafe { core::ptr::read(arg as *const user_abi::SockPeek) };
            if request.len == 0 {
                return 0;
            }
            match socket.peek(request.buf as usize, request.len as usize) {
                Ok(read) => read as i64,
                Err(err) => err,
            }
        }
        user_abi::SOCKCTL_INFO => {
            if arg % align_of::<user_abi::SockInfo>() != 0
                || !space::user_can(arg, size_of::<user_abi::SockInfo>(), PageFlags::WRITE)
            {
                return ERR_BAD_ADDRESS;
            }
            match socket.info() {
                Ok(info) => {
                    // SAFETY: адрес проверен на выравнивание и на запись.
                    unsafe { core::ptr::write(arg as *mut user_abi::SockInfo, info) };
                    0
                }
                Err(err) => err,
            }
        }
        _ => ERR_UNSUPPORTED,
    }
}

fn socket(kind: usize) -> i64 {
    // Сеть — первое право, которое проверяется по-настоящему (манифест пакета,
    // `permissions=net`). Проверка стоит у открытия, а не у отправки: сокет,
    // который нельзя было открыть, не пригодится ни одному следующему вызову,
    // и отказ приходит туда, где программа ещё умеет его показать.
    if !super::allow(Rights::NET) {
        return ERR_PERMISSION;
    }
    match kind {
        SOCK_UDP => match net::socket_open(sched::current()) {
            Ok(index) => index as i64,
            Err(err) => net_errno(err),
        },
        SOCK_TCP => match net::stream_open(sched::current()) {
            Ok(index) => (index + STREAM_FIRST) as i64,
            Err(err) => net_errno(err),
        },
        _ => ERR_UNSUPPORTED,
    }
}

/// `bind(сокет, порт) -> назначенный порт`.
fn bind(index: usize, port: usize) -> i64 {
    let Ok(port) = u16::try_from(port) else {
        return ERR_BAD_ADDRESS;
    };
    let result = match as_stream(index) {
        Some(stream) => net::stream_bind(sched::current(), stream, port),
        None => net::socket_bind(sched::current(), index, port),
    };
    match result {
        Ok(port) => i64::from(port),
        Err(err) => net_errno(err),
    }
}

/// `connect(сокет, адрес, порт) -> локальный порт или 0`.
fn connect(index: usize, address: usize, port: usize) -> i64 {
    let (Ok(address), Ok(port)) = (u32::try_from(address), u16::try_from(port)) else {
        return ERR_BAD_ADDRESS;
    };
    if let Some(stream) = as_stream(index) {
        // У потока `connect` только начинает рукопожатие: установления связи
        // придётся подождать, и узнать о нём — через `SYS_STREAMSTATE`.
        // Возвращать «готово» здесь значило бы соврать.
        return match net::stream_connect(sched::current(), stream, Ipv4(address), port) {
            Ok(()) => 0,
            Err(err) => net_errno(err),
        };
    }
    match net::socket_connect(sched::current(), index, Ipv4(address), port) {
        Ok(local) => i64::from(local),
        Err(err) => net_errno(err),
    }
}

/// `listen(сокет) -> 0`.
fn listen(index: usize) -> i64 {
    let Some(stream) = as_stream(index) else {
        // Датаграммы не слушают: у них нет соединений, которые можно было бы
        // принимать.
        return ERR_UNSUPPORTED;
    };
    match net::stream_listen(sched::current(), stream) {
        Ok(()) => 0,
        Err(err) => net_errno(err),
    }
}

/// `accept(сокет) -> номер нового соединения`.
fn accept(index: usize) -> i64 {
    let Some(stream) = as_stream(index) else {
        return ERR_UNSUPPORTED;
    };
    match net::stream_accept(sched::current(), stream) {
        Ok(Some(accepted)) => (accepted + STREAM_FIRST) as i64,
        Ok(None) => ERR_AGAIN,
        Err(err) => net_errno(err),
    }
}

/// `shutdown(сокет) -> 0`.
fn shutdown(index: usize) -> i64 {
    let Some(stream) = as_stream(index) else {
        return ERR_UNSUPPORTED;
    };
    match net::stream_shutdown(sched::current(), stream) {
        Ok(()) => 0,
        Err(err) => net_errno(err),
    }
}

/// `streamstate(сокет, out) -> 0`.
fn streamstate(index: usize, out: usize) -> i64 {
    let Some(stream) = as_stream(index) else {
        return ERR_UNSUPPORTED;
    };
    if !space::user_can(out, size_of::<StreamState>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let (state, peer_closed, reset) = match net::stream_state(sched::current(), stream) {
        Ok(state) => state,
        Err(err) => return net_errno(err),
    };
    let value = StreamState {
        open: u8::from(state.is_open()),
        peer_closed: u8::from(peer_closed),
        reset: u8::from(reset),
        _reserved: 0,
    };
    // SAFETY: диапазон проверен на запись и вмещает структуру целиком.
    unsafe { core::ptr::write_unaligned(out as *mut StreamState, value) };
    0
}

/// `send(сокет, ptr, len) -> len`.
fn send(index: usize, ptr: usize, len: usize) -> i64 {
    if !space::user_can(ptr, len, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: диапазон проверен по таблицам самой программы; ядро и программа
    // исполняются по очереди на одном процессоре, поэтому менять эти байты во
    // время чтения некому.
    let data = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
    let result = match as_stream(index) {
        Some(stream) => net::stream_send(sched::current(), stream, data),
        None => net::socket_send(sched::current(), index, data),
    };
    match result {
        Ok(sent) => sent as i64,
        Err(err) => net_errno(err),
    }
}

/// `recv(сокет, ptr, len) -> сколько байт`.
fn recv(index: usize, ptr: usize, len: usize) -> i64 {
    if !space::user_can(ptr, len, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }

    if let Some(stream) = as_stream(index) {
        // SAFETY: диапазон проверен по таблицам программы на запись.
        let out = unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len) };
        return match net::stream_recv(sched::current(), stream, out) {
            // Ноль означает «пока ничего»; конец потока программа узнаёт
            // отдельным вызовом, потому что это другое утверждение.
            Ok(0) => ERR_AGAIN,
            Ok(taken) => taken as i64,
            Err(err) => net_errno(err),
        };
    }

    let received = match net::socket_recv(sched::current(), index) {
        // Пустая очередь — это «ещё не сейчас», а не ошибка: программа сама
        // решит, спать ей или сдаться.
        Ok(None) => return ERR_AGAIN,
        Ok(Some(received)) => received,
        Err(err) => return net_errno(err),
    };

    // Датаграмма, не поместившаяся в буфер, **обрезается**, а не откладывается:
    // границы у неё есть, и вторая половина без первой не значит ничего. Так же
    // ведёт себя `recvfrom` везде, где он есть.
    let copied = received.data.len().min(len);
    // SAFETY: диапазон проверен по таблицам программы на запись; копируется не
    // больше, чем в него влезает.
    unsafe {
        core::ptr::copy_nonoverlapping(received.data.as_ptr(), ptr as *mut u8, copied);
    }
    copied as i64
}

/// `peer(сокет, out) -> 0`.
fn peer(index: usize, out: usize) -> i64 {
    if !space::user_can(out, size_of::<Peer>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let peer = match net::socket_peer(sched::current(), index) {
        Ok(Some(peer)) => peer,
        // Ни одной датаграммы ещё не забрано — спрашивать не о ком.
        Ok(None) => return ERR_AGAIN,
        Err(err) => return net_errno(err),
    };
    let value = Peer { address: peer.0.0, port: peer.1, _reserved: 0 };
    // SAFETY: диапазон проверен на запись и вмещает структуру целиком.
    unsafe { core::ptr::write_unaligned(out as *mut Peer, value) };
    0
}

/// `close_socket(сокет) -> 0`.
fn close_socket(index: usize) -> i64 {
    let result = match as_stream(index) {
        Some(stream) => net::stream_close(sched::current(), stream),
        None => net::socket_close(sched::current(), index),
    };
    match result {
        Ok(()) => 0,
        Err(err) => net_errno(err),
    }
}

/// `netconf(ptr, len) -> 0`.
///
/// Только root: адрес интерфейса — решение о машине целиком, а не о программе,
/// которая его сообщает. Клиент DHCP работает от root именно поэтому, и это
/// записано в описании службы, а не подразумевается.
fn netconf(ptr: usize, len: usize) -> i64 {
    if super::credentials().uid != 0 {
        return ERR_PERMISSION;
    }
    // И право сверх личности: настроить сеть — это про сеть, а `root` внутри
    // пакета без права на сеть остаётся программой без права на сеть.
    if !super::allow(Rights::NET) {
        return ERR_PERMISSION;
    }
    // 25.11: a lease may come as `NetLease` — `NetConfig` and the server, the
    // term and the alternate DNS server for «Сведения» of the adapter.
    let long = len == size_of::<user_abi::NetLease>();
    if (len != size_of::<NetConfig>() && !long) || !space::user_can(ptr, len, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }
    // The adapter is set by hand or switched off: a lease that comes now is
    // late, not news (`/bin/dhcp` stands down by `NetInfo::flags`).
    if !net::adapter::dhcp_may_apply() {
        return ERR_PERMISSION;
    }
    // SAFETY: диапазон проверен по таблицам программы и вмещает структуру.
    let config = unsafe { core::ptr::read_unaligned(ptr as *const NetConfig) };
    let result = match net::configure_all(
        Ipv4(config.address),
        Ipv4(config.netmask),
        Ipv4(config.gateway),
        Ipv4(config.dns),
    ) {
        Ok(()) => 0,
        Err(err) => net_errno(err),
    };
    if result == 0 && long {
        // SAFETY: as above — the range holds a whole `NetLease`.
        let lease = unsafe { core::ptr::read_unaligned(ptr as *const user_abi::NetLease) };
        net::adapter::note_lease(Ipv4(lease.server), lease.seconds, Ipv4(config.dns), Ipv4(lease.dns2));
    }
    result
}

/// `netinfo(ptr, len) -> 0`.
///
/// Читать состояние сети вправе любая программа: аппаратный адрес карты и так
/// написан в каждом кадре, который она отправляет, а прятать от программы то,
/// что видно всей подсети, значит усложнять без выгоды.
fn netinfo(ptr: usize, len: usize) -> i64 {
    if len != size_of::<NetInfo>() || !space::user_can(ptr, len, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let info = match net::status() {
        Some(status) => NetInfo {
            mac: status.mac,
            present: 1,
            flags: net::adapter::netinfo_flags(),
            address: status.address.0,
            netmask: status.netmask.0,
            gateway: status.gateway.0,
            dns: status.dns.0,
        },
        // Карты нет — это не ошибка вызова, а ответ на него: программа обязана
        // уметь отличить «сети нет» от «спросить не получилось».
        None => NetInfo::default(),
    };
    // SAFETY: диапазон проверен на запись и вмещает структуру целиком.
    unsafe { core::ptr::write_unaligned(ptr as *mut NetInfo, info) };
    0
}

/// `resolve(ptr, len, out) -> 0`.
fn resolve(ptr: usize, len: usize, out: usize) -> i64 {
    // Разрешение имени — тоже сеть, и отдельным вызовом: до сокета оно не
    // доходит, а наружу уходит запрос с именем, которое программа выбрала.
    if !super::allow(Rights::NET) {
        return ERR_PERMISSION;
    }
    /// Сколько ждать ответа сервера имён.
    const TIMEOUT_MS: u64 = 3_000;

    let mut buffer = [0u8; MAX_PATH];
    let name = match copy_path(ptr, len, &mut buffer) {
        Ok(name) => name,
        Err(err) => return err,
    };
    if !space::user_can(out, 4, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    match net::resolve(name, TIMEOUT_MS) {
        Ok(address) => {
            // SAFETY: четыре байта проверены на запись.
            unsafe {
                core::ptr::copy_nonoverlapping(address.to_bytes().as_ptr(), out as *mut u8, 4);
            }
            0
        }
        Err(err) => net_errno(err),
    }
}

/// `random(ptr, len) -> len`.
///
/// Ограничения на длину нет: программа, попросившая мегабайт случайности,
/// потратит его сама, а пул от этого не истощается — он не расходуемый запас,
/// а состояние, которое прокручивается.
/// Ключи SSH, которые загрузчик нашёл на флешке (фаза 68o).
static LIVE_KEYS: crate::sync::SpinLock<alloc::vec::Vec<u8>> = crate::sync::SpinLock::new(alloc::vec::Vec::new());

/// Запомнить ключи из `BootInfo`.
pub fn set_live_keys(keys: &[u8]) {
    *LIVE_KEYS.lock() = keys.to_vec();
}

/// `SYS_LIVE_KEYS`: отдать ключи root'у.
fn live_keys(ptr: usize, len: usize) -> i64 {
    if !super::credentials().is_root() {
        return ERR_PERMISSION;
    }
    // Копия — до записи в память программы: её страница может прийти по
    // первому касанию, а под спин-замком ждать нельзя.
    let keys = LIVE_KEYS.lock().clone();
    let count = keys.len().min(len);
    if count == 0 {
        return 0;
    }
    if !space::user_can(ptr, count, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: диапазон проверен по таблицам программы на запись.
    unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, count) }.copy_from_slice(&keys[..count]);
    count as i64
}

/// 21.12: the native calls a Linux program may make through the SDK gate
/// `/dev/fossai-sdk` (`linux::fossaisdk`, `libfossai.so` of `FossAi.Sdk` on
/// the real .NET). Only these: a desktop card, a line about the system, the
/// clipboard, the counters of `SYS_SYSINFO` and (gate 2) the program's own
/// windows; `None` - the gate does not let the number through.
pub(crate) fn sdk_gateway(number: usize, a0: usize, a1: usize, a2: usize) -> Option<i64> {
    match number {
        user_abi::SYS_NOTIFY => Some(notify(a0, a1, a2)),
        user_abi::SYS_SYSTEXT => Some(systext(a0, a1, a2)),
        user_abi::SYS_CLIPBOARD => Some(clipboard(a0, a1, a2)),
        // 21.12 (gate 2, Avalonia.FossAi and WinForms on CoreCLR): the
        // program's own windows. `winopen`/`winpopup` check the `windows`
        // right of the package themselves; the rest act only on windows of
        // the calling task (`own_window`), so a program without windows has
        // nothing to name. One thread of the program makes all these calls
        // (the window belongs to the task that opened it).
        // Pixel format, screen size, scale and dark theme for the windows.
        SYS_SYSINFO => Some(sysinfo(a0)),
        SYS_WINOPEN => Some(winopen(a0, a1)),
        SYS_WINCOMMIT => Some(wincommit(a0 as i64, a1, a2)),
        SYS_WINEVENT => Some(winevent(a0 as i64, a1)),
        SYS_WINCLOSE => Some(winclose(a0 as i64)),
        user_abi::SYS_WINRESIZE => Some(winresize(a0 as i64, a1)),
        user_abi::SYS_WINSTYLE => Some(winstyle(a0 as i64, a1, a2)),
        user_abi::SYS_WINLIMITS => Some(winlimits(a0 as i64, a1, a2)),
        user_abi::SYS_WINCURSOR => Some(wincursor(a0 as i64, a1, a2)),
        user_abi::SYS_WINTITLE => Some(wintitle(a0 as i64, a1, a2)),
        user_abi::SYS_WINOWNER => Some(winowner(a0 as i64, a1 as i64, a2)),
        user_abi::SYS_WINPOPUP => Some(winpopup(a0, a1 as i64, a2)),
        user_abi::SYS_WINPLACE => Some(winplace(a0 as i64, a1)),
        _ => None,
    }
}

/// `SYS_NOTIFY`: `title\ntext` as a card of the desktop.
fn notify(ptr: usize, len: usize, how: usize) -> i64 {
    let app_len = how & user_abi::NOTIFY_APP_MASK;
    let over = (how >> user_abi::NOTIFY_OVER_SHIFT) as u32;
    let owner = super::current_space_root().map_or(0, |root| root.as_u64());
    if how & user_abi::NOTIFY_CLOSE != 0 {
        return if crate::ui::appnote::close_own(owner, over) { 0 } else { ERR_PERMISSION };
    }
    if len > user_abi::NOTIFY_MAX {
        return ERR_BAD_PATH;
    }
    if len > 0 && !space::user_can(ptr, len, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }
    let bytes = if len == 0 { &[][..] } else {
        // SAFETY: the range is checked against the program's tables for reading.
        unsafe { core::slice::from_raw_parts(ptr as *const u8, len) }
    };
    let Ok(text) = core::str::from_utf8(bytes) else {
        return ERR_BAD_PATH;
    };
    let (app, text) = if app_len > 0 && text.is_char_boundary(app_len.min(text.len())) && app_len <= text.len() {
        text.split_at(app_len)
    } else {
        (crate::sched::current_name(), text)
    };
    let (action, text) = match text.split_once('\n') {
        Some((action, text)) if how & user_abi::NOTIFY_ACTION != 0 => (action.split_once('\t'), text),
        _ => (None, text),
    };
    let (title, body) = text.split_once('\n').unwrap_or((text, ""));
    let change = crate::ui::appnote::Change {
        over,
        quiet: how & user_abi::NOTIFY_QUIET != 0,
        ongoing: how & user_abi::NOTIFY_ONGOING != 0,
        action: action.and_then(|(label, open)| notify_action(label, open)),
    };
    crate::ui::appnote::post_native(owner, app, title, body, change).map_or(ERR_PERMISSION, i64::from)
}

/// What the button of a notification opens (23.12): a page of «Параметры» or
/// the program that posted it, with its own rights - never a command line.
fn notify_action(label: &str, open: &str) -> Option<crate::ui::toast::Act> {
    let (start, rights) = if open == "self" {
        super::own_program()?
    } else if open.starts_with("settings:") && crate::ui::is_settings_page(open) {
        (alloc::string::String::from(open), fpk::Rights::NONE)
    } else {
        crate::kprintln!("  notify      : '{open}' is not something a notification may open");
        return None;
    };
    Some(crate::ui::toast::Act { label: alloc::string::String::from(label), start, rights })
}

/// `SYS_SYSTEXT`: a line about the system into the program's buffer.
fn systext(key: usize, ptr: usize, len: usize) -> i64 {
    let text = match key {
        user_abi::SYSTEXT_VERSION => crate::version_text(),
        user_abi::SYSTEXT_ARCH => alloc::string::String::from(crate::arch::ARCH_NAME),
        user_abi::SYSTEXT_HOSTNAME => super::signin::hostname(),
        user_abi::SYSTEXT_USER => {
            let name = super::session::with_name(|name| alloc::string::String::from(name));
            if name.is_empty() { alloc::string::String::from("root") } else { name }
        }
        // 14.12: `cd /opt/x && dotnet X.dll` - a native program has no
        // directory of its own; it is the one of the Linux layer when set
        // there, else the one of its terminal tab (none from the desktop).
        user_abi::SYSTEXT_CWD => {
            let linux = super::with_current(|program| program.linux_cwd.clone()).unwrap_or_default();
            if !linux.is_empty() && linux != "/" {
                linux
            } else if crate::sched::detached() {
                alloc::string::String::new()
            } else {
                crate::shell::current_dir()
            }
        }
        _ => return ERR_UNSUPPORTED,
    };
    let count = text.len().min(len);
    if count > 0 {
        if !space::user_can(ptr, count, PageFlags::WRITE) {
            return ERR_BAD_ADDRESS;
        }
        // SAFETY: the range is checked against the program's tables for writing.
        unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, count) }.copy_from_slice(&text.as_bytes()[..count]);
    }
    text.len() as i64
}

/// `SYS_CLIPBOARD`: положить текст в буфер обмена стола или забрать его.
fn clipboard(action: usize, ptr: usize, len: usize) -> i64 {
    match action {
        user_abi::CLIP_SET | user_abi::CLIP_SET_FILES => {
            if len > user_abi::CLIP_MAX || (len > 0 && !space::user_can(ptr, len, PageFlags::READ)) {
                return ERR_BAD_ADDRESS;
            }
            // Копия — до замка: страница программы может прийти по касанию.
            let bytes = if len == 0 { &[][..] } else {
                // SAFETY: диапазон проверен по таблицам программы на чтение.
                unsafe { core::slice::from_raw_parts(ptr as *const u8, len) }
            };
            let Ok(text) = core::str::from_utf8(bytes) else {
                return ERR_BAD_PATH;
            };
            if action == user_abi::CLIP_SET_FILES {
                return match crate::ui::clipboard::parse_files_wire(text) {
                    Some((paths, cut)) if !paths.is_empty() => {
                        crate::ui::clipboard::set_files(paths, cut);
                        0
                    }
                    _ => ERR_BAD_PATH,
                };
            }
            crate::ui::set_clipboard(alloc::string::String::from(text));
            0
        }
        user_abi::CLIP_SEQ => i64::from(crate::ui::clipboard::seq()),
        // 28.11: the picture of a snip (a PNG).
        user_abi::CLIP_GET_IMAGE => {
            let Some(png) = crate::ui::clipboard::image_png() else {
                return 0;
            };
            let count = png.len().min(len);
            if count > 0 {
                if !space::user_can(ptr, count, PageFlags::WRITE) {
                    return ERR_BAD_ADDRESS;
                }
                // SAFETY: диапазон проверен по таблицам программы на запись.
                unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, count) }.copy_from_slice(&png[..count]);
            }
            png.len() as i64
        }
        // 27.11: drag and drop with the desktop (`ui::dragdrop`).
        // 27.11: desktop icons dropped on a program window (`ui::dragdrop`).
        user_abi::CLIP_TAKE => {
            if len == 0 || !space::user_can(ptr, len, PageFlags::WRITE) {
                return ERR_BAD_ADDRESS;
            }
            let Some(wire) = crate::ui::dragdrop::take_handoff() else {
                return 0;
            };
            if wire.len() > len {
                return ERR_BAD_ADDRESS;
            }
            // SAFETY: диапазон проверен по таблицам программы на запись.
            unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, wire.len()) }.copy_from_slice(wire.as_bytes());
            wire.len() as i64
        }
        user_abi::CLIP_DRAG | user_abi::CLIP_DROP => {
            if len > 64 * 1024 || (len > 0 && !space::user_can(ptr, len, PageFlags::READ)) {
                return ERR_BAD_ADDRESS;
            }
            // Копия — до замка: страница программы может прийти по касанию.
            let bytes = if len == 0 { alloc::vec::Vec::new() } else {
                // SAFETY: диапазон проверен по таблицам программы на чтение.
                unsafe { core::slice::from_raw_parts(ptr as *const u8, len) }.to_vec()
            };
            let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
            let Ok(text) = core::str::from_utf8(&bytes[..end]) else {
                return ERR_BAD_PATH;
            };
            if action == user_abi::CLIP_DRAG {
                return if crate::ui::dragdrop::request_ghost(text) { 0 } else { ERR_BAD_PATH };
            }
            let paths: alloc::vec::Vec<alloc::string::String> = text.split('\n').filter(|line| !line.is_empty()).map(alloc::string::String::from).collect();
            let dir = match crate::ui::dragdrop::take_drop(&paths) {
                Some(crate::ui::dragdrop::Dropped::Folder(dir)) => dir,
                // 14.12: typed into a terminal window.
                Some(crate::ui::dragdrop::Dropped::Typed) => alloc::string::String::from(user_abi::DROP_TYPED),
                None => return 0,
            };
            let count = dir.len();
            if count > len || !space::user_can(ptr, count, PageFlags::WRITE) {
                return ERR_BAD_ADDRESS;
            }
            // SAFETY: диапазон проверен по таблицам программы на запись.
            unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, count) }.copy_from_slice(dir.as_bytes());
            count as i64
        }
        user_abi::CLIP_GET | user_abi::CLIP_GET_FILES => {
            let text = if action == user_abi::CLIP_GET { crate::ui::clipboard() } else { crate::ui::clipboard::files_wire() };
            let count = text.len().min(len);
            if count > 0 {
                if !space::user_can(ptr, count, PageFlags::WRITE) {
                    return ERR_BAD_ADDRESS;
                }
                // SAFETY: диапазон проверен по таблицам программы на запись.
                unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, count) }.copy_from_slice(&text.as_bytes()[..count]);
            }
            text.len() as i64
        }
        _ => ERR_UNSUPPORTED,
    }
}

/// `SYS_REGISTRY` (24.11): the settings store — see the contract in
/// `user_abi` and `config::registry`.
fn registry(action: usize, ptr: usize, len: usize) -> i64 {
    use crate::config::registry::{self as reg, Scope};
    let input_len = action >> 32;
    let action = action & 0xFFFF_FFFF;
    if action == user_abi::REG_SEQ {
        return reg::seq() as i64;
    }
    if len > (4 << 20) || input_len > len || input_len > 8192 || (len > 0 && !space::user_can(ptr, len, PageFlags::WRITE)) {
        return ERR_BAD_ADDRESS;
    }
    let input = if input_len == 0 { alloc::string::String::new() } else {
        // SAFETY: диапазон проверен по таблицам программы.
        let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, input_len) };
        match core::str::from_utf8(bytes) {
            Ok(text) => alloc::string::String::from(text),
            Err(_) => return ERR_BAD_PATH,
        }
    };
    let scoped = |text: &str| -> Option<(Scope, alloc::string::String)> {
        let (scope, rest) = text.split_once('\t')?;
        Some((Scope::from_word(scope)?, alloc::string::String::from(rest)))
    };
    let output: alloc::string::String = match action {
        user_abi::REG_GET => match reg::get(&input) {
            Some(value) => value,
            None => return ERR_NOT_FOUND,
        },
        user_abi::REG_GET_IN => {
            let Some((scope, key)) = scoped(&input) else { return ERR_BAD_PATH };
            match reg::get_in(scope, &key) {
                Some(value) => value,
                None => return ERR_NOT_FOUND,
            }
        }
        user_abi::REG_LIST => {
            let mut out = alloc::string::String::new();
            for (key, value) in reg::list(None, &input) {
                out.push_str(&key);
                out.push('\t');
                out.push_str(&value.replace(['\t', '\n'], " "));
                out.push('\n');
            }
            out
        }
        user_abi::REG_SET | user_abi::REG_REMOVE => {
            let Some((scope, rest)) = scoped(&input) else { return ERR_BAD_PATH };
            if !reg::may_write(super::credentials(), scope) {
                return ERR_PERMISSION;
            }
            let (key, value) = if action == user_abi::REG_SET {
                match rest.split_once('\t') {
                    Some((key, value)) => (key, Some(value)),
                    None => return ERR_BAD_PATH,
                }
            } else {
                (rest.as_str(), None)
            };
            return match reg::set(scope, key, value) {
                Ok(()) => 0,
                Err(reg::RegError::BadKey) => ERR_BAD_PATH,
                Err(reg::RegError::Fs(err)) => vfs_errno(err),
            };
        }
        _ => return ERR_UNSUPPORTED,
    };
    let bytes = output.as_bytes();
    let count = bytes.len().min(len);
    if count > 0 {
        // SAFETY: диапазон проверен по таблицам программы на запись.
        unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, count) }.copy_from_slice(&bytes[..count]);
    }
    bytes.len() as i64
}

/// `SYS_CHMOD` (24.11): права файла по пути — владельцу и root; длина 0 —
/// по дескриптору (23.12, `fchmod`).
fn chmod(ptr: usize, len: usize, mode: usize) -> i64 {
    if len == 0 {
        return match node_of(ptr, 0) {
            Ok(node) => match crate::fs::chmod_node(super::credentials(), &*node, (mode & 0o7777) as u16) {
                Ok(()) => 0,
                Err(err) => vfs_errno(err),
            },
            Err(err) => err,
        };
    }
    let mut buffer = [0u8; MAX_PATH];
    let path = match copy_fs_path(ptr, len, &mut buffer) {
        Ok(path) => path,
        Err(err) => return err,
    };
    match crate::fs::chmod_as(super::credentials(), path, (mode & 0o7777) as u16) {
        Some(Ok(())) => 0,
        Some(Err(err)) => vfs_errno(err),
        None => ERR_NO_FILESYSTEM,
    }
}

/// The node behind a path (`len > 0`) or a descriptor (`len == 0`) — for
/// [`statx`] and [`utimes`]. Pipes, sockets and standard streams have no node.
fn node_of(ptr: usize, len: usize) -> Result<alloc::sync::Arc<dyn crate::vfs::Node>, i64> {
    if len == 0 {
        return match super::with_current(|program| program.files.file_or_dir(ptr)) {
            Some(Ok(node)) => Ok(node),
            Some(Err(err)) => Err(errno(err)),
            None => Err(ERR_NO_PROGRAM),
        };
    }
    let mut buffer = [0u8; MAX_PATH];
    let path = copy_fs_path(ptr, len, &mut buffer)?;
    match crate::fs::resolve_as(super::credentials(), path, Access::NONE) {
        Some(Ok(node)) => Ok(alloc::sync::Arc::from(node)),
        Some(Err(err)) => Err(vfs_errno(err)),
        None => Err(ERR_NO_FILESYSTEM),
    }
}

/// `SYS_STATX` (24.11): [`user_abi::StatX`] of a path or a descriptor.
fn statx(ptr: usize, len: usize, out: usize) -> i64 {
    if out % align_of::<user_abi::StatX>() != 0 || !space::user_can(out, size_of::<user_abi::StatX>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let value = match node_of(ptr, len) {
        Ok(node) => {
            let meta = node.metadata();
            let times = node.times();
            user_abi::StatX {
                size: meta.size,
                mode: u32::from(meta.mode),
                uid: meta.uid,
                gid: meta.gid,
                kind: match meta.kind {
                    NodeKind::File => KIND_FILE,
                    NodeKind::Directory => KIND_DIRECTORY,
                },
                mtime: i64::from(times.mtime),
                atime: i64::from(times.atime),
                ctime: i64::from(times.ctime),
                ino: node.file_id().map_or(0, |(_, number)| number),
            }
        }
        // A descriptor without a node: the kind from `fstat`, no times.
        Err(err) if len == 0 => {
            let kind = match super::with_current(|program| program.files.describe(ptr)) {
                Some(Ok(info)) => match info.kind {
                    files::FdKind::Socket => user_abi::KIND_SOCKET,
                    _ => KIND_PIPE,
                },
                _ => return err,
            };
            user_abi::StatX { kind, ..Default::default() }
        }
        Err(err) => return err,
    };
    // SAFETY: alignment and the writable range were checked above.
    unsafe { core::ptr::write(out as *mut user_abi::StatX, value) };
    0
}

/// `SYS_UTIMES` (24.11): access/modification time of a path or descriptor.
fn utimes(ptr: usize, len: usize, times: usize) -> i64 {
    let wanted = if times == 0 {
        user_abi::FileTimes { atime: user_abi::TIME_NOW, mtime: user_abi::TIME_NOW }
    } else {
        if !space::user_can(times, size_of::<user_abi::FileTimes>(), PageFlags::READ) {
            return ERR_BAD_ADDRESS;
        }
        // SAFETY: the range is readable by the program (checked above).
        unsafe { core::ptr::read_unaligned(times as *const user_abi::FileTimes) }
    };
    let node = match node_of(ptr, len) {
        Ok(node) => node,
        Err(err) => return err,
    };
    let now = crate::time::now_unix_u32();
    let pick = |value: i64| match value {
        user_abi::TIME_OMIT => Ok(None),
        user_abi::TIME_NOW => Ok(Some(now)),
        // The file systems keep 32-bit seconds (ext2); earlier than 1970 or
        // after 2106 is clamped rather than refused — 7-Zip goes on either way.
        seconds => Ok::<_, i64>(Some(seconds.clamp(0, i64::from(u32::MAX)) as u32)),
    };
    let (Ok(atime), Ok(mtime)) = (pick(wanted.atime), pick(wanted.mtime)) else {
        return ERR_UNSUPPORTED;
    };
    if atime.is_none() && mtime.is_none() {
        return 0;
    }
    match crate::fs::set_times_node(super::credentials(), &*node, atime, mtime) {
        Ok(()) => 0,
        Err(err) => vfs_errno(err),
    }
}

/// `SYS_OPEN_WITH` (22.11): программы для файла, их значки, выбор «всегда».
fn open_with(action: usize, ptr: usize, len: usize) -> i64 {
    let input_len = action >> 32;
    let action = action & 0xFFFF_FFFF;
    if len > (8 << 20) || input_len > len || input_len > 4096 || (len > 0 && !space::user_can(ptr, len, PageFlags::WRITE)) {
        return ERR_BAD_ADDRESS;
    }
    // Вход — копией: страница программы может прийти по касанию.
    let input = if input_len == 0 { alloc::string::String::new() } else {
        // SAFETY: диапазон проверен по таблицам программы на чтение.
        let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, input_len) };
        match core::str::from_utf8(bytes) {
            Ok(text) => alloc::string::String::from(text),
            Err(_) => return ERR_BAD_PATH,
        }
    };
    let output: alloc::vec::Vec<u8> = match action {
        user_abi::OPENWITH_LIST => crate::ui::openwith::list_text(&input).into_bytes(),
        user_abi::OPENWITH_ICON => match crate::ui::openwith::icon_fimg(&input) {
            Some(bytes) => bytes,
            None => return ERR_NOT_FOUND,
        },
        user_abi::OPENWITH_PROGRAM_ICON => {
            let Some((size, path)) = input.split_once('\t') else {
                return ERR_BAD_PATH;
            };
            let Some(size) = size.parse::<u32>().ok().filter(|size| (8..=256).contains(size)) else {
                return ERR_UNSUPPORTED;
            };
            match crate::ui::appicon::program_pixels(path, size) {
                Some(pixels) => pixels,
                None => return ERR_NOT_FOUND,
            }
        }
        user_abi::OPENWITH_REMEMBER => {
            let Some((ext, command)) = input.split_once('\t') else {
                return ERR_BAD_PATH;
            };
            return match crate::ui::prefs::store_open_with(ext.trim(), command.trim()) {
                Ok(()) => {
                    crate::kprintln!("  openwith    : .{} files open with '{}'", ext.trim(), command.trim());
                    0
                }
                Err(_) => ERR_PERMISSION,
            };
        }
        _ => return ERR_UNSUPPORTED,
    };
    let count = output.len().min(len);
    if count > 0 {
        // SAFETY: диапазон проверен по таблицам программы на запись.
        unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, count) }.copy_from_slice(&output[..count]);
    }
    output.len() as i64
}

/// `SYS_KERNEL_COMMAND`: исполнить команду оболочки ядра и отдать вывод.
/// Сетевые инструменты, безвредные для всех (23.12): `ping АДРЕС [1]`,
/// `resolve ИМЯ`, `tcp`, `arp`.
fn is_net_tool(command: &str) -> bool {
    matches!(command.split_whitespace().collect::<alloc::vec::Vec<_>>().as_slice(), ["ping", _] | ["ping", _, "1"] | ["resolve", _] | ["tcp"] | ["arp"])
}

fn kernel_command(line: usize, len: usize, out: usize) -> i64 {
    if len > 512 || !space::user_can(line, len, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }
    if !space::user_can(out, user_abi::KERNEL_COMMAND_OUT, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: диапазон проверен по таблицам программы на чтение.
    let bytes = unsafe { core::slice::from_raw_parts(line as *const u8, len) };
    let Ok(text) = core::str::from_utf8(bytes) else {
        return ERR_BAD_PATH;
    };
    // Только root — кроме безвредного «version» (20.11): версию системы
    // показывают «Сведения о системе» и обычному пользователю.
    // П3 (20.11): ещё «открой окно стола» (`ui open …` — «Администрирование»
    // открывает страницы «Параметров») и три читающие команды видеокарты
    // без аргументов (страница «Видеокарта и драйверы»).
    // 24.11: `ui deskicons …` — the desktop icons dialog (`/bin/deskicons`)
    // changes only which system icons the desktop shows.
    // 25.11: `netcfg` without arguments — «Сетевые подключения» shows the
    // adapter to everyone; changing it stays root's.
    // 21.12: `elevate` - the helper of «Программы и компоненты» as root,
    // always asked on the screen first (`ui::uac`), root too.
    let elevated = crate::ui::uac::is_elevate(text)
        && match crate::ui::uac::gate(crate::sched::current().as_u32(), text.trim()) {
            crate::ui::uac::Verdict::Run => true,
            crate::ui::uac::Verdict::Wait => return ERR_AGAIN,
            crate::ui::uac::Verdict::Refused => return ERR_PERMISSION,
        };
    let open_window = elevated
        || text.trim().starts_with("ui open ")
        || text.trim().starts_with("ui deskicons")
        // 21.12: the pins of the session's desktop («Программы и компоненты»).
        || matches!(text.trim(), "ui pins")
        || text.trim().starts_with("ui unpin ")
        || crate::net::adapter::is_read_only(text);
    // 21.12, the DDK: `devmode on` and `consent` are the person's to say, for
    // root too (a program does not switch the mode on for itself); the mode
    // opens `dmesg` and `ping` to a session that is not root.
    // 21.12: `ui components accept <id>` - the licence of a non-free
    // component (Broadcom wl) is the person's to accept, as `devmode on`.
    // 21.12, «Управление дисками»: смотреть может каждый, менять — только
    // с согласия человека за экраном (окно UAC, root тоже: программа не
    // переразмечает диск сама).
    let disk_view = crate::diskmgr::is_read_only(text);
    // 23.12, «Сетевые инструменты» и «Сетевой фильтр»: один эхо-запрос, имя
    // через DNS, таблицы соединений и правила фильтра смотрит каждый (как
    // ping и netstat в Windows); правка фильтра — только после окна UAC.
    let net_view = crate::net::filter::is_read_only(text) || is_net_tool(text);
    if crate::devmode::needs_consent(text)
        || crate::ui::netcomp::needs_consent(text)
        || crate::diskmgr::is_change(text)
        || crate::net::filter::is_change(text)
    {
        match crate::ui::uac::gate(crate::sched::current().as_u32(), text.trim()) {
            crate::ui::uac::Verdict::Run => {}
            crate::ui::uac::Verdict::Wait => return ERR_AGAIN,
            crate::ui::uac::Verdict::Refused => return ERR_PERMISSION,
        }
    } else if !super::credentials().is_root() && !open_window && !disk_view && !net_view && !crate::devmode::opens(text) && !matches!(text.trim(), "version" | "gpu" | "nvk" | "outputs" | "hwprofile") {
        // 04.12: a change of the network adapter is asked of the person at the
        // desktop (`ui::uac`); everything else stays root's.
        if !crate::net::adapter::is_change(text) {
            return ERR_PERMISSION;
        }
        match crate::ui::uac::gate(crate::sched::current().as_u32(), text.trim()) {
            crate::ui::uac::Verdict::Run => {}
            crate::ui::uac::Verdict::Wait => return ERR_AGAIN,
            crate::ui::uac::Verdict::Refused => return ERR_PERMISSION,
        }
    }
    let text = alloc::string::String::from(text);
    let Some(output) = crate::shell::run_captured(&text) else {
        return ERR_AGAIN;
    };
    let count = output.len().min(user_abi::KERNEL_COMMAND_OUT);
    // SAFETY: диапазон проверен по таблицам программы на запись.
    unsafe { core::slice::from_raw_parts_mut(out as *mut u8, count) }
        .copy_from_slice(&output.as_bytes()[..count]);
    count as i64
}

fn random(ptr: usize, len: usize) -> i64 {
    if len == 0 {
        return 0;
    }
    if !space::user_can(ptr, len, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: диапазон проверен по таблицам программы на запись.
    let out = unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len) };
    crate::random::fill(out);
    len as i64
}

pub(super) fn net_errno(err: NetError) -> i64 {
    match err {
        NetError::NoDevice | NetError::NoAddress | NetError::NoRoute => ERR_NO_NETWORK,
        // «Адрес получателя ещё выясняется» и «в очереди пусто» для программы —
        // одно и то же указание: подождать и спросить снова.
        NetError::Pending => ERR_AGAIN,
        NetError::Timeout => ERR_AGAIN,
        NetError::BadName => ERR_BAD_PATH,
        NetError::NoSuchName => ERR_NOT_FOUND,
        NetError::Device(_) => ERR_IO,
        NetError::Stream(err) => match err {
            crate::net::stream::StreamError::TooMany => ERR_TOO_MANY_FILES,
            crate::net::stream::StreamError::BadStream => ERR_BAD_SOCKET,
            crate::net::stream::StreamError::PortTaken(_) => ERR_EXISTS,
            // «Ещё не установлено», «буфер полон» и «нечего принимать» — это
            // всё «спросите позже», и программа поступает с ними одинаково.
            crate::net::stream::StreamError::NotConnected
            | crate::net::stream::StreamError::WouldBlock => ERR_AGAIN,
            crate::net::stream::StreamError::Reset => ERR_IO,
            crate::net::stream::StreamError::NotListening
            | crate::net::stream::StreamError::Closed => ERR_UNSUPPORTED,
        },
        NetError::Socket(err) => match err {
            crate::net::socket::SocketError::TooMany => ERR_TOO_MANY_FILES,
            crate::net::socket::SocketError::BadSocket => ERR_BAD_SOCKET,
            crate::net::socket::SocketError::PortTaken(_) => ERR_EXISTS,
            crate::net::socket::SocketError::NoPort => ERR_TOO_MANY_FILES,
            crate::net::socket::SocketError::NotBound
            | crate::net::socket::SocketError::NoPeer
            | crate::net::socket::SocketError::TooLong(_) => ERR_BAD_ADDRESS,
        },
    }
}

/// `mmap(len)` — попросить у ядра `len` байт безымянной памяти.
///
/// Возвращает адрес, а не ноль с адресом где-то ещё: адрес и есть результат.
/// Он заведомо положителен как число со знаком — окно программы начинается с
/// 512 ГиБ, — так что отличить его от кода ошибки можно по знаку, как и во всех
/// остальных вызовах договора.
///
/// Проверять `len` по таблицам здесь нечего: это длина, а не указатель. Всё,
/// что можно сказать неверно, скажет [`super::Program::mmap`]. `hint` —
/// подсказка адреса ([`user_abi::SYS_MMAP`]), ноль — «где угодно».
fn mmap(len: usize, flags: usize, hint: usize) -> i64 {
    match super::with_current(|program| program.mmap_hinted(len, flags, hint)) {
        Some(Ok(addr)) => addr as i64,
        Some(Err(err)) => mmap_errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `mmap_file(fd, offset, len)` — отобразить кусок файла в память программы.
///
/// Три аргумента, и это ровно столько, сколько есть регистров, — потому вызов и
/// отдельный, а не флаг к [`mmap`]. Файл, смещение и длина суть разные вещи, и
/// уложить их в один вызов с безымянной памятью можно было бы только через
/// структуру в памяти программы, то есть добавив к отображению файла ещё одну
/// проверку указателя.
///
/// Ни одной страницы этот вызов не выделяет: он заводит область и возвращает
/// адрес. Читать файл начнёт обработчик отказа, когда программа туда посмотрит.
fn mmap_file(fd: usize, offset: usize, len: usize) -> i64 {
    match super::with_current(|program| program.mmap_file(fd, offset as u64, len)) {
        Some(Ok(addr)) => addr as i64,
        Some(Err(err)) => mmap_errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `munmap(addr, len)` — вернуть системе то, что выдал [`mmap`], целиком или
/// кусками (фаза 56).
fn munmap(addr: usize, len: usize) -> i64 {
    match super::with_current_shared(|program, shared| program.munmap(addr, len, shared)) {
        Some(Ok(())) => 0,
        Some(Err(err)) => mmap_errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `mprotect(addr, len, prot)` — поменять права страниц своей безымянной
/// памяти (фаза 56, [`user_abi::SYS_MPROTECT`]).
fn mprotect(addr: usize, len: usize, prot: usize) -> i64 {
    match super::with_current_shared(|program, shared| program.mprotect(addr, len, prot, shared)) {
        Some(Ok(())) => 0,
        Some(Err(err)) => mmap_errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// Почему память не выдана — в терминах договора.
///
/// «Машина полна» и «тебе столько не полагается» — разные ответы намеренно, и
/// разница эта нужна не журналу, а программе: на первый ответ разумно
/// подождать или сдаться, на второй — попросить меньше. Один код на оба
/// заставил бы её гадать.
pub(crate) fn mmap_errno(err: super::MmapError) -> i64 {
    match err {
        super::MmapError::BadRequest | super::MmapError::Unmapped => ERR_BAD_ADDRESS,
        super::MmapError::Exists => user_abi::ERR_EXISTS,
        super::MmapError::Limit => ERR_LIMIT,
        super::MmapError::NoMemory => ERR_NO_SPACE,
        // Отказ дескриптора переводится общим переводчиком: «нет такого
        // дескриптора» и «за ним не файл» программа уже умеет читать, и
        // придумывать для отображения второй словарь тех же самых причин
        // значило бы завести два ответа на один вопрос.
        super::MmapError::BadFile(err) => errno(err),
        // Страница на запись и исполнение сразу — не «бессмысленная просьба», а
        // запрет системы, и программа должна отличать одно от другого.
        super::MmapError::WriteExecute => user_abi::ERR_PERMISSION,
    }
}

// ---------------------------------------------------------------------------
// Фаза 44: вызовы, на которые можно положить libc
// ---------------------------------------------------------------------------

/// `dup(fd, куда) -> новый дескриптор`.
///
/// Вся работа — в таблице дескрипторов: там же сказано, почему копии делят
/// позицию и почему занять ноль, единицу или двойку нельзя.
fn dup(fd: usize, to: usize) -> i64 {
    // 21.12: `dup2(1, 2)` of a native program - its stderr follows its stdout
    // (into the pipe of whoever launched it), as in Unix. Other standard
    // streams of a native program are not places of the table (see the
    // contract of `SYS_DUP`).
    if fd == FD_STDOUT && to == FD_STDERR {
        return match super::with_current(|program| program.stderr_to_stdout = true) {
            Some(()) => FD_STDERR as i64,
            None => ERR_NO_PROGRAM,
        };
    }
    match super::with_current(|program| program.files.dup(fd, to)) {
        Some(Ok(new_fd)) => new_fd as i64,
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `fstat(fd, out) -> 0`.
///
/// Отличается от [`stat`] тем, о чём спрашивает: тот разбирает путь, а этот
/// смотрит на уже открытое. Прав при этом не спрашивается вовсе — их спросили
/// при открытии, и файл, который программа держит, она вправе измерить.
fn fstat(fd: usize, out: usize) -> i64 {
    // Выравнивание — до всего остального, как и у `stat`: невыровненная запись
    // структуры отказывает на AArch64 и молча теряет скорость на x86-64.
    if out % align_of::<Stat>() != 0 {
        return ERR_BAD_ADDRESS;
    }
    if !space::user_can(out, size_of::<Stat>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }

    // Стандартные потоки в таблице не лежат (см. `isatty`): за ними терминал
    // или конец канала, выданный запускающим. Отвечаем и на них (фаза 60) —
    // по `fstat` libc узнаёт, открыт ли дескриптор вообще.
    let standard = super::with_current(|program| match program.files.std_target(fd) {
        Some(FD_STDIN) => Some(program.stdin.is_some()),
        Some(FD_STDOUT) => Some(program.stdout.is_some()),
        Some(_) => Some(false),
        None => None,
    });
    let info = match super::with_current(|program| program.files.describe(fd)) {
        Some(Ok(info)) => info,
        Some(Err(err)) => match standard.flatten() {
            Some(piped) => {
                let kind = if piped { KIND_PIPE } else { KIND_TERMINAL };
                let value = Stat { size: 0, mode: 0, uid: 0, gid: 0, kind };
                // SAFETY: адрес проверен на выравнивание и на то, что структура
                // целиком лежит в страницах, доступных программе на запись.
                unsafe { core::ptr::write(out as *mut Stat, value) };
                return 0;
            }
            None => return errno(err),
        },
        None => return ERR_NO_PROGRAM,
    };

    let value = Stat {
        size: info.size,
        mode: u32::from(info.mode),
        uid: info.uid,
        gid: info.gid,
        kind: match info.kind {
            files::FdKind::File => KIND_FILE,
            files::FdKind::Directory => KIND_DIRECTORY,
            files::FdKind::Pipe => KIND_PIPE,
            files::FdKind::Socket => user_abi::KIND_SOCKET,
            files::FdKind::Object => KIND_PIPE,
        },
    };
    // SAFETY: адрес проверен на выравнивание и на то, что структура целиком
    // лежит в страницах, доступных программе на запись.
    unsafe { core::ptr::write(out as *mut Stat, value) };
    0
}

/// `isatty(fd) -> 1 | 0`.
///
/// # Почему таблицы дескрипторов здесь мало
///
/// Потому что стандартные потоки в ней не лежат: за ними либо терминал, либо
/// конец канала, выданный запускающим. Всё, что лежит **в** таблице, программа
/// открыла сама — файл, каталог или канал, — и терминалом не является ни одно
/// из них. Поэтому вопрос разделён надвое: про потоки спрашиваем программу, про
/// остальное — таблицу, и только ради того, чтобы отличить «не терминал» от
/// «такого дескриптора нет».
fn isatty(fd: usize) -> i64 {
    let Some(fd) = standard(fd).or_else(|| (fd >= 3).then_some(fd)) else {
        // Номер 0–2 программы Linux, занятый не потоком (фаза 71d).
        return match super::with_current(|program| program.files.describe(fd)) {
            Some(Ok(_)) => 0,
            Some(Err(err)) => errno(err),
            None => ERR_NO_PROGRAM,
        };
    };
    if fd == FD_STDIN {
        return match super::with_current(|program| program.stdin.is_some()) {
            Some(true) => 0,
            Some(false) => 1,
            None => ERR_NO_PROGRAM,
        };
    }
    if fd == FD_STDOUT || fd == FD_STDERR {
        // Диагностика уходит в журнал системы, а он для программы — то же
        // устройство, что консоль: увести в канал можно только вывод.
        return match super::with_current(|program| program.stdout.is_some()) {
            Some(true) if fd == FD_STDOUT => 0,
            Some(_) => 1,
            None => ERR_NO_PROGRAM,
        };
    }
    match super::with_current(|program| program.files.describe(fd)) {
        Some(Ok(_)) => 0,
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `clock(какие часы, out) -> 0`.
fn clock(kind: usize, out: usize) -> i64 {
    /// Наносекунд в секунде.
    const NANOS: u64 = 1_000_000_000;

    if out % align_of::<Timespec>() != 0 {
        return ERR_BAD_ADDRESS;
    }
    if !space::user_can(out, size_of::<Timespec>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }

    let value = match kind {
        CLOCK_MONOTONIC => {
            let ns = time::uptime_ns();
            Timespec { seconds: ns / NANOS, nanos: (ns % NANOS) as u32, _reserved: 0 }
        }
        CLOCK_REALTIME => match time::realtime_ns() {
            // Время суток от прошивки плюс прошедшее по монотонному счётчику —
            // тем же счётом, что у vDSO программ Linux (01.11.2026): до этого
            // секунды и доли брались из разных мест, и ответы vDSO и вызова
            // расходились бы на доли секунды.
            Some(ns) => Timespec { seconds: ns / NANOS, nanos: (ns % NANOS) as u32, _reserved: 0 },
            // Ноль означает «времени суток система не знает» — тот же ответ,
            // что у `SYS_TIME`. Долей к нему не приписывается: у показания,
            // которого нет, нет и долей. Но ноль застывший, а часы
            // обязаны идти (05.11) — ниже.
            // Времени суток система не знает (телефон: часы PMIC ещё не
            // читаются) — часы всё равно обязаны **идти**: от загрузки, как
            // от эпохи. Застывший ноль 05.11 вешал телефон: NetSurf строит по
            // `gettimeofday` своё расписание, срок не наступал никогда, и он
            // крутил цикл ожидания, не отдавая процессор и не рисуя страницу.
            None => {
                let ns = time::uptime_ns();
                Timespec { seconds: ns / NANOS, nanos: (ns % NANOS) as u32, _reserved: 0 }
            }
        },
        // Неизвестные часы — отказ, а не «возьмём монотонные»: программа,
        // спросившая не то, получила бы не тот ответ и не узнала бы об этом.
        _ => return ERR_UNSUPPORTED,
    };

    // SAFETY: адрес проверен на выравнивание и на запись.
    unsafe { core::ptr::write(out as *mut Timespec, value) };
    0
}


/// `SYS_MODEM` (06.11.2026): звонилка. Номер — не длиннее 32 знаков.
fn modem(op: usize, ptr: usize, len: usize) -> i64 {
    #[cfg(target_arch = "aarch64")]
    {
        use crate::arch::mtk_ccci as ccci;
        match op {
            user_abi::MODEM_STATUS => {
                let (state, number) = ccci::call_state();
                let n = number.len().min(len).min(32);
                if n > 0 {
                    if !space::user_can(ptr, n, PageFlags::WRITE) {
                        return ERR_BAD_ADDRESS;
                    }
                    // SAFETY: диапазон проверен на запись.
                    unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, n) }
                        .copy_from_slice(&number.as_bytes()[..n]);
                }
                i64::from(state) | ((n as i64) << 8)
            }
            user_abi::MODEM_DIAL => {
                if len == 0 || len > 32 || !space::user_can(ptr, len, PageFlags::READ) {
                    return ERR_BAD_ADDRESS;
                }
                // SAFETY: диапазон проверен на чтение.
                let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
                let Ok(number) = core::str::from_utf8(bytes) else { return ERR_BAD_PATH };
                match ccci::dial(number) {
                    Ok(()) => 0,
                    Err(_) => user_abi::ERR_UNSUPPORTED,
                }
            }
            user_abi::MODEM_ANSWER | user_abi::MODEM_HANGUP => {
                match ccci::answer_or_hangup(op == user_abi::MODEM_ANSWER) {
                    Ok(()) => 0,
                    Err(_) => user_abi::ERR_UNSUPPORTED,
                }
            }
            _ => ERR_BAD_ADDRESS,
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let _ = (op, ptr, len);
        user_abi::ERR_UNSUPPORTED
    }
}

/// `setclock(Timespec, источник, длина) -> 0` (05.11.2026): перевести часы.
///
/// Просит служба `dhcp`, получив ответ SNTP. Только root: часы общие, и по
/// ним проверяются сертификаты. Решение «переводить ли» — у службы; здесь
/// только границы, за которыми ответ сервера заведомо сломан.
fn setclock(at: usize, source: usize, len: usize) -> i64 {
    /// 2200 год: дальше — не время, а мусор в поле ответа.
    const LATEST: u64 = 7_258_118_400;

    if !super::credentials().is_root() {
        return ERR_PERMISSION;
    }
    if at % align_of::<Timespec>() != 0
        || !space::user_can(at, size_of::<Timespec>(), PageFlags::READ)
    {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: адрес проверен на выравнивание и на чтение.
    let value = unsafe { core::ptr::read(at as *const Timespec) };
    if value.nanos >= 1_000_000_000 {
        return ERR_BAD_ADDRESS;
    }
    if value.seconds < user_abi::SETCLOCK_EARLIEST || value.seconds > LATEST {
        return user_abi::ERR_LIMIT;
    }
    if len > user_abi::SETCLOCK_SOURCE_MAX {
        return ERR_BAD_ADDRESS;
    }
    let mut buffer = [0u8; MAX_PATH];
    let name = if len == 0 {
        "an unnamed source"
    } else {
        match copy_path(source, len, &mut buffer) {
            Ok(name) => name,
            Err(err) => return err,
        }
    };
    time::set_wall_clock(value.seconds, value.nanos, name);
    0
}

/// `nanosleep(секунды, наносекунды) -> 0`.
fn nanosleep(seconds: u64, nanos: u64) -> i64 {
    // Поле больше миллиарда — ошибка в счёте у просящего, а не повод проспать
    // лишний день: такого `timespec` не бывает нигде.
    if nanos >= 1_000_000_000 {
        return ERR_BAD_ADDRESS;
    }
    // Округление **вверх**, и здесь оно двойное: наносекунды до миллисекунд
    // здесь, миллисекунды до тика — в планировщике. Оба раза вверх, потому что
    // вернуться раньше срока значит нарушить единственное, что вызов обещает, а
    // поймать такое в программе, ждавшей готовности устройства, почти нельзя.
    let Some(ms) = seconds
        .checked_mul(1000)
        .and_then(|whole| whole.checked_add(nanos.div_ceil(1_000_000)))
    else {
        return ERR_BAD_ADDRESS;
    };
    // Тик запаса, и он обязателен. Округление вверх в тиках — ещё не гарантия
    // длительности: планировщик будит спящего на **границе** тика, а отсчёт
    // начинается там, где просьба застала таймер. Пришедшая сразу после тика
    // теряет почти целый тик — тридцать миллисекунд оборачиваются двадцатью
    // восемью, что прогон и поймал.
    //
    // Договор обещает «не меньше запрошенного», а не «примерно столько», и
    // платит за это единственным тиком: спящий просыпается позже на десять
    // миллисекунд, зато никогда — раньше срока.
    // hw-log15: `Sleep(1)` of Wine lasted 2-3 ms that way. Short sleeps
    // (up to 20 ms) end at their deadline in nanoseconds (hrsleep one-shot
    // timer), still never before it; `hrsleep off` - the tick way.
    if seconds == 0 && nanos == 0 {
        // `nanosleep(0)`: give the CPU to whoever waits for it, as Linux.
        sched::yield_now();
        return 0;
    }
    if ms <= 20 && sched::hrsleep::enabled() {
        let deadline = crate::time::uptime_ns() + seconds * 1_000_000_000 + nanos;
        while crate::time::uptime_ns() < deadline {
            sched::hrsleep::sleep_until_ns(deadline, 0, 0, || false);
            if !sched::hrsleep::enabled() {
                break;
            }
        }
        if crate::time::uptime_ns() >= deadline {
            return 0;
        }
    }
    let tick_ms = 1000 / u64::from(crate::irq::TIMER_HZ);
    sched::sleep_ms(ms.saturating_add(tick_ms));
    0
}

/// `times(out) -> 0`.
fn times(out: usize) -> i64 {
    if out % align_of::<Times>() != 0 {
        return ERR_BAD_ADDRESS;
    }
    if !space::user_can(out, size_of::<Times>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }

    let Some(cpu_ms) = sched::cpu_ms(sched::current()) else {
        return ERR_NO_TASK;
    };
    let value = Times { cpu_ms, uptime_ms: time::uptime_ms() };
    // SAFETY: адрес проверен на выравнивание и на запись.
    unsafe { core::ptr::write(out as *mut Times, value) };
    0
}

/// Окно, которым программа вправе распоряжаться, — только её собственное.
///
/// Номер окна — номер задачи и номер окна у неё ([`user_abi::window_id`]), и
/// назвать чужое программа не может: свой она узнала из [`WindowSpec`], а
/// чужого ей не даёт ни один вызов. Проверка всё равно стоит здесь: договор
/// обязан отвечать отказом на бессмыслицу, а не трогать чужое окно, если номер
/// однажды окажется угадываемым. Ответ — номер окна у задачи.
fn own_window(id: i64) -> Result<u32, i64> {
    let task = (id as u64 & 0xffff_ffff) as u32;
    let slot = (id as u64 >> 32) as u32;
    if id < 0 || task != sched::current().as_u32() || slot >= user_abi::MAX_WINDOWS {
        return Err(user_abi::ERR_NOT_FOUND);
    }
    Ok(slot)
}

/// Номер окна **другой** программы (20.11, владелец окна выбора файла):
/// `(задача, место)`. Чужое окно можно назвать владельцем, только если
/// программа запущена тем же пользователем — иначе любая программа могла бы
/// «заблокировать» окно чужого сеанса своим модальным.
fn foreign_window(id: i64) -> Result<(u32, u32), i64> {
    let task = (id as u64 & 0xffff_ffff) as u32;
    let slot = (id as u64 >> 32) as u32;
    if id <= 0 || slot >= user_abi::MAX_WINDOWS {
        return Err(user_abi::ERR_NOT_FOUND);
    }
    let mine = super::credentials().uid;
    match super::uid_of_task(task) {
        Some(uid) if uid == mine || mine == 0 => Ok((task, slot)),
        Some(_) => Err(user_abi::ERR_PERMISSION),
        None => Err(user_abi::ERR_NOT_FOUND),
    }
}

/// Чем ответить программе, которой не дали окна.
fn window_errno(err: super::WindowError) -> i64 {
    use crate::ui::WindowError as Desk;
    match err {
        super::WindowError::BadSize | super::WindowError::TooMany => ERR_LIMIT,
        super::WindowError::NoProgram => ERR_NO_PROGRAM,
        super::WindowError::Memory(err) => mmap_errno(err),
        // «Стол сейчас занят» — единственный отказ, после которого стоит
        // попробовать ещё раз, и отвечает он тем же кодом, что и всюду в
        // договоре, где ответ временный.
        super::WindowError::Desktop(Desk::Busy) => user_abi::ERR_AGAIN,
        super::WindowError::Desktop(Desk::NoDesktop) => ERR_UNSUPPORTED,
        super::WindowError::Desktop(Desk::Exists) => user_abi::ERR_EXISTS,
        super::WindowError::Desktop(Desk::NoWindow) => user_abi::ERR_NOT_FOUND,
        super::WindowError::Desktop(Desk::NoMemory) => user_abi::ERR_NO_SPACE,
    }
}

/// `winopen(ptr на WindowSpec) -> 0`.
///
/// Структура и читается, и пишется: программа называет размер и заголовок, ядро
/// дописывает адрес поверхности и номер окна. Поэтому проверка прав — на
/// запись, а не на чтение: страница, доступная только на чтение, сделала бы
/// ответ невозможным уже после того, как окно заведено.
///
/// `flags` (27.11): `WIN_STYLE_*` applied before the window is first shown
/// (zero - none; older programs pass zero), the same as [`winstyle`] right
/// after - but without a frame in the middle of the screen first.
fn winopen(ptr: usize, flags: usize) -> i64 {
    if flags == 0 {
        return open_spec(ptr, None);
    }
    let known = user_abi::WIN_STYLE_RESIZABLE | user_abi::WIN_STYLE_DIALOG | user_abi::WIN_STYLE_AT_START | user_abi::WIN_STYLE_FULLSCREEN | user_abi::WIN_STYLE_TRANSIENT | user_abi::WIN_STYLE_RAW_KEYS | user_abi::WIN_STYLE_GRAB_KEYS | user_abi::WIN_STYLE_OWN_TITLE;
    if flags & !(known as usize) != 0 {
        return ERR_UNSUPPORTED;
    }
    crate::ui::set_open_style(sched::current().as_u32(), Some(flags as u32));
    let answer = open_spec(ptr, None);
    crate::ui::set_open_style(0, None);
    answer
}

/// `winpopup(ptr на WindowSpec, owner, (x << 32) | y) -> 0` (фаза 62e).
/// Заявка та же, что у [`winopen`]; точка — от угла содержимого владельца и со
/// знаком: меню, раскрытое вверх, стоит выше формы.
fn winpopup(ptr: usize, owner: i64, point: usize) -> i64 {
    let owner = match own_window(owner) {
        Ok(owner) => owner,
        Err(err) => return err,
    };
    open_spec(ptr, Some((owner, signed_point(point))))
}

/// `winplace(id, (x << 32) | y) -> 0` (фаза 62e).
fn winplace(id: i64, point: usize) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    match super::place_window(slot, signed_point(point)) {
        Ok(()) => 0,
        Err(err) => window_errno(err),
    }
}

/// Две координаты со знаком, упакованные по 32 бита: `(x << 32) | y`.
fn signed_point(point: usize) -> (i32, i32) {
    let point = point as u64;
    ((point >> 32) as u32 as i32, point as u32 as i32)
}

/// Окно по заявке программы: обычное или всплывающее (`popup`).
fn open_spec(ptr: usize, popup: Option<(u32, (i32, i32))>) -> i64 {
    // Своё окно — второе проверяемое право. Пакет, не попросивший `windows`,
    // окна не получает: окно на общем столе — это и клавиатура, и мышь, и
    // место, которое у кого-то отнимается.
    if !super::allow(Rights::WINDOWS) {
        return ERR_PERMISSION;
    }
    if ptr % align_of::<WindowSpec>() != 0 {
        return ERR_BAD_ADDRESS;
    }
    if !space::user_can(ptr, size_of::<WindowSpec>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: адрес проверен на выравнивание и на то, что структура целиком
    // лежит в страницах программы, доступных ей на запись.
    let mut spec = unsafe { core::ptr::read(ptr as *const WindowSpec) };

    let len = spec.title_len as usize;
    // Длиннее предела — отказ, а не обрезка: окно с урезанным именем человек
    // ищет по имени, которого у него нет. Так сказано и в договоре.
    if len == 0 || len > MAX_TITLE {
        return ERR_LIMIT;
    }
    let title_ptr = spec.title as usize;
    if !space::user_can(title_ptr, len, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: диапазон проверен по таблицам программы; строка только читается,
    // и ссылка на неё не переживает этот вызов.
    let bytes = unsafe { core::slice::from_raw_parts(title_ptr as *const u8, len) };
    let Ok(title) = core::str::from_utf8(bytes) else {
        return ERR_BAD_ADDRESS;
    };

    let marked = if popup.is_none() { beta_title(title) } else { None };
    let title = marked.as_deref().unwrap_or(title);
    match super::open_window(title, spec.width, spec.height, popup) {
        Ok((surface, slot)) => {
            spec.surface = surface as u64;
            spec.id = user_abi::window_id(sched::current().as_u32(), slot);
            // SAFETY: тот же адрес, проверенный на запись выше.
            unsafe { core::ptr::write(ptr as *mut WindowSpec, spec) };
            0
        }
        Err(err) => window_errno(err),
    }
}

/// `wincommit(id, (x << 32) | y, (w << 32) | h) -> 0`.
fn wincommit(id: i64, point: usize, size: usize) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    let (x, y) = ((point >> 32) as u32, (point & 0xffff_ffff) as u32);
    let (w, h) = ((size >> 32) as u32, (size & 0xffff_ffff) as u32);
    // Нулевая сторона означает «всё окно целиком» — так сказано в договоре.
    let area = if w == 0 || h == 0 {
        None
    } else {
        if x > i32::MAX as u32 || y > i32::MAX as u32 {
            return ERR_BAD_ADDRESS;
        }
        Some(Rect::new(x as i32, y as i32, w, h))
    };
    match super::commit_window(slot, area) {
        Ok(()) => 0,
        Err(err) => window_errno(err),
    }
}

/// `winevent(id, ptr на WinEvent) -> 1 | 0`.
///
/// Не ждёт: единица — событие записано, ноль — очередь пуста. Программа, которой
/// нечем заняться, спит сама и решает сама, сколько, — тот же довод, что у
/// [`user_abi::SYS_RECV`].
fn winevent(id: i64, out: usize) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    if out % align_of::<WinEvent>() != 0 {
        return ERR_BAD_ADDRESS;
    }
    if !space::user_can(out, size_of::<WinEvent>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let Some(event) = super::window_event(slot) else {
        return 0;
    };
    // SAFETY: адрес проверен на выравнивание и на запись.
    unsafe { core::ptr::write(out as *mut WinEvent, event) };
    1
}

/// `sysinfo(ptr на SysInfo) -> 0`.
///
/// Все числа снимаются **подряд, в одном вызове**, и это главное его свойство.
/// Монитор рисует картину состояния; картина, склеенная из десяти снимков,
/// взятых в разные мгновения, врёт тем убедительнее, чем быстрее меняется
/// система.
/// `tasks(ptr, len)`: задачи текстом, по строке на задачу — см. договор у
/// [`SYS_TASKS`].
fn tasks(ptr: usize, len: usize) -> i64 {
    if len == 0 {
        return 0;
    }
    if !space::user_can(ptr, len, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: как у `mounts`: диапазон проверен по таблицам программы.
    let out = unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len) };
    let mut written = 0usize;
    for task in sched::snapshot() {
        // Снимок берётся до того, как спрашивать таблицу программ: у неё свой
        // замок, и брать его под замком планировщика нельзя.
        // 25.11: nice and policy at the end (Task Manager «Приоритет»).
        let nice = sched::prio::nice_of(task.slot);
        let (policy, _) = sched::prio::policy_of(task.slot);
        let line = match super::program_facts(task.slot) {
            Some((path, uid)) => {
                let kind = if task.daemon { "service" } else { "program" };
                let name = path.rsplit('/').next().unwrap_or(task.name);
                let pages = super::program_pages(task.slot).unwrap_or(0);
                alloc::format!(
                    "{}\t{name}\t{}\t{}\t{kind}\t{uid}\t{path}\t{}\t{pages}\t{}\t{}\t{nice}\t{policy}\n",
                    task.id.as_u32(),
                    task.state,
                    task.cpu_ms,
                    task.switches,
                    task.disk_bytes,
                    task.net_bytes
                )
            }
            // У задачи ядра своих страниц нет: стек и куча — ядерные.
            None => alloc::format!(
                "{}\t{}\t{}\t{}\tkernel\t-\t\t{}\t-\t{}\t{}\t{nice}\t{policy}\n",
                task.id.as_u32(),
                task.name,
                task.state,
                task.cpu_ms,
                task.switches,
                task.disk_bytes,
                task.net_bytes
            ),
        };
        let bytes = line.as_bytes();
        if written + bytes.len() > len {
            break;
        }
        out[written..written + bytes.len()].copy_from_slice(bytes);
        written += bytes.len();
    }
    written as i64
}

/// `priority(op, task, value)`: see [`user_abi::SYS_PRIORITY`].
fn priority(op: usize, task: usize, value: usize) -> i64 {
    use crate::sched::prio::{self, PrioError};
    let Ok(task) = u32::try_from(task) else {
        return user_abi::ERR_NOT_FOUND;
    };
    let answer = |err: PrioError| match err {
        PrioError::NotFound => user_abi::ERR_NOT_FOUND,
        PrioError::Permission | PrioError::Access => user_abi::ERR_PERMISSION,
        PrioError::Invalid => ERR_BAD_ADDRESS,
    };
    let Some(slot) = prio::slot_of_task(task) else {
        return user_abi::ERR_NOT_FOUND;
    };
    let nice = value as i32;
    match op {
        user_abi::PRIO_GET => {
            let (policy, _) = prio::policy_of(slot);
            i64::from(policy << 8) | i64::from(prio::nice_of(slot) - user_abi::NICE_MIN)
        }
        user_abi::PRIO_SET_PROCESS | user_abi::PRIO_SET_THREAD => {
            if super::program_facts(slot).is_none() {
                return user_abi::ERR_UNSUPPORTED;
            }
            let result = if op == user_abi::PRIO_SET_PROCESS {
                prio::set_process_nice_checked(task, nice).map(|_| ())
            } else {
                prio::may_set_nice(slot, nice).map(|()| prio::set_nice(slot, nice))
            };
            match result {
                Ok(()) => {
                    crate::kprintln!("  prio        : #{} nice {nice} ({})", crate::sched::slot_task_id(slot).unwrap_or(0), if op == user_abi::PRIO_SET_PROCESS { "process" } else { "thread" });
                    0
                }
                Err(err) => answer(err),
            }
        }
        _ => user_abi::ERR_UNSUPPORTED,
    }
}

/// `devices(ptr, len, 0)`: перепись устройств текстом; `devices(0, 0,
/// (срок << 32) | поколение)` — ждать её изменения. См. договор у
/// [`SYS_DEVICES`].
fn devices(ptr: usize, len: usize, wait: usize) -> i64 {
    if wait != 0 {
        let seen = wait as u32;
        // Не дольше минуты: снять программу, спящую здесь, можно только
        // по сроку (03.12).
        let ms = ((wait as u64) >> 32).clamp(1, 60_000);
        if super::kill_pending() {
            return i64::from(crate::devices::generation());
        }
        return i64::from(crate::devices::wait_changed(seen, ms));
    }
    if len == 0 {
        return 0;
    }
    if !space::user_can(ptr, len, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // Перепись собирается до того, как тронута память программы: обход шины и
    // сводки драйверов берут свои замки, а копирование — нет.
    let report = crate::devices::report();
    // SAFETY: как у `mounts`: диапазон проверен по таблицам программы.
    let out = unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len) };
    let mut written = 0usize;
    for line in report.split_inclusive('\n') {
        let bytes = line.as_bytes();
        if written + bytes.len() > len {
            break;
        }
        out[written..written + bytes.len()].copy_from_slice(bytes);
        written += bytes.len();
    }
    written as i64
}

/// Ответ драйверу-программе числом договора.
fn driver_error(err: super::driver::DriverError) -> i64 {
    use super::driver::DriverError;
    match err {
        DriverError::NotFound => user_abi::ERR_NOT_FOUND,
        DriverError::Taken => user_abi::ERR_EXISTS,
        DriverError::Limit => user_abi::ERR_LIMIT,
        DriverError::NoInterrupts => user_abi::ERR_UNSUPPORTED,
        DriverError::BadHandle => user_abi::ERR_BAD_FD,
        DriverError::NoMemory => user_abi::ERR_NO_SPACE,
        DriverError::Invalid => user_abi::ERR_UNSUPPORTED,
        DriverError::Refused => user_abi::ERR_PERMISSION,
    }
}

/// `device_config(номер, смещение | ширина | запись, значение)`: см.
/// [`user_abi::SYS_DEVICE_CONFIG`].
fn device_config(handle: usize, arg: usize, value: usize) -> i64 {
    if !super::allow(Rights::DEVICES) {
        return user_abi::ERR_PERMISSION;
    }
    match super::with_current(|program| program.device_config(handle, arg, value as u32)) {
        Some(Ok(word)) => i64::from(word),
        Some(Err(err)) => driver_error(err),
        None => user_abi::ERR_NO_PROGRAM,
    }
}

/// `device_port(номер, порт | ширина | запись, значение)`: см.
/// [`user_abi::SYS_DEVICE_PORT`] (13.12).
fn device_port(handle: usize, arg: usize, value: usize) -> i64 {
    if !super::allow(Rights::DEVICES) {
        return user_abi::ERR_PERMISSION;
    }
    match super::with_current(|program| program.device_port(handle, arg, value as u32)) {
        Some(Ok(word)) => i64::from(word),
        Some(Err(err)) => driver_error(err),
        None => user_abi::ERR_NO_PROGRAM,
    }
}

/// `netdev(действие, номер устройства, физический адрес кольца)`: см.
/// [`user_abi::SYS_NETDEV`]. Только root.
fn netdev(op: usize, handle: usize, ring_phys: usize) -> i64 {
    if !super::allow(Rights::DEVICES) || super::credentials().uid != 0 {
        return user_abi::ERR_PERMISSION;
    }
    match op {
        user_abi::NETDEV_REGISTER => match super::with_current(|program| program.netdev_register(handle, ring_phys as u64)) {
            Some(Ok(name)) => {
                crate::kprintln!("  ldhost      : {name} is a network interface now (ring of the program)");
                // The card is named by the driver now - the census moved.
                crate::devices::changed();
                0
            }
            Some(Err(err)) => driver_error(err),
            None => user_abi::ERR_NO_PROGRAM,
        },
        user_abi::NETDEV_UNREGISTER => match super::with_current(|program| program.netdev_slot(handle)) {
            Some(Some(slot)) => {
                crate::net::ldhost::detach(slot);
                crate::wifi::ldhost::detach(slot);
                crate::block::ldhost::detach(slot);
                crate::block::ldhost::settle_later();
                0
            }
            Some(None) => user_abi::ERR_BAD_FD,
            None => user_abi::ERR_NO_PROGRAM,
        },
        user_abi::NETDEV_DOORBELL => {
            crate::net::ldhost::doorbell();
            crate::wifi::ldhost::doorbell();
            // 22.12: a card came or went in a reader of the driver host.
            crate::block::ldhost::doorbell();
            0
        }
        // 22.12: the block ring `LDB1` of a card reader (`block::ldhost`).
        user_abi::NETDEV_BLOCK_REGISTER => match super::with_current(|program| program.netdev_block_register(handle, ring_phys as u64)) {
            Some(Ok(name)) => {
                // The reader is named by its driver now - the census moved.
                crate::devices::changed();
                crate::kprintln!("  ldhost      : {name} is a card reader now (block ring of the program)");
                // Outside the program's lock: a card that is in already is
                // queued for mounting, which runs in a task of its own.
                crate::block::ldhost::doorbell();
                0
            }
            Some(Err(err)) => driver_error(err),
            None => user_abi::ERR_NO_PROGRAM,
        },
        // 13.12: the Wi-Fi ring `LDW1` (`wifi::ldhost`).
        user_abi::NETDEV_WIFI_REGISTER => {
            match super::with_current(|program| program.netdev_wifi_register(handle, ring_phys as u64)) {
                Some(Ok((name, radio))) => {
                    // Outside the program's lock: the Wi-Fi layer starts its task.
                    if let Some(radio) = radio {
                        crate::wifi::pc::register(radio);
                    }
                    crate::kprintln!("  ldhost      : {name} is a Wi-Fi adapter now (ring of the program)");
                    crate::devices::changed();
                    0
                }
                Some(Err(err)) => driver_error(err),
                None => user_abi::ERR_NO_PROGRAM,
            }
        }
        _ => user_abi::ERR_UNSUPPORTED,
    }
}

/// `device_open((vendor << 16) | device, index) -> номер`: см. договор у
/// [`user_abi::SYS_DEVICE_OPEN`].
fn device_open(id: usize, index: usize) -> i64 {
    // Право проверяется первым: программа без него не узнаёт даже того, есть
    // ли такое устройство на шине.
    if !super::allow(Rights::DEVICES) {
        return user_abi::ERR_PERMISSION;
    }
    let (vendor, device) = ((id >> 16) as u16, id as u16);
    match super::with_current(|program| program.open_device(vendor, device, index)) {
        Some(Ok(handle)) => {
            // Устройство получило драйвер — перепись изменилась (03.12).
            crate::devices::changed();
            handle as i64
        }
        Some(Err(err)) => driver_error(err),
        None => user_abi::ERR_NO_PROGRAM,
    }
}

/// `device_map(номер, bar) -> адрес`: см. [`user_abi::SYS_DEVICE_MAP`].
fn device_map(handle: usize, bar: usize) -> i64 {
    if bar & user_abi::DEVICE_MAP_SIZE != 0 {
        // Только размер (11.12): `pci_resource_len` слоя Linux драйвер-хоста.
        let bar = bar & !user_abi::DEVICE_MAP_SIZE;
        return match super::with_current(|program| program.device_bar_size(handle, bar)) {
            Some(Ok(size)) => i64::try_from(size).unwrap_or(i64::MAX),
            Some(Err(err)) => driver_error(err),
            None => user_abi::ERR_NO_PROGRAM,
        };
    }
    match super::with_current(|program| program.map_device(handle, bar)) {
        Some(Ok(base)) => base as i64,
        Some(Err(err)) => driver_error(err),
        None => user_abi::ERR_NO_PROGRAM,
    }
}

/// `device_wait(номер, срок) -> сколько пришло`: см.
/// [`user_abi::SYS_DEVICE_WAIT`].
///
/// Сон — вне замка программы: держать его спящим значило бы остановить все её
/// потоки до прерывания.
fn device_wait(handle: usize, ms: u64) -> i64 {
    let slot = match super::with_current(|program| program.arm_device(handle)) {
        Some(Ok(slot)) => slot,
        Some(Err(err)) => return driver_error(err),
        None => return user_abi::ERR_NO_PROGRAM,
    };
    super::driver::wait(slot, ms) as i64
}

/// `dma_alloc(len, куда физический адрес) -> адрес`: см.
/// [`user_abi::SYS_DMA_ALLOC`].
fn dma_alloc(len: usize, out: usize, limit: u64) -> i64 {
    if !super::allow(Rights::DEVICES) {
        return user_abi::ERR_PERMISSION;
    }
    if !space::user_can(out, 8, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    match super::with_current(|program| program.dma_alloc(len, limit)) {
        Some(Ok((base, phys))) => {
            // SAFETY: восемь байт по `out` проверены по таблицам программы.
            unsafe { (out as *mut u64).write_unaligned(phys) };
            base as i64
        }
        Some(Err(err)) => driver_error(err),
        None => user_abi::ERR_NO_PROGRAM,
    }
}

/// `kill(id) -> 0`: попросить программу остановиться. Чужую — только root.
fn kill(id: usize) -> i64 {
    let Ok(raw) = u32::try_from(id) else {
        return ERR_NOT_FOUND;
    };
    match super::request_kill_as(sched::TaskId::new(raw), super::credentials()) {
        Ok(()) => 0,
        Err(super::KillError::NoSuchTask | super::KillError::AlreadyFinished) => ERR_NOT_FOUND,
        Err(super::KillError::NotAProgram) => ERR_UNSUPPORTED,
        Err(super::KillError::NotAllowed) => ERR_PERMISSION,
    }
}

/// `mounts(ptr, len)`: точки монтирования текстом, по строке на том.
///
/// Записывается только то, что помещается целыми строками: см. договор у
/// [`SYS_MOUNTS`].
fn mounts(ptr: usize, len: usize) -> i64 {
    if len == 0 {
        return 0;
    }
    if !space::user_can(ptr, len, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: диапазон проверен по таблицам программы, страницы отображены и
    // доступны ей на запись; ядро и программа не исполняются одновременно.
    let out = unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len) };
    let mut written = 0usize;
    // Место — третьим и четвёртым полем (02.11), `-` — том о нём не знает.
    // Метка тома — пятым (20.11, `Z7S` у exFAT-диска), если есть.
    // Шестым — `system` у служебного тома (23.12): слот системы, раздел EFI.
    let mounted = crate::fs::mounted_space();
    let points: alloc::vec::Vec<&'static str> = mounted.iter().map(|(point, ..)| *point).collect();
    let system = crate::diskmgr::system_points(&points);
    for (point, kind, space, label) in mounted {
        let service = system.contains(&point);
        let point = if point.is_empty() { "/" } else { point };
        let label = match (label.map(|l| l.replace(['\t', '\n'], " ")), service) {
            (label, true) => alloc::format!("\t{}\tsystem", label.unwrap_or_default()),
            (Some(label), false) => alloc::format!("\t{label}"),
            (None, false) => alloc::string::String::new(),
        };
        let line = match space {
            Some((total, free)) => alloc::format!("{point}\t{kind}\t{total}\t{free}{label}\n"),
            None => alloc::format!("{point}\t{kind}\t-\t-{label}\n"),
        };
        let bytes = line.as_bytes();
        if written + bytes.len() > len {
            break;
        }
        out[written..written + bytes.len()].copy_from_slice(bytes);
        written += bytes.len();
    }
    written as i64
}

/// `SYS_SYSINFO(out, SYSINFO_MEMORY)` (29.11): where the occupied memory
/// went - the RAM volumes (`fs::ramvol::usage`), on the live stick the
/// packages unpacked into the RAM `/opt` and `/var`.
fn meminfo(out: usize) -> i64 {
    use user_abi::MemInfo;
    if out % align_of::<MemInfo>() != 0 || !space::user_can(out, size_of::<MemInfo>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let live = crate::fs::ramvol::live();
    let mut value = MemInfo { flags: if live { user_abi::MEMINFO_LIVE } else { 0 }, ..MemInfo::default() };
    for (path, bytes) in crate::fs::ramvol::usage() {
        value.ram_volumes += bytes;
        match path {
            "/opt" | "/var" if live => value.live_packages += bytes,
            "/root" => value.ram_root += bytes,
            _ => {}
        }
    }
    // SAFETY: адрес проверен на выравнивание и на запись.
    unsafe { core::ptr::write(out as *mut MemInfo, value) };
    0
}

fn sysinfo(out: usize) -> i64 {
    if out % align_of::<SysInfo>() != 0 {
        return ERR_BAD_ADDRESS;
    }
    if !space::user_can(out, size_of::<SysInfo>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }

    let frames = crate::mm::frame::stats();
    let heap = crate::mm::heap::stats();
    let (dma_used, dma_total) = crate::mm::dma::stats();
    let keys = crate::input::stats();
    let (pointer_moves, pointer_merged) = crate::input::pointer_stats();
    let (composed, rects, windows) = crate::ui::stats();

    let screen = crate::ui::screen_size();
    let value = SysInfo {
        uptime_ms: time::uptime_ms(),
        ticks: crate::irq::ticks(),
        frames_total: frames.total_bytes() as u64,
        frames_free: frames.free_bytes() as u64,
        heap_size: heap.size as u64,
        heap_free: heap.free as u64,
        dma_total: dma_total as u64,
        dma_used: dma_used as u64,
        keys_posted: keys.posted,
        keys_dropped: keys.dropped,
        pointer_moves,
        pointer_merged,
        frames_composed: composed,
        rects,
        windows: windows as u32,
        tasks_alive: sched::alive() as u32,
        // Тема едет вместе с числами, а не отдельным вызовом: программа
        // спрашивает её ровно тогда же, когда спрашивает, что показать. Без
        // этого признака монитор не узнал бы о смене темы вовсе — своего
        // состояния стола у программы нет.
        // Масштаб — тот, которым рисует стол сейчас (один источник правды,
        // 20.11): он меняется на ходу, и программы перерисовываются в нём.
        flags: (if mini_ui::theme::is_dark() { SYSINFO_DARK } else { 0 })
            // Классика (22.11) — программы рисуют как Windows 98.
            | (if mini_ui::theme::is_classic() { user_abi::SYSINFO_CLASSIC } else { 0 })
            // Тема значков (22.11) — программы меняют значки на ходу.
            | ((u32::from(mini_ui::image::icon_theme()) << user_abi::SYSINFO_ICONS_SHIFT) & user_abi::SYSINFO_ICONS_MASK)
            // Проценты (дробный масштаб, 20.11) и старые биты 100/200 разом.
            | match crate::ui::applied_scale_choice() {
                0 => 0,
                pct => user_abi::sysinfo_scale_flags(pct),
            },
        // Число берётся у самого `mini-ui`, а не собирается здесь заново: тот
        // же счётчик, который читает `Color::pixel`, отвечает и на этот вопрос.
        // Два независимых способа сказать одно и то же однажды разошлись бы, и
        // разошлись бы молча — окном, где красное нарисовано синим.
        pixel_format: mini_ui::format_code(),
        // Размер экрана берётся у стола, а не у окна спрашивающего: окно — это
        // то, что программа выбрала сама, и считать от него множитель
        // геометрии значит нарисовать содержимое в одном масштабе, а рамку
        // вокруг него — в другом.
        screen_w: screen.0,
        screen_h: screen.1,
        cpus: crate::smp::online() as u32,
    };
    // SAFETY: адрес проверен на выравнивание и на запись.
    unsafe { core::ptr::write(out as *mut SysInfo, value) };
    0
}

/// `winresize(id, (w << 32) | h) -> адрес новой поверхности`.
fn winresize(id: i64, size: usize) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    let (w, h) = ((size >> 32) as u32, (size & 0xffff_ffff) as u32);
    match super::resize_window(slot, w, h) {
        Ok(base) => base as i64,
        Err(err) => window_errno(err),
    }
}

/// `sigaction(сигнал, обработчик, возврат) -> 0` для родной программы: та же
/// таблица, что у программ Linux, — отказ доставит `linux::signal::deliver_fault`.
fn native_sigaction(sig: usize, handler: usize, restorer: usize) -> i64 {
    if !matches!(sig, 4 | 5 | 7 | 8 | 11) {
        return ERR_UNSUPPORTED;
    }
    // Нижняя (пользовательская) половина адресов.
    const USER_TOP: usize = 0x0000_8000_0000_0000;
    if handler != 0 && (handler >= USER_TOP || restorer == 0 || restorer >= USER_TOP) {
        return user_abi::ERR_BAD_ADDRESS;
    }
    // SA_NODEFER: отказ внутри обработчика (wasm в wasm) — тоже сигналом.
    const SA_NODEFER: usize = 0x4000_0000;
    let action = super::LinuxAction { handler, flags: if handler == 0 { 0 } else { SA_NODEFER }, restorer, mask: 0 };
    match super::with_current(|program| program.linux_actions[sig] = action) {
        Some(()) => 0,
        None => user_abi::ERR_NO_TASK,
    }
}

/// `sigctl(действие, a1, a2)` (22.12): сигналы родной программы — таблица,
/// маска и запасной стек программ Linux (`linux::signal::native_ctl`), ответ
/// Linux переводится в ошибки договора.
fn sigctl(op: usize, a1: usize, a2: usize) -> i64 {
    #[cfg(target_arch = "x86_64")]
    {
        const EPERM: i64 = 1;
        const ESRCH: i64 = 3;
        const EFAULT: i64 = 14;
        match crate::linux::signal::native_ctl(op, a1, a2) {
            done if done >= 0 => done,
            err if err == -EFAULT => ERR_BAD_ADDRESS,
            err if err == -ESRCH => user_abi::ERR_NO_TASK,
            err if err == -EPERM => ERR_PERMISSION,
            _ => ERR_UNSUPPORTED,
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (op, a1, a2);
        ERR_UNSUPPORTED
    }
}

/// `wincursor(id, форма) -> 0` (09.11.2026).
fn wincursor(id: i64, shape: usize, arg: usize) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    // 03.12 (RDP client): no pointer, or the program's own image.
    if shape == user_abi::WIN_CURSOR_HIDDEN || shape == user_abi::WIN_CURSOR_IMAGE {
        let image = if shape == user_abi::WIN_CURSOR_IMAGE {
            match cursor_image(arg) {
                Ok(image) => Some(image),
                Err(err) => return err,
            }
        } else {
            None
        };
        return match super::cursor_image_window(slot, image) {
            Ok(()) => 0,
            Err(err) => window_errno(err),
        };
    }
    let shape = match shape {
        user_abi::WIN_CURSOR_ARROW => crate::ui::pointer::Shape::Arrow,
        user_abi::WIN_CURSOR_TEXT => crate::ui::pointer::Shape::Text,
        user_abi::WIN_CURSOR_HAND => crate::ui::pointer::Shape::Hand,
        user_abi::WIN_CURSOR_MOVE => crate::ui::pointer::Shape::Move,
        user_abi::WIN_CURSOR_NOT_ALLOWED => crate::ui::pointer::Shape::NotAllowed,
        user_abi::WIN_CURSOR_RESIZE_EW => crate::ui::pointer::Shape::ResizeEw,
        user_abi::WIN_CURSOR_RESIZE_NS => crate::ui::pointer::Shape::ResizeNs,
        _ => return ERR_UNSUPPORTED,
    };
    match super::cursor_window(slot, shape) {
        Ok(()) => 0,
        Err(err) => window_errno(err),
    }
}

/// Read a [`user_abi::CursorImage`] of the program (03.12), cut to the
/// desktop's largest cursor.
fn cursor_image(arg: usize) -> Result<crate::ui::pointer::CustomCursor, i64> {
    static KEYS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(1 << 30);
    let size = core::mem::size_of::<user_abi::CursorImage>();
    if !space::user_can(arg, size, PageFlags::READ) {
        return Err(ERR_BAD_ADDRESS);
    }
    // SAFETY: the range is checked against the program's page tables; the
    // structure is copied out once.
    let spec = unsafe { core::ptr::read_unaligned(arg as *const user_abi::CursorImage) };
    if spec.width == 0 || spec.height == 0 || spec.width > 512 || spec.height > 512 {
        return Err(ERR_LIMIT);
    }
    let count = spec.width as usize * spec.height as usize;
    let at = spec.pixels as usize;
    if at % 4 != 0 || !space::user_can(at, count * 4, PageFlags::READ) {
        return Err(ERR_BAD_ADDRESS);
    }
    // SAFETY: checked above (aligned, readable, `count` pixels); only read
    // inside this call.
    let source = unsafe { core::slice::from_raw_parts(at as *const u32, count) };
    let max = crate::ui::pointer::CUSTOM_MAX;
    let (w, h) = (spec.width.min(max), spec.height.min(max));
    let mut pixels = alloc::vec::Vec::with_capacity((w * h) as usize);
    for row in 0..h as usize {
        let start = row * spec.width as usize;
        pixels.extend_from_slice(&source[start..start + w as usize]);
    }
    Ok(crate::ui::pointer::CustomCursor {
        pixels: alloc::sync::Arc::new(pixels),
        width: w,
        height: h,
        hot: (spec.hot_x.clamp(0, w as i32 - 1), spec.hot_y.clamp(0, h as i32 - 1)),
        key: KEYS.fetch_add(1, core::sync::atomic::Ordering::Relaxed),
    })
}

/// `winstyle(id, флаги) -> 0` (фаза 62b).
fn winstyle(id: i64, flags: usize, span: usize) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    // Незнакомый флаг — отказ целиком, а не выполненная знакомая часть:
    // программа, попросившая больше, чем ядро умеет, должна узнать об этом
    // сразу, а не по окну, которое ведёт себя не так, как она рассчитывала.
    let known = user_abi::WIN_STYLE_RESIZABLE | user_abi::WIN_STYLE_DIALOG | user_abi::WIN_STYLE_AT_START | user_abi::WIN_STYLE_FULLSCREEN | user_abi::WIN_STYLE_TRANSIENT | user_abi::WIN_STYLE_RAW_KEYS | user_abi::WIN_STYLE_GRAB_KEYS | user_abi::WIN_STYLE_MINIMIZE | user_abi::WIN_STYLE_OWN_TITLE;
    if flags & !(known as usize) != 0 {
        return ERR_UNSUPPORTED;
    }
    // 23.12: the third argument - the clickable span of an own title band.
    let span = ((span >> 32) as u32 as i32, (span & 0xFFFF_FFFF) as u32 as i32);
    match super::style_window(slot, flags as u32, span) {
        Ok(()) => 0,
        Err(err) => window_errno(err),
    }
}

/// `winlimits(id, min, max) -> 0` (24.11): content size limits in layout
/// points, packed by `user_abi::pack_size`; zero side — no limit.
fn winlimits(id: i64, min: usize, max: usize) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    if (min | max) >> 32 != 0 {
        return ERR_UNSUPPORTED;
    }
    match super::limit_window(slot, user_abi::unpack_size(min), user_abi::unpack_size(max)) {
        Ok(()) => 0,
        Err(err) => window_errno(err),
    }
}

/// The OBSOS browser is a beta (Roman, 26.11.2026): its window titles (title
/// bar, taskbar, Alt+Tab) get " (BETA)" here, on the FossAi side - the browser
/// sources are a snapshot of another project (F:\ObsosBrowser) and are not
/// edited. Popups (menus, lists) have no title bar and stay as they are.
fn beta_title(title: &str) -> Option<alloc::string::String> {
    const OBSOS: &str = "/opt/obsos/bin/obsos";
    if title.contains("BETA") {
        return None;
    }
    let obsos = super::with_current(|program| program.path.ends_with(OBSOS)).unwrap_or(false);
    if !obsos {
        return None;
    }
    // "OBSOS — page" -> "OBSOS (BETA) — page": right after the name, so a long
    // page title cut by the title bar does not cut the mark.
    Some(match title.strip_prefix("OBSOS") {
        Some(rest) => alloc::format!("OBSOS (BETA){rest}"),
        None => alloc::format!("{title} (BETA)"),
    })
}

/// `wintitle(id, ptr, len) -> 0` (фаза 62c). Строка проверяется так же, как
/// заголовок в [`winopen`].
fn wintitle(id: i64, ptr: usize, len: usize) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    if len == 0 || len > MAX_TITLE {
        return ERR_LIMIT;
    }
    if !space::user_can(ptr, len, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: диапазон проверен по таблицам программы; строка только читается,
    // и ссылка на неё не переживает этот вызов.
    let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
    let Ok(title) = core::str::from_utf8(bytes) else {
        return ERR_BAD_ADDRESS;
    };
    let marked = beta_title(title);
    let title = marked.as_deref().unwrap_or(title);
    match super::title_window(slot, title) {
        Ok(()) => 0,
        Err(err) => window_errno(err),
    }
}

/// `winowner(id, owner, флаги) -> 0` (фаза 62d). Владелец — окно той же
/// программы, ноль снимает связь.
fn winowner(id: i64, owner: i64, flags: usize) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    // Владелец — окно этой же программы или (20.11) окно другой программы
    // того же пользователя: окно выбора файла `/bin/filedlg` над Блокнотом.
    let owner = if owner == 0 {
        None
    } else {
        match own_window(owner) {
            Ok(owner) => Some((sched::current().as_u32(), owner)),
            Err(_) => match foreign_window(owner) {
                Ok(pair) => Some(pair),
                Err(err) => return err,
            },
        }
    };
    if flags & !((user_abi::WIN_OWNER_MODAL | user_abi::WIN_OWNER_CENTER) as usize) != 0 {
        return ERR_UNSUPPORTED;
    }
    let modal = flags & user_abi::WIN_OWNER_MODAL as usize != 0;
    let center = flags & user_abi::WIN_OWNER_CENTER as usize != 0;
    match super::owner_window(slot, owner, modal, center) {
        Ok(()) => 0,
        Err(err) => window_errno(err),
    }
}

/// `thread_create(entry, arg, stack_bytes) -> номер задачи`.
fn thread_create(entry: usize, arg: usize, stack_bytes: usize) -> i64 {
    // Точка входа проверяется здесь, а не в `spawn_thread`: граница между
    // «программа попросила ерунду» и «ядру нечем выполнить просьбу» проходит
    // по системному вызову. Адрес обязан быть исполняемым из третьего кольца —
    // иначе поток родился бы только затем, чтобы немедленно упасть.
    if !space::user_can(entry, 1, PageFlags::USER) {
        return ERR_BAD_ADDRESS;
    }
    match super::spawn_thread(entry, arg, stack_bytes) {
        Ok(id) => i64::from(id.as_u32()),
        Err(super::ThreadError::NoProgram) => ERR_NO_SYSCALL,
        Err(super::ThreadError::BadRequest) => ERR_BAD_ADDRESS,
        Err(super::ThreadError::NoMemory) => ERR_NO_SPACE,
        Err(super::ThreadError::TooManyTasks) => ERR_LIMIT,
    }
}

/// `set_tls(base) -> 0`.
fn set_tls(base: usize) -> i64 {
    // Ноль разрешён: это «хранилища у меня нет». Всё остальное обязано быть
    // адресом самой программы — база, указывающая в ядро, дала бы третьему
    // кольцу способ адресовать чужую память своими же обращениями.
    if base != 0 && !space::user_can(base, 1, PageFlags::USER) {
        return ERR_BAD_ADDRESS;
    }
    sched::set_current_tls(base as u64);
    0
}

/// `thread_info(out) -> 0`.
fn thread_info(out: usize) -> i64 {
    if out % align_of::<user_abi::ThreadInfo>() != 0 {
        return ERR_BAD_ADDRESS;
    }
    if !space::user_can(out, size_of::<user_abi::ThreadInfo>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let (low, high) = super::current_stack();
    let value = user_abi::ThreadInfo {
        id: u64::from(sched::current().as_u32()),
        stack_low: low as u64,
        stack_high: high as u64,
    };
    // SAFETY: адрес проверен на выравнивание и на запись.
    unsafe { core::ptr::write(out as *mut user_abi::ThreadInfo, value) };
    0
}

/// `thread_exit(code)` — не возвращается.
fn thread_exit(code: i64) -> i64 {
    // Тот же путь, что у `SYS_EXIT`, и разница не здесь, а в том, куда он
    // ведёт: у потока это `thread_entry`, который отпустит его стек и ссылку
    // на процесс, а у главной задачи — `run`, который разберёт процесс целиком.
    //
    // SAFETY: вызов пришёл из третьего кольца, значит кадр входа в него цел.
    unsafe { crate::arch::return_to_kernel(code) }
}

/// `futex_wait(addr, expected) -> 0 | FUTEX_CHANGED`.
fn futex_wait(addr: usize, expected: u32, timeout_ms: usize) -> i64 {
    let Some(key) = super::futex_key(addr) else {
        return ERR_BAD_ADDRESS;
    };
    let word = addr as *const u32;
    let mut slept = true;
    // Срок — от этого мига. Ноль — без срока: так звали вызов до фазы 57, и
    // так зовут его программы на Rust, которым срок не нужен.
    // Rounded up from now in ns (17.12): `uptime_ms() + ms` woke up to 1 ms
    // early (`cxx: wait_for` under KVM).
    let until = (timeout_ms != 0).then(|| time::deadline_ms(timeout_ms as u64));
    // Сравнение делает замыкание, и делает его **под локом планировщика** —
    // в этом весь смысл вызова. Прочитай мы слово здесь и передай числом,
    // между чтением и сном снова появилась бы щель, ради закрытия которой всё
    // это и написано.
    //
    // Чтение из ядра по адресу программы законно: `futex_key` проверил и
    // права, и наличие страницы, а вытеснить её у разрешённых видов области
    // некому.
    let woken = sched::block_on_futex(key, until, || {
        // SAFETY: адрес проверен `futex_key`: он принадлежит программе,
        // выровнен и отображён на чтение и запись.
        let now = unsafe { core::ptr::read_volatile(word) };
        if now != expected {
            slept = false;
            return true;
        }
        false
    });
    if !slept {
        return user_abi::FUTEX_CHANGED;
    }
    // Woken by a wake on this word: success even if the deadline passed at
    // the same moment - reporting a timeout would lose that wake (G2).
    if woken {
        return 0;
    }
    match until {
        Some(at) if time::uptime_ms() >= at => user_abi::FUTEX_TIMED_OUT,
        _ => 0,
    }
}

/// Чем кончилось ожидание на нескольких адресах ([`futex_wait_many`]).
pub(crate) enum FutexMany {
    /// Разбудили по адресу с этим номером.
    Woken(usize),
    /// Слово по этому номеру уже не равно ожидаемому — не уснули.
    Changed,
    /// Адрес с этим номером не годится (чужой, невыровненный, не отображён).
    BadAddress,
    /// Проснулись без пробуждения по ключу: срок или сигнал — решает
    /// вызывающий по часам и по ждущим сигналам.
    Other,
}

/// Ждать сразу на нескольких словах программы (`futex_waitv` Linux, 12.11):
/// пары «адрес — ожидаемое значение», срок — миллисекунды работы системы.
///
/// Проверка всех слов и сон — под одним локом планировщика, как у
/// [`futex_wait`]: пробуждение по любому из адресов между проверкой и сном
/// не теряется.
pub(crate) fn futex_wait_many(entries: &[(usize, u32)], until: Option<u64>) -> FutexMany {
    let mut keys = alloc::vec::Vec::new();
    if keys.try_reserve_exact(entries.len()).is_err() {
        return FutexMany::Other;
    }
    for &(addr, _) in entries {
        let Some(key) = super::futex_key(addr) else {
            return FutexMany::BadAddress;
        };
        keys.push(key);
    }
    let mut changed = false;
    let woken = sched::block_on_futexes(keys.into_boxed_slice(), until, || {
        changed = entries.iter().any(|&(addr, expected)| {
            // SAFETY: каждый адрес проверен `futex_key` выше: принадлежит
            // программе, выровнен и отображён на чтение и запись.
            unsafe { core::ptr::read_volatile(addr as *const u32) != expected }
        });
        changed
    });
    match woken {
        Some(index) => FutexMany::Woken(index),
        None if changed => FutexMany::Changed,
        None => FutexMany::Other,
    }
}

/// `futex_wake(addr, count) -> сколько разбудили`.
fn futex_wake(addr: usize, count: usize) -> i64 {
    let Some(key) = super::futex_key(addr) else {
        return ERR_BAD_ADDRESS;
    };
    sched::wake_futex(key, count) as i64
}

/// Разбудить до `count` ждущих на `addr` — изнутри ядра: выход потока Linux
/// (`CLONE_CHILD_CLEARTID`, фаза 71c).
pub(crate) fn futex_wake_at(addr: usize, count: usize) -> i64 {
    futex_wake(addr, count)
}

/// `winclose(id) -> 0`.
fn winclose(id: i64) -> i64 {
    let slot = match own_window(id) {
        Ok(slot) => slot,
        Err(err) => return err,
    };
    match super::close_window(slot) {
        Ok(()) => 0,
        Err(err) => window_errno(err),
    }
}

/// `poll(ptr, сколько, срок) -> сколько готовых`.
///
/// # Почему здесь цикл со сном, а не ожидание события
///
/// Потому что ждать надо **несколько** источников разом, а адрес ожидания у
/// задачи один. Ввод будит [`sched::wake_input`], канал — `wake_lock` по своему
/// адресу, и уснуть на обоих нечем. Поэтому задача засыпает коротким сроком и,
/// проснувшись, спрашивает всех заново.
///
/// Цена названа честно: событие канала может опоздать на этот срок — десятую
/// долю секунды. Это задержка, а не потеря, и тот же приём стоит в чтении
/// ввода, где пробуждение тоже можно упустить. Настоящее решение — общий список
/// ожидающих у каждого источника — это отдельная работа, и делать её половиной
/// ради одного вызова значило бы получить `poll`, который иногда не просыпается
/// вовсе.
fn poll(ptr: usize, count: usize, timeout_ms: i64) -> i64 {
    /// Сколько дескрипторов принимается за раз.
    ///
    /// Столько, сколько их у программы вообще бывает, плюс три стандартных
    /// потока: спрашивать о большем — значит спрашивать об одном и том же
    /// дважды, а массив разбирается на каждом круге цикла.
    const MAX_POLL: usize = user_abi::MAX_OPEN_FILES + 3;

    if count == 0 || count > MAX_POLL {
        return ERR_BAD_ADDRESS;
    }
    let Some(bytes) = count.checked_mul(size_of::<PollFd>()) else {
        return ERR_BAD_ADDRESS;
    };
    // Именно `WRITE`: в каждую запись ядро дописывает поле `ready`.
    if !space::user_can(ptr, bytes, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }

    let deadline = if timeout_ms == POLL_FOREVER {
        None
    } else if timeout_ms < 0 {
        // Отрицательный срок, кроме POLL_FOREVER, ничего не означает.
        return ERR_BAD_ADDRESS;
    } else {
        Some(time::deadline_ms(timeout_ms as u64))
    };

    loop {
        // Поколение событий — до просмотра (фаза 65a): событие, пришедшее
        // между просмотром и сном, не даст уснуть.
        let seen = crate::io_events::generation();
        let mut ready = 0;
        for index in 0..count {
            let at = ptr + index * size_of::<PollFd>();
            // SAFETY: весь массив проверен по таблицам программы на запись;
            // `PollFd` — `repr(C)`, и любое содержимое для него законно.
            let mut entry = unsafe { (at as *const PollFd).read_unaligned() };
            // Отрицательный номер — «эту строку пропустить»: так удобнее тому,
            // кто держит список постоянным и временно выключает из него записи.
            entry.ready = if entry.fd < 0 {
                0
            } else {
                readiness_of(entry.fd as usize, entry.wanted)
            };
            if entry.ready != 0 {
                ready += 1;
            }
            // SAFETY: тот же проверенный диапазон и та же структура.
            unsafe { (at as *mut PollFd).write_unaligned(entry) };
        }
        if ready > 0 {
            return ready;
        }
        if deadline.is_some_and(|deadline| time::uptime_ms() >= deadline) {
            // Ноль означает «вышел срок», а не ошибку: это обычный исход.
            return 0;
        }
        // Программу могли попросить снять, пока она ждала. Проверка здесь по
        // той же причине, что и в чтении ввода: снятие происходит на возврате
        // в третье кольцо, а ожидание без срока туда не возвращается никогда.
        if super::kill_pending() {
            return 0;
        }

        // Сокеты и каналы будят сменой поколения сразу (фаза 65a); терминал
        // своих событий в поколение не кладёт — его ловит срез в 100 мс, как
        // было до фазы 65a.
        let mut until = crate::time::uptime_ms() + 100;
        if let Some(deadline) = deadline {
            until = until.min(deadline);
        }
        crate::io_events::wait(seen, Some(until));
    }
}

/// Что готово у одного дескриптора — в терминах договора.
pub(crate) fn readiness_of(fd: usize, wanted: u32) -> u32 {
    let standard = standard(fd);
    if standard == Some(FD_STDIN) {
        return match super::with_current(|program| program.stdin.clone()) {
            Some(Some(stdin)) => {
                let mut ready = 0;
                if wanted & POLL_IN != 0 && stdin.ready() {
                    ready |= POLL_IN;
                }
                if stdin.hangup() {
                    ready |= POLL_HUP;
                }
                ready
            }
            // Терминал: читать есть что, когда что-нибудь набрано **или** ввод
            // кончился. Конец — тоже готовность, иначе программа, дождавшаяся
            // Ctrl+D, ждала бы его вечно.
            Some(None) if wanted & POLL_IN != 0 && crate::tty::ready() => POLL_IN,
            Some(None) => 0,
            None => POLL_BAD,
        };
    }
    if let Some(fd @ (FD_STDOUT | FD_STDERR)) = standard {
        return match super::with_current(|program| program.stdout.clone()) {
            Some(Some(stdout)) if fd == FD_STDOUT => {
                let mut ready = 0;
                if wanted & POLL_OUT != 0 && stdout.ready() {
                    ready |= POLL_OUT;
                }
                if stdout.hangup() {
                    ready |= POLL_HUP;
                }
                ready
            }
            // Окно оболочки и журнал принимают всегда: очереди, которая могла
            // бы переполниться, у них нет.
            Some(_) => wanted & POLL_OUT,
            None => POLL_BAD,
        };
    }

    match super::with_current(|program| program.files.readiness(fd)) {
        Some(Ok((readable, writable, hangup))) => {
            let mut ready = 0;
            if wanted & POLL_IN != 0 && readable {
                ready |= POLL_IN;
            }
            if wanted & POLL_OUT != 0 && writable {
                ready |= POLL_OUT;
            }
            if hangup {
                ready |= POLL_HUP;
            }
            ready
        }
        // Дескриптора нет — это готовность, а не отказ всего вызова: иначе
        // `poll` с одним закрытым номером в списке ждал бы полный срок, чтобы
        // ответить «ничего не случилось».
        Some(Err(_)) | None => POLL_BAD,
    }
}

pub(crate) fn errno(err: FileError) -> i64 {
    match err {
        FileError::NoFilesystem => ERR_NO_FILESYSTEM,
        FileError::BadFd => ERR_BAD_FD,
        FileError::TooManyFiles => ERR_TOO_MANY_FILES,
        FileError::Vfs(err) => vfs_errno(err),
        FileError::BadOffset => ERR_BAD_ADDRESS,
        FileError::NotSeekable => ERR_UNSUPPORTED,
        FileError::Pipe(super::pipe::PipeError::Broken) => ERR_BROKEN_PIPE,
        FileError::Pipe(super::pipe::PipeError::WouldBlock) => ERR_AGAIN,
        FileError::Pipe(super::pipe::PipeError::OutOfMemory) => ERR_NO_SPACE,
    }
}

pub(crate) fn vfs_errno(err: VfsError) -> i64 {
    match err {
        VfsError::NotFound => ERR_NOT_FOUND,
        VfsError::PermissionDenied => ERR_PERMISSION,
        VfsError::BadPath => ERR_BAD_PATH,
        // «Том только на чтение» для программы — тот же отказ, что и «эта ФС
        // так не умеет»: сделать с этим она всё равно ничего не может, а
        // объяснение, почему именно, уже напечатано ядром при загрузке.
        VfsError::WrongKind | VfsError::Unsupported | VfsError::ReadOnly => ERR_UNSUPPORTED,
        VfsError::Exists => ERR_EXISTS,
        VfsError::NotEmpty => ERR_NOT_EMPTY,
        VfsError::NoSpace => ERR_NO_SPACE,
        // Испорченная структура на диске, чтение за концом устройства и отказ
        // самого устройства для программы — одно и то же: носитель не отдал
        // данные. Подробности ушли в журнал ядра, где им и место.
        VfsError::Corrupt | VfsError::OutOfBounds | VfsError::Io | VfsError::OutOfMemory => ERR_IO,
    }
}

/// Самое долгое одно ожидание канала. Будит его смена поколения событий
/// (канал сам зовёт `io_events::notify`), а срок — только чтобы оглядываться
/// на снятие задачи.
const PIPE_SLICE_MS: u64 = 250;

/// `read` из ждущего канала (фаза 66b): данные, ноль — писателей больше нет.
///
/// Ждёт по поколению событий, как сокет: поколение запоминается **до**
/// попытки, и сон наступает, только если оно не сменилось, — пробуждение не
/// теряется. Буфер перепроверяется на каждой попытке: пока задача спала,
/// поток той же программы мог отдать эту память.
fn pipe_read_waiting(reader: &super::pipe::Reader, ptr: usize, len: usize) -> i64 {
    loop {
        let seen = crate::io_events::generation();
        if !space::user_can(ptr, len, PageFlags::WRITE) {
            return ERR_BAD_ADDRESS;
        }
        // SAFETY: диапазон только что проверен на запись; до конца попытки
        // ядро его не отдаёт.
        let buffer = unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len) };
        match reader.read(buffer, false) {
            Ok(read) => return read as i64,
            Err(super::pipe::PipeError::WouldBlock) => {}
            Err(err) => return errno(super::files::FileError::Pipe(err)),
        }
        // Снятие происходит на возврате в третье кольцо; ожидание без срока
        // туда не вернулось бы никогда.
        if super::kill_pending() {
            return ERR_AGAIN;
        }
        crate::io_events::wait(seen, Some(crate::time::uptime_ms() + PIPE_SLICE_MS));
    }
}

/// `write` в ждущий канал: отдаёт **всё**, как `write` канала в Unix, ожидая
/// места. Читатель исчез посреди — сколько ушло, а если ничего, то
/// `ERR_BROKEN_PIPE`.
fn pipe_write_waiting(writer: &super::pipe::Writer, ptr: usize, len: usize) -> i64 {
    let mut done = 0usize;
    loop {
        let seen = crate::io_events::generation();
        if !space::user_can(ptr, len, PageFlags::READ) {
            return ERR_BAD_ADDRESS;
        }
        // SAFETY: диапазон только что проверен на чтение.
        let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
        match writer.write(&bytes[done..], false) {
            Ok(written) => {
                done += written;
                if done == len {
                    return len as i64;
                }
                continue;
            }
            Err(super::pipe::PipeError::WouldBlock) => {}
            Err(super::pipe::PipeError::Broken) if done > 0 => return done as i64,
            Err(err) => return errno(super::files::FileError::Pipe(err)),
        }
        if super::kill_pending() {
            return if done > 0 { done as i64 } else { ERR_AGAIN };
        }
        crate::io_events::wait(seen, Some(crate::time::uptime_ms() + PIPE_SLICE_MS));
    }
}

/// `SYS_FDCTL` (фаза 66b): режим дескриптора — см. договор.
fn fdctl(fd: usize, op: usize, arg: usize) -> i64 {
    if op == user_abi::FDCTL_TRUNCATE {
        return fd_truncate(fd, arg as u64);
    }
    // 27.11: `sync`/`fsync` of native programs. Every volume either way,
    // outside the program lock (disk I/O): the volumes keep no per-file
    // dirty list, the same as `sync`/`fsync` in the Linux layer.
    if op == user_abi::FDCTL_SYNC {
        if arg == 0 {
            match super::with_current(|program| program.files.node(fd).map(|_| ())) {
                Some(Ok(())) => {}
                Some(Err(err)) => return errno(err),
                None => return ERR_NO_PROGRAM,
            }
            crate::fs::fsync_all();
        } else if arg == 1 {
            // `sync` (18.12): no skipped commit - `pkg` says "synced to
            // disk" right after it, and the harness pulls the plug then.
            crate::fs::flush_all();
        } else {
            return ERR_UNSUPPORTED;
        }
        return 0;
    }
    let result = super::with_current(|program| match op {
        user_abi::FDCTL_NONBLOCK => program.files.set_nonblock(fd, arg != 0).map(|()| 0),
        user_abi::FDCTL_FLAGS => program
            .files
            .nonblock(fd)
            .map(|on| if on { user_abi::FD_NONBLOCK } else { 0 }),
        _ => Ok(ERR_UNSUPPORTED),
    });
    match result {
        Some(Ok(answer)) => answer,
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// [`user_abi::FDCTL_TRUNCATE`] (26.11): `ftruncate` of native programs — the
/// file must be open for writing; the length changes outside the program lock
/// (disk I/O), as in the Linux layer.
fn fd_truncate(fd: usize, length: u64) -> i64 {
    let node = super::with_current(|program| {
        if program.files.access_mode(fd)? != 2 {
            return Err(FileError::BadFd);
        }
        program.files.node(fd)
    });
    match node {
        Some(Ok(node)) => match node.truncate(length) {
            Ok(()) => 0,
            Err(err) => vfs_errno(err),
        },
        Some(Err(err)) => errno(err),
        None => ERR_NO_PROGRAM,
    }
}

/// `SYS_FSWATCH` (20.11): наблюдение за каталогами — см. договор. Действие —
/// в старших 32 битах `a0`, дескриптор — в младших.
fn fswatch(a0: usize, a1: usize, a2: usize) -> i64 {
    use crate::fs::notify::{Queue, Watcher};
    let (op, fd) = (a0 >> 32, a0 & 0xffff_ffff);
    // Очередь за дескриптором — ссылкой, чтобы работать вне замка программы.
    let queue_of = |fd: usize| -> Result<alloc::sync::Arc<Queue>, i64> {
        let object = super::with_current(|program| program.files.object(fd)).ok_or(ERR_NO_PROGRAM)?;
        let (object, _) = object.ok_or(user_abi::ERR_BAD_FD)?;
        object.as_any().downcast_ref::<Watcher>().map(|watcher| alloc::sync::Arc::clone(&watcher.queue)).ok_or(user_abi::ERR_BAD_FD)
    };
    match op {
        user_abi::FSWATCH_OPEN => {
            let Some(queue) = Queue::new() else {
                return ERR_LIMIT;
            };
            let object: alloc::sync::Arc<dyn super::files::Object> = alloc::sync::Arc::new(Watcher { queue });
            match super::with_current(|program| program.files.install_object(object, true)) {
                Some(Ok(fd)) => fd as i64,
                Some(Err(err)) => errno(err),
                None => ERR_NO_PROGRAM,
            }
        }
        user_abi::FSWATCH_ADD => {
            let (len, mask) = (a2 & 0xffff_ffff, (a2 >> 32) as u32);
            let mut buffer = [0u8; MAX_PATH];
            let path = match copy_fs_path(a1, len, &mut buffer) {
                Ok(path) => path,
                Err(err) => return err,
            };
            // Следить можно за тем, что можно читать.
            match crate::fs::resolve_as(super::credentials(), path, crate::vfs::perm::Access::READ) {
                Some(Ok(node)) if node.metadata().kind == crate::vfs::NodeKind::Directory => {}
                Some(Ok(_)) => return vfs_errno(crate::vfs::VfsError::WrongKind),
                Some(Err(err)) => return vfs_errno(err),
                None => return ERR_NO_FILESYSTEM,
            }
            let queue = match queue_of(fd) {
                Ok(queue) => queue,
                Err(err) => return err,
            };
            queue.add(path, mask).map_or(ERR_LIMIT, i64::from)
        }
        user_abi::FSWATCH_REMOVE => match queue_of(fd) {
            Ok(queue) if queue.remove(a1 as i32) => 0,
            Ok(_) => user_abi::ERR_NOT_FOUND,
            Err(err) => err,
        },
        user_abi::FSWATCH_READ => {
            let queue = match queue_of(fd) {
                Ok(queue) => queue,
                Err(err) => return err,
            };
            let len = a2.min(64 * 1024);
            if len == 0 {
                return 0;
            }
            if !space::user_can(a1, len, PageFlags::WRITE) {
                return ERR_BAD_ADDRESS;
            }
            // Сначала в память ядра: очередь под своим замком, а страница
            // программы может потребовать подгрузки.
            let mut staged = alloc::vec![0u8; len];
            let used = match queue.read_into(&mut staged) {
                Ok(used) => used,
                Err(_) => return ERR_LIMIT,
            };
            // SAFETY: диапазон проверен по таблицам программы и доступен ей на
            // запись; ядро и программа не исполняются одновременно.
            let out = unsafe { core::slice::from_raw_parts_mut(a1 as *mut u8, used) };
            out.copy_from_slice(&staged[..used]);
            used as i64
        }
        _ => ERR_UNSUPPORTED,
    }
}

/// `SYS_FLOCK` (08.11.2026): блокировки файлов — см. договор.
///
/// `FileLock` читается до замка программы, ответ `GETLK` пишется после: память
/// программы под её замком трогать нельзя (подгрузка страницы берёт тот же
/// замок). Ждущие (`SETLKW`, `flock` без `NB`) спят на `io_events` и
/// перепроверяют таблицу — её будит каждое снятие.
fn flock(fd: usize, op: usize, arg: usize) -> i64 {
    use super::files::LockScope;
    use crate::fs::locks::{Kind, EOF};
    let kind_of = |k: u32| match k {
        user_abi::FILE_LOCK_READ => Ok(Some(Kind::Read)),
        user_abi::FILE_LOCK_WRITE => Ok(Some(Kind::Write)),
        user_abi::FILE_LOCK_UNLOCK => Ok(None),
        _ => Err(ERR_UNSUPPORTED),
    };
    let (scope, query, wait, kind, start, end) = match op {
        user_abi::FLOCK_FILE => {
            let kind = match arg & !user_abi::FLOCK_NB {
                user_abi::FLOCK_SH => Some(Kind::Read),
                user_abi::FLOCK_EX => Some(Kind::Write),
                user_abi::FLOCK_UN => None,
                _ => return ERR_UNSUPPORTED,
            };
            (LockScope::Flock, false, arg & user_abi::FLOCK_NB == 0 && kind.is_some(), kind, 0, EOF)
        }
        user_abi::FLOCK_GETLK..=user_abi::FLOCK_OFD_SETLKW => {
            if arg % align_of::<user_abi::FileLock>() != 0
                || !space::user_can(arg, size_of::<user_abi::FileLock>(), PageFlags::WRITE)
            {
                return ERR_BAD_ADDRESS;
            }
            // SAFETY: адрес проверен на выравнивание и на запись (значит, и чтение).
            let req = unsafe { core::ptr::read(arg as *const user_abi::FileLock) };
            let kind = match kind_of(req.kind) {
                Ok(kind) => kind,
                Err(code) => return code,
            };
            let Some((start, end)) = filelocks::range(req.start, req.len) else {
                return ERR_UNSUPPORTED;
            };
            let ofd = op >= user_abi::FLOCK_OFD_GETLK;
            let scope = if ofd { LockScope::Open } else { LockScope::Process };
            let query = matches!(op, user_abi::FLOCK_GETLK | user_abi::FLOCK_OFD_GETLK);
            if query && kind.is_none() {
                return ERR_UNSUPPORTED;
            }
            let wait = matches!(op, user_abi::FLOCK_SETLKW | user_abi::FLOCK_OFD_SETLKW) && kind.is_some();
            (scope, query, wait, kind, start, end)
        }
        _ => return ERR_UNSUPPORTED,
    };
    loop {
        let seen = crate::io_events::generation();
        let result = super::with_current(|program| {
            let pid = program.linux_pid as i32;
            program.files.lock(fd, scope, query, kind, start, end, pid)
        });
        let busy = match result {
            None => return ERR_NO_PROGRAM,
            Some(Err(err)) => return errno(err),
            Some(Ok(busy)) => busy,
        };
        if query {
            let (start, len) = busy.map_or((start, 0), |l| filelocks::to_len(l.start, l.end));
            let answer = match busy {
                None => user_abi::FileLock { kind: user_abi::FILE_LOCK_UNLOCK, pid: 0, start, len },
                Some(l) => user_abi::FileLock {
                    kind: if l.kind == Kind::Write { user_abi::FILE_LOCK_WRITE } else { user_abi::FILE_LOCK_READ },
                    pid: l.pid,
                    start,
                    len,
                },
            };
            if !space::user_can(arg, size_of::<user_abi::FileLock>(), PageFlags::WRITE) {
                return ERR_BAD_ADDRESS;
            }
            // SAFETY: проверено строкой выше (и выравнивание — до замка).
            unsafe { core::ptr::write(arg as *mut user_abi::FileLock, answer) };
            return 0;
        }
        if busy.is_none() {
            return 0;
        }
        if !wait || super::kill_pending() {
            return ERR_AGAIN;
        }
        crate::io_events::wait(seen, Some(crate::time::uptime_ms() + PIPE_SLICE_MS));
    }
}

/// `SYS_SOUND` (фаза 67f): звук — см. договор.
///
/// Отсчёты копируются из памяти программы периодами и отдаются драйверу; между
/// периодами — проверка снятия задачи, потому что запись ждёт звуковую карту,
/// и ждать она может секундами. Память программы перепроверяется на каждом
/// куске: пока задача ждала, поток той же программы мог её отдать.
fn sound(op: usize, ptr: usize, len: usize) -> i64 {
    if op == user_abi::SOUND_LOOP_READ {
        return sound_loop_read(ptr);
    }
    if matches!(op, user_abi::SOUND_MIC_OPEN | user_abi::SOUND_MIC_READ | user_abi::SOUND_MIC_CLOSE | user_abi::SOUND_MIC_INFO) {
        return sound_mic(op, ptr, len);
    }
    // System sound asked by a program (29.11, «Файлы» opening a folder).
    if op == user_abi::SOUND_CUE {
        if ptr == user_abi::CUE_FOLDER {
            crate::ui::sounds::play(crate::ui::sounds::Cue::Folder);
        }
        return 0;
    }
    if !crate::sound::present() {
        return ERR_UNSUPPORTED;
    }
    match op {
        user_abi::SOUND_WRITE => {
            let mut chunk = alloc::vec![0u8; crate::sound::PERIOD];
            let mut done = 0usize;
            while done < len {
                if super::kill_pending() {
                    break;
                }
                let take = (len - done).min(chunk.len());
                if !space::user_can(ptr + done, take, PageFlags::READ) {
                    return if done > 0 { done as i64 } else { ERR_BAD_ADDRESS };
                }
                // SAFETY: диапазон только что проверен на чтение.
                let bytes = unsafe { core::slice::from_raw_parts((ptr + done) as *const u8, take) };
                chunk[..take].copy_from_slice(bytes);
                if crate::sound::feed(&chunk[..take]).is_err() {
                    return if done > 0 { done as i64 } else { ERR_IO };
                }
                done += take;
            }
            (done / 4 * 4) as i64
        }
        user_abi::SOUND_DRAIN => match crate::sound::drain() {
            Ok(()) => 0,
            Err(_) => ERR_IO,
        },
        _ => ERR_UNSUPPORTED,
    }
}

/// `SOUND_MIC_*` (28.11): the HDA input for native programs - each open is a
/// consumer of the recording with its own cursor (as each Linux `hw:0,1`
/// reader has: two tabs of one browser do not take frames from each other),
/// held by the program and dropped with it.
fn sound_mic(op: usize, a1: usize, a2: usize) -> i64 {
    match op {
        user_abi::SOUND_MIC_INFO => {
            if !crate::sound::hda::capture_present() {
                return ERR_UNSUPPORTED;
            }
            let name = crate::sound::hda::capture_name();
            let take = name.len().min(a2);
            if take > 0 {
                if !space::user_can(a1, take, PageFlags::WRITE) {
                    return ERR_BAD_ADDRESS;
                }
                // SAFETY: the range was just checked for writing.
                unsafe { core::ptr::copy_nonoverlapping(name.as_ptr(), a1 as *mut u8, take) };
            }
            name.len() as i64
        }
        user_abi::SOUND_MIC_OPEN => {
            let guard = match crate::sound::hda::CaptureGuard::start() {
                Ok(guard) => guard,
                Err(crate::sound::hda::HdaError::Busy) => return ERR_LIMIT,
                Err(err) => {
                    crate::kprintln!("  sound       : microphone did not start for {}: {err}", crate::sched::current());
                    return ERR_UNSUPPORTED;
                }
            };
            let handle = guard.slot();
            let path = super::with_current(move |program| {
                program.mic.push(guard);
                program.path.clone()
            });
            let Some(path) = path else { return ERR_UNSUPPORTED };
            crate::kprintln!(
                "  sound       : {} ({path}) records from the microphone, S16_LE 2 ch 48000 Hz (native, handle {handle})",
                crate::sched::current()
            );
            handle as i64
        }
        user_abi::SOUND_MIC_CLOSE => {
            // Stopped outside the program lock (the guard takes the capture lock).
            let held = super::with_current(|program| {
                let at = program.mic.iter().position(|guard| guard.slot() == a1)?;
                Some(program.mic.swap_remove(at))
            })
            .flatten();
            let Some(held) = held else { return ERR_BAD_FD };
            drop(held);
            crate::kprintln!("  sound       : {} stopped recording from the microphone (handle {a1})", crate::sched::current());
            0
        }
        _ => sound_mic_read(a1),
    }
}

/// `SOUND_MIC_READ`: what the cursor of an open of this program has (waits
/// up to ~20 ms for the first frame).
fn sound_mic_read(arg: usize) -> i64 {
    let size = core::mem::size_of::<user_abi::SoundMic>();
    if !space::user_can(arg, size, PageFlags::READ) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: the range was just checked for reading.
    let request = unsafe { core::ptr::read_unaligned(arg as *const user_abi::SoundMic) };
    let slot = request.handle as usize;
    let mine = super::with_current(|program| program.mic.iter().any(|guard| guard.slot() == slot)).unwrap_or(false);
    if !mine {
        return ERR_BAD_FD;
    }
    let want = (request.len as usize / 4 * 4).min(64 * 1024);
    if want == 0 {
        return 0;
    }
    let ptr = request.buf as usize;
    let mut copy = alloc::vec![0u8; want];
    let deadline = crate::time::uptime_ms() + 20;
    let got = loop {
        let got = crate::sound::hda::capture_read(slot, &mut copy);
        if got > 0 || super::kill_pending() || crate::time::uptime_ms() >= deadline {
            break got;
        }
        crate::sched::sleep_ms(5);
    };
    if got > 0 {
        if !space::user_can(ptr, got, PageFlags::WRITE) {
            return ERR_BAD_ADDRESS;
        }
        // SAFETY: the range was just checked for writing.
        unsafe { core::ptr::copy_nonoverlapping(copy.as_ptr(), ptr as *mut u8, got) };
    }
    got as i64
}

/// `SOUND_LOOP_READ` (23.11): the system sound loopback for the recorder.
fn sound_loop_read(arg: usize) -> i64 {
    let size = core::mem::size_of::<user_abi::SoundLoop>();
    if !space::user_can(arg, size, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: the range was just checked for reading and writing.
    let mut request = unsafe { core::ptr::read_unaligned(arg as *const user_abi::SoundLoop) };
    let cap = (request.cap as usize).min(crate::sound::loopback::RING_FRAMES as usize);
    let bytes = cap * 4;
    let buf = request.buf as usize;
    if bytes > 0 && !space::user_can(buf, bytes, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let from = if request.from == u64::MAX { crate::sound::loopback::now_frame() } else { request.from };
    let mut copy = alloc::vec![0u8; bytes];
    let (first, got) = crate::sound::loopback::read(from, &mut copy);
    if got > 0 {
        if !space::user_can(buf, got * 4, PageFlags::WRITE) {
            return ERR_BAD_ADDRESS;
        }
        // SAFETY: checked just above (the thread may have slept on the lock).
        unsafe { core::ptr::copy_nonoverlapping(copy.as_ptr(), buf as *mut u8, got * 4) };
    }
    request.from = first;
    request.got = got as u32;
    request.now = crate::sound::loopback::now_frame().max(first + got as u64);
    if !space::user_can(arg, size, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: checked just above.
    unsafe { core::ptr::write_unaligned(arg as *mut user_abi::SoundLoop, request) };
    0
}

/// Стандартный поток за дескриптором `fd`: `Some(0..=2)` — прежний путь
/// (терминал, канал запускающего, журнал), `None` — место таблицы. Нужен
/// программам Linux (фаза 71d): у них `dup2` уводит потоки на другие номера и
/// занимает 0–2 файлами и каналами; у родной это просто номера 0–2.
fn standard(fd: usize) -> Option<usize> {
    super::with_current(|program| program.files.std_target(fd)).unwrap_or((fd < 3).then_some(fd))
}
