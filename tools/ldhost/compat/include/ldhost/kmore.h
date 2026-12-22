/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: the kernel library the wireless stack (cfg80211, mac80211)
 * and its drivers need beyond a network card driver (13.12) - Kconfig of the
 * wireless build, RCU, red-black trees, IDR/IDA, hash tables and rhashtable,
 * jhash, EWMA averages, ctype, tracepoints (empty), debugfs/LED/rfkill/sysfs
 * stubs, scatterlists. kmore.c.
 *
 * RCU in the host: one thread, so a read-side section is nothing and a grace
 * period is "the current turn of ldh_poll is over": call_rcu() and
 * kfree_rcu() queue the callback, ldh_rcu_run() (called at the end of every
 * turn) runs them. synchronize_rcu() returns at once - nothing can be inside
 * a read-side section on another CPU.
 */
#ifndef LDHOST_KMORE_H
#define LDHOST_KMORE_H

#include <ldhost/types.h>
#include <ldhost/mm.h>
#include <ldhost/time.h>
#include <ldhost/device.h>

/* ---- Kconfig of the wireless build ------------------------------------------ */

#define CONFIG_WIRELESS 1
#define CONFIG_CFG80211 1
#define CONFIG_MAC80211 1
#define CONFIG_MAC80211_RC_MINSTREL 1
#define CONFIG_MAC80211_RC_DEFAULT_MINSTREL 1
#define CONFIG_MAC80211_RC_DEFAULT "minstrel_ht"
#define CONFIG_MAC80211_STA_HASH_MAX_SIZE 0
#define CONFIG_CFG80211_DEFAULT_PS 1
#define CONFIG_MAC80211_HWSIM 1
#define CONFIG_IWLWIFI 1
#define CONFIG_IWLMVM 1
/* iwldvm (21.12): the older Intel cards (100 ... 6235) - cfg/1000-6000.c, their
 * ids in pcie/drv.c and the DVM op mode; no LEDs, no debugfs. */
#define CONFIG_IWLDVM 1
#define CONFIG_RTW88_CORE 1
#define CONFIG_RTW88_PCI 1
#define CONFIG_RTW88_8822B 1
#define CONFIG_RTW88_8822BE 1
#define CONFIG_RTW88_8822C 1
#define CONFIG_RTW88_8822CE 1
#define CONFIG_RTW88_8821C 1
#define CONFIG_RTW88_8821CE 1
#define CONFIG_RTW88_8723X 1
#define CONFIG_RTW88_8723D 1
#define CONFIG_RTW88_8723DE 1
/* ath9k (20.12): PCI only, PCOEM (laptop chips); no debugfs, AHB, BT coex,
 * channel contexts, rfkill, DFS. */
#define CONFIG_ATH_COMMON 1
#define CONFIG_ATH9K_HW 1
#define CONFIG_ATH9K_COMMON 1
#define CONFIG_ATH9K 1
#define CONFIG_ATH9K_PCI 1
#define CONFIG_ATH9K_PCOEM 1
/* rtw89 (20.12): Realtek 802.11ax/be PCIe - 8851BE, 8852AE, 8852BE, 8852BTE,
 * 8852CE, 8922AE; no DEBUGMSG/DEBUGFS (no RTW89_DEBUG), no USB/SDIO; wow.c
 * only with CONFIG_PM (the host has no system sleep). */
#define CONFIG_RTW89 1
#define CONFIG_RTW89_CORE 1
#define CONFIG_RTW89_PCI 1
#define CONFIG_RTW89_8851B 1
#define CONFIG_RTW89_8851BE 1
#define CONFIG_RTW89_8852A 1
#define CONFIG_RTW89_8852AE 1
#define CONFIG_RTW89_8852B_COMMON 1
#define CONFIG_RTW89_8852B 1
#define CONFIG_RTW89_8852BE 1
#define CONFIG_RTW89_8852BT 1
#define CONFIG_RTW89_8852BTE 1
#define CONFIG_RTW89_8852C 1
#define CONFIG_RTW89_8852CE 1
#define CONFIG_RTW89_8922A 1
#define CONFIG_RTW89_8922AE 1
/* mt76 (20.12): MediaTek MT7921/MT7920/MT7922 (mt7921e) and MT7925 (mt7925e)
 * PCIe; no USB/SDIO, no testmode, no LEDs (MT76_LEDS), no WED (SoC offload of
 * the routers), no ACPI SAR tables (no CONFIG_ACPI in the host). */
#define CONFIG_MT76_CORE 1
#define CONFIG_MT76_CONNAC_LIB 1
#define CONFIG_MT792x_LIB 1
#define CONFIG_MT7921_COMMON 1
#define CONFIG_MT7921E 1
#define CONFIG_MT7925_COMMON 1
#define CONFIG_MT7925E 1
/* ath10k (21.12): Qualcomm Atheros 802.11ac PCIe - QCA988x, QCA6174,
 * QCA9377, QCA99x0/QCA9984/QCA9888; copy engine (CE) of the PCI bus only:
 * no AHB, SDIO, USB, SNOC/QMI, no debugfs, tracing, testmode, spectral,
 * thermal, LEDs, devcoredump, no WoWLAN (no CONFIG_PM). */
#define CONFIG_ATH10K 1
#define CONFIG_ATH10K_CE 1
#define CONFIG_ATH10K_PCI 1
/* rtlwifi (21.12): Realtek 802.11n/ac PCIe - RTL8192CE, RTL8192SE,
 * RTL8192DE, RTL8723AE, RTL8723BE, RTL8188EE, RTL8192EE, RTL8821AE/8812AE;
 * the PCI bus only (no rtl_usb: RTL8192CU/DU), no RTLWIFI_DEBUG. */
#define CONFIG_RTL_CARDS 1
#define CONFIG_RTLWIFI 1
#define CONFIG_RTLWIFI_PCI 1
#define CONFIG_RTLBTCOEXIST 1
#define CONFIG_RTL8192C_COMMON 1
#define CONFIG_RTL8192CE 1
#define CONFIG_RTL8192SE 1
#define CONFIG_RTL8192D_COMMON 1
#define CONFIG_RTL8192DE 1
#define CONFIG_RTL8723_COMMON 1
#define CONFIG_RTL8723AE 1
#define CONFIG_RTL8723BE 1
#define CONFIG_RTL8188EE 1
#define CONFIG_RTL8192EE 1
#define CONFIG_RTL8821AE 1

/* brcmfmac (21.12): Broadcom FullMAC PCIe - BCM4350, 4356, 4358, 4359, 4364,
 * 4365, 4366, 4371, 4377/4378/4387 (Apple), 43602. The PCIe bus with its
 * msgbuf protocol only (no SDIO/USB: no BCDC, fwsignal); the vendor parts
 * wcc/cyw/bca built in (fwvid.c without request_module); no BRCMDBG,
 * BRCM_TRACING, OF, DMI, ACPI. */
#define CONFIG_BRCMUTIL 1
#define CONFIG_BRCMFMAC 1
#define CONFIG_BRCMFMAC_PROTO_MSGBUF 1
#define CONFIG_BRCMFMAC_PCIE 1

/* brcmsmac (21.12): Broadcom 802.11n softmac (mac80211) PCIe - BCM4313,
 * BCM43224/43225 - on the Broadcom AMBA bus bcma: its PCI host and the PCIe
 * core drivers (no SoC host, flash, GPIO, MIPS, GMAC, PCI host mode); no
 * BRCMSMAC_LEDS, BRCMDBG, BRCM_TRACING. */
#define CONFIG_BCMA 1
#define CONFIG_BCMA_HOST_PCI 1
#define CONFIG_BCMA_DRIVER_PCI 1
#define CONFIG_BRCMSMAC 1

/* ---- RCU (types.h has the read side; the callbacks wait for the turn) --------- */

#undef call_rcu
#undef kfree_rcu
#undef rcu_barrier
void call_rcu(struct rcu_head *head, void (*func)(struct rcu_head *head));
void ldh_kfree_rcu(void *ptr);
/* Run the callbacks queued before this turn (sched.c, end of ldh_poll). */
void ldh_rcu_run(void);
#define kfree_rcu(ptr, ...) ldh_kfree_rcu(ptr)
#define kfree_rcu_mightsleep(ptr) ldh_kfree_rcu(ptr)
#define kvfree_rcu(ptr, ...) ldh_kfree_rcu(ptr)
#define rcu_barrier() ldh_rcu_run()
#define rcu_read_lock_held() 1
#define rcu_read_lock_bh_held() 1
#define rcu_read_lock_any_held() 1
#define synchronize_rcu_expedited() do { } while (0)
#define RCU_INITIALIZER(v) (v)
#define rcu_dereference_check(p, c) (p)
#define rcu_dereference_bh_check(p, c) (p)
#define rcu_dereference_raw_check(p) (p)
#define rcu_pointer_handoff(p) (p)
#define rcu_head_init(h) do { } while (0)
#define rcu_sleep_check() do { } while (0)
#define lockdep_is_held(l) 1
#define lockdep_assert(c) do { } while (0)
#define lockdep_assert_in_softirq() do { } while (0)
#define lockdep_assert_once(c) do { } while (0)
#define lock_is_held(l) 1

/* More of list.h. */
#ifndef list_for_each_entry_continue_reverse
#define list_for_each_entry_continue_reverse(pos, head, member) \
	for (pos = list_prev_entry(pos, member); !list_entry_is_head(pos, head, member); pos = list_prev_entry(pos, member))
#endif
#ifndef list_for_each_entry_from
#define list_for_each_entry_from(pos, head, member) \
	for (; !list_entry_is_head(pos, head, member); pos = list_next_entry(pos, member))
#endif
#ifndef list_for_each_entry_safe_reverse
#define list_for_each_entry_safe_reverse(pos, n, head, member) \
	for (pos = list_last_entry(head, typeof(*pos), member), n = list_prev_entry(pos, member); \
	     !list_entry_is_head(pos, head, member); pos = n, n = list_prev_entry(n, member))
#endif
#ifndef list_for_each_entry_safe_continue
#define list_for_each_entry_safe_continue(pos, n, head, member) \
	for (pos = list_next_entry(pos, member), n = list_next_entry(pos, member); \
	     !list_entry_is_head(pos, head, member); pos = n, n = list_next_entry(n, member))
#endif
#define list_for_each_prev(pos, head) for (pos = (head)->prev; pos != (head); pos = pos->prev)
#define list_last_entry_or_null(ptr, type, member) (!list_empty(ptr) ? list_last_entry(ptr, type, member) : NULL)
#define list_next_entry_circular(pos, head, member) \
	(list_is_last(&(pos)->member, head) ? list_first_entry(head, typeof(*(pos)), member) : list_next_entry(pos, member))
static inline void ldh_list_splice(const struct list_head *list, struct list_head *prev, struct list_head *next)
{ struct list_head *first = list->next, *last = list->prev; first->prev = prev; prev->next = first; last->next = next; next->prev = last; }
static inline void list_splice(const struct list_head *list, struct list_head *head)
{ if (!list_empty(list)) ldh_list_splice(list, head, head->next); }
static inline void list_splice_tail(struct list_head *list, struct list_head *head)
{ if (!list_empty(list)) ldh_list_splice(list, head->prev, head); }
static inline void list_replace(struct list_head *old, struct list_head *new)
{ new->next = old->next; new->next->prev = new; new->prev = old->prev; new->prev->next = new; }
static inline void list_replace_init(struct list_head *old, struct list_head *new) { list_replace(old, new); INIT_LIST_HEAD(old); }
static inline void list_rotate_left(struct list_head *head) { if (!list_empty(head)) list_move_tail(head->next, head); }
static inline void __list_del_entry(struct list_head *e) { __list_del(e->prev, e->next); }
static inline void list_del_init_careful(struct list_head *e) { list_del_init(e); }
static inline int list_empty_careful(const struct list_head *head) { return list_empty(head); }
static inline void list_bulk_move_tail(struct list_head *head, struct list_head *first, struct list_head *last)
{ first->prev->next = last->next; last->next->prev = first->prev; head->prev->next = first; first->prev = head->prev; last->next = head; head->prev = last; }
static inline void __hlist_del(struct hlist_node *n)
{ struct hlist_node *next = n->next; struct hlist_node **pprev = n->pprev; *pprev = next; if (next) next->pprev = pprev; }
#define hlist_for_each(pos, head) for (pos = (head)->first; pos; pos = pos->next)
#define hlist_for_each_safe(pos, n, head) for (pos = (head)->first; pos && ({ n = pos->next; 1; }); pos = n)

/* rculist: the plain list operations (one thread); a deleted entry keeps its
 * pointers, so a walk that stands on it goes on (as in Linux). */
#undef list_add_rcu
#undef list_add_tail_rcu
#undef list_del_rcu
#define list_add_rcu(n, h) list_add(n, h)
#define list_add_tail_rcu(n, h) list_add_tail(n, h)
#define list_del_rcu(e) __list_del_entry(e)
#define list_replace_rcu(o, n) list_replace(o, n)
#define list_first_or_null_rcu(h, t, m) list_first_entry_or_null(h, t, m)
#define list_next_or_null_rcu(h, p, t, m) ({ struct list_head *__n = (p)->next; __n == (h) ? NULL : list_entry(__n, t, m); })
#define list_entry_rcu(p, t, m) list_entry(p, t, m)
#define list_first_entry_rcu(h, t, m) list_first_entry(h, t, m)
#define list_for_each_entry_continue_rcu(pos, head, member) list_for_each_entry_continue(pos, head, member)
#define list_for_each_entry_from_rcu(pos, head, member) list_for_each_entry_from(pos, head, member)
#define list_for_each_entry_srcu(pos, head, member, c) list_for_each_entry(pos, head, member)
#define list_tail_rcu(h) ((h)->prev)
#define hlist_add_head_rcu(n, h) hlist_add_head(n, h)
#define hlist_del_rcu(n) __hlist_del(n)
#define hlist_del_init_rcu(n) hlist_del_init(n)
#define hlist_for_each_entry_rcu(pos, head, member, ...) hlist_for_each_entry(pos, head, member)
#define hlist_for_each_entry_rcu_bh(pos, head, member) hlist_for_each_entry(pos, head, member)
#define hlist_first_rcu(h) ((h)->first)
#define hlist_next_rcu(n) ((n)->next)

/* SRCU, seqcount: the same reasoning. */
struct srcu_struct { int unused; };
#define init_srcu_struct(s) 0
#define cleanup_srcu_struct(s) do { } while (0)
#define srcu_read_lock(s) 0
#define srcu_read_unlock(s, i) do { (void)(i); } while (0)
#define synchronize_srcu(s) do { } while (0)
#define srcu_dereference(p, s) READ_ONCE(p)
#define seqlock_init(s) do { (s)->sequence = 0; } while (0)
#define read_seqbegin(s) ((s)->sequence)
#define read_seqretry(s, v) ((void)(v), 0)
#define write_seqlock_bh(s) do { (s)->sequence++; } while (0)
#define write_sequnlock_bh(s) do { (s)->sequence++; } while (0)
#define write_seqlock(s) write_seqlock_bh(s)
#define write_sequnlock(s) write_sequnlock_bh(s)

/* ---- Per-CPU data: one CPU --------------------------------------------------- */

#define alloc_percpu(type) ((type *)kzalloc(sizeof(type), GFP_KERNEL))
#define alloc_percpu_gfp(type, gfp) ((type *)kzalloc(sizeof(type), gfp))
#define __alloc_percpu(size, align) kzalloc(size, GFP_KERNEL)
#define __alloc_percpu_gfp(size, align, gfp) kzalloc(size, gfp)
#define free_percpu(p) kfree(p)
#define per_cpu_ptr(p, cpu) (p)
#define this_cpu_ptr(p) (p)
#define raw_cpu_ptr(p) (p)
#define get_cpu_ptr(p) (p)
#define put_cpu_ptr(p) do { } while (0)
#define this_cpu_inc(x) ((x)++)
#define this_cpu_dec(x) ((x)--)
#define this_cpu_add(x, v) ((x) += (v))
#define this_cpu_read(x) (x)
#define this_cpu_write(x, v) ((x) = (v))
#define __this_cpu_inc(x) ((x)++)
#define __this_cpu_add(x, v) ((x) += (v))
#define DEFINE_PER_CPU(type, name) type name
#define DECLARE_PER_CPU(type, name) extern type name
#define per_cpu(var, cpu) (var)
#define FIELD_PREP_CONST(mask, val) ((((typeof(mask))(val)) << __bf_shf(mask)) & (mask))
#ifndef u8_encode_bits
#define u8_encode_bits(v, field) ((u8)FIELD_PREP(field, v))
#endif
#ifndef le64_encode_bits
#define le64_encode_bits(v, field) cpu_to_le64(FIELD_PREP(field, v))
#define le64_get_bits(v, field) FIELD_GET(field, le64_to_cpu(v))
#define u64_get_bits(v, field) FIELD_GET(field, v)
#define u64_encode_bits(v, field) FIELD_PREP(field, v)
#endif
#ifndef typecheck
#define typecheck(type, x) ({ type __dummy; typeof(x) __dummy2; (void)(&__dummy == &__dummy2); 1; })
#endif

/* ---- Static keys: plain counters --------------------------------------------- */

struct static_key { atomic_t enabled; };
struct static_key_false { struct static_key key; };
struct static_key_true { struct static_key key; };
#define DEFINE_STATIC_KEY_FALSE(n) struct static_key_false n = { { ATOMIC_INIT(0) } }
#define DEFINE_STATIC_KEY_TRUE(n) struct static_key_true n = { { ATOMIC_INIT(1) } }
#define DECLARE_STATIC_KEY_FALSE(n) extern struct static_key_false n
#define DECLARE_STATIC_KEY_TRUE(n) extern struct static_key_true n
#define static_branch_unlikely(k) (atomic_read(&(k)->key.enabled) > 0)
#define static_branch_likely(k) (atomic_read(&(k)->key.enabled) > 0)
#define static_branch_inc(k) atomic_inc(&(k)->key.enabled)
#define static_branch_dec(k) atomic_dec(&(k)->key.enabled)
#define static_branch_enable(k) atomic_set(&(k)->key.enabled, 1)
#define static_branch_disable(k) atomic_set(&(k)->key.enabled, 0)
#define static_key_enabled(k) (atomic_read(&(k)->key.enabled) > 0)

/* ---- Red-black tree: kept as a plain binary search tree ----------------------
 * The interface and its contract (in-order traversal, rb_link_node + insert,
 * erase) are those of Linux; balancing is not done - the trees of the
 * wireless stack hold tens of entries (BSSes). kmore.c. */

struct rb_node { unsigned long __rb_parent_color; struct rb_node *rb_right; struct rb_node *rb_left; } __aligned(sizeof(long));
struct rb_root { struct rb_node *rb_node; };
struct rb_root_cached { struct rb_root rb_root; struct rb_node *rb_leftmost; };
#define RB_ROOT (struct rb_root) { NULL }
#define RB_ROOT_CACHED (struct rb_root_cached) { { NULL }, NULL }
#define rb_parent(r) ((struct rb_node *)((r)->__rb_parent_color & ~3UL))
#define rb_entry(ptr, type, member) container_of(ptr, type, member)
#define rb_entry_safe(ptr, type, member) ({ typeof(ptr) ____ptr = (ptr); ____ptr ? rb_entry(____ptr, type, member) : NULL; })
#define RB_EMPTY_ROOT(root) (READ_ONCE((root)->rb_node) == NULL)
#define RB_EMPTY_NODE(node) ((node)->__rb_parent_color == (unsigned long)(node))
#define RB_CLEAR_NODE(node) ((node)->__rb_parent_color = (unsigned long)(node))
static inline void rb_link_node(struct rb_node *node, struct rb_node *parent, struct rb_node **rb_link)
{ node->__rb_parent_color = (unsigned long)parent; node->rb_left = node->rb_right = NULL; *rb_link = node; }
#define rb_link_node_rcu rb_link_node
static inline void rb_insert_color(struct rb_node *node, struct rb_root *root) { (void)node; (void)root; }
void rb_erase(struct rb_node *node, struct rb_root *root);
struct rb_node *rb_next(const struct rb_node *node);
struct rb_node *rb_prev(const struct rb_node *node);
struct rb_node *rb_first(const struct rb_root *root);
struct rb_node *rb_last(const struct rb_root *root);
void rb_replace_node(struct rb_node *victim, struct rb_node *new, struct rb_root *root);
#define rb_first_cached(root) rb_first(&(root)->rb_root)
#define rbtree_postorder_for_each_entry_safe(pos, n, root, field) \
	for (pos = rb_entry_safe(rb_first(root), typeof(*pos), field), \
	     n = pos ? rb_entry_safe(rb_next(&pos->field), typeof(*pos), field) : NULL; \
	     pos; pos = n, n = pos ? rb_entry_safe(rb_next(&pos->field), typeof(*pos), field) : NULL)

/* ---- IDR / IDA: a small array (kmore.c) --------------------------------------- */

struct idr { void **ldh_slots; int ldh_size; int ldh_base; int ldh_next; };
#define IDR_INIT(n) { NULL, 0, 0, 0 }
#define DEFINE_IDR(n) struct idr n = IDR_INIT(n)
static inline void idr_init(struct idr *idr) { idr->ldh_slots = NULL; idr->ldh_size = 0; idr->ldh_base = 0; idr->ldh_next = 0; }
#define idr_init_base(idr, base) do { idr_init(idr); (idr)->ldh_base = (base); } while (0)
int idr_alloc(struct idr *idr, void *ptr, int start, int end, gfp_t gfp);
int idr_alloc_cyclic(struct idr *idr, void *ptr, int start, int end, gfp_t gfp);
void *idr_find(const struct idr *idr, unsigned long id);
void *idr_remove(struct idr *idr, unsigned long id);
void *idr_replace(struct idr *idr, void *ptr, unsigned long id);
void idr_destroy(struct idr *idr);
void *idr_get_next(const struct idr *idr, int *nextid);
int idr_for_each(const struct idr *idr, int (*fn)(int id, void *p, void *data), void *data);
#define idr_is_empty(idr) ({ int __i = 0; idr_get_next(idr, &__i) == NULL; })
#define idr_preload(gfp) do { } while (0)
#define idr_preload_end() do { } while (0)
#define idr_for_each_entry(idr, entry, id) \
	for (id = 0; ((entry) = idr_get_next(idr, &(id))) != NULL; id += 1U)
struct ida { struct idr ldh_idr; };
#define DEFINE_IDA(n) struct ida n = { IDR_INIT(n) }
#define ida_init(ida) idr_init(&(ida)->ldh_idr)
#define ida_destroy(ida) idr_destroy(&(ida)->ldh_idr)
#define ida_alloc(ida, gfp) idr_alloc(&(ida)->ldh_idr, (void *)1, 0, 0, gfp)
#define ida_alloc_min(ida, min, gfp) idr_alloc(&(ida)->ldh_idr, (void *)1, min, 0, gfp)
#define ida_alloc_max(ida, max, gfp) idr_alloc(&(ida)->ldh_idr, (void *)1, 0, (max) + 1, gfp)
#define ida_alloc_range(ida, min, max, gfp) idr_alloc(&(ida)->ldh_idr, (void *)1, min, (max) + 1, gfp)
#define ida_free(ida, id) ((void)idr_remove(&(ida)->ldh_idr, id))
#define ida_simple_get(ida, s, e, gfp) idr_alloc(&(ida)->ldh_idr, (void *)1, s, e, gfp)
#define ida_simple_remove(ida, id) ida_free(ida, id)

/* ---- jhash, hash.h, hashtable.h ------------------------------------------------- */

u32 jhash(const void *key, u32 length, u32 initval);
u32 jhash2(const u32 *k, u32 length, u32 initval);
u32 jhash_3words(u32 a, u32 b, u32 c, u32 initval);
#define jhash_2words(a, b, iv) jhash_3words(a, b, 0, iv)
#define jhash_1word(a, iv) jhash_3words(a, 0, 0, iv)
#define GOLDEN_RATIO_32 0x61C88647
#define GOLDEN_RATIO_64 0x61C8864680B583EBull
static inline u32 hash_32(u32 val, unsigned int bits) { return (val * GOLDEN_RATIO_32) >> (32 - bits); }
static inline u32 hash_64(u64 val, unsigned int bits) { return (u32)((val * GOLDEN_RATIO_64) >> (64 - bits)); }
#define hash_long(v, b) hash_64(v, b)
#define hash_ptr(p, b) hash_64((unsigned long)(p), b)
#define DEFINE_HASHTABLE(name, bits) struct hlist_head name[1 << (bits)] = { }
#define DECLARE_HASHTABLE(name, bits) struct hlist_head name[1 << (bits)]
#define HASH_SIZE(name) (ARRAY_SIZE(name))
#define HASH_BITS(name) ilog2(HASH_SIZE(name))
#define hash_min(val, bits) (sizeof(val) <= 4 ? hash_32(val, bits) : hash_long(val, bits))
#define hash_init(ht) do { unsigned int __i; for (__i = 0; __i < HASH_SIZE(ht); __i++) INIT_HLIST_HEAD(&(ht)[__i]); } while (0)
#define hash_add(ht, node, key) hlist_add_head(node, &ht[hash_min(key, HASH_BITS(ht))])
#define hash_add_rcu hash_add
#define hash_del(node) hlist_del_init(node)
#define hash_del_rcu hash_del
#define hash_hashed(node) (!hlist_unhashed(node))
#define hash_for_each_possible(name, obj, member, key) \
	hlist_for_each_entry(obj, &name[hash_min(key, HASH_BITS(name))], member)
#define hash_for_each_possible_rcu hash_for_each_possible
#define hash_for_each(name, bkt, obj, member) \
	for ((bkt) = 0, obj = NULL; obj == NULL && (bkt) < HASH_SIZE(name); (bkt)++) \
		hlist_for_each_entry(obj, &name[bkt], member)
#define hash_for_each_safe(name, bkt, tmp, obj, member) \
	for ((bkt) = 0, obj = NULL; obj == NULL && (bkt) < HASH_SIZE(name); (bkt)++) \
		hlist_for_each_entry_safe(obj, tmp, &name[bkt], member)

/* ---- rhashtable: a chained table that grows (kmore.c) ------------------------ */

struct rhash_head { struct rhash_head *next; };
struct rhlist_head { struct rhash_head rhead; struct rhlist_head *next; };
struct rhashtable_compare_arg { struct rhashtable *ht; const void *key; };
typedef u32 (*rht_hashfn_t)(const void *data, u32 len, u32 seed);
typedef u32 (*rht_obj_hashfn_t)(const void *data, u32 len, u32 seed);
typedef int (*rht_obj_cmpfn_t)(struct rhashtable_compare_arg *arg, const void *obj);
struct rhashtable_params {
	u16 nelem_hint;
	u16 key_len;
	u16 key_offset;
	u16 head_offset;
	unsigned int max_size;
	u16 min_size;
	bool automatic_shrinking;
	rht_hashfn_t hashfn;
	rht_obj_hashfn_t obj_hashfn;
	rht_obj_cmpfn_t obj_cmpfn;
};
struct rhashtable {
	struct rhash_head **ldh_buckets;
	unsigned int ldh_size;
	unsigned int key_len;
	struct rhashtable_params p;
	bool rhlist;
	atomic_t nelems;
};
struct rhltable { struct rhashtable ht; };
struct rhashtable_iter {
	struct rhashtable *ht;
	struct rhash_head *p;
	struct rhlist_head *list;
	unsigned int slot;
	unsigned int skip;
	bool end_of_table;
};
int rhashtable_init(struct rhashtable *ht, const struct rhashtable_params *params);
int rhltable_init(struct rhltable *hlt, const struct rhashtable_params *params);
void rhashtable_free_and_destroy(struct rhashtable *ht, void (*free_fn)(void *ptr, void *arg), void *arg);
void rhashtable_destroy(struct rhashtable *ht);
#define rhltable_destroy(hlt) rhashtable_destroy(&(hlt)->ht)
#define rhltable_free_and_destroy(hlt, fn, arg) rhashtable_free_and_destroy(&(hlt)->ht, fn, arg)
/* The object whose key equals `key`, or NULL; for an rhltable - the first
 * rhlist_head of the key (as rhltable_lookup). */
void *ldh_rht_lookup(struct rhashtable *ht, const void *key, const struct rhashtable_params *p);
/* 0, -EEXIST (with *old the object of the same key, when `old` is given),
 * -ENOMEM. */
int ldh_rht_insert(struct rhashtable *ht, struct rhash_head *obj, const struct rhashtable_params *p, void **old, bool unique);
int ldh_rht_remove(struct rhashtable *ht, struct rhash_head *obj, const struct rhashtable_params *p);
int ldh_rhl_insert(struct rhltable *hlt, struct rhlist_head *list, const struct rhashtable_params *p);
int ldh_rhl_remove(struct rhltable *hlt, struct rhlist_head *list, const struct rhashtable_params *p);
int ldh_rht_replace(struct rhashtable *ht, struct rhash_head *old, struct rhash_head *new, const struct rhashtable_params *p);
#define rhashtable_lookup(ht, key, params) ({ const struct rhashtable_params __p = (params); ldh_rht_lookup(ht, key, &__p); })
#define rhashtable_lookup_fast rhashtable_lookup
#define rhltable_lookup(hlt, key, params) \
	({ const struct rhashtable_params __p = (params); (struct rhlist_head *)ldh_rht_lookup(&(hlt)->ht, key, &__p); })
#define rhashtable_insert_fast(ht, obj, params) \
	({ const struct rhashtable_params __p = (params); ldh_rht_insert(ht, obj, &__p, NULL, false); })
#define rhashtable_lookup_insert_fast(ht, obj, params) \
	({ const struct rhashtable_params __p = (params); ldh_rht_insert(ht, obj, &__p, NULL, true); })
#define rhashtable_lookup_get_insert_fast(ht, obj, params) \
	({ const struct rhashtable_params __p = (params); void *__old = NULL; \
	   int __r = ldh_rht_insert(ht, obj, &__p, &__old, true); __r == -EEXIST ? __old : (__r ? ERR_PTR(__r) : NULL); })
#define rhashtable_remove_fast(ht, obj, params) \
	({ const struct rhashtable_params __p = (params); ldh_rht_remove(ht, obj, &__p); })
#define rhashtable_replace_fast(ht, old, new, params) \
	({ const struct rhashtable_params __p = (params); ldh_rht_replace(ht, old, new, &__p); })
#define rhltable_insert(hlt, list, params) \
	({ const struct rhashtable_params __p = (params); ldh_rhl_insert(hlt, list, &__p); })
#define rhltable_remove(hlt, list, params) \
	({ const struct rhashtable_params __p = (params); ldh_rhl_remove(hlt, list, &__p); })
#define rht_obj(ht, he) ((void *)(he) - (ht)->p.head_offset)
#define rhl_for_each_rcu(pos, list) for (pos = list; pos; pos = rcu_dereference_raw(pos->next))
#define rhl_for_each_entry_rcu(tpos, pos, list, member) \
	for (pos = list; pos && rht_entry(tpos, pos, member); pos = rcu_dereference_raw(pos->next))
#define rht_entry(tpos, pos, member) ({ tpos = container_of(pos, typeof(*tpos), member); 1; })
void rhashtable_walk_enter(struct rhashtable *ht, struct rhashtable_iter *iter);
void rhashtable_walk_exit(struct rhashtable_iter *iter);
int rhashtable_walk_start_check(struct rhashtable_iter *iter);
#define rhashtable_walk_start(iter) ((void)rhashtable_walk_start_check(iter))
void *rhashtable_walk_next(struct rhashtable_iter *iter);
#define rhashtable_walk_stop(iter) do { } while (0)
#define rhashtable_walk_peek(iter) NULL

/* ---- EWMA averages (linux/average.h): the same contract ------------------------ */

#define DECLARE_EWMA(name, _precision, _weight_rcp)					\
	struct ewma_##name { unsigned long internal; };					\
	static inline void ewma_##name##_init(struct ewma_##name *e) { e->internal = 0; } \
	static inline unsigned long ewma_##name##_read(struct ewma_##name *e)		\
	{ return e->internal >> (_precision); }						\
	static inline void ewma_##name##_add(struct ewma_##name *e, unsigned long val)	\
	{										\
		unsigned long internal = READ_ONCE(e->internal);			\
		unsigned long weight_rcp = ilog2(_weight_rcp);				\
		unsigned long precision = _precision;					\
		WRITE_ONCE(e->internal, internal ?					\
			(((internal << weight_rcp) - internal) + (val << precision)) >> weight_rcp : \
			(val << precision));						\
	}

/* ---- ctype, gcd, units ------------------------------------------------------------ */

#define isdigit(c) ((c) >= '0' && (c) <= '9')
#define isxdigit(c) (isdigit(c) || ((c) >= 'a' && (c) <= 'f') || ((c) >= 'A' && (c) <= 'F'))
#define isupper(c) ((c) >= 'A' && (c) <= 'Z')
#define islower(c) ((c) >= 'a' && (c) <= 'z')
#define isalpha(c) (isupper(c) || islower(c))
#define isalnum(c) (isalpha(c) || isdigit(c))
#define isspace(c) ((c) == ' ' || ((c) >= '\t' && (c) <= '\r'))
#define isprint(c) ((unsigned char)(c) >= 0x20 && (unsigned char)(c) < 0x7f)
#define ispunct(c) (isprint(c) && !isalnum(c) && (c) != ' ')
#define toupper(c) ({ int __c = (c); islower(__c) ? __c - 'a' + 'A' : __c; })
#define tolower(c) ({ int __c = (c); isupper(__c) ? __c - 'A' + 'a' : __c; })
#define _tolower(c) ((c) | 0x20)
static inline unsigned long gcd(unsigned long a, unsigned long b)
{ while (b) { unsigned long t = a % b; a = b; b = t; } return a; }
#define KHZ_PER_MHZ 1000UL
#define MHZ_PER_GHZ 1000UL
#define KHZ_PER_GHZ 1000000UL
#define HZ_PER_KHZ 1000UL
#define HZ_PER_MHZ 1000000UL
#define MILLIWATT_PER_WATT 1000UL
#define MICROWATT_PER_MILLIWATT 1000UL

/* ---- Speculation, sanitizers, coverage, lockdep: nothing ------------------------ */

#define array_index_nospec(index, size) (index)
#define kcov_remote_start_common(id) do { } while (0)
#define kcov_remote_stop() do { } while (0)
#define kcov_common_handle() 0
#define lockdep_register_key(k) do { } while (0)
#define lockdep_unregister_key(k) do { } while (0)
#define lock_map_acquire(m) do { } while (0)
#define lock_map_release(m) do { } while (0)
struct lockdep_map { int unused; };
#define STATIC_LOCKDEP_MAP_INIT(n, k) { 0 }
#define lockdep_init_map(m, n, k, s) do { } while (0)
#define VISIBLE_IF_KUNIT static
#define EXPORT_SYMBOL_IF_KUNIT(s) __ldh_eat_semicolon
#define kunit_get_current_test() NULL
#define fips_enabled 0

/* ---- Tracepoints: empty functions --------------------------------------------- */

#ifndef TRACE_EVENT
#define TP_PROTO(args...) args
#define TP_ARGS(args...) args
#define TP_CONDITION(args...) args
#define PARAMS(args...) args
#define TRACE_EVENT(name, proto, args, tstruct, assign, print) \
	static inline void trace_##name(proto) { } \
	static inline bool trace_##name##_enabled(void) { return false; }
#define TRACE_EVENT_CONDITION(name, proto, args, cond, tstruct, assign, print) TRACE_EVENT(name, PARAMS(proto), , , , )
#define TRACE_EVENT_FN(name, proto, args, tstruct, assign, print, reg, unreg) TRACE_EVENT(name, PARAMS(proto), , , , )
#define DECLARE_EVENT_CLASS(name, proto, args, tstruct, assign, print)
#define DEFINE_EVENT(template, name, proto, args) TRACE_EVENT(name, PARAMS(proto), , , , )
#define DEFINE_EVENT_PRINT(template, name, proto, args, print) TRACE_EVENT(name, PARAMS(proto), , , , )
#define DEFINE_EVENT_CONDITION(template, name, proto, args, cond) TRACE_EVENT(name, PARAMS(proto), , , , )
#define DECLARE_TRACE(name, proto, args) TRACE_EVENT(name, PARAMS(proto), , , , )
#endif

/* ---- debugfs, sysfs, kobject, seq_file, proc: nothing is shown ----------------- */

struct dentry { int unused; };
typedef unsigned int __poll_t;
typedef struct { u32 val; } kuid_t;
typedef struct { u32 val; } kgid_t;
typedef long long loff_t;
struct inode { void *i_private; };
struct file { void *private_data; struct inode *f_inode; loff_t f_pos; };
struct poll_table_struct;
struct file_operations {
	struct module *owner;
	loff_t (*llseek)(struct file *, loff_t, int);
	ssize_t (*read)(struct file *, char __user *, size_t, loff_t *);
	ssize_t (*write)(struct file *, const char __user *, size_t, loff_t *);
	int (*open)(struct inode *, struct file *);
	int (*release)(struct inode *, struct file *);
	__poll_t (*poll)(struct file *, struct poll_table_struct *);
	long (*unlocked_ioctl)(struct file *, unsigned int, unsigned long);
};
struct debugfs_cancellation { struct list_head list; void (*cancel)(struct dentry *, void *); void *cancel_data; };
#define debugfs_create_dir(name, parent) ((struct dentry *)ERR_PTR(-ENODEV))
#define debugfs_create_file(name, mode, parent, data, fops) ((struct dentry *)ERR_PTR(-ENODEV))
#define debugfs_create_file_unsafe debugfs_create_file
#define debugfs_create_symlink(name, parent, target) ((struct dentry *)ERR_PTR(-ENODEV))
#define debugfs_create_u8(n, m, p, v) do { } while (0)
#define debugfs_create_u16(n, m, p, v) do { } while (0)
#define debugfs_create_u32(n, m, p, v) do { } while (0)
#define debugfs_create_u64(n, m, p, v) do { } while (0)
#define debugfs_create_x8(n, m, p, v) do { } while (0)
#define debugfs_create_x16(n, m, p, v) do { } while (0)
#define debugfs_create_x32(n, m, p, v) do { } while (0)
#define debugfs_create_x64(n, m, p, v) do { } while (0)
#define debugfs_create_ulong(n, m, p, v) do { } while (0)
#define debugfs_create_xul(n, m, p, v) do { } while (0)
#define debugfs_create_bool(n, m, p, v) do { } while (0)
#define debugfs_create_atomic_t(n, m, p, v) do { } while (0)
#define debugfs_create_blob(n, m, p, v) ((struct dentry *)ERR_PTR(-ENODEV))
#define debugfs_create_devm_seqfile(d, n, p, f) do { } while (0)
#define debugfs_remove(d) do { (void)(d); } while (0)
#define debugfs_remove_recursive(d) do { (void)(d); } while (0)
#define debugfs_lookup_and_remove(n, p) do { } while (0)
#define debugfs_rename(a, b, c, d) ((void)(b), 0)
#define debugfs_initialized() false
#define debugfs_enter_cancellation(f, c) do { } while (0)
#define debugfs_leave_cancellation(f, c) do { } while (0)
#define debugfs_file_get(d) 0
#define debugfs_file_put(d) do { } while (0)
#define DEFINE_DEBUGFS_ATTRIBUTE(fops, get, set, fmt) static const struct file_operations fops = { 0 }
#define DEFINE_SIMPLE_ATTRIBUTE DEFINE_DEBUGFS_ATTRIBUTE
#define DEFINE_SHOW_ATTRIBUTE(n) static const struct file_operations n##_fops = { 0 }
#define simple_open NULL
#define simple_read_from_buffer(to, count, ppos, from, avail) ((ssize_t)0)
#define simple_write_to_buffer(to, avail, ppos, from, count) ((ssize_t)-EINVAL)
#define default_llseek NULL
#define noop_llseek NULL
loff_t generic_file_llseek(struct file *file, loff_t offset, int whence);
#define no_llseek NULL
#define file_inode(f) ((f)->f_inode)
struct seq_file { void *private; };
struct seq_operations {
	void *(*start)(struct seq_file *m, loff_t *pos);
	void (*stop)(struct seq_file *m, void *v);
	void *(*next)(struct seq_file *m, void *v, loff_t *pos);
	int (*show)(struct seq_file *m, void *v);
};
#define seq_printf(m, fmt, ...) do { (void)(m); } while (0)
#define seq_puts(m, s) do { (void)(m); } while (0)
#define seq_putc(m, c) do { (void)(m); } while (0)
#define seq_write(m, d, l) 0
#define single_open(f, show, d) 0
#define single_release NULL
#define seq_read NULL
#define seq_lseek NULL
#define kobject_uevent(k, a) 0
#define kobject_uevent_env(k, a, e) 0
#define KOBJ_ADD 0
#define KOBJ_REMOVE 1
#define KOBJ_CHANGE 2
#define KOBJ_ONLINE 5
#define KOBJ_OFFLINE 6
#define sysfs_create_link(k, t, n) 0
#define sysfs_remove_link(k, n) do { } while (0)
#define sysfs_emit(buf, fmt, ...) snprintf(buf, PAGE_SIZE, fmt, ##__VA_ARGS__)
#define sysfs_emit_at(buf, at, fmt, ...) snprintf((buf) + (at), PAGE_SIZE - (at), fmt, ##__VA_ARGS__)
#define DEVICE_ATTR_WO(n) struct device_attribute dev_attr_##n = { .attr = { .name = #n, .mode = 0200 } }
#define __ATTR_RO(n) { .attr = { .name = #n, .mode = 0444 } }

/* ---- Device classes, platform devices: names only ---------------------------- */

struct class {
	const char *name;
	const struct attribute_group **dev_groups;
	void (*dev_release)(struct device *dev);
	int (*dev_uevent)(const struct device *dev, struct kobj_uevent_env *env);
	const struct dev_pm_ops *pm;
	const void *(*namespace)(const struct device *dev);
	void (*get_ownership)(const struct device *dev, kuid_t *uid, kgid_t *gid);
	const struct kobj_ns_type_operations *ns_type;
	/* 22.12 (mmc_host_class): the machine never goes down under the host. */
	int (*shutdown_pre)(struct device *dev);
};
struct kobj_uevent_env { char buf[256]; int buflen; };
#define add_uevent_var(env, fmt, ...) 0
int class_register(const struct class *cls);
void class_unregister(const struct class *cls);
struct class *class_create(const char *name);
void class_destroy(const struct class *cls);
int device_add(struct device *dev);
int bus_register(const struct bus_type *bus);
void bus_unregister(const struct bus_type *bus);
int driver_register(struct device_driver *drv);
void driver_unregister(struct device_driver *drv);
void device_del(struct device *dev);
int device_register(struct device *dev);
void device_unregister(struct device *dev);
struct device *device_create(const struct class *cls, struct device *parent, u32 devt, void *drvdata, const char *fmt, ...);
void device_destroy(const struct class *cls, u32 devt);
#define device_rename(dev, name) (dev_set_name(dev, "%s", name), 0)
#define device_enable_async_suspend(dev) do { } while (0)
#define device_is_registered(dev) true
#define device_bind_driver(dev) 0
#define device_release_driver(dev) do { } while (0)
#define device_find_child(dev, data, match) NULL
#define dev_pm_set_driver_flags(dev, f) do { } while (0)
#define MKDEV(ma, mi) (((ma) << 20) | (mi))
struct mfd_cell;
struct platform_device {
	const char *name;
	int id;
	struct device dev;
	/* 22.12: the cell of a multi-function device (mfd_add_devices, blk.c). */
	const struct mfd_cell *mfd_cell;
};
struct platform_device_id { char name[20]; unsigned long driver_data; };
struct platform_driver {
	int (*probe)(struct platform_device *);
	int (*remove)(struct platform_device *);
	void (*remove_new)(struct platform_device *);
	struct device_driver driver;
	const struct platform_device_id *id_table;
};
#define to_platform_device(x) container_of((x), struct platform_device, dev)
struct platform_device *platform_device_register_simple(const char *name, int id, const void *res, unsigned int num);
void platform_device_unregister(struct platform_device *pdev);
int platform_driver_register(struct platform_driver *drv);
void platform_driver_unregister(struct platform_driver *drv);
#define platform_get_drvdata(p) dev_get_drvdata(&(p)->dev)
#define platform_set_drvdata(p, d) dev_set_drvdata(&(p)->dev, d)
#define PLATFORM_DEVID_NONE (-1)
#define PLATFORM_DEVID_AUTO (-2)

/* ---- Device tree: none -------------------------------------------------------------- */

#define of_find_property(np, name, lenp) NULL
#define of_property_read_u32(np, name, v) (-EINVAL)
#define of_property_read_bool(np, name) false
#define of_get_property(np, name, lenp) NULL
#define of_device_is_available(np) false
#define of_node_put(np) do { } while (0)
#define of_get_child_by_name(np, n) NULL
#define of_get_mac_address(np, mac) (-ENODEV)
#define of_property_count_u32_elems(np, n) (-EINVAL)
#define of_property_read_u32_array(np, n, v, s) (-EINVAL)
#define of_property_read_string(np, n, s) (-EINVAL)
#define of_device_is_compatible(np, c) 0
#define of_machine_is_compatible(c) 0

/* ---- LEDs: triggers that light nothing ------------------------------------------ */

enum led_brightness { LED_OFF = 0, LED_ON = 1, LED_HALF = 127, LED_FULL = 255 };
struct led_classdev {
	const char *name;
	unsigned int brightness;
	unsigned int max_brightness;
	const char *default_trigger;
	void (*brightness_set)(struct led_classdev *led_cdev, enum led_brightness brightness);
	int (*blink_set)(struct led_classdev *led_cdev, unsigned long *delay_on, unsigned long *delay_off);
	struct led_trigger *trigger;
	unsigned long flags;
};
struct led_trigger {
	const char *name;
	int (*activate)(struct led_classdev *led_cdev);
	void (*deactivate)(struct led_classdev *led_cdev);
	struct list_head led_cdevs;
	struct list_head next_trig;
};
struct led_tpt_blink { int throughput; int blink_time; };
#define led_trigger_register(t) 0
#define led_trigger_unregister(t) do { } while (0)
#define led_trigger_event(t, b) do { } while (0)
#define led_trigger_blink(t, on, off) do { } while (0)
#define led_trigger_blink_oneshot(t, on, off, inv) do { } while (0)
#define led_classdev_register(p, l) 0
#define led_classdev_unregister(l) do { } while (0)
#define devm_led_classdev_register(p, l) 0
#define led_set_brightness(l, b) do { } while (0)
#define led_get_trigger_data(l) NULL
#define led_set_trigger_data(l, d) do { } while (0)
#define led_trigger_register_simple(n, t) do { *(t) = NULL; } while (0)
#define led_trigger_unregister_simple(t) do { } while (0)

/* ---- rfkill: a switch that is never thrown -------------------------------------- */

enum rfkill_type { RFKILL_TYPE_ALL = 0, RFKILL_TYPE_WLAN, RFKILL_TYPE_BLUETOOTH, RFKILL_TYPE_UWB,
	RFKILL_TYPE_WIMAX, RFKILL_TYPE_WWAN, RFKILL_TYPE_GPS, RFKILL_TYPE_FM, RFKILL_TYPE_NFC, NUM_RFKILL_TYPES };
enum rfkill_hard_block_reasons { RFKILL_HARD_BLOCK_SIGNAL = 1 << 0, RFKILL_HARD_BLOCK_NOT_OWNER = 1 << 1 };
struct rfkill;
struct rfkill_ops {
	void (*poll)(struct rfkill *rfkill, void *data);
	void (*query)(struct rfkill *rfkill, void *data);
	int (*set_block)(void *data, bool blocked);
};
struct rfkill *rfkill_alloc(const char *name, struct device *parent, const enum rfkill_type type,
			    const struct rfkill_ops *ops, void *ops_data);
int rfkill_register(struct rfkill *rfkill);
void rfkill_unregister(struct rfkill *rfkill);
void rfkill_destroy(struct rfkill *rfkill);
bool rfkill_set_hw_state_reason(struct rfkill *rfkill, bool blocked, unsigned long reason);
#define rfkill_set_hw_state(r, b) rfkill_set_hw_state_reason(r, b, RFKILL_HARD_BLOCK_SIGNAL)
bool rfkill_set_sw_state(struct rfkill *rfkill, bool blocked);
void rfkill_init_sw_state(struct rfkill *rfkill, bool blocked);
void rfkill_set_states(struct rfkill *rfkill, bool sw, bool hw);
bool rfkill_blocked(struct rfkill *rfkill);
bool rfkill_soft_blocked(struct rfkill *rfkill);
#define rfkill_pause_polling(r) do { } while (0)
#define rfkill_resume_polling(r) do { } while (0)
#define rfkill_set_led_trigger_name(r, n) do { } while (0)
#define rfkill_get_led_trigger_name(r) NULL

/* ---- Scatterlists over linear memory (the crypto API of the host) -------------- */

struct scatterlist { unsigned long page_link; unsigned int offset; unsigned int length; void *ldh_buf; u64 dma_address; unsigned int dma_length; };
static inline void sg_init_table(struct scatterlist *sgl, unsigned int nents)
{ memset(sgl, 0, sizeof(*sgl) * nents); sgl[nents - 1].page_link = 2; }
static inline void sg_set_buf(struct scatterlist *sg, const void *buf, unsigned int buflen)
{ sg->ldh_buf = (void *)buf; sg->length = buflen; sg->offset = 0; }
static inline void sg_init_one(struct scatterlist *sg, const void *buf, unsigned int buflen)
{ sg_init_table(sg, 1); sg_set_buf(sg, buf, buflen); }
static inline bool sg_is_last(const struct scatterlist *sg) { return (sg->page_link & 2) != 0; }
#define sg_mark_end(sg) ((sg)->page_link |= 2)
#define sg_unmark_end(sg) ((sg)->page_link &= ~2UL)
static inline struct scatterlist *sg_next(struct scatterlist *sg) { return sg_is_last(sg) ? NULL : sg + 1; }
#define sg_virt(sg) ((sg)->ldh_buf)
#define for_each_sg(sglist, sg, nr, __i) for (__i = 0, sg = (sglist); __i < (nr); __i++, sg = sg_next(sg))
int sg_nents(struct scatterlist *sg);

/* ---- utsname, uaccess --------------------------------------------------------- */

struct new_utsname { char sysname[65]; char nodename[65]; char release[65]; char version[65]; char machine[65]; char domainname[65]; };
struct new_utsname *init_utsname(void);
#define utsname() init_utsname()

/* ---- AMD Wi-Fi band RFI mitigation (wbrf): not on this host --------------------- */

struct wbrf_ranges_in_out { u64 num_of_ranges; struct { u64 start; u64 end; } band_list[11]; };
#define acpi_amd_wbrf_supported_producer(dev) false
#define acpi_amd_wbrf_add_remove(dev, add, in) (-ENODEV)

/* ---- virtio (mac80211_hwsim has a virtio transport): absent --------------------- */

struct virtio_device;
struct virtqueue;
struct virtio_device_id { u32 device; u32 vendor; };
struct virtio_driver {
	struct device_driver driver;
	const struct virtio_device_id *id_table;
	const unsigned int *feature_table;
	unsigned int feature_table_size;
	int (*probe)(struct virtio_device *dev);
	void (*remove)(struct virtio_device *dev);
	int (*freeze)(struct virtio_device *dev);
	int (*restore)(struct virtio_device *dev);
};
struct virtio_device { struct device dev; void *priv; };
struct virtqueue { void *priv; struct virtio_device *vdev; };
struct virtqueue_info { const char *name; void (*callback)(struct virtqueue *vq); bool ctx; };
typedef void vq_callback_t(struct virtqueue *);
#define VIRTIO_ID_MAC80211_HWSIM 29
#define VIRTIO_DEV_ANY_ID 0xffffffff
#define VIRTIO_F_VERSION_1 32
#define register_virtio_driver(d) 0
#define unregister_virtio_driver(d) do { } while (0)
#define virtio_cread_feature(...) (-ENOENT)
#define virtio_has_feature(vdev, f) false
#define virtio_device_ready(vdev) do { } while (0)
#define virtio_reset_device(vdev) do { } while (0)
#define virtio_find_vqs(vdev, n, vqs, info, desc) (-ENODEV)
#define virtqueue_add_inbuf(vq, sg, n, data, gfp) (-ENODEV)
#define virtqueue_add_outbuf(vq, sg, n, data, gfp) (-ENODEV)
#define virtqueue_add_sgs(vq, sgs, o, i, data, gfp) (-ENODEV)
#define virtqueue_kick(vq) false
#define virtqueue_get_buf(vq, len) NULL
#define virtqueue_detach_unused_buf(vq) NULL
#define virtqueue_disable_cb(vq) do { } while (0)
#define virtqueue_enable_cb(vq) false
#define virtqueue_get_vring_size(vq) 0
#define virtio_break_device(vdev) do { } while (0)
#define del_vqs(vdev) do { } while (0)
#define dev_to_virtio(d) container_of(d, struct virtio_device, dev)

/* ---- What iwlwifi asks of the kernel (13.12) ------------------------------------ */

/* BUILD_BUG_ON over expressions the compiler folds only when optimizing
 * (iwlwifi checks string literals): a negative array size when constant. */
#undef BUILD_BUG_ON
#define BUILD_BUG_ON(c) ((void)sizeof(char[1 - 2 * !!(c)]))
/* cleanup.h guards: the locks of the host exclude nothing. */
#ifndef DEFINE_GUARD
#define DEFINE_GUARD(name, type, lock, unlock)
#define DEFINE_FREE(name, type, free)
#define __free(name)
#define scoped_guard(name, ...) for (int __sg_once = 1; __sg_once; __sg_once = 0)
#define no_free_ptr(p) (p)
#define return_ptr(p) return (p)
#endif
#define lock_map_acquire_read(m) do { } while (0)
#ifndef TRUE
#define TRUE 1
#define FALSE 0
#endif
#define EHOSTDOWN 112
#define CLOCK_BOOTTIME 7
#ifndef PCI_ERR_ROOT_COMMAND
#define PCI_ERR_ROOT_COMMAND 0x2c
#define PCI_ERR_ROOT_ERR_SRC 0x34
#endif
struct va_format { const char *fmt; va_list *va; };
/* CPU masks: one CPU. */
typedef struct cpumask { unsigned long bits[1]; } cpumask_t;
#define cpumask_bits(m) ((m)->bits)
#define cpumask_clear(m) ((m)->bits[0] = 0)
#define cpumask_set_cpu(cpu, m) ((m)->bits[0] |= 1UL << (cpu))
#define cpumask_of(cpu) ((const struct cpumask *)&ldh_cpumask_one)
#define cpu_online_mask cpumask_of(0)
#define cpumask_first(m) 0
#define cpumask_next(n, m) 1
#define nr_cpu_ids 1U
#define irq_set_affinity_hint(irq, m) 0
#define irq_update_affinity_hint(irq, m) 0
#define cpumask_local_spread(i, node) 0
static const struct cpumask ldh_cpumask_one = { { 1 } };
/* DMI: no table matches. */
enum dmi_field { DMI_NONE, DMI_BIOS_VENDOR, DMI_BIOS_VERSION, DMI_BIOS_DATE, DMI_BIOS_RELEASE, DMI_EC_FIRMWARE_RELEASE,
	DMI_SYS_VENDOR, DMI_PRODUCT_NAME, DMI_PRODUCT_VERSION, DMI_PRODUCT_SERIAL, DMI_PRODUCT_UUID, DMI_PRODUCT_SKU,
	DMI_PRODUCT_FAMILY, DMI_BOARD_VENDOR, DMI_BOARD_NAME, DMI_BOARD_VERSION, DMI_BOARD_SERIAL, DMI_BOARD_ASSET_TAG,
	DMI_CHASSIS_VENDOR, DMI_CHASSIS_TYPE, DMI_CHASSIS_VERSION, DMI_CHASSIS_SERIAL, DMI_CHASSIS_ASSET_TAG, DMI_STRING_MAX };
struct dmi_strmatch { unsigned char slot:7; unsigned char exact_match:1; char substr[79]; };
struct dmi_system_id {
	int (*callback)(const struct dmi_system_id *);
	const char *ident;
	struct dmi_strmatch matches[4];
	void *driver_data;
};
#define DMI_MATCH(a, b) { .slot = a, .substr = b }
#define DMI_EXACT_MATCH(a, b) { .slot = a, .substr = b, .exact_match = 1 }
#define dmi_check_system(list) 0
#define dmi_first_match(list) ((const struct dmi_system_id *)NULL)
#define dmi_get_system_info(f) ((const char *)NULL)
/* Scatter-gather tables (TSO of iwlwifi). */
struct sg_table { struct scatterlist *sgl; unsigned int nents; unsigned int orig_nents; };
#define sg_dma_address(sg) ((sg)->dma_address)
#define sg_dma_len(sg) ((sg)->dma_length)
#define for_each_sgtable_dma_sg(sgt, sg, i) for_each_sg((sgt)->sgl, sg, (sgt)->nents, i)
#define for_each_sgtable_sg(sgt, sg, i) for_each_sg((sgt)->sgl, sg, (sgt)->orig_nents, i)
int skb_to_sgvec(struct sk_buff *skb, struct scatterlist *sg, int offset, int len);
int dma_map_sgtable(struct device *dev, struct sg_table *sgt, int dir, unsigned long attrs);
void dma_unmap_sgtable(struct device *dev, struct sg_table *sgt, int dir, unsigned long attrs);
/* net/tso.h: the segmentation helper (GSO frames never reach the host). */
struct tso_t { int next_frag_idx; int size; void *data; u16 ip_id; u8 tlen; bool ipv6; u32 tcp_seq; };
#define tso_count_descs(skb) 0
#define tso_start(skb, tso) 0
#define tso_build_hdr(skb, hdr, tso, size, is_last) do { } while (0)
#define tso_build_data(skb, tso, size) do { } while (0)

/* The rest of what iwlwifi calls (13.12). */
#define HWEIGHT32(w) hweight32(w)
/* rtw88 (13.12). */
#define bcd2bin(x) ((((u8)(x)) & 0x0f) + (((u8)(x)) >> 4) * 10)
#define bin2bcd(x) ((((x) / 10) << 4) + (x) % 10)
static inline s32 sign_extend32(u32 value, int index) { u8 shift = 31 - index; return (s32)(value << shift) >> shift; }
static inline s64 sign_extend64(u64 value, int index) { u8 shift = 63 - index; return (s64)(value << shift) >> shift; }
#define u8p_replace_bits(p, val, field) (*(p) = (u8)((*(p) & ~(field)) | FIELD_PREP(field, val)))
#define u16p_replace_bits(p, val, field) (*(p) = (u16)((*(p) & ~(field)) | FIELD_PREP(field, val)))
#define u32p_replace_bits(p, val, field) (*(p) = (u32)((*(p) & ~(field)) | FIELD_PREP(field, val)))
#define le32p_replace_bits(p, val, field) (*(p) = cpu_to_le32((le32_to_cpu(*(p)) & ~(field)) | FIELD_PREP(field, val)))
#define le16p_replace_bits(p, val, field) (*(p) = cpu_to_le16((le16_to_cpu(*(p)) & ~(field)) | FIELD_PREP(field, val)))
/* request_firmware_nowait: the file is read in a work item of the host and
 * `cont` called there, as the firmware loader of Linux does it (iwlwifi). */
#undef request_firmware_nowait
int ldh_request_firmware_nowait(const char *name, struct device *dev, void *context,
				void (*cont)(const struct firmware *fw, void *context));
#define request_firmware_nowait(module, uevent, name, dev, gfp, context, cont) \
	ldh_request_firmware_nowait(name, dev, context, cont)
#define ip_send_check(iph) do { struct iphdr *__ih = (iph); __ih->check = 0; __ih->check = ip_fast_csum((u8 *)__ih, __ih->ihl); } while (0)
#define request_module_nowait(...) (-ENOENT)
#define __le16_to_cpup(p) le16_to_cpup(p)
#define __le32_to_cpup(p) le32_to_cpu(*(p))
#define kvmemdup(src, len, gfp) kmemdup(src, len, gfp)
#define pcim_iomap_regions_request_all(dev, mask, name) pcim_iomap_regions(dev, mask, name)
#define pci_lock_rescan_remove() do { } while (0)
#define pci_unlock_rescan_remove() do { } while (0)
#define pci_stop_and_remove_bus_device(dev) do { (void)(dev); } while (0)
#define pci_rescan_bus(bus) 0
#define pci_assign_resource(dev, bar) 0
#define pcie_find_root_port(dev) ((struct pci_dev *)NULL)
#define device_reprobe(dev) 0
#define dump_stack() pr_warn("ldhost: (stack dump not available)\n")
#define skb_postpush_rcsum(skb, start, len) do { } while (0)
void netdev_rss_key_fill(void *buffer, size_t len); /* netx.c */
#define get_random_u32_inclusive(lo, hi) ((lo) + get_random_u32() % ((hi) - (lo) + 1))
static inline int atomic_dec_if_positive(atomic_t *v)
{ int c = atomic_read(v) - 1; if (c >= 0) atomic_set(v, c); return c; }
static inline int atomic_fetch_add_unless(atomic_t *v, int a, int u)
{ int c = atomic_read(v); if (c != u) atomic_set(v, c + a); return c; }
static inline u64 mul_u64_u64_div_u64(u64 a, u64 b, u64 c) { return (u64)(((unsigned __int128)a * b) / c); }
unsigned long find_last_bit(const unsigned long *addr, unsigned long size);
void *bsearch(const void *key, const void *base, size_t num, size_t size, int (*cmp)(const void *key, const void *elt));
struct net_device *alloc_netdev_dummy(int sizeof_priv);
/* Device coredumps: not kept. The table is the caller's to free? Linux takes
 * it; nobody reads it here, so it is dropped (a leak only on firmware crash). */
#define dev_coredumpsg(dev, table, datalen, gfp) do { (void)(table); } while (0)
#define dev_coredumpv(dev, data, len, gfp) kfree(data)
#define sg_page(sg) ((struct page *)NULL)
static inline void sg_set_page(struct scatterlist *sg, struct page *page, unsigned int len, unsigned int offset)
{ sg->ldh_buf = (u8 *)page_address(page) + offset; sg->length = len; sg->offset = offset; }
size_t sg_pcopy_from_buffer(struct scatterlist *sgl, unsigned int nents, const void *buf, size_t buflen, long skip);

#endif /* LDHOST_KMORE_H */
