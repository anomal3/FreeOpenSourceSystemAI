/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: memory - kmalloc and friends (the host's heap), pages and
 * fragments (DMA memory of the host: a device may read and write them, and
 * dma_map_* of them needs no copy), managed (devm_) allocations. mm.c.
 */
#ifndef LDHOST_MM_H
#define LDHOST_MM_H

#include <ldhost/types.h>

#define PAGE_SHIFT 12
#define PAGE_SIZE (1UL << PAGE_SHIFT)
#define PAGE_MASK (~(PAGE_SIZE - 1))
#define PAGE_ALIGN(x) ALIGN(x, PAGE_SIZE)
#define PAGE_ALIGNED(x) IS_ALIGNED((unsigned long)(x), PAGE_SIZE)
#define offset_in_page(p) ((unsigned long)(p) & ~PAGE_MASK)
#define MAX_PAGE_ORDER 10

/* GFP flags: only __GFP_ZERO changes anything here. */
#define __GFP_DMA 0x01u
#define __GFP_HIGHMEM 0x02u
#define __GFP_DMA32 0x04u
#define __GFP_RECLAIMABLE 0x10u
#define __GFP_HIGH 0x20u
#define __GFP_IO 0x40u
#define __GFP_FS 0x80u
#define __GFP_ZERO 0x100u
#define __GFP_NOWARN 0x200u
#define __GFP_RETRY_MAYFAIL 0x400u
#define __GFP_NOFAIL 0x800u
#define __GFP_NORETRY 0x1000u
#define __GFP_COMP 0x4000u
#define __GFP_MEMALLOC 0x8000u
#define __GFP_DIRECT_RECLAIM 0x10000u
#define __GFP_KSWAPD_RECLAIM 0x20000u
#define __GFP_RECLAIM (__GFP_DIRECT_RECLAIM | __GFP_KSWAPD_RECLAIM)
#define __GFP_ACCOUNT 0x40000u
#define GFP_ATOMIC (__GFP_HIGH | __GFP_KSWAPD_RECLAIM)
#define GFP_KERNEL (__GFP_RECLAIM | __GFP_IO | __GFP_FS)
#define GFP_KERNEL_ACCOUNT (GFP_KERNEL | __GFP_ACCOUNT)
#define GFP_NOWAIT (__GFP_KSWAPD_RECLAIM)
#define GFP_NOIO (__GFP_RECLAIM)
#define GFP_NOFS (__GFP_RECLAIM | __GFP_IO)
#define GFP_USER (__GFP_RECLAIM | __GFP_IO | __GFP_FS)
#define GFP_DMA __GFP_DMA
#define GFP_DMA32 __GFP_DMA32
#define GFP_HIGHUSER GFP_USER
#define gfpflags_allow_blocking(g) (!!((g) & __GFP_DIRECT_RECLAIM))

/* The heap. */
void *ldh_kmalloc(size_t size, gfp_t gfp);
void ldh_kfree(const void *p);
void *ldh_krealloc(const void *p, size_t size, gfp_t gfp);
size_t ldh_ksize(const void *p);
#define kmalloc(size, gfp) ldh_kmalloc(size, gfp)
#define kmalloc_node(size, gfp, node) ldh_kmalloc(size, gfp)
#define kzalloc(size, gfp) ldh_kmalloc(size, (gfp) | __GFP_ZERO)
#define kzalloc_node(size, gfp, node) kzalloc(size, gfp)
#define kfree(p) ldh_kfree(p)
#define kfree_sensitive(p) ldh_kfree(p)
#define kvfree(p) ldh_kfree(p)
#define kvfree_sensitive(p, n) ldh_kfree(p)
#define krealloc(p, size, gfp) ldh_krealloc(p, size, gfp)
#define ksize(p) ldh_ksize(p)
#define kmalloc_array(n, size, gfp) ({ size_t __bytes; \
	__builtin_mul_overflow((size_t)(n), (size_t)(size), &__bytes) ? NULL : ldh_kmalloc(__bytes, gfp); })
#define kmalloc_array_node(n, size, gfp, node) kmalloc_array(n, size, gfp)
#define kcalloc(n, size, gfp) kmalloc_array(n, size, (gfp) | __GFP_ZERO)
#define kcalloc_node(n, size, gfp, node) kcalloc(n, size, gfp)
#define krealloc_array(p, n, size, gfp) ldh_krealloc(p, (n) * (size), gfp)
#define kvmalloc(size, gfp) kmalloc(size, gfp)
#define kvzalloc(size, gfp) kzalloc(size, gfp)
#define kvmalloc_array(n, size, gfp) kmalloc_array(n, size, gfp)
#define kvcalloc(n, size, gfp) kcalloc(n, size, gfp)
#define kvmalloc_node(size, gfp, node) kmalloc(size, gfp)
#define kvzalloc_node(size, gfp, node) kzalloc(size, gfp)
#define vmalloc(size) kmalloc(size, GFP_KERNEL)
#define vzalloc(size) kzalloc(size, GFP_KERNEL)
#define vmalloc_node(size, node) vmalloc(size)
#define vzalloc_node(size, node) vzalloc(size)
#define vmalloc_array(n, size) kmalloc_array(n, size, GFP_KERNEL)
#define vcalloc(n, size) kcalloc(n, size, GFP_KERNEL)
#define vfree(p) ldh_kfree(p)
#define is_vmalloc_addr(p) 0
#define kmemdup_array(src, n, size, gfp) kmemdup(src, (n) * (size), gfp)
#define struct_size(p, member, count) (sizeof(*(p)) + sizeof(*(p)->member) * (count))
#define flex_array_size(p, member, count) (sizeof(*(p)->member) * (count))
#define array_size(a, b) ((a) * (b))
#define array3_size(a, b, c) ((a) * (b) * (c))
#define size_add(a, b) ((a) + (b))
#define size_mul(a, b) ((a) * (b))
#define check_add_overflow(a, b, d) __builtin_add_overflow(a, b, d)
#define check_sub_overflow(a, b, d) __builtin_sub_overflow(a, b, d)
#define check_mul_overflow(a, b, d) __builtin_mul_overflow(a, b, d)

/* Slab caches: plain heap blocks of one size. */
struct kmem_cache { size_t size; const char *name; };
struct kmem_cache *kmem_cache_create(const char *name, unsigned int size, unsigned int align, unsigned long flags, void (*ctor)(void *));
void kmem_cache_destroy(struct kmem_cache *c);
#define kmem_cache_alloc(c, gfp) kmalloc((c)->size, gfp)
#define kmem_cache_zalloc(c, gfp) kzalloc((c)->size, gfp)
#define kmem_cache_free(c, p) kfree(p)
#define SLAB_HWCACHE_ALIGN 0x2000UL

/* Pages and fragments: DMA memory of the host. A page is a descriptor on the
 * heap and PAGE_SIZE << order bytes of DMA memory, page aligned. */
struct page {
	void *ldh_virt;
	unsigned int ldh_order;
	int ldh_refs;
	struct page *ldh_next;
	unsigned long private;
	void *pp;
};
typedef struct page *netmem_ref;
/* DMA memory alloc_pages leaves for sk_buffs and the driver (13.12). */
#define LDH_DMA_RESERVE (192 * 1024)
/* The biggest firmware file request_firmware reads (13.12). */
#define LDH_FIRMWARE_MAX (4u * 1024 * 1024)
struct page *ldh_alloc_pages(gfp_t gfp, unsigned int order);
void ldh_free_pages(struct page *page);
#define alloc_pages(gfp, order) ldh_alloc_pages(gfp, order)
#define alloc_page(gfp) ldh_alloc_pages(gfp, 0)
#define alloc_pages_node(node, gfp, order) ldh_alloc_pages(gfp, order)
#define dev_alloc_pages(order) ldh_alloc_pages(GFP_ATOMIC, order)
#define dev_alloc_page() ldh_alloc_pages(GFP_ATOMIC, 0)
#define __dev_alloc_pages(gfp, order) ldh_alloc_pages(gfp, order)
#define __dev_alloc_page(gfp) ldh_alloc_pages(gfp, 0)
static inline void get_page(struct page *page) { page->ldh_refs++; }
static inline void put_page(struct page *page) { if (--page->ldh_refs == 0) ldh_free_pages(page); }
#define __free_pages(page, order) put_page(page)
#define __free_page(page) put_page(page)
#define page_ref_count(page) ((page)->ldh_refs)
#define page_ref_inc(page) get_page(page)
#define page_ref_add(page, n) ((page)->ldh_refs += (n))
#define page_ref_sub(page, n) ((page)->ldh_refs -= (n))
#define page_count(page) ((page)->ldh_refs)
#define page_is_pfmemalloc(page) 0
#define dev_page_is_reusable(page) 1
#define page_to_nid(page) 0
#define compound_head(page) (page)
#define page_address(page) ((page)->ldh_virt)
#define lowmem_page_address(page) ((page)->ldh_virt)
#define kmap(page) page_address(page)
#define kunmap(page) do { (void)(page); } while (0)
#define kmap_atomic(page) page_address(page)
#define kunmap_atomic(addr) do { (void)(addr); } while (0)
#define kmap_local_page(page) page_address(page)
#define kunmap_local(addr) do { (void)(addr); } while (0)
phys_addr_t ldh_page_to_phys(struct page *page);
#define page_to_phys(page) ldh_page_to_phys(page)
struct page *ldh_virt_to_page(const void *addr);
#define virt_to_page(addr) ldh_virt_to_page(addr)
#define virt_to_head_page(addr) ldh_virt_to_page(addr)
static inline unsigned int get_order(unsigned long size)
{ unsigned int order = 0; size = (size - 1) >> PAGE_SHIFT; while (size) { order++; size >>= 1; } return order; }
unsigned long ldh_get_free_pages(gfp_t gfp, unsigned int order);
void ldh_free_pages_addr(unsigned long addr, unsigned int order);
#define __get_free_pages(gfp, order) ldh_get_free_pages(gfp, order)
#define __get_free_page(gfp) ldh_get_free_pages(gfp, 0)
#define get_zeroed_page(gfp) ldh_get_free_pages((gfp) | __GFP_ZERO, 0)
#define free_pages(addr, order) ldh_free_pages_addr(addr, order)
#define free_page(addr) ldh_free_pages_addr(addr, 0)

/* Fragments for receive buffers and skb heads (DMA memory). */
void *ldh_frag_alloc(unsigned int size, gfp_t gfp);
void ldh_frag_free(void *data);
#define napi_alloc_frag(size) ldh_frag_alloc(size, GFP_ATOMIC)
#define napi_alloc_frag_align(size, align) ldh_frag_alloc(ALIGN(size, align), GFP_ATOMIC)
#define netdev_alloc_frag(size) ldh_frag_alloc(size, GFP_ATOMIC)
#define netdev_alloc_frag_align(size, align) ldh_frag_alloc(ALIGN(size, align), GFP_ATOMIC)
#define skb_free_frag(data) ldh_frag_free(data)
#define page_frag_free(data) ldh_frag_free(data)
struct page_frag { struct page *page; u32 offset; u32 size; };
struct page_frag_cache { void *va; unsigned int offset; unsigned int size; };

/* Physical addresses: only the host's DMA memory has them. */
phys_addr_t ldh_virt_to_phys(const void *addr);
void *ldh_phys_to_virt(phys_addr_t phys);
#define virt_to_phys(a) ldh_virt_to_phys(a)
#define phys_to_virt(p) ldh_phys_to_virt(p)
#define __pa(a) ldh_virt_to_phys((const void *)(a))
#define __va(p) ldh_phys_to_virt(p)

/* User copies: a driver host has no user space; ioctl buffers are ours. */
#define copy_from_user(to, from, n) (memcpy((to), (const void *)(from), (n)), 0UL)
#define copy_to_user(to, from, n) (memcpy((void *)(to), (from), (n)), 0UL)
#define get_user(x, p) ({ (x) = *(p); 0; })
#define put_user(x, p) ({ *(p) = (x); 0; })
#define access_ok(p, n) 1

/* Capabilities: the host runs as root (SYS_NETDEV demands it). */
#define CAP_NET_ADMIN 12
#define CAP_NET_RAW 13
#define CAP_SYS_ADMIN 21
#define capable(cap) true
#define ns_capable(ns, cap) true

#endif /* LDHOST_MM_H */
