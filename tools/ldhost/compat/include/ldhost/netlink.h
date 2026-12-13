/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: netlink and generic netlink inside one process (13.12), the
 * network namespace (only init_net), sockets as far as the wireless stack
 * looks at them, netdevice notifiers. netlink.c.
 *
 * There are no sockets: a message is an sk_buff with the netlink header, the
 * generic netlink header and attributes, built by the same nla_put/genlmsg_put
 * as in Linux. genlmsg_multicast/unicast hand it to the host (ldh_genl_sink,
 * set by the Wi-Fi bridge: the events of nl80211 and the frames of
 * mac80211_hwsim to its medium), and ldh_genl_call() runs a command of a
 * registered family on a message the host built, as a socket would.
 */
#ifndef LDHOST_NETLINK_H
#define LDHOST_NETLINK_H

#include <ldhost/types.h>
#include <ldhost/net.h>
#include <ldhost/kmore.h>

/* ---- Network namespace: one ------------------------------------------------------ */

struct user_namespace { int unused; };
struct ns_common { unsigned int inum; };
struct net {
	refcount_t ns_refcnt;
	struct list_head list;
	struct user_namespace *user_ns;
	struct ns_common ns;
	int ifindex;
};
typedef struct { struct net *net; } possible_net_t;
extern struct net init_net;
extern struct user_namespace init_user_ns;
#define read_pnet(pnet) ((pnet)->net)
#define write_pnet(pnet, n) ((pnet)->net = (n))
#define net_eq(a, b) ((a) == (b))
#define get_net(n) (n)
#define put_net(n) do { (void)(n); } while (0)
#define maybe_get_net(n) (n)
#define get_net_track(n, t, g) (n)
#define put_net_track(n, t) do { } while (0)
typedef struct { int unused; } netns_tracker;
#define check_net(n) true
#define for_each_net(n) for ((n) = &init_net; (n); (n) = NULL)
#define for_each_net_rcu(n) for_each_net(n)
#undef dev_net
#define dev_net(dev) (&init_net)
#undef dev_net_set
#define dev_net_set(dev, net) do { (void)(dev); (void)(net); } while (0)
struct pernet_operations {
	struct list_head list;
	int (*init)(struct net *net);
	void (*pre_exit)(struct net *net);
	void (*exit)(struct net *net);
	void (*exit_batch)(struct list_head *net_exit_list);
	unsigned int * const id;
	const size_t size;
};
int register_pernet_device(struct pernet_operations *ops);
void unregister_pernet_device(struct pernet_operations *ops);
#define register_pernet_subsys register_pernet_device
#define unregister_pernet_subsys unregister_pernet_device
void *net_generic(const struct net *net, unsigned int id);
#define dev_change_net_namespace(dev, net, pat) (-EOPNOTSUPP)
#define get_net_ns_by_pid(pid) ERR_PTR(-EOPNOTSUPP)
#define get_net_ns_by_fd(fd) ERR_PTR(-EOPNOTSUPP)
#define ns_capable(ns, cap) true
#define capable(cap) true
#define file_ns_capable(f, ns, cap) true
#define CAP_NET_ADMIN 12
#define CAP_NET_RAW 13
#define current_user_ns() (&init_user_ns)
#define GLOBAL_ROOT_UID ((kuid_t){ 0 })
#define GLOBAL_ROOT_GID ((kgid_t){ 0 })

/* ---- Sockets: what the stack reads of skb->sk --------------------------------- */

struct sock {
	struct net *ldh_net;
	u16 sk_protocol;
	u16 sk_type;
	u32 sk_mark;
	u32 sk_priority;
	refcount_t sk_refcnt;
	unsigned long sk_flags;
	u8 sk_txtime_report_errors:1;
	u32 sk_tskey;
	atomic_t sk_wmem_alloc;
};
#define sock_net(sk) (&init_net)
#define sock_hold(sk) do { } while (0)
#define sock_put(sk) do { } while (0)
#define sock_flag(sk, f) false
#define skb_orphan(skb) do { (skb)->sk = NULL; } while (0)
#define skb_set_owner_w(skb, sk) do { (skb)->sk = (sk); } while (0)
#define sock_queue_err_skb(sk, skb) (kfree_skb(skb), 0)
#define sock_tx_timestamp(sk, a, b) do { } while (0)
#define skb_complete_wifi_ack(skb, acked) kfree_skb(skb)
#define skb_complete_tx_timestamp(skb, hw) kfree_skb(skb)
#define skb_tstamp_tx(skb, hw) do { } while (0)
#define sk_fullsock(sk) true
#define sock_i_uid(sk) GLOBAL_ROOT_UID

/* ---- netdevice notifiers --------------------------------------------------------- */

#undef NOTIFY_DONE
#undef NOTIFY_OK
#undef NOTIFY_BAD
#define NOTIFY_DONE 0x0000
#define NOTIFY_OK 0x0001
#define NOTIFY_STOP_MASK 0x8000
#define NOTIFY_BAD (NOTIFY_STOP_MASK | 0x0002)
#define NOTIFY_STOP (NOTIFY_OK | NOTIFY_STOP_MASK)
#define notifier_from_errno(err) ((err) ? (NOTIFY_STOP_MASK | (NOTIFY_OK - (err))) : NOTIFY_OK)
#define notifier_to_errno(ret) ({ int __r = (ret) & ~NOTIFY_STOP_MASK; __r > NOTIFY_OK ? NOTIFY_OK - __r : 0; })
enum netdev_cmd {
	NETDEV_UP = 1, NETDEV_DOWN, NETDEV_REBOOT, NETDEV_CHANGE, NETDEV_REGISTER, NETDEV_UNREGISTER,
	NETDEV_CHANGEMTU, NETDEV_CHANGEADDR, NETDEV_PRE_CHANGEADDR, NETDEV_GOING_DOWN, NETDEV_CHANGENAME,
	NETDEV_FEAT_CHANGE, NETDEV_BONDING_FAILOVER, NETDEV_PRE_UP, NETDEV_PRE_TYPE_CHANGE,
	NETDEV_POST_TYPE_CHANGE, NETDEV_POST_INIT, NETDEV_PRE_UNINIT, NETDEV_RELEASE, NETDEV_NOTIFY_PEERS,
	NETDEV_JOIN, NETDEV_CHANGEUPPER, NETDEV_RESEND_IGMP, NETDEV_PRECHANGEMTU, NETDEV_CHANGEINFODATA,
	NETDEV_BONDING_INFO, NETDEV_PRECHANGEUPPER, NETDEV_CHANGELOWERSTATE, NETDEV_UDP_TUNNEL_PUSH_INFO,
	NETDEV_UDP_TUNNEL_DROP_INFO, NETDEV_CHANGE_TX_QUEUE_LEN, NETDEV_CVLAN_FILTER_PUSH_INFO,
	NETDEV_CVLAN_FILTER_DROP_INFO, NETDEV_SVLAN_FILTER_PUSH_INFO, NETDEV_SVLAN_FILTER_DROP_INFO,
	NETDEV_OFFLOAD_XSTATS_ENABLE, NETDEV_OFFLOAD_XSTATS_DISABLE, NETDEV_OFFLOAD_XSTATS_REPORT_USED,
	NETDEV_OFFLOAD_XSTATS_REPORT_DELTA, NETDEV_XDP_FEAT_CHANGE,
};
struct netdev_notifier_info { struct net_device *dev; struct netlink_ext_ack *extack; };
#define netdev_notifier_info_to_dev(info) (((struct netdev_notifier_info *)(info))->dev)
int register_netdevice_notifier(struct notifier_block *nb);
int unregister_netdevice_notifier(struct notifier_block *nb);
#undef call_netdevice_notifiers
int call_netdevice_notifiers(unsigned long val, struct net_device *dev);
/* register_netdevice (RTNL held) of a wireless interface: an ifindex, the
 * list of the host, NETDEV_REGISTER to the notifiers (cfg80211 links its
 * wireless_dev). Not handed to the kernel: the Wi-Fi bridge does that. A
 * device without ieee80211_ptr goes the way of register_netdev (net.c). */
int ldh_register_netdevice(struct net_device *dev);
void ldh_unregister_netdevice(struct net_device *dev);
#undef register_netdevice
#undef unregister_netdevice
#define register_netdevice ldh_register_netdevice
#define unregister_netdevice ldh_unregister_netdevice
#define unregister_netdevice_queue(dev, head) ldh_unregister_netdevice(dev)
#define unregister_netdevice_many(head) do { } while (0)
/* dev_open/dev_close of a wireless interface: ndo_open/ndo_stop, IFF_UP,
 * NETDEV_PRE_UP/UP/GOING_DOWN/DOWN. */
int ldh_wdev_open(struct net_device *dev);
void ldh_wdev_close(struct net_device *dev);
#define BLOCKING_NOTIFIER_HEAD(name) struct notifier_block *name = NULL
#define ATOMIC_NOTIFIER_HEAD(name) struct notifier_block *name = NULL

/* ---- Netlink messages ------------------------------------------------------------- */

struct nlmsghdr { u32 nlmsg_len; u16 nlmsg_type; u16 nlmsg_flags; u32 nlmsg_seq; u32 nlmsg_pid; };
struct nlattr { u16 nla_len; u16 nla_type; };
struct genlmsghdr { u8 cmd; u8 version; u16 reserved; };
struct nla_bitfield32 { u32 value; u32 selector; };
#define NLM_F_REQUEST 0x01
#define NLM_F_MULTI 0x02
#define NLM_F_ACK 0x04
#define NLM_F_ECHO 0x08
#define NLM_F_DUMP_INTR 0x10
#define NLM_F_DUMP_FILTERED 0x20
#define NLM_F_ROOT 0x100
#define NLM_F_MATCH 0x200
#define NLM_F_ATOMIC 0x400
#define NLM_F_DUMP (NLM_F_ROOT | NLM_F_MATCH)
#define NLM_F_REPLACE 0x100
#define NLM_F_EXCL 0x200
#define NLM_F_CREATE 0x400
#define NLM_F_APPEND 0x800
#define NLMSG_NOOP 0x1
#define NLMSG_ERROR 0x2
#define NLMSG_DONE 0x3
#define NLMSG_OVERRUN 0x4
#define NLMSG_MIN_TYPE 0x10
#define NLMSG_ALIGNTO 4U
#define NLMSG_ALIGN(len) (((len) + NLMSG_ALIGNTO - 1) & ~(NLMSG_ALIGNTO - 1))
#define NLMSG_HDRLEN ((int)NLMSG_ALIGN(sizeof(struct nlmsghdr)))
#define NLMSG_LENGTH(len) ((len) + NLMSG_HDRLEN)
#define NLMSG_DEFAULT_SIZE (PAGE_SIZE - NLMSG_HDRLEN)
#define NLMSG_GOODSIZE NLMSG_DEFAULT_SIZE
#define NLA_ALIGNTO 4
#define NLA_ALIGN(len) (((len) + NLA_ALIGNTO - 1) & ~(NLA_ALIGNTO - 1))
#define NLA_HDRLEN ((int)NLA_ALIGN(sizeof(struct nlattr)))
#define NLA_F_NESTED (1 << 15)
#define NLA_F_NET_BYTEORDER (1 << 14)
#define NLA_TYPE_MASK ~(NLA_F_NESTED | NLA_F_NET_BYTEORDER)
#define GENL_HDRLEN NLMSG_ALIGN(sizeof(struct genlmsghdr))
#define GENL_NAMSIZ 16
#define GENL_ID_GENERATE 0
#define GENL_ADMIN_PERM 0x01
#define GENL_CMD_CAP_DO 0x02
#define GENL_CMD_CAP_DUMP 0x04
#define GENL_CMD_CAP_HASPOL 0x08
#define GENL_UNS_ADMIN_PERM 0x10
#define GENL_MCAST_CAP_NET_ADMIN 0x01
#define GENL_MCAST_CAP_SYS_ADMIN 0x02
#define GENL_DONT_VALIDATE_STRICT 0x01
#define GENL_DONT_VALIDATE_DUMP 0x02
#define GENL_DONT_VALIDATE_DUMP_STRICT 0x04
#define NETLINK_GENERIC 16
#define NETLINK_URELEASE 0x0001
#define NETLINK_CB(skb) (*(struct netlink_skb_parms *)&((skb)->cb))
struct netlink_skb_parms { u32 portid; u32 dst_group; u32 flags; struct sock *sk; bool nsid_is_set; int nsid; };
struct netlink_notify { struct net *net; u32 portid; int protocol; };
int netlink_register_notifier(struct notifier_block *nb);
int netlink_unregister_notifier(struct notifier_block *nb);
#define netlink_capable(skb, cap) true
#define netlink_ns_capable(skb, ns, cap) true
#define netlink_net_capable(skb, cap) true

/* Error messages for the requester: kept in the ack, shown in the log. */
#undef NL_SET_ERR_MSG
#define NL_SET_ERR_MSG(extack, msg) do { struct netlink_ext_ack *__ea = (extack); if (__ea) __ea->_msg = (msg); } while (0)
#define NL_SET_ERR_MSG_MOD NL_SET_ERR_MSG
#define NL_SET_ERR_MSG_FMT(extack, fmt, ...) NL_SET_ERR_MSG(extack, fmt)
#define NL_SET_ERR_MSG_FMT_MOD NL_SET_ERR_MSG_FMT
#define NL_SET_BAD_ATTR(extack, attr) do { (void)(extack); (void)(attr); } while (0)
#define NL_SET_BAD_ATTR_POLICY(extack, attr, pol) do { (void)(extack); } while (0)
#define NL_SET_ERR_MSG_ATTR(extack, attr, msg) NL_SET_ERR_MSG(extack, msg)
#define NL_SET_ERR_MSG_ATTR_POL(extack, attr, pol, msg) NL_SET_ERR_MSG(extack, msg)
#define NL_SET_ERR_MSG_ATTR_POL_FMT(extack, attr, pol, fmt, ...) NL_SET_ERR_MSG(extack, fmt)
#define NL_REQ_ATTR_CHECK(extack, nest, tb, type) ({ !(tb)[type]; })
#define GENL_SET_ERR_MSG(info, msg) NL_SET_ERR_MSG((info)->extack, msg)
#define GENL_SET_ERR_MSG_FMT(info, msg, ...) NL_SET_ERR_MSG((info)->extack, msg)
#define GENL_REQ_ATTR_CHECK(info, attr) ({ !(info)->attrs[attr]; })
#define nl_set_extack_cookie_u64(extack, cookie) do { (void)(extack); (void)(cookie); } while (0)

/* Attribute types and policies. The policies are kept as data (the bridge
 * does not validate: it builds its own requests). */
enum {
	NLA_UNSPEC, NLA_U8, NLA_U16, NLA_U32, NLA_U64, NLA_STRING, NLA_FLAG, NLA_MSECS, NLA_NESTED,
	NLA_NESTED_ARRAY, NLA_NUL_STRING, NLA_BINARY, NLA_S8, NLA_S16, NLA_S32, NLA_S64, NLA_BITFIELD32,
	NLA_REJECT, NLA_BE16, NLA_BE32, NLA_SINT, NLA_UINT, __NLA_TYPE_MAX,
};
#define NLA_TYPE_MAX (__NLA_TYPE_MAX - 1)
enum nla_policy_validation {
	NLA_VALIDATE_NONE, NLA_VALIDATE_RANGE, NLA_VALIDATE_RANGE_WARN_TOO_LONG, NLA_VALIDATE_MIN,
	NLA_VALIDATE_MAX, NLA_VALIDATE_MASK, NLA_VALIDATE_RANGE_PTR, NLA_VALIDATE_FUNCTION,
};
struct netlink_range_validation { u64 min, max; };
struct netlink_range_validation_signed { s64 min, max; };
struct nla_policy {
	u8 type;
	u8 validation_type;
	u16 len;
	union {
		u16 strict_start_type;
		const u32 bitfield32_valid;
		const u32 mask;
		const char *reject_message;
		const struct nla_policy *nested_policy;
		const struct netlink_range_validation *range;
		const struct netlink_range_validation_signed *range_signed;
		struct { s16 min, max; };
		int (*validate)(const struct nlattr *attr, struct netlink_ext_ack *extack);
	};
};
#define NLA_POLICY_ETH_ADDR NLA_POLICY_EXACT_LEN(ETH_ALEN)
#define NLA_POLICY_ETH_ADDR_COMPAT NLA_POLICY_EXACT_LEN_WARN(ETH_ALEN)
#define _NLA_POLICY_NESTED(maxattr, policy) { .type = NLA_NESTED, .nested_policy = policy, .len = maxattr }
#define _NLA_POLICY_NESTED_ARRAY(maxattr, policy) { .type = NLA_NESTED_ARRAY, .nested_policy = policy, .len = maxattr }
#define NLA_POLICY_NESTED(policy) _NLA_POLICY_NESTED(ARRAY_SIZE(policy) - 1, policy)
#define NLA_POLICY_NESTED_ARRAY(policy) _NLA_POLICY_NESTED_ARRAY(ARRAY_SIZE(policy) - 1, policy)
#define NLA_POLICY_BITFIELD32(valid) { .type = NLA_BITFIELD32, .bitfield32_valid = valid }
#define NLA_POLICY_RANGE(tp, _min, _max) { .type = (tp), .validation_type = NLA_VALIDATE_RANGE, .min = _min, .max = _max }
#define NLA_POLICY_FULL_RANGE(tp, _range) { .type = (tp), .validation_type = NLA_VALIDATE_RANGE_PTR, .range = _range }
#define NLA_POLICY_FULL_RANGE_SIGNED(tp, _range) { .type = (tp), .validation_type = NLA_VALIDATE_RANGE_PTR, .range_signed = _range }
#define NLA_POLICY_MIN(tp, _min) { .type = (tp), .validation_type = NLA_VALIDATE_MIN, .min = _min }
#define NLA_POLICY_MAX(tp, _max) { .type = (tp), .validation_type = NLA_VALIDATE_MAX, .max = _max }
#define NLA_POLICY_MASK(tp, _mask) { .type = (tp), .validation_type = NLA_VALIDATE_MASK, .mask = _mask }
#define NLA_POLICY_VALIDATE_FN(tp, fn, ...) { .type = (tp), .validation_type = NLA_VALIDATE_FUNCTION, .validate = fn, .len = 0 __VA_OPT__(+ __VA_ARGS__) }
#define NLA_POLICY_EXACT_LEN(_len) NLA_POLICY_RANGE(NLA_BINARY, _len, _len)
#define NLA_POLICY_EXACT_LEN_WARN(_len) { .type = NLA_BINARY, .validation_type = NLA_VALIDATE_RANGE_WARN_TOO_LONG, .min = _len, .max = _len }
#define NLA_POLICY_MIN_LEN(_len) NLA_POLICY_MIN(NLA_BINARY, _len)
#define NLA_POLICY_MAX_LEN(_len) NLA_POLICY_MAX(NLA_BINARY, _len)
#define NLA_POLICY_NESTED_ARRAY_DEPRECATED NLA_POLICY_NESTED_ARRAY

static inline int nla_attr_size(int payload) { return NLA_HDRLEN + payload; }
static inline int nla_total_size(int payload) { return NLA_ALIGN(nla_attr_size(payload)); }
static inline int nla_total_size_64bit(int payload) { return NLA_ALIGN(nla_attr_size(payload)) + NLA_ALIGN(nla_attr_size(0)); }
static inline int nla_padlen(int payload) { return nla_total_size(payload) - nla_attr_size(payload); }
static inline int nla_type(const struct nlattr *nla) { return nla->nla_type & NLA_TYPE_MASK; }
static inline void *nla_data(const struct nlattr *nla) { return (char *)nla + NLA_HDRLEN; }
static inline u16 nla_len(const struct nlattr *nla) { return nla->nla_len - NLA_HDRLEN; }
static inline int nla_ok(const struct nlattr *nla, int remaining)
{ return remaining >= (int)sizeof(*nla) && nla->nla_len >= sizeof(*nla) && nla->nla_len <= remaining; }
static inline struct nlattr *nla_next(const struct nlattr *nla, int *remaining)
{ unsigned int totlen = NLA_ALIGN(nla->nla_len); *remaining -= totlen; return (struct nlattr *)((char *)nla + totlen); }
#define nla_for_each_attr(pos, head, len, rem) \
	for (pos = head, rem = len; nla_ok(pos, rem); pos = nla_next(pos, &(rem)))
#define nla_for_each_attr_type(pos, type, head, len, rem) \
	nla_for_each_attr(pos, head, len, rem) if (nla_type(pos) == type)
#define nla_for_each_nested(pos, nla, rem) nla_for_each_attr(pos, nla_data(nla), nla_len(nla), rem)
#define nla_for_each_nested_type(pos, type, nla, rem) nla_for_each_attr_type(pos, type, nla_data(nla), nla_len(nla), rem)
static inline u8 nla_get_u8(const struct nlattr *nla) { return *(u8 *)nla_data(nla); }
static inline u16 nla_get_u16(const struct nlattr *nla) { u16 v; memcpy(&v, nla_data(nla), 2); return v; }
static inline u32 nla_get_u32(const struct nlattr *nla) { u32 v; memcpy(&v, nla_data(nla), 4); return v; }
static inline u64 nla_get_u64(const struct nlattr *nla) { u64 v; memcpy(&v, nla_data(nla), 8); return v; }
static inline s8 nla_get_s8(const struct nlattr *nla) { return (s8)nla_get_u8(nla); }
static inline s16 nla_get_s16(const struct nlattr *nla) { return (s16)nla_get_u16(nla); }
static inline s32 nla_get_s32(const struct nlattr *nla) { return (s32)nla_get_u32(nla); }
static inline s64 nla_get_s64(const struct nlattr *nla) { return (s64)nla_get_u64(nla); }
static inline __be16 nla_get_be16(const struct nlattr *nla) { return (__be16)nla_get_u16(nla); }
static inline __be32 nla_get_be32(const struct nlattr *nla) { return (__be32)nla_get_u32(nla); }
static inline __le16 nla_get_le16(const struct nlattr *nla) { return (__le16)nla_get_u16(nla); }
static inline __le32 nla_get_le32(const struct nlattr *nla) { return (__le32)nla_get_u32(nla); }
static inline __be32 nla_get_in_addr(const struct nlattr *nla) { return nla_get_be32(nla); }
static inline int nla_get_flag(const struct nlattr *nla) { return !!nla; }
static inline unsigned long nla_get_msecs(const struct nlattr *nla) { return msecs_to_jiffies((unsigned long)nla_get_u64(nla)); }
static inline u64 nla_get_uint(const struct nlattr *nla) { return nla_len(nla) == 4 ? nla_get_u32(nla) : nla_get_u64(nla); }
static inline s64 nla_get_sint(const struct nlattr *nla) { return nla_len(nla) == 4 ? nla_get_s32(nla) : nla_get_s64(nla); }
static inline struct nla_bitfield32 nla_get_bitfield32(const struct nlattr *nla) { struct nla_bitfield32 v; memcpy(&v, nla_data(nla), sizeof(v)); return v; }
#define nla_get_u8_default(nla, d) ((nla) ? nla_get_u8(nla) : (d))
#define nla_get_u16_default(nla, d) ((nla) ? nla_get_u16(nla) : (d))
#define nla_get_u32_default(nla, d) ((nla) ? nla_get_u32(nla) : (d))
#define nla_get_s32_default(nla, d) ((nla) ? nla_get_s32(nla) : (d))
int nla_memcpy(void *dest, const struct nlattr *src, int count);
ssize_t nla_strscpy(char *dst, const struct nlattr *nla, size_t dstsize);
char *nla_strdup(const struct nlattr *nla, gfp_t flags);
int nla_strcmp(const struct nlattr *nla, const char *str);
int nla_memcmp(const struct nlattr *nla, const void *data, size_t size);
struct nlattr *nla_find(const struct nlattr *head, int len, int attrtype);
#define nla_find_nested(nla, type) nla_find(nla_data(nla), nla_len(nla), type)
/* Parse attributes into tb[0..maxtype] (no policy check: the policy only
 * says how many). */
int __nla_parse(struct nlattr **tb, int maxtype, const struct nlattr *head, int len,
		const struct nla_policy *policy, unsigned int validate, struct netlink_ext_ack *extack);
#define nla_parse(tb, maxtype, head, len, policy, extack) __nla_parse(tb, maxtype, head, len, policy, 0, extack)
#define nla_parse_deprecated nla_parse
#define nla_parse_deprecated_strict nla_parse
#define nla_parse_nested(tb, maxtype, nla, policy, extack) __nla_parse(tb, maxtype, nla_data(nla), nla_len(nla), policy, 0, extack)
#define nla_parse_nested_deprecated nla_parse_nested
#define nla_validate_nested(start, maxtype, policy, extack) 0
#define nla_validate_nested_deprecated nla_validate_nested
#define nla_validate(head, len, maxtype, policy, extack) 0
#define nla_policy_len(p, n) 0
#define nlmsg_parse(nlh, hdrlen, tb, maxtype, policy, extack) \
	__nla_parse(tb, maxtype, nlmsg_attrdata(nlh, hdrlen), nlmsg_attrlen(nlh, hdrlen), policy, 0, extack)
#define nlmsg_parse_deprecated nlmsg_parse
#define nlmsg_validate_deprecated(nlh, hdrlen, maxtype, policy, extack) 0

/* Building: an sk_buff whose data is the message. */
static inline int nlmsg_msg_size(int payload) { return NLMSG_HDRLEN + payload; }
static inline int nlmsg_total_size(int payload) { return NLMSG_ALIGN(nlmsg_msg_size(payload)); }
static inline void *nlmsg_data(const struct nlmsghdr *nlh) { return (unsigned char *)nlh + NLMSG_HDRLEN; }
static inline int nlmsg_len(const struct nlmsghdr *nlh) { return nlh->nlmsg_len - NLMSG_HDRLEN; }
static inline struct nlattr *nlmsg_attrdata(const struct nlmsghdr *nlh, int hdrlen)
{ return (struct nlattr *)((unsigned char *)nlmsg_data(nlh) + NLMSG_ALIGN(hdrlen)); }
static inline int nlmsg_attrlen(const struct nlmsghdr *nlh, int hdrlen) { return nlmsg_len(nlh) - NLMSG_ALIGN(hdrlen); }
#define nlmsg_hdr(skb) ((struct nlmsghdr *)(skb)->data)
struct sk_buff *nlmsg_new(size_t payload, gfp_t flags);
#define nlmsg_free(skb) kfree_skb(skb)
#define nlmsg_consume(skb) kfree_skb(skb)
struct nlmsghdr *nlmsg_put(struct sk_buff *skb, u32 portid, u32 seq, int type, int payload, int flags);
static inline void nlmsg_end(struct sk_buff *skb, struct nlmsghdr *nlh) { nlh->nlmsg_len = (u32)(skb_tail_pointer(skb) - (unsigned char *)nlh); }
void nlmsg_trim(struct sk_buff *skb, const void *mark);
#define nlmsg_cancel(skb, nlh) nlmsg_trim(skb, nlh)
#define nlmsg_get_pos(skb) skb_tail_pointer(skb)
struct nlattr *__nla_reserve(struct sk_buff *skb, int attrtype, int attrlen);
struct nlattr *nla_reserve(struct sk_buff *skb, int attrtype, int attrlen);
#define nla_reserve_64bit(skb, type, len, pad) nla_reserve(skb, type, len)
void *nla_reserve_nohdr(struct sk_buff *skb, int attrlen);
int nla_put(struct sk_buff *skb, int attrtype, int attrlen, const void *data);
#define nla_put_64bit(skb, type, len, data, pad) nla_put(skb, type, len, data)
int nla_put_nohdr(struct sk_buff *skb, int attrlen, const void *data);
int nla_append(struct sk_buff *skb, int attrlen, const void *data);
static inline int nla_put_u8(struct sk_buff *skb, int t, u8 v) { return nla_put(skb, t, 1, &v); }
static inline int nla_put_u16(struct sk_buff *skb, int t, u16 v) { return nla_put(skb, t, 2, &v); }
static inline int nla_put_u32(struct sk_buff *skb, int t, u32 v) { return nla_put(skb, t, 4, &v); }
static inline int nla_put_u64_64bit(struct sk_buff *skb, int t, u64 v, int pad) { return nla_put(skb, t, 8, &v); }
static inline int nla_put_s8(struct sk_buff *skb, int t, s8 v) { return nla_put(skb, t, 1, &v); }
static inline int nla_put_s16(struct sk_buff *skb, int t, s16 v) { return nla_put(skb, t, 2, &v); }
static inline int nla_put_s32(struct sk_buff *skb, int t, s32 v) { return nla_put(skb, t, 4, &v); }
static inline int nla_put_s64(struct sk_buff *skb, int t, s64 v, int pad) { return nla_put(skb, t, 8, &v); }
static inline int nla_put_be16(struct sk_buff *skb, int t, __be16 v) { return nla_put(skb, t, 2, &v); }
static inline int nla_put_be32(struct sk_buff *skb, int t, __be32 v) { return nla_put(skb, t, 4, &v); }
static inline int nla_put_le16(struct sk_buff *skb, int t, __le16 v) { return nla_put(skb, t, 2, &v); }
static inline int nla_put_le32(struct sk_buff *skb, int t, __le32 v) { return nla_put(skb, t, 4, &v); }
static inline int nla_put_in_addr(struct sk_buff *skb, int t, __be32 v) { return nla_put_be32(skb, t, v); }
static inline int nla_put_flag(struct sk_buff *skb, int t) { return nla_put(skb, t, 0, NULL); }
static inline int nla_put_string(struct sk_buff *skb, int t, const char *s) { return nla_put(skb, t, (int)strlen(s) + 1, s); }
static inline int nla_put_msecs(struct sk_buff *skb, int t, unsigned long j, int pad) { u64 v = jiffies_to_msecs(j); return nla_put(skb, t, 8, &v); }
static inline int nla_put_uint(struct sk_buff *skb, int t, u64 v) { u32 v32 = (u32)v; return v == v32 ? nla_put_u32(skb, t, v32) : nla_put(skb, t, 8, &v); }
static inline int nla_put_sint(struct sk_buff *skb, int t, s64 v) { s32 v32 = (s32)v; return v == v32 ? nla_put_s32(skb, t, v32) : nla_put(skb, t, 8, &v); }
static inline int nla_put_bitfield32(struct sk_buff *skb, int t, u32 value, u32 selector)
{ struct nla_bitfield32 tmp = { value, selector }; return nla_put(skb, t, sizeof(tmp), &tmp); }
static inline struct nlattr *nla_nest_start_noflag(struct sk_buff *skb, int t)
{ struct nlattr *start = (struct nlattr *)skb_tail_pointer(skb); if (nla_put(skb, t, 0, NULL) < 0) return NULL; return start; }
static inline struct nlattr *nla_nest_start(struct sk_buff *skb, int t) { return nla_nest_start_noflag(skb, t | NLA_F_NESTED); }
static inline int nla_nest_end(struct sk_buff *skb, struct nlattr *start)
{ start->nla_len = (u16)(skb_tail_pointer(skb) - (unsigned char *)start); return skb->len; }
#define nla_nest_cancel(skb, start) nlmsg_trim(skb, start)

/* ---- Generic netlink ------------------------------------------------------------- */

struct netlink_callback;
struct genl_info;
struct genl_split_ops;
struct genl_ops {
	int (*doit)(struct sk_buff *skb, struct genl_info *info);
	int (*start)(struct netlink_callback *cb);
	int (*dumpit)(struct sk_buff *skb, struct netlink_callback *cb);
	int (*done)(struct netlink_callback *cb);
	const struct nla_policy *policy;
	unsigned int maxattr;
	u8 cmd;
	u8 internal_flags;
	u8 flags;
	u8 validate;
};
struct genl_small_ops {
	int (*doit)(struct sk_buff *skb, struct genl_info *info);
	int (*dumpit)(struct sk_buff *skb, struct netlink_callback *cb);
	u8 cmd;
	u8 internal_flags;
	u8 flags;
	u8 validate;
};
struct genl_split_ops {
	union {
		struct {
			int (*pre_doit)(const struct genl_split_ops *ops, struct sk_buff *skb, struct genl_info *info);
			int (*doit)(struct sk_buff *skb, struct genl_info *info);
			void (*post_doit)(const struct genl_split_ops *ops, struct sk_buff *skb, struct genl_info *info);
		};
		struct {
			int (*start)(struct netlink_callback *cb);
			int (*dumpit)(struct sk_buff *skb, struct netlink_callback *cb);
			int (*done)(struct netlink_callback *cb);
		};
	};
	const struct nla_policy *policy;
	unsigned int maxattr;
	u8 cmd;
	u8 internal_flags;
	u8 flags;
	u8 validate;
};
struct genl_multicast_group { char name[GENL_NAMSIZ]; u8 flags; };
struct genl_family {
	unsigned int hdrsize;
	char name[GENL_NAMSIZ];
	unsigned int version;
	unsigned int maxattr;
	u8 netnsok:1;
	u8 parallel_ops:1;
	u8 n_ops;
	u8 n_small_ops;
	u8 n_split_ops;
	u8 n_mcgrps;
	u8 resv_start_op;
	const struct nla_policy *policy;
	int (*pre_doit)(const struct genl_split_ops *ops, struct sk_buff *skb, struct genl_info *info);
	void (*post_doit)(const struct genl_split_ops *ops, struct sk_buff *skb, struct genl_info *info);
	int (*bind)(int mcgrp);
	void (*unbind)(int mcgrp);
	const struct genl_ops *ops;
	const struct genl_small_ops *small_ops;
	const struct genl_split_ops *split_ops;
	const struct genl_multicast_group *mcgrps;
	struct module *module;
	size_t sock_priv_size;
	void (*sock_priv_init)(void *priv);
	void (*sock_priv_destroy)(void *priv);
	int id;
	unsigned int mcgrp_offset;
};
struct genl_info {
	u32 snd_seq;
	u32 snd_portid;
	const struct genl_family *family;
	const struct nlmsghdr *nlhdr;
	struct genlmsghdr *genlhdr;
	struct nlattr **attrs;
	possible_net_t _net;
	void *user_ptr[2];
	struct netlink_ext_ack *extack;
};
struct netlink_callback {
	struct sk_buff *skb;
	const struct nlmsghdr *nlh;
	int (*dump)(struct sk_buff *skb, struct netlink_callback *cb);
	int (*done)(struct netlink_callback *cb);
	void *data;
	struct module *module;
	struct netlink_ext_ack *extack;
	u16 family;
	u16 answer_flags;
	u32 min_dump_alloc;
	unsigned int prev_seq, seq;
	int flags;
	bool strict_check;
	union { u8 ctx[48]; long args[6]; };
};
struct genl_dumpit_info { struct genl_split_ops op; struct genl_info info; };
static inline const struct genl_dumpit_info *genl_dumpit_info(struct netlink_callback *cb) { return cb->data; }
static inline const struct genl_info *genl_info_dump(struct netlink_callback *cb) { return &genl_dumpit_info(cb)->info; }
#define genl_info_net(info) (&init_net)
#define genl_info_net_set(info, net) do { } while (0)
#define genl_info_userhdr(info) ((u8 *)(info)->genlhdr + GENL_HDRLEN)
#define genl_info_is_ntf(info) false
#define genl_info_init_ntf(info, fam, cmd) do { memset(info, 0, sizeof(*(info))); (info)->family = (fam); } while (0)
#define genl_dump_check_consistent(cb, user_hdr) do { } while (0)
#define nl_dump_check_consistent(cb, nlh) do { } while (0)
int genl_register_family(struct genl_family *family);
int genl_unregister_family(const struct genl_family *family);
void *genlmsg_put(struct sk_buff *skb, u32 portid, u32 seq, const struct genl_family *family, int flags, u8 cmd);
static inline void *genlmsg_put_reply(struct sk_buff *skb, struct genl_info *info, const struct genl_family *family, int flags, u8 cmd)
{ return genlmsg_put(skb, info->snd_portid, info->snd_seq, family, flags, cmd); }
#define genlmsg_iput(skb, info) genlmsg_put(skb, (info)->snd_portid, (info)->snd_seq, (info)->family, 0, (info)->genlhdr ? (info)->genlhdr->cmd : 0)
static inline void genlmsg_end(struct sk_buff *skb, void *hdr) { nlmsg_end(skb, (struct nlmsghdr *)((u8 *)hdr - GENL_HDRLEN - NLMSG_HDRLEN)); }
static inline void genlmsg_cancel(struct sk_buff *skb, void *hdr) { if (hdr) nlmsg_cancel(skb, (u8 *)hdr - GENL_HDRLEN - NLMSG_HDRLEN); }
static inline void *genlmsg_data(const struct genlmsghdr *gnlh) { return (u8 *)gnlh + GENL_HDRLEN; }
static inline int genlmsg_len(const struct genlmsghdr *gnlh) { const struct nlmsghdr *nlh = (const struct nlmsghdr *)((const u8 *)gnlh - NLMSG_HDRLEN); return nlh->nlmsg_len - GENL_HDRLEN - NLMSG_HDRLEN; }
static inline int genlmsg_msg_size(int payload) { return GENL_HDRLEN + payload; }
static inline int genlmsg_total_size(int payload) { return NLMSG_ALIGN(genlmsg_msg_size(payload)); }
#define GENLMSG_DEFAULT_SIZE (NLMSG_DEFAULT_SIZE - GENL_HDRLEN)
#define genlmsg_new(payload, flags) nlmsg_new(genlmsg_total_size(payload), flags)
/* Where messages go: to the bridge of the host (or dropped). */
extern void (*ldh_genl_sink)(const struct genl_family *family, struct sk_buff *skb, u32 portid, unsigned int group);
int genlmsg_multicast_netns(const struct genl_family *family, struct net *net, struct sk_buff *skb, u32 portid, unsigned int group, gfp_t flags);
#define genlmsg_multicast(family, skb, portid, group, flags) genlmsg_multicast_netns(family, &init_net, skb, portid, group, flags)
#define genlmsg_multicast_allns(family, skb, portid, group) genlmsg_multicast_netns(family, &init_net, skb, portid, group, 0)
int genlmsg_unicast(struct net *net, struct sk_buff *skb, u32 portid);
#define genlmsg_reply(skb, info) genlmsg_unicast(&init_net, skb, (info)->snd_portid)
void genl_notify(const struct genl_family *family, struct sk_buff *skb, struct genl_info *info, u32 group, gfp_t flags);
#define genl_has_listeners(family, net, group) (ldh_genl_sink != NULL)
#define genl_set_err(family, net, portid, group, code) 0
/* Run command `cmd` of the family on the attributes of `msg` (a genl message
 * built by the host: nlmsghdr + genlmsghdr + attributes) as if a socket of
 * `portid` sent it. The return of doit (0 or -errno). */
int ldh_genl_call(const char *family, struct sk_buff *msg, u32 portid);
const struct genl_family *ldh_genl_family(const char *name);
#define netlink_unicast(sk, skb, portid, nonblock) genlmsg_unicast(&init_net, skb, portid)

/* rtnetlink: only what the stack calls. */
#define rtnl_notify(skb, net, pid, group, nlh, flags) kfree_skb(skb)
#define rtnl_set_sk_err(net, group, err) do { } while (0)
#define RTNLGRP_LINK 1
#define rtmsg_ifinfo(type, dev, change, flags, portid, nlh) do { } while (0)

#endif /* LDHOST_NETLINK_H */
