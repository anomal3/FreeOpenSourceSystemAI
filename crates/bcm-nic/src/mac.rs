//! The hardware address: where the bootcode leaves it and how the MAC
//! address registers hold it (`tg3_get_device_address`,
//! `__tg3_set_one_mac_addr`).

/// The signature the bootcode puts above the address in the SRAM mailbox.
pub const SRAM_SIGNATURE: u32 = 0x484b;

/// Unicast, not all zeros or all ones.
#[must_use]
pub fn valid(mac: &[u8; 6]) -> bool {
    *mac != [0; 6] && *mac != [0xff; 6] && mac[0] & 1 == 0
}

/// The address from `NIC_SRAM_MAC_ADDR_HIGH/LOW_MBOX`, if the bootcode
/// signed it.
#[must_use]
pub fn from_sram(high: u32, low: u32) -> Option<[u8; 6]> {
    if high >> 16 != SRAM_SIGNATURE {
        return None;
    }
    let [_, _, a0, a1] = high.to_be_bytes();
    let [a2, a3, a4, a5] = low.to_be_bytes();
    let mac = [a0, a1, a2, a3, a4, a5];
    valid(&mac).then_some(mac)
}

/// The address in `MAC_ADDR_0_HIGH/LOW` (what the bootcode programmed).
#[must_use]
pub fn from_registers(high: u32, low: u32) -> Option<[u8; 6]> {
    let [_, _, a0, a1] = high.to_be_bytes();
    let [a2, a3, a4, a5] = low.to_be_bytes();
    let mac = [a0, a1, a2, a3, a4, a5];
    valid(&mac).then_some(mac)
}

/// (`MAC_ADDR_n_HIGH`, `MAC_ADDR_n_LOW`) words of an address.
#[must_use]
pub const fn registers(mac: [u8; 6]) -> (u32, u32) {
    (
        u32::from_be_bytes([0, 0, mac[0], mac[1]]),
        u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]),
    )
}

/// `MAC_TX_BACKOFF_SEED`: the byte sum of the address.
#[must_use]
pub const fn backoff_seed(mac: [u8; 6]) -> u32 {
    (mac[0] as u32 + mac[1] as u32 + mac[2] as u32 + mac[3] as u32 + mac[4] as u32 + mac[5] as u32) & 0x3ff
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sram_mailbox() {
        assert_eq!(from_sram(0x484b_0010, 0x18ab_cdef), Some([0x00, 0x10, 0x18, 0xab, 0xcd, 0xef]));
        assert_eq!(from_sram(0x0000_0010, 0x18ab_cdef), None);
        assert_eq!(from_sram(0x484b_0100, 0x0000_0000), None); // multicast bit
        assert_eq!(from_sram(0x484b_0000, 0), None);
    }

    #[test]
    fn registers_round_trip() {
        let mac = [0xb8, 0x2a, 0x72, 0x01, 0x02, 0x03];
        let (hi, lo) = registers(mac);
        assert_eq!((hi, lo), (0x0000_b82a, 0x7201_0203));
        assert_eq!(from_registers(hi, lo), Some(mac));
        assert_eq!(from_registers(0xffff, 0xffff_ffff), None);
        assert_eq!(backoff_seed(mac), (0xb8 + 0x2a + 0x72 + 1 + 2 + 3) & 0x3ff);
    }
}
