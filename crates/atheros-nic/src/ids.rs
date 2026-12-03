//! Which card an ID is: the PCI tables of Linux `atl1c` (`atl1c_pci_tbl`)
//! and `alx` (`alx_pci_tbl`), with the chip name for the log and the name
//! Windows shows in Device Manager and «Сетевые подключения».

/// Atheros Communications (later Qualcomm Atheros, the Killer cards too).
pub const VENDOR_ATHEROS: u16 = 0x1969;

/// Which kernel driver runs the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Driver {
    Atl1c,
    Alx,
}

impl Driver {
    /// The driver name in the log, `ip` and the device list.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Atl1c => "atl1c",
            Self::Alx => "alx",
        }
    }
}

/// The chip, as the Linux drivers tell them apart (`enum atl1c_nic_type`;
/// alx tells its cards by device ID and PCI revision).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    /// AR8131, `athr_l1c` — gigabit.
    L1c,
    /// AR8132, `athr_l2c` — fast Ethernet.
    L2c,
    /// AR8152 v1.1, `athr_l2c_b` — fast Ethernet.
    L2cB,
    /// AR8152 v2.0, `athr_l2c_b2` — fast Ethernet.
    L2cB2,
    /// AR8151 v1.0, `athr_l1d` — gigabit.
    L1d,
    /// AR8151 v2.0, `athr_l1d_2` — gigabit.
    L1d2,
    Ar8161,
    Ar8162,
    Ar8171,
    Ar8172,
    /// Killer E2200 (an AR8171 with Killer firmware/IDs).
    E2200,
    E2400,
    E2500,
}

impl Chip {
    #[must_use]
    pub const fn driver(self) -> Driver {
        match self {
            Self::L1c | Self::L2c | Self::L2cB | Self::L2cB2 | Self::L1d | Self::L1d2 => Driver::Atl1c,
            _ => Driver::Alx,
        }
    }

    /// The card negotiates 1000 Mbit/s (atl1c: `ATL1C_LINK_CAP_1000M` for
    /// L1c/L1d; alx: odd device IDs, `alx_hw_giga`).
    #[must_use]
    pub const fn gigabit(self) -> bool {
        matches!(
            self,
            Self::L1c | Self::L1d | Self::L1d2 | Self::Ar8161 | Self::Ar8171 | Self::E2200 | Self::E2400 | Self::E2500
        )
    }

    /// The L1d/L2cb generation (AR8151/AR8152): the second-generation
    /// power management and PHY debug values of atl1c.
    #[must_use]
    pub const fn l1d_generation(self) -> bool {
        matches!(self, Self::L2cB | Self::L2cB2 | Self::L1d | Self::L1d2)
    }
}

/// One PCI ID.
#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub device: u16,
    pub chip: Chip,
    /// Short name for the log: `AR8151 v2.0`, `Killer E2400`.
    pub name: &'static str,
    /// What Windows calls it.
    pub product: &'static str,
}

impl Model {
    #[must_use]
    pub const fn driver(&self) -> Driver {
        self.chip.driver()
    }
}

const fn m(device: u16, chip: Chip, name: &'static str, product: &'static str) -> Model {
    Model { device, chip, name, product }
}

/// Every card of the two Linux tables.
pub const MODELS: &[Model] = &[
    // atl1c (`atl1c_hw.h`: PCI_DEVICE_ID_ATTANSIC_L2C ... ATHEROS_L1D_2_0).
    m(0x1063, Chip::L1c, "AR8131", "Atheros AR8131 PCI-E Gigabit Ethernet Controller"),
    m(0x1062, Chip::L2c, "AR8132", "Atheros AR8132 PCI-E Fast Ethernet Controller"),
    m(0x2060, Chip::L2cB, "AR8152 v1.1", "Atheros AR8152 PCI-E Fast Ethernet Controller"),
    m(0x2062, Chip::L2cB2, "AR8152 v2.0", "Atheros AR8152/8158 PCI-E Fast Ethernet Controller"),
    m(0x1073, Chip::L1d, "AR8151 v1.0", "Atheros AR8151 PCI-E Gigabit Ethernet Controller"),
    m(0x1083, Chip::L1d2, "AR8151 v2.0", "Atheros AR8151 PCI-E Gigabit Ethernet Controller"),
    // alx (`alx/reg.h`: ALX_DEV_ID_*).
    m(0x1091, Chip::Ar8161, "AR8161", "Qualcomm Atheros AR8161 PCI-E Gigabit Ethernet Controller"),
    m(0x1090, Chip::Ar8162, "AR8162", "Qualcomm Atheros AR8162 PCI-E Fast Ethernet Controller"),
    m(0x10A1, Chip::Ar8171, "AR8171", "Qualcomm Atheros AR8171/8175 PCI-E Gigabit Ethernet Controller"),
    m(0x10A0, Chip::Ar8172, "AR8172", "Qualcomm Atheros AR8172/8176/8178 PCI-E Fast Ethernet Controller"),
    m(0xE091, Chip::E2200, "Killer E2200", "Killer E2200 Gigabit Ethernet Controller"),
    m(0xE0A1, Chip::E2400, "Killer E2400", "Killer E2400 Gigabit Ethernet Controller"),
    m(0xE0B1, Chip::E2500, "Killer E2500", "Killer E2500 Gigabit Ethernet Controller"),
];

/// The model of a PCI ID, if it is one of these cards.
#[must_use]
pub fn lookup(vendor: u16, device: u16) -> Option<&'static Model> {
    if vendor != VENDOR_ATHEROS {
        return None;
    }
    MODELS.iter().find(|model| model.device == device)
}

/// Is this card run by the given driver.
#[must_use]
pub fn driven_by(vendor: u16, device: u16, driver: Driver) -> bool {
    lookup(vendor, device).is_some_and(|model| model.driver() == driver)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_split_between_the_drivers() {
        for (i, a) in MODELS.iter().enumerate() {
            for b in &MODELS[i + 1..] {
                assert_ne!(a.device, b.device, "{} and {}", a.name, b.name);
            }
        }
        assert_eq!(MODELS.iter().filter(|m| m.driver() == Driver::Atl1c).count(), 6);
        assert_eq!(MODELS.iter().filter(|m| m.driver() == Driver::Alx).count(), 7);
    }

    #[test]
    fn roman_laptop_card() {
        // ASUS K53SD: `0000:05:00.0 1969:1083`.
        let model = lookup(0x1969, 0x1083).expect("AR8151 v2.0");
        assert_eq!(model.chip, Chip::L1d2);
        assert_eq!(model.driver().name(), "atl1c");
        assert!(model.chip.gigabit() && model.chip.l1d_generation());
        assert!(lookup(0x8086, 0x1083).is_none());
        assert!(lookup(0x1969, 0x1084).is_none());
    }

    #[test]
    fn alx_gigabit_is_the_odd_device_id() {
        // `alx_hw_giga`: `pdev->device & 1`.
        for model in MODELS.iter().filter(|m| m.driver() == Driver::Alx) {
            assert_eq!(model.chip.gigabit(), model.device & 1 == 1, "{}", model.name);
        }
        assert!(driven_by(0x1969, 0xE0B1, Driver::Alx));
        assert!(!driven_by(0x1969, 0xE0B1, Driver::Atl1c));
    }

    #[test]
    fn atl1c_speeds_and_generations() {
        let chip = |d| lookup(0x1969, d).map(|m| m.chip).expect("known");
        assert!(chip(0x1063).gigabit() && !chip(0x1063).l1d_generation());
        assert!(!chip(0x1062).gigabit());
        assert!(!chip(0x2060).gigabit() && chip(0x2060).l1d_generation());
        assert!(!chip(0x2062).gigabit() && chip(0x2062).l1d_generation());
        assert!(chip(0x1073).gigabit() && chip(0x1073).l1d_generation());
    }
}
