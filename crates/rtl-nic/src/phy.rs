//! PHY: how a register is reached, and what is written to it at start-up.
//!
//! Two ways in. Up to RTL8168F the PHY is behind the MII window `PHYAR`
//! (`0x60`): five-bit register numbers, the page chosen by writing register
//! `0x1f`. From RTL8168G on (and all 8125/8126) it is behind OCP (`0xb8`):
//! the standard registers sit at `0xa400 + 2·n`, and a page `p` maps registers
//! `0x10..0x17` to `p·16 + 2·(n − 0x10)` — Linux `r8168g_mdio_write`. Both are
//! driven by the same list of [`PhyOp`]s; [`OcpPager`] turns a page/register
//! pair into an OCP address.
//!
//! What is written (Linux `rtl_hwphy_config` and the realtek PHY driver),
//! limited to what a link needs without the PHY firmware patch Linux loads
//! from `rtl_nic/*.fw` (we have none; Linux without it warns and works):
//! the PHY powered up, ALDPS (link-down power saving) off, EEE advertisement
//! off, the speeds advertised and auto-negotiation restarted, plus the short
//! per-revision fix-ups of the older chips.

use crate::chip::{Chip, Family};

/// One step of a PHY sequence. `reg` is a MII register in the current page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhyOp {
    /// Select a page (register `0x1f`); 0 — the standard registers.
    Page(u16),
    Write(u8, u16),
    /// Clear `clear`, then set `set`.
    Modify(u8, u16, u16),
    /// A raw OCP address (8125/8126 registers that have no page form).
    Ocp(u16, u16, u16),
    /// Wait, microseconds.
    Delay(u32),
}

/// Standard registers.
pub const BMCR: u8 = 0x00;
pub const BMSR: u8 = 0x01;
pub const ADVERTISE: u8 = 0x04;
pub const CTRL1000: u8 = 0x09;

pub const BMCR_ANENABLE: u16 = 0x1000;
pub const BMCR_ANRESTART: u16 = 0x0200;
pub const BMCR_PDOWN: u16 = 0x0800;
pub const BMSR_ANEGCOMPLETE: u16 = 0x0020;
pub const BMSR_LSTATUS: u16 = 0x0004;

/// 10/100 half and full, symmetric and asymmetric pause, IEEE 802.3.
pub const ADVERTISE_ALL: u16 = 0x0de1;
/// 1000 full and half.
pub const ADVERTISE_1000: u16 = 0x0300;
/// 1000 full only: what the 2.5G/5G PHYs are given (the first 8125 driver).
pub const ADVERTISE_1000_FULL: u16 = 0x0200;

/// OCP address of the standard register file.
pub const OCP_STD_BASE: u16 = 0xa400;

/// Turns page/register pairs into OCP addresses, as `r8168g_mdio_write`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OcpPager {
    base: u16,
}

impl Default for OcpPager {
    fn default() -> Self {
        Self { base: OCP_STD_BASE }
    }
}

impl OcpPager {
    /// Register `0x1f` was written.
    pub fn page(&mut self, page: u16) {
        self.base = if page == 0 { OCP_STD_BASE } else { page << 4 };
    }

    /// OCP address of MII register `reg` in the current page.
    #[must_use]
    pub fn address(&self, reg: u8) -> u16 {
        let reg = u16::from(reg);
        let reg = if self.base == OCP_STD_BASE { reg } else { reg.wrapping_sub(0x10) };
        self.base.wrapping_add(reg * 2)
    }
}

/// `PHYAR` command to write `value` to MII register `reg`.
#[must_use]
pub const fn phyar_write(reg: u8, value: u16) -> u32 {
    0x8000_0000 | ((reg as u32 & 0x1f) << 16) | value as u32
}

/// `PHYAR` command to read MII register `reg`: the chip sets bit 31 when the
/// value is in the low half.
#[must_use]
pub const fn phyar_read(reg: u8) -> u32 {
    (reg as u32 & 0x1f) << 16
}

/// Per-revision fix-ups written before anything else (Linux
/// `rtl8168bef_hw_phy_config`, `rtl8168cp_1_hw_phy_config`,
/// `rtl8102e_hw_phy_config`, `rtl8105e_hw_phy_config`,
/// `rtl8106e_hw_phy_config`). Revisions not listed need none without the
/// firmware patch.
#[must_use]
pub fn fixups(chip: &Chip) -> &'static [PhyOp] {
    use PhyOp::{Delay, Modify, Page, Write};
    match chip.version.0 {
        // 8168B
        12 | 17 => &[Page(1), Write(0x10, 0xf41b), Page(0)],
        // 8168CP (first)
        18 => &[Page(0), Write(0x1d, 0x0f00), Page(2), Write(0x0c, 0x1ec8), Page(0)],
        // 8102E/8103E
        7..=9 => &[
            Page(0),
            Modify(0x11, 0, 1 << 12),
            Modify(0x19, 0, 1 << 13),
            Modify(0x10, 0, 1 << 15),
            Page(3),
            Write(0x08, 0x441d),
            Write(0x01, 0x9100),
            Page(0),
        ],
        // 8105E, 8106E: ALDPS off first (the 100 ms is Linux's), then the
        // three paged writes.
        29 | 30 | 39 => &[
            Page(0),
            Write(0x18, 0x0310),
            Delay(100_000),
            Page(5),
            Write(0x1a, 0x0000),
            Page(4),
            Write(0x1c, 0x0000),
            Page(1),
            Write(0x15, 0x7701),
            Page(0),
        ],
        _ => &[],
    }
}

/// ALDPS (advanced link-down power saving) off: with it on, some switches
/// never see the port come back after the cable is moved.
#[must_use]
pub fn aldps_off(chip: &Chip) -> &'static [PhyOp] {
    use PhyOp::{Modify, Page};
    if chip.phy_ocp() {
        // `rtl8168g_disable_aldps`: page 0xa43 register 0x10 bit 2.
        &[Page(0x0a43), Modify(0x10, 1 << 2, 0), Page(0)]
    } else {
        &[]
    }
}

/// EEE advertisement off. With the OCP PHYs (8168G and later) the EEE
/// registers sit at page `0xa5d` (`0xa5d0`: 100/1000 bits 1-2) and, on the
/// 2.5G/5G parts, `0xa6d4` bit 0 (2.5G) and bit 1 (5G) — the realtek PHY
/// driver's map of MMD 7.60/7.62. The older chips take MMD 7.60 through
/// registers 13/14. The MAC side is switched off by the driver
/// (`ERI 0x1b0` or `OCP 0xe040`).
#[must_use]
pub fn eee_off(chip: &Chip) -> &'static [PhyOp] {
    use PhyOp::{Ocp, Page, Write};
    match chip.family {
        Family::Rtl8125 => &[Ocp(0xa5d0, 0x0006, 0), Ocp(0xa6d4, 0x0001, 0)],
        Family::Rtl8126 | Family::Rtl8127 => &[Ocp(0xa5d0, 0x0006, 0), Ocp(0xa6d4, 0x0003, 0)],
        _ if chip.phy_ocp() => &[Ocp(0xa5d0, 0x0006, 0)],
        // 8168E-VL/F/8411 and 8105E+: MMD 7.60 = 0.
        _ if chip.version.0 >= 29 => &[
            Page(0),
            Write(13, 0x0007),
            Write(14, 0x003c),
            Write(13, 0x4007),
            Write(14, 0x0000),
            Write(13, 0x0000),
        ],
        // No EEE before.
        _ => &[],
    }
}

/// Advertise every speed the family has and restart auto-negotiation.
#[must_use]
pub fn autoneg(chip: &Chip) -> &'static [PhyOp] {
    use PhyOp::{Modify, Ocp, Page, Write};
    match chip.family {
        Family::Rtl8101 => &[
            Page(0),
            Modify(BMCR, BMCR_PDOWN, 0),
            Write(ADVERTISE, ADVERTISE_ALL),
            Write(BMCR, BMCR_ANENABLE | BMCR_ANRESTART),
        ],
        Family::Rtl8169 | Family::Rtl8168 => &[
            Page(0),
            Modify(BMCR, BMCR_PDOWN, 0),
            Write(ADVERTISE, ADVERTISE_ALL),
            Write(CTRL1000, ADVERTISE_1000),
            Write(BMCR, BMCR_ANENABLE | BMCR_ANRESTART),
        ],
        // The 8125 sequence of the first driver (rge): «Gigabit Lite» off,
        // 2.5G advertised in 0xa5d4 bit 7.
        Family::Rtl8125 => &[
            Ocp(0xa428, 0x0280, 0),
            Ocp(0xa5ea, 0x0001, 0),
            Ocp(0xa408, 0xffff, ADVERTISE_ALL),
            Ocp(0xa412, 0xffff, ADVERTISE_1000_FULL),
            Ocp(0xa5d4, 0, 0x0080),
            Ocp(0xa400, 0xffff, 0x9200),
        ],
        // 8126: the same plus 5G (bit 8).
        Family::Rtl8126 | Family::Rtl8127 => &[
            Ocp(0xa428, 0x0280, 0),
            Ocp(0xa5ea, 0x0001, 0),
            Ocp(0xa408, 0xffff, ADVERTISE_ALL),
            Ocp(0xa412, 0xffff, ADVERTISE_1000_FULL),
            Ocp(0xa5d4, 0, 0x0180),
            Ocp(0xa400, 0xffff, 0x9200),
        ],
    }
}

/// The whole start-up sequence in order (fix-ups, ALDPS, EEE, speeds).
pub fn start_sequence(chip: &Chip) -> impl Iterator<Item = &'static PhyOp> {
    fixups(chip).iter().chain(aldps_off(chip)).chain(eee_off(chip)).chain(autoneg(chip))
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::chip::identify;
    use std::collections::BTreeMap;
    use std::vec::Vec;

    fn chip(xid: u32) -> Chip {
        identify(xid << 20).unwrap()
    }

    /// Run a sequence against a register file the way the kernel does for
    /// an OCP PHY, return the OCP writes (address, value).
    fn run_ocp(ops: impl Iterator<Item = &'static PhyOp>) -> Vec<(u16, u16)> {
        let mut regs: BTreeMap<u16, u16> = BTreeMap::new();
        let mut pager = OcpPager::default();
        let mut writes = Vec::new();
        for op in ops {
            match *op {
                PhyOp::Page(p) => pager.page(p),
                PhyOp::Write(r, v) => {
                    let a = pager.address(r);
                    regs.insert(a, v);
                    writes.push((a, v));
                }
                PhyOp::Modify(r, c, s) => {
                    let a = pager.address(r);
                    let v = (regs.get(&a).copied().unwrap_or(0xffff) & !c) | s;
                    regs.insert(a, v);
                    writes.push((a, v));
                }
                PhyOp::Ocp(a, c, s) => {
                    let v = (regs.get(&a).copied().unwrap_or(0xffff) & !c) | s;
                    regs.insert(a, v);
                    writes.push((a, v));
                }
                PhyOp::Delay(_) => {}
            }
        }
        writes
    }

    #[test]
    fn ocp_addresses_match_linux() {
        let mut p = OcpPager::default();
        assert_eq!(p.address(BMCR), 0xa400);
        assert_eq!(p.address(ADVERTISE), 0xa408);
        assert_eq!(p.address(CTRL1000), 0xa412);
        // ALDPS: page 0xa43 register 0x10 -> 0xa430.
        p.page(0x0a43);
        assert_eq!(p.address(0x10), 0xa430);
        assert_eq!(p.address(0x14), 0xa438);
        // EEE advertisement: page 0xa5d register 0x10 -> 0xa5d0.
        p.page(0x0a5d);
        assert_eq!(p.address(0x10), 0xa5d0);
        p.page(0);
        assert_eq!(p.address(0x1a), 0xa434);
    }

    #[test]
    fn phyar_commands() {
        assert_eq!(phyar_write(0x1f, 0x0001), 0x801f_0001);
        assert_eq!(phyar_write(0x24, 0x1234), 0x8004_1234, "register is five bits");
        assert_eq!(phyar_read(0x01), 0x0001_0000);
    }

    /// The 8125 path writes exactly what the first, bench-proven driver
    /// wrote (`phy_autoneg`): no regression for Roman's MSI board.
    #[test]
    fn rtl8125_sequence_matches_first_driver() {
        let writes = run_ocp(eee_off(&chip(0x641)).iter().chain(autoneg(&chip(0x641))));
        let addresses: Vec<u16> = writes.iter().map(|w| w.0).collect();
        assert_eq!(addresses, [0xa5d0, 0xa6d4, 0xa428, 0xa5ea, 0xa408, 0xa412, 0xa5d4, 0xa400]);
        let get = |a: u16| writes.iter().rev().find(|w| w.0 == a).unwrap().1;
        assert_eq!(get(0xa408), 0x0de1);
        assert_eq!(get(0xa412), 0x0200);
        assert_eq!(get(0xa400), 0x9200);
        assert_eq!(get(0xa5d4) & 0x0080, 0x0080);
        assert_eq!(get(0xa5d0) & 0x0006, 0);
        assert_eq!(get(0xa428) & 0x0280, 0);
    }

    #[test]
    fn rtl8126_advertises_5g() {
        let writes = run_ocp(autoneg(&chip(0x649)).iter());
        let adv = writes.iter().rev().find(|w| w.0 == 0xa5d4).unwrap().1;
        assert_eq!(adv & 0x0180, 0x0180);
    }

    #[test]
    fn rtl8168h_sequence() {
        let h = chip(0x541);
        assert!(fixups(&h).is_empty());
        let writes = run_ocp(start_sequence(&h));
        let get = |a: u16| writes.iter().rev().find(|w| w.0 == a).map(|w| w.1);
        assert_eq!(get(0xa430).map(|v| v & 4), Some(0), "ALDPS off");
        assert_eq!(get(0xa5d0).map(|v| v & 6), Some(0), "EEE off");
        assert_eq!(get(0xa408), Some(0x0de1));
        assert_eq!(get(0xa412), Some(0x0300));
        assert_eq!(get(0xa400), Some(0x1200));
        // Every page change was undone: the last OCP base is the standard one.
        let last_page = start_sequence(&h).filter_map(|op| if let PhyOp::Page(p) = op { Some(*p) } else { None }).last();
        assert_eq!(last_page, Some(0));
    }

    #[test]
    fn fast_ethernet_has_no_gigabit_advertisement() {
        for xid in [0x448, 0x409, 0x248, 0x340] {
            let c = chip(xid);
            assert!(!autoneg(&c).iter().any(|op| matches!(op, PhyOp::Write(CTRL1000, _))), "xid {xid:#x}");
        }
        assert!(autoneg(&chip(0x3c0)).contains(&PhyOp::Write(CTRL1000, ADVERTISE_1000)));
    }

    /// Every legacy sequence leaves the PHY on page 0: a forgotten page
    /// would make the next standard register write land somewhere else.
    #[test]
    fn legacy_sequences_end_on_page_zero() {
        for xid in [0x380, 0x3c8, 0x3c0, 0x281, 0x2c1, 0x2c8, 0x480, 0x448, 0x409, 0x248, 0x340, 0x008] {
            let c = chip(xid);
            let mut page = 0;
            for op in start_sequence(&c) {
                if let PhyOp::Page(p) = op {
                    page = *p;
                }
                if let PhyOp::Write(r, _) | PhyOp::Modify(r, ..) = op {
                    assert!(*r < 0x20, "xid {xid:#x}: register {r:#x}");
                }
                assert!(!matches!(op, PhyOp::Ocp(..)), "xid {xid:#x}: OCP on a MII PHY");
            }
            assert_eq!(page, 0, "xid {xid:#x}");
        }
    }
}
