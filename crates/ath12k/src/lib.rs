//! Qualcomm Wi-Fi 7 over PCIe — the WCN7850 ("FastConnect 7800", PCI
//! `17cb:1107`, Linux `ath12k`) of Roman's MSI board, and the layers it shares
//! with the Wi-Fi 6 parts of `ath11k` (WCN6855/QCA2066 `17cb:1103`).
//!
//! The card is a computer of its own. The host never touches the radio: it
//! boots the card's firmware and then talks to it through four stacked
//! protocols, each of which lives in a module here as pure logic, tested on
//! the host:
//!
//! * [`mhi`] — Modem Host Interface: the boot loader windows (BHI for the
//!   first 512 KiB of `amss.bin`, BHIe for the whole image through a vector
//!   table), the context arrays and rings in host memory, state and
//!   execution-environment events, channels 20/21 ("IPCR").
//! * [`qrtr`] — the IPC router packets carried by the IPCR channels: HELLO,
//!   NEW_SERVER, DATA, RESUME_TX.
//! * [`qmi`] — QMI messages to the firmware's WLFW service (0x45): host
//!   capabilities, memory for the firmware, board data, M3 image, CE pipe
//!   configuration, mission mode.
//! * [`ce`], [`htc`], [`wmi`] — after QMI the firmware runs; copy engines
//!   carry HTC frames, HTC carries WMI commands (`vdev`, scan, peers, keys)
//!   and events.
//! * [`hal`], [`dp`] — the data path: SRNG rings the firmware and host share
//!   (TCL, WBM, REO, RXDMA), their descriptors and HTT.
//! * [`bdf`] — choosing the board data in `board-2.bin` by bus, IDs,
//!   subsystem and QMI chip/board id, as Linux names it.
//!
//! The kernel driver (`kernel::net::ath12k`) runs these against the card.
//! Sources: Linux `drivers/net/wireless/ath/ath12k/`, `drivers/bus/mhi/`,
//! `net/qrtr/`; numbers are re-typed with the Linux names in comments, no
//! code is copied.

#![no_std]

extern crate alloc;

pub mod bdf;
pub mod ce;
pub mod dp;
pub mod hal;
pub mod htc;
pub mod mhi;
pub mod qmi;
pub mod qrtr;
pub mod wmi;

/// PCI vendor of Qualcomm Technologies (Linux `PCI_VENDOR_ID_QCOM`).
pub const VENDOR_QCOM: u16 = 0x17cb;
/// WCN7850 hw2.0 — FastConnect 7800, Wi-Fi 7 (Linux `WCN7850_DEVICE_ID`).
pub const DEVICE_WCN7850: u16 = 0x1107;

/// Firmware directory under `ath12k/` in linux-firmware.
pub const FIRMWARE_DIR_WCN7850: &str = "ath12k/WCN7850/hw2.0";

/// Little-endian `u32` at `at`, or `None` past the end.
#[must_use]
pub fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Little-endian `u16` at `at`, or `None` past the end.
#[must_use]
pub fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

/// Little-endian `u64` at `at`, or `None` past the end.
#[must_use]
pub fn le64(bytes: &[u8], at: usize) -> Option<u64> {
    let lo = le32(bytes, at)?;
    let hi = le32(bytes, at.checked_add(4)?)?;
    Some(u64::from(lo) | (u64::from(hi) << 32))
}
