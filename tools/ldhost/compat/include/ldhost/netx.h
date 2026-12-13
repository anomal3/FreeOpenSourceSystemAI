/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: what wired network drivers beyond e1000 ask for (13.12):
 * e1000e, igb, igc, ixgbe, r8169, tg3, bnx2, alx, atl1c, sky2. Written anew
 * from the documented interface of Linux (names, signatures and uapi numbers
 * are facts; the bodies are ours).
 *
 * The rule for everything here: a feature the host does not give is told to
 * the driver the way Linux tells a kernel built without it - PTP clocks do
 * not register (NULL, as with CONFIG_PTP_1588_CLOCK=n), no XDP program is ever
 * attached, the CPU latency QoS is a no-op, tracepoints are empty, an I2C bus
 * of bit-banging does not come up (-ENODEV), hwmon is absent. The structures
 * still exist, so the C of the drivers compiles unchanged.
 */
#ifndef LDHOST_NETX_H
#define LDHOST_NETX_H

#include <ldhost/types.h>
#include <ldhost/time.h>
#include <ldhost/device.h>
#include <ldhost/pci.h>
#include <ldhost/net.h>
#include <ldhost/ethtool.h>
#include <ldhost/pci_ids_net.h>

/* ---- Tracepoints: compiled away ------------------------------------------- */

#define TP_PROTO(...) __VA_ARGS__
#define TP_ARGS(...) __VA_ARGS__
#define TP_STRUCT__entry(...)
#define TP_fast_assign(...)
#define TP_printk(...)
#define TRACE_EVENT(name, proto, args, tstruct, assign, print) \
	static inline void trace_##name(proto) {} \
	static inline bool trace_##name##_enabled(void) { return false; }
#define DECLARE_EVENT_CLASS(name, proto, args, tstruct, assign, print)
#define DEFINE_EVENT(template, name, proto, args) \
	static inline void trace_##name(proto) {} \
	static inline bool trace_##name##_enabled(void) { return false; }
#define TRACE_EVENT_CONDITION(name, proto, args, cond, tstruct, assign, print) \
	TRACE_EVENT(name, PARAMS(proto), PARAMS(args), tstruct, assign, print)
#ifndef PARAMS
#define PARAMS(...) __VA_ARGS__
#endif

/* ---- Time: timecounter / cyclecounter ------------------------------------- */

struct cyclecounter {
	u64 (*read)(const struct cyclecounter *cc);
	u64 mask;
	u32 mult;
	u32 shift;
};
struct timecounter {
	const struct cyclecounter *cc;
	u64 cycle_last;
	u64 nsec;
	u64 mask;
	u64 frac;
};
#define CYCLECOUNTER_MASK(bits) (u64)((bits) < 64 ? ((1ULL << (bits)) - 1) : -1)
static inline u64 cyclecounter_cyc2ns(const struct cyclecounter *cc, u64 cycles, u64 mask, u64 *frac)
{
	u64 ns = cycles * cc->mult + *frac;

	*frac = ns & mask;
	return ns >> cc->shift;
}
static inline void timecounter_init(struct timecounter *tc, const struct cyclecounter *cc, u64 start_tstamp)
{
	tc->cc = cc;
	tc->cycle_last = cc->read(cc);
	tc->nsec = start_tstamp;
	tc->mask = (1ULL << cc->shift) - 1;
	tc->frac = 0;
}
static inline u64 timecounter_read(struct timecounter *tc)
{
	u64 now = tc->cc->read(tc->cc);
	u64 delta = (now - tc->cycle_last) & tc->cc->mask;

	tc->cycle_last = now;
	tc->nsec += cyclecounter_cyc2ns(tc->cc, delta, tc->mask, &tc->frac);
	return tc->nsec;
}
static inline void timecounter_adjtime(struct timecounter *tc, s64 delta) { tc->nsec += delta; }
static inline u64 timecounter_cyc2time(const struct timecounter *tc, u64 cycle_tstamp)
{
	u64 delta = (cycle_tstamp - tc->cycle_last) & tc->cc->mask;
	u64 frac = tc->frac;

	if (delta > tc->cc->mask / 2) {
		delta = (tc->cycle_last - cycle_tstamp) & tc->cc->mask;
		return tc->nsec - cyclecounter_cyc2ns(tc->cc, delta, tc->mask, &frac);
	}
	return tc->nsec + cyclecounter_cyc2ns(tc->cc, delta, tc->mask, &frac);
}
#ifndef timespec64_add_ns
static inline void timespec64_add_ns(struct timespec64 *a, u64 ns)
{
	ns += a->tv_nsec;
	a->tv_sec += ns / NSEC_PER_SEC;
	a->tv_nsec = ns % NSEC_PER_SEC;
}
#endif
#define timespec64_to_ktime(ts) ((ktime_t)timespec64_to_ns(&(ts)))
#define ktime_get_real() ktime_get()
#define ktime_get_real_ns() ktime_get_ns()
#define ktime_get_clocktai_ns() ktime_get_ns()
#define ktime_get_real_ts64(t) ktime_get_ts64(t)
#define ktime_to_timespec64_cond(k) ns_to_timespec64(k)
struct system_time_snapshot { u64 cycles; ktime_t real; ktime_t raw; int cs_id; unsigned int clock_was_set_seq; u8 cs_was_changed_seq; };
struct system_device_crosststamp { ktime_t device; ktime_t sys_realtime; ktime_t sys_monoraw; };
struct system_counterval_t { u64 cycles; int cs_id; bool use_nsecs; };
#define ktime_get_snapshot(s) memset((s), 0, sizeof(*(s)))

/* ---- PTP hardware clocks: not registered ---------------------------------- */

struct ptp_clock;
struct ptp_system_timestamp { struct timespec64 pre_ts; struct timespec64 post_ts; int clockid; };
enum ptp_pin_function { PTP_PF_NONE, PTP_PF_EXTTS, PTP_PF_PEROUT, PTP_PF_PHYSYNC };
struct ptp_pin_desc { char name[64]; unsigned int index; unsigned int func; unsigned int chan; unsigned int rsv[5]; };
struct ptp_clock_time { s64 sec; u32 nsec; u32 reserved; };
struct ptp_extts_request { unsigned int index; unsigned int flags; unsigned int rsv[2]; };
struct ptp_perout_request {
	union { struct ptp_clock_time start; struct ptp_clock_time phase; };
	struct ptp_clock_time period;
	unsigned int index;
	unsigned int flags;
	union { struct ptp_clock_time on; unsigned int rsv[4]; };
};
struct ptp_clock_request {
	enum { PTP_CLK_REQ_EXTTS, PTP_CLK_REQ_PEROUT, PTP_CLK_REQ_PPS } type;
	union { struct ptp_extts_request extts; struct ptp_perout_request perout; };
};
struct ptp_clock_info {
	struct module *owner;
	char name[32];
	s32 max_adj;
	int n_alarm;
	int n_ext_ts;
	int n_per_out;
	int n_pins;
	int pps;
	struct ptp_pin_desc *pin_config;
	int (*adjfine)(struct ptp_clock_info *ptp, long scaled_ppm);
	int (*adjphase)(struct ptp_clock_info *ptp, s32 phase);
	s32 (*getmaxphase)(struct ptp_clock_info *ptp);
	int (*adjtime)(struct ptp_clock_info *ptp, s64 delta);
	int (*gettime64)(struct ptp_clock_info *ptp, struct timespec64 *ts);
	int (*gettimex64)(struct ptp_clock_info *ptp, struct timespec64 *ts, struct ptp_system_timestamp *sts);
	int (*getcrosststamp)(struct ptp_clock_info *ptp, struct system_device_crosststamp *cts);
	int (*settime64)(struct ptp_clock_info *p, const struct timespec64 *ts);
	int (*getcycles64)(struct ptp_clock_info *ptp, struct timespec64 *ts);
	int (*getcyclesx64)(struct ptp_clock_info *ptp, struct timespec64 *ts, struct ptp_system_timestamp *sts);
	int (*getcrosscycles)(struct ptp_clock_info *ptp, struct system_device_crosststamp *cts);
	int (*enable)(struct ptp_clock_info *ptp, struct ptp_clock_request *request, int on);
	int (*verify)(struct ptp_clock_info *ptp, unsigned int pin, enum ptp_pin_function func, unsigned int chan);
	long (*do_aux_work)(struct ptp_clock_info *ptp);
};
struct ptp_clock_event { int type; int index; union { u64 timestamp; s64 offset; struct timespec64 pps_times; }; };
enum ptp_clock_events { PTP_CLOCK_ALARM, PTP_CLOCK_EXTTS, PTP_CLOCK_EXTOFF, PTP_CLOCK_PPS, PTP_CLOCK_PPSUSR };
/* As Linux without CONFIG_PTP_1588_CLOCK: no clock, no error. */
#define ptp_clock_register(info, parent) ((struct ptp_clock *)NULL)
#define ptp_clock_unregister(ptp) ((void)(ptp), 0)
#define ptp_clock_index(ptp) (-1)
#define ptp_clock_event(ptp, event) do { (void)(ptp); (void)(event); } while (0)
#define ptp_schedule_worker(ptp, delay) ((void)(ptp), -EOPNOTSUPP)
#define ptp_cancel_worker_sync(ptp) do { } while (0)
#define ptp_find_pin(ptp, func, chan) (-1)
#define PTP_ENABLE_FEATURE (1 << 0)
#define PTP_RISING_EDGE (1 << 1)
#define PTP_FALLING_EDGE (1 << 2)
#define PTP_STRICT_FLAGS (1 << 3)
#define PTP_EXTTS_EDGES (PTP_RISING_EDGE | PTP_FALLING_EDGE)
#define PTP_EXTTS_VALID_FLAGS (PTP_ENABLE_FEATURE | PTP_RISING_EDGE | PTP_FALLING_EDGE | PTP_STRICT_FLAGS)
#define PTP_PEROUT_ONE_SHOT (1 << 0)
#define PTP_PEROUT_DUTY_CYCLE (1 << 1)
#define PTP_PEROUT_PHASE (1 << 2)
#define ndo_dflt_fdb_add(ndm, tb, dev, addr, vid, flags) (-EOPNOTSUPP)
#define ptp_read_system_prets(sts) do { if (sts) ktime_get_real_ts64(&(sts)->pre_ts); } while (0)
#define ptp_read_system_postts(sts) do { if (sts) ktime_get_real_ts64(&(sts)->post_ts); } while (0)
#define adjust_by_scaled_ppm(base, scaled_ppm) \
	((u64)((s64)(base) + (s64)(((__int128)(base) * (s64)(scaled_ppm)) / (1000000LL << 16))))
#define diff_by_scaled_ppm(base, scaled_ppm, diff) \
	({ s64 __p = (scaled_ppm); bool __neg = __p < 0; *(diff) = (u64)(((unsigned __int128)(base) * (u64)(__neg ? -__p : __p)) / (1000000ULL << 16)); __neg; })
#define scaled_ppm_to_ppb(ppm) ((long)(((s64)(ppm) * 125) >> 13))
#define PTP_EV_PORT 319
#define PTP_GEN_PORT 320
#define PTP_CLASS_NONE 0x00
#define PTP_CLASS_V1 0x01
#define PTP_CLASS_V2 0x02
#define PTP_CLASS_VMASK 0x0f
#define PTP_CLASS_IPV4 0x10
#define PTP_CLASS_IPV6 0x20
#define PTP_CLASS_L2 0x40
#define PTP_CLASS_PMASK 0x70
#define PTP_CLASS_VLAN 0x80
#define PTP_CLASS_L4 (PTP_CLASS_IPV4 | PTP_CLASS_IPV6)
#define PTP_CLASS_V1_IPV4 (PTP_CLASS_V1 | PTP_CLASS_IPV4)
#define PTP_CLASS_V2_IPV4 (PTP_CLASS_V2 | PTP_CLASS_IPV4)
#define PTP_CLASS_V2_L2 (PTP_CLASS_V2 | PTP_CLASS_L2)
#define PTP_MSGTYPE_SYNC 0x0
#define PTP_MSGTYPE_DELAY_REQ 0x1
#define PTP_MSGTYPE_PDELAY_REQ 0x2
#define PTP_MSGTYPE_PDELAY_RESP 0x3
struct ptp_header { u8 tsmt; u8 ver; __be16 message_length; u8 domain_number; u8 reserved1; u8 flag_field[2]; __be64 correction; __be32 reserved2; u8 source_port_identity[10]; __be16 sequence_id; u8 control; u8 log_message_interval; } __packed;
#define ptp_classify_raw(skb) PTP_CLASS_NONE
#define ptp_parse_header(skb, type) ((struct ptp_header *)NULL)
#define ptp_get_msgtype(hdr, type) ((hdr)->tsmt & 0x0f)
#define skb_defer_rx_timestamp(skb) false

/* ---- Hardware time stamps: the whole uapi enum ----------------------------- */
/* (ethtool.h has the first three; these follow them, in Linux's order.) */
#define HWTSTAMP_FILTER_PTP_V1_L4_EVENT 3
#define HWTSTAMP_FILTER_PTP_V1_L4_SYNC 4
#define HWTSTAMP_FILTER_PTP_V1_L4_DELAY_REQ 5
#define HWTSTAMP_FILTER_PTP_V2_L4_EVENT 6
#define HWTSTAMP_FILTER_PTP_V2_L4_SYNC 7
#define HWTSTAMP_FILTER_PTP_V2_L4_DELAY_REQ 8
#define HWTSTAMP_FILTER_PTP_V2_L2_EVENT 9
#define HWTSTAMP_FILTER_PTP_V2_L2_SYNC 10
#define HWTSTAMP_FILTER_PTP_V2_L2_DELAY_REQ 11
#define HWTSTAMP_FILTER_PTP_V2_EVENT 12
#define HWTSTAMP_FILTER_PTP_V2_SYNC 13
#define HWTSTAMP_FILTER_PTP_V2_DELAY_REQ 14
#define HWTSTAMP_FILTER_NTP_ALL 15
#define __HWTSTAMP_FILTER_CNT 16
#define HWTSTAMP_FLAG_BONDED_PHC_INDEX (1 << 0)
#define SOF_TIMESTAMPING_OPT_TX_SWHW (1 << 14)
#define HWTSTAMP_SOURCE_NETDEV 0
#define HWTSTAMP_SOURCE_PHYLIB 1

/* ---- Power management --------------------------------------------------- */

struct pm_qos_request { int ldh_value; };
#define PM_QOS_DEFAULT_VALUE (-1)
#define PM_QOS_RESUME_LATENCY_NO_CONSTRAINT S32_MAX
#define cpu_latency_qos_add_request(req, value) ((req)->ldh_value = (value))
#define cpu_latency_qos_update_request(req, value) ((req)->ldh_value = (value))
#define cpu_latency_qos_remove_request(req) ((void)(req))
#define cpu_latency_qos_request_active(req) false
#define DPM_FLAG_NO_DIRECT_COMPLETE (1 << 0)
#define DPM_FLAG_SMART_PREPARE (1 << 1)
#define DPM_FLAG_SMART_SUSPEND (1 << 2)
#define DPM_FLAG_MAY_SKIP_RESUME (1 << 3)
#define dev_pm_set_driver_flags(dev, flags) do { (void)(dev); (void)(flags); } while (0)
#define pm_suspend_target_state 0
#define PM_SUSPEND_ON 0
#define PM_SUSPEND_MEM 3

/* ---- PCI Express extras ---------------------------------------------------- */

#define PCI_LTR_VALUE_MASK 0x000003ff
#define PCI_LTR_SCALE_MASK 0x00001c00
#define PCI_LTR_SCALE_SHIFT 10
#define PCI_LTR_NOSNOOP_VALUE 0x03ff0000
#define PCI_LTR_NOSNOOP_SCALE 0x1c000000
#define PCI_LTR_MAX_SNOOP_LAT 0x4
#define PCI_LTR_MAX_NOSNOOP_LAT 0x6

/* ---- Receive flow classification (ethtool rxnfc) ---------------------------- */

#define TCP_V4_FLOW 0x01
#define UDP_V4_FLOW 0x02
#define SCTP_V4_FLOW 0x03
#define AH_ESP_V4_FLOW 0x04
#define TCP_V6_FLOW 0x05
#define UDP_V6_FLOW 0x06
#define SCTP_V6_FLOW 0x07
#define AH_ESP_V6_FLOW 0x08
#define AH_V4_FLOW 0x09
#define ESP_V4_FLOW 0x0a
#define AH_V6_FLOW 0x0b
#define ESP_V6_FLOW 0x0c
#define IPV4_USER_FLOW 0x0d
#define IP_USER_FLOW IPV4_USER_FLOW
#define IPV6_USER_FLOW 0x0e
#define IPV4_FLOW 0x10
#define IPV6_FLOW 0x11
#define ETHER_FLOW 0x12
#define FLOW_EXT 0x80000000
#define FLOW_MAC_EXT 0x40000000
#define FLOW_RSS 0x20000000
#define RXH_L2DA (1 << 1)
#define RXH_VLAN (1 << 2)
#define RXH_L3_PROTO (1 << 3)
#define RXH_IP_SRC (1 << 4)
#define RXH_IP_DST (1 << 5)
#define RXH_L4_B_0_1 (1 << 6)
#define RXH_L4_B_2_3 (1 << 7)
#define RXH_DISCARD (1 << 31)
#define RX_CLS_FLOW_DISC 0xffffffffffffffffULL
#define RX_CLS_FLOW_WAKE 0xfffffffffffffffeULL
#define RX_CLS_LOC_SPECIAL 0x80000000
#define RX_CLS_LOC_ANY 0xffffffff
#define RX_CLS_LOC_FIRST 0xfffffffe
#define RX_CLS_LOC_LAST 0xfffffffd
#define ETHTOOL_GRXFH 0x00000029
#define ETHTOOL_SRXFH 0x0000002a
#define ETHTOOL_GRXRINGS 0x0000002d
#define ETHTOOL_GRXCLSRLCNT 0x0000002e
#define ETHTOOL_GRXCLSRULE 0x0000002f
#define ETHTOOL_GRXCLSRLALL 0x00000030
#define ETHTOOL_SRXCLSRLDEL 0x00000031
#define ETHTOOL_SRXCLSRLINS 0x00000032
#define ETHTOOL_GRXFHINDIR 0x00000038
#define ETHTOOL_SRXFHINDIR 0x00000039
#define ETHTOOL_RXNTUPLE_ACTION_DROP (-1)
struct ethtool_tcpip4_spec { __be32 ip4src; __be32 ip4dst; __be16 psrc; __be16 pdst; u8 tos; };
struct ethtool_ah_espip4_spec { __be32 ip4src; __be32 ip4dst; __be32 spi; u8 tos; };
struct ethtool_usrip4_spec { __be32 ip4src; __be32 ip4dst; __be32 l4_4_bytes; u8 tos; u8 ip_ver; u8 proto; };
struct ethtool_tcpip6_spec { __be32 ip6src[4]; __be32 ip6dst[4]; __be16 psrc; __be16 pdst; u8 tclass; };
struct ethtool_ah_espip6_spec { __be32 ip6src[4]; __be32 ip6dst[4]; __be32 spi; u8 tclass; };
struct ethtool_usrip6_spec { __be32 ip6src[4]; __be32 ip6dst[4]; __be32 l4_4_bytes; u8 tclass; u8 l4_proto; };
union ethtool_flow_union {
	struct ethtool_tcpip4_spec tcp_ip4_spec, udp_ip4_spec, sctp_ip4_spec;
	struct ethtool_ah_espip4_spec ah_ip4_spec, esp_ip4_spec;
	struct ethtool_usrip4_spec usr_ip4_spec;
	struct ethtool_tcpip6_spec tcp_ip6_spec, udp_ip6_spec, sctp_ip6_spec;
	struct ethtool_ah_espip6_spec ah_ip6_spec, esp_ip6_spec;
	struct ethtool_usrip6_spec usr_ip6_spec;
	struct ethhdr ether_spec;
	u8 hdata[52];
};
struct ethtool_flow_ext { u8 padding[2]; unsigned char h_dest[ETH_ALEN]; __be16 vlan_etype; __be16 vlan_tci; __be32 data[2]; };
struct ethtool_rx_flow_spec {
	u32 flow_type;
	union ethtool_flow_union h_u;
	struct ethtool_flow_ext h_ext;
	union ethtool_flow_union m_u;
	struct ethtool_flow_ext m_ext;
	u64 ring_cookie;
	u32 location;
};
struct ethtool_rxnfc {
	u32 cmd;
	u32 flow_type;
	u64 data;
	struct ethtool_rx_flow_spec fs;
	union { u32 rule_cnt; u32 rss_context; };
	u32 rule_locs[];
};
#define ETHTOOL_RX_FLOW_SPEC_RING 0x00000000FFFFFFFFLL
#define ETHTOOL_RX_FLOW_SPEC_RING_VF 0x000000FF00000000LL
#define ETHTOOL_RX_FLOW_SPEC_RING_VF_OFF 32
static inline u64 ethtool_get_flow_spec_ring(u64 ring_cookie) { return ETHTOOL_RX_FLOW_SPEC_RING & ring_cookie; }
static inline u64 ethtool_get_flow_spec_ring_vf(u64 ring_cookie) { return (ETHTOOL_RX_FLOW_SPEC_RING_VF & ring_cookie) >> ETHTOOL_RX_FLOW_SPEC_RING_VF_OFF; }

/* RSS: hash key and indirection table. */
#define ETH_RSS_HASH_TOP_BIT 0
#define ETH_RSS_HASH_XOR_BIT 1
#define ETH_RSS_HASH_CRC32_BIT 2
#define ETH_RSS_HASH_TOP (1 << ETH_RSS_HASH_TOP_BIT)
#define ETH_RSS_HASH_XOR (1 << ETH_RSS_HASH_XOR_BIT)
#define ETH_RSS_HASH_CRC32 (1 << ETH_RSS_HASH_CRC32_BIT)
#define ETH_RSS_HASH_UNKNOWN 0
#define ETH_RSS_HASH_NO_CHANGE 0
#define ETH_RXFH_CONTEXT_ALLOC 0xffffffff
#define ETH_RXFH_INDIR_NO_CHANGE 0xffffffff
struct ethtool_rxfh_param {
	u8 hfunc;
	u32 indir_size;
	u32 *indir;
	u32 key_size;
	u8 *key;
	u32 rss_context;
	u8 rss_delete;
	u8 input_xfrm;
};

/* Energy efficient Ethernet. */
struct ethtool_keee {
	__ETHTOOL_DECLARE_LINK_MODE_MASK(supported);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(advertised);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(lp_advertised);
	u32 tx_lpi_timer;
	bool tx_lpi_enabled;
	bool eee_active;
	bool eee_enabled;
};
struct ethtool_eee { u32 cmd; u32 supported; u32 advertised; u32 lp_advertised; u32 eee_active; u32 eee_enabled; u32 tx_lpi_enabled; u32 tx_lpi_timer; u32 reserved[2]; };

/* Tunables, FEC (structure only). */
enum tunable_id { ETHTOOL_ID_UNSPEC, ETHTOOL_RX_COPYBREAK, ETHTOOL_TX_COPYBREAK, ETHTOOL_PFC_PREVENTION_TOUT, ETHTOOL_TX_COPYBREAK_BUF_SIZE };
enum tunable_type_id { ETHTOOL_TUNABLE_UNSPEC, ETHTOOL_TUNABLE_U8, ETHTOOL_TUNABLE_U16, ETHTOOL_TUNABLE_U32, ETHTOOL_TUNABLE_U64, ETHTOOL_TUNABLE_STRING, ETHTOOL_TUNABLE_S8, ETHTOOL_TUNABLE_S16, ETHTOOL_TUNABLE_S32, ETHTOOL_TUNABLE_S64 };
struct ethtool_tunable { u32 cmd; u32 id; u32 type_id; u32 len; void *data[]; };
struct ethtool_fecparam { u32 cmd; u32 active_fec; u32 fec; u32 reserved; };
enum ethtool_fec_config_bits { ETHTOOL_FEC_NONE_BIT, ETHTOOL_FEC_AUTO_BIT, ETHTOOL_FEC_OFF_BIT, ETHTOOL_FEC_RS_BIT, ETHTOOL_FEC_BASER_BIT, ETHTOOL_FEC_LLRS_BIT };
#define ETHTOOL_FEC_NONE (1 << ETHTOOL_FEC_NONE_BIT)
#define ETHTOOL_FEC_AUTO (1 << ETHTOOL_FEC_AUTO_BIT)
#define ETHTOOL_FEC_OFF (1 << ETHTOOL_FEC_OFF_BIT)
#define ETHTOOL_FEC_RS (1 << ETHTOOL_FEC_RS_BIT)
#define ETHTOOL_FEC_BASER (1 << ETHTOOL_FEC_BASER_BIT)
#define ETHTOOL_FEC_LLRS (1 << ETHTOOL_FEC_LLRS_BIT)

/* SFP/QSFP module EEPROM types (ethtool get_module_info). */
#define ETH_MODULE_SFF_8079 0x1
#define ETH_MODULE_SFF_8079_LEN 256
#define ETH_MODULE_SFF_8472 0x2
#define ETH_MODULE_SFF_8472_LEN 512
#define ETH_MODULE_SFF_8636 0x3
#define ETH_MODULE_SFF_8636_LEN 256
#define ETH_MODULE_SFF_8436 0x4
#define ETH_MODULE_SFF_8436_LEN 256
#define ETH_MODULE_SFF_8636_MAX_LEN 640
#define ETH_MODULE_SFF_8436_MAX_LEN 640

/* ---- MDIO clause 45 / EEE registers (uapi mdio.h) --------------------------- */

#ifndef MDIO_MMD_PMAPMD
#define MDIO_MMD_PMAPMD 1
#define MDIO_MMD_WIS 2
#define MDIO_MMD_PCS 3
#define MDIO_MMD_PHYXS 4
#define MDIO_MMD_DTEXS 5
#define MDIO_MMD_TC 6
#define MDIO_MMD_AN 7
#define MDIO_MMD_C22EXT 29
#define MDIO_MMD_VEND1 30
#define MDIO_MMD_VEND2 31
#endif
#define MDIO_CTRL1 MII_BMCR
#define MDIO_STAT1 MII_BMSR
#define MDIO_DEVID1 MII_PHYSID1
#define MDIO_DEVID2 MII_PHYSID2
#define MDIO_SPEED 4
#define MDIO_SPEED_10G 0x0001
#define MDIO_DEVS1 5
#define MDIO_DEVS2 6
#define MDIO_CTRL2 7
#define MDIO_STAT2 8
#define MDIO_PMA_TXDIS 9
#define MDIO_PMA_RXDET 10
#define MDIO_PMA_EXTABLE 11
#define MDIO_PKGID1 14
#define MDIO_PKGID2 15
#define MDIO_AN_ADVERTISE 16
#define MDIO_AN_LPA 19
#define MDIO_PCS_EEE_ABLE 20
#define MDIO_PCS_EEE_ABLE2 21
#define MDIO_PMA_NG_EXTABLE 21
#define MDIO_PCS_EEE_WK_ERR 22
#define MDIO_PHYXS_LNSTAT 24
#define MDIO_AN_EEE_ADV 60
#define MDIO_AN_EEE_LPABLE 61
#define MDIO_AN_EEE_ADV2 62
#define MDIO_AN_EEE_LPABLE2 63
#define MDIO_AN_CTRL2 64
#define MDIO_CTRL1_LPOWER 0x0800
#define MDIO_CTRL1_RESET BMCR_RESET
#define MDIO_CTRL1_SPEEDSELEXT (BMCR_SPEED1000 | BMCR_SPEED100)
#define MDIO_CTRL1_SPEEDSEL (MDIO_CTRL1_SPEEDSELEXT | 0x003c)
#define MDIO_AN_CTRL1_RESTART BMCR_ANRESTART
#define MDIO_AN_CTRL1_ENABLE BMCR_ANENABLE
#define MDIO_AN_CTRL1_XNP 0x2000
#define MDIO_STAT1_LPOWERABLE 0x0002
#define MDIO_STAT1_LSTATUS BMSR_LSTATUS
#define MDIO_STAT1_FAULT 0x0080
#define MDIO_AN_STAT1_LPABLE 0x0001
#define MDIO_AN_STAT1_ABLE BMSR_ANEGCAPABLE
#define MDIO_AN_STAT1_RFAULT BMSR_RFAULT
#define MDIO_AN_STAT1_COMPLETE BMSR_ANEGCOMPLETE
#define MDIO_AN_STAT1_PAGE 0x0040
#define MDIO_AN_STAT1_XNP 0x0080
#define MDIO_EEE_100TX 0x0002
#define MDIO_EEE_1000T 0x0004
#define MDIO_EEE_10GT 0x0008
#define MDIO_EEE_1000KX 0x0010
#define MDIO_EEE_10GKX4 0x0020
#define MDIO_EEE_10GKR 0x0040
#define MDIO_EEE_40GR_FW 0x0100
#define MDIO_EEE_40GR_DS 0x0200
#define MDIO_EEE_100GR_FW 0x1000
#define MDIO_EEE_100GR_DS 0x2000
#define MDIO_EEE_2_5GT 0x0001
#define MDIO_EEE_5GT 0x0002
#define MDIO_PCS_EEE_TX_LPI 0x0200
#define MDIO_PCS_EEE_RX_LPI 0x0100
#define MDIO_PCS_STAT1_CLKSTOP_CAP 0x0040
#define MDIO_PCS_CTRL1_CLKSTOP_EN 0x0400
#define MDIO_AN_10GBT_CTRL 32
#define MDIO_AN_10GBT_STAT 33
#define MDIO_AN_10GBT_CTRL_ADV2_5G 0x0080
#define MDIO_AN_10GBT_CTRL_ADV5G 0x0100
#define MDIO_AN_10GBT_CTRL_ADV10G 0x1000
#define MDIO_AN_10GBT_STAT_LP2_5G 0x0020
#define MDIO_AN_10GBT_STAT_LP5G 0x0040
#define MDIO_AN_10GBT_STAT_LP10G 0x0800
#define MDIO_AN_10GBT_STAT_LOCOK 0x2000
#define MDIO_AN_10GBT_STAT_REMOK 0x1000
#define MDIO_AN_10GBT_STAT_MS 0x4000
#define MDIO_AN_10GBT_STAT_MSFLT 0x8000
#define MDIO_PMA_10GBT_SWAPPOL 130
#define MDIO_PMA_10GBT_TXPWR 131
#define MDIO_PMA_SPEED_2_5G 0x2000
#define MDIO_PMA_SPEED_5G 0x4000
#define MDIO_PMA_SPEED_10G 0x0001
#define MDIO_PMA_SPEED_1000 0x0010
#define MDIO_PMA_SPEED_100 0x0020
#define MDIO_PMA_SPEED_10 0x0040
#define MDIO_PMA_EXTABLE_10GBT 0x0004
#define MDIO_PMA_EXTABLE_1000BT 0x0020
#define MDIO_PMA_EXTABLE_100BTX 0x0080
#define MDIO_PMA_EXTABLE_10BT 0x0100
#define MDIO_PMA_EXTABLE_NBT 0x4000
#define MDIO_PMA_NG_EXTABLE_2_5GBT 0x0001
#define MDIO_PMA_NG_EXTABLE_5GBT 0x0002
#define MDIO_DEVS_PRESENT(devad) (1 << (devad))
#define MDIO_DEVS_C22PRESENT MDIO_DEVS_PRESENT(0)
#define MDIO_DEVS_PMAPMD MDIO_DEVS_PRESENT(MDIO_MMD_PMAPMD)
#define MDIO_DEVS_PCS MDIO_DEVS_PRESENT(MDIO_MMD_PCS)
#define MDIO_DEVS_PHYXS MDIO_DEVS_PRESENT(MDIO_MMD_PHYXS)
#define MDIO_DEVS_AN MDIO_DEVS_PRESENT(MDIO_MMD_AN)
#define MDIO_DEVS_VEND1 MDIO_DEVS_PRESENT(MDIO_MMD_VEND1)
#define MDIO_DEVS_VEND2 MDIO_DEVS_PRESENT(MDIO_MMD_VEND2)
#define MDIO_PRTAD_NONE (-1)
#define MDIO_DEVAD_NONE (-1)
#define MDIO_SUPPORTS_C22 1
#define MDIO_SUPPORTS_C45 2
#define MDIO_EMULATE_C22 4
#define MII_ADDR_C45 (1 << 30)
#define MDIO_PHY_ID_C45 0x8000
#define MDIO_PHY_ID_PRTAD 0x03e0
#define MDIO_PHY_ID_DEVAD 0x001f
#define MDIO_PHY_ID_C45_MASK (MDIO_PHY_ID_C45 | MDIO_PHY_ID_PRTAD | MDIO_PHY_ID_DEVAD)
#define mdio_phy_id_is_c45(id) (((id) & MDIO_PHY_ID_C45) && !((id) & ~MDIO_PHY_ID_C45_MASK))
#define mdio_phy_id_prtad(id) (((id) & MDIO_PHY_ID_PRTAD) >> 5)
#define mdio_phy_id_devad(id) ((id) & MDIO_PHY_ID_DEVAD)
#define mdio_phy_id_c45(prtad, devad) ((u16)(MDIO_PHY_ID_C45 | ((prtad) << 5) | (devad)))

/* EEE capability (clause 45 register 3.20) -> link modes. */
static inline void mii_eee_cap1_mod_linkmode_t(unsigned long *adv, u32 val)
{
	linkmode_mod_bit(ETHTOOL_LINK_MODE_100baseT_Full_BIT, adv, val & MDIO_EEE_100TX);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseT_Full_BIT, adv, val & MDIO_EEE_1000T);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10000baseT_Full_BIT, adv, val & MDIO_EEE_10GT);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseKX_Full_BIT, adv, val & MDIO_EEE_1000KX);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10000baseKX4_Full_BIT, adv, val & MDIO_EEE_10GKX4);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10000baseKR_Full_BIT, adv, val & MDIO_EEE_10GKR);
}
#define mii_eee_cap1_mod_linkmode_adv_t mii_eee_cap1_mod_linkmode_t
static inline u32 linkmode_to_mii_eee_cap1_t(const unsigned long *adv)
{
	u32 result = 0;

	if (linkmode_test_bit(ETHTOOL_LINK_MODE_100baseT_Full_BIT, adv))
		result |= MDIO_EEE_100TX;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_1000baseT_Full_BIT, adv))
		result |= MDIO_EEE_1000T;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_10000baseT_Full_BIT, adv))
		result |= MDIO_EEE_10GT;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_1000baseKX_Full_BIT, adv))
		result |= MDIO_EEE_1000KX;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_10000baseKX4_Full_BIT, adv))
		result |= MDIO_EEE_10GKX4;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_10000baseKR_Full_BIT, adv))
		result |= MDIO_EEE_10GKR;
	return result;
}
#define mii_eee_cap2_mod_linkmode_adv_t(adv, val) do { \
	linkmode_mod_bit(ETHTOOL_LINK_MODE_2500baseT_Full_BIT, adv, (val) & MDIO_EEE_2_5GT); \
	linkmode_mod_bit(ETHTOOL_LINK_MODE_5000baseT_Full_BIT, adv, (val) & MDIO_EEE_5GT); } while (0)
#define mii_eee_cap2_mod_linkmode_sup_t mii_eee_cap2_mod_linkmode_adv_t

/* ---- Network device extras ------------------------------------------------- */

#define passthru_features_check ldh_passthru_features_check
static inline netdev_features_t ldh_passthru_features_check(struct sk_buff *skb, struct net_device *dev, netdev_features_t features)
{
	(void)skb; (void)dev;
	return features;
}

/* ---- Bits, time, PM helpers drivers expect ------------------------------------ */

#ifndef for_each_set_bit_from
#define for_each_set_bit_from(bit, addr, size) \
	for ((bit) = find_next_bit((addr), (size), (bit)); (bit) < (size); (bit) = find_next_bit((addr), (size), (bit) + 1))
#endif
#ifndef for_each_clear_bit_from
#define for_each_clear_bit_from(bit, addr, size) \
	for ((bit) = find_next_zero_bit((addr), (size), (bit)); (bit) < (size); (bit) = find_next_zero_bit((addr), (size), (bit) + 1))
#endif
static inline struct timespec64 ldh_timespec64_norm(s64 sec, s64 nsec)
{
	struct timespec64 t;

	while (nsec >= NSEC_PER_SEC) { nsec -= NSEC_PER_SEC; sec++; }
	while (nsec < 0) { nsec += NSEC_PER_SEC; sec--; }
	t.tv_sec = sec;
	t.tv_nsec = (long)nsec;
	return t;
}
static inline struct timespec64 timespec64_add(struct timespec64 a, struct timespec64 b)
{ return ldh_timespec64_norm(a.tv_sec + b.tv_sec, (s64)a.tv_nsec + b.tv_nsec); }
static inline struct timespec64 timespec64_sub(struct timespec64 a, struct timespec64 b)
{ return ldh_timespec64_norm(a.tv_sec - b.tv_sec, (s64)a.tv_nsec - b.tv_nsec); }
static inline int timespec64_compare(const struct timespec64 *a, const struct timespec64 *b)
{
	if (a->tv_sec != b->tv_sec)
		return a->tv_sec < b->tv_sec ? -1 : 1;
	return a->tv_nsec < b->tv_nsec ? -1 : a->tv_nsec > b->tv_nsec;
}
#define set_normalized_timespec64(ts, sec, nsec) (*(ts) = ldh_timespec64_norm((sec), (nsec)))
#define _DEFINE_DEV_PM_OPS(name, suspend_fn, resume_fn, runtime_suspend_fn, runtime_resume_fn, idle_fn) \
	const struct dev_pm_ops name = { SYSTEM_SLEEP_PM_OPS(suspend_fn, resume_fn) \
		RUNTIME_PM_OPS(runtime_suspend_fn, runtime_resume_fn, idle_fn) }
#ifndef DEFINE_DEV_PM_OPS
#define DEFINE_DEV_PM_OPS(name, s, r, rs, rr, i) _DEFINE_DEV_PM_OPS(name, s, r, rs, rr, i)
#endif

/* ---- XDP: the structures; no program is ever attached ------------------------ */

enum xdp_action { XDP_ABORTED = 0, XDP_DROP, XDP_PASS, XDP_TX, XDP_REDIRECT };
enum xdp_mem_type { MEM_TYPE_PAGE_SHARED = 0, MEM_TYPE_PAGE_ORDER0, MEM_TYPE_PAGE_POOL, MEM_TYPE_XSK_BUFF_POOL };
#define XDP_XMIT_FLUSH (1U << 0)
#define XDP_XMIT_FLAGS_MASK XDP_XMIT_FLUSH
#define XDP_PACKET_HEADROOM 256
#define XDP_FLAGS_HAS_FRAGS (1U << 0)
enum netdev_xdp_act {
	NETDEV_XDP_ACT_BASIC = 1, NETDEV_XDP_ACT_REDIRECT = 2, NETDEV_XDP_ACT_NDO_XMIT = 4,
	NETDEV_XDP_ACT_XSK_ZEROCOPY = 8, NETDEV_XDP_ACT_HW_OFFLOAD = 16, NETDEV_XDP_ACT_RX_SG = 32,
	NETDEV_XDP_ACT_NDO_XMIT_SG = 64,
};
enum bpf_netdev_command { XDP_SETUP_PROG, XDP_SETUP_PROG_HW, BPF_OFFLOAD_MAP_ALLOC, BPF_OFFLOAD_MAP_FREE, XDP_SETUP_XSK_POOL };
struct xdp_mem_info { u32 type; u32 id; };
struct xdp_rxq_info {
	struct net_device *dev;
	u32 queue_index;
	u32 reg_state;
	struct xdp_mem_info mem;
	unsigned int napi_id;
	u32 frag_size;
};
struct xdp_txq_info { struct net_device *dev; };
struct xdp_buff {
	void *data;
	void *data_end;
	void *data_meta;
	void *data_hard_start;
	struct xdp_rxq_info *rxq;
	struct xdp_txq_info *txq;
	u32 frame_sz;
	u32 flags;
};
struct xdp_frame {
	void *data;
	u16 len;
	u16 headroom;
	u32 metasize;
	struct xdp_mem_info mem;
	struct net_device *dev_rx;
	u32 frame_sz;
	u32 flags;
};
struct skb_shared_info;
struct netlink_ext_ack;
struct netdev_bpf {
	enum bpf_netdev_command command;
	union {
		struct { u32 flags; struct bpf_prog *prog; struct netlink_ext_ack *extack; };
		struct { void *pool; u16 queue_id; } xsk;
	};
};
static inline void xdp_init_buff(struct xdp_buff *xdp, u32 frame_sz, struct xdp_rxq_info *rxq)
{
	xdp->frame_sz = frame_sz;
	xdp->rxq = rxq;
	xdp->flags = 0;
}
static inline void xdp_prepare_buff(struct xdp_buff *xdp, unsigned char *hard_start, int headroom, int data_len, const bool meta_valid)
{
	unsigned char *data = hard_start + headroom;

	xdp->data_hard_start = hard_start;
	xdp->data = data;
	xdp->data_end = data + data_len;
	xdp->data_meta = meta_valid ? data : data + 1;
}
#define xdp_buff_clear_frags_flag(xdp) ((xdp)->flags &= ~XDP_FLAGS_HAS_FRAGS)
#define xdp_buff_set_frags_flag(xdp) ((xdp)->flags |= XDP_FLAGS_HAS_FRAGS)
#define xdp_buff_has_frags(xdp) (!!((xdp)->flags & XDP_FLAGS_HAS_FRAGS))
#define xdp_frame_has_frags(f) (!!((f)->flags & XDP_FLAGS_HAS_FRAGS))
#define xdp_get_frame_len(f) ((unsigned int)(f)->len)
#define xdp_get_shared_info_from_frame(f) ((struct skb_shared_info *)NULL)
#define xdp_get_shared_info_from_buff(x) ((struct skb_shared_info *)NULL)
#define xdp_get_buff_len(x) ((unsigned int)((x)->data_end - (x)->data))
#define xdp_data_meta_unsupported(x) ((x)->data_meta = (x)->data + 1)
#define xdp_convert_buff_to_frame(xdp) ((struct xdp_frame *)NULL)
#define xdp_return_frame(f) do { (void)(f); } while (0)
#define xdp_return_frame_rx_napi(f) do { (void)(f); } while (0)
#define xdp_return_frame_bulk(f, bq) do { (void)(f); } while (0)
#define xdp_do_redirect(dev, xdp, prog) (-EOPNOTSUPP)
#define xdp_do_flush() do { } while (0)
#define xdp_do_flush_map() do { } while (0)
#define xdp_rxq_info_reg(rxq, d_, index_, napi_) \
	({ (rxq)->dev = (d_); (rxq)->queue_index = (index_); (rxq)->napi_id = (napi_); (rxq)->reg_state = 1; 0; })
#define __xdp_rxq_info_reg(rxq, d_, index_, napi_, frag_) xdp_rxq_info_reg(rxq, d_, index_, napi_)
#define xdp_rxq_info_unreg(rxq) ((rxq)->reg_state = 0)
#define xdp_rxq_info_is_reg(rxq) ((rxq)->reg_state == 1)
#define xdp_rxq_info_reg_mem_model(rxq, type_, allocator_) ((rxq)->mem.type = (type_), 0)
#define xdp_rxq_info_unreg_mem_model(rxq) do { (void)(rxq); } while (0)
#define xdp_features_set_redirect_target(dev, sg) do { (void)(dev); } while (0)
#define xdp_features_clear_redirect_target(dev) do { (void)(dev); } while (0)
#define xdp_set_features_flag(dev, val) ((dev)->xdp_features = (val))
#define xdp_clear_features_flag(dev) ((dev)->xdp_features = 0)
#define bpf_prog_run_xdp(prog, xdp) XDP_PASS
#define bpf_prog_put(prog) do { (void)(prog); } while (0)
#define bpf_prog_add(prog, n) do { (void)(prog); } while (0)
#define bpf_prog_inc(prog) do { (void)(prog); } while (0)
#define bpf_warn_invalid_xdp_action(dev, prog, act) do { } while (0)
#define trace_xdp_exception(dev, prog, act) do { } while (0)
#define xdp_master_redirect(xdp) XDP_ABORTED
#define xdp_attachment_setup(info, bpf) do { } while (0)
#define xdp_update_skb_shared_info(...) do { } while (0)
#define xdp_build_skb_from_frame(f, dev) ((struct sk_buff *)NULL)
#define page_pool_get_dma_dir(pool) DMA_FROM_DEVICE

/* ---- Traffic control offloads: structures; the host never asks ----------------- */

struct flow_dissector { unsigned long long used_keys; unsigned short offset[32]; };
enum flow_dissector_key_id {
	FLOW_DISSECTOR_KEY_CONTROL, FLOW_DISSECTOR_KEY_BASIC, FLOW_DISSECTOR_KEY_IPV4_ADDRS,
	FLOW_DISSECTOR_KEY_IPV6_ADDRS, FLOW_DISSECTOR_KEY_PORTS, FLOW_DISSECTOR_KEY_PORTS_RANGE,
	FLOW_DISSECTOR_KEY_ICMP, FLOW_DISSECTOR_KEY_ETH_ADDRS, FLOW_DISSECTOR_KEY_TIPC,
	FLOW_DISSECTOR_KEY_ARP, FLOW_DISSECTOR_KEY_VLAN, FLOW_DISSECTOR_KEY_FLOW_LABEL,
	FLOW_DISSECTOR_KEY_GRE_KEYID, FLOW_DISSECTOR_KEY_MPLS_ENTROPY, FLOW_DISSECTOR_KEY_ENC_KEYID,
	FLOW_DISSECTOR_KEY_ENC_IPV4_ADDRS, FLOW_DISSECTOR_KEY_ENC_IPV6_ADDRS, FLOW_DISSECTOR_KEY_ENC_CONTROL,
	FLOW_DISSECTOR_KEY_ENC_PORTS, FLOW_DISSECTOR_KEY_MPLS, FLOW_DISSECTOR_KEY_TCP, FLOW_DISSECTOR_KEY_IP,
	FLOW_DISSECTOR_KEY_CVLAN, FLOW_DISSECTOR_KEY_ENC_IP, FLOW_DISSECTOR_KEY_ENC_OPTS, FLOW_DISSECTOR_KEY_META,
	FLOW_DISSECTOR_KEY_CT, FLOW_DISSECTOR_KEY_HASH, FLOW_DISSECTOR_KEY_NUM_OF_VLANS,
	FLOW_DISSECTOR_KEY_PPPOE, FLOW_DISSECTOR_KEY_L2TPV3, FLOW_DISSECTOR_KEY_MAX,
};
#define BIT_ULL_FLOW(k) (1ULL << (k))
struct flow_dissector_key_control { u16 thoff; u16 addr_type; u32 flags; };
struct flow_dissector_key_basic { __be16 n_proto; u8 ip_proto; u8 padding; };
struct flow_dissector_key_eth_addrs { unsigned char dst[ETH_ALEN]; unsigned char src[ETH_ALEN]; };
struct flow_dissector_key_vlan { u16 vlan_id:12, vlan_dei:1, vlan_priority:3; __be16 vlan_tpid; __be16 vlan_eth_type; u16 padding; };
struct flow_dissector_key_ipv4_addrs { __be32 src; __be32 dst; };
struct flow_dissector_key_ports { union { __be32 ports; struct { __be16 src; __be16 dst; }; }; };
struct flow_match { struct flow_dissector *dissector; void *mask; void *key; };
struct flow_match_basic { struct flow_dissector_key_basic *key, *mask; };
struct flow_match_control { struct flow_dissector_key_control *key, *mask; };
struct flow_match_eth_addrs { struct flow_dissector_key_eth_addrs *key, *mask; };
struct flow_match_vlan { struct flow_dissector_key_vlan *key, *mask; };
struct flow_match_ipv4_addrs { struct flow_dissector_key_ipv4_addrs *key, *mask; };
struct flow_match_ports { struct flow_dissector_key_ports *key, *mask; };
struct flow_action_entry { int id; u32 hw_index; };
struct flow_action { unsigned int num_entries; struct flow_action_entry entries[]; };
struct flow_rule { struct flow_match match; struct flow_action action; };
enum flow_cls_command { FLOW_CLS_REPLACE, FLOW_CLS_DESTROY, FLOW_CLS_STATS, FLOW_CLS_TMPLT_CREATE, FLOW_CLS_TMPLT_DESTROY };
struct flow_cls_common_offload { u32 chain_index; __be16 protocol; u32 prio; struct netlink_ext_ack *extack; };
struct flow_cls_offload { struct flow_cls_common_offload common; enum flow_cls_command command; bool use_act_stats; unsigned long cookie; struct flow_rule *rule; u32 classid; };
#define flow_cls_offload_flow_rule(f) ((f)->rule)
#define flow_rule_match_key(rule, key) (((rule)->match.dissector->used_keys & (1ULL << (key))) != 0)
#define ldh_flow_match(rule, out) do { (out)->key = (rule)->match.key; (out)->mask = (rule)->match.mask; } while (0)
#define flow_rule_match_basic(rule, out) ldh_flow_match(rule, out)
#define flow_rule_match_control(rule, out) ldh_flow_match(rule, out)
#define flow_rule_match_eth_addrs(rule, out) ldh_flow_match(rule, out)
#define flow_rule_match_vlan(rule, out) ldh_flow_match(rule, out)
#define flow_rule_match_ipv4_addrs(rule, out) ldh_flow_match(rule, out)
#define flow_rule_match_ports(rule, out) ldh_flow_match(rule, out)
#define flow_rule_match_has_control_flags(rule, extack) false
#define flow_block_cb_setup_simple(f, list, cb, ident, priv, ingress_only) (-EOPNOTSUPP)
#define tc_cls_can_offload_and_chain0(dev, common) false
#define tc_classid_to_hwtc(dev, classid) (-1)
#define tc_can_offload(dev) false
struct tc_cbs_qopt_offload { u8 enable; s32 queue; s32 hicredit; s32 locredit; s32 idleslope; s32 sendslope; };
struct tc_etf_qopt_offload { u8 enable; s32 queue; };
struct tc_query_caps_base { enum tc_setup_type type; void *caps; };
struct tc_taprio_caps { bool supports_queue_max_sdu:1; bool gate_mask_per_txq:1; bool broken_mqprio:1; };
struct tc_mqprio_caps { bool validate_queue_counts:1; };
struct tc_mqprio_qopt { u8 num_tc; u8 prio_tc_map[16]; u8 hw; u16 count[16]; u16 offset[16]; };
struct tc_mqprio_qopt_offload { struct tc_mqprio_qopt qopt; struct netlink_ext_ack *extack; u16 mode; u16 shaper; u32 flags; u64 min_rate[16]; u64 max_rate[16]; unsigned long preemptible_tcs; };
enum tc_taprio_qopt_cmd { TAPRIO_CMD_REPLACE, TAPRIO_CMD_DESTROY, TAPRIO_CMD_STATS, TAPRIO_CMD_QUEUE_STATS };
enum tc_taprio_sched_cmd { TC_TAPRIO_CMD_SET_GATES = 0x00, TC_TAPRIO_CMD_SET_AND_HOLD = 0x01, TC_TAPRIO_CMD_SET_AND_RELEASE = 0x02 };
struct tc_taprio_sched_entry { u8 command; u32 gate_mask; u32 interval; };
struct tc_taprio_qopt_stats { u64 window_drops; u64 tx_overruns; };
struct tc_taprio_qopt_queue_stats { int queue; struct tc_taprio_qopt_stats stats; };
struct tc_taprio_qopt_offload {
	enum tc_taprio_qopt_cmd cmd;
	union {
		struct tc_taprio_qopt_stats stats;
		struct tc_taprio_qopt_queue_stats queue_stats;
		struct {
			struct tc_mqprio_qopt_offload mqprio;
			struct netlink_ext_ack *extack;
			ktime_t base_time;
			u64 cycle_time;
			u64 cycle_time_extension;
			u32 max_sdu[16];
			size_t num_entries;
			struct tc_taprio_sched_entry entries[];
		};
	};
};
#define TC_MQPRIO_HW_OFFLOAD_TCS 1
#define TC_MQPRIO_MODE_DCB 0
#define TC_MQPRIO_MODE_CHANNEL 1
#define TC_MQPRIO_SHAPER_DCB 0
#define TC_MQPRIO_SHAPER_BW_RATE 1
#define TC_QOPT_MAX_QUEUE 16
#define TC_BITMASK 15
#define TC_MAX_QUEUE 16

/* ---- SR-IOV VF information (rtnetlink) ---------------------------------------- */

struct ifla_vf_info {
	u32 vf;
	u8 mac[32];
	u32 vlan;
	u32 qos;
	u32 spoofchk;
	u32 linkstate;
	u32 min_tx_rate;
	u32 max_tx_rate;
	u32 rss_query_en;
	u32 trusted;
	__be16 vlan_proto;
};
struct ifla_vf_stats { u64 rx_packets; u64 tx_packets; u64 rx_bytes; u64 tx_bytes; u64 broadcast; u64 multicast; u64 rx_dropped; u64 tx_dropped; };
enum { IFLA_VF_LINK_STATE_AUTO, IFLA_VF_LINK_STATE_ENABLE, IFLA_VF_LINK_STATE_DISABLE };

/* ---- SCTP header (checksum offload) ------------------------------------------- */

struct sctphdr { __be16 source; __be16 dest; __be32 vtag; __le32 checksum; };
#define sctp_hdr(skb) ((struct sctphdr *)skb_transport_header(skb))

/* ---- I2C: a bus of bit-banging (thermal sensor, SFP) does not come up ------------ */

struct i2c_adapter;
struct i2c_msg { u16 addr; u16 flags; u16 len; u8 *buf; };
#define I2C_M_RD 0x0001
struct i2c_algorithm {
	int (*master_xfer)(struct i2c_adapter *adap, struct i2c_msg *msgs, int num);
	int (*xfer)(struct i2c_adapter *adap, struct i2c_msg *msgs, int num);
	u32 (*functionality)(struct i2c_adapter *adap);
};
struct i2c_adapter {
	struct module *owner;
	unsigned int class;
	const struct i2c_algorithm *algo;
	void *algo_data;
	int timeout;
	int retries;
	struct device dev;
	int nr;
	char name[48];
};
struct i2c_algo_bit_data {
	void *data;
	void (*setsda)(void *data, int state);
	void (*setscl)(void *data, int state);
	int (*getsda)(void *data);
	int (*getscl)(void *data);
	int (*pre_xfer)(struct i2c_adapter *adap);
	void (*post_xfer)(struct i2c_adapter *adap);
	int udelay;
	int timeout;
	bool can_do_atomic;
};
struct i2c_client { unsigned short flags; unsigned short addr; char name[20]; struct i2c_adapter *adapter; struct device dev; };
struct i2c_board_info { char type[20]; unsigned short flags; unsigned short addr; void *platform_data; };
#define I2C_BOARD_INFO(dev_type, dev_addr) .type = dev_type, .addr = (dev_addr)
#define I2C_CLASS_HWMON (1 << 0)
#define I2C_CLASS_SPD (1 << 7)
#define i2c_set_adapdata(adap, data) dev_set_drvdata(&(adap)->dev, data)
#define i2c_get_adapdata(adap) dev_get_drvdata(&(adap)->dev)
#define i2c_bit_add_bus(adap) (-ENODEV)
#define i2c_add_adapter(adap) (-ENODEV)
#define i2c_del_adapter(adap) do { (void)(adap); } while (0)
#define i2c_new_client_device(adap, info) ((struct i2c_client *)ERR_PTR(-ENODEV))
#define i2c_unregister_device(c) do { (void)(c); } while (0)
#define i2c_smbus_read_byte_data(c, cmd) (-ENODEV)
#define i2c_smbus_write_byte_data(c, cmd, v) (-ENODEV)
#define i2c_smbus_read_word_data(c, cmd) (-ENODEV)
#define i2c_transfer(adap, msgs, num) (-ENODEV)

/* ---- hwmon: absent --------------------------------------------------------- */

struct sensor_device_attribute { struct device_attribute dev_attr; int index; };
#define hwmon_device_register_with_groups(dev, name, drvdata, groups) ((struct device *)ERR_PTR(-ENODEV))
#define devm_hwmon_device_register_with_groups(dev, name, drvdata, groups) ((struct device *)ERR_PTR(-ENODEV))
#define devm_hwmon_device_register_with_info(dev, name, drvdata, info, groups) ((struct device *)ERR_PTR(-ENODEV))
#define hwmon_device_unregister(dev) do { (void)(dev); } while (0)

/* ---- Small functions (compat/src/netx.c or here) ---------------------------- */

static inline u64 div_u64_rem(u64 dividend, u32 divisor, u32 *remainder)
{
	*remainder = (u32)(dividend % divisor);
	return dividend / divisor;
}
static inline s64 div_s64_rem(s64 dividend, s32 divisor, s32 *remainder)
{
	*remainder = (s32)(dividend % divisor);
	return dividend / divisor;
}
static inline u64 div64_u64_rem(u64 dividend, u64 divisor, u64 *remainder)
{
	*remainder = dividend % divisor;
	return dividend / divisor;
}
#define be16_to_cpus(p) (*(p) = be16_to_cpu(*(__be16 *)(p)))
#define cpu_to_be16s(p) (*(__be16 *)(p) = cpu_to_be16(*(p)))
#define be32_to_cpus(p) (*(p) = be32_to_cpu(*(__be32 *)(p)))
#define cpu_to_be32s(p) (*(__be32 *)(p) = cpu_to_be32(*(p)))
static inline bool bitmap_andnot_ldh(unsigned long *dst, const unsigned long *a, const unsigned long *b, unsigned int nbits)
{
	unsigned int i;
	unsigned long any = 0;

	for (i = 0; i < BITS_TO_LONGS(nbits); i++)
		any |= (dst[i] = a[i] & ~b[i]);
	return any != 0;
}
#ifndef bitmap_andnot
#define bitmap_andnot(dst, a, b, n) bitmap_andnot_ldh(dst, a, b, n)
#endif
#define linkmode_andnot(dst, a, b) bitmap_andnot(dst, a, b, __ETHTOOL_LINK_MODE_MASK_NBITS)
#define linkmode_and(dst, a, b) bitmap_and(dst, a, b, __ETHTOOL_LINK_MODE_MASK_NBITS)
#define linkmode_or(dst, a, b) bitmap_or(dst, a, b, __ETHTOOL_LINK_MODE_MASK_NBITS)
#define linkmode_set_bit_array(arr, n, addr) do { unsigned int __i; for (__i = 0; __i < (n); __i++) __set_bit((arr)[__i], addr); } while (0)
static inline void mii_lpa_mod_linkmode_lpa_t(unsigned long *lp, u32 lpa)
{
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10baseT_Half_BIT, lp, lpa & LPA_10HALF);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10baseT_Full_BIT, lp, lpa & LPA_10FULL);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_100baseT_Half_BIT, lp, lpa & LPA_100HALF);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_100baseT_Full_BIT, lp, lpa & LPA_100FULL);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_Pause_BIT, lp, lpa & LPA_PAUSE_CAP);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, lp, lpa & LPA_PAUSE_ASYM);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_Autoneg_BIT, lp, lpa & LPA_LPACK);
}
static inline void mii_stat1000_mod_linkmode_lpa_t(unsigned long *lp, u32 lpa)
{
	linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseT_Half_BIT, lp, lpa & LPA_1000HALF);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseT_Full_BIT, lp, lpa & LPA_1000FULL);
}
static inline u32 mii_lpa_to_ethtool_lpa_t(u32 lpa)
{
	u32 result = 0;

	if (lpa & LPA_LPACK)
		result |= ADVERTISED_Autoneg;
	return result | mii_adv_to_ethtool_adv_t(lpa);
}
static inline u32 mii_stat1000_to_ethtool_lpa_t(u32 lpa)
{
	u32 result = 0;

	if (lpa & LPA_1000HALF)
		result |= ADVERTISED_1000baseT_Half;
	if (lpa & LPA_1000FULL)
		result |= ADVERTISED_1000baseT_Full;
	return result;
}
static inline void hlist_add_behind(struct hlist_node *n, struct hlist_node *prev)
{
	n->next = prev->next;
	prev->next = n;
	n->pprev = &prev->next;
	if (n->next)
		n->next->pprev = &n->next;
}
#define kmalloc_size_roundup(size) ((size_t)(size))
#define pm_runtime_resume(dev) 0
#define pm_schedule_suspend(dev, delay) 0
#define pm_runtime_idle(dev) 0
#define skb_tstamp_tx(skb, hwtstamps) do { (void)(skb); (void)(hwtstamps); } while (0)
#define skb_txtime_consumed(skb) do { (void)(skb); } while (0)
#define eth_platform_get_mac_address(dev, mac) (-ENODEV)
void __page_frag_cache_drain(struct page *page, unsigned int count);
void csum_replace_by_diff(__sum16 *sum, __wsum diff);
struct rtnl_link_stats64 *dev_get_stats(struct net_device *dev, struct rtnl_link_stats64 *storage);
u32 eth_get_headlen(const struct net_device *dev, const void *data, u32 len);
void netdev_rss_key_fill(void *buffer, size_t len);

/* ---- Batch 2 (13.12): bnx2, alx, atl1c, sky2, tg3 --------------------------- */

#define L1_CACHE_ALIGN(x) ALIGN(x, L1_CACHE_BYTES)
#define swab32s(p) (*(p) = swab32(*(p)))
#define swab16s(p) (*(p) = swab16(*(p)))
#define is_kdump_kernel() false
#define dev_set_threaded(dev, threaded) 0
#define CRC32_POLY_LE 0xedb88320
#define CRC32_POLY_BE 0x04c11db7
#define skb_clear_hash(skb) ((skb)->hash = 0, (skb)->sw_hash = 0, (skb)->l4_hash = 0)
#define skb_copy_hash(to, from) ((to)->hash = (from)->hash, (to)->sw_hash = (from)->sw_hash, (to)->l4_hash = (from)->l4_hash)
#define __vlan_hwaccel_copy_tag(to, from) \
	do { if (skb_vlan_tag_present(from)) __vlan_hwaccel_put_tag((to), (from)->vlan_proto, (from)->vlan_tci); } while (0)
#define of_get_ethdev_address(np, dev) (-ENODEV)
#define of_get_mac_address(np, addr) (-ENODEV)
#define device_get_ethdev_address(dev, ndev) (-ENODEV)
#define pci_dev_present(ids) 0
#define pdev_is_ssb_gige_core(pdev) false
#define ssb_gige_get_macaddr(pdev, mac) (-ENODEV)
#define ssb_gige_get_phyaddr(pdev) 0
#define ssb_gige_is_rgmii(pdev) false
#define ssb_gige_have_roboswitch(pdev) false
#define ssb_gige_one_dma_at_once(pdev) false
#define ssb_gige_must_flush_posted_writes(pdev) false
#define ETHTOOL_GCOALESCE 0x0000000e
#define ETHTOOL_SCOALESCE 0x0000000f

/* PCI registers and flags. */
#define PCI_STATUS_ERROR_BITS 0xf900
#define PCI_X_CMD_MAX_SPLIT 0x0070
#define PCI_ERR_UNCOR_SEVER 0x0c
#define PCI_ERR_UNC_DLP 0x00000010
#define PCI_ERR_UNC_FCP 0x00002000
#define PCI_MSIX_ENTRY_SIZE 16
#define PCI_MSIX_ENTRY_VECTOR_CTRL 12
#define PCI_MSIX_ENTRY_CTRL_MASKBIT 0x00000001
#define PCI_DEV_FLAGS_MSI_INTX_DISABLE_BUG (1 << 0)

/* VPD: the host does not read it (the drivers fall back to defaults). */
#define PCI_VPD_RO_KEYWORD_PARTNO "PN"
#define PCI_VPD_RO_KEYWORD_SERIALNO "SN"
#define PCI_VPD_RO_KEYWORD_MFR_ID "MN"
#define PCI_VPD_RO_KEYWORD_VENDOR0 "V0"
#define PCI_VPD_RO_KEYWORD_CHKSUM "RV"
#define pci_vpd_alloc(dev, size) ((void *)ERR_PTR(-ENODEV))
#define pci_vpd_find_ro_info_keyword(buf, len, kw, size) (-ENOENT)
#define pci_vpd_check_csum(buf, len) (-ENOENT)
#define pci_read_vpd(dev, pos, count, buf) ((ssize_t)-ENODEV)
#define pci_write_vpd(dev, pos, count, buf) ((ssize_t)-ENODEV)
#define pci_read_vpd_any(dev, pos, count, buf) ((ssize_t)-ENODEV)
#define pci_write_vpd_any(dev, pos, count, buf) ((ssize_t)-ENODEV)

/* DMI: the host does not see the firmware tables; no quirk matches (kmore.h of
 * the Wi-Fi part may have it already). */
#ifndef DMI_MATCH
enum dmi_field {
	DMI_NONE, DMI_BIOS_VENDOR, DMI_BIOS_VERSION, DMI_BIOS_DATE, DMI_BIOS_RELEASE, DMI_EC_FIRMWARE_RELEASE,
	DMI_SYS_VENDOR, DMI_PRODUCT_NAME, DMI_PRODUCT_VERSION, DMI_PRODUCT_SERIAL, DMI_PRODUCT_UUID,
	DMI_PRODUCT_SKU, DMI_PRODUCT_FAMILY, DMI_BOARD_VENDOR, DMI_BOARD_NAME, DMI_BOARD_VERSION,
	DMI_BOARD_SERIAL, DMI_BOARD_ASSET_TAG, DMI_CHASSIS_VENDOR, DMI_CHASSIS_TYPE, DMI_CHASSIS_VERSION,
	DMI_CHASSIS_SERIAL, DMI_CHASSIS_ASSET_TAG, DMI_STRING_MAX, DMI_OEM_STRING,
};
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
#define dmi_get_system_info(field) ((const char *)NULL)
#define dmi_match(field, str) false
#endif

/* MII advertisement words <-> ethtool (legacy u32) and link modes. */
static inline u32 ethtool_adv_to_mii_ctrl1000_t(u32 ethadv)
{
	u32 result = 0;

	if (ethadv & ADVERTISED_1000baseT_Half)
		result |= ADVERTISE_1000HALF;
	if (ethadv & ADVERTISED_1000baseT_Full)
		result |= ADVERTISE_1000FULL;
	return result;
}
static inline u32 mii_ctrl1000_to_ethtool_adv_t(u32 adv)
{
	u32 result = 0;

	if (adv & ADVERTISE_1000HALF)
		result |= ADVERTISED_1000baseT_Half;
	if (adv & ADVERTISE_1000FULL)
		result |= ADVERTISED_1000baseT_Full;
	return result;
}
static inline u32 ethtool_adv_to_mii_adv_x(u32 ethadv)
{
	u32 result = 0;

	if (ethadv & ADVERTISED_1000baseT_Half)
		result |= ADVERTISE_1000XHALF;
	if (ethadv & ADVERTISED_1000baseT_Full)
		result |= ADVERTISE_1000XFULL;
	if (ethadv & ADVERTISED_Pause)
		result |= ADVERTISE_1000XPAUSE;
	if (ethadv & ADVERTISED_Asym_Pause)
		result |= ADVERTISE_1000XPSE_ASYM;
	return result;
}
static inline u32 mii_adv_to_ethtool_adv_x(u32 adv)
{
	u32 result = 0;

	if (adv & ADVERTISE_1000XHALF)
		result |= ADVERTISED_1000baseT_Half;
	if (adv & ADVERTISE_1000XFULL)
		result |= ADVERTISED_1000baseT_Full;
	if (adv & ADVERTISE_1000XPAUSE)
		result |= ADVERTISED_Pause;
	if (adv & ADVERTISE_1000XPSE_ASYM)
		result |= ADVERTISED_Asym_Pause;
	return result;
}
static inline u16 ethtool_adv_to_mmd_eee_adv_t(u32 adv)
{
	u16 reg = 0;

	if (adv & ADVERTISED_100baseT_Full)
		reg |= MDIO_EEE_100TX;
	if (adv & ADVERTISED_1000baseT_Full)
		reg |= MDIO_EEE_1000T;
	if (adv & ADVERTISED_10000baseT_Full)
		reg |= MDIO_EEE_10GT;
	if (adv & ADVERTISED_1000baseKX_Full)
		reg |= MDIO_EEE_1000KX;
	if (adv & ADVERTISED_10000baseKX4_Full)
		reg |= MDIO_EEE_10GKX4;
	if (adv & ADVERTISED_10000baseKR_Full)
		reg |= MDIO_EEE_10GKR;
	return reg;
}
static inline u32 mmd_eee_adv_to_ethtool_adv_t(u16 eee_adv)
{
	u32 adv = 0;

	if (eee_adv & MDIO_EEE_100TX)
		adv |= ADVERTISED_100baseT_Full;
	if (eee_adv & MDIO_EEE_1000T)
		adv |= ADVERTISED_1000baseT_Full;
	if (eee_adv & MDIO_EEE_10GT)
		adv |= ADVERTISED_10000baseT_Full;
	return adv;
}
static inline u16 mii_advertise_flowctrl(int cap)
{
	u16 adv = 0;

	if (cap & FLOW_CTRL_RX)
		adv = ADVERTISE_PAUSE_CAP | ADVERTISE_PAUSE_ASYM;
	if (cap & FLOW_CTRL_TX)
		adv ^= ADVERTISE_PAUSE_ASYM;
	return adv;
}

/* Clause 45 MDIO for drivers with their own PHY code (alx): ioctl unsupported. */
struct mdio_if_info {
	int prtad;
	u32 mmds;
	unsigned int mode_support;
	struct net_device *dev;
	int (*mdio_read)(struct net_device *dev, int prtad, int devad, u16 addr);
	int (*mdio_write)(struct net_device *dev, int prtad, int devad, u16 addr, u16 val);
};
#define mdio_mii_ioctl(mdio, mii_data, cmd) (-EOPNOTSUPP)
#define mdio45_probe(mdio, prtad) (-ENODEV)

/* Segmentation in software: not done by the host (the drivers' fallback for
 * hardware TSO bugs drops the frame instead). */
#define skb_gso_segment(skb, features) ((struct sk_buff *)ERR_PTR(-EOPNOTSUPP))
struct sk_buff *skb_copy_expand(const struct sk_buff *skb, int newheadroom, int newtailroom, gfp_t gfp);

/* ---- Batch 3 (13.12): r8169 and its PHYs, tg3 -------------------------------- */

#ifndef ELNRNG
#define ELNRNG 48
#endif
#ifndef EUNATCH
#define EUNATCH 49
#endif
#define PCIBIOS_SUCCESSFUL 0x00
#define netdev_sw_irq_coalesce_default_on(dev) do { (void)(dev); } while (0)
#define pci_reset_bus(dev) (-ENOTTY)
#define pcim_set_mwi(dev) 0
#define pm_request_resume(dev) 0
#define skb_transport_header_was_set(skb) ((skb)->transport_header != (typeof((skb)->transport_header))~0U)
#define vlan_features_check(skb, features) (features)
#define netdev_notice_once(dev, fmt, ...) netdev_info(dev, fmt, ##__VA_ARGS__)
static inline u32 eth_hw_addr_crc(struct netdev_hw_addr *ha) { return ether_crc(ETH_ALEN, ha->addr); }
static inline int pci_status_get_and_clear_errors(struct pci_dev *pdev)
{
	u16 status;
	int ret = pci_read_config_word(pdev, PCI_STATUS, &status);

	if (ret != PCIBIOS_SUCCESSFUL)
		return -EIO;
	status &= PCI_STATUS_ERROR_BITS;
	if (status)
		pci_write_config_word(pdev, PCI_STATUS, status);
	return status;
}
/* BQL: the host has no byte queue limits; the doorbell always rings. */
static inline bool __netdev_sent_queue(struct net_device *dev, unsigned int bytes, bool xmit_more)
{
	(void)dev; (void)bytes;
	return !xmit_more;
}

#include <ldhost/phy.h>

#endif /* LDHOST_NETX_H */
