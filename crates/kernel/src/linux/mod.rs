//! Системные вызовы программ Linux (фаза 71a): таблица перевода в родные.
//!
//! # Как сюда попадают
//!
//! Программа Linux входит в ядро инструкцией `syscall` (x86-64), родная —
//! `int 0x80`; заглушка входа складывает тот же кадр, что у `int 0x80`, и
//! `dispatch` отдаёт его сюда. Номер — в RAX, аргументы — RDI, RSI, RDX, R10,
//! R8, R9; ответ — в RAX, ошибка — отрицательный `errno` **Linux**.
//!
//! # Как устроен перевод
//!
//! Где смысл совпадает, вызов уходит в родной обработчик
//! ([`crate::user::syscall::handle`]) с теми же аргументами, а его код ошибки
//! переводится в `errno` Linux ([`errno`]). Где у Linux своя раскладка
//! структуры (`stat`, `utsname`, `termios`), ответ перекладывается здесь.
//! Чего нет вовсе — `-ENOSYS`, и номер вызова печатается в журнал один раз на
//! программу: по этому списку и растёт таблица. Притворяться, что вызов
//! удался, можно только там, где у Linux он и правда ничего не меняет для
//! однопоточной программы без сигналов (`rt_sigaction`, `sigaltstack`), — и это
//! названо у каждого такого вызова.
//!
//! Родные программы сюда не попадают: `syscall` у программы, не помеченной
//! как программа Linux, — `-ENOSYS`.

use alloc::string::String;
use alloc::vec::Vec;
use core::mem::size_of;

use user_abi::{
    CLOCK_MONOTONIC, CLOCK_REALTIME, SYS_CLOCK, SYS_CLOSE, SYS_FUTEX_WAIT, SYS_FUTEX_WAKE, SYS_GETGID,
    SYS_GETPID, SYS_GETUID, SYS_ISATTY, SYS_MUNMAP, SYS_NANOSLEEP, SYS_RANDOM, SYS_READ, SYS_SEEK,
    SYS_WRITE, SYS_YIELD,
};

mod alarm;
mod poll;
mod fsops;
pub(crate) mod ipc;
pub(crate) mod links;
pub mod mapnames;
pub mod recent;
mod net;
mod netdev;
mod netlink;
// Узел DRM nouveau для Mesa NVK (18.11.2026, `nvk-spec.md`).
pub mod drm;
pub(crate) mod evdev;
mod fossaicap;
// Desktop notifications for Linux programs (29.11).
mod fossainote;
// 21.12: the FossAi SDK gateway (`/dev/fossai-sdk`, `libfossai.so`).
mod fossaisdk;
pub mod ntsync;
pub mod perfdiag;
mod process;
pub mod profile;
mod sched_prio;
pub mod signal;
mod snd;
mod special;
pub mod thread;
pub mod vdso;
pub mod wayland;

pub use process::{process_ended, register_child};

use crate::kprintln;
use crate::mm::PageFlags;
use crate::user::files::FdKind;
use crate::user::space;
use crate::user::Place;
use crate::vfs::NodeKind;
use crate::vfs::perm::Access;

/// Номера вызовов Linux x86-64 (`arch/x86/entry/syscalls/syscall_64.tbl`).
mod nr {
    pub const READ: usize = 0;
    pub const WRITE: usize = 1;
    pub const OPEN: usize = 2;
    pub const CLOSE: usize = 3;
    pub const STAT: usize = 4;
    pub const FSTAT: usize = 5;
    pub const LSTAT: usize = 6;
    pub const LSEEK: usize = 8;
    pub const MMAP: usize = 9;
    pub const MPROTECT: usize = 10;
    pub const MUNMAP: usize = 11;
    pub const BRK: usize = 12;
    pub const RT_SIGACTION: usize = 13;
    pub const RT_SIGPROCMASK: usize = 14;
    pub const IOCTL: usize = 16;
    pub const WRITEV: usize = 20;
    pub const SCHED_YIELD: usize = 24;
    pub const MADVISE: usize = 28;
    pub const NANOSLEEP: usize = 35;
    pub const GETPID: usize = 39;
    pub const EXIT: usize = 60;
    pub const UNAME: usize = 63;
    pub const GETUID: usize = 102;
    pub const GETGID: usize = 104;
    pub const GETEUID: usize = 107;
    pub const GETEGID: usize = 108;
    pub const GETPPID: usize = 110;
    pub const SIGALTSTACK: usize = 131;
    pub const ARCH_PRCTL: usize = 158;
    pub const GETTID: usize = 186;
    pub const FUTEX: usize = 202;
    pub const SCHED_GETAFFINITY: usize = 204;
    pub const GETCPU: usize = 309;
    pub const CAPGET: usize = 125;
    pub const CAPSET: usize = 126;
    pub const SET_TID_ADDRESS: usize = 218;
    pub const CLOCK_GETTIME: usize = 228;
    pub const EXIT_GROUP: usize = 231;
    pub const OPENAT: usize = 257;
    pub const NEWFSTATAT: usize = 262;
    pub const SET_ROBUST_LIST: usize = 273;
    pub const PRLIMIT64: usize = 302;
    pub const GETRANDOM: usize = 318;
    pub const RSEQ: usize = 334;
    // 21.12, CoreCLR (`dotnet`): NUMA policy and the debugger's FIFOs.
    pub const MKNOD: usize = 133;
    pub const GET_MEMPOLICY: usize = 239;
    pub const MKNODAT: usize = 259;
    pub const PREAD64: usize = 17;
    pub const ACCESS: usize = 21;
    pub const DUP: usize = 32;
    pub const DUP2: usize = 33;
    pub const WAIT4: usize = 61;
    pub const WAITID: usize = 247;
    pub const KILL: usize = 62;
    pub const FCNTL: usize = 72;
    pub const GETCWD: usize = 79;
    pub const CHDIR: usize = 80;
    pub const READLINK: usize = 89;
    pub const UMASK: usize = 95;
    pub const GETTIMEOFDAY: usize = 96;
    pub const GETRUSAGE: usize = 98;
    pub const SYSINFO: usize = 99;
    pub const TIMES: usize = 100;
    pub const SETPGID: usize = 109;
    pub const GETPGRP: usize = 111;
    pub const SETSID: usize = 112;
    pub const GETGROUPS: usize = 115;
    pub const GETPGID: usize = 121;
    pub const GETSID: usize = 124;
    pub const TIME: usize = 201;
    pub const GETDENTS64: usize = 217;
    pub const FADVISE64: usize = 221;
    pub const TGKILL: usize = 234;
    pub const RT_SIGQUEUEINFO: usize = 129;
    pub const RT_TGSIGQUEUEINFO: usize = 297;
    pub const READLINKAT: usize = 267;
    pub const FACCESSAT: usize = 269;
    pub const DUP3: usize = 292;
    pub const STATX: usize = 332;
    pub const STATFS: usize = 137;
    pub const FSTATFS: usize = 138;
    pub const FACCESSAT2: usize = 439;
    pub const POLL: usize = 7;
    pub const RT_SIGRETURN: usize = 15;
    pub const PAUSE: usize = 34;
    pub const RT_SIGPENDING: usize = 127;
    pub const RT_SIGTIMEDWAIT: usize = 128;
    pub const RT_SIGSUSPEND: usize = 130;
    pub const PIPE: usize = 22;
    pub const CLONE: usize = 56;
    pub const GETPRIORITY: usize = 140;
    pub const SETPRIORITY: usize = 141;
    pub const SCHED_GETSCHEDULER: usize = 145;
    pub const PRCTL: usize = 157;
    pub const TKILL: usize = 200;
    pub const SCHED_SETAFFINITY: usize = 203;
    pub const CLOCK_NANOSLEEP: usize = 230;
    pub const PPOLL: usize = 271;
    pub const SELECT: usize = 23;
    pub const PSELECT6: usize = 270;
    pub const PIPE2: usize = 293;
    pub const MEMBARRIER: usize = 324;
    pub const MLOCK: usize = 149;
    pub const MUNLOCK: usize = 150;
    pub const MLOCKALL: usize = 151;
    pub const MUNLOCKALL: usize = 152;
    pub const MLOCK2: usize = 325;
    pub const CLONE3: usize = 435;
    pub const FUTEX_WAITV: usize = 449;
    pub const FORK: usize = 57;
    pub const VFORK: usize = 58;
    pub const EXECVE: usize = 59;
    pub const READV: usize = 19;
    pub const SOCKET: usize = 41;
    pub const CONNECT: usize = 42;
    pub const ACCEPT: usize = 43;
    pub const SENDTO: usize = 44;
    pub const RECVFROM: usize = 45;
    pub const SENDMSG: usize = 46;
    pub const RECVMSG: usize = 47;
    pub const SHUTDOWN: usize = 48;
    pub const BIND: usize = 49;
    pub const LISTEN: usize = 50;
    pub const GETSOCKNAME: usize = 51;
    pub const GETPEERNAME: usize = 52;
    pub const SOCKETPAIR: usize = 53;
    pub const SETSOCKOPT: usize = 54;
    pub const GETSOCKOPT: usize = 55;
    pub const FTRUNCATE: usize = 77;
    pub const UNLINK: usize = 87;
    pub const EPOLL_CREATE: usize = 213;
    pub const EPOLL_WAIT: usize = 232;
    pub const EPOLL_CTL: usize = 233;
    pub const UNLINKAT: usize = 263;
    pub const EPOLL_PWAIT: usize = 281;
    pub const EPOLL_PWAIT2: usize = 441;
    pub const TIMERFD_CREATE: usize = 283;
    pub const EVENTFD: usize = 284;
    pub const TIMERFD_SETTIME: usize = 286;
    pub const TIMERFD_GETTIME: usize = 287;
    pub const ACCEPT4: usize = 288;
    pub const EVENTFD2: usize = 290;
    pub const EPOLL_CREATE1: usize = 291;
    pub const MEMFD_CREATE: usize = 319;
    pub const SENDMMSG: usize = 307;
    pub const PWRITE64: usize = 18;
    pub const PREADV: usize = 295;
    pub const PWRITEV: usize = 296;
    pub const PREADV2: usize = 327;
    pub const PWRITEV2: usize = 328;
    pub const CLOSE_RANGE: usize = 436;
    pub const GETITIMER: usize = 36;
    pub const ALARM: usize = 37;
    pub const SETITIMER: usize = 38;
    pub const TIMER_CREATE: usize = 222;
    pub const TIMER_SETTIME: usize = 223;
    pub const TIMER_GETTIME: usize = 224;
    pub const TIMER_GETOVERRUN: usize = 225;
    pub const TIMER_DELETE: usize = 226;
    pub const FLOCK: usize = 73;
    pub const CREAT: usize = 85;
    pub const MSYNC: usize = 26;
    pub const MREMAP: usize = 25;
    pub const SENDFILE: usize = 40;
    pub const COPY_FILE_RANGE: usize = 326;
    pub const MINCORE: usize = 27;
    pub const FCHDIR: usize = 81;
    pub const INOTIFY_INIT: usize = 253;
    pub const INOTIFY_ADD_WATCH: usize = 254;
    pub const INOTIFY_RM_WATCH: usize = 255;
    pub const INOTIFY_INIT1: usize = 294;
    pub const FSYNC: usize = 74;
    pub const FDATASYNC: usize = 75;
    pub const RENAME: usize = 82;
    pub const MKDIR: usize = 83;
    pub const RMDIR: usize = 84;
    pub const LINK: usize = 86;
    pub const SYMLINK: usize = 88;
    pub const CHMOD: usize = 90;
    pub const FCHMOD: usize = 91;
    pub const FCHOWN: usize = 93;
    pub const GETRESUID: usize = 118;
    pub const SETUID: usize = 105;
    pub const SETGID: usize = 106;
    pub const SETREUID: usize = 113;
    pub const SETREGID: usize = 114;
    pub const SETRESUID: usize = 117;
    pub const SETRESGID: usize = 119;
    pub const GETRESGID: usize = 120;
    pub const SCHED_SETPARAM: usize = 142;
    pub const SCHED_GETPARAM: usize = 143;
    pub const SCHED_SETSCHEDULER: usize = 144;
    pub const SCHED_GET_PRIORITY_MAX: usize = 146;
    pub const SCHED_GET_PRIORITY_MIN: usize = 147;
    pub const SCHED_SETATTR: usize = 314;
    pub const SCHED_GETATTR: usize = 315;
    pub const CLOCK_GETRES: usize = 229;
    pub const MKDIRAT: usize = 258;
    pub const RENAMEAT: usize = 264;
    pub const LINKAT: usize = 265;
    pub const SYMLINKAT: usize = 266;
    pub const FCHMODAT: usize = 268;
    pub const SYNC_FILE_RANGE: usize = 277;
    pub const UTIMENSAT: usize = 280;
    pub const FALLOCATE: usize = 285;
    pub const RENAMEAT2: usize = 316;
}

/// `errno` Linux, которые здесь отдаются.
mod e {
    pub const EPERM: i64 = 1;
    /// `execve`: an argument or the whole vector is too long (14.12).
    pub const E2BIG: i64 = 7;
    /// `link` across mounts (14.12).
    pub const EXDEV: i64 = 18;
    /// `link`: too many links to the file (14.12).
    pub const EMLINK: i64 = 31;
    /// Positional I/O on a terminal, pipe or socket (29.11).
    pub const ESPIPE: i64 = 29;
    pub const ENOENT: i64 = 2;
    pub const EINTR: i64 = 4;
    pub const ECHILD: i64 = 10;
    pub const EISDIR: i64 = 21;
    pub const ERANGE: i64 = 34;
    pub const ESRCH: i64 = 3;
    pub const EIO: i64 = 5;
    pub const EBADF: i64 = 9;
    pub const EAGAIN: i64 = 11;
    /// `flock(LOCK_NB)`: занято (то же число, что `EAGAIN`).
    pub const EWOULDBLOCK: i64 = EAGAIN;
    /// `fcntl` `F_*LK`: диапазон не помещается в 64 бита.
    pub const EOVERFLOW: i64 = 75;
    pub const EOPNOTSUPP: i64 = 95;
    pub const ENOMEM: i64 = 12;
    pub const EACCES: i64 = 13;
    pub const EFAULT: i64 = 14;
    pub const EEXIST: i64 = 17;
    pub const ENOTDIR: i64 = 20;
    pub const EINVAL: i64 = 22;
    pub const EMFILE: i64 = 24;
    pub const ENOTTY: i64 = 25;
    pub const ENODEV: i64 = 19;
    pub const EPIPE: i64 = 32;
    pub const ENOSYS: i64 = 38;
    pub const ENOTEMPTY: i64 = 39;
    pub const EBADFD: i64 = 77;
    pub const ENOTSOCK: i64 = 88;
    pub const ENETDOWN: i64 = 100;
    pub const ECONNRESET: i64 = 104;
    pub const ENOSPC: i64 = 28;
    pub const ETIMEDOUT: i64 = 110;
    pub const ECONNREFUSED: i64 = 111;
    pub const EINPROGRESS: i64 = 115;
}

/// Перевести ответ родного обработчика: неотрицательное — как есть,
/// отрицательное — родной код ошибки в `-errno` Linux.
fn errno(native: i64) -> i64 {
    if native >= 0 {
        return native;
    }
    let code = match native {
        user_abi::ERR_NO_SYSCALL => e::ENOSYS,
        user_abi::ERR_BAD_ADDRESS => e::EFAULT,
        user_abi::ERR_NOT_FOUND | user_abi::ERR_NO_FILESYSTEM => e::ENOENT,
        user_abi::ERR_PERMISSION => e::EACCES,
        user_abi::ERR_BAD_FD => e::EBADF,
        user_abi::ERR_TOO_MANY_FILES => e::EMFILE,
        user_abi::ERR_IO => e::EIO,
        user_abi::ERR_EXISTS => e::EEXIST,
        user_abi::ERR_NOT_EMPTY => e::ENOTEMPTY,
        // Родной «места нет» отвечает и на нехватку кадров, и на полный диск;
        // для `mmap` и `brk` — а это главный путь сюда — это память.
        user_abi::ERR_NO_SPACE | user_abi::ERR_LIMIT => e::ENOMEM,
        user_abi::ERR_AGAIN | user_abi::ERR_TOO_MANY_TASKS => e::EAGAIN,
        user_abi::ERR_NO_TASK | user_abi::ERR_NO_PROGRAM => e::ESRCH,
        user_abi::ERR_NO_NETWORK => e::ENETDOWN,
        user_abi::ERR_BAD_SOCKET => e::ENOTSOCK,
        user_abi::ERR_BROKEN_PIPE => e::EPIPE,
        user_abi::ERR_UPDATE_REFUSED => e::EPERM,
        user_abi::ERR_CONN_RESET => e::ECONNRESET,
        user_abi::ERR_CONN_REFUSED => e::ECONNREFUSED,
        user_abi::ERR_IN_PROGRESS => e::EINPROGRESS,
        _ => e::EINVAL,
    };
    -code
}

/// Позвать родной обработчик.
///
/// # Safety
///
/// Как у [`crate::user::syscall::handle`]: из ловушки третьего кольца.
unsafe fn native(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
    // SAFETY: контракт функции.
    unsafe { crate::user::syscall::handle(number, a0, a1, a2) }
}

/// Разобрать вызов программы Linux.
///
/// # Safety
///
/// Только из обработчика ловушки, пришедшей из третьего кольца: `exit` не
/// возвращается.
pub unsafe fn syscall(frame: &mut crate::arch::TrapFrame) {
    // Without the process lock (21.11.2026): asking `program.linux` under it
    // queued every call behind any thread holding it.
    let linux = if crate::user::files::UNLOCKED_IO.load(core::sync::atomic::Ordering::Relaxed) {
        crate::user::current_is_linux()
    } else {
        crate::user::with_current(|program| program.linux).unwrap_or(false)
    };
    if !linux {
        // `syscall` из родной программы: таблицы Linux ей не положено.
        frame.rax = (-e::ENOSYS) as u64;
        return;
    }
    let number = frame.rax as usize;
    // `rt_sigreturn` возвращает не ответ, а прерванные регистры целиком.
    if number == nr::RT_SIGRETURN {
        signal::sigreturn(frame);
        return;
    }
    let args = [frame.rdi, frame.rsi, frame.rdx, frame.r10, frame.r8, frame.r9].map(|value| value as usize);
    let started = crate::time::uptime_ns();
    perfdiag::ensure_started();
    recent::begin(number, &args);
    // SAFETY: контракт функции.
    let result = unsafe { dispatch(number, args, frame) };
    profile::count(number, crate::time::uptime_ns().saturating_sub(started));
    // Who makes the calls (hw-log15): every 256th call of a number.
    profile::sample(number, frame.rip, frame.rsp);
    // Чтение до дна (`EAGAIN`) — для фронта `EPOLLET` (см. `ipc::note_drained`):
    // read, readv, recvfrom, recvmsg, recvmmsg.
    if result == -11 && matches!(number, 0 | 19 | 45 | 47 | 299) {
        ipc::note_drained(args[0]);
    }
    recent::record(number, args, result);
    recent::begin(usize::MAX, &args);
    frame.rax = result as u64;
    // Пришедшие сигналы доставляются на выходе из вызова (фаза 71c).
    signal::deliver(frame);
}

/// Разобрать вызов по номеру.
///
/// # Safety
///
/// Как у [`syscall`].
unsafe fn dispatch(number: usize, args: [usize; 6], frame: &mut crate::arch::TrapFrame) -> i64 {
    let [a0, a1, a2, a3, a4, a5] = args;
    // SAFETY (для всех `native` ниже): контракт функции.
    unsafe {
        match number {
            // Объекты слоя Linux (фаза 71e) читаются и пишутся здесь, всё
            // остальное — родным путём.
            nr::READ => ipc::object_read(a0, a1, a2).unwrap_or_else(|| errno(native(SYS_READ, a0, a1, a2))),
            // У записи «места нет» — полный диск, а не память (фаза 74:
            // Rider показывал «Cannot allocate memory» на переполненном томе).
            nr::WRITE => no_space(ipc::object_write(a0, a1, a2).unwrap_or_else(|| errno(native(SYS_WRITE, a0, a1, a2)))),
            nr::WRITEV => no_space(ipc::object_writev(a0, a1, a2).unwrap_or_else(|| writev(a0, a1, a2))),
            nr::READV => ipc::object_readv(a0, a1, a2).unwrap_or_else(|| readv(a0, a1, a2)),
            // `AF_INET` — родной стек (фаза 71f), остальное — `AF_UNIX`.
            nr::SOCKET if a0 == 2 => net::socket(a1),
            // Netlink (16.11.2026): `NETLINK_ROUTE` — список интерфейсов для
            // glibc и Wine. Дальше каждый вызов сокета сперва спрашивает
            // netlink (он берёт только свои дескрипторы), потом `AF_INET`,
            // потом `AF_UNIX`.
            nr::SOCKET if a0 == usize::from(netlink::AF_NETLINK) => netlink::socket(a1, a2),
            nr::SOCKET => ipc::socket(a0, a1),
            nr::SOCKETPAIR => ipc::socketpair(a0, a1, a3),
            nr::BIND => netlink::bind(a0, a1, a2).or_else(|| net::bind(a0, a1, a2)).unwrap_or_else(|| ipc::bind(a0, a1, a2)),
            nr::LISTEN => netlink::listen(a0).or_else(|| net::listen(a0)).unwrap_or_else(|| ipc::listen(a0)),
            nr::CONNECT => netlink::connect(a0, a1, a2).or_else(|| net::connect(a0, a1, a2)).unwrap_or_else(|| ipc::connect(a0, a1, a2)),
            nr::ACCEPT => netlink::accept(a0).or_else(|| net::accept(a0, a1, a2, 0)).unwrap_or_else(|| ipc::accept(a0, a1, a2, 0)),
            nr::ACCEPT4 => netlink::accept(a0).or_else(|| net::accept(a0, a1, a2, a3)).unwrap_or_else(|| ipc::accept(a0, a1, a2, a3)),
            nr::SHUTDOWN => netlink::shutdown(a0).or_else(|| net::shutdown(a0, a1)).unwrap_or_else(|| ipc::shutdown(a0, a1)),
            nr::GETSOCKNAME => netlink::sockname(a0, a1, a2, false)
                .or_else(|| net::sockname(a0, a1, a2, false))
                .unwrap_or_else(|| ipc::sockname(a0, a1, a2, false)),
            nr::GETPEERNAME => netlink::sockname(a0, a1, a2, true)
                .or_else(|| net::sockname(a0, a1, a2, true))
                .unwrap_or_else(|| ipc::sockname(a0, a1, a2, true)),
            nr::GETSOCKOPT => netlink::getsockopt(a0, a1, a2, a3, a4)
                .or_else(|| net::getsockopt(a0, a1, a2, a3, a4))
                .unwrap_or_else(|| ipc::getsockopt(a0, a1, a2, a3, a4)),
            // Netlink принимает и забывает все (`SO_RCVBUF`, `SOL_NETLINK` …);
            // `AF_INET` запоминает (сроки `SO_RCVTIMEO`/`SO_SNDTIMEO`, 22.11).
            nr::SETSOCKOPT if net::is_inet(a0) => net::setsockopt(a0, a1, a2, a3, a4).unwrap_or(0),
            nr::SETSOCKOPT if netlink::is_netlink(a0) => 0,
            nr::SETSOCKOPT => ipc::setsockopt(a0, a1, a2, a3, a4),
            nr::SENDMSG => netlink::sendmsg(a0, a1, a2).or_else(|| net::sendmsg(a0, a1, a2)).unwrap_or_else(|| ipc::sendmsg(a0, a1, a2)),
            nr::SENDMMSG => net::sendmmsg(a0, a1, a2, a3),
            nr::RECVMSG => netlink::recvmsg(a0, a1, a2).or_else(|| net::recvmsg(a0, a1, a2)).unwrap_or_else(|| ipc::recvmsg(a0, a1, a2)),
            nr::SENDTO => netlink::sendto(a0, a1, a2, a3, a4, args[5])
                .or_else(|| net::sendto(a0, a1, a2, a3, a4, args[5]))
                .unwrap_or_else(|| ipc::sendto(a0, a1, a2, a3)),
            nr::RECVFROM => netlink::recvfrom(a0, a1, a2, a3, a4, args[5])
                .or_else(|| net::recvfrom(a0, a1, a2, a3, a4, args[5]))
                .unwrap_or_else(|| ipc::recvfrom(a0, a1, a2, a3, a4, args[5])),
            nr::EVENTFD => ipc::eventfd(a0, 0),
            nr::EVENTFD2 => ipc::eventfd(a0, a1),
            nr::TIMERFD_CREATE => ipc::timerfd_create(a0, a1),
            nr::TIMERFD_SETTIME => ipc::timerfd_settime(a0, a1, a2, a3),
            nr::TIMERFD_GETTIME => ipc::timerfd_gettime(a0, a1),
            nr::EPOLL_CREATE => ipc::epoll_create(0),
            nr::EPOLL_CREATE1 => ipc::epoll_create(a0),
            nr::EPOLL_CTL => ipc::epoll_ctl(a0, a1, a2, a3),
            nr::EPOLL_WAIT | nr::EPOLL_PWAIT => ipc::epoll_wait(a0, a1, a2, a3 as i32 as i64),
            // `epoll_pwait2` (12.11, wineserver): срок — `timespec`, а не
            // миллисекунды; `NULL` — без срока.
            nr::EPOLL_PWAIT2 => {
                let ms = if a3 == 0 {
                    -1
                } else if space::user_can(a3, 16, PageFlags::READ) {
                    // SAFETY: проверено условием выше.
                    let [seconds, nanos] = unsafe { core::ptr::read_unaligned(a3 as *const [i64; 2]) };
                    seconds.max(0).saturating_mul(1000).saturating_add((nanos.max(0) + 999_999) / 1_000_000)
                } else {
                    return -e::EFAULT;
                };
                ipc::epoll_wait(a0, a1, a2, ms)
            }
            nr::MEMFD_CREATE => ipc::memfd_create(a0, a1),
            nr::FTRUNCATE => ftruncate(a0, a1),
            // Фаза 71h — то, чего потребовал Chromium.
            nr::PWRITE64 if unseekable(a0) => -e::ESPIPE,
            nr::PWRITE64 => no_space(fsops::pwrite(a0, a1, a2, a3)),
            // Vectored reads and writes at a place (29.11: libuv and Bun;
            // `-1` as the place of the `…2` forms - the current position).
            // Flags (`RWF_*`) only hint; the call is done as asked.
            nr::PREADV => vectored_at(a0, a1, a2, a3, false),
            nr::PWRITEV => no_space(vectored_at(a0, a1, a2, a3, true)),
            nr::PREADV2 if a3 == usize::MAX => ipc::object_readv(a0, a1, a2).unwrap_or_else(|| readv(a0, a1, a2)),
            nr::PWRITEV2 if a3 == usize::MAX => {
                no_space(ipc::object_writev(a0, a1, a2).unwrap_or_else(|| writev(a0, a1, a2)))
            }
            nr::PREADV2 => vectored_at(a0, a1, a2, a3, false),
            nr::PWRITEV2 => no_space(vectored_at(a0, a1, a2, a3, true)),
            nr::CLOSE_RANGE => close_range(a0, a1, a2),
            // Timers that end in a signal (29.11, `alarm.rs`): Debian's
            // `timeout` never ended a hung program without them.
            nr::ALARM => alarm::alarm(a0),
            nr::SETITIMER => alarm::setitimer(a0, a1, a2),
            nr::GETITIMER => alarm::getitimer(a0, a1),
            nr::TIMER_CREATE => alarm::timer_create(a0, a1, a2),
            nr::TIMER_SETTIME => alarm::timer_settime(a0, a1, a2, a3),
            nr::TIMER_GETTIME => alarm::timer_gettime(a0, a1),
            nr::TIMER_GETOVERRUN => alarm::timer_getoverrun(a0),
            nr::TIMER_DELETE => alarm::timer_delete(a0),
            nr::MKDIR => fsops::mkdir(AT_FDCWD, a0, a1),
            nr::MKDIRAT => fsops::mkdir(a0, a1, a2),
            nr::RENAME => fsops::rename(AT_FDCWD, a0, AT_FDCWD, a1, 0),
            nr::RENAMEAT => fsops::rename(a0, a1, a2, a3, 0),
            nr::RENAMEAT2 => fsops::rename(a0, a1, a2, a3, a4),
            nr::RMDIR => fsops::rmdir(a0),
            nr::FALLOCATE => fsops::fallocate(a0, a1, a2, a3),
            nr::CLOCK_GETRES => fsops::clock_getres(a0, a1),
            nr::GETRESUID => fsops::getres(a0, a1, a2, false),
            nr::GETRESGID => fsops::getres(a0, a1, a2, true),
            // Жёсткие ссылки (14.12) — там, где их знает файловая система
            // (ext2, btrfs). Символические — в памяти слоя Linux (фаза 71i).
            nr::LINK => fsops::link(AT_FDCWD, a0, AT_FDCWD, a1, 0),
            nr::LINKAT => fsops::link(a0, a1, a2, a3, a4),
            nr::SYMLINK => links::symlink(a0, AT_FDCWD, a1),
            nr::SYMLINKAT => links::symlink(a0, a1, a2),
            // Данные пишутся сразу, блокировок между процессами одного
            // пользователя нет, прав и времени файла программа Linux не меняет:
            // согласиться — честный ответ.
            nr::FSYNC | nr::FDATASYNC | nr::SYNC_FILE_RANGE => {
                crate::fs::fsync_all();
                0
            }
            nr::FLOCK => flock(a0, a1),
            nr::CHMOD => fsops::chmod(AT_FDCWD, a0, a1),
            nr::FCHMODAT => fsops::chmod(a0, a1, a2),
            nr::FCHMOD => fsops::fchmod(a0, a1),
            nr::FCHOWN => 0,
            nr::UTIMENSAT => fsops::utimensat(a0, a1, a2, a3),
            // Priorities (25.11.2026, `sched_prio.rs`).
            nr::SCHED_GET_PRIORITY_MAX => sched_prio::priority_range(a0, true),
            nr::SCHED_GET_PRIORITY_MIN => sched_prio::priority_range(a0, false),
            nr::SCHED_GETPARAM => sched_prio::sched_getparam(a0, a1),
            nr::SCHED_SETPARAM => sched_prio::sched_setparam(a0, a1),
            nr::SCHED_SETSCHEDULER => sched_prio::sched_setscheduler(a0, a1, a2),
            nr::SCHED_SETATTR => sched_prio::sched_setattr(a0, a1, a2),
            nr::SCHED_GETATTR => sched_prio::sched_getattr(a0, a1, a2, a3),
            nr::UNLINK => unlink(AT_FDCWD, a0),
            nr::UNLINKAT => unlink(a0, a1),
            nr::CLOSE => close_fd(a0),
            nr::OPEN => open_at(AT_FDCWD, a0, a1, a2),
            // `creat` — `open` с `O_CREAT | O_WRONLY | O_TRUNC`.
            nr::CREAT => open_at(AT_FDCWD, a0, 0o1101, a1),
            nr::OPENAT => open_at(a0, a1, a2, a3),
            nr::STAT => stat_path(AT_FDCWD, a0, a1, true),
            nr::LSTAT => stat_path(AT_FDCWD, a0, a1, false),
            nr::PREAD64 if unseekable(a0) => -e::ESPIPE,
            nr::PREAD64 => pread(a0, a1, a2, a3),
            nr::ACCESS => access(AT_FDCWD, a0, a1),
            nr::FACCESSAT | nr::FACCESSAT2 => access(a0, a1, a2),
            nr::GETDENTS64 => getdents(a0, a1, a2),
            nr::GETCWD => getcwd(a0, a1),
            nr::CHDIR => chdir(a0),
            nr::FCHDIR => fchdir(a0),
            // Расширенных атрибутов файловые системы не хранят (фаза 71i:
            // `ls` спрашивает метки безопасности): «не поддерживается», а
            // список атрибутов — пустой.
            188..=193 | 197..=199 => -e::EOPNOTSUPP,
            194..=196 => 0,
            nr::READLINK => readlink(AT_FDCWD, a0, a1, a2),
            nr::READLINKAT => readlink(a0, a1, a2, a3),
            nr::FCNTL => fcntl(a0, a1, a2),
            nr::DUP => errno(native(user_abi::SYS_DUP, a0, user_abi::DUP_ANY, 0)),
            nr::DUP2 => dup3(a0, a1, 0, true),
            nr::DUP3 => dup3(a0, a1, a2, false),
            nr::WAIT4 => process::wait4(a0, a1, a2, a3),
            nr::WAITID => process::waitid(a0, a1, a2, a3, a4),
            nr::FORK => thread::clone(frame, SIGCHLD, 0, 0, 0, 0),
            nr::VFORK => thread::clone(frame, CLONE_VM | CLONE_VFORK | SIGCHLD, 0, 0, 0, 0),
            nr::EXECVE => process::execve(frame, a0, a1, a2),
            nr::UMASK => umask(a0),
            nr::GETTIMEOFDAY => gettimeofday(a0),
            nr::TIME => time(a0),
            nr::GETRUSAGE => getrusage(a0 as i32, a1),
            nr::SYSINFO => sysinfo(a0),
            nr::TIMES => times(a0),
            // Группы процессов и сеансы: процесс один и сам себе группа.
            nr::SETPGID => 0,
            nr::GETPGRP | nr::SETSID | nr::GETPGID | nr::GETSID => errno(native(SYS_GETPID, 0, 0, 0)),
            nr::GETGROUPS => 0,
            // `statx` glibc пробует первым и, получив `ENOSYS`, берёт
            // `newfstatat` — его здесь и хватает.
            nr::STATX => -e::ENOSYS,
            // Сведения о томе (фаза 71h): Chromium по `statvfs("/dev/shm")`
            // решает, где держать разделяемую память. libselinux ищет так
            // `selinuxfs` — по типу тома его не находит и работает без него.
            nr::STATFS => fsops::statfs(Some(a0), 0, a1),
            nr::FSTATFS => fsops::statfs(None, a0, a1),
            nr::NEWFSTATAT => {
                // `AT_EMPTY_PATH` с пустым путём — это `fstat` дескриптора.
                if a3 & AT_EMPTY_PATH != 0 && c_string_len(a1) == Some(0) {
                    fstat(a0, a2)
                } else {
                    stat_path(a0, a1, a2, a3 & AT_SYMLINK_NOFOLLOW == 0)
                }
            }
            nr::FSTAT => fstat(a0, a1),
            // 25.11: a dma-buf answers its size to SEEK_END (Mesa llvmpipe
            // sizes the mmap of an imported dma-buf so).
            // 21.12: a pipe, socket or terminal has no place - `ESPIPE`, as in
            // Linux; grep 3.8 took `EINVAL` for an error of its input
            // («(standard input): Invalid argument», `… | grep` found nothing).
            nr::LSEEK if unseekable(a0) => -e::ESPIPE,
            nr::LSEEK => drm::dmabuf_seek(a0, a1 as i64, a2).unwrap_or_else(|| errno(native(SYS_SEEK, a0, a1, a2))),
            nr::MMAP => mmap(a0, a1, a2, a3, a4, args[5]),
            nr::MPROTECT => mprotect(a0, a1, a2),
            // Снять то, чего нет, у Linux не ошибка (12.11: Wine снимает
            // `KUSER_SHARED_DATA` на всякий случай и проверяет ответ).
            nr::MUNMAP => match errno(native(SYS_MUNMAP, a0, a1, 0)) {
                code if code == -e::EFAULT => 0,
                code => code,
            },
            // `brk` отвечает новым концом, а отказ — прежним; ошибки у него нет.
            nr::BRK => crate::user::linux_brk(a0) as i64,
            // Сигналов в системе пока нет (фаза 71c): обработчик запоминать
            // некому, и ни один сигнал не придёт. Отказ здесь уронил бы glibc
            // на старте без всякой пользы.
            nr::RT_SIGACTION => signal::sigaction(a0, a1, a2, a3),
            nr::RT_SIGPROCMASK => signal::sigprocmask(a0, a1, a2, a3),
            nr::SIGALTSTACK => signal::sigaltstack(a0, a1),
            nr::RT_SIGSUSPEND => signal::sigsuspend(a0, a1),
            nr::PAUSE => signal::pause(),
            nr::RT_SIGPENDING => signal::sigpending(a0, a1),
            nr::RT_SIGTIMEDWAIT => signal::sigtimedwait(a0, a1, a2, a3),
            nr::KILL => signal::kill(a0, a1),
            nr::TKILL => signal::tgkill(0, a0, a1),
            nr::TGKILL => signal::tgkill(a0, a1, a2),
            nr::RT_TGSIGQUEUEINFO => signal::tgsigqueueinfo(a0, a1, a2, a3),
            nr::RT_SIGQUEUEINFO => signal::sigqueueinfo(a0, a1, a2),
            nr::CLONE => thread::clone(frame, a0, a1, a2, a3, a4),
            nr::CLONE3 => thread::clone3(frame, a0, a1),
            nr::POLL => poll::poll(a0, a1, a2 as i32 as i64),
            nr::PPOLL => poll::ppoll(a0, a1, a2),
            nr::SELECT => poll::select(a0 as u32 as usize, a1, a2, a3, a4),
            nr::PSELECT6 => poll::pselect(a0 as u32 as usize, a1, a2, a3, a4),
            nr::PIPE => poll::pipe(a0, 0),
            nr::PIPE2 => poll::pipe(a0, a1),
            nr::PRCTL => thread::prctl(a0, a1),
            nr::SCHED_SETAFFINITY => 0,
            nr::SETPRIORITY => sched_prio::setpriority(a0, a1, a2),
            nr::GETPRIORITY => sched_prio::getpriority(a0, a1),
            nr::SCHED_GETSCHEDULER => sched_prio::sched_getscheduler(a0),
            nr::CLOCK_NANOSLEEP => clock_nanosleep(a0, a1, a2),
            // Подкачки нет — память и так не выгружается (CoreCLR закрепляет
            // служебную страницу, фаза 74).
            nr::MLOCK | nr::MUNLOCK | nr::MLOCKALL | nr::MUNLOCKALL | nr::MLOCK2 => 0,
            nr::MEMBARRIER => membarrier(a0),
            nr::IOCTL => {
                // Per request number for perf-diag (hw-log15).
                let started = crate::time::uptime_ns();
                let answer = ioctl(a0, a1, a2);
                profile::count_ioctl(a1 as u32, crate::time::uptime_ns().saturating_sub(started));
                answer
            }
            nr::SCHED_YIELD => {
                thread::yield_nap();
                errno(native(SYS_YIELD, 0, 0, 0))
            }
            // Совет о памяти или о чтении файла — совет: не принять его можно
            // всегда.
            nr::MADVISE => madvise(a0, a1, a2),
            nr::MREMAP => mremap(a0, a1, a2, a3),
            nr::SENDFILE => sendfile(a0, a1, a2, a3),
            nr::COPY_FILE_RANGE => copy_file_range(a0, a1, a2, a3, a4, a5),
            nr::INOTIFY_INIT => ipc::inotify_init(0),
            nr::INOTIFY_INIT1 => ipc::inotify_init(a0),
            nr::INOTIFY_ADD_WATCH => match linux_path(AT_FDCWD, a1) {
                // `/dev/input` (gamepads, 24.11.2026): its events come from the
                // kernel, under this very name.
                Ok(linux) if evdev::virtual_dir(&linux) => ipc::inotify_add_watch(a0, &linux, a2 as u32),
                Ok(linux) => ipc::inotify_add_watch(a0, &fsops::place(&linux), a2 as u32),
                Err(err) => err,
            },
            nr::INOTIFY_RM_WATCH => ipc::inotify_rm_watch(a0, a1),
            // Какие страницы в памяти: все — подкачки нет, а ленивая
            // страница придёт по первому касанию так же быстро.
            nr::MINCORE => {
                let pages = a1.div_ceil(4096);
                if a0 % 4096 != 0 {
                    -e::EINVAL
                } else if !space::user_can(a2, pages, PageFlags::WRITE) {
                    -e::EFAULT
                } else if a0 < 0x1_0000
                    || crate::user::with_current(|program| program.range_free(a0, pages * 4096)).unwrap_or(true)
                {
                    // Linux: ENOMEM, если диапазон не отображён. Mesa (_eglPointerIsDereferenceable)
                    // так проверяет, можно ли читать указатель (12.11).
                    -e::ENOMEM
                } else {
                    // SAFETY: проверено строкой выше.
                    unsafe { core::ptr::write_bytes(a2 as *mut u8, 1, pages) };
                    0
                }
            }
            nr::FADVISE64 => 0,
            // Записанное в отображённый файл уходит в него при снятии
            // отображения (фаза 71i), не раньше: `msync` этого не ускоряет.
            nr::MSYNC => 0,
            nr::NANOSLEEP => nanosleep(a0),
            nr::GETPID => crate::user::with_current(|program| program.linux_pid).unwrap_or(1) as i64,
            nr::GETTID => errno(native(SYS_GETPID, 0, 0, 0)),
            nr::GETPPID => process::getppid(),
            nr::GETUID | nr::GETEUID => errno(native(SYS_GETUID, 0, 0, 0)),
            nr::GETGID | nr::GETEGID => errno(native(SYS_GETGID, 0, 0, 0)),
            // 24.11 (Rupor, Xwayland): `setuid`/`setgid` and the `setre*`/
            // `setres*` forms to the ids the program already has - the drop of
            // privileges an X server does in the child of `Popen` before
            // running xkbcomp (and exits with 127 when it fails).
            nr::SETUID | nr::SETGID | nr::SETREUID | nr::SETREGID | nr::SETRESUID | nr::SETRESGID => set_ids(number, [a0, a1, a2]),
            nr::UNAME => uname(a0),
            nr::ARCH_PRCTL => arch_prctl(a0, a1),
            nr::FUTEX => futex(a0, a1, a2, a3, a4, a5),
            nr::FUTEX_WAITV => futex_waitv(a0, a1, a2, a3, a4),
            nr::SCHED_GETAFFINITY => affinity(a1, a2),
            nr::GETCPU => getcpu(a0, a1),
            nr::CAPGET => capget(a0, a1),
            nr::CAPSET => capset(a0, a1),
            // Адрес, который ядро обнулит при выходе потока (фаза 71c).
            nr::SET_TID_ADDRESS => {
                crate::user::LINUX_CLEAR_TID[crate::sched::current_slot()].store(a0, core::sync::atomic::Ordering::Relaxed);
                errno(native(SYS_GETPID, 0, 0, 0))
            }
            nr::SET_ROBUST_LIST => 0,
            nr::CLOCK_GETTIME => clock_gettime(a0, a1),
            nr::PRLIMIT64 => prlimit(a1, a2, a3),
            nr::GETRANDOM => errno(native(SYS_RANDOM, a0, a1, 0)),
            nr::EXIT => thread::exit(a0),
            nr::EXIT_GROUP => thread::exit_group(a0),
            // `rseq` — оптимизация glibc; `ENOSYS` она понимает и обходится без.
            nr::RSEQ => -e::ENOSYS,
            // 21.12: CoreCLR asks the NUMA policy of its heap - one node,
            // `MPOL_DEFAULT` (0) and no node mask.
            nr::GET_MEMPOLICY => {
                if a0 != 0 && ipc::put(a0, 0i32).is_err() {
                    -e::EFAULT
                } else {
                    if a1 != 0 && a2 > 0 {
                        let words = a2.div_ceil(64).min(16);
                        for word in 0..words {
                            if ipc::put(a1 + word * 8, 0u64).is_err() {
                                return -e::EFAULT;
                            }
                        }
                    }
                    0
                }
            }
            // 21.12: device nodes and FIFOs are not made here; CoreCLR's
            // debugger transport (`clr-debug-pipe-*`) then goes without -
            // `EPERM`, as for an unprivileged process in a container.
            nr::MKNOD | nr::MKNODAT => -e::EPERM,
            _ => unknown(number),
        }
    }
}

/// `setuid`, `setgid`, `setreuid`, `setregid`, `setresuid`, `setresgid`:
/// every id given (not -1) must be the one the program has - a real change of
/// identity is not there (`EPERM`).
fn set_ids(number: usize, args: [usize; 3]) -> i64 {
    let (count, gid) = match number {
        nr::SETUID => (1, false),
        nr::SETGID => (1, true),
        nr::SETREUID => (2, false),
        nr::SETREGID => (2, true),
        nr::SETRESUID => (3, false),
        _ => (3, true),
    };
    // SAFETY: a plain query of the native system, no memory involved.
    let own = unsafe { native(if gid { SYS_GETGID } else { SYS_GETUID }, 0, 0, 0) };
    let keeps = args[..count].iter().all(|id| *id as u32 == u32::MAX || i64::from(*id as u32) == own);
    if keeps { 0 } else { -e::EPERM }
}

const SIGCHLD: usize = 17;
const CLONE_VM: usize = 0x100;
const CLONE_VFORK: usize = 0x4000;
const O_CLOEXEC: usize = 0o2_000_000;

/// `dup2`/`dup3`: копия на заданный номер; `dup3` с `O_CLOEXEC` ставит
/// `FD_CLOEXEC` копии. `dup2` сам в себя — проверка, что номер открыт;
/// `dup3` сам в себя — `EINVAL`.
fn dup3(fd: usize, to: usize, flags: usize, dup2: bool) -> i64 {
    if fd == to {
        if !dup2 {
            return -e::EINVAL;
        }
        return match crate::user::with_current(|program| program.files.is_open(fd)) {
            Some(true) => fd as i64,
            _ => -e::EBADF,
        };
    }
    let result = crate::user::with_current(|program| {
        let fd = program.files.dup(fd, to)?;
        program.files.set_cloexec(fd, flags & O_CLOEXEC != 0);
        Ok(fd)
    });
    match result {
        Some(Ok(fd)) => fd as i64,
        Some(Err(err)) => file_errno(err),
        None => -e::ESRCH,
    }
}

/// `umask(mask)` (14.12): поставить маску процесса, ответ — прежняя.
fn umask(mask: usize) -> i64 {
    crate::user::with_current(|program| {
        let old = program.linux_umask;
        program.linux_umask = (mask & 0o777) as u16;
        i64::from(old)
    })
    .unwrap_or(0o022)
}

/// `umask` текущего процесса: что отнять от режима нового файла или каталога.
fn current_umask() -> u16 {
    crate::user::with_current(|program| program.linux_umask).unwrap_or(0o022)
}

/// Неизвестный вызов: `-ENOSYS` и строка в журнал — по ней видно, чего
/// программе не хватило.
fn unknown(number: usize) -> i64 {
    let path = crate::user::with_current(|program| program.path.clone()).unwrap_or_default();
    kprintln!("  linux       : {path}: system call {number} is not implemented");
    -e::ENOSYS
}

const AT_FDCWD: usize = -100isize as usize;
const AT_EMPTY_PATH: usize = 0x1000;
const AT_SYMLINK_NOFOLLOW: usize = 0x100;

/// Самый длинный путь, который здесь принимается (`PATH_MAX` Linux — 4096).
const PATH_MAX: usize = 4095;

/// Длина строки C в памяти программы — не больше [`PATH_MAX`]; `None` — адрес
/// не читается или строка длиннее.
fn c_string_len(ptr: usize) -> Option<usize> {
    for len in 0..=PATH_MAX {
        if !space::user_can(ptr + len, 1, PageFlags::READ) {
            return None;
        }
        // SAFETY: байт проверен на чтение строкой выше; пространство
        // программы активно — мы в её системном вызове.
        if unsafe { core::ptr::read_volatile((ptr + len) as *const u8) } == 0 {
            return Some(len);
        }
    }
    None
}

/// Путь из памяти программы — строкой ядра.
fn user_string(ptr: usize) -> Result<String, i64> {
    let len = c_string_len(ptr).ok_or(-e::EFAULT)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| -e::ENOMEM)?;
    for at in 0..len {
        // SAFETY: строка проверена на чтение в `c_string_len`.
        bytes.push(unsafe { core::ptr::read_volatile((ptr + at) as *const u8) });
    }
    String::from_utf8(bytes).map_err(|_| -e::ENOENT)
}

/// Longest single `argv`/`envp` string `execve` takes, with its zero byte
/// (Linux `MAX_ARG_STRLEN`, 32 pages).
const MAX_ARG_STRLEN: usize = 128 * 1024;

/// A string of `argv`/`envp` from the program's memory (14.12): bytes as
/// they are (Linux allows any bytes but zero there, not only UTF-8), up to
/// [`MAX_ARG_STRLEN`] - longer is `E2BIG`, an unreadable address `EFAULT`.
/// Paths go on through [`user_string`] with its `PATH_MAX`: before, a
/// 4096-byte argument (bluegent's `ssh host <10 KiB command>`) was refused
/// with `EFAULT` and Node said `spawn EFAULT`. Read rights are checked once
/// per page, not per byte.
fn user_arg_string(ptr: usize) -> Result<Vec<u8>, i64> {
    const PAGE: usize = 4096;
    let mut bytes = Vec::new();
    let mut at = ptr;
    loop {
        let page_end = (at | (PAGE - 1)) + 1;
        let chunk = page_end - at;
        if !space::user_can(at, chunk, PageFlags::READ) {
            return Err(-e::EFAULT);
        }
        // SAFETY: `chunk` bytes from `at` (to the end of its page) were just
        // checked readable; the program's space is the active one - we are
        // in its system call.
        let piece = unsafe { core::slice::from_raw_parts(at as *const u8, chunk) };
        let (taken, done) = match piece.iter().position(|byte| *byte == 0) {
            Some(end) => (&piece[..end], true),
            None => (piece, false),
        };
        if bytes.len() + taken.len() + 1 > MAX_ARG_STRLEN {
            return Err(-e::E2BIG);
        }
        bytes.try_reserve(taken.len()).map_err(|_| -e::ENOMEM)?;
        bytes.extend_from_slice(taken);
        if done {
            return Ok(bytes);
        }
        at = page_end;
    }
}

/// Свернуть `.` и `..` в абсолютном пути — по тексту, как и раньше: ссылки
/// таблицы (`links`) проходятся отдельно, по уже свёрнутому пути.
pub(crate) fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    // `/proc/<свой номер>` — то же, что `/proc/self` (31.10.2026): `jetbrainsd`
    // Rider (GraalVM) ищет свою библиотеку JNA через `readlink("/proc/<pid>/exe")`
    // и `stat("/proc/<pid>")`, а ядро понимало только `self` — он падал с
    // кодом 101, и Rider перезапускал его десятки раз.
    let own = if parts.len() >= 2 && parts[0] == "proc" && parts[1].bytes().all(|byte| byte.is_ascii_digit()) {
        let pid = crate::user::with_current(|program| program.linux_pid).unwrap_or(0);
        pid != 0 && parts[1].parse::<u32>().ok() == Some(pid)
    } else {
        false
    };
    if own {
        parts[1] = "self";
    }
    let mut out = String::with_capacity(path.len() + 1);
    for part in &parts {
        out.push('/');
        out.push_str(part);
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

/// Путь `ptr` от каталога `dir` — так, как его видит программа Linux:
/// абсолютный, свёрнутый. Относительный — от её текущего каталога; от
/// дескриптора каталога — пока отказ (`ENOTDIR`): программы, которым это
/// нужно, придут со своими сценариями.
fn linux_path(dir: usize, ptr: usize) -> Result<String, i64> {
    let path = user_string(ptr)?;
    if path.is_empty() {
        return Err(-e::ENOENT);
    }
    if path.starts_with('/') {
        return Ok(normalize(&path));
    }
    // От дескриптора каталога — по пути, под которым каталог открыт (фаза
    // 71c); от текущего — по текущему каталогу. Дескриптор — `int`: glibc
    // кладёт `AT_FDCWD` в регистр 32-битным (`0xffffff9c`), старшие биты не
    // в счёт (фаза 71i — до того любой относительный путь от `AT_FDCWD`
    // отвечал `ENOTDIR`).
    let dir = dir as u32 as i32 as isize as usize;
    let base = if dir == AT_FDCWD {
        crate::user::with_current(|program| program.linux_cwd.clone()).unwrap_or_else(|| String::from("/"))
    } else {
        match dir_path(dir) {
            Some(path) => path,
            None => return Err(-e::ENOTDIR),
        }
    };
    let mut joined = base;
    joined.push('/');
    joined.push_str(&path);
    Ok(normalize(&joined))
}

fn file_errno(err: crate::user::files::FileError) -> i64 {
    errno(crate::user::syscall::errno(err))
}

fn vfs_errno(err: crate::vfs::VfsError) -> i64 {
    if err == crate::vfs::VfsError::NoSpace {
        return -e::ENOSPC;
    }
    errno(crate::user::syscall::vfs_errno(err))
}

/// Ответ записи: `ENOMEM` родного «места нет» — это `ENOSPC`.
fn no_space(answer: i64) -> i64 {
    if answer == -e::ENOMEM { -e::ENOSPC } else { answer }
}

/// `openat(dir, path, flags, mode)`.
fn open_at(dir: usize, ptr: usize, flags: usize, mode: usize) -> i64 {
    const O_ACCMODE: usize = 3;
    const O_CREAT: usize = 0o100;
    const O_EXCL: usize = 0o200;
    const O_TRUNC: usize = 0o1000;
    const O_DIRECTORY: usize = 0o200_000;
    let linux = match linux_path(dir, ptr) {
        Ok(path) => links::follow(&path),
        Err(err) => return err,
    };
    // `O_TMPFILE` (VLC 24.11.2026): an unnamed file in a directory needs
    // `linkat` from `/proc/self/fd` to ever get a name (Qt's `QSaveFile`),
    // which the layer does not do - "the file system cannot", as Linux says
    // for a file system without it. Qt (`QSaveFile`, `QTemporaryFile`),
    // glibc `tmpfile` and VLC's `vlc_memfd` then take a named temporary
    // file; `EINVAL` is "a real error" to Qt (its settings were not saved)
    // and to VLC (no wl_shm video buffers).
    const O_TMPFILE: usize = 0o20_000_000;
    if flags & O_TMPFILE != 0 {
        let cred = crate::user::credentials();
        let native = crate::linux_path::resolve(&linux, cred);
        return match crate::fs::resolve_as(cred, &native, Access::NONE) {
            Some(Ok(node)) if node.metadata().kind == NodeKind::Directory => -e::EOPNOTSUPP,
            Some(Ok(_)) => -e::ENOTDIR,
            _ => -e::ENOENT,
        };
    }
    // Gamepads (24.11.2026): `/dev/input/eventN`, and sysfs through
    // `/sys/class/input/eventN`.
    let linux = evdev::resolve(&linux).unwrap_or(linux);
    if let Some(answer) = evdev::open(&linux, flags) {
        return answer;
    }
    if let Some(answer) = ipc::open_shm(&linux, flags) {
        return answer;
    }
    if let Some(answer) = snd::open(&linux, flags) {
        return answer;
    }
    // Захват экрана для программ Linux (OBS, 23.11.2026).
    if let Some(answer) = fossainote::open(&linux, flags) {
        return answer;
    }
    if let Some(answer) = fossaisdk::open(&linux, flags) {
        return answer;
    }
    if let Some(answer) = fossaicap::open(&linux, flags) {
        return answer;
    }
    // Объекты синхронизации Windows для Wine (16.11.2026); выключенное
    // устройство отсюда не открывается — и дальше по цепочке его нет.
    if let Some(answer) = ntsync::open(&linux, flags) {
        return answer;
    }
    // `/dev/dri/renderD128` (NVK, 18.11.2026): есть, только пока стоит бэкенд.
    if let Some(answer) = drm::open(&linux, flags) {
        return answer;
    }
    if let Some((node, writable)) = special::node(&linux) {
        let directory = node.metadata().kind == NodeKind::Directory;
        return match crate::user::with_current(|program| {
            let fd = program.files.install_node(node, writable)?;
            program.files.set_cloexec(fd, flags & O_CLOEXEC != 0);
            // Каталог `/proc` (фаза 71h) — путь для `openat` от него.
            if directory {
                program.linux_dirs.retain(|(other, _)| *other != fd);
                program.linux_dirs.push((fd, linux.clone()));
            }
            Ok(fd)
        }) {
            Some(Ok(fd)) => fd as i64,
            Some(Err(err)) => file_errno(err),
            None => -e::ESRCH,
        };
    }
    // `/proc/self/exe` — файл самой программы.
    let linux = if linux == "/proc/self/exe" {
        crate::user::with_current(|program| String::from(crate::linux_path::shown(&program.path))).unwrap_or(linux)
    } else {
        linux
    };
    let cred = crate::user::credentials();
    let mut path = crate::linux_path::resolve(&linux, cred);
    let exists = matches!(crate::fs::resolve_as(cred, &path, Access::NONE), Some(Ok(_)));
    if flags & O_CREAT != 0 && flags & O_EXCL != 0 && exists {
        return -e::EEXIST;
    }
    // Новый файл ложится туда же, куда `mkdir` кладёт новый каталог (фаза
    // 71i): иначе файл в только что созданном каталоге профиля искался бы
    // не там, где каталог.
    if flags & O_CREAT != 0 && !exists {
        path = fsops::place(&linux);
    }
    let mut native_flags = 0;
    if flags & O_ACCMODE != 0 {
        native_flags |= user_abi::O_WRITE;
    }
    if flags & O_CREAT != 0 {
        native_flags |= user_abi::O_CREATE;
    }
    if flags & O_TRUNC != 0 {
        native_flags |= user_abi::O_TRUNC;
    }
    let fd = match crate::user::files::open_in_current(cred, &path, native_flags) {
        Some(Ok(fd)) => fd,
        Some(Err(err)) => return file_errno(err),
        None => return -e::ESRCH,
    };
    let kind = crate::user::with_current(|program| program.files.describe(fd).map(|info| info.kind));
    let directory = matches!(kind, Some(Ok(FdKind::Directory)));
    if flags & O_DIRECTORY != 0 && !directory {
        crate::user::with_current(|program| program.files.close(fd));
        return -e::ENOTDIR;
    }
    if flags & O_CLOEXEC != 0 {
        crate::user::with_current(|program| program.files.set_cloexec(fd, true));
    }
    // A new file gets the asked mode less the umask (29.11): npm (node-tar)
    // unpacks programs with `open(O_CREAT, 0755)` and no chmod after - the
    // native Codex binary got no x bit, and its `execve` answered EACCES.
    // 14.12: the umask is the program's own (`umask(077)` + `open(0644)` of
    // ssh-keygen must give 0600; a fixed 022 gave 0644, and ssh refused the
    // key as "UNPROTECTED PRIVATE KEY FILE").
    if flags & O_CREAT != 0 && !exists && !directory {
        if let Some(Ok(node)) = crate::user::with_current(|program| program.files.file_or_dir(fd)) {
            let _ = crate::fs::chmod_node(cred, &*node, (mode as u16) & 0o777 & !current_umask());
        }
    }
    // `O_APPEND` (фаза 74): запись — в конец файла.
    const O_APPEND: usize = 0o2000;
    if flags & O_APPEND != 0 {
        crate::user::with_current(|program| program.files.set_append(fd, true));
    }
    // Names of libraries for the diagnostic lines (24.11.2026, hw-log17).
    // And of anything opened with `O_PATH` (29.11): that is how `realpath`
    // of Bun asks for a path, through `/proc/self/fd/N` ([`fd_link`]).
    const O_PATH: usize = 0o10_000_000;
    if !directory && (mapnames::wanted(&linux) || flags & O_PATH != 0) {
        crate::user::with_current(|program| {
            if let Ok(node) = program.files.file_or_dir(fd) {
                mapnames::remember(&node, &linux);
            }
        });
    }
    if directory {
        crate::user::with_current(|program| {
            if let Ok(node) = program.files.file_or_dir(fd) {
                remember_dir(&node, &linux);
            }
        });
        // Ссылки каталога (22.12): до того `getdents` их не показывал, и
        // `ls`, `find -type l`, `rm -rf` их не видели.
        let names = links::children(&linux);
        crate::user::with_current(|program| {
            program.files.add_links(fd, names);
            program.linux_dirs.retain(|(other, _)| *other != fd);
            program.linux_dirs.push((fd, linux));
        });
    }
    fd as i64
}

/// Пути каталогов по их узлам (фаза 71j): дескриптор каталога, пришедший
/// через `dup` или `SCM_RIGHTS` (wineserver отдаёт клиентам Wine каталоги
/// так), в `linux_dirs` процесса не записан — путь находится по узлу.
static DIR_PATHS: crate::sync::Mutex<Vec<(alloc::sync::Weak<dyn crate::vfs::Node>, String)>> = crate::sync::Mutex::new(Vec::new());

fn remember_dir(node: &alloc::sync::Arc<dyn crate::vfs::Node>, linux: &str) {
    let mut paths = DIR_PATHS.lock();
    paths.retain(|(live, _)| live.strong_count() > 0);
    let key = alloc::sync::Arc::as_ptr(node) as *const ();
    if let Some(entry) = paths.iter_mut().find(|(live, _)| live.as_ptr() as *const () == key) {
        entry.1 = String::from(linux);
        return;
    }
    paths.push((alloc::sync::Arc::downgrade(node), String::from(linux)));
}

/// The target of `/proc/self/fd/N` (also `thread-self` and the own pid):
/// the Linux path the descriptor was opened by (29.11). Bun's `realpath`
/// opens a path with `O_PATH` and reads this link; `ENOENT` made Claude Code
/// say "Path / does not exist" about its working directory and quit.
fn fd_link(path: &str) -> Option<String> {
    let (who, fd) = path.strip_prefix("/proc/")?.split_once("/fd/")?;
    let fd: usize = fd.parse().ok()?;
    let own = crate::user::with_current(|program| program.linux_pid).unwrap_or(0);
    if who != "self" && who != "thread-self" && who.parse::<u32>().ok() != Some(own) {
        return None;
    }
    dir_path(fd).or_else(|| {
        crate::user::with_current(|program| program.files.file_or_dir(fd).ok().and_then(|node| mapnames::name_of(&node)))
            .flatten()
    })
}

/// Путь Linux каталога, открытого дескриптором `fd` этой программы: свой
/// (`linux_dirs`) или по узлу ([`DIR_PATHS`]).
fn dir_path(fd: usize) -> Option<String> {
    crate::user::with_current(|program| {
        if let Some((_, path)) = program.linux_dirs.iter().find(|(other, _)| *other == fd) {
            return Some(path.clone());
        }
        let node = program.files.file_or_dir(fd).ok()?;
        if node.metadata().kind != NodeKind::Directory {
            return None;
        }
        let key = alloc::sync::Arc::as_ptr(&node) as *const ();
        DIR_PATHS.lock().iter().find(|(live, _)| live.as_ptr() as *const () == key).map(|(_, path)| path.clone())
    })
    .flatten()
}

/// `struct stat` Linux x86-64 — 144 байта.
#[repr(C)]
#[derive(Default)]
struct LinuxStat {
    dev: u64,
    ino: u64,
    nlink: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    _pad0: u32,
    rdev: u64,
    size: i64,
    blksize: i64,
    blocks: i64,
    atime: [i64; 2],
    mtime: [i64; 2],
    ctime: [i64; 2],
    _reserved: [i64; 3],
}

/// Биты вида файла в `st_mode`.
const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;
const S_IFIFO: u32 = 0o010_000;
const S_IFCHR: u32 = 0o020_000;
const S_IFSOCK: u32 = 0o140_000;
const S_IFLNK: u32 = 0o120_000;

/// Записать `struct stat` в память программы.
fn put_stat(out: usize, kind: u32, mode: u16, uid: u32, gid: u32, size: u64, mtime: u32, ino: u64) -> i64 {
    put_stat_times(out, kind, mode, uid, gid, size, crate::vfs::Times { mtime, atime: mtime, ctime: mtime }, ino)
}

/// `struct stat` with the three times of a file apart (27.11: access,
/// modification, status change — `Node::times`; whole seconds).
#[allow(clippy::too_many_arguments)]
fn put_stat_times(out: usize, kind: u32, mode: u16, uid: u32, gid: u32, size: u64, times: crate::vfs::Times, ino: u64) -> i64 {
    if out % 8 != 0 || !space::user_can(out, size_of::<LinuxStat>(), PageFlags::WRITE) {
        return -e::EFAULT;
    }
    let value = LinuxStat {
        // Номер узла — не ноль: утилиты сравнивают пары (dev, ino), и нули у
        // всех сделали бы все файлы одним. Настоящих номеров ядро не отдаёт;
        // вместо них — свёртка пути (`ino_of`).
        dev: 1,
        ino: ino.max(1),
        nlink: if kind == S_IFDIR { 2 } else { 1 },
        mode: kind | (u32::from(mode) & 0o7777),
        uid,
        gid,
        // Номер устройства — у символьных разный (фаза 71j): Wine глушит весь
        // свой отладочный вывод, если `st_rdev` stderr совпал с `/dev/null`,
        // а у нас он был нулём у всех.
        rdev: if kind == S_IFCHR { ino.max(1) } else { 0 },
        size: size as i64,
        blksize: 4096,
        blocks: size.div_ceil(512) as i64,
        atime: [i64::from(times.atime), 0],
        mtime: [i64::from(times.mtime), 0],
        ctime: [i64::from(times.ctime), 0],
        ..LinuxStat::default()
    };
    // SAFETY: буфер проверен на запись `LinuxStat` целиком.
    unsafe { core::ptr::write(out as *mut LinuxStat, value) };
    0
}

/// «Номер узла» по пути: FNV-1a. Одинаков у одного файла при каждом вызове,
/// разный у разных — большего утилитам от него не нужно.
fn ino_of(path: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Номер узла по самому файлу (фаза 74): номер inode и том в старших битах.
/// Один и тот же у `stat` по пути и у `fstat` открытого — по нему `rm -rf`
/// и `ls -R` (fts) проверяют, что спустились в тот каталог, который видели.
fn ino_of_node(node: &dyn crate::vfs::Node) -> Option<u64> {
    let (volume, number) = node.file_id()?;
    Some((((volume >> 4) as u64 & 0xffff) << 32) | number)
}

/// `stat` (`follow`) и `lstat` по пути.
fn stat_path(dir: usize, ptr: usize, out: usize, follow: bool) -> i64 {
    let linux = match linux_path(dir, ptr) {
        Ok(path) => path,
        Err(err) => return err,
    };
    // Символическая ссылка (фаза 71i): `lstat` — она сама, `stat` — то, на
    // что она указывает.
    if let Some(text) = links::target(&linux) {
        if !follow {
            return put_stat(out, S_IFLNK, 0o777, 0, 0, text.len() as u64, 0, ino_of(&linux));
        }
    }
    // Links of the gamepads' sysfs (24.11.2026).
    if let Some(text) = evdev::link(&linux) {
        if !follow {
            return put_stat(out, S_IFLNK, 0o777, 0, 0, text.len() as u64, 0, ino_of(&linux));
        }
    }
    let linux = evdev::resolve(&linux).unwrap_or(linux);
    let mut linux = links::follow(&linux);
    // `/proc/self/exe` — ссылка на файл программы (фаза 71j): `realpath`
    // glibc идёт по ней, только если `lstat` назвал её ссылкой, — иначе
    // wineserver искал свои `nls` в `/proc/self/../share/wine`.
    if linux == "/proc/self/exe" {
        let exe = crate::user::with_current(|program| String::from(crate::linux_path::shown(&program.path))).unwrap_or_default();
        if !follow {
            return put_stat(out, S_IFLNK, 0o777, 0, 0, exe.len() as u64, 0, ino_of(&linux));
        }
        if !exe.is_empty() {
            linux = exe;
        }
    }
    // `/proc/self/fd/N` — ссылка на открытое; `stat` идёт по ней, то есть
    // это `fstat` дескриптора (фаза 71h: песочница Chromium так проверяет
    // открытые дескрипторы). `/proc/self/task/<tid>` — каталог потока.
    if let Some(number) = linux.strip_prefix("/proc/self/fd/") {
        return match number.parse::<usize>() {
            Ok(fd) => fstat(fd, out),
            Err(_) => -e::ENOENT,
        };
    }
    if let Some(tid) = linux.strip_prefix("/proc/self/task/") {
        // Только живой поток этого процесса: песочница Chromium, остановив
        // поток, ждёт, когда его каталог исчезнет.
        return match tid.parse::<u32>() {
            Ok(tid) if crate::user::thread_alive(tid) => put_stat(out, S_IFDIR, 0o555, 0, 0, 0, 0, ino_of(&linux)),
            _ => -e::ENOENT,
        };
    }
    if ipc::shm_exists(&linux) {
        return put_stat(out, S_IFREG, 0o600, 0, 0, 0, 0, ino_of(&linux));
    }
    if fossaicap::exists(&linux) || fossainote::exists(&linux) || fossaisdk::exists(&linux) {
        return put_stat(out, S_IFCHR, 0o666, 0, 0, 0, 0, ino_of(&linux));
    }
    if snd::exists(&linux) {
        let kind = if linux == "/dev/snd" { S_IFDIR } else { S_IFCHR };
        return put_stat(out, kind, 0o666, 0, 0, 0, 0, ino_of(&linux));
    }
    if ntsync::exists(&linux) {
        return put_stat(out, S_IFCHR, 0o666, 0, 0, 0, 0, ino_of(&linux));
    }
    // Узел DRM: `st_rdev` = 226:128 — по нему libdrm узнаёт устройство.
    if let Some(rdev) = drm::rdev(&linux) {
        return put_stat(out, S_IFCHR, 0o666, 0, 0, 0, 0, rdev);
    }
    if let Some(rdev) = evdev::rdev(&linux) {
        return put_stat(out, S_IFCHR, 0o666, 0, 0, 0, 0, rdev);
    }
    if special::exists(&linux) {
        let kind = if linux.starts_with("/dev/") { S_IFCHR } else { S_IFREG };
        // Настоящие номера Linux у известных устройств (`makedev(1, 3)` …).
        let ino = match linux.as_str() {
            "/dev/null" => 0x103,
            "/dev/zero" => 0x105,
            "/dev/random" => 0x108,
            "/dev/urandom" => 0x109,
            _ => ino_of(&linux),
        };
        return put_stat(out, kind, 0o666, 0, 0, 0, 0, ino);
    }
    if special::is_directory(&linux) || matches!(linux.as_str(), "/dev" | "/sys" | "/dev/shm") {
        let done = put_stat(out, S_IFDIR, 0o555, 0, 0, 0, 0, ino_of(&linux));
        // `/proc/self/task`: ссылок — «.», «..» и по одной на поток. Песочница
        // Chromium считает потоки именно так (фаза 71h).
        if done == 0 && linux == "/proc/self/task" {
            let links = 2 + crate::user::thread_count() as u64;
            // SAFETY: `put_stat` только что записал сюда `struct stat`
            // целиком; `st_nlink` — третье слово.
            unsafe { core::ptr::write_unaligned((out + 16) as *mut u64, links) };
        }
        return done;
    }
    let path = crate::linux_path::resolve(&linux, crate::user::credentials());
    let node = match crate::fs::resolve_as(crate::user::credentials(), &path, Access::NONE) {
        Some(Ok(node)) => node,
        Some(Err(err)) => return vfs_errno(err),
        None => return -e::ENOENT,
    };
    let meta = node.metadata();
    let kind = match meta.kind {
        NodeKind::Directory => S_IFDIR,
        NodeKind::File if ipc::is_listening(&linux) => S_IFSOCK,
        NodeKind::File => S_IFREG,
    };
    let ino = ino_of_node(&*node).unwrap_or_else(|| ino_of(&path));
    put_stat_times(out, kind, meta.mode, meta.uid, meta.gid, meta.size, node.times(), ino)
}

fn fstat(fd: usize, out: usize) -> i64 {
    // Объект слоя Linux (фаза 71e): сокет или «анонимный узел».
    if let Some(Some((object, _))) = crate::user::with_current(|program| program.files.object(fd)) {
        let ino = alloc::sync::Arc::as_ptr(&object) as *const () as usize as u64;
        // Узел DRM — со своим `st_rdev` (`drmGetDevice2` libdrm).
        let ino = drm::object_rdev(&*object).unwrap_or(ino);
        return put_stat(out, object.mode(), 0o600, 0, 0, 0, 0, ino);
    }
    // Стандартный поток — на каком бы номере он ни стоял (фаза 71d): канал
    // запускающего или терминал.
    let standard = crate::user::with_current(|program| {
        program.files.std_target(fd).map(|stream| {
            let piped = match stream {
                0 => program.stdin.is_some(),
                1 => program.stdout.is_some(),
                _ => false,
            };
            (stream, piped)
        })
    });
    if let Some(Some((stream, piped))) = standard {
        return if piped {
            put_stat(out, S_IFIFO, 0o600, 0, 0, 0, 0, 0x100 + stream as u64)
        } else {
            put_stat(out, S_IFCHR, 0o620, 0, 0, 0, 0, 0x100 + stream as u64)
        };
    }
    match crate::user::with_current(|program| program.files.describe(fd)) {
        Some(Ok(info)) => {
            let kind = match info.kind {
                FdKind::File => S_IFREG,
                FdKind::Directory => S_IFDIR,
                FdKind::Pipe => S_IFIFO,
                FdKind::Socket => S_IFSOCK,
                // Объекты отвечают выше; сюда не доходят.
                FdKind::Object => 0,
            };
            // Номер узла — по самому открытому файлу, а не по номеру
            // дескриптора: `ld.so` узнаёт уже загруженную библиотеку по паре
            // (dev, ino), и `libc.so.6`, открытая под тем же номером 3, что до
            // неё `libselinux.so.1`, сошла бы за неё (первый прогон `ls`, 71b).
            // Times of the file itself (27.11: `fstat` answered 0 — 1970 for
            // `ls -l` of an open file, `make` and `tar` comparing dates).
            let mut times = crate::vfs::Times::default();
            let ino = match crate::user::with_current(|program| program.files.file_or_dir(fd)) {
                // Разделяемая память — по самому объекту памяти (фаза 71h):
                // Chromium открывает `/dev/shm/имя` дважды и сверяет номера.
                // Файл и каталог тома — по номеру inode, как `stat` по пути.
                Some(Ok(node)) => match node.shared_memory() {
                    Some(mem) => alloc::sync::Arc::as_ptr(&mem) as usize as u64,
                    None => {
                        times = node.times();
                        ino_of_node(&*node).unwrap_or(alloc::sync::Arc::as_ptr(&node) as *const () as usize as u64)
                    }
                },
                _ => 0x1000 + fd as u64,
            };
            put_stat_times(out, kind, info.mode, info.uid, info.gid, info.size, times, ino)
        }
        Some(Err(err)) => file_errno(err),
        None => -e::ESRCH,
    }
}

/// `pread64(fd, buf, count, offset)` — чтение с места, не двигая позицию.
fn pread(fd: usize, buf: usize, count: usize, offset: usize) -> i64 {
    const CHUNK: usize = 64 * 1024;
    if !space::user_can(buf, count, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    let node = match crate::user::with_current(|program| program.files.node(fd)) {
        Some(Ok(node)) => node,
        Some(Err(err)) => return file_errno(err),
        None => return -e::ESRCH,
    };
    if node.metadata().kind == NodeKind::Directory {
        return -e::EISDIR;
    }
    let mut chunk = Vec::new();
    if chunk.try_reserve_exact(CHUNK.min(count)).is_err() {
        return -e::ENOMEM;
    }
    chunk.resize(CHUNK.min(count), 0);
    let mut done = 0;
    while done < count {
        let want = (count - done).min(CHUNK);
        let got = match node.read_at((offset + done) as u64, &mut chunk[..want]) {
            Ok(got) => got,
            Err(err) if done == 0 => return vfs_errno(err),
            Err(_) => break,
        };
        // SAFETY: весь буфер программы проверен на запись выше.
        unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), (buf + done) as *mut u8, got) };
        done += got;
        if got < want {
            break;
        }
    }
    done as i64
}

/// `access(path, mode)`: `F_OK` — есть ли путь; `R_OK`, `W_OK`, `X_OK` —
/// по праву каждое.
fn access(dir: usize, ptr: usize, mode: usize) -> i64 {
    let linux = match linux_path(dir, ptr) {
        Ok(path) => path,
        Err(err) => return err,
    };
    // `/dev/fossai-capture` (24.11): `[ -r … ]` сценария `fossai-obs`.
    if special::exists(&linux) || fossaicap::exists(&linux) || fossainote::exists(&linux) || fossaisdk::exists(&linux) {
        return 0;
    }
    let path = crate::linux_path::resolve(&linux, crate::user::credentials());
    let cred = crate::user::credentials();
    let mut wants = [Access::NONE; 4];
    let mut count = 1;
    for (bit, want) in [(4, Access::READ), (2, Access::WRITE), (1, Access::SEARCH)] {
        if mode & bit != 0 {
            wants[count] = want;
            count += 1;
        }
    }
    for want in &wants[..count] {
        match crate::fs::resolve_as(cred, &path, *want) {
            Some(Ok(_)) => {}
            Some(Err(err)) => return vfs_errno(err),
            None => return -e::ENOENT,
        }
    }
    0
}

/// `getdents64(fd, buf, count)`: записи `linux_dirent64` по одной из
/// перечисления каталога, пока помещается ещё одна самая длинная.
fn getdents(fd: usize, buf: usize, count: usize) -> i64 {
    /// Самая длинная запись: 19 байт заголовка, имя до 255 и ноль, по 8.
    const LONGEST: usize = 280;
    if !space::user_can(buf, count, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    if count < LONGEST {
        return -e::EINVAL;
    }
    let mut written = 0;
    while count - written >= LONGEST {
        let entry = match crate::user::with_current(|program| program.files.next_entry(fd)) {
            Some(Ok(Some(entry))) => entry,
            Some(Ok(None)) => break,
            Some(Err(err)) if written == 0 => return file_errno(err),
            _ => break,
        };
        let name = entry.name.as_bytes();
        let name = &name[..name.len().min(255)];
        let reclen = (19 + name.len() + 1).next_multiple_of(8);
        // Ссылка таблицы (22.12, `links::children`) — `DT_LNK`.
        let kind: u8 = match entry.kind {
            _ if u32::from(entry.mode) & 0o170_000 == user_abi::MODE_SYMLINK => 10,
            NodeKind::Directory => 4,
            NodeKind::File => 8,
        };
        let at = buf + written;
        // SAFETY: место под запись проверено (`LONGEST` в остатке буфера).
        unsafe {
            core::ptr::write_bytes(at as *mut u8, 0, reclen);
            core::ptr::write_unaligned(at as *mut u64, ino_of(&entry.name));
            core::ptr::write_unaligned((at + 8) as *mut i64, (written + reclen) as i64);
            core::ptr::write_unaligned((at + 16) as *mut u16, reclen as u16);
            core::ptr::write((at + 18) as *mut u8, kind);
            core::ptr::copy_nonoverlapping(name.as_ptr(), (at + 19) as *mut u8, name.len());
        }
        written += reclen;
    }
    written as i64
}

/// `getcwd(buf, size)`: ответ — длина с завершающим нулём.
fn getcwd(buf: usize, size: usize) -> i64 {
    let cwd = crate::user::with_current(|program| program.linux_cwd.clone()).unwrap_or_else(|| String::from("/"));
    if size < cwd.len() + 1 {
        return -e::ERANGE;
    }
    if !space::user_can(buf, cwd.len() + 1, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    // SAFETY: проверено строкой выше.
    unsafe {
        core::ptr::copy_nonoverlapping(cwd.as_ptr(), buf as *mut u8, cwd.len());
        core::ptr::write((buf + cwd.len()) as *mut u8, 0);
    }
    (cwd.len() + 1) as i64
}

fn chdir(ptr: usize) -> i64 {
    let path = match linux_path(AT_FDCWD, ptr) {
        Ok(path) => path,
        Err(err) => return err,
    };
    let full = crate::linux_path::resolve(&path, crate::user::credentials());
    match crate::fs::resolve_as(crate::user::credentials(), &full, Access::SEARCH) {
        Some(Ok(node)) if node.metadata().kind == NodeKind::Directory => {
            crate::user::with_current(|program| program.linux_cwd = path);
            0
        }
        Some(Ok(_)) => -e::ENOTDIR,
        Some(Err(err)) => vfs_errno(err),
        None => -e::ENOENT,
    }
}

/// `fchdir` — в каталог, открытый дескриптором (фаза 71i: `mkdir -p`
/// coreutils идёт по пути так); его путь запомнил `openat`.
fn fchdir(fd: usize) -> i64 {
    let found = dir_path(fd);
    let answer = crate::user::with_current(|program| match found {
        Some(path) => {
            program.linux_cwd = path;
            0
        }
        None if program.files.is_open(fd) => -e::ENOTDIR,
        None => -e::EBADF,
    });
    answer.unwrap_or(-e::ESRCH)
}

/// `readlink`: ссылок в системе нет, кроме `/proc/self/exe` — путь программы.
fn readlink(dir: usize, ptr: usize, buf: usize, size: usize) -> i64 {
    let path = match linux_path(dir, ptr) {
        Ok(path) => path,
        Err(err) => return err,
    };
    if let Some(answer) = links::read(&path, buf, size) {
        return answer;
    }
    // Ссылки sysfs узла DRM (`…/device/subsystem` → `…/bus/pci`).
    if let Some(answer) = drm::readlink(&path, buf, size) {
        return answer;
    }
    if let Some(answer) = evdev::readlink(&path, buf, size) {
        return answer;
    }
    if let Some(target) = fd_link(&path) {
        let len = target.len().min(size);
        if !space::user_can(buf, len, PageFlags::WRITE) {
            return -e::EFAULT;
        }
        // SAFETY: проверено строкой выше.
        unsafe { core::ptr::copy_nonoverlapping(target.as_ptr(), buf as *mut u8, len) };
        return len as i64;
    }
    if path == "/proc/self/exe" {
        let exe = crate::user::with_current(|program| String::from(crate::linux_path::shown(&program.path)))
            .unwrap_or_default();
        let len = exe.len().min(size);
        if !space::user_can(buf, len, PageFlags::WRITE) {
            return -e::EFAULT;
        }
        // SAFETY: проверено строкой выше.
        unsafe { core::ptr::copy_nonoverlapping(exe.as_ptr(), buf as *mut u8, len) };
        return len as i64;
    }
    // Особые узлы (`/proc`, `/proc/self`, `/dev/null` …) есть, но не ссылки:
    // `realpath` glibc спрашивает `readlink` о каждом шаге пути и на `ENOENT`
    // сдаётся (фаза 71j: wineserver не находил свои `nls`).
    if special::exists(&path) || special::is_directory(&path) || matches!(path.as_str(), "/proc" | "/dev" | "/sys" | "/dev/shm") {
        return -e::EINVAL;
    }
    let full = crate::linux_path::resolve(&path, crate::user::credentials());
    match crate::fs::resolve_as(crate::user::credentials(), &full, Access::NONE) {
        // Есть, но не ссылка — так и отвечает Linux.
        Some(Ok(_)) => -e::EINVAL,
        Some(Err(err)) => vfs_errno(err),
        None => -e::ENOENT,
    }
}

/// `fcntl`: копия дескриптора, `FD_CLOEXEC` (фаза 71d) и «не ждать».
unsafe fn fcntl(fd: usize, cmd: usize, arg: usize) -> i64 {
    const F_DUPFD: usize = 0;
    const F_GETFD: usize = 1;
    const F_SETFD: usize = 2;
    const F_GETFL: usize = 3;
    const F_SETFL: usize = 4;
    const F_DUPFD_CLOEXEC: usize = 1030;
    const F_ADD_SEALS: usize = 1033;
    const F_GET_SEALS: usize = 1034;
    const F_GETLK: usize = 5;
    const F_SETLK: usize = 6;
    const F_SETLKW: usize = 7;
    const F_OFD_GETLK: usize = 36;
    const F_OFD_SETLK: usize = 37;
    const F_OFD_SETLKW: usize = 38;
    const FD_CLOEXEC: usize = 1;
    const O_NONBLOCK: usize = 0o4000;
    if matches!(cmd, F_GETLK | F_SETLK | F_SETLKW | F_OFD_GETLK | F_OFD_SETLK | F_OFD_SETLKW) {
        // SAFETY: адрес `struct flock` проверяет сам `fcntl_lock`.
        return unsafe { fcntl_lock(fd, cmd, arg) };
    }
    // Asked before the process lock: `isatty` takes it itself.
    // SAFETY: the contract of `syscall`.
    let tty = matches!(cmd, F_GETFL | F_SETFL) && unsafe { native(SYS_ISATTY, fd, 0, 0) } > 0;
    let result = crate::user::with_current(|program| {
        let files = &mut program.files;
        match cmd {
            F_DUPFD | F_DUPFD_CLOEXEC => {
                let copy = files.dup_from(fd, arg)?;
                files.set_cloexec(copy, cmd == F_DUPFD_CLOEXEC);
                Ok(copy as i64)
            }
            F_GETFD => Ok(if files.cloexec(fd)? { FD_CLOEXEC as i64 } else { 0 }),
            F_SETFD => {
                files.cloexec(fd)?;
                files.set_cloexec(fd, arg & FD_CLOEXEC != 0);
                Ok(0)
            }
            // Чтение и запись — `O_RDWR`; у ждущего канала — без `O_NONBLOCK`.
            // Режим доступа — как открыт (фаза 71h: Chromium проверяет, что
            // дескриптор «только на чтение» разделяемой памяти и правда такой).
            F_GETFL => {
                files.cloexec(fd)?;
                let nonblock = (files.describe(fd).is_ok_and(|info| info.kind == FdKind::Pipe) && files.nonblock(fd)?)
                    || (tty && crate::tty::nonblock());
                let access = files.access_mode(fd)? as i64;
                let append = if files.append(fd) { 0o2000 } else { 0 };
                Ok(if nonblock { access | O_NONBLOCK as i64 | append } else { access | append })
            }
            // Печати `memfd`: принимаются и не держатся — запрет, которого
            // никто не нарушает, ничего не стоит не проверять.
            F_ADD_SEALS => files.cloexec(fd).map(|_| 0),
            F_GET_SEALS => files.cloexec(fd).map(|_| 0),
            // Блокировки записей — ниже, в `fcntl_lock` (08.11.2026: до этого
            // всякая удавалась, и два процесса писали одну базу SQLite).
            F_GETLK | F_SETLK | F_SETLKW | F_OFD_GETLK | F_OFD_SETLK | F_OFD_SETLKW => Ok(0),
            F_SETFL => {
                files.cloexec(fd)?;
                // The terminal (29.11: Codex sets `O_NONBLOCK` on a `dup` of
                // fd 0 and read 0 - "end of input" - instead of `EAGAIN`):
                // one open terminal for all its descriptors, as in Linux.
                if tty {
                    crate::tty::set_nonblock(arg & O_NONBLOCK != 0);
                }
                files.set_nonblock(fd, arg & O_NONBLOCK != 0)?;
                files.set_append(fd, arg & 0o2000 != 0)?;
                Ok(0)
            }
            _ => Ok(-e::EINVAL),
        }
    });
    match result {
        Some(Ok(answer)) => answer,
        Some(Err(err)) => file_errno(err),
        None => -e::ESRCH,
    }
}

/// `fcntl` `F_GETLK`/`F_SETLK`/`F_SETLKW` и `F_OFD_*` (08.11.2026): та же
/// таблица ядра, что у родных программ (`crate::fs::locks`).
///
/// `struct flock` (x86-64 и AArch64 одинаково, 32 байта): `i16 l_type`
/// (`F_RDLCK` 0, `F_WRLCK` 1, `F_UNLCK` 2), `i16 l_whence`, `i64 l_start` (8),
/// `i64 l_len` (16), `i32 l_pid` (24). Память программы читается до её замка и
/// пишется после: подгрузка страницы в `user_can` берёт тот же замок, и поток
/// ждал бы сам себя (Chromium, «Restore pages» через SQLite). Ждущий `SETLKW`
/// спит на `io_events` и прерывается сигналом (`EINTR`).
unsafe fn fcntl_lock(fd: usize, cmd: usize, arg: usize) -> i64 {
    use crate::fs::locks::{Kind, EOF};
    use crate::user::files::{LockScope, Whence};
    const F_GETLK: usize = 5;
    const F_SETLKW: usize = 7;
    const F_OFD_GETLK: usize = 36;
    const F_OFD_SETLKW: usize = 38;
    if !space::user_can(arg, 32, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    let at = arg as *const u8;
    // SAFETY: 32 байта по `arg` проверены строкой выше.
    let (l_type, whence, l_start, l_len, l_pid) = unsafe {
        (
            core::ptr::read_unaligned(at as *const i16),
            core::ptr::read_unaligned(at.add(2) as *const i16),
            core::ptr::read_unaligned(at.add(8) as *const i64),
            core::ptr::read_unaligned(at.add(16) as *const i64),
            core::ptr::read_unaligned(at.add(24) as *const i32),
        )
    };
    let ofd = cmd >= F_OFD_GETLK;
    if ofd && l_pid != 0 {
        return -e::EINVAL;
    }
    let kind = match l_type {
        0 => Some(Kind::Read),
        1 => Some(Kind::Write),
        2 => None,
        _ => return -e::EINVAL,
    };
    let query = cmd == F_GETLK || cmd == F_OFD_GETLK;
    if query && kind.is_none() {
        return -e::EINVAL;
    }
    let wait = (cmd == F_SETLKW || cmd == F_OFD_SETLKW) && kind.is_some();
    let scope = if ofd { LockScope::Open } else { LockScope::Process };
    loop {
        let seen = crate::io_events::generation();
        let result = crate::user::with_current(|program| {
            let pid = program.linux_pid as i32;
            let files = &mut program.files;
            // Начало — от начала файла; длина < 0 — диапазон до `l_start`.
            let base = match whence {
                0 => 0i64,
                1 => files.seek(fd, 0, Whence::Current)? as i64,
                2 => files.describe(fd)?.size as i64,
                _ => return Ok(Err(-e::EINVAL)),
            };
            let mut start = base.saturating_add(l_start);
            let mut len = l_len;
            if len < 0 {
                start = start.saturating_add(len);
                len = len.saturating_neg();
            }
            if start < 0 {
                return Ok(Err(-e::EINVAL));
            }
            let Some((start, end)) = filelocks::range(start as u64, len as u64) else {
                return Ok(Err(-e::EOVERFLOW));
            };
            files.lock(fd, scope, query, kind, start, end, pid).map(|busy| Ok((busy, start, end)))
        });
        let (busy, start, end) = match result {
            None => return -e::ESRCH,
            Some(Err(err)) => return file_errno(err),
            Some(Ok(Err(code))) => return code,
            Some(Ok(Ok(answer))) => answer,
        };
        if query {
            let (l_type, l_start, l_len, l_pid) = match busy {
                None => (2i16, start, if end == EOF { 0 } else { end - start }, 0i32),
                Some(l) => {
                    let (s, n) = filelocks::to_len(l.start, l.end);
                    (if l.kind == Kind::Write { 1 } else { 0 }, s, n, l.pid)
                }
            };
            if !space::user_can(arg, 32, PageFlags::WRITE) {
                return -e::EFAULT;
            }
            let out = arg as *mut u8;
            // SAFETY: проверено строкой выше.
            unsafe {
                core::ptr::write_unaligned(out as *mut i16, l_type);
                core::ptr::write_unaligned(out.add(2) as *mut i16, 0);
                core::ptr::write_unaligned(out.add(8) as *mut i64, l_start as i64);
                core::ptr::write_unaligned(out.add(16) as *mut i64, l_len as i64);
                core::ptr::write_unaligned(out.add(24) as *mut i32, l_pid);
            }
            return 0;
        }
        if busy.is_none() {
            return 0;
        }
        if !wait {
            return -e::EAGAIN;
        }
        if signal::pending() || crate::user::kill_pending() {
            return -e::EINTR;
        }
        crate::io_events::wait(seen, Some(crate::time::uptime_ms() + 250));
    }
}

/// `flock(2)` (08.11.2026): весь файл, владелец — открытый файл, своё
/// пространство (с `fcntl` не пересекается). `LOCK_SH` 1, `LOCK_EX` 2,
/// `LOCK_NB` 4, `LOCK_UN` 8.
fn flock(fd: usize, operation: usize) -> i64 {
    use crate::fs::locks::{Kind, EOF};
    use crate::user::files::LockScope;
    let kind = match operation & !4 {
        1 => Some(Kind::Read),
        2 => Some(Kind::Write),
        8 => None,
        _ => return -e::EINVAL,
    };
    let wait = operation & 4 == 0 && kind.is_some();
    loop {
        let seen = crate::io_events::generation();
        let result =
            crate::user::with_current(|program| program.files.lock(fd, LockScope::Flock, false, kind, 0, EOF, -1));
        match result {
            None => return -e::ESRCH,
            Some(Err(err)) => return file_errno(err),
            Some(Ok(None)) => return 0,
            Some(Ok(Some(_))) if !wait => return -e::EWOULDBLOCK,
            Some(Ok(Some(_))) => {}
        }
        if signal::pending() || crate::user::kill_pending() {
            return -e::EINTR;
        }
        crate::io_events::wait(seen, Some(crate::time::uptime_ms() + 250));
    }
}

fn zero_out(ptr: usize, len: usize) -> i64 {
    if !space::user_can(ptr, len, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    // SAFETY: проверено строкой выше.
    unsafe { core::ptr::write_bytes(ptr as *mut u8, 0, len) };
    0
}

fn gettimeofday(out: usize) -> i64 {
    if out == 0 {
        return 0;
    }
    if !space::user_can(out, 16, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    let seconds = crate::time::now_unix().unwrap_or(0);
    let micros = (crate::time::uptime_ns() % 1_000_000_000) / 1000;
    // SAFETY: проверено строкой выше.
    unsafe { core::ptr::write_unaligned(out as *mut [u64; 2], [seconds, micros]) };
    0
}

fn time(out: usize) -> i64 {
    let seconds = crate::time::now_unix().unwrap_or(0);
    if out != 0 {
        if !space::user_can(out, 8, PageFlags::WRITE) {
            return -e::EFAULT;
        }
        // SAFETY: проверено строкой выше.
        unsafe { core::ptr::write_unaligned(out as *mut u64, seconds) };
    }
    seconds as i64
}

/// `sysinfo`: время работы и память машины.
fn sysinfo(out: usize) -> i64 {
    const SIZE: usize = 112;
    if zero_out(out, SIZE) != 0 {
        return -e::EFAULT;
    }
    let frames = crate::mm::frame::stats();
    let uptime = crate::time::uptime_ms() / 1000;
    // SAFETY: буфер проверен и обнулён `zero_out`; смещения — по `struct
    // sysinfo` x86-64: uptime 0, totalram 32, freeram 40, procs 80,
    // mem_unit 104.
    unsafe {
        core::ptr::write_unaligned(out as *mut u64, uptime);
        core::ptr::write_unaligned((out + 32) as *mut u64, (frames.total * crate::mm::PAGE_SIZE) as u64);
        core::ptr::write_unaligned((out + 40) as *mut u64, (frames.free * crate::mm::PAGE_SIZE) as u64);
        core::ptr::write_unaligned((out + 80) as *mut u16, 1);
        core::ptr::write_unaligned((out + 104) as *mut u32, 1);
    }
    0
}

/// `times`: процессорного времени по процессу ядро не считает — нули; ответ —
/// время работы в тиках по 10 мс (`AT_CLKTCK` = 100).
fn times(out: usize) -> i64 {
    if out != 0 {
        if !space::user_can(out, 32, PageFlags::WRITE) {
            return -e::EFAULT;
        }
        // `tms_utime` in clock ticks (100 Hz); the rest zero. The kernel does
        // not split user and system time.
        let ticks = crate::sched::process_cpu_ns() / 10_000_000;
        // SAFETY: checked one line above.
        unsafe { core::ptr::write_unaligned(out as *mut [u64; 4], [ticks, 0, 0, 0]) };
    }
    (crate::time::uptime_ms() / 10) as i64
}

/// `getrusage(who, usage)` (hw-log14): CPU time from the scheduler's
/// lock-free counters - `RUSAGE_SELF` (0) the process (threads sharing the
/// address space), `RUSAGE_THREAD` (1) the calling thread, `RUSAGE_CHILDREN`
/// (-1) zeros. All of it is reported as user time (the kernel does not split
/// user and system). It used to be zeros: D2R/Wine spun on it ~0.9 M times a
/// second waiting for the time to move.
fn getrusage(who: i32, out: usize) -> i64 {
    const SIZE: usize = 144;
    let ns = match who {
        0 => crate::sched::process_cpu_ns(),
        1 => crate::sched::thread_cpu_ns(),
        -1 => 0,
        _ => return -e::EINVAL,
    };
    if !space::user_can(out, SIZE, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    let mut usage = [0u64; SIZE / 8];
    // `ru_utime` - a `timeval`: seconds and microseconds.
    usage[0] = ns / 1_000_000_000;
    usage[1] = ns / 1000 % 1_000_000;
    // SAFETY: checked above.
    unsafe { core::ptr::write_unaligned(out as *mut [u64; SIZE / 8], usage) };
    0
}

/// `writev` — по куску родным `write`.
unsafe fn writev(fd: usize, iov: usize, count: usize) -> i64 {
    if count > 1024 || !space::user_can(iov, count * 16, PageFlags::READ) {
        return -e::EINVAL;
    }
    let mut total = 0i64;
    for index in 0..count {
        // SAFETY: массив `iovec` проверен на чтение выше.
        let (base, len) = unsafe {
            let entry = (iov + index * 16) as *const usize;
            (core::ptr::read_unaligned(entry), core::ptr::read_unaligned(entry.add(1)))
        };
        if len == 0 {
            continue;
        }
        // SAFETY: контракт `syscall`.
        let wrote = unsafe { native(SYS_WRITE, fd, base, len) };
        if wrote < 0 {
            return if total > 0 { total } else { errno(wrote) };
        }
        total += wrote;
        if (wrote as usize) < len {
            break;
        }
    }
    total
}

/// `preadv`/`pwritev` (and the `…2` forms with a place): piece by piece
/// through `pread64`/`pwrite64` at `offset` plus what is already done.
fn vectored_at(fd: usize, iov: usize, count: usize, offset: usize, write: bool) -> i64 {
    if unseekable(fd) {
        return -e::ESPIPE;
    }
    if count > 1024 || !space::user_can(iov, count * 16, PageFlags::READ) {
        return -e::EINVAL;
    }
    if offset > i64::MAX as usize {
        return -e::EINVAL;
    }
    let mut total = 0usize;
    for index in 0..count {
        // SAFETY: the `iovec` array is checked for reading above.
        let (base, len) = unsafe {
            let entry = (iov + index * 16) as *const usize;
            (core::ptr::read_unaligned(entry), core::ptr::read_unaligned(entry.add(1)))
        };
        if len == 0 {
            continue;
        }
        let done = if write { fsops::pwrite(fd, base, len, offset + total) } else { pread(fd, base, len, offset + total) };
        if done < 0 {
            return if total > 0 { total as i64 } else { done };
        }
        total += done as usize;
        if (done as usize) < len {
            break;
        }
    }
    total as i64
}

/// A descriptor without places - a terminal, a pipe, a socket: positional
/// reads and writes on it are `ESPIPE`, as in Linux (29.11). OpenCode (Bun)
/// writes its screen with `pwritev(1, …, 0)`, took `EINVAL` for a failed
/// write and drew nothing; `ESPIPE` sends it to plain `write`.
fn unseekable(fd: usize) -> bool {
    // SAFETY: the contract of `syscall`.
    if unsafe { native(SYS_ISATTY, fd, 0, 0) } > 0 {
        return true;
    }
    matches!(
        crate::user::with_current(|program| program.files.describe(fd).map(|info| info.kind)),
        Some(Ok(FdKind::Pipe | FdKind::Socket))
    )
}

/// `close` of a Linux descriptor: the layer's directory cursor goes with it.
unsafe fn close_fd(fd: usize) -> i64 {
    crate::user::with_current(|program| program.linux_dirs.retain(|(open, _)| *open != fd));
    // SAFETY: the contract of `syscall`.
    errno(unsafe { native(SYS_CLOSE, fd, 0, 0) })
}

/// `close_range(first, last, flags)` (29.11: Bun calls it at its start and
/// glibc's `posix_spawn` in the child): close the open descriptors of the
/// range, or with `CLOSE_RANGE_CLOEXEC` only mark them close-on-exec.
/// `CLOSE_RANGE_UNSHARE` changes nothing here - descriptor tables are never
/// shared between processes.
unsafe fn close_range(first: usize, last: usize, flags: usize) -> i64 {
    const UNSHARE: usize = 2;
    const CLOEXEC: usize = 4;
    const F_SETFD: usize = 2;
    const FD_CLOEXEC: usize = 1;
    if first > last || flags & !(UNSHARE | CLOEXEC) != 0 {
        return -e::EINVAL;
    }
    let open = crate::user::with_current(|program| {
        (first..=last.min(1024 + 3)).filter(|fd| program.files.is_open(*fd)).collect::<Vec<usize>>()
    })
    .unwrap_or_default();
    for fd in open {
        // SAFETY: the contract of `syscall`.
        unsafe {
            if flags & CLOEXEC != 0 {
                fcntl(fd, F_SETFD, FD_CLOEXEC);
            } else {
                close_fd(fd);
            }
        }
    }
    0
}

/// Строки журнала об отказах `mprotect`/`mmap(MAP_FIXED)` — не больше стольких
/// на систему: TrackMania и Chromium делают их тысячами, а отказ, ради которого
/// журнал заведён, обычно один из первых.
const VM_LOG_LIMIT: usize = 64;
/// Отказы по диапазонам меньше этого не пишутся: «большой диапазон» — резерв
/// кучи glibc (64 МиБ), стек потока (8 МиБ), куча Wine; страница-другая —
/// обычные пробы Wine, которые и должны отказывать.
const VM_LOG_MIN_BYTES: usize = 64 * 1024;

/// Строка журнала об отказе работы с памятью (17.11.2026, разбор сбоя
/// TrackMania: был ли отказ у `mprotect`, растящего кучу glibc).
fn vm_log(line: core::fmt::Arguments<'_>) {
    static SHOWN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
    if SHOWN.fetch_add(1, core::sync::atomic::Ordering::Relaxed) < VM_LOG_LIMIT {
        kprintln!("  linux       : {} {line}", crate::sched::current());
    }
}

/// Область программы по адресу — строкой для журнала.
fn describe(addr: usize) -> String {
    crate::user::with_current(|program| program.describe_range(addr, 1)).unwrap_or_default()
}

/// `mprotect`. Дыра в диапазоне — `ENOMEM`, как у Linux (17.11.2026; родной
/// ответ «плохой адрес» переводился в `EFAULT`, которого Linux здесь не даёт
/// никогда). Отказ по большому диапазону — в журнал.
fn mprotect(addr: usize, len: usize, prot: usize) -> i64 {
    // Число областей — под тем же замком, строка журнала — уже без него.
    let result = crate::user::with_current_shared(|program, shared| {
        let result = program.linux_mprotect(addr, len, prot, shared);
        // Вид отказавшей памяти (P5) — строка собирается только при отказе.
        let what = if result.is_err() && len >= VM_LOG_MIN_BYTES { program.describe_range(addr, len) } else { String::new() };
        (result, program.region_count(), what)
    });
    if let Some((Err(err), regions, what)) = &result {
        if len >= VM_LOG_MIN_BYTES {
            vm_log(format_args!("mprotect {addr:#x}+{len:#x} prot {prot:#x} -> {err:?} (regions {regions}: {what})"));
        }
    }
    match result.map(|(result, _, _)| result) {
        Some(Ok(())) => 0,
        Some(Err(crate::user::MmapError::Unmapped)) => -e::ENOMEM,
        Some(Err(err)) => errno(crate::user::syscall::mmap_errno(err)),
        None => -e::ESRCH,
    }
}

/// `mmap`: безымянная память или кусок файла с любыми правами, кроме записи
/// и исполнения сразу; `MAP_FIXED` — ровно по адресу (фаза 71b). Общая
/// запись в файл (`MAP_SHARED` с `PROT_WRITE`) — отказ: в файл отображение не
/// пишет.
fn mmap(addr: usize, len: usize, prot: usize, flags: usize, fd: usize, offset: usize) -> i64 {
    // `int fd` — младшие 32 бита регистра: старшие компилятор вправе оставить
    // любыми (Chromium кладёт туда соседнее значение, фаза 71h).
    let fd = fd as u32 as usize;
    let flags = flags as u32 as usize;
    let prot = prot as u32 as usize;
    const MAP_SHARED: usize = 0x01;
    const MAP_FIXED: usize = 0x10;
    const MAP_ANONYMOUS: usize = 0x20;
    const MAP_FIXED_NOREPLACE: usize = 0x10_0000;
    // Нижняя половина адресов — программам (ядро наверху, 31.10.2026):
    // `MAP_FIXED_NOREPLACE` на занятое — `EEXIST`, как у Linux; подсказка без
    // `MAP_FIXED` исполняется, если место свободно (Wine, Go и `new_heap`
    // glibc просят адреса так). Свободно ли — решает `linux_mmap` под замком
    // программы, в одном заходе с отображением (17.11.2026: проверка
    // отдельным заходом пускала между ними чужой `mmap`, и подсказка
    // становилась `MAP_FIXED` поверх него — см. [`crate::user::Place`]).
    let bytes = len.div_ceil(4096).saturating_mul(4096);
    let place = if flags & MAP_FIXED != 0 {
        Place::Fixed
    } else if flags & MAP_FIXED_NOREPLACE != 0 {
        Place::NoReplace
    } else if addr != 0 && len != 0 {
        Place::Hint
    } else {
        Place::Anywhere
    };
    let fixed = matches!(place, Place::Fixed | Place::NoReplace);
    let shared_flag = flags & MAP_SHARED != 0;
    let mut shared = None;
    let file = if flags & MAP_ANONYMOUS != 0 {
        // Общая безымянная (фаза 71e): видна и ребёнку после `fork`.
        if shared_flag {
            shared = Some((crate::user::shm::SharedMem::new(len as u64), 0));
        }
        None
    } else if let Some(found) = drm::mmap_object(fd, offset as u64, len) {
        // Буфер DRM или dma-buf (NVK, 18.11.2026): кадры буфера.
        match found {
            Ok(mem) => {
                shared = Some(mem);
                None
            }
            Err(err) => return err,
        }
    } else {
        let node = match crate::user::with_current(|program| program.files.node(fd)) {
            Some(Ok(node)) => node,
            Some(Err(err)) => return file_errno(err),
            None => return -e::ESRCH,
        };
        // `memfd` и `/dev/shm` — общими кадрами (фаза 71e).
        match node.shared_memory() {
            Some(mem) if shared_flag => {
                shared = Some((mem, offset as u64));
                None
            }
            // `MAP_PRIVATE` памяти memfd — тоже общими кадрами (12.11): у Linux
            // приватная страница видит записи в файл, пока её не переписали, и
            // Wine на это рассчитывает — сессия `wineserver` (memfd) у
            // клиентов отображена «только чтение, приватно», а сервер пишет в
            // неё объекты. Снимок страниц не видел их вовсе («Failed to get
            // shared session object»). Настоящего копирования при записи здесь
            // нет: запись клиента станет видна всем — как у файлов (фаза 71j).
            Some(mem) if offset % 4096 == 0 => {
                shared = Some((mem, offset as u64));
                None
            }
            // Файл на диске на запись (фаза 71i): разделяемая память с его
            // куском, записанное вернётся в файл (см. `shm`).
            _ if shared_flag && prot & user_abi::PROT_WRITE != 0 => {
                if offset % 4096 != 0 {
                    return -e::EINVAL;
                }
                // Один объект на файл для всех процессов (фаза 71j).
                match crate::user::shm::SharedMem::for_file(node, offset as u64, len, false) {
                    Some(mem) => {
                        shared = Some((mem, offset as u64));
                        None
                    }
                    None => return -e::ENOMEM,
                }
            }
            // Общее чтение файла, открытого на запись, — отказ: отображение
            // берёт снимок страниц и не увидит последующих `pwrite`. SQLite
            // (базы профиля Chromium) читает базу именно так, а пишет мимо — и
            // видела бы старые страницы («Profile error occurred»). На отказ
            // она отвечает чтением через `read`.
            _ if shared_flag
                && crate::user::with_current(|program| program.files.access_mode(fd)).is_some_and(|mode| mode.is_ok_and(|mode| mode != 0)) =>
            {
                // Файл уже отображён на запись кем-то (wineserver — общая
                // память для клиентов Wine, фаза 71j): те же кадры.
                match crate::user::shm::SharedMem::for_file(node, offset as u64, len, true) {
                    Some(mem) if offset % 4096 == 0 => {
                        shared = Some((mem, offset as u64));
                        None
                    }
                    _ => return -e::ENODEV,
                }
            }
            // Общее отображение файла, открытого только на чтение, который
            // кто-то уже отобразил на запись (07.11): клиенты Wine так
            // отображают память сессии wineserver — снимок не видел бы ни
            // записей сервера, ни выросшего файла.
            _ if shared_flag && offset % 4096 == 0 => {
                match crate::user::shm::SharedMem::for_file(alloc::sync::Arc::clone(&node), offset as u64, len, true) {
                    Some(mem) => {
                        shared = Some((mem, offset as u64));
                        None
                    }
                    None => Some((node, offset as u64)),
                }
            }
            // Частное отображение файла, который уже отображён кем-то общим
            // на запись (07.11): клиенты Wine так отображают
            // память wineserver (`MAP_PRIVATE`, чтение и запись) и ждут, что
            // увидят его записи — у Linux частная страница видит файл, пока
            // её не переписали. Снимок не видел ни записей, ни новых страниц.
            // Запись клиента здесь станет видна и серверу: клиенты Wine в эту
            // память не пишут.
            _ if offset % 4096 == 0 => {
                match crate::user::shm::SharedMem::for_file(alloc::sync::Arc::clone(&node), offset as u64, len, true) {
                    Some(mem) => {
                        shared = Some((mem, offset as u64));
                        None
                    }
                    None => Some((node, offset as u64)),
                }
            }
            _ => Some((node, offset as u64)),
        }
    };
    // Выше конца окна программ (1 ТиБ) места нет: Linux на адрес за
    // пределом пространства отвечает `ENOMEM` — так Wine ищет верх адресов
    // и резервирует его кусками (фаза 71j).
    if fixed && addr.checked_add(bytes).is_none_or(|end| end > crate::user::WINDOW_BASE + (1 << 39)) {
        return -e::ENOMEM;
    }
    let result = crate::user::with_current(|program| {
        (program.linux_mmap(addr, len, prot, place, file, shared), program.region_count())
    });
    // `MAP_FIXED` по большому диапазону, которое не прошло, — в журнал
    // (17.11.2026, разбор сбоя TrackMania): без этого не видно, кто и почему
    // не получил своё место. Не больше [`VM_LOG_LIMIT`] строк.
    if let Some((Err(err), regions)) = &result {
        if place == Place::Fixed && bytes >= VM_LOG_MIN_BYTES {
            vm_log(format_args!("mmap(MAP_FIXED) {addr:#x}+{bytes:#x} prot {prot:#x} -> {err:?} (regions {regions})"));
        }
    }
    match result.map(|(result, _)| result) {
        Some(Ok(base)) => base as i64,
        Some(Err(err)) => errno(crate::user::syscall::mmap_errno(err)),
        None => -e::ESRCH,
    }
}

/// `mremap(old, old_size, new_size, flags)` (фаза 71i: сетевая служба
/// Chromium без него выходит). Сжать — снять хвост на месте; вырасти — только
/// с `MREMAP_MAYMOVE`: новая безымянная область, содержимое переносится, старая
/// снимается. Разделяемая память (`memfd`, `/dev/shm`) переносится тем же
/// объектом: новая область отображает его с того же места, копии нет.
fn mremap(old: usize, old_size: usize, new_size: usize, flags: usize) -> i64 {
    const MREMAP_MAYMOVE: usize = 1;
    const PAGE: usize = 4096;
    if old % PAGE != 0 || new_size == 0 || flags & !MREMAP_MAYMOVE != 0 {
        return -e::EINVAL;
    }
    let old_size = old_size.div_ceil(PAGE) * PAGE;
    let new_size = new_size.div_ceil(PAGE) * PAGE;
    if new_size <= old_size {
        if new_size < old_size {
            // SAFETY: контракт `syscall`.
            let done = errno(unsafe { native(SYS_MUNMAP, old + new_size, old_size - new_size, 0) });
            if done < 0 {
                return done;
            }
        }
        return old as i64;
    }
    if flags & MREMAP_MAYMOVE == 0 {
        return -e::ENOMEM;
    }
    // Разделяемая память — тем же объектом: и программа, и сервер Wayland
    // (и второй процесс после `fork`) должны видеть одни кадры. Копия в
    // безымянную память оставляла их без новых записей программы.
    if let Some((mem, offset, writable)) = crate::user::with_current(|program| program.linux_shared_at(old)).flatten() {
        const PROT_READ: usize = 1;
        const PROT_WRITE: usize = 2;
        let prot = if writable { PROT_READ | PROT_WRITE } else { PROT_READ };
        let mapped = crate::user::with_current(|program| program.linux_mmap(0, new_size, prot, Place::Anywhere, None, Some((mem, offset))));
        let new = match mapped {
            Some(Ok(base)) => base,
            Some(Err(err)) => return errno(crate::user::syscall::mmap_errno(err)),
            None => return -e::ESRCH,
        };
        // SAFETY: контракт `syscall`.
        unsafe { native(SYS_MUNMAP, old, old_size, 0) };
        return new as i64;
    }
    if !space::user_can(old, old_size, PageFlags::READ) {
        return -e::EFAULT;
    }
    const PROT_RW: usize = 3;
    const MAP_PRIVATE_ANONYMOUS: usize = 0x22;
    let new = mmap(0, new_size, PROT_RW, MAP_PRIVATE_ANONYMOUS, usize::MAX, 0);
    if new < 0 {
        return new;
    }
    let new = new as usize;
    if !space::user_can(new, old_size, PageFlags::WRITE) {
        return -e::ENOMEM;
    }
    // SAFETY: обе области проверены выше и не пересекаются (новая выдана
    // только что).
    unsafe { core::ptr::copy_nonoverlapping(old as *const u8, new as *mut u8, old_size) };
    // SAFETY: контракт `syscall`.
    unsafe { native(SYS_MUNMAP, old, old_size, 0) };
    new as i64
}

/// `sendfile(out, in, offset, count)` между файлами (фаза 71i: Chromium
/// копирует так файлы профиля). Не файл с обеих сторон — `EINVAL`: так
/// программа узнаёт, что пора копировать чтением и записью.
fn sendfile(out: usize, input: usize, offset_ptr: usize, count: usize) -> i64 {
    copy_range(input, offset_ptr, out, 0, count)
}

/// `copy_file_range(fd_in, off_in, fd_out, off_out, len, flags)` (P10,
/// 18.11.2026): копия куска файла ядром. Без него `cp` coreutils получал
/// `ENOSYS` на каждом файле (1316 раз в журнале TrackMania — копия шаблона
/// префикса Wine в 630 МиБ) и уходил на запасной путь чтением и записью
/// через память программы. Флаги — только ноль; не файл с какой-либо
/// стороны — `EINVAL` (запасной путь `cp` его понимает); один и тот же файл
/// с перекрытием — `EINVAL`, как у Linux.
fn copy_file_range(input: usize, in_ptr: usize, out: usize, out_ptr: usize, count: usize, flags: usize) -> i64 {
    if !COPY_FILE_RANGE_ON.load(core::sync::atomic::Ordering::Relaxed) {
        return -e::ENOSYS;
    }
    if flags != 0 {
        return -e::EINVAL;
    }
    copy_range(input, in_ptr, out, out_ptr, count)
}

/// `copy_file_range` включён (`lxcfr off` — прежний `ENOSYS`, для
/// сравнения).
pub static COPY_FILE_RANGE_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

/// Скопировать до `count` байт из файла `input` в файл `out`. Смещения —
/// указатели на `loff_t` программы (ноль — позиция файла, которая
/// сдвигается). Ответ — сколько скопировано.
fn copy_range(input: usize, in_ptr: usize, out: usize, out_ptr: usize, count: usize) -> i64 {
    const SEEK_SET: usize = 0;
    const SEEK_CUR: usize = 1;
    /// Кусок копии: крупнее, чем у `read`, — копия идёт целиком в ядре.
    const CHUNK: usize = 256 * 1024;
    let nodes = crate::user::with_current(|program| (program.files.node(input), program.files.node(out)));
    let (from, to) = match nodes {
        Some((Ok(from), Ok(to))) => (from, to),
        Some(_) => return -e::EINVAL,
        None => return -e::ESRCH,
    };
    if from.metadata().kind != NodeKind::File || to.metadata().kind != NodeKind::File {
        return -e::EINVAL;
    }
    // Смещение — из памяти программы или позиция дескриптора.
    let offset = |fd: usize, ptr: usize| -> Result<u64, i64> {
        if ptr == 0 {
            // SAFETY: контракт `syscall`.
            let at = errno(unsafe { native(SYS_SEEK, fd, 0, SEEK_CUR) });
            return if at < 0 { Err(-e::EINVAL) } else { Ok(at as u64) };
        }
        if !space::user_can(ptr, 8, PageFlags::WRITE) {
            return Err(-e::EFAULT);
        }
        // SAFETY: проверено строкой выше.
        Ok(unsafe { core::ptr::read_unaligned(ptr as *const u64) })
    };
    let start = match offset(input, in_ptr) {
        Ok(at) => at,
        Err(err) => return err,
    };
    let out_at = match offset(out, out_ptr) {
        Ok(at) => at,
        Err(err) => return err,
    };
    // Тот же файл и куски перекрываются — у Linux `EINVAL`.
    let same = core::ptr::addr_eq(alloc::sync::Arc::as_ptr(&from), alloc::sync::Arc::as_ptr(&to));
    if same && start < out_at.saturating_add(count as u64) && out_at < start.saturating_add(count as u64) {
        return -e::EINVAL;
    }
    let mut buf = Vec::new();
    if buf.try_reserve_exact(CHUNK.min(count.max(1))).is_err() {
        return -e::ENOMEM;
    }
    buf.resize(CHUNK.min(count.max(1)), 0u8);
    let mut done = 0usize;
    while done < count {
        let want = (count - done).min(buf.len());
        let got = match from.read_at(start + done as u64, &mut buf[..want]) {
            Ok(0) => break,
            Ok(got) => got,
            Err(err) if done == 0 => return vfs_errno(err),
            Err(_) => break,
        };
        match to.write_at(out_at + done as u64, &buf[..got]) {
            Ok(0) => break,
            Ok(wrote) => {
                done += wrote;
                if wrote < got {
                    break;
                }
            }
            Err(err) if done == 0 => return vfs_errno(err),
            Err(_) => break,
        }
        // Долгая копия не держит снятие процесса.
        if crate::user::kill_pending() {
            break;
        }
    }
    if out_ptr == 0 {
        // SAFETY: контракт `syscall`.
        unsafe { native(SYS_SEEK, out, out_at as usize + done, SEEK_SET) };
    } else {
        // SAFETY: проверено в `offset`.
        unsafe { core::ptr::write_unaligned(out_ptr as *mut u64, out_at + done as u64) };
    }
    if in_ptr == 0 {
        // SAFETY: контракт `syscall`.
        unsafe { native(SYS_SEEK, input, start as usize + done, SEEK_SET) };
    } else {
        // SAFETY: проверено в `offset`.
        unsafe { core::ptr::write_unaligned(in_ptr as *mut u64, start + done as u64) };
    }
    done as i64
}

/// `madvise`: совет — совет, и не принять его можно всегда, кроме
/// `MADV_DONTNEED`: после него безымянная память читается нулями, и glibc на
/// это рассчитывает (фаза 71i, см. `Program::linux_discard`).
fn madvise(addr: usize, len: usize, advice: usize) -> i64 {
    const MADV_DONTNEED: usize = 4;
    if addr % 4096 != 0 {
        return -e::EINVAL;
    }
    if advice == MADV_DONTNEED {
        crate::user::with_current_shared(|program, shared| program.linux_discard(addr, len, shared));
    }
    0
}

/// `ioctl`: терминалу — `TCGETS` и размер окна, остальным — «не терминал».
unsafe fn ioctl(fd: usize, request: usize, arg: usize) -> i64 {
    const TCGETS: usize = 0x5401;
    const TIOCGWINSZ: usize = 0x5413;
    const FIONREAD: usize = 0x541B;
    const FIONBIO: usize = 0x5421;
    // `/dev/ntsync` — первым: `WAIT_ANY` Wine — самый частый ioctl игры.
    if let Some(answer) = ntsync::ioctl(fd, request, arg) {
        return answer;
    }
    // DRM nouveau, dma-buf, syncobj (NVK, 18.11.2026).
    if let Some(answer) = drm::ioctl(fd, request, arg) {
        return answer;
    }
    // Gamepads `/dev/input/eventN` (24.11.2026).
    if let Some(answer) = evdev::ioctl(fd, request, arg) {
        return answer;
    }
    // Звук ALSA (`/dev/snd`, шаг 7 Proton).
    if let Some(answer) = snd::ioctl(fd, request, arg) {
        return answer;
    }
    if let Some(answer) = fossainote::ioctl(fd, request, arg) {
        return answer;
    }
    if let Some(answer) = fossaisdk::ioctl(fd, request, arg) {
        return answer;
    }
    if let Some(answer) = fossaicap::ioctl(fd, request, arg) {
        return answer;
    }
    // Интерфейсы сети (`SIOCGIF*`) на любом сокете — `nsiproxy.sys` Wine и
    // `if_nametoindex` glibc (16.11.2026).
    if let Some(answer) = netdev::ioctl(fd, request, arg) {
        return answer;
    }
    // Не терминальные: сокеты, каналы, объекты. Без `FIONREAD` Java на каждом
    // чтении сокета получала `ENOTTY` («Inappropriate ioctl for device») и
    // рвала соединение — так Rider терял связь со своей половиной на .NET
    // и не получал шаблоны проектов (01.11). Память программы — вне замка.
    match request {
        FIONREAD => {
            if !space::user_can(arg, 4, PageFlags::WRITE) {
                return -e::EFAULT;
            }
            let count = match crate::user::with_current(|program| program.files.pending(fd)) {
                Some(Ok(count)) => count.min(i32::MAX as usize) as i32,
                Some(Err(err)) => return file_errno(err),
                None => return -e::ESRCH,
            };
            // SAFETY: проверено выше.
            unsafe { core::ptr::write_unaligned(arg as *mut i32, count) };
            return 0;
        }
        FIONBIO => {
            if !space::user_can(arg, 4, PageFlags::READ) {
                return -e::EFAULT;
            }
            // SAFETY: проверено выше.
            let on = unsafe { core::ptr::read_unaligned(arg as *const i32) } != 0;
            // The terminal (29.11): libuv reads it non-blocking through fd 0,
            // crossterm through a `dup` of it.
            // SAFETY: контракт `syscall`.
            if unsafe { native(SYS_ISATTY, fd, 0, 0) } > 0 {
                crate::tty::set_nonblock(on);
                return 0;
            }
            return match crate::user::with_current(|program| program.files.set_nonblock(fd, on)) {
                Some(Ok(())) => 0,
                Some(Err(err)) => file_errno(err),
                None => -e::ESRCH,
            };
        }
        _ => {}
    }
    // SAFETY: контракт `syscall`.
    let tty = unsafe { native(SYS_ISATTY, fd, 0, 0) };
    if tty < 0 {
        return errno(tty);
    }
    if tty == 0 {
        return -e::ENOTTY;
    }
    // Terminal control of TUIs (29.11, AI agents: Node `setRawMode`, Ink,
    // crossterm): set termios, flush, process group, size changes.
    const TCSETS: usize = 0x5402;
    const TCSETSW: usize = 0x5403;
    const TCSETSF: usize = 0x5404;
    const TCSBRK: usize = 0x5409;
    const TCXONC: usize = 0x540A;
    const TCFLSH: usize = 0x540B;
    const TIOCSCTTY: usize = 0x540E;
    const TIOCGPGRP: usize = 0x540F;
    const TIOCSPGRP: usize = 0x5410;
    const TIOCOUTQ: usize = 0x5411;
    const TIOCSWINSZ: usize = 0x5414;
    const TIOCGSID: usize = 0x5429;
    match request {
        TCGETS => {
            // `struct termios` **ядра** Linux — 36 байт: четыре слова флагов,
            // `c_line` и 19 управляющих символов. У glibc своя, на 60, и
            // перекладывает она в неё сама: записать 60 значило бы затереть её
            // буфер на стеке вместе с канарейкой (так и было в первом прогоне
            // 71b — «stack smashing detected» у `echo`). Since 29.11 - the
            // terminal's own termios (`tty::termios`), cooked by default: with
            // zeros libuv took raw mode for the original and "restored" it.
            const KERNEL_TERMIOS: usize = crate::tty::TERMIOS_LEN;
            if !space::user_can(arg, KERNEL_TERMIOS, PageFlags::WRITE) {
                return -e::EFAULT;
            }
            let termios = crate::tty::termios();
            // SAFETY: проверено строкой выше.
            unsafe { core::ptr::copy_nonoverlapping(termios.as_ptr(), arg as *mut u8, KERNEL_TERMIOS) };
            0
        }
        TCSETS | TCSETSW | TCSETSF => {
            if !space::user_can(arg, crate::tty::TERMIOS_LEN, PageFlags::READ) {
                return -e::EFAULT;
            }
            // SAFETY: проверено строкой выше.
            let termios = unsafe { core::ptr::read_unaligned(arg as *const [u8; crate::tty::TERMIOS_LEN]) };
            crate::tty::set_termios(termios, request == TCSETSF);
            0
        }
        TCFLSH => {
            // TCIFLUSH (0) and TCIOFLUSH (2) drop unread input.
            if arg == 0 || arg == 2 {
                crate::tty::flush_input();
            }
            0
        }
        TCSBRK | TCXONC | TIOCSCTTY | TIOCSPGRP | TIOCSWINSZ => 0,
        TIOCGPGRP | TIOCGSID | TIOCOUTQ => {
            if !space::user_can(arg, 4, PageFlags::WRITE) {
                return -e::EFAULT;
            }
            // The foreground group and the session are the program itself.
            let value = if request == TIOCOUTQ { 0 } else { crate::user::with_current(|program| program.linux_pid).unwrap_or(1) as i32 };
            // SAFETY: проверено строкой выше.
            unsafe { core::ptr::write_unaligned(arg as *mut i32, value) };
            0
        }
        TIOCGWINSZ => {
            if !space::user_can(arg, 8, PageFlags::WRITE) {
                return -e::EFAULT;
            }
            // `struct winsize`: строки, столбцы, пиксели — the shell window in
            // cells (29.11; 25x80 when there is no picture).
            let (cols, rows) = crate::ui::shell_size();
            let size: [u16; 4] = if cols == 0 || rows == 0 { [25, 80, 0, 0] } else { [rows.min(999) as u16, cols.min(999) as u16, 0, 0] };
            // SAFETY: проверено строкой выше.
            unsafe { core::ptr::write_unaligned(arg as *mut [u16; 4], size) };
            0
        }
        _ => -e::ENOTTY,
    }
}

/// `nanosleep(req, rem)`: `timespec` Linux — секунды и наносекунды по 64 бита.
unsafe fn nanosleep(req: usize) -> i64 {
    if !space::user_can(req, 16, PageFlags::READ) {
        return -e::EFAULT;
    }
    // SAFETY: проверено строкой выше.
    let [seconds, nanos] = unsafe { core::ptr::read_unaligned(req as *const [u64; 2]) };
    // SAFETY: контракт `syscall`.
    errno(unsafe { native(SYS_NANOSLEEP, seconds as usize, nanos as usize, 0) })
}

/// `clock_gettime`: родной `Timespec` (секунды `u64`, наносекунды `u32` и
/// нулевой `u32`) побайтно совпадает с `timespec` Linux x86-64, и номера часов
/// у обоих одни: 0 — время суток, 1 — монотонные.
unsafe fn clock_gettime(clock: usize, out: usize) -> i64 {
    /// `CLOCK_MONOTONIC_RAW`, `_COARSE`, `BOOTTIME` — те же монотонные.
    const MONOTONIC_LIKE: [usize; 3] = [4, 6, 7];
    /// `CLOCK_REALTIME_COARSE`.
    const REALTIME_COARSE: usize = 5;
    /// `CLOCK_PROCESS_CPUTIME_ID`, `CLOCK_THREAD_CPUTIME_ID`.
    const CPUTIME: [usize; 2] = [2, 3];
    let clock = match clock {
        CLOCK_REALTIME | REALTIME_COARSE => CLOCK_REALTIME,
        CLOCK_MONOTONIC => CLOCK_MONOTONIC,
        other if MONOTONIC_LIKE.contains(&other) => CLOCK_MONOTONIC,
        // Процессорное время (фаза 71h; Chromium меряет им свои задачи) —
        // своего потока; часы другого потока (`pthread_getcpuclockid`,
        // отрицательный номер) и процесса — тоже его: точнее ядро не считает.
        other if CPUTIME.contains(&other) || (other as i32) < 0 => {
            if !space::user_can(out, 16, PageFlags::WRITE) {
                return -e::EFAULT;
            }
            // Nanoseconds without the scheduler lock (hw-log14); the process
            // clock sums its threads.
            let ns = if other == 2 { crate::sched::process_cpu_ns() } else { crate::sched::thread_cpu_ns() };
            // SAFETY: проверено строкой выше.
            unsafe { core::ptr::write_unaligned(out as *mut [u64; 2], [ns / 1_000_000_000, ns % 1_000_000_000]) };
            return 0;
        }
        _ => return -e::EINVAL,
    };
    // SAFETY: контракт `syscall`.
    errno(unsafe { native(SYS_CLOCK, clock, out, 0) })
}

/// `uname`: шесть полей по 65 байт.
fn uname(out: usize) -> i64 {
    const FIELD: usize = 65;
    if !space::user_can(out, FIELD * 6, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    // Версия ядра — такая, какую glibc примет за достаточно новую: она
    // сверяет её со своим минимумом и иначе отказывается работать.
    let host = net::hostname();
    let fields: [&[u8]; 6] = [b"Linux", host.as_bytes(), b"6.1.0-fossai", b"#1 FossAi", b"x86_64", b"(none)"];
    for (index, field) in fields.iter().enumerate() {
        let at = out + index * FIELD;
        // SAFETY: весь буфер проверен на запись выше.
        unsafe {
            core::ptr::write_bytes(at as *mut u8, 0, FIELD);
            core::ptr::copy_nonoverlapping(field.as_ptr(), at as *mut u8, field.len());
        }
    }
    0
}

/// `arch_prctl`: база FS — хранилище потока glibc.
unsafe fn arch_prctl(code: usize, addr: usize) -> i64 {
    const ARCH_SET_GS: usize = 0x1001;
    const ARCH_SET_FS: usize = 0x1002;
    const ARCH_GET_FS: usize = 0x1003;
    const ARCH_GET_GS: usize = 0x1004;
    match code {
        // SAFETY: контракт `syscall`.
        // Как у Linux: только проверка диапазона, без замка планировщика
        // (20.11, Wine без FSGSBASE — сотни тысяч вызовов в секунду).
        ARCH_SET_FS => {
            if addr >= 1 << 47 {
                return -e::EPERM;
            }
            // `fsgsbase off` — и путь по-старому, под замком (A/B на стенде).
            if crate::arch::fsgsbase_advertised(None) {
                crate::sched::set_current_tls_fast(addr as u64);
            } else {
                crate::sched::set_current_tls(addr as u64);
            }
            0
        }
        ARCH_GET_FS => {
            if !space::user_can(addr, 8, PageFlags::WRITE) {
                return -e::EFAULT;
            }
            let base = crate::sched::current_bases().0;
            // SAFETY: проверено строкой выше.
            unsafe { core::ptr::write_unaligned(addr as *mut u64, base as u64) };
            0
        }
        // База GS (фаза 71j): Wine держит в ней TEB. Ядро GS не адресует —
        // заглушка `syscall` меняет базы `swapgs` лишь на две инструкции.
        ARCH_SET_GS => {
            if addr >= 1 << 47 {
                return -e::EPERM;
            }
            if crate::arch::fsgsbase_advertised(None) {
                crate::sched::set_current_gs_fast(addr as u64);
            } else {
                crate::sched::set_current_gs(addr as u64);
            }
            0
        }
        ARCH_GET_GS => {
            if !space::user_can(addr, 8, PageFlags::WRITE) {
                return -e::EFAULT;
            }
            let base = crate::sched::current_bases().1;
            // SAFETY: проверено строкой выше.
            unsafe { core::ptr::write_unaligned(addr as *mut u64, base) };
            0
        }
        _ => -e::EINVAL,
    }
}

/// `futex`: ожидание и пробуждение — то, на чём стоят замки, условные
/// переменные и `pthread_join` glibc.
///
/// `WAIT_BITSET` и `WAKE_BITSET` — как `WAIT` и `WAKE` без маски: лишнее
/// пробуждение законно, код вокруг `futex` перепроверяет условие сам. Срок
/// `WAIT_BITSET` — **абсолютный** (по монотонным часам или, с
/// `FUTEX_CLOCK_REALTIME`, по времени суток). `REQUEUE` и `CMP_REQUEUE`
/// будят и тех, кого просили переложить: перекладывать очередь ядро не умеет,
/// а разбуженный перепроверит и уснёт снова.
unsafe fn futex(addr: usize, op: usize, value: usize, timeout: usize, addr2: usize, value3: usize) -> i64 {
    const FUTEX_WAIT: usize = 0;
    const FUTEX_WAKE: usize = 1;
    const FUTEX_REQUEUE: usize = 3;
    const FUTEX_CMP_REQUEUE: usize = 4;
    const FUTEX_WAKE_OP: usize = 5;
    const FUTEX_WAIT_BITSET: usize = 9;
    const FUTEX_WAKE_BITSET: usize = 10;
    const FUTEX_PRIVATE: usize = 128;
    const FUTEX_CLOCK_REALTIME: usize = 256;
    let command = op & !(FUTEX_PRIVATE | FUTEX_CLOCK_REALTIME);
    match command {
        FUTEX_WAIT | FUTEX_WAIT_BITSET => {
            // Срок Linux — `timespec`; здесь — момент по часам работы системы
            // в наносекундах, `None` — без срока. Родное ожидание меряет
            // миллисекундами и может проснуться на их долю раньше: тогда ждём
            // остаток (фаза 71i — `pthread_cond_timedwait` возвращался
            // раньше срока).
            let deadline = if timeout == 0 {
                None
            } else {
                if !space::user_can(timeout, 16, PageFlags::READ) {
                    return -e::EFAULT;
                }
                // SAFETY: проверено строкой выше.
                let [seconds, nanos] = unsafe { core::ptr::read_unaligned(timeout as *const [u64; 2]) };
                let wanted = u128::from(seconds) * 1_000_000_000 + u128::from(nanos);
                let uptime = u128::from(crate::time::uptime_ns());
                Some(if command == FUTEX_WAIT_BITSET {
                    if op & FUTEX_CLOCK_REALTIME != 0 {
                        let now = u128::from(crate::time::realtime_ns().unwrap_or(0));
                        uptime + wanted.saturating_sub(now)
                    } else {
                        wanted
                    }
                } else {
                    uptime + wanted
                })
            };
            perfdiag::FUTEX_WAITS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            loop {
                // Сигнал, пришедший, пока поток был вне ядра, доставляется на
                // выходе из вызова — а ожидание без срока до выхода не дойдёт
                // никогда (фаза 74: `SIGCHLD` .NET). Как у Linux — `EINTR`.
                // Снятие процесса (P4) — тоже: снимет его выход из вызова.
                if signal::pending() || crate::user::kill_pending() {
                    return -e::EINTR;
                }
                let ms = match deadline {
                    None => 0,
                    Some(at) => {
                        let now = u128::from(crate::time::uptime_ns());
                        if at <= now {
                            return -e::ETIMEDOUT;
                        }
                        // hw-log15: a short timeout ends at its nanosecond
                        // deadline (hrsleep), not 1-2 ticks after it.
                        if at - now <= 20_000_000 && crate::sched::hrsleep::enabled() {
                            let Some(key) = crate::user::futex_key(addr) else { return -e::EFAULT };
                            let mut changed = false;
                            let woken = crate::sched::hrsleep::block_on_futex_ns(key, at as u64, || {
                                // SAFETY: `futex_key` checked the address:
                                // the program's, aligned, mapped read-write.
                                let now = unsafe { core::ptr::read_volatile(addr as *const u32) };
                                changed = now != value as u32;
                                changed
                            });
                            if changed {
                                return -e::EAGAIN;
                            }
                            if woken {
                                return 0;
                            }
                            continue;
                        }
                        ((at - now).div_ceil(1_000_000) as usize).max(1)
                    }
                };
                // SAFETY: контракт `syscall`.
                let code = unsafe { native(SYS_FUTEX_WAIT, addr, value, ms) };
                match code {
                    // Родные «значение уже другое» и «срок вышел» — положительные
                    // ответы; у Linux это `EAGAIN` и `ETIMEDOUT` (последний —
                    // только когда срок и правда прошёл: см. выше).
                    user_abi::FUTEX_CHANGED => return -e::EAGAIN,
                    user_abi::FUTEX_TIMED_OUT if deadline.is_some() => continue,
                    code => return errno(code),
                }
            }
        }
        // SAFETY: контракт `syscall`.
        FUTEX_WAKE | FUTEX_WAKE_BITSET => {
            // SAFETY: контракт `syscall`.
            let woken = errno(unsafe { native(SYS_FUTEX_WAKE, addr, value, 0) });
            perfdiag::FUTEX_WAKES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            perfdiag::FUTEX_WOKEN.fetch_add(woken.max(0) as u64, core::sync::atomic::Ordering::Relaxed);
            woken
        }
        FUTEX_REQUEUE | FUTEX_CMP_REQUEUE => {
            if command == FUTEX_CMP_REQUEUE {
                if !space::user_can(addr, 4, PageFlags::READ) {
                    return -e::EFAULT;
                }
                // SAFETY: проверено строкой выше.
                if unsafe { core::ptr::read_volatile(addr as *const u32) } as usize != value3 {
                    return -e::EAGAIN;
                }
            }
            // SAFETY: контракт `syscall`.
            let woken = unsafe { native(SYS_FUTEX_WAKE, addr, usize::MAX, 0) };
            // SAFETY: контракт `syscall`.
            let moved = unsafe { native(SYS_FUTEX_WAKE, addr2, usize::MAX, 0) };
            errno(woken.max(0) + moved.max(0))
        }
        FUTEX_WAKE_OP => {
            // `old = *addr2; *addr2 = op(old)` атомарно, разбудить до `value`
            // на `addr` и, если `cmp(old)` сошлось, до `timeout` (здесь это
            // число, а не срок) на `addr2` (12.11: раньше `op` не исполнялся
            // вовсе — слово оставалось прежним).
            if addr2 % 4 != 0 || !space::user_can(addr2, 4, PageFlags::WRITE) {
                return -e::EFAULT;
            }
            let encoded = value3 as u32;
            let shift_arg = encoded & (8 << 28) != 0;
            let operation = (encoded >> 28) & 7;
            let compare = (encoded >> 24) & 15;
            let mut oparg = (encoded >> 12) & 0xfff;
            let cmparg = encoded & 0xfff;
            if shift_arg {
                oparg = 1u32.checked_shl(oparg).unwrap_or(0);
            }
            // SAFETY: адрес проверен на запись и выровнен — атомарное слово
            // общей памяти потоков.
            let word = unsafe { &*(addr2 as *const core::sync::atomic::AtomicU32) };
            let apply = |old: u32| match operation {
                0 => Some(oparg),
                1 => Some(old.wrapping_add(oparg)),
                2 => Some(old | oparg),
                3 => Some(old & !oparg),
                4 => Some(old ^ oparg),
                _ => None,
            };
            let mut old = word.load(core::sync::atomic::Ordering::Relaxed);
            loop {
                let Some(new) = apply(old) else {
                    return -e::ENOSYS;
                };
                match word.compare_exchange_weak(old, new, core::sync::atomic::Ordering::SeqCst, core::sync::atomic::Ordering::Relaxed) {
                    Ok(_) => break,
                    Err(seen) => old = seen,
                }
            }
            let hit = match compare {
                0 => old == cmparg,
                1 => old != cmparg,
                2 => (old as i32) < cmparg as i32,
                3 => (old as i32) <= cmparg as i32,
                4 => (old as i32) > cmparg as i32,
                5 => (old as i32) >= cmparg as i32,
                _ => return -e::ENOSYS,
            };
            // SAFETY: контракт `syscall`.
            let woken = unsafe { native(SYS_FUTEX_WAKE, addr, value, 0) };
            let other = if hit && timeout != 0 {
                // SAFETY: контракт `syscall`.
                unsafe { native(SYS_FUTEX_WAKE, addr2, timeout, 0) }
            } else {
                0
            };
            errno(woken.max(0) + other.max(0))
        }
        _ => -e::ENOSYS,
    }
}

/// Системный вызов i386 (`int 0x80`) программы Linux (12.11.2026): номер в
/// `eax`, аргументы в `ebx`, `ecx`, `edx`; адреса — 32-битные. Нужны два:
/// `set_thread_area` (243) и `get_thread_area` (244) — ими Wine в режиме
/// WoW64 заводит 32-битный `FS` потока (база — 32-битный TEB). Остальное —
/// `ENOSYS`: 32-битный код Wine в ядро не ходит, он возвращается в 64-битный.
#[cfg(target_arch = "x86_64")]
pub fn i386_syscall(frame: &crate::arch::TrapFrame) -> i64 {
    const SET_THREAD_AREA: u32 = 243;
    const GET_THREAD_AREA: u32 = 244;
    let number = frame.rax as u32;
    let info = frame.rbx as u32 as usize;
    match number {
        SET_THREAD_AREA => set_thread_area(info),
        GET_THREAD_AREA => get_thread_area(info),
        _ => {
            crate::kprintln!("  linux       : i386 system call {number} is not implemented");
            -e::ENOSYS
        }
    }
}

/// `struct user_desc` i386: номер записи, база, предел, флаги.
#[cfg(target_arch = "x86_64")]
fn read_user_desc(info: usize) -> Result<[u32; 4], i64> {
    if info == 0 || !space::user_can(info, 16, PageFlags::WRITE) {
        return Err(-e::EFAULT);
    }
    // SAFETY: проверено строкой выше.
    Ok(unsafe { core::ptr::read_unaligned(info as *const [u32; 4]) })
}

/// Дескриптор GDT из `user_desc` — как `fill_ldt` Linux.
#[cfg(target_arch = "x86_64")]
fn descriptor_of(base: u32, limit: u32, flags: u32) -> u64 {
    let bit = |n: u32| u64::from((flags >> n) & 1);
    let (seg_32bit, contents, read_exec_only) = (bit(0), u64::from((flags >> 1) & 3), bit(3));
    let (limit_in_pages, not_present, useable) = (bit(4), bit(5), bit(6));
    // Пустой: всё ноль или «пустой» Linux (`LDT_empty`).
    let empty = base == 0
        && limit == 0
        && contents == 0
        && seg_32bit == 0
        && limit_in_pages == 0
        && useable == 0
        && ((read_exec_only == 1 && not_present == 1) || (read_exec_only == 0 && not_present == 0 && flags == 0));
    if empty {
        return 0;
    }
    let (base, limit) = (u64::from(base), u64::from(limit));
    let kind = ((read_exec_only ^ 1) << 1) | (contents << 2) | 1;
    (limit & 0xFFFF)
        | ((base & 0xFF_FFFF) << 16)
        | (kind << 40)
        | (1 << 44)
        | (3 << 45)
        | ((not_present ^ 1) << 47)
        | (((limit >> 16) & 0xF) << 48)
        | (useable << 52)
        | (seg_32bit << 54)
        | (limit_in_pages << 55)
        | (((base >> 24) & 0xFF) << 56)
}

/// `set_thread_area(u_info)`: номер −1 — выбрать свободную запись и вернуть
/// её номер в `u_info`; иначе — записи 12–14 потока.
#[cfg(target_arch = "x86_64")]
fn set_thread_area(info: usize) -> i64 {
    let [entry, base, limit, flags] = match read_user_desc(info) {
        Ok(desc) => desc,
        Err(err) => return err,
    };
    let first = crate::arch::TLS_ENTRY_MIN as u32;
    let slot = if entry == u32::MAX {
        let entries = crate::sched::current_tls_entries();
        let Some(free) = entries.iter().position(|descriptor| *descriptor == 0) else {
            return -e::ESRCH;
        };
        let number = first + free as u32;
        // SAFETY: `u_info` проверен на запись в `read_user_desc`.
        unsafe { core::ptr::write_unaligned(info as *mut u32, number) };
        free
    } else if (first..first + 3).contains(&entry) {
        (entry - first) as usize
    } else {
        return -e::EINVAL;
    };
    crate::sched::set_current_tls_entry(slot, descriptor_of(base, limit, flags));
    0
}

/// `get_thread_area(u_info)`: дескриптор записи `u_info.entry_number` обратно
/// в `user_desc`.
#[cfg(target_arch = "x86_64")]
fn get_thread_area(info: usize) -> i64 {
    let [entry, ..] = match read_user_desc(info) {
        Ok(desc) => desc,
        Err(err) => return err,
    };
    let first = crate::arch::TLS_ENTRY_MIN as u32;
    if !(first..first + 3).contains(&entry) {
        return -e::EINVAL;
    }
    let descriptor = crate::sched::current_tls_entries()[(entry - first) as usize];
    let field = |shift: u32, mask: u64| ((descriptor >> shift) & mask) as u32;
    let base = field(16, 0xFF_FFFF) | (field(56, 0xFF) << 24);
    let limit = field(0, 0xFFFF) | (field(48, 0xF) << 16);
    let kind = field(40, 0xF);
    let flags = field(54, 1)
        | (((kind >> 2) & 3) << 1)
        | ((((kind >> 1) & 1) ^ 1) << 3)
        | (field(55, 1) << 4)
        | ((field(47, 1) ^ 1) << 5)
        | (field(52, 1) << 6);
    // SAFETY: `u_info` проверен на запись в `read_user_desc`.
    unsafe { core::ptr::write_unaligned(info as *mut [u32; 4], [entry, base, limit, flags]) };
    0
}

/// `futex_waitv(waiters, count, flags, timeout, clock)` — ждать сразу на
/// нескольких словах (Linux 5.16, 12.11). На нём fsync Wine/Proton: объект
/// синхронизации Windows — слово, `WaitForMultipleObjects` — этот вызов.
///
/// `struct futex_waitv { u64 val; u64 uaddr; u32 flags; u32 reserved; }`,
/// у каждого флаг размера `FUTEX_32` (2), можно `FUTEX_PRIVATE_FLAG`.
/// Срок — **абсолютный** по часам `clock` (`CLOCK_MONOTONIC` или
/// `CLOCK_REALTIME`), ноль — без срока. Ответ — номер слова, по которому
/// разбудили; `EAGAIN` — какое-то слово уже не равно ожидаемому.
unsafe fn futex_waitv(waiters: usize, count: usize, flags: usize, timeout: usize, clock: usize) -> i64 {
    const FUTEX_32: u32 = 2;
    const FUTEX_PRIVATE_FLAG: u32 = 128;
    const MAX_WAITERS: usize = 128;
    const CLOCK_REALTIME: usize = 0;
    const CLOCK_MONOTONIC: usize = 1;
    if flags != 0 || count == 0 || count > MAX_WAITERS {
        return -e::EINVAL;
    }
    if waiters == 0 || !space::user_can(waiters, count * 24, PageFlags::READ) {
        vm_log(format_args!("futex_waitv: array {waiters:#x} is not readable: {}", describe(waiters)));
        return -e::EFAULT;
    }
    let mut entries = alloc::vec::Vec::new();
    if entries.try_reserve_exact(count).is_err() {
        return -e::ENOMEM;
    }
    for index in 0..count {
        // SAFETY: весь массив проверен на чтение выше.
        let [value, uaddr, tail] = unsafe { core::ptr::read_unaligned((waiters + index * 24) as *const [u64; 3]) };
        let entry_flags = tail as u32;
        let reserved = (tail >> 32) as u32;
        if reserved != 0 || entry_flags & !(FUTEX_32 | FUTEX_PRIVATE_FLAG) != 0 || entry_flags & 3 != FUTEX_32 {
            return -e::EINVAL;
        }
        // Старшие биты значения при 32-битном слове — ошибка, как у Linux.
        let Ok(expected) = u32::try_from(value) else {
            return -e::EINVAL;
        };
        entries.push((uaddr as usize, expected));
    }
    let deadline = if timeout == 0 {
        None
    } else {
        if clock != CLOCK_MONOTONIC && clock != CLOCK_REALTIME {
            return -e::EINVAL;
        }
        if !space::user_can(timeout, 16, PageFlags::READ) {
            return -e::EFAULT;
        }
        // SAFETY: проверено строкой выше.
        let [seconds, nanos] = unsafe { core::ptr::read_unaligned(timeout as *const [u64; 2]) };
        let wanted = u128::from(seconds) * 1_000_000_000 + u128::from(nanos);
        let uptime = u128::from(crate::time::uptime_ns());
        Some(if clock == CLOCK_REALTIME {
            let now = u128::from(crate::time::realtime_ns().unwrap_or(0));
            uptime + wanted.saturating_sub(now)
        } else {
            wanted
        })
    };
    perfdiag::FUTEXV_WAITS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    loop {
        // Снятие процесса будит поток «просто так» (`sched::wake`), и ответ
        // `Other` вёл на новый виток сна: поток fsync Wine не выходил из
        // вызова никогда, и снять зависшую игру было нельзя (P4, 18.11.2026).
        if signal::pending() || crate::user::kill_pending() {
            return -e::EINTR;
        }
        let until = match deadline {
            None => None,
            Some(at) => {
                let now = u128::from(crate::time::uptime_ns());
                if at <= now {
                    return -e::ETIMEDOUT;
                }
                // The absolute deadline rounded up (17.12), not "now in ms,
                // rounded down, plus the rest": that woke up to 1 ms early.
                Some(at.div_ceil(1_000_000) as u64)
            }
        };
        match crate::user::syscall::futex_wait_many(&entries, until) {
            crate::user::syscall::FutexMany::Woken(index) => return index as i64,
            crate::user::syscall::FutexMany::Changed => return -e::EAGAIN,
            crate::user::syscall::FutexMany::BadAddress => {
                let first = entries.first().map_or(0, |entry| entry.0);
                vm_log(format_args!("futex_waitv: word {first:#x} has no futex key: {}", describe(first)));
                return -e::EFAULT;
            }
            // Срок (проверит начало цикла), сигнал (тоже) или лишнее
            // пробуждение — заново.
            crate::user::syscall::FutexMany::Other => {}
        }
    }
}

/// `clock_nanosleep(clock, flags, req)`: `TIMER_ABSTIME` — срок абсолютный.
unsafe fn clock_nanosleep(clock: usize, flags: usize, req: usize) -> i64 {
    const TIMER_ABSTIME: usize = 1;
    if !space::user_can(req, 16, PageFlags::READ) {
        return -e::EFAULT;
    }
    // SAFETY: проверено строкой выше.
    let [seconds, nanos] = unsafe { core::ptr::read_unaligned(req as *const [u64; 2]) };
    let (mut seconds, mut nanos) = (seconds, nanos);
    if flags & TIMER_ABSTIME != 0 {
        let wanted = u128::from(seconds) * 1_000_000_000 + u128::from(nanos);
        let now = if clock == CLOCK_REALTIME {
            u128::from(crate::time::now_unix().unwrap_or(0)) * 1_000_000_000
                + u128::from(crate::time::uptime_ns() % 1_000_000_000)
        } else {
            u128::from(crate::time::uptime_ns())
        };
        let left = wanted.saturating_sub(now);
        seconds = (left / 1_000_000_000) as u64;
        nanos = (left % 1_000_000_000) as u64;
    }
    // SAFETY: контракт `syscall`.
    errno(unsafe { native(SYS_NANOSLEEP, seconds as usize, nanos as usize, 0) })
}

/// Версия заголовка `capget`/`capset` (`_LINUX_CAPABILITY_VERSION_3`).
const CAP_VERSION_3: u32 = 0x2008_0522;

/// `capget(header, data)`: возможностей (capabilities) Linux у программ нет —
/// все наборы пустые. Chromium спрашивает их в процессе zygote.
fn capget(header: usize, data: usize) -> i64 {
    if !space::user_can(header, 8, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    // SAFETY: проверено строкой выше.
    let version = unsafe { core::ptr::read_unaligned(header as *const u32) };
    if version != CAP_VERSION_3 {
        // SAFETY: то же.
        unsafe { core::ptr::write_unaligned(header as *mut u32, CAP_VERSION_3) };
        return if data == 0 { 0 } else { -e::EINVAL };
    }
    if data == 0 {
        return 0;
    }
    if !space::user_can(data, 24, PageFlags::WRITE) {
        return -e::EFAULT;
    }
    // SAFETY: проверено строкой выше; два набора по три слова.
    unsafe { core::ptr::write_bytes(data as *mut u8, 0, 24) };
    0
}

/// `capset(header, data)`: сбросить возможности можно всегда (их и так нет),
/// получить — нельзя. Zygote Chromium сбрасывает их в каждом потомке.
fn capset(header: usize, data: usize) -> i64 {
    if !space::user_can(header, 8, PageFlags::READ) || !space::user_can(data, 24, PageFlags::READ) {
        return -e::EFAULT;
    }
    // SAFETY: проверено строкой выше.
    let words = unsafe { core::ptr::read_unaligned(data as *const [u32; 6]) };
    if words.iter().any(|&word| word != 0) {
        return -e::EPERM;
    }
    0
}

/// `membarrier(cmd, …)` (фаза 74): барьер памяти на всех процессорах, где
/// идут потоки процесса. Сброс трансляций — прерывание на каждом процессоре —
/// сериализует их исполнение, это и есть барьер. CoreCLR (половина Rider на
/// .NET) без него уходил в обход через `mlock` и не поднимался.
fn membarrier(cmd: usize) -> i64 {
    const QUERY: usize = 0;
    const GLOBAL: usize = 1;
    const PRIVATE_EXPEDITED: usize = 8;
    const REGISTER_PRIVATE_EXPEDITED: usize = 16;
    match cmd {
        QUERY => (GLOBAL | PRIVATE_EXPEDITED | REGISTER_PRIVATE_EXPEDITED) as i64,
        // Глобальный — всем процессорам; частный — только тем, где сейчас
        // идут потоки этого процесса (19.11: адресный сброс).
        GLOBAL => {
            crate::arch::flush_user_translations(None);
            0
        }
        PRIVATE_EXPEDITED => {
            crate::arch::flush_user_translations(crate::user::current_space_root());
            0
        }
        REGISTER_PRIVATE_EXPEDITED => 0,
        _ => -e::EINVAL,
    }
}

/// `getcpu(cpu, node)`: на каком процессоре задача сейчас; узел NUMA один.
///
/// Без него Java (HotSpot) не запускается: на отказ она идёт запасным путём
/// старого Linux — прыжком на страницу `vsyscall` (`0xffffffffff600800`),
/// которой здесь нет, и падает отказом страницы.
fn getcpu(cpu: usize, node: usize) -> i64 {
    let here = crate::smp::cpu() as u32;
    for (at, value) in [(cpu, here), (node, 0)] {
        if at == 0 {
            continue;
        }
        if !space::user_can(at, 4, PageFlags::WRITE) {
            return -e::EFAULT;
        }
        // SAFETY: проверено строкой выше.
        unsafe { core::ptr::write_unaligned(at as *mut u32, value) };
    }
    0
}

/// `sched_getaffinity`: маска из всех процессоров машины.
fn affinity(len: usize, out: usize) -> i64 {
    let cpus = crate::smp::online().max(1);
    let bytes = cpus.div_ceil(8).max(8);
    if len < bytes || !space::user_can(out, bytes, PageFlags::WRITE) {
        return -e::EINVAL;
    }
    for index in 0..bytes {
        let bits = cpus.saturating_sub(index * 8).min(8);
        let byte = if bits == 8 { 0xFF } else { (1u8 << bits) - 1 };
        // SAFETY: буфер проверен на запись выше.
        unsafe { core::ptr::write((out + index) as *mut u8, byte) };
    }
    bytes as i64
}

/// `prlimit64(pid, resource, new, old)`: на чтение — «без предела», кроме
/// стека (8 МиБ, как у Linux по умолчанию) и числа файлов; на запись —
/// принимается молча: пределов, которые можно было бы поставить, у задачи нет.
fn prlimit(resource: usize, _new: usize, old: usize) -> i64 {
    const RLIMIT_STACK: usize = 3;
    const RLIMIT_NOFILE: usize = 7;
    const RLIMIT_NICE: usize = 13;
    const INFINITY: u64 = u64::MAX;
    if old != 0 {
        if !space::user_can(old, 16, PageFlags::WRITE) {
            return -e::EFAULT;
        }
        let value = match resource {
            RLIMIT_STACK => [8 << 20, INFINITY],
            RLIMIT_NOFILE => [1024, crate::user::files::LINUX_MAX_FILES as u64],
            // 25.11 (priorities): 0, as a default Linux - nobody but root
            // lowers his nice; wineserver then leaves unix nice alone.
            RLIMIT_NICE => [0, 0],
            _ => [INFINITY, INFINITY],
        };
        // SAFETY: проверено строкой выше.
        unsafe { core::ptr::write_unaligned(old as *mut [u64; 2], value) };
    }
    0
}

/// `readv` — по куску родным `read`.
unsafe fn readv(fd: usize, iov: usize, count: usize) -> i64 {
    if count > 1024 || !space::user_can(iov, count * 16, PageFlags::READ) {
        return -e::EINVAL;
    }
    let mut total = 0i64;
    for index in 0..count {
        // SAFETY: массив `iovec` проверен на чтение выше.
        let (base, len) = unsafe {
            let entry = (iov + index * 16) as *const usize;
            (core::ptr::read_unaligned(entry), core::ptr::read_unaligned(entry.add(1)))
        };
        if len == 0 {
            continue;
        }
        // SAFETY: контракт `syscall`.
        let got = unsafe { native(SYS_READ, fd, base, len) };
        if got < 0 {
            return if total > 0 { total } else { errno(got) };
        }
        total += got;
        if (got as usize) < len {
            break;
        }
    }
    total
}

/// `ftruncate(fd, length)` — длина открытого файла (и `memfd`, фаза 71e).
fn ftruncate(fd: usize, length: usize) -> i64 {
    match crate::user::with_current(|program| program.files.node(fd)) {
        Some(Ok(node)) => match node.truncate(length as u64) {
            Ok(()) => 0,
            Err(err) => vfs_errno(err),
        },
        Some(Err(err)) => file_errno(err),
        None => -e::ESRCH,
    }
}

/// `unlink`/`unlinkat`: `/dev/shm` — имя разделяемой памяти, остальное —
/// файл на диске (фаза 71e).
fn unlink(dir: usize, ptr: usize) -> i64 {
    let linux = match linux_path(dir, ptr) {
        Ok(path) => path,
        Err(err) => return err,
    };
    if let Some(answer) = ipc::unlink_shm(&linux) {
        return answer;
    }
    // Имя сокета освобождается, и его файл (фаза 74) стирается ниже.
    let socket = ipc::unlink_socket(&linux);
    if links::remove(&linux) {
        return 0;
    }
    let cred = crate::user::credentials();
    let path = crate::linux_path::resolve(&linux, cred);
    // A file still open somewhere keeps its data until the last close, as in
    // Unix (29.11, Chromium's swap file: `open` + `unlink` + pass the fd).
    if crate::fs::orphan::unlink_open(cred, &path) {
        return 0;
    }
    match crate::fs::remove_as(cred, &path) {
        Some(Ok(())) => {
            // `unlinkat(AT_REMOVEDIR)` of `rm -rf`: the links inside go too.
            links::forget_under(&linux);
            0
        }
        _ if socket => 0,
        Some(Err(err)) => vfs_errno(err),
        None => -e::ENOENT,
    }
}
