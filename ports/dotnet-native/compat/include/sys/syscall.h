/* <sys/syscall.h> для родного CoreCLR (путь 2). Номера Linux, которыми CoreCLR
 * зовёт syscall(); сама syscall() — compat/src/linux.c: gettid и write — своими
 * вызовами libc FossAi, остальное — ENOSYS. */
#ifndef FOSSAI_COMPAT_SYS_SYSCALL_H
#define FOSSAI_COMPAT_SYS_SYSCALL_H
#define SYS_write 1
#define SYS_rt_sigreturn 15
#define SYS_sched_yield 24
#define SYS_gettid 186
/* Эти — только чтобы код собрался: syscall() на них отвечает ENOSYS, и CoreCLR
 * берёт запасной путь (без membarrier, двойного отображения, NUMA). */
#define __NR_mbind 237
#define __NR_get_mempolicy 239
#define __NR_memfd_create 319
#define __NR_membarrier 324
#ifdef __cplusplus
extern "C" {
#endif
long syscall(long number, ...);
#ifdef __cplusplus
}
#endif
#endif
