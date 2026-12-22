/* Системные вызовы FreeOS для программ на C.
 *
 * Единственное место, где номера вызовов выписаны для стороны C. Дублируют они
 * `crates/user-abi/src/lib.rs`, и это дублирование опасное: разъехавшись, две
 * таблицы не дадут ни ошибки сборки, ни отказа во время работы — программа
 * просто позовёт не тот вызов. Поэтому они сверяются: `cargo xtask check`
 * читает этот файл, вынимает каждый `#define SYS_*` и сравнивает с константой
 * того же имени из `user-abi` (тест `c_header_matches_the_abi` в `xtask`).
 * Добавил номер в договор — добавь сюда, иначе проверка покажет, чего не
 * хватает, ещё до первого запуска.
 *
 * Здесь ровно то, что нужно слою ОС под picolibc, и ни номером больше: вызов,
 * выписанный «на будущее», — это обещание, которое никто не проверял.
 */

#ifndef FREEOS_SYSCALL_H
#define FREEOS_SYSCALL_H

#include <stdint.h>

/* ── Номера. Сверяются с `user-abi` тестом, см. заголовок файла ───────────── */

#define SYS_WRITE 1
#define SYS_EXIT 2
#define SYS_YIELD 3
#define SYS_UPTIME 4
#define SYS_OPEN 5
#define SYS_READ 6
#define SYS_CLOSE 7
#define SYS_STAT 8
#define SYS_GETUID 9
#define SYS_GETGID 10
#define SYS_GETPID 11
#define SYS_MKDIR 13
#define SYS_REMOVE 14
#define SYS_SEEK 15
#define SYS_TIME 16
#define SYS_READDIR 17
#define SYS_TTYMODE 19
#define SYS_RENAME 20
#define SYS_SPAWN 21
#define SYS_WAIT 22
#define SYS_CREATE 23
#define SYS_RANDOM 38
#define SYS_PIPE 39
#define SYS_MMAP 42
#define SYS_MUNMAP 43
#define SYS_MMAP_FILE 44
#define SYS_DUP 46
#define SYS_FSTAT 47
#define SYS_ISATTY 48
#define SYS_CLOCK 49
#define SYS_NANOSLEEP 50
#define SYS_POLL 51
#define SYS_TIMES 52
#define SYS_WINOPEN 53
#define SYS_WINCOMMIT 54
#define SYS_WINEVENT 55
#define SYS_WINCLOSE 56
#define SYS_SYSINFO 57
#define SYS_WINRESIZE 62
#define SYS_THREAD_CREATE 63
#define SYS_SET_TLS 64
#define SYS_THREAD_EXIT 65
#define SYS_FUTEX_WAIT 66
#define SYS_FUTEX_WAKE 67
#define SYS_MPROTECT 72
#define SYS_THREAD_INFO 73
#define SYS_WINSTYLE 74
#define SYS_WINTITLE 75
#define SYS_WINOWNER 76
#define SYS_WINPOPUP 77
#define SYS_WINPLACE 78
/* Сеть для программ на C (фаза 65b): имя в адрес, своя сеть, сокеты. */
#define SYS_RESOLVE 32
#define SYS_NETINFO 33
#define SYS_SOCKFD 79
#define SYS_SOCKCTL 80
/* Режим дескриптора — ждущие каналы (фаза 66b). */
#define SYS_FDCTL 81
/* Звук (фаза 67f). */
#define SYS_SOUND 82
/* Блокировки файлов: fcntl F_GETLK/F_SETLK/F_SETLKW и flock (08.11.2026). */
#define SYS_FLOCK 88
/* Права файла по пути (24.11): `chmod` libc. */
#define SYS_CHMOD 98
/* Времена файла (24.11): `stat` с `st_mtime`, `utimensat`/`futimens`/`utime`. */
#define SYS_STATX 99
#define SYS_UTIMES 100

/* ── Значения, которые эти вызовы принимают и возвращают ──────────────────── */

#define FREEOS_FD_STDIN 0
#define FREEOS_FD_STDOUT 1
#define FREEOS_FD_STDERR 2

#define FREEOS_O_WRITE 1
#define FREEOS_O_CREATE 2
#define FREEOS_O_TRUNC 4

#define FREEOS_SEEK_SET 0
#define FREEOS_SEEK_CUR 1
#define FREEOS_SEEK_END 2

#define FREEOS_KIND_FILE 1
#define FREEOS_KIND_DIRECTORY 2
#define FREEOS_KIND_PIPE 3
/* Стандартный поток, за которым терминал (фаза 60). */
#define FREEOS_KIND_TERMINAL 4
/* Сокет-дескриптор (фаза 65a). */
#define FREEOS_KIND_SOCKET 5

/* `SYS_SOCKFD`: вид и флаг (фаза 65a). */
#define FREEOS_SOCK_UDP 0
#define FREEOS_SOCK_TCP 1
#define FREEOS_SOCK_NONBLOCK 1

/* Действия `SYS_SOCKCTL` (фаза 65a). */
#define FREEOS_SOCKCTL_BIND 1
#define FREEOS_SOCKCTL_CONNECT 2
#define FREEOS_SOCKCTL_LISTEN 3
#define FREEOS_SOCKCTL_ACCEPT 4
#define FREEOS_SOCKCTL_SHUTDOWN 5
#define FREEOS_SOCKCTL_NONBLOCK 6
#define FREEOS_SOCKCTL_INFO 7
/* SO_RCVTIMEO / SO_SNDTIMEO in ms, and the limit now (28.11). */
#define FREEOS_SOCKCTL_RCVTIMEO 8
#define FREEOS_SOCKCTL_SNDTIMEO 9
#define FREEOS_SOCKCTL_TIMEOUT 10
/* 22.12: подсмотреть, не забирая (`MSG_PEEK`); аргумент — `struct freeos_sockpeek`. */
#define FREEOS_SOCKCTL_PEEK 11
struct freeos_sockpeek {
    unsigned long long buf;
    unsigned long long len;
};

/* Действия `SYS_FDCTL` и бит его ответа (фаза 66b). */
#define FREEOS_FDCTL_NONBLOCK 1
#define FREEOS_FDCTL_FLAGS 2
#define FREEOS_FD_NONBLOCK 1
/* New length of a file open for writing (26.11.2026, `ftruncate`). */
#define FREEOS_FDCTL_TRUNCATE 3

/* Действия `SYS_FLOCK(fd, действие, аргумент)` (08.11.2026). У записей
 * (`fcntl`) аргумент — адрес `struct freeos_file_lock` с уже посчитанным
 * началом от начала файла; у `FLOCK_FILE` (`flock`) — биты `FLOCK_SH`… */
#define FREEOS_FLOCK_GETLK 1
#define FREEOS_FLOCK_SETLK 2
#define FREEOS_FLOCK_SETLKW 3
#define FREEOS_FLOCK_OFD_GETLK 4
#define FREEOS_FLOCK_OFD_SETLK 5
#define FREEOS_FLOCK_OFD_SETLKW 6
#define FREEOS_FLOCK_FILE 7
#define FREEOS_FLOCK_SH 1
#define FREEOS_FLOCK_EX 2
#define FREEOS_FLOCK_NB 4
#define FREEOS_FLOCK_UN 8
/* Вид блокировки в `struct freeos_file_lock`. */
#define FREEOS_FILE_LOCK_READ 0
#define FREEOS_FILE_LOCK_WRITE 1
#define FREEOS_FILE_LOCK_UNLOCK 2

/* Действия `SYS_SOUND` и его формат (фаза 67f). */
#define FREEOS_SOUND_WRITE 1
#define FREEOS_SOUND_DRAIN 2
/* Microphone (28.11): the HDA input, a cursor per open. */
#define FREEOS_SOUND_MIC_OPEN 4
#define FREEOS_SOUND_MIC_READ 5
#define FREEOS_SOUND_MIC_CLOSE 6
#define FREEOS_SOUND_MIC_INFO 7
#define FREEOS_SOUND_RATE 48000
#define FREEOS_SOUND_CHANNELS 2

/* `кто` у `SYS_SPAWN`: запустить с теми же правами, что у запускающего.
 * Минус единица, а не ноль: ноль — это root, то есть совсем другая просьба. */
#define FREEOS_SPAWN_INHERIT (-1)

/* `куда` у `SYS_DUP`: самый маленький свободный номер. */
#define FREEOS_DUP_ANY (-1)

/* `SYS_POLL`: чего ждём и что готово; срок «сколько угодно». */
#define FREEOS_POLL_IN 1
#define FREEOS_POLL_OUT 2
#define FREEOS_POLL_HUP 4
#define FREEOS_POLL_BAD 8
#define FREEOS_POLL_FOREVER (-1)

/* `SYS_TTYMODE`: строка с эхом или каждое нажатие без эха. */
#define FREEOS_TTY_LINE 0
#define FREEOS_TTY_RAW 1

/* Сколько файлов открыто у программы одновременно, самое большее. */
#define FREEOS_MAX_OPEN_FILES 1024

/* Длина имени в записи каталога (`Dirent`), без завершающего нуля. */
#define FREEOS_MAX_NAME 255

/* Флаг `SYS_MMAP`: кадры по первому касанию, а не сразу (фаза 56). */
#define FREEOS_MAP_LAZY 2
/* Флаг `SYS_MMAP`: память кода — страница то пишется, то исполняется, и
 * переключает её ядро по обращению (фаза 59). */
#define FREEOS_MAP_JIT 4

/* Ответы `SYS_FUTEX_WAIT`, кроме нуля («разбудили»). */
#define FREEOS_FUTEX_CHANGED 1
#define FREEOS_FUTEX_TIMED_OUT 2

/* Страница процесса и шаблон TLS в ней (фаза 57, `user_abi::TlsTemplate`). */
#define FREEOS_PROCESS_PAGE 0x0000008060c00000UL
#define FREEOS_PROCESS_PAGE_TLS 64

#define FREEOS_CLOCK_REALTIME 0
#define FREEOS_CLOCK_MONOTONIC 1

/* Ошибки. Отрицательные, как их возвращает ядро; переводит их в `errno`
 * `freeos_errno` в `stubs.c`.
 *
 * Нумерация здесь **не** по порядку и не по смыслу: номер, однажды выданный,
 * не меняется, а выдавались они по мере надобности. Выписывать их на память
 * нельзя — я так и сделал, ошибся в четырёх из пяти, и поймала это сверка с
 * `user-abi`, а не сборка. */
#define FREEOS_ERR_NO_SYSCALL (-2)
#define FREEOS_ERR_BAD_ADDRESS (-3)
#define FREEOS_ERR_NOT_FOUND (-4)
#define FREEOS_ERR_PERMISSION (-5)
#define FREEOS_ERR_BAD_FD (-6)
#define FREEOS_ERR_TOO_MANY_FILES (-7)
#define FREEOS_ERR_IO (-8)
#define FREEOS_ERR_UNSUPPORTED (-9)
#define FREEOS_ERR_NO_FILESYSTEM (-10)
#define FREEOS_ERR_BAD_PATH (-11)
#define FREEOS_ERR_NO_PROGRAM (-12)
#define FREEOS_ERR_EXISTS (-14)
#define FREEOS_ERR_NOT_EMPTY (-15)
#define FREEOS_ERR_NO_SPACE (-16)
#define FREEOS_ERR_AGAIN (-17)
#define FREEOS_ERR_BROKEN_PIPE (-22)
#define FREEOS_ERR_LIMIT (-24)
#define FREEOS_ERR_NO_NETWORK (-20)
#define FREEOS_ERR_BAD_SOCKET (-21)
#define FREEOS_ERR_CONN_RESET (-25)
#define FREEOS_ERR_CONN_REFUSED (-26)
#define FREEOS_ERR_IN_PROGRESS (-27)

/* Раскладка `Stat` — ответа `SYS_STAT` и `SYS_FSTAT`.
 *
 * Поля и их порядок обязаны совпадать с `user_abi::Stat` до байта; размер и
 * смещения проверяет тот же тест, что и номера. */
struct freeos_stat {
    uint64_t size;
    uint32_t mode;
    uint32_t uid;
    uint32_t gid;
    uint32_t kind;
};

/* Раскладка `StatX` — ответа `SYS_STATX` (24.11): времена — секунды Unix, UTC. */
struct freeos_statx {
    uint64_t size;
    uint32_t mode;
    uint32_t uid;
    uint32_t gid;
    uint32_t kind;
    int64_t mtime;
    int64_t atime;
    int64_t ctime;
    uint64_t ino;
};

/* Раскладка `FileTimes` — входа `SYS_UTIMES` (24.11). */
struct freeos_file_times {
    int64_t atime;
    int64_t mtime;
};
#define FREEOS_TIME_NOW INT64_MIN
#define FREEOS_TIME_OMIT (INT64_MIN + 1)

/* Раскладка `Dirent` — ответа `SYS_READDIR` (фаза 58b в libc). */
struct freeos_dirent {
    uint64_t size;
    uint32_t mtime;
    uint32_t mode;
    uint32_t uid;
    uint32_t gid;
    uint32_t kind;
    uint32_t name_len;
    char name[FREEOS_MAX_NAME];
};

/* Раскладка `PollFd` — элемента массива `SYS_POLL`. */
struct freeos_pollfd {
    int64_t fd;
    uint32_t wanted;
    uint32_t ready;
};

/* Раскладка `SockInfo` — ответа `SYS_SOCKCTL` с `FREEOS_SOCKCTL_INFO` (фаза
 * 65a). Адреса — IPv4 старшим байтом первым, как число. */
struct freeos_sockinfo {
    uint16_t local_port;
    uint16_t remote_port;
    uint32_t remote;
    uint32_t from;
    uint16_t from_port;
    uint8_t tcp;
    uint8_t open;
    uint8_t peer_closed;
    uint8_t reset;
    uint8_t listening;
    uint8_t _reserved;
};

/* Раскладка `NetInfo` — ответа `SYS_NETINFO`. */
struct freeos_netinfo {
    uint8_t mac[6];
    uint8_t present;
    uint8_t _reserved;
    uint32_t address;
    uint32_t netmask;
    uint32_t gateway;
    uint32_t dns;
};

/* Раскладка `Timespec` — ответа `SYS_CLOCK` и аргумента `SYS_NANOSLEEP`. */
struct freeos_timespec {
    uint64_t seconds;
    uint32_t nanos;
    uint32_t _pad;
};

/* Раскладка `ThreadInfo` — ответа `SYS_THREAD_INFO` (фаза 58b): номер задачи
 * потока и границы его стека `[stack_low, stack_high)`, сторож не в счёт. */
struct freeos_thread_info {
    uint64_t id;
    uint64_t stack_low;
    uint64_t stack_high;
};

/* Раскладка `FileLock` — блокировка `SYS_FLOCK` (08.11.2026): вид
 * (`FREEOS_FILE_LOCK_*`), номер процесса-владельца (ответ `GETLK`; у OFD — -1),
 * начало от начала файла и длина (0 — до конца файла). */
struct freeos_file_lock {
    uint32_t kind;
    int32_t pid;
    uint64_t start;
    uint64_t len;
};

/* Ответ `SYS_SYSINFO` (`user_abi::SysInfo`, 144 байта). libc берёт из него
 * память и число процессоров для `sysconf` (фаза 60), но ядро пишет структуру
 * целиком — поэтому она здесь вся. */
struct freeos_sysinfo {
    uint64_t uptime_ms;
    uint64_t ticks;
    uint64_t frames_total;
    uint64_t frames_free;
    uint64_t heap_size;
    uint64_t heap_free;
    uint64_t dma_total;
    uint64_t dma_used;
    uint64_t keys_posted;
    uint64_t keys_dropped;
    uint64_t pointer_moves;
    uint64_t pointer_merged;
    uint64_t frames_composed;
    uint64_t rects;
    uint32_t windows;
    uint32_t tasks_alive;
    uint32_t flags;
    uint32_t pixel_format;
    uint32_t screen_w;
    uint32_t screen_h;
    uint32_t cpus;
};

/* Заявка на окно — аргумент `SYS_WINOPEN` (`user_abi::WindowSpec`, 40 байт).
 * Первые два поля и размер заполняет программа, `surface` и `id` — ядро
 * (фаза 62: окна у программ на C — ради WinForms Mono). */
struct freeos_window_spec {
    uint64_t title;
    uint64_t title_len;
    uint64_t surface;
    uint32_t width;
    uint32_t height;
    int64_t id;
};

/* Событие окна — ответ `SYS_WINEVENT` (`user_abi::WinEvent`, 16 байт). */
struct freeos_win_event_raw {
    uint32_t kind;
    uint32_t code;
    int32_t x;
    int32_t y;
};

/* ── Ловушка ──────────────────────────────────────────────────────────────── */

/* Три аргумента, а не шесть: столько же, сколько у стороны Rust, и столько же
 * принимает ядро. Вызов, которому нужно больше, кладёт структуру в память и
 * передаёт указатель — так устроены `SYS_LAUNCH`, `SYS_POLL` и окна. */
static inline long freeos_syscall(long number, long a0, long a1, long a2) {
#if defined(__x86_64__)
    long result;
    /* `int 0x80` — ловушка с DPL 3, ядро её ждёт. `rcx`/`r11` в список
     * испорченных не входят: их портит инструкция `syscall`, а не `int`. */
    __asm__ volatile("int $0x80"
                     : "=a"(result)
                     : "a"(number), "D"(a0), "S"(a1), "d"(a2)
                     : "memory", "cc");
    return result;
#elif defined(__aarch64__)
    register long x8 __asm__("x8") = number;
    register long x0 __asm__("x0") = a0;
    register long x1 __asm__("x1") = a1;
    register long x2 __asm__("x2") = a2;
    /* `svc #0` — единственный способ попасть из EL0 в EL1. */
    __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2) : "memory", "cc");
    return x0;
#else
#error "FreeOS собирается только под x86-64 и AArch64"
#endif
}

#endif /* FREEOS_SYSCALL_H */
