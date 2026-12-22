/* Подключается в каждый файл родного CoreCLR (-include, путь 2): объявления
 * того, что libc FossAi даёт под другими именами или чего нет в её заголовках. */
#ifndef FOSSAI_CORECLR_H
#define FOSSAI_CORECLR_H
#ifndef __ASSEMBLER__
/* si_code отказов процессора — числа Linux: ядро FossAi кладёт siginfo Linux
 * (libc/freeos/posix.c, fault_entry). picolibc их не объявляет. */
#ifndef ILL_ILLOPC
#define ILL_ILLOPC 1
#define ILL_ILLOPN 2
#define ILL_ILLADR 3
#define ILL_ILLTRP 4
#define ILL_PRVOPC 5
#define ILL_PRVREG 6
#define ILL_COPROC 7
#define ILL_BADSTK 8
#define FPE_INTDIV 1
#define FPE_INTOVF 2
#define FPE_FLTDIV 3
#define FPE_FLTOVF 4
#define FPE_FLTUND 5
#define FPE_FLTRES 6
#define FPE_FLTINV 7
#define FPE_FLTSUB 8
#define SEGV_MAPERR 1
#define SEGV_ACCERR 2
#define BUS_ADRALN 1
#define BUS_ADRERR 2
#define BUS_OBJERR 3
#define TRAP_BRKPT 1
#define TRAP_TRACE 2
#endif
/* Кодирование ioctl Linux (FICLONE в System.Native): ядро ответит отказом. */
#ifndef _IOC
#define _IOC(dir, type, nr, size) (((dir) << 30) | ((type) << 8) | (nr) | ((size) << 16))
#define _IO(type, nr) _IOC(0U, (type), (nr), 0)
#define _IOR(type, nr, t) _IOC(2U, (type), (nr), sizeof(t))
#define _IOW(type, nr, t) _IOC(1U, (type), (nr), sizeof(t))
#define _IOWR(type, nr, t) _IOC(3U, (type), (nr), sizeof(t))
#endif
#include <sys/types.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
struct freeos_thread;
int pthread_setname_np(struct freeos_thread *thread, const char *name);
int pthread_getname_np(struct freeos_thread *thread, char *name, size_t size);
/* dladdr (GNU): у статической программы модуль один — она сама
 * (compat/src/dl.c). Путь программы хост задаёт fossai_set_exe_path. */
typedef struct {
    const char *dli_fname;
    void *dli_fbase;
    const char *dli_sname;
    void *dli_saddr;
} Dl_info;
int dladdr(const void *addr, Dl_info *info);
void fossai_set_exe_path(const char *path);
const char *fossai_get_exe_path(void);
#ifdef __cplusplus
}
#endif
#endif
#endif
