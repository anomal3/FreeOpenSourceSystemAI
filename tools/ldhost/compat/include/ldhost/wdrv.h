/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: what the Atheros 802.11n driver ath9k (and the shared ath
 * library) needs beyond the rest of the layer (20.12): GPIO and NVMEM
 * consumers (the host has neither: "no such line / cell"), off_t, small skb
 * helpers. Then what Realtek rtw89 adds (20.12): value-returning
 * *_replace_bits, guid_t, ACPI _DSM ("no ACPI method in the host").
 * Bodies: wdrv.c.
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

/* ---- rtw89 (20.12) ------------------------------------------------------------ */

/* bitfield.h: the value-returning replace (the pointer forms are in kmore.h). */
#ifndef u32_replace_bits
#define u8_replace_bits(old, val, field) ((u8)(((old) & ~(field)) | FIELD_PREP(field, val)))
#define u16_replace_bits(old, val, field) ((u16)(((old) & ~(field)) | FIELD_PREP(field, val)))
#define u32_replace_bits(old, val, field) ((u32)(((old) & ~(field)) | FIELD_PREP(field, val)))
#define le32_replace_bits(old, val, field) cpu_to_le32((le32_to_cpu(old) & ~(field)) | FIELD_PREP(field, val))
#define le16_replace_bits(old, val, field) cpu_to_le16((le16_to_cpu(old) & ~(field)) | FIELD_PREP(field, val))
#endif
#define DIV_ROUND_DOWN_ULL(ll, d) ((unsigned long long)(ll) / (d))

/* uuid.h */
typedef struct { u8 b[16]; } guid_t;
#define GUID_INIT(a, _b, c, d0, d1, d2, d3, d4, d5, d6, d7) ((guid_t){{ \
	(a) & 0xff, ((a) >> 8) & 0xff, ((a) >> 16) & 0xff, ((a) >> 24) & 0xff, \
	(_b) & 0xff, ((_b) >> 8) & 0xff, (c) & 0xff, ((c) >> 8) & 0xff, \
	(d0), (d1), (d2), (d3), (d4), (d5), (d6), (d7) }})

/* ACPI (ACPICA's object, as acpi_evaluate_dsm returns it): the host evaluates
 * no ACPI method - _DSM answers "nothing", as on a machine without ACPI
 * (rtw89 then takes its defaults; no 6 GHz/UNII-4 policy of the vendor). */
typedef void *acpi_handle;
#define ACPI_TYPE_INTEGER 0x01
#define ACPI_TYPE_STRING 0x02
#define ACPI_TYPE_BUFFER 0x03
#define ACPI_TYPE_PACKAGE 0x04
union acpi_object {
	u32 type;
	struct { u32 type; u64 value; } integer;
	struct { u32 type; u32 length; char *pointer; } string;
	struct { u32 type; u32 length; u8 *pointer; } buffer;
	struct { u32 type; u32 count; union acpi_object *elements; } package;
};
#define ACPI_HANDLE(dev) ((acpi_handle)NULL)
#define ACPI_FREE(p) kfree(p)
static inline union acpi_object *acpi_evaluate_dsm(acpi_handle handle, const guid_t *guid, u64 rev, u64 func, union acpi_object *argv4)
{ return NULL; }

#endif /* LDHOST_WDRV_H */
