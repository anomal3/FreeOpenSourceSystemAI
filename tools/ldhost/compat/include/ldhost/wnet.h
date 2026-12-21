/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: the parts of networking only a wireless interface needs
 * (13.12): protocol numbers, ARP hardware types, attributes, small helpers.
 */
#ifndef LDHOST_WNET_H
#define LDHOST_WNET_H

#include <ldhost/types.h>
#include <ldhost/net.h>
#include <ldhost/netlink.h>

#define ETH_P_PAE 0x888E
#define ETH_P_PREAUTH 0x88C7
#define ETH_P_TDLS 0x890D
#define ETH_P_80211_RAW 0x0019
#define ETH_P_AARP 0x80F3
#define ETH_P_IPX 0x8137
#define ETH_P_LINK_CTL 0x886c
#define ETH_P_WAI 0x88B4
#define ETH_P_MCTP 0x00FA
#define ETH_P_TEB 0x6558
#define ETH_P_8021AH 0x88E7
#define ETH_P_MACSEC 0x88E5
#define ETH_P_802_3_MIN 0x0600
#define ARPHRD_IEEE80211 801
#define ARPHRD_IEEE80211_PRISM 802
#define ARPHRD_IEEE80211_RADIOTAP 803
#define ARPHRD_NONE 0xFFFE
#define ERFKILL 132
#define ETH_P_MPLS_MC 0x8848
#define ETH_P_80221 0x8917
struct mpls_label { __be32 entry; };
#define MPLS_LS_LABEL_MASK 0xFFFFF000
#define MPLS_LS_LABEL_SHIFT 12
#define MPLS_LS_TC_MASK 0x00000E00
#define MPLS_LS_TC_SHIFT 9
#define MPLS_LS_S_MASK 0x00000100
#define MPLS_LS_S_SHIFT 8
#define MPLS_LS_TTL_MASK 0x000000FF
#define MPLS_LS_TTL_SHIFT 0
struct kobj_ns_type_operations { int type; };
extern const struct kobj_ns_type_operations net_ns_type_operations;

#define ENOTUNIQ 76

/* Drop reasons: mac80211 names its own subsystem of them. */
enum skb_drop_reason { SKB_NOT_DROPPED_YET = 0, SKB_CONSUMED, SKB_DROP_REASON_NOT_SPECIFIED, SKB_DROP_REASON_MAX };
#define SKB_DROP_REASON_SUBSYS_SHIFT 16
#define SKB_DROP_REASON_SUBSYS_MASK 0xffff0000
enum skb_drop_reason_subsys { SKB_DROP_REASON_SUBSYS_CORE, SKB_DROP_REASON_SUBSYS_MAC80211_UNUSABLE,
	SKB_DROP_REASON_SUBSYS_MAC80211_MONITOR, SKB_DROP_REASON_SUBSYS_OPENVSWITCH, SKB_DROP_REASON_SUBSYS_NUM };
struct drop_reason_list { const char * const *reasons; size_t n_reasons; };
#define drop_reasons_register_subsys(subsys, list) do { } while (0)
#define drop_reasons_unregister_subsys(subsys) do { } while (0)

/* Forward paths (flow offload): never asked for. */
enum net_device_path_type { DEV_PATH_ETHERNET = 0, DEV_PATH_VLAN, DEV_PATH_BRIDGE, DEV_PATH_PPPOE, DEV_PATH_DSA, DEV_PATH_MTK_WDMA };
struct net_device_path {
	enum net_device_path_type type;
	const struct net_device *dev;
	union {
		struct { u16 id; __be16 proto; u8 h_dest[ETH_ALEN]; } encap;
		struct { u8 wdma_idx; u8 queue; u16 wcid; u8 bss; u8 amsdu; } mtk_wdma;
	};
};
struct net_device_path_ctx { const struct net_device *dev; u8 daddr[ETH_ALEN]; int num_vlans; struct { u16 id; __be16 proto; } vlan[2]; };

/* IPv4 addresses of an interface (the ARP filter of mac80211). */
struct in_device;
struct in_ifaddr { struct in_ifaddr *ifa_next; struct in_device *ifa_dev; __be32 ifa_local; __be32 ifa_address; __be32 ifa_mask; };
struct in_device { struct net_device *dev; struct in_ifaddr *ifa_list; };
#define __in_dev_get_rtnl(dev) ((struct in_device *)NULL)
#define __in_dev_get_rcu(dev) ((struct in_device *)NULL)
#define register_inetaddr_notifier(nb) 0
#define unregister_inetaddr_notifier(nb) 0
#define register_inet6addr_notifier(nb) 0
#define unregister_inet6addr_notifier(nb) 0

/* Software statistics of an interface (pcpu_stat_type, 13.12). */
enum netdev_stat_type { NETDEV_PCPU_STAT_NONE, NETDEV_PCPU_STAT_LSTATS, NETDEV_PCPU_STAT_TSTATS, NETDEV_PCPU_STAT_DSTATS };
struct pcpu_sw_netstats { u64_stats_t rx_packets; u64_stats_t rx_bytes; u64_stats_t tx_packets; u64_stats_t tx_bytes; struct u64_stats_sync syncp; };
static inline void dev_sw_netstats_rx_add(struct net_device *dev, unsigned int len)
{ if (dev->tstats) { dev->tstats->rx_packets.v++; dev->tstats->rx_bytes.v += len; } }
static inline void dev_sw_netstats_tx_add(struct net_device *dev, unsigned int packets, unsigned int len)
{ if (dev->tstats) { dev->tstats->tx_packets.v += packets; dev->tstats->tx_bytes.v += len; } }

/* More of the sk_buff queues and helpers (skbuff.h) - mac80211 keeps its
 * pending, status and reorder frames in sk_buff_head lists. */
static inline struct sk_buff *__skb_peek(const struct sk_buff_head *l) { return l->next; }
static inline struct sk_buff *skb_peek_tail(const struct sk_buff_head *l)
{ struct sk_buff *s = l->prev; return s == (const struct sk_buff *)l ? NULL : s; }
static inline bool skb_queue_is_last(const struct sk_buff_head *l, const struct sk_buff *s) { return s->next == (const struct sk_buff *)l; }
static inline struct sk_buff *skb_queue_next(const struct sk_buff_head *l, const struct sk_buff *s) { return s->next; }
static inline void __skb_insert(struct sk_buff *n, struct sk_buff *prev, struct sk_buff *next, struct sk_buff_head *l)
{ n->next = next; n->prev = prev; next->prev = n; prev->next = n; l->qlen++; }
static inline void __skb_queue_head(struct sk_buff_head *l, struct sk_buff *n) { __skb_insert(n, (struct sk_buff *)l, l->next, l); }
#define skb_queue_head __skb_queue_head
static inline void __skb_queue_after(struct sk_buff_head *l, struct sk_buff *prev, struct sk_buff *n) { __skb_insert(n, prev, prev->next, l); }
static inline void __skb_queue_before(struct sk_buff_head *l, struct sk_buff *next, struct sk_buff *n) { __skb_insert(n, next->prev, next, l); }
static inline void __skb_unlink(struct sk_buff *s, struct sk_buff_head *l)
{ struct sk_buff *next = s->next, *prev = s->prev; l->qlen--; next->prev = prev; prev->next = next; s->next = s->prev = NULL; }
#define skb_unlink __skb_unlink
static inline struct sk_buff *__skb_dequeue_tail(struct sk_buff_head *l)
{ struct sk_buff *s = skb_peek_tail(l); if (s) __skb_unlink(s, l); return s; }
#define skb_dequeue_tail __skb_dequeue_tail
static inline void ldh_skb_splice(const struct sk_buff_head *list, struct sk_buff *prev, struct sk_buff *next)
{ struct sk_buff *first = list->next, *last = list->prev; first->prev = prev; prev->next = first; last->next = next; next->prev = last; }
static inline void skb_queue_splice(const struct sk_buff_head *list, struct sk_buff_head *head)
{ if (!skb_queue_empty(list)) { ldh_skb_splice(list, (struct sk_buff *)head, head->next); head->qlen += list->qlen; } }
static inline void skb_queue_splice_init(struct sk_buff_head *list, struct sk_buff_head *head)
{ if (!skb_queue_empty(list)) { ldh_skb_splice(list, (struct sk_buff *)head, head->next); head->qlen += list->qlen; skb_queue_head_init(list); } }
static inline void skb_queue_splice_tail(const struct sk_buff_head *list, struct sk_buff_head *head)
{ if (!skb_queue_empty(list)) { ldh_skb_splice(list, head->prev, (struct sk_buff *)head); head->qlen += list->qlen; } }
static inline void skb_queue_splice_tail_init(struct sk_buff_head *list, struct sk_buff_head *head)
{ if (!skb_queue_empty(list)) { ldh_skb_splice(list, head->prev, (struct sk_buff *)head); head->qlen += list->qlen; skb_queue_head_init(list); } }
#define skb_queue_splice_init_lockless skb_queue_splice_init
#define skb_queue_walk_from(queue, skb) for (; skb != (struct sk_buff *)(queue); skb = skb->next)
#define skb_queue_reverse_walk(queue, skb) for (skb = (queue)->prev; skb != (struct sk_buff *)(queue); skb = skb->prev)
#define skb_queue_len_lockless skb_queue_len
#define skb_queue_empty_lockless skb_queue_empty
static inline void skb_list_del_init(struct sk_buff *skb) { __list_del_entry(&skb->list); skb->next = NULL; }
#define skb_has_frag_list(skb) (skb_shinfo(skb)->frag_list != NULL)
#define skb_walk_frags(skb, iter) for (iter = skb_shinfo(skb)->frag_list; iter; iter = iter->next)
#define skb_share_check(skb, gfp) (skb)
#define skb_shared(skb) (refcount_read(&(skb)->users) != 1)
#define skb_unshare(skb, gfp) (skb)
#define skb_cloned(skb) ((skb)->cloned)
#define skb_header_cloned(skb) 0
#define skb_clone_writable(skb, len) 1
#define skb_clone_sk(skb) NULL
#define skb_copy_queue_mapping(to, from) ((to)->queue_mapping = (from)->queue_mapping)
#define skb_set_inner_transport_header(skb, off) do { } while (0)
#define skb_postpull_rcsum(skb, start, len) do { } while (0)
#define skb_gso_segment(skb, features) ((struct sk_buff *)ERR_PTR(-EINVAL))
#define sk_pacing_shift_update(sk, val) do { } while (0)
#define nf_reset_ct(skb) do { } while (0)
#define skb_needs_linearize(skb, features) skb_is_nonlinear(skb)
#define __skb_linearize(skb) (skb_is_nonlinear(skb) ? -ENOMEM : 0)
#define skb_get_dsfield(skb) (-1)
#define ipv4_get_dsfield(iph) ((iph)->tos)
#define ipv6_get_dsfield(ip6h) ((u8)((ntohs(*(const __be16 *)(ip6h)) >> 4) & 0xff))
#define INET_ECN_set_ce(skb) 0
#define qdisc_all_tx_empty(dev) true
#define netif_is_bridge_port(dev) false
#define netif_addr_lock_bh(dev) do { } while (0)
#define netif_addr_unlock_bh(dev) do { } while (0)
#define softirq_count() 1
#define kernel_param_lock(m) do { } while (0)
#define kernel_param_unlock(m) do { } while (0)
#define net_dbg_ratelimited(fmt, ...) no_printk(fmt, ##__VA_ARGS__)
#define net_info_ratelimited(fmt, ...) printk(KERN_INFO fmt, ##__VA_ARGS__)
#define net_warn_ratelimited(fmt, ...) printk(KERN_WARNING fmt, ##__VA_ARGS__)
#define net_err_ratelimited(fmt, ...) printk(KERN_ERR fmt, ##__VA_ARGS__)
#define dev_set_uevent_suppress(dev, v) do { } while (0)
#define wireless_nlevent_flush() do { } while (0)
#define __roundup_pow_of_two(n) roundup_pow_of_two(n)
static inline u32 reciprocal_scale(u32 val, u32 ep_ro) { return (u32)(((u64)val * ep_ro) >> 32); }
/* Head room/tail room grow: a new head, the data copied (skbuff.c of the
 * wireless part, netlink.c). */
int pskb_expand_head(struct sk_buff *skb, int nhead, int ntail, gfp_t gfp);
struct sk_buff *skb_copy_expand(const struct sk_buff *skb, int newheadroom, int newtailroom, gfp_t gfp);
void *pskb_pull(struct sk_buff *skb, unsigned int len);
/* Interfaces made by the wireless stack. */
struct net_device *alloc_netdev_mqs(int sizeof_priv, const char *name, unsigned char name_assign_type,
				    void (*setup)(struct net_device *), unsigned int txqs, unsigned int rxqs);
#define alloc_netdev(sizeof_priv, name, assign, setup) alloc_netdev_mqs(sizeof_priv, name, assign, setup, 1, 1)
void ether_setup(struct net_device *dev);
int dev_alloc_name(struct net_device *dev, const char *name);
struct net_device *dev_get_by_index(struct net *net, int ifindex);
struct net_device *__dev_get_by_index(struct net *net, int ifindex);
#define dev_get_by_index_rcu __dev_get_by_index
#define dev_get_by_name(net, n) ((struct net_device *)NULL)
#define __dev_get_by_name(net, n) ((struct net_device *)NULL)
/* Address lists (unicast/multicast filters). */
void __hw_addr_init(struct netdev_hw_addr_list *list);
int __hw_addr_sync(struct netdev_hw_addr_list *to, struct netdev_hw_addr_list *from, int addr_len);
void __hw_addr_unsync(struct netdev_hw_addr_list *to, struct netdev_hw_addr_list *from, int addr_len);
void *nla_memdup(const struct nlattr *src, gfp_t gfp);
unsigned long *bitmap_zalloc(unsigned int nbits, gfp_t flags);
#define bitmap_free(p) kfree(p)
char *kstrndup(const char *s, size_t max, gfp_t gfp);
int sscanf(const char *buf, const char *fmt, ...);

#define __attribute_const__ __attribute__((__const__))
#define __net_init
#define __net_exit
#define __net_initdata
#define __exit_refok
#define MODULE_ALIAS_GENL_FAMILY(f) __ldh_eat_semicolon
#define MODULE_ALIAS_NETPROTO(p) __ldh_eat_semicolon
#define MODULE_ALIAS_RTNL_LINK(k) __ldh_eat_semicolon
/* fs_initcall: the only entry of cfg80211 (core.c); bcma's main.c (21.12)
 * has a second one, bcma_init_bus_register, which its module_init calls itself
 * first - by the name of the function, as the preprocessor can tell them. */
#define fs_initcall(fn) __LDH_CAT(__ldh_fs_initcall_, fn)(fn)
#define __ldh_fs_initcall_cfg80211_init(fn) module_init(fn)
#define __ldh_fs_initcall_bcma_init_bus_register(fn) __ldh_eat_semicolon
/* A second entry of a module, after every module_init (regulatory.db of
 * cfg80211): the table of the build calls ldh_late_init_<module> if there is one. */
#undef late_initcall
#define late_initcall(fn) \
	int __LDH_CAT(ldh_late_init_, LDH_MODULE)(void); \
	int __LDH_CAT(ldh_late_init_, LDH_MODULE)(void) { return fn(); } \
	__ldh_eat_semicolon
#define postcore_initcall(fn) module_init(fn)

#endif /* LDHOST_WNET_H */
