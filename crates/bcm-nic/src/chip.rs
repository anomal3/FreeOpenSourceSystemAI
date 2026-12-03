//! Which silicon it is and what follows from that: the ASIC revision the
//! chip reports (`tg3_detect_asic_rev`), the family flags Linux derives from
//! it (`5705_PLUS` … `5717_PLUS`, `CPMU_PRESENT`, `LRG_PROD_RING_CAP`), and
//! every register value of the bring-up that depends only on those flags —
//! DMA read/write control, the DMA engines' mode words, buffer manager
//! water marks, ring sizes, transmit/receive modes. The kernel driver reads
//! the registers and writes what these functions return.

use crate::regs::*;

pub const ASIC_REV_5700: u32 = 0x07;
pub const ASIC_REV_5701: u32 = 0x00;
pub const ASIC_REV_5703: u32 = 0x01;
pub const ASIC_REV_5704: u32 = 0x02;
pub const ASIC_REV_5705: u32 = 0x03;
pub const ASIC_REV_5750: u32 = 0x04;
pub const ASIC_REV_5752: u32 = 0x06;
pub const ASIC_REV_5780: u32 = 0x08;
pub const ASIC_REV_5714: u32 = 0x09;
pub const ASIC_REV_5755: u32 = 0x0a;
pub const ASIC_REV_5787: u32 = 0x0b;
pub const ASIC_REV_5906: u32 = 0x0c;
pub const ASIC_REV_USE_PROD_ID_REG: u32 = 0x0f;
pub const ASIC_REV_5784: u32 = 0x5784;
pub const ASIC_REV_5761: u32 = 0x5761;
pub const ASIC_REV_5785: u32 = 0x5785;
pub const ASIC_REV_57780: u32 = 0x57780;
pub const ASIC_REV_5717: u32 = 0x5717;
pub const ASIC_REV_57765: u32 = 0x57785;
pub const ASIC_REV_5719: u32 = 0x5719;
pub const ASIC_REV_5720: u32 = 0x5720;
pub const ASIC_REV_57766: u32 = 0x57766;
pub const ASIC_REV_5762: u32 = 0x5762;

pub const CHIPREV_ID_5705_A0: u32 = 0x3000;
pub const CHIPREV_ID_5705_A1: u32 = 0x3001;
pub const CHIPREV_ID_5705_A2: u32 = 0x3002;
pub const CHIPREV_ID_5750_A0: u32 = 0x4000;
pub const CHIPREV_ID_5752_A0_HW: u32 = 0x5000;
pub const CHIPREV_ID_5752_A0: u32 = 0x6000;
pub const CHIPREV_ID_57780_A0: u32 = 0x5778_0000;
pub const CHIPREV_ID_57780_A1: u32 = 0x5778_0001;
pub const CHIPREV_ID_5717_A0: u32 = 0x0571_7000;
pub const CHIPREV_ID_5717_C0: u32 = 0x0571_7200;
pub const CHIPREV_ID_57765_A0: u32 = 0x5778_5000;
pub const CHIPREV_ID_5719_A0: u32 = 0x0571_9000;
pub const CHIPREV_ID_5720_A0: u32 = 0x0572_0000;
pub const CHIPREV_ID_5762_A0: u32 = 0x0576_2000;
pub const CHIPREV_5750_AX: u32 = 0x40;
pub const CHIPREV_5750_BX: u32 = 0x41;
pub const CHIPREV_5784_AX: u32 = 0x57840;
pub const CHIPREV_5761_AX: u32 = 0x57610;
/// As Linux has it (`0x577650`, never equal to a real `57765` revision).
pub const CHIPREV_57765_AX: u32 = 0x57_7650;

/// The configuration register that holds the product ID of the chips whose
/// `MISC_HOST_CTRL` says "look elsewhere" (`tg3_detect_asic_rev`).
#[must_use]
pub const fn prodid_register(device: u16) -> u16 {
    match device {
        // 5717, 5717_C, 5718, 5719, 5720, 57767, 57764, 5762, 5725, 5727, 57787
        0x1655 | 0x1665 | 0x1656 | 0x1657 | 0x165F | 0x1683 | 0x1642 | 0x1687 | 0x1643 | 0x16F3 | 0x1641 => {
            TG3PCI_GEN2_PRODID_ASICREV
        }
        // 57781, 57785, 57761, 57765, 57791, 57795, 57762, 57766, 57782, 57786
        0x16B1 | 0x16B5 | 0x16B0 | 0x16B4 | 0x16B2 | 0x16B6 | 0x1682 | 0x1686 | 0x16B7 | 0x16B3 => {
            TG3PCI_GEN15_PRODID_ASICREV
        }
        _ => TG3PCI_PRODID_ASICREV,
    }
}

/// Devices with the APE (the management processor of the DASH/NC-SI
/// firmware): its locks guard the PHY and the chip reset, its registers
/// are in BAR2.
#[must_use]
pub const fn has_ape(device: u16) -> bool {
    matches!(
        device,
        0x1681 | 0x1680 | 0x1688 | 0x1689 // 5761, 5761E, 5761S, 5761SE
            | 0x1655 | 0x1665 | 0x1656 | 0x1657 | 0x165F // 5717, 5717_C, 5718, 5719, 5720
            | 0x1683 | 0x1642 // 57767, 57764
            | 0x1687 | 0x1643 | 0x16F3 | 0x1641 // 5762, 5725, 5727, 57787
    )
}

/// The chip revision ID after Linux's fix-ups (`pci_chip_rev_id`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chip {
    pub id: u32,
}

/// Why the driver does not run a chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// 5700/5701/5703/5704: PCI-X, 5701/5703 need a firmware patch.
    PciX,
    /// 5714/5715/5780: the server class with its own DMA and jumbo rules.
    Class5780,
    /// 5906: reset and NVRAM go through the VCPU.
    Vcpu5906,
    /// An ASIC revision Linux does not know either.
    Unknown,
}

impl Unsupported {
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::PciX => "a PCI-X generation chip (5700-5704), not driven",
            Self::Class5780 => "a 5714/5715/5780 server chip, not driven",
            Self::Vcpu5906 => "a 5906 (reset through its VCPU), not driven",
            Self::Unknown => "an ASIC revision this driver does not know",
        }
    }
}

impl Chip {
    /// `tg3_detect_asic_rev`: the revision is the top half of
    /// `MISC_HOST_CTRL`, unless it says `USE_PROD_ID_REG`; then it is the
    /// product ID register of [`prodid_register`].
    #[must_use]
    pub fn detect(misc_host_ctrl: u32, prodid: impl FnOnce() -> u32) -> Self {
        let mut id = misc_host_ctrl >> MISC_HOST_CTRL_CHIPREV_SHIFT;
        if id >> 12 == ASIC_REV_USE_PROD_ID_REG {
            id = prodid();
        }
        // 5752 A0 reports a wrong ID; 5717 C0 is a 5720 A0.
        if id == CHIPREV_ID_5752_A0_HW {
            id = CHIPREV_ID_5752_A0;
        }
        if id == CHIPREV_ID_5717_C0 {
            id = CHIPREV_ID_5720_A0;
        }
        Self { id }
    }

    /// `tg3_asic_rev`.
    #[must_use]
    pub const fn asic(self) -> u32 {
        self.id >> 12
    }

    /// `tg3_chip_rev`.
    #[must_use]
    pub const fn rev(self) -> u32 {
        self.id >> 8
    }

    /// Revision IDs taken from the product ID register: these chips have a
    /// CPMU (`CPMU_PRESENT`).
    #[must_use]
    pub const fn cpmu(self) -> bool {
        self.id > 0xffff
    }

    #[must_use]
    pub const fn is_5717_plus(self) -> bool {
        matches!(self.asic(), ASIC_REV_5717 | ASIC_REV_5719 | ASIC_REV_5720)
    }

    #[must_use]
    pub const fn is_57765_class(self) -> bool {
        matches!(self.asic(), ASIC_REV_57765 | ASIC_REV_57766)
    }

    #[must_use]
    pub const fn is_57765_plus(self) -> bool {
        self.is_57765_class() || self.is_5717_plus() || self.asic() == ASIC_REV_5762
    }

    #[must_use]
    pub const fn is_5755_plus(self) -> bool {
        matches!(
            self.asic(),
            ASIC_REV_5755 | ASIC_REV_5787 | ASIC_REV_5784 | ASIC_REV_5761 | ASIC_REV_5785 | ASIC_REV_57780
        ) || self.is_57765_plus()
    }

    #[must_use]
    pub const fn is_5780_class(self) -> bool {
        matches!(self.asic(), ASIC_REV_5780 | ASIC_REV_5714)
    }

    #[must_use]
    pub const fn is_5750_plus(self) -> bool {
        matches!(self.asic(), ASIC_REV_5750 | ASIC_REV_5752 | ASIC_REV_5906) || self.is_5755_plus() || self.is_5780_class()
    }

    #[must_use]
    pub const fn is_5705_plus(self) -> bool {
        self.asic() == ASIC_REV_5705 || self.is_5750_plus()
    }

    /// Does this driver run the chip.
    pub const fn support(self) -> Result<(), Unsupported> {
        match self.asic() {
            ASIC_REV_5700 | ASIC_REV_5701 | ASIC_REV_5703 | ASIC_REV_5704 => Err(Unsupported::PciX),
            ASIC_REV_5780 | ASIC_REV_5714 => Err(Unsupported::Class5780),
            ASIC_REV_5906 => Err(Unsupported::Vcpu5906),
            ASIC_REV_5705 | ASIC_REV_5750 | ASIC_REV_5752 | ASIC_REV_5755 | ASIC_REV_5787 | ASIC_REV_5784
            | ASIC_REV_5761 | ASIC_REV_5785 | ASIC_REV_57780 | ASIC_REV_5717 | ASIC_REV_57765 | ASIC_REV_5719
            | ASIC_REV_5720 | ASIC_REV_57766 | ASIC_REV_5762 => Ok(()),
            _ => Err(Unsupported::Unknown),
        }
    }

    /// `LRG_PROD_RING_CAP`: the 2048-entry standard ring.
    #[must_use]
    pub const fn large_rings(self) -> bool {
        matches!(self.asic(), ASIC_REV_5717 | ASIC_REV_5719 | ASIC_REV_5720 | ASIC_REV_5762)
    }

    /// `USE_JUMBO_BDFLAG`.
    #[must_use]
    pub const fn jumbo_bdflag(self) -> bool {
        self.is_57765_plus() && self.id != CHIPREV_ID_5719_A0
    }

    /// `JUMBO_CAPABLE`.
    #[must_use]
    pub const fn jumbo_capable(self) -> bool {
        !self.is_5705_plus() || self.is_5780_class() || self.jumbo_bdflag()
    }

    /// Entries of the standard receive producer ring (fixed by the chip).
    #[must_use]
    pub const fn std_ring_size(self) -> usize {
        if self.large_rings() { 2048 } else { 512 }
    }

    /// Entries of the receive return ring (`tg3_rx_ret_ring_size`).
    #[must_use]
    pub const fn return_ring_size(self) -> usize {
        if self.large_rings() {
            4096
        } else if self.jumbo_capable() && !self.is_5780_class() {
            1024
        } else {
            512
        }
    }

    /// The largest frame of the MTU limit (`TG3_MAX_MTU`).
    #[must_use]
    pub const fn max_mtu(self) -> u32 {
        if self.jumbo_capable() { 9000 } else { 1500 }
    }

    /// Hardware TSO generation (`HW_TSO_1/2/3`), 0 — none. The DMA engines'
    /// mode words depend on it even with TSO unused.
    #[must_use]
    pub const fn hw_tso(self) -> u8 {
        if self.id == CHIPREV_ID_5719_A0 {
            0
        } else if self.is_57765_plus() {
            3
        } else if self.is_5755_plus() || self.asic() == ASIC_REV_5906 {
            2
        } else if self.is_5750_plus() {
            1
        } else {
            0
        }
    }

    /// `SUPPORT_MSI`: 5750 A/B steppings lose MSIs.
    #[must_use]
    pub const fn msi(self) -> bool {
        self.is_5750_plus() && self.rev() != CHIPREV_5750_AX && self.rev() != CHIPREV_5750_BX
    }

    /// `1SHOT_MSI`: the chip masks itself after each MSI.
    #[must_use]
    pub const fn one_shot_msi(self) -> bool {
        self.is_5755_plus() || self.asic() == ASIC_REV_5906
    }

    /// `rx_std_max_post`: how many buffers may be posted before the
    /// producer mailbox must be written.
    #[must_use]
    pub const fn rx_std_max_post(self) -> usize {
        match self.asic() {
            ASIC_REV_5750 | ASIC_REV_5752 | ASIC_REV_5755 => 8,
            _ => self.std_ring_size(),
        }
    }

    /// `RCVBDI_STD_THRESH` and, on 57765+, `STD_REPLENISH_LWM`
    /// (`tg3_setup_rxbd_thresholds`).
    #[must_use]
    pub const fn rxbd_thresholds(self, rx_pending: usize) -> (u32, Option<u32>) {
        let bdcache: usize = if !self.is_5750_plus()
            || self.is_5780_class()
            || matches!(self.asic(), ASIC_REV_5750 | ASIC_REV_5752)
            || self.is_57765_plus()
        {
            128
        } else if matches!(self.asic(), ASIC_REV_5755 | ASIC_REV_5787) {
            64
        } else {
            32
        };
        let nic = min(bdcache / 2, self.rx_std_max_post());
        let host = max(rx_pending / 8, 1);
        (min(nic, host) as u32, if self.is_57765_plus() { Some(bdcache as u32) } else { None })
    }

    /// Buffer manager water marks: (read DMA low, MAC receive low, high).
    #[must_use]
    pub const fn mbuf_water(self) -> (u32, u32, u32) {
        if self.is_57765_plus() { (0x00, 0x2a, 0xa0) } else { (0x00, 0x10, 0x60) }
    }

    /// `TG3PCI_DMA_RW_CTRL` as `tg3_test_dma` leaves it on x86/arm64
    /// (no boundary goal): PCI command codes, then the watermarks by bus.
    /// 57765+ only disables cache alignment; the driver adds its own bits.
    #[must_use]
    pub const fn dma_rwctrl(self, pci_express: bool) -> u32 {
        if self.is_57765_plus() {
            return DMA_RWCTRL_DIS_CACHE_ALIGNMENT;
        }
        let base = (0x7 << DMA_RWCTRL_PCI_WRITE_CMD_SHIFT) | (0x6 << DMA_RWCTRL_PCI_READ_CMD_SHIFT);
        if pci_express {
            base | 0x0018_0000
        } else if matches!(self.asic(), ASIC_REV_5705 | ASIC_REV_5750) {
            base | 0x003f_0000
        } else {
            base | 0x003f_000f
        }
    }

    /// What `tg3_reset_hw` writes to `TG3PCI_DMA_RW_CTRL` given the current
    /// value; `None` — leave it (5784, 5761 keep what the probe wrote).
    #[must_use]
    pub const fn dma_rwctrl_reset(self, current: u32, probe_value: u32) -> Option<u32> {
        if self.is_57765_plus() {
            let mut v = current & !DMA_RWCTRL_DIS_CACHE_ALIGNMENT;
            if self.id == CHIPREV_ID_57765_A0 {
                v &= !DMA_RWCTRL_CRDRDR_RDMA_MRRS_MSK;
            }
            if !self.is_57765_class() && self.asic() != ASIC_REV_5717 && self.asic() != ASIC_REV_5762 {
                v |= DMA_RWCTRL_TAGGED_STAT_WA;
            }
            Some(v | probe_value)
        } else if self.asic() != ASIC_REV_5784 && self.asic() != ASIC_REV_5761 {
            Some(probe_value)
        } else {
            None
        }
    }

    /// The GRC mode the driver keeps (`tp->grc_mode`): descriptors and
    /// data swapped for a little-endian host, flow attention on some chips.
    #[must_use]
    pub const fn grc_mode(self) -> u32 {
        let mut v = GRC_MODE_WSWAP_DATA | GRC_MODE_BSWAP_DATA | GRC_MODE_WSWAP_NONFRM_DATA;
        if self.irq_on_flow_attn() {
            v |= GRC_MODE_IRQ_ON_FLOW_ATTN;
        }
        v
    }

    const fn irq_on_flow_attn(self) -> bool {
        matches!(self.asic(), ASIC_REV_5717 | ASIC_REV_5762)
            || self.id == CHIPREV_ID_5719_A0
            || self.id == CHIPREV_ID_5720_A0
    }

    /// Bits of the current `GRC_MODE` the probe keeps (`tg3_get_invariants`).
    #[must_use]
    pub const fn grc_mode_keep(self) -> u32 {
        if matches!(self.asic(), ASIC_REV_5720 | ASIC_REV_5762) {
            GRC_MODE_BYTE_SWAP_B2HRX_DATA
                | GRC_MODE_WORD_SWAP_B2HRX_DATA
                | GRC_MODE_B2HRX_ENABLE
                | GRC_MODE_HTX2B_ENABLE
                | GRC_MODE_HOST_STACKUP
        } else {
            GRC_MODE_HOST_STACKUP
        }
    }

    /// `GRC_MODE` of `tg3_reset_hw`: host send rings, no pseudo-header
    /// checksum on transmit, MAC attentions raise the interrupt; the time
    /// sync bit on the PTP-capable 5719/5720/5762.
    #[must_use]
    pub const fn grc_mode_running(self) -> u32 {
        let mut v = self.grc_mode() | GRC_MODE_HOST_SENDBDS | GRC_MODE_NO_TX_PHDR_CSUM | GRC_MODE_IRQ_ON_MAC_ATTN | GRC_MODE_HOST_STACKUP;
        if matches!(self.asic(), ASIC_REV_5719 | ASIC_REV_5720 | ASIC_REV_5762) {
            v |= GRC_MODE_TIME_SYNC_ENABLE;
        }
        v
    }

    /// Host coalescing mode (`tp->coalesce_mode`) with tagged status.
    #[must_use]
    pub const fn coalesce_mode(self, tagged: bool) -> u32 {
        let mut v = HOSTCC_MODE_32BYTE;
        if self.irq_on_flow_attn() {
            v |= HOSTCC_MODE_ATTN;
        }
        if tagged {
            v |= HOSTCC_MODE_CLRTICK_RXBD | HOSTCC_MODE_CLRTICK_TXBD;
        }
        v
    }

    /// `MAC_MI_MODE` (auto-poll off).
    #[must_use]
    pub const fn mi_mode(self) -> u32 {
        if self.cpmu() { MAC_MI_MODE_500KHZ_CONST } else { MAC_MI_MODE_BASE }
    }

    /// `BUFMGR_MODE`.
    #[must_use]
    pub const fn bufmgr_mode(self) -> u32 {
        let mut v = BUFMGR_MODE_ENABLE | BUFMGR_MODE_ATTN_ENABLE;
        if self.asic() == ASIC_REV_5719 {
            v |= BUFMGR_MODE_NO_TX_UNDERRUN;
        }
        if self.irq_on_flow_attn() {
            v |= BUFMGR_MODE_MBLOW_ATTN_ENAB;
        }
        v
    }

    /// `RDMAC_MODE` (without the bits read back from the chip: the driver
    /// ORs `current & RDMAC_MODE_H2BNC_VLAN_DET` on 5720/5762).
    #[must_use]
    pub const fn rdmac_mode(self, pci_express: bool, bus_speed_high: bool, is_5788: bool) -> u32 {
        let mut v = RDMAC_MODE_ENABLE
            | RDMAC_MODE_TGTABORT_ENAB
            | RDMAC_MODE_MSTABORT_ENAB
            | RDMAC_MODE_PARITYERR_ENAB
            | RDMAC_MODE_ADDROFLOW_ENAB
            | RDMAC_MODE_FIFOOFLOW_ENAB
            | RDMAC_MODE_FIFOURUN_ENAB
            | RDMAC_MODE_FIFOOREAD_ENAB
            | RDMAC_MODE_LNGREAD_ENAB;
        let asic = self.asic();
        if asic == ASIC_REV_5717 {
            v |= RDMAC_MODE_MULT_DMA_RD_DIS;
        }
        if matches!(asic, ASIC_REV_5784 | ASIC_REV_5785 | ASIC_REV_57780) {
            v |= RDMAC_MODE_BD_SBD_CRPT_ENAB | RDMAC_MODE_MBUF_RBD_CRPT_ENAB | RDMAC_MODE_MBUF_SBD_CRPT_ENAB;
        }
        // 5705 without TSO firmware (the driver loads none).
        if asic == ASIC_REV_5705 && self.id != CHIPREV_ID_5705_A0 && !bus_speed_high && !is_5788 {
            v |= RDMAC_MODE_FIFO_LONG_BURST;
        }
        if pci_express {
            v |= RDMAC_MODE_FIFO_LONG_BURST;
        }
        if asic == ASIC_REV_57766 {
            v |= RDMAC_MODE_JMB_2K_MMRR;
        }
        if self.hw_tso() != 0 {
            v |= RDMAC_MODE_IPV4_LSO_EN;
        }
        if self.is_57765_plus() || matches!(asic, ASIC_REV_5785 | ASIC_REV_57780) {
            v |= RDMAC_MODE_IPV6_LSO_EN;
        }
        v
    }

    /// `WDMAC_MODE`.
    #[must_use]
    pub const fn wdmac_mode(self, bus_speed_high: bool, is_5788: bool) -> u32 {
        let mut v = WDMAC_MODE_ENABLE
            | WDMAC_MODE_TGTABORT_ENAB
            | WDMAC_MODE_MSTABORT_ENAB
            | WDMAC_MODE_PARITYERR_ENAB
            | WDMAC_MODE_ADDROFLOW_ENAB
            | WDMAC_MODE_FIFOOFLOW_ENAB
            | WDMAC_MODE_FIFOURUN_ENAB
            | WDMAC_MODE_FIFOOREAD_ENAB
            | WDMAC_MODE_LNGREAD_ENAB;
        if self.asic() == ASIC_REV_5705 && self.id != CHIPREV_ID_5705_A0 && !bus_speed_high && !is_5788 {
            v |= WDMAC_MODE_RX_ACCEL;
        }
        if self.is_5755_plus() {
            v |= WDMAC_MODE_STATUS_TAG_FIX;
        }
        if self.asic() == ASIC_REV_5785 {
            v |= WDMAC_MODE_BURST_ALL_DATA;
        }
        v
    }

    /// The read DMA reservation control register and its new value
    /// (5761, 5784, 5785, 57780, 57765+), from the current value.
    #[must_use]
    pub const fn rdma_rsrvctrl(self, current: u32) -> Option<(usize, u32)> {
        let asic = self.asic();
        if !(matches!(asic, ASIC_REV_5761 | ASIC_REV_5784 | ASIC_REV_5785 | ASIC_REV_57780) || self.is_57765_plus()) {
            return None;
        }
        let reg = if asic == ASIC_REV_5762 { TG3_RDMA_RSRVCTRL_REG2 } else { TG3_RDMA_RSRVCTRL_REG };
        let mut v = current;
        if self.id == CHIPREV_ID_5719_A0 || asic == ASIC_REV_5762 {
            v &= !(TG3_RDMA_RSRVCTRL_TXMRGN_MASK | TG3_RDMA_RSRVCTRL_FIFO_LWM_MASK | TG3_RDMA_RSRVCTRL_FIFO_HWM_MASK);
            v |= TG3_RDMA_RSRVCTRL_TXMRGN_320B | TG3_RDMA_RSRVCTRL_FIFO_LWM_1_5K | TG3_RDMA_RSRVCTRL_FIFO_HWM_1_5K;
        }
        Some((reg, v | TG3_RDMA_RSRVCTRL_FIFO_OFLW_FIX))
    }

    /// The LSO read DMA register of 5719/5720/5762 (4K bursts).
    #[must_use]
    pub const fn lso_rd_dma_reg(self) -> Option<usize> {
        match self.asic() {
            ASIC_REV_5719 | ASIC_REV_5720 => Some(TG3_LSO_RD_DMA_CRPTEN_CTRL),
            ASIC_REV_5762 => Some(TG3_LSO_RD_DMA_CRPTEN_CTRL2),
            _ => None,
        }
    }

    /// The 5719/5720 read DMA work-around bit (`tg3_lso_rd_dma_workaround_bit`).
    #[must_use]
    pub const fn rdma_workaround_bit(self) -> Option<u32> {
        match self.asic() {
            ASIC_REV_5719 => Some(TG3_LSO_RD_DMA_TX_LENGTH_WA_5719),
            ASIC_REV_5720 => Some(TG3_LSO_RD_DMA_TX_LENGTH_WA_5720),
            _ => None,
        }
    }

    /// `MAC_TX_LENGTHS`: IPG 6, CRS IPG 2, slot time 32; 5720/5762 keep
    /// their jumbo frame length and countdown fields.
    #[must_use]
    pub const fn tx_lengths(self, current: u32) -> u32 {
        let mut v = (2 << TX_LENGTHS_IPG_CRS_SHIFT) | (6 << TX_LENGTHS_IPG_SHIFT) | (32 << TX_LENGTHS_SLOT_TIME_SHIFT);
        if matches!(self.asic(), ASIC_REV_5720 | ASIC_REV_5762) {
            v |= current & (TX_LENGTHS_JMB_FRM_LEN_MSK | TX_LENGTHS_CNT_DWN_VAL_MSK);
        }
        v
    }

    /// `MAC_TX_MODE` at start (flow control is added on link).
    #[must_use]
    pub const fn tx_mode(self, current: u32) -> u32 {
        let mut v = TX_MODE_ENABLE;
        if self.is_5755_plus() || self.asic() == ASIC_REV_5906 {
            v |= TX_MODE_MBUF_LOCKUP_FIX;
        }
        if matches!(self.asic(), ASIC_REV_5720 | ASIC_REV_5762) {
            v |= current & (TX_MODE_JMB_FRM_LEN | TX_MODE_CNT_DN_MODE);
        }
        v
    }

    /// `MAC_RX_MODE` at start: enabled, IPv6 checksum on 5755+, the IPv4
    /// fragment fix on 5762, VLAN tags kept in the frame unless ASF owns
    /// them (the stack sees the frame as it came).
    #[must_use]
    pub const fn rx_mode(self, asf: bool) -> u32 {
        let mut v = RX_MODE_ENABLE;
        if self.is_5755_plus() {
            v |= RX_MODE_IPV6_CSUM_ENABLE;
        }
        if self.asic() == ASIC_REV_5762 {
            v |= RX_MODE_IPV4_FRAG_FIX;
        }
        if !asf {
            v |= RX_MODE_KEEP_VLAN_TAG;
        }
        v
    }

    /// `RCVDBDI_MODE`.
    #[must_use]
    pub const fn rcvdbdi_mode(self) -> u32 {
        let mut v = RCVDBDI_MODE_ENABLE | RCVDBDI_MODE_INV_RING_SZ;
        if self.large_rings() {
            v |= RCVDBDI_MODE_LRG_RING_SZ;
        }
        v
    }

    /// `SNDDATAI_MODE` (bit 3 on chips with hardware TSO).
    #[must_use]
    pub const fn snddatai_mode(self) -> u32 {
        if self.hw_tso() != 0 { SNDDATAI_MODE_ENABLE | 0x8 } else { SNDDATAI_MODE_ENABLE }
    }

    /// `SNDDATAC_MODE`.
    #[must_use]
    pub const fn snddatac_mode(self) -> u32 {
        if self.asic() == ASIC_REV_5761 { SNDDATAC_MODE_ENABLE | SNDDATAC_MODE_CDELAY } else { SNDDATAC_MODE_ENABLE }
    }

    /// `MAC_LOW_WMARK_MAX_RX_FRAME`.
    #[must_use]
    pub const fn low_wmark(self) -> u32 {
        if self.is_57765_class() { 1 } else { 2 }
    }

    /// The standard ring's `BDINFO_MAXLEN_FLAGS` with the jumbo ring off.
    #[must_use]
    pub const fn std_maxlen_flags(self, dma_size: u32) -> u32 {
        if self.id == CHIPREV_ID_5719_A0 || (self.jumbo_capable() && !self.is_5780_class()) {
            if self.is_57765_plus() {
                ((self.std_ring_size() as u32) << BDINFO_FLAGS_MAXLEN_SHIFT) | (dma_size << 2)
            } else {
                dma_size << BDINFO_FLAGS_MAXLEN_SHIFT
            }
        } else {
            512 << BDINFO_FLAGS_MAXLEN_SHIFT
        }
    }

    /// The jumbo ring control block exists (and must be disabled).
    #[must_use]
    pub const fn has_jumbo_rcb(self) -> bool {
        self.id == CHIPREV_ID_5719_A0 || (self.jumbo_capable() && !self.is_5780_class())
    }

    /// Send ring control blocks to disable after the first
    /// (`tg3_tx_rcbs_disable`), as a count of `TG3_BDINFO_SIZE` slots.
    #[must_use]
    pub const fn send_rcbs(self) -> usize {
        if !self.is_5705_plus() {
            16
        } else if self.is_5717_plus() {
            4
        } else if self.is_57765_class() || self.asic() == ASIC_REV_5762 {
            2
        } else {
            1
        }
    }

    /// Receive return ring control blocks (`tg3_rx_ret_rcbs_disable`).
    #[must_use]
    pub const fn return_rcbs(self) -> usize {
        if self.is_5717_plus() {
            17
        } else if !self.is_5705_plus() {
            16
        } else if matches!(self.asic(), ASIC_REV_5755 | ASIC_REV_5762) || self.is_57765_class() {
            4
        } else {
            1
        }
    }

    /// `MAC_RCV_RULE`/`VALUE` pairs to clear (4..limit), ASF keeps four.
    #[must_use]
    pub const fn rcv_rules(self, asf: bool) -> usize {
        let limit = if self.is_5705_plus() && !self.is_5780_class() { 8 } else { 16 };
        if asf { limit - 4 } else { limit }
    }

    /// The function number from the CPMU status of 5717/5719/5720.
    #[must_use]
    pub const fn function_from_cpmu(self, status: u32) -> u32 {
        if self.asic() == ASIC_REV_5717 {
            if status & TG3_CPMU_STATUS_FMSK_5717 != 0 { 1 } else { 0 }
        } else {
            (status & TG3_CPMU_STATUS_FMSK_5719) >> TG3_CPMU_STATUS_FSHFT_5719
        }
    }

    /// `GRC_LOCAL_CTRL` the driver keeps (`tp->grc_local_ctrl`) before the
    /// on-board/NIC GPIO fix-up of `tg3_reset_hw`.
    #[must_use]
    pub const fn grc_local_ctrl(self, device: u16, is_nic: bool, eeprom_write_protect: bool, current: u32) -> u32 {
        let mut v = GRC_LCLCTRL_INT_ON_ATTN | GRC_LCLCTRL_AUTO_SEEPROM;
        if eeprom_write_protect {
            v |= GRC_LCLCTRL_GPIO_OE1 | GRC_LCLCTRL_GPIO_OUTPUT1;
        } else if self.asic() == ASIC_REV_5752 {
            v |= GRC_LCLCTRL_GPIO_OE3;
        }
        if self.asic() == ASIC_REV_5755 || self.asic() == ASIC_REV_57780 || self.is_57765_class() {
            v |= GRC_LCLCTRL_GPIO_UART_SEL;
        }
        if device == 0x1681 || device == 0x1688 {
            // 5761 and 5761S.
            v |= GRC_LCLCTRL_GPIO_UART_SEL;
            if is_nic {
                v |= GRC_LCLCTRL_GPIO_OE0 | GRC_LCLCTRL_GPIO_OUTPUT0;
            }
        }
        if self.asic() == ASIC_REV_5762 {
            v |= current & GRC_LCLCTRL_GPIO_UART_SEL;
        }
        v
    }

    /// GPIO bits that an on-board (LOM) chip keeps from the firmware
    /// (`tg3_reset_hw`, `!IS_NIC`).
    #[must_use]
    pub const fn lom_gpio_mask(self) -> u32 {
        let mut mask = GRC_LCLCTRL_GPIO_OE0
            | GRC_LCLCTRL_GPIO_OE1
            | GRC_LCLCTRL_GPIO_OE2
            | GRC_LCLCTRL_GPIO_OUTPUT0
            | GRC_LCLCTRL_GPIO_OUTPUT1
            | GRC_LCLCTRL_GPIO_OUTPUT2;
        if self.asic() == ASIC_REV_5752 {
            mask |= GRC_LCLCTRL_GPIO_OE3 | GRC_LCLCTRL_GPIO_OUTPUT3;
        }
        if self.asic() == ASIC_REV_5755 {
            mask |= GRC_LCLCTRL_GPIO_UART_SEL;
        }
        mask
    }

    /// Short name for the log: `5720 A0`, `5755 B2`, `57780 A1`.
    #[must_use]
    pub fn name(self) -> Name {
        Name(self)
    }
}

/// [`Chip::name`].
pub struct Name(Chip);

impl core::fmt::Display for Name {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let chip = self.0;
        let asic = match chip.asic() {
            ASIC_REV_5700 => 0x5700,
            ASIC_REV_5701 => 0x5701,
            ASIC_REV_5703 => 0x5703,
            ASIC_REV_5704 => 0x5704,
            ASIC_REV_5705 => 0x5705,
            ASIC_REV_5750 => 0x5750,
            ASIC_REV_5752 => 0x5752,
            ASIC_REV_5780 => 0x5780,
            ASIC_REV_5714 => 0x5714,
            ASIC_REV_5755 => 0x5755,
            ASIC_REV_5787 => 0x5787,
            ASIC_REV_5906 => 0x5906,
            ASIC_REV_57765 => 0x57765,
            other => other,
        };
        let step = (chip.id >> 8) & 0xf;
        let metal = chip.id & 0xff;
        write!(f, "{asic:x} {}{metal}", char::from(b'A' + step as u8))
    }
}

const fn min(a: usize, b: usize) -> usize {
    if a < b { a } else { b }
}

const fn max(a: usize, b: usize) -> usize {
    if a > b { a } else { b }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::ToString;

    fn chip(misc: u32, prodid: u32) -> Chip {
        Chip::detect(misc, || prodid)
    }

    #[test]
    fn revision_from_misc_host_ctrl_or_product_id() {
        // 5751 A1: the revision is in MISC_HOST_CTRL.
        let c = chip(0x4001_0000 | 0x2b, 0);
        assert_eq!((c.id, c.asic()), (0x4001, ASIC_REV_5750));
        assert!(!c.cpmu() && c.is_5750_plus() && !c.is_5755_plus());
        // 5720 A0 behind USE_PROD_ID_REG.
        let c = chip(0xf000_0000, 0x0572_0000);
        assert_eq!(c.asic(), ASIC_REV_5720);
        assert!(c.cpmu() && c.is_5717_plus() && c.is_57765_plus() && c.is_5755_plus() && c.is_5705_plus());
        assert_eq!(c.name().to_string(), "5720 A0");
        // The 5717 C0 is a 5720 A0; the 5752 A0 reports 0x5000.
        assert_eq!(chip(0xf000_0000, CHIPREV_ID_5717_C0).id, CHIPREV_ID_5720_A0);
        assert_eq!(chip(0x5000_0000, 0).id, CHIPREV_ID_5752_A0);
        assert_eq!(chip(0x5000_0000, 0).asic(), ASIC_REV_5752);
        // 57765 class reports 0x57785.
        let c = chip(0xf000_0000, 0x5778_5100);
        assert!(c.is_57765_class() && c.is_57765_plus() && !c.is_5717_plus());
        assert_eq!(c.name().to_string(), "57765 B0");
        assert_eq!(chip(0xa002_0000, 0).name().to_string(), "5755 A2");
    }

    #[test]
    fn product_id_registers() {
        assert_eq!(prodid_register(0x165F), TG3PCI_GEN2_PRODID_ASICREV);
        assert_eq!(prodid_register(0x1687), TG3PCI_GEN2_PRODID_ASICREV);
        assert_eq!(prodid_register(0x16B4), TG3PCI_GEN15_PRODID_ASICREV);
        assert_eq!(prodid_register(0x16B3), TG3PCI_GEN15_PRODID_ASICREV);
        assert_eq!(prodid_register(0x1692), TG3PCI_PRODID_ASICREV);
        assert!(has_ape(0x1657) && has_ape(0x1681) && has_ape(0x16F3));
        assert!(!has_ape(0x1692) && !has_ape(0x1677) && !has_ape(0x16B4));
    }

    #[test]
    fn what_is_driven() {
        for (misc, prodid) in [(0x7104_0000, 0), (0x0105_0000, 0), (0x1002_0000, 0), (0x2003_0000, 0)] {
            assert_eq!(chip(misc, prodid).support(), Err(Unsupported::PciX));
        }
        assert_eq!(chip(0x9002_0000, 0).support(), Err(Unsupported::Class5780));
        assert_eq!(chip(0xc001_0000, 0).support(), Err(Unsupported::Vcpu5906));
        assert_eq!(chip(0xf000_0000, 0x0599_9000).support(), Err(Unsupported::Unknown));
        for (misc, prodid) in [(0x3003_0000, 0), (0x4201_0000, 0), (0xa002_0000, 0), (0xb000_0000, 0)] {
            assert!(chip(misc, prodid).support().is_ok());
        }
        for prodid in [0x0578_4100u32, 0x0576_1100, 0x5778_0001, 0x0571_7100, 0x0571_9001, 0x0572_0000, 0x5776_6001, 0x0576_2100] {
            assert!(chip(0xf000_0000, prodid).support().is_ok(), "{prodid:#x}");
        }
    }

    #[test]
    fn rings() {
        let c5720 = chip(0xf000_0000, 0x0572_0000);
        assert_eq!((c5720.std_ring_size(), c5720.return_ring_size()), (2048, 4096));
        let c57765 = chip(0xf000_0000, 0x5778_5100);
        assert_eq!((c57765.std_ring_size(), c57765.return_ring_size()), (512, 1024));
        let c5755 = chip(0xa002_0000, 0);
        assert!(!c5755.jumbo_capable());
        assert_eq!((c5755.std_ring_size(), c5755.return_ring_size()), (512, 512));
        assert_eq!(c5755.rx_std_max_post(), 8);
        // Thresholds: 5755 caches 64 descriptors but posts at most 8.
        assert_eq!(c5755.rxbd_thresholds(200), (8, None));
        assert_eq!(c5755.rxbd_thresholds(16), (2, None));
        assert_eq!(c5720.rxbd_thresholds(256), (32, Some(128)));
        assert_eq!(chip(0x0000_0000 | 0xb002_0000, 0).rxbd_thresholds(64), (8, None));
        // Standard ring flags with the jumbo ring off.
        assert_eq!(c5720.std_maxlen_flags(1536), (2048 << 16) | (1536 << 2));
        assert_eq!(c5755.std_maxlen_flags(1536), 512 << 16);
        assert!(c5720.has_jumbo_rcb() && !c5755.has_jumbo_rcb());
    }

    #[test]
    fn dma_and_engine_modes() {
        let c5755 = chip(0xa002_0000, 0);
        assert_eq!(c5755.dma_rwctrl(true), 0x7618_0000);
        assert_eq!(chip(0x3003_0000, 0).dma_rwctrl(false), 0x763f_0000);
        assert_eq!(chip(0xb000_0000, 0).dma_rwctrl(false), 0x763f_000f);
        let c5719 = chip(0xf000_0000, 0x0571_9001);
        assert_eq!(c5719.dma_rwctrl(true), DMA_RWCTRL_DIS_CACHE_ALIGNMENT);
        // 5719: tagged status work-around; 5717 and 57765 not.
        assert_eq!(c5719.dma_rwctrl_reset(0x0000_0381, 1), Some(0x0000_0380 | DMA_RWCTRL_TAGGED_STAT_WA | 1));
        assert_eq!(chip(0xf000_0000, 0x0571_7100).dma_rwctrl_reset(0x0000_0001, 1), Some(1));
        assert_eq!(chip(0xf000_0000, 0x0578_4100).dma_rwctrl_reset(5, 7), None);
        assert_eq!(c5755.dma_rwctrl_reset(5, 7), Some(7));

        let r = c5719.rdmac_mode(true, false, false);
        assert_eq!(r & RDMAC_MODE_FIFO_LONG_BURST, RDMAC_MODE_FIFO_LONG_BURST);
        assert_ne!(r & RDMAC_MODE_IPV6_LSO_EN, 0);
        assert_ne!(r & RDMAC_MODE_IPV4_LSO_EN, 0);
        assert_eq!(r & RDMAC_MODE_MULT_DMA_RD_DIS, 0);
        assert_ne!(chip(0xf000_0000, 0x0571_7100).rdmac_mode(true, false, false) & RDMAC_MODE_MULT_DMA_RD_DIS, 0);
        // 5719 A0: no TSO at all.
        assert_eq!(chip(0xf000_0000, CHIPREV_ID_5719_A0).rdmac_mode(true, false, false) & RDMAC_MODE_IPV4_LSO_EN, 0);
        assert_ne!(c5755.wdmac_mode(false, false) & WDMAC_MODE_STATUS_TAG_FIX, 0);
        assert_ne!(chip(0x3003_0000, 0).wdmac_mode(false, false) & WDMAC_MODE_RX_ACCEL, 0);
        assert_eq!(chip(0x3003_0000, 0).wdmac_mode(false, true) & WDMAC_MODE_RX_ACCEL, 0);
        // Reservation control: 5762 uses the second register and the 1.5K marks.
        let c5762 = chip(0xf000_0000, 0x0576_2100);
        assert_eq!(
            c5762.rdma_rsrvctrl(0xffff_ffff),
            Some((
                TG3_RDMA_RSRVCTRL_REG2,
                (0xffff_ffff & !(0xffe0_0000 | 0xff0 | 0xff000)) | 0x2800_0000 | 0xc00 | 0xc0000 | 4
            ))
        );
        assert_eq!(c5755.rdma_rsrvctrl(0), None);
        assert_eq!(c5719.lso_rd_dma_reg(), Some(TG3_LSO_RD_DMA_CRPTEN_CTRL));
        assert_eq!(c5719.rdma_workaround_bit(), Some(0x0200_0000));
    }

    #[test]
    fn modes_and_marks() {
        let c5720 = chip(0xf000_0000, 0x0572_0000);
        assert_eq!(c5720.mbuf_water(), (0, 0x2a, 0xa0));
        assert_eq!(chip(0xa002_0000, 0).mbuf_water(), (0, 0x10, 0x60));
        assert_eq!(c5720.mi_mode(), MAC_MI_MODE_500KHZ_CONST);
        assert_eq!(chip(0xa002_0000, 0).mi_mode(), MAC_MI_MODE_BASE);
        assert_ne!(c5720.grc_mode() & GRC_MODE_IRQ_ON_FLOW_ATTN, 0); // 5720 A0
        assert_eq!(chip(0xf000_0000, 0x0572_0100).grc_mode() & GRC_MODE_IRQ_ON_FLOW_ATTN, 0);
        assert_ne!(c5720.grc_mode_running() & GRC_MODE_TIME_SYNC_ENABLE, 0);
        assert_eq!(c5720.tx_lengths(0xffff_ffff), 0x2620 | 0xffff_0000);
        assert_eq!(chip(0xa002_0000, 0).tx_lengths(0xffff_ffff), 0x2620);
        assert_eq!(c5720.tx_mode(TX_MODE_CNT_DN_MODE | 1), TX_MODE_ENABLE | TX_MODE_MBUF_LOCKUP_FIX | TX_MODE_CNT_DN_MODE);
        assert_eq!(chip(0x4001_0000, 0).tx_mode(0), TX_MODE_ENABLE);
        assert_eq!(chip(0xf000_0000, 0x0576_2100).rx_mode(false), RX_MODE_ENABLE | RX_MODE_IPV6_CSUM_ENABLE | RX_MODE_IPV4_FRAG_FIX | RX_MODE_KEEP_VLAN_TAG);
        assert_eq!(chip(0x4001_0000, 0).rx_mode(true), RX_MODE_ENABLE);
        assert_eq!(c5720.coalesce_mode(true), HOSTCC_MODE_32BYTE | HOSTCC_MODE_ATTN | 0x600);
        assert_eq!(c5720.rcv_rules(false), 8);
        assert_eq!(c5720.rcv_rules(true), 4);
        assert_eq!((c5720.send_rcbs(), c5720.return_rcbs()), (4, 17));
        assert_eq!((chip(0xa002_0000, 0).send_rcbs(), chip(0xa002_0000, 0).return_rcbs()), (1, 4));
        assert_eq!(c5720.function_from_cpmu(0x8000_0000), 2);
        assert_eq!(chip(0xf000_0000, 0x0571_7100).function_from_cpmu(0x2000_0000), 1);
        assert!(chip(0xa002_0000, 0).one_shot_msi() && !chip(0x4201_0000, 0).one_shot_msi());
        assert!(!chip(0x4001_0000, 0).msi() && !chip(0x4101_0000, 0).msi() && chip(0x4201_0000, 0).msi());
    }

    #[test]
    fn local_control() {
        let c5761 = chip(0xf000_0000, 0x0576_1100);
        assert_eq!(c5761.grc_local_ctrl(0x1681, true, false, 0), 0x0100_0008 | 0x10 | 0x0800 | 0x4000);
        assert_eq!(c5761.grc_local_ctrl(0x1680, true, false, 0), 0x0100_0008);
        assert_eq!(chip(0x6001_0000, 0).grc_local_ctrl(0x1600, false, false, 0), 0x0100_0008 | GRC_LCLCTRL_GPIO_OE3);
        assert_eq!(chip(0x6001_0000, 0).grc_local_ctrl(0x1600, false, true, 0), 0x0100_0008 | 0x1000 | 0x8000);
        assert_eq!(chip(0xf000_0000, 0x0576_2100).grc_local_ctrl(0x1687, false, false, 0xffff_ffff), 0x0100_0018);
        assert_ne!(chip(0xa002_0000, 0).lom_gpio_mask() & GRC_LCLCTRL_GPIO_UART_SEL, 0);
    }
}
