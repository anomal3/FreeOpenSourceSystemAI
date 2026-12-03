//! Aquantia (now Marvell) AQtion multi-gigabit Ethernet, Linux `atlantic`
//! — 03.12.2026. The 10/5/2.5 GbE port of top ASUS/Gigabyte/MSI boards
//! and add-in cards: AQC107/108/109 and AQC111/112 (A1, "Atlantic") and
//! AQC113/114/115/116 (A2, "Antigua").
//!
//! Like `intel_gbe`, everything that is a number lives in the host-tested
//! crate `aq-nic` (IDs, register map, descriptors, firmware words, the A2
//! interface layout, init values); here are the register accesses and
//! their order. QEMU has no such card: the logic is proven by the crate's
//! tests, the order only on hardware.
//!
//! # The firmware owns the PHY
//!
//! The card runs its own firmware from its flash on a management CPU; the
//! PHY (and so the link) is the firmware's. The driver resets the chip,
//! asks the firmware for a link at the rates the card has, programs the MAC
//! (filters, packet buffers, rings, interrupts) and reads the link state the
//! firmware publishes. Order after Linux (`aq_nic_init` → `hw_reset`,
//! `hw_init`, `aq_vec_init`, `aq_nic_start`):
//!
//! **A1** (`hw_atl_b0`): silicon revision from `GLB_MIF_ID` (A0 refused);
//! soft reset — find out whether the ROM boot loader (RBL) or the flash
//! loader (FLB) started the firmware and run that reset dance
//! (`hw_atl_utils_soft_reset_rbl/flb`; FW 1.x is first put back to DEINIT,
//! FW 4.x reset semaphores are taken); wait for a firmware version, pick the
//! FW 1.x or 2.x/3.x/4.x interface; wait for the mailbox; factory address
//! from efuse word 40 through the MCP memory window; `MPI_RESET`; then
//! `hw_atl_b0_hw_init`: transmit/receive paths, unicast filter 0 = our
//! address, broadcast, all multicast, VLAN promiscuous; rates requested
//! (FW 2.x: `0x368`, `0x36C` link-drop off and pause; FW 1.x: speed mask and
//! state INIT); one traffic class with the whole packet buffer; DMA request
//! limits; interrupts; LRO off.
//!
//! **A2** (`hw_atl2`): reboot the firmware through `MIF_BOOT_REG` and wait
//! for its boot (a ROM asking for host-loaded firmware is refused); host
//! mode ACTIVE and the MTU in the shared IN buffer, acknowledged through
//! `HOST_FINISHED_WRITE`/`MCP_FINISHED_READ`; version and filter caps read
//! from the OUT buffer under the transaction counter; address from the IN
//! buffer; link options (link up, rates, pause); then the A1 paths plus the
//! A2 parts: filter tags, the action resolver records (drop what is neither
//! ours, broadcast nor multicast; every priority to TC 0), queue-to-TC maps,
//! the new filter path on.
//!
//! Both: ring 0 only — 256 × 2 KiB receive (64 when DMA is short), 64
//! transmit; interrupt moderation 32–128 µs; MSI, else MSI-X vector 0, else
//! INTx, else polling. The auto-mask register is left 0 (Linux auto-masks
//! and re-enables after NAPI; here the handler clears the status itself).
//!
//! # What is not done
//!
//! Jumbo frames, checksum/LSO/LRO/VLAN offloads, RSS (one queue), PTP,
//! Wake-on-LAN, EEE, the FW 1.x RPC channel (only needed for WOL), the
//! AQC111/112 "bad PTP" PHY quirk (`aq_phy_disable_ptp`, needs the PHY
//! MDIO path), statistics from the firmware, link interrupts (the link is
//! read every 500 ms), loading firmware into a card whose flash is empty.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use aq_nic::desc::{self, Rx};
use aq_nic::fw::{self, Iface, MpiState, Revision};
use aq_nic::ids::{self, Gen, Model};
use aq_nic::init::{self, IrqMode};
use aq_nic::regs::*;
use aq_nic::a2;

use super::card::{Card, CardError, FRAME_MAX, Stats};
use crate::kprintln;
use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};

const TAG: &str = "atlantic";
const TX_RING: usize = 64;
const RX_RING: usize = 256;
const RX_RING_SMALL: usize = 64;
const BUFFER: usize = desc::RX_BUFFER;
/// Interrupt vector 0: ring 0 receive and transmit.
const VECTOR: u32 = 0;

/// Register window for the interrupt handler (zero — not set up).
static CARD: AtomicUsize = AtomicUsize::new(0);
/// The line may be shared (INTx): a zero status is someone else's.
static SHARED: AtomicBool = AtomicBool::new(false);
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);
/// Index + 1 of the running card's model in `aq_nic::ids::MODELS`.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Interrupt from the card: read the status, clear what is set, wake the
/// network task.
pub fn on_interrupt() {
    let base = CARD.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    let r = Regs(base);
    let status = r.r32(ITR_ISR);
    if status == u32::MAX || (status == 0 && SHARED.load(Ordering::Relaxed)) {
        return;
    }
    if status != 0 {
        r.w32(ITR_ISCR, status);
    }
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    super::on_interrupt();
}

#[derive(Debug)]
pub enum AqError {
    NoCard,
    BadBar,
    MapFailed,
    /// The card answers all ones.
    Dead,
    /// A0 engineering silicon (the old `hw_atl_a0` path).
    A0Silicon,
    /// The flash holds no firmware (the boot ROM waits for the host).
    NoFirmware,
    /// The firmware did not do something in time; which step.
    Firmware(&'static str),
    UnknownFirmware(u32),
    NoMemory(DmaError),
}

impl core::fmt::Display for AqError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoCard => f.write_str("no Aquantia AQtion card on the bus"),
            Self::BadBar => f.write_str("BAR0 is not a memory window big enough for the registers"),
            Self::MapFailed => f.write_str("cannot map the register window"),
            Self::Dead => f.write_str("the card answers all ones"),
            Self::A0Silicon => f.write_str("A0 engineering silicon is not supported"),
            Self::NoFirmware => f.write_str("the card's flash holds no firmware (loading it from the host is not implemented)"),
            Self::Firmware(step) => write!(f, "the firmware did not answer: {step}"),
            Self::UnknownFirmware(v) => write!(f, "unknown firmware version {v:#010x}"),
            Self::NoMemory(err) => write!(f, "cannot allocate the rings: {err}"),
        }
    }
}

/// The register window.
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
    /// Replace a field (`aq_hw_write_reg_bit`).
    fn set(self, at: usize, mask: u32, value: u32) {
        let v = self.r32(at);
        self.w32(at, with_field(v, mask, value));
    }
    fn flush(self) {
        let _ = self.r32(FLUSH);
    }
    /// Wait for a condition at most `us` microseconds.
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

fn delay_ms(ms: u64) {
    delay_us(ms * 1000);
}

fn seed() -> u32 {
    let t = crate::time::uptime_ns();
    (t as u32) ^ ((t >> 29) as u32).rotate_left(13)
}

// ---------------------------------------------------------------------------
// A1: semaphores, MCP memory, reset, firmware
// ---------------------------------------------------------------------------

/// Take a hardware semaphore (reading 1 takes it), waiting at most `us`.
fn sem_take(r: Regs, n: usize, us: u64) -> bool {
    r.wait(us, |r| r.r32(cpu_sem(n)) == 1)
}

fn sem_give(r: Regs, n: usize) {
    r.w32(cpu_sem(n), 1);
}

/// Read `out.len()` dwords of MCP memory at `addr`
/// (`hw_atl_utils_fw_downld_dwords`).
fn mcp_read(r: Regs, rev: Revision, mut addr: u32, out: &mut [u32]) -> bool {
    if !sem_take(r, SEM_RAM, 10_000) {
        // A semaphore left taken by a crashed owner: give it back once.
        sem_give(r, SEM_RAM);
        if r.r32(cpu_sem(SEM_RAM)) != 1 {
            return false;
        }
    }
    r.w32(MIF_ADDR, addr);
    let mut ok = true;
    for word in out.iter_mut() {
        r.w32(MIF_CMD, MIF_CMD_READ);
        let done = if rev.b1_mailbox() {
            let at = addr;
            r.wait(1000, |r| r.r32(MIF_ADDR) != at)
        } else {
            r.wait(1000, |r| r.r32(MIF_CMD) & MIF_CMD_BUSY == 0)
        };
        ok &= done;
        *word = r.r32(MIF_VAL);
        addr = addr.wrapping_add(4);
    }
    sem_give(r, SEM_RAM);
    ok
}

/// The global software reset part common to both boot modes.
fn a1_global_reset(r: Regs, flb: bool) {
    r.set(RX_REG_RES_DSBL, REG_RES_DSBL, 0);
    r.set(TX_REG_RES_DSBL, REG_RES_DSBL, 0);
    let v = r.r32(MAC_PHY_CONTROL);
    r.w32(MAC_PHY_CONTROL, v & !MAC_PHY_MPI_RESET);
    let gsr = r.r32(GLB_SOFT_RES);
    r.w32(GLB_SOFT_RES, fw::soft_reset_word(gsr, flb));
}

fn a1_wait_version(r: Regs) -> Result<(), AqError> {
    if !r.wait(10_000_000, |r| r.r32(FW_VERSION) != 0) {
        return Err(AqError::Firmware("no version after the reset (FW kickstart failed)"));
    }
    // Old firmware needs a fixed pause after init (Linux).
    delay_ms(15);
    Ok(())
}

/// `hw_atl_utils_soft_reset_flb`.
fn a1_reset_flb(r: Regs) -> Result<(), AqError> {
    r.w32(MCP_CTRL, 0x40E1);
    delay_ms(50);
    // Clean up the SPI interface.
    let spi = r.r32(SPI_CTRL);
    r.w32(SPI_CTRL, spi | 0x10);
    let gsr = r.r32(GLB_SOFT_RES);
    r.w32(GLB_SOFT_RES, fw::soft_reset_word(gsr, true));
    // Kick-start the MAC.
    r.w32(MCP_CTRL, 0x80E0);
    r.w32(0x32A8, 0);
    r.w32(0x520, 1);
    // Reset SPI again (a burst may have been cut), then release it.
    let spi = r.r32(SPI_CTRL);
    r.w32(SPI_CTRL, spi | 0x10);
    delay_ms(10);
    r.w32(SPI_CTRL, spi & !0x10);
    r.w32(MCP_CTRL, 0x1_80E0);
    if !r.wait(10_000_000, |r| r.r32(MPI_DAISY_CHAIN_STATUS) & 0x10 != 0) {
        return Err(AqError::Firmware("MAC kick-start (flash boot)"));
    }
    // Firmware reset.
    r.w32(MCP_CTRL, 0x80E0);
    delay_ms(50);
    sem_give(r, 0);
    a1_global_reset(r, true);
    a1_wait_version(r)
}

/// `hw_atl_utils_soft_reset_rbl`.
fn a1_reset_rbl(r: Regs) -> Result<(), AqError> {
    r.w32(MCP_CTRL, 0x40E1);
    sem_give(r, 0);
    r.w32(0x32A8, 0);
    r.w32(MPI_BOOT_EXIT_CODE, fw::RBL_MARK);
    let spi = r.r32(SPI_CTRL);
    r.w32(SPI_CTRL, spi | 0x10);
    a1_global_reset(r, false);
    r.w32(MCP_CTRL, 0x40E0);
    let booted = r.wait(10_000_000, |r| fw::rbl_status(r.r32(MPI_BOOT_EXIT_CODE)) != fw::RblStatus::Waiting);
    match fw::rbl_status(r.r32(MPI_BOOT_EXIT_CODE)) {
        _ if !booted => return Err(AqError::Firmware("ROM boot loader restart")),
        fw::RblStatus::NoFirmware => return Err(AqError::NoFirmware),
        _ => {}
    }
    a1_wait_version(r)
}

/// `hw_atl_utils_soft_reset`. Returns whether the ROM loader booted.
fn a1_soft_reset(r: Regs) -> Result<bool, AqError> {
    let version = r.r32(FW_VERSION);
    let mut boot = fw::Boot::Unknown;
    for _ in 0..1000 {
        boot = fw::boot_mode(r.r32(MPI_DAISY_CHAIN_STATUS), r.r32(MPI_BOOT_EXIT_CODE));
        if boot != fw::Boot::Unknown {
            break;
        }
        delay_us(10);
    }
    if boot == fw::Boot::Unknown {
        return Err(AqError::Firmware("neither the ROM nor the flash loader started"));
    }
    if fw::ver_match(fw::FW_VER_1X, version) {
        // FW 1.x may come up in a power state (WOL): back to DEINIT first.
        let c = r.r32(MPI_CONTROL);
        r.w32(MPI_CONTROL, fw::fw1x_control_state(c, MpiState::Deinit));
        if !r.wait(10_000, |r| r.r32(MPI_STATE_OR_CONTROL2) & fw::MPI_STATE_MASK == MpiState::Deinit as u32) {
            kprintln!("  {TAG:<12}: FW 1.x did not report DEINIT before the reset");
        }
    } else if fw::ver_match(fw::FW_VER_4X, version) {
        // FW 4.x: hold both reset semaphores across the reset.
        let ms = u64::from(r.r32(MIF_RESET_TIMEOUT).min(3000));
        if ms != 0 {
            let a = sem_take(r, SEM_RESET1, ms * 1000);
            let b = sem_take(r, SEM_RESET2, ms * 1000);
            if !(a && b) {
                kprintln!("  {TAG:<12}: FW 4.x reset semaphores not granted in {ms} ms");
            }
        }
    }
    let rbl = boot == fw::Boot::Rbl;
    if rbl { a1_reset_rbl(r) } else { a1_reset_flb(r) }?;
    Ok(rbl)
}

/// The A1 firmware side of a running card.
#[derive(Clone, Copy)]
struct A1 {
    rev: Revision,
    iface: Iface,
    mbox: u32,
}

/// After the reset: which interface, mailbox address
/// (`hw_atl_utils_mpi_create` / `aq_fw2x_init`).
fn a1_firmware(r: Regs, rev: Revision) -> Result<A1, AqError> {
    let version = r.r32(FW_VERSION);
    let iface = fw::iface(version).ok_or(AqError::UnknownFirmware(version))?;
    if iface == Iface::Fw1x {
        // `hw_atl_utils_init_ucp`: FW 1.x wants 0x370 seeded.
        if r.r32(FW2X_STATE) == 0 {
            r.w32(FW2X_STATE, 0x0202_0202 | (0xFEFE_FEFE & seed()));
        }
        r.w32(scratch(25), 0);
    }
    let _ = r.wait(10_000, |r| r.r32(MPI_MBOX_ADDR) != 0);
    if !r.wait(100_000, |r| r.r32(MPI_RPC_ADDR) != 0) {
        kprintln!("  {TAG:<12}: the firmware published no RPC address (not needed here)");
    }
    let (major, minor, build) = fw::version_parts(version);
    kprintln!(
        "  {TAG:<12}: firmware {major}.{minor}.{build} ({} interface), mailbox at {:#x}",
        if iface == Iface::Fw1x { "FW 1.x" } else { "FW 2.x/3.x" },
        r.r32(MPI_MBOX_ADDR)
    );
    Ok(A1 { rev, iface, mbox: r.r32(MPI_MBOX_ADDR) })
}

/// Factory address from the efuse (`hw_atl_utils_get_mac_permanent`,
/// `aq_fw2x_get_mac_permanent`).
fn a1_mac(r: Regs, a1: A1) -> Option<[u8; 6]> {
    let efuse = r.r32(if a1.iface == Iface::Fw1x { FW2X_STATE2 } else { FW2X_EFUSE_ADDR });
    if efuse == 0 {
        return None;
    }
    let mut words = [0u32; 2];
    if !mcp_read(r, a1.rev, fw::efuse_mac_address(efuse), &mut words) {
        return None;
    }
    let mac = fw::mac_from_efuse(words[0], words[1]);
    fw::mac_valid(&mac).then_some(mac)
}

/// `set_state(MPI_RESET)` after the reset: FW 1.x waits for its mailbox
/// transaction to move; FW 2.x has nothing to do.
fn a1_mpi_reset(r: Regs, a1: A1) {
    if a1.iface != Iface::Fw1x || a1.mbox == 0 {
        return;
    }
    let tid = |r: Regs| {
        let mut header = [0u32; 3];
        mcp_read(r, a1.rev, a1.mbox, &mut header).then_some(header[1])
    };
    if let Some(first) = tid(r) {
        // Polled every millisecond for 100 ms, as Linux.
        let moved = (0..100).any(|_| {
            delay_ms(1);
            tid(r).is_some_and(|t| t != first)
        });
        if !moved {
            kprintln!("  {TAG:<12}: FW 1.x mailbox did not move after the reset");
        }
    }
    let c = r.r32(MPI_CONTROL);
    r.w32(MPI_CONTROL, fw::fw1x_control_state(c, MpiState::Reset));
}

/// Ask the firmware for a link at `rates` (`set_link_speed` +
/// `set_state(MPI_INIT)`).
fn a1_link_up(r: Regs, a1: A1, rates: u32) {
    match a1.iface {
        Iface::Fw2x => {
            r.w32(MPI_CONTROL, fw::fw2x_rates(rates));
            let c2 = r.r32(MPI_STATE_OR_CONTROL2);
            r.w32(MPI_STATE_OR_CONTROL2, fw::fw2x_control2_init(c2));
        }
        Iface::Fw1x => {
            let c = r.r32(MPI_CONTROL);
            r.w32(MPI_CONTROL, fw::fw1x_control_speed(c, rates));
            let c = r.r32(MPI_CONTROL);
            r.w32(MPI_CONTROL, fw::fw1x_control_state(c, MpiState::Init));
        }
    }
}

// ---------------------------------------------------------------------------
// A2: boot and the shared buffers
// ---------------------------------------------------------------------------

fn a2_in_read(r: Regs, offset: usize) -> u32 {
    r.r32(a2_in(offset))
}

fn a2_in_write(r: Regs, offset: usize, v: u32) {
    r.w32(a2_in(offset), v);
}

/// Tell the firmware the IN buffer changed and wait until it read it
/// (`hw_atl2_shared_buffer_finish_ack`).
fn a2_finish(r: Regs, us: u64) -> bool {
    r.set(A2_HOST_FINISHED_WRITE, 1, 1);
    r.wait(us, |r| r.r32(A2_MCP_FINISHED_READ) & 1 == 0)
}

/// Read OUT dwords under the transaction counter
/// (`hw_atl2_shared_buffer_read_block`).
fn a2_out_read(r: Regs, offset: usize, out: &mut [u32]) -> bool {
    for _ in 0..1000 {
        let before = r.r32(a2_out(a2::OUT_TRANSACTION_ID));
        if !a2::transaction_stable(before) {
            delay_ms(1);
            continue;
        }
        for (i, word) in out.iter_mut().enumerate() {
            *word = r.r32(a2_out(offset + i * 4));
        }
        let after = r.r32(a2_out(a2::OUT_TRANSACTION_ID));
        if a2::block_read_good(before, after) {
            return true;
        }
    }
    false
}

/// `hw_atl2_utils_soft_reset`: reboot the firmware and wait for it.
fn a2_soft_reset(r: Regs) -> Result<(), AqError> {
    r.w32(A2_HOST_REQ_INT_CLR, 1);
    r.w32(A2_BOOT_REG, a2::BOOT_REQ_REBOOT);
    let state = |r: Regs| a2::boot_state(r.r32(A2_BOOT_REG), r.r32(A2_HOST_REQ_INT));
    if !r.wait(200_000, |r| state(r) != a2::BootState::NotStarted) {
        return Err(AqError::Firmware("A2 boot code did not start"));
    }
    if !r.wait(2_000_000, |r| !matches!(state(r), a2::BootState::NotStarted | a2::BootState::Running)) {
        return Err(AqError::Firmware("A2 firmware restart timed out"));
    }
    match state(r) {
        a2::BootState::Failed => Err(AqError::Firmware("A2 firmware restart failed")),
        a2::BootState::HostLoad => Err(AqError::NoFirmware),
        _ => Ok(()),
    }
}

/// `aq_a2_fw_init`: host mode ACTIVE, MTU.
fn a2_fw_init(r: Regs) -> Result<(), AqError> {
    let control = a2_in_read(r, a2::IN_LINK_CONTROL);
    a2_in_write(r, a2::IN_LINK_CONTROL, a2::link_control_mode(control, a2::HOST_MODE_ACTIVE));
    a2_in_write(r, a2::IN_MTU, a2::MTU_JUMBO);
    if a2_finish(r, 5_000_000) { Ok(()) } else { Err(AqError::Firmware("A2 host mode ACTIVE not acknowledged")) }
}

fn a2_mac(r: Regs) -> Option<[u8; 6]> {
    let lo = a2_in_read(r, a2::IN_MAC_ADDRESS).to_le_bytes();
    let hi = a2_in_read(r, a2::IN_MAC_ADDRESS + 4).to_le_bytes();
    let mac = [lo[0], lo[1], lo[2], lo[3], hi[0], hi[1]];
    fw::mac_valid(&mac).then_some(mac)
}

fn a2_link_up(r: Regs, rates: u32) -> bool {
    let options = a2_in_read(r, a2::IN_LINK_OPTIONS);
    a2_in_write(r, a2::IN_LINK_OPTIONS, a2::link_options_up(options, rates));
    a2_finish(r, 100_000)
}

/// One ART record under its semaphore (`hw_atl2_act_rslvr_table_set`).
fn a2_art(r: Regs, rec: a2::ArtRecord) -> bool {
    if !sem_take(r, SEM_ACT_RSLVR, 10_000) {
        return false;
    }
    r.w32(a2_art_tag(rec.slot), rec.tag);
    r.w32(a2_art_mask(rec.slot), rec.mask);
    r.w32(a2_art_action(rec.slot), rec.action);
    sem_give(r, SEM_ACT_RSLVR);
    true
}

// ---------------------------------------------------------------------------
// Link
// ---------------------------------------------------------------------------

/// Link speed in Mbit/s as the firmware reports it, 0 = down; `None` when
/// the FW 1.x word is in transition.
fn link_mbps(r: Regs, generation: Gen, iface: Option<Iface>) -> Option<u32> {
    match (generation, iface) {
        (Gen::A2, _) => Some(a2::link_status(r.r32(a2_out(a2::OUT_LINK_STATUS))).mbps),
        (Gen::A1, Some(Iface::Fw1x)) => fw::fw1x_link_mbps(r.r32(MPI_STATE_OR_CONTROL2)),
        (Gen::A1, _) => Some(fw::fw2x_link_mbps(r.r32(FW2X_STATE))),
    }
}

fn describe(mbps: u32) -> alloc::string::String {
    if mbps == 0 { alloc::string::String::from("down") } else { alloc::format!("{mbps}M, full duplex") }
}

fn describe_rates(rates: u32) -> alloc::string::String {
    let mut out = alloc::string::String::new();
    for (bit, name) in [(fw::RATE_10G, "10G"), (fw::RATE_5G, "5G"), (fw::RATE_2G5, "2.5G"), (fw::RATE_1G, "1G"), (fw::RATE_100M, "100M"), (fw::RATE_10M, "10M")] {
        if rates & bit != 0 {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(name);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The card
// ---------------------------------------------------------------------------

pub struct Atlantic {
    regs: Regs,
    model: &'static Model,
    iface: Option<Iface>,
    device: Device,
    rx_ring: DmaBuffer,
    tx_ring: DmaBuffer,
    rx_pool: DmaBuffer,
    tx_pool: DmaBuffer,
    rx_count: usize,
    rx_next: usize,
    tx_next: usize,
    /// Pieces of an over-long frame are being thrown away until its end.
    discarding: bool,
    interrupts: bool,
    link_mbps: u32,
    link_checked_ns: u64,
    drops_told: u32,
    mac: [u8; 6],
    stats: Stats,
}

// SAFETY: as `intel_gbe`: only its own DMA buffers and register window,
// used under the interface lock.
unsafe impl Send for Atlantic {}

impl Atlantic {
    /// Find a card and start it.
    ///
    /// # Safety
    ///
    /// The kernel runs on its own page tables, `root` is the live PCI bus.
    pub unsafe fn probe(root: &pci::Root) -> Result<Self, AqError> {
        // SAFETY: contract of the function.
        let (device, model) = unsafe { find(root) }.ok_or(AqError::NoCard)?;
        let window = if model.generation == Gen::A2 { WINDOW_A2 } else { WINDOW_A1 };
        let bar = device.memory_bar(0).ok_or(AqError::BadBar)?;
        let bar_size = device.memory_bar_size(0);
        if bar_size.is_some_and(|size| (size as usize) < window) {
            return Err(AqError::BadBar);
        }
        // SAFETY: the card does not know any ring address yet.
        unsafe { device.enable_bus_master() };
        // SAFETY: contract of the function.
        let r = unsafe { map_window(bar, window) }?;
        let mif = r.r32(GLB_MIF_ID);
        if mif == u32::MAX {
            return Err(AqError::Dead);
        }
        kprintln!(
            "  {TAG:<12}: {} at {} 1d6a:{:04x} ({}{}), BAR0 {} KiB",
            model.chip,
            device.address,
            device.device,
            if model.generation == Gen::A2 { "A2 Antigua" } else { "A1 Atlantic, silicon " },
            if model.generation == Gen::A2 { "" } else { fw::revision(mif).name() },
            bar_size.map_or(0, |s| s / 1024)
        );

        // Interrupts closed and cleared until `enable_interrupts`.
        r.w32(ITR_IMCR, u32::MAX);
        r.w32(ITR_ISCR, u32::MAX);

        let rates = fw::rates_for(model);
        let (iface, mac) = match model.generation {
            Gen::A1 => {
                let rev = fw::revision(mif);
                if rev == Revision::A0 {
                    return Err(AqError::A0Silicon);
                }
                let rbl = a1_soft_reset(r)?;
                kprintln!("  {TAG:<12}: reset done, firmware booted by the {}", if rbl { "ROM loader (RBL)" } else { "flash loader (FLB)" });
                let a1 = a1_firmware(r, rev)?;
                let mac = a1_mac(r, a1);
                a1_mpi_reset(r, a1);
                (Some(a1.iface), mac)
            }
            Gen::A2 => {
                a2_soft_reset(r)?;
                a2_fw_init(r)?;
                let mut bundle = [0u32; 1];
                if a2_out_read(r, a2::OUT_VERSION_BUNDLE, &mut bundle) {
                    let (major, minor, build) = fw::version_parts(a2::fw_version(bundle[0]));
                    kprintln!("  {TAG:<12}: A2 firmware {major}.{minor}.{build} rebooted, host mode active");
                } else {
                    kprintln!("  {TAG:<12}: A2 firmware rebooted; its version is not readable (transaction counter)");
                }
                (None, a2_mac(r))
            }
        };
        let mac = mac.unwrap_or_else(|| {
            let s = seed().to_le_bytes();
            kprintln!("  {TAG:<12}: no factory address in the firmware, using a local one");
            [0x02, 0x17, s[0], s[1], s[2], s[3]]
        });

        let rx_ring = dma::alloc(RX_RING * desc::DESC_SIZE).map_err(AqError::NoMemory)?;
        let tx_ring = dma::alloc(TX_RING * desc::DESC_SIZE).map_err(AqError::NoMemory)?;
        let (rx_pool, rx_count) = match dma::alloc(RX_RING * BUFFER) {
            Ok(pool) => (pool, RX_RING),
            Err(_) => (dma::alloc(RX_RING_SMALL * BUFFER).map_err(AqError::NoMemory)?, RX_RING_SMALL),
        };
        let tx_pool = dma::alloc(TX_RING * BUFFER).map_err(AqError::NoMemory)?;
        rx_ring.zero();
        tx_ring.zero();

        let mut card = Self {
            regs: r,
            model,
            iface,
            device,
            rx_ring,
            tx_ring,
            rx_pool,
            tx_pool,
            rx_count,
            rx_next: 0,
            tx_next: 0,
            discarding: false,
            interrupts: false,
            link_mbps: 0,
            link_checked_ns: 0,
            drops_told: r.r32(RX_DMA_DROP_COUNT),
            mac,
            stats: Stats::default(),
        };
        card.hw_init(rates)?;
        card.rings_init();
        card.start();
        RUNNING.store(ids::MODELS.iter().position(|m| m.device == model.device).map_or(0, |i| i + 1), Ordering::Relaxed);

        // SAFETY: the window is mapped, the card is running.
        card.interrupts = unsafe { card.enable_interrupts() };
        card.link_mbps = link_mbps(r, model.generation, iface).unwrap_or(0);
        kprintln!(
            "  {TAG:<12}: started, address {}, link {}, rates asked {}, {} receive descriptors",
            super::eth::Display(mac),
            describe(card.link_mbps),
            describe_rates(rates),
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
        link_mbps(self.regs, self.model.generation, self.iface).is_some_and(|m| m != 0)
    }

    /// `hw_atl_b0_hw_init` / `hw_atl2_hw_init` for one queue and one TC.
    fn hw_init(&self, rates: u32) -> Result<(), AqError> {
        let r = self.regs;
        let generation = self.model.generation;
        let a2 = generation == Gen::A2;
        let mut art_base = 0;
        if a2 {
            let mut caps = [0u32; a2::FILTER_CAPS_DWORDS];
            if !a2_out_read(r, a2::OUT_FILTER_CAPS, &mut caps) {
                return Err(AqError::Firmware("A2 filter caps not readable"));
            }
            art_base = a2::art_base(caps[2]);
        }

        // Transmit path (`hw_atl_b0_hw_init_tx_path`): 8-TC mode, write-back
        // interrupts (moderation replaces them in `start`), DCA off, SCP
        // insertion on.
        r.set(TPB_CTRL, TPB_TX_TC_MODE, 0);
        r.set(TDM_INT_CTRL, TDM_INT_DESC_WRB_EN, 1);
        if !a2 {
            r.w32(TPO2_MISC, 0x0001_0000);
        }
        r.w32(TDM_DCA_CTRL, r.r32(TDM_DCA_CTRL) & !0x8000_000F);
        r.set(TPB_CTRL, TPB_SCP_INS_EN, 1);
        if a2 {
            r.set(TPB_CTRL, A2_TPB_CLK_GATE_EN, 0);
        }

        // Receive path (`hw_atl_b0_hw_init_rx_path`).
        r.set(RPB_CTRL, RPB_RX_TC_MODE, 0);
        r.set(RPB_CTRL, RPB_RX_FC_MODE, 1);
        r.w32(RPF_RSS_CONTROL1, 0);
        let filters = if a2 { A2_UC_FILTERS } else { A1_UC_FILTERS };
        for i in (0..filters).rev() {
            r.set(rpf_l2uc_msw(i), RPF_L2UC_EN, u32::from(i == 0));
            r.set(rpf_l2uc_msw(i), RPF_L2UC_ACT, 1);
        }
        r.w32(RPF_MC_MASK, 0);
        r.w32(RPF_MC_FILTER0, RPF_MC_ANY_TO_HOST);
        r.w32(RPF_VLAN_TPID, (0x88A8 << 16) | 0x8100);
        r.set(RPF_VLAN_MODE, RPF_VLAN_PROMISC, 1);
        r.set(RPF_VLAN_MODE, RPF_VLAN_ACCEPT_UNTAGGED, 1);
        r.set(RPF_VLAN_MODE, RPF_VLAN_UNTAGGED_ACT, 1);
        if a2 {
            // `hw_atl2_hw_init_new_rx_filters`.
            r.set(A2_RPF_REC_TAB_EN, 0xFFFF, 0xFFFF);
            r.set(rpf_l2uc_msw(0), A2_RPF_L2UC_TAG, a2::TAG_BASE_UC);
            r.set(A2_RPF_L2_BC_TAG, 0x3F, a2::TAG_BASE_UC);
            let mut ok = true;
            for rec in a2::art_records(art_base) {
                ok &= a2_art(r, rec);
            }
            if !ok {
                kprintln!("  {TAG:<12}: the action resolver semaphore was busy; some receive rules not written");
            }
        }
        r.set(RDM_INT_CTRL, RDM_INT_DESC_WRB_EN, 1);
        if !a2 {
            r.w32(RPF2_MISC, 0x000F_0000);
        }
        r.set(RPF_L2BC, RPF_L2BC_ACT, 1);
        r.set(RPF_L2BC, RPF_L2BC_THRESH, 0xFFFF & (u32::MAX / 256));
        r.w32(RDM_DCA_CTRL, r.r32(RDM_DCA_CTRL) & !0x8000_000F);

        // Our address in unicast filter 0 (`hw_atl_b0_hw_mac_addr_set`).
        let (low, high) = init::mac_filter_words(&self.mac);
        r.set(rpf_l2uc_msw(0), RPF_L2UC_EN, 0);
        r.w32(rpf_l2uc_lsw(0), low);
        r.set(rpf_l2uc_msw(0), RPF_L2UC_MSW_ADDR, high);
        r.set(rpf_l2uc_msw(0), RPF_L2UC_EN, 1);

        // The link: rates, link-drop off, pause.
        match self.iface {
            Some(iface) => a1_link_up(r, A1 { rev: fw::revision(r.r32(GLB_MIF_ID)), iface, mbox: 0 }, rates),
            None => {
                if !a2_link_up(r, rates) {
                    kprintln!("  {TAG:<12}: the A2 firmware did not acknowledge the link request");
                }
            }
        }

        // One traffic class with the whole packet buffer (`hw_qos_set`).
        r.set(TPS_DESC_RATE, 1 << 31, 0);
        r.set(TPS_DESC_RATE, 0x7FF, 0xA);
        r.set(TPS_DESC_VM_ARB, 1, 0);
        let (tx_kib, rx_kib) = init::buffers_kib(generation);
        let (hi, lo) = init::thresholds(tx_kib);
        r.set(tpb_buf_size(0), 0xFF, tx_kib);
        r.set(tpb_thresh(0), TPB_HI_THRESH, hi);
        r.set(tpb_thresh(0), TPB_LO_THRESH, lo);
        let (hi, lo) = init::thresholds(rx_kib);
        r.set(rpb_buf_size(0), 0x1FF, rx_kib);
        r.set(rpb_thresh(0), RPB_HI_THRESH, hi);
        r.set(rpb_thresh(0), RPB_LO_THRESH, lo);
        r.set(rpb_thresh(0), RPB_XOFF_EN, 1);
        r.w32(RPF_UP_TC_MAP, 0);
        if a2 {
            r.set(TPB_CTRL, A2_TPB_TC_Q_RAND_MAP_EN, 1);
            for reg in 0..4 {
                r.w32(a2_rx_q_tc_map(reg * 8), a2::rx_q_tc_map(reg));
            }
            for reg in 0..8 {
                r.w32(a2_tx_q_tc_map(reg * 4), a2::tx_q_tc_map(reg));
            }
            r.set(A2_RPF_NEW_EN, A2_RPF_NEW_EN_BIT, 1);
        } else {
            // DMA read requests at most 2 KiB; transmit DMA total limit
            // (B0 cannot take more than 8K - MRRS in flight).
            let c6 = r.r32(PCI_CONTROL6);
            r.w32(PCI_CONTROL6, init::pci_control6(c6));
            r.w32(TX_DMA_TOTAL_REQ_LIMIT, 24);
        }

        // Interrupts: mode set in `enable_interrupts`; no auto-masking; the
        // error causes to vector 8 as Linux (never unmasked here).
        r.w32(INTR_GLB_CTL, init::igcr(IrqMode::None));
        r.w32(ITR_IAMR, 0);
        r.w32(gen_intr_map(0), init::GEN_MAP0_ERRORS);
        // No LRO.
        r.w32(RPO_LRO_EN, 0);
        r.w32(ITR_RSC_EN, 0);
        r.flush();
        Ok(())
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

    /// `hw_atl_b0_hw_ring_rx_init`, `_tx_init`, `_rx_fill`.
    fn rings_init(&self) {
        let r = self.regs;
        let rx = rx_ring(0);
        let base = self.rx_ring.phys().as_u64();
        r.set(rx + RING_CTRL, RING_EN, 0);
        r.set(rx + RING_CTRL, RX_RING_HDR_SPLIT, 0);
        r.w32(rx + RING_BASE_LO, base as u32);
        r.w32(rx + RING_BASE_HI, (base >> 32) as u32);
        r.set(rx + RING_CTRL, RING_LEN, desc::ring_len_field(self.rx_count));
        r.set(rx + RX_RING_BUF_SIZE, RX_BUF_DATA, (BUFFER / 1024) as u32);
        r.set(rx + RX_RING_BUF_SIZE, RX_BUF_HDR, 0);
        r.set(rx + RING_CTRL, RX_RING_VLAN_STRIP, 0);
        r.w32(rdm_dca(0), 0);

        let tx = tx_ring(0);
        let base = self.tx_ring.phys().as_u64();
        r.w32(tx + RING_BASE_LO, base as u32);
        r.w32(tx + RING_BASE_HI, (base >> 32) as u32);
        r.set(tx + RING_CTRL, RING_LEN, desc::ring_len_field(TX_RING));
        r.w32(tx + TX_RING_TAIL, 0);
        r.set(tx + TX_RING_WRB_THRESH, 0x7F00, 0);
        r.w32(tdm_dca(0), 0);

        // Ring 0 receive and transmit on the vector, ring 1 unmapped.
        r.w32(ITR_IMR_RING01, init::ring0_irq_map(VECTOR));

        for index in 0..self.rx_count {
            self.give_rx(index);
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        // One slot stays back so that a full ring is not an empty one.
        r.w32(rx + RX_RING_TAIL, (self.rx_count - 1) as u32);
    }

    /// Packet filter, ring enables, buffers on, moderation (`aq_nic_start`).
    fn start(&self) {
        let r = self.regs;
        // Not promiscuous; VLAN promiscuous; all multicast (mDNS, LLMNR, SSDP
        // and the SMB discovery); broadcast.
        r.set(RPF_L2BC, RPF_L2_PROMISC, 0);
        r.set(RPF_VLAN_MODE, RPF_VLAN_PROMISC, 1);
        r.set(RPF_MC_FILTER0, RPF_MC_EN, 1);
        r.set(RPF_MC_MASK, RPF_MC_ACCEPT_ALL, 1);
        r.set(RPF_L2BC, RPF_L2BC_EN, 1);

        r.set(tx_ring(0) + RING_CTRL, RING_EN, 1);
        r.set(rx_ring(0) + RING_CTRL, RING_EN, 1);
        r.set(TPB_CTRL, TPB_TX_BUF_EN, 1);
        r.set(RPB_CTRL, RPB_RX_BUF_EN, 1);

        // Moderation instead of an interrupt per descriptor: 32–128 µs.
        r.set(TDM_INT_CTRL, TDM_INT_DESC_WRB_EN, 0);
        r.set(TDM_INT_CTRL, TDM_INT_MOD_EN, 1);
        r.set(RDM_INT_CTRL, RDM_INT_DESC_WRB_EN, 0);
        r.set(RDM_INT_CTRL, RDM_INT_RIM_EN, 1);
        let itr = init::moderation(32, 128);
        for q in 0..32 {
            r.w32(rx_intr_moderation(q), itr);
            if self.model.generation == Gen::A2 {
                r.w32(tx_ring(q) + A2_TX_RING_MODERATION, itr);
            } else {
                r.w32(a1_tx_intr_moderation(q), itr);
            }
        }
        r.flush();
    }

    /// MSI, else MSI-X vector 0, else INTx, else polling.
    ///
    /// # Safety
    ///
    /// The window is mapped, the card is running.
    unsafe fn enable_interrupts(&self) -> bool {
        let r = self.regs;
        let device = &self.device;
        let msi = device.msi();
        let msix = if msi.is_none() { device.msix() } else { None };
        if msi.is_none() && msix.is_none() {
            CARD.store(r.0, Ordering::Relaxed);
            SHARED.store(true, Ordering::Relaxed);
            let Some(gsi) = crate::irq::routing::request(device, on_interrupt) else {
                CARD.store(0, Ordering::Relaxed);
                kprintln!("  {TAG:<12}: no MSI and no known interrupt line; frames will be polled for");
                return false;
            };
            r.w32(INTR_GLB_CTL, init::igcr(IrqMode::Intx));
            r.w32(ITR_ISCR, u32::MAX);
            r.w32(ITR_IMSR, 1 << VECTOR);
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
        SHARED.store(false, Ordering::Relaxed);
        let kind = if let Some(msi) = &msi {
            // SAFETY: contract of the function; the handler is installed.
            unsafe { device.set_msi_vector(msi, address, data) };
            r.w32(INTR_GLB_CTL, init::igcr(IrqMode::Msi));
            "MSI"
        } else if let Some(x) = &msix {
            // SAFETY: the table is mapped, vector 0 exists, handler installed.
            unsafe { device.set_msix_vector(x, table, VECTOR as usize, address, data) };
            r.w32(INTR_GLB_CTL, init::igcr(IrqMode::Msix));
            "MSI-X"
        } else {
            unreachable!()
        };
        r.w32(ITR_ISCR, u32::MAX);
        r.w32(ITR_IMSR, 1 << VECTOR);
        r.flush();
        kprintln!("  {TAG:<12}: {kind} -> {address:#018x} data {data:#x}, frames arrive by interrupt");
        true
    }

    /// The ring is empty: clear causes when polled, report DMA drops and
    /// link changes.
    fn idle_housekeeping(&mut self) {
        let r = self.regs;
        if !self.interrupts {
            let status = r.r32(ITR_ISR);
            if status != 0 && status != u32::MAX {
                r.w32(ITR_ISCR, status);
            }
        }
        let now_ns = crate::time::uptime_ns();
        if now_ns.saturating_sub(self.link_checked_ns) < 500_000_000 {
            return;
        }
        self.link_checked_ns = now_ns;
        let drops = r.r32(RX_DMA_DROP_COUNT);
        let new = drops.wrapping_sub(self.drops_told);
        if new != 0 && new != u32::MAX {
            self.drops_told = drops;
            self.stats.rx_dropped += u64::from(new);
            kprintln!(
                "  {TAG:<12}: the card dropped {new} frame(s) for want of receive descriptors ({} descriptors, {}, {} interrupts)",
                self.rx_count,
                if self.interrupts { "interrupts" } else { "polled" },
                INTERRUPTS.load(Ordering::Relaxed)
            );
        }
        if let Some(mbps) = link_mbps(r, self.model.generation, self.iface) {
            if mbps != self.link_mbps {
                self.link_mbps = mbps;
                kprintln!("  {TAG:<12}: link {}", describe(mbps));
            }
        }
    }
}

impl Card for Atlantic {
    fn name(&self) -> &'static str {
        TAG
    }

    fn link(&self) -> Option<(bool, u32)> {
        let mbps = link_mbps(self.regs, self.model.generation, self.iface).unwrap_or(self.link_mbps);
        Some((mbps != 0, mbps))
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
        let r = self.regs;
        let tx = tx_ring(0);
        let head = r.r32(tx + TX_RING_HEAD);
        if head == u32::MAX {
            self.stats.tx_dropped += 1;
            return Err(CardError::Stopped);
        }
        let head = (head & RING_HEAD) as usize % TX_RING;
        if desc::tx_free(head, self.tx_next, TX_RING) == 0 {
            self.stats.tx_dropped += 1;
            return Err(CardError::Busy);
        }
        let index = self.tx_next;
        let len = frame.len().max(desc::MIN_FRAME);
        // SAFETY: the pool holds `TX_RING * BUFFER` bytes; the length is checked.
        unsafe {
            let buffer = self.tx_pool.as_ptr::<u8>().add(index * BUFFER);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len());
            // Short frames padded with zeros (the MAC is not asked to pad).
            core::ptr::write_bytes(buffer.add(frame.len()), 0, len - frame.len());
        }
        let phys = self.tx_pool.phys().as_u64() + (index * BUFFER) as u64;
        let [lo, hi] = desc::tx_frame(phys, len);
        let d = Self::desc(&self.tx_ring, index);
        // SAFETY: the descriptor is inside the ring; the card reads it only
        // after the tail moves.
        unsafe {
            d.write_volatile(lo);
            d.add(1).write_volatile(hi);
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        self.tx_next = desc::next(index, TX_RING);
        r.w32(tx + TX_RING_TAIL, self.tx_next as u32);
        self.stats.tx_frames += 1;
        self.stats.tx_bytes += frame.len() as u64;
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        // At most one turn of the ring of bad or partial frames per call.
        for _ in 0..self.rx_count {
            let index = self.rx_next;
            let d = Self::desc(&self.rx_ring, index);
            // SAFETY: the descriptor is inside the ring.
            let (w0, w1) = unsafe { (d.read_volatile(), d.add(1).read_volatile()) };
            let rx = desc::rx_status(w0, w1, FRAME_MAX);
            if rx == Rx::Empty {
                self.idle_housekeeping();
                return None;
            }
            core::sync::atomic::fence(Ordering::SeqCst);
            let taken = match rx {
                Rx::Frame(length) if !self.discarding => {
                    // SAFETY: the buffer is allocated, the length checked.
                    unsafe {
                        let buffer = self.rx_pool.as_ptr::<u8>().add(index * BUFFER);
                        core::ptr::copy_nonoverlapping(buffer, frame.as_mut_ptr(), length);
                    }
                    self.stats.rx_frames += 1;
                    self.stats.rx_bytes += length as u64;
                    Some(length)
                }
                Rx::Piece => {
                    if !self.discarding {
                        self.stats.rx_dropped += 1;
                    }
                    self.discarding = true;
                    None
                }
                Rx::Frame(_) => {
                    // The last piece of an over-long frame.
                    self.discarding = false;
                    None
                }
                _ => {
                    if self.discarding {
                        self.discarding = false;
                    } else {
                        self.stats.rx_dropped += 1;
                    }
                    None
                }
            };
            self.give_rx(index);
            core::sync::atomic::fence(Ordering::SeqCst);
            self.rx_next = desc::next(index, self.rx_count);
            self.regs.w32(rx_ring(0) + RX_RING_TAIL, index as u32);
            if taken.is_some() {
                return taken;
            }
        }
        None
    }

    fn stats(&self) -> Stats {
        self.stats
    }
}

// ---------------------------------------------------------------------------
// Bus
// ---------------------------------------------------------------------------

/// The first Aquantia card on the bus.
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

/// Map the register window.
///
/// # Safety
///
/// The kernel runs on its own page tables.
unsafe fn map_window(phys: PhysAddr, size: usize) -> Result<Regs, AqError> {
    let virt: VirtAddr = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: contract of the function; device registers need `DEVICE`.
    unsafe { crate::arch::map_active(virt, phys, size, flags) }.map_err(|_| AqError::MapFailed)?;
    Ok(Regs(virt.as_usize()))
}

/// Find an Aquantia card and bring it up for the network stack. `None` when
/// there is none or it did not come up (said in the log).
///
/// # Safety
///
/// The kernel runs on its own page tables, `root` is the live PCI bus.
pub unsafe fn probe_card(root: &pci::Root) -> Option<alloc::boxed::Box<dyn Card>> {
    // SAFETY: contract of the function.
    match unsafe { Atlantic::probe(root) } {
        Ok(card) => {
            crate::devices::claim(card.address(), TAG);
            if !card.link_up() {
                kprintln!("  network     : atlantic 1d6a:{:04x}: no link on the wire yet", card.device_id());
            }
            Some(alloc::boxed::Box::new(card))
        }
        Err(AqError::NoCard) => None,
        Err(err) => {
            kprintln!("  network     : the Aquantia card did not come up: {err}");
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
        0 => Some("Marvell AQtion Network Adapter"),
        i => ids::MODELS.get(i - 1).map(|m| m.product),
    }
}
