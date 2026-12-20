/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: what the Atheros 802.11n driver ath9k (and the shared ath
 * library) needs beyond the rest of the layer (20.12): GPIO and NVMEM
 * consumers (the host has neither: "no such line / cell"), off_t, small skb
 * helpers. Bodies: wdrv.c.
 */
#ifndef LDHOST_WDRV_H
#define LDHOST_WDRV_H

#include <ldhost/types.h>
#include <ldhost/net.h>

typedef long off_t;
typedef char *caddr_t;

#define __dev_alloc_skb(len, gfp) __netdev_alloc_skb(NULL, len, gfp)
static inline bool skb_queue_is_first(const struct sk_buff_head *l, const struct sk_buff *s)
{ return s->prev == (const struct sk_buff *)l; }

/* The raw clock is the monotonic one (time.h). */
#define ktime_get_raw_ts64(t) ktime_get_ts64(t)
/* One thread: disabling a tasklet in atomic context is the plain disable. */
#define tasklet_disable_in_atomic(t) tasklet_disable(t)

void *devm_kmemdup(struct device *dev, const void *src, size_t len, gfp_t gfp);

/* Move the entries of `head` up to and including `entry` to `list` (list.h). */
static inline void list_cut_position(struct list_head *list, struct list_head *head, struct list_head *entry)
{
	if (list_empty(head))
		return;
	if (head->next == head->prev && entry != head && entry != head->next)
		return;
	if (entry == head) {
		INIT_LIST_HEAD(list);
		return;
	}
	{
		struct list_head *new_first = entry->next;
		list->next = head->next;
		list->next->prev = list;
		list->prev = entry;
		entry->next = list;
		head->next = new_first;
		new_first->prev = head;
	}
}

/* ---- GPIO (legacy numbers and descriptors): the host owns no GPIO line ---- */

struct gpio_desc;
#define GPIOF_DIR_OUT (0 << 0)
#define GPIOF_DIR_IN (1 << 0)
#define GPIOF_INIT_LOW (0 << 1)
#define GPIOF_INIT_HIGH (1 << 1)
#define GPIOF_IN (GPIOF_DIR_IN)
#define GPIOF_OUT_INIT_LOW (GPIOF_DIR_OUT | GPIOF_INIT_LOW)
#define GPIOF_OUT_INIT_HIGH (GPIOF_DIR_OUT | GPIOF_INIT_HIGH)
#define GPIOF_ACTIVE_LOW (1 << 2)

enum gpiod_flags {
	GPIOD_ASIS = 0,
	GPIOD_IN = 1,
	GPIOD_OUT_LOW = 3,
	GPIOD_OUT_HIGH = 7,
	GPIOD_OUT_LOW_OPEN_DRAIN = 11,
	GPIOD_OUT_HIGH_OPEN_DRAIN = 15,
};

static inline bool gpio_is_valid(int number) { return false; }
static inline int gpio_request_one(unsigned int gpio, unsigned long flags, const char *label) { return -ENOSYS; }
static inline int devm_gpio_request_one(struct device *dev, unsigned int gpio, unsigned long flags, const char *label) { return -ENOSYS; }
static inline int gpio_request(unsigned int gpio, const char *label) { return -ENOSYS; }
static inline void gpio_free(unsigned int gpio) { }
static inline int gpio_direction_input(unsigned int gpio) { return -ENOSYS; }
static inline int gpio_direction_output(unsigned int gpio, int value) { return -ENOSYS; }
static inline int gpio_get_value(unsigned int gpio) { return 0; }
static inline void gpio_set_value(unsigned int gpio, int value) { }
static inline struct gpio_desc *gpio_to_desc(unsigned int gpio) { return NULL; }
static inline int gpiod_direction_input(struct gpio_desc *desc) { return -ENOSYS; }
static inline int gpiod_direction_output(struct gpio_desc *desc, int value) { return -ENOSYS; }
static inline int gpiod_get_value(const struct gpio_desc *desc) { return 0; }
static inline void gpiod_set_value(struct gpio_desc *desc, int value) { }
static inline int gpiod_get_value_cansleep(const struct gpio_desc *desc) { return 0; }
static inline void gpiod_set_value_cansleep(struct gpio_desc *desc, int value) { }
static inline void gpiod_put(struct gpio_desc *desc) { }
static inline int gpiod_set_consumer_name(struct gpio_desc *desc, const char *name) { return 0; }

/* ---- NVMEM consumers: no cells (ath9k reads its calibration from EEPROM/OTP) */

struct nvmem_cell;
struct nvmem_device;
static inline struct nvmem_cell *of_nvmem_cell_get(struct device_node *np, const char *id) { return ERR_PTR(-EOPNOTSUPP); }
static inline struct nvmem_cell *nvmem_cell_get(struct device *dev, const char *id) { return ERR_PTR(-EOPNOTSUPP); }
static inline struct nvmem_cell *devm_nvmem_cell_get(struct device *dev, const char *id) { return ERR_PTR(-EOPNOTSUPP); }
static inline void *nvmem_cell_read(struct nvmem_cell *cell, size_t *len) { return ERR_PTR(-EOPNOTSUPP); }
static inline void nvmem_cell_put(struct nvmem_cell *cell) { }

#endif /* LDHOST_WDRV_H */
