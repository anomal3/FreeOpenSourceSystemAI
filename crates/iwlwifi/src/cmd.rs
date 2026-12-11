//! Firmware commands and their answers (Linux `fw/api/*.h`, the MVM
//! op-mode). Every builder returns the payload after the command header,
//! in the layout of the version the pinned firmware lists in its
//! `CMD_VERSIONS` (22000 and AX210 images, API 77): sizes and offsets are
//! checked by the tests against Linux 6.12 (`sizeof`/`offsetof` of the C
//! structures).

use alloc::vec;
use alloc::vec::Vec;

// --- groups and opcodes -----------------------------------------------------

pub const LEGACY_GROUP: u8 = 0x0;
pub const LONG_GROUP: u8 = 0x1;
pub const SYSTEM_GROUP: u8 = 0x2;
pub const MAC_CONF_GROUP: u8 = 0x3;
pub const PHY_OPS_GROUP: u8 = 0x4;
pub const DATA_PATH_GROUP: u8 = 0x5;
pub const REGULATORY_AND_NVM_GROUP: u8 = 0xc;

// group 0/1
pub const ALIVE: u8 = 0x1;
pub const REPLY_ERROR: u8 = 0x2;
pub const INIT_COMPLETE_NOTIF: u8 = 0x4;
pub const PHY_CONTEXT_CMD: u8 = 0x8;
pub const SCAN_CFG_CMD: u8 = 0xc;
pub const SCAN_REQ_UMAC: u8 = 0xd;
pub const SCAN_ABORT_UMAC: u8 = 0xe;
pub const SCAN_COMPLETE_UMAC: u8 = 0xf;
pub const ADD_STA_KEY: u8 = 0x17;
pub const ADD_STA: u8 = 0x18;
pub const REMOVE_STA: u8 = 0x19;
pub const TX_CMD: u8 = 0x1c;
pub const TXPATH_FLUSH: u8 = 0x1e;
pub const MAC_CONTEXT_CMD: u8 = 0x28;
pub const TIME_EVENT_CMD: u8 = 0x29;
pub const BINDING_CONTEXT_CMD: u8 = 0x2b;
pub const PHY_CONFIGURATION_CMD: u8 = 0x6a;
pub const POWER_TABLE_CMD: u8 = 0x77;
pub const NVM_ACCESS_CMD: u8 = 0x88;
pub const TX_ANT_CONFIGURATION_CMD: u8 = 0x98;
pub const BT_CONFIG: u8 = 0x9b;
pub const STATISTICS_NOTIFICATION: u8 = 0x9d;
pub const MISSED_BEACONS_NOTIFICATION: u8 = 0xa2;
pub const SCAN_ITERATION_COMPLETE_UMAC: u8 = 0xb5;
pub const REPLY_RX_PHY_CMD: u8 = 0xc0;
pub const REPLY_RX_MPDU_CMD: u8 = 0xc1;
pub const BA_NOTIF: u8 = 0xc5;
pub const MCC_UPDATE_CMD: u8 = 0xc8;
pub const MCC_CHUB_UPDATE_CMD: u8 = 0xc9;
pub const DEBUG_LOG_MSG: u8 = 0xf7;
// SYSTEM_GROUP
pub const SOC_CONFIGURATION_CMD: u8 = 0x01;
pub const INIT_EXTENDED_CFG_CMD: u8 = 0x03;
// MAC_CONF_GROUP
pub const SESSION_PROTECTION_CMD: u8 = 0x05;
pub const SESSION_PROTECTION_NOTIF: u8 = 0xFB;
pub const MISSED_BEACONS_NOTIF: u8 = 0xF6;
// DATA_PATH_GROUP
pub const DQA_ENABLE_CMD: u8 = 0x00;
pub const SCD_QUEUE_CONFIG_CMD: u8 = 0x17;
pub const TLC_MNG_CONFIG_CMD: u8 = 0x0F;
pub const RX_NO_DATA_NOTIF: u8 = 0xF5;
// REGULATORY_AND_NVM_GROUP
pub const NVM_ACCESS_COMPLETE: u8 = 0x00;
pub const NVM_GET_INFO: u8 = 0x02;
pub const PNVM_INIT_COMPLETE_NTFY: u8 = 0xFE;

/// `FW_CTXT_ACTION_*`.
pub const ACTION_ADD: u32 = 1;
pub const ACTION_MODIFY: u32 = 2;
pub const ACTION_REMOVE: u32 = 3;

/// `FW_CMD_ID_AND_COLOR`.
#[must_use]
pub const fn id_and_color(id: u32, color: u32) -> u32 {
    id | (color << 8)
}

fn put16(out: &mut [u8], at: usize, v: u16) {
    out[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(out: &mut [u8], at: usize, v: u32) {
    out[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(out: &mut [u8], at: usize, v: u64) {
    out[at..at + 8].copy_from_slice(&v.to_le_bytes());
}
fn get16(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}
fn get32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

// --- alive ------------------------------------------------------------------

/// `IWL_ALIVE_STATUS_OK`.
pub const ALIVE_STATUS_OK: u16 = 0xCAFE;

/// What the alive notification says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Alive {
    pub status: u16,
    pub lmac_major: u32,
    pub lmac_minor: u32,
    pub umac_major: u32,
    pub umac_minor: u32,
    /// LMAC error table (for a crash dump).
    pub lmac_error_table: u32,
    /// UMAC error table.
    pub umac_error_table: u32,
    /// Scheduler base in device SRAM (gen1).
    pub scd_base: u32,
    /// SKU of the AX210 family (picks the PNVM block); zero before v5.
    pub sku: [u32; 3],
}

/// Parse `iwl_alive_ntf` v3–v6 by its length (as Linux `iwl_alive_fn`).
#[must_use]
pub fn parse_alive(data: &[u8]) -> Option<Alive> {
    // iwl_lmac_alive: major, minor, 4 bytes, timestamp, dbg_ptrs (8 words):
    // error table at +16, scd_base at +36.
    let lmac = |at: usize, alive: &mut Alive| -> Option<()> {
        alive.lmac_major = get32(data, at)?;
        alive.lmac_minor = get32(data, at + 4)?;
        alive.lmac_error_table = get32(data, at + 16)?;
        alive.scd_base = get32(data, at + 16 + 20)?;
        Some(())
    };
    let mut alive = Alive { status: get16(data, 0)?, ..Alive::default() };
    let umac_at = match data.len() {
        68 => {
            lmac(4, &mut alive)?;
            52
        }
        116 | 128 | 144 => {
            lmac(4, &mut alive)?;
            100
        }
        _ => return None,
    };
    alive.umac_major = get32(data, umac_at)?;
    alive.umac_minor = get32(data, umac_at + 4)?;
    alive.umac_error_table = get32(data, umac_at + 8)?;
    if data.len() >= 128 {
        alive.sku = [get32(data, 116)?, get32(data, 120)?, get32(data, 124)?];
    }
    Some(alive)
}

// --- init -------------------------------------------------------------------

/// `INIT_EXTENDED_CFG_CMD`: ask the firmware to read its NVM (`IWL_INIT_NVM`).
#[must_use]
pub fn init_extended_cfg() -> [u8; 4] {
    (1u32 << 1).to_le_bytes()
}

/// `NVM_ACCESS_COMPLETE`, `NVM_GET_INFO`, `DQA` and other one-word commands.
#[must_use]
pub fn word(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

/// `TX_ANT_CONFIGURATION_CMD`.
#[must_use]
pub fn tx_ant(valid: u32) -> [u8; 4] {
    valid.to_le_bytes()
}

/// `BT_CONFIG` (`iwl_bt_coex_cmd`): normal coexistence, no modules.
#[must_use]
pub fn bt_config() -> [u8; 8] {
    let mut out = [0u8; 8];
    put32(&mut out, 0, 1); // BT_COEX_NW
    out
}

/// `POWER_TABLE_CMD` (`iwl_device_power_cmd`): constantly awake (CAM).
#[must_use]
pub fn device_power(power_save: bool) -> [u8; 4] {
    let mut out = [0u8; 4];
    put16(&mut out, 0, u16::from(power_save));
    out
}

/// `SOC_CONFIGURATION_CMD` (`iwl_soc_configuration_cmd`).
#[must_use]
pub fn soc_config(integrated: bool, ltr_delay: u32, low_latency_xtal: bool, xtal_latency: u32) -> [u8; 8] {
    let mut flags = if integrated { 0 } else { 1 }; // DISCRETE
    if integrated {
        flags |= (ltr_delay & 3) << 2;
    }
    if low_latency_xtal {
        flags |= 1 << 1;
    }
    let mut out = [0u8; 8];
    put32(&mut out, 0, flags);
    put32(&mut out, 4, xtal_latency);
    out
}

/// LTR value the 22000/AX210 transport writes before boot: 250 µs both ways.
pub const LTR_250US: u32 = 0x8000_0000 | (2 << 26) | (250 << 16) | 0x8000 | (2 << 10) | 250;

// --- NVM_GET_INFO -------------------------------------------------------------

/// Channel flags of the NVM and of the MCC answer (`NVM_CHANNEL_*`).
pub mod chan {
    pub const VALID: u32 = 1 << 0;
    pub const IBSS: u32 = 1 << 1;
    pub const ACTIVE: u32 = 1 << 3;
    pub const RADAR: u32 = 1 << 4;
    pub const INDOOR_ONLY: u32 = 1 << 5;
    pub const MHZ40: u32 = 1 << 9;
    pub const MHZ80: u32 = 1 << 10;
    pub const MHZ160: u32 = 1 << 11;
}

/// Channel numbers in NVM order: 2.4 GHz, 5 GHz, then 6 GHz (UHB list of
/// the AX210 family; 22000 stops after 5 GHz).
pub const NVM_CHANNELS_UHB: [u8; 110] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, //
    36, 40, 44, 48, 52, 56, 60, 64, 68, 72, 76, 80, 84, 88, 92, 96, 100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140,
    144, 149, 153, 157, 161, 165, 169, 173, 177, 181, //
    1, 5, 9, 13, 17, 21, 25, 29, 33, 37, 41, 45, 49, 53, 57, 61, 65, 69, 73, 77, 81, 85, 89, 93, 97, 101, 105, 109, 113,
    117, 121, 125, 129, 133, 137, 141, 145, 149, 153, 157, 161, 165, 169, 173, 177, 181, 185, 189, 193, 197, 201, 205,
    209, 213, 217, 221, 225, 229, 233,
];
/// 2.4 GHz entries.
pub const NVM_2GHZ: usize = 14;
/// 2.4 + 5 GHz entries (`IWL_NVM_NUM_CHANNELS_EXT`).
pub const NVM_EXT: usize = 51;

/// Band of an NVM channel index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    B2,
    B5,
    B6,
}

impl Band {
    /// `PHY_BAND_*` of the firmware.
    #[must_use]
    pub const fn phy(self) -> u8 {
        match self {
            Self::B5 => 0,
            Self::B2 => 1,
            Self::B6 => 2,
        }
    }
}

/// Band and number of the channel at an NVM index.
#[must_use]
pub fn nvm_channel(index: usize) -> Option<(Band, u8)> {
    let number = *NVM_CHANNELS_UHB.get(index)?;
    let band = if index < NVM_2GHZ {
        Band::B2
    } else if index < NVM_EXT {
        Band::B5
    } else {
        Band::B6
    };
    Some((band, number))
}

/// What `NVM_GET_INFO` (`iwl_nvm_get_info_rsp`, v4) says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NvmInfo {
    pub flags: u32,
    pub nvm_version: u16,
    pub n_hw_addrs: u8,
    pub mac_sku: u32,
    pub tx_chains: u32,
    pub rx_chains: u32,
    pub lar_enabled: bool,
    /// Flags per NVM channel index.
    pub channels: Vec<u32>,
}

/// `mac_sku_flags` bits.
pub mod sku {
    pub const BAND_2_4: u32 = 1 << 0;
    pub const BAND_5_2: u32 = 1 << 1;
    pub const BAND_6: u32 = 1 << 2;
    pub const N_ENABLED: u32 = 1 << 3;
    pub const AX_ENABLED: u32 = 1 << 4;
}

/// Parse the answer to `NVM_GET_INFO` (u32 channel profile: v4; v3 had u16).
#[must_use]
pub fn parse_nvm_info(data: &[u8]) -> Option<NvmInfo> {
    let mut info = NvmInfo {
        flags: get32(data, 0)?,
        nvm_version: get16(data, 4)?,
        n_hw_addrs: *data.get(7)?,
        mac_sku: get32(data, 8)?,
        tx_chains: get32(data, 12)?,
        rx_chains: get32(data, 16)?,
        lar_enabled: get32(data, 20)? != 0,
        channels: Vec::new(),
    };
    let n = get32(data, 24)? as usize;
    let wide = data.len() >= 28 + 110 * 4;
    for i in 0..n.min(110) {
        let flags = if wide { get32(data, 28 + i * 4)? } else { u32::from(get16(data, 28 + i * 2)?) };
        info.channels.push(flags);
    }
    Some(info)
}

// --- MCC (regulatory domain) ------------------------------------------------------

/// `MCC_UPDATE_CMD` (`iwl_mcc_update_cmd`, 28 bytes).
#[must_use]
pub fn mcc_update(alpha2: [u8; 2], source: u8) -> [u8; 28] {
    let mut out = [0u8; 28];
    put16(&mut out, 0, (u16::from(alpha2[0]) << 8) | u16::from(alpha2[1]));
    out[2] = source;
    out
}

/// `MCC_SOURCE_*` we use.
pub const MCC_SOURCE_OLD_FW: u8 = 0;
pub const MCC_SOURCE_WIFI: u8 = 5;

/// What the firmware answers to `MCC_UPDATE_CMD` (v4 layout up to
/// notification version 7, v8 after).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mcc {
    pub status: u32,
    pub mcc: [u8; 2],
    pub cap: u32,
    pub source: u8,
    pub channels: Vec<u32>,
}

/// Parse an MCC answer.
#[must_use]
pub fn parse_mcc(data: &[u8], notif_ver: u8) -> Option<Mcc> {
    let mcc = get16(data, 4)?;
    let (cap, source, n_at) = if notif_ver >= 8 {
        (get32(data, 8)?, *data.get(16)?, 20)
    } else {
        (u32::from(get16(data, 6)?), *data.get(12)?, 16)
    };
    let n = get32(data, n_at)? as usize;
    let mut channels = Vec::new();
    for i in 0..n.min(110) {
        channels.push(get32(data, n_at + 4 + i * 4)?);
    }
    Some(Mcc { status: get32(data, 0)?, mcc: [(mcc >> 8) as u8, mcc as u8], cap, source, channels })
}

// --- queues -----------------------------------------------------------------

/// `SCD_QUEUE_CONFIG_CMD` v3, operation ADD (`iwl_scd_queue_cfg_cmd`).
#[must_use]
pub fn scd_queue_add(sta_mask: u32, tid: u8, cb_size: u32, bc_addr: u64, tfdq_addr: u64) -> [u8; 36] {
    let mut out = [0u8; 36];
    put32(&mut out, 0, 0); // IWL_SCD_QUEUE_ADD
    put32(&mut out, 4, sta_mask);
    out[8] = tid;
    put32(&mut out, 12, 0); // flags
    put32(&mut out, 16, cb_size);
    put64(&mut out, 20, bc_addr);
    put64(&mut out, 28, tfdq_addr);
    out
}

/// `SCD_QUEUE_CONFIG_CMD` v3, operation REMOVE.
#[must_use]
pub fn scd_queue_remove(sta_mask: u32, tid: u8) -> [u8; 36] {
    let mut out = [0u8; 36];
    put32(&mut out, 0, 1); // IWL_SCD_QUEUE_REMOVE
    put32(&mut out, 4, sta_mask);
    put32(&mut out, 8, u32::from(tid));
    out
}

/// Answer to a queue allocation (`iwl_tx_queue_cfg_rsp`): queue and write pointer.
#[must_use]
pub fn parse_queue_rsp(data: &[u8]) -> Option<(u16, u16)> {
    Some((get16(data, 0)?, get16(data, 4)?))
}

/// The TID firmware queues of management frames carry (`IWL_MGMT_TID`).
pub const MGMT_TID: u8 = 15;

// --- MAC, PHY, binding, station ---------------------------------------------------

/// `FW_MAC_TYPE_BSS_STA`.
pub const MAC_TYPE_BSS_STA: u32 = 5;
pub const MAC_FILTER_IN_CONTROL_AND_MGMT: u32 = 1 << 1;
pub const MAC_FILTER_ACCEPT_GRP: u32 = 1 << 2;
pub const MAC_FILTER_IN_BEACON: u32 = 1 << 6;
pub const MAC_FILTER_IN_11AX: u32 = 1 << 14;
pub const MAC_QOS_FLG_UPDATE_EDCA: u32 = 1 << 0;
pub const MAC_QOS_FLG_TGN: u32 = 1 << 1;
pub const MAC_PROT_FLG_HT_PROT: u32 = 1 << 23;
pub const MAC_PROT_FLG_FAT_PROT: u32 = 1 << 24;
pub const MAC_FLG_SHORT_SLOT: u32 = 1 << 4;
pub const MAC_FLG_SHORT_PREAMBLE: u32 = 1 << 5;

/// EDCA of one access category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edca {
    pub cw_min: u16,
    pub cw_max: u16,
    pub aifsn: u8,
    /// TXOP in units of 32 µs.
    pub txop: u16,
}

/// Default WMM parameters, BK BE VI VO (the firmware's AC order).
pub const EDCA_DEFAULT: [Edca; 4] = [
    Edca { cw_min: 15, cw_max: 1023, aifsn: 7, txop: 0 },
    Edca { cw_min: 15, cw_max: 1023, aifsn: 3, txop: 0 },
    Edca { cw_min: 7, cw_max: 15, aifsn: 2, txop: 94 },
    Edca { cw_min: 3, cw_max: 7, aifsn: 2, txop: 47 },
];

/// Station-mode part of the MAC context.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaData {
    pub assoc: bool,
    pub dtim_time: u32,
    pub dtim_tsf: u64,
    /// Beacon interval in TU.
    pub beacon_int: u32,
    pub dtim_period: u32,
    pub listen_interval: u32,
    pub aid: u16,
    pub beacon_arrive_time: u32,
}

/// Everything `MAC_CONTEXT_CMD` (v5, `iwl_mac_ctx_cmd`, 148 bytes) needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacCtx {
    pub id: u32,
    pub color: u32,
    pub action: u32,
    pub addr: [u8; 6],
    pub bssid: [u8; 6],
    pub cck_rates: u32,
    pub ofdm_rates: u32,
    pub short_preamble: bool,
    pub short_slot: bool,
    pub qos: bool,
    pub ht: bool,
    pub he: bool,
    pub edca: [Edca; 4],
    pub sta: StaData,
}

/// TX FIFO of an access category, gen2 (`iwl_mvm_ac_to_gen2_tx_fifo`): BK..VO.
pub const GEN2_AC_FIFO: [u8; 4] = [1, 2, 3, 4];

/// Build `MAC_CONTEXT_CMD` for a station (`iwl_mvm_mac_ctxt_cmd_sta`).
#[must_use]
pub fn mac_ctx(m: &MacCtx) -> [u8; 148] {
    let mut out = [0u8; 148];
    put32(&mut out, 0, id_and_color(m.id, m.color));
    put32(&mut out, 4, m.action);
    put32(&mut out, 8, MAC_TYPE_BSS_STA);
    put32(&mut out, 12, 0); // TSF_ID_A
    out[16..22].copy_from_slice(&m.addr);
    out[24..30].copy_from_slice(&m.bssid);
    put32(&mut out, 32, m.cck_rates);
    put32(&mut out, 36, m.ofdm_rates);
    let prot = if m.ht { MAC_PROT_FLG_HT_PROT | MAC_PROT_FLG_FAT_PROT } else { 0 };
    put32(&mut out, 40, prot);
    put32(&mut out, 44, if m.short_preamble { MAC_FLG_SHORT_PREAMBLE } else { 0 });
    put32(&mut out, 48, if m.short_slot { MAC_FLG_SHORT_SLOT } else { 0 });
    let mut filter = MAC_FILTER_ACCEPT_GRP;
    if !m.sta.assoc {
        filter |= MAC_FILTER_IN_BEACON;
    }
    if m.he {
        filter |= MAC_FILTER_IN_11AX;
    }
    put32(&mut out, 52, filter);
    let mut qos = 0;
    if m.qos {
        qos |= MAC_QOS_FLG_UPDATE_EDCA;
    }
    if m.ht {
        qos |= MAC_QOS_FLG_TGN;
    }
    put32(&mut out, 56, qos);
    for (ac, e) in m.edca.iter().enumerate() {
        let at = 60 + ac * 8;
        put16(&mut out, at, e.cw_min);
        put16(&mut out, at + 2, e.cw_max);
        out[at + 4] = e.aifsn;
        out[at + 5] = 1 << GEN2_AC_FIFO[ac];
        put16(&mut out, at + 6, e.txop);
    }
    // union at 100: iwl_mac_data_sta
    let s = &m.sta;
    put32(&mut out, 100, u32::from(s.assoc));
    put32(&mut out, 104, s.dtim_time);
    put64(&mut out, 108, s.dtim_tsf);
    put32(&mut out, 116, s.beacon_int);
    put32(&mut out, 124, s.beacon_int * s.dtim_period);
    put32(&mut out, 128, 0); // data_policy
    put32(&mut out, 132, s.listen_interval);
    put32(&mut out, 136, u32::from(s.aid));
    put32(&mut out, 140, s.beacon_arrive_time);
    out
}

/// PHY channel width (`IWL_PHY_CHANNEL_MODE*`).
pub const PHY_VHT_CHANNEL_MODE20: u8 = 0;
/// Primary channel position for 20 MHz (`IWL_PHY_CTRL_POS_ABOVE`… use 0).
pub const PHY_CTRL_POS_ABOVE: u8 = 0;

/// `PHY_CONTEXT_CMD` v3/v4 (`iwl_phy_context_cmd`, 32 bytes), 20 MHz.
///
/// `ultra_hb`: the firmware has `ULTRA_HB_CHANNELS`, the channel field is a
/// 32-bit number followed by band/width/position; else the v1 info (band,
/// channel, width, position) sits in the first 4 bytes.
#[must_use]
pub fn phy_ctx(id: u32, color: u32, action: u32, band: Band, channel: u8, ultra_hb: bool, lmac_id: u32, rx_chains: u32) -> [u8; 32] {
    let mut out = [0u8; 32];
    put32(&mut out, 0, id_and_color(id, color));
    put32(&mut out, 4, action);
    if ultra_hb {
        put32(&mut out, 8, u32::from(channel));
        out[12] = band.phy();
        out[13] = PHY_VHT_CHANNEL_MODE20;
        out[14] = PHY_CTRL_POS_ABOVE;
    } else {
        out[8] = band.phy();
        out[9] = channel;
        out[10] = PHY_VHT_CHANNEL_MODE20;
        out[11] = PHY_CTRL_POS_ABOVE;
    }
    put32(&mut out, 16, lmac_id);
    // rxchain_info: valid antennas, one idle and one active chain each
    // (`iwl_mvm_phy_ctxt_set_rxchain` with static/dynamic = 1).
    let rx = (rx_chains << 1) | (1 << 10) | (1 << 12);
    put32(&mut out, 20, rx);
    out
}

/// `BINDING_CONTEXT_CMD` v2 (`iwl_binding_cmd`, 28 bytes): one MAC on a PHY.
#[must_use]
pub fn binding(phy_id: u32, phy_color: u32, mac_id: u32, mac_color: u32, action: u32, lmac_id: u32) -> [u8; 28] {
    let mut out = [0u8; 28];
    put32(&mut out, 0, id_and_color(phy_id, phy_color));
    put32(&mut out, 4, action);
    put32(&mut out, 8, id_and_color(mac_id, mac_color));
    put32(&mut out, 12, 0xFFFF_FFFF); // FW_CTXT_INVALID
    put32(&mut out, 16, 0xFFFF_FFFF);
    put32(&mut out, 20, id_and_color(phy_id, phy_color));
    put32(&mut out, 24, lmac_id);
    out
}

/// LMAC of a band in a CDB device (`iwl_mvm_get_lmac_id`): 5/6 GHz on LMAC 1.
#[must_use]
pub const fn lmac_id(cdb: bool, band: Band) -> u32 {
    if cdb && !matches!(band, Band::B2) { 1 } else { 0 }
}

/// Station flags.
pub mod sta {
    pub const FLG_CLASS_AUTH: u32 = 1 << 14;
    pub const FLG_CLASS_ASSOC: u32 = 1 << 15;
    pub const FLG_MIMO_EN_MSK: u32 = 3 << 28;
    pub const FLG_FAT_EN_MSK: u32 = 3 << 26;
    pub const FLG_MAX_AGG_SIZE_MSK: u32 = 0xf << 19;
    pub const FLG_AGG_MPDU_DENS_MSK: u32 = 7 << 23;
    pub const TYPE_LINK: u8 = 0;
    pub const ADD_STA_SUCCESS: u32 = 0x1;
}

/// `ADD_STA` v12 (`iwl_mvm_add_sta_cmd`, 48 bytes) for the AP of a BSS.
#[must_use]
pub fn add_sta(modify: bool, sta_id: u8, mac_id: u32, mac_color: u32, addr: [u8; 6], flags: u32, flags_mask: u32, aid: u16) -> [u8; 48] {
    let mut out = [0u8; 48];
    out[0] = u8::from(modify);
    put32(&mut out, 4, id_and_color(mac_id, mac_color));
    out[8..14].copy_from_slice(&addr);
    out[16] = sta_id;
    put32(&mut out, 20, flags);
    put32(&mut out, 24, flags_mask);
    out[35] = sta::TYPE_LINK;
    put16(&mut out, 36, aid);
    out
}

/// Status of an `ADD_STA` answer (first word).
#[must_use]
pub fn add_sta_status(data: &[u8]) -> Option<u32> {
    get32(data, 0)
}

/// `REMOVE_STA` (`iwl_mvm_rm_sta_cmd`: sta_id + 3 reserved).
#[must_use]
pub fn remove_sta(sta_id: u8) -> [u8; 4] {
    [sta_id, 0, 0, 0]
}

// --- keys -------------------------------------------------------------------

/// Key flags.
pub mod key {
    pub const FLG_CCM: u16 = 2;
    /// Key-mapping key (Linux sets it on every key).
    pub const FLG_WEP_KEY_MAP: u16 = 1 << 3;
    pub const FLG_KEYID_POS: u16 = 8;
    pub const NOT_VALID: u16 = 1 << 11;
    pub const MULTICAST: u16 = 1 << 14;
}

/// `ADD_STA_KEY` v3 (`iwl_mvm_add_sta_key_cmd`, 76 bytes) for a CCMP key.
///
/// Pairwise keys use offset 0 (Linux takes the first free slot of the
/// station, which is 0 for the only one), the group key offset 1.
#[must_use]
pub fn add_sta_key_ccmp(sta_id: u8, key: &[u8; 16], key_id: u8, multicast: bool, offset: u8, rx_pn: u64) -> [u8; 76] {
    let mut out = [0u8; 76];
    out[0] = sta_id;
    out[1] = offset;
    let mut flags = key::FLG_CCM | key::FLG_WEP_KEY_MAP | (u16::from(key_id & 3) << key::FLG_KEYID_POS);
    if multicast {
        flags |= key::MULTICAST;
    }
    put16(&mut out, 2, flags);
    out[4..20].copy_from_slice(key);
    // rx_secur_seq_cnt: the packet number the AP last used, PN5 first (the
    // order of mac80211's `seq.ccmp.pn`), no hole from version 3 on.
    let pn = rx_pn.to_be_bytes();
    out[36..42].copy_from_slice(&pn[2..8]);
    out
}

// --- session protection, scan config ----------------------------------------

/// `SESSION_PROTECTION_CMD` (`iwl_mvm_session_prot_cmd`): stay on the
/// channel of the BSS for association.
#[must_use]
pub fn session_protection(mac_id: u32, mac_color: u32, action: u32, duration_tu: u32) -> [u8; 24] {
    let mut out = [0u8; 24];
    put32(&mut out, 0, id_and_color(mac_id, mac_color));
    put32(&mut out, 4, action);
    put32(&mut out, 8, 0); // SESSION_PROTECT_CONF_ASSOC
    put32(&mut out, 12, duration_tu);
    put32(&mut out, 16, 1);
    put32(&mut out, 20, 0);
    out
}

/// `SCAN_CFG_CMD` v5 (`iwl_scan_config`, 12 bytes).
#[must_use]
pub fn scan_config(tx_chains: u32, rx_chains: u32) -> [u8; 12] {
    let mut out = [0u8; 12];
    put32(&mut out, 4, tx_chains);
    put32(&mut out, 8, rx_chains);
    out
}

// --- TX ---------------------------------------------------------------------

/// TX command flags (new API).
pub const TX_FLAGS_CMD_RATE: u32 = 1 << 0;
pub const TX_FLAGS_ENCRYPT_DIS: u32 = 1 << 1;
pub const TX_FLAGS_HIGH_PRI: u32 = 1 << 2;

/// `rate_n_flags` v2 (TX command version 9 and up): legacy rate.
///
/// `cck`: index 0–3 = 1, 2, 5.5, 11 Mbps; OFDM: 0–7 = 6…54 Mbps.
#[must_use]
pub const fn legacy_rate(cck: bool, index: u32, antenna_mask: u32) -> u32 {
    let modulation = if cck { 0 } else { 1 << 8 };
    index | modulation | (antenna_mask << 14)
}

/// Bytes of the TX command before the 802.11 header.
#[must_use]
pub const fn tx_cmd_len(ax210: bool) -> usize {
    if ax210 { 28 } else { 20 }
}

/// What the TX queue carries for one frame (`iwl_device_tx_cmd`): the short
/// command header (`TX_CMD`, group 0, sequence), `iwl_tx_cmd_gen2` (22000) or
/// `iwl_tx_cmd_gen3` (AX210), the 802.11 header, two bytes of padding when
/// the header is not a multiple of 4 (the device expects the body aligned —
/// `TX_CMD_OFFLD_PAD`), then the body. `mh_size`: the 802.11 header length.
#[must_use]
pub fn tx_device_cmd(ax210: bool, sequence: u16, frame: &[u8], mh_size: usize, flags: u32, rate_n_flags: u32) -> Vec<u8> {
    let head = 4 + tx_cmd_len(ax210);
    let pad = if mh_size % 4 != 0 { 2 } else { 0 };
    let mh = mh_size.min(frame.len());
    let mut out = vec![0u8; head + frame.len() + pad];
    out[0] = TX_CMD;
    out[1] = 0;
    put16(&mut out, 2, sequence);
    let mut assist: u32 = ((mh / 2) as u32) << 8;
    if pad != 0 {
        assist |= 1 << 13;
    }
    let c = 4;
    put16(&mut out, c, frame.len() as u16);
    if ax210 {
        put16(&mut out, c + 2, flags as u16);
        put32(&mut out, c + 4, assist);
    } else {
        put16(&mut out, c + 2, assist as u16);
        put32(&mut out, c + 4, flags);
    }
    put32(&mut out, c + 16, rate_n_flags);
    out[head..head + mh].copy_from_slice(&frame[..mh]);
    out[head + mh + pad..].copy_from_slice(&frame[mh..]);
    out
}

/// Length of an 802.11 MAC header from its frame control (data: 24, +6 with
/// four addresses, +2 QoS, +4 HT control when ordered; control frames are
/// not sent by a station driver).
#[must_use]
pub fn mac_header_len(frame: &[u8]) -> usize {
    if frame.len() < 2 {
        return frame.len();
    }
    let fc = u16::from_le_bytes([frame[0], frame[1]]);
    let kind = (fc >> 2) & 3;
    let subtype = (fc >> 4) & 0xF;
    let mut len = 24;
    if kind == 2 {
        if fc & 0x0300 == 0x0300 {
            len += 6;
        }
        if subtype & 0x8 != 0 {
            len += 2;
            if fc & 0x8000 != 0 {
                len += 4;
            }
        }
    } else if kind == 0 && fc & 0x8000 != 0 {
        len += 4;
    }
    len.min(frame.len())
}

/// `TLC_MNG_CONFIG_CMD` v4 (`iwl_tlc_config_cmd_v4`, 28 bytes): firmware
/// rate scaling for the station at 20 MHz — legacy rates (bitmap by
/// `IWL_RATE_*_INDEX`: 1, 2, 5.5, 11, 6 … 54 Mbps = bits 0–11) and, when the
/// association is HT, MCS 0–7 on one stream.
#[must_use]
pub fn tlc_config(sta_id: u8, ht: bool, chains: u8, non_ht_rates: u16) -> [u8; 28] {
    let mut out = [0u8; 28];
    out[0] = sta_id;
    out[4] = 0; // IWL_TLC_MNG_CH_WIDTH_20MHZ
    out[5] = u8::from(ht); // IWL_TLC_MNG_MODE_NON_HT / _HT
    out[6] = chains;
    put16(&mut out, 10, non_ht_rates);
    if ht {
        put16(&mut out, 12, 0xFF); // NSS 1, width <= 80 MHz: MCS 0-7
    }
    put16(&mut out, 24, 3839); // IEEE80211_MAX_MPDU_LEN_HT_3839
    out
}

/// Legacy rate bitmap of `tlc_config` from rates in 500 kbit/s units.
#[must_use]
pub fn tlc_rates(rates: &[u8]) -> u16 {
    const UNITS: [u8; 12] = [2, 4, 11, 22, 12, 18, 24, 36, 48, 72, 96, 108];
    let mut map = 0u16;
    for r in rates {
        if let Some(i) = UNITS.iter().position(|u| *u == r & 0x7f) {
            map |= 1 << i;
        }
    }
    map
}

/// TX response (`iwl_tx_resp` v6): frame count and status of the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxResp {
    pub frame_count: u8,
    pub failure_frame: u8,
    pub status: u16,
    pub ra_tid: u8,
    pub tx_queue: u16,
    pub seq_ctl: u16,
    /// Scheduler SSN after the frames: the TFD index the queue has reached.
    pub ssn: u32,
}

/// `TX_STATUS_SUCCESS` (low byte of the status).
pub const TX_STATUS_SUCCESS: u16 = 0x01;
pub const TX_STATUS_DIRECT_DONE: u16 = 0x02;

#[must_use]
pub fn parse_tx_resp(data: &[u8]) -> Option<TxResp> {
    Some(TxResp {
        frame_count: *data.first()?,
        failure_frame: *data.get(3)?,
        seq_ctl: get16(data, 28)?,
        ra_tid: *data.get(33)?,
        tx_queue: get16(data, 36)?,
        status: get16(data, 40)?,
        ssn: get32(data, 40 + 4 * usize::from(*data.first()?))?,
    })
}

// --- RX ---------------------------------------------------------------------

/// `REPLY_RX_MPDU_CMD` descriptor fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RxMpdu {
    pub len: usize,
    pub mac_flags2: u8,
    pub status: u32,
    pub channel: u8,
    pub energy_a: u8,
    pub energy_b: u8,
    pub rate_n_flags: u32,
    /// Device time at the start of the frame (µs).
    pub gp2: u32,
    /// Offset of the 802.11 header in the payload.
    pub header_at: usize,
}

/// RX status bits.
pub mod rx {
    pub const CRC_OK: u32 = 1 << 0;
    pub const OVERRUN_OK: u32 = 1 << 1;
    pub const SRC_STA_FOUND: u32 = 1 << 2;
    pub const KEY_VALID: u32 = 1 << 3;
    pub const ICV_OK: u32 = 1 << 5;
    pub const MIC_OK: u32 = 1 << 6;
    pub const SEC_MASK: u32 = 0x7 << 8;
    pub const SEC_CCM: u32 = 0x2 << 8;
    pub const DECRYPTED: u32 = 1 << 11;
    pub const MFLG2_PAD: u8 = 0x20;
}

/// Descriptor size: v1 (48 bytes) before AX210, v3 (64) on it.
#[must_use]
pub const fn rx_mpdu_desc_size(ax210: bool) -> usize {
    if ax210 { 64 } else { 48 }
}

/// Parse the descriptor of a received frame.
#[must_use]
pub fn parse_rx_mpdu(data: &[u8], ax210: bool) -> Option<RxMpdu> {
    let size = rx_mpdu_desc_size(ax210);
    if data.len() < size {
        return None;
    }
    let (rate_at, energy_at, gp2_at) = if ax210 { (20 + 16, 20 + 20, 20 + 24) } else { (20 + 8, 20 + 12, 20 + 16) };
    Some(RxMpdu {
        len: usize::from(get16(data, 0)?),
        mac_flags2: data[3],
        status: get32(data, 12)?,
        rate_n_flags: get32(data, rate_at)?,
        energy_a: data[energy_at],
        energy_b: data[energy_at + 1],
        channel: data[energy_at + 2],
        gp2: get32(data, gp2_at)?,
        header_at: size,
    })
}

impl RxMpdu {
    /// The frame is whole (CRC good, no overrun).
    #[must_use]
    pub const fn good(&self) -> bool {
        self.status & (rx::CRC_OK | rx::OVERRUN_OK) == rx::CRC_OK | rx::OVERRUN_OK
    }

    /// Signal in dBm (the stronger chain; energy is its negative, 0 = none).
    #[must_use]
    pub fn signal_dbm(&self) -> i8 {
        let a = if self.energy_a == 0 { 255 } else { self.energy_a };
        let b = if self.energy_b == 0 { 255 } else { self.energy_b };
        -(a.min(b).min(127) as i8)
    }

    /// The 802.11 frame, without the 2 bytes of padding the device inserts
    /// after a header of 26 or 30 bytes (`MFLG2_PAD`).
    #[must_use]
    pub fn frame(&self, data: &[u8]) -> Option<Vec<u8>> {
        let body = data.get(self.header_at..self.header_at + self.len)?;
        if self.mac_flags2 & rx::MFLG2_PAD == 0 {
            return Some(body.to_vec());
        }
        let hdr = usize::from(self.mac_flags2 & 0x1f) * 2;
        let mut out = Vec::with_capacity(body.len());
        out.extend_from_slice(body.get(..hdr)?);
        out.extend_from_slice(body.get(hdr + 2..)?);
        Some(out)
    }
}

// --- scan complete -------------------------------------------------------------

/// `SCAN_COMPLETE_UMAC` (`iwl_umac_scan_complete`): uid and status.
#[must_use]
pub fn parse_scan_complete(data: &[u8]) -> Option<(u32, u8)> {
    Some((get32(data, 0)?, *data.get(6)?))
}

/// `REPLY_ERROR` (`iwl_error_resp`): error type, opcode, sequence.
#[must_use]
pub fn parse_error(data: &[u8]) -> Option<(u32, u8, u16)> {
    Some((get32(data, 0)?, *data.get(4)?, get16(data, 6)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alive_v6() {
        let mut a = [0u8; 144];
        a[0..2].copy_from_slice(&ALIVE_STATUS_OK.to_le_bytes());
        a[4..8].copy_from_slice(&77u32.to_le_bytes());
        a[8..12].copy_from_slice(&0x3cda_2a2cu32.to_le_bytes());
        a[20..24].copy_from_slice(&0x0040_1234u32.to_le_bytes());
        a[40..44].copy_from_slice(&0x0080_0000u32.to_le_bytes());
        a[100..104].copy_from_slice(&77u32.to_le_bytes());
        a[108..112].copy_from_slice(&0x0080_5678u32.to_le_bytes());
        a[116..120].copy_from_slice(&0x0300_0000u32.to_le_bytes());
        a[120..124].copy_from_slice(&0x0010_0010u32.to_le_bytes());
        let alive = parse_alive(&a).unwrap();
        assert_eq!(alive.status, ALIVE_STATUS_OK);
        assert_eq!((alive.lmac_major, alive.lmac_minor, alive.umac_major), (77, 0x3cda_2a2c, 77));
        assert_eq!(alive.lmac_error_table, 0x0040_1234);
        assert_eq!(alive.scd_base, 0x0080_0000);
        assert_eq!(alive.umac_error_table, 0x0080_5678);
        assert_eq!(alive.sku, [0x0300_0000, 0x0010_0010, 0]);
        // v3 (7000/8000): 68 bytes, UMAC at 52.
        let mut v3 = [0u8; 68];
        v3[52..56].copy_from_slice(&36u32.to_le_bytes());
        assert_eq!(parse_alive(&v3).unwrap().umac_major, 36);
        assert!(parse_alive(&[0u8; 70]).is_none());
    }

    #[test]
    fn nvm_info_v4() {
        let mut d = vec![0u8; 468];
        d[0..4].copy_from_slice(&0u32.to_le_bytes());
        d[4..6].copy_from_slice(&0x0a1du16.to_le_bytes());
        d[7] = 1;
        d[8..12].copy_from_slice(&(sku::BAND_2_4 | sku::BAND_5_2 | sku::N_ENABLED | sku::AX_ENABLED).to_le_bytes());
        d[12..16].copy_from_slice(&3u32.to_le_bytes());
        d[16..20].copy_from_slice(&3u32.to_le_bytes());
        d[20..24].copy_from_slice(&1u32.to_le_bytes());
        d[24..28].copy_from_slice(&51u32.to_le_bytes());
        d[28..32].copy_from_slice(&(chan::VALID | chan::ACTIVE).to_le_bytes());
        let info = parse_nvm_info(&d).unwrap();
        assert_eq!(info.nvm_version, 0x0a1d);
        assert!(info.lar_enabled);
        assert_eq!(info.channels.len(), 51);
        assert_eq!(info.channels[0], chan::VALID | chan::ACTIVE);
        assert_eq!((info.tx_chains, info.rx_chains), (3, 3));
        assert_eq!(nvm_channel(0), Some((Band::B2, 1)));
        assert_eq!(nvm_channel(13), Some((Band::B2, 14)));
        assert_eq!(nvm_channel(14), Some((Band::B5, 36)));
        assert_eq!(nvm_channel(50), Some((Band::B5, 181)));
        assert_eq!(nvm_channel(51), Some((Band::B6, 1)));
        assert_eq!(nvm_channel(109), Some((Band::B6, 233)));
    }

    #[test]
    fn mcc() {
        let cmd = mcc_update(*b"ZZ", MCC_SOURCE_OLD_FW);
        assert_eq!(&cmd[0..4], &[0x5A, 0x5A, 0, 0]);
        let ru = mcc_update(*b"RU", MCC_SOURCE_WIFI);
        assert_eq!(u16::from_le_bytes([ru[0], ru[1]]), 0x5255);
        // v4 answer: status 0, mcc "RU", cap 0, time, geo, source 5, 2 channels
        let mut r = vec![0u8; 16 + 4 + 8];
        r[4..6].copy_from_slice(&0x5255u16.to_le_bytes());
        r[12] = 5;
        r[16..20].copy_from_slice(&2u32.to_le_bytes());
        r[20..24].copy_from_slice(&0x0fu32.to_le_bytes());
        let m = parse_mcc(&r, 5).unwrap();
        assert_eq!(m.mcc, *b"RU");
        assert_eq!(m.source, 5);
        assert_eq!(m.channels, vec![0x0f, 0]);
    }

    #[test]
    fn mac_ctx_layout() {
        let m = MacCtx {
            id: 0,
            color: 0,
            action: ACTION_ADD,
            addr: [2, 0, 0, 0, 0, 1],
            bssid: [0xff; 6],
            cck_rates: 0xf,
            ofdm_rates: 0x15,
            short_preamble: true,
            short_slot: false,
            qos: true,
            ht: false,
            he: false,
            edca: EDCA_DEFAULT,
            sta: StaData { beacon_int: 100, dtim_period: 2, listen_interval: 10, ..StaData::default() },
        };
        let c = mac_ctx(&m);
        assert_eq!(u32::from_le_bytes(c[4..8].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(c[8..12].try_into().unwrap()), 5);
        assert_eq!(&c[16..22], &[2, 0, 0, 0, 0, 1]);
        assert_eq!(&c[24..30], &[0xff; 6]);
        assert_eq!(u32::from_le_bytes(c[44..48].try_into().unwrap()), MAC_FLG_SHORT_PREAMBLE);
        assert_eq!(u32::from_le_bytes(c[52..56].try_into().unwrap()), MAC_FILTER_ACCEPT_GRP | MAC_FILTER_IN_BEACON);
        // AC BE at 68: cw 15/1023, aifs 3, fifo bit 2
        assert_eq!(&c[68..76], &[15, 0, 0xff, 0x03, 3, 4, 0, 0]);
        assert_eq!(u32::from_le_bytes(c[116..120].try_into().unwrap()), 100);
        assert_eq!(u32::from_le_bytes(c[124..128].try_into().unwrap()), 200);
        assert_eq!(u32::from_le_bytes(c[132..136].try_into().unwrap()), 10);
    }

    #[test]
    fn phy_binding_sta() {
        let p = phy_ctx(0, 0, ACTION_ADD, Band::B2, 6, true, 0, 3);
        assert_eq!(&p[8..16], &[6, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(u32::from_le_bytes(p[20..24].try_into().unwrap()), (3 << 1) | (1 << 10) | (1 << 12));
        let p1 = phy_ctx(1, 0, ACTION_MODIFY, Band::B5, 36, false, 1, 1);
        assert_eq!(&p1[0..12], &[1, 0, 0, 0, 2, 0, 0, 0, 0, 36, 0, 0]);
        assert_eq!(u32::from_le_bytes(p1[16..20].try_into().unwrap()), 1);
        let b = binding(0, 0, 0, 0, ACTION_ADD, 0);
        assert_eq!(&b[12..20], &[0xff; 8]);
        let s = add_sta(false, 0, 0, 0, [1, 2, 3, 4, 5, 6], 0, 0, 0);
        assert_eq!(&s[8..14], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(s.len(), 48);
        let s2 = add_sta(true, 0, 0, 0, [0; 6], sta::FLG_CLASS_ASSOC, sta::FLG_CLASS_ASSOC, 5);
        assert_eq!(s2[0], 1);
        assert_eq!(u16::from_le_bytes([s2[36], s2[37]]), 5);
    }

    #[test]
    fn keys_and_tx() {
        let k = add_sta_key_ccmp(0, &[7; 16], 1, true, 1, 0x0102_0304_0506);
        assert_eq!(u16::from_le_bytes([k[2], k[3]]), 2 | (1 << 3) | (1 << 8) | (1 << 14));
        assert_eq!(&k[4..20], &[7; 16]);
        assert_eq!(&k[36..42], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(k.len(), 76);
        // 24-byte header: MH size 12 words, no pad.
        let frame: Vec<u8> = (0..30u8).collect();
        let t = tx_device_cmd(false, 0x0105, &frame, 24, TX_FLAGS_ENCRYPT_DIS, 0);
        assert_eq!(t.len(), 4 + 20 + 30);
        assert_eq!(&t[0..4], &[TX_CMD, 0, 0x05, 0x01]);
        assert_eq!(u16::from_le_bytes([t[4], t[5]]), 30);
        assert_eq!(u16::from_le_bytes([t[6], t[7]]), 12 << 8);
        assert_eq!(u32::from_le_bytes(t[8..12].try_into().unwrap()), TX_FLAGS_ENCRYPT_DIS);
        assert_eq!(&t[24..54], &frame[..]);
        // 26-byte QoS header on AX210: pad flag, two zero bytes after it.
        let g = tx_device_cmd(true, 0, &frame, 26, TX_FLAGS_CMD_RATE, legacy_rate(false, 0, 1));
        assert_eq!(g.len(), 4 + 28 + 30 + 2);
        assert_eq!(u16::from_le_bytes([g[4], g[5]]), 30);
        assert_eq!(u16::from_le_bytes([g[6], g[7]]), 1);
        assert_eq!(u32::from_le_bytes(g[8..12].try_into().unwrap()), (13 << 8) | (1 << 13));
        assert_eq!(u32::from_le_bytes(g[20..24].try_into().unwrap()), (1 << 8) | (1 << 14));
        assert_eq!(&g[32..58], &frame[..26]);
        assert_eq!(&g[58..60], &[0, 0]);
        assert_eq!(&g[60..64], &frame[26..30]);
        // header lengths: data 24, QoS data 26, 4-address QoS 32, beacon 24
        assert_eq!(mac_header_len(&[0x08, 0x01, 0, 0]), 4);
        let mut qos = [0u8; 40];
        qos[0] = 0x88;
        assert_eq!(mac_header_len(&qos), 26);
        qos[1] = 0x03;
        assert_eq!(mac_header_len(&qos), 32);
        let mut beacon = [0u8; 40];
        beacon[0] = 0x80;
        assert_eq!(mac_header_len(&beacon), 24);
        assert_eq!(legacy_rate(true, 0, 2), 2 << 14);
    }

    #[test]
    fn rx_mpdu() {
        let mut d = vec![0u8; 48 + 30];
        d[0..2].copy_from_slice(&28u16.to_le_bytes());
        d[3] = rx::MFLG2_PAD | 13; // 26-byte QoS header
        d[12..16].copy_from_slice(&(rx::CRC_OK | rx::OVERRUN_OK).to_le_bytes());
        d[32] = 40;
        d[33] = 55;
        d[34] = 6;
        for (i, b) in d[48..].iter_mut().enumerate() {
            *b = i as u8;
        }
        let r = parse_rx_mpdu(&d, false).unwrap();
        assert!(r.good());
        assert_eq!(r.signal_dbm(), -40);
        assert_eq!(r.channel, 6);
        let f = r.frame(&d).unwrap();
        assert_eq!(f.len(), 26);
        assert_eq!(f[25], 25);
        // pad bytes 26, 27 dropped
        let d2 = {
            let mut v = d.clone();
            v[50 + 24] = 0xEE;
            v
        };
        let _ = d2;
        assert_eq!(parse_rx_mpdu(&d[..40], false), None);
    }

    #[test]
    fn small_commands() {
        assert_eq!(init_extended_cfg(), [2, 0, 0, 0]);
        assert_eq!(soc_config(false, 0, false, 0), [1, 0, 0, 0, 0, 0, 0, 0]);
        // Tiger Lake: integrated, 2500 µs (2), low-latency xtal, 12000 µs.
        assert_eq!(soc_config(true, 2, true, 12000), [0x0a, 0, 0, 0, 0xe0, 0x2e, 0, 0]);
        assert_eq!(LTR_250US, 0x88FA_88FA);
        let q = scd_queue_add(1, 0, 5, 0x1000, 0x2000);
        assert_eq!(&q[4..9], &[1, 0, 0, 0, 0]);
        assert_eq!(u32::from_le_bytes(q[16..20].try_into().unwrap()), 5);
        assert_eq!(u64::from_le_bytes(q[20..28].try_into().unwrap()), 0x1000);
        assert_eq!(u64::from_le_bytes(q[28..36].try_into().unwrap()), 0x2000);
        assert_eq!(session_protection(0, 0, ACTION_ADD, 900)[12..16], 900u32.to_le_bytes());
        assert_eq!(scan_config(3, 3), [0, 0, 0, 0, 3, 0, 0, 0, 3, 0, 0, 0]);
        let t = tlc_config(0, true, 3, tlc_rates(&[0x82, 0x84, 0x8b, 0x96, 12, 18, 24, 36, 48, 72, 96, 108]));
        assert_eq!(&t[4..8], &[0, 1, 3, 0]);
        assert_eq!(u16::from_le_bytes([t[10], t[11]]), 0x0FFF);
        assert_eq!(u16::from_le_bytes([t[12], t[13]]), 0xFF);
        assert_eq!(u16::from_le_bytes([t[24], t[25]]), 3839);
        assert_eq!(tlc_rates(&[12, 24, 48]), (1 << 4) | (1 << 6) | (1 << 8));
        let r = scd_queue_remove(1, 15);
        assert_eq!(&r[0..12], &[1, 0, 0, 0, 1, 0, 0, 0, 15, 0, 0, 0]);
        let mut resp = vec![0u8; 48];
        resp[0] = 1;
        resp[40..42].copy_from_slice(&TX_STATUS_SUCCESS.to_le_bytes());
        resp[44..48].copy_from_slice(&0x1234u32.to_le_bytes());
        let p = parse_tx_resp(&resp).unwrap();
        assert_eq!((p.frame_count, p.status, p.ssn), (1, TX_STATUS_SUCCESS, 0x1234));
    }
}
