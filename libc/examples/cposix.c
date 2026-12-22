/* Слой POSIX под чужую среду исполнения (фаза 58b).
 *
 * # Что она доказывает
 *
 * Что функции, которых не хватило компоновке Mono, не просто есть, а делают
 * то, что обещает POSIX, на настоящих вызовах ядра: текущий каталог и
 * относительные пути, каталоги с перечислением, канал с ожиданием, пределы,
 * таблица обработчиков сигналов. Каждая проверка устроена так, чтобы заглушка
 * с ответом «успех» её **не** прошла: перечисление обязано найти созданные
 * имена с их видом, канал — вернуть записанное, `rmdir` на файле — отказать.
 *
 * Аргумент — каталог, в котором можно писать (на загрузке с носителя корень
 * только на чтение). Итог — одна строка с числом проваленных.
 */

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/filio.h>
#include <sys/ioctl.h>
#include <sys/resource.h>
#include <sys/select.h>
#include <sys/stat.h>
#include <sys/utime.h>
#include <time.h>
#include <unistd.h>

static int failures;

static void ok(const char *what) { printf("cposix: ok %s\n", what); }

static void fail(const char *what) {
    printf("cposix: FAILED %s (errno %d: %s)\n", what, errno, strerror(errno));
    failures++;
}

static void check(int passed, const char *what) {
    if (passed) {
        ok(what);
    } else {
        fail(what);
    }
}

/* ── Текущий каталог и относительные пути ────────────────────────────────── */

static void check_cwd(const char *dir) {
    char here[256];
    int started_at_root = getcwd(here, sizeof(here)) != NULL && strcmp(here, "/") == 0;
    int moved = chdir(dir) == 0 && getcwd(here, sizeof(here)) != NULL && strcmp(here, dir) == 0;
    check(started_at_root && moved, "getcwd starts at / and follows chdir");

    /* Файл по относительному имени обязан оказаться в текущем каталоге —
     * проверяется по абсолютному пути, а не тем же относительным. */
    FILE *file = fopen("cposix.txt", "w");
    int wrote = file != NULL && fputs("relative\n", file) >= 0 && fclose(file) == 0;
    char full[300];
    snprintf(full, sizeof(full), "%s/cposix.txt", dir);
    struct stat info;
    check(wrote && stat(full, &info) == 0 && info.st_size == 9, "a relative path lands in the current directory");

    errno = 0;
    check(chdir("cposix.txt") == -1 && errno == ENOTDIR, "chdir into a file is ENOTDIR");
}

/* ── Каталоги ────────────────────────────────────────────────────────────── */

static void check_dirs(const char *dir) {
    int made = mkdir("sub", 0755) == 0;
    int saw_file = 0;
    int saw_dir = 0;
    DIR *list = opendir(".");
    if (list != NULL) {
        struct dirent *entry;
        while ((entry = readdir(list)) != NULL) {
            if (strcmp(entry->d_name, "cposix.txt") == 0 && entry->d_type == DT_REG) {
                saw_file = 1;
            }
            if (strcmp(entry->d_name, "sub") == 0 && entry->d_type == DT_DIR && entry->d_ino != 0) {
                saw_dir = 1;
            }
        }
        closedir(list);
    }
    check(made && saw_file && saw_dir, "mkdir, then readdir lists both names with their kinds");

    errno = 0;
    int refused = rmdir("cposix.txt") == -1 && errno == ENOTDIR;
    struct stat info;
    int removed = rmdir("sub") == 0 && stat("sub", &info) == -1 && errno == ENOENT;
    check(refused && removed, "rmdir refuses a file and removes a directory");

    /* `..` сворачивается и в `chdir`, и в `getcwd`. */
    char here[256];
    char parent[256];
    snprintf(parent, sizeof(parent), "%s", dir);
    char *slash = strrchr(parent, '/');
    if (slash != NULL) {
        *(slash == parent ? slash + 1 : slash) = '\0';
    }
    int up = chdir("..") == 0 && getcwd(here, sizeof(here)) != NULL && strcmp(here, parent) == 0;
    check(up && chdir(dir) == 0, "chdir .. folds the path");

    errno = 0;
    char link[16];
    int no_link = readlink("cposix.txt", link, sizeof(link)) == -1 && errno == EINVAL;
    check(no_link && access("cposix.txt", R_OK | W_OK) == 0 && access("nothing-here", F_OK) == -1,
          "access and readlink answer by stat");
    unlink("cposix.txt");
}

/* ── Канал, ожидание, дескрипторы ────────────────────────────────────────── */

static void check_pipe(void) {
    int ends[2];
    if (pipe(ends) != 0) {
        fail("pipe carries bytes and poll sees them");
        return;
    }
    struct pollfd one = {ends[0], POLLIN, 0};
    int empty = poll(&one, 1, 0) == 0;
    int wrote = write(ends[1], "ping", 4) == 4;
    int ready = poll(&one, 1, 1000) == 1 && (one.revents & POLLIN) != 0;
    int pending = -1;
    int told = ioctl(ends[0], FIONREAD, &pending) == 0 && pending > 0;
    fd_set readable;
    FD_ZERO(&readable);
    FD_SET(ends[0], &readable);
    struct timeval now = {0, 0};
    int selected = select(ends[0] + 1, &readable, NULL, NULL, &now) == 1 && FD_ISSET(ends[0], &readable);
    char got[8] = {0};
    int copy = dup(ends[0]);
    int read_back = copy >= 0 && read(copy, got, sizeof(got)) == 4 && memcmp(got, "ping", 4) == 0;
    check(empty && wrote && ready && told && selected && read_back, "pipe carries bytes and poll sees them");
    check(fcntl(ends[0], F_GETFD) == FD_CLOEXEC, "fcntl says close-on-exec");
    close(copy);
    close(ends[0]);
    close(ends[1]);
}

/* Стандартные потоки открыты, и `fstat` это видит (фаза 60): за ними терминал,
 * то есть символьное устройство. Mono проверяет каждый из трёх потоков
 * `fcntl(fd, F_GETFL)` и без ответа не открывает `Console`. */
/* Ждущий канал (фаза 66b). До неё канал из таблицы файлов не ждал никогда:
 * пустой отвечал `EAGAIN`, и блокирующий `read` программы на C возвращался
 * сразу. Писатель здесь — второй поток, который пишет с опозданием: `read`
 * обязан дождаться его, а не вернуть ошибку. */
static int late_writer_fd;

static void *late_writer(void *unused) {
    (void)unused;
    struct timespec pause = {0, 200 * 1000 * 1000};
    nanosleep(&pause, NULL);
    write(late_writer_fd, "late", 4);
    return NULL;
}

static void check_waiting_pipe(void) {
    int ends[2];
    if (pipe(ends) != 0) {
        fail("a blocking read waits for a late writer");
        return;
    }
    check((fcntl(ends[0], F_GETFL) & O_NONBLOCK) == 0, "pipe() gives a blocking pipe");
    late_writer_fd = ends[1];
    pthread_t thread;
    pthread_create(&thread, NULL, late_writer, NULL);
    char got[8] = {0};
    ssize_t read_now = read(ends[0], got, sizeof(got));
    check(read_now == 4 && memcmp(got, "late", 4) == 0, "a blocking read waits for a late writer");
    pthread_join(thread, NULL);
    /* Писателей не осталось — блокирующий `read` видит конец, ноль. */
    close(ends[1]);
    check(read(ends[0], got, sizeof(got)) == 0, "the end of a pipe reads as zero");
    close(ends[0]);

    int quick[2];
    if (pipe2(quick, O_NONBLOCK) != 0) {
        fail("pipe2(O_NONBLOCK) says EAGAIN");
        return;
    }
    errno = 0;
    check(read(quick[0], got, sizeof(got)) == -1 && errno == EAGAIN, "pipe2(O_NONBLOCK) says EAGAIN");
    check((fcntl(quick[0], F_GETFL) & O_NONBLOCK) != 0, "fcntl sees O_NONBLOCK on a pipe");
    check(fcntl(quick[0], F_SETFL, 0) == 0 && (fcntl(quick[0], F_GETFL) & O_NONBLOCK) == 0,
          "fcntl turns O_NONBLOCK off");
    close(quick[0]);
    close(quick[1]);
}

static void check_standard(void) {
    struct stat in;
    struct stat out;
    int terminal = fstat(0, &in) == 0 && S_ISCHR(in.st_mode) && fstat(1, &out) == 0 && S_ISCHR(out.st_mode);
    int open_all = fcntl(0, F_GETFL) != -1 && fcntl(1, F_GETFL) != -1 && fcntl(2, F_GETFL) != -1;
    check(terminal && open_all, "fstat and fcntl see the standard streams as a terminal");
}

/* ── Пределы, личность, сигналы ──────────────────────────────────────────── */

static void on_signal(int number) { (void)number; }

static void check_process(void) {
    struct rlimit stack;
    struct rlimit files;
    int limits = getrlimit(RLIMIT_STACK, &stack) == 0 && stack.rlim_cur >= 1024 * 1024 &&
                 getrlimit(RLIMIT_NOFILE, &files) == 0 && files.rlim_cur == 3 + 1024;
    /* 3 + 32 с фазы 65a, 3 + 1024 с 10.11 (OBSOS/Servo упирались в EMFILE,
     * `FREEOS_MAX_OPEN_FILES`); проверка отставала до 18.12. */
    printf("cposix: stack limit %lu, open files %lu\n", (unsigned long)stack.rlim_cur,
           (unsigned long)files.rlim_cur);
    check(limits, "getrlimit tells the real stack and file limits");

    struct sigaction want;
    struct sigaction was;
    memset(&want, 0, sizeof(want));
    want.sa_handler = on_signal;
    errno = 0;
    int kept = sigaction(SIGUSR1, &want, NULL) == 0 && sigaction(SIGUSR1, NULL, &was) == 0 &&
               was.sa_handler == on_signal;
    int refused = sigaction(SIGKILL, &want, NULL) == -1 && errno == EINVAL;
    check(kept && refused, "sigaction keeps a handler and refuses SIGKILL");

    check(getuid() == geteuid() && getgid() == getegid(), "getuid matches geteuid");
}

/* ── Времена файла (24.11) ───────────────────────────────────────────────── */

/* `stat` видит время изменения (было — ноль, и 7-Zip ставил архивам 1970
 * год), а `utime`, `futimens` и `utimensat` его ставят. Файл `cposix-old.txt`
 * остаётся с временем 1234567890 — по нему сценарий проверяет, что 7-Zip
 * переносит время в архив и обратно. */
static void check_times(void) {
    time_t now = time(NULL);
    int fd = open("cposix-times.txt", O_WRONLY | O_CREAT | O_TRUNC, 0644);
    struct stat info;
    int fresh = fd >= 0 && write(fd, "times\n", 6) == 6 && fstat(fd, &info) == 0 && info.st_mtime > now - 600 &&
                info.st_mtime < now + 600;
    check(fresh, "fstat of a new file says now in st_mtime");

    struct timespec times[2] = {{1000000000, 0}, {1500000000, 0}};
    int by_fd = fd >= 0 && futimens(fd, times) == 0 && close(fd) == 0 && stat("cposix-times.txt", &info) == 0 &&
                info.st_mtime == 1500000000 && info.st_atime == 1000000000;
    check(by_fd, "futimens sets both times");

    struct timespec keep_atime[2] = {{0, UTIME_OMIT}, {1600000000, 0}};
    int omit = utimensat(AT_FDCWD, "cposix-times.txt", keep_atime, 0) == 0 && stat("cposix-times.txt", &info) == 0 &&
               info.st_mtime == 1600000000 && info.st_atime == 1000000000;
    check(omit, "utimensat with UTIME_OMIT keeps the access time");

    int back_to_now = utimensat(AT_FDCWD, "cposix-times.txt", NULL, 0) == 0 && stat("cposix-times.txt", &info) == 0 &&
                      info.st_mtime > now - 600;
    check(back_to_now, "utimensat(NULL) sets now");
    unlink("cposix-times.txt");

    FILE *old = fopen("cposix-old.txt", "w");
    struct utimbuf stamp = {1234567890, 1234567890};
    int stamped = old != NULL && fputs("old file\n", old) >= 0 && fclose(old) == 0 &&
                  utime("cposix-old.txt", &stamp) == 0 && stat("cposix-old.txt", &info) == 0 &&
                  info.st_mtime == 1234567890;
    check(stamped, "utime stamps cposix-old.txt with 1234567890");
}

/* ── Сигналы потоку, маска, запасной стек, dup стандартного потока (22.12) ──
 *
 * На этом держится приостановка потоков сборщиком мусора родного CoreCLR:
 * сигнал доходит до потока, крутящегося в своём коде без единого системного
 * вызова (ядро доставляет его на возврате из прерывания таймера). */

static volatile sig_atomic_t got_usr1;
static char *volatile seen_stack;
static char alt_stack[64 * 1024];

static void on_usr1(int number, siginfo_t *info, void *context) {
    (void)context;
    char here;
    seen_stack = &here;
    if (number == SIGUSR1 && info->si_pid == getpid()) {
        got_usr1++;
    }
}

/* Крутится без вызовов ядра, пока не придёт сигнал (или ~несколько секунд). */
static void *spinner(void *arg) {
    (void)arg;
    volatile unsigned long spins = 0;
    while (!got_usr1 && spins < 4000000000UL) {
        spins++;
    }
    return NULL;
}

static void check_signals(void) {
    struct sigaction act;
    memset(&act, 0, sizeof(act));
    act.sa_sigaction = on_usr1;
    act.sa_flags = SA_SIGINFO;
    sigaction(SIGUSR1, &act, NULL);

    got_usr1 = 0;
    pthread_t thread;
    int started = pthread_create(&thread, NULL, spinner, NULL) == 0;
    struct timespec pause = {0, 50 * 1000 * 1000};
    nanosleep(&pause, NULL);
    int sent = started && pthread_kill(thread, SIGUSR1) == 0;
    if (started) {
        pthread_join(thread, NULL);
    }
    check(sent && got_usr1 == 1, "pthread_kill reaches a thread spinning without system calls");

    sigset_t block;
    sigset_t was;
    sigemptyset(&block);
    sigaddset(&block, SIGUSR1);
    got_usr1 = 0;
    int masked = pthread_sigmask(SIG_BLOCK, &block, &was) == 0;
    pthread_kill(pthread_self(), SIGUSR1);
    int held = got_usr1 == 0;
    sigset_t now;
    int reads = sigprocmask(SIG_SETMASK, NULL, &now) == 0 && sigismember(&now, SIGUSR1);
    pthread_sigmask(SIG_SETMASK, &was, NULL);
    check(masked && held && reads && got_usr1 == 1, "a blocked signal waits for the mask and arrives when unblocked");

    stack_t alt;
    memset(&alt, 0, sizeof(alt));
    alt.ss_sp = alt_stack;
    alt.ss_size = sizeof(alt_stack);
    act.sa_flags = SA_SIGINFO | SA_ONSTACK;
    sigaction(SIGUSR1, &act, NULL);
    int set = sigaltstack(&alt, NULL) == 0;
    got_usr1 = 0;
    seen_stack = NULL;
    pthread_kill(pthread_self(), SIGUSR1);
    int on_alt = got_usr1 == 1 && seen_stack >= alt_stack && seen_stack < alt_stack + sizeof(alt_stack);
    stack_t back;
    int asked = sigaltstack(NULL, &back) == 0 && back.ss_sp == alt_stack && back.ss_size == sizeof(alt_stack);
    alt.ss_flags = SS_DISABLE;
    sigaltstack(&alt, NULL);
    act.sa_handler = SIG_IGN;
    act.sa_flags = 0;
    sigaction(SIGUSR1, &act, NULL);
    check(set && on_alt && asked, "SA_ONSTACK runs the handler on the sigaltstack");

    static const char line[] = "cposix: dup(1) writes where stdout goes\n";
    int copy = dup(1);
    int wrote = copy >= 3 && write(copy, line, sizeof(line) - 1) == (ssize_t)(sizeof(line) - 1);
    check(wrote && close(copy) == 0, "dup of the standard output is a descriptor of its own");
}

int main(int argc, char **argv) {
    const char *dir = argc > 1 ? argv[1] : "/home/roman";
    printf("cposix: starting in %s\n", dir);
    check_cwd(dir);
    check_dirs(dir);
    check_pipe();
    check_waiting_pipe();
    check_standard();
    check_process();
    check_times();
    check_signals();
    printf("cposix: done, %d check(s) failed\n", failures);
    return failures == 0 ? 0 : 1;
}
