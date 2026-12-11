//! Where a driver's code comes from.
//!
//! The answer to "which drivers did we take from Linux, so that native ones
//! can be written in their place". Three values (and `unknown` for a driver
//! nobody has classified yet):
//!
//! * `native` - written here from the datasheet or from the behaviour of the
//!   hardware; nothing was ported. A Linux or FreeBSD source may have been
//!   *read* for a quirk, which is said in the driver's own header.
//! * `linux-port` - the register sequences, tables and work-arounds are
//!   re-typed from a Linux driver (the driver's header says "after Linux
//!   `xyz`"; the Linux names stay in the comments so a line can be checked
//!   against the source). Rewriting these is the list the owner asked for.
//! * `linux-layer` - the thing is not a driver of ours at all: Linux code or
//!   a Linux ABI runs on top of the kernel (the DRM layer for Mesa, a
//!   Linux-side module). None exist among the claimed drivers yet; the value
//!   is here so that the first one has a place.
//!
//! The key is the driver *name* as the kernel prints it in the device census
//! (`devices::claim`, `driver_for`): the same word the tracker shows in the
//! "Driver" column. A new driver adds one line to [`ORIGINS`] - that is the
//! whole contract, and the tests below fail when a name is listed twice.

/// `native`.
pub const NATIVE: &str = "native";
/// `linux-port`.
pub const LINUX_PORT: &str = "linux-port";
/// `linux-layer`.
pub const LINUX_LAYER: &str = "linux-layer";
/// A driver nobody has classified.
pub const UNKNOWN: &str = "unknown";

/// Driver name and origin.
pub static ORIGINS: &[(&str, &str)] = &[
    // --- Ethernet: Linux drivers, re-typed (03.12 and before) -------------
    ("e1000e", LINUX_PORT),   // intel_gbe.rs + intel-nic: Linux e1000e
    ("igb", LINUX_PORT),      // intel_gbe.rs + intel-nic: Linux igb
    ("igc", LINUX_PORT),      // net/igc.rs: "after Linux igc (6.12)"
    ("alx", LINUX_PORT),      // net/alx.rs: Linux alx
    ("atl1c", LINUX_PORT),    // net/atl1c.rs: Linux atl1c (6.12)
    ("tg3", LINUX_PORT),      // net/tg3.rs: Linux tg3
    ("sky2", LINUX_PORT),     // net/sky2.rs: Linux sky2
    ("atlantic", LINUX_PORT), // net/atlantic.rs: Linux atlantic
    // r8169 family: first written after FreeBSD rge(4), checked against and
    // extended from Linux r8169 (rtl_chip_infos, PHY sequences).
    ("rtl8169", LINUX_PORT),
    ("rtl8101", LINUX_PORT),
    ("rtl8168", LINUX_PORT),
    ("rtl8125", LINUX_PORT),
    ("rtl8126", LINUX_PORT),
    ("rtl8127", LINUX_PORT),
    // --- Wi-Fi ---------------------------------------------------------------
    ("ath12k", LINUX_PORT),  // crates/ath12k: MHI/QMI/WMI/HTC re-typed from Linux ath12k
    ("ath9k", LINUX_PORT),   // crates/ath9k-hw: "transcribed from Linux ath9k"
    ("iwlwifi", LINUX_PORT), // crates/iwlwifi: Linux iwlwifi/iwlmvm
    // --- the Linux driver host (11.12): a driver of Linux runs in a program ----
    ("e1000 (linux)", LINUX_LAYER), // tools/ldhost: e1000 of Linux v6.12 in the host (stage 3); any "<x> (linux)" too
    // --- ours: written for this kernel ---------------------------------------
    ("e1000", NATIVE), // Intel 8254x, QEMU's card; from the datasheet
    ("ahci", NATIVE),
    ("nvme", NATIVE),
    ("xhci", NATIVE),
    ("ehci", NATIVE),
    ("ohci", NATIVE),
    ("hda", NATIVE), // the codec fix-up tables (crates/hda-quirks) follow Linux 6.12
    ("bochs vbe", NATIVE),
    ("vmsvga", NATIVE),
    ("virtio-blk", NATIVE),
    ("virtio-net", NATIVE),
    ("virtio-gpu", NATIVE),
    ("virtio-input", NATIVE),
    ("virtio-snd", NATIVE),
    // Intel display: panel mode only, no i915 code (see display/intel.rs); the
    // platform ID table follows i915_pciids.h.
    ("intel display", NATIVE),
    // Read-only probing of NVIDIA and AMD graphics: our own register reads.
    ("nvidia (read-only)", NATIVE),
    ("amdgpu (read-only)", NATIVE),
    // PS/2 and input.
    ("i8042 keyboard", NATIVE),
    ("i8042 mouse", NATIVE),
    ("usb hid", NATIVE),
    // Anything the boot log says the kernel serves without a bus device.
    ("kernel", NATIVE),
];

/// Origin of a driver by its name; `unknown` when it is not listed.
#[must_use]
pub fn origin_of(driver: &str) -> &'static str {
    if let Some((_, origin)) = ORIGINS.iter().find(|(name, _)| *name == driver) {
        return origin;
    }
    // Any driver of Linux running in the driver host is named `<name> (linux)`
    // by the kernel (`user/driver.rs`, 11.12): the Linux layer, whatever card.
    if driver.ends_with(" (linux)") {
        return LINUX_LAYER;
    }
    UNKNOWN
}

/// Does the origin mean "Linux code is involved"?
#[must_use]
pub fn is_linux(origin: &str) -> bool {
    origin == LINUX_PORT || origin == LINUX_LAYER
}

/// Russian word for the report and the device manager.
#[must_use]
pub fn title(origin: &str) -> &'static str {
    match origin {
        NATIVE => "своё",
        LINUX_PORT => "перенос из Linux",
        LINUX_LAYER => "через слой Linux",
        _ => "не определено",
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn names_are_unique() {
        for (i, (name, _)) in ORIGINS.iter().enumerate() {
            assert!(ORIGINS[i + 1..].iter().all(|(other, _)| other != name), "{name} is listed twice");
        }
    }

    #[test]
    fn values_are_known() {
        for (name, origin) in ORIGINS {
            assert!([NATIVE, LINUX_PORT, LINUX_LAYER].contains(origin), "{name}: {origin}");
        }
    }

    #[test]
    fn what_the_nic_crates_call_their_drivers_is_listed() {
        assert_eq!(origin_of(intel_nic::ids::Driver::E1000e.name()), LINUX_PORT);
        assert_eq!(origin_of(intel_nic::ids::Driver::Igb.name()), LINUX_PORT);
        assert_eq!(origin_of(atheros_nic::ids::Driver::Alx.name()), LINUX_PORT);
        assert_eq!(origin_of(atheros_nic::ids::Driver::Atl1c.name()), LINUX_PORT);
        assert_eq!(origin_of(bcm_nic::ids::DRIVER), LINUX_PORT);
        assert_eq!(origin_of(yukon_nic::ids::DRIVER), LINUX_PORT);
        assert_eq!(origin_of(aq_nic::ids::DRIVER), LINUX_PORT);
    }

    #[test]
    fn the_driver_host_is_the_linux_layer() {
        assert_eq!(origin_of("e1000 (linux)"), LINUX_LAYER);
        assert_eq!(origin_of("igb (linux)"), LINUX_LAYER);
        assert_eq!(origin_of("r8169 (linux)"), LINUX_LAYER);
        assert!(is_linux(origin_of("e1000 (linux)")));
        assert_eq!(origin_of("e1000"), NATIVE);
    }

    #[test]
    fn unlisted_is_unknown() {
        assert_eq!(origin_of("a driver program"), UNKNOWN);
        assert!(is_linux(origin_of("ath12k")));
        assert!(!is_linux(origin_of("nvme")));
    }
}
