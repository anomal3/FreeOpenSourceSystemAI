//! A test access point (like hostapd under `mac80211_hwsim`): beacons,
//! probe responses, open and SAE authentication, association, the
//! authenticator side of the 4-way handshake, CCMP both ways and a group key
//! (CCMP, or TKIP to imitate mixed WPA/WPA2 routers). Behind it a tiny
//! network ([`Services`]): ARP, DHCP and ping for the access point's address.
//!
//! It runs in `cargo test` against [`crate::station::Station`] and in the
//! harness on the host side of the virtual air (`xtask`, scenario `wifi`).
//! It is written from the standard, not from the station's code paths: the
//! authenticator builds message 1 and 3 itself and checks message 2 and 4
//! with its own derivation.

use alloc::string::String;
use alloc::vec::Vec;

use crate::crypto::{self, Aes128};
use crate::data::{ETH_EAPOL, SNAP};
use crate::frame::{self, Frame, kind};
use crate::ie::{self, suite};
use crate::radio::Channel;
use crate::sae::Sae;
use crate::supplicant::{self, Akm};

/// Protection of the test network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApSecurity {
    Open,
    /// WPA2-Personal, CCMP for pairs and group.
    Wpa2(Vec<u8>),
    /// WPA2-Personal with TKIP as the group cipher (mixed routers).
    Wpa2TkipGroup(Vec<u8>),
    /// WPA3-Personal (SAE only, PMF required).
    Wpa3(Vec<u8>),
}

#[derive(Clone, Debug)]
pub struct ApConfig {
    pub ssid: Vec<u8>,
    pub bssid: [u8; 6],
    pub channel: Channel,
    pub security: ApSecurity,
    pub country: Option<[u8; 2]>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClientState {
    Authenticated,
    Associated,
    Keyed,
}

struct Client {
    addr: [u8; 6],
    aid: u16,
    state: ClientState,
    sae: Option<Sae>,
    pmk: [u8; 32],
    anonce: [u8; 32],
    replay: u64,
    ptk: Option<supplicant::Ptk>,
    tk: Option<Aes128>,
    pn: u64,
    rx_pn: u64,
    qos: bool,
    /// Last EAPOL sent and when — repeated if unanswered.
    pending: Option<(Vec<u8>, u64, u8)>,
}

/// The access point.
pub struct AccessPoint {
    pub cfg: ApConfig,
    clients: Vec<Client>,
    gtk: Vec<u8>,
    gtk_pn: u64,
    seq: u16,
    next_beacon: u64,
    random: fn(&mut [u8]),
    /// What happened, for the harness log.
    pub log: Vec<String>,
}

const GTK_INDEX: u8 = 1;

impl AccessPoint {
    #[must_use]
    pub fn new(cfg: ApConfig, random: fn(&mut [u8])) -> Self {
        let mut gtk = alloc::vec![0u8; if matches!(cfg.security, ApSecurity::Wpa2TkipGroup(_)) { 32 } else { 16 }];
        random(&mut gtk);
        Self { cfg, clients: Vec::new(), gtk, gtk_pn: 0, seq: 0, next_beacon: 0, random, log: Vec::new() }
    }

    fn next_seq(&mut self) -> u16 {
        self.seq = (self.seq + 1) & 0xfff;
        self.seq
    }

    fn password(&self) -> Option<&[u8]> {
        match &self.cfg.security {
            ApSecurity::Open => None,
            ApSecurity::Wpa2(p) | ApSecurity::Wpa2TkipGroup(p) | ApSecurity::Wpa3(p) => Some(p),
        }
    }

    fn akm(&self) -> Akm {
        if matches!(self.cfg.security, ApSecurity::Wpa3(_)) { Akm::Sae } else { Akm::Psk }
    }

    fn group_suite(&self) -> u32 {
        if matches!(self.cfg.security, ApSecurity::Wpa2TkipGroup(_)) { suite::TKIP } else { suite::CCMP }
    }

    fn rsn_ie(&self) -> Option<Vec<u8>> {
        match self.cfg.security {
            ApSecurity::Open => None,
            ApSecurity::Wpa3(_) => Some(ie::build_rsn(suite::CCMP, suite::CCMP, suite::AKM_SAE, ie::RSN_CAP_MFPC | ie::RSN_CAP_MFPR, None)),
            _ => Some(ie::build_rsn(self.group_suite(), suite::CCMP, suite::AKM_PSK, 0, None)),
        }
    }

    fn elements(&self) -> Vec<u8> {
        let mut out = Vec::new();
        ie::push(&mut out, ie::id::SSID, &self.cfg.ssid);
        let five = self.cfg.channel.is_5ghz();
        if five {
            ie::push(&mut out, ie::id::RATES, &[0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48, 0x60, 0x6c]);
        } else {
            ie::push(&mut out, ie::id::RATES, &[0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
            ie::push(&mut out, ie::id::DS_PARAMS, &[self.cfg.channel.number]);
            ie::push(&mut out, ie::id::EXT_RATES, &[0x30, 0x48, 0x60, 0x6c]);
        }
        if let Some(country) = self.cfg.country {
            ie::push(&mut out, ie::id::COUNTRY, &[country[0], country[1], b' ', 1, 13, 20]);
        }
        if let Some(rsn) = self.rsn_ie() {
            out.extend_from_slice(&rsn);
        }
        out.extend_from_slice(&WMM_PARAM);
        out
    }

    fn beacon_frame(&mut self, subtype: u8, to: &[u8; 6]) -> Vec<u8> {
        let seq = self.next_seq();
        let bssid = self.cfg.bssid;
        let mut out = frame::mgmt_header(subtype, to, &bssid, &bssid, seq);
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&100u16.to_le_bytes());
        let mut cap = frame::CAP_ESS | frame::CAP_SHORT_SLOT;
        if self.cfg.security != ApSecurity::Open {
            cap |= frame::CAP_PRIVACY;
        }
        out.extend_from_slice(&cap.to_le_bytes());
        out.extend_from_slice(&self.elements());
        out
    }

    /// Beacons and repeated EAPOL messages due by `now`.
    pub fn poll(&mut self, now: u64) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if now >= self.next_beacon {
            self.next_beacon = now + 102;
            out.push(self.beacon_frame(kind::BEACON, &frame::BROADCAST));
        }
        let mut resend = Vec::new();
        for client in &mut self.clients {
            if let Some((eapol, at, tries)) = client.pending.as_mut() {
                if now.saturating_sub(*at) >= 1_000 {
                    if *tries >= 3 {
                        client.pending = None;
                        resend.push((client.addr, None));
                    } else {
                        *tries += 1;
                        *at = now;
                        resend.push((client.addr, Some(eapol.clone())));
                    }
                }
            }
        }
        for (addr, eapol) in resend {
            match eapol {
                Some(eapol) => out.extend(self.eapol_to(&addr, &eapol)),
                None => {
                    self.log.push(String::from("ap: 4-way handshake timed out, deauthenticating"));
                    out.push(self.deauth(&addr, 15));
                    self.clients.retain(|c| c.addr != addr);
                }
            }
        }
        out
    }

    fn deauth(&mut self, to: &[u8; 6], reason: u16) -> Vec<u8> {
        let seq = self.next_seq();
        frame::deauth(kind::DEAUTH, &self.cfg.bssid, to, &self.cfg.bssid, reason, seq)
    }

    fn client(&mut self, addr: &[u8; 6]) -> Option<&mut Client> {
        self.clients.iter_mut().find(|c| c.addr == *addr)
    }

    /// A frame heard on `channel`: frames to send back and Ethernet frames
    /// for the network behind.
    pub fn on_frame(&mut self, now: u64, data: &[u8], channel: Channel) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let mut air = Vec::new();
        let mut up = Vec::new();
        if channel != self.cfg.channel {
            return (air, up);
        }
        let Some(f) = Frame::parse(data) else { return (air, up) };
        let sta = f.addr2();
        match (f.kind(), f.subtype()) {
            (kind::MGMT, kind::PROBE_REQ) => {
                let ssid = ie::find(f.body(), ie::id::SSID).unwrap_or(&[]);
                if ssid.is_empty() || ssid == self.cfg.ssid.as_slice() {
                    air.push(self.beacon_frame(kind::PROBE_RESP, &sta));
                }
            }
            (kind::MGMT, kind::AUTH) if f.addr1() == self.cfg.bssid => self.on_auth(data, &mut air),
            (kind::MGMT, kind::ASSOC_REQ) if f.addr1() == self.cfg.bssid => self.on_assoc(now, data, &mut air),
            (kind::MGMT, kind::DEAUTH | kind::DISASSOC) if f.addr1() == self.cfg.bssid => {
                self.log.push(String::from("ap: station left"));
                self.clients.retain(|c| c.addr != sta);
            }
            (kind::DATA, _) if f.addr1() == self.cfg.bssid && f.flags() & 3 == frame::TO_DS => {
                self.on_data(now, data, &mut air, &mut up);
            }
            _ => {}
        }
        (air, up)
    }

    fn on_auth(&mut self, data: &[u8], air: &mut Vec<Vec<u8>>) {
        let Some(auth) = frame::parse_auth(data) else { return };
        let sta = Frame(data).addr2();
        let bssid = self.cfg.bssid;
        let wpa3 = matches!(self.cfg.security, ApSecurity::Wpa3(_));
        if !wpa3 && auth.algorithm == frame::AUTH_OPEN && auth.transaction == 1 {
            self.clients.retain(|c| c.addr != sta);
            self.clients.push(new_client(sta));
            self.log.push(String::from("ap: open authentication"));
            let seq = self.next_seq();
            air.push(frame::auth_reply(&bssid, &sta, frame::AUTH_OPEN, 2, 0, &[], seq));
            return;
        }
        if wpa3 && auth.algorithm == frame::AUTH_SAE {
            let password = self.password().unwrap_or(&[]).to_vec();
            let random = self.random;
            match auth.transaction {
                1 => {
                    let mut rng = |buf: &mut [u8]| random(buf);
                    let Ok(mut sae) = Sae::new(&password, &bssid, &sta, &mut rng) else { return };
                    if sae.process_commit(auth.body).is_err() {
                        let seq = self.next_seq();
                        air.push(frame::auth_reply(&bssid, &sta, frame::AUTH_SAE, 1, 1, &[], seq));
                        return;
                    }
                    let commit = sae.commit(&[]);
                    self.clients.retain(|c| c.addr != sta);
                    let mut client = new_client(sta);
                    client.sae = Some(sae);
                    self.clients.push(client);
                    self.log.push(String::from("ap: SAE commit"));
                    let seq = self.next_seq();
                    air.push(frame::auth_reply(&bssid, &sta, frame::AUTH_SAE, 1, 0, &commit, seq));
                }
                2 => {
                    let Some(client) = self.client(&sta) else { return };
                    let Some(sae) = client.sae.as_ref() else { return };
                    if sae.check_confirm(auth.body).is_err() {
                        self.log.push(String::from("ap: SAE confirm mismatch (wrong password)"));
                        let seq = self.next_seq();
                        air.push(frame::auth_reply(&bssid, &sta, frame::AUTH_SAE, 2, 15, &[], seq));
                        return;
                    }
                    let confirm = sae.confirm();
                    client.pmk = sae.pmk;
                    self.log.push(String::from("ap: SAE confirmed"));
                    let seq = self.next_seq();
                    air.push(frame::auth_reply(&bssid, &sta, frame::AUTH_SAE, 2, 0, &confirm, seq));
                }
                _ => {}
            }
            return;
        }
        let seq = self.next_seq();
        air.push(frame::auth_reply(&bssid, &sta, auth.algorithm, auth.transaction + 1, 13, &[], seq));
    }

    fn on_assoc(&mut self, now: u64, data: &[u8], air: &mut Vec<Vec<u8>>) {
        let f = Frame(data);
        let sta = f.addr2();
        let body = f.body();
        if body.len() < 4 {
            return;
        }
        let ies = &body[4..];
        let ssid = ie::find(ies, ie::id::SSID).unwrap_or(&[]);
        let rsn = ie::find(ies, ie::id::RSN).and_then(ie::parse_rsn);
        let qos = ie::vendor(ies, ie::MS_OUI, 2).is_some();
        let mut status = 0u16;
        if ssid != self.cfg.ssid.as_slice() {
            status = 1;
        }
        let secured = self.cfg.security != ApSecurity::Open;
        if secured {
            match &rsn {
                Some(rsn) if rsn.akm == [self.akm().suite()] && rsn.pairwise == [suite::CCMP] && rsn.group == self.group_suite() => {}
                Some(_) => status = 43,
                None => status = 45,
            }
        }
        let password = self.password().map(<[u8]>::to_vec);
        let ssid_owned = self.cfg.ssid.clone();
        let akm = self.akm();
        let aid = (self.clients.iter().position(|c| c.addr == sta).unwrap_or(0) + 1) as u16;
        let Some(client) = self.client(&sta) else {
            let seq = self.next_seq();
            let deauth = frame::deauth(kind::DEAUTH, &self.cfg.bssid, &sta, &self.cfg.bssid, 6, seq);
            air.push(deauth);
            return;
        };
        if status == 0 {
            client.state = ClientState::Associated;
            client.aid = aid;
            client.qos = qos;
            if akm == Akm::Psk {
                if let Some(password) = &password {
                    client.pmk = crate::station::psk(password, &ssid_owned);
                }
            }
        }
        let seq = self.next_seq();
        let bssid = self.cfg.bssid;
        let mut out = frame::mgmt_header(kind::ASSOC_RESP, &sta, &bssid, &bssid, seq);
        out.extend_from_slice(&(frame::CAP_ESS | if secured { frame::CAP_PRIVACY } else { 0 }).to_le_bytes());
        out.extend_from_slice(&status.to_le_bytes());
        out.extend_from_slice(&(aid | 0xc000).to_le_bytes());
        ie::push(&mut out, ie::id::RATES, &[0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
        if qos {
            out.extend_from_slice(&WMM_PARAM);
        }
        air.push(out);
        if status != 0 {
            self.log.push(alloc::format!("ap: association refused, status {status}"));
            return;
        }
        self.log.push(alloc::format!("ap: associated, aid {aid}{}", if qos { ", WMM" } else { "" }));
        if secured {
            let msg1 = self.message1(&sta, now);
            air.extend(msg1);
        } else if let Some(client) = self.client(&sta) {
            client.state = ClientState::Keyed;
        }
    }

    fn message1(&mut self, sta: &[u8; 6], now: u64) -> Vec<Vec<u8>> {
        let akm = self.akm();
        let random = self.random;
        let Some(client) = self.client(sta) else { return Vec::new() };
        random(&mut client.anonce);
        client.replay += 1;
        let version = if akm == Akm::Sae { 0 } else { 2 };
        let info = version | wpa::info::PAIRWISE | wpa::info::ACK;
        let msg = supplicant::build_key(akm, 2, wpa::DESC_RSN, info, 16, &client.replay.to_be_bytes(), &client.anonce.clone(), &[], &[0; 16]);
        client.pending = Some((msg.clone(), now, 0));
        self.eapol_to(sta, &msg)
    }

    /// An EAPOL body to a client as a data frame (protected once keyed).
    fn eapol_to(&mut self, sta: &[u8; 6], eapol: &[u8]) -> Vec<Vec<u8>> {
        let mut eth = Vec::with_capacity(14 + eapol.len());
        eth.extend_from_slice(sta);
        eth.extend_from_slice(&self.cfg.bssid);
        eth.extend_from_slice(&ETH_EAPOL.to_be_bytes());
        eth.extend_from_slice(eapol);
        self.unicast(&eth).into_iter().collect()
    }

    fn on_data(&mut self, now: u64, data: &[u8], air: &mut Vec<Vec<u8>>, up: &mut Vec<Vec<u8>>) {
        let f = Frame(data);
        let sta = f.addr2();
        let hdr_len = f.header_len();
        let Some(client) = self.client(&sta) else { return };
        if f.subtype() & 0x04 != 0 {
            return;
        }
        let body = if f.protected() {
            let Some(tk) = client.tk.as_ref() else { return };
            let Some((body, pn)) = crypto::ccmp_decrypt(tk, data, hdr_len) else { return };
            if pn <= client.rx_pn {
                return;
            }
            client.rx_pn = pn;
            body
        } else {
            data[hdr_len..].to_vec()
        };
        if body.len() < 8 || body[..6] != SNAP {
            return;
        }
        let ethertype = u16::from_be_bytes([body[6], body[7]]);
        if ethertype == ETH_EAPOL {
            self.on_eapol(now, &sta, &body[8..], air);
            return;
        }
        if client.state != ClientState::Keyed || (client.tk.is_some() && !f.protected()) {
            return;
        }
        let mut eth = Vec::with_capacity(body.len() + 6);
        eth.extend_from_slice(&f.addr3());
        eth.extend_from_slice(&sta);
        eth.extend_from_slice(&body[6..]);
        up.push(eth);
    }

    fn on_eapol(&mut self, now: u64, sta: &[u8; 6], eapol: &[u8], air: &mut Vec<Vec<u8>>) {
        let akm = self.akm();
        let bssid = self.cfg.bssid;
        let rsn = self.rsn_ie().unwrap_or_default();
        let gtk = self.gtk.clone();
        let Some(key) = wpa::parse(eapol) else { return };
        let Some(client) = self.client(sta) else { return };
        if u64::from_be_bytes(key.replay) != client.replay {
            return;
        }
        let secure = key.info & wpa::info::SECURE != 0;
        if !secure {
            // Message 2.
            let ptk = match akm {
                Akm::Psk => {
                    let p = wpa::ptk(&client.pmk, &bssid, sta, &client.anonce, &key.nonce);
                    supplicant::Ptk { kck: p.kck, kek: p.kek, tk: p.tk }
                }
                _ => supplicant::derive_sha256(&client.pmk, &bssid, sta, &client.anonce, &key.nonce),
            };
            if !supplicant::verify(akm, &ptk.kck, eapol) {
                self.log.push(String::from("ap: message 2 MIC mismatch (wrong password)"));
                return;
            }
            client.ptk = Some(ptk);
            client.replay += 1;
            // Key data: our RSN element and the GTK KDE, padded, wrapped.
            let mut plain = rsn;
            plain.extend_from_slice(&[0xdd, (6 + gtk.len()) as u8, 0x00, 0x0f, 0xac, 0x01, GTK_INDEX, 0]);
            plain.extend_from_slice(&gtk);
            if plain.len() % 8 != 0 || plain.len() < 16 {
                plain.push(0xdd);
                while plain.len() % 8 != 0 || plain.len() < 16 {
                    plain.push(0);
                }
            }
            let wrapped = crypto::wrap_key(&ptk.kek, &plain);
            let version = if akm == Akm::Sae { 0 } else { 2 };
            let info = version | wpa::info::PAIRWISE | wpa::info::ACK | wpa::info::MIC | wpa::info::INSTALL | wpa::info::SECURE | wpa::info::ENCRYPTED_DATA;
            let msg3 = supplicant::build_key(akm, 2, wpa::DESC_RSN, info, 16, &client.replay.to_be_bytes(), &client.anonce.clone(), &wrapped, &ptk.kck);
            client.pending = Some((msg3.clone(), now, 0));
            self.log.push(String::from("ap: message 2 ok, sending 3"));
            air.extend(self.eapol_to(sta, &msg3));
        } else {
            // Message 4.
            let Some(ptk) = client.ptk else { return };
            if !supplicant::verify(akm, &ptk.kck, eapol) {
                return;
            }
            client.pending = None;
            client.tk = Some(Aes128::new(&ptk.tk));
            client.state = ClientState::Keyed;
            self.log.push(String::from("ap: 4-way handshake done"));
        }
    }

    /// Ethernet frame from the network to one client (by destination).
    fn unicast(&mut self, eth: &[u8]) -> Option<Vec<u8>> {
        let mut da = [0u8; 6];
        da.copy_from_slice(&eth[..6]);
        let seq = self.next_seq();
        let bssid = self.cfg.bssid;
        let client = self.client(&da)?;
        let mut out = Vec::with_capacity(eth.len() + 40);
        out.push(if client.qos { 0x88 } else { 0x08 });
        out.push(frame::FROM_DS);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&da);
        out.extend_from_slice(&bssid);
        out.extend_from_slice(&eth[6..12]);
        out.extend_from_slice(&(seq << 4).to_le_bytes());
        if client.qos {
            out.extend_from_slice(&[0, 0]);
        }
        let hdr_len = out.len();
        out.extend_from_slice(&SNAP);
        out.extend_from_slice(&eth[12..]);
        if let Some(tk) = client.tk.as_ref() {
            client.pn += 1;
            return Some(crypto::ccmp_encrypt(tk, &out, hdr_len, client.pn, 0));
        }
        Some(out)
    }

    /// Ethernet frames from the network: unicast to a client, group to all
    /// (under the group key).
    pub fn send_ethernet(&mut self, eth: &[u8]) -> Vec<Vec<u8>> {
        if eth.len() < 14 {
            return Vec::new();
        }
        if eth[0] & 1 == 0 {
            return self.unicast(eth).into_iter().collect();
        }
        let seq = self.next_seq();
        let bssid = self.cfg.bssid;
        let mut out = Vec::with_capacity(eth.len() + 40);
        out.extend_from_slice(&[0x08, frame::FROM_DS, 0, 0]);
        out.extend_from_slice(&eth[..6]);
        out.extend_from_slice(&bssid);
        out.extend_from_slice(&eth[6..12]);
        out.extend_from_slice(&(seq << 4).to_le_bytes());
        let mut body = SNAP.to_vec();
        body.extend_from_slice(&eth[12..]);
        if self.cfg.security == ApSecurity::Open {
            out.extend_from_slice(&body);
            return alloc::vec![out];
        }
        self.gtk_pn += 1;
        if self.gtk.len() == 32 {
            return alloc::vec![crypto::tkip_encrypt(&self.gtk, &out, &body, self.gtk_pn, GTK_INDEX, &eth[..6], &eth[6..12], 0)];
        }
        let mut key = [0u8; 16];
        key.copy_from_slice(&self.gtk[..16]);
        out.extend_from_slice(&body);
        alloc::vec![crypto::ccmp_encrypt(&Aes128::new(&key), &out, 24, self.gtk_pn, GTK_INDEX)]
    }

    /// Stations with keys.
    #[must_use]
    pub fn keyed(&self) -> usize {
        self.clients.iter().filter(|c| c.state == ClientState::Keyed).count()
    }
}

fn new_client(addr: [u8; 6]) -> Client {
    Client {
        addr,
        aid: 0,
        state: ClientState::Authenticated,
        sae: None,
        pmk: [0; 32],
        anonce: [0; 32],
        replay: 0,
        ptk: None,
        tk: None,
        pn: 0,
        rx_pn: 0,
        qos: false,
        pending: None,
    }
}

/// WMM parameter element (best effort etc., default EDCA).
const WMM_PARAM: [u8; 26] = [
    0xdd, 0x18, 0x00, 0x50, 0xf2, 0x02, 0x01, 0x01, 0x00, 0x00, 0x03, 0xa4, 0x00, 0x00, 0x27, 0xa4, 0x00, 0x00, 0x42, 0x43, 0x5e, 0x00,
    0x62, 0x32, 0x2f, 0x00,
];

// ---------------------------------------------------------------------------
// The network behind the access point: ARP, DHCP, ping
// ---------------------------------------------------------------------------

/// The access point's own little network: `192.168.77.1` answers ARP and
/// ping, and leases `192.168.77.10…` by DHCP (DNS = the access point).
pub struct Services {
    pub mac: [u8; 6],
    pub ip: [u8; 4],
    leases: Vec<([u8; 6], [u8; 4])>,
    pub log: Vec<String>,
}

impl Services {
    #[must_use]
    pub fn new(mac: [u8; 6]) -> Self {
        Self { mac, ip: [192, 168, 77, 1], leases: Vec::new(), log: Vec::new() }
    }

    /// Answer an Ethernet frame from a station; replies are Ethernet frames.
    pub fn handle(&mut self, eth: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if eth.len() < 14 {
            return out;
        }
        let ethertype = u16::from_be_bytes([eth[12], eth[13]]);
        let payload = &eth[14..];
        match ethertype {
            0x0806 if payload.len() >= 28 && payload[6..8] == [0, 1] && payload[24..28] == self.ip => {
                let mut reply = Vec::with_capacity(42);
                reply.extend_from_slice(&eth[6..12]);
                reply.extend_from_slice(&self.mac);
                reply.extend_from_slice(&[0x08, 0x06, 0, 1, 0x08, 0, 6, 4, 0, 2]);
                reply.extend_from_slice(&self.mac);
                reply.extend_from_slice(&self.ip);
                reply.extend_from_slice(&payload[8..18]);
                out.push(reply);
            }
            0x0800 if payload.len() >= 20 => {
                let ihl = usize::from(payload[0] & 0x0f) * 4;
                let total = usize::from(u16::from_be_bytes([payload[2], payload[3]])).min(payload.len());
                if ihl < 20 || total < ihl {
                    return out;
                }
                let proto = payload[9];
                let (src, dst) = (&payload[12..16], &payload[16..20]);
                let data = &payload[ihl..total];
                if proto == 1 && dst == self.ip && data.first() == Some(&8) {
                    let mut icmp = data.to_vec();
                    icmp[0] = 0;
                    icmp[2] = 0;
                    icmp[3] = 0;
                    let sum = checksum(&icmp);
                    icmp[2..4].copy_from_slice(&sum.to_be_bytes());
                    let mut s = [0u8; 4];
                    s.copy_from_slice(src);
                    self.log.push(alloc::format!("net: ping from {}.{}.{}.{}", s[0], s[1], s[2], s[3]));
                    out.push(self.ipv4(&eth[6..12], s, 1, &icmp));
                } else if proto == 17 && data.len() >= 8 && data[2..4] == [0, 67] {
                    if let Some(reply) = self.dhcp(&eth[6..12], &data[8..]) {
                        out.push(reply);
                    }
                }
            }
            _ => {}
        }
        out
    }

    fn ipv4(&self, to_mac: &[u8], to: [u8; 4], proto: u8, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(34 + data.len());
        out.extend_from_slice(to_mac);
        out.extend_from_slice(&self.mac);
        out.extend_from_slice(&[0x08, 0x00]);
        let mut ip = alloc::vec![0x45, 0, 0, 0, 0, 0, 0x40, 0, 64, proto, 0, 0];
        ip[2..4].copy_from_slice(&((20 + data.len()) as u16).to_be_bytes());
        ip.extend_from_slice(&self.ip);
        ip.extend_from_slice(&to);
        let sum = checksum(&ip);
        ip[10..12].copy_from_slice(&sum.to_be_bytes());
        out.extend_from_slice(&ip);
        out.extend_from_slice(data);
        out
    }

    fn dhcp(&mut self, from: &[u8], msg: &[u8]) -> Option<Vec<u8>> {
        if msg.len() < 240 || msg[0] != 1 || msg[236..240] != [99, 130, 83, 99] {
            return None;
        }
        let mut kind = 0u8;
        let mut at = 240;
        while at + 1 < msg.len() && msg[at] != 255 {
            if msg[at] == 0 {
                at += 1;
                continue;
            }
            let len = usize::from(msg[at + 1]);
            if msg[at] == 53 && len == 1 {
                kind = *msg.get(at + 2)?;
            }
            at += 2 + len;
        }
        let mut chaddr = [0u8; 6];
        chaddr.copy_from_slice(&msg[28..34]);
        let address = match self.leases.iter().find(|(mac, _)| *mac == chaddr) {
            Some((_, ip)) => *ip,
            None => {
                let ip = [192, 168, 77, 10 + self.leases.len() as u8];
                self.leases.push((chaddr, ip));
                ip
            }
        };
        let answer = match kind {
            1 => 2, // DISCOVER → OFFER
            3 => 5, // REQUEST → ACK
            _ => return None,
        };
        self.log.push(alloc::format!(
            "net: dhcp {} {}.{}.{}.{}",
            if answer == 2 { "offer" } else { "ack" },
            address[0],
            address[1],
            address[2],
            address[3]
        ));
        let mut reply = alloc::vec![0u8; 240];
        reply[0] = 2;
        reply[1] = 1;
        reply[2] = 6;
        reply[4..8].copy_from_slice(&msg[4..8]); // xid
        reply[10..12].copy_from_slice(&msg[10..12]); // flags
        reply[16..20].copy_from_slice(&address);
        reply[20..24].copy_from_slice(&self.ip);
        reply[28..44].copy_from_slice(&msg[28..44]);
        reply[236..240].copy_from_slice(&[99, 130, 83, 99]);
        reply.extend_from_slice(&[53, 1, answer]);
        reply.extend_from_slice(&[54, 4]);
        reply.extend_from_slice(&self.ip);
        reply.extend_from_slice(&[51, 4, 0, 0, 0x0e, 0x10]);
        reply.extend_from_slice(&[1, 4, 255, 255, 255, 0]);
        reply.extend_from_slice(&[3, 4]);
        reply.extend_from_slice(&self.ip);
        reply.extend_from_slice(&[6, 4]);
        reply.extend_from_slice(&self.ip);
        reply.push(255);
        let mut udp = Vec::with_capacity(8 + reply.len());
        udp.extend_from_slice(&67u16.to_be_bytes());
        udp.extend_from_slice(&68u16.to_be_bytes());
        udp.extend_from_slice(&((8 + reply.len()) as u16).to_be_bytes());
        udp.extend_from_slice(&[0, 0]);
        udp.extend_from_slice(&reply);
        let _ = from;
        Some(self.ipv4(&[0xff; 6], [255, 255, 255, 255], 17, &udp))
    }
}

/// Internet checksum.
#[must_use]
pub fn checksum(data: &[u8]) -> u16 {
    let mut sum = 0u32;
    for pair in data.chunks(2) {
        sum += u32::from(u16::from_be_bytes([pair[0], *pair.get(1).unwrap_or(&0)]));
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}
