/* Трасса памяти родного CoreCLR (путь 2): программа компонуется с
 * `-Wl,--wrap=mmap,--wrap=mprotect,--wrap=munmap` (host/CMakeLists.txt), и при
 * FOSSAI_DOTNET_TRACE=1 каждый отказ и каждый большой резерв (от 1 ГиБ)
 * печатается в stderr. Без переменной - один вызов getenv и ничего больше. */
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <unistd.h>

void *__real_mmap(void *addr, size_t len, int prot, int flags, int fd, off_t offset);
int __real_mprotect(void *addr, size_t len, int prot);
int __real_munmap(void *addr, size_t len);

static int trace_state = -1;

static int tracing(void) {
    if (trace_state < 0) {
        const char *v = getenv("FOSSAI_DOTNET_TRACE");
        trace_state = v != NULL && v[0] == '1';
    }
    return trace_state;
}

static void say(const char *text) {
    size_t n = 0;
    while (text[n]) n++;
    (void)!write(2, text, n);
}

void *__wrap_mmap(void *addr, size_t len, int prot, int flags, int fd, off_t offset) {
    void *got = __real_mmap(addr, len, prot, flags, fd, offset);
    if (tracing() && (got == MAP_FAILED || len >= (1UL << 30))) {
        int saved = errno;
        char line[200];
        snprintf(line, sizeof line, "dotnet: mmap(%p, %#zx, prot %d, flags %#x, fd %d) = %p errno %d\n", addr, len, prot,
                 flags, fd, got, got == MAP_FAILED ? saved : 0);
        say(line);
        errno = saved;
    }
    return got;
}

int __wrap_mprotect(void *addr, size_t len, int prot) {
    int got = __real_mprotect(addr, len, prot);
    if (tracing() && got != 0) {
        int saved = errno;
        char line[240];
        snprintf(line, sizeof line, "dotnet: mprotect(%p, %#zx, %d) = %d errno %d, from %p (wrap at %p)\n", addr, len, prot,
                 got, saved, __builtin_return_address(0), (void *)&__wrap_mprotect);
        say(line);
        errno = saved;
    }
    return got;
}

int __wrap_munmap(void *addr, size_t len) {
    int got = __real_munmap(addr, len);
    if (tracing() && got != 0) {
        int saved = errno;
        char line[160];
        snprintf(line, sizeof line, "dotnet: munmap(%p, %#zx) = %d errno %d\n", addr, len, got, saved);
        say(line);
        errno = saved;
    }
    return got;
}
