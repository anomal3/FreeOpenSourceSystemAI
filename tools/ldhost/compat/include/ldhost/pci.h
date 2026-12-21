/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: the PCI function the kernel gave the host, its registers
 * (ioremap, readl/writel), DMA mappings and interrupts. pci.c, dma.c, irq.c.
 *
 * What the kernel of FossAi does itself (SYS_DEVICE_OPEN): it enables memory
 * decoding and bus mastering and picks MSI or INTx. So pci_enable_device,
 * pci_set_master and pci_enable_msi only agree here. The configuration space
 * is the legacy 256 bytes (SYS_DEVICE_CONFIG); BARs and the ROM cannot be
 * written, port I/O does not exist (inb/outb say so once and do nothing).
 */
#ifndef LDHOST_PCI_H
#define LDHOST_PCI_H

#include <ldhost/types.h>
#include <ldhost/mm.h>
#include <ldhost/device.h>

/* ---- MMIO ------------------------------------------------------------------ */

static inline u8 readb(const volatile void __iomem *a) { u8 v = *(const volatile u8 *)a; dma_rmb(); return v; }
static inline u16 readw(const volatile void __iomem *a) { u16 v = *(const volatile u16 *)a; dma_rmb(); return v; }
static inline u32 readl(const volatile void __iomem *a) { u32 v = *(const volatile u32 *)a; dma_rmb(); return v; }
static inline u64 readq(const volatile void __iomem *a) { u64 v = *(const volatile u64 *)a; dma_rmb(); return v; }
static inline void writeb(u8 v, volatile void __iomem *a) { dma_wmb(); *(volatile u8 *)a = v; }
static inline void writew(u16 v, volatile void __iomem *a) { dma_wmb(); *(volatile u16 *)a = v; }
static inline void writel(u32 v, volatile void __iomem *a) { dma_wmb(); *(volatile u32 *)a = v; }
static inline void writeq(u64 v, volatile void __iomem *a) { dma_wmb(); *(volatile u64 *)a = v; }
#define readb_relaxed readb
#define readw_relaxed readw
#define readl_relaxed readl
#define readq_relaxed readq
#define writeb_relaxed writeb
#define writew_relaxed writew
#define writel_relaxed writel
#define writeq_relaxed writeq
#define __raw_readb readb
#define __raw_readw readw
#define __raw_readl readl
#define __raw_readq readq
#define __raw_writeb writeb
#define __raw_writew writew
#define __raw_writel writel
#define __raw_writeq writeq
#define ioread8(a) readb(a)
#define ioread16(a) readw(a)
#define ioread32(a) readl(a)
#define ioread64(a) readq(a)
#define iowrite8(v, a) writeb(v, a)
#define iowrite16(v, a) writew(v, a)
#define iowrite32(v, a) writel(v, a)
#define iowrite64(v, a) writeq(v, a)
#define ioread16be(a) be16_to_cpu(readw(a))
#define ioread32be(a) be32_to_cpu(readl(a))
#define iowrite16be(v, a) writew(cpu_to_be16(v), a)
#define iowrite32be(v, a) writel(cpu_to_be32(v), a)
#define lo_hi_readq(a) ((u64)readl(a) | ((u64)readl((const volatile u8 __iomem *)(a) + 4) << 32))
#define lo_hi_writeq(v, a) do { writel((u32)(v), a); writel((u32)((u64)(v) >> 32), (volatile u8 __iomem *)(a) + 4); } while (0)
static inline void ioread16_rep(const volatile void __iomem *a, void *buf, unsigned long n)
{ u16 *b = buf; while (n--) *b++ = readw(a); }
static inline void iowrite16_rep(volatile void __iomem *a, const void *buf, unsigned long n)
{ const u16 *b = buf; while (n--) writew(*b++, a); }
static inline void ioread32_rep(const volatile void __iomem *a, void *buf, unsigned long n)
{ u32 *b = buf; while (n--) *b++ = readl(a); }
static inline void iowrite32_rep(volatile void __iomem *a, const void *buf, unsigned long n)
{ const u32 *b = buf; while (n--) writel(*b++, a); }
static inline void memcpy_fromio(void *dst, const volatile void __iomem *src, size_t n)
{ u8 *d = dst; const volatile u8 *s = src; while (n--) *d++ = *s++; }
static inline void memcpy_toio(volatile void __iomem *dst, const void *src, size_t n)
{ volatile u8 *d = dst; const u8 *s = src; while (n--) *d++ = *s++; }
static inline void memset_io(volatile void __iomem *dst, int c, size_t n)
{ volatile u8 *d = dst; while (n--) *d++ = (u8)c; }

/* Port I/O: no system call gives it to a program yet. */
u32 ldh_port_in(unsigned long port, int width);
void ldh_port_out(unsigned long port, u32 value, int width);
#define inb(p) ((u8)ldh_port_in(p, 1))
#define inw(p) ((u16)ldh_port_in(p, 2))
#define inl(p) ((u32)ldh_port_in(p, 4))
#define outb(v, p) ldh_port_out(p, (u8)(v), 1)
#define outw(v, p) ldh_port_out(p, (u16)(v), 2)
#define outl(v, p) ldh_port_out(p, (u32)(v), 4)
#define inb_p inb
#define outb_p outb

void __iomem *ldh_ioremap(phys_addr_t phys, size_t size);
#define ioremap(p, s) ldh_ioremap(p, s)
#define ioremap_wc(p, s) ldh_ioremap(p, s)
#define ioremap_uc(p, s) ldh_ioremap(p, s)
#define ioremap_cache(p, s) ldh_ioremap(p, s)
#define ioremap_nocache(p, s) ldh_ioremap(p, s)
#define devm_ioremap(dev, p, s) ldh_ioremap(p, s)
#define iounmap(a) do { (void)(a); } while (0)
#define devm_iounmap(dev, a) do { (void)(a); } while (0)

/* ---- DMA --------------------------------------------------------------------- */

enum dma_data_direction { DMA_BIDIRECTIONAL = 0, DMA_TO_DEVICE = 1, DMA_FROM_DEVICE = 2, DMA_NONE = 3 };
#define DMA_BIT_MASK(n) (((n) == 64) ? ~0ULL : ((1ULL << (n)) - 1))
#define DMA_MAPPING_ERROR (~(dma_addr_t)0)
#define DMA_ATTR_WEAK_ORDERING (1UL << 1)
#define DMA_ATTR_WRITE_COMBINE (1UL << 2)
#define DMA_ATTR_NO_KERNEL_MAPPING (1UL << 4)
#define DMA_ATTR_SKIP_CPU_SYNC (1UL << 5)
#define DMA_ATTR_FORCE_CONTIGUOUS (1UL << 6)
#define DMA_ATTR_ALLOC_SINGLE_PAGES (1UL << 7)
#define DMA_ATTR_NO_WARN (1UL << 8)
#define DEFINE_DMA_UNMAP_ADDR(name) dma_addr_t name
#define DEFINE_DMA_UNMAP_LEN(name) u32 name
#define dma_unmap_addr(p, name) ((p)->name)
#define dma_unmap_addr_set(p, name, v) (((p)->name) = (v))
#define dma_unmap_len(p, name) ((p)->name)
#define dma_unmap_len_set(p, name, v) (((p)->name) = (v))

int dma_set_mask(struct device *dev, u64 mask);
int dma_set_coherent_mask(struct device *dev, u64 mask);
#define dma_set_mask_and_coherent(dev, mask) (dma_set_mask(dev, mask) ?: dma_set_coherent_mask(dev, mask))
#define dma_get_mask(dev) ((dev)->ldh_dma_mask)
#define dma_addressing_limited(dev) false
#define dma_get_required_mask(dev) DMA_BIT_MASK(64)
void *dma_alloc_coherent(struct device *dev, size_t size, dma_addr_t *handle, gfp_t gfp);
void dma_free_coherent(struct device *dev, size_t size, void *cpu, dma_addr_t handle);
#define dma_zalloc_coherent dma_alloc_coherent
#define dmam_alloc_coherent dma_alloc_coherent
#define dmam_free_coherent dma_free_coherent
#define dma_alloc_attrs(dev, size, handle, gfp, attrs) dma_alloc_coherent(dev, size, handle, gfp)
#define dma_free_attrs(dev, size, cpu, handle, attrs) dma_free_coherent(dev, size, cpu, handle)
dma_addr_t dma_map_single_attrs(struct device *dev, void *ptr, size_t size, enum dma_data_direction dir, unsigned long attrs);
void dma_unmap_single_attrs(struct device *dev, dma_addr_t addr, size_t size, enum dma_data_direction dir, unsigned long attrs);
void dma_sync_single_for_cpu(struct device *dev, dma_addr_t addr, size_t size, enum dma_data_direction dir);
void dma_sync_single_for_device(struct device *dev, dma_addr_t addr, size_t size, enum dma_data_direction dir);
#define dma_map_single(dev, ptr, size, dir) dma_map_single_attrs(dev, ptr, size, dir, 0)
#define dma_unmap_single(dev, addr, size, dir) dma_unmap_single_attrs(dev, addr, size, dir, 0)
#define dma_map_page_attrs(dev, page, off, size, dir, attrs) \
	dma_map_single_attrs(dev, (u8 *)page_address(page) + (off), size, dir, attrs)
#define dma_map_page(dev, page, off, size, dir) dma_map_page_attrs(dev, page, off, size, dir, 0)
#define dma_unmap_page_attrs(dev, addr, size, dir, attrs) dma_unmap_single_attrs(dev, addr, size, dir, attrs)
#define dma_unmap_page(dev, addr, size, dir) dma_unmap_single_attrs(dev, addr, size, dir, 0)
#define dma_sync_single_range_for_cpu(dev, addr, off, size, dir) dma_sync_single_for_cpu(dev, (addr) + (off), size, dir)
#define dma_sync_single_range_for_device(dev, addr, off, size, dir) dma_sync_single_for_device(dev, (addr) + (off), size, dir)
#define dma_mapping_error(dev, addr) ((addr) == DMA_MAPPING_ERROR ? -ENOMEM : 0)
#define dma_need_sync(dev, addr) false
#define dma_set_max_seg_size(dev, size) 0
#define dma_max_mapping_size(dev) SIZE_MAX
#define dma_get_cache_alignment() SMP_CACHE_BYTES
struct dma_pool;
struct dma_pool *dma_pool_create(const char *name, struct device *dev, size_t size, size_t align, size_t boundary);
void dma_pool_destroy(struct dma_pool *pool);
void *dma_pool_alloc(struct dma_pool *pool, gfp_t gfp, dma_addr_t *handle);
void dma_pool_free(struct dma_pool *pool, void *vaddr, dma_addr_t handle);
#define dma_pool_zalloc(pool, gfp, handle) dma_pool_alloc(pool, (gfp) | __GFP_ZERO, handle)
#define dmam_pool_create dma_pool_create

/* ---- Interrupts ------------------------------------------------------------- */

typedef enum irqreturn { IRQ_NONE = 0, IRQ_HANDLED = 1, IRQ_WAKE_THREAD = 2 } irqreturn_t;
#define IRQ_RETVAL(x) ((x) ? IRQ_HANDLED : IRQ_NONE)
typedef irqreturn_t (*irq_handler_t)(int irq, void *dev_id);
#define IRQF_SHARED 0x00000080
#define IRQF_PROBE_SHARED 0x00000100
#define IRQF_TIMER 0x00000200
#define IRQF_ONESHOT 0x00002000
#define IRQF_NO_SUSPEND 0x00004000
#define IRQF_NO_THREAD 0x00010000
#define IRQF_NO_AUTOEN 0x00080000
#define IRQF_TRIGGER_NONE 0
int request_threaded_irq(unsigned int irq, irq_handler_t handler, irq_handler_t thread_fn, unsigned long flags,
			 const char *name, void *dev_id);
#define request_irq(irq, handler, flags, name, dev) request_threaded_irq(irq, handler, NULL, flags, name, dev)
#define devm_request_irq(d, irq, handler, flags, name, dev) request_threaded_irq(irq, handler, NULL, flags, name, dev)
#define devm_request_threaded_irq(d, irq, h, t, flags, name, dev) request_threaded_irq(irq, h, t, flags, name, dev)
#define request_any_context_irq(irq, handler, flags, name, dev) request_threaded_irq(irq, handler, NULL, flags, name, dev)
const void *free_irq(unsigned int irq, void *dev_id);
#define devm_free_irq(d, irq, dev) free_irq(irq, dev)
void disable_irq(unsigned int irq);
void enable_irq(unsigned int irq);
#define disable_irq_nosync(irq) disable_irq(irq)
#define disable_hardirq(irq) (disable_irq(irq), true)
#define synchronize_irq(irq) do { (void)(irq); } while (0)
#define synchronize_hardirq(irq) true
#define irq_set_affinity_hint(irq, m) 0
#define irq_update_affinity_hint(irq, m) 0
#define irq_set_affinity_and_hint(irq, m) 0
#define irq_set_status_flags(irq, f) do { } while (0)
#define irq_get_irq_data(irq) NULL
#define enable_irq_wake(irq) 0
#define disable_irq_wake(irq) 0

/* ---- PCI ------------------------------------------------------------------------ */

#define PCI_ANY_ID (~0)
#define PCI_STD_NUM_BARS 6
#define PCI_ROM_RESOURCE 6
#define DEVICE_COUNT_RESOURCE 17
#define PCI_NUM_RESOURCES DEVICE_COUNT_RESOURCE

struct pci_device_id {
	u32 vendor, device;
	u32 subvendor, subdevice;
	u32 class, class_mask;
	kernel_ulong_t driver_data;
	u32 override_only;
};
#define PCI_DEVICE(vend, dev) .vendor = (vend), .device = (dev), .subvendor = PCI_ANY_ID, .subdevice = PCI_ANY_ID
#define PCI_DEVICE_SUB(vend, dev, subvend, subdev) .vendor = (vend), .device = (dev), .subvendor = (subvend), .subdevice = (subdev)
#define PCI_DEVICE_CLASS(dev_class, dev_class_mask) .class = (dev_class), .class_mask = (dev_class_mask), \
	.vendor = PCI_ANY_ID, .device = PCI_ANY_ID, .subvendor = PCI_ANY_ID, .subdevice = PCI_ANY_ID
#define PCI_VDEVICE(vend, dev) .vendor = PCI_VENDOR_ID_##vend, .device = (dev), .subvendor = PCI_ANY_ID, .subdevice = PCI_ANY_ID, 0, 0
#define PCI_DEVICE_DATA(vend, dev, data) .vendor = PCI_VENDOR_ID_##vend, .device = PCI_DEVICE_ID_##vend##_##dev, \
	.subvendor = PCI_ANY_ID, .subdevice = PCI_ANY_ID, 0, 0, .driver_data = (kernel_ulong_t)(data)

#define IORESOURCE_BITS 0x000000ff
#define IORESOURCE_TYPE_BITS 0x00001f00
#define IORESOURCE_IO 0x00000100
#define IORESOURCE_MEM 0x00000200
#define IORESOURCE_REG 0x00000300
#define IORESOURCE_IRQ 0x00000400
#define IORESOURCE_DMA 0x00000800
#define IORESOURCE_PREFETCH 0x00002000
#define IORESOURCE_READONLY 0x00004000
#define IORESOURCE_MEM_64 0x00100000
#define IORESOURCE_UNSET 0x20000000
#define IORESOURCE_DISABLED 0x10000000
struct resource {
	resource_size_t start;
	resource_size_t end;
	const char *name;
	unsigned long flags;
};
static inline resource_size_t resource_size(const struct resource *r) { return r->end - r->start + 1; }
#define resource_type(r) ((r)->flags & IORESOURCE_TYPE_BITS)

typedef int pci_power_t;
#define PCI_D0 ((pci_power_t)0)
#define PCI_D1 ((pci_power_t)1)
#define PCI_D2 ((pci_power_t)2)
#define PCI_D3hot ((pci_power_t)3)
#define PCI_D3cold ((pci_power_t)4)
#define PCI_UNKNOWN ((pci_power_t)5)
typedef unsigned int pci_channel_state_t;
enum pci_channel_state { pci_channel_io_normal = 1, pci_channel_io_frozen = 2, pci_channel_io_perm_failure = 3 };
typedef unsigned int pci_ers_result_t;
enum pci_ers_result {
	PCI_ERS_RESULT_NONE = 1, PCI_ERS_RESULT_CAN_RECOVER = 2, PCI_ERS_RESULT_NEED_RESET = 3,
	PCI_ERS_RESULT_DISCONNECT = 4, PCI_ERS_RESULT_RECOVERED = 5, PCI_ERS_RESULT_NO_AER_DRIVER = 6,
};

struct pci_bus { unsigned char number; struct pci_dev *self; struct pci_bus *parent; unsigned int bus_flags; struct resource busn_res; };
struct pci_driver;
struct pci_dev {
	struct list_head bus_list;
	struct pci_bus *bus;
	struct pci_bus *subordinate;
	unsigned int devfn;
	unsigned short vendor;
	unsigned short device;
	unsigned short subsystem_vendor;
	unsigned short subsystem_device;
	unsigned int class;
	u8 revision;
	u8 hdr_type;
	u8 pin;
	u8 pcie_cap;
	u8 msi_cap;
	u8 msix_cap;
	u8 pm_cap;
	u16 pcie_flags_reg;
	struct pci_driver *driver;
	u64 dma_mask;
	struct device dev;
	int cfg_size;
	unsigned int irq;
	struct resource resource[DEVICE_COUNT_RESOURCE];
	pci_channel_state_t error_state;
	unsigned int msi_enabled:1;
	unsigned int msix_enabled:1;
	unsigned int is_busmaster:1;
	unsigned int no_msi:1;
	unsigned int is_virtfn:1;
	unsigned int is_physfn:1;
	unsigned int broken_intx_masking:1;
	unsigned int current_state;
	/* Fields drivers set or read that mean nothing here (13.12). */
	unsigned int pme_poll:1;
	unsigned int state_saved:1;
	unsigned int needs_freset:1;
	unsigned int dev_flags;
	unsigned int d3hot_delay;
	unsigned int multifunction:1;
	/* The host's own: the handle of SYS_DEVICE_OPEN and the mapped BARs. */
	long ldh_handle;
	void __iomem *ldh_bar[PCI_STD_NUM_BARS];
	u32 ldh_saved_config[16];
};
#define to_pci_dev(d) container_of(d, struct pci_dev, dev)
#define dev_is_pci(d) true
#define pci_dev_id(pdev) ((u16)(((pdev)->bus->number << 8) | (pdev)->devfn))
#define pci_domain_nr(bus) 0
#define pci_is_root_bus(bus) ((bus)->parent == NULL)
#define pci_upstream_bridge(pdev) ((struct pci_dev *)NULL)
#define pci_physfn(pdev) (pdev)
#define PCI_DEVFN(slot, func) ((((slot) & 0x1f) << 3) | ((func) & 0x07))
#define PCI_SLOT(devfn) (((devfn) >> 3) & 0x1f)
#define PCI_FUNC(devfn) ((devfn) & 0x07)

struct pci_error_handlers {
	pci_ers_result_t (*error_detected)(struct pci_dev *dev, pci_channel_state_t error);
	pci_ers_result_t (*mmio_enabled)(struct pci_dev *dev);
	pci_ers_result_t (*slot_reset)(struct pci_dev *dev);
	void (*reset_prepare)(struct pci_dev *dev);
	void (*reset_done)(struct pci_dev *dev);
	void (*resume)(struct pci_dev *dev);
	void (*cor_error_detected)(struct pci_dev *dev);
};

struct pci_driver {
	const char *name;
	const struct pci_device_id *id_table;
	int (*probe)(struct pci_dev *dev, const struct pci_device_id *id);
	void (*remove)(struct pci_dev *dev);
	int (*suspend)(struct pci_dev *dev, pm_message_t state);
	int (*resume)(struct pci_dev *dev);
	void (*shutdown)(struct pci_dev *dev);
	int (*sriov_configure)(struct pci_dev *dev, int num_vfs);
	const struct pci_error_handlers *err_handler;
	const struct attribute_group **dev_groups;
	struct device_driver driver;
	bool driver_managed_dma;
	/* The host's own: the list of registered drivers. */
	struct list_head ldh_list;
};
#define to_pci_driver(drv) container_of(drv, struct pci_driver, driver)

int pci_register_driver(struct pci_driver *drv);
void pci_unregister_driver(struct pci_driver *drv);
#define __pci_register_driver(drv, owner, name) pci_register_driver(drv)
#define module_pci_driver(drv) module_driver(drv, pci_register_driver, pci_unregister_driver)
const struct pci_device_id *pci_match_id(const struct pci_device_id *ids, struct pci_dev *dev);

static inline void *pci_get_drvdata(struct pci_dev *pdev) { return dev_get_drvdata(&pdev->dev); }
static inline void pci_set_drvdata(struct pci_dev *pdev, void *data) { dev_set_drvdata(&pdev->dev, data); }
static inline const char *pci_name(const struct pci_dev *pdev) { return dev_name(&pdev->dev); }
#define pci_resource_start(dev, bar) ((dev)->resource[(bar)].start)
#define pci_resource_end(dev, bar) ((dev)->resource[(bar)].end)
#define pci_resource_flags(dev, bar) ((dev)->resource[(bar)].flags)
#define pci_resource_len(dev, bar) \
	((pci_resource_end((dev), (bar)) == 0) ? 0 : (pci_resource_end((dev), (bar)) - pci_resource_start((dev), (bar)) + 1))
#define pci_dev_get(d) (d)
#define pci_dev_put(d) do { (void)(d); } while (0)
#define pci_get_device(v, d, from) ((struct pci_dev *)NULL)
#define pci_get_slot(bus, devfn) ((struct pci_dev *)NULL)
#define pci_get_domain_bus_and_slot(dom, bus, devfn) ((struct pci_dev *)NULL)

int pci_enable_device(struct pci_dev *dev);
#define pci_enable_device_mem pci_enable_device
#define pcim_enable_device pci_enable_device
void pci_disable_device(struct pci_dev *dev);
#define pci_is_enabled(dev) 1
#define pci_device_is_present(dev) true
void pci_set_master(struct pci_dev *dev);
void pci_clear_master(struct pci_dev *dev);
int pci_select_bars(struct pci_dev *dev, unsigned long flags);
#define pci_request_regions(dev, name) 0
#define pci_request_selected_regions(dev, bars, name) 0
#define pci_request_selected_regions_exclusive(dev, bars, name) 0
#define pci_request_mem_regions(dev, name) 0
#define pci_request_region(dev, bar, name) 0
#define pcim_request_all_regions(dev, name) 0
#define pci_release_regions(dev) do { } while (0)
#define pci_release_selected_regions(dev, bars) do { } while (0)
#define pci_release_mem_regions(dev) do { } while (0)
#define pci_release_region(dev, bar) do { } while (0)
void __iomem *pci_iomap(struct pci_dev *dev, int bar, unsigned long max);
#define pci_ioremap_bar(dev, bar) pci_iomap(dev, bar, 0)
#define pci_ioremap_wc_bar(dev, bar) pci_iomap(dev, bar, 0)
#define pci_iomap_wc(dev, bar, max) pci_iomap(dev, bar, max)
#define pcim_iomap(dev, bar, max) pci_iomap(dev, bar, max)
#define pci_iounmap(dev, a) do { (void)(a); } while (0)
#define pcim_iounmap(dev, a) do { (void)(a); } while (0)
void __iomem *const *pcim_iomap_table(struct pci_dev *dev);
int pcim_iomap_regions(struct pci_dev *dev, int mask, const char *name);
#define pcim_iomap_region(dev, bar, name) pci_iomap(dev, bar, 0)

int pci_read_config_byte(const struct pci_dev *dev, int where, u8 *val);
int pci_read_config_word(const struct pci_dev *dev, int where, u16 *val);
int pci_read_config_dword(const struct pci_dev *dev, int where, u32 *val);
int pci_write_config_byte(const struct pci_dev *dev, int where, u8 val);
int pci_write_config_word(const struct pci_dev *dev, int where, u16 val);
int pci_write_config_dword(const struct pci_dev *dev, int where, u32 val);
u8 pci_find_capability(struct pci_dev *dev, int cap);
u8 pci_find_next_capability(struct pci_dev *dev, u8 pos, int cap);
#define pci_find_ext_capability(dev, cap) 0
#define pci_is_pcie(dev) ((dev)->pcie_cap != 0)
#define pci_pcie_cap(dev) ((dev)->pcie_cap)
#define pci_pcie_type(dev) (((dev)->pcie_flags_reg & 0x00f0) >> 4)
int pcie_capability_read_word(struct pci_dev *dev, int pos, u16 *val);
int pcie_capability_read_dword(struct pci_dev *dev, int pos, u32 *val);
int pcie_capability_write_word(struct pci_dev *dev, int pos, u16 val);
int pcie_capability_write_dword(struct pci_dev *dev, int pos, u32 val);
int pcie_capability_clear_and_set_word(struct pci_dev *dev, int pos, u16 clear, u16 set);
#define pcie_capability_set_word(dev, pos, set) pcie_capability_clear_and_set_word(dev, pos, 0, set)
#define pcie_capability_clear_word(dev, pos, clear) pcie_capability_clear_and_set_word(dev, pos, clear, 0)
#define pcie_capability_clear_and_set_word_locked pcie_capability_clear_and_set_word
int pcie_get_readrq(struct pci_dev *dev);
int pcie_set_readrq(struct pci_dev *dev, int rq);
#define pcie_get_mps(dev) 128
#define pcie_set_mps(dev, mps) 0
#define pcie_print_link_status(dev) do { } while (0)
#define pcie_bandwidth_available(dev, a, b, c) 0
#define pcie_aspm_enabled(dev) false
#define pci_disable_link_state(dev, state) 0
#define pci_disable_link_state_locked(dev, state) 0
#define pci_enable_link_state(dev, state) 0
#define PCIE_LINK_STATE_L0S 1
#define PCIE_LINK_STATE_L1 2
#define PCIE_LINK_STATE_CLKPM 4
#define PCIE_LINK_STATE_L1_1 8
#define PCIE_LINK_STATE_L1_2 16
#define PCIE_LINK_STATE_L1_1_PCIPM 32
#define PCIE_LINK_STATE_L1_2_PCIPM 64
#define PCIE_LINK_STATE_ALL 0x7f
int pcix_get_mmrbc(struct pci_dev *dev);
int pcix_set_mmrbc(struct pci_dev *dev, int mmrbc);
#define pcix_get_max_mmrbc(dev) 512
int pci_set_mwi(struct pci_dev *dev);
#define pci_try_set_mwi pci_set_mwi
void pci_clear_mwi(struct pci_dev *dev);
int pci_save_state(struct pci_dev *dev);
void pci_restore_state(struct pci_dev *dev);
#define pci_store_saved_state(dev) ((struct pci_saved_state *)NULL)
#define pci_load_saved_state(dev, s) 0
#define pci_load_and_free_saved_state(dev, s) 0
static inline int pci_set_power_state(struct pci_dev *dev, pci_power_t s) { dev->current_state = s; return 0; }
#define pci_choose_state(dev, msg) PCI_D3hot
static inline int pci_enable_wake(struct pci_dev *dev, pci_power_t s, bool en) { (void)dev; (void)s; (void)en; return 0; }
static inline int pci_wake_from_d3(struct pci_dev *dev, bool en) { (void)dev; (void)en; return 0; }
#define pci_prepare_to_sleep(dev) 0
#define pci_back_from_sleep(dev) 0
#define pci_pme_active(dev, en) do { } while (0)
#define pci_pme_capable(dev, s) false
#define pci_dev_run_wake(dev) false
#define pci_channel_offline(dev) ((dev)->error_state != pci_channel_io_normal)
#define pci_reset_function(dev) (-ENOTTY)
#define pci_reset_function_locked(dev) (-ENOTTY)
#define pcie_flr(dev) (-ENOTTY)
#define pci_wait_for_pending_transaction(dev) 1
#define pci_intx(dev, en) do { } while (0)
#define pci_ignore_hotplug(dev) do { } while (0)
#define pci_aer_clear_nonfatal_status(dev) 0
#define pci_enable_pcie_error_reporting(dev) 0
#define pci_disable_pcie_error_reporting(dev) 0
#define pci_num_vf(dev) 0
#define pci_sriov_get_totalvfs(dev) 0
#define pci_vfs_assigned(dev) 0
#define pci_enable_sriov(dev, n) (-ENODEV)
#define pci_disable_sriov(dev) do { } while (0)

/* Interrupt vectors: the kernel gives one (MSI if the function has it, else
 * INTx); more than one vector (MSI-X) is not there yet. */
#define PCI_IRQ_INTX (1 << 0)
#define PCI_IRQ_LEGACY PCI_IRQ_INTX
#define PCI_IRQ_MSI (1 << 1)
#define PCI_IRQ_MSIX (1 << 2)
#define PCI_IRQ_AFFINITY (1 << 3)
#define PCI_IRQ_ALL_TYPES (PCI_IRQ_INTX | PCI_IRQ_MSI | PCI_IRQ_MSIX)
struct msix_entry { u32 vector; u16 entry; };
int pci_enable_msi(struct pci_dev *dev);
void pci_disable_msi(struct pci_dev *dev);
#define pci_enable_msix_range(dev, entries, minv, maxv) (-ENOTSUPP)
#define pci_enable_msix_exact(dev, entries, n) (-ENOTSUPP)
#define pci_disable_msix(dev) do { } while (0)
#define pci_msix_vec_count(dev) (-EINVAL)
int pci_alloc_irq_vectors(struct pci_dev *dev, unsigned int min_vecs, unsigned int max_vecs, unsigned int flags);
#define pci_alloc_irq_vectors_affinity(dev, mn, mx, fl, aff) pci_alloc_irq_vectors(dev, mn, mx, fl)
#define pci_free_irq_vectors(dev) do { } while (0)
#define pci_irq_vector(dev, nr) ((nr) == 0 ? (int)(dev)->irq : -EINVAL)
#define pci_dev_msi_enabled(dev) ((dev)->msi_enabled || (dev)->msix_enabled)

/* Configuration space registers (uapi/linux/pci_regs.h). */
#define PCI_VENDOR_ID 0x00
#define PCI_DEVICE_ID 0x02
#define PCI_COMMAND 0x04
#define PCI_COMMAND_IO 0x1
#define PCI_COMMAND_MEMORY 0x2
#define PCI_COMMAND_MASTER 0x4
#define PCI_COMMAND_SPECIAL 0x8
#define PCI_COMMAND_INVALIDATE 0x10
#define PCI_COMMAND_VGA_PALETTE 0x20
#define PCI_COMMAND_PARITY 0x40
#define PCI_COMMAND_WAIT 0x80
#define PCI_COMMAND_SERR 0x100
#define PCI_COMMAND_FAST_BACK 0x200
#define PCI_COMMAND_INTX_DISABLE 0x400
#define PCI_STATUS 0x06
#define PCI_STATUS_INTERRUPT 0x08
#define PCI_STATUS_CAP_LIST 0x10
#define PCI_STATUS_66MHZ 0x20
#define PCI_STATUS_SIG_TARGET_ABORT 0x800
#define PCI_STATUS_REC_TARGET_ABORT 0x1000
#define PCI_STATUS_REC_MASTER_ABORT 0x2000
#define PCI_STATUS_SIG_SYSTEM_ERROR 0x4000
#define PCI_STATUS_DETECTED_PARITY 0x8000
#define PCI_CLASS_REVISION 0x08
#define PCI_REVISION_ID 0x08
#define PCI_CLASS_PROG 0x09
#define PCI_CLASS_DEVICE 0x0a
#define PCI_CACHE_LINE_SIZE 0x0c
#define PCI_LATENCY_TIMER 0x0d
#define PCI_HEADER_TYPE 0x0e
#define PCI_BIST 0x0f
#define PCI_BASE_ADDRESS_0 0x10
#define PCI_BASE_ADDRESS_1 0x14
#define PCI_BASE_ADDRESS_2 0x18
#define PCI_BASE_ADDRESS_3 0x1c
#define PCI_BASE_ADDRESS_4 0x20
#define PCI_BASE_ADDRESS_5 0x24
#define PCI_BASE_ADDRESS_SPACE_IO 0x01
#define PCI_BASE_ADDRESS_MEM_TYPE_64 0x04
#define PCI_BASE_ADDRESS_MEM_PREFETCH 0x08
#define PCI_BASE_ADDRESS_MEM_MASK (~0x0fUL)
#define PCI_BASE_ADDRESS_IO_MASK (~0x03UL)
#define PCI_CARDBUS_CIS 0x28
#define PCI_SUBSYSTEM_VENDOR_ID 0x2c
#define PCI_SUBSYSTEM_ID 0x2e
#define PCI_ROM_ADDRESS 0x30
#define PCI_CAPABILITY_LIST 0x34
#define PCI_INTERRUPT_LINE 0x3c
#define PCI_INTERRUPT_PIN 0x3d
#define PCI_MIN_GNT 0x3e
#define PCI_MAX_LAT 0x3f
#define PCI_CAP_LIST_ID 0
#define PCI_CAP_LIST_NEXT 1
#define PCI_CAP_FLAGS 2
#define PCI_CAP_ID_PM 0x01
#define PCI_CAP_ID_AGP 0x02
#define PCI_CAP_ID_VPD 0x03
#define PCI_CAP_ID_SLOTID 0x04
#define PCI_CAP_ID_MSI 0x05
#define PCI_CAP_ID_CHSWP 0x06
#define PCI_CAP_ID_PCIX 0x07
#define PCI_CAP_ID_HT 0x08
#define PCI_CAP_ID_VNDR 0x09
#define PCI_CAP_ID_DBG 0x0A
#define PCI_CAP_ID_SSVID 0x0D
#define PCI_CAP_ID_EXP 0x10
#define PCI_CAP_ID_MSIX 0x11
#define PCI_CAP_ID_AF 0x13
#define PCI_PM_PMC 2
#define PCI_PM_CAP_PME_D3cold 0x8000
#define PCI_PM_CTRL 4
#define PCI_PM_CTRL_STATE_MASK 0x0003
#define PCI_PM_CTRL_PME_ENABLE 0x0100
#define PCI_PM_CTRL_PME_STATUS 0x8000
#define PCI_MSI_FLAGS 2
#define PCI_MSI_FLAGS_ENABLE 0x0001
#define PCI_MSI_FLAGS_64BIT 0x0080
#define PCI_X_CMD 2
#define PCI_X_CMD_DPERR_E 0x0001
#define PCI_X_CMD_ERO 0x0002
#define PCI_X_CMD_READ_512 0x0000
#define PCI_X_CMD_READ_1K 0x0004
#define PCI_X_CMD_READ_2K 0x0008
#define PCI_X_CMD_READ_4K 0x000c
#define PCI_X_CMD_MAX_READ 0x000c
#define PCI_X_STATUS 4
#define PCI_X_STATUS_MAX_READ 0x00600000
#define PCI_EXP_FLAGS 0x02
#define PCI_EXP_FLAGS_VERS 0x000f
#define PCI_EXP_FLAGS_TYPE 0x00f0
#define PCI_EXP_TYPE_ENDPOINT 0x0
#define PCI_EXP_TYPE_LEG_END 0x1
#define PCI_EXP_TYPE_ROOT_PORT 0x4
#define PCI_EXP_DEVCAP 0x04
#define PCI_EXP_DEVCAP_PAYLOAD 0x00000007
#define PCI_EXP_DEVCAP_FLR 0x10000000
#define PCI_EXP_DEVCTL 0x08
#define PCI_EXP_DEVCTL_CERE 0x0001
#define PCI_EXP_DEVCTL_NFERE 0x0002
#define PCI_EXP_DEVCTL_FERE 0x0004
#define PCI_EXP_DEVCTL_URRE 0x0008
#define PCI_EXP_DEVCTL_RELAX_EN 0x0010
#define PCI_EXP_DEVCTL_PAYLOAD 0x00e0
#define PCI_EXP_DEVCTL_EXT_TAG 0x0100
#define PCI_EXP_DEVCTL_PHANTOM 0x0200
#define PCI_EXP_DEVCTL_AUX_PME 0x0400
#define PCI_EXP_DEVCTL_NOSNOOP_EN 0x0800
#define PCI_EXP_DEVCTL_READRQ 0x7000
#define PCI_EXP_DEVCTL_READRQ_128B 0x0000
#define PCI_EXP_DEVCTL_READRQ_256B 0x1000
#define PCI_EXP_DEVCTL_READRQ_512B 0x2000
#define PCI_EXP_DEVCTL_READRQ_1024B 0x3000
#define PCI_EXP_DEVCTL_READRQ_2048B 0x4000
#define PCI_EXP_DEVCTL_READRQ_4096B 0x5000
#define PCI_EXP_DEVCTL_BCR_FLR 0x8000
#define PCI_EXP_DEVSTA 0x0a
#define PCI_EXP_DEVSTA_CED 0x0001
#define PCI_EXP_DEVSTA_NFED 0x0002
#define PCI_EXP_DEVSTA_FED 0x0004
#define PCI_EXP_DEVSTA_URD 0x0008
#define PCI_EXP_DEVSTA_TRPND 0x0020
#define PCI_EXP_LNKCAP 0x0c
#define PCI_EXP_LNKCAP_SLS 0x0000000f
#define PCI_EXP_LNKCAP_MLW 0x000003f0
#define PCI_EXP_LNKCAP_ASPMS 0x00000c00
#define PCI_EXP_LNKCAP_ASPM_L0S 0x00000400
#define PCI_EXP_LNKCAP_ASPM_L1 0x00000800
#define PCI_EXP_LNKCTL 0x10
#define PCI_EXP_LNKCTL_ASPMC 0x0003
#define PCI_EXP_LNKCTL_ASPM_L0S 0x0001
#define PCI_EXP_LNKCTL_ASPM_L1 0x0002
#define PCI_EXP_LNKCTL_RCB 0x0008
#define PCI_EXP_LNKCTL_LD 0x0010
#define PCI_EXP_LNKCTL_RL 0x0020
#define PCI_EXP_LNKCTL_CCC 0x0040
#define PCI_EXP_LNKCTL_ES 0x0080
#define PCI_EXP_LNKCTL_CLKREQ_EN 0x0100
#define PCI_EXP_LNKSTA 0x12
#define PCI_EXP_LNKSTA_CLS 0x000f
#define PCI_EXP_LNKSTA_CLS_2_5GB 0x0001
#define PCI_EXP_LNKSTA_CLS_5_0GB 0x0002
#define PCI_EXP_LNKSTA_CLS_8_0GB 0x0003
#define PCI_EXP_LNKSTA_NLW 0x03f0
#define PCI_EXP_LNKSTA_NLW_X1 0x0010
#define PCI_EXP_LNKSTA_NLW_X2 0x0020
#define PCI_EXP_LNKSTA_NLW_X4 0x0040
#define PCI_EXP_LNKSTA_NLW_X8 0x0080
#define PCI_EXP_LNKSTA_NLW_SHIFT 4
#define PCI_EXP_SLTCAP 0x14
#define PCI_EXP_SLTCTL 0x18
#define PCI_EXP_SLTSTA 0x1a
#define PCI_EXP_RTCTL 0x1c
#define PCI_EXP_RTSTA 0x20
#define PCI_EXP_DEVCAP2 0x24
#define PCI_EXP_DEVCAP2_COMP_TMOUT_DIS 0x00000010
#define PCI_EXP_DEVCAP2_LTR 0x00000800
#define PCI_EXP_DEVCTL2 0x28
#define PCI_EXP_DEVCTL2_COMP_TIMEOUT 0x000f
#define PCI_EXP_DEVCTL2_COMP_TMOUT_DIS 0x0010
#define PCI_EXP_DEVCTL2_LTR_EN 0x0400
#define PCI_EXP_LNKCAP2 0x2c
#define PCI_EXP_LNKCTL2 0x30
#define PCI_EXP_LNKSTA2 0x32
#define PCI_EXT_CAP_ID_ERR 0x01
#define PCI_EXT_CAP_ID_DSN 0x03
#define PCI_EXT_CAP_ID_LTR 0x18
#define PCI_EXT_CAP_ID_L1SS 0x1E
#define PCI_L1SS_CAP 0x04
#define PCI_L1SS_CTL1 0x08
#define PCI_L1SS_CTL1_L1SS_MASK 0x0000000f
#define PCI_L1SS_CTL2 0x0c
#define PCI_ERR_UNCOR_STATUS 0x04
#define PCI_ERR_COR_STATUS 0x10

#define PCI_CLASS_NETWORK_ETHERNET 0x0200
#define PCI_CLASS_NETWORK_OTHER 0x0280
#define PCI_BASE_CLASS_NETWORK 0x02

/* Vendors (include/linux/pci_ids.h), as drivers name them. */
#define PCI_VENDOR_ID_INTEL 0x8086
#define PCI_VENDOR_ID_VMWARE 0x15ad
#define PCI_VENDOR_ID_REALTEK 0x10ec
#define PCI_VENDOR_ID_BROADCOM 0x14e4
#define PCI_VENDOR_ID_ATHEROS 0x168c
#define PCI_VENDOR_ID_AZWAVE 0x1a3b
#define PCI_VENDOR_ID_FOXCONN 0x105b
#define PCI_VENDOR_ID_ASMEDIA 0x1b21
#define PCI_VENDOR_ID_MEDIATEK 0x14c3
#define PCI_VENDOR_ID_ITTIM 0x0b48
#define PCI_VENDOR_ID_QMI 0x1a32
#define PCI_VENDOR_ID_UBIQUITI 0x0777
#define PCI_VENDOR_ID_ATTANSIC 0x1969
#define PCI_VENDOR_ID_MARVELL 0x11ab
#define PCI_VENDOR_ID_MARVELL_EXT 0x1b4b
#define PCI_VENDOR_ID_DLINK 0x1186
#define PCI_VENDOR_ID_AT 0x1259
#define PCI_VENDOR_ID_GIGABYTE 0x1458
#define PCI_VENDOR_ID_LINKSYS 0x1737
#define PCI_VENDOR_ID_USR 0x16ec
#define PCI_VENDOR_ID_NCUBE 0x10ff
#define PCI_VENDOR_ID_TTTECH 0x0357
#define PCI_VENDOR_ID_DELL 0x1028
#define PCI_VENDOR_ID_HP 0x103c
#define PCI_VENDOR_ID_IBM 0x1014
#define PCI_VENDOR_ID_LENOVO 0x17aa
#define PCI_VENDOR_ID_ASUSTEK 0x1043
#define PCI_VENDOR_ID_AMD 0x1022
#define PCI_VENDOR_ID_NVIDIA 0x10de
#define PCI_VENDOR_ID_QCOM 0x17cb
#define PCI_VENDOR_ID_AQUANTIA 0x1d6a
#define PCI_VENDOR_ID_REDHAT_QUMRANET 0x1af4
#define PCI_VENDOR_ID_SUN 0x108e
#define PCI_VENDOR_ID_APPLE 0x106b
#define PCI_VENDOR_ID_COMPAQ 0x0e11
#define PCI_VENDOR_ID_3COM 0x10b7
#define PCI_VENDOR_ID_SIS 0x1039
#define PCI_VENDOR_ID_VIA 0x1106
#define PCI_VENDOR_ID_NETGEAR 0x1385
#define PCI_VENDOR_ID_SUNDANCE 0x13f0
#define PCI_VENDOR_ID_SAMSUNG 0x144d

#endif /* LDHOST_PCI_H */
