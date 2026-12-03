//! The igc register map (Linux `igc_regs.h`, `igc_defines.h`,
//! `igc_base.h`). Offsets differ from igb in the interrupt block (`ICR` at
//! `0x1500`, not `0xC0`) and the NVM read register (`EERD` at `0x12014`);
//! queue registers sit at `0xC000`/`0xE000` like igb's.

/// Bytes of the register window the driver maps: the last register it
/// touches is `PTM_CTRL` at `0x12540`. The I225/I226 BAR0 is 1 MiB.
pub const WINDOW: usize = 0x20000;

// General
pub const CTRL: usize = 0x00000;
pub const STATUS: usize = 0x00008;
pub const EECD: usize = 0x00010;
pub const CTRL_EXT: usize = 0x00018;
pub const MDIC: usize = 0x00020;
pub const FCAL: usize = 0x00028;
pub const FCAH: usize = 0x0002C;
pub const FCT: usize = 0x00030;
pub const VET: usize = 0x00038;
pub const FCTTV: usize = 0x00170;
pub const LTRC: usize = 0x001A0;
/// `IGC_I225_PHPM` — PHY power management (reset completion bit).
pub const PHPM: usize = 0x00E14;
pub const EEER: usize = 0x00E30;
pub const EEE_SU: usize = 0x00E34;
pub const IPCNFG: usize = 0x00E38;
pub const FCRTL: usize = 0x02160;
pub const FCRTH: usize = 0x02168;
pub const RXPBS: usize = 0x02404;
pub const TXPBS: usize = 0x03404;
pub const MANC: usize = 0x05820;
pub const SWSM: usize = 0x05B50;
pub const FWSM: usize = 0x05B54;
pub const SW_FW_SYNC: usize = 0x05B5C;
pub const LTRMINV: usize = 0x05BB0;
pub const LTRMAXV: usize = 0x05BB4;
pub const EERD: usize = 0x12014;
pub const PTM_CTRL: usize = 0x12540;

// Interrupts
pub const ICR: usize = 0x01500;
pub const ICS: usize = 0x01504;
pub const IMS: usize = 0x01508;
pub const IMC: usize = 0x0150C;
pub const IAM: usize = 0x01510;
pub const GPIE: usize = 0x01514;
pub const EICS: usize = 0x01520;
pub const EIMS: usize = 0x01524;
pub const EIMC: usize = 0x01528;
pub const EIAC: usize = 0x0152C;
pub const EIAM: usize = 0x01530;
pub const EICR: usize = 0x01580;
pub const EITR0: usize = 0x01680;
pub const IVAR0: usize = 0x01700;
pub const IVAR_MISC: usize = 0x01740;

// Receive
pub const RCTL: usize = 0x00100;
pub const RXCSUM: usize = 0x05000;
pub const RLPML: usize = 0x05004;
pub const RFCTL: usize = 0x05008;
pub const MTA: usize = 0x05200;
/// Multicast table: 128 words (`mta_reg_count`).
pub const MTA_WORDS: usize = 128;
pub const RAL0: usize = 0x05400;
pub const RAH0: usize = 0x05404;
/// Receive address pairs (`IGC_RAR_ENTRIES`).
pub const RAR_ENTRIES: usize = 16;
pub const MRQC: usize = 0x05818;
pub const RDBAL: usize = 0x0C000;
pub const RDBAH: usize = 0x0C004;
pub const RDLEN: usize = 0x0C008;
pub const SRRCTL: usize = 0x0C00C;
pub const RDH: usize = 0x0C010;
pub const RDT: usize = 0x0C018;
pub const RXDCTL: usize = 0x0C028;

// Transmit
pub const TCTL: usize = 0x00400;
pub const TDBAL: usize = 0x0E000;
pub const TDBAH: usize = 0x0E004;
pub const TDLEN: usize = 0x0E008;
pub const TDH: usize = 0x0E010;
pub const TDT: usize = 0x0E018;
pub const TXDCTL: usize = 0x0E028;

// Statistics read after the receive FIFO flush (clear on read).
pub const MPC: usize = 0x04010;
pub const RNBC: usize = 0x040A0;
pub const ROC: usize = 0x040AC;

/// Receive address pair `n`.
#[must_use]
pub const fn ral(n: usize) -> usize {
    RAL0 + n * 8
}

#[must_use]
pub const fn rah(n: usize) -> usize {
    RAH0 + n * 8
}

/// Receive queue `n` control (`IGC_RXDCTL(n)`); the driver runs queue 0,
/// the flush work-around touches all four.
#[must_use]
pub const fn rxdctl(n: usize) -> usize {
    RXDCTL + n * 0x40
}

// CTRL
pub const CTRL_GIO_MASTER_DISABLE: u32 = 0x0000_0004;
pub const CTRL_SLU: u32 = 0x0000_0040;
pub const CTRL_FRCSPD: u32 = 0x0000_0800;
pub const CTRL_FRCDPX: u32 = 0x0000_1000;
/// Global reset (igc uses `CTRL.RST`, bit 26, like igb).
pub const CTRL_RST: u32 = 0x0400_0000;
pub const CTRL_RFCE: u32 = 0x0800_0000;
pub const CTRL_TFCE: u32 = 0x1000_0000;
pub const CTRL_PHY_RST: u32 = 0x8000_0000;

// CTRL_EXT
pub const CTRL_EXT_DRV_LOAD: u32 = 0x1000_0000;

// STATUS
pub const STATUS_FD: u32 = 0x0000_0001;
pub const STATUS_LU: u32 = 0x0000_0002;
pub const STATUS_FUNC_MASK: u32 = 0x0000_000C;
pub const STATUS_FUNC_SHIFT: u32 = 2;
pub const STATUS_SPEED_100: u32 = 0x0000_0040;
pub const STATUS_SPEED_1000: u32 = 0x0000_0080;
pub const STATUS_GIO_MASTER_ENABLE: u32 = 0x0008_0000;
/// Set together with `SPEED_1000` at 2.5 Gbit/s.
pub const STATUS_SPEED_2500: u32 = 0x0040_0000;

// EECD
pub const EECD_AUTO_RD: u32 = 0x0000_0200;
pub const EECD_FLASH_DETECTED: u32 = 0x0008_0000;

// SWSM / SW_FW_SYNC
pub const SWSM_SMBI: u32 = 0x1;
pub const SWSM_SWESMBI: u32 = 0x2;
pub const SWFW_EEP_SM: u32 = 0x1;
pub const SWFW_PHY0_SM: u32 = 0x2;

// MANC
pub const MANC_RCV_TCO_EN: u32 = 0x0002_0000;
pub const MANC_BLK_PHY_RST_ON_IDE: u32 = 0x0004_0000;

// PHPM
pub const PHPM_PHY_RST_COMP: u32 = 0x0100;

// MDIC
pub const MDIC_REG_SHIFT: u32 = 16;
pub const MDIC_PHY_SHIFT: u32 = 21;
pub const MDIC_OP_WRITE: u32 = 0x0400_0000;
pub const MDIC_OP_READ: u32 = 0x0800_0000;
pub const MDIC_READY: u32 = 0x1000_0000;
pub const MDIC_ERROR: u32 = 0x4000_0000;

// ICR / IMS
pub const ICR_TXDW: u32 = 1 << 0;
pub const ICR_LSC: u32 = 1 << 2;
pub const ICR_RXSEQ: u32 = 1 << 3;
pub const ICR_RXDMT0: u32 = 1 << 4;
pub const ICR_RXO: u32 = 1 << 6;
pub const ICR_RXT0: u32 = 1 << 7;
pub const ICR_DOUTSYNC: u32 = 1 << 28;
pub const ICR_DRSTA: u32 = 1 << 30;

// GPIE / IVAR
pub const GPIE_NSICR: u32 = 0x0000_0001;
pub const GPIE_MSIX_MODE: u32 = 0x0000_0010;
pub const GPIE_EIAME: u32 = 0x4000_0000;
pub const GPIE_PBA: u32 = 0x8000_0000;
pub const IVAR_VALID: u32 = 0x80;

// RCTL
pub const RCTL_EN: u32 = 0x0000_0002;
pub const RCTL_SBP: u32 = 0x0000_0004;
pub const RCTL_UPE: u32 = 0x0000_0008;
pub const RCTL_MPE: u32 = 0x0000_0010;
pub const RCTL_LPE: u32 = 0x0000_0020;
pub const RCTL_LBM_MASK: u32 = 0x0000_00C0;
pub const RCTL_MO_MASK: u32 = 0x0000_3000;
pub const RCTL_BAM: u32 = 0x0000_8000;
pub const RCTL_SZ_MASK: u32 = 0x0003_0000;
pub const RCTL_SECRC: u32 = 0x0400_0000;

// RFCTL
pub const RFCTL_IPV6_EX_DIS: u32 = 0x0001_0000;
pub const RFCTL_LEF: u32 = 0x0004_0000;

// TCTL
pub const TCTL_EN: u32 = 0x0000_0002;
pub const TCTL_PSP: u32 = 0x0000_0008;
pub const TCTL_CT_MASK: u32 = 0x0000_0FF0;
pub const TCTL_COLD_MASK: u32 = 0x003F_F000;
pub const TCTL_RTLC: u32 = 0x0100_0000;
pub const COLLISION_THRESHOLD: u32 = 15;
pub const CT_SHIFT: u32 = 4;
pub const COLLISION_DISTANCE: u32 = 63;
pub const COLD_SHIFT: u32 = 12;

// Queues
pub const XDCTL_QUEUE_ENABLE: u32 = 0x0200_0000;

// EEE (`igc_set_eee_i225`)
pub const IPCNFG_EEE_100M_AN: u32 = 0x04;
pub const IPCNFG_EEE_1G_AN: u32 = 0x08;
pub const IPCNFG_EEE_2_5G_AN: u32 = 0x10;
pub const EEER_TX_LPI_EN: u32 = 0x0001_0000;
pub const EEER_RX_LPI_EN: u32 = 0x0002_0000;
pub const EEER_LPI_FC: u32 = 0x0004_0000;

// PTM
pub const PTM_CTRL_START_NOW: u32 = 1 << 29;
pub const PTM_CTRL_EN: u32 = 1 << 30;
pub const PTM_CTRL_TRIG: u32 = 1 << 31;

// LTR
pub const LTRC_EEEMS_EN: u32 = 0x20;
pub const RXPBS_SIZE_MASK: u32 = 0x3F;
pub const LTRV_VALUE_MASK: u32 = 0x3FF;
pub const LTRV_SCALE_SHIFT: u32 = 10;
pub const LTRV_LSNP_REQ: u32 = 0x8000;
pub const LTR_SCALE_1024: u32 = 2;
pub const LTR_SCALE_32768: u32 = 3;

// Packet buffers (`I225_RXPBSIZE_DEFAULT`, `I225_TXPBSIZE_DEFAULT`).
pub const RXPBS_DEFAULT: u32 = 0x0000_00A2;
pub const TXPBS_DEFAULT: u32 = 0x0400_0014;
/// Receive packet buffer for the flow-control water marks (`IGC_PBA_34K`), KiB.
pub const PBA_KIB: u32 = 34;
/// `MAX_JUMBO_FRAME_SIZE` — kept free above the high water mark.
pub const MAX_JUMBO_FRAME: u32 = 0x2600;

// Flow control
pub const FLOW_CONTROL_ADDRESS_LOW: u32 = 0x00C2_8001;
pub const FLOW_CONTROL_ADDRESS_HIGH: u32 = 0x0000_0100;
pub const FLOW_CONTROL_TYPE: u32 = 0x8808;
pub const FCRTL_XONE: u32 = 0x8000_0000;
pub const PAUSE_TIME: u32 = 0xFFFF;

// RAH
pub const RAH_AV: u32 = 0x8000_0000;

// SRRCTL
pub const SRRCTL_BSIZEPKT_SHIFT_KIB: u32 = 0;
pub const SRRCTL_BSIZEHDR_SHIFT: u32 = 8;
pub const SRRCTL_DESCTYPE_ADV_ONEBUF: u32 = 1 << 25;

/// `SRRCTL` of queue 0 (`igc_configure_rx_ring`): 2 KiB packet buffer (1 KiB
/// units), 256-byte header buffer (64-byte units, unused with one buffer),
/// advanced one-buffer descriptors.
pub const SRRCTL_ONEBUF_2K: u32 =
    ((2048 / 1024) << SRRCTL_BSIZEPKT_SHIFT_KIB) | ((256 / 64) << SRRCTL_BSIZEHDR_SHIFT) | SRRCTL_DESCTYPE_ADV_ONEBUF;

/// `RXDCTL`/`TXDCTL`: prefetch, host and write-back thresholds and the
/// queue enable. Linux runs receive 8/8/4 and transmit 8/1/16; the driver
/// uses write-back 1 on both — it looks at `DD` per descriptor and does not
/// wait for batches (as `intel_gbe` does on igb).
#[must_use]
pub const fn xdctl(pthresh: u32, hthresh: u32, wthresh: u32) -> u32 {
    (pthresh & 0x1F) | ((hthresh & 0x1F) << 8) | ((wthresh & 0x1F) << 16) | XDCTL_QUEUE_ENABLE
}

/// `EITR` interval in microseconds (bits 14:2): `IGC_20K_ITR` is 196 = 49 µs.
#[must_use]
pub const fn eitr_us(us: u32) -> u32 {
    (us << 2) & 0x7FFC
}

/// MSI-X with one vector: receive queue 0 (byte 0) and transmit queue 0
/// (byte 1) of `IVAR0` (`igc_assign_vector`: column `(queue & 1) << 4`, +8
/// for transmit).
#[must_use]
pub const fn ivar0_queue0(vector: u32) -> u32 {
    (vector | IVAR_VALID) | ((vector | IVAR_VALID) << 8)
}

/// Other causes (link) on `vector` (`igc_configure_msix`: byte 1 of `IVAR_MISC`).
#[must_use]
pub const fn ivar_misc(vector: u32) -> u32 {
    (vector | IVAR_VALID) << 8
}

/// `GPIE` in MSI-X mode — written first, or the routing does not stick
/// (Linux comment). No auto-mask (`EIAME`): the driver keeps `EIAM` zero.
pub const GPIE_MSIX: u32 = GPIE_MSIX_MODE | GPIE_PBA | GPIE_NSICR;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_and_interrupt_offsets() {
        // igc moved the interrupt block; the queue block is igb's.
        assert_eq!(ICR, 0x1500);
        assert_eq!(IMS, ICR + 8);
        assert_eq!(IMC, ICR + 0xC);
        assert_eq!(rxdctl(0), 0xC028);
        assert_eq!(rxdctl(3), 0xC0E8);
        assert_eq!(ral(15), 0x5478);
        assert_eq!(rah(1), 0x540C);
        assert!(PTM_CTRL + 4 <= WINDOW && EERD + 4 <= WINDOW);
    }

    #[test]
    fn queue_words() {
        assert_eq!(SRRCTL_ONEBUF_2K, 0x0200_0402);
        assert_eq!(xdctl(8, 8, 1), 0x0201_0808);
        assert_eq!(eitr_us(49), 196);
        assert_eq!(ivar0_queue0(0), 0x8080);
        assert_eq!(ivar_misc(0), 0x8000);
        assert_eq!(ivar_misc(1), 0x8100);
        assert_eq!(GPIE_MSIX, 0x8000_0011);
    }
}
