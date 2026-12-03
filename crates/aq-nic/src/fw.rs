//! The A1 (Atlantic, `hw_atl`) firmware interface: what the numbers in the
//! management registers mean (`hw_atl_utils.c`, `hw_atl_utils_fw2x.c`).
//!
//! The firmware runs from the card's flash on its own CPU (MCP) and owns
//! the PHY. The driver talks to it through scratch-pad registers:
//! * FW 1.x — `0x368` control (state 7:0, rate mask 23:16, "dirty wake"
//!   bit 25), `0x36C` state (rate 23:16), mailbox and RPC in MCP memory;
//! * FW 2.x/3.x/4.x — `0x368` requested rates, `0x36C` control bits (pause,
//!   EEE, link drop…), `0x370` link state (current rate bits), `0x364` the
//!   efuse address (factory MAC at efuse word 40).
//!
//! MCP memory is read through `MIF_ADDR`/`MIF_CMD`/`MIF_VAL` under the RAM
//! semaphore (`hw_atl_utils_fw_downld_dwords`).

/// Silicon revision from `GLB_MIF_ID` (`hw_atl_utils_hw_chip_features_init`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Revision {
    /// Engineering silicon, the old `hw_atl_a0` ops — not driven.
    A0,
    B0,
    B1,
    Unknown(u8),
}

#[must_use]
pub const fn revision(mif_id: u32) -> Revision {
    match mif_id & 0xF {
        1 => Revision::A0,
        2 => Revision::B0,
        0xA => Revision::B1,
        other => Revision::Unknown(other as u8),
    }
}

impl Revision {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::A0 => "A0",
            Self::B0 => "B0",
            Self::B1 => "B1",
            Self::Unknown(_) => "unknown",
        }
    }

    /// B0 has the TPO2/RPF2 blocks too (`ATL_HW_CHIP_TPO2 | RPF2`); unknown
    /// later revisions are treated as B1.
    #[must_use]
    pub const fn b1_mailbox(self) -> bool {
        matches!(self, Self::B1 | Self::Unknown(_))
    }
}

/// Firmware interface family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Iface {
    /// FW 1.5.6 and later 1.x.
    Fw1x,
    /// FW 2.x, 3.x and 4.x (`aq_fw_2x_ops`).
    Fw2x,
}

/// `hw_atl_utils_ver_match`: same major, minor/build not older.
#[must_use]
pub const fn ver_match(expected: u32, actual: u32) -> bool {
    (expected ^ actual) & 0xFF00_0000 == 0 && (expected & 0x00FF_FFFF) <= (actual & 0x00FF_FFFF)
}

pub const FW_VER_1X: u32 = 0x0105_0006;
pub const FW_VER_2X: u32 = 0x0200_0000;
pub const FW_VER_3X: u32 = 0x0300_0000;
pub const FW_VER_4X: u32 = 0x0400_0000;

/// Which interface the firmware speaks (`hw_atl_utils_initfw`); `None` for
/// zero (not running) or an unknown major.
#[must_use]
pub const fn iface(version: u32) -> Option<Iface> {
    if ver_match(FW_VER_1X, version) {
        Some(Iface::Fw1x)
    } else if ver_match(FW_VER_2X, version) || ver_match(FW_VER_3X, version) || ver_match(FW_VER_4X, version) {
        Some(Iface::Fw2x)
    } else {
        None
    }
}

/// `major.minor.build` for the log (8.8.16 bits).
#[must_use]
pub const fn version_parts(version: u32) -> (u32, u32, u32) {
    (version >> 24, (version >> 16) & 0xFF, version & 0xFFFF)
}

/// How the firmware booted (`hw_atl_utils_soft_reset`): from the ROM boot
/// loader (RBL, `0x388` non-zero) or from flash (FLB, daisy-chain status not
/// `0x06000000`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boot {
    Rbl,
    Flb,
    /// Neither yet — keep polling.
    Unknown,
}

#[must_use]
pub const fn boot_mode(daisy_chain: u32, boot_exit_code: u32) -> Boot {
    if boot_exit_code != 0 {
        Boot::Rbl
    } else if daisy_chain != 0x0600_0000 {
        Boot::Flb
    } else {
        Boot::Unknown
    }
}

/// Marker written to `0x388` before an RBL restart.
pub const RBL_MARK: u32 = 0xDEAD;
/// RBL status: the flash holds no firmware (host load not implemented).
pub const RBL_NO_FIRMWARE: u32 = 0xF1A7;

/// RBL restart outcome from `0x388 & 0xFFFF`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RblStatus {
    Waiting,
    NoFirmware,
    Booted,
}

#[must_use]
pub const fn rbl_status(reg: u32) -> RblStatus {
    match reg & 0xFFFF {
        0 | RBL_MARK => RblStatus::Waiting,
        RBL_NO_FIRMWARE => RblStatus::NoFirmware,
        _ => RblStatus::Booted,
    }
}

/// `GLB_SOFT_RES` with the global software reset bit 15 set and bit 14
/// cleared — FLB keeps only the low 16 bits (`gsr & 0xBFFF`), RBL all.
#[must_use]
pub const fn soft_reset_word(gsr: u32, flb: bool) -> u32 {
    let keep = if flb { 0xBFFF } else { 0xFFFF_BFFF };
    (gsr & keep) | 0x8000
}

// ---- rates ----

/// Rates in the driver's own mask (`AQ_NIC_RATE_*`).
pub const RATE_10G: u32 = 1 << 0;
pub const RATE_5G: u32 = 1 << 1;
pub const RATE_2G5: u32 = 1 << 2;
pub const RATE_1G: u32 = 1 << 3;
pub const RATE_100M: u32 = 1 << 4;
pub const RATE_10M: u32 = 1 << 5;

/// The rates a card advertises (`link_speed_msk` of its caps): everything
/// up to its top speed from 100M (A1) or 10M (A2) on.
#[must_use]
pub const fn rates_for(model: &crate::Model) -> u32 {
    let mut mask = RATE_100M | RATE_1G;
    if model.max_mbps >= 2_500 {
        mask |= RATE_2G5;
    }
    if model.max_mbps >= 5_000 {
        mask |= RATE_5G;
    }
    if model.max_mbps >= 10_000 {
        mask |= RATE_10G;
    }
    if matches!(model.generation, crate::ids::Gen::A2) {
        mask |= RATE_10M;
    }
    mask
}

// FW 2.x rate bits (`enum hw_atl_fw2x_rate`) in `0x368` and `0x370`.
pub const FW2X_RATE_100M: u32 = 0x20;
pub const FW2X_RATE_1G: u32 = 0x100;
pub const FW2X_RATE_2G5: u32 = 0x200;
pub const FW2X_RATE_5G: u32 = 0x400;
pub const FW2X_RATE_10G: u32 = 0x800;

/// `link_speed_mask_2fw2x_ratemask`.
#[must_use]
pub const fn fw2x_rates(mask: u32) -> u32 {
    let mut rate = 0;
    if mask & RATE_10G != 0 {
        rate |= FW2X_RATE_10G;
    }
    if mask & RATE_5G != 0 {
        rate |= FW2X_RATE_5G;
    }
    if mask & RATE_2G5 != 0 {
        rate |= FW2X_RATE_2G5;
    }
    if mask & RATE_1G != 0 {
        rate |= FW2X_RATE_1G;
    }
    if mask & RATE_100M != 0 {
        rate |= FW2X_RATE_100M;
    }
    rate
}

/// Link speed from the FW 2.x state register (`aq_fw2x_update_link_status`);
/// 0 = no link.
#[must_use]
pub const fn fw2x_link_mbps(state: u32) -> u32 {
    if state & FW2X_RATE_10G != 0 {
        10_000
    } else if state & FW2X_RATE_5G != 0 {
        5_000
    } else if state & FW2X_RATE_2G5 != 0 {
        2_500
    } else if state & FW2X_RATE_1G != 0 {
        1_000
    } else if state & FW2X_RATE_100M != 0 {
        100
    } else {
        0
    }
}

// FW 2.x control bits in `0x36C` (`enum hw_atl_fw2x_ctrl` / `caps_hi`).
pub const FW2X_CTRL_PAUSE: u32 = 1 << 3;
pub const FW2X_CTRL_ASYM_PAUSE: u32 = 1 << 4;
/// EEE at 1G/2.5G/5G/10G (bits 8–11).
pub const FW2X_CTRL_EEE: u32 = 0xF << 8;
pub const FW2X_CTRL_LINK_DROP: u32 = 1 << 22;

/// `aq_fw2x_set_state(MPI_INIT)`: link drop off, EEE off, pause in both
/// directions advertised (`AQ_NIC_FC_FULL`).
#[must_use]
pub const fn fw2x_control2_init(old: u32) -> u32 {
    (old & !(FW2X_CTRL_LINK_DROP | FW2X_CTRL_EEE | FW2X_CTRL_PAUSE | FW2X_CTRL_ASYM_PAUSE))
        | FW2X_CTRL_PAUSE
        | FW2X_CTRL_ASYM_PAUSE
}

/// `aq_fw2x_set_state(MPI_DEINIT)`: ask for the link to drop.
#[must_use]
pub const fn fw2x_control2_deinit(old: u32) -> u32 {
    old | FW2X_CTRL_LINK_DROP
}

// FW 1.x (`hw_atl_utils_mpi_*`).
pub const MPI_STATE_MASK: u32 = 0xFF;
pub const MPI_SPEED_MASK: u32 = 0x00FF_0000;
pub const MPI_DIRTY_WAKE: u32 = 0x0200_0000;

/// `enum hal_atl_utils_fw_state_e`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MpiState {
    Deinit = 0,
    Reset = 1,
    Init = 2,
    Power = 4,
}

/// `hw_atl_utils_mpi_set_state`: new state in 7:0; dirty wake raised on
/// DEINIT/POWER, cleared otherwise.
#[must_use]
pub const fn fw1x_control_state(old: u32, state: MpiState) -> u32 {
    let mut v = old & !MPI_STATE_MASK;
    v |= state as u32;
    if matches!(state, MpiState::Deinit | MpiState::Power) {
        v | MPI_DIRTY_WAKE
    } else {
        v & !MPI_DIRTY_WAKE
    }
}

/// `hw_atl_utils_mpi_set_speed`: the rate mask in 23:16. Linux hands FW 1.x
/// its own `AQ_NIC_RATE_*` mask unchanged, and so do we.
#[must_use]
pub const fn fw1x_control_speed(old: u32, mask: u32) -> u32 {
    (old & !MPI_SPEED_MASK) | ((mask << 16) & MPI_SPEED_MASK)
}

// FW 1.x state rate bits (`HAL_ATLANTIC_RATE_*`).
pub const HAL_RATE_10G: u32 = 1 << 0;
pub const HAL_RATE_5G: u32 = 1 << 1;
pub const HAL_RATE_5GSR: u32 = 1 << 2;
pub const HAL_RATE_2G5: u32 = 1 << 3;
pub const HAL_RATE_1G: u32 = 1 << 4;
pub const HAL_RATE_100M: u32 = 1 << 5;

/// Link speed from the FW 1.x state register (`hw_atl_utils_mpi_get_link_status`):
/// `Some(0)` no link, `None` a value Linux calls busy (several bits).
#[must_use]
pub const fn fw1x_link_mbps(state: u32) -> Option<u32> {
    match state >> 16 {
        0 => Some(0),
        HAL_RATE_10G => Some(10_000),
        HAL_RATE_5G | HAL_RATE_5GSR => Some(5_000),
        HAL_RATE_2G5 => Some(2_500),
        HAL_RATE_1G => Some(1_000),
        HAL_RATE_100M => Some(100),
        _ => None,
    }
}

/// Factory address from efuse words 40 and 41: each word is big-endian
/// (`__swab32` then the first six bytes).
#[must_use]
pub const fn mac_from_efuse(w40: u32, w41: u32) -> [u8; 6] {
    let a = w40.to_be_bytes();
    let b = w41.to_be_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1]]
}

/// Byte address of the MAC inside the efuse.
#[must_use]
pub const fn efuse_mac_address(efuse: u32) -> u32 {
    efuse + 40 * 4
}

/// A usable station address: not multicast, not all zero/ones
/// (`is_valid_ether_addr` and Linux's own `mac[0..3] == 0` check).
#[must_use]
pub const fn mac_valid(mac: &[u8; 6]) -> bool {
    mac[0] & 1 == 0 && (mac[0] | mac[1] | mac[2]) != 0 && !(mac[0] == 0xFF && mac[1] == 0xFF && mac[2] == 0xFF)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{VENDOR_AQUANTIA, lookup};

    #[test]
    fn revisions() {
        assert_eq!(revision(0x0000_0101), Revision::A0);
        assert_eq!(revision(0x0000_0102), Revision::B0);
        assert_eq!(revision(0x0000_010A), Revision::B1);
        assert_eq!(revision(0x0000_0003), Revision::Unknown(3));
        assert!(Revision::B1.b1_mailbox() && !Revision::B0.b1_mailbox());
    }

    #[test]
    fn firmware_versions() {
        assert_eq!(iface(0x0105_0006), Some(Iface::Fw1x));
        assert_eq!(iface(0x0105_002C), Some(Iface::Fw1x));
        assert_eq!(iface(0x0105_0005), None);
        assert_eq!(iface(0x0201_0032), Some(Iface::Fw2x));
        assert_eq!(iface(0x0301_0039), Some(Iface::Fw2x));
        assert_eq!(iface(0x0401_0010), Some(Iface::Fw2x));
        assert_eq!(iface(0), None);
        assert_eq!(iface(0x0500_0000), None);
        assert_eq!(version_parts(0x0301_0039), (3, 1, 0x39));
    }

    #[test]
    fn boot_detection() {
        assert_eq!(boot_mode(0x0600_0000, 0), Boot::Unknown);
        assert_eq!(boot_mode(0x0600_0010, 0), Boot::Flb);
        assert_eq!(boot_mode(0x0600_0000, 0x1234), Boot::Rbl);
        assert_eq!(rbl_status(0xDEAD), RblStatus::Waiting);
        assert_eq!(rbl_status(0), RblStatus::Waiting);
        assert_eq!(rbl_status(0x0001_F1A7), RblStatus::NoFirmware);
        assert_eq!(rbl_status(0xABCD), RblStatus::Booted);
        assert_eq!(soft_reset_word(0xFFFF_FFFF, true), 0xBFFF);
        assert_eq!(soft_reset_word(0xFFFF_FFFF, false), 0xFFFF_BFFF);
        assert_eq!(soft_reset_word(0, false), 0x8000);
    }

    #[test]
    fn rates_per_card() {
        let m = |d| lookup(VENDOR_AQUANTIA, d).unwrap();
        assert_eq!(rates_for(m(0x07B1)), RATE_10G | RATE_5G | RATE_2G5 | RATE_1G | RATE_100M);
        assert_eq!(rates_for(m(0x08B1)), RATE_5G | RATE_2G5 | RATE_1G | RATE_100M);
        assert_eq!(rates_for(m(0x09B1)), RATE_2G5 | RATE_1G | RATE_100M);
        assert_eq!(rates_for(m(0x04C0)), 0x3F);
        assert_eq!(rates_for(m(0x11C0)), RATE_1G | RATE_100M | RATE_10M);
        assert_eq!(fw2x_rates(rates_for(m(0x07B1))), 0xF20);
        assert_eq!(fw2x_rates(RATE_10M), 0);
    }

    #[test]
    fn fw2x_words() {
        assert_eq!(fw2x_link_mbps(0), 0);
        assert_eq!(fw2x_link_mbps(0x800), 10_000);
        assert_eq!(fw2x_link_mbps(0x200 | 0x1_0000), 2_500);
        assert_eq!(fw2x_link_mbps(0x20), 100);
        assert_eq!(fw2x_control2_init(FW2X_CTRL_LINK_DROP | (1 << 8) | (1 << 30)), (1 << 30) | 0x18);
        assert_eq!(fw2x_control2_deinit(0), 1 << 22);
    }

    #[test]
    fn fw1x_words() {
        assert_eq!(fw1x_control_state(0x0012_0004 | MPI_DIRTY_WAKE, MpiState::Init), 0x0012_0002);
        assert_eq!(fw1x_control_state(0x0012_0002, MpiState::Deinit), 0x0012_0000 | MPI_DIRTY_WAKE);
        assert_eq!(fw1x_control_speed(0x02FF_0002, 0x1F), 0x021F_0002);
        assert_eq!(fw1x_link_mbps(0), Some(0));
        assert_eq!(fw1x_link_mbps(0x0001_0002), Some(10_000));
        assert_eq!(fw1x_link_mbps(0x0004_0002), Some(5_000));
        assert_eq!(fw1x_link_mbps(0x0010_0002), Some(1_000));
        assert_eq!(fw1x_link_mbps(0x0011_0002), None);
    }

    #[test]
    fn factory_address() {
        // efuse words as the MCP stores them: 00:17:B6 | 01:02:03.
        assert_eq!(mac_from_efuse(0x0017_B601, 0x0203_0000), [0x00, 0x17, 0xB6, 0x01, 0x02, 0x03]);
        assert_eq!(efuse_mac_address(0x1_0000), 0x1_00A0);
        assert!(mac_valid(&[0x00, 0x17, 0xB6, 1, 2, 3]));
        assert!(!mac_valid(&[0x01, 0x17, 0xB6, 1, 2, 3]));
        assert!(!mac_valid(&[0; 6]));
        assert!(!mac_valid(&[0xFF; 6]));
    }
}
