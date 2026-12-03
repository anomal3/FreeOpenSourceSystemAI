//! Regulatory domain: which channels we may use and where we may not send
//! first (passive scanning only).
//!
//! Two domains, from wireless-regdb (the database of Linux):
//!
//! * **00, the world** (the default — the machine does not know where it
//!   is): 2.4 GHz channels 1–11 active, 12–13 listen only; 5 GHz 36–48 and
//!   149–165 listen only, 52–64 and 100–144 listen only and DFS (radar).
//! * **RU**: 2.4 GHz 1–13 active (2400–2483.5 MHz, 20 dBm); 5 GHz 36–64 and
//!   132–165 (5150–5350 and 5650–5850 MHz, 20 dBm, indoors).
//!
//! «Listen only» means the station never sends a probe there; it waits for a
//! beacon. It may still associate with an access point it heard (the access
//! point started the conversation — `NO-IR` of regdb is lifted by a beacon,
//! as in Linux). We never start a network and do no radar detection, so DFS
//! channels are fine for a station that only follows its access point.

use alloc::vec::Vec;

use crate::radio::{Caps, Channel};

/// Country of the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Country {
    World,
    Ru,
}

impl Country {
    /// By the two letters of a country element or the settings.
    #[must_use]
    pub fn from_code(code: &[u8]) -> Self {
        match code {
            b"RU" | b"ru" => Self::Ru,
            _ => Self::World,
        }
    }

    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::World => "00",
            Self::Ru => "RU",
        }
    }
}

/// One channel and how it may be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub channel: Channel,
    /// Only listen for beacons, never probe.
    pub passive: bool,
    /// Radar channel (DFS).
    pub dfs: bool,
    /// Power limit, dBm EIRP.
    pub max_dbm: i8,
}

const FIVE_LOW: [u8; 8] = [36, 40, 44, 48, 52, 56, 60, 64];
const FIVE_MID: [u8; 12] = [100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140, 144];
const FIVE_HIGH: [u8; 5] = [149, 153, 157, 161, 165];

/// The channels of `country` the card `caps` can tune to.
#[must_use]
pub fn channels(country: Country, caps: &Caps) -> Vec<Rule> {
    let mut out = Vec::new();
    if caps.band_2ghz {
        for number in 1..=13u8 {
            let passive = country == Country::World && number >= 12;
            out.push(Rule { channel: Channel::new(number), passive, dfs: false, max_dbm: 20 });
        }
    }
    if caps.band_5ghz {
        for &number in FIVE_LOW.iter().chain(FIVE_MID.iter()).chain(FIVE_HIGH.iter()) {
            let dfs = (52..=144).contains(&number);
            let (allowed, passive) = match country {
                Country::World => (true, true),
                // RU: 5150–5350 and 5650–5850 MHz.
                Country::Ru => (number <= 64 || number >= 132, false),
            };
            if allowed {
                out.push(Rule { channel: Channel::new(number), passive: passive || dfs, dfs, max_dbm: 20 });
            }
        }
    }
    out
}

/// Is `channel` usable at all in `country`.
#[must_use]
pub fn allowed(country: Country, caps: &Caps, channel: Channel) -> bool {
    channels(country, caps).iter().any(|rule| rule.channel == channel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both() -> Caps {
        Caps { band_2ghz: true, band_5ghz: true, hw_scan: false, ht_caps: None, max_power_dbm: 20 }
    }

    #[test]
    fn world_listens_on_12_13_and_5ghz() {
        let rules = channels(Country::World, &both());
        let ch = |n: u8| rules.iter().find(|r| r.channel.number == n).copied();
        assert!(!ch(11).unwrap().passive);
        assert!(ch(12).unwrap().passive && ch(13).unwrap().passive);
        assert!(ch(14).is_none());
        assert!(ch(36).unwrap().passive && ch(100).unwrap().dfs);
    }

    #[test]
    fn russia_has_no_100_to_128() {
        let rules = channels(Country::Ru, &both());
        let has = |n: u8| rules.iter().any(|r| r.channel.number == n);
        assert!(has(13) && has(36) && has(64) && has(132) && has(165));
        assert!(!has(100) && !has(128));
        assert!(!rules.iter().find(|r| r.channel.number == 13).unwrap().passive);
        assert!(!rules.iter().find(|r| r.channel.number == 36).unwrap().passive);
    }

    #[test]
    fn frequencies() {
        assert_eq!(Channel::new(1).mhz(), 2412);
        assert_eq!(Channel::new(13).mhz(), 2472);
        assert_eq!(Channel::new(36).mhz(), 5180);
        assert_eq!(Channel::from_mhz(5745), Some(Channel::new(149)));
    }
}
