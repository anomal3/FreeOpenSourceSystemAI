/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: networking as a driver of a network card sees it - sk_buff,
 * net_device and its ops, NAPI, queues, Ethernet/IP/TCP/UDP headers,
 * checksums, VLAN tags. skbuff.c, net.c.
 *
 * Where the frames go: a frame a driver hands up (napi_gro_receive,
 * netif_receive_skb, netif_rx) is copied into the receive ring of the kernel
 * of FossAi (ldh_host_rx, host.h); a frame of the kernel becomes an sk_buff
 * and goes to ndo_start_xmit (ldh_netdev_xmit). There is no qdisc, no GSO and
 * no checksum offload on transmit: every frame is linear and complete.
 */
#ifndef LDHOST_NET_H
#define LDHOST_NET_H

#include <ldhost/types.h>
#include <ldhost/mm.h>
#include <ldhost/time.h>
#include <ldhost/device.h>
#include <ldhost/pci.h>

/* ---- Ethernet ---------------------------------------------------------------- */

#define ETH_ALEN 6
#define ETH_TLEN 2
#define ETH_HLEN 14
#define ETH_ZLEN 60
#define ETH_DATA_LEN 1500
#define ETH_FRAME_LEN 1514
#define ETH_FCS_LEN 4
#define ETH_MIN_MTU 68
#define ETH_MAX_MTU 0xFFFFU
#define ETH_P_LOOP 0x0060
#define ETH_P_IP 0x0800
#define ETH_P_ARP 0x0806
#define ETH_P_8021Q 0x8100
#define ETH_P_IPV6 0x86DD
#define ETH_P_PAUSE 0x8808
#define ETH_P_SLOW 0x8809
#define ETH_P_MPLS_UC 0x8847
#define ETH_P_8021AD 0x88A8
#define ETH_P_LLDP 0x88CC
#define ETH_P_1588 0x88F7
#define ETH_P_FCOE 0x8906
#define ETH_P_802_3_MIN 0x0600
#define ETH_P_802_3 0x0001
#define ETH_P_ALL 0x0003
#define ETH_P_802_2 0x0004
struct ethhdr {
	unsigned char h_dest[ETH_ALEN];
	unsigned char h_source[ETH_ALEN];
	__be16 h_proto;
} __packed;
#define MAX_ADDR_LEN 32

#define VLAN_HLEN 4
#define VLAN_ETH_HLEN 18
#define VLAN_ETH_ZLEN 64
#define VLAN_ETH_DATA_LEN 1500
#define VLAN_ETH_FRAME_LEN 1518
#define VLAN_N_VID 4096
#define VLAN_VID_MASK 0x0fff
#define VLAN_PRIO_MASK 0xe000
#define VLAN_PRIO_SHIFT 13
#define VLAN_CFI_MASK 0x1000
struct vlan_hdr { __be16 h_vlan_TCI; __be16 h_vlan_encapsulated_proto; };
struct vlan_ethhdr {
	unsigned char h_dest[ETH_ALEN];
	unsigned char h_source[ETH_ALEN];
	__be16 h_vlan_proto;
	__be16 h_vlan_TCI;
	__be16 h_vlan_encapsulated_proto;
};

/* ---- IP, TCP, UDP ------------------------------------------------------------ */

enum {
	IPPROTO_IP = 0, IPPROTO_ICMP = 1, IPPROTO_IGMP = 2, IPPROTO_TCP = 6, IPPROTO_UDP = 17,
	IPPROTO_IPV6 = 41, IPPROTO_GRE = 47, IPPROTO_ESP = 50, IPPROTO_AH = 51, IPPROTO_SCTP = 132,
	IPPROTO_UDPLITE = 136, IPPROTO_RAW = 255,
};
#define IPPROTO_ICMPV6 58
#define IPPROTO_NONE 59
#define IPPROTO_FRAGMENT 44
#define IPPROTO_HOPOPTS 0
#define IPPROTO_ROUTING 43
#define IPPROTO_DSTOPTS 60
struct in_addr { __be32 s_addr; };
struct in6_addr { union { u8 u6_addr8[16]; __be16 u6_addr16[8]; __be32 u6_addr32[4]; } in6_u; };
#define s6_addr in6_u.u6_addr8
#define s6_addr16 in6_u.u6_addr16
#define s6_addr32 in6_u.u6_addr32
struct iphdr {
	u8 ihl:4, version:4;
	u8 tos;
	__be16 tot_len;
	__be16 id;
	__be16 frag_off;
	u8 ttl;
	u8 protocol;
	__sum16 check;
	__be32 saddr;
	__be32 daddr;
};
#define IP_DF 0x4000
#define IP_MF 0x2000
#define IP_OFFSET 0x1FFF
struct ipv6hdr {
	u8 priority:4, version:4;
	u8 flow_lbl[3];
	__be16 payload_len;
	u8 nexthdr;
	u8 hop_limit;
	struct in6_addr saddr;
	struct in6_addr daddr;
};
struct ipv6_opt_hdr { u8 nexthdr; u8 hdrlen; };
struct tcphdr {
	__be16 source;
	__be16 dest;
	__be32 seq;
	__be32 ack_seq;
	u16 res1:4, doff:4, fin:1, syn:1, rst:1, psh:1, ack:1, urg:1, ece:1, cwr:1;
	__be16 window;
	__sum16 check;
	__be16 urg_ptr;
};
struct udphdr { __be16 source; __be16 dest; __be16 len; __sum16 check; };
struct icmphdr { u8 type; u8 code; __sum16 checksum; union { struct { __be16 id; __be16 sequence; } echo; __be32 gateway; } un; };
struct arphdr { __be16 ar_hrd; __be16 ar_pro; unsigned char ar_hln; unsigned char ar_pln; __be16 ar_op; };
#define ARPOP_REQUEST 1
#define ARPOP_REPLY 2
#define ARPHRD_ETHER 1

/* Checksums (lib.c). */
__wsum csum_partial(const void *buff, int len, __wsum sum);
__sum16 csum_fold(__wsum csum);
__sum16 ip_fast_csum(const void *iph, unsigned int ihl);
__wsum csum_tcpudp_nofold(__be32 saddr, __be32 daddr, u32 len, u8 proto, __wsum sum);
__sum16 csum_ipv6_magic(const struct in6_addr *saddr, const struct in6_addr *daddr, u32 len, u8 proto, __wsum sum);
#define csum_tcpudp_magic(s, d, len, proto, sum) csum_fold(csum_tcpudp_nofold(s, d, len, proto, sum))
#define csum_unfold(n) ((__wsum)(n))
#define csum_add(a, b) ({ u32 __r = (u32)(a) + (u32)(b); (__wsum)(__r + (__r < (u32)(b))); })
#define csum_sub(a, b) csum_add(a, ~(u32)(b))
#define ip_compute_csum(buf, len) csum_fold(csum_partial(buf, len, 0))
#define CSUM_MANGLED_0 ((__sum16)0xffff)

/* ---- Socket things a driver touches ------------------------------------------ */

typedef unsigned short sa_family_t;
struct sockaddr { sa_family_t sa_family; char sa_data[14]; };
#define AF_UNSPEC 0
#define AF_INET 2
#define AF_INET6 10
#define AF_PACKET 17
#define IFNAMSIZ 16
#define IFALIASZ 256
struct ifmap { unsigned long mem_start, mem_end; unsigned short base_addr; unsigned char irq, dma, port; };
struct ifreq {
	union { char ifrn_name[IFNAMSIZ]; } ifr_ifrn;
	union {
		struct sockaddr ifru_addr;
		struct sockaddr ifru_hwaddr;
		short ifru_flags;
		int ifru_ivalue;
		int ifru_mtu;
		struct ifmap ifru_map;
		char ifru_slave[IFNAMSIZ];
		char ifru_newname[IFNAMSIZ];
		void __user *ifru_data;
	} ifr_ifru;
};
#define ifr_name ifr_ifrn.ifrn_name
#define ifr_hwaddr ifr_ifru.ifru_hwaddr
#define ifr_addr ifr_ifru.ifru_addr
#define ifr_flags ifr_ifru.ifru_flags
#define ifr_mtu ifr_ifru.ifru_mtu
#define ifr_data ifr_ifru.ifru_data
#define SIOCGMIIPHY 0x8947
#define SIOCGMIIREG 0x8948
#define SIOCSMIIREG 0x8949
#define SIOCSHWTSTAMP 0x89b0
#define SIOCGHWTSTAMP 0x89b1
#define SIOCDEVPRIVATE 0x89F0
struct netlink_ext_ack { const char *_msg; const char *bad_attr; };
#define NL_SET_ERR_MSG(extack, msg) do { if (extack) (extack)->_msg = (msg); } while (0)
#define NL_SET_ERR_MSG_MOD(extack, msg) NL_SET_ERR_MSG(extack, KBUILD_MODNAME ": " msg)
#define NL_SET_ERR_MSG_FMT_MOD(extack, fmt, ...) NL_SET_ERR_MSG(extack, KBUILD_MODNAME ": " fmt)

/* ---- sk_buff --------------------------------------------------------------------- */

#define MAX_SKB_FRAGS 17
#define NET_SKB_PAD 64
#if defined(__x86_64__)
#define NET_IP_ALIGN 0
#else
#define NET_IP_ALIGN 2
#endif
#define SKB_DATA_ALIGN(x) ALIGN((x), SMP_CACHE_BYTES)
#define CHECKSUM_NONE 0
#define CHECKSUM_UNNECESSARY 1
#define CHECKSUM_COMPLETE 2
#define CHECKSUM_PARTIAL 3
#define PACKET_HOST 0
#define PACKET_BROADCAST 1
#define PACKET_MULTICAST 2
#define PACKET_OTHERHOST 3
#define PACKET_LOOPBACK 5
enum {
	SKB_GSO_TCPV4 = 1 << 0, SKB_GSO_DODGY = 1 << 1, SKB_GSO_TCP_ECN = 1 << 2, SKB_GSO_TCP_FIXEDID = 1 << 3,
	SKB_GSO_TCPV6 = 1 << 4, SKB_GSO_FCOE = 1 << 5, SKB_GSO_GRE = 1 << 6, SKB_GSO_GRE_CSUM = 1 << 7,
	SKB_GSO_IPXIP4 = 1 << 8, SKB_GSO_IPXIP6 = 1 << 9, SKB_GSO_UDP_TUNNEL = 1 << 10,
	SKB_GSO_UDP_TUNNEL_CSUM = 1 << 11, SKB_GSO_PARTIAL = 1 << 12, SKB_GSO_TUNNEL_REMCSUM = 1 << 13,
	SKB_GSO_SCTP = 1 << 14, SKB_GSO_ESP = 1 << 15, SKB_GSO_UDP = 1 << 16, SKB_GSO_UDP_L4 = 1 << 17,
	SKB_GSO_FRAGLIST = 1 << 18,
};
enum { SKBTX_HW_TSTAMP = 1 << 0, SKBTX_SW_TSTAMP = 1 << 1, SKBTX_IN_PROGRESS = 1 << 2, SKBTX_WIFI_STATUS = 1 << 4 };
#define GSO_MAX_SIZE 65536
#define GSO_MAX_SEGS 65535
#define GSO_LEGACY_MAX_SIZE 65536u
#define TSO_LEGACY_MAX_SIZE 65536

typedef struct skb_frag {
	struct page *netmem;
	unsigned int len;
	unsigned int offset;
} skb_frag_t;

struct skb_shared_hwtstamps { ktime_t hwtstamp; };
struct skb_shared_info {
	u8 flags;
	u8 meta_len;
	u8 nr_frags;
	u8 tx_flags;
	unsigned short gso_size;
	unsigned short gso_segs;
	struct sk_buff *frag_list;
	struct skb_shared_hwtstamps hwtstamps;
	unsigned int gso_type;
	u32 tskey;
	atomic_t dataref;
	unsigned int xdp_frags_size;
	skb_frag_t frags[MAX_SKB_FRAGS];
};

struct net_device;
struct sk_buff {
	union {
		struct {
			struct sk_buff *next;
			struct sk_buff *prev;
		};
		struct list_head list;
	};
	struct net_device *dev;
	struct sock *sk;
	ktime_t tstamp;
	char cb[48] __aligned(8);
	unsigned int len;
	unsigned int data_len;
	u16 mac_len;
	u16 hdr_len;
	u16 queue_mapping;
	u8 cloned:1, nohdr:1, pkt_type:3, ip_summed:2, ooo_okay:1;
	u8 no_fcs:1, encapsulation:1, encap_hdr_csum:1, csum_valid:1, csum_level:2, l4_hash:1, sw_hash:1;
	u8 head_frag:1, pfmemalloc:1, pp_recycle:1, wifi_acked_valid:1, wifi_acked:1, ldh_vlan_present:1;
	u8 csum_not_inet:1, inner_protocol_type:1, remcsum_offload:1, offload_fwd_mark:1;
	u16 tc_index;
	union {
		__wsum csum;
		struct { u16 csum_start; u16 csum_offset; };
	};
	u32 priority;
	int skb_iif;
	u32 hash;
	__be16 vlan_proto;
	u16 vlan_tci;
	u32 mark;
	u16 inner_transport_header;
	u16 inner_network_header;
	u16 inner_mac_header;
	__be16 protocol;
	u16 transport_header;
	u16 network_header;
	u16 mac_header;
	unsigned char *tail;
	unsigned char *end;
	unsigned char *head;
	unsigned char *data;
	unsigned int truesize;
	refcount_t users;
	void (*destructor)(struct sk_buff *skb);
	u8 ldh_host_tx;
};
struct sk_buff_head { struct sk_buff *next; struct sk_buff *prev; u32 qlen; spinlock_t lock; };
#define skb_shinfo(skb) ((struct skb_shared_info *)((skb)->end))
#define SKB_WITH_OVERHEAD(x) ((x) - SKB_DATA_ALIGN(sizeof(struct skb_shared_info)))
#define SKB_TRUESIZE(x) ((x) + SKB_DATA_ALIGN(sizeof(struct sk_buff)) + SKB_DATA_ALIGN(sizeof(struct skb_shared_info)))
#define SKB_HEAD_ALIGN(x) (SKB_DATA_ALIGN(x) + SKB_DATA_ALIGN(sizeof(struct skb_shared_info)))
#define SKB_SMALL_HEAD_CACHE_SIZE SKB_HEAD_ALIGN(512)

struct sk_buff *__alloc_skb(unsigned int size, gfp_t gfp, int flags, int node);
#define alloc_skb(size, gfp) __alloc_skb(size, gfp, 0, NUMA_NO_NODE)
struct sk_buff *__netdev_alloc_skb(struct net_device *dev, unsigned int length, gfp_t gfp);
#define netdev_alloc_skb(dev, len) __netdev_alloc_skb(dev, len, GFP_ATOMIC)
#define dev_alloc_skb(len) __netdev_alloc_skb(NULL, len, GFP_ATOMIC)
struct sk_buff *__netdev_alloc_skb_ip_align(struct net_device *dev, unsigned int length, gfp_t gfp);
#define netdev_alloc_skb_ip_align(dev, len) __netdev_alloc_skb_ip_align(dev, len, GFP_ATOMIC)
struct napi_struct;
struct sk_buff *napi_alloc_skb(struct napi_struct *napi, unsigned int length);
#define __napi_alloc_skb(napi, len, gfp) napi_alloc_skb(napi, len)
struct sk_buff *build_skb(void *data, unsigned int frag_size);
#define napi_build_skb(data, frag_size) build_skb(data, frag_size)
#define slab_build_skb(data) build_skb(data, 0)
struct sk_buff *skb_copy(const struct sk_buff *skb, gfp_t gfp);
struct sk_buff *skb_clone(struct sk_buff *skb, gfp_t gfp);
#define skb_get(skb) (refcount_inc(&(skb)->users), (skb))
void kfree_skb(struct sk_buff *skb);
#define consume_skb(skb) kfree_skb(skb)
#define dev_kfree_skb(skb) kfree_skb(skb)
#define dev_kfree_skb_any(skb) kfree_skb(skb)
#define dev_kfree_skb_irq(skb) kfree_skb(skb)
#define dev_consume_skb_any(skb) kfree_skb(skb)
#define dev_consume_skb_irq(skb) kfree_skb(skb)
#define napi_consume_skb(skb, budget) kfree_skb(skb)
#define kfree_skb_reason(skb, reason) kfree_skb(skb)
#define kfree_skb_list(skb) do { struct sk_buff *__s = (skb); while (__s) { struct sk_buff *__n = __s->next; kfree_skb(__s); __s = __n; } } while (0)
/* The head and fragments come from a page_pool and hold page references
 * (wdrv.h, skbuff.c free_head; 20.12, mt76). */
#define skb_mark_for_recycle(skb) ((skb)->pp_recycle = 1)
#define skb_orphan(skb) do { } while (0)
#define skb_tx_timestamp(skb) do { } while (0)
#define skb_record_rx_queue(skb, q) do { (void)(q); } while (0)
#define skb_get_rx_queue(skb) 0
#define skb_rx_queue_recorded(skb) 0
#define skb_get_queue_mapping(skb) ((skb)->queue_mapping)
#define skb_set_queue_mapping(skb, q) ((skb)->queue_mapping = (q))
#define skb_set_hash(skb, h, type) ((skb)->hash = (h))
#define skb_get_hash(skb) ((skb)->hash)
#define skb_hwtstamps(skb) (&skb_shinfo(skb)->hwtstamps)
#define skb_shared(skb) (refcount_read(&(skb)->users) != 1)
#define skb_cloned(skb) 0
#define skb_header_cloned(skb) 0
#define skb_unclone(skb, gfp) 0
#define skb_cow_head(skb, headroom) 0
#define skb_cow(skb, headroom) 0
#define skb_ensure_writable(skb, len) 0
#define skb_linearize(skb) (skb_is_nonlinear(skb) ? -ENOMEM : 0)
#define skb_checksum_help(skb) 0
#define skb_csum_hwoffload_help(skb, features) 0
#define skb_checksum_none_assert(skb) do { } while (0)
#define skb_dst(skb) NULL
#define skb_dst_drop(skb) do { } while (0)
#define skb_ext_reset(skb) do { } while (0)
#define skb_reset_tc(skb) do { } while (0)
#define skb_set_owner_w(skb, sk) do { } while (0)
#define skb_metadata_set(skb, len) do { } while (0)

static inline bool skb_is_nonlinear(const struct sk_buff *skb) { return skb->data_len != 0; }
static inline unsigned int skb_headlen(const struct sk_buff *skb) { return skb->len - skb->data_len; }
static inline unsigned int skb_pagelen(const struct sk_buff *skb)
{ unsigned int i, len = 0; for (i = 0; i < skb_shinfo(skb)->nr_frags; i++) len += skb_shinfo(skb)->frags[i].len; return len + skb_headlen(skb); }
static inline unsigned char *skb_tail_pointer(const struct sk_buff *skb) { return skb->tail; }
static inline unsigned char *skb_end_pointer(const struct sk_buff *skb) { return skb->end; }
static inline unsigned int skb_end_offset(const struct sk_buff *skb) { return (unsigned int)(skb->end - skb->head); }
static inline unsigned int skb_headroom(const struct sk_buff *skb) { return (unsigned int)(skb->data - skb->head); }
static inline int skb_tailroom(const struct sk_buff *skb) { return skb_is_nonlinear(skb) ? 0 : (int)(skb->end - skb->tail); }
static inline void skb_reserve(struct sk_buff *skb, int len) { skb->data += len; skb->tail += len; }
static inline void skb_reset_tail_pointer(struct sk_buff *skb) { skb->tail = skb->data; }
static inline void skb_set_tail_pointer(struct sk_buff *skb, int offset) { skb->tail = skb->data + offset; }
void *skb_put(struct sk_buff *skb, unsigned int len);
#define __skb_put skb_put
static inline void *skb_put_data(struct sk_buff *skb, const void *data, unsigned int len)
{ void *at = skb_put(skb, len); memcpy(at, data, len); return at; }
#define __skb_put_data skb_put_data
static inline void *skb_put_zero(struct sk_buff *skb, unsigned int len)
{ void *at = skb_put(skb, len); memset(at, 0, len); return at; }
#define __skb_put_zero skb_put_zero
static inline void skb_put_u8(struct sk_buff *skb, u8 v) { *(u8 *)skb_put(skb, 1) = v; }
void *skb_push(struct sk_buff *skb, unsigned int len);
#define __skb_push skb_push
void *skb_pull(struct sk_buff *skb, unsigned int len);
static inline void *__skb_pull(struct sk_buff *skb, unsigned int len) { skb->len -= len; return skb->data += len; }
void *__pskb_pull_tail(struct sk_buff *skb, int delta);
static inline bool pskb_may_pull(struct sk_buff *skb, unsigned int len)
{ if (len <= skb_headlen(skb)) return true; if (len > skb->len) return false; return __pskb_pull_tail(skb, len - skb_headlen(skb)) != NULL; }
#define skb_pull_inline __skb_pull
void skb_trim(struct sk_buff *skb, unsigned int len);
#define __skb_trim skb_trim
int pskb_trim(struct sk_buff *skb, unsigned int len);
#define __pskb_trim pskb_trim
int skb_pad(struct sk_buff *skb, int pad);
int __skb_put_padto(struct sk_buff *skb, unsigned int len, bool free_on_error);
#define skb_put_padto(skb, len) __skb_put_padto(skb, len, true)
#define skb_padto(skb, len) ((skb)->len >= (len) ? 0 : skb_pad(skb, (len) - (skb)->len))
#define eth_skb_pad(skb) skb_put_padto(skb, ETH_ZLEN)
int skb_copy_bits(const struct sk_buff *skb, int offset, void *to, int len);
#define skb_copy_from_linear_data(skb, to, len) memcpy(to, (skb)->data, len)
#define skb_copy_from_linear_data_offset(skb, off, to, len) memcpy(to, (skb)->data + (off), len)
#define skb_copy_to_linear_data(skb, from, len) memcpy((skb)->data, from, len)
#define skb_copy_to_linear_data_offset(skb, off, from, len) memcpy((skb)->data + (off), from, len)
#define skb_header_pointer(skb, off, len, buf) \
	((off) + (len) <= skb_headlen(skb) ? (void *)((skb)->data + (off)) : (skb_copy_bits(skb, off, buf, len) < 0 ? NULL : (void *)(buf)))

#define skb_mac_header(skb) ((skb)->head + (skb)->mac_header)
#define skb_network_header(skb) ((skb)->head + (skb)->network_header)
#define skb_transport_header(skb) ((skb)->head + (skb)->transport_header)
#define skb_mac_header_was_set(skb) ((skb)->mac_header != (u16)~0U)
#define skb_reset_mac_header(skb) ((skb)->mac_header = (u16)((skb)->data - (skb)->head))
#define skb_reset_network_header(skb) ((skb)->network_header = (u16)((skb)->data - (skb)->head))
#define skb_reset_transport_header(skb) ((skb)->transport_header = (u16)((skb)->data - (skb)->head))
#define skb_set_mac_header(skb, off) ((skb)->mac_header = (u16)((skb)->data - (skb)->head + (off)))
#define skb_set_network_header(skb, off) ((skb)->network_header = (u16)((skb)->data - (skb)->head + (off)))
#define skb_set_transport_header(skb, off) ((skb)->transport_header = (u16)((skb)->data - (skb)->head + (off)))
#define skb_reset_mac_len(skb) ((skb)->mac_len = (skb)->network_header - (skb)->mac_header)
#define skb_mac_offset(skb) ((int)(skb_mac_header(skb) - (skb)->data))
#define skb_network_offset(skb) ((int)(skb_network_header(skb) - (skb)->data))
#define skb_transport_offset(skb) ((int)(skb_transport_header(skb) - (skb)->data))
#define skb_network_header_len(skb) ((skb)->transport_header - (skb)->network_header)
#define skb_mac_header_len(skb) ((skb)->network_header - (skb)->mac_header)
#define skb_checksum_start_offset(skb) ((int)((skb)->csum_start - skb_headroom(skb)))
#define skb_checksum_start(skb) ((skb)->head + (skb)->csum_start)
#define eth_hdr(skb) ((struct ethhdr *)skb_mac_header(skb))
#define vlan_eth_hdr(skb) ((struct vlan_ethhdr *)skb_mac_header(skb))
#define ip_hdr(skb) ((struct iphdr *)skb_network_header(skb))
#define ipv6_hdr(skb) ((struct ipv6hdr *)skb_network_header(skb))
#define tcp_hdr(skb) ((struct tcphdr *)skb_transport_header(skb))
#define udp_hdr(skb) ((struct udphdr *)skb_transport_header(skb))
#define icmp_hdr(skb) ((struct icmphdr *)skb_transport_header(skb))
#define ip_hdrlen(skb) (ip_hdr(skb)->ihl * 4)
#define tcp_hdrlen(skb) (tcp_hdr(skb)->doff * 4)
#define tcp_optlen(skb) ((tcp_hdr(skb)->doff - 5) * 4)
#define inner_ip_hdr(skb) ip_hdr(skb)
#define inner_tcp_hdr(skb) tcp_hdr(skb)
#define skb_inner_network_offset(skb) skb_network_offset(skb)
#define skb_inner_transport_offset(skb) skb_transport_offset(skb)
#define skb_tcp_all_headers(skb) (skb_transport_offset(skb) + tcp_hdrlen(skb))
#define skb_is_gso(skb) (skb_shinfo(skb)->gso_size != 0)
#define skb_is_gso_v6(skb) ((skb_shinfo(skb)->gso_type & SKB_GSO_TCPV6) != 0)
#define skb_is_gso_tcp(skb) ((skb_shinfo(skb)->gso_type & (SKB_GSO_TCPV4 | SKB_GSO_TCPV6)) != 0)
#define skb_csum_is_sctp(skb) 0
#define ipv6_ext_hdr(nexthdr) ((nexthdr) == 0 || (nexthdr) == 43 || (nexthdr) == 44 || (nexthdr) == 60 || (nexthdr) == 51)
int ipv6_skip_exthdr(const struct sk_buff *skb, int start, u8 *nexthdrp, __be16 *frag_offp);
static inline void tcp_v6_gso_csum_prep(struct sk_buff *skb)
{ struct ipv6hdr *ip6 = ipv6_hdr(skb); ip6->payload_len = 0; tcp_hdr(skb)->check = ~csum_ipv6_magic(&ip6->saddr, &ip6->daddr, 0, IPPROTO_TCP, 0); }

static inline unsigned int skb_frag_size(const skb_frag_t *frag) { return frag->len; }
static inline void skb_frag_size_set(skb_frag_t *frag, unsigned int size) { frag->len = size; }
static inline void skb_frag_size_add(skb_frag_t *frag, int delta) { frag->len += delta; }
static inline void skb_frag_size_sub(skb_frag_t *frag, int delta) { frag->len -= delta; }
static inline unsigned int skb_frag_off(const skb_frag_t *frag) { return frag->offset; }
static inline void skb_frag_off_set(skb_frag_t *frag, unsigned int off) { frag->offset = off; }
static inline void skb_frag_off_add(skb_frag_t *frag, int delta) { frag->offset += delta; }
static inline struct page *skb_frag_page(const skb_frag_t *frag) { return frag->netmem; }
static inline void *skb_frag_address(const skb_frag_t *frag) { return (u8 *)page_address(frag->netmem) + frag->offset; }
#define skb_frag_address_safe skb_frag_address
#define skb_frag_ref(skb, i) get_page(skb_frag_page(&skb_shinfo(skb)->frags[i]))
#define skb_frag_unref(skb, i, recycle) put_page(skb_frag_page(&skb_shinfo(skb)->frags[i]))
#define __skb_frag_unref(frag, recycle) put_page(skb_frag_page(frag))
static inline void __skb_fill_page_desc(struct sk_buff *skb, int i, struct page *page, int off, int size)
{ skb_frag_t *frag = &skb_shinfo(skb)->frags[i]; frag->netmem = page; frag->offset = off; frag->len = size; }
static inline void skb_fill_page_desc(struct sk_buff *skb, int i, struct page *page, int off, int size)
{ __skb_fill_page_desc(skb, i, page, off, size); skb_shinfo(skb)->nr_frags = i + 1; }
#define skb_fill_page_desc_noacc skb_fill_page_desc
void skb_add_rx_frag(struct sk_buff *skb, int i, struct page *page, int off, int size, unsigned int truesize);
#define skb_coalesce_rx_frag(skb, i, size, truesize) do { skb_frag_size_add(&skb_shinfo(skb)->frags[i], size); \
	(skb)->len += (size); (skb)->data_len += (size); (skb)->truesize += (truesize); } while (0)
#define skb_frag_dma_map(dev, frag, offset, size, dir) \
	dma_map_page(dev, skb_frag_page(frag), skb_frag_off(frag) + (offset), size, dir)
#define skb_frag_foreach_page(...) for (;;) break

/* Queues of sk_buffs (the host uses them for its own lists only). */
static inline void skb_queue_head_init(struct sk_buff_head *l) { l->next = l->prev = (struct sk_buff *)l; l->qlen = 0; }
#define __skb_queue_head_init skb_queue_head_init
static inline u32 skb_queue_len(const struct sk_buff_head *l) { return l->qlen; }
static inline int skb_queue_empty(const struct sk_buff_head *l) { return l->next == (const struct sk_buff *)l; }
static inline void __skb_queue_tail(struct sk_buff_head *l, struct sk_buff *s)
{ struct sk_buff *prev = l->prev; s->next = (struct sk_buff *)l; s->prev = prev; prev->next = s; l->prev = s; l->qlen++; }
#define skb_queue_tail __skb_queue_tail
static inline struct sk_buff *__skb_dequeue(struct sk_buff_head *l)
{ struct sk_buff *s = l->next; if (s == (struct sk_buff *)l) return NULL; l->next = s->next; s->next->prev = (struct sk_buff *)l; s->next = s->prev = NULL; l->qlen--; return s; }
#define skb_dequeue __skb_dequeue
#define skb_queue_purge(l) do { struct sk_buff *__s; while ((__s = __skb_dequeue(l))) kfree_skb(__s); } while (0)
#define __skb_queue_purge skb_queue_purge
#define skb_peek(l) (skb_queue_empty(l) ? NULL : (l)->next)
#define skb_queue_walk(queue, skb) for (skb = (queue)->next; skb != (struct sk_buff *)(queue); skb = skb->next)
#define skb_queue_walk_safe(queue, skb, tmp) \
	for (skb = (queue)->next, tmp = skb->next; skb != (struct sk_buff *)(queue); skb = tmp, tmp = skb->next)
#define skb_list_walk_safe(first, skb, next_skb) \
	for ((skb) = (first), (next_skb) = (skb) ? (skb)->next : NULL; (skb); (skb) = (next_skb), (next_skb) = (skb) ? (skb)->next : NULL)
#define skb_mark_not_on_list(skb) ((skb)->next = NULL)

/* VLAN tags carried beside the frame (hardware acceleration). */
static inline void __vlan_hwaccel_put_tag(struct sk_buff *skb, __be16 proto, u16 tci)
{ skb->vlan_proto = proto; skb->vlan_tci = tci; skb->ldh_vlan_present = 1; }
#define __vlan_hwaccel_clear_tag(skb) ((skb)->ldh_vlan_present = 0)
#define skb_vlan_tag_present(skb) ((skb)->ldh_vlan_present)
#define skb_vlan_tag_get(skb) ((skb)->vlan_tci)
#define skb_vlan_tag_get_id(skb) ((skb)->vlan_tci & VLAN_VID_MASK)
#define skb_vlan_tag_get_prio(skb) (((skb)->vlan_tci & VLAN_PRIO_MASK) >> VLAN_PRIO_SHIFT)
#define skb_vlan_tagged(skb) (skb_vlan_tag_present(skb) || eth_type_vlan((skb)->protocol))
#define eth_type_vlan(t) ((t) == htons(ETH_P_8021Q) || (t) == htons(ETH_P_8021AD))
static inline __be16 vlan_get_protocol(const struct sk_buff *skb)
{
	const struct ethhdr *eth = (const struct ethhdr *)skb->data;
	if (eth_type_vlan(skb->protocol) && skb_headlen(skb) >= VLAN_ETH_HLEN)
		return ((const struct vlan_ethhdr *)skb->data)->h_vlan_encapsulated_proto;
	(void)eth;
	return skb->protocol;
}
#define vlan_dev_real_dev(dev) (dev)
#define is_vlan_dev(dev) false

/* ---- Addresses ------------------------------------------------------------------ */

static inline bool is_zero_ether_addr(const u8 *a) { return (a[0] | a[1] | a[2] | a[3] | a[4] | a[5]) == 0; }
static inline bool is_multicast_ether_addr(const u8 *a) { return (a[0] & 1) != 0; }
static inline bool is_local_ether_addr(const u8 *a) { return (a[0] & 2) != 0; }
static inline bool is_broadcast_ether_addr(const u8 *a) { return (a[0] & a[1] & a[2] & a[3] & a[4] & a[5]) == 0xff; }
static inline bool is_unicast_ether_addr(const u8 *a) { return !is_multicast_ether_addr(a); }
static inline bool is_valid_ether_addr(const u8 *a) { return !is_multicast_ether_addr(a) && !is_zero_ether_addr(a); }
static inline bool is_link_local_ether_addr(const u8 *a) { return a[0] == 0x01 && a[1] == 0x80 && a[2] == 0xc2 && a[3] == 0 && a[4] == 0 && (a[5] & 0xf0) == 0; }
static inline void ether_addr_copy(u8 *dst, const u8 *src) { memcpy(dst, src, ETH_ALEN); }
static inline bool ether_addr_equal(const u8 *a, const u8 *b) { return memcmp(a, b, ETH_ALEN) == 0; }
#define ether_addr_equal_unaligned ether_addr_equal
#define ether_addr_equal_64bits ether_addr_equal
static inline void eth_zero_addr(u8 *a) { memset(a, 0, ETH_ALEN); }
static inline void eth_broadcast_addr(u8 *a) { memset(a, 0xff, ETH_ALEN); }
void eth_random_addr(u8 *addr);
#define random_ether_addr eth_random_addr
static inline u64 ether_addr_to_u64(const u8 *a) { u64 v = 0; int i; for (i = 0; i < ETH_ALEN; i++) v = (v << 8) | a[i]; return v; }
static inline void u64_to_ether_addr(u64 v, u8 *a) { int i; for (i = ETH_ALEN - 1; i >= 0; i--) { a[i] = (u8)v; v >>= 8; } }
static inline void eth_addr_dec(u8 *a) { u64_to_ether_addr(ether_addr_to_u64(a) - 1, a); }
static inline void eth_addr_inc(u8 *a) { u64_to_ether_addr(ether_addr_to_u64(a) + 1, a); }

/* ---- net_device ------------------------------------------------------------------ */

typedef u64 netdev_features_t;
enum {
	NETIF_F_SG_BIT, NETIF_F_IP_CSUM_BIT, __UNUSED_NETIF_F_1, NETIF_F_HW_CSUM_BIT, NETIF_F_IPV6_CSUM_BIT,
	NETIF_F_HIGHDMA_BIT, NETIF_F_FRAGLIST_BIT, NETIF_F_HW_VLAN_CTAG_TX_BIT, NETIF_F_HW_VLAN_CTAG_RX_BIT,
	NETIF_F_HW_VLAN_CTAG_FILTER_BIT, NETIF_F_VLAN_CHALLENGED_BIT, NETIF_F_GSO_BIT, __UNUSED_NETIF_F_12,
	__UNUSED_NETIF_F_13, NETIF_F_GRO_BIT, NETIF_F_LRO_BIT,
	NETIF_F_TSO_BIT, NETIF_F_GSO_ROBUST_BIT, NETIF_F_TSO_ECN_BIT, NETIF_F_TSO_MANGLEID_BIT, NETIF_F_TSO6_BIT,
	NETIF_F_FSO_BIT, NETIF_F_GSO_GRE_BIT, NETIF_F_GSO_GRE_CSUM_BIT, NETIF_F_GSO_IPXIP4_BIT,
	NETIF_F_GSO_IPXIP6_BIT, NETIF_F_GSO_UDP_TUNNEL_BIT, NETIF_F_GSO_UDP_TUNNEL_CSUM_BIT,
	NETIF_F_GSO_PARTIAL_BIT, NETIF_F_GSO_TUNNEL_REMCSUM_BIT, NETIF_F_GSO_SCTP_BIT, NETIF_F_GSO_ESP_BIT,
	NETIF_F_GSO_UDP_BIT, NETIF_F_GSO_UDP_L4_BIT, NETIF_F_GSO_FRAGLIST_BIT,
	NETIF_F_FCOE_CRC_BIT, NETIF_F_SCTP_CRC_BIT, __UNUSED_NETIF_F_37, NETIF_F_NTUPLE_BIT, NETIF_F_RXHASH_BIT,
	NETIF_F_RXCSUM_BIT, NETIF_F_NOCACHE_COPY_BIT, NETIF_F_LOOPBACK_BIT, NETIF_F_RXFCS_BIT, NETIF_F_RXALL_BIT,
	NETIF_F_HW_VLAN_STAG_TX_BIT, NETIF_F_HW_VLAN_STAG_RX_BIT, NETIF_F_HW_VLAN_STAG_FILTER_BIT,
	NETIF_F_HW_L2FW_DOFFLOAD_BIT, NETIF_F_HW_TC_BIT, NETIF_F_HW_ESP_BIT, NETIF_F_HW_ESP_TX_CSUM_BIT,
	NETIF_F_RX_UDP_TUNNEL_PORT_BIT, NETIF_F_HW_TLS_TX_BIT, NETIF_F_HW_TLS_RX_BIT, NETIF_F_GRO_HW_BIT,
	NETIF_F_HW_TLS_RECORD_BIT, NETIF_F_GRO_FRAGLIST_BIT, NETIF_F_HW_MACSEC_BIT, NETIF_F_GRO_UDP_FWD_BIT,
	NETIF_F_HW_HSR_TAG_INS_BIT, NETIF_F_HW_HSR_TAG_RM_BIT, NETIF_F_HW_HSR_FWD_BIT, NETIF_F_HW_HSR_DUP_BIT,
	NETDEV_FEATURE_COUNT
};
#define __NETIF_F(name) ((netdev_features_t)1 << (NETIF_F_##name##_BIT))
#define NETIF_F_SG __NETIF_F(SG)
#define NETIF_F_IP_CSUM __NETIF_F(IP_CSUM)
#define NETIF_F_HW_CSUM __NETIF_F(HW_CSUM)
#define NETIF_F_IPV6_CSUM __NETIF_F(IPV6_CSUM)
#define NETIF_F_HIGHDMA __NETIF_F(HIGHDMA)
#define NETIF_F_FRAGLIST __NETIF_F(FRAGLIST)
#define NETIF_F_HW_VLAN_CTAG_TX __NETIF_F(HW_VLAN_CTAG_TX)
#define NETIF_F_HW_VLAN_CTAG_RX __NETIF_F(HW_VLAN_CTAG_RX)
#define NETIF_F_HW_VLAN_CTAG_FILTER __NETIF_F(HW_VLAN_CTAG_FILTER)
#define NETIF_F_VLAN_CHALLENGED __NETIF_F(VLAN_CHALLENGED)
#define NETIF_F_GSO __NETIF_F(GSO)
#define NETIF_F_GRO __NETIF_F(GRO)
#define NETIF_F_LRO __NETIF_F(LRO)
#define NETIF_F_TSO __NETIF_F(TSO)
#define NETIF_F_GSO_ROBUST __NETIF_F(GSO_ROBUST)
#define NETIF_F_TSO_ECN __NETIF_F(TSO_ECN)
#define NETIF_F_TSO_MANGLEID __NETIF_F(TSO_MANGLEID)
#define NETIF_F_TSO6 __NETIF_F(TSO6)
#define NETIF_F_FSO __NETIF_F(FSO)
#define NETIF_F_GSO_GRE __NETIF_F(GSO_GRE)
#define NETIF_F_GSO_GRE_CSUM __NETIF_F(GSO_GRE_CSUM)
#define NETIF_F_GSO_IPXIP4 __NETIF_F(GSO_IPXIP4)
#define NETIF_F_GSO_IPXIP6 __NETIF_F(GSO_IPXIP6)
#define NETIF_F_GSO_UDP_TUNNEL __NETIF_F(GSO_UDP_TUNNEL)
#define NETIF_F_GSO_UDP_TUNNEL_CSUM __NETIF_F(GSO_UDP_TUNNEL_CSUM)
#define NETIF_F_GSO_PARTIAL __NETIF_F(GSO_PARTIAL)
#define NETIF_F_GSO_TUNNEL_REMCSUM __NETIF_F(GSO_TUNNEL_REMCSUM)
#define NETIF_F_GSO_SCTP __NETIF_F(GSO_SCTP)
#define NETIF_F_GSO_ESP __NETIF_F(GSO_ESP)
#define NETIF_F_GSO_UDP __NETIF_F(GSO_UDP)
#define NETIF_F_GSO_UDP_L4 __NETIF_F(GSO_UDP_L4)
#define NETIF_F_GSO_FRAGLIST __NETIF_F(GSO_FRAGLIST)
#define NETIF_F_FCOE_CRC __NETIF_F(FCOE_CRC)
#define NETIF_F_SCTP_CRC __NETIF_F(SCTP_CRC)
#define NETIF_F_NTUPLE __NETIF_F(NTUPLE)
#define NETIF_F_RXHASH __NETIF_F(RXHASH)
#define NETIF_F_RXCSUM __NETIF_F(RXCSUM)
#define NETIF_F_NOCACHE_COPY __NETIF_F(NOCACHE_COPY)
#define NETIF_F_LOOPBACK __NETIF_F(LOOPBACK)
#define NETIF_F_RXFCS __NETIF_F(RXFCS)
#define NETIF_F_RXALL __NETIF_F(RXALL)
#define NETIF_F_HW_VLAN_STAG_TX __NETIF_F(HW_VLAN_STAG_TX)
#define NETIF_F_HW_VLAN_STAG_RX __NETIF_F(HW_VLAN_STAG_RX)
#define NETIF_F_HW_VLAN_STAG_FILTER __NETIF_F(HW_VLAN_STAG_FILTER)
#define NETIF_F_HW_L2FW_DOFFLOAD __NETIF_F(HW_L2FW_DOFFLOAD)
#define NETIF_F_HW_TC __NETIF_F(HW_TC)
#define NETIF_F_HW_ESP __NETIF_F(HW_ESP)
#define NETIF_F_HW_ESP_TX_CSUM __NETIF_F(HW_ESP_TX_CSUM)
#define NETIF_F_RX_UDP_TUNNEL_PORT __NETIF_F(RX_UDP_TUNNEL_PORT)
#define NETIF_F_HW_TLS_TX __NETIF_F(HW_TLS_TX)
#define NETIF_F_HW_TLS_RX __NETIF_F(HW_TLS_RX)
#define NETIF_F_GRO_HW __NETIF_F(GRO_HW)
#define NETIF_F_HW_TLS_RECORD __NETIF_F(HW_TLS_RECORD)
#define NETIF_F_GRO_FRAGLIST __NETIF_F(GRO_FRAGLIST)
#define NETIF_F_HW_MACSEC __NETIF_F(HW_MACSEC)
#define NETIF_F_GRO_UDP_FWD __NETIF_F(GRO_UDP_FWD)
#define NETIF_F_CSUM_MASK (NETIF_F_IP_CSUM | NETIF_F_IPV6_CSUM | NETIF_F_HW_CSUM)
#define NETIF_F_ALL_TSO (NETIF_F_TSO | NETIF_F_TSO6 | NETIF_F_TSO_ECN | NETIF_F_TSO_MANGLEID)
#define NETIF_F_ALL_CSUM NETIF_F_CSUM_MASK
#define NETIF_F_GSO_SOFTWARE (NETIF_F_ALL_TSO | NETIF_F_GSO_SCTP | NETIF_F_GSO_UDP_L4 | NETIF_F_GSO_FRAGLIST)
#define NETIF_F_GSO_ENCAP_ALL (NETIF_F_GSO_GRE | NETIF_F_GSO_GRE_CSUM | NETIF_F_GSO_IPXIP4 | NETIF_F_GSO_IPXIP6 | \
	NETIF_F_GSO_UDP_TUNNEL | NETIF_F_GSO_UDP_TUNNEL_CSUM)
#define NETIF_F_ALL_FCOE (NETIF_F_FCOE_CRC | NETIF_F_FSO)
#define NETIF_F_UPPER_DISABLES NETIF_F_LRO
#define NETIF_F_SOFT_FEATURES (NETIF_F_GSO | NETIF_F_GRO)
#define NETIF_F_VLAN_FEATURES (NETIF_F_HW_VLAN_CTAG_FILTER | NETIF_F_HW_VLAN_CTAG_RX | NETIF_F_HW_VLAN_CTAG_TX)

enum net_device_flags {
	IFF_UP = 1 << 0, IFF_BROADCAST = 1 << 1, IFF_DEBUG = 1 << 2, IFF_LOOPBACK = 1 << 3,
	IFF_POINTOPOINT = 1 << 4, IFF_NOTRAILERS = 1 << 5, IFF_RUNNING = 1 << 6, IFF_NOARP = 1 << 7,
	IFF_PROMISC = 1 << 8, IFF_ALLMULTI = 1 << 9, IFF_MASTER = 1 << 10, IFF_SLAVE = 1 << 11,
	IFF_MULTICAST = 1 << 12, IFF_PORTSEL = 1 << 13, IFF_AUTOMEDIA = 1 << 14, IFF_DYNAMIC = 1 << 15,
};
enum netdev_priv_flags {
	IFF_802_1Q_VLAN = 1 << 0, IFF_EBRIDGE = 1 << 1, IFF_BONDING = 1 << 2, IFF_ISATAP = 1 << 3,
	IFF_WAN_HDLC = 1 << 4, IFF_XMIT_DST_RELEASE = 1 << 5, IFF_DONT_BRIDGE = 1 << 6,
	IFF_DISABLE_NETPOLL = 1 << 7, IFF_MACVLAN_PORT = 1 << 8, IFF_BRIDGE_PORT = 1 << 9,
	IFF_OVS_DATAPATH = 1 << 10, IFF_TX_SKB_SHARING = 1 << 11, IFF_UNICAST_FLT = 1 << 12,
	IFF_TEAM_PORT = 1 << 13, IFF_SUPP_NOFCS = 1 << 14, IFF_LIVE_ADDR_CHANGE = 1 << 15,
	IFF_MACVLAN = 1 << 16, IFF_XMIT_DST_RELEASE_PERM = 1 << 17, IFF_L3MDEV_MASTER = 1 << 18,
	IFF_NO_QUEUE = 1 << 19, IFF_OPENVSWITCH = 1 << 20, IFF_L3MDEV_SLAVE = 1 << 21, IFF_TEAM = 1 << 22,
	IFF_RXFH_CONFIGURED = 1 << 23, IFF_PHONY_HEADROOM = 1 << 24, IFF_MACSEC = 1 << 25,
	IFF_NO_RX_HANDLER = 1 << 26, IFF_FAILOVER = 1 << 27, IFF_FAILOVER_SLAVE = 1 << 28,
	IFF_L3MDEV_RX_HANDLER = 1 << 29, IFF_NO_ADDRCONF = 1 << 30, IFF_TX_SKB_NO_LINEAR = 1U << 31,
};
#define IFF_ECHO (1 << 18)
#define IFF_LOWER_UP (1 << 16)

typedef enum netdev_tx { __NETDEV_TX_MIN = -100, NETDEV_TX_OK = 0x00, NETDEV_TX_BUSY = 0x10 } netdev_tx_t;
typedef enum gro_result { GRO_MERGED, GRO_MERGED_FREE, GRO_HELD, GRO_NORMAL, GRO_CONSUMED } gro_result_t;
#define NET_RX_SUCCESS 0
#define NET_RX_DROP 1
#define NET_XMIT_SUCCESS 0x00
#define NET_XMIT_DROP 0x01

enum {
	NETIF_MSG_DRV = 0x0001, NETIF_MSG_PROBE = 0x0002, NETIF_MSG_LINK = 0x0004, NETIF_MSG_TIMER = 0x0008,
	NETIF_MSG_IFDOWN = 0x0010, NETIF_MSG_IFUP = 0x0020, NETIF_MSG_RX_ERR = 0x0040, NETIF_MSG_TX_ERR = 0x0080,
	NETIF_MSG_TX_QUEUED = 0x0100, NETIF_MSG_INTR = 0x0200, NETIF_MSG_TX_DONE = 0x0400,
	NETIF_MSG_RX_STATUS = 0x0800, NETIF_MSG_PKTDATA = 0x1000, NETIF_MSG_HW = 0x2000, NETIF_MSG_WOL = 0x4000,
};
#define netif_msg_drv(p) ((p)->msg_enable & NETIF_MSG_DRV)
#define netif_msg_probe(p) ((p)->msg_enable & NETIF_MSG_PROBE)
#define netif_msg_link(p) ((p)->msg_enable & NETIF_MSG_LINK)
#define netif_msg_timer(p) ((p)->msg_enable & NETIF_MSG_TIMER)
#define netif_msg_ifdown(p) ((p)->msg_enable & NETIF_MSG_IFDOWN)
#define netif_msg_ifup(p) ((p)->msg_enable & NETIF_MSG_IFUP)
#define netif_msg_rx_err(p) ((p)->msg_enable & NETIF_MSG_RX_ERR)
#define netif_msg_tx_err(p) ((p)->msg_enable & NETIF_MSG_TX_ERR)
#define netif_msg_tx_queued(p) ((p)->msg_enable & NETIF_MSG_TX_QUEUED)
#define netif_msg_intr(p) ((p)->msg_enable & NETIF_MSG_INTR)
#define netif_msg_tx_done(p) ((p)->msg_enable & NETIF_MSG_TX_DONE)
#define netif_msg_rx_status(p) ((p)->msg_enable & NETIF_MSG_RX_STATUS)
#define netif_msg_pktdata(p) ((p)->msg_enable & NETIF_MSG_PKTDATA)
#define netif_msg_hw(p) ((p)->msg_enable & NETIF_MSG_HW)
#define netif_msg_wol(p) ((p)->msg_enable & NETIF_MSG_WOL)
static inline u32 netif_msg_init(int debug_value, int default_msg_enable_bits)
{
	if (debug_value < 0 || debug_value >= (int)(sizeof(u32) * 8))
		return default_msg_enable_bits;
	if (debug_value == 0)
		return 0;
	return (1U << debug_value) - 1;
}

struct net_device_stats {
	unsigned long rx_packets, tx_packets, rx_bytes, tx_bytes, rx_errors, tx_errors, rx_dropped, tx_dropped,
		multicast, collisions, rx_length_errors, rx_over_errors, rx_crc_errors, rx_frame_errors,
		rx_fifo_errors, rx_missed_errors, tx_aborted_errors, tx_carrier_errors, tx_fifo_errors,
		tx_heartbeat_errors, tx_window_errors, rx_compressed, tx_compressed;
};
struct rtnl_link_stats64 {
	u64 rx_packets, tx_packets, rx_bytes, tx_bytes, rx_errors, tx_errors, rx_dropped, tx_dropped,
		multicast, collisions, rx_length_errors, rx_over_errors, rx_crc_errors, rx_frame_errors,
		rx_fifo_errors, rx_missed_errors, tx_aborted_errors, tx_carrier_errors, tx_fifo_errors,
		tx_heartbeat_errors, tx_window_errors, rx_compressed, tx_compressed, rx_nohandler, rx_otherhost_dropped;
};
struct u64_stats_sync { int unused; };
#define u64_stats_init(s) do { } while (0)
#define u64_stats_update_begin(s) do { } while (0)
#define u64_stats_update_end(s) do { } while (0)
#define u64_stats_fetch_begin(s) 0
#define u64_stats_fetch_retry(s, start) false
typedef struct { u64 v; } u64_stats_t;
#define u64_stats_read(p) ((p)->v)
#define u64_stats_add(p, val) ((p)->v += (val))
#define u64_stats_inc(p) ((p)->v++)
#define u64_stats_set(p, val) ((p)->v = (val))

struct netdev_hw_addr {
	struct list_head list;
	unsigned char addr[MAX_ADDR_LEN];
	unsigned char type;
	bool global_use;
	int sync_cnt;
	int refcount;
	int synced;
};
struct netdev_hw_addr_list { struct list_head list; int count; };
#define netdev_hw_addr_list_count(l) ((l)->count)
#define netdev_hw_addr_list_empty(l) ((l)->count == 0)
#define netdev_hw_addr_list_for_each(ha, l) list_for_each_entry(ha, &(l)->list, list)
#define netdev_uc_count(dev) netdev_hw_addr_list_count(&(dev)->uc)
#define netdev_uc_empty(dev) netdev_hw_addr_list_empty(&(dev)->uc)
#define netdev_for_each_uc_addr(ha, dev) netdev_hw_addr_list_for_each(ha, &(dev)->uc)
#define netdev_mc_count(dev) netdev_hw_addr_list_count(&(dev)->mc)
#define netdev_mc_empty(dev) netdev_hw_addr_list_empty(&(dev)->mc)
#define netdev_for_each_mc_addr(ha, dev) netdev_hw_addr_list_for_each(ha, &(dev)->mc)
#define __dev_uc_sync(dev, sync, unsync) 0
#define __dev_mc_sync(dev, sync, unsync) 0
#define __dev_uc_unsync(dev, unsync) do { } while (0)
#define __dev_mc_unsync(dev, unsync) do { } while (0)

enum netdev_queue_state_t { __QUEUE_STATE_DRV_XOFF, __QUEUE_STATE_STACK_XOFF, __QUEUE_STATE_FROZEN };
struct netdev_queue {
	struct net_device *dev;
	unsigned long state;
	unsigned long trans_start;
	unsigned long ldh_stopped_at;
	unsigned int ldh_inflight;
	spinlock_t _xmit_lock;
	int xmit_lock_owner;
};

struct napi_struct {
	struct list_head poll_list;
	unsigned long state;
	int weight;
	int (*poll)(struct napi_struct *napi, int budget);
	struct net_device *dev;
	struct list_head dev_list;
	struct sk_buff *skb;
	int defer_hard_irqs_count;
	unsigned int napi_id;
	int irq;
};
enum {
	NAPI_STATE_SCHED, NAPI_STATE_MISSED, NAPI_STATE_DISABLE, NAPI_STATE_NPSVC, NAPI_STATE_LISTED,
	NAPI_STATE_NO_BUSY_POLL, NAPI_STATE_IN_BUSY_POLL, NAPI_STATE_PREFER_BUSY_POLL, NAPI_STATE_THREADED,
	NAPI_STATE_SCHED_THREADED,
};
#define NAPI_POLL_WEIGHT 64

struct net_device_ops;
struct ethtool_ops;
struct header_ops;
struct phy_device;
struct sfp_bus;
struct bpf_prog;
struct netdev_bpf;
struct xdp_frame;
struct ifla_vf_info;
struct ndmsg;
struct nlattr;
struct ifla_vf_stats;
struct kernel_hwtstamp_config;
struct netdev_phys_item_id;
struct tc_to_netdev;
enum tc_setup_type {
	TC_QUERY_CAPS, TC_SETUP_QDISC_MQPRIO, TC_SETUP_CLSU32, TC_SETUP_CLSFLOWER, TC_SETUP_CLSMATCHALL,
	TC_SETUP_CLSBPF, TC_SETUP_BLOCK, TC_SETUP_QDISC_CBS, TC_SETUP_QDISC_RED, TC_SETUP_QDISC_PRIO,
	TC_SETUP_QDISC_MQ, TC_SETUP_QDISC_ETF, TC_SETUP_ROOT_QDISC, TC_SETUP_QDISC_GRED, TC_SETUP_QDISC_TAPRIO,
	TC_SETUP_FT, TC_SETUP_QDISC_ETS, TC_SETUP_QDISC_TBF, TC_SETUP_QDISC_FIFO, TC_SETUP_QDISC_HTB, TC_SETUP_ACT,
};

enum netdev_reg_state { NETREG_UNINITIALIZED = 0, NETREG_REGISTERED, NETREG_UNREGISTERING, NETREG_UNREGISTERED, NETREG_RELEASED, NETREG_DUMMY };
enum netdev_state_t { __LINK_STATE_START, __LINK_STATE_PRESENT, __LINK_STATE_NOCARRIER, __LINK_STATE_LINKWATCH_PENDING, __LINK_STATE_DORMANT, __LINK_STATE_TESTING };

/* ethtool state of an interface (13.12, r8169: dev->ethtool->wol_enabled). An
 * array of one inside net_device, so it needs no allocation. */
struct ethtool_netdev_state { unsigned wol_enabled:1; unsigned module_fw_flash_in_progress:1; };
struct net_device {
	char name[IFNAMSIZ];
	unsigned long state;
	u8 threaded;	/* NAPI in its own thread: asked, not done (one thread) */
	struct list_head dev_list;
	struct list_head napi_list;
	netdev_features_t features;
	netdev_features_t hw_features;
	netdev_features_t wanted_features;
	netdev_features_t vlan_features;
	netdev_features_t hw_enc_features;
	netdev_features_t mpls_features;
	netdev_features_t gso_partial_features;
	unsigned int min_mtu;
	unsigned int max_mtu;
	unsigned short type;
	unsigned char min_header_len;
	unsigned char name_assign_type;
	int ifindex;
	struct net_device_stats stats;
	const struct net_device_ops *netdev_ops;
	const struct ethtool_ops *ethtool_ops;
	const struct header_ops *header_ops;
	unsigned int flags;
	unsigned long long priv_flags;
	unsigned short gflags;
	unsigned short padded;
	unsigned char operstate;
	unsigned char link_mode;
	unsigned char if_port;
	unsigned char dma;
	unsigned int mtu;
	unsigned short needed_headroom;
	unsigned short needed_tailroom;
	unsigned short hard_header_len;
	unsigned char addr_len;
	unsigned char addr_assign_type;
	unsigned char perm_addr[MAX_ADDR_LEN];
	const unsigned char *dev_addr;
	unsigned char broadcast[MAX_ADDR_LEN];
	struct netdev_hw_addr_list uc;
	struct netdev_hw_addr_list mc;
	unsigned int num_tx_queues;
	unsigned int real_num_tx_queues;
	unsigned int num_rx_queues;
	unsigned int real_num_rx_queues;
	struct netdev_queue *_tx;
	unsigned int tx_queue_len;
	int watchdog_timeo;
	unsigned long mem_end;
	unsigned long mem_start;
	unsigned long base_addr;
	int irq;
	unsigned int gso_max_size;
	unsigned int tso_max_size;
	u16 gso_max_segs;
	u16 tso_max_segs;
	unsigned int gso_ipv4_max_size;
	unsigned int gro_max_size;
	struct phy_device *phydev;
	struct sfp_bus *sfp_bus;
	enum netdev_reg_state reg_state;
	bool needs_free_netdev;
	void (*priv_destructor)(struct net_device *dev);
	struct device dev;
	const struct attribute_group *sysfs_groups[4];
	u32 xdp_features;
	struct net_device_core_stats __percpu *core_stats;
	/* Wireless (13.12): the wireless_dev of cfg80211, and what it looks at. */
	struct wireless_dev *ieee80211_ptr;
	bool netns_local;
	void *ml_priv;
	unsigned int min_mtu_wireless;
	struct list_head ldh_wlist;
	u8 pcpu_stat_type;
	struct pcpu_sw_netstats *tstats;
	bool dismantle;
	struct ethtool_netdev_state ethtool[1];
	/* The host's own. */
	unsigned char ldh_dev_addr[MAX_ADDR_LEN];
	void *ldh_priv;
	int ldh_link_reported;
	bool ldh_first_rx;
	bool ldh_first_tx;
	u64 ldh_rx_frames;
	u64 ldh_tx_frames;
};
#define NETDEV_ALIGN 32
static inline void *netdev_priv(const struct net_device *dev) { return dev->ldh_priv; }
#define SET_NETDEV_DEV(net, pdev) ((net)->dev.parent = (pdev))
#define SET_NETDEV_DEVTYPE(net, devtype) do { (void)(devtype); } while (0)
#define NETDEV_NAME_ENUM 1
#define NET_NAME_UNKNOWN 0
#define NET_NAME_ENUM 1
#define NET_NAME_USER 3
#define dev_net(dev) NULL
#define dev_net_set(dev, net) do { } while (0)
#define netdev_lockdep_set_classes(dev) do { } while (0)
#define netif_set_tso_max_size(dev, size) ((dev)->tso_max_size = (size))
#define netif_set_tso_max_segs(dev, segs) ((dev)->tso_max_segs = (segs))
#define netif_set_gso_max_size(dev, size) ((dev)->gso_max_size = (size))
#define netif_set_gso_max_segs(dev, segs) ((dev)->gso_max_segs = (segs))
#define netif_inherit_tso_max(to, from) do { } while (0)
#define netdev_set_default_ethtool_ops(dev, ops) ((dev)->ethtool_ops = (ops))
#define dev_get_tstats64 NULL
#define dev_fetch_sw_netstats(s, stats) do { } while (0)
#define netdev_stats_to_stats64(s64, s) do { (void)(s64); (void)(s); } while (0)

struct net_device_path_ctx;
struct net_device_path;
struct net_device_ops {
	int (*ndo_init)(struct net_device *dev);
	void (*ndo_uninit)(struct net_device *dev);
	int (*ndo_open)(struct net_device *dev);
	int (*ndo_stop)(struct net_device *dev);
	netdev_tx_t (*ndo_start_xmit)(struct sk_buff *skb, struct net_device *dev);
	netdev_features_t (*ndo_features_check)(struct sk_buff *skb, struct net_device *dev, netdev_features_t features);
	u16 (*ndo_select_queue)(struct net_device *dev, struct sk_buff *skb, struct net_device *sb_dev);
	void (*ndo_change_rx_flags)(struct net_device *dev, int flags);
	void (*ndo_set_rx_mode)(struct net_device *dev);
	int (*ndo_set_mac_address)(struct net_device *dev, void *addr);
	int (*ndo_validate_addr)(struct net_device *dev);
	int (*ndo_do_ioctl)(struct net_device *dev, struct ifreq *ifr, int cmd);
	int (*ndo_eth_ioctl)(struct net_device *dev, struct ifreq *ifr, int cmd);
	int (*ndo_siocdevprivate)(struct net_device *dev, struct ifreq *ifr, void __user *data, int cmd);
	int (*ndo_set_config)(struct net_device *dev, struct ifmap *map);
	int (*ndo_change_mtu)(struct net_device *dev, int new_mtu);
	void (*ndo_tx_timeout)(struct net_device *dev, unsigned int txqueue);
	void (*ndo_get_stats64)(struct net_device *dev, struct rtnl_link_stats64 *storage);
	int (*ndo_fill_forward_path)(struct net_device_path_ctx *ctx, struct net_device_path *path);
	bool (*ndo_has_offload_stats)(const struct net_device *dev, int attr_id);
	struct net_device_stats *(*ndo_get_stats)(struct net_device *dev);
	int (*ndo_vlan_rx_add_vid)(struct net_device *dev, __be16 proto, u16 vid);
	int (*ndo_vlan_rx_kill_vid)(struct net_device *dev, __be16 proto, u16 vid);
	void (*ndo_poll_controller)(struct net_device *dev);
	int (*ndo_set_vf_mac)(struct net_device *dev, int queue, u8 *mac);
	int (*ndo_set_vf_vlan)(struct net_device *dev, int queue, u16 vlan, u8 qos, __be16 proto);
	int (*ndo_set_vf_rate)(struct net_device *dev, int vf, int min_tx_rate, int max_tx_rate);
	int (*ndo_set_vf_spoofchk)(struct net_device *dev, int vf, bool setting);
	int (*ndo_set_vf_trust)(struct net_device *dev, int vf, bool setting);
	int (*ndo_get_vf_config)(struct net_device *dev, int vf, struct ifla_vf_info *ivf);
	int (*ndo_set_vf_link_state)(struct net_device *dev, int vf, int link_state);
	int (*ndo_get_vf_stats)(struct net_device *dev, int vf, struct ifla_vf_stats *vf_stats);
	int (*ndo_fdb_add)(struct ndmsg *ndm, struct nlattr *tb[], struct net_device *dev, const unsigned char *addr,
			   u16 vid, u16 flags, struct netlink_ext_ack *extack);
	int (*ndo_fdb_del)(struct ndmsg *ndm, struct nlattr *tb[], struct net_device *dev, const unsigned char *addr,
			   u16 vid, struct netlink_ext_ack *extack);
	int (*ndo_setup_tc)(struct net_device *dev, enum tc_setup_type type, void *type_data);
	netdev_features_t (*ndo_fix_features)(struct net_device *dev, netdev_features_t features);
	int (*ndo_set_features)(struct net_device *dev, netdev_features_t features);
	int (*ndo_set_tx_maxrate)(struct net_device *dev, int queue_index, u32 maxrate);
	int (*ndo_get_phys_port_name)(struct net_device *dev, char *name, size_t len);
	int (*ndo_bpf)(struct net_device *dev, struct netdev_bpf *bpf);
	int (*ndo_xdp_xmit)(struct net_device *dev, int n, struct xdp_frame **xdp, u32 flags);
	int (*ndo_xsk_wakeup)(struct net_device *dev, u32 queue_id, u32 flags);
	int (*ndo_hwtstamp_get)(struct net_device *dev, struct kernel_hwtstamp_config *kernel_config);
	int (*ndo_hwtstamp_set)(struct net_device *dev, struct kernel_hwtstamp_config *kernel_config,
				struct netlink_ext_ack *extack);
};

/* Registration and state (net.c). */
struct net_device *alloc_etherdev_mqs(int sizeof_priv, unsigned int txqs, unsigned int rxqs);
#define alloc_etherdev(sizeof_priv) alloc_etherdev_mqs(sizeof_priv, 1, 1)
#define alloc_etherdev_mq(sizeof_priv, count) alloc_etherdev_mqs(sizeof_priv, count, count)
#define devm_alloc_etherdev_mqs(dev, sizeof_priv, txqs, rxqs) alloc_etherdev_mqs(sizeof_priv, txqs, rxqs)
#define devm_alloc_etherdev(dev, sizeof_priv) alloc_etherdev_mqs(sizeof_priv, 1, 1)
void free_netdev(struct net_device *dev);
int register_netdev(struct net_device *dev);
#define register_netdevice register_netdev
#define devm_register_netdev(d, dev) register_netdev(dev)
void unregister_netdev(struct net_device *dev);
#define unregister_netdevice unregister_netdev
int dev_open(struct net_device *dev, struct netlink_ext_ack *extack);
void dev_close(struct net_device *dev);
void netdev_update_features(struct net_device *dev);
#define netdev_change_features netdev_update_features
#define netdev_features_change(dev) do { } while (0)
int eth_validate_addr(struct net_device *dev);
int eth_mac_addr(struct net_device *dev, void *p);
__be16 eth_type_trans(struct sk_buff *skb, struct net_device *dev);
#define eth_header_parse NULL
#define eth_hw_addr_set(dev, addr) memcpy((dev)->ldh_dev_addr, addr, ETH_ALEN)
#define dev_addr_set(dev, addr) memcpy((dev)->ldh_dev_addr, addr, (dev)->addr_len)
#define dev_addr_mod(dev, off, addr, len) memcpy((dev)->ldh_dev_addr + (off), addr, len)
#define __dev_addr_set(dev, addr, len) memcpy((dev)->ldh_dev_addr, addr, len)
#define eth_hw_addr_gen(dev, base, id) do { u8 __a[ETH_ALEN]; ether_addr_copy(__a, base); \
	u64_to_ether_addr(ether_addr_to_u64(__a) + (id), __a); eth_hw_addr_set(dev, __a); } while (0)
static inline void eth_hw_addr_random(struct net_device *dev)
{ u8 a[ETH_ALEN]; dev->addr_assign_type = 1; eth_random_addr(a); eth_hw_addr_set(dev, a); }
#define NET_ADDR_PERM 0
#define NET_ADDR_RANDOM 1
#define NET_ADDR_SET 3
#define netdev_name(dev) ((dev)->name)
#define netdev_reg_state(dev) ((dev)->reg_state)
#define dev_hold(dev) do { } while (0)
#define dev_put(dev) do { } while (0)
#define netdev_hold(dev, tracker, gfp) do { } while (0)
#define netdev_put(dev, tracker) do { } while (0)
#define call_netdevice_notifiers(ev, dev) 0
#define netdev_state_change(dev) do { } while (0)
#define dev_set_mtu(dev, mtu) 0
#define dev_trans_start(dev) ((dev)->_tx[0].trans_start)
#define dev_mc_add(dev, addr) 0
#define dev_uc_add(dev, addr) 0

void netif_carrier_on(struct net_device *dev);
void netif_carrier_off(struct net_device *dev);
#define netif_carrier_event(dev) do { } while (0)
static inline bool netif_carrier_ok(const struct net_device *dev) { return !test_bit(__LINK_STATE_NOCARRIER, &dev->state); }
static inline bool netif_running(const struct net_device *dev) { return test_bit(__LINK_STATE_START, &dev->state); }
static inline bool netif_device_present(const struct net_device *dev) { return test_bit(__LINK_STATE_PRESENT, &dev->state); }
#define netif_oper_up(dev) (netif_running(dev) && netif_carrier_ok(dev))
#define netif_dormant(dev) 0
#define netif_dormant_on(dev) do { } while (0)
#define netif_dormant_off(dev) do { } while (0)
#define netif_testing_on(dev) do { } while (0)
#define netif_testing_off(dev) do { } while (0)
#define netif_is_rxfh_configured(dev) ((dev)->priv_flags & IFF_RXFH_CONFIGURED)
#define netif_is_bond_slave(dev) false
#define netif_is_macsec(dev) false
#define netif_supports_nofcs(dev) ((dev)->priv_flags & IFF_SUPP_NOFCS)
void netif_device_detach(struct net_device *dev);
void netif_device_attach(struct net_device *dev);

static inline struct netdev_queue *netdev_get_tx_queue(const struct net_device *dev, unsigned int index)
{ return &dev->_tx[index]; }
#define skb_get_tx_queue(dev, skb) netdev_get_tx_queue(dev, skb_get_queue_mapping(skb))
void netif_tx_stop_queue(struct netdev_queue *q);
void netif_tx_wake_queue(struct netdev_queue *q);
#define netif_tx_start_queue(q) clear_bit(__QUEUE_STATE_DRV_XOFF, &(q)->state)
#define netif_tx_queue_stopped(q) test_bit(__QUEUE_STATE_DRV_XOFF, &(q)->state)
#define netif_xmit_stopped(q) test_bit(__QUEUE_STATE_DRV_XOFF, &(q)->state)
#define netif_xmit_frozen_or_stopped(q) netif_xmit_stopped(q)
#define netif_xmit_frozen_or_drv_stopped(q) netif_xmit_stopped(q)
#define netif_start_queue(dev) netif_tx_start_queue(netdev_get_tx_queue(dev, 0))
#define netif_stop_queue(dev) netif_tx_stop_queue(netdev_get_tx_queue(dev, 0))
#define netif_wake_queue(dev) netif_tx_wake_queue(netdev_get_tx_queue(dev, 0))
#define netif_queue_stopped(dev) netif_tx_queue_stopped(netdev_get_tx_queue(dev, 0))
#define netif_start_subqueue(dev, i) netif_tx_start_queue(netdev_get_tx_queue(dev, i))
#define netif_stop_subqueue(dev, i) netif_tx_stop_queue(netdev_get_tx_queue(dev, i))
#define netif_wake_subqueue(dev, i) netif_tx_wake_queue(netdev_get_tx_queue(dev, i))
#define __netif_subqueue_stopped(dev, i) netif_tx_queue_stopped(netdev_get_tx_queue(dev, i))
#define netif_subqueue_stopped(dev, skb) __netif_subqueue_stopped(dev, skb_get_queue_mapping(skb))
#define netif_tx_start_all_queues(dev) do { unsigned int __i; for (__i = 0; __i < (dev)->num_tx_queues; __i++) netif_tx_start_queue(netdev_get_tx_queue(dev, __i)); } while (0)
#define netif_tx_stop_all_queues(dev) do { unsigned int __i; for (__i = 0; __i < (dev)->num_tx_queues; __i++) netif_tx_stop_queue(netdev_get_tx_queue(dev, __i)); } while (0)
#define netif_tx_wake_all_queues(dev) do { unsigned int __i; for (__i = 0; __i < (dev)->num_tx_queues; __i++) netif_tx_wake_queue(netdev_get_tx_queue(dev, __i)); } while (0)
#define netif_tx_disable(dev) netif_tx_stop_all_queues(dev)
#define netif_tx_lock(dev) do { } while (0)
#define netif_tx_unlock(dev) do { } while (0)
#define netif_tx_lock_bh(dev) do { } while (0)
#define netif_tx_unlock_bh(dev) do { } while (0)
#define __netif_tx_lock(q, cpu) do { } while (0)
#define __netif_tx_unlock(q) do { } while (0)
#define __netif_tx_lock_bh(q) do { } while (0)
#define __netif_tx_unlock_bh(q) do { } while (0)
#define txq_trans_update(q) ((q)->trans_start = jiffies)
#define txq_trans_cond_update(q) ((q)->trans_start = jiffies)
#define netif_trans_update(dev) txq_trans_update(netdev_get_tx_queue(dev, 0))
#define netif_set_real_num_tx_queues(dev, n) ((dev)->real_num_tx_queues = (n), 0)
#define netif_set_real_num_rx_queues(dev, n) ((dev)->real_num_rx_queues = (n), 0)
#define netif_set_real_num_queues(dev, t, r) ((dev)->real_num_tx_queues = (t), (dev)->real_num_rx_queues = (r), 0)
#define netif_get_num_default_rss_queues() 1
#define netif_is_multiqueue(dev) ((dev)->num_tx_queues > 1)
#define netdev_txq_bql_enqueue_prefetchw(q) do { } while (0)
#define netdev_txq_bql_complete_prefetchw(q) do { } while (0)
/* Byte queue limits: nothing to limit, the kernel ring holds 32 frames. */
#define netdev_tx_sent_queue(q, bytes) do { (void)(q); (void)(bytes); } while (0)
#define __netdev_tx_sent_queue(q, bytes, more) (!(more))
#define netdev_tx_completed_queue(q, pkts, bytes) do { (void)(q); (void)(pkts); (void)(bytes); } while (0)
#define netdev_tx_reset_queue(q) do { (void)(q); } while (0)
#define netdev_sent_queue(dev, bytes) do { (void)(dev); (void)(bytes); } while (0)
#define netdev_completed_queue(dev, pkts, bytes) do { (void)(dev); (void)(pkts); (void)(bytes); } while (0)
#define netdev_reset_queue(dev) do { (void)(dev); } while (0)
#define netdev_xmit_more() false
#define netif_xmit_timeout_ms(q) 0
#define netif_subqueue_maybe_stop(dev, idx, get_desc, stop_thrs, start_thrs) ({ \
	int __r = -1; if ((get_desc) < (stop_thrs)) { netif_stop_subqueue(dev, idx); __r = 0; \
	if ((get_desc) >= (start_thrs)) { netif_start_subqueue(dev, idx); __r = -1; } } __r; })
#define netif_subqueue_completed_wake(dev, idx, pkts, bytes, get_desc, start_thrs) ({ \
	int __r = -1; if ((pkts) && (get_desc) >= (start_thrs) && __netif_subqueue_stopped(dev, idx)) { \
	netif_wake_subqueue(dev, idx); __r = 1; } __r; })

/* NAPI: the host's loop calls poll() while the instance is scheduled. */
void netif_napi_add_weight(struct net_device *dev, struct napi_struct *napi, int (*poll)(struct napi_struct *, int), int weight);
#define netif_napi_add(dev, napi, poll) netif_napi_add_weight(dev, napi, poll, NAPI_POLL_WEIGHT)
#define netif_napi_add_tx(dev, napi, poll) netif_napi_add_weight(dev, napi, poll, NAPI_POLL_WEIGHT)
#define netif_napi_add_tx_weight netif_napi_add_weight
#define netif_napi_add_config(dev, napi, poll, idx) netif_napi_add_weight(dev, napi, poll, NAPI_POLL_WEIGHT)
void netif_napi_del(struct napi_struct *napi);
#define __netif_napi_del netif_napi_del
#define netif_napi_set_irq(napi, irqn) ((napi)->irq = (irqn))
#define netif_queue_set_napi(dev, idx, type, napi) do { } while (0)
void napi_enable(struct napi_struct *n);
void napi_disable(struct napi_struct *n);
bool napi_schedule_prep(struct napi_struct *n);
void __napi_schedule(struct napi_struct *n);
#define __napi_schedule_irqoff __napi_schedule
static inline bool napi_schedule(struct napi_struct *n) { if (napi_schedule_prep(n)) { __napi_schedule(n); return true; } return false; }
#define napi_schedule_irqoff napi_schedule
bool napi_complete_done(struct napi_struct *n, int work_done);
#define napi_complete(n) napi_complete_done(n, 0)
#define napi_is_scheduled(n) test_bit(NAPI_STATE_SCHED, &(n)->state)
#define napi_disable_locked napi_disable
#define napi_enable_locked napi_enable
#define napi_synchronize(n) do { (void)(n); } while (0)
#define napi_if_scheduled_mark_missed(n) (test_bit(NAPI_STATE_SCHED, &(n)->state) ? (set_bit(NAPI_STATE_MISSED, &(n)->state), true) : false)
gro_result_t napi_gro_receive(struct napi_struct *napi, struct sk_buff *skb);
struct sk_buff *napi_get_frags(struct napi_struct *napi);
gro_result_t napi_gro_frags(struct napi_struct *napi);
void napi_free_frags(struct napi_struct *napi);
#define napi_gro_flush(n, old) do { } while (0)
int netif_receive_skb(struct sk_buff *skb);
#define netif_receive_skb_core netif_receive_skb
#define netif_rx(skb) netif_receive_skb(skb)
#define netif_rx_ni(skb) netif_receive_skb(skb)
/* mac80211 hands received data up as a list (ieee80211_rx_napi without NAPI). */
void netif_receive_skb_list(struct list_head *head);
#define dev_queue_xmit(skb) (kfree_skb(skb), NET_XMIT_DROP)
#define skb_gro_receive(...) (-EINVAL)

/* Lines of a net_device: "<driver> <device> <ifname>: text". */
__printf(3, 4) void netdev_printk(const char *level, const struct net_device *dev, const char *fmt, ...);
#define netdev_emerg(dev, fmt, ...) netdev_printk(KERN_EMERG, dev, fmt, ##__VA_ARGS__)
#define netdev_alert(dev, fmt, ...) netdev_printk(KERN_ALERT, dev, fmt, ##__VA_ARGS__)
#define netdev_crit(dev, fmt, ...) netdev_printk(KERN_CRIT, dev, fmt, ##__VA_ARGS__)
#define netdev_err(dev, fmt, ...) netdev_printk(KERN_ERR, dev, fmt, ##__VA_ARGS__)
#define netdev_warn(dev, fmt, ...) netdev_printk(KERN_WARNING, dev, fmt, ##__VA_ARGS__)
#define netdev_notice(dev, fmt, ...) netdev_printk(KERN_NOTICE, dev, fmt, ##__VA_ARGS__)
#define netdev_info(dev, fmt, ...) netdev_printk(KERN_INFO, dev, fmt, ##__VA_ARGS__)
#define netdev_dbg(dev, fmt, ...) ({ if (0) netdev_printk(KERN_DEBUG, dev, fmt, ##__VA_ARGS__); })
#define netdev_vdbg netdev_dbg
#define netdev_err_once(dev, fmt, ...) ({ static bool __o; if (!__o) { __o = true; netdev_err(dev, fmt, ##__VA_ARGS__); } })
#define netdev_warn_once(dev, fmt, ...) ({ static bool __o; if (!__o) { __o = true; netdev_warn(dev, fmt, ##__VA_ARGS__); } })
#define netdev_info_once(dev, fmt, ...) ({ static bool __o; if (!__o) { __o = true; netdev_info(dev, fmt, ##__VA_ARGS__); } })
#define netdev_WARN(dev, fmt, ...) WARN(1, "netdev %s: " fmt, (dev)->name, ##__VA_ARGS__)
#define netdev_WARN_ONCE(dev, fmt, ...) WARN_ONCE(1, "netdev %s: " fmt, (dev)->name, ##__VA_ARGS__)
#define netif_printk(priv, type, level, dev, fmt, ...) \
	do { if (netif_msg_##type(priv)) netdev_printk(level, dev, fmt, ##__VA_ARGS__); } while (0)
#define netif_emerg(priv, type, dev, fmt, ...) netif_printk(priv, type, KERN_EMERG, dev, fmt, ##__VA_ARGS__)
#define netif_alert(priv, type, dev, fmt, ...) netif_printk(priv, type, KERN_ALERT, dev, fmt, ##__VA_ARGS__)
#define netif_crit(priv, type, dev, fmt, ...) netif_printk(priv, type, KERN_CRIT, dev, fmt, ##__VA_ARGS__)
#define netif_err(priv, type, dev, fmt, ...) netif_printk(priv, type, KERN_ERR, dev, fmt, ##__VA_ARGS__)
#define netif_warn(priv, type, dev, fmt, ...) netif_printk(priv, type, KERN_WARNING, dev, fmt, ##__VA_ARGS__)
#define netif_notice(priv, type, dev, fmt, ...) netif_printk(priv, type, KERN_NOTICE, dev, fmt, ##__VA_ARGS__)
#define netif_info(priv, type, dev, fmt, ...) netif_printk(priv, type, KERN_INFO, dev, fmt, ##__VA_ARGS__)
#define netif_dbg(priv, type, dev, fmt, ...) ({ if (0) netif_printk(priv, type, KERN_DEBUG, dev, fmt, ##__VA_ARGS__); })

/* rtnetlink / misc. */
#define netdev_notify_peers(dev) do { } while (0)
#define linkwatch_fire_event(dev) do { } while (0)
#define netif_stacked_transfer_operstate(a, b) do { } while (0)

#include <ldhost/ethtool.h>

#endif /* LDHOST_NET_H */
