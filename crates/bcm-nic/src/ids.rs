//! Which card it is: the PCI device ID table of Linux `tg3`
//! (`drivers/net/ethernet/broadcom/tg3.c` `tg3_pci_tbl`, the numbers from
//! `include/linux/pci_ids.h` and `tg3.h`), re-typed: only the IDs and what
//! they are.
//!
//! The ID names the product; the register set and the work-arounds follow
//! the ASIC revision the chip reports itself (`MISC_HOST_CTRL` / the product
//! ID registers, see [`crate::chip`]), as in Linux.
//!
//! Driven are the PCI Express parts from the 5705 generation on — every
//! NetXtreme/NetLink of the Dell, HP and Lenovo desktops, laptops and
//! servers since about 2005 (5721/5751/5752/5754/5755/5761/5764/5784/5787,
//! 57780/57788, 5717/5718/5719/5720, 57765/57766, 5762, 5725/5727). Named but
//! not driven: the PCI-X generation 5700–5704 (5701/5703 need a firmware
//! patch loaded into the chip's CPU, 5700/5702/5704 bring their own list of
//! bus work-arounds), the 5714/5715/5780 server class, the fibre (SerDes)
//! variants, the 5906 (its NVRAM and reset go through an on-chip VCPU) and
//! the Altima/SysKonnect/Apple/Fujitsu boards built on the early chips.

/// Linux driver name — also the name the kernel gives the card.
pub const DRIVER: &str = "tg3";

pub const VENDOR_BROADCOM: u16 = 0x14E4;
pub const VENDOR_SYSKONNECT: u16 = 0x1148;
pub const VENDOR_ALTIMA: u16 = 0x173B;
pub const VENDOR_APPLE: u16 = 0x106B;
pub const VENDOR_FUJITSU: u16 = 0x10CF;

/// One PCI device ID.
#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub vendor: u16,
    pub device: u16,
    /// Chip name for the log: `BCM5720`.
    pub chip: &'static str,
    /// The name Windows shows in «Сетевые подключения» and Device Manager.
    pub product: &'static str,
    /// 10/100 only (`TG3_DRV_DATA_FLAG_10_100_ONLY`): the PHY must not
    /// advertise 1000BASE-T.
    pub fast_only: bool,
    /// Does the kernel run it.
    pub driven: bool,
}

const XTREME: &str = "Broadcom NetXtreme Gigabit Ethernet";
const XTREME57: &str = "Broadcom NetXtreme 57xx Gigabit Controller";
const LINK: &str = "Broadcom NetLink (TM) Gigabit Ethernet";
const LINK_FAST: &str = "Broadcom NetLink (TM) Fast Ethernet";
const XTREME_FAST: &str = "Broadcom NetXtreme Fast Ethernet";
const SERVER: &str = "Broadcom BCM5700 based Gigabit Ethernet (PCI-X)";

/// Driven Broadcom part.
const fn d(device: u16, chip: &'static str, product: &'static str) -> Model {
    Model { vendor: VENDOR_BROADCOM, device, chip, product, fast_only: false, driven: true }
}

/// Driven Broadcom 10/100 part.
const fn f(device: u16, chip: &'static str, product: &'static str) -> Model {
    Model { vendor: VENDOR_BROADCOM, device, chip, product, fast_only: true, driven: true }
}

/// Named, not driven.
const fn n(vendor: u16, device: u16, chip: &'static str, product: &'static str) -> Model {
    Model { vendor, device, chip, product, fast_only: false, driven: false }
}

const B: u16 = VENDOR_BROADCOM;

/// Every ID of `tg3_pci_tbl`. Two entries there match by subsystem as well
/// (a Lenovo 5787M and two Acer 57780 boards wired for 10/100); the kernel
/// checks those with [`fast_by_subsystem`].
pub const MODELS: &[Model] = &[
    // ---- PCI / PCI-X generation (not driven) ----
    n(B, 0x1644, "BCM5700", SERVER),            // TIGON3_5700
    n(B, 0x1645, "BCM5701", SERVER),            // TIGON3_5701 (firmware patch)
    n(B, 0x1646, "BCM5702", SERVER),            // TIGON3_5702
    n(B, 0x1647, "BCM5703", SERVER),            // TIGON3_5703 (firmware patch)
    n(B, 0x1648, "BCM5704", SERVER),            // TIGON3_5704
    n(B, 0x164D, "BCM5702FE", SERVER),          // TIGON3_5702FE
    n(B, 0x16A6, "BCM5702X", SERVER),           // TIGON3_5702X
    n(B, 0x16A7, "BCM5703X", SERVER),           // TIGON3_5703X
    n(B, 0x16A8, "BCM5704S", SERVER),           // TIGON3_5704S (SerDes)
    n(B, 0x1649, "BCM5704S", SERVER),           // TIGON3_5704S_2 (SerDes)
    n(B, 0x16C6, "BCM5702A3", SERVER),          // TIGON3_5702A3
    n(B, 0x16C7, "BCM5703A3", SERVER),          // TIGON3_5703A3
    // ---- 5705 class (PCI) ----
    d(0x1653, "BCM5705", XTREME),               // TIGON3_5705
    d(0x1654, "BCM5705", XTREME),               // TIGON3_5705_2
    d(0x165D, "BCM5705M", XTREME),              // TIGON3_5705M
    d(0x165E, "BCM5705M", XTREME),              // TIGON3_5705M_2
    f(0x166E, "BCM5705F", XTREME_FAST),         // TIGON3_5705F
    d(0x1696, "BCM5782", XTREME),               // TIGON3_5782
    d(0x169C, "BCM5788", LINK),                 // TIGON3_5788
    d(0x169D, "BCM5789", XTREME),               // TIGON3_5789
    f(0x170D, "BCM5901", XTREME_FAST),          // TIGON3_5901
    f(0x170E, "BCM5901", XTREME_FAST),          // TIGON3_5901_2
    // ---- 5750 class (PCI Express) ----
    d(0x1659, "BCM5721", XTREME57),             // TIGON3_5721
    d(0x165A, "BCM5722", XTREME57),             // TIGON3_5722
    d(0x1676, "BCM5750", XTREME57),             // TIGON3_5750
    d(0x1677, "BCM5751", XTREME57),             // TIGON3_5751
    d(0x167D, "BCM5751M", XTREME57),            // TIGON3_5751M
    f(0x167E, "BCM5751F", XTREME_FAST),         // TIGON3_5751F
    d(0x1600, "BCM5752", XTREME57),             // TIGON3_5752
    d(0x1601, "BCM5752M", XTREME57),            // TIGON3_5752M
    d(0x16F7, "BCM5753", XTREME57),             // TIGON3_5753
    d(0x16FD, "BCM5753M", XTREME57),            // TIGON3_5753M
    f(0x16FE, "BCM5753F", XTREME_FAST),         // TIGON3_5753F
    d(0x167A, "BCM5754", XTREME57),             // TIGON3_5754
    d(0x1672, "BCM5754M", XTREME57),            // TIGON3_5754M
    d(0x167B, "BCM5755", XTREME57),             // TIGON3_5755
    d(0x1673, "BCM5755M", XTREME57),            // TIGON3_5755M
    d(0x1674, "BCM5756", XTREME57),             // TIGON3_5756
    d(0x169A, "BCM5786", XTREME57),             // TIGON3_5786
    d(0x169B, "BCM5787", XTREME57),             // TIGON3_5787
    d(0x1693, "BCM5787M", LINK),                // TIGON3_5787M
    f(0x167F, "BCM5787F", LINK_FAST),           // TIGON3_5787F
    // ---- 5780 server class (not driven) ----
    n(B, 0x1668, "BCM5714", XTREME),            // TIGON3_5714
    n(B, 0x1669, "BCM5714S", XTREME),           // TIGON3_5714S
    n(B, 0x1678, "BCM5715", XTREME),            // TIGON3_5715
    n(B, 0x1679, "BCM5715S", XTREME),           // TIGON3_5715S
    n(B, 0x166A, "BCM5780", XTREME),            // TIGON3_5780
    n(B, 0x166B, "BCM5780S", XTREME),           // TIGON3_5780S
    d(0x16DD, "BCM5781", XTREME57),             // TIGON3_5781
    // ---- 5906: VCPU (not driven) ----
    n(B, 0x1712, "BCM5906", LINK_FAST),         // TIGON3_5906
    n(B, 0x1713, "BCM5906M", LINK_FAST),        // TIGON3_5906M
    // ---- 5784/5761/5785 generation ----
    d(0x1698, "BCM5784M", LINK),                // TIGON3_5784
    d(0x1684, "BCM5764M", LINK),                // TIGON3_5764
    d(0x165B, "BCM5723", XTREME),               // TIGON3_5723
    d(0x1681, "BCM5761", XTREME),               // TIGON3_5761
    d(0x1680, "BCM5761E", XTREME),              // TIGON3_5761E
    d(0x1688, "BCM5761S", XTREME),              // TIGON3_5761S
    d(0x1689, "BCM5761SE", XTREME),             // TIGON3_5761SE
    d(0x1699, "BCM5785", LINK),                 // TIGON3_5785_G
    f(0x16A0, "BCM5785", LINK_FAST),            // TIGON3_5785_F
    // ---- 57780 generation (laptops) ----
    d(0x1692, "BCM57780", LINK),                // TIGON3_57780
    d(0x1690, "BCM57760", XTREME),              // TIGON3_57760
    f(0x1694, "BCM57790", LINK_FAST),           // TIGON3_57790
    d(0x1691, "BCM57788", LINK),                // TIGON3_57788
    // ---- 5717 generation (servers, desktops) ----
    d(0x1655, "BCM5717", XTREME),               // TIGON3_5717
    d(0x1665, "BCM5717", XTREME),               // TIGON3_5717_C
    d(0x1656, "BCM5718", XTREME),               // TIGON3_5718
    d(0x1657, "BCM5719", XTREME),               // TIGON3_5719
    d(0x165F, "BCM5720", XTREME),               // TIGON3_5720
    // ---- 57765 generation ----
    d(0x16B1, "BCM57781", LINK),                // TIGON3_57781
    d(0x16B5, "BCM57785", LINK),                // TIGON3_57785
    d(0x16B0, "BCM57761", XTREME),              // TIGON3_57761
    d(0x16B4, "BCM57765", XTREME),              // TIGON3_57765
    f(0x16B2, "BCM57791", LINK_FAST),           // TIGON3_57791
    f(0x16B6, "BCM57795", LINK_FAST),           // TIGON3_57795
    d(0x1682, "BCM57762", XTREME),              // TIGON3_57762
    d(0x1686, "BCM57766", XTREME),              // TIGON3_57766
    d(0x16B3, "BCM57786", LINK),                // TIGON3_57786
    d(0x16B7, "BCM57782", LINK),                // TIGON3_57782
    // ---- 5762 generation ----
    d(0x1687, "BCM5762", XTREME),               // TIGON3_5762
    d(0x1643, "BCM5725", XTREME),               // TIGON3_5725
    d(0x16F3, "BCM5727", XTREME),               // TIGON3_5727
    d(0x1642, "BCM57764", XTREME),              // TIGON3_57764
    d(0x1683, "BCM57767", XTREME),              // TIGON3_57767
    d(0x1641, "BCM57787", LINK),                // TIGON3_57787
    // ---- boards of other vendors on the early chips (not driven) ----
    n(VENDOR_SYSKONNECT, 0x4400, "BCM5700", "SysKonnect SK-9Dxx Gigabit Ethernet"), // SYSKONNECT_9DXX
    n(VENDOR_SYSKONNECT, 0x4500, "BCM5700", "SysKonnect SK-9Mxx Gigabit Ethernet"), // SYSKONNECT_9MXX
    n(VENDOR_ALTIMA, 0x03E8, "AC1000", "Altima AC1000 Gigabit Ethernet"),           // ALTIMA_AC1000
    n(VENDOR_ALTIMA, 0x03E9, "AC1001", "Altima AC1001 Gigabit Ethernet"),           // ALTIMA_AC1001
    n(VENDOR_ALTIMA, 0x03EB, "AC1003", "Altima AC1003 Gigabit Ethernet"),           // ALTIMA_AC1003
    n(VENDOR_ALTIMA, 0x03EA, "AC9100", "Altima AC9100 Gigabit Ethernet"),           // ALTIMA_AC9100
    n(VENDOR_APPLE, 0x1645, "BCM5701", "Apple Gigabit Ethernet"),                   // APPLE_TIGON3
    n(VENDOR_FUJITSU, 0x11A2, "BCM5703", "Fujitsu 1000BASE-SX"),                    // BCM5703SKHB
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

/// The two `PCI_DEVICE_SUB` entries of `tg3_pci_tbl`: boards that wire a
/// gigabit chip for 10/100 only (Lenovo 5787M `17aa:3056`, Acer 57780
/// `1025:0601`/`1025:0612`).
#[must_use]
pub fn fast_by_subsystem(device: u16, sub_vendor: u16, sub_device: u16) -> bool {
    matches!((device, sub_vendor, sub_device), (0x1693, 0x17AA, 0x3056) | (0x1692, 0x1025, 0x0601 | 0x0612))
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
            assert!(model.chip.starts_with("BCM") || model.vendor != VENDOR_BROADCOM, "{}", model.chip);
        }
        // tg3_pci_tbl has 93 distinct vendor:device pairs.
        assert_eq!(MODELS.len(), 93);
    }

    #[test]
    fn common_cards() {
        // Dell OptiPlex/PowerEdge, HP ProDesk/ProLiant, Lenovo ThinkCentre.
        for (id, chip) in [(0x165F, "BCM5720"), (0x1657, "BCM5719"), (0x1655, "BCM5717"), (0x1687, "BCM5762"), (0x1692, "BCM57780"), (0x16B3, "BCM57786"), (0x1681, "BCM5761"), (0x1677, "BCM5751"), (0x1698, "BCM5784M")] {
            let model = lookup(VENDOR_BROADCOM, id).unwrap();
            assert_eq!(model.chip, chip);
            assert!(model.driven, "{chip}");
            assert_eq!(driver_for(VENDOR_BROADCOM, id), Some("tg3"));
        }
        assert_eq!(lookup(0x14E4, 0x165F).unwrap().product, "Broadcom NetXtreme Gigabit Ethernet");
        assert_eq!(lookup(0x14E4, 0x1692).unwrap().product, "Broadcom NetLink (TM) Gigabit Ethernet");
    }

    #[test]
    fn not_driven() {
        // 5701/5703 need the firmware patch; the PCI-X era, 5780 class, 5906, SerDes.
        for id in [0x1645, 0x1647, 0x1644, 0x1648, 0x16A8, 0x1668, 0x166A, 0x1712, 0x1713] {
            assert!(!supports(VENDOR_BROADCOM, id), "{id:#06x}");
            assert!(lookup(VENDOR_BROADCOM, id).is_some());
        }
        assert!(!supports(VENDOR_APPLE, 0x1645));
        assert!(!supports(VENDOR_ALTIMA, 0x03E8));
        // Not tg3 at all: the bnx2 5706 and Broadcom Wi-Fi.
        assert!(lookup(VENDOR_BROADCOM, 0x164A).is_none());
        assert!(lookup(VENDOR_BROADCOM, 0x43A0).is_none());
        // The same device number of another vendor.
        assert!(lookup(0x8086, 0x165F).is_none());
    }

    #[test]
    fn ten_hundred_only() {
        assert!(lookup(B, 0x1694).unwrap().fast_only);
        assert!(lookup(B, 0x16A0).unwrap().fast_only);
        assert!(!lookup(B, 0x1699).unwrap().fast_only);
        assert!(fast_by_subsystem(0x1693, 0x17AA, 0x3056));
        assert!(fast_by_subsystem(0x1692, 0x1025, 0x0612));
        assert!(!fast_by_subsystem(0x1692, 0x1025, 0x0600));
        assert!(!fast_by_subsystem(0x1693, 0x1028, 0x3056));
    }
}
