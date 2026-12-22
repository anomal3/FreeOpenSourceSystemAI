/* Заглушки для System.Native (путь 2): Linux-вызовы, которых у FossAi нет. */
#include <errno.h>
#include <mntent.h>
#include <signal.h>
#include "../include/fossai-native.h"

/* System.Native зовёт fossai_waitid (fossai-native.h); это - для прочих. */
#undef waitid
#undef waitpid
int waitid(idtype_t idtype, id_t id, siginfo_t *info, int options) {
    (void)idtype; (void)id; (void)info; (void)options;
    errno = ECHILD;
    return -1;
}

FILE *setmntent(const char *file, const char *mode) { (void)file; (void)mode; errno = ENOENT; return NULL; }
struct mntent *getmntent(FILE *stream) { (void)stream; return NULL; }
struct mntent *getmntent_r(FILE *stream, struct mntent *entry, char *buf, int size) { (void)stream; (void)entry; (void)buf; (void)size; return NULL; }
int endmntent(FILE *stream) { (void)stream; return 1; }
