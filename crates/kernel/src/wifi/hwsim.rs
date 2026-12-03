//! The virtual Wi-Fi radio of the harness (03.12), like Linux
//! `mac80211_hwsim`: QEMU has no Wi-Fi card, so a dedicated network card
//! with the MAC prefix `02:57:41` carries 802.11 frames to the harness,
//! where a test access point (`wifi::ap`) answers. Everything above the
//! radio — station, keys, CCMP, the network-stack card — is the real code
//! a hardware driver uses.

use alloc::boxed::Box;

use wifi::air::{self, Reassembly};
use wifi::radio::{Caps, Channel, Radio, RadioError, RxInfo, TxOpts};

use crate::net::card::{Card, CardError, FRAME_MAX};

/// Is this wired card the virtual air (by its MAC).
#[must_use]
pub fn is_air(card: &dyn Card) -> bool {
    air::is_air_nic(&card.mac())
}

/// A radio over the air card.
pub struct Hwsim {
    card: Box<dyn Card>,
    mac: [u8; 6],
    channel: Channel,
    reassembly: Reassembly,
    next_id: u8,
    tx: u64,
    rx: u64,
}

impl Hwsim {
    #[must_use]
    pub fn new(card: Box<dyn Card>) -> Self {
        let mac = card.mac();
        Self { card, mac, channel: Channel::new(1), reassembly: Reassembly::default(), next_id: 0, tx: 0, rx: 0 }
    }
}

impl Radio for Hwsim {
    fn name(&self) -> &'static str {
        "hwsim"
    }

    fn product(&self) -> &'static str {
        "FossAi Virtual Wi-Fi Adapter"
    }

    fn address(&self) -> [u8; 6] {
        self.mac
    }

    fn caps(&self) -> Caps {
        Caps { band_2ghz: true, band_5ghz: true, hw_scan: false, ht_caps: Some(wifi::ie::default_ht_caps(1)), max_power_dbm: 20 }
    }

    fn set_channel(&mut self, channel: Channel) -> Result<(), RadioError> {
        self.channel = channel;
        Ok(())
    }

    fn transmit(&mut self, frame: &[u8], _opts: TxOpts) -> Result<(), RadioError> {
        self.next_id = self.next_id.wrapping_add(1);
        for part in air::encapsulate(&self.mac, self.channel.number, 0, self.next_id, frame) {
            match self.card.send(&part) {
                Ok(()) => {}
                Err(CardError::Busy) => return Err(RadioError::Busy),
                Err(_) => return Err(RadioError::Failed("the air card refused the frame")),
            }
        }
        self.tx += 1;
        Ok(())
    }

    fn receive(&mut self, buf: &mut [u8]) -> Option<RxInfo> {
        let mut eth = [0u8; FRAME_MAX];
        loop {
            let len = self.card.receive(&mut eth)?;
            let Some((channel, signal, frame)) = self.reassembly.push(&eth[..len]) else { continue };
            // The radio hears only the channel it is tuned to.
            if channel != self.channel.number || frame.len() > buf.len() {
                continue;
            }
            buf[..frame.len()].copy_from_slice(&frame);
            self.rx += 1;
            return Some(RxInfo { len: frame.len(), signal_dbm: signal, channel: self.channel, decrypted: false });
        }
    }

    fn report(&self) -> alloc::vec::Vec<alloc::string::String> {
        alloc::vec![alloc::format!("hwsim    air card {}, frames out {} in {}", self.card.name(), self.tx, self.rx)]
    }
}
