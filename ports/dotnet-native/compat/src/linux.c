/* То из Linux, чего у FossAi нет и что нужно только CoreCLR (путь 2):
 * честные отказы. Общее POSIX — в libc/freeos, не здесь. */
#include <errno.h>
#include <stdint.h>
#include <sys/inotify.h>

int inotify_init(void) { errno = ENOSYS; return -1; }
int inotify_init1(int flags) { (void)flags; errno = ENOSYS; return -1; }
int inotify_add_watch(int fd, const char *path, uint32_t mask) { (void)fd; (void)path; (void)mask; errno = ENOSYS; return -1; }
int inotify_rm_watch(int fd, int wd) { (void)fd; (void)wd; errno = ENOSYS; return -1; }

#include <pthread.h>
/* Имени у потоков FossAi нет; CoreCLR даёт имена служебным потокам («.NET GC»,
 * «.NET Finalizer») только для отладчика. */
int pthread_setname_np(pthread_t thread, const char *name) { (void)thread; (void)name; return 0; }
int pthread_getname_np(pthread_t thread, char *name, size_t size) { (void)thread; if (size) name[0] = 0; return 0; }

#include <sched.h>
#include <stdarg.h>
#include <sys/statfs.h>
#include <sys/statvfs.h>
#include <sys/syscall.h>
#include <string.h>
#include <unistd.h>

long syscall(long number, ...) {
    va_list args;
    va_start(args, number);
    long result;
    switch (number) {
    case SYS_gettid:
        result = pthread_getthreadid_np();
        break;
    case SYS_write: {
        int fd = va_arg(args, int);
        const void *data = va_arg(args, const void *);
        size_t size = va_arg(args, size_t);
        result = write(fd, data, size);
        break;
    }
    case SYS_sched_yield:
        result = sched_yield();
        break;
    default:
        errno = ENOSYS;
        result = -1;
    }
    va_end(args);
    return result;
}

static void from_statvfs(const struct statvfs *v, struct statfs *buf) {
    memset(buf, 0, sizeof *buf);
    buf->f_bsize = (long)v->f_bsize;
    buf->f_frsize = (long)v->f_frsize;
    buf->f_blocks = v->f_blocks;
    buf->f_bfree = v->f_bfree;
    buf->f_bavail = v->f_bavail;
    buf->f_files = v->f_files;
    buf->f_ffree = v->f_ffree;
    buf->f_namelen = (long)v->f_namemax;
}

int statfs(const char *path, struct statfs *buf) {
    struct statvfs v;
    if (statvfs(path, &v) != 0) return -1;
    from_statvfs(&v, buf);
    return 0;
}

int fstatfs(int fd, struct statfs *buf) {
    struct statvfs v;
    if (fstatvfs(fd, &v) != 0) return -1;
    from_statvfs(&v, buf);
    return 0;
}
