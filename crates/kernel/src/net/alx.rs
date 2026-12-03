//! Qualcomm Atheros AR8161/AR8162/AR8171/AR8172 and the Killer
//! E2200/E2400/E2500 (`alx`) — 03.12.2026. The wired LAN of gaming boards
//! and laptops of 2012–2020 (MSI, Gigabyte, Alienware, Acer Predator, ASUS
//! ROG); the Killer cards are AR8171 silicon with their own IDs.
//!
//! As with `intel_gbe` and `r8169`, every number lives in the host-tested
//! crate `atheros-nic` (`atheros_nic::alx`: register map, revisions, MDIO
//! words, PHY values, MAC/queue words, descriptors with a ring model); here
//! are the register accesses and their order. QEMU has no card of this
//! family: this file runs only on hardware, so each stage says in the log
//! what it did.
//!
//! # Bring-up (Linux `alx_probe` + `__alx_open`)
//!
//! 1. `alx_reset_pcie`: memory + bus master, INTx-disable cleared, WoL off,
//!    D3 PLL-off off, two PCIe error bits masked, 25 MHz wake clock, the
//!    card's own ASPM word (`PMCTRL`) — L1 as Linux, **L0s off** (Linux
//!    allows it; it is the usual source of stalls on these cards and the
//!    saving is nil on a desktop);
//! 2. PHY already configured by an earlier driver (the `ALX_DRV` marker and
//!    debug-address 0x3F)? Then it is left alone, as Linux does on a warm
//!    reboot; else `alx_reset_phy`: DSP reset, analog values, EEE off, link
//!    patch for one early AR8161 board, link interrupts;
//! 3. `alx_reset_mac`: interrupts off, queues and MAC stopped, the RFD
//!    producer work-around, `DMA_MAC_RST` (L0s/L1 off around it on rev A with
//!    CR), oscillator reset, SerDes clock slow-down;
//! 4. `alx_setup_speed_duplex` (when the PHY was reset): 10/100 half+full,
//!    1000 full on gigabit cards, pause, auto-negotiation restarted;
//! 5. the factory address: `STAD` registers, else eFuse (OTP) reload, else
//!    EEPROM/flash reload, else a local one;
//! 6. `alx_configure_basic`, RSS off, every multicast group; rings (one TX
//!    queue of 64, one RX queue of 256 × 2 KiB, RFD/RRD), interrupts (MSI,
//!    else MSI-X vector 0, else INTx, else polling);
//! 7. link from the PHY (`BMSR` twice, specific status), on change
//!    `alx_post_phy_link` (long-cable thresholds on rev A/B0) and
//!    `alx_start_mac`; link down = full MAC reset and ring restart, as Linux.
//!
//! # Not done
//!
//! Checksum/TSO offloads, VLAN, jumbo frames, several queues/RSS, Wake-on-LAN
//! and suspend, the hardware statistics counters, the Killer "network
//! manager" prioritisation (a Windows service, not the card).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use atheros_nic::alx::{self as hw, Link, MacSource, PhyOp, Rx};
use atheros_nic::ids::{self, Driver, Model};

use super::card::{Card, CardError, FRAME_MAX, Stats};
use crate::kprintln;
use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};

/// Transmit descriptors.
const TX_RING: usize = 64;
/// Receive descriptors: 256 × 2 KiB, 64 when the DMA window is short.
const RX_RING: usize = 256;
const RX_RING_SMALL: usize = 64;
/// Bytes per buffer (the card is told [`hw::RX_BUF_SIZE`] = 1544).
const BUFFER: usize = 2048;
/// PCI Express capability and its Device Control register.
const CAP_EXPRESS: u8 = 0x10;
const PCIE_DEVCTL: usize = 0x08;

/// Register window for the interrupt handler (zero — not set up).
static CARD: AtomicUsize = AtomicUsize::new(0);
/// INTx: the line may be shared, look before claiming.
static INTX: AtomicBool = AtomicBool::new(false);
/// The interrupt mask in force (`alx->int_mask`): the PHY bit leaves it in
/// the handler and comes back after the link check, as Linux.
static INT_MASK: AtomicU32 = AtomicU32::new(0);
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static LINK_EVENTS: AtomicU32 = AtomicU32::new(0);
static ALERTS: AtomicU32 = AtomicU32::new(0);
static FATALS: AtomicU32 = AtomicU32::new(0);
/// Index + 1 of the running card's model in `atheros_nic::ids::MODELS`.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Interrupt from the card (MSI, MSI-X vector 0 or INTx): acknowledge with
/// the "level-1 switch" held (`ISR | ISR_DIS`), note what it was, release,
/// wake the network task.
pub fn on_interrupt() {
    let base = CARD.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let r = Regs(base);
    let isr = r.r32(hw::ISR);
    let mask = INT_MASK.load(Ordering::Relaxed);
    if isr == u32::MAX {
        return;
    }
    if INTX.load(Ordering::Relaxed) && (isr & hw::ISR_DIS != 0 || isr & mask == 0) {
        return;
    }
    r.w32(hw::ISR, isr | hw::ISR_DIS);
    let causes = isr & mask;
    if causes & hw::ISR_PHY != 0 {
        // The PHY keeps its line up until `MII_ISR` is read; that is the
        // network task's job, so the bit is masked until then.
        let without = mask & !hw::ISR_PHY;
        INT_MASK.store(without, Ordering::Relaxed);
        r.w32(hw::IMR, without);
        LINK_EVENTS.fetch_add(1, Ordering::Relaxed);
    }
    if causes & hw::ISR_FATAL != 0 {
        FATALS.fetch_add(1, Ordering::Relaxed);
    }
    if causes & hw::ISR_ALERT != 0 {
        ALERTS.fetch_add(1, Ordering::Relaxed);
    }
    r.w32(hw::ISR, 0);
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    super::on_interrupt();
}

#[derive(Debug)]
pub enum AlxError {
    NoCard,
    /// PCI revision after C0 (Linux refuses these too).
    UnknownRevision(u8),
    BadBar,
    MapFailed,
    /// The card answers all ones.
    Dead,
    /// `DMA_MAC_RST` did not clear, or the queues did not stop.
    ResetTimeout,
    NoMemory(DmaError),
    /// The RFD and RRD rings got different upper address halves; the card has
    /// one register for both.
    RingsSplit,
}

impl core::fmt::Display for AlxError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoCard => f.write_str("no Qualcomm Atheros/Killer alx card on the bus"),
            Self::UnknownRevision(rev) => write!(f, "unknown chip revision {rev} (PCI revision >> 3 above C0)"),
            Self::BadBar => f.write_str("BAR0 is not a memory window"),
            Self::MapFailed => f.write_str("cannot map the register window"),
            Self::Dead => f.write_str("the card answers all ones"),
            Self::ResetTimeout => f.write_str("the MAC did not come out of reset (DMA_MAC_RST)"),
            Self::NoMemory(err) => write!(f, "cannot allocate the rings: {err}"),
            Self::RingsSplit => f.write_str("the receive rings straddle a 4 GiB boundary"),
        }
    }
}

/// The register window.
#[derive(Clone, Copy)]
struct Regs(usize);

impl Regs {
    fn r32(self, at: usize) -> u32 {
        // SAFETY: the offset is inside the mapped window (below `hw::WINDOW`).
        unsafe { ((self.0 + at) as *const u32).read_volatile() }
    }
    fn w32(self, at: usize, v: u32) {
        // SAFETY: see `r32`.
        unsafe { ((self.0 + at) as *mut u32).write_volatile(v) }
    }
    fn r16(self, at: usize) -> u16 {
        // SAFETY: see `r32`; the 16-bit index registers are 2-aligned.
        unsafe { ((self.0 + at) as *const u16).read_volatile() }
    }
    fn w16(self, at: usize, v: u16) {
        // SAFETY: see `r16`.
        unsafe { ((self.0 + at) as *mut u16).write_volatile(v) }
    }
    fn modify(self, at: usize, clear: u32, set: u32) {
        let v = self.r32(at);
        self.w32(at, (v & !clear) | set);
    }
    /// Posted writes reach the card (`alx_post_write`).
    fn flush(self) {
        let _ = self.r32(hw::MASTER);
    }
    /// Poll until `ready`, `polls` times with `us` between.
    fn poll(self, polls: u32, us: u64, ready: impl Fn(Self) -> bool) -> bool {
        for _ in 0..polls {
            if ready(self) {
                return true;
            }
            delay_us(us);
        }
        ready(self)
    }
}

fn delay_us(us: u64) {
    let until = crate::time::uptime_ns().saturating_add(us * 1000);
    // A cap in turns too: clocks may stand still this early.
    for _ in 0..50_000_000u32 {
        if crate::time::uptime_ns() >= until {
            return;
        }
        core::hint::spin_loop();
    }
}

// ---------------------------------------------------------------------------
// MDIO
// ---------------------------------------------------------------------------

/// The PHY behind `ALX_MDIO`; `fast` — the 25/4 MHz clock (link up), else
/// 25/128 MHz: a hibernating PHY answers only the slow one.
#[derive(Clone, Copy)]
struct Mdio {
    r: Regs,
    fast: bool,
}

impl Mdio {
    fn wait(self) -> Option<u32> {
        let done = self.r.poll(hw::MDIO_MAX_AC_TO, 10, |r| hw::mdio_done(r.r32(hw::MDIO)));
        done.then(|| self.r.r32(hw::MDIO))
    }

    fn read(self, reg: u16) -> Option<u16> {
        self.r.w32(hw::MDIO, hw::mdio_read(reg, self.fast));
        self.wait().map(hw::mdio_data)
    }

    fn write(self, reg: u16, v: u16) -> Option<()> {
        self.r.w32(hw::MDIO, hw::mdio_write(reg, v, self.fast));
        self.wait().map(|_| ())
    }

    fn ext_read(self, device: u8, reg: u16) -> Option<u16> {
        self.r.w32(hw::MDIO_EXTN, hw::mdio_extn(device, reg));
        self.r.w32(hw::MDIO, hw::mdio_ext_read(self.fast));
        self.wait().map(hw::mdio_data)
    }

    fn ext_write(self, device: u8, reg: u16, v: u16) -> Option<()> {
        self.r.w32(hw::MDIO_EXTN, hw::mdio_extn(device, reg));
        self.r.w32(hw::MDIO, hw::mdio_ext_write(v, self.fast));
        self.wait().map(|_| ())
    }

    fn dbg_read(self, reg: u16) -> Option<u16> {
        self.write(hw::MII_DBG_ADDR, reg)?;
        self.read(hw::MII_DBG_DATA)
    }

    fn dbg_write(self, reg: u16, v: u16) -> Option<()> {
        self.write(hw::MII_DBG_ADDR, reg)?;
        self.write(hw::MII_DBG_DATA, v)
    }

    /// One step of a sequence from the crate; `None` — the PHY did not answer.
    fn op(self, op: PhyOp) -> Option<()> {
        match op {
            PhyOp::Dbg(reg, v) => self.dbg_write(reg, v),
            PhyOp::DbgModify { reg, clear, set } => {
                let v = self.dbg_read(reg)?;
                self.dbg_write(reg, (v & !clear) | set)
            }
            PhyOp::Ext(device, reg, v) => self.ext_write(device, reg, v),
            PhyOp::ExtModify { device, reg, clear, set } => {
                let v = self.ext_read(device, reg)?;
                self.ext_write(device, reg, (v & !clear) | set)
            }
            PhyOp::Mii(reg, v) => self.write(reg, v),
        }
    }

    /// `alx_read_phy_link`.
    fn link(self) -> Option<Result<Option<Link>, u16>> {
        let _ = self.read(hw::MII_BMSR)?;
        let bmsr = self.read(hw::MII_BMSR)?;
        if bmsr & hw::BMSR_LSTATUS == 0 {
            return Some(Ok(None));
        }
        let pssr = self.read(hw::MII_GIGA_PSSR)?;
        Some(hw::link_from(bmsr, pssr))
    }
}

// ---------------------------------------------------------------------------
// The card
// ---------------------------------------------------------------------------

pub struct Alx {
    regs: Regs,
    model: &'static Model,
    device: Device,
    /// Chip revision (`alx_hw_revision`) and the CR flag.
    rev: u8,
    cr: bool,
    link_patch: bool,
    /// DMA read burst and channels for `ALX_DMA`.
    burst: u32,
    channels: u32,
    rfd: DmaBuffer,
    rrd: DmaBuffer,
    tpd: DmaBuffer,
    rx_pool: DmaBuffer,
    tx_pool: DmaBuffer,
    rx_count: usize,
    rx_next: usize,
    tx_next: usize,
    interrupts: bool,
    link: Option<Link>,
    link_checked_ns: u64,
    alerts_told: u32,
    restarts: u32,
    mac: [u8; 6],
    stats: Stats,
}

// SAFETY: as `atl1c`/`intel_gbe`: only its own DMA buffers and register
// window, used under the interface lock.
unsafe impl Send for Alx {}

impl Alx {
    /// Find a card and start it.
    ///
    /// # Safety
    ///
    /// The kernel runs on its own page tables, `root` is the live PCI bus.
    pub unsafe fn probe(root: &pci::Root) -> Result<Self, AlxError> {
        // SAFETY: contract of the function.
        let (device, model) = unsafe { find(root) }.ok_or(AlxError::NoCard)?;
        let rev = hw::revision(device.revision);
        let cr = hw::with_cr(device.revision);
        let subsystem = device.config32(0x2C);
        let (sub_vendor, sub_device) = (subsystem as u16, (subsystem >> 16) as u16);
        let link_patch = hw::link_patch(device.device, sub_vendor, sub_device, device.revision);
        kprintln!(
            "  alx         : {} at {} 1969:{:04x}, PCI revision {:#04x} (chip rev {}{}), subsystem {sub_vendor:04x}:{sub_device:04x}{}",
            model.name,
            device.address,
            device.device,
            device.revision,
            hw::revision_name(rev),
            if cr { ", with CR" } else { "" },
            if link_patch { ", PHY link patch" } else { "" },
        );
        if !hw::known_revision(rev) {
            return Err(AlxError::UnknownRevision(rev));
        }
        let bar = device.memory_bar(0).ok_or(AlxError::BadBar)?;
        // SAFETY: the card does not know any ring address yet.
        unsafe { device.enable_bus_master() };
        // SAFETY: contract of the function.
        let r = unsafe { map_window(bar, hw::WINDOW) }?;
        if r.r32(hw::MASTER) == u32::MAX {
            return Err(AlxError::Dead);
        }
        // Nothing may interrupt until the handler is there.
        r.w32(hw::MSIX_MASK, u32::MAX);
        r.w32(hw::IMR, 0);
        r.w32(hw::ISR, hw::ISR_DIS);

        // SAFETY: configuration space of this card.
        unsafe { reset_pcie(r, &device, rev, cr) };
        // SAFETY: see above.
        let burst = unsafe { read_request_fix(&device) };

        let card_phy = Mdio { r, fast: false };
        let dbg_addr = card_phy.read(hw::MII_DBG_ADDR).unwrap_or(0);
        let configured = hw::phy_configured(r.r32(hw::PHY_CTRL), r.r32(hw::DRV), dbg_addr);
        if !configured {
            reset_phy(r, link_patch);
        }
        reset_mac(r, rev, cr, hw::RX_CTRL)?;
        if !configured {
            if setup_speed_duplex(card_phy, model.chip.gigabit()).is_none() {
                kprintln!("  alx         : the PHY did not take the link setup over MDIO; the link may stay down");
            }
        }

        let (mac, source) = match perm_mac(r) {
            Some(found) => found,
            None => {
                let seed = crate::time::uptime_ns().to_le_bytes();
                kprintln!("  alx         : no factory address in the registers, eFuse or EEPROM; using a local one");
                ([0x02, 0x19, 0x69, seed[0], seed[1], seed[2]], MacSource::Registers)
            }
        };
        match (card_phy.read(hw::MII_PHYSID1), card_phy.read(hw::MII_PHYSID2)) {
            (Some(id1), Some(id2)) => kprintln!(
                "  alx         : PHY {id1:04x}:{id2:04x}, {}, address from {}",
                if configured { "configured by an earlier driver (kept)" } else { "reset and auto-negotiation restarted" },
                source.name()
            ),
            _ => kprintln!("  alx         : the PHY does not answer over MDIO (ID unreadable)"),
        }

        let rfd_ring = dma::alloc(RX_RING * hw::RFD_SIZE).map_err(AlxError::NoMemory)?;
        let rrd_ring = dma::alloc(RX_RING * hw::RRD_SIZE).map_err(AlxError::NoMemory)?;
        let tpd_ring = dma::alloc(TX_RING * hw::TPD_SIZE).map_err(AlxError::NoMemory)?;
        if rfd_ring.phys().as_u64() >> 32 != rrd_ring.phys().as_u64() >> 32 {
            return Err(AlxError::RingsSplit);
        }
        let (rx_pool, rx_count) = match dma::alloc(RX_RING * BUFFER) {
            Ok(pool) => (pool, RX_RING),
            Err(_) => (dma::alloc(RX_RING_SMALL * BUFFER).map_err(AlxError::NoMemory)?, RX_RING_SMALL),
        };
        let tx_pool = dma::alloc(TX_RING * BUFFER).map_err(AlxError::NoMemory)?;

        let mut card = Self {
            regs: r,
            model,
            device,
            rev,
            cr,
            link_patch,
            burst,
            channels: hw::dma_channels(rev),
            rfd: rfd_ring,
            rrd: rrd_ring,
            tpd: tpd_ring,
            rx_pool,
            tx_pool,
            rx_count,
            rx_next: 0,
            tx_next: 0,
            interrupts: false,
            link: None,
            link_checked_ns: 0,
            alerts_told: 0,
            restarts: 0,
            mac,
            stats: Stats::default(),
        };
        card.configure();
        // SAFETY: the window is mapped, the rings are allocated.
        card.interrupts = unsafe { card.enable_interrupts() };
        card.init_rings();
        card.irq_enable();
        RUNNING.store(ids::MODELS.iter().position(|m| m.device == model.device).map_or(0, |i| i + 1), Ordering::Relaxed);

        card.check_link();
        kprintln!(
            "  alx         : started, address {}, link {}, {} receive descriptors, ASPM L1 (L0s off)",
            super::eth::Display(mac),
            describe(card.link),
            card.rx_count
        );
        Ok(card)
    }

    #[must_use]
    pub const fn device_id(&self) -> u16 {
        self.device.device
    }

    #[must_use]
    pub const fn address(&self) -> pci::Address {
        self.device.address
    }

    #[must_use]
    pub fn link_up(&self) -> bool {
        self.link.is_some()
    }

    fn mdio(&self) -> Mdio {
        Mdio { r: self.regs, fast: self.link.is_some() }
    }

    /// `alx_configure`: `alx_configure_basic`, RSS off, receive mode, MAC
    /// control (receive and transmit still off).
    fn configure(&self) {
        let r = self.regs;
        let (stad0, stad1) = hw::stad_from_mac(self.mac);
        r.w32(hw::STAD0, stad0);
        r.w32(hw::STAD1, stad1);
        r.w32(hw::CLK_GATE, hw::CLK_GATE_ALL);
        if self.rev >= hw::REV_B0 {
            r.w32(hw::IDLE_DECISN_TIMER, hw::IDLE_DECISN_TIMER_DEF);
        }
        r.w32(hw::SMB_TIMER, hw::SMB_TIMER_VALUE);
        r.modify(hw::MASTER, 0, hw::MASTER_IRQMOD2_EN | hw::MASTER_IRQMOD1_EN | hw::MASTER_SYSALVTIMER_EN);
        r.w32(hw::IRQ_MODU_TIMER, (hw::IMT >> 1) << hw::IRQ_MODU_TIMER1_SHIFT);
        r.w32(hw::INT_RETRIG, hw::INT_RETRIG_TO);
        r.w32(hw::TINT_TPD_THRSHLD, (TX_RING / 3) as u32);
        r.w32(hw::TINT_TIMER, hw::IMT);
        r.w32(hw::MTU, hw::RAW_MTU);
        r.w32(hw::TXQ1, hw::txq1(hw::RAW_MTU));
        r.w32(hw::TXQ0, hw::TXQ0_VALUE);
        r.w32(hw::HQTPD, hw::HQTPD_VALUE);
        r.w32(hw::RXQ2, hw::rxq2(r.r32(hw::SRAM5)));
        r.w32(hw::RXQ0, hw::rxq0(self.model.chip.gigabit()));
        r.w32(hw::DMA, hw::dma_value(self.burst, self.channels));
        r.w32(hw::WRR, hw::WRR_VALUE);
        // Every multicast group is taken (`MULTIALL_EN`): the hash stays clear.
        r.w32(hw::HASH_TBL0, 0);
        r.w32(hw::HASH_TBL1, 0);
        r.w32(hw::MAC_CTRL, hw::RX_CTRL);
    }

    /// `alx_init_ring_ptrs` + `alx_refill_rx_ring`: ring addresses, sizes,
    /// "load pointers", every receive buffer but one given to the card.
    fn init_rings(&mut self) {
        let r = self.regs;
        self.rrd.zero();
        self.tpd.zero();
        for index in 0..self.rx_count {
            let buffer = self.rx_pool.phys().as_u64() + (index * BUFFER) as u64;
            debug_assert!(hw::rx_buffer_ok(buffer));
            // SAFETY: the descriptor is inside the ring.
            unsafe { self.rfd.as_ptr::<u8>().add(index * hw::RFD_SIZE).cast::<u64>().write_volatile(buffer) };
        }
        let (tpd, rfd, rrd) = (self.tpd.phys().as_u64(), self.rfd.phys().as_u64(), self.rrd.phys().as_u64());
        r.w32(hw::TPD_PRI0_ADDR_LO, tpd as u32);
        r.w32(hw::RRD_ADDR_LO, rrd as u32);
        r.w32(hw::RFD_ADDR_LO, rfd as u32);
        r.w32(hw::TX_BASE_ADDR_HI, (tpd >> 32) as u32);
        r.w32(hw::TPD_RING_SZ, TX_RING as u32);
        r.w32(hw::RX_BASE_ADDR_HI, (rfd >> 32) as u32);
        r.w32(hw::RRD_RING_SZ, self.rx_count as u32);
        r.w32(hw::RFD_RING_SZ, self.rx_count as u32);
        r.w32(hw::RFD_BUF_SZ, hw::RX_BUF_SIZE);
        r.w32(hw::SRAM9, hw::SRAM_LOAD_PTR);
        self.rx_next = 0;
        self.tx_next = 0;
        core::sync::atomic::fence(Ordering::SeqCst);
        r.w16(hw::RFD_PIDX, (self.rx_count - 1) as u16);
    }

    /// MSI, else MSI-X (vector 0 for everything), else INTx, else polling.
    ///
    /// # Safety
    ///
    /// The window is mapped.
    unsafe fn enable_interrupts(&self) -> bool {
        let r = self.regs;
        let device = &self.device;
        let msi = device.msi();
        let msix = if msi.is_none() { device.msix() } else { None };
        let retrans = (hw::IMT >> 1) & 0xFFFF;
        let (tbl1, tbl2) = hw::MSI_MAP_ONE_VECTOR;
        r.w32(hw::MSI_MAP_TBL1, tbl1);
        r.w32(hw::MSI_MAP_TBL2, tbl2);
        r.w32(hw::MSI_ID_MAP, 0);
        INT_MASK.store(hw::INT_MASK, Ordering::Relaxed);
        if msi.is_none() && msix.is_none() {
            r.w32(hw::MSI_RETRANS_TIMER, 0);
            CARD.store(r.0, Ordering::Relaxed);
            INTX.store(true, Ordering::Relaxed);
            let Some(gsi) = crate::irq::routing::request(device, on_interrupt) else {
                CARD.store(0, Ordering::Relaxed);
                kprintln!("  alx         : no MSI and no known interrupt line; frames will be polled for");
                return false;
            };
            kprintln!("  alx         : INTx on GSI {gsi}, frames arrive by interrupt");
            return true;
        }
        let table = match &msix {
            Some(x) => {
                let span = x.table_offset as usize + pci::MSIX_ENTRY_SIZE * usize::from(x.vectors);
                let Some(phys) = device.memory_bar(x.bir) else {
                    kprintln!("  alx         : MSI-X table BAR {} is not memory; frames will be polled for", x.bir);
                    return false;
                };
                // SAFETY: device memory of this card.
                match unsafe { map_window(phys, span.next_multiple_of(4096)) } {
                    Ok(t) => t.0 + x.table_offset as usize,
                    Err(_) => {
                        kprintln!("  alx         : cannot map the MSI-X table; frames will be polled for");
                        return false;
                    }
                }
            }
            None => 0,
        };
        let Some((address, data)) = crate::arch::interrupts::alloc_msi(on_interrupt) else {
            kprintln!("  alx         : no MSI target on this machine; frames will be polled for");
            return false;
        };
        CARD.store(r.0, Ordering::Relaxed);
        INTX.store(false, Ordering::Relaxed);
        let kind = if let Some(msi) = &msi {
            r.w32(hw::MSI_RETRANS_TIMER, retrans | hw::MSI_MASK_SEL_LINE);
            // SAFETY: contract of the function; the handler is installed.
            unsafe { device.set_msi_vector(msi, address, data) };
            "MSI"
        } else if let Some(x) = &msix {
            r.w32(hw::MSI_RETRANS_TIMER, retrans);
            // SAFETY: the table is mapped, vector 0 exists, handler installed.
            unsafe { device.set_msix_vector(x, table, 0, address, data) };
            "MSI-X"
        } else {
            unreachable!()
        };
        // `ALX_DEV_QUIRK_MSI_INTX_DISABLE_BUG`: on these chips the INTx
        // disable bit also silences MSI — keep it clear; on AR8171/8172 set it
        // as for any MSI device.
        if hw::msi_intx_disable_bug(self.model.chip) {
            // SAFETY: MSI is on; the card signals no INTx then.
            unsafe { device.enable_intx() };
        } else {
            // SAFETY: rewrites the command register with INTx disabled; the
            // rings are allocated (bus master was on already).
            unsafe { device.enable_bus_master() };
        }
        kprintln!("  alx         : {kind} -> {address:#018x} data {data:#x}, frames arrive by interrupt");
        true
    }

    /// `alx_irq_enable`: old causes cleared, the level-1 switch released,
    /// the mask written (polling: nothing unmasked).
    fn irq_enable(&self) {
        let r = self.regs;
        r.w32(hw::ISR, !hw::ISR_DIS);
        r.w32(hw::ISR, 0);
        r.w32(hw::IMR, if self.interrupts { INT_MASK.load(Ordering::Relaxed) } else { 0 });
        r.flush();
    }

    /// `alx_check_link`: PHY interrupt cleared, link read, the PHY bit back in
    /// the mask; on a change — up: `alx_post_phy_link`, ASPM, `alx_start_mac`;
    /// down: the MAC reset and ring restart of Linux.
    fn check_link(&mut self) {
        let phy = self.mdio();
        let _ = phy.read(hw::MII_ISR);
        let now = match phy.link() {
            Some(Ok(link)) => link,
            Some(Err(pssr)) => {
                kprintln!("  alx         : invalid PHY speed/duplex {pssr:#06x}; restarting the card");
                self.restart("invalid PHY speed/duplex");
                return;
            }
            // MDIO timed out: keep what we had, try again later.
            None => return,
        };
        if self.interrupts {
            let mask = INT_MASK.load(Ordering::Relaxed) | hw::ISR_PHY;
            INT_MASK.store(mask, Ordering::Relaxed);
            self.regs.w32(hw::IMR, mask);
        }
        if now == self.link {
            return;
        }
        let r = self.regs;
        match now {
            Some(link) => {
                self.link = now;
                self.post_phy_link(now);
                r.w32(hw::PMCTRL, hw::pmctrl_aspm(r.r32(hw::PMCTRL), self.rev, self.cr, false, true));
                r.modify(hw::RXQ0, 0, hw::RXQ0_EN);
                r.modify(hw::TXQ0, 0, hw::TXQ0_EN);
                r.w32(hw::MAC_CTRL, hw::mac_ctrl_for(hw::RX_CTRL, link));
                kprintln!("  alx         : link {}", describe(now));
            }
            None => {
                kprintln!("  alx         : link down");
                self.link = None;
                if reset_mac(r, self.rev, self.cr, hw::RX_CTRL).is_err() {
                    kprintln!("  alx         : the MAC did not come out of reset after the link went down");
                }
                self.init_rings();
                self.configure();
                r.w32(hw::PMCTRL, hw::pmctrl_aspm(r.r32(hw::PMCTRL), self.rev, self.cr, false, true));
                self.post_phy_link(None);
                self.irq_enable();
            }
        }
    }

    /// `alx_post_phy_link` (rev A and B0): long cable — AZ detection "long",
    /// AFE 10BT/100M threshold on; noise thresholds of the link patch.
    fn post_phy_link(&self, link: Option<Link>) {
        if !hw::post_link_needed(self.rev) {
            return;
        }
        let phy = self.mdio();
        let adjust = self.rev == hw::REV_B0 && self.link_patch;
        let afe = phy.ext_read(hw::MIIEXT_ANEG, hw::MIIEXT_AFE).unwrap_or(0);
        match link {
            Some(link) => {
                let len = phy.ext_read(hw::MIIEXT_PCS, hw::MIIEXT_CLDCTRL6).unwrap_or(0);
                let agc = phy.dbg_read(hw::MIIDBG_AGC).unwrap_or(0);
                if hw::long_cable(link.mbps, len, agc) {
                    let _ = phy.dbg_write(hw::MIIDBG_AZ_ANADECT, hw::AZ_ANADECT_LONG);
                    let _ = phy.ext_write(hw::MIIEXT_ANEG, hw::MIIEXT_AFE, afe | hw::AFE_10BT_100M_TH);
                } else {
                    let _ = phy.dbg_write(hw::MIIDBG_AZ_ANADECT, hw::AZ_ANADECT_DEF);
                    let _ = phy.ext_write(hw::MIIEXT_ANEG, hw::MIIEXT_AFE, afe & !hw::AFE_10BT_100M_TH);
                }
                if adjust && link.mbps == 100 {
                    let _ = phy.dbg_write(hw::MIIDBG_MSE16DB, hw::MSE16DB_UP);
                } else if adjust && link.mbps == 1000 {
                    let v = phy.dbg_read(hw::MIIDBG_MSE20DB).unwrap_or(0);
                    let _ = phy.dbg_write(hw::MIIDBG_MSE20DB, hw::mse20db_with(v, hw::MSE20DB_TH_HI));
                }
            }
            None => {
                let _ = phy.ext_write(hw::MIIEXT_ANEG, hw::MIIEXT_AFE, afe & !hw::AFE_10BT_100M_TH);
                if adjust {
                    let _ = phy.dbg_write(hw::MIIDBG_MSE16DB, hw::MSE16DB_DOWN);
                    let v = phy.dbg_read(hw::MIIDBG_MSE20DB).unwrap_or(0);
                    let _ = phy.dbg_write(hw::MIIDBG_MSE20DB, hw::mse20db_with(v, hw::MSE20DB_TH_DEF));
                }
            }
        }
    }

    /// `alx_reset` (fatal interrupt, rings out of step): MAC reset, rings and
    /// configuration again; the link is found anew.
    fn restart(&mut self, why: &str) {
        self.restarts += 1;
        kprintln!("  alx         : restarting the card ({why}), restart {}", self.restarts);
        let r = self.regs;
        if reset_mac(r, self.rev, self.cr, hw::RX_CTRL).is_err() {
            kprintln!("  alx         : the MAC did not come out of reset");
        }
        self.link = None;
        self.configure();
        self.init_rings();
        self.irq_enable();
        self.link_checked_ns = 0;
    }

    /// The ring is empty: link, fatal and alert interrupts (or, polled, the
    /// link every 0.5 s).
    fn housekeeping(&mut self) {
        if FATALS.swap(0, Ordering::Relaxed) != 0 {
            self.restart("fatal interrupt: PCIe link down or DMA error");
            return;
        }
        let alerts = ALERTS.load(Ordering::Relaxed);
        if alerts > self.alerts_told && (self.alerts_told == 0 || alerts >= self.alerts_told.saturating_mul(10)) {
            self.alerts_told = alerts;
            kprintln!(
                "  alx         : FIFO overflow/underrun alert {alerts} time(s) ({} descriptors, {} interrupts)",
                self.rx_count,
                INTERRUPTS.load(Ordering::Relaxed)
            );
        }
        let now_ns = crate::time::uptime_ns();
        let event = LINK_EVENTS.swap(0, Ordering::Relaxed) != 0;
        if event || now_ns.saturating_sub(self.link_checked_ns) >= 500_000_000 {
            self.link_checked_ns = now_ns;
            self.check_link();
        }
    }
}

impl Card for Alx {
    fn name(&self) -> &'static str {
        "alx"
    }

    fn link(&self) -> Option<(bool, u32)> {
        Some(self.link.map_or((false, 0), |l| (true, l.mbps)))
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
        let index = self.tx_next;
        let read = usize::from(self.regs.r16(hw::TPD_PRI0_CIDX)) % TX_RING;
        if hw::tpd_avail(TX_RING, read, index) == 0 {
            self.stats.tx_dropped += 1;
            return Err(CardError::Busy);
        }
        // SAFETY: the pool holds `TX_RING * BUFFER` bytes; the length is checked.
        unsafe {
            let buffer = self.tx_pool.as_ptr::<u8>().add(index * BUFFER);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
        }
        let phys = self.tx_pool.phys().as_u64() + (index * BUFFER) as u64;
        let [lo, hi] = hw::tpd(phys, frame.len());
        // SAFETY: the descriptor is inside the ring; the card reads it only
        // after the producer index moves.
        unsafe {
            let d = self.tpd.as_ptr::<u8>().add(index * hw::TPD_SIZE).cast::<u64>();
            d.write_volatile(lo);
            d.add(1).write_volatile(hi);
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        self.tx_next = (index + 1) % TX_RING;
        self.regs.w16(hw::TPD_PRI0_PIDX, self.tx_next as u16);
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let index = self.rx_next;
        // SAFETY: the result descriptor is inside the ring.
        let d = unsafe { self.rrd.as_ptr::<u8>().add(index * hw::RRD_SIZE).cast::<u32>() };
        // SAFETY: see above.
        let (word0, word3) = unsafe { (d.read_volatile(), d.add(3).read_volatile()) };
        let rx = hw::rrd_status(word0, word3, index, FRAME_MAX);
        if rx == Rx::Empty {
            self.housekeeping();
            return None;
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        let taken = match rx {
            Rx::Frame(length) => {
                // SAFETY: buffer `index` is allocated, the length checked.
                unsafe {
                    let buffer = self.rx_pool.as_ptr::<u8>().add(index * BUFFER);
                    core::ptr::copy_nonoverlapping(buffer, frame.as_mut_ptr(), length);
                }
                self.stats.rx_frames += 1;
                self.stats.rx_bytes += length as u64;
                Some(length)
            }
            Rx::Desync { slot, count } => {
                kprintln!("  alx         : receive result names RFD {slot} (x{count}), expected {index} (x1)");
                self.stats.rx_dropped += 1;
                self.restart("receive rings out of step");
                return None;
            }
            _ => {
                self.stats.rx_dropped += 1;
                None
            }
        };
        // SAFETY: see above; the card wrote this result, it is ours now.
        unsafe { d.add(3).write_volatile(0) };
        core::sync::atomic::fence(Ordering::SeqCst);
        self.rx_next = (index + 1) % self.rx_count;
        self.regs.w16(hw::RFD_PIDX, hw::rfd_pidx_after(index) as u16);
        taken
    }

    fn stats(&self) -> Stats {
        self.stats
    }
}

// ---------------------------------------------------------------------------
// Bring-up steps
// ---------------------------------------------------------------------------

/// The first alx card on the bus.
///
/// # Safety
///
/// As [`pci::for_each`].
unsafe fn find(root: &pci::Root) -> Option<(Device, &'static Model)> {
    let mut found = None;
    // SAFETY: contract of the function.
    unsafe {
        pci::for_each(root, |device| {
            if let Some(model) = ids::lookup(device.vendor, device.device).filter(|m| m.driver() == Driver::Alx) {
                found = Some((*device, model));
                return false;
            }
            true
        });
    }
    found
}

/// Is there a card this driver runs (probe order in `net`).
///
/// # Safety
///
/// As [`pci::for_each`].
pub unsafe fn present(root: &pci::Root) -> bool {
    // SAFETY: contract of the function.
    unsafe { find(root) }.is_some()
}

/// `alx_reset_pcie`.
///
/// # Safety
///
/// `device` is this card, `r` its mapped window.
unsafe fn reset_pcie(r: Regs, device: &Device, rev: u8, cr: bool) {
    // Linux clears INTx-disable here (the MSI quirk); interrupts are masked
    // in the card (IMR 0) so nothing is raised before the handler exists.
    // SAFETY: contract of the function.
    unsafe { device.enable_intx() };
    r.w32(hw::WOL0, 0);
    r.modify(hw::PDLL_TRNS1, hw::PDLL_TRNS1_D3PLLOFF_EN, 0);
    r.modify(hw::UE_SVRT, hw::UE_SVRT_DLPROTERR | hw::UE_SVRT_FCPROTERR, 0);
    if let Some(master) = hw::master_clocks(r.r32(hw::MASTER), rev, cr) {
        r.w32(hw::MASTER, master);
    }
    r.w32(hw::PMCTRL, hw::pmctrl_aspm(r.r32(hw::PMCTRL), rev, cr, false, true));
    delay_us(10);
}

/// The DMA read burst; a PCIe max read request below 512 bytes is raised to
/// 512 first (`alx_configure_basic`).
///
/// # Safety
///
/// `device` is this card.
unsafe fn read_request_fix(device: &Device) -> u32 {
    let mut express = None;
    device.for_each_capability(|id, at| {
        if id == CAP_EXPRESS {
            express = Some(at);
            return false;
        }
        true
    });
    let Some(cap) = express else {
        return hw::DEV_CTRL_MAXRRS_MIN;
    };
    let at = cap + PCIE_DEVCTL;
    let value = device.config32(at);
    let read_request = 128u32 << ((value >> 12) & 7);
    let (burst, raise) = hw::dma_burst(read_request);
    if raise {
        let control = (value & 0xFFFF & !(7 << 12)) | (hw::DEV_CTRL_MAXRRS_MIN << 12);
        // SAFETY: contract of the function; Device Status (upper half)
        // written as zeros — its bits are write-one-to-clear.
        unsafe { device.write_config32(at, control) };
        kprintln!("  alx         : PCIe max read request {read_request} raised to 512 bytes");
    }
    burst
}

/// `alx_reset_phy`.
fn reset_phy(r: Regs, link_patch: bool) {
    let (first, second) = hw::phy_ctrl_reset(r.r32(hw::PHY_CTRL));
    r.w32(hw::PHY_CTRL, first);
    delay_us(10);
    r.w32(hw::PHY_CTRL, second);
    delay_us(10 * u64::from(hw::PHY_CTRL_DSPRST_TO));
    let phy = Mdio { r, fast: false };
    let mut ok = true;
    for (i, op) in hw::PHY_INIT.iter().enumerate() {
        if i == hw::PHY_INIT_EEE_AT {
            r.modify(hw::LPI_CTRL, hw::LPI_CTRL_EN, 0);
        }
        ok &= phy.op(*op).is_some();
    }
    if link_patch {
        for op in hw::PHY_LINK_PATCH {
            ok &= phy.op(*op).is_some();
        }
    }
    ok &= phy.op(hw::PHY_IRQ_MASK).is_some();
    if !ok {
        kprintln!("  alx         : PHY reset: some MDIO writes timed out");
    }
}

/// `alx_stop_mac` + `alx_reset_mac` + `alx_reset_osc`.
fn reset_mac(r: Regs, rev: u8, cr: bool, rx_ctrl: u32) -> Result<(), AlxError> {
    let a_cr = hw::is_rev_a(rev) && cr;
    r.w32(hw::MSIX_MASK, u32::MAX);
    r.w32(hw::IMR, 0);
    r.w32(hw::ISR, hw::ISR_DIS);

    // Stop: queues, then the MAC; wait for idle.
    r.modify(hw::RXQ0, hw::RXQ0_EN, 0);
    r.modify(hw::TXQ0, hw::TXQ0_EN, 0);
    delay_us(40);
    r.w32(hw::MAC_CTRL, rx_ctrl & !(hw::MAC_CTRL_RX_EN | hw::MAC_CTRL_TX_EN));
    if !r.poll(hw::DMA_MAC_RST_TO, 10, |r| r.r32(hw::MAC_STS) & hw::MAC_STS_IDLE == 0) {
        kprintln!("  alx         : the queues did not stop (MAC_STS {:#x})", r.r32(hw::MAC_STS));
        return Err(AlxError::ResetTimeout);
    }

    // The reset work-around: the RFD producer index must read 0 after it.
    r.w32(hw::RFD_PIDX, 1);
    let pmctrl = r.r32(hw::PMCTRL);
    let aspm = pmctrl & (hw::PMCTRL_L1_EN | hw::PMCTRL_L0S_EN);
    if a_cr && aspm != 0 {
        r.w32(hw::PMCTRL, pmctrl & !(hw::PMCTRL_L1_EN | hw::PMCTRL_L0S_EN));
    }
    r.modify(hw::MASTER, 0, hw::MASTER_DMA_MAC_RST | hw::MASTER_OOB_DIS);
    delay_us(10);
    let _ = r.poll(hw::DMA_MAC_RST_TO, 10, |r| r.r32(hw::RFD_PIDX) == 0);
    if !r.poll(hw::DMA_MAC_RST_TO, 10, |r| r.r32(hw::MASTER) & hw::MASTER_DMA_MAC_RST == 0) {
        return Err(AlxError::ResetTimeout);
    }
    delay_us(10);
    if a_cr {
        r.modify(hw::MASTER, 0, hw::MASTER_PCLKSEL_SRDS);
        if aspm != 0 {
            r.w32(hw::PMCTRL, pmctrl);
        }
    }

    // Oscillator: switched by the hardware itself; B0+ recalibrates.
    r.modify(hw::MISC3, hw::MISC3_25M_BY_SW, hw::MISC3_25M_NOTO_INTNL);
    let misc = r.r32(hw::MISC);
    if rev >= hw::REV_B0 {
        let v = hw::misc_osc_b0(misc);
        r.w32(hw::MISC, v);
        r.w32(hw::MISC, v | hw::MISC_INTNLOSC_OPEN);
        let calib = r.r32(hw::MSIC2) & !hw::MSIC2_CALB_START;
        r.w32(hw::MSIC2, calib);
        r.w32(hw::MSIC2, calib | hw::MSIC2_CALB_START);
    } else {
        let mut v = misc & !hw::MISC_INTNLOSC_OPEN;
        if hw::is_rev_a(rev) {
            v &= !hw::MISC_ISO_EN;
        }
        r.w32(hw::MISC, v | hw::MISC_INTNLOSC_OPEN);
        r.w32(hw::MISC, v);
    }
    delay_us(20);
    // Linux repeats the oscillator release after `alx_reset_osc`.
    r.modify(hw::MISC3, hw::MISC3_25M_BY_SW, hw::MISC3_25M_NOTO_INTNL);
    let mut v = r.r32(hw::MISC) & !hw::MISC_INTNLOSC_OPEN;
    if hw::is_rev_a(rev) {
        v &= !hw::MISC_ISO_EN;
    }
    r.w32(hw::MISC, v);
    delay_us(20);

    r.w32(hw::MAC_CTRL, rx_ctrl);
    r.modify(hw::SERDES, 0, hw::SERDES_MACCLK_SLWDWN | hw::SERDES_PHYCLK_SLWDWN);
    Ok(())
}

/// `alx_setup_speed_duplex` with the default advertisement; the `ALX_DRV`
/// marker records it for the next boot.
fn setup_speed_duplex(phy: Mdio, gigabit: bool) -> Option<()> {
    let r = phy.r;
    phy.write(hw::MII_DBG_ADDR, 0)?;
    let drv = hw::drv_with_phy(r.r32(hw::DRV), 0);
    let (adv, ctrl1000, bmcr) = hw::advertisement(gigabit);
    let done = phy.write(hw::MII_ADVERTISE, adv).and_then(|()| phy.write(hw::MII_CTRL1000, ctrl1000)).and_then(|()| phy.write(hw::MII_BMCR, bmcr));
    if done.is_some() {
        let _ = phy.write(hw::MII_DBG_ADDR, hw::PHY_INITED);
        r.w32(hw::DRV, drv | hw::DRV_PHY_DEFAULT);
    } else {
        r.w32(hw::DRV, drv);
    }
    done
}

/// `alx_get_perm_macaddr`: the registers, else an eFuse reload, else an
/// EEPROM/flash reload (when one is fitted).
fn perm_mac(r: Regs) -> Option<([u8; 6], MacSource)> {
    let read = |r: Regs| hw::mac_from_stad(r.r32(hw::STAD0), r.r32(hw::STAD1));
    let mac = read(r);
    if hw::valid_mac(mac) {
        return Some((mac, MacSource::Registers));
    }
    if r.poll(hw::SLD_MAX_TO, 1000, |r| r.r32(hw::SLD) & (hw::SLD_STAT | hw::SLD_START) == 0) {
        r.modify(hw::SLD, 0, hw::SLD_START);
        if r.poll(hw::SLD_MAX_TO, 1000, |r| r.r32(hw::SLD) & hw::SLD_START == 0) {
            let mac = read(r);
            if hw::valid_mac(mac) {
                return Some((mac, MacSource::Efuse));
            }
        }
    }
    if hw::eeprom_present(r.r32(hw::EFLD))
        && r.poll(hw::SLD_MAX_TO, 1000, |r| r.r32(hw::EFLD) & (hw::EFLD_STAT | hw::EFLD_START) == 0)
    {
        r.modify(hw::EFLD, 0, hw::EFLD_START);
        if r.poll(hw::SLD_MAX_TO, 1000, |r| r.r32(hw::EFLD) & hw::EFLD_START == 0) {
            let mac = read(r);
            if hw::valid_mac(mac) {
                return Some((mac, MacSource::Eeprom));
            }
        }
    }
    None
}

/// Map a register window.
///
/// # Safety
///
/// The kernel runs on its own page tables.
unsafe fn map_window(phys: PhysAddr, size: usize) -> Result<Regs, AlxError> {
    let virt: VirtAddr = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: contract of the function; device registers need `DEVICE`.
    unsafe { crate::arch::map_active(virt, phys, size, flags) }.map_err(|_| AlxError::MapFailed)?;
    Ok(Regs(virt.as_usize()))
}

fn describe(link: Option<Link>) -> alloc::string::String {
    match link {
        Some(l) => alloc::format!("{}M, {} duplex", l.mbps, if l.full_duplex { "full" } else { "half" }),
        None => alloc::string::String::from("down"),
    }
}

/// Does the kernel run this card (device list).
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    ids::driven_by(vendor, device, Driver::Alx)
}

/// What Windows calls the running card, for «Сетевые подключения».
#[must_use]
pub fn product(driver: &str) -> Option<&'static str> {
    if driver != "alx" {
        return None;
    }
    match RUNNING.load(Ordering::Relaxed) {
        0 => Some("Qualcomm Atheros PCI-E Ethernet Controller"),
        i => ids::MODELS.get(i - 1).map(|m| m.product),
    }
}
