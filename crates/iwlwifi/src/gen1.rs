//! The gen1 firmware interface: 7000/8000/9000 families (Wireless-AC 9560 on
//! the Cannon Lake CNVi, PCI 8086:a370, is the one this was written for).
//!
//! The firmware of these parts speaks the older command versions — what Linux
//! `iwlmvm` sends when `CMD_VERSIONS` lists `ADD_STA` 10, `MAC_CONTEXT_CMD` 4,
//! `PHY_CONTEXT_CMD` 2, `BINDING_CONTEXT_CMD` 1, `SCAN_REQ_UMAC` 8, `TX_CMD`
//! 6 — and a separate INIT image that calibrates the radio first; its results
//! (the PHY database) go to the runtime image. Layouts are re-typed from
//! Linux 6.12 `fw/api/*.h`, `iwl-phy-db.c`, `fw/paging.c`, `mvm/*.c`; the
//! tests pin sizes and offsets to what `sizeof`/`offsetof` give there.
//!
//! Commands the gen2 builders of [`crate::cmd`] already write in a layout that
//! did not change (`MAC_CONTEXT_CMD`, `POWER_TABLE_CMD`, `TX_ANT_CONFIGURATION_CMD`,
//! `MCC_UPDATE_CMD`) are reused by the driver as they are.

use alloc::vec;
use alloc::vec::Vec;

use crate::cmd::Band;

fn put16(out: &mut [u8], at: usize, v: u16) {
    out[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(out: &mut [u8], at: usize, v: u32) {
    out[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn get16(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}
fn get32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

// --- opcodes and constants --------------------------------------------------

/// `FW_PAGING_BLOCK_CMD` (sent in the long group).
pub const FW_PAGING_BLOCK_CMD: u8 = 0x4f;
/// `CALIB_RES_NOTIF_PHY_DB`: a calibration result of the INIT image.
pub const CALIB_RES_NOTIF_PHY_DB: u8 = 0x6b;
/// `PHY_DB_CMD`: a calibration result handed to the runtime image.
pub const PHY_DB_CMD: u8 = 0x6c;
/// `TIME_QUOTA_CMD`.
pub const TIME_QUOTA_CMD: u8 = 0x2c;
/// `MAC_INDEX_AUX`: the MAC id of the auxiliary station.
pub const MAC_INDEX_AUX: u32 = 4;

/// DQA queue numbers (`enum iwl_mvm_dqa_txq`).
pub const DQA_CMD_QUEUE: u16 = 0;
pub const DQA_AUX_QUEUE: u16 = 1;
pub const DQA_MIN_MGMT_QUEUE: u16 = 5;
pub const DQA_MIN_DATA_QUEUE: u16 = 10;
/// TX FIFOs (`enum iwl_mvm_tx_fifo`).
pub const TX_FIFO_BE: u8 = 1;
pub const TX_FIFO_VO: u8 = 3;
pub const TX_FIFO_MCAST: u8 = 5;
pub const TX_FIFO_CMD: u8 = 7;

/// Station-table slots of the driver: the auxiliary station (scans) and the AP.
pub const AUX_STA: u8 = 0;
pub const AP_STA: u8 = 1;

/// `SCD_QUEUE_CFG` (group 0): with DQA the firmware, not the driver, maps a
/// queue to its station, TID and FIFO in the scheduler (14.12).
pub const SCD_QUEUE_CFG: u8 = 0x1d;
/// `enum iwl_scd_cfg_actions`.
pub const SCD_CFG_DISABLE_QUEUE: u8 = 0;
pub const SCD_CFG_ENABLE_QUEUE: u8 = 1;
/// `IWL_MAX_TID_COUNT`: the TID of management and internal-station queues.
pub const TID_MGMT_QUEUE: u8 = 8;
/// `IWL_FRAME_LIMIT`.
pub const FRAME_LIMIT: u8 = 64;

/// `iwl_scd_txq_cfg_cmd` (`SCD_QUEUE_CFG_CMD_API_S_VER_1`, 12 bytes), as
/// `iwl_mvm_enable_txq` / `iwl_mvm_disable_txq` send it: token 0, no
/// aggregation.
#[must_use]
pub fn scd_queue_cfg(queue: u16, action: u8, sta_id: u8, tid: u8, fifo: u8, window: u8, ssn: u16) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[1] = sta_id;
    out[2] = tid;
    out[3] = queue as u8;
    out[4] = action;
    // aggregate (5) stays 0
    out[6] = fifo;
    out[7] = window;
    put16(&mut out, 8, ssn);
    out
}

/// `NUM_OF_FW_PAGING_BLOCKS`, `FW_PAGING_SIZE`, `PAGING_BLOCK_SIZE`,
/// `NUM_OF_PAGE_PER_GROUP`, `BLOCK_2_EXP_SIZE`, `PAGE_2_EXP_SIZE`.
pub const PAGING_BLOCKS: usize = 33;
pub const PAGING_PAGE: usize = 4096;
pub const PAGING_BLOCK: usize = 8 * PAGING_PAGE;
pub const PAGING_BLOCK_EXP: u32 = 15;
pub const PAGING_PAGE_EXP: u32 = 12;

// --- PHY configuration and database ----------------------------------------

/// `iwl_phy_cfg_cmd_v1`: PHY config word and the two calibration triggers.
#[must_use]
pub fn phy_cfg_cmd(phy_cfg: u32, flow_trigger: u32, event_trigger: u32) -> [u8; 12] {
    let mut out = [0u8; 12];
    put32(&mut out, 0, phy_cfg);
    put32(&mut out, 4, flow_trigger);
    put32(&mut out, 8, event_trigger);
    out
}

/// `iwl_mvm_get_phy_config`: the firmware's `PHY_SKU` word with the chains
/// replaced by the valid ones.
#[must_use]
pub fn phy_config(fw_phy_sku: u32, valid_tx: u32, valid_rx: u32) -> u32 {
    const TX: u32 = 0xf << 16;
    const RX: u32 = 0xf << 20;
    (fw_phy_sku & !(TX | RX)) | ((valid_tx & 0xf) << 16) | ((valid_rx & 0xf) << 20)
}

/// Radio type, step and dash out of the PHY config word.
#[must_use]
pub const fn radio_cfg(phy_cfg: u32) -> (u32, u32, u32) {
    (phy_cfg & 3, (phy_cfg >> 2) & 3, (phy_cfg >> 4) & 3)
}

/// `CSR_HW_IF_CONFIG_REG` bits `iwl_mvm_nic_config` sets: MAC step/dash from
/// `CSR_HW_REV`, the radio type, step and dash (bits 10, 14, 12). Returns
/// `(value, mask)`.
#[must_use]
pub fn nic_config(hw_rev: u32, phy_cfg: u32, family_before_8000: bool) -> (u32, u32) {
    let (kind, step, dash) = radio_cfg(phy_cfg);
    let mut value = hw_rev & 0xF;
    value |= kind << 10;
    value |= step << 14;
    value |= dash << 12;
    let mut mask = 0x0000_000F | 0x0000_0C00 | 0x0000_C000 | 0x0000_3000 | 0x0000_0100;
    if family_before_8000 {
        value |= 0x0000_0200;
        mask |= 0x0000_0200;
    }
    (value, mask)
}

/// `enum iwl_phy_db_section_type`.
pub const PHY_DB_CFG: u16 = 1;
pub const PHY_DB_CALIB_NCH: u16 = 2;
pub const PHY_DB_CALIB_CHG_PAPD: u16 = 4;
pub const PHY_DB_CALIB_CHG_TXP: u16 = 5;

/// The calibration results of the INIT image (`struct iwl_phy_db`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhyDb {
    pub cfg: Vec<u8>,
    pub nch: Vec<u8>,
    pub papd: Vec<Vec<u8>>,
    pub txp: Vec<Vec<u8>>,
}

impl PhyDb {
    /// Store the payload of a `CALIB_RES_NOTIF_PHY_DB` (`iwl_phy_db_set_section`):
    /// type, length, data. The channel-group sections name their group in the
    /// first word of the data; the firmware sends the largest group first.
    pub fn set(&mut self, payload: &[u8]) -> Result<u16, ()> {
        let kind = get16(payload, 0).ok_or(())?;
        let size = usize::from(get16(payload, 2).ok_or(())?);
        let data = payload.get(4..4 + size).ok_or(())?;
        match kind {
            PHY_DB_CFG => self.cfg = data.to_vec(),
            PHY_DB_CALIB_NCH => self.nch = data.to_vec(),
            PHY_DB_CALIB_CHG_PAPD | PHY_DB_CALIB_CHG_TXP => {
                let group = usize::from(get16(data, 0).ok_or(())?);
                let table = if kind == PHY_DB_CALIB_CHG_PAPD { &mut self.papd } else { &mut self.txp };
                if table.is_empty() {
                    table.resize(group + 1, Vec::new());
                }
                *table.get_mut(group).ok_or(())? = data.to_vec();
            }
            _ => return Err(()),
        }
        Ok(kind)
    }

    /// Payloads of the `PHY_DB_CMD`s of `iwl_send_phy_db_data`, in its order:
    /// config, non-channel calibration, then the PAPD and TX power groups
    /// (empty groups skipped).
    #[must_use]
    pub fn commands(&self) -> Vec<Vec<u8>> {
        let cmd = |kind: u16, data: &[u8]| {
            let mut out = Vec::with_capacity(4 + data.len());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
            out
        };
        let mut all = vec![cmd(PHY_DB_CFG, &self.cfg), cmd(PHY_DB_CALIB_NCH, &self.nch)];
        all.extend(self.papd.iter().filter(|d| !d.is_empty()).map(|d| cmd(PHY_DB_CALIB_CHG_PAPD, d)));
        all.extend(self.txp.iter().filter(|d| !d.is_empty()).map(|d| cmd(PHY_DB_CALIB_CHG_TXP, d)));
        all
    }
}

// --- regulatory domain ---------------------------------------------------------------

/// The answer to `MCC_UPDATE_CMD` of a firmware without `LAR_SUPPORT_V2`:
/// `iwl_mcc_update_resp_v3` (channel count at 12) or `_v4` (at 16), told
/// apart by the length. The channel words are the same NVM flags.
#[must_use]
pub fn parse_mcc_old(data: &[u8]) -> Option<crate::cmd::Mcc> {
    let n3 = get32(data, 12).map(|n| n as usize);
    let n4 = get32(data, 16).map(|n| n as usize);
    let (n_at, n, cap, source) = if n3.is_some_and(|n| data.len() == 16 + 4 * n) {
        (12, n3?, u32::from(*data.get(6)?), *data.get(7)?)
    } else if n4.is_some_and(|n| data.len() == 20 + 4 * n) {
        (16, n4?, u32::from(get16(data, 6)?), *data.get(12)?)
    } else {
        return None;
    };
    let mcc = get16(data, 4)?;
    let mut channels = Vec::new();
    for i in 0..n.min(110) {
        channels.push(get32(data, n_at + 4 + i * 4)?);
    }
    Some(crate::cmd::Mcc { status: get32(data, 0)?, mcc: [(mcc >> 8) as u8, mcc as u8], cap, source, channels })
}

// --- paging ---------------------------------------------------------------------

/// How the paging image is cut: blocks of 8 pages and the pages in the last
/// block (`iwl_alloc_fw_paging_mem`). `None` when the image has no paging.
#[must_use]
pub fn paging_layout(paging_mem_size: u32) -> Option<(usize, usize)> {
    let pages = paging_mem_size as usize / PAGING_PAGE;
    if pages == 0 {
        return None;
    }
    let blocks = pages.div_ceil(8);
    Some((blocks, pages - 8 * (blocks - 1)))
}

/// `iwl_fw_paging_cmd` (144 bytes): `addrs[0]` is the CSS block, then the data
/// blocks; addresses are given to the firmware shifted right by 12.
#[must_use]
pub fn paging_cmd(blocks: usize, pages_in_last: usize, addrs: &[u64]) -> Vec<u8> {
    let mut out = vec![0u8; 12 + 4 * PAGING_BLOCKS];
    // PAGING_CMD_IS_SECURED | PAGING_CMD_IS_ENABLED | pages in the last group
    put32(&mut out, 0, (1 << 9) | (1 << 8) | pages_in_last as u32);
    put32(&mut out, 4, PAGING_BLOCK_EXP);
    put32(&mut out, 8, blocks as u32);
    for (i, a) in addrs.iter().take(PAGING_BLOCKS).enumerate() {
        put32(&mut out, 12 + 4 * i, (a >> PAGING_PAGE_EXP) as u32);
    }
    out
}

// --- contexts ---------------------------------------------------------------------

/// `rxchain_info` of a PHY context (`iwl_mvm_phy_ctxt_set_rxchain`).
#[must_use]
pub fn rxchain_info(valid_rx: u32, idle: u32, active: u32) -> u32 {
    (valid_rx << 1) | (idle << 10) | (active << 12)
}

/// `PHY_CONTEXT_CMD` v1/v2 (`iwl_phy_context_cmd_v1`): 20 MHz, the channel
/// info of the wide (`ultra_hb`) or the old 4-byte kind. 36 or 40 bytes.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn phy_ctx(id: u32, color: u32, action: u32, band: Band, channel: u8, ultra_hb: bool, tx_chains: u32, rx_info: u32) -> Vec<u8> {
    let ci = if ultra_hb { 8 } else { 4 };
    let mut out = vec![0u8; 16 + ci + 16];
    put32(&mut out, 0, crate::cmd::id_and_color(id, color));
    put32(&mut out, 4, action);
    // apply_time 0 (immediately), tx_param_color 0
    if ultra_hb {
        put32(&mut out, 16, u32::from(channel));
        out[20] = band.phy();
    } else {
        out[16] = band.phy();
        out[17] = channel;
    }
    // width 20 MHz (0) and control position (0) stay zero
    let tail = 16 + ci;
    put32(&mut out, tail, tx_chains);
    put32(&mut out, tail + 4, rx_info);
    out
}

/// `BINDING_CONTEXT_CMD` v1 (`iwl_binding_cmd_v1`, 24 bytes): one MAC, one PHY.
#[must_use]
pub fn binding(phy_id: u32, phy_color: u32, mac_id: u32, mac_color: u32, action: u32) -> [u8; 24] {
    let mut out = [0u8; 24];
    put32(&mut out, 0, crate::cmd::id_and_color(0, 0));
    put32(&mut out, 4, action);
    put32(&mut out, 8, crate::cmd::id_and_color(mac_id, mac_color));
    // the other two MAC slots: FW_CTXT_INVALID
    put32(&mut out, 12, 0xffff_ffff);
    put32(&mut out, 16, 0xffff_ffff);
    put32(&mut out, 20, crate::cmd::id_and_color(phy_id, phy_color));
    out
}

/// What `ADD_STA` v10 needs beyond the common fields.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sta {
    pub id: u8,
    pub mac_id: u32,
    pub mac_color: u32,
    pub addr: [u8; 6],
    /// `STA_FLG_*` and their mask.
    pub flags: u32,
    pub flags_mask: u32,
    pub aid: u16,
    /// `TFD` queues the station uses (bit per queue).
    pub queues: u32,
    /// `IWL_STA_*` (0 link, 4 aux activity).
    pub kind: u8,
    /// `iwl_mvm_add_sta_cmd.tid_disable_tx`.
    pub tid_disable: u16,
    /// `STA_MODIFY_*` mask of a modify.
    pub modify_mask: u8,
    pub modify: bool,
}

/// `STA_MODIFY_QUEUES`.
pub const STA_MODIFY_QUEUES: u8 = 1 << 7;
/// `STA_FLG_RTS_MIMO_PROT`.
pub const STA_FLG_RTS_MIMO_PROT: u32 = 1 << 17;

/// `ADD_STA` v10 (`iwl_mvm_add_sta_cmd`, 48 bytes).
#[must_use]
pub fn add_sta(s: &Sta) -> [u8; 48] {
    let mut out = [0u8; 48];
    out[0] = u8::from(s.modify);
    put16(&mut out, 2, s.tid_disable);
    put32(&mut out, 4, crate::cmd::id_and_color(s.mac_id, s.mac_color));
    out[8..14].copy_from_slice(&s.addr);
    out[16] = s.id;
    out[17] = s.modify_mask;
    put32(&mut out, 20, s.flags);
    put32(&mut out, 24, s.flags_mask);
    out[35] = s.kind;
    put16(&mut out, 36, s.aid);
    put32(&mut out, 40, s.queues);
    out
}

/// `TIME_QUOTA_CMD` v2 (`iwl_time_quota_cmd`, 4 bindings of 16 bytes): all the
/// time to one binding. Firmware with `CAPA_DYNAMIC_QUOTA` (44) does not want it.
#[must_use]
pub fn time_quota(binding: u32, color: u32) -> [u8; 64] {
    let mut out = [0u8; 64];
    for i in 0..4 {
        put32(&mut out, i * 16, 0xffff_ffff); // FW_CTXT_INVALID
    }
    put32(&mut out, 0, crate::cmd::id_and_color(binding, color));
    put32(&mut out, 4, 128); // IWL_MVM_MAX_QUOTA
    out
}

/// `IWL_UCODE_TLV_CAPA_DYNAMIC_QUOTA`.
pub const CAPA_DYNAMIC_QUOTA: u32 = 44;
/// `IWL_UCODE_TLV_CAPA_TLC_OFFLOAD`.
pub const CAPA_TLC_OFFLOAD: u32 = 43;
/// `IWL_UCODE_TLV_API_REDUCED_SCAN_CONFIG`.
pub const API_REDUCED_SCAN_CONFIG: u32 = 56;
/// `IWL_UCODE_TLV_API_STA_TYPE`.
pub const API_STA_TYPE: u32 = 30;

// --- TX ----------------------------------------------------------------------------

/// `iwl_tx_cmd` flags (`TX_CMD_FLG_*`).
pub mod txf {
    pub const ACK: u32 = 1 << 3;
    pub const SEQ_CTL: u32 = 1 << 13;
    pub const MORE_FRAG: u32 = 1 << 14;
    pub const TSF: u32 = 1 << 16;
    pub const MH_PAD: u32 = 1 << 20;
}

/// Bytes of `iwl_tx_cmd` before the 802.11 header.
pub const TX_CMD_LEN: usize = 56;
/// Bytes the queue carries before the 802.11 header: the 4-byte command
/// header and the TX command.
pub const TX_HEAD: usize = 4 + TX_CMD_LEN;
/// Where `dram_lsb_ptr` sits in the device command (the scratch area sits at
/// 12 and the pointer names it).
pub const TX_DRAM_PTR_AT: usize = 4 + 44;
/// Where the scratch area sits in the device command.
pub const TX_SCRATCH_AT: usize = 4 + 8;

/// What the driver says about a frame it sends.
#[derive(Clone, Copy, Debug, Default)]
pub struct TxFrame {
    pub sta_id: u8,
    pub rate_n_flags: u32,
    pub flags: u32,
    /// `tid_tspec`: the QoS TID, 0 for non-QoS data, 8 for management.
    pub tid: u8,
    /// `pm_frame_timeout`: 3 for association requests, 2 for other management
    /// and EAPOL, 0 otherwise.
    pub pm_timeout: u16,
    /// Retry limit for data (15; 3 for probe responses).
    pub data_retry: u8,
}

/// The device command for one frame (`iwl_device_tx_cmd` as `iwl_mvm_set_tx_params`
/// and `iwl_trans_pcie_tx` leave it): short header with `TX_CMD` and the
/// sequence, `iwl_tx_cmd` v6, the 802.11 header, two bytes of padding when
/// the header is not a multiple of 4, then the body. The caller writes the
/// scratch pointer ([`TX_DRAM_PTR_AT`]) once the first buffer's address is known.
#[must_use]
pub fn tx_device_cmd(sequence: u16, frame: &[u8], mh_size: usize, t: &TxFrame) -> Vec<u8> {
    let mh = mh_size.min(frame.len());
    let pad = if mh % 4 != 0 { 2 } else { 0 };
    let mut out = vec![0u8; TX_HEAD + frame.len() + pad];
    out[0] = crate::cmd::TX_CMD;
    put16(&mut out, 2, sequence);
    let c = 4;
    let mut assist = ((mh / 2) as u16) << 8;
    let mut flags = t.flags;
    if pad != 0 {
        assist |= 1 << 13;
        flags |= txf::MH_PAD;
    }
    put16(&mut out, c, frame.len() as u16);
    put16(&mut out, c + 2, assist);
    put32(&mut out, c + 4, flags);
    put32(&mut out, c + 12, t.rate_n_flags);
    out[c + 16] = t.sta_id;
    put32(&mut out, c + 40, 0xFFFF_FFFF); // life_time: infinite
    out[c + 49] = 60; // rts_retry_limit
    out[c + 50] = t.data_retry; // data_retry_limit
    out[c + 51] = t.tid;
    put16(&mut out, c + 52, t.pm_timeout);
    out[TX_HEAD..TX_HEAD + mh].copy_from_slice(&frame[..mh]);
    out[TX_HEAD + mh + pad..].copy_from_slice(&frame[mh..]);
    out
}

/// `rate_n_flags` of the old format (`RATE_MCS_*_V1`) for a legacy rate in
/// units of 500 kbit/s: the PLCP code, the CCK bit, the antenna.
#[must_use]
pub fn legacy_rate_v1(rate_500k: u8, antenna_mask: u32) -> u32 {
    let (plcp, cck) = match rate_500k & 0x7f {
        2 => (10, true),
        4 => (20, true),
        11 => (55, true),
        22 => (110, true),
        12 => (13, false),
        18 => (15, false),
        24 => (5, false),
        36 => (7, false),
        48 => (9, false),
        72 => (11, false),
        96 => (1, false),
        108 => (3, false),
        _ => (13, false),
    };
    plcp | if cck { 1 << 9 } else { 0 } | (antenna_mask << 14)
}

/// TX response (`iwl_tx_resp_v3`): frame count, failures, status of the first
/// frame and the scheduler's SSN after the statuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxResp {
    pub frame_count: u8,
    pub failure_frame: u8,
    pub status: u16,
    pub ssn: u32,
}

#[must_use]
pub fn parse_tx_resp(data: &[u8]) -> Option<TxResp> {
    let frame_count = *data.first()?;
    Some(TxResp {
        frame_count,
        failure_frame: *data.get(3)?,
        status: get16(data, 36)?,
        ssn: get32(data, 36 + 4 * usize::from(frame_count))?,
    })
}

// --- scanning ----------------------------------------------------------------------

/// `SCAN_CONFIG_FLAG_*` of the legacy scan configuration.
const SCAN_CFG_FLAGS: u32 = (1 << 0) // ACTIVATE
    | (1 << 3) // ALLOW_CHUB_REQS
    | (1 << 8) // SET_TX_CHAINS
    | (1 << 9) // SET_RX_CHAINS
    | (1 << 10) // SET_AUX_STA_ID
    | (1 << 11) // SET_ALL_TIMES
    | (1 << 13) // SET_CHANNEL_FLAGS
    | (1 << 14) // SET_LEGACY_RATES
    | (1 << 15) // SET_MAC_ADDR
    | (1 << 17); // CLEAR_FRAGMENTED

/// `SCAN_CFG_CMD` for firmware without the reduced configuration
/// (`iwl_scan_config_v1` + one byte per scan channel): every legacy rate, the
/// dwell times, our address, the auxiliary station and the channel list.
/// `slots` is the firmware's `n_scan_channels`.
#[must_use]
pub fn scan_config_v1(tx_chains: u32, rx_chains: u32, addr: [u8; 6], aux_sta: u8, channels: &[u8], slots: usize) -> Vec<u8> {
    let mut out = vec![0u8; 36 + slots];
    let n = channels.len().min(slots);
    put32(&mut out, 0, SCAN_CFG_FLAGS | ((n as u32) << 26));
    put32(&mut out, 4, tx_chains);
    put32(&mut out, 8, rx_chains);
    put32(&mut out, 12, 0xFFF); // legacy_rates: 1-54 Mbps
    // out_of_channel_time, suspend_time: unassociated (0, 0)
    out[24] = 10; // dwell.active
    out[25] = 110; // passive
    out[26] = 44; // fragmented
    out[27] = 90; // extended
    out[28..34].copy_from_slice(&addr);
    out[34] = aux_sta;
    // IWL_CHANNEL_FLAG_EBS | ACCURATE_EBS | EBS_ADD | PRE_SCAN_PASSIVE2ACTIVE
    out[35] = 1 | 2 | 4 | 8;
    out[36..36 + n].copy_from_slice(&channels[..n]);
    out
}

/// Offsets inside the old UMAC scan request (`iwl_scan_req_umac` with the v8
/// union member).
const REQ_HEAD: usize = 52;
const CHAN_CFG: usize = 8;
const TAIL_PREQ: usize = 12;
const TAIL_BUF: usize = TAIL_PREQ + 16;
const TAIL_SSIDS: usize = TAIL_BUF + 512;
const TAIL_LEN: usize = TAIL_SSIDS + 20 * 34;

/// Rates of a 2.4 GHz probe request (1, 2, 5.5, 11 basic; 6–54).
const IES_2GHZ: [u8; 16] = [1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24, 50, 4, 0x30, 0x48, 0x60, 0x6c];
/// Rates of a 5 GHz probe request.
const IES_5GHZ: [u8; 10] = [1, 8, 0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48, 0x60, 0x6c];

/// Bytes of the old scan request for a firmware with `slots` scan channels.
#[must_use]
pub const fn scan_req_len(slots: usize) -> usize {
    REQ_HEAD + slots * CHAN_CFG + TAIL_LEN
}

/// `SCAN_REQ_UMAC` of the adaptive-dwell-v2 era (v8 union member, legacy
/// channel list and probe request): one-shot scan of `channels` with our
/// address in the probe template. `ssids`: directed names (empty: one
/// wildcard probe); `passive`: listen only; `associated`: leave the home
/// channel for at most 120 ms and come back for 30 ms (`IWL_SCAN_TYPE_WILD`).
#[must_use]
pub fn scan_req_v8(slots: usize, mac_id: u8, addr: [u8; 6], channels: &[(Band, u8)], ssids: &[&[u8]], passive: bool, associated: bool) -> Vec<u8> {
    let mut out = vec![0u8; scan_req_len(slots)];
    let directed = ssids.iter().any(|s| !s.is_empty());
    put32(&mut out, 4, 0); // uid
    put32(&mut out, 8, 6); // ooc_priority: IWL_SCAN_PRIORITY_EXT_6
    let mut general: u16 = (1 << 2) | (1 << 13); // PASS_ALL | ADAPTIVE_DWELL
    if passive {
        general |= 1 << 3;
    }
    if ssids.len() == 1 && directed {
        general |= 1 << 4; // PRE_CONNECT
    }
    put16(&mut out, 12, general);
    out[15] = mac_id;
    let v = 16;
    out[v] = 10; // active_dwell[0]
    out[v + 3] = 2; // adwell_default_n_aps
    out[v + 4] = 10; // adwell_default_n_aps_social
    out[v + 5] = 1 << 1; // general_flags2: ALLOW_CHNL_REORDER
    put16(&mut out, v + 6, if directed { 100 } else { 300 });
    if associated {
        put32(&mut out, v + 8, 120); // max_out_time[0]
        put32(&mut out, v + 16, 30); // suspend_time[0]
    }
    put32(&mut out, v + 24, 6); // scan_priority
    out[v + 28] = 110; // passive_dwell[0]
    let n = channels.len().min(slots);
    out[v + 33] = n as u8; // channel.count
    let n_ssids = if ssids.is_empty() { 1 } else { ssids.len().min(20) };
    let bitmap: u32 = if passive { 0 } else { (1u32 << n_ssids) - 1 };
    for (i, &(_, number)) in channels.iter().take(n).enumerate() {
        let at = REQ_HEAD + i * CHAN_CFG;
        put32(&mut out, at, bitmap);
        out[at + 4] = number;
        out[at + 5] = 1; // iter_count
    }
    let tail = REQ_HEAD + slots * CHAN_CFG;
    out[tail + 2] = 1; // schedule[0].iter_count; interval 0
    // probe request template: mac header, then the band IEs
    let buf = tail + TAIL_BUF;
    out[buf] = 0x40;
    out[buf + 4..buf + 10].copy_from_slice(&[0xff; 6]);
    out[buf + 10..buf + 16].copy_from_slice(&addr);
    out[buf + 16..buf + 22].copy_from_slice(&[0xff; 6]);
    out[buf + 24] = 0; // SSID element, length 0
    let p = tail + TAIL_PREQ;
    put16(&mut out, p, 0);
    put16(&mut out, p + 2, 26);
    let mut at = 26usize;
    for (index, ies) in [&IES_2GHZ[..], &IES_5GHZ[..]].into_iter().enumerate() {
        put16(&mut out, p + 4 + index * 4, at as u16);
        put16(&mut out, p + 6 + index * 4, ies.len() as u16);
        out[buf + at..buf + at + ies.len()].copy_from_slice(ies);
        at += ies.len();
    }
    put16(&mut out, p + 12, at as u16);
    put16(&mut out, p + 14, 0);
    if !passive {
        let names: Vec<&[u8]> = if ssids.is_empty() { vec![&[][..]] } else { ssids.iter().take(20).copied().collect() };
        for (i, name) in names.iter().enumerate() {
            let e = tail + TAIL_SSIDS + i * 34;
            let len = name.len().min(32);
            out[e] = 0;
            out[e + 1] = len as u8;
            out[e + 2..e + 2 + len].copy_from_slice(&name[..len]);
        }
    }
    out
}

// --- scheduler ----------------------------------------------------------------------

/// A scheduler byte-count entry (`iwl_txq_gen1_update_byte_cnt_tbl`): frame
/// length plus CRC and delimiter, the station in the top nibble.
#[must_use]
pub const fn byte_count_entry(frame_len: u16, sta_id: u8) -> u16 {
    (frame_len + 4 + 4) | ((sta_id as u16) << 12)
}

/// Bytes of the scheduler's byte-count tables for `queues` queues
/// (`iwlagn_scd_bc_tbl`: 256 + 64 entries of 16 bits each).
#[must_use]
pub const fn bc_tables_bytes(queues: usize) -> usize {
    queues * (256 + 64) * 2
}

/// Dwords of scheduler SRAM the driver clears at `tx_start`
/// (`SCD_TRANS_TBL_OFFSET_QUEUE(nq)` minus the context lower bound, in dwords).
#[must_use]
pub const fn scd_clear_dwords(queues: u32) -> u32 {
    (((0x7E0 + queues * 2) & 0xFFFC) - 0x600) / 4
}

/// Value of `SCD_QUEUE_CTX_REG2` for a queue with `limit` frames
/// (`SCD_QUEUE_CTX_REG2_VAL(WIN_SIZE, limit) | ..(FRAME_LIMIT, limit)`).
#[must_use]
pub const fn scd_ctx_reg2(limit: u32) -> u32 {
    (limit & 0x7F) | ((limit & 0x7F) << 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phy_config_words() {
        // PHY_SKU 0x330018 of the 9000 image: tx/rx chains 3, radio type 0,
        // step 2, dash 1.
        assert_eq!(phy_config(0x0033_0018, 3, 3), 0x0033_0018);
        assert_eq!(phy_config(0x0033_0018, 1, 3) >> 16 & 0xff, 0x31);
        assert_eq!(radio_cfg(0x0033_0018), (0, 2, 1));
        let (value, mask) = nic_config(0x0000_0141, 0x0033_0018, false);
        assert_eq!(value, 1 | (2 << 14) | (1 << 12));
        assert_eq!(mask & 0x200, 0);
        assert_eq!(phy_cfg_cmd(7, 8, 9), [7, 0, 0, 0, 8, 0, 0, 0, 9, 0, 0, 0]);
    }

    #[test]
    fn phy_db_roundtrip() {
        let mut db = PhyDb::default();
        let note = |kind: u16, data: &[u8]| {
            let mut v = alloc::vec::Vec::new();
            v.extend_from_slice(&kind.to_le_bytes());
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        db.set(&note(PHY_DB_CFG, &[1, 2, 3])).unwrap();
        db.set(&note(PHY_DB_CALIB_NCH, &[4])).unwrap();
        // the largest PAPD group arrives first and sizes the table
        db.set(&note(PHY_DB_CALIB_CHG_PAPD, &[2, 0, 9])).unwrap();
        db.set(&note(PHY_DB_CALIB_CHG_PAPD, &[0, 0, 7])).unwrap();
        db.set(&note(PHY_DB_CALIB_CHG_TXP, &[1, 0, 5, 5])).unwrap();
        assert!(db.set(&note(99, &[0])).is_err());
        assert!(db.set(&[1, 0, 9, 0, 1]).is_err());
        let cmds = db.commands();
        assert_eq!(cmds.len(), 2 + 2 + 1);
        assert_eq!(cmds[0], [1, 0, 3, 0, 1, 2, 3]);
        assert_eq!(&cmds[2][..4], &[4, 0, 3, 0]);
        assert_eq!(&cmds[3][..4], &[4, 0, 3, 0]);
        assert_eq!(&cmds[3][4..], &[2, 0, 9]);
        assert_eq!(&cmds[4][..4], &[5, 0, 4, 0]);
    }

    #[test]
    fn paging() {
        // The 9000 image: 241664 bytes of paging = 59 pages = 8 blocks, 3 pages in the last.
        assert_eq!(paging_layout(241_664), Some((8, 3)));
        assert_eq!(paging_layout(0), None);
        let c = paging_cmd(8, 3, &[0x1000, 0x2000_0000, 0x1_0000_0000]);
        assert_eq!(c.len(), 144);
        assert_eq!(u32::from_le_bytes(c[0..4].try_into().unwrap()), 0x300 | 3);
        assert_eq!(u32::from_le_bytes(c[4..8].try_into().unwrap()), 15);
        assert_eq!(u32::from_le_bytes(c[8..12].try_into().unwrap()), 8);
        assert_eq!(u32::from_le_bytes(c[12..16].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(c[16..20].try_into().unwrap()), 0x2_0000);
        // the 36-bit address wraps the 32-bit word as Linux's does (addr >> 12 truncated)
        assert_eq!(u32::from_le_bytes(c[20..24].try_into().unwrap()), 0x10_0000);
    }

    #[test]
    fn contexts() {
        let wide = phy_ctx(0, 0, 1, Band::B5, 36, true, 3, rxchain_info(3, 2, 2));
        assert_eq!(wide.len(), 40);
        assert_eq!(&wide[16..24], &[36, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(u32::from_le_bytes(wide[24..28].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(wide[28..32].try_into().unwrap()), (3 << 1) | (2 << 10) | (2 << 12));
        let narrow = phy_ctx(0, 0, 1, Band::B2, 6, false, 3, 0);
        assert_eq!(narrow.len(), 36);
        assert_eq!(&narrow[16..20], &[1, 6, 0, 0]);
        let b = binding(0, 0, 0, 0, 1);
        assert_eq!(b.len(), 24);
        assert_eq!(u32::from_le_bytes(b[12..16].try_into().unwrap()), 0xffff_ffff);
        assert_eq!(u32::from_le_bytes(b[20..24].try_into().unwrap()), 0);
    }

    #[test]
    fn scd_queue_cfg_layout() {
        // the aux queue of iwl_mvm_add_aux_sta: queue 1, station 0, TID 8, MCAST FIFO 5
        let c = scd_queue_cfg(DQA_AUX_QUEUE, SCD_CFG_ENABLE_QUEUE, AUX_STA, TID_MGMT_QUEUE, TX_FIFO_MCAST, FRAME_LIMIT, 0);
        assert_eq!(c, [0, 0, 8, 1, 1, 0, 5, 64, 0, 0, 0, 0]);
        let d = scd_queue_cfg(DQA_MIN_DATA_QUEUE, SCD_CFG_ENABLE_QUEUE, AP_STA, 0, TX_FIFO_BE, FRAME_LIMIT, 0x123);
        assert_eq!(d, [0, 1, 0, 10, 1, 0, 1, 64, 0x23, 0x01, 0, 0]);
        let off = scd_queue_cfg(DQA_MIN_MGMT_QUEUE, SCD_CFG_DISABLE_QUEUE, AP_STA, TID_MGMT_QUEUE, 0, 0, 0);
        assert_eq!(off[3..5], [5, 0]);
    }

    #[test]
    fn add_sta_v10() {
        let s = Sta { id: 1, addr: [1, 2, 3, 4, 5, 6], aid: 7, queues: 0x420, flags_mask: 0x3c000, ..Sta::default() };
        let c = add_sta(&s);
        assert_eq!(c[16], 1);
        assert_eq!(&c[8..14], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(u32::from_le_bytes(c[24..28].try_into().unwrap()), 0x3c000);
        assert_eq!(&c[36..38], &[7, 0]);
        assert_eq!(u32::from_le_bytes(c[40..44].try_into().unwrap()), 0x420);
        let aux = add_sta(&Sta { id: 0, kind: 4, mac_id: MAC_INDEX_AUX, queues: 2, tid_disable: 0xffff, ..Sta::default() });
        assert_eq!(aux[35], 4);
        assert_eq!(&aux[2..4], &[0xff, 0xff]);
        assert_eq!(aux[4], 4);
    }

    #[test]
    fn tx_cmd_v6() {
        let mut frame = alloc::vec![0u8; 26 + 10];
        frame[0] = 0x88; // QoS data
        let t = TxFrame { sta_id: 1, rate_n_flags: legacy_rate_v1(24, 1), flags: txf::ACK, tid: 0, pm_timeout: 0, data_retry: 15 };
        let d = tx_device_cmd(0x0a05, &frame, 26, &t);
        // header 4 + tx cmd 56 + 26 + 2 pad + 10
        assert_eq!(d.len(), 4 + 56 + 26 + 2 + 10);
        assert_eq!(&d[..4], &[0x1c, 0, 0x05, 0x0a]);
        assert_eq!(u16::from_le_bytes([d[4], d[5]]), 36);
        assert_eq!(u16::from_le_bytes([d[6], d[7]]), (13 << 8) | (1 << 13));
        let flags = u32::from_le_bytes(d[8..12].try_into().unwrap());
        assert_eq!(flags, txf::ACK | txf::MH_PAD);
        assert_eq!(u32::from_le_bytes(d[16..20].try_into().unwrap()), 5 | (1 << 14));
        assert_eq!(d[20], 1);
        assert_eq!(u32::from_le_bytes(d[44..48].try_into().unwrap()), 0xFFFF_FFFF);
        assert_eq!(&d[53..56], &[60, 15, 0]);
        assert_eq!(TX_DRAM_PTR_AT, 48);
        assert_eq!(&d[60..62], &[0x88, 0]);
        assert_eq!(legacy_rate_v1(2, 2), 10 | (1 << 9) | (2 << 14));
    }

    #[test]
    fn tx_response() {
        let mut d = [0u8; 44];
        d[0] = 1;
        d[3] = 2;
        d[36..38].copy_from_slice(&1u16.to_le_bytes());
        d[40..44].copy_from_slice(&0x1234u32.to_le_bytes());
        let r = parse_tx_resp(&d).unwrap();
        assert_eq!((r.frame_count, r.failure_frame, r.status, r.ssn), (1, 2, 1, 0x1234));
        assert!(parse_tx_resp(&d[..40]).is_none());
    }

    #[test]
    fn scan_old_api() {
        let c = scan_config_v1(3, 3, [2, 0, 0, 0, 0, 9], 0, &[1, 6, 36], 52);
        assert_eq!(c.len(), 36 + 52);
        assert_eq!(u32::from_le_bytes(c[0..4].try_into().unwrap()) >> 26, 3);
        assert_eq!(&c[24..28], &[10, 110, 44, 90]);
        assert_eq!(&c[28..34], &[2, 0, 0, 0, 0, 9]);
        assert_eq!(&c[36..39], &[1, 6, 36]);
        assert_eq!(scan_req_len(52), 52 + 52 * 8 + 12 + 16 + 512 + 680);
        let r = scan_req_v8(52, 0, [2, 0, 0, 0, 0, 9], &[(Band::B2, 1), (Band::B5, 36)], &[], false, false);
        assert_eq!(r.len(), 1688);
        assert_eq!(u32::from_le_bytes(r[8..12].try_into().unwrap()), 6);
        assert_eq!(u16::from_le_bytes([r[12], r[13]]), (1 << 2) | (1 << 13));
        assert_eq!(r[16], 10);
        assert_eq!(u16::from_le_bytes([r[22], r[23]]), 300);
        assert_eq!(r[44], 110);
        assert_eq!(r[49], 2);
        assert_eq!(&r[52..60], &[1, 0, 0, 0, 1, 1, 0, 0]);
        assert_eq!(&r[60..68], &[1, 0, 0, 0, 36, 1, 0, 0]);
        let tail = 52 + 52 * 8;
        assert_eq!(&r[tail..tail + 4], &[0, 0, 1, 0]);
        // template: header length 26, band segments, SA ours
        assert_eq!(&r[tail + 12..tail + 16], &[0, 0, 26, 0]);
        assert_eq!(&r[tail + 16..tail + 20], &[26, 0, 16, 0]);
        assert_eq!(&r[tail + 20..tail + 24], &[42, 0, 10, 0]);
        assert_eq!(&r[tail + 24..tail + 28], &[52, 0, 0, 0]);
        let buf = tail + 28;
        assert_eq!(r[buf], 0x40);
        assert_eq!(&r[buf + 10..buf + 16], &[2, 0, 0, 0, 0, 9]);
        assert_eq!(&r[tail + 540..tail + 542], &[0, 0]);
        let d = scan_req_v8(52, 0, [0; 6], &[(Band::B2, 6)], &[b"Home"], false, true);
        assert_eq!(u16::from_le_bytes([d[12], d[13]]), (1 << 2) | (1 << 13) | (1 << 4));
        assert_eq!(u32::from_le_bytes(d[24..28].try_into().unwrap()), 120);
        assert_eq!(u32::from_le_bytes(d[32..36].try_into().unwrap()), 30);
        assert_eq!(&d[tail + 540..tail + 546], &[0, 4, b'H', b'o', b'm', b'e']);
        let p = scan_req_v8(52, 0, [0; 6], &[(Band::B2, 6)], &[], true, false);
        assert_eq!(u16::from_le_bytes([p[12], p[13]]) & (1 << 3), 1 << 3);
        assert_eq!(&p[52..56], &[0, 0, 0, 0]);
    }

    #[test]
    fn mcc_answers() {
        // v4: 20 bytes of head, then the channels
        let mut v4 = alloc::vec![0u8; 20 + 20];
        v4[0] = 1;
        v4[4..6].copy_from_slice(&0x5a5au16.to_le_bytes());
        v4[12] = 3;
        v4[16] = 5;
        v4[20..24].copy_from_slice(&0x21u32.to_le_bytes());
        let m = parse_mcc_old(&v4).unwrap();
        assert_eq!((m.status, m.mcc, m.source, m.channels.len()), (1, [0x5a, 0x5a], 3, 5));
        assert_eq!(m.channels[0], 0x21);
        // v3: 16 bytes of head
        let mut v3 = alloc::vec![0u8; 16 + 4];
        v3[7] = 5;
        v3[12] = 1;
        let m = parse_mcc_old(&v3).unwrap();
        assert_eq!((m.source, m.channels.len()), (5, 1));
        assert!(parse_mcc_old(&[0u8; 18]).is_none());
    }

    #[test]
    fn quota() {
        let q = time_quota(0, 0);
        assert_eq!(u32::from_le_bytes(q[4..8].try_into().unwrap()), 128);
        assert_eq!(u32::from_le_bytes(q[16..20].try_into().unwrap()), 0xffff_ffff);
        assert_eq!(u32::from_le_bytes(q[20..24].try_into().unwrap()), 0);
    }

    #[test]
    fn scheduler() {
        assert_eq!(byte_count_entry(100, 1), 108 | 0x1000);
        assert_eq!(bc_tables_bytes(31), 31 * 640);
        assert_eq!(scd_clear_dwords(31), (0x81C - 0x600) / 4);
        assert_eq!(scd_ctx_reg2(64), 64 | (64 << 16));
    }
}
