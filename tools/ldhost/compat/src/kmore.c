// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: the kernel library of the wireless stack (13.12) - deferred
// RCU callbacks, binary search trees behind the rbtree interface, IDR, jhash,
// rhashtable, device classes and platform devices (names only), rfkill,
// scatterlists, utsname, small allocations. See kmore.h.

#include <ldhost/linux.h>
#include <ldhost/host.h>

// ---- RCU ---------------------------------------------------------------------------
//
// A callback waits for the end of the turn of the loop (ldh_rcu_run, called by
// the Rust loop of the host outside every driver call): whatever pointer the
// code that queued it still holds on its stack stays valid until then.

struct rcu_item {
	struct rcu_item *next;
	struct rcu_head *head;
	void (*func)(struct rcu_head *head);
	void *ptr;
};

static struct rcu_item *rcu_first, **rcu_last = &rcu_first;

static void rcu_queue(struct rcu_head *head, void (*func)(struct rcu_head *), void *ptr)
{
	struct rcu_item *item = kmalloc(sizeof(*item), GFP_ATOMIC);

	if (!item) {
		// No memory for the note: run it now rather than leak.
		if (func)
			func(head);
		else
			kfree(ptr);
		return;
	}
	item->next = NULL;
	item->head = head;
	item->func = func;
	item->ptr = ptr;
	*rcu_last = item;
	rcu_last = &item->next;
}

void call_rcu(struct rcu_head *head, void (*func)(struct rcu_head *head))
{
	rcu_queue(head, func, NULL);
}

void ldh_kfree_rcu(void *ptr)
{
	if (ptr)
		rcu_queue(NULL, NULL, ptr);
}

void ldh_rcu_run(void)
{
	// Callbacks may queue more: those wait for the next turn.
	struct rcu_item *item = rcu_first;

	rcu_first = NULL;
	rcu_last = &rcu_first;
	while (item) {
		struct rcu_item *next = item->next;

		if (item->func)
			item->func(item->head);
		else
			kfree(item->ptr);
		kfree(item);
		item = next;
	}
	ldh_jiffies();
}

// ---- Trees ----------------------------------------------------------------------------

static void rb_set_parent(struct rb_node *n, struct rb_node *p)
{
	n->__rb_parent_color = (unsigned long)p;
}

static void rb_change_child(struct rb_node *old, struct rb_node *new, struct rb_node *parent, struct rb_root *root)
{
	if (!parent)
		root->rb_node = new;
	else if (parent->rb_left == old)
		parent->rb_left = new;
	else
		parent->rb_right = new;
}

void rb_erase(struct rb_node *node, struct rb_root *root)
{
	struct rb_node *parent = rb_parent(node);

	if (!node->rb_left) {
		rb_change_child(node, node->rb_right, parent, root);
		if (node->rb_right)
			rb_set_parent(node->rb_right, parent);
	} else if (!node->rb_right) {
		rb_change_child(node, node->rb_left, parent, root);
		rb_set_parent(node->rb_left, parent);
	} else {
		// The successor (leftmost of the right subtree) takes the place.
		struct rb_node *succ = node->rb_right;

		while (succ->rb_left)
			succ = succ->rb_left;
		if (succ != node->rb_right) {
			struct rb_node *sp = rb_parent(succ);

			sp->rb_left = succ->rb_right;
			if (succ->rb_right)
				rb_set_parent(succ->rb_right, sp);
			succ->rb_right = node->rb_right;
			rb_set_parent(succ->rb_right, succ);
		}
		succ->rb_left = node->rb_left;
		rb_set_parent(succ->rb_left, succ);
		rb_change_child(node, succ, parent, root);
		rb_set_parent(succ, parent);
	}
	RB_CLEAR_NODE(node);
}

void rb_replace_node(struct rb_node *victim, struct rb_node *new, struct rb_root *root)
{
	struct rb_node *parent = rb_parent(victim);

	*new = *victim;
	if (victim->rb_left)
		rb_set_parent(victim->rb_left, new);
	if (victim->rb_right)
		rb_set_parent(victim->rb_right, new);
	rb_change_child(victim, new, parent, root);
}

struct rb_node *rb_first(const struct rb_root *root)
{
	struct rb_node *n = root->rb_node;

	if (!n)
		return NULL;
	while (n->rb_left)
		n = n->rb_left;
	return n;
}

struct rb_node *rb_last(const struct rb_root *root)
{
	struct rb_node *n = root->rb_node;

	if (!n)
		return NULL;
	while (n->rb_right)
		n = n->rb_right;
	return n;
}

struct rb_node *rb_next(const struct rb_node *node)
{
	struct rb_node *parent;

	if (RB_EMPTY_NODE(node))
		return NULL;
	if (node->rb_right) {
		node = node->rb_right;
		while (node->rb_left)
			node = node->rb_left;
		return (struct rb_node *)node;
	}
	while ((parent = rb_parent(node)) && node == parent->rb_right)
		node = parent;
	return parent;
}

struct rb_node *rb_prev(const struct rb_node *node)
{
	struct rb_node *parent;

	if (RB_EMPTY_NODE(node))
		return NULL;
	if (node->rb_left) {
		node = node->rb_left;
		while (node->rb_right)
			node = node->rb_right;
		return (struct rb_node *)node;
	}
	while ((parent = rb_parent(node)) && node == parent->rb_left)
		node = parent;
	return parent;
}

// ---- IDR ----------------------------------------------------------------------------------

static int idr_grow(struct idr *idr, int need)
{
	int size = idr->ldh_size ? idr->ldh_size : 16;
	void **slots;

	while (size <= need)
		size *= 2;
	if (size == idr->ldh_size)
		return 0;
	slots = kcalloc(size, sizeof(void *), GFP_KERNEL);
	if (!slots)
		return -ENOMEM;
	if (idr->ldh_slots)
		memcpy(slots, idr->ldh_slots, sizeof(void *) * idr->ldh_size);
	kfree(idr->ldh_slots);
	idr->ldh_slots = slots;
	idr->ldh_size = size;
	return 0;
}

static int idr_alloc_from(struct idr *idr, void *ptr, int start, int end)
{
	int id, last = end > 0 ? end : INT_MAX;

	if (start < idr->ldh_base)
		start = idr->ldh_base;
	for (id = start; id < last; id++) {
		int at = id - idr->ldh_base;

		if (at >= idr->ldh_size && idr_grow(idr, at))
			return -ENOMEM;
		if (!idr->ldh_slots[at]) {
			idr->ldh_slots[at] = ptr;
			return id;
		}
	}
	return -ENOSPC;
}

int idr_alloc(struct idr *idr, void *ptr, int start, int end, gfp_t gfp)
{
	(void)gfp;
	return idr_alloc_from(idr, ptr, start, end);
}

int idr_alloc_cyclic(struct idr *idr, void *ptr, int start, int end, gfp_t gfp)
{
	int id = idr_alloc_from(idr, ptr, max(start, idr->ldh_next), end);

	(void)gfp;
	if (id == -ENOSPC)
		id = idr_alloc_from(idr, ptr, start, end);
	if (id >= 0)
		idr->ldh_next = id + 1;
	return id;
}

void *idr_find(const struct idr *idr, unsigned long id)
{
	long at = (long)id - idr->ldh_base;

	return at >= 0 && at < idr->ldh_size ? idr->ldh_slots[at] : NULL;
}

void *idr_remove(struct idr *idr, unsigned long id)
{
	long at = (long)id - idr->ldh_base;
	void *old;

	if (at < 0 || at >= idr->ldh_size)
		return NULL;
	old = idr->ldh_slots[at];
	idr->ldh_slots[at] = NULL;
	return old;
}

void *idr_replace(struct idr *idr, void *ptr, unsigned long id)
{
	long at = (long)id - idr->ldh_base;
	void *old;

	if (at < 0 || at >= idr->ldh_size || !idr->ldh_slots[at])
		return ERR_PTR(-ENOENT);
	old = idr->ldh_slots[at];
	idr->ldh_slots[at] = ptr;
	return old;
}

void idr_destroy(struct idr *idr)
{
	kfree(idr->ldh_slots);
	idr->ldh_slots = NULL;
	idr->ldh_size = 0;
}

void *idr_get_next(const struct idr *idr, int *nextid)
{
	int at = *nextid - idr->ldh_base;

	if (at < 0)
		at = 0;
	for (; at < idr->ldh_size; at++) {
		if (idr->ldh_slots[at]) {
			*nextid = at + idr->ldh_base;
			return idr->ldh_slots[at];
		}
	}
	return NULL;
}

int idr_for_each(const struct idr *idr, int (*fn)(int id, void *p, void *data), void *data)
{
	int at, ret;

	for (at = 0; at < idr->ldh_size; at++) {
		if (idr->ldh_slots[at]) {
			ret = fn(at + idr->ldh_base, idr->ldh_slots[at], data);
			if (ret)
				return ret;
		}
	}
	return 0;
}

// ---- jhash (Bob Jenkins' lookup3, as Linux has it) ---------------------------------------

#define JHASH_INITVAL 0xdeadbeef
#define rol32_(w, s) (((w) << (s)) | ((w) >> (32 - (s))))
#define jmix(a, b, c) do { \
	a -= c; a ^= rol32_(c, 4); c += b; b -= a; b ^= rol32_(a, 6); a += c; \
	c -= b; c ^= rol32_(b, 8); b += a; a -= c; a ^= rol32_(c, 16); c += b; \
	b -= a; b ^= rol32_(a, 19); a += c; c -= b; c ^= rol32_(b, 4); b += a; } while (0)
#define jfinal(a, b, c) do { \
	c ^= b; c -= rol32_(b, 14); a ^= c; a -= rol32_(c, 11); b ^= a; b -= rol32_(a, 25); \
	c ^= b; c -= rol32_(b, 16); a ^= c; a -= rol32_(c, 4); b ^= a; b -= rol32_(a, 14); \
	c ^= b; c -= rol32_(b, 24); } while (0)

static u32 get_le32(const u8 *p) { return p[0] | p[1] << 8 | p[2] << 16 | (u32)p[3] << 24; }

u32 jhash(const void *key, u32 length, u32 initval)
{
	const u8 *k = key;
	u32 a, b, c;

	a = b = c = JHASH_INITVAL + length + initval;
	while (length > 12) {
		a += get_le32(k);
		b += get_le32(k + 4);
		c += get_le32(k + 8);
		jmix(a, b, c);
		length -= 12;
		k += 12;
	}
	switch (length) {
	case 12: c += (u32)k[11] << 24; fallthrough;
	case 11: c += (u32)k[10] << 16; fallthrough;
	case 10: c += (u32)k[9] << 8; fallthrough;
	case 9: c += k[8]; fallthrough;
	case 8: b += (u32)k[7] << 24; fallthrough;
	case 7: b += (u32)k[6] << 16; fallthrough;
	case 6: b += (u32)k[5] << 8; fallthrough;
	case 5: b += k[4]; fallthrough;
	case 4: a += (u32)k[3] << 24; fallthrough;
	case 3: a += (u32)k[2] << 16; fallthrough;
	case 2: a += (u32)k[1] << 8; fallthrough;
	case 1: a += k[0];
		jfinal(a, b, c);
		break;
	case 0:
		break;
	}
	return c;
}

u32 jhash2(const u32 *k, u32 length, u32 initval)
{
	u32 a, b, c;

	a = b = c = JHASH_INITVAL + (length << 2) + initval;
	while (length > 3) {
		a += k[0];
		b += k[1];
		c += k[2];
		jmix(a, b, c);
		length -= 3;
		k += 3;
	}
	switch (length) {
	case 3: c += k[2]; fallthrough;
	case 2: b += k[1]; fallthrough;
	case 1: a += k[0];
		jfinal(a, b, c);
		break;
	case 0:
		break;
	}
	return c;
}

u32 jhash_3words(u32 a, u32 b, u32 c, u32 initval)
{
	a += JHASH_INITVAL;
	b += JHASH_INITVAL;
	c += initval;
	jfinal(a, b, c);
	return c;
}

// ---- rhashtable ------------------------------------------------------------------------------
//
// Chained buckets; the table doubles when it holds more objects than buckets.
// An rhltable keeps, per key, the first object in the chain and the others in
// its `next` list (rhlist_head), as Linux does.

#define RHT_MIN 16

static const void *rht_key(const struct rhashtable_params *p, const struct rhash_head *he)
{
	return (const u8 *)he - p->head_offset + p->key_offset;
}

static u32 rht_hash_key(const struct rhashtable *ht, const void *key, const struct rhashtable_params *p)
{
	u32 len = p->key_len ? p->key_len : ht->key_len;

	if (p->hashfn)
		return p->hashfn(key, len, 0);
	return jhash(key, len, 0);
}

static u32 rht_hash_obj(const struct rhashtable *ht, const struct rhash_head *he, const struct rhashtable_params *p)
{
	if (p->obj_hashfn)
		return p->obj_hashfn((const u8 *)he - p->head_offset, p->key_len, 0);
	return rht_hash_key(ht, rht_key(p, he), p);
}

static bool rht_match(struct rhashtable *ht, const void *key, const struct rhash_head *he, const struct rhashtable_params *p)
{
	if (p->obj_cmpfn) {
		struct rhashtable_compare_arg arg = { .ht = ht, .key = key };

		return p->obj_cmpfn(&arg, (const u8 *)he - p->head_offset) == 0;
	}
	return memcmp(rht_key(p, he), key, p->key_len ? p->key_len : ht->key_len) == 0;
}

int rhashtable_init(struct rhashtable *ht, const struct rhashtable_params *params)
{
	unsigned int size = RHT_MIN;

	memset(ht, 0, sizeof(*ht));
	ht->p = *params;
	ht->key_len = params->key_len;
	if (params->nelem_hint)
		size = max_t(unsigned int, RHT_MIN, roundup_pow_of_two(params->nelem_hint));
	ht->ldh_buckets = kcalloc(size, sizeof(void *), GFP_KERNEL);
	if (!ht->ldh_buckets)
		return -ENOMEM;
	ht->ldh_size = size;
	return 0;
}

int rhltable_init(struct rhltable *hlt, const struct rhashtable_params *params)
{
	int err = rhashtable_init(&hlt->ht, params);

	hlt->ht.rhlist = true;
	return err;
}

void rhashtable_free_and_destroy(struct rhashtable *ht, void (*free_fn)(void *ptr, void *arg), void *arg)
{
	unsigned int i;

	if (free_fn) {
		for (i = 0; i < ht->ldh_size; i++) {
			struct rhash_head *he = ht->ldh_buckets[i];

			while (he) {
				struct rhash_head *next = he->next;

				if (ht->rhlist) {
					struct rhlist_head *l = container_of(he, struct rhlist_head, rhead)->next;

					while (l) {
						struct rhlist_head *ln = l->next;

						free_fn((u8 *)l - ht->p.head_offset, arg);
						l = ln;
					}
				}
				free_fn((u8 *)he - ht->p.head_offset, arg);
				he = next;
			}
		}
	}
	kfree(ht->ldh_buckets);
	ht->ldh_buckets = NULL;
	ht->ldh_size = 0;
}

void rhashtable_destroy(struct rhashtable *ht)
{
	rhashtable_free_and_destroy(ht, NULL, NULL);
}

static void rht_grow(struct rhashtable *ht, const struct rhashtable_params *p)
{
	unsigned int size = ht->ldh_size * 2, i;
	struct rhash_head **buckets;

	if (p->max_size && size > p->max_size)
		return;
	buckets = kcalloc(size, sizeof(void *), GFP_ATOMIC);
	if (!buckets)
		return;
	for (i = 0; i < ht->ldh_size; i++) {
		struct rhash_head *he = ht->ldh_buckets[i];

		while (he) {
			struct rhash_head *next = he->next;
			u32 b = rht_hash_obj(ht, he, p) & (size - 1);

			he->next = buckets[b];
			buckets[b] = he;
			he = next;
		}
	}
	kfree(ht->ldh_buckets);
	ht->ldh_buckets = buckets;
	ht->ldh_size = size;
}

void *ldh_rht_lookup(struct rhashtable *ht, const void *key, const struct rhashtable_params *p)
{
	struct rhash_head *he;

	if (!ht->ldh_size)
		return NULL;
	for (he = ht->ldh_buckets[rht_hash_key(ht, key, p) & (ht->ldh_size - 1)]; he; he = he->next) {
		if (rht_match(ht, key, he, p))
			return ht->rhlist ? (void *)container_of(he, struct rhlist_head, rhead) : (void *)((u8 *)he - p->head_offset);
	}
	return NULL;
}

int ldh_rht_insert(struct rhashtable *ht, struct rhash_head *obj, const struct rhashtable_params *p, void **old, bool unique)
{
	u32 b;

	if (!ht->ldh_size)
		return -ENOMEM;
	if (unique) {
		void *found = ldh_rht_lookup(ht, rht_key(p, obj), p);

		if (found) {
			if (old)
				*old = found;
			return -EEXIST;
		}
	}
	if ((unsigned int)atomic_read(&ht->nelems) >= ht->ldh_size)
		rht_grow(ht, p);
	b = rht_hash_obj(ht, obj, p) & (ht->ldh_size - 1);
	obj->next = ht->ldh_buckets[b];
	ht->ldh_buckets[b] = obj;
	atomic_inc(&ht->nelems);
	return 0;
}

int ldh_rht_remove(struct rhashtable *ht, struct rhash_head *obj, const struct rhashtable_params *p)
{
	struct rhash_head **at;

	if (!ht->ldh_size)
		return -ENOENT;
	for (at = &ht->ldh_buckets[rht_hash_obj(ht, obj, p) & (ht->ldh_size - 1)]; *at; at = &(*at)->next) {
		if (*at == obj) {
			*at = obj->next;
			atomic_dec(&ht->nelems);
			return 0;
		}
	}
	return -ENOENT;
}

int ldh_rht_replace(struct rhashtable *ht, struct rhash_head *old, struct rhash_head *new, const struct rhashtable_params *p)
{
	struct rhash_head **at;

	if (!ht->ldh_size)
		return -ENOENT;
	for (at = &ht->ldh_buckets[rht_hash_obj(ht, old, p) & (ht->ldh_size - 1)]; *at; at = &(*at)->next) {
		if (*at == old) {
			new->next = old->next;
			*at = new;
			return 0;
		}
	}
	return -ENOENT;
}

int ldh_rhl_insert(struct rhltable *hlt, struct rhlist_head *list, const struct rhashtable_params *p)
{
	struct rhlist_head *first = ldh_rht_lookup(&hlt->ht, rht_key(p, &list->rhead), p);

	if (first) {
		// Behind the first object of the key.
		list->next = first->next;
		first->next = list;
		atomic_inc(&hlt->ht.nelems);
		return 0;
	}
	list->next = NULL;
	return ldh_rht_insert(&hlt->ht, &list->rhead, p, NULL, false);
}

int ldh_rhl_remove(struct rhltable *hlt, struct rhlist_head *list, const struct rhashtable_params *p)
{
	struct rhlist_head *first = ldh_rht_lookup(&hlt->ht, rht_key(p, &list->rhead), p), **at;

	if (!first)
		return -ENOENT;
	if (first == list) {
		// The second object of the key (if any) takes the place in the chain.
		if (list->next) {
			int err = ldh_rht_replace(&hlt->ht, &list->rhead, &list->next->rhead, p);

			atomic_dec(&hlt->ht.nelems);
			return err;
		}
		return ldh_rht_remove(&hlt->ht, &list->rhead, p);
	}
	for (at = &first->next; *at; at = &(*at)->next) {
		if (*at == list) {
			*at = list->next;
			atomic_dec(&hlt->ht.nelems);
			return 0;
		}
	}
	return -ENOENT;
}

void rhashtable_walk_enter(struct rhashtable *ht, struct rhashtable_iter *iter)
{
	memset(iter, 0, sizeof(*iter));
	iter->ht = ht;
}

void rhashtable_walk_exit(struct rhashtable_iter *iter)
{
	(void)iter;
}

int rhashtable_walk_start_check(struct rhashtable_iter *iter)
{
	(void)iter;
	return 0;
}

void *rhashtable_walk_next(struct rhashtable_iter *iter)
{
	struct rhashtable *ht = iter->ht;

	for (;;) {
		if (iter->p) {
			struct rhash_head *he = iter->p;

			iter->p = he->next;
			return (u8 *)he - ht->p.head_offset;
		}
		if (iter->slot >= ht->ldh_size) {
			iter->end_of_table = true;
			return NULL;
		}
		iter->p = ht->ldh_buckets[iter->slot++];
	}
}

// ---- Device classes, devices, platform devices --------------------------------------------
//
// Nothing is published anywhere: a class is a name, a device of a class is a
// struct device whose parent and name exist.

int class_register(const struct class *cls)
{
	(void)cls;
	return 0;
}

void class_unregister(const struct class *cls)
{
	(void)cls;
}

struct class *class_create(const char *name)
{
	struct class *cls = kzalloc(sizeof(*cls), GFP_KERNEL);

	if (!cls)
		return ERR_PTR(-ENOMEM);
	cls->name = name;
	return cls;
}

void class_destroy(const struct class *cls)
{
	kfree(cls);
}

/* ---- A small driver core (21.12, bcma) -------------------------------------------- */

/* Devices of a bus with match() and the drivers registered on it; a device is
 * bound to the first driver whose match() says yes, then probe() of the bus
 * (or of the driver) runs - when either of them appears. Other devices
 * (wiphy, hwsim radios, classes) have no such bus: names only, as before. */
#define LDH_BUS_DEVICES 64
#define LDH_BUS_DRIVERS 16
static struct device *ldh_bus_devices[LDH_BUS_DEVICES];
static struct device_driver *ldh_bus_drivers[LDH_BUS_DRIVERS];

static bool ldh_on_bus(const struct device *dev)
{
	/* A bus without match() but with probe() matches every driver, as in
	 * Linux (22.12: the MMC bus - its cards go to the block bridge). */
	return dev->bus && (dev->bus->match || dev->bus->probe);
}

static void ldh_bind(struct device *dev, struct device_driver *drv)
{
	const struct bus_type *bus = dev->bus;
	int err;

	if (dev->driver || drv->bus != bus || (bus->match && !bus->match(dev, drv)))
		return;
	dev->driver = drv;
	if (!dev->ldh_driver_name)
		dev->ldh_driver_name = drv->name;
	err = bus->probe ? bus->probe(dev) : drv->probe ? drv->probe(dev) : 0;
	if (err) {
		dev->driver = NULL;
		if (err != -ENODEV && err != -ENXIO)
			pr_warn("%s %s: probe failed: %d\n", drv->name, dev_name(dev), err);
	}
}

static void ldh_unbind(struct device *dev)
{
	struct device_driver *drv = dev->driver;

	if (!drv)
		return;
	if (dev->bus->remove)
		dev->bus->remove(dev);
	else if (drv->remove)
		drv->remove(dev);
	dev->driver = NULL;
}

int bus_register(const struct bus_type *bus)
{
	(void)bus;
	return 0;
}

void bus_unregister(const struct bus_type *bus)
{
	(void)bus;
}

int device_add(struct device *dev)
{
	int i;

	if (!ldh_on_bus(dev))
		return 0;
	for (i = 0; i < LDH_BUS_DEVICES && ldh_bus_devices[i]; i++)
		;
	if (i == LDH_BUS_DEVICES)
		return -ENOSPC;
	ldh_bus_devices[i] = dev;
	for (i = 0; i < LDH_BUS_DRIVERS && !dev->driver; i++)
		if (ldh_bus_drivers[i])
			ldh_bind(dev, ldh_bus_drivers[i]);
	return 0;
}

void device_del(struct device *dev)
{
	int i;

	if (!ldh_on_bus(dev))
		return;
	ldh_unbind(dev);
	for (i = 0; i < LDH_BUS_DEVICES; i++)
		if (ldh_bus_devices[i] == dev)
			ldh_bus_devices[i] = NULL;
}

int driver_register(struct device_driver *drv)
{
	int i;

	for (i = 0; i < LDH_BUS_DRIVERS && ldh_bus_drivers[i]; i++)
		;
	if (i == LDH_BUS_DRIVERS)
		return -ENOSPC;
	ldh_bus_drivers[i] = drv;
	for (i = 0; i < LDH_BUS_DEVICES; i++)
		if (ldh_bus_devices[i])
			ldh_bind(ldh_bus_devices[i], drv);
	return 0;
}

void driver_unregister(struct device_driver *drv)
{
	int i;

	for (i = 0; i < LDH_BUS_DEVICES; i++)
		if (ldh_bus_devices[i] && ldh_bus_devices[i]->driver == drv)
			ldh_unbind(ldh_bus_devices[i]);
	for (i = 0; i < LDH_BUS_DRIVERS; i++)
		if (ldh_bus_drivers[i] == drv)
			ldh_bus_drivers[i] = NULL;
}

int device_register(struct device *dev)
{
	device_initialize(dev);
	return device_add(dev);
}

void device_unregister(struct device *dev)
{
	device_del(dev);
	if (dev->release)
		dev->release(dev);
}

struct device *device_create(const struct class *cls, struct device *parent, u32 devt, void *drvdata, const char *fmt, ...)
{
	struct device *dev = kzalloc(sizeof(*dev), GFP_KERNEL);
	va_list ap;

	if (!dev)
		return ERR_PTR(-ENOMEM);
	device_initialize(dev);
	dev->class = cls;
	dev->parent = parent;
	dev->devt = devt;
	dev->driver_data = drvdata;
	va_start(ap, fmt);
	vsnprintf(dev->ldh_name, sizeof(dev->ldh_name), fmt, ap);
	va_end(ap);
	return dev;
}

void device_destroy(const struct class *cls, u32 devt)
{
	(void)cls;
	(void)devt;
}

struct platform_device *platform_device_register_simple(const char *name, int id, const void *res, unsigned int num)
{
	struct platform_device *pdev = kzalloc(sizeof(*pdev), GFP_KERNEL);

	(void)res;
	(void)num;
	if (!pdev)
		return ERR_PTR(-ENOMEM);
	pdev->name = name;
	pdev->id = id;
	device_initialize(&pdev->dev);
	if (id >= 0)
		snprintf(pdev->dev.ldh_name, sizeof(pdev->dev.ldh_name), "%s.%d", name, id);
	else
		snprintf(pdev->dev.ldh_name, sizeof(pdev->dev.ldh_name), "%s", name);
	return pdev;
}

void platform_device_unregister(struct platform_device *pdev)
{
	if (!IS_ERR_OR_NULL(pdev))
		kfree(pdev);
}

/* The storage host (22.12) has a real platform bus for the cells of rtsx_pci
 * (blk.c); the others register nothing on it. */
#ifndef LDH_STORAGE
int platform_driver_register(struct platform_driver *drv)
{
	(void)drv;
	return 0;
}

void platform_driver_unregister(struct platform_driver *drv)
{
	(void)drv;
}
#endif

// ---- rfkill: one switch per radio, never thrown by hardware ------------------------------

struct rfkill {
	const struct rfkill_ops *ops;
	void *data;
	bool sw, hw;
	enum rfkill_type type;
};

struct rfkill *rfkill_alloc(const char *name, struct device *parent, const enum rfkill_type type,
			    const struct rfkill_ops *ops, void *ops_data)
{
	struct rfkill *rf = kzalloc(sizeof(*rf), GFP_KERNEL);

	(void)name;
	(void)parent;
	if (!rf)
		return NULL;
	rf->ops = ops;
	rf->data = ops_data;
	rf->type = type;
	return rf;
}

int rfkill_register(struct rfkill *rfkill)
{
	return rfkill ? 0 : -EINVAL;
}

void rfkill_unregister(struct rfkill *rfkill)
{
	(void)rfkill;
}

void rfkill_destroy(struct rfkill *rfkill)
{
	kfree(rfkill);
}

bool rfkill_set_hw_state_reason(struct rfkill *rfkill, bool blocked, unsigned long reason)
{
	(void)reason;
	if (!rfkill)
		return blocked;
	rfkill->hw = blocked;
	return rfkill->hw || rfkill->sw;
}

bool rfkill_set_sw_state(struct rfkill *rfkill, bool blocked)
{
	if (!rfkill)
		return blocked;
	rfkill->sw = blocked;
	return rfkill->hw || rfkill->sw;
}

void rfkill_init_sw_state(struct rfkill *rfkill, bool blocked)
{
	if (rfkill)
		rfkill->sw = blocked;
}

void rfkill_set_states(struct rfkill *rfkill, bool sw, bool hw)
{
	if (rfkill) {
		rfkill->sw = sw;
		rfkill->hw = hw;
	}
}

bool rfkill_blocked(struct rfkill *rfkill)
{
	return rfkill && (rfkill->sw || rfkill->hw);
}

bool rfkill_soft_blocked(struct rfkill *rfkill)
{
	return rfkill && rfkill->sw;
}

// ---- Odds and ends --------------------------------------------------------------------------

int sg_nents(struct scatterlist *sg)
{
	int n;

	for (n = 0; sg; sg = sg_next(sg))
		n++;
	return n;
}

struct new_utsname *init_utsname(void)
{
	static struct new_utsname uts = {
		.sysname = "FossAi", .nodename = "fossai", .release = "6.12-ldhost",
		.version = "#1", .machine = "x86_64", .domainname = "(none)",
	};
	return &uts;
}

unsigned long *bitmap_zalloc(unsigned int nbits, gfp_t flags)
{
	return kcalloc(BITS_TO_LONGS(nbits), sizeof(unsigned long), flags);
}

char *kstrndup(const char *s, size_t max, gfp_t gfp)
{
	size_t len;
	char *buf;

	if (!s)
		return NULL;
	len = strnlen(s, max);
	buf = kmalloc(len + 1, gfp);
	if (buf) {
		memcpy(buf, s, len);
		buf[len] = 0;
	}
	return buf;
}

// sscanf: what the wireless stack asks of it - literal text, %d %u %x %n.
int sscanf(const char *buf, const char *fmt, ...)
{
	const char *start = buf;
	va_list ap;
	int got = 0;

	va_start(ap, fmt);
	while (*fmt) {
		if (*fmt != '%') {
			if (isspace(*fmt)) {
				while (isspace(*buf))
					buf++;
				fmt++;
				continue;
			}
			if (*buf != *fmt)
				break;
			buf++;
			fmt++;
			continue;
		}
		fmt++;
		if (*fmt == 'n') {
			*va_arg(ap, int *) = (int)(buf - start);
			fmt++;
			continue;
		}
		while (isspace(*buf))
			buf++;
		{
			int base = *fmt == 'x' ? 16 : 10;
			bool neg = false;
			unsigned long v = 0;
			const char *digits;

			if (*fmt == 'd' && *buf == '-') {
				neg = true;
				buf++;
			}
			digits = buf;
			for (;;) {
				int d;

				if (isdigit(*buf))
					d = *buf - '0';
				else if (base == 16 && isxdigit(*buf))
					d = _tolower(*buf) - 'a' + 10;
				else
					break;
				v = v * base + d;
				buf++;
			}
			if (buf == digits)
				break;
			if (*fmt == 'd')
				*va_arg(ap, int *) = neg ? -(int)v : (int)v;
			else
				*va_arg(ap, unsigned int *) = (unsigned int)v;
			got++;
			fmt++;
		}
	}
	va_end(ap);
	return got;
}

// ---- late_initcall ---------------------------------------------------------------------------

extern int (*const ldh_module_late_inits[])(void);
extern const int ldh_module_late_count;

// After every module_init: the second entries of modules (generated table,
// xtask/src/ldhost_c.rs). How many ran.
int ldh_modules_late_init(void)
{
	int i, ran = 0;

	for (i = 0; i < ldh_module_late_count; i++) {
		if (ldh_module_late_inits[i]) {
			int err = ldh_module_late_inits[i]();

			if (err)
				pr_info("ldhost: late init of module %d: %d\n", i, err);
			ran++;
		}
	}
	return ran;
}

// ---- Scatter-gather tables -------------------------------------------------------------------

int skb_to_sgvec(struct sk_buff *skb, struct scatterlist *sg, int offset, int len)
{
	struct skb_shared_info *sh = skb_shinfo(skb);
	int n = 0, head = (int)skb_headlen(skb), pos;
	unsigned int i;

	if (offset < head && len > 0) {
		int take = min(head - offset, len);

		sg_set_buf(&sg[n++], skb->data + offset, (unsigned int)take);
		offset += take;
		len -= take;
	}
	pos = head;
	for (i = 0; i < sh->nr_frags && len > 0; i++) {
		skb_frag_t *f = &sh->frags[i];
		int end = pos + (int)skb_frag_size(f);

		if (offset < end) {
			int take = min(end - offset, len);

			sg_set_buf(&sg[n++], (u8 *)skb_frag_address(f) + (offset - pos), (unsigned int)take);
			offset += take;
			len -= take;
		}
		pos = end;
	}
	if (n)
		sg_mark_end(&sg[n - 1]);
	return len ? -EMSGSIZE : n;
}

int dma_map_sgtable(struct device *dev, struct sg_table *sgt, int dir, unsigned long attrs)
{
	struct scatterlist *sg;
	unsigned int i;

	for_each_sg(sgt->sgl, sg, sgt->orig_nents, i) {
		sg->dma_address = dma_map_single_attrs(dev, sg->ldh_buf, sg->length, (enum dma_data_direction)dir, attrs);
		if (dma_mapping_error(dev, sg->dma_address))
			return -ENOMEM;
		sg->dma_length = sg->length;
	}
	sgt->nents = sgt->orig_nents;
	return 0;
}

void dma_unmap_sgtable(struct device *dev, struct sg_table *sgt, int dir, unsigned long attrs)
{
	struct scatterlist *sg;
	unsigned int i;

	for_each_sg(sgt->sgl, sg, sgt->nents, i)
		dma_unmap_single_attrs(dev, sg->dma_address, sg->dma_length, (enum dma_data_direction)dir, attrs);
}

// ---- More library (iwlwifi) --------------------------------------------------------------------

unsigned long find_last_bit(const unsigned long *addr, unsigned long size)
{
	unsigned long i = size;

	while (i-- > 0)
		if (addr[i / BITS_PER_LONG] & (1UL << (i % BITS_PER_LONG)))
			return i;
	return size;
}

void *bsearch(const void *key, const void *base, size_t num, size_t size, int (*cmp)(const void *key, const void *elt))
{
	const u8 *b = base;

	while (num > 0) {
		const void *pivot = b + (num >> 1) * size;
		int r = cmp(key, pivot);

		if (r == 0)
			return (void *)pivot;
		if (r > 0) {
			b = (const u8 *)pivot + size;
			num--;
		}
		num >>= 1;
	}
	return NULL;
}

struct net_device *alloc_netdev_dummy(int sizeof_priv)
{
	struct net_device *dev = alloc_netdev_mqs(sizeof_priv, "dummy#", 0, NULL, 1, 1);

	if (dev)
		dev->type = ARPHRD_NONE;
	return dev;
}

size_t sg_pcopy_from_buffer(struct scatterlist *sgl, unsigned int nents, const void *buf, size_t buflen, long skip)
{
	struct scatterlist *sg;
	unsigned int i;
	size_t done = 0;

	for_each_sg(sgl, sg, nents, i) {
		size_t n;

		if (skip >= sg->length) {
			skip -= sg->length;
			continue;
		}
		n = min_t(size_t, sg->length - skip, buflen - done);
		memcpy((u8 *)sg->ldh_buf + skip, (const u8 *)buf + done, n);
		done += n;
		skip = 0;
		if (done == buflen)
			break;
	}
	return done;
}

// ---- request_firmware_nowait ----------------------------------------------------------------

struct fw_request {
	struct work_struct work;
	char name[128];
	struct device *dev;
	void *context;
	void (*cont)(const struct firmware *fw, void *context);
};

static void fw_request_work(struct work_struct *work)
{
	struct fw_request *req = container_of(work, struct fw_request, work);
	const struct firmware *fw = NULL;

	if (request_firmware(&fw, req->name, req->dev))
		fw = NULL;
	req->cont(fw, req->context);
	kfree(req);
}

int ldh_request_firmware_nowait(const char *name, struct device *dev, void *context,
				void (*cont)(const struct firmware *fw, void *context))
{
	struct fw_request *req = kzalloc(sizeof(*req), GFP_KERNEL);

	if (!req)
		return -ENOMEM;
	strscpy(req->name, name, sizeof(req->name));
	req->dev = dev;
	req->context = context;
	req->cont = cont;
	INIT_WORK(&req->work, fw_request_work);
	schedule_work(&req->work);
	return 0;
}

/* No file of the layer can seek (21.12: Broadcom wl's osl_os_image_size()). */
loff_t generic_file_llseek(struct file *file, loff_t offset, int whence)
{
	(void)file;
	(void)offset;
	(void)whence;
	return -ESPIPE;
}
