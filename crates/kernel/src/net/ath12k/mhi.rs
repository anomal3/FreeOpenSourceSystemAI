//! MHI host: boots the card's firmware over BHI/BHIe and then carries QRTR
//! packets on channels 20/21 (the layouts and the order are in
//! `ath12k::mhi`; this is the part that touches memory and registers).
//!
//! Everything is polled from the driver's task: the card writes its event
//! rings into host memory whether or not an MSI follows, and the task looks
//! at them every millisecond while it waits for something.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use ath12k::mhi::{self as proto, ChanCtxt, Ee, Element, EventCtxt, State, cc, pkt, wcn7850 as cfg};

use super::hw::{Bar, Mem};

/// Offsets inside the context page(s).
const CHAN_CTXT_AT: usize = 0;
const ER_CTXT_AT: usize = 8192;
const CMD_CTXT_AT: usize = 8192 + 256;
const CTXT_BYTES: usize = 3 * 4096;

/// Receive buffers on channel 21 and their size.
const RX_BUFFERS: usize = 32;
const RX_LEN: usize = cfg::BUF_LEN;
/// Transmit buffers on channel 20 (a QMI message with a 6 KiB board data
/// chunk is the largest thing we send).
const TX_BUFFERS: usize = 8;
const TX_LEN: usize = 8192;

/// A ring of 16-byte elements in its own memory.
struct Ring {
    mem: Mem,
    elements: usize,
    rp: usize,
    wp: usize,
}

impl Ring {
    fn new(elements: usize) -> Result<Self, String> {
        let bytes = elements * proto::ELEMENT_LEN;
        let mem = Mem::new(bytes, proto::ring_alignment(elements).max(4096))?;
        Ok(Self { mem, elements, rp: 0, wp: 0 })
    }

    fn addr(&self, index: usize) -> u64 {
        self.mem.phys + (index * proto::ELEMENT_LEN) as u64
    }

    fn read(&self, index: usize) -> Element {
        let mut raw = [0u8; 16];
        self.mem.get(index * proto::ELEMENT_LEN, &mut raw);
        Element::from_bytes(&raw)
    }

    fn write(&self, index: usize, element: Element) {
        self.mem.put(index * proto::ELEMENT_LEN, &element.to_bytes());
    }
}

/// What the event rings said, for the boot loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    State(State),
    Ee(Ee),
    Command { ptr: u64, code: u32 },
}

/// The MHI side of the card.
pub struct Mhi {
    ctx: Mem,
    er: [Ring; 2],
    cmd: Ring,
    ul: Ring,
    dl: Ring,
    rx: Mem,
    tx: Mem,
    /// Receive buffer behind each element of the DL ring.
    dl_slot: [usize; cfg::CH_ELEMENTS],
    /// Transmit buffers in flight.
    tx_busy: usize,
    tx_next: usize,
    chdb: u32,
    erdb: u32,
    bhi: usize,
    bhie: usize,
    /// BHIe image segments and the vector table (kept while the card loads).
    fbc: Vec<Mem>,
    fbc_table: Option<Mem>,
    pub ee: Ee,
    pub state: State,
    /// Packets received on channel 21.
    pub inbox: VecDeque<Vec<u8>>,
    /// Notes the boot loop has not looked at yet.
    notes: VecDeque<Note>,
    pub channels_up: bool,
    pub counters: Counters,
}

/// For `ath12k diag`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counters {
    pub events: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub bad_events: u64,
    pub overflows: u64,
}

fn wait_until(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let until = crate::time::uptime_ms() + ms;
    loop {
        if done() {
            return true;
        }
        if crate::time::uptime_ms() > until {
            return false;
        }
        crate::sched::sleep_ms(1);
    }
}

impl Mhi {
    /// Allocate the host side.
    pub fn new(bar: &Bar) -> Result<Self, String> {
        let bhi = bar.r(proto::BHIOFF) as usize;
        let bhie = bar.r(proto::BHIEOFF) as usize;
        Ok(Self {
            ctx: Mem::new(CTXT_BYTES, 4096)?,
            er: [Ring::new(cfg::ER_CTRL_ELEMENTS)?, Ring::new(cfg::ER_DATA_ELEMENTS)?],
            cmd: Ring::new(cfg::CMD_ELEMENTS)?,
            ul: Ring::new(cfg::CH_ELEMENTS)?,
            dl: Ring::new(cfg::CH_ELEMENTS)?,
            rx: Mem::new(RX_BUFFERS * RX_LEN, 4096)?,
            tx: Mem::new(TX_BUFFERS * TX_LEN, 4096)?,
            dl_slot: [0; cfg::CH_ELEMENTS],
            tx_busy: 0,
            tx_next: 0,
            chdb: 0,
            erdb: 0,
            bhi,
            bhie,
            fbc: Vec::new(),
            fbc_table: None,
            ee: Ee::Other(0xff),
            state: State::Other(0xff),
            inbox: VecDeque::new(),
            notes: VecDeque::new(),
            channels_up: false,
            counters: Counters::default(),
        })
    }

    /// Execution environment and state as the registers say now.
    pub fn read_ee_state(&self, bar: &Bar) -> (Ee, State, u32) {
        let status = bar.r(proto::MHISTATUS);
        (Ee::from_u32(bar.r(self.bhi + proto::BHI_EXECENV)), State::of_status(status), status)
    }

    /// Registers worth a line in the log when something is stuck.
    pub fn registers(&self, bar: &Bar) -> String {
        alloc::format!(
            "MHIVER {:#x} MHICFG {:#x} MHICTRL {:#x} MHISTATUS {:#x} BHI@{:#x}: EXECENV {} STATUS {:#x} ERRCODE {:#x} ERRDBG {:#x}/{:#x}/{:#x} SERIAL {:#x}; BHIe@{:#x}: TXVECSTATUS {:#x}",
            bar.r(proto::MHIVER),
            bar.r(proto::MHICFG),
            bar.r(proto::MHICTRL),
            bar.r(proto::MHISTATUS),
            self.bhi,
            bar.r(self.bhi + proto::BHI_EXECENV),
            bar.r(self.bhi + proto::BHI_STATUS),
            bar.r(self.bhi + proto::BHI_ERRCODE),
            bar.r(self.bhi + proto::BHI_ERRDBG1),
            bar.r(self.bhi + proto::BHI_ERRDBG2),
            bar.r(self.bhi + proto::BHI_ERRDBG3),
            bar.r(self.bhi + proto::BHI_SERIALNU),
            self.bhie,
            bar.r(self.bhie + proto::BHIE_TXVECSTATUS_OFFS),
        )
    }

    fn session_id() -> u32 {
        let mut id = (crate::time::uptime_ms() as u32).wrapping_mul(2_654_435_761) & proto::SEQUENCE_MASK;
        if id == 0 {
            id = 1;
        }
        id
    }

    /// Boot the firmware: BHI for the boot loader, READY, M0, BHIe for the
    /// image, mission mode. `amss` is the whole `amss.bin`.
    pub fn power_up(&mut self, bar: &Bar, amss: &[u8], log: &mut impl FnMut(String)) -> Result<(), String> {
        let bhi = self.bhi;
        if bhi == 0 || bhi + 0x100 > bar.len() {
            return Err(alloc::format!("BHI offset {bhi:#x} makes no sense; {}", self.registers(bar)));
        }
        bar.w(bhi + proto::BHI_INTVEC, 0);
        let (ee, state, status) = self.read_ee_state(bar);
        log(alloc::format!(
            "MHI: version {:#x}, EE {} state {} (MHISTATUS {status:#x}), BHI at {bhi:#x}, BHIe at {:#x}",
            bar.r(proto::MHIVER),
            ee.name(),
            state.name(),
            self.bhie
        ));
        if state == State::SysErr {
            bar.w(proto::MHICTRL, proto::ctrl_request(0));
            if !wait_until(cfg::TIMEOUT_MS * 5, || bar.r(proto::MHICTRL) & proto::MHICTRL_RESET == 0) {
                return Err(alloc::format!("MHI stays in SYS_ERR after reset; {}", self.registers(bar)));
            }
            bar.w(bhi + proto::BHI_INTVEC, 0);
            log(String::from("MHI: SYS_ERR cleared by MHI reset"));
        }
        let (ee, _, _) = self.read_ee_state(bar);
        if ee.loads_firmware() || ee == Ee::Pthru {
            self.load_sbl(bar, amss, log)?;
            self.prepare_bhie(amss, log)?;
        } else if ee.mission() {
            log(alloc::format!("MHI: the card is already in {} (no reset to PBL); going to READY", ee.name()));
        } else {
            return Err(alloc::format!("MHI: EE {} cannot be powered up; {}", ee.name(), self.registers(bar)));
        }
        self.ready(bar, log)?;

        // From here the control event ring speaks: M0, then SBL (start the
        // BHIe download), then AMSS.
        let started = crate::time::uptime_ms();
        let mut bhie_started = false;
        loop {
            self.pump(bar);
            while let Some(note) = self.notes.pop_front() {
                match note {
                    Note::State(state) => log(alloc::format!("MHI: state change to {}", state.name())),
                    Note::Ee(ee) => log(alloc::format!("MHI: execution environment {}", ee.name())),
                    Note::Command { .. } => {}
                }
                if note == Note::State(State::SysErr) {
                    return Err(alloc::format!("MHI: the card reports SYS_ERR; {}", self.registers(bar)));
                }
            }
            let (ee, state, _) = self.read_ee_state(bar);
            if ee == Ee::Sbl && !bhie_started && !self.fbc.is_empty() {
                bhie_started = true;
                self.load_amss(bar, log)?;
            }
            if ee.mission() && matches!(state, State::M0 | State::Ready) {
                self.ee = ee;
                log(alloc::format!(
                    "MHI: mission mode ({}) after {} ms; BHI serial {:#x}",
                    ee.name(),
                    crate::time::uptime_ms() - started,
                    bar.r(bhi + proto::BHI_SERIALNU)
                ));
                break;
            }
            if ee == Ee::Rddm {
                return Err(alloc::format!("MHI: the firmware crashed into RAM dump mode (RDDM); {}", self.registers(bar)));
            }
            if crate::time::uptime_ms() - started > 60_000 {
                return Err(alloc::format!(
                    "MHI: no mission mode in 60 s (EE {}, state {}); {}",
                    ee.name(),
                    state.name(),
                    self.registers(bar)
                ));
            }
            crate::sched::sleep_ms(1);
        }
        // The image is in the card now.
        self.fbc.clear();
        self.fbc_table = None;
        self.mission(bar, log)
    }

    /// BHI: the first 512 KiB (the secondary boot loader).
    fn load_sbl(&mut self, bar: &Bar, amss: &[u8], log: &mut impl FnMut(String)) -> Result<(), String> {
        let size = proto::SBL_SIZE.min(amss.len());
        let image = Mem::new(size, 4096)?;
        image.put(0, &amss[..size]);
        let bhi = self.bhi;
        let session = Self::session_id();
        bar.w(bhi + proto::BHI_STATUS, 0);
        bar.w(bhi + proto::BHI_IMGADDR_HIGH, (image.phys >> 32) as u32);
        bar.w(bhi + proto::BHI_IMGADDR_LOW, image.phys as u32);
        bar.w(bhi + proto::BHI_IMGSIZE, size as u32);
        bar.w(bhi + proto::BHI_IMGTXDB, session);
        let started = crate::time::uptime_ms();
        let mut status = 0;
        let done = wait_until(10_000, || {
            status = proto::status_field(bar.r(bhi + proto::BHI_STATUS));
            status != 0
        });
        if !done || status != proto::BHI_STATUS_SUCCESS {
            return Err(alloc::format!(
                "BHI: the boot loader ({size} bytes at {:#x}) was {} after {} ms; {}",
                image.phys,
                if done { "refused" } else { "not taken" },
                crate::time::uptime_ms() - started,
                self.registers(bar)
            ));
        }
        log(alloc::format!("BHI: boot loader ({} KiB) taken in {} ms", size / 1024, crate::time::uptime_ms() - started));
        // Linux frees the BHI buffer right after; the SBL is running from
        // the card's own memory now.
        drop(image);
        Ok(())
    }

    /// Fill the BHIe vector table while SBL starts.
    fn prepare_bhie(&mut self, amss: &[u8], log: &mut impl FnMut(String)) -> Result<(), String> {
        let image = &amss[proto::bhie_image_offset(amss)..];
        let count = proto::bhie_segments(image.len());
        let table = Mem::new(count * 16, 4096)?;
        for (index, chunk) in image.chunks(proto::SEGMENT_SIZE).enumerate() {
            let segment = Mem::new(proto::SEGMENT_SIZE, 4096)?;
            segment.put(0, chunk);
            table.put(index * 16, &proto::bhie_vector(segment.phys, chunk.len() as u64));
            self.fbc.push(segment);
        }
        log(alloc::format!("BHIe: {} bytes of amss.bin in {count} segments of 512 KiB, table at {:#x}", image.len(), table.phys));
        self.fbc_table = Some(table);
        Ok(())
    }

    /// BHIe transfer of the firmware image (after EE SBL).
    fn load_amss(&mut self, bar: &Bar, log: &mut impl FnMut(String)) -> Result<(), String> {
        let Some(table) = &self.fbc_table else {
            return Err(String::from("BHIe: no vector table"));
        };
        let bhie = self.bhie;
        let sequence = Self::session_id();
        bar.w(bhie + proto::BHIE_TXVECADDR_HIGH_OFFS, (table.phys >> 32) as u32);
        bar.w(bhie + proto::BHIE_TXVECADDR_LOW_OFFS, table.phys as u32);
        bar.w(bhie + proto::BHIE_TXVECSIZE_OFFS, (self.fbc.len() * 16) as u32);
        let db = bar.r(bhie + proto::BHIE_TXVECDB_OFFS) & !proto::SEQUENCE_MASK;
        bar.w(bhie + proto::BHIE_TXVECDB_OFFS, db | sequence);
        let started = crate::time::uptime_ms();
        let mut status = 0;
        let done = wait_until(30_000, || {
            status = proto::status_field(bar.r(bhie + proto::BHIE_TXVECSTATUS_OFFS));
            status != 0
        });
        if !done || status != proto::BHIE_STATUS_XFER_COMPL {
            return Err(alloc::format!(
                "BHIe: the firmware image was {} after {} ms; {}",
                if done { "refused" } else { "not taken" },
                crate::time::uptime_ms() - started,
                self.registers(bar)
            ));
        }
        log(alloc::format!("BHIe: firmware image taken in {} ms", crate::time::uptime_ms() - started));
        Ok(())
    }

    /// RESET → READY: contexts, event rings, M0 (Linux `mhi_ready_state_transition`).
    fn ready(&mut self, bar: &Bar, log: &mut impl FnMut(String)) -> Result<(), String> {
        let started = crate::time::uptime_ms();
        if !wait_until(10_000, || bar.r(proto::MHICTRL) & proto::MHICTRL_RESET == 0) {
            return Err(alloc::format!("MHI: the card did not clear RESET; {}", self.registers(bar)));
        }
        if !wait_until(20_000, || bar.r(proto::MHISTATUS) & proto::MHISTATUS_READY != 0) {
            return Err(alloc::format!("MHI: the card did not become READY; {}", self.registers(bar)));
        }
        // Contexts: every channel disabled, the two IPCR channels described.
        let empty = ChanCtxt {
            state: proto::CH_STATE_DISABLED,
            brstmode: proto::DB_BRST_DISABLE,
            pollcfg: 0,
            chtype: 0,
            erindex: 0,
            rbase: 0,
            rlen: 0,
            rp: 0,
            wp: 0,
        };
        for channel in 0..cfg::MAX_CHANNELS {
            self.ctx.put(CHAN_CTXT_AT + channel * proto::CTXT_LEN, &empty.to_bytes());
        }
        for (index, (msi, intmod)) in [(cfg::ER_CTRL_MSI, 0), (cfg::ER_DATA_MSI, cfg::ER_DATA_INTMOD_MS)].into_iter().enumerate() {
            let ring = &mut self.er[index];
            ring.rp = 0;
            ring.wp = 0;
            let bytes = EventCtxt {
                intmod_ms: intmod,
                msivec: msi,
                rbase: ring.mem.phys,
                rlen: (ring.elements * proto::ELEMENT_LEN) as u64,
            }
            .to_bytes();
            self.ctx.put(ER_CTXT_AT + index * proto::CTXT_LEN, &bytes);
        }
        self.cmd.rp = 0;
        self.cmd.wp = 0;
        self.ctx.put(
            CMD_CTXT_AT,
            &proto::cmd_ctxt(self.cmd.mem.phys, (self.cmd.elements * proto::ELEMENT_LEN) as u64),
        );
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);

        // mhi_init_mmio
        self.chdb = bar.r(proto::CHDBOFF);
        self.erdb = bar.r(proto::ERDBOFF);
        if self.chdb as usize + 8 * 128 > bar.len() || self.erdb as usize + 16 > bar.len() {
            return Err(alloc::format!("MHI: doorbells at {:#x}/{:#x} outside the BAR", self.chdb, self.erdb));
        }
        let writes = proto::mmio_writes(
            self.ctx.phys + CHAN_CTXT_AT as u64,
            self.ctx.phys + ER_CTXT_AT as u64,
            self.ctx.phys + CMD_CTXT_AT as u64,
            (1u64 << 36) - 1,
        );
        for (reg, value) in writes {
            bar.w(reg, value);
        }
        let mhicfg = bar.r(proto::MHICFG);
        bar.w(proto::MHICFG, proto::mhicfg_with_rings(mhicfg, 2, 0));

        // Software event rings: the write pointer at the last element.
        for index in 0..2 {
            let ring = &mut self.er[index];
            ring.wp = ring.elements - 1;
            let wp = ring.addr(ring.wp);
            self.ctx.w64(ER_CTXT_AT + index * proto::CTXT_LEN + proto::CTXT_WP, wp);
            bar.doorbell(proto::doorbell(self.erdb, index), wp);
        }
        bar.w(proto::MHICTRL, proto::ctrl_request(2));
        log(alloc::format!(
            "MHI: READY in {} ms; contexts at {:#x}, channel doorbells {:#x}, event doorbells {:#x}; M0 requested",
            crate::time::uptime_ms() - started,
            self.ctx.phys,
            self.chdb,
            self.erdb
        ));
        Ok(())
    }

    /// Mission mode: keep the device awake, start channels 20 and 21, give
    /// channel 21 its receive buffers.
    fn mission(&mut self, bar: &Bar, log: &mut impl FnMut(String)) -> Result<(), String> {
        // Device wake (doorbell 127) asserted for good: the driver never
        // lets the card sleep (no runtime power management here).
        bar.doorbell(proto::doorbell(self.chdb, proto::DEV_WAKE_DB), 1);
        // Event rings again (Linux rings all of them in M0 of mission mode).
        for index in 0..2 {
            let wp = self.ctx.r64(ER_CTXT_AT + index * proto::CTXT_LEN + proto::CTXT_WP);
            bar.doorbell(proto::doorbell(self.erdb, index), wp);
        }
        for (channel, inbound) in [(cfg::CH_IPCR_UL, false), (cfg::CH_IPCR_DL, true)] {
            let ring = if inbound { &mut self.dl } else { &mut self.ul };
            ring.rp = 0;
            ring.wp = 0;
            let context = ChanCtxt {
                state: proto::CH_STATE_ENABLED,
                brstmode: proto::DB_BRST_DISABLE,
                pollcfg: 0,
                chtype: if inbound { proto::CH_TYPE_INBOUND } else { proto::CH_TYPE_OUTBOUND },
                erindex: cfg::CH_EVENT_RING,
                rbase: ring.mem.phys,
                rlen: (ring.elements * proto::ELEMENT_LEN) as u64,
                rp: ring.mem.phys,
                wp: ring.mem.phys,
            };
            self.ctx.put(CHAN_CTXT_AT + channel * proto::CTXT_LEN, &context.to_bytes());
            let code = self.command(bar, Element::command(pkt::START_CHAN_CMD, channel as u32))?;
            if code != cc::SUCCESS {
                return Err(alloc::format!("MHI: START of channel {channel} answered with code {code}"));
            }
        }
        for slot in 0..RX_BUFFERS {
            self.give_rx(slot);
        }
        self.ring_channel(bar, cfg::CH_IPCR_DL);
        self.channels_up = true;
        log(alloc::format!("MHI: channels 20/21 (IPCR) started, {RX_BUFFERS} receive buffers of {RX_LEN} bytes"));
        Ok(())
    }

    fn command(&mut self, bar: &Bar, element: Element) -> Result<u32, String> {
        let at = self.cmd.wp;
        let addr = self.cmd.addr(at);
        self.cmd.write(at, element);
        self.cmd.wp = proto::next(at, self.cmd.elements);
        let wp = self.cmd.addr(self.cmd.wp);
        self.ctx.w64(CMD_CTXT_AT + proto::CTXT_WP, wp);
        bar.doorbell(proto::CRDB_LOWER, wp);
        let until = crate::time::uptime_ms() + cfg::TIMEOUT_MS * 5;
        loop {
            self.pump(bar);
            if let Some(position) =
                self.notes.iter().position(|note| matches!(note, Note::Command { ptr, .. } if *ptr == addr))
            {
                if let Some(Note::Command { code, .. }) = self.notes.remove(position) {
                    return Ok(code);
                }
            }
            if crate::time::uptime_ms() > until {
                return Err(alloc::format!("MHI: no completion for command {:#x}; {}", element.dword1, self.registers(bar)));
            }
            crate::sched::sleep_ms(1);
        }
    }

    fn give_rx(&mut self, slot: usize) {
        let at = self.dl.wp;
        let addr = self.rx.phys + (slot * RX_LEN) as u64;
        self.dl.write(at, Element::transfer(addr, RX_LEN as u32));
        self.dl_slot[at] = slot;
        self.dl.wp = proto::next(at, self.dl.elements);
    }

    fn ring_channel(&self, bar: &Bar, channel: usize) {
        let ring = if channel == cfg::CH_IPCR_DL { &self.dl } else { &self.ul };
        let wp = ring.addr(ring.wp);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.ctx.w64(CHAN_CTXT_AT + channel * proto::CTXT_LEN + proto::CTXT_WP, wp);
        bar.doorbell(proto::doorbell(self.chdb, channel), wp);
    }

    /// Send one QRTR packet on channel 20.
    pub fn send(&mut self, bar: &Bar, packet: &[u8]) -> Result<(), String> {
        if !self.channels_up {
            return Err(String::from("MHI channels are not up"));
        }
        if packet.len() > TX_LEN {
            return Err(alloc::format!("a {}-byte packet does not fit a transmit buffer", packet.len()));
        }
        if !wait_until(2_000, || {
            self.pump(bar);
            self.tx_busy < TX_BUFFERS
        }) {
            return Err(String::from("MHI: the card does not take packets on channel 20"));
        }
        let slot = self.tx_next;
        self.tx_next = (self.tx_next + 1) % TX_BUFFERS;
        self.tx.put(slot * TX_LEN, packet);
        let at = self.ul.wp;
        self.ul.write(at, Element::transfer(self.tx.phys + (slot * TX_LEN) as u64, packet.len() as u32));
        self.ul.wp = proto::next(at, self.ul.elements);
        self.tx_busy += 1;
        self.counters.tx_packets += 1;
        self.ring_channel(bar, cfg::CH_IPCR_UL);
        Ok(())
    }

    /// Look at both event rings and act on what came.
    pub fn pump(&mut self, bar: &Bar) {
        for index in 0..2 {
            let ctx_at = ER_CTXT_AT + index * proto::CTXT_LEN;
            let device_rp = self.ctx.r64(ctx_at + proto::CTXT_RP);
            let Some(until) = proto::index_of(device_rp, self.er[index].mem.phys, self.er[index].elements) else {
                self.counters.bad_events += 1;
                continue;
            };
            let mut count = 0;
            while self.er[index].rp != until {
                let element = self.er[index].read(self.er[index].rp);
                self.handle(bar, element);
                let ring = &mut self.er[index];
                ring.wp = proto::next(ring.wp, ring.elements);
                ring.rp = proto::next(ring.rp, ring.elements);
                let wp = ring.addr(ring.wp);
                self.ctx.w64(ctx_at + proto::CTXT_WP, wp);
                count += 1;
            }
            if count > 0 {
                self.counters.events += count;
                let wp = self.ctx.r64(ctx_at + proto::CTXT_WP);
                bar.doorbell(proto::doorbell(self.erdb, index), wp);
            }
        }
    }

    fn handle(&mut self, bar: &Bar, element: Element) {
        match element.kind() {
            pkt::STATE_CHANGE_EVENT => {
                let state = State::from_u32(element.state());
                self.state = state;
                self.notes.push_back(Note::State(state));
            }
            pkt::EE_EVENT => {
                let ee = Ee::from_u32(element.state());
                self.ee = ee;
                self.notes.push_back(Note::Ee(ee));
            }
            pkt::CMD_COMPLETION_EVENT => {
                self.notes.push_back(Note::Command { ptr: element.ptr, code: element.code() });
            }
            pkt::TX_EVENT => self.transfer_done(bar, element),
            _ => self.counters.bad_events += 1,
        }
    }

    fn transfer_done(&mut self, bar: &Bar, element: Element) {
        let channel = element.channel() as usize;
        let code = element.code();
        if !matches!(code, cc::EOT | cc::EOB | cc::OVERFLOW) {
            // OOB / DB_MODE: ring the doorbell again if the ring has work.
            if channel == cfg::CH_IPCR_UL || channel == cfg::CH_IPCR_DL {
                self.ring_channel(bar, channel);
            }
            return;
        }
        if code == cc::OVERFLOW {
            self.counters.overflows += 1;
        }
        if channel == cfg::CH_IPCR_UL {
            let Some(done) = proto::index_of(element.ptr, self.ul.mem.phys, self.ul.elements) else {
                self.counters.bad_events += 1;
                return;
            };
            // Every element up to and including `done` is finished.
            while self.ul.rp != proto::next(done, self.ul.elements) && self.tx_busy > 0 {
                self.ul.rp = proto::next(self.ul.rp, self.ul.elements);
                self.tx_busy -= 1;
            }
        } else if channel == cfg::CH_IPCR_DL {
            let Some(done) = proto::index_of(element.ptr, self.dl.mem.phys, self.dl.elements) else {
                self.counters.bad_events += 1;
                return;
            };
            let slot = self.dl_slot[done];
            let len = (element.len() as usize).min(RX_LEN);
            let mut packet = alloc::vec![0u8; len];
            self.rx.get(slot * RX_LEN, &mut packet);
            self.inbox.push_back(packet);
            self.counters.rx_packets += 1;
            self.dl.rp = proto::next(done, self.dl.elements);
            self.give_rx(slot);
            self.ring_channel(bar, cfg::CH_IPCR_DL);
        } else {
            self.counters.bad_events += 1;
        }
    }
}
