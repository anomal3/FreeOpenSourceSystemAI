//! Qualcomm WCN7850 Wi-Fi 7 (FastConnect 7800, PCI `17cb:1107`) — Linux
//! `ath12k`, the card on Roman's MSI board (subsystem `105b:e0f7`, a Foxconn
//! module).
//!
//! # What the card is
//!
//! A computer of its own: the host loads its firmware (`amss.bin`, 6 MiB,
//! over MHI), lends it memory, hands it board calibration (`board-2.bin`)
//! and an M3 image over QMI, and from then on talks to it in messages — WMI
//! commands for scans, peers and keys, HTT and SRNG rings for frames. None of
//! the firmware is ours: it comes in the driver package `wifi-ath12k`
//! (linux-firmware, Qualcomm's license allows redistribution), which `drvd`
//! installs for `17cb:1107` from `/media` or the drivers catalogue. The
//! package's driver program `ath12kfw` asks this driver to start
//! (`ath12k start <dir>`); the driver also finds the firmware on its own when
//! the package appears after boot (the live USB stick installs packages a
//! while after the kernel came up).
//!
//! # Stages and what the log says
//!
//! Every stage writes `  ath12k      : ...` lines into the kernel log (and
//! `LOG.TXT` on the stick); `ath12k status` and `ath12k diag` in the shell
//! repeat the last ones with the registers. The stages:
//! card found → firmware files → SoC reset → MHI (BHI boot loader, READY,
//! M0, BHIe image, mission mode) → QRTR HELLO / WLFW server → QMI (host
//! caps, memory, board data, M3) → FIRMWARE READY → CE/HTC/WMI.
//!
//! # Interrupts
//!
//! None: one task polls the card's rings (every millisecond while it waits
//! for something, every few milliseconds when idle). The card writes its
//! ring pointers into host memory whether or not an MSI follows; polling is
//! the honest first step on hardware nobody here has on the desk.

mod ce;
mod dp;
pub mod fw;
mod hw;
mod mhi;
pub mod radio;
mod wlan;

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

use crate::pci;
use crate::sync::SpinLock;

/// PCI IDs this driver takes.
pub const IDS: [(u16, u16); 1] = [(ath12k::VENDOR_QCOM, ath12k::DEVICE_WCN7850)];
/// Qualcomm Wi-Fi 6 cards of `ath11k` (WCN6855 / QCA2066 `17cb:1103`,
/// QCA6390 `17cb:1101`): same MHI/QMI transport, other firmware and HAL —
/// named in the log, not driven yet.
const ATH11K_IDS: [(u16, u16); 2] = [(0x17cb, 0x1103), (0x17cb, 0x1101)];

/// Is this one of ours.
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    IDS.contains(&(vendor, device))
}

/// Where the driver is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
    Absent = 0,
    WaitingFirmware = 1,
    Booting = 2,
    FirmwareReady = 3,
    Ready = 4,
    Failed = 5,
}

impl Stage {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::WaitingFirmware,
            2 => Self::Booting,
            3 => Self::FirmwareReady,
            4 => Self::Ready,
            5 => Self::Failed,
            _ => Self::Absent,
        }
    }

    /// Words for the log and the shell.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Absent => "no WCN7850 card",
            Self::WaitingFirmware => "card found, waiting for the firmware package wifi-ath12k",
            Self::Booting => "booting the firmware",
            Self::FirmwareReady => "firmware running (QMI mission mode)",
            Self::Ready => "ready",
            Self::Failed => "failed (see `ath12k status`)",
        }
    }
}

static STAGE: AtomicU8 = AtomicU8::new(0);

/// The stage now.
#[must_use]
pub fn stage() -> Stage {
    Stage::from_u8(STAGE.load(Ordering::Acquire))
}

fn set_stage(stage: Stage) {
    STAGE.store(stage as u8, Ordering::Release);
    crate::devices::changed();
}

/// The card as found on the bus.
#[derive(Clone, Copy)]
struct Found {
    device: pci::Device,
    subsystem_vendor: u16,
    subsystem_device: u16,
}

static CARD: SpinLock<Option<Found>> = SpinLock::new(None);
/// Firmware directory the driver program named.
static HINT: SpinLock<Option<String>> = SpinLock::new(None);
/// The bring-up task runs.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// BAR 0 of the card once mapped (for `ath12k diag` from the shell; the
/// mapping is never taken down).
static BAR_VIRT: AtomicUsize = AtomicUsize::new(0);
static BAR_LEN: AtomicUsize = AtomicUsize::new(0);
static BHI_AT: AtomicUsize = AtomicUsize::new(0);
/// The last lines of the driver, for the shell.
static LINES: SpinLock<VecDeque<String>> = SpinLock::new(VecDeque::new());
const LINES_MAX: usize = 120;

/// One line into the kernel log and the driver's own memory.
pub fn log(line: String) {
    crate::kprintln!("  ath12k      : {line}");
    let mut lines = LINES.lock();
    if lines.len() >= LINES_MAX {
        lines.pop_front();
    }
    lines.push_back(line);
}

/// Look for the card on the bus (from network bring-up at boot). Does not
/// touch the card: it waits for its firmware.
///
/// # Safety
///
/// `rsdp` is the ACPI root from the hand-off (0 = none), the kernel runs on
/// its own page tables.
pub unsafe fn note_at_boot(rsdp: u64) {
    if rsdp == 0 && !pci::has_tree_host() {
        return;
    }
    // SAFETY: contract of the function.
    let Ok(root) = (unsafe { pci::Root::discover(rsdp) }) else {
        return;
    };
    let mut found = None;
    let mut cousin = None;
    // SAFETY: see above; only configuration reads.
    unsafe {
        pci::for_each(&root, |device| {
            if supports(device.vendor, device.device) && found.is_none() && !crate::net::ldhost::reserved(device) {
                found = Some(*device);
            } else if ATH11K_IDS.contains(&(device.vendor, device.device)) {
                cousin = Some(*device);
            }
            true
        });
    }
    if let Some(device) = cousin {
        log(alloc::format!(
            "{} {:04x}:{:04x} is a Qualcomm Wi-Fi 6 card of ath11k (WCN6855/QCA2066/QCA6390): same transport as the WCN7850, but its firmware and rings are not driven yet",
            device.address, device.vendor, device.device
        ));
    }
    let Some(device) = found else {
        return;
    };
    let subsystem = device.config32(0x2c);
    let card = Found { device, subsystem_vendor: subsystem as u16, subsystem_device: (subsystem >> 16) as u16 };
    log(alloc::format!(
        "{} {:04x}:{:04x} subsystem {:04x}:{:04x}: Qualcomm FastConnect 7800 (WCN7850 hw2.0, Wi-Fi 7) — {}",
        device.address,
        device.vendor,
        device.device,
        card.subsystem_vendor,
        card.subsystem_device,
        signalling(&device)
    ));
    *CARD.lock() = Some(card);
    set_stage(Stage::WaitingFirmware);
    if let Some(dir) = fw::find_dir(None) {
        log(alloc::format!("firmware is in {dir}; starting"));
        let _ = start(None);
    } else {
        log(String::from(
            "no firmware yet (package wifi-ath12k: drvd installs it from /media; or `pkg install /media/wifi-ath12k-1.0.fpk`); watching for it",
        ));
        if crate::sched::spawn_daemon("ath12k-wait", wait_task).is_err() {
            log(String::from("cannot start the task that waits for the firmware"));
        }
    }
}

fn signalling(device: &pci::Device) -> String {
    match (device.msix(), device.msi()) {
        (Some(x), _) => alloc::format!("MSI-X x{} (not used, polled)", x.vectors),
        (None, Some(_)) => String::from("MSI (not used, polled)"),
        _ => String::from("no MSI"),
    }
}

/// Looks for the firmware every few seconds for ten minutes after boot (the
/// live stick installs its packages after the kernel is up).
fn wait_task() {
    for _ in 0..200 {
        crate::sched::sleep_ms(3_000);
        if RUNNING.load(Ordering::Acquire) || stage() != Stage::WaitingFirmware {
            return;
        }
        if let Some(dir) = fw::find_dir(HINT.lock().as_deref()) {
            log(alloc::format!("firmware appeared in {dir}; starting"));
            let _ = start(None);
            return;
        }
    }
}

/// Start the bring-up (driver program, shell). `dir` — a firmware root
/// (`<dir>/ath12k/WCN7850/hw2.0/...`).
pub fn start(dir: Option<&str>) -> Result<String, String> {
    if CARD.lock().is_none() {
        return Err(String::from("no WCN7850 (17cb:1107) on the bus"));
    }
    if let Some(dir) = dir {
        *HINT.lock() = Some(String::from(dir));
    }
    if RUNNING.swap(true, Ordering::AcqRel) {
        return Ok(alloc::format!("already running: {}", stage().words()));
    }
    match crate::sched::spawn_daemon("ath12k", task) {
        Ok(id) => Ok(alloc::format!("bring-up started (task {id})")),
        Err(err) => {
            RUNNING.store(false, Ordering::Release);
            Err(alloc::format!("cannot start the task: {err:?}"))
        }
    }
}

fn fail(line: String) {
    log(alloc::format!("FAILED: {line}"));
    set_stage(Stage::Failed);
    RUNNING.store(false, Ordering::Release);
}

fn task() {
    let Some(card) = *CARD.lock() else {
        RUNNING.store(false, Ordering::Release);
        return;
    };
    set_stage(Stage::Booting);
    let hint = HINT.lock().clone();
    let Some(dir) = fw::find_dir(hint.as_deref()) else {
        log(String::from("no firmware: amss.bin, m3.bin, board-2.bin not found under /opt/wifi-ath12k/lib/firmware or /lib/firmware"));
        set_stage(Stage::WaitingFirmware);
        RUNNING.store(false, Ordering::Release);
        return;
    };
    let files = match fw::load(&dir) {
        Ok(files) => files,
        Err(err) => return fail(err),
    };
    log(alloc::format!(
        "firmware {}: amss.bin {} bytes, m3.bin {} bytes, board-2.bin {} bytes",
        files.dir,
        files.amss.len(),
        files.m3.len(),
        files.board2.len()
    ));
    let device = card.device;
    // SAFETY: the card is ours (nobody else drives 17cb:1107); bus mastering
    // and the BAR mapping are what any PCI driver does first.
    let bar = match unsafe {
        device.enable_bus_master();
        hw::Bar::map(&device)
    } {
        Ok(bar) => bar,
        Err(err) => return fail(err),
    };
    BAR_VIRT.store(bar.base(), Ordering::Release);
    BAR_LEN.store(bar.len(), Ordering::Release);
    // SAFETY: as above.
    let lnkctl = unsafe { hw::aspm_disable(&device) };
    let version = bar.read32(hw::TCSR_SOC_HW_VERSION);
    log(alloc::format!(
        "BAR 0 {} KiB, SoC hw version {}.{} ({version:#x}), PCIe LNKCTL was {:#x} (ASPM off for the download)",
        bar.len() / 1024,
        (version >> 8) & 0xf,
        (version >> 4) & 0xf,
        lnkctl.unwrap_or(0)
    ));
    if (version >> 8) & 0xf != 2 {
        log(String::from("the SoC version is not 2 (WCN7850 hw2.0); going on anyway"));
    }
    hw::sw_reset(&bar, &mut log);

    let mut mhi = match mhi::Mhi::new(&bar) {
        Ok(mhi) => mhi,
        Err(err) => return fail(err),
    };
    BHI_AT.store(bar.r(ath12k::mhi::BHIOFF) as usize, Ordering::Release);
    let ids = fw::Ids {
        vendor: device.vendor,
        device: device.device,
        subsystem_vendor: card.subsystem_vendor,
        subsystem_device: card.subsystem_device,
        variant: smbios_variant(),
    };
    match run(&bar, &mut mhi, &files, &ids, card) {
        Ok(()) => {}
        Err(err) => fail(err),
    }
    // Memory the card may still write into (event rings, lent segments) is
    // never given back: after a failure the card is in an unknown state, and
    // the next `ath12k start` resets the SoC before it gets new memory.
    core::mem::forget(mhi);
    RUNNING.store(false, Ordering::Release);
}

/// MHI up to mission mode, QMI up to FIRMWARE READY, then keep the firmware
/// company. Returns only on failure (or when the firmware leaves).
fn run(bar: &hw::Bar, mhi: &mut mhi::Mhi, files: &fw::Files, ids: &fw::Ids, card: Found) -> Result<(), String> {
    mhi.power_up(bar, &files.amss, &mut log)?;
    let mut client = fw::Client::new(mhi, bar);
    client.find_server(&mut log)?;
    let booted = client.boot(files, ids, &mut log)?;
    // The memory lent to the firmware lives as long as the firmware.
    let booted = alloc::boxed::Box::leak(alloc::boxed::Box::new(booted));
    // The copy engine rings exist before the firmware is told about them
    // (Linux allocates them at probe).
    let mut ce = alloc::boxed::Box::new(ce::Ce::new()?);
    let shadow = ath12k::hal::shadow_reg_v3();
    client.start_mission(&shadow, &mut log)?;
    set_stage(Stage::FirmwareReady);
    crate::devices::claim(card.device.address, "ath12k");
    log(alloc::format!(
        "firmware up: board '{}', {} memory segments lent",
        booted.board_name,
        booted.target_mem.len()
    ));
    ce.start(bar, &mut log)?;
    // Data path rings before HTC (Linux `ath12k_dp_cmn_device_init`).
    let dp = match dp::Dp::new(&mut log) {
        Ok(mut dp) => match {
            // Cookie conversion lives in the card's CMEM (QMI dev_mem[0]).
            if let Some(mem) = booted.cap.dev_mem.as_ref().map(|m| m[0]).filter(|m| m.size != 0) {
                log(alloc::format!("CMEM at {:#x}, {} KiB", mem.start, mem.size / 1024));
                dp.set_cmem(mem.start, mem.size);
            }
            dp.start(bar, &mut log)
        } {
            Ok(()) => Some(dp),
            Err(err) => {
                log(alloc::format!("data path not started: {err}; scanning works, connecting will not"));
                None
            }
        },
        Err(err) => {
            log(alloc::format!("data path not available: {err}; scanning works, connecting will not"));
            None
        }
    };
    let mut htc = ce::Htc::new();
    htc.start(bar, &mut ce, &mut log)?;
    let ce = alloc::boxed::Box::leak(ce);
    let htc = alloc::boxed::Box::leak(alloc::boxed::Box::new(htc));
    let mut wlan = wlan::Wlan::bring_up(bar, ce, htc, dp, &mut log)?;
    *radio::SHARED.lock() = Some(radio::Shared {
        requests: VecDeque::new(),
        frames: VecDeque::new(),
        scanning: false,
        address: wlan.mac,
        caps: wifi::radio::Caps { band_2ghz: true, band_5ghz: true, hw_scan: true, ht_caps: None, max_power_dbm: 20 },
        report: Vec::new(),
        dropped: 0,
    });
    set_stage(Stage::Ready);
    log(String::from("READY: the card scans; `ath12k scan` lists networks, the Wi-Fi layer takes it from here"));
    register_radio();
    let mut last_report = 0;
    loop {
        if !client.idle(&mut log) {
            return Err(String::from("the firmware left (QRTR BYE/DEL_SERVER); the card needs a reboot"));
        }
        wlan.poll(&mut log);
        wlan.serve(&mut log);
        let now = crate::time::uptime_ms();
        if now - last_report > 1_000 {
            last_report = now;
            radio::set_report(wlan.report());
        }
        crate::sched::sleep_ms(2);
    }
}

/// Hand the card to the common Wi-Fi layer.
fn register_radio() {
    log(String::from("radio ready for the common Wi-Fi layer (ath12k, offload: firmware scan, hardware keys)"));
    // The station, the tray and «Параметры» take the card from here
    // (`crate::wifi::pc`, 03.12). 6 GHz stays off (`Radio::band_6ghz`)
    // until the WMI scan here is checked with 6 GHz channels.
    crate::wifi::pc::register(alloc::boxed::Box::new(radio::Ath12kRadio));
}

/// `ath12k scan`: a firmware scan straight from the shell, networks listed
/// (works without the common Wi-Fi layer: the frames it would take are
/// read here).
fn shell_scan() -> Vec<String> {
    if stage() != Stage::Ready {
        return alloc::vec![alloc::format!("the card is not ready: {}", stage().words())];
    }
    {
        let mut shared = radio::SHARED.lock();
        let Some(shared) = shared.as_mut() else {
            return alloc::vec![String::from("the card is not ready")];
        };
        shared.frames.clear();
        shared.scanning = true;
        shared.requests.push_back(radio::Request::Scan(wifi::radio::ScanRequest { channels: Vec::new(), ssid: Vec::new() }));
    }
    let until = crate::time::uptime_ms() + 20_000;
    while crate::time::uptime_ms() < until && radio::SHARED.lock().as_ref().is_some_and(|s| s.scanning) {
        crate::sched::sleep_ms(100);
    }
    let frames: Vec<(Vec<u8>, wifi::radio::RxInfo)> = radio::SHARED.lock().as_mut().map_or_else(Vec::new, |s| s.frames.drain(..).collect());
    let mut table = wifi::bss::Table::default();
    let now = crate::time::uptime_ms();
    for (frame, info) in &frames {
        if let Some(beacon) = wifi::frame::parse_beacon(frame) {
            table.heard(wifi::bss::Bss::from_beacon(&beacon, info.channel, info.signal_dbm, now));
        }
    }
    let networks = table.networks();
    let mut out = alloc::vec![alloc::format!("{} frames, {} networks:", frames.len(), networks.len())];
    for bss in networks.iter().take(30) {
        out.push(alloc::format!(
            "  {:<32} ch {:>3} {:>4} dBm {:?}",
            bss.name(),
            bss.channel.number,
            bss.signal_dbm,
            bss.security()
        ));
    }
    log(alloc::format!("shell scan: {} frames, {} networks", frames.len(), networks.len()));
    out
}

/// The SMBIOS 0xF8 board data variant, if the platform names one.
fn smbios_variant() -> Option<String> {
    let (formatted, strings) = crate::hwprofile::structure(ath12k::bdf::SMBIOS_TYPE)?;
    let parsed = ath12k::bdf::parse_smbios(&formatted, strings.first().map_or(&[][..], Vec::as_slice));
    if let Some(alpha2) = parsed.alpha2 {
        log(alloc::format!("SMBIOS 0xF8: country {}", String::from_utf8_lossy(&alpha2)));
    }
    if let Some(variant) = &parsed.variant {
        log(alloc::format!("SMBIOS 0xF8: board data variant '{variant}'"));
    }
    parsed.variant
}

/// `ath12k ...` in the kernel shell.
pub fn shell(argument: &str) -> Vec<String> {
    let mut words = argument.split_whitespace();
    match words.next().unwrap_or("status") {
        "start" => match start(words.next()) {
            Ok(line) => alloc::vec![line],
            Err(err) => alloc::vec![err],
        },
        "diag" => diag(),
        "scan" => shell_scan(),
        "status" | "" => status(),
        _ => alloc::vec![String::from("ath12k status | start [firmware root] | diag | scan")],
    }
}

fn status() -> Vec<String> {
    let mut out = Vec::new();
    match *CARD.lock() {
        Some(card) => out.push(alloc::format!(
            "WCN7850 at {}, subsystem {:04x}:{:04x}: {}",
            card.device.address,
            card.subsystem_vendor,
            card.subsystem_device,
            stage().words()
        )),
        None => out.push(String::from("no WCN7850 (17cb:1107) on this machine")),
    }
    out.extend(LINES.lock().iter().rev().take(40).rev().cloned());
    out
}

fn diag() -> Vec<String> {
    let mut out = status();
    let base = BAR_VIRT.load(Ordering::Acquire);
    let len = BAR_LEN.load(Ordering::Acquire);
    if base != 0 {
        let r = |offset: usize| -> u32 {
            if offset + 4 > len {
                return u32::MAX;
            }
            // SAFETY: inside BAR 0, mapped uncached for good by the task.
            unsafe { ((base + offset) as *const u32).read_volatile() }
        };
        let bhi = BHI_AT.load(Ordering::Acquire);
        out.push(alloc::format!(
            "registers: MHICTRL {:#x} MHISTATUS {:#x} (state {}), BHI EXECENV {} STATUS {:#x} ERRCODE {:#x}",
            r(ath12k::mhi::MHICTRL),
            r(ath12k::mhi::MHISTATUS),
            ath12k::mhi::State::of_status(r(ath12k::mhi::MHISTATUS)).name(),
            ath12k::mhi::Ee::from_u32(r(bhi + ath12k::mhi::BHI_EXECENV)).name(),
            r(bhi + ath12k::mhi::BHI_STATUS),
            r(bhi + ath12k::mhi::BHI_ERRCODE),
        ));
    } else {
        out.push(String::from("registers: the card is not mapped (driver not running)"));
    }
    if let Some(shared) = radio::SHARED.lock().as_ref() {
        out.extend(shared.report.iter().cloned());
        out.push(alloc::format!("radio: {} requests queued, {} frames waiting, {} dropped", shared.requests.len(), shared.frames.len(), shared.dropped));
    }
    let hint = HINT.lock().clone();
    out.push(alloc::format!("firmware: {}", fw::find_dir(hint.as_deref()).unwrap_or_else(|| String::from("not found"))));
    out
}

/// Census verdict for the card (`pci`, Device Manager): the driver is in the
/// kernel, what it lacks is the firmware.
#[must_use]
pub fn census_note(address: pci::Address) -> Option<&'static str> {
    let card = (*CARD.lock())?;
    (card.device.address == address).then(|| match stage() {
        Stage::WaitingFirmware => "ath12k is in this kernel and waits for its firmware (package wifi-ath12k)",
        Stage::Booting => "ath12k is booting the firmware",
        Stage::Failed => "ath12k could not start the card (ath12k status)",
        _ => "ath12k",
    })
}
