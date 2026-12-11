//! Gen2 PCIe transport of Intel Wi-Fi (22000 and AX210 families): register
//! access, memory the card reads and writes, the command queue, the receive
//! queue, booting the firmware from the context info, the alive handshake.
//!
//! Linux names in the comments (`pcie/trans-gen2.c`, `pcie/ctxt-info*.c`,
//! `pcie/rx.c`, `pcie/tx-gen2.c`). Numbers and layouts live in the host-tested
//! crate `iwlwifi`.
//!
//! # Memory
//!
//! Everything the card touches is physically contiguous memory from the frame
//! allocator, used through the direct map — as the NVIDIA GSP driver does.
//! On x86-64 PCIe reads and writes snoop the caches (the RX DMA of these cards
//! is configured snooping), so no uncached alias is needed; the driver is
//! probed on x86-64 only. The firmware image (~1.5 MiB) is copied in for the
//! boot and freed after `ALIVE`; the paging blocks (~0.7 MiB) stay for the life
//! of the firmware.
//!
//! # No interrupts
//!
//! The card's interrupts stay masked (`CSR_INT_MASK` 0, PCI INTx disabled):
//! the Wi-Fi task polls the receive status word, which the card writes by
//! DMA whatever the interrupt setting. The firmware answers commands within
//! a millisecond; frames wait at most one turn of the task.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use iwlwifi::cmd;
use iwlwifi::ctxt;
use iwlwifi::queue::{self, RxRing};
use iwlwifi::regs::*;

use super::{Card, log};
use crate::mm::{PAGE_SIZE, PhysAddr};

// ---------------------------------------------------------------------------
// Memory the card reads and writes
// ---------------------------------------------------------------------------

/// Physically contiguous, zeroed, owned memory. Freed on drop.
pub(super) struct Mem {
    pub phys: u64,
    ptr: *mut u8,
    pub len: usize,
    pages: usize,
}

// SAFETY: the pages belong to this value; the driver is used by one task.
unsafe impl Send for Mem {}

impl Mem {
    pub fn new(bytes: usize) -> Result<Self, &'static str> {
        let pages = bytes.div_ceil(PAGE_SIZE).max(1);
        let phys = crate::mm::frame::with(|f| f.allocate_contiguous(pages))
            .flatten()
            .ok_or("no contiguous memory for the Wi-Fi card")?;
        let ptr = phys.to_direct_map().as_usize() as *mut u8;
        let mem = Self { phys: phys.as_u64(), ptr, len: pages * PAGE_SIZE, pages };
        mem.bytes().fill(0);
        Ok(mem)
    }

    /// Memory holding `data` (zero-padded to whole pages).
    pub fn with(data: &[u8]) -> Result<Self, &'static str> {
        let mem = Self::new(data.len())?;
        mem.bytes()[..data.len()].copy_from_slice(data);
        Ok(mem)
    }

    #[allow(clippy::mut_from_ref)]
    pub fn bytes(&self) -> &mut [u8] {
        // SAFETY: the pages are ours for the life of `self`.
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    pub fn w16(&self, at: usize, v: u16) {
        // SAFETY: inside the block (callers index within `len`); shared with
        // the card, so volatile.
        unsafe { (self.ptr.add(at) as *mut u16).write_volatile(v) }
    }

    pub fn w64(&self, at: usize, v: u64) {
        // SAFETY: see `w16`.
        unsafe { (self.ptr.add(at) as *mut u64).write_volatile(v) }
    }

}

impl Drop for Mem {
    fn drop(&mut self) {
        let (base, pages) = (PhysAddr(self.phys), self.pages);
        // SAFETY: allocated by `allocate_contiguous` of the same pool with
        // this count; the card no longer uses it (the caller's order).
        crate::mm::frame::with(|f| unsafe { f.free_contiguous(base, pages) });
    }
}

// ---------------------------------------------------------------------------
// Registers
// ---------------------------------------------------------------------------

/// The register window (BAR0).
#[derive(Clone, Copy)]
pub(super) struct Regs(pub usize);

impl Regs {
    pub fn r32(self, at: usize) -> u32 {
        // SAFETY: the offset is inside the mapped BAR (8 KiB and more).
        unsafe { ((self.0 + at) as *const u32).read_volatile() }
    }
    pub fn w32(self, at: usize, v: u32) {
        // SAFETY: see `r32`.
        unsafe { ((self.0 + at) as *mut u32).write_volatile(v) }
    }
    pub fn set(self, at: usize, bits: u32) {
        self.w32(at, self.r32(at) | bits);
    }
    pub fn clear(self, at: usize, bits: u32) {
        self.w32(at, self.r32(at) & !bits);
    }
    pub fn w64(self, at: usize, v: u64) {
        self.w32(at, v as u32);
        self.w32(at + 4, (v >> 32) as u32);
    }
    /// Wait until `(reg & mask) == bits`, at most `us` µs.
    pub fn poll(self, at: usize, bits: u32, mask: u32, us: u64) -> bool {
        wait_us(us, || self.r32(at) & mask == bits)
    }
}

/// Busy-wait for a condition (the Wi-Fi task holds a spin lock while it calls
/// the driver, so no sleeping here).
pub(super) fn wait_us(us: u64, mut ready: impl FnMut() -> bool) -> bool {
    let until = crate::time::uptime_ns().saturating_add(us * 1000);
    for _ in 0..200_000_000u32 {
        if ready() {
            return true;
        }
        if crate::time::uptime_ns() >= until {
            break;
        }
        core::hint::spin_loop();
    }
    ready()
}

pub(super) fn delay_us(us: u64) {
    let _ = wait_us(us, || false);
}

// ---------------------------------------------------------------------------
// Queues
// ---------------------------------------------------------------------------

/// A gen2 transmit queue: TFD ring, first-buffer slots, byte counts, buffers.
pub(super) struct TxQueue {
    pub id: u16,
    pub size: u16,
    tfds: Mem,
    first: Mem,
    pub bc: Mem,
    bufs: Mem,
    buf_size: usize,
    pub write: u16,
    pub read: u16,
}

impl TxQueue {
    pub fn new(size: u16, buf_size: usize, ax210: bool) -> Result<Self, &'static str> {
        Ok(Self {
            id: 0,
            size,
            tfds: Mem::new(usize::from(size) * queue::TFH_TFD_SIZE)?,
            first: Mem::new(usize::from(size) * queue::FIRST_TB_SLOT)?,
            bc: Mem::new(queue::bc_table_bytes(ax210))?,
            bufs: Mem::new(usize::from(size) * buf_size)?,
            buf_size,
            write: 0,
            read: 0,
        })
    }

    pub fn tfd_phys(&self) -> u64 {
        self.tfds.phys
    }

    /// Entries in flight.
    pub fn used(&self) -> u16 {
        self.write.wrapping_sub(self.read) & (self.size - 1)
    }

    /// Room for one more (one slot stays empty: full and empty differ).
    pub fn has_room(&self) -> bool {
        self.used() + 1 < self.size
    }

    /// Queue `bytes` (a command or a TX command with its frame): TB0 the first
    /// 20 bytes from the slot array, TB1 the rest; byte count `count`.
    /// Returns the index used. The caller rings the doorbell.
    pub fn push(&mut self, bytes: &[u8], count: u16, ax210: bool) -> Result<u16, &'static str> {
        if !self.has_room() {
            return Err("queue full");
        }
        if bytes.len() > self.buf_size {
            return Err("too long for a queue buffer");
        }
        let idx = self.write;
        let i = usize::from(idx);
        let buf = &mut self.bufs.bytes()[i * self.buf_size..i * self.buf_size + bytes.len()];
        buf.copy_from_slice(bytes);
        let tb0 = bytes.len().min(queue::FIRST_TB_SIZE);
        self.first.bytes()[i * queue::FIRST_TB_SLOT..i * queue::FIRST_TB_SLOT + tb0].copy_from_slice(&bytes[..tb0]);
        let mut tbs: [(u64, u16); 2] = [(self.first.phys + (i * queue::FIRST_TB_SLOT) as u64, tb0 as u16), (0, 0)];
        let mut n = 1;
        if bytes.len() > tb0 {
            tbs[1] = (self.bufs.phys + (i * self.buf_size + tb0) as u64, (bytes.len() - tb0) as u16);
            n = 2;
        }
        let mut tfd = [0u8; queue::TFH_TFD_SIZE];
        let num = queue::tfh_tfd(&mut tfd, &tbs[..n]);
        self.tfds.bytes()[i * queue::TFH_TFD_SIZE..(i + 1) * queue::TFH_TFD_SIZE].copy_from_slice(&tfd);
        self.bc.w16(i * 2, queue::bc_entry(ax210, count, num));
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.write = (self.write + 1) & (self.size - 1);
        Ok(idx)
    }

    /// The card is done with entries up to (not including) `index`.
    pub fn reclaim_to(&mut self, index: u16) {
        self.read = index & (self.size - 1);
    }
}

/// The receive queue: free descriptors, used descriptors, status, buffers.
pub(super) struct RxQueue {
    pub free: Mem,
    pub used: Mem,
    pub status: Mem,
    rbs: Mem,
    count: u16,
    pub ring: RxRing,
    ax210: bool,
}

/// Receive descriptors in the ring.
pub(super) const RX_RING: u16 = 256;
/// Receive buffers (4 KiB each).
const RX_BUFFERS: u16 = 128;

impl RxQueue {
    pub fn new(ax210: bool) -> Result<Self, &'static str> {
        Self::sized(ax210, RX_RING, RX_BUFFERS)
    }

    /// A queue of `ring` descriptors (a power of two) with `buffers` buffers.
    pub fn sized(ax210: bool, ring: u16, buffers: u16) -> Result<Self, &'static str> {
        let free_size = if ax210 { 16 } else { 8 };
        let mut q = Self {
            free: Mem::new(usize::from(ring) * free_size)?,
            used: Mem::new(usize::from(ring) * queue::used_bd_size(ax210))?,
            status: Mem::new(64)?,
            rbs: Mem::new(usize::from(buffers) * queue::RB_SIZE)?,
            count: buffers,
            ring: RxRing::new(ring),
            ax210,
        };
        for vid in 1..=q.count {
            q.restock(vid);
        }
        Ok(q)
    }

    fn rb_phys(&self, vid: u16) -> u64 {
        self.rbs.phys + u64::from(vid - 1) * queue::RB_SIZE as u64
    }

    /// Put buffer `vid` back into the free ring.
    fn restock(&mut self, vid: u16) {
        let at = usize::from(self.ring.take_write());
        let addr = self.rb_phys(vid);
        if self.ax210 {
            let d = queue::free_bd_ax210(addr, vid);
            self.free.bytes()[at * 16..at * 16 + 16].copy_from_slice(&d);
        } else {
            self.free.w64(at * 8, queue::free_bd_mq(addr, vid));
        }
    }

    /// The buffer of a vid.
    fn rb(&self, vid: u16) -> &[u8] {
        let at = usize::from(vid - 1) * queue::RB_SIZE;
        &self.rbs.bytes()[at..at + queue::RB_SIZE]
    }

    /// Closed buffers the device has handed back.
    pub fn closed(&self) -> u16 {
        let s = &self.status.bytes()[..2];
        queue::closed_rb(self.ax210, s)
    }
}

// ---------------------------------------------------------------------------
// Transport operations on the card
// ---------------------------------------------------------------------------

/// A packet the card sent: group, opcode, sequence, payload.
pub(super) struct Packet {
    pub group: u8,
    pub cmd: u8,
    pub sequence: u16,
    pub data: Vec<u8>,
}

impl Packet {
    pub fn is(&self, group: u8, cmd: u8) -> bool {
        self.cmd == cmd && (self.group == group || (group <= 1 && self.group <= 1))
    }
}

impl Card {
    // -- peripheral registers and device memory ------------------------------

    /// `iwl_trans_pcie_grab_nic_access`.
    pub(super) fn grab(&self) -> bool {
        let r = self.regs;
        r.set(CSR_GP_CNTRL, GP_CNTRL_MAC_ACCESS_REQ);
        // 8000 and later wait 2 us before looking (`__iwl_trans_pcie_grab_nic_access`).
        delay_us(2);
        r.poll(
            CSR_GP_CNTRL,
            GP_CNTRL_VAL_MAC_ACCESS_EN,
            GP_CNTRL_VAL_MAC_ACCESS_EN | GP_CNTRL_GOING_TO_SLEEP,
            15_000,
        )
    }

    pub(super) fn release(&self) {
        self.regs.clear(CSR_GP_CNTRL, GP_CNTRL_MAC_ACCESS_REQ);
    }

    pub(super) fn prph_read_nograb(&self, addr: u32) -> u32 {
        self.regs.w32(HBUS_TARG_PRPH_RADDR, prph_address(addr, self.family.prph_mask()));
        self.regs.r32(HBUS_TARG_PRPH_RDAT)
    }

    pub(super) fn prph_write_nograb(&self, addr: u32, v: u32) {
        self.regs.w32(HBUS_TARG_PRPH_WADDR, prph_address(addr, self.family.prph_mask()));
        self.regs.w32(HBUS_TARG_PRPH_WDAT, v);
    }

    pub(super) fn prph_read(&self, addr: u32) -> u32 {
        if !self.grab() {
            return u32::MAX;
        }
        let v = self.prph_read_nograb(addr);
        self.release();
        v
    }

    pub(super) fn prph_write(&self, addr: u32, v: u32) {
        if self.grab() {
            self.prph_write_nograb(addr, v);
            self.release();
        }
    }

    pub(super) fn umac_read(&self, addr: u32) -> u32 {
        self.prph_read(addr + self.family.umac_prph_offset())
    }

    pub(super) fn umac_write(&self, addr: u32, v: u32) {
        self.prph_write(addr + self.family.umac_prph_offset(), v);
    }

    /// Words of device memory (`iwl_trans_pcie_read_mem`).
    pub(super) fn read_mem(&self, addr: u32, words: usize) -> Vec<u32> {
        let mut out = Vec::with_capacity(words);
        if !self.grab() {
            return out;
        }
        self.regs.w32(HBUS_TARG_MEM_RADDR, addr);
        for _ in 0..words {
            out.push(self.regs.r32(HBUS_TARG_MEM_RDAT));
        }
        self.release();
        out
    }

    // -- power-up ------------------------------------------------------------

    /// `iwl_pcie_prepare_card_hw`: take the card from the platform (the ME/
    /// BIOS may hold it).
    pub(super) fn prepare_card_hw(&self) -> bool {
        let r = self.regs;
        let ready = || {
            r.set(CSR_HW_IF_CONFIG_REG, HW_IF_CONFIG_BIT_NIC_READY);
            let ok = r.poll(CSR_HW_IF_CONFIG_REG, HW_IF_CONFIG_BIT_NIC_READY, HW_IF_CONFIG_BIT_NIC_READY, 50);
            if ok {
                r.set(CSR_MBOX_SET_REG, MBOX_SET_REG_OS_ALIVE);
            }
            ok
        };
        if ready() {
            return true;
        }
        r.set(CSR_DBG_LINK_PWR_MGMT_REG, RESET_LINK_PWR_MGMT_DISABLED);
        delay_us(1000);
        for _ in 0..10 {
            r.set(CSR_HW_IF_CONFIG_REG, HW_IF_CONFIG_PREPARE);
            let mut t = 0;
            while t < 150_000 {
                if ready() {
                    return true;
                }
                delay_us(200);
                t += 200;
            }
            delay_us(25_000);
        }
        false
    }

    /// `iwl_pcie_gen2_apm_init` + `iwl_finish_nic_init`.
    pub(super) fn apm_init(&self) -> bool {
        let r = self.regs;
        r.set(CSR_GIO_CHICKEN_BITS, GIO_CHICKEN_BITS_L1A_NO_L0S_RX);
        r.set(CSR_DBG_HPET_MEM_REG, DBG_HPET_MEM_REG_VAL);
        r.set(CSR_HW_IF_CONFIG_REG, HW_IF_CONFIG_BIT_HAP_WAKE_L1A);
        r.set(CSR_GIO_REG, GIO_REG_VAL_L0S_DISABLED);
        r.set(CSR_GP_CNTRL, GP_CNTRL_INIT_DONE);
        r.poll(CSR_GP_CNTRL, GP_CNTRL_MAC_CLOCK_READY, GP_CNTRL_MAC_CLOCK_READY, 25_000)
    }

    /// `iwl_trans_pcie_sw_reset`: reset the device, then take it back.
    pub(super) fn sw_reset(&self) -> bool {
        self.regs.set(CSR_RESET, RESET_REG_FLAG_SW_RESET);
        delay_us(5_000);
        self.prepare_card_hw()
    }

    /// `_iwl_trans_pcie_start_hw`: ownership, the persistence bit a previous
    /// driver may have left (22000), a software reset, power gating forced on
    /// the integrated 22000 parts, then the MAC clock.
    pub(super) fn start_hw(&self) -> Result<(), &'static str> {
        if !self.prepare_card_hw() {
            return Err("the card did not become ready (another owner? CSME)");
        }
        if self.family == iwlwifi::Family::F22000 && self.grab() {
            const HPM_DEBUG: u32 = 0xA03440;
            const PERSISTENCE_BIT: u32 = 1 << 12;
            const PREG_PRPH_WPROT_22000: u32 = 0xA04D00;
            let hpm = self.prph_read_nograb(HPM_DEBUG);
            if hpm != u32::MAX && hpm & PERSISTENCE_BIT != 0 {
                if self.prph_read_nograb(PREG_PRPH_WPROT_22000) & PERSISTENCE_BIT != 0 {
                    log!("the persistence bit is set and write-protected");
                } else {
                    self.prph_write_nograb(HPM_DEBUG, hpm & !PERSISTENCE_BIT);
                }
            }
            self.release();
        }
        if !self.sw_reset() {
            return Err("the card did not come back after the software reset");
        }
        if self.family == iwlwifi::Family::F22000 && self.integrated {
            // `iwl_pcie_gen2_force_power_gating`.
            const HPM_HIPM_GEN_CFG: u32 = 0xA03458;
            if !self.apm_init() {
                return Err("the MAC clock did not start (power gating)");
            }
            let v = self.prph_read(HPM_HIPM_GEN_CFG);
            self.prph_write(HPM_HIPM_GEN_CFG, v | (1 << 10));
            delay_us(20);
            self.prph_write(HPM_HIPM_GEN_CFG, v | (1 << 10) | 0b11);
            delay_us(20);
            self.prph_write(HPM_HIPM_GEN_CFG, (v | 0b11) & !(1 << 10));
            if !self.sw_reset() {
                return Err("the card did not come back after power gating");
            }
        }
        if !self.apm_init() {
            return Err("the MAC clock did not start (CSR_GP_CNTRL)");
        }
        Ok(())
    }

    /// The radio, from `CSR_HW_RF_ID` or, when the OTP is blank, from the CRF
    /// register (`get_crf_id`, `map_crf_id`). Returns (rf_id, crf_id, cnv_id).
    pub(super) fn read_radio(&self) -> (u32, u32, u32) {
        let (mut crf, mut cnv) = (0, 0);
        // Gen1 integrated parts name their radio in the CSR (the firmware is
        // fixed by the PCI ID); the peripheral registers below are not theirs.
        if self.family.gen2() && self.prepare_card_hw() && self.apm_init() && self.grab() {
            let ctl_at = WFPM_CTRL_REG + self.family.umac_prph_offset();
            let v = self.prph_read_nograb(ctl_at);
            self.prph_write_nograb(ctl_at, v | WFPM_AUX_CTL_AUX_IF_MAC_OWNER);
            let sd = if self.ax210 { SD_REG_VER_GEN2 } else { SD_REG_VER };
            crf = self.prph_read_nograb(sd);
            cnv = self.prph_read_nograb(CNVI_AUX_MISC_CHIP);
            self.release();
        }
        let mut rf = self.regs.r32(CSR_HW_RF_ID);
        if iwlwifi::ids::rf_type(rf) == 0 {
            rf = match iwlwifi::ids::Radio::from_crf_id(crf) {
                Some(iwlwifi::ids::Radio::Jf) => iwlwifi::ids::RF_TYPE_JF1 << 12,
                Some(iwlwifi::ids::Radio::Hr) => iwlwifi::ids::RF_TYPE_HR2 << 12,
                Some(iwlwifi::ids::Radio::Gf) => iwlwifi::ids::RF_TYPE_GF << 12,
                None => 0,
            };
        }
        (rf, crf, cnv)
    }

    /// `_iwl_trans_pcie_gen2_stop_device` in short: interrupts off, the
    /// device reset, the MAC clock released.
    pub(super) fn stop_device(&mut self) {
        if self.gen1 {
            return self.stop_device1();
        }
        let r = self.regs;
        r.w32(CSR_INT_MASK, 0);
        r.w32(CSR_INT, u32::MAX);
        r.set(CSR_RESET, RESET_REG_FLAG_SW_RESET);
        delay_us(20);
        r.clear(CSR_GP_CNTRL, GP_CNTRL_INIT_DONE);
        self.boot_memory_free(false);
    }

    // -- firmware boot (context info) -------------------------------------------

    /// Boot the firmware image `file` (`iwl_trans_pcie_gen2_start_fw`).
    pub(super) fn start_fw(&mut self, file: &[u8]) -> Result<(), String> {
        let image = iwlwifi::fw::parse(file).map_err(|e| alloc::format!("firmware file: {e}"))?;
        self.start_hw().map_err(String::from)?;
        if !self.prepare_card_hw() {
            return Err(String::from("the card did not become ready (another owner? CSME)"));
        }
        let r = self.regs;
        r.w32(CSR_INT_MASK, 0);
        r.w32(CSR_INT, u32::MAX);
        if r.r32(CSR_GP_CNTRL) & GP_CNTRL_HW_RF_KILL_SW == 0 {
            log!("the hardware radio switch is off (rfkill); booting anyway");
        }
        r.w32(CSR_UCODE_DRV_GP1_CLR, UCODE_SW_BIT_RFKILL);
        r.w32(CSR_UCODE_DRV_GP1_CLR, UCODE_DRV_GP1_BIT_CMD_BLOCKED);
        r.w32(CSR_INT, u32::MAX);
        if !self.apm_init() {
            return Err(String::from("the MAC clock did not start (CSR_GP_CNTRL)"));
        }
        // Fresh queues for this boot.
        self.rxq = RxQueue::new(self.ax210).map_err(String::from)?;
        self.cmdq = TxQueue::new(queue::CMD_QUEUE_SIZE as u16, 2048, self.ax210).map_err(String::from)?;
        self.cmdq.id = queue::CMD_QUEUE;
        r.w32(rfh_q_frbdcb_widx_trg(0), u32::from(self.rxq.ring.write_actual()));
        r.set(CSR_MAC_SHADOW_REG_CTRL, 0x800F_FFFF);
        if self.family.mq_rx() {
            self.umac_write(UREG_CHICK, UREG_CHICK_MSI_ENABLE);
        }

        // Sections into DRAM.
        let (lmac, umac, paging) = image.split();
        let mut dram = ctxt::Dram::default();
        self.boot_memory_free(true);
        for (list, out) in [(lmac, &mut dram.lmac), (umac, &mut dram.umac)] {
            for section in list {
                let mem = Mem::with(section.data).map_err(String::from)?;
                out.push(mem.phys);
                self.fw_mem.push(mem);
            }
        }
        for section in paging {
            let mem = Mem::with(section.data).map_err(String::from)?;
            dram.paging.push(mem.phys);
            self.paging.push(mem);
        }
        if !dram.fits() {
            return Err(String::from("more firmware sections than the context info holds"));
        }
        let queues = ctxt::Queues {
            free_rbd: self.rxq.free.phys,
            used_rbd: self.rxq.used.phys,
            status: self.rxq.status.phys,
            rbds: usize::from(RX_RING),
            cmd_queue: self.cmdq.tfd_phys(),
            cmd_entries: queue::CMD_QUEUE_SIZE,
        };
        let hw_rev = self.hw_rev;
        let mut keep_ram_busy = false;
        if self.ax210 {
            let prph_info = Mem::new(PAGE_SIZE).map_err(String::from)?;
            let scratch_size = ctxt::PRPH_SCRATCH_SIZE;
            let scratch_mem = Mem::new(scratch_size).map_err(String::from)?;
            let at = ctxt::Gen3Addrs { scratch: scratch_mem.phys, prph_info: prph_info.phys };
            let g = ctxt::context_info_gen3(hw_rev, &queues, &dram, &at);
            scratch_mem.bytes()[..scratch_size].copy_from_slice(&g.scratch);
            let info = Mem::with(&g.info).map_err(String::from)?;
            let iml_data = image.iml.ok_or_else(|| String::from("the AX210 firmware has no image loader (IML)"))?;
            let iml = Mem::with(iml_data).map_err(String::from)?;
            r.w64(CSR_CTXT_INFO_ADDR, info.phys);
            r.w64(CSR_IML_DATA_ADDR, iml.phys);
            r.w32(CSR_IML_SIZE_ADDR, iml_data.len() as u32);
            r.set(CSR_CTXT_INFO_BOOT_CTRL, AUTO_FUNC_BOOT_ENA);
            self.ctxt = Some(info);
            self.scratch = Some(scratch_mem);
            self.prph_info = Some(prph_info);
            self.iml = Some(iml);
        } else {
            let info = Mem::with(&ctxt::context_info(hw_rev, &queues, &dram)).map_err(String::from)?;
            r.w64(CSR_CTXT_INFO_BA, info.phys);
            self.ctxt = Some(info);
        }

        // LTR (`iwl_pcie_set_ltr`).
        if !self.integrated {
            r.w32(0x0D4, cmd::LTR_250US); // CSR_LTR_LONG_VAL_AD
        } else if !self.ax210 {
            self.prph_write(0xa0348c, 0xf); // HPM_MAC_LTR_CSR: enable all
            self.prph_write(0xa03480, cmd::LTR_250US); // HPM_UMAC_LTR
        } else {
            r.w32(0x2808, 1 << 1); // CSR_MSIX_HW_INT_CAUSES_AD: IML cause
            keep_ram_busy = true;
        }
        if self.ax210 {
            self.umac_write(UREG_CPU_INIT_RUN, 1);
        } else {
            self.prph_write(UREG_CPU_INIT_RUN, 1);
        }
        if keep_ram_busy {
            // `iwl_pcie_spin_for_iml`: the image loader raises its cause.
            let got = r.poll(0x2808, 1 << 1, 1 << 1, 100_000);
            log!("image loader {} (CSR_LTR_LAST_MSG {:#x})", if got { "ran" } else { "did not answer in 100 ms" }, r.r32(0x0DC));
        }
        self.image_info = Some(ImageInfo {
            human: String::from(image.human),
            api: image.api_version(),
            phy_sku: image.phy_sku,
            capa: image.capa,
            versions: image.cmd_versions.clone(),
            lmac_error: image.lmac_error_table,
            umac_error: image.umac_error_table,
            api_bits: image.api,
        });
        Ok(())
    }

    /// Free what the boot needed (`iwl_pcie_ctxt_info_free*`). With `alive`
    /// the paging blocks and the AX210 scratch stay: the firmware uses them.
    pub(super) fn boot_memory_free(&mut self, everything: bool) {
        self.fw_mem.clear();
        self.iml = None;
        if !self.ax210 {
            self.ctxt = None;
        }
        if everything {
            self.paging.clear();
            self.ctxt = None;
            self.scratch = None;
            self.prph_info = None;
            self.pnvm = None;
        }
    }

    // -- the receive path ------------------------------------------------------

    /// Take every packet the card has closed since the last call. Responses to
    /// commands go to `responses`, frames to `frames`, the rest to
    /// `notifications`; TX responses reclaim their queue.
    pub(super) fn poll_rx(&mut self) {
        let closed = self.rxq.closed();
        let mut n = self.rxq.ring.pending(closed);
        if n == 0 {
            return;
        }
        let before = self.rxq.ring.write_actual();
        while n > 0 {
            let at = usize::from(self.rxq.ring.read);
            let size = queue::used_bd_size(self.ax210);
            let vid = queue::used_bd_vid(self.ax210, &self.rxq.used.bytes()[at * size..at * size + size]);
            if vid == 0 || vid > self.rxq.count {
                self.counters.bad_rb += 1;
                self.rxq.ring.advance_read();
                n -= 1;
                continue;
            }
            let mut packets = Vec::new();
            for p in queue::packets(self.rxq.rb(vid)) {
                packets.push(Packet { group: p.group, cmd: p.cmd, sequence: p.sequence, data: p.data.to_vec() });
            }
            self.rxq.restock(vid);
            self.rxq.ring.advance_read();
            n -= 1;
            for p in packets {
                self.dispatch(p);
            }
        }
        let after = self.rxq.ring.write_actual();
        if after != before {
            self.regs.w32(rfh_q_frbdcb_widx_trg(0), u32::from(after));
        }
    }

    fn dispatch(&mut self, p: Packet) {
        // Frames and TX responses first: they carry no command sequence
        // (Linux `no_reclaim_cmds`), whatever bit 15 says.
        if p.is(0, cmd::REPLY_RX_MPDU_CMD) {
            self.counters.rx += 1;
            if self.frames.len() < 256 {
                self.frames.push_back(p.data);
            } else {
                self.counters.rx_dropped += 1;
            }
            return;
        }
        if p.is(0, cmd::TX_CMD) {
            self.on_tx_resp(&p);
            return;
        }
        if self.gen1 && p.is(0, iwlwifi::gen1::CALIB_RES_NOTIF_PHY_DB) {
            // The INIT image's calibration results: kept for the runtime image.
            if self.g1.phy_db.set(&p.data).is_err() {
                log!("a PHY database entry of {} bytes is not one we understand", p.data.len());
            }
            return;
        }
        let notification = p.sequence & queue::SEQ_RX_FRAME != 0;
        if !notification && (p.sequence >> 8) & 0x1f == queue::CMD_QUEUE {
            // Answer to a command; `send` takes it and reclaims the queue.
            if self.responses.len() > 16 {
                self.responses.pop_front();
            }
            self.responses.push_back(p);
            return;
        }
        if p.is(0, cmd::REPLY_ERROR) {
            if let Some((kind, opcode, seq)) = cmd::parse_error(&p.data) {
                log!("firmware rejected command {opcode:#04x} (seq {seq:#06x}): error {kind:#x}");
            }
            self.counters.fw_errors += 1;
        }
        if p.is(0, cmd::DEBUG_LOG_MSG) || p.is(0, cmd::STATISTICS_NOTIFICATION) {
            return;
        }
        if self.notifications.len() > 64 {
            self.notifications.pop_front();
        }
        self.notifications.push_back(p);
    }

    /// Wait for a notification, at most `ms`.
    pub(super) fn wait_notification(&mut self, group: u8, cmd: u8, ms: u64) -> Option<Packet> {
        let mut found = None;
        let _ = wait_us(ms * 1000, || {
            self.poll_rx();
            if let Some(i) = self.notifications.iter().position(|p| p.is(group, cmd)) {
                found = self.notifications.remove(i);
                return true;
            }
            self.check_errors();
            self.dead
        });
        found
    }

    // -- commands ---------------------------------------------------------------

    /// Send a command and wait for its answer (`iwl_pcie_gen2_enqueue_hcmd` +
    /// a synchronous wait). Group 0 goes out as `LONG_GROUP`, as Linux does
    /// with the wide header.
    pub(super) fn send(&mut self, group: u8, opcode: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
        if self.dead {
            return Err(String::from("the firmware is dead"));
        }
        if self.gen1 {
            return self.send1(group, opcode, payload);
        }
        let group = if group == 0 { cmd::LONG_GROUP } else { group };
        let index = self.cmdq.write;
        let seq = queue::sequence(queue::CMD_QUEUE, index);
        let mut bytes = Vec::with_capacity(8 + payload.len());
        bytes.extend_from_slice(&queue::wide_header(group, opcode, seq, payload.len() as u16, 0));
        bytes.extend_from_slice(payload);
        let count = bytes.len() as u16;
        let ax210 = self.ax210;
        self.cmdq.push(&bytes, count, ax210).map_err(|e| alloc::format!("command {group:#x}/{opcode:#04x}: {e}"))?;
        self.regs.w32(HBUS_TARG_WRPTR, wrptr_gen2(queue::CMD_QUEUE, self.cmdq.write));
        let mut answer = None;
        let ok = wait_us(2_000_000, || {
            self.poll_rx();
            if let Some(i) = self.responses.iter().position(|p| p.sequence == seq) {
                answer = self.responses.remove(i);
                self.cmdq.reclaim_to(index + 1);
                return true;
            }
            self.check_errors();
            self.dead
        });
        match answer {
            Some(p) => Ok(p.data),
            None if self.dead => Err(alloc::format!("command {group:#x}/{opcode:#04x}: the firmware died")),
            None => {
                let _ = ok;
                self.counters.timeouts += 1;
                Err(alloc::format!("command {group:#x}/{opcode:#04x}: no answer in 2 s"))
            }
        }
    }

    /// Firmware or hardware error raised in `CSR_INT`: dump the error tables
    /// once and mark the firmware dead.
    pub(super) fn check_errors(&mut self) {
        if self.dead {
            return;
        }
        let causes = self.regs.r32(CSR_INT);
        if causes == u32::MAX {
            log!("the card answers all ones: gone from the bus");
            self.dead = true;
            return;
        }
        if causes & (INT_BIT_SW_ERR | INT_BIT_HW_ERR) == 0 {
            return;
        }
        self.regs.w32(CSR_INT, INT_BIT_SW_ERR | INT_BIT_HW_ERR);
        self.dead = true;
        self.counters.fw_errors += 1;
        log!(
            "firmware error (CSR_INT {causes:#010x}, GP1 {:#x}, GP_CNTRL {:#x})",
            self.regs.r32(CSR_UCODE_DRV_GP1),
            self.regs.r32(CSR_GP_CNTRL)
        );
        self.dump_error_tables();
    }

    /// Print the LMAC and UMAC error tables (`iwl_mvm_dump_nic_error_log`):
    /// raw words — the second is the error id (e.g. 0x71 UMAC fatal, 0x84
    /// NMI unknown, 0x5 SYSASSERT), then PCs and data words.
    pub(super) fn dump_error_tables(&self) {
        let alive = self.alive.unwrap_or_default();
        // Before ALIVE the file's debug-address TLVs say where the tables are.
        let info = self.image_info.as_ref();
        let lmac = if alive.lmac_error_table != 0 { alive.lmac_error_table } else { info.and_then(|i| i.lmac_error).unwrap_or(0) };
        let umac = if alive.umac_error_table != 0 { alive.umac_error_table } else { info.and_then(|i| i.umac_error).unwrap_or(0) };
        for (what, addr) in [("lmac", lmac), ("umac", umac)] {
            if addr == 0 {
                continue;
            }
            let words = self.read_mem(addr, 24);
            let mut line = alloc::format!("{what} error table at {addr:#x}:");
            for w in &words {
                line.push_str(&alloc::format!(" {w:08x}"));
            }
            log!("{line}");
        }
        log!(
            "PCs: umac {:#x} lmac {:#x}; SB CPU status {:#x}/{:#x}",
            self.umac_read(UREG_UMAC_CURRENT_PC),
            self.umac_read(UREG_LMAC1_CURRENT_PC),
            self.umac_read(UMAG_SB_CPU_1_STATUS),
            self.umac_read(UMAG_SB_CPU_2_STATUS)
        );
    }

    // -- alive ------------------------------------------------------------------

    /// Wait for `ALIVE` after the boot; then AX210's PNVM, then free the boot
    /// memory (`iwl_trans_pcie_gen2_fw_alive`).
    pub(super) fn wait_alive(&mut self, pnvm_file: Option<&[u8]>) -> Result<cmd::Alive, String> {
        let Some(p) = self.wait_notification(0, cmd::ALIVE, 2_000) else {
            let r = self.regs;
            log!(
                "no ALIVE in 2 s: CSR_INT {:#x} GP_CNTRL {:#x} HW_IF_CONFIG {:#x} boot status {:#x}/{:#x}",
                r.r32(CSR_INT),
                r.r32(CSR_GP_CNTRL),
                r.r32(CSR_HW_IF_CONFIG_REG),
                self.umac_read(UMAG_SB_CPU_1_STATUS),
                self.umac_read(UMAG_SB_CPU_2_STATUS)
            );
            return Err(String::from("the firmware did not report ALIVE"));
        };
        let alive = cmd::parse_alive(&p.data).ok_or_else(|| alloc::format!("ALIVE of {} bytes is not a known version", p.data.len()))?;
        self.alive = Some(alive);
        if alive.status != cmd::ALIVE_STATUS_OK {
            return Err(alloc::format!("ALIVE status {:#x}, not 0xCAFE", alive.status));
        }
        log!(
            "firmware alive: lmac {}.{:08x} umac {}.{:08x}, sku {:08x}/{:08x}/{:08x}",
            alive.lmac_major,
            alive.lmac_minor,
            alive.umac_major,
            alive.umac_minor,
            alive.sku[0],
            alive.sku[1],
            alive.sku[2]
        );
        if self.ax210 && alive.sku != [0; 3] {
            self.load_pnvm(pnvm_file, alive.sku);
        }
        self.boot_memory_free(false);
        Ok(alive)
    }

    /// `iwl_pnvm_load`: hand the PNVM block of our SKU to the firmware (if the
    /// file has one) and ring its doorbell; the firmware answers with
    /// `PNVM_INIT_COMPLETE` either way.
    fn load_pnvm(&mut self, file: Option<&[u8]>, sku: [u32; 3]) {
        let block = file.and_then(|f| iwlwifi::fw::pnvm_for_sku(f, sku));
        match (&block, self.scratch.as_ref()) {
            (Some(b), Some(scratch)) => {
                let mut data = Vec::new();
                for c in &b.chunks {
                    data.extend_from_slice(c);
                }
                if let Ok(mem) = Mem::with(&data) {
                    ctxt::set_pnvm(scratch.bytes(), mem.phys, data.len() as u32);
                    log!("PNVM version {:#x}, {} bytes in {} payloads", b.version, data.len(), b.chunks.len());
                    self.pnvm = Some(mem);
                }
            }
            _ => log!("no PNVM block for this SKU (file {}); the firmware runs on its defaults", if file.is_some() { "present" } else { "absent" }),
        }
        self.umac_write(UREG_DOORBELL_TO_ISR6, UREG_DOORBELL_TO_ISR6_PNVM);
        match self.wait_notification(cmd::REGULATORY_AND_NVM_GROUP, cmd::PNVM_INIT_COMPLETE_NTFY, 1_000) {
            Some(p) => log!("PNVM taken, status {:#x}", p.data.get(..4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
            None => log!("no PNVM_INIT_COMPLETE in 1 s; going on"),
        }
    }

    /// Ring a TX queue's doorbell.
    pub(super) fn kick(&self, queue: u16, write: u16) {
        let word = if self.gen1 { wrptr_gen1(queue, write) } else { wrptr_gen2(queue, write) };
        self.regs.w32(HBUS_TARG_WRPTR, word);
    }
}

/// What the driver keeps of the firmware file after the boot.
pub(super) struct ImageInfo {
    pub human: String,
    pub api: u32,
    pub phy_sku: u32,
    pub capa: [u32; 8],
    pub versions: Vec<iwlwifi::fw::CmdVersion>,
    pub lmac_error: Option<u32>,
    pub umac_error: Option<u32>,
    /// API flags of the file (gen1 picks command layouts by them).
    pub api_bits: [u32; 8],
}

impl ImageInfo {
    pub fn has_api(&self, bit: u32) -> bool {
        self.api_bits.get((bit / 32) as usize).is_some_and(|w| w & (1 << (bit % 32)) != 0)
    }

    pub fn has_capa(&self, bit: u32) -> bool {
        self.capa.get((bit / 32) as usize).is_some_and(|w| w & (1 << (bit % 32)) != 0)
    }

    pub fn cmd_version(&self, group: u8, opcode: u8, default: u8) -> u8 {
        self.versions
            .iter()
            .find(|v| v.cmd == opcode && (v.group == group || (group <= 1 && v.group <= 1)))
            .map_or(default, |v| v.cmd_ver)
    }
}

/// Notification and response queues of a card.
pub(super) type PacketQueue = VecDeque<Packet>;
