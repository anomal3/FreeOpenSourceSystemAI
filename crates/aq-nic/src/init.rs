//! Values of the hardware init (`hw_atl_b0_hw_init`, `hw_atl2_hw_init`)
//! for the one configuration the driver runs: one queue pair (ring 0), one
//! traffic class, one interrupt vector (0) for receive, transmit and link.

use crate::ids::Gen;

/// Packet buffer sizes in KiB for TC 0 (`HW_ATL_B0_TXBUF_MAX`/`RXBUF_MAX`,
/// `HW_ATL2_*`): with one TC it gets all of it.
#[must_use]
pub const fn buffers_kib(generation: Gen) -> (u32, u32) {
    match generation {
        Gen::A1 => (160, 320),
        Gen::A2 => (128, 192),
    }
}

/// High/low watermarks of a packet buffer in 32-byte units
/// (`hw_atl_b0_hw_qos_set`: 66 % and 50 %).
#[must_use]
pub const fn thresholds(kib: u32) -> (u32, u32) {
    ((kib * (1024 / 32) * 66) / 100, (kib * (1024 / 32) * 50) / 100)
}

/// Interrupt mode for `INTR_GLB_CTL` (`aq_hw_atl_igcr_table_`, one vector).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrqMode {
    None,
    Intx,
    Msi,
    Msix,
}

#[must_use]
pub const fn igcr(mode: IrqMode) -> u32 {
    match mode {
        IrqMode::None => 0x2000_0000,
        IrqMode::Intx => 0x2000_0080,
        IrqMode::Msi => 0x2000_0021,
        IrqMode::Msix => 0x2000_0022,
    }
}

/// `ITR_IMR` word of rings 0/1: ring 0 receive and transmit on `vector`,
/// ring 1 unmapped.
#[must_use]
pub const fn ring0_irq_map(vector: u32) -> u32 {
    (1 << 31) | ((vector & 0x1F) << 24) | (1 << 15) | ((vector & 0x1F) << 8)
}

/// `GEN_INTR_MAP(0)`: the error causes to vector `HW_ATL_B0_ERR_INT` (8),
/// enabled — as Linux, though 8 is never unmasked here.
pub const GEN_MAP0_ERRORS: u32 = (8 << 0x18) | (1 << 0x1F) | (8 << 0x10) | (1 << 0x17);

/// `GEN_INTR_MAP(3)`: the link cause to `vector`, enabled.
#[must_use]
pub const fn link_irq_map(vector: u32) -> u32 {
    (1 << 7) | (vector & 0x1F)
}

/// Interrupt moderation word (`hw_atl_b0_hw_interrupt_moderation_set`, ON):
/// enable bit 1, minimum timer 15:8, maximum 24:16, both in 2 µs units.
#[must_use]
pub const fn moderation(min_us: u32, max_us: u32) -> u32 {
    let min = if min_us / 2 > 0xFF { 0xFF } else { min_us / 2 };
    let max = if max_us / 2 > 0x1FF { 0x1FF } else { max_us / 2 };
    2 | (min << 8) | (max << 16)
}

/// Unicast filter words for a station address (`hw_atl_b0_hw_mac_addr_set`):
/// low = bytes 2..6, high = bytes 0..2.
#[must_use]
pub const fn mac_filter_words(mac: &[u8; 6]) -> (u32, u32) {
    let low = ((mac[2] as u32) << 24) | ((mac[3] as u32) << 16) | ((mac[4] as u32) << 8) | mac[5] as u32;
    let high = ((mac[0] as u32) << 8) | mac[1] as u32;
    (low, high)
}

/// Inverse of [`mac_filter_words`] (A2 fallback: the address the firmware
/// already programmed into filter 0).
#[must_use]
pub const fn mac_from_filter(low: u32, high: u32) -> [u8; 6] {
    [(high >> 8) as u8, high as u8, (low >> 24) as u8, (low >> 16) as u8, (low >> 8) as u8, low as u8]
}

/// `PCI_CONTROL6` with DMA read requests limited to 2 KiB (A1).
#[must_use]
pub const fn pci_control6(old: u32) -> u32 {
    (old & !0x707) | 0x404
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qos() {
        assert_eq!(buffers_kib(Gen::A1), (160, 320));
        assert_eq!(thresholds(160), (3379, 2560));
        assert_eq!(thresholds(320), (6758, 5120));
        // Fit the 13/14-bit fields.
        assert!(thresholds(320).0 < 0x3FFF && thresholds(160).0 < 0x1FFF);
        assert_eq!(thresholds(192), (4055, 3072));
    }

    #[test]
    fn interrupts() {
        assert_eq!(igcr(IrqMode::Msi), 0x2000_0021);
        assert_eq!(ring0_irq_map(0), 0x8000_8000);
        assert_eq!(ring0_irq_map(2), 0x8200_8200);
        assert_eq!(GEN_MAP0_ERRORS, 0x8888_0000);
        assert_eq!(link_irq_map(0), 0x80);
        assert_eq!(moderation(32, 128), 0x0040_1002);
        assert_eq!(moderation(10_000, 10_000), 0x01FF_FF02);
    }

    #[test]
    fn addresses() {
        let mac = [0x00, 0x17, 0xB6, 0x01, 0x02, 0x03];
        assert_eq!(mac_filter_words(&mac), (0xB601_0203, 0x0017));
        assert_eq!(mac_from_filter(0xB601_0203, 0x8001_0017 & 0xFFFF), mac);
        assert_eq!(pci_control6(0xFFFF_FFFF), 0xFFFF_FCFC | 0x404);
    }
}
