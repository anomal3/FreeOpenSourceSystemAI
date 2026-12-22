/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: everything. Each <linux/...>, <asm/...> and <net/...> header a
 * driver includes is a one-line file that includes this one, so a driver sees
 * the whole layer whatever it includes, and a header Linux has that we lack is
 * a one-line addition (see tools/ldhost/README.md, "How to add a driver").
 */
#ifndef LDHOST_LINUX_H
#define LDHOST_LINUX_H

#include <ldhost/types.h>
#include <ldhost/mm.h>
#include <ldhost/time.h>
#include <ldhost/device.h>
#include <ldhost/pci.h>
#include <ldhost/net.h>
#include <ldhost/ethtool.h>
#include <ldhost/kmore.h>
#include <ldhost/netlink.h>
#include <ldhost/crypto.h>
#include <ldhost/wnet.h>
#include <ldhost/netx.h>
#include <ldhost/wdrv.h>
#include <ldhost/blk.h>

#endif /* LDHOST_LINUX_H */
