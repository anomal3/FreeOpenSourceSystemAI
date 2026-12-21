/* SPDX-License-Identifier: GPL-2.0-only */
/* linux-compat (21.12, Broadcom wl): the version of the kernel the layer and
 * the drivers of linux/ are - the tag v6.12 (linux/VERSION). */
#ifndef LDHOST_LINUX_VERSION_H
#define LDHOST_LINUX_VERSION_H
#define KERNEL_VERSION(a, b, c) (((a) << 16) + ((b) << 8) + ((c) > 255 ? 255 : (c)))
#define LINUX_VERSION_CODE KERNEL_VERSION(6, 12, 0)
#define LINUX_VERSION_MAJOR 6
#define LINUX_VERSION_PATCHLEVEL 12
#define LINUX_VERSION_SUBLEVEL 0
#endif
