/* <mntent.h> (GNU): таблицы точек монтирования (/proc/mounts) у FossAi нет —
 * setmntent отвечает NULL, DriveInfo.GetDrives видит пустой список. */
#ifndef FOSSAI_COMPAT_MNTENT_H
#define FOSSAI_COMPAT_MNTENT_H
#include <stdio.h>
struct mntent {
    char *mnt_fsname, *mnt_dir, *mnt_type, *mnt_opts;
    int mnt_freq, mnt_passno;
};
#ifdef __cplusplus
extern "C" {
#endif
FILE *setmntent(const char *file, const char *mode);
struct mntent *getmntent(FILE *stream);
struct mntent *getmntent_r(FILE *stream, struct mntent *entry, char *buf, int size);
int endmntent(FILE *stream);
#ifdef __cplusplus
}
#endif
#endif
