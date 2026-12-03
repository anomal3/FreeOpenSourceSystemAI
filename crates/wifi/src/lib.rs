//! Wi-Fi of the PC (03.12): the common layer under every Wi-Fi driver.
//!
//! # Layers
//!
//! * [`radio`] — the contract with a driver ([`radio::Radio`]): raw 802.11
//!   frames on a channel (softmac: ath9k, rtw88, the harness's virtual
//!   radio) plus optional offloads (firmware scan, hardware keys, the
//!   association context of iwlwifi/mt7921).
//! * [`station`] — the station (MLME): scan, open/SAE authentication,
//!   association, keys, the data path, beacon loss. Pure logic, driven by
//!   one kernel task; the same code runs in `cargo test`.
//! * [`supplicant`] — the 4-way and group key handshakes (WPA2-PSK, PSK-SHA256,
//!   SAE/WPA3, old WPA with AES pairwise); usable alone by a fullmac driver.
//! * [`crypto`] — AES, CMAC, Key Wrap, CCMP, TKIP receive, the SHA-256 KDF;
//!   [`sae`] — WPA3's SAE (group 19, hunting and pecking).
//! * [`frame`], [`ie`], [`bss`], [`data`] — frames, elements, the table of
//!   networks heard and Ethernet ↔ 802.11.
//! * [`regdom`] — channels of the world domain 00 and of RU.
//! * [`ap`] and [`air`] — a test access point with ARP/DHCP/ping and the
//!   framing of the virtual air of the harness.
//!
//! The kernel side (`crates/kernel/src/wifi/`) owns the task, the
//! network-stack card and the user interface state; drivers live next to it.

#![no_std]

extern crate alloc;

pub mod air;
pub mod ap;
pub mod bss;
pub mod crypto;
pub mod data;
pub mod frame;
pub mod ie;
pub mod radio;
pub mod regdom;
pub mod sae;
pub mod station;
pub mod supplicant;

#[cfg(test)]
mod tests;
