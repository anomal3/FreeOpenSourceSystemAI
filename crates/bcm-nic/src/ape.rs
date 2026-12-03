//! The APE — the management processor of the 5761 and 5717+ that runs the
//! DASH / NC-SI firmware next to the host driver. It shares the PHY, the
//! GPIOs and the chip reset with us, so each of them is taken through a
//! lock in BAR2 (`tg3_ape_lock`); and it is told when a driver starts
//! (`tg3_ape_driver_state_change`).

use crate::chip::{self, Chip};
use crate::regs::*;

pub const LOCK_PHY0: u32 = 0;
pub const LOCK_GRC: u32 = 1;
pub const LOCK_PHY1: u32 = 2;
pub const LOCK_PHY2: u32 = 3;
pub const LOCK_MEM: u32 = 4;
pub const LOCK_PHY3: u32 = 5;
pub const LOCK_GPIO: u32 = 7;

/// Request and grant register bases: the 5761 has the old pair.
#[must_use]
pub const fn lock_registers(chip: Chip) -> (usize, usize) {
    if chip.asic() == chip::ASIC_REV_5761 {
        (TG3_APE_LOCK_REQ, TG3_APE_LOCK_GRANT)
    } else {
        (TG3_APE_PER_LOCK_REQ, TG3_APE_PER_LOCK_GRANT)
    }
}

/// The bit this driver requests (and is granted) for `lock` on PCI
/// function `function`; `None` — no such lock here (GPIO on the 5761), the
/// caller goes on without it.
#[must_use]
pub const fn lock_bit(chip: Chip, lock: u32, function: u32) -> Option<u32> {
    match lock {
        LOCK_GPIO if chip.asic() == chip::ASIC_REV_5761 => None,
        LOCK_GPIO | LOCK_GRC | LOCK_MEM => Some(if function == 0 { APE_LOCK_REQ_DRIVER } else { 1 << function }),
        LOCK_PHY0 | LOCK_PHY1 | LOCK_PHY2 | LOCK_PHY3 => Some(APE_LOCK_REQ_DRIVER),
        _ => None,
    }
}

/// The PHY lock of a function (`tg3_phy_probe`).
#[must_use]
pub const fn phy_lock(function: u32) -> u32 {
    match function {
        1 => LOCK_PHY1,
        2 => LOCK_PHY2,
        3 => LOCK_PHY3,
        _ => LOCK_PHY0,
    }
}

/// `tg3_ape_lock_init`: the grant writes that release stale locks of this
/// function, as (lock number, bit).
pub fn stale_locks(function: u32) -> impl Iterator<Item = (u32, u32)> {
    (LOCK_PHY0..=LOCK_GPIO).map(move |lock| {
        let bit = match lock {
            LOCK_PHY0 | LOCK_PHY1 | LOCK_PHY2 | LOCK_PHY3 => APE_LOCK_GRANT_DRIVER,
            _ if function == 0 => APE_LOCK_GRANT_DRIVER,
            _ => 1 << function,
        };
        (lock, bit)
    })
}

/// `APE_HOST_DRIVER_ID_MAGIC(3, 137)`: the APE firmware knows the Linux
/// tg3 protocol; this driver speaks exactly it (version of tg3.c 3.137).
pub const DRIVER_ID: u32 = 0xf000_0000 | (3 << 16) | (137 << 8);

/// The event sent after the driver-start writes.
pub const START_EVENT: u32 = APE_EVENT_STATUS_STATE_START | APE_EVENT_STATUS_DRIVER_EVNT | APE_EVENT_STATUS_STATE_CHNGE;

/// `tg3_set_function_status`: the "driver present" bits of `function` in
/// the shared GPIO message word.
#[must_use]
pub const fn function_status(current: u32, function: u32, status: u32) -> u32 {
    let shift = TG3_APE_GPIO_MSG_SHIFT + 4 * function;
    (current & !(0x3 << shift)) | (status << shift)
}

/// Firmware version `major.minor.revision.build` from `TG3_APE_FW_VERSION`.
#[must_use]
pub const fn firmware_version(word: u32) -> [u8; 4] {
    word.to_be_bytes()
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    fn chip(prodid: u32) -> Chip {
        Chip::detect(0xf000_0000, || prodid)
    }

    #[test]
    fn locks() {
        let c5720 = chip(0x0572_0000);
        let c5761 = chip(0x0576_1100);
        assert_eq!(lock_registers(c5720), (0x8400, 0x8420));
        assert_eq!(lock_registers(c5761), (0x2c, 0x4c));
        assert_eq!(lock_bit(c5720, LOCK_GRC, 0), Some(0x1000));
        assert_eq!(lock_bit(c5720, LOCK_GRC, 2), Some(0x4));
        assert_eq!(lock_bit(c5720, LOCK_PHY2, 2), Some(0x1000));
        assert_eq!(lock_bit(c5761, LOCK_GPIO, 0), None);
        assert_eq!(lock_bit(c5720, LOCK_GPIO, 1), Some(0x2));
        assert_eq!(lock_bit(c5720, 6, 0), None);
        assert_eq!((phy_lock(0), phy_lock(1), phy_lock(2), phy_lock(3)), (0, 2, 3, 5));
    }

    #[test]
    fn stale_lock_release() {
        let f0: Vec<_> = stale_locks(0).collect();
        assert_eq!(f0.len(), 8);
        assert!(f0.iter().all(|&(_, bit)| bit == 0x1000));
        let f3: Vec<_> = stale_locks(3).collect();
        assert_eq!(f3[LOCK_GRC as usize], (LOCK_GRC, 0x8));
        assert_eq!(f3[LOCK_PHY3 as usize], (LOCK_PHY3, 0x1000));
    }

    #[test]
    fn words() {
        assert_eq!(DRIVER_ID, 0xf003_8900);
        assert_eq!(START_EVENT, 0x0001_0510);
        assert_eq!(function_status(0xffff_ffff, 1, 1), 0xffff_fdff | 0x100);
        assert_eq!(function_status(0, 0, 1), 0x10);
        assert_eq!(firmware_version(0x0102_0304), [1, 2, 3, 4]);
    }
}
