// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: net_device, queues, NAPI, and the bridge to the network ring
// of the kernel of FossAi.
//
//   up   napi_gro_receive / netif_receive_skb: the frame (VLAN tag put back,
//        fragments gathered) goes to ldh_host_rx, the sk_buff is freed;
//   down ldh_netdev_xmit: a frame of the kernel becomes an sk_buff for
//        ndo_start_xmit;
//   link netif_carrier_on/off are reported after the turn of the loop, with
//        the speed from the driver's ethtool get_link_ksettings.

#include <ldhost/linux.h>
#include <ldhost/host.h>

static LIST_HEAD(netdevs);
static LIST_HEAD(napi_pending);
static int netdev_count;

/* Transmitted sk_buffs not yet freed by the driver: bounded so that the DMA
 * memory of the host is not eaten by a deep transmit ring (skbuff.c counts
 * them down). */
unsigned int ldh_tx_inflight;
#define TX_INFLIGHT_MAX 32

/* ---- net_device ---------------------------------------------------------------- */

struct net_device *alloc_etherdev_mqs(int sizeof_priv, unsigned int txqs, unsigned int rxqs)
{
	struct net_device *dev;
	size_t base = ALIGN(sizeof(*dev), NETDEV_ALIGN);

	if (!txqs)
		txqs = 1;
	if (!rxqs)
		rxqs = 1;
	dev = kzalloc(base + (size_t)sizeof_priv, GFP_KERNEL);
	if (!dev)
		return NULL;
	dev->_tx = kcalloc(txqs, sizeof(*dev->_tx), GFP_KERNEL);
	if (!dev->_tx) {
		kfree(dev);
		return NULL;
	}
	dev->ldh_priv = sizeof_priv ? (u8 *)dev + base : NULL;
	dev->num_tx_queues = dev->real_num_tx_queues = txqs;
	dev->num_rx_queues = dev->real_num_rx_queues = rxqs;
	for (unsigned int i = 0; i < txqs; i++)
		dev->_tx[i].dev = dev;
	INIT_LIST_HEAD(&dev->dev_list);
	INIT_LIST_HEAD(&dev->napi_list);
	INIT_LIST_HEAD(&dev->uc.list);
	INIT_LIST_HEAD(&dev->mc.list);
	INIT_LIST_HEAD(&dev->dev.ldh_devres);
	dev->dev_addr = dev->ldh_dev_addr;
	dev->addr_len = ETH_ALEN;
	dev->type = ARPHRD_ETHER;
	dev->hard_header_len = ETH_HLEN;
	dev->min_header_len = ETH_HLEN;
	dev->mtu = ETH_DATA_LEN;
	dev->min_mtu = ETH_MIN_MTU;
	dev->max_mtu = ETH_DATA_LEN;
	dev->flags = IFF_BROADCAST | IFF_MULTICAST;
	dev->tx_queue_len = 1000;
	dev->gso_max_size = GSO_LEGACY_MAX_SIZE;
	dev->gso_max_segs = GSO_MAX_SEGS;
	dev->tso_max_size = TSO_LEGACY_MAX_SIZE;
	dev->tso_max_segs = GSO_MAX_SEGS;
	memset(dev->broadcast, 0xff, ETH_ALEN);
	strscpy(dev->name, "eth%d");
	return dev;
}

void free_netdev(struct net_device *dev)
{
	if (!dev)
		return;
	if (dev->priv_destructor)
		dev->priv_destructor(dev);
	kfree(dev->_tx);
	kfree(dev);
}

#ifdef LDH_WIFI
int ldh_register_netdevice(struct net_device *dev);
void ldh_unregister_netdevice(struct net_device *dev);
#endif

int register_netdev(struct net_device *dev)
{
	char *at = strchr(dev->name, '%');
	int err;

#ifdef LDH_WIFI
	/* A wireless interface a fullmac driver registers itself (brcmfmac,
	 * 21.12; mac80211 goes through register_netdevice): the netdev notifiers
	 * must see it - cfg80211 links its wdev to the wiphy there, and the
	 * Wi-Fi bridge finds it on the wiphy, not among the wired cards. */
	if (dev->ieee80211_ptr) {
		rtnl_lock();
		err = ldh_register_netdevice(dev);
		rtnl_unlock();
		return err;
	}
#endif
	if (at)
		snprintf(dev->name, sizeof(dev->name), "eth%d", netdev_count);
	if (dev->netdev_ops && dev->netdev_ops->ndo_init) {
		err = dev->netdev_ops->ndo_init(dev);
		if (err)
			return err;
	}
	dev->ifindex = ++netdev_count + 1;
	dev->wanted_features = dev->features & dev->hw_features;
	dev->features |= NETIF_F_SOFT_FEATURES;
	if (!is_valid_ether_addr(dev->perm_addr))
		memcpy(dev->perm_addr, dev->dev_addr, ETH_ALEN);
	set_bit(__LINK_STATE_PRESENT, &dev->state);
	dev->reg_state = NETREG_REGISTERED;
	dev->ldh_link_reported = -1;
	list_add_tail(&dev->dev_list, &netdevs);
	return 0;
}

void unregister_netdev(struct net_device *dev)
{
#ifdef LDH_WIFI
	if (dev->ieee80211_ptr) {
		rtnl_lock();
		ldh_unregister_netdevice(dev);
		rtnl_unlock();
		return;
	}
#endif
	if (dev->reg_state != NETREG_REGISTERED)
		return;
	dev_close(dev);
	if (dev->netdev_ops && dev->netdev_ops->ndo_uninit)
		dev->netdev_ops->ndo_uninit(dev);
	list_del_init(&dev->dev_list);
	dev->reg_state = NETREG_UNREGISTERED;
}

int dev_open(struct net_device *dev, struct netlink_ext_ack *extack)
{
	const struct net_device_ops *ops = dev->netdev_ops;
	int err = 0;

	(void)extack;
	if (netif_running(dev))
		return 0;
	if (!netif_device_present(dev))
		return -ENODEV;
	if (ops->ndo_validate_addr) {
		err = ops->ndo_validate_addr(dev);
		if (err)
			return err;
	}
	set_bit(__LINK_STATE_START, &dev->state);
	if (ops->ndo_open)
		err = ops->ndo_open(dev);
	if (err) {
		clear_bit(__LINK_STATE_START, &dev->state);
		return err;
	}
	dev->flags |= IFF_UP;
	if (ops->ndo_set_rx_mode)
		ops->ndo_set_rx_mode(dev);
	return 0;
}

void dev_close(struct net_device *dev)
{
	if (!netif_running(dev))
		return;
	clear_bit(__LINK_STATE_START, &dev->state);
	if (dev->netdev_ops->ndo_stop)
		dev->netdev_ops->ndo_stop(dev);
	dev->flags &= ~IFF_UP;
}

void netdev_update_features(struct net_device *dev)
{
	netdev_features_t features = (dev->features & ~dev->hw_features) | dev->wanted_features;

	if (dev->netdev_ops->ndo_fix_features)
		features = dev->netdev_ops->ndo_fix_features(dev, features);
	if (features == dev->features)
		return;
	if (dev->netdev_ops->ndo_set_features && dev->netdev_ops->ndo_set_features(dev, features) < 0)
		return;
	dev->features = features;
}

int eth_validate_addr(struct net_device *dev)
{
	return is_valid_ether_addr(dev->dev_addr) ? 0 : -EADDRNOTAVAIL;
}

int eth_mac_addr(struct net_device *dev, void *p)
{
	struct sockaddr *addr = p;

	if (!is_valid_ether_addr((const u8 *)addr->sa_data))
		return -EADDRNOTAVAIL;
	eth_hw_addr_set(dev, (const u8 *)addr->sa_data);
	return 0;
}

__be16 eth_type_trans(struct sk_buff *skb, struct net_device *dev)
{
	const struct ethhdr *eth;

	skb->dev = dev;
	skb_reset_mac_header(skb);
	eth = (const struct ethhdr *)skb->data;
	__skb_pull(skb, ETH_HLEN);
	if (unlikely(is_multicast_ether_addr(eth->h_dest)))
		skb->pkt_type = is_broadcast_ether_addr(eth->h_dest) ? PACKET_BROADCAST : PACKET_MULTICAST;
	else if (unlikely(!ether_addr_equal(eth->h_dest, dev->dev_addr)))
		skb->pkt_type = PACKET_OTHERHOST;
	if (likely(ntohs(eth->h_proto) >= ETH_P_802_3_MIN))
		return eth->h_proto;
	if (skb->len >= 2 && *(const unsigned short *)skb->data == 0xFFFF)
		return htons(ETH_P_802_3);
	return htons(ETH_P_802_2);
}

/* ---- Carrier, presence, queues --------------------------------------------------------- */

void netif_carrier_on(struct net_device *dev)
{
	clear_bit(__LINK_STATE_NOCARRIER, &dev->state);
}

void netif_carrier_off(struct net_device *dev)
{
	set_bit(__LINK_STATE_NOCARRIER, &dev->state);
}

void netif_device_detach(struct net_device *dev)
{
	if (test_and_clear_bit(__LINK_STATE_PRESENT, &dev->state) && netif_running(dev))
		netif_tx_stop_all_queues(dev);
}

void netif_device_attach(struct net_device *dev)
{
	if (!test_and_set_bit(__LINK_STATE_PRESENT, &dev->state) && netif_running(dev))
		netif_tx_wake_all_queues(dev);
}

void netif_tx_stop_queue(struct netdev_queue *q)
{
	if (!test_and_set_bit(__QUEUE_STATE_DRV_XOFF, &q->state))
		q->ldh_stopped_at = jiffies;
}

void netif_tx_wake_queue(struct netdev_queue *q)
{
	clear_bit(__QUEUE_STATE_DRV_XOFF, &q->state);
}

/* ---- NAPI ------------------------------------------------------------------------------- */

void netif_napi_add_weight(struct net_device *dev, struct napi_struct *napi, int (*poll)(struct napi_struct *, int),
			   int weight)
{
	INIT_LIST_HEAD(&napi->poll_list);
	napi->poll = poll;
	napi->weight = weight;
	napi->dev = dev;
	napi->skb = NULL;
	/* Disabled until napi_enable(), as in Linux. */
	napi->state = BIT(NAPI_STATE_SCHED) | BIT(NAPI_STATE_NPSVC);
	list_add_tail(&napi->dev_list, &dev->napi_list);
}

void netif_napi_del(struct napi_struct *napi)
{
	list_del_init(&napi->poll_list);
	list_del_init(&napi->dev_list);
	if (napi->skb) {
		kfree_skb(napi->skb);
		napi->skb = NULL;
	}
}

void napi_enable(struct napi_struct *n)
{
	clear_bit(NAPI_STATE_SCHED, &n->state);
	clear_bit(NAPI_STATE_NPSVC, &n->state);
	clear_bit(NAPI_STATE_MISSED, &n->state);
	clear_bit(NAPI_STATE_DISABLE, &n->state);
}

void napi_disable(struct napi_struct *n)
{
	list_del_init(&n->poll_list);
	set_bit(NAPI_STATE_SCHED, &n->state);
	set_bit(NAPI_STATE_NPSVC, &n->state);
	clear_bit(NAPI_STATE_MISSED, &n->state);
	clear_bit(NAPI_STATE_DISABLE, &n->state);
}

bool napi_schedule_prep(struct napi_struct *n)
{
	if (test_bit(NAPI_STATE_DISABLE, &n->state))
		return false;
	if (test_and_set_bit(NAPI_STATE_SCHED, &n->state)) {
		set_bit(NAPI_STATE_MISSED, &n->state);
		return false;
	}
	return true;
}

void __napi_schedule(struct napi_struct *n)
{
	if (list_empty(&n->poll_list))
		list_add_tail(&n->poll_list, &napi_pending);
}

bool napi_complete_done(struct napi_struct *n, int work_done)
{
	(void)work_done;
	if (test_bit(NAPI_STATE_NPSVC, &n->state))
		return false;
	if (test_and_clear_bit(NAPI_STATE_MISSED, &n->state)) {
		__napi_schedule(n);
		return false;
	}
	clear_bit(NAPI_STATE_SCHED, &n->state);
	return true;
}

bool ldh_napi_run_pending(void)
{
	return !list_empty(&napi_pending);
}

bool ldh_napi_run(void)
{
	LIST_HEAD(round);
	bool ran = false;

	list_splice_init(&napi_pending, &round);
	while (!list_empty(&round)) {
		struct napi_struct *n = list_first_entry(&round, struct napi_struct, poll_list);
		int budget = n->weight;
		u32 room = ldh_host_rx_room();
		int work;

		/* No bigger budget than the kernel's receive ring has room for: what
		 * does not fit waits in the card's ring instead of being dropped. A
		 * full ring: poll later (the kernel is being rung). */
		if (room == 0) {
			list_splice_tail_init(&round, &napi_pending);
			break;
		}
		if ((u32)budget > room)
			budget = (int)room;
		list_del_init(&n->poll_list);
		work = n->poll(n, budget);
		ran = true;
		/* The budget is used up: Linux polls it again. */
		if (work >= budget && test_bit(NAPI_STATE_SCHED, &n->state))
			__napi_schedule(n);
	}
	return ran;
}

/* ---- Up: frames to the kernel ---------------------------------------------------------- */

static void deliver(struct sk_buff *skb)
{
	static u8 frame[2048 + VLAN_HLEN];
	struct net_device *dev = skb->dev;
	const u8 *start = skb->data;
	unsigned int prefix = 0, len, at = 0;

	if (!dev) {
		kfree_skb(skb);
		return;
	}
	/* After eth_type_trans() the Ethernet header is before data. */
	if (skb_mac_header_was_set(skb) && skb_mac_header(skb) < skb->data) {
		start = skb_mac_header(skb);
		prefix = (unsigned int)(skb->data - start);
	}
	len = prefix + skb->len;
	if (len < ETH_HLEN || len + VLAN_HLEN > sizeof(frame)) {
		dev->stats.rx_dropped++;
		kfree_skb(skb);
		return;
	}
	if (skb_vlan_tag_present(skb) && prefix >= 2 * ETH_ALEN) {
		/* The tag the card took off goes back in. */
		memcpy(frame, start, 2 * ETH_ALEN);
		put_unaligned_be16(ntohs(skb->vlan_proto ? skb->vlan_proto : htons(ETH_P_8021Q)), frame + 12);
		put_unaligned_be16(skb->vlan_tci, frame + 14);
		at = 2 * ETH_ALEN + VLAN_HLEN;
		memcpy(frame + at, start + 2 * ETH_ALEN, prefix - 2 * ETH_ALEN);
		at += prefix - 2 * ETH_ALEN;
	} else {
		memcpy(frame, start, prefix);
		at = prefix;
	}
	if (skb_copy_bits(skb, 0, frame + at, (int)skb->len)) {
		kfree_skb(skb);
		return;
	}
	at += skb->len;
	if (!dev->ldh_first_rx) {
		dev->ldh_first_rx = true;
		netdev_info(dev, "first frame from the wire, %u bytes\n", at);
	}
	dev->ldh_rx_frames++;
	ldh_host_rx(dev, frame, at);
	kfree_skb(skb);
}

gro_result_t napi_gro_receive(struct napi_struct *napi, struct sk_buff *skb)
{
	(void)napi;
	deliver(skb);
	return GRO_NORMAL;
}

int netif_receive_skb(struct sk_buff *skb)
{
	deliver(skb);
	return NET_RX_SUCCESS;
}

void netif_receive_skb_list(struct list_head *head)
{
	struct sk_buff *skb, *next;

	/* Until 19.12 this was empty: every data frame mac80211 received (EAPOL
	 * of the handshake too) was lost. */
	list_for_each_entry_safe(skb, next, head, list) {
		list_del_init(&skb->list);
		deliver(skb);
	}
}

struct sk_buff *napi_get_frags(struct napi_struct *napi)
{
	if (!napi->skb)
		napi->skb = napi_alloc_skb(napi, 256);
	return napi->skb;
}

gro_result_t napi_gro_frags(struct napi_struct *napi)
{
	struct sk_buff *skb = napi->skb;

	napi->skb = NULL;
	if (!skb)
		return GRO_CONSUMED;
	skb->dev = napi->dev;
	deliver(skb);
	return GRO_NORMAL;
}

void napi_free_frags(struct napi_struct *napi)
{
	kfree_skb(napi->skb);
	napi->skb = NULL;
}

/* ---- Down: frames of the kernel ------------------------------------------------------------- */

int ldh_netdev_xmit(void *netdev, const u8 *frame, u32 len)
{
	struct net_device *dev = netdev;
	struct netdev_queue *txq = netdev_get_tx_queue(dev, 0);
	struct sk_buff *skb;
	netdev_tx_t r;
	u16 proto;

	if (!netif_running(dev) || !netif_device_present(dev) || !netif_carrier_ok(dev) || len < ETH_HLEN) {
		dev->stats.tx_dropped++;
		return 0;
	}
	if (netif_xmit_stopped(txq) || ldh_tx_inflight >= TX_INFLIGHT_MAX)
		return 1;
	skb = __netdev_alloc_skb(dev, max_t(u32, len, ETH_ZLEN) + 32, GFP_ATOMIC);
	if (!skb)
		return 1;
	skb_put_data(skb, frame, len);
	skb_reset_mac_header(skb);
	skb_set_network_header(skb, ETH_HLEN);
	proto = get_unaligned_be16(frame + 12);
	skb->protocol = proto >= ETH_P_802_3_MIN ? htons(proto) : htons(ETH_P_802_2);
	skb->ip_summed = CHECKSUM_NONE;
	skb->queue_mapping = 0;
	skb->ldh_host_tx = 1;
	ldh_tx_inflight++;
	r = dev->netdev_ops->ndo_start_xmit(skb, dev);
	if (r == NETDEV_TX_BUSY) {
		kfree_skb(skb);
		return 1;
	}
	txq_trans_update(txq);
	if (!dev->ldh_first_tx) {
		dev->ldh_first_tx = true;
		netdev_info(dev, "first frame to the wire, %u bytes\n", len);
	}
	dev->ldh_tx_frames++;
	return 0;
}

/* ---- The host's view -------------------------------------------------------------------------- */

void *ldh_netdev_first(void)
{
	struct net_device *dev;

	/* The card of the driver, not a radiotap monitor of mac80211_hwsim. */
	list_for_each_entry(dev, &netdevs, dev_list)
		if (dev->type == ARPHRD_ETHER)
			return dev;
	return NULL;
}

const char *ldh_netdev_name(void *netdev)
{
	return ((struct net_device *)netdev)->name;
}

const char *ldh_netdev_driver(void *netdev)
{
	struct net_device *dev = netdev;

	return dev->dev.parent ? dev_driver_string(dev->dev.parent) : "?";
}

void ldh_netdev_mac(void *netdev, u8 mac[6])
{
	memcpy(mac, ((struct net_device *)netdev)->dev_addr, ETH_ALEN);
}

int ldh_netdev_open(void *netdev)
{
	return dev_open(netdev, NULL);
}

u64 ldh_netdev_rx_frames(void *netdev)
{
	return ((struct net_device *)netdev)->ldh_rx_frames;
}

u64 ldh_netdev_tx_frames(void *netdev)
{
	return ((struct net_device *)netdev)->ldh_tx_frames;
}

static u32 link_speed(struct net_device *dev)
{
	struct ethtool_link_ksettings ks;

	if (!dev->ethtool_ops || !dev->ethtool_ops->get_link_ksettings)
		return 0;
	memset(&ks, 0, sizeof(ks));
	if (dev->ethtool_ops->get_link_ksettings(dev, &ks))
		return 0;
	return ks.base.speed == (u32)SPEED_UNKNOWN ? 0 : ks.base.speed;
}

/* After each turn of the loop: report the link, and the transmit watchdog
 * (dev_watchdog of Linux: a queue stopped for longer than watchdog_timeo
 * while the link is up means the card hung - ndo_tx_timeout). */
void ldh_net_watchdog(void)
{
	struct net_device *dev;

	list_for_each_entry(dev, &netdevs, dev_list) {
		int up = netif_running(dev) && netif_carrier_ok(dev);
		struct netdev_queue *q = netdev_get_tx_queue(dev, 0);

		if (up != dev->ldh_link_reported) {
			dev->ldh_link_reported = up;
			ldh_host_link(dev, up, up ? link_speed(dev) : 0);
		}
		if (up && dev->watchdog_timeo > 0 && dev->netdev_ops->ndo_tx_timeout && netif_xmit_stopped(q) &&
		    time_after(jiffies, q->ldh_stopped_at + (unsigned long)dev->watchdog_timeo)) {
			netdev_err(dev, "NETDEV WATCHDOG: transmit queue 0 timed out\n");
			q->ldh_stopped_at = jiffies;
			dev->netdev_ops->ndo_tx_timeout(dev, 0);
		}
	}
}
