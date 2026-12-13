// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: functions the wired drivers beyond e1000 call (13.12; see
// include/ldhost/netx.h).

#include <ldhost/linux.h>

void __page_frag_cache_drain(struct page *page, unsigned int count)
{
	page->ldh_refs -= (int)count;
	if (page->ldh_refs <= 0)
		ldh_free_pages(page);
}

void csum_replace_by_diff(__sum16 *sum, __wsum diff)
{
	*sum = csum_fold(csum_add(diff, ~csum_unfold(*sum)));
}

struct rtnl_link_stats64 *dev_get_stats(struct net_device *dev, struct rtnl_link_stats64 *storage)
{
	const struct net_device_stats *s = &dev->stats;

	memset(storage, 0, sizeof(*storage));
	if (dev->netdev_ops && dev->netdev_ops->ndo_get_stats64) {
		dev->netdev_ops->ndo_get_stats64(dev, storage);
		return storage;
	}
	if (dev->netdev_ops && dev->netdev_ops->ndo_get_stats)
		s = dev->netdev_ops->ndo_get_stats(dev);
	storage->rx_packets = s->rx_packets;
	storage->tx_packets = s->tx_packets;
	storage->rx_bytes = s->rx_bytes;
	storage->tx_bytes = s->tx_bytes;
	storage->rx_errors = s->rx_errors;
	storage->tx_errors = s->tx_errors;
	storage->rx_dropped = s->rx_dropped;
	storage->tx_dropped = s->tx_dropped;
	storage->multicast = s->multicast;
	storage->collisions = s->collisions;
	return storage;
}

// How many bytes of the frame are headers (Ethernet, VLAN tags, IPv4/IPv6,
// TCP/UDP): drivers that receive into pages copy that much into the head of
// the sk_buff. Never more than `len`; at least the Ethernet header.
u32 eth_get_headlen(const struct net_device *dev, const void *data, u32 len)
{
	const u8 *p = data;
	u32 at = ETH_HLEN;
	u16 proto;
	u8 l4 = 0;

	(void)dev;
	if (len < ETH_HLEN)
		return len;
	proto = (u16)(p[12] << 8 | p[13]);
	while ((proto == ETH_P_8021Q || proto == ETH_P_8021AD) && at + 4 <= len) {
		proto = (u16)(p[at + 2] << 8 | p[at + 3]);
		at += 4;
	}
	if (proto == ETH_P_IP && at + 20 <= len) {
		u32 ihl = (p[at] & 0x0f) * 4u;
		if (ihl < 20)
			return at;
		l4 = p[at + 9];
		/* A fragment after the first carries no transport header. */
		if ((p[at + 6] & 0x1f) || p[at + 7])
			return min_t(u32, at + ihl, len);
		at += ihl;
	} else if (proto == ETH_P_IPV6 && at + 40 <= len) {
		l4 = p[at + 6];
		at += 40;
	} else {
		return min_t(u32, at, len);
	}
	if (l4 == IPPROTO_TCP && at + 20 <= len)
		at += (p[at + 12] >> 4) * 4u;
	else if (l4 == IPPROTO_UDP)
		at += 8;
	return min_t(u32, at, len);
}

void netdev_rss_key_fill(void *buffer, size_t len)
{
	get_random_bytes(buffer, len);
}

struct sk_buff *skb_copy_expand(const struct sk_buff *skb, int newheadroom, int newtailroom, gfp_t gfp)
{
	int delta = newheadroom - (int)skb_headroom(skb);
	struct sk_buff *n = __alloc_skb((unsigned int)(newheadroom + (int)skb->len + newtailroom), gfp, 0, NUMA_NO_NODE);

	if (!n)
		return NULL;
	skb_reserve(n, newheadroom);
	skb_put(n, skb->len);
	if (skb_copy_bits(skb, 0, n->data, (int)skb->len)) {
		kfree_skb(n);
		return NULL;
	}
	n->dev = skb->dev;
	n->protocol = skb->protocol;
	n->ip_summed = skb->ip_summed;
	n->priority = skb->priority;
	/* The header offsets count from the head: they move with the headroom. */
	n->mac_header = (u16)(skb->mac_header + delta);
	n->network_header = (u16)(skb->network_header + delta);
	n->transport_header = (u16)(skb->transport_header + delta);
	n->vlan_proto = skb->vlan_proto;
	n->vlan_tci = skb->vlan_tci;
	n->ldh_vlan_present = skb->ldh_vlan_present;
	return n;
}
