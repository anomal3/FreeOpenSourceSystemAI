//! The card as a `wifi::radio::Radio` for the common Wi-Fi layer.
//!
//! The station (`wifi::station`) runs in the kernel's `wifi` task and calls
//! these methods under its lock; they must not block. The card itself is
//! driven by the `ath12k` task, so every call becomes a request in a queue
//! the driver task works through in order (a join before the authentication
//! frame that follows it), and received frames wait in another queue.
//!
//! WCN7850 is an "offload" card in the contract's words: the firmware scans
//! by itself (`hw_scan`), ciphers with keys installed over WMI (`set_key`),
//! and wants the access point and the association told to it (`join`:
//! vdev start, peer, peer assoc, vdev up, authorize).

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use wifi::radio::{Caps, Channel, Join, Key, Radio, RadioError, RxInfo, ScanRequest, TxOpts};

use crate::sync::SpinLock;

/// A request from the station to the driver task.
pub enum Request {
    Tx(Vec<u8>, TxOpts),
    Join(Join),
    Key { cipher: wifi::radio::Cipher, pairwise: bool, index: u8, key: Vec<u8>, peer: [u8; 6] },
    ClearKeys,
    Scan(ScanRequest),
    Power(bool),
}

/// What the two tasks share.
pub struct Shared {
    pub requests: VecDeque<Request>,
    pub frames: VecDeque<(Vec<u8>, RxInfo)>,
    pub scanning: bool,
    pub address: [u8; 6],
    pub caps: Caps,
    pub report: Vec<String>,
    pub dropped: u64,
}

pub static SHARED: SpinLock<Option<Shared>> = SpinLock::new(None);

/// Queued requests at most (a full queue is `Busy` for frames).
const REQUESTS_MAX: usize = 256;
/// Received frames waiting for the station at most.
const FRAMES_MAX: usize = 512;

/// Hand a received 802.11 frame to the station.
pub fn deliver(frame: Vec<u8>, info: RxInfo) {
    let mut shared = SHARED.lock();
    let Some(shared) = shared.as_mut() else { return };
    if shared.frames.len() >= FRAMES_MAX {
        shared.dropped += 1;
        shared.frames.pop_front();
    }
    shared.frames.push_back((frame, info));
}

/// Next request for the driver task.
pub fn next_request() -> Option<Request> {
    SHARED.lock().as_mut()?.requests.pop_front()
}

/// The firmware scan ended.
pub fn scan_finished() {
    if let Some(shared) = SHARED.lock().as_mut() {
        shared.scanning = false;
    }
}

/// Lines for `wifi status` / the log.
pub fn set_report(lines: Vec<String>) {
    if let Some(shared) = SHARED.lock().as_mut() {
        shared.report = lines;
    }
}

/// The handle the common layer owns.
pub struct Ath12kRadio;

impl Ath12kRadio {
    fn push(request: Request) -> Result<(), RadioError> {
        let mut shared = SHARED.lock();
        let shared = shared.as_mut().ok_or(RadioError::Failed("ath12k is not running"))?;
        if shared.requests.len() >= REQUESTS_MAX {
            return Err(RadioError::Busy);
        }
        shared.requests.push_back(request);
        Ok(())
    }
}

impl Radio for Ath12kRadio {
    fn name(&self) -> &'static str {
        "ath12k"
    }

    fn product(&self) -> &'static str {
        "Qualcomm FastConnect 7800 Wi-Fi 7 High Band Simultaneous (HBS) Network Adapter"
    }

    fn address(&self) -> [u8; 6] {
        SHARED.lock().as_ref().map_or([0; 6], |s| s.address)
    }

    fn caps(&self) -> Caps {
        SHARED.lock().as_ref().map_or(
            Caps { band_2ghz: true, band_5ghz: true, hw_scan: true, ht_caps: None, max_power_dbm: 20 },
            |s| s.caps.clone(),
        )
    }

    fn set_channel(&mut self, _channel: Channel) -> Result<(), RadioError> {
        // The firmware scans and tunes by itself; the channel of a join comes
        // with `join` (vdev start).
        Ok(())
    }

    fn transmit(&mut self, frame: &[u8], opts: TxOpts) -> Result<(), RadioError> {
        Self::push(Request::Tx(frame.to_vec(), opts))
    }

    fn receive(&mut self, buf: &mut [u8]) -> Option<RxInfo> {
        let (frame, mut info) = SHARED.lock().as_mut()?.frames.pop_front()?;
        let len = frame.len().min(buf.len());
        buf[..len].copy_from_slice(&frame[..len]);
        info.len = len;
        Some(info)
    }

    fn join(&mut self, join: &Join) -> Result<(), RadioError> {
        Self::push(Request::Join(join.clone()))
    }

    fn set_key(&mut self, key: &Key<'_>) -> Result<(), RadioError> {
        Self::push(Request::Key {
            cipher: key.cipher,
            pairwise: key.pairwise,
            index: key.index,
            key: key.key.to_vec(),
            peer: key.peer,
        })
    }

    fn clear_keys(&mut self) {
        let _ = Self::push(Request::ClearKeys);
    }

    fn hw_scan(&mut self, request: &ScanRequest) -> Result<(), RadioError> {
        {
            let mut shared = SHARED.lock();
            let shared = shared.as_mut().ok_or(RadioError::Failed("ath12k is not running"))?;
            shared.scanning = true;
        }
        Self::push(Request::Scan(request.clone()))
    }

    fn hw_scan_done(&mut self) -> bool {
        SHARED.lock().as_ref().is_none_or(|s| !s.scanning)
    }

    fn set_power(&mut self, on: bool) -> Result<(), RadioError> {
        Self::push(Request::Power(on))
    }

    fn report(&self) -> Vec<String> {
        SHARED.lock().as_ref().map_or_else(Vec::new, |s| s.report.clone())
    }
}

/// Channel of a frequency, if the common layer has it (2.4/5 GHz).
#[must_use]
pub fn channel_of(mhz: u32) -> Option<Channel> {
    Channel::from_mhz(u16::try_from(mhz).ok()?)
}
