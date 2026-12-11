//! The MVM side of Intel Wi-Fi: what the driver tells the running firmware
//! (Linux `mvm/fw.c` `iwl_mvm_up`, `mac-ctxt.c`, `phy-ctxt.c`, `sta.c`,
//! `scan.c`, `tx.c`, `rxmq.c`). Layouts come from `iwlwifi::cmd` and
//! `iwlwifi::scan`; this file is the order of things.
//!
//! One MAC context (id 0, a BSS station), one PHY context (id 0) bound to it
//! when joining, one station (id 0, the access point) with two firmware TX
//! queues — management frames (TID 15) and data (TID 0) — and its keys.

use alloc::string::String;
use alloc::vec::Vec;

use iwlwifi::cmd::{self, Band as FwBand};
use iwlwifi::fw::capa;
use wifi::radio::{BssConf, Channel, Cipher, Key, RxInfo, ScanRequest};

use super::trans::TxQueue;
use super::{Card, log};

/// TX queue entries of the station queues and their buffer size.
const STA_QUEUE_SIZE: u16 = 64;
const STA_QUEUE_BUF: usize = 2560;
/// Station id of the access point.
pub(super) const AP_STA: u8 = 0;

pub(super) fn fw_band(channel: Channel) -> FwBand {
    if channel.is_5ghz() { FwBand::B5 } else { FwBand::B2 }
}

pub(super) fn channel_of(number: u8) -> Channel {
    Channel::new(number)
}

impl Card {
    /// Everything between `ALIVE` and a usable radio (`iwl_run_unified_mvm_ucode`
    /// + `iwl_mvm_up`), in Linux order, minus what a station on 20 MHz with
    /// default regulatory tables does not need (SAR, PPAG, thermal, LEDs).
    pub(super) fn mvm_up(&mut self) -> Result<(), String> {
        // Unified image: NVM from the OTP, then the init flow completes.
        self.send(cmd::SYSTEM_GROUP, cmd::INIT_EXTENDED_CFG_CMD, &cmd::init_extended_cfg())?;
        self.send(cmd::REGULATORY_AND_NVM_GROUP, cmd::NVM_ACCESS_COMPLETE, &cmd::word(0))?;
        if self.wait_notification(0, cmd::INIT_COMPLETE_NOTIF, 2_000).is_none() {
            return Err(String::from("no INIT_COMPLETE_NOTIF after NVM access"));
        }
        let info = self.send(cmd::REGULATORY_AND_NVM_GROUP, cmd::NVM_GET_INFO, &cmd::word(0))?;
        let nvm = cmd::parse_nvm_info(&info).ok_or("NVM_GET_INFO answer too short")?;
        self.read_mac_address();
        let phy_sku = self.image_info.as_ref().map_or(0, |i| i.phy_sku);
        let fw_tx = (phy_sku >> 16) & 0xF;
        let fw_rx = (phy_sku >> 20) & 0xF;
        self.tx_ant = pick_ant(fw_tx, nvm.tx_chains);
        self.rx_ant = pick_ant(fw_rx, nvm.rx_chains);
        log!(
            "NVM {:#x}: sku {:#x}{}{}{}, antennas tx {:#x} rx {:#x}, LAR {}, address {}",
            nvm.nvm_version,
            nvm.mac_sku,
            if nvm.mac_sku & cmd::sku::BAND_5_2 != 0 { " 5GHz" } else { "" },
            if nvm.mac_sku & cmd::sku::BAND_6 != 0 { " 6GHz" } else { "" },
            if nvm.mac_sku & cmd::sku::AX_ENABLED != 0 { " 11ax" } else { "" },
            self.tx_ant,
            self.rx_ant,
            if nvm.lar_enabled { "on" } else { "off" },
            crate::net::eth::Display(self.mac)
        );
        self.channels = nvm.channels.clone();
        self.nvm = Some(nvm);

        self.send(0, cmd::TX_ANT_CONFIGURATION_CMD, &cmd::tx_ant(self.tx_ant))?;
        self.send(0, cmd::BT_CONFIG, &cmd::bt_config())?;
        if self.has_capa(capa::SOC_LATENCY_SUPPORT) {
            let (ltr, low, xtal) = self.soc_params();
            self.send(cmd::SYSTEM_GROUP, cmd::SOC_CONFIGURATION_CMD, &cmd::soc_config(self.integrated, ltr, low, xtal))?;
        }
        if self.has_capa(capa::DQA_SUPPORT) {
            self.send(cmd::DATA_PATH_GROUP, cmd::DQA_ENABLE_CMD, &cmd::word(u32::from(iwlwifi::queue::CMD_QUEUE)))?;
        }
        self.send(0, cmd::POWER_TABLE_CMD, &cmd::device_power(false))?;
        if self.has_capa(capa::LAR_SUPPORT) {
            self.update_mcc(*b"ZZ", cmd::MCC_SOURCE_OLD_FW)?;
        }
        self.send(0, cmd::SCAN_CFG_CMD, &cmd::scan_config(self.tx_ant, self.rx_ant))?;
        // The station's MAC context: scans report against it.
        self.mac_ctx(cmd::ACTION_ADD, [0xff; 6], None)?;
        self.mac_added = true;
        Ok(())
    }

    pub(super) fn has_capa(&self, bit: u32) -> bool {
        self.image_info.as_ref().is_some_and(|i| i.has_capa(bit))
    }

    pub(super) fn version(&self, group: u8, opcode: u8, default: u8) -> u8 {
        self.image_info.as_ref().map_or(default, |i| i.cmd_version(group, opcode, default))
    }

    /// LTR delay code, low-latency crystal, crystal latency of this part
    /// (`iwl_cfg_trans_params` of Linux).
    fn soc_params(&self) -> (u32, bool, u32) {
        match self.model.device {
            0x02F0 | 0x06F0 => (1, false, 500),
            0x34F0 | 0x3DF0 | 0x4DF0 => (3, false, 1820),
            0xA0F0 | 0x43F0 => (2, true, 12_000),
            0x51F0 | 0x51F1 | 0x54F0 | 0x7A70 => (2, true, 12_000),
            0x7AF0 | 0x7F70 => (1, false, 500),
            _ => (0, false, 0),
        }
    }

    /// The address from the CSR straps, else the OTP (`iwl_set_hw_address_from_csr`).
    pub(super) fn read_mac_address(&mut self) {
        let Some(base) = self.family.mac_addr_csr() else { return };
        let flip = |w0: u32, w1: u32| {
            let a = w0.to_le_bytes();
            let b = w1.to_le_bytes();
            [a[3], a[2], a[1], a[0], b[1], b[0]]
        };
        let valid = |m: &[u8; 6]| m != &[0; 6] && m != &[0xff; 6] && m[0] & 1 == 0;
        let strap = flip(self.regs.r32(base + 8), self.regs.r32(base + 12));
        self.mac = if valid(&strap) { strap } else { flip(self.regs.r32(base), self.regs.r32(base + 4)) };
        if !valid(&self.mac) {
            log!("no valid address in the straps or the OTP; using a local one");
            self.mac = [0x02, 0x86, 0x80, (self.model.device >> 8) as u8, self.model.device as u8, 0x01];
        }
    }

    /// Regulatory domain (LAR): the firmware answers with the channel flags.
    pub(super) fn update_mcc(&mut self, alpha2: [u8; 2], source: u8) -> Result<(), String> {
        let answer = self.send(0, cmd::MCC_UPDATE_CMD, &cmd::mcc_update(alpha2, source))?;
        let ver = self.image_info.as_ref().map_or(0, |i| {
            i.versions.iter().find(|v| v.cmd == cmd::MCC_UPDATE_CMD && v.group <= 1).map_or(0, |v| v.notif_ver)
        });
        if let Some(mcc) = cmd::parse_mcc(&answer, ver) {
            log!(
                "regulatory domain {}{} (status {}, {} channels)",
                char::from(mcc.mcc[0]),
                char::from(mcc.mcc[1]),
                mcc.status,
                mcc.channels.len()
            );
            if !mcc.channels.is_empty() {
                self.channels = mcc.channels;
            }
        }
        Ok(())
    }

    // -- contexts ----------------------------------------------------------------

    /// `MAC_CONTEXT_CMD` for our station.
    pub(super) fn mac_ctx(&mut self, action: u32, bssid: [u8; 6], bss: Option<(&BssConf, u16, bool)>) -> Result<(), String> {
        let (band5, rates, qos, ht, beacon_int, aid, assoc) = match bss {
            Some((conf, aid, assoc)) => (conf.channel.is_5ghz(), conf.basic_rates.clone(), conf.qos, conf.ht, conf.beacon_interval, aid, assoc),
            None => (false, Vec::new(), false, false, 100, 0, false),
        };
        let (cck, ofdm) = ack_rates(band5, &rates);
        let m = cmd::MacCtx {
            id: 0,
            color: 0,
            action,
            addr: self.mac,
            bssid,
            cck_rates: cck,
            ofdm_rates: ofdm,
            short_preamble: true,
            short_slot: band5 || ht,
            qos,
            ht,
            he: false,
            edca: cmd::EDCA_DEFAULT,
            sta: cmd::StaData {
                assoc,
                beacon_int: u32::from(beacon_int),
                dtim_period: 1,
                listen_interval: 10,
                aid,
                ..cmd::StaData::default()
            },
        };
        self.send(0, cmd::MAC_CONTEXT_CMD, &cmd::mac_ctx(&m)).map(|_| ())
    }

    fn phy_ctx(&mut self, action: u32, channel: Channel) -> Result<(), String> {
        let ultra = self.has_capa(capa::ULTRA_HB_CHANNELS);
        let cdb = self.has_capa(capa::CDB_SUPPORT);
        let band = fw_band(channel);
        let payload = cmd::phy_ctx(0, 0, action, band, channel.number, ultra, cmd::lmac_id(cdb, band), self.rx_ant);
        self.send(0, cmd::PHY_CONTEXT_CMD, &payload).map(|_| ())
    }

    fn binding(&mut self, action: u32, channel: Channel) -> Result<(), String> {
        let cdb = self.has_capa(capa::CDB_SUPPORT);
        let payload = cmd::binding(0, 0, 0, 0, action, cmd::lmac_id(cdb, fw_band(channel)));
        self.send(0, cmd::BINDING_CONTEXT_CMD, &payload).map(|_| ())
    }

    fn add_sta(&mut self, modify: bool, bssid: [u8; 6], aid: u16, ht: bool) -> Result<(), String> {
        let mut flags = 0;
        let mut mask = 0;
        if modify {
            mask = cmd::sta::FLG_FAT_EN_MSK | cmd::sta::FLG_MIMO_EN_MSK | cmd::sta::FLG_MAX_AGG_SIZE_MSK | cmd::sta::FLG_AGG_MPDU_DENS_MSK;
            if ht {
                // One stream, 20 MHz: zeros in those fields; aggregation size 8K.
                flags = 0;
            }
        }
        let answer = self.send(0, cmd::ADD_STA, &cmd::add_sta(modify, AP_STA, 0, 0, bssid, flags, mask, aid))?;
        match cmd::add_sta_status(&answer) {
            Some(cmd::sta::ADD_STA_SUCCESS) => Ok(()),
            other => Err(alloc::format!("ADD_STA refused: {other:?}")),
        }
    }

    /// Allocate a firmware TX queue for the AP station (`iwl_txq_dyn_alloc`).
    fn alloc_queue(&mut self, tid: u8) -> Result<TxQueue, String> {
        let mut q = TxQueue::new(STA_QUEUE_SIZE, STA_QUEUE_BUF, self.ax210).map_err(String::from)?;
        let cb = iwlwifi::queue::tfd_queue_cb_size(usize::from(STA_QUEUE_SIZE));
        let answer = self.send(
            cmd::DATA_PATH_GROUP,
            cmd::SCD_QUEUE_CONFIG_CMD,
            &cmd::scd_queue_add(1 << AP_STA, tid, cb, q.bc.phys, q.tfd_phys()),
        )?;
        let (id, write) = cmd::parse_queue_rsp(&answer).ok_or("queue answer too short")?;
        q.id = id;
        q.write = write & (STA_QUEUE_SIZE - 1);
        q.read = q.write;
        Ok(q)
    }

    /// Join state from the station (`wifi::radio::Join`).
    pub(super) fn join_auth(&mut self, conf: &BssConf) -> Result<(), String> {
        if self.gen1 {
            return self.join_auth1(conf);
        }
        if self.bss.is_some() {
            self.leave();
        }
        let channel = conf.channel;
        self.phy_ctx(cmd::ACTION_ADD, channel)?;
        self.binding(cmd::ACTION_ADD, channel)?;
        self.bound = Some(channel);
        self.mac_ctx(cmd::ACTION_MODIFY, conf.bssid, Some((conf, 0, false)))?;
        self.add_sta(false, conf.bssid, 0, false)?;
        self.sta_added = true;
        let mgmt = self.alloc_queue(cmd::MGMT_TID)?;
        let data = self.alloc_queue(0)?;
        log!("joining {}: channel {}, queues mgmt {} data {}", mac_text(conf.bssid), channel.number, mgmt.id, data.id);
        self.queues = [Some(mgmt), Some(data)];
        self.bss = Some(conf.clone());
        // Stay on the channel for the exchange (`iwl_mvm_schedule_session_protection`).
        self.send(cmd::MAC_CONF_GROUP, cmd::SESSION_PROTECTION_CMD, &cmd::session_protection(0, 0, cmd::ACTION_ADD, 1000))?;
        match self.wait_notification(cmd::MAC_CONF_GROUP, cmd::SESSION_PROTECTION_NOTIF, 600) {
            Some(p) if p.data.len() >= 12 => {
                let status = u32::from_le_bytes([p.data[4], p.data[5], p.data[6], p.data[7]]);
                if status != 1 {
                    log!("session protection status {status}");
                }
            }
            _ => log!("no session protection notification in 600 ms; sending anyway"),
        }
        Ok(())
    }

    pub(super) fn join_assoc(&mut self, conf: &BssConf, aid: u16, authorized: bool) -> Result<(), String> {
        if self.gen1 {
            return self.join_assoc1(conf, aid, authorized);
        }
        if self.bss.is_none() {
            self.join_auth(conf)?;
        }
        if self.aid != aid {
            self.mac_ctx(cmd::ACTION_MODIFY, conf.bssid, Some((conf, aid, true)))?;
            self.add_sta(true, conf.bssid, aid, conf.ht)?;
            let _ = self.send(cmd::MAC_CONF_GROUP, cmd::SESSION_PROTECTION_CMD, &cmd::session_protection(0, 0, cmd::ACTION_REMOVE, 0));
            // Firmware rate scaling for data (`rs_fw_rate_init`).
            let mut rates: Vec<u8> = conf.basic_rates.clone();
            rates.extend_from_slice(if conf.channel.is_5ghz() { &[12, 18, 24, 36, 48, 72, 96, 108] } else { &[2, 4, 11, 22, 12, 18, 24, 36, 48, 72, 96, 108] });
            let chains = (self.tx_ant & 3) as u8;
            if self.version(cmd::DATA_PATH_GROUP, cmd::TLC_MNG_CONFIG_CMD, 0) >= 4 {
                match self.send(cmd::DATA_PATH_GROUP, cmd::TLC_MNG_CONFIG_CMD, &cmd::tlc_config(AP_STA, conf.ht, chains.max(1), cmd::tlc_rates(&rates))) {
                    Ok(_) => self.tlc = true,
                    Err(e) => log!("rate scaling not configured ({e}); data at a fixed rate"),
                }
            }
            self.aid = aid;
            log!("associated, AID {aid}{}", if conf.ht { ", 802.11n" } else { "" });
        }
        self.authorized = authorized;
        Ok(())
    }

    /// Back to no access point: keys, queues, station, binding, PHY context.
    pub(super) fn leave(&mut self) {
        if self.gen1 {
            return self.leave1();
        }
        if self.sta_added {
            self.clear_keys_fw();
            for tid in [cmd::MGMT_TID, 0] {
                let _ = self.send(cmd::DATA_PATH_GROUP, cmd::SCD_QUEUE_CONFIG_CMD, &cmd::scd_queue_remove(1 << AP_STA, tid));
            }
            let _ = self.send(0, cmd::REMOVE_STA, &cmd::remove_sta(AP_STA));
            self.sta_added = false;
        }
        self.queues = [None, None];
        if let Some(channel) = self.bound.take() {
            let _ = self.binding(cmd::ACTION_REMOVE, channel);
            let _ = self.phy_ctx(cmd::ACTION_REMOVE, channel);
        }
        if self.mac_added {
            let _ = self.mac_ctx(cmd::ACTION_MODIFY, [0xff; 6], None);
        }
        self.bss = None;
        self.aid = 0;
        self.authorized = false;
        self.tlc = false;
    }

    // -- keys -------------------------------------------------------------------

    pub(super) fn set_key_fw(&mut self, key: &Key<'_>) -> Result<(), String> {
        if self.gen1 {
            // The old firmware's key command has its own layout and its own
            // TX security fields; the station encrypts in software instead.
            return Err(String::from("unsupported"));
        }
        if key.cipher != Cipher::Ccmp || key.key.len() != 16 || !self.sta_added {
            return Err(String::from("unsupported"));
        }
        let mut k = [0u8; 16];
        k.copy_from_slice(key.key);
        let offset = if key.pairwise { 0 } else { 1 + (key.index & 3) };
        let payload = cmd::add_sta_key_ccmp(AP_STA, &k, key.index, !key.pairwise, offset, 0);
        let answer = self.send(0, cmd::ADD_STA_KEY, &payload)?;
        match cmd::add_sta_status(&answer) {
            Some(cmd::sta::ADD_STA_SUCCESS) => {
                self.keys |= 1 << offset;
                Ok(())
            }
            other => Err(alloc::format!("ADD_STA_KEY refused: {other:?}")),
        }
    }

    pub(super) fn clear_keys_fw(&mut self) {
        if self.gen1 {
            return;
        }
        for offset in 0..5u8 {
            if self.keys & (1 << offset) == 0 {
                continue;
            }
            let mut payload = cmd::add_sta_key_ccmp(AP_STA, &[0; 16], offset.saturating_sub(1), offset != 0, offset, 0);
            let flags = u16::from_le_bytes([payload[2], payload[3]]) | cmd::key::NOT_VALID;
            payload[2..4].copy_from_slice(&flags.to_le_bytes());
            let _ = self.send(0, cmd::ADD_STA_KEY, &payload);
        }
        self.keys = 0;
    }

    // -- scan ---------------------------------------------------------------------

    pub(super) fn start_scan(&mut self, req: &ScanRequest) -> Result<(), String> {
        if self.gen1 {
            return self.start_scan1(req);
        }
        let version = self.version(0, cmd::SCAN_REQ_UMAC, 15);
        if !(14..=17).contains(&version) {
            return Err(alloc::format!("scan request version {version} is not one this driver writes"));
        }
        let allowed = &self.channels;
        let mut channels = Vec::new();
        let mut passive_all = true;
        for &(ch, passive) in &req.channels {
            // Skip what the firmware's regulatory table forbids.
            let index = iwlwifi::cmd::NVM_CHANNELS_UHB.iter().take(iwlwifi::cmd::NVM_EXT).position(|&n| n == ch.number);
            let ok = index.is_none_or(|i| allowed.get(i).is_none_or(|f| f & cmd::chan::VALID != 0));
            if ok {
                channels.push((fw_band(ch), ch.number));
                passive_all &= passive;
            }
        }
        if channels.is_empty() {
            return Err(String::from("no channel to scan"));
        }
        let ssids: Vec<&[u8]> = if req.ssid.is_empty() { Vec::new() } else { alloc::vec![&req.ssid[..]] };
        let request = iwlwifi::scan::request(version, 0, self.mac, &channels, &ssids, passive_all, self.aid != 0);
        self.scan_done = false;
        self.send(0, cmd::SCAN_REQ_UMAC, &request)?;
        self.scanning = true;
        Ok(())
    }

    /// Notifications the radio acts on by itself.
    pub(super) fn handle_notifications(&mut self) {
        while let Some(p) = self.notifications.pop_front() {
            if p.is(0, cmd::SCAN_COMPLETE_UMAC) {
                if let Some((_uid, status)) = cmd::parse_scan_complete(&p.data) {
                    if status != 1 {
                        log!("scan ended with status {status}");
                    } else if self.gen1 {
                        log!("scan complete: {} frames received so far, {} dropped", self.counters.rx, self.counters.rx_dropped);
                    }
                }
                self.scanning = false;
                self.scan_done = true;
            } else if p.is(cmd::MAC_CONF_GROUP, cmd::MISSED_BEACONS_NOTIF) || p.is(0, cmd::MISSED_BEACONS_NOTIFICATION) {
                self.counters.missed_beacons += 1;
            }
        }
    }

    // -- data path -------------------------------------------------------------------

    /// Send one 802.11 frame through the station's queues.
    pub(super) fn tx_frame(&mut self, frame: &[u8], robust: bool, hw_key: bool) -> Result<(), wifi::radio::RadioError> {
        use wifi::radio::RadioError;
        if self.gen1 {
            return self.tx_frame1(frame, robust, hw_key);
        }
        if frame.len() < 24 {
            return Err(RadioError::Failed("frame too short"));
        }
        let fc = u16::from_le_bytes([frame[0], frame[1]]);
        let data = (fc >> 2) & 3 == 2;
        let qi = usize::from(data);
        let ax210 = self.ax210;
        let band5 = self.bss.as_ref().is_some_and(|b| b.channel.is_5ghz());
        let ant = if self.tx_ant & 1 != 0 { 1 } else { self.tx_ant & 3 };
        let mut flags = 0;
        let mut rate = 0;
        if !hw_key {
            flags |= cmd::TX_FLAGS_ENCRYPT_DIS;
        }
        let host_rate = !data || robust || !self.authorized || !self.tlc;
        if host_rate {
            if ax210 && (!data || robust) {
                // AX210: the firmware picks the rate of management frames.
                flags |= cmd::TX_FLAGS_HIGH_PRI;
            } else {
                flags |= cmd::TX_FLAGS_CMD_RATE;
                // Lowest basic: 1 Mbps CCK on 2.4 GHz, 6 Mbps OFDM on 5 GHz;
                // data without rate scaling at 24 Mbps OFDM.
                rate = if !data || robust { cmd::legacy_rate(!band5, 0, ant) } else { cmd::legacy_rate(false, 4, ant) };
            }
        }
        let mh = cmd::mac_header_len(frame);
        let Some(q) = self.queues[qi].as_mut() else { return Err(RadioError::Busy) };
        if !q.has_room() {
            return Err(RadioError::Busy);
        }
        let seq = iwlwifi::queue::sequence(q.id, q.write);
        let bytes = cmd::tx_device_cmd(ax210, seq, frame, mh, flags, rate);
        let count = frame.len() as u16;
        q.push(&bytes, count, ax210).map_err(|_| RadioError::Busy)?;
        let (id, write) = (q.id, q.write);
        self.kick(id, write);
        self.counters.tx += 1;
        Ok(())
    }

    /// A TX response: count failures, reclaim the queue to the SSN.
    pub(super) fn on_tx_resp(&mut self, p: &super::trans::Packet) {
        if self.gen1 {
            return self.on_tx_resp1(p);
        }
        let Some(resp) = cmd::parse_tx_resp(&p.data) else { return };
        let status = resp.status & 0xff;
        if status != cmd::TX_STATUS_SUCCESS && status != cmd::TX_STATUS_DIRECT_DONE {
            self.counters.tx_failed += 1;
        }
        let queue = (p.sequence >> 8) & 0x1f;
        for q in self.queues.iter_mut().flatten() {
            if q.id == queue {
                q.reclaim_to(resp.ssn as u16);
            }
        }
    }

    /// The next received 802.11 frame, decrypted CCMP made plain.
    pub(super) fn rx_frame(&mut self, buf: &mut [u8]) -> Option<RxInfo> {
        while let Some(data) = self.frames.pop_front() {
            let Some(desc) = cmd::parse_rx_mpdu(&data, self.ax210) else { continue };
            if !desc.good() {
                self.counters.rx_bad += 1;
                continue;
            }
            let Some(mut frame) = desc.frame(&data) else { continue };
            let mut decrypted = false;
            if frame.len() >= 24 && frame[1] & 0x40 != 0 {
                let sec = desc.status & cmd::rx::SEC_MASK;
                if sec == cmd::rx::SEC_CCM && desc.status & cmd::rx::DECRYPTED != 0 {
                    if desc.status & cmd::rx::MIC_OK == 0 {
                        self.counters.rx_bad += 1;
                        continue;
                    }
                    // The card left the 8-byte CCMP header; the contract
                    // wants it gone and the protected bit clear.
                    let hdr = cmd::mac_header_len(&frame);
                    if frame.len() < hdr + 8 {
                        continue;
                    }
                    frame.drain(hdr..hdr + 8);
                    frame[1] &= !0x40;
                    decrypted = true;
                }
            }
            let len = frame.len().min(buf.len());
            buf[..len].copy_from_slice(&frame[..len]);
            let channel = if desc.channel != 0 { channel_of(desc.channel) } else { self.bss.as_ref().map_or(Channel::new(1), |b| b.channel) };
            return Some(RxInfo { len, signal_dbm: desc.signal_dbm(), channel, decrypted });
        }
        None
    }

    /// Bands of the card.
    pub(super) fn bands(&self) -> (bool, bool) {
        let sku = self.nvm.as_ref().map_or(cmd::sku::BAND_2_4, |n| n.mac_sku);
        (sku & cmd::sku::BAND_2_4 != 0 || sku == 0, sku & cmd::sku::BAND_5_2 != 0)
    }
}

/// Valid antennas: the firmware's mask limited by the NVM's (`iwl_mvm_get_valid_*_ant`).
pub(super) fn pick_ant(fw: u32, nvm: u32) -> u32 {
    let both = if nvm != 0 { fw & nvm } else { fw };
    if both == 0 { 1 } else { both }
}

/// ACK rates for the MAC context (`iwl_mvm_ack_rates`, simplified): CCK
/// 1/2/5.5/11 on 2.4 GHz and the mandatory OFDM 6/12/24 — plus any basic
/// rate the network names.
fn ack_rates(band5: bool, basic: &[u8]) -> (u32, u32) {
    let mut cck = if band5 { 0 } else { 0xF };
    let mut ofdm = (1 << 0) | (1 << 2) | (1 << 4);
    for r in basic {
        match r & 0x7f {
            2 if !band5 => cck |= 1,
            4 if !band5 => cck |= 2,
            11 if !band5 => cck |= 4,
            22 if !band5 => cck |= 8,
            12 => ofdm |= 1 << 0,
            18 => ofdm |= 1 << 1,
            24 => ofdm |= 1 << 2,
            36 => ofdm |= 1 << 3,
            48 => ofdm |= 1 << 4,
            72 => ofdm |= 1 << 5,
            96 => ofdm |= 1 << 6,
            108 => ofdm |= 1 << 7,
            _ => {}
        }
    }
    (cck, ofdm)
}

pub(super) fn mac_text(m: [u8; 6]) -> String {
    alloc::format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
}
