/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * The Wi-Fi seam between the C part of the host (compat/src/wifi.c) and the
 * Rust part (src/wifi.rs), 13.12. The kernel of FossAi sees the host as a
 * "fullmac" card: scan, connect (authentication and association are done by
 * mac80211 inside the host), keys, authorize; the 4-way handshake is the
 * kernel's own supplicant, over EAPOL frames that travel as Ethernet frames
 * of the interface. Here the commands become nl80211 requests (as
 * wpa_supplicant sends them) and the nl80211 events become events of the
 * ring (LDW1, docs/LINUX_DRIVER_HOST.md, section 8).
 */
#ifndef LDHOST_WHOST_H
#define LDHOST_WHOST_H

#include <ldhost/types.h>

/* Events to the kernel (numbers of the ring LDW1). */
#define LDH_WEVT_BSS 1
#define LDH_WEVT_SCAN_DONE 2
#define LDH_WEVT_CONNECTED 3
#define LDH_WEVT_CONNECT_FAILED 4
#define LDH_WEVT_DISCONNECTED 5

/* ---- Given by the Rust part ------------------------------------------------- */

/* An event of the ring: type, payload as the ring wants it. */
void ldh_host_wifi_event(u32 type, const u8 *payload, u32 len);
/* mac80211_hwsim sends a frame to the medium (the air card), on `freq` MHz. */
void ldh_host_air_tx(const u8 *frame, u32 len, u32 freq);

/* ---- Given to the Rust part ------------------------------------------------- */

/* Take the messages of netlink (before the modules start). */
void ldh_wifi_bridge_init(void);
/* The station interface of the first wiphy (NULL - no wireless card came up). */
void *ldh_wifi_find(void);
/* Bring it up (NETDEV_UP: cfg80211 and mac80211 start the radio). */
int ldh_wifi_up(void *netdev);
void ldh_wifi_down(void *netdev);
/* Bands: bit 1 - 2.4 GHz, bit 2 - 5 GHz, bit 3 - 6 GHz. */
u32 ldh_wifi_bands(void *netdev);
/* The driver of the wiphy ("mac80211_hwsim", "iwlwifi" ...). */
const char *ldh_wifi_driver(void *netdev);
int ldh_wifi_scan(void *netdev, const u8 *ssid, u32 ssid_len);
int ldh_wifi_connect(void *netdev, const u8 *bssid, u32 freq, const u8 *ssid, u32 ssid_len, u32 auth,
		     u32 pairwise, u32 group, u32 akm, const u8 *ie, u32 ie_len);
int ldh_wifi_disconnect(void *netdev, u16 reason);
int ldh_wifi_add_key(void *netdev, int pairwise, int idx, u32 cipher, const u8 *peer, const u8 *key, u32 key_len,
		     const u8 *seq, u32 seq_len);
int ldh_wifi_authorize(void *netdev, const u8 *peer);
/* Work that must wait for the end of a call: tx status of hwsim frames. */
void ldh_wifi_flush(void);

/* mac80211_hwsim as the radio of the harness: become its medium (wmediumd);
 * a frame heard on the air goes to radio 0. */
int ldh_hwsim_attach(void);
int ldh_hwsim_rx(const u8 *frame, u32 len, u32 freq, int signal);

#endif /* LDHOST_WHOST_H */
