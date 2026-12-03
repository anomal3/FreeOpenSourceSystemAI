//! Intel PCIe gigabit Ethernet: the **e1000e** family (82571/82572/82573/
//! 82574/82583, ICH9/ICH10 with 82566/82567, 82577/82578, 82579, I217,
//! I218, every I219) and the **igb** family (82575, 82576, 82580, I350,
//! I210, I211) — 03.12.2026. After Realtek the most common wired LAN: the
//! I219 is the on-board port of nearly every Intel desktop and laptop since
//! Skylake, the I211/I210 sits on many AMD and server boards.
//!
//! Like `r8169`, everything that is a number lives in the host-tested crate
//! `intel-nic` (ID table, register map, descriptors, MDIC/PHY addressing,
//! ULP/K1/LTR values, post-reset bits); here are the register accesses and
//! their order. QEMU runs two of these cards: `-device e1000e` (82574L) and
//! `-device igb` (82576), scenarios `e1000e` and `igb`.
//!
//! # The chipset parts (82577 and later: "PCH")
//!
//! The MAC is in the chipset, the PHY is a separate chip behind two links:
//! PCIe-like Kumeran for data and SMBus for the management engine (ME). A
//! board that slept or ran Windows can leave the PHY in ULP (ultra low
//! power) or the link in SMBus mode — then MDIC reads fail and there is no
//! link. Order, after Linux `e1000_init_phy_workarounds_pchlan`:
//! 1. ULP off (I218 LP and later): with ME — ask it through `H2ME` and wait
//!    for `FWSM.ULP_CFG_DONE` to clear; without — toggle `LANPHYPC`, unforce
//!    SMBus, clear `I218_ULP_CONFIG1` and commit, reset the PHY;
//! 2. PHY reachable? If not, force SMBus in the MAC, then toggle `LANPHYPC`
//!    (unless the ME blocks PHY resets) and unforce SMBus;
//! 3. MAC reset **without** the PHY reset bit: Linux resets both, then loads
//!    the PHY configuration from the NVM by software when the board asks for
//!    it; we do not read the NVM, so the PHY keeps the configuration the
//!    firmware gave it (Linux takes the same path whenever the ME blocks
//!    the PHY reset);
//! 4. K1 (the Kumeran idle state) off for good — `intel_nic::phy::k1_off`;
//! 5. on every link change: inter-packet gap, the I219 pointer gap, LTR.
//!
//! # What is not done
//!
//! Fibre/SerDes/SGMII ports, ICH8, 80003ES2LAN and I354 (named in the device
//! list, not driven); NVM/flash reads; jumbo frames, checksum/VLAN/TSO
//! offloads, RSS (one queue); Wake-on-LAN and suspend; EEE tuning; the
//! descriptor ring flush of `e1000_flush_desc_rings` (needed only when the
//! card was running with rings — we come after firmware, which stopped it).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use intel_nic::desc::{self, Format, Rx};
use intel_nic::ids::{self, Driver, Mac, Model};
use intel_nic::link::{self, LinkState};
use intel_nic::phy::{self, Mdic, Op, PhyReg};
use intel_nic::regs::*;

use super::card::{Card, CardError, FRAME_MAX, Stats};
use crate::kprintln;
use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};

/// Transmit descriptors.
const TX_RING: usize = 64;
/// Receive descriptors (as `r8169`: 256 × 2 KiB, 64 when the DMA window is short).
const RX_RING: usize = 256;
const RX_RING_SMALL: usize = 64;
const BUFFER: usize = desc::RX_BUFFER;
/// Largest frame on the wire with FCS (for LTR).
const MAX_FRAME: u32 = 1518;
/// Interrupt causes wanted in MSI/INTx mode: link change, receive overrun,
/// receive ring half empty, receive timer / descriptor write-back.
const CAUSES: u32 = ICR_LSC | ICR_RXO | ICR_RXDMT0 | ICR_RXT0;

/// Register window for the interrupt handler (zero — not set up).
static CARD: AtomicUsize = AtomicUsize::new(0);
/// The vector is MSI-X: never shared, nothing to check before waking.
static MSIX: AtomicBool = AtomicBool::new(false);
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static OVERFLOWS: AtomicU32 = AtomicU32::new(0);
static LINK_EVENTS: AtomicU32 = AtomicU32::new(0);
/// Index + 1 of the running card's model in `intel_nic::ids::MODELS`.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Interrupt from the card: read `ICR` (reading clears the causes; on a
/// shared INTx line zero means "not ours") and wake the network task.
pub fn on_interrupt() {
    let base = CARD.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let causes = Regs(base).r32(ICR);
    if !MSIX.load(Ordering::Relaxed) && (causes == 0 || causes == u32::MAX) {
        return;
    }
    note_causes(causes);
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    super::on_interrupt();
}

fn note_causes(causes: u32) {
    if causes == u32::MAX {
        return;
    }
    if causes & ICR_RXO != 0 {
        OVERFLOWS.fetch_add(1, Ordering::Relaxed);
    }
    if causes & ICR_LSC != 0 {
        LINK_EVENTS.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub enum IntelError {
    NoCard,
    BadBar,
    MapFailed,
    /// The card answers all ones.
    Dead,
    ResetTimeout,
    NoMemory(DmaError),
}

impl core::fmt::Display for IntelError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoCard => f.write_str("no Intel e1000e/igb card on the bus"),
            Self::BadBar => f.write_str("BAR0 is not a memory window of 32 KiB or more"),
            Self::MapFailed => f.write_str("cannot map the register window"),
            Self::Dead => f.write_str("the card answers all ones"),
            Self::ResetTimeout => f.write_str("the card did not come out of reset"),
            Self::NoMemory(err) => write!(f, "cannot allocate the rings: {err}"),
        }
    }
}

/// The register window.
#[derive(Clone, Copy)]
struct Regs(usize);

impl Regs {
    fn r32(self, at: usize) -> u32 {
        // SAFETY: the offset is inside the mapped window (below `WINDOW`).
        unsafe { ((self.0 + at) as *const u32).read_volatile() }
    }
    fn w32(self, at: usize, v: u32) {
        // SAFETY: see `r32`.
        unsafe { ((self.0 + at) as *mut u32).write_volatile(v) }
    }
    fn modify(self, at: usize, clear: u32, set: u32) {
        let v = self.r32(at);
        self.w32(at, (v & !clear) | set);
    }
    /// Posted writes reach the card.
    fn flush(self) {
        let _ = self.r32(STATUS);
    }
    /// Wait for a condition at most `us` microseconds.
    fn wait(self, us: u64, ready: impl Fn(Self) -> bool) -> bool {
        let until = crate::time::uptime_ns().saturating_add(us * 1000);
        // A cap in turns too: clocks may stand still this early.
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

fn delay_ms(ms: u64) {
    delay_us(ms * 1000);
}

// ---------------------------------------------------------------------------
// PHY access
// ---------------------------------------------------------------------------

/// The PHY side of one card: MDIC, page addressing and who owns the PHY.
#[derive(Clone, Copy)]
struct Phy {
    r: Regs,
    mac: Mac,
    /// PCI function (igb: which `SW_FW_SYNC` bit is ours).
    function: u32,
    /// MII address of a non-chipset PHY (found by asking 1, then 2).
    addr: u8,
}

impl Phy {
    /// One MDIC transaction; Meteor Lake and later retry (sporadic MDI
    /// errors, Linux 6.x).
    fn mdic(self, word: u32, reg: u8) -> Option<u16> {
        let tries = if self.mac.at_least(Mac::Mtp) { 3 } else { 1 };
        for _ in 0..tries {
            self.r.w32(MDIC, word);
            let mut result = Mdic::Busy;
            // Up to ~96 ms, as Linux (`E1000_GEN_POLL_TIMEOUT * 3` × 50 µs).
            for _ in 0..1920 {
                delay_us(50);
                result = phy::mdic_result(self.r.r32(MDIC), reg);
                if result != Mdic::Busy {
                    break;
                }
            }
            if self.mac == Mac::Pch2 {
                delay_us(100);
            }
            if let Mdic::Done(v) = result {
                return Some(v);
            }
        }
        None
    }

    fn mii_read(self, addr: u8, reg: u8) -> Option<u16> {
        self.mdic(phy::mdic_read(addr, reg), reg)
    }

    fn mii_write(self, addr: u8, reg: u8, v: u16) -> Option<()> {
        self.mdic(phy::mdic_write(addr, reg, v), reg).map(|_| ())
    }

    /// A chipset PHY register (`PHY_REG(page, reg)`).
    fn hv_read(self, r: PhyReg) -> Option<u16> {
        let access = phy::hv_access(r)?;
        if let Some(page) = access.page_select {
            self.mii_write(1, phy::PAGE_SELECT, page)?;
        }
        self.mii_read(access.addr, access.reg)
    }

    fn hv_write(self, r: PhyReg, v: u16) -> Option<()> {
        let access = phy::hv_access(r)?;
        if let Some(page) = access.page_select {
            self.mii_write(1, phy::PAGE_SELECT, page)?;
        }
        self.mii_write(access.addr, access.reg, v)
    }

    /// A standard MII register of whatever PHY this card has.
    fn read(self, reg: u8) -> Option<u16> {
        if self.mac.pch() { self.hv_read(phy::phy_reg(0, reg)) } else { self.mii_read(self.addr, reg) }
    }

    fn write(self, reg: u8, v: u16) -> Option<()> {
        if self.mac.pch() { self.hv_write(phy::phy_reg(0, reg), v) } else { self.mii_write(self.addr, reg, v) }
    }

    /// The PHY ID, if a PHY answers.
    fn id(self) -> Option<(u16, u16)> {
        let id1 = self.read(phy::MII_PHYSID1)?;
        let id2 = self.read(phy::MII_PHYSID2)?;
        (id1 != 0xFFFF && id2 != 0xFFFF && (id1 | id2) != 0).then_some((id1, id2))
    }

    fn kmrn_read(self, offset: u8) -> u16 {
        self.r.w32(KMRNCTRLSTA, kmrn_read(offset));
        self.r.flush();
        delay_us(2);
        self.r.r32(KMRNCTRLSTA) as u16
    }

    fn kmrn_write(self, offset: u8, v: u16) {
        self.r.w32(KMRNCTRLSTA, kmrn_write(offset, v));
        self.r.flush();
        delay_us(2);
    }

    /// Take the PHY from firmware/ME for a while (`acquire_phy` of each MAC
    /// type). `false` — not granted; the caller does not touch the PHY.
    fn acquire(self) -> bool {
        let r = self.r;
        match self.mac {
            m if m.ich() => {
                // Software flag: wait for whoever holds it, then take it and
                // see that it stuck (the ME may hold it across a reset).
                if !r.wait(100_000, |r| r.r32(EXTCNF_CTRL) & EXTCNF_CTRL_SWFLAG == 0) {
                    return false;
                }
                r.modify(EXTCNF_CTRL, 0, EXTCNF_CTRL_SWFLAG);
                if r.wait(1_000_000, |r| r.r32(EXTCNF_CTRL) & EXTCNF_CTRL_SWFLAG != 0) {
                    true
                } else {
                    r.modify(EXTCNF_CTRL, EXTCNF_CTRL_SWFLAG, 0);
                    false
                }
            }
            Mac::M82573 | Mac::M82574 | Mac::M82583 => {
                // MDIO software ownership: set until it latches.
                for _ in 0..200 {
                    r.modify(EXTCNF_CTRL, 0, EXTCNF_CTRL_SWFLAG);
                    if r.r32(EXTCNF_CTRL) & EXTCNF_CTRL_SWFLAG != 0 {
                        return true;
                    }
                    delay_ms(2);
                }
                false
            }
            Mac::M82571 | Mac::M82572 => self.swsm_get(),
            m if m.driver() == Driver::Igb => {
                let mask = swfw_phy_mask(self.function);
                for _ in 0..200 {
                    if !self.swsm_get() {
                        return false;
                    }
                    let sync = r.r32(SW_FW_SYNC);
                    if sync & (mask | (mask << 16)) == 0 {
                        r.w32(SW_FW_SYNC, sync | mask);
                        self.swsm_put();
                        return true;
                    }
                    self.swsm_put();
                    delay_ms(5);
                }
                false
            }
            _ => true,
        }
    }

    fn release(self) {
        let r = self.r;
        match self.mac {
            m if m.ich() => r.modify(EXTCNF_CTRL, EXTCNF_CTRL_SWFLAG, 0),
            Mac::M82573 | Mac::M82574 | Mac::M82583 => r.modify(EXTCNF_CTRL, EXTCNF_CTRL_SWFLAG, 0),
            Mac::M82571 | Mac::M82572 => self.swsm_put(),
            m if m.driver() == Driver::Igb => {
                if self.swsm_get() {
                    r.modify(SW_FW_SYNC, swfw_phy_mask(self.function), 0);
                    self.swsm_put();
                }
            }
            _ => {}
        }
    }

    /// The hardware semaphore of 82571/igb: `SMBI`, then the latched `SWESMBI`.
    fn swsm_get(self) -> bool {
        let r = self.r;
        if !r.wait(100_000, |r| r.r32(SWSM) & SWSM_SMBI == 0) {
            return false;
        }
        for _ in 0..2000 {
            r.modify(SWSM, 0, SWSM_SWESMBI);
            if r.r32(SWSM) & SWSM_SWESMBI != 0 {
                return true;
            }
            delay_us(50);
        }
        self.swsm_put();
        false
    }

    fn swsm_put(self) {
        self.r.modify(SWSM, SWSM_SMBI | SWSM_SWESMBI, 0);
    }

    /// Run a sequence from `intel_nic` (owner taken by the caller).
    /// `false` — a PHY access failed (the rest still ran).
    fn run<'a>(self, ops: impl IntoIterator<Item = &'a Op>) -> bool {
        let mut ok = true;
        for op in ops {
            match *op {
                Op::Mac { reg, clear, set } => self.r.modify(reg, clear, set),
                Op::Phy { reg, clear, set } => match self.hv_read(reg) {
                    Some(v) => ok &= self.hv_write(reg, (v & !clear) | set).is_some(),
                    None => ok = false,
                },
                Op::Kmrn { offset, clear, set } => {
                    let v = self.kmrn_read(offset);
                    self.kmrn_write(offset, (v & !clear) | set);
                }
                Op::DelayUs(us) => delay_us(u64::from(us)),
            }
        }
        ok
    }
}

// ---------------------------------------------------------------------------
// The card
// ---------------------------------------------------------------------------

pub struct IntelGbe {
    regs: Regs,
    model: &'static Model,
    phy: Phy,
    format: Format,
    device: Device,
    rx_ring: DmaBuffer,
    tx_ring: DmaBuffer,
    rx_pool: DmaBuffer,
    tx_pool: DmaBuffer,
    rx_count: usize,
    rx_next: usize,
    tx_next: usize,
    interrupts: bool,
    overflow_told: u32,
    link: LinkState,
    link_checked_ns: u64,
    mac: [u8; 6],
    stats: Stats,
}

// SAFETY: as `e1000`/`r8169`: only its own DMA buffers and register window,
// used under the interface lock.
unsafe impl Send for IntelGbe {}

impl IntelGbe {
    /// Find a driven card and start it.
    ///
    /// # Safety
    ///
    /// The kernel runs on its own page tables, `root` is the live PCI bus.
    pub unsafe fn probe(root: &pci::Root) -> Result<Self, IntelError> {
        // SAFETY: contract of the function.
        let (device, model) = unsafe { find(root) }.ok_or(IntelError::NoCard)?;
        let tag = model.driver().name();
        let mac_type = model.mac;
        let bar = device.memory_bar(0).ok_or(IntelError::BadBar)?;
        if device.memory_bar_size(0).is_some_and(|size| (size as usize) < WINDOW) {
            return Err(IntelError::BadBar);
        }
        // SAFETY: the card does not know any ring address yet.
        unsafe { device.enable_bus_master() };
        // SAFETY: contract of the function.
        let r = unsafe { map_window(bar, WINDOW) }?;
        let status = r.r32(STATUS);
        if status == u32::MAX {
            return Err(IntelError::Dead);
        }
        let function = (status & STATUS_FUNC_MASK) >> STATUS_FUNC_SHIFT;
        let me = mac_type.ich() && r.r32(FWSM) & FWSM_FW_VALID != 0;
        kprintln!(
            "  {tag:<12}: {} at {} 8086:{:04x} ({} MAC{}), function {function}",
            model.chip,
            device.address,
            device.device,
            mac_type.name(),
            if !mac_type.ich() {
                ""
            } else if me {
                ", management engine firmware active"
            } else {
                ", no management engine firmware"
            },
        );

        // Interrupts closed and cleared until `enable_interrupts`.
        r.w32(IMC, u32::MAX);
        if mac_type.driver() == Driver::Igb {
            r.w32(EIMC, u32::MAX);
        }
        let _ = r.r32(ICR);

        let mut phy = Phy { r, mac: mac_type, function, addr: 1 };
        if mac_type.pch() {
            pch_phy_init(phy, model, tag, me);
        }
        if matches!(mac_type, Mac::M82571 | Mac::M82572 | Mac::M82573 | Mac::M82574 | Mac::M82583) {
            // Linux turns ASPM L0s/L1 off on these (`FLAG2_DISABLE_ASPM_*`).
            // SAFETY: configuration space of this card.
            unsafe { pcie_aspm_off(&device) };
        }
        if mac_type.at_least(Mac::Spt) {
            r.modify(FEXTNVM11, 0, FEXTNVM11_DISABLE_MULR_FIX);
            if device.config32(PCICFG_DESC_RING_STATUS) as u16 & FLUSH_DESC_REQUIRED != 0 {
                kprintln!("  {tag:<12}: the card asks for a descriptor ring flush before reset (left to the reset)");
            }
        }

        if mac_type.driver() == Driver::Igb {
            reset_igb(r, mac_type)?;
        } else {
            reset_e1000e(phy, me)?;
        }
        phy.run(intel_nic::init::after_reset(mac_type));
        // Tell the firmware a driver owns the card now.
        if mac_type == Mac::M82573 {
            r.modify(SWSM, 0, SWSM_DRV_LOAD);
        } else {
            r.modify(CTRL_EXT, 0, CTRL_EXT_DRV_LOAD);
        }
        setup_link(&mut phy, tag);

        let mac = read_mac(r, model, function, tag);
        let rx_ring = dma::alloc(RX_RING * desc::DESC_SIZE).map_err(IntelError::NoMemory)?;
        let tx_ring = dma::alloc(TX_RING * desc::DESC_SIZE).map_err(IntelError::NoMemory)?;
        let (rx_pool, rx_count) = match dma::alloc(RX_RING * BUFFER) {
            Ok(pool) => (pool, RX_RING),
            Err(_) => (dma::alloc(RX_RING_SMALL * BUFFER).map_err(IntelError::NoMemory)?, RX_RING_SMALL),
        };
        let tx_pool = dma::alloc(TX_RING * BUFFER).map_err(IntelError::NoMemory)?;
        rx_ring.zero();
        tx_ring.zero();

        let format = if mac_type.driver() == Driver::Igb { Format::Advanced } else { Format::Legacy };
        let mut card = Self {
            regs: r,
            model,
            phy,
            format,
            device,
            rx_ring,
            tx_ring,
            rx_pool,
            tx_pool,
            rx_count,
            rx_next: 0,
            tx_next: 0,
            interrupts: false,
            overflow_told: 0,
            link: link::link_state(0),
            link_checked_ns: 0,
            mac,
            stats: Stats::default(),
        };
        for index in 0..card.rx_count {
            card.give_rx(index);
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        if format == Format::Advanced {
            card.start_igb();
        } else {
            card.start_e1000e();
        }
        RUNNING.store(ids::MODELS.iter().position(|m| m.device == model.device).map_or(0, |i| i + 1), Ordering::Relaxed);

        // SAFETY: the window is mapped, the card is running.
        card.interrupts = unsafe { card.enable_interrupts() };
        if !card.interrupts && mac_type.at_least(Mac::Spt) {
            // Legacy interrupts and polling on SPT+ (Linux, `int_mode == 0`):
            // keep the side clock and the IOSF sideband clock running.
            r.modify(FEXTNVM7, 0, FEXTNVM7_SIDE_CLK_UNGATE);
            r.modify(FEXTNVM9, 0, FEXTNVM9_IOSFSB_CLKGATE_DIS | FEXTNVM9_IOSFSB_CLKREQ_DIS);
        }
        let now = link::link_state(r.r32(STATUS));
        card.link = now;
        card.link_changed(now);
        kprintln!(
            "  {tag:<12}: started, address {}, link {}, {} receive descriptors{}",
            super::eth::Display(mac),
            describe(now),
            card.rx_count,
            if mac_type.pch() { ", K1 off" } else { "" }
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

    /// `e1000e` or `igb`.
    #[must_use]
    pub const fn driver_name(&self) -> &'static str {
        self.model.mac.driver().name()
    }

    #[must_use]
    pub fn link_up(&self) -> bool {
        self.regs.r32(STATUS) & STATUS_LU != 0
    }

    fn desc(ring: &DmaBuffer, index: usize) -> *mut u64 {
        // SAFETY: the ring holds `count * DESC_SIZE` bytes, the index is in range.
        unsafe { ring.as_ptr::<u8>().add(index * desc::DESC_SIZE).cast::<u64>() }
    }

    /// Hand receive slot `index` (back) to the card's ring memory.
    fn give_rx(&self, index: usize) {
        let d = Self::desc(&self.rx_ring, index);
        let [lo, hi] = desc::rx_give(self.rx_pool.phys().as_u64() + (index * BUFFER) as u64);
        // SAFETY: the descriptor is inside the ring.
        unsafe {
            d.write_volatile(lo);
            d.add(1).write_volatile(hi);
        }
    }

    /// e1000e: legacy descriptors, `RCTL` 2 KiB buffers, CRC stripped.
    fn start_e1000e(&self) {
        let r = self.regs;
        let tx = self.tx_ring.phys().as_u64();
        let rx = self.rx_ring.phys().as_u64();
        r.w32(TDBAL, tx as u32);
        r.w32(TDBAH, (tx >> 32) as u32);
        r.w32(TDLEN, (TX_RING * desc::DESC_SIZE) as u32);
        r.w32(TDH, 0);
        r.w32(TDT, 0);
        r.w32(TIPG, TIPG_DEFAULT);
        let tctl = r.r32(TCTL) & !(TCTL_CT_MASK | TCTL_COLD_MASK);
        r.w32(
            TCTL,
            tctl | TCTL_EN
                | TCTL_PSP
                | TCTL_RTLC
                | (COLLISION_THRESHOLD << TCTL_CT_SHIFT)
                | (COLLISION_DISTANCE << TCTL_COLD_SHIFT),
        );

        // No receive delay timers; at most ~20000 interrupts a second.
        r.w32(RDTR, 0);
        r.w32(RADV, 0);
        r.w32(ITR, link::itr_for(20_000));
        r.modify(RFCTL, RFCTL_EXTEN, 0);
        r.w32(RDBAL, rx as u32);
        r.w32(RDBAH, (rx >> 32) as u32);
        r.w32(RDLEN, (self.rx_count * desc::DESC_SIZE) as u32);
        r.w32(RDH, 0);
        r.w32(RDT, (self.rx_count - 1) as u32);
        let keep = r.r32(RCTL)
            & !(RCTL_LBM_MASK
                | RCTL_RDMTS_MASK
                | RCTL_DTYP_MASK
                | RCTL_MO_MASK
                | RCTL_SZ_MASK
                | RCTL_BSEX
                | RCTL_LPE
                | RCTL_SBP
                | RCTL_UPE
                | RCTL_VFE);
        // Broadcast and every multicast (mDNS, LLMNR, WSD of the SMB
        // discovery); the filter table stays empty.
        r.w32(RCTL, keep | RCTL_EN | RCTL_BAM | RCTL_MPE | RCTL_SECRC);
        r.flush();
    }

    /// igb: advanced descriptors through `SRRCTL`, queue enables polled.
    fn start_igb(&self) {
        let r = self.regs;
        let mac = self.model.mac;
        r.w32(RXDCTL, 0);
        r.w32(TXDCTL0, 0);
        r.flush();
        delay_ms(10);

        let tx = self.tx_ring.phys().as_u64();
        r.w32(TDLEN, (TX_RING * desc::DESC_SIZE) as u32);
        r.w32(TDBAL, tx as u32);
        r.w32(TDBAH, (tx >> 32) as u32);
        r.w32(TDH, 0);
        r.w32(TDT, 0);
        let pthresh = if mac.at_least(Mac::I210) { 20 } else { 8 };
        r.w32(TXDCTL0, link::igb_xdctl(pthresh, 1, 1));
        let tctl = r.r32(TCTL) & !(TCTL_CT_MASK | TCTL_COLD_MASK);
        r.w32(
            TCTL,
            tctl | TCTL_EN
                | TCTL_PSP
                | TCTL_RTLC
                | (COLLISION_THRESHOLD << TCTL_CT_SHIFT)
                | (COLLISION_DISTANCE << TCTL_COLD_SHIFT),
        );

        // One queue: no RSS, no VMDq.
        r.w32(MRQC, 0);
        let keep = r.r32(RCTL)
            & !(RCTL_LBM_MASK | RCTL_RDMTS_MASK | RCTL_MO_MASK | RCTL_SZ_MASK | RCTL_LPE | RCTL_SBP | RCTL_UPE | RCTL_VFE);
        r.w32(RCTL, keep | RCTL_EN | RCTL_BAM | RCTL_MPE | RCTL_SECRC);
        let rx = self.rx_ring.phys().as_u64();
        r.w32(RDBAL, rx as u32);
        r.w32(RDBAH, (rx >> 32) as u32);
        r.w32(RDLEN, (self.rx_count * desc::DESC_SIZE) as u32);
        r.w32(RDH, 0);
        r.w32(RDT, 0);
        r.w32(SRRCTL, link::SRRCTL_ONEBUF_2K);
        if mac.at_least(Mac::M82576) {
            r.modify(VMOLR0, 0, VMOLR_AUPE | VMOLR_BAM);
        }
        r.w32(RXDCTL, link::igb_xdctl(8, 8, 1));
        let tag = self.driver_name();
        if !r.wait(10_000, |r| r.r32(RXDCTL) & XDCTL_QUEUE_ENABLE != 0) {
            kprintln!("  {tag:<12}: receive queue 0 did not report enabled");
        }
        if !r.wait(10_000, |r| r.r32(TXDCTL0) & XDCTL_QUEUE_ENABLE != 0) {
            kprintln!("  {tag:<12}: transmit queue 0 did not report enabled");
        }
        // The tail goes after the enable (82576: a tail written to a disabled
        // queue is lost).
        r.w32(RDT, (self.rx_count - 1) as u32);
        r.w32(EITR0, link::eitr_us(50));
        r.flush();
    }

    /// MSI, else MSI-X (vector 0 for everything), else INTx, else polling.
    ///
    /// # Safety
    ///
    /// The window is mapped, the card is running.
    unsafe fn enable_interrupts(&self) -> bool {
        let r = self.regs;
        let tag = self.driver_name();
        let mac = self.model.mac;
        let device = &self.device;
        let msi = device.msi();
        // 82574 and igb 82576+ know how to route causes to an MSI-X vector.
        let msix = if msi.is_none() && (mac == Mac::M82574 || mac.at_least(Mac::M82576)) { device.msix() } else { None };
        if msi.is_none() && msix.is_none() {
            CARD.store(r.0, Ordering::Relaxed);
            MSIX.store(false, Ordering::Relaxed);
            let Some(gsi) = crate::irq::routing::request(device, on_interrupt) else {
                CARD.store(0, Ordering::Relaxed);
                kprintln!("  {tag:<12}: no MSI and no known interrupt line; frames will be polled for");
                return false;
            };
            let _ = r.r32(ICR);
            r.w32(IMS, CAUSES);
            kprintln!("  {tag:<12}: INTx on GSI {gsi}, frames arrive by interrupt");
            return true;
        }
        let table = match &msix {
            Some(x) => {
                let span = x.table_offset as usize + pci::MSIX_ENTRY_SIZE * usize::from(x.vectors);
                let Some(phys) = device.memory_bar(x.bir) else {
                    kprintln!("  {tag:<12}: MSI-X table BAR {} is not memory; frames will be polled for", x.bir);
                    return false;
                };
                // SAFETY: device memory of this card.
                match unsafe { map_window(phys, span.next_multiple_of(4096)) } {
                    Ok(t) => t.0 + x.table_offset as usize,
                    Err(_) => {
                        kprintln!("  {tag:<12}: cannot map the MSI-X table; frames will be polled for");
                        return false;
                    }
                }
            }
            None => 0,
        };
        let Some((address, data)) = crate::arch::interrupts::alloc_msi(on_interrupt) else {
            kprintln!("  {tag:<12}: no MSI target on this machine; frames will be polled for");
            return false;
        };
        CARD.store(r.0, Ordering::Relaxed);
        MSIX.store(msix.is_some(), Ordering::Relaxed);
        let _ = r.r32(ICR);
        let kind = if let Some(msi) = &msi {
            // SAFETY: contract of the function; the handler is installed.
            unsafe { device.set_msi_vector(msi, address, data) };
            r.w32(IMS, CAUSES);
            "MSI"
        } else if let Some(x) = &msix {
            // SAFETY: the table is mapped, vector 0 exists, handler installed.
            unsafe { device.set_msix_vector(x, table, 0, address, data) };
            if mac == Mac::M82574 {
                r.w32(IVAR_82574, link::IVAR_82574_ONE_VECTOR);
                r.w32(IMS, CAUSES | ICR_RXQ0 | ICR_OTHER);
            } else {
                // Queue 0 and "other" (link) on vector 0, auto-cleared in
                // EICR, never auto-masked; ICR cleared on read.
                r.w32(GPIE, GPIE_MSIX_MODE | GPIE_PBA | GPIE_NSICR);
                r.w32(IVAR0, link::igb_ivar0(0));
                r.w32(IVAR_MISC, link::igb_ivar_misc(0));
                r.w32(EIAC, 1);
                r.w32(EIAM, 0);
                r.w32(EIMS, 1);
                r.w32(IMS, ICR_LSC);
            }
            "MSI-X"
        } else {
            unreachable!()
        };
        r.flush();
        kprintln!("  {tag:<12}: {kind} -> {address:#018x} data {data:#x}, frames arrive by interrupt");
        true
    }

    /// The link changed (or the card just started): log it and apply what
    /// depends on the speed.
    fn link_changed(&self, now: LinkState) {
        let r = self.regs;
        let mac = self.model.mac;
        if let Some(ipgt) = link::ipgt(mac, now) {
            r.modify(TIPG, TIPG_IPGT_MASK, ipgt);
        }
        if mac.at_least(Mac::Spt) && now.up && self.phy.acquire() {
            if let Some(gap) = self.phy.hv_read(phy::I219_PTR_GAP).and_then(|v| phy::i219_ptr_gap(now.mbps, v)) {
                let _ = self.phy.hv_write(phy::I219_PTR_GAP, gap);
            }
            self.phy.release();
        }
        if mac.at_least(Mac::Lpt) {
            let caps = self.device.config32(PCI_LTR_CAP_LPT);
            if let Some(ltrv) = link::ltrv(now, r.r32(PBA), MAX_FRAME, caps as u16, (caps >> 16) as u16) {
                r.w32(LTRV, ltrv);
            }
        }
    }

    /// The ring is empty: acknowledge causes when polled, report overflows
    /// and link changes.
    fn idle_housekeeping(&mut self) {
        if !self.interrupts {
            note_causes(self.regs.r32(ICR));
        }
        let tag = self.driver_name();
        let seen = OVERFLOWS.load(Ordering::Relaxed);
        if seen > self.overflow_told && (self.overflow_told == 0 || seen >= self.overflow_told.saturating_mul(10)) {
            self.overflow_told = seen;
            kprintln!(
                "  {tag:<12}: receive ring overflowed {seen} time(s) ({} descriptors, {}, {} interrupts)",
                self.rx_count,
                if self.interrupts { "interrupts" } else { "polled" },
                INTERRUPTS.load(Ordering::Relaxed)
            );
        }
        let now_ns = crate::time::uptime_ns();
        let event = LINK_EVENTS.swap(0, Ordering::Relaxed) != 0;
        if event || now_ns.saturating_sub(self.link_checked_ns) >= 500_000_000 {
            self.link_checked_ns = now_ns;
            let now = link::link_state(self.regs.r32(STATUS));
            let same = now.up == self.link.up && (!now.up || (now.mbps, now.full_duplex) == (self.link.mbps, self.link.full_duplex));
            if !same {
                self.link = now;
                kprintln!("  {tag:<12}: link {}", describe(now));
                self.link_changed(now);
            }
        }
    }
}

impl Card for IntelGbe {
    fn name(&self) -> &'static str {
        self.driver_name()
    }

    fn link(&self) -> Option<(bool, u32)> {
        let state = link::link_state(self.regs.r32(STATUS));
        Some((state.up, state.mbps))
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
        let d = Self::desc(&self.tx_ring, index);
        // SAFETY: the descriptor is inside the ring.
        if !desc::tx_free(unsafe { d.add(1).read_volatile() }) {
            self.stats.tx_dropped += 1;
            return Err(CardError::Busy);
        }
        // SAFETY: the pool holds `TX_RING * BUFFER` bytes; the length is checked.
        unsafe {
            let buffer = self.tx_pool.as_ptr::<u8>().add(index * BUFFER);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
        }
        let phys = self.tx_pool.phys().as_u64() + (index * BUFFER) as u64;
        let [lo, hi] = desc::tx_give(self.format, phys, frame.len());
        // SAFETY: the descriptor is inside the ring; the card reads it only
        // after the tail moves.
        unsafe {
            d.write_volatile(lo);
            d.add(1).write_volatile(hi);
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        self.tx_next = (index + 1) % TX_RING;
        self.regs.w32(TDT, self.tx_next as u32);
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let index = self.rx_next;
        let d = Self::desc(&self.rx_ring, index);
        // SAFETY: the descriptor is inside the ring.
        let hi = unsafe { d.add(1).read_volatile() };
        let rx = desc::rx_status(self.format, hi, FRAME_MAX);
        if rx == Rx::Empty {
            self.idle_housekeeping();
            return None;
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        let taken = match rx {
            Rx::Frame(length) => {
                // SAFETY: the buffer is allocated, the length checked.
                unsafe {
                    let buffer = self.rx_pool.as_ptr::<u8>().add(index * BUFFER);
                    core::ptr::copy_nonoverlapping(buffer, frame.as_mut_ptr(), length);
                }
                self.stats.rx_frames += 1;
                self.stats.rx_bytes += length as u64;
                Some(length)
            }
            _ => {
                self.stats.rx_dropped += 1;
                None
            }
        };
        self.give_rx(index);
        core::sync::atomic::fence(Ordering::SeqCst);
        self.rx_next = (index + 1) % self.rx_count;
        self.regs.w32(RDT, desc::rx_tail_after(index) as u32);
        taken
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
            if let Some(model) = ids::lookup(device.vendor, device.device).filter(|m| m.driven()) {
                found = Some((*device, model));
                return false;
            }
            true
        });
    }
    found
}

/// Is there a card this driver runs (for the probe order in `net`).
///
/// # Safety
///
/// As [`pci::for_each`].
pub unsafe fn present(root: &pci::Root) -> bool {
    // SAFETY: contract of the function.
    unsafe { find(root) }.is_some()
}

/// Stop DMA before a reset (`e1000e_disable_pcie_master`): a reset in the
/// middle of a PCIe transaction can hang the bus.
fn disable_pcie_master(r: Regs) {
    r.modify(CTRL, 0, CTRL_GIO_MASTER_DISABLE);
    let _ = r.wait(80_000, |r| r.r32(STATUS) & STATUS_GIO_MASTER_ENABLE == 0);
}

/// Wait for the NVM/PHY configuration after a reset (`get_cfg_done`).
fn config_done(r: Regs, mac: Mac) {
    delay_ms(10);
    if mac.at_least(Mac::Ich10) {
        let _ = r.wait(150_000, |r| r.r32(STATUS) & STATUS_LAN_INIT_DONE != 0);
        r.modify(STATUS, STATUS_LAN_INIT_DONE, 0);
    } else {
        let _ = r.wait(10_000, |r| r.r32(EECD) & EECD_AUTO_RD != 0);
    }
    if mac.ich() {
        let status = r.r32(STATUS);
        if status & STATUS_PHYRA != 0 {
            r.w32(STATUS, status & !STATUS_PHYRA);
        }
    }
}

/// The ME may forbid PHY resets: `FWSM.RSPCIPHY` clear (Linux polls 300 ms).
fn reset_blocked(r: Regs) -> bool {
    !r.wait(300_000, |r| r.r32(FWSM) & FWSM_RSPCIPHY != 0)
}

/// Reset of the e1000e MACs (`e1000_reset_hw_ich8lan` / `_82571`).
fn reset_e1000e(phy: Phy, me: bool) -> Result<(), IntelError> {
    let r = phy.r;
    let mac = phy.mac;
    disable_pcie_master(r);
    r.w32(IMC, u32::MAX);
    r.w32(RCTL, 0);
    r.w32(TCTL, TCTL_PSP);
    r.flush();
    delay_ms(10);
    if mac.ich() {
        // MAC only (see the module comment): the PHY keeps what the firmware
        // configured. The software flag is held across the reset, which
        // clears it.
        let _ = me;
        let owned = phy.acquire();
        r.w32(CTRL, r.r32(CTRL) | CTRL_RST);
        // No flush here: reading too soon hangs the hardware (Linux).
        delay_ms(20);
        if owned && r.r32(EXTCNF_CTRL) & EXTCNF_CTRL_SWFLAG != 0 {
            phy.release();
        }
    } else {
        let owned = matches!(mac, Mac::M82573 | Mac::M82574 | Mac::M82583) && phy.acquire();
        r.w32(CTRL, r.r32(CTRL) | CTRL_RST);
        delay_ms(1);
        if owned {
            phy.release();
        }
    }
    if !r.wait(100_000, |r| r.r32(CTRL) & CTRL_RST == 0) {
        return Err(IntelError::ResetTimeout);
    }
    config_done(r, mac);
    if !mac.ich() {
        // 82571/2/3/4: the PHY configuration from the NVM runs after AUTO_RD.
        delay_ms(25);
    }
    r.w32(IMC, u32::MAX);
    let _ = r.r32(ICR);
    if mac.ich() {
        r.modify(KABGTXD, 0, KABGTXD_BGSQLBIAS);
    }
    Ok(())
}

/// Reset of igb (`igb_reset_hw_82575` / `_82580`).
fn reset_igb(r: Regs, mac: Mac) -> Result<(), IntelError> {
    disable_pcie_master(r);
    r.w32(IMC, u32::MAX);
    r.w32(EIMC, u32::MAX);
    r.w32(RCTL, 0);
    r.w32(TCTL, TCTL_PSP);
    r.flush();
    delay_ms(10);
    r.w32(CTRL, r.r32(CTRL) | CTRL_RST);
    delay_ms(2);
    if !r.wait(100_000, |r| r.r32(CTRL) & CTRL_RST == 0) {
        return Err(IntelError::ResetTimeout);
    }
    // No NVM (I211, flashless I210) means no AUTO_RD: not an error.
    let _ = r.wait(10_000, |r| r.r32(EECD) & EECD_AUTO_RD != 0);
    if mac.at_least(Mac::M82580) {
        r.w32(STATUS, STATUS_DEV_RST_SET);
    }
    r.w32(IMC, u32::MAX);
    r.w32(EIMC, u32::MAX);
    let _ = r.r32(ICR);
    Ok(())
}

/// Toggle `LANPHYPC`: power-cycles the PHY into PCIe (non-SMBus) mode.
fn toggle_lanphypc(r: Regs, mac: Mac) {
    r.modify(FEXTNVM3, FEXTNVM3_PHY_CFG_COUNTER_MASK, FEXTNVM3_PHY_CFG_COUNTER_50MSEC);
    let ctrl = (r.r32(CTRL) | CTRL_LANPHYPC_OVERRIDE) & !CTRL_LANPHYPC_VALUE;
    r.w32(CTRL, ctrl);
    r.flush();
    delay_us(15);
    r.w32(CTRL, ctrl & !CTRL_LANPHYPC_OVERRIDE);
    r.flush();
    if mac.at_least(Mac::Lpt) {
        let _ = r.wait(100_000, |r| r.r32(CTRL_EXT) & CTRL_EXT_LPCD != 0);
        delay_ms(30);
    } else {
        delay_ms(50);
    }
}

/// Pulse the PHY reset (`e1000e_phy_hw_reset_generic`) and wait for its
/// configuration.
fn phy_hw_reset(r: Regs, mac: Mac) {
    let ctrl = r.r32(CTRL);
    r.w32(CTRL, ctrl | CTRL_PHY_RST);
    r.flush();
    delay_us(100);
    r.w32(CTRL, ctrl);
    r.flush();
    delay_us(150);
    config_done(r, mac);
}

/// PHY reachable over MDIC; on LPT+ without ME also unforce SMBus.
fn pch_accessible(phy: Phy, me: bool) -> bool {
    let reachable = (0..2).any(|_| phy.id().is_some());
    if reachable && phy.mac.at_least(Mac::Lpt) && !me {
        phy.run(phy::UNFORCE_SMBUS);
    }
    reachable
}

/// Steps 1–2 of the module comment: out of ULP, out of SMBus mode.
fn pch_phy_init(phy: Phy, model: &Model, tag: &str, me: bool) {
    let r = phy.r;
    let mac = phy.mac;
    if ids::ulp_capable(model) {
        if me {
            r.modify(H2ME, H2ME_ULP, H2ME_ENFORCE_SETTINGS);
            let done = r.wait(2_500_000, |r| r.r32(FWSM) & FWSM_ULP_CFG_DONE == 0);
            r.modify(H2ME, H2ME_ENFORCE_SETTINGS, 0);
            if !done {
                kprintln!("  {tag:<12}: the management engine did not take the PHY out of ULP in 2.5 s");
            }
        } else if phy.acquire() {
            toggle_lanphypc(r, mac);
            let mut reachable = phy.hv_read(phy::CV_SMB_CTRL).is_some();
            if !reachable {
                // The MAC may be in PCIe mode while the PHY talks SMBus.
                r.modify(CTRL_EXT, 0, CTRL_EXT_FORCE_SMBUS);
                delay_ms(50);
                reachable = phy.hv_read(phy::CV_SMB_CTRL).is_some();
            }
            let cleared = reachable && phy.run(phy::ULP_EXIT);
            phy.release();
            if reachable {
                phy_hw_reset(r, mac);
                delay_ms(50);
            }
            if !cleared {
                kprintln!("  {tag:<12}: ULP exit: the PHY did not answer over MDIC");
            }
        }
    }
    if !phy.acquire() {
        kprintln!("  {tag:<12}: the software flag stays with the firmware; PHY not checked");
        return;
    }
    let mut reachable = pch_accessible(phy, me);
    if !reachable && mac.at_least(Mac::Lpt) {
        r.modify(CTRL_EXT, 0, CTRL_EXT_FORCE_SMBUS);
        delay_ms(50);
        reachable = pch_accessible(phy, me);
    }
    if !reachable && !(mac == Mac::Pch && me) {
        if reset_blocked(r) {
            kprintln!("  {tag:<12}: the PHY does not answer and the management engine blocks the LANPHYPC toggle");
        } else {
            toggle_lanphypc(r, mac);
            reachable = pch_accessible(phy, me);
            if !reachable && mac.at_least(Mac::Lpt) {
                r.modify(CTRL_EXT, CTRL_EXT_FORCE_SMBUS, 0);
                reachable = pch_accessible(phy, me);
            }
        }
    }
    phy.release();
    if !reachable {
        kprintln!("  {tag:<12}: the PHY does not answer over MDIC (SMBus mode?); the link may stay down");
    }
}

/// Link up by auto-negotiation: SLU, no forced speed; on the chipset parts
/// Kumeran timeouts and K1 off; on igb "go link disconnect" off; the PHY
/// powered up and negotiating (written only when something is wrong).
fn setup_link(phy: &mut Phy, tag: &str) {
    let r = phy.r;
    let mac = phy.mac;
    r.modify(CTRL, CTRL_FRCSPD | CTRL_FRCDPX, CTRL_SLU);
    if mac.at_least(Mac::M82580) && mac.driver() == Driver::Igb {
        r.modify(PHY_POWER_MGMT, PM_GO_LINKD, 0);
    }
    if !phy.acquire() {
        kprintln!("  {tag:<12}: the PHY is held by the firmware; left as it is");
        return;
    }
    if mac.ich() {
        phy.kmrn_write(KMRN_TIMEOUTS, 0xFFFF);
        let inband = phy.kmrn_read(KMRN_INBAND_PARAM);
        phy.kmrn_write(KMRN_INBAND_PARAM, inband | 0x3F);
    }
    if !mac.pch() {
        // Which address the PHY answers on: 1 on most, 2 on the 82567 (BM).
        phy.addr = [1u8, 2].into_iter().find(|&addr| (Phy { addr, ..*phy }).id().is_some()).unwrap_or(1);
    }
    let k1 = phy::k1_off(mac);
    if !k1.is_empty() {
        phy.run(k1);
        // `e1000_configure_k1_ich8lan`: the MAC must see the new K1 setting —
        // force the speed bits off with the speed bypass for a moment.
        let ctrl = r.r32(CTRL);
        let ctrl_ext = r.r32(CTRL_EXT);
        r.w32(CTRL, (ctrl & !(CTRL_SPD_1000 | CTRL_SPD_100)) | CTRL_FRCSPD);
        r.w32(CTRL_EXT, ctrl_ext | CTRL_EXT_SPD_BYPS);
        r.flush();
        delay_us(40);
        r.w32(CTRL, ctrl);
        r.w32(CTRL_EXT, ctrl_ext);
        r.flush();
        delay_us(40);
    }
    match (phy.id(), phy.read(phy::MII_BMCR), phy.read(phy::MII_BMSR), phy.read(phy::MII_ADVERTISE)) {
        (Some((id1, id2)), Some(bmcr), Some(bmsr), Some(adv)) => {
            let gigabit = bmsr & 0x0100 != 0;
            let ctrl1000 = if gigabit { phy.read(phy::MII_CTRL1000).unwrap_or(phy::ADVERTISE_1000FULL) } else { 0 };
            let fix = phy::phy_fix(bmcr, adv, ctrl1000, gigabit);
            if let Some(v) = fix.advertise {
                let _ = phy.write(phy::MII_ADVERTISE, v);
            }
            if let Some(v) = fix.ctrl1000 {
                let _ = phy.write(phy::MII_CTRL1000, v);
            }
            // igb: the MAC reset leaves the link down until negotiation is
            // restarted (QEMU's 82576 stays down for good otherwise); Linux
            // restarts it on every card (`igb_copper_link_autoneg`).
            let restart = fix.bmcr.or_else(|| {
                (mac.driver() == Driver::Igb).then_some((bmcr & !(phy::BMCR_PDOWN | phy::BMCR_RESET)) | phy::BMCR_ANENABLE | phy::BMCR_ANRESTART)
            });
            if let Some(v) = restart {
                let _ = phy.write(phy::MII_BMCR, v);
            }
            kprintln!(
                "  {tag:<12}: PHY {id1:04x}:{id2:04x}{}, BMCR {bmcr:#06x} BMSR {bmsr:#06x}{}",
                if mac.pch() { String::new() } else { alloc::format!(" at address {}", phy.addr) },
                if restart.is_some() { ", auto-negotiation restarted" } else { "" }
            );
        }
        _ => kprintln!("  {tag:<12}: the PHY did not answer over MDIC; the link is left to the hardware"),
    }
    phy.release();
}

/// The factory address: the receive address register the card loads from
/// its NVM at reset, else the NVM itself through `EERD` (not on the
/// chipset parts, whose NVM is the SPI flash), else a local one.
fn read_mac(r: Regs, model: &Model, function: u32, tag: &str) -> [u8; 6] {
    let valid = |m: &[u8; 6]| *m != [0; 6] && *m != [0xFF; 6] && m[0] & 1 == 0;
    let (low, high) = (r.r32(RAL0), r.r32(RAH0));
    let mut mac = [0u8; 6];
    mac[..4].copy_from_slice(&low.to_le_bytes());
    mac[4..].copy_from_slice(&(high as u16).to_le_bytes());
    if high & RAH_AV != 0 && valid(&mac) {
        write_rar0(r, mac);
        return mac;
    }
    if !model.mac.ich() {
        let mut ok = true;
        for word in 0..3u32 {
            r.w32(EERD, EERD_START | (word << EERD_ADDR_SHIFT));
            if !r.wait(10_000, |r| r.r32(EERD) & EERD_DONE != 0) {
                ok = false;
                break;
            }
            let v = (r.r32(EERD) >> EERD_DATA_SHIFT) as u16;
            mac[word as usize * 2..word as usize * 2 + 2].copy_from_slice(&v.to_le_bytes());
        }
        // The second port of the dual-port parts shares the first's address
        // with the last bit flipped.
        if function == 1 && matches!(model.mac, Mac::M82571 | Mac::M82576) {
            mac[5] ^= 1;
        }
        if ok && valid(&mac) {
            write_rar0(r, mac);
            return mac;
        }
    }
    let seed = crate::time::uptime_ns().to_le_bytes();
    let mac = [0x02, 0x80, seed[0], seed[1], seed[2], seed[3]];
    kprintln!("  {tag:<12}: no factory address, using a local one");
    write_rar0(r, mac);
    mac
}

/// Receive address 0 = our address; the multicast table cleared (every
/// group is taken by `RCTL.MPE`).
fn write_rar0(r: Regs, mac: [u8; 6]) {
    r.w32(RAL0, u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]));
    r.w32(RAH0, u32::from(u16::from_le_bytes([mac[4], mac[5]])) | RAH_AV);
    for word in 0..MTA_WORDS {
        r.w32(MTA + word * 4, 0);
    }
}

/// ASPM L0s/L1 and CLKREQ off in the card's PCIe Link Control.
///
/// # Safety
///
/// `device` is this card.
unsafe fn pcie_aspm_off(device: &Device) {
    let mut express = None;
    device.for_each_capability(|id, at| {
        if id == 0x10 {
            express = Some(at);
            return false;
        }
        true
    });
    let Some(cap) = express else { return };
    let at = cap + 0x10;
    let value = device.config32(at);
    // SAFETY: contract of the function; Link Status (upper half) written as
    // zeros — its bits are write-one-to-clear.
    unsafe { device.write_config32(at, value & 0xffff & !0x0103) };
}

/// Map the register window.
///
/// # Safety
///
/// The kernel runs on its own page tables.
unsafe fn map_window(phys: PhysAddr, size: usize) -> Result<Regs, IntelError> {
    let virt: VirtAddr = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: contract of the function; device registers need `DEVICE`.
    unsafe { crate::arch::map_active(virt, phys, size, flags) }.map_err(|_| IntelError::MapFailed)?;
    Ok(Regs(virt.as_usize()))
}

fn describe(state: LinkState) -> alloc::string::String {
    if state.up {
        alloc::format!("{}M, {} duplex", state.mbps, if state.full_duplex { "full" } else { "half" })
    } else {
        alloc::string::String::from("down")
    }
}

use alloc::string::String;

/// Does the kernel run this card (device list).
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    ids::supports(vendor, device)
}

/// Driver name for a driven card that is not running (device list).
#[must_use]
pub fn driver_for(vendor: u16, device: u16) -> Option<&'static str> {
    ids::driver_for(vendor, device)
}

/// What Windows calls the running card, for «Сетевые подключения».
#[must_use]
pub fn product(driver: &str) -> Option<&'static str> {
    if driver != "e1000e" && driver != "igb" {
        return None;
    }
    match RUNNING.load(Ordering::Relaxed) {
        0 => Some("Intel(R) Ethernet Connection"),
        i => ids::MODELS.get(i - 1).map(|m| m.product),
    }
}
