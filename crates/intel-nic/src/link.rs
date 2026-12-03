//! Link state, latency tolerance reporting, inter-packet gap and the
//! interrupt routing words — values that depend on the link or the MAC type.

use crate::ids::Mac;
use crate::regs;

/// What `STATUS` says about the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkState {
    pub up: bool,
    pub mbps: u32,
    pub full_duplex: bool,
}

#[must_use]
pub const fn link_state(status: u32) -> LinkState {
    let mbps = match (status >> regs::STATUS_SPEED_SHIFT) & 3 {
        0 => 10,
        1 => 100,
        _ => 1000,
    };
    LinkState { up: status & regs::STATUS_LU != 0, mbps, full_duplex: status & regs::STATUS_FD != 0 }
}

/// `TIPG.IPGT` for the link (`e1000_check_for_copper_link_ich8lan`, 82579+):
/// 10 half — `0xFF` (fewer collisions with aggressive partners), SPT+ at
/// 10/100 full — `0x0C`, otherwise the default 8. `None` — older MACs keep
/// the reset value.
#[must_use]
pub const fn ipgt(mac: Mac, link: LinkState) -> Option<u32> {
    if !mac.at_least(Mac::Pch2) || !link.up {
        return None;
    }
    Some(if !link.full_duplex && link.mbps == 10 {
        0xFF
    } else if mac.at_least(Mac::Spt) && link.full_duplex && link.mbps != 1000 {
        0x0C
    } else {
        0x08
    })
}

/// Encoded LTR latency: `scale << 10 | value`, `value × 2^(5·scale)` ns.
#[must_use]
pub const fn ltr_ns(encoded: u16) -> u64 {
    let value = (encoded as u64) & regs::LTRV_VALUE_MASK as u64;
    let scale = ((encoded as u32 & regs::LTRV_SCALE_MASK) >> regs::LTRV_SCALE_SHIFT) as u64;
    value << (5 * scale)
}

/// The `LTRV` word for the link (`e1000_platform_pm_pch_lpt`, LPT+).
///
/// With link: how long the receive buffer lasts at this speed — half the
/// receive packet buffer (`PBA` low half, KiB) less one frame, at
/// `16000 / Mbps` ns per byte… as Linux computes it — encoded and capped by
/// what the platform tolerates (PCI config `0xA8`/`0xAA`); requirement bits
/// for snoop and no-snoop. Without link: no requirement, just "send".
/// `None` — the numbers do not encode (Linux refuses the same way).
#[must_use]
pub fn ltrv(link: LinkState, pba: u32, max_frame: u32, max_snoop: u16, max_nosnoop: u16) -> Option<u32> {
    let up = u32::from(link.up);
    let mut reg = (up << (regs::LTRV_REQ_SHIFT + regs::LTRV_NOSNOOP_SHIFT)) | (up << regs::LTRV_REQ_SHIFT) | regs::LTRV_SEND;
    let mut lat_enc: u32 = 0;
    if link.up {
        let rxa = u64::from(pba & 0xFFFF) * 512;
        let mut value = if rxa > u64::from(max_frame) {
            (rxa - u64::from(max_frame)) * u64::from(16_000 / link.mbps.max(1))
        } else {
            0
        };
        let mut scale = 0u32;
        while value > u64::from(regs::LTRV_VALUE_MASK) {
            scale += 1;
            value = value.div_ceil(1 << 5);
        }
        if scale > regs::LTRV_SCALE_MAX {
            return None;
        }
        lat_enc = (scale << regs::LTRV_SCALE_SHIFT) | value as u32;
        let max = max_snoop.max(max_nosnoop);
        if ltr_ns(lat_enc as u16) > ltr_ns(max) {
            lat_enc = u32::from(max);
        }
    }
    reg |= lat_enc | (lat_enc << regs::LTRV_NOSNOOP_SHIFT);
    Some(reg)
}

/// igb MSI-X, one vector for everything: receive and transmit queue 0 in
/// `IVAR0` (82576+: byte 0 receive, byte 1 transmit), other causes in
/// `IVAR_MISC` byte 1.
#[must_use]
pub const fn igb_ivar0(vector: u32) -> u32 {
    (vector | regs::IVAR_VALID) | ((vector | regs::IVAR_VALID) << 8)
}

#[must_use]
pub const fn igb_ivar_misc(vector: u32) -> u32 {
    (vector | regs::IVAR_VALID) << 8
}

/// 82575: `MSIXBM0` — the causes vector 0 takes.
pub const MSIXBM0_ALL: u32 = regs::EICR_RX_QUEUE0 | regs::EICR_TX_QUEUE0 | regs::EICR_OTHER;

/// 82574 MSI-X: receive queue 0, transmit queue 0 and other causes on vector
/// 0 (`INT_ALLOC` fields of 4 bits, bit 3 valid).
pub const IVAR_82574_ONE_VECTOR: u32 = 0x8 | (0x8 << 8) | (0x8 << 16);

/// `SRRCTL` of igb queue 0: 2 KiB packet buffer, 256-byte header buffer
/// (unused with one buffer), advanced one-buffer descriptors, drop when the
/// ring is full (the stack is one queue; holding the whole port for it
/// helps nobody).
pub const SRRCTL_ONEBUF_2K: u32 = (2048 >> regs::SRRCTL_BSIZEPKT_SHIFT)
    | (256 << regs::SRRCTL_BSIZEHDR_SHIFT)
    | regs::SRRCTL_DESCTYPE_ADV_ONEBUF
    | regs::SRRCTL_DROP_EN;

/// igb `RXDCTL`/`TXDCTL` thresholds: prefetch, host, write-back. Write-back
/// 1 — the card writes each descriptor back at once (the driver looks at
/// `DD`, it does not wait for batches).
#[must_use]
pub const fn igb_xdctl(pthresh: u32, hthresh: u32, wthresh: u32) -> u32 {
    (pthresh & 0x1F) | ((hthresh & 0x1F) << 8) | ((wthresh & 0x1F) << 16) | regs::XDCTL_QUEUE_ENABLE
}

/// `EITR` interval in microseconds (bits 14:2).
#[must_use]
pub const fn eitr_us(us: u32) -> u32 {
    (us << 2) & 0x7FFC
}

/// e1000e `ITR`: interval in 256 ns units for `per_second` interrupts.
#[must_use]
pub const fn itr_for(per_second: u32) -> u32 {
    1_000_000_000 / (per_second * 256)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP_1G: LinkState = LinkState { up: true, mbps: 1000, full_duplex: true };

    #[test]
    fn status_decode() {
        assert_eq!(link_state(0x0008_0783), LinkState { up: true, mbps: 1000, full_duplex: true });
        assert_eq!(link_state(0x0000_0043), LinkState { up: true, mbps: 100, full_duplex: true });
        assert_eq!(link_state(0x0000_0002), LinkState { up: true, mbps: 10, full_duplex: false });
        assert!(!link_state(0x0000_0080).up);
    }

    #[test]
    fn inter_packet_gap() {
        let at = |mbps, full_duplex| LinkState { up: true, mbps, full_duplex };
        assert_eq!(ipgt(Mac::Cnp, at(10, false)), Some(0xFF));
        assert_eq!(ipgt(Mac::Cnp, at(100, true)), Some(0x0C));
        assert_eq!(ipgt(Mac::Cnp, at(1000, true)), Some(0x08));
        assert_eq!(ipgt(Mac::Lpt, at(100, true)), Some(0x08));
        assert_eq!(ipgt(Mac::M82574, at(10, false)), None);
        assert_eq!(ipgt(Mac::I211, at(10, false)), None);
    }

    #[test]
    fn ltr_without_link_asks_for_nothing() {
        let down = LinkState { up: false, mbps: 10, full_duplex: false };
        assert_eq!(ltrv(down, 26, 1518, 0x1003, 0x1003), Some(0x4000_0000));
    }

    #[test]
    fn ltr_with_link() {
        // PBA rx 26 KiB: 26*512 - 1518 = 11794 bytes, × 16 ns at 1G =
        // 188704 ns -> scale 2 (1024 ns units), ceil(ceil(188704/32)/32) = 185.
        let lat = (2 << 10) | 185;
        let reg = ltrv(UP_1G, 26, 1518, 0x1003, 0x0000).unwrap();
        // The platform allows 3 × 2^20 ns, ours is below: ours is sent.
        assert_eq!(reg, 0x4000_0000 | (1 << 31) | (1 << 15) | lat | (lat << 16));
        assert_eq!(ltr_ns(lat as u16), 185 * 1024);
        // A platform that allows only 100 µs (scale 2, value 98) caps us.
        let cap = (2 << 10) | 98;
        let reg = ltrv(UP_1G, 26, 1518, cap, 0).unwrap();
        assert_eq!(reg & 0xFFFF & !(1 << 15), cap as u32);
        assert_eq!((reg >> 16) & 0x3FFF, cap as u32);
        // At 100M the buffer lasts ten times longer: scale 3.
        let reg = ltrv(LinkState { mbps: 100, ..UP_1G }, 26, 1518, 0x1C03, 0x1C03).unwrap();
        assert_eq!((reg >> 10) & 7, 3);
        // No receive buffer to speak of: zero latency.
        let reg = ltrv(UP_1G, 2, 1518, 0x1003, 0x1003).unwrap();
        assert_eq!(reg & 0x3FF, 0);
    }

    #[test]
    fn interrupt_words() {
        assert_eq!(igb_ivar0(0), 0x8080);
        assert_eq!(igb_ivar_misc(0), 0x8000);
        assert_eq!(igb_ivar0(2), 0x8282);
        assert_eq!(MSIXBM0_ALL, 0x8000_0101);
        assert_eq!(IVAR_82574_ONE_VECTOR, 0x0008_0808);
        assert_eq!(SRRCTL_ONEBUF_2K, 0x8200_0402);
        assert_eq!(igb_xdctl(8, 8, 1), 0x0201_0808);
        assert_eq!(eitr_us(50), 200);
        assert_eq!(itr_for(20_000), 195);
    }
}
