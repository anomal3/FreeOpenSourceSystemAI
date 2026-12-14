//! Atheros `atl1c`: AR8131 (L1c), AR8132 (L2c), AR8152 v1.1/v2.0 (L2cb) and
//! AR8151 v1.0/v2.0 (L1d) — the LAN of countless laptops of 2009–2013.
//!
//! # Where it came from
//!
//! The bus census of Roman's ASUS K53SD: `0000:05:00.0 1969:1083 class
//! 02:00:00 ethernet controller -- NO DRIVER IN THIS KERNEL` — an AR8151
//! v2.0. The first version of this file (phase 51a) drove only the two
//! AR8151 IDs, took the address only from the registers, polled, and wrote a
//! few values that differ from Linux. 03.12 it was finished against Linux
//! `atl1c` (v6.12) for every chip of the family; the numbers live in the
//! host-tested `atheros_nic::l1c`, here are the register accesses in Linux's
//! order:
//!
//! 1. PCIe: Wake-on-LAN status cleared, PCIe error status cleared, `LTSSM`
//!    write-once off, the per-chip PCIe patch (`atl1c_pcie_patch`), the
//!    L2cb v2.1 misc bit, **ASPM L0s/L1 off** (`atl1c_disable_l0s_l1`);
//! 2. PHY reset through `GPHY_CTRL`, then the per-chip analog values on the
//!    debug port, EEE off (L1d, L2cb v2.0), link-change interrupt on;
//! 3. MAC soft reset (queues stopped first), speed set by software, the
//!    SerDes clock slow-down per chip;
//! 4. PHY ID, advertisement (1000 only on the gigabit chips), AN restart;
//! 5. the station address: what the BIOS left in `MAC_STA_ADDR`, else the
//!    card reloads it from its **EEPROM/OTP** (`TWSI_CTRL.SW_LDSTART`, with
//!    the OTP clock on L1c/L2c and the raised PHY supply on L2cb), else a
//!    local one;
//! 6. rings (one block: two transmit rings as Linux, RFD, RRD), queues, DMA
//!    read block from the PCIe Max Read Request Size (the first version
//!    hard-coded 1024 bytes — more than the usual MRRS of 512);
//! 7. interrupts: **MSI**, else INTx, else polling; the MAC is started only
//!    when the PHY reports the resolved speed (`atl1c_check_link_status`),
//!    and a lost link resets the MAC and the rings, as Linux does.
//!
//! # The ASPM work-around
//!
//! Linux turns L0s/L1 off at probe and back on per link speed. This family is
//! known for links that do not come back from L1 (and the K53SD's BIOS leaves
//! ASPM on); the cost of keeping it off is a fraction of a watt. So the
//! card's own `PM_CTRL` is written with L0s/L1 not allowed at every link
//! change (timers and SerDes bits still as Linux), and ASPM is cleared in the
//! PCIe Link Control of the card too.
//!
//! # What is checked where
//!
//! QEMU and VirtualBox have no such card: the logic is pinned by the tests
//! of `atheros_nic::l1c` (descriptors, ring model, PHY values, MDIO words,
//! ASPM word, EEPROM/OTP), the rest only on the laptop — so every stage
//! prints a line (see ROADMAP, "Atheros/Killer LAN").

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use atheros_nic::ids::{self, Chip, Driver, Model};
use atheros_nic::l1c::{self, PhyOp, Rx};

use super::card::{Card, CardError, FRAME_MAX, Stats};
use crate::kprintln;
use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};

/// Transmit descriptors (per ring; the high-priority ring is set up unused).
const TX_RING: usize = 64;
/// Receive descriptors: 128 × 2 KiB, 32 when the DMA window is short.
const RX_RING: usize = 128;
const RX_RING_SMALL: usize = 32;
const BUFFER: usize = 2048;

/// Register window for the interrupt handler (zero — not set up).
static CARD: AtomicUsize = AtomicUsize::new(0);
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
/// A PHY interrupt arrived; `ISR_GPHY` stays masked until the task read
/// `MII_ISR` (the PHY holds its line until then).
static LINK_EVENT: AtomicBool = AtomicBool::new(false);
static ERRORS: AtomicU32 = AtomicU32::new(0);
static ERROR_BITS: AtomicU32 = AtomicU32::new(0);
static OVERFLOWS: AtomicU32 = AtomicU32::new(0);
/// Index + 1 of the running card in `ids::MODELS`.
static RUNNING: AtomicUsize = AtomicUsize::new(0);
/// For `nic` (14.12): the register window of the running card (MMIO reads
/// only — the shell never talks MDIO behind the driver's back).
static BASE: AtomicUsize = AtomicUsize::new(0);
/// Resolved link: speed in Mbit/s, bit 16 — full duplex.
static LINK_WORD: AtomicU32 = AtomicU32::new(0);
/// The PHY at the last link-up: `BMCR | ADVERTISE << 16 | CTRL1000 << 32 |
/// LPA << 48` and `STAT1000 | PSSR << 16 | 1 << 32` (the bit: captured).
static PHY_A: AtomicU64 = AtomicU64::new(0);
static PHY_B: AtomicU64 = AtomicU64::new(0);
/// `GPHY_CTRL` as the card was found (before our PHY reset).
static GPHY_FOUND: AtomicU32 = AtomicU32::new(0);
static LINK_UPS: AtomicU32 = AtomicU32::new(0);
static AN_RETRIES: AtomicU32 = AtomicU32::new(0);

/// Interrupt from the card: acknowledge (holding the card's interrupt while
/// we look, as Linux), note link events and errors, wake the network task.
pub fn on_interrupt() {
    let base = CARD.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let r = Regs(base);
    let isr = r.r32(l1c::REG_ISR);
    let status = isr & l1c::IMR_OURS;
    // Zero — a shared INTx line raised by someone else; all ones — gone.
    if status == 0 || isr == u32::MAX {
        return;
    }
    r.w32(l1c::REG_ISR, status | l1c::ISR_DIS_INT);
    note_causes(r, status);
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    r.w32(l1c::REG_ISR, 0);
    super::on_interrupt();
}

fn note_causes(r: Regs, status: u32) {
    if status & l1c::ISR_GPHY != 0 {
        r.w32(l1c::REG_IMR, l1c::IMR_OURS & !l1c::ISR_GPHY);
        LINK_EVENT.store(true, Ordering::Release);
    }
    if status & l1c::ISR_ERROR != 0 {
        ERROR_BITS.fetch_or(status & l1c::ISR_ERROR, Ordering::Relaxed);
        ERRORS.fetch_add(1, Ordering::Relaxed);
    }
    if status & l1c::ISR_OVER != 0 {
        OVERFLOWS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Why the card did not come up — by stage: on a laptop far away the log
/// line is the only evidence.
#[derive(Debug)]
pub enum Atl1cError {
    NoCard,
    BadBar,
    MapFailed,
    /// The card answers all ones.
    Dead,
    /// `1969:1083` with MikroTik's magic: a different card (Linux `athr_mt`).
    MikroTik,
    /// The MAC did not stop and come out of its soft reset.
    ResetTimeout,
    /// The PHY does not answer over MDIO.
    PhyTimeout,
    NoMemory(DmaError),
}

impl core::fmt::Display for Atl1cError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoCard => f.write_str("no Atheros L1c/L2c/L1d/L2cb card on the bus"),
            Self::BadBar => f.write_str("BAR0 is not a memory window of 8 KiB or more"),
            Self::MapFailed => f.write_str("cannot map the register window"),
            Self::Dead => f.write_str("the card answers all ones"),
            Self::MikroTik => f.write_str("a MikroTik card behind the AR8151 ID (not supported)"),
            Self::ResetTimeout => f.write_str("the MAC did not become idle after its soft reset"),
            Self::PhyTimeout => f.write_str("the PHY does not answer over MDIO"),
            Self::NoMemory(err) => write!(f, "cannot allocate the rings: {err}"),
        }
    }
}

/// The register window.
#[derive(Clone, Copy)]
struct Regs(usize);

impl Regs {
    fn r32(self, at: usize) -> u32 {
        // SAFETY: the offset is inside the mapped window (below `l1c::WINDOW`).
        unsafe { ((self.0 + at) as *const u32).read_volatile() }
    }
    fn w32(self, at: usize, v: u32) {
        // SAFETY: see `r32`.
        unsafe { ((self.0 + at) as *mut u32).write_volatile(v) }
    }
    /// The descriptor indices are 16-bit registers next to each other.
    fn r16(self, at: usize) -> u16 {
        // SAFETY: see `r32`; the offset is 2-aligned.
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
    fn flush(self) {
        let _ = self.r32(l1c::REG_MASTER_CTRL);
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

fn delay_ms(ms: u64) {
    delay_us(ms * 1000);
}

/// Wait until the named blocks are idle: at most 10 × 1 ms
/// (`atl1c_wait_until_idle`). `Err` — the idle status still busy.
fn wait_idle(r: Regs, blocks: u32) -> Result<(), u32> {
    for _ in 0..10 {
        let status = r.r32(l1c::REG_IDLE_STATUS);
        if status & blocks == 0 {
            return Ok(());
        }
        delay_ms(1);
    }
    let status = r.r32(l1c::REG_IDLE_STATUS);
    if status & blocks == 0 { Ok(()) } else { Err(status) }
}

// ---------------------------------------------------------------------------
// MDIO
// ---------------------------------------------------------------------------

/// The PHY behind MDIO at the clock the chip wants now.
#[derive(Clone, Copy)]
struct Mdio {
    r: Regs,
    clock: u32,
}

impl Mdio {
    fn wait(self) -> Option<u16> {
        for _ in 0..l1c::MDIO_POLLS {
            if let Some(v) = l1c::mdio_done(self.r.r32(l1c::REG_MDIO_CTRL)) {
                return Some(v);
            }
            delay_us(10);
        }
        l1c::mdio_done(self.r.r32(l1c::REG_MDIO_CTRL))
    }

    fn read(self, reg: u8) -> Option<u16> {
        self.r.w32(l1c::REG_MDIO_CTRL, l1c::mdio_read(reg, self.clock));
        self.wait()
    }

    fn write(self, reg: u8, v: u16) -> Option<()> {
        self.r.w32(l1c::REG_MDIO_CTRL, l1c::mdio_write(reg, v, self.clock));
        self.wait().map(|_| ())
    }

    fn dbg_read(self, reg: u16) -> Option<u16> {
        self.write(l1c::MII_DBG_ADDR, reg)?;
        self.read(l1c::MII_DBG_DATA)
    }

    fn dbg_write(self, reg: u16, v: u16) -> Option<()> {
        self.write(l1c::MII_DBG_ADDR, reg)?;
        self.write(l1c::MII_DBG_DATA, v)
    }

    fn ext_read(self, device: u8, reg: u16) -> Option<u16> {
        self.r.w32(l1c::REG_MDIO_EXTN, l1c::mdio_extn(device, reg));
        self.r.w32(l1c::REG_MDIO_CTRL, l1c::mdio_ext_read(self.clock));
        self.wait()
    }

    fn ext_write(self, device: u8, reg: u16, v: u16) -> Option<()> {
        self.r.w32(l1c::REG_MDIO_EXTN, l1c::mdio_extn(device, reg));
        self.r.w32(l1c::REG_MDIO_CTRL, l1c::mdio_ext_write(v, self.clock));
        self.wait().map(|_| ())
    }

    /// Run a sequence; `false` — some MDIO access failed (the rest ran).
    fn run(self, ops: &[PhyOp]) -> bool {
        let mut ok = true;
        for op in ops {
            ok &= match *op {
                PhyOp::Dbg(reg, v) => self.dbg_write(reg, v).is_some(),
                PhyOp::DbgModify { reg, clear, set } => {
                    self.dbg_read(reg).and_then(|v| self.dbg_write(reg, (v & !clear) | set)).is_some()
                }
                PhyOp::Ext(device, reg, v) => self.ext_write(device, reg, v).is_some(),
                PhyOp::MacClear(reg, bits) => {
                    self.r.modify(reg, bits, 0);
                    true
                }
            };
        }
        ok
    }

    /// Link from `BMSR` (read twice: the first read returns the latched
    /// state) and, when up, the resolved speed and duplex.
    fn link(self) -> Option<(u16, bool)> {
        let _ = self.read(l1c::MII_BMSR)?;
        let bmsr = self.read(l1c::MII_BMSR)?;
        if bmsr & l1c::BMSR_LSTATUS == 0 {
            return None;
        }
        l1c::link_from_pssr(self.read(l1c::MII_GIGA_PSSR)?)
    }
}

// ---------------------------------------------------------------------------
// The card
// ---------------------------------------------------------------------------

pub struct Atl1c {
    regs: Regs,
    chip: Chip,
    device: Device,
    /// One block: TPD ring 0, TPD ring 1 (unused), RFD, RRD.
    rings: DmaBuffer,
    rx_pool: DmaBuffer,
    tx_pool: DmaBuffer,
    rx_count: usize,
    rx_next: usize,
    tx_next: usize,
    /// No link yet: the PHY hibernates, L1d v2.0 / L2cb v2.0 want the slow
    /// MDIO clock.
    hibernate: bool,
    link_patch: bool,
    dmar_block: u32,
    /// Resolved link speed the MAC runs at; 0 — no link, MAC stopped.
    speed: u16,
    full_duplex: bool,
    interrupts: bool,
    link_checked_ns: u64,
    /// Auto-negotiation was restarted once because a gigabit chip came up
    /// below 1000 (14.12); not again until the next probe.
    an_retried: bool,
    overflow_told: u32,
    errors_seen: u32,
    mac: [u8; 6],
    stats: Stats,
}

// SAFETY: as the other drivers: only its own DMA buffers and register
// window, used under the interface lock.
unsafe impl Send for Atl1c {}

impl Atl1c {
    /// Find a card and bring it up.
    ///
    /// # Safety
    ///
    /// The kernel runs on its own page tables, `root` is the live PCI bus.
    pub unsafe fn probe(root: &pci::Root) -> Result<Self, Atl1cError> {
        // SAFETY: contract of the function.
        let (device, model) = unsafe { find(root) }.ok_or(Atl1cError::NoCard)?;
        let chip = model.chip;
        let subsystem = device.config32(0x2C);
        kprintln!(
            "  atl1c       : {} at {} 1969:{:04x} rev {:#04x}, subsystem {:04x}:{:04x}{}",
            model.name,
            device.address,
            device.device,
            device.revision,
            subsystem as u16,
            subsystem >> 16,
            if chip.gigabit() { ", gigabit" } else { ", fast Ethernet" }
        );
        let bar = device.memory_bar(0).ok_or(Atl1cError::BadBar)?;
        if device.memory_bar_size(0).is_some_and(|size| (size as usize) < l1c::WINDOW) {
            return Err(Atl1cError::BadBar);
        }
        // Memory window and bus mastering before the first register access
        // (the lesson of phase 51: a closed window reads garbage).
        // SAFETY: the card does not know any ring address yet.
        unsafe { device.enable_bus_master() };
        // SAFETY: contract of the function.
        let r = unsafe { map_window(bar, l1c::WINDOW) }?;
        if r.r32(l1c::REG_MASTER_CTRL) == u32::MAX {
            return Err(Atl1cError::Dead);
        }
        if chip == Chip::L1d2 && r.r32(l1c::REG_MT_MAGIC) == l1c::MT_MAGIC {
            return Err(Atl1cError::MikroTik);
        }
        // Interrupts off until `enable_interrupts` (`atl1c_irq_disable`).
        r.w32(l1c::REG_IMR, 0);
        r.w32(l1c::REG_ISR, l1c::ISR_DIS_INT);
        r.flush();

        let link_patch = l1c::link_patch(device.device, device.revision, subsystem as u16, (subsystem >> 16) as u16);
        // SAFETY: configuration space of this card.
        unsafe { reset_pcie(r, &device, chip) };
        let mdio = Mdio { r, clock: l1c::mdio_clock(chip, true) };
        if !phy_reset(mdio, chip) {
            kprintln!("  atl1c       : PHY reset: an MDIO write did not complete (going on, as Linux)");
        }
        reset_mac(r, chip)?;
        let (id1, id2) = phy_init(mdio, chip)?;
        let (mac, source) = read_mac(r, mdio, chip);
        let (low, high) = l1c::sta_from_mac(mac);
        r.w32(l1c::REG_MAC_STA_ADDR, low);
        r.w32(l1c::REG_MAC_STA_ADDR + 4, high);
        // SAFETY: configuration space of this card.
        let (dmar_block, mrrs) = unsafe { dma_read_block(&device) };
        kprintln!(
            "  atl1c       : PHY {id1:04x}:{id2:04x}, address {} ({source}){}, DMA read block {} bytes (MRRS {mrrs}), ASPM L0s/L1 off",
            super::eth::Display(mac),
            if link_patch { ", board link patch" } else { "" },
            128u32 << dmar_block
        );

        let (rx_pool, rx_count) = match dma::alloc(RX_RING * BUFFER) {
            Ok(pool) => (pool, RX_RING),
            Err(_) => (dma::alloc(RX_RING_SMALL * BUFFER).map_err(Atl1cError::NoMemory)?, RX_RING_SMALL),
        };
        let rings = dma::alloc(ring_bytes(rx_count)).map_err(Atl1cError::NoMemory)?;
        let tx_pool = dma::alloc(TX_RING * BUFFER).map_err(Atl1cError::NoMemory)?;

        let mut card = Self {
            regs: r,
            chip,
            device,
            rings,
            rx_pool,
            tx_pool,
            rx_count,
            rx_next: 0,
            tx_next: 0,
            hibernate: true,
            link_patch,
            dmar_block,
            speed: 0,
            full_duplex: false,
            interrupts: false,
            link_checked_ns: 0,
            an_retried: false,
            overflow_told: 0,
            errors_seen: 0,
            mac,
            stats: Stats::default(),
        };
        card.configure();
        BASE.store(r.0, Ordering::Relaxed);
        RUNNING.store(ids::MODELS.iter().position(|m| m.device == model.device).map_or(0, |i| i + 1), Ordering::Relaxed);
        // SAFETY: the window is mapped, the rings are set up.
        card.interrupts = unsafe { card.enable_interrupts() };
        card.check_link();
        kprintln!(
            "  atl1c       : started, link {}, {} receive descriptors, {}",
            card.describe_link(),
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
    pub const fn address(&self) -> pci::Address {
        self.device.address
    }

    /// Link up and the MAC running.
    #[must_use]
    pub fn link_up(&self) -> bool {
        self.speed != 0
    }

    fn mdio(&self) -> Mdio {
        Mdio { r: self.regs, clock: l1c::mdio_clock(self.chip, self.hibernate) }
    }

    fn tpd_offset(index: usize) -> usize {
        index * l1c::TPD_SIZE
    }

    fn rfd_offset(index: usize) -> usize {
        2 * TX_RING * l1c::TPD_SIZE + index * l1c::RFD_SIZE
    }

    fn rrd_offset(&self, index: usize) -> usize {
        Self::rfd_offset(self.rx_count) + index * l1c::RRD_SIZE
    }

    fn ring_ptr<T>(&self, offset: usize) -> *mut T {
        // SAFETY: every offset comes from the layout above, inside the block
        // of `ring_bytes(rx_count)` bytes.
        unsafe { self.rings.as_ptr::<u8>().add(offset).cast::<T>() }
    }

    /// Rings and queues as `atl1c_configure`: ring pointers reset, every
    /// receive buffer given (all but one slot), descriptor bases loaded,
    /// timers, MTU, queue and DMA control. The MAC itself is started on link.
    fn configure(&mut self) {
        let r = self.regs;
        self.rings.zero();
        self.rx_next = 0;
        self.tx_next = 0;
        for index in 0..self.rx_count {
            let buffer = self.rx_pool.phys().as_u64() + (index * BUFFER) as u64;
            // SAFETY: the RFD slot is inside the ring block.
            unsafe { self.ring_ptr::<u64>(Self::rfd_offset(index)).write_volatile(buffer) };
        }
        let (low, high) = l1c::sta_from_mac(self.mac);
        r.w32(l1c::REG_MAC_STA_ADDR, low);
        r.w32(l1c::REG_MAC_STA_ADDR + 4, high);
        // Every multicast is taken by `MC_ALL_EN`; the hash table stays empty.
        r.w32(l1c::REG_RX_HASH_TABLE, 0);
        r.w32(l1c::REG_RX_HASH_TABLE + 4, 0);
        core::sync::atomic::fence(Ordering::SeqCst);
        r.w32(l1c::REG_MB_RFD0_PROD_IDX, (self.rx_count - 1) as u32);

        // `atl1c_configure_mac`.
        let master = r.r32(l1c::REG_MASTER_CTRL)
            & !(l1c::MASTER_CTRL_TX_ITIMER_EN | l1c::MASTER_CTRL_RX_ITIMER_EN | l1c::MASTER_CTRL_INT_RDCLR);
        r.w32(l1c::REG_ISR, u32::MAX);
        r.w32(l1c::REG_WOL_CTRL, 0);
        r.w32(l1c::REG_CLK_GATING_CTRL, 0);
        r.w32(l1c::REG_INT_RETRIG_TIMER, l1c::INT_RETRIG);
        let base = self.rings.phys().as_u64();
        // One 4 GiB window for all rings (a single high-address register).
        r.w32(l1c::REG_TX_BASE_ADDR_HI, (base >> 32) as u32);
        r.w32(l1c::REG_TPD_PRI0_ADDR_LO, (base + Self::tpd_offset(0) as u64) as u32);
        r.w32(l1c::REG_TPD_PRI1_ADDR_LO, (base + Self::tpd_offset(TX_RING) as u64) as u32);
        r.w32(l1c::REG_TPD_RING_SIZE, TX_RING as u32);
        r.w32(l1c::REG_RX_BASE_ADDR_HI, (base >> 32) as u32);
        r.w32(l1c::REG_RFD0_HEAD_ADDR_LO, (base + Self::rfd_offset(0) as u64) as u32);
        r.w32(l1c::REG_RFD_RING_SIZE, self.rx_count as u32);
        r.w32(l1c::REG_RX_BUF_SIZE, l1c::RX_BUF_SIZE);
        r.w32(l1c::REG_RRD0_HEAD_ADDR_LO, (base + self.rrd_offset(0) as u64) as u32);
        r.w32(l1c::REG_RRD_RING_SIZE, self.rx_count as u32);
        if self.chip == Chip::L2cB {
            // AR8152 v1.1: the on-chip SRAM split of Linux.
            r.w32(l1c::REG_SRAM_RXF_LEN, 0x02A0);
            r.w32(l1c::REG_SRAM_TXF_LEN, 0x0100);
            r.w32(l1c::REG_SRAM_RXF_ADDR, 0x029F_0000);
            r.w32(l1c::REG_SRAM_RFD0_INFO, 0x02BF_02A0);
            r.w32(l1c::REG_SRAM_TXF_ADDR, 0x03BF_02C0);
            r.w32(l1c::REG_SRAM_TRD_ADDR, 0x03DF_03C0);
            r.w32(l1c::REG_TXF_WATER_MARK, 0);
            r.w32(l1c::REG_RXD_DMA_CTRL, 0);
        }
        r.w32(l1c::REG_LOAD_PTR, 1);
        r.w32(l1c::REG_IRQ_MODRT_TIMER_INIT, l1c::IRQ_MODRT);
        r.w32(
            l1c::REG_MASTER_CTRL,
            master | l1c::MASTER_CTRL_TX_ITIMER_EN | l1c::MASTER_CTRL_RX_ITIMER_EN | l1c::MASTER_CTRL_SA_TIMER_EN,
        );
        r.w32(l1c::REG_SMB_STAT_TIMER, l1c::SMB_TIMER);
        r.w32(l1c::REG_MTU, l1c::MTU_VALUE);
        r.w32(l1c::REG_TX_TSO_OFFLOAD_THRESH, l1c::TSO_THRESH);
        r.w32(l1c::REG_TXQ_CTRL, l1c::txq_ctrl(self.chip));
        r.w32(l1c::REG_RXQ_CTRL, l1c::rxq_ctrl(self.chip, self.device.device));
        r.w32(l1c::REG_DMA_CTRL, l1c::dma_ctrl(self.dmar_block));
        if self.interrupts {
            r.w32(l1c::REG_IMR, l1c::IMR_OURS);
        }
        r.flush();
    }

    /// MSI, else INTx, else polling (Linux: MSI, else shared INTx).
    ///
    /// # Safety
    ///
    /// The window is mapped, the rings are set up.
    unsafe fn enable_interrupts(&self) -> bool {
        let r = self.regs;
        let device = &self.device;
        let kind = if let Some(msi) = device.msi() {
            let Some((address, data)) = crate::arch::interrupts::alloc_msi(on_interrupt) else {
                kprintln!("  atl1c       : no MSI target on this machine; frames will be polled for");
                return false;
            };
            CARD.store(r.0, Ordering::Relaxed);
            // SAFETY: contract of the function; the handler is installed.
            unsafe { device.set_msi_vector(&msi, address, data) };
            alloc::format!("MSI -> {address:#018x} data {data:#x}")
        } else {
            CARD.store(r.0, Ordering::Relaxed);
            let Some(gsi) = crate::irq::routing::request(device, on_interrupt) else {
                CARD.store(0, Ordering::Relaxed);
                kprintln!("  atl1c       : no MSI and no known interrupt line; frames will be polled for");
                return false;
            };
            // INTx must not be disabled in the command register (Linux
            // `atl1c_reset_pcie` clears the bit).
            let command = device.config32(0x04) & 0xFFFF;
            // SAFETY: this card's command register; status written as zeros.
            unsafe { device.write_config32(0x04, command & !(1 << 10)) };
            alloc::format!("INTx on GSI {gsi}")
        };
        r.w32(l1c::REG_ISR, 0x7FFF_FFFF);
        r.w32(l1c::REG_IMR, l1c::IMR_OURS);
        r.w32(l1c::REG_ISR, 0);
        r.flush();
        kprintln!("  atl1c       : {kind}, frames arrive by interrupt");
        true
    }

    fn describe_link(&self) -> alloc::string::String {
        if self.speed == 0 {
            alloc::string::String::from("down")
        } else {
            alloc::format!("{}M, {} duplex", self.speed, if self.full_duplex { "full" } else { "half" })
        }
    }

    /// `atl1c_check_link_status`: start the MAC at the resolved speed, or
    /// reset it when the link went away.
    fn check_link(&mut self) {
        let mdio = self.mdio();
        if LINK_EVENT.swap(false, Ordering::AcqRel) {
            // Clear the PHY's interrupt, then let it interrupt again.
            let _ = mdio.read(l1c::MII_ISR);
            if self.interrupts {
                self.regs.w32(l1c::REG_IMR, l1c::IMR_OURS);
            }
        }
        match mdio.link() {
            None if self.speed != 0 => {
                kprintln!("  atl1c       : link down");
                self.hibernate = true;
                self.speed = 0;
                LINK_WORD.store(0, Ordering::Relaxed);
                self.restart();
                let ops = l1c::post_link_ops(self.chip, 0, self.link_patch, None);
                self.post_link(&ops);
            }
            None => {}
            Some((speed, full)) if speed != self.speed || full != self.full_duplex => {
                self.hibernate = false;
                let mdio = self.mdio();
                let r = self.regs;
                // ASPM stays off; the L1 timers follow the speed as in Linux.
                let pm = r.r32(l1c::REG_PM_CTRL);
                r.w32(l1c::REG_PM_CTRL, l1c::pm_ctrl(pm, self.chip, speed, false));
                let cable = if self.chip == Chip::L1d2 { mdio.ext_read(l1c::MIIEXT_PCS, l1c::MIIEXT_CLDCTRL6) } else { None };
                let ops = l1c::post_link_ops(self.chip, speed, self.link_patch, cable);
                self.post_link(&ops);
                r.modify(l1c::REG_TXQ_CTRL, 0, l1c::TXQ_CTRL_EN);
                r.modify(l1c::REG_RXQ_CTRL, 0, l1c::RXQ_CTRL_EN);
                let mac = r.r32(l1c::REG_MAC_CTRL);
                r.w32(l1c::REG_MAC_CTRL, l1c::mac_ctrl_start(mac, speed, full));
                self.speed = speed;
                self.full_duplex = full;
                LINK_WORD.store(u32::from(speed) | (u32::from(full) << 16), Ordering::Relaxed);
                LINK_UPS.fetch_add(1, Ordering::Relaxed);
                let regs = phy_link_regs(mdio);
                let why = l1c::speed_why(self.chip, speed, &regs);
                kprintln!(
                    "  atl1c       : link {}{}; ours ADV {:#06x} 1000T {:#06x}, partner {:#06x} 1000T {:#06x}, PSSR {:#06x}{}",
                    self.describe_link(),
                    cable.map_or(alloc::string::String::new(), |c| alloc::format!(", cable length code {:#x}", c & 0x1FF)),
                    regs.advertise,
                    regs.ctrl1000,
                    regs.lpa,
                    regs.stat1000,
                    regs.pssr,
                    if why == l1c::SpeedWhy::Expected { alloc::string::String::new() } else { alloc::format!(" -- below 1000: {}", why.words()) }
                );
                self.renegotiate_if_slow(mdio, why);
            }
            Some(_) => {}
        }
    }

    /// A gigabit chip up below 1000 because our 1000BASE-T advertisement was
    /// lost, or after a downshift: advertise everything again and restart
    /// auto-negotiation — once per probe (`atl1c_restart_autoneg`). A partner
    /// without 1000BASE-T is left alone: nothing would change.
    fn renegotiate_if_slow(&mut self, mdio: Mdio, why: l1c::SpeedWhy) {
        if self.an_retried || !matches!(why, l1c::SpeedWhy::NotAdvertised | l1c::SpeedWhy::Downshift) {
            return;
        }
        self.an_retried = true;
        AN_RETRIES.fetch_add(1, Ordering::Relaxed);
        let (advertise, ctrl1000) = l1c::advertise(self.chip);
        let ok = mdio.write(l1c::MII_ADVERTISE, advertise).is_some()
            && mdio.write(l1c::MII_CTRL1000, ctrl1000).is_some()
            && mdio.write(l1c::MII_BMCR, l1c::BMCR_AUTONEG_RESET).is_some();
        kprintln!(
            "  atl1c       : restarting auto-negotiation once for 1000 Mbit/s (ADV {advertise:#06x}, 1000T {ctrl1000:#06x}){}",
            if ok { "" } else { "; an MDIO write did not complete" }
        );
    }

    fn post_link(&self, ops: &[Option<(u16, u16)>]) {
        let mdio = self.mdio();
        for &(reg, value) in ops.iter().flatten() {
            let _ = mdio.dbg_write(reg, value);
        }
    }

    /// Reset the MAC and set the rings up again — Linux on a lost link and
    /// on a hardware error (`ATL1C_WORK_EVENT_RESET`).
    fn restart(&mut self) {
        if let Err(status) = mac_soft_reset(self.regs, self.chip) {
            kprintln!("  atl1c       : MAC reset: still busy (idle status {status:#x})");
        }
        let pm = self.regs.r32(l1c::REG_PM_CTRL);
        self.regs.w32(l1c::REG_PM_CTRL, l1c::pm_ctrl(pm, self.chip, 0, false));
        self.configure();
    }

    /// The ring is empty: link changes, errors, overflows.
    fn idle_housekeeping(&mut self) {
        let r = self.regs;
        if !self.interrupts {
            let status = r.r32(l1c::REG_ISR) & l1c::IMR_OURS;
            if status != 0 && status != l1c::IMR_OURS {
                r.w32(l1c::REG_ISR, status | l1c::ISR_DIS_INT);
                note_causes(r, status);
                r.w32(l1c::REG_ISR, 0);
            }
        }
        let errors = ERRORS.load(Ordering::Relaxed);
        if errors != self.errors_seen {
            self.errors_seen = errors;
            let bits = ERROR_BITS.swap(0, Ordering::Relaxed);
            kprintln!("  atl1c       : hardware error (ISR {bits:#010x}: DMA/queue timeout or PCIe link down), restarting the MAC");
            self.speed = 0;
            self.restart();
            self.link_checked_ns = 0;
        }
        let seen = OVERFLOWS.load(Ordering::Relaxed);
        if seen > self.overflow_told && (self.overflow_told == 0 || seen >= self.overflow_told.saturating_mul(10)) {
            self.overflow_told = seen;
            kprintln!(
                "  atl1c       : receive ring overflowed {seen} time(s) ({} descriptors, {}, {} interrupts)",
                self.rx_count,
                if self.interrupts { "interrupts" } else { "polled" },
                INTERRUPTS.load(Ordering::Relaxed)
            );
        }
        let now = crate::time::uptime_ns();
        let period = if self.speed == 0 { 1_000_000_000 } else { 2_000_000_000 };
        if LINK_EVENT.load(Ordering::Acquire) || now.saturating_sub(self.link_checked_ns) >= period {
            self.link_checked_ns = now;
            self.check_link();
        }
    }
}

impl Card for Atl1c {
    fn name(&self) -> &'static str {
        "atl1c"
    }

    fn link(&self) -> Option<(bool, u32)> {
        Some((self.speed != 0, u32::from(self.speed)))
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
        // No link: the MAC is stopped and the ring is reset when it comes.
        if self.speed == 0 || !l1c::tx_free(index, self.regs.r16(l1c::REG_TPD_PRI0_CIDX), TX_RING) {
            self.stats.tx_dropped += 1;
            return Err(CardError::Busy);
        }
        // SAFETY: the pool holds `TX_RING * BUFFER` bytes; the length is checked.
        unsafe {
            let buffer = self.tx_pool.as_ptr::<u8>().add(index * BUFFER);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
        }
        let phys = self.tx_pool.phys().as_u64() + (index * BUFFER) as u64;
        let [word0, addr] = l1c::tpd(phys, frame.len());
        let d = self.ring_ptr::<u64>(Self::tpd_offset(index));
        // SAFETY: the descriptor is inside ring 0; the card reads it only
        // after the producer index moves.
        unsafe {
            d.add(1).write_volatile(addr);
            d.write_volatile(word0);
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        self.tx_next = (index + 1) % TX_RING;
        self.regs.w16(l1c::REG_TPD_PRI0_PIDX, self.tx_next as u16);
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let at = self.rrd_offset(self.rx_next);
        let d = self.ring_ptr::<u32>(at);
        // SAFETY: the result descriptor is inside the RRD ring.
        let (word0, word3) = unsafe { (d.read_volatile(), d.add(3).read_volatile()) };
        let rx = l1c::rx_status(word0, word3, self.rx_count, FRAME_MAX);
        let index = match rx {
            Rx::Empty => {
                self.idle_housekeeping();
                return None;
            }
            Rx::Frame { index, .. } | Rx::Bad { index } => index,
        };
        core::sync::atomic::fence(Ordering::SeqCst);
        let taken = match rx {
            Rx::Frame { len, .. } => {
                // SAFETY: the buffer is allocated, the length checked.
                unsafe {
                    let buffer = self.rx_pool.as_ptr::<u8>().add(index * BUFFER);
                    core::ptr::copy_nonoverlapping(buffer, frame.as_mut_ptr(), len);
                }
                self.stats.rx_frames += 1;
                self.stats.rx_bytes += len as u64;
                Some(len)
            }
            _ => {
                self.stats.rx_dropped += 1;
                None
            }
        };
        // SAFETY: see above; the descriptor is ours again.
        unsafe { d.add(3).write_volatile(0) };
        core::sync::atomic::fence(Ordering::SeqCst);
        self.regs.w32(l1c::REG_MB_RFD0_PROD_IDX, l1c::rfd_producer_after(index, self.rx_count));
        self.rx_next = (self.rx_next + 1) % self.rx_count;
        taken
    }

    fn stats(&self) -> Stats {
        self.stats
    }
}

// ---------------------------------------------------------------------------
// Bring-up steps
// ---------------------------------------------------------------------------

/// Bytes of the ring block for `rx` receive descriptors.
const fn ring_bytes(rx: usize) -> usize {
    2 * TX_RING * l1c::TPD_SIZE + rx * (l1c::RFD_SIZE + l1c::RRD_SIZE)
}

/// The first atl1c card on the bus.
///
/// # Safety
///
/// As [`pci::for_each`].
unsafe fn find(root: &pci::Root) -> Option<(Device, &'static Model)> {
    let mut found = None;
    // SAFETY: contract of the function.
    unsafe {
        pci::for_each(root, |device| {
            if let Some(model) = ids::lookup(device.vendor, device.device).filter(|m| m.driver() == Driver::Atl1c) {
                found = Some((*device, model));
                return false;
            }
            true
        });
    }
    found
}

/// The PCI Express capability of the card.
fn express(device: &Device) -> Option<usize> {
    let mut at = None;
    device.for_each_capability(|id, offset| {
        if id == 0x10 {
            at = Some(offset);
            return false;
        }
        true
    });
    at
}

/// `atl1c_reset_pcie` with `ATL1C_PCIE_L0S_L1_DISABLE`, plus the L2cb v2.1
/// misc bit of `atl1c_patch_assign` and ASPM off in the PCIe Link Control.
///
/// # Safety
///
/// `device` is this card, `r` its mapped window.
unsafe fn reset_pcie(r: Regs, device: &Device, chip: Chip) {
    if chip == Chip::L2cB2 && device.revision == l1c::L2CB_V21 {
        // SAFETY: indirect access to this card's PCIe block.
        unsafe {
            device.write_config32(l1c::PCIE_IND_ACC_ADDR, l1c::REG_PCIE_DEV_MISC_CTRL);
            let misc = device.config32(l1c::PCIE_IND_ACC_DATA) & !0x100;
            device.write_config32(l1c::PCIE_IND_ACC_ADDR, l1c::REG_PCIE_DEV_MISC_CTRL);
            device.write_config32(l1c::PCIE_IND_ACC_DATA, misc);
        }
    }
    // Wake-on-LAN status is cleared by reading, then everything off.
    let _ = r.r32(l1c::REG_WOL_CTRL);
    r.w32(l1c::REG_WOL_CTRL, 0);
    if let Some(cap) = express(device) {
        // Device Status: clear the error bits (write one to clear).
        let control = device.config32(cap + 0x08) & 0xFFFF;
        // SAFETY: contract of the function.
        unsafe { device.write_config32(cap + 0x08, control | (0xF << 16)) };
        // Link Control: ASPM L0s/L1 off (the work-around, see the module
        // comment); Link Status written as zeros (its bits are RW1C).
        let link = device.config32(cap + 0x10) & 0xFFFF;
        // SAFETY: contract of the function.
        unsafe { device.write_config32(cap + 0x10, link & !0x0003) };
    }
    r.modify(l1c::REG_LTSSM_ID_CTRL, l1c::LTSSM_ID_EN_WRO, 0);

    // `atl1c_pcie_patch`.
    let master = r.r32(l1c::REG_MASTER_CTRL) & !l1c::MASTER_CTRL_CLK_SEL_DIS;
    r.w32(l1c::REG_MASTER_CTRL, master);
    if matches!(chip, Chip::L1c | Chip::L2c) {
        r.modify(l1c::REG_PCIE_PHYMISC, 0, l1c::PCIE_PHYMISC_FORCE_RCV_DET);
    } else if master & l1c::MASTER_CTRL_WAKEN_25M == 0 {
        r.w32(l1c::REG_MASTER_CTRL, master | l1c::MASTER_CTRL_WAKEN_25M);
    }
    if chip == Chip::L2cB && device.revision == l1c::L2CB_V10 {
        // CDR bandwidth 3 and L0s threshold 3; a longer L1 sync timer.
        r.modify(l1c::REG_PCIE_PHYMISC2, (3 << 16) | (3 << 18), (3 << 16) | (3 << 18));
        r.modify(l1c::REG_LINK_CTRL, 0, l1c::LINK_CTRL_EXT_SYNC);
    }
    if matches!(chip, Chip::L2cB | Chip::L1d) {
        r.modify(l1c::REG_PM_CTRL, 0, l1c::PM_CTRL_L0S_BUFSRX_EN);
        r.modify(l1c::REG_DMA_DBG, l1c::DMA_DBG_VENDOR_MSG, 0);
    }
    let pm = r.r32(l1c::REG_PM_CTRL);
    r.w32(l1c::REG_PM_CTRL, l1c::pm_ctrl(pm, chip, 0, false));
    delay_ms(5);
}

/// `atl1c_phy_reset`: release the PHY from reset and write the per-chip
/// values. `false` — an MDIO access failed.
fn phy_reset(mdio: Mdio, chip: Chip) -> bool {
    let r = mdio.r;
    let found = r.r32(l1c::REG_GPHY_CTRL);
    GPHY_FOUND.store(found, Ordering::Relaxed);
    if chip.gigabit() && found & l1c::GPHY_CTRL_GIGA_DIS != 0 {
        kprintln!("  atl1c       : GPHY_CTRL {found:#010x} had 1000BASE-T disabled (left by the BIOS or a sleeping OS); enabling it");
    }
    let ctrl = l1c::gphy_reset(found, chip);
    r.w32(l1c::REG_GPHY_CTRL, ctrl);
    r.flush();
    delay_us(10);
    r.w32(l1c::REG_GPHY_CTRL, ctrl | l1c::GPHY_CTRL_EXT_RESET);
    r.flush();
    delay_us(l1c::GPHY_CTRL_EXT_RST_US);
    let ok = mdio.run(l1c::phy_reset_ops(chip));
    ok & mdio.write(l1c::MII_IER, l1c::IER_LINK_UP | l1c::IER_LINK_DOWN).is_some()
}

/// Stop the queues and the MAC (`atl1c_stop_mac`), then the soft reset
/// with its tail (`atl1c_reset_mac`). `Err` — the idle status still busy.
fn mac_soft_reset(r: Regs, chip: Chip) -> Result<(), u32> {
    r.modify(l1c::REG_RXQ_CTRL, l1c::RXQ_CTRL_EN, 0);
    r.modify(l1c::REG_TXQ_CTRL, l1c::TXQ_CTRL_EN, 0);
    let _ = wait_idle(r, l1c::IDLE_STATUS_RXQ_BUSY | l1c::IDLE_STATUS_TXQ_BUSY);
    r.modify(l1c::REG_MAC_CTRL, l1c::MAC_CTRL_TX_EN | l1c::MAC_CTRL_RX_EN, 0);
    let _ = wait_idle(r, l1c::IDLE_STATUS_TXMAC_BUSY | l1c::IDLE_STATUS_RXMAC_BUSY);

    let master = r.r32(l1c::REG_MASTER_CTRL) | l1c::MASTER_CTRL_OOB_DIS;
    r.w32(l1c::REG_MASTER_CTRL, master | l1c::MASTER_CTRL_SOFT_RST);
    r.flush();
    delay_ms(10);
    wait_idle(r, l1c::IDLE_STATUS_MASK)?;
    r.w32(l1c::REG_MASTER_CTRL, master);
    r.modify(l1c::REG_MAC_CTRL, 0, l1c::MAC_CTRL_SPEED_MODE_SW);
    let slow = l1c::SERDES_PHY_CLK_SLOWDOWN | l1c::SERDES_MAC_CLK_SLOWDOWN;
    match chip {
        Chip::L2cB => r.modify(l1c::REG_SERDES, slow, 0),
        Chip::L2cB2 | Chip::L1d2 => r.modify(l1c::REG_SERDES, 0, slow),
        _ => {}
    }
    Ok(())
}

fn reset_mac(r: Regs, chip: Chip) -> Result<(), Atl1cError> {
    mac_soft_reset(r, chip).map_err(|status| {
        kprintln!("  atl1c       : MAC soft reset: idle status {status:#x} after 20 ms");
        Atl1cError::ResetTimeout
    })
}

/// `atl1c_phy_init` for auto-sense: PHY ID, advertisement, AN restart.
fn phy_init(mdio: Mdio, chip: Chip) -> Result<(u16, u16), Atl1cError> {
    let id1 = mdio.read(l1c::MII_PHYSID1).ok_or(Atl1cError::PhyTimeout)?;
    let id2 = mdio.read(l1c::MII_PHYSID2).ok_or(Atl1cError::PhyTimeout)?;
    if id1 == 0xFFFF && id2 == 0xFFFF {
        return Err(Atl1cError::PhyTimeout);
    }
    let (advertise, ctrl1000) = l1c::advertise(chip);
    mdio.write(l1c::MII_ADVERTISE, advertise).ok_or(Atl1cError::PhyTimeout)?;
    mdio.write(l1c::MII_CTRL1000, ctrl1000).ok_or(Atl1cError::PhyTimeout)?;
    mdio.write(l1c::MII_BMCR, l1c::BMCR_AUTONEG_RESET).ok_or(Atl1cError::PhyTimeout)?;
    Ok((id1, id2))
}

/// The PHY registers that explain a link's speed.
fn phy_link_regs(mdio: Mdio) -> l1c::PhyLinkRegs {
    let read = |reg| mdio.read(reg).unwrap_or(0);
    let regs = l1c::PhyLinkRegs {
        bmcr: read(l1c::MII_BMCR),
        advertise: read(l1c::MII_ADVERTISE),
        ctrl1000: read(l1c::MII_CTRL1000),
        lpa: read(l1c::MII_LPA),
        stat1000: read(l1c::MII_STAT1000),
        pssr: read(l1c::MII_GIGA_PSSR),
    };
    PHY_A.store(
        u64::from(regs.bmcr) | (u64::from(regs.advertise) << 16) | (u64::from(regs.ctrl1000) << 32) | (u64::from(regs.lpa) << 48),
        Ordering::Relaxed,
    );
    PHY_B.store(u64::from(regs.stat1000) | (u64::from(regs.pssr) << 16) | (1 << 32), Ordering::Relaxed);
    regs
}

/// `nic` in the shell (14.12): the negotiated speed and duplex of the atl1c
/// card and why it is what it is. Empty — no atl1c card runs.
#[must_use]
pub fn report() -> alloc::vec::Vec<alloc::string::String> {
    use alloc::format;
    let mut out = alloc::vec::Vec::new();
    let (Some(model), base) = (RUNNING.load(Ordering::Relaxed).checked_sub(1).and_then(|i| ids::MODELS.get(i)), BASE.load(Ordering::Relaxed))
    else {
        return out;
    };
    if base == 0 {
        return out;
    }
    let r = Regs(base);
    let word = LINK_WORD.load(Ordering::Relaxed);
    let speed = (word & 0xFFFF) as u16;
    let link = if speed == 0 { alloc::string::String::from("down") } else { format!("{speed} Mbit/s, {} duplex", if word >> 16 != 0 { "full" } else { "half" }) };
    out.push(format!("  atl1c {} ({}): link {link}", model.name, if model.chip.gigabit() { "gigabit" } else { "fast Ethernet" }));
    let mac_ctrl = r.r32(l1c::REG_MAC_CTRL);
    let mac_speed = match (mac_ctrl >> 20) & 3 {
        2 => "1000",
        1 => "10/100",
        _ => "?",
    };
    out.push(format!(
        "  MAC_CTRL {mac_ctrl:#010x} (MAC at {mac_speed}, {} duplex, tx {} rx {})  GPHY_CTRL {:#010x} (found {:#010x})",
        if mac_ctrl & (1 << 5) != 0 { "full" } else { "half" },
        if mac_ctrl & l1c::MAC_CTRL_TX_EN != 0 { "on" } else { "off" },
        if mac_ctrl & l1c::MAC_CTRL_RX_EN != 0 { "on" } else { "off" },
        r.r32(l1c::REG_GPHY_CTRL),
        GPHY_FOUND.load(Ordering::Relaxed)
    ));
    let a = PHY_A.load(Ordering::Relaxed);
    let b = PHY_B.load(Ordering::Relaxed);
    if b >> 32 != 0 {
        let regs = l1c::PhyLinkRegs {
            bmcr: a as u16,
            advertise: (a >> 16) as u16,
            ctrl1000: (a >> 32) as u16,
            lpa: (a >> 48) as u16,
            stat1000: b as u16,
            pssr: (b >> 16) as u16,
        };
        out.push(format!(
            "  PHY at the last link-up: BMCR {:#06x} ADV {:#06x} 1000T-ctrl {:#06x} | partner LPA {:#06x} 1000T-stat {:#06x} | PSSR {:#06x}",
            regs.bmcr, regs.advertise, regs.ctrl1000, regs.lpa, regs.stat1000, regs.pssr
        ));
        let at = l1c::link_from_pssr(regs.pssr).map_or(0, |(s, _)| s);
        out.push(format!(
            "  partner offers 1000BASE-T: {}; why this speed: {}",
            if regs.stat1000 & 0x0C00 != 0 { "yes" } else { "no" },
            l1c::speed_why(model.chip, at, &regs).words()
        ));
    }
    out.push(format!(
        "  link-ups {}, auto-negotiation restarts for 1000 {}, interrupts {}, errors {}, rx overflows {}",
        LINK_UPS.load(Ordering::Relaxed),
        AN_RETRIES.load(Ordering::Relaxed),
        INTERRUPTS.load(Ordering::Relaxed),
        ERRORS.load(Ordering::Relaxed),
        OVERFLOWS.load(Ordering::Relaxed)
    ));
    out
}

/// `atl1c_read_mac_addr`: the address and where it came from.
fn read_mac(r: Regs, mdio: Mdio, chip: Chip) -> ([u8; 6], &'static str) {
    let current = || l1c::mac_from_sta(r.r32(l1c::REG_MAC_STA_ADDR), r.r32(l1c::REG_MAC_STA_ADDR + 4));
    let mac = current();
    if l1c::valid_mac(mac) {
        return (mac, "left by the firmware");
    }
    let otp = r.r32(l1c::REG_OTP_CTRL);
    let source = if l1c::eeprom_exists(r.r32(l1c::REG_TWSI_DEBUG), r.r32(l1c::REG_MASTER_CTRL)) {
        if l1c::otp_clock_needed(chip) && otp & l1c::OTP_CTRL_CLK_EN == 0 {
            r.w32(l1c::REG_OTP_CTRL, otp | l1c::OTP_CTRL_CLK_EN);
            r.flush();
            delay_ms(1);
        }
        let raised = l1c::raise_voltage(chip)
            && mdio
                .dbg_read(l1c::MIIDBG_ANACTRL)
                .and_then(|v| mdio.dbg_write(l1c::MIIDBG_ANACTRL, v & !l1c::ANACTRL_HB_EN))
                .and_then(|()| mdio.dbg_read(l1c::MIIDBG_VOLT_CTRL))
                .and_then(|v| mdio.dbg_write(l1c::MIIDBG_VOLT_CTRL, v | l1c::VOLT_CTRL_SWLOWEST))
                .is_some();
        if raised {
            delay_us(20);
        }
        r.modify(l1c::REG_TWSI_CTRL, 0, l1c::TWSI_CTRL_SW_LDSTART);
        let mut loaded = false;
        for _ in 0..l1c::TWSI_POLLS {
            delay_ms(10);
            if r.r32(l1c::REG_TWSI_CTRL) & l1c::TWSI_CTRL_SW_LDSTART == 0 {
                loaded = true;
                break;
            }
        }
        if raised {
            let _ = mdio.dbg_read(l1c::MIIDBG_ANACTRL).and_then(|v| mdio.dbg_write(l1c::MIIDBG_ANACTRL, v | l1c::ANACTRL_HB_EN));
            let _ = mdio
                .dbg_read(l1c::MIIDBG_VOLT_CTRL)
                .and_then(|v| mdio.dbg_write(l1c::MIIDBG_VOLT_CTRL, v & !l1c::VOLT_CTRL_SWLOWEST));
            delay_us(20);
        }
        if loaded { "loaded from the EEPROM/OTP" } else { "EEPROM/OTP load timed out" }
    } else {
        "no EEPROM/OTP fitted"
    };
    if l1c::otp_clock_needed(chip) {
        r.w32(l1c::REG_OTP_CTRL, otp & !l1c::OTP_CTRL_CLK_EN);
        delay_ms(1);
    }
    let mac = current();
    if source.starts_with("loaded") && l1c::valid_mac(mac) {
        return (mac, source);
    }
    kprintln!("  atl1c       : no factory address ({source}), using a local one");
    let seed = crate::time::uptime_ns().to_le_bytes();
    ([0x02, 0x19, 0x69, seed[0], seed[1], seed[2]], "local")
}

/// The DMA read block from the PCIe Max Read Request Size; below 512 bytes
/// the MRRS is raised to 512, as Linux does. Returns (block, MRRS in bytes).
///
/// # Safety
///
/// `device` is this card.
unsafe fn dma_read_block(device: &Device) -> (u32, u32) {
    let Some(cap) = express(device) else { return (2, 512) };
    let control = device.config32(cap + 0x08) & 0xFFFF;
    let mrrs = 128u32 << ((control >> 12) & 7);
    let (block, raise) = l1c::dmar_block(mrrs);
    if raise {
        // SAFETY: contract of the function; Device Status written as zeros.
        unsafe { device.write_config32(cap + 0x08, (control & !(7 << 12)) | (2 << 12)) };
        return (block, 512);
    }
    (block, mrrs)
}

/// Map the register window.
///
/// # Safety
///
/// The kernel runs on its own page tables.
unsafe fn map_window(phys: PhysAddr, size: usize) -> Result<Regs, Atl1cError> {
    let virt: VirtAddr = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: contract of the function; device registers need `DEVICE`.
    unsafe { crate::arch::map_active(virt, phys, size, flags) }.map_err(|_| Atl1cError::MapFailed)?;
    Ok(Regs(virt.as_usize()))
}

/// Does the kernel run this card (device list).
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    ids::driven_by(vendor, device, Driver::Atl1c)
}

/// What Windows calls the running card, for «Сетевые подключения».
#[must_use]
pub fn product() -> &'static str {
    match RUNNING.load(Ordering::Relaxed) {
        0 => "Atheros PCI-E Ethernet Controller",
        i => ids::MODELS.get(i - 1).map_or("Atheros PCI-E Ethernet Controller", |m| m.product),
    }
}

// The list of network cards the kernel has no driver for lives in
// [`super::e1000::undriven`]: it asks the bus, not a driver.
