/* SPDX-License-Identifier: GPL-2.0-only
 * Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
 *
 * linux-compat: phylib of our own (13.12) - what r8169, tg3 and the Realtek
 * PHY driver (drivers/net/phy/realtek.c, built unchanged) expect of
 * <linux/phy.h> and <linux/mdio.h>: struct phy_device, phy_driver, mii_bus;
 * the MDIO bus scan; the generic clause 22 functions (genphy_*); paged and
 * MMD access; connect/attach; a state machine polled once a second (and at
 * once on phy_mac_interrupt); the ethtool glue. Written anew from the
 * documented interface (names, signatures, register numbers are facts); the
 * bodies are ours and keep only what a host with one card needs. Code is in
 * compat/src/phy.c.
 *
 * Not here: SFP, LEDs of PHYs (the triggers do nothing), cable test, PHY
 * timestamping, PLCA, clause 45 autonegotiation beyond the few helpers the
 * Realtek driver names (they answer -EOPNOTSUPP), the device model of
 * Linux (a PHY is matched to its driver by id when the bus is scanned).
 */
#ifndef LDHOST_PHY_H
#define LDHOST_PHY_H

#include <ldhost/types.h>
#include <ldhost/time.h>
#include <ldhost/device.h>
#include <ldhost/net.h>
#include <ldhost/ethtool.h>

#define PHY_MAX_ADDR 32
#define MII_BUS_ID_SIZE 61
#define PHY_ID_FMT "%s:%02x"
#define PHY_POLL -1
#define PHY_MAC_INTERRUPT -2
#define PHY_IGNORE_INTERRUPT PHY_MAC_INTERRUPT
#define PHY_INTERRUPT_DISABLED false
#define PHY_INTERRUPT_ENABLED true
#define PHY_IS_INTERNAL 0x00000001
#define PHY_RST_AFTER_CLK_EN 0x00000002
#define PHY_POLL_CABLE_TEST 0x00000004
#define PHY_ALWAYS_CALL_SUSPEND 0x00000008
#define MDIO_DEVICE_FLAG_PHY 1
#define PHY_ID_MATCH_EXACT(id) .phy_id = (id), .phy_id_mask = GENMASK(31, 0)
#define PHY_ID_MATCH_MODEL(id) .phy_id = (id), .phy_id_mask = GENMASK(31, 4)
#define PHY_ID_MATCH_VENDOR(id) .phy_id = (id), .phy_id_mask = GENMASK(31, 10)
#define PHY_ANY_ID "MATCH ANY PHY"
#define PHY_ANY_UID 0xffffffff
#define PHY_STATE_TIME HZ
#define PHY_INIT_TIMEOUT 100000
#define PHY_FORCE_TIMEOUT 10

typedef enum {
	PHY_INTERFACE_MODE_NA, PHY_INTERFACE_MODE_INTERNAL, PHY_INTERFACE_MODE_MII, PHY_INTERFACE_MODE_GMII,
	PHY_INTERFACE_MODE_SGMII, PHY_INTERFACE_MODE_TBI, PHY_INTERFACE_MODE_REVMII, PHY_INTERFACE_MODE_RMII,
	PHY_INTERFACE_MODE_REVRMII, PHY_INTERFACE_MODE_RGMII, PHY_INTERFACE_MODE_RGMII_ID,
	PHY_INTERFACE_MODE_RGMII_RXID, PHY_INTERFACE_MODE_RGMII_TXID, PHY_INTERFACE_MODE_RTBI, PHY_INTERFACE_MODE_SMII,
	PHY_INTERFACE_MODE_XGMII, PHY_INTERFACE_MODE_XLGMII, PHY_INTERFACE_MODE_MOCA, PHY_INTERFACE_MODE_PSGMII,
	PHY_INTERFACE_MODE_QSGMII, PHY_INTERFACE_MODE_TRGMII, PHY_INTERFACE_MODE_100BASEX,
	PHY_INTERFACE_MODE_1000BASEX, PHY_INTERFACE_MODE_2500BASEX, PHY_INTERFACE_MODE_5GBASER,
	PHY_INTERFACE_MODE_RXAUI, PHY_INTERFACE_MODE_XAUI, PHY_INTERFACE_MODE_10GBASER, PHY_INTERFACE_MODE_25GBASER,
	PHY_INTERFACE_MODE_USXGMII, PHY_INTERFACE_MODE_10GKR, PHY_INTERFACE_MODE_QUSGMII,
	PHY_INTERFACE_MODE_1000BASEKX, PHY_INTERFACE_MODE_10G_QXGMII, PHY_INTERFACE_MODE_MAX,
} phy_interface_t;
#define DECLARE_PHY_INTERFACE_MASK(name) DECLARE_BITMAP(name, PHY_INTERFACE_MODE_MAX)
#define phy_interface_zero(intf) bitmap_zero(intf, PHY_INTERFACE_MODE_MAX)
#define phy_interface_empty(intf) bitmap_empty(intf, PHY_INTERFACE_MODE_MAX)
#define phy_interface_set_rgmii(intf) do { __set_bit(PHY_INTERFACE_MODE_RGMII, intf); __set_bit(PHY_INTERFACE_MODE_RGMII_ID, intf); \
	__set_bit(PHY_INTERFACE_MODE_RGMII_RXID, intf); __set_bit(PHY_INTERFACE_MODE_RGMII_TXID, intf); } while (0)
static inline bool phy_interface_mode_is_rgmii(phy_interface_t mode)
{ return mode >= PHY_INTERFACE_MODE_RGMII && mode <= PHY_INTERFACE_MODE_RGMII_TXID; }
#define phy_interface_is_rgmii(phydev) phy_interface_mode_is_rgmii((phydev)->interface)
const char *phy_modes(phy_interface_t interface);

enum { RATE_MATCH_NONE, RATE_MATCH_PAUSE, RATE_MATCH_CRS, RATE_MATCH_OPEN_LOOP };
#ifndef MASTER_SLAVE_STATE_UNKNOWN
#define MASTER_SLAVE_STATE_UNSUPPORTED 0
#define MASTER_SLAVE_STATE_UNKNOWN 1
#define MASTER_SLAVE_STATE_MASTER 2
#define MASTER_SLAVE_STATE_SLAVE 3
#define MASTER_SLAVE_STATE_ERR 4
#endif
#ifndef MASTER_SLAVE_CFG_MASTER_PREFERRED
#define MASTER_SLAVE_CFG_MASTER_PREFERRED 2
#define MASTER_SLAVE_CFG_SLAVE_PREFERRED 3
#define MASTER_SLAVE_CFG_MASTER_FORCE 4
#define MASTER_SLAVE_CFG_SLAVE_FORCE 5
#endif

enum phy_state { PHY_DOWN = 0, PHY_READY, PHY_HALTED, PHY_ERROR, PHY_UP, PHY_RUNNING, PHY_NOLINK, PHY_CABLETEST };

struct mii_bus;
struct phy_device;

struct mdio_device {
	struct device dev;
	struct mii_bus *bus;
	char modalias[32];
	int (*bus_match)(struct device *dev, const struct device_driver *drv);
	void (*device_free)(struct mdio_device *mdiodev);
	void (*device_remove)(struct mdio_device *mdiodev);
	int addr;
	int flags;
	int reset_assert_delay;
	int reset_deassert_delay;
};
struct mdio_driver_common { struct device_driver driver; int flags; };

struct mii_bus {
	struct module *owner;
	const char *name;
	char id[MII_BUS_ID_SIZE];
	void *priv;
	int (*read)(struct mii_bus *bus, int addr, int regnum);
	int (*write)(struct mii_bus *bus, int addr, int regnum, u16 val);
	int (*read_c45)(struct mii_bus *bus, int addr, int devnum, int regnum);
	int (*write_c45)(struct mii_bus *bus, int addr, int devnum, int regnum, u16 val);
	int (*reset)(struct mii_bus *bus);
	struct mutex mdio_lock;
	struct device *parent;
	enum { MDIOBUS_ALLOCATED = 1, MDIOBUS_REGISTERED, MDIOBUS_UNREGISTERED, MDIOBUS_RELEASED } state;
	struct device dev;
	struct mdio_device *mdio_map[PHY_MAX_ADDR];
	u32 phy_mask;
	u32 phy_ignore_ta_mask;
	int irq[PHY_MAX_ADDR];
	int reset_delay_us;
	int reset_post_delay_us;
	struct gpio_desc *reset_gpiod;
	struct mutex shared_lock;
};

struct phy_c45_device_ids { u32 devices_in_package; u32 mmds_present; u32 device_ids[32]; };

/* enum led_brightness: kmore.h (13.12, Wi-Fi part). */
struct ethtool_phy_stats;
struct mdio_device_id { u32 phy_id; u32 phy_id_mask; };
/* The netdev LED trigger's modes (PHY LEDs under hardware control). */
enum led_trigger_netdev_modes {
	TRIGGER_NETDEV_LINK = 0, TRIGGER_NETDEV_LINK_10, TRIGGER_NETDEV_LINK_100, TRIGGER_NETDEV_LINK_1000,
	TRIGGER_NETDEV_LINK_2500, TRIGGER_NETDEV_LINK_5000, TRIGGER_NETDEV_LINK_10000, TRIGGER_NETDEV_HALF_DUPLEX,
	TRIGGER_NETDEV_FULL_DUPLEX, TRIGGER_NETDEV_TX, TRIGGER_NETDEV_RX, TRIGGER_NETDEV_TX_ERR, TRIGGER_NETDEV_RX_ERR,
	__TRIGGER_NETDEV_MAX,
};
struct device_link;
struct gpio_desc;
struct pse_control;
#define linkmode_change_bit_ldh(nr, addr) __change_bit(nr, addr)

struct phy_tdr_config { u32 first; u32 last; u32 step; s8 pair; };
struct phy_plca_cfg;
struct phy_plca_status;
struct mii_timestamper;
struct phylink;
struct sfp_bus;
struct phy_led;
struct phy_package_shared;

struct phy_device {
	struct mdio_device mdio;
	const struct phy_driver *drv;
	struct device_link *devlink;
	u32 phyindex;
	u32 phy_id;
	struct phy_c45_device_ids c45_ids;
	unsigned is_c45:1;
	unsigned is_internal:1;
	unsigned is_pseudo_fixed_link:1;
	unsigned is_gigabit_capable:1;
	unsigned has_fixed_link:1;
	unsigned suspended:1;
	unsigned suspended_by_mdio_bus:1;
	unsigned sysfs_links:1;
	unsigned loopback_enabled:1;
	unsigned downshifted_rate:1;
	unsigned is_on_sfp_module:1;
	unsigned mac_managed_pm:1;
	unsigned wol_enabled:1;
	unsigned autoneg:1;
	unsigned link:1;
	unsigned autoneg_complete:1;
	unsigned interrupts:1;
	unsigned irq_suspended:1;
	unsigned irq_rerun:1;
	unsigned default_timestamp:1;
	int rate_matching;
	enum phy_state state;
	u32 dev_flags;
	phy_interface_t interface;
	DECLARE_PHY_INTERFACE_MASK(possible_interfaces);
	int speed;
	int duplex;
	int port;
	int pause;
	int asym_pause;
	u8 master_slave_get;
	u8 master_slave_set;
	u8 master_slave_state;
	__ETHTOOL_DECLARE_LINK_MODE_MASK(supported);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(advertising);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(lp_advertising);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(adv_old);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(supported_eee);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(advertising_eee);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(eee_broken_modes);
	bool enable_tx_lpi;
	bool eee_enabled;
	u32 eee_cfg_tx_lpi_timer;
	DECLARE_PHY_INTERFACE_MASK(host_interfaces);
	u32 mdix;
	u32 mdix_ctrl;
	int pma_extable;
	unsigned int link_down_events;
	int irq;
	void *priv;
	struct phy_package_shared *shared;
	struct sk_buff *skb;
	void *ehdr;
	struct nlattr *nest;
	struct delayed_work state_queue;
	struct mutex lock;
	bool sfp_bus_attached;
	struct sfp_bus *sfp_bus;
	struct phylink *phylink;
	struct net_device *attached_dev;
	struct mii_timestamper *mii_ts;
	struct pse_control *psec;
	u8 mdix_val;
	struct list_head leds;
	void (*phy_link_change)(struct phy_device *phydev, bool up);
	void (*adjust_link)(struct net_device *dev);
	/* The host's own: the list of every PHY found (phy_connect by name). */
	struct list_head ldh_all;
	char ldh_name[MII_BUS_ID_SIZE + 4];
};
#define to_phy_device(d) container_of(to_mdio_device(d), struct phy_device, mdio)
#define to_mdio_device(d) container_of(d, struct mdio_device, dev)

struct phy_driver {
	struct mdio_driver_common mdiodrv;
	u32 phy_id;
	char *name;
	u32 phy_id_mask;
	const unsigned long *const features;
	u32 flags;
	const void *driver_data;
	int (*soft_reset)(struct phy_device *phydev);
	int (*config_init)(struct phy_device *phydev);
	int (*probe)(struct phy_device *phydev);
	int (*get_features)(struct phy_device *phydev);
	int (*get_rate_matching)(struct phy_device *phydev, phy_interface_t iface);
	int (*suspend)(struct phy_device *phydev);
	int (*resume)(struct phy_device *phydev);
	int (*config_aneg)(struct phy_device *phydev);
	int (*aneg_done)(struct phy_device *phydev);
	int (*read_status)(struct phy_device *phydev);
	int (*config_intr)(struct phy_device *phydev);
	irqreturn_t (*handle_interrupt)(struct phy_device *phydev);
	void (*remove)(struct phy_device *phydev);
	int (*match_phy_device)(struct phy_device *phydev);
	int (*set_wol)(struct phy_device *dev, struct ethtool_wolinfo *wol);
	void (*get_wol)(struct phy_device *dev, struct ethtool_wolinfo *wol);
	void (*link_change_notify)(struct phy_device *dev);
	int (*read_mmd)(struct phy_device *dev, int devnum, u16 regnum);
	int (*write_mmd)(struct phy_device *dev, int devnum, u16 regnum, u16 val);
	int (*read_page)(struct phy_device *dev);
	int (*write_page)(struct phy_device *dev, int page);
	int (*module_info)(struct phy_device *dev, struct ethtool_modinfo *modinfo);
	int (*module_eeprom)(struct phy_device *dev, struct ethtool_eeprom *ee, u8 *data);
	int (*cable_test_start)(struct phy_device *dev);
	int (*cable_test_tdr_start)(struct phy_device *dev, const struct phy_tdr_config *config);
	int (*cable_test_get_status)(struct phy_device *dev, bool *finished);
	void (*get_phy_stats)(struct phy_device *dev, struct ethtool_eth_phy_stats *phy_stats, struct ethtool_phy_stats *phydev_stats);
	void (*get_link_stats)(struct phy_device *dev, struct ethtool_link_ext_stats *link_stats);
	int (*update_stats)(struct phy_device *dev);
	int (*get_sset_count)(struct phy_device *dev);
	void (*get_strings)(struct phy_device *dev, u8 *data);
	void (*get_stats)(struct phy_device *dev, struct ethtool_stats *stats, u64 *data);
	int (*get_tunable)(struct phy_device *dev, struct ethtool_tunable *tuna, void *data);
	int (*set_tunable)(struct phy_device *dev, struct ethtool_tunable *tuna, const void *data);
	int (*set_loopback)(struct phy_device *dev, bool enable);
	int (*get_sqi)(struct phy_device *dev);
	int (*get_sqi_max)(struct phy_device *dev);
	int (*get_plca_cfg)(struct phy_device *dev, struct phy_plca_cfg *plca_cfg);
	int (*set_plca_cfg)(struct phy_device *dev, const struct phy_plca_cfg *plca_cfg, struct netlink_ext_ack *extack);
	int (*get_plca_status)(struct phy_device *dev, struct phy_plca_status *plca_st);
	int (*led_brightness_set)(struct phy_device *dev, u8 index, enum led_brightness value);
	int (*led_blink_set)(struct phy_device *dev, u8 index, unsigned long *delay_on, unsigned long *delay_off);
	int (*led_hw_is_supported)(struct phy_device *dev, u8 index, unsigned long rules);
	int (*led_hw_control_set)(struct phy_device *dev, u8 index, unsigned long rules);
	int (*led_hw_control_get)(struct phy_device *dev, u8 index, unsigned long *rules);
	int (*led_polarity_set)(struct phy_device *dev, int index, unsigned long modes);
	/* The host's own: the list of registered PHY drivers. */
	struct list_head ldh_list;
};
#define to_phy_driver(d) container_of(d, struct phy_driver, mdiodrv.driver)

/* Feature sets (filled once, phy.c). */
extern __ETHTOOL_DECLARE_LINK_MODE_MASK(phy_basic_features);
extern __ETHTOOL_DECLARE_LINK_MODE_MASK(phy_basic_t1_features);
extern __ETHTOOL_DECLARE_LINK_MODE_MASK(phy_gbit_features);
extern __ETHTOOL_DECLARE_LINK_MODE_MASK(phy_10gbit_features);
#define PHY_BASIC_FEATURES ((unsigned long *)&phy_basic_features)
#define PHY_BASIC_T1_FEATURES ((unsigned long *)&phy_basic_t1_features)
#define PHY_GBIT_FEATURES ((unsigned long *)&phy_gbit_features)
#define PHY_10GBIT_FEATURES ((unsigned long *)&phy_10gbit_features)

/* The bus. */
struct mii_bus *mdiobus_alloc_size(size_t size);
#define mdiobus_alloc() mdiobus_alloc_size(0)
#define devm_mdiobus_alloc(dev) mdiobus_alloc_size(0)
#define devm_mdiobus_alloc_size(dev, size) mdiobus_alloc_size(size)
int mdiobus_register(struct mii_bus *bus);
#define __mdiobus_register(bus, owner) mdiobus_register(bus)
#define devm_mdiobus_register(dev, bus) mdiobus_register(bus)
#define of_mdiobus_register(bus, np) mdiobus_register(bus)
#define devm_of_mdiobus_register(dev, bus, np) mdiobus_register(bus)
void mdiobus_unregister(struct mii_bus *bus);
void mdiobus_free(struct mii_bus *bus);
struct phy_device *mdiobus_get_phy(struct mii_bus *bus, int addr);
int mdiobus_read(struct mii_bus *bus, int addr, u32 regnum);
int mdiobus_write(struct mii_bus *bus, int addr, u32 regnum, u16 val);
#define __mdiobus_read mdiobus_read
#define __mdiobus_write mdiobus_write
#define mdiobus_read_nested mdiobus_read
#define mdiobus_write_nested mdiobus_write
int mdiobus_c45_read(struct mii_bus *bus, int addr, int devad, u32 regnum);
int mdiobus_c45_write(struct mii_bus *bus, int addr, int devad, u32 regnum, u16 val);
int mdiobus_modify(struct mii_bus *bus, int addr, u32 regnum, u16 mask, u16 set);
static inline bool mdiobus_is_registered_device(struct mii_bus *bus, int addr) { return bus->mdio_map[addr] != NULL; }
struct phy_device *get_phy_device(struct mii_bus *bus, int addr, bool is_c45);
int phy_device_register(struct phy_device *phy);
void phy_device_remove(struct phy_device *phydev);
void phy_device_free(struct phy_device *phydev);

/* Register access. */
#define phy_read(phydev, regnum) mdiobus_read((phydev)->mdio.bus, (phydev)->mdio.addr, (regnum))
#define __phy_read(phydev, regnum) mdiobus_read((phydev)->mdio.bus, (phydev)->mdio.addr, (regnum))
#define phy_write(phydev, regnum, val) mdiobus_write((phydev)->mdio.bus, (phydev)->mdio.addr, (regnum), (val))
#define __phy_write(phydev, regnum, val) mdiobus_write((phydev)->mdio.bus, (phydev)->mdio.addr, (regnum), (val))
int phy_modify_changed(struct phy_device *phydev, u32 regnum, u16 mask, u16 set);
#define __phy_modify_changed phy_modify_changed
int phy_modify(struct phy_device *phydev, u32 regnum, u16 mask, u16 set);
#define __phy_modify phy_modify
static inline int phy_set_bits(struct phy_device *phydev, u32 regnum, u16 val) { return phy_modify(phydev, regnum, 0, val); }
static inline int phy_clear_bits(struct phy_device *phydev, u32 regnum, u16 val) { return phy_modify(phydev, regnum, val, 0); }
#define __phy_set_bits phy_set_bits
#define __phy_clear_bits phy_clear_bits
int phy_read_mmd(struct phy_device *phydev, int devad, u32 regnum);
int phy_write_mmd(struct phy_device *phydev, int devad, u32 regnum, u16 val);
#define __phy_read_mmd phy_read_mmd
#define __phy_write_mmd phy_write_mmd
int phy_modify_mmd_changed(struct phy_device *phydev, int devad, u32 regnum, u16 mask, u16 set);
int phy_modify_mmd(struct phy_device *phydev, int devad, u32 regnum, u16 mask, u16 set);
#define __phy_modify_mmd phy_modify_mmd
#define __phy_modify_mmd_changed phy_modify_mmd_changed
static inline int phy_set_bits_mmd(struct phy_device *phydev, int devad, u32 regnum, u16 val) { return phy_modify_mmd(phydev, devad, regnum, 0, val); }
static inline int phy_clear_bits_mmd(struct phy_device *phydev, int devad, u32 regnum, u16 val) { return phy_modify_mmd(phydev, devad, regnum, val, 0); }
int phy_save_page(struct phy_device *phydev);
int phy_select_page(struct phy_device *phydev, int page);
int phy_restore_page(struct phy_device *phydev, int oldpage, int ret);
int phy_read_paged(struct phy_device *phydev, int page, u32 regnum);
int phy_write_paged(struct phy_device *phydev, int page, u32 regnum, u16 val);
int phy_modify_paged_changed(struct phy_device *phydev, int page, u32 regnum, u16 mask, u16 set);
int phy_modify_paged(struct phy_device *phydev, int page, u32 regnum, u16 mask, u16 set);
#define phy_lock_mdio_bus(phydev) do { (void)(phydev); } while (0)
#define phy_unlock_mdio_bus(phydev) do { (void)(phydev); } while (0)
#define phy_read_poll_timeout(phydev, regnum, val, cond, sleep_us, timeout_us, sleep_before_read) \
	({ int __ret, __val; \
	   __ret = read_poll_timeout(__val = phy_read, val, __val < 0 || (cond), sleep_us, timeout_us, sleep_before_read, phydev, regnum); \
	   if (__val < 0) __ret = __val; __ret; })
#define phy_read_mmd_poll_timeout(phydev, devaddr, regnum, val, cond, sleep_us, timeout_us, sleep_before_read) \
	({ int __ret, __val; \
	   __ret = read_poll_timeout(__val = phy_read_mmd, val, __val < 0 || (cond), sleep_us, timeout_us, sleep_before_read, phydev, devaddr, regnum); \
	   if (__val < 0) __ret = __val; __ret; })

/* Drivers of PHYs. */
int phy_driver_register(struct phy_driver *new_driver, struct module *owner);
int phy_drivers_register(struct phy_driver *new_driver, int n, struct module *owner);
void phy_driver_unregister(struct phy_driver *drv);
void phy_drivers_unregister(struct phy_driver *drv, int n);
#define phy_module_driver(__phy_drivers, __count) \
	static int __init phy_module_init(void) { return phy_drivers_register(__phy_drivers, __count, THIS_MODULE); } \
	module_init(phy_module_init); \
	static void __exit phy_module_exit(void) { phy_drivers_unregister(__phy_drivers, __count); } \
	module_exit(phy_module_exit)
#define module_phy_driver(__phy_drivers) phy_module_driver(__phy_drivers, ARRAY_SIZE(__phy_drivers))
#define phy_id_compare(id1, id2, mask) ((((id1) ^ (id2)) & (mask)) == 0)
#define phydev_id_compare(phydev, id) phy_id_compare((id), (phydev)->phy_id, (phydev)->drv->phy_id_mask)
#define phy_is_internal(phydev) ((phydev)->is_internal)
#define phy_polling_mode(phydev) ((phydev)->irq == PHY_POLL)
#define phy_interrupt_is_valid(phydev) ((phydev)->irq != PHY_POLL && (phydev)->irq != PHY_MAC_INTERRUPT)
#define phy_is_started(phydev) ((phydev)->state >= PHY_UP)
#define phy_is_pseudo_fixed_link(phydev) ((phydev)->is_pseudo_fixed_link)
#define phy_on_sfp(phydev) ((phydev)->is_on_sfp_module)
#define phy_driver_is_genphy(phydev) ((phydev)->drv && (phydev)->drv->phy_id == 0 && (phydev)->drv->phy_id_mask == 0)
#define phy_driver_is_genphy_10g(phydev) false
static inline const char *phydev_name(const struct phy_device *phydev) { return phydev->ldh_name; }
#define phydev_err(phydev, fmt, ...) pr_err("%s: " fmt, phydev_name(phydev), ##__VA_ARGS__)
#define phydev_warn(phydev, fmt, ...) pr_warn("%s: " fmt, phydev_name(phydev), ##__VA_ARGS__)
#define phydev_info(phydev, fmt, ...) pr_info("%s: " fmt, phydev_name(phydev), ##__VA_ARGS__)
#define phydev_dbg(phydev, fmt, ...) do { if (0) pr_info("%s: " fmt, phydev_name(phydev), ##__VA_ARGS__); } while (0)
#define phydev_err_probe(phydev, err, fmt, ...) ({ phydev_err(phydev, fmt, ##__VA_ARGS__); (err); })
#define phydev_info_once phydev_info
#define phydev_warn_once phydev_warn
static inline void *phydev_get_drvdata(struct phy_device *phydev) { return phydev->priv; }

/* Generic clause 22 driver. */
int genphy_soft_reset(struct phy_device *phydev);
int genphy_config_aneg(struct phy_device *phydev);
int __genphy_config_aneg(struct phy_device *phydev, bool changed);
int genphy_setup_forced(struct phy_device *phydev);
int genphy_restart_aneg(struct phy_device *phydev);
int genphy_check_and_restart_aneg(struct phy_device *phydev, bool restart);
int genphy_aneg_done(struct phy_device *phydev);
int genphy_update_link(struct phy_device *phydev);
int genphy_read_lpa(struct phy_device *phydev);
int genphy_read_status_fixed(struct phy_device *phydev);
int genphy_read_status(struct phy_device *phydev);
int genphy_read_master_slave(struct phy_device *phydev);
int genphy_read_abilities(struct phy_device *phydev);
int genphy_suspend(struct phy_device *phydev);
int genphy_resume(struct phy_device *phydev);
int genphy_loopback(struct phy_device *phydev, bool enable);
static inline int genphy_no_config_intr(struct phy_device *phydev) { (void)phydev; return 0; }
static inline int genphy_read_mmd_unsupported(struct phy_device *phdev, int devad, u16 regnum) { return -EOPNOTSUPP; }
static inline int genphy_write_mmd_unsupported(struct phy_device *phdev, int devnum, u16 regnum, u16 val) { return -EOPNOTSUPP; }
static inline int genphy_no_soft_reset(struct phy_device *phydev) { return 0; }
irqreturn_t genphy_handle_interrupt_no_ack(struct phy_device *phydev);
/* Clause 45 helpers the Realtek driver names: the internal PHYs of r8169 are
 * reached over clause 22, so these only answer. */
int genphy_c45_pma_read_abilities(struct phy_device *phydev);
int genphy_c45_read_status(struct phy_device *phydev);
int genphy_c45_an_config_aneg(struct phy_device *phydev);
int genphy_c45_check_and_restart_aneg(struct phy_device *phydev, bool restart);
int genphy_c45_pma_setup_forced(struct phy_device *phydev);
int genphy_c45_pma_suspend(struct phy_device *phydev);
int genphy_c45_pma_resume(struct phy_device *phydev);
int genphy_c45_read_lpa(struct phy_device *phydev);
int genphy_c45_config_aneg(struct phy_device *phydev);
static inline void mii_10gbt_stat_mod_linkmode_lpa_t(unsigned long *advertising, u32 lpa)
{
	linkmode_mod_bit(ETHTOOL_LINK_MODE_2500baseT_Full_BIT, advertising, lpa & MDIO_AN_10GBT_STAT_LP2_5G);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_5000baseT_Full_BIT, advertising, lpa & MDIO_AN_10GBT_STAT_LP5G);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10000baseT_Full_BIT, advertising, lpa & MDIO_AN_10GBT_STAT_LP10G);
}
static inline u32 linkmode_adv_to_mii_10gbt_adv_t(const unsigned long *advertising)
{
	u32 result = 0;

	if (linkmode_test_bit(ETHTOOL_LINK_MODE_2500baseT_Full_BIT, advertising))
		result |= MDIO_AN_10GBT_CTRL_ADV2_5G;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_5000baseT_Full_BIT, advertising))
		result |= MDIO_AN_10GBT_CTRL_ADV5G;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_10000baseT_Full_BIT, advertising))
		result |= MDIO_AN_10GBT_CTRL_ADV10G;
	return result;
}
static inline u32 linkmode_adv_to_mii_adv_t(const unsigned long *advertising)
{
	u32 result = 0;

	if (linkmode_test_bit(ETHTOOL_LINK_MODE_10baseT_Half_BIT, advertising))
		result |= ADVERTISE_10HALF;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_10baseT_Full_BIT, advertising))
		result |= ADVERTISE_10FULL;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_100baseT_Half_BIT, advertising))
		result |= ADVERTISE_100HALF;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_100baseT_Full_BIT, advertising))
		result |= ADVERTISE_100FULL;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_Pause_BIT, advertising))
		result |= ADVERTISE_PAUSE_CAP;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, advertising))
		result |= ADVERTISE_PAUSE_ASYM;
	return result;
}
static inline u32 linkmode_adv_to_mii_ctrl1000_t(const unsigned long *advertising)
{
	u32 result = 0;

	if (linkmode_test_bit(ETHTOOL_LINK_MODE_1000baseT_Half_BIT, advertising))
		result |= ADVERTISE_1000HALF;
	if (linkmode_test_bit(ETHTOOL_LINK_MODE_1000baseT_Full_BIT, advertising))
		result |= ADVERTISE_1000FULL;
	return result;
}
static inline void mii_adv_mod_linkmode_adv_t(unsigned long *advertising, u32 adv)
{
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10baseT_Half_BIT, advertising, adv & ADVERTISE_10HALF);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10baseT_Full_BIT, advertising, adv & ADVERTISE_10FULL);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_100baseT_Half_BIT, advertising, adv & ADVERTISE_100HALF);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_100baseT_Full_BIT, advertising, adv & ADVERTISE_100FULL);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_Pause_BIT, advertising, adv & ADVERTISE_PAUSE_CAP);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, advertising, adv & ADVERTISE_PAUSE_ASYM);
}
static inline void mii_ctrl1000_mod_linkmode_adv_t(unsigned long *advertising, u32 ctrl1000)
{
	linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseT_Half_BIT, advertising, ctrl1000 & ADVERTISE_1000HALF);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseT_Full_BIT, advertising, ctrl1000 & ADVERTISE_1000FULL);
}
#define linkmode_adv_to_lcl_adv_t(adv) linkmode_adv_to_mii_adv_t(adv)

/* Attaching to a MAC, starting, stopping. */
int phy_connect_direct(struct net_device *dev, struct phy_device *phydev, void (*handler)(struct net_device *), phy_interface_t interface);
struct phy_device *phy_connect(struct net_device *dev, const char *bus_id, void (*handler)(struct net_device *), phy_interface_t interface);
int phy_attach_direct(struct net_device *dev, struct phy_device *phydev, u32 flags, phy_interface_t interface);
void phy_disconnect(struct phy_device *phydev);
void phy_detach(struct phy_device *phydev);
int phy_init_hw(struct phy_device *phydev);
int phy_suspend(struct phy_device *phydev);
int phy_resume(struct phy_device *phydev);
#define __phy_resume phy_resume
void phy_start(struct phy_device *phydev);
void phy_stop(struct phy_device *phydev);
int phy_start_aneg(struct phy_device *phydev);
#define _phy_start_aneg phy_start_aneg
int phy_restart_aneg(struct phy_device *phydev);
int phy_aneg_done(struct phy_device *phydev);
void phy_mac_interrupt(struct phy_device *phydev);
void phy_trigger_machine(struct phy_device *phydev);
void phy_error(struct phy_device *phydev);
#define phy_queue_state_machine(phydev, jiffies) phy_trigger_machine(phydev)
void phy_print_status(struct phy_device *phydev);
void phy_attached_info(struct phy_device *phydev);
void phy_attached_print(struct phy_device *phydev, const char *fmt, ...);
int phy_speed_down(struct phy_device *phydev, bool sync);
int phy_speed_up(struct phy_device *phydev);
void phy_set_max_speed(struct phy_device *phydev, u32 max_speed);
void phy_remove_link_mode(struct phy_device *phydev, u32 link_mode);
void phy_advertise_supported(struct phy_device *phydev);
void phy_support_asym_pause(struct phy_device *phydev);
void phy_support_sym_pause(struct phy_device *phydev);
void phy_support_eee(struct phy_device *phydev);
void phy_disable_eee(struct phy_device *phydev);
void phy_set_sym_pause(struct phy_device *phydev, bool rx, bool tx, bool autoneg);
void phy_set_asym_pause(struct phy_device *phydev, bool rx, bool tx);
bool phy_validate_pause(struct phy_device *phydev, struct ethtool_pauseparam *pp);
void phy_get_pause(struct phy_device *phydev, bool *tx_pause, bool *rx_pause);
void phy_resolve_aneg_linkmode(struct phy_device *phydev);
void phy_resolve_aneg_pause(struct phy_device *phydev);
const char *phy_speed_to_str(int speed);
const char *phy_duplex_to_str(unsigned int duplex);
int phy_init_eee(struct phy_device *phydev, bool clk_stop_enable);
int phy_get_eee_err(struct phy_device *phydev);
#define phy_set_eee_broken(phydev, mode) linkmode_set_bit(mode, (phydev)->eee_broken_modes)

/* ethtool and ioctl through the PHY. */
int phy_ethtool_ksettings_get(struct phy_device *phydev, struct ethtool_link_ksettings *cmd);
int phy_ethtool_ksettings_set(struct phy_device *phydev, const struct ethtool_link_ksettings *cmd);
int phy_ethtool_get_link_ksettings(struct net_device *ndev, struct ethtool_link_ksettings *cmd);
int phy_ethtool_set_link_ksettings(struct net_device *ndev, const struct ethtool_link_ksettings *cmd);
int phy_ethtool_nway_reset(struct net_device *ndev);
int phy_ethtool_get_eee(struct phy_device *phydev, struct ethtool_keee *data);
int phy_ethtool_set_eee(struct phy_device *phydev, struct ethtool_keee *data);
int phy_ethtool_set_wol(struct phy_device *phydev, struct ethtool_wolinfo *wol);
void phy_ethtool_get_wol(struct phy_device *phydev, struct ethtool_wolinfo *wol);
int phy_mii_ioctl(struct phy_device *phydev, struct ifreq *ifr, int cmd);
int phy_do_ioctl(struct net_device *dev, struct ifreq *ifr, int cmd);
int phy_do_ioctl_running(struct net_device *dev, struct ifreq *ifr, int cmd);
#define phy_ethtool_get_strings(phydev, data) 0
#define phy_ethtool_get_sset_count(phydev) 0
#define phy_ethtool_get_stats(phydev, stats, data) 0

/* Realtek and Broadcom PHY ids the MAC drivers name. */
#define PHY_ID_RTL8201E 0x001cc815
#define PHY_ID_RTL8211C 0x001cc912
#define PHY_ID_BCM50610 0x0143bd60
#define PHY_ID_BCM50610M 0x0143bd70
#define PHY_ID_BCM5241 0x0143bc30
#define PHY_ID_BCMAC131 0x0143bc70
#define PHY_ID_BCM5481 0x0143bca0
#define PHY_ID_BCM5395 0x0143bcf0
#define PHY_ID_BCM53125 0x03625f20
#define PHY_ID_BCM5461 0x002060c0
#define PHY_ID_BCM5464 0x002060b0
#define PHY_ID_BCM5482 0x0143bcb0
#define PHY_ID_BCM5411 0x00206070
#define PHY_ID_BCM5421 0x002060e0
#define PHY_ID_BCM5462 0x002060d0
#define PHY_ID_BCM5466 0x0143bd70
#define PHY_ID_BCM57780 0x03625d90
#define PHY_BCM_OUI_MASK 0xfffffc00
#define PHY_BCM_OUI_1 0x00206000
#define PHY_BCM_OUI_2 0x0143bc00
#define PHY_BCM_OUI_3 0x03625c00
#define PHY_BCM_OUI_4 0x600d8400
#define PHY_BCM_OUI_5 0x03625e00
#define PHY_BCM_OUI_6 0xae025000
#define PHY_BRCM_AUTO_PWRDWN_ENABLE 0x00000001
#define PHY_BRCM_RX_REFCLK_UNUSED 0x00000002
#define PHY_BRCM_CLEAR_RGMII_MODE 0x00000004
#define PHY_BRCM_DIS_TXCRXC_NOENRGY 0x00000008
#define PHY_BRCM_EN_MASTER_MODE 0x00000010
#define PHY_BRCM_IDDQ_SUSPEND 0x00000020

/* Clocks: none to manage in the host (the drivers' optional clocks are
 * absent). */
struct clk;
#define devm_clk_get_optional_enabled(dev, id) ((struct clk *)NULL)
#define devm_clk_get_optional(dev, id) ((struct clk *)NULL)
#define devm_clk_get(dev, id) ((struct clk *)ERR_PTR(-ENOENT))
#define clk_prepare_enable(clk) 0
#define clk_disable_unprepare(clk) do { (void)(clk); } while (0)
#define clk_get_rate(clk) 0UL

#endif /* LDHOST_PHY_H */
