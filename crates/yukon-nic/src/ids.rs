//! Which card it is: the PCI device ID table of Linux `sky2`
//! (`drivers/net/ethernet/marvell/sky2.c` `sky2_id_table`), re-typed: only
//! the IDs and what they are.
//!
//! The ID names the product; which Yukon-2 it is inside (XL, EC, EC Ultra,
//! FE, FE+, Extreme, Supreme, Ultra 2, Optima, Optima Prime, Optima 2) the
//! chip says itself in `B2_CHIP_ID`, and the driver follows that, as Linux.
//! Fibre adapters (D-Link DGE-550SX/560SX) are named but not driven; the
//! SysKonnect boards exist in both media and the driver looks at the PMD
//! type register at run time.

/// Linux driver name — also the name the kernel gives the card.
pub const DRIVER: &str = "sky2";

pub const VENDOR_MARVELL: u16 = 0x11AB;
pub const VENDOR_SYSKONNECT: u16 = 0x1148;
pub const VENDOR_DLINK: u16 = 0x1186;

/// One PCI device ID.
#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub vendor: u16,
    pub device: u16,
    /// Chip name for the log: `88E8056`.
    pub chip: &'static str,
    /// The name Windows shows in «Сетевые подключения» and Device Manager.
    pub product: &'static str,
    /// Does the kernel run it.
    pub driven: bool,
}

const fn d(vendor: u16, device: u16, chip: &'static str, product: &'static str) -> Model {
    Model { vendor, device, chip, product, driven: true }
}

const fn n(vendor: u16, device: u16, chip: &'static str, product: &'static str) -> Model {
    Model { vendor, device, chip, product, driven: false }
}

const M: u16 = VENDOR_MARVELL;

/// Every ID of `sky2_id_table`.
pub const MODELS: &[Model] = &[
    d(VENDOR_SYSKONNECT, 0x9000, "Yukon-2", "SysKonnect SK-9Sxx Gigabit Ethernet Server Adapter"), // SK-9Sxx
    d(VENDOR_SYSKONNECT, 0x9E00, "Yukon-2", "SysKonnect SK-9Exx Gigabit Ethernet Adapter"),       // SK-9Exx
    d(VENDOR_SYSKONNECT, 0x9E01, "Yukon-2", "SysKonnect SK-9E21M Gigabit Ethernet Adapter"),      // SK-9E21M
    d(VENDOR_DLINK, 0x4B00, "Yukon-2", "D-Link DGE-560T PCI Express Gigabit Ethernet Adapter"),  // DGE-560T
    n(VENDOR_DLINK, 0x4001, "Yukon-2", "D-Link DGE-550SX PCI-X Gigabit Ethernet Adapter"),       // DGE-550SX (fibre)
    n(VENDOR_DLINK, 0x4B02, "Yukon-2", "D-Link DGE-560SX PCI Express Gigabit Ethernet Adapter"), // DGE-560SX (fibre)
    d(VENDOR_DLINK, 0x4B03, "Yukon-2", "D-Link DGE-550T Gigabit Ethernet Adapter"),              // DGE-550T
    d(M, 0x4340, "88E8021", "Marvell Yukon 88E8021 PCI-X IPMI Gigabit Ethernet Controller"),
    d(M, 0x4341, "88E8022", "Marvell Yukon 88E8022 PCI-X IPMI Gigabit Ethernet Controller"),
    d(M, 0x4342, "88E8061", "Marvell Yukon 88E8061 PCI-E IPMI Gigabit Ethernet Controller"),
    d(M, 0x4343, "88E8062", "Marvell Yukon 88E8062 PCI-E IPMI Gigabit Ethernet Controller"),
    d(M, 0x4344, "88E8021", "Marvell Yukon 88E8021 PCI-X IPMI Gigabit Ethernet Controller"),
    d(M, 0x4345, "88E8022", "Marvell Yukon 88E8022 PCI-X IPMI Gigabit Ethernet Controller"),
    d(M, 0x4346, "88E8061", "Marvell Yukon 88E8061 PCI-E IPMI Gigabit Ethernet Controller"),
    d(M, 0x4347, "88E8062", "Marvell Yukon 88E8062 PCI-E IPMI Gigabit Ethernet Controller"),
    d(M, 0x4350, "88E8035", "Marvell Yukon 88E8035 PCI-E Fast Ethernet Controller"),
    d(M, 0x4351, "88E8036", "Marvell Yukon 88E8036 PCI-E Fast Ethernet Controller"),
    d(M, 0x4352, "88E8038", "Marvell Yukon 88E8038 PCI-E Fast Ethernet Controller"),
    d(M, 0x4353, "88E8039", "Marvell Yukon 88E8039 PCI-E Fast Ethernet Controller"),
    d(M, 0x4354, "88E8040", "Marvell Yukon 88E8040 PCI-E Fast Ethernet Controller"),
    d(M, 0x4355, "88E8040T", "Marvell Yukon 88E8040T PCI-E Fast Ethernet Controller"),
    d(M, 0x4356, "88EC033", "Marvell Yukon 88EC033 PCI-E Fast Ethernet Controller"),
    d(M, 0x4357, "88E8042", "Marvell Yukon 88E8042 PCI-E Fast Ethernet Controller"),
    d(M, 0x435A, "88E8048", "Marvell Yukon 88E8048 PCI-E Fast Ethernet Controller"),
    d(M, 0x4360, "88E8052", "Marvell Yukon 88E8052 PCI-E ASF Gigabit Ethernet Controller"),
    d(M, 0x4361, "88E8050", "Marvell Yukon 88E8050 PCI-E ASF Gigabit Ethernet Controller"),
    d(M, 0x4362, "88E8053", "Marvell Yukon 88E8053 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4363, "88E8055", "Marvell Yukon 88E8055 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4364, "88E8056", "Marvell Yukon 88E8056 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4365, "88E8070", "Marvell Yukon 88E8070 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4366, "88EC036", "Marvell Yukon 88EC036 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4367, "88EC032", "Marvell Yukon 88EC032 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4368, "88EC034", "Marvell Yukon 88EC034 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4369, "88EC042", "Marvell Yukon 88EC042 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x436A, "88E8058", "Marvell Yukon 88E8058 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x436B, "88E8071", "Marvell Yukon 88E8071 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x436C, "88E8072", "Marvell Yukon 88E8072 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x436D, "88E8055", "Marvell Yukon 88E8055 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4370, "88E8075", "Marvell Yukon 88E8075 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4380, "88E8057", "Marvell Yukon 88E8057 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4381, "88E8059", "Marvell Yukon 88E8059 PCI-E Gigabit Ethernet Controller"),
    d(M, 0x4382, "88E8079", "Marvell Yukon 88E8079 PCI-E Gigabit Ethernet Controller"),
];

/// The model of a PCI ID of the table, driven or not.
#[must_use]
pub fn lookup(vendor: u16, device: u16) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.vendor == vendor && model.device == device)
}

/// Does the kernel run this card (device list, probe).
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    lookup(vendor, device).is_some_and(|model| model.driven)
}

/// Driver name for a card the kernel runs.
#[must_use]
pub fn driver_for(vendor: u16, device: u16) -> Option<&'static str> {
    supports(vendor, device).then_some(DRIVER)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn ids_are_unique_and_complete() {
        let mut seen = BTreeSet::new();
        for model in MODELS {
            assert!(seen.insert((model.vendor, model.device)), "{:04x}:{:04x} twice", model.vendor, model.device);
        }
        assert_eq!(MODELS.len(), 42);
    }

    #[test]
    fn common_cards() {
        for (id, chip) in [(0x4362, "88E8053"), (0x4363, "88E8055"), (0x4364, "88E8056"), (0x4380, "88E8057"), (0x4381, "88E8059"), (0x436B, "88E8071"), (0x4354, "88E8040")] {
            let model = lookup(VENDOR_MARVELL, id).unwrap();
            assert_eq!(model.chip, chip);
            assert_eq!(driver_for(VENDOR_MARVELL, id), Some("sky2"));
        }
        assert_eq!(lookup(M, 0x4364).unwrap().product, "Marvell Yukon 88E8056 PCI-E Gigabit Ethernet Controller");
        assert_eq!(driver_for(VENDOR_DLINK, 0x4B00), Some("sky2"));
    }

    #[test]
    fn not_ours_or_not_driven() {
        // Fibre D-Link boards: named, not driven.
        assert!(lookup(VENDOR_DLINK, 0x4B02).is_some() && !supports(VENDOR_DLINK, 0x4B02));
        // The first Yukon (skge, 88E8001 = 11ab:4320) and Marvell SATA/88SE9128.
        assert!(lookup(M, 0x4320).is_none());
        assert!(lookup(M, 0x9128).is_none());
        // The atl1c/alx IDs of another vendor with the same number.
        assert!(lookup(0x1969, 0x4364).is_none());
    }
}
