// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: the one network namespace, netdevice and netlink notifiers,
// wireless interfaces (register_netdevice and friends), netlink attributes and
// messages, generic netlink families inside the process (13.12). See
// netlink.h.

#include <ldhost/linux.h>
#include <ldhost/host.h>

struct user_namespace init_user_ns;
struct net init_net = { .ifindex = 100 };
const struct kobj_ns_type_operations net_ns_type_operations;

// ---- Per-namespace data ---------------------------------------------------------------

#define MAX_PERNET 8

static void *pernet_data[MAX_PERNET];
static unsigned int pernet_ids = 1;

int register_pernet_device(struct pernet_operations *ops)
{
	if (ops->id) {
		unsigned int id = pernet_ids++;

		if (id >= MAX_PERNET)
			return -ENOSPC;
		*ops->id = id;
		if (ops->size) {
			pernet_data[id] = kzalloc(ops->size, GFP_KERNEL);
			if (!pernet_data[id])
				return -ENOMEM;
		}
	}
	return ops->init ? ops->init(&init_net) : 0;
}

void unregister_pernet_device(struct pernet_operations *ops)
{
	if (ops->pre_exit)
		ops->pre_exit(&init_net);
	if (ops->exit)
		ops->exit(&init_net);
}

void *net_generic(const struct net *net, unsigned int id)
{
	(void)net;
	return id < MAX_PERNET ? pernet_data[id] : NULL;
}

// ---- Notifiers ---------------------------------------------------------------------------

static struct notifier_block *netdev_chain, *netlink_chain;

static int chain_register(struct notifier_block **chain, struct notifier_block *nb)
{
	while (*chain && (*chain)->priority >= nb->priority)
		chain = &(*chain)->next;
	nb->next = *chain;
	*chain = nb;
	return 0;
}

static int chain_unregister(struct notifier_block **chain, struct notifier_block *nb)
{
	for (; *chain; chain = &(*chain)->next) {
		if (*chain == nb) {
			*chain = nb->next;
			return 0;
		}
	}
	return -ENOENT;
}

static int chain_call(struct notifier_block *nb, unsigned long val, void *data)
{
	int ret = NOTIFY_DONE;

	while (nb) {
		struct notifier_block *next = nb->next;

		ret = nb->notifier_call(nb, val, data);
		if (ret & NOTIFY_STOP_MASK)
			break;
		nb = next;
	}
	return ret;
}

static LIST_HEAD(wdevs);

int register_netdevice_notifier(struct notifier_block *nb)
{
	struct net_device *dev;

	chain_register(&netdev_chain, nb);
	// As Linux: the newcomer hears of the interfaces that are there.
	list_for_each_entry(dev, &wdevs, ldh_wlist) {
		struct netdev_notifier_info info = { .dev = dev };

		nb->notifier_call(nb, NETDEV_REGISTER, &info);
		if (dev->flags & IFF_UP)
			nb->notifier_call(nb, NETDEV_UP, &info);
	}
	return 0;
}

int unregister_netdevice_notifier(struct notifier_block *nb)
{
	return chain_unregister(&netdev_chain, nb);
}

int call_netdevice_notifiers(unsigned long val, struct net_device *dev)
{
	struct netdev_notifier_info info = { .dev = dev };

	return chain_call(netdev_chain, val, &info);
}

int netlink_register_notifier(struct notifier_block *nb)
{
	return chain_register(&netlink_chain, nb);
}

int netlink_unregister_notifier(struct notifier_block *nb)
{
	return chain_unregister(&netlink_chain, nb);
}

// ---- Wireless interfaces -------------------------------------------------------------------

static int wdev_ifindex = 10;

struct net_device *alloc_netdev_mqs(int sizeof_priv, const char *name, unsigned char name_assign_type,
				    void (*setup)(struct net_device *), unsigned int txqs, unsigned int rxqs)
{
	struct net_device *dev = alloc_etherdev_mqs(sizeof_priv, txqs, rxqs);

	(void)name_assign_type;
	if (!dev)
		return NULL;
	INIT_LIST_HEAD(&dev->ldh_wlist);
	strscpy(dev->name, name);
	if (setup)
		setup(dev);
	return dev;
}

void ether_setup(struct net_device *dev)
{
	dev->type = ARPHRD_ETHER;
	dev->hard_header_len = ETH_HLEN;
	dev->min_header_len = ETH_HLEN;
	dev->mtu = ETH_DATA_LEN;
	dev->min_mtu = ETH_MIN_MTU;
	dev->max_mtu = ETH_DATA_LEN;
	dev->addr_len = ETH_ALEN;
	dev->tx_queue_len = 1000;
	dev->flags = IFF_BROADCAST | IFF_MULTICAST;
	memset(dev->broadcast, 0xff, ETH_ALEN);
}

int dev_alloc_name(struct net_device *dev, const char *name)
{
	struct net_device *other;
	char probe[IFNAMSIZ];
	int i;

	if (!strchr(name, '%')) {
		strscpy(dev->name, name);
		return 0;
	}
	for (i = 0; i < 100; i++) {
		bool taken = false;

		snprintf(probe, sizeof(probe), name, i);
		list_for_each_entry(other, &wdevs, ldh_wlist)
			if (other != dev && !strcmp(other->name, probe))
				taken = true;
		if (!taken) {
			strscpy(dev->name, probe);
			return i;
		}
	}
	return -ENFILE;
}

int ldh_register_netdevice(struct net_device *dev)
{
	int err;

	if (!dev->ieee80211_ptr)
		return register_netdev(dev);
	if (strchr(dev->name, '%')) {
		err = dev_alloc_name(dev, dev->name);
		if (err < 0)
			return err;
	}
	if (dev->netdev_ops && dev->netdev_ops->ndo_init) {
		err = dev->netdev_ops->ndo_init(dev);
		if (err)
			return err;
	}
	/* As register_netdevice: the notifiers see the device before it is
	 * registered (cfg80211 links wdev->netdev here). */
	err = notifier_to_errno(call_netdevice_notifiers(NETDEV_POST_INIT, dev));
	if (err)
		return err;
	if (dev->pcpu_stat_type == NETDEV_PCPU_STAT_TSTATS && !dev->tstats) {
		dev->tstats = kzalloc(sizeof(*dev->tstats), GFP_KERNEL);
		if (!dev->tstats)
			return -ENOMEM;
	}
	dev->ifindex = ++wdev_ifindex;
	if (!is_valid_ether_addr(dev->perm_addr))
		memcpy(dev->perm_addr, dev->dev_addr, ETH_ALEN);
	set_bit(__LINK_STATE_PRESENT, &dev->state);
	dev->reg_state = NETREG_REGISTERED;
	dev->ldh_link_reported = -1;
	list_add_tail(&dev->ldh_wlist, &wdevs);
	err = notifier_to_errno(call_netdevice_notifiers(NETDEV_REGISTER, dev));
	if (err) {
		list_del_init(&dev->ldh_wlist);
		dev->reg_state = NETREG_UNREGISTERED;
		return err;
	}
	pr_info("%s: wireless interface registered\n", dev->name);
	return 0;
}

void ldh_unregister_netdevice(struct net_device *dev)
{
	if (!dev->ieee80211_ptr) {
		unregister_netdev(dev);
		return;
	}
	if (dev->reg_state != NETREG_REGISTERED)
		return;
	ldh_wdev_close(dev);
	call_netdevice_notifiers(NETDEV_UNREGISTER, dev);
	if (dev->netdev_ops && dev->netdev_ops->ndo_uninit)
		dev->netdev_ops->ndo_uninit(dev);
	list_del_init(&dev->ldh_wlist);
	dev->reg_state = NETREG_UNREGISTERED;
	kfree(dev->tstats);
	dev->tstats = NULL;
	if (dev->needs_free_netdev)
		free_netdev(dev);
}

int ldh_wdev_open(struct net_device *dev)
{
	const struct net_device_ops *ops = dev->netdev_ops;
	int err;

	if (netif_running(dev))
		return 0;
	err = notifier_to_errno(call_netdevice_notifiers(NETDEV_PRE_UP, dev));
	if (err)
		return err;
	set_bit(__LINK_STATE_START, &dev->state);
	err = ops && ops->ndo_open ? ops->ndo_open(dev) : 0;
	if (err) {
		clear_bit(__LINK_STATE_START, &dev->state);
		return err;
	}
	dev->flags |= IFF_UP;
	if (ops && ops->ndo_set_rx_mode)
		ops->ndo_set_rx_mode(dev);
	call_netdevice_notifiers(NETDEV_UP, dev);
	return 0;
}

void ldh_wdev_close(struct net_device *dev)
{
	if (!netif_running(dev))
		return;
	call_netdevice_notifiers(NETDEV_GOING_DOWN, dev);
	clear_bit(__LINK_STATE_START, &dev->state);
	if (dev->netdev_ops && dev->netdev_ops->ndo_stop)
		dev->netdev_ops->ndo_stop(dev);
	dev->flags &= ~IFF_UP;
	call_netdevice_notifiers(NETDEV_DOWN, dev);
}

struct net_device *__dev_get_by_index(struct net *net, int ifindex)
{
	struct net_device *dev;

	(void)net;
	list_for_each_entry(dev, &wdevs, ldh_wlist)
		if (dev->ifindex == ifindex)
			return dev;
	return NULL;
}

struct net_device *dev_get_by_index(struct net *net, int ifindex)
{
	return __dev_get_by_index(net, ifindex);
}

// The unicast/multicast address lists: copied as they are.
void __hw_addr_init(struct netdev_hw_addr_list *list)
{
	INIT_LIST_HEAD(&list->list);
	list->count = 0;
}

int __hw_addr_sync(struct netdev_hw_addr_list *to, struct netdev_hw_addr_list *from, int addr_len)
{
	struct netdev_hw_addr *ha, *n;

	(void)addr_len;
	list_for_each_entry(ha, &from->list, list) {
		bool have = false;

		list_for_each_entry(n, &to->list, list)
			if (!memcmp(n->addr, ha->addr, ETH_ALEN))
				have = true;
		if (have)
			continue;
		n = kmemdup(ha, sizeof(*ha), GFP_ATOMIC);
		if (!n)
			return -ENOMEM;
		list_add_tail(&n->list, &to->list);
		to->count++;
	}
	return 0;
}

void __hw_addr_unsync(struct netdev_hw_addr_list *to, struct netdev_hw_addr_list *from, int addr_len)
{
	struct netdev_hw_addr *ha, *n, *tmp;

	(void)addr_len;
	list_for_each_entry(ha, &from->list, list) {
		list_for_each_entry_safe(n, tmp, &to->list, list) {
			if (!memcmp(n->addr, ha->addr, ETH_ALEN)) {
				list_del(&n->list);
				kfree(n);
				to->count--;
			}
		}
	}
}

// ---- sk_buff: room at the ends ---------------------------------------------------------------

int pskb_expand_head(struct sk_buff *skb, int nhead, int ntail, gfp_t gfp)
{
	unsigned int headroom = skb_headroom(skb) + (unsigned int)max(nhead, 0);
	unsigned int size = headroom + skb_headlen(skb) + (unsigned int)max(ntail, 0) +
			    (unsigned int)max(skb_tailroom(skb), 0);
	struct skb_shared_info *old = skb_shinfo(skb);
	struct sk_buff *n;
	unsigned int len = skb_headlen(skb);
	long off;

	n = __alloc_skb(size, gfp, 0, NUMA_NO_NODE);
	if (!n)
		return -ENOMEM;
	memcpy(n->head + headroom, skb->data, len);
	memcpy(skb_shinfo(n), old, offsetof(struct skb_shared_info, frags) + old->nr_frags * sizeof(skb_frag_t));
	off = (long)(n->head + headroom - skb->data);
	// The new head goes to `skb`; the old one to `n`, which is freed without
	// its fragments (they moved).
	swap(skb->head, n->head);
	swap(skb->end, n->end);
	{
		u8 hf = skb->head_frag;

		skb->head_frag = n->head_frag;
		n->head_frag = hf;
	}
	skb->data += off;
	skb->tail = skb->data + len;
	// Header offsets count from the head: they move by the new head room.
	if (skb->mac_header != (u16)~0U)
		skb->mac_header += (u16)max(nhead, 0);
	if (skb->network_header != (u16)~0U)
		skb->network_header += (u16)max(nhead, 0);
	if (skb->transport_header != (u16)~0U)
		skb->transport_header += (u16)max(nhead, 0);
	n->data = n->head;
	n->tail = n->head;
	n->len = 0;
	n->data_len = 0;
	memset(skb_shinfo(n), 0, sizeof(struct skb_shared_info));
	atomic_set(&skb_shinfo(n)->dataref, 1);
	kfree_skb(n);
	skb->cloned = 0;
	return 0;
}

/* skb_copy_expand: netx.c. */

void *pskb_pull(struct sk_buff *skb, unsigned int len)
{
	if (len > skb->len)
		return NULL;
	if (len > skb_headlen(skb) && !__pskb_pull_tail(skb, (int)(len - skb_headlen(skb))))
		return NULL;
	return __skb_pull(skb, len);
}

// ---- Netlink attributes and messages ---------------------------------------------------------

int __nla_parse(struct nlattr **tb, int maxtype, const struct nlattr *head, int len,
		const struct nla_policy *policy, unsigned int validate, struct netlink_ext_ack *extack)
{
	const struct nlattr *nla;
	int rem;

	(void)policy;
	(void)validate;
	(void)extack;
	memset(tb, 0, sizeof(struct nlattr *) * (maxtype + 1));
	nla_for_each_attr(nla, head, len, rem) {
		u16 type = (u16)nla_type(nla);

		if (type > 0 && type <= maxtype)
			tb[type] = (struct nlattr *)nla;
	}
	return 0;
}

int nla_memcpy(void *dest, const struct nlattr *src, int count)
{
	int minlen = min_t(int, count, nla_len(src));

	memcpy(dest, nla_data(src), minlen);
	if (count > minlen)
		memset((u8 *)dest + minlen, 0, count - minlen);
	return minlen;
}

ssize_t nla_strscpy(char *dst, const struct nlattr *nla, size_t dstsize)
{
	size_t srclen = nla_len(nla);
	const char *src = nla_data(nla);

	if (srclen > 0 && src[srclen - 1] == '\0')
		srclen--;
	if (!dstsize)
		return -E2BIG;
	if (srclen >= dstsize) {
		memcpy(dst, src, dstsize - 1);
		dst[dstsize - 1] = 0;
		return -E2BIG;
	}
	memcpy(dst, src, srclen);
	dst[srclen] = 0;
	return (ssize_t)srclen;
}

char *nla_strdup(const struct nlattr *nla, gfp_t flags)
{
	return kstrndup(nla_data(nla), nla_len(nla), flags);
}

void *nla_memdup(const struct nlattr *src, gfp_t gfp)
{
	return kmemdup(nla_data(src), nla_len(src), gfp);
}

int nla_strcmp(const struct nlattr *nla, const char *str)
{
	int len = (int)strlen(str), attrlen = nla_len(nla), d;
	const char *data = nla_data(nla);

	if (attrlen > 0 && data[attrlen - 1] == '\0')
		attrlen--;
	d = attrlen - len;
	return d ? d : memcmp(data, str, len);
}

int nla_memcmp(const struct nlattr *nla, const void *data, size_t size)
{
	int d = (int)nla_len(nla) - (int)size;

	return d ? d : memcmp(nla_data(nla), data, size);
}

struct nlattr *nla_find(const struct nlattr *head, int len, int attrtype)
{
	const struct nlattr *nla;
	int rem;

	nla_for_each_attr(nla, head, len, rem)
		if (nla_type(nla) == attrtype)
			return (struct nlattr *)nla;
	return NULL;
}

struct sk_buff *nlmsg_new(size_t payload, gfp_t flags)
{
	return alloc_skb(nlmsg_total_size((int)payload), flags);
}

struct nlmsghdr *nlmsg_put(struct sk_buff *skb, u32 portid, u32 seq, int type, int payload, int flags)
{
	int size = nlmsg_msg_size(payload);
	struct nlmsghdr *nlh;

	if (skb_tailroom(skb) < nlmsg_total_size(payload))
		return NULL;
	nlh = skb_put(skb, NLMSG_ALIGN(size));
	nlh->nlmsg_type = (u16)type;
	nlh->nlmsg_len = (u32)size;
	nlh->nlmsg_flags = (u16)flags;
	nlh->nlmsg_pid = portid;
	nlh->nlmsg_seq = seq;
	if (NLMSG_ALIGN(size) - size)
		memset((u8 *)nlmsg_data(nlh) + payload, 0, NLMSG_ALIGN(size) - size);
	return nlh;
}

void nlmsg_trim(struct sk_buff *skb, const void *mark)
{
	if (mark) {
		WARN_ON((const unsigned char *)mark < skb->data);
		skb_trim(skb, (unsigned int)((const unsigned char *)mark - skb->data));
	}
}

struct nlattr *__nla_reserve(struct sk_buff *skb, int attrtype, int attrlen)
{
	struct nlattr *nla = skb_put(skb, nla_total_size(attrlen));

	nla->nla_type = (u16)attrtype;
	nla->nla_len = (u16)nla_attr_size(attrlen);
	memset((u8 *)nla + nla->nla_len, 0, nla_padlen(attrlen));
	return nla;
}

struct nlattr *nla_reserve(struct sk_buff *skb, int attrtype, int attrlen)
{
	if (unlikely(skb_tailroom(skb) < nla_total_size(attrlen)))
		return NULL;
	return __nla_reserve(skb, attrtype, attrlen);
}

void *nla_reserve_nohdr(struct sk_buff *skb, int attrlen)
{
	if (unlikely(skb_tailroom(skb) < NLA_ALIGN(attrlen)))
		return NULL;
	return skb_put_zero(skb, NLA_ALIGN(attrlen));
}

int nla_put(struct sk_buff *skb, int attrtype, int attrlen, const void *data)
{
	struct nlattr *nla = nla_reserve(skb, attrtype, attrlen);

	if (!nla)
		return -EMSGSIZE;
	if (attrlen)
		memcpy(nla_data(nla), data, attrlen);
	return 0;
}

int nla_put_nohdr(struct sk_buff *skb, int attrlen, const void *data)
{
	void *start = nla_reserve_nohdr(skb, attrlen);

	if (!start)
		return -EMSGSIZE;
	memcpy(start, data, attrlen);
	return 0;
}

int nla_append(struct sk_buff *skb, int attrlen, const void *data)
{
	if (unlikely(skb_tailroom(skb) < NLA_ALIGN(attrlen)))
		return -EMSGSIZE;
	skb_put_data(skb, data, attrlen);
	return 0;
}

// ---- Generic netlink --------------------------------------------------------------------------

#define MAX_FAMILIES 8

static struct genl_family *families[MAX_FAMILIES];
static int next_family_id = 0x20;
static unsigned int next_mcgrp = 1;
void (*ldh_genl_sink)(const struct genl_family *family, struct sk_buff *skb, u32 portid, unsigned int group);

int genl_register_family(struct genl_family *family)
{
	int i;

	for (i = 0; i < MAX_FAMILIES; i++) {
		if (!families[i]) {
			families[i] = family;
			family->id = next_family_id++;
			family->mcgrp_offset = next_mcgrp;
			next_mcgrp += family->n_mcgrps;
			return 0;
		}
	}
	return -ENOSPC;
}

int genl_unregister_family(const struct genl_family *family)
{
	int i;

	for (i = 0; i < MAX_FAMILIES; i++) {
		if (families[i] == family) {
			families[i] = NULL;
			return 0;
		}
	}
	return -ENOENT;
}

void *genlmsg_put(struct sk_buff *skb, u32 portid, u32 seq, const struct genl_family *family, int flags, u8 cmd)
{
	struct nlmsghdr *nlh = nlmsg_put(skb, portid, seq, family->id, GENL_HDRLEN + family->hdrsize, flags);
	struct genlmsghdr *hdr;

	if (!nlh)
		return NULL;
	hdr = nlmsg_data(nlh);
	hdr->cmd = cmd;
	hdr->version = (u8)family->version;
	hdr->reserved = 0;
	return (u8 *)hdr + GENL_HDRLEN;
}

int genlmsg_multicast_netns(const struct genl_family *family, struct net *net, struct sk_buff *skb, u32 portid,
			    unsigned int group, gfp_t flags)
{
	(void)net;
	(void)flags;
	if (ldh_genl_sink)
		ldh_genl_sink(family, skb, portid, group);
	kfree_skb(skb);
	return 0;
}

int genlmsg_unicast(struct net *net, struct sk_buff *skb, u32 portid)
{
	const struct nlmsghdr *nlh = nlmsg_hdr(skb);
	const struct genl_family *family = NULL;
	int i;

	(void)net;
	for (i = 0; i < MAX_FAMILIES; i++)
		if (families[i] && skb->len >= NLMSG_HDRLEN && families[i]->id == nlh->nlmsg_type)
			family = families[i];
	if (ldh_genl_sink && family)
		ldh_genl_sink(family, skb, portid, ~0U);
	kfree_skb(skb);
	return 0;
}

void genl_notify(const struct genl_family *family, struct sk_buff *skb, struct genl_info *info, u32 group, gfp_t flags)
{
	genlmsg_multicast_netns(family, &init_net, skb, info ? info->snd_portid : 0, group, flags);
}

const struct genl_family *ldh_genl_family(const char *name)
{
	int i;

	for (i = 0; i < MAX_FAMILIES; i++)
		if (families[i] && !strcmp(families[i]->name, name))
			return families[i];
	return NULL;
}

int ldh_genl_call(const char *name, struct sk_buff *msg, u32 portid)
{
	const struct genl_family *family = ldh_genl_family(name);
	struct nlmsghdr *nlh = nlmsg_hdr(msg);
	struct genlmsghdr *hdr = nlmsg_data(nlh);
	struct genl_split_ops op = { 0 };
	struct genl_info info = { 0 };
	struct netlink_ext_ack extack = { 0 };
	struct nlattr **attrs;
	int i, err;
	bool found = false;

	if (!family)
		return -ENOENT;
	for (i = 0; i < family->n_ops && !found; i++) {
		if (family->ops[i].cmd == hdr->cmd && family->ops[i].doit) {
			op.doit = family->ops[i].doit;
			op.internal_flags = family->ops[i].internal_flags;
			op.flags = family->ops[i].flags;
			found = true;
		}
	}
	for (i = 0; i < family->n_small_ops && !found; i++) {
		if (family->small_ops[i].cmd == hdr->cmd && family->small_ops[i].doit) {
			op.doit = family->small_ops[i].doit;
			op.internal_flags = family->small_ops[i].internal_flags;
			op.flags = family->small_ops[i].flags;
			found = true;
		}
	}
	for (i = 0; i < family->n_split_ops && !found; i++) {
		if (family->split_ops[i].cmd == hdr->cmd && (family->split_ops[i].flags & GENL_CMD_CAP_DO)) {
			op = family->split_ops[i];
			found = true;
		}
	}
	if (!found)
		return -EOPNOTSUPP;
	op.cmd = hdr->cmd;
	attrs = kcalloc(family->maxattr + 1, sizeof(*attrs), GFP_KERNEL);
	if (!attrs)
		return -ENOMEM;
	NETLINK_CB(msg).portid = portid;
	__nla_parse(attrs, (int)family->maxattr, nlmsg_attrdata(nlh, GENL_HDRLEN + family->hdrsize),
		    nlmsg_attrlen(nlh, GENL_HDRLEN + family->hdrsize), NULL, 0, NULL);
	info.snd_seq = nlh->nlmsg_seq;
	info.snd_portid = portid;
	info.family = family;
	info.nlhdr = nlh;
	info.genlhdr = hdr;
	info.attrs = attrs;
	info._net.net = &init_net;
	info.extack = &extack;
	err = 0;
	if (family->pre_doit)
		err = family->pre_doit(&op, msg, &info);
	if (!err) {
		err = op.doit(msg, &info);
		if (family->post_doit)
			family->post_doit(&op, msg, &info);
	}
	if (err && extack._msg)
		pr_info("%s: command %u: %d (%s)\n", family->name, hdr->cmd, err, extack._msg);
	kfree(attrs);
	return err;
}
