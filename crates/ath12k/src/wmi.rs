//! WMI — Wireless Module Interface: the TLV command/event protocol the host
//! speaks to the WCN7850 firmware once HTC has connected the `WMI_CONTROL`
//! service (see [`crate::htc`]). Everything here is pure byte logic: builders
//! return complete WMI messages (4-byte command header + TLVs) that the kernel
//! hands to HTC unchanged; [`parse_event`] turns a received WMI payload (HTC
//! header already stripped) into an [`Event`].
//!
//! Sources: Linux `ath12k/wmi.c`, `wmi.h`, `wifi7/wmi.c`
//! (`ath12k_wifi7_wmi_init_wcn7850`), `wifi7/hw.c` (WCN7850 `hw_params`),
//! `core.c` (`ath12k_core_start`), `mac.c`, `reg.c`, `peer.c`, `dp.c`.
//! Every number below was re-typed from those headers and every struct
//! offset was checked against the packed C layout; no code is copied.
//!
//! # Framing
//!
//! * Command header (`struct wmi_cmd_hdr`): one little-endian `u32`; bits
//!   23:0 are the command / event id (`WMI_CMD_HDR_CMD_ID`), the upper byte
//!   is zero on transmit and ignored on receive.
//! * TLV header (`struct wmi_tlv`): one `u32`; bits 31:16 = tag
//!   (`WMI_TLV_TAG`), bits 15:0 = length of the value **excluding** the
//!   header (`WMI_TLV_LEN`).
//! * Fixed-parameter structs (`*_cmd`, `*_params`) begin with their own TLV
//!   header; Linux writes `ath12k_wmi_tlv_cmd_hdr(tag, sizeof(struct))`,
//!   i.e. len = struct size − 4.
//! * Arrays: `WMI_TAG_ARRAY_UINT32` (0x10), `_BYTE` (0x11, value padded with
//!   zeros to 4 bytes, length = padded length), `_STRUCT` (0x12, members are
//!   themselves TLVs) and `_FIXED_STRUCT` (0x13, packed C structs without
//!   per-member headers). Every message is a multiple of 4 bytes.
//! * Two Linux quirks are reproduced byte for byte: the `ARRAY_STRUCT`
//!   header of `WMI_SCAN_CHAN_LIST_CMDID` carries `28·n − 4`, and each
//!   `WLAN_HOST_MEMORY_CHUNK` member of `WMI_INIT_CMDID` carries len 16
//!   (header included). The firmware accepts both because it walks the
//!   members by count.
//!
//! # Bring-up sequence (WCN7850, `single_pdev_only`, pdev_id 0)
//!
//! After HTC connected `WMI_CONTROL` and sent SETUP_COMPLETE_EX:
//!
//! 1. Wait `WMI_SERVICE_READY_EVENTID` ([`ServiceReady`]): target caps
//!    (`num_rf_chains` → chain masks), legacy service bitmap (services
//!    0..127). Memory requests are normally 0 on WCN7850 (its memory comes
//!    through QMI); ath12k never sends host memory chunks.
//! 2. Also arriving now: `WMI_SERVICE_AVAILABLE_EVENTID`
//!    ([`ServiceAvailable`], services 128..461) — merge it into the same
//!    [`ServiceMap`].
//! 3. Wait `WMI_SERVICE_READY_EXT_EVENTID` ([`ServiceReadyExt`]: hw modes,
//!    MAC/PHY caps per band — HT/VHT/HE caps, chain masks, supported bands —
//!    and per-PHY regulatory caps with 2/5 GHz channel ranges). If service
//!    [`service::EXT2_MSG`] is set, also wait `WMI_SERVICE_READY_EXT2_EVENTID`
//!    ([`ServiceReadyExt2`]; read `target_cap_flags` → peer metadata
//!    version). Linux completes "service ready" after EXT (no EXT2 service)
//!    or after EXT2. Nothing has to be answered to these events except INIT.
//! 4. Send [`init`] with [`ResourceConfig::wcn7850`] (no memory chunks, no
//!    hw-mode TLV because WCN7850 is `single_pdev_only`).
//! 5. Wait `WMI_READY_EVENTID` ([`Ready`]: status must be 0, MAC address).
//! 6. Send [`pdev_set_hw_mode`]`(0, hw_mode::DBS)` — `ath12k_core_start`
//!    does this for single-pdev chips; the firmware answers with
//!    `WMI_PDEV_SET_HW_MODE_RESP_EVENTID` (0x4010, Linux ignores it).
//! 7. The firmware sends `WMI_REG_CHAN_LIST_CC_EXT_EVENTID` ([`RegChanList`])
//!    with its default country; Linux builds the channel list from it. With
//!    `current_cc_support` (WCN7850) a user country is applied with
//!    [`set_current_country`], answered by another REG_CHAN_LIST event.
//! 8. Radio start (`ath12k_mac_start`, mandatory before scanning):
//!    [`pdev_start_defaults`] = PDEV params PMF_QOS=1, DYNAMIC_BW=1,
//!    ARP_AC_OVERRIDE=0, DFS phyerr offload enable, MESH_MCAST_ENABLE=1,
//!    TX/RX chain masks, then [`scan_chan_list`] (all enabled channels,
//!    split per [`scan_chan_list_split`]). Optional: IDLE_PS_CONFIG=1 (Linux
//!    enables idle power save; leave it out to keep the chip awake),
//!    `WMI_LRO_CONFIG` (random Toeplitz seeds, only matters for hashed REO
//!    steering), thermal throttling config, BIOS SAR/GEO tables.
//!
//! # Scan
//!
//! 1. Create the station vdev ([`vdev_create`] with [`VdevCreate::sta`]) —
//!    no event — followed by [`sta_vdev_setup`] (encap/decap, NSS, station
//!    power-save params, power save off, RTS threshold).
//! 2. [`start_scan`] with [`StartScan::new`]: channels as MHz, SSIDs (an
//!    empty SSID `b""` = wildcard active probe; no SSIDs at all = passive
//!    scan, as mac.c does), extra IEs (probe request body after SSID).
//! 3. Wait (≤ 1 s) `WMI_SCAN_EVENTID` type `STARTED` (or `START_FAILED`).
//!    Then `FOREIGN_CHAN` per channel, `WMI_MGMT_RX_EVENTID` for every beacon
//!    / probe response ([`MgmtRx`]), `WMI_CHAN_INFO_EVENTID` (ignorable).
//! 4. Finished on `COMPLETED` (any reason) or `DEQUEUED`. Abort with
//!    [`stop_scan`] and wait for `COMPLETED` reason `CANCELLED` (≤ 3 s).
//! 5. If service [`service::OFFLOAD_11D`]: Linux starts
//!    [`start_11d_scan`] (period 600 s) after the first scan; optional.
//!
//! # Connect (non-MLO station, WPA2/WPA3)
//!
//! WCN7850 has `vdev_start_delay`: the AP peer must exist before the vdev
//! is started.
//! 1. [`peer_create`]`(vdev, bssid, peer_type 0)` → wait the HTT T2H
//!    PEER_MAP message on the data path (WMI has no event for it).
//! 2. [`peer_set_param`] `SET_DEFAULT_ROUTING` = `1 | (1 << 1)` (hash
//!    enable, REO destination ring 1), then for tid 0..=16
//!    [`peer_rx_reorder_queue_setup`] (REO queue descriptor address, BA
//!    window 1) — both from `ath12k_dp_peer_setup`.
//! 3. [`vdev_start`] ([`VdevStart::sta`], AP channel, beacon interval,
//!    DTIM) → wait `WMI_VDEV_START_RESP_EVENTID`, status must be 0 (≤ 5 s).
//! 4. Authentication / association frames: [`mgmt_tx_send`] (frame in a
//!    DMA buffer, first 64 bytes copied inline, `chanfreq` 0 on the
//!    operating channel) → `WMI_MGMT_TX_COMPLETION_EVENTID` (status 0 =
//!    acked); replies come as `WMI_MGMT_RX_EVENTID`. SAE (WPA3) is just more
//!    auth frames.
//! 5. After the association response (`ath12k_bss_assoc`): optional
//!    `VDEV_SET_PARAM SET_HEMU_MODE`; [`peer_assoc`] (`is_assoc`,
//!    `need_ptk_4_way` → firmware keeps the peer unauthorized) → wait
//!    `WMI_PEER_ASSOC_CONF_EVENTID` (≤ 1 s); [`vdev_up`]`(vdev, aid,
//!    bssid)`; `VDEV_SET_PARAM DTIM_POLICY = STICK`;
//!    [`sta_powersave_mode`]`(vdev, false)` keeps power save off.
//! 6. EAPOL 4-way handshake runs over the data path (TCL/REO, not WMI).
//! 7. [`vdev_install_key`]: **pairwise first** (WCN7850 firmware requires
//!    it; Linux caches an early group key), wait
//!    `WMI_VDEV_INSTALL_KEY_COMPLETE_EVENTID` status 0; then the group key
//!    (key index 1/2, `flags` GROUP, `mac` = BSSID), wait again; IGTK (BIP)
//!    optional.
//! 8. [`peer_set_param`] `AUTHORIZE` = 1 → associated, data flows.
//!
//! Disconnect: [`vdev_down`]; [`peer_delete`] → `WMI_PEER_DELETE_RESP_EVENTID`
//! (+ HTT PEER_UNMAP); [`vdev_stop`] → `WMI_VDEV_STOPPED_EVENTID`. Link loss
//! is reported as `WMI_PEER_STA_KICKOUT_EVENTID` or `WMI_ROAM_EVENTID`
//! reason `BEACON_MISS`.
//!
//! # Services that matter
//!
//! [`service::EXT2_MSG`] (wait for EXT2), [`service::REG_CC_EXT_EVENT_SUPPORT`]
//! (sets the host flag in INIT so the firmware sends the CC_EXT regulatory
//! event — required by ath12k), [`service::PEER_METADATA_V1A_V1B_SUPPORT`]
//! (peer metadata version V1A in INIT and in the rx path),
//! [`service::WDS_NULL_FRAME_SUPPORT`] (INIT flag), [`service::OFFLOAD_11D`],
//! [`service::MBSS_PARAM_IN_VDEV_START_SUPPORT`] (no effect for a station).
//!
//! # Left out
//!
//! MLO (multi-link) parameters are emitted only as the empty arrays Linux
//! sends for non-MLO peers; EHT/MLO capability parsing of EXT2
//! (`mac_phy_caps_ext`), DMA ring caps, spectral, TWT, WoW, offloads (ARP,
//! GTK rekey, PNO), statistics, TPC power for 6 GHz (`VDEV_SET_TPC_POWER`),
//! roaming offload, beacon/AP commands, and the derivation of peer-assoc
//! rate/capability words from IEs (the caller fills [`PeerAssoc`]; the
//! `ath12k_peer_assoc_h_*` rules are summarized there).

use alloc::vec::Vec;

use crate::le32;

// ===========================================================================
// Framing
// ===========================================================================

/// `sizeof(struct wmi_cmd_hdr)`.
pub const CMD_HDR_LEN: usize = 4;
/// `TLV_HDR_SIZE`.
pub const TLV_HDR_LEN: usize = 4;
/// `WMI_CMD_HDR_CMD_ID` = GENMASK(23, 0).
pub const CMD_ID_MASK: u32 = 0x00ff_ffff;
/// `WMI_MGMT_SEND_DOWNLD_LEN` — bytes of a management frame copied inline.
pub const MGMT_SEND_DOWNLD_LEN: usize = 64;
/// `ATH12K_WMI_MAX_NUM_CHAN_PER_CMD`.
pub const MAX_NUM_CHAN_PER_CMD: usize = 58;
/// `WMI_MAX_MEM_REQS`.
pub const MAX_MEM_REQS: usize = 32;
/// `ATH12K_SCAN_ID` — scan id ath12k uses for every hw scan.
pub const SCAN_ID: u32 = 0xA000;
/// `ATH12K_INVAL_VDEV_STATS_ID`.
pub const INVALID_VDEV_STATS_ID: u32 = 0xFF;
/// `ATH12K_DEFAULT_NOISE_FLOOR` (dBm) — Linux adds it to the mgmt-rx SNR.
pub const DEFAULT_NOISE_FLOOR: i32 = -95;
/// `ATH12K_SCAN_11D_INTERVAL` (ms).
pub const SCAN_11D_INTERVAL_MS: u32 = 600_000;
/// `ATH12K_MIN_6GHZ_FREQ` = 5935 − 10.
pub const MIN_6GHZ_FREQ: u32 = 5925;
/// `ATH12K_MAX_6GHZ_FREQ` = 7115 + 10.
pub const MAX_6GHZ_FREQ: u32 = 7125;
/// Broadcast MAC address.
pub const BROADCAST: [u8; 6] = [0xff; 6];

/// TLV header word: `tag << 16 | len` (`WMI_TLV_TAG` / `WMI_TLV_LEN`).
#[must_use]
pub fn tlv_hdr(tag: u16, len: usize) -> u32 {
    (u32::from(tag) << 16) | (len as u32 & 0xffff)
}

/// Command header word (`le32_encode_bits(cmd_id, WMI_CMD_HDR_CMD_ID)`).
#[must_use]
pub fn cmd_hdr(cmd_id: u32) -> u32 {
    cmd_id & CMD_ID_MASK
}

/// Builds one WMI message: command header followed by TLVs. Offsets given
/// to the `set_*` methods are absolute positions in the message.
#[derive(Clone, Debug)]
pub struct TlvWriter {
    buf: Vec<u8>,
}

impl TlvWriter {
    /// Starts a message with the command header for `cmd_id`.
    #[must_use]
    pub fn new(cmd_id: u32) -> Self {
        let mut buf = Vec::with_capacity(128);
        buf.extend_from_slice(&cmd_hdr(cmd_id).to_le_bytes());
        TlvWriter { buf }
    }

    /// Current length in bytes (command header included).
    #[must_use]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// Always false: the command header is there from the start.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Appends a little-endian `u32`.
    pub fn put_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// Appends raw bytes.
    pub fn put_bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    /// Appends zeros up to the next multiple of 4.
    pub fn pad4(&mut self) {
        while self.buf.len() % 4 != 0 {
            self.buf.push(0);
        }
    }

    /// Appends a raw TLV header.
    pub fn put_tlv_hdr(&mut self, tag: u16, len: usize) {
        self.put_u32(tlv_hdr(tag, len));
    }

    /// Appends a fixed-parameter struct of `size` bytes (its TLV header
    /// included, len = `size − 4`, like `ath12k_wmi_tlv_cmd_hdr`), zeroed.
    /// Returns the offset of the struct (= of its header); field `x` at C
    /// offset `o` is then `set_u32(base + o, x)`.
    pub fn begin_fixed(&mut self, tag: u16, size: usize) -> usize {
        let at = self.buf.len();
        self.put_tlv_hdr(tag, size.saturating_sub(TLV_HDR_LEN));
        self.buf.resize(at + size.max(TLV_HDR_LEN), 0);
        at
    }

    /// Overwrites a `u32` at absolute offset `at` (ignored if out of range).
    pub fn set_u32(&mut self, at: usize, v: u32) {
        if let Some(d) = self.buf.get_mut(at..at + 4) {
            d.copy_from_slice(&v.to_le_bytes());
        }
    }

    /// Overwrites a `u64` at absolute offset `at` (ignored if out of range).
    pub fn set_u64(&mut self, at: usize, v: u64) {
        if let Some(d) = self.buf.get_mut(at..at + 8) {
            d.copy_from_slice(&v.to_le_bytes());
        }
    }

    /// Overwrites bytes at absolute offset `at` (ignored if out of range).
    pub fn set_bytes(&mut self, at: usize, b: &[u8]) {
        if let Some(d) = self.buf.get_mut(at..at + b.len()) {
            d.copy_from_slice(b);
        }
    }

    /// `WMI_TAG_ARRAY_BYTE` with `data`, zero-padded to 4 (len = padded).
    pub fn put_array_bytes(&mut self, data: &[u8]) {
        let padded = round4(data.len());
        self.put_tlv_hdr(tag::ARRAY_BYTE, padded);
        self.put_bytes(data);
        self.pad4();
    }

    /// `WMI_TAG_ARRAY_UINT32` with `vals`.
    pub fn put_array_u32(&mut self, vals: &[u32]) {
        self.put_tlv_hdr(tag::ARRAY_UINT32, vals.len() * 4);
        for &v in vals {
            self.put_u32(v);
        }
    }

    /// The finished message (padded to 4 bytes like `ath12k_wmi_alloc_skb`).
    #[must_use]
    pub fn finish(mut self) -> Vec<u8> {
        self.pad4();
        self.buf
    }
}

fn round4(n: usize) -> usize {
    (n + 3) & !3
}

/// MAC address in `struct ath12k_wmi_mac_addr_params` form (6 + 2 pad).
fn mac8(mac: &[u8; 6]) -> [u8; 8] {
    [mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], 0, 0]
}

// ===========================================================================
// Constants
// ===========================================================================

/// TLV tags (`enum wmi_tlv_tag`) used here.
pub mod tag {
    pub const ARRAY_UINT32: u16 = 0x10;
    pub const ARRAY_BYTE: u16 = 0x11;
    pub const ARRAY_STRUCT: u16 = 0x12;
    pub const ARRAY_FIXED_STRUCT: u16 = 0x13;
    pub const SERVICE_READY_EVENT: u16 = 0x20;
    pub const HAL_REG_CAPABILITIES: u16 = 0x21;
    pub const WLAN_HOST_MEM_REQ: u16 = 0x22;
    pub const READY_EVENT: u16 = 0x23;
    pub const SCAN_EVENT: u16 = 0x24;
    pub const VDEV_START_RESPONSE_EVENT: u16 = 0x28;
    pub const VDEV_STOPPED_EVENT: u16 = 0x29;
    pub const VDEV_INSTALL_KEY_COMPLETE_EVENT: u16 = 0x2a;
    pub const PEER_STA_KICKOUT_EVENT: u16 = 0x2b;
    pub const MGMT_RX_HDR: u16 = 0x2c;
    pub const ROAM_EVENT: u16 = 0x30;
    pub const INIT_CMD: u16 = 0x4a;
    pub const RESOURCE_CONFIG: u16 = 0x4b;
    pub const WLAN_HOST_MEMORY_CHUNK: u16 = 0x4c;
    pub const START_SCAN_CMD: u16 = 0x4d;
    pub const STOP_SCAN_CMD: u16 = 0x4e;
    pub const SCAN_CHAN_LIST_CMD: u16 = 0x4f;
    pub const CHANNEL: u16 = 0x50;
    pub const PDEV_SET_REGDOMAIN_CMD: u16 = 0x51;
    pub const PDEV_SET_PARAM_CMD: u16 = 0x52;
    pub const VDEV_CREATE_CMD: u16 = 0x56;
    pub const VDEV_DELETE_CMD: u16 = 0x57;
    pub const VDEV_START_REQUEST_CMD: u16 = 0x58;
    pub const VDEV_UP_CMD: u16 = 0x5c;
    pub const VDEV_STOP_CMD: u16 = 0x5d;
    pub const VDEV_DOWN_CMD: u16 = 0x5e;
    pub const VDEV_SET_PARAM_CMD: u16 = 0x5f;
    pub const VDEV_INSTALL_KEY_CMD: u16 = 0x60;
    pub const PEER_CREATE_CMD: u16 = 0x61;
    pub const PEER_DELETE_CMD: u16 = 0x62;
    pub const PEER_FLUSH_TIDS_CMD: u16 = 0x63;
    pub const PEER_SET_PARAM_CMD: u16 = 0x64;
    pub const PEER_ASSOC_COMPLETE_CMD: u16 = 0x65;
    pub const VHT_RATE_SET: u16 = 0x66;
    pub const STA_POWERSAVE_MODE_CMD: u16 = 0x6c;
    pub const STA_POWERSAVE_PARAM_CMD: u16 = 0x6d;
    pub const OFFLOAD_BCN_TX_STATUS_EVENT: u16 = 0xde;
    pub const VDEV_TXRX_STREAMS: u16 = 0x19b;
    pub const MGMT_TX_SEND_CMD: u16 = 0x1a6;
    pub const MGMT_TX_COMPL_EVENT: u16 = 0x1a7;
    pub const SERVICE_READY_EXT_EVENT: u16 = 0x1ac;
    pub const PEER_ASSOC_CONF_EVENT: u16 = 0x1b2;
    pub const VDEV_DELETE_RESP_EVENT: u16 = 0x1c2;
    pub const PEER_DELETE_RESP_EVENT: u16 = 0x1c3;
    pub const PDEV_SET_HW_MODE_CMD: u16 = 0x203;
    pub const MAC_PHY_CAPABILITIES: u16 = 0x210;
    pub const HW_MODE_CAPABILITIES: u16 = 0x211;
    pub const SOC_MAC_PHY_HW_MODE_CAPS: u16 = 0x212;
    pub const HAL_REG_CAPABILITIES_EXT: u16 = 0x213;
    pub const SOC_HAL_REG_CAPABILITIES: u16 = 0x214;
    pub const REORDER_QUEUE_SETUP_CMD: u16 = 0x225;
    pub const SERVICE_AVAILABLE_EVENT: u16 = 0x22f;
    pub const PDEV_BAND_TO_MAC: u16 = 0x24b;
    pub const PDEV_DFS_PHYERR_OFFLOAD_ENABLE_CMD: u16 = 0x250;
    pub const SET_CURRENT_COUNTRY_CMD: u16 = 0x25f;
    /// `WMI_TAG_11D_SCAN_START_CMD`.
    pub const START_11D_SCAN_CMD: u16 = 0x262;
    /// `WMI_TAG_11D_SCAN_STOP_CMD`.
    pub const STOP_11D_SCAN_CMD: u16 = 0x263;
    /// `WMI_TAG_11D_NEW_COUNTRY_EVENT`.
    pub const NEW_COUNTRY_11D_EVENT: u16 = 0x264;
    pub const HE_RATE_SET: u16 = 0x285;
    pub const SET_INIT_COUNTRY_CMD: u16 = 0x287;
    pub const SERVICE_READY_EXT2_EVENT: u16 = 0x334;
    pub const REGULATORY_RULE_EXT_STRUCT: u16 = 0x3a9;
    pub const REG_CHAN_LIST_CC_EXT_EVENT: u16 = 0x3aa;
    pub const EHT_RATE_SET: u16 = 0x3c4;
    pub const MLO_PEER_CREATE_PARAMS: u16 = 0x3d5;
    pub const MLO_VDEV_CREATE_PARAMS: u16 = 0x3d7;
}

/// Command ids (`enum wmi_tlv_cmd_id`; group << 12 | n).
pub mod cmd {
    pub const INIT: u32 = 0x1;
    pub const START_SCAN: u32 = 0x3001;
    pub const STOP_SCAN: u32 = 0x3002;
    pub const SCAN_CHAN_LIST: u32 = 0x3003;
    pub const SCAN_PROB_REQ_OUI: u32 = 0x3006;
    pub const PDEV_SET_REGDOMAIN: u32 = 0x4001;
    pub const PDEV_SET_PARAM: u32 = 0x4003;
    pub const PDEV_SET_HW_MODE: u32 = 0x401e;
    pub const VDEV_CREATE: u32 = 0x5001;
    pub const VDEV_DELETE: u32 = 0x5002;
    pub const VDEV_START_REQUEST: u32 = 0x5003;
    pub const VDEV_RESTART_REQUEST: u32 = 0x5004;
    pub const VDEV_UP: u32 = 0x5005;
    pub const VDEV_STOP: u32 = 0x5006;
    pub const VDEV_DOWN: u32 = 0x5007;
    pub const VDEV_SET_PARAM: u32 = 0x5008;
    pub const VDEV_INSTALL_KEY: u32 = 0x5009;
    pub const VDEV_SET_TPC_POWER: u32 = 0x502b;
    pub const PEER_CREATE: u32 = 0x6001;
    pub const PEER_DELETE: u32 = 0x6002;
    pub const PEER_FLUSH_TIDS: u32 = 0x6003;
    pub const PEER_SET_PARAM: u32 = 0x6004;
    pub const PEER_ASSOC: u32 = 0x6005;
    pub const PEER_REORDER_QUEUE_SETUP: u32 = 0x6013;
    pub const PEER_REORDER_QUEUE_REMOVE: u32 = 0x6014;
    pub const MGMT_TX_SEND: u32 = 0x7008;
    pub const STA_POWERSAVE_MODE: u32 = 0x9001;
    pub const STA_POWERSAVE_PARAM: u32 = 0x9002;
    pub const PDEV_DFS_PHYERR_OFFLOAD_ENABLE: u32 = 0xa005;
    pub const REQUEST_STATS: u32 = 0x16001;
    pub const LRO_CONFIG: u32 = 0x1d010;
    pub const THERM_THROT_SET_CONF: u32 = 0x1d017;
    pub const SET_CURRENT_COUNTRY: u32 = 0x3a001;
    /// `WMI_11D_SCAN_START_CMDID`.
    pub const START_11D_SCAN: u32 = 0x3a002;
    /// `WMI_11D_SCAN_STOP_CMDID`.
    pub const STOP_11D_SCAN: u32 = 0x3a003;
    pub const SET_INIT_COUNTRY: u32 = 0x3a004;
}

/// Event ids (`enum wmi_tlv_event_id`).
pub mod event {
    pub const SERVICE_READY: u32 = 0x1;
    pub const READY: u32 = 0x2;
    pub const SERVICE_AVAILABLE: u32 = 0x3;
    pub const SCAN: u32 = 0x3001;
    pub const CHAN_INFO: u32 = 0x4002;
    pub const PDEV_TEMPERATURE: u32 = 0x4008;
    pub const SERVICE_READY_EXT: u32 = 0x4009;
    pub const PDEV_SET_HW_MODE_RESP: u32 = 0x4010;
    pub const PDEV_BSS_CHAN_INFO: u32 = 0x4019;
    pub const SERVICE_READY_EXT2: u32 = 0x4022;
    pub const VDEV_START_RESP: u32 = 0x5001;
    pub const VDEV_STOPPED: u32 = 0x5002;
    pub const VDEV_INSTALL_KEY_COMPLETE: u32 = 0x5003;
    pub const VDEV_DELETE_RESP: u32 = 0x5006;
    pub const PEER_STA_KICKOUT: u32 = 0x6001;
    pub const PEER_ASSOC_CONF: u32 = 0x6006;
    pub const PEER_DELETE_RESP: u32 = 0x6007;
    pub const MGMT_RX: u32 = 0x7001;
    pub const OFFLOAD_BCN_TX_STATUS: u32 = 0x7004;
    pub const MGMT_TX_COMPLETION: u32 = 0x7006;
    pub const ROAM: u32 = 0xb001;
    pub const DEBUG_MESG: u32 = 0x1d003;
    pub const UPDATE_STATS: u32 = 0x1d004;
    pub const DIAG: u32 = 0x1d011;
    pub const REG_CHAN_LIST_CC: u32 = 0x3a001;
    /// `WMI_11D_NEW_COUNTRY_EVENTID`.
    pub const NEW_COUNTRY_11D: u32 = 0x3a002;
    pub const REG_CHAN_LIST_CC_EXT: u32 = 0x3a003;
}

/// `enum wmi_tlv_pdev_param` (subset).
pub mod pdev_param {
    pub const TX_CHAIN_MASK: u32 = 0x1;
    pub const RX_CHAIN_MASK: u32 = 0x2;
    pub const TXPOWER_LIMIT2G: u32 = 0x3;
    pub const TXPOWER_LIMIT5G: u32 = 0x4;
    pub const BEACON_TX_MODE: u32 = 0x7;
    pub const DYNAMIC_BW: u32 = 0xa;
    pub const STA_KICKOUT_TH: u32 = 0xd;
    pub const PMF_QOS: u32 = 0x22;
    pub const ARP_AC_OVERRIDE: u32 = 0x23;
    pub const IDLE_PS_CONFIG: u32 = 0x2c;
    pub const POWER_GATING_SLEEP: u32 = 0x2d;
    pub const BURST_ENABLE: u32 = 0x30;
    pub const HW_RFKILL_CONFIG: u32 = 0x31;
    pub const PEER_STATS_INFO_ENABLE: u32 = 0x8b;
    pub const MESH_MCAST_ENABLE: u32 = 0x8f;
    pub const SET_CONG_CTRL_MAX_MSDUS: u32 = 0xa6;
}

/// `enum wmi_tlv_vdev_param` (subset).
pub mod vdev_param {
    pub const RTS_THRESHOLD: u32 = 0x1;
    pub const BEACON_INTERVAL: u32 = 0x3;
    pub const LISTEN_INTERVAL: u32 = 0x4;
    pub const SLOT_TIME: u32 = 0x7;
    pub const PREAMBLE: u32 = 0x8;
    pub const DTIM_PERIOD: u32 = 0xd;
    pub const WDS: u32 = 0xf;
    pub const MGMT_RATE: u32 = 0x19;
    pub const PROTECTION_MODE: u32 = 0x1a;
    pub const FIXED_RATE: u32 = 0x1b;
    pub const SGI: u32 = 0x1c;
    pub const LDPC: u32 = 0x1d;
    pub const TX_STBC: u32 = 0x1e;
    pub const RX_STBC: u32 = 0x1f;
    pub const NSS: u32 = 0x22;
    pub const BCAST_DATA_RATE: u32 = 0x23;
    pub const MCAST_DATA_RATE: u32 = 0x24;
    pub const ENABLE_RTSCTS: u32 = 0x2c;
    pub const TXBF: u32 = 0x2d;
    pub const TX_ENCAP_TYPE: u32 = 0x30;
    pub const DTIM_POLICY: u32 = 0x47;
    pub const RX_DECAP_TYPE: u32 = 0x5b;
    pub const BSS_COLOR: u32 = 0x8001;
    pub const SET_HEMU_MODE: u32 = 0x8002;
    pub const HEOPS_0_31: u32 = 0x8003;
}

/// Values of `WMI_VDEV_PARAM_TX_ENCAP_TYPE` / `RX_DECAP_TYPE`
/// (`enum ath12k_hw_txrx_mode`) and of the resource-config `rx_decap_mode`.
pub mod txrx_mode {
    pub const RAW: u32 = 0;
    pub const NATIVE_WIFI: u32 = 1;
    pub const ETHERNET: u32 = 2;
}

/// `WMI_DTIM_POLICY_*`.
pub mod dtim_policy {
    pub const IGNORE: u32 = 1;
    pub const NORMAL: u32 = 2;
    pub const STICK: u32 = 3;
    pub const AUTO: u32 = 4;
}

/// `enum wmi_peer_param` (subset).
pub mod peer_param {
    pub const MIMO_PS_STATE: u32 = 0x1;
    pub const AMPDU: u32 = 0x2;
    pub const AUTHORIZE: u32 = 0x3;
    pub const CHWIDTH: u32 = 0x4;
    pub const NSS: u32 = 0x5;
    pub const USE_4ADDR: u32 = 0x6;
    pub const PHYMODE: u32 = 0xd;
    pub const USE_FIXED_PWR: u32 = 0xe;
    pub const FIXED_RATE: u32 = 0xf;
    pub const SET_MU_WHITELIST: u32 = 0x10;
    pub const SET_DEFAULT_ROUTING: u32 = 0x13;
}

/// `enum wmi_sta_powersave_param` and values.
pub mod sta_ps {
    pub const PARAM_RX_WAKE_POLICY: u32 = 0;
    pub const PARAM_TX_WAKE_THRESHOLD: u32 = 1;
    pub const PARAM_PSPOLL_COUNT: u32 = 2;
    pub const PARAM_INACTIVITY_TIME: u32 = 3;
    pub const PARAM_UAPSD: u32 = 4;
    pub const RX_WAKE_POLICY_WAKE: u32 = 0;
    pub const RX_WAKE_POLICY_POLL_UAPSD: u32 = 1;
    pub const TX_WAKE_THRESHOLD_NEVER: u32 = 0;
    pub const TX_WAKE_THRESHOLD_ALWAYS: u32 = 1;
    pub const PSPOLL_COUNT_NO_MAX: u32 = 0;
}

/// `enum wmi_vdev_type`.
pub mod vdev_type {
    pub const AP: u32 = 1;
    pub const STA: u32 = 2;
    pub const IBSS: u32 = 3;
    pub const MONITOR: u32 = 4;
}

/// `enum wmi_vdev_subtype`.
pub mod vdev_subtype {
    pub const NONE: u32 = 0;
    pub const P2P_DEVICE: u32 = 1;
    pub const P2P_CLIENT: u32 = 2;
    pub const P2P_GO: u32 = 3;
}

/// `WMI_VDEV_MBSSID_FLAGS_NON_MBSSID_AP` (Linux sends it for every vdev).
pub const VDEV_MBSSID_FLAGS_NON_MBSSID_AP: u32 = 1;
/// `WMI_PEER_TYPE_DEFAULT`.
pub const PEER_TYPE_DEFAULT: u32 = 0;
/// `WMI_PDEV_ID_SOC`.
pub const PDEV_ID_SOC: u32 = 0;
/// `WMI_TPC_CHAINMASK_CONFIG_BAND_2G`.
pub const BAND_2G: u32 = 0;
/// `WMI_TPC_CHAINMASK_CONFIG_BAND_5G`.
pub const BAND_5G: u32 = 1;
/// `DP_RX_HASH_ENABLE`.
pub const DP_RX_HASH_ENABLE: u32 = 1;

/// `enum wmi_host_hw_mode_config_type`.
pub mod hw_mode {
    pub const SINGLE: u32 = 0;
    pub const DBS: u32 = 1;
    pub const SBS_PASSIVE: u32 = 2;
    pub const SBS: u32 = 3;
    pub const DBS_SBS: u32 = 4;
    pub const DBS_OR_SBS: u32 = 5;
    /// `WMI_HOST_HW_MODE_MAX` — "no hw mode TLV" in INIT.
    pub const MAX: u32 = 6;
}

/// `enum WMI_HOST_WLAN_BAND` (`supported_bands`).
pub mod band_cap {
    pub const GHZ_2: u32 = 1;
    pub const GHZ_5: u32 = 2;
}

/// `enum wmi_phy_mode`.
pub mod phy_mode {
    pub const MODE_11A: u32 = 0x0;
    pub const MODE_11G: u32 = 0x1;
    pub const MODE_11B: u32 = 0x2;
    pub const MODE_11GONLY: u32 = 0x3;
    pub const MODE_11NA_HT20: u32 = 0x4;
    pub const MODE_11NG_HT20: u32 = 0x5;
    pub const MODE_11NA_HT40: u32 = 0x6;
    pub const MODE_11NG_HT40: u32 = 0x7;
    pub const MODE_11AC_VHT20: u32 = 0x8;
    pub const MODE_11AC_VHT40: u32 = 0x9;
    pub const MODE_11AC_VHT80: u32 = 0xa;
    pub const MODE_11AC_VHT20_2G: u32 = 0xb;
    pub const MODE_11AC_VHT40_2G: u32 = 0xc;
    pub const MODE_11AC_VHT80_2G: u32 = 0xd;
    pub const MODE_11AC_VHT80_80: u32 = 0xe;
    pub const MODE_11AC_VHT160: u32 = 0xf;
    pub const MODE_11AX_HE20: u32 = 0x10;
    pub const MODE_11AX_HE40: u32 = 0x11;
    pub const MODE_11AX_HE80: u32 = 0x12;
    pub const MODE_11AX_HE80_80: u32 = 0x13;
    pub const MODE_11AX_HE160: u32 = 0x14;
    pub const MODE_11AX_HE20_2G: u32 = 0x15;
    pub const MODE_11AX_HE40_2G: u32 = 0x16;
    pub const MODE_11AX_HE80_2G: u32 = 0x17;
    pub const MODE_11BE_EHT20: u32 = 0x18;
    pub const MODE_11BE_EHT40: u32 = 0x19;
    pub const MODE_11BE_EHT80: u32 = 0x1a;
    pub const MODE_11BE_EHT80_80: u32 = 0x1b;
    pub const MODE_11BE_EHT160: u32 = 0x1c;
    pub const MODE_11BE_EHT160_160: u32 = 0x1d;
    pub const MODE_11BE_EHT320: u32 = 0x1e;
    pub const MODE_11BE_EHT20_2G: u32 = 0x1f;
    pub const MODE_11BE_EHT40_2G: u32 = 0x20;
    pub const MODE_UNKNOWN: u32 = 0x21;
}

/// Channel `info` bits (`WMI_CHAN_INFO_*`).
pub mod chan_info {
    /// Bits 5:0 = `enum wmi_phy_mode`.
    pub const MODE_MASK: u32 = 0x3f;
    pub const HT40_PLUS: u32 = 1 << 6;
    pub const PASSIVE: u32 = 1 << 7;
    pub const ADHOC_ALLOWED: u32 = 1 << 8;
    pub const AP_DISABLED: u32 = 1 << 9;
    pub const DFS: u32 = 1 << 10;
    pub const ALLOW_HT: u32 = 1 << 11;
    pub const ALLOW_VHT: u32 = 1 << 12;
    pub const HALF_RATE: u32 = 1 << 14;
    pub const QUARTER_RATE: u32 = 1 << 15;
    pub const DFS_FREQ2: u32 = 1 << 16;
    pub const ALLOW_HE: u32 = 1 << 17;
    pub const PSC: u32 = 1 << 18;
}

/// `WMI_VDEV_START_*` flags.
pub mod vdev_start_flags {
    pub const HIDDEN_SSID: u32 = 1 << 0;
    pub const PMF_ENABLED: u32 = 1 << 1;
    pub const LDPC_RX_ENABLED: u32 = 1 << 3;
}

/// Scan constants (`WMI_SCAN_*`).
pub mod scan {
    // enum wmi_scan_event_type
    pub const EVENT_STARTED: u32 = 0x1;
    pub const EVENT_COMPLETED: u32 = 0x2;
    pub const EVENT_BSS_CHANNEL: u32 = 0x4;
    pub const EVENT_FOREIGN_CHAN: u32 = 0x8;
    pub const EVENT_DEQUEUED: u32 = 0x10;
    pub const EVENT_PREEMPTED: u32 = 0x20;
    pub const EVENT_START_FAILED: u32 = 0x40;
    pub const EVENT_RESTARTED: u32 = 0x80;
    pub const EVENT_FOREIGN_CHAN_EXIT: u32 = 0x100;
    pub const EVENT_SUSPENDED: u32 = 0x200;
    pub const EVENT_RESUMED: u32 = 0x400;
    // enum wmi_scan_completion_reason
    pub const REASON_COMPLETED: u32 = 0;
    pub const REASON_CANCELLED: u32 = 1;
    pub const REASON_PREEMPTED: u32 = 2;
    pub const REASON_TIMEDOUT: u32 = 3;
    pub const REASON_INTERNAL_FAILURE: u32 = 4;
    // scan_ctrl_flags
    pub const FLAG_PASSIVE: u32 = 0x1;
    pub const ADD_BCAST_PROBE_REQ: u32 = 0x2;
    pub const ADD_CCK_RATES: u32 = 0x4;
    pub const ADD_OFDM_RATES: u32 = 0x8;
    pub const CHAN_STAT_EVENT: u32 = 0x10;
    pub const FILTER_PROBE_REQ: u32 = 0x20;
    pub const BYPASS_DFS_CHN: u32 = 0x40;
    pub const CONTINUE_ON_ERROR: u32 = 0x80;
    pub const FILTER_PROMISCUOUS: u32 = 0x100;
    pub const FLAG_FORCE_ACTIVE_ON_DFS: u32 = 0x200;
    pub const ADD_TPC_IE_IN_PROBE_REQ: u32 = 0x400;
    pub const ADD_DS_IE_IN_PROBE_REQ: u32 = 0x800;
    pub const ADD_SPOOF_MAC_IN_PROBE_REQ: u32 = 0x1000;
    pub const OFFCHAN_MGMT_TX: u32 = 0x2000;
    pub const OFFCHAN_DATA_TX: u32 = 0x4000;
    pub const CAPTURE_PHY_ERROR: u32 = 0x8000;
    pub const FLAG_STRICT_PASSIVE_ON_PCHN: u32 = 0x10000;
    pub const RANDOM_SEQ_NO_IN_PROBE_REQ: u32 = 0x80000;
    /// `WMI_SCAN_DWELL_MODE_MASK` GENMASK(23, 21).
    pub const DWELL_MODE_MASK: u32 = 0x00e0_0000;
    // stop req_type
    pub const STOP_ONE: u32 = 0x0000_0000;
    pub const STOP_VAP_ALL: u32 = 0x0100_0000;
    pub const STOP_ALL: u32 = 0x0400_0000;
    // enum wmi_scan_priority
    pub const PRIORITY_LOW: u32 = 1;
    pub const PRIORITY_MEDIUM: u32 = 2;
    /// `WMI_APPEND_TO_EXISTING_CHAN_LIST_FLAG` (scan chan list flags).
    pub const APPEND_TO_EXISTING_CHAN_LIST: u32 = 1;
}

/// `enum wmi_key_type` (install-key `key_flags`).
pub mod key_flags {
    pub const PAIRWISE: u32 = 0;
    pub const GROUP: u32 = 1;
}

/// Cipher (`WMI_CIPHER_*`) for [`vdev_install_key`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cipher {
    None,
    Wep,
    Tkip,
    /// CCMP-128 / CCMP-256.
    AesCcm,
    /// BIP-CMAC-128/256 (IGTK).
    AesCmac,
    /// GCMP-128 / GCMP-256.
    AesGcm,
    /// BIP-GMAC-128/256.
    AesGmac,
}

impl Cipher {
    /// Wire value.
    #[must_use]
    pub fn value(self) -> u32 {
        match self {
            Cipher::None => 0,
            Cipher::Wep => 1,
            Cipher::Tkip => 2,
            Cipher::AesCcm => 4,
            Cipher::AesCmac => 7,
            Cipher::AesGcm => 9,
            Cipher::AesGmac => 0xa,
        }
    }
}

/// `enum wmi_tlv_peer_flags` and `_ext`.
pub mod peer_flags {
    pub const AUTH: u32 = 0x0000_0001;
    pub const QOS: u32 = 0x0000_0002;
    pub const NEED_PTK_4_WAY: u32 = 0x0000_0004;
    pub const NEED_GTK_2_WAY: u32 = 0x0000_0010;
    pub const HE: u32 = 0x0000_0400;
    pub const APSD: u32 = 0x0000_0800;
    pub const HT: u32 = 0x0000_1000;
    pub const BW_40MHZ: u32 = 0x0000_2000;
    pub const STBC: u32 = 0x0000_8000;
    pub const LDPC: u32 = 0x0001_0000;
    pub const DYN_MIMOPS: u32 = 0x0002_0000;
    pub const STATIC_MIMOPS: u32 = 0x0004_0000;
    pub const SPATIAL_MUX: u32 = 0x0020_0000;
    pub const TWT_REQ: u32 = 0x0040_0000;
    pub const TWT_RESP: u32 = 0x0080_0000;
    pub const VHT: u32 = 0x0200_0000;
    pub const BW_80MHZ: u32 = 0x0400_0000;
    pub const PMF: u32 = 0x0800_0000;
    pub const IS_P2P_CAPABLE: u32 = 0x2000_0000;
    pub const BW_160MHZ: u32 = 0x4000_0000;
    pub const SAFEMODE_EN: u32 = 0x8000_0000;
    // peer_flags_ext
    pub const EXT_EHT: u32 = 1 << 0;
    pub const EXT_320MHZ: u32 = 1 << 1;
}

/// `WMI_HOST_RC_*` (`peer_rate_caps`).
pub mod rate_caps {
    pub const DS: u32 = 0x01;
    pub const CW40: u32 = 0x02;
    pub const SGI: u32 = 0x04;
    pub const HT: u32 = 0x08;
    pub const RTSCTS: u32 = 0x10;
    pub const TX_STBC: u32 = 0x20;
    pub const RX_STBC_MASK: u32 = 0xC0;
    pub const RX_STBC_SHIFT: u32 = 6;
    pub const WEP_TKIP: u32 = 0x100;
    pub const TS: u32 = 0x200;
    pub const UAPSD: u32 = 0x400;
}

/// `WMI_RX_STATUS_*` (mgmt rx `status`).
pub mod rx_status {
    pub const OK: u32 = 0x00;
    pub const ERR_CRC: u32 = 0x01;
    pub const ERR_DECRYPT: u32 = 0x08;
    pub const ERR_MIC: u32 = 0x10;
    pub const ERR_KEY_CACHE_MISS: u32 = 0x20;
}

/// `enum wmi_peer_sta_kickout_reason`.
pub mod kickout_reason {
    pub const UNSPECIFIED: u32 = 0;
    pub const XRETRY: u32 = 1;
    pub const INACTIVITY: u32 = 2;
    pub const IBSS_DISCONNECT: u32 = 3;
    pub const TDLS_DISCONNECT: u32 = 4;
    pub const SA_QUERY_TIMEOUT: u32 = 5;
    pub const ROAMING_EVENT: u32 = 6;
    pub const PMF_ERROR: u32 = 7;
}

/// `enum wmi_roam_reason`.
pub mod roam_reason {
    pub const BETTER_AP: u32 = 1;
    pub const BEACON_MISS: u32 = 2;
    pub const LOW_RSSI: u32 = 3;
    pub const SUITABLE_AP_FOUND: u32 = 4;
    pub const HO_FAILED: u32 = 5;
}

/// `enum wmi_vdev_start_resp_status`.
pub mod vdev_start_status {
    pub const SUCCESS: u32 = 0;
    pub const INVALID_VDEVID: u32 = 1;
    pub const NOT_SUPPORTED: u32 = 2;
    pub const DFS_VIOLATION: u32 = 3;
    pub const INVALID_REGDOMAIN: u32 = 4;
}

/// Regulatory rule flags (`REGULATORY_CHAN_*`).
pub mod reg_flags {
    pub const DISABLED: u32 = 1 << 0;
    pub const NO_IR: u32 = 1 << 1;
    pub const RADAR: u32 = 1 << 3;
    pub const NO_HT40: u32 = 1 << 4;
    pub const NO_OFDM: u32 = 1 << 6;
    pub const NO_80MHZ: u32 = 1 << 7;
    pub const NO_160MHZ: u32 = 1 << 8;
    pub const INDOOR_ONLY: u32 = 1 << 9;
    pub const NO_20MHZ: u32 = 1 << 11;
    pub const NO_10MHZ: u32 = 1 << 12;
}

/// Service bits (`enum wmi_tlv_service`) that matter to a station host.
pub mod service {
    pub const BEACON_OFFLOAD: u32 = 0x0;
    pub const SCAN_OFFLOAD: u32 = 0x1;
    pub const ROAM_SCAN_OFFLOAD: u32 = 0x2;
    pub const NLO: u32 = 0x11;
    pub const STA_KEEP_ALIVE: u32 = 0x1d;
    pub const WLAN_HB: u32 = 0x2a;
    pub const MGMT_TX_WMI: u32 = 0x4c;
    pub const EXT_MSG: u32 = 0x4d;
    pub const PEER_ASSOC_CONF: u32 = 0x4f;
    pub const STA_PMF_OFFLOAD: u32 = 0x51;
    /// `WMI_TLV_SERVICE_11AX`.
    pub const HE_11AX: u32 = 0x62;
    /// `WMI_TLV_SERVICE_11D_OFFLOAD`.
    pub const OFFLOAD_11D: u32 = 0x76;
    pub const BSS_COLOR_OFFLOAD: u32 = 0x96;
    pub const SPOOF_MAC_SUPPORT: u32 = 0x9b;
    pub const TX_DATA_MGMT_ACK_RSSI: u32 = 0xae;
    pub const EXT2_MSG: u32 = 0xdc;
    pub const MBSS_PARAM_IN_VDEV_START_SUPPORT: u32 = 0xfd;
    pub const REG_CC_EXT_EVENT_SUPPORT: u32 = 0x119;
    /// `WMI_TLV_SERVICE_11BE`.
    pub const EHT_11BE: u32 = 0x121;
    pub const PEER_METADATA_V1A_V1B_SUPPORT: u32 = 0x16d;
    pub const WDS_NULL_FRAME_SUPPORT: u32 = 0x1a5;
    /// `WMI_MAX_SERVICE` — end of the legacy bitmap.
    pub const MAX_SERVICE: u32 = 0x80;
    /// `WMI_MAX_EXT_SERVICE`.
    pub const MAX_EXT_SERVICE: u32 = 0x100;
    /// `WMI_MAX_EXT2_SERVICE`.
    pub const MAX_EXT2_SERVICE: u32 = 0x1ce;
}

/// `enum ath12k_peer_metadata_version`.
pub mod peer_metadata {
    pub const V0: u32 = 0;
    pub const V1: u32 = 1;
    pub const V1A: u32 = 2;
    pub const V1B: u32 = 3;
}

// ===========================================================================
// TLV parsing
// ===========================================================================

/// Parse errors. Unknown events are never an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than the 4-byte command header.
    Truncated,
    /// A TLV header or value runs past the end; offset of the header in the
    /// TLV area.
    BadTlv { offset: usize },
    /// A TLV the event cannot do without is absent.
    Missing { tag: u16 },
    /// A TLV is shorter than Linux' policy minimum (`ath12k_wmi_tlv_policies`).
    TooShort { tag: u16, len: usize, min: usize },
    /// Contents inconsistent (counts exceeding arrays, bad member tag, …).
    Invalid(&'static str),
}

/// One TLV: tag and value (header stripped).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tlv<'a> {
    pub tag: u16,
    pub value: &'a [u8],
    /// Offset of the header within the buffer it was parsed from.
    pub offset: usize,
}

impl<'a> Tlv<'a> {
    /// `u32` at `at` within the value; 0 past the end (Linux copies
    /// `min(len, sizeof)` into a zeroed struct).
    #[must_use]
    pub fn u32(&self, at: usize) -> u32 {
        rd(self.value, at)
    }

    /// Members of an `ARRAY_STRUCT` (each a TLV).
    #[must_use]
    pub fn members(&self) -> TlvIter<'a> {
        tlvs(self.value)
    }

    /// Words of an `ARRAY_UINT32`.
    pub fn u32s(&self) -> impl Iterator<Item = u32> + 'a {
        self.value
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
    }

    fn need(&self, min: usize) -> Result<(), Error> {
        if self.value.len() < min {
            Err(Error::TooShort { tag: self.tag, len: self.value.len(), min })
        } else {
            Ok(())
        }
    }
}

/// Iterator over consecutive TLVs (`ath12k_wmi_tlv_iter`). Yields one
/// `Err` and stops on a malformed header.
#[derive(Clone, Debug)]
pub struct TlvIter<'a> {
    buf: &'a [u8],
    pos: usize,
    done: bool,
}

/// Iterates the TLVs in `buf`.
#[must_use]
pub fn tlvs(buf: &[u8]) -> TlvIter<'_> {
    TlvIter { buf, pos: 0, done: false }
}

impl<'a> Iterator for TlvIter<'a> {
    type Item = Result<Tlv<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done || self.pos >= self.buf.len() {
            return None;
        }
        let rest = &self.buf[self.pos..];
        let Some(h) = le32(rest, 0) else {
            self.done = true;
            return Some(Err(Error::BadTlv { offset: self.pos }));
        };
        let tag = (h >> 16) as u16;
        let len = (h & 0xffff) as usize;
        let Some(value) = rest.get(TLV_HDR_LEN..TLV_HDR_LEN + len) else {
            self.done = true;
            return Some(Err(Error::BadTlv { offset: self.pos }));
        };
        let t = Tlv { tag, value, offset: self.pos };
        self.pos += TLV_HDR_LEN + len;
        Some(Ok(t))
    }
}

/// All TLVs of `buf`, or the first framing error.
pub fn parse_tlvs(buf: &[u8]) -> Result<Vec<Tlv<'_>>, Error> {
    tlvs(buf).collect()
}

/// Splits a received WMI message into (event id, TLV area).
pub fn split_event(buf: &[u8]) -> Result<(u32, &[u8]), Error> {
    let h = le32(buf, 0).ok_or(Error::Truncated)?;
    Ok((h & CMD_ID_MASK, &buf[CMD_HDR_LEN..]))
}

fn rd(v: &[u8], at: usize) -> u32 {
    le32(v, at).unwrap_or(0)
}

fn mac_at(v: &[u8], at: usize) -> [u8; 6] {
    let mut m = [0u8; 6];
    if let Some(s) = v.get(at..at + 6) {
        m.copy_from_slice(s);
    }
    m
}

/// Linux `tb[tag]`: the last TLV with that tag.
fn find<'a, 'b>(t: &'b [Tlv<'a>], tag: u16) -> Option<&'b Tlv<'a>> {
    t.iter().rev().find(|x| x.tag == tag)
}

fn require<'a, 'b>(t: &'b [Tlv<'a>], tag: u16, min: usize) -> Result<&'b Tlv<'a>, Error> {
    let x = find(t, tag).ok_or(Error::Missing { tag })?;
    x.need(min)?;
    Ok(x)
}

// ===========================================================================
// Service bitmap
// ===========================================================================

/// Firmware services as one linear bitmap (`ab->wmi_ab.svc_map`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceMap {
    words: [u32; 16],
}

impl ServiceMap {
    /// Is service `svc` advertised?
    #[must_use]
    pub fn has(&self, svc: u32) -> bool {
        let i = (svc / 32) as usize;
        i < self.words.len() && self.words[i] & (1 << (svc % 32)) != 0
    }

    /// Marks service `svc`.
    pub fn set(&mut self, svc: u32) {
        let i = (svc / 32) as usize;
        if i < self.words.len() {
            self.words[i] |= 1 << (svc % 32);
        }
    }

    /// ORs in another map (e.g. SERVICE_AVAILABLE into SERVICE_READY).
    pub fn merge(&mut self, other: &ServiceMap) {
        for (a, b) in self.words.iter_mut().zip(other.words.iter()) {
            *a |= *b;
        }
    }

    /// SERVICE_READY bitmap: only bits 3:0 of each word are used
    /// (`WMI_SERVICE_BITS_IN_SIZE32` = 4), services 0..127.
    #[must_use]
    pub fn from_service_ready(words: &[u32]) -> Self {
        let mut m = ServiceMap::default();
        for svc in 0..service::MAX_SERVICE {
            let w = words.get((svc / 4) as usize).copied().unwrap_or(0);
            if w & (1 << (svc % 4)) != 0 {
                m.set(svc);
            }
        }
        m
    }

    /// SERVICE_AVAILABLE: 4 segment words → services 128..255, then the
    /// optional ext2 `ARRAY_UINT32` → services 256..461 (32 bits per word).
    #[must_use]
    pub fn from_service_available(segment: &[u32], ext2: &[u32]) -> Self {
        let mut m = ServiceMap::default();
        for svc in service::MAX_SERVICE..service::MAX_EXT_SERVICE {
            let k = svc - service::MAX_SERVICE;
            let w = segment.get((k / 32) as usize).copied().unwrap_or(0);
            if w & (1 << (k % 32)) != 0 {
                m.set(svc);
            }
        }
        for svc in service::MAX_EXT_SERVICE..service::MAX_EXT2_SERVICE {
            let k = svc - service::MAX_EXT_SERVICE;
            let w = ext2.get((k / 32) as usize).copied().unwrap_or(0);
            if w & (1 << (k % 32)) != 0 {
                m.set(svc);
            }
        }
        m
    }
}

// ===========================================================================
// Events
// ===========================================================================

/// One memory request of SERVICE_READY (`wlan_host_mem_req`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemReq {
    pub req_id: u32,
    pub unit_size: u32,
    pub num_unit_info: u32,
    pub num_units: u32,
}

/// `WMI_SERVICE_READY_EVENTID` (`struct wmi_service_ready_event` + bitmap +
/// mem reqs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceReady {
    pub fw_build_vers: u32,
    pub fw_abi_vers: [u32; 6],
    pub phy_capability: u32,
    pub max_frag_entry: u32,
    pub num_rf_chains: u32,
    pub ht_cap_info: u32,
    pub vht_cap_info: u32,
    pub vht_supp_mcs: u32,
    pub hw_min_tx_power: u32,
    pub hw_max_tx_power: u32,
    pub sys_cap_info: u32,
    pub min_pkt_size_enable: u32,
    pub max_bcn_ie_size: u32,
    pub num_mem_reqs: u32,
    pub max_num_scan_channels: u32,
    pub hw_bd_id: u32,
    pub max_supported_macs: u32,
    pub wmi_fw_sub_feat_caps: u32,
    pub num_dbs_hw_modes: u32,
    /// [7:0] 2G tx, [15:8] 2G rx, [23:16] 5G tx, [31:24] 5G rx chain masks.
    pub txrx_chainmask: u32,
    pub default_dbs_hw_mode_index: u32,
    pub num_msdu_desc: u32,
    /// Services 0..127.
    pub services: ServiceMap,
    pub mem_reqs: Vec<MemReq>,
}

/// One `WMI_TAG_HW_MODE_CAPABILITIES` member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HwModeCap {
    pub hw_mode_id: u32,
    pub phy_id_map: u32,
    pub hw_mode_config_type: u32,
}

/// One `WMI_TAG_MAC_PHY_CAPABILITIES` member
/// (`struct ath12k_wmi_mac_phy_caps_params`, selected fields).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MacPhyCaps {
    pub hw_mode_id: u32,
    /// Bits 15:0 of `pdev_and_hw_link_ids`.
    pub pdev_id: u32,
    /// Bits 31:16 of `pdev_and_hw_link_ids`.
    pub hw_link_id: u32,
    pub phy_id: u32,
    pub supported_flags: u32,
    /// [`band_cap`] bits.
    pub supported_bands: u32,
    pub ampdu_density: u32,
    pub max_bw_supported_2g: u32,
    pub ht_cap_info_2g: u32,
    pub vht_cap_info_2g: u32,
    pub vht_supp_mcs_2g: u32,
    pub he_cap_info_2g: u32,
    pub he_supp_mcs_2g: u32,
    pub tx_chain_mask_2g: u32,
    pub rx_chain_mask_2g: u32,
    pub max_bw_supported_5g: u32,
    pub ht_cap_info_5g: u32,
    pub vht_cap_info_5g: u32,
    pub vht_supp_mcs_5g: u32,
    pub he_cap_info_5g: u32,
    pub he_supp_mcs_5g: u32,
    pub tx_chain_mask_5g: u32,
    pub rx_chain_mask_5g: u32,
    pub he_cap_phy_info_2g: [u32; 3],
    pub he_cap_phy_info_5g: [u32; 3],
    pub lmac_id: u32,
    pub he_cap_info_2g_ext: u32,
    pub he_cap_info_5g_ext: u32,
    pub he_cap_info_internal: u32,
    pub nss_ratio: u32,
}

/// One `WMI_TAG_HAL_REG_CAPABILITIES_EXT` member.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HalRegCapsExt {
    pub phy_id: u32,
    pub eeprom_reg_domain: u32,
    pub eeprom_reg_domain_ext: u32,
    pub regcap1: u32,
    pub regcap2: u32,
    pub wireless_modes: u32,
    pub low_2ghz_chan: u32,
    pub high_2ghz_chan: u32,
    pub low_5ghz_chan: u32,
    pub high_5ghz_chan: u32,
}

/// `WMI_SERVICE_READY_EXT_EVENTID`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServiceReadyExt {
    pub default_conc_scan_config_bits: u32,
    pub default_fw_config_bits: u32,
    pub he_cap_info: u32,
    pub mpdu_density: u32,
    pub max_bssid_rx_filters: u32,
    pub fw_build_vers_ext: u32,
    pub max_nlo_ssids: u32,
    pub max_bssid_indicator: u32,
    pub he_cap_info_ext: u32,
    pub num_hw_modes: u32,
    pub num_chainmask_tables: u32,
    pub num_phy: u32,
    pub hw_modes: Vec<HwModeCap>,
    pub mac_phy_caps: Vec<MacPhyCaps>,
    pub hal_reg_caps: Vec<HalRegCapsExt>,
}

impl ServiceReadyExt {
    /// `ath12k_wmi_hw_mode_caps`: the advertised mode with the best
    /// priority (DBS_SBS > DBS > DBS_OR_SBS > SBS > SBS_PASSIVE > SINGLE).
    /// Only used by INIT on multi-pdev chips; WCN7850 sends no hw mode.
    #[must_use]
    pub fn preferred_hw_mode(&self) -> Option<u32> {
        // ath12k_hw_mode_pri_map, indexed by mode.
        const PRI: [u32; 7] = [5, 1, 4, 3, 0, 2, 6];
        let mut pref = hw_mode::MAX;
        for m in &self.hw_modes {
            let mode = m.hw_mode_id;
            if mode >= hw_mode::MAX {
                continue;
            }
            if PRI[mode as usize] <= PRI[pref as usize] {
                pref = mode;
            }
        }
        (pref != hw_mode::MAX).then_some(pref)
    }

    /// MAC/PHY caps of the PHYs of `hw_mode_id` (in phy order).
    pub fn mac_phy_for_mode(&self, hw_mode_id: u32) -> impl Iterator<Item = &MacPhyCaps> + '_ {
        self.mac_phy_caps.iter().filter(move |c| c.hw_mode_id == hw_mode_id)
    }
}

/// `WMI_SERVICE_READY_EXT2_EVENTID` fixed part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceReadyExt2 {
    pub reg_db_version: u32,
    pub hw_min_max_tx_power_2ghz: u32,
    pub hw_min_max_tx_power_5ghz: u32,
    pub chwidth_num_peer_caps: u32,
    pub preamble_puncture_bw: u32,
    pub max_user_per_ppdu_ofdma: u32,
    pub max_user_per_ppdu_mumimo: u32,
    pub target_cap_flags: u32,
}

impl ServiceReadyExt2 {
    /// `WMI_TARGET_CAP_FLAGS_RX_PEER_METADATA_VERSION` (bits 1:0).
    #[must_use]
    pub fn peer_metadata_ver(&self) -> u32 {
        self.target_cap_flags & 3
    }
}

/// `WMI_SERVICE_AVAILABLE_EVENTID`: services 128 and up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceAvailable {
    pub services: ServiceMap,
}

/// `WMI_READY_EVENTID`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ready {
    pub fw_abi_vers: [u32; 6],
    pub mac_addr: [u8; 6],
    /// `wlan_init_status`; 0 = OK.
    pub status: u32,
    pub num_dscp_table: u32,
    pub num_extra_mac_addr: u32,
    pub num_total_peers: u32,
    pub num_extra_peers: u32,
    pub max_ast_index: u32,
    pub pktlog_defs_checksum: u32,
    /// `ARRAY_FIXED_STRUCT` of extra MAC addresses (per-pdev, multi-radio).
    pub extra_mac_addrs: Vec<[u8; 6]>,
}

/// One regulatory rule (`struct ath12k_reg_rule`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegRule {
    /// MHz.
    pub start_freq: u32,
    pub end_freq: u32,
    /// MHz.
    pub max_bw: u32,
    /// dBm.
    pub reg_power: u32,
    pub ant_gain: u32,
    /// [`reg_flags`].
    pub flags: u32,
    pub psd_flag: bool,
    pub psd_eirp: u32,
}

/// `WMI_REG_CHAN_LIST_CC_EXT_EVENTID`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RegChanList {
    /// 0 = pass, 1 = current alpha2 not found, 2 = init alpha2 not found,
    /// 3 = change not allowed, 4 = no memory, 5 = fail.
    pub status_code: u32,
    pub phy_id: u32,
    /// Country, e.g. `*b"US"`.
    pub alpha2: [u8; 2],
    pub num_phy: u32,
    pub country_id: u32,
    pub domain_code: u32,
    pub dfs_region: u32,
    pub phybitmap: u32,
    pub min_bw_2g: u32,
    pub max_bw_2g: u32,
    pub min_bw_5g: u32,
    pub max_bw_5g: u32,
    pub client_type: u32,
    pub rules_2g: Vec<RegRule>,
    /// 5 GHz rules; rules the firmware repeats from 6 GHz are dropped like
    /// `ath12k_wmi_ignore_num_extra_rules`.
    pub rules_5g: Vec<RegRule>,
    /// 6 GHz AP rules: [LPI (indoor), SP (standard power), VLP].
    pub rules_6g_ap: [Vec<RegRule>; 3],
    /// 6 GHz client rules: [LPI, SP, VLP] × [default, subordinate].
    pub rules_6g_client: [[Vec<RegRule>; 2]; 3],
}

/// `WMI_SCAN_EVENTID` (`struct wmi_scan_event`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanEvent {
    /// [`scan`]`::EVENT_*`.
    pub event_type: u32,
    /// [`scan`]`::REASON_*`.
    pub reason: u32,
    pub channel_freq: u32,
    pub scan_req_id: u32,
    pub scan_id: u32,
    pub vdev_id: u32,
    pub tsf_timestamp: u32,
}

/// `WMI_MGMT_RX_EVENTID`: header (`struct ath12k_wmi_mgmt_rx_params`) and
/// the 802.11 frame (beacon, probe response, auth, assoc response, action).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MgmtRx<'a> {
    pub channel: u32,
    pub snr: u32,
    /// kbps.
    pub rate: u32,
    pub phy_mode: u32,
    pub buf_len: u32,
    /// [`rx_status`] bits; Linux drops CRC/decrypt/key-cache-miss errors.
    pub status: u32,
    pub rssi_ctl: [u32; 4],
    pub flags: u32,
    pub rssi: i32,
    pub tsf_delta: u32,
    pub rx_tsf_l32: u32,
    pub rx_tsf_u32: u32,
    pub pdev_id: u32,
    pub chan_freq: u32,
    /// `buf_len` bytes of the frame.
    pub frame: &'a [u8],
}

impl MgmtRx<'_> {
    /// Signal in dBm as Linux reports it: SNR + noise floor (−95 default).
    #[must_use]
    pub fn signal_dbm(&self) -> i32 {
        self.snr as i32 + DEFAULT_NOISE_FLOOR
    }

    /// Frequency in MHz: `chan_freq` for 6 GHz, else from the channel number
    /// (like `ath12k_mgmt_rx_event`).
    #[must_use]
    pub fn freq_mhz(&self) -> u32 {
        if (MIN_6GHZ_FREQ..=MAX_6GHZ_FREQ).contains(&self.chan_freq) {
            self.chan_freq
        } else if self.channel == 14 {
            2484
        } else if (1..14).contains(&self.channel) {
            2407 + 5 * self.channel
        } else if (36..=177).contains(&self.channel) {
            5000 + 5 * self.channel
        } else {
            self.chan_freq
        }
    }
}

/// `WMI_MGMT_TX_COMPLETION_EVENTID`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MgmtTxCompletion {
    pub desc_id: u32,
    /// 0 = acked.
    pub status: u32,
    pub pdev_id: u32,
    pub ppdu_id: u32,
    pub ack_rssi: u32,
}

/// `WMI_VDEV_START_RESP_EVENTID`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VdevStartResp {
    pub vdev_id: u32,
    pub requestor_id: u32,
    /// 0 = start, 1 = restart.
    pub resp_type: u32,
    /// [`vdev_start_status`].
    pub status: u32,
    pub chain_mask: u32,
    pub smps_mode: u32,
    pub pdev_id: u32,
    pub cfgd_tx_streams: u32,
    pub cfgd_rx_streams: u32,
    /// dBm (`(s8)` in Linux).
    pub max_allowed_tx_power: i8,
}

/// `WMI_PEER_STA_KICKOUT_EVENTID`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerStaKickout {
    pub mac: [u8; 6],
    /// [`kickout_reason`].
    pub reason: u32,
    pub rssi: u32,
}

/// `WMI_ROAM_EVENTID`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoamEvent {
    pub vdev_id: u32,
    /// [`roam_reason`]; `BEACON_MISS` = link lost.
    pub reason: u32,
    pub rssi: u32,
}

/// `WMI_VDEV_INSTALL_KEY_COMPLETE_EVENTID`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstallKeyComplete {
    pub vdev_id: u32,
    pub mac: [u8; 6],
    pub key_idx: u32,
    pub key_flags: u32,
    /// 0 = success.
    pub status: u32,
}

/// A parsed WMI event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    ServiceReady(ServiceReady),
    ServiceReadyExt(ServiceReadyExt),
    ServiceReadyExt2(ServiceReadyExt2),
    ServiceAvailable(ServiceAvailable),
    Ready(Ready),
    RegChanList(RegChanList),
    /// `WMI_11D_NEW_COUNTRY_EVENTID`.
    NewCountry11d { alpha2: [u8; 2] },
    Scan(ScanEvent),
    MgmtRx(MgmtRx<'a>),
    MgmtTxCompletion(MgmtTxCompletion),
    VdevStartResp(VdevStartResp),
    VdevStopped { vdev_id: u32 },
    VdevDeleteResp { vdev_id: u32 },
    VdevInstallKeyComplete(InstallKeyComplete),
    PeerAssocConf { vdev_id: u32, mac: [u8; 6] },
    PeerDeleteResp { vdev_id: u32, mac: [u8; 6] },
    PeerStaKickout(PeerStaKickout),
    Roam(RoamEvent),
    /// `WMI_OFFLOAD_BCN_TX_STATUS_EVENTID` (AP only).
    BcnTxStatus { vdev_id: u32, tx_status: u32 },
    /// Anything else (chan info, debug, stats, hw-mode response, …): id and
    /// TLV-area length; never an error.
    Unknown { id: u32, len: usize },
}

/// Parses one received WMI message (starts with the command header).
pub fn parse_event(buf: &[u8]) -> Result<Event<'_>, Error> {
    let (id, payload) = split_event(buf)?;
    let known = matches!(
        id,
        event::SERVICE_READY
            | event::SERVICE_READY_EXT
            | event::SERVICE_READY_EXT2
            | event::SERVICE_AVAILABLE
            | event::READY
            | event::REG_CHAN_LIST_CC_EXT
            | event::NEW_COUNTRY_11D
            | event::SCAN
            | event::MGMT_RX
            | event::MGMT_TX_COMPLETION
            | event::VDEV_START_RESP
            | event::VDEV_STOPPED
            | event::VDEV_DELETE_RESP
            | event::VDEV_INSTALL_KEY_COMPLETE
            | event::PEER_ASSOC_CONF
            | event::PEER_DELETE_RESP
            | event::PEER_STA_KICKOUT
            | event::ROAM
            | event::OFFLOAD_BCN_TX_STATUS
    );
    if !known {
        return Ok(Event::Unknown { id, len: payload.len() });
    }
    let t = parse_tlvs(payload)?;
    Ok(match id {
        event::SERVICE_READY => Event::ServiceReady(parse_service_ready(&t)?),
        event::SERVICE_READY_EXT => Event::ServiceReadyExt(parse_service_ready_ext(&t)?),
        event::SERVICE_READY_EXT2 => {
            let f = require(&t, tag::SERVICE_READY_EXT2_EVENT, 0)?;
            Event::ServiceReadyExt2(ServiceReadyExt2 {
                reg_db_version: f.u32(0),
                hw_min_max_tx_power_2ghz: f.u32(4),
                hw_min_max_tx_power_5ghz: f.u32(8),
                chwidth_num_peer_caps: f.u32(12),
                preamble_puncture_bw: f.u32(16),
                max_user_per_ppdu_ofdma: f.u32(20),
                max_user_per_ppdu_mumimo: f.u32(24),
                target_cap_flags: f.u32(28),
            })
        }
        event::SERVICE_AVAILABLE => {
            // struct wmi_service_available_event: segment offset, bitmap[4].
            let f = require(&t, tag::SERVICE_AVAILABLE_EVENT, 16)?;
            let seg = [f.u32(4), f.u32(8), f.u32(12), f.u32(16)];
            let ext2: Vec<u32> = find(&t, tag::ARRAY_UINT32).map(|a| a.u32s().collect()).unwrap_or_default();
            Event::ServiceAvailable(ServiceAvailable {
                services: ServiceMap::from_service_available(&seg, &ext2),
            })
        }
        event::READY => Event::Ready(parse_ready(&t)?),
        event::REG_CHAN_LIST_CC_EXT => Event::RegChanList(parse_reg_chan_list(&t)?),
        event::NEW_COUNTRY_11D => {
            let f = require(&t, tag::NEW_COUNTRY_11D_EVENT, 4)?;
            Event::NewCountry11d { alpha2: [f.value[0], f.value[1]] }
        }
        event::SCAN => {
            let f = require(&t, tag::SCAN_EVENT, 28)?;
            Event::Scan(ScanEvent {
                event_type: f.u32(0),
                reason: f.u32(4),
                channel_freq: f.u32(8),
                scan_req_id: f.u32(12),
                scan_id: f.u32(16),
                vdev_id: f.u32(20),
                tsf_timestamp: f.u32(24),
            })
        }
        event::MGMT_RX => Event::MgmtRx(parse_mgmt_rx(&t)?),
        event::MGMT_TX_COMPLETION => {
            let f = require(&t, tag::MGMT_TX_COMPL_EVENT, 20)?;
            Event::MgmtTxCompletion(MgmtTxCompletion {
                desc_id: f.u32(0),
                status: f.u32(4),
                pdev_id: f.u32(8),
                ppdu_id: f.u32(12),
                ack_rssi: f.u32(16),
            })
        }
        event::VDEV_START_RESP => {
            let f = require(&t, tag::VDEV_START_RESPONSE_EVENT, 40)?;
            Event::VdevStartResp(VdevStartResp {
                vdev_id: f.u32(0),
                requestor_id: f.u32(4),
                resp_type: f.u32(8),
                status: f.u32(12),
                chain_mask: f.u32(16),
                smps_mode: f.u32(20),
                pdev_id: f.u32(24),
                cfgd_tx_streams: f.u32(28),
                cfgd_rx_streams: f.u32(32),
                max_allowed_tx_power: f.u32(36) as u8 as i8,
            })
        }
        event::VDEV_STOPPED => {
            let f = require(&t, tag::VDEV_STOPPED_EVENT, 4)?;
            Event::VdevStopped { vdev_id: f.u32(0) }
        }
        event::VDEV_DELETE_RESP => {
            let f = require(&t, tag::VDEV_DELETE_RESP_EVENT, 4)?;
            Event::VdevDeleteResp { vdev_id: f.u32(0) }
        }
        event::VDEV_INSTALL_KEY_COMPLETE => {
            let f = require(&t, tag::VDEV_INSTALL_KEY_COMPLETE_EVENT, 24)?;
            Event::VdevInstallKeyComplete(InstallKeyComplete {
                vdev_id: f.u32(0),
                mac: mac_at(f.value, 4),
                key_idx: f.u32(12),
                key_flags: f.u32(16),
                status: f.u32(20),
            })
        }
        event::PEER_ASSOC_CONF => {
            let f = require(&t, tag::PEER_ASSOC_CONF_EVENT, 12)?;
            Event::PeerAssocConf { vdev_id: f.u32(0), mac: mac_at(f.value, 4) }
        }
        event::PEER_DELETE_RESP => {
            let f = require(&t, tag::PEER_DELETE_RESP_EVENT, 12)?;
            Event::PeerDeleteResp { vdev_id: f.u32(0), mac: mac_at(f.value, 4) }
        }
        event::PEER_STA_KICKOUT => {
            let f = require(&t, tag::PEER_STA_KICKOUT_EVENT, 16)?;
            Event::PeerStaKickout(PeerStaKickout {
                mac: mac_at(f.value, 0),
                reason: f.u32(8),
                rssi: f.u32(12),
            })
        }
        event::ROAM => {
            let f = require(&t, tag::ROAM_EVENT, 12)?;
            Event::Roam(RoamEvent { vdev_id: f.u32(0), reason: f.u32(4), rssi: f.u32(8) })
        }
        event::OFFLOAD_BCN_TX_STATUS => {
            let f = require(&t, tag::OFFLOAD_BCN_TX_STATUS_EVENT, 8)?;
            Event::BcnTxStatus { vdev_id: f.u32(0), tx_status: f.u32(4) }
        }
        _ => Event::Unknown { id, len: payload.len() },
    })
}

fn parse_service_ready(t: &[Tlv<'_>]) -> Result<ServiceReady, Error> {
    // struct wmi_service_ready_event: 32 words = 128 bytes.
    let f = require(t, tag::SERVICE_READY_EVENT, 128)?;
    // The first ARRAY_UINT32 is the service bitmap, WMI_SERVICE_BM_SIZE
    // (= 32) words, 4 services per word.
    let bitmap = t
        .iter()
        .find(|x| x.tag == tag::ARRAY_UINT32)
        .ok_or(Error::Missing { tag: tag::ARRAY_UINT32 })?;
    bitmap.need(32 * 4)?;
    let words: Vec<u32> = bitmap.u32s().collect();
    // The first ARRAY_STRUCT carries `wlan_host_mem_req` entries. Normally
    // each is a TLV (tag WLAN_HOST_MEM_REQ, 16-byte value); bare 16-byte
    // structs are accepted as well.
    let mut mem_reqs = Vec::new();
    if let Some(arr) = t.iter().find(|x| x.tag == tag::ARRAY_STRUCT) {
        let members: Result<Vec<Tlv<'_>>, Error> = arr.members().collect();
        match members {
            Ok(m) if m.iter().all(|x| x.tag == tag::WLAN_HOST_MEM_REQ && x.value.len() >= 16) => {
                for x in m {
                    mem_reqs.push(MemReq {
                        req_id: x.u32(0),
                        unit_size: x.u32(4),
                        num_unit_info: x.u32(8),
                        num_units: x.u32(12),
                    });
                }
            }
            _ if arr.value.len() % 16 == 0 => {
                for c in arr.value.chunks_exact(16) {
                    mem_reqs.push(MemReq {
                        req_id: rd(c, 0),
                        unit_size: rd(c, 4),
                        num_unit_info: rd(c, 8),
                        num_units: rd(c, 12),
                    });
                }
            }
            _ => return Err(Error::Invalid("service ready mem reqs")),
        }
    }
    let mut abi = [0u32; 6];
    for (i, a) in abi.iter_mut().enumerate() {
        *a = f.u32(4 + 4 * i);
    }
    Ok(ServiceReady {
        fw_build_vers: f.u32(0),
        fw_abi_vers: abi,
        phy_capability: f.u32(28),
        max_frag_entry: f.u32(32),
        num_rf_chains: f.u32(36),
        ht_cap_info: f.u32(40),
        vht_cap_info: f.u32(44),
        vht_supp_mcs: f.u32(48),
        hw_min_tx_power: f.u32(52),
        hw_max_tx_power: f.u32(56),
        sys_cap_info: f.u32(60),
        min_pkt_size_enable: f.u32(64),
        max_bcn_ie_size: f.u32(68),
        num_mem_reqs: f.u32(72),
        max_num_scan_channels: f.u32(76),
        hw_bd_id: f.u32(80),
        // hw_bd_info[5] @84
        max_supported_macs: f.u32(104),
        wmi_fw_sub_feat_caps: f.u32(108),
        num_dbs_hw_modes: f.u32(112),
        txrx_chainmask: f.u32(116),
        default_dbs_hw_mode_index: f.u32(120),
        num_msdu_desc: f.u32(124),
        services: ServiceMap::from_service_ready(&words),
        mem_reqs,
    })
}

fn parse_mac_phy(v: &[u8]) -> MacPhyCaps {
    let ids = rd(v, 4);
    MacPhyCaps {
        hw_mode_id: rd(v, 0),
        pdev_id: ids & 0xffff,
        hw_link_id: ids >> 16,
        phy_id: rd(v, 8),
        supported_flags: rd(v, 12),
        supported_bands: rd(v, 16),
        ampdu_density: rd(v, 20),
        max_bw_supported_2g: rd(v, 24),
        ht_cap_info_2g: rd(v, 28),
        vht_cap_info_2g: rd(v, 32),
        vht_supp_mcs_2g: rd(v, 36),
        he_cap_info_2g: rd(v, 40),
        he_supp_mcs_2g: rd(v, 44),
        tx_chain_mask_2g: rd(v, 48),
        rx_chain_mask_2g: rd(v, 52),
        max_bw_supported_5g: rd(v, 56),
        ht_cap_info_5g: rd(v, 60),
        vht_cap_info_5g: rd(v, 64),
        vht_supp_mcs_5g: rd(v, 68),
        he_cap_info_5g: rd(v, 72),
        he_supp_mcs_5g: rd(v, 76),
        tx_chain_mask_5g: rd(v, 80),
        rx_chain_mask_5g: rd(v, 84),
        he_cap_phy_info_2g: [rd(v, 88), rd(v, 92), rd(v, 96)],
        he_cap_phy_info_5g: [rd(v, 100), rd(v, 104), rd(v, 108)],
        // he_ppet2g @112, he_ppet5g @152, chainmask_table_id @192
        lmac_id: rd(v, 196),
        he_cap_info_2g_ext: rd(v, 200),
        he_cap_info_5g_ext: rd(v, 204),
        he_cap_info_internal: rd(v, 208),
        // wireless_modes @212, low/high 2g/5g freq @216..232
        nss_ratio: rd(v, 232),
    }
}

fn parse_service_ready_ext(t: &[Tlv<'_>]) -> Result<ServiceReadyExt, Error> {
    // struct wmi_service_ready_ext_event: 76 bytes.
    let f = require(t, tag::SERVICE_READY_EXT_EVENT, 76)?;
    let mut r = ServiceReadyExt {
        default_conc_scan_config_bits: f.u32(0),
        default_fw_config_bits: f.u32(4),
        // ppet @8..48
        he_cap_info: f.u32(48),
        mpdu_density: f.u32(52),
        max_bssid_rx_filters: f.u32(56),
        fw_build_vers_ext: f.u32(60),
        max_nlo_ssids: f.u32(64),
        max_bssid_indicator: f.u32(68),
        he_cap_info_ext: f.u32(72),
        ..ServiceReadyExt::default()
    };
    let mut array_no = 0;
    for x in t {
        match x.tag {
            tag::SOC_MAC_PHY_HW_MODE_CAPS => {
                x.need(8)?;
                r.num_hw_modes = x.u32(0);
                r.num_chainmask_tables = x.u32(4);
            }
            tag::SOC_HAL_REG_CAPABILITIES => {
                x.need(4)?;
                r.num_phy = x.u32(0);
            }
            tag::ARRAY_STRUCT => {
                // Order (ath12k_wmi_svc_rdy_ext_parse): hw mode caps, MAC/PHY
                // caps, HAL reg caps ext, chainmask combo, chainmask caps, OEM
                // DMA ring caps, DMA ring caps.
                match array_no {
                    0 => {
                        for m in x.members() {
                            let m = m?;
                            if m.tag != tag::HW_MODE_CAPABILITIES {
                                return Err(Error::Invalid("hw mode caps member tag"));
                            }
                            r.hw_modes.push(HwModeCap {
                                hw_mode_id: m.u32(0),
                                phy_id_map: m.u32(4),
                                // WMI_HW_MODE_CAP_CFG_TYPE GENMASK(27, 0)
                                hw_mode_config_type: m.u32(8) & 0x0fff_ffff,
                            });
                        }
                    }
                    1 => {
                        for m in x.members() {
                            let m = m?;
                            if m.tag != tag::MAC_PHY_CAPABILITIES {
                                return Err(Error::Invalid("mac phy caps member tag"));
                            }
                            r.mac_phy_caps.push(parse_mac_phy(m.value));
                        }
                    }
                    2 => {
                        for m in x.members() {
                            let m = m?;
                            if m.tag != tag::HAL_REG_CAPABILITIES_EXT {
                                return Err(Error::Invalid("hal reg caps ext member tag"));
                            }
                            r.hal_reg_caps.push(HalRegCapsExt {
                                phy_id: m.u32(0),
                                eeprom_reg_domain: m.u32(4),
                                eeprom_reg_domain_ext: m.u32(8),
                                regcap1: m.u32(12),
                                regcap2: m.u32(16),
                                wireless_modes: m.u32(20),
                                low_2ghz_chan: m.u32(24),
                                high_2ghz_chan: m.u32(28),
                                low_5ghz_chan: m.u32(32),
                                high_5ghz_chan: m.u32(36),
                            });
                        }
                    }
                    _ => {}
                }
                array_no += 1;
            }
            _ => {}
        }
    }
    Ok(r)
}

fn parse_ready(t: &[Tlv<'_>]) -> Result<Ready, Error> {
    // ath12k_wmi_ready_event_min_params: 52 bytes; full wmi_ready_event 60.
    let f = require(t, tag::READY_EVENT, 52)?;
    let mut abi = [0u32; 6];
    for (i, a) in abi.iter_mut().enumerate() {
        *a = f.u32(4 * i);
    }
    let mut r = Ready {
        fw_abi_vers: abi,
        mac_addr: mac_at(f.value, 24),
        status: f.u32(32),
        num_dscp_table: f.u32(36),
        num_extra_mac_addr: f.u32(40),
        num_total_peers: f.u32(44),
        num_extra_peers: f.u32(48),
        max_ast_index: f.u32(52),
        pktlog_defs_checksum: f.u32(56),
        extra_mac_addrs: Vec::new(),
    };
    if let Some(a) = find(t, tag::ARRAY_FIXED_STRUCT) {
        for c in a.value.chunks_exact(8).take(r.num_extra_mac_addr as usize) {
            r.extra_mac_addrs.push(mac_at(c, 0));
        }
    }
    Ok(r)
}

fn reg_rules(arr: &[u8], first: usize, n: usize) -> Result<Vec<RegRule>, Error> {
    // struct ath12k_wmi_reg_rule_ext_params: tlv_header, freq_info,
    // bw_pwr_info, flag_info, psd_power_info = 20 bytes per member.
    let mut v = Vec::with_capacity(n);
    for i in first..first + n {
        let b = i * 20;
        if arr.len() < b + 20 {
            return Err(Error::Invalid("reg rule count exceeds array"));
        }
        let freq = rd(arr, b + 4);
        let bw = rd(arr, b + 8);
        let flag = rd(arr, b + 12);
        let psd = rd(arr, b + 16);
        v.push(RegRule {
            start_freq: freq & 0xffff,
            end_freq: freq >> 16,
            max_bw: bw & 0xffff,
            reg_power: (bw >> 16) & 0xff,
            ant_gain: bw >> 24,
            flags: flag & 0xffff,
            psd_flag: psd & (1 << 2) != 0,
            psd_eirp: psd >> 16,
        });
    }
    Ok(v)
}

fn parse_reg_chan_list(t: &[Tlv<'_>]) -> Result<RegChanList, Error> {
    // struct wmi_reg_chan_list_cc_ext_event: 312 bytes.
    let f = require(t, tag::REG_CHAN_LIST_CC_EXT_EVENT, 312)?;
    // MAX_REG_RULES = 10, MAX_6GHZ_REG_RULES = 5.
    let n2 = f.u32(48) as usize;
    let n5 = f.u32(52) as usize;
    if n2 > 10 || n5 > 10 {
        return Err(Error::Invalid("too many 2/5 GHz reg rules"));
    }
    // AP counts: LPI @256, SP @252, VLP @260. Client arrays of 4
    // (WMI_REG_CLIENT_MAX; [0] default, [1] subordinate used): SP @264,
    // LPI @280, VLP @296.
    let ap = [f.u32(256) as usize, f.u32(252) as usize, f.u32(260) as usize];
    let cl_base = [280usize, 264, 296];
    let mut cl = [[0usize; 2]; 3];
    for (j, base) in cl_base.iter().enumerate() {
        for (i, c) in cl[j].iter_mut().enumerate() {
            *c = f.u32(base + 4 * i) as usize;
        }
    }
    if ap.iter().any(|&n| n > 5) || cl.iter().flatten().any(|&n| n > 5) {
        return Err(Error::Invalid("too many 6 GHz reg rules"));
    }
    let total = n2 + n5 + ap.iter().sum::<usize>() + cl.iter().flatten().sum::<usize>();
    if total == 0 {
        return Err(Error::Invalid("no reg rules"));
    }
    // Rules follow in the first ARRAY_STRUCT after the fixed param.
    let arr = t
        .iter()
        .skip_while(|x| x.tag != tag::REG_CHAN_LIST_CC_EXT_EVENT)
        .find(|x| x.tag == tag::ARRAY_STRUCT)
        .ok_or(Error::Missing { tag: tag::ARRAY_STRUCT })?
        .value;
    let mut at = 0;
    let rules_2g = reg_rules(arr, at, n2)?;
    at += n2;
    let all5 = reg_rules(arr, at, n5)?;
    // ath12k_wmi_ignore_num_extra_rules: count 5 GHz-list rules that start
    // in 6 GHz and keep only the first (n5 − count).
    let invalid = all5.iter().filter(|r| r.start_freq >= MIN_6GHZ_FREQ).count();
    let rules_5g = all5[..n5 - invalid].to_vec();
    at += n5;
    let mut rules_6g_ap: [Vec<RegRule>; 3] = Default::default();
    for (i, n) in ap.iter().enumerate() {
        rules_6g_ap[i] = reg_rules(arr, at, *n)?;
        at += n;
    }
    let mut rules_6g_client: [[Vec<RegRule>; 2]; 3] = Default::default();
    for (j, counts) in cl.iter().enumerate() {
        for (i, n) in counts.iter().enumerate() {
            rules_6g_client[j][i] = reg_rules(arr, at, *n)?;
            at += n;
        }
    }
    Ok(RegChanList {
        status_code: f.u32(0),
        phy_id: f.u32(4),
        alpha2: [f.value[8], f.value[9]],
        num_phy: f.u32(12),
        country_id: f.u32(16),
        domain_code: f.u32(20),
        dfs_region: f.u32(24),
        phybitmap: f.u32(28),
        min_bw_2g: f.u32(32),
        max_bw_2g: f.u32(36),
        min_bw_5g: f.u32(40),
        max_bw_5g: f.u32(44),
        client_type: f.u32(56),
        rules_2g,
        rules_5g,
        rules_6g_ap,
        rules_6g_client,
    })
}

fn parse_mgmt_rx<'a>(t: &[Tlv<'a>]) -> Result<MgmtRx<'a>, Error> {
    // struct ath12k_wmi_mgmt_rx_params: 68 bytes.
    let f = require(t, tag::MGMT_RX_HDR, 68)?;
    // The frame is the first ARRAY_BYTE.
    let arr = t
        .iter()
        .find(|x| x.tag == tag::ARRAY_BYTE)
        .ok_or(Error::Missing { tag: tag::ARRAY_BYTE })?;
    let buf_len = f.u32(16);
    let frame = arr
        .value
        .get(..buf_len as usize)
        .ok_or(Error::Invalid("mgmt rx buf_len exceeds frame"))?;
    Ok(MgmtRx {
        channel: f.u32(0),
        snr: f.u32(4),
        rate: f.u32(8),
        phy_mode: f.u32(12),
        buf_len,
        status: f.u32(20),
        rssi_ctl: [f.u32(24), f.u32(28), f.u32(32), f.u32(36)],
        flags: f.u32(40),
        rssi: f.u32(44) as i32,
        tsf_delta: f.u32(48),
        rx_tsf_l32: f.u32(52),
        rx_tsf_u32: f.u32(56),
        pdev_id: f.u32(60),
        chan_freq: f.u32(64),
        frame,
    })
}

// ===========================================================================
// Command builders
// ===========================================================================

/// `struct ath12k_wmi_resource_config_params` (the fields ath12k fills).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResourceConfig {
    pub num_vdevs: u32,
    pub num_peers: u32,
    pub num_offload_peers: u32,
    pub num_offload_reorder_buffs: u32,
    pub num_peer_keys: u32,
    pub num_tids: u32,
    pub ast_skid_limit: u32,
    pub tx_chain_mask: u32,
    pub rx_chain_mask: u32,
    pub rx_timeout_pri: [u32; 4],
    pub rx_decap_mode: u32,
    pub scan_max_pending_req: u32,
    pub bmiss_offload_max_vdev: u32,
    pub roam_offload_max_vdev: u32,
    pub roam_offload_max_ap_profiles: u32,
    pub num_mcast_groups: u32,
    pub num_mcast_table_elems: u32,
    pub mcast2ucast_mode: u32,
    pub tx_dbg_log_size: u32,
    pub num_wds_entries: u32,
    pub dma_burst_size: u32,
    pub mac_aggr_delim: u32,
    pub rx_skip_defrag_timeout_dup_detection_check: u32,
    pub vow_config: u32,
    pub gtk_offload_max_vdev: u32,
    pub num_msdu_desc: u32,
    pub max_frag_entries: u32,
    pub num_tdls_vdevs: u32,
    pub num_tdls_conn_table_entries: u32,
    pub beacon_tx_offload_max_vdev: u32,
    pub num_multicast_filter_entries: u32,
    pub num_wow_filters: u32,
    pub num_keep_alive_pattern: u32,
    pub keep_alive_pattern_size: u32,
    pub max_tdls_concurrent_sleep_sta: u32,
    pub max_tdls_concurrent_buffer_sta: u32,
    pub wmi_send_separate: u32,
    pub num_ocb_vdevs: u32,
    pub num_ocb_channels: u32,
    pub num_ocb_schedules: u32,
    pub flag1: u32,
    pub bpf_instruction_size: u32,
    pub max_bssid_rx_filters: u32,
    pub use_pdev_id: u32,
    pub peer_map_unmap_version: u32,
    pub sched_params: u32,
    pub twt_ap_pdev_count: u32,
    pub twt_ap_sta_count: u32,
    pub flags2: u32,
    pub host_service_flags: u32,
    pub ema_max_vap_cnt: u32,
    pub ema_max_profile_period: u32,
}

/// `WMI_RSRC_CFG_FLAG1_BSS_CHANNEL_INFO_64`.
pub const RSRC_FLAG1_BSS_CHANNEL_INFO_64: u32 = 1 << 5;
/// `WMI_RSRC_CFG_FLAG1_ACK_RSSI`.
pub const RSRC_FLAG1_ACK_RSSI: u32 = 1 << 18;
/// `WMI_RSRC_CFG_FLAGS2_CALC_NEXT_DTIM_COUNT_SET`.
pub const RSRC_FLAGS2_CALC_NEXT_DTIM_COUNT_SET: u32 = 1 << 9;
/// `WMI_RSRC_CFG_FLAGS2_FW_AST_INDICATION_DISABLE`.
pub const RSRC_FLAGS2_FW_AST_INDICATION_DISABLE: u32 = 1 << 18;
/// `WMI_RSRC_CFG_FLAGS2_WDS_NULL_FRAME_SUPPORT`.
pub const RSRC_FLAGS2_WDS_NULL_FRAME_SUPPORT: u32 = 1 << 22;
/// `WMI_RSRC_CFG_HOST_SVC_FLAG_REG_CC_EXT_SUPPORT_BIT`.
pub const RSRC_HOST_SVC_REG_CC_EXT_SUPPORT: u32 = 1 << 4;

impl ResourceConfig {
    /// `ath12k_wifi7_wmi_init_wcn7850` + `ath12k_wmi_copy_resource_config`.
    ///
    /// * `num_rf_chains` — from [`ServiceReady`] (chain masks
    ///   `(1 << n) − 1`).
    /// * `peer_metadata_ver` — [`peer_metadata::V1A`] if
    ///   [`service::PEER_METADATA_V1A_V1B_SUPPORT`], else
    ///   [`ServiceReadyExt2::peer_metadata_ver`].
    /// * `reg_cc_ext` — [`service::REG_CC_EXT_EVENT_SUPPORT`].
    /// * `wds_null_frame` — [`service::WDS_NULL_FRAME_SUPPORT`].
    #[must_use]
    pub fn wcn7850(num_rf_chains: u32, peer_metadata_ver: u32, reg_cc_ext: bool, wds_null_frame: bool) -> Self {
        let chains = if num_rf_chains >= 32 { u32::MAX } else { (1u32 << num_rf_chains).wrapping_sub(1) };
        let mut flags2 = ((peer_metadata_ver & 3) << 4)
            | RSRC_FLAGS2_CALC_NEXT_DTIM_COUNT_SET
            | RSRC_FLAGS2_FW_AST_INDICATION_DISABLE;
        if wds_null_frame {
            flags2 |= RSRC_FLAGS2_WDS_NULL_FRAME_SUPPORT;
        }
        ResourceConfig {
            num_vdevs: 4,
            num_peers: 16,
            num_tids: 32,
            num_offload_peers: 3,
            num_offload_reorder_buffs: 3,
            // TARGET_NUM_PEER_KEYS
            num_peer_keys: 2,
            // TARGET_AST_SKID_LIMIT
            ast_skid_limit: 16,
            tx_chain_mask: chains,
            rx_chain_mask: chains,
            // TARGET_RX_TIMEOUT_LO_PRI = 100, _HI_PRI = 40
            rx_timeout_pri: [100, 100, 100, 40],
            rx_decap_mode: txrx_mode::NATIVE_WIFI,
            scan_max_pending_req: 4,
            bmiss_offload_max_vdev: 3,
            roam_offload_max_vdev: 3,
            roam_offload_max_ap_profiles: 8,
            num_mcast_groups: 0,
            num_mcast_table_elems: 0,
            mcast2ucast_mode: 0,
            tx_dbg_log_size: 1024,
            num_wds_entries: 0,
            dma_burst_size: 0,
            mac_aggr_delim: 0,
            rx_skip_defrag_timeout_dup_detection_check: 0,
            vow_config: 0,
            gtk_offload_max_vdev: 2,
            num_msdu_desc: 0x400,
            max_frag_entries: 0xa,
            num_tdls_vdevs: 1,
            num_tdls_conn_table_entries: 8,
            beacon_tx_offload_max_vdev: 2,
            num_multicast_filter_entries: 0x20,
            num_wow_filters: 0x16,
            num_keep_alive_pattern: 0,
            use_pdev_id: 1,
            peer_map_unmap_version: 1,
            flag1: RSRC_FLAG1_BSS_CHANNEL_INFO_64 | RSRC_FLAG1_ACK_RSSI,
            flags2,
            host_service_flags: if reg_cc_ext { RSRC_HOST_SVC_REG_CC_EXT_SUPPORT } else { 0 },
            ..ResourceConfig::default()
        }
    }

    /// Fills the 292-byte `WMI_TAG_RESOURCE_CONFIG` struct at `b`.
    fn write(&self, w: &mut TlvWriter, b: usize) {
        let fields = [
            (4, self.num_vdevs),
            (8, self.num_peers),
            (12, self.num_offload_peers),
            (16, self.num_offload_reorder_buffs),
            (20, self.num_peer_keys),
            (24, self.num_tids),
            (28, self.ast_skid_limit),
            (32, self.tx_chain_mask),
            (36, self.rx_chain_mask),
            (40, self.rx_timeout_pri[0]),
            (44, self.rx_timeout_pri[1]),
            (48, self.rx_timeout_pri[2]),
            (52, self.rx_timeout_pri[3]),
            (56, self.rx_decap_mode),
            (60, self.scan_max_pending_req),
            (64, self.bmiss_offload_max_vdev),
            (68, self.roam_offload_max_vdev),
            (72, self.roam_offload_max_ap_profiles),
            (76, self.num_mcast_groups),
            (80, self.num_mcast_table_elems),
            (84, self.mcast2ucast_mode),
            (88, self.tx_dbg_log_size),
            (92, self.num_wds_entries),
            (96, self.dma_burst_size),
            (100, self.mac_aggr_delim),
            (104, self.rx_skip_defrag_timeout_dup_detection_check),
            (108, self.vow_config),
            (112, self.gtk_offload_max_vdev),
            (116, self.num_msdu_desc),
            (120, self.max_frag_entries),
            (124, self.num_tdls_vdevs),
            (128, self.num_tdls_conn_table_entries),
            (132, self.beacon_tx_offload_max_vdev),
            (136, self.num_multicast_filter_entries),
            (140, self.num_wow_filters),
            (144, self.num_keep_alive_pattern),
            (148, self.keep_alive_pattern_size),
            (152, self.max_tdls_concurrent_sleep_sta),
            (156, self.max_tdls_concurrent_buffer_sta),
            (160, self.wmi_send_separate),
            (164, self.num_ocb_vdevs),
            (168, self.num_ocb_channels),
            (172, self.num_ocb_schedules),
            (176, self.flag1),
            // smart_ant_cap 180, bk/be/vi/vo_minfree 184..200,
            // alloc_frag_desc 200, num_ns_ext_tuples_cfg 204: not copied by
            // Linux (stay 0).
            (208, self.bpf_instruction_size),
            (212, self.max_bssid_rx_filters),
            (216, self.use_pdev_id),
            // max_num_dbs_scan_duty_cycle 220, max_num_group_keys 224
            (228, self.peer_map_unmap_version),
            (232, self.sched_params),
            (236, self.twt_ap_pdev_count),
            (240, self.twt_ap_sta_count),
            // max_nlo_ssids 244 … msdu_flow_override_config1 268
            (272, self.flags2),
            (276, self.host_service_flags),
            // max_rnr_neighbours 280
            (284, self.ema_max_vap_cnt),
            (288, self.ema_max_profile_period),
        ];
        for (o, v) in fields {
            w.set_u32(b + o, v);
        }
    }
}

/// One host memory chunk for INIT (`struct ath12k_wmi_host_mem_chunk_params`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostMemChunk {
    pub req_id: u32,
    /// Only the low 32 bits go on the wire (`ptr` is `__le32`).
    pub paddr: u64,
    pub len: u32,
}

/// `struct ath12k_wmi_pdev_band_to_mac_params` argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BandToMac {
    pub pdev_id: u32,
    pub start_freq: u32,
    pub end_freq: u32,
}

/// `WMI_INIT_CMDID` (`ath12k_init_cmd_send`): `wmi_init_cmd` (32 bytes,
/// host ABI version zero), resource config (292), `ARRAY_STRUCT` of memory
/// chunks, and — only when `hw_mode` is `Some` (multi-pdev chips) — the
/// `PDEV_SET_HW_MODE_CMD` TLV plus `ARRAY_STRUCT` of band-to-MAC entries.
/// WCN7850: `init(&ResourceConfig::wcn7850(..), &[], None)`.
#[must_use]
pub fn init(cfg: &ResourceConfig, chunks: &[HostMemChunk], hw_mode: Option<(u32, &[BandToMac])>) -> Vec<u8> {
    let chunks = &chunks[..chunks.len().min(MAX_MEM_REQS)];
    let mut w = TlvWriter::new(cmd::INIT);
    let b = w.begin_fixed(tag::INIT_CMD, 32);
    w.set_u32(b + 28, chunks.len() as u32);
    let rc = w.begin_fixed(tag::RESOURCE_CONFIG, 292);
    cfg.write(&mut w, rc);
    w.put_tlv_hdr(tag::ARRAY_STRUCT, chunks.len() * 16);
    for c in chunks {
        // Linux quirk: member header len = 16 (struct size, header included).
        w.put_tlv_hdr(tag::WLAN_HOST_MEMORY_CHUNK, 16);
        w.put_u32(c.req_id);
        w.put_u32(c.paddr as u32);
        w.put_u32(c.len);
    }
    if let Some((mode, bands)) = hw_mode {
        let h = w.begin_fixed(tag::PDEV_SET_HW_MODE_CMD, 16);
        w.set_u32(h + 8, mode);
        w.set_u32(h + 12, bands.len() as u32);
        w.put_tlv_hdr(tag::ARRAY_STRUCT, bands.len() * 16);
        for m in bands {
            let e = w.begin_fixed(tag::PDEV_BAND_TO_MAC, 16);
            w.set_u32(e + 4, m.pdev_id);
            w.set_u32(e + 8, m.start_freq);
            w.set_u32(e + 12, m.end_freq);
        }
    }
    if !chunks.is_empty() {
        // Linux allocates room for WMI_MAX_MEM_REQS chunks; the unused tail
        // stays zero.
        let target = w.len() + (MAX_MEM_REQS - chunks.len()) * 16;
        while w.len() < target {
            w.put_u32(0);
        }
    }
    w.finish()
}

/// `WMI_PDEV_SET_HW_MODE_CMDID` (Linux: pdev_id [`PDEV_ID_SOC`], mode
/// [`hw_mode::DBS`] right after READY on single-pdev chips).
#[must_use]
pub fn pdev_set_hw_mode(pdev_id: u32, hw_mode_index: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PDEV_SET_HW_MODE);
    let b = w.begin_fixed(tag::PDEV_SET_HW_MODE_CMD, 16);
    w.set_u32(b + 4, pdev_id);
    w.set_u32(b + 8, hw_mode_index);
    w.finish()
}

/// `WMI_PDEV_SET_PARAM_CMDID` (`struct wmi_pdev_set_param_cmd`, 16 bytes).
#[must_use]
pub fn pdev_set_param(pdev_id: u32, param_id: u32, value: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PDEV_SET_PARAM);
    let b = w.begin_fixed(tag::PDEV_SET_PARAM_CMD, 16);
    w.set_u32(b + 4, pdev_id);
    w.set_u32(b + 8, param_id);
    w.set_u32(b + 12, value);
    w.finish()
}

/// `WMI_PDEV_DFS_PHYERR_OFFLOAD_ENABLE_CMDID`.
#[must_use]
pub fn pdev_dfs_phyerr_offload_enable(pdev_id: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PDEV_DFS_PHYERR_OFFLOAD_ENABLE);
    let b = w.begin_fixed(tag::PDEV_DFS_PHYERR_OFFLOAD_ENABLE_CMD, 8);
    w.set_u32(b + 4, pdev_id);
    w.finish()
}

/// `WMI_PDEV_SET_REGDOMAIN_CMDID` (not used by the WCN7850 station flow,
/// which relies on the firmware's regulatory database + country code).
#[must_use]
pub fn pdev_set_regdomain(pdev_id: u32, reg_domain: u32, rd_2g: u32, rd_5g: u32, ctl_2g: u32, ctl_5g: u32, dfs_domain: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PDEV_SET_REGDOMAIN);
    let b = w.begin_fixed(tag::PDEV_SET_REGDOMAIN_CMD, 32);
    w.set_u32(b + 4, pdev_id);
    w.set_u32(b + 8, reg_domain);
    w.set_u32(b + 12, rd_2g);
    w.set_u32(b + 16, rd_5g);
    w.set_u32(b + 20, ctl_2g);
    w.set_u32(b + 24, ctl_5g);
    w.set_u32(b + 28, dfs_domain);
    w.finish()
}

/// The mandatory part of `ath12k_mac_start` in order: PMF_QOS=1,
/// DYNAMIC_BW=1, ARP_AC_OVERRIDE=0, DFS phyerr offload, MESH_MCAST_ENABLE=1,
/// TX/RX chain masks (`__ath12k_set_antenna`), and IDLE_PS_CONFIG=1 if
/// `idle_ps`. The scan channel list follows (not included).
#[must_use]
pub fn pdev_start_defaults(pdev_id: u32, tx_chainmask: u32, rx_chainmask: u32, idle_ps: bool) -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    v.push(pdev_set_param(pdev_id, pdev_param::PMF_QOS, 1));
    v.push(pdev_set_param(pdev_id, pdev_param::DYNAMIC_BW, 1));
    v.push(pdev_set_param(pdev_id, pdev_param::ARP_AC_OVERRIDE, 0));
    v.push(pdev_dfs_phyerr_offload_enable(pdev_id));
    v.push(pdev_set_param(pdev_id, pdev_param::MESH_MCAST_ENABLE, 1));
    v.push(pdev_set_param(pdev_id, pdev_param::TX_CHAIN_MASK, tx_chainmask));
    v.push(pdev_set_param(pdev_id, pdev_param::RX_CHAIN_MASK, rx_chainmask));
    if idle_ps {
        v.push(pdev_set_param(pdev_id, pdev_param::IDLE_PS_CONFIG, 1));
    }
    v
}

/// `WMI_VDEV_SET_PARAM_CMDID` (16 bytes).
#[must_use]
pub fn vdev_set_param(vdev_id: u32, param_id: u32, value: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::VDEV_SET_PARAM);
    let b = w.begin_fixed(tag::VDEV_SET_PARAM_CMD, 16);
    w.set_u32(b + 4, vdev_id);
    w.set_u32(b + 8, param_id);
    w.set_u32(b + 12, value);
    w.finish()
}

/// `WMI_PEER_SET_PARAM_CMDID` (24 bytes: vdev, mac, param, value).
#[must_use]
pub fn peer_set_param(vdev_id: u32, mac: [u8; 6], param_id: u32, value: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PEER_SET_PARAM);
    let b = w.begin_fixed(tag::PEER_SET_PARAM_CMD, 24);
    w.set_u32(b + 4, vdev_id);
    w.set_bytes(b + 8, &mac8(&mac));
    w.set_u32(b + 16, param_id);
    w.set_u32(b + 20, value);
    w.finish()
}

/// `WMI_STA_POWERSAVE_MODE_CMDID` — `false` keeps station power save off.
#[must_use]
pub fn sta_powersave_mode(vdev_id: u32, enable: bool) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::STA_POWERSAVE_MODE);
    let b = w.begin_fixed(tag::STA_POWERSAVE_MODE_CMD, 12);
    w.set_u32(b + 4, vdev_id);
    w.set_u32(b + 8, u32::from(enable));
    w.finish()
}

/// `WMI_STA_POWERSAVE_PARAM_CMDID` ([`sta_ps`]).
#[must_use]
pub fn sta_powersave_param(vdev_id: u32, param: u32, value: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::STA_POWERSAVE_PARAM);
    let b = w.begin_fixed(tag::STA_POWERSAVE_PARAM_CMD, 16);
    w.set_u32(b + 4, vdev_id);
    w.set_u32(b + 8, param);
    w.set_u32(b + 12, value);
    w.finish()
}

/// `WMI_SET_CURRENT_COUNTRY_CMDID` (`current_cc_support` chips: WCN7850).
/// The two ASCII letters occupy the low bytes of `new_alpha2`.
#[must_use]
pub fn set_current_country(pdev_id: u32, alpha2: [u8; 2]) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::SET_CURRENT_COUNTRY);
    let b = w.begin_fixed(tag::SET_CURRENT_COUNTRY_CMD, 12);
    w.set_u32(b + 4, pdev_id);
    w.set_bytes(b + 8, &alpha2);
    w.finish()
}

/// Country selector of [`set_init_country`] (`enum wmi_reg_cc_setting_type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InitCountry {
    /// `WMI_COUNTRY_INFO_TYPE_ALPHA` — Linux copies 3 bytes (alpha2 + NUL).
    Alpha2([u8; 2]),
    CountryCode(u32),
    RegDomain(u32),
}

/// `WMI_SET_INIT_COUNTRY_CMDID` (chips without `current_cc_support`).
#[must_use]
pub fn set_init_country(pdev_id: u32, cc: InitCountry) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::SET_INIT_COUNTRY);
    let b = w.begin_fixed(tag::SET_INIT_COUNTRY_CMD, 16);
    w.set_u32(b + 4, pdev_id);
    match cc {
        InitCountry::Alpha2(a) => {
            w.set_u32(b + 8, 0);
            w.set_bytes(b + 12, &a);
        }
        InitCountry::CountryCode(c) => {
            w.set_u32(b + 8, 1);
            w.set_u32(b + 12, c);
        }
        InitCountry::RegDomain(r) => {
            w.set_u32(b + 8, 2);
            w.set_u32(b + 12, r);
        }
    }
    w.finish()
}

/// `WMI_11D_SCAN_START_CMDID` (Linux: period [`SCAN_11D_INTERVAL_MS`],
/// start interval 0).
#[must_use]
pub fn start_11d_scan(vdev_id: u32, scan_period_ms: u32, start_interval_ms: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::START_11D_SCAN);
    let b = w.begin_fixed(tag::START_11D_SCAN_CMD, 16);
    w.set_u32(b + 4, vdev_id);
    w.set_u32(b + 8, scan_period_ms);
    w.set_u32(b + 12, start_interval_ms);
    w.finish()
}

/// `WMI_11D_SCAN_STOP_CMDID`.
#[must_use]
pub fn stop_11d_scan(vdev_id: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::STOP_11D_SCAN);
    let b = w.begin_fixed(tag::STOP_11D_SCAN_CMD, 8);
    w.set_u32(b + 4, vdev_id);
    w.finish()
}

/// One channel of `WMI_SCAN_CHAN_LIST_CMDID` (`struct ath12k_wmi_channel_arg`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanChannel {
    pub mhz: u32,
    pub cfreq1: u32,
    pub cfreq2: u32,
    /// [`phy_mode`].
    pub phy_mode: u32,
    pub passive: bool,
    pub dfs: bool,
    pub allow_ht: bool,
    pub allow_vht: bool,
    pub allow_he: bool,
    pub half_rate: bool,
    pub quarter_rate: bool,
    pub psc: bool,
    /// Units of 0.5 dBm.
    pub min_power: u32,
    pub max_power: u32,
    pub max_reg_power: u32,
    pub antenna_max: u32,
    pub reg_class_id: u32,
}

impl ScanChannel {
    /// What `ath12k_reg_update_chan_list` sends for an enabled channel:
    /// HT/VHT/HE allowed (encoded as ALLOW_HE only), passive if NO_IR or
    /// radar, 11G on 2.4 GHz else 11A, powers (dBm) doubled.
    #[must_use]
    pub fn linux(mhz: u32, max_power_dbm: u32, max_reg_power_dbm: u32, max_antenna_gain: u32, no_ir: bool, radar: bool, psc: bool) -> Self {
        ScanChannel {
            mhz,
            cfreq1: mhz,
            cfreq2: 0,
            phy_mode: if mhz < 3000 { phy_mode::MODE_11G } else { phy_mode::MODE_11A },
            passive: no_ir || radar,
            dfs: radar,
            allow_ht: true,
            allow_vht: true,
            allow_he: true,
            psc,
            max_power: max_power_dbm * 2,
            max_reg_power: max_reg_power_dbm * 2,
            antenna_max: max_antenna_gain * 2,
            ..ScanChannel::default()
        }
    }

    fn info(&self) -> u32 {
        let mut i = 0;
        if self.passive {
            i |= chan_info::PASSIVE;
        }
        if self.allow_he {
            i |= chan_info::ALLOW_HE;
        } else if self.allow_vht {
            i |= chan_info::ALLOW_VHT;
        } else if self.allow_ht {
            i |= chan_info::ALLOW_HT;
        }
        if self.half_rate {
            i |= chan_info::HALF_RATE;
        }
        if self.quarter_rate {
            i |= chan_info::QUARTER_RATE;
        }
        if self.psc {
            i |= chan_info::PSC;
        }
        if self.dfs {
            i |= chan_info::DFS;
        }
        i | (self.phy_mode & chan_info::MODE_MASK)
    }
}

/// One `WMI_SCAN_CHAN_LIST_CMDID` message (`append` sets
/// `WMI_APPEND_TO_EXISTING_CHAN_LIST_FLAG`, used for the 2nd+ message).
#[must_use]
pub fn scan_chan_list(pdev_id: u32, chans: &[ScanChannel], append: bool) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::SCAN_CHAN_LIST);
    let b = w.begin_fixed(tag::SCAN_CHAN_LIST_CMD, 16);
    w.set_u32(b + 4, chans.len() as u32);
    w.set_u32(b + 8, if append { scan::APPEND_TO_EXISTING_CHAN_LIST } else { 0 });
    w.set_u32(b + 12, pdev_id);
    // Linux quirk: ath12k_wmi_tlv_cmd_hdr on the array → len = 28·n − 4.
    w.put_tlv_hdr(tag::ARRAY_STRUCT, (chans.len() * 28).saturating_sub(4));
    for c in chans {
        let e = w.begin_fixed(tag::CHANNEL, 28);
        w.set_u32(e + 4, c.mhz);
        w.set_u32(e + 8, c.cfreq1);
        w.set_u32(e + 12, c.cfreq2);
        w.set_u32(e + 16, c.info());
        // reg_info_1: min 7:0, max 15:8, max reg 23:16, reg class 31:24
        w.set_u32(
            e + 20,
            (c.min_power & 0xff) | ((c.max_power & 0xff) << 8) | ((c.max_reg_power & 0xff) << 16) | ((c.reg_class_id & 0xff) << 24),
        );
        // reg_info_2: antenna max 7:0, max tx power 15:8 (= max reg power)
        w.set_u32(e + 24, (c.antenna_max & 0xff) | ((c.max_reg_power & 0xff) << 8));
    }
    w.finish()
}

/// Splits a channel list like `ath12k_wmi_send_scan_chan_list_cmd`: at most
/// 58 channels and `(max_msg_len − 20) / 28` per message (`max_msg_len`
/// from the HTC connect response of WMI_CONTROL); later messages append.
#[must_use]
pub fn scan_chan_list_split(pdev_id: u32, chans: &[ScanChannel], max_msg_len: usize) -> Vec<Vec<u8>> {
    let per = (max_msg_len.saturating_sub(20) / 28).clamp(1, MAX_NUM_CHAN_PER_CMD);
    chans
        .chunks(per)
        .enumerate()
        .map(|(i, c)| scan_chan_list(pdev_id, c, i > 0))
        .collect()
}

/// Arguments of `WMI_START_SCAN_CMDID` (`struct ath12k_wmi_scan_req_arg`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartScan<'a> {
    pub scan_id: u32,
    pub scan_req_id: u32,
    pub vdev_id: u32,
    /// Linux never copies its priority into the command: 0 on the wire.
    pub priority: u32,
    /// [`scan`]`::EVENT_*` mask.
    pub notify_events: u32,
    /// [`scan`] flags; [`scan::FLAG_PASSIVE`] is added when `ssids` is empty.
    pub ctrl_flags: u32,
    pub dwell_time_active: u32,
    pub dwell_time_active_2g: u32,
    pub dwell_time_passive: u32,
    pub dwell_time_active_6g: u32,
    pub dwell_time_passive_6g: u32,
    pub min_rest_time: u32,
    pub max_rest_time: u32,
    pub repeat_probe_time: u32,
    pub probe_spacing_time: u32,
    pub idle_time: u32,
    pub max_scan_time: u32,
    pub probe_delay: u32,
    pub burst_duration: u32,
    pub n_probes: u32,
    /// Channel centre frequencies (MHz).
    pub channels: &'a [u32],
    /// SSIDs to probe (≤ 32 bytes each; `b""` = wildcard).
    pub ssids: &'a [&'a [u8]],
    /// Probe request addresses (Linux: one broadcast entry).
    pub bssids: &'a [[u8; 6]],
    /// Extra IEs for the probe request.
    pub ie: &'a [u8],
}

const BCAST_LIST: [[u8; 6]; 1] = [BROADCAST];

impl<'a> StartScan<'a> {
    /// `ath12k_wmi_start_scan_init` + `ath12k_mac_initiate_hw_scan`
    /// defaults: scan id [`SCAN_ID`], req id 1, events STARTED|COMPLETED|
    /// BSS_CHANNEL|FOREIGN_CHAN|DEQUEUED, `CHAN_STAT_EVENT`, dwell active
    /// 50 / passive 150 / 6 GHz 70 ms, rest 50..500 ms, max scan 20 s,
    /// probe delay 5 ms, one broadcast BSSID.
    #[must_use]
    pub fn new(vdev_id: u32, channels: &'a [u32], ssids: &'a [&'a [u8]], ie: &'a [u8]) -> Self {
        StartScan {
            scan_id: SCAN_ID,
            scan_req_id: 1,
            vdev_id,
            priority: 0,
            notify_events: scan::EVENT_STARTED
                | scan::EVENT_COMPLETED
                | scan::EVENT_BSS_CHANNEL
                | scan::EVENT_FOREIGN_CHAN
                | scan::EVENT_DEQUEUED,
            ctrl_flags: scan::CHAN_STAT_EVENT,
            dwell_time_active: 50,
            dwell_time_active_2g: 0,
            dwell_time_passive: 150,
            dwell_time_active_6g: 70,
            dwell_time_passive_6g: 70,
            min_rest_time: 50,
            max_rest_time: 500,
            repeat_probe_time: 0,
            probe_spacing_time: 0,
            idle_time: 0,
            max_scan_time: 20_000,
            probe_delay: 5,
            burst_duration: 0,
            n_probes: 0,
            channels,
            ssids,
            bssids: &BCAST_LIST,
            ie,
        }
    }
}

/// `WMI_START_SCAN_CMDID`: fixed struct (160 bytes), `ARRAY_UINT32`
/// channels, `ARRAY_FIXED_STRUCT` SSIDs (36 bytes each: len + 32),
/// `ARRAY_FIXED_STRUCT` BSSIDs (8 bytes each), `ARRAY_BYTE` IEs (padded).
/// The firmware answers with `WMI_SCAN_EVENTID` STARTED.
#[must_use]
pub fn start_scan(a: &StartScan<'_>) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::START_SCAN);
    let b = w.begin_fixed(tag::START_SCAN_CMD, 160);
    let mut flags = a.ctrl_flags;
    if a.ssids.is_empty() {
        flags |= scan::FLAG_PASSIVE;
    }
    for (o, v) in [
        (4, a.scan_id),
        (8, a.scan_req_id),
        (12, a.vdev_id),
        (16, a.priority),
        (20, a.notify_events),
        (24, a.dwell_time_active),
        (28, a.dwell_time_passive),
        (32, a.min_rest_time),
        (36, a.max_rest_time),
        (40, a.repeat_probe_time),
        (44, a.probe_spacing_time),
        (48, a.idle_time),
        (52, a.max_scan_time),
        (56, a.probe_delay),
        (60, flags),
        (64, a.burst_duration),
        (68, a.channels.len() as u32),
        (72, a.bssids.len() as u32),
        (76, a.ssids.len() as u32),
        (80, a.ie.len() as u32),
        (84, a.n_probes),
        // mac_addr 88, mac_mask 96, ie_bitmap 104..136, num_vendor_oui
        // 136, scan_ctrl_flags_ext 140
        (144, a.dwell_time_active_2g),
        (148, a.dwell_time_active_6g),
        (152, a.dwell_time_passive_6g),
        // scan_start_offset 156
    ] {
        w.set_u32(b + o, v);
    }
    w.put_array_u32(a.channels);
    w.put_tlv_hdr(tag::ARRAY_FIXED_STRUCT, a.ssids.len() * 36);
    for s in a.ssids {
        let s = &s[..s.len().min(32)];
        w.put_u32(s.len() as u32);
        let mut ssid = [0u8; 32];
        ssid[..s.len()].copy_from_slice(s);
        w.put_bytes(&ssid);
    }
    w.put_tlv_hdr(tag::ARRAY_FIXED_STRUCT, a.bssids.len() * 8);
    for m in a.bssids {
        w.put_bytes(&mac8(m));
    }
    w.put_array_bytes(a.ie);
    w.finish()
}

/// `WMI_STOP_SCAN_CMDID` (24 bytes). Linux `ath12k_scan_stop`: requestor 0,
/// scan id [`SCAN_ID`], req type [`scan::STOP_ONE`], vdev 0, pdev id.
#[must_use]
pub fn stop_scan(requestor: u32, scan_id: u32, req_type: u32, vdev_id: u32, pdev_id: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::STOP_SCAN);
    let b = w.begin_fixed(tag::STOP_SCAN_CMD, 24);
    w.set_u32(b + 4, requestor);
    w.set_u32(b + 8, scan_id);
    w.set_u32(b + 12, req_type);
    w.set_u32(b + 16, vdev_id);
    w.set_u32(b + 20, pdev_id);
    w.finish()
}

/// Arguments of `WMI_VDEV_CREATE_CMDID` (`ath12k_wmi_vdev_create_arg`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VdevCreate {
    pub vdev_id: u32,
    /// [`vdev_type`].
    pub vdev_type: u32,
    /// [`vdev_subtype`].
    pub subtype: u32,
    pub pdev_id: u32,
    pub mac: [u8; 6],
    pub mbssid_flags: u32,
    pub mbssid_tx_vdev_id: u32,
    /// `None` = [`INVALID_VDEV_STATS_ID`] (valid bit clear).
    pub stats_id: Option<u32>,
    /// (tx, rx) streams for 2 GHz and 5 GHz (6 GHz rides on 5 GHz).
    pub chains_2g: (u32, u32),
    pub chains_5g: (u32, u32),
    /// MLD address for an MLO vdev (adds the MLO TLV).
    pub mld_addr: Option<[u8; 6]>,
}

impl VdevCreate {
    /// A station vdev as `ath12k_mac_setup_vdev_create_arg` builds it on
    /// WCN7850 (pdev 0, both bands supported, `num_chains` = tx/rx chains,
    /// stats id = first free id, here `vdev_id`).
    #[must_use]
    pub fn sta(vdev_id: u32, mac: [u8; 6], num_chains: u32) -> Self {
        VdevCreate {
            vdev_id,
            vdev_type: vdev_type::STA,
            subtype: vdev_subtype::NONE,
            pdev_id: 0,
            mac,
            mbssid_flags: VDEV_MBSSID_FLAGS_NON_MBSSID_AP,
            mbssid_tx_vdev_id: 0,
            stats_id: Some(vdev_id),
            chains_2g: (num_chains, num_chains),
            chains_5g: (num_chains, num_chains),
            mld_addr: None,
        }
    }
}

/// `WMI_VDEV_CREATE_CMDID`: fixed struct (48 bytes) + `ARRAY_STRUCT` of two
/// `VDEV_TXRX_STREAMS` (2G, 5G) [+ MLO params]. No completion event.
#[must_use]
pub fn vdev_create(a: &VdevCreate) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::VDEV_CREATE);
    let b = w.begin_fixed(tag::VDEV_CREATE_CMD, 48);
    w.set_u32(b + 4, a.vdev_id);
    w.set_u32(b + 8, a.vdev_type);
    w.set_u32(b + 12, a.subtype);
    w.set_bytes(b + 16, &mac8(&a.mac));
    // num_cfg_txrx_streams = WMI_NUM_SUPPORTED_BAND_MAX
    w.set_u32(b + 24, 2);
    w.set_u32(b + 28, a.pdev_id);
    w.set_u32(b + 32, a.mbssid_flags);
    w.set_u32(b + 36, a.mbssid_tx_vdev_id);
    match a.stats_id {
        Some(id) if id != INVALID_VDEV_STATS_ID => {
            w.set_u32(b + 40, 1);
            w.set_u32(b + 44, id);
        }
        _ => w.set_u32(b + 44, INVALID_VDEV_STATS_ID),
    }
    w.put_tlv_hdr(tag::ARRAY_STRUCT, 2 * 16);
    for (band, (tx, rx)) in [(BAND_2G, a.chains_2g), (BAND_5G, a.chains_5g)] {
        let s = w.begin_fixed(tag::VDEV_TXRX_STREAMS, 16);
        w.set_u32(s + 4, band);
        w.set_u32(s + 8, tx);
        w.set_u32(s + 12, rx);
    }
    if let Some(mld) = a.mld_addr {
        w.put_tlv_hdr(tag::ARRAY_STRUCT, 12);
        let m = w.begin_fixed(tag::MLO_VDEV_CREATE_PARAMS, 12);
        w.set_bytes(m + 4, &mac8(&mld));
    }
    w.finish()
}

/// What `ath12k_mac_vdev_create` sends right after VDEV_CREATE for a
/// station: TX_ENCAP_TYPE, RX_DECAP_TYPE ([`txrx_mode`]; native wifi
/// unless mac80211 encap/decap offload is used), NSS, station PS params
/// (RX wake policy WAKE, TX wake threshold ALWAYS, PS-poll count no max),
/// power save off, RTS threshold (`u32::MAX` = off, the wiphy default).
#[must_use]
pub fn sta_vdev_setup(vdev_id: u32, nss: u32, tx_encap: u32, rx_decap: u32) -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    v.push(vdev_set_param(vdev_id, vdev_param::TX_ENCAP_TYPE, tx_encap));
    v.push(vdev_set_param(vdev_id, vdev_param::RX_DECAP_TYPE, rx_decap));
    v.push(vdev_set_param(vdev_id, vdev_param::NSS, nss.max(1)));
    v.push(sta_powersave_param(vdev_id, sta_ps::PARAM_RX_WAKE_POLICY, sta_ps::RX_WAKE_POLICY_WAKE));
    v.push(sta_powersave_param(vdev_id, sta_ps::PARAM_TX_WAKE_THRESHOLD, sta_ps::TX_WAKE_THRESHOLD_ALWAYS));
    v.push(sta_powersave_param(vdev_id, sta_ps::PARAM_PSPOLL_COUNT, sta_ps::PSPOLL_COUNT_NO_MAX));
    v.push(sta_powersave_mode(vdev_id, false));
    v.push(vdev_set_param(vdev_id, vdev_param::RTS_THRESHOLD, u32::MAX));
    v
}

fn vdev_only(cmd_id: u32, t: u16, vdev_id: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd_id);
    let b = w.begin_fixed(t, 8);
    w.set_u32(b + 4, vdev_id);
    w.finish()
}

/// `WMI_VDEV_DELETE_CMDID` → `WMI_VDEV_DELETE_RESP_EVENTID`.
#[must_use]
pub fn vdev_delete(vdev_id: u32) -> Vec<u8> {
    vdev_only(cmd::VDEV_DELETE, tag::VDEV_DELETE_CMD, vdev_id)
}

/// `WMI_VDEV_STOP_CMDID` → `WMI_VDEV_STOPPED_EVENTID`.
#[must_use]
pub fn vdev_stop(vdev_id: u32) -> Vec<u8> {
    vdev_only(cmd::VDEV_STOP, tag::VDEV_STOP_CMD, vdev_id)
}

/// `WMI_VDEV_DOWN_CMDID` (no event).
#[must_use]
pub fn vdev_down(vdev_id: u32) -> Vec<u8> {
    vdev_only(cmd::VDEV_DOWN, tag::VDEV_DOWN_CMD, vdev_id)
}

/// Channel of `WMI_VDEV_START_REQUEST_CMDID` (`wmi_vdev_start_req_arg`
/// channel part → `ath12k_wmi_put_wmi_channel`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Channel {
    /// Primary 20 MHz centre (MHz).
    pub freq: u32,
    /// Centre of the whole channel (MHz); for HE160/EHT160/EHT320 the
    /// builder derives the segment centres like Linux.
    pub band_center_freq1: u32,
    /// Ignored by Linux (recomputed); kept for completeness.
    pub band_center_freq2: u32,
    /// [`phy_mode`] (Linux uses the EHT mode of band/width, e.g.
    /// `MODE_11BE_EHT80` on 5 GHz 80 MHz, `MODE_11BE_EHT20_2G` on 2.4 GHz).
    pub mode: u32,
    pub passive: bool,
    pub allow_ibss: bool,
    pub allow_ht: bool,
    pub allow_vht: bool,
    pub allow_he: bool,
    pub ht40plus: bool,
    pub chan_radar: bool,
    pub freq2_radar: bool,
    /// dBm.
    pub max_power: u32,
    pub max_reg_power: u32,
    pub max_antenna_gain: u32,
}

/// Arguments of `WMI_VDEV_START_REQUEST_CMDID`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VdevStart<'a> {
    pub vdev_id: u32,
    pub beacon_interval: u32,
    pub dtim_period: u32,
    pub bcn_tx_rate: u32,
    pub num_noa_descriptors: u32,
    pub pref_tx_streams: u32,
    pub pref_rx_streams: u32,
    pub cac_duration_ms: u32,
    pub regdomain: u32,
    pub he_ops: u32,
    /// Linux sends `~punctured` → `0xffff_ffff` when nothing is punctured.
    pub punct_bitmap: u32,
    pub mbssid_flags: u32,
    pub mbssid_tx_vdev_id: u32,
    /// AP only; ignored on restart.
    pub ssid: &'a [u8],
    pub hidden_ssid: bool,
    pub pmf_enabled: bool,
    pub channel: Channel,
    /// `WMI_VDEV_RESTART_REQUEST_CMDID` instead of START.
    pub restart: bool,
}

impl<'a> VdevStart<'a> {
    /// `ath12k_mac_vdev_start_restart` for a station: no SSID, punct
    /// bitmap all ones, NON_MBSSID_AP flags, streams = `nss`.
    #[must_use]
    pub fn sta(vdev_id: u32, channel: Channel, beacon_interval: u32, dtim_period: u32, nss: u32) -> Self {
        VdevStart {
            vdev_id,
            beacon_interval,
            dtim_period,
            bcn_tx_rate: 0,
            num_noa_descriptors: 0,
            pref_tx_streams: nss,
            pref_rx_streams: nss,
            cac_duration_ms: 0,
            regdomain: 0,
            he_ops: 0,
            punct_bitmap: u32::MAX,
            mbssid_flags: VDEV_MBSSID_FLAGS_NON_MBSSID_AP,
            mbssid_tx_vdev_id: 0,
            ssid: &[],
            hidden_ssid: false,
            pmf_enabled: false,
            channel,
            restart: false,
        }
    }
}

/// `WMI_VDEV_START_REQUEST_CMDID` (or RESTART): fixed struct (116 bytes),
/// `WMI_TAG_CHANNEL` (28), empty `ARRAY_STRUCT` (NoA descriptors).
/// → `WMI_VDEV_START_RESP_EVENTID`.
#[must_use]
pub fn vdev_start(a: &VdevStart<'_>) -> Vec<u8> {
    let mut w = TlvWriter::new(if a.restart { cmd::VDEV_RESTART_REQUEST } else { cmd::VDEV_START_REQUEST });
    let b = w.begin_fixed(tag::VDEV_START_REQUEST_CMD, 116);
    let mut flags = vdev_start_flags::LDPC_RX_ENABLED;
    if !a.restart {
        let s = &a.ssid[..a.ssid.len().min(32)];
        if !s.is_empty() {
            w.set_u32(b + 24, s.len() as u32);
            w.set_bytes(b + 28, s);
        }
        if a.hidden_ssid {
            flags |= vdev_start_flags::HIDDEN_SSID;
        }
        if a.pmf_enabled {
            flags |= vdev_start_flags::PMF_ENABLED;
        }
    }
    for (o, v) in [
        (4, a.vdev_id),
        // requestor_id 8
        (12, a.beacon_interval),
        (16, a.dtim_period),
        (20, flags),
        (60, a.bcn_tx_rate),
        // bcn_txpower 64
        (68, a.num_noa_descriptors),
        // disable_hw_ack 72
        (76, a.pref_tx_streams),
        (80, a.pref_rx_streams),
        (84, a.he_ops),
        (88, a.cac_duration_ms),
        (92, a.regdomain),
        // min_data_rate 96
        (100, a.mbssid_flags),
        (104, a.mbssid_tx_vdev_id),
        // eht_ops 108
        (112, a.punct_bitmap),
    ] {
        w.set_u32(b + o, v);
    }
    let c = &a.channel;
    let e = w.begin_fixed(tag::CHANNEL, 28);
    let cf1 = c.band_center_freq1;
    let (f1, f2) = match c.mode {
        phy_mode::MODE_11BE_EHT320 => (if c.freq > cf1 { cf1 + 80 } else { cf1.saturating_sub(80) }, cf1),
        phy_mode::MODE_11BE_EHT160 | phy_mode::MODE_11AX_HE160 => {
            (if c.freq > cf1 { cf1 + 40 } else { cf1.saturating_sub(40) }, cf1)
        }
        _ => (cf1, 0),
    };
    let mut info = c.mode & chan_info::MODE_MASK;
    for (on, bit) in [
        (c.passive, chan_info::PASSIVE),
        (c.allow_ibss, chan_info::ADHOC_ALLOWED),
        (c.allow_ht, chan_info::ALLOW_HT),
        (c.allow_vht, chan_info::ALLOW_VHT),
        (c.allow_he, chan_info::ALLOW_HE),
        (c.ht40plus, chan_info::HT40_PLUS),
        (c.chan_radar, chan_info::DFS),
        (c.freq2_radar, chan_info::DFS_FREQ2),
    ] {
        if on {
            info |= bit;
        }
    }
    w.set_u32(e + 4, c.freq);
    w.set_u32(e + 8, f1);
    w.set_u32(e + 12, f2);
    w.set_u32(e + 16, info);
    // reg_info_1: max power 15:8, max reg power 23:16
    w.set_u32(e + 20, ((c.max_power & 0xff) << 8) | ((c.max_reg_power & 0xff) << 16));
    // reg_info_2: antenna max 7:0, max tx power 15:8
    w.set_u32(e + 24, (c.max_antenna_gain & 0xff) | ((c.max_power & 0xff) << 8));
    w.put_tlv_hdr(tag::ARRAY_STRUCT, 0);
    w.finish()
}

/// `WMI_VDEV_UP_CMDID` (36 bytes). `tx_bssid` = (transmitting BSSID,
/// non-tx profile index, profile count) for a non-transmitted MBSSID AP.
#[must_use]
pub fn vdev_up(vdev_id: u32, aid: u32, bssid: [u8; 6], tx_bssid: Option<([u8; 6], u32, u32)>) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::VDEV_UP);
    let b = w.begin_fixed(tag::VDEV_UP_CMD, 36);
    w.set_u32(b + 4, vdev_id);
    w.set_u32(b + 8, aid);
    w.set_bytes(b + 12, &mac8(&bssid));
    if let Some((tx, idx, cnt)) = tx_bssid {
        w.set_bytes(b + 20, &mac8(&tx));
        w.set_u32(b + 28, idx);
        w.set_u32(b + 32, cnt);
    }
    w.finish()
}

/// `WMI_PEER_CREATE_CMDID`: fixed (20 bytes) + `ARRAY_STRUCT` with one
/// `MLO_PEER_CREATE_PARAMS` (flags = MLO_ENABLED if `ml_enabled`) — Linux
/// always sends the MLO TLV. Completion: HTT PEER_MAP.
#[must_use]
pub fn peer_create(vdev_id: u32, mac: [u8; 6], peer_type: u32, ml_enabled: bool) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PEER_CREATE);
    let b = w.begin_fixed(tag::PEER_CREATE_CMD, 20);
    w.set_u32(b + 4, vdev_id);
    w.set_bytes(b + 8, &mac8(&mac));
    w.set_u32(b + 16, peer_type);
    w.put_tlv_hdr(tag::ARRAY_STRUCT, 8);
    let m = w.begin_fixed(tag::MLO_PEER_CREATE_PARAMS, 8);
    w.set_u32(m + 4, u32::from(ml_enabled));
    w.finish()
}

/// `WMI_PEER_DELETE_CMDID` → `WMI_PEER_DELETE_RESP_EVENTID`.
#[must_use]
pub fn peer_delete(vdev_id: u32, mac: [u8; 6]) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PEER_DELETE);
    let b = w.begin_fixed(tag::PEER_DELETE_CMD, 16);
    w.set_u32(b + 4, vdev_id);
    w.set_bytes(b + 8, &mac8(&mac));
    w.finish()
}

/// `WMI_PEER_FLUSH_TIDS_CMDID`.
#[must_use]
pub fn peer_flush_tids(vdev_id: u32, mac: [u8; 6], tid_bitmap: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PEER_FLUSH_TIDS);
    let b = w.begin_fixed(tag::PEER_FLUSH_TIDS_CMD, 20);
    w.set_u32(b + 4, vdev_id);
    w.set_bytes(b + 8, &mac8(&mac));
    w.set_u32(b + 16, tid_bitmap);
    w.finish()
}

/// `WMI_PEER_REORDER_QUEUE_SETUP_CMDID` (40 bytes; `queue_no` = tid).
/// `qdesc_paddr` = REO queue descriptor (see [`crate::hal`]).
#[must_use]
pub fn peer_rx_reorder_queue_setup(vdev_id: u32, mac: [u8; 6], tid: u32, qdesc_paddr: u64, ba_window_size_valid: bool, ba_window_size: u32) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PEER_REORDER_QUEUE_SETUP);
    let b = w.begin_fixed(tag::REORDER_QUEUE_SETUP_CMD, 40);
    w.set_u32(b + 4, vdev_id);
    w.set_bytes(b + 8, &mac8(&mac));
    w.set_u32(b + 16, tid);
    w.set_u32(b + 20, qdesc_paddr as u32);
    w.set_u32(b + 24, (qdesc_paddr >> 32) as u32);
    w.set_u32(b + 28, tid);
    w.set_u32(b + 32, u32::from(ba_window_size_valid));
    w.set_u32(b + 36, ba_window_size);
    w.finish()
}

/// Booleans of `ath12k_wmi_peer_assoc_arg` that become `peer_flags`
/// (`ath12k_wmi_copy_peer_flags`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerFlags {
    /// `is_wme_set` — gates every capability flag below up to `eht`.
    pub wme: bool,
    pub qos: bool,
    pub apsd: bool,
    pub ht: bool,
    pub bw_40: bool,
    pub bw_80: bool,
    pub bw_160: bool,
    pub bw_320: bool,
    pub stbc: bool,
    pub ldpc: bool,
    pub static_mimops: bool,
    pub dynamic_mimops: bool,
    pub spatial_mux: bool,
    pub vht: bool,
    pub he: bool,
    pub twt_requester: bool,
    pub twt_responder: bool,
    pub eht: bool,
    /// Linux always sets `auth_flag`.
    pub auth: bool,
    /// RSN/WPA IE present.
    pub need_ptk_4_way: bool,
    /// WPA (v1) IE present.
    pub need_gtk_2_way: bool,
    pub safe_mode: bool,
    /// Peer has MFP (802.11w).
    pub pmf: bool,
    /// Association (not just a capability update) → AUTH is withheld
    /// while the 4-way handshake is pending.
    pub is_assoc: bool,
    pub hw_crypto_disabled: bool,
}

impl PeerFlags {
    /// (`peer_flags`, `peer_flags_ext`).
    #[must_use]
    pub fn bits(&self) -> (u32, u32) {
        use peer_flags as f;
        let mut v = 0u32;
        let mut ext = 0u32;
        if self.wme {
            for (on, bit) in [
                (self.qos, f::QOS),
                (self.apsd, f::APSD),
                (self.ht, f::HT),
                (self.bw_40, f::BW_40MHZ),
                (self.bw_80, f::BW_80MHZ),
                (self.bw_160, f::BW_160MHZ),
                (self.stbc, f::STBC),
                (self.ldpc, f::LDPC),
                (self.static_mimops, f::STATIC_MIMOPS),
                (self.dynamic_mimops, f::DYN_MIMOPS),
                (self.spatial_mux, f::SPATIAL_MUX),
                (self.vht, f::VHT),
                (self.he, f::HE),
                (self.twt_requester, f::TWT_REQ),
                (self.twt_responder, f::TWT_RESP),
            ] {
                if on {
                    v |= bit;
                }
            }
            if self.bw_320 {
                ext |= f::EXT_320MHZ;
            }
            if self.eht {
                ext |= f::EXT_EHT;
            }
        }
        if self.auth {
            v |= f::AUTH;
        }
        if self.need_ptk_4_way {
            v |= f::NEED_PTK_4_WAY;
            if !self.hw_crypto_disabled && self.is_assoc {
                v &= !f::AUTH;
            }
        }
        if self.need_gtk_2_way {
            v |= f::NEED_GTK_2_WAY;
        }
        if self.safe_mode {
            v &= !(f::NEED_PTK_4_WAY | f::NEED_GTK_2_WAY);
        }
        if self.pmf {
            v |= f::PMF;
        }
        (v, ext)
    }
}

/// `struct ath12k_wmi_ppe_threshold_params`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ppet {
    pub numss_m1: u32,
    pub ru_info: u32,
    pub ppet16_ppet8_ru3_ru0: [u32; 8],
}

/// VHT rate set in `ath12k_wmi_peer_assoc_arg` terms (`rx_*` = what the
/// peer receives). The builder swaps rx/tx like Linux, because the
/// firmware reads the peer's capability from the opposite fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VhtRates {
    pub rx_max_rate: u32,
    pub rx_mcs_set: u32,
    pub tx_max_rate: u32,
    pub tx_mcs_set: u32,
}

/// Arguments of `WMI_PEER_ASSOC_CMDID`. How Linux fills them for the AP
/// peer of a station (`ath12k_peer_assoc_h_*`):
/// * basic: `aid` = association id, `listen_interval` = hw listen
///   interval, `caps` = capability info of the assoc response, `nss` 1.
/// * rates: legacy rates in 500 kbps units, bit 7 set for CCK (1, 2, 5.5,
///   11 Mbps), from the AP's supported-rates ∩ our band rates.
/// * HT: flags `ht`, `ht_caps` = HT cap info, `max_mpdu` = `(1 <<
///   (13 + ampdu_factor)) − 1`, MPDU density, rate caps HT/CW40/SGI/STBC/DS,
///   `ht_rates` = MCS indexes (0..7 per stream), `nss`.
/// * VHT: `vht`, `vht_caps`, [`VhtRates`] from the VHT MCS map; `bw_80`.
/// * HE: `he`, `he_cap_mac`, `he_cap_phy`, `he_ops`, PPE thresholds,
///   `he_mcs` = (rx, tx) MCS-NSS maps for ≤80, 160, 80+80.
/// * `phymode` = [`phy_mode`] matching band/width/standard.
/// * QoS: `wme`/`qos` when the AP has WMM (needed for HT and up).
///
/// Left out: MLO parameters (empty arrays are sent); EHT values are passed
/// through unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerAssoc<'a> {
    pub vdev_id: u32,
    pub mac: [u8; 6],
    /// `peer_new_assoc` = !reassoc.
    pub new_assoc: bool,
    pub aid: u32,
    pub flags: PeerFlags,
    pub caps: u32,
    pub listen_interval: u32,
    pub ht_caps: u32,
    pub max_mpdu: u32,
    pub mpdu_density: u32,
    /// [`rate_caps`].
    pub rate_caps: u32,
    pub nss: u32,
    pub vht_caps: u32,
    pub phymode: u32,
    pub legacy_rates: &'a [u8],
    pub ht_rates: &'a [u8],
    pub vht: Option<VhtRates>,
    pub bw_rxnss_override: u32,
    pub he_cap_mac: [u32; 2],
    pub he_cap_mac_internal: u32,
    pub he_caps_6ghz: u32,
    pub he_ops: u32,
    pub he_cap_phy: [u32; 3],
    pub he_ppet: Ppet,
    /// (rx_mcs_set, tx_mcs_set) per bandwidth class.
    pub he_mcs: &'a [(u32, u32)],
    pub min_data_rate: u32,
    pub punct_bitmap: u32,
    pub eht_cap_mac: [u32; 2],
    pub eht_cap_phy: [u32; 3],
    pub eht_ppet: Ppet,
    pub eht_mcs: &'a [(u32, u32)],
    pub eht_disable_mcs15: bool,
}

/// `IEEE80211_EHT_OPER_MCS15_DISABLE`.
const EHT_OPER_MCS15_DISABLE: u32 = 0x08;

fn put_ppet(w: &mut TlvWriter, at: usize, p: &Ppet) {
    w.set_u32(at, p.numss_m1);
    w.set_u32(at + 4, p.ru_info);
    for (i, v) in p.ppet16_ppet8_ru3_ru0.iter().enumerate() {
        w.set_u32(at + 8 + 4 * i, *v);
    }
}

/// `WMI_PEER_ASSOC_CMDID`: fixed (248 bytes), `ARRAY_BYTE` legacy rates,
/// `ARRAY_BYTE` HT rates, `VHT_RATE_SET` (24), `ARRAY_STRUCT` HE rate sets,
/// `ARRAY_STRUCT` MLO params (empty), `ARRAY_STRUCT` EHT rate sets,
/// `ARRAY_STRUCT` MLO partner links (empty). → `WMI_PEER_ASSOC_CONF_EVENTID`.
#[must_use]
pub fn peer_assoc(a: &PeerAssoc<'_>) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::PEER_ASSOC);
    let b = w.begin_fixed(tag::PEER_ASSOC_COMPLETE_CMD, 248);
    let (mut flags, flags_ext) = a.flags.bits();
    if a.ht_rates.is_empty() {
        // "Target asserts if node is marked HT and all MCS is set to 0."
        flags &= !peer_flags::HT;
    }
    w.set_bytes(b + 4, &mac8(&a.mac));
    for (o, v) in [
        (12, a.vdev_id),
        (16, u32::from(a.new_assoc)),
        (20, a.aid),
        (24, flags),
        (28, a.caps),
        (32, a.listen_interval),
        (36, a.ht_caps),
        (40, a.max_mpdu),
        (44, a.mpdu_density),
        (48, a.rate_caps),
        (52, a.nss),
        (56, a.vht_caps),
        (60, a.phymode),
        // peer_ht_info[2] @64 unused
        (72, a.legacy_rates.len() as u32),
        (76, a.ht_rates.len() as u32),
        (80, a.bw_rxnss_override),
        // peer_ppet @84..124
        (124, a.he_cap_mac[0]),
        (128, a.he_ops),
        (132, a.he_cap_phy[0]),
        (136, a.he_cap_phy[1]),
        (140, a.he_cap_phy[2]),
        (144, a.he_mcs.len() as u32),
        (148, a.he_cap_mac[1]),
        (152, a.he_cap_mac_internal),
        (156, a.min_data_rate),
        (160, a.he_caps_6ghz),
        // sta_type 164, bss_max_idle_option 168, auth_mode 172 unused
        (176, flags_ext),
        (180, a.punct_bitmap),
        (184, a.eht_cap_mac[0]),
        (188, a.eht_cap_mac[1]),
        (192, a.eht_cap_phy[0]),
        (196, a.eht_cap_phy[1]),
        (200, a.eht_cap_phy[2]),
        (204, if a.eht_disable_mcs15 { EHT_OPER_MCS15_DISABLE } else { 0 }),
        // peer_eht_ppet @208..248
    ] {
        w.set_u32(b + o, v);
    }
    put_ppet(&mut w, b + 84, &a.he_ppet);
    put_ppet(&mut w, b + 208, &a.eht_ppet);
    w.put_array_bytes(a.legacy_rates);
    w.put_array_bytes(a.ht_rates);
    let v = w.begin_fixed(tag::VHT_RATE_SET, 24);
    if let Some(r) = a.vht {
        w.set_u32(v + 4, r.tx_max_rate);
        w.set_u32(v + 8, r.tx_mcs_set);
        w.set_u32(v + 12, r.rx_max_rate);
        w.set_u32(v + 16, r.rx_mcs_set);
    }
    w.put_tlv_hdr(tag::ARRAY_STRUCT, a.he_mcs.len() * 12);
    for (rx, tx) in a.he_mcs {
        let e = w.begin_fixed(tag::HE_RATE_SET, 12);
        w.set_u32(e + 4, *rx);
        w.set_u32(e + 8, *tx);
    }
    // MLO params (non-MLO: empty).
    w.put_tlv_hdr(tag::ARRAY_STRUCT, 0);
    w.put_tlv_hdr(tag::ARRAY_STRUCT, a.eht_mcs.len() * 12);
    for (rx, tx) in a.eht_mcs {
        let e = w.begin_fixed(tag::EHT_RATE_SET, 12);
        w.set_u32(e + 4, *rx);
        w.set_u32(e + 8, *tx);
    }
    // MLO partner links (non-MLO: empty).
    w.put_tlv_hdr(tag::ARRAY_STRUCT, 0);
    w.finish()
}

/// Arguments of `WMI_VDEV_INSTALL_KEY_CMDID`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallKey<'a> {
    pub vdev_id: u32,
    /// Peer MAC (the BSSID for both pairwise and group keys on a station).
    pub mac: [u8; 6],
    pub key_idx: u32,
    /// [`key_flags`].
    pub key_flags: u32,
    pub cipher: Cipher,
    /// Key bytes (empty to delete); TKIP: 16 key + 8 tx MIC + 8 rx MIC.
    pub key: &'a [u8],
    pub tx_mic_len: u32,
    pub rx_mic_len: u32,
    /// Receive sequence counter (Linux leaves it 0).
    pub rsc: u64,
}

impl<'a> InstallKey<'a> {
    /// Pairwise (`group = false`) or group key as `ath12k_install_key`
    /// fills it (TKIP gets 8-byte MIC lengths).
    #[must_use]
    pub fn new(vdev_id: u32, mac: [u8; 6], key_idx: u32, group: bool, cipher: Cipher, key: &'a [u8]) -> Self {
        let mic = if cipher == Cipher::Tkip { 8 } else { 0 };
        InstallKey {
            vdev_id,
            mac,
            key_idx,
            key_flags: if group { key_flags::GROUP } else { key_flags::PAIRWISE },
            cipher,
            key,
            tx_mic_len: mic,
            rx_mic_len: mic,
            rsc: 0,
        }
    }
}

/// `WMI_VDEV_INSTALL_KEY_CMDID`: fixed (104 bytes) + `ARRAY_BYTE` key
/// (padded to 4). → `WMI_VDEV_INSTALL_KEY_COMPLETE_EVENTID`.
#[must_use]
pub fn vdev_install_key(a: &InstallKey<'_>) -> Vec<u8> {
    let mut w = TlvWriter::new(cmd::VDEV_INSTALL_KEY);
    let b = w.begin_fixed(tag::VDEV_INSTALL_KEY_CMD, 104);
    w.set_u32(b + 4, a.vdev_id);
    w.set_bytes(b + 8, &mac8(&a.mac));
    w.set_u32(b + 16, a.key_idx);
    w.set_u32(b + 20, a.key_flags);
    w.set_u32(b + 24, a.cipher.value());
    w.set_u64(b + 28, a.rsc);
    // key_global_rsc_counter 36, key_tsc_counter 44, wpi 52..84
    w.set_u32(b + 84, a.key.len() as u32);
    w.set_u32(b + 88, a.tx_mic_len);
    w.set_u32(b + 92, a.rx_mic_len);
    // is_group_key_id_valid 96, group_key_id 100
    w.put_array_bytes(a.key);
    w.finish()
}

/// `WMI_MGMT_TX_SEND_CMDID` (`ath12k_wmi_mgmt_send`): the firmware DMAs
/// the whole frame from `paddr`; the first ≤ 64 bytes are also copied
/// inline. `desc_id` comes back in `WMI_MGMT_TX_COMPLETION_EVENTID`;
/// `chanfreq` is 0 except for off-channel (remain-on-channel) frames.
/// The kernel keeps the DMA buffer alive until the completion.
#[must_use]
pub fn mgmt_tx_send(vdev_id: u32, desc_id: u32, chanfreq: u32, paddr: u64, frame: &[u8]) -> Vec<u8> {
    let buf_len = frame.len().min(MGMT_SEND_DOWNLD_LEN);
    let mut w = TlvWriter::new(cmd::MGMT_TX_SEND);
    let b = w.begin_fixed(tag::MGMT_TX_SEND_CMD, 36);
    w.set_u32(b + 4, vdev_id);
    w.set_u32(b + 8, desc_id);
    w.set_u32(b + 12, chanfreq);
    w.set_u32(b + 16, paddr as u32);
    w.set_u32(b + 20, (paddr >> 32) as u32);
    w.set_u32(b + 24, frame.len() as u32);
    w.set_u32(b + 28, buf_len as u32);
    // tx_params_valid @32 = 0
    w.put_array_bytes(&frame[..buf_len]);
    w.finish()
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Little-endian bytes of a word list.
    fn words(ws: &[u32]) -> Vec<u8> {
        let mut v = Vec::new();
        for w in ws {
            v.extend_from_slice(&w.to_le_bytes());
        }
        v
    }

    /// An event: command header + TLV bytes.
    fn ev(id: u32, tlv_bytes: &[u8]) -> Vec<u8> {
        let mut v = words(&[id]);
        v.extend_from_slice(tlv_bytes);
        v
    }

    /// Parses an owned test buffer (leaked so the event may borrow it).
    fn parse_owned(buf: Vec<u8>) -> Result<Event<'static>, Error> {
        parse_event(Vec::leak(buf))
    }

    fn tlv(tag: u16, value: &[u8]) -> Vec<u8> {
        let mut v = words(&[tlv_hdr(tag, value.len())]);
        v.extend_from_slice(value);
        v
    }

    const STA: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
    const AP: [u8; 6] = [0xa0, 0xb1, 0xc2, 0xd3, 0xe4, 0xf5];
    // MAC as two LE words (6 bytes + 2 pad): 02 11 22 33 | 44 55 00 00.
    const STA_W: [u32; 2] = [0x3322_1102, 0x0000_5544];
    const AP_W: [u32; 2] = [0xd3c2_b1a0, 0x0000_f5e4];

    #[test]
    fn header_bit_layout() {
        // WMI_TLV_TAG = 31:16, WMI_TLV_LEN = 15:0.
        assert_eq!(tlv_hdr(0x56, 44), 0x0056_002c);
        // WMI_CMD_HDR_CMD_ID = 23:0.
        assert_eq!(cmd_hdr(0x1234_5001), 0x0034_5001);
        let (id, rest) = split_event(&[0x01, 0x50, 0x00, 0xff, 9]).unwrap();
        assert_eq!(id, 0x5001);
        assert_eq!(rest, &[9]);
        assert_eq!(split_event(&[1, 2]), Err(Error::Truncated));
    }

    #[test]
    fn vdev_create_bytes() {
        let m = vdev_create(&VdevCreate::sta(0, STA, 2));
        let mut want = vec![
            0x5001,      // WMI_VDEV_CREATE_CMDID
            0x0056_002c, // TAG_VDEV_CREATE_CMD (0x56), len 48 − 4
            0,           // vdev_id @4
            2,           // vdev_type STA @8
            0,           // subtype NONE @12
        ];
        want.extend_from_slice(&STA_W); // vdev_macaddr @16 (6 + 2 pad)
        want.extend_from_slice(&[
            2,           // num_cfg_txrx_streams @24
            0,           // pdev_id @28
            1,           // mbssid_flags NON_MBSSID_AP @32
            0,           // mbssid_tx_vdev_id @36
            1,           // vdev_stats_id_valid @40
            0,           // vdev_stats_id @44
            0x0012_0020, // ARRAY_STRUCT, 2 × 16
            0x019b_000c, // TAG_VDEV_TXRX_STREAMS, len 16 − 4
            0,           // band 2G
            2,           // tx streams
            2,           // rx streams
            0x019b_000c, //
            1,           // band 5G
            2,
            2,
        ]);
        assert_eq!(m, words(&want));
        assert_eq!(m.len(), 4 + 48 + 4 + 32);
    }

    #[test]
    fn peer_create_bytes() {
        // PEER_CREATE_CMD (0x61) len 20 − 4, vdev 0.
        let mut want = vec![0x6001, 0x0061_0010, 0];
        want.extend_from_slice(&AP_W); // peer_macaddr @8
        want.extend_from_slice(&[
            0,           // peer_type @16
            0x0012_0008, // ARRAY_STRUCT len 8
            0x03d5_0004, // MLO_PEER_CREATE_PARAMS len 8 − 4
            0,           // flags
        ]);
        assert_eq!(peer_create(0, AP, PEER_TYPE_DEFAULT, false), words(&want));
    }

    #[test]
    fn start_scan_header_and_tlv_order() {
        let chans = [2412u32, 2437, 5180];
        let ssids: [&[u8]; 1] = [b"home"];
        let ie = [0xdd, 0x01, 0x02, 0x03, 0x04];
        let m = start_scan(&StartScan::new(0, &chans, &ssids, &ie));
        assert_eq!(le32(&m, 0), Some(0x3001));
        // TAG_START_SCAN_CMD (0x4d) len 160 − 4.
        assert_eq!(le32(&m, 4), Some(0x004d_009c));
        let f = 4; // fixed struct base
        assert_eq!(le32(&m, f + 4), Some(0xA000)); // scan_id
        assert_eq!(le32(&m, f + 8), Some(1)); // scan_req_id
        assert_eq!(le32(&m, f + 16), Some(0)); // priority not copied
        assert_eq!(le32(&m, f + 20), Some(0x1f)); // notify events
        assert_eq!(le32(&m, f + 24), Some(50)); // dwell active
        assert_eq!(le32(&m, f + 28), Some(150)); // dwell passive
        assert_eq!(le32(&m, f + 52), Some(20_000)); // max scan time
        assert_eq!(le32(&m, f + 60), Some(scan::CHAN_STAT_EVENT)); // active
        assert_eq!(le32(&m, f + 68), Some(3)); // num_chan
        assert_eq!(le32(&m, f + 72), Some(1)); // num_bssid
        assert_eq!(le32(&m, f + 76), Some(1)); // num_ssids
        assert_eq!(le32(&m, f + 80), Some(5)); // ie_len (unpadded)
        assert_eq!(le32(&m, f + 148), Some(70)); // dwell active 6g
        // TLVs after the fixed struct, in Linux order.
        let t = parse_tlvs(&m[4..]).unwrap();
        let tags: Vec<(u16, usize)> = t.iter().map(|x| (x.tag, x.value.len())).collect();
        assert_eq!(
            tags,
            vec![
                (tag::START_SCAN_CMD, 156),
                (tag::ARRAY_UINT32, 12),
                (tag::ARRAY_FIXED_STRUCT, 36),
                (tag::ARRAY_FIXED_STRUCT, 8),
                (tag::ARRAY_BYTE, 8),
            ]
        );
        assert_eq!(t[1].u32s().collect::<Vec<_>>(), chans);
        assert_eq!(t[2].u32(0), 4);
        assert_eq!(&t[2].value[4..8], b"home");
        assert_eq!(&t[3].value[..8], &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0]);
        assert_eq!(t[4].value, &[0xdd, 1, 2, 3, 4, 0, 0, 0]);
        assert_eq!(m.len(), 4 + 160 + 16 + 40 + 12 + 12);
        // No SSIDs → passive.
        let p = start_scan(&StartScan::new(0, &chans, &[], &[]));
        assert_eq!(le32(&p, 4 + 60), Some(scan::CHAN_STAT_EVENT | scan::FLAG_PASSIVE));
    }

    #[test]
    fn install_key_ccmp_bytes() {
        let key: Vec<u8> = (0u8..16).collect();
        let m = vdev_install_key(&InstallKey::new(0, AP, 0, false, Cipher::AesCcm, &key));
        // INSTALL_KEY_CMD (0x60) len 104 − 4, vdev 0.
        let mut want = vec![0x5009, 0x0060_0064, 0];
        want.extend_from_slice(&AP_W); // peer mac @8
        want.extend_from_slice(&[0, 0, 4]); // key_idx @16, PAIRWISE @20, AES_CCM @24
        want.extend_from_slice(&[0; 14]); // rsc, global rsc, tsc, wpi rsc/tsc @28..84
        want.extend_from_slice(&[16, 0, 0, 0, 0]); // key_len @84, mics, group id
        want.push(0x0011_0010); // ARRAY_BYTE len 16
        want.extend_from_slice(&[0x0302_0100, 0x0706_0504, 0x0b0a_0908, 0x0f0e_0d0c]);
        assert_eq!(m, words(&want));
        assert_eq!(m.len(), 128);
        // TKIP gets 8-byte MICs and an odd key length is padded.
        let t = vdev_install_key(&InstallKey::new(1, AP, 1, true, Cipher::Tkip, &[1, 2, 3]));
        assert_eq!(le32(&t, 4 + 20), Some(key_flags::GROUP));
        assert_eq!(le32(&t, 4 + 24), Some(2));
        assert_eq!(le32(&t, 4 + 88), Some(8));
        assert_eq!(le32(&t, 4 + 104), Some(0x0011_0004));
        assert_eq!(t.len(), 4 + 104 + 4 + 4);
    }

    #[test]
    fn ready_event() {
        // wmi_ready_event (tag 0x23): abi[6], mac (8), status,
        // num_dscp_table, num_extra_mac_addr, num_total_peers,
        // num_extra_peers, max_ast_index, pktlog checksum = 60 bytes.
        let mut v = words(&[1, 2, 3, 4, 5, 6]);
        v.extend_from_slice(&words(&STA_W));
        v.extend_from_slice(&words(&[0, 0, 1, 32, 0, 0x100, 0xabcd]));
        let mut b = tlv(tag::READY_EVENT, &v);
        b.extend_from_slice(&tlv(tag::ARRAY_FIXED_STRUCT, &mac8(&AP)));
        let Event::Ready(r) = parse_owned(ev(event::READY, &b)).unwrap() else { panic!() };
        assert_eq!(r.fw_abi_vers, [1, 2, 3, 4, 5, 6]);
        assert_eq!(r.mac_addr, STA);
        assert_eq!(r.status, 0);
        assert_eq!(r.num_extra_mac_addr, 1);
        assert_eq!(r.num_total_peers, 32);
        assert_eq!(r.pktlog_defs_checksum, 0xabcd);
        assert_eq!(r.extra_mac_addrs, vec![AP]);
        // Shorter than the 52-byte minimum.
        let short = ev(event::READY, &tlv(tag::READY_EVENT, &[0; 48]));
        assert_eq!(parse_event(&short), Err(Error::TooShort { tag: tag::READY_EVENT, len: 48, min: 52 }));
    }

    fn service_ready_fixed() -> Vec<u8> {
        let mut f = vec![0u32; 32];
        f[0] = 0x0102_0304; // fw_build_vers
        f[9] = 2; // num_rf_chains @36
        f[18] = 2; // num_mem_reqs @72
        f[19] = 64; // max_num_scan_channels @76
        f[29] = 0x0303_0303; // txrx_chainmask @116
        words(&f)
    }

    #[test]
    fn service_ready_two_mem_reqs() {
        let mut b = tlv(tag::SERVICE_READY_EVENT, &service_ready_fixed());
        // Legacy bitmap: 32 words, 4 services each. Service 1
        // (SCAN_OFFLOAD) → word 0 bit 1; service 0x76 (11D offload) → word
        // 29 bit 2.
        let mut bm = vec![0u32; 32];
        bm[0] = 1 << 1;
        bm[29] = 1 << 2;
        b.extend_from_slice(&tlv(tag::ARRAY_UINT32, &words(&bm)));
        b.extend_from_slice(&tlv(tag::HAL_REG_CAPABILITIES, &[0; 36]));
        // ARRAY_STRUCT of two WLAN_HOST_MEM_REQ TLVs (req_id, unit_size,
        // num_unit_info, num_units).
        let mut arr = tlv(tag::WLAN_HOST_MEM_REQ, &words(&[1, 0x1000, 0, 4]));
        arr.extend_from_slice(&tlv(tag::WLAN_HOST_MEM_REQ, &words(&[7, 0x200, 2, 8])));
        b.extend_from_slice(&tlv(tag::ARRAY_STRUCT, &arr));
        let Event::ServiceReady(s) = parse_owned(ev(event::SERVICE_READY, &b)).unwrap() else { panic!() };
        assert_eq!(s.fw_build_vers, 0x0102_0304);
        assert_eq!(s.num_rf_chains, 2);
        assert_eq!(s.num_mem_reqs, 2);
        assert_eq!(s.max_num_scan_channels, 64);
        assert_eq!(s.txrx_chainmask, 0x0303_0303);
        assert_eq!(
            s.mem_reqs,
            vec![
                MemReq { req_id: 1, unit_size: 0x1000, num_unit_info: 0, num_units: 4 },
                MemReq { req_id: 7, unit_size: 0x200, num_unit_info: 2, num_units: 8 },
            ]
        );
        assert!(s.services.has(service::SCAN_OFFLOAD));
        assert!(s.services.has(service::OFFLOAD_11D));
        assert!(!s.services.has(service::BEACON_OFFLOAD));
        // Bitmap shorter than 32 words is rejected like Linux.
        let mut b2 = tlv(tag::SERVICE_READY_EVENT, &service_ready_fixed());
        b2.extend_from_slice(&tlv(tag::ARRAY_UINT32, &[0; 8]));
        assert!(matches!(parse_owned(ev(event::SERVICE_READY, &b2)), Err(Error::TooShort { .. })));
    }

    #[test]
    fn service_available_ext_bits() {
        // wmi_service_available_event: segment offset, bitmap[4].
        // EXT2_MSG = 220: 220 − 128 = 92 → bitmap[2] bit 28.
        let mut b = tlv(tag::SERVICE_AVAILABLE_EVENT, &words(&[0, 0, 0, 1 << 28, 0]));
        // REG_CC_EXT_EVENT_SUPPORT = 0x119 = 281 → ext2 word 0 bit 25.
        b.extend_from_slice(&tlv(tag::ARRAY_UINT32, &words(&[1 << 25])));
        let Event::ServiceAvailable(s) = parse_owned(ev(event::SERVICE_AVAILABLE, &b)).unwrap() else { panic!() };
        assert!(s.services.has(service::EXT2_MSG));
        assert!(s.services.has(service::REG_CC_EXT_EVENT_SUPPORT));
        assert!(!s.services.has(service::PEER_METADATA_V1A_V1B_SUPPORT));
        let mut m = ServiceMap::default();
        m.merge(&s.services);
        assert!(m.has(service::EXT2_MSG));
    }

    #[test]
    fn mgmt_rx_beacon() {
        // 40-byte beacon: FC 0x0080, dur 0, DA bcast, SA/BSSID = AP, seq,
        // timestamp 8, interval 100, cap 0x0411, SSID IE "ab".
        let mut frame = vec![0x80, 0x00, 0x00, 0x00];
        frame.extend_from_slice(&BROADCAST);
        frame.extend_from_slice(&AP);
        frame.extend_from_slice(&AP);
        frame.extend_from_slice(&[0x10, 0x00]);
        frame.extend_from_slice(&[0; 8]);
        frame.extend_from_slice(&[100, 0, 0x11, 0x04]);
        frame.extend_from_slice(&[0, 2, b'a', b'b']);
        assert_eq!(frame.len(), 40);
        // ath12k_wmi_mgmt_rx_params (68 bytes): channel 6, snr 40, rate
        // 1000 kbps, phy mode 11G, buf_len 40, status 0, rssi_ctl[4],
        // flags, rssi −55, tsf_delta, tsf l/u, pdev 1, chan_freq 2437.
        let hdr = words(&[6, 40, 1000, 1, 40, 0, 0, 0, 0, 0, 0, (-55i32) as u32, 0, 0, 0, 1, 2437]);
        assert_eq!(hdr.len(), 68);
        let mut b = tlv(tag::MGMT_RX_HDR, &hdr);
        b.extend_from_slice(&tlv(tag::ARRAY_BYTE, &frame));
        let buf = ev(event::MGMT_RX, &b);
        let Event::MgmtRx(r) = parse_event(&buf).unwrap() else { panic!() };
        assert_eq!(r.channel, 6);
        assert_eq!(r.chan_freq, 2437);
        assert_eq!(r.freq_mhz(), 2437);
        assert_eq!(r.snr, 40);
        assert_eq!(r.signal_dbm(), -55);
        assert_eq!(r.rssi, -55);
        assert_eq!(r.phy_mode, phy_mode::MODE_11G);
        assert_eq!(r.pdev_id, 1);
        assert_eq!(r.frame, &frame[..]);
        assert_eq!(&r.frame[16..22], &AP);
        // buf_len larger than the byte array → error, no panic.
        let mut bad_hdr = hdr.clone();
        bad_hdr[16] = 200;
        let mut b2 = tlv(tag::MGMT_RX_HDR, &bad_hdr);
        b2.extend_from_slice(&tlv(tag::ARRAY_BYTE, &frame));
        assert!(parse_owned(ev(event::MGMT_RX, &b2)).is_err());
    }

    #[test]
    fn scan_completed_event() {
        // wmi_scan_event: type COMPLETED, reason COMPLETED, freq, req id 1,
        // scan id 0xA000, vdev 0, tsf.
        let b = tlv(tag::SCAN_EVENT, &words(&[2, 0, 5180, 1, 0xA000, 0, 0x1234]));
        let e = parse_owned(ev(event::SCAN, &b)).unwrap();
        assert_eq!(
            e,
            Event::Scan(ScanEvent {
                event_type: scan::EVENT_COMPLETED,
                reason: scan::REASON_COMPLETED,
                channel_freq: 5180,
                scan_req_id: 1,
                scan_id: SCAN_ID,
                vdev_id: 0,
                tsf_timestamp: 0x1234,
            })
        );
        assert_eq!(parse_owned(ev(event::SCAN, &[])), Err(Error::Missing { tag: tag::SCAN_EVENT }));
    }

    #[test]
    fn init_wcn7850_layout() {
        let cfg = ResourceConfig::wcn7850(2, peer_metadata::V1A, true, false);
        let m = init(&cfg, &[], None);
        // hdr 4 + wmi_init_cmd 32 + resource config 292 + empty array 4.
        assert_eq!(m.len(), 4 + 32 + 292 + 4);
        assert_eq!(le32(&m, 0), Some(cmd::INIT));
        assert_eq!(le32(&m, 4), Some(0x004a_001c)); // INIT_CMD len 28
        assert_eq!(le32(&m, 32), Some(0)); // num_host_mem_chunks
        let rc = 36;
        assert_eq!(le32(&m, rc), Some(0x004b_0120)); // RESOURCE_CONFIG len 288
        assert_eq!(le32(&m, rc + 4), Some(4)); // num_vdevs
        assert_eq!(le32(&m, rc + 8), Some(16)); // num_peers
        assert_eq!(le32(&m, rc + 24), Some(32)); // num_tids
        assert_eq!(le32(&m, rc + 32), Some(3)); // tx chain mask
        assert_eq!(le32(&m, rc + 52), Some(40)); // rx_timeout_pri[3]
        assert_eq!(le32(&m, rc + 56), Some(1)); // native wifi decap
        assert_eq!(le32(&m, rc + 116), Some(0x400)); // num_msdu_desc
        assert_eq!(le32(&m, rc + 120), Some(0xa)); // max_frag_entries
        assert_eq!(le32(&m, rc + 140), Some(0x16)); // num_wow_filters
        assert_eq!(le32(&m, rc + 176), Some(0x0004_0020)); // flag1
        assert_eq!(le32(&m, rc + 216), Some(1)); // use_pdev_id
        assert_eq!(le32(&m, rc + 228), Some(1)); // peer_map_unmap_version
        // flags2: V1A (2) << 4 | bit 9 | bit 18.
        assert_eq!(le32(&m, rc + 272), Some(0x0004_0220));
        assert_eq!(le32(&m, rc + 276), Some(0x10)); // REG_CC_EXT host flag
        assert_eq!(le32(&m, rc + 292), Some(0x0012_0000)); // empty chunk array
        // With chunks and a hw mode (other chips).
        let ch = [HostMemChunk { req_id: 3, paddr: 0x1_2345_6000, len: 0x8000 }];
        let bt = [BandToMac { pdev_id: 1, start_freq: 2400, end_freq: 7125 }];
        let m2 = init(&cfg, &ch, Some((hw_mode::DBS, &bt)));
        let a = 4 + 32 + 292;
        assert_eq!(le32(&m2, a), Some(0x0012_0010));
        assert_eq!(le32(&m2, a + 4), Some(0x004c_0010)); // len 16 quirk
        assert_eq!(le32(&m2, a + 12), Some(0x2345_6000));
        assert_eq!(le32(&m2, a + 20), Some(0x0203_000c)); // SET_HW_MODE
        assert_eq!(le32(&m2, a + 28), Some(hw_mode::DBS));
        assert_eq!(le32(&m2, a + 36), Some(0x0012_0010));
        assert_eq!(le32(&m2, a + 40), Some(0x024b_000c));
        assert_eq!(m2.len(), a + 4 + 16 + 16 + 4 + 16 + 31 * 16);
    }

    #[test]
    fn scan_chan_list_quirk_and_split() {
        let c = [
            ScanChannel::linux(2412, 20, 20, 0, false, false, false),
            ScanChannel::linux(5260, 23, 23, 3, false, true, false),
        ];
        let m = scan_chan_list(0, &c, false);
        assert_eq!(m.len(), 4 + 16 + 4 + 2 * 28);
        assert_eq!(le32(&m, 4), Some(0x004f_000c));
        assert_eq!(le32(&m, 8), Some(2)); // num_scan_chans
        assert_eq!(le32(&m, 20), Some(0x0012_0034)); // 2·28 − 4
        let ch0 = 24;
        assert_eq!(le32(&m, ch0), Some(0x0050_0018));
        assert_eq!(le32(&m, ch0 + 4), Some(2412));
        assert_eq!(le32(&m, ch0 + 16), Some(chan_info::ALLOW_HE | phy_mode::MODE_11G));
        assert_eq!(le32(&m, ch0 + 20), Some((40 << 8) | (40 << 16)));
        assert_eq!(le32(&m, ch0 + 24), Some(40 << 8));
        let ch1 = ch0 + 28;
        assert_eq!(le32(&m, ch1 + 16), Some(chan_info::PASSIVE | chan_info::ALLOW_HE | chan_info::DFS));
        assert_eq!(le32(&m, ch1 + 24), Some(6 | (46 << 8)));
        let many: Vec<ScanChannel> = (0..70).map(|i| ScanChannel::linux(5000 + 5 * i, 20, 20, 0, false, false, false)).collect();
        let parts = scan_chan_list_split(0, &many, 2048);
        assert_eq!(parts.len(), 2);
        assert_eq!(le32(&parts[0], 8), Some(58));
        assert_eq!(le32(&parts[1], 8), Some(12));
        assert_eq!(le32(&parts[1], 12), Some(1)); // append flag
    }

    #[test]
    fn mgmt_tx_inline_copy() {
        let frame: Vec<u8> = (0..100u8).collect();
        let m = mgmt_tx_send(0, 7, 0, 0x0000_0001_8000_0040, &frame);
        assert_eq!(le32(&m, 4), Some(0x01a6_0020)); // MGMT_TX_SEND_CMD len 32
        assert_eq!(le32(&m, 4 + 8), Some(7)); // desc_id
        assert_eq!(le32(&m, 4 + 16), Some(0x8000_0040)); // paddr_lo
        assert_eq!(le32(&m, 4 + 20), Some(1)); // paddr_hi
        assert_eq!(le32(&m, 4 + 24), Some(100)); // frame_len
        assert_eq!(le32(&m, 4 + 28), Some(64)); // buf_len
        assert_eq!(le32(&m, 40), Some(0x0011_0040)); // ARRAY_BYTE 64
        assert_eq!(&m[44..108], &frame[..64]);
        assert_eq!(m.len(), 108);
        // Short frame (30 bytes) → padded to 32.
        let s = mgmt_tx_send(0, 1, 0, 0, &frame[..30]);
        assert_eq!(le32(&s, 40), Some(0x0011_0020));
        assert_eq!(s.len(), 44 + 32);
    }

    #[test]
    fn vdev_start_layout() {
        let ch = Channel { freq: 5180, band_center_freq1: 5210, mode: phy_mode::MODE_11AX_HE80, max_power: 23, max_reg_power: 23, ..Channel::default() };
        let m = vdev_start(&VdevStart::sta(0, ch, 100, 1, 2));
        assert_eq!(m.len(), 4 + 116 + 28 + 4);
        assert_eq!(le32(&m, 4), Some(0x0058_0070));
        assert_eq!(le32(&m, 4 + 12), Some(100)); // beacon interval
        assert_eq!(le32(&m, 4 + 20), Some(vdev_start_flags::LDPC_RX_ENABLED));
        assert_eq!(le32(&m, 4 + 112), Some(u32::MAX)); // punct bitmap
        let c = 4 + 116;
        assert_eq!(le32(&m, c), Some(0x0050_0018));
        assert_eq!(le32(&m, c + 8), Some(5210));
        assert_eq!(le32(&m, c + 12), Some(0));
        assert_eq!(le32(&m, c + 16), Some(phy_mode::MODE_11AX_HE80));
        assert_eq!(le32(&m, c + 20), Some((23 << 8) | (23 << 16)));
        assert_eq!(le32(&m, c + 28), Some(0x0012_0000));
        // HE160: centre 5250, primary 5180 below → seg0 5210, seg1 5250.
        let ch160 = Channel { freq: 5180, band_center_freq1: 5250, mode: phy_mode::MODE_11AX_HE160, ..Channel::default() };
        let m = vdev_start(&VdevStart::sta(0, ch160, 100, 1, 2));
        assert_eq!(le32(&m, c + 8), Some(5210));
        assert_eq!(le32(&m, c + 12), Some(5250));
    }

    #[test]
    fn peer_assoc_layout() {
        let legacy = [0x0c, 0x12, 0x18, 0x24, 0x30];
        let ht = [0u8, 1, 2, 3, 4, 5, 6, 7];
        let he = [(0xfffa, 0xfffa)];
        let a = PeerAssoc {
            vdev_id: 0,
            mac: AP,
            new_assoc: true,
            aid: 3,
            flags: PeerFlags {
                wme: true,
                qos: true,
                ht: true,
                vht: true,
                he: true,
                bw_40: true,
                bw_80: true,
                auth: true,
                need_ptk_4_way: true,
                is_assoc: true,
                pmf: true,
                ..PeerFlags::default()
            },
            listen_interval: 1,
            nss: 2,
            phymode: phy_mode::MODE_11AX_HE80,
            legacy_rates: &legacy,
            ht_rates: &ht,
            vht: Some(VhtRates { rx_max_rate: 1, rx_mcs_set: 2, tx_max_rate: 3, tx_mcs_set: 4 }),
            he_mcs: &he,
            ..PeerAssoc::default()
        };
        let m = peer_assoc(&a);
        // 4 + 248 + (4+8) + (4+8) + 24 + (4+12) + 4 + 4 + 4.
        assert_eq!(m.len(), 4 + 248 + 12 + 12 + 24 + 16 + 12);
        assert_eq!(le32(&m, 4), Some(0x0065_00f4));
        let flags = le32(&m, 4 + 24).unwrap();
        // AUTH withheld for the 4-way handshake.
        assert_eq!(flags & peer_flags::AUTH, 0);
        assert_ne!(flags & peer_flags::NEED_PTK_4_WAY, 0);
        assert_ne!(flags & peer_flags::PMF, 0);
        assert_ne!(flags & peer_flags::HE, 0);
        assert_eq!(le32(&m, 4 + 72), Some(5)); // num legacy rates
        assert_eq!(le32(&m, 4 + 76), Some(8)); // num ht rates
        assert_eq!(le32(&m, 4 + 144), Some(1)); // he mcs count
        let t = parse_tlvs(&m[4..]).unwrap();
        let tags: Vec<u16> = t.iter().map(|x| x.tag).collect();
        assert_eq!(
            tags,
            vec![
                tag::PEER_ASSOC_COMPLETE_CMD,
                tag::ARRAY_BYTE,
                tag::ARRAY_BYTE,
                tag::VHT_RATE_SET,
                tag::ARRAY_STRUCT,
                tag::ARRAY_STRUCT,
                tag::ARRAY_STRUCT,
                tag::ARRAY_STRUCT,
            ]
        );
        assert_eq!(t[1].value, &[0x0c, 0x12, 0x18, 0x24, 0x30, 0, 0, 0]);
        // VHT swap: wire rx = arg tx.
        assert_eq!((t[3].u32(0), t[3].u32(4), t[3].u32(8), t[3].u32(12)), (3, 4, 1, 2));
        let he_m: Vec<Tlv<'_>> = t[4].members().collect::<Result<_, _>>().unwrap();
        assert_eq!(he_m[0].tag, tag::HE_RATE_SET);
        assert_eq!(he_m[0].u32(0), 0xfffa);
        // No HT rates → HT flag cleared.
        let m2 = peer_assoc(&PeerAssoc { ht_rates: &[], ..a });
        assert_eq!(le32(&m2, 4 + 24).unwrap() & peer_flags::HT, 0);
    }

    #[test]
    fn small_commands() {
        assert_eq!(pdev_set_param(0, pdev_param::PMF_QOS, 1), words(&[0x4003, 0x0052_000c, 0, 0x22, 1]));
        assert_eq!(vdev_set_param(1, vdev_param::NSS, 2), words(&[0x5008, 0x005f_000c, 1, 0x22, 2]));
        let mut want = vec![0x6004, 0x0064_0014, 0];
        want.extend_from_slice(&AP_W);
        want.extend_from_slice(&[peer_param::AUTHORIZE, 1]);
        assert_eq!(peer_set_param(0, AP, peer_param::AUTHORIZE, 1), words(&want));
        assert_eq!(sta_powersave_mode(0, false), words(&[0x9001, 0x006c_0008, 0, 0]));
        assert_eq!(set_current_country(0, *b"US"), words(&[0x3a001, 0x025f_0008, 0, 0x0000_5355]));
        assert_eq!(pdev_set_hw_mode(0, hw_mode::DBS), words(&[0x401e, 0x0203_000c, 0, 1, 0]));
        assert_eq!(vdev_down(2), words(&[0x5007, 0x005e_0004, 2]));
        assert_eq!(stop_scan(0, SCAN_ID, scan::STOP_ONE, 0, 0), words(&[0x3002, 0x004e_0014, 0, 0xA000, 0, 0, 0]));
        let mut up = vec![0x5005, 0x005c_0020, 0, 3];
        up.extend_from_slice(&AP_W);
        up.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(vdev_up(0, 3, AP, None), words(&up));
        assert_eq!(start_11d_scan(0, SCAN_11D_INTERVAL_MS, 0), words(&[0x3a002, 0x0262_000c, 0, 600_000, 0]));
        let r = peer_rx_reorder_queue_setup(0, AP, 5, 0x2_0000_1000, true, 1);
        assert_eq!(le32(&r, 4), Some(0x0225_0024));
        assert_eq!(le32(&r, 4 + 20), Some(0x1000));
        assert_eq!(le32(&r, 4 + 24), Some(2));
        assert_eq!(le32(&r, 4 + 28), Some(5));
        assert_eq!(sta_vdev_setup(0, 2, txrx_mode::NATIVE_WIFI, txrx_mode::NATIVE_WIFI).len(), 8);
        assert_eq!(pdev_start_defaults(0, 3, 3, false).len(), 7);
        assert_eq!(set_init_country(0, InitCountry::Alpha2(*b"DE")), words(&[0x3a004, 0x0287_000c, 0, 0, 0x0000_4544]));
    }

    #[test]
    fn reg_chan_list_event() {
        let mut f = vec![0u32; 78];
        f[2] = u32::from_le_bytes([b'D', b'E', 0, 0]); // alpha2 @8
        f[12] = 1; // num_2g @48
        f[13] = 2; // num_5g @52
        f[64] = 1; // num_6g_ap_lpi @256
        let fixed = words(&f);
        assert_eq!(fixed.len(), 312);
        let rule = |start: u32, end: u32, bw: u32, pwr: u32, flags: u32| {
            tlv(tag::REGULATORY_RULE_EXT_STRUCT, &words(&[start | (end << 16), bw | (pwr << 16), flags, 0]))
        };
        let mut arr = rule(2402, 2482, 40, 20, 0);
        arr.extend_from_slice(&rule(5170, 5330, 160, 23, reg_flags::NO_IR));
        // A 6 GHz rule repeated in the 5 GHz list → dropped from rules_5g.
        arr.extend_from_slice(&rule(5945, 6425, 160, 23, 0));
        arr.extend_from_slice(&rule(5945, 6425, 160, 23, reg_flags::INDOOR_ONLY));
        let mut b = tlv(tag::REG_CHAN_LIST_CC_EXT_EVENT, &fixed);
        b.extend_from_slice(&tlv(tag::ARRAY_STRUCT, &arr));
        let Event::RegChanList(r) = parse_owned(ev(event::REG_CHAN_LIST_CC_EXT, &b)).unwrap() else { panic!() };
        assert_eq!(&r.alpha2, b"DE");
        assert_eq!(r.rules_2g, vec![RegRule { start_freq: 2402, end_freq: 2482, max_bw: 40, reg_power: 20, ..RegRule::default() }]);
        assert_eq!(r.rules_5g.len(), 1);
        assert_eq!(r.rules_5g[0].flags, reg_flags::NO_IR);
        assert_eq!(r.rules_6g_ap[0].len(), 1);
        assert_eq!(r.rules_6g_ap[0][0].flags, reg_flags::INDOOR_ONLY);
        // Count larger than the array → error.
        f[13] = 9;
        let mut b2 = tlv(tag::REG_CHAN_LIST_CC_EXT_EVENT, &words(&f));
        b2.extend_from_slice(&tlv(tag::ARRAY_STRUCT, &arr));
        assert!(parse_owned(ev(event::REG_CHAN_LIST_CC_EXT, &b2)).is_err());
    }

    #[test]
    fn service_ready_ext_caps() {
        let mut b = tlv(tag::SERVICE_READY_EXT_EVENT, &[0; 76]);
        b.extend_from_slice(&tlv(tag::SOC_MAC_PHY_HW_MODE_CAPS, &words(&[2, 0])));
        let mut hm = tlv(tag::HW_MODE_CAPABILITIES, &words(&[hw_mode::SINGLE, 1, 0]));
        hm.extend_from_slice(&tlv(tag::HW_MODE_CAPABILITIES, &words(&[hw_mode::DBS, 3, 1])));
        b.extend_from_slice(&tlv(tag::ARRAY_STRUCT, &hm));
        let mut mp = vec![0u32; 59]; // 236 bytes
        mp[0] = hw_mode::DBS;
        mp[1] = 0x0002_0001; // pdev 1, hw link 2
        mp[4] = band_cap::GHZ_2 | band_cap::GHZ_5;
        mp[20] = 3; // tx_chain_mask_5g @80
        b.extend_from_slice(&tlv(tag::ARRAY_STRUCT, &tlv(tag::MAC_PHY_CAPABILITIES, &words(&mp))));
        b.extend_from_slice(&tlv(tag::SOC_HAL_REG_CAPABILITIES, &words(&[1])));
        let hr = words(&[0, 0x3a, 0, 0, 0, 0, 2312, 2732, 4912, 7200]);
        b.extend_from_slice(&tlv(tag::ARRAY_STRUCT, &tlv(tag::HAL_REG_CAPABILITIES_EXT, &hr)));
        let Event::ServiceReadyExt(s) = parse_owned(ev(event::SERVICE_READY_EXT, &b)).unwrap() else { panic!() };
        assert_eq!(s.num_hw_modes, 2);
        assert_eq!(s.preferred_hw_mode(), Some(hw_mode::DBS));
        assert_eq!(s.mac_phy_caps[0].pdev_id, 1);
        assert_eq!(s.mac_phy_caps[0].hw_link_id, 2);
        assert_eq!(s.mac_phy_caps[0].tx_chain_mask_5g, 3);
        assert_eq!(s.mac_phy_for_mode(hw_mode::DBS).count(), 1);
        assert_eq!(s.num_phy, 1);
        assert_eq!(s.hal_reg_caps[0].eeprom_reg_domain, 0x3a);
        assert_eq!(s.hal_reg_caps[0].high_5ghz_chan, 7200);
    }

    #[test]
    fn small_events() {
        let mut v = words(&[0]);
        v.extend_from_slice(&mac8(&AP));
        let e = parse_owned(ev(event::PEER_ASSOC_CONF, &tlv(tag::PEER_ASSOC_CONF_EVENT, &v))).unwrap();
        assert_eq!(e, Event::PeerAssocConf { vdev_id: 0, mac: AP });
        let e = parse_owned(ev(event::PEER_DELETE_RESP, &tlv(tag::PEER_DELETE_RESP_EVENT, &v))).unwrap();
        assert_eq!(e, Event::PeerDeleteResp { vdev_id: 0, mac: AP });
        let mut k = v.clone();
        k.extend_from_slice(&words(&[0, 0, 0]));
        let e = parse_owned(ev(event::VDEV_INSTALL_KEY_COMPLETE, &tlv(tag::VDEV_INSTALL_KEY_COMPLETE_EVENT, &k))).unwrap();
        assert!(matches!(e, Event::VdevInstallKeyComplete(InstallKeyComplete { status: 0, .. })));
        let sr = words(&[0, 0, 0, 0, 3, 0, 0, 2, 2, 0xffff_ffec]);
        let Event::VdevStartResp(r) = parse_owned(ev(event::VDEV_START_RESP, &tlv(tag::VDEV_START_RESPONSE_EVENT, &sr))).unwrap() else { panic!() };
        assert_eq!(r.status, vdev_start_status::SUCCESS);
        assert_eq!(r.max_allowed_tx_power, -20);
        let e = parse_owned(ev(event::ROAM, &tlv(tag::ROAM_EVENT, &words(&[0, 2, 0])))).unwrap();
        assert_eq!(e, Event::Roam(RoamEvent { vdev_id: 0, reason: roam_reason::BEACON_MISS, rssi: 0 }));
        let mut ko = mac8(&AP).to_vec();
        ko.extend_from_slice(&words(&[kickout_reason::INACTIVITY, 0]));
        let e = parse_owned(ev(event::PEER_STA_KICKOUT, &tlv(tag::PEER_STA_KICKOUT_EVENT, &ko))).unwrap();
        assert!(matches!(e, Event::PeerStaKickout(PeerStaKickout { reason: 2, .. })));
        let e = parse_owned(ev(event::MGMT_TX_COMPLETION, &tlv(tag::MGMT_TX_COMPL_EVENT, &words(&[7, 0, 1, 9, 50])))).unwrap();
        assert_eq!(e, Event::MgmtTxCompletion(MgmtTxCompletion { desc_id: 7, status: 0, pdev_id: 1, ppdu_id: 9, ack_rssi: 50 }));
        let e = parse_owned(ev(event::VDEV_STOPPED, &tlv(tag::VDEV_STOPPED_EVENT, &words(&[0])))).unwrap();
        assert_eq!(e, Event::VdevStopped { vdev_id: 0 });
        let e = parse_owned(ev(event::SERVICE_READY_EXT2, &tlv(tag::SERVICE_READY_EXT2_EVENT, &words(&[0, 0, 0, 0, 0, 0, 0, 2])))).unwrap();
        let Event::ServiceReadyExt2(x) = e else { panic!() };
        assert_eq!(x.peer_metadata_ver(), peer_metadata::V1A);
    }

    #[test]
    fn unknown_and_malformed() {
        // Unknown id: reported, never parsed.
        let e = parse_owned(ev(event::CHAN_INFO, &[1, 2, 3, 4, 5, 6, 7, 8])).unwrap();
        assert_eq!(e, Event::Unknown { id: event::CHAN_INFO, len: 8 });
        // TLV length past the end.
        let bad = ev(event::SCAN, &words(&[tlv_hdr(tag::SCAN_EVENT, 100), 0]));
        assert_eq!(parse_event(&bad), Err(Error::BadTlv { offset: 0 }));
        // Truncated TLV header.
        assert_eq!(parse_owned(ev(event::SCAN, &[1, 2])), Err(Error::BadTlv { offset: 0 }));
        // Every prefix and a garbled copy of each synthetic event: no panic.
        let mut samples = Vec::new();
        samples.push(ev(event::SCAN, &tlv(tag::SCAN_EVENT, &words(&[2, 0, 5180, 1, 0xA000, 0, 0]))));
        let mut b = tlv(tag::SERVICE_READY_EVENT, &service_ready_fixed());
        b.extend_from_slice(&tlv(tag::ARRAY_UINT32, &[0; 128]));
        b.extend_from_slice(&tlv(tag::ARRAY_STRUCT, &[7; 20]));
        samples.push(ev(event::SERVICE_READY, &b));
        samples.push(ev(event::SERVICE_READY_EXT, &tlv(tag::SERVICE_READY_EXT_EVENT, &[0xff; 80])));
        samples.push(ev(event::REG_CHAN_LIST_CC_EXT, &tlv(tag::REG_CHAN_LIST_CC_EXT_EVENT, &[0xff; 312])));
        samples.push(ev(event::SERVICE_READY_EXT2, &tlv(tag::SERVICE_READY_EXT2_EVENT, &[1; 8])));
        samples.push(ev(event::MGMT_RX, &tlv(tag::MGMT_RX_HDR, &[0xff; 68])));
        for s in &samples {
            for n in 0..=s.len() {
                let _ = parse_event(&s[..n]);
            }
            let mut garbled = s.clone();
            for i in (4..garbled.len()).step_by(3) {
                garbled[i] ^= 0x5a;
                let _ = parse_event(&garbled);
            }
        }
    }

    #[test]
    fn service_map_bits() {
        let m = ServiceMap::from_service_ready(&[0b1010, 0b0001]);
        assert!(m.has(1) && m.has(3) && m.has(4));
        assert!(!m.has(0) && !m.has(2) && !m.has(5));
        assert!(!m.has(10_000));
    }
}
