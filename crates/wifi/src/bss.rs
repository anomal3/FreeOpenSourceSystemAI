//! Networks heard: one record per access point (BSSID), what it offers and
//! how loud it is.

use alloc::string::String;
use alloc::vec::Vec;

use crate::frame::{BeaconInfo, CAP_PRIVACY};
use crate::ie::{self, Rsn, suite};
use crate::radio::Channel;

/// Protection of a network as the user sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    Open,
    Wep,
    /// Old WPA (TKIP or AES), password.
    WpaPersonal,
    Wpa2Personal,
    /// WPA2 and WPA3 at once (PSK and SAE offered).
    Wpa2Wpa3Personal,
    Wpa3Personal,
    /// 802.1X: login and password of an organisation.
    Enterprise,
    /// OWE («Enhanced Open») and other things we do not do.
    Other,
}

impl Security {
    /// As in the properties of a Windows network.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Open => "Открытая",
            Self::Wep => "WEP",
            Self::WpaPersonal => "WPA-Personal",
            Self::Wpa2Personal => "WPA2-Personal",
            Self::Wpa2Wpa3Personal => "WPA2/WPA3-Personal",
            Self::Wpa3Personal => "WPA3-Personal",
            Self::Enterprise => "WPA2-Enterprise",
            Self::Other => "Другая",
        }
    }

    /// Needs a password (a lock on the list).
    #[must_use]
    pub const fn secured(self) -> bool {
        !matches!(self, Self::Open)
    }

    /// We can join it.
    #[must_use]
    pub const fn supported(self) -> bool {
        matches!(self, Self::Open | Self::WpaPersonal | Self::Wpa2Personal | Self::Wpa2Wpa3Personal | Self::Wpa3Personal)
    }
}

/// One access point.
#[derive(Clone, Debug)]
pub struct Bss {
    pub bssid: [u8; 6],
    pub ssid: Vec<u8>,
    pub channel: Channel,
    /// Smoothed signal, dBm.
    pub signal_dbm: i8,
    pub interval: u16,
    pub capability: u16,
    /// Supported and extended rates (500 kbit/s, basic bit 0x80 kept).
    pub rates: Vec<u8>,
    pub rsn: Option<Rsn>,
    pub wpa: Option<Rsn>,
    pub ht: bool,
    pub wmm: bool,
    pub country: Option<[u8; 2]>,
    pub last_seen_ms: u64,
}

impl Bss {
    /// From a beacon or probe response heard on `heard_on` (the DS element
    /// wins: on 2.4 GHz neighbours leak into each other).
    #[must_use]
    pub fn from_beacon(info: &BeaconInfo<'_>, heard_on: Channel, signal_dbm: i8, now_ms: u64) -> Self {
        let mut bss = Self {
            bssid: info.bssid,
            ssid: Vec::new(),
            channel: heard_on,
            signal_dbm,
            interval: info.interval,
            capability: info.capability,
            rates: Vec::new(),
            rsn: None,
            wpa: None,
            ht: false,
            wmm: false,
            country: None,
            last_seen_ms: now_ms,
        };
        for (tag, body) in ie::Elements(info.ies) {
            match tag {
                ie::id::SSID => bss.ssid = body.to_vec(),
                ie::id::RATES | ie::id::EXT_RATES => bss.rates.extend_from_slice(body),
                ie::id::DS_PARAMS if body.len() == 1 => {
                    if heard_on.band == crate::radio::Band::Ghz2 && (1..=14).contains(&body[0]) {
                        bss.channel = Channel::new(body[0]);
                    }
                }
                ie::id::HT_OPERATION if !body.is_empty() => {
                    bss.ht = true;
                    if heard_on.band == crate::radio::Band::Ghz5 {
                        bss.channel = Channel::new(body[0]);
                    }
                }
                ie::id::HT_CAPS => bss.ht = true,
                ie::id::RSN => bss.rsn = ie::parse_rsn(body),
                ie::id::COUNTRY if body.len() >= 2 => bss.country = Some([body[0], body[1]]),
                ie::id::VENDOR if body.len() >= 4 && body[..3] == ie::MS_OUI => match body[3] {
                    1 => bss.wpa = ie::parse_wpa(&body[4..]),
                    2 => bss.wmm = true,
                    _ => {}
                },
                _ => {}
            }
        }
        bss
    }

    /// The SSID as text (lossy), `""` for a hidden network.
    #[must_use]
    pub fn name(&self) -> String {
        String::from_utf8_lossy(&self.ssid).into_owned()
    }

    /// Hidden network: empty or all-zero SSID.
    #[must_use]
    pub fn hidden(&self) -> bool {
        self.ssid.iter().all(|b| *b == 0)
    }

    #[must_use]
    pub fn security(&self) -> Security {
        if let Some(rsn) = &self.rsn {
            let psk = rsn.akm.iter().any(|a| matches!(*a, suite::AKM_PSK | suite::AKM_PSK_SHA256 | suite::AKM_FT_PSK));
            let sae = rsn.akm.iter().any(|a| matches!(*a, suite::AKM_SAE | suite::AKM_FT_SAE));
            return match (psk, sae) {
                (true, true) => Security::Wpa2Wpa3Personal,
                (true, false) => Security::Wpa2Personal,
                (false, true) => Security::Wpa3Personal,
                _ if rsn.akm.contains(&suite::AKM_8021X) => Security::Enterprise,
                _ => Security::Other,
            };
        }
        if let Some(wpa) = &self.wpa {
            return if wpa.akm.contains(&suite::AKM_PSK) { Security::WpaPersonal } else { Security::Enterprise };
        }
        if self.capability & CAP_PRIVACY != 0 { Security::Wep } else { Security::Open }
    }

    /// Signal as bars of the tray icon, 1–4 (Windows: four arcs).
    #[must_use]
    pub fn bars(&self) -> u8 {
        bars(self.signal_dbm)
    }

    /// Signal as percent (Windows «Качество сигнала»): −90 dBm → 0, −40 → 100.
    #[must_use]
    pub fn quality(&self) -> u8 {
        quality(self.signal_dbm)
    }
}

/// Bars for a signal in dBm.
#[must_use]
pub const fn bars(dbm: i8) -> u8 {
    match dbm {
        -55..=0 => 4,
        -67..=-56 => 3,
        -78..=-68 => 2,
        _ => 1,
    }
}

/// Percent for a signal in dBm.
#[must_use]
pub fn quality(dbm: i8) -> u8 {
    ((i16::from(dbm) + 90).clamp(0, 50) * 2) as u8
}

/// The table of heard access points.
#[derive(Default, Clone)]
pub struct Table {
    pub list: Vec<Bss>,
}

impl Table {
    /// Note a beacon or probe response.
    pub fn heard(&mut self, bss: Bss) {
        if let Some(old) = self.list.iter_mut().find(|old| old.bssid == bss.bssid) {
            // Probe responses name hidden networks; a beacon with an empty
            // SSID must not erase the name.
            let ssid = if bss.hidden() && !old.hidden() { core::mem::take(&mut old.ssid) } else { bss.ssid.clone() };
            // Smooth the signal: three parts old, one part new.
            let signal = ((i16::from(old.signal_dbm) * 3 + i16::from(bss.signal_dbm)) / 4) as i8;
            *old = bss;
            old.ssid = ssid;
            old.signal_dbm = signal;
        } else {
            self.list.push(bss);
        }
    }

    /// Forget access points not heard for `max_age_ms`.
    pub fn expire(&mut self, now_ms: u64, max_age_ms: u64) {
        self.list.retain(|bss| now_ms.saturating_sub(bss.last_seen_ms) <= max_age_ms);
    }

    /// The loudest access point of a network we can join.
    #[must_use]
    pub fn best(&self, ssid: &[u8]) -> Option<&Bss> {
        self.list
            .iter()
            .filter(|bss| bss.ssid == ssid && bss.security().supported())
            .max_by_key(|bss| bss.signal_dbm)
    }

    /// One entry per network name (the loudest access point), loudest
    /// first, hidden networks last — the list of «Доступные сети».
    #[must_use]
    pub fn networks(&self) -> Vec<Bss> {
        let mut out: Vec<Bss> = Vec::new();
        for bss in &self.list {
            if bss.hidden() {
                continue;
            }
            match out.iter_mut().find(|known| known.ssid == bss.ssid) {
                Some(known) if known.signal_dbm < bss.signal_dbm => *known = bss.clone(),
                Some(_) => {}
                None => out.push(bss.clone()),
            }
        }
        out.sort_by_key(|bss| core::cmp::Reverse(bss.signal_dbm));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beacon(rsn: Option<Vec<u8>>, ssid: &[u8]) -> Vec<u8> {
        let mut body = alloc::vec![0u8; 8];
        body.extend_from_slice(&100u16.to_le_bytes());
        body.extend_from_slice(&(1u16 | if rsn.is_some() { CAP_PRIVACY } else { 0 }).to_le_bytes());
        ie::push(&mut body, ie::id::SSID, ssid);
        ie::push(&mut body, ie::id::DS_PARAMS, &[6]);
        if let Some(rsn) = rsn {
            body.extend_from_slice(&rsn);
        }
        let mut frame = crate::frame::mgmt_header(crate::frame::kind::BEACON, &[0xff; 6], &[1; 6], &[1; 6], 0);
        frame.extend_from_slice(&body);
        frame
    }

    #[test]
    fn security_kinds() {
        let open = beacon(None, b"cafe");
        let info = crate::frame::parse_beacon(&open).unwrap();
        let bss = Bss::from_beacon(&info, Channel::new(5), -50, 0);
        assert_eq!((bss.security(), bss.channel.number, bss.name().as_str()), (Security::Open, 6, "cafe"));
        let mixed = beacon(Some(ie::build_rsn(suite::CCMP, suite::CCMP, suite::AKM_PSK, 0, None)), b"home");
        let mut bss = Bss::from_beacon(&crate::frame::parse_beacon(&mixed).unwrap(), Channel::new(6), -60, 0);
        assert_eq!(bss.security(), Security::Wpa2Personal);
        bss.rsn.as_mut().unwrap().akm.push(suite::AKM_SAE);
        assert_eq!(bss.security(), Security::Wpa2Wpa3Personal);
    }

    #[test]
    fn bars_and_quality() {
        assert_eq!((bars(-40), bars(-60), bars(-70), bars(-85)), (4, 3, 2, 1));
        assert_eq!((quality(-90), quality(-65), quality(-30)), (0, 50, 100));
    }
}
