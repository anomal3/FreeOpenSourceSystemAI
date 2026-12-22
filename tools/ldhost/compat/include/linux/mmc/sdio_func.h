/* SPDX-License-Identifier: GPL-2.0-only */
/* linux-compat: everything is in <ldhost/linux.h>. The storage host (22.12,
 * LDH_STORAGE) carries the MMC core of Linux, SDIO included: there the
 * header of the tag (linux/include/linux/mmc/sdio_func.h) is the real one. */
#include <ldhost/linux.h>
#ifdef LDH_STORAGE
#include_next <linux/mmc/sdio_func.h>
#endif
