//! Data path of the WCN7850 (TCL/WBM/REO/RXDMA rings, HTT) — placeholder
//! with the interface the driver uses; the real one replaces it.

use alloc::string::String;
use alloc::vec::Vec;

use super::hw::Bar;

pub enum HttNote {
    Version { major: u8, minor: u8 },
    PeerMap { peer_id: u16, mac: [u8; 6], ast_hash: u16 },
    PeerUnmap { peer_id: u16 },
    Other(u8),
}

pub struct RxFrame {
    pub frame: Vec<u8>,
    pub signal_dbm: i8,
    pub freq_mhz: u32,
}

pub struct Dp;

impl Dp {
    pub fn new(_log: &mut impl FnMut(String)) -> Result<Self, String> {
        Err(String::from("the data path is not written yet"))
    }
    pub fn start(&mut self, _bar: &Bar, _log: &mut impl FnMut(String)) -> Result<(), String> {
        Ok(())
    }
    pub fn after_service_ready(&mut self, _bar: &Bar, _log: &mut impl FnMut(String)) -> Result<(), String> {
        Ok(())
    }
    pub fn htt_setup_messages(&self) -> Vec<Vec<u8>> {
        Vec::new()
    }
    pub fn on_htt(&mut self, payload: &[u8], _log: &mut impl FnMut(String)) -> HttNote {
        HttNote::Other(payload.first().copied().unwrap_or(0))
    }
    pub fn vdev_ready(&mut self, _bar: &Bar, _vdev_id: u32, _mac: [u8; 6], _log: &mut impl FnMut(String)) -> Result<(), String> {
        Ok(())
    }
    pub fn peer_setup(&mut self, _peer_id: u16, _mac: [u8; 6], _log: &mut impl FnMut(String)) -> Result<Vec<(u32, u64, u32)>, String> {
        Ok(Vec::new())
    }
    pub fn peer_gone(&mut self) {}
    pub fn tx(&mut self, _bar: &Bar, _frame: &[u8], _log: &mut impl FnMut(String)) -> Result<(), String> {
        Err(String::from("no data path"))
    }
    pub fn poll(&mut self, _bar: &Bar, _out: &mut Vec<RxFrame>, _log: &mut impl FnMut(String)) {}
    pub fn describe(&self) -> String {
        String::new()
    }
}
