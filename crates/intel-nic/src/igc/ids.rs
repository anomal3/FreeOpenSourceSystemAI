//! The igc PCI IDs (Linux `igc_hw.h`, `igc_pci_tbl`), which part each is
//! (`igc_is_device_id_i225`/`_i226`) and the name Windows shows.

use crate::ids::VENDOR_INTEL;

/// The silicon family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    I225,
    I226,
}

impl Part {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::I225 => "I225",
            Self::I226 => "I226",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub device: u16,
    pub part: Part,
    /// Chip name for the log: `I225-V`, `I226-LM`.
    pub chip: &'static str,
    /// Fastest speed of the part (the I220-V and I221-V are 1 GbE).
    pub max_mbps: u32,
    /// No MAC address in the NVM (`*_BLANK_NVM` IDs).
    pub blank_nvm: bool,
    pub product: &'static str,
}

const fn m(device: u16, part: Part, chip: &'static str, max_mbps: u32, product: &'static str) -> Model {
    Model { device, part, chip, max_mbps, blank_nvm: false, product }
}

const fn blank(device: u16, part: Part, chip: &'static str, product: &'static str) -> Model {
    Model { device, part, chip, max_mbps: 2500, blank_nvm: true, product }
}

/// Every ID of `igc_pci_tbl` (Linux 6.12), in its order.
pub const MODELS: &[Model] = &[
    m(0x15F2, Part::I225, "I225-LM", 2500, "Intel(R) Ethernet Controller I225-LM"),
    m(0x15F3, Part::I225, "I225-V", 2500, "Intel(R) Ethernet Controller I225-V"),
    m(0x15F8, Part::I225, "I225-I", 2500, "Intel(R) Ethernet Controller I225-I"),
    m(0x15F7, Part::I225, "I220-V", 1000, "Intel(R) Ethernet Controller I220-V"),
    m(0x3100, Part::I225, "I225-K", 2500, "Intel(R) Ethernet Controller I225-K"),
    m(0x3101, Part::I225, "I225-K(2)", 2500, "Intel(R) Ethernet Controller I225-K(2)"),
    m(0x3102, Part::I226, "I226-K", 2500, "Intel(R) Ethernet Controller I226-K"),
    m(0x5502, Part::I225, "I225-LMvP", 2500, "Intel(R) Ethernet Controller I225-LMvP(2)"),
    m(0x5503, Part::I226, "I226-LMvP", 2500, "Intel(R) Ethernet Controller I226-LMvP"),
    m(0x0D9F, Part::I225, "I225-IT", 2500, "Intel(R) Ethernet Controller I225-IT"),
    m(0x125B, Part::I226, "I226-LM", 2500, "Intel(R) Ethernet Controller I226-LM"),
    m(0x125C, Part::I226, "I226-V", 2500, "Intel(R) Ethernet Controller I226-V"),
    m(0x125D, Part::I226, "I226-IT", 2500, "Intel(R) Ethernet Controller I226-IT"),
    m(0x125E, Part::I226, "I221-V", 1000, "Intel(R) Ethernet Controller I221-V"),
    blank(0x125F, Part::I226, "I226 (blank NVM)", "Intel(R) Ethernet Controller I226 (blank NVM)"),
    blank(0x15FD, Part::I225, "I225 (blank NVM)", "Intel(R) Ethernet Controller I225 (blank NVM)"),
];

/// The model of a PCI ID.
#[must_use]
pub fn lookup(vendor: u16, device: u16) -> Option<&'static Model> {
    if vendor != VENDOR_INTEL {
        return None;
    }
    MODELS.iter().find(|model| model.device == device)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_linux_igc_pci_tbl() {
        assert_eq!(MODELS.len(), 16);
        for (i, a) in MODELS.iter().enumerate() {
            for b in &MODELS[i + 1..] {
                assert_ne!(a.device, b.device, "{} / {}", a.chip, b.chip);
            }
            assert!(a.product.starts_with("Intel(R) Ethernet Controller "), "{}", a.product);
        }
        // Not igc: the I219 and the I211 belong to e1000e/igb.
        assert!(lookup(0x8086, 0x15BC).is_none() && lookup(0x8086, 0x1539).is_none());
        assert!(crate::ids::MODELS.iter().all(|m| lookup(0x8086, m.device).is_none()), "an igc ID in the e1000e/igb table");
        assert!(lookup(0x10EC, 0x15F3).is_none());
    }

    #[test]
    fn parts_as_linux_tells_them() {
        // `igc_is_device_id_i226`: I226-LM/V/K/IT.
        for id in [0x125B, 0x125C, 0x3102, 0x125D] {
            assert_eq!(lookup(0x8086, id).map(|m| m.part), Some(Part::I226), "{id:#x}");
        }
        // `igc_is_device_id_i225`: I225-LM/V/I/K/K2/LMvP/IT.
        for id in [0x15F2, 0x15F3, 0x15F8, 0x3100, 0x3101, 0x5502, 0x0D9F] {
            assert_eq!(lookup(0x8086, id).map(|m| m.part), Some(Part::I225), "{id:#x}");
        }
        let v = lookup(0x8086, 0x15F3).expect("I225-V");
        assert_eq!((v.chip, v.max_mbps, v.blank_nvm), ("I225-V", 2500, false));
        assert_eq!(lookup(0x8086, 0x125E).map(|m| m.max_mbps), Some(1000));
        assert!(lookup(0x8086, 0x15FD).is_some_and(|m| m.blank_nvm));
        assert_eq!(super::super::product(0x8086, 0x125C), Some("Intel(R) Ethernet Controller I226-V"));
        assert!(super::super::supports(0x8086, 0x15F2));
    }
}
