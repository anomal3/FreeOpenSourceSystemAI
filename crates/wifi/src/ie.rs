//! Information elements of beacons, probe responses and association frames:
//! the iterator, RSN/WPA parsing and building, the station's own elements.

use alloc::vec::Vec;

/// Element IDs we read or write.
pub mod id {
    pub const SSID: u8 = 0;
    pub const RATES: u8 = 1;
    pub const DS_PARAMS: u8 = 3;
    pub const TIM: u8 = 5;
    pub const COUNTRY: u8 = 7;
    pub const HT_CAPS: u8 = 45;
    pub const RSN: u8 = 48;
    pub const EXT_RATES: u8 = 50;
    pub const HT_OPERATION: u8 = 61;
    pub const MMIE: u8 = 76;
    pub const EXT_CAPS: u8 = 127;
    pub const VENDOR: u8 = 221;
    pub const RSNX: u8 = 244;
}

/// Cipher and AKM suite selectors as `OUI << 8 | type`.
pub mod suite {
    pub const WEP40: u32 = 0x000F_AC01;
    pub const TKIP: u32 = 0x000F_AC02;
    pub const CCMP: u32 = 0x000F_AC04;
    pub const WEP104: u32 = 0x000F_AC05;
    pub const BIP_CMAC: u32 = 0x000F_AC06;
    pub const GCMP: u32 = 0x000F_AC08;
    pub const AKM_8021X: u32 = 0x000F_AC01;
    pub const AKM_PSK: u32 = 0x000F_AC02;
    pub const AKM_FT_PSK: u32 = 0x000F_AC04;
    pub const AKM_PSK_SHA256: u32 = 0x000F_AC06;
    pub const AKM_SAE: u32 = 0x000F_AC08;
    pub const AKM_FT_SAE: u32 = 0x000F_AC09;
    pub const AKM_OWE: u32 = 0x000F_AC12;
}

/// RSN capability bits.
pub const RSN_CAP_MFPR: u16 = 1 << 6;
pub const RSN_CAP_MFPC: u16 = 1 << 7;

/// Iterator over `(id, body)` of a run of elements; stops at the first
/// truncated one.
#[derive(Clone)]
pub struct Elements<'a>(pub &'a [u8]);

impl<'a> Iterator for Elements<'a> {
    type Item = (u8, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let data = self.0;
        if data.len() < 2 {
            return None;
        }
        let len = usize::from(data[1]);
        let body = data.get(2..2 + len)?;
        self.0 = &data[2 + len..];
        Some((data[0], body))
    }
}

/// First element with this ID.
#[must_use]
pub fn find(ies: &[u8], wanted: u8) -> Option<&[u8]> {
    Elements(ies).find(|(tag, _)| *tag == wanted).map(|(_, body)| body)
}

/// Vendor element by OUI and type; the body after them.
#[must_use]
pub fn vendor(ies: &[u8], oui: [u8; 3], kind: u8) -> Option<&[u8]> {
    Elements(ies)
        .find(|(tag, body)| *tag == id::VENDOR && body.len() >= 4 && body[..3] == oui && body[3] == kind)
        .map(|(_, body)| &body[4..])
}

/// Microsoft OUI: WPA (type 1) and WMM (type 2).
pub const MS_OUI: [u8; 3] = [0x00, 0x50, 0xf2];

/// Security parameters of an RSN (or old WPA) element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rsn {
    pub group: u32,
    pub pairwise: Vec<u32>,
    pub akm: Vec<u32>,
    pub caps: u16,
    pub group_mgmt: Option<u32>,
    /// Old WPA (Microsoft vendor element): suites are converted to the RSN
    /// selectors with the same type number.
    pub wpa1: bool,
}

fn suite_at(body: &[u8], at: usize) -> Option<u32> {
    body.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn suites(body: &[u8], at: &mut usize) -> Option<Vec<u32>> {
    let count = usize::from(u16::from_le_bytes([*body.get(*at)?, *body.get(*at + 1)?]));
    *at += 2;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(suite_at(body, *at)?);
        *at += 4;
    }
    Some(out)
}

/// Parse the body of an RSN element. Missing trailing fields take the
/// defaults of the standard (CCMP and 802.1X).
#[must_use]
pub fn parse_rsn(body: &[u8]) -> Option<Rsn> {
    if body.len() < 2 || u16::from_le_bytes([body[0], body[1]]) != 1 {
        return None;
    }
    let mut rsn = Rsn { group: suite::CCMP, pairwise: alloc::vec![suite::CCMP], akm: alloc::vec![suite::AKM_8021X], caps: 0, group_mgmt: None, wpa1: false };
    let mut at = 2;
    if body.len() >= at + 4 {
        rsn.group = suite_at(body, at)?;
        at += 4;
    }
    if body.len() >= at + 2 {
        rsn.pairwise = suites(body, &mut at)?;
    }
    if body.len() >= at + 2 {
        rsn.akm = suites(body, &mut at)?;
    }
    if body.len() >= at + 2 {
        rsn.caps = u16::from_le_bytes([body[at], body[at + 1]]);
        at += 2;
    }
    if body.len() >= at + 2 {
        // PMKID list.
        let count = usize::from(u16::from_le_bytes([body[at], body[at + 1]]));
        at += 2 + 16 * count;
    }
    if body.len() >= at + 4 {
        rsn.group_mgmt = suite_at(body, at);
    }
    Some(rsn)
}

/// Parse the body of the old WPA element after OUI and type.
#[must_use]
pub fn parse_wpa(body: &[u8]) -> Option<Rsn> {
    if body.len() < 2 || u16::from_le_bytes([body[0], body[1]]) != 1 {
        return None;
    }
    let to_rsn = |s: u32| if s >> 8 == 0x0050F2 { 0x000F_AC00 | (s & 0xff) } else { s };
    let mut rsn = Rsn { group: suite::TKIP, pairwise: alloc::vec![suite::TKIP], akm: alloc::vec![suite::AKM_8021X], caps: 0, group_mgmt: None, wpa1: true };
    let mut at = 2;
    if body.len() >= at + 4 {
        rsn.group = to_rsn(suite_at(body, at)?);
        at += 4;
    }
    if body.len() >= at + 2 {
        rsn.pairwise = suites(body, &mut at)?.into_iter().map(to_rsn).collect();
    }
    if body.len() >= at + 2 {
        rsn.akm = suites(body, &mut at)?.into_iter().map(to_rsn).collect();
    }
    Some(rsn)
}

/// Build the station's RSN element (with ID and length).
#[must_use]
pub fn build_rsn(group: u32, pairwise: u32, akm: u32, caps: u16, group_mgmt: Option<u32>) -> Vec<u8> {
    let mut out = alloc::vec![id::RSN, 0, 1, 0];
    out.extend_from_slice(&group.to_be_bytes());
    out.extend_from_slice(&[1, 0]);
    out.extend_from_slice(&pairwise.to_be_bytes());
    out.extend_from_slice(&[1, 0]);
    out.extend_from_slice(&akm.to_be_bytes());
    out.extend_from_slice(&caps.to_le_bytes());
    if let Some(mgmt) = group_mgmt {
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&mgmt.to_be_bytes());
    }
    out[1] = (out.len() - 2) as u8;
    out
}

/// Build the station's old WPA element (Microsoft OUI).
#[must_use]
pub fn build_wpa(group: u32, pairwise: u32, akm: u32) -> Vec<u8> {
    let ms = |s: u32| 0x0050_F200 | (s & 0xff);
    let mut out = alloc::vec![id::VENDOR, 0, 0x00, 0x50, 0xf2, 0x01, 1, 0];
    out.extend_from_slice(&ms(group).to_be_bytes());
    out.extend_from_slice(&[1, 0]);
    out.extend_from_slice(&ms(pairwise).to_be_bytes());
    out.extend_from_slice(&[1, 0]);
    out.extend_from_slice(&ms(akm).to_be_bytes());
    out[1] = (out.len() - 2) as u8;
    out
}

/// Append one element.
pub fn push(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(tag);
    out.push(body.len() as u8);
    out.extend_from_slice(body);
}

/// Our rates in 500 kbit/s units: 802.11b/g on 2.4 GHz, OFDM on 5 GHz.
/// Returns (supported rates, extended rates).
#[must_use]
pub fn our_rates(five_ghz: bool) -> (&'static [u8], &'static [u8]) {
    if five_ghz {
        (&[12, 18, 24, 36, 48, 72, 96, 108], &[])
    } else {
        (&[2, 4, 11, 22, 12, 18, 24, 36], &[48, 72, 96, 108])
    }
}

/// The WMM information element of a station without power save (QoS info
/// zero) — access points that are «n only» refuse a station without it.
pub const WMM_INFO: [u8; 9] = [id::VENDOR, 7, 0x00, 0x50, 0xf2, 0x02, 0x00, 0x01, 0x00];

/// Default HT capabilities (body, 26 bytes): HT20, short GI 20, one
/// spatial stream (MCS 0–7), A-MPDU receive not offered in practice (we
/// decline block-ack sessions), max A-MSDU 3839.
#[must_use]
pub fn default_ht_caps(streams: u8) -> [u8; 26] {
    let mut caps = [0u8; 26];
    // Capabilities info: SM power save disabled (bits 2-3 = 3), short GI 20 (bit 5).
    let info: u16 = (3 << 2) | (1 << 5);
    caps[0..2].copy_from_slice(&info.to_le_bytes());
    // A-MPDU parameters: max length exponent 3 (64 KiB), spacing 4 µs... (6).
    caps[2] = 0x03 | (6 << 2);
    for i in 0..usize::from(streams.clamp(1, 3)) {
        caps[3 + i] = 0xff;
    }
    caps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsn_round_trip_and_defaults() {
        let ie = build_rsn(suite::CCMP, suite::CCMP, suite::AKM_SAE, RSN_CAP_MFPC | RSN_CAP_MFPR, Some(suite::BIP_CMAC));
        let rsn = parse_rsn(&ie[2..]).unwrap();
        assert_eq!(rsn.akm, alloc::vec![suite::AKM_SAE]);
        assert_eq!(rsn.caps & RSN_CAP_MFPR, RSN_CAP_MFPR);
        assert_eq!(rsn.group_mgmt, Some(suite::BIP_CMAC));
        // The element `wpa` (crate) sends for WPA2-PSK matches ours.
        assert_eq!(build_rsn(suite::CCMP, suite::CCMP, suite::AKM_PSK, 0, None), wpa::RSN_IE.to_vec());
        // Version only: defaults.
        let short = parse_rsn(&[1, 0]).unwrap();
        assert_eq!((short.group, short.akm[0]), (suite::CCMP, suite::AKM_8021X));
    }

    #[test]
    fn wpa1_converts_suites() {
        let ie = build_wpa(suite::TKIP, suite::CCMP, suite::AKM_PSK);
        let body = vendor(&ie, MS_OUI, 1).unwrap();
        let wpa = parse_wpa(body).unwrap();
        assert!(wpa.wpa1);
        assert_eq!((wpa.group, wpa.pairwise[0], wpa.akm[0]), (suite::TKIP, suite::CCMP, suite::AKM_PSK));
    }

    #[test]
    fn iterator_stops_on_truncation() {
        let ies = [0u8, 3, b'a', b'b', b'c', 1, 8, 2];
        let all: Vec<_> = Elements(&ies).collect();
        assert_eq!(all.len(), 1);
        assert_eq!(find(&ies, id::SSID), Some(&b"abc"[..]));
    }
}
