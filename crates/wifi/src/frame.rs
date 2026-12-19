//! 802.11 MAC frames: the header, builders of the station's management
//! frames and parsers of what access points answer.

use alloc::vec::Vec;

/// Frame types and subtypes (frame control byte 0 = subtype << 4 | type << 2).
pub mod kind {
    pub const MGMT: u8 = 0;
    pub const CTRL: u8 = 1;
    pub const DATA: u8 = 2;
    pub const ASSOC_REQ: u8 = 0;
    pub const ASSOC_RESP: u8 = 1;
    pub const REASSOC_REQ: u8 = 2;
    pub const REASSOC_RESP: u8 = 3;
    pub const PROBE_REQ: u8 = 4;
    pub const PROBE_RESP: u8 = 5;
    pub const BEACON: u8 = 8;
    pub const DISASSOC: u8 = 10;
    pub const AUTH: u8 = 11;
    pub const DEAUTH: u8 = 12;
    pub const ACTION: u8 = 13;
    pub const DATA_PLAIN: u8 = 0;
    pub const NULL: u8 = 4;
    pub const QOS_DATA: u8 = 8;
    pub const QOS_NULL: u8 = 12;
}

/// Frame control bits of byte 1.
pub const TO_DS: u8 = 0x01;
pub const FROM_DS: u8 = 0x02;
pub const MORE_FRAGS: u8 = 0x04;
pub const RETRY: u8 = 0x08;
pub const PWR_MGT: u8 = 0x10;
pub const PROTECTED: u8 = 0x40;

/// Authentication algorithms.
pub const AUTH_OPEN: u16 = 0;
pub const AUTH_SAE: u16 = 3;

/// Capability bits.
pub const CAP_ESS: u16 = 1 << 0;
pub const CAP_PRIVACY: u16 = 1 << 4;
pub const CAP_SHORT_PREAMBLE: u16 = 1 << 5;
pub const CAP_SHORT_SLOT: u16 = 1 << 10;

pub const BROADCAST: [u8; 6] = [0xff; 6];

/// A read-only view of an MPDU (without FCS).
#[derive(Clone, Copy)]
pub struct Frame<'a>(pub &'a [u8]);

impl<'a> Frame<'a> {
    /// At least a three-address header.
    #[must_use]
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        let frame = Self(data);
        (data.len() >= 10 && data.len() >= frame.header_len().min(24)).then_some(frame)
    }
    #[must_use]
    pub fn kind(&self) -> u8 {
        (self.0[0] >> 2) & 3
    }
    #[must_use]
    pub fn subtype(&self) -> u8 {
        self.0[0] >> 4
    }
    #[must_use]
    pub fn is(&self, kind: u8, subtype: u8) -> bool {
        self.kind() == kind && self.subtype() == subtype
    }
    #[must_use]
    pub fn flags(&self) -> u8 {
        self.0[1]
    }
    #[must_use]
    pub fn protected(&self) -> bool {
        self.0[1] & PROTECTED != 0
    }
    #[must_use]
    pub fn retry(&self) -> bool {
        self.0[1] & RETRY != 0
    }
    #[must_use]
    pub fn is_qos_data(&self) -> bool {
        self.kind() == kind::DATA && self.subtype() & 0x08 != 0
    }
    fn addr(&self, at: usize) -> [u8; 6] {
        let mut out = [0u8; 6];
        if let Some(bytes) = self.0.get(at..at + 6) {
            out.copy_from_slice(bytes);
        }
        out
    }
    #[must_use]
    pub fn addr1(&self) -> [u8; 6] {
        self.addr(4)
    }
    #[must_use]
    pub fn addr2(&self) -> [u8; 6] {
        self.addr(10)
    }
    #[must_use]
    pub fn addr3(&self) -> [u8; 6] {
        self.addr(16)
    }
    /// Sequence number (12 bits) and fragment number.
    #[must_use]
    pub fn seq(&self) -> (u16, u8) {
        if self.0.len() < 24 {
            return (0, 0);
        }
        let sc = u16::from_le_bytes([self.0[22], self.0[23]]);
        (sc >> 4, (sc & 0xf) as u8)
    }
    /// Header length: 24, +6 with four addresses, +2 QoS, +4 HT control.
    #[must_use]
    pub fn header_len(&self) -> usize {
        header_len(self.0)
    }
    /// TID of a QoS data frame (0 otherwise).
    #[must_use]
    pub fn tid(&self) -> u8 {
        if !self.is_qos_data() {
            return 0;
        }
        let at = if self.0[1] & 3 == 3 { 30 } else { 24 };
        self.0.get(at).map_or(0, |q| q & 0x0f)
    }
    /// A-MSDU present bit of the QoS control.
    #[must_use]
    pub fn amsdu(&self) -> bool {
        if !self.is_qos_data() {
            return false;
        }
        let at = if self.0[1] & 3 == 3 { 30 } else { 24 };
        self.0.get(at).is_some_and(|q| q & 0x80 != 0)
    }
    /// Body after the header.
    #[must_use]
    pub fn body(&self) -> &'a [u8] {
        self.0.get(self.header_len()..).unwrap_or(&[])
    }
}

/// Header length of a frame by its frame control.
#[must_use]
pub fn header_len(data: &[u8]) -> usize {
    if data.len() < 2 {
        return 24;
    }
    let kind = (data[0] >> 2) & 3;
    if kind == kind::CTRL {
        return 10;
    }
    let mut len = 24;
    if kind == kind::DATA {
        if data[1] & 3 == 3 {
            len += 6;
        }
        if data[0] & 0x80 != 0 {
            len += 2;
            // HT control with the order bit in QoS frames.
            if data[1] & 0x80 != 0 {
                len += 4;
            }
        }
    } else if kind == kind::MGMT && data[1] & 0x80 != 0 {
        len += 4;
    }
    len
}

/// Management header.
#[must_use]
pub fn mgmt_header(subtype: u8, da: &[u8; 6], sa: &[u8; 6], bssid: &[u8; 6], seq: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.push(subtype << 4);
    out.push(0);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(da);
    out.extend_from_slice(sa);
    out.extend_from_slice(bssid);
    out.extend_from_slice(&(seq << 4).to_le_bytes());
    out
}

/// Probe request: wildcard or named SSID, our rates, HT capabilities.
#[must_use]
pub fn probe_request(own: &[u8; 6], ssid: &[u8], five_ghz: bool, ht: Option<&[u8]>, seq: u16) -> Vec<u8> {
    let mut out = mgmt_header(kind::PROBE_REQ, &BROADCAST, own, &BROADCAST, seq);
    crate::ie::push(&mut out, crate::ie::id::SSID, ssid);
    let (rates, ext) = crate::ie::our_rates(five_ghz);
    crate::ie::push(&mut out, crate::ie::id::RATES, rates);
    if !ext.is_empty() {
        crate::ie::push(&mut out, crate::ie::id::EXT_RATES, ext);
    }
    if let Some(ht) = ht {
        crate::ie::push(&mut out, crate::ie::id::HT_CAPS, ht);
    }
    out
}

/// Authentication frame.
#[must_use]
pub fn auth(own: &[u8; 6], bssid: &[u8; 6], algorithm: u16, transaction: u16, status: u16, body: &[u8], seq: u16) -> Vec<u8> {
    auth_from(own, bssid, bssid, algorithm, transaction, status, body, seq)
}

/// Authentication frame of an access point to a station: the BSSID (addr3)
/// is the access point's own address (mac80211 drops an answer whose BSSID
/// is not the one it authenticates with, 19.12).
#[must_use]
pub fn auth_reply(bssid: &[u8; 6], sta: &[u8; 6], algorithm: u16, transaction: u16, status: u16, body: &[u8], seq: u16) -> Vec<u8> {
    auth_from(bssid, sta, bssid, algorithm, transaction, status, body, seq)
}

#[allow(clippy::too_many_arguments)]
fn auth_from(from: &[u8; 6], to: &[u8; 6], bssid: &[u8; 6], algorithm: u16, transaction: u16, status: u16, body: &[u8], seq: u16) -> Vec<u8> {
    let mut out = mgmt_header(kind::AUTH, to, from, bssid, seq);
    out.extend_from_slice(&algorithm.to_le_bytes());
    out.extend_from_slice(&transaction.to_le_bytes());
    out.extend_from_slice(&status.to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// Deauthentication (or disassociation) with a reason.
#[must_use]
pub fn deauth(subtype: u8, from: &[u8; 6], to: &[u8; 6], bssid: &[u8; 6], reason: u16, seq: u16) -> Vec<u8> {
    let mut out = mgmt_header(subtype, to, from, bssid, seq);
    out.extend_from_slice(&reason.to_le_bytes());
    out
}

/// What a beacon or probe response says.
pub struct BeaconInfo<'a> {
    pub bssid: [u8; 6],
    pub tsf: u64,
    pub interval: u16,
    pub capability: u16,
    pub ies: &'a [u8],
}

/// Parse a beacon or probe response.
#[must_use]
pub fn parse_beacon(data: &[u8]) -> Option<BeaconInfo<'_>> {
    let frame = Frame::parse(data)?;
    if !(frame.is(kind::MGMT, kind::BEACON) || frame.is(kind::MGMT, kind::PROBE_RESP)) {
        return None;
    }
    let body = frame.body();
    if body.len() < 12 {
        return None;
    }
    Some(BeaconInfo {
        bssid: frame.addr3(),
        tsf: u64::from_le_bytes(body[0..8].try_into().ok()?),
        interval: u16::from_le_bytes([body[8], body[9]]),
        capability: u16::from_le_bytes([body[10], body[11]]),
        ies: &body[12..],
    })
}

/// An authentication frame's fields.
pub struct AuthInfo<'a> {
    pub algorithm: u16,
    pub transaction: u16,
    pub status: u16,
    pub body: &'a [u8],
}

#[must_use]
pub fn parse_auth(data: &[u8]) -> Option<AuthInfo<'_>> {
    let frame = Frame::parse(data)?;
    if !frame.is(kind::MGMT, kind::AUTH) {
        return None;
    }
    let b = frame.body();
    if b.len() < 6 {
        return None;
    }
    Some(AuthInfo {
        algorithm: u16::from_le_bytes([b[0], b[1]]),
        transaction: u16::from_le_bytes([b[2], b[3]]),
        status: u16::from_le_bytes([b[4], b[5]]),
        body: &b[6..],
    })
}

/// An association response's fields.
pub struct AssocInfo<'a> {
    pub capability: u16,
    pub status: u16,
    pub aid: u16,
    pub ies: &'a [u8],
}

#[must_use]
pub fn parse_assoc_response(data: &[u8]) -> Option<AssocInfo<'_>> {
    let frame = Frame::parse(data)?;
    if !(frame.is(kind::MGMT, kind::ASSOC_RESP) || frame.is(kind::MGMT, kind::REASSOC_RESP)) {
        return None;
    }
    let b = frame.body();
    if b.len() < 6 {
        return None;
    }
    Some(AssocInfo {
        capability: u16::from_le_bytes([b[0], b[1]]),
        status: u16::from_le_bytes([b[2], b[3]]),
        aid: u16::from_le_bytes([b[4], b[5]]) & 0x3fff,
        ies: &b[6..],
    })
}

/// Human words for status codes a router answers with (Windows says
/// «Не удаётся подключиться к этой сети»; we add why).
#[must_use]
pub fn status_text(status: u16) -> &'static str {
    match status {
        0 => "успешно",
        1 => "отказ без причины",
        10 => "роутер не принял наши возможности",
        12 => "отказ по иной причине",
        13 | 15 => "роутер не принял способ входа",
        14 => "нарушен порядок входа",
        17 => "роутер занят: слишком много устройств",
        18 => "роутер не принял скорости",
        27 => "роутер требует 802.11n",
        30 => "роутер просит повторить позже (защита кадров)",
        31 => "нарушена политика защиты кадров",
        40 => "неверный элемент",
        41 => "роутер не принял групповой шифр",
        42 => "роутер не принял шифр",
        43 => "роутер не принял способ ключей",
        45 => "роутер не принял RSN",
        53 => "неверный PMKID",
        72 => "неверный элемент RSN",
        76 => "роутер просит повторить вход (защита от перегрузки)",
        77 => "роутер не принял группу SAE",
        126 => "роутеру нужен WPA3 с H2E, которого у нас пока нет",
        _ => "отказ роутера",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_lengths() {
        assert_eq!(header_len(&[0x08, 0x01]), 24);
        assert_eq!(header_len(&[0x88, 0x02]), 26);
        assert_eq!(header_len(&[0x88, 0x03]), 32);
        assert_eq!(header_len(&[0xd4, 0x00]), 10);
    }

    #[test]
    fn auth_round_trip() {
        let frame = auth(&[2; 6], &[4; 6], AUTH_OPEN, 1, 0, &[], 7);
        let info = parse_auth(&frame).unwrap();
        assert_eq!((info.algorithm, info.transaction, info.status), (0, 1, 0));
        assert_eq!(Frame(&frame).seq(), (7, 0));
        assert_eq!(Frame(&frame).addr1(), [4; 6]);
    }
}
