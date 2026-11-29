//! Intel display, Gen9 (Skylake) … display 13 (Alder Lake-P / Raptor Lake):
//! everything that is a number or a byte layout rather than a register
//! access (веха «драйверы», 30.11).
//!
//! The kernel's probe (`kernel::display::intel_gen9`) reads the hardware;
//! this crate says what the numbers mean:
//!
//! - [`platform`]: platform, display version and PCH family by PCI ID;
//! - [`vbt`]: the Video BIOS Table from the ACPI OpRegion — which ports the
//!   board wires, as HDMI, DP or eDP, on which DDC pin and AUX channel;
//! - [`gmbus`] and [`dpaux`]: the two ways to read a monitor's EDID (I²C over
//!   GMBUS for HDMI/DVI, I²C-over-AUX for DisplayPort and eDP);
//! - [`state`]: what the firmware has lit (transcoder → port, mode, lanes).
//!
//! Source: Linux 6.12 `drivers/gpu/drm/i915/display` (`intel_vbt_defs.h`,
//! `intel_bios.c`, `intel_opregion.c`, `intel_gmbus*.{c,h}`,
//! `intel_dp_aux*.{c,h}`, `i915_reg.h`) and `include/drm/intel/i915_pciids.h`;
//! numbers re-typed, the Linux names in the comments.

#![no_std]

pub mod dpaux;
pub mod gmbus;
pub mod platform;
pub mod state;
pub mod vbt;

pub use platform::{Pch, Platform, identify};

/// Port letter (`enum port` 0..8 → `A`..`I`).
#[must_use]
pub const fn port_letter(port: u8) -> char {
    if port < 9 { (b'A' + port) as char } else { '?' }
}
