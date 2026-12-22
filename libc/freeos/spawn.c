/* Запуск программ по POSIX: `posix_spawn`, `waitpid`, `wait4` (21.12).
 *
 * Зачем: родной clang (ports/llvm) - драйвер, который запускает компоновщик
 * (`clang hello.c` -> `ld.lld`), а `llvm::sys::ExecuteAndWait` написан через
 * `posix_spawn` + `wait4`. `fork` в системе нет и не будет (см. `system` в
 * syscalls.c), поэтому `posix_spawn` здесь - не обёртка над `fork`+`execve`, а
 * прямо `SYS_SPAWN`, и границы у него те же, что у строки запуска ядра:
 *
 * - строка не длиннее 255 байт, слов не больше 32 (вместе с путём) - иначе
 *   `E2BIG`, а не молча обрезанные аргументы (ядро отбрасывает лишние слова);
 *   кто запускает с длинной строкой, пишет файл ответов (`@файл`);
 * - слово с пробелом уходит в кавычках (так ядро и делит строку,
 *   `launch_words`); кавычку внутри слова передать нечем - `EINVAL`;
 * - окружение и действия над дескрипторами ядро не передаёт: `envp` не
 *   спрашивается (программа получает обычное окружение системы), действия
 *   над дескрипторами - только пустой список (`ENOTSUP` на любое другое,
 *   включая `adddup2(1, 2)`: молча выполнить половину - хуже отказа);
 * - номер процесса - номер задачи ядра, его и ждёт `waitpid` (`SYS_WAIT`).
 *   Ждать «любого ребёнка» (`pid <= 0`) нельзя: родства задач ядро не помнит,
 *   ответ `ECHILD`.
 *
 * `getrusage` - только время процессора не меряется: нули (ответ честный -
 * «не учтено»), `alarm` - сигналов нет, будильник не ставится (ответ 0 -
 * «прежнего будильника не было»). `fork`/`execve` - `ENOSYS`. */

#define _GNU_SOURCE

#include <errno.h>
#include <limits.h>
#include <spawn.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

#include "freeos-internal.h"
#include "freeos-syscall.h"

/* Предел строки запуска ядра и число её слов (`user/mod.rs`: MAX_LINE,
 * MAX_ARGS). */
#define LAUNCH_LINE_MAX 255
#define LAUNCH_WORDS_MAX 32
#define WAIT_NOHANG_FLAG 1
#define ERR_AGAIN_CODE (-17)
#define ERR_NO_TASK_CODE (-18)
#define EXIT_FAULTED_CODE (-1)
#define EXIT_KILLED_CODE (-13)

/* Действия над дескрипторами: считаем только, были ли они. */
struct __posix_spawn_file_actions {
    int count;
};

struct __posix_spawnattr {
    short flags;
};

int posix_spawn_file_actions_init(posix_spawn_file_actions_t *actions) {
    struct __posix_spawn_file_actions *a = calloc(1, sizeof(*a));
    if (a == NULL) {
        return ENOMEM;
    }
    *actions = a;
    return 0;
}

int posix_spawn_file_actions_destroy(posix_spawn_file_actions_t *actions) {
    free(*actions);
    *actions = NULL;
    return 0;
}

static int note_action(posix_spawn_file_actions_t *actions) {
    if (actions == NULL || *actions == NULL) {
        return EINVAL;
    }
    (*actions)->count++;
    return 0;
}

int posix_spawn_file_actions_addopen(posix_spawn_file_actions_t *__restrict actions, int fd,
                                     const char *__restrict path, int flags, mode_t mode) {
    (void)fd, (void)path, (void)flags, (void)mode;
    return note_action(actions);
}

int posix_spawn_file_actions_adddup2(posix_spawn_file_actions_t *actions, int fd, int to) {
    (void)fd, (void)to;
    return note_action(actions);
}

int posix_spawn_file_actions_addclose(posix_spawn_file_actions_t *actions, int fd) {
    (void)fd;
    return note_action(actions);
}

int posix_spawnattr_init(posix_spawnattr_t *attr) {
    struct __posix_spawnattr *a = calloc(1, sizeof(*a));
    if (a == NULL) {
        return ENOMEM;
    }
    *attr = a;
    return 0;
}

int posix_spawnattr_destroy(posix_spawnattr_t *attr) {
    free(*attr);
    *attr = NULL;
    return 0;
}

int posix_spawnattr_setflags(posix_spawnattr_t *attr, short flags) {
    if (attr == NULL || *attr == NULL) {
        return EINVAL;
    }
    (*attr)->flags = flags;
    return 0;
}

int posix_spawnattr_getflags(const posix_spawnattr_t *__restrict attr, short *__restrict flags) {
    if (attr == NULL || *attr == NULL) {
        return EINVAL;
    }
    *flags = (*attr)->flags;
    return 0;
}

int posix_spawnattr_setsigmask(posix_spawnattr_t *__restrict attr, const sigset_t *__restrict mask) {
    (void)attr, (void)mask;
    return 0;
}

int posix_spawnattr_setsigdefault(posix_spawnattr_t *__restrict attr, const sigset_t *__restrict set) {
    (void)attr, (void)set;
    return 0;
}

/* Сложить строку запуска: путь и аргументы со второго (нулевой аргумент у
 * нас - всегда путь, его кладёт ядро). */
static int launch_line(char *out, const char *path, char *const argv[]) {
    size_t used = 0;
    int words = 0;
    for (int i = 0; i == 0 || (argv != NULL && argv[i] != NULL); i++) {
        const char *word = i == 0 ? path : argv[i];
        if (i > 0 && argv[i] == NULL) {
            break;
        }
        if (++words > LAUNCH_WORDS_MAX) {
            return E2BIG;
        }
        if (strchr(word, '"') != NULL) {
            return EINVAL;
        }
        size_t len = strlen(word);
        int quote = len == 0 || strpbrk(word, " \t") != NULL;
        size_t need = (used ? 1 : 0) + len + (quote ? 2 : 0);
        if (used + need > LAUNCH_LINE_MAX) {
            return E2BIG;
        }
        if (used) {
            out[used++] = ' ';
        }
        if (quote) {
            out[used++] = '"';
        }
        memcpy(out + used, word, len);
        used += len;
        if (quote) {
            out[used++] = '"';
        }
    }
    out[used] = '\0';
    return 0;
}

static int spawn_path(pid_t *pid, const char *path, const posix_spawn_file_actions_t *actions,
                      char *const argv[]) {
    if (actions != NULL && *actions != NULL && (*actions)->count != 0) {
        return ENOTSUP;
    }
    char line[LAUNCH_LINE_MAX + 1];
    int code = launch_line(line, path, argv);
    if (code != 0) {
        return code;
    }
    long task = freeos_syscall(SYS_SPAWN, (long)line, (long)strlen(line), FREEOS_SPAWN_INHERIT);
    if (task < 0) {
        int saved = errno;
        freeos_set_errno(task);
        code = errno;
        errno = saved;
        return code;
    }
    if (pid != NULL) {
        *pid = (pid_t)task;
    }
    return 0;
}

int posix_spawn(pid_t *__restrict pid, const char *__restrict path,
                const posix_spawn_file_actions_t *actions, const posix_spawnattr_t *__restrict attr,
                char *const argv[], char *const envp[]) {
    (void)attr, (void)envp;
    struct stat info;
    if (stat(path, &info) != 0) {
        return errno;
    }
    return spawn_path(pid, path, actions, argv);
}

/* `posix_spawnp`: имя без `/` ищется по `PATH` (по умолчанию `/bin`). */
int posix_spawnp(pid_t *__restrict pid, const char *__restrict file,
                 const posix_spawn_file_actions_t *actions, const posix_spawnattr_t *__restrict attr,
                 char *const argv[], char *const envp[]) {
    if (strchr(file, '/') != NULL) {
        return posix_spawn(pid, file, actions, attr, argv, envp);
    }
    const char *paths = getenv("PATH");
    if (paths == NULL || *paths == '\0') {
        paths = "/bin";
    }
    char candidate[PATH_MAX];
    for (const char *at = paths; *at != '\0';) {
        const char *end = strchr(at, ':');
        size_t len = end ? (size_t)(end - at) : strlen(at);
        if (len > 0 && len + 1 + strlen(file) < sizeof(candidate)) {
            memcpy(candidate, at, len);
            candidate[len] = '/';
            strcpy(candidate + len + 1, file);
            struct stat info;
            if (stat(candidate, &info) == 0 && S_ISREG(info.st_mode)) {
                return spawn_path(pid, candidate, actions, argv);
            }
        }
        at += len;
        if (*at == ':') {
            at++;
        }
    }
    return ENOENT;
}

pid_t wait4(pid_t pid, int *status, int options, struct rusage *usage) {
    if (usage != NULL) {
        memset(usage, 0, sizeof(*usage));
    }
    if (pid <= 0) {
        errno = ECHILD;
        return -1;
    }
    long code = freeos_syscall(SYS_WAIT, (long)pid, (options & WNOHANG) ? WAIT_NOHANG_FLAG : 0, 0);
    if (code == ERR_AGAIN_CODE && (options & WNOHANG)) {
        return 0;
    }
    if (code == ERR_NO_TASK_CODE) {
        errno = ECHILD;
        return -1;
    }
    if (status != NULL) {
        /* Снятая ядром программа - как убитая сигналом: SIGSEGV за ошибку
         * (`EXIT_FAULTED`), SIGKILL по просьбе (`EXIT_KILLED`); иначе код
         * программы в старшем байте, как у POSIX. */
        if (code == EXIT_FAULTED_CODE) {
            *status = 11;
        } else if (code == EXIT_KILLED_CODE) {
            *status = 9;
        } else {
            *status = (int)((code & 0xff) << 8);
        }
    }
    return pid;
}

pid_t waitpid(pid_t pid, int *status, int options) { return wait4(pid, status, options, NULL); }

pid_t wait(int *status) {
    (void)status;
    errno = ECHILD;
    return -1;
}

int getrusage(int who, struct rusage *usage) {
    (void)who;
    if (usage == NULL) {
        errno = EFAULT;
        return -1;
    }
    memset(usage, 0, sizeof(*usage));
    return 0;
}

unsigned alarm(unsigned seconds) {
    (void)seconds;
    return 0;
}

pid_t fork(void) {
    errno = ENOSYS;
    return -1;
}

int execve(const char *path, char *const argv[], char *const envp[]) {
    (void)path, (void)argv, (void)envp;
    errno = ENOSYS;
    return -1;
}

/* Сеансов и групп процессов нет: задача не помнит, кто её запустил. */
pid_t setsid(void) {
    errno = ENOSYS;
    return -1;
}

pid_t getsid(pid_t pid) {
    (void)pid;
    errno = ENOSYS;
    return -1;
}
