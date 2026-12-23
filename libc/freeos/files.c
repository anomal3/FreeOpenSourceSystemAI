/* Каталоги, текущий каталог и дескрипторы для программ на C (фаза 58b).
 *
 * Собрано по списку неразрешённых имён, который дала компоновка Mono нашим
 * набором, а не по памяти о POSIX. Каждая функция здесь — либо перевод на
 * вызов ядра, либо честный отказ с объяснением; правило то же, что в
 * `syscalls.c`: нереализованное возвращает ошибку, а не притворяется успехом.
 *
 * # Текущий каталог живёт здесь, а не в ядре
 *
 * У ядра текущего каталога нет: каждый вызов с путём получает путь целиком.
 * Программе на C он нужен — `getcwd`, `chdir` и пути без ведущей косой черты.
 * Поэтому он хранится в libc, и **каждая** функция с путём проводит путь через
 * `freeos_path`: относительный приклеивается к текущему каталогу, `.` и `..`
 * сворачиваются. Абсолютный уходит в ядро как есть — так, как ходил до этой
 * фазы. Начальный каталог — корень: запускающий свой каталог не передаёт, у
 * оболочки его тоже нет.
 *
 * `..` сворачивается по тексту пути, а не по диску: `a/../b` — это `b`, даже
 * если `a` нет. POSIX проходит путь по элементам и на несуществующем `a`
 * ответил бы `ENOENT`. Символьные ссылки (22.12, `SYS_SYMLINK`) ядро
 * проходит само по уже свёрнутому пути, поэтому `ссылка/..` — каталог, где
 * лежит ссылка, а не родитель её цели; `realpath` идёт по элементам, как POSIX.
 */

#define _GNU_SOURCE

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#include "freeos-internal.h"
#include "freeos-syscall.h"

/* ── Текущий каталог ─────────────────────────────────────────────────────── */

static char cwd[FREEOS_PATH_LIMIT + 1] = "/";

/* Дописать к `out` (длина `*len`) один элемент пути, свернув `.` и `..`. */
static int push_part(char *out, size_t *len, const char *part, size_t part_len) {
    if (part_len == 0 || (part_len == 1 && part[0] == '.')) {
        return 0;
    }
    if (part_len == 2 && part[0] == '.' && part[1] == '.') {
        /* Выше корня не подняться — как и везде: `/..` это `/`. */
        while (*len > 1 && out[*len - 1] != '/') {
            (*len)--;
        }
        if (*len > 1) {
            (*len)--;
        }
        out[*len] = '\0';
        return 0;
    }
    size_t need = *len + (*len > 1 ? 1 : 0) + part_len;
    if (need > FREEOS_PATH_LIMIT) {
        errno = ENAMETOOLONG;
        return -1;
    }
    if (*len > 1) {
        out[(*len)++] = '/';
    }
    memcpy(out + *len, part, part_len);
    *len += part_len;
    out[*len] = '\0';
    return 0;
}

/* Разложить `path` по элементам и дописать их к `out`. */
static int push_path(char *out, size_t *len, const char *path) {
    while (*path != '\0') {
        while (*path == '/') {
            path++;
        }
        const char *end = path;
        while (*end != '\0' && *end != '/') {
            end++;
        }
        if (push_part(out, len, path, (size_t)(end - path)) != 0) {
            return -1;
        }
        path = end;
    }
    return 0;
}

const char *freeos_path(const char *path, char *buf) {
    if (path == NULL) {
        errno = EFAULT;
        return NULL;
    }
    if (path[0] == '\0') {
        /* POSIX: пустой путь — `ENOENT`, а не текущий каталог. */
        errno = ENOENT;
        return NULL;
    }
    if (path[0] == '/') {
        return path;
    }
    size_t len = strlen(cwd);
    memcpy(buf, cwd, len + 1);
    return push_path(buf, &len, path) == 0 ? buf : NULL;
}

char *getcwd(char *buf, size_t size) {
    size_t len = strlen(cwd);
    if (buf == NULL) {
        /* Расширение glibc и BSD: память выделяет сама `getcwd`. Mono и
         * многие другие зовут её именно так. */
        size = size == 0 ? len + 1 : size;
        buf = malloc(size);
        if (buf == NULL) {
            errno = ENOMEM;
            return NULL;
        }
    }
    if (size == 0) {
        errno = EINVAL;
        return NULL;
    }
    if (len + 1 > size) {
        errno = ERANGE;
        return NULL;
    }
    memcpy(buf, cwd, len + 1);
    return buf;
}

int chdir(const char *path) {
    char buf[FREEOS_PATH_LIMIT + 1];
    char next[FREEOS_PATH_LIMIT + 1] = "/";
    const char *full = freeos_path(path, buf);
    if (full == NULL) {
        return -1;
    }
    /* Абсолютный путь тоже сворачивается: текущий каталог хранится в одном
     * виде, иначе `getcwd` вернула бы `/a/./b/..`. */
    size_t len = 1;
    if (push_path(next, &len, full) != 0) {
        return -1;
    }
    struct stat info;
    if (stat(next, &info) != 0) {
        return -1;
    }
    if (!S_ISDIR(info.st_mode)) {
        errno = ENOTDIR;
        return -1;
    }
    memcpy(cwd, next, len + 1);
    return 0;
}

/* ── Каталоги ────────────────────────────────────────────────────────────── */

int mkdir(const char *path, mode_t mode) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = freeos_path(path, buf);
    if (full == NULL) {
        return -1;
    }
    long code = freeos_syscall(SYS_MKDIR, (long)full, (long)strlen(full), (long)(mode & 07777));
    return code < 0 ? freeos_set_errno(code) : 0;
}

/* У ядра одно удаление на файл и пустой каталог (`SYS_REMOVE`); у POSIX их
 * два, и `rmdir` на файле обязана отказать. Проверка — до вызова. */
int rmdir(const char *path) {
    struct stat info;
    if (stat(path, &info) != 0) {
        return -1;
    }
    if (!S_ISDIR(info.st_mode)) {
        errno = ENOTDIR;
        return -1;
    }
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = freeos_path(path, buf);
    if (full == NULL) {
        return -1;
    }
    long code = freeos_syscall(SYS_REMOVE, (long)full, (long)strlen(full), 0);
    return code < 0 ? freeos_set_errno(code) : 0;
}

static void dirfd_remember(int fd, const char *path);

/* Каталог — дескриптор, открытый `SYS_OPEN`, из которого `SYS_READDIR` отдаёт
 * по записи. Список фиксируется при открытии (так обещает ядро), поэтому
 * `rewinddir` — это повторное открытие, а не сдвиг позиции. */
DIR *opendir(const char *path) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        return NULL;
    }
    struct stat info;
    if (fstat(fd, &info) != 0 || !S_ISDIR(info.st_mode)) {
        close(fd);
        errno = ENOTDIR;
        return NULL;
    }
    DIR *dir = calloc(1, sizeof(*dir));
    if (dir == NULL) {
        close(fd);
        errno = ENOMEM;
        return NULL;
    }
    dir->fd = fd;
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = freeos_path(path, buf);
    if (full != NULL) {
        dirfd_remember(fd, full);
    }
    return dir;
}

/* `d_ino` у нас номер записи по порядку, начиная с единицы, а не номер узла:
 * ядро номеров узлов не отдаёт, а ноль в `d_ino` старый код BSD читает как
 * «пустая запись» и пропускает. Сравнивать `d_ino` двух каталогов бессмысленно
 * — это и названо здесь. */
struct dirent *readdir(DIR *dir) {
    struct freeos_dirent entry;
    long code = freeos_syscall(SYS_READDIR, dir->fd, (long)&entry, (long)sizeof(entry));
    if (code < 0) {
        freeos_set_errno(code);
        return NULL;
    }
    if (code == 0) {
        /* Конец каталога — `NULL` без смены `errno`, так отличают его от
         * ошибки. */
        return NULL;
    }
    size_t len = entry.name_len < FREEOS_MAX_NAME ? entry.name_len : FREEOS_MAX_NAME;
    memcpy(dir->dirent.d_name, entry.name, len);
    dir->dirent.d_name[len] = '\0';
    /* Ссылку (22.12) ядро помечает битами `S_IFLNK` в `mode`. */
    dir->dirent.d_type = (entry.mode & S_IFMT) == S_IFLNK      ? DT_LNK
                         : entry.kind == FREEOS_KIND_DIRECTORY ? DT_DIR
                         : entry.kind == FREEOS_KIND_PIPE      ? DT_FIFO
                                                               : DT_REG;
    dir->count++;
    dir->dirent.d_ino = (ino_t)dir->count;
    return &dir->dirent;
}

int closedir(DIR *dir) {
    int code = close(dir->fd);
    free(dir);
    return code;
}

int dirfd(DIR *dir) { return dir->fd; }

/* ── Пути от каталога: `openat` и соседи (фаза 70d) ─────────────────────────
 *
 * Их зовёт `std::filesystem` из libc++ (`remove_all` идёт по дереву через
 * `openat`, `fdopendir` и `unlinkat`). У ядра нет пути «от дескриптора» —
 * каждый вызов получает путь целиком. Поэтому libc помнит, какой путь открыт
 * под каким дескриптором каталога: `openat` и `opendir` записывают, `close`
 * стирает. Дескриптор, которого в таблице нет (каталог открыт голым `open`,
 * или таблица полна), — `EBADF`: честнее, чем угадывать путь. */

#define DIRFD_SLOTS 64

static struct {
    int fd;
    int used; /* таблица в .bss: ноль — свободно */
    char path[FREEOS_PATH_LIMIT + 1];
} dirfds[DIRFD_SLOTS];

static void dirfd_remember(int fd, const char *path) {
    for (int index = 0; index < DIRFD_SLOTS; index++) {
        if (!dirfds[index].used) {
            dirfds[index].used = 1;
            dirfds[index].fd = fd;
            strncpy(dirfds[index].path, path, FREEOS_PATH_LIMIT);
            dirfds[index].path[FREEOS_PATH_LIMIT] = '\0';
            return;
        }
    }
}

void freeos_dirfd_forget(int fd) {
    for (int index = 0; index < DIRFD_SLOTS; index++) {
        if (dirfds[index].used && dirfds[index].fd == fd) {
            dirfds[index].used = 0;
        }
    }
}

/* Путь `path` от каталога `dir`: абсолютный и `AT_FDCWD` — как у всех
 * функций с путём, иначе — к пути, под которым `dir` был открыт. */
static const char *at_path(int dir, const char *path, char *buf) {
    if (path == NULL || path[0] == '\0' || path[0] == '/' || dir == AT_FDCWD) {
        return freeos_path(path, buf);
    }
    for (int index = 0; index < DIRFD_SLOTS; index++) {
        if (dirfds[index].used && dirfds[index].fd == dir) {
            size_t len = strlen(dirfds[index].path);
            memcpy(buf, dirfds[index].path, len + 1);
            return push_path(buf, &len, path) == 0 ? buf : NULL;
        }
    }
    errno = EBADF;
    return NULL;
}

int openat(int dir, const char *path, int flags, ...) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = at_path(dir, path, buf);
    if (full == NULL) {
        return -1;
    }
    int fd = open(full, flags & ~O_DIRECTORY);
    if (fd < 0) {
        return -1;
    }
    struct stat info;
    if (fstat(fd, &info) == 0 && S_ISDIR(info.st_mode)) {
        dirfd_remember(fd, full);
    } else if (flags & O_DIRECTORY) {
        close(fd);
        errno = ENOTDIR;
        return -1;
    }
    return fd;
}

DIR *fdopendir(int fd) {
    struct stat info;
    if (fstat(fd, &info) != 0) {
        return NULL;
    }
    if (!S_ISDIR(info.st_mode)) {
        errno = ENOTDIR;
        return NULL;
    }
    DIR *dir = calloc(1, sizeof(*dir));
    if (dir == NULL) {
        errno = ENOMEM;
        return NULL;
    }
    dir->fd = fd;
    return dir;
}

int unlinkat(int dir, const char *path, int flags) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = at_path(dir, path, buf);
    if (full == NULL) {
        return -1;
    }
    return (flags & AT_REMOVEDIR) ? rmdir(full) : unlink(full);
}

int fchmodat(int dir, const char *path, mode_t mode, int flags) {
    (void)flags;
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = at_path(dir, path, buf);
    return full == NULL ? -1 : chmod(full, mode);
}

/* `mkdirat` (22.12, из заглушек родного CoreCLR): путь от каталога — как у
 * остальных `*at`. */
int mkdirat(int dir, const char *path, mode_t mode) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = at_path(dir, path, buf);
    return full == NULL ? -1 : mkdir(full, mode);
}

/* Каталог с уникальным именем (22.12): `XXXXXX` в конце шаблона заменяются;
 * занято — следующая попытка. */
char *mkdtemp(char *template_) {
    size_t n = strlen(template_);
    if (n < 6 || strcmp(template_ + n - 6, "XXXXXX") != 0) {
        errno = EINVAL;
        return NULL;
    }
    static const char alphabet[] = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    uint64_t seed = (uint64_t)now.tv_nsec ^ ((uint64_t)now.tv_sec << 20) ^ (uint64_t)(uintptr_t)template_;
    for (int attempt = 0; attempt < 100; attempt++) {
        for (int i = 0; i < 6; i++) {
            seed = seed * 6364136223846793005ULL + 1442695040888963407ULL;
            template_[n - 6 + i] = alphabet[(seed >> 33) % (sizeof alphabet - 1)];
        }
        if (mkdir(template_, 0700) == 0) {
            return template_;
        }
        if (errno != EEXIST) {
            return NULL;
        }
    }
    errno = EEXIST;
    return NULL;
}

/* Именованных каналов и файлов устройств у файловых систем FossAi нет
 * (22.12): честный отказ, как у Linux на ФС без них. */
int mkfifo(const char *path, mode_t mode) {
    (void)path;
    (void)mode;
    errno = EPERM;
    return -1;
}

int mknod(const char *path, mode_t mode, dev_t dev) {
    (void)path;
    (void)mode;
    (void)dev;
    errno = EPERM;
    return -1;
}

/* `fstatat` (24.11, 7-Zip обходит каталог `fstatat(dirfd(dir), имя)`): путь от
 * каталога — как у остальных `*at`; `AT_SYMLINK_NOFOLLOW` (22.12) — `lstat`. */
int fstatat(int dir, const char *path, struct stat *out, int flags) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = at_path(dir, path, buf);
    if (full == NULL) {
        return -1;
    }
    return (flags & AT_SYMLINK_NOFOLLOW) ? lstat(full, out) : stat(full, out);
}

/* Времена файла (24.11) — `SYS_UTIMES`: путь (или дескриптор при длине 0) и
 * пара «доступ, изменение» в секундах; `UTIME_NOW`/`UTIME_OMIT` — как в POSIX.
 * Доли секунды отбрасываются: ext2 хранит целые секунды. 7-Zip так ставит
 * распакованным файлам их время из архива. */
#ifndef UTIME_NOW
#define UTIME_NOW ((1l << 30) - 1l)
#endif
#ifndef UTIME_OMIT
#define UTIME_OMIT ((1l << 30) - 2l)
#endif

static int64_t file_time(const struct timespec *t) {
    if (t->tv_nsec == UTIME_NOW) {
        return FREEOS_TIME_NOW;
    }
    if (t->tv_nsec == UTIME_OMIT) {
        return FREEOS_TIME_OMIT;
    }
    return (int64_t)t->tv_sec;
}

static int set_times(long target, long len, const struct timespec times[2]) {
    struct freeos_file_times wanted;
    long arg = 0;
    if (times != NULL) {
        wanted.atime = file_time(&times[0]);
        wanted.mtime = file_time(&times[1]);
        arg = (long)&wanted;
    }
    long code = freeos_syscall(SYS_UTIMES, target, len, arg);
    return code < 0 ? freeos_set_errno(code) : 0;
}

static long link_text(const char *full, char *buf, size_t size);

/* `AT_SYMLINK_NOFOLLOW` (22.12, `cp -a`, `touch -h`, `std::fs::set_times_nofollow`):
 * если последнее имя - символьная ссылка, времени у неё нет (таблица ссылок
 * ядра хранит только текст, `lstat` показывает нули) - вызов ничего не
 * делает и возвращает 0, как будто время поставлено. Иначе ядро пошло бы по
 * ссылке и переставило время чужого файла (цели), а `EPERM` ломал бы `cp -a`
 * каталога со ссылками. Не ссылка - то же, что без флага. */
int utimensat(int dir, const char *path, const struct timespec times[2], int flags) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = at_path(dir, path, buf);
    if (full == NULL) {
        return -1;
    }
    if (flags & AT_SYMLINK_NOFOLLOW) {
        char text[FREEOS_PATH_LIMIT + 1];
        if (link_text(full, text, sizeof text) >= 0) {
            return 0;
        }
    }
    return set_times((long)full, (long)strlen(full), times);
}

int futimens(int fd, const struct timespec times[2]) {
    return set_times(fd, 0, times);
}

/* `utimes`/`utime` — те же времена в старых видах. */
int freeos_set_path_times(const char *path, const struct timespec times[2]) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = freeos_path(path, buf);
    if (full == NULL) {
        return -1;
    }
    return set_times((long)full, (long)strlen(full), times);
}

/* Маска прав новых файлов (24.11, 7-Zip): ядро её не применяет — права
 * задаёт сам `open`/`mkdir`, — но программа вправе спросить и поставить свою;
 * значение живёт в процессе, по умолчанию 022, как у Linux. */
static mode_t file_mask = 022;

mode_t umask(mode_t mask) {
    mode_t old = file_mask;
    file_mask = mask & 0777;
    return old;
}

/* Маска для `open` с `O_CREAT` (syscalls.c, 22.12). */
mode_t freeos_umask_value(void) { return file_mask; }

/* Родителя процесса ядро не называет: вызова нет. 1 — «init», как у
 * осиротевшего процесса в Linux (7-Zip смешивает его в имя временного файла). */
pid_t getppid(void) { return 1; }

/* `renameat` и `renameat2` (08.11.2026, rustix у Servo): пути от каталогов —
 * как у остальных `*at`. Флаги `renameat2` (`RENAME_NOREPLACE`,
 * `RENAME_EXCHANGE`) ядро не умеет — `EINVAL`, а не тихо обычное
 * переименование: «не затирать» молча нарушенное — потерянный файл. */
int renameat(int from_dir, const char *from, int to_dir, const char *to) {
    char from_buf[FREEOS_PATH_LIMIT + 1];
    char to_buf[FREEOS_PATH_LIMIT + 1];
    const char *from_full = at_path(from_dir, from, from_buf);
    if (from_full == NULL) {
        return -1;
    }
    const char *to_full = at_path(to_dir, to, to_buf);
    return to_full == NULL ? -1 : rename(from_full, to_full);
}

int renameat2(int from_dir, const char *from, int to_dir, const char *to, unsigned int flags) {
    if (flags != 0) {
        errno = EINVAL;
        return -1;
    }
    return renameat(from_dir, from, to_dir, to);
}

/* `truncate` — through `ftruncate` (26.11.2026; before only to zero). */
int truncate(const char *path, off_t length) {
    int fd = open(path, length == 0 ? (O_WRONLY | O_TRUNC) : O_WRONLY);
    if (fd < 0) {
        return -1;
    }
    int code = length == 0 ? 0 : ftruncate(fd, length);
    int saved = errno;
    close(fd);
    errno = saved;
    return code;
}

/* Сведений о свободном месте на томе ядро не отдаёт: вызова нет. */
int statvfs(const char *path, struct statvfs *out) {
    (void)path;
    (void)out;
    errno = ENOSYS;
    return -1;
}

int fstatvfs(int fd, struct statvfs *out) {
    (void)fd;
    (void)out;
    errno = ENOSYS;
    return -1;
}

/* ── Пути, которых у нас нет ─────────────────────────────────────────────── */

/* Проверка прав по `stat`: владелец, группа, остальные — как у ядра. root
 * проходит чтение и запись всегда, исполнение — если хоть у кого-то есть бит
 * `x`; так же отвечает Linux. */
int access(const char *path, int mode) {
    struct stat info;
    if (stat(path, &info) != 0) {
        return -1;
    }
    if (mode == F_OK) {
        return 0;
    }
    uid_t uid = getuid();
    unsigned int bits;
    if (uid == 0) {
        bits = 06 | ((info.st_mode & 0111) != 0 ? 01 : 0);
    } else if (info.st_uid == uid) {
        bits = (info.st_mode >> 6) & 07;
    } else if (info.st_gid == getgid()) {
        bits = (info.st_mode >> 3) & 07;
    } else {
        bits = info.st_mode & 07;
    }
    unsigned int want = ((mode & R_OK) ? 04 : 0) | ((mode & W_OK) ? 02 : 0) | ((mode & X_OK) ? 01 : 0);
    if ((bits & want) != want) {
        errno = EACCES;
        return -1;
    }
    return 0;
}

/* ── Символьные ссылки (22.12) ───────────────────────────────────────────────
 *
 * `SYS_SYMLINK`: ссылки живут в таблице ядра, общей с программами Linux
 * (`readlink` Debian видит ссылку родного `ln -s`, и наоборот). Ядро идёт по
 * ним в `open`, `stat`, `chmod` и показывает их в `readdir` (`DT_LNK`), только
 * если программа сказала, что ссылки понимает, — это делает `_start`
 * (`freeos_links_start`). */

#define SYS_SYMLINK 110
#define FREEOS_SYMLINK_CREATE 1
#define FREEOS_SYMLINK_READ 2
#define FREEOS_SYMLINK_FOLLOW 3

struct freeos_link_request {
    uint64_t path;
    uint64_t path_len;
    uint64_t text;
    uint64_t text_len;
};

void freeos_links_start(void) {
    /* Старое ядро без вызова ответит `ERR_NO_SYSCALL` — ссылок просто нет. */
    freeos_syscall(SYS_SYMLINK, FREEOS_SYMLINK_FOLLOW, 1, 0);
}

/* Текст ссылки по полному пути: длина, `FREEOS_ERR_UNSUPPORTED` — не ссылка. */
static long link_text(const char *full, char *buf, size_t size) {
    struct freeos_link_request request = {(uint64_t)(uintptr_t)full, strlen(full), (uint64_t)(uintptr_t)buf, size};
    return freeos_syscall(SYS_SYMLINK, FREEOS_SYMLINK_READ, (long)&request, 0);
}

static ssize_t readlink_full(const char *full, char *buf, size_t size) {
    if (size == 0) {
        errno = EINVAL;
        return -1;
    }
    long code = link_text(full, buf, size);
    if (code >= 0) {
        return (ssize_t)code;
    }
    if (code != FREEOS_ERR_UNSUPPORTED) {
        return freeos_set_errno(code);
    }
    /* Не ссылка: есть — `EINVAL`, нет — ошибка `stat` (`ENOENT`). */
    struct stat info;
    if (stat(full, &info) != 0) {
        return -1;
    }
    errno = EINVAL;
    return -1;
}

ssize_t readlink(const char *path, char *buf, size_t size) {
    char path_buf[FREEOS_PATH_LIMIT + 1];
    const char *full = freeos_path(path, path_buf);
    return full == NULL ? -1 : readlink_full(full, buf, size);
}

ssize_t readlinkat(int dir, const char *path, char *buf, size_t size) {
    char path_buf[FREEOS_PATH_LIMIT + 1];
    const char *full = at_path(dir, path, path_buf);
    return full == NULL ? -1 : readlink_full(full, buf, size);
}

static int symlink_full(const char *target, const char *full) {
    if (target == NULL) {
        errno = EFAULT;
        return -1;
    }
    if (target[0] == '\0') {
        errno = ENOENT;
        return -1;
    }
    struct freeos_link_request request = {(uint64_t)(uintptr_t)full, strlen(full), (uint64_t)(uintptr_t)target, strlen(target)};
    long code = freeos_syscall(SYS_SYMLINK, FREEOS_SYMLINK_CREATE, (long)&request, 0);
    if (code == FREEOS_ERR_UNSUPPORTED) {
        /* Том без ссылок (FAT, exFAT, ISO, SMB) — как Linux на vfat. */
        errno = EPERM;
        return -1;
    }
    return code < 0 ? freeos_set_errno(code) : 0;
}

int symlink(const char *target, const char *path) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = freeos_path(path, buf);
    return full == NULL ? -1 : symlink_full(target, full);
}

int symlinkat(const char *target, int dir, const char *path) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = at_path(dir, path, buf);
    return full == NULL ? -1 : symlink_full(target, full);
}

int lstat(const char *path, struct stat *out) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = freeos_path(path, buf);
    if (full == NULL) {
        return -1;
    }
    char text[FREEOS_PATH_LIMIT + 1];
    long code = link_text(full, text, sizeof text);
    if (code < 0) {
        /* Не ссылка — то же, что `stat`: ссылки посреди пути ядро проходит. */
        return stat(full, out);
    }
    memset(out, 0, sizeof(*out));
    out->st_mode = S_IFLNK | 0777;
    out->st_size = (off_t)code;
    out->st_nlink = 1;
    out->st_blksize = 4096;
    /* Номера узла у ссылки нет: свой по пути (FNV-1a), со старшим битом —
     * не совпадёт с номерами файлов ядра. */
    uint64_t hash = 1469598103934665603ULL;
    for (const char *at = full; *at != '\0'; at++) {
        hash = (hash ^ (unsigned char)*at) * 1099511628211ULL;
    }
    out->st_ino = (ino_t)(hash | (1ULL << 62));
    return 0;
}

/* Length of an open file (26.11.2026): `SYS_FDCTL` `FDCTL_TRUNCATE`, the
 * file must be open for writing. SQLite (localStorage of OBSOS) truncates its
 * rollback journal with it. */
int ftruncate(int fd, off_t length) {
    if (length < 0) {
        errno = EINVAL;
        return -1;
    }
    long code = freeos_syscall(SYS_FDCTL, fd, FREEOS_FDCTL_TRUNCATE, (long)length);
    return code < 0 ? freeos_set_errno(code) : 0;
}

/* Кеша блоков у ядра нет — запись уходит на носитель до возврата из `write`.
 * Поэтому `fsync` проверяет дескриптор и отвечает успехом: сбрасывать нечего. */
int fsync(int fd) {
    struct stat info;
    return fstat(fd, &info);
}

int fdatasync(int fd) { return fsync(fd); }

/* По той же причине `sync` — пустое действие: всё записанное уже на носителе. */
void sync(void) {}

/* `realpath` — полный путь без `.`, `..` и ссылок (фаза 60; ссылки — 22.12).
 * Путь проходится по элементам, как POSIX: элемент-ссылка заменяется своим
 * текстом (абсолютный — с корня, относительный — от её каталога), не больше
 * 40 ссылок (`ELOOP`). Файл обязан существовать. */
char *realpath(const char *path, char *resolved) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = freeos_path(path, buf);
    if (full == NULL) {
        return NULL;
    }
    char rest[FREEOS_PATH_LIMIT + 1];
    char out[FREEOS_PATH_LIMIT + 1] = "/";
    char text[FREEOS_PATH_LIMIT + 1];
    size_t out_len = 1;
    int hops = 0;
    strncpy(rest, full, FREEOS_PATH_LIMIT);
    rest[FREEOS_PATH_LIMIT] = '\0';
    const char *at = rest;
    while (*at != '\0') {
        while (*at == '/') {
            at++;
        }
        const char *end = at;
        while (*end != '\0' && *end != '/') {
            end++;
        }
        size_t part = (size_t)(end - at);
        if (part == 0) {
            break;
        }
        int plain = !(part == 1 && at[0] == '.') && !(part == 2 && at[0] == '.' && at[1] == '.');
        size_t before = out_len;
        if (push_part(out, &out_len, at, part) != 0) {
            return NULL;
        }
        at = end;
        if (!plain) {
            continue;
        }
        long n = link_text(out, text, FREEOS_PATH_LIMIT);
        if (n < 0) {
            continue;
        }
        if (++hops > 40) {
            errno = ELOOP;
            return NULL;
        }
        text[n] = '\0';
        /* Остаток пути — за текстом ссылки. */
        size_t tail = strlen(at);
        if ((size_t)n + tail + 1 > FREEOS_PATH_LIMIT) {
            errno = ENAMETOOLONG;
            return NULL;
        }
        memmove(rest + n, at, tail + 1);
        memcpy(rest, text, (size_t)n);
        at = rest;
        if (text[0] == '/') {
            out_len = 1;
            out[1] = '\0';
        } else {
            /* Относительная — от каталога ссылки: убрать её имя. */
            out_len = before;
            out[out_len] = '\0';
        }
    }
    struct stat info;
    if (stat(out, &info) != 0) {
        return NULL;
    }
    if (resolved == NULL) {
        resolved = malloc(PATH_MAX);
        if (resolved == NULL) {
            errno = ENOMEM;
            return NULL;
        }
    }
    strncpy(resolved, out, PATH_MAX - 1);
    resolved[PATH_MAX - 1] = '\0';
    return resolved;
}

/* Права по пути — `SYS_CHMOD` (24.11; владельцу и root). FAT и exFAT прав
 * Unix не хранят: там ответ — успех без действия, как у Linux на vfat с
 * `quiet`, иначе 7-Zip, распаковывая на флешку, считал бы ошибкой каждый
 * файл.
 *
 * Время и жёсткие ссылки ядро менять не умеет: у него нет таких вызовов.
 * Отказ `ENOSYS`, а не успех, — программа, поставившая время, обязана узнать,
 * что оно осталось прежним. По дескриптору (23.12: `std::fs::copy` и
 * запись настроек WordCraft) — тот же вызов с длиной 0. */
int chmod(const char *path, mode_t mode) {
    char buf[FREEOS_PATH_LIMIT + 1];
    const char *full = freeos_path(path, buf);
    if (full == NULL) {
        return -1;
    }
    long code = freeos_syscall(SYS_CHMOD, (long)full, (long)strlen(full), (long)(mode & 07777));
    if (code == FREEOS_ERR_UNSUPPORTED) {
        return 0;
    }
    return code < 0 ? freeos_set_errno(code) : 0;
}

int fchmod(int fd, mode_t mode) {
    long code = freeos_syscall(SYS_CHMOD, (long)fd, 0, (long)(mode & 07777));
    if (code == FREEOS_ERR_UNSUPPORTED) {
        return 0;
    }
    return code < 0 ? freeos_set_errno(code) : 0;
}

/* Владельца тоже (N4: SQLite зовёт `fchown` для журнала, если запущен от
 * root, и отказ пропускает — без символа программа не компонуется). */
int chown(const char *path, uid_t owner, gid_t group) {
    (void)path;
    (void)owner;
    (void)group;
    errno = ENOSYS;
    return -1;
}

int lchown(const char *path, uid_t owner, gid_t group) {
    (void)path;
    (void)owner;
    (void)group;
    errno = ENOSYS;
    return -1;
}

int fchown(int fd, uid_t owner, gid_t group) {
    (void)fd;
    (void)owner;
    (void)group;
    errno = ENOSYS;
    return -1;
}

int utimes(const char *path, const struct timeval times[2]) {
    if (times == NULL) {
        return freeos_set_path_times(path, NULL);
    }
    struct timespec both[2] = {
        {times[0].tv_sec, times[0].tv_usec * 1000},
        {times[1].tv_sec, times[1].tv_usec * 1000},
    };
    return freeos_set_path_times(path, both);
}

int link(const char *target, const char *path) {
    (void)target;
    (void)path;
    errno = ENOSYS;
    return -1;
}

/* Блокировки файлов (08.11.2026) — `SYS_FLOCK`, одна таблица ядра на всю
 * систему, общая с программами Linux. Рекомендательные: читать и писать файл
 * не мешают, мешают только взять конфликтующую блокировку.
 *
 * `flock(2)` — на весь файл, владелец — открытый файл (все копии `dup`), с
 * блокировками `fcntl` не пересекается. Без `LOCK_NB` ждёт. */
int flock(int fd, int operation) {
    long code = freeos_syscall(SYS_FLOCK, fd, FREEOS_FLOCK_FILE, operation);
    if (code == FREEOS_ERR_AGAIN) {
        errno = EWOULDBLOCK;
        return -1;
    }
    return code < 0 ? freeos_set_errno(code) : 0;
}

/* `fcntl` `F_GETLK`/`F_SETLK`/`F_SETLKW`: блокировка диапазона байтов,
 * владелец — процесс (снимается при закрытии любого его дескриптора этого
 * файла и при выходе). Начало ядро ждёт уже от начала файла: `SEEK_CUR` и
 * `SEEK_END` пересчитываются здесь, отрицательная длина — тоже. Занято —
 * `EAGAIN` (SQLite и прочие понимают его как «занято»). */
static int lock_record(int fd, int op, struct flock *fl) {
    if (fl == NULL) {
        errno = EFAULT;
        return -1;
    }
    long long start = fl->l_start;
    switch (fl->l_whence) {
    case SEEK_SET:
        break;
    case SEEK_CUR: {
        off_t here = lseek(fd, 0, SEEK_CUR);
        if (here < 0) {
            return -1;
        }
        start += here;
        break;
    }
    case SEEK_END: {
        struct stat st;
        if (fstat(fd, &st) != 0) {
            return -1;
        }
        start += st.st_size;
        break;
    }
    default:
        errno = EINVAL;
        return -1;
    }
    long long len = fl->l_len;
    if (len < 0) {
        start += len;
        len = -len;
    }
    if (start < 0) {
        errno = EINVAL;
        return -1;
    }
    struct freeos_file_lock req;
    switch (fl->l_type) {
    case F_RDLCK:
        req.kind = FREEOS_FILE_LOCK_READ;
        break;
    case F_WRLCK:
        req.kind = FREEOS_FILE_LOCK_WRITE;
        break;
    case F_UNLCK:
        req.kind = FREEOS_FILE_LOCK_UNLOCK;
        break;
    default:
        errno = EINVAL;
        return -1;
    }
    req.pid = 0;
    req.start = (uint64_t)start;
    req.len = (uint64_t)len;
    long code = freeos_syscall(SYS_FLOCK, fd, op, (long)&req);
    if (code < 0) {
        return freeos_set_errno(code);
    }
    if (op == FREEOS_FLOCK_GETLK) {
        if (req.kind == FREEOS_FILE_LOCK_UNLOCK) {
            fl->l_type = F_UNLCK;
        } else {
            fl->l_type = req.kind == FREEOS_FILE_LOCK_READ ? F_RDLCK : F_WRLCK;
            fl->l_whence = SEEK_SET;
            fl->l_start = (long)req.start;
            fl->l_len = (long)req.len;
            fl->l_pid = (short)req.pid;
        }
    }
    return 0;
}

/* ── Дескрипторы ─────────────────────────────────────────────────────────── */

int dup(int fd) {
    long copy = freeos_syscall(SYS_DUP, fd, FREEOS_DUP_ANY, 0);
    return copy < 0 ? freeos_set_errno(copy) : (int)copy;
}

int dup2(int fd, int to) {
    if (fd == to) {
        struct stat info;
        return fstat(fd, &info) == 0 ? to : -1;
    }
    long copy = freeos_syscall(SYS_DUP, fd, to, 0);
    return copy < 0 ? freeos_set_errno(copy) : (int)copy;
}

/* Канал ядра рождается неблокирующим (так `SYS_PIPE` работает для программ
 * на Rust); канал Unix — ждущим. Режим ставит `SYS_FDCTL` (фаза 66b): ждёт
 * ядро вне замка программы, будят его изменения канала. */
static int pipe_with_mode(int fds[2], int nonblock) {
    long packed = freeos_syscall(SYS_PIPE, 0, 0, 0);
    if (packed < 0) {
        return freeos_set_errno(packed);
    }
    fds[0] = (int)(packed >> 32);
    fds[1] = (int)(packed & 0xffffffff);
    if (!nonblock) {
        freeos_syscall(SYS_FDCTL, fds[0], FREEOS_FDCTL_NONBLOCK, 0);
        freeos_syscall(SYS_FDCTL, fds[1], FREEOS_FDCTL_NONBLOCK, 0);
    }
    return 0;
}

int pipe(int fds[2]) {
    return pipe_with_mode(fds, 0);
}

/* `pipe2`: `O_CLOEXEC` у нас и так всегда (см. `fcntl` ниже), `O_NONBLOCK`
 * — настоящий с фазы 66b. */
int pipe2(int fds[2], int flags) {
    if ((flags & ~(O_CLOEXEC | O_NONBLOCK)) != 0) {
        errno = EINVAL;
        return -1;
    }
    return pipe_with_mode(fds, (flags & O_NONBLOCK) != 0);
}

/* `fcntl` — только то, что имеет смысл при нашей модели:
 *
 * - `F_DUPFD` — копия. Нижнюю границу, которую просит вызывающий, ядро не
 *   принимает: если самый маленький свободный номер ниже неё, это `EINVAL`, а
 *   не тихо другой номер;
 * - `F_GETFD` — всегда `FD_CLOEXEC`, и это правда, а не заглушка: запущенная
 *   программа не наследует дескрипторов вовсе (`SYS_LAUNCH` называет её потоки
 *   поимённо). Поставить флаг — можно, снять (попросить наследования) — нельзя,
 *   `ENOSYS`;
 * - `F_GETFL` — `O_RDWR`, у неблокирующего сокета и канала ещё `O_NONBLOCK`
 *   (фазы 65b, 66b); `O_APPEND` у нас не бывает. `F_SETFL` включает и
 *   снимает `O_NONBLOCK` у сокета и канала; у файла он ничего не меняет —
 *   файл не ждёт и так;
 * - блокировки (`F_GETLK`, `F_SETLK`, `F_SETLKW`) — `SYS_FLOCK` (08.11.2026),
 *   см. `lock_record` выше. */
int fcntl(int fd, int cmd, ...) {
    va_list args;
    va_start(args, cmd);
    long arg = va_arg(args, long);
    va_end(args);

    struct stat info;
    if (fstat(fd, &info) != 0) {
        return -1;
    }
    switch (cmd) {
    case F_DUPFD:
    case F_DUPFD_CLOEXEC: {
        int copy = dup(fd);
        if (copy >= 0 && copy < arg) {
            close(copy);
            errno = EINVAL;
            return -1;
        }
        return copy;
    }
    case F_GETFD:
        return FD_CLOEXEC;
    case F_SETFD:
        if ((arg & FD_CLOEXEC) == 0) {
            errno = ENOSYS;
            return -1;
        }
        return 0;
    case F_GETFL:
        if (S_ISFIFO(info.st_mode)) {
            long flags = freeos_syscall(SYS_FDCTL, fd, FREEOS_FDCTL_FLAGS, 0);
            if (flags < 0) {
                return freeos_set_errno(flags);
            }
            return O_RDWR | ((flags & FREEOS_FD_NONBLOCK) ? O_NONBLOCK : 0);
        }
        return O_RDWR | (freeos_socket_is_nonblock(fd) ? O_NONBLOCK : 0);
    case F_SETFL:
        if (arg & O_APPEND) {
            errno = ENOSYS;
            return -1;
        }
        /* `O_NONBLOCK` — у сокета (фаза 65b) и канала (фаза 66b). */
        if (S_ISSOCK(info.st_mode)) {
            return freeos_socket_set_nonblock(fd, (arg & O_NONBLOCK) != 0);
        }
        if (S_ISFIFO(info.st_mode)) {
            long code = freeos_syscall(SYS_FDCTL, fd, FREEOS_FDCTL_NONBLOCK, (arg & O_NONBLOCK) ? 1 : 0);
            return code < 0 ? freeos_set_errno(code) : 0;
        }
        return 0;
    case F_GETLK:
        return lock_record(fd, FREEOS_FLOCK_GETLK, (struct flock *)arg);
    case F_SETLK:
        return lock_record(fd, FREEOS_FLOCK_SETLK, (struct flock *)arg);
    case F_SETLKW:
        return lock_record(fd, FREEOS_FLOCK_SETLKW, (struct flock *)arg);
    default:
        errno = ENOSYS;
        return -1;
    }
}

/* Окружение программы (фаза 68f).
 *
 * Ядро переменных окружения программам не передаёт вовсе, и `getenv("HOME")`
 * был пуст всегда. Чужой код ищет через него, куда класть настройки:
 * `SDL_GetPrefPath` отвечал отказом, и SDL Sopwith не мог сохранить ни
 * настроек, ни рекордов. Поэтому стартовый код заводит самое нужное сам:
 *
 * - `HOME`, `USER`, `LOGNAME` — из `/etc/system.cfg` (`user=`, `home=`): это
 *   общедоступная копия того, что лежит в закрытом `/etc/passwd`, ровно для
 *   программ (см. `config_text` установщика). Только если программа запущена
 *   от этого человека; у root — `/root`, если такой каталог есть, иначе `/`.
 * - `PATH` — `/bin`.
 *
 * Уже заданное не трогается. */
static void environ_line(char *line, char *user, size_t user_len, char *home, size_t home_len) {
    if (strncmp(line, "user=", 5) == 0) {
        strncpy(user, line + 5, user_len - 1);
        user[user_len - 1] = '\0';
    } else if (strncmp(line, "home=", 5) == 0) {
        strncpy(home, line + 5, home_len - 1);
        home[home_len - 1] = '\0';
    }
}

void freeos_environ_start(void) {
    char user[64] = "";
    char home[256] = "";
    char text[2048];
    struct stat info;

    setenv("PATH", "/bin", 0);
    if (getenv("HOME") != NULL) {
        return;
    }
    int fd = open("/etc/system.cfg", O_RDONLY);
    if (fd >= 0) {
        ssize_t got = read(fd, text, sizeof(text) - 1);
        close(fd);
        if (got > 0) {
            text[got] = '\0';
            char *line = text;
            while (line != NULL && *line != '\0') {
                char *next = strchr(line, '\n');
                if (next != NULL) {
                    *next++ = '\0';
                }
                environ_line(line, user, sizeof(user), home, sizeof(home));
                line = next;
            }
        }
    }
    if (getuid() != 0 && home[0] != '\0') {
        setenv("HOME", home, 0);
        if (user[0] != '\0') {
            setenv("USER", user, 0);
            setenv("LOGNAME", user, 0);
        }
    } else if (getuid() == 0) {
        setenv("HOME", stat("/root", &info) == 0 ? "/root" : "/", 0);
        setenv("USER", "root", 0);
        setenv("LOGNAME", "root", 0);
    }
}
