//! Intel 7/8/9-series: USB 2.0 ports shared by EHCI and xHCI (21.12).
//!
//! On Panther Point (7 series, xHCI `8086:1e31`), Lynx Point (8 series,
//! `8c31`, `9c31` LP) and Wildcat Point (9 series, `8cb1`, `9cb1` LP) the
//! chipset has both controllers, and the USB 2.0 lines of the switchable
//! ports belong to **EHCI** after reset. The xHCI sees those ports empty
//! until the system routes them over, and the SuperSpeed terminations of the
//! USB 3.0 ports stay off: a stick in a blue port then shows up on EHCI only
//! (and in FossAi before this date - nowhere, the EHCI driver had no mass
//! storage). Sony VAIO with such a chipset: «флешки не видны».
//!
//! Linux does the switch in `drivers/usb/host/pci-quirks.c`,
//! `usb_enable_intel_xhci_ports()`: write `USB3_PSSEN` (PCI config `0xD8`)
//! with the mask the firmware allows in `USB3PRM` (`0xDC`), and `XUSB2PR`
//! (`0xD0`) with the mask of `XUSB2PRM` (`0xD4`). It skips the Sony VAIO T
//! series (subsystem `104d:90a8`), which cannot switch, and machines without
//! an Intel EHCI. When the xHCI driver goes away, `usb_disable_xhci_ports()`
//! writes zeros, giving the ports back to EHCI.
//!
//! Here only the decision lives - arithmetic over the values read from the
//! configuration space, checked by host tests; the kernel reads and writes.

/// xHC USB 2.0 Port Routing: bit N - USB 2.0 port N goes to xHCI.
pub const XUSB2PR: usize = 0xD0;
/// Which bits of [`XUSB2PR`] the system may change.
pub const XUSB2PRM: usize = 0xD4;
/// USB 3.0 Port SuperSpeed Enable: bit N - SuperSpeed terminations of port N on.
pub const USB3_PSSEN: usize = 0xD8;
/// Which bits of [`USB3_PSSEN`] the system may change.
pub const USB3PRM: usize = 0xDC;

pub const VENDOR_INTEL: u16 = 0x8086;
pub const VENDOR_SONY: u16 = 0x104D;
/// Sony VAIO T series: the ports cannot be switched (Linux skips it).
pub const SONY_VAIO_T: u16 = 0x90A8;

/// The chipset of a known switchable Intel xHCI, for the log.
#[must_use]
pub const fn chipset(device: u16) -> Option<&'static str> {
    Some(match device {
        0x1E31 => "Panther Point (7 series)",
        0x8C31 => "Lynx Point (8 series)",
        0x9C31 => "Lynx Point-LP (8 series)",
        0x8CB1 => "Wildcat Point (9 series)",
        0x9CB1 => "Wildcat Point-LP (9 series)",
        0x8D31 => "Wellsburg (C610/X99)",
        _ => return None,
    })
}

/// What to do with the ports of one xHCI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Routing {
    /// Not an Intel xHCI: nothing shared.
    NotIntel,
    /// No Intel EHCI on the bus: every port is the xHCI's already.
    NoEhci,
    /// Sony VAIO T series (`104d:90a8`): switching is known not to work.
    SonyVaioT,
    /// The configuration space did not answer (all ones).
    NoAnswer,
    /// Write these masks: `usb3` to [`USB3_PSSEN`], `usb2` to [`XUSB2PR`].
    /// Zero masks are a valid answer: the firmware locked the routing.
    Switch { usb3: u32, usb2: u32 },
}

/// Decide the routing of an xHCI: its vendor, its subsystem (PCI config
/// `0x2C`), whether an Intel EHCI exists, and the two mask registers.
#[must_use]
pub fn plan(vendor: u16, subsystem: (u16, u16), intel_ehci: bool, usb3prm: u32, xusb2prm: u32) -> Routing {
    if vendor != VENDOR_INTEL {
        return Routing::NotIntel;
    }
    if subsystem == (VENDOR_SONY, SONY_VAIO_T) {
        return Routing::SonyVaioT;
    }
    if !intel_ehci {
        return Routing::NoEhci;
    }
    if usb3prm == u32::MAX || xusb2prm == u32::MAX {
        return Routing::NoAnswer;
    }
    // Panther Point has 4 SuperSpeed ports, Lynx Point 6; Intel names up to
    // 15 USB 2.0 ports. The reserved bits are written as read (Linux writes
    // the whole mask too), but a mask is a subset of the ports anyway.
    Routing::Switch { usb3: usb3prm & 0x3F, usb2: xusb2prm & 0x7FFF }
}

/// Ports newly given to xHCI by a switch: `before` and `after` are the
/// register read before and after the write.
#[must_use]
pub const fn moved(before: u32, after: u32) -> u32 {
    after & !before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panther_point_switches_what_the_firmware_allows() {
        // Values of a Panther Point laptop (Linux bug reports): 4 SuperSpeed
        // ports, USB 2.0 ports 0-3 switchable.
        assert_eq!(plan(VENDOR_INTEL, (0x104D, 0x907B), true, 0x0F, 0x0F), Routing::Switch { usb3: 0x0F, usb2: 0x0F });
        assert_eq!(chipset(0x1E31), Some("Panther Point (7 series)"));
    }

    #[test]
    fn lynx_point_masks_are_kept_within_the_ports() {
        assert_eq!(plan(VENDOR_INTEL, (0x8086, 0x7270), true, 0x3F, 0x3FFF), Routing::Switch { usb3: 0x3F, usb2: 0x3FFF });
        assert_eq!(plan(VENDOR_INTEL, (0, 0), true, 0xFFFF_FFC0 | 0x3, 0xFFFF_0000 | 0x1), Routing::Switch { usb3: 0x3, usb2: 0x1 });
    }

    #[test]
    fn a_locked_firmware_gives_zero_masks() {
        assert_eq!(plan(VENDOR_INTEL, (0x1028, 0x0500), true, 0, 0), Routing::Switch { usb3: 0, usb2: 0 });
    }

    #[test]
    fn qemu_xhci_is_left_alone() {
        // qemu-xhci is 1b36:000d: not Intel, no shared ports.
        assert_eq!(plan(0x1B36, (0x1AF4, 0x1100), true, 0, 0), Routing::NotIntel);
        // nec-usb-xhci 1033:0194 the same.
        assert_eq!(plan(0x1033, (0, 0), true, 0x0F, 0x0F), Routing::NotIntel);
        assert_eq!(chipset(0x000D), None);
    }

    #[test]
    fn no_intel_ehci_means_nothing_to_switch() {
        // Skylake and later: xHCI only.
        assert_eq!(plan(VENDOR_INTEL, (0x17AA, 0x2245), false, 0x3F, 0x3FFF), Routing::NoEhci);
    }

    #[test]
    fn sony_vaio_t_is_skipped_like_in_linux() {
        assert_eq!(plan(VENDOR_INTEL, (VENDOR_SONY, SONY_VAIO_T), true, 0x0F, 0x0F), Routing::SonyVaioT);
        // Other VAIO models switch.
        assert_eq!(plan(VENDOR_INTEL, (VENDOR_SONY, 0x90B8), true, 0x0F, 0x0F), Routing::Switch { usb3: 0x0F, usb2: 0x0F });
    }

    #[test]
    fn a_silent_configuration_space_is_not_written() {
        assert_eq!(plan(VENDOR_INTEL, (0, 0), true, u32::MAX, 0x0F), Routing::NoAnswer);
        assert_eq!(plan(VENDOR_INTEL, (0, 0), true, 0x0F, u32::MAX), Routing::NoAnswer);
    }

    #[test]
    fn moved_names_only_the_new_ports() {
        assert_eq!(moved(0, 0x0F), 0x0F);
        assert_eq!(moved(0x03, 0x0F), 0x0C);
        assert_eq!(moved(0x0F, 0x0F), 0);
    }
}
