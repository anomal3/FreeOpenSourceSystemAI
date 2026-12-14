//! Gen1 PCIe transport of Intel Wi-Fi (7000/8000/9000 families — the
//! Wireless-AC 9560 of a ThinkPad P52, PCI 8086:a370, is the one it was written
//! for): the firmware loads through the FH service channel in chunks, the
//! card has a transmit scheduler the driver programs, and the receive path
//! is the multi-queue RFH the driver configures itself.
//!
//! Linux names in the comments (`pcie/trans.c`, `pcie/tx.c`, `pcie/rx.c`,
//! `iwl-scd.h`). The numbers live in the host-tested crate `iwlwifi`
//! (`regs`, `queue`, `gen1`). Memory and polling follow `trans.rs`: no
//! interrupts, the driver reads the status words and `CSR_INT` itself.
//!
//! # What differs from gen2 (`trans.rs`)
//!
//! * No context info: the driver copies every firmware section to device
//!   memory through the FH (`iwl_pcie_load_given_ucode_8000`), CPU1 first,
//!   then CPU2, and tells the firmware how far it got in `FH_UCODE_LOAD_STATUS`.
//! * 128-byte TFDs (20 buffers) in rings of 256, every ring's base in
//!   `FH_MEM_CBBC_QUEUE`, a scheduler (SCD) with a byte-count table in DRAM and
//!   per-queue context in device SRAM. The driver programs it itself only
//!   for the command queue; with DQA (every 9000 firmware) the other queues
//!   are the firmware's: the host sets the ring index, `SCD_QUEUE_CFG` does
//!   the rest (`iwl_mvm_enable_txq`, 14.12).
//! * The command queue is queue 0 on FIFO 7; write pointers go to
//!   `HBUS_TARG_WRPTR` as `index | queue << 8`.
//! * Two images: INIT (calibrates, results in the PHY database), then the
//!   runtime image; the device is stopped and started again between them.

use alloc::string::String;
use alloc::vec::Vec;

use iwlwifi::fw::{CPU1_CPU2_SEPARATOR, PAGING_SEPARATOR, Section};
use iwlwifi::gen1;
use iwlwifi::queue;
use iwlwifi::regs::*;
use iwlwifi::Family;

use super::trans::{Mem, RxQueue, delay_us, wait_us};
use super::{Card, log};

/// Queues the scheduler knows (`num_of_queues`).
pub(super) const QUEUES: usize = 31;
/// Slots of the command queue and of a station queue (`n_window`).
pub(super) const CMD_WINDOW: u16 = 32;
pub(super) const DATA_WINDOW: u16 = 64;
/// TFDs the hardware assumes in every ring (`TFD_QUEUE_SIZE_MAX`).
const RING: u16 = 256;
/// Receive descriptors and buffers (`num_rbds` of the 9000 config is 512).
const RX_RING: u16 = 512;
const RX_BUFFERS: u16 = 256;
/// `SCD_QUEUE_STTS_REG_POS_SCD_ACT_EN`.
const SCD_ACT_EN: u32 = 1 << 19;
/// `FH_TCSR_CHNL_NUM`.
const FH_TX_CHANNELS: usize = 8;
/// `CSR_INT_COALESCING` default (`IWL_HOST_INT_TIMEOUT_DEF`).
const INT_COALESCING_DEF: u32 = 0x40;

// ---------------------------------------------------------------------------
// A transmit queue
// ---------------------------------------------------------------------------

/// One gen1 TX queue: ring of TFDs, the first-buffer slots, copies of the
/// device commands.
pub(super) struct Tx1 {
    pub window: u16,
    tfds: Mem,
    first: Mem,
    bufs: Mem,
    buf_size: usize,
    pub write: u16,
    pub read: u16,
}

impl Tx1 {
    pub fn new(window: u16, buf_size: usize) -> Result<Self, &'static str> {
        Ok(Self {
            window,
            tfds: Mem::new(usize::from(RING) * queue::TFD_SIZE)?,
            first: Mem::new(usize::from(window) * queue::FIRST_TB_SLOT)?,
            bufs: Mem::new(usize::from(window) * buf_size)?,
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
        self.write.wrapping_sub(self.read) & (RING - 1)
    }

    pub fn has_room(&self) -> bool {
        self.used() + 1 < self.window
    }

    fn slot(&self) -> usize {
        usize::from(self.write & (self.window - 1))
    }

    /// Physical address of the first-buffer slot the next entry will use.
    pub fn next_first_tb(&self) -> u64 {
        self.first.phys + (self.slot() * queue::FIRST_TB_SLOT) as u64
    }

    /// Queue `bytes` (a command, or a TX command with its frame): TB0 the
    /// first 20 bytes from the slot array, TB1 the rest. Returns the ring
    /// index used; the caller updates the scheduler and rings the doorbell.
    pub fn push(&mut self, bytes: &[u8]) -> Result<u16, &'static str> {
        if !self.has_room() {
            return Err("queue full");
        }
        if bytes.len() > self.buf_size {
            return Err("too long for a queue buffer");
        }
        let slot = self.slot();
        let index = self.write;
        let at = slot * self.buf_size;
        self.bufs.bytes()[at..at + bytes.len()].copy_from_slice(bytes);
        let tb0 = bytes.len().min(queue::FIRST_TB_SIZE);
        let first = slot * queue::FIRST_TB_SLOT;
        self.first.bytes()[first..first + tb0].copy_from_slice(&bytes[..tb0]);
        let mut tbs: [(u64, u16); 2] = [(self.first.phys + first as u64, tb0 as u16), (0, 0)];
        let mut n = 1;
        if bytes.len() > tb0 {
            tbs[1] = (self.bufs.phys + (at + tb0) as u64, (bytes.len() - tb0) as u16);
            n = 2;
        }
        let mut tfd = [0u8; queue::TFD_SIZE];
        queue::gen1_tfd(&mut tfd, &tbs[..n]);
        let t = usize::from(index) * queue::TFD_SIZE;
        self.tfds.bytes()[t..t + queue::TFD_SIZE].copy_from_slice(&tfd);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.write = (self.write + 1) & (RING - 1);
        Ok(index)
    }

    /// The card is done with the entries before `index`.
    pub fn reclaim_to(&mut self, index: u16) {
        self.read = index & (RING - 1);
    }
}

/// What a gen1 card keeps beyond the gen2 fields.
#[derive(Default)]
pub(super) struct Gen1 {
    /// Scheduler byte-count tables of all queues (`scd_bc_tbls`).
    pub bc: Option<Mem>,
    /// The keep-warm page (`FH_KW_MEM_ADDR_REG`).
    pub kw: Option<Mem>,
    /// Queues by number.
    pub q: Vec<Option<Tx1>>,
    /// The scheduler's SRAM base (`SCD_SRAM_BASE_ADDR`).
    pub scd_base: u32,
    /// Calibration results of the INIT image.
    pub phy_db: gen1::PhyDb,
    /// Paging blocks (CSS first), alive while the runtime image runs.
    pub paging: Vec<Mem>,
    /// The runtime image is up and configured.
    pub running: bool,
    /// Station ids the firmware knows.
    pub aux_added: bool,
    /// Scan channel slots of the firmware file.
    pub scan_slots: usize,
}

impl Gen1 {
    pub fn new() -> Self {
        let mut g = Self::default();
        g.q.resize_with(QUEUES, || None);
        g
    }
}

impl Card {
    // -- direct accesses --------------------------------------------------------

    /// `iwl_trans_write_mem`: dwords into device memory.
    pub(super) fn write_mem(&self, addr: u32, words: &[u32]) -> bool {
        if !self.grab() {
            return false;
        }
        self.regs.w32(HBUS_TARG_MEM_WADDR, addr);
        for w in words {
            self.regs.w32(HBUS_TARG_MEM_WDAT, *w);
        }
        self.release();
        true
    }

    fn fh_write(&self, reg: usize, value: u32) {
        if self.grab() {
            self.regs.w32(reg, value);
            self.release();
        }
    }

    fn prph_set(&self, addr: u32, bits: u32) {
        if self.grab() {
            let v = self.prph_read_nograb(addr);
            self.prph_write_nograb(addr, v | bits);
            self.release();
        }
    }

    fn prph_clear(&self, addr: u32, bits: u32) {
        if self.grab() {
            let v = self.prph_read_nograb(addr);
            self.prph_write_nograb(addr, v & !bits);
            self.release();
        }
    }

    fn prph_write64_nograb(&self, addr: u32, value: u64) {
        self.prph_write_nograb(addr, value as u32);
        self.prph_write_nograb(addr + 4, (value >> 32) as u32);
    }

    // -- nic config --------------------------------------------------------------

    /// `iwl_mvm_nic_config`: the radio type, step and dash of the PHY config
    /// word and the MAC step go to `CSR_HW_IF_CONFIG_REG` before the boot.
    fn nic_config(&self, phy_cfg: u32) {
        let (value, mask) = gen1::nic_config(self.hw_rev, phy_cfg, self.family < Family::F8000);
        let r = self.regs;
        let old = r.r32(CSR_HW_IF_CONFIG_REG);
        r.w32(CSR_HW_IF_CONFIG_REG, (old & !mask) | value);
        let (kind, step, dash) = gen1::radio_cfg(phy_cfg);
        log!("radio type {kind} step {step} dash {dash}; CSR_HW_IF_CONFIG {old:#x} -> {:#x}", r.r32(CSR_HW_IF_CONFIG_REG));
    }

    // -- receive -----------------------------------------------------------------

    /// `iwl_pcie_rx_init` for the multi-queue RX: fresh buffers, the RFH
    /// told where the rings are.
    fn rx_init1(&mut self) -> Result<(), String> {
        self.rxq = RxQueue::sized(false, RX_RING, RX_BUFFERS).map_err(String::from)?;
        if !self.grab() {
            return Err(String::from("no MAC access for the RX setup"));
        }
        self.prph_write_nograb(RFH_RXF_DMA_CFG, 0);
        self.prph_write_nograb(RFH_RXF_RXQ_ACTIVE, 0);
        self.prph_write64_nograb(rfh_q_frbdcb_ba_lsb(0), self.rxq.free.phys);
        self.prph_write64_nograb(rfh_q_urbdcb_ba_lsb(0), self.rxq.used.phys);
        self.prph_write64_nograb(rfh_q_urbd_stts_wptr_lsb(0), self.rxq.status.phys);
        self.prph_write_nograb(rfh_q_frbdcb_widx(0), 0);
        self.prph_write_nograb(rfh_q_frbdcb_ridx(0), 0);
        self.prph_write_nograb(rfh_q_urbdcb_widx(0), 0);
        // 4 KiB buffers, drop frames that do not fit, 512 descriptors.
        self.prph_write_nograb(
            RFH_RXF_DMA_CFG,
            RFH_DMA_EN_ENABLE_VAL | RFH_RXF_DMA_RB_SIZE_4K | RFH_RXF_DMA_MIN_RB_4_8 | RFH_RXF_DMA_DROP_TOO_LARGE_MASK | RFH_RXF_DMA_RBDCB_SIZE_512,
        );
        // DMA snooping; default queue 0; chunk size 64 B for integrated parts.
        let chunk = if self.integrated { RFH_GEN_CFG_RB_CHUNK_SIZE_64 } else { RFH_GEN_CFG_RB_CHUNK_SIZE_128 };
        self.prph_write_nograb(RFH_GEN_CFG, RFH_GEN_CFG_RFH_DMA_SNOOP | RFH_GEN_CFG_SERVICE_DMA_SNOOP | chunk);
        self.prph_write_nograb(RFH_RXF_RXQ_ACTIVE, 1 | (1 << 16));
        self.release();
        self.regs.w32(CSR_INT_COALESCING, INT_COALESCING_DEF);
        // `iwl_pcie_rxq_restock` + `iwl_pcie_rxq_inc_wr_ptr`.
        self.regs.w32(rfh_q_frbdcb_widx_trg(0), u32::from(self.rxq.ring.write_actual()));
        Ok(())
    }

    // -- transmit ------------------------------------------------------------------

    /// `iwl_pcie_tx_init`: the byte-count tables, the keep-warm page, the
    /// command queue's ring; the scheduler in auto-active mode.
    fn tx_init1(&mut self) -> Result<(), String> {
        let bc = Mem::new(gen1::bc_tables_bytes(QUEUES)).map_err(String::from)?;
        let kw = Mem::new(0x1000).map_err(String::from)?;
        self.g1.q.iter_mut().for_each(|q| *q = None);
        self.prph_write(SCD_TXFACT, 0);
        self.fh_write(FH_KW_MEM_ADDR_REG, (kw.phys >> 4) as u32);
        self.g1.bc = Some(bc);
        self.g1.kw = Some(kw);
        self.alloc_queue1(0, CMD_WINDOW, 4096)?;
        self.prph_set(SCD_GP_CTRL, SCD_GP_CTRL_AUTO_ACTIVE_MODE | SCD_GP_CTRL_ENABLE_31_QUEUES);
        Ok(())
    }

    /// Allocate a queue and tell the FH where its ring is.
    pub(super) fn alloc_queue1(&mut self, id: u16, window: u16, buf_size: usize) -> Result<(), String> {
        let q = Tx1::new(window, buf_size).map_err(String::from)?;
        self.fh_write(fh_cbbc_queue(usize::from(id)), (q.tfd_phys() >> 8) as u32);
        self.g1.q[usize::from(id)] = Some(q);
        Ok(())
    }

    /// `iwl_trans_pcie_txq_enable` with a configuration (not aggregating): map
    /// the queue to a FIFO, give it a window, activate it in the scheduler.
    ///
    /// 14.12: only the command queue goes this way (`iwl_pcie_tx_start`). With
    /// DQA the firmware owns the scheduler entries of every other queue: the
    /// 9560 asserted (lmac 0x21a0, umac 0x20000070 on `ADD_STA`) when the aux
    /// queue was set up with these register writes and never told to the
    /// firmware. Station queues: [`Card::txq_enable_dqa1`] + `SCD_QUEUE_CFG`.
    pub(super) fn txq_enable1(&mut self, id: u16, fifo: u8) {
        let q = u32::from(id);
        let cmd_queue = id == gen1::DQA_CMD_QUEUE;
        if cmd_queue {
            self.prph_write(SCD_EN_CTRL, 0);
        }
        self.prph_write(scd_queue_status_bits(q), SCD_ACT_EN);
        if !cmd_queue {
            self.prph_set(SCD_QUEUECHAIN_SEL, 1 << id);
        }
        self.prph_clear(SCD_AGGR_SEL, 1 << id);
        // Start at the ring's current index.
        let ssn = self.g1.q[usize::from(id)].as_ref().map_or(0, |t| t.write);
        self.fh_write(HBUS_TARG_WRPTR, wrptr_gen1(id, ssn));
        self.prph_write(scd_queue_rdptr(q), u32::from(ssn));
        let ctx = self.g1.scd_base + scd_context_queue_offset(q);
        self.write_mem(ctx, &[0, gen1::scd_ctx_reg2(64)]);
        self.prph_write(
            scd_queue_status_bits(q),
            (1 << SCD_QUEUE_STTS_REG_POS_ACTIVE) | (u32::from(fifo) << SCD_QUEUE_STTS_REG_POS_TXF) | (1 << SCD_QUEUE_STTS_REG_POS_WSL) | SCD_QUEUE_STTS_REG_MSK,
        );
        if cmd_queue {
            self.prph_write(SCD_EN_CTRL, 1 << id);
        }
    }

    /// `iwl_trans_pcie_txq_enable(.., cfg = NULL)` — the DQA way `mvm` enables
    /// every queue but the command queue: the host only puts the ring's read
    /// and write index at the start sequence number and tells `HBUS_TARG_WRPTR`;
    /// the scheduler registers are the firmware's, set by the `SCD_QUEUE_CFG`
    /// the caller sends next. (The 0x40-step SCD bug of `scd_bug` is only on
    /// cards without multi-queue RX; the 9000 family has it fixed.)
    pub(super) fn txq_enable_dqa1(&mut self, id: u16, ssn: u16) {
        let index = ssn & (RING - 1);
        if let Some(q) = self.g1.q[usize::from(id)].as_mut() {
            q.read = index;
            q.write = index;
        }
        self.fh_write(HBUS_TARG_WRPTR, wrptr_gen1(id, index));
    }

    /// `iwl_trans_pcie_txq_disable(.., configure_scd = false)` for one of our
    /// DQA queues: the ring is dropped; the firmware clears its scheduler
    /// entry on `SCD_QUEUE_CFG` with `SCD_CFG_DISABLE_QUEUE`.
    pub(super) fn txq_disable1(&mut self, id: u16) {
        self.g1.q[usize::from(id)] = None;
    }

    /// `iwl_pcie_tx_start`: after `ALIVE` the scheduler is configured and the
    /// DMA channels opened; the command queue goes on FIFO 7.
    pub(super) fn tx_start1(&mut self, from_alive: u32) -> Result<(), String> {
        let base = self.prph_read(SCD_SRAM_BASE_ADDR);
        if from_alive != 0 && base != from_alive {
            log!("scheduler base: ALIVE says {from_alive:#x}, the register {base:#x}");
        }
        self.g1.scd_base = base;
        let clear = alloc::vec![0u32; gen1::scd_clear_dwords(QUEUES as u32) as usize];
        if !self.write_mem(base + SCD_CONTEXT_MEM_LOWER_BOUND, &clear) {
            return Err(String::from("no MAC access to clear the scheduler context"));
        }
        let bc = self.g1.bc.as_ref().map_or(0, |m| m.phys);
        self.prph_write(SCD_DRAM_BASE_ADDR, (bc >> 10) as u32);
        self.txq_enable1(gen1::DQA_CMD_QUEUE, gen1::TX_FIFO_CMD);
        self.prph_write(SCD_TXFACT, 0xFF);
        for chan in 0..FH_TX_CHANNELS {
            self.fh_write(fh_tcsr_config(chan), FH_TCSR_TX_CONFIG_DMA_CHNL_ENABLE | FH_TCSR_TX_CONFIG_DMA_CREDIT_ENABLE);
        }
        if self.grab() {
            let v = self.regs.r32(FH_TX_CHICKEN_BITS_REG);
            self.regs.w32(FH_TX_CHICKEN_BITS_REG, v | FH_TX_CHICKEN_BITS_SCD_AUTO_RETRY_EN);
            self.release();
        }
        log!("scheduler at {base:#x}, command queue 0 on FIFO 7, byte counts at {bc:#x}");
        Ok(())
    }

    // -- stop ------------------------------------------------------------------------

    /// `iwl_trans_pcie_stop_device`: DMA off, the device reset, the MAC clock
    /// released, queues dropped.
    pub(super) fn stop_device1(&mut self) {
        let r = self.regs;
        r.w32(CSR_INT_MASK, 0);
        r.w32(CSR_INT, u32::MAX);
        // `iwl_pcie_tx_stop`: FIFOs off, the FH channels stopped.
        self.prph_write(SCD_TXFACT, 0);
        if self.grab() {
            for chan in 0..FH_TX_CHANNELS {
                r.w32(fh_tcsr_config(chan), 0);
            }
            self.release();
        }
        // `iwl_pcie_rx_stop`
        self.prph_write(RFH_RXF_DMA_CFG, 0);
        // `iwl_pcie_apm_stop_master` + sw reset + INIT_DONE cleared
        r.set(CSR_RESET, RESET_REG_FLAG_STOP_MASTER);
        let _ = r.poll(CSR_RESET, RESET_REG_FLAG_MASTER_DISABLED, RESET_REG_FLAG_MASTER_DISABLED, 100);
        r.clear(CSR_GP_CNTRL, GP_CNTRL_MAC_ACCESS_REQ);
        r.set(CSR_RESET, RESET_REG_FLAG_SW_RESET);
        delay_us(6_000);
        r.clear(CSR_GP_CNTRL, GP_CNTRL_INIT_DONE);
        r.w32(CSR_INT, u32::MAX);
        self.g1.running = false;
        self.g1.q.iter_mut().for_each(|q| *q = None);
        self.boot_memory_free(false);
    }

    // -- firmware loading ----------------------------------------------------------------

    /// Wait for the end of a service-channel transfer (the FH's TX interrupt
    /// cause), then acknowledge it.
    fn wait_fh_tx(&self, ms: u64) -> bool {
        let r = self.regs;
        let ok = wait_us(ms * 1000, || r.r32(CSR_FH_INT_STATUS) & 3 != 0 || r.r32(CSR_INT) & INT_BIT_FH_TX != 0);
        if ok {
            r.w32(CSR_FH_INT_STATUS, 3);
            r.w32(CSR_INT, INT_BIT_FH_TX);
        }
        ok
    }

    /// `iwl_pcie_load_firmware_chunk(_fh)`.
    fn load_chunk(&self, dst: u32, phys: u64, bytes: u32) -> Result<(), String> {
        let r = self.regs;
        r.w32(CSR_FH_INT_STATUS, 3);
        r.w32(CSR_INT, INT_BIT_FH_TX);
        if !self.grab() {
            return Err(String::from("no MAC access to load a firmware chunk"));
        }
        let ch = FH_SRVC_CHNL;
        r.w32(fh_tcsr_config(ch), FH_TCSR_TX_CONFIG_DMA_CHNL_PAUSE);
        r.w32(fh_srvc_sram_addr(ch), dst);
        r.w32(fh_tfdib_ctrl0(ch), (phys as u32) & FH_MEM_TFDIB_DRAM_ADDR_LSB_MSK);
        r.w32(fh_tfdib_ctrl1(ch), ((((phys >> 32) & 0xF) as u32) << FH_MEM_TFDIB_REG1_ADDR_BITSHIFT) | bytes);
        r.w32(
            fh_tcsr_buf_sts(ch),
            (1 << FH_TCSR_BUF_STS_POS_TB_NUM) | (1 << FH_TCSR_BUF_STS_POS_TB_IDX) | FH_TCSR_BUF_STS_TFDB_VALID,
        );
        r.w32(
            fh_tcsr_config(ch),
            FH_TCSR_TX_CONFIG_DMA_CHNL_ENABLE | FH_TCSR_TX_CONFIG_DMA_CREDIT_DISABLE | FH_TCSR_TX_CONFIG_CIRQ_HOST_ENDTFD,
        );
        self.release();
        if self.wait_fh_tx(5_000) {
            Ok(())
        } else {
            Err(alloc::format!(
                "firmware chunk to {dst:#x} ({bytes} bytes) did not finish in 5 s (CSR_INT {:#x}, FH_INT {:#x})",
                r.r32(CSR_INT),
                r.r32(CSR_FH_INT_STATUS)
            ))
        }
    }

    /// `iwl_pcie_load_section`: one section in chunks of at most 128 KiB.
    fn load_section(&self, index: usize, section: &Section<'_>) -> Result<(), String> {
        let chunk = FH_MEM_TB_MAX_LENGTH.min(section.data.len()).max(1);
        let buffer = Mem::new(chunk).map_err(String::from)?;
        let mut done = 0usize;
        while done < section.data.len() {
            let n = chunk.min(section.data.len() - done);
            let dst = section.offset.wrapping_add(done as u32);
            let extended = (FW_MEM_EXTENDED_START..=FW_MEM_EXTENDED_END).contains(&dst);
            if extended {
                self.prph_set(LMPM_CHICK, LMPM_CHICK_EXTENDED_ADDR_SPACE);
            }
            buffer.bytes()[..n].copy_from_slice(&section.data[done..done + n]);
            let result = self.load_chunk(dst, buffer.phys, n as u32);
            if extended {
                self.prph_clear(LMPM_CHICK, LMPM_CHICK_EXTENDED_ADDR_SPACE);
            }
            result.map_err(|e| alloc::format!("section {index}: {e}"))?;
            done += n;
        }
        Ok(())
    }

    /// `iwl_pcie_load_cpu_sections_8000`: the sections of one CPU, up to a
    /// separator, each acknowledged to the firmware in `FH_UCODE_LOAD_STATUS`.
    fn load_cpu(&self, sections: &[Section<'_>], cpu: u8, first: &mut usize) -> Result<(), String> {
        let shift = if cpu == 1 { 0 } else { 16 };
        if cpu == 1 {
            *first = 0;
        } else {
            *first += 1;
        }
        let mut sec_num: u32 = 1;
        let mut last = 0usize;
        for i in *first..sections.len() {
            last = i;
            let s = &sections[i];
            if s.data.is_empty() || s.offset == CPU1_CPU2_SEPARATOR || s.offset == PAGING_SEPARATOR {
                break;
            }
            self.load_section(i, s)?;
            if self.grab() {
                let v = self.regs.r32(FH_UCODE_LOAD_STATUS);
                self.regs.w32(FH_UCODE_LOAD_STATUS, v | (sec_num << shift));
                self.release();
            }
            sec_num = (sec_num << 1) | 1;
        }
        *first = last;
        self.fh_write(FH_UCODE_LOAD_STATUS, if cpu == 1 { 0xFFFF } else { 0xFFFF_FFFF });
        Ok(())
    }

    /// `iwl_pcie_load_given_ucode_8000`.
    fn load_image(&self, sections: &[Section<'_>]) -> Result<(), String> {
        self.prph_write(WFPM_GP2, 0x0101_0101);
        // release the CPU reset
        self.prph_write(RELEASE_CPU_RESET, RELEASE_CPU_RESET_BIT);
        let mut first = 0usize;
        self.load_cpu(sections, 1, &mut first)?;
        log!("CPU1 sections loaded (up to #{first})");
        self.load_cpu(sections, 2, &mut first)?;
        log!("CPU2 sections loaded (up to #{first})");
        Ok(())
    }

    /// `iwl_trans_pcie_start_hw` + `iwl_trans_pcie_start_fw` of a gen1 card:
    /// ownership, reset, the MAC clock, the queues, the image.
    pub(super) fn start_fw1(&mut self, sections: &[Section<'_>], phy_cfg: u32) -> Result<(), String> {
        self.start_hw().map_err(String::from)?;
        let r = self.regs;
        if self.family.mq_rx() {
            // `iwl_pcie_conf_msix_hw` without MSI-X: the multi-queue RX wants MSI mode.
            self.prph_write(UREG_CHICK, UREG_CHICK_MSI_ENABLE);
        }
        if !self.prepare_card_hw() {
            return Err(String::from("the card did not become ready (another owner? CSME)"));
        }
        r.w32(CSR_INT_MASK, 0);
        r.w32(CSR_INT, u32::MAX);
        if r.r32(CSR_GP_CNTRL) & GP_CNTRL_HW_RF_KILL_SW == 0 {
            log!("the hardware radio switch is off (rfkill); booting anyway");
        }
        r.w32(CSR_UCODE_DRV_GP1_CLR, UCODE_SW_BIT_RFKILL);
        r.w32(CSR_UCODE_DRV_GP1_CLR, UCODE_DRV_GP1_BIT_CMD_BLOCKED);
        r.w32(CSR_INT, u32::MAX);
        // `iwl_pcie_nic_init`
        if !self.apm_init() {
            return Err(String::from("the MAC clock did not start (CSR_GP_CNTRL)"));
        }
        self.nic_config(phy_cfg);
        self.rx_init1()?;
        self.tx_init1()?;
        r.set(CSR_MAC_SHADOW_REG_CTRL, 0x800F_FFFF);
        // only the FH TX cause matters while the image loads
        r.w32(CSR_INT_MASK, INT_BIT_FH_TX);
        r.w32(CSR_UCODE_DRV_GP1_CLR, UCODE_SW_BIT_RFKILL);
        self.load_image(sections)?;
        r.w32(CSR_INT_MASK, 0);
        Ok(())
    }

    // -- commands -------------------------------------------------------------------------

    /// Send a command and wait for its answer (`iwl_pcie_enqueue_hcmd`).
    /// Group 0 goes out with the short header, other groups with the wide one.
    pub(super) fn send1(&mut self, group: u8, opcode: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
        let (index, seq) = {
            let Some(q) = self.g1.q[0].as_ref() else { return Err(String::from("the command queue is not there")) };
            (q.write, queue::sequence(queue::CMD_QUEUE, q.write))
        };
        let mut bytes = Vec::with_capacity(8 + payload.len());
        if group == 0 {
            bytes.extend_from_slice(&queue::short_header(opcode, seq));
        } else {
            bytes.extend_from_slice(&queue::wide_header(group, opcode, seq, payload.len() as u16, 0));
        }
        bytes.extend_from_slice(payload);
        {
            let Some(q) = self.g1.q[0].as_mut() else { return Err(String::from("the command queue is not there")) };
            q.push(&bytes).map_err(|e| alloc::format!("command {group:#x}/{opcode:#04x}: {e}"))?;
        }
        let write = self.g1.q[0].as_ref().map_or(0, |q| q.write);
        self.kick(queue::CMD_QUEUE, write);
        let mut answer = None;
        let _ = wait_us(2_000_000, || {
            self.poll_rx();
            if let Some(i) = self.responses.iter().position(|p| p.sequence == seq) {
                answer = self.responses.remove(i);
                if let Some(q) = self.g1.q[0].as_mut() {
                    q.reclaim_to(index + 1);
                }
                return true;
            }
            self.check_errors();
            self.dead
        });
        match answer {
            Some(p) => Ok(p.data),
            None if self.dead => Err(alloc::format!("command {group:#x}/{opcode:#04x}: the firmware died")),
            None => {
                self.counters.timeouts += 1;
                Err(alloc::format!("command {group:#x}/{opcode:#04x}: no answer in 2 s"))
            }
        }
    }

    /// Put a frame's device command on station queue `id`, update the byte
    /// count and ring the doorbell. `frame_len`: bytes of the 802.11 frame;
    /// `sta`: the station the byte-count entry names.
    pub(super) fn push_frame1(&mut self, id: u16, bytes: &mut [u8], frame_len: u16, sta: u8) -> Result<(), &'static str> {
        let g = &mut self.g1;
        let Some(q) = g.q[usize::from(id)].as_mut() else { return Err("queue not enabled") };
        if !q.has_room() {
            return Err("queue full");
        }
        // The scratch area sits in the first buffer: tell the firmware where.
        let scratch = q.next_first_tb() + gen1::TX_SCRATCH_AT as u64;
        bytes[gen1::TX_DRAM_PTR_AT..gen1::TX_DRAM_PTR_AT + 4].copy_from_slice(&(scratch as u32).to_le_bytes());
        bytes[gen1::TX_DRAM_PTR_AT + 4] = ((scratch >> 32) & 0xF) as u8;
        let index = q.push(bytes)?;
        if let Some(bc) = g.bc.as_ref() {
            let entry = gen1::byte_count_entry(frame_len, sta);
            let at = (usize::from(id) * (usize::from(RING) + 64) + usize::from(index)) * 2;
            bc.w16(at, entry);
            if index < 64 {
                bc.w16(at + usize::from(RING) * 2, entry);
            }
        }
        let write = q.write;
        self.kick(id, write);
        Ok(())
    }
}
