// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: memory.
//
//   kmalloc & co.   the host's heap (Rust, `alloc`); a header of 16 bytes keeps
//                   the size for kfree. Not DMA memory: dma_map_single of it
//                   goes through a bounce buffer (dma.c).
//   fragments       receive buffers and skb heads: DMA memory, cut into slots
//                   of 512/1024/2048/4096 bytes in chunks of 32 slots, so that
//                   skb_free_frag() of any address inside a slot finds it, as
//                   page_frag_free() does in Linux.
//   pages           alloc_pages(): DMA memory, page aligned, with a struct page
//                   on the heap; virt_to_page() looks them up.
//   devm_           a list on the device, released after remove() or a failed
//                   probe().

#include <ldhost/linux.h>
#include <ldhost/host.h>

/* ---- The heap -------------------------------------------------------------- */

#define HEAP_HEADER 16

void *ldh_kmalloc(size_t size, gfp_t gfp)
{
	u8 *block;

	if (size > (1UL << 30))
		return NULL;
	block = ldh_host_alloc(size + HEAP_HEADER, HEAP_HEADER);
	if (!block) {
		if (!(gfp & __GFP_NOWARN))
			pr_warn("kmalloc: no memory for %zu bytes\n", size);
		return NULL;
	}
	*(size_t *)block = size;
	if (gfp & __GFP_ZERO)
		memset(block + HEAP_HEADER, 0, size);
	return block + HEAP_HEADER;
}

size_t ldh_ksize(const void *p)
{
	if (!p)
		return 0;
	return *(const size_t *)((const u8 *)p - HEAP_HEADER);
}

void ldh_kfree(const void *p)
{
	u8 *block;

	if (!p || IS_ERR(p))
		return;
	block = (u8 *)p - HEAP_HEADER;
	ldh_host_free(block, *(size_t *)block + HEAP_HEADER, HEAP_HEADER);
}

void *ldh_krealloc(const void *p, size_t size, gfp_t gfp)
{
	void *n;
	size_t old;

	if (!p)
		return ldh_kmalloc(size, gfp);
	if (!size) {
		ldh_kfree(p);
		return NULL;
	}
	old = ldh_ksize(p);
	if (size <= old)
		return (void *)p;
	n = ldh_kmalloc(size, gfp & ~__GFP_ZERO);
	if (!n)
		return NULL;
	memcpy(n, p, old);
	if (gfp & __GFP_ZERO)
		memset((u8 *)n + old, 0, size - old);
	ldh_kfree(p);
	return n;
}

struct kmem_cache *kmem_cache_create(const char *name, unsigned int size, unsigned int align, unsigned long flags,
				     void (*ctor)(void *))
{
	struct kmem_cache *c = kzalloc(sizeof(*c), GFP_KERNEL);

	(void)align;
	(void)flags;
	(void)ctor;
	if (c) {
		c->size = size;
		c->name = name;
	}
	return c;
}

void kmem_cache_destroy(struct kmem_cache *c)
{
	kfree(c);
}

/* ---- Fragments: slots in DMA memory ------------------------------------------- */

#define SLOTS_PER_CHUNK 32
/* A fragment bigger than a page takes an entry of its own (20.12): Realtek
 * rtw88/rtw89 keep 256-512 receive buffers of ~11.5 KiB each, so 128 entries
 * ran out long before the DMA budget (16 MiB) did. */
#define MAX_CHUNKS 1024

struct chunk {
	u8 *base;
	u32 slot;	/* bytes of one slot; 0 - a free entry */
	u32 used;	/* bit per slot */
	size_t bytes;	/* the whole DMA block */
};

static struct chunk chunks[MAX_CHUNKS];

static u32 slot_class(unsigned int size)
{
	if (size <= 512)
		return 512;
	if (size <= 1024)
		return 1024;
	if (size <= 2048)
		return 2048;
	if (size <= 4096)
		return 4096;
	return 0;
}

static struct chunk *new_chunk(u32 slot, size_t bytes, unsigned int slots)
{
	u64 phys;
	int i;

	for (i = 0; i < MAX_CHUNKS; i++) {
		struct chunk *c = &chunks[i];
		if (c->slot)
			continue;
		c->base = ldh_host_dma_alloc(bytes, slot >= 4096 ? 4096 : SMP_CACHE_BYTES, &phys);
		if (!c->base)
			return NULL;
		c->slot = slot;
		c->bytes = bytes;
		c->used = slots >= 32 ? 0 : ~0U << slots;
		return c;
	}
	return NULL;
}

void *ldh_frag_alloc(unsigned int size, gfp_t gfp)
{
	u32 slot = slot_class(size);
	struct chunk *c = NULL;
	int i;

	if (!slot) {
		/* Bigger than a page: a chunk of one slot. */
		c = new_chunk((u32)ALIGN(size, SMP_CACHE_BYTES), ALIGN(size, SMP_CACHE_BYTES), 1);
		if (!c) {
			if (!(gfp & __GFP_NOWARN))
				pr_warn("no DMA memory for a fragment of %u bytes\n", size);
			return NULL;
		}
		c->used = ~0U;
		return c->base;
	}
	for (i = 0; i < MAX_CHUNKS; i++) {
		if (chunks[i].slot == slot && chunks[i].used != ~0U) {
			c = &chunks[i];
			break;
		}
	}
	if (!c)
		c = new_chunk(slot, (size_t)slot * SLOTS_PER_CHUNK, SLOTS_PER_CHUNK);
	if (!c) {
		if (!(gfp & __GFP_NOWARN))
			pr_warn("no DMA memory for a fragment of %u bytes\n", size);
		return NULL;
	}
	i = __builtin_ctz(~c->used);
	c->used |= 1U << i;
	return c->base + (size_t)i * c->slot;
}

static struct chunk *chunk_of(const void *p)
{
	const u8 *a = p;
	int i;

	for (i = 0; i < MAX_CHUNKS; i++) {
		struct chunk *c = &chunks[i];
		if (c->slot && a >= c->base && a < c->base + c->bytes)
			return c;
	}
	return NULL;
}

/* The start of the fragment that holds `p`, or NULL. */
void *ldh_frag_start(const void *p)
{
	struct chunk *c = chunk_of(p);

	if (!c)
		return NULL;
	return c->base + ((const u8 *)p - c->base) / c->slot * c->slot;
}

void ldh_frag_free(void *data)
{
	struct chunk *c;
	unsigned int i;
	int empty = 0, k;

	if (!data)
		return;
	c = chunk_of(data);
	if (!c) {
		WARN_ONCE(1, "skb_free_frag(%p): not a fragment of the host\n", data);
		return;
	}
	i = (unsigned int)(((u8 *)data - c->base) / c->slot);
	c->used &= ~(1U << i);
	if (c->used == 0 || c->bytes == c->slot) {
		/* Keep one empty chunk of a class; give the rest back. */
		for (k = 0; k < MAX_CHUNKS; k++)
			if (&chunks[k] != c && chunks[k].slot == c->slot && chunks[k].used == 0)
				empty++;
		if (empty || c->bytes == c->slot) {
			ldh_host_dma_free(c->base, c->bytes, c->slot >= 4096 ? 4096 : SMP_CACHE_BYTES);
			memset(c, 0, sizeof(*c));
		}
	}
}

/* ---- Pages --------------------------------------------------------------------- */

static struct page *pages;

struct page *ldh_alloc_pages(gfp_t gfp, unsigned int order)
{
	struct page *page;
	u64 phys;

	if (order > MAX_PAGE_ORDER)
		return NULL;
	/* Pages are what receive rings of drivers like igb fill themselves with,
	 * as many as they can: keep a reserve of DMA memory for the frames the
	 * kernel sends (sk_buff heads) and for the driver's own later needs, so
	 * a ring that wants more than the budget gets fewer buffers instead of
	 * starving transmit (13.12). */
	if (ldh_host_dma_left() < (PAGE_SIZE << order) + LDH_DMA_RESERVE)
		return NULL;
	page = kzalloc(sizeof(*page), gfp);
	if (!page)
		return NULL;
	page->ldh_virt = ldh_host_dma_alloc(PAGE_SIZE << order, PAGE_SIZE, &phys);
	if (!page->ldh_virt) {
		if (!(gfp & __GFP_NOWARN))
			pr_warn("no DMA memory for a page of order %u\n", order);
		kfree(page);
		return NULL;
	}
	page->ldh_order = order;
	page->ldh_refs = 1;
	page->ldh_next = pages;
	pages = page;
	return page;
}

void ldh_free_pages(struct page *page)
{
	struct page **at;

	for (at = &pages; *at; at = &(*at)->ldh_next) {
		if (*at == page) {
			*at = page->ldh_next;
			break;
		}
	}
	ldh_host_dma_free(page->ldh_virt, PAGE_SIZE << page->ldh_order, PAGE_SIZE);
	kfree(page);
}

struct page *ldh_virt_to_page(const void *addr)
{
	struct page *page;

	for (page = pages; page; page = page->ldh_next) {
		const u8 *start = page->ldh_virt;
		if ((const u8 *)addr >= start && (const u8 *)addr < start + (PAGE_SIZE << page->ldh_order))
			return page;
	}
	WARN_ONCE(1, "virt_to_page(%p): not a page of the host\n", addr);
	return NULL;
}

phys_addr_t ldh_page_to_phys(struct page *page)
{
	return ldh_host_dma_phys(page->ldh_virt);
}

unsigned long ldh_get_free_pages(gfp_t gfp, unsigned int order)
{
	struct page *page = ldh_alloc_pages(gfp, order);

	if (!page)
		return 0;
	if (gfp & __GFP_ZERO)
		memset(page->ldh_virt, 0, PAGE_SIZE << order);
	return (unsigned long)page->ldh_virt;
}

void ldh_free_pages_addr(unsigned long addr, unsigned int order)
{
	struct page *page;

	(void)order;
	if (!addr)
		return;
	page = ldh_virt_to_page((void *)addr);
	if (page)
		put_page(page);
}

phys_addr_t ldh_virt_to_phys(const void *addr)
{
	return ldh_host_dma_phys(addr);
}

void *ldh_phys_to_virt(phys_addr_t phys)
{
	return ldh_host_dma_virt(phys);
}

/* ---- Managed resources -------------------------------------------------------- */

struct devres {
	struct list_head list;
	void (*action)(void *);
	void *data;
};

static void devres_init(struct device *dev)
{
	if (!dev->ldh_devres.next)
		INIT_LIST_HEAD(&dev->ldh_devres);
}

void *devm_kmalloc(struct device *dev, size_t size, gfp_t gfp)
{
	struct devres *dr = ldh_kmalloc(sizeof(*dr) + size, gfp);

	if (!dr)
		return NULL;
	devres_init(dev);
	dr->action = NULL;
	dr->data = dr + 1;
	list_add_tail(&dr->list, &dev->ldh_devres);
	return dr->data;
}

void devm_kfree(struct device *dev, const void *p)
{
	struct devres *dr;

	devres_init(dev);
	list_for_each_entry(dr, &dev->ldh_devres, list) {
		if (!dr->action && dr->data == p) {
			list_del(&dr->list);
			kfree(dr);
			return;
		}
	}
}

int devm_add_action(struct device *dev, void (*action)(void *), void *data)
{
	struct devres *dr = kzalloc(sizeof(*dr), GFP_KERNEL);

	if (!dr)
		return -ENOMEM;
	devres_init(dev);
	dr->action = action;
	dr->data = data;
	list_add_tail(&dr->list, &dev->ldh_devres);
	return 0;
}

void ldh_devres_release_all(struct device *dev)
{
	devres_init(dev);
	/* Last in, first out - as Linux releases them. */
	while (!list_empty(&dev->ldh_devres)) {
		struct devres *dr = list_last_entry(&dev->ldh_devres, struct devres, list);
		list_del(&dr->list);
		if (dr->action)
			dr->action(dr->data);
		kfree(dr);
	}
}

/* ---- Firmware ------------------------------------------------------------------- */

/* Where the files of linux-firmware are looked for (13.12): the firmware
 * package of the host's drivers, the host's own package, and /lib/firmware.
 * The name is the one the driver asks for ("rtl_nic/rtl8168h-2.fw"). */
static const char *const firmware_dirs[] = {
	"/opt/ldhost-net-firmware/firmware/",
	"/opt/ldhost-net/firmware/",
	/* Firmware of the Wi-Fi drivers other than Intel (rtw88 ...; package ldhost-wifi-firmware, 20.12). */
	"/opt/ldhost-wifi-firmware/firmware/",
	"/opt/linux-firmware/firmware/",
	/* Intel Wi-Fi firmware (package wifi-iwlwifi, also used by the native driver; 13.12). */
	"/opt/wifi-iwlwifi/firmware/",
	"/lib/firmware/",
	NULL,
};

/* The whole file, read in pieces into a growing buffer; NULL - no file. */
static u8 *read_whole(const char *path, size_t *len)
{
	long fd = ldh_host_file_open(path);
	size_t cap = 0, used = 0;
	u8 *buf = NULL;

	if (fd < 0)
		return NULL;
	for (;;) {
		long got;
		if (used == cap) {
			size_t more = cap ? cap * 2 : 64 * 1024;
			u8 *bigger;
			if (more > LDH_FIRMWARE_MAX) {
				kfree(buf);
				ldh_host_file_close(fd);
				pr_err("firmware %s: larger than %u bytes\n", path, LDH_FIRMWARE_MAX);
				return NULL;
			}
			bigger = kmalloc(more, GFP_KERNEL);
			if (!bigger) {
				kfree(buf);
				ldh_host_file_close(fd);
				return NULL;
			}
			if (buf)
				memcpy(bigger, buf, used);
			kfree(buf);
			buf = bigger;
			cap = more;
		}
		got = ldh_host_file_read(fd, buf + used, cap - used);
		if (got <= 0)
			break;
		used += (size_t)got;
	}
	ldh_host_file_close(fd);
	*len = used;
	return buf;
}

/* A host linked by the DDK on the machine (21.12) names the firmware
 * directory of its own package (/opt/ddk-<driver>/firmware/) in the table it
 * generates (`ddk build`, modules.c); looked at first. Weak: other hosts have
 * none. */
extern const char *const ldh_firmware_dir_extra __attribute__((weak));

int request_firmware(const struct firmware **fw, const char *name, struct device *dev)
{
	char path[192];
	int i;

	*fw = NULL;
	if (!name || !*name || strstr(name, ".."))
		return -EINVAL;
	for (i = -1; i < 0 || firmware_dirs[i]; i++) {
		struct firmware *f;
		size_t len = 0;
		u8 *data;

		if (i < 0) {
			if (!&ldh_firmware_dir_extra || !ldh_firmware_dir_extra)
				continue;
			snprintf(path, sizeof(path), "%s%s", ldh_firmware_dir_extra, name);
		} else {
			snprintf(path, sizeof(path), "%s%s", firmware_dirs[i], name);
		}
		data = read_whole(path, &len);
		if (!data)
			continue;
		f = kzalloc(sizeof(*f), GFP_KERNEL);
		if (!f) {
			kfree(data);
			return -ENOMEM;
		}
		f->data = data;
		f->size = len;
		*fw = f;
		dev_info(dev, "firmware %s: %zu bytes from %s\n", name, len, path);
		return 0;
	}
	dev_warn(dev, "firmware %s: not found (package ldhost-net-firmware)\n", name);
	return -ENOENT;
}

void release_firmware(const struct firmware *fw)
{
	if (fw) {
		kfree(fw->data);
		kfree(fw);
	}
}
