/* Функции POSIX, которых не хватило libc FossAi для System.Native (путь 2).
 * Кандидаты в libc/freeos: здесь, пока порт не устоялся (см.
 * docs/DOTNET_NATIVE_PLAN.md, «Чего не хватило»). */
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

#ifndef AT_FDCWD
#define AT_FDCWD -100
#endif

/* Каталог с уникальным именем: XXXXXX в конце шаблона заменяются. */
char *mkdtemp(char *template_) {
    size_t n = strlen(template_);
    if (n < 6 || strcmp(template_ + n - 6, "XXXXXX") != 0) {
        errno = EINVAL;
        return NULL;
    }
    static const char alphabet[] = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    uint64_t seed = (uint64_t)ts.tv_nsec ^ ((uint64_t)ts.tv_sec << 20) ^ (uint64_t)(uintptr_t)template_;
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

int mkdirat(int dirfd, const char *path, mode_t mode) {
    if (dirfd == AT_FDCWD || (path != NULL && path[0] == '/')) {
        return mkdir(path, mode);
    }
    errno = ENOSYS;
    return -1;
}

/* Дополнительных групп у процессов FossAi нет. */
int getgroups(int size, gid_t list[]) {
    (void)size;
    (void)list;
    return 0;
}

int seteuid(uid_t uid) {
    if (uid == geteuid()) {
        return 0;
    }
    errno = EPERM;
    return -1;
}

/* Именованных каналов и файлов устройств у ФС FossAi нет. */
int mkfifo(const char *path, mode_t mode) {
    (void)path;
    (void)mode;
    errno = ENOSYS;
    return -1;
}

int mknod(const char *path, mode_t mode, dev_t dev) {
    (void)path;
    (void)mode;
    (void)dev;
    errno = ENOSYS;
    return -1;
}
