//! The station against the test access point on a simulated air: scan,
//! join (open, WPA2, WPA2 with a TKIP group, WPA3-SAE), wrong passwords,
//! DHCP through the group key, ping, beacon loss; and (13.12) the same through
//! a fullmac card - the shape of the Linux driver host.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::ap::{AccessPoint, ApConfig, ApSecurity, Services};
use crate::radio::{Caps, Channel, Radio, RadioError, RxInfo, TxOpts};
use crate::station::{ConnectRequest, Event, Failure, Phase, Station};

static SEED: AtomicU64 = AtomicU64::new(0x1234_5678_9abc_def1);

fn rng(buf: &mut [u8]) {
    for byte in buf.iter_mut() {
        let mut x = SEED.load(Ordering::Relaxed);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        SEED.store(x, Ordering::Relaxed);
        *byte = x as u8;
    }
}

struct FakeRadio {
    mac: [u8; 6],
    channel: Channel,
    out: Vec<(Channel, Vec<u8>)>,
    inbox: VecDeque<(Channel, Vec<u8>)>,
}

impl Radio for FakeRadio {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn product(&self) -> &'static str {
        "Fake radio"
    }
    fn address(&self) -> [u8; 6] {
        self.mac
    }
    fn caps(&self) -> Caps {
        Caps { band_2ghz: true, band_5ghz: true, hw_scan: false, ht_caps: Some(crate::ie::default_ht_caps(1)), max_power_dbm: 20 }
    }
    fn set_channel(&mut self, channel: Channel) -> Result<(), RadioError> {
        self.channel = channel;
        Ok(())
    }
    fn transmit(&mut self, frame: &[u8], _opts: TxOpts) -> Result<(), RadioError> {
        self.out.push((self.channel, frame.to_vec()));
        Ok(())
    }
    fn receive(&mut self, buf: &mut [u8]) -> Option<RxInfo> {
        while let Some((channel, frame)) = self.inbox.pop_front() {
            if channel != self.channel {
                continue; // the radio was elsewhere
            }
            buf[..frame.len()].copy_from_slice(&frame);
            return Some(RxInfo { len: frame.len(), signal_dbm: -45, channel, decrypted: false });
        }
        None
    }
}

struct World {
    now: u64,
    sta: Station,
    radio: FakeRadio,
    ap: AccessPoint,
    net: Services,
    events: Vec<Event>,
    eth: Vec<Vec<u8>>,
    air_log: Vec<Vec<u8>>,
    ap_on: bool,
}

const STA: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
const BSSID: [u8; 6] = [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0x01];

fn world(security: ApSecurity, channel: u8) -> World {
    let mut radio = FakeRadio { mac: STA, channel: Channel::new(1), out: Vec::new(), inbox: VecDeque::new() };
    let sta = Station::new(&radio, rng);
    let _ = radio.set_channel(Channel::new(1));
    let cfg = ApConfig { ssid: b"FossAiTest".to_vec(), bssid: BSSID, channel: Channel::new(channel), security, country: Some(*b"RU") };
    World { now: 1_000, sta, radio, ap: AccessPoint::new(cfg, rng), net: Services::new(BSSID), events: Vec::new(), eth: Vec::new(), air_log: Vec::new(), ap_on: true }
}

impl World {
    fn tick(&mut self) {
        self.now += 1;
        self.sta.poll(self.now, &mut self.radio);
        let sent: Vec<(Channel, Vec<u8>)> = core::mem::take(&mut self.radio.out);
        let ap_channel = self.ap.cfg.channel;
        for (channel, frame) in sent {
            self.air_log.push(frame.clone());
            if !self.ap_on {
                continue;
            }
            let (air, up) = self.ap.on_frame(self.now, &frame, channel);
            for f in air {
                self.radio.inbox.push_back((ap_channel, f));
            }
            for eth in up {
                for reply in self.net.handle(&eth) {
                    for f in self.ap.send_ethernet(&reply) {
                        self.radio.inbox.push_back((ap_channel, f));
                    }
                }
            }
        }
        if self.ap_on {
            for f in self.ap.poll(self.now) {
                self.radio.inbox.push_back((ap_channel, f));
            }
        }
        let mut buf = [0u8; 4096];
        while let Some(info) = self.radio.receive(&mut buf) {
            let frame = buf[..info.len].to_vec();
            self.sta.on_frame(self.now, &mut self.radio, &frame, &info, &mut self.eth);
        }
        while let Some(event) = self.sta.next_event() {
            self.events.push(event);
        }
    }

    fn run_until(&mut self, max_ms: u64, done: impl Fn(&World) -> bool) -> bool {
        for _ in 0..max_ms {
            self.tick();
            if done(self) {
                return true;
            }
        }
        false
    }

    fn connect(&mut self, password: &[u8]) -> Option<Event> {
        let req = ConnectRequest { ssid: b"FossAiTest".to_vec(), password: password.to_vec(), bssid: None };
        self.sta.connect(self.now, &mut self.radio, req);
        self.run_until(20_000, |w| w.events.iter().any(|e| matches!(e, Event::Connected(_) | Event::Failed(_))));
        self.events.iter().find(|e| matches!(e, Event::Connected(_) | Event::Failed(_))).cloned()
    }

    fn send(&mut self, eth: &[u8]) {
        self.sta.send(&mut self.radio, eth).unwrap();
    }
}

fn arp_request() -> Vec<u8> {
    let mut f = alloc::vec![0xff; 6];
    f.extend_from_slice(&STA);
    f.extend_from_slice(&[0x08, 0x06, 0, 1, 0x08, 0, 6, 4, 0, 1]);
    f.extend_from_slice(&STA);
    f.extend_from_slice(&[192, 168, 77, 10]);
    f.extend_from_slice(&[0; 6]);
    f.extend_from_slice(&[192, 168, 77, 1]);
    f
}

fn ping() -> Vec<u8> {
    let mut f = BSSID.to_vec();
    f.extend_from_slice(&STA);
    f.extend_from_slice(&[0x08, 0x00]);
    let mut icmp = alloc::vec![8, 0, 0, 0, 0x12, 0x34, 0, 1];
    icmp.extend_from_slice(&[0xab; 1400]);
    let sum = crate::ap::checksum(&icmp);
    icmp[2..4].copy_from_slice(&sum.to_be_bytes());
    let mut ip = alloc::vec![0x45, 0, 0, 0, 0, 0, 0x40, 0, 64, 1, 0, 0, 192, 168, 77, 10, 192, 168, 77, 1];
    ip[2..4].copy_from_slice(&((20 + icmp.len()) as u16).to_be_bytes());
    let sum = crate::ap::checksum(&ip);
    ip[10..12].copy_from_slice(&sum.to_be_bytes());
    f.extend_from_slice(&ip);
    f.extend_from_slice(&icmp);
    f
}

fn dhcp_discover() -> Vec<u8> {
    let mut f = alloc::vec![0xff; 6];
    f.extend_from_slice(&STA);
    f.extend_from_slice(&[0x08, 0x00]);
    let mut msg = alloc::vec![0u8; 240];
    msg[0] = 1;
    msg[1] = 1;
    msg[2] = 6;
    msg[4..8].copy_from_slice(&[1, 2, 3, 4]);
    msg[10] = 0x80; // broadcast flag
    msg[28..34].copy_from_slice(&STA);
    msg[236..240].copy_from_slice(&[99, 130, 83, 99]);
    msg.extend_from_slice(&[53, 1, 1, 255]);
    let mut udp = Vec::new();
    udp.extend_from_slice(&68u16.to_be_bytes());
    udp.extend_from_slice(&67u16.to_be_bytes());
    udp.extend_from_slice(&((8 + msg.len()) as u16).to_be_bytes());
    udp.extend_from_slice(&[0, 0]);
    udp.extend_from_slice(&msg);
    let mut ip = alloc::vec![0x45, 0, 0, 0, 0, 0, 0, 0, 64, 17, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255];
    ip[2..4].copy_from_slice(&((20 + udp.len()) as u16).to_be_bytes());
    let sum = crate::ap::checksum(&ip);
    ip[10..12].copy_from_slice(&sum.to_be_bytes());
    f.extend_from_slice(&ip);
    f.extend_from_slice(&udp);
    f
}

/// After joining: ARP (unicast answer), ping of 1.4 KB (two air parts in the
/// harness, CCMP here), DHCP (the offer is broadcast — group key).
fn traffic(w: &mut World) {
    w.send(&arp_request());
    assert!(w.run_until(200, |w| w.eth.iter().any(|f| f[12..14] == [0x08, 0x06] && f[20..22] == [0, 2])), "no ARP reply");
    w.send(&ping());
    assert!(w.run_until(200, |w| w.eth.iter().any(|f| f.len() > 34 && f[23] == 1 && f[34] == 0)), "no echo reply");
    w.send(&dhcp_discover());
    assert!(w.run_until(200, |w| w.eth.iter().any(|f| f[0] == 0xff && f.len() > 42 && f[34..38] == [0, 67, 0, 68])), "no DHCP offer");
}

#[test]
fn scan_finds_the_network_and_hears_russia() {
    let mut w = world(ApSecurity::Open, 6);
    w.sta.scan(w.now, &mut w.radio, &[]);
    assert!(w.run_until(10_000, |w| w.events.iter().any(|e| matches!(e, Event::ScanDone))));
    let nets = w.sta.table.networks();
    assert_eq!(nets.len(), 1);
    assert_eq!(nets[0].name(), "FossAiTest");
    assert_eq!(nets[0].channel.number, 6);
    assert_eq!(w.sta.country, crate::regdom::Country::Ru);
    assert_eq!(w.sta.phase(), Phase::Idle);
}

#[test]
fn open_network() {
    let mut w = world(ApSecurity::Open, 11);
    let Some(Event::Connected(info)) = w.connect(b"") else { panic!("{:?}", w.events) };
    assert_eq!(info.channel.number, 11);
    traffic(&mut w);
}

#[test]
fn wpa2_personal() {
    let mut w = world(ApSecurity::Wpa2(b"fossai-password".to_vec()), 1);
    let Some(Event::Connected(info)) = w.connect(b"fossai-password") else { panic!("{:?} {:?}", w.events, w.ap.log) };
    assert_eq!(info.security, crate::bss::Security::Wpa2Personal);
    let before = w.air_log.len();
    traffic(&mut w);
    // Message 4 reached the access point (it is processed a tick later).
    assert_eq!(w.ap.keyed(), 1);
    // Every data frame after the handshake is protected (message 4 itself
    // goes out in the clear, a tick after the event).
    let eapol = |f: &[u8]| {
        let at = crate::frame::header_len(f) + 6;
        f.get(at..at + 2) == Some(&[0x88, 0x8e][..])
    };
    let data: Vec<&Vec<u8>> = w.air_log[before..].iter().filter(|f| f[0] & 0x0c == 0x08 && f[0] & 0x40 == 0 && !eapol(f)).collect();
    assert!(!data.is_empty() && data.iter().all(|f| f[1] & 0x40 != 0));
}

#[test]
fn wpa2_wrong_password() {
    let mut w = world(ApSecurity::Wpa2(b"fossai-password".to_vec()), 1);
    let Some(Event::Failed(failure)) = w.connect(b"not-the-password") else { panic!("{:?}", w.events) };
    assert_eq!(failure, Failure::WrongPassword);
    assert_eq!(w.sta.phase(), Phase::Idle);
}

#[test]
fn wpa2_with_tkip_group() {
    let mut w = world(ApSecurity::Wpa2TkipGroup(b"mixed-router".to_vec()), 9);
    let Some(Event::Connected(info)) = w.connect(b"mixed-router") else { panic!("{:?} {:?}", w.events, w.ap.log) };
    assert_eq!(info.group_cipher, "TKIP");
    traffic(&mut w);
}

#[test]
fn wpa3_sae() {
    let mut w = world(ApSecurity::Wpa3(b"wpa3 pass".to_vec()), 6);
    let Some(Event::Connected(info)) = w.connect(b"wpa3 pass") else { panic!("{:?} {:?}", w.events, w.ap.log) };
    assert_eq!(info.security, crate::bss::Security::Wpa3Personal);
    assert!(info.pmf);
    traffic(&mut w);
}

#[test]
fn wpa3_wrong_password() {
    let mut w = world(ApSecurity::Wpa3(b"wpa3 pass".to_vec()), 6);
    let Some(Event::Failed(failure)) = w.connect(b"wrong pass") else { panic!("{:?}", w.events) };
    assert!(matches!(failure, Failure::AuthRefused(15) | Failure::WrongPassword), "{failure:?}");
}

#[test]
fn missing_network_and_beacon_loss() {
    let mut w = world(ApSecurity::Open, 3);
    let req = ConnectRequest { ssid: b"Nowhere".to_vec(), password: Vec::new(), bssid: None };
    w.sta.connect(w.now, &mut w.radio, req);
    assert!(w.run_until(20_000, |w| w.events.iter().any(|e| matches!(e, Event::Failed(Failure::NotFound)))));
    w.events.clear();
    assert!(matches!(w.connect(b""), Some(Event::Connected(_))));
    w.ap_on = false;
    assert!(w.run_until(15_000, |w| w.events.iter().any(|e| matches!(e, Event::Disconnected { lost: true, .. }))));
    assert_eq!(w.sta.phase(), Phase::Idle);
}

#[test]
fn leaving_sends_deauthentication() {
    let mut w = world(ApSecurity::Wpa2(b"fossai-password".to_vec()), 1);
    assert!(matches!(w.connect(b"fossai-password"), Some(Event::Connected(_))));
    w.sta.disconnect(w.now, &mut w.radio);
    w.tick();
    assert!(w.ap.log.iter().any(|l| l.contains("station left")));
    assert!(w.events.iter().any(|e| matches!(e, Event::Disconnected { lost: false, .. })));
}

// ---------------------------------------------------------------------------
// Fullmac (13.12): a card that scans and associates by itself - as the Linux
// driver host with mac80211 does. The mock plays mac80211 against the same
// test access point: probe, open authentication, association with our RSN
// element, CCMP with the keys the station installs; the station keeps the
// 4-way handshake over EAPOL in Ethernet frames.
// ---------------------------------------------------------------------------

use crate::radio::{Cipher, Join, Key, MlmeAuth, MlmeConnect, MlmeEvent};

#[derive(Default)]
struct Fullmac {
    mac: [u8; 6],
    /// 802.11 frames for the access point.
    out: Vec<Vec<u8>>,
    events: VecDeque<MlmeEvent>,
    eth_in: VecDeque<Vec<u8>>,
    scan_until: Option<u64>,
    now: u64,
    target: Option<MlmeConnect>,
    associated: bool,
    seq: u16,
    tk: Option<crate::crypto::Aes128>,
    pn: u64,
    gtk: Option<(u8, crate::crypto::Aes128)>,
    authorized: bool,
    /// (pairwise, index, cipher, rsc) of every key installed.
    keys: Vec<(bool, u8, Cipher, u64)>,
    /// Raw 802.11 frames the station tried to send (must stay 0).
    raw_tx: usize,
    disconnects: usize,
    /// Hold "connected" back a few ms (as cfg80211's workqueue does), so
    /// message 1 comes first.
    late_connect: bool,
    late: Vec<(u64, MlmeEvent)>,
}

impl Fullmac {
    fn next_seq(&mut self) -> u16 {
        self.seq = (self.seq + 1) & 0xfff;
        self.seq
    }

    /// A frame from the access point (what the card's firmware hears).
    fn hear(&mut self, data: &[u8], channel: Channel) {
        let Some(f) = crate::frame::Frame::parse(data) else { return };
        let mgmt = f.kind() == crate::frame::kind::MGMT;
        if mgmt && matches!(f.subtype(), crate::frame::kind::BEACON | crate::frame::kind::PROBE_RESP) {
            if self.scan_until.is_some() {
                if let Some(b) = crate::frame::parse_beacon(data) {
                    self.events.push_back(MlmeEvent::Bss {
                        bssid: b.bssid,
                        channel,
                        signal_dbm: -50,
                        capability: b.capability,
                        interval: b.interval,
                        tsf: b.tsf,
                        ies: b.ies.to_vec(),
                    });
                }
            }
            return;
        }
        if f.addr1() != self.mac && f.addr1() != crate::frame::BROADCAST {
            return;
        }
        let Some(target) = self.target.clone() else { return };
        if f.addr2() != target.bssid {
            return;
        }
        if mgmt {
            match f.subtype() {
                crate::frame::kind::AUTH => {
                    let Some(auth) = crate::frame::parse_auth(data) else { return };
                    if auth.status != 0 {
                        self.target = None;
                        self.events.push_back(MlmeEvent::ConnectFailed { status: auth.status, timed_out: false });
                        return;
                    }
                    let seq = self.next_seq();
                    let mut req = crate::frame::mgmt_header(crate::frame::kind::ASSOC_REQ, &target.bssid, &self.mac, &target.bssid, seq);
                    let cap = crate::frame::CAP_ESS | if target.pairwise != 0 { crate::frame::CAP_PRIVACY } else { 0 };
                    req.extend_from_slice(&cap.to_le_bytes());
                    req.extend_from_slice(&10u16.to_le_bytes());
                    crate::ie::push(&mut req, crate::ie::id::SSID, &target.ssid);
                    crate::ie::push(&mut req, crate::ie::id::RATES, &[0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
                    req.extend_from_slice(&target.ie);
                    self.out.push(req);
                }
                crate::frame::kind::ASSOC_RESP => {
                    let Some(answer) = crate::frame::parse_assoc_response(data) else { return };
                    if answer.status != 0 {
                        self.target = None;
                        self.events.push_back(MlmeEvent::ConnectFailed { status: answer.status, timed_out: false });
                        return;
                    }
                    self.associated = true;
                    let event = MlmeEvent::Connected { bssid: target.bssid, channel: Some(target.channel), aid: answer.aid };
                    if self.late_connect {
                        self.late.push((self.now + 3, event));
                    } else {
                        self.events.push_back(event);
                    }
                }
                crate::frame::kind::DEAUTH | crate::frame::kind::DISASSOC => {
                    let reason = f.body().get(..2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
                    self.drop_link();
                    self.events.push_back(MlmeEvent::Disconnected { reason, local: false });
                }
                _ => {}
            }
            return;
        }
        if f.kind() != crate::frame::kind::DATA || !self.associated {
            return;
        }
        let hdr_len = f.header_len();
        let body = if f.protected() {
            let opened = if f.addr1() == self.mac {
                self.tk.as_ref().and_then(|tk| crate::crypto::ccmp_decrypt(tk, data, hdr_len))
            } else {
                let index = data.get(hdr_len + 3).map_or(0, |b| b >> 6);
                self.gtk.as_ref().filter(|(i, _)| *i == index).and_then(|(_, k)| crate::crypto::ccmp_decrypt(k, data, hdr_len))
            };
            let Some((body, _)) = opened else { return };
            body
        } else {
            data[hdr_len..].to_vec()
        };
        let mut frames = Vec::new();
        crate::data::to_ethernet(&data[..hdr_len], &body, &mut frames);
        self.eth_in.extend(frames);
    }

    fn drop_link(&mut self) {
        self.target = None;
        self.associated = false;
        self.tk = None;
        self.gtk = None;
        self.authorized = false;
    }
}

impl Radio for Fullmac {
    fn name(&self) -> &'static str {
        "fullmac"
    }
    fn product(&self) -> &'static str {
        "Fake fullmac card"
    }
    fn address(&self) -> [u8; 6] {
        self.mac
    }
    fn caps(&self) -> Caps {
        Caps { band_2ghz: true, band_5ghz: true, hw_scan: true, ht_caps: Some(crate::ie::default_ht_caps(1)), max_power_dbm: 20 }
    }
    fn set_channel(&mut self, _channel: Channel) -> Result<(), RadioError> {
        Ok(())
    }
    fn transmit(&mut self, _frame: &[u8], _opts: TxOpts) -> Result<(), RadioError> {
        self.raw_tx += 1;
        Err(RadioError::Unsupported)
    }
    fn receive(&mut self, _buf: &mut [u8]) -> Option<RxInfo> {
        None
    }
    fn tick(&mut self, now_ms: u64) {
        self.now = now_ms;
        while let Some(at) = self.late.iter().position(|(due, _)| *due <= now_ms) {
            let (_, event) = self.late.remove(at);
            self.events.push_back(event);
        }
        if self.scan_until.is_some_and(|until| now_ms >= until) {
            self.scan_until = None;
            self.events.push_back(MlmeEvent::ScanDone { aborted: false });
        }
    }
    fn join(&mut self, join: &Join) -> Result<(), RadioError> {
        if matches!(join, Join::Authorized(..)) {
            self.authorized = true;
        }
        Ok(())
    }
    fn set_key(&mut self, key: &Key<'_>) -> Result<(), RadioError> {
        self.set_key_rsc(key, 0)
    }
    fn set_key_rsc(&mut self, key: &Key<'_>, rsc: u64) -> Result<(), RadioError> {
        self.keys.push((key.pairwise, key.index, key.cipher, rsc));
        if key.cipher == Cipher::Ccmp && key.key.len() >= 16 {
            let mut k = [0u8; 16];
            k.copy_from_slice(&key.key[..16]);
            let aes = crate::crypto::Aes128::new(&k);
            if key.pairwise {
                self.tk = Some(aes);
                self.pn = 0;
            } else {
                self.gtk = Some((key.index, aes));
            }
        }
        Ok(())
    }
    fn clear_keys(&mut self) {
        self.tk = None;
        self.gtk = None;
    }
    fn mlme(&self) -> bool {
        true
    }
    fn mlme_scan(&mut self, ssid: &[u8]) -> Result<(), RadioError> {
        let seq = self.next_seq();
        let probe = crate::frame::probe_request(&self.mac, ssid, false, None, seq);
        self.out.push(probe);
        self.scan_until = Some(self.now + 300);
        Ok(())
    }
    fn mlme_connect(&mut self, request: &MlmeConnect) -> Result<(), RadioError> {
        if request.auth != MlmeAuth::Open {
            return Err(RadioError::Failed("SAE"));
        }
        self.target = Some(request.clone());
        self.associated = false;
        let seq = self.next_seq();
        self.out.push(crate::frame::auth(&self.mac, &request.bssid, crate::frame::AUTH_OPEN, 1, 0, &[], seq));
        Ok(())
    }
    fn mlme_disconnect(&mut self, reason: u16) {
        self.disconnects += 1;
        if let Some(target) = self.target.clone() {
            let seq = self.next_seq();
            self.out.push(crate::frame::deauth(crate::frame::kind::DEAUTH, &self.mac, &target.bssid, &target.bssid, reason, seq));
            self.drop_link();
            // cfg80211 reports our own disconnect too, as locally generated.
            self.events.push_back(MlmeEvent::Disconnected { reason, local: true });
        }
    }
    fn mlme_event(&mut self) -> Option<MlmeEvent> {
        self.events.pop_front()
    }
    fn send_eth(&mut self, eth: &[u8]) -> Result<(), RadioError> {
        let Some(target) = self.target.clone().filter(|_| self.associated) else { return Err(RadioError::Failed("not associated")) };
        let seq = self.next_seq();
        let frame = crate::data::from_ethernet(eth, &self.mac, &target.bssid, false, 0, seq).ok_or(RadioError::Failed("short"))?;
        let frame = match self.tk.as_ref() {
            Some(tk) => {
                self.pn += 1;
                crate::crypto::ccmp_encrypt(tk, &frame, 24, self.pn, 0)
            }
            None => frame,
        };
        self.out.push(frame);
        Ok(())
    }
    fn receive_eth(&mut self, buf: &mut [u8]) -> Option<usize> {
        let frame = self.eth_in.pop_front()?;
        let len = frame.len().min(buf.len());
        buf[..len].copy_from_slice(&frame[..len]);
        Some(len)
    }
}

struct FullWorld {
    now: u64,
    sta: Station,
    radio: Fullmac,
    ap: AccessPoint,
    net: Services,
    events: Vec<Event>,
    eth: Vec<Vec<u8>>,
}

fn full_world(security: ApSecurity, channel: u8) -> FullWorld {
    let radio = Fullmac { mac: STA, now: 1_000, ..Fullmac::default() };
    let sta = Station::new(&radio, rng);
    let cfg = ApConfig { ssid: b"FossAiTest".to_vec(), bssid: BSSID, channel: Channel::new(channel), security, country: Some(*b"RU") };
    FullWorld { now: 1_000, sta, radio, ap: AccessPoint::new(cfg, rng), net: Services::new(BSSID), events: Vec::new(), eth: Vec::new() }
}

impl FullWorld {
    fn tick(&mut self) {
        self.now += 1;
        self.sta.poll(self.now, &mut self.radio);
        self.radio.tick(self.now);
        self.sta.poll_mlme(self.now, &mut self.radio, &mut self.eth);
        let channel = self.ap.cfg.channel;
        let sent = core::mem::take(&mut self.radio.out);
        for frame in sent {
            let (air, up) = self.ap.on_frame(self.now, &frame, channel);
            for f in air {
                self.radio.hear(&f, channel);
            }
            for eth in up {
                for reply in self.net.handle(&eth) {
                    for f in self.ap.send_ethernet(&reply) {
                        self.radio.hear(&f, channel);
                    }
                }
            }
        }
        for f in self.ap.poll(self.now) {
            self.radio.hear(&f, channel);
        }
        while let Some(event) = self.sta.next_event() {
            self.events.push(event);
        }
    }

    fn run_until(&mut self, max_ms: u64, done: impl Fn(&FullWorld) -> bool) -> bool {
        for _ in 0..max_ms {
            self.tick();
            if done(self) {
                return true;
            }
        }
        false
    }

    fn connect(&mut self, password: &[u8]) -> Option<Event> {
        let req = ConnectRequest { ssid: b"FossAiTest".to_vec(), password: password.to_vec(), bssid: None };
        self.sta.connect(self.now, &mut self.radio, req);
        self.run_until(20_000, |w| w.events.iter().any(|e| matches!(e, Event::Connected(_) | Event::Failed(_))));
        self.events.iter().find(|e| matches!(e, Event::Connected(_) | Event::Failed(_))).cloned()
    }

    fn traffic(&mut self) {
        self.sta.send(&mut self.radio, &arp_request()).unwrap();
        assert!(self.run_until(200, |w| w.eth.iter().any(|f| f[12..14] == [0x08, 0x06] && f[20..22] == [0, 2])), "no ARP reply");
        self.sta.send(&mut self.radio, &ping()).unwrap();
        assert!(self.run_until(200, |w| w.eth.iter().any(|f| f.len() > 34 && f[23] == 1 && f[34] == 0)), "no echo reply");
        self.sta.send(&mut self.radio, &dhcp_discover()).unwrap();
        assert!(
            self.run_until(200, |w| w.eth.iter().any(|f| f[0] == 0xff && f.len() > 42 && f[34..38] == [0, 67, 0, 68])),
            "no DHCP offer"
        );
    }
}

#[test]
fn fullmac_scan_fills_the_table() {
    let mut w = full_world(ApSecurity::Wpa2(b"fossai-password".to_vec()), 6);
    w.sta.scan(w.now, &mut w.radio, &[]);
    assert!(w.run_until(2_000, |w| w.events.iter().any(|e| matches!(e, Event::ScanDone))));
    let nets = w.sta.table.networks();
    assert_eq!(nets.len(), 1);
    assert_eq!(nets[0].name(), "FossAiTest");
    assert_eq!(nets[0].channel.number, 6);
    assert_eq!(nets[0].security(), crate::bss::Security::Wpa2Personal);
    assert_eq!(w.sta.phase(), Phase::Idle);
    assert_eq!(w.radio.raw_tx, 0);
}

#[test]
fn fullmac_wpa2_four_way_by_the_station() {
    let mut w = full_world(ApSecurity::Wpa2(b"fossai-password".to_vec()), 1);
    let Some(Event::Connected(info)) = w.connect(b"fossai-password") else { panic!("{:?} {:?}", w.events, w.ap.log) };
    assert_eq!(info.security, crate::bss::Security::Wpa2Personal);
    assert_eq!(info.aid, 1);
    // The port was opened after the keys: pairwise, then the group key of
    // index 1 from message 3.
    assert!(w.radio.authorized);
    assert!(w.radio.keys.iter().any(|k| k.0 && k.2 == Cipher::Ccmp));
    assert!(w.radio.keys.iter().any(|k| !k.0 && k.1 == 1 && k.2 == Cipher::Ccmp));
    w.traffic();
    // Message 4 reached the access point; data went under CCMP both ways.
    assert_eq!(w.ap.keyed(), 1);
    assert_eq!(w.radio.raw_tx, 0);
}

#[test]
fn fullmac_message1_before_connected() {
    let mut w = full_world(ApSecurity::Wpa2(b"fossai-password".to_vec()), 1);
    w.radio.late_connect = true;
    let Some(Event::Connected(_)) = w.connect(b"fossai-password") else { panic!("{:?} {:?}", w.events, w.ap.log) };
    // Message 1 was not lost waiting for "connected": one round, no retry.
    assert!(!w.ap.log.iter().any(|l| l.contains("timed out")));
    w.traffic();
}

#[test]
fn fullmac_open_network() {
    let mut w = full_world(ApSecurity::Open, 11);
    let Some(Event::Connected(info)) = w.connect(b"") else { panic!("{:?}", w.events) };
    assert_eq!(info.channel.number, 11);
    assert!(w.radio.authorized);
    w.traffic();
}

#[test]
fn fullmac_wrong_password() {
    let mut w = full_world(ApSecurity::Wpa2(b"fossai-password".to_vec()), 1);
    let Some(Event::Failed(failure)) = w.connect(b"not-the-password") else { panic!("{:?}", w.events) };
    assert_eq!(failure, Failure::WrongPassword);
    assert_eq!(w.sta.phase(), Phase::Idle);
}

#[test]
fn fullmac_wpa3_is_refused_in_words() {
    let mut w = full_world(ApSecurity::Wpa3(b"wpa3 pass".to_vec()), 6);
    let Some(Event::Failed(failure)) = w.connect(b"wpa3 pass") else { panic!("{:?}", w.events) };
    assert!(matches!(failure, Failure::Sae(_)), "{failure:?}");
    assert!(w.radio.target.is_none());
}

#[test]
fn fullmac_leave_and_access_point_deauth() {
    let mut w = full_world(ApSecurity::Wpa2(b"fossai-password".to_vec()), 1);
    assert!(matches!(w.connect(b"fossai-password"), Some(Event::Connected(_))));
    w.sta.disconnect(w.now, &mut w.radio);
    w.run_until(50, |_| false);
    assert!(w.ap.log.iter().any(|l| l.contains("station left")));
    // Ours, once: the card's late "disconnected" is not a second one.
    assert_eq!(w.events.iter().filter(|e| matches!(e, Event::Disconnected { .. })).count(), 1);
    assert_eq!(w.radio.disconnects, 1);
    // Join again; the access point drops us: the station hears it.
    w.events.clear();
    assert!(matches!(w.connect(b"fossai-password"), Some(Event::Connected(_))));
    w.radio.drop_link();
    w.radio.events.push_back(MlmeEvent::Disconnected { reason: 7, local: false });
    w.run_until(5, |_| false);
    assert!(w.events.iter().any(|e| matches!(e, Event::Disconnected { reason: 7, lost: false })));
    assert_eq!(w.sta.phase(), Phase::Idle);
}
