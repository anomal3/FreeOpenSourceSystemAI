//! The station side of the key handshakes (IEEE 802.11 12.7.6): the 4-way
//! handshake and the group key handshake, for WPA2-PSK (AKM 2, HMAC-SHA1
//! MIC, PRF-SHA1), PSK-SHA256 (AKM 6) and SAE (AKM 8: AES-CMAC MIC, KDF-SHA256),
//! and the old WPA (descriptor 254) with AES pairwise.
//!
//! Frames in and out are 802.1X bodies (version, type 3, length, key
//! descriptor) — what follows the LLC/SNAP and EtherType 0x888e.
//!
//! Not checked (as in many embedded supplicants): that the RSN element in
//! message 3 equals the one of the beacon (downgrade detection).

use alloc::vec::Vec;

use crate::crypto::{cmac, kdf_sha256};
use crate::ie::suite;

/// Key management of the association.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Akm {
    Psk,
    PskSha256,
    Sae,
}

impl Akm {
    #[must_use]
    pub const fn suite(self) -> u32 {
        match self {
            Self::Psk => suite::AKM_PSK,
            Self::PskSha256 => suite::AKM_PSK_SHA256,
            Self::Sae => suite::AKM_SAE,
        }
    }
    /// Key descriptor version bits of Key Information.
    const fn version(self) -> u16 {
        match self {
            Self::Psk => 2,
            Self::PskSha256 => 3,
            Self::Sae => 0,
        }
    }
}

/// What the handshake works with.
#[derive(Clone, Debug)]
pub struct Setup {
    pub akm: Akm,
    /// Old WPA: descriptor 254, the group key comes in a separate exchange.
    pub wpa1: bool,
    /// Group cipher (CCMP or TKIP).
    pub group: u32,
    /// Our RSN (or WPA) element as sent in the association request.
    pub our_ie: Vec<u8>,
    pub pmk: [u8; 32],
}

/// Keys of the session.
#[derive(Clone, Copy)]
pub struct Ptk {
    pub kck: [u8; 16],
    pub kek: [u8; 16],
    pub tk: [u8; 16],
}

/// What the station must do after a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// Send this 802.1X body to the access point.
    Send(Vec<u8>),
    /// Install the pairwise key (TK, CCMP).
    Pairwise([u8; 16]),
    /// Install a group key: index, key (16 for CCMP, 32 for TKIP), RSC.
    Group(u8, Vec<u8>, u64),
    /// Install the management group key (BIP): index, key, IPN.
    Igtk(u16, [u8; 16], u64),
    /// The 4-way handshake is complete: the port is open.
    Done,
    /// The handshake failed; the text goes to the log, the kind to the user.
    Fail(Failure),
}

/// Why it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Message 3 MIC did not match: the password is wrong (PSK).
    WrongPassword,
    /// Something we cannot read or do.
    Protocol(&'static str),
}

const KEY_INFO: usize = 5;
const KEY_LEN: usize = 7;
const REPLAY: usize = 9;
const NONCE: usize = 17;
const RSC: usize = 65;
const MIC_AT: usize = 81;
const DATA_LEN: usize = 97;
const DATA: usize = 99;

use wpa::info;

/// The station side.
pub struct Supplicant {
    setup: Setup,
    aa: [u8; 6],
    spa: [u8; 6],
    snonce: [u8; 32],
    /// PTK of the last message 1 (before message 3 confirms it).
    tptk: Option<Ptk>,
    ptk: Option<Ptk>,
    last_replay: Option<[u8; 8]>,
    random: fn(&mut [u8]),
    /// The 4-way handshake completed.
    pub done: bool,
}

impl Supplicant {
    #[must_use]
    pub fn new(setup: Setup, aa: [u8; 6], spa: [u8; 6], random: fn(&mut [u8])) -> Self {
        let mut snonce = [0u8; 32];
        random(&mut snonce);
        Self { setup, aa, spa, snonce, tptk: None, ptk: None, last_replay: None, random, done: false }
    }

    /// The PTK once installed.
    #[must_use]
    pub fn ptk(&self) -> Option<Ptk> {
        self.ptk
    }

    fn derive(&self, anonce: &[u8; 32]) -> Ptk {
        match self.setup.akm {
            Akm::Psk => {
                let p = wpa::ptk(&self.setup.pmk, &self.aa, &self.spa, anonce, &self.snonce);
                Ptk { kck: p.kck, kek: p.kek, tk: p.tk }
            }
            Akm::PskSha256 | Akm::Sae => derive_sha256(&self.setup.pmk, &self.aa, &self.spa, anonce, &self.snonce),
        }
    }

    /// Take an EAPOL frame from the access point.
    pub fn on_eapol(&mut self, eapol: &[u8], out: &mut Vec<Output>) {
        let Some(key) = wpa::parse(eapol) else { return };
        let expected = if self.setup.wpa1 { wpa::DESC_WPA } else { wpa::DESC_RSN };
        if key.descriptor != expected || key.info & info::ACK == 0 {
            return;
        }
        if let Some(last) = self.last_replay {
            // Replay counters only grow; message 1 repeated (our message 2
            // got lost) carries a larger one too.
            if key.replay <= last {
                return;
            }
        }
        let pairwise = key.info & info::PAIRWISE != 0;
        let has_mic = key.info & info::MIC != 0;
        if pairwise && !has_mic {
            self.message1(eapol, &key, out);
        } else if pairwise {
            self.message3(eapol, &key, out);
        } else if has_mic {
            self.group1(eapol, &key, out);
        }
    }

    fn message1(&mut self, _eapol: &[u8], key: &wpa::KeyFrame<'_>, out: &mut Vec<Output>) {
        // A new message 1 after completion is a rekey: fresh SNonce.
        if self.done {
            (self.random)(&mut self.snonce);
        }
        let tptk = self.derive(&key.nonce);
        self.tptk = Some(tptk);
        let info2 = self.setup.akm.version() | info::PAIRWISE | info::MIC;
        let key_length = if self.setup.wpa1 { key.key_length } else { 0 };
        let msg2 = self.build(key.version, info2, key_length, &key.replay, &self.snonce.clone(), &self.setup.our_ie.clone(), &tptk.kck);
        // Replay counter of message 1 is not «used» until a MIC'd frame
        // arrives; message 3 carries a larger one.
        out.push(Output::Send(msg2));
    }

    fn message3(&mut self, eapol: &[u8], key: &wpa::KeyFrame<'_>, out: &mut Vec<Output>) {
        let Some(tptk) = self.tptk else { return };
        if !verify(self.setup.akm, &tptk.kck, eapol) {
            out.push(Output::Fail(Failure::WrongPassword));
            return;
        }
        self.last_replay = Some(key.replay);
        let mut gtk = None;
        let mut igtk = None;
        if !self.setup.wpa1 {
            if key.info & info::ENCRYPTED_DATA == 0 {
                out.push(Output::Fail(Failure::Protocol("message 3 key data is not encrypted")));
                return;
            }
            let mut plain = alloc::vec![0u8; key.data.len()];
            let Some(len) = wpa::unwrap_key(&tptk.kek, key.data, &mut plain) else {
                out.push(Output::Fail(Failure::Protocol("message 3 key data does not unwrap")));
                return;
            };
            plain.truncate(len);
            let rsc = rsc(eapol);
            gtk = find_kde(&plain, 1).filter(|g| g.len() > 2).map(|g| (g[0] & 3, g[2..].to_vec(), rsc));
            igtk = find_kde(&plain, 9).filter(|g| g.len() >= 8 + 16).map(|g| {
                let ipn = u64::from_le_bytes([g[2], g[3], g[4], g[5], g[6], g[7], 0, 0]);
                let mut k = [0u8; 16];
                k.copy_from_slice(&g[8..24]);
                (u16::from_le_bytes([g[0], g[1]]), k, ipn)
            });
            if gtk.is_none() {
                out.push(Output::Fail(Failure::Protocol("no group key in message 3")));
                return;
            }
        }
        let info4 = self.setup.akm.version() | info::PAIRWISE | info::MIC | if self.setup.wpa1 { 0 } else { info::SECURE };
        let key_length = if self.setup.wpa1 { key.key_length } else { 0 };
        let msg4 = self.build(key.version, info4, key_length, &key.replay, &[0; 32], &[], &tptk.kck);
        out.push(Output::Send(msg4));
        out.push(Output::Pairwise(tptk.tk));
        self.ptk = Some(tptk);
        if let Some((index, key, rsc)) = gtk {
            out.push(Output::Group(index, key, rsc));
        }
        if let Some((index, key, ipn)) = igtk {
            out.push(Output::Igtk(index, key, ipn));
        }
        // Old WPA: the port opens after the group exchange.
        if !self.setup.wpa1 {
            self.done = true;
            out.push(Output::Done);
        }
    }

    fn group1(&mut self, eapol: &[u8], key: &wpa::KeyFrame<'_>, out: &mut Vec<Output>) {
        let Some(ptk) = self.ptk else { return };
        if !verify(self.setup.akm, &ptk.kck, eapol) {
            out.push(Output::Fail(Failure::Protocol("group key message MIC mismatch")));
            return;
        }
        self.last_replay = Some(key.replay);
        let mut plain = alloc::vec![0u8; key.data.len()];
        let Some(len) = wpa::unwrap_key(&ptk.kek, key.data, &mut plain) else {
            out.push(Output::Fail(Failure::Protocol("group key does not unwrap")));
            return;
        };
        plain.truncate(len);
        let rsc = rsc(eapol);
        let (index, gtk) = if self.setup.wpa1 {
            let index = ((key.info >> info::KEY_INDEX_SHIFT) & 3) as u8;
            let key_len = usize::from(key.key_length).clamp(16, 32).min(plain.len());
            (index, plain[..key_len].to_vec())
        } else {
            match find_kde(&plain, 1).filter(|g| g.len() > 2) {
                Some(g) => (g[0] & 3, g[2..].to_vec()),
                None => {
                    out.push(Output::Fail(Failure::Protocol("no group key in the group message")));
                    return;
                }
            }
        };
        if !self.setup.wpa1 {
            if let Some(g) = find_kde(&plain, 9).filter(|g| g.len() >= 24) {
                let mut k = [0u8; 16];
                k.copy_from_slice(&g[8..24]);
                let ipn = u64::from_le_bytes([g[2], g[3], g[4], g[5], g[6], g[7], 0, 0]);
                out.push(Output::Igtk(u16::from_le_bytes([g[0], g[1]]), k, ipn));
            }
        }
        let mut info2 = self.setup.akm.version() | info::MIC | info::SECURE;
        if self.setup.wpa1 {
            info2 |= u16::from(index) << info::KEY_INDEX_SHIFT;
        }
        let key_length = if self.setup.wpa1 { key.key_length } else { 0 };
        let reply = self.build(key.version, info2, key_length, &key.replay, &[0; 32], &[], &ptk.kck);
        out.push(Output::Send(reply));
        out.push(Output::Group(index, gtk, rsc));
        if self.setup.wpa1 && !self.done {
            self.done = true;
            out.push(Output::Done);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build(&self, version: u8, key_info: u16, key_length: u16, replay: &[u8; 8], nonce: &[u8; 32], data: &[u8], kck: &[u8; 16]) -> Vec<u8> {
        let descriptor = if self.setup.wpa1 { wpa::DESC_WPA } else { wpa::DESC_RSN };
        build_key(self.setup.akm, version, descriptor, key_info, key_length, replay, nonce, data, kck)
    }
}

/// PTK by KDF-SHA256 (AKM 6 and 8): KCK, KEK, TK of 16 bytes each.
#[must_use]
pub fn derive_sha256(pmk: &[u8; 32], aa: &[u8; 6], spa: &[u8; 6], anonce: &[u8; 32], snonce: &[u8; 32]) -> Ptk {
    let mut data = Vec::with_capacity(76);
    let (lo, hi) = if aa < spa { (aa, spa) } else { (spa, aa) };
    data.extend_from_slice(lo);
    data.extend_from_slice(hi);
    let (lo, hi) = if anonce < snonce { (anonce, snonce) } else { (snonce, anonce) };
    data.extend_from_slice(lo);
    data.extend_from_slice(hi);
    let raw = kdf_sha256(pmk, "Pairwise key expansion", &data, 384);
    let mut ptk = Ptk { kck: [0; 16], kek: [0; 16], tk: [0; 16] };
    ptk.kck.copy_from_slice(&raw[..16]);
    ptk.kek.copy_from_slice(&raw[16..32]);
    ptk.tk.copy_from_slice(&raw[32..48]);
    ptk
}

/// MIC of an EAPOL-Key frame for this AKM (the MIC field zeroed).
#[must_use]
pub fn mic(akm: Akm, kck: &[u8; 16], eapol: &[u8]) -> [u8; 16] {
    match akm {
        Akm::Psk => wpa::mic(kck, eapol),
        Akm::PskSha256 | Akm::Sae => cmac(kck, &[eapol]),
    }
}

/// Check the MIC of a frame.
#[must_use]
pub fn verify(akm: Akm, kck: &[u8; 16], eapol: &[u8]) -> bool {
    if eapol.len() < MIC_AT + 16 {
        return false;
    }
    let mut copy = eapol.to_vec();
    copy[MIC_AT..MIC_AT + 16].fill(0);
    mic(akm, kck, &copy) == eapol[MIC_AT..MIC_AT + 16]
}

/// Build a signed EAPOL-Key frame (802.1X body).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn build_key(akm: Akm, version: u8, descriptor: u8, key_info: u16, key_length: u16, replay: &[u8; 8], nonce: &[u8; 32], data: &[u8], kck: &[u8; 16]) -> Vec<u8> {
    let len = DATA + data.len();
    let mut out = alloc::vec![0u8; len];
    out[0] = version;
    out[1] = 3;
    out[2..4].copy_from_slice(&((len - 4) as u16).to_be_bytes());
    out[4] = descriptor;
    out[KEY_INFO..KEY_INFO + 2].copy_from_slice(&key_info.to_be_bytes());
    out[KEY_LEN..KEY_LEN + 2].copy_from_slice(&key_length.to_be_bytes());
    out[REPLAY..REPLAY + 8].copy_from_slice(replay);
    out[NONCE..NONCE + 32].copy_from_slice(nonce);
    out[DATA_LEN..DATA_LEN + 2].copy_from_slice(&(data.len() as u16).to_be_bytes());
    out[DATA..].copy_from_slice(data);
    if key_info & info::MIC != 0 {
        let sign = mic(akm, kck, &out);
        out[MIC_AT..MIC_AT + 16].copy_from_slice(&sign);
    }
    out
}

/// Key RSC of a frame (little-endian, six bytes used).
fn rsc(eapol: &[u8]) -> u64 {
    eapol.get(RSC..RSC + 8).map_or(0, |r| u64::from_le_bytes([r[0], r[1], r[2], r[3], r[4], r[5], 0, 0]))
}

/// Body of an RSN KDE (`dd len 00-0f-ac type`), after OUI and type.
#[must_use]
pub fn find_kde(data: &[u8], kind: u8) -> Option<&[u8]> {
    let mut at = 0;
    while at + 2 <= data.len() {
        let (tag, len) = (data[at], usize::from(data[at + 1]));
        if tag == 0xdd && len == 0 {
            break; // padding
        }
        let body = data.get(at + 2..at + 2 + len)?;
        if tag == 0xdd && len >= 4 && body[..4] == [0x00, 0x0f, 0xac, kind] {
            return Some(&body[4..]);
        }
        at += 2 + len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zero_random(buf: &mut [u8]) {
        for (i, byte) in buf.iter_mut().enumerate() {
            *byte = i as u8 ^ 0x5c;
        }
    }

    /// A handshake against an authenticator written from the standard
    /// (`crate::ap`) is in `station` tests; here — the MIC kinds.
    #[test]
    fn cmac_mic_verifies_and_sha1_differs() {
        let kck = [9u8; 16];
        for akm in [Akm::Psk, Akm::PskSha256, Akm::Sae] {
            let frame = build_key(akm, 2, wpa::DESC_RSN, akm.version() | info::MIC, 0, &[0; 8], &[1; 32], &[], &kck);
            assert!(verify(akm, &kck, &frame));
        }
        let frame = build_key(Akm::Sae, 2, wpa::DESC_RSN, info::MIC, 0, &[0; 8], &[1; 32], &[], &kck);
        assert!(!verify(Akm::Psk, &kck, &frame));
    }

    #[test]
    fn kde_search_skips_padding() {
        let data = [0x30, 2, 1, 0, 0xdd, 6, 0x00, 0x0f, 0xac, 1, 0x01, 0x00, 0xdd, 0];
        assert_eq!(find_kde(&data, 1), Some(&[0x01, 0x00][..]));
        assert_eq!(find_kde(&data, 9), None);
    }

    #[test]
    fn message1_gets_message2_with_our_ie() {
        let setup = Setup { akm: Akm::Psk, wpa1: false, group: suite::CCMP, our_ie: wpa::RSN_IE.to_vec(), pmk: [3; 32] };
        let mut s = Supplicant::new(setup, [1; 6], [2; 6], zero_random);
        let msg1 = build_key(Akm::Psk, 2, wpa::DESC_RSN, 2 | info::PAIRWISE | info::ACK, 16, &[0, 0, 0, 0, 0, 0, 0, 1], &[7; 32], &[], &[0; 16]);
        let mut out = Vec::new();
        s.on_eapol(&msg1, &mut out);
        let Output::Send(msg2) = &out[0] else { panic!() };
        let parsed = wpa::parse(msg2).unwrap();
        assert_eq!(parsed.data, &wpa::RSN_IE[..]);
        let ptk = wpa::ptk(&[3; 32], &[1; 6], &[2; 6], &[7; 32], &parsed.nonce);
        assert!(wpa::verify(&ptk.kck, msg2));
    }
}
