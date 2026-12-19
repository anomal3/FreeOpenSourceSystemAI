// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// The Wi-Fi bridge of the host (13.12): commands of the kernel of FossAi
// become nl80211 requests to cfg80211 (as wpa_supplicant sends them), nl80211
// events become events of the ring, and mac80211_hwsim gets a medium (the air
// card of the harness) the way wmediumd gives it one. See whost.h.

#include <ldhost/linux.h>
#include <ldhost/host.h>
#include <ldhost/whost.h>

#ifdef LDH_WIFI /* cfg80211 is linked in (xtask: FOSSAI_LDHOST_WIFI) */

#include <net/cfg80211.h>
#include <net/mac80211.h>
#include <linux/nl80211.h>
#include "../../linux/net/wireless/core.h"
#include "../../linux/drivers/net/wireless/virtual/mac80211_hwsim.h"

#define BRIDGE_PORTID 4242

static struct net_device *bridged;

// ---- Requests ----------------------------------------------------------------------------

static struct sk_buff *request(const char *family_name, u8 cmd)
{
	const struct genl_family *family = ldh_genl_family(family_name);
	struct sk_buff *msg;

	if (!family)
		return NULL;
	msg = nlmsg_new(NLMSG_DEFAULT_SIZE, GFP_KERNEL);
	if (!msg)
		return NULL;
	if (!genlmsg_put(msg, BRIDGE_PORTID, 0, family, NLM_F_REQUEST, cmd)) {
		nlmsg_free(msg);
		return NULL;
	}
	return msg;
}

static int send_request(const char *family_name, struct sk_buff *msg)
{
	int err;

	nlmsg_end(msg, nlmsg_hdr(msg));
	err = ldh_genl_call(family_name, msg, BRIDGE_PORTID);
	nlmsg_free(msg);
	return err;
}

static struct sk_buff *nl80211_request(struct net_device *dev, u8 cmd)
{
	struct sk_buff *msg = request(NL80211_GENL_NAME, cmd);

	if (msg && nla_put_u32(msg, NL80211_ATTR_IFINDEX, (u32)dev->ifindex)) {
		nlmsg_free(msg);
		return NULL;
	}
	return msg;
}

// ---- The interface ---------------------------------------------------------------------------

void *ldh_wifi_find(void)
{
	struct cfg80211_registered_device *rdev;
	struct net_device *best = NULL;
	int best_idx = INT_MAX;

	/* The station interface of the wiphy with the lowest index (phy0: the
	 * first radio of mac80211_hwsim, the card of a PCI driver). */
	list_for_each_entry(rdev, &cfg80211_rdev_list, list) {
		struct wireless_dev *wdev;

		list_for_each_entry(wdev, &rdev->wiphy.wdev_list, list) {
			if (wdev->netdev && wdev->iftype == NL80211_IFTYPE_STATION && rdev->wiphy_idx < best_idx) {
				best = wdev->netdev;
				best_idx = rdev->wiphy_idx;
			}
		}
	}
	return best;
}

int ldh_wifi_up(void *netdev)
{
	struct net_device *dev = netdev;
	int err;

	rtnl_lock();
	err = ldh_wdev_open(dev);
	rtnl_unlock();
	if (!err) {
		bridged = dev;
		netif_carrier_on(dev);
	}
	return err;
}

void ldh_wifi_down(void *netdev)
{
	rtnl_lock();
	ldh_wdev_close(netdev);
	rtnl_unlock();
}

u32 ldh_wifi_bands(void *netdev)
{
	struct net_device *dev = netdev;
	struct wiphy *wiphy = dev->ieee80211_ptr->wiphy;
	u32 bands = 0;

	if (wiphy->bands[NL80211_BAND_2GHZ])
		bands |= 1 << 1;
	if (wiphy->bands[NL80211_BAND_5GHZ])
		bands |= 1 << 2;
	if (wiphy->bands[NL80211_BAND_6GHZ])
		bands |= 1 << 3;
	return bands;
}

const char *ldh_wifi_driver(void *netdev)
{
	struct net_device *dev = netdev;
	struct device *parent = wiphy_dev(dev->ieee80211_ptr->wiphy);

	if (parent && parent->ldh_driver_name)
		return parent->ldh_driver_name;
	if (parent && parent->driver && parent->driver->name)
		return parent->driver->name;
	return KBUILD_MODNAME;
}

int ldh_wifi_scan(void *netdev, const u8 *ssid, u32 ssid_len)
{
	struct sk_buff *msg = nl80211_request(netdev, NL80211_CMD_TRIGGER_SCAN);
	struct nlattr *ssids;

	if (!msg)
		return -ENOMEM;
	// One SSID: the given one, or the wildcard (an active scan either way).
	ssids = nla_nest_start(msg, NL80211_ATTR_SCAN_SSIDS);
	if (!ssids || nla_put(msg, 1, (int)ssid_len, ssid)) {
		nlmsg_free(msg);
		return -EMSGSIZE;
	}
	nla_nest_end(msg, ssids);
	return send_request(NL80211_GENL_NAME, msg);
}

int ldh_wifi_connect(void *netdev, const u8 *bssid, u32 freq, const u8 *ssid, u32 ssid_len, u32 auth,
		     u32 pairwise, u32 group, u32 akm, const u8 *ie, u32 ie_len)
{
	struct sk_buff *msg;

	if (auth != 0)
		return -EOPNOTSUPP; // SAE: the kernel's SAE over external auth - not yet
	msg = nl80211_request(netdev, NL80211_CMD_CONNECT);
	if (!msg)
		return -ENOMEM;
	if (nla_put(msg, NL80211_ATTR_SSID, (int)ssid_len, ssid) ||
	    (!is_zero_ether_addr(bssid) && nla_put(msg, NL80211_ATTR_MAC, ETH_ALEN, bssid)) ||
	    (freq && nla_put_u32(msg, NL80211_ATTR_WIPHY_FREQ, freq)) ||
	    nla_put_u32(msg, NL80211_ATTR_AUTH_TYPE, NL80211_AUTHTYPE_OPEN_SYSTEM))
		goto toolong;
	if (pairwise) {
		if (nla_put_flag(msg, NL80211_ATTR_PRIVACY) ||
		    nla_put_u32(msg, NL80211_ATTR_WPA_VERSIONS, NL80211_WPA_VERSION_2) ||
		    nla_put(msg, NL80211_ATTR_CIPHER_SUITES_PAIRWISE, 4, &pairwise) ||
		    nla_put_u32(msg, NL80211_ATTR_CIPHER_SUITE_GROUP, group) ||
		    (akm && nla_put(msg, NL80211_ATTR_AKM_SUITES, 4, &akm)) ||
		    nla_put_flag(msg, NL80211_ATTR_CONTROL_PORT) ||
		    // Host order: nl80211 turns it with cpu_to_be16 itself (htons here
		    // made 0x8e88 and mac80211 dropped every EAPOL frame, 19.12).
		    nla_put_u16(msg, NL80211_ATTR_CONTROL_PORT_ETHERTYPE, ETH_P_PAE))
			goto toolong;
	}
	if (ie_len && nla_put(msg, NL80211_ATTR_IE, (int)ie_len, ie))
		goto toolong;
	return send_request(NL80211_GENL_NAME, msg);
toolong:
	nlmsg_free(msg);
	return -EMSGSIZE;
}

int ldh_wifi_disconnect(void *netdev, u16 reason)
{
	struct sk_buff *msg = nl80211_request(netdev, NL80211_CMD_DISCONNECT);

	if (!msg)
		return -ENOMEM;
	if (nla_put_u16(msg, NL80211_ATTR_REASON_CODE, reason ? reason : WLAN_REASON_DEAUTH_LEAVING)) {
		nlmsg_free(msg);
		return -EMSGSIZE;
	}
	return send_request(NL80211_GENL_NAME, msg);
}

int ldh_wifi_add_key(void *netdev, int pairwise, int idx, u32 cipher, const u8 *peer, const u8 *key, u32 key_len,
		     const u8 *seq, u32 seq_len)
{
	struct sk_buff *msg = nl80211_request(netdev, NL80211_CMD_NEW_KEY);
	int err;

	if (!msg)
		return -ENOMEM;
	if (nla_put(msg, NL80211_ATTR_KEY_DATA, (int)key_len, key) ||
	    nla_put_u8(msg, NL80211_ATTR_KEY_IDX, (u8)idx) ||
	    nla_put_u32(msg, NL80211_ATTR_KEY_CIPHER, cipher) ||
	    (seq_len && nla_put(msg, NL80211_ATTR_KEY_SEQ, (int)seq_len, seq)) ||
	    nla_put_u32(msg, NL80211_ATTR_KEY_TYPE, pairwise ? NL80211_KEYTYPE_PAIRWISE : NL80211_KEYTYPE_GROUP) ||
	    (pairwise && nla_put(msg, NL80211_ATTR_MAC, ETH_ALEN, peer))) {
		nlmsg_free(msg);
		return -EMSGSIZE;
	}
	err = send_request(NL80211_GENL_NAME, msg);
	if (err || pairwise)
		return err;
	// A group key is the default for multicast, as wpa_supplicant sets it.
	msg = nl80211_request(netdev, NL80211_CMD_SET_KEY);
	if (!msg)
		return -ENOMEM;
	if (nla_put_u8(msg, NL80211_ATTR_KEY_IDX, (u8)idx) || nla_put_flag(msg, NL80211_ATTR_KEY_DEFAULT)) {
		nlmsg_free(msg);
		return -EMSGSIZE;
	}
	send_request(NL80211_GENL_NAME, msg);
	return 0;
}

int ldh_wifi_authorize(void *netdev, const u8 *peer)
{
	struct sk_buff *msg = nl80211_request(netdev, NL80211_CMD_SET_STATION);
	struct nl80211_sta_flag_update upd = {
		.mask = BIT(NL80211_STA_FLAG_AUTHORIZED),
		.set = BIT(NL80211_STA_FLAG_AUTHORIZED),
	};

	if (!msg)
		return -ENOMEM;
	if (nla_put(msg, NL80211_ATTR_MAC, ETH_ALEN, peer) || nla_put(msg, NL80211_ATTR_STA_FLAGS2, sizeof(upd), &upd)) {
		nlmsg_free(msg);
		return -EMSGSIZE;
	}
	return send_request(NL80211_GENL_NAME, msg);
}

// ---- Events ----------------------------------------------------------------------------------

static void put_le16(u8 *p, u16 v) { p[0] = (u8)v; p[1] = (u8)(v >> 8); }

static void send_bss_list(struct net_device *dev)
{
	struct cfg80211_registered_device *rdev = wiphy_to_rdev(dev->ieee80211_ptr->wiphy);
	struct cfg80211_internal_bss *bss;
	static u8 ev[2040];

	spin_lock_bh(&rdev->bss_lock);
	list_for_each_entry(bss, &rdev->bss_list, list) {
		const struct cfg80211_bss_ies *ies = rcu_access_pointer(bss->pub.ies);
		u32 ie_len = ies ? ies->len : 0, at;

		if (!bss->pub.channel)
			continue;
		ie_len = min_t(u32, ie_len, sizeof(ev) - 26);
		memcpy(ev, bss->pub.bssid, ETH_ALEN);
		put_le16(ev + 6, (u16)bss->pub.channel->center_freq);
		ev[8] = (u8)(s8)(bss->pub.signal / 100);
		ev[9] = 0;
		put_le16(ev + 10, bss->pub.capability);
		put_le16(ev + 12, bss->pub.beacon_interval);
		put_unaligned_le64(ies ? ies->tsf : 0, ev + 14);
		put_le16(ev + 22, (u16)ie_len);
		at = 24;
		if (ie_len)
			memcpy(ev + at, ies->data, ie_len);
		ldh_host_wifi_event(LDH_WEVT_BSS, ev, at + ie_len);
	}
	spin_unlock_bh(&rdev->bss_lock);
}

static u16 current_freq(struct net_device *dev)
{
	struct wireless_dev *wdev = dev->ieee80211_ptr;
	struct cfg80211_internal_bss *bss = wdev->links[0].client.current_bss;

	return bss && bss->pub.channel ? (u16)bss->pub.channel->center_freq : 0;
}

static void nl80211_event(struct sk_buff *skb)
{
	struct nlmsghdr *nlh = nlmsg_hdr(skb);
	struct genlmsghdr *hdr = nlmsg_data(nlh);
	struct nlattr *tb[NL80211_ATTR_MAX + 1];
	struct net_device *dev = bridged;
	u8 ev[16];

	if (!dev)
		return;
	__nla_parse(tb, NL80211_ATTR_MAX, nlmsg_attrdata(nlh, GENL_HDRLEN), nlmsg_attrlen(nlh, GENL_HDRLEN), NULL, 0, NULL);
	if (tb[NL80211_ATTR_IFINDEX] && nla_get_u32(tb[NL80211_ATTR_IFINDEX]) != (u32)dev->ifindex)
		return;
	switch (hdr->cmd) {
	case NL80211_CMD_NEW_SCAN_RESULTS:
		send_bss_list(dev);
		ev[0] = 0;
		ldh_host_wifi_event(LDH_WEVT_SCAN_DONE, ev, 1);
		break;
	case NL80211_CMD_SCAN_ABORTED:
		ev[0] = 1;
		ldh_host_wifi_event(LDH_WEVT_SCAN_DONE, ev, 1);
		break;
	case NL80211_CMD_CONNECT: {
		u16 status = tb[NL80211_ATTR_STATUS_CODE] ? nla_get_u16(tb[NL80211_ATTR_STATUS_CODE]) : WLAN_STATUS_UNSPECIFIED_FAILURE;

		if (status == WLAN_STATUS_SUCCESS && tb[NL80211_ATTR_MAC]) {
			memcpy(ev, nla_data(tb[NL80211_ATTR_MAC]), ETH_ALEN);
			put_le16(ev + 6, current_freq(dev));
			put_le16(ev + 8, 0);
			pr_info("%s: associated with %pM\n", dev->name, ev);
			ldh_host_wifi_event(LDH_WEVT_CONNECTED, ev, 10);
		} else {
			put_le16(ev, status);
			ev[2] = tb[NL80211_ATTR_TIMED_OUT] ? 1 : 0;
			pr_info("%s: connection failed, status %u%s\n", dev->name, status, ev[2] ? " (timed out)" : "");
			ldh_host_wifi_event(LDH_WEVT_CONNECT_FAILED, ev, 3);
		}
		break;
	}
	case NL80211_CMD_DISCONNECT:
		put_le16(ev, tb[NL80211_ATTR_REASON_CODE] ? nla_get_u16(tb[NL80211_ATTR_REASON_CODE]) : 0);
		ev[2] = tb[NL80211_ATTR_DISCONNECTED_BY_AP] ? 0 : 1;
		pr_info("%s: disconnected, reason %u\n", dev->name, ev[0] | ev[1] << 8);
		ldh_host_wifi_event(LDH_WEVT_DISCONNECTED, ev, 3);
		break;
	default:
		break;
	}
}

// ---- mac80211_hwsim: the medium ------------------------------------------------------------------

#define HWSIM_FAMILY "MAC80211_HWSIM"
#define TX_STATUS_MAX 64

struct tx_status {
	u8 transmitter[ETH_ALEN];
	u32 flags;
	u64 cookie;
	struct hwsim_tx_rate rates[IEEE80211_TX_MAX_RATES];
};

static struct tx_status tx_status[TX_STATUS_MAX];
static unsigned int tx_status_count;
static u8 radio0[ETH_ALEN];
static bool radio0_known;

static void hwsim_frame(struct sk_buff *skb)
{
	struct nlmsghdr *nlh = nlmsg_hdr(skb);
	struct nlattr *tb[HWSIM_ATTR_MAX + 1];
	struct tx_status *st;

	__nla_parse(tb, HWSIM_ATTR_MAX, nlmsg_attrdata(nlh, GENL_HDRLEN), nlmsg_attrlen(nlh, GENL_HDRLEN), NULL, 0, NULL);
	if (!tb[HWSIM_ATTR_ADDR_TRANSMITTER] || !tb[HWSIM_ATTR_FRAME] || !tb[HWSIM_ATTR_COOKIE])
		return;
	if (!radio0_known) {
		// The first radio to speak is the one the bridge drives.
		memcpy(radio0, nla_data(tb[HWSIM_ATTR_ADDR_TRANSMITTER]), ETH_ALEN);
		radio0_known = true;
	}
	if (memcmp(radio0, nla_data(tb[HWSIM_ATTR_ADDR_TRANSMITTER]), ETH_ALEN) == 0)
		ldh_host_air_tx(nla_data(tb[HWSIM_ATTR_FRAME]), nla_len(tb[HWSIM_ATTR_FRAME]),
				tb[HWSIM_ATTR_FREQ] ? nla_get_u32(tb[HWSIM_ATTR_FREQ]) : 2437);
	// Its status (acknowledged: the air loses nothing) goes after the call
	// returns - hwsim queues the frame only then.
	if (tx_status_count >= TX_STATUS_MAX)
		return;
	st = &tx_status[tx_status_count++];
	memcpy(st->transmitter, nla_data(tb[HWSIM_ATTR_ADDR_TRANSMITTER]), ETH_ALEN);
	st->flags = tb[HWSIM_ATTR_FLAGS] ? nla_get_u32(tb[HWSIM_ATTR_FLAGS]) : 0;
	st->cookie = nla_get_u64(tb[HWSIM_ATTR_COOKIE]);
	memset(st->rates, 0, sizeof(st->rates));
	if (tb[HWSIM_ATTR_TX_INFO])
		nla_memcpy(st->rates, tb[HWSIM_ATTR_TX_INFO], sizeof(st->rates));
}

void ldh_wifi_flush(void)
{
	unsigned int i, n = tx_status_count;

	tx_status_count = 0;
	for (i = 0; i < n; i++) {
		struct tx_status *st = &tx_status[i];
		struct sk_buff *msg = request(HWSIM_FAMILY, HWSIM_CMD_TX_INFO_FRAME);
		u32 flags = st->flags & HWSIM_TX_CTL_NO_ACK ? st->flags : st->flags | HWSIM_TX_STAT_ACK;

		if (!st->rates[0].count) {
			st->rates[0].count = 1;
			st->rates[1].idx = -1;
		}
		if (!msg)
			continue;
		if (nla_put(msg, HWSIM_ATTR_ADDR_TRANSMITTER, ETH_ALEN, st->transmitter) ||
		    nla_put_u32(msg, HWSIM_ATTR_FLAGS, flags) ||
		    nla_put_u64_64bit(msg, HWSIM_ATTR_COOKIE, st->cookie, HWSIM_ATTR_PAD) ||
		    nla_put_u32(msg, HWSIM_ATTR_SIGNAL, (u32)-40) ||
		    nla_put(msg, HWSIM_ATTR_TX_INFO, sizeof(st->rates), st->rates)) {
			nlmsg_free(msg);
			continue;
		}
		send_request(HWSIM_FAMILY, msg);
	}
}

int ldh_hwsim_attach(void)
{
	struct sk_buff *msg = request(HWSIM_FAMILY, HWSIM_CMD_REGISTER);

	if (!msg)
		return -ENOENT;
	return send_request(HWSIM_FAMILY, msg);
}

int ldh_hwsim_rx(const u8 *frame, u32 len, u32 freq, int signal)
{
	struct sk_buff *msg;

	if (!radio0_known)
		return -EAGAIN; // the radio has not spoken yet: its address is unknown
	msg = request(HWSIM_FAMILY, HWSIM_CMD_FRAME);
	if (!msg)
		return -ENOMEM;
	if (nla_put(msg, HWSIM_ATTR_ADDR_RECEIVER, ETH_ALEN, radio0) || nla_put(msg, HWSIM_ATTR_FRAME, (int)len, frame) ||
	    nla_put_u32(msg, HWSIM_ATTR_RX_RATE, 0) || nla_put_u32(msg, HWSIM_ATTR_SIGNAL, (u32)signal) ||
	    nla_put_u32(msg, HWSIM_ATTR_FREQ, freq)) {
		nlmsg_free(msg);
		return -EMSGSIZE;
	}
	return send_request(HWSIM_FAMILY, msg);
}

// ---- Where messages go ------------------------------------------------------------------------

static void sink(const struct genl_family *family, struct sk_buff *skb, u32 portid, unsigned int group)
{
	struct genlmsghdr *hdr;

	(void)portid;
	(void)group;
	if (skb->len < NLMSG_HDRLEN + GENL_HDRLEN)
		return;
	hdr = nlmsg_data(nlmsg_hdr(skb));
	if (!strcmp(family->name, NL80211_GENL_NAME))
		nl80211_event(skb);
	else if (!strcmp(family->name, HWSIM_FAMILY) && hdr->cmd == HWSIM_CMD_FRAME)
		hwsim_frame(skb);
}

void ldh_wifi_bridge_init(void)
{
	ldh_genl_sink = sink;
}

#else /* !LDH_WIFI: the wired host - no wireless stack, nothing to bridge */

void ldh_wifi_bridge_init(void) { }
void *ldh_wifi_find(void) { return NULL; }
int ldh_wifi_up(void *netdev) { return -ENODEV; }
void ldh_wifi_down(void *netdev) { }
u32 ldh_wifi_bands(void *netdev) { return 0; }
const char *ldh_wifi_driver(void *netdev) { return "none"; }
int ldh_wifi_scan(void *netdev, const u8 *ssid, u32 ssid_len) { return -ENODEV; }
int ldh_wifi_connect(void *netdev, const u8 *bssid, u32 freq, const u8 *ssid, u32 ssid_len, u32 auth,
		     u32 pairwise, u32 group, u32 akm, const u8 *ie, u32 ie_len) { return -ENODEV; }
int ldh_wifi_disconnect(void *netdev, u16 reason) { return -ENODEV; }
int ldh_wifi_add_key(void *netdev, int pairwise, int idx, u32 cipher, const u8 *peer, const u8 *key, u32 key_len,
		     const u8 *seq, u32 seq_len) { return -ENODEV; }
int ldh_wifi_authorize(void *netdev, const u8 *peer) { return -ENODEV; }
void ldh_wifi_flush(void) { }
int ldh_hwsim_attach(void) { return -ENODEV; }
int ldh_hwsim_rx(const u8 *frame, u32 len, u32 freq, int signal) { return -ENODEV; }

#endif /* LDH_WIFI */
