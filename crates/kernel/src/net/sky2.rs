//! Marvell Yukon-2 PCI Express Ethernet (Linux `sky2`) — 03.12.2026: the
//! on-board port of many ASUS, Gigabyte and MSI boards and laptops of
//! 2005–2012 (88E8053/8055/8056/8057/8059/8071, the 88E8040/8042 fast
//! Ethernet parts), D-Link DGE-560T, SysKonnect SK-9Exx.
//!
//! Like `intel_gbe`, everything that is a number lives in the host-tested
//! crate `yukon-nic` (ID table, chip flags, register map, list elements,
//! PHY sequences, link and pause decoding); here are the register accesses
//! and their order. QEMU has no Marvell card: this file is proven only on
//! hardware.
//!
//! # How a Yukon-2 moves frames
//!
//! Not with descriptor rings that the card writes back into, but with three
//! lists of 8-byte "list elements": the receive list (buffers we give), the
//! transmit list (frames we give) — both read by a prefetch unit up to the
//! put index we write — and one **status list** the card writes: an
//! `OP_RXSTAT` per received frame, in the order of the receive buffers, and
//! `OP_TXINDEXLE` with how far the transmit list is done. Each element
//! carries an ownership bit; the driver clears the opcode of every status
//! element it took.
//!
//! # Bring-up (after Linux `sky2_probe`)
//!
//! 1. `sky2_init`: clocks on, software reset off, chip ID and revision
//!    (`yukon_nic::chip::identify` refuses Yukon-EC A1 and unknown IDs),
//!    PMD type (fibre refused), dual-port check, RAM buffer size;
//! 2. `sky2_reset`: ASF/firmware off, software reset, PCI and AER errors
//!    cleared, power on (core clock divider off, clock gating per chip,
//!    the advanced power registers of EC Ultra and later), GMAC link resets,
//!    MACsec bypass on Extreme/Supreme, PHY link-detect timer of the Optima
//!    family, timers off, Tx arbiter on, RAM interface timeouts, the status
//!    unit with its list and timers;
//! 3. port 0 (`sky2_hw_up`): `sky2_mac_init` (GPHY and GMAC reset, PHY power
//!    up, `sky2_phy_init` for copper auto-negotiation, MIB clear, Tx/Rx
//!    control, serial mode, our address, Rx/Tx MAC FIFOs), the RAM buffer
//!    split between receive and transmit, the BMUs and prefetch units, the
//!    receive list filled, truncation of over-long frames;
//! 4. interrupts: MSI proven with a software interrupt as Linux
//!    (`sky2_test_msi` — some boards lose MSI), else INTx (also tested), else
//!    polling;
//! 5. link: PHY status polled every 500 ms and on every PHY interrupt; on
//!    link up the pause result goes to `GMAC_CTRL`, the inter-packet gap to
//!    the serial mode, receive and transmit are enabled in `GM_GP_CTRL`; on
//!    link down they are disabled and auto-negotiation restarts.
//!
//! # What is not done
//!
//! The second port of dual-port cards (88E8062, SK-9E22: port 0 only),
//! fibre (SFP/1000BASE-X), jumbo frames, checksum/VLAN/TSO offloads, RSS,
//! Wake-on-LAN and suspend, the Optima "quick link" interrupt, the receive
//! hang watchdog (`sky2_rx_hung`).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use yukon_nic::chip::{self, Chip, ChipInfo, Refusal};
use yukon_nic::desc::{self, Rx, Status, TxTracker};
use yukon_nic::ids::{self, Model};
use yukon_nic::phy::{self, Link, Op, Smi};
use yukon_nic::regs::*;

use super::card::{Card, CardError, FRAME_MAX, Stats};
use crate::kprintln;
use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};

/// Receive buffers (2 KiB each; 64 when the DMA window is short).
const RX_BUFFERS: usize = 128;
const RX_BUFFERS_SMALL: usize = 64;
/// Receive list elements: two per buffer (ADDR64 + PACKET), never full.
const RX_LE: usize = 512;
/// Transmit buffers and list elements.
const TX_BUFFERS: usize = 64;
const TX_LE: usize = 256;
/// Status list elements: one per received frame plus transmit reports.
const STATUS_LE: usize = 1024;
const BUFFER: usize = 2048;
/// Receive buffer length given to the card (`sky2_get_rx_data_size`, MTU 1500).
const RX_DATA: u16 = desc::rx_data_size(1500) as u16;
const MTU: u32 = 1500;

const TAG: &str = "sky2";

/// Register window for the interrupt handler (zero — not set up).
static CARD: AtomicUsize = AtomicUsize::new(0);
/// Sources seen by the handler and not yet looked at by the driver.
static PENDING: AtomicU32 = AtomicU32::new(0);
/// The handler read `B0_Y2_SP_ISRC2`, which masks the interrupt until the
/// driver reads `B0_Y2_SP_LISR`.
static IN_ISR: AtomicBool = AtomicBool::new(false);
/// The software interrupt of the self-test arrived.
static SW_IRQ: AtomicBool = AtomicBool::new(false);
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
/// Index + 1 of the running card's model in `yukon_nic::ids::MODELS`.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Interrupt from the card: reading `B0_Y2_SP_ISRC2` both says why and
/// masks further interrupts; the network task does the work and unmasks.
pub fn on_interrupt() {
    let base = CARD.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let r = Regs(base);
    let status = r.r32(B0_Y2_SP_ISRC2);
    if status == 0 || status == u32::MAX {
        // Not ours (shared INTx) or the card is gone: re-arm and leave.
        r.w32(B0_Y2_SP_ICR, 2);
        return;
    }
    if status & Y2_IS_IRQ_SW != 0 {
        r.w8(B0_CTST, CS_CL_SW_IRQ);
        SW_IRQ.store(true, Ordering::Release);
    }
    PENDING.fetch_or(status, Ordering::AcqRel);
    IN_ISR.store(true, Ordering::Release);
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    super::on_interrupt();
}

#[derive(Debug)]
pub enum Sky2Error {
    NoCard,
    BadBar,
    MapFailed,
    /// The card answers all ones.
    Dead,
    Unsupported(Refusal),
    /// Fibre PHY (`B2_PMD_TYP` 'L', 'S' or 'P').
    Fibre(u8),
    NoMemory(DmaError),
}

impl core::fmt::Display for Sky2Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoCard => f.write_str("no Marvell Yukon-2 card on the bus"),
            Self::BadBar => f.write_str("BAR0 is not a memory window of 16 KiB or more"),
            Self::MapFailed => f.write_str("cannot map the register window"),
            Self::Dead => f.write_str("the card answers all ones"),
            Self::Unsupported(Refusal::UnknownChip(id)) => {
                write!(f, "chip ID {id:#04x} is not a Yukon-2 this driver knows")
            }
            Self::Unsupported(Refusal::EcA1) => {
                f.write_str("Yukon-EC revision A1 is not supported (Linux refuses it too)")
            }
            Self::Fibre(pmd) => write!(f, "fibre PHY (PMD type '{}'): only copper ports are driven", *pmd as char),
            Self::NoMemory(err) => write!(f, "cannot allocate the lists: {err}"),
        }
    }
}

/// The register window.
#[derive(Clone, Copy)]
struct Regs(usize);

impl Regs {
    fn r8(self, at: usize) -> u8 {
        // SAFETY: the offset is inside the mapped window (below `WINDOW`).
        unsafe { ((self.0 + at) as *const u8).read_volatile() }
    }
    fn r16(self, at: usize) -> u16 {
        // SAFETY: see `r8`.
        unsafe { ((self.0 + at) as *const u16).read_volatile() }
    }
    fn r32(self, at: usize) -> u32 {
        // SAFETY: see `r8`.
        unsafe { ((self.0 + at) as *const u32).read_volatile() }
    }
    fn w8(self, at: usize, v: u8) {
        // SAFETY: see `r8`.
        unsafe { ((self.0 + at) as *mut u8).write_volatile(v) }
    }
    fn w16(self, at: usize, v: u16) {
        // SAFETY: see `r8`.
        unsafe { ((self.0 + at) as *mut u16).write_volatile(v) }
    }
    fn w32(self, at: usize, v: u32) {
        // SAFETY: see `r8`.
        unsafe { ((self.0 + at) as *mut u32).write_volatile(v) }
    }
    /// The chip's PCI configuration space through the window (as Linux
    /// `sky2_pci_read32`: writes need `TST_CFG_WRITE_ON`).
    fn cfg32(self, reg: usize) -> u32 {
        self.r32(Y2_CFG_SPC + reg)
    }
    fn cfg_w32(self, reg: usize, v: u32) {
        self.w32(Y2_CFG_SPC + reg, v);
    }
    fn cfg16(self, reg: usize) -> u16 {
        self.r16(Y2_CFG_SPC + reg)
    }
    fn cfg_w16(self, reg: usize, v: u16) {
        self.w16(Y2_CFG_SPC + reg, v);
    }
    /// GMAC register of port 0.
    fn g16(self, reg: usize) -> u16 {
        self.r16(gmac(reg))
    }
    fn gw16(self, reg: usize, v: u16) {
        self.w16(gmac(reg), v);
    }
    /// GMAC register of any port (`SK_GMAC_REG`).
    fn gw16_port(self, port: usize, reg: usize, v: u16) {
        self.w16(BASE_GMAC_1 + port * 0x1000 + reg, v);
    }
    fn g16_port(self, port: usize, reg: usize) -> u16 {
        self.r16(BASE_GMAC_1 + port * 0x1000 + reg)
    }

    /// One PHY register write over SMI (`gm_phy_write`).
    fn phy_write(self, reg: u8, v: u16) -> bool {
        self.gw16(GM_SMI_DATA, v);
        self.gw16(GM_SMI_CTRL, phy::smi_write(reg));
        for _ in 0..1000 {
            match phy::smi_write_state(self.g16(GM_SMI_CTRL)) {
                Smi::Done => return true,
                Smi::IoError => return false,
                Smi::Busy => delay_us(10),
            }
        }
        false
    }

    /// One PHY register read over SMI (`__gm_phy_read`).
    fn phy_read(self, reg: u8) -> Option<u16> {
        self.gw16(GM_SMI_CTRL, phy::smi_read(reg));
        for _ in 0..1000 {
            match phy::smi_read_state(self.g16(GM_SMI_CTRL)) {
                Smi::Done => return Some(self.g16(GM_SMI_DATA)),
                Smi::IoError => return None,
                Smi::Busy => delay_us(10),
            }
        }
        None
    }

    /// Run a PHY sequence from `yukon_nic::phy`. `false` — an SMI access failed.
    fn phy_run(self, ops: &[Op]) -> bool {
        let mut ok = true;
        let mut page = 0u16;
        for op in ops {
            match *op {
                Op::Write(reg, v) => ok &= self.phy_write(reg, v),
                Op::Modify(reg, clear, set) => match self.phy_read(reg) {
                    Some(v) => ok &= self.phy_write(reg, (v & !clear) | set),
                    None => ok = false,
                },
                Op::SavePage => match self.phy_read(phy::PHY_MARV_EXT_ADR) {
                    Some(v) => page = v,
                    None => ok = false,
                },
                Op::RestorePage => ok &= self.phy_write(phy::PHY_MARV_EXT_ADR, page),
                Op::Gmac(reg, v) => self.gw16(reg, v),
            }
        }
        ok
    }

    fn wait(self, us: u64, ready: impl Fn(Self) -> bool) -> bool {
        let until = crate::time::uptime_ns().saturating_add(us * 1000);
        for _ in 0..50_000_000u32 {
            if ready(self) {
                return true;
            }
            if crate::time::uptime_ns() >= until {
                break;
            }
            core::hint::spin_loop();
        }
        ready(self)
    }
}

fn delay_us(us: u64) {
    let until = crate::time::uptime_ns().saturating_add(us * 1000);
    for _ in 0..50_000_000u32 {
        if crate::time::uptime_ns() >= until {
            return;
        }
        core::hint::spin_loop();
    }
}

// ---------------------------------------------------------------------------
// The card
// ---------------------------------------------------------------------------

pub struct Sky2 {
    regs: Regs,
    model: &'static Model,
    info: ChipInfo,
    mac_cfg: u8,
    device: Device,
    status_le: DmaBuffer,
    rx_le: DmaBuffer,
    tx_le: DmaBuffer,
    rx_pool: DmaBuffer,
    tx_pool: DmaBuffer,
    rx_count: usize,
    /// Next receive list element to fill.
    rx_put: u16,
    /// Buffer the next `OP_RXSTAT` belongs to.
    rx_next: usize,
    /// Next status element to look at.
    status_idx: usize,
    /// Status elements taken since the status interrupt was last cleared.
    status_taken: bool,
    tx_prod: u16,
    /// Upper address half the transmit list was last told (`OP_ADDR64`).
    tx_upper: u32,
    tx: TxTracker<TX_BUFFERS>,
    interrupts: bool,
    link: Option<Link>,
    link_checked_ns: u64,
    remote_fault_told: bool,
    overflows: u32,
    overflows_told: u32,
    mac: [u8; 6],
    stats: Stats,
}

// SAFETY: as `intel_gbe`/`r8169`: only its own DMA buffers and register
// window, used under the interface lock.
unsafe impl Send for Sky2 {}

impl Sky2 {
    /// Find a driven card and start it.
    ///
    /// # Safety
    ///
    /// The kernel runs on its own page tables, `root` is the live PCI bus.
    pub unsafe fn probe(root: &pci::Root) -> Result<Self, Sky2Error> {
        // SAFETY: contract of the function.
        let (device, model) = unsafe { find(root) }.ok_or(Sky2Error::NoCard)?;
        let bar = device.memory_bar(0).ok_or(Sky2Error::BadBar)?;
        if device.memory_bar_size(0).is_some_and(|size| (size as usize) < WINDOW) {
            return Err(Sky2Error::BadBar);
        }
        // Linux reads PCI_DEV_REG2 once through config space to catch a
        // card that does not answer.
        if device.config32(0x44) == u32::MAX {
            return Err(Sky2Error::Dead);
        }
        // SAFETY: the card does not know any list address yet.
        unsafe { device.enable_bus_master() };
        // SAFETY: contract of the function.
        let r = unsafe { map_window(bar, WINDOW) }?;

        // ---- sky2_init ----
        r.cfg_w32(PCI_DEV_REG3, 0);
        r.w8(B0_CTST, CS_RST_CLR);
        let chip_id = r.r8(B2_CHIP_ID);
        if chip_id == 0xff {
            return Err(Sky2Error::Dead);
        }
        let mac_cfg = r.r8(B2_MAC_CFG);
        let info = chip::identify(chip_id, mac_cfg).map_err(Sky2Error::Unsupported)?;
        let pmd = r.r8(B2_PMD_TYP);
        let ports = chip::ports(r.r8(B2_Y2_HW_RES), r.r8(B2_Y2_CLK_GATE));
        let ram_kb = u32::from(r.r8(B2_E_0)) * 4;
        kprintln!(
            "  {TAG:<12}: {} (Yukon-2 {} rev {}) at {} {:04x}:{:04x}, PMD type {:#04x}, RAM buffer {ram_kb} KiB, {ports} port(s)",
            model.chip,
            info.chip.name(),
            info.rev,
            device.address,
            device.vendor,
            device.device,
            pmd,
        );
        if chip::fibre_pmd(pmd) {
            return Err(Sky2Error::Fibre(pmd));
        }

        // Interrupts closed until `enable_interrupts`.
        r.w32(B0_IMSK, 0);
        let _ = r.r32(B0_IMSK);

        let status_le = dma::alloc(STATUS_LE * desc::LE_SIZE).map_err(Sky2Error::NoMemory)?;
        let rx_le = dma::alloc(RX_LE * desc::LE_SIZE).map_err(Sky2Error::NoMemory)?;
        let tx_le = dma::alloc(TX_LE * desc::LE_SIZE).map_err(Sky2Error::NoMemory)?;
        let (rx_pool, rx_count) = match dma::alloc(RX_BUFFERS * BUFFER) {
            Ok(pool) => (pool, RX_BUFFERS),
            Err(_) => (dma::alloc(RX_BUFFERS_SMALL * BUFFER).map_err(Sky2Error::NoMemory)?, RX_BUFFERS_SMALL),
        };
        let tx_pool = dma::alloc(TX_BUFFERS * BUFFER).map_err(Sky2Error::NoMemory)?;
        status_le.zero();
        rx_le.zero();
        tx_le.zero();

        let pcie = pcie_capability(&device);
        reset(r, &info, ports, pcie, status_le.phys().as_u64());

        let mac = read_mac(r);
        let mut card = Self {
            regs: r,
            model,
            info,
            mac_cfg,
            device,
            status_le,
            rx_le,
            tx_le,
            rx_pool,
            tx_pool,
            rx_count,
            rx_put: 0,
            rx_next: 0,
            status_idx: 0,
            status_taken: false,
            tx_prod: 0,
            tx_upper: 0,
            tx: TxTracker::new(TX_LE as u16, 0),
            interrupts: false,
            link: None,
            link_checked_ns: 0,
            remote_fault_told: false,
            overflows: 0,
            overflows_told: 0,
            mac,
            stats: Stats::default(),
        };
        card.hw_up(ram_kb, pcie.is_some());
        RUNNING.store(
            ids::MODELS.iter().position(|m| m.vendor == model.vendor && m.device == model.device).map_or(0, |i| i + 1),
            Ordering::Relaxed,
        );

        // SAFETY: the window is mapped, the card is running.
        card.interrupts = unsafe { card.enable_interrupts() };
        card.check_link(true);
        kprintln!(
            "  {TAG:<12}: started, address {}, link {}, {} receive buffers, {}",
            super::eth::Display(mac),
            describe(card.link),
            card.rx_count,
            if card.interrupts { "interrupts" } else { "polled" }
        );
        Ok(card)
    }

    #[must_use]
    pub const fn device_id(&self) -> u16 {
        self.device.device
    }

    #[must_use]
    pub const fn vendor_id(&self) -> u16 {
        self.device.vendor
    }

    #[must_use]
    pub const fn address(&self) -> pci::Address {
        self.device.address
    }

    #[must_use]
    pub fn link_up(&self) -> bool {
        self.link.is_some()
    }

    fn le_ptr(ring: &DmaBuffer, index: usize) -> *mut u64 {
        // SAFETY: the list holds `count * LE_SIZE` bytes, the index is in range.
        unsafe { ring.as_ptr::<u8>().add(index * desc::LE_SIZE).cast::<u64>() }
    }

    /// `sky2_hw_up` for port 0, then `sky2_rx_start`.
    fn hw_up(&mut self, ram_kb: u32, pcie: bool) {
        let r = self.regs;
        let chip = self.info.chip;
        let rev = self.info.rev;

        // tx_init: the first element sets the upper address half to 0.
        // SAFETY: element 0 is inside the transmit list.
        unsafe { Self::le_ptr(&self.tx_le, 0).write_volatile(desc::tx_upper(0)) };
        self.tx_prod = 1;
        self.tx_upper = 0;

        self.mac_init(ram_kb > 0);

        if ram_kb > 0 {
            let (rx_kb, tx_kb) = ram_split(ram_kb);
            ramset_queue(r, Q_R1, ramset(true, 0, rx_kb));
            ramset_queue(r, Q_XA1, ramset(false, rx_kb, tx_kb));
            // The synchronous queue stays off.
            r.w8(rb_addr(RB_CTRL, Q_XS1), RB_RST_SET);
        }

        qset(r, Q_XA1);
        if chip == Chip::Ex && rev == chip::EX_B0 {
            // From sk98lin, as Linux.
            r.w32(q_addr(Q_XA1, Q_TEST), F_TX_CHK_AUTO_OFF);
        }
        if chip == Chip::EcU && rev == chip::EC_U_A0 {
            r.w16(q_addr(Q_XA1, Q_AL), ECU_TXFF_LEV);
        }
        prefetch_init(r, Q_XA1, self.tx_le.phys().as_u64(), (TX_LE - 1) as u16);

        // No VLAN offloads.
        r.w32(RX_GMF_CTRL_T, RX_VLAN_STRIP_OFF);
        r.w32(TX_GMF_CTRL_T, TX_VLAN_TAG_OFF);

        // ---- sky2_rx_start ----
        qset(r, Q_R1);
        if pcie {
            // Lower watermark on PCI Express (better throughput, Linux).
            r.w32(q_addr(Q_R1, Q_WM), BMU_WM_PEX);
        }
        if chip == Chip::EcU && rev > chip::EC_U_A0 {
            r.w32(q_addr(Q_R1, Q_TEST), F_M_RX_RAM_DIS);
        }
        prefetch_init(r, Q_R1, self.rx_le.phys().as_u64(), (RX_LE - 1) as u16);
        if !self.info.flags.new_le {
            r.w32(q_addr(Q_R1, Q_CSR), BMU_DIS_RX_CHKSUM);
        }
        if !self.info.flags.rss_broken {
            if self.info.flags.new_le {
                r.w32(RSS_CFG, HASH_ALL);
            }
            r.w32(q_addr(Q_R1, Q_CSR), BMU_DIS_RX_RSS_HASH);
        }
        for slot in 0..self.rx_count {
            self.give_rx(slot);
        }
        match desc::rx_truncate_threshold(MTU) {
            Some(t) => {
                r.w16(RX_GMF_TR_THR, t);
                r.w32(RX_GMF_CTRL_T, RX_TRUNC_ON);
            }
            None => r.w32(RX_GMF_CTRL_T, RX_TRUNC_OFF),
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        r.w16(y2_qaddr(Q_R1, PREF_UNIT_PUT_IDX), self.rx_put);
        if matches!(chip, Chip::Ex | Chip::Supr) {
            // Do not flush non-ASF frames (must follow the BMU set-up).
            r.w32(RX_GMF_CTRL_T, RX_MACSEC_FLUSH_OFF);
        }
        if chip.id() >= Chip::Supr.id() {
            // IPv6 home address / routing header checksum fixes.
            r.w16(RX_GMF_FL_CTRL, RX_IPV6_SA_MOB_ENA | RX_IPV6_DA_MOB_ENA);
            r.w32(q_addr(Q_XA1, Q_TEST), TBMU_TEST_HOME_ADD_FIX_EN | TBMU_TEST_ROUTING_ADD_FIX_EN);
        }
    }

    /// `sky2_mac_init` for port 0 (with `sky2_phy_power_up`/`sky2_phy_init`).
    fn mac_init(&self, ram_buffer: bool) {
        let r = self.regs;
        let chip = self.info.chip;
        let rev = self.info.rev;
        r.w8(GPHY_CTRL, GPC_RST_SET);
        r.w8(GPHY_CTRL, GPC_RST_CLR);
        r.w8(GMAC_CTRL, GMC_RST_CLR);
        let _ = r.r16(GMAC_IRQ_SRC);
        // Tx underrun and Rx overrun only.
        r.w8(GMAC_IRQ_MSK, GMAC_DEF_MSK);

        self.phy_power_up();
        self.phy_init();

        // MIB counters cleared by reading them in clear mode.
        let reg = r.g16(GM_PHY_ADDR);
        r.gw16(GM_PHY_ADDR, reg | GM_PAR_MIB_CLR);
        for at in (GM_MIB_CNT_BASE..=GM_MIB_CNT_END).step_by(4) {
            let _ = r.g16(at);
        }
        r.gw16(GM_PHY_ADDR, reg);

        r.gw16(GM_TX_CTRL, GM_TX_CTRL_DEF);
        r.gw16(GM_RX_CTRL, GM_RXCR_UCF_ENA | GM_RXCR_CRC_DIS | GM_RXCR_MCF_ENA);
        r.gw16(GM_TX_FLOW_CTRL, 0xffff);
        r.gw16(GM_TX_PARAM, GM_TX_PARAM_DEF);
        let mut serial = DATA_BLIND_DEF_VAL | GM_SMOD_VLAN_ENA | IPG_DATA_DEF_1000;
        if chip == Chip::EcU && rev == chip::EC_U_B1 {
            serial |= GM_NEW_FLOW_CTRL;
        }
        r.gw16(GM_SERIAL_MODE, serial);

        // Our address for data (2) and for pause frames (1).
        set_address(r, GM_SRC_ADDR_2L, self.mac);
        set_address(r, GM_SRC_ADDR_1L, self.mac);
        // Every multicast (mDNS, LLMNR, WSD): the hash all ones, filtering on.
        for i in 0..4 {
            r.gw16(GM_MC_ADDR_H1 + i * 4, 0xffff);
        }
        // Counter overflows ignored.
        r.gw16(GM_TX_IRQ_MSK, 0);
        r.gw16(GM_RX_IRQ_MSK, 0);
        r.gw16(GM_TR_IRQ_MSK, 0);

        // Rx MAC FIFO.
        r.w8(RX_GMF_CTRL_T, GMF_RST_CLR);
        let mut rx_reg = GMF_OPER_ON | GMF_RX_F_FL_ON;
        if matches!(chip, Chip::Ex | Chip::FeP) {
            rx_reg |= GMF_RX_OVER_ON;
        }
        r.w32(RX_GMF_CTRL_T, rx_reg);
        // XL errata: flush mask cleared; others flush on any error.
        r.w16(RX_GMF_FL_MSK, if chip == Chip::Xl { 0 } else { GMR_FS_ANY_ERR as u16 });
        // 0xa (64 bytes) + 1 against the pause bug; a magic value on FE+ A0.
        let fe_plus_a0 = chip == Chip::FeP && rev == chip::FE2_A0;
        r.w16(RX_GMF_FL_THR, if fe_plus_a0 { 0x178 } else { RX_GMF_FL_THR_DEF + 1 });

        // Tx MAC FIFO.
        r.w8(TX_GMF_CTRL_T, GMF_RST_CLR);
        r.w16(TX_GMF_CTRL_T, GMF_OPER_ON as u16);
        if !ram_buffer {
            // Without a RAM buffer pause is handled at the MAC (bytes / 8).
            r.w16(RX_GMF_UP_THR, if fe_plus_a0 { 1568 / 8 } else { 1024 / 8 });
            r.w16(RX_GMF_LP_THR, 768 / 8);
            // sky2_set_tx_stfwd with a 1500-byte MTU: store and forward on.
            r.w32(TX_GMF_CTRL_T, TX_STFW_ENA);
        }
        if fe_plus_a0 {
            // No dynamic watermark.
            let ea = r.r16(TX_GMF_EA);
            r.w16(TX_GMF_EA, ea & !TX_DYN_WM_ENA);
        }
    }

    /// `sky2_phy_power_up` for port 0.
    fn phy_power_up(&self) {
        let r = self.regs;
        r.w8(B2_TST_CTRL1, TST_CFG_WRITE_ON);
        let mut reg1 = r.cfg32(PCI_DEV_REG1) & !PCI_Y2_PHY1_POWD;
        if self.info.chip == Chip::Xl && self.info.rev > chip::XL_A1 {
            reg1 |= PCI_Y2_PHY1_COMA;
        }
        r.cfg_w32(PCI_DEV_REG1, reg1);
        r.w8(B2_TST_CTRL1, TST_CFG_WRITE_OFF);
        let _ = r.cfg32(PCI_DEV_REG1);
        if self.info.chip == Chip::Fe {
            let _ = r.phy_write(phy::PHY_MARV_CTRL, phy::PHY_CT_ANE);
        } else if self.info.flags.adv_power_ctl {
            r.w8(GPHY_CTRL, GPC_RST_CLR);
        }
    }

    /// `sky2_phy_init`: copper, every speed, auto-negotiation with pause.
    fn phy_init(&self) {
        let r = self.regs;
        let id = (r.phy_read(phy::PHY_MARV_ID0), r.phy_read(phy::PHY_MARV_ID1));
        let ops = phy::init_ops(&self.info, self.mac_cfg);
        let ok = r.phy_run(ops.as_slice());
        match id {
            (Some(id0), Some(id1)) => kprintln!(
                "  {TAG:<12}: PHY {id0:04x}:{id1:04x}{}, auto-negotiation started ({})",
                if id0 == phy::PHY_MARV_ID0_VAL { " (Marvell)" } else { "" },
                if self.info.flags.gigabit { "10/100/1000" } else { "10/100" }
            ),
            _ => kprintln!("  {TAG:<12}: the PHY does not answer over SMI; the link is left to the hardware"),
        }
        if !ok {
            kprintln!("  {TAG:<12}: some PHY set-up writes timed out");
        }
    }

    /// Hand receive buffer `slot` (back) to the card: two list elements.
    fn give_rx(&mut self, slot: usize) {
        let phys = self.rx_pool.phys().as_u64() + (slot * BUFFER) as u64;
        let [hi, lo] = desc::rx_buffer(phys, RX_DATA);
        let first = usize::from(self.rx_put);
        let second = usize::from(desc::ring_next(self.rx_put, RX_LE as u16));
        // SAFETY: both elements are inside the receive list.
        unsafe {
            Self::le_ptr(&self.rx_le, first).write_volatile(hi);
            Self::le_ptr(&self.rx_le, second).write_volatile(lo);
        }
        self.rx_put = desc::ring_next(second as u16, RX_LE as u16);
    }

    /// The status element at the cursor, if the card wrote it.
    fn peek_status(&self) -> Option<Status> {
        // SAFETY: the index is inside the status list.
        let word = unsafe { Self::le_ptr(&self.status_le, self.status_idx).read_volatile() };
        desc::status(word)
    }

    /// Give the element at the cursor back (opcode cleared) and move on.
    fn take_status(&mut self) {
        // SAFETY: the index is inside the status list.
        unsafe { Self::le_ptr(&self.status_le, self.status_idx).write_volatile(0) };
        self.status_idx = (self.status_idx + 1) % STATUS_LE;
        self.status_taken = true;
    }

    /// Note how far the transmit list is done.
    fn tx_report(&mut self, st: &Status) {
        let (done, _) = desc::tx_done_index(st);
        if usize::from(done) < TX_LE {
            self.tx.complete(done);
        }
    }

    /// Take transmit reports at the head of the status list, stopping at the
    /// first received frame (it belongs to `receive`).
    fn reap_tx(&mut self) {
        while let Some(st) = self.peek_status() {
            if st.opcode == desc::OP_RXSTAT {
                break;
            }
            self.take_status();
            if st.opcode == desc::OP_TXINDEXLE {
                self.tx_report(&st);
            }
        }
    }

    /// MSI (proven by a software interrupt), else INTx (proven the same
    /// way), else polling. Leaves the card's interrupt mask set as Linux
    /// `sky2_setup_irq` + `sky2_open` do.
    ///
    /// # Safety
    ///
    /// The window is mapped, the card is running.
    unsafe fn enable_interrupts(&self) -> bool {
        let r = self.regs;
        let device = &self.device;
        if let Some(msi) = device.msi() {
            match crate::arch::interrupts::alloc_msi(on_interrupt) {
                Some((address, data)) => {
                    CARD.store(r.0, Ordering::Relaxed);
                    // SAFETY: contract of the function; the handler is installed.
                    unsafe { device.set_msi_vector(&msi, address, data) };
                    if self.interrupt_test() {
                        self.unmask();
                        kprintln!("  {TAG:<12}: MSI -> {address:#018x} data {data:#x}, frames arrive by interrupt");
                        return true;
                    }
                    kprintln!("  {TAG:<12}: no interrupt arrived over MSI (as on some boards Linux lists); trying INTx");
                    // MSI enable bit off (low byte of Message Control).
                    let control = device.config8(msi.capability + 2);
                    // SAFETY: Message Control of this card's MSI capability.
                    unsafe { device.write_config8(msi.capability + 2, control & !1) };
                    CARD.store(0, Ordering::Relaxed);
                }
                None => kprintln!("  {TAG:<12}: no MSI target on this machine; trying INTx"),
            }
        }
        CARD.store(r.0, Ordering::Relaxed);
        let Some(gsi) = crate::irq::routing::request(device, on_interrupt) else {
            CARD.store(0, Ordering::Relaxed);
            kprintln!("  {TAG:<12}: no MSI and no known interrupt line; frames will be polled for");
            return false;
        };
        if self.interrupt_test() {
            self.unmask();
            kprintln!("  {TAG:<12}: INTx on GSI {gsi}, frames arrive by interrupt");
            true
        } else {
            CARD.store(0, Ordering::Relaxed);
            kprintln!("  {TAG:<12}: no interrupt arrived on GSI {gsi}; frames will be polled for");
            false
        }
    }

    /// `sky2_test_msi`: raise the software interrupt and wait 100 ms for it.
    fn interrupt_test(&self) -> bool {
        let r = self.regs;
        SW_IRQ.store(false, Ordering::Release);
        r.w32(B0_IMSK, Y2_IS_IRQ_SW);
        r.w8(B0_CTST, CS_ST_SW_IRQ);
        let _ = r.r8(B0_CTST);
        let arrived = r.wait(100_000, |_| SW_IRQ.load(Ordering::Acquire));
        if !arrived {
            r.w8(B0_CTST, CS_CL_SW_IRQ);
        }
        r.w32(B0_IMSK, 0);
        let _ = r.r32(B0_IMSK);
        // The handler masked the interrupt by reading ISRC2: unmask.
        if IN_ISR.swap(false, Ordering::AcqRel) {
            let _ = r.r32(B0_Y2_SP_LISR);
        }
        PENDING.store(0, Ordering::Release);
        arrived
    }

    /// Chip errors, status unit and port 0 (PHY, MAC, list errors).
    fn unmask(&self) {
        let r = self.regs;
        r.w32(B0_IMSK, Y2_IS_BASE | Y2_IS_PORT_1);
        let _ = r.r32(B0_IMSK);
    }

    /// The status list is drained: errors, link, and unmask the interrupt.
    fn idle_housekeeping(&mut self) {
        let r = self.regs;
        if self.status_taken {
            // Fully processed status list: clear its interrupt (Linux).
            r.w32(STAT_CTRL, SC_STAT_CLR_IRQ);
            self.status_taken = false;
        }
        let now_ns = crate::time::uptime_ns();
        let tick = now_ns.saturating_sub(self.link_checked_ns) >= 500_000_000;
        let mut pending = PENDING.swap(0, Ordering::AcqRel);
        if !self.interrupts && tick {
            // Polled: look at the plain source register now and then.
            pending |= r.r32(B0_ISRC) & (Y2_IS_ERROR_1 | Y2_IS_IRQ_PHY1);
        }
        if pending & Y2_IS_ERROR_1 != 0 {
            self.error_interrupt(pending);
        }
        if pending & Y2_IS_IRQ_PHY1 != 0 || tick {
            self.link_checked_ns = now_ns;
            self.check_link(false);
        }
        if IN_ISR.swap(false, Ordering::AcqRel) {
            // Leave the ISR: the card may interrupt again.
            let _ = r.r32(B0_Y2_SP_LISR);
        }
        if self.overflows > self.overflows_told
            && (self.overflows_told == 0 || self.overflows >= self.overflows_told.saturating_mul(10))
        {
            self.overflows_told = self.overflows;
            kprintln!(
                "  {TAG:<12}: receive FIFO overran {} time(s) ({} buffers, {}, {} interrupts)",
                self.overflows,
                self.rx_count,
                if self.interrupts { "interrupts" } else { "polled" },
                INTERRUPTS.load(Ordering::Relaxed)
            );
        }
    }

    /// `sky2_err_intr` for port 0.
    fn error_interrupt(&mut self, status: u32) {
        let r = self.regs;
        if status & Y2_IS_HW_ERR != 0 {
            let hw = r.r32(B0_HWE_ISRC) & r.r32(B0_HWE_IMSK);
            if hw & Y2_IS_TIST_OV != 0 {
                r.w8(GMAC_TI_ST_CTRL, GMT_ST_CLR_IRQ);
            }
            if hw & (Y2_IS_MST_ERR | Y2_IS_IRQ_STAT) != 0 {
                r.w8(B2_TST_CTRL1, TST_CFG_WRITE_ON);
                let pci_err = r.cfg16(PCI_STATUS);
                kprintln!("  {TAG:<12}: PCI hardware error, status {pci_err:#06x}");
                r.cfg_w16(PCI_STATUS, pci_err | PCI_STATUS_ERROR_BITS);
                r.w8(B2_TST_CTRL1, TST_CFG_WRITE_OFF);
            }
            if hw & Y2_IS_PCI_EXP != 0 {
                r.w8(B2_TST_CTRL1, TST_CFG_WRITE_ON);
                let err = r.r32(Y2_CFG_AER + PCI_ERR_UNCOR_STATUS);
                r.w32(Y2_CFG_AER + PCI_ERR_UNCOR_STATUS, u32::MAX);
                kprintln!("  {TAG:<12}: PCI Express uncorrectable error {err:#010x}");
                let _ = r.r32(Y2_CFG_AER + PCI_ERR_UNCOR_STATUS);
                r.w8(B2_TST_CTRL1, TST_CFG_WRITE_OFF);
            }
            if hw & Y2_HWE_L1_MASK != 0 {
                kprintln!("  {TAG:<12}: hardware error {hw:#010x} (parity / segmentation)");
                if hw & Y2_IS_PAR_RD1 != 0 {
                    r.w16(ram_buffer(0, B3_RI_CTRL), RI_CLR_RD_PERR);
                }
                if hw & Y2_IS_PAR_WR1 != 0 {
                    r.w16(ram_buffer(0, B3_RI_CTRL), RI_CLR_WR_PERR);
                }
                if hw & Y2_IS_PAR_MAC1 != 0 {
                    r.w8(TX_GMF_CTRL_T, GMF_CLI_TX_PE);
                }
                if hw & Y2_IS_PAR_RX1 != 0 {
                    r.w32(q_addr(Q_R1, Q_CSR), BMU_CLR_IRQ_PAR);
                }
                if hw & Y2_IS_TCP_TXA1 != 0 {
                    r.w32(q_addr(Q_XA1, Q_CSR), BMU_CLR_IRQ_TCP);
                }
            }
        }
        if status & Y2_IS_IRQ_MAC1 != 0 {
            let mac = r.r8(GMAC_IRQ_SRC);
            if mac & GM_IS_RX_FF_OR != 0 {
                self.overflows += 1;
                r.w8(RX_GMF_CTRL_T, GMF_CLI_RX_FO);
            }
            if mac & GM_IS_TX_FF_UR != 0 {
                r.w8(TX_GMF_CTRL_T, GMF_CLI_TX_FU);
            }
        }
        for (bit, queue, name) in [(Y2_IS_CHK_RX1, Q_R1, "receive"), (Y2_IS_CHK_TXA1, Q_XA1, "transmit")] {
            if status & bit != 0 {
                kprintln!(
                    "  {TAG:<12}: {name} list element error, get {} put {}",
                    r.r16(y2_qaddr(queue, PREF_UNIT_GET_IDX)),
                    r.r16(y2_qaddr(queue, PREF_UNIT_PUT_IDX))
                );
                r.w32(q_addr(queue, Q_CSR), BMU_CLR_IRQ_CHK);
            }
        }
    }

    /// Read the PHY status and follow it (`sky2_phy_intr`, `sky2_link_up`,
    /// `sky2_link_down`, `sky2_autoneg_done`). `quiet`: the first look at
    /// probe time, logged by the caller.
    fn check_link(&mut self, quiet: bool) {
        let r = self.regs;
        // Reading the interrupt status clears the PHY's interrupt.
        let _ = r.phy_read(phy::PHY_MARV_INT_STAT);
        let Some(aux) = r.phy_read(phy::PHY_MARV_PHY_STAT) else { return };
        let now = phy::link(aux, self.info.flags.gigabit);
        if now == self.link {
            return;
        }
        match now {
            Some(link) => {
                let advert = r.phy_read(phy::PHY_MARV_AUNE_ADV).unwrap_or(0);
                let lpa = r.phy_read(phy::PHY_MARV_AUNE_LP).unwrap_or(0);
                if lpa & phy::PHY_M_AN_RF != 0 {
                    if !self.remote_fault_told {
                        self.remote_fault_told = true;
                        kprintln!("  {TAG:<12}: the link partner reports a remote fault; link held down");
                    }
                    return;
                }
                self.remote_fault_told = false;
                let flow = phy::flow(advert, lpa, link, self.info.chip);
                r.w8(GMAC_CTRL, if flow.pause_on() { GMC_PAUSE_ON } else { GMC_PAUSE_OFF });
                let serial = r.g16(GM_SERIAL_MODE);
                r.gw16(GM_SERIAL_MODE, phy::serial_mode_ipg(serial, link.mbps));
                let ctrl = r.g16(GM_GP_CTRL);
                r.gw16(GM_GP_CTRL, ctrl | GM_GPCR_RX_ENA | GM_GPCR_TX_ENA);
                let _ = r.phy_write(phy::PHY_MARV_INT_MASK, phy::PHY_M_DEF_MSK);
                r.w8(LNK_LED_REG, LINKLED_ON | LINKLED_BLINK_OFF | LINKLED_LINKSYNC_OFF);
                self.link = Some(link);
                if !quiet {
                    kprintln!("  {TAG:<12}: link {}, flow control {}", describe(self.link), flow.name());
                }
            }
            None => {
                let _ = r.phy_write(phy::PHY_MARV_INT_MASK, 0);
                let ctrl = r.g16(GM_GP_CTRL);
                r.gw16(GM_GP_CTRL, ctrl & !(GM_GPCR_RX_ENA | GM_GPCR_TX_ENA));
                r.w8(LNK_LED_REG, LINKLED_OFF);
                self.link = None;
                if !quiet {
                    kprintln!("  {TAG:<12}: link down (GM_GP_STAT {:#06x})", r.g16(GM_GP_STAT));
                }
                // Linux renegotiates from scratch.
                self.phy_init();
            }
        }
    }
}

impl Card for Sky2 {
    fn name(&self) -> &'static str {
        TAG
    }

    fn link(&self) -> Option<(bool, u32)> {
        Some(match self.link {
            Some(link) => (true, link.mbps),
            None => (false, 0),
        })
    }

    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn interrupts(&self) -> bool {
        self.interrupts
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), CardError> {
        if frame.len() > FRAME_MAX {
            self.stats.tx_dropped += 1;
            return Err(CardError::TooLong(frame.len()));
        }
        let room = |s: &Self| {
            s.tx.has_room() && usize::from(desc::ring_distance(s.tx.cons(), s.tx_prod, TX_LE as u16)) + 3 < TX_LE
        };
        if !room(self) {
            self.reap_tx();
            if !room(self) {
                self.stats.tx_dropped += 1;
                return Err(CardError::Busy);
            }
        }
        let index = self.tx.next_buffer();
        // SAFETY: the pool holds `TX_BUFFERS * BUFFER` bytes; the length is checked.
        unsafe {
            let buffer = self.tx_pool.as_ptr::<u8>().add(index * BUFFER);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
        }
        let phys = self.tx_pool.phys().as_u64() + (index * BUFFER) as u64;
        let upper = (phys >> 32) as u32;
        if upper != self.tx_upper {
            // SAFETY: the element is inside the transmit list; the card reads
            // it only after the put index moves.
            unsafe { Self::le_ptr(&self.tx_le, usize::from(self.tx_prod)).write_volatile(desc::tx_upper(upper)) };
            self.tx_prod = desc::ring_next(self.tx_prod, TX_LE as u16);
            self.tx_upper = upper;
        }
        // SAFETY: as above.
        unsafe {
            Self::le_ptr(&self.tx_le, usize::from(self.tx_prod)).write_volatile(desc::tx_packet(phys as u32, frame.len() as u16));
        }
        self.tx_prod = desc::ring_next(self.tx_prod, TX_LE as u16);
        self.tx.push(self.tx_prod);
        core::sync::atomic::fence(Ordering::SeqCst);
        self.regs.w16(y2_qaddr(Q_XA1, PREF_UNIT_PUT_IDX), self.tx_prod);
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        loop {
            let Some(st) = self.peek_status() else {
                self.idle_housekeeping();
                return None;
            };
            core::sync::atomic::fence(Ordering::SeqCst);
            self.take_status();
            match st.opcode {
                desc::OP_RXSTAT if st.css & desc::CSS_LINK_BIT == 0 => {
                    let slot = self.rx_next;
                    self.rx_next = (slot + 1) % self.rx_count;
                    let fe_plus_a0 = self.info.chip == Chip::FeP && self.info.rev == chip::FE2_A0;
                    let taken = match desc::rx_verdict(st.status, st.length, fe_plus_a0) {
                        Rx::Frame(length) if length <= FRAME_MAX && length >= 14 => {
                            // SAFETY: the buffer is allocated, the length checked.
                            unsafe {
                                let buffer = self.rx_pool.as_ptr::<u8>().add(slot * BUFFER);
                                core::ptr::copy_nonoverlapping(buffer, frame.as_mut_ptr(), length);
                            }
                            self.stats.rx_frames += 1;
                            self.stats.rx_bytes += length as u64;
                            Some(length)
                        }
                        Rx::Skip => None,
                        _ => {
                            self.stats.rx_dropped += 1;
                            None
                        }
                    };
                    self.give_rx(slot);
                    core::sync::atomic::fence(Ordering::SeqCst);
                    self.regs.w16(y2_qaddr(Q_R1, PREF_UNIT_PUT_IDX), self.rx_put);
                    if taken.is_some() {
                        return taken;
                    }
                }
                desc::OP_TXINDEXLE => self.tx_report(&st),
                // Checksum, VLAN, hash, timestamp elements: offloads are off.
                _ => {}
            }
        }
    }

    fn stats(&self) -> Stats {
        self.stats
    }
}

// ---------------------------------------------------------------------------
// Bring-up steps
// ---------------------------------------------------------------------------

/// The first driven card on the bus.
///
/// # Safety
///
/// As [`pci::for_each`].
unsafe fn find(root: &pci::Root) -> Option<(Device, &'static Model)> {
    let mut found = None;
    // SAFETY: contract of the function.
    unsafe {
        pci::for_each(root, |device| {
            if let Some(model) = ids::lookup(device.vendor, device.device).filter(|m| m.driven) {
                found = Some((*device, model));
                return false;
            }
            true
        });
    }
    found
}

/// Offset of the PCI Express capability, if the card has one.
fn pcie_capability(device: &Device) -> Option<usize> {
    let mut express = None;
    device.for_each_capability(|id, at| {
        if id == 0x10 {
            express = Some(at);
            return false;
        }
        true
    });
    express
}

/// `sky2_power_on`.
fn power_on(r: Regs, info: &ChipInfo) {
    // Power from VCC (work-around for the VAUX problem).
    r.w8(B0_POWER_CTRL, PC_VAUX_ENA | PC_VCC_ENA | PC_VAUX_OFF | PC_VCC_ON);
    // Core clock division off.
    r.w32(B2_Y2_CLK_CTRL, Y2_CLK_DIV_DIS);
    // Clock gating: on XL after A1 the enable bits are inverted.
    let gate = if info.chip == Chip::Xl && info.rev > chip::XL_A1 { Y2_CLK_GATE_ALL_DIS } else { 0 };
    r.w8(B2_Y2_CLK_GATE, gate);
    if info.flags.adv_power_ctl {
        r.cfg_w32(PCI_DEV_REG3, 0);
        let reg4 = r.cfg32(PCI_DEV_REG4) & P_ASPM_CONTROL_MSK;
        r.cfg_w32(PCI_DEV_REG4, reg4);
        let reg5 = r.cfg32(PCI_DEV_REG5) & P_CTL_TIM_VMAIN_AV_MSK;
        r.cfg_w32(PCI_DEV_REG5, reg5);
        r.cfg_w32(PCI_CFG_REG_1, 0);
        r.w16(B0_CTST, Y2_HW_WOL_ON);
        // Device erratum 4.107 on Ultra and Extreme.
        let gpio = r.r32(B2_GP_IO) | GLB_GPIO_STAT_RACE_DIS;
        r.w32(B2_GP_IO, gpio);
        let _ = r.r32(B2_GP_IO);
    }
    // "Driver loaded" LED.
    r.w16(B0_CTST, Y2_LED_STAT_ON);
}

/// `sky2_reset`: the whole chip and the status unit.
fn reset(r: Regs, info: &ChipInfo, ports: usize, pcie: Option<usize>, status_phys: u64) {
    let chip = info.chip;
    // ASF (management firmware) off.
    if matches!(chip, Chip::Ex | Chip::Supr) {
        r.w32(CPU_WDOG, 0);
        let ccsr = r.r16(HCU_CCSR)
            & !(HCU_CCSR_AHB_RST | HCU_CCSR_CPU_RST_MODE | HCU_CCSR_UC_STATE_MSK | HCU_CCSR_CPU_CLK_DIVIDE_MSK);
        r.w16(HCU_CCSR, ccsr);
        r.w32(CPU_WDOG, 0);
    } else {
        r.w8(B28_Y2_ASF_STAT_CMD, Y2_ASF_RESET);
    }
    r.w16(B0_CTST, Y2_ASF_DISABLE);

    // Software reset.
    r.w8(B0_CTST, CS_RST_SET);
    r.w8(B0_CTST, CS_RST_CLR);

    // PCI errors cleared (config writes allowed for a while).
    r.w8(B2_TST_CTRL1, TST_CFG_WRITE_ON);
    let status = r.cfg16(PCI_STATUS) | PCI_STATUS_ERROR_BITS;
    r.cfg_w16(PCI_STATUS, status);
    r.w8(B0_CTST, CS_MRST_CLR);
    let mut hwe_mask = Y2_HWE_ALL_MASK;
    if pcie.is_some() {
        r.w32(Y2_CFG_AER + PCI_ERR_UNCOR_STATUS, u32::MAX);
        if r.r32(B0_HWE_ISRC) & Y2_IS_PCI_EXP != 0 {
            kprintln!("  {TAG:<12}: ignoring a stuck PCI Express error report bit");
        } else {
            hwe_mask |= Y2_IS_PCI_EXP;
        }
    }
    power_on(r, info);
    r.w8(B2_TST_CTRL1, TST_CFG_WRITE_OFF);

    for port in 0..ports {
        r.w8(sk_reg(port, GMAC_LINK_CTRL), GMLC_RST_SET);
        r.w8(sk_reg(port, GMAC_LINK_CTRL), GMLC_RST_CLR);
        if matches!(chip, Chip::Ex | Chip::Supr) {
            r.w16(sk_reg(port, GMAC_CTRL), GMC_BYP_MACSECRX_ON | GMC_BYP_MACSECTX_ON | GMC_BYP_RETR_ON);
        }
    }
    if chip == Chip::Supr && info.rev > chip::SU_B0 {
        // MACsec clock gating.
        r.cfg_w32(PCI_DEV_REG3, P_CLK_MACSEC_DIS);
    }
    if chip.optima() {
        let timer: u16 = if chip == Chip::Opt && info.rev == 0 {
            // PCI-E PHY power down off (PEX PHY reg 0x80 bit 7); link detect 1.1 s.
            r.w32(Y2_PEX_PHY_DATA, (0x80 << 16) | (1 << 7));
            10
        } else {
            // Link detect 0.4 s.
            3
        };
        let reg4 = (timer << PSM_CONFIG_REG4_TIMER_PHY_LINK_DETECT_BASE) | PSM_CONFIG_REG4_RST_PHY_LINK_DETECT;
        r.w8(B2_TST_CTRL1, TST_CFG_WRITE_ON);
        r.cfg_w16(PSM_CONFIG_REG4, reg4);
        // PSMv2 ran before: restore the PCIe Link Control from its copy.
        let saved = r.cfg16(PSM_CONFIG_REG3);
        if saved & 0x3 != 0 {
            if let Some(cap) = pcie {
                r.cfg_w16(cap + 0x10, saved);
            }
        }
        if chip == Chip::Prm && info.rev == chip::PRM_A0 {
            // PHY interrupt low active.
            let gphy = r.r16(GPHY_CTRL);
            r.w16(GPHY_CTRL, gphy | GPC_INTPOL);
            let ldo = r.cfg16(PCI_LDO_CTRL);
            r.cfg_w16(PCI_LDO_CTRL, ldo | PHY_M_UNDOC1);
        }
        r.w8(B2_TST_CTRL1, TST_CFG_WRITE_OFF);
        // PEX power management back on (PEX PHY debug reg 8, bit 12 clear).
        r.w32(Y2_PEX_PHY_DATA, PEX_DB_ACCESS | (0x08 << 16));
    }

    // I2C interrupt noise, unused timers, descriptor polling, timestamps.
    r.w32(B2_I2C_IRQ, 1);
    r.w8(B2_TI_CTRL, TIM_STOP);
    r.w8(B2_TI_CTRL, TIM_CLR_IRQ);
    r.w32(B28_DPT_CTRL, DPT_STOP);
    r.w8(GMAC_TI_ST_CTRL, GMT_ST_STOP);
    r.w8(GMAC_TI_ST_CTRL, GMT_ST_CLR_IRQ);

    for port in 0..ports {
        r.w8(sk_reg(port, TXA_CTRL), TXA_ENA_ARB);
    }
    // RAM interface: reset off and the 12 timeouts.
    for port in 0..ports {
        r.w8(ram_buffer(port, B3_RI_CTRL), RI_RST_CLR);
        for i in 0..12 {
            r.w8(ram_buffer(port, B3_RI_WTO_R1 + i), SK_RI_TO_53);
        }
    }
    r.w32(B0_HWE_IMSK, hwe_mask);

    // sky2_gmac_reset per port.
    for port in 0..ports {
        r.w8(sk_reg(port, GMAC_IRQ_MSK), 0);
        for i in 0..4 {
            r.gw16_port(port, GM_MC_ADDR_H1 + i * 4, 0);
        }
        let rx = r.g16_port(port, GM_RX_CTRL) | GM_RXCR_UCF_ENA | GM_RXCR_MCF_ENA;
        r.gw16_port(port, GM_RX_CTRL, rx);
    }

    // Status unit.
    r.w32(STAT_CTRL, SC_STAT_RST_SET);
    r.w32(STAT_CTRL, SC_STAT_RST_CLR);
    r.w32(STAT_LIST_ADDR_LO, status_phys as u32);
    r.w32(STAT_LIST_ADDR_HI, (status_phys >> 32) as u32);
    r.w16(STAT_LAST_IDX, (STATUS_LE - 1) as u16);
    r.w16(STAT_TX_IDX_TH, 10);
    r.w8(STAT_FIFO_WM, 16);
    r.w8(STAT_FIFO_ISR_WM, if chip == Chip::Xl && info.rev == 0 { 4 } else { 16 });
    r.w32(STAT_TX_TIMER_INI, chip.us_to_clk(1000));
    r.w32(STAT_ISR_TIMER_INI, chip.us_to_clk(20));
    r.w32(STAT_LEV_TIMER_INI, chip.us_to_clk(100));
    r.w32(STAT_CTRL, SC_STAT_OP_ON);
    r.w8(STAT_TX_TIMER_CTRL, TIM_START);
    r.w8(STAT_LEV_TIMER_CTRL, TIM_START);
    r.w8(STAT_ISR_TIMER_CTRL, TIM_START);
}

/// `sky2_qset`: a queue's BMU out of reset and running.
fn qset(r: Regs, queue: usize) {
    r.w32(q_addr(queue, Q_CSR), BMU_CLR_RESET);
    r.w32(q_addr(queue, Q_CSR), BMU_OPER_INIT);
    r.w32(q_addr(queue, Q_CSR), BMU_FIFO_OP_ON);
    r.w32(q_addr(queue, Q_WM), BMU_WM_DEFAULT);
}

/// `sky2_prefetch_init`: the list a prefetch unit reads.
fn prefetch_init(r: Regs, queue: usize, addr: u64, last: u16) {
    r.w32(y2_qaddr(queue, PREF_UNIT_CTRL), PREF_UNIT_RST_SET);
    r.w32(y2_qaddr(queue, PREF_UNIT_CTRL), PREF_UNIT_RST_CLR);
    r.w32(y2_qaddr(queue, PREF_UNIT_ADDR_HI), (addr >> 32) as u32);
    r.w32(y2_qaddr(queue, PREF_UNIT_ADDR_LO), addr as u32);
    r.w16(y2_qaddr(queue, PREF_UNIT_LAST_IDX), last);
    r.w32(y2_qaddr(queue, PREF_UNIT_CTRL), PREF_UNIT_OP_ON);
    let _ = r.r32(y2_qaddr(queue, PREF_UNIT_CTRL));
}

/// `sky2_ramset`: a queue's share of the RAM buffer.
fn ramset_queue(r: Regs, queue: usize, set: RamSet) {
    r.w8(rb_addr(RB_CTRL, queue), RB_RST_CLR);
    r.w32(rb_addr(RB_START, queue), set.start);
    r.w32(rb_addr(RB_END, queue), set.end);
    r.w32(rb_addr(RB_WP, queue), set.start);
    r.w32(rb_addr(RB_RP, queue), set.start);
    match set.rx {
        Some((uthp, lthp, utpp, ltpp)) => {
            r.w32(rb_addr(RB_RX_UTHP, queue), uthp);
            r.w32(rb_addr(RB_RX_LTHP, queue), lthp);
            r.w32(rb_addr(RB_RX_UTPP, queue), utpp);
            r.w32(rb_addr(RB_RX_LTPP, queue), ltpp);
        }
        // Store and forward on transmit: the Tx FIFO is only 1 KiB.
        None => r.w8(rb_addr(RB_CTRL, queue), RB_ENA_STFWD),
    }
    r.w8(rb_addr(RB_CTRL, queue), RB_ENA_OP_MD);
    let _ = r.r8(rb_addr(RB_CTRL, queue));
}

/// Three 16-bit GMAC registers from an address (`gma_set_addr`).
fn set_address(r: Regs, reg: usize, mac: [u8; 6]) {
    for i in 0..3 {
        r.gw16(reg + i * 4, u16::from_le_bytes([mac[i * 2], mac[i * 2 + 1]]));
    }
}

/// The factory address the EEPROM loader put into `B2_MAC_1`, else a local one.
fn read_mac(r: Regs) -> [u8; 6] {
    let mut mac = [0u8; 6];
    for (i, byte) in mac.iter_mut().enumerate() {
        *byte = r.r8(B2_MAC_1 + i);
    }
    if mac != [0; 6] && mac != [0xFF; 6] && mac[0] & 1 == 0 {
        return mac;
    }
    let seed = crate::time::uptime_ns().to_le_bytes();
    kprintln!("  {TAG:<12}: no factory address in B2_MAC_1, using a local one");
    [0x02, 0x80, seed[0], seed[1], seed[2], seed[3]]
}

/// Map the register window.
///
/// # Safety
///
/// The kernel runs on its own page tables.
unsafe fn map_window(phys: PhysAddr, size: usize) -> Result<Regs, Sky2Error> {
    let virt: VirtAddr = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: contract of the function; device registers need `DEVICE`.
    unsafe { crate::arch::map_active(virt, phys, size, flags) }.map_err(|_| Sky2Error::MapFailed)?;
    Ok(Regs(virt.as_usize()))
}

fn describe(link: Option<Link>) -> alloc::string::String {
    match link {
        Some(link) => alloc::format!("{}M, {} duplex", link.mbps, if link.full_duplex { "full" } else { "half" }),
        None => alloc::string::String::from("down"),
    }
}

/// Find, start and claim a Yukon-2 for the network stack. `None` when there
/// is none or it did not come up (said in the log).
///
/// # Safety
///
/// The kernel runs on its own page tables, `root` is the live PCI bus.
pub unsafe fn probe_card(root: &pci::Root) -> Option<alloc::boxed::Box<dyn Card>> {
    // SAFETY: contract of the function.
    match unsafe { Sky2::probe(root) } {
        Ok(card) => {
            crate::devices::claim(card.address(), TAG);
            if !card.link_up() {
                kprintln!(
                    "  network     : sky2 {:04x}:{:04x}: no link on the wire yet",
                    card.vendor_id(),
                    card.device_id()
                );
            }
            Some(alloc::boxed::Box::new(card))
        }
        Err(Sky2Error::NoCard) => None,
        Err(err) => {
            kprintln!("  network     : the Marvell card did not come up: {err}");
            None
        }
    }
}

/// What Windows calls the running card, for «Сетевые подключения».
#[must_use]
pub fn product(driver: &str) -> Option<&'static str> {
    if driver != TAG {
        return None;
    }
    match RUNNING.load(Ordering::Relaxed) {
        0 => Some("Marvell Yukon PCI-E Ethernet Controller"),
        i => ids::MODELS.get(i - 1).map(|m| m.product),
    }
}
