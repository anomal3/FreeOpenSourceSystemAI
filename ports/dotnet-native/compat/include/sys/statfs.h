/* <sys/statfs.h> для родного CoreCLR (путь 2): раскладка Linux x86-64.
 * statfs/fstatfs — compat/src/linux.c, через statvfs libc FossAi; тип ФС
 * не известен (f_type = 0) — CoreCLR тогда не находит cgroup, это и правда. */
#ifndef FOSSAI_COMPAT_SYS_STATFS_H
#define FOSSAI_COMPAT_SYS_STATFS_H
#include <sys/types.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct { int __val[2]; } fsid_t;
struct statfs {
    long f_type, f_bsize;
    unsigned long f_blocks, f_bfree, f_bavail, f_files, f_ffree;
    fsid_t f_fsid;
    long f_namelen, f_frsize, f_flags, f_spare[4];
};
int statfs(const char *path, struct statfs *buf);
int fstatfs(int fd, struct statfs *buf);
#ifdef __cplusplus
}
#endif
#endif
