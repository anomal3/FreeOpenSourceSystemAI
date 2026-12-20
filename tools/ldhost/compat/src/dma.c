// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: the DMA API.
//
// All memory a device may touch is DMA memory of the host (SYS_DMA_ALLOC:
// physically contiguous, uncached). dma_alloc_coherent takes it directly;
// fragments, skb heads and pages already are in it (mm.c), so mapping them
// is a lookup of the bus address. Anything else (kmalloc, the stack) is
// mapped through a bounce buffer: a copy to the device side when mapped for
// the device, back when unmapped or synced for the CPU - swiotlb in small.
// There is no IOMMU: the bus address is the physical one.

#include <ldhost/linux.h>
#include <ldhost/host.h>

int dma_set_mask(struct device *dev, u64 mask)
{
	if (mask < DMA_BIT_MASK(24))
		return -EIO;
	/* New DMA memory of the host comes from below the mask (13.12,
	 * SYS_DMA_ALLOC with a limit); memory already given above it - no. */
	if (ldh_host_dma_limit(mask))
		return -EIO;
	dev->ldh_dma_mask = mask;
	dev->dma_mask = &dev->ldh_dma_mask;
	return 0;
}

int dma_set_coherent_mask(struct device *dev, u64 mask)
{
	dev->coherent_dma_mask = mask;
	return mask < DMA_BIT_MASK(24) ? -EIO : 0;
}

static void check_mask(struct device *dev, u64 phys, size_t size)
{
	u64 mask = dev && dev->ldh_dma_mask ? dev->ldh_dma_mask : DMA_BIT_MASK(64);

	if (phys + size - 1 > mask)
		WARN_ONCE(1, "DMA address %#llx is above the mask %#llx of the device\n", phys, mask);
}

void *dma_alloc_coherent(struct device *dev, size_t size, dma_addr_t *handle, gfp_t gfp)
{
	u64 phys;
	void *p;

	(void)gfp;
	/* Linux gives page-aligned memory here; drivers count on it (64 KiB
	 * boundaries of descriptor rings, for one). */
	p = ldh_host_dma_alloc(ALIGN(size, PAGE_SIZE), PAGE_SIZE, &phys);
	if (!p) {
		dev_warn(dev, "dma_alloc_coherent: no DMA memory for %zu bytes\n", size);
		return NULL;
	}
	check_mask(dev, phys, size);
	*handle = phys;
	return p;
}

void dma_free_coherent(struct device *dev, size_t size, void *cpu, dma_addr_t handle)
{
	(void)dev;
	(void)handle;
	if (cpu)
		ldh_host_dma_free(cpu, ALIGN(size, PAGE_SIZE), PAGE_SIZE);
}

/* Bounce buffers: bus address -> the CPU memory behind it. */
struct bounce {
	dma_addr_t bus;
	void *cpu;
	void *buffer;
	size_t size;
};
/* mt76 (20.12) keeps a bounce mapping for each TX descriptor buffer (txwi,
 * kzalloc'd and mapped once for its whole life), as many as frames in flight:
 * 64 ran out under load. Lookups go only up to the highest slot ever used. */
#define MAX_BOUNCES 1024
static struct bounce bounces[MAX_BOUNCES];
static int bounce_top;

static struct bounce *bounce_of(dma_addr_t bus)
{
	int i;

	for (i = 0; i < bounce_top; i++)
		if (bounces[i].buffer && bus >= bounces[i].bus && bus < bounces[i].bus + bounces[i].size)
			return &bounces[i];
	return NULL;
}

dma_addr_t dma_map_single_attrs(struct device *dev, void *ptr, size_t size, enum dma_data_direction dir,
				unsigned long attrs)
{
	u64 phys = ldh_host_dma_phys(ptr);
	int i;

	(void)attrs;
	if (phys) {
		check_mask(dev, phys, size);
		return phys;
	}
	for (i = 0; i < MAX_BOUNCES; i++) {
		struct bounce *b = &bounces[i];
		if (b->buffer)
			continue;
		b->buffer = ldh_host_dma_alloc(size, SMP_CACHE_BYTES, &phys);
		if (!b->buffer)
			break;
		if (i >= bounce_top)
			bounce_top = i + 1;
		b->bus = phys;
		b->cpu = ptr;
		b->size = size;
		if (dir == DMA_TO_DEVICE || dir == DMA_BIDIRECTIONAL)
			memcpy(b->buffer, ptr, size);
		check_mask(dev, phys, size);
		return phys;
	}
	dev_warn(dev, "dma_map_single: no bounce buffer for %zu bytes\n", size);
	return DMA_MAPPING_ERROR;
}

void dma_unmap_single_attrs(struct device *dev, dma_addr_t addr, size_t size, enum dma_data_direction dir,
			    unsigned long attrs)
{
	struct bounce *b = bounce_of(addr);

	(void)dev;
	(void)size;
	if (!b)
		return;
	if ((dir == DMA_FROM_DEVICE || dir == DMA_BIDIRECTIONAL) && !(attrs & DMA_ATTR_SKIP_CPU_SYNC))
		memcpy(b->cpu, b->buffer, b->size);
	ldh_host_dma_free(b->buffer, b->size, SMP_CACHE_BYTES);
	memset(b, 0, sizeof(*b));
}

void dma_sync_single_for_cpu(struct device *dev, dma_addr_t addr, size_t size, enum dma_data_direction dir)
{
	struct bounce *b = bounce_of(addr);

	(void)dev;
	if (b && dir != DMA_TO_DEVICE) {
		size_t off = addr - b->bus;
		memcpy((u8 *)b->cpu + off, (u8 *)b->buffer + off, min(size, b->size - off));
	}
}

void dma_sync_single_for_device(struct device *dev, dma_addr_t addr, size_t size, enum dma_data_direction dir)
{
	struct bounce *b = bounce_of(addr);

	(void)dev;
	if (b && dir != DMA_FROM_DEVICE) {
		size_t off = addr - b->bus;
		memcpy((u8 *)b->buffer + off, (u8 *)b->cpu + off, min(size, b->size - off));
	}
}

/* dma_pool: blocks of one size from coherent memory. */
struct dma_pool {
	struct device *dev;
	size_t size;
	size_t align;
	const char *name;
};

struct dma_pool *dma_pool_create(const char *name, struct device *dev, size_t size, size_t align, size_t boundary)
{
	struct dma_pool *pool = kzalloc(sizeof(*pool), GFP_KERNEL);

	(void)boundary;
	if (!pool)
		return NULL;
	pool->dev = dev;
	pool->size = size;
	pool->align = align < SMP_CACHE_BYTES ? SMP_CACHE_BYTES : align;
	pool->name = name;
	return pool;
}

void dma_pool_destroy(struct dma_pool *pool)
{
	kfree(pool);
}

void *dma_pool_alloc(struct dma_pool *pool, gfp_t gfp, dma_addr_t *handle)
{
	u64 phys;
	void *p = ldh_host_dma_alloc(pool->size, pool->align, &phys);

	if (!p)
		return NULL;
	if (gfp & __GFP_ZERO)
		memset(p, 0, pool->size);
	*handle = phys;
	return p;
}

void dma_pool_free(struct dma_pool *pool, void *vaddr, dma_addr_t handle)
{
	(void)handle;
	if (vaddr)
		ldh_host_dma_free(vaddr, pool->size, pool->align);
}
