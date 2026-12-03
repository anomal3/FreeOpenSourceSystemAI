//! The A2 (Antigua, `hw_atl2`) firmware interface and receive filter
//! words (`hw_atl2_utils.h`, `hw_atl2_utils_fw.c`, `hw_atl2_internal.h`).
//!
//! The driver writes requests into the shared "IN" buffer (`0x12000`),
//! raises `HOST_FINISHED_WRITE` and waits for the firmware to clear
//! `MCP_FINISHED_READ`; the firmware publishes its state in the "OUT"
//! buffer (`0x13000`), guarded by a transaction counter: two 16-bit halves
//! that are equal when the buffer is consistent; a block read is good when
//! the counter was consistent and unchanged before and after it.
//!
//! Offsets are those of `struct fw_interface_in`/`fw_interface_out`
//! (checked against the C layout when this file was written); bitfields
//! are little-endian, first field in bit 0.

// ---- fw_interface_in ----
pub const IN_MTU: usize = 0;
pub const IN_MAC_ADDRESS: usize = 8;
pub const IN_LINK_CONTROL: usize = 16;
pub const IN_LINK_OPTIONS: usize = 24;

// ---- fw_interface_out ----
pub const OUT_TRANSACTION_ID: usize = 0;
/// `version.bundle`: major 7:0, minor 15:8, build 31:16.
pub const OUT_VERSION_BUNDLE: usize = 4;
pub const OUT_LINK_STATUS: usize = 20;
pub const OUT_DEVICE_LINK_CAPS: usize = 1608;
pub const OUT_LKP_LINK_CAPS: usize = 1632;
/// `filter_caps` (12 bytes); the action resolver base index is byte 10.
pub const OUT_FILTER_CAPS: usize = 1908;
pub const FILTER_CAPS_DWORDS: usize = 3;

/// Jumbo MTU Linux hands the firmware (`HW_ATL2_MTU_JUMBO`).
pub const MTU_JUMBO: u32 = 16352;

/// `link_control.mode` (3:0): `AQ_HOST_MODE_ACTIVE` = 1, `SHUTDOWN` = 4.
pub const HOST_MODE_ACTIVE: u32 = 1;
pub const HOST_MODE_SHUTDOWN: u32 = 4;

#[must_use]
pub const fn link_control_mode(old: u32, mode: u32) -> u32 {
    (old & !0xF) | (mode & 0xF)
}

// `link_options_s` bits.
pub const LO_LINK_UP: u32 = 1 << 0;
pub const LO_RATE_10M_HD: u32 = 1 << 5;
pub const LO_RATE_100M_HD: u32 = 1 << 6;
pub const LO_RATE_1G_HD: u32 = 1 << 7;
pub const LO_RATE_10M: u32 = 1 << 8;
pub const LO_RATE_100M: u32 = 1 << 9;
pub const LO_RATE_1G: u32 = 1 << 10;
pub const LO_RATE_2P5G: u32 = 1 << 11;
pub const LO_RATE_N2P5G: u32 = 1 << 12;
pub const LO_RATE_5G: u32 = 1 << 13;
pub const LO_RATE_N5G: u32 = 1 << 14;
pub const LO_RATE_10G: u32 = 1 << 15;
/// EEE at 100M…10G (bits 20:16).
pub const LO_EEE: u32 = 0x1F << 16;
pub const LO_PAUSE_RX: u32 = 1 << 24;
pub const LO_PAUSE_TX: u32 = 1 << 25;
const LO_RATES: u32 = 0xFFE0;

/// `aq_a2_fw_set_link_speed` + `aq_a2_fw_set_state(MPI_INIT)`: link up, the
/// rates of `mask` (`fw::RATE_*`, N-BASE-T twins with their rate), EEE off,
/// pause both ways; the rest of the word kept.
#[must_use]
pub const fn link_options_up(old: u32, mask: u32) -> u32 {
    use crate::fw::{RATE_1G, RATE_2G5, RATE_5G, RATE_10G, RATE_10M, RATE_100M};
    let mut v = old & !(LO_RATES | LO_EEE | LO_PAUSE_RX | LO_PAUSE_TX);
    v |= LO_LINK_UP | LO_PAUSE_RX | LO_PAUSE_TX;
    if mask & RATE_10G != 0 {
        v |= LO_RATE_10G;
    }
    if mask & RATE_5G != 0 {
        v |= LO_RATE_5G | LO_RATE_N5G;
    }
    if mask & RATE_2G5 != 0 {
        v |= LO_RATE_2P5G | LO_RATE_N2P5G;
    }
    if mask & RATE_1G != 0 {
        v |= LO_RATE_1G;
    }
    if mask & RATE_100M != 0 {
        v |= LO_RATE_100M;
    }
    if mask & RATE_10M != 0 {
        v |= LO_RATE_10M;
    }
    v
}

/// `aq_a2_fw_set_state(MPI_DEINIT)`.
#[must_use]
pub const fn link_options_down(old: u32) -> u32 {
    old & !LO_LINK_UP
}

/// `link_status_s`: state 3:0, rate 7:4, pause tx 8, pause rx 9, EEE 10,
/// duplex 11.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkStatus {
    pub state: u8,
    /// 0 = no link.
    pub mbps: u32,
    pub full_duplex: bool,
}

/// `aq_a2_fw_update_link_status`.
#[must_use]
pub const fn link_status(word: u32) -> LinkStatus {
    let mbps = match (word >> 4) & 0xF {
        1 => 10,
        2 => 100,
        3 => 1_000,
        4 => 2_500,
        5 => 5_000,
        6 => 10_000,
        _ => 0,
    };
    LinkStatus { state: (word & 0xF) as u8, mbps, full_duplex: word & (1 << 11) != 0 }
}

/// Transaction counter consistent (both halves equal).
#[must_use]
pub const fn transaction_stable(word: u32) -> bool {
    word as u16 == (word >> 16) as u16
}

/// A block read between two counter reads is good
/// (`hw_atl2_shared_buffer_read_block`).
#[must_use]
pub const fn block_read_good(before: u32, after: u32) -> bool {
    transaction_stable(before) && transaction_stable(after) && before as u16 == after as u16
}

/// `hw_atl2_utils_get_fw_version`: the bundle version as
/// `major << 24 | minor << 16 | build`.
#[must_use]
pub const fn fw_version(bundle: u32) -> u32 {
    ((bundle & 0xFF) << 24) | (((bundle >> 8) & 0xFF) << 16) | (bundle >> 16)
}

/// `filter_caps.rslv_tbl_base_index` from its third dword; Linux multiplies
/// it by 8 to get the first record the driver may use.
#[must_use]
pub const fn art_base(filter_caps_dword2: u32) -> usize {
    ((filter_caps_dword2 >> 16) & 0xFF) as usize * 8
}

// ---- boot (`hw_atl2_utils_soft_reset`) ----
pub const BOOT_STARTED: u32 = 1 << 24;
pub const BOOT_CRASH_INIT: u32 = 1 << 27;
pub const BOOT_CODE_FAILED: u32 = 1 << 28;
pub const BOOT_FW_INIT_FAILED: u32 = 1 << 29;
pub const BOOT_FW_INIT_SUCCESS: u32 = 1 << 31;
pub const BOOT_FAILED: u32 = BOOT_CRASH_INIT | BOOT_CODE_FAILED | BOOT_FW_INIT_FAILED;
/// `AQ_A2_FW_BOOT_REQ_REBOOT`, written to `MIF_BOOT_REG`.
pub const BOOT_REQ_REBOOT: u32 = 1 << 0;

/// Where a reboot stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootState {
    /// The boot code has not started yet (or the card reads all ones).
    NotStarted,
    Running,
    Done,
    Failed,
    /// The ROM asks the host to load firmware: the flash has none.
    HostLoad,
}

#[must_use]
pub const fn boot_state(boot_reg: u32, host_req_int: u32) -> BootState {
    if boot_reg == u32::MAX {
        return BootState::NotStarted;
    }
    if boot_reg & BOOT_FAILED != 0 {
        return BootState::Failed;
    }
    if boot_reg & BOOT_FW_INIT_SUCCESS != 0 {
        return BootState::Done;
    }
    if host_req_int & crate::regs::A2_HOST_REQ_INT_READY != 0 {
        return BootState::HostLoad;
    }
    if boot_reg & BOOT_STARTED != 0 { BootState::Running } else { BootState::NotStarted }
}

// ---- receive filter tags and the action resolver table (ART) ----

pub const TAG_UC_MASK: u32 = 0x3F;
pub const TAG_ALLMC_MASK: u32 = 1 << 6;
pub const TAG_VLAN_MASK: u32 = 0xF << 10;
pub const TAG_UNTAG_MASK: u32 = 1 << 14;
pub const TAG_PCP_SHIFT: u32 = 29;
pub const TAG_PCP_MASK: u32 = 7 << TAG_PCP_SHIFT;
/// `HW_ATL2_RPF_TAG_BASE_UC`: tag of our unicast filter and of broadcast.
pub const TAG_BASE_UC: u32 = 1;

/// `HW_ATL2_ACTION(action, rss, index, valid)`.
#[must_use]
pub const fn action(act: u32, rss: u32, index: u32, valid: u32) -> u32 {
    ((act & 3) << 8) | ((rss & 1) << 7) | ((index & 0x3F) << 2) | (valid & 1)
}
pub const ACTION_DROP: u32 = action(0, 0, 0, 1);
pub const ACTION_DISABLE: u32 = action(0, 0, 0, 0);
#[must_use]
pub const fn action_assign_tc(tc: u32) -> u32 {
    action(1, 1, tc, 1)
}

/// ART slots relative to the firmware's base (`enum HW_ATL2_RPF_ART_INDEX`).
pub const ART_L2_PROMISC_OFF: usize = 0;
pub const ART_VLAN_PROMISC_OFF: usize = 1;
/// `HW_ATL2_RPF_PCP_TO_TC_INDEX` = 8 + 16 + 16 + `HW_ATL_VLAN_MAX_FILTERS`.
pub const ART_PCP_TO_TC: usize = 56;

/// One ART record: slot, requested tag, tag mask, action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtRecord {
    pub slot: usize,
    pub tag: u32,
    pub mask: u32,
    pub action: u32,
}

/// The records of `hw_atl2_hw_init_new_rx_filters` + packet filter for one
/// traffic class, not promiscuous, VLAN promiscuous: frames that match
/// neither our unicast/broadcast tag nor all-multicast are dropped; the
/// VLAN drop rule is off; every 802.1p priority goes to TC 0.
#[must_use]
pub fn art_records(base: usize) -> [ArtRecord; 10] {
    let mut out = [ArtRecord { slot: 0, tag: 0, mask: 0, action: 0 }; 10];
    out[0] = ArtRecord { slot: base + ART_L2_PROMISC_OFF, tag: 0, mask: TAG_UC_MASK | TAG_ALLMC_MASK, action: ACTION_DROP };
    out[1] = ArtRecord { slot: base + ART_VLAN_PROMISC_OFF, tag: 0, mask: TAG_VLAN_MASK | TAG_UNTAG_MASK, action: ACTION_DISABLE };
    let mut pcp = 0;
    while pcp < 8 {
        out[2 + pcp] = ArtRecord {
            slot: base + ART_PCP_TO_TC + pcp,
            tag: (pcp as u32) << TAG_PCP_SHIFT,
            mask: TAG_PCP_MASK,
            action: action_assign_tc(0),
        };
        pcp += 1;
    }
    out
}

/// `hw_atl2_hw_queue_to_tc_map_set` in 8-TC mode (4 queues per TC): the
/// value of the receive map register `reg` (8 queues × 4 bits) and of the
/// transmit one (4 queues × 8 bits).
#[must_use]
pub const fn rx_q_tc_map(reg: usize) -> u32 {
    let mut v = 0;
    let mut i = 0;
    while i < 8 {
        let q = reg * 8 + i;
        v |= ((q / 4) as u32) << (i * 4);
        i += 1;
    }
    v
}

#[must_use]
pub const fn tx_q_tc_map(reg: usize) -> u32 {
    let mut v = 0;
    let mut i = 0;
    while i < 4 {
        let q = reg * 4 + i;
        v |= ((q / 4) as u32) << (i * 8);
        i += 1;
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fw::*;

    #[test]
    fn link_options() {
        let all = RATE_10G | RATE_5G | RATE_2G5 | RATE_1G | RATE_100M | RATE_10M;
        let v = link_options_up(0, all);
        assert_eq!(v & LO_LINK_UP, 1);
        assert_eq!(v & 0xFF00, 0xFF00);
        assert_eq!(v & (LO_RATE_10M_HD | LO_RATE_100M_HD | LO_RATE_1G_HD), 0);
        assert_eq!(v, 0x0300_FF01);
        // AQC116C: 1G/100M/10M only; an old 10G request and EEE are cleared,
        // unrelated bits (downshift 27) kept.
        let v = link_options_up(LO_RATE_10G | LO_EEE | (1 << 27), RATE_1G | RATE_100M | RATE_10M);
        assert_eq!(v, (1 << 27) | LO_PAUSE_RX | LO_PAUSE_TX | LO_RATE_1G | LO_RATE_100M | LO_RATE_10M | LO_LINK_UP);
        assert_eq!(link_options_down(v) & LO_LINK_UP, 0);
        assert_eq!(link_control_mode(0xFFFF_FFF4, HOST_MODE_ACTIVE), 0xFFFF_FFF1);
    }

    #[test]
    fn link_status_decode() {
        assert_eq!(link_status(0), LinkStatus { state: 0, mbps: 0, full_duplex: false });
        assert_eq!(link_status(0x0000_0862), LinkStatus { state: 2, mbps: 10_000, full_duplex: true });
        assert_eq!(link_status(0x0000_0842).mbps, 2_500);
        assert_eq!(link_status(0x0000_0832).mbps, 1_000);
        assert_eq!(link_status(0x0000_0812).mbps, 10);
        assert_eq!(link_status(0x0000_0072).mbps, 0);
    }

    #[test]
    fn transactions_and_versions() {
        assert!(transaction_stable(0x0005_0005));
        assert!(!transaction_stable(0x0006_0005));
        assert!(block_read_good(0x0005_0005, 0x0005_0005));
        assert!(!block_read_good(0x0005_0005, 0x0006_0006));
        assert!(!block_read_good(0x0005_0004, 0x0005_0005));
        // bundle 1.0.10 stored as major, minor, build(16).
        assert_eq!(fw_version(0x000A_0001), 0x0100_000A);
        assert!(ver_match(0x0100_0000, fw_version(0x000A_0001)));
        assert_eq!(art_base(0x0010_0000 | 0x2000_0000), 128);
    }

    #[test]
    fn boot() {
        assert_eq!(boot_state(0, 0), BootState::NotStarted);
        assert_eq!(boot_state(u32::MAX, 0), BootState::NotStarted);
        assert_eq!(boot_state(BOOT_STARTED, 0), BootState::Running);
        assert_eq!(boot_state(BOOT_STARTED | BOOT_FW_INIT_SUCCESS, 0), BootState::Done);
        assert_eq!(boot_state(BOOT_STARTED | BOOT_CODE_FAILED, 0), BootState::Failed);
        assert_eq!(boot_state(BOOT_STARTED, 1), BootState::HostLoad);
    }

    #[test]
    fn resolver() {
        assert_eq!(ACTION_DROP, 1);
        assert_eq!(ACTION_DISABLE, 0);
        assert_eq!(action_assign_tc(0), 0x181);
        assert_eq!(action_assign_tc(3), 0x18D);
        let r = art_records(16);
        assert_eq!(r[0], ArtRecord { slot: 16, tag: 0, mask: 0x7F, action: 1 });
        assert_eq!(r[1].slot, 17);
        assert_eq!(r[1].mask, 0x7C00);
        assert_eq!(r[9], ArtRecord { slot: 16 + 56 + 7, tag: 7 << 29, mask: 7 << 29, action: 0x181 });
    }

    #[test]
    fn queue_maps() {
        // Queues 0-3 → TC0, 4-7 → TC1, …
        assert_eq!(rx_q_tc_map(0), 0x1111_0000);
        assert_eq!(rx_q_tc_map(3), 0x7777_6666);
        assert_eq!(tx_q_tc_map(0), 0);
        assert_eq!(tx_q_tc_map(1), 0x0101_0101);
        assert_eq!(tx_q_tc_map(7), 0x0707_0707);
    }
}
