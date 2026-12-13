//! Qualcomm Atheros ath9k Wi-Fi, AR9002 family: AR9285 (ASUS K53SD and
//! countless laptops of 2009–2013), AR9280/AR9220, AR9287, AR2427.
//!
//! # Split
//!
//! Everything that is a number or a register sequence — initvals, EEPROM
//! maps, synthesizer, reset, calibrations, descriptors, rates — lives in the
//! host-tested `ath9k-hw` crate (transcribed from Linux ath9k, ISC). This
//! file is the kernel side: PCI, the MMIO window, DMA rings, and the
//! [`wifi::radio::Radio`] contract the Wi-Fi station drives.
//!
//! # How the card is driven
//!
//! * Polled: the MAC interrupt line is never enabled (`AR_IER` = 0, INTx off
//!   in PCI command). [`Radio::receive`] and [`Radio::tick`] reap the rings.
//! * Receive: a ring of 4 KiB buffers chained by `ds_link` as Linux's
//!   `recv.c` does for pre-EDMA chips — one processed descriptor is held
//!   back, because the DMA engine re-reads the link of the last descriptor
//!   it used.
//! * Transmit: one hardware queue (QCU/DCU 1, best effort) with a chain of
//!   descriptors and the same "holding descriptor" rule (`xmit.c`).
//!   Management, EAPOL and group frames go at the lowest rate, data frames
//!   with a four-step multi-rate retry series from a small rate control.
//! * No keys in the key cache: the station ciphers in software; protected
//!   frames come up as key misses, untouched (CCMP header and MIC kept).
//! * Every channel change is a full chip reset (as Linux does on the first
//!   reset and on AR9280 PCI), followed by the initial calibrations.
//!
//! # What is not done (ROADMAP)
//!
//! ANI (noise immunity) is off — the initvals defaults stay; no beacon
//! timers or power save; no hardware crypto; no aggregation (the station
//! declines ADDBA); interrupts/MSI; the AR9003 family (AR9380, AR9485,
//! AR9462, AR9565) is recognised and refused with a log line.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, fence};

use ath9k_hw::chan::Chan;
use ath9k_hw::chip::{self, Chip, InitError};
use ath9k_hw::desc::{self, RX_WORDS, RateSeries, TX_WORDS, TxDescInfo};
use ath9k_hw::eeprom::{MAX_RATE_POWER, Param};
use ath9k_hw::hw::Hw;
use ath9k_hw::ids::{self, Family};
use ath9k_hw::rate::{self, RateCtl};
use ath9k_hw::regs;
use wifi::radio::{Band, Caps, Channel, Join, Radio, RadioError, RxInfo, TxOpts};

use crate::mm::dma::{self, DmaBuffer};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};

macro_rules! log {
    ($($arg:tt)*) => {
        crate::kprintln!("  ath9k       : {}", format_args!($($arg)*))
    };
}

/// The register window: everything the AR9002 has lies below 64 KiB.
const WINDOW: usize = 0x1_0000;
/// Descriptors are 96 (TX) or 52 (RX) bytes; a 128-byte stride keeps each
/// inside one 4 KiB page (AR9280/AR9285 cannot split a descriptor
/// fetch across a 4 KiB boundary — `ATH9K_HW_CAP_4KB_SPLITTRANS` is off).
const DESC_STRIDE: usize = 128;
/// Receive buffers: a whole 3839-byte A-MSDU with padding and FCS fits one.
const RX_BUF: usize = 4096;
/// What the RX descriptor tells the MAC it may write (`AR_BufLen`).
const RX_BUF_LEN: u32 = 4092;
const RX_COUNT: usize = 64;
const RX_COUNT_SMALL: usize = 24;
const TX_COUNT: usize = 32;
const TX_BUF: usize = 2048;
/// RX filter: our unicast, broadcast, multicast and every beacon (scans run
/// while associated too). Probe responses are unicast to us.
const RX_FILTER: u32 = regs::RX_FILTER_UCAST | regs::RX_FILTER_MCAST | regs::RX_FILTER_BCAST | regs::RX_FILTER_BEACON;
/// Tries of a management/EAPOL frame at the lowest rate.
const ROBUST_TRIES: u8 = 8;
/// Short calibration step while IQ calibration or an NF measurement is
/// pending, long calibration (NF, PA, temperature) period (Linux
/// `ATH_LONG_CALINTERVAL`).
const SHORT_CAL_MS: u64 = 100;
const LONG_CAL_MS: u64 = 30_000;
/// A transmit descriptor not done after this long means a stuck queue.
const TX_STUCK_MS: u64 = 3_000;

/// The MMIO window as `ath9k-hw` sees it.
struct Mmio {
    base: usize,
}

impl Hw for Mmio {
    fn read(&mut self, reg: u32) -> u32 {
        let reg = reg as usize;
        if reg + 4 > WINDOW {
            return 0xdead_beef;
        }
        // SAFETY: the window is mapped for the card's lifetime; offset checked.
        unsafe { ((self.base + reg) as *const u32).read_volatile() }
    }

    fn write(&mut self, reg: u32, value: u32) {
        let reg = reg as usize;
        if reg + 4 > WINDOW {
            return;
        }
        // SAFETY: see `read`.
        unsafe { ((self.base + reg) as *mut u32).write_volatile(value) }
    }

    fn delay_us(&mut self, us: u32) {
        delay_us(u64::from(us));
    }

    fn now_us(&mut self) -> u64 {
        crate::time::uptime_ns() / 1000
    }

    fn log(&mut self, line: core::fmt::Arguments<'_>) {
        log!("{line}");
    }
}

fn delay_us(us: u64) {
    let until = crate::time::uptime_ns().saturating_add(us * 1000);
    // The bound in turns as well: the clock may stand still early in boot.
    for _ in 0..50_000_000u32 {
        if crate::time::uptime_ns() >= until {
            return;
        }
        core::hint::spin_loop();
    }
}

/// Product name as Windows shows it, by PCI device ID.
// Called by `crate::wifi::pc` (the Wi-Fi task); until that is wired the
// whole driver would otherwise be reported as dead code.
#[allow(dead_code)]
#[must_use]
pub fn product(device_id: u16) -> Option<&'static str> {
    ids::product(device_id)
}

/// Find the first ath9k card, claim it, bring it up and hand it to the
/// Wi-Fi layer. `None` — no card, or it did not come up (the log says why).
///
/// # Safety
///
/// The kernel runs on its own page tables and `root` describes a live PCI
/// configuration space.
#[allow(dead_code)]
pub unsafe fn probe(root: &pci::Root) -> Option<Box<dyn Radio>> {
    let mut found: Option<Device> = None;
    // SAFETY: contract of the function.
    unsafe {
        pci::for_each(root, |device| {
            if ids::is_ath9k(device.vendor, device.device) && !crate::net::ldhost::reserved(device) {
                found = Some(*device);
                return false;
            }
            true
        });
    }
    let device = found?;
    let id = ids::lookup(device.device)?;
    log!(
        "{} ({}) at {} {:04x}:{:04x} rev {:02x}",
        id.product,
        id.chip,
        device.address,
        device.vendor,
        device.device,
        device.revision
    );
    if id.family == Family::Ar9003 {
        log!("{}: AR9380 family: not supported yet (EDMA descriptors, AR9003 initvals and EEPROM)", id.chip);
        return None;
    }
    if id.family != Family::Ar9002 {
        log!("{}: AR5008/AR9001 family (external radio): not supported", id.chip);
        return None;
    }
    crate::devices::claim(device.address, "ath9k");
    // SAFETY: contract of the function.
    match unsafe { Ath9k::bring_up(&device) } {
        Ok(card) => Some(Box::new(card)),
        Err(why) => {
            log!("did not come up: {why}");
            None
        }
    }
}

/// A transmit slot.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Free,
    /// Handed to the hardware at this time (ms); data frames feed the rate
    /// control.
    Busy { at_ms: u64, data: bool },
    /// Done, kept as the holding descriptor.
    Held,
}

#[derive(Default, Clone, Copy)]
struct Stats {
    rx_frames: u64,
    rx_bytes: u64,
    rx_crc: u64,
    rx_phy: u64,
    rx_dropped: u64,
    rx_key_miss: u64,
    tx_frames: u64,
    tx_acked: u64,
    tx_failed: u64,
    tx_retries: u64,
    tx_busy: u64,
    tx_underruns: u64,
    resets: u64,
    stuck: u64,
}

pub struct Ath9k {
    hw: Mmio,
    chip: Chip,
    address: pci::Address,
    device_id: u16,
    product: &'static str,
    // Receive ring.
    rx_desc: DmaBuffer,
    rx_buf: DmaBuffer,
    rx_count: usize,
    /// Oldest descriptor not yet looked at.
    rx_next: usize,
    /// The last processed descriptor, kept back from the hardware.
    rx_hold: Option<usize>,
    /// The descriptor whose link the next relinked one goes into.
    rx_tail: Option<usize>,
    /// Drop the next descriptor too (the frame went on in it).
    rx_discard_next: bool,
    // Transmit ring.
    tx_desc: DmaBuffer,
    tx_buf: DmaBuffer,
    tx_slots: [Slot; TX_COUNT],
    tx_next: usize,
    tx_head: usize,
    tx_held: Option<usize>,
    tx_link: Option<usize>,
    // State.
    channel: Option<Channel>,
    running: bool,
    rate: RateCtl,
    stats: Stats,
    last_short_cal_ms: u64,
    last_long_cal_ms: u64,
    iq_told: bool,
    tuned_once: Vec<u16>,
}

// SAFETY: as the other NIC drivers: own DMA buffers and register window,
// used under the Wi-Fi lock only.
unsafe impl Send for Ath9k {}

impl Ath9k {
    /// PCI set-up, attach, DMA rings, first reset on channel 1.
    ///
    /// # Safety
    ///
    /// See [`probe`].
    unsafe fn bring_up(device: &Device) -> Result<Self, String> {
        // pci_enable_device: the function must be in D0, or every register
        // reads all ones (firmware may leave an unused Wi-Fi card in D3hot).
        let mut pm = None;
        device.for_each_capability(|id, offset| {
            if id == 0x01 {
                pm = Some(offset);
                return false;
            }
            true
        });
        if let Some(cap) = pm {
            let pmcsr = device.config32(cap + 4);
            if pmcsr & 0x3 != 0 {
                log!("power state D{} -> D0", pmcsr & 0x3);
                // SAFETY: PMCSR of this function's PM capability; the state
                // bits written as D0, PME status (write-1-to-clear) cleared.
                unsafe { device.write_config32(cap + 4, pmcsr & !0x3) };
                delay_us(10_000);
            }
        }
        // ath_pci_probe: cache line size, latency timer, bus master, PCI
        // retry timeout off.
        // SAFETY: standard header registers of this function.
        unsafe {
            if device.config8(0x0c) == 0 {
                device.write_config8(0x0c, 64 / 4);
            }
            device.write_config8(0x0d, 0xa8);
            device.enable_bus_master();
            let retry = device.config32(0x40);
            if retry & 0x0000_ff00 != 0 {
                device.write_config32(0x40, retry & 0xffff_00ff);
            }
        }
        let bar = device.memory_bar(0).ok_or("BAR0 is not a memory window")?;
        if let Some(size) = device.memory_bar_size(0)
            && (size as usize) < WINDOW
        {
            return Err(format!("BAR0 is {size:#x} bytes, less than the 64 KiB the chip uses"));
        }
        // SAFETY: contract of `probe`; device registers, DEVICE semantics.
        let base = unsafe { map_window(bar) }?;
        log!("BAR0 {:#x} mapped (64 KiB), PCI command {:#06x}", bar.as_u64(), device.command());

        let mut hw = Mmio { base: base.as_usize() };
        let mut chip = Chip::init(&mut hw, device.device).map_err(|e: InitError| format!("{e}"))?;
        let rf_silent = chip.eep.get(Param::RfSilent);
        log!(
            "MAC address {} ({}), regdomain {:#06x}, chains tx {:#x} rx {:#x}, {}{}, radio {:#04x}, phy {:#x}, rfSilent {:#06x}",
            mac_text(chip.mac),
            if chip.mac_from_eeprom { "EEPROM" } else { "made up: the EEPROM has none" },
            chip.regdomain,
            chip.txchainmask,
            chip.rxchainmask,
            match (chip.band_2ghz, chip.band_5ghz) {
                (true, true) => "2.4 + 5 GHz",
                (false, true) => "5 GHz",
                _ => "2.4 GHz",
            },
            if chip.ht { if chip.sgi20 { ", 802.11n HT20 SGI" } else { ", 802.11n HT20" } } else { ", 802.11g" },
            chip.radio_rev,
            chip.phy_rev,
            rf_silent
        );

        // ASPM: Linux programs the PCIe power-save SerDes when the BIOS
        // enabled L0s/L1 on the link.
        let aspm = link_aspm(device);
        chip.aspm = aspm != 0;
        if chip.aspm {
            chip.config_pci_powersave(&mut hw);
            log!("ASPM {} on the link: PCIe SerDes and workaround register programmed", aspm_text(aspm));
        } else {
            log!("ASPM off on the link");
        }

        // DMA rings (32-bit descriptors and buffers: everything below 4 GiB).
        let alloc = |bytes: usize| dma::alloc(bytes).map_err(|e| format!("cannot allocate DMA memory: {e}"));
        let (rx_buf, rx_count) = match dma::alloc(RX_COUNT * RX_BUF) {
            Ok(buf) => (buf, RX_COUNT),
            Err(_) => (alloc(RX_COUNT_SMALL * RX_BUF)?, RX_COUNT_SMALL),
        };
        let rx_desc = alloc(rx_count * DESC_STRIDE)?;
        let tx_desc = alloc(TX_COUNT * DESC_STRIDE)?;
        let tx_buf = alloc(TX_COUNT * TX_BUF)?;
        for buf in [&rx_buf, &rx_desc, &tx_desc, &tx_buf] {
            let end = buf.phys().as_u64() + buf.len() as u64;
            if end > 0x1_0000_0000 {
                return Err(format!("DMA memory at {:#x} is above 4 GiB; the AR9002 addresses 32 bits", buf.phys().as_u64()));
            }
        }
        log!(
            "DMA: {} RX buffers of {} KiB, {} TX descriptors, rings at {:#x}/{:#x}",
            rx_count,
            RX_BUF / 1024,
            TX_COUNT,
            rx_desc.phys().as_u64(),
            tx_desc.phys().as_u64()
        );

        let is_2ghz = chip.band_2ghz;
        let mut card = Self {
            hw,
            chip,
            address: device.address,
            device_id: device.device,
            product: ids::product(device.device).unwrap_or("Qualcomm Atheros Wireless Network Adapter"),
            rx_desc,
            rx_buf,
            rx_count,
            rx_next: 0,
            rx_hold: None,
            rx_tail: None,
            rx_discard_next: false,
            tx_desc,
            tx_buf,
            tx_slots: [Slot::Free; TX_COUNT],
            tx_next: 0,
            tx_head: 0,
            tx_held: None,
            tx_link: None,
            channel: None,
            running: false,
            rate: RateCtl::new(is_2ghz, false, 0),
            stats: Stats::default(),
            last_short_cal_ms: 0,
            last_long_cal_ms: 0,
            iq_told: false,
            tuned_once: Vec::new(),
        };

        // ath9k_start: first reset, key cache cleared, TSF reset.
        let first = if card.chip.band_2ghz { Channel::new(1) } else { Channel::new(36) };
        card.tune(first).map_err(|e| format!("first reset on channel {} failed: {e:?}", first.number))?;
        Chip::clear_keycache(&mut card.hw);
        Chip::reset_tsf(&mut card.hw);
        log!(
            "up on channel {} ({} MHz): RX filter {:#x}, clock {} MHz, tx power up to {} dBm, PLL {:#06x}",
            first.number,
            first.mhz(),
            RX_FILTER,
            card.chip.clockrate,
            card.chip.max_power_level / 2,
            card.hw.read(regs::AR_RTC_PLL_CONTROL)
        );
        Ok(card)
    }

    // -----------------------------------------------------------------------
    // Rings
    // -----------------------------------------------------------------------

    fn rx_desc_ptr(&self, i: usize) -> *mut u32 {
        // SAFETY: the ring holds `rx_count` descriptors of DESC_STRIDE bytes.
        unsafe { self.rx_desc.as_ptr::<u8>().add(i * DESC_STRIDE).cast::<u32>() }
    }

    fn rx_desc_phys(&self, i: usize) -> u32 {
        (self.rx_desc.phys().as_u64() + (i * DESC_STRIDE) as u64) as u32
    }

    fn rx_buf_phys(&self, i: usize) -> u32 {
        (self.rx_buf.phys().as_u64() + (i * RX_BUF) as u64) as u32
    }

    fn tx_desc_ptr(&self, i: usize) -> *mut u32 {
        // SAFETY: the ring holds TX_COUNT descriptors of DESC_STRIDE bytes.
        unsafe { self.tx_desc.as_ptr::<u8>().add(i * DESC_STRIDE).cast::<u32>() }
    }

    fn tx_desc_phys(&self, i: usize) -> u32 {
        (self.tx_desc.phys().as_u64() + (i * DESC_STRIDE) as u64) as u32
    }

    fn read_rx_desc(&self, i: usize) -> [u32; RX_WORDS] {
        let p = self.rx_desc_ptr(i);
        // SAFETY: inside the ring; the device writes it, hence volatile.
        core::array::from_fn(|w| unsafe { p.add(w).read_volatile() })
    }

    fn read_tx_desc(&self, i: usize) -> [u32; TX_WORDS] {
        let p = self.tx_desc_ptr(i);
        // SAFETY: inside the ring.
        core::array::from_fn(|w| unsafe { p.add(w).read_volatile() })
    }

    /// `ath_rx_buf_link`: a fresh descriptor for buffer `i`, appended to the
    /// hardware chain.
    fn rx_link(&mut self, i: usize) {
        let words = desc::rx_desc(self.rx_buf_phys(i), RX_BUF_LEN, false);
        let p = self.rx_desc_ptr(i);
        for (w, value) in words.iter().enumerate() {
            // SAFETY: inside the ring.
            unsafe { p.add(w).write_volatile(*value) };
        }
        fence(Ordering::SeqCst);
        let phys = self.rx_desc_phys(i);
        match self.rx_tail {
            // SAFETY: word 0 (`ds_link`) of a descriptor inside the ring.
            Some(t) => unsafe { self.rx_desc_ptr(t).write_volatile(phys) },
            None => self.hw.write(regs::AR_RXDP, phys),
        }
        fence(Ordering::SeqCst);
        self.rx_tail = Some(i);
    }

    /// `ath_startrecv`: the whole ring linked in order, RXDP at its head,
    /// receive on.
    fn start_rx(&mut self) {
        self.rx_tail = None;
        self.rx_hold = None;
        self.rx_next = 0;
        self.rx_discard_next = false;
        for i in 0..self.rx_count {
            self.rx_link(i);
        }
        let head = self.rx_desc_phys(0);
        self.chip.start_rx(&mut self.hw, head, RX_FILTER);
    }

    /// `ath_get_next_rx_buf` + `ath_rx_buf_relink`: the next completed
    /// descriptor, its status and data copied into `out`. `None` — nothing
    /// (more) is waiting. `Some(None)` — a descriptor was consumed and
    /// dropped.
    fn rx_take(&mut self, out: &mut [u8]) -> Option<Option<(usize, desc::RxStatus)>> {
        let i = self.rx_next;
        if self.rx_hold == Some(i) {
            return None;
        }
        let mut status = desc::parse_rx_status(&self.read_rx_desc(i));
        if status.is_none() {
            // The done bit can get lost; the next descriptor being done
            // means this one was skipped (Linux does the same check).
            let last = self.rx_hold.is_none() && i == self.rx_count - 1;
            if last {
                return None;
            }
            let next = (i + 1) % self.rx_count;
            desc::parse_rx_status(&self.read_rx_desc(next))?;
            status = desc::parse_rx_status(&self.read_rx_desc(i));
            if status.is_none() {
                status = Some(desc::RxStatus { datalen: 0, more: true, ..desc::RxStatus::default() });
            }
        }
        let rs = status?;
        let mut taken = None;
        let discard = self.rx_discard_next;
        self.rx_discard_next = false;
        let len = usize::from(rs.datalen);
        if discard || len == 0 || len < 10 || len > RX_BUF_LEN as usize || rs.more {
            self.rx_discard_next = rs.more;
            self.stats.rx_dropped += 1;
        } else if rs.crc_error {
            self.stats.rx_crc += 1;
        } else if rs.phy_error.is_some() {
            self.stats.rx_phy += 1;
        } else if rs.is_bad() {
            self.stats.rx_dropped += 1;
        } else {
            if rs.key_miss {
                self.stats.rx_key_miss += 1;
            }
            // SAFETY: buffer `i` of the pool, `len` checked against its size.
            let data = unsafe { core::slice::from_raw_parts(self.rx_buf.as_ptr::<u8>().add(i * RX_BUF), len) };
            match desc::copy_rx_frame(data, out) {
                Some(n) => taken = Some((n, rs)),
                None => self.stats.rx_dropped += 1,
            }
        }
        // Relink the previously held descriptor, hold this one.
        if let Some(h) = self.rx_hold {
            self.rx_link(h);
        }
        self.rx_hold = Some(i);
        self.rx_next = (i + 1) % self.rx_count;
        Chip::rx_enable(&mut self.hw);
        Some(taken)
    }

    /// `ath_tx_processq`: reap finished descriptors, keeping the last one as
    /// the holding descriptor.
    fn tx_reap(&mut self) {
        loop {
            let i = self.tx_head;
            let Slot::Busy { data, .. } = self.tx_slots[i] else { break };
            let Some(ts) = desc::parse_tx_status(&self.read_tx_desc(i)) else { break };
            if let Some(h) = self.tx_held {
                self.tx_slots[h] = Slot::Free;
            }
            self.tx_slots[i] = Slot::Held;
            self.tx_held = Some(i);
            self.tx_head = (i + 1) % TX_COUNT;

            if ts.acked {
                self.stats.tx_acked += 1;
            } else if ts.excessive_retries {
                self.stats.tx_failed += 1;
            }
            self.stats.tx_retries += u64::from(ts.long_retries);
            if ts.fifo_underrun || ts.data_underrun || ts.delim_underrun {
                self.stats.tx_underruns += 1;
                let _ = self.chip.raise_tx_trigger(&mut self.hw);
            }
            if data {
                self.rate.report(ts.acked, ts.final_index, ts.long_retries);
            }
        }
    }

    /// Stop both directions before a reset (`ath_prepare_reset`).
    fn stop_dma(&mut self) {
        Chip::abort_tx_dma(&mut self.hw);
        if !Chip::stop_rx(&mut self.hw) {
            log!("RX DMA did not stop in 10 ms (AR_CR {:#010x})", self.hw.read(regs::AR_CR));
        }
        for slot in &mut self.tx_slots {
            if matches!(slot, Slot::Busy { .. }) {
                self.stats.tx_failed += 1;
            }
            *slot = Slot::Free;
        }
        self.tx_head = self.tx_next;
        self.tx_held = None;
        self.tx_link = None;
        self.running = false;
    }

    /// Full reset onto `channel`, receive restarted.
    fn tune(&mut self, channel: Channel) -> Result<(), RadioError> {
        let supported = match channel.band {
            Band::Ghz2 => self.chip.band_2ghz,
            Band::Ghz5 => self.chip.band_5ghz,
            // AR9002 has no 6 GHz radio.
            Band::Ghz6 => false,
        };
        if !supported {
            return Err(RadioError::Failed("band not supported by this card"));
        }
        if self.running {
            self.stop_dma();
        }
        let chan = Chan::new(channel.mhz());
        if let Err(why) = self.chip.reset(&mut self.hw, chan) {
            log!("reset on channel {} ({} MHz) failed: {why}", channel.number, channel.mhz());
            self.channel = None;
            return Err(RadioError::Failed(why));
        }
        self.stats.resets += 1;
        if !self.tuned_once.contains(&chan.freq) {
            self.tuned_once.push(chan.freq);
            log!(
                "channel {} ({} MHz): reset ok, synth {:#010x}, clock {} MHz, tx power up to {} dBm{}",
                channel.number,
                chan.freq,
                self.hw.read(regs::AR_PHY_SYNTH_CONTROL),
                self.chip.clockrate,
                self.chip.max_power_level / 2,
                match self.chip.cal.cl_cal_ok {
                    Some(true) => ", carrier leak cal ok",
                    Some(false) => ", carrier leak cal FAILED",
                    None => "",
                }
            );
        }
        self.start_rx();
        self.channel = Some(channel);
        self.running = true;
        let now = crate::time::uptime_ms();
        self.last_short_cal_ms = now;
        self.last_long_cal_ms = now;
        Ok(())
    }

    /// The four rate series of a frame.
    fn series_for(&self, frame: &[u8], opts: TxOpts, group: bool) -> ([RateSeries; 4], bool) {
        let is_2ghz = self.channel.is_none_or(|c| !c.is_5ghz());
        let chains = self.chip.txchainmask;
        let ftype = (frame[0] >> 2) & 0x3;
        let mut series = [RateSeries::default(); 4];
        if group || opts.no_ack {
            series[0] = rate::series(rate::lowest(is_2ghz), 1, frame.len(), chains);
            return (series, false);
        }
        if opts.robust || ftype != 2 {
            series[0] = rate::series(rate::lowest(is_2ghz), ROBUST_TRIES, frame.len(), chains);
            return (series, false);
        }
        (self.rate.series(frame.len(), chains), true)
    }
}

impl Radio for Ath9k {
    fn name(&self) -> &'static str {
        "ath9k"
    }

    fn product(&self) -> &'static str {
        self.product
    }

    fn address(&self) -> [u8; 6] {
        self.chip.mac
    }

    fn caps(&self) -> Caps {
        let ht_caps = self.chip.ht.then(|| {
            let streams = self.chip.rxchainmask.count_ones().clamp(1, 2) as u8;
            let mut caps = wifi::ie::default_ht_caps(streams);
            if !self.chip.sgi20 {
                // Short GI for 20 MHz: AR9287 only in this family.
                caps[0] &= !(1 << 5);
            }
            caps
        });
        Caps {
            band_2ghz: self.chip.band_2ghz,
            band_5ghz: self.chip.band_5ghz,
            hw_scan: false,
            ht_caps,
            // The EEPROM target powers under the 20 dBm cap.
            max_power_dbm: (self.chip.max_power_level / 2).clamp(1, 20) as i8,
        }
    }

    fn set_channel(&mut self, channel: Channel) -> Result<(), RadioError> {
        if self.running && self.channel == Some(channel) {
            return Ok(());
        }
        self.tune(channel)
    }

    fn transmit(&mut self, frame: &[u8], opts: TxOpts) -> Result<(), RadioError> {
        if opts.hw_key.is_some() {
            return Err(RadioError::Unsupported);
        }
        if !self.running {
            return Err(RadioError::Failed("radio off"));
        }
        if frame.len() < 10 || frame.len() + desc::FCS_LEN > 0xfff {
            return Err(RadioError::Failed("frame length"));
        }
        self.tx_reap();
        let i = self.tx_next;
        if self.tx_slots[i] != Slot::Free {
            self.stats.tx_busy += 1;
            return Err(RadioError::Busy);
        }
        // SAFETY: slot `i` of the transmit pool, TX_BUF bytes, not in use.
        let buf = unsafe { core::slice::from_raw_parts_mut(self.tx_buf.as_ptr::<u8>().add(i * TX_BUF), TX_BUF) };
        let Some(buf_len) = desc::copy_tx_frame(frame, buf) else {
            return Err(RadioError::Failed("frame too long"));
        };
        let group = frame.len() >= 10 && frame[4] & 1 != 0;
        let (rates, data) = self.series_for(frame, opts, group);
        let fc = u16::from_le_bytes([frame[0], frame[1]]);
        let subtype = (fc >> 4) & 0xf;
        let ftype = (fc >> 2) & 0x3;
        let frame_type = match (ftype, subtype) {
            (0, 8) => desc::PKT_TYPE_BEACON,
            (0, 5) => desc::PKT_TYPE_PROBE_RESP,
            (0, 9) => desc::PKT_TYPE_ATIM,
            (1, 10) => desc::PKT_TYPE_PSPOLL,
            _ => desc::PKT_TYPE_NORMAL,
        };
        let info = TxDescInfo {
            link: 0,
            buf_addr: (self.tx_buf.phys().as_u64() + (i * TX_BUF) as u64) as u32,
            buf_len: buf_len as u16,
            pkt_len: (frame.len() + desc::FCS_LEN) as u16,
            no_ack: group || opts.no_ack,
            int_req: true,
            clr_dest_mask: true,
            frame_type,
            rates,
            txpower: MAX_RATE_POWER as u8,
            rtscts_rate: 0,
            rts: false,
            cts: false,
            dur_update: frame_type != desc::PKT_TYPE_PSPOLL,
        };
        let words = desc::build_tx(&info);
        let p = self.tx_desc_ptr(i);
        for (w, value) in words.iter().enumerate() {
            // SAFETY: inside the ring.
            unsafe { p.add(w).write_volatile(*value) };
        }
        fence(Ordering::SeqCst);
        let phys = self.tx_desc_phys(i);
        match self.tx_link {
            // SAFETY: `ds_link` of a descriptor inside the ring.
            Some(prev) => unsafe { self.tx_desc_ptr(prev).write_volatile(phys) },
            None => Chip::put_tx_buf(&mut self.hw, chip::DATA_QUEUE, phys),
        }
        fence(Ordering::SeqCst);
        self.tx_link = Some(i);
        Chip::tx_start(&mut self.hw, chip::DATA_QUEUE);
        self.tx_slots[i] = Slot::Busy { at_ms: crate::time::uptime_ms(), data };
        self.tx_next = (i + 1) % TX_COUNT;
        self.stats.tx_frames += 1;
        Ok(())
    }

    fn receive(&mut self, buf: &mut [u8]) -> Option<RxInfo> {
        if !self.running {
            return None;
        }
        self.tx_reap();
        let channel = self.channel?;
        // A bounded number of dropped descriptors per call: the caller asks
        // again for the next frame.
        for _ in 0..self.rx_count {
            match self.rx_take(buf)? {
                Some((len, rs)) => {
                    self.stats.rx_frames += 1;
                    self.stats.rx_bytes += len as u64;
                    let signal = if rs.rssi == desc::RSSI_BAD {
                        -100
                    } else {
                        (i32::from(self.chip.noise) + i32::from(rs.rssi)).clamp(-127, -1)
                    };
                    return Some(RxInfo { len, signal_dbm: signal as i8, channel, decrypted: false });
                }
                None => continue,
            }
        }
        None
    }

    fn join(&mut self, join: &Join) -> Result<(), RadioError> {
        match join {
            Join::Idle => {
                self.chip.set_bssid(&mut self.hw, [0; 6], 0);
            }
            Join::Authenticating(conf) => {
                if self.channel != Some(conf.channel) || !self.running {
                    self.tune(conf.channel)?;
                }
                self.chip.set_bssid(&mut self.hw, conf.bssid, 0);
                self.rate = RateCtl::new(!conf.channel.is_5ghz(), false, 0);
                log!("joining {} on channel {}", mac_text(conf.bssid), conf.channel.number);
            }
            Join::Associated(conf, aid) | Join::Authorized(conf, aid) => {
                let ht = conf.ht && self.chip.ht;
                // One spatial stream on transmit (MCS 0..7) even on 2x2
                // chips: the rate control walks a list ordered by speed.
                let max_mcs = 7;
                if self.chip.bssid != conf.bssid || self.chip.aid != *aid {
                    self.chip.set_bssid(&mut self.hw, conf.bssid, *aid);
                    self.rate = RateCtl::new(!conf.channel.is_5ghz(), ht, max_mcs);
                    log!(
                        "associated with {} (AID {}), {}, starting at {} kbit/s",
                        mac_text(conf.bssid),
                        aid,
                        if ht { "HT20" } else { "legacy rates" },
                        self.rate.current().kbps()
                    );
                }
            }
        }
        Ok(())
    }

    fn tick(&mut self, now_ms: u64) {
        if !self.running {
            return;
        }
        self.tx_reap();

        // A queue that does not move: full reset on the same channel.
        if let Slot::Busy { at_ms, .. } = self.tx_slots[self.tx_head]
            && now_ms.saturating_sub(at_ms) > TX_STUCK_MS
        {
            self.stats.stuck += 1;
            log!(
                "transmit queue stuck for {} ms (QSTS {:#x}, TXDP {:#010x}); resetting",
                now_ms.saturating_sub(at_ms),
                self.hw.read(regs::ar_qsts(chip::DATA_QUEUE)),
                self.hw.read(regs::ar_qtxdp(chip::DATA_QUEUE))
            );
            if let Some(channel) = self.channel {
                self.running = true;
                let _ = self.tune(channel);
            }
            return;
        }

        // ath_ani_calibrate, simplified: short steps while IQ calibration
        // or an NF measurement is pending, the long calibration every 30 s.
        let long = now_ms.saturating_sub(self.last_long_cal_ms) >= LONG_CAL_MS;
        let pending = self.chip.cal.iq != ath9k_hw::calib::CalPhase::Done || self.chip.cal.nf_pending();
        if long || (pending && now_ms.saturating_sub(self.last_short_cal_ms) >= SHORT_CAL_MS) {
            self.last_short_cal_ms = now_ms;
            if long {
                self.last_long_cal_ms = now_ms;
            }
            let _ = self.chip.calibrate(&mut self.hw, long);
            if !self.iq_told
                && self.chip.cal.iq == ath9k_hw::calib::CalPhase::Done
            {
                self.iq_told = true;
                match self.chip.cal.last_iq {
                    Some((i, q)) => log!("IQ calibration done: I {i} Q {q}"),
                    None => log!("IQ calibration done (no correction: measurements were zero)"),
                }
            }
        }
    }

    fn set_power(&mut self, on: bool) -> Result<(), RadioError> {
        if on {
            if self.running {
                return Ok(());
            }
            let channel = self.channel.unwrap_or(if self.chip.band_2ghz { Channel::new(1) } else { Channel::new(36) });
            log!("radio on");
            self.tune(channel)
        } else {
            if self.running {
                self.stop_dma();
            }
            self.hw.write(regs::AR_PHY_ACTIVE, regs::AR_PHY_ACTIVE_DIS);
            self.chip.full_sleep(&mut self.hw);
            log!("radio off (full sleep)");
            Ok(())
        }
    }

    fn report(&self) -> Vec<String> {
        let s = &self.stats;
        let mut lines = Vec::new();
        lines.push(format!(
            "ath9k {} at {} (168c:{:04x}), MAC {} rev {}, EEPROM {} v{}.{}, address {}",
            self.product,
            self.address,
            self.device_id,
            self.chip.srev.name(),
            self.chip.srev.revision,
            self.chip.eep.kind.name(),
            self.chip.eep.major(),
            self.chip.eep.minor(),
            mac_text(self.chip.mac)
        ));
        let chan = self.channel.map_or(String::from("none"), |c| format!("{} ({} MHz)", c.number, c.mhz()));
        lines.push(format!(
            "channel {chan}, {}, noise floor {} dBm, tx power up to {} dBm, rate {} kbit/s",
            if self.running { "running" } else { "off" },
            self.chip.noise,
            self.chip.max_power_level / 2,
            self.rate.current().kbps()
        ));
        lines.push(format!(
            "rx: {} frames {} bytes, {} CRC, {} PHY, {} dropped, {} key misses (software crypto)",
            s.rx_frames, s.rx_bytes, s.rx_crc, s.rx_phy, s.rx_dropped, s.rx_key_miss
        ));
        lines.push(format!(
            "tx: {} frames, {} acked, {} failed, {} retries, {} busy, {} underruns; {} resets, {} stuck",
            s.tx_frames, s.tx_acked, s.tx_failed, s.tx_retries, s.tx_busy, s.tx_underruns, s.resets, s.stuck
        ));
        let nf: Vec<String> = self.chip.cal.measured().map(|(f, nf)| format!("{f}:{nf}")).collect();
        lines.push(format!(
            "calibration: IQ {:?}, PA offset {:?}, carrier leak {:?}; NF by MHz {}",
            self.chip.cal.last_iq,
            self.chip.cal.pa_offset,
            self.chip.cal.cl_cal_ok,
            if nf.is_empty() { String::from("-") } else { nf.join(" ") }
        ));
        lines
    }
}

/// ASPM bits of the PCIe Link Control register (0 — off).
fn link_aspm(device: &Device) -> u32 {
    let mut aspm = 0;
    device.for_each_capability(|id, offset| {
        if id == 0x10 {
            aspm = device.config32(offset + 0x10) & 0x3;
            return false;
        }
        true
    });
    aspm
}

fn aspm_text(bits: u32) -> &'static str {
    match bits {
        1 => "L0s",
        2 => "L1",
        3 => "L0s+L1",
        _ => "off",
    }
}

fn mac_text(m: [u8; 6]) -> String {
    format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
}

/// Map the 64 KiB register window.
///
/// # Safety
///
/// The kernel runs on its own page tables.
unsafe fn map_window(phys: PhysAddr) -> Result<VirtAddr, String> {
    let virt = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: contract of the function; device registers, DEVICE semantics.
    unsafe { crate::arch::map_active(virt, phys, WINDOW, flags) }.map_err(|_| String::from("cannot map the register window"))?;
    Ok(virt)
}
