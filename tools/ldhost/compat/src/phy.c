// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: phylib of our own (13.12, see include/ldhost/phy.h). Clause
// 22 registers by IEEE 802.3 (BMCR, BMSR, ADVERTISE, LPA, CTRL1000,
// STAT1000, ESTATUS; MMD through registers 13/14); the state machine is a
// delayed work item of the layer, polled once a second.

#include <ldhost/linux.h>

__ETHTOOL_DECLARE_LINK_MODE_MASK(phy_basic_features);
__ETHTOOL_DECLARE_LINK_MODE_MASK(phy_basic_t1_features);
__ETHTOOL_DECLARE_LINK_MODE_MASK(phy_gbit_features);
__ETHTOOL_DECLARE_LINK_MODE_MASK(phy_10gbit_features);

static LIST_HEAD(phy_drivers);
static LIST_HEAD(phy_devices);

static void init_features(void)
{
	static bool done;

	if (done)
		return;
	done = true;
	__set_bit(ETHTOOL_LINK_MODE_Autoneg_BIT, phy_basic_features);
	__set_bit(ETHTOOL_LINK_MODE_TP_BIT, phy_basic_features);
	__set_bit(ETHTOOL_LINK_MODE_MII_BIT, phy_basic_features);
	__set_bit(ETHTOOL_LINK_MODE_10baseT_Half_BIT, phy_basic_features);
	__set_bit(ETHTOOL_LINK_MODE_10baseT_Full_BIT, phy_basic_features);
	__set_bit(ETHTOOL_LINK_MODE_100baseT_Half_BIT, phy_basic_features);
	__set_bit(ETHTOOL_LINK_MODE_100baseT_Full_BIT, phy_basic_features);
	__set_bit(ETHTOOL_LINK_MODE_TP_BIT, phy_basic_t1_features);
	__set_bit(ETHTOOL_LINK_MODE_100baseT1_Full_BIT, phy_basic_t1_features);
	linkmode_copy(phy_gbit_features, phy_basic_features);
	__set_bit(ETHTOOL_LINK_MODE_1000baseT_Half_BIT, phy_gbit_features);
	__set_bit(ETHTOOL_LINK_MODE_1000baseT_Full_BIT, phy_gbit_features);
	linkmode_copy(phy_10gbit_features, phy_gbit_features);
	__set_bit(ETHTOOL_LINK_MODE_10000baseT_Full_BIT, phy_10gbit_features);
}

const char *phy_modes(phy_interface_t interface)
{
	switch (interface) {
	case PHY_INTERFACE_MODE_INTERNAL: return "internal";
	case PHY_INTERFACE_MODE_MII: return "mii";
	case PHY_INTERFACE_MODE_GMII: return "gmii";
	case PHY_INTERFACE_MODE_SGMII: return "sgmii";
	case PHY_INTERFACE_MODE_RGMII: return "rgmii";
	case PHY_INTERFACE_MODE_RGMII_ID: return "rgmii-id";
	case PHY_INTERFACE_MODE_RGMII_RXID: return "rgmii-rxid";
	case PHY_INTERFACE_MODE_RGMII_TXID: return "rgmii-txid";
	case PHY_INTERFACE_MODE_2500BASEX: return "2500base-x";
	case PHY_INTERFACE_MODE_1000BASEX: return "1000base-x";
	default: return "unknown";
	}
}

const char *phy_speed_to_str(int speed)
{
	switch (speed) {
	case SPEED_10: return "10Mbps";
	case SPEED_100: return "100Mbps";
	case SPEED_1000: return "1Gbps";
	case SPEED_2500: return "2.5Gbps";
	case SPEED_5000: return "5Gbps";
	case SPEED_10000: return "10Gbps";
	case SPEED_UNKNOWN: return "Unknown";
	default: return "Unsupported (update phy-core.c)";
	}
}

const char *phy_duplex_to_str(unsigned int duplex)
{
	if (duplex == DUPLEX_HALF)
		return "Half";
	if (duplex == DUPLEX_FULL)
		return "Full";
	return duplex == DUPLEX_UNKNOWN ? "Unknown" : "Unsupported (update phy-core.c)";
}

/* ---- The bus ------------------------------------------------------------------ */

struct mii_bus *mdiobus_alloc_size(size_t size)
{
	struct mii_bus *bus = kzalloc(sizeof(*bus) + size, GFP_KERNEL);
	int i;

	if (!bus)
		return NULL;
	if (size)
		bus->priv = (void *)(bus + 1);
	for (i = 0; i < PHY_MAX_ADDR; i++)
		bus->irq[i] = PHY_POLL;
	bus->state = MDIOBUS_ALLOCATED;
	INIT_LIST_HEAD(&bus->dev.ldh_devres);
	return bus;
}

int mdiobus_read(struct mii_bus *bus, int addr, u32 regnum)
{
	if (!bus || !bus->read)
		return -EOPNOTSUPP;
	return bus->read(bus, addr, (int)regnum);
}

int mdiobus_write(struct mii_bus *bus, int addr, u32 regnum, u16 val)
{
	if (!bus || !bus->write)
		return -EOPNOTSUPP;
	return bus->write(bus, addr, (int)regnum, val);
}

int mdiobus_c45_read(struct mii_bus *bus, int addr, int devad, u32 regnum)
{
	if (!bus || !bus->read_c45)
		return -EOPNOTSUPP;
	return bus->read_c45(bus, addr, devad, (int)regnum);
}

int mdiobus_c45_write(struct mii_bus *bus, int addr, int devad, u32 regnum, u16 val)
{
	if (!bus || !bus->write_c45)
		return -EOPNOTSUPP;
	return bus->write_c45(bus, addr, devad, (int)regnum, val);
}

int mdiobus_modify(struct mii_bus *bus, int addr, u32 regnum, u16 mask, u16 set)
{
	int old = mdiobus_read(bus, addr, regnum), val;

	if (old < 0)
		return old;
	val = (old & ~mask) | set;
	return val == old ? 0 : mdiobus_write(bus, addr, regnum, (u16)val);
}

static const struct phy_driver *match_driver(struct phy_device *phydev)
{
	struct phy_driver *drv;

	list_for_each_entry(drv, &phy_drivers, ldh_list) {
		if (drv->match_phy_device) {
			if (drv->match_phy_device(phydev) > 0)
				return drv;
		} else if (drv->phy_id_mask && phy_id_compare(phydev->phy_id, drv->phy_id, drv->phy_id_mask)) {
			return drv;
		}
	}
	return NULL;
}

/* What Linux's phy_probe does for a matched driver: its probe, the features,
 * the advertisement. */
static int probe_phy(struct phy_device *phydev)
{
	const struct phy_driver *drv = phydev->drv;
	int err = 0;

	if (drv->probe) {
		err = drv->probe(phydev);
		if (err)
			return err;
	}
	if (drv->features)
		linkmode_copy(phydev->supported, drv->features);
	else if (drv->get_features)
		err = drv->get_features(phydev);
	else if (phydev->is_c45)
		err = genphy_c45_pma_read_abilities(phydev);
	else
		err = genphy_read_abilities(phydev);
	if (err)
		return err;
	if (!linkmode_test_bit(ETHTOOL_LINK_MODE_Autoneg_BIT, phydev->supported))
		phydev->autoneg = 0;
	phydev->is_gigabit_capable = linkmode_test_bit(ETHTOOL_LINK_MODE_1000baseT_Half_BIT, phydev->supported) ||
				     linkmode_test_bit(ETHTOOL_LINK_MODE_1000baseT_Full_BIT, phydev->supported);
	linkmode_copy(phydev->advertising, phydev->supported);
	phydev->state = PHY_READY;
	return 0;
}

struct phy_device *get_phy_device(struct mii_bus *bus, int addr, bool is_c45)
{
	struct phy_device *phydev;
	int id1, id2;

	init_features();
	id1 = mdiobus_read(bus, addr, MII_PHYSID1);
	id2 = mdiobus_read(bus, addr, MII_PHYSID2);
	if (id1 < 0 || id2 < 0)
		return ERR_PTR(-EIO);
	if ((id1 == 0xffff && id2 == 0xffff) || (id1 == 0 && id2 == 0))
		return ERR_PTR(-ENODEV);
	phydev = kzalloc(sizeof(*phydev), GFP_KERNEL);
	if (!phydev)
		return ERR_PTR(-ENOMEM);
	phydev->mdio.bus = bus;
	phydev->mdio.addr = addr;
	phydev->mdio.flags = MDIO_DEVICE_FLAG_PHY;
	phydev->mdio.dev.parent = bus->parent;
	INIT_LIST_HEAD(&phydev->mdio.dev.ldh_devres);
	phydev->phy_id = ((u32)id1 << 16) | (u32)id2;
	phydev->is_c45 = is_c45;
	phydev->speed = SPEED_UNKNOWN;
	phydev->duplex = DUPLEX_UNKNOWN;
	phydev->autoneg = AUTONEG_ENABLE;
	phydev->port = PORT_TP;
	phydev->pause = 0;
	phydev->asym_pause = 0;
	phydev->interface = PHY_INTERFACE_MODE_GMII;
	phydev->irq = bus->irq[addr];
	phydev->state = PHY_DOWN;
	phydev->master_slave_get = MASTER_SLAVE_CFG_UNSUPPORTED;
	phydev->master_slave_set = MASTER_SLAVE_CFG_UNSUPPORTED;
	phydev->master_slave_state = MASTER_SLAVE_STATE_UNSUPPORTED;
	mutex_init(&phydev->lock);
	snprintf(phydev->ldh_name, sizeof(phydev->ldh_name), PHY_ID_FMT, bus->id, addr);
	return phydev;
}

int phy_device_register(struct phy_device *phydev)
{
	struct mii_bus *bus = phydev->mdio.bus;

	bus->mdio_map[phydev->mdio.addr] = &phydev->mdio;
	list_add_tail(&phydev->ldh_all, &phy_devices);
	phydev->drv = match_driver(phydev);
	if (phydev->drv) {
		int err = probe_phy(phydev);
		if (err) {
			phydev_warn(phydev, "probe of PHY driver %s failed (%d)\n", phydev->drv->name, err);
			phydev->drv = NULL;
		}
	}
	pr_info("%s: PHY id 0x%08x, driver %s\n", phydev_name(phydev), phydev->phy_id,
		phydev->drv ? phydev->drv->name : "none (generic at attach)");
	return 0;
}

void phy_device_remove(struct phy_device *phydev)
{
	if (phydev->drv && phydev->drv->remove)
		phydev->drv->remove(phydev);
	phydev->mdio.bus->mdio_map[phydev->mdio.addr] = NULL;
	list_del(&phydev->ldh_all);
}

void phy_device_free(struct phy_device *phydev)
{
	kfree(phydev);
}

int mdiobus_register(struct mii_bus *bus)
{
	int addr;

	init_features();
	if (bus->reset)
		bus->reset(bus);
	for (addr = 0; addr < PHY_MAX_ADDR; addr++) {
		struct phy_device *phydev;

		if (bus->phy_mask & BIT(addr))
			continue;
		phydev = get_phy_device(bus, addr, false);
		if (IS_ERR(phydev))
			continue;
		phy_device_register(phydev);
	}
	bus->state = MDIOBUS_REGISTERED;
	return 0;
}

void mdiobus_unregister(struct mii_bus *bus)
{
	int addr;

	for (addr = 0; addr < PHY_MAX_ADDR; addr++) {
		struct mdio_device *mdio = bus->mdio_map[addr];
		if (mdio) {
			struct phy_device *phydev = container_of(mdio, struct phy_device, mdio);
			phy_device_remove(phydev);
			phy_device_free(phydev);
		}
	}
	bus->state = MDIOBUS_UNREGISTERED;
}

void mdiobus_free(struct mii_bus *bus)
{
	kfree(bus);
}

struct phy_device *mdiobus_get_phy(struct mii_bus *bus, int addr)
{
	struct mdio_device *mdio;

	if (addr < 0 || addr >= PHY_MAX_ADDR)
		return NULL;
	mdio = bus->mdio_map[addr];
	return mdio && (mdio->flags & MDIO_DEVICE_FLAG_PHY) ? container_of(mdio, struct phy_device, mdio) : NULL;
}

/* ---- Registers ------------------------------------------------------------------ */

int phy_modify_changed(struct phy_device *phydev, u32 regnum, u16 mask, u16 set)
{
	int old = phy_read(phydev, regnum), val, err;

	if (old < 0)
		return old;
	val = (old & ~mask) | set;
	if (val == old)
		return 0;
	err = phy_write(phydev, regnum, (u16)val);
	return err < 0 ? err : 1;
}

int phy_modify(struct phy_device *phydev, u32 regnum, u16 mask, u16 set)
{
	int ret = phy_modify_changed(phydev, regnum, mask, set);

	return ret < 0 ? ret : 0;
}

int phy_read_mmd(struct phy_device *phydev, int devad, u32 regnum)
{
	if (regnum > (u16)~0 || devad > 32)
		return -EINVAL;
	if (phydev->drv && phydev->drv->read_mmd)
		return phydev->drv->read_mmd(phydev, devad, (u16)regnum);
	if (phydev->is_c45)
		return mdiobus_c45_read(phydev->mdio.bus, phydev->mdio.addr, devad, regnum);
	/* Clause 22 indirect access (IEEE 802.3 annex 22D). */
	phy_write(phydev, MII_MMD_CTRL, (u16)devad);
	phy_write(phydev, MII_MMD_DATA, (u16)regnum);
	phy_write(phydev, MII_MMD_CTRL, (u16)(devad | 0x4000));
	return phy_read(phydev, MII_MMD_DATA);
}

int phy_write_mmd(struct phy_device *phydev, int devad, u32 regnum, u16 val)
{
	if (regnum > (u16)~0 || devad > 32)
		return -EINVAL;
	if (phydev->drv && phydev->drv->write_mmd)
		return phydev->drv->write_mmd(phydev, devad, (u16)regnum, val);
	if (phydev->is_c45)
		return mdiobus_c45_write(phydev->mdio.bus, phydev->mdio.addr, devad, regnum, val);
	phy_write(phydev, MII_MMD_CTRL, (u16)devad);
	phy_write(phydev, MII_MMD_DATA, (u16)regnum);
	phy_write(phydev, MII_MMD_CTRL, (u16)(devad | 0x4000));
	return phy_write(phydev, MII_MMD_DATA, val);
}

int phy_modify_mmd_changed(struct phy_device *phydev, int devad, u32 regnum, u16 mask, u16 set)
{
	int old = phy_read_mmd(phydev, devad, regnum), val, err;

	if (old < 0)
		return old;
	val = (old & ~mask) | set;
	if (val == old)
		return 0;
	err = phy_write_mmd(phydev, devad, regnum, (u16)val);
	return err < 0 ? err : 1;
}

int phy_modify_mmd(struct phy_device *phydev, int devad, u32 regnum, u16 mask, u16 set)
{
	int ret = phy_modify_mmd_changed(phydev, devad, regnum, mask, set);

	return ret < 0 ? ret : 0;
}

int phy_save_page(struct phy_device *phydev)
{
	if (!phydev->drv || !phydev->drv->read_page)
		return -EOPNOTSUPP;
	return phydev->drv->read_page(phydev);
}

int phy_select_page(struct phy_device *phydev, int page)
{
	int ret, oldpage = phy_save_page(phydev);

	if (oldpage < 0)
		return oldpage;
	if (oldpage != page) {
		ret = phydev->drv->write_page(phydev, page);
		if (ret < 0)
			return ret;
	}
	return oldpage;
}

int phy_restore_page(struct phy_device *phydev, int oldpage, int ret)
{
	int r;

	if (oldpage >= 0) {
		r = phydev->drv->write_page(phydev, oldpage);
		if (ret >= 0 && r < 0)
			ret = r;
	} else {
		ret = oldpage;
	}
	return ret;
}

int phy_read_paged(struct phy_device *phydev, int page, u32 regnum)
{
	int ret = 0, oldpage = phy_select_page(phydev, page);

	if (oldpage >= 0)
		ret = phy_read(phydev, regnum);
	return phy_restore_page(phydev, oldpage, ret);
}

int phy_write_paged(struct phy_device *phydev, int page, u32 regnum, u16 val)
{
	int ret = 0, oldpage = phy_select_page(phydev, page);

	if (oldpage >= 0)
		ret = phy_write(phydev, regnum, val);
	return phy_restore_page(phydev, oldpage, ret);
}

int phy_modify_paged_changed(struct phy_device *phydev, int page, u32 regnum, u16 mask, u16 set)
{
	int ret = 0, oldpage = phy_select_page(phydev, page);

	if (oldpage >= 0)
		ret = phy_modify_changed(phydev, regnum, mask, set);
	return phy_restore_page(phydev, oldpage, ret);
}

int phy_modify_paged(struct phy_device *phydev, int page, u32 regnum, u16 mask, u16 set)
{
	int ret = phy_modify_paged_changed(phydev, page, regnum, mask, set);

	return ret < 0 ? ret : 0;
}

/* ---- Drivers of PHYs --------------------------------------------------------------- */

int phy_driver_register(struct phy_driver *new_driver, struct module *owner)
{
	(void)owner;
	init_features();
	list_add_tail(&new_driver->ldh_list, &phy_drivers);
	return 0;
}

int phy_drivers_register(struct phy_driver *new_driver, int n, struct module *owner)
{
	int i;

	for (i = 0; i < n; i++)
		phy_driver_register(new_driver + i, owner);
	return 0;
}

void phy_driver_unregister(struct phy_driver *drv)
{
	list_del(&drv->ldh_list);
}

void phy_drivers_unregister(struct phy_driver *drv, int n)
{
	int i;

	for (i = 0; i < n; i++)
		phy_driver_unregister(drv + i);
}

/* ---- Generic clause 22 ----------------------------------------------------------------- */

static struct phy_driver genphy_driver = {
	.name = "Generic PHY",
	.soft_reset = genphy_soft_reset,
	.config_aneg = genphy_config_aneg,
	.read_status = genphy_read_status,
	.suspend = genphy_suspend,
	.resume = genphy_resume,
};

int genphy_read_abilities(struct phy_device *phydev)
{
	int val;

	linkmode_zero(phydev->supported);
	linkmode_set_bit(ETHTOOL_LINK_MODE_TP_BIT, phydev->supported);
	linkmode_set_bit(ETHTOOL_LINK_MODE_MII_BIT, phydev->supported);
	val = phy_read(phydev, MII_BMSR);
	if (val < 0)
		return val;
	linkmode_mod_bit(ETHTOOL_LINK_MODE_Autoneg_BIT, phydev->supported, val & BMSR_ANEGCAPABLE);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_100baseT_Full_BIT, phydev->supported, val & BMSR_100FULL);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_100baseT_Half_BIT, phydev->supported, val & BMSR_100HALF);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10baseT_Full_BIT, phydev->supported, val & BMSR_10FULL);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10baseT_Half_BIT, phydev->supported, val & BMSR_10HALF);
	if (val & BMSR_ESTATEN) {
		val = phy_read(phydev, MII_ESTATUS);
		if (val < 0)
			return val;
		linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseT_Full_BIT, phydev->supported, val & ESTATUS_1000_TFULL);
		linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseT_Half_BIT, phydev->supported, val & ESTATUS_1000_THALF);
		linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseX_Full_BIT, phydev->supported, val & ESTATUS_1000_XFULL);
	}
	return 0;
}

static int poll_reset(struct phy_device *phydev)
{
	int i;

	for (i = 0; i < 60; i++) {
		int val = phy_read(phydev, MII_BMCR);
		if (val < 0)
			return val;
		if (!(val & BMCR_RESET)) {
			msleep(1);
			return 0;
		}
		msleep(10);
	}
	return -ETIMEDOUT;
}

int genphy_soft_reset(struct phy_device *phydev)
{
	u16 res = BMCR_RESET;
	int ret;

	if (phydev->autoneg == AUTONEG_ENABLE)
		res |= BMCR_ANRESTART;
	ret = phy_modify(phydev, MII_BMCR, BMCR_ISOLATE, res);
	if (ret < 0)
		return ret;
	phydev->link = 0;
	ret = poll_reset(phydev);
	if (ret)
		return ret;
	if (phydev->autoneg == AUTONEG_DISABLE)
		ret = genphy_setup_forced(phydev);
	return ret;
}

int genphy_setup_forced(struct phy_device *phydev)
{
	u16 ctl = 0;

	phydev->pause = 0;
	phydev->asym_pause = 0;
	if (phydev->speed == SPEED_1000)
		ctl |= BMCR_SPEED1000;
	else if (phydev->speed == SPEED_100)
		ctl |= BMCR_SPEED100;
	if (phydev->duplex == DUPLEX_FULL)
		ctl |= BMCR_FULLDPLX;
	return phy_modify(phydev, MII_BMCR, ~(BMCR_LOOPBACK | BMCR_ISOLATE | BMCR_PDOWN), ctl);
}

int genphy_restart_aneg(struct phy_device *phydev)
{
	return phy_modify(phydev, MII_BMCR, BMCR_ISOLATE, BMCR_ANENABLE | BMCR_ANRESTART);
}

int genphy_check_and_restart_aneg(struct phy_device *phydev, bool restart)
{
	int ret;

	if (!restart) {
		ret = phy_read(phydev, MII_BMCR);
		if (ret < 0)
			return ret;
		if (!(ret & BMCR_ANENABLE) || (ret & BMCR_ISOLATE))
			restart = true;
	}
	return restart ? genphy_restart_aneg(phydev) : 0;
}

/* The advertisement registers from phydev->advertising; > 0 - changed. */
static int config_advert(struct phy_device *phydev)
{
	int err, bmsr, changed = 0;
	u32 adv;

	linkmode_and(phydev->advertising, phydev->advertising, phydev->supported);
	adv = linkmode_adv_to_mii_adv_t(phydev->advertising);
	err = phy_modify_changed(phydev, MII_ADVERTISE,
				 ADVERTISE_ALL | ADVERTISE_100BASE4 | ADVERTISE_PAUSE_CAP | ADVERTISE_PAUSE_ASYM, (u16)adv);
	if (err < 0)
		return err;
	if (err > 0)
		changed = 1;
	bmsr = phy_read(phydev, MII_BMSR);
	if (bmsr < 0)
		return bmsr;
	if (!(bmsr & BMSR_ESTATEN))
		return changed;
	adv = linkmode_adv_to_mii_ctrl1000_t(phydev->advertising);
	err = phy_modify_changed(phydev, MII_CTRL1000, ADVERTISE_1000FULL | ADVERTISE_1000HALF, (u16)adv);
	if (err < 0)
		return err;
	return changed || err > 0;
}

int __genphy_config_aneg(struct phy_device *phydev, bool changed)
{
	int err;

	if (phydev->autoneg != AUTONEG_ENABLE)
		return genphy_setup_forced(phydev);
	err = config_advert(phydev);
	if (err < 0)
		return err;
	if (err > 0)
		changed = true;
	return genphy_check_and_restart_aneg(phydev, changed);
}

int genphy_config_aneg(struct phy_device *phydev)
{
	return __genphy_config_aneg(phydev, false);
}

int genphy_aneg_done(struct phy_device *phydev)
{
	int retval = phy_read(phydev, MII_BMSR);

	return retval < 0 ? retval : !!(retval & BMSR_ANEGCOMPLETE);
}

int genphy_update_link(struct phy_device *phydev)
{
	int status = 0, bmcr;

	bmcr = phy_read(phydev, MII_BMCR);
	if (bmcr < 0)
		return bmcr;
	/* Autonegotiation restarted: the link is down till it completes. */
	if (bmcr & BMCR_ANRESTART)
		goto done;
	/* The link bit latches low: read twice unless the first says up. */
	if (!phy_polling_mode(phydev) || !phydev->link) {
		status = phy_read(phydev, MII_BMSR);
		if (status < 0)
			return status;
		if (status & BMSR_LSTATUS)
			goto done;
	}
	status = phy_read(phydev, MII_BMSR);
	if (status < 0)
		return status;
done:
	phydev->link = status & BMSR_LSTATUS ? 1 : 0;
	phydev->autoneg_complete = status & BMSR_ANEGCOMPLETE ? 1 : 0;
	if (phydev->autoneg == AUTONEG_ENABLE && !phydev->autoneg_complete)
		phydev->link = 0;
	return 0;
}

int genphy_read_lpa(struct phy_device *phydev)
{
	int lpa, lpagb;

	if (phydev->autoneg == AUTONEG_ENABLE) {
		if (!phydev->autoneg_complete) {
			linkmode_zero(phydev->lp_advertising);
			return 0;
		}
		if (phydev->is_gigabit_capable) {
			lpagb = phy_read(phydev, MII_STAT1000);
			if (lpagb < 0)
				return lpagb;
			if (lpagb & LPA_1000MSFAIL) {
				phydev_err(phydev, "Master/Slave resolution failed\n");
				return -ENOLINK;
			}
			mii_stat1000_mod_linkmode_lpa_t(phydev->lp_advertising, (u32)lpagb);
		}
		lpa = phy_read(phydev, MII_LPA);
		if (lpa < 0)
			return lpa;
		mii_lpa_mod_linkmode_lpa_t(phydev->lp_advertising, (u32)lpa);
	} else {
		linkmode_zero(phydev->lp_advertising);
	}
	return 0;
}

int genphy_read_status_fixed(struct phy_device *phydev)
{
	int bmcr = phy_read(phydev, MII_BMCR);

	if (bmcr < 0)
		return bmcr;
	phydev->duplex = bmcr & BMCR_FULLDPLX ? DUPLEX_FULL : DUPLEX_HALF;
	if (bmcr & BMCR_SPEED1000)
		phydev->speed = SPEED_1000;
	else if (bmcr & BMCR_SPEED100)
		phydev->speed = SPEED_100;
	else
		phydev->speed = SPEED_10;
	return 0;
}

int genphy_read_master_slave(struct phy_device *phydev)
{
	phydev->master_slave_get = MASTER_SLAVE_CFG_UNSUPPORTED;
	phydev->master_slave_state = MASTER_SLAVE_STATE_UNSUPPORTED;
	return 0;
}

/* The fastest mode both ends advertise, as in Linux's table, fastest first. */
static const struct { int bit, speed, duplex; } settings[] = {
	{ ETHTOOL_LINK_MODE_10000baseT_Full_BIT, SPEED_10000, DUPLEX_FULL },
	{ ETHTOOL_LINK_MODE_5000baseT_Full_BIT, SPEED_5000, DUPLEX_FULL },
	{ ETHTOOL_LINK_MODE_2500baseT_Full_BIT, SPEED_2500, DUPLEX_FULL },
	{ ETHTOOL_LINK_MODE_1000baseT_Full_BIT, SPEED_1000, DUPLEX_FULL },
	{ ETHTOOL_LINK_MODE_1000baseX_Full_BIT, SPEED_1000, DUPLEX_FULL },
	{ ETHTOOL_LINK_MODE_1000baseT_Half_BIT, SPEED_1000, DUPLEX_HALF },
	{ ETHTOOL_LINK_MODE_100baseT_Full_BIT, SPEED_100, DUPLEX_FULL },
	{ ETHTOOL_LINK_MODE_100baseT_Half_BIT, SPEED_100, DUPLEX_HALF },
	{ ETHTOOL_LINK_MODE_10baseT_Full_BIT, SPEED_10, DUPLEX_FULL },
	{ ETHTOOL_LINK_MODE_10baseT_Half_BIT, SPEED_10, DUPLEX_HALF },
};

void phy_resolve_aneg_pause(struct phy_device *phydev)
{
	if (phydev->duplex == DUPLEX_FULL) {
		phydev->pause = linkmode_test_bit(ETHTOOL_LINK_MODE_Pause_BIT, phydev->lp_advertising);
		phydev->asym_pause = linkmode_test_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, phydev->lp_advertising);
	}
}

void phy_resolve_aneg_linkmode(struct phy_device *phydev)
{
	__ETHTOOL_DECLARE_LINK_MODE_MASK(common);
	unsigned int i;

	linkmode_and(common, phydev->lp_advertising, phydev->advertising);
	for (i = 0; i < ARRAY_SIZE(settings); i++) {
		if (test_bit(settings[i].bit, common)) {
			phydev->speed = settings[i].speed;
			phydev->duplex = settings[i].duplex;
			break;
		}
	}
	phy_resolve_aneg_pause(phydev);
}

int genphy_read_status(struct phy_device *phydev)
{
	int err, old_link = phydev->link;

	err = genphy_update_link(phydev);
	if (err)
		return err;
	if (phydev->autoneg == AUTONEG_ENABLE && old_link && phydev->link)
		return 0;
	phydev->speed = SPEED_UNKNOWN;
	phydev->duplex = DUPLEX_UNKNOWN;
	phydev->pause = 0;
	phydev->asym_pause = 0;
	genphy_read_master_slave(phydev);
	err = genphy_read_lpa(phydev);
	if (err < 0)
		return err;
	if (phydev->autoneg == AUTONEG_ENABLE && phydev->autoneg_complete)
		phy_resolve_aneg_linkmode(phydev);
	else if (phydev->autoneg == AUTONEG_DISABLE)
		return genphy_read_status_fixed(phydev);
	return 0;
}

int genphy_suspend(struct phy_device *phydev)
{
	return phy_set_bits(phydev, MII_BMCR, BMCR_PDOWN);
}

int genphy_resume(struct phy_device *phydev)
{
	return phy_clear_bits(phydev, MII_BMCR, BMCR_PDOWN);
}

int genphy_loopback(struct phy_device *phydev, bool enable)
{
	return phy_modify(phydev, MII_BMCR, BMCR_LOOPBACK, enable ? BMCR_LOOPBACK : 0);
}

irqreturn_t genphy_handle_interrupt_no_ack(struct phy_device *phydev)
{
	phy_trigger_machine(phydev);
	return IRQ_HANDLED;
}

int genphy_c45_pma_read_abilities(struct phy_device *phydev) { (void)phydev; return -EOPNOTSUPP; }
int genphy_c45_read_status(struct phy_device *phydev) { (void)phydev; return -EOPNOTSUPP; }
int genphy_c45_an_config_aneg(struct phy_device *phydev) { (void)phydev; return -EOPNOTSUPP; }
int genphy_c45_check_and_restart_aneg(struct phy_device *phydev, bool restart) { (void)phydev; (void)restart; return -EOPNOTSUPP; }
int genphy_c45_pma_setup_forced(struct phy_device *phydev) { (void)phydev; return -EOPNOTSUPP; }
int genphy_c45_read_lpa(struct phy_device *phydev) { (void)phydev; return -EOPNOTSUPP; }
int genphy_c45_config_aneg(struct phy_device *phydev) { (void)phydev; return -EOPNOTSUPP; }

int genphy_c45_pma_suspend(struct phy_device *phydev)
{
	return phy_set_bits_mmd(phydev, MDIO_MMD_PMAPMD, MDIO_CTRL1, MDIO_CTRL1_LPOWER);
}

int genphy_c45_pma_resume(struct phy_device *phydev)
{
	return phy_clear_bits_mmd(phydev, MDIO_MMD_PMAPMD, MDIO_CTRL1, MDIO_CTRL1_LPOWER);
}

/* ---- Attach, start, the state machine -------------------------------------------------- */

static void link_change(struct phy_device *phydev, bool up)
{
	struct net_device *ndev = phydev->attached_dev;

	if (ndev) {
		if (up)
			netif_carrier_on(ndev);
		else
			netif_carrier_off(ndev);
	}
	if (phydev->adjust_link && ndev)
		phydev->adjust_link(ndev);
	if (phydev->drv && phydev->drv->link_change_notify)
		phydev->drv->link_change_notify(phydev);
}

static int read_status(struct phy_device *phydev)
{
	if (phydev->drv && phydev->drv->read_status)
		return phydev->drv->read_status(phydev);
	return genphy_read_status(phydev);
}

static void state_machine(struct work_struct *work)
{
	struct phy_device *phydev = container_of(to_delayed_work(work), struct phy_device, state_queue);
	enum phy_state old = phydev->state;
	int err;

	switch (phydev->state) {
	case PHY_UP:
		err = phy_start_aneg(phydev);
		if (err < 0) {
			phy_error(phydev);
			break;
		}
		phydev->state = PHY_NOLINK;
		fallthrough;
	case PHY_NOLINK:
	case PHY_RUNNING:
		err = read_status(phydev);
		if (err) {
			phy_error(phydev);
			break;
		}
		if (phydev->link && phydev->state != PHY_RUNNING) {
			phydev->state = PHY_RUNNING;
			link_change(phydev, true);
		} else if (!phydev->link && phydev->state == PHY_RUNNING) {
			phydev->state = PHY_NOLINK;
			phydev->link_down_events++;
			link_change(phydev, false);
		}
		break;
	default:
		break;
	}
	if (old != phydev->state)
		phydev_dbg(phydev, "state %d -> %d\n", old, phydev->state);
	if (phydev->state >= PHY_UP)
		schedule_delayed_work(&phydev->state_queue, PHY_STATE_TIME);
}

void phy_trigger_machine(struct phy_device *phydev)
{
	mod_delayed_work(system_power_efficient_wq, &phydev->state_queue, 0);
}

void phy_mac_interrupt(struct phy_device *phydev)
{
	phy_trigger_machine(phydev);
}

void phy_error(struct phy_device *phydev)
{
	phydev_err(phydev, "error in the PHY state machine\n");
	phydev->state = PHY_ERROR;
	if (phydev->link) {
		phydev->link = 0;
		link_change(phydev, false);
	}
}

int phy_init_hw(struct phy_device *phydev)
{
	const struct phy_driver *drv = phydev->drv;
	int ret = 0;

	if (!drv)
		return 0;
	if (drv->soft_reset)
		ret = drv->soft_reset(phydev);
	if (ret < 0)
		return ret;
	if (drv->config_init) {
		ret = drv->config_init(phydev);
		if (ret < 0)
			return ret;
	}
	if (drv->config_intr) {
		phydev->interrupts = PHY_INTERRUPT_DISABLED;
		drv->config_intr(phydev);
	}
	return 0;
}

int phy_attach_direct(struct net_device *dev, struct phy_device *phydev, u32 flags, phy_interface_t interface)
{
	int err;

	if (phydev->attached_dev)
		return -EBUSY;
	if (!phydev->drv) {
		/* As Linux: no driver of its own - the generic one. */
		phydev->drv = &genphy_driver;
		err = probe_phy(phydev);
		if (err)
			return err;
	}
	phydev->attached_dev = dev;
	if (dev)
		dev->phydev = phydev;
	phydev->dev_flags |= flags;
	phydev->interface = interface;
	phydev->state = PHY_READY;
	phydev->interrupts = PHY_INTERRUPT_DISABLED;
	if (dev)
		netif_carrier_off(dev);
	INIT_DELAYED_WORK(&phydev->state_queue, state_machine);
	err = phy_init_hw(phydev);
	if (err)
		goto fail;
	phy_resume(phydev);
	return 0;
fail:
	phydev->attached_dev = NULL;
	if (dev)
		dev->phydev = NULL;
	return err;
}

int phy_connect_direct(struct net_device *dev, struct phy_device *phydev, void (*handler)(struct net_device *),
		       phy_interface_t interface)
{
	int err;

	if (!dev)
		return -EINVAL;
	err = phy_attach_direct(dev, phydev, phydev->dev_flags, interface);
	if (err)
		return err;
	phydev->adjust_link = handler;
	return 0;
}

struct phy_device *phy_connect(struct net_device *dev, const char *bus_id, void (*handler)(struct net_device *),
			       phy_interface_t interface)
{
	struct phy_device *phydev;
	int err;

	list_for_each_entry(phydev, &phy_devices, ldh_all) {
		if (!strcmp(phydev_name(phydev), bus_id)) {
			err = phy_connect_direct(dev, phydev, handler, interface);
			return err ? ERR_PTR(err) : phydev;
		}
	}
	pr_err("PHY %s not found\n", bus_id);
	return ERR_PTR(-ENODEV);
}

void phy_detach(struct phy_device *phydev)
{
	if (phydev->attached_dev)
		phydev->attached_dev->phydev = NULL;
	phydev->attached_dev = NULL;
	if (phydev->drv == &genphy_driver)
		phydev->drv = NULL;
}

void phy_disconnect(struct phy_device *phydev)
{
	if (phy_is_started(phydev))
		phy_stop(phydev);
	cancel_delayed_work_sync(&phydev->state_queue);
	phydev->adjust_link = NULL;
	phy_detach(phydev);
}

int phy_suspend(struct phy_device *phydev)
{
	int ret = 0;

	if (phydev->suspended || !phydev->drv)
		return 0;
	if (phydev->drv->suspend)
		ret = phydev->drv->suspend(phydev);
	if (!ret)
		phydev->suspended = 1;
	return ret;
}

int phy_resume(struct phy_device *phydev)
{
	int ret = 0;

	if (phydev->drv && phydev->drv->resume)
		ret = phydev->drv->resume(phydev);
	if (!ret)
		phydev->suspended = 0;
	return ret;
}

int phy_start_aneg(struct phy_device *phydev)
{
	int err;

	if (!phydev->drv)
		return -EIO;
	if (phydev->autoneg != AUTONEG_ENABLE)
		phydev->pause = phydev->asym_pause = 0; /* forced: no pause negotiated */
	err = phydev->drv->config_aneg ? phydev->drv->config_aneg(phydev) : genphy_config_aneg(phydev);
	if (err < 0)
		return err;
	if (phy_is_started(phydev))
		phy_trigger_machine(phydev);
	return 0;
}

int phy_restart_aneg(struct phy_device *phydev)
{
	return genphy_restart_aneg(phydev);
}

int phy_aneg_done(struct phy_device *phydev)
{
	if (phydev->drv && phydev->drv->aneg_done)
		return phydev->drv->aneg_done(phydev);
	return genphy_aneg_done(phydev);
}

void phy_start(struct phy_device *phydev)
{
	if (phydev->state != PHY_READY && phydev->state != PHY_HALTED) {
		phydev_warn(phydev, "phy_start in state %d\n", phydev->state);
		return;
	}
	if (phydev->suspended)
		phy_resume(phydev);
	phydev->state = PHY_UP;
	phy_trigger_machine(phydev);
}

void phy_stop(struct phy_device *phydev)
{
	bool was_up = phydev->link && phydev->state == PHY_RUNNING;

	cancel_delayed_work_sync(&phydev->state_queue);
	phydev->state = PHY_HALTED;
	if (was_up) {
		phydev->link = 0;
		link_change(phydev, false);
	}
}

void phy_print_status(struct phy_device *phydev)
{
	struct net_device *ndev = phydev->attached_dev;

	if (phydev->link)
		pr_info("%s: Link is Up - %s/%s - flow control %s\n", ndev ? netdev_name(ndev) : phydev_name(phydev),
			phy_speed_to_str(phydev->speed), phy_duplex_to_str(phydev->duplex),
			phydev->pause ? (phydev->asym_pause ? "rx/tx" : "rx/tx") : (phydev->asym_pause ? "tx" : "off"));
	else
		pr_info("%s: Link is Down\n", ndev ? netdev_name(ndev) : phydev_name(phydev));
}

void phy_attached_info(struct phy_device *phydev)
{
	pr_info("%s: attached PHY driver %s (mii_bus:phy_addr=%s, irq=%s)\n",
		phydev->attached_dev ? netdev_name(phydev->attached_dev) : "?",
		phydev->drv ? phydev->drv->name : "unbound", phydev_name(phydev),
		phydev->irq == PHY_MAC_INTERRUPT ? "MAC" : "POLL");
}

void phy_attached_print(struct phy_device *phydev, const char *fmt, ...)
{
	(void)fmt;
	phy_attached_info(phydev);
}

int phy_speed_down(struct phy_device *phydev, bool sync)
{
	(void)phydev; (void)sync;
	return 0;
}

int phy_speed_up(struct phy_device *phydev)
{
	(void)phydev;
	return 0;
}

void phy_remove_link_mode(struct phy_device *phydev, u32 link_mode)
{
	linkmode_clear_bit(link_mode, phydev->supported);
	linkmode_clear_bit(link_mode, phydev->advertising);
}

void phy_set_max_speed(struct phy_device *phydev, u32 max_speed)
{
	unsigned int i;

	for (i = 0; i < ARRAY_SIZE(settings); i++)
		if ((u32)settings[i].speed > max_speed)
			phy_remove_link_mode(phydev, (u32)settings[i].bit);
}

void phy_advertise_supported(struct phy_device *phydev)
{
	linkmode_copy(phydev->advertising, phydev->supported);
}

void phy_support_sym_pause(struct phy_device *phydev)
{
	linkmode_clear_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, phydev->supported);
	linkmode_set_bit(ETHTOOL_LINK_MODE_Pause_BIT, phydev->supported);
	linkmode_copy(phydev->advertising, phydev->supported);
}

void phy_support_asym_pause(struct phy_device *phydev)
{
	linkmode_set_bit(ETHTOOL_LINK_MODE_Pause_BIT, phydev->supported);
	linkmode_set_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, phydev->supported);
	linkmode_copy(phydev->advertising, phydev->supported);
}

void phy_support_eee(struct phy_device *phydev)
{
	phydev->eee_enabled = false; /* EEE is not negotiated by the host */
}

void phy_disable_eee(struct phy_device *phydev)
{
	phydev->eee_enabled = false;
}

void phy_set_sym_pause(struct phy_device *phydev, bool rx, bool tx, bool autoneg)
{
	linkmode_clear_bit(ETHTOOL_LINK_MODE_Pause_BIT, phydev->supported);
	if (rx && tx && autoneg)
		linkmode_set_bit(ETHTOOL_LINK_MODE_Pause_BIT, phydev->supported);
	linkmode_copy(phydev->advertising, phydev->supported);
}

void phy_set_asym_pause(struct phy_device *phydev, bool rx, bool tx)
{
	__ETHTOOL_DECLARE_LINK_MODE_MASK(oldadv);

	linkmode_copy(oldadv, phydev->advertising);
	linkmode_clear_bit(ETHTOOL_LINK_MODE_Pause_BIT, phydev->advertising);
	linkmode_clear_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, phydev->advertising);
	if (rx) {
		linkmode_set_bit(ETHTOOL_LINK_MODE_Pause_BIT, phydev->advertising);
		linkmode_set_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, phydev->advertising);
	}
	if (tx)
		linkmode_change_bit_ldh(ETHTOOL_LINK_MODE_Asym_Pause_BIT, phydev->advertising);
	if (!linkmode_equal(oldadv, phydev->advertising) && phydev->autoneg)
		phy_start_aneg(phydev);
}

bool phy_validate_pause(struct phy_device *phydev, struct ethtool_pauseparam *pp)
{
	if (!linkmode_test_bit(ETHTOOL_LINK_MODE_Pause_BIT, phydev->supported) && (pp->rx_pause || pp->tx_pause))
		return false;
	if (!linkmode_test_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, phydev->supported) && pp->rx_pause != pp->tx_pause)
		return false;
	return true;
}

void phy_get_pause(struct phy_device *phydev, bool *tx_pause, bool *rx_pause)
{
	if (phydev->duplex != DUPLEX_FULL) {
		*tx_pause = false;
		*rx_pause = false;
		return;
	}
	if (phydev->autoneg == AUTONEG_ENABLE) {
		u16 lcl = (u16)linkmode_adv_to_mii_adv_t(phydev->advertising);
		u16 rmt = (phydev->pause ? LPA_PAUSE_CAP : 0) | (phydev->asym_pause ? LPA_PAUSE_ASYM : 0);
		u8 flow = mii_resolve_flowctrl_fdx(lcl, rmt);

		*tx_pause = !!(flow & FLOW_CTRL_TX);
		*rx_pause = !!(flow & FLOW_CTRL_RX);
		return;
	}
	*rx_pause = linkmode_test_bit(ETHTOOL_LINK_MODE_Pause_BIT, phydev->advertising);
	*tx_pause = *rx_pause ^ linkmode_test_bit(ETHTOOL_LINK_MODE_Asym_Pause_BIT, phydev->advertising);
}

int phy_init_eee(struct phy_device *phydev, bool clk_stop_enable)
{
	(void)phydev; (void)clk_stop_enable;
	return -EPROTONOSUPPORT;
}

int phy_get_eee_err(struct phy_device *phydev)
{
	(void)phydev;
	return 0;
}

/* ---- ethtool and ioctl ----------------------------------------------------------------- */

int phy_ethtool_ksettings_get(struct phy_device *phydev, struct ethtool_link_ksettings *cmd)
{
	linkmode_copy(cmd->link_modes.supported, phydev->supported);
	linkmode_copy(cmd->link_modes.advertising, phydev->advertising);
	linkmode_copy(cmd->link_modes.lp_advertising, phydev->lp_advertising);
	cmd->base.speed = phydev->link ? (u32)phydev->speed : (u32)SPEED_UNKNOWN;
	cmd->base.duplex = phydev->link ? (u8)phydev->duplex : (u8)DUPLEX_UNKNOWN;
	cmd->base.port = phydev->interface == PHY_INTERFACE_MODE_MOCA ? PORT_BNC : (u8)phydev->port;
	cmd->base.phy_address = (u8)phydev->mdio.addr;
	cmd->base.autoneg = phydev->autoneg;
	return 0;
}

int phy_ethtool_ksettings_set(struct phy_device *phydev, const struct ethtool_link_ksettings *cmd)
{
	__ETHTOOL_DECLARE_LINK_MODE_MASK(advertising);
	u8 autoneg = cmd->base.autoneg;

	if (autoneg != AUTONEG_ENABLE && autoneg != AUTONEG_DISABLE)
		return -EINVAL;
	linkmode_and(advertising, cmd->link_modes.advertising, phydev->supported);
	if (autoneg == AUTONEG_ENABLE && linkmode_empty(advertising))
		return -EINVAL;
	phydev->autoneg = autoneg;
	if (autoneg == AUTONEG_DISABLE) {
		phydev->speed = (int)cmd->base.speed;
		phydev->duplex = cmd->base.duplex;
	}
	linkmode_copy(phydev->advertising, advertising);
	return phy_start_aneg(phydev);
}

int phy_ethtool_get_link_ksettings(struct net_device *ndev, struct ethtool_link_ksettings *cmd)
{
	return ndev->phydev ? phy_ethtool_ksettings_get(ndev->phydev, cmd) : -ENODEV;
}

int phy_ethtool_set_link_ksettings(struct net_device *ndev, const struct ethtool_link_ksettings *cmd)
{
	return ndev->phydev ? phy_ethtool_ksettings_set(ndev->phydev, cmd) : -ENODEV;
}

int phy_ethtool_nway_reset(struct net_device *ndev)
{
	return ndev->phydev ? phy_restart_aneg(ndev->phydev) : -ENODEV;
}

int phy_ethtool_get_eee(struct phy_device *phydev, struct ethtool_keee *data)
{
	(void)phydev; (void)data;
	return -EOPNOTSUPP;
}

int phy_ethtool_set_eee(struct phy_device *phydev, struct ethtool_keee *data)
{
	(void)phydev; (void)data;
	return -EOPNOTSUPP;
}

int phy_ethtool_set_wol(struct phy_device *phydev, struct ethtool_wolinfo *wol)
{
	if (phydev->drv && phydev->drv->set_wol)
		return phydev->drv->set_wol(phydev, wol);
	return -EOPNOTSUPP;
}

void phy_ethtool_get_wol(struct phy_device *phydev, struct ethtool_wolinfo *wol)
{
	if (phydev->drv && phydev->drv->get_wol)
		phydev->drv->get_wol(phydev, wol);
}

int phy_mii_ioctl(struct phy_device *phydev, struct ifreq *ifr, int cmd)
{
	struct mii_ioctl_data *mii = if_mii(ifr);
	int val;

	switch (cmd) {
	case SIOCGMIIPHY:
		mii->phy_id = (u16)phydev->mdio.addr;
		fallthrough;
	case SIOCGMIIREG:
		val = mdiobus_read(phydev->mdio.bus, mii->phy_id, mii->reg_num);
		if (val < 0)
			return val;
		mii->val_out = (u16)val;
		return 0;
	case SIOCSMIIREG:
		return mdiobus_write(phydev->mdio.bus, mii->phy_id, mii->reg_num, mii->val_in);
	default:
		return -EOPNOTSUPP;
	}
}

int phy_do_ioctl(struct net_device *dev, struct ifreq *ifr, int cmd)
{
	return dev->phydev ? phy_mii_ioctl(dev->phydev, ifr, cmd) : -ENODEV;
}

int phy_do_ioctl_running(struct net_device *dev, struct ifreq *ifr, int cmd)
{
	if (!netif_running(dev))
		return -ENODEV;
	return phy_do_ioctl(dev, ifr, cmd);
}
