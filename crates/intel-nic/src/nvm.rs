//! The NVM of the chipset MACs from Sunrise Point on (I219): the GbE region
//! of the board's SPI flash, read through the flash registers in BAR0 at
//! `0xE000` with 32-bit cycles (`e1000_read_nvm_spt`,
//! `e1000_read_flash_data32_ich8lan`, `e1000_valid_nvm_bank_detect_ich8lan`).
//! Older chipsets (ICH8–LPT) have a separate flash BAR and 8/16-bit cycles;
//! they are not read.
//!
//! What the driver needs from it: the factory address (words 0–2) when the
//! receive address register is empty, the checksum as a health sign, and the
//! PHY "extended configuration" the driver must write after a PHY reset
//! (`e1000_sw_lcd_config_ich8lan`).
//!
//! Sources: Linux `e1000e/ich8lan.c`, `ich8lan.h`, `defines.h`; numbers only.

/// Offset of the flash registers in BAR0 (`E1000_FLASH_BASE_ADDR`).
pub const FLASH_BASE: usize = 0xE000;
/// Hardware sequencing status (low 16 bits) and control (high 16 bits on SPT+).
pub const HSFSTS: usize = 0x0004;
pub const FADDR: usize = 0x0008;
pub const FDATA0: usize = 0x0010;

// HSFSTS
pub const HSFSTS_FLCDONE: u16 = 1 << 0;
pub const HSFSTS_FLCERR: u16 = 1 << 1;
pub const HSFSTS_DAEL: u16 = 1 << 2;
pub const HSFSTS_FLCINPROG: u16 = 1 << 5;
pub const HSFSTS_FLDESVALID: u16 = 1 << 14;
// HSFCTL
pub const HSFCTL_FLCGO: u16 = 1 << 0;
pub const HSFCTL_FLCYCLE_MASK: u16 = 3 << 1;
pub const HSFCTL_FLDBCOUNT_MASK: u16 = 0x3F << 8;
/// Read cycle of four bytes (`fldbcount = sizeof(u32) - 1`, `ICH_CYCLE_READ`).
pub const HSFCTL_READ_DWORD: u16 = 3 << 8;
pub const LINEAR_ADDR_MASK: u32 = 0x00FF_FFFF;
/// Linux retries a failed cycle this many times.
pub const CYCLE_REPEAT: u32 = 10;

/// Words of the shadow RAM (`E1000_ICH8_SHADOW_RAM_WORDS`).
pub const WORDS: u16 = 2048;
/// Signature word: bits 15:14 = `10` in the valid bank.
pub const SIG_WORD: u32 = 0x13;
pub const CHECKSUM_WORDS: u16 = 0x40;
pub const CHECKSUM_SUM: u16 = 0xBABA;

/// The control half of `HSFSTS` for a dword read, from its current value.
#[must_use]
pub const fn read_ctrl(current: u16) -> u16 {
    (current & !(HSFCTL_FLDBCOUNT_MASK | HSFCTL_FLCYCLE_MASK | HSFCTL_FLCGO)) | HSFCTL_READ_DWORD
}

/// Size of one NVM bank in 16-bit words from `STRAP` (SPT+:
/// `((STRAP >> 1 & 0x1F) + 1) * 4096` bytes for both banks).
#[must_use]
pub const fn bank_words(strap: u32) -> u32 {
    let bytes = (((strap >> 1) & 0x1F) + 1) * 4096;
    bytes / 2 / 2
}

/// Does the dword holding words `0x12`/`0x13` mark a valid bank (bits 15:14
/// of word `0x13` = `10`; Linux takes byte `0xFF00` of the dword read at
/// word `0x13`, which is the high byte of that word).
#[must_use]
pub const fn bank_valid(dword_at_sig: u32) -> bool {
    let sig_byte = ((dword_at_sig >> 8) & 0xFF) as u8;
    sig_byte & 0xC0 == 0x80
}

/// Checksum over words `0..0x40`.
#[must_use]
pub fn checksum_ok(words: &[u16]) -> bool {
    words.len() >= CHECKSUM_WORDS as usize
        && words[..CHECKSUM_WORDS as usize].iter().fold(0u16, |sum, w| sum.wrapping_add(*w)) == CHECKSUM_SUM
}

/// The factory address from words 0–2.
#[must_use]
pub const fn mac_from_words(w: [u16; 3]) -> [u8; 6] {
    let a = w[0].to_le_bytes();
    let b = w[1].to_le_bytes();
    let c = w[2].to_le_bytes();
    [a[0], a[1], b[0], b[1], c[0], c[1]]
}

/// One entry of the PHY extended configuration region: a word pair
/// `(data, address)`. Address `0x1F` (IGP page select) sets the page for the
/// following entries (its data is `page << 5`), anything else is a write of
/// `data` to `PHY_REG(page, address & 0x1F)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LcdEntry {
    Page(u16),
    Write { page: u16, reg: u8, data: u16 },
}

/// Decode the extended configuration region (`e1000_sw_lcd_config_ich8lan`):
/// `pairs` as read, `(data, address)`.
pub fn lcd_entries(pairs: impl IntoIterator<Item = (u16, u16)>) -> impl Iterator<Item = LcdEntry> {
    let mut page_select: u16 = 0;
    pairs.into_iter().map(move |(data, addr)| {
        if addr == crate::phy::PAGE_SELECT as u16 {
            page_select = data;
            LcdEntry::Page(data)
        } else {
            // Linux: `reg_addr &= PHY_REG_MASK; reg_addr |= phy_page;` —
            // the page select value is already `page << 5`.
            let offset = (addr & 0x1F) | page_select;
            LcdEntry::Write { page: offset >> 5, reg: (offset & 0x1F) as u8, data }
        }
    })
}

/// Where the extended configuration region lies: `(first word, entries)`
/// from `EXTCNF_CTRL` and `EXTCNF_SIZE`; `None` — empty.
#[must_use]
pub const fn lcd_region(extcnf_ctrl: u32, extcnf_size: u32) -> Option<(u16, u16)> {
    let size = (extcnf_size & 0x00FF_0000) >> 16;
    if size == 0 {
        return None;
    }
    let base_dwords = (extcnf_ctrl & 0x0FFF_0000) >> 16;
    Some(((base_dwords << 1) as u16, size as u16))
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    #[test]
    fn strap_sizes() {
        // STRAP NVMS field 0 -> 4 KiB total, 2 KiB a bank, 1024 words.
        assert_eq!(bank_words(0), 1024);
        // Field 7 (bits 5:1 = 7): 32 KiB total, 8192 words a bank.
        assert_eq!(bank_words(7 << 1), 8192);
    }

    #[test]
    fn signature() {
        // Word 0x13 = 0x8xxx: high byte 0x80..0xBF is valid.
        assert!(bank_valid(0x0000_8000));
        assert!(bank_valid(0x1234_BF00));
        assert!(!bank_valid(0x0000_C000));
        assert!(!bank_valid(0x0000_FF00));
        assert!(!bank_valid(0));
    }

    #[test]
    fn read_cycle_word() {
        assert_eq!(read_ctrl(0), 0x0300);
        // A stale "go" and cycle type are cleared, the byte count set.
        assert_eq!(read_ctrl(0x3F07), 0x0300);
        assert_eq!(read_ctrl(0xC000), 0xC300);
    }

    #[test]
    fn checksum_and_mac() {
        let mut words: Vec<u16> = (0..0x40).map(|i| i as u16).collect();
        let sum = words[..0x3F].iter().fold(0u16, |s, w| s.wrapping_add(*w));
        words[0x3F] = CHECKSUM_SUM.wrapping_sub(sum);
        assert!(checksum_ok(&words));
        words[1] ^= 1;
        assert!(!checksum_ok(&words));
        assert!(!checksum_ok(&words[..10]));
        assert_eq!(mac_from_words([0x1B00, 0x3C21, 0x5E4D]), [0x00, 0x1B, 0x21, 0x3C, 0x4D, 0x5E]);
    }

    #[test]
    fn lcd_config() {
        assert_eq!(lcd_region(0x0040_0000, 0x0005_0000), Some((0x80, 5)));
        assert_eq!(lcd_region(0x0040_0000, 0), None);
        let entries: Vec<_> = lcd_entries([(0x1234, 0x10), (769 << 5, 0x1F), (0xABCD, 0x17)]).collect();
        assert_eq!(
            entries,
            [
                LcdEntry::Write { page: 0, reg: 0x10, data: 0x1234 },
                LcdEntry::Page(769 << 5),
                LcdEntry::Write { page: 769, reg: 0x17, data: 0xABCD },
            ]
        );
    }
}
