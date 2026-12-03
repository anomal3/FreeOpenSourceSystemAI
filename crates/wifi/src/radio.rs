//! The contract between the Wi-Fi station and a driver.
//!
//! # Two kinds of hardware, one contract
//!
//! * **softmac** (ath9k, rtw88, the virtual radio of the harness): the card
//!   sends and receives raw 802.11 frames on the channel it is told; scan,
//!   authentication, association, keys and the cipher are ours
//!   ([`crate::station::Station`]).
//! * **offload** (iwlwifi/mvm, mt7921 — mac80211 drivers in Linux): the same
//!   frames, but the firmware scans by itself ([`Caps::hw_scan`]), encrypts
//!   with keys we hand it ([`Radio::set_key`] returns `Ok`) and wants to be
//!   told about the access point and the association ([`Radio::join`]):
//!   that is where iwlwifi adds its MAC context and station.
//!
//! A true fullmac card (brcmfmac: the firmware associates by itself) is not
//! a [`Radio`]; its driver uses [`crate::supplicant`] for the keys and hands
//! Ethernet frames to the kernel directly. None exists yet.
//!
//! Every method is called from one kernel task under one lock; nothing here
//! may block for long (a transmit queue that is full is `Busy`, not a wait).

use alloc::vec::Vec;

/// Band of a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Band {
    Ghz2,
    Ghz5,
    /// 6 GHz (Wi-Fi 6E/7, 5925–7125 MHz): channel numbers 1–233 repeat the
    /// 2.4 GHz ones, so the band is always given ([`Channel::new6`]).
    Ghz6,
}

/// A 20 MHz channel by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Channel {
    pub band: Band,
    pub number: u8,
}

impl Channel {
    /// Channel by number: 1–14 are 2.4 GHz, the rest 5 GHz.
    #[must_use]
    pub const fn new(number: u8) -> Self {
        Self { band: if number <= 14 { Band::Ghz2 } else { Band::Ghz5 }, number }
    }

    /// A 6 GHz channel by its number (1, 5, … 233; 2 is the 5935 MHz one).
    #[must_use]
    pub const fn new6(number: u8) -> Self {
        Self { band: Band::Ghz6, number }
    }

    /// Centre frequency in MHz.
    #[must_use]
    pub const fn mhz(self) -> u16 {
        match self.band {
            Band::Ghz2 if self.number == 14 => 2484,
            Band::Ghz2 => 2407 + 5 * self.number as u16,
            Band::Ghz5 => 5000 + 5 * self.number as u16,
            Band::Ghz6 if self.number == 2 => 5935,
            Band::Ghz6 => 5950 + 5 * self.number as u16,
        }
    }

    /// Channel by centre frequency.
    #[must_use]
    pub fn from_mhz(mhz: u16) -> Option<Self> {
        match mhz {
            2484 => Some(Self::new(14)),
            2412..=2472 if (mhz - 2407) % 5 == 0 => Some(Self::new(((mhz - 2407) / 5) as u8)),
            5180..=5885 if mhz % 5 == 0 => Some(Self { band: Band::Ghz5, number: ((mhz - 5000) / 5) as u8 }),
            5935 => Some(Self::new6(2)),
            5955..=7115 if (mhz - 5950) % 5 == 0 => Some(Self::new6(((mhz - 5950) / 5) as u8)),
            _ => None,
        }
    }

    /// 5 GHz **or 6 GHz**: OFDM only, no 802.11b rates, no DS element — what
    /// rate sets and PHY modes are chosen by (6 GHz is OFDM like 5 GHz).
    #[must_use]
    pub const fn is_5ghz(self) -> bool {
        matches!(self.band, Band::Ghz5 | Band::Ghz6)
    }

    /// 6 GHz.
    #[must_use]
    pub const fn is_6ghz(self) -> bool {
        matches!(self.band, Band::Ghz6)
    }
}

/// What the card can do by itself.
#[derive(Clone, Debug)]
pub struct Caps {
    pub band_2ghz: bool,
    pub band_5ghz: bool,
    /// The firmware scans ([`Radio::hw_scan`]).
    pub hw_scan: bool,
    /// 802.11n: the body of our HT capabilities element (26 bytes), offered
    /// in probe and association requests when the access point is HT too.
    pub ht_caps: Option<[u8; 26]>,
    /// Highest transmit power the card allows, dBm.
    pub max_power_dbm: i8,
}

/// A received frame.
#[derive(Clone, Copy, Debug)]
pub struct RxInfo {
    /// Bytes of the 802.11 frame in the buffer (no FCS).
    pub len: usize,
    /// Signal, dBm (−30 strong … −90 at the edge).
    pub signal_dbm: i8,
    /// Channel the frame was heard on.
    pub channel: Channel,
    /// The card already removed the protection (hardware keys): the frame
    /// has the protected bit cleared and no CCMP header or MIC.
    pub decrypted: bool,
}

/// How to send a frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct TxOpts {
    /// Group-addressed: no acknowledgement, no retries.
    pub no_ack: bool,
    /// Management or EAPOL: the lowest basic rate, many retries.
    pub robust: bool,
    /// Encrypt with the hardware key of this index (offload); the frame
    /// carries no CCMP header. `None` — the frame is sent as it is (already
    /// protected by us, or plaintext).
    pub hw_key: Option<u8>,
}

/// The access point we are with, as far as the card needs it.
#[derive(Clone, Debug)]
pub struct BssConf {
    pub bssid: [u8; 6],
    pub channel: Channel,
    pub beacon_interval: u16,
    /// Basic rates of the network (500 kbit/s units, without the basic bit).
    pub basic_rates: Vec<u8>,
    /// The association is 802.11n (HT).
    pub ht: bool,
    /// The association uses QoS (WMM).
    pub qos: bool,
}

/// Where the station is with its access point — the driver programs the
/// BSSID filter, the association ID and, for offload firmware, the MAC
/// context and the station entry.
#[derive(Clone, Debug)]
pub enum Join {
    /// Not with any access point.
    Idle,
    /// Before authentication: tune to the channel, accept unicast from this
    /// BSSID.
    Authenticating(BssConf),
    /// Associated with this association ID.
    Associated(BssConf, u16),
    /// Keys are installed: data may flow (iwlwifi: station authorized).
    Authorized(BssConf, u16),
}

/// Cipher of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cipher {
    Ccmp,
    Tkip,
    BipCmac,
}

/// A key for the card.
#[derive(Clone, Copy, Debug)]
pub struct Key<'a> {
    pub cipher: Cipher,
    /// Pairwise (with `peer`) or group.
    pub pairwise: bool,
    pub index: u8,
    pub key: &'a [u8],
    pub peer: [u8; 6],
}

/// Why the card refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioError {
    /// The card does not do that (offload not available) — the station does
    /// it in software.
    Unsupported,
    /// The queue is full; try later.
    Busy,
    /// The card failed; the text goes to the log.
    Failed(&'static str),
}

/// A scan the firmware runs by itself.
#[derive(Clone, Debug)]
pub struct ScanRequest {
    pub channels: Vec<(Channel, bool)>,
    /// SSID to probe for (empty — wildcard only).
    pub ssid: Vec<u8>,
}

/// The driver side of the contract.
pub trait Radio: Send {
    /// Driver name for the log and the device list (`ath9k`, `iwlwifi`,
    /// `hwsim`).
    fn name(&self) -> &'static str;
    /// Product name as Windows shows it in «Диспетчер устройств».
    fn product(&self) -> &'static str;
    /// Our MAC address.
    fn address(&self) -> [u8; 6];
    fn caps(&self) -> Caps;
    /// Tune to a channel. Called during scans, before joining, after a
    /// reset.
    fn set_channel(&mut self, channel: Channel) -> Result<(), RadioError>;
    /// Send an MPDU (without FCS).
    fn transmit(&mut self, frame: &[u8], opts: TxOpts) -> Result<(), RadioError>;
    /// Take one received MPDU into `buf`; `None` — nothing is waiting.
    fn receive(&mut self, buf: &mut [u8]) -> Option<RxInfo>;
    /// Tell the card where we are with the access point.
    fn join(&mut self, _join: &Join) -> Result<(), RadioError> {
        Ok(())
    }
    /// Install a key in the card; `Unsupported` — the station ciphers in
    /// software (and then the card must pass protected frames up as they are).
    fn set_key(&mut self, _key: &Key<'_>) -> Result<(), RadioError> {
        Err(RadioError::Unsupported)
    }
    /// Remove all keys.
    fn clear_keys(&mut self) {}
    /// Start a firmware scan (when [`Caps::hw_scan`]); beacons and probe
    /// responses then come through [`Radio::receive`].
    fn hw_scan(&mut self, _request: &ScanRequest) -> Result<(), RadioError> {
        Err(RadioError::Unsupported)
    }
    /// The firmware scan has finished.
    fn hw_scan_done(&mut self) -> bool {
        true
    }
    /// The card hears 6 GHz (Wi-Fi 6E/7): its channels join the scan. A
    /// method with a default rather than a field of [`Caps`], so drivers
    /// written before 6 GHz stay as they are.
    fn band_6ghz(&self) -> bool {
        false
    }
    /// Periodic work: calibration, noise immunity, watchdogs. Called every
    /// few milliseconds from the Wi-Fi task.
    fn tick(&mut self, _now_ms: u64) {}
    /// Radio on or off («В самолёте», the Wi-Fi switch).
    fn set_power(&mut self, _on: bool) -> Result<(), RadioError> {
        Ok(())
    }
    /// Lines for the log and `wifi status` (registers, counters).
    fn report(&self) -> Vec<alloc::string::String> {
        Vec::new()
    }
}
