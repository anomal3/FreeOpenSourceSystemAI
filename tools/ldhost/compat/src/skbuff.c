// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: sk_buff. The head of every sk_buff is a fragment of DMA
// memory (mm.c), the struct itself is on the heap; the shared info lies at
// the end of the head, as in Linux, so build_skb() over a receive buffer works
// the same way.

#include <ldhost/linux.h>
#include <ldhost/host.h>

void *ldh_frag_start(const void *p);
extern unsigned int ldh_tx_inflight;

static void init_skb(struct sk_buff *skb, u8 *data, unsigned int size)
{
	skb->head = data;
	skb->data = data;
	skb->tail = data;
	skb->end = data + size;
	skb->truesize = SKB_TRUESIZE(size);
	refcount_set(&skb->users, 1);
	skb->mac_header = (u16)~0U;
	skb->network_header = (u16)~0U;
	skb->transport_header = (u16)~0U;
	memset(skb_shinfo(skb), 0, sizeof(struct skb_shared_info));
	atomic_set(&skb_shinfo(skb)->dataref, 1);
}

struct sk_buff *__alloc_skb(unsigned int size, gfp_t gfp, int flags, int node)
{
	struct sk_buff *skb;
	unsigned int bytes;
	u8 *data;

	(void)flags;
	(void)node;
	skb = kzalloc(sizeof(*skb), gfp);
	if (!skb)
		return NULL;
	size = SKB_DATA_ALIGN(size);
	bytes = size + SKB_DATA_ALIGN(sizeof(struct skb_shared_info));
	data = ldh_frag_alloc(bytes, gfp);
	if (!data) {
		kfree(skb);
		return NULL;
	}
	init_skb(skb, data, size);
	skb->head_frag = 1;
	return skb;
}

struct sk_buff *build_skb(void *data, unsigned int frag_size)
{
	struct sk_buff *skb = kzalloc(sizeof(*skb), GFP_ATOMIC);
	unsigned int size;

	if (!skb)
		return NULL;
	size = frag_size ? frag_size : (unsigned int)ksize(data);
	init_skb(skb, data, SKB_WITH_OVERHEAD(size));
	skb->head_frag = frag_size != 0;
	return skb;
}

struct sk_buff *__netdev_alloc_skb(struct net_device *dev, unsigned int length, gfp_t gfp)
{
	struct sk_buff *skb = __alloc_skb(length + NET_SKB_PAD, gfp, 0, NUMA_NO_NODE);

	if (!skb)
		return NULL;
	skb_reserve(skb, NET_SKB_PAD);
	skb->dev = dev;
	return skb;
}

struct sk_buff *__netdev_alloc_skb_ip_align(struct net_device *dev, unsigned int length, gfp_t gfp)
{
	struct sk_buff *skb = __netdev_alloc_skb(dev, length + NET_IP_ALIGN, gfp);

	if (skb && NET_IP_ALIGN)
		skb_reserve(skb, NET_IP_ALIGN);
	return skb;
}

struct sk_buff *napi_alloc_skb(struct napi_struct *napi, unsigned int length)
{
	return __netdev_alloc_skb_ip_align(napi ? napi->dev : NULL, length, GFP_ATOMIC);
}

static void free_head(struct sk_buff *skb)
{
	/* A head from a page_pool (build_skb over a receive fragment, then
	 * skb_mark_for_recycle, 20.12): it holds a reference on its page. */
	if (skb->pp_recycle) {
		struct page *page = virt_to_head_page(skb->head);

		skb->pp_recycle = 0;
		if (page)
			put_page(page);
		return;
	}
	if (skb->head_frag)
		ldh_frag_free(skb->head);
	else
		kfree(skb->head);
}

void kfree_skb(struct sk_buff *skb)
{
	struct skb_shared_info *sh;
	unsigned int i;

	if (!skb)
		return;
	if (!refcount_dec_and_test(&skb->users))
		return;
	sh = skb_shinfo(skb);
	for (i = 0; i < sh->nr_frags; i++)
		if (sh->frags[i].netmem)
			put_page(sh->frags[i].netmem);
	if (sh->frag_list)
		kfree_skb_list(sh->frag_list);
	if (skb->ldh_host_tx && ldh_tx_inflight)
		ldh_tx_inflight--;
	free_head(skb);
	kfree(skb);
}

void *skb_put(struct sk_buff *skb, unsigned int len)
{
	u8 *at = skb->tail;

	if (WARN_ON(skb_is_nonlinear(skb)))
		return at;
	skb->tail += len;
	skb->len += len;
	if (unlikely(skb->tail > skb->end)) {
		printk(KERN_EMERG "skb_put: over by %u bytes (len %u)\n", (unsigned int)(skb->tail - skb->end), skb->len);
		BUG();
	}
	return at;
}

void *skb_push(struct sk_buff *skb, unsigned int len)
{
	skb->data -= len;
	skb->len += len;
	if (unlikely(skb->data < skb->head)) {
		printk(KERN_EMERG "skb_push: under by %u bytes\n", (unsigned int)(skb->head - skb->data));
		BUG();
	}
	return skb->data;
}

void *skb_pull(struct sk_buff *skb, unsigned int len)
{
	if (len > skb->len)
		return NULL;
	if (len > skb_headlen(skb) && !__pskb_pull_tail(skb, len - skb_headlen(skb)))
		return NULL;
	return __skb_pull(skb, len);
}

/* Make room at the tail of the head: a bigger fragment, the bytes and the
 * shared info moved over. */
static int grow_tail(struct sk_buff *skb, unsigned int need)
{
	unsigned int headroom = skb_headroom(skb);
	unsigned int used = (unsigned int)(skb->tail - skb->head);
	unsigned int size = SKB_DATA_ALIGN(used + need + 64);
	u8 *data = ldh_frag_alloc(size + SKB_DATA_ALIGN(sizeof(struct skb_shared_info)), GFP_ATOMIC);
	struct skb_shared_info *old = skb_shinfo(skb);
	long mac = skb->mac_header;

	if (!data)
		return -ENOMEM;
	memcpy(data, skb->head, used);
	memcpy(data + size, old, sizeof(*old));
	free_head(skb);
	skb->head = data;
	skb->data = data + headroom;
	skb->tail = data + used;
	skb->end = data + size;
	skb->head_frag = 1;
	skb->mac_header = (u16)mac;
	return 0;
}

void *__pskb_pull_tail(struct sk_buff *skb, int delta)
{
	struct skb_shared_info *sh;
	int eat = delta;
	unsigned int i, k;

	if ((skb->end - skb->tail) < delta && grow_tail(skb, (unsigned int)delta))
		return NULL;
	if (skb_copy_bits(skb, skb_headlen(skb), skb->tail, delta))
		return NULL;
	sh = skb_shinfo(skb);
	for (i = 0, k = 0; i < sh->nr_frags; i++) {
		skb_frag_t *f = &sh->frags[i];
		if (eat >= (int)f->len) {
			eat -= f->len;
			put_page(f->netmem);
			continue;
		}
		if (eat) {
			f->offset += eat;
			f->len -= eat;
			eat = 0;
		}
		sh->frags[k++] = *f;
	}
	sh->nr_frags = (u8)k;
	skb->tail += delta;
	skb->data_len -= delta;
	return skb->tail;
}

void skb_trim(struct sk_buff *skb, unsigned int len)
{
	if (skb->len <= len)
		return;
	if (skb_is_nonlinear(skb)) {
		pskb_trim(skb, len);
		return;
	}
	skb->len = len;
	skb->tail = skb->data + len;
}

int pskb_trim(struct sk_buff *skb, unsigned int len)
{
	struct skb_shared_info *sh = skb_shinfo(skb);
	unsigned int headlen = skb_headlen(skb), left, i, k;

	if (len >= skb->len)
		return 0;
	if (len <= headlen) {
		for (i = 0; i < sh->nr_frags; i++)
			put_page(sh->frags[i].netmem);
		sh->nr_frags = 0;
		skb->data_len = 0;
		skb->len = len;
		skb->tail = skb->data + len;
		return 0;
	}
	left = len - headlen;
	for (i = 0, k = 0; i < sh->nr_frags; i++) {
		skb_frag_t *f = &sh->frags[i];
		if (!left) {
			put_page(f->netmem);
			continue;
		}
		if (f->len > left)
			f->len = left;
		left -= f->len;
		sh->frags[k++] = *f;
	}
	sh->nr_frags = (u8)k;
	skb->data_len = len - headlen;
	skb->len = len;
	return 0;
}

static int skb_pad_inner(struct sk_buff *skb, int pad, bool free_on_error)
{
	if (skb_is_nonlinear(skb) || ((skb->end - skb->tail) < pad && grow_tail(skb, (unsigned int)pad))) {
		if (free_on_error)
			kfree_skb(skb);
		return -ENOMEM;
	}
	memset(skb->tail, 0, pad);
	return 0;
}

int skb_pad(struct sk_buff *skb, int pad)
{
	return skb_pad_inner(skb, pad, true);
}

int __skb_put_padto(struct sk_buff *skb, unsigned int len, bool free_on_error)
{
	unsigned int size = skb->len;

	if (likely(size >= len))
		return 0;
	if (skb_pad_inner(skb, (int)(len - size), free_on_error))
		return -ENOMEM;
	skb_put(skb, len - size);
	return 0;
}

int skb_copy_bits(const struct sk_buff *skb, int offset, void *to, int len)
{
	const struct skb_shared_info *sh = skb_shinfo(skb);
	int headlen = (int)skb_headlen(skb), pos;
	unsigned int i;
	u8 *out = to;

	if (offset < 0 || len < 0 || offset + len > (int)skb->len)
		return -EFAULT;
	if (offset < headlen) {
		int n = min(headlen - offset, len);
		memcpy(out, skb->data + offset, n);
		out += n;
		len -= n;
		offset += n;
	}
	pos = headlen;
	for (i = 0; i < sh->nr_frags && len > 0; i++) {
		const skb_frag_t *f = &sh->frags[i];
		int end = pos + (int)f->len;
		if (offset < end) {
			int from = offset - pos;
			int n = min(end - offset, len);
			memcpy(out, (u8 *)page_address(f->netmem) + f->offset + from, n);
			out += n;
			len -= n;
			offset += n;
		}
		pos = end;
	}
	return len ? -EFAULT : 0;
}

void skb_add_rx_frag(struct sk_buff *skb, int i, struct page *page, int off, int size, unsigned int truesize)
{
	skb_fill_page_desc(skb, i, page, off, size);
	skb->len += size;
	skb->data_len += size;
	skb->truesize += truesize;
}

struct sk_buff *skb_copy(const struct sk_buff *skb, gfp_t gfp)
{
	struct sk_buff *n = __alloc_skb(skb_headroom(skb) + skb->len, gfp, 0, NUMA_NO_NODE);

	if (!n)
		return NULL;
	skb_reserve(n, (int)skb_headroom(skb));
	skb_put(n, skb->len);
	if (skb_copy_bits(skb, 0, n->data, (int)skb->len)) {
		kfree_skb(n);
		return NULL;
	}
	n->dev = skb->dev;
	n->protocol = skb->protocol;
	n->ip_summed = skb->ip_summed;
	n->priority = skb->priority;
	n->mac_header = skb->mac_header;
	n->network_header = skb->network_header;
	n->transport_header = skb->transport_header;
	n->vlan_proto = skb->vlan_proto;
	n->vlan_tci = skb->vlan_tci;
	n->ldh_vlan_present = skb->ldh_vlan_present;
	return n;
}

struct sk_buff *skb_clone(struct sk_buff *skb, gfp_t gfp)
{
	return skb_copy(skb, gfp);
}
