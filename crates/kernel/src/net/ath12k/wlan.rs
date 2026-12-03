//! WMI: from "service ready" to a station that scans, joins and keys —
//! what Linux spreads over `core.c`, `wmi.c`, `mac.c`, `reg.c` (the messages
//! are `ath12k::wmi`; the order is in its module documentation).
//!
//! The common Wi-Fi layer's requests ([`super::radio::Request`]) are worked
//! through one at a time; a request that needs the firmware's answer (vdev
//! start, peer assoc, key) waits for it here, polling the copy engines, while
//! every other event keeps being handled.

use alloc::string::String;
use alloc::vec::Vec;

use ath12k::wmi::{self, Event};
use wifi::radio::{BssConf, Join, RxInfo};

use super::ce::{Ce, Htc};
use super::dp::{Dp, HttNote, RxFrame};
use super::hw::{Bar, Mem};
use super::radio::{self, Request};

const VDEV: u32 = 0;
const PDEV: u32 = 0;
/// Management frames in flight at most (each waits for its completion).
const MGMT_SLOTS: usize = 16;
const MGMT_LEN: usize = 2304;

/// The access point we are with, as the firmware knows it.
struct Peer {
    bss: BssConf,
    peer_id: Option<u16>,
    started: bool,
    up: bool,
}

pub struct Wlan<'a> {
    bar: &'a Bar,
    ce: &'a mut Ce,
    htc: &'a mut Htc,
    dp: Option<Dp>,
    pub services: wmi::ServiceMap,
    pub mac: [u8; 6],
    chains: u32,
    channels: Vec<wmi::ScanChannel>,
    peer: Option<Peer>,
    mgmt: Mem,
    mgmt_busy: [bool; MGMT_SLOTS],
    scanning: bool,
    scan_results: u32,
    htt_version: Option<(u8, u8)>,
    pub counters: Counters,
}

#[derive(Default, Clone, Copy)]
pub struct Counters {
    pub events: u64,
    pub mgmt_rx: u64,
    pub mgmt_tx: u64,
    pub mgmt_tx_failed: u64,
    pub data_tx: u64,
    pub data_tx_dropped: u64,
    pub data_rx: u64,
    pub unknown: u64,
}

fn mac_str(mac: [u8; 6]) -> String {
    alloc::format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", mac[0], mac[1], mac[2], mac[3], mac[4], mac[5])
}

/// What a waiting call is looking for.
enum Want {
    ServiceReady,
    ServiceReadyExt,
    ServiceReadyExt2,
    Ready,
    RegChanList,
    ScanStarted,
    VdevStart,
    PeerAssocConf,
    KeyDone,
    PeerDeleted,
    VdevStopped,
}

impl<'a> Wlan<'a> {
    /// Service ready → INIT → READY → hw mode → regulatory → radio start →
    /// channel list → station vdev (Linux `ath12k_core_start` …
    /// `ath12k_mac_vdev_create`).
    pub fn bring_up(
        bar: &'a Bar,
        ce: &'a mut Ce,
        htc: &'a mut Htc,
        dp: Option<Dp>,
        log: &mut impl FnMut(String),
    ) -> Result<Self, String> {
        let mut this = Self {
            bar,
            ce,
            htc,
            dp,
            services: wmi::ServiceMap::default(),
            mac: [0; 6],
            chains: 2,
            channels: Vec::new(),
            peer: None,
            mgmt: Mem::new(MGMT_SLOTS * MGMT_LEN, 4096)?,
            mgmt_busy: [false; MGMT_SLOTS],
            scanning: false,
            scan_results: 0,
            htt_version: None,
            counters: Counters::default(),
        };
        // 1-3. Service ready, (available), ext, ext2.
        let ready = this.wait(Want::ServiceReady, 5_000, log)?;
        let Ok(Event::ServiceReady(ready)) = wmi::parse_event(&ready) else {
            return Err(String::from("WMI: service ready did not parse"));
        };
        this.services.merge(&ready.services);
        this.chains = ready.num_rf_chains.clamp(1, 4);
        log(alloc::format!(
            "WMI: service ready - fw build {:#x}, {} RF chains, tx power {}..{}, {} memory requests, max {} scan channels",
            ready.fw_build_vers,
            ready.num_rf_chains,
            ready.hw_min_tx_power,
            ready.hw_max_tx_power,
            ready.mem_reqs.len(),
            ready.max_num_scan_channels
        ));
        if !ready.mem_reqs.is_empty() {
            log(alloc::format!("WMI: the firmware asks the host for memory over WMI ({:?}); not given", ready.mem_reqs));
        }
        let ext = this.wait(Want::ServiceReadyExt, 5_000, log)?;
        if let Ok(Event::ServiceReadyExt(ext)) = wmi::parse_event(&ext) {
            log(alloc::format!(
                "WMI: service ready ext - {} hw modes, {} PHYs, {} MAC/PHY caps",
                ext.num_hw_modes,
                ext.num_phy,
                ext.mac_phy_caps.len()
            ));
        }
        let mut peer_md = wmi::peer_metadata::V0;
        if this.services.has(wmi::service::EXT2_MSG) {
            let ext2 = this.wait(Want::ServiceReadyExt2, 5_000, log)?;
            if let Ok(Event::ServiceReadyExt2(ext2)) = wmi::parse_event(&ext2) {
                peer_md = ext2.peer_metadata_ver();
                log(alloc::format!("WMI: service ready ext2 - reg db {:#x}, target caps {:#x}", ext2.reg_db_version, ext2.target_cap_flags));
            }
        }
        if this.services.has(wmi::service::PEER_METADATA_V1A_V1B_SUPPORT) {
            peer_md = wmi::peer_metadata::V1A;
        }
        if let Some(dp) = this.dp.as_mut() {
            dp.after_service_ready(bar, log)?;
        }

        // 4-5. INIT, READY.
        let config = wmi::ResourceConfig::wcn7850(
            this.chains,
            peer_md,
            this.services.has(wmi::service::REG_CC_EXT_EVENT_SUPPORT),
            this.services.has(wmi::service::WDS_NULL_FRAME_SUPPORT),
        );
        this.send(&wmi::init(&config, &[], None), log)?;
        let ready = this.wait(Want::Ready, 5_000, log)?;
        let Ok(Event::Ready(ready)) = wmi::parse_event(&ready) else {
            return Err(String::from("WMI: READY did not parse"));
        };
        if ready.status != 0 {
            return Err(alloc::format!("WMI: READY with status {}", ready.status));
        }
        this.mac = ready.mac_addr;
        log(alloc::format!(
            "WMI: READY, address {}, {} peers, peer metadata v{peer_md}",
            mac_str(this.mac),
            ready.num_total_peers
        ));
        // 6. DBS (single-pdev chips).
        this.send(&wmi::pdev_set_hw_mode(PDEV, wmi::hw_mode::DBS), log)?;

        // HTT: version and the firmware-programmed rings.
        if let Some(messages) = this.dp.as_ref().map(Dp::htt_setup_messages) {
            if let Some(dp) = this.dp.as_ref() {
                log(dp.describe_htt_setup());
            }
            if let Some((version, rest)) = messages.split_first() {
                this.htc.send_htt(this.bar, this.ce, version)?;
                this.htt_version = None;
                let until = crate::time::uptime_ms() + 3_000;
                while this.htt_version.is_none() && crate::time::uptime_ms() < until {
                    this.poll(log);
                    crate::sched::sleep_ms(1);
                }
                match this.htt_version {
                    Some((major, _)) if major != 3 => log(alloc::format!("HTT: version major {major}, Linux wants 3; going on")),
                    Some(_) => {}
                    None => log(String::from("HTT: no VERSION_CONF in 3 s; sending the ring setup anyway")),
                }
                for message in rest {
                    this.htc.send_htt(this.bar, this.ce, message)?;
                }
                log(alloc::format!("HTT: {} ring setup messages sent", rest.len()));
            }
        }

        // 7. Regulatory: the firmware tells its country and rules.
        match this.wait(Want::RegChanList, 3_000, log) {
            Ok(raw) => {
                if let Ok(Event::RegChanList(list)) = wmi::parse_event(&raw) {
                    this.channels = channels_from_rules(&list);
                    log(alloc::format!(
                        "WMI: regulatory domain '{}' (status {}): {} rules 2.4 GHz, {} rules 5 GHz -> {} channels",
                        String::from_utf8_lossy(&list.alpha2),
                        list.status_code,
                        list.rules_2g.len(),
                        list.rules_5g.len(),
                        this.channels.len()
                    ));
                }
            }
            Err(err) => log(alloc::format!("{err}; using the world channel list")),
        }
        if this.channels.is_empty() {
            this.channels = world_channels();
        }

        // 8. Radio start, channel list, station vdev.
        let mask = (1u32 << this.chains) - 1;
        for message in wmi::pdev_start_defaults(PDEV, mask, mask, false) {
            this.send(&message, log)?;
        }
        let max = usize::from(this.htc.wmi.map_or(2048, |e| e.max_msg_len));
        for message in wmi::scan_chan_list_split(PDEV, &this.channels, max) {
            this.send(&message, log)?;
        }
        this.send(&wmi::vdev_create(&wmi::VdevCreate::sta(VDEV, this.mac, this.chains)), log)?;
        for message in wmi::sta_vdev_setup(VDEV, this.chains, wmi::txrx_mode::NATIVE_WIFI, wmi::txrx_mode::NATIVE_WIFI) {
            this.send(&message, log)?;
        }
        if let Some(dp) = this.dp.as_mut() {
            dp.vdev_ready(bar, VDEV, this.mac, log)?;
        }
        log(alloc::format!(
            "WMI: radio started, {} channels in the scan list, station vdev {VDEV} created ({} chains, native wifi frames)",
            this.channels.len(),
            this.chains
        ));
        Ok(this)
    }

    fn send(&mut self, message: &[u8], log: &mut impl FnMut(String)) -> Result<(), String> {
        self.htc.send_wmi(self.bar, self.ce, message, log)
    }

    /// Poll the pipes once and handle everything that came.
    pub fn poll(&mut self, log: &mut impl FnMut(String)) {
        self.ce.poll(self.bar);
        self.htc.take(self.ce, log);
        while let Some(event) = self.htc.next_wmi() {
            self.handle(&event, log);
        }
        while let Some(message) = self.htc.next_htt() {
            self.htt(&message, log);
        }
        if let Some(dp) = self.dp.as_mut() {
            let mut frames: Vec<RxFrame> = Vec::new();
            dp.poll(self.bar, &mut frames, log);
            for frame in frames {
                self.counters.data_rx += 1;
                let channel = radio::channel_of(frame.freq_mhz)
                    .or_else(|| self.peer.as_ref().map(|p| p.bss.channel))
                    .unwrap_or(wifi::radio::Channel::new(1));
                // The data path carries no signal strength; the beacons' is used.
                let signal = if frame.signal_dbm == 0 { -50 } else { frame.signal_dbm };
                let info = RxInfo { len: frame.frame.len(), signal_dbm: signal, channel, decrypted: frame.decrypted };
                radio::deliver(frame.frame, info);
            }
        }
    }

    fn htt(&mut self, message: &[u8], log: &mut impl FnMut(String)) {
        let Some(dp) = self.dp.as_mut() else { return };
        match dp.on_htt(message, log) {
            HttNote::Version { major, minor } => {
                log(alloc::format!("HTT: version {major}.{minor}"));
                self.htt_version = Some((major, minor));
            }
            HttNote::PeerMap { peer_id, mac, ast_hash } => {
                log(alloc::format!("HTT: peer {} mapped to id {peer_id} (AST hash {ast_hash:#x})", mac_str(mac)));
                if let Some(peer) = self.peer.as_mut().filter(|p| p.bss.bssid == mac) {
                    peer.peer_id = Some(peer_id);
                }
            }
            HttNote::PeerUnmap { peer_id } => log(alloc::format!("HTT: peer id {peer_id} unmapped")),
            HttNote::Other(_) => {}
        }
    }

    /// Wait for one kind of event; everything else is handled meanwhile.
    fn wait(&mut self, want: Want, ms: u64, log: &mut impl FnMut(String)) -> Result<Vec<u8>, String> {
        let until = crate::time::uptime_ms() + ms;
        loop {
            self.ce.poll(self.bar);
            self.htc.take(self.ce, log);
            while let Some(event) = self.htc.next_wmi() {
                if self.matches(&want, &event) {
                    return Ok(event);
                }
                self.handle(&event, log);
            }
            while let Some(message) = self.htc.next_htt() {
                self.htt(&message, log);
            }
            if crate::time::uptime_ms() > until {
                return Err(alloc::format!(
                    "WMI: no {} in {} ms (CE sent {}, received {}; WMI credits {})",
                    want_name(&want),
                    ms,
                    self.ce.sent,
                    self.ce.received,
                    self.htc.wmi.map_or(0, |e| e.tx_credits)
                ));
            }
            crate::sched::sleep_ms(1);
        }
    }

    fn matches(&self, want: &Want, raw: &[u8]) -> bool {
        let Ok(event) = wmi::parse_event(raw) else { return false };
        match (want, &event) {
            (Want::ServiceReady, Event::ServiceReady(_)) => true,
            (Want::ServiceReadyExt, Event::ServiceReadyExt(_)) => true,
            (Want::ServiceReadyExt2, Event::ServiceReadyExt2(_)) => true,
            (Want::Ready, Event::Ready(_)) => true,
            (Want::RegChanList, Event::RegChanList(_)) => true,
            (Want::ScanStarted, Event::Scan(s)) => s.event_type & (wmi::scan::EVENT_STARTED | wmi::scan::EVENT_START_FAILED) != 0,
            (Want::VdevStart, Event::VdevStartResp(_)) => true,
            (Want::PeerAssocConf, Event::PeerAssocConf { .. }) => true,
            (Want::KeyDone, Event::VdevInstallKeyComplete(_)) => true,
            (Want::PeerDeleted, Event::PeerDeleteResp { .. }) => true,
            (Want::VdevStopped, Event::VdevStopped { .. }) => true,
            _ => false,
        }
    }

    /// Events nobody waits for.
    fn handle(&mut self, raw: &[u8], log: &mut impl FnMut(String)) {
        self.counters.events += 1;
        let event = match wmi::parse_event(raw) {
            Ok(event) => event,
            Err(err) => {
                log(alloc::format!("WMI: an event of {} bytes does not parse: {err:?}", raw.len()));
                return;
            }
        };
        match event {
            Event::ServiceAvailable(available) => self.services.merge(&available.services),
            Event::MgmtRx(rx) => {
                self.counters.mgmt_rx += 1;
                if self.scanning {
                    self.scan_results += 1;
                }
                let Some(channel) = radio::channel_of(rx.freq_mhz()) else { return };
                let signal = rx.signal_dbm().clamp(-127, 0) as i8;
                let info = RxInfo { len: rx.frame.len(), signal_dbm: signal, channel, decrypted: false };
                radio::deliver(rx.frame.to_vec(), info);
            }
            Event::MgmtTxCompletion(done) => {
                if let Some(slot) = self.mgmt_busy.get_mut(done.desc_id as usize) {
                    *slot = false;
                }
                if done.status != 0 {
                    self.counters.mgmt_tx_failed += 1;
                    if self.counters.mgmt_tx_failed <= 5 {
                        log(alloc::format!("WMI: management frame {} not acknowledged (status {})", done.desc_id, done.status));
                    }
                }
            }
            Event::Scan(scan) => {
                if scan.event_type & (wmi::scan::EVENT_COMPLETED | wmi::scan::EVENT_DEQUEUED) != 0 {
                    if self.scanning {
                        log(alloc::format!(
                            "scan done (reason {}): {} beacons/probe responses",
                            scan.reason,
                            self.scan_results
                        ));
                    }
                    self.scanning = false;
                    radio::scan_finished();
                }
            }
            Event::RegChanList(list) => {
                log(alloc::format!("WMI: regulatory domain now '{}'", String::from_utf8_lossy(&list.alpha2)));
            }
            Event::NewCountry11d { alpha2 } => {
                log(alloc::format!("WMI: 802.11d says the country is '{}'", String::from_utf8_lossy(&alpha2)));
            }
            Event::PeerStaKickout(kick) => {
                log(alloc::format!("WMI: the firmware lost the access point {} (reason {})", mac_str(kick.mac), kick.reason));
            }
            Event::Roam(roam) => log(alloc::format!("WMI: roam event, reason {} (1 = beacon miss)", roam.reason)),
            Event::Unknown { id, len } => {
                self.counters.unknown += 1;
                if self.counters.unknown <= 8 {
                    log(alloc::format!("WMI: event {id:#x} ({len} bytes) not handled"));
                }
            }
            _ => {}
        }
    }

    /// Work through the common layer's requests.
    pub fn serve(&mut self, log: &mut impl FnMut(String)) {
        for _ in 0..32 {
            let Some(request) = radio::next_request() else { return };
            let result = match request {
                Request::Tx(frame, opts) => self.transmit(&frame, opts.hw_key.is_some(), log),
                Request::Scan(scan) => self.scan(&scan, log),
                Request::Join(join) => self.join(join, log),
                Request::Key { cipher, pairwise, index, key, peer } => self.key(cipher, pairwise, index, &key, peer, log),
                Request::ClearKeys => Ok(()),
                Request::Power(on) => {
                    log(alloc::format!("radio {} requested (the card stays up)", if on { "on" } else { "off" }));
                    Ok(())
                }
            };
            if let Err(err) = result {
                log(err);
            }
        }
    }

    fn scan(&mut self, request: &wifi::radio::ScanRequest, log: &mut impl FnMut(String)) -> Result<(), String> {
        let mut freqs: Vec<u32> = request.channels.iter().map(|(c, _)| u32::from(c.mhz())).collect();
        if freqs.is_empty() {
            freqs = self.channels.iter().map(|c| c.mhz).collect();
        }
        let wildcard: &[u8] = b"";
        let ssids: Vec<&[u8]> = if request.ssid.is_empty() { alloc::vec![wildcard] } else { alloc::vec![wildcard, &request.ssid[..]] };
        let scan = wmi::StartScan::new(VDEV, &freqs, &ssids, &[]);
        self.scanning = true;
        self.scan_results = 0;
        self.send(&wmi::start_scan(&scan), log)?;
        let raw = self.wait(Want::ScanStarted, 1_500, log);
        match raw.as_deref().map(wmi::parse_event) {
            Ok(Ok(Event::Scan(s))) if s.event_type & wmi::scan::EVENT_STARTED != 0 => {
                log(alloc::format!("scan started on {} channels", freqs.len()));
                Ok(())
            }
            Ok(Ok(Event::Scan(s))) => {
                self.scanning = false;
                radio::scan_finished();
                Err(alloc::format!("scan refused by the firmware (reason {})", s.reason))
            }
            _ => {
                self.scanning = false;
                radio::scan_finished();
                Err(String::from("scan: no STARTED event in 1.5 s"))
            }
        }
    }

    fn transmit(&mut self, frame: &[u8], protect: bool, log: &mut impl FnMut(String)) -> Result<(), String> {
        let kind = frame.first().map_or(0, |b| (b >> 2) & 3);
        if kind == 2 {
            self.counters.data_tx += 1;
            return match self.dp.as_mut() {
                Some(dp) => dp.tx_with(self.bar, frame, protect, log),
                None => {
                    self.counters.data_tx_dropped += 1;
                    if self.counters.data_tx_dropped <= 3 {
                        Err(String::from("data frame dropped: no data path"))
                    } else {
                        Ok(())
                    }
                }
            };
        }
        if frame.len() > MGMT_LEN {
            return Err(alloc::format!("management frame of {} bytes is too long", frame.len()));
        }
        let Some(slot) = self.mgmt_busy.iter().position(|b| !b) else {
            return Err(String::from("management frame dropped: 16 still unacknowledged"));
        };
        self.mgmt.put(slot * MGMT_LEN, frame);
        self.mgmt_busy[slot] = true;
        let paddr = self.mgmt.phys + (slot * MGMT_LEN) as u64;
        self.counters.mgmt_tx += 1;
        if self.counters.mgmt_tx <= 12 {
            log(alloc::format!("management frame subtype {} ({} bytes) sent", (frame[0] >> 4) & 0xf, frame.len()));
        }
        self.send(&wmi::mgmt_tx_send(VDEV, slot as u32, 0, paddr, frame), log)
    }

    fn join(&mut self, join: Join, log: &mut impl FnMut(String)) -> Result<(), String> {
        match join {
            Join::Idle => self.leave(log),
            Join::Authenticating(bss) => {
                if self.peer.as_ref().is_some_and(|p| p.bss.bssid != bss.bssid) {
                    self.leave(log)?;
                }
                if self.peer.is_some() {
                    return Ok(());
                }
                log(alloc::format!(
                    "joining {} on channel {} ({} MHz)",
                    mac_str(bss.bssid),
                    bss.channel.number,
                    bss.channel.mhz()
                ));
                // WCN7850 (`vdev_start_delay`): the peer first, then the vdev.
                self.send(&wmi::peer_create(VDEV, bss.bssid, 0, false), log)?;
                self.peer = Some(Peer { bss: bss.clone(), peer_id: None, started: false, up: false });
                let until = crate::time::uptime_ms() + 2_000;
                while self.peer.as_ref().is_some_and(|p| p.peer_id.is_none()) && crate::time::uptime_ms() < until {
                    self.poll(log);
                    crate::sched::sleep_ms(1);
                }
                let peer_id = self.peer.as_ref().and_then(|p| p.peer_id);
                let queues = match (peer_id, self.dp.as_mut()) {
                    (Some(id), Some(dp)) => Some(dp.peer_setup(id, bss.bssid, log)?),
                    (None, _) => {
                        log(String::from("no HTT PEER_MAP for the access point in 2 s; the data path will not know it"));
                        None
                    }
                    (Some(_), None) => None,
                };
                if let Some(queues) = queues {
                    self.send(&wmi::peer_set_param(VDEV, bss.bssid, wmi::peer_param::SET_DEFAULT_ROUTING, 1 | (1 << 1)), log)?;
                    for (tid, paddr, window) in queues {
                        self.send(&wmi::peer_rx_reorder_queue_setup(VDEV, bss.bssid, tid, paddr, true, window), log)?;
                    }
                }
                let channel = wmi::Channel {
                    freq: u32::from(bss.channel.mhz()),
                    band_center_freq1: u32::from(bss.channel.mhz()),
                    band_center_freq2: 0,
                    mode: if bss.channel.is_5ghz() { wmi::phy_mode::MODE_11A } else { wmi::phy_mode::MODE_11G },
                    passive: false,
                    allow_ibss: false,
                    allow_ht: bss.ht,
                    allow_vht: false,
                    allow_he: false,
                    ht40plus: false,
                    chan_radar: false,
                    freq2_radar: false,
                    max_power: 20,
                    max_reg_power: 20,
                    max_antenna_gain: 0,
                };
                let start = wmi::VdevStart::sta(VDEV, channel, u32::from(bss.beacon_interval.max(1)), 1, self.chains);
                self.send(&wmi::vdev_start(&start), log)?;
                let raw = self.wait(Want::VdevStart, 5_000, log)?;
                if let Ok(Event::VdevStartResp(resp)) = wmi::parse_event(&raw) {
                    if resp.status != 0 {
                        return Err(alloc::format!("vdev start refused (status {})", resp.status));
                    }
                }
                if let Some(peer) = self.peer.as_mut() {
                    peer.started = true;
                }
                log(String::from("vdev started on the access point's channel; authentication can go"));
                Ok(())
            }
            Join::Associated(bss, aid) => {
                let rates: Vec<u8> = if bss.basic_rates.is_empty() {
                    if bss.channel.is_5ghz() { alloc::vec![12, 18, 24, 36, 48, 72, 96, 108] } else { alloc::vec![2, 4, 11, 22, 12, 18, 24, 36, 48, 72, 96, 108] }
                } else {
                    bss.basic_rates.clone()
                };
                let flags = wmi::PeerFlags {
                    auth: true,
                    need_ptk_4_way: true,
                    is_assoc: true,
                    wme: bss.qos,
                    qos: bss.qos,
                    ..Default::default()
                };
                let assoc = wmi::PeerAssoc {
                    vdev_id: VDEV,
                    mac: bss.bssid,
                    new_assoc: true,
                    aid: u32::from(aid),
                    flags,
                    caps: 0,
                    listen_interval: 1,
                    ht_caps: 0,
                    max_mpdu: 0,
                    mpdu_density: 0,
                    rate_caps: 0,
                    nss: 1,
                    vht_caps: 0,
                    phymode: if bss.channel.is_5ghz() { wmi::phy_mode::MODE_11A } else { wmi::phy_mode::MODE_11G },
                    legacy_rates: &rates,
                    ht_rates: &[],
                    vht: None,
                    bw_rxnss_override: 0,
                    he_cap_mac: [0; 2],
                    he_cap_mac_internal: 0,
                    he_caps_6ghz: 0,
                    he_ops: 0,
                    he_cap_phy: [0; 3],
                    he_ppet: wmi::Ppet::default(),
                    he_mcs: &[],
                    min_data_rate: 0,
                    punct_bitmap: 0,
                    eht_cap_mac: [0; 2],
                    eht_cap_phy: [0; 3],
                    eht_ppet: wmi::Ppet::default(),
                    eht_mcs: &[],
                    eht_disable_mcs15: false,
                };
                self.send(&wmi::peer_assoc(&assoc), log)?;
                if let Err(err) = self.wait(Want::PeerAssocConf, 1_000, log) {
                    log(alloc::format!("{err}; going on"));
                }
                self.send(&wmi::vdev_up(VDEV, u32::from(aid), bss.bssid, None), log)?;
                self.send(&wmi::vdev_set_param(VDEV, wmi::vdev_param::DTIM_POLICY, wmi::dtim_policy::STICK), log)?;
                self.send(&wmi::sta_powersave_mode(VDEV, false), log)?;
                if let Some(peer) = self.peer.as_mut() {
                    peer.up = true;
                }
                log(alloc::format!("associated with {} (AID {aid}), vdev up; legacy rates for now", mac_str(bss.bssid)));
                Ok(())
            }
            Join::Authorized(bss, _) => {
                self.send(&wmi::peer_set_param(VDEV, bss.bssid, wmi::peer_param::AUTHORIZE, 1), log)?;
                log(String::from("access point authorized: data may flow"));
                Ok(())
            }
        }
    }

    fn leave(&mut self, log: &mut impl FnMut(String)) -> Result<(), String> {
        let Some(peer) = self.peer.take() else { return Ok(()) };
        if peer.up {
            self.send(&wmi::vdev_down(VDEV), log)?;
        }
        self.send(&wmi::peer_delete(VDEV, peer.bss.bssid), log)?;
        let _ = self.wait(Want::PeerDeleted, 2_000, log);
        if let Some(dp) = self.dp.as_mut() {
            dp.peer_gone();
        }
        if peer.started {
            self.send(&wmi::vdev_stop(VDEV), log)?;
            let _ = self.wait(Want::VdevStopped, 2_000, log);
        }
        log(alloc::format!("left {}", mac_str(peer.bss.bssid)));
        Ok(())
    }

    fn key(
        &mut self,
        cipher: wifi::radio::Cipher,
        pairwise: bool,
        index: u8,
        key: &[u8],
        _peer: [u8; 6],
        log: &mut impl FnMut(String),
    ) -> Result<(), String> {
        let Some(bssid) = self.peer.as_ref().map(|p| p.bss.bssid) else {
            return Err(String::from("key without an access point"));
        };
        let cipher = match cipher {
            wifi::radio::Cipher::Ccmp => wmi::Cipher::AesCcm,
            wifi::radio::Cipher::Tkip => wmi::Cipher::Tkip,
            wifi::radio::Cipher::BipCmac => wmi::Cipher::AesCmac,
        };
        let install = wmi::InstallKey::new(VDEV, bssid, u32::from(index), !pairwise, cipher, key);
        self.send(&wmi::vdev_install_key(&install), log)?;
        let raw = self.wait(Want::KeyDone, 3_000, log)?;
        if let Ok(Event::VdevInstallKeyComplete(done)) = wmi::parse_event(&raw) {
            if done.status != 0 {
                return Err(alloc::format!("key {index} refused by the firmware (status {})", done.status));
            }
        }
        if pairwise {
            if let Some(dp) = self.dp.as_mut() {
                dp.set_protect(true);
            }
        }
        log(alloc::format!("{} key {index} installed", if pairwise { "pairwise" } else { "group" }));
        Ok(())
    }

    /// Lines for `ath12k diag` / `wifi status`.
    pub fn report(&self) -> Vec<String> {
        let c = self.counters;
        let mut out = alloc::vec![alloc::format!(
            "WMI events {}, management rx {} tx {} (not acked {}), data tx {} (dropped {}) rx {}, unhandled events {}",
            c.events,
            c.mgmt_rx,
            c.mgmt_tx,
            c.mgmt_tx_failed,
            c.data_tx,
            c.data_tx_dropped,
            c.data_rx,
            c.unknown
        )];
        out.push(alloc::format!("copy engines:{}", self.ce.describe()));
        if let Some(dp) = &self.dp {
            out.push(alloc::format!("data path: {}", dp.describe()));
        }
        out
    }
}

fn want_name(want: &Want) -> &'static str {
    match want {
        Want::ServiceReady => "SERVICE_READY",
        Want::ServiceReadyExt => "SERVICE_READY_EXT",
        Want::ServiceReadyExt2 => "SERVICE_READY_EXT2",
        Want::Ready => "READY",
        Want::RegChanList => "REG_CHAN_LIST_CC_EXT",
        Want::ScanStarted => "SCAN STARTED",
        Want::VdevStart => "VDEV_START_RESP",
        Want::PeerAssocConf => "PEER_ASSOC_CONF",
        Want::KeyDone => "INSTALL_KEY_COMPLETE",
        Want::PeerDeleted => "PEER_DELETE_RESP",
        Want::VdevStopped => "VDEV_STOPPED",
    }
}

/// 20 MHz channels the rules allow (2.4 and 5 GHz; the common layer has no
/// 6 GHz yet).
fn channels_from_rules(list: &wmi::RegChanList) -> Vec<wmi::ScanChannel> {
    let mut out = Vec::new();
    let candidates = (1..=13u32).map(|n| 2407 + 5 * n).chain(core::iter::once(2484)).chain(
        [36u32, 40, 44, 48, 52, 56, 60, 64, 100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140, 144, 149, 153, 157, 161, 165, 169, 173, 177]
            .into_iter()
            .map(|n| 5000 + 5 * n),
    );
    for mhz in candidates {
        let rules = if mhz < 3000 { &list.rules_2g } else { &list.rules_5g };
        if let Some(rule) = rules.iter().find(|r| r.start_freq + 10 <= mhz && mhz + 10 <= r.end_freq) {
            let no_ir = rule.flags & wmi::reg_flags::NO_IR != 0;
            let radar = rule.flags & wmi::reg_flags::RADAR != 0;
            out.push(wmi::ScanChannel::linux(mhz, rule.reg_power.max(10), rule.reg_power.max(10), rule.ant_gain, no_ir, radar, false));
        }
    }
    out
}

/// Without the firmware's rules: 2.4 GHz 1-13 (12-13 passive), 5 GHz
/// 36-165 with DFS channels passive.
fn world_channels() -> Vec<wmi::ScanChannel> {
    let mut out = Vec::new();
    for n in 1..=13u32 {
        out.push(wmi::ScanChannel::linux(2407 + 5 * n, 20, 20, 0, n > 11, false, false));
    }
    for n in [36u32, 40, 44, 48, 52, 56, 60, 64, 100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140, 149, 153, 157, 161, 165] {
        let dfs = (52..=144).contains(&n);
        out.push(wmi::ScanChannel::linux(5000 + 5 * n, 20, 20, 0, dfs, dfs, false));
    }
    out
}
