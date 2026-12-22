/* Слой POSIX, которого просит чужая среда исполнения (фаза 58).
 *
 * Список — не из головы, а из первой пробной сборки Mono 6.14.1 нашим
 * набором: семафоры, динамическая загрузка (отказом), журнал, сокеты
 * (объявления и отказ), разбор адресов IPv4. Правило то же, что у всего слоя
 * ОС: **нереализованное возвращает ошибку, а не притворяется успехом.** */

#define _GNU_SOURCE

#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <netdb.h>
#include <netinet/in.h>
#include <semaphore.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/utsname.h>
#include <sys/utime.h>
#include <syslog.h>
#include <time.h>
#include <unistd.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <sys/filio.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/select.h>
#include <termios.h>

#include "freeos-internal.h"
#include "freeos-syscall.h"

/* ── Семафоры ────────────────────────────────────────────────────────────── */

/* Число свободных единиц лежит в слове, и на этом же слове спят. Взять — это
 * уменьшить ненулевое сравнением-с-обменом; нуль — уснуть, пока он нуль. Кто
 * кладёт единицу, будит одного — если кто-то ждёт (`waiters`), иначе ядро не
 * зовётся вовсе. */

int sem_init(sem_t *sem, int shared, unsigned int value) {
    if (shared != 0) {
        /* Общих между процессами семафоров нет: процессы не делят памяти. */
        errno = ENOSYS;
        return -1;
    }
    if (value > (unsigned int)INT_MAX) {
        errno = EINVAL;
        return -1;
    }
    sem->value = value;
    sem->waiters = 0;
    return 0;
}

int sem_destroy(sem_t *sem) {
    (void)sem;
    return 0;
}

int sem_trywait(sem_t *sem) {
    unsigned int seen = __atomic_load_n(&sem->value, __ATOMIC_ACQUIRE);
    while (seen != 0) {
        if (__atomic_compare_exchange_n(&sem->value, &seen, seen - 1, 1, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) {
            return 0;
        }
    }
    errno = EAGAIN;
    return -1;
}

/* Сколько миллисекунд до срока по часам реального времени (так велит POSIX для
 * `sem_timedwait`), округлённо вверх; ноль — срок прошёл. */
static unsigned long millis_left(const struct timespec *deadline) {
    struct timespec now;
    clock_gettime(CLOCK_REALTIME, &now);
    long long left = (long long)(deadline->tv_sec - now.tv_sec) * 1000000000LL +
                     (long long)(deadline->tv_nsec - now.tv_nsec);
    return left <= 0 ? 0 : (unsigned long)((left + 999999) / 1000000);
}

static int sem_wait_until(sem_t *sem, const struct timespec *deadline) {
    for (;;) {
        if (sem_trywait(sem) == 0) {
            return 0;
        }
        unsigned long timeout = 0;
        if (deadline != NULL) {
            timeout = millis_left(deadline);
            if (timeout == 0) {
                errno = ETIMEDOUT;
                return -1;
            }
        }
        __atomic_fetch_add(&sem->waiters, 1, __ATOMIC_ACQ_REL);
        freeos_syscall(SYS_FUTEX_WAIT, (long)&sem->value, 0, (long)timeout);
        __atomic_fetch_sub(&sem->waiters, 1, __ATOMIC_ACQ_REL);
    }
}

int sem_wait(sem_t *sem) { return sem_wait_until(sem, NULL); }

int sem_timedwait(sem_t *sem, const struct timespec *deadline) {
    if (deadline->tv_nsec < 0 || deadline->tv_nsec >= 1000000000L) {
        errno = EINVAL;
        return -1;
    }
    return sem_wait_until(sem, deadline);
}

int sem_post(sem_t *sem) {
    unsigned int before = __atomic_fetch_add(&sem->value, 1, __ATOMIC_RELEASE);
    if (before == (unsigned int)INT_MAX) {
        __atomic_fetch_sub(&sem->value, 1, __ATOMIC_RELAXED);
        errno = EOVERFLOW;
        return -1;
    }
    if (__atomic_load_n(&sem->waiters, __ATOMIC_ACQUIRE) != 0) {
        freeos_syscall(SYS_FUTEX_WAKE, (long)&sem->value, 1, 0);
    }
    return 0;
}

int sem_getvalue(sem_t *sem, int *value) {
    *value = (int)__atomic_load_n(&sem->value, __ATOMIC_ACQUIRE);
    return 0;
}

sem_t *sem_open(const char *name, int flags, ...) {
    (void)name;
    (void)flags;
    errno = ENOSYS;
    return SEM_FAILED;
}

int sem_close(sem_t *sem) {
    (void)sem;
    errno = ENOSYS;
    return -1;
}

int sem_unlink(const char *name) {
    (void)name;
    errno = ENOSYS;
    return -1;
}

/* ── Динамическая загрузка: по таблице экспортов (фаза 60) ───────────────── */

static const char NO_LIBRARY[] = "FreeOS links programs statically; no such library is built in";
static const char NO_SYMBOL[] = "FreeOS links programs statically; no such symbol is built in";
static const char *dl_error;

/* «Библиотека» — сама программа: поиск во всей таблице. Отдельный объект, а
 * не `NULL`: `NULL` из `dlopen` значит отказ. */
static const struct freeos_export dl_self = {NULL, NULL, NULL};

/* Имя библиотеки без каталога, приставки `lib` и окончания. */
static void dl_short_name(const char *path, char *out, size_t size) {
    const char *base = strrchr(path, '/');
    base = base != NULL ? base + 1 : path;
    if (strncmp(base, "lib", 3) == 0 && base[3] != '\0') {
        base += 3;
    }
    snprintf(out, size, "%s", base);
    static const char *const suffixes[] = {".so", ".dll", ".dylib"};
    size_t length = strlen(out);
    for (size_t i = 0; i < sizeof(suffixes) / sizeof(suffixes[0]); i++) {
        size_t cut = strlen(suffixes[i]);
        if (length > cut && strcmp(out + length - cut, suffixes[i]) == 0) {
            out[length - cut] = '\0';
            break;
        }
    }
}

/* Ручка библиотеки — её первая запись в таблице: по ней `dlsym` знает имя. */
void *dlopen(const char *path, int flags) {
    (void)flags;
    if (path == NULL) {
        return (void *)&dl_self;
    }
    char name[256];
    dl_short_name(path, name, sizeof(name));
    for (const struct freeos_export *entry = freeos_exports; entry != NULL && entry->name != NULL; entry++) {
        if (strcmp(entry->library, name) == 0) {
            return (void *)entry;
        }
    }
    dl_error = NO_LIBRARY;
    return NULL;
}

void *dlsym(void *handle, const char *name) {
    const struct freeos_export *library = handle;
    int everywhere = library == NULL || library == &dl_self;
    for (const struct freeos_export *entry = freeos_exports; entry != NULL && entry->name != NULL; entry++) {
        if ((everywhere || strcmp(entry->library, library->library) == 0) && strcmp(entry->name, name) == 0) {
            return entry->address;
        }
    }
    dl_error = NO_SYMBOL;
    return NULL;
}

/* Закрывать нечего: «библиотека» — часть программы и живёт вместе с ней. */
int dlclose(void *handle) {
    (void)handle;
    return 0;
}

/* Сообщение отдаётся один раз и сбрасывается — так требует POSIX. */
char *dlerror(void) {
    const char *error = dl_error;
    dl_error = NULL;
    return (char *)error;
}

/* ── Журнал ──────────────────────────────────────────────────────────────── */

static const char *log_ident;
static int log_mask = 0xff;

void openlog(const char *ident, int option, int facility) {
    (void)option;
    (void)facility;
    log_ident = ident;
}

void closelog(void) { log_ident = NULL; }

int setlogmask(int mask) {
    int previous = log_mask;
    if (mask != 0) {
        log_mask = mask;
    }
    return previous;
}

void vsyslog(int priority, const char *format, va_list args) {
    if ((log_mask & LOG_MASK(priority & 7)) == 0) {
        return;
    }
    fprintf(stderr, "%s: <%d> ", log_ident != NULL ? log_ident : "syslog", priority & 7);
    vfprintf(stderr, format, args);
    fputc('\n', stderr);
}

void syslog(int priority, const char *format, ...) {
    va_list args;
    va_start(args, format);
    vsyslog(priority, format, args);
    va_end(args);
}

/* ── Ввод-вывод кусками ──────────────────────────────────────────────────── */

/* Кусок за куском; короткий ответ на куске кончает пачку — дальше читать или
 * писать значило бы оставить дыру там, где программа ждёт сплошные данные. */
ssize_t readv(int fd, const struct iovec *pieces, int count) {
    ssize_t total = 0;
    for (int index = 0; index < count; index++) {
        ssize_t done = read(fd, pieces[index].iov_base, pieces[index].iov_len);
        if (done < 0) {
            return total > 0 ? total : -1;
        }
        total += done;
        if ((size_t)done < pieces[index].iov_len) {
            break;
        }
    }
    return total;
}

ssize_t writev(int fd, const struct iovec *pieces, int count) {
    ssize_t total = 0;
    for (int index = 0; index < count; index++) {
        ssize_t done = write(fd, pieces[index].iov_base, pieces[index].iov_len);
        if (done < 0) {
            return total > 0 ? total : -1;
        }
        total += done;
        if ((size_t)done < pieces[index].iov_len) {
            break;
        }
    }
    return total;
}

/* ── Адреса IPv4 ─────────────────────────────────────────────────────────── */

/* Четыре десятичных числа через точку, каждое до 255, — только эта запись.
 * Старые формы `inet_aton` (восьмеричные, «a.b» с дробным хвостом) не
 * принимаются: их не пишет никто, а неверно понятый адрес хуже отказа. */
int inet_aton(const char *text, struct in_addr *out) {
    uint32_t value = 0;
    for (int part = 0; part < 4; part++) {
        if (*text < '0' || *text > '9') {
            return 0;
        }
        unsigned int number = 0;
        int digits = 0;
        while (*text >= '0' && *text <= '9') {
            number = number * 10 + (unsigned int)(*text++ - '0');
            if (++digits > 3 || number > 255) {
                return 0;
            }
        }
        value = (value << 8) | number;
        if (part < 3 && *text++ != '.') {
            return 0;
        }
    }
    if (*text != '\0') {
        return 0;
    }
    if (out != NULL) {
        out->s_addr = htonl(value);
    }
    return 1;
}

in_addr_t inet_addr(const char *text) {
    struct in_addr address;
    return inet_aton(text, &address) ? address.s_addr : INADDR_NONE;
}

char *inet_ntoa(struct in_addr address) {
    static char text[INET_ADDRSTRLEN];
    uint32_t value = ntohl(address.s_addr);
    snprintf(text, sizeof(text), "%u.%u.%u.%u", (unsigned)(value >> 24), (unsigned)((value >> 16) & 0xff),
             (unsigned)((value >> 8) & 0xff), (unsigned)(value & 0xff));
    return text;
}

int inet_pton(int family, const char *text, void *out) {
    if (family != AF_INET) {
        /* IPv6 у стека FreeOS нет — и разбирать его адреса незачем. */
        errno = EAFNOSUPPORT;
        return -1;
    }
    return inet_aton(text, (struct in_addr *)out);
}

const char *inet_ntop(int family, const void *address, char *out, socklen_t length) {
    if (family != AF_INET) {
        errno = EAFNOSUPPORT;
        return NULL;
    }
    const char *text = inet_ntoa(*(const struct in_addr *)address);
    if (strlen(text) + 1 > length) {
        errno = ENOSPC;
        return NULL;
    }
    strcpy(out, text);
    return out;
}

/* ── Время файла ─────────────────────────────────────────────────────────── */

/* Времена доступа и изменения (24.11) — через `SYS_UTIMES` (`files.c`). */
int freeos_set_path_times(const char *path, const struct timespec times[2]);

int utime(const char *path, const struct utimbuf *times) {
    if (times == NULL) {
        return freeos_set_path_times(path, NULL);
    }
    struct timespec both[2] = {{times->actime, 0}, {times->modtime, 0}};
    return freeos_set_path_times(path, both);
}

/* ── Имена: протоколы, хосты, адреса ─────────────────────────────────────── */

int h_errno;

static struct protoent PROTOCOLS[] = {
    {"ip", NULL, IPPROTO_IP},
    {"icmp", NULL, IPPROTO_ICMP},
    {"tcp", NULL, IPPROTO_TCP},
    {"udp", NULL, IPPROTO_UDP},
};

struct protoent *getprotobyname(const char *name) {
    for (size_t index = 0; index < sizeof(PROTOCOLS) / sizeof(PROTOCOLS[0]); index++) {
        if (strcmp(PROTOCOLS[index].p_name, name) == 0) {
            return &PROTOCOLS[index];
        }
    }
    return NULL;
}

struct protoent *getprotobynumber(int proto) {
    for (size_t index = 0; index < sizeof(PROTOCOLS) / sizeof(PROTOCOLS[0]); index++) {
        if (PROTOCOLS[index].p_proto == proto) {
            return &PROTOCOLS[index];
        }
    }
    return NULL;
}

/* `getservbyname`, `gethostbyname`, `getaddrinfo`, `freeaddrinfo`,
 * `gai_strerror` — в `socket.c` рядом с сокетами (фаза 65b): имя там
 * разрешается через `SYS_RESOLVE`. */

struct hostent *gethostbyaddr(const void *address, socklen_t length, int family) {
    (void)address;
    (void)length;
    (void)family;
    h_errno = HOST_NOT_FOUND;
    return NULL;
}

int getnameinfo(const struct sockaddr *address, socklen_t length, char *host, socklen_t host_length, char *service,
                socklen_t service_length, int flags) {
    (void)flags;
    if (address->sa_family != AF_INET || length < sizeof(struct sockaddr_in)) {
        return EAI_FAMILY;
    }
    const struct sockaddr_in *in = (const struct sockaddr_in *)address;
    if (host != NULL && inet_ntop(AF_INET, &in->sin_addr, host, host_length) == NULL) {
        return EAI_SYSTEM;
    }
    if (service != NULL && snprintf(service, service_length, "%u", ntohs(in->sin_port)) >= (int)service_length) {
        return EAI_SYSTEM;
    }
    return 0;
}


/* ── Личность (фаза 58b) ─────────────────────────────────────────────────── */

/* Действующая личность у нас совпадает с настоящей: программы с `setuid` в
 * системе нет, и права запуска — свойство программы, а не бит файла. */
uid_t getuid(void) { return (uid_t)freeos_syscall(SYS_GETUID, 0, 0, 0); }
uid_t geteuid(void) { return getuid(); }
gid_t getgid(void) { return (gid_t)freeos_syscall(SYS_GETGID, 0, 0, 0); }
gid_t getegid(void) { return getgid(); }

/* Дополнительных групп у процессов FossAi нет (22.12). */
int getgroups(int size, gid_t list[]) {
    (void)size;
    (void)list;
    return 0;
}

/* Сменить действующего пользователя на себя же — можно, на другого — нет. */
int seteuid(uid_t uid) {
    if (uid == geteuid()) {
        return 0;
    }
    errno = EPERM;
    return -1;
}

/* ── Пределы ─────────────────────────────────────────────────────────────── */

/* Три предела у нас настоящие и отвечают правдой: стек — тот, что выдало ядро
 * этому потоку (мегабайт у главного, фаза 58b), открытые файлы — стандартные
 * три и восемь мест таблицы. Остальные ядро не ставит, и ответ «без предела» —
 * тоже правда. Поменять предел нечем: `setrlimit` — `ENOSYS`. */
int getrlimit(int resource, struct rlimit *limit) {
    rlim_t value = RLIM_INFINITY;
    switch (resource) {
    case RLIMIT_STACK: {
        pthread_attr_t attr;
        void *low;
        size_t size;
        if (pthread_getattr_np(pthread_self(), &attr) != 0 || pthread_attr_getstack(&attr, &low, &size) != 0) {
            errno = EINVAL;
            return -1;
        }
        value = (rlim_t)size;
        break;
    }
    case RLIMIT_NOFILE:
        value = 3 + FREEOS_MAX_OPEN_FILES;
        break;
    case RLIMIT_CPU:
    case RLIMIT_FSIZE:
    case RLIMIT_DATA:
    case RLIMIT_CORE:
    case RLIMIT_AS:
        break;
    default:
        errno = EINVAL;
        return -1;
    }
    limit->rlim_cur = value;
    limit->rlim_max = value;
    return 0;
}

int setrlimit(int resource, const struct rlimit *limit) {
    (void)resource;
    (void)limit;
    errno = ENOSYS;
    return -1;
}

/* ── Сигналы ─────────────────────────────────────────────────────────────── */

/* Обработчики ведёт ядро (22.12, `SYS_SIGCTL`; раньше — только отказы
 * процессора, `SYS_SIGACTION` 09.11.2026): таблица, маска потока и запасной
 * стек у родной программы те же, что у программ Linux. Сигнал приходит на
 * выходе из системного вызова или на возврате из прерывания — поток в долгом
 * цикле без вызовов получает его не позже следующего тика; так родной CoreCLR
 * останавливает потоки для сборки мусора (`pthread_kill`, сигнал активации).
 * Послать сигнал можно только потоку своей программы (`pthread_kill`).
 *
 * Номера у picolibc свои (BSD: `SIGBUS` 10, `SIGUSR1` 30), у ядра — Linux:
 * таблица ниже. Ядро зовёт `signal_entry` с кадром Linux (номер, siginfo,
 * ucontext как в <ucontext.h>); она переводит номер и siginfo в раскладку
 * picolibc и зовёт обработчик программы, а её `ret` уходит в
 * `__freeos_sigreturn`. Таблица `handlers` — то, что видит `sigaction`
 * (прежний обработчик, флаги в раскладке picolibc). */
static struct sigaction handlers[NSIG];

#define SYS_SIGACTION 91
#define SYS_SIGRETURN 92
#define SYS_SIGCTL 108
#define SIGCTL_ACTION 1
#define SIGCTL_MASK 2
#define SIGCTL_ALTSTACK 3
#define SIGCTL_THREAD 4
#define ERR_NO_TASK (-18)

/* Флаги `struct kernel_sigaction` Linux. */
#define K_SA_SIGINFO 0x00000004UL
#define K_SA_RESTORER 0x04000000UL
#define K_SA_ONSTACK 0x08000000UL
#define K_SA_RESTART 0x10000000UL
#define K_SA_NODEFER 0x40000000UL
#define K_SA_RESETHAND 0x80000000UL

void __freeos_sigreturn(void);
#if defined(__x86_64__)
__asm__(".text\n.globl __freeos_sigreturn\n.type __freeos_sigreturn,@function\n"
        "__freeos_sigreturn:\n    mov $92, %eax\n    int $0x80\n    ud2\n");
#elif defined(__aarch64__)
__asm__(".text\n.globl __freeos_sigreturn\n.type __freeos_sigreturn,%function\n"
        "__freeos_sigreturn:\n    mov x8, #92\n    svc #0\n    brk #0\n");
#endif

/* Номер picolibc -> номер Linux у ядра; 0 — у ядра такого нет (`SIGEMT`,
 * `SIGLOST`: только таблица). */
static const unsigned char to_kernel[NSIG] = {
    [SIGHUP] = 1,    [SIGINT] = 2,    [SIGQUIT] = 3,   [SIGILL] = 4,     [SIGTRAP] = 5,   [SIGABRT] = 6,
    [SIGFPE] = 8,    [SIGKILL] = 9,   [SIGBUS] = 7,    [SIGSEGV] = 11,   [SIGSYS] = 31,   [SIGPIPE] = 13,
    [SIGALRM] = 14,  [SIGTERM] = 15,  [SIGURG] = 23,   [SIGSTOP] = 19,   [SIGTSTP] = 20,  [SIGCONT] = 18,
    [SIGCHLD] = 17,  [SIGTTIN] = 21,  [SIGTTOU] = 22,  [SIGIO] = 29,     [SIGXCPU] = 24,  [SIGXFSZ] = 25,
    [SIGVTALRM] = 26, [SIGPROF] = 27, [SIGWINCH] = 28, [SIGUSR1] = 10,   [SIGUSR2] = 12,
};

int freeos_signal_to_kernel(int sig) { return sig > 0 && sig < NSIG ? to_kernel[sig] : 0; }

static int libc_signal(int ksig) {
    for (int sig = 1; sig < NSIG; sig++) {
        if (to_kernel[sig] == ksig) {
            return sig;
        }
    }
    return 0;
}

/* Набор picolibc (бит `sig`) -> маска ядра (бит `номер Linux - 1`) и обратно. */
unsigned long long freeos_sigset_to_kernel(const sigset_t *set) {
    unsigned long long mask = 0;
    for (int sig = 1; sig < NSIG; sig++) {
        if (to_kernel[sig] != 0 && sigismember(set, sig)) {
            mask |= 1ULL << (to_kernel[sig] - 1);
        }
    }
    return mask;
}

void freeos_sigset_from_kernel(unsigned long long mask, sigset_t *set) {
    sigemptyset(set);
    for (int sig = 1; sig < NSIG; sig++) {
        if (to_kernel[sig] != 0 && (mask & (1ULL << (to_kernel[sig] - 1))) != 0) {
            sigaddset(set, sig);
        }
    }
}

static int is_fault(int ksig) { return ksig == 4 || ksig == 5 || ksig == 7 || ksig == 8 || ksig == 11; }

static void signal_entry(int ksig, void *kinfo, void *context) {
    int sig = libc_signal(ksig);
    if (sig <= 0 || sig >= NSIG) {
        return;
    }
    struct sigaction action = handlers[sig];
    if (action.sa_flags & SA_RESETHAND) {
        handlers[sig].sa_handler = SIG_DFL;
        handlers[sig].sa_flags &= ~SA_SIGINFO;
    }
    siginfo_t info;
    memset(&info, 0, sizeof info);
    info.si_signo = sig;
    /* siginfo Linux: si_code — смещение 8; отказ — si_addr в 16, сигнал от
     * потока (SI_TKILL и прочие <= 0) — pid и uid в 16 и 20. Послать родной
     * программе может только она сама, а `getpid` у родной программы —
     * номер потока, поэтому pid — свой (CoreCLR сверяет его с `getpid`). */
    info.si_code = *(int *)((char *)kinfo + 8);
    if (info.si_code <= 0) {
        info.si_pid = getpid();
        info.si_uid = *(unsigned int *)((char *)kinfo + 20);
    } else {
        info.si_addr = *(void **)((char *)kinfo + 16);
    }
    if (action.sa_flags & SA_SIGINFO) {
        if (action.sa_sigaction != NULL) {
            action.sa_sigaction(sig, &info, context);
        }
    } else if (action.sa_handler != SIG_DFL && action.sa_handler != SIG_IGN) {
        action.sa_handler(sig);
    }
}

int sigaction(int signal, const struct sigaction *action, struct sigaction *old) {
    if (signal <= 0 || signal >= NSIG || ((signal == SIGKILL || signal == SIGSTOP) && action != NULL)) {
        errno = EINVAL;
        return -1;
    }
    if (old != NULL) {
        *old = handlers[signal];
    }
    if (action != NULL) {
        handlers[signal] = *action;
        int ksig = to_kernel[signal];
        if (ksig != 0) {
            unsigned long handler;
            if (action->sa_flags & SA_SIGINFO) {
                handler = action->sa_sigaction != NULL ? (unsigned long)signal_entry : 0;
            } else if (action->sa_handler == SIG_IGN) {
                handler = 1;
            } else {
                handler = action->sa_handler == SIG_DFL ? 0 : (unsigned long)signal_entry;
            }
            unsigned long flags = K_SA_SIGINFO | K_SA_RESTORER;
            if (action->sa_flags & SA_ONSTACK) {
                flags |= K_SA_ONSTACK;
            }
            if (action->sa_flags & SA_RESTART) {
                flags |= K_SA_RESTART;
            }
            if (action->sa_flags & SA_RESETHAND) {
                flags |= K_SA_RESETHAND;
            }
            /* Отказ внутри обработчика отказа (wasm в wasm у SpiderMonkey) —
             * тоже сигналом, как было с 09.11. */
            if ((action->sa_flags & SA_NODEFER) || is_fault(ksig)) {
                flags |= K_SA_NODEFER;
            }
            unsigned long long request[4] = {handler, flags, (unsigned long)__freeos_sigreturn,
                                             freeos_sigset_to_kernel(&action->sa_mask)};
            long code = freeos_syscall(SYS_SIGCTL, SIGCTL_ACTION, ksig, (long)request);
            /* Старое ядро без SYS_SIGCTL — как раньше: отказы процессора, прочее
             * только в таблице. */
            if (code == FREEOS_ERR_NO_SYSCALL && is_fault(ksig)) {
                (void)freeos_syscall(SYS_SIGACTION, ksig, handler > 1 ? (long)signal_entry : 0,
                                     (long)__freeos_sigreturn);
            }
        }
    }
    return 0;
}

/* `how` picolibc (SETMASK 0, BLOCK 1, UNBLOCK 2) -> ядра (BLOCK 0, UNBLOCK 1,
 * SETMASK 2); набора нет — только узнать (3). Ответ — номер ошибки. */
int freeos_sigmask(int how, const sigset_t *set, sigset_t *old) {
    long khow;
    if (set == NULL) {
        khow = 3;
    } else if (how == SIG_BLOCK) {
        khow = 0;
    } else if (how == SIG_UNBLOCK) {
        khow = 1;
    } else if (how == SIG_SETMASK) {
        khow = 2;
    } else {
        return EINVAL;
    }
    unsigned long long request[2] = {set != NULL ? freeos_sigset_to_kernel(set) : 0, 0};
    long code = freeos_syscall(SYS_SIGCTL, SIGCTL_MASK, khow, (long)request);
    if (code < 0) {
        return code == FREEOS_ERR_BAD_ADDRESS ? EFAULT : code == FREEOS_ERR_NO_SYSCALL ? ENOSYS : EINVAL;
    }
    if (old != NULL) {
        freeos_sigset_from_kernel(request[1], old);
    }
    return 0;
}

/* Сигнал потоку своей программы по номеру задачи; ответ — номер ошибки. */
int freeos_signal_thread(long task, int signal) {
    if (signal < 0 || signal >= NSIG) {
        return EINVAL;
    }
    int ksig = signal == 0 ? 0 : to_kernel[signal];
    if (signal != 0 && ksig == 0) {
        return EINVAL;
    }
    long code = freeos_syscall(SYS_SIGCTL, SIGCTL_THREAD, task, ksig);
    if (code == 0) {
        return 0;
    }
    return code == ERR_NO_TASK ? ESRCH : code == FREEOS_ERR_NO_SYSCALL ? ENOSYS : EINVAL;
}

/* `stack_t` picolibc — та же раскладка, что у Linux (адрес, флаги, размер). */
int sigaltstack(const stack_t *stack, stack_t *old) {
    if (stack != NULL && (stack->ss_flags & SS_DISABLE) == 0 && stack->ss_size < MINSIGSTKSZ) {
        errno = ENOMEM;
        return -1;
    }
    long code = freeos_syscall(SYS_SIGCTL, SIGCTL_ALTSTACK, (long)stack, (long)old);
    if (code < 0) {
        errno = code == FREEOS_ERR_BAD_ADDRESS ? EFAULT : code == FREEOS_ERR_NO_SYSCALL ? ENOSYS : EINVAL;
        return -1;
    }
    return 0;
}

/* Ждать сигнала, который никто не пошлёт, — значит спать вечно. Ответ вместо
 * вечного сна: вызывающему лучше узнать, что ждать нечего. */
int sigsuspend(const sigset_t *mask) {
    (void)mask;
    errno = ENOSYS;
    return -1;
}

/* ── Ожидание дескрипторов ───────────────────────────────────────────────── */

/* `poll` поверх `SYS_POLL`. Сокетов ядро здесь не принимает (у них своё
 * пространство номеров, см. договор) — так же, как и сокеты в этой libc пока
 * отвечают `ENOSYS`. */
int poll(struct pollfd *fds, nfds_t count, int timeout) {
    enum { ON_STACK = 16 };
    struct freeos_pollfd local[ON_STACK];
    struct freeos_pollfd *table = local;
    if (count > ON_STACK) {
        table = malloc(count * sizeof(*table));
        if (table == NULL) {
            errno = ENOMEM;
            return -1;
        }
    }
    for (nfds_t at = 0; at < count; at++) {
        table[at].fd = fds[at].fd;
        table[at].wanted = ((fds[at].events & POLLIN) ? FREEOS_POLL_IN : 0) |
                           ((fds[at].events & POLLOUT) ? FREEOS_POLL_OUT : 0);
        table[at].ready = 0;
    }
    long wait = timeout < 0 ? FREEOS_POLL_FOREVER : timeout;
    long ready = freeos_syscall(SYS_POLL, (long)table, (long)count, wait);
    if (ready >= 0) {
        for (nfds_t at = 0; at < count; at++) {
            uint32_t got = table[at].ready;
            fds[at].revents = (short)(((got & FREEOS_POLL_IN) ? POLLIN : 0) | ((got & FREEOS_POLL_OUT) ? POLLOUT : 0) |
                                      ((got & FREEOS_POLL_HUP) ? POLLHUP : 0) |
                                      ((got & FREEOS_POLL_BAD) ? POLLNVAL : 0));
        }
    }
    if (table != local) {
        free(table);
    }
    return ready < 0 ? freeos_set_errno(ready) : (int)ready;
}

/* `select` — тот же `poll`, разложенный по трём наборам. Исключительных
 * состояний у наших дескрипторов нет, третий набор всегда пуст на выходе. */
int select(int count, fd_set *readable, fd_set *writable, fd_set *exceptional, struct timeval *timeout) {
    if (count < 0 || count > FD_SETSIZE) {
        errno = EINVAL;
        return -1;
    }
    struct pollfd table[FD_SETSIZE];
    nfds_t used = 0;
    for (int fd = 0; fd < count; fd++) {
        short events = (short)(((readable != NULL && FD_ISSET(fd, readable)) ? POLLIN : 0) |
                               ((writable != NULL && FD_ISSET(fd, writable)) ? POLLOUT : 0));
        if (events != 0) {
            table[used].fd = fd;
            table[used].events = events;
            table[used].revents = 0;
            used++;
        }
    }
    int wait = -1;
    if (timeout != NULL) {
        long long ms = (long long)timeout->tv_sec * 1000 + timeout->tv_usec / 1000;
        wait = ms > INT_MAX ? INT_MAX : (int)ms;
    }
    int answer = poll(table, used, wait);
    if (answer < 0) {
        return -1;
    }
    if (readable != NULL) {
        FD_ZERO(readable);
    }
    if (writable != NULL) {
        FD_ZERO(writable);
    }
    if (exceptional != NULL) {
        FD_ZERO(exceptional);
    }
    int marked = 0;
    for (nfds_t at = 0; at < used; at++) {
        if ((table[at].revents & POLLNVAL) != 0) {
            errno = EBADF;
            return -1;
        }
        if (readable != NULL && (table[at].revents & (POLLIN | POLLHUP)) != 0) {
            FD_SET(table[at].fd, readable);
            marked++;
        }
        if (writable != NULL && (table[at].revents & POLLOUT) != 0) {
            FD_SET(table[at].fd, writable);
            marked++;
        }
    }
    return marked;
}

/* ── Терминал ────────────────────────────────────────────────────────────── */

/* У терминала два режима (`SYS_TTYMODE`): строка с эхом и нажатие без эха.
 * `termios` описывает больше, и то, что в два режима не ложится, не
 * выдумывается: режим выбирается по `ICANON`, а `tcgetattr` после этого
 * отвечает тем, что стоит на самом деле. Режим принадлежит программе — ядро
 * вернёт строчный само, когда она закончится. */
static int raw_mode;

static int require_tty(int fd) {
    if (!isatty(fd)) {
        errno = ENOTTY;
        return -1;
    }
    return 0;
}

int tcgetattr(int fd, struct termios *out) {
    if (require_tty(fd) != 0) {
        return -1;
    }
    memset(out, 0, sizeof(*out));
    out->c_lflag = raw_mode ? 0 : (ICANON | ECHO);
    return 0;
}

int tcsetattr(int fd, int when, const struct termios *in) {
    (void)when;
    if (require_tty(fd) != 0) {
        return -1;
    }
    int raw = (in->c_lflag & ICANON) == 0;
    long code = freeos_syscall(SYS_TTYMODE, raw ? FREEOS_TTY_RAW : FREEOS_TTY_LINE, 0, 0);
    if (code < 0) {
        return freeos_set_errno(code);
    }
    raw_mode = raw;
    return 0;
}

/* Сбросить непрочитанный ввод: вычитать всё, что готово прямо сейчас. Буфера
 * вывода у терминала нет — он рисуется сразу, сбрасывать там нечего. */
int tcflush(int fd, int queue) {
    if (require_tty(fd) != 0) {
        return -1;
    }
    if (queue == TCIFLUSH || queue == TCIOFLUSH) {
        struct pollfd one = {fd, POLLIN, 0};
        char scratch[64];
        while (poll(&one, 1, 0) > 0 && (one.revents & POLLIN) != 0) {
            if (read(fd, scratch, sizeof(scratch)) <= 0) {
                break;
            }
        }
    }
    return 0;
}

/* `ioctl` — `FIONREAD` и `FIONBIO` (у сокета, фаза 65b). `FIONREAD` отвечает «хоть один байт» или «ни
 * одного»: сколько именно лежит в канале или в терминале, ядро наружу не
 * говорит, а `poll` отвечает на главный вопрос — будет ли `read` ждать.
 * Преуменьшить здесь безопасно (читающий прочтёт не всё за раз), преувеличить —
 * нет. */
int ioctl(int fd, unsigned long op, void *param) {
    if (op == FIONREAD) {
        struct pollfd one = {fd, POLLIN, 0};
        if (poll(&one, 1, 0) < 0) {
            return -1;
        }
        if ((one.revents & POLLNVAL) != 0) {
            errno = EBADF;
            return -1;
        }
        *(int *)param = (one.revents & POLLIN) != 0 ? 1 : 0;
        return 0;
    }
    /* Неблокирующий режим — у сокета (фаза 65b) и канала (фаза 66b): тем
     * же путём, что `fcntl(F_SETFL)`. */
    if (op == FIONBIO) {
        int flags = fcntl(fd, F_GETFL);
        if (flags < 0) {
            return -1;
        }
        return fcntl(fd, F_SETFL, *(int *)param != 0 ? (flags | O_NONBLOCK) : (flags & ~O_NONBLOCK));
    }
    errno = ENOTTY;
    return -1;
}

/* ── Советы о памяти ─────────────────────────────────────────────────────── */

/* Совет по POSIX — совет: его вправе не исполнить, содержимое страниц он не
 * меняет. Проверяются только аргументы. */
int posix_madvise(void *addr, size_t len, int advice) {
    (void)len;
    if (((uintptr_t)addr & 4095) != 0) {
        return EINVAL;
    }
    if (advice < POSIX_MADV_NORMAL || advice > POSIX_MADV_DONTNEED) {
        return EINVAL;
    }
    return 0;
}

/* `sysconf` (фаза 60): память и процессоры — из `SYS_SYSINFO`, остальное — как
 * у picolibc (у неё `sysconf` — слабое имя её `__fallback_sysconf`). Кадр ядра
 * и страница — одно и то же, 4 КиБ. */
long __fallback_sysconf(int name);

long sysconf(int name) {
    switch (name) {
    case _SC_NPROCESSORS_CONF:
    case _SC_NPROCESSORS_ONLN:
    case _SC_PHYS_PAGES:
    case _SC_AVPHYS_PAGES: {
        struct freeos_sysinfo info;
        long code = freeos_syscall(SYS_SYSINFO, (long)&info, 0, 0);
        if (code < 0) {
            return freeos_set_errno(code);
        }
        /* `SysInfo` считает память в байтах (`user_abi::SysInfo`), а POSIX
         * спрашивает страницы: до 21.12 здесь отдавались байты, и программа,
         * умножившая ответ на `_SC_PAGESIZE` (GC CoreCLR), видела терабайты. */
        if (name == _SC_PHYS_PAGES) {
            return (long)(info.frames_total / 4096);
        }
        if (name == _SC_AVPHYS_PAGES) {
            return (long)(info.frames_free / 4096);
        }
        return info.cpus > 0 ? (long)info.cpus : 1;
    }
    default:
        return __fallback_sysconf(name);
    }
}

/* `uname` (фаза 61b). Имя системы и процессор известны при сборке; версия —
 * из `/os-release`, который пишет установщик и образ обновления (`version=…`).
 * У «живой» системы с носителя этого файла нет, и версия там — `unknown`:
 * выдумать число значило бы соврать тому, кто по нему что-то решает. Имени
 * машины у системы пока нет вовсе — отвечаем её же именем, как Linux без
 * настроенного имени. */
static void uname_release(char *out, size_t size) {
    snprintf(out, size, "unknown");
    int fd = open("/os-release", O_RDONLY);
    if (fd < 0) {
        return;
    }
    char text[256];
    ssize_t got = read(fd, text, sizeof(text) - 1);
    close(fd);
    if (got <= 0) {
        return;
    }
    text[got] = '\0';
    for (char *line = text; line != NULL && *line != '\0';) {
        char *next = strchr(line, '\n');
        if (next != NULL) {
            *next++ = '\0';
        }
        if (strncmp(line, "version=", 8) == 0 && line[8] != '\0') {
            snprintf(out, size, "%s", line + 8);
            return;
        }
        line = next;
    }
}

/* Имя машины (фаза 66a) — то же, что `uname` кладёт в `nodename`. */
int gethostname(char *name, size_t size) {
    struct utsname about;
    if (uname(&about) != 0) {
        return -1;
    }
    size_t length = strlen(about.nodename);
    if (length + 1 > size) {
        errno = ENAMETOOLONG;
        return -1;
    }
    memcpy(name, about.nodename, length + 1);
    return 0;
}

int uname(struct utsname *name) {
    if (name == NULL) {
        errno = EFAULT;
        return -1;
    }
    memset(name, 0, sizeof(*name));
    snprintf(name->sysname, sizeof(name->sysname), "FreeOS");
    snprintf(name->nodename, sizeof(name->nodename), "freeos");
    uname_release(name->release, sizeof(name->release));
    snprintf(name->version, sizeof(name->version), "%s", name->release);
#if defined(__x86_64__)
    snprintf(name->machine, sizeof(name->machine), "x86_64");
#elif defined(__aarch64__)
    snprintf(name->machine, sizeof(name->machine), "aarch64");
#else
#error "uname: unknown architecture"
#endif
    return 0;
}

/* `madvise` — тот же совет, но с ответом через `errno` (фаза 60). */
int madvise(void *addr, size_t len, int advice) {
    int error = posix_madvise(addr, len, advice);
    if (error != 0) {
        errno = error;
        return -1;
    }
    return 0;
}

/* `msync`: отображения файлов у нас только на чтение, а у безымянной памяти
 * файла нет, — записывать назад нечего ни в одном случае. Проверяется только
 * выравнивание, как требует POSIX. */
int msync(void *addr, size_t len, int flags) {
    (void)len;
    (void)flags;
    if (((uintptr_t)addr & 4095) != 0) {
        errno = EINVAL;
        return -1;
    }
    return 0;
}

/* Закрепить страницы в памяти ядро не умеет: страницы отображённых файлов оно
 * вправе выбросить. Отказ, а не успех: обещание «не уйдёт на диск» давать
 * нечем. */
int mlock(const void *addr, size_t len) {
    (void)addr;
    (void)len;
    errno = ENOSYS;
    return -1;
}

int munlock(const void *addr, size_t len) {
    (void)addr;
    (void)len;
    errno = ENOSYS;
    return -1;
}

/* Приоритеты процессов (фаза 70d: `common` llama.cpp зовёт `setpriority`).
 * Уступчивости (`nice`) у планировщика нет: все задачи равны, и это ровно
 * приоритет 0. Его `getpriority` и называет, а `setpriority` принимает; любой
 * другой — `ENOSYS`, а не молчаливый успех: программа, повысившая себе
 * приоритет, обязана узнать, что он остался прежним. */
int getpriority(int which, id_t who) {
    (void)which;
    (void)who;
    errno = 0;
    return 0;
}

int setpriority(int which, id_t who, int value) {
    (void)which;
    (void)who;
    if (value == 0) {
        return 0;
    }
    errno = ENOSYS;
    return -1;
}
