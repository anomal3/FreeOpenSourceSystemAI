/* Родной CoreCLR (путь 2), замена моста (22.12): то, что у пути 1 давали
 * Linux и libfossai.so, - здесь, в самой программе `dotnet`.
 *
 *  1. libfossai (FossAi.Sdk, Avalonia.FossAi): те же функции и тот же API,
 *     что у libc/linux/libfossai.c, но вызов ядра - прямо, без шлюза
 *     /dev/fossai-sdk. Пропускаются те же номера, что у шлюза
 *     (`user::syscall::sdk_gateway`): у родной программы границы здесь нет
 *     (она сама может позвать что угодно), но ответ «отказ» у API должен
 *     быть одинаковым на обоих путях. Окна проверяют право `windows` пакета
 *     сами (у `/opt/dotnet/dotnet` оно есть).
 *  2. inotify поверх SYS_FSWATCH (FileSystemWatcher): очередь ядра не ждёт,
 *     а .NET читает её ждущим `read` в своём потоке - ожидание здесь, на
 *     `poll` по очереди и своему каналу пробуждения; `inotify_rm_watch`
 *     кладёт IN_IGNORED, как Linux, и без наблюдений `read` отдаёт 0
 *     (так .NET кончает поток наблюдения).
 *  3. Process.Start: `fork`/`execve` в системе нет; запуск - SYS_LAUNCH
 *     (каналы на stdin/stdout), конец ребёнка - SYS_WAIT в своём потоке и
 *     SIGCHLD себе (по нему System.Native зовёт waitpid).
 *  4. Таблицы DllImport для хоста: "fossai"/"libfossai" и "libc"/"libc.so.6"
 *     (P/Invoke в libc из C#: getpid, open, ioctl, posix_spawn...).
 *
 * Ничего не живёт в простое: поток наблюдения есть, пока жив ребёнок. */
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/inotify.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

int freeos_set_errno(long code);

static inline long fossai_raw_syscall(long number, long a0, long a1, long a2) {
    long result;
    __asm__ volatile("int $0x80" : "=a"(result) : "a"(number), "D"(a0), "S"(a1), "d"(a2) : "memory", "cc");
    return result;
}

/* Номера user_abi (crates/user-abi/src/lib.rs). */
enum {
    FS_SYS_SPAWN = 21,
    FS_SYS_WAIT = 22,
    FS_SYS_LAUNCH = 40,
    FS_SYS_WINOPEN = 53,
    FS_SYS_WINCOMMIT = 54,
    FS_SYS_WINEVENT = 55,
    FS_SYS_WINCLOSE = 56,
    FS_SYS_SYSINFO = 57,
    FS_SYS_KILL = 60,
    FS_SYS_WINRESIZE = 62,
    FS_SYS_WINSTYLE = 74,
    FS_SYS_WINTITLE = 75,
    FS_SYS_WINOWNER = 76,
    FS_SYS_WINPOPUP = 77,
    FS_SYS_WINPLACE = 78,
    FS_SYS_CLIPBOARD = 85,
    FS_SYS_WINCURSOR = 89,
    FS_SYS_FSWATCH = 93,
    FS_SYS_WINLIMITS = 96,
    FS_SYS_NOTIFY = 103,
    FS_SYS_SYSTEXT = 104,
};
#define FS_NOTIFY_MAX 1024
#define FS_ERR_AGAIN (-17)
#define FS_ERR_NO_TASK (-18)
#define FS_EXIT_FAULTED (-1)
#define FS_EXIT_KILLED (-13)
#define FS_SPAWN_INHERIT (~0ULL)
#define FS_LAUNCH_KEEP (-1LL)
#define FS_LAUNCH_LINE_MAX 255
#define FS_LAUNCH_WORDS_MAX 32

/* ── 1. libfossai ────────────────────────────────────────────────────────── */

/* Версия API библиотеки (как у libfossai.so) и «шлюза»: 2 - с окнами. */
#define FOSSAI_API_VERSION 1
#define FOSSAI_GATE_VERSION 2

int fossai_is_host(void) { return 1; }
int fossai_api_version(void) { return FOSSAI_API_VERSION; }
int fossai_gate_version(void) { return FOSSAI_GATE_VERSION; }

static int fossai_allowed(int number) {
    switch (number) {
    case FS_SYS_NOTIFY:
    case FS_SYS_SYSTEXT:
    case FS_SYS_CLIPBOARD:
    case FS_SYS_SYSINFO:
    case FS_SYS_WINOPEN:
    case FS_SYS_WINCOMMIT:
    case FS_SYS_WINEVENT:
    case FS_SYS_WINCLOSE:
    case FS_SYS_WINRESIZE:
    case FS_SYS_WINSTYLE:
    case FS_SYS_WINLIMITS:
    case FS_SYS_WINCURSOR:
    case FS_SYS_WINTITLE:
    case FS_SYS_WINOWNER:
    case FS_SYS_WINPOPUP:
    case FS_SYS_WINPLACE:
        return 1;
    default:
        return 0;
    }
}

/* Ответ ядра (отрицательный - user_abi::ERR_*); LLONG_MIN + 1 - номер не из
 * API (как отказ шлюза). */
long long fossai_syscall(int number, long long a0, long long a1, long long a2) {
    if (number < 0) {
        return LLONG_MIN;
    }
    if (!fossai_allowed(number)) {
        return LLONG_MIN + 1;
    }
    return fossai_raw_syscall(number, (long)a0, (long)a1, (long)a2);
}

int fossai_notify(const char *app, const char *title, const char *text) {
    static __thread char wire[FS_NOTIFY_MAX];
    size_t app_len = 0, used = 0;
    if (app) {
        for (const char *p = app; *p && app_len < 48; p++, app_len++)
            if (*p == '\n')
                break;
        memcpy(wire, app, app_len);
        used = app_len;
    }
    for (const char *p = title ? title : ""; *p && used < FS_NOTIFY_MAX - 1; p++)
        wire[used++] = *p == '\n' ? ' ' : *p;
    wire[used++] = '\n';
    size_t text_len = text ? strlen(text) : 0;
    if (text_len > FS_NOTIFY_MAX - used) {
        text_len = FS_NOTIFY_MAX - used;
        while (text_len > 0 && ((unsigned char)text[text_len] & 0xC0) == 0x80)
            text_len--;
    }
    memcpy(wire + used, text ? text : "", text_len);
    used += text_len;
    long long id = fossai_syscall(FS_SYS_NOTIFY, (long long)(uintptr_t)wire, (long long)used, (long long)app_len);
    return id > 0 && id <= INT_MAX ? (int)id : -1;
}

int fossai_systext(int key, char *buffer, int size) {
    if (key < 0 || size < 0)
        return -1;
    long long total = fossai_syscall(FS_SYS_SYSTEXT, key, (long long)(uintptr_t)buffer, size);
    if (total < 0 || total > INT_MAX)
        return -1;
    return (int)total;
}

/* ── 2. inotify поверх SYS_FSWATCH ───────────────────────────────────────── */

enum { FSWATCH_OPEN = 0, FSWATCH_ADD = 1, FSWATCH_REMOVE = 2, FSWATCH_READ = 3 };
enum { MAX_INOTIFY = 16, MAX_IGNORED = 64 };

struct inotify_instance {
    int fd;
    int nonblock;
    int watches;
    int wake_read;
    int wake_write;
    int ignored[MAX_IGNORED];
    int ignored_count;
    int closing;
};

static struct inotify_instance inotify_table[MAX_INOTIFY];
static int inotify_used;
static pthread_mutex_t inotify_lock = PTHREAD_MUTEX_INITIALIZER;

ssize_t __real_read(int fd, void *buf, size_t len);
ssize_t __real_write(int fd, const void *buf, size_t len);
int __real_close(int fd);

static struct inotify_instance *inotify_of(int fd) {
    if (fd < 0 || __atomic_load_n(&inotify_used, __ATOMIC_ACQUIRE) == 0) {
        return NULL;
    }
    for (int i = 0; i < MAX_INOTIFY; i++) {
        if (inotify_table[i].fd == fd) {
            return &inotify_table[i];
        }
    }
    return NULL;
}

static void inotify_wake(struct inotify_instance *in) {
    char byte = 1;
    (void)__real_write(in->wake_write, &byte, 1);
}

int inotify_init1(int flags) {
    long fd = fossai_raw_syscall(FS_SYS_FSWATCH, (long)FSWATCH_OPEN << 32, 0, 0);
    if (fd < 0) {
        return freeos_set_errno(fd);
    }
    int wake[2];
    if (pipe2(wake, O_NONBLOCK | O_CLOEXEC) != 0) {
        int saved = errno;
        __real_close((int)fd);
        errno = saved;
        return -1;
    }
    pthread_mutex_lock(&inotify_lock);
    for (int i = 0; i < MAX_INOTIFY; i++) {
        struct inotify_instance *in = &inotify_table[i];
        if (in->fd <= 0 && in->wake_read == 0) {
            memset(in, 0, sizeof(*in));
            in->fd = (int)fd;
            in->nonblock = (flags & IN_NONBLOCK) != 0;
            in->wake_read = wake[0];
            in->wake_write = wake[1];
            __atomic_add_fetch(&inotify_used, 1, __ATOMIC_RELEASE);
            pthread_mutex_unlock(&inotify_lock);
            return (int)fd;
        }
    }
    pthread_mutex_unlock(&inotify_lock);
    __real_close(wake[0]);
    __real_close(wake[1]);
    __real_close((int)fd);
    errno = EMFILE;
    return -1;
}

int inotify_init(void) { return inotify_init1(0); }

int inotify_add_watch(int fd, const char *path, uint32_t mask) {
    pthread_mutex_lock(&inotify_lock);
    struct inotify_instance *in = inotify_of(fd);
    pthread_mutex_unlock(&inotify_lock);
    if (in == NULL) {
        errno = EBADF;
        return -1;
    }
    size_t len = strlen(path);
    unsigned long arg = ((unsigned long)(mask & 0x0fffu) << 32) | (unsigned long)len;
    long wd = fossai_raw_syscall(FS_SYS_FSWATCH, ((long)FSWATCH_ADD << 32) | fd, (long)path, (long)arg);
    if (wd < 0) {
        return freeos_set_errno(wd);
    }
    pthread_mutex_lock(&inotify_lock);
    in->watches++;
    pthread_mutex_unlock(&inotify_lock);
    return (int)wd;
}

int inotify_rm_watch(int fd, int wd) {
    long done = fossai_raw_syscall(FS_SYS_FSWATCH, ((long)FSWATCH_REMOVE << 32) | fd, wd, 0);
    if (done < 0) {
        return freeos_set_errno(done);
    }
    pthread_mutex_lock(&inotify_lock);
    struct inotify_instance *in = inotify_of(fd);
    if (in != NULL) {
        if (in->watches > 0) {
            in->watches--;
        }
        if (in->ignored_count < MAX_IGNORED) {
            in->ignored[in->ignored_count++] = wd;
        }
        inotify_wake(in);
    }
    pthread_mutex_unlock(&inotify_lock);
    return 0;
}

/* Под замком: отдать накопленные IN_IGNORED. */
static ssize_t inotify_take_ignored(struct inotify_instance *in, void *buf, size_t len) {
    size_t used = 0;
    int taken = 0;
    while (taken < in->ignored_count && used + sizeof(struct inotify_event) <= len) {
        struct inotify_event event = {.wd = in->ignored[taken], .mask = IN_IGNORED, .cookie = 0, .len = 0};
        memcpy((char *)buf + used, &event, sizeof(event));
        used += sizeof(event);
        taken++;
    }
    memmove(in->ignored, in->ignored + taken, (size_t)(in->ignored_count - taken) * sizeof(int));
    in->ignored_count -= taken;
    return (ssize_t)used;
}

/* `read` очереди inotify: 1 - обработано (ответ в *result), 0 - не наша. */
int fossai_inotify_read(int fd, void *buf, size_t len, ssize_t *result) {
    if (__atomic_load_n(&inotify_used, __ATOMIC_ACQUIRE) == 0) {
        return 0;
    }
    pthread_mutex_lock(&inotify_lock);
    struct inotify_instance *in = inotify_of(fd);
    if (in == NULL) {
        pthread_mutex_unlock(&inotify_lock);
        return 0;
    }
    int wake_read = in->wake_read;
    pthread_mutex_unlock(&inotify_lock);
    if (len < sizeof(struct inotify_event)) {
        errno = EINVAL;
        *result = -1;
        return 1;
    }
    for (;;) {
        long got = fossai_raw_syscall(FS_SYS_FSWATCH, ((long)FSWATCH_READ << 32) | fd, (long)buf, (long)len);
        if (got < 0) {
            *result = freeos_set_errno(got);
            return 1;
        }
        pthread_mutex_lock(&inotify_lock);
        in = inotify_of(fd);
        if (in == NULL || in->closing) {
            pthread_mutex_unlock(&inotify_lock);
            *result = got;
            return 1;
        }
        if (got > 0) {
            pthread_mutex_unlock(&inotify_lock);
            *result = got;
            return 1;
        }
        ssize_t ignored = inotify_take_ignored(in, buf, len);
        int watches = in->watches;
        int nonblock = in->nonblock;
        pthread_mutex_unlock(&inotify_lock);
        if (ignored > 0) {
            *result = ignored;
            return 1;
        }
        if (watches == 0) {
            /* Наблюдений нет - конец, как у Linux после последнего rm_watch. */
            *result = 0;
            return 1;
        }
        if (nonblock) {
            errno = EAGAIN;
            *result = -1;
            return 1;
        }
        struct pollfd fds[2] = {{.fd = fd, .events = POLLIN}, {.fd = wake_read, .events = POLLIN}};
        int ready = poll(fds, 2, -1);
        if (ready < 0 && errno != EINTR) {
            *result = -1;
            return 1;
        }
        if (fds[1].revents & POLLIN) {
            char sink[16];
            while (__real_read(wake_read, sink, sizeof sink) > 0) {
            }
        }
    }
}

/* `close` очереди inotify: снять запись и разбудить ждущего. */
void fossai_inotify_close(int fd) {
    if (__atomic_load_n(&inotify_used, __ATOMIC_ACQUIRE) == 0) {
        return;
    }
    pthread_mutex_lock(&inotify_lock);
    struct inotify_instance *in = inotify_of(fd);
    if (in != NULL) {
        in->closing = 1;
        inotify_wake(in);
        __real_close(in->wake_write);
        __real_close(in->wake_read);
        memset(in, 0, sizeof(*in));
        in->fd = -1;
        __atomic_sub_fetch(&inotify_used, 1, __ATOMIC_RELEASE);
    }
    pthread_mutex_unlock(&inotify_lock);
}

/* ── 3. Запуск программ (Process.Start, posix_spawn из C#) ───────────────── */

struct fossai_launch {
    uint64_t command;
    uint64_t command_len;
    uint64_t who;
    int64_t stdin_fd;
    int64_t stdout_fd;
};

/* Добавить слово к строке запуска ядра (`launch_words`: слово с пробелом - в
 * кавычках, кавычку внутри передать нечем). */
static int add_word(char *line, size_t *used, int *words, const char *word) {
    if (++*words > FS_LAUNCH_WORDS_MAX) {
        return E2BIG;
    }
    if (strchr(word, '"') != NULL) {
        return EINVAL;
    }
    size_t len = strlen(word);
    int quote = len == 0 || strpbrk(word, " \t") != NULL;
    size_t need = (*used ? 1 : 0) + len + (quote ? 2 : 0);
    if (*used + need > FS_LAUNCH_LINE_MAX) {
        return E2BIG;
    }
    if (*used) {
        line[(*used)++] = ' ';
    }
    if (quote) {
        line[(*used)++] = '"';
    }
    memcpy(line + *used, word, len);
    *used += len;
    if (quote) {
        line[(*used)++] = '"';
    }
    line[*used] = 0;
    return 0;
}

static int is_file(const char *path) {
    struct stat st;
    return stat(path, &st) == 0 && S_ISREG(st.st_mode);
}

/* Строка запуска: `#!` сценария ядро у SYS_LAUNCH не читает - разбираем сами
 * (как ports/nativeutils/src/spawn.rs): /bin/sh и /bin/bash - bash корня
 * Debian, `/usr/bin/env X` - X по PATH. */
static int launch_line(char *line, const char *path, char *const argv[]) {
    size_t used = 0;
    int words = 0;
    int code;
    line[0] = 0;
    char head[128];
    int fd = open(path, O_RDONLY);
    ssize_t got = fd >= 0 ? __real_read(fd, head, sizeof head - 1) : -1;
    if (fd >= 0) {
        __real_close(fd);
    }
    if (got > 2 && head[0] == '#' && head[1] == '!') {
        head[got] = 0;
        char *end = strchr(head, '\n');
        if (end) {
            *end = 0;
        }
        char *save = NULL;
        char *interp = strtok_r(head + 2, " \t\r", &save);
        if (interp == NULL) {
            return ENOEXEC;
        }
        if (!strcmp(interp, "/bin/sh") || !strcmp(interp, "/bin/bash") || !strcmp(interp, "/usr/bin/sh") || !strcmp(interp, "/usr/bin/bash")) {
            if ((code = add_word(line, &used, &words, "/opt/debian/bin/bash")) != 0) {
                return code;
            }
        } else if (!strcmp(interp, "/usr/bin/env")) {
            char *named = strtok_r(NULL, " \t\r", &save);
            if (named == NULL) {
                return ENOEXEC;
            }
            char found[PATH_MAX];
            const char *dirs[] = {"/bin", "/usr/lib/coreutils/bin", "/opt/debian/usr/bin", "/opt/debian/bin"};
            int ok = 0;
            for (size_t i = 0; i < sizeof dirs / sizeof dirs[0] && !ok; i++) {
                snprintf(found, sizeof found, "%s/%s", dirs[i], named);
                ok = is_file(found);
            }
            if (!ok) {
                return ENOENT;
            }
            if ((code = add_word(line, &used, &words, found)) != 0) {
                return code;
            }
        } else {
            if ((code = add_word(line, &used, &words, interp)) != 0) {
                return code;
            }
            for (char *word; (word = strtok_r(NULL, " \t\r", &save)) != NULL;) {
                if ((code = add_word(line, &used, &words, word)) != 0) {
                    return code;
                }
            }
        }
    }
    if ((code = add_word(line, &used, &words, path)) != 0) {
        return code;
    }
    for (int i = 1; argv != NULL && argv[0] != NULL && argv[i] != NULL; i++) {
        if ((code = add_word(line, &used, &words, argv[i])) != 0) {
            return code;
        }
    }
    return 0;
}

/* Дети, запущенные отсюда: их конец ловит свой поток (SYS_WAIT ждёт), код
 * держится здесь до `waitpid` - как зомби Unix; запись ядра о кончившейся
 * задаче живёт не вечно. */
enum { MAX_CHILDREN = 64 };
static struct {
    long task;
    int done;
    int status;
} children[MAX_CHILDREN];
static pthread_mutex_t children_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t children_done = PTHREAD_COND_INITIALIZER;

static int trace_on(void) {
    const char *v = getenv("FOSSAI_DOTNET_TRACE");
    return v != NULL && v[0] == '1';
}

/* Код SYS_WAIT - в статус waitpid (как wait4 libc/freeos/spawn.c). */
static int wait_status(long code) {
    if (code == FS_EXIT_FAULTED) {
        return SIGSEGV;
    }
    if (code == FS_EXIT_KILLED) {
        return SIGKILL;
    }
    return (int)((code & 0xff) << 8);
}

static void remember_child(long task) {
    pthread_mutex_lock(&children_lock);
    for (int i = 0; i < MAX_CHILDREN; i++) {
        if (children[i].task == 0) {
            children[i].task = task;
            children[i].done = 0;
            children[i].status = 0;
            break;
        }
    }
    pthread_mutex_unlock(&children_lock);
}

/* Конец ребёнка: ждать его в своём потоке, запомнить код и сказать SIGCHLD
 * себе (по нему System.Native зовёт waitpid). */
static void *child_watch(void *arg) {
    long task = (long)(intptr_t)arg;
    long code = fossai_raw_syscall(FS_SYS_WAIT, task, 0, 0);
    pthread_mutex_lock(&children_lock);
    for (int i = 0; i < MAX_CHILDREN; i++) {
        if (children[i].task == task) {
            children[i].done = 1;
            children[i].status = wait_status(code);
        }
    }
    pthread_cond_broadcast(&children_done);
    pthread_mutex_unlock(&children_lock);
    if (trace_on()) {
        fprintf(stderr, "dotnet: child #%ld exited (%ld), SIGCHLD\n", task, code);
    }
    pthread_kill(pthread_self(), SIGCHLD);
    return NULL;
}

/* waitid(P_ALL, WEXITED | WNOHANG | WNOWAIT) System.Native (по нему .NET ищет
 * кончившегося ребёнка после SIGCHLD): первый кончившийся из своей таблицы, не
 * забирая. Прочие виды - отказ ECHILD (как у заглушки compat/src/native.c). */
int fossai_waitid(int idtype, int id, siginfo_t *info, int options) {
    (void)id;
    if (idtype == 0 /* P_ALL */ && info != NULL) {
        memset(info, 0, sizeof(*info));
        pthread_mutex_lock(&children_lock);
        for (int i = 0; i < MAX_CHILDREN; i++) {
            if (children[i].task != 0 && children[i].done) {
                info->si_pid = (pid_t)children[i].task;
                info->si_signo = SIGCHLD;
                pthread_mutex_unlock(&children_lock);
                return 0;
            }
        }
        int any = 0;
        for (int i = 0; i < MAX_CHILDREN; i++) {
            any |= children[i].task != 0;
        }
        pthread_mutex_unlock(&children_lock);
        if (any && (options & WNOHANG)) {
            return 0;
        }
    }
    errno = ECHILD;
    return -1;
}

/* waitpid для детей отсюда (System.Native: `#define waitpid` в
 * fossai-native.h; P/Invoke "libc"): код из своей таблицы; чужие номера -
 * waitpid libc. */
pid_t fossai_waitpid(pid_t pid, int *status, int options) {
    if (pid > 0) {
        pthread_mutex_lock(&children_lock);
        for (int i = 0; i < MAX_CHILDREN; i++) {
            if (children[i].task != pid) {
                continue;
            }
            while (!children[i].done) {
                if (options & WNOHANG) {
                    pthread_mutex_unlock(&children_lock);
                    return 0;
                }
                pthread_cond_wait(&children_done, &children_lock);
            }
            if (status != NULL) {
                *status = children[i].status;
            }
            children[i].task = 0;
            pthread_mutex_unlock(&children_lock);
            return pid;
        }
        pthread_mutex_unlock(&children_lock);
    }
    return waitpid(pid, status, options);
}

static void watch_child(long task) {
    pthread_t thread;
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 64 * 1024);
    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    if (pthread_create(&thread, &attr, child_watch, (void *)(intptr_t)task) != 0) {
        /* Без потока ребёнка заметит только опрос .NET (WaitForExit). */
    }
    pthread_attr_destroy(&attr);
}

/* Запустить `path` с аргументами; stdin/stdout - концы каналов (или -1 -
 * терминал). Ответ - номер задачи или -1 с errno. */
static long launch(const char *path, char *const argv[], int stdin_fd, int stdout_fd) {
    char line[FS_LAUNCH_LINE_MAX + 1];
    int code = launch_line(line, path, argv);
    if (code != 0) {
        errno = code;
        return -1;
    }
    struct fossai_launch request = {
        .command = (uint64_t)(uintptr_t)line,
        .command_len = strlen(line),
        .who = FS_SPAWN_INHERIT,
        .stdin_fd = stdin_fd >= 0 ? stdin_fd : FS_LAUNCH_KEEP,
        .stdout_fd = stdout_fd >= 0 ? stdout_fd : FS_LAUNCH_KEEP,
    };
    long task = fossai_raw_syscall(FS_SYS_LAUNCH, (long)(uintptr_t)&request, 0, 0);
    if (task < 0) {
        return freeos_set_errno(task);
    }
    if (trace_on()) {
        fprintf(stderr, "dotnet: launched #%ld: %s\n", task, line);
    }
    remember_child(task);
    watch_child(task);
    return task;
}

/* SystemNative_ForkAndExecProcess (ветка __freeos__ pal_process.c).
 * Окружение и рабочий каталог ядро ребёнку не передаёт (у SYS_LAUNCH их нет):
 * ребёнок получает окружение системы и каталог вкладки. Поток ошибок ребёнка
 * идёт в журнал системы: канал stderr, если просили, сразу кончается. */
int32_t fossai_fork_and_exec(const char *filename, char *const argv[], char *const envp[], const char *cwd,
                             int32_t redirect_stdin, int32_t redirect_stdout, int32_t redirect_stderr,
                             int32_t *child_pid, int32_t *stdin_fd, int32_t *stdout_fd, int32_t *stderr_fd) {
    (void)envp;
    (void)cwd;
    int in[2] = {-1, -1}, out[2] = {-1, -1}, err[2] = {-1, -1};
    *child_pid = -1;
    *stdin_fd = *stdout_fd = *stderr_fd = -1;
    if (access(filename, X_OK) != 0) {
        return -1;
    }
    if ((redirect_stdin && pipe2(in, O_CLOEXEC) != 0) || (redirect_stdout && pipe2(out, O_CLOEXEC) != 0) ||
        (redirect_stderr && pipe2(err, O_CLOEXEC) != 0)) {
        int saved = errno;
        for (int i = 0; i < 2; i++) {
            if (in[i] >= 0) __real_close(in[i]);
            if (out[i] >= 0) __real_close(out[i]);
            if (err[i] >= 0) __real_close(err[i]);
        }
        errno = saved;
        return -1;
    }
    long task = launch(filename, argv, in[0], out[1]);
    int saved = errno;
    if (in[0] >= 0) __real_close(in[0]);
    if (out[1] >= 0) __real_close(out[1]);
    if (err[1] >= 0) __real_close(err[1]);
    if (task < 0) {
        if (in[1] >= 0) __real_close(in[1]);
        if (out[0] >= 0) __real_close(out[0]);
        if (err[0] >= 0) __real_close(err[0]);
        errno = saved;
        return -1;
    }
    *child_pid = (int32_t)task;
    *stdin_fd = in[1];
    *stdout_fd = out[0];
    *stderr_fd = err[0];
    return 0;
}

/* SystemNative_Kill: сигналов чужой задаче в системе нет - есть «снять»
 * (SYS_KILL); сигнал 0 - жива ли задача. */
int32_t fossai_kill(int32_t pid, int32_t sig) {
    if (pid <= 0) {
        errno = EPERM;
        return -1;
    }
    if (sig == 0) {
        long state = fossai_raw_syscall(FS_SYS_WAIT, pid, 1, 0);
        if (state == FS_ERR_AGAIN) {
            return 0;
        }
        errno = ESRCH;
        return -1;
    }
    if (sig != SIGKILL && sig != SIGTERM) {
        errno = ENOTSUP;
        return -1;
    }
    long done = fossai_raw_syscall(FS_SYS_KILL, pid, 0, 0);
    return done < 0 ? freeos_set_errno(done) : 0;
}

/* posix_spawn для P/Invoke из C# (Avalonia.FossAi: окно выбора файла с
 * каналами на stdin/stdout): действия над дескрипторами - только dup2 конца
 * канала на 0 и 1 (на 2 - пропускается: поток ошибок идёт в журнал) и close. */
enum { PSFA_MAX = 6, PSFA_DUP2 = 1, PSFA_CLOSE = 2, PSFA_OPEN = 3 };
struct fossai_psfa {
    int count;
    struct {
        int kind;
        int fd;
        int to;
    } act[PSFA_MAX];
};

int fossai_psfa_init(struct fossai_psfa *a) {
    memset(a, 0, sizeof(*a));
    return 0;
}
int fossai_psfa_destroy(struct fossai_psfa *a) {
    (void)a;
    return 0;
}
static int psfa_add(struct fossai_psfa *a, int kind, int fd, int to) {
    if (a->count >= PSFA_MAX) {
        return ENOMEM;
    }
    a->act[a->count].kind = kind;
    a->act[a->count].fd = fd;
    a->act[a->count].to = to;
    a->count++;
    return 0;
}
int fossai_psfa_adddup2(struct fossai_psfa *a, int fd, int to) { return psfa_add(a, PSFA_DUP2, fd, to); }
int fossai_psfa_addclose(struct fossai_psfa *a, int fd) { return psfa_add(a, PSFA_CLOSE, fd, -1); }
int fossai_psfa_addopen(struct fossai_psfa *a, int fd, const char *path, int flags, int mode) {
    (void)path, (void)flags, (void)mode;
    return psfa_add(a, PSFA_OPEN, fd, -1);
}

int fossai_posix_spawn(int *pid, const char *path, const struct fossai_psfa *a, const void *attr, char *const argv[], char *const envp[]) {
    (void)attr, (void)envp;
    int in = -1, out = -1;
    for (int i = 0; a != NULL && i < a->count; i++) {
        if (a->act[i].kind == PSFA_OPEN) {
            return ENOTSUP;
        }
        if (a->act[i].kind == PSFA_DUP2) {
            if (a->act[i].to == 0) {
                in = a->act[i].fd;
            } else if (a->act[i].to == 1) {
                out = a->act[i].fd;
            } else if (a->act[i].to != 2) {
                return ENOTSUP;
            }
        }
    }
    if (!is_file(path)) {
        return ENOENT;
    }
    long task = launch(path, argv, in, out);
    if (task < 0) {
        return errno;
    }
    if (pid != NULL) {
        *pid = (int)task;
    }
    return 0;
}

int fossai_posix_spawnp(int *pid, const char *file, const struct fossai_psfa *a, const void *attr, char *const argv[], char *const envp[]) {
    if (strchr(file, '/') != NULL) {
        return fossai_posix_spawn(pid, file, a, attr, argv, envp);
    }
    const char *dirs[] = {"/bin", "/usr/lib/coreutils/bin", "/opt/debian/usr/bin", "/opt/debian/bin"};
    char found[PATH_MAX];
    for (size_t i = 0; i < sizeof dirs / sizeof dirs[0]; i++) {
        snprintf(found, sizeof found, "%s/%s", dirs[i], file);
        if (is_file(found)) {
            return fossai_posix_spawn(pid, found, a, attr, argv, envp);
        }
    }
    return ENOENT;
}

/* ── 4. Таблицы DllImport ────────────────────────────────────────────────── */

struct fossai_entry {
    const char *name;
    const void *address;
};

static const struct fossai_entry fossai_entries[] = {
    {"fossai_is_host", (const void *)fossai_is_host},
    {"fossai_api_version", (const void *)fossai_api_version},
    {"fossai_gate_version", (const void *)fossai_gate_version},
    {"fossai_syscall", (const void *)fossai_syscall},
    {"fossai_notify", (const void *)fossai_notify},
    {"fossai_systext", (const void *)fossai_systext},
    {NULL, NULL},
};

/* libc для P/Invoke из C# (`[DllImport("libc")]`, "libc.so.6"): функции,
 * которые программы .NET на Linux зовут чаще всего. Чего нет в списке -
 * EntryPointNotFoundException, как у Linux без такой функции. */
static const struct fossai_entry libc_entries[] = {
    {"getpid", (const void *)getpid},
    {"getppid", (const void *)getppid},
    {"getuid", (const void *)getuid},
    {"geteuid", (const void *)geteuid},
    {"getgid", (const void *)getgid},
    {"getegid", (const void *)getegid},
    {"open", (const void *)open},
    {"close", (const void *)close},
    {"read", (const void *)read},
    {"write", (const void *)write},
    {"lseek", (const void *)lseek},
    {"ioctl", (const void *)ioctl},
    {"fcntl", (const void *)fcntl},
    {"pipe", (const void *)pipe},
    {"pipe2", (const void *)pipe2},
    {"dup", (const void *)dup},
    {"isatty", (const void *)isatty},
    {"access", (const void *)access},
    {"unlink", (const void *)unlink},
    {"mkdir", (const void *)mkdir},
    {"rmdir", (const void *)rmdir},
    {"chmod", (const void *)chmod},
    {"rename", (const void *)rename},
    {"getcwd", (const void *)getcwd},
    {"getenv", (const void *)getenv},
    {"setenv", (const void *)setenv},
    {"unsetenv", (const void *)unsetenv},
    {"sysconf", (const void *)sysconf},
    {"sleep", (const void *)sleep},
    {"nanosleep", (const void *)nanosleep},
    {"clock_gettime", (const void *)clock_gettime},
    {"time", (const void *)time},
    {"strlen", (const void *)strlen},
    {"strerror", (const void *)strerror},
    {"malloc", (const void *)malloc},
    {"calloc", (const void *)calloc},
    {"realloc", (const void *)realloc},
    {"free", (const void *)free},
    {"memcpy", (const void *)memcpy},
    {"memset", (const void *)memset},
    {"poll", (const void *)poll},
    {"waitpid", (const void *)fossai_waitpid},
    {"kill", (const void *)fossai_kill},
    {"posix_spawn", (const void *)fossai_posix_spawn},
    {"posix_spawnp", (const void *)fossai_posix_spawnp},
    {"posix_spawn_file_actions_init", (const void *)fossai_psfa_init},
    {"posix_spawn_file_actions_destroy", (const void *)fossai_psfa_destroy},
    {"posix_spawn_file_actions_adddup2", (const void *)fossai_psfa_adddup2},
    {"posix_spawn_file_actions_addclose", (const void *)fossai_psfa_addclose},
    {"posix_spawn_file_actions_addopen", (const void *)fossai_psfa_addopen},
    {"inotify_init", (const void *)inotify_init},
    {"inotify_init1", (const void *)inotify_init1},
    {"inotify_add_watch", (const void *)inotify_add_watch},
    {"inotify_rm_watch", (const void *)inotify_rm_watch},
    {NULL, NULL},
};

static const void *lookup(const struct fossai_entry *table, const char *name) {
    for (; table->name != NULL; table++) {
        if (strcmp(table->name, name) == 0) {
            return table->address;
        }
    }
    return NULL;
}

const void *FossaiResolveDllImport(const char *name) { return lookup(fossai_entries, name); }
const void *LibcResolveDllImport(const char *name) { return lookup(libc_entries, name); }
