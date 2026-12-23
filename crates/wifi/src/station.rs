//! The station: scanning, authentication (open, SAE), association, the key
//! handshake, the data path with CCMP (and TKIP group receive), beacon loss.
//!
//! One object per card, driven by one kernel task: [`Station::poll`] for
//! timers, [`Station::on_frame`] for every received frame, [`Station::send`]
//! for Ethernet frames from the network stack. No threads, no waiting —
//! everything is a state and a deadline, so the same code runs against the
//! test access point in `cargo test`.
//!
//! Not here: roaming between access points of one network, power save
//! (the radio stays awake, as on the phone since 05.11), fragmentation,
//! block-ack sessions (declined — access points then send single MPDUs),
//! 802.1X, WEP, OWE, SAE hash-to-element.
//!
//! A fullmac card ([`Radio::mlme`], 13.12: the Linux driver host) scans and
//! associates by itself: the station asks it to, takes its events and
//! Ethernet frames in [`Station::poll_mlme`] and keeps the 4-way handshake,
//! the keys, the table of networks and the events - the kernel sees no
//! difference. WPA3-SAE is not offered through it yet.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use crate::bss::{Bss, Security, Table};
use crate::crypto::{self, Aes128};
use crate::data::{self, ETH_EAPOL};
use crate::frame::{self, Frame, kind};
use crate::ie::{self, suite};
use crate::radio::{
    BssConf, Caps, Channel, Cipher, Join, Key, MlmeAuth, MlmeConnect, MlmeEvent, Radio, RadioError, RxInfo, ScanRequest, TxOpts,
};
use crate::regdom::{self, Country, Rule};
use crate::sae::Sae;
use crate::supplicant::{self, Akm, Output, Setup, Supplicant};

/// What the user asked to join.
#[derive(Clone, Debug, Default)]
pub struct ConnectRequest {
    pub ssid: Vec<u8>,
    /// Empty — an open network.
    pub password: Vec<u8>,
    /// A particular access point (otherwise the loudest of the network).
    pub bssid: Option<[u8; 6]>,
}

/// Where the station is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Scanning,
    Authenticating,
    Associating,
    Handshake,
    Connected,
}

/// Why a connection did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    NotFound,
    NeedPassword,
    Unsupported(Security),
    /// The network offers no AES (CCMP) for the station.
    Cipher,
    NoAuthAnswer,
    AuthRefused(u16),
    NoAssocAnswer,
    AssocRefused(u16),
    NoHandshake,
    WrongPassword,
    Handshake(&'static str),
    Sae(&'static str),
    Radio(&'static str),
    /// A 6 GHz network: WPA3 with SAE hash-to-element only (not done yet).
    SixGhz,
}

impl Failure {
    /// Words for the user (Windows: «Не удаётся подключиться к этой сети»).
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::NotFound => String::from("Сеть не найдена поблизости"),
            Self::NeedPassword => String::from("Нужен пароль сети"),
            Self::Unsupported(security) => alloc::format!("Защита {} пока не поддерживается", security.text()),
            Self::Cipher => String::from("У сети нет шифрования AES (CCMP) — включите на роутере WPA2-AES"),
            Self::NoAuthAnswer | Self::NoAssocAnswer => String::from("Роутер не ответил — подойдите ближе или повторите"),
            Self::AuthRefused(status) | Self::AssocRefused(status) => {
                alloc::format!("Роутер отказал: {} (код {status})", frame::status_text(*status))
            }
            Self::NoHandshake => String::from("Роутер не начал обмен ключами"),
            Self::WrongPassword => String::from("Неверный пароль"),
            Self::Handshake(why) => alloc::format!("Ошибка обмена ключами: {why}"),
            Self::Sae(why) => alloc::format!("Ошибка входа WPA3 (SAE): {why}"),
            Self::Radio(why) => alloc::format!("Ошибка адаптера Wi-Fi: {why}"),
            Self::SixGhz => String::from("Сети 6 ГГц нужен WPA3 с H2E, которого у нас пока нет — подключитесь к 2,4 или 5 ГГц"),
        }
    }
}

/// What happened, for the kernel and the user interface.
#[derive(Clone, Debug)]
pub enum Event {
    ScanDone,
    Connected(LinkInfo),
    Failed(Failure),
    /// The connection ended: `reason` of the access point's frame (0 — we
    /// lost it: no beacons).
    Disconnected { reason: u16, lost: bool },
}

/// The connection as the user sees it («Свойства» of a Windows network).
#[derive(Clone, Debug)]
pub struct LinkInfo {
    pub ssid: Vec<u8>,
    pub bssid: [u8; 6],
    pub channel: Channel,
    pub security: Security,
    pub signal_dbm: i8,
    pub ht: bool,
    pub aid: u16,
    pub pmf: bool,
    /// «CCMP (AES)», and for the group «TKIP» when the router mixes.
    pub cipher: &'static str,
    pub group_cipher: &'static str,
}

impl LinkInfo {
    /// «Протокол» as Windows writes it.
    #[must_use]
    pub fn protocol(&self) -> &'static str {
        match (self.ht, self.channel.is_5ghz()) {
            (true, _) => "Wi-Fi 4 (802.11n)",
            (false, true) => "802.11a",
            (false, false) => "802.11g",
        }
    }
}

/// Counters for the log and `wifi status`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub beacons: u64,
    pub rx_data: u64,
    pub rx_bad_crypto: u64,
    pub rx_replay: u64,
    pub rx_dup: u64,
    pub rx_other_bss: u64,
    pub tx_data: u64,
    pub tx_failed: u64,
}

enum GroupKey {
    Ccmp(Aes128),
    Tkip(Vec<u8>),
}

#[derive(Default)]
struct Keys {
    tk: Option<Aes128>,
    hw_pairwise: bool,
    tx_pn: u64,
    /// Last packet number per TID (0–15) and for management (16).
    rx_pn: [u64; 17],
    groups: [Option<(GroupKey, u64)>; 4],
    hw_group: bool,
}

struct Link {
    bss: Bss,
    conf: BssConf,
    password: Vec<u8>,
    security: Security,
    akm: Option<Akm>,
    wpa1: bool,
    group_cipher: u32,
    pmf: bool,
    our_ie: Vec<u8>,
    pmk: [u8; 32],
    aid: u16,
    sae: Option<Sae>,
    sae_token: Vec<u8>,
    supplicant: Option<Supplicant>,
    saw_message1: bool,
    keys: Keys,
    attempts: u8,
    deadline: u64,
    last_beacon: u64,
    probe_at: Option<u64>,
    rx_seq: [Option<u16>; 17],
    signal: i8,
}

struct Scan {
    rules: Vec<Rule>,
    next: usize,
    until: u64,
    ssid: Vec<u8>,
    then: Option<ConnectRequest>,
    hw: bool,
}

/// How long one channel is listened to: after a probe, and without one
/// (beacons come every ~102 ms).
const DWELL_ACTIVE_MS: u64 = 50;
const DWELL_PASSIVE_MS: u64 = 130;
/// Retries and waits of the join (wpa_supplicant uses similar numbers).
const AUTH_TRIES: u8 = 4;
const AUTH_WAIT_MS: u64 = 300;
const SAE_WAIT_MS: u64 = 1_000;
const ASSOC_TRIES: u8 = 3;
const ASSOC_WAIT_MS: u64 = 500;
const HANDSHAKE_MS: u64 = 8_000;
/// No beacon this long — ask the access point directly; no answer — gone.
const BEACON_LOSS_MS: u64 = 8_000;
const PROBE_WAIT_MS: u64 = 2_000;
/// Scan results older than this are not used to join without a new scan.
const FRESH_MS: u64 = 30_000;
/// Fullmac: the longest scan and connection before we stop waiting for the
/// card's answer.
const MLME_SCAN_MS: u64 = 15_000;
const MLME_CONNECT_MS: u64 = 15_000;

/// Reason codes we send.
pub const REASON_LEAVING: u16 = 3;

/// The station of one card.
pub struct Station {
    own: [u8; 6],
    caps: Caps,
    /// The card hears 6 GHz.
    six: bool,
    /// The card does the MLME itself (fullmac, [`Radio::mlme`]).
    mlme: bool,
    /// Fullmac: EAPOL that came before the card's "connected" (frames and
    /// events travel in different rings), kept for the supplicant.
    early_eapol: Vec<Vec<u8>>,
    /// Regulatory domain (00 by default, RU by setting or by the access points).
    pub country: Country,
    /// The country was set by the user, not to be changed by beacons.
    pub country_fixed: bool,
    pub table: Table,
    phase: Phase,
    scan: Option<Scan>,
    link: Option<Link>,
    events: VecDeque<Event>,
    seq: u16,
    qos_seq: u16,
    random: fn(&mut [u8]),
    pub stats: Stats,
    /// Last scan finished at (ms).
    pub scanned_at: Option<u64>,
}

impl Station {
    #[must_use]
    pub fn new(radio: &dyn Radio, random: fn(&mut [u8])) -> Self {
        Self {
            own: radio.address(),
            caps: radio.caps(),
            six: radio.band_6ghz(),
            mlme: radio.mlme(),
            early_eapol: Vec::new(),
            country: Country::World,
            country_fixed: false,
            table: Table::default(),
            phase: Phase::Idle,
            scan: None,
            link: None,
            events: VecDeque::new(),
            seq: 0,
            qos_seq: 0,
            random,
            stats: Stats::default(),
            scanned_at: None,
        }
    }

    #[must_use]
    pub fn phase(&self) -> Phase {
        self.phase
    }

    #[must_use]
    pub fn address(&self) -> [u8; 6] {
        self.own
    }

    /// A scan is running (also while connected).
    #[must_use]
    pub fn scanning(&self) -> bool {
        self.scan.is_some()
    }

    /// The network being joined or joined.
    #[must_use]
    pub fn target(&self) -> Option<Vec<u8>> {
        if let Some(link) = &self.link {
            return Some(link.bss.ssid.clone());
        }
        self.scan.as_ref().and_then(|scan| scan.then.as_ref()).map(|req| req.ssid.clone())
    }

    /// The connection, once keys are in place.
    #[must_use]
    pub fn link(&self) -> Option<LinkInfo> {
        if self.phase != Phase::Connected {
            return None;
        }
        let link = self.link.as_ref()?;
        let name = |s: u32| match s {
            suite::CCMP => "CCMP (AES)",
            suite::TKIP => "TKIP",
            _ => "нет",
        };
        Some(LinkInfo {
            ssid: link.bss.ssid.clone(),
            bssid: link.bss.bssid,
            channel: link.conf.channel,
            security: link.security,
            signal_dbm: link.signal,
            ht: link.conf.ht,
            aid: link.aid,
            pmf: link.pmf,
            cipher: if link.security == Security::Open { "нет" } else { "CCMP (AES)" },
            group_cipher: if link.security == Security::Open { "нет" } else { name(link.group_cipher) },
        })
    }

    /// Next event for the kernel.
    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    fn next_seq(&mut self) -> u16 {
        self.seq = (self.seq + 1) & 0xfff;
        self.seq
    }

    // -----------------------------------------------------------------------
    // Scanning
    // -----------------------------------------------------------------------

    /// Scan all channels (probing for `ssid` too, for hidden networks).
    pub fn scan(&mut self, now: u64, radio: &mut dyn Radio, ssid: &[u8]) {
        self.start_scan(now, radio, ssid, None);
    }

    fn start_scan(&mut self, now: u64, radio: &mut dyn Radio, ssid: &[u8], then: Option<ConnectRequest>) {
        if self.scan.is_some() {
            if let (Some(scan), Some(req)) = (self.scan.as_mut(), then) {
                scan.then = Some(req);
            }
            return;
        }
        if matches!(self.phase, Phase::Authenticating | Phase::Associating | Phase::Handshake) {
            return;
        }
        if self.mlme {
            if self.phase != Phase::Connected {
                self.phase = Phase::Scanning;
            }
            // A refused scan ends at the next poll, as an empty one.
            let until = if radio.mlme_scan(ssid).is_ok() { now + MLME_SCAN_MS } else { now };
            self.scan = Some(Scan { rules: Vec::new(), next: 0, until, ssid: ssid.to_vec(), then, hw: true });
            return;
        }
        let mut rules = regdom::channels(self.country, &self.caps);
        if self.six {
            rules.extend(regdom::channels_6ghz(self.country));
        }
        let connected = self.phase == Phase::Connected;
        if connected {
            // Tell the access point we sleep: it keeps our frames meanwhile.
            self.send_null(radio, true);
        } else {
            self.phase = Phase::Scanning;
        }
        let hw = self.caps.hw_scan && {
            let request = ScanRequest { channels: rules.iter().map(|r| (r.channel, r.passive)).collect(), ssid: ssid.to_vec() };
            radio.hw_scan(&request).is_ok()
        };
        self.scan = Some(Scan { rules, next: 0, until: now, ssid: ssid.to_vec(), then, hw });
    }

    fn scan_step(&mut self, now: u64, radio: &mut dyn Radio) {
        let Some(scan) = self.scan.as_mut() else { return };
        if self.mlme {
            // The card says when it is done (`ScanDone`); this is the net.
            if now >= scan.until {
                self.finish_scan(now, radio);
            }
            return;
        }
        if scan.hw {
            if radio.hw_scan_done() {
                self.finish_scan(now, radio);
            }
            return;
        }
        if now < scan.until {
            return;
        }
        let Some(rule) = scan.rules.get(scan.next).copied() else {
            self.finish_scan(now, radio);
            return;
        };
        scan.next += 1;
        if radio.set_channel(rule.channel).is_err() {
            scan.until = now;
            return;
        }
        let ssid = scan.ssid.clone();
        scan.until = now + if rule.passive { DWELL_PASSIVE_MS } else { DWELL_ACTIVE_MS };
        if !rule.passive {
            let ht = self.caps.ht_caps;
            let seq = self.next_seq();
            let probe = frame::probe_request(&self.own, &[], rule.channel.is_5ghz(), ht.as_ref().map(|h| &h[..]), seq);
            let _ = radio.transmit(&probe, TxOpts { no_ack: true, robust: true, hw_key: None });
            if !ssid.is_empty() {
                let seq = self.next_seq();
                let probe = frame::probe_request(&self.own, &ssid, rule.channel.is_5ghz(), ht.as_ref().map(|h| &h[..]), seq);
                let _ = radio.transmit(&probe, TxOpts { no_ack: true, robust: true, hw_key: None });
            }
        }
    }

    fn finish_scan(&mut self, now: u64, radio: &mut dyn Radio) {
        let Some(scan) = self.scan.take() else { return };
        self.table.expire(now, 60_000);
        self.scanned_at = Some(now);
        self.adopt_country();
        if self.phase == Phase::Connected {
            if !self.mlme {
                if let Some(link) = self.link.as_mut() {
                    let _ = radio.set_channel(link.conf.channel);
                    link.last_beacon = now;
                }
                self.send_null(radio, false);
            }
        } else {
            self.phase = Phase::Idle;
        }
        self.events.push_back(Event::ScanDone);
        if let Some(req) = scan.then {
            self.begin(now, radio, req, false);
        }
    }

    /// Follow the access points' country element (802.11d hint), as Linux
    /// does without a user setting: two or more say RU and none says
    /// otherwise.
    fn adopt_country(&mut self) {
        if self.country_fixed {
            return;
        }
        let mut ru = 0;
        let mut other = 0;
        for bss in &self.table.list {
            match bss.country {
                Some(code) if &code == b"RU" => ru += 1,
                Some(_) => other += 1,
                None => {}
            }
        }
        if ru >= 1 && other == 0 {
            self.country = Country::Ru;
        }
    }

    // -----------------------------------------------------------------------
    // Joining
    // -----------------------------------------------------------------------

    /// Join a network: from fresh scan results, or after a scan for it.
    pub fn connect(&mut self, now: u64, radio: &mut dyn Radio, req: ConnectRequest) {
        if self.link.is_some() {
            // The old network is left for good: the stack hears about it.
            self.leave(now, radio, REASON_LEAVING, true);
        }
        self.begin(now, radio, req, true);
    }

    fn begin(&mut self, now: u64, radio: &mut dyn Radio, req: ConnectRequest, may_scan: bool) {
        let fresh = self.scanned_at.is_some_and(|at| now.saturating_sub(at) < FRESH_MS);
        let found = match req.bssid {
            Some(bssid) => self.table.list.iter().find(|bss| bss.bssid == bssid).cloned(),
            None => self.table.best(&req.ssid).cloned(),
        };
        let bss = match found {
            Some(bss) if fresh || !may_scan => bss,
            _ if may_scan => {
                self.start_scan(now, radio, &req.ssid.clone(), Some(req));
                return;
            }
            _ => {
                let failure = if self.table.list.iter().any(|b| b.ssid == req.ssid) {
                    Failure::Unsupported(self.table.list.iter().find(|b| b.ssid == req.ssid).map_or(Security::Other, Bss::security))
                } else {
                    Failure::NotFound
                };
                self.fail(radio, failure);
                return;
            }
        };
        match self.prepare(bss, &req) {
            Ok(link) => {
                self.link = Some(link);
                if self.mlme {
                    self.mlme_join(now, radio);
                    return;
                }
                self.phase = Phase::Authenticating;
                let conf = self.link.as_ref().map(|l| l.conf.clone());
                if let Some(conf) = conf {
                    if let Err(RadioError::Failed(why)) = radio.set_channel(conf.channel) {
                        self.fail(radio, Failure::Radio(why));
                        return;
                    }
                    let _ = radio.join(&Join::Authenticating(conf));
                }
                self.send_auth(now, radio);
            }
            Err(failure) => self.fail(radio, failure),
        }
    }

    /// Choose the key management for this access point.
    fn prepare(&self, bss: Bss, req: &ConnectRequest) -> Result<Link, Failure> {
        let security = bss.security();
        if bss.channel.is_6ghz() {
            return Err(Failure::SixGhz);
        }
        if !security.supported() {
            return Err(Failure::Unsupported(security));
        }
        if security.secured() && req.password.is_empty() {
            return Err(Failure::NeedPassword);
        }
        let (mut akm, mut wpa1, mut group, mut pmf, mut our_ie) = (None, false, 0, false, Vec::new());
        if let Some(rsn) = &bss.rsn {
            if !rsn.pairwise.contains(&suite::CCMP) {
                return Err(Failure::Cipher);
            }
            if !matches!(rsn.group, suite::CCMP | suite::TKIP) {
                return Err(Failure::Cipher);
            }
            let has = |a: u32| rsn.akm.contains(&a);
            // WPA2/WPA3 transition networks are joined with the password
            // (PSK) — the older, proven path; SAE only where it is the only
            // way in.
            let chosen = if has(suite::AKM_PSK) {
                Akm::Psk
            } else if has(suite::AKM_PSK_SHA256) {
                Akm::PskSha256
            } else if has(suite::AKM_SAE) {
                Akm::Sae
            } else {
                return Err(Failure::Unsupported(security));
            };
            let required = rsn.caps & ie::RSN_CAP_MFPR != 0;
            pmf = chosen == Akm::Sae || required || chosen == Akm::PskSha256;
            let caps = if pmf { ie::RSN_CAP_MFPC | if chosen == Akm::Sae || required { ie::RSN_CAP_MFPR } else { 0 } } else { 0 };
            let mgmt = (pmf && rsn.group_mgmt.is_some_and(|m| m != suite::BIP_CMAC)).then_some(suite::BIP_CMAC);
            our_ie = ie::build_rsn(rsn.group, suite::CCMP, chosen.suite(), caps, mgmt);
            akm = Some(chosen);
            group = rsn.group;
        } else if let Some(wpa) = &bss.wpa {
            if !wpa.pairwise.contains(&suite::CCMP) || !matches!(wpa.group, suite::CCMP | suite::TKIP) {
                return Err(Failure::Cipher);
            }
            our_ie = ie::build_wpa(wpa.group, suite::CCMP, suite::AKM_PSK);
            akm = Some(Akm::Psk);
            wpa1 = true;
            group = wpa.group;
        }
        let pmk = match akm {
            Some(Akm::Psk | Akm::PskSha256) => psk(&req.password, &bss.ssid),
            _ => [0; 32],
        };
        let basic: Vec<u8> = bss.rates.iter().filter(|r| *r & 0x80 != 0).map(|r| r & 0x7f).collect();
        let conf = BssConf {
            bssid: bss.bssid,
            channel: bss.channel,
            beacon_interval: bss.interval,
            basic_rates: basic,
            ht: bss.ht && self.caps.ht_caps.is_some(),
            qos: bss.wmm,
        };
        Ok(Link {
            signal: bss.signal_dbm,
            bss,
            conf,
            password: req.password.clone(),
            security,
            akm,
            wpa1,
            group_cipher: group,
            pmf,
            our_ie,
            pmk,
            aid: 0,
            sae: None,
            sae_token: Vec::new(),
            supplicant: None,
            saw_message1: false,
            keys: Keys::default(),
            attempts: 0,
            deadline: 0,
            last_beacon: 0,
            probe_at: None,
            rx_seq: [None; 17],
        })
    }

    fn send_auth(&mut self, now: u64, radio: &mut dyn Radio) {
        let seq = self.next_seq();
        let own = self.own;
        let random = self.random;
        let Some(link) = self.link.as_mut() else { return };
        let bssid = link.bss.bssid;
        let frame = if link.akm == Some(Akm::Sae) {
            if link.sae.is_none() {
                let mut rng = |buf: &mut [u8]| random(buf);
                match Sae::new(&link.password, &own, &bssid, &mut rng) {
                    Ok(sae) => link.sae = Some(sae),
                    Err(_) => {
                        self.fail(radio, Failure::Sae("password element not found"));
                        return;
                    }
                }
            }
            let commit = link.sae.as_ref().map(|sae| sae.commit(&link.sae_token)).unwrap_or_default();
            link.deadline = now + SAE_WAIT_MS;
            frame::auth(&own, &bssid, frame::AUTH_SAE, 1, 0, &commit, seq)
        } else {
            link.deadline = now + AUTH_WAIT_MS;
            frame::auth(&own, &bssid, frame::AUTH_OPEN, 1, 0, &[], seq)
        };
        let _ = radio.transmit(&frame, TxOpts { no_ack: false, robust: true, hw_key: None });
    }

    fn send_assoc(&mut self, now: u64, radio: &mut dyn Radio) {
        let seq = self.next_seq();
        let own = self.own;
        let ht_caps = self.caps.ht_caps;
        let Some(link) = self.link.as_mut() else { return };
        let bss = &link.bss;
        let mut cap = frame::CAP_ESS;
        if link.security.secured() {
            cap |= frame::CAP_PRIVACY;
        }
        if !link.conf.channel.is_5ghz() {
            cap |= bss.capability & (frame::CAP_SHORT_PREAMBLE | frame::CAP_SHORT_SLOT);
        }
        let mut out = frame::mgmt_header(kind::ASSOC_REQ, &bss.bssid, &own, &bss.bssid, seq);
        out.extend_from_slice(&cap.to_le_bytes());
        out.extend_from_slice(&10u16.to_le_bytes());
        ie::push(&mut out, ie::id::SSID, &bss.ssid);
        let (rates, ext) = ie::our_rates(link.conf.channel.is_5ghz());
        // Echo the basic bit of the network's rates.
        let mark = |r: &u8| if link.conf.basic_rates.contains(&(r & 0x7f)) { r | 0x80 } else { *r };
        let rates: Vec<u8> = rates.iter().map(mark).collect();
        let ext: Vec<u8> = ext.iter().map(mark).collect();
        ie::push(&mut out, ie::id::RATES, &rates);
        if !ext.is_empty() {
            ie::push(&mut out, ie::id::EXT_RATES, &ext);
        }
        out.extend_from_slice(&link.our_ie);
        if link.conf.ht {
            if let Some(ht) = ht_caps {
                ie::push(&mut out, ie::id::HT_CAPS, &ht);
            }
        }
        if link.conf.qos {
            out.extend_from_slice(&ie::WMM_INFO);
        }
        link.deadline = now + ASSOC_WAIT_MS;
        let _ = radio.transmit(&out, TxOpts { no_ack: false, robust: true, hw_key: None });
    }

    fn fail(&mut self, radio: &mut dyn Radio, failure: Failure) {
        if self.link.take().is_some() {
            radio.clear_keys();
            let _ = radio.join(&Join::Idle);
        }
        if self.scan.is_none() {
            self.phase = Phase::Idle;
        }
        self.events.push_back(Event::Failed(failure));
    }

    /// Leave the network (the user disconnected, forgot it, or a new
    /// connection replaces it).
    pub fn disconnect(&mut self, now: u64, radio: &mut dyn Radio) {
        self.leave(now, radio, REASON_LEAVING, true);
    }

    fn leave(&mut self, _now: u64, radio: &mut dyn Radio, reason: u16, notify: bool) {
        let Some(link) = self.link.as_ref() else { return };
        let bssid = link.bss.bssid;
        if self.mlme && matches!(self.phase, Phase::Associating | Phase::Handshake | Phase::Connected) {
            radio.mlme_disconnect(reason);
        } else if matches!(self.phase, Phase::Associating | Phase::Handshake | Phase::Connected) {
            let seq = self.next_seq();
            let frame = frame::deauth(kind::DEAUTH, &self.own, &bssid, &bssid, reason, seq);
            let frame = self.protect_mgmt(frame);
            let _ = radio.transmit(&frame, TxOpts { no_ack: false, robust: true, hw_key: None });
        }
        let was_connected = self.phase == Phase::Connected;
        self.link = None;
        radio.clear_keys();
        let _ = radio.join(&Join::Idle);
        if self.scan.is_none() {
            self.phase = Phase::Idle;
        }
        if notify && was_connected {
            self.events.push_back(Event::Disconnected { reason, lost: false });
        }
    }

    // -----------------------------------------------------------------------
    // Timers
    // -----------------------------------------------------------------------

    /// Timers: scan steps, retries, the handshake deadline, beacon loss.
    pub fn poll(&mut self, now: u64, radio: &mut dyn Radio) {
        if self.scan.is_some() {
            self.scan_step(now, radio);
        }
        let Some(link) = self.link.as_mut() else { return };
        match self.phase {
            // Fullmac: the card retries by itself; only the last deadline is
            // ours, and beacon loss is the card's business too.
            Phase::Associating if self.mlme => {
                if now >= link.deadline {
                    radio.mlme_disconnect(REASON_LEAVING);
                    self.fail(radio, Failure::NoAssocAnswer);
                }
            }
            Phase::Connected if self.mlme => {}
            Phase::Authenticating if now >= link.deadline => {
                link.attempts += 1;
                if link.attempts >= AUTH_TRIES {
                    self.fail(radio, Failure::NoAuthAnswer);
                } else {
                    self.send_auth(now, radio);
                }
            }
            Phase::Associating if now >= link.deadline => {
                link.attempts += 1;
                if link.attempts >= ASSOC_TRIES {
                    self.fail(radio, Failure::NoAssocAnswer);
                } else {
                    self.send_assoc(now, radio);
                }
            }
            Phase::Handshake if now >= link.deadline => {
                // Message 1 came and message 3 never did: the access point
                // could not check our message 2 — the password is wrong.
                let failure = if link.saw_message1 { Failure::WrongPassword } else { Failure::NoHandshake };
                self.leave(now, radio, 15, false);
                self.fail(radio, failure);
            }
            Phase::Connected if self.scan.is_none() => {
                let silent = now.saturating_sub(link.last_beacon);
                match link.probe_at {
                    None if silent > BEACON_LOSS_MS => {
                        link.probe_at = Some(now);
                        let bssid = link.bss.bssid;
                        let ssid = link.bss.ssid.clone();
                        let five = link.conf.channel.is_5ghz();
                        let seq = self.next_seq();
                        let mut probe = frame::probe_request(&self.own, &ssid, five, None, seq);
                        probe[4..10].copy_from_slice(&bssid);
                        probe[16..22].copy_from_slice(&bssid);
                        let _ = radio.transmit(&probe, TxOpts { no_ack: false, robust: true, hw_key: None });
                    }
                    Some(at) if now.saturating_sub(at) > PROBE_WAIT_MS && link.last_beacon < at => {
                        self.link = None;
                        radio.clear_keys();
                        let _ = radio.join(&Join::Idle);
                        self.phase = Phase::Idle;
                        self.events.push_back(Event::Disconnected { reason: 0, lost: true });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    // -----------------------------------------------------------------------
    // Receive
    // -----------------------------------------------------------------------

    /// A frame from the card. Ethernet frames for the network stack are
    /// appended to `eth`.
    pub fn on_frame(&mut self, now: u64, radio: &mut dyn Radio, data: &[u8], info: &RxInfo, eth: &mut Vec<Vec<u8>>) {
        let Some(f) = Frame::parse(data) else { return };
        match f.kind() {
            kind::MGMT => self.on_mgmt(now, radio, data, info),
            kind::DATA => self.on_data(now, radio, data, info, eth),
            _ => {}
        }
    }

    fn ours(&self, f: &Frame<'_>) -> bool {
        let a1 = f.addr1();
        self.link.as_ref().is_some_and(|l| f.addr2() == l.bss.bssid) && (a1 == self.own || a1 == frame::BROADCAST)
    }

    fn on_mgmt(&mut self, now: u64, radio: &mut dyn Radio, data: &[u8], info: &RxInfo) {
        let f = Frame(data);
        let subtype = f.subtype();
        if subtype == kind::BEACON || subtype == kind::PROBE_RESP {
            if let Some(beacon) = frame::parse_beacon(data) {
                let bss = Bss::from_beacon(&beacon, info.channel, info.signal_dbm, now);
                if let Some(link) = self.link.as_mut() {
                    if bss.bssid == link.bss.bssid {
                        self.stats.beacons += 1;
                        link.last_beacon = now;
                        link.probe_at = None;
                        link.signal = ((i16::from(link.signal) * 7 + i16::from(info.signal_dbm)) / 8) as i8;
                    }
                }
                self.table.heard(bss);
            }
            return;
        }
        if !self.ours(&f) {
            return;
        }
        // Robust management frames under PMF arrive protected.
        let was_protected = f.protected() || info.decrypted;
        let plain;
        let data = if f.protected() {
            let Some(opened) = self.open_mgmt(data, info) else { return };
            plain = opened;
            &plain[..]
        } else {
            data
        };
        let f = Frame(data);
        match subtype {
            kind::AUTH => self.on_auth(now, radio, data),
            kind::ASSOC_RESP | kind::REASSOC_RESP => self.on_assoc(now, radio, data),
            kind::DEAUTH | kind::DISASSOC => {
                let pmf_on = self.link.as_ref().is_some_and(|l| l.pmf && l.keys.tk.is_some());
                if pmf_on && !was_protected {
                    // Unprotected deauthentication under PMF: forged or
                    // stale; ignore (the standard's SA Query is the
                    // access point's business here).
                    return;
                }
                let reason = f.body().get(..2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
                match self.phase {
                    Phase::Connected => {
                        self.link = None;
                        radio.clear_keys();
                        let _ = radio.join(&Join::Idle);
                        self.phase = if self.scan.is_some() { Phase::Scanning } else { Phase::Idle };
                        self.events.push_back(Event::Disconnected { reason, lost: false });
                    }
                    Phase::Handshake => {
                        let wrong = self.link.as_ref().is_some_and(|l| l.saw_message1) && matches!(reason, 2 | 15 | 23);
                        self.fail(radio, if wrong { Failure::WrongPassword } else { Failure::AssocRefused(reason) });
                    }
                    Phase::Authenticating | Phase::Associating => self.fail(radio, Failure::AuthRefused(reason)),
                    _ => {}
                }
            }
            kind::ACTION => self.on_action(radio, data),
            _ => {}
        }
    }

    fn open_mgmt(&mut self, data: &[u8], info: &RxInfo) -> Option<Vec<u8>> {
        if info.decrypted {
            let mut out = data.to_vec();
            out[1] &= !frame::PROTECTED;
            return Some(out);
        }
        let link = self.link.as_mut()?;
        let tk = link.keys.tk.as_ref()?;
        let (body, pn) = crypto::ccmp_decrypt(tk, data, 24)?;
        if pn <= link.keys.rx_pn[16] {
            self.stats.rx_replay += 1;
            return None;
        }
        link.keys.rx_pn[16] = pn;
        let mut out = data[..24].to_vec();
        out[1] &= !frame::PROTECTED;
        out.extend_from_slice(&body);
        Some(out)
    }

    /// Protect a robust management frame once PMF keys are in place.
    fn protect_mgmt(&mut self, frame: Vec<u8>) -> Vec<u8> {
        let Some(link) = self.link.as_mut() else { return frame };
        if !link.pmf || link.keys.hw_pairwise {
            return frame;
        }
        let Some(tk) = link.keys.tk.as_ref() else { return frame };
        link.keys.tx_pn += 1;
        crypto::ccmp_encrypt(tk, &frame, 24, link.keys.tx_pn, 0)
    }

    fn on_auth(&mut self, now: u64, radio: &mut dyn Radio, data: &[u8]) {
        if self.phase != Phase::Authenticating {
            return;
        }
        let Some(auth) = frame::parse_auth(data) else { return };
        let Some(link) = self.link.as_mut() else { return };
        if link.akm != Some(Akm::Sae) {
            if auth.algorithm != frame::AUTH_OPEN || auth.transaction != 2 {
                return;
            }
            if auth.status != 0 {
                self.fail(radio, Failure::AuthRefused(auth.status));
                return;
            }
            self.phase = Phase::Associating;
            if let Some(link) = self.link.as_mut() {
                link.attempts = 0;
            }
            self.send_assoc(now, radio);
            return;
        }
        if auth.algorithm != frame::AUTH_SAE {
            return;
        }
        match (auth.transaction, auth.status) {
            // Anti-clogging: repeat the commit with the token.
            (1, 76) => {
                link.sae_token = auth.body.get(2..).unwrap_or(&[]).to_vec();
                self.send_auth(now, radio);
            }
            (1, 0) => {
                let Some(sae) = link.sae.as_mut() else { return };
                if let Err(err) = sae.process_commit(auth.body) {
                    let why = match err {
                        crate::sae::SaeError::Group => "the router wants another group",
                        crate::sae::SaeError::Reflection => "reflected commit",
                        _ => "bad commit from the router",
                    };
                    self.fail(radio, Failure::Sae(why));
                    return;
                }
                let confirm = sae.confirm();
                let (own, bssid) = (self.own, link.bss.bssid);
                link.deadline = now + SAE_WAIT_MS;
                let seq = self.next_seq();
                let frame = frame::auth(&own, &bssid, frame::AUTH_SAE, 2, 0, &confirm, seq);
                let _ = radio.transmit(&frame, TxOpts { no_ack: false, robust: true, hw_key: None });
            }
            (2, 0) => {
                let Some(sae) = link.sae.as_ref() else { return };
                if sae.check_confirm(auth.body).is_err() {
                    self.fail(radio, Failure::WrongPassword);
                    return;
                }
                link.pmk = sae.pmk;
                link.attempts = 0;
                self.phase = Phase::Associating;
                self.send_assoc(now, radio);
            }
            (_, status) => self.fail(radio, if status == 0 { Failure::Sae("unexpected message") } else { Failure::AuthRefused(status) }),
        }
    }

    fn on_assoc(&mut self, now: u64, radio: &mut dyn Radio, data: &[u8]) {
        if self.phase != Phase::Associating {
            return;
        }
        let Some(answer) = frame::parse_assoc_response(data) else { return };
        if answer.status == 30 {
            // «Try again later» (PMF): the retry timer does it.
            return;
        }
        if answer.status != 0 {
            self.fail(radio, Failure::AssocRefused(answer.status));
            return;
        }
        let random = self.random;
        let own = self.own;
        let Some(link) = self.link.as_mut() else { return };
        link.aid = answer.aid;
        // The access point decides about QoS: WMM parameters in the answer.
        link.conf.qos = link.conf.qos && ie::vendor(answer.ies, ie::MS_OUI, 2).is_some();
        link.last_beacon = now;
        let _ = radio.join(&Join::Associated(link.conf.clone(), link.aid));
        match link.akm {
            None => self.authorize(now, radio),
            Some(akm) => {
                let setup = Setup { akm, wpa1: link.wpa1, group: link.group_cipher, our_ie: link.our_ie.clone(), pmk: link.pmk };
                link.supplicant = Some(Supplicant::new(setup, link.bss.bssid, own, random));
                link.deadline = now + HANDSHAKE_MS;
                self.phase = Phase::Handshake;
            }
        }
    }

    fn authorize(&mut self, now: u64, radio: &mut dyn Radio) {
        let Some(link) = self.link.as_mut() else { return };
        link.last_beacon = now;
        let _ = radio.join(&Join::Authorized(link.conf.clone(), link.aid));
        self.phase = Phase::Connected;
        if let Some(info) = self.link() {
            self.events.push_back(Event::Connected(info));
        }
    }

    fn on_action(&mut self, radio: &mut dyn Radio, data: &[u8]) {
        let body = Frame(data).body();
        if body.len() < 2 {
            return;
        }
        let Some(bssid) = self.link.as_ref().map(|l| l.bss.bssid) else { return };
        let reply_body: Vec<u8> = match (body[0], body[1]) {
            // Block ack: decline ADDBA (status 37), the access point then
            // sends single MPDUs.
            (3, 0) if body.len() >= 9 => {
                let mut out = alloc::vec![3, 1, body[2]];
                out.extend_from_slice(&37u16.to_le_bytes());
                out.extend_from_slice(&body[3..5]);
                out.extend_from_slice(&body[5..7]);
                out
            }
            // SA Query request → response with the same transaction id.
            (8, 0) if body.len() >= 4 => alloc::vec![8, 1, body[2], body[3]],
            _ => return,
        };
        let seq = self.next_seq();
        let mut frame = frame::mgmt_header(kind::ACTION, &bssid, &self.own, &bssid, seq);
        frame.extend_from_slice(&reply_body);
        let frame = self.protect_mgmt(frame);
        let _ = radio.transmit(&frame, TxOpts { no_ack: false, robust: true, hw_key: None });
    }

    fn on_data(&mut self, now: u64, radio: &mut dyn Radio, data: &[u8], info: &RxInfo, eth: &mut Vec<Vec<u8>>) {
        let f = Frame(data);
        if !matches!(self.phase, Phase::Handshake | Phase::Connected) {
            return;
        }
        let own = self.own;
        let Some(link) = self.link.as_mut() else { return };
        if f.flags() & (frame::TO_DS | frame::FROM_DS) != frame::FROM_DS || f.addr2() != link.bss.bssid {
            self.stats.rx_other_bss += 1;
            return;
        }
        if f.subtype() & 0x04 != 0 {
            return; // (QoS) null
        }
        let a1 = f.addr1();
        let unicast = a1 == own;
        if !unicast && a1[0] & 1 == 0 {
            return;
        }
        if !unicast && f.addr3() == own {
            return; // our own broadcast coming back
        }
        if f.flags() & frame::MORE_FRAGS != 0 || f.seq().1 != 0 {
            return; // fragments: not supported
        }
        let slot = if f.is_qos_data() { usize::from(f.tid()) } else { 16 };
        let (seq, _) = f.seq();
        if f.retry() && link.rx_seq[slot] == Some(seq) {
            self.stats.rx_dup += 1;
            return;
        }
        link.rx_seq[slot] = Some(seq);
        let hdr_len = f.header_len();
        let body: Vec<u8> = if f.protected() && !info.decrypted {
            let Some(at) = data.get(hdr_len + 3) else { return };
            if unicast {
                let Some(tk) = link.keys.tk.as_ref() else { return };
                match crypto::ccmp_decrypt(tk, data, hdr_len) {
                    Some((body, pn)) => {
                        // Non-QoS frames count with TID 0.
                        let counter = if slot == 16 { 0 } else { slot };
                        if pn <= link.keys.rx_pn[counter] {
                            self.stats.rx_replay += 1;
                            return;
                        }
                        link.keys.rx_pn[counter] = pn;
                        body
                    }
                    None => {
                        self.stats.rx_bad_crypto += 1;
                        return;
                    }
                }
            } else {
                let index = usize::from(at >> 6);
                let Some((key, last)) = link.keys.groups[index].as_mut() else {
                    self.stats.rx_bad_crypto += 1;
                    return;
                };
                let opened = match key {
                    GroupKey::Ccmp(aes) => crypto::ccmp_decrypt(aes, data, hdr_len),
                    GroupKey::Tkip(k) => crypto::tkip_decrypt(k, data, hdr_len, &a1, &f.addr3(), f.tid()).ok(),
                };
                match opened {
                    Some((body, pn)) if pn > *last || *last == 0 => {
                        *last = pn;
                        body
                    }
                    Some(_) => {
                        self.stats.rx_replay += 1;
                        return;
                    }
                    None => {
                        self.stats.rx_bad_crypto += 1;
                        return;
                    }
                }
            }
        } else {
            let body = data[hdr_len..].to_vec();
            // Plaintext after the keys: only EAPOL may pass.
            let keyed = link.keys.tk.is_some() && !link.keys.hw_pairwise;
            if keyed && !info.decrypted && !(body.len() >= 8 && body[6..8] == ETH_EAPOL.to_be_bytes()) {
                self.stats.rx_bad_crypto += 1;
                return;
            }
            body
        };
        let mut frames = Vec::new();
        data::to_ethernet(&data[..hdr_len], &body, &mut frames);
        for frame in frames {
            if frame.len() >= 14 && frame[12..14] == ETH_EAPOL.to_be_bytes() {
                self.on_eapol(now, radio, &frame[14..]);
            } else if self.phase == Phase::Connected {
                self.stats.rx_data += 1;
                eth.push(frame);
            }
        }
    }

    fn on_eapol(&mut self, now: u64, radio: &mut dyn Radio, eapol: &[u8]) {
        let Some(link) = self.link.as_mut() else { return };
        let Some(supplicant) = link.supplicant.as_mut() else { return };
        if wpa::parse(eapol).is_some_and(|k| k.info & wpa::info::PAIRWISE != 0 && k.info & wpa::info::MIC == 0) {
            link.saw_message1 = true;
        }
        let mut out = Vec::new();
        supplicant.on_eapol(eapol, &mut out);
        for output in out {
            match output {
                Output::Send(body) => self.send_eapol(radio, &body),
                Output::Pairwise(tk) => self.install_pairwise(radio, tk),
                Output::Group(index, key, rsc) => self.install_group(radio, index, &key, rsc),
                Output::Igtk(index, key, _) => {
                    let peer = self.link.as_ref().map_or([0; 6], |l| l.bss.bssid);
                    let _ = radio.set_key(&Key { cipher: Cipher::BipCmac, pairwise: false, index: index as u8, key: &key, peer });
                }
                Output::Done => {
                    if self.phase == Phase::Handshake {
                        self.authorize(now, radio);
                    }
                }
                Output::Fail(supplicant::Failure::WrongPassword) => {
                    self.leave(now, radio, 15, false);
                    self.fail(radio, Failure::WrongPassword);
                    return;
                }
                Output::Fail(supplicant::Failure::Protocol(why)) => {
                    if self.phase == Phase::Handshake {
                        self.leave(now, radio, 15, false);
                        self.fail(radio, Failure::Handshake(why));
                        return;
                    }
                }
            }
        }
    }

    fn install_pairwise(&mut self, radio: &mut dyn Radio, tk: [u8; 16]) {
        let Some(link) = self.link.as_mut() else { return };
        let hw = radio.set_key(&Key { cipher: Cipher::Ccmp, pairwise: true, index: 0, key: &tk, peer: link.bss.bssid }).is_ok();
        link.keys.hw_pairwise = hw;
        link.keys.tk = Some(Aes128::new(&tk));
        link.keys.tx_pn = 0;
        link.keys.rx_pn = [0; 17];
    }

    fn install_group(&mut self, radio: &mut dyn Radio, index: u8, key: &[u8], rsc: u64) {
        let Some(link) = self.link.as_mut() else { return };
        let cipher = if link.group_cipher == suite::TKIP { Cipher::Tkip } else { Cipher::Ccmp };
        let hw = radio.set_key_rsc(&Key { cipher, pairwise: false, index, key, peer: [0xff; 6] }, rsc).is_ok();
        link.keys.hw_group = hw;
        let group = match cipher {
            Cipher::Tkip if key.len() >= 32 => GroupKey::Tkip(key.to_vec()),
            _ if key.len() >= 16 => {
                let mut k = [0u8; 16];
                k.copy_from_slice(&key[..16]);
                GroupKey::Ccmp(Aes128::new(&k))
            }
            _ => return,
        };
        link.keys.groups[usize::from(index & 3)] = Some((group, rsc));
    }

    fn send_eapol(&mut self, radio: &mut dyn Radio, body: &[u8]) {
        let Some(bssid) = self.link.as_ref().map(|l| l.bss.bssid) else { return };
        let mut eth = Vec::with_capacity(14 + body.len());
        eth.extend_from_slice(&bssid);
        eth.extend_from_slice(&self.own);
        eth.extend_from_slice(&ETH_EAPOL.to_be_bytes());
        eth.extend_from_slice(body);
        if self.mlme {
            let _ = radio.send_eth(&eth);
            return;
        }
        let _ = self.transmit_data(radio, &eth, true);
    }

    // -----------------------------------------------------------------------
    // Fullmac (13.12): the card does the MLME itself
    // -----------------------------------------------------------------------

    /// Ask a fullmac card to join the access point `begin` chose (the link
    /// is in place, its RSN element and PMK ready).
    fn mlme_join(&mut self, now: u64, radio: &mut dyn Radio) {
        let Some(link) = self.link.as_mut() else { return };
        if link.akm == Some(Akm::Sae) {
            // SAE needs the authentication frames, which the host's
            // mac80211 would have to pass up to us (later).
            self.fail(radio, Failure::Sae("через драйвер Linux WPA3 пока не поддерживается, подключитесь к сети WPA2"));
            return;
        }
        if link.wpa1 {
            let security = link.security;
            self.fail(radio, Failure::Unsupported(security));
            return;
        }
        let secured = link.akm.is_some();
        let request = MlmeConnect {
            bssid: link.bss.bssid,
            channel: link.conf.channel,
            ssid: link.bss.ssid.clone(),
            auth: MlmeAuth::Open,
            pairwise: if secured { suite::CCMP } else { 0 },
            group: if secured { link.group_cipher } else { 0 },
            akm: link.akm.map_or(0, Akm::suite),
            ie: link.our_ie.clone(),
        };
        link.deadline = now + MLME_CONNECT_MS;
        link.attempts = 0;
        self.early_eapol.clear();
        self.phase = Phase::Associating;
        match radio.mlme_connect(&request) {
            Ok(()) => {}
            Err(RadioError::Failed(why)) => self.fail(radio, Failure::Radio(why)),
            Err(_) => self.fail(radio, Failure::Radio("адаптер не принял подключение")),
        }
    }

    /// Fullmac cards: take the card's events and received Ethernet frames
    /// (the kernel's Wi-Fi task calls this every turn; for a softmac card it
    /// does nothing). EAPOL goes to the supplicant, the rest - once connected
    /// - is appended to `eth` for the network stack.
    pub fn poll_mlme(&mut self, now: u64, radio: &mut dyn Radio, eth: &mut Vec<Vec<u8>>) {
        if !self.mlme {
            return;
        }
        for _ in 0..64 {
            let Some(event) = radio.mlme_event() else { break };
            self.on_mlme_event(now, radio, event);
        }
        let mut buf = alloc::vec![0u8; 2048];
        for _ in 0..64 {
            let Some(len) = radio.receive_eth(&mut buf) else { break };
            let frame = &buf[..len.min(buf.len())];
            if frame.len() < 14 {
                continue;
            }
            if frame[12..14] == ETH_EAPOL.to_be_bytes() {
                if self.phase == Phase::Associating {
                    // Message 1 overtook the card's "connected": keep it.
                    if self.early_eapol.len() < 4 {
                        self.early_eapol.push(frame[14..].to_vec());
                    }
                } else {
                    self.on_eapol(now, radio, &frame[14..]);
                }
            } else if self.phase == Phase::Connected {
                self.stats.rx_data += 1;
                eth.push(frame.to_vec());
            }
        }
    }

    fn on_mlme_event(&mut self, now: u64, radio: &mut dyn Radio, event: MlmeEvent) {
        match event {
            MlmeEvent::Bss { bssid, channel, signal_dbm, capability, interval, tsf, ies } => {
                let info = frame::BeaconInfo { bssid, tsf, interval, capability, ies: &ies };
                let bss = Bss::from_beacon(&info, channel, signal_dbm, now);
                if let Some(link) = self.link.as_mut() {
                    if bss.bssid == link.bss.bssid {
                        self.stats.beacons += 1;
                        link.last_beacon = now;
                        link.signal = ((i16::from(link.signal) * 7 + i16::from(signal_dbm)) / 8) as i8;
                    }
                }
                self.table.heard(bss);
            }
            MlmeEvent::ScanDone { .. } => {
                if self.scan.is_some() {
                    self.finish_scan(now, radio);
                }
            }
            MlmeEvent::Connected { aid, .. } => {
                if self.phase != Phase::Associating {
                    return;
                }
                let random = self.random;
                let own = self.own;
                let Some(link) = self.link.as_mut() else { return };
                link.aid = aid;
                link.last_beacon = now;
                let _ = radio.join(&Join::Associated(link.conf.clone(), aid));
                match link.akm {
                    None => self.authorize(now, radio),
                    Some(akm) => {
                        let setup =
                            Setup { akm, wpa1: link.wpa1, group: link.group_cipher, our_ie: link.our_ie.clone(), pmk: link.pmk };
                        link.supplicant = Some(Supplicant::new(setup, link.bss.bssid, own, random));
                        link.deadline = now + HANDSHAKE_MS;
                        self.phase = Phase::Handshake;
                    }
                }
                for eapol in core::mem::take(&mut self.early_eapol) {
                    self.on_eapol(now, radio, &eapol);
                }
            }
            MlmeEvent::ConnectFailed { status, timed_out } => {
                if self.phase == Phase::Associating {
                    let failure = if timed_out || status == 0 { Failure::NoAssocAnswer } else { Failure::AssocRefused(status) };
                    self.fail(radio, failure);
                }
            }
            MlmeEvent::Disconnected { reason, local } => match self.phase {
                Phase::Connected => {
                    self.link = None;
                    radio.clear_keys();
                    let _ = radio.join(&Join::Idle);
                    self.phase = if self.scan.is_some() { Phase::Scanning } else { Phase::Idle };
                    // Lost by the card itself (beacons, the host restarted):
                    // as our own beacon loss - the kernel joins again.
                    self.events.push_back(Event::Disconnected { reason, lost: local && reason != REASON_LEAVING });
                }
                Phase::Handshake => {
                    let wrong = self.link.as_ref().is_some_and(|l| l.saw_message1) && matches!(reason, 2 | 15 | 23);
                    self.fail(radio, if wrong { Failure::WrongPassword } else { Failure::AssocRefused(reason) });
                }
                // A local one here is the late end of the network we left
                // for this one, not about this connection.
                Phase::Associating if !local => self.fail(radio, Failure::AuthRefused(reason)),
                _ => {}
            },
        }
    }

    // -----------------------------------------------------------------------
    // Transmit
    // -----------------------------------------------------------------------

    /// Send an Ethernet frame from the network stack.
    pub fn send(&mut self, radio: &mut dyn Radio, eth: &[u8]) -> Result<(), RadioError> {
        if self.phase != Phase::Connected {
            return Err(RadioError::Failed("not connected"));
        }
        if self.scan.is_some() && !self.mlme {
            return Err(RadioError::Busy);
        }
        let result = if self.mlme { radio.send_eth(eth) } else { self.transmit_data(radio, eth, false) };
        match result {
            Ok(()) => self.stats.tx_data += 1,
            // The card is full, the caller sends the frame again.
            Err(RadioError::Busy) => {}
            Err(_) => self.stats.tx_failed += 1,
        }
        result
    }

    fn transmit_data(&mut self, radio: &mut dyn Radio, eth: &[u8], robust: bool) -> Result<(), RadioError> {
        let own = self.own;
        let (qos, bssid) = match self.link.as_ref() {
            Some(link) => (link.conf.qos, link.bss.bssid),
            None => return Err(RadioError::Failed("not associated")),
        };
        let seq = if qos {
            self.qos_seq = (self.qos_seq + 1) & 0xfff;
            self.qos_seq
        } else {
            self.next_seq()
        };
        let frame = data::from_ethernet(eth, &own, &bssid, qos, 0, seq).ok_or(RadioError::Failed("short frame"))?;
        let Some(link) = self.link.as_mut() else { return Err(RadioError::Failed("not associated")) };
        let hdr_len = Frame(&frame).header_len();
        let (frame, hw_key) = match (&link.keys.tk, link.keys.hw_pairwise) {
            (Some(_), true) => (frame, Some(0)),
            (Some(tk), false) => {
                link.keys.tx_pn += 1;
                (crypto::ccmp_encrypt(tk, &frame, hdr_len, link.keys.tx_pn, 0), None)
            }
            (None, _) => (frame, None),
        };
        radio.transmit(&frame, TxOpts { no_ack: false, robust, hw_key })
    }

    /// Null data frame with or without the power management bit.
    fn send_null(&mut self, radio: &mut dyn Radio, sleep: bool) {
        let Some(bssid) = self.link.as_ref().map(|l| l.bss.bssid) else { return };
        let seq = self.next_seq();
        let mut frame = frame::mgmt_header(0, &bssid, &self.own, &bssid, seq);
        frame[0] = (kind::NULL << 4) | (kind::DATA << 2);
        frame[1] = frame::TO_DS | if sleep { frame::PWR_MGT } else { 0 };
        let _ = radio.transmit(&frame, TxOpts { no_ack: false, robust: true, hw_key: None });
    }
}

/// PMK from a passphrase (8–63 characters) or 64 hex digits.
#[must_use]
pub fn psk(password: &[u8], ssid: &[u8]) -> [u8; 32] {
    if password.len() == 64 && password.iter().all(u8::is_ascii_hexdigit) {
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            let text = core::str::from_utf8(&password[2 * i..2 * i + 2]).unwrap_or("00");
            *byte = u8::from_str_radix(text, 16).unwrap_or(0);
        }
        return out;
    }
    wpa::pmk(password, ssid)
}
