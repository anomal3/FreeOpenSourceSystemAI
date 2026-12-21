/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: what the Atheros 802.11n driver ath9k (and the shared ath
 * library) needs beyond the rest of the layer (20.12): GPIO and NVMEM
 * consumers (the host has neither: "no such line / cell"), off_t, small skb
 * helpers. Then what Realtek rtw89 adds (20.12): value-returning
 * *_replace_bits, guid_t, ACPI _DSM ("no ACPI method in the host").
 * Then mt76 (20.12): kthread, page_pool; and Qualcomm Atheros ath10k
 * (21.12): kfifo, ACPI objects (WRDD), SMBIOS walk ("no tables"), strlcat.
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

/* ---- mt76 (20.12) ------------------------------------------------------------- */

/* debugfs: the EEPROM blob mt76 keeps (nothing is shown, kmore.h). */
struct debugfs_blob_wrapper { void *data; unsigned long size; };

/* USB and SDIO: mt76.h has inline helpers of its USB bus and a union with the
 * USB/SDIO state; the host drives no USB or SDIO function - "no device". */
struct usb_device;
struct usb_interface { struct device dev; };
struct urb { int status; void *context; };
struct sdio_func;
#define to_usb_interface(d) container_of(d, struct usb_interface, dev)
#define interface_to_usbdev(intf) ((struct usb_device *)NULL)
#define usb_rcvbulkpipe(udev, ep) 0u
#define usb_sndbulkpipe(udev, ep) 0u
static inline int usb_bulk_msg(struct usb_device *udev, unsigned int pipe, void *data, int len, int *actual, int timeout)
{ return -ENODEV; }

/* kthread: one thread, so a kthread of a driver is a function the event loop
 * calls (a work item of system_wq) every time it is woken. It must have the
 * usual form "while (!kthread_should_stop()) { ...; schedule(); }": inside
 * the thread, schedule() means "sleep", and kthread_should_stop() then says
 * true, so the function returns; wake_up_process() calls it again. Parking
 * only holds the calls back. Bodies: wdrv.c. */
struct task_struct *ldh_kthread_create(int (*fn)(void *), void *data, const char *fmt, ...) __printf(3, 4);
#define kthread_create(fn, data, fmt, ...) ldh_kthread_create(fn, data, fmt, ##__VA_ARGS__)
#define kthread_run(fn, data, fmt, ...) ({ \
	struct task_struct *__k = ldh_kthread_create(fn, data, fmt, ##__VA_ARGS__); \
	if (!IS_ERR(__k)) \
		wake_up_process(__k); \
	__k; })
int kthread_stop(struct task_struct *t);
int kthread_park(struct task_struct *t);
void kthread_unpark(struct task_struct *t);
bool kthread_should_stop(void);
#define kthread_should_park() false
#define kthread_parkme() do { } while (0)
#define sched_set_fifo_low(t) do { (void)(t); } while (0)
#define sched_set_fifo(t) do { (void)(t); } while (0)

/* page_pool: receive pages split into fragments (wdrv.c). The pages are pages
 * of the layer - DMA memory, so the "DMA mapping" of the pool is the physical
 * address and a sync is nothing; a fragment holds a reference on its page,
 * and giving it back (page_pool_put_*, or the end of an sk_buff marked for
 * recycling) drops it. No recycling ring: a free page goes back to the DMA
 * memory of the host. No statistics (CONFIG_PAGE_POOL_STATS). */
#define PP_FLAG_DMA_MAP BIT(0)
#define PP_FLAG_DMA_SYNC_DEV BIT(1)
#define PP_FLAG_SYSTEM_POOL BIT(2)
#define PP_FLAG_ALLOW_UNREADABLE_NETMEM BIT(3)
struct page_pool_params {
	unsigned int order;
	unsigned int pool_size;
	int nid;
	struct device *dev;
	struct napi_struct *napi;
	enum dma_data_direction dma_dir;
	unsigned int max_len;
	unsigned int offset;
	unsigned int flags;
	struct net_device *netdev;
};
struct page_pool {
	struct page_pool_params p;
	struct page *frag_page;	/* the page fragments are cut from now */
	unsigned int frag_offset;
};
struct page_pool_stats { u64 unused; };
struct page_pool *page_pool_create(const struct page_pool_params *params);
void page_pool_destroy(struct page_pool *pool);
struct page *page_pool_alloc_frag(struct page_pool *pool, unsigned int *offset, unsigned int size, gfp_t gfp);
struct page *page_pool_alloc_pages(struct page_pool *pool, gfp_t gfp);
#define page_pool_dev_alloc_frag(pool, offset, size) page_pool_alloc_frag(pool, offset, size, GFP_ATOMIC | __GFP_NOWARN)
#define page_pool_dev_alloc_pages(pool) page_pool_alloc_pages(pool, GFP_ATOMIC | __GFP_NOWARN)
#define page_pool_put_full_page(pool, page, direct) put_page(page)
#define page_pool_put_page(pool, page, size, direct) put_page(page)
#define page_pool_recycle_direct(pool, page) put_page(page)
#define page_pool_get_dma_addr(page) ((dma_addr_t)ldh_page_to_phys(page))
#define page_pool_dma_sync_for_cpu(pool, page, off, len) do { } while (0)
#define page_pool_get_stats(pool, stats) false
#define page_pool_ethtool_stats_get_count() 0
#define page_pool_ethtool_stats_get_strings(data) ((u8 *)(data))
#define page_pool_ethtool_stats_get(data, stats) ((u64 *)(data))

/* MMIO copies in 32-bit words (the MCU mailbox of mt76). */
static inline void __iowrite32_copy(void __iomem *to, const void *from, size_t count)
{
	u32 __iomem *dst = to;
	const u32 *src = from;
	size_t i;

	for (i = 0; i < count; i++)
		writel(src[i], dst + i);
}
static inline void __ioread32_copy(void *to, const void __iomem *from, size_t count)
{
	const u32 __iomem *src = from;
	u32 *dst = to;
	size_t i;

	for (i = 0; i < count; i++)
		dst[i] = readl(src + i);
}

/* jiffies.h: 32-bit stamps. */
#define time_after32(a, b) ((s32)((u32)(b) - (u32)(a)) < 0)
#define time_before32(b, a) time_after32(a, b)

/* tracepoint.h: no tracepoints, nothing to export (a declaration so that
 * the line stays valid C at file scope). */
#define EXPORT_TRACEPOINT_SYMBOL_GPL(name) extern int ldh_no_tracepoint_##name
#define EXPORT_TRACEPOINT_SYMBOL(name) extern int ldh_no_tracepoint_##name

/* Device tree: the host has none (of_node is NULL) - no properties, no
 * children. */
struct property { char *name; int length; void *value; struct property *next; };
#define of_prop_next_string(prop, cur) ((const char *)NULL)
#define of_get_next_child(np, prev) ((struct device_node *)NULL)
#define for_each_child_of_node(parent, child) for ((child) = NULL; (child); )
#define for_each_available_child_of_node(parent, child) for ((child) = NULL; (child); )

/* hwmon-sysfs.h: an attribute nobody reads (no hwmon, netx.h). */
#define to_sensor_dev_attr(a) container_of(a, struct sensor_device_attribute, dev_attr)
#define SENSOR_DEVICE_ATTR_RO(_name, _func, _index) \
	struct sensor_device_attribute sensor_dev_attr_##_name = \
		{ .dev_attr = { .attr = { .name = #_name, .mode = 0444 } }, .index = (_index) }

/* ---- ath10k (21.12) ----------------------------------------------------------- */

/* errno.h: the two ath10k returns the layer had not. */
#ifndef ENOSR
#define ENOSR 63
#endif
#ifndef ECOMM
#define ECOMM 70
#endif
#ifndef ENOMEDIUM
#define ENOMEDIUM 123
#endif

#define isascii(c) ((unsigned char)(c) <= 0x7f)
size_t strlcat(char *dst, const char *src, size_t size);
#define UUID_STRING_LEN 36

/* kfifo.h, the typed form (DECLARE_KFIFO_PTR + kfifo_alloc): a ring of
 * 2^n records, `in`/`out` run freely and are masked; one reader and one
 * writer (here: one thread anyway). kfifo_put/kfifo_get copy one record and
 * say whether they could. */
#define DECLARE_KFIFO_PTR(name, type) struct { type *buf; unsigned int in, out, mask; } name
#define INIT_KFIFO(fifo) do { (fifo).in = (fifo).out = 0; } while (0)
#define kfifo_alloc(fifo, size, gfp) ({ \
	typeof(fifo) __kf = (fifo); \
	unsigned long __kn = roundup_pow_of_two(size); \
	__kf->in = __kf->out = 0; \
	__kf->buf = kmalloc_array(__kn, sizeof(*__kf->buf), gfp); \
	__kf->mask = __kf->buf ? __kn - 1 : 0; \
	__kf->buf ? 0 : -ENOMEM; })
#define kfifo_free(fifo) do { kfree((fifo)->buf); (fifo)->buf = NULL; (fifo)->mask = 0; (fifo)->in = (fifo)->out = 0; } while (0)
#define kfifo_len(fifo) ((fifo)->in - (fifo)->out)
#define kfifo_size(fifo) ((fifo)->mask + 1)
#define kfifo_is_empty(fifo) ((fifo)->in == (fifo)->out)
#define kfifo_is_full(fifo) (kfifo_len(fifo) > (fifo)->mask)
#define kfifo_reset(fifo) do { (fifo)->in = (fifo)->out = 0; } while (0)
#define kfifo_put(fifo, val) ({ \
	typeof(fifo) __kf = (fifo); \
	int __kok = __kf->buf && !kfifo_is_full(__kf); \
	if (__kok) { __kf->buf[__kf->in & __kf->mask] = (val); __kf->in++; } \
	__kok; })
#define kfifo_get(fifo, ptr) ({ \
	typeof(fifo) __kf = (fifo); \
	int __kok = !kfifo_is_empty(__kf); \
	if (__kok) { *(ptr) = __kf->buf[__kf->out & __kf->mask]; __kf->out++; } \
	__kok; })

/* leds-gpio: the LED on a GPIO of the card's own chip (ath10k drives it
 * through the firmware; without CONFIG_ATH10K_LEDS only the field exists). */
struct gpio_led {
	const char *name;
	const char *default_trigger;
	unsigned gpio;
	unsigned active_low : 1;
	unsigned retain_state_suspended : 1;
	unsigned panic_indicator : 1;
	unsigned default_state : 2;
	unsigned retain_state_shutdown : 1;
	struct gpio_desc *gpiod;
};

/* Device tree: no node, no strings. */
#define of_property_read_string_index(np, name, index, out) (-EINVAL)
#define of_property_read_u8(np, name, v) (-EINVAL)
#define of_property_read_u8_array(np, name, v, n) (-EINVAL)
/* property.h: no firmware node gives a MAC address (the card's OTP does). */
#define device_get_mac_address(dev, addr) (-ENODEV)

/* skbuff.h: a copy with at least `headroom` bytes in front (ath10k's
 * high-latency path, SDIO/USB - not taken on PCIe). */
#define skb_realloc_headroom(skb, headroom) \
	skb_copy_expand(skb, max_t(int, headroom, skb_headroom(skb)), skb_tailroom(skb), GFP_ATOMIC)

/* ACPI objects (ath10k reads the regulatory domain from the WRDD method of
 * the laptop): ACPI_HANDLE is NULL in the host, the driver stops before
 * these, and they would answer "not found". */
typedef u64 acpi_size;
typedef u32 acpi_status;
typedef char *acpi_string;
struct acpi_buffer { acpi_size length; void *pointer; };
#define ACPI_ALLOCATE_BUFFER ((acpi_size)-1)
#define AE_OK ((acpi_status)0x0000)
#define AE_NOT_FOUND ((acpi_status)0x0005)
#define ACPI_SUCCESS(s) ((s) == AE_OK)
#define ACPI_FAILURE(s) ((s) != AE_OK)
static inline acpi_status acpi_get_handle(acpi_handle parent, acpi_string path, acpi_handle *ret)
{ return AE_NOT_FOUND; }
static inline acpi_status acpi_evaluate_object(acpi_handle h, acpi_string path, void *args, struct acpi_buffer *ret)
{ return AE_NOT_FOUND; }

/* SMBIOS: the host walks no tables (ath10k looks for a board-data variant
 * name in an OEM structure; without it the plain board data is used). */
struct dmi_header { u8 type; u8 length; u16 handle; } __packed;
#define dmi_walk(decode, data) (-ENXIO)

/* ---- rtlwifi (21.12) ---------------------------------------------------------- */

/* irqflags.h: interrupts of the process are not masked (rtl8192ce's
 * hw_init saves and restores the "flags" around its long power-on). */
#define local_save_flags(f) do { (f) = 0; } while (0)

/* math.h: |a - b| of two unsigned values without overflow (rtl8192d dm). */
#ifndef abs_diff
#define abs_diff(a, b) ({ \
	typeof(a) __ad_a = (a); \
	typeof(b) __ad_b = (b); \
	__ad_a > __ad_b ? __ad_a - __ad_b : __ad_b - __ad_a; })
#endif

/* ---- iwldvm (21.12) ----------------------------------------------------------- */

/* byteorder: the replay counter of the GTK rekey data (dvm/mac80211.c). */
#ifndef be64_to_cpup
#define be64_to_cpup(p) be64_to_cpu(*(p))
#endif

/* units.h: whole degrees, rounded as Linux does (DIV_ROUND_CLOSEST of
 * ABSOLUTE_ZERO_MILLICELSIUS -273150 by 1000 = -273); the temperature and
 * the CT-kill threshold of the 5x50/6x50 cards (dvm/devices.c). */
static inline long kelvin_to_celsius(unsigned long t) { return (long)t - 273; }
static inline unsigned long celsius_to_kelvin(long t) { return (unsigned long)(t + 273); }

/* ---- brcmfmac (21.12) --------------------------------------------------------- */

/* errno: "invalid exchange" - what brcmf_fil_cmd_data makes of an error of
 * the firmware (fwil.c; the firmware's own BCME_* code goes to the log). */
#ifndef EBADE
#define EBADE 52
#endif

/* string.h of lib/string.c and string_helpers.c: the module parameters and
 * the firmware's feature list (common.c, feature.c), the random-MAC and
 * board-type parsing of pcie.c and cfg80211.c. Bodies: wdrv.c. */
char *ldh_strsep(char **s, const char *ct);
char *ldh_strreplace(char *s, char old, char new);
char *ldh_skip_spaces(const char *s);
char *ldh_strchrnul(const char *s, int c);
char *ldh_strnstr(const char *s1, const char *s2, size_t len);
#define strsep ldh_strsep
#define strreplace ldh_strreplace
#define skip_spaces ldh_skip_spaces
#define strchrnul ldh_strchrnul
#define strnstr ldh_strnstr

#ifndef pci_err
#define pci_err(pdev, fmt, ...) dev_err(&(pdev)->dev, fmt, ##__VA_ARGS__)
#endif

/* Platform data (common.c: the brcmfmac platform device of embedded boards):
 * the host has no platform devices - the probe is never called. */
static inline void *dev_get_platdata(const struct device *dev) { return dev->platform_data; }
static inline int platform_driver_probe(struct platform_driver *drv, int (*probe)(struct platform_device *))
{
	(void)drv;
	(void)probe;
	return -ENODEV;
}

/* A number written to a debugfs file (core.c "reset"; no debugfs here). */
static inline int kstrtou8_from_user(const char __user *s, size_t count, unsigned int base, u8 *res)
{
	char buf[8];

	if (count > sizeof(buf) - 1)
		count = sizeof(buf) - 1;
	if (copy_from_user(buf, s, count))
		return -EFAULT;
	buf[count] = '\0';
	return kstrtou8(buf, base, res);
}

/* ---- bcma and brcmsmac (21.12) ------------------------------------------------- */

/* The ids of a core on the Broadcom AMBA bus (bcma) and on the older Sonics
 * bus (ssb; bcma.h borrows its SPROM struct) - <linux/mod_devicetable.h>. */
struct ssb_device_id {
	__u16 vendor;
	__u16 coreid;
	__u8 revision;
	__u8 __pad;
} __attribute__((packed, aligned(2)));
#define SSB_DEVICE(_vendor, _coreid, _revision) \
	{ .vendor = _vendor, .coreid = _coreid, .revision = _revision, }
#define SSB_ANY_VENDOR 0xFFFF
#define SSB_ANY_ID 0xFFFF
#define SSB_ANY_REV 0xFF

struct bcma_device_id {
	__u16 manuf;
	__u16 id;
	__u8 rev;
	__u8 class;
} __attribute__((packed, aligned(2)));
#define BCMA_CORE(_manuf, _id, _rev, _class) \
	{ .manuf = _manuf, .id = _id, .rev = _rev, .class = _class, }
#define BCMA_ANY_MANUF 0xFFFF
#define BCMA_ANY_ID 0xFFFF
#define BCMA_ANY_REV 0xFF
#define BCMA_ANY_CLASS 0xFF

/* Device tree (bcma main.c reads the cores of a SoC from it): none here. */
struct of_phandle_args {
	struct device_node *np;
	int args_count;
	uint32_t args[16];
};
#define of_address_to_resource(np, index, r) (-EINVAL)
#define of_irq_parse_one(np, index, out) (-EINVAL)
#define of_irq_parse_raw(addr, out) (-EINVAL)
#define irq_create_of_mapping(args) 0
#define of_dma_configure(dev, np, force) 0
#define of_platform_default_populate(np, lookup, parent) 0

/* The watchdog platform device of a SoC chipcommon (never on PCI). */
struct watchdog_device { int ldh_unused; };
#define platform_device_register_data(parent, name, id, data, size) ((struct platform_device *)ERR_PTR(-ENODEV))

/* brcmsmac: firmware too old (mac80211_if.c), the PHY's integer square root
 * and the i/q of an angle (<linux/cordic.h> of the tag; bodies - wdrv.c). */
#ifndef EIDRM
#define EIDRM 43
#endif
unsigned long int_sqrt(unsigned long x);

/* ---- Broadcom wl (21.12): its open part (broadcom-wl/) beyond the rest ------------ */

/* No files of the kernel in the host: osl_os_open_image() gets "none". */
#define O_RDONLY 0
struct file *filp_open(const char *name, int flags, umode_t mode);
int filp_close(struct file *file, void *id);
ssize_t kernel_read(struct file *file, void *buf, size_t count, loff_t *pos);
int vsprintf(char *buf, const char *fmt, va_list args);

/* /proc/brcm_monitor<N>: not shown (no procfs). */
struct proc_dir_entry { int ldh_unused; };
struct proc_ops {
	ssize_t (*proc_read)(struct file *, char __user *, size_t, loff_t *);
	ssize_t (*proc_write)(struct file *, const char __user *, size_t, loff_t *);
	loff_t (*proc_lseek)(struct file *, loff_t, int);
	int (*proc_open)(struct inode *, struct file *);
	int (*proc_release)(struct inode *, struct file *);
};
#define proc_create_data(name, mode, parent, ops, data) ((struct proc_dir_entry *)NULL)
#define proc_create(name, mode, parent, ops) ((struct proc_dir_entry *)NULL)
#define remove_proc_entry(name, parent) do { (void)(name); } while (0)
#define pde_data(inode) ((inode)->i_private)

/* Signals of a kernel thread: one thread, nobody sends them. */
#ifndef SIGKILL
#define SIGKILL 9
#endif
#ifndef SIGTERM
#define SIGTERM 15
#endif
#define allow_signal(sig) do { } while (0)
#define send_sig(sig, task, priv) 0

/* The ethtool commands of SIOCETHTOOL (uapi/linux/ethtool.h, sockios.h). */
#ifndef SIOCETHTOOL
#define SIOCETHTOOL 0x8946
#endif
#define ETHTOOL_GDRVINFO 0x00000003
#define ETHTOOL_GRXCSUM 0x00000014
#define ETHTOOL_SRXCSUM 0x00000015
#define ETHTOOL_GTXCSUM 0x00000016
#define ETHTOOL_STXCSUM 0x00000017

#endif /* LDHOST_WDRV_H */
