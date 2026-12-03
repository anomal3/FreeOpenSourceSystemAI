//! MAC register bits set after reset — the "initialize hardware bits"
//! tables of the datasheets as Linux applies them
//! (`e1000_initialize_hw_bits_82571`, `e1000_initialize_hw_bits_ich8lan`,
//! the tail of `e1000_init_hw_ich8lan`/`_82571`, the SPT errata of
//! `e1000_configure_tx`). Most are "chicken bits" without a public meaning;
//! they are kept as numbers with the Linux comment.

use crate::ids::Mac;
use crate::phy::Op;
use crate::regs::*;

const fn set(reg: usize, set: u32) -> Op {
    Op::Mac { reg, clear: 0, set }
}

const fn modify(reg: usize, clear: u32, set: u32) -> Op {
    Op::Mac { reg, clear, set }
}

const B22: u32 = 1 << 22;
const TXDCTL_WB_PREFETCH: u32 = TXDCTL_GRAN | (1 << 16) | 0x1F;
const RFCTL_IPV6_EXT_OFF: u32 = RFCTL_IPV6_EX_DIS | RFCTL_NEW_IPV6_EXT_DIS;

/// 82571/82572: transmit descriptor control bit 22, arbitration counts,
/// packet buffer ECC (82571), DMA dynamic clock gating off (errata), IPv6
/// extension header parsing off (malformed headers hang receive).
const BITS_82571: &[Op] = &[
    set(TXDCTL0, B22),
    set(TXDCTL1, B22),
    modify(TARC0, 0xF << 27, (1 << 23) | (1 << 24) | (1 << 25) | (1 << 26)),
    // TCTL.MULR is clear after reset: bit 28 set.
    modify(TARC1, (1 << 29) | (1 << 30), B22 | (1 << 24) | (1 << 25) | (1 << 26) | (1 << 28)),
    set(PBA_ECC, PBA_ECC_CORR_EN),
    modify(CTRL_EXT, CTRL_EXT_DMA_DYN_CLK_EN, 0),
    set(RFCTL, RFCTL_IPV6_EXT_OFF),
];

const BITS_82572: &[Op] = &[
    set(TXDCTL0, B22),
    set(TXDCTL1, B22),
    modify(TARC0, 0xF << 27, (1 << 23) | (1 << 24) | (1 << 25) | (1 << 26)),
    modify(TARC1, (1 << 29) | (1 << 30), B22 | (1 << 24) | (1 << 25) | (1 << 26) | (1 << 28)),
    modify(CTRL_EXT, CTRL_EXT_DMA_DYN_CLK_EN, 0),
    set(RFCTL, RFCTL_IPV6_EXT_OFF),
];

const BITS_82573: &[Op] = &[
    set(TXDCTL0, B22),
    set(TXDCTL1, B22),
    modify(TARC0, 0xF << 27, 0),
    modify(CTRL, 1 << 29, 0),
    modify(CTRL_EXT, 1 << 23, B22),
    set(RFCTL, RFCTL_IPV6_EXT_OFF),
];

/// 82574/82583: plus `GCR` bit 22 and the `GCR2` bit 0 errata fix for
/// unreliable PCIe completions (Tx timeouts with ASPM).
const BITS_82574: &[Op] = &[
    set(TXDCTL0, B22),
    set(TXDCTL1, B22),
    modify(TARC0, 0xF << 27, 1 << 26),
    modify(CTRL, 1 << 29, 0),
    modify(CTRL_EXT, 1 << 23, B22),
    set(GCR, B22),
    set(GCR2, 1),
];

const ICH_TARC0: u32 = (1 << 23) | (1 << 24) | (1 << 26) | (1 << 27);
const ICH_TARC1: u32 = (1 << 24) | (1 << 26) | (1 << 30) | (1 << 28);
const ICH_RFCTL: u32 = RFCTL_NFSW_DIS | RFCTL_NFSR_DIS;

/// ICH9/ICH10.
const BITS_ICH: &[Op] = &[
    set(CTRL_EXT, B22),
    set(TXDCTL0, B22),
    set(TXDCTL1, B22),
    set(TARC0, ICH_TARC0),
    set(TARC1, ICH_TARC1),
    set(RFCTL, ICH_RFCTL),
];

/// 82577/82579: plus PHY power-down with the MAC in D3.
const BITS_PCH: &[Op] = &[
    set(CTRL_EXT, B22 | CTRL_EXT_PHYPDEN),
    set(TXDCTL0, B22),
    set(TXDCTL1, B22),
    set(TARC0, ICH_TARC0),
    set(TARC1, ICH_TARC1),
    set(RFCTL, ICH_RFCTL),
];

/// I217 and later: plus packet buffer ECC and memory error handling.
const BITS_LPT: &[Op] = &[
    set(CTRL_EXT, B22 | CTRL_EXT_PHYPDEN),
    set(TXDCTL0, B22),
    set(TXDCTL1, B22),
    set(TARC0, ICH_TARC0),
    set(TARC1, ICH_TARC1),
    set(RFCTL, ICH_RFCTL),
    set(PBECCSTS, PBECCSTS_ECC_ENABLE),
    set(CTRL, CTRL_MEHE),
];

/// Every e1000e: transmit descriptors written back one by one with a full
/// prefetch, snooped DMA (the "no snoop" bits off).
const TAIL: &[Op] = &[
    modify(TXDCTL0, TXDCTL_WTHRESH_MASK | TXDCTL_PTHRESH_MASK, TXDCTL_WB_PREFETCH),
    modify(TXDCTL1, TXDCTL_WTHRESH_MASK | TXDCTL_PTHRESH_MASK, TXDCTL_WB_PREFETCH),
    modify(GCR, GCR_NO_SNOOP_ALL, 0),
];

/// Chipset MACs: relaxed ordering off.
const TAIL_ICH: &[Op] = &[set(CTRL_EXT, CTRL_EXT_RO_DIS)];

/// Tiger Point and later: keep the DMA clock running on wake (packet loss).
const TAIL_TGP: &[Op] = &[set(CTRL_EXT, CTRL_EXT_RO_DIS), set(FFLT_DBG, FFLT_DBG_DONT_GATE_WAKE_DMA_CLK)];

/// Sunrise Point only (SPT/KBL silicon errata): data corruption and a
/// transmit hang — receive minimum threshold in sixteenths, and two
/// outstanding transmit requests instead of three.
const TAIL_SPT: &[Op] = &[
    set(CTRL_EXT, CTRL_EXT_RO_DIS),
    set(IOSFPC, RCTL_RDMTS_HEX),
    modify(TARC0, TARC0_CB_MULTIQ_3_REQ, TARC0_CB_MULTIQ_2_REQ),
];

/// The MAC bits to apply after reset, in order. Empty for igb (its reset
/// values are what Linux leaves).
pub fn after_reset(mac: Mac) -> impl Iterator<Item = &'static Op> {
    let bits: &'static [Op] = match mac {
        Mac::M82571 => BITS_82571,
        Mac::M82572 => BITS_82572,
        Mac::M82573 => BITS_82573,
        Mac::M82574 | Mac::M82583 => BITS_82574,
        Mac::Ich9 | Mac::Ich10 => BITS_ICH,
        Mac::Pch | Mac::Pch2 => BITS_PCH,
        m if m.at_least(Mac::Lpt) => BITS_LPT,
        _ => &[],
    };
    let tail: &'static [Op] = if mac.driver() == crate::ids::Driver::E1000e && !matches!(mac, Mac::Ich8 | Mac::Es2lan80003) {
        TAIL
    } else {
        &[]
    };
    let extra: &'static [Op] = match mac {
        Mac::Spt => TAIL_SPT,
        m if m.at_least(Mac::Tgp) => TAIL_TGP,
        m if m.ich() && m != Mac::Ich8 => TAIL_ICH,
        _ => &[],
    };
    bits.iter().chain(tail.iter()).chain(extra.iter())
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::collections::BTreeMap;
    use std::vec::Vec;

    /// Apply the ops to a register file that starts at `reset` values.
    fn apply(mac: Mac, reset: &[(usize, u32)]) -> BTreeMap<usize, u32> {
        let mut file: BTreeMap<usize, u32> = reset.iter().copied().collect();
        for op in after_reset(mac) {
            if let Op::Mac { reg, clear, set } = *op {
                let v = file.get(&reg).copied().unwrap_or(0);
                file.insert(reg, (v & !clear) | set);
            } else {
                panic!("{op:?} is not a MAC op");
            }
        }
        file
    }

    #[test]
    fn i219_on_sunrise_point() {
        // TARC0 reset value with the 3-request field set.
        let file = apply(Mac::Spt, &[(TARC0, 0x3000_0003), (GCR, 0x0040_003F), (TXDCTL0, 0x0040_0000)]);
        assert_eq!(file[&TARC0] & (3 << 28), 2 << 28, "two outstanding requests");
        assert_eq!(file[&TARC0] & ICH_TARC0, ICH_TARC0);
        assert_eq!(file[&GCR] & GCR_NO_SNOOP_ALL, 0, "snooped DMA");
        assert_eq!(file[&GCR] & 0x0040_0000, 0x0040_0000, "other GCR bits kept");
        assert_eq!(file[&IOSFPC], RCTL_RDMTS_HEX);
        assert_eq!(file[&TXDCTL0], B22 | TXDCTL_GRAN | (1 << 16) | 0x1F);
        assert_ne!(file[&CTRL] & CTRL_MEHE, 0);
        assert_ne!(file[&CTRL_EXT] & CTRL_EXT_RO_DIS, 0);
        assert!(!file.contains_key(&FFLT_DBG));
    }

    #[test]
    fn later_i219_and_82574() {
        let cnp = apply(Mac::Cnp, &[(TARC0, 0x3000_0000)]);
        // The SPT transmit errata is SPT only (Linux: `== e1000_pch_spt`).
        assert_eq!(cnp[&TARC0] & (3 << 28), 3 << 28);
        assert!(!cnp.contains_key(&IOSFPC));
        let tgp = apply(Mac::Tgp, &[]);
        assert_eq!(tgp[&FFLT_DBG], FFLT_DBG_DONT_GATE_WAKE_DMA_CLK);
        let e = apply(Mac::M82574, &[(CTRL, 1 << 29), (CTRL_EXT, 1 << 23), (TARC0, 0x7800_0000)]);
        assert_eq!(e[&CTRL] & (1 << 29), 0);
        assert_eq!(e[&CTRL_EXT], B22);
        assert_eq!(e[&TARC0], 1 << 26);
        assert_eq!(e[&GCR2], 1);
        assert!(!e.contains_key(&PBECCSTS));
    }

    #[test]
    fn igb_and_unsupported_get_nothing() {
        for mac in [Mac::I211, Mac::M82576, Mac::I350, Mac::Ich8, Mac::Es2lan80003] {
            assert_eq!(after_reset(mac).count(), 0, "{mac:?}");
        }
    }

    #[test]
    fn every_driven_e1000e_gets_the_tail() {
        for model in crate::ids::MODELS.iter().filter(|m| m.driven() && m.mac.driver() == crate::ids::Driver::E1000e) {
            let ops: Vec<_> = after_reset(model.mac).collect();
            assert!(ops.iter().any(|op| matches!(op, Op::Mac { reg: GCR, clear: GCR_NO_SNOOP_ALL, .. })), "{:#06x}", model.device);
        }
    }
}
