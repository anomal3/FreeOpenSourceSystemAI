/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: the device model as far as a driver sees it - struct device,
 * dev_* lines, power management (the host never suspends), managed
 * resources, module declarations, firmware. device.c.
 */
#ifndef LDHOST_DEVICE_H
#define LDHOST_DEVICE_H

#include <ldhost/types.h>
#include <ldhost/mm.h>

struct device;
struct device_driver;

struct dev_pm_ops {
	int (*prepare)(struct device *dev);
	void (*complete)(struct device *dev);
	int (*suspend)(struct device *dev);
	int (*resume)(struct device *dev);
	int (*freeze)(struct device *dev);
	int (*thaw)(struct device *dev);
	int (*poweroff)(struct device *dev);
	int (*restore)(struct device *dev);
	int (*suspend_late)(struct device *dev);
	int (*resume_early)(struct device *dev);
	int (*suspend_noirq)(struct device *dev);
	int (*resume_noirq)(struct device *dev);
	int (*runtime_suspend)(struct device *dev);
	int (*runtime_resume)(struct device *dev);
	int (*runtime_idle)(struct device *dev);
};
typedef struct pm_message { int event; } pm_message_t;
#define PMSG_SUSPEND ((struct pm_message){ .event = 2 })
#define PMSG_FREEZE ((struct pm_message){ .event = 1 })
#define SYSTEM_SLEEP_PM_OPS(s, r) .suspend = (s), .resume = (r), .freeze = (s), .thaw = (r), .poweroff = (s), .restore = (r),
/* As Linux without CONFIG_PM_SLEEP (13.12): the old-style macros name nothing,
 * so a driver whose handlers are under #ifdef CONFIG_PM_SLEEP compiles. */
#define SET_SYSTEM_SLEEP_PM_OPS(s, r)
#define RUNTIME_PM_OPS(s, r, i) .runtime_suspend = (s), .runtime_resume = (r), .runtime_idle = (i),
/* As in Linux: without CONFIG_PM there are no runtime callbacks (22.12: the
 * MMC core, sdhci-pci and rtsx_pci define them only under CONFIG_PM). The
 * other hosts keep what they were built with. */
#if defined(LDH_STORAGE) && !defined(CONFIG_PM)
#define SET_RUNTIME_PM_OPS(s, r, i)
#else
#define SET_RUNTIME_PM_OPS(s, r, i) RUNTIME_PM_OPS(s, r, i)
#endif
#define NOIRQ_SYSTEM_SLEEP_PM_OPS(s, r) .suspend_noirq = (s), .resume_noirq = (r),
#define SET_NOIRQ_SYSTEM_SLEEP_PM_OPS(s, r) NOIRQ_SYSTEM_SLEEP_PM_OPS(s, r)
#define DEFINE_SIMPLE_DEV_PM_OPS(name, s, r) const struct dev_pm_ops name = { SYSTEM_SLEEP_PM_OPS(s, r) }
#define SIMPLE_DEV_PM_OPS(name, s, r) const struct dev_pm_ops __maybe_unused name = { SET_SYSTEM_SLEEP_PM_OPS(s, r) }
#define DEFINE_RUNTIME_DEV_PM_OPS(name, s, r, i) const struct dev_pm_ops name = { SYSTEM_SLEEP_PM_OPS(s, r) RUNTIME_PM_OPS(s, r, i) }
#define EXPORT_SIMPLE_DEV_PM_OPS(name, s, r) DEFINE_SIMPLE_DEV_PM_OPS(name, s, r)
#define PTR_IF(cond, ptr) ((cond) ? (ptr) : NULL)
#define pm_ptr(p) PTR_IF(IS_ENABLED(CONFIG_PM), (p))
#define pm_sleep_ptr(p) PTR_IF(IS_ENABLED(CONFIG_PM_SLEEP), (p))

struct device_driver {
	const char *name;
	/* 21.12 (bcma): drivers of a bus - kmore.c, driver_register(). */
	const struct bus_type *bus;
	int (*probe)(struct device *dev);
	int (*remove)(struct device *dev);
	void (*shutdown)(struct device *dev);
	const struct dev_pm_ops *pm;
	struct module *owner;
	bool suppress_bind_attrs;
	const struct of_device_id *of_match_table;
	const struct acpi_device_id *acpi_match_table;
	/* sysfs "coredump" of the device (brcmfmac, 21.12): nobody calls it. */
	void (*coredump)(struct device *dev);
	/* 22.12 (MMC hosts): asynchronous probing - the host probes in order. */
	int probe_type;
};

struct attribute_group;
struct device_type {
	const char *name;
	/* 22.12 (MMC cards): sysfs attributes - nobody reads them. */
	const struct attribute_group **groups;
	void (*release)(struct device *dev);
};
/* A bus with its own devices and drivers (21.12, bcma: the cores of a
 * Broadcom chip): device_add() and driver_register() of kmore.c bind them by
 * match() and call probe(), as the driver core of Linux does. */
struct kobj_uevent_env;
struct bus_type {
	const char *name;
	const struct attribute_group **dev_groups;
	int (*match)(struct device *dev, const struct device_driver *drv);
	int (*uevent)(const struct device *dev, struct kobj_uevent_env *env);
	int (*probe)(struct device *dev);
	void (*remove)(struct device *dev);
	void (*shutdown)(struct device *dev);
	/* 22.12 (the MMC bus): power management of the bus - never called. */
	const struct dev_pm_ops *pm;
};
struct kobject { const char *name; };
struct attribute { const char *name; umode_t mode; };
struct kobject;
struct attribute_group {
	const char *name;
	struct attribute **attrs;
	/* 22.12 (MMC cards): which attribute sysfs shows - nobody asks. */
	umode_t (*is_visible)(struct kobject *kobj, struct attribute *attr, int n);
};
struct device_attribute { struct attribute attr; };
#define DEVICE_ATTR_RO(n) struct device_attribute dev_attr_##n = { .attr = { .name = #n, .mode = 0444 } }
#define DEVICE_ATTR_RW(n) struct device_attribute dev_attr_##n = { .attr = { .name = #n, .mode = 0644 } }
#define ATTRIBUTE_GROUPS(n) const struct attribute_group *n##_groups[] = { NULL }
#define sysfs_create_group(k, g) 0
#define sysfs_remove_group(k, g) do { } while (0)
#define device_create_file(d, a) 0
#define device_remove_file(d, a) do { } while (0)

struct device {
	struct device *parent;
	const char *init_name;
	char ldh_name[32];
	const char *ldh_driver_name;
	void *driver_data;
	void *platform_data;
	struct device_driver *driver;
	const struct device_type *type;
	const struct bus_type *bus;
	struct kobject kobj;
	u64 *dma_mask;
	u64 coherent_dma_mask;
	u64 ldh_dma_mask;
	struct list_head ldh_devres;
	bool ldh_can_wakeup;
	bool ldh_wakeup;
	int numa_node;
	struct fwnode_handle *fwnode;
	struct device_node *of_node;
	void (*release)(struct device *dev);
	/* 13.12: devices of a class (the wiphy of cfg80211, hwsim radios). */
	const struct class *class;
	const struct attribute_group **groups;
	u32 devt;
	/* 22.12 (sdhci-pci of Intel): the latency tolerance hook - never called. */
	struct { void (*set_latency_tolerance)(struct device *dev, s32 value); } power;
};

static inline const char *dev_name(const struct device *dev)
{ return dev->init_name ? dev->init_name : dev->ldh_name; }
static inline void *dev_get_drvdata(const struct device *dev) { return dev->driver_data; }
static inline void dev_set_drvdata(struct device *dev, void *data) { dev->driver_data = data; }
#define dev_driver_string(dev) ((dev)->ldh_driver_name ? (dev)->ldh_driver_name : "")
#define dev_set_name(dev, fmt, ...) snprintf((dev)->ldh_name, sizeof((dev)->ldh_name), fmt, ##__VA_ARGS__)
#define get_device(d) (d)
#define put_device(d) do { (void)(d); } while (0)
#define device_initialize(d) INIT_LIST_HEAD(&(d)->ldh_devres)
#define dev_fwnode(d) ((d)->fwnode)
#define dev_of_node(d) ((d)->of_node)
#define device_property_present(d, p) false
#define device_property_read_u32(d, p, v) (-EINVAL)
#define device_get_match_data(d) NULL

/* Lines: "<driver> <device>: text", as Linux prints them. */
__printf(3, 4) void dev_printk(const char *level, const struct device *dev, const char *fmt, ...);
#define dev_emerg(dev, fmt, ...) dev_printk(KERN_EMERG, dev, fmt, ##__VA_ARGS__)
#define dev_alert(dev, fmt, ...) dev_printk(KERN_ALERT, dev, fmt, ##__VA_ARGS__)
#define dev_crit(dev, fmt, ...) dev_printk(KERN_CRIT, dev, fmt, ##__VA_ARGS__)
#define dev_err(dev, fmt, ...) dev_printk(KERN_ERR, dev, fmt, ##__VA_ARGS__)
#define dev_warn(dev, fmt, ...) dev_printk(KERN_WARNING, dev, fmt, ##__VA_ARGS__)
#define dev_notice(dev, fmt, ...) dev_printk(KERN_NOTICE, dev, fmt, ##__VA_ARGS__)
#define dev_info(dev, fmt, ...) dev_printk(KERN_INFO, dev, fmt, ##__VA_ARGS__)
#define dev_dbg(dev, fmt, ...) ({ if (0) dev_printk(KERN_DEBUG, dev, fmt, ##__VA_ARGS__); })
#define dev_vdbg dev_dbg
#define dev_err_once(dev, fmt, ...) ({ static bool __o; if (!__o) { __o = true; dev_err(dev, fmt, ##__VA_ARGS__); } })
#define dev_warn_once(dev, fmt, ...) ({ static bool __o; if (!__o) { __o = true; dev_warn(dev, fmt, ##__VA_ARGS__); } })
#define dev_info_once(dev, fmt, ...) ({ static bool __o; if (!__o) { __o = true; dev_info(dev, fmt, ##__VA_ARGS__); } })
#define dev_notice_once dev_info_once
#define dev_dbg_once dev_dbg
#define dev_err_ratelimited dev_err
#define dev_warn_ratelimited dev_warn
#define dev_info_ratelimited dev_info
#define dev_notice_ratelimited dev_notice
#define dev_dbg_ratelimited dev_dbg
#define dev_err_probe(dev, err, fmt, ...) ({ int __e = (err); if (__e != -EPROBE_DEFER) dev_err(dev, fmt, ##__VA_ARGS__); __e; })
#define dev_WARN(dev, fmt, ...) WARN(1, fmt, ##__VA_ARGS__)
#define dev_WARN_ONCE(dev, c, fmt, ...) WARN_ONCE(c, fmt, ##__VA_ARGS__)

/* Wake-up: remembered, never used. */
static inline int device_set_wakeup_enable(struct device *dev, bool en) { dev->ldh_wakeup = en; return 0; }
#define device_set_wakeup_capable(dev, cap) ((dev)->ldh_can_wakeup = !!(cap))
#define device_can_wakeup(dev) ((dev)->ldh_can_wakeup)
#define device_may_wakeup(dev) ((dev)->ldh_can_wakeup && (dev)->ldh_wakeup)
#define device_init_wakeup(dev, en) ((dev)->ldh_can_wakeup = (dev)->ldh_wakeup = !!(en), 0)
#define device_wakeup_enable(dev) ((dev)->ldh_wakeup = true, 0)
#define device_wakeup_disable(dev) ((dev)->ldh_wakeup = false, 0)
#define device_wakeup_enabled(dev) ((dev)->ldh_wakeup)
#define pm_wakeup_event(dev, ms) do { } while (0)

/* Runtime power management: the device is always on. */
#define pm_runtime_get_sync(dev) 0
#define pm_runtime_resume_and_get(dev) 0
#define pm_runtime_get(dev) 0
#define pm_runtime_get_noresume(dev) do { } while (0)
#define pm_runtime_get_if_in_use(dev) 1
#define pm_runtime_get_if_active(dev) 1
#define pm_runtime_put(dev) 0
#define pm_runtime_put_sync(dev) 0
#define pm_runtime_put_noidle(dev) do { } while (0)
#define pm_runtime_put_autosuspend(dev) 0
#define pm_runtime_put_sync_suspend(dev) 0
#define pm_runtime_mark_last_busy(dev) do { } while (0)
#define pm_runtime_set_active(dev) 0
#define pm_runtime_set_suspended(dev) do { } while (0)
#define pm_runtime_enable(dev) do { } while (0)
#define pm_runtime_disable(dev) do { } while (0)
#define pm_runtime_forbid(dev) do { } while (0)
#define pm_runtime_allow(dev) do { } while (0)
#define pm_runtime_idle(dev) 0
#define pm_runtime_suspended(dev) false
#define pm_runtime_active(dev) true
#define pm_runtime_status_suspended(dev) false
#define pm_runtime_use_autosuspend(dev) do { } while (0)
#define pm_runtime_set_autosuspend_delay(dev, d) do { } while (0)
#define pm_runtime_dont_use_autosuspend(dev) do { } while (0)
#define pm_runtime_irq_safe(dev) do { } while (0)
#define pm_suspend_via_firmware() false
#define pm_resume_via_firmware() false

/* Managed resources: freed when the device is released (devres in mm.c). */
void *devm_kmalloc(struct device *dev, size_t size, gfp_t gfp);
void devm_kfree(struct device *dev, const void *p);
int devm_add_action(struct device *dev, void (*action)(void *), void *data);
void ldh_devres_release_all(struct device *dev);
#define devm_kzalloc(dev, size, gfp) devm_kmalloc(dev, size, (gfp) | __GFP_ZERO)
#define devm_kcalloc(dev, n, size, gfp) devm_kmalloc(dev, (n) * (size), (gfp) | __GFP_ZERO)
#define devm_kmalloc_array(dev, n, size, gfp) devm_kmalloc(dev, (n) * (size), gfp)
#define devm_add_action_or_reset(dev, action, data) \
	({ int __r = devm_add_action(dev, action, data); if (__r) (action)(data); __r; })
#define devm_kstrdup(dev, s, gfp) kstrdup(s, gfp)
#define devm_kasprintf(dev, gfp, fmt, ...) kasprintf(gfp, fmt, ##__VA_ARGS__)

/* Modules: the host links every module in; module_init() becomes the entry the
 * host calls at start (the table is made by the build, see host.h). */
struct module { const char *name; };
#define THIS_MODULE ((struct module *)0)
#define KBUILD_MODFILE KBUILD_MODNAME
#define __ldh_eat_semicolon _Static_assert(1, "module")
#define MODULE_LICENSE(x) __ldh_eat_semicolon
#define MODULE_AUTHOR(x) __ldh_eat_semicolon
#define MODULE_DESCRIPTION(x) __ldh_eat_semicolon
#define MODULE_VERSION(x) __ldh_eat_semicolon
#define MODULE_ALIAS(x) __ldh_eat_semicolon
#define MODULE_INFO(t, x) __ldh_eat_semicolon
#define MODULE_SOFTDEP(x) __ldh_eat_semicolon
#define MODULE_FIRMWARE(x) __ldh_eat_semicolon
#define MODULE_IMPORT_NS(x) __ldh_eat_semicolon
/* The id table, named so the build finds it (13.12): xtask reads the symbols
 * __ldh_devtable_<type>_<table> of each object of a module and puts the
 * vendor:device pairs of the pci tables into the package's `drives` (drvd
 * starts the host only for cards a driver of it claims). Local: two drivers
 * may call their tables the same. */
#define MODULE_DEVICE_TABLE(type, name) \
	static typeof(name) __ldh_devtable_##type##_##name __attribute__((__used__, __alias__(#name)))
#define MODULE_PARM_DESC(name, desc) __ldh_eat_semicolon
#define module_param(name, type, perm) __ldh_eat_semicolon
#define module_param_named(name, value, type, perm) __ldh_eat_semicolon
#define module_param_array(name, type, nump, perm) __ldh_eat_semicolon
#define module_param_array_named(name, array, type, nump, perm) __ldh_eat_semicolon
#define module_param_string(name, string, len, perm) __ldh_eat_semicolon
#define module_param_cb(name, ops, arg, perm) __ldh_eat_semicolon
#define EXPORT_SYMBOL(sym) __ldh_eat_semicolon
#define EXPORT_SYMBOL_GPL(sym) __ldh_eat_semicolon
#define EXPORT_SYMBOL_NS(sym, ns) __ldh_eat_semicolon
#define EXPORT_SYMBOL_NS_GPL(sym, ns) __ldh_eat_semicolon
#define __LDH_CAT_(a, b) a##b
#define __LDH_CAT(a, b) __LDH_CAT_(a, b)
#ifndef LDH_MODULE
#define LDH_MODULE ldh_compat
#endif
#define module_init(fn) \
	int __LDH_CAT(ldh_module_init_, LDH_MODULE)(void); \
	int __LDH_CAT(ldh_module_init_, LDH_MODULE)(void) { return fn(); } \
	__ldh_eat_semicolon
/* Ends with a function, not a declaration: bcma's main.c writes
 * module_exit(...) without a semicolon (21.12). */
#define module_exit(fn) \
	void (*const __LDH_CAT(ldh_module_exit_, LDH_MODULE))(void) __attribute__((__used__)) = fn; \
	static inline void __LDH_CAT(__ldh_module_exit_end_, LDH_MODULE)(void) { }
#define late_initcall(fn) module_init(fn)
#define device_initcall(fn) module_init(fn)
#define subsys_initcall(fn) module_init(fn)
#define module_driver(drv, reg, unreg, ...) \
	static int __init drv##_init(void) { return reg(&(drv), ##__VA_ARGS__); } \
	module_init(drv##_init); \
	static void __exit drv##_exit(void) { unreg(&(drv), ##__VA_ARGS__); } \
	module_exit(drv##_exit)
#define try_module_get(m) true
#define module_put(m) do { } while (0)
#define request_module(...) (-ENOENT)

/* Firmware: not yet - the host has no file system calls (see the README). */
struct firmware { size_t size; const u8 *data; void *priv; };
int request_firmware(const struct firmware **fw, const char *name, struct device *dev);
void release_firmware(const struct firmware *fw);
#define request_firmware_direct(fw, name, dev) request_firmware(fw, name, dev)
#define firmware_request_nowarn(fw, name, dev) request_firmware(fw, name, dev)
#define request_firmware_nowait(...) (-ENOENT)

/* Randomness (lib.c). */
void get_random_bytes(void *buf, size_t len);
u32 get_random_u32(void);
#define get_random_u16() ((u16)get_random_u32())
#define get_random_u8() ((u8)get_random_u32())
#define prandom_u32() get_random_u32()
#define get_random_u32_below(n) (get_random_u32() % (n))

/* CRC (lib.c). */
u32 crc32_le(u32 crc, const unsigned char *p, size_t len);
u32 crc32_be(u32 crc, const unsigned char *p, size_t len);
#define crc32(seed, data, len) crc32_le(seed, (const unsigned char *)(data), len)
#define ether_crc_le(len, data) crc32_le(~0, data, len)
#define ether_crc(len, data) crc32_be(~0, data, len)
u8 crc8(const u8 table[256], const u8 *pdata, size_t nbytes, u8 crc);
#define CRC8_TABLE_SIZE 256
#define DECLARE_CRC8_TABLE(t) static u8 t[CRC8_TABLE_SIZE]
void crc8_populate_msb(u8 table[256], u8 polynomial);
void crc8_populate_lsb(u8 table[256], u8 polynomial);

/* Sorting and searching (lib.c). */
void sort(void *base, size_t num, size_t size, int (*cmp)(const void *, const void *), void (*swap)(void *, void *, int));

#endif /* LDHOST_DEVICE_H */
