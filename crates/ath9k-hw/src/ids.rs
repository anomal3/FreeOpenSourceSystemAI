//! PCI identifiers of the ath9k chips and the names Windows shows for them
//! in «Диспетчер устройств» (Linux `pci.c` `ath_pci_id_table`, `hw.h`
//! `AR*_DEVID_*`).

/// Atheros / Qualcomm Atheros.
pub const VENDOR_ATHEROS: u16 = 0x168c;

/// Generation of the MAC/baseband, which decides the code path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// AR5416/AR5418 (MAC with an external AR2133/AR5133 radio).
    Ar5008,
    /// AR9160 (PCI).
    Ar9001,
    /// AR9280/AR9220, AR9285, AR2427, AR9287 — single-chip, this driver.
    Ar9002,
    /// AR9380/AR9580, AR9485, AR9462, AR9565, AR1111 — EDMA descriptors.
    Ar9003,
}

/// One entry of the table.
#[derive(Clone, Copy, Debug)]
pub struct Id {
    pub device: u16,
    pub chip: &'static str,
    pub family: Family,
    /// What Windows calls it.
    pub product: &'static str,
}

/// Every PCI/PCIe ath9k chip Linux drives.
pub const IDS: &[Id] = &[
    Id { device: 0x0023, chip: "AR5416", family: Family::Ar5008, product: "Atheros AR5416 Wireless Network Adapter" },
    Id { device: 0x0024, chip: "AR5418", family: Family::Ar5008, product: "Atheros AR5418 Wireless Network Adapter" },
    Id { device: 0x0027, chip: "AR9160", family: Family::Ar9001, product: "Atheros AR9160 Wireless Network Adapter" },
    Id { device: 0x0029, chip: "AR9220", family: Family::Ar9002, product: "Atheros AR922X Wireless Network Adapter" },
    Id { device: 0x002a, chip: "AR9280", family: Family::Ar9002, product: "Qualcomm Atheros AR9280 Wireless Network Adapter" },
    Id { device: 0x002b, chip: "AR9285", family: Family::Ar9002, product: "Qualcomm Atheros AR9285 Wireless Network Adapter" },
    Id { device: 0x002c, chip: "AR2427", family: Family::Ar9002, product: "Qualcomm Atheros AR2427 Wireless Network Adapter" },
    Id { device: 0x002d, chip: "AR9287", family: Family::Ar9002, product: "Qualcomm Atheros AR9287 Wireless Network Adapter" },
    Id { device: 0x002e, chip: "AR9287", family: Family::Ar9002, product: "Qualcomm Atheros AR9287 Wireless Network Adapter" },
    Id { device: 0x0030, chip: "AR9380", family: Family::Ar9003, product: "Qualcomm Atheros AR938x Wireless Network Adapter" },
    Id { device: 0x0032, chip: "AR9485", family: Family::Ar9003, product: "Qualcomm Atheros AR9485WB-EG Wireless Network Adapter" },
    Id { device: 0x0033, chip: "AR9580", family: Family::Ar9003, product: "Qualcomm Atheros AR9580 Wireless Network Adapter" },
    Id { device: 0x0034, chip: "AR9462", family: Family::Ar9003, product: "Qualcomm Atheros AR9462 Wireless Network Adapter" },
    Id { device: 0x0036, chip: "AR9565", family: Family::Ar9003, product: "Qualcomm Atheros AR956x Wireless Network Adapter" },
    Id { device: 0x0037, chip: "AR1111", family: Family::Ar9003, product: "Qualcomm Atheros AR1111 WB-EG Wireless Network Adapter" },
];

/// The table entry of a device ID.
#[must_use]
pub fn lookup(device: u16) -> Option<&'static Id> {
    IDS.iter().find(|id| id.device == device)
}

/// Product name as Windows shows it.
#[must_use]
pub fn product(device: u16) -> Option<&'static str> {
    lookup(device).map(|id| id.product)
}

/// An ath9k chip at all (any family).
#[must_use]
pub fn is_ath9k(vendor: u16, device: u16) -> bool {
    vendor == VENDOR_ATHEROS && lookup(device).is_some()
}

/// A chip this crate drives (AR9002).
#[must_use]
pub fn supported(vendor: u16, device: u16) -> bool {
    vendor == VENDOR_ATHEROS && lookup(device).is_some_and(|id| id.family == Family::Ar9002)
}
