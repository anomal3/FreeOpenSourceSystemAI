//! Which chip answers: the XID in `TxConfig` -> MAC version, family and the
//! register values that differ between revisions.
//!
//! The numbering of [`MacVersion`] is Linux's `RTL_GIGA_MAC_VER_xx`, so a log
//! line «mac version 46» can be looked up in `r8169_main.c` directly. The
//! table is the same «mask, value» list in the same order: the first match
//! wins, and several later chips are told apart only by the low bits that an
//! earlier, wider mask ignores.

/// Linux `RTL_GIGA_MAC_VER_xx`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MacVersion(pub u8);

/// Family: decides the register layout and the start-up path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// RTL8169/8110 on plain PCI (MAC versions 2-6).
    Rtl8169,
    /// Fast Ethernet on PCIe: RTL8101E/8102E/8103E/8105E/8106E/8401/8402.
    Rtl8101,
    /// Gigabit on PCIe: RTL8168/8111 B…H, EP, FP/8117, RTL8411.
    Rtl8168,
    /// 2.5 GbE: RTL8125A/B/D/BP/K and Killer E3000/E5000.
    Rtl8125,
    /// 5 GbE: RTL8126A.
    Rtl8126,
    /// 10 GbE: RTL8127A (identified, not driven).
    Rtl8127,
}

impl Family {
    /// Fastest link the family can make, Mbit/s.
    #[must_use]
    pub const fn max_mbps(self) -> u32 {
        match self {
            Self::Rtl8101 => 100,
            Self::Rtl8169 | Self::Rtl8168 => 1000,
            Self::Rtl8125 => 2500,
            Self::Rtl8126 => 5000,
            Self::Rtl8127 => 10_000,
        }
    }

    /// Driver name in the log and in the device list: the name a person
    /// searches for.
    #[must_use]
    pub const fn driver_name(self) -> &'static str {
        match self {
            Self::Rtl8169 => "rtl8169",
            Self::Rtl8101 => "rtl8101",
            Self::Rtl8168 => "rtl8168",
            Self::Rtl8125 => "rtl8125",
            Self::Rtl8126 => "rtl8126",
            Self::Rtl8127 => "rtl8127",
        }
    }

    /// What Windows calls such a card («Сетевые подключения»).
    #[must_use]
    pub const fn product(self) -> &'static str {
        match self {
            Self::Rtl8169 => "Realtek RTL8169/8110 Family PCI Gigabit Ethernet NIC",
            Self::Rtl8101 => "Realtek PCIe FE Family Controller",
            Self::Rtl8168 => "Realtek PCIe GbE Family Controller",
            Self::Rtl8125 => "Realtek PCIe 2.5GbE Family Controller",
            Self::Rtl8126 => "Realtek PCIe 5GbE Family Controller",
            Self::Rtl8127 => "Realtek PCIe 10GbE Family Controller",
        }
    }
}

/// An identified chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chip {
    pub xid: u16,
    pub version: MacVersion,
    pub name: &'static str,
    pub family: Family,
}

/// `(mask, value, version, name)` — Linux `rtl_chip_infos`, same order.
const TABLE: &[(u16, u16, u8, &str)] = &[
    // 8127A
    (0x7cf, 0x6c9, 80, "RTL8127A"),
    // 8126A
    (0x7cf, 0x64a, 70, "RTL8126A"),
    (0x7cf, 0x649, 70, "RTL8126A"),
    // 8125 family. 0x708 and 0x68a are the CP and K parts the first
    // driver (FreeBSD rge) knew; they start like the later 8125s.
    (0x7cf, 0x708, 66, "RTL8125CP"),
    (0x7cf, 0x681, 66, "RTL8125BP"),
    (0x7cf, 0x68a, 64, "RTL8125K"),
    (0x7cf, 0x689, 64, "RTL8125D"),
    (0x7cf, 0x688, 64, "RTL8125D"),
    (0x7cf, 0x641, 63, "RTL8125B"),
    (0x7cf, 0x609, 61, "RTL8125A"),
    // RTL8117 / 8168FP
    (0x7cf, 0x54b, 52, "RTL8168fp/RTL8117"),
    (0x7cf, 0x54a, 52, "RTL8168fp/RTL8117"),
    // 8168EP
    (0x7cf, 0x502, 51, "RTL8168ep/8111ep"),
    // 8168H (Realtek calls 0x6c0 RTL8168M; it starts like the H)
    (0x7cf, 0x541, 46, "RTL8168h/8111h"),
    (0x7cf, 0x6c0, 46, "RTL8168M"),
    // 8168G
    (0x7cf, 0x5c8, 44, "RTL8411b"),
    (0x7cf, 0x509, 42, "RTL8168gu/8111gu"),
    (0x7cf, 0x4c0, 40, "RTL8168g/8111g"),
    // 8168F
    (0x7c8, 0x488, 38, "RTL8411"),
    (0x7cf, 0x481, 36, "RTL8168f/8111f"),
    (0x7cf, 0x480, 35, "RTL8168f/8111f"),
    // 8168E
    (0x7c8, 0x2c8, 34, "RTL8168evl/8111evl"),
    (0x7cf, 0x2c1, 32, "RTL8168e/8111e"),
    (0x7c8, 0x2c0, 33, "RTL8168e/8111e"),
    // 8168D
    (0x7cf, 0x281, 25, "RTL8168d/8111d"),
    (0x7c8, 0x280, 26, "RTL8168d/8111d"),
    // 8168DP
    (0x7cf, 0x28a, 28, "RTL8168dp/8111dp"),
    (0x7cf, 0x28b, 31, "RTL8168dp/8111dp"),
    // 8168C
    (0x7cf, 0x3c9, 23, "RTL8168cp/8111cp"),
    (0x7cf, 0x3c8, 18, "RTL8168cp/8111cp"),
    (0x7c8, 0x3c8, 24, "RTL8168cp/8111cp"),
    (0x7cf, 0x3c0, 19, "RTL8168c/8111c"),
    (0x7cf, 0x3c2, 20, "RTL8168c/8111c"),
    (0x7cf, 0x3c3, 21, "RTL8168c/8111c"),
    (0x7c8, 0x3c0, 22, "RTL8168c/8111c"),
    // 8168B
    (0x7c8, 0x380, 17, "RTL8168b/8111b"),
    // 8101 family
    (0x7c8, 0x448, 39, "RTL8106e"),
    (0x7c8, 0x440, 37, "RTL8402"),
    (0x7cf, 0x409, 29, "RTL8105e"),
    (0x7c8, 0x408, 30, "RTL8105e"),
    (0x7cf, 0x349, 8, "RTL8102e"),
    (0x7cf, 0x249, 8, "RTL8102e"),
    (0x7cf, 0x348, 7, "RTL8102e"),
    (0x7cf, 0x248, 7, "RTL8102e"),
    (0x7cf, 0x240, 14, "RTL8401"),
    (0x7c8, 0x348, 9, "RTL8102e/RTL8103e"),
    (0x7c8, 0x248, 9, "RTL8102e/RTL8103e"),
    (0x7c8, 0x340, 10, "RTL8101e/RTL8100e"),
    // 8110 family
    (0xfc8, 0x980, 6, "RTL8169sc/8110sc"),
    (0xfc8, 0x180, 5, "RTL8169sc/8110sc"),
    (0xfc8, 0x100, 4, "RTL8169sb/8110sb"),
    (0xfc8, 0x040, 3, "RTL8110s"),
    (0xfc8, 0x008, 2, "RTL8169s"),
];

/// The XID: bits 20-31 of `TxConfig` without the four that vary by
/// stepping inside one revision.
#[must_use]
pub const fn xid(tx_config: u32) -> u16 {
    ((tx_config >> 20) & 0xfcf) as u16
}

const fn family_of(version: u8) -> Family {
    match version {
        2..=6 => Family::Rtl8169,
        7..=10 | 14 | 29 | 30 | 37 | 39 => Family::Rtl8101,
        61..=66 => Family::Rtl8125,
        70 => Family::Rtl8126,
        80 => Family::Rtl8127,
        _ => Family::Rtl8168,
    }
}

/// Identify a chip by its `TxConfig`. `None` — an XID the table does not
/// know (a newer chip, or all ones from a dead card).
#[must_use]
pub fn identify(tx_config: u32) -> Option<Chip> {
    if tx_config == u32::MAX {
        return None;
    }
    let xid = xid(tx_config);
    TABLE.iter().find(|(mask, value, ..)| xid & mask == *value).map(|&(_, _, version, name)| Chip {
        xid,
        version: MacVersion(version),
        name,
        family: family_of(version),
    })
}

/// PCI ids this family is found under (Linux `rtl8169_pci_tbl`).
pub const PCI_IDS: &[(u16, u16)] = &[
    (0x10ec, 0x2502),
    (0x10ec, 0x2600),
    (0x10ec, 0x8129),
    (0x10ec, 0x8136),
    (0x10ec, 0x8161),
    (0x10ec, 0x8162),
    (0x10ec, 0x8167),
    (0x10ec, 0x8168),
    (0x10ec, 0x8169),
    (0x10ec, 0x8125),
    (0x10ec, 0x8126),
    (0x10ec, 0x3000),
    (0x10ec, 0x5000),
    (0x1186, 0x4300),
    (0x1186, 0x4302),
    (0x1259, 0xc107),
    (0x16ec, 0x0116),
    (0x1737, 0x1032),
    (0x0001, 0x8168),
    (0x10ff, 0x8168),
];

/// Is this PCI function a card of the family.
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    PCI_IDS.contains(&(vendor, device))
}

/// Family a PCI id most likely belongs to, before the chip is asked — for
/// the device list of a card that is not running.
#[must_use]
pub fn family_by_pci(vendor: u16, device: u16) -> Option<Family> {
    if !supports(vendor, device) {
        return None;
    }
    Some(match device {
        0x8125 | 0x3000 | 0x5000 => Family::Rtl8125,
        0x8126 => Family::Rtl8126,
        0x8136 => Family::Rtl8101,
        0x8169 | 0x8167 | 0x8129 | 0x4300 | 0x4302 | 0xc107 | 0x0116 | 0x1032 => Family::Rtl8169,
        _ => Family::Rtl8168,
    })
}

impl Chip {
    /// Does the driver bring this chip up. 8127A (10 GbE) is named, not driven.
    #[must_use]
    pub const fn driven(&self) -> bool {
        !matches!(self.family, Family::Rtl8127)
    }

    /// 8125/8126 register layout: 32-bit interrupt registers at
    /// `0x38`/`0x3c`, transmit poll at `0x90`, MAC backup at `0x19e0`.
    #[must_use]
    pub const fn regs_8125(&self) -> bool {
        self.version.0 >= 61
    }

    /// The PHY sits behind OCP (`0xb8`, pages as `0xa400 + …`) rather than
    /// the MII window `PHYAR` (`0x60`): RTL8168G and later.
    #[must_use]
    pub const fn phy_ocp(&self) -> bool {
        self.version.0 >= 40
    }

    /// Has the RXDV gate (`MISC` bit 19): closed, the chip takes no frame.
    #[must_use]
    pub const fn rxdv_gate(&self) -> bool {
        self.version.0 >= 40
    }

    /// Linux `rtl_is_8168evl_up`.
    #[must_use]
    pub const fn evl_up(&self) -> bool {
        let v = self.version.0;
        v >= 34 && v != 39 && v <= 53
    }

    /// 8125A (the first 2.5G stepping) starts differently from B and later.
    #[must_use]
    pub const fn is_8125a(&self) -> bool {
        self.version.0 == 61
    }

    /// PCIe chip (anything but the plain-PCI 8169/8110).
    #[must_use]
    pub const fn pcie(&self) -> bool {
        !matches!(self.family, Family::Rtl8169)
    }

    /// ASPM and CLKREQ bits inside the chip (`Config2` bit 7, `Config5`
    /// bit 0) are meaningful: 8168E and later, 8105E and later.
    #[must_use]
    pub const fn chip_aspm_bits(&self) -> bool {
        self.version.0 >= 29
    }

    /// Value for `RxConfig` without the accept bits (Linux `rtl_init_rxcfg`).
    #[must_use]
    pub const fn rx_config(&self) -> u32 {
        const RX_FIFO_THRESH: u32 = 7 << 13;
        const RX_DMA_BURST: u32 = 7 << 8;
        const RX128_INT_EN: u32 = 1 << 15;
        const RX_MULTI_EN: u32 = 1 << 14;
        const RX_EARLY_OFF: u32 = 1 << 11;
        const RX_FETCH_DFLT_8125: u32 = 8 << 27;
        const RX_PAUSE_SLOT_ON: u32 = 1 << 11;
        match self.version.0 {
            2..=6 | 10..=17 => RX_FIFO_THRESH | RX_DMA_BURST,
            18..=24 | 34..=36 | 38 => RX128_INT_EN | RX_MULTI_EN | RX_DMA_BURST,
            40..=53 => RX128_INT_EN | RX_MULTI_EN | RX_DMA_BURST | RX_EARLY_OFF,
            61 => RX_FETCH_DFLT_8125 | RX_DMA_BURST,
            62.. => RX_FETCH_DFLT_8125 | RX_DMA_BURST | RX_PAUSE_SLOT_ON,
            _ => RX128_INT_EN | RX_DMA_BURST,
        }
    }

    /// Value for `TxConfig`: DMA burst unlimited, standard inter-frame gap,
    /// automatic FIFO on 8168E-VL and later. The 8125 path keeps the value it
    /// was brought up with on the bench (no automatic FIFO bit).
    #[must_use]
    pub const fn tx_config(&self) -> u32 {
        const BASE: u32 = (3 << 24) | (7 << 8);
        const AUTO_FIFO: u32 = 1 << 7;
        if self.evl_up() { BASE | AUTO_FIFO } else { BASE }
    }

    /// `MaxTxPacketSize` (`0xec`, in 128-byte units): `EarlySize` on
    /// 8168E-VL and later, `TxPacketMax` before.
    #[must_use]
    pub const fn max_tx_packet(&self) -> u8 {
        if self.evl_up() { 0x27 } else { 0x3f }
    }

    /// Bits to set in `PMCH` (`0x6f`) to power the PLL up (Linux
    /// `rtl_pll_power_up`); 0 — this chip has no such bits.
    #[must_use]
    pub const fn pll_power_bits(&self) -> u8 {
        match self.version.0 {
            25..=33 | 37 | 39 | 43 => 0x80,
            44 | 46..=52 | 61..=66 | 70 => 0xc0,
            _ => 0,
        }
    }

    /// `rtl_set_fifo_size(rx_stat, rx_dyn, tx_stat, tx_dyn)` values for the
    /// chips whose start-up writes them, through ERI `0xc8`/`0xe8`.
    #[must_use]
    pub const fn fifo_sizes(&self) -> Option<(u16, u16, u16, u16)> {
        match self.version.0 {
            34..=38 => Some((0x10, 0x10, 0x02, 0x06)),
            40..=53 => Some((0x08, 0x10, 0x02, 0x06)),
            _ => None,
        }
    }

    /// Interrupt causes the driver takes: RxOK, RxErr, RDU, LinkChg, and the
    /// FIFO overflow where it means one (8169 and the 8125s — on the 8101s
    /// bit 6 is a different event).
    #[must_use]
    pub const fn interrupt_mask(&self) -> u32 {
        const RX_OK: u32 = 1 << 0;
        const RX_ERR: u32 = 1 << 1;
        const RDU: u32 = 1 << 4;
        const LINK: u32 = 1 << 5;
        const FIFO_OVER: u32 = 1 << 6;
        let base = RX_OK | RX_ERR | RDU | LINK;
        match self.family {
            Family::Rtl8101 => base,
            _ => base | FIFO_OVER,
        }
    }

    /// Wake-on-LAN switched off: what to clear and where.
    #[must_use]
    pub const fn wol_off(&self) -> WolOff {
        WolOff {
            // Config3: LinkUp (4), MagicPacket (5).
            config3_clear: 0x30,
            // Config5: LanWake (1), UWF (4), MWF (5), BWF (6).
            config5_clear: 0x72,
            // MagicPacket_v2 in ERI 0xdc on 8168E-VL…8117.
            eri_dc_bit16: matches!(self.version.0, 34..=52),
            // 8125 and later: MAC OCP 0xc0b6 bit 0.
            ocp_c0b6_bit0: self.version.0 >= 61,
        }
    }
}

/// Wake-on-LAN switched off, register by register (Linux `__rtl8169_set_wol`
/// with no options).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WolOff {
    pub config3_clear: u8,
    pub config5_clear: u8,
    pub eri_dc_bit16: bool,
    pub ocp_c0b6_bit0: bool,
}

/// `PHYstatus` (`0x6c`) as the driver needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkState {
    pub up: bool,
    pub mbps: u32,
    pub full_duplex: bool,
}

/// Decode `PHYstatus`. On 8168/8101 the register is one byte; the 2.5G
/// (bit 10) and 5G (bit 12) speeds exist only in the 16-bit register of the
/// 8125/8126, and a byte read leaves them zero.
#[must_use]
pub const fn link_state(status: u16) -> LinkState {
    let mbps = if status & 0x4000 != 0 {
        10_000
    } else if status & 0x1000 != 0 {
        5000
    } else if status & 0x0400 != 0 {
        2500
    } else if status & 0x0010 != 0 {
        1000
    } else if status & 0x0008 != 0 {
        100
    } else {
        10
    };
    LinkState { up: status & 0x0002 != 0, mbps, full_duplex: status & 0x0001 != 0 }
}

/// Factory MAC address that may be used: not zero, not broadcast, not
/// multicast.
#[must_use]
pub fn valid_mac(mac: &[u8; 6]) -> bool {
    *mac != [0; 6] && *mac != [0xff; 6] && mac[0] & 1 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `TxConfig` with the given XID and zero elsewhere.
    fn tx(xid: u32) -> u32 {
        xid << 20
    }

    #[test]
    fn known_chips() {
        let cases: &[(u32, u8, &str, Family)] = &[
            (0x609, 61, "RTL8125A", Family::Rtl8125),
            (0x641, 63, "RTL8125B", Family::Rtl8125),
            (0x688, 64, "RTL8125D", Family::Rtl8125),
            (0x689, 64, "RTL8125D", Family::Rtl8125),
            (0x681, 66, "RTL8125BP", Family::Rtl8125),
            (0x649, 70, "RTL8126A", Family::Rtl8126),
            (0x64a, 70, "RTL8126A", Family::Rtl8126),
            (0x541, 46, "RTL8168h/8111h", Family::Rtl8168),
            (0x6c0, 46, "RTL8168M", Family::Rtl8168),
            (0x4c0, 40, "RTL8168g/8111g", Family::Rtl8168),
            (0x509, 42, "RTL8168gu/8111gu", Family::Rtl8168),
            (0x502, 51, "RTL8168ep/8111ep", Family::Rtl8168),
            (0x54a, 52, "RTL8168fp/RTL8117", Family::Rtl8168),
            (0x480, 35, "RTL8168f/8111f", Family::Rtl8168),
            (0x481, 36, "RTL8168f/8111f", Family::Rtl8168),
            (0x2c1, 32, "RTL8168e/8111e", Family::Rtl8168),
            (0x2c8, 34, "RTL8168evl/8111evl", Family::Rtl8168),
            (0x281, 25, "RTL8168d/8111d", Family::Rtl8168),
            (0x3c0, 19, "RTL8168c/8111c", Family::Rtl8168),
            (0x380, 17, "RTL8168b/8111b", Family::Rtl8168),
            (0x448, 39, "RTL8106e", Family::Rtl8101),
            (0x409, 29, "RTL8105e", Family::Rtl8101),
            (0x248, 7, "RTL8102e", Family::Rtl8101),
            (0x340, 10, "RTL8101e/RTL8100e", Family::Rtl8101),
            (0x008, 2, "RTL8169s", Family::Rtl8169),
            (0x6c9, 80, "RTL8127A", Family::Rtl8127),
        ];
        for &(x, version, name, family) in cases {
            let chip = identify(tx(x)).unwrap_or_else(|| panic!("xid {x:#x} not identified"));
            assert_eq!(chip.version, MacVersion(version), "xid {x:#x}");
            assert_eq!(chip.name, name, "xid {x:#x}");
            assert_eq!(chip.family, family, "xid {x:#x}");
        }
    }

    /// The same values the first 8125 driver (bench-proven on Roman's board)
    /// matched with `(TxConfig >> 20) & 0x7cf`.
    #[test]
    fn rtl8125_driver_ids_unchanged() {
        for x in [0x609, 0x641, 0x688, 0x689, 0x68a, 0x681, 0x708] {
            let chip = identify(tx(x)).unwrap();
            assert_eq!(chip.family, Family::Rtl8125, "xid {x:#x}");
            assert_eq!(chip.is_8125a(), x == 0x609);
        }
    }

    #[test]
    fn stepping_bits_and_mask() {
        // Bits 20-23 of TxConfig carry the stepping and other low bits
        // (0x30 of the XID) are not part of it: an 8168evl with stepping
        // bits set must still match the 0x7c8 entry.
        assert_eq!(identify(tx(0x2cb)).unwrap().version, MacVersion(34));
        // The 8168cp 0x3c8 (exact) is 18; with other low bits — 24.
        assert_eq!(identify(tx(0x3c8)).unwrap().version, MacVersion(18));
        assert_eq!(identify(tx(0x3cc)).unwrap().version, MacVersion(24));
        // Bit 31 belongs to the XID of the 8169 family only.
        assert_eq!(identify(tx(0x980)).unwrap().version, MacVersion(6));
        // The rest of TxConfig does not matter.
        assert_eq!(identify(0x0300_0700 | tx(0x541)).unwrap().version, MacVersion(46));
    }

    #[test]
    fn dead_and_unknown() {
        assert_eq!(identify(u32::MAX), None);
        assert_eq!(identify(tx(0x7c7)), None);
    }

    #[test]
    fn register_values_by_revision() {
        let h = identify(tx(0x541)).unwrap();
        assert!(h.phy_ocp() && h.rxdv_gate() && h.evl_up() && !h.regs_8125());
        assert_eq!(h.rx_config(), 0xcf00);
        assert_eq!(h.tx_config(), 0x0300_0780);
        assert_eq!(h.max_tx_packet(), 0x27);
        assert_eq!(h.pll_power_bits(), 0xc0);
        assert_eq!(h.fifo_sizes(), Some((0x08, 0x10, 0x02, 0x06)));

        let c = identify(tx(0x3c0)).unwrap();
        assert!(!c.phy_ocp() && !c.rxdv_gate() && !c.evl_up());
        assert_eq!(c.rx_config(), 0xc700);
        assert_eq!(c.tx_config(), 0x0300_0700);
        assert_eq!(c.max_tx_packet(), 0x3f);

        let b = identify(tx(0x380)).unwrap();
        assert_eq!(b.rx_config(), 0xe700);

        // The 8125 values are those of the first driver: RxConfig 0x40000700
        // on A, 0x40000f00 later; TxConfig 0x03000700.
        let a25 = identify(tx(0x609)).unwrap();
        let b25 = identify(tx(0x641)).unwrap();
        assert_eq!(a25.rx_config(), 0x4000_0700);
        assert_eq!(b25.rx_config(), 0x4000_0f00);
        assert_eq!(identify(tx(0x649)).unwrap().rx_config(), 0x4000_0f00);
        assert!(b25.regs_8125() && b25.phy_ocp() && !b25.evl_up());

        let e106 = identify(tx(0x448)).unwrap();
        assert!(!e106.evl_up(), "8106e is not in the evl range");
        assert_eq!(e106.pll_power_bits(), 0x80);
        assert_eq!(e106.interrupt_mask() & 0x40, 0);
    }

    #[test]
    fn wol_off_by_revision() {
        let h = identify(tx(0x541)).unwrap().wol_off();
        assert!(h.eri_dc_bit16 && !h.ocp_c0b6_bit0);
        let b25 = identify(tx(0x641)).unwrap().wol_off();
        assert!(!b25.eri_dc_bit16 && b25.ocp_c0b6_bit0);
        let c = identify(tx(0x3c0)).unwrap().wol_off();
        assert!(!c.eri_dc_bit16 && !c.ocp_c0b6_bit0);
        assert_eq!(c.config3_clear, 0x30);
        assert_eq!(c.config5_clear, 0x72);
    }

    #[test]
    fn link_state_decoding() {
        assert_eq!(link_state(0x0000), LinkState { up: false, mbps: 10, full_duplex: false });
        assert_eq!(link_state(0x0013), LinkState { up: true, mbps: 1000, full_duplex: true });
        assert_eq!(link_state(0x000a), LinkState { up: true, mbps: 100, full_duplex: false });
        assert_eq!(link_state(0x0403), LinkState { up: true, mbps: 2500, full_duplex: true });
        assert_eq!(link_state(0x1003), LinkState { up: true, mbps: 5000, full_duplex: true });
    }

    #[test]
    fn pci_ids() {
        assert!(supports(0x10ec, 0x8168));
        assert!(supports(0x10ec, 0x8125));
        assert!(supports(0x10ec, 0x3000));
        assert!(!supports(0x10ec, 0x8139), "8139 is a different chip");
        assert_eq!(family_by_pci(0x10ec, 0x8136), Some(Family::Rtl8101));
        assert_eq!(family_by_pci(0x10ec, 0x5000), Some(Family::Rtl8125));
        assert_eq!(family_by_pci(0x10ec, 0x8126), Some(Family::Rtl8126));
        assert_eq!(family_by_pci(0x10ec, 0x8161), Some(Family::Rtl8168));
        assert_eq!(family_by_pci(0x8086, 0x10d3), None);
    }

    #[test]
    fn mac_validity() {
        assert!(valid_mac(&[0x00, 0xe0, 0x4c, 0x68, 0x00, 0x01]));
        assert!(!valid_mac(&[0; 6]));
        assert!(!valid_mac(&[0xff; 6]));
        assert!(!valid_mac(&[0x01, 0, 0, 0, 0, 1]));
    }
}
