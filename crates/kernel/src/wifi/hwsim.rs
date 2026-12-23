//! The virtual Wi-Fi radio of the harness (03.12), like Linux
//! `mac80211_hwsim`: QEMU has no Wi-Fi card, so a dedicated network card
//! with the MAC prefix `02:57:41` carries 802.11 frames to the harness,
//! where a test access point (`wifi::ap`) answers. Everything above the
//! radio — station, keys, CCMP, the network-stack card — is the real code
//! a hardware driver uses.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicBool, Ordering};

use wifi::air::{self, Reassembly};
use wifi::radio::{Caps, Channel, Radio, RadioError, RxInfo, TxOpts};

use crate::net::card::{Card, CardError, FRAME_MAX};

/// Is this wired card the virtual air (by its MAC).
#[must_use]
pub fn is_air(card: &dyn Card) -> bool {
    air::is_air_nic(&card.mac())
}

/// `wifi air slow` (23.12): frames leave at the pace of a real 802.11n card
/// without aggregation, through a ring of its size. The plain air takes any
/// number of frames at once, so a full card - the usual state of a real one
/// under a download - never happened on the bench.
static SLOW: AtomicBool = AtomicBool::new(false);
/// Frames the slow card holds, as the data queue of iwlwifi.
const SLOW_RING: usize = 63;
/// Contention, preamble and acknowledgement of one frame, half of the air
/// being the access point's.
const SLOW_FRAME_NS: u64 = 600_000;
/// One byte at 65 Mbit/s.
const SLOW_BYTE_NS: u64 = 123;

pub fn set_slow(on: bool) {
    SLOW.store(on, Ordering::Release);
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
    /// When the frames in the slow card's ring are out (ns).
    leaving: VecDeque<u64>,
    refused: u64,
}

impl Hwsim {
    #[must_use]
    pub fn new(card: Box<dyn Card>) -> Self {
        let mac = card.mac();
        Self { card, mac, channel: Channel::new(1), reassembly: Reassembly::default(), next_id: 0, tx: 0, rx: 0, leaving: VecDeque::new(), refused: 0 }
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
        if SLOW.load(Ordering::Acquire) {
            let now = crate::time::uptime_ns();
            while self.leaving.front().is_some_and(|at| *at <= now) {
                self.leaving.pop_front();
            }
            if self.leaving.len() >= SLOW_RING {
                self.refused += 1;
                return Err(RadioError::Busy);
            }
            let start = self.leaving.back().copied().unwrap_or(now);
            self.leaving.push_back(start + SLOW_FRAME_NS + frame.len() as u64 * SLOW_BYTE_NS);
        }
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
        alloc::vec![alloc::format!("hwsim    air card {}, frames out {} in {}, card full {} time(s)", self.card.name(), self.tx, self.rx, self.refused)]
    }
}
