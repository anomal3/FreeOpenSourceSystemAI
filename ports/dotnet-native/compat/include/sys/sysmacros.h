/* makedev/major/minor — раскладка glibc (родной CoreCLR, путь 2). */
#ifndef FOSSAI_COMPAT_SYS_SYSMACROS_H
#define FOSSAI_COMPAT_SYS_SYSMACROS_H
#include <sys/types.h>
#define major(dev) ((unsigned int)((((dev) >> 32) & 0xfffff000) | (((dev) >> 8) & 0x00000fff)))
#define minor(dev) ((unsigned int)((((dev) >> 12) & 0xffffff00) | ((dev) & 0x000000ff)))
#define makedev(maj, min) ((dev_t)((((unsigned long long)(maj) & 0x00000fffULL) << 8) | (((unsigned long long)(maj) & 0xfffff000ULL) << 32) | (((unsigned long long)(min) & 0x000000ffULL) | (((unsigned long long)(min) & 0xffffff00ULL) << 12))))
#endif
