//! Intel Ethernet Controller I225/I226 (`igc`, 2.5 GbE) — 03.12.2026. The
//! on-board LAN of most Intel boards since Z490 and of many AMD ones
//! (B550/X570S, AM5), mini PCs and NUCs.
//!
//! Like `intel_gbe`, every number lives in the host-tested crate
//! `intel_nic::igc` (ID table, register map, PHY/MMD words, advertisement,
//! pause resolution, LTR, water marks, the early-stepping guard); the
//! descriptors are igb's advanced format (`intel_nic::desc`). Here are the
//! register accesses and their order, after Linux `igc` (6.12):
//!
//! 1. interrupts masked, PTM off (`PTM_CTRL`: the I225 can hang when a PTM
//!    request times out — Linux added locking and timeouts in 2023; we never
//!    enable it);
//! 2. `igc_reset_hw_base`: PCIe master disable, receive/transmit off,
//!    `CTRL.RST`, wait for the NVM auto-read (absent on blank-NVM parts);
//! 3. address from `RAL0/RAH0` (loaded from the NVM by the reset), packet
//!    buffers (`RXPBS`/`TXPBS` defaults), receive addresses and the multicast
//!    table cleared, `DRV_LOAD`, **EEE off** (`IPCNFG`/`EEER` — Linux 6.x
//!    disables EEE on every igc part by default; on the early I225 steppings
//!    EEE made the link drop);
//! 4. PHY: hardware reset through `CTRL.PHY_RST` with `PHPM.RST_COMP`
//!    (unless the management firmware blocks PHY resets), `SW_FW_SYNC`
//!    semaphore around every PHY access, advertisement 10/100/1000 and 2.5G
//!    (MMD 7.32 through `MMDAC`/`MMDAAD`), symmetric+asymmetric pause,
//!    auto-negotiation restarted; flow-control registers;
//! 5. one queue: `TCTL`, `RCTL` (broadcast, all multicast, CRC strip),
//!    rings 256×2 KiB receive (64 if DMA is short) and 64 transmit,
//!    `SRRCTL` one buffer, queue enables; the receive FIFO flush when
//!    manageability receives TCO packets (`igc_rx_fifo_flush_base`);
//! 6. MSI, else MSI-X vector 0 (`GPIE`, `IVAR0`, `IVAR_MISC`), else INTx,
//!    else polling;
//! 7. on every link change: pause resolved from the PHY into
//!    `CTRL.RFCE/TFCE`, LTR thresholds; on an early I225 (PCI revision 1/2)
//!    three 2.5G drops within a minute switch the advertisement to 1000M.
//!
//! Not done: jumbo frames, offloads, RSS (one queue), Wake-on-LAN, PTP/TSN,
//! NVM reads and checksum, suspend.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use alloc::string::String;
use intel_nic::desc::{self, Format, Rx};
use intel_nic::igc::ids::{self, Model, Part};
use intel_nic::igc::link::{self as igc_link, FlapGuard};
use intel_nic::igc::phy::{self, GpyReg, Mdic, Step};
use intel_nic::igc::regs::*;
use intel_nic::link::LinkState;

use super::card::{Card, CardError, FRAME_MAX, Stats};
use crate::kprintln;
use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};

const TAG: &str = "igc";
const TX_RING: usize = 64;
const RX_RING: usize = 256;
const RX_RING_SMALL: usize = 64;
const BUFFER: usize = desc::RX_BUFFER;
/// Largest frame with VLAN tag and FCS (`max_frame_size` at MTU 1500).
const MAX_FRAME: u32 = 1522;
/// Interrupt causes in MSI/INTx mode: link change, receive overrun, ring
/// half empty, receive timer.
const CAUSES: u32 = ICR_LSC | ICR_RXO | ICR_RXDMT0 | ICR_RXT0;

static CARD: AtomicUsize = AtomicUsize::new(0);
static MSIX: AtomicBool = AtomicBool::new(false);
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static OVERFLOWS: AtomicU32 = AtomicU32::new(0);
static LINK_EVENTS: AtomicU32 = AtomicU32::new(0);
/// Index + 1 of the running card's model in `ids::MODELS`.
static RUNNING: AtomicUsize = AtomicUsize::new(0);
/// `clear_semaphore_once`: a stuck `SWSM.SMBI` may be cleared once (I225).
static CLEAR_SEMAPHORE_ONCE: AtomicBool = AtomicBool::new(true);

/// Interrupt from the card: read `ICR` (clears it; on a shared INTx line
/// zero means "not ours") and wake the network task.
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
pub enum IgcError {
    NoCard,
    BadBar,
    MapFailed,
    /// The card answers all ones.
    Dead,
    ResetTimeout,
    NoMemory(DmaError),
}

impl core::fmt::Display for IgcError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoCard => f.write_str("no Intel I225/I226 card on the bus"),
            Self::BadBar => f.write_str("BAR0 is not a memory window of 128 KiB or more"),
            Self::MapFailed => f.write_str("cannot map the register window"),
            Self::Dead => f.write_str("the card answers all ones"),
            Self::ResetTimeout => f.write_str("the card did not come out of reset (CTRL.RST stays set)"),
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

fn uptime_ms() -> u64 {
    crate::time::uptime_ns() / 1_000_000
}

// ---------------------------------------------------------------------------
// Semaphores and the PHY
// ---------------------------------------------------------------------------

/// `igc_put_hw_semaphore`.
fn put_semaphore(r: Regs) {
    r.modify(SWSM, SWSM_SMBI | SWSM_SWESMBI, 0);
}

/// `igc_get_hw_semaphore_i225`: `SMBI` free (cleared once if stuck — a
/// firmware or an earlier driver may have left it), then `SWESMBI` latched.
fn get_semaphore(r: Regs) -> bool {
    let free = |r: Regs| r.r32(SWSM) & SWSM_SMBI == 0;
    if !r.wait(100_000, free) {
        if !CLEAR_SEMAPHORE_ONCE.swap(false, Ordering::Relaxed) {
            return false;
        }
        put_semaphore(r);
        if !r.wait(100_000, free) {
            return false;
        }
    }
    for _ in 0..200 {
        r.modify(SWSM, 0, SWSM_SWESMBI);
        if r.r32(SWSM) & SWSM_SWESMBI != 0 {
            return true;
        }
        delay_us(500);
    }
    put_semaphore(r);
    false
}

/// `igc_acquire_swfw_sync_i225`: our bit of `SW_FW_SYNC` set while neither
/// we nor the firmware hold the resource.
fn acquire(r: Regs, mask: u32) -> bool {
    for _ in 0..200 {
        if !get_semaphore(r) {
            return false;
        }
        let sync = r.r32(SW_FW_SYNC);
        if sync & (mask | (mask << 16)) == 0 {
            r.w32(SW_FW_SYNC, sync | mask);
            put_semaphore(r);
            return true;
        }
        put_semaphore(r);
        delay_ms(5);
    }
    false
}

fn release(r: Regs, mask: u32) {
    if get_semaphore(r) {
        r.modify(SW_FW_SYNC, mask, 0);
        put_semaphore(r);
    }
}

/// One `MDIC` transaction (the PHY semaphore held), up to ~96 ms as Linux.
fn mdic(r: Regs, word: u32) -> Option<u16> {
    r.w32(MDIC, word);
    for _ in 0..1920 {
        delay_us(50);
        match phy::mdic_result(r.r32(MDIC)) {
            Mdic::Busy => {}
            Mdic::Error => return None,
            Mdic::Done(v) => return Some(v),
        }
    }
    None
}

/// A clause-22 register, semaphore taken around the access (`igc_read_phy_reg_gpy`).
fn c22_read(r: Regs, reg: u8) -> Option<u16> {
    if !acquire(r, SWFW_PHY0_SM) {
        return None;
    }
    let v = mdic(r, phy::mdic_read(reg));
    release(r, SWFW_PHY0_SM);
    v
}

fn c22_write(r: Regs, reg: u8, v: u16) -> Option<()> {
    if !acquire(r, SWFW_PHY0_SM) {
        return None;
    }
    let done = mdic(r, phy::mdic_write(reg, v));
    release(r, SWFW_PHY0_SM);
    done.map(|_| ())
}

/// Any GPY register: clause 22 directly, an MMD through `MMDAC`/`MMDAAD`.
fn phy_access(r: Regs, reg: GpyReg, write: Option<u16>) -> Option<u16> {
    if reg.device() == 0 {
        let at = reg.reg() as u8;
        return match write {
            Some(v) => c22_write(r, at, v).map(|()| v),
            None => c22_read(r, at),
        };
    }
    let mut value = write.unwrap_or(0);
    for step in phy::mmd_steps(reg, write) {
        match step {
            Step::Write(at, v) => c22_write(r, at, v)?,
            Step::Read(at) => value = c22_read(r, at)?,
        }
    }
    Some(value)
}

fn phy_read(r: Regs, reg: GpyReg) -> Option<u16> {
    phy_access(r, reg, None)
}

fn phy_write(r: Regs, reg: GpyReg, v: u16) -> Option<()> {
    phy_access(r, reg, Some(v)).map(|_| ())
}

/// The management firmware forbids PHY resets (`igc_check_reset_block`).
fn reset_blocked(r: Regs) -> bool {
    r.r32(MANC) & MANC_BLK_PHY_RST_ON_IDE != 0
}

/// `igc_phy_hw_reset`: pulse `CTRL.PHY_RST`, wait for `PHPM.RST_COMP`.
/// `Some(true)` — done, `Some(false)` — completion never seen, `None` — the
/// semaphore was not granted.
fn phy_hw_reset(r: Regs) -> Option<bool> {
    if !acquire(r, SWFW_PHY0_SM) {
        return None;
    }
    let ctrl = r.r32(CTRL);
    r.w32(CTRL, ctrl | CTRL_PHY_RST);
    r.flush();
    delay_us(100);
    r.w32(CTRL, ctrl);
    r.flush();
    delay_us(150);
    let done = r.wait(10_000, |r| r.r32(PHPM) & PHPM_PHY_RST_COMP != 0);
    delay_us(150);
    release(r, SWFW_PHY0_SM);
    Some(done)
}

/// Write the advertisement for `speeds` and restart auto-negotiation
/// (`igc_phy_setup_autoneg` + `igc_copper_link_autoneg`, PHY powered up).
/// Returns the old `BMCR`/`BMSR` for the log; `None` — a PHY access failed.
fn advertise(r: Regs, speeds: u16) -> Option<(u16, u16)> {
    let adv = phy_read(r, GpyReg::c22(phy::ADVERTISE))?;
    let gig = phy_read(r, GpyReg::c22(phy::CTRL1000))?;
    let multi = phy_read(r, phy::MULTIGBT_AN_CTRL)?;
    let words = phy::advertisement(adv, gig, multi, speeds);
    phy_write(r, GpyReg::c22(phy::ADVERTISE), words.advertise)?;
    phy_write(r, GpyReg::c22(phy::CTRL1000), words.ctrl1000)?;
    phy_write(r, phy::MULTIGBT_AN_CTRL, words.multigbt)?;
    let bmcr = phy_read(r, GpyReg::c22(phy::BMCR))?;
    let bmsr = phy_read(r, GpyReg::c22(phy::BMSR))?;
    phy_write(r, GpyReg::c22(phy::BMCR), phy::restart_bmcr(bmcr))?;
    Some((bmcr, bmsr))
}

fn speeds_text(speeds: u16) -> &'static str {
    if speeds & phy::SPEED_2500_FULL != 0 { "10/100/1000/2500" } else { "10/100/1000" }
}

// ---------------------------------------------------------------------------
// The card
// ---------------------------------------------------------------------------

pub struct Igc {
    regs: Regs,
    model: &'static Model,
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
    /// Speeds advertised now (`phy::SPEEDS_*`).
    speeds: u16,
    /// PCI revision 1/2 of an I225: watched for 2.5G drop-outs.
    early: bool,
    guard: FlapGuard,
    /// The PHY is ours to configure (management firmware does not block it).
    phy_ours: bool,
    mac: [u8; 6],
    stats: Stats,
}

// SAFETY: as `intel_gbe`: only its own DMA buffers and register window,
// used under the interface lock.
unsafe impl Send for Igc {}

impl Igc {
    /// Find an I225/I226 and start it.
    ///
    /// # Safety
    ///
    /// The kernel runs on its own page tables, `root` is the live PCI bus.
    pub unsafe fn probe(root: &pci::Root) -> Result<Self, IgcError> {
        // SAFETY: contract of the function.
        let (device, model) = unsafe { find(root) }.ok_or(IgcError::NoCard)?;
        let bar = device.memory_bar(0).ok_or(IgcError::BadBar)?;
        if device.memory_bar_size(0).is_some_and(|size| (size as usize) < WINDOW) {
            return Err(IgcError::BadBar);
        }
        // SAFETY: the card does not know any ring address yet.
        unsafe { device.enable_bus_master() };
        // SAFETY: contract of the function.
        let r = unsafe { map_window(bar, WINDOW) }?;
        let status = r.r32(STATUS);
        if status == u32::MAX {
            return Err(IgcError::Dead);
        }
        let function = (status & STATUS_FUNC_MASK) >> STATUS_FUNC_SHIFT;
        let early = igc_link::early_i225(model.part == Part::I226, device.revision);
        let flash = r.r32(EECD) & EECD_FLASH_DETECTED != 0;
        kprintln!(
            "  {TAG:<12}: {} at {} 8086:{:04x}, PCI revision {} ({}), function {function}, {}",
            model.chip,
            device.address,
            device.device,
            device.revision,
            stepping(model.part, device.revision),
            if flash { "NVM in flash" } else { "no flash (NVM-less or iNVM)" },
        );
        if early {
            kprintln!(
                "  {TAG:<12}: early I225 stepping: 2.5G link drop-outs are known on it; EEE stays off, three 2.5G drops in a minute switch to 1000M"
            );
        }

        // Interrupts closed until `enable_interrupts`.
        r.w32(IMC, u32::MAX);
        r.w32(EIMC, u32::MAX);
        let _ = r.r32(ICR);

        // PTM is never enabled here (see the module comment).
        let ptm = r.r32(PTM_CTRL);
        if ptm & PTM_CTRL_EN != 0 {
            kprintln!("  {TAG:<12}: PTM was left enabled ({ptm:#010x}); turned off");
        }
        r.modify(PTM_CTRL, PTM_CTRL_EN | PTM_CTRL_TRIG | PTM_CTRL_START_NOW, 0);

        reset(r)?;

        let mac = read_mac(r, model);
        r.w32(RXPBS, RXPBS_DEFAULT);
        r.w32(TXPBS, TXPBS_DEFAULT);
        write_rar0(r, mac);
        r.modify(CTRL_EXT, 0, CTRL_EXT_DRV_LOAD);
        eee_off(r);
        r.w32(VET, 0x8100);

        let speeds = if model.max_mbps >= 2500 { phy::SPEEDS_ALL } else { phy::SPEEDS_UP_TO_1000 };
        let phy_ours = setup_link(r, speeds);

        let rx_ring = dma::alloc(RX_RING * desc::DESC_SIZE).map_err(IgcError::NoMemory)?;
        let tx_ring = dma::alloc(TX_RING * desc::DESC_SIZE).map_err(IgcError::NoMemory)?;
        let (rx_pool, rx_count) = match dma::alloc(RX_RING * BUFFER) {
            Ok(pool) => (pool, RX_RING),
            Err(_) => (dma::alloc(RX_RING_SMALL * BUFFER).map_err(IgcError::NoMemory)?, RX_RING_SMALL),
        };
        let tx_pool = dma::alloc(TX_RING * BUFFER).map_err(IgcError::NoMemory)?;
        rx_ring.zero();
        tx_ring.zero();

        let mut card = Self {
            regs: r,
            model,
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
            link: igc_link::link_state(0),
            link_checked_ns: 0,
            speeds,
            early,
            guard: FlapGuard::default(),
            phy_ours,
            mac,
            stats: Stats::default(),
        };
        for index in 0..card.rx_count {
            card.give_rx(index);
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        card.start();
        RUNNING.store(ids::MODELS.iter().position(|m| m.device == model.device).map_or(0, |i| i + 1), Ordering::Relaxed);

        // SAFETY: the window is mapped, the card is running.
        card.interrupts = unsafe { card.enable_interrupts() };
        let now = igc_link::link_state(r.r32(STATUS));
        card.link = now;
        if now.up {
            card.link_up_work(now);
        }
        kprintln!(
            "  {TAG:<12}: started, address {}, link {}, {} receive descriptors, EEE off, advertising {}",
            super::eth::Display(mac),
            describe(now),
            card.rx_count,
            speeds_text(speeds),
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
        self.regs.r32(STATUS) & STATUS_LU != 0
    }

    fn desc(ring: &DmaBuffer, index: usize) -> *mut u64 {
        // SAFETY: the ring holds `count * DESC_SIZE` bytes, the index is in range.
        unsafe { ring.as_ptr::<u8>().add(index * desc::DESC_SIZE).cast::<u64>() }
    }

    /// Hand receive slot `index` (back) to the card.
    fn give_rx(&self, index: usize) {
        let d = Self::desc(&self.rx_ring, index);
        let [lo, hi] = desc::rx_give(self.rx_pool.phys().as_u64() + (index * BUFFER) as u64);
        // SAFETY: the descriptor is inside the ring.
        unsafe {
            d.write_volatile(lo);
            d.add(1).write_volatile(hi);
        }
    }

    /// `igc_configure`: transmit and receive control, the two rings, the
    /// FIFO flush, the receive tail.
    fn start(&self) {
        let r = self.regs;
        // `igc_setup_tctl` (+ the collision distance of `igc_config_collision_dist`).
        r.w32(TXDCTL, 0);
        let tctl = r.r32(TCTL) & !(TCTL_CT_MASK | TCTL_COLD_MASK);
        r.w32(
            TCTL,
            tctl | TCTL_EN | TCTL_PSP | TCTL_RTLC | (COLLISION_THRESHOLD << CT_SHIFT) | (COLLISION_DISTANCE << COLD_SHIFT),
        );
        // One queue: no RSS.
        r.w32(MRQC, 0);
        // `igc_setup_rctl` without jumbo (no LPE): broadcast, every multicast
        // (mDNS, LLMNR, WSD), CRC stripped.
        let keep = r.r32(RCTL) & !(RCTL_MO_MASK | RCTL_LBM_MASK | RCTL_SBP | RCTL_SZ_MASK | RCTL_UPE | RCTL_LPE);
        r.w32(RXDCTL, 0);
        r.w32(RCTL, keep | RCTL_EN | RCTL_BAM | RCTL_MPE | RCTL_SECRC);

        // `igc_configure_tx_ring`.
        r.w32(TXDCTL, 0);
        r.flush();
        let tx = self.tx_ring.phys().as_u64();
        r.w32(TDLEN, (TX_RING * desc::DESC_SIZE) as u32);
        r.w32(TDBAL, tx as u32);
        r.w32(TDBAH, (tx >> 32) as u32);
        r.w32(TDH, 0);
        r.w32(TDT, 0);
        r.w32(TXDCTL, xdctl(8, 1, 1));

        // `igc_configure_rx_ring`.
        r.w32(RXDCTL, 0);
        let rx = self.rx_ring.phys().as_u64();
        r.w32(RDBAL, rx as u32);
        r.w32(RDBAH, (rx >> 32) as u32);
        r.w32(RDLEN, (self.rx_count * desc::DESC_SIZE) as u32);
        r.w32(RDH, 0);
        r.w32(RDT, 0);
        r.modify(SRRCTL, 0x7F | 0x3F00 | (7 << 25), SRRCTL_ONEBUF_2K);
        r.w32(RXDCTL, xdctl(8, 8, 1));
        if !r.wait(10_000, |r| r.r32(RXDCTL) & XDCTL_QUEUE_ENABLE != 0) {
            kprintln!("  {TAG:<12}: receive queue 0 did not report enabled");
        }
        if !r.wait(10_000, |r| r.r32(TXDCTL) & XDCTL_QUEUE_ENABLE != 0) {
            kprintln!("  {TAG:<12}: transmit queue 0 did not report enabled");
        }
        rx_fifo_flush(r);
        // The tail after the enable, as on igb.
        r.w32(RDT, (self.rx_count - 1) as u32);
        // ~20000 interrupts a second at most (`IGC_20K_ITR`).
        r.w32(EITR0, eitr_us(49));
        r.flush();
    }

    /// MSI, else MSI-X (vector 0 for everything), else INTx, else polling.
    ///
    /// # Safety
    ///
    /// The window is mapped, the card is running.
    unsafe fn enable_interrupts(&self) -> bool {
        let r = self.regs;
        let device = &self.device;
        // Queue 0 on vector 0 in every mode (`igc_assign_vector(q_vector[0], 0)`).
        r.w32(IVAR0, ivar0_queue0(0));
        let msi = device.msi();
        let msix = if msi.is_none() { device.msix() } else { None };
        if msi.is_none() && msix.is_none() {
            CARD.store(r.0, Ordering::Relaxed);
            MSIX.store(false, Ordering::Relaxed);
            let Some(gsi) = crate::irq::routing::request(device, on_interrupt) else {
                CARD.store(0, Ordering::Relaxed);
                kprintln!("  {TAG:<12}: no MSI and no known interrupt line; frames will be polled for");
                return false;
            };
            let _ = r.r32(ICR);
            r.w32(IMS, CAUSES);
            kprintln!("  {TAG:<12}: INTx on GSI {gsi}, frames arrive by interrupt");
            return true;
        }
        let table = match &msix {
            Some(x) => {
                let span = x.table_offset as usize + pci::MSIX_ENTRY_SIZE * usize::from(x.vectors);
                let Some(phys) = device.memory_bar(x.bir) else {
                    kprintln!("  {TAG:<12}: MSI-X table BAR {} is not memory; frames will be polled for", x.bir);
                    return false;
                };
                // SAFETY: device memory of this card.
                match unsafe { map_window(phys, span.next_multiple_of(4096)) } {
                    Ok(t) => t.0 + x.table_offset as usize,
                    Err(_) => {
                        kprintln!("  {TAG:<12}: cannot map the MSI-X table; frames will be polled for");
                        return false;
                    }
                }
            }
            None => 0,
        };
        let Some((address, data)) = crate::arch::interrupts::alloc_msi(on_interrupt) else {
            kprintln!("  {TAG:<12}: no MSI target on this machine; frames will be polled for");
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
            // `igc_configure_msix`: GPIE first, then the routing; queue 0
            // and "other" (link) on vector 0, auto-cleared, never
            // auto-masked; ICR cleared on read.
            r.w32(GPIE, GPIE_MSIX);
            r.w32(IVAR_MISC, ivar_misc(0));
            r.w32(IVAR0, ivar0_queue0(0));
            // SAFETY: the table is mapped, vector 0 exists, handler installed.
            unsafe { device.set_msix_vector(x, table, 0, address, data) };
            r.w32(EIAC, 1);
            r.w32(EIAM, 0);
            r.w32(EIMS, 1);
            r.w32(IMS, ICR_LSC);
            "MSI-X"
        } else {
            return false;
        };
        r.flush();
        kprintln!("  {TAG:<12}: {kind} -> {address:#018x} data {data:#x}, frames arrive by interrupt");
        true
    }

    /// The link came up: pause from the PHY into the MAC
    /// (`igc_config_fc_after_link_up` → `igc_force_mac_fc`), LTR.
    fn link_up_work(&self, now: LinkState) {
        let r = self.regs;
        let mut pause = "none";
        if self.phy_ours {
            if let (Some(local), Some(partner)) = (c22_read(r, phy::ADVERTISE), c22_read(r, phy::LPA)) {
                let (rx, tx) = phy::resolve_pause(local, partner, now.full_duplex);
                r.modify(
                    CTRL,
                    CTRL_RFCE | CTRL_TFCE,
                    if rx { CTRL_RFCE } else { 0 } | if tx { CTRL_TFCE } else { 0 },
                );
                pause = match (rx, tx) {
                    (true, true) => "rx/tx",
                    (true, false) => "rx",
                    (false, true) => "tx",
                    (false, false) => "none",
                };
            } else {
                pause = "unknown (PHY did not answer)";
            }
        }
        if let Some((min, max)) = igc_link::ltr(now, r.r32(RXPBS)) {
            if r.r32(LTRMINV) & 0xFFFF != min {
                r.w32(LTRMINV, min);
            }
            if r.r32(LTRMAXV) & 0xFFFF != max {
                r.w32(LTRMAXV, max);
            }
        }
        kprintln!("  {TAG:<12}: link {}, flow control {pause}", describe(now));
    }

    /// Ring empty: acknowledge causes when polled, report overflows and
    /// link changes, watch the early I225 for 2.5G drop-outs.
    fn idle_housekeeping(&mut self) {
        if !self.interrupts {
            note_causes(self.regs.r32(ICR));
        }
        let seen = OVERFLOWS.load(Ordering::Relaxed);
        if seen > self.overflow_told && (self.overflow_told == 0 || seen >= self.overflow_told.saturating_mul(10)) {
            self.overflow_told = seen;
            kprintln!(
                "  {TAG:<12}: receive ring overflowed {seen} time(s) ({} descriptors, {}, {} interrupts)",
                self.rx_count,
                if self.interrupts { "interrupts" } else { "polled" },
                INTERRUPTS.load(Ordering::Relaxed)
            );
        }
        let now_ns = crate::time::uptime_ns();
        let event = LINK_EVENTS.swap(0, Ordering::Relaxed) != 0;
        if !event && now_ns.saturating_sub(self.link_checked_ns) < 500_000_000 {
            return;
        }
        self.link_checked_ns = now_ns;
        let now = igc_link::link_state(self.regs.r32(STATUS));
        let before = self.link;
        let same = now.up == before.up && (!now.up || (now.mbps, now.full_duplex) == (before.mbps, before.full_duplex));
        if same {
            return;
        }
        self.link = now;
        if now.up {
            self.link_up_work(now);
            return;
        }
        kprintln!("  {TAG:<12}: link down");
        if self.early && self.phy_ours && before.up && before.mbps == 2500 && self.guard.dropped(uptime_ms()) {
            self.speeds = phy::SPEEDS_UP_TO_1000;
            let done = advertise(self.regs, self.speeds).is_some();
            kprintln!(
                "  {TAG:<12}: {} revision {} dropped the 2.5G link {} times within {} s: advertising 10/100/1000 from now on{}",
                self.model.chip,
                self.device.revision,
                FlapGuard::LIMIT,
                FlapGuard::WINDOW_MS / 1000,
                if done { "" } else { " (PHY write failed)" }
            );
        }
    }
}

impl Card for Igc {
    fn name(&self) -> &'static str {
        "igc"
    }

    fn link(&self) -> Option<(bool, u32)> {
        let state = igc_link::link_state(self.regs.r32(STATUS));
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
        let [lo, hi] = desc::tx_give(Format::Advanced, phys, frame.len());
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
        let rx = desc::rx_status(Format::Advanced, hi, FRAME_MAX);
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

/// The first I225/I226 on the bus.
///
/// # Safety
///
/// As [`pci::for_each`].
unsafe fn find(root: &pci::Root) -> Option<(Device, &'static Model)> {
    let mut found = None;
    // SAFETY: contract of the function.
    unsafe {
        pci::for_each(root, |device| {
            if let Some(model) = ids::lookup(device.vendor, device.device) {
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

/// What the PCI revision says about the silicon.
fn stepping(part: Part, revision: u8) -> &'static str {
    match (part, revision) {
        (Part::I226, _) => "I226",
        (Part::I225, 0) => "I225 A-step",
        (Part::I225, 1) => "I225 B1 stepping",
        (Part::I225, 2) => "I225 B2 stepping",
        (Part::I225, 3) => "I225 B3 stepping",
        (Part::I225, _) => "I225, later stepping",
    }
}

/// `igc_reset_hw_base`.
fn reset(r: Regs) -> Result<(), IgcError> {
    // `igc_disable_pcie_master`: a reset in the middle of a PCIe
    // transaction can hang the bus (Linux waits up to 800 × 2 ms; 80 ms here).
    r.modify(CTRL, 0, CTRL_GIO_MASTER_DISABLE);
    if !r.wait(80_000, |r| r.r32(STATUS) & STATUS_GIO_MASTER_ENABLE == 0) {
        kprintln!("  {TAG:<12}: PCIe master requests still pending before reset");
    }
    r.w32(IMC, u32::MAX);
    r.w32(RCTL, 0);
    r.w32(TCTL, TCTL_PSP);
    r.flush();
    delay_ms(10);
    r.w32(CTRL, r.r32(CTRL) | CTRL_RST);
    delay_ms(1);
    // `igc_get_auto_rd_done`: no NVM (blank parts) means no auto-read — not
    // an error, Linux goes on as well.
    let auto_read = r.wait(20_000, |r| r.r32(EECD) & EECD_AUTO_RD != 0);
    if !r.wait(100_000, |r| r.r32(CTRL) & CTRL_RST == 0) {
        return Err(IgcError::ResetTimeout);
    }
    r.w32(IMC, u32::MAX);
    r.w32(EIMC, u32::MAX);
    let _ = r.r32(ICR);
    kprintln!(
        "  {TAG:<12}: reset done{}",
        if auto_read { ", NVM auto-read done" } else { ", NVM auto-read did not complete (no NVM?)" }
    );
    Ok(())
}

/// `igc_set_eee_i225(false, false, false)`.
fn eee_off(r: Regs) {
    r.modify(IPCNFG, IPCNFG_EEE_2_5G_AN | IPCNFG_EEE_1G_AN | IPCNFG_EEE_100M_AN, 0);
    r.modify(EEER, EEER_TX_LPI_EN | EEER_RX_LPI_EN | EEER_LPI_FC, 0);
    let _ = r.r32(IPCNFG);
    let _ = r.r32(EEER);
}

/// `igc_power_up_link` + `igc_setup_link`: PHY reset and power-up,
/// advertisement, auto-negotiation, flow-control registers. `false` — the
/// management firmware owns the PHY (Linux leaves the link alone then).
fn setup_link(r: Regs, speeds: u16) -> bool {
    if reset_blocked(r) {
        kprintln!("  {TAG:<12}: the management firmware blocks PHY resets; the link is left to it");
        return false;
    }
    match phy_hw_reset(r) {
        Some(true) => {}
        Some(false) => kprintln!("  {TAG:<12}: PHY reset: no completion in PHPM within 10 ms"),
        None => kprintln!("  {TAG:<12}: PHY reset: the SW/FW semaphore was not granted"),
    }
    r.modify(CTRL, CTRL_FRCSPD | CTRL_FRCDPX, CTRL_SLU);
    let id = c22_read(r, phy::PHYSID1).zip(c22_read(r, phy::PHYSID2));
    match (id, advertise(r, speeds)) {
        (Some((id1, id2)), Some((bmcr, bmsr))) => kprintln!(
            "  {TAG:<12}: PHY {id1:04x}:{id2:04x}, BMCR {bmcr:#06x} BMSR {bmsr:#06x}, advertising {} with pause, auto-negotiation restarted",
            speeds_text(speeds)
        ),
        _ => kprintln!("  {TAG:<12}: the PHY did not answer over MDIC; the link is left to the hardware"),
    }
    let (fcrtl, fcrth) = igc_link::fc_watermarks(MAX_FRAME);
    r.w32(FCT, FLOW_CONTROL_TYPE);
    r.w32(FCAH, FLOW_CONTROL_ADDRESS_HIGH);
    r.w32(FCAL, FLOW_CONTROL_ADDRESS_LOW);
    r.w32(FCTTV, PAUSE_TIME);
    r.w32(FCRTL, fcrtl);
    r.w32(FCRTH, fcrth);
    true
}

/// `igc_rx_fifo_flush_base`: IPv6 extension headers off (errata); when the
/// management firmware receives TCO packets, flush what it left in the FIFO.
fn rx_fifo_flush(r: Regs) {
    let rfctl = r.r32(RFCTL) | RFCTL_IPV6_EX_DIS;
    r.w32(RFCTL, rfctl);
    if r.r32(MANC) & MANC_RCV_TCO_EN == 0 {
        return;
    }
    let mut saved = [0u32; 4];
    for (queue, slot) in saved.iter_mut().enumerate() {
        *slot = r.r32(rxdctl(queue));
        r.w32(rxdctl(queue), *slot & !XDCTL_QUEUE_ENABLE);
    }
    if !r.wait(10_000, |r| (0..4).all(|q| r.r32(rxdctl(q)) & XDCTL_QUEUE_ENABLE == 0)) {
        kprintln!("  {TAG:<12}: receive FIFO flush: queues did not stop in 10 ms");
    }
    r.w32(RFCTL, rfctl & !RFCTL_LEF);
    let rlpml = r.r32(RLPML);
    r.w32(RLPML, 0);
    let rctl = r.r32(RCTL);
    let temp = (rctl & !(RCTL_EN | RCTL_SBP)) | RCTL_LPE;
    r.w32(RCTL, temp);
    r.w32(RCTL, temp | RCTL_EN);
    r.flush();
    delay_ms(2);
    for (queue, value) in saved.iter().enumerate() {
        r.w32(rxdctl(queue), *value);
    }
    r.w32(RCTL, rctl);
    r.flush();
    r.w32(RLPML, rlpml);
    r.w32(RFCTL, rfctl);
    let _ = (r.r32(ROC), r.r32(RNBC), r.r32(MPC));
    kprintln!("  {TAG:<12}: manageability receives TCO packets: receive FIFO flushed");
}

/// The factory address: receive address 0, which the reset loads from the
/// NVM (`igc_read_mac_addr`); blank-NVM parts get a local one.
fn read_mac(r: Regs, model: &Model) -> [u8; 6] {
    let valid = |m: &[u8; 6]| *m != [0; 6] && *m != [0xFF; 6] && m[0] & 1 == 0;
    let (low, high) = (r.r32(RAL0), r.r32(RAH0));
    let mut mac = [0u8; 6];
    mac[..4].copy_from_slice(&low.to_le_bytes());
    mac[4..].copy_from_slice(&(high as u16).to_le_bytes());
    if valid(&mac) {
        return mac;
    }
    let seed = crate::time::uptime_ns().to_le_bytes();
    let local = [0x02, 0x80, seed[0], seed[1], seed[2], seed[3]];
    kprintln!(
        "  {TAG:<12}: no factory address in RAL0/RAH0{}, using a local one",
        if model.blank_nvm { " (blank-NVM part)" } else { "" }
    );
    local
}

/// `igc_init_rx_addrs` + the multicast table: our address in entry 0 (each
/// half flushed — some bridges merge consecutive writes), the rest cleared;
/// every multicast group is taken by `RCTL.MPE`.
fn write_rar0(r: Regs, mac: [u8; 6]) {
    r.w32(ral(0), u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]));
    r.flush();
    r.w32(rah(0), u32::from(u16::from_le_bytes([mac[4], mac[5]])) | RAH_AV);
    r.flush();
    for entry in 1..RAR_ENTRIES {
        r.w32(ral(entry), 0);
        r.flush();
        r.w32(rah(entry), 0);
        r.flush();
    }
    for word in 0..MTA_WORDS {
        r.w32(MTA + word * 4, 0);
    }
}

/// Map a register window.
///
/// # Safety
///
/// The kernel runs on its own page tables.
unsafe fn map_window(phys: PhysAddr, size: usize) -> Result<Regs, IgcError> {
    let virt: VirtAddr = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: contract of the function; device registers need `DEVICE`.
    unsafe { crate::arch::map_active(virt, phys, size, flags) }.map_err(|_| IgcError::MapFailed)?;
    Ok(Regs(virt.as_usize()))
}

fn describe(state: LinkState) -> String {
    if state.up {
        alloc::format!("{}M, {} duplex", state.mbps, if state.full_duplex { "full" } else { "half" })
    } else {
        String::from("down")
    }
}

/// Does the kernel run this card (device list).
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    intel_nic::igc::supports(vendor, device)
}

/// What Windows calls the running card, for «Сетевые подключения».
#[must_use]
pub fn product(driver: &str) -> Option<&'static str> {
    if driver != "igc" {
        return None;
    }
    match RUNNING.load(Ordering::Relaxed) {
        0 => Some("Intel(R) Ethernet Controller I225-V"),
        i => ids::MODELS.get(i - 1).map(|m| m.product),
    }
}
