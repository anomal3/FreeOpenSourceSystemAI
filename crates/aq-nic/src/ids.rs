//! Which card it is: the PCI device ID table of Linux `atlantic`
//! (`aq_pci_func.c` `aq_pci_tbl` and `hw_atl_boards`, the numbers from
//! `aq_common.h`), re-typed: only the IDs and what they are.
//!
//! Two hardware generations with two firmware interfaces:
//! * **A1** (`hw_atl`, Atlantic): AQC100 (SFP+), AQC107 (10G), AQC108 (5G),
//!   AQC109 (2.5G), AQC111/AQC112 (5G/2.5G) and their "S" variants. Silicon
//!   revision B0/B1; the A0 engineering silicon (only behind the early IDs
//!   `0001`/`D1xx`) is refused at run time. Firmware 1.x/2.x/3.x through the
//!   mailbox and scratch-pad registers.
//! * **A2** (`hw_atl2`, Antigua): AQC113/AQC113C/AQC113CS/AQC113CA, AQC114CS,
//!   AQC115C (2.5G), AQC116C (1G). Firmware talks through shared-memory
//!   "interface" buffers.

/// Linux driver name — also the name the kernel gives the card.
pub const DRIVER: &str = "atlantic";

pub const VENDOR_AQUANTIA: u16 = 0x1D6A;

/// Hardware generation (= firmware interface).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gen {
    /// Atlantic, `hw_atl` (A0/B0/B1 silicon).
    A1,
    /// Antigua, `hw_atl2`.
    A2,
}

/// One PCI device ID.
#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub device: u16,
    pub generation: Gen,
    /// Chip name for the log: `AQC107`.
    pub chip: &'static str,
    /// The name Windows shows in «Сетевые подключения» and Device Manager.
    pub product: &'static str,
    /// Fastest rate in Mbit/s (`link_speed_msk` of its caps).
    pub max_mbps: u32,
    /// SFP+ cage instead of a copper port (AQC100).
    pub sfp: bool,
}

const fn a1(device: u16, chip: &'static str, product: &'static str, max_mbps: u32) -> Model {
    Model { device, generation: Gen::A1, chip, product, max_mbps, sfp: false }
}

const fn a2(device: u16, chip: &'static str, product: &'static str, max_mbps: u32) -> Model {
    Model { device, generation: Gen::A2, chip, product, max_mbps, sfp: false }
}

const fn sfp(device: u16, chip: &'static str) -> Model {
    Model { device, generation: Gen::A1, chip, product: "Marvell AQtion 10Gbit SFP+ Network Adapter", max_mbps: 10_000, sfp: true }
}

const G10: &str = "Marvell AQtion 10Gbit Network Adapter";
const G5: &str = "Marvell AQtion 5Gbit Network Adapter";
const G2: &str = "Marvell AQtion 2.5Gbit Network Adapter";
const G1: &str = "Marvell AQtion 1Gbit Network Adapter";

/// Every ID of `aq_pci_tbl`.
pub const MODELS: &[Model] = &[
    a1(0x0001, "AQC107", G10, 10_000), // AQ_DEVICE_ID_0001 (early boards)
    sfp(0xD100, "AQC100"),             // AQ_DEVICE_ID_D100
    a1(0xD107, "AQC107", G10, 10_000), // AQ_DEVICE_ID_D107
    a1(0xD108, "AQC108", G5, 5_000),   // AQ_DEVICE_ID_D108
    a1(0xD109, "AQC109", G2, 2_500),   // AQ_DEVICE_ID_D109
    sfp(0x00B1, "AQC100"),             // AQ_DEVICE_ID_AQC100
    a1(0x07B1, "AQC107", G10, 10_000), // AQ_DEVICE_ID_AQC107
    a1(0x08B1, "AQC108", G5, 5_000),   // AQ_DEVICE_ID_AQC108
    a1(0x09B1, "AQC109", G2, 2_500),   // AQ_DEVICE_ID_AQC109
    a1(0x11B1, "AQC111", G5, 5_000),   // AQ_DEVICE_ID_AQC111
    a1(0x12B1, "AQC112", G2, 2_500),   // AQ_DEVICE_ID_AQC112
    sfp(0x80B1, "AQC100S"),            // AQ_DEVICE_ID_AQC100S
    a1(0x87B1, "AQC107S", G10, 10_000), // AQ_DEVICE_ID_AQC107S
    a1(0x88B1, "AQC108S", G5, 5_000),  // AQ_DEVICE_ID_AQC108S
    a1(0x89B1, "AQC109S", G2, 2_500),  // AQ_DEVICE_ID_AQC109S
    a1(0x91B1, "AQC111S", G5, 5_000),  // AQ_DEVICE_ID_AQC111S
    a1(0x92B1, "AQC112S", G2, 2_500),  // AQ_DEVICE_ID_AQC112S
    a2(0x00C0, "AQC113", G10, 10_000), // AQ_DEVICE_ID_AQC113DEV
    a2(0x94C0, "AQC113CS", G10, 10_000), // AQ_DEVICE_ID_AQC113CS
    a2(0x93C0, "AQC114CS", G5, 5_000), // AQ_DEVICE_ID_AQC114CS
    a2(0x04C0, "AQC113", G10, 10_000), // AQ_DEVICE_ID_AQC113
    a2(0x14C0, "AQC113C", G10, 10_000), // AQ_DEVICE_ID_AQC113C
    a2(0x12C0, "AQC115C", G2, 2_500),  // AQ_DEVICE_ID_AQC115C
    a2(0x34C0, "AQC113CA", G10, 10_000), // AQ_DEVICE_ID_AQC113CA
    a2(0x11C0, "AQC116C", G1, 1_000),  // AQ_DEVICE_ID_AQC116C
];

/// The model of a PCI ID of the table.
#[must_use]
pub fn lookup(vendor: u16, device: u16) -> Option<&'static Model> {
    if vendor != VENDOR_AQUANTIA {
        return None;
    }
    MODELS.iter().find(|model| model.device == device)
}

/// Does the kernel run this card (device list, probe). Every ID is; the A0
/// silicon is told apart only at run time.
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    lookup(vendor, device).is_some()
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
            assert!(seen.insert(model.device), "{:04x} twice", model.device);
        }
        assert_eq!(MODELS.len(), 25);
    }

    #[test]
    fn common_cards() {
        let aqc107 = lookup(VENDOR_AQUANTIA, 0x07B1).unwrap();
        assert_eq!((aqc107.chip, aqc107.generation, aqc107.max_mbps), ("AQC107", Gen::A1, 10_000));
        assert_eq!(aqc107.product, "Marvell AQtion 10Gbit Network Adapter");
        let aqc113 = lookup(VENDOR_AQUANTIA, 0x14C0).unwrap();
        assert_eq!((aqc113.chip, aqc113.generation), ("AQC113C", Gen::A2));
        assert_eq!(lookup(VENDOR_AQUANTIA, 0x12C0).unwrap().max_mbps, 2_500);
        assert!(lookup(VENDOR_AQUANTIA, 0x00B1).unwrap().sfp);
        assert_eq!(driver_for(VENDOR_AQUANTIA, 0x04C0), Some("atlantic"));
        assert!(lookup(0x8086, 0x07B1).is_none());
        assert!(lookup(VENDOR_AQUANTIA, 0x1234).is_none());
    }
}
