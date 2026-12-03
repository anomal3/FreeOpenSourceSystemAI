//! Broadcom NetXtreme / NetLink PCI Express gigabit Ethernet — the cards of
//! Linux `tg3` (03.12.2026): BCM5705/5750-5787, 5761, 5764, 5784, 5785,
//! 57780/57788, 5717/5718/5719/5720, 57765/57766 and their kin, 5762/5725/
//! 5727. The on-board port of most Dell OptiPlex/Latitude, HP Compaq/
//! ProBook/EliteBook and Lenovo ThinkCentre/ThinkPad of 2005-2015 and of
//! Dell PowerEdge / HP ProLiant servers to this day.
//!
//! Like `intel_gbe`, everything that is a number lives in the host-tested
//! crate `bcm-nic` (ID table, ASIC revisions and the register values that
//! follow from them, descriptors, status block, PHY words and fix-ups, APE
//! locks); here are the register accesses and their order. QEMU has no
//! Broadcom card: the driver is proven by the crate's tests and on hardware.
//!
//! # Order, after Linux `tg3_init_one` → `tg3_open`
//!
//! 1. Invariants: `MISC_HOST_CTRL` (interrupt masked, word swap, indirect
//!    access, PCI state writable), the ASIC revision (from the product ID
//!    register on 5784 and later), memory arbiter on, PCI function, the
//!    bootcode's configuration in NIC SRAM (PHY type, ASF, EEPROM write
//!    protect = on-board), the APE window and its stale locks, GPIO power
//!    to Vmain on add-in cards, MDIO without auto-poll, `GRC_MODE` swaps,
//!    clocks, tagged status (not on the 5788).
//! 2. The address from the bootcode's SRAM mailbox, else the MAC registers.
//! 3. If firmware left the chip running (PXE), the DMA engines are stopped.
//! 4. `DMA_RW_CTRL`; the APE is told a driver starts.
//! 5. `tg3_reset_hw`: firmware paused (ASF without APE), reset signature,
//!    PHY reset with the DSP fix-ups, chip reset (GRC core clock reset under
//!    the NVRAM arbiter and the APE GRC lock, PCI state restored, wait for
//!    the bootcode's "done" signature), the chip-specific PCIe/CPMU fix-ups,
//!    rings, buffer manager, receive BD initiator, ring control blocks in
//!    NIC SRAM, address, DMA engines, host coalescing, MAC, PHY.
//! 6. Interrupts: MSI (one-shot on 5755+), else INTx, else polling.
//!
//! # Rings
//!
//! Standard receive ring (512 or 2048 entries, as the chip fixes it) with
//! 256 buffers of 2 KiB posted (64 when the DMA window is short); return
//! ring (512/1024/4096); send ring of 512 entries with 64 buffers in
//! flight at most. The jumbo ring is disabled, the mini ring does not exist
//! on these chips. The status block is updated by host coalescing; with
//! tagged status the interrupt is re-armed by writing the last seen tag.
//!
//! # What is not done
//!
//! The PCI-X chips (5700-5704, 5701/5703 need a firmware patch in their
//! CPU), the 5714/5715/5780 server class and the 5906 (named in the device
//! list, not driven); SerDes/fibre ports (refused with a message); the
//! 5785's external RGMII PHYs get no `tg3_mdio_config_5785`; NVRAM reads
//! (the bootcode's copies in SRAM and the MAC registers are used); jumbo
//! frames, checksum/TSO/VLAN offloads, RSS/MSI-X multi-queue; EEE (turned
//! off); Wake-on-LAN, suspend; PTP; the 57766 patch firmware of boards
//! without NVRAM; the OTP PHY trim of the 5784 B0+.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use alloc::vec::Vec;

use bcm_nic::chip::{self, Chip};
use bcm_nic::desc::{self, Returned};
use bcm_nic::regs::*;
use bcm_nic::{ape, ids, mac, phy};

use super::card::{Card, CardError, FRAME_MAX, Stats};
use crate::kprintln;
use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};

/// Receive buffers posted to the standard ring.
const RX_BUFFERS: usize = 256;
const RX_BUFFERS_SMALL: usize = 64;
/// Transmit buffers (frames in flight at most).
const TX_BUFFERS: usize = 64;
const BUFFER: usize = 2048;
const TAG: &str = "tg3";

/// Register window for the interrupt handler (zero — not set up).
static CARD: AtomicUsize = AtomicUsize::new(0);
/// The line may be shared (INTx): check `PCISTATE` first.
static INTX: AtomicBool = AtomicBool::new(false);
/// The chip masks itself after each MSI (5755+): no mailbox write.
static ONE_SHOT: AtomicBool = AtomicBool::new(false);
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
static ERRORS: AtomicU32 = AtomicU32::new(0);
/// Index + 1 of the running card's model in `bcm_nic::ids::MODELS`.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Interrupt from the card: on a shared line make sure it is ours, then
/// quiet the chip (`int_mbox = 1`) and wake the network task.
pub fn on_interrupt() {
    let base = CARD.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let r = Regs(base);
    let intx = INTX.load(Ordering::Relaxed);
    if intx && r.r32(TG3PCI_PCISTATE) & PCISTATE_INT_NOT_ACTIVE != 0 {
        return;
    }
    if intx || !ONE_SHOT.load(Ordering::Relaxed) {
        r.w32(MAILBOX_INTERRUPT_0, 1);
    }
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    super::on_interrupt();
}

#[derive(Debug)]
pub enum Tg3Error {
    NoCard,
    BadBar,
    MapFailed,
    /// The card answers all ones.
    Dead,
    Unsupported(Chip, chip::Unsupported),
    /// SerDes / fibre port.
    Fibre,
    BufferManager,
    NoMemory(DmaError),
}

impl core::fmt::Display for Tg3Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoCard => f.write_str("no Broadcom tg3 card on the bus"),
            Self::BadBar => f.write_str("BAR0 is not a memory window of 64 KiB"),
            Self::MapFailed => f.write_str("cannot map the register window"),
            Self::Dead => f.write_str("the card answers all ones"),
            Self::Unsupported(chip, why) => write!(f, "BCM{} is {}", chip.name(), why.reason()),
            Self::Fibre => f.write_str("the port is SerDes/fibre; only copper is driven"),
            Self::BufferManager => f.write_str("the buffer manager did not start"),
            Self::NoMemory(err) => write!(f, "cannot allocate the rings: {err}"),
        }
    }
}

/// A register window (BAR0 or the APE's BAR2).
#[derive(Clone, Copy)]
struct Regs(usize);

impl Regs {
    fn r32(self, at: usize) -> u32 {
        // SAFETY: the offset is inside the mapped window.
        unsafe { ((self.0 + at) as *const u32).read_volatile() }
    }
    fn w32(self, at: usize, v: u32) {
        // SAFETY: see `r32`.
        unsafe { ((self.0 + at) as *mut u32).write_volatile(v) }
    }
    /// Write and read back (`tw32_f`).
    fn w32f(self, at: usize, v: u32) {
        self.w32(at, v);
        let _ = self.r32(at);
    }
    /// `tw32_wait_f`: posted write, wait, read back, wait again.
    fn w32_wait(self, at: usize, v: u32, us: u64) {
        self.w32(at, v);
        delay_us(us);
        let _ = self.r32(at);
        delay_us(us);
    }
    fn modify(self, at: usize, clear: u32, set: u32) {
        let v = self.r32(at);
        self.w32(at, (v & !clear) | set);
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

    /// NIC SRAM through the memory window (`tg3_write_mem`).
    fn mem_write(self, at: u32, v: u32) {
        self.w32f(TG3PCI_MEM_WIN_BASE_ADDR, at);
        self.w32f(TG3PCI_MEM_WIN_DATA, v);
        self.w32f(TG3PCI_MEM_WIN_BASE_ADDR, 0);
    }

    fn mem_read(self, at: u32) -> u32 {
        self.w32f(TG3PCI_MEM_WIN_BASE_ADDR, at);
        let v = self.r32(TG3PCI_MEM_WIN_DATA);
        self.w32f(TG3PCI_MEM_WIN_BASE_ADDR, 0);
        v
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
// APE and PHY
// ---------------------------------------------------------------------------

/// The management processor's locks (nothing when the chip has no APE).
#[derive(Clone, Copy)]
struct Ape {
    regs: Option<Regs>,
    chip: Chip,
    function: u32,
}

impl Ape {
    /// `tg3_ape_lock`: request, wait up to 1 ms for the grant, else revoke.
    fn lock(self, lock: u32) -> bool {
        let Some(r) = self.regs else { return true };
        let Some(bit) = ape::lock_bit(self.chip, lock, self.function) else { return true };
        let (req, grant) = ape::lock_registers(self.chip);
        let off = 4 * lock as usize;
        r.w32(req + off, bit);
        if r.wait(1_000, |r| r.r32(grant + off) == bit) {
            true
        } else {
            r.w32(grant + off, bit);
            false
        }
    }

    fn unlock(self, lock: u32) {
        let Some(r) = self.regs else { return };
        let Some(bit) = ape::lock_bit(self.chip, lock, self.function) else { return };
        let (_, grant) = ape::lock_registers(self.chip);
        r.w32(grant + 4 * lock as usize, bit);
    }

    /// `tg3_ape_driver_state_change(RESET_KIND_INIT)`: the APE learns a
    /// driver runs the port (and stops answering for the host).
    fn driver_start(self, heartbeat: &mut u32) -> Option<[u8; 4]> {
        let r = self.regs?;
        r.w32(TG3_APE_HOST_HEARTBEAT_COUNT, *heartbeat);
        *heartbeat = heartbeat.wrapping_add(1);
        r.w32(TG3_APE_HOST_SEG_SIG, APE_HOST_SEG_SIG_MAGIC);
        r.w32(TG3_APE_HOST_SEG_LEN, APE_HOST_SEG_LEN_MAGIC);
        let count = r.r32(TG3_APE_HOST_INIT_COUNT);
        r.w32(TG3_APE_HOST_INIT_COUNT, count.wrapping_add(1));
        r.w32(TG3_APE_HOST_DRIVER_ID, ape::DRIVER_ID);
        r.w32(TG3_APE_HOST_BEHAVIOR, APE_HOST_BEHAV_NO_PHYLOCK);
        r.w32(TG3_APE_HOST_DRVR_STATE, TG3_APE_HOST_DRVR_STATE_START);
        // `tg3_ape_send_event`: only to a running APE firmware.
        if r.r32(TG3_APE_SEG_SIG) == APE_SEG_SIG_MAGIC && r.r32(TG3_APE_FW_STATUS) & APE_FW_STATUS_READY != 0 {
            let mut sent = false;
            for _ in 0..2000 {
                if !self.lock(ape::LOCK_MEM) {
                    break;
                }
                if r.r32(TG3_APE_EVENT_STATUS) & APE_EVENT_STATUS_EVENT_PENDING == 0 {
                    r.w32(TG3_APE_EVENT_STATUS, ape::START_EVENT | APE_EVENT_STATUS_EVENT_PENDING);
                    self.unlock(ape::LOCK_MEM);
                    r.w32(TG3_APE_EVENT, APE_EVENT_1);
                    sent = true;
                    break;
                }
                self.unlock(ape::LOCK_MEM);
                delay_us(10);
            }
            if !sent {
                kprintln!("  {TAG:<12}: the APE did not take the driver-start event");
            }
        }
        Some(ape::firmware_version(r.r32(TG3_APE_FW_VERSION)))
    }

    fn heartbeat(self, count: u32) {
        if let Some(r) = self.regs {
            r.w32(TG3_APE_HOST_HEARTBEAT_COUNT, count);
        }
    }
}

/// The PHY behind `MAC_MI_COM`.
#[derive(Clone, Copy)]
struct Phy {
    r: Regs,
    addr: u8,
    ape: Ape,
    lock: u32,
}

impl Phy {
    fn mi(self, word: u32) -> Option<u16> {
        // Linux goes on when the APE does not grant the lock; so do we.
        let locked = self.ape.lock(self.lock);
        self.r.w32f(MAC_MI_COM, word);
        let mut result = None;
        for _ in 0..5000 {
            delay_us(10);
            if self.r.r32(MAC_MI_COM) & phy::MI_COM_BUSY == 0 {
                delay_us(5);
                result = phy::mi_done(self.r.r32(MAC_MI_COM));
                break;
            }
        }
        if locked {
            self.ape.unlock(self.lock);
        }
        result
    }

    fn read(self, reg: u8) -> Option<u16> {
        self.mi(phy::mi_read(self.addr, reg))
    }

    fn write(self, reg: u8, v: u16) -> bool {
        self.mi(phy::mi_write(self.addr, reg, v)).is_some()
    }

    fn auxctl_read(self, shadow: u16) -> Option<u16> {
        if !self.write(phy::MII_TG3_AUX_CTRL, phy::auxctl_select(shadow)) {
            return None;
        }
        self.read(phy::MII_TG3_AUX_CTRL)
    }

    fn auxctl_write(self, shadow: u16, set: u16) -> bool {
        self.write(phy::MII_TG3_AUX_CTRL, phy::auxctl_write(shadow, set))
    }

    fn dsp_write(self, addr: u16, v: u16) -> bool {
        self.write(phy::MII_TG3_DSP_ADDRESS, addr) && self.write(phy::MII_TG3_DSP_RW_PORT, v)
    }

    fn dsp_read(self, addr: u16) -> Option<u16> {
        if !self.write(phy::MII_TG3_DSP_ADDRESS, addr) {
            return None;
        }
        self.read(phy::MII_TG3_DSP_RW_PORT)
    }

    fn smdsp(self, enable: bool) -> bool {
        match self.auxctl_read(phy::AUXCTL_SHDWSEL_AUXCTL) {
            Some(v) => self.write(phy::MII_TG3_AUX_CTRL, phy::smdsp(v, enable)),
            None => false,
        }
    }

    /// Run a fix-up sequence; a failed DSP toggle skips the rest, as Linux.
    fn run(self, ops: &[phy::Op]) {
        for op in ops {
            let ok = match *op {
                phy::Op::Write(reg, v) => self.write(reg, v),
                phy::Op::Dsp(addr, v) => self.dsp_write(addr, v),
                phy::Op::Smdsp(on) => self.smdsp(on),
            };
            if !ok {
                return;
            }
        }
    }

    /// `tg3_bmcr_reset`.
    fn bmcr_reset(self) -> bool {
        if !self.write(phy::MII_BMCR, phy::BMCR_RESET) {
            return false;
        }
        for _ in 0..5000 {
            match self.read(phy::MII_BMCR) {
                Some(v) if v & phy::BMCR_RESET == 0 => {
                    delay_us(40);
                    return true;
                }
                Some(_) => delay_us(10),
                None => return false,
            }
        }
        false
    }

    /// Link from `BMSR` (read twice: the bit latches low).
    fn link_up(self) -> bool {
        let _ = self.read(phy::MII_BMSR);
        self.read(phy::MII_BMSR).is_some_and(|v| v & phy::BMSR_LSTATUS != 0)
    }
}

// ---------------------------------------------------------------------------
// The card
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Link {
    up: bool,
    mbps: u32,
    full: bool,
    rx_pause: bool,
    tx_pause: bool,
}

const DOWN: Link = Link { up: false, mbps: 0, full: false, rx_pause: false, tx_pause: false };

pub struct Tg3 {
    regs: Regs,
    device: Device,
    chip: Chip,
    ape: Ape,
    phy: Phy,
    pcie: bool,
    asf: bool,
    is_nic: bool,
    is_5788: bool,
    tagged: bool,
    fast_only: bool,
    misc_host_ctrl: u32,
    grc_local_ctrl: u32,
    pci_clock_ctrl: u32,
    dma_rwctrl: u32,
    mac_mode: u32,
    rx_mode: u32,
    tx_mode: u32,
    coalesce_mode: u32,
    mac: [u8; 6],
    status: DmaBuffer,
    std_ring: DmaBuffer,
    ret_ring: DmaBuffer,
    tx_ring: DmaBuffer,
    rx_pool: DmaBuffer,
    tx_pool: DmaBuffer,
    rx_count: usize,
    std_size: usize,
    ret_size: usize,
    /// Buffer index of each standard ring slot.
    slot_buffer: Vec<u16>,
    std_prod: usize,
    ret_cons: usize,
    tx_prod: usize,
    interrupts: bool,
    rdma_workaround: bool,
    link: Link,
    link_checked_ns: u64,
    heartbeat: u32,
    heartbeat_ns: u64,
    errors_told: u32,
    stats: Stats,
}

// SAFETY: as the other drivers: only its own DMA buffers and register
// windows, used under the interface lock.
unsafe impl Send for Tg3 {}

impl Tg3 {
    /// Find a driven card and start it.
    ///
    /// # Safety
    ///
    /// The kernel runs on its own page tables, `root` is the live PCI bus.
    pub unsafe fn probe(root: &pci::Root) -> Result<Self, Tg3Error> {
        // SAFETY: contract of the function.
        let (device, model) = unsafe { find(root) }.ok_or(Tg3Error::NoCard)?;
        let bar = device.memory_bar(0).ok_or(Tg3Error::BadBar)?;
        if device.memory_bar_size(0).is_some_and(|size| (size as usize) < WINDOW) {
            return Err(Tg3Error::BadBar);
        }
        // SAFETY: the card does not know any ring address yet.
        unsafe { device.enable_bus_master() };
        // SAFETY: contract of the function.
        let r = unsafe { map_window(bar, WINDOW) }?;

        // No memory-write-and-invalidate (`PCI_COMMAND_INVALIDATE`).
        let command = device.config32(0x04) & 0xffff;
        // SAFETY: configuration space of this card; the status half written as zeros.
        unsafe { device.write_config32(0x04, command & !0x0010) };

        // MISC_HOST_CTRL: interrupt masked, word swap, indirect access, PCI
        // state writable; the revision bits kept.
        let mut misc_host_ctrl =
            MISC_HOST_CTRL_MASK_PCI_INT | MISC_HOST_CTRL_WORD_SWAP | MISC_HOST_CTRL_INDIR_ACCESS | MISC_HOST_CTRL_PCISTATE_RW;
        let misc = device.config32(TG3PCI_MISC_HOST_CTRL);
        if misc == u32::MAX {
            return Err(Tg3Error::Dead);
        }
        let chip = Chip::detect(misc, || device.config32(usize::from(chip::prodid_register(device.device))));
        misc_host_ctrl |= misc & MISC_HOST_CTRL_CHIPREV;
        // SAFETY: configuration space of this card.
        unsafe { device.write_config32(TG3PCI_MISC_HOST_CTRL, misc_host_ctrl) };
        kprintln!(
            "  {TAG:<12}: {} (BCM{}) at {} {:04x}:{:04x}, revision {:#x}",
            model.chip,
            chip.name(),
            device.address,
            device.vendor,
            device.device,
            chip.id
        );
        if let Err(why) = chip.support() {
            return Err(Tg3Error::Unsupported(chip, why));
        }
        let pcie = pcie_capability(&device).is_some() || chip.asic() == chip::ASIC_REV_5785;

        r.modify(MEMARB_MODE, 0, MEMARB_MODE_ENABLE);
        let function = if chip.is_5717_plus() {
            let mut status = r.mem_read(NIC_SRAM_CPMU_STATUS);
            if status & NIC_SRAM_CPMUSTAT_SIG_MSK != NIC_SRAM_CPMUSTAT_SIG {
                status = r.r32(TG3_CPMU_STATUS);
            }
            chip.function_from_cpmu(status)
        } else {
            u32::from(device.address.function) & 3
        };

        // What the bootcode left in SRAM (`tg3_get_eeprom_hw_cfg`).
        let (mut asf, mut eeprom_wp, mut is_nic, mut fibre, mut sram_phy) = (false, true, false, false, 0);
        if r.mem_read(NIC_SRAM_DATA_SIG) == NIC_SRAM_DATA_SIG_MAGIC {
            let cfg = r.mem_read(NIC_SRAM_DATA_CFG);
            fibre = cfg & NIC_SRAM_DATA_CFG_PHY_TYPE_MASK == NIC_SRAM_DATA_CFG_PHY_TYPE_FIBER;
            asf = cfg & NIC_SRAM_DATA_CFG_ASF_ENABLE != 0;
            if cfg & NIC_SRAM_DATA_CFG_EEPROM_WP == 0 {
                eeprom_wp = false;
                is_nic = true;
            }
            sram_phy = phy::packed_id_from_sram(r.mem_read(NIC_SRAM_DATA_PHY_ID));
        }
        if chip.is_5717_plus() {
            let serdes = if chip.id == chip::CHIPREV_ID_5717_A0 {
                r.r32(TG3_CPMU_PHY_STRAP) & TG3_CPMU_PHY_STRAP_IS_SERDES != 0
            } else {
                r.r32(SG_DIG_STATUS) & SG_DIG_IS_SERDES != 0
            };
            fibre |= serdes;
        }
        if fibre {
            return Err(Tg3Error::Fibre);
        }

        // The APE window (BAR2).
        let ape_regs = if chip::has_ape(device.device) {
            match device.memory_bar(2) {
                // SAFETY: device memory of this card.
                Some(phys) => Some(unsafe { map_window(phys, APE_WINDOW) }?),
                None => {
                    kprintln!("  {TAG:<12}: no APE window in BAR2; going on without its locks");
                    None
                }
            }
        } else {
            None
        };
        let ape = Ape { regs: ape_regs, chip, function };
        if let Some(a) = ape_regs {
            let state = device.config32(TG3PCI_PCISTATE);
            // SAFETY: configuration space of this card.
            unsafe { device.write_config32(TG3PCI_PCISTATE, state | PCISTATE_ALLOW_APE) };
            let (_, grant) = ape::lock_registers(chip);
            for (lock, bit) in ape::stale_locks(function) {
                a.w32(grant + 4 * lock as usize, bit);
            }
        }

        // GPIOs: an add-in card switches its power to Vmain.
        let grc_local_ctrl = chip.grc_local_ctrl(device.device, is_nic, eeprom_wp, r.r32(GRC_LOCAL_CTRL));
        if is_nic {
            if matches!(chip.asic(), chip::ASIC_REV_5717 | chip::ASIC_REV_5719 | chip::ASIC_REV_5720) {
                if ape.lock(ape::LOCK_GPIO) {
                    set_function_status(r, ape, chip, function);
                    r.w32_wait(GRC_LOCAL_CTRL, grc_local_ctrl, 100);
                    ape.unlock(ape::LOCK_GPIO);
                }
            } else {
                r.w32_wait(GRC_LOCAL_CTRL, grc_local_ctrl, 100);
            }
        }

        // MDIO by hand (no auto-poll); swaps; clocks.
        let mi_mode = chip.mi_mode();
        r.w32f(MAC_MI_MODE, mi_mode);
        delay_us(80);
        let grc_mode = r.r32(GRC_MODE) & chip.grc_mode_keep();
        r.w32(GRC_MODE, grc_mode | chip.grc_mode());
        let pci_clock_ctrl = switch_clocks(r, chip);
        r.w32(TG3PCI_MEM_WIN_BASE_ADDR, 0);
        r.w32(TG3PCI_REG_BASE_ADDR, 0);

        let board = r.r32(GRC_MISC_CFG) & GRC_MISC_CFG_BOARD_ID_MASK;
        let is_5788 = chip.asic() == chip::ASIC_REV_5705 && (board == GRC_MISC_CFG_BOARD_ID_5788 || board == GRC_MISC_CFG_BOARD_ID_5788M);
        let tagged = !is_5788;
        if tagged {
            misc_host_ctrl |= MISC_HOST_CTRL_TAGGED_STATUS;
            // SAFETY: configuration space of this card.
            unsafe { device.write_config32(TG3PCI_MISC_HOST_CTRL, misc_host_ctrl) };
        }

        let subsystem = device.config32(PCI_SUBSYSTEM);
        let fast_only = model.fast_only || ids::fast_by_subsystem(device.device, subsystem as u16, (subsystem >> 16) as u16);
        let phy = Phy { r, addr: phy::address(chip, function, false), ape, lock: ape::phy_lock(function) };
        // With ASF or the APE, Linux does not read the ID (the firmware may
        // own the PHY); the bootcode's copy names it.
        let phy_id = if asf || ape_regs.is_some() {
            sram_phy
        } else {
            match (phy.read(phy::MII_PHYSID1), phy.read(phy::MII_PHYSID2)) {
                (Some(a), Some(b)) if a != 0xffff => phy::packed_id(a, b),
                _ => sram_phy,
            }
        };

        let mac = mac::from_sram(r.mem_read(NIC_SRAM_MAC_ADDR_HIGH_MBOX), r.mem_read(NIC_SRAM_MAC_ADDR_LOW_MBOX))
            .or_else(|| mac::from_registers(r.r32(MAC_ADDR_0_HIGH), r.r32(MAC_ADDR_0_LOW)))
            .unwrap_or_else(|| {
                kprintln!("  {TAG:<12}: no factory address in SRAM or the MAC registers, using a local one");
                let seed = crate::time::uptime_ns().to_le_bytes();
                [0x02, 0x10, 0x18, seed[0], seed[1], seed[2]]
            });
        kprintln!(
            "  {TAG:<12}: PCI function {function}, {}{}, {}{}{}, PHY {phy_id:#010x} at {}",
            if pcie { "PCI Express" } else { "PCI" },
            if chip.cpmu() { ", CPMU" } else { "" },
            if is_nic { "add-in card" } else { "on board" },
            if asf { ", ASF firmware" } else { "" },
            if ape_regs.is_some() { ", APE" } else { "" },
            phy.addr
        );

        // Firmware (PXE, the APE) may have left the engines running.
        if r.r32(HOSTCC_MODE) & HOSTCC_MODE_ENABLE != 0 || r.r32(WDMAC_MODE) & WDMAC_MODE_ENABLE != 0 {
            kprintln!("  {TAG:<12}: the chip was running (boot firmware); stopping its DMA first");
            r.w32(MEMARB_MODE, MEMARB_MODE_ENABLE);
            abort_hw(r, chip);
        }

        // `tg3_test_dma` without the test (it only adjusts 5700/5701).
        let dma_rwctrl = chip.dma_rwctrl(pcie);
        if !chip.is_57765_plus() {
            r.w32(TG3PCI_DMA_RW_CTRL, dma_rwctrl);
        }

        // Memory.
        let std_size = chip.std_ring_size();
        let ret_size = chip.return_ring_size();
        let status = dma::alloc(desc::STATUS_SIZE).map_err(Tg3Error::NoMemory)?;
        let std_ring = dma::alloc(std_size * desc::RX_DESC).map_err(Tg3Error::NoMemory)?;
        let ret_ring = dma::alloc(ret_size * desc::RX_DESC).map_err(Tg3Error::NoMemory)?;
        let tx_ring = dma::alloc(desc::TX_RING * desc::TX_DESC).map_err(Tg3Error::NoMemory)?;
        let (rx_pool, rx_count) = match dma::alloc(RX_BUFFERS * BUFFER) {
            Ok(pool) => (pool, RX_BUFFERS),
            Err(_) => (dma::alloc(RX_BUFFERS_SMALL * BUFFER).map_err(Tg3Error::NoMemory)?, RX_BUFFERS_SMALL),
        };
        let tx_pool = dma::alloc(TX_BUFFERS * BUFFER).map_err(Tg3Error::NoMemory)?;

        let mut card = Self {
            regs: r,
            device,
            chip,
            ape,
            phy,
            pcie,
            asf,
            is_nic,
            is_5788,
            tagged,
            fast_only,
            misc_host_ctrl,
            grc_local_ctrl,
            pci_clock_ctrl,
            dma_rwctrl,
            mac_mode: if ape_regs.is_some() { MAC_MODE_APE_TX_EN | MAC_MODE_APE_RX_EN } else { 0 },
            rx_mode: 0,
            tx_mode: 0,
            coalesce_mode: chip.coalesce_mode(tagged),
            mac,
            status,
            std_ring,
            ret_ring,
            tx_ring,
            rx_pool,
            tx_pool,
            rx_count,
            std_size,
            ret_size,
            slot_buffer: alloc::vec![0; std_size],
            std_prod: 0,
            ret_cons: 0,
            tx_prod: 0,
            interrupts: false,
            rdma_workaround: false,
            link: DOWN,
            link_checked_ns: 0,
            heartbeat: 0,
            heartbeat_ns: 0,
            errors_told: 0,
            stats: Stats::default(),
        };
        if let Some(version) = card.ape.driver_start(&mut card.heartbeat) {
            kprintln!("  {TAG:<12}: APE firmware {}.{}.{}.{} told a driver starts", version[0], version[1], version[2], version[3]);
        }
        card.init_hw()?;
        RUNNING.store(ids::MODELS.iter().position(|m| core::ptr::eq(m, model)).map_or(0, |i| i + 1), Ordering::Relaxed);
        // SAFETY: the window is mapped, the card is running.
        card.interrupts = unsafe { card.enable_interrupts() };
        card.check_link(true);
        kprintln!(
            "  {TAG:<12}: started, address {}, link {}, {} receive buffers on a {}-entry ring, return ring {}{}",
            super::eth::Display(card.mac),
            describe(card.link),
            card.rx_count,
            card.std_size,
            card.ret_size,
            if card.tagged { ", tagged status" } else { "" }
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
        self.link.up
    }

    fn status_words(&self) -> [u32; 5] {
        // SAFETY: the status block holds 80 bytes; the chip writes it by DMA.
        let p = unsafe { self.status.as_ptr::<u32>() };
        // SAFETY: as above.
        core::array::from_fn(|i| unsafe { p.add(i).read_volatile() })
    }

    /// Write a standard ring descriptor posting buffer `buffer` at `slot`.
    fn post(&mut self, slot: usize, buffer: usize) {
        self.slot_buffer[slot] = buffer as u16;
        let words = desc::rx_std_desc(self.rx_pool.phys().as_u64() + (buffer * BUFFER) as u64, slot);
        // SAFETY: the ring holds `std_size` descriptors of 32 bytes.
        let d = unsafe { self.std_ring.as_ptr::<u32>().add(slot * 8) };
        for (i, w) in words.into_iter().enumerate() {
            // SAFETY: inside the descriptor.
            unsafe { d.add(i).write_volatile(w) };
        }
    }

    /// `tg3_init_hw` + `tg3_reset_hw`.
    fn init_hw(&mut self) -> Result<(), Tg3Error> {
        let r = self.regs;
        let chip = self.chip;
        // SAFETY: configuration space of this card.
        unsafe { self.device.write_config32(TG3PCI_MISC_HOST_CTRL, self.misc_host_ctrl) };
        poll_firmware(r, chip);
        self.pci_clock_ctrl = switch_clocks(r, chip);
        r.w32(TG3PCI_MEM_WIN_BASE_ADDR, 0);

        // `tg3_reset_hw`.
        r.w32(TG3PCI_MISC_HOST_CTRL, self.misc_host_ctrl | MISC_HOST_CTRL_MASK_PCI_INT);
        r.w32f(MAILBOX_INTERRUPT_0, 1);
        self.stop_firmware();
        r.mem_write(NIC_SRAM_FIRMWARE_MBOX, NIC_SRAM_FIRMWARE_MBOX_MAGIC1);
        if self.asf {
            r.mem_write(NIC_SRAM_FW_DRV_STATE_MBOX, DRV_STATE_START);
        }
        if chip::Chip::is_5705_plus(chip) {
            self.phy_reset();
        }
        self.chip_reset();
        if self.asf {
            r.mem_write(NIC_SRAM_FW_DRV_STATE_MBOX, DRV_STATE_START);
        }

        if chip.rev() == chip::CHIPREV_5784_AX {
            // 5784 AX: link-aware/idle modes off, MAC clocks 6.25 MHz.
            r.modify(TG3_CPMU_CTRL, CPMU_CTRL_LINK_AWARE_MODE | CPMU_CTRL_LINK_IDLE_MODE, 0);
            r.modify(TG3_CPMU_LSPD_10MB_CLK, CPMU_LSPD_10MB_MACCLK_MASK, CPMU_LSPD_10MB_MACCLK_6_25);
            r.modify(TG3_CPMU_LNK_AWARE_PWRMD, CPMU_LNK_AWARE_MACCLK_MASK, CPMU_LNK_AWARE_MACCLK_6_25);
            r.modify(TG3_CPMU_HST_ACC, CPMU_HST_ACC_MACCLK_MASK, CPMU_HST_ACC_MACCLK_6_25);
        }
        if chip.asic() == chip::ASIC_REV_57780 {
            r.modify(PCIE_PWR_MGMT_THRESH, PCIE_PWR_MGMT_L1_THRESH_MSK, PCIE_PWR_MGMT_EXT_ASPM_TMR_EN | PCIE_PWR_MGMT_L1_THRESH_4MS);
            r.modify(TG3_PCIE_EIDLE_DELAY, TG3_PCIE_EIDLE_DELAY_MASK, TG3_PCIE_EIDLE_DELAY_13_CLKS);
            r.w32(TG3_CORR_ERR_STAT, TG3_CORR_ERR_STAT_CLEAR);
            r.modify(TG3_PCIE_LNKCTL, TG3_PCIE_LNKCTL_L1_PLL_PD_EN, TG3_PCIE_LNKCTL_L1_PLL_PD_DIS);
        }
        if chip.id == chip::CHIPREV_ID_5717_A0 && self.pcie && !pcie_clkreq(&self.device) {
            // L1PLLPD_EN.
            let grc = r.r32(GRC_MODE);
            r.w32(GRC_MODE, (grc & !GRC_MODE_PCIE_PORT_MASK) | GRC_MODE_PCIE_PL_SEL);
            r.modify(TG3_PCIE_TLDLPL_PORT + TG3_PCIE_PL_LO_PHYCTL1, 0, TG3_PCIE_PL_LO_PHYCTL1_L1PLLPD_EN);
            r.w32(GRC_MODE, grc);
        }
        if chip.is_57765_class() {
            if chip.id == chip::CHIPREV_ID_57765_A0 {
                let grc = r.r32(GRC_MODE);
                r.w32(GRC_MODE, (grc & !GRC_MODE_PCIE_PORT_MASK) | GRC_MODE_PCIE_PL_SEL);
                r.modify(TG3_PCIE_TLDLPL_PORT + TG3_PCIE_PL_LO_PHYCTL5, 0, TG3_PCIE_PL_LO_PHYCTL5_DIS_L2CLKREQ);
                r.w32(GRC_MODE, grc);
            }
            if chip.rev() != chip::CHIPREV_57765_AX {
                r.modify(TG3_CPMU_PADRNG_CTL, 0, TG3_CPMU_PADRNG_CTL_RDIV2);
                let grc = r.r32(GRC_MODE);
                r.w32(GRC_MODE, (grc & !GRC_MODE_PCIE_PORT_MASK) | GRC_MODE_PCIE_DL_SEL);
                r.modify(TG3_PCIE_TLDLPL_PORT + TG3_PCIE_DL_LO_FTSMAX, TG3_PCIE_DL_LO_FTSMAX_MSK, TG3_PCIE_DL_LO_FTSMAX_VAL);
                r.w32(GRC_MODE, grc);
            }
            r.modify(TG3_CPMU_LSPD_10MB_CLK, CPMU_LSPD_10MB_MACCLK_MASK, CPMU_LSPD_10MB_MACCLK_6_25);
        }
        if !chip.cpmu() {
            if !self.pcie {
                self.pci_clock_ctrl |= CLOCK_CTRL_DELAY_PCI_GRANT;
            }
            r.w32f(TG3PCI_CLOCK_CTRL, self.pci_clock_ctrl);
        }
        if self.ape.regs.is_some() {
            r.modify(TG3PCI_PCISTATE, 0, PCISTATE_ALLOW_APE);
        }

        self.init_rings();

        if let Some(v) = chip.dma_rwctrl_reset(r.r32(TG3PCI_DMA_RW_CTRL), self.dma_rwctrl) {
            r.w32(TG3PCI_DMA_RW_CTRL, v);
        }
        r.w32(GRC_MODE, chip.grc_mode_running());
        r.modify(GRC_MISC_CFG, 0xff, 65 << GRC_MISC_CFG_PRESCALAR_SHIFT);

        // Buffer manager (5705+: the pool is internal).
        let (rdma_low, macrx_low, high) = chip.mbuf_water();
        r.w32(BUFMGR_MB_RDMA_LOW_WATER, rdma_low);
        r.w32(BUFMGR_MB_MACRX_LOW_WATER, macrx_low);
        r.w32(BUFMGR_MB_HIGH_WATER, high);
        r.w32(BUFMGR_DMA_LOW_WATER, 0x05);
        r.w32(BUFMGR_DMA_HIGH_WATER, 0x0a);
        r.w32(BUFMGR_MODE, chip.bufmgr_mode());
        if !r.wait(20_000, |r| r.r32(BUFMGR_MODE) & BUFMGR_MODE_ENABLE != 0) {
            return Err(Tg3Error::BufferManager);
        }

        // Receive BD initiator: thresholds, the standard ring, jumbo off.
        let (thresh, lwm) = chip.rxbd_thresholds(self.rx_count);
        r.w32(RCVBDI_STD_THRESH, thresh);
        if let Some(lwm) = lwm {
            r.w32(STD_REPLENISH_LWM, lwm);
        }
        let std = self.std_ring.phys().as_u64();
        r.w32(RCVDBDI_STD_BD + TG3_BDINFO_HOST_ADDR, (std >> 32) as u32);
        r.w32(RCVDBDI_STD_BD + TG3_BDINFO_HOST_ADDR + 4, std as u32);
        if !chip.is_5717_plus() {
            r.w32(RCVDBDI_STD_BD + TG3_BDINFO_NIC_ADDR, NIC_SRAM_RX_BUFFER_DESC);
        }
        if chip.has_jumbo_rcb() {
            r.w32(RCVDBDI_JUMBO_BD + TG3_BDINFO_MAXLEN_FLAGS, BDINFO_FLAGS_DISABLED);
        }
        r.w32(RCVDBDI_STD_BD + TG3_BDINFO_MAXLEN_FLAGS, chip.std_maxlen_flags(desc::RX_DMA_SIZE));
        r.w32(TG3_RX_STD_PROD_IDX_REG, self.std_prod as u32);
        r.w32(TG3_RX_JMB_PROD_IDX_REG, 0);

        self.rings_reset();
        self.set_mac_address();

        r.w32(MAC_RX_MTU_SIZE, 1500 + 14 + 4 + 4);
        r.w32(MAC_TX_LENGTHS, chip.tx_lengths(r.r32(MAC_TX_LENGTHS)));
        r.w32(MAC_RCV_RULE_CFG, RCV_RULE_CFG_DEFAULT_CLASS);
        r.w32(RCVLPC_CONFIG, 0x0181);

        let mut rdmac = chip.rdmac_mode(self.pcie, self.bus_speed_high(), self.is_5788);
        if matches!(chip.asic(), chip::ASIC_REV_5720 | chip::ASIC_REV_5762) {
            rdmac |= r.r32(RDMAC_MODE) & RDMAC_MODE_H2BNC_VLAN_DET;
        }
        if let Some((reg, v)) = chip.rdma_rsrvctrl(r.r32(if chip.asic() == chip::ASIC_REV_5762 { TG3_RDMA_RSRVCTRL_REG2 } else { TG3_RDMA_RSRVCTRL_REG })) {
            r.w32(reg, v);
        }
        if let Some(reg) = chip.lso_rd_dma_reg() {
            r.modify(reg, 0, TG3_LSO_RD_DMA_CRPTEN_CTRL_BLEN_BD_4K | TG3_LSO_RD_DMA_CRPTEN_CTRL_BLEN_LSO_4K);
        }
        if chip.is_5750_plus() {
            r.modify(RCVLPC_STATS_ENABLE, RCVLPC_STATSENAB_DACK_FIX, 0);
        } else {
            r.w32(RCVLPC_STATS_ENABLE, 0x00ff_ffff);
        }
        r.w32(RCVLPC_STATSCTRL, RCVLPC_STATSCTRL_ENABLE);
        r.w32(SNDDATAI_STATSENAB, 0x00ff_ffff);
        r.w32(SNDDATAI_STATSCTRL, SNDDATAI_SCTRL_ENABLE | SNDDATAI_SCTRL_FASTUPD);

        // Host coalescing: Linux's defaults with tagged status.
        r.w32(HOSTCC_MODE, 0);
        let _ = r.wait(20_000, |r| r.r32(HOSTCC_MODE) & HOSTCC_MODE_ENABLE == 0);
        r.w32(HOSTCC_TXCOL_TICKS, 0x48);
        r.w32(HOSTCC_TXMAX_FRAMES, 0x35);
        r.w32(HOSTCC_TXCOAL_MAXF_INT, 0x05);
        r.w32(HOSTCC_RXCOL_TICKS, 0x14);
        r.w32(HOSTCC_RXMAX_FRAMES, 0x05);
        r.w32(HOSTCC_RXCOAL_MAXF_INT, 0x05);
        if chip.is_57765_plus() {
            // MSI-X capable: the unused vectors' coalescing cleared.
            for i in 0..4usize {
                for reg in [
                    HOSTCC_RXCOL_TICKS_VEC1,
                    HOSTCC_TXCOL_TICKS_VEC1,
                    HOSTCC_RXMAX_FRAMES_VEC1,
                    HOSTCC_TXMAX_FRAMES_VEC1,
                    HOSTCC_RXCOAL_MAXF_INT_VEC1,
                    HOSTCC_TXCOAL_MAXF_INT_VEC1,
                ] {
                    r.w32(reg + i * 0x18, 0);
                }
            }
        }
        r.w32(HOSTCC_MODE, HOSTCC_MODE_ENABLE | self.coalesce_mode);
        r.w32(RCVCC_MODE, RCVCC_MODE_ENABLE | RCVCC_MODE_ATTN_ENABLE);
        r.w32(RCVLPC_MODE, RCVLPC_MODE_ENABLE);

        self.mac_mode |= MAC_MODE_TXSTAT_ENABLE | MAC_MODE_RXSTAT_ENABLE | MAC_MODE_TDE_ENABLE | MAC_MODE_RDE_ENABLE | MAC_MODE_FHDE_ENABLE;
        r.w32f(MAC_MODE, self.mac_mode | MAC_MODE_RXSTAT_CLEAR | MAC_MODE_TXSTAT_CLEAR);
        delay_us(40);

        if !self.is_nic {
            // On board: the GPIOs stay as the firmware set them.
            let mask = chip.lom_gpio_mask();
            self.grc_local_ctrl = (self.grc_local_ctrl & !mask) | (r.r32(GRC_LOCAL_CTRL) & mask);
        }
        r.w32f(GRC_LOCAL_CTRL, self.grc_local_ctrl);
        delay_us(100);

        r.w32f(WDMAC_MODE, chip.wdmac_mode(self.bus_speed_high(), self.is_5788));
        delay_us(40);
        r.w32f(RDMAC_MODE, rdmac);
        delay_us(40);
        if let Some(bit) = chip.rdma_workaround_bit() {
            let max = chip.max_mtu();
            if (0..TG3_NUM_RDMA_CHANNELS).any(|i| r.r32(TG3_RDMA_LENGTH + (i << 2)) > max) {
                r.modify(TG3_LSO_RD_DMA_CRPTEN_CTRL, 0, bit);
                self.rdma_workaround = true;
            }
        }

        r.w32(RCVDCC_MODE, RCVDCC_MODE_ENABLE | RCVDCC_MODE_ATTN_ENABLE);
        r.w32(SNDDATAC_MODE, chip.snddatac_mode());
        r.w32(SNDBDC_MODE, SNDBDC_MODE_ENABLE | SNDBDC_MODE_ATTN_ENABLE);
        r.w32(RCVBDI_MODE, RCVBDI_MODE_ENABLE | RCVBDI_MODE_RCB_ATTN_ENAB);
        r.w32(RCVDBDI_MODE, chip.rcvdbdi_mode());
        r.w32(SNDDATAI_MODE, chip.snddatai_mode());
        r.w32(SNDBDI_MODE, SNDBDI_MODE_ENABLE | SNDBDI_MODE_ATTN_ENABLE);
        r.w32(SNDBDS_MODE, SNDBDS_MODE_ENABLE | SNDBDS_MODE_ATTN_ENABLE);

        self.tx_mode = chip.tx_mode(r.r32(MAC_TX_MODE));
        r.w32f(MAC_TX_MODE, self.tx_mode);
        delay_us(100);
        self.rx_mode = chip.rx_mode(self.asf);
        r.w32f(MAC_RX_MODE, self.rx_mode);
        delay_us(10);
        r.w32(MAC_LED_CTRL, self.led_ctrl());
        r.w32(MAC_MI_STAT, MAC_MI_STAT_LNKSTAT_ATTN_ENAB);
        r.w32f(MAC_RX_MODE, self.rx_mode);
        delay_us(10);
        r.w32f(MAC_LOW_WMARK_MAX_RX_FRAME, chip.low_wmark());

        self.setup_phy();

        // Every multicast group (mDNS, LLMNR, SSDP); no promiscuous mode.
        for i in 0..4 {
            r.w32(MAC_HASH_REG_0 + 4 * i, 0xffff_ffff);
        }
        // Receive rules: the two Linux defaults disabled, the rest cleared.
        r.w32(MAC_RCV_RULE_0, 0xc200_0000 & RCV_RULE_DISABLE_MASK);
        r.w32(MAC_RCV_VALUE_0, RCV_RULE_DISABLE_MASK);
        r.w32(MAC_RCV_RULE_0 + 8, 0x8600_0004 & RCV_RULE_DISABLE_MASK);
        r.w32(MAC_RCV_VALUE_0 + 8, RCV_RULE_DISABLE_MASK);
        for i in 4..chip.rcv_rules(self.asf) {
            r.w32(MAC_RCV_RULE_0 + 8 * i, 0);
            r.w32(MAC_RCV_VALUE_0 + 8 * i, 0);
        }
        if let Some(a) = self.ape.regs {
            a.w32(TG3_APE_HOST_HEARTBEAT_INT_MS, APE_HOST_HEARTBEAT_INT_5SEC);
        }
        if self.asf {
            r.mem_write(NIC_SRAM_FW_DRV_STATE_MBOX, DRV_STATE_START_DONE);
        }
        Ok(())
    }

    fn bus_speed_high(&self) -> bool {
        self.device.config32(TG3PCI_PCISTATE) & PCISTATE_BUS_SPEED_HIGH != 0
    }

    /// The LED mode the bootcode chose is in `MAC_LED_CTRL` already; Linux
    /// rewrites the one from the SRAM configuration. We keep the current.
    fn led_ctrl(&self) -> u32 {
        self.regs.r32(MAC_LED_CTRL)
    }

    /// `tg3_stop_fw`: an ASF firmware without APE pauses while we reset.
    fn stop_firmware(&self) {
        if !self.asf || self.ape.regs.is_some() {
            return;
        }
        let r = self.regs;
        let ack = |r: Regs| r.r32(GRC_RX_CPU_EVENT) & GRC_RX_CPU_DRIVER_EVENT == 0;
        let _ = r.wait(2_500, ack);
        r.mem_write(NIC_SRAM_FW_CMD_MBOX, FWCMD_NICDRV_PAUSE_FW);
        r.modify(GRC_RX_CPU_EVENT, 0, GRC_RX_CPU_DRIVER_EVENT);
        let _ = r.wait(2_500, ack);
    }

    /// `tg3_phy_reset` for the copper PHYs of the 5705+ chips.
    fn phy_reset(&self) {
        let p = self.phy;
        let chip = self.chip;
        if p.read(phy::MII_BMSR).is_none() || p.read(phy::MII_BMSR).is_none() {
            kprintln!("  {TAG:<12}: the PHY does not answer over MDIO; not reset");
            return;
        }
        let r = self.regs;
        let cpmu_ctrl = if chip.asic() == chip::ASIC_REV_5784 && chip.rev() != chip::CHIPREV_5784_AX { r.r32(TG3_CPMU_CTRL) } else { 0 };
        if cpmu_ctrl & CPMU_CTRL_GPHY_10MB_RXONLY != 0 {
            r.w32(TG3_CPMU_CTRL, cpmu_ctrl & !CPMU_CTRL_GPHY_10MB_RXONLY);
        }
        if chip.asic() == chip::ASIC_REV_5705 {
            // `tg3_phy_reset_5703_4_5` adds a DSP channel test with retries;
            // the plain reset is the part every 5705 needs.
            let _ = p.bmcr_reset();
        } else if !p.bmcr_reset() {
            kprintln!("  {TAG:<12}: the PHY did not come out of reset");
            return;
        }
        if cpmu_ctrl & CPMU_CTRL_GPHY_10MB_RXONLY != 0 {
            let _ = p.dsp_write(phy::MII_TG3_DSP_EXP8, phy::MII_TG3_DSP_EXP8_AEDW | phy::MII_TG3_DSP_EXP8_REJ2MHZ);
            r.w32(TG3_CPMU_CTRL, cpmu_ctrl);
        }
        if chip.rev() == chip::CHIPREV_5784_AX || chip.rev() == chip::CHIPREV_5761_AX {
            // The 1000 Mbit MAC clock back from 12.5 MHz.
            let v = r.r32(TG3_CPMU_LSPD_1000MB_CLK);
            if v & CPMU_LSPD_1000MB_MACCLK_MASK == CPMU_LSPD_1000MB_MACCLK_12_5 {
                delay_us(40);
                r.w32f(TG3_CPMU_LSPD_1000MB_CLK, v & !CPMU_LSPD_1000MB_MACCLK_MASK);
            }
        }
        if chip.asic() != chip::ASIC_REV_5705 {
            // `tg3_phy_toggle_apd(false)`: no auto power-down.
            for word in phy::apd_off() {
                let _ = p.write(phy::MII_TG3_MISC_SHDW, word);
            }
        }
        let [dsp, late] = phy::fixups(chip, self.device.device);
        p.run(dsp);
        if chip.jumbo_capable() {
            if let Some(v) = p.auxctl_read(phy::AUXCTL_SHDWSEL_AUXCTL) {
                let _ = p.auxctl_write(phy::AUXCTL_SHDWSEL_AUXCTL, v | phy::AUXCTL_ACTL_EXTPKTLEN);
            }
            if let Some(v) = p.read(phy::MII_TG3_EXT_CTRL) {
                let _ = p.write(phy::MII_TG3_EXT_CTRL, v | phy::MII_TG3_EXT_CTRL_FIFO_ELASTIC);
            }
        }
        p.run(late);
        // Auto-MDIX on; wire-speed downshift unless the 5705 forbids it.
        if let Some(v) = p.auxctl_read(phy::AUXCTL_SHDWSEL_MISC) {
            let mut v = v | phy::AUXCTL_MISC_FORCE_AMDIX;
            if phy::wirespeed(chip) {
                v |= phy::AUXCTL_MISC_WIRESPD_EN;
            }
            let _ = p.auxctl_write(phy::AUXCTL_SHDWSEL_MISC, v);
        }
    }

    /// `tg3_chip_reset`.
    fn chip_reset(&mut self) {
        let r = self.regs;
        let chip = self.chip;
        let device = &self.device;
        // NVRAM arbitration (Linux takes it and the reset drops it).
        r.w32(NVRAM_SWARB, SWARB_REQ_SET1);
        if !r.wait(160_000, |r| r.r32(NVRAM_SWARB) & SWARB_GNT1 != 0) {
            r.w32(NVRAM_SWARB, SWARB_REQ_CLR1);
        }
        let grc_locked = self.ape.lock(ape::LOCK_GRC);
        let command = device.config32(0x04) & 0xffff;
        let cache_latency = device.config32(0x0c) & 0xffff;
        if chip.asic() == chip::ASIC_REV_5752 || chip.is_5755_plus() {
            r.w32(GRC_FASTBOOT_PC, 0);
        }
        self.status.zero();
        if chip.asic() == chip::ASIC_REV_57780 {
            r.modify(TG3_PCIE_LNKCTL, TG3_PCIE_LNKCTL_L1_PLL_PD_EN, TG3_PCIE_LNKCTL_L1_PLL_PD_DIS);
        }
        let mut val = GRC_MISC_CFG_CORECLK_RESET;
        if self.pcie {
            if chip.asic() != chip::ASIC_REV_5785
                && !chip.is_57765_plus()
                && r.r32(TG3_PCIE_PHY_TSTCTL) == TG3_PCIE_PHY_TSTCTL_PCIE10 | TG3_PCIE_PHY_TSTCTL_PSCRAM
            {
                r.w32(TG3_PCIE_PHY_TSTCTL, TG3_PCIE_PHY_TSTCTL_PSCRAM);
            }
            if chip.id != chip::CHIPREV_ID_5750_A0 {
                r.w32(GRC_MISC_CFG, 1 << 29);
                val |= 1 << 29;
            }
        }
        // `tg3_override_clk`.
        match chip.asic() {
            chip::ASIC_REV_5717 => r.modify(TG3_CPMU_CLCK_ORIDE_ENABLE, 0, TG3_CPMU_MAC_ORIDE_ENABLE),
            chip::ASIC_REV_5719 | chip::ASIC_REV_5720 => r.w32(TG3_CPMU_CLCK_ORIDE, CPMU_CLCK_ORIDE_MAC_ORIDE_EN),
            _ => {}
        }
        if chip.is_5705_plus() && !chip.cpmu() {
            val |= GRC_MISC_CFG_KEEP_GPHY_POWER;
        }
        // The reset itself: no read-back (the chip does not answer for a while).
        r.w32(GRC_MISC_CFG, val);
        delay_us(120);
        let _ = device.config32(0x04);
        delay_us(120);

        if self.pcie {
            if let Some(cap) = pcie_capability(device) {
                if chip.id == chip::CHIPREV_ID_5750_A0 {
                    delay_ms(500);
                    let v = device.config32(0xc4);
                    // SAFETY: configuration space of this card.
                    unsafe { device.write_config32(0xc4, v | (1 << 15)) };
                }
                // Device Control: relaxed ordering and no-snoop off (and the
                // payload size on chips without a CPMU); Device Status cleared.
                let mut clear = 0x0010 | 0x0800;
                if !chip.cpmu() {
                    clear |= 0x00e0;
                }
                let ctl = device.config32(cap + 8) & 0xffff & !clear;
                // SAFETY: configuration space of this card; status bits are RW1C.
                unsafe { device.write_config32(cap + 8, ctl | (0xf << 16)) };
            }
        }

        // `tg3_restore_pci_state`.
        // SAFETY: configuration space of this card.
        unsafe {
            device.write_config32(TG3PCI_MISC_HOST_CTRL, self.misc_host_ctrl);
            let mut state = PCISTATE_ROM_ENABLE | PCISTATE_ROM_RETRY_ENABLE;
            if self.ape.regs.is_some() {
                state |= PCISTATE_ALLOW_APE;
            }
            device.write_config32(TG3PCI_PCISTATE, state);
            device.write_config32(0x04, command);
            if !self.pcie {
                device.write_config8(0x0c, cache_latency as u8);
                device.write_config8(0x0d, (cache_latency >> 8) as u8);
            }
        }
        r.w32(MEMARB_MODE, MEMARB_MODE_ENABLE);
        poll_firmware(r, chip);
        r.w32(GRC_MODE, chip.grc_mode());
        if chip.id == chip::CHIPREV_ID_5705_A0 {
            r.modify(0xc4, 0, 1 << 15);
        }
        r.w32f(MAC_MODE, 0);
        delay_us(40);
        if grc_locked {
            self.ape.unlock(ape::LOCK_GRC);
        }
        r.w32f(MAC_MI_MODE, chip.mi_mode());
        delay_us(80);
        if self.pcie && chip.id != chip::CHIPREV_ID_5750_A0 && chip.asic() != chip::ASIC_REV_5785 && !chip.is_57765_plus() {
            r.modify(0x7c00, 0, 1 << 25);
        }
        // `tg3_restore_clk`.
        match chip.asic() {
            chip::ASIC_REV_5717 => r.modify(TG3_CPMU_CLCK_ORIDE_ENABLE, TG3_CPMU_MAC_ORIDE_ENABLE, 0),
            chip::ASIC_REV_5719 | chip::ASIC_REV_5720 => r.modify(TG3_CPMU_CLCK_ORIDE, CPMU_CLCK_ORIDE_MAC_ORIDE_EN, 0),
            _ => {}
        }
        if chip.asic() == chip::ASIC_REV_5762 {
            r.modify(TG3_CPMU_CLCK_ORIDE_ENABLE, 0, TG3_CPMU_MAC_ORIDE_ENABLE);
        }
        // ASF may have been switched on or off in the bootcode's config.
        self.asf = r.mem_read(NIC_SRAM_DATA_SIG) == NIC_SRAM_DATA_SIG_MAGIC
            && r.mem_read(NIC_SRAM_DATA_CFG) & NIC_SRAM_DATA_CFG_ASF_ENABLE != 0;
    }

    /// Host memory of the rings (`tg3_init_rings`).
    fn init_rings(&mut self) {
        self.status.zero();
        self.std_ring.zero();
        self.ret_ring.zero();
        self.tx_ring.zero();
        // Every slot carries its opaque index; the first `rx_count` a buffer.
        for slot in 0..self.std_size {
            // SAFETY: inside the ring.
            let d = unsafe { self.std_ring.as_ptr::<u32>().add(slot * 8) };
            let words = desc::rx_std_desc(0, slot);
            for (i, w) in words.into_iter().enumerate() {
                // SAFETY: inside the descriptor.
                unsafe { d.add(i).write_volatile(w) };
            }
        }
        for buffer in 0..self.rx_count {
            self.post(buffer, buffer);
        }
        self.std_prod = self.rx_count % self.std_size;
        self.ret_cons = 0;
        self.tx_prod = 0;
        core::sync::atomic::fence(Ordering::SeqCst);
    }

    /// `tg3_rings_reset`: one send and one return ring, the rest disabled;
    /// mailboxes zeroed; the status block address.
    fn rings_reset(&self) {
        let r = self.regs;
        let chip = self.chip;
        for i in 1..chip.send_rcbs() {
            r.mem_write(NIC_SRAM_SEND_RCB + (i * TG3_BDINFO_SIZE) as u32 + TG3_BDINFO_MAXLEN_FLAGS as u32, BDINFO_FLAGS_DISABLED);
        }
        for i in 1..chip.return_rcbs() {
            r.mem_write(NIC_SRAM_RCV_RET_RCB + (i * TG3_BDINFO_SIZE) as u32 + TG3_BDINFO_MAXLEN_FLAGS as u32, BDINFO_FLAGS_DISABLED);
        }
        r.w32f(MAILBOX_INTERRUPT_0, 1);
        r.w32(MAILBOX_SNDHOST_PROD_IDX_0, 0);
        r.w32(MAILBOX_RCVRET_CON_IDX_0, 0);
        self.status.zero();
        let st = self.status.phys().as_u64();
        r.w32(HOSTCC_STATUS_BLK_HOST_ADDR, (st >> 32) as u32);
        r.w32(HOSTCC_STATUS_BLK_HOST_ADDR + 4, st as u32);
        let set_bdinfo = |at: u32, phys: u64, maxlen_flags: u32, nic: u32| {
            let [hi, lo, flags] = desc::bdinfo(phys, maxlen_flags);
            r.mem_write(at + TG3_BDINFO_HOST_ADDR as u32, hi);
            r.mem_write(at + TG3_BDINFO_HOST_ADDR as u32 + 4, lo);
            r.mem_write(at + TG3_BDINFO_MAXLEN_FLAGS as u32, flags);
            if !chip.is_5705_plus() {
                r.mem_write(at + TG3_BDINFO_NIC_ADDR as u32, nic);
            }
        };
        set_bdinfo(
            NIC_SRAM_SEND_RCB,
            self.tx_ring.phys().as_u64(),
            (desc::TX_RING as u32) << BDINFO_FLAGS_MAXLEN_SHIFT,
            NIC_SRAM_TX_BUFFER_DESC,
        );
        set_bdinfo(NIC_SRAM_RCV_RET_RCB, self.ret_ring.phys().as_u64(), (self.ret_size as u32) << BDINFO_FLAGS_MAXLEN_SHIFT, 0);
    }

    /// `__tg3_set_mac_addr`: all four address slots, the backoff seed.
    fn set_mac_address(&self) {
        let (high, low) = mac::registers(self.mac);
        for i in 0..4 {
            self.regs.w32(MAC_ADDR_0_HIGH + 8 * i, high);
            self.regs.w32(MAC_ADDR_0_LOW + 8 * i, low);
        }
        self.regs.w32(MAC_TX_BACKOFF_SEED, mac::backoff_seed(self.mac));
    }

    /// `tg3_setup_copper_phy` at start: PHY interrupts masked, EEE off,
    /// auto-negotiation of every speed the port has.
    fn setup_phy(&mut self) {
        let r = self.regs;
        let p = self.phy;
        r.w32(MAC_EVENT, 0);
        r.w32f(MAC_STATUS, MAC_STATUS_SYNC_CHANGED | MAC_STATUS_CFG_CHANGED | MAC_STATUS_MI_COMPLETION | MAC_STATUS_LNKSTATE_CHANGED);
        delay_us(40);
        let _ = p.auxctl_write(phy::AUXCTL_SHDWSEL_PWRCTL, 0);
        let _ = p.read(phy::MII_TG3_ISTAT);
        let _ = p.read(phy::MII_TG3_ISTAT);
        let _ = p.write(phy::MII_TG3_IMASK, 0xffff);
        if phy::eee_capable(self.chip) {
            // EEE off: no LPI in the CPMU, nothing advertised.
            r.modify(TG3_CPMU_EEE_MODE, TG3_CPMU_EEEMD_LPI_ENABLE, 0);
            if p.smdsp(true) {
                let _ = p.write(phy::MII_TG3_MMD_CTRL, phy::MDIO_MMD_AN)
                    && p.write(phy::MII_TG3_MMD_ADDRESS, phy::MDIO_AN_EEE_ADV)
                    && p.write(phy::MII_TG3_MMD_CTRL, phy::MII_TG3_MMD_CTRL_DATA_NOINC | phy::MDIO_MMD_AN)
                    && p.write(phy::MII_TG3_MMD_ADDRESS, 0);
                if matches!(self.chip.asic(), chip::ASIC_REV_5717 | chip::ASIC_REV_57765 | chip::ASIC_REV_57766 | chip::ASIC_REV_5719) {
                    let _ = p.dsp_write(phy::MII_TG3_DSP_TAP26, 0);
                }
                if let Some(v) = p.dsp_read(phy::MII_TG3_DSP_CH34TP2) {
                    let _ = p.dsp_write(phy::MII_TG3_DSP_CH34TP2, v | phy::MII_TG3_DSP_CH34TP2_HIBW01);
                }
                let _ = p.smdsp(false);
            }
        }
        let (adv, ctrl1000) = phy::advertisement(self.fast_only);
        let _ = p.write(phy::MII_ADVERTISE, adv);
        if !self.fast_only {
            let _ = p.write(phy::MII_CTRL1000, ctrl1000);
        }
        let _ = p.write(phy::MII_BMCR, phy::BMCR_ANENABLE | phy::BMCR_ANRESTART);
        self.mac_mode = (self.mac_mode & !(MAC_MODE_PORT_MODE_MASK | MAC_MODE_HALF_DUPLEX)) | MAC_MODE_PORT_MODE_GMII;
        r.w32f(MAC_MODE, self.mac_mode);
        delay_us(40);
        r.w32f(MAC_EVENT, MAC_EVENT_LNKSTATE_CHANGED);
        delay_us(40);
        // CRC counting in the PHY (`MII_TG3_TEST1_CRC_EN`).
        if let Some(v) = p.read(phy::MII_TG3_TEST1) {
            let _ = p.write(phy::MII_TG3_TEST1, v | phy::MII_TG3_TEST1_CRC_EN);
            let _ = p.read(phy::MII_TG3_RXR_COUNTERS);
        }
    }

    /// The link now; on a change the MAC follows the PHY (port mode,
    /// duplex, pause) and the change is logged.
    fn check_link(&mut self, force_log: bool) {
        let r = self.regs;
        let p = self.phy;
        let mut now = DOWN;
        if p.link_up() {
            let mut aux = 0;
            for _ in 0..200 {
                aux = p.read(phy::MII_TG3_AUX_STAT).unwrap_or(0);
                if aux != 0 {
                    break;
                }
                delay_us(10);
            }
            if let Some((mbps, full)) = phy::aux_speed(aux) {
                let (rx_pause, tx_pause) = if full {
                    let local = p.read(phy::MII_ADVERTISE).unwrap_or(0);
                    let remote = p.read(phy::MII_LPA).unwrap_or(0);
                    phy::resolve_pause(local, remote)
                } else {
                    (false, false)
                };
                now = Link { up: true, mbps, full, rx_pause, tx_pause };
            }
        }
        if now == self.link && !force_log {
            return;
        }
        let port = if now.up && now.mbps < 1000 { MAC_MODE_PORT_MODE_MII } else { MAC_MODE_PORT_MODE_GMII };
        self.mac_mode = (self.mac_mode & !(MAC_MODE_PORT_MODE_MASK | MAC_MODE_HALF_DUPLEX)) | port;
        if now.up && !now.full {
            self.mac_mode |= MAC_MODE_HALF_DUPLEX;
        }
        r.w32f(MAC_MODE, self.mac_mode);
        delay_us(40);
        let rx_mode = if now.rx_pause { self.rx_mode | RX_MODE_FLOW_CTRL_ENABLE } else { self.rx_mode & !RX_MODE_FLOW_CTRL_ENABLE };
        if rx_mode != self.rx_mode {
            self.rx_mode = rx_mode;
            r.w32f(MAC_RX_MODE, rx_mode);
        }
        let tx_mode = if now.tx_pause { self.tx_mode | TX_MODE_FLOW_CTRL_ENABLE } else { self.tx_mode & !TX_MODE_FLOW_CTRL_ENABLE };
        if tx_mode != self.tx_mode {
            self.tx_mode = tx_mode;
            r.w32f(MAC_TX_MODE, tx_mode);
        }
        r.w32(MAC_EVENT, 0);
        r.w32f(MAC_STATUS, MAC_STATUS_SYNC_CHANGED | MAC_STATUS_CFG_CHANGED | MAC_STATUS_MI_COMPLETION | MAC_STATUS_LNKSTATE_CHANGED);
        r.w32f(MAC_EVENT, MAC_EVENT_LNKSTATE_CHANGED);
        if now != self.link && !force_log {
            kprintln!("  {TAG:<12}: link {}", describe(now));
        }
        self.link = now;
        if !now.up {
            // The PHY may have lost what it advertises (another OS, a
            // power cycle): renegotiate when it differs.
            if let (Some(adv), Some(c1000)) = (p.read(phy::MII_ADVERTISE), p.read(phy::MII_CTRL1000)) {
                if !phy::advertisement_ok(adv, c1000, self.fast_only, false) {
                    let (adv, ctrl1000) = phy::advertisement(self.fast_only);
                    let _ = p.write(phy::MII_ADVERTISE, adv);
                    if !self.fast_only {
                        let _ = p.write(phy::MII_CTRL1000, ctrl1000);
                    }
                    let _ = p.write(phy::MII_BMCR, phy::BMCR_ANENABLE | phy::BMCR_ANRESTART);
                }
            }
        }
    }

    /// MSI, else INTx, else polling (`tg3_ints_init`).
    ///
    /// # Safety
    ///
    /// The window is mapped, the card is running.
    unsafe fn enable_interrupts(&mut self) -> bool {
        let r = self.regs;
        let device = &self.device;
        let msi = if self.chip.msi() && self.tagged { device.msi() } else { None };
        CARD.store(r.0, Ordering::Relaxed);
        ONE_SHOT.store(self.chip.one_shot_msi(), Ordering::Relaxed);
        let kind = if let Some(msi) = msi {
            let Some((address, data)) = crate::arch::interrupts::alloc_msi(on_interrupt) else {
                CARD.store(0, Ordering::Relaxed);
                kprintln!("  {TAG:<12}: no MSI target on this machine; frames will be polled for");
                return false;
            };
            INTX.store(false, Ordering::Relaxed);
            // SAFETY: contract of the function; the handler is installed.
            unsafe { device.set_msi_vector(&msi, address, data) };
            let mut mode = r.r32(MSGINT_MODE) | MSGINT_MODE_ENABLE;
            if !self.chip.one_shot_msi() {
                mode |= MSGINT_MODE_ONE_SHOT_DISABLE;
            }
            r.w32(MSGINT_MODE, mode);
            alloc::format!("MSI{} -> {address:#018x} data {data:#x}", if self.chip.one_shot_msi() { " (one-shot)" } else { "" })
        } else {
            INTX.store(true, Ordering::Relaxed);
            match crate::irq::routing::request(device, on_interrupt) {
                Some(gsi) => alloc::format!("INTx on GSI {gsi}"),
                None => {
                    CARD.store(0, Ordering::Relaxed);
                    kprintln!("  {TAG:<12}: no MSI and no known interrupt line; frames will be polled for");
                    return false;
                }
            }
        };
        // `tg3_enable_ints`: unmask, re-arm with tag 0, force a status update.
        self.misc_host_ctrl &= !MISC_HOST_CTRL_MASK_PCI_INT;
        r.w32(TG3PCI_MISC_HOST_CTRL, self.misc_host_ctrl);
        r.w32f(MAILBOX_INTERRUPT_0, 0);
        if self.chip.one_shot_msi() {
            r.w32f(MAILBOX_INTERRUPT_0, 0);
        }
        r.w32(HOSTCC_MODE, self.coalesce_mode | HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
        kprintln!("  {TAG:<12}: {kind}, frames arrive by interrupt");
        true
    }

    /// The return ring is empty: link, re-arm, errors, APE heartbeat.
    fn idle_housekeeping(&mut self) {
        let r = self.regs;
        let st = desc::status(self.status_words());
        let now_ns = crate::time::uptime_ns();
        let link_event = st.flags & desc::SD_STATUS_LINK_CHG != 0 || r.r32(MAC_STATUS) & MAC_STATUS_LNKSTATE_CHANGED != 0;
        if st.flags & desc::SD_STATUS_LINK_CHG != 0 {
            // SAFETY: the status block's first word; the chip sets, we clear.
            unsafe { self.status.as_ptr::<u32>().write_volatile(desc::SD_STATUS_UPDATED | (st.flags & !desc::SD_STATUS_LINK_CHG)) };
        }
        if link_event || now_ns.saturating_sub(self.link_checked_ns) >= 1_000_000_000 {
            self.link_checked_ns = now_ns;
            self.check_link(false);
        }
        if st.flags & desc::SD_STATUS_ERROR != 0 {
            let n = ERRORS.fetch_add(1, Ordering::Relaxed) + 1;
            if n > self.errors_told && (self.errors_told == 0 || n >= self.errors_told.saturating_mul(10)) {
                self.errors_told = n;
                kprintln!(
                    "  {TAG:<12}: the chip reported an error {n} time(s) (FLOW_ATTN {:#x}, MSGINT_STATUS {:#x}, RDMAC_STATUS {:#x}, WDMAC_STATUS {:#x})",
                    r.r32(HOSTCC_FLOW_ATTN),
                    r.r32(MSGINT_STATUS),
                    r.r32(RDMAC_STATUS),
                    r.r32(WDMAC_STATUS)
                );
            }
            // SAFETY: as above.
            unsafe { self.status.as_ptr::<u32>().write_volatile(st.flags & !desc::SD_STATUS_ERROR) };
        }
        if self.rdma_workaround && self.stats.tx_frames > TG3_NUM_RDMA_CHANNELS as u64 {
            if let Some(bit) = self.chip.rdma_workaround_bit() {
                r.modify(TG3_LSO_RD_DMA_CRPTEN_CTRL, bit, 0);
            }
            self.rdma_workaround = false;
        }
        if self.ape.regs.is_some() && now_ns.saturating_sub(self.heartbeat_ns) >= 2_000_000_000 {
            self.heartbeat_ns = now_ns;
            self.ape.heartbeat(self.heartbeat);
            self.heartbeat = self.heartbeat.wrapping_add(1);
        }
        // `tg3_int_reenable`: the tag tells the chip what we have seen;
        // without tagged status, new work forces another update. Polled,
        // the PCI line stays masked in MISC_HOST_CTRL and this keeps the
        // chip's own interrupt state (and status updates) going.
        r.w32(MAILBOX_INTERRUPT_0, desc::rearm(if self.tagged { st.tag } else { 0 }));
        if !self.tagged {
            let again = desc::status(self.status_words());
            if usize::from(again.rx_return_producer) != self.ret_cons {
                r.w32(HOSTCC_MODE, self.coalesce_mode | HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
            }
        }
    }
}

impl Card for Tg3 {
    fn name(&self) -> &'static str {
        ids::DRIVER
    }

    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn interrupts(&self) -> bool {
        self.interrupts
    }

    fn link(&self) -> Option<(bool, u32)> {
        Some((self.link.up, self.link.mbps))
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), CardError> {
        if frame.len() > FRAME_MAX {
            self.stats.tx_dropped += 1;
            return Err(CardError::TooLong(frame.len()));
        }
        let consumer = usize::from(desc::status(self.status_words()).tx_consumer) % desc::TX_RING;
        if desc::tx_in_flight(self.tx_prod, consumer) >= TX_BUFFERS - 1 {
            self.stats.tx_dropped += 1;
            return Err(CardError::Busy);
        }
        let index = self.tx_prod;
        let buffer = index % TX_BUFFERS;
        let len = desc::padded(frame.len());
        // SAFETY: the pool holds `TX_BUFFERS * BUFFER` bytes; the length is checked.
        unsafe {
            let p = self.tx_pool.as_ptr::<u8>().add(buffer * BUFFER);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), p, frame.len());
            core::ptr::write_bytes(p.add(frame.len()), 0, len - frame.len());
        }
        let words = desc::tx_desc(self.tx_pool.phys().as_u64() + (buffer * BUFFER) as u64, len);
        // SAFETY: the ring holds `TX_RING` descriptors of 16 bytes.
        let d = unsafe { self.tx_ring.as_ptr::<u32>().add(index * 4) };
        for (i, w) in words.into_iter().enumerate() {
            // SAFETY: inside the descriptor.
            unsafe { d.add(i).write_volatile(w) };
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        self.tx_prod = desc::next(index, desc::TX_RING);
        self.regs.w32(MAILBOX_SNDHOST_PROD_IDX_0, self.tx_prod as u32);
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        loop {
            let producer = usize::from(desc::status(self.status_words()).rx_return_producer) % self.ret_size;
            if producer == self.ret_cons {
                self.idle_housekeeping();
                return None;
            }
            core::sync::atomic::fence(Ordering::SeqCst);
            // SAFETY: the return ring holds `ret_size` descriptors of 32 bytes.
            let p = unsafe { self.ret_ring.as_ptr::<u32>().add(self.ret_cons * 8) };
            // SAFETY: inside the descriptor.
            let words: [u32; 8] = core::array::from_fn(|i| unsafe { p.add(i).read_volatile() });
            self.ret_cons = desc::next(self.ret_cons, self.ret_size);
            let (slot, taken) = match desc::returned(words, FRAME_MAX) {
                Returned::Frame { slot, len } if slot < self.std_size => {
                    let buffer = usize::from(self.slot_buffer[slot]);
                    // SAFETY: the buffer is allocated, the length checked.
                    unsafe {
                        let src = self.rx_pool.as_ptr::<u8>().add(buffer * BUFFER);
                        core::ptr::copy_nonoverlapping(src, frame.as_mut_ptr(), len);
                    }
                    self.stats.rx_frames += 1;
                    self.stats.rx_bytes += len as u64;
                    (Some(slot), Some(len))
                }
                Returned::Dropped { slot, .. } if slot < self.std_size => {
                    self.stats.rx_dropped += 1;
                    (Some(slot), None)
                }
                _ => {
                    self.stats.rx_dropped += 1;
                    (None, None)
                }
            };
            if let Some(slot) = slot {
                // The buffer goes back at the producer end of the ring.
                let buffer = usize::from(self.slot_buffer[slot]);
                let at = self.std_prod;
                self.post(at, buffer);
                self.std_prod = desc::next(at, self.std_size);
                core::sync::atomic::fence(Ordering::SeqCst);
                self.regs.w32(TG3_RX_STD_PROD_IDX_REG, self.std_prod as u32);
            }
            self.regs.w32(MAILBOX_RCVRET_CON_IDX_0, self.ret_cons as u32);
            if taken.is_some() {
                return taken;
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
unsafe fn find(root: &pci::Root) -> Option<(Device, &'static ids::Model)> {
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

/// Is there a card this driver runs (for the probe order in `net`).
///
/// # Safety
///
/// As [`pci::for_each`].
pub unsafe fn present(root: &pci::Root) -> bool {
    // SAFETY: contract of the function.
    unsafe { find(root) }.is_some()
}

/// Find the card, start it, claim it for the device list.
///
/// # Safety
///
/// As [`Tg3::probe`].
pub unsafe fn probe_card(root: &pci::Root) -> Option<alloc::boxed::Box<dyn Card>> {
    // SAFETY: contract of the function.
    if !unsafe { present(root) } {
        return None;
    }
    // SAFETY: contract of the function.
    match unsafe { Tg3::probe(root) } {
        Ok(card) => {
            crate::devices::claim(card.address(), ids::DRIVER);
            if !card.link_up() {
                kprintln!(
                    "  network     : tg3 {:04x}:{:04x}: no link on the wire yet",
                    card.vendor_id(),
                    card.device_id()
                );
            }
            Some(alloc::boxed::Box::new(card))
        }
        Err(err) => {
            kprintln!("  network     : the Broadcom card did not come up: {err}");
            None
        }
    }
}

/// `tg3_poll_fw`: the bootcode writes the complement of the signature when
/// it is done (up to a second).
fn poll_firmware(r: Regs, chip: Chip) {
    if !r.wait(1_000_000, |r| r.mem_read(NIC_SRAM_FIRMWARE_MBOX) == !NIC_SRAM_FIRMWARE_MBOX_MAGIC1) {
        kprintln!("  {TAG:<12}: no firmware running (no boot signature in 1 s)");
    }
    if chip.id == chip::CHIPREV_ID_57765_A0 {
        delay_ms(10);
    }
}

/// `tg3_switch_clocks` (chips without a CPMU); returns `pci_clock_ctrl`.
fn switch_clocks(r: Regs, chip: Chip) -> u32 {
    if chip.cpmu() {
        return 0;
    }
    let orig = r.r32(TG3PCI_CLOCK_CTRL);
    let keep = orig & (CLOCK_CTRL_FORCE_CLKRUN | CLOCK_CTRL_CLKRUN_OENABLE | 0x1f);
    if chip.is_5705_plus() && orig & CLOCK_CTRL_625_CORE != 0 {
        r.w32_wait(TG3PCI_CLOCK_CTRL, keep | CLOCK_CTRL_625_CORE, 40);
    }
    r.w32_wait(TG3PCI_CLOCK_CTRL, keep, 40);
    keep
}

/// `tg3_set_function_status(DRVR_PRES)` of 5717/5719/5720.
fn set_function_status(r: Regs, ape: Ape, chip: Chip, function: u32) {
    if matches!(chip.asic(), chip::ASIC_REV_5717 | chip::ASIC_REV_5719) {
        if let Some(a) = ape.regs {
            let v = a.r32(TG3_APE_GPIO_MSG);
            a.w32(TG3_APE_GPIO_MSG, ape::function_status(v, function, 1));
        }
    } else {
        let v = r.r32(TG3_CPMU_DRV_STATUS);
        r.w32(TG3_CPMU_DRV_STATUS, ape::function_status(v, function, 1));
    }
}

/// `tg3_abort_hw`: stop the receive and send engines, the MAC, host
/// coalescing and the write DMA (the 5705+ cannot stop the rest).
fn abort_hw(r: Regs, chip: Chip) {
    r.w32(TG3PCI_MISC_HOST_CTRL, r.r32(TG3PCI_MISC_HOST_CTRL) | MISC_HOST_CTRL_MASK_PCI_INT);
    r.w32f(MAILBOX_INTERRUPT_0, 1);
    r.modify(MAC_RX_MODE, RX_MODE_ENABLE, 0);
    delay_us(10);
    let stop = |at: usize, bit: u32| {
        r.modify(at, bit, 0);
        let _ = r.wait(100_000, |r| r.r32(at) & bit == 0);
    };
    stop(RCVBDI_MODE, RCVBDI_MODE_ENABLE);
    stop(RCVLPC_MODE, RCVLPC_MODE_ENABLE);
    stop(RCVDBDI_MODE, RCVDBDI_MODE_ENABLE);
    stop(RCVDCC_MODE, RCVDCC_MODE_ENABLE);
    stop(RCVCC_MODE, RCVCC_MODE_ENABLE);
    stop(SNDBDS_MODE, SNDBDS_MODE_ENABLE);
    stop(SNDBDI_MODE, SNDBDI_MODE_ENABLE);
    stop(SNDDATAI_MODE, SNDDATAI_MODE_ENABLE);
    stop(RDMAC_MODE, RDMAC_MODE_ENABLE);
    stop(SNDDATAC_MODE, SNDDATAC_MODE_ENABLE);
    stop(SNDBDC_MODE, SNDBDC_MODE_ENABLE);
    r.modify(MAC_MODE, MAC_MODE_TDE_ENABLE, 0);
    delay_us(40);
    stop(MAC_TX_MODE, TX_MODE_ENABLE);
    stop(HOSTCC_MODE, HOSTCC_MODE_ENABLE);
    stop(WDMAC_MODE, WDMAC_MODE_ENABLE);
    r.w32(FTQ_RESET, 0xffff_ffff);
    r.w32(FTQ_RESET, 0);
    let _ = chip;
}

/// The PCI Express capability's offset.
fn pcie_capability(device: &Device) -> Option<usize> {
    let mut found = None;
    device.for_each_capability(|id, at| {
        if id == 0x10 {
            found = Some(at);
            return false;
        }
        true
    });
    found
}

/// `PCI_EXP_LNKCTL_CLKREQ_EN` in the card's Link Control.
fn pcie_clkreq(device: &Device) -> bool {
    pcie_capability(device).is_some_and(|cap| device.config32(cap + 0x10) & 0x0100 != 0)
}

/// Map a register window.
///
/// # Safety
///
/// The kernel runs on its own page tables.
unsafe fn map_window(phys: PhysAddr, size: usize) -> Result<Regs, Tg3Error> {
    let virt: VirtAddr = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: contract of the function; device registers need `DEVICE`.
    unsafe { crate::arch::map_active(virt, phys, size, flags) }.map_err(|_| Tg3Error::MapFailed)?;
    Ok(Regs(virt.as_usize()))
}

fn describe(link: Link) -> alloc::string::String {
    if link.up {
        alloc::format!(
            "{}M, {} duplex{}",
            link.mbps,
            if link.full { "full" } else { "half" },
            match (link.rx_pause, link.tx_pause) {
                (true, true) => ", flow control both",
                (true, false) => ", flow control receive",
                (false, true) => ", flow control transmit",
                _ => "",
            }
        )
    } else {
        alloc::string::String::from("down")
    }
}

/// What Windows calls the running card, for «Сетевые подключения».
#[must_use]
pub fn product(driver: &str) -> Option<&'static str> {
    if driver != ids::DRIVER {
        return None;
    }
    match RUNNING.load(Ordering::Relaxed) {
        0 => Some("Broadcom NetXtreme Gigabit Ethernet"),
        i => ids::MODELS.get(i - 1).map(|m| m.product),
    }
}
