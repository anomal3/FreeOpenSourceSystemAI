//! MAC version and revision (`AR_SREV`, Linux `ath9k_hw_read_revisions` and
//! the `AR_SREV_*` predicates of `reg.h`).

use crate::ids::Family;
use crate::regs::{AR_SREV_ID, AR_SREV_REVISION, AR_SREV_REVISION2, AR_SREV_TYPE2_HOST_MODE, AR_SREV_TYPE2_S, AR_SREV_VERSION, AR_SREV_VERSION2};

pub const VERSION_5416_PCIE: u32 = 0x0c;
pub const VERSION_5416_PCI: u32 = 0x0d;
pub const VERSION_9100: u32 = 0x14;
pub const VERSION_9160: u32 = 0x40;
pub const VERSION_9280: u32 = 0x80;
pub const VERSION_9285: u32 = 0xc0;
pub const VERSION_9271: u32 = 0x140;
pub const VERSION_9287: u32 = 0x180;
pub const VERSION_9300: u32 = 0x1c0;
pub const VERSION_9330: u32 = 0x200;
pub const VERSION_9485: u32 = 0x240;
pub const VERSION_9340: u32 = 0x300;
pub const VERSION_9462: u32 = 0x280;
pub const VERSION_9550: u32 = 0x400;
pub const VERSION_9565: u32 = 0x2c0;
pub const VERSION_9531: u32 = 0x500;
pub const VERSION_9561: u32 = 0x600;
pub const REVISION_9287_13: u32 = 3;

/// What `AR_SREV` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Srev {
    pub raw: u32,
    /// `macVersion` (`AR_SREV_VERSION_*`).
    pub version: u32,
    /// `macRev`.
    pub revision: u32,
    pub pcie: bool,
}

impl Srev {
    /// Decode the register; `None` for all ones (the card does not answer).
    #[must_use]
    pub fn decode(srev: u32) -> Option<Self> {
        if srev == u32::MAX {
            return None;
        }
        let id = srev & AR_SREV_ID;
        if id == 0xff {
            // Note the shift: Linux takes VERSION2 and shifts it by TYPE2_S
            // (12), not by its own 18 — the version numbers above are in
            // those units (AR9285 = 3 << 6 = 0xc0).
            let version = (srev & AR_SREV_VERSION2) >> AR_SREV_TYPE2_S;
            let revision = AR_SREV_REVISION2.ms(srev);
            let pcie = if version == VERSION_9462 || version == VERSION_9565 {
                true
            } else {
                srev & AR_SREV_TYPE2_HOST_MODE == 0
            };
            Some(Self { raw: srev, version, revision, pcie })
        } else {
            let version = AR_SREV_VERSION.ms(id);
            let revision = id & AR_SREV_REVISION;
            Some(Self { raw: srev, version, revision, pcie: version == VERSION_5416_PCIE })
        }
    }

    /// Generation of this MAC.
    #[must_use]
    pub const fn family(&self) -> Option<Family> {
        match self.version {
            VERSION_5416_PCI | VERSION_5416_PCIE | VERSION_9100 => Some(Family::Ar5008),
            VERSION_9160 => Some(Family::Ar9001),
            VERSION_9280 | VERSION_9285 | VERSION_9287 | VERSION_9271 => Some(Family::Ar9002),
            VERSION_9300 | VERSION_9330 | VERSION_9485 | VERSION_9340 | VERSION_9462 | VERSION_9550 | VERSION_9565
            | VERSION_9531 | VERSION_9561 => Some(Family::Ar9003),
            _ => None,
        }
    }

    /// Chip name by MAC version (Linux `ath9k_hw_mac_bb_name`).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self.version {
            VERSION_5416_PCI => "AR5416",
            VERSION_5416_PCIE => "AR5418",
            VERSION_9100 => "AR9100",
            VERSION_9160 => "AR9160",
            VERSION_9280 => "AR9280",
            VERSION_9285 => "AR9285",
            VERSION_9287 => "AR9287",
            VERSION_9271 => "AR9271",
            VERSION_9300 => "AR9300",
            VERSION_9330 => "AR9330",
            VERSION_9340 => "AR9340",
            VERSION_9462 => "AR9462",
            VERSION_9485 => "AR9485",
            VERSION_9550 => "QCA9550",
            VERSION_9565 => "AR9565",
            VERSION_9531 => "QCA9531",
            VERSION_9561 => "QCA9561",
            _ => "unknown",
        }
    }

    pub const fn is_9280(&self) -> bool {
        self.version == VERSION_9280
    }
    /// `AR_SREV_9280_20_OR_LATER` (Linux dropped 9280 1.0: the version alone).
    pub const fn is_9280_20_or_later(&self) -> bool {
        self.version >= VERSION_9280
    }
    pub const fn is_9285(&self) -> bool {
        self.version == VERSION_9285
    }
    /// `AR_SREV_9285_12_OR_LATER` — true for AR9287 too.
    pub const fn is_9285_12_or_later(&self) -> bool {
        self.version >= VERSION_9285
    }
    pub const fn is_9287(&self) -> bool {
        self.version == VERSION_9287
    }
    /// `AR_SREV_9287_11_OR_LATER`.
    pub const fn is_9287_11_or_later(&self) -> bool {
        self.version >= VERSION_9287
    }
    /// `AR_SREV_9287_13_OR_LATER`.
    pub const fn is_9287_13_or_later(&self) -> bool {
        self.version > VERSION_9287 || (self.version == VERSION_9287 && self.revision >= REVISION_9287_13)
    }
    pub const fn is_9271(&self) -> bool {
        self.version == VERSION_9271
    }
    /// `AR_SREV_9300_20_OR_LATER`.
    pub const fn is_9300_20_or_later(&self) -> bool {
        self.version >= VERSION_9300
    }
}
