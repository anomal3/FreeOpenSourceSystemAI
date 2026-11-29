//! Realtek r8169 family — one driver for the wired Realtek cards of nearly
//! every desktop board and half the laptops: RTL8169/8110 (PCI), RTL8101/
//! 8102/8105/8106 (100M), RTL8168/8111 B…H, EP, FP/8117, RTL8411 (1G),
//! RTL8125A/B/D/BP and Killer E3000/E5000 (2.5G), RTL8126A (5G).
//!
//! # Where it comes from
//!
//! The first driver here was RTL8125-only (15.11, Roman's MSI PRO B840-P,
//! `10ec:8125`), written after FreeBSD `rge(4)` and checked against Linux
//! `r8169`. On 30.11 it became this one: the chip is named by the XID in
//! `TxConfig` (`rtl_nic::identify`, Linux's `rtl_chip_infos` table), and
//! numbers that differ by revision — `RxConfig`, `TxConfig`, FIFO sizes, PLL
//! bits, PHY sequences — come from the `rtl-nic` crate, where host tests
//! check them. **The 8125 path is the first driver's, register for
//! register** (the `rtl-nic` tests pin its PHY writes and register values).
//!
//! # Two register layouts
//!
//! 8125/8126: 32-bit `IntrMask`/`IntrStatus` at `0x38`/`0x3c`, transmit poll
//! at `0x90`, PHY behind OCP. Everything older: 16-bit interrupt registers at
//! `0x3c`/`0x3e`, transmit poll byte at `0x38`, the PHY behind `PHYAR`
//! (`0x60`) up to the 8168F and behind OCP from the 8168G. ERI (`0x70`/`0x74`)
//! reaches the extended MAC registers of the 8168E and later.
//!
//! # What is not done
//!
//! No PHY firmware patch (Linux loads `rtl_nic/*.fw`; without it Linux warns
//! and links), no EPHY tables of `rtl_hw_start_8168x` (the board firmware
//! has left the PCIe PHY set up; FreeBSD `re(4)` relies on the same), no DASH
//! hand-over on 8168DP/EP business boards, no jumbo frames, no checksum or
//! VLAN offload.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use rtl_nic::phy::{OcpPager, PhyOp};
use rtl_nic::ring::{self, Rx};
use rtl_nic::{Chip, Family};

use super::card::{Card, CardError, FRAME_MAX, Stats};
use crate::kprintln;
use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};

const MAC0: usize = 0x00;
const MAC4: usize = 0x04;
const MAR0: usize = 0x08;
const MAR4: usize = 0x0c;
const TX_DESC_LO: usize = 0x20;
const TX_DESC_HI: usize = 0x24;
const INT_CFG0: usize = 0x34;
const CHIP_CMD: usize = 0x37;
/// 8125: `IntrMask_8125` (32 bits). Older: `TxPoll` (byte).
const INTR_MASK_8125: usize = 0x38;
const TX_POLL_LEGACY: usize = 0x38;
/// 8125: `IntrStatus_8125` (32 bits). Older: `IntrMask` (16 bits).
const INTR_STATUS_8125: usize = 0x3c;
const INTR_MASK_LEGACY: usize = 0x3c;
const INTR_STATUS_LEGACY: usize = 0x3e;
const TX_CONFIG: usize = 0x40;
const RX_CONFIG: usize = 0x44;
const CFG9346: usize = 0x50;
const CONFIG1: usize = 0x52;
const CONFIG2: usize = 0x53;
const CONFIG3: usize = 0x54;
const CONFIG5: usize = 0x56;
const PHYAR: usize = 0x60;
const PHY_STATUS: usize = 0x6c;
const PMCH: usize = 0x6f;
const ERIDR: usize = 0x70;
const ERIAR: usize = 0x74;
const INT_CFG1: usize = 0x7a;
const TX_POLL_8125: usize = 0x90;
const MAC_OCP: usize = 0xb0;
const PHY_OCP: usize = 0xb8;
const MCU: usize = 0xd3;
const RX_MAX_SIZE: usize = 0xda;
const CPLUS_CMD: usize = 0xe0;
const INTR_MITIGATE: usize = 0xe2;
const RX_DESC_LO: usize = 0xe4;
const RX_DESC_HI: usize = 0xe8;
const MAX_TX_PACKET: usize = 0xec;
const MISC: usize = 0xf0;
const MAC_BACKUP: usize = 0x19e0;

const CMD_RESET: u8 = 0x10;
const CMD_RX_ENABLE: u8 = 0x08;
const CMD_TX_ENABLE: u8 = 0x04;
const CMD_STOP_REQ: u8 = 0x80;
const MISC_RXDV_GATE: u32 = 1 << 19;
const MCU_NOW_IS_OOB: u8 = 0x80;
const MCU_FIFOS_EMPTY: u8 = 0x30;
const MCU_LINK_LIST_READY: u8 = 0x02;
const TXCFG_EMPTY: u32 = 1 << 11;
/// `TxPoll`: normal-priority queue.
const TX_POLL_NPQ: u8 = 0x40;

const PHY_LINK: u16 = 0x0002;

/// Принимать: широковещательные, свои и (раз таблица открыта) групповые.
const RX_ACCEPT: u32 = 0x08 | 0x02 | 0x04;
/// The 8125 `TxConfig` of the first driver.
const TX_CONFIG_8125: u32 = 0x0300_0700;

/// Transmit descriptors.
const RING: usize = 64;
/// Receive descriptors (25.11, hw-log19: a 40 MB page in OBSOS overflowed the
/// 64-slot ring while the receive task polled every 5 ms under load). 256
/// slots of [`RX_BUFFER`] — 384 KiB; when the DMA window has no room for
/// them, [`RX_RING_SMALL`].
const RX_RING: usize = 256;
const RX_RING_SMALL: usize = 64;
const DESC_SIZE: usize = ring::DESC_SIZE;
const BUFFER: usize = 2048;
/// A receive buffer: a whole frame with FCS and a VLAN tag fits ([`RX_MAX`]).
const RX_BUFFER: usize = 1536;
/// Наибольший принимаемый кадр с контрольной суммой и меткой VLAN.
const RX_MAX: u16 = 1536;

const INTR_RDU: u32 = 1 << 4;
const INTR_LINK: u32 = 1 << 5;
const INTR_FIFO_OVER: u32 = 1 << 6;

/// Register window for the 8125 family: everything touched lies below.
const WINDOW_8125: usize = 0x7000;
/// Register window of the older chips (their BAR is 256 bytes to 4 KiB).
const WINDOW_LEGACY: usize = 0x1000;

/// The register window for the interrupt handler (zero — no MSI set up).
static CARD: AtomicUsize = AtomicUsize::new(0);
/// The card in [`CARD`] has the 8125 register layout.
static WIDE: AtomicBool = AtomicBool::new(false);
/// Receive overflows (RDU / FIFO over) seen, for the log.
static OVERFLOWS: AtomicU32 = AtomicU32::new(0);
/// Interrupts taken (for the log line «N interrupts»).
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
/// Link change interrupts not yet looked at.
static LINK_EVENTS: AtomicU32 = AtomicU32::new(0);

/// MSI from the card: acknowledge the causes (write-1-to-clear — an
/// unacknowledged cause never raises the next message) and wake the network
/// task. The frames are taken by the task, not here.
pub fn on_interrupt() {
    let base = CARD.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let regs = Regs(base);
    let causes = if WIDE.load(Ordering::Relaxed) {
        let causes = regs.r32(INTR_STATUS_8125);
        if causes == 0 || causes == u32::MAX {
            return;
        }
        regs.w32(INTR_STATUS_8125, causes);
        causes
    } else {
        let causes = regs.r16(INTR_STATUS_LEGACY);
        if causes == 0 || causes == u16::MAX {
            return;
        }
        regs.w16(INTR_STATUS_LEGACY, causes);
        u32::from(causes)
    };
    note_causes(causes);
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    super::on_interrupt();
}

fn note_causes(causes: u32) {
    if causes & (INTR_RDU | INTR_FIFO_OVER) != 0 {
        OVERFLOWS.fetch_add(1, Ordering::Relaxed);
    }
    if causes & INTR_LINK != 0 {
        LINK_EVENTS.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub enum R8169Error {
    NoCard,
    BadBar,
    MapFailed,
    /// Карта не отвечает (`TxConfig` = все единицы).
    Dead,
    /// Модель, которой этот драйвер не знает.
    Unknown(u32),
    /// Known, not driven (RTL8127A).
    Unsupported(&'static str),
    ResetTimeout,
    NoMemory(DmaError),
}

impl core::fmt::Display for R8169Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoCard => f.write_str("no Realtek r8169-family card on the bus"),
            Self::BadBar => f.write_str("no memory BAR"),
            Self::MapFailed => f.write_str("cannot map the register window"),
            Self::Dead => f.write_str("the card answers all ones"),
            Self::Unknown(tx) => write!(f, "unknown chip (TxConfig {tx:#010x}, xid {:#05x})", rtl_nic::chip::xid(*tx)),
            Self::Unsupported(name) => write!(f, "{name} is known, but this driver does not run it"),
            Self::ResetTimeout => f.write_str("the card did not come out of reset"),
            Self::NoMemory(err) => write!(f, "cannot allocate the rings: {err}"),
        }
    }
}

/// Окно регистров.
#[derive(Clone, Copy)]
struct Regs(usize);

impl Regs {
    fn r8(self, at: usize) -> u8 {
        // SAFETY: смещение внутри отображённого окна.
        unsafe { ((self.0 + at) as *const u8).read_volatile() }
    }
    fn r16(self, at: usize) -> u16 {
        // SAFETY: см. `r8`; смещение выровнено.
        unsafe { ((self.0 + at) as *const u16).read_volatile() }
    }
    fn r32(self, at: usize) -> u32 {
        // SAFETY: см. `r8`.
        unsafe { ((self.0 + at) as *const u32).read_volatile() }
    }
    fn w8(self, at: usize, v: u8) {
        // SAFETY: см. `r8`.
        unsafe { ((self.0 + at) as *mut u8).write_volatile(v) }
    }
    fn w16(self, at: usize, v: u16) {
        // SAFETY: см. `r8`.
        unsafe { ((self.0 + at) as *mut u16).write_volatile(v) }
    }
    fn w32(self, at: usize, v: u32) {
        // SAFETY: см. `r8`.
        unsafe { ((self.0 + at) as *mut u32).write_volatile(v) }
    }
    /// Дождаться условия не дольше `us` микросекунд.
    fn wait(self, us: u64, ready: impl Fn(Self) -> bool) -> bool {
        let until = crate::time::uptime_ns().saturating_add(us * 1000);
        // Предел и в оборотах: часы на ранней загрузке могут ещё стоять.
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

    /// Регистр микроконтроллера MAC (OCP).
    fn mac_read(self, reg: u16) -> u16 {
        self.w32(MAC_OCP, u32::from(reg >> 1) << 16);
        self.r32(MAC_OCP) as u16
    }
    fn mac_write(self, reg: u16, v: u16) {
        self.w32(MAC_OCP, 0x8000_0000 | (u32::from(reg >> 1) << 16) | u32::from(v));
    }
    fn mac_modify(self, reg: u16, clear: u16, set: u16) {
        let v = self.mac_read(reg);
        self.mac_write(reg, (v & !clear) | set);
    }

    /// Регистр PHY через OCP (стандартный MII `n` — по адресу `0xA400 + 2n`).
    fn phy_read(self, reg: u16) -> u16 {
        self.w32(PHY_OCP, u32::from(reg >> 1) << 16);
        let _ = self.wait(1000, |r| r.r32(PHY_OCP) & 0x8000_0000 != 0);
        self.r32(PHY_OCP) as u16
    }
    fn phy_write(self, reg: u16, v: u16) {
        self.w32(PHY_OCP, 0x8000_0000 | (u32::from(reg >> 1) << 16) | u32::from(v));
        let _ = self.wait(1000, |r| r.r32(PHY_OCP) & 0x8000_0000 == 0);
    }
    fn phy_modify(self, reg: u16, clear: u16, set: u16) {
        let v = self.phy_read(reg);
        self.phy_write(reg, (v & !clear) | set);
    }

    /// MII register through `PHYAR` (8168F and older).
    fn mii_read(self, reg: u8) -> u16 {
        self.w32(PHYAR, rtl_nic::phy::phyar_read(reg));
        let _ = self.wait(500, |r| r.r32(PHYAR) & 0x8000_0000 != 0);
        let v = self.r32(PHYAR) as u16;
        delay_us(20);
        v
    }
    fn mii_write(self, reg: u8, v: u16) {
        self.w32(PHYAR, rtl_nic::phy::phyar_write(reg, v));
        let _ = self.wait(500, |r| r.r32(PHYAR) & 0x8000_0000 == 0);
        delay_us(20);
    }

    /// Extended MAC register through ERI; `mask` — which bytes (bit per byte).
    fn eri_write(self, addr: u16, mask: u32, v: u32) {
        self.w32(ERIDR, v);
        self.w32(ERIAR, 0x8000_0000 | (mask << 12) | u32::from(addr));
        let _ = self.wait(1000, |r| r.r32(ERIAR) & 0x8000_0000 == 0);
    }
    fn eri_read(self, addr: u16) -> u32 {
        self.w32(ERIAR, (0xf << 12) | u32::from(addr));
        let _ = self.wait(1000, |r| r.r32(ERIAR) & 0x8000_0000 != 0);
        self.r32(ERIDR)
    }
    fn eri_modify(self, addr: u16, clear: u32, set: u32) {
        let v = self.eri_read(addr);
        self.eri_write(addr, 0xf, (v & !clear) | set);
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

/// Runs [`PhyOp`] lists against the PHY of one chip.
struct Phy {
    regs: Regs,
    ocp: bool,
    pager: OcpPager,
}

impl Phy {
    fn new(regs: Regs, chip: &Chip) -> Self {
        Self { regs, ocp: chip.phy_ocp(), pager: OcpPager::default() }
    }

    fn read(&self, reg: u8) -> u16 {
        if self.ocp { self.regs.phy_read(self.pager.address(reg)) } else { self.regs.mii_read(reg) }
    }

    fn write(&self, reg: u8, v: u16) {
        if self.ocp {
            self.regs.phy_write(self.pager.address(reg), v);
        } else {
            self.regs.mii_write(reg, v);
        }
    }

    fn run<'a>(&mut self, ops: impl IntoIterator<Item = &'a PhyOp>) {
        for op in ops {
            match *op {
                PhyOp::Page(page) => {
                    if self.ocp {
                        self.pager.page(page);
                    } else {
                        self.regs.mii_write(0x1f, page);
                    }
                }
                PhyOp::Write(reg, v) => self.write(reg, v),
                PhyOp::Modify(reg, clear, set) => {
                    let v = self.read(reg);
                    self.write(reg, (v & !clear) | set);
                }
                PhyOp::Ocp(addr, clear, set) => {
                    if clear == 0xffff {
                        self.regs.phy_write(addr, set);
                    } else {
                        self.regs.phy_modify(addr, clear, set);
                    }
                }
                PhyOp::Delay(us) => delay_us(u64::from(us)),
            }
        }
    }
}

pub struct R8169 {
    regs: Regs,
    chip: Chip,
    rx_ring: DmaBuffer,
    tx_ring: DmaBuffer,
    rx_pool: DmaBuffer,
    tx_pool: DmaBuffer,
    rx_next: usize,
    tx_next: usize,
    /// Receive descriptors in the ring ([`RX_RING`] or [`RX_RING_SMALL`]).
    rx_count: usize,
    /// Overflows already told to the log.
    overflow_told: u32,
    /// Frames arrive by MSI/MSI-X (25.11), not by polling.
    interrupts: bool,
    /// Last `PHYstatus` told to the log, and when it was last looked at.
    link_told: u16,
    link_checked_ns: u64,
    mac: [u8; 6],
    stats: Stats,
    vendor_id: u16,
    device_id: u16,
    address: pci::Address,
}

// SAFETY: как у `e1000`: только свои буферы DMA и окно регистров, под замком
// интерфейса.
unsafe impl Send for R8169 {}

impl R8169 {
    /// Найти карту и запустить её.
    ///
    /// # Safety
    ///
    /// Ядро на своих таблицах страниц, `root` — живая шина PCI.
    pub unsafe fn probe(root: &pci::Root) -> Result<Self, R8169Error> {
        let mut found: Option<Device> = None;
        // SAFETY: контракт функции.
        unsafe {
            pci::for_each(root, |device| {
                if rtl_nic::chip::supports(device.vendor, device.device) {
                    found = Some(*device);
                    return false;
                }
                true
            });
        }
        let device = found.ok_or(R8169Error::NoCard)?;
        // Registers: BAR2 (MMIO) on the PCIe chips, BAR1 on the PCI 8169.
        let (bar_index, bar) = [2usize, 1, 0, 4]
            .into_iter()
            .find_map(|i| device.memory_bar(i).map(|bar| (i, bar)))
            .ok_or(R8169Error::BadBar)?;
        let wide_ids = matches!(
            rtl_nic::chip::family_by_pci(device.vendor, device.device),
            Some(Family::Rtl8125 | Family::Rtl8126)
        );
        let window = match device.memory_bar_size(bar_index) {
            Some(size) if wide_ids => (size as usize).min(WINDOW_8125),
            Some(size) => (size as usize).clamp(0x100, WINDOW_LEGACY),
            None if wide_ids => WINDOW_8125,
            None => WINDOW_LEGACY,
        };
        // SAFETY: адресов колец карта ещё не знает.
        unsafe { device.enable_bus_master() };
        // SAFETY: контракт функции.
        let regs = unsafe { map_window(bar, window.next_multiple_of(4096)) }?;

        let tx_config = regs.r32(TX_CONFIG);
        if tx_config == u32::MAX {
            return Err(R8169Error::Dead);
        }
        let chip = rtl_nic::identify(tx_config).ok_or(R8169Error::Unknown(tx_config))?;
        let tag = chip.family.driver_name();
        kprintln!(
            "  {tag:<12}: {} at {} {:04x}:{:04x} (TxConfig {tx_config:#010x}, xid {:#05x}, mac version {}, up to {}M)",
            chip.name,
            device.address,
            device.vendor,
            device.device,
            chip.xid,
            chip.version.0,
            chip.family.max_mbps()
        );
        if !chip.driven() {
            return Err(R8169Error::Unsupported(chip.name));
        }
        if chip.regs_8125() && window < WINDOW_8125 {
            kprintln!("  {tag:<12}: register BAR is {window:#x} bytes, less than the {WINDOW_8125:#x} the chip uses");
            return Err(R8169Error::BadBar);
        }

        // Interrupts closed and cleared until `enable_interrupts` (or for
        // good, when the card stays polled).
        if chip.regs_8125() {
            regs.w32(INTR_MASK_8125, 0);
            regs.w32(INTR_STATUS_8125, u32::MAX);
        } else {
            regs.w16(INTR_MASK_LEGACY, 0);
            regs.w16(INTR_STATUS_LEGACY, u16::MAX);
        }
        let _ = regs.r8(CHIP_CMD);

        // ASPM и CLKREQ на шине выключаются: на картах Realtek с ними ловят
        // зависания (Linux тоже выключает L1). Регистр Link Control — младшие
        // 16 бит двойного слова; старшие (Link Status) пишутся нулями — там
        // биты «записать 1, чтобы снять».
        if chip.pcie() {
            // SAFETY: конфигурационное пространство этой карты.
            unsafe { pcie_aspm_off(&device) };
        }

        if chip.regs_8125() {
            hw_init_8125(regs, &chip)?;
            phy_power_up_8125(regs, tag);
        } else {
            hw_init_legacy(regs, &chip)?;
            pll_power_up(regs, &chip);
        }
        let mac = read_mac(regs, &chip, window);

        let rx_ring = dma::alloc(RX_RING * DESC_SIZE).map_err(R8169Error::NoMemory)?;
        let tx_ring = dma::alloc(RING * DESC_SIZE).map_err(R8169Error::NoMemory)?;
        let (rx_pool, rx_count) = match dma::alloc(RX_RING * RX_BUFFER) {
            Ok(pool) => (pool, RX_RING),
            Err(_) => (dma::alloc(RX_RING_SMALL * RX_BUFFER).map_err(R8169Error::NoMemory)?, RX_RING_SMALL),
        };
        let tx_pool = dma::alloc(RING * BUFFER).map_err(R8169Error::NoMemory)?;
        rx_ring.zero();
        tx_ring.zero();

        let mut card = Self {
            regs,
            chip,
            rx_ring,
            tx_ring,
            rx_pool,
            tx_pool,
            rx_next: 0,
            tx_next: 0,
            rx_count,
            overflow_told: 0,
            interrupts: false,
            link_told: 0,
            link_checked_ns: 0,
            mac,
            stats: Stats::default(),
            vendor_id: device.vendor,
            device_id: device.device,
            address: device.address,
        };
        card.fill_rx();
        if chip.regs_8125() {
            // SAFETY: конфигурационное пространство этой карты.
            unsafe { card.hw_start_8125(&device) };
        } else {
            // SAFETY: конфигурационное пространство этой карты.
            unsafe { card.hw_start_legacy(&device) };
        }
        card.phy_start();
        let status = card.phy_status();
        card.link_told = status;
        kprintln!(
            "  {tag:<12}: started, address {}, PHY status {status:#06x} ({}), {} receive descriptors, Wake-on-LAN off, EEE off",
            super::eth::Display(mac),
            describe_phy(status).join(", "),
            card.rx_count
        );
        // SAFETY: the window is mapped, the card is running.
        card.interrupts = unsafe { card.enable_interrupts(&device) };
        Ok(card)
    }

    #[must_use]
    pub const fn device_id(&self) -> u16 {
        self.device_id
    }

    #[must_use]
    pub const fn vendor_id(&self) -> u16 {
        self.vendor_id
    }

    #[must_use]
    pub const fn address(&self) -> pci::Address {
        self.address
    }

    /// Driver name: `rtl8125`, `rtl8168`, `rtl8101`, `rtl8126`, `rtl8169`.
    #[must_use]
    pub const fn driver_name(&self) -> &'static str {
        self.chip.family.driver_name()
    }

    /// `PHYstatus`: 16 bits on the 8125/8126 (2.5G/5G bits), one byte before.
    fn phy_status(&self) -> u16 {
        if self.chip.regs_8125() { self.regs.r16(PHY_STATUS) } else { u16::from(self.regs.r8(PHY_STATUS)) }
    }

    /// Есть ли связь на проводе.
    #[must_use]
    pub fn link_up(&self) -> bool {
        self.phy_status() & PHY_LINK != 0
    }

    fn desc(ring: &DmaBuffer, index: usize) -> *mut u32 {
        // SAFETY: кольцо выделено на `RING * DESC_SIZE` байт, индекс меньше `RING`.
        unsafe { ring.as_ptr::<u8>().add(index * DESC_SIZE).cast::<u32>() }
    }

    /// Отдать дескриптор приёма карте.
    fn give_rx(&self, index: usize) {
        let desc = Self::desc(&self.rx_ring, index);
        let phys = self.rx_pool.phys().as_u64() + (index * RX_BUFFER) as u64;
        // SAFETY: дескриптор внутри кольца; признак владения пишется последним.
        unsafe {
            desc.add(2).cast::<u64>().write_volatile(phys);
            desc.add(1).write_volatile(0);
            core::sync::atomic::fence(Ordering::SeqCst);
            desc.write_volatile(ring::rx_give(index, self.rx_count, RX_BUFFER));
        }
    }

    /// Ask for MSI (or MSI-X when the card has no MSI) instead of polling
    /// (25.11). `false` — neither, or no target for it: the card stays
    /// polled, as before.
    ///
    /// # Safety
    ///
    /// The register window is mapped, the card is running.
    unsafe fn enable_interrupts(&self, device: &Device) -> bool {
        let tag = self.driver_name();
        let msi = device.msi();
        let msix = if msi.is_none() { device.msix() } else { None };
        if msi.is_none() && msix.is_none() {
            kprintln!("  {tag:<12}: no MSI or MSI-X capability; frames will be polled for");
            return false;
        }
        // MSI-X table first (it may live in another BAR): no handler is
        // installed for a table that cannot be mapped.
        let table = match &msix {
            Some(x) => {
                let span = x.table_offset as usize + pci::MSIX_ENTRY_SIZE * usize::from(x.vectors);
                let Some(phys) = device.memory_bar(x.bir) else {
                    kprintln!("  {tag:<12}: MSI-X table BAR {} is not memory; frames will be polled for", x.bir);
                    return false;
                };
                // Mapping the register BAR again is harmless: the direct map
                // is one-to-one, the address is the same.
                // SAFETY: device memory of this card.
                match unsafe { map_window(phys, span.next_multiple_of(4096)) } {
                    Ok(r) => r.0 + x.table_offset as usize,
                    Err(_) => {
                        kprintln!("  {tag:<12}: cannot map the MSI-X table (BAR {}); frames will be polled for", x.bir);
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
        // The window first: a message may come at once.
        WIDE.store(self.chip.regs_8125(), Ordering::Relaxed);
        CARD.store(self.regs.0, Ordering::Relaxed);
        let mask = self.chip.interrupt_mask();
        if self.chip.regs_8125() {
            self.regs.w32(INTR_STATUS_8125, u32::MAX);
        } else {
            self.regs.w16(INTR_STATUS_LEGACY, u16::MAX);
        }
        let kind = if let Some(msi) = &msi {
            // SAFETY: contract of the function; the handler is installed above.
            unsafe { device.set_msi_vector(msi, address, data) };
            "MSI"
        } else if let Some(x) = &msix {
            // SAFETY: the table is mapped, vector 0 exists, handler installed.
            unsafe { device.set_msix_vector(x, table, 0, address, data) };
            "MSI-X"
        } else {
            unreachable!()
        };
        if self.chip.regs_8125() {
            self.regs.w32(INTR_MASK_8125, mask);
        } else {
            self.regs.w16(INTR_MASK_LEGACY, mask as u16);
        }
        kprintln!("  {tag:<12}: {kind} -> {address:#018x} data {data:#x}, frames arrive by interrupt");
        true
    }

    fn fill_rx(&self) {
        for index in 0..self.rx_count {
            self.give_rx(index);
        }
        core::sync::atomic::fence(Ordering::SeqCst);
    }

    /// PHY: per-revision fix-ups, ALDPS off, EEE off (both sides), speeds
    /// advertised, auto-negotiation restarted (`rtl-nic::phy`).
    fn phy_start(&self) {
        let r = self.regs;
        let chip = &self.chip;
        // EEE on the MAC side.
        if chip.regs_8125() {
            r.mac_modify(0xe040, 0x0003, 0);
        } else if chip.version.0 >= 34 {
            r.eri_modify(0x1b0, 0x0003, 0);
        }
        let mut phy = Phy::new(r, chip);
        phy.run(rtl_nic::phy::start_sequence(chip));
        if chip.regs_8125() {
            // 0x9200 resets the PHY too: wait for it, as the first driver did.
            let _ = r.wait(500_000, |r| r.phy_read(0xa400) & 0x8000 == 0);
        }
    }

    /// Wake-on-LAN off: the card does not wake the machine after FossAi
    /// turned it off. Registers open (`Cfg9346`) by the caller.
    fn wol_off(&self) {
        let r = self.regs;
        let wol = self.chip.wol_off();
        r.w8(CONFIG3, r.r8(CONFIG3) & !wol.config3_clear);
        r.w8(CONFIG5, r.r8(CONFIG5) & !wol.config5_clear);
        if wol.eri_dc_bit16 {
            r.eri_modify(0xdc, 1 << 16, 0);
        }
        if wol.ocp_c0b6_bit0 {
            r.mac_modify(0xc0b6, 0x0001, 0);
        }
    }

    /// Descriptors, MAC filter and the receiver/transmitter on — the tail
    /// both start-ups share. Registers open on entry, closed on return.
    fn hw_start_tail(&self, rx_config: u32, tx_config: u32) {
        let r = self.regs;
        r.w16(RX_MAX_SIZE, RX_MAX);

        let tx = self.tx_ring.phys().as_u64();
        let rx = self.rx_ring.phys().as_u64();
        r.w32(TX_DESC_HI, (tx >> 32) as u32);
        r.w32(TX_DESC_LO, tx as u32);
        r.w32(RX_DESC_HI, (rx >> 32) as u32);
        r.w32(RX_DESC_LO, rx as u32);

        // Адрес — в фильтр (пишется только при открытых регистрах настройки).
        r.w32(MAC4, u32::from(self.mac[4]) | (u32::from(self.mac[5]) << 8));
        let _ = r.r8(CHIP_CMD);
        r.w32(MAC0, u32::from_le_bytes([self.mac[0], self.mac[1], self.mac[2], self.mac[3]]));
        let _ = r.r8(CHIP_CMD);
        self.wol_off();
        r.w8(CFG9346, 0);
        let _ = r.r8(CHIP_CMD);

        r.w8(CHIP_CMD, CMD_TX_ENABLE | CMD_RX_ENABLE);
        r.w32(RX_CONFIG, rx_config | RX_ACCEPT);
        r.w32(TX_CONFIG, tx_config);
        r.w32(MAR0, u32::MAX);
        r.w32(MAR4, u32::MAX);
        let _ = r.r8(CHIP_CMD);
    }

    /// Запуск 8125/8126: `rtl_hw_start_8125` + общая часть, по Linux и rge
    /// (the first driver's sequence; 8126 differences from Linux marked).
    ///
    /// # Safety
    ///
    /// `device` — эта карта.
    unsafe fn hw_start_8125(&self, device: &Device) {
        let r = self.regs;
        let later_than_a = !self.chip.is_8125a();
        let is_8126 = self.chip.family == Family::Rtl8126;
        r.w8(CFG9346, 0xc0);
        // ASPM и CLKREQ внутри чипа.
        r.w8(CONFIG2, r.r8(CONFIG2) & !0x80);
        r.w8(CONFIG5, r.r8(CONFIG5) & !0x01);
        r.mac_modify(0xe092, 0x00ff, 0);
        // Без разгрузки контрольных сумм и VLAN.
        r.w16(CPLUS_CMD, r.r16(CPLUS_CMD) & !0x0060);
        r.w16(0x6048, 1500 + 14 + 32);
        r.w8(INT_CFG0, 0);
        let mitigation_end = if later_than_a { 0x0a80 } else { 0x0b00 };
        for at in (0x0a00..mitigation_end).step_by(4) {
            r.w32(at, 0);
        }
        if later_than_a {
            r.w16(INT_CFG1, 0);
        }
        // Задержка входа в ASPM (CSI 0x70F) — как у обоих драйверов.
        // SAFETY: контракт функции.
        unsafe { device.write_config8(0x70f, 0x27) };

        // `rtl_hw_start_8125_common`.
        r.w8(CONFIG3, r.r8(CONFIG3) & !0x02);
        r.w16(0x382, 0x221b);
        r.w32(0x4500, 0);
        r.w16(0x4800, 0);
        r.mac_modify(0xd40a, 0x0010, 0);
        r.w8(CONFIG1, r.r8(CONFIG1) & !0x10);
        r.mac_write(0xc140, 0xffff);
        r.mac_write(0xc142, 0xffff);
        r.mac_modify(0xd3e2, 0x0fff, 0x03a9);
        r.mac_modify(0xd3e4, 0x00ff, 0);
        r.mac_modify(0xe860, 0, 0x0080);
        // Старый (16-байтный) вид дескрипторов передачи.
        r.mac_modify(0xeb58, 0x0001, 0);
        if is_8126 {
            // Linux: RTL_GIGA_MAC_VER_70.
            r.w8(0xd8, r.r8(0xd8) & !0x02);
            r.mac_modify(0xe614, 0x0700, 0x0400);
            r.mac_modify(0xe63e, 0x0c30, 0x0020);
        } else if later_than_a {
            r.mac_modify(0xe614, 0x0700, 0x0200);
            r.mac_modify(0xe63e, 0x0c30, 0);
        } else {
            r.mac_modify(0xe614, 0x0700, 0x0300);
            r.mac_modify(0xe63e, 0x0c30, 0x0020);
        }
        r.mac_modify(0xc0b4, 0, 0x000c);
        r.mac_modify(0xeb6a, 0x00ff, 0x0033);
        r.mac_modify(0xeb50, 0x03e0, 0x0040);
        r.mac_modify(0xe056, 0x00f0, 0);
        r.mac_modify(0xe040, 0x1000, 0);
        r.mac_modify(0xea1c, 0x0003, 0x0001);
        if is_8126 {
            r.mac_modify(0xea1c, 0x0300, 0);
        } else {
            r.mac_modify(0xea1c, 0x0004, 0);
        }
        r.mac_modify(0xe0c0, 0x4f0f, 0x4403);
        r.mac_modify(0xe052, 0x0080, 0x0068);
        r.mac_modify(0xd430, 0x0fff, 0x047f);
        r.mac_modify(0xeb54, 0, 0x0001);
        delay_us(2);
        r.mac_modify(0xeb54, 0x0001, 0);
        r.w16(0x1880, r.r16(0x1880) & !0x0030);
        r.mac_write(0xe098, 0xc302);
        let _ = r.wait(10_000, |r| r.mac_read(0xe00e) & 0x2000 == 0);
        // Ворота RXDV открываются: без этого карта не принимает ни кадра.
        r.w32(MISC, r.r32(MISC) & !MISC_RXDV_GATE);

        // Выход из L1 по событиям.
        r.mac_modify(0xc0ac, 0, 0x1f80);
        self.hw_start_tail(self.chip.rx_config(), TX_CONFIG_8125);
    }

    /// Start of the 8169/8101/8168 chips: Linux `rtl_hw_start` with
    /// `rtl_hw_start_8168`/`_8101`/`_8169` reduced to what is not an EPHY
    /// table.
    ///
    /// # Safety
    ///
    /// `device` — эта карта.
    unsafe fn hw_start_legacy(&self, device: &Device) {
        let r = self.regs;
        let chip = &self.chip;
        r.w8(CFG9346, 0xc0);
        if chip.chip_aspm_bits() {
            r.w8(CONFIG2, r.r8(CONFIG2) & !0x80);
            r.w8(CONFIG5, r.r8(CONFIG5) & !0x01);
        }
        // No receive checksum and no VLAN stripping; PCI multiple
        // read/write on the PCI 8169s.
        let mut cplus = r.r16(CPLUS_CMD) & !0x0060;
        if chip.version.0 <= 6 {
            cplus |= 0x0008;
        }
        r.w16(CPLUS_CMD, cplus);
        r.w8(MAX_TX_PACKET, chip.max_tx_packet());
        if let Some((rx_stat, rx_dyn, tx_stat, tx_dyn)) = chip.fifo_sizes() {
            r.eri_write(0xc8, 0xf, (u32::from(rx_stat) << 16) | u32::from(rx_dyn));
            r.eri_write(0xe8, 0xf, (u32::from(tx_stat) << 16) | u32::from(tx_dyn));
        }
        if chip.version.0 >= 40 {
            // `rtl_hw_start_8168g`/`_8168h_1`/`_8168ep`: pause thresholds,
            // ASPM entry latency, packet filter reset, the RXDV gate open.
            r.eri_write(0xcc, 0x1, 0x38);
            r.eri_write(0xd0, 0x1, 0x48);
            // SAFETY: контракт функции.
            unsafe { device.write_config8(0x70f, 0x27) };
            r.eri_modify(0xdc, 0x01, 0);
            r.eri_modify(0xdc, 0, 0x01);
            r.w32(MISC, r.r32(MISC) & !MISC_RXDV_GATE);
            r.eri_write(0xc0, 0x3, 0);
            r.eri_write(0xb8, 0x3, 0);
            r.eri_modify(0x1b0, 1 << 12, 0);
            // Exit L1 on events (`rtl_enable_exit_l1`).
            r.mac_modify(0xc0ac, 0, 0x1f80);
        }
        r.w16(INTR_MITIGATE, 0);
        self.hw_start_tail(chip.rx_config(), chip.tx_config());
    }
}

/// Предсброс и сброс 8125/8126 (`rtl_hw_init_8125` + `rtl_hw_reset`).
fn hw_init_8125(r: Regs, chip: &Chip) -> Result<(), R8169Error> {
    let later_than_a = !chip.is_8125a();
    // Ворота RXDV закрыть и дождаться пустых очередей.
    r.w32(MISC, r.r32(MISC) | MISC_RXDV_GATE);
    delay_us(2000);
    if later_than_a {
        r.w8(CHIP_CMD, r.r8(CHIP_CMD) | CMD_STOP_REQ);
    }
    let _ = r.wait(5000, |r| r.r8(MCU) & MCU_FIFOS_EMPTY == MCU_FIFOS_EMPTY);
    if later_than_a {
        let _ = r.wait(5000, |r| r.r16(INTR_MITIGATE) & 0x0103 == 0x0103);
    }
    r.w8(CHIP_CMD, r.r8(CHIP_CMD) & !(CMD_TX_ENABLE | CMD_RX_ENABLE));
    delay_us(1000);

    // Выход из OOB: прошивка платы (или Windows) могла оставить карту
    // во «внешнем управлении» (Wake-on-LAN, DASH).
    r.mac_write(0xc0bc, 0x00ff);
    r.w8(MCU, r.r8(MCU) & !MCU_NOW_IS_OOB);
    r.mac_modify(0xe8de, 0x4000, 0);
    let _ = r.wait(4000, |r| r.r8(MCU) & MCU_LINK_LIST_READY != 0);
    r.mac_write(0xc0aa, 0x07d0);
    r.mac_write(0xc0a6, 0x0150);
    r.mac_write(0xc01e, 0x5555);
    let _ = r.wait(4000, |r| r.r8(MCU) & MCU_LINK_LIST_READY != 0);
    if r.mac_read(0xd42c) & 0x0100 != 0 {
        let _ = r.wait(100_000, |r| r.phy_read(0xa420) & 7 == 2);
        r.mac_modify(0xd42c, 0x0100, 0);
        r.phy_modify(0xa468, 0x000a, 0);
        if later_than_a {
            r.phy_modify(0xa466, 0x0001, 0);
        }
    }
    r.mac_modify(0xd40a, 0x0010, 0);

    r.w8(CHIP_CMD, CMD_RESET);
    if !r.wait(100_000, |r| r.r8(CHIP_CMD) & CMD_RESET == 0) {
        return Err(R8169Error::ResetTimeout);
    }
    Ok(())
}

/// Stop and reset of the older chips (`rtl_hw_init_8168g` for 8168G/H,
/// `rtl_hw_reset`).
fn hw_init_legacy(r: Regs, chip: &Chip) -> Result<(), R8169Error> {
    if chip.rxdv_gate() {
        r.w32(MISC, r.r32(MISC) | MISC_RXDV_GATE);
        delay_us(2000);
        let _ = r.wait(4200, |r| r.r32(TX_CONFIG) & TXCFG_EMPTY != 0);
        let _ = r.wait(4200, |r| r.r8(MCU) & MCU_FIFOS_EMPTY == MCU_FIFOS_EMPTY);
    }
    r.w8(CHIP_CMD, r.r8(CHIP_CMD) & !(CMD_TX_ENABLE | CMD_RX_ENABLE));
    delay_us(1000);
    if matches!(chip.version.0, 40..=48) {
        // Out of OOB (board firmware or Windows left the card to itself).
        r.w8(MCU, r.r8(MCU) & !MCU_NOW_IS_OOB);
        r.mac_modify(0xe8de, 0x4000, 0);
        let _ = r.wait(4200, |r| r.r8(MCU) & MCU_LINK_LIST_READY != 0);
        r.mac_modify(0xe8de, 0, 0x8000);
        let _ = r.wait(4200, |r| r.r8(MCU) & MCU_LINK_LIST_READY != 0);
    }
    r.w8(CHIP_CMD, CMD_RESET);
    if !r.wait(100_000, |r| r.r8(CHIP_CMD) & CMD_RESET == 0) {
        return Err(R8169Error::ResetTimeout);
    }
    Ok(())
}

/// PLL on (`rtl_pll_power_up`) — after Windows or a warm reboot it may sleep.
fn pll_power_up(r: Regs, chip: &Chip) {
    let bits = chip.pll_power_bits();
    if bits != 0 {
        r.w8(PMCH, r.r8(PMCH) | bits);
        delay_us(1000);
    }
}

/// Разбудить PHY 8125/8126: после Windows или горячей перезагрузки он мог спать.
fn phy_power_up_8125(r: Regs, tag: &str) {
    r.w8(PMCH, r.r8(PMCH) | 0xc0);
    r.phy_write(0xa400, 0x1000);
    if !r.wait(150_000, |r| r.phy_read(0xa420) & 7 == 3) {
        kprintln!("  {tag:<12}: PHY did not report 'LAN on' (state {})", r.phy_read(0xa420) & 7);
    }
}

/// Адрес карты (Linux `rtl_init_mac_address`): заводская копия — ERI
/// `0xe0`/`0xe4` у 8168E-VL и новее, `0x19E0` у 8125; иначе текущий фильтр.
fn read_mac(r: Regs, chip: &Chip, window: usize) -> [u8; 6] {
    let pick = |at: usize| {
        let lo = r.r32(at).to_le_bytes();
        let hi = r.r16(at + 4).to_le_bytes();
        [lo[0], lo[1], lo[2], lo[3], hi[0], hi[1]]
    };
    let factory = if chip.regs_8125() && window > MAC_BACKUP + 6 {
        Some(pick(MAC_BACKUP))
    } else if chip.evl_up() && chip.version.0 != 34 {
        let lo = r.eri_read(0xe0).to_le_bytes();
        let hi = r.eri_read(0xe4).to_le_bytes();
        Some([lo[0], lo[1], lo[2], lo[3], hi[0], hi[1]])
    } else {
        None
    };
    if let Some(mac) = factory.filter(rtl_nic::chip::valid_mac) {
        return mac;
    }
    let live = pick(MAC0);
    if rtl_nic::chip::valid_mac(&live) {
        return live;
    }
    // Адреса нет нигде — местный, из счётчика времени.
    let seed = crate::time::uptime_ns().to_le_bytes();
    let mac = [0x02, 0x80, seed[0], seed[1], seed[2], seed[3]];
    kprintln!("  {:<12}: no factory address, using a local one", chip.family.driver_name());
    mac
}

/// Выключить ASPM L0s/L1 и CLKREQ в Link Control карты.
///
/// # Safety
///
/// `device` — эта карта.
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
    // SAFETY: контракт функции; Link Status (старшая половина) пишется нулями.
    unsafe { device.write_config32(at, value & 0xffff & !0x0103) };
}

/// Отобразить окно регистров.
///
/// # Safety
///
/// Ядро на своих таблицах страниц.
unsafe fn map_window(phys: PhysAddr, size: usize) -> Result<Regs, R8169Error> {
    let virt: VirtAddr = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: контракт функции; регистры устройства, семантика `DEVICE`.
    unsafe { crate::arch::map_active(virt, phys, size, flags) }.map_err(|_| R8169Error::MapFailed)?;
    Ok(Regs(virt.as_usize()))
}

impl Card for R8169 {
    fn name(&self) -> &'static str {
        self.chip.family.driver_name()
    }

    fn link(&self) -> Option<(bool, u32)> {
        let state = rtl_nic::link_state(self.phy_status());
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
        let desc = Self::desc(&self.tx_ring, index);
        // SAFETY: дескриптор внутри кольца.
        if unsafe { desc.read_volatile() } & ring::OWN != 0 {
            self.stats.tx_dropped += 1;
            return Err(CardError::Busy);
        }
        // Короткие кадры дополняются нулями до 60 байт.
        let length = ring::tx_padded(frame.len());
        // SAFETY: буфер выделен на `RING * BUFFER`, длина проверена.
        unsafe {
            let buffer = self.tx_pool.as_ptr::<u8>().add(index * BUFFER);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
            core::ptr::write_bytes(buffer.add(frame.len()), 0, length - frame.len());
        }
        let phys = self.tx_pool.phys().as_u64() + (index * BUFFER) as u64;
        // SAFETY: дескриптор внутри кольца; признак владения — последним.
        unsafe {
            desc.add(2).cast::<u64>().write_volatile(phys);
            desc.add(1).write_volatile(0);
            core::sync::atomic::fence(Ordering::SeqCst);
            desc.write_volatile(ring::tx_give(index, RING, length));
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        if self.chip.regs_8125() {
            self.regs.w16(TX_POLL_8125, 1);
        } else {
            self.regs.w8(TX_POLL_LEGACY, TX_POLL_NPQ);
        }
        self.tx_next = (index + 1) % RING;
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let index = self.rx_next;
        let desc = Self::desc(&self.rx_ring, index);
        // SAFETY: дескриптор внутри кольца.
        let status = unsafe { desc.read_volatile() };
        let rx = ring::rx_status(status, FRAME_MAX);
        if rx == Rx::Empty {
            self.idle_housekeeping();
            return None;
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        let taken = match rx {
            Rx::Frame(length) => {
                // SAFETY: буфер выделен, длина проверена.
                unsafe {
                    let buffer = self.rx_pool.as_ptr::<u8>().add(index * RX_BUFFER);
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
        self.rx_next = (index + 1) % self.rx_count;
        taken
    }

    fn stats(&self) -> Stats {
        self.stats
    }
}

impl R8169 {
    /// The ring is empty: acknowledge the card's events when polled, tell
    /// overflows and link changes to the log.
    fn idle_housekeeping(&mut self) {
        // Кольцо пусто — заодно подтвердить события карты. Прерывания
        // замаскированы (опрос), но биты состояния копятся, и после
        // «нет свободных дескрипторов» (RDU, бит 4) или переполнения
        // FIFO (бит 6) неподтверждённая карта может больше не принимать
        // (17.11, ПК Романа: адрес по DHCP получен, дальше ни пинга, ни
        // страниц — пока шла установка Proton, задача приёма отставала).
        // With MSI the handler acknowledges; polled — here.
        if !self.interrupts {
            if self.chip.regs_8125() {
                let events = self.regs.r32(INTR_STATUS_8125);
                if events != 0 && events != u32::MAX {
                    self.regs.w32(INTR_STATUS_8125, events);
                    note_causes(events);
                }
            } else {
                let events = self.regs.r16(INTR_STATUS_LEGACY);
                if events != 0 && events != u16::MAX {
                    self.regs.w16(INTR_STATUS_LEGACY, events);
                    note_causes(u32::from(events));
                }
            }
        }
        let tag = self.driver_name();
        // Overflows to the log: the first, then at 10, 100, 1000…
        let seen = OVERFLOWS.load(Ordering::Relaxed);
        if seen > self.overflow_told && (self.overflow_told == 0 || seen >= self.overflow_told.saturating_mul(10)) {
            self.overflow_told = seen;
            kprintln!(
                "  {tag:<12}: receive ring overflowed {seen} time(s) ({} descriptors, {}, {} interrupts)",
                self.rx_count,
                if self.interrupts { "MSI" } else { "polled" },
                INTERRUPTS.load(Ordering::Relaxed)
            );
        }
        // Link: on a link-change interrupt at once, otherwise twice a second.
        let now = crate::time::uptime_ns();
        let event = LINK_EVENTS.swap(0, Ordering::Relaxed) != 0;
        if event || now.saturating_sub(self.link_checked_ns) >= 500_000_000 {
            self.link_checked_ns = now;
            let status = self.phy_status();
            let relevant = 0x1c1f | 0x0400;
            if status & relevant != self.link_told & relevant {
                self.link_told = status;
                kprintln!("  {tag:<12}: link {} (PHY status {status:#06x})", describe_phy(status).join(", "));
            }
        }
    }
}

/// Поднимает ли драйвер такую карту — для переписи устройств.
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    rtl_nic::chip::supports(vendor, device)
}

/// Driver name for a card of the family that is not running (device list).
#[must_use]
pub fn driver_for(vendor: u16, device: u16) -> Option<&'static str> {
    rtl_nic::chip::family_by_pci(vendor, device).map(Family::driver_name)
}

/// What Windows calls the card of a driver name, for «Сетевые подключения».
#[must_use]
pub fn product(driver: &str) -> Option<&'static str> {
    [Family::Rtl8169, Family::Rtl8101, Family::Rtl8168, Family::Rtl8125, Family::Rtl8126]
        .into_iter()
        .find(|f| f.driver_name() == driver)
        .map(Family::product)
}

/// Описание скорости и дуплекса по `PHYstatus` — для журнала.
#[must_use]
pub fn describe_phy(status: u16) -> Vec<&'static str> {
    let mut out = Vec::new();
    let state = rtl_nic::link_state(status);
    if !state.up {
        out.push("no link");
        return out;
    }
    out.push(match state.mbps {
        10_000 => "10G",
        5000 => "5000M",
        2500 => "2500M",
        1000 => "1000M",
        100 => "100M",
        _ => "10M",
    });
    out.push(if state.full_duplex { "full duplex" } else { "half duplex" });
    out
}
