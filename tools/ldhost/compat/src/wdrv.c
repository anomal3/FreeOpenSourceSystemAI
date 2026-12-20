// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: functions the Atheros 802.11n driver ath9k calls beyond the
// rest of the layer (20.12; see include/ldhost/wdrv.h).

#include <ldhost/linux.h>

void *devm_kmemdup(struct device *dev, const void *src, size_t len, gfp_t gfp)
{
	void *p = devm_kmalloc(dev, len, gfp);

	if (p)
		memcpy(p, src, len);
	return p;
}
