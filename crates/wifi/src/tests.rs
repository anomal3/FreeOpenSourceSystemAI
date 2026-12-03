//! The station against the test access point on a simulated air: scan,
//! join (open, WPA2, WPA2 with a TKIP group, WPA3-SAE), wrong passwords,
//! DHCP through the group key, ping, beacon loss.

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
