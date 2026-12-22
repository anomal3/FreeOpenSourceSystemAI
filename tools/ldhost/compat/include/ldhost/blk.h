/* SPDX-License-Identifier: GPL-2.0-only */
/*
 * linux-compat: what the MMC core of Linux, its SD host drivers (sdhci,
 * sdhci-pci, rtsx_pci_sdmmc) and the Realtek card reader core (rtsx_pci) ask
 * of the kernel besides the rest of the layer (22.12, the storage host
 * `ldhost-storage`). Implementation - compat/src/blk.c.
 *
 * Written anew from the documented interface of Linux v6.12: names,
 * signatures and register numbers are facts, the bodies are the layer's own.
 * The block side of Linux (blk-mq, gendisk, mmc_block) is not here: the host
 * has its own block driver on the MMC bus (blk.c), which reads and writes
 * sectors with mmc_wait_for_req() and hands them to the kernel's ring.
 */
#ifndef LDHOST_BLK_H
#define LDHOST_BLK_H

#include <ldhost/types.h>

typedef u64 sector_t;
typedef u64 blkcnt_t;
#define SECTOR_SHIFT 9
#define SECTOR_SIZE (1 << SECTOR_SHIFT)

#ifndef SZ_512
#define SZ_512 0x00000200
#endif
#ifndef SZ_8M
#define SZ_8M 0x00800000
#endif
#ifndef SZ_32M
#define SZ_32M 0x02000000
#endif
#ifndef SZ_64M
#define SZ_64M 0x04000000
#endif

/* ---- PCI: classes, registers and the ids of SD host controllers -------------------- */

#ifndef PCI_CLASS_OTHERS
#define PCI_CLASS_OTHERS 0xff
#endif
#ifndef PCI_CLASS_SYSTEM_SDHCI
#define PCI_CLASS_SYSTEM_SDHCI 0x0805
#endif
#ifndef PCI_ERR_COR_MASK
#define PCI_ERR_COR_MASK 0x14
#endif
#ifndef PCI_ERR_COR_REP_TIMER
#define PCI_ERR_COR_REP_TIMER 0x00001000
#endif
#ifndef PCI_EXP_LNKCTL2_TLS
#define PCI_EXP_LNKCTL2_TLS 0x000f
#define PCI_EXP_LNKCTL2_TLS_2_5GT 0x0001
#define PCI_EXP_LNKCTL2_TLS_5_0GT 0x0002
#endif
#ifndef PCI_L1SS_CTL1_PCIPM_L1_2
#define PCI_L1SS_CTL1_PCIPM_L1_2 0x00000001
#define PCI_L1SS_CTL1_PCIPM_L1_1 0x00000002
#define PCI_L1SS_CTL1_ASPM_L1_2 0x00000004
#define PCI_L1SS_CTL1_ASPM_L1_1 0x00000008
#endif

#ifndef PCI_VENDOR_ID_ENE
#define PCI_VENDOR_ID_ENE 0x1524
#endif
#ifndef PCI_VENDOR_ID_GLI
#define PCI_VENDOR_ID_GLI 0x17a0
#endif
#ifndef PCI_VENDOR_ID_JMICRON
#define PCI_VENDOR_ID_JMICRON 0x197B
#endif
#ifndef PCI_VENDOR_ID_NI
#define PCI_VENDOR_ID_NI 0x1093
#endif
#ifndef PCI_VENDOR_ID_O2
#define PCI_VENDOR_ID_O2 0x1217
#endif
#ifndef PCI_VENDOR_ID_RICOH
#define PCI_VENDOR_ID_RICOH 0x1180
#endif
#ifndef PCI_VENDOR_ID_SONY
#define PCI_VENDOR_ID_SONY 0x104d
#endif
#ifndef PCI_VENDOR_ID_SYNOPSYS
#define PCI_VENDOR_ID_SYNOPSYS 0x16c3
#endif
#define PCI_DEVICE_ID_ENE_CB712_SD 0x0550
#define PCI_DEVICE_ID_ENE_CB712_SD_2 0x0551
#define PCI_DEVICE_ID_ENE_CB714_SD 0x0750
#define PCI_DEVICE_ID_ENE_CB714_SD_2 0x0751
#define PCI_DEVICE_ID_INTEL_MFD_EMMC0 0x0823
#define PCI_DEVICE_ID_INTEL_MFD_EMMC1 0x0824
#define PCI_DEVICE_ID_INTEL_MFD_SD 0x0820
#define PCI_DEVICE_ID_INTEL_MFD_SDIO1 0x0821
#define PCI_DEVICE_ID_INTEL_MFD_SDIO2 0x0822
#define PCI_DEVICE_ID_INTEL_MRST_SD0 0x0807
#define PCI_DEVICE_ID_INTEL_MRST_SD1 0x0808
#define PCI_DEVICE_ID_INTEL_MRST_SD2 0x084f
#define PCI_DEVICE_ID_JMICRON_JMB388_ESD 0x2392
#define PCI_DEVICE_ID_JMICRON_JMB388_SD 0x2391
#define PCI_DEVICE_ID_JMICRON_JMB38X_MMC 0x2382
#define PCI_DEVICE_ID_JMICRON_JMB38X_SD 0x2381
#define PCI_DEVICE_ID_MARVELL_88ALP01_SD 0x4101
#define PCI_DEVICE_ID_O2_8120 0x8120
#define PCI_DEVICE_ID_O2_8220 0x8220
#define PCI_DEVICE_ID_O2_8221 0x8221
#define PCI_DEVICE_ID_O2_8320 0x8320
#define PCI_DEVICE_ID_O2_8321 0x8321
#define PCI_DEVICE_ID_RICOH_R5C822 0x0822
#define PCI_DEVICE_ID_RICOH_R5C843 0x0843
#define PCI_DEVICE_ID_RICOH_R5CE822 0xe822
#define PCI_DEVICE_ID_RICOH_R5CE823 0xe823

/* ---- SDIO ids (mod_devicetable.h) --------------------------------------------------- */

#define SDIO_ANY_ID (~0)
struct sdio_device_id {
	__u8 class;
	__u16 vendor;
	__u16 device;
	kernel_ulong_t driver_data;
};

/* ---- Wait queues with an entry: the host never sleeps for another thread ------------ */

#define DECLARE_WAITQUEUE(name, tsk) wait_queue_entry_t name = { 0 }
#define add_wait_queue(wq, entry) do { (void)(wq); (void)(entry); } while (0)
#define remove_wait_queue(wq, entry) do { (void)(wq); (void)(entry); } while (0)

/* ---- Scatterlists: tables, copies and the mapping iterator (sdhci PIO) ------------- */

struct scatterlist;
struct sg_table;
int sg_alloc_table(struct sg_table *table, unsigned int nents, gfp_t gfp);
void sg_free_table(struct sg_table *table);
size_t sg_copy_from_buffer(struct scatterlist *sgl, unsigned int nents, const void *buf, size_t buflen);
size_t sg_copy_to_buffer(struct scatterlist *sgl, unsigned int nents, void *buf, size_t buflen);

#define SG_MITER_ATOMIC (1 << 0)
#define SG_MITER_TO_SG (1 << 1)
#define SG_MITER_FROM_SG (1 << 2)
struct sg_mapping_iter {
	void *addr;
	size_t length;
	size_t consumed;
	/* The layer's own: where the iterator is. */
	struct scatterlist *ldh_sg;
	unsigned int ldh_left;
	unsigned int ldh_offset;
	bool ldh_started;
};
void sg_miter_start(struct sg_mapping_iter *miter, struct scatterlist *sgl, unsigned int nents, unsigned int flags);
bool sg_miter_next(struct sg_mapping_iter *miter);
void sg_miter_stop(struct sg_mapping_iter *miter);

struct device;
int dma_map_sg_attrs(struct device *dev, struct scatterlist *sg, int nents, int dir, unsigned long attrs);
void dma_unmap_sg_attrs(struct device *dev, struct scatterlist *sg, int nents, int dir, unsigned long attrs);
#define dma_map_sg(dev, sg, nents, dir) dma_map_sg_attrs(dev, sg, nents, dir, 0)
#define dma_unmap_sg(dev, sg, nents, dir) dma_unmap_sg_attrs(dev, sg, nents, dir, 0)
void dma_sync_sg_for_cpu(struct device *dev, struct scatterlist *sg, int nents, int dir);
void dma_sync_sg_for_device(struct device *dev, struct scatterlist *sg, int nents, int dir);

/* ---- Regulators: none (the controller powers the card itself) ---------------------- */

struct regulator;
static inline struct regulator *devm_regulator_get_optional(struct device *dev, const char *id) { return ERR_PTR(-ENODEV); }
static inline struct regulator *regulator_get_optional(struct device *dev, const char *id) { return ERR_PTR(-ENODEV); }
static inline int regulator_enable(struct regulator *r) { return 0; }
static inline int regulator_disable(struct regulator *r) { return 0; }
static inline int regulator_is_enabled(struct regulator *r) { return 0; }
static inline int regulator_set_voltage(struct regulator *r, int min_uv, int max_uv) { return 0; }
static inline int regulator_get_voltage(struct regulator *r) { return -EINVAL; }
static inline int regulator_count_voltages(struct regulator *r) { return 0; }
static inline int regulator_list_voltage(struct regulator *r, unsigned selector) { return -EINVAL; }
static inline int regulator_is_supported_voltage(struct regulator *r, int min_uv, int max_uv) { return 0; }
static inline int regulator_get_current_limit(struct regulator *r) { return 0; }
static inline int regulator_set_load(struct regulator *r, int load) { return 0; }

/* ---- GPIO descriptors and IRQ triggers: the host owns no GPIO line ----------------- */

#define IRQF_TRIGGER_NONE 0x00000000
#define IRQF_TRIGGER_RISING 0x00000001
#define IRQF_TRIGGER_FALLING 0x00000002
struct gpio_desc;
static inline struct gpio_desc *devm_gpiod_get_index(struct device *dev, const char *con_id, unsigned int idx, int flags) { return ERR_PTR(-ENOENT); }
static inline struct gpio_desc *devm_gpiod_get_optional(struct device *dev, const char *con_id, int flags) { return NULL; }
static inline int gpiod_to_irq(const struct gpio_desc *desc) { return -EINVAL; }
static inline int gpiod_cansleep(const struct gpio_desc *desc) { return 0; }
static inline int gpiod_is_active_low(const struct gpio_desc *desc) { return 0; }
static inline void gpiod_toggle_active_low(struct gpio_desc *desc) { }
static inline int gpiod_set_debounce(struct gpio_desc *desc, unsigned int debounce) { return -ENOTSUPP; }
static inline int gpiod_set_config(struct gpio_desc *desc, unsigned long config) { return -ENOTSUPP; }

/* ---- Firmware properties, OF aliases, ACPI: nothing describes the slot ------------- */

static inline int device_property_read_u32_array(const struct device *dev, const char *name, u32 *val, size_t n) { return -EINVAL; }
static inline int device_property_read_u64(const struct device *dev, const char *name, u64 *val) { return -EINVAL; }
static inline bool device_property_read_bool(const struct device *dev, const char *name) { return false; }
static inline int device_property_count_u32(const struct device *dev, const char *name) { return -EINVAL; }
static inline int of_alias_get_id(struct device_node *np, const char *stem) { return -ENODEV; }
static inline int of_alias_get_highest_id(const char *stem) { return -ENODEV; }
#define acpi_evaluate_dsm_typed(handle, guid, rev, func, argv4, type) ((union acpi_object *)NULL)

/* ---- Power management: no runtime PM, no wakeups, no QoS --------------------------- */

#define PM_QOS_LATENCY_ANY S32_MAX
struct wakeup_source { const char *name; };
static inline struct wakeup_source *wakeup_source_register(struct device *dev, const char *name) { return NULL; }
static inline void wakeup_source_unregister(struct wakeup_source *ws) { }
static inline void __pm_wakeup_event(struct wakeup_source *ws, unsigned int msec) { }
#define pm_runtime_no_callbacks(dev) do { (void)(dev); } while (0)
#define pm_suspend_ignore_children(dev, enable) do { (void)(dev); } while (0)
#define pm_generic_runtime_suspend NULL
#define pm_generic_runtime_resume NULL
#define dev_pm_qos_expose_latency_tolerance(dev) 0
#define dev_pm_qos_hide_latency_tolerance(dev) do { (void)(dev); } while (0)
#define dev_pm_domain_attach(dev, power_on) 0
#define dev_pm_domain_detach(dev, power_off) do { (void)(dev); } while (0)

/* ---- The driver core ---------------------------------------------------------------- */

enum probe_type { PROBE_DEFAULT_STRATEGY, PROBE_PREFER_ASYNCHRONOUS, PROBE_FORCE_SYNCHRONOUS };
enum device_removable { DEVICE_REMOVABLE_NOT_SUPPORTED = 0, DEVICE_REMOVABLE_UNKNOWN, DEVICE_FIXED, DEVICE_REMOVABLE };
#define dev_set_removable(dev, removable) do { (void)(dev); } while (0)
#define kobj_to_dev(k) ((struct device *)NULL)
#define DEVICE_ATTR(_name, _mode, _show, _store) \
	struct device_attribute dev_attr_##_name = { .attr = { .name = #_name, .mode = (_mode) } }
#ifndef S_IRUGO
#define S_IRUGO 0444
#endif
typedef void (*dr_release_t)(struct device *dev, void *res);
void *devres_alloc(dr_release_t release, size_t size, gfp_t gfp);
void devres_add(struct device *dev, void *res);
void devres_free(void *res);
static inline void add_device_randomness(const void *buf, size_t len) { }

#ifndef dmi_match
#define dmi_match(field, str) false
#endif
static inline int pcibios_err_to_errno(int err)
{ return err <= 0 ? err : err == 0x86 ? -ENODEV : err == 0x87 ? -EFAULT : err == 0x88 ? -EIO : -ERANGE; }
#define module_platform_driver(drv) module_driver(drv, platform_driver_register, platform_driver_unregister)
#define __ATTRIBUTE_GROUPS(n) static const struct attribute_group *n##_groups[] = { &n##_group, NULL }

/* ---- DMA engines: no external DMA (sdhci without CONFIG_MMC_SDHCI_EXTERNAL_DMA) ---- */

struct dma_chan;
#define dmaengine_terminate_sync(chan) 0

/* ---- The bridge (blk.c) with the host's Rust part (src/block.rs) ------------------- */

/* State of the card the bridge serves (ldh_blk_state). */
struct ldh_blk_info {
	u32 generation;	/* bumped on every insert and removal */
	u32 present;	/* a card is there and readable */
	u32 read_only;	/* write protect switch, or a card the bridge does not write */
	u32 sector_size;
	u64 sectors;
	char name[64];	/* "SD SC16G 14.8 GiB" */
	char driver[24];	/* the host driver: sdhci-pci, rtsx_pci_sdmmc */
};
int ldh_blk_state(struct ldh_blk_info *info);
int ldh_blk_rw(int write, u64 lba, u32 count, void *buf);
int ldh_blk_present(void);
int ldh_blk_host(void);
unsigned int ldh_blk_max_sectors(void);

#endif /* LDHOST_BLK_H */
