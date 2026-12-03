//! Link-dependent values of the I225/I226: speed from `STATUS` (2.5G is an
//! extra bit next to "1000"), the LTR thresholds (`igc_set_ltr_i225`), the
//! flow-control water marks (`igc_reset`), and the guard against the link
//! drop-outs of the early I225 steppings.

use super::regs;
use crate::link::LinkState;

/// `igc_get_speed_and_duplex_copper`: `SPEED_1000` set means 1000 or, with
/// `SPEED_2500`, 2500; else `SPEED_100`, else 10.
#[must_use]
pub const fn link_state(status: u32) -> LinkState {
    let mbps = if status & regs::STATUS_SPEED_1000 != 0 {
        if status & regs::STATUS_SPEED_2500 != 0 { 2500 } else { 1000 }
    } else if status & regs::STATUS_SPEED_100 != 0 {
        100
    } else {
        10
    };
    LinkState { up: status & regs::STATUS_LU != 0, mbps, full_duplex: status & regs::STATUS_FD != 0 }
}

/// One LTR threshold word: value in units of 1024 ns while it fits in ten
/// bits, else of 32768 ns, minus one; snoop requirement set.
const fn ltr_word(ns: u64) -> u32 {
    let (scale, unit) = if ns / 1024 < 1024 { (regs::LTR_SCALE_1024, 1024) } else { (regs::LTR_SCALE_32768, 32768) };
    let value = (ns / unit).saturating_sub(1) as u32 & regs::LTRV_VALUE_MASK;
    regs::LTRV_LSNP_REQ | value | (scale << regs::LTRV_SCALE_SHIFT)
}

/// `LTRMINV`/`LTRMAXV` for the link (`igc_set_ltr_i225` with EEE off, so
/// `tw_system` is 0 and both are the time the receive packet buffer takes
/// to fill at this speed). `None` — no link: Linux writes nothing then.
#[must_use]
pub const fn ltr(link: LinkState, rxpbs: u32) -> Option<(u32, u32)> {
    if !link.up || link.mbps == 0 {
        return None;
    }
    let bits = (rxpbs & regs::RXPBS_SIZE_MASK) as u64 * 1024 * 8;
    let ns = 1000 * bits / link.mbps as u64;
    let word = ltr_word(ns);
    Some((word, word))
}

/// `FCRTL`/`FCRTH` (`igc_reset` → `igc_set_fc_watermarks`): high water mark
/// leaves one transmitted jumbo and one received frame of room in the 34 KiB
/// receive buffer, 16-byte granular; low is 16 below; XON sent.
#[must_use]
pub const fn fc_watermarks(max_frame: u32) -> (u32, u32) {
    let high = ((regs::PBA_KIB << 10) - (max_frame + regs::MAX_JUMBO_FRAME)) & 0xFFFF_FFF0;
    ((high - 16) | regs::FCRTL_XONE, high)
}

/// The early I225 steppings: PCI revision 1 and 2 (B1/B2, the I225-V of
/// 2020–2021 boards — Z490/Z590/B550/X570S). Intel's errata and the field
/// reports: the 2.5G link drops for a few seconds every so often against
/// many switches, worse with EEE; Intel's answer was the B3 stepping
/// (revision 3). The I226 (revision 4+) is not affected. Linux has no
/// stepping check: it keeps EEE off on every igc part since 6.x, which is
/// what the driver does too, and adds the fall-back below.
#[must_use]
pub const fn early_i225(i226: bool, revision: u8) -> bool {
    !i226 && revision < 3
}

/// Counts drops of a 2.5G link on an early I225; after `LIMIT` drops within
/// `WINDOW_MS` it says "stop advertising 2.5G" — once.
#[derive(Clone, Copy, Debug, Default)]
pub struct FlapGuard {
    drops: [u64; FlapGuard::LIMIT],
    seen: usize,
    fired: bool,
}

impl FlapGuard {
    pub const LIMIT: usize = 3;
    pub const WINDOW_MS: u64 = 60_000;

    /// A 2.5G link went down at `now_ms`; `true` — fall back to 1000M now.
    pub fn dropped(&mut self, now_ms: u64) -> bool {
        if self.fired {
            return false;
        }
        self.drops[self.seen % Self::LIMIT] = now_ms;
        self.seen += 1;
        if self.seen < Self::LIMIT {
            return false;
        }
        // The oldest of the last LIMIT drops is the slot written next.
        let oldest = self.drops[self.seen % Self::LIMIT];
        if now_ms.saturating_sub(oldest) <= Self::WINDOW_MS {
            self.fired = true;
        }
        self.fired
    }

    #[must_use]
    pub const fn fired(&self) -> bool {
        self.fired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_from_status() {
        let s = |v| link_state(v);
        assert_eq!(s(0x0040_0083), LinkState { up: true, mbps: 2500, full_duplex: true });
        assert_eq!(s(0x0000_0083).mbps, 1000);
        assert_eq!(s(0x0000_0043).mbps, 100);
        assert_eq!(s(0x0000_0002), LinkState { up: true, mbps: 10, full_duplex: false });
        // 2.5G bit alone (without "1000") is not 2.5G.
        assert_eq!(s(0x0040_0003).mbps, 10);
        assert!(!s(0x0040_0081).up);
    }

    #[test]
    fn ltr_like_linux() {
        let up = |mbps| LinkState { up: true, mbps, full_duplex: true };
        // RXPBS default 0xA2: 34 KiB = 278528 bits.
        // 2500: 111411 ns / 1024 = 108 - 1 = 107, scale 1024 (2).
        assert_eq!(ltr(up(2500), regs::RXPBS_DEFAULT), Some((0x8000 | 107 | (2 << 10), 0x8000 | 107 | (2 << 10))));
        // 1000: 278528 ns -> 271, scale 1024.
        assert_eq!(ltr(up(1000), regs::RXPBS_DEFAULT).map(|p| p.0), Some(0x8000 | 271 | (2 << 10)));
        // 100: 2785280 ns: /1024 >= 1024 -> scale 32768: 85 - 1 = 84.
        assert_eq!(ltr(up(100), regs::RXPBS_DEFAULT).map(|p| p.0), Some(0x8000 | 84 | (3 << 10)));
        assert_eq!(ltr(up(10), regs::RXPBS_DEFAULT).map(|p| p.0), Some(0x8000 | 849 | (3 << 10)));
        assert_eq!(ltr(LinkState { up: false, mbps: 10, full_duplex: false }, regs::RXPBS_DEFAULT), None);
    }

    #[test]
    fn flow_control_water_marks() {
        // max frame 1522: (34 << 10) - (1522 + 9728) = 23566 -> 23552.
        assert_eq!(fc_watermarks(1522), (23536 | 0x8000_0000, 23552));
    }

    #[test]
    fn early_steppings() {
        assert!(early_i225(false, 1) && early_i225(false, 2));
        assert!(!early_i225(false, 3));
        assert!(!early_i225(true, 1));
    }

    #[test]
    fn flap_guard_fires_once_on_three_drops_in_a_minute() {
        let mut g = FlapGuard::default();
        assert!(!g.dropped(1_000));
        assert!(!g.dropped(70_000));
        // 1000, 70000, 140000: the window of the last three is 139 s.
        assert!(!g.dropped(140_000));
        assert!(!g.dropped(150_000));
        // 140000, 150000, 160000: 20 s.
        assert!(g.dropped(160_000));
        assert!(g.fired());
        assert!(!g.dropped(161_000));
    }
}
