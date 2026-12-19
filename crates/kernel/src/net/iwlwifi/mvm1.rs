//! The MVM side of a gen1 card (7000/8000/9000 families; the 9560 of the
//! ThinkPad P52): what the driver tells this firmware, in the order of Linux
//! `mvm/fw.c` (`iwl_run_init_mvm_ucode`, `iwl_mvm_load_rt_fw`, `iwl_mvm_up`),
//! `phy-ctxt.c`, `binding.c`, `sta.c`, `scan.c`, `tx.c`. Layouts come from
//! `iwlwifi::gen1` (host-tested); this file is the order of things and the
//! log lines the owner sends back when it does not work.
//!
//! What is simpler than Linux: no NVM read (antennas from the firmware's PHY
//! SKU, channels from the regulatory answer), CCMP in software (the firmware
//! gets frames that are already protected), one fixed legacy TX rate (no
//! `LQ_CMD` rate scaling), no time events or session protection, no Smart FIFO
//! or thermal setup. Each of those is a line in the log when it matters.

use alloc::string::String;
use alloc::vec::Vec;

use iwlwifi::cmd::{self, Band};
use iwlwifi::fw::{self, Image, capa};
use iwlwifi::gen1;
use iwlwifi::scan as scan_old;
use wifi::radio::{BssConf, Channel, RadioError, ScanRequest};

use super::mvm::{channel_of, fw_band, pick_ant};
use super::trans::{ImageInfo, Mem};
use super::trans1::{DATA_WINDOW, Gen1};
use super::{Card, log};

/// Station queues: management and non-QoS frames, data (`DQA_MIN_MGMT_QUEUE`,
/// `DQA_MIN_DATA_QUEUE`).
const MGMT_Q: u16 = gen1::DQA_MIN_MGMT_QUEUE;
const DATA_Q: u16 = gen1::DQA_MIN_DATA_QUEUE;
/// `IWL_UCODE_TLV_API_ADAPTIVE_DWELL_V2` — the scan request layout we write.
const API_ADAPTIVE_DWELL_V2: u32 = 42;
/// `CSR_HW_IF_CONFIG_REG` type of the INIT calibration the file asks for.
const UCODE_INIT: usize = 1;
const UCODE_REGULAR: usize = 0;

impl Card {
    /// Boot a gen1 card: the INIT image first (calibration), then the runtime
    /// image, configured up to a usable radio.
    pub(super) fn boot_gen1(&mut self, file: &[u8]) -> Result<(), String> {
        let image = fw::parse(file).map_err(|e| alloc::format!("firmware file: {e}"))?;
        self.g1 = Gen1::new();
        self.g1.scan_slots = if image.n_scan_channels == 0 { 52 } else { image.n_scan_channels as usize };
        self.image_info = Some(ImageInfo {
            human: String::from(image.human),
            api: image.api_version(),
            phy_sku: image.phy_sku,
            capa: image.capa,
            versions: image.cmd_versions.clone(),
            lmac_error: image.lmac_error_table,
            umac_error: image.umac_error_table,
            api_bits: image.api,
        });
        let fw_tx = (image.phy_sku >> 16) & 0xF;
        let fw_rx = (image.phy_sku >> 20) & 0xF;
        self.tx_ant = pick_ant(fw_tx, 0);
        self.rx_ant = pick_ant(fw_rx, 0);
        let phy_cfg = gen1::phy_config(image.phy_sku, self.tx_ant, self.rx_ant);
        log!(
            "gen1 firmware {} (API {}): {} runtime and {} INIT sections, {} scan channels, paging {} bytes, PHY SKU {:#x}",
            image.human,
            image.api_version(),
            image.runtime.len(),
            image.init.len(),
            image.n_scan_channels,
            image.paging_mem_size,
            image.phy_sku
        );
        log!(
            "capabilities {:08x?}, API flags {:08x?}; commands: ADD_STA v{}, MAC_CONTEXT v{}, PHY_CONTEXT v{}, SCAN_REQ_UMAC v{}, TX_CMD v{}",
            image.capa,
            image.api,
            image.cmd_version(1, cmd::ADD_STA, 0),
            image.cmd_version(1, cmd::MAC_CONTEXT_CMD, 0),
            image.cmd_version(1, cmd::PHY_CONTEXT_CMD, 0),
            image.cmd_version(1, cmd::SCAN_REQ_UMAC, 0),
            image.cmd_version(1, cmd::TX_CMD, 0)
        );
        if !image.has_api(API_ADAPTIVE_DWELL_V2) {
            return Err(String::from("this firmware does not have the adaptive-dwell-v2 scan request this driver writes"));
        }

        // INIT image: calibrations, results into the PHY database.
        if image.init.is_empty() {
            log!("no INIT image in the file: runtime image only");
        } else {
            log!("stage 1/2: INIT image (radio calibration)");
            self.start_fw1(&image.init, phy_cfg)?;
            let alive = self.wait_alive(None)?;
            self.tx_start1(alive.scd_base)?;
            self.send(0, cmd::TX_ANT_CONFIGURATION_CMD, &cmd::tx_ant(self.tx_ant))?;
            let calib = image.calib[UCODE_INIT];
            self.send(0, cmd::PHY_CONFIGURATION_CMD, &gen1::phy_cfg_cmd(phy_cfg, calib.flow_trigger, calib.event_trigger))?;
            match self.wait_notification(0, cmd::INIT_COMPLETE_NOTIF, 8_000) {
                Some(_) => log!("INIT calibration complete: {} PHY database commands to carry over", self.g1.phy_db.commands().len()),
                None => log!("no INIT_COMPLETE_NOTIF in 8 s; going on with what the calibration gave"),
            }
            self.stop_device1();
            // Nothing the INIT image said is of use to the runtime image.
            self.responses.clear();
            self.notifications.clear();
            self.frames.clear();
            self.alive = None;
            self.dead = false;
        }

        // Runtime image.
        log!("stage 2/2: runtime image");
        self.start_fw1(&image.runtime, phy_cfg)?;
        let alive = self.wait_alive(None)?;
        self.tx_start1(alive.scd_base)?;
        self.g1.running = true;
        self.init_paging(&image)?;
        self.mvm_up1(&image, phy_cfg)
    }

    /// `iwl_init_paging`: the paged part of the second CPU's image goes to
    /// host memory in blocks of 32 KiB, the firmware is told where.
    fn init_paging(&mut self, image: &Image<'_>) -> Result<(), String> {
        let Some((blocks, last)) = gen1::paging_layout(image.paging_mem_size) else { return Ok(()) };
        let (_, _, paging) = image.split();
        let (Some(css), Some(data)) = (paging.first().filter(|s| !s.is_separator()), paging.get(1).filter(|s| !s.is_separator())) else {
            return Err(String::from("paging: the CSS or the paging section is missing"));
        };
        if blocks > gen1::PAGING_BLOCKS - 1 || css.data.len() > gen1::PAGING_PAGE {
            return Err(String::from("paging: the image is larger than the command can name"));
        }
        let mut mems = Vec::new();
        let mut addrs = Vec::new();
        let first = Mem::with(css.data).map_err(String::from)?;
        addrs.push(first.phys);
        mems.push(first);
        let mut offset = 0usize;
        for idx in 1..=blocks {
            let remaining = data.data.len().saturating_sub(offset);
            let len = if idx == blocks {
                if remaining != last * gen1::PAGING_PAGE {
                    return Err(alloc::format!("paging: the last block has {remaining} bytes, expected {}", last * gen1::PAGING_PAGE));
                }
                remaining
            } else if remaining < gen1::PAGING_BLOCK {
                return Err(alloc::format!("paging: block {idx} has only {remaining} bytes"));
            } else {
                gen1::PAGING_BLOCK
            };
            let block = Mem::new(gen1::PAGING_BLOCK).map_err(String::from)?;
            block.bytes()[..len].copy_from_slice(&data.data[offset..offset + len]);
            addrs.push(block.phys);
            mems.push(block);
            offset += gen1::PAGING_BLOCK;
        }
        self.send(cmd::LONG_GROUP, gen1::FW_PAGING_BLOCK_CMD, &gen1::paging_cmd(blocks, last, &addrs))?;
        log!("paging: {} blocks of 32 KiB and the CSS told to the firmware", blocks);
        self.g1.paging = mems;
        Ok(())
    }

    /// `iwl_mvm_up` after the runtime image runs: antennas, the PHY database,
    /// coexistence, queues mode, the auxiliary station, power, regulatory
    /// domain, scan configuration, the station's MAC context.
    fn mvm_up1(&mut self, image: &Image<'_>, phy_cfg: u32) -> Result<(), String> {
        self.send(0, cmd::TX_ANT_CONFIGURATION_CMD, &cmd::tx_ant(self.tx_ant))?;
        let db = self.g1.phy_db.commands();
        for c in &db {
            self.send(0, gen1::PHY_DB_CMD, c)?;
        }
        let calib = image.calib[UCODE_REGULAR];
        self.send(0, cmd::PHY_CONFIGURATION_CMD, &gen1::phy_cfg_cmd(phy_cfg, calib.flow_trigger, calib.event_trigger))?;
        self.send(0, cmd::BT_CONFIG, &cmd::bt_config())?;
        if self.has_capa(capa::SOC_LATENCY_SUPPORT) {
            // iwl9560_trans_cfg: integrated, crystal latency 650 us, no LTR delay.
            let xtal = if self.integrated { 650 } else { 0 };
            self.send(cmd::SYSTEM_GROUP, cmd::SOC_CONFIGURATION_CMD, &cmd::soc_config(self.integrated, 0, false, xtal))?;
        }
        log!("PHY database ({} commands), PHY config, coexistence and SoC latency sent", db.len());
        if self.has_capa(capa::DQA_SUPPORT) {
            self.send(cmd::DATA_PATH_GROUP, cmd::DQA_ENABLE_CMD, &cmd::word(u32::from(iwlwifi::queue::CMD_QUEUE)))?;
        }
        self.add_aux_sta1()?;
        self.send(0, cmd::POWER_TABLE_CMD, &cmd::device_power(false))?;
        if self.has_capa(capa::LAR_SUPPORT) {
            if let Err(e) = self.update_mcc1(*b"ZZ") {
                log!("regulatory domain: {e}; using the channels every country allows");
                self.fallback_channels();
            }
        } else {
            self.fallback_channels();
        }
        self.read_mac_address();
        self.config_scan1()?;
        log!("address {}, antennas tx {:#x} rx {:#x}", super::mvm::mac_text(self.mac), self.tx_ant, self.rx_ant);
        // The station's MAC context: scans report against it.
        self.mac_ctx(cmd::ACTION_ADD, [0xff; 6], None)?;
        self.mac_added = true;
        Ok(())
    }

    /// `iwl_mvm_add_aux_sta` → `iwl_mvm_add_int_sta_with_queue`: the queue is
    /// mapped to its FIFO first (`SCD_QUEUE_CFG`), then the station that uses
    /// it is added. The 9560 asserted on this `ADD_STA` while the queue was
    /// only in the host's scheduler registers (14.12).
    fn add_aux_sta1(&mut self) -> Result<(), String> {
        self.alloc_queue1(gen1::DQA_AUX_QUEUE, 8, 256)?;
        self.enable_queue1(gen1::DQA_AUX_QUEUE, gen1::AUX_STA, gen1::TID_MGMT_QUEUE, gen1::TX_FIFO_MCAST)?;
        let kind = if self.has_api(gen1::API_STA_TYPE) { 4 } else { 0 };
        let sta = gen1::Sta {
            id: gen1::AUX_STA,
            mac_id: gen1::MAC_INDEX_AUX,
            queues: 1 << gen1::DQA_AUX_QUEUE,
            tid_disable: 0xffff,
            kind,
            ..gen1::Sta::default()
        };
        if let Err(e) = self.add_sta_cmd1(&sta) {
            if !self.dead {
                self.disable_queue1(gen1::DQA_AUX_QUEUE, gen1::AUX_STA, gen1::TID_MGMT_QUEUE);
            }
            return Err(e);
        }
        self.g1.aux_added = true;
        log!("auxiliary station {} on queue {} (FIFO {})", gen1::AUX_STA, gen1::DQA_AUX_QUEUE, gen1::TX_FIFO_MCAST);
        Ok(())
    }

    /// `iwl_mvm_enable_txq` of a DQA firmware: the ring starts at sequence 0
    /// on the host side (`iwl_trans_txq_enable_cfg` without a configuration),
    /// then `SCD_QUEUE_CFG` tells the firmware the queue's station, TID, FIFO
    /// and window. A firmware without DQA (not a 9000 one) gets the old
    /// register writes.
    fn enable_queue1(&mut self, id: u16, sta_id: u8, tid: u8, fifo: u8) -> Result<(), String> {
        if !self.has_capa(capa::DQA_SUPPORT) {
            self.txq_enable1(id, fifo);
            return Ok(());
        }
        let ssn = 0u16;
        self.txq_enable_dqa1(id, ssn);
        let payload = gen1::scd_queue_cfg(id, gen1::SCD_CFG_ENABLE_QUEUE, sta_id, tid, fifo, gen1::FRAME_LIMIT, ssn);
        self.send(0, gen1::SCD_QUEUE_CFG, &payload)
            .map(|_| ())
            .map_err(|e| alloc::format!("SCD_QUEUE_CFG (queue {id}, station {sta_id}, TID {tid}, FIFO {fifo}): {e}"))
    }

    /// `iwl_mvm_disable_txq`: the ring dropped, then `SCD_QUEUE_CFG` with
    /// `SCD_CFG_DISABLE_QUEUE` for the queue's station and TID.
    fn disable_queue1(&mut self, id: u16, sta_id: u8, tid: u8) {
        self.txq_disable1(id);
        if self.has_capa(capa::DQA_SUPPORT) {
            let payload = gen1::scd_queue_cfg(id, gen1::SCD_CFG_DISABLE_QUEUE, sta_id, tid, 0, 0, 0);
            if let Err(e) = self.send(0, gen1::SCD_QUEUE_CFG, &payload) {
                log!("queue {id} not disabled: {e}");
            }
        }
    }

    fn has_api(&self, bit: u32) -> bool {
        self.image_info.as_ref().is_some_and(|i| i.has_api(bit))
    }

    fn add_sta_cmd1(&mut self, sta: &gen1::Sta) -> Result<(), String> {
        let answer = self.send(0, cmd::ADD_STA, &gen1::add_sta(sta))?;
        match cmd::add_sta_status(&answer) {
            Some(cmd::sta::ADD_STA_SUCCESS) => Ok(()),
            other => Err(alloc::format!("ADD_STA (station {}) refused: {other:?}", sta.id)),
        }
    }

    /// `MCC_UPDATE_CMD` with the answer layout of an older firmware.
    fn update_mcc1(&mut self, alpha2: [u8; 2]) -> Result<(), String> {
        let answer = self.send(0, cmd::MCC_UPDATE_CMD, &cmd::mcc_update(alpha2, cmd::MCC_SOURCE_OLD_FW))?;
        let mcc = gen1::parse_mcc_old(&answer).ok_or_else(|| alloc::format!("an MCC answer of {} bytes is not a known layout", answer.len()))?;
        log!(
            "regulatory domain {}{} (status {}, {} channels)",
            char::from(mcc.mcc[0]),
            char::from(mcc.mcc[1]),
            mcc.status,
            mcc.channels.len()
        );
        if mcc.channels.is_empty() {
            return Err(String::from("the answer lists no channels"));
        }
        self.channels = mcc.channels;
        Ok(())
    }

    /// Channels every regulatory domain allows, when the firmware did not say.
    fn fallback_channels(&mut self) {
        let mut flags = alloc::vec![0u32; cmd::NVM_EXT];
        for (i, &number) in cmd::NVM_CHANNELS_UHB.iter().take(cmd::NVM_EXT).enumerate() {
            let ok = number <= 11 || matches!(number, 36 | 40 | 44 | 48 | 149 | 153 | 157 | 161 | 165);
            if ok {
                flags[i] = cmd::chan::VALID | cmd::chan::ACTIVE;
            }
        }
        self.channels = flags;
    }

    /// `iwl_mvm_legacy_config_scan`: the firmware is told the channels it may
    /// scan, the dwell times, our address and the auxiliary station.
    fn config_scan1(&mut self) -> Result<(), String> {
        let list: Vec<u8> = scan_old::channels_from_flags(&self.channels, false).into_iter().map(|(_, n)| n).collect();
        let slots = self.g1.scan_slots;
        let payload = gen1::scan_config_v1(self.tx_ant, self.rx_ant, self.mac, gen1::AUX_STA, &list, slots);
        log!("scan configuration: {} of {} channel slots", list.len().min(slots), slots);
        self.send(cmd::LONG_GROUP, cmd::SCAN_CFG_CMD, &payload).map(|_| ())
    }

    // -- contexts ---------------------------------------------------------------

    fn phy_ctx1(&mut self, action: u32, channel: Channel) -> Result<(), String> {
        let ultra = self.has_capa(capa::ULTRA_HB_CHANNELS);
        let chains = (self.rx_ant & 3).count_ones().clamp(1, 2);
        let rx_info = gen1::rxchain_info(self.rx_ant, chains, chains);
        let payload = gen1::phy_ctx(0, 0, action, fw_band(channel), channel.number, ultra, self.tx_ant, rx_info);
        self.send(0, cmd::PHY_CONTEXT_CMD, &payload).map(|_| ())
    }

    fn binding1(&mut self, action: u32) -> Result<(), String> {
        self.send(0, cmd::BINDING_CONTEXT_CMD, &gen1::binding(0, 0, 0, 0, action)).map(|_| ())
    }

    /// Time quota for the binding (firmware without `DYNAMIC_QUOTA` only).
    fn quota1(&mut self) -> Result<(), String> {
        if self.has_capa(gen1::CAPA_DYNAMIC_QUOTA) {
            return Ok(());
        }
        self.send(0, gen1::TIME_QUOTA_CMD, &gen1::time_quota(0, 0)).map(|_| ())
    }

    // -- join --------------------------------------------------------------------

    pub(super) fn join_auth1(&mut self, conf: &BssConf) -> Result<(), String> {
        if self.bss.is_some() {
            self.leave1();
        }
        let channel = conf.channel;
        self.phy_ctx1(cmd::ACTION_ADD, channel)?;
        self.binding1(cmd::ACTION_ADD)?;
        self.bound = Some(channel);
        self.quota1()?;
        self.mac_ctx(cmd::ACTION_MODIFY, conf.bssid, Some((conf, 0, false)))?;
        // As Linux with DQA (`iwl_mvm_add_sta`, then `iwl_mvm_sta_alloc_queue`
        // per TID): the station without queues, then each queue mapped by
        // `SCD_QUEUE_CFG` to this station, then the station modified with
        // `STA_MODIFY_QUEUES`. Management (TID 8) on the VO FIFO, data (TID 0)
        // on BE.
        let mut sta = self.ap_sta(conf.bssid, 0, false, false);
        sta.queues = 0;
        self.add_sta_cmd1(&sta)?;
        self.sta_added = true;
        self.alloc_queue1(MGMT_Q, DATA_WINDOW, 2560)?;
        self.alloc_queue1(DATA_Q, DATA_WINDOW, 2560)?;
        self.enable_queue1(MGMT_Q, gen1::AP_STA, gen1::TID_MGMT_QUEUE, gen1::TX_FIFO_VO)?;
        self.enable_queue1(DATA_Q, gen1::AP_STA, 0, gen1::TX_FIFO_BE)?;
        let mut sta = self.ap_sta(conf.bssid, 0, true, false);
        sta.modify_mask = gen1::STA_MODIFY_QUEUES;
        self.add_sta_cmd1(&sta)?;
        self.bss = Some(conf.clone());
        log!("joining {}: channel {}, queues mgmt {MGMT_Q} data {DATA_Q}", super::mvm::mac_text(conf.bssid), channel.number);
        Ok(())
    }

    pub(super) fn join_assoc1(&mut self, conf: &BssConf, aid: u16, authorized: bool) -> Result<(), String> {
        if self.bss.is_none() {
            self.join_auth1(conf)?;
        }
        if self.aid != aid {
            self.mac_ctx(cmd::ACTION_MODIFY, conf.bssid, Some((conf, aid, true)))?;
            let sta = self.ap_sta(conf.bssid, aid, true, conf.ht);
            self.add_sta_cmd1(&sta)?;
            self.aid = aid;
            log!("associated, AID {aid}{}; frames go out at a fixed legacy rate", if conf.ht { ", 802.11n" } else { "" });
        }
        self.authorized = authorized;
        Ok(())
    }

    /// `iwl_mvm_sta_send_to_fw` for the access point.
    fn ap_sta(&self, bssid: [u8; 6], aid: u16, modify: bool, ht: bool) -> gen1::Sta {
        let mut mask = cmd::sta::FLG_FAT_EN_MSK | cmd::sta::FLG_MIMO_EN_MSK | gen1::STA_FLG_RTS_MIMO_PROT;
        if ht {
            mask |= cmd::sta::FLG_MAX_AGG_SIZE_MSK | cmd::sta::FLG_AGG_MPDU_DENS_MSK;
        }
        gen1::Sta {
            id: gen1::AP_STA,
            addr: bssid,
            flags_mask: mask,
            aid,
            queues: (1 << MGMT_Q) | (1 << DATA_Q),
            tid_disable: 0xffff,
            modify,
            ..gen1::Sta::default()
        }
    }

    pub(super) fn leave1(&mut self) {
        if self.sta_added {
            // `iwl_mvm_rm_sta`: the queues first (`iwl_mvm_disable_sta_queues`),
            // then the station.
            for (q, tid) in [(MGMT_Q, gen1::TID_MGMT_QUEUE), (DATA_Q, 0)] {
                if self.g1.q[usize::from(q)].is_some() {
                    self.disable_queue1(q, gen1::AP_STA, tid);
                }
            }
            let _ = self.send(0, cmd::REMOVE_STA, &cmd::remove_sta(gen1::AP_STA));
            self.sta_added = false;
        }
        if self.bound.take().is_some() {
            let _ = self.binding1(cmd::ACTION_REMOVE);
            let _ = self.phy_ctx1(cmd::ACTION_REMOVE, Channel::new(1));
        }
        if self.mac_added {
            let _ = self.mac_ctx(cmd::ACTION_MODIFY, [0xff; 6], None);
        }
        self.bss = None;
        self.aid = 0;
        self.authorized = false;
        self.tlc = false;
    }

    // -- scan -----------------------------------------------------------------------

    pub(super) fn start_scan1(&mut self, req: &ScanRequest) -> Result<(), String> {
        let slots = self.g1.scan_slots;
        let mut channels: Vec<(Band, u8)> = Vec::new();
        let mut passive_all = true;
        for &(ch, passive) in &req.channels {
            let index = cmd::NVM_CHANNELS_UHB.iter().take(cmd::NVM_EXT).position(|&n| n == ch.number);
            let ok = index.is_none_or(|i| self.channels.get(i).is_none_or(|f| f & cmd::chan::VALID != 0));
            if ok && channels.len() < slots {
                channels.push((fw_band(ch), ch.number));
                passive_all &= passive;
            }
        }
        if channels.is_empty() {
            return Err(String::from("no channel to scan"));
        }
        let ssids: Vec<&[u8]> = if req.ssid.is_empty() { Vec::new() } else { alloc::vec![&req.ssid[..]] };
        let request = gen1::scan_req_v8(slots, 0, self.mac, &channels, &ssids, passive_all, self.aid != 0);
        self.scan_done = false;
        self.send(cmd::LONG_GROUP, cmd::SCAN_REQ_UMAC, &request)?;
        self.scanning = true;
        log!("scan started: {} channels{}", channels.len(), if passive_all { ", passive" } else { "" });
        Ok(())
    }

    // -- data path -----------------------------------------------------------------------

    /// One 802.11 frame to the access point's management or data queue.
    pub(super) fn tx_frame1(&mut self, frame: &[u8], robust: bool, _hw_key: bool) -> Result<(), RadioError> {
        if frame.len() < 24 {
            return Err(RadioError::Failed("frame too short"));
        }
        let fc = u16::from_le_bytes([frame[0], frame[1]]);
        let kind = (fc >> 2) & 3;
        let subtype = (fc >> 4) & 0xF;
        let data = kind == 2;
        let band5 = self.bss.as_ref().is_some_and(|b| b.channel.is_5ghz());
        let ant = if self.tx_ant & 1 != 0 { 1 } else { self.tx_ant & 3 };
        let multicast = frame[4] & 1 != 0;
        let mut flags = if multicast { 0 } else { gen1::txf::ACK };
        if fc & 0x0400 != 0 {
            flags |= gen1::txf::MORE_FRAG;
        }
        // management at the lowest basic rate; data at 24 Mbps (no rate scaling)
        let rate_500k = if !data || robust || !self.authorized {
            if band5 { 12 } else { 2 }
        } else {
            48
        };
        let mh = cmd::mac_header_len(frame);
        let body = frame.get(mh..).unwrap_or(&[]);
        let eapol = body.len() >= 8 && body[..8] == [0xaa, 0xaa, 0x03, 0, 0, 0, 0x88, 0x8e];
        let (tid, pm) = if data {
            let qos = subtype & 8 != 0;
            (if qos { frame[mh - 2] & 0xF } else { 0 }, if eapol { 2 } else { 0 })
        } else {
            (8, match subtype { 0 | 2 => 3, 13 => 0, _ => 2 })
        };
        let tx = gen1::TxFrame {
            sta_id: gen1::AP_STA,
            rate_n_flags: gen1::legacy_rate_v1(rate_500k, ant),
            flags,
            tid,
            pm_timeout: pm,
            data_retry: if kind == 0 && subtype == 5 { 3 } else { 15 },
        };
        let id = if data { DATA_Q } else { MGMT_Q };
        let (index, ok) = match self.g1.q[usize::from(id)].as_ref() {
            Some(q) => (q.write, q.has_room()),
            None => return Err(RadioError::Busy),
        };
        if !ok {
            return Err(RadioError::Busy);
        }
        let mut bytes = gen1::tx_device_cmd(iwlwifi::queue::sequence(id, index), frame, mh, &tx);
        self.push_frame1(id, &mut bytes, frame.len() as u16, gen1::AP_STA).map_err(|_| RadioError::Busy)?;
        self.counters.tx += 1;
        Ok(())
    }

    /// A TX response: count failures, reclaim the queue to the scheduler's SSN.
    pub(super) fn on_tx_resp1(&mut self, p: &super::trans::Packet) {
        let Some(resp) = gen1::parse_tx_resp(&p.data) else { return };
        let status = resp.status & 0xff;
        if status != cmd::TX_STATUS_SUCCESS && status != cmd::TX_STATUS_DIRECT_DONE {
            self.counters.tx_failed += 1;
        }
        let id = usize::from((p.sequence >> 8) & 0x1f);
        if let Some(Some(q)) = self.g1.q.get_mut(id) {
            q.reclaim_to(resp.ssn as u16);
        }
    }
}

/// Band of a channel number, for logs.
#[allow(dead_code)]
fn band_name(channel: u8) -> &'static str {
    if channel_of(channel).is_5ghz() { "5 GHz" } else { "2.4 GHz" }
}
