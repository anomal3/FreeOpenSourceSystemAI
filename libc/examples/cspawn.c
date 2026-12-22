/* `posix_spawn` и `waitpid` (21.12, `libc/freeos/spawn.c`): так родной clang
 * запускает компоновщик.
 *
 * Программа запускает саму себя (`/bin/cspawn child <код> <слово>`) и
 * проверяет, что: ребёнок получил аргументы (и слово с пробелом - одним
 * аргументом), `waitpid` вернул его код в `WEXITSTATUS`, `WNOHANG` не ждёт,
 * `posix_spawnp` находит программу по `PATH`, а запросы, которых ядро не
 * исполнит (33 слова, кавычка в слове, действия над дескрипторами), получают
 * отказ, а не молча урезанный запуск; `open(O_CREAT)` - права из `mode`. Итог - одна строка с числом проваленных. */

#include <errno.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int failed;

static void check(int ok, const char *what) {
    printf("cspawn: %s %s\n", ok ? "ok" : "FAILED", what);
    if (!ok) {
        failed++;
    }
}

static int child(int argc, char **argv) {
    /* argv: cspawn child <код> <слово> [sleep] */
    int code = argc > 2 ? atoi(argv[2]) : 99;
    if (argc > 3 && strcmp(argv[3], "two words") != 0) {
        return 98;
    }
    if (argc > 4 && strcmp(argv[4], "sleep") == 0) {
        struct timespec pause = {1, 0};
        nanosleep(&pause, NULL);
    }
    return code;
}

int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "child") == 0) {
        return child(argc, argv);
    }
    printf("cspawn: starting\n");
    /* Каталог, в котором можно писать (как у cposix): для проверки прав. */
    if (argc > 1 && chdir(argv[1]) != 0) {
        printf("cspawn: cannot enter %s (errno %d)\n", argv[1], errno);
    }
    const char *self = "/bin/cspawn";

    char *args[] = {"cspawn", "child", "7", "two words", NULL};
    pid_t pid = 0;
    int err = posix_spawn(&pid, self, NULL, NULL, args, NULL);
    int status = -1;
    pid_t got = err == 0 ? waitpid(pid, &status, 0) : -1;
    check(err == 0 && pid > 0, "posix_spawn starts a program");
    check(got == pid && WIFEXITED(status) && WEXITSTATUS(status) == 7,
          "waitpid returns its exit code, a word with a space is one argument");

    char *slow[] = {"cspawn", "child", "3", "two words", "sleep", NULL};
    err = posix_spawn(&pid, self, NULL, NULL, slow, NULL);
    got = err == 0 ? waitpid(pid, &status, WNOHANG) : -1;
    check(err == 0 && got == 0, "WNOHANG does not wait for a running program");
    got = err == 0 ? waitpid(pid, &status, 0) : -1;
    check(got == pid && WEXITSTATUS(status) == 3, "then waitpid waits for it");

    char *byname[] = {"cspawn", "child", "5", NULL};
    err = posix_spawnp(&pid, "cspawn", NULL, NULL, byname, NULL);
    got = err == 0 ? waitpid(pid, &status, 0) : -1;
    check(err == 0 && got == pid && WEXITSTATUS(status) == 5, "posix_spawnp finds a program in PATH");

    char *many[40];
    many[0] = "cspawn";
    for (int i = 1; i < 39; i++) {
        many[i] = "x";
    }
    many[39] = NULL;
    check(posix_spawn(&pid, self, NULL, NULL, many, NULL) == E2BIG, "more than 32 words is E2BIG");

    char *quote[] = {"cspawn", "a\"b", NULL};
    check(posix_spawn(&pid, self, NULL, NULL, quote, NULL) == EINVAL, "a quote inside a word is EINVAL");

    posix_spawn_file_actions_t actions;
    posix_spawn_file_actions_init(&actions);
    posix_spawn_file_actions_adddup2(&actions, 1, 2);
    check(posix_spawn(&pid, self, &actions, NULL, args, NULL) == ENOTSUP, "file actions are ENOTSUP");
    posix_spawn_file_actions_destroy(&actions);

    check(posix_spawn(&pid, "/bin/no-such-program", NULL, NULL, args, NULL) == ENOENT, "a missing program is ENOENT");
    check(waitpid(-1, &status, 0) == -1 && errno == ECHILD, "waitpid(-1) is ECHILD");
    check(fork() == -1 && errno == ENOSYS, "fork is ENOSYS");

    /* open(O_CREAT) без O_EXCL берёт права из mode (22.12: так ld.lld пишет
     * программу; fchmod у нас нет). */
    unlink("cspawn-mode.tmp");
    int fd = open("cspawn-mode.tmp", O_WRONLY | O_CREAT | O_TRUNC, 0755);
    struct stat info;
    int made = fd >= 0 && close(fd) == 0 && stat("cspawn-mode.tmp", &info) == 0;
    if (!made || (info.st_mode & 0777) != 0755) {
        printf("cspawn: open fd %d errno %d mode %o\n", fd, errno, made ? (unsigned)(info.st_mode & 07777) : 0u);
    }
    check(made && (info.st_mode & 0777) == 0755, "open(O_CREAT, 0755) makes the file 0755");
    fd = open("cspawn-mode.tmp", O_WRONLY | O_CREAT | O_TRUNC, 0600);
    check(fd >= 0 && close(fd) == 0 && stat("cspawn-mode.tmp", &info) == 0 && (info.st_mode & 0777) == 0755,
          "open(O_CREAT) of an existing file keeps its mode");
    unlink("cspawn-mode.tmp");

    printf("cspawn: done, %d check(s) failed\n", failed);
    return failed == 0 ? 0 : 1;
}
