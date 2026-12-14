//! Intel Wi-Fi (03.12.2026): the `iwlwifi`/`iwlmvm` cards of most laptops —
//! AX200, AX201 (Ice/Comet/Tiger/Alder Lake CNVi), AX210, AX211, and the
//! 9560/9461/9462 behind a Qu or so MAC; and (11.12.2026) the gen1 transport of
//! the 9000 family — the Wireless-AC 9560 on the Cannon Lake CNVi (PCI
//! 8086:a370) of the ThinkPad P52 and the discrete 9260 (`trans1.rs`,
//! `mvm1.rs`). The 7000/8000 families (7260…8265) are named in the ID table
//! but not driven.
//!
//! # How it comes up
//!
//! 1. `probe` (from the Wi-Fi probe of the kernel) finds the card, maps BAR0,
//!    reads `CSR_HW_REV` and the radio and works out the firmware file
//!    (`iwlwifi::ids::firmware_prefix`). Nothing else touches the card yet.
//! 2. The task `iwlwifi` looks for the file in `/opt/wifi-iwlwifi/firmware/`
//!    (package `wifi-iwlwifi`, installed by `drvd` from `/media` or the driver
//!    catalogue), `/lib/firmware/` and `/lib/firmware/intel/iwlwifi/`. While
//!    it is missing the device list says `firmware` and `drvd` fetches the
//!    package; the task looks again every 3 s.
//! 3. The firmware boots from the context info (`trans`), reports `ALIVE`,
//!    takes the PNVM (AX210), reads its NVM, gets the regulatory domain, the
//!    scan configuration and the station's MAC context (`mvm`).
//! 4. The card goes to the PC Wi-Fi layer as a `wifi::radio::Radio`: the
//!    station of `crates/wifi` scans through the firmware, joins (here: PHY
//!    context, binding, station, TX queues, session protection), runs WPA2/3
//!    and hands the CCMP keys to the firmware, which encrypts and decrypts.
//!
//! Every step writes a line to the log (`iwlwifi     : ...`): on a machine
//! without a debugger the log is the only witness, and the lines are chosen to
//! say where it stopped — see ROADMAP «Wi-Fi Intel».

mod mvm;
mod mvm1;
mod trans;
mod trans1;

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, Ordering};

use iwlwifi::cmd::NvmInfo;
use iwlwifi::ids::{self, Family, Model};
use wifi::radio::{Caps, Channel, Join, Key, Radio, RadioError, RxInfo, ScanRequest, TxOpts};

use crate::mm::{PageFlags, VirtAddr};
use crate::pci::{self, Device};
use crate::sync::SpinLock;
use trans::{ImageInfo, Mem, PacketQueue, Regs, RxQueue, TxQueue};
use trans1::Gen1;

/// `iwlwifi     : …` in the log.
/// 13.12: the line is also kept for `wifi log` (the screen of a Live stick
/// without LOG.TXT).
macro_rules! log {
    ($($arg:tt)*) => {{
        let line = alloc::format!($($arg)*);
        crate::kprintln!("  iwlwifi     : {}", line);
        crate::wifi::pc::note_line("iwlwifi", &line);
    }};
}
pub(crate) use log;

/// Where the package puts the files.
const FIRMWARE_DIRS: [&str; 3] = ["/opt/wifi-iwlwifi/firmware", "/lib/firmware", "/lib/firmware/intel/iwlwifi"];
/// BAR0 bytes mapped (the CSR, HBUS, FH and MSI-X blocks).
const WINDOW: usize = 0x4000;

/// Where the card is, for the device list.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum State {
    /// Not probed (or not ours).
    None = 0,
    /// Probed; firmware not looked for yet.
    Probed = 1,
    /// The firmware file is not on the disk.
    NoFirmware = 2,
    /// Booting the firmware.
    Starting = 3,
    /// Firmware running, card handed to the Wi-Fi layer.
    Running = 4,
    /// Could not start (reason in the log).
    Failed = 5,
}

static STATE: AtomicU8 = AtomicU8::new(0);
static ADDRESS: SpinLock<Option<pci::Address>> = SpinLock::new(None);
/// The probed card, handed to the task that boots it.
static PENDING: SpinLock<Option<Card>> = SpinLock::new(None);

fn set_state(state: State) {
    let old = STATE.swap(state as u8, Ordering::AcqRel);
    if old != state as u8 {
        crate::devices::changed();
    }
}

fn state() -> u8 {
    STATE.load(Ordering::Acquire)
}

/// Do we drive this PCI ID (the gen2 families, 22000 and AX210, and the gen1
/// 9000 family).
#[must_use]
pub fn supports(vendor: u16, device: u16) -> bool {
    ids::lookup(vendor, device).is_some_and(|m| (m.family.gen2() || m.family == Family::F9000) && m.fw != ids::Fw::None)
}

/// Why the card did not start (the last attempt's error), for the device list.
static FAILURE: SpinLock<String> = SpinLock::new(String::new());

/// State of the card for the device list: `firmware` while the file is
/// missing (`drvd` then installs the package), `failed` when its firmware
/// did not come up (14.12: it used to say `idle`, «not on this device»),
/// `idle` otherwise until the card runs (then the claim says `active`).
#[must_use]
pub fn census_state(address: pci::Address) -> &'static str {
    if *ADDRESS.lock() != Some(address) {
        return "idle";
    }
    match state() {
        s if s == State::NoFirmware as u8 => "firmware",
        s if s == State::Failed as u8 => "failed",
        _ => "idle",
    }
}

/// The reason of a `failed` card in one line (no tabs), for the device list.
#[must_use]
pub fn census_note(address: pci::Address) -> Option<String> {
    if census_state(address) != "failed" {
        return None;
    }
    let why = FAILURE.lock();
    let line: String = why.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect();
    Some(if line.is_empty() { String::from("the firmware did not start (see 'wifi log')") } else { line })
}

/// Counters for `wifi status`.
#[derive(Default, Clone, Copy)]
pub(crate) struct Counters {
    rx: u64,
    rx_bad: u64,
    rx_dropped: u64,
    tx: u64,
    tx_failed: u64,
    fw_errors: u32,
    timeouts: u32,
    bad_rb: u32,
    missed_beacons: u32,
}

/// One Intel Wi-Fi card.
pub(crate) struct Card {
    regs: Regs,
    device: Device,
    model: &'static Model,
    family: Family,
    ax210: bool,
    /// Gen1 transport (9000): the code of `trans1.rs` and `mvm1.rs`.
    gen1: bool,
    g1: Gen1,
    integrated: bool,
    hw_rev: u32,
    rf_id: u32,
    prefix: String,
    product: &'static str,
    fw_file: &'static ids::FwFile,
    // transport
    cmdq: TxQueue,
    rxq: RxQueue,
    fw_mem: Vec<Mem>,
    paging: Vec<Mem>,
    ctxt: Option<Mem>,
    scratch: Option<Mem>,
    prph_info: Option<Mem>,
    iml: Option<Mem>,
    pnvm: Option<Mem>,
    responses: PacketQueue,
    notifications: PacketQueue,
    frames: VecDeque<Vec<u8>>,
    alive: Option<iwlwifi::cmd::Alive>,
    image_info: Option<ImageInfo>,
    dead: bool,
    counters: Counters,
    // MVM
    mac: [u8; 6],
    tx_ant: u32,
    rx_ant: u32,
    nvm: Option<NvmInfo>,
    channels: Vec<u32>,
    mac_added: bool,
    bound: Option<Channel>,
    sta_added: bool,
    queues: [Option<TxQueue>; 2],
    bss: Option<wifi::radio::BssConf>,
    aid: u16,
    authorized: bool,
    tlc: bool,
    keys: u8,
    scanning: bool,
    scan_done: bool,
}

/// At boot (`net::init`): look for a card.
///
/// # Safety
///
/// As `net::init`.
pub unsafe fn note_at_boot(rsdp: u64) {
    if rsdp == 0 && !pci::has_tree_host() {
        return;
    }
    // SAFETY: the caller's contract.
    let Ok(root) = (unsafe { pci::Root::discover(rsdp) }) else { return };
    // SAFETY: the caller's contract.
    let _ = unsafe { probe(&root) };
}

/// Find an Intel Wi-Fi card we drive and get it ready for its firmware.
/// `true` when there is one (the task then boots it).
///
/// # Safety
///
/// As `net::init`: the kernel's page tables, `root` from ACPI.
pub unsafe fn probe(root: &pci::Root) -> bool {
    if !cfg!(target_arch = "x86_64") || state() != State::None as u8 {
        return false;
    }
    let mut found: Option<(Device, &'static Model)> = None;
    let mut other: Option<(Device, &'static Model)> = None;
    // SAFETY: the caller's contract; the walk only reads configuration space.
    unsafe {
        pci::for_each(root, |device| {
            // `/etc/drivers.cfg` gave the card to the Linux driver (13.12).
            if crate::net::ldhost::reserved(device) {
                return true;
            }
            if let Some(model) = ids::lookup(device.vendor, device.device) {
                if supports(device.vendor, device.device) {
                    found = Some((*device, model));
                    return false;
                }
                other = Some((*device, model));
            }
            true
        });
    }
    let Some((device, model)) = found else {
        if let Some((device, model)) = other {
            log!(
                "{} 8086:{:04x} ({}, family {}): this family is not driven yet (gen1 transport / MLD firmware)",
                device.address,
                device.device,
                model.product,
                model.family.name()
            );
            let why = alloc::format!("семейство {} этим драйвером пока не ведётся", model.family.name());
            crate::wifi::pc::note_card("iwlwifi", model.product, crate::wifi::pc::CardStage::Unsupported, &why);
        }
        return false;
    };
    // SAFETY: the caller's contract.
    match unsafe { Card::new(device, model) } {
        Ok(card) => {
            *ADDRESS.lock() = Some(device.address);
            set_state(State::Probed);
            // 13.12: the desktop shows the card from now on, not only when
            // it runs; «Повторить» / `wifi retry` start it again.
            crate::wifi::pc::note_card("iwlwifi", card.product, crate::wifi::pc::CardStage::Found, "");
            crate::wifi::pc::set_retry(retry);
            *PENDING.lock() = Some(card);
            match crate::sched::spawn_daemon("iwlwifi", boot_task) {
                Ok(_) => true,
                Err(err) => {
                    log!("the boot task did not start: {err}");
                    set_state(State::Failed);
                    false
                }
            }
        }
        Err(err) => {
            log!("{} 8086:{:04x}: {err}", device.address, device.device);
            crate::wifi::pc::note_card("iwlwifi", model.product, crate::wifi::pc::CardStage::Failed, &err);
            false
        }
    }
}

impl Card {
    /// # Safety
    ///
    /// As [`probe`].
    unsafe fn new(device: Device, model: &'static Model) -> Result<Self, String> {
        let bar = device.memory_bar(0).ok_or("BAR0 is not a memory window")?;
        if device.memory_bar_size(0).is_some_and(|size| (size as usize) < WINDOW) {
            return Err(String::from("BAR0 is smaller than the register window"));
        }
        // SAFETY: no ring address is known to the card yet; bus master is
        // needed for the boot, INTx stays disabled (`enable_bus_master`).
        unsafe { device.enable_bus_master() };
        let virt: VirtAddr = bar.to_direct_map();
        // SAFETY: device registers, mapped uncached.
        unsafe { crate::arch::map_active(virt, bar, WINDOW, PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE) }
            .map_err(|_| String::from("cannot map BAR0"))?;
        let regs = Regs(virt.as_usize());
        let hw_rev = regs.r32(iwlwifi::regs::CSR_HW_REV);
        if hw_rev == u32::MAX {
            return Err(String::from("CSR_HW_REV reads all ones: the card is not on the bus (power? PCIe link?)"));
        }
        regs.w32(iwlwifi::regs::CSR_INT_MASK, 0);
        regs.w32(iwlwifi::regs::CSR_INT, u32::MAX);
        let family = model.family;
        let ax210 = family == Family::Ax210;
        let gen1 = !family.gen2();
        let mut card = Self {
            regs,
            device,
            model,
            family,
            ax210,
            gen1,
            g1: Gen1::new(),
            integrated: model.integrated,
            hw_rev,
            rf_id: 0,
            prefix: String::new(),
            product: model.product,
            fw_file: &ids::FIRMWARE[0],
            cmdq: TxQueue::new(iwlwifi::queue::CMD_QUEUE_SIZE as u16, 2048, ax210).map_err(String::from)?,
            // A gen1 card builds its queues when it boots.
            rxq: if gen1 { RxQueue::sized(false, 8, 8) } else { RxQueue::new(ax210) }.map_err(String::from)?,
            fw_mem: Vec::new(),
            paging: Vec::new(),
            ctxt: None,
            scratch: None,
            prph_info: None,
            iml: None,
            pnvm: None,
            responses: VecDeque::new(),
            notifications: VecDeque::new(),
            frames: VecDeque::new(),
            alive: None,
            image_info: None,
            dead: false,
            counters: Counters::default(),
            mac: [0; 6],
            tx_ant: 1,
            rx_ant: 1,
            nvm: None,
            channels: Vec::new(),
            mac_added: false,
            bound: None,
            sta_added: false,
            queues: [None, None],
            bss: None,
            aid: 0,
            authorized: false,
            tlc: false,
            keys: 0,
            scanning: false,
            scan_done: true,
        };
        let (rf, crf, cnv) = card.read_radio();
        card.rf_id = rf;
        if card.integrated {
            if let Some(radio) = ids::Radio::from_rf_id(rf) {
                card.product = radio.product();
            }
        }
        let prefix = ids::firmware_prefix(model, hw_rev, rf).map_err(|e| alloc::format!("no firmware name: {e:?}"))?;
        log!(
            "{} 8086:{:04x} {} (family {}{}), CSR_HW_REV {hw_rev:#x} (mac type {:#x} step {}), RF {rf:#x} (CRF {crf:#x}, CNV {cnv:#x})",
            device.address,
            device.device,
            card.product,
            family.name(),
            if card.integrated { ", CNVi" } else { "" },
            ids::mac_type(hw_rev),
            ids::mac_step(family, hw_rev),
        );
        card.fw_file = ids::firmware_file(&prefix).ok_or_else(|| alloc::format!("firmware iwlwifi-{prefix} is not in the wifi-iwlwifi package"))?;
        log!("firmware {} (API {}), package wifi-iwlwifi {}", card.fw_file.name, card.fw_file.api, ids::LINUX_FIRMWARE_TAG);
        card.prefix = prefix;
        Ok(card)
    }
}

/// Read a file (`None` when it is not there).
fn read_file(path: &str) -> Option<Vec<u8>> {
    let node =
        crate::fs::resolve_as(crate::vfs::perm::Credentials::ROOT, path, crate::vfs::perm::Access::NONE)?.ok()?;
    let size = node.metadata().size as usize;
    let mut data = alloc::vec![0u8; size];
    let mut done = 0;
    while done < size {
        let n = node.read_at(done as u64, &mut data[done..]).ok()?;
        if n == 0 {
            return None;
        }
        done += n;
    }
    Some(data)
}

fn find_file(name: &str) -> Option<(Vec<u8>, String)> {
    FIRMWARE_DIRS
        .iter()
        .find_map(|dir| {
            let path = alloc::format!("{dir}/{name}");
            read_file(&path).map(|data| (data, path))
        })
        .or_else(|| from_stick(name))
}

/// Sticks the live system mounts (as the AMD firmware path). 11.12: and their
/// ISO 9660 trees - the single release ISO keeps `IWLWIFI.FPK` there (as
/// `IWLWIFI.FZC`), not on the ESP; on a Ventoy stick it is the tree of the
/// ISO file (`usb::storage`).
const STICKS: [&str; 8] = ["/usb", "/usb1", "/usb2", "/usb3", "/iso-usb", "/iso-usb1", "/iso-usb2", "/iso-usb3"];

/// The live system has no `/opt/wifi-iwlwifi` (the package is too big for
/// its RAM disk): take `firmware/<name>` straight out of the package on the
/// stick, `\FREEOS\PKG\IWLWIFI.FPK`, checked by its CRC.
fn from_stick(name: &str) -> Option<(Vec<u8>, String)> {
    let wanted = alloc::format!("firmware/{name}");
    for stick in STICKS {
        let path = alloc::format!("{stick}/FREEOS/PKG/IWLWIFI.FPK");
        let Some(Ok(node)) =
            crate::fs::resolve_as(crate::vfs::perm::Credentials::ROOT, &path, crate::vfs::perm::Access::NONE)
        else {
            continue;
        };
        let read = |at: u64, len: usize| -> Option<Vec<u8>> {
            let mut out = alloc::vec![0u8; len];
            let mut done = 0;
            while done < len {
                let n = node.read_at(at + done as u64, &mut out[done..]).ok()?;
                if n == 0 {
                    return None;
                }
                done += n;
            }
            Some(out)
        };
        let head = read(0, fpk::HEADER_SIZE)?;
        let header = fpk::Header::parse(&head).ok()?;
        let manifest_bytes = read(header.manifest_offset(), header.manifest_len as usize)?;
        let manifest = fpk::Manifest::parse(&header, &manifest_bytes).ok()?;
        let entry = manifest.files().flatten().find(|f| f.path == wanted)?;
        let data = read(header.payload_offset() + entry.offset, entry.size as usize)?;
        if fpk::crc32(&data) != entry.crc {
            log!("{path}: {wanted} fails its CRC");
            return None;
        }
        return Some((data, alloc::format!("{path}:{wanted}")));
    }
    None
}

/// The task: wait for the firmware, boot it, hand the card over. A card that
/// failed stays in [`PENDING`] (13.12): «Параметры › Wi-Fi» and `wifi retry`
/// start it again ([`retry`]).
fn boot_task() {
    let Some(mut card) = PENDING.lock().take() else { return };
    let mut said = false;
    let file = loop {
        if let Some((data, path)) = find_file(card.fw_file.name) {
            log!("{path}: {} bytes", data.len());
            break data;
        }
        if !said {
            log!(
                "{} is not on this system yet; waiting for the package wifi-iwlwifi (drvd installs it from /media or the driver catalogue)",
                card.fw_file.name
            );
            let why = alloc::format!(
                "нет файла {} (пакет wifi-iwlwifi; Live берёт его из \\FREEOS\\PKG\\IWLWIFI.FPK на флешке)",
                card.fw_file.name
            );
            crate::wifi::pc::note_card("iwlwifi", card.product, crate::wifi::pc::CardStage::NoFirmware, &why);
            said = true;
        }
        set_state(State::NoFirmware);
        crate::sched::sleep_ms(3_000);
    };
    if file.len() as u64 != card.fw_file.size {
        log!("{}: {} bytes, the package lists {}; trying it anyway", card.fw_file.name, file.len(), card.fw_file.size);
    }
    let pnvm = ids::pnvm_file(&card.prefix).and_then(|f| find_file(f.name)).map(|(data, _)| data);
    set_state(State::Starting);
    crate::wifi::pc::note_card("iwlwifi", card.product, crate::wifi::pc::CardStage::Starting, "");
    let mut last = String::new();
    for attempt in 1..=3 {
        match card.boot(&file, pnvm.as_deref()) {
            Ok(()) => {
                crate::devices::claim(card.device.address, "iwlwifi");
                set_state(State::Running);
                log!("ready: {} ({})", card.product, mvm::mac_text(card.mac));
                register(Box::new(card));
                return;
            }
            Err(err) => {
                log!("start {attempt} of 3 failed: {err}");
                last = err;
                card.stop_device();
                crate::sched::sleep_ms(500);
            }
        }
    }
    FAILURE.lock().clone_from(&last);
    set_state(State::Failed);
    log!("the card stays off; send LOG.TXT (lines 'iwlwifi') or a photo of `wifi`");
    crate::wifi::pc::note_card("iwlwifi", card.product, crate::wifi::pc::CardStage::Failed, &last);
    *PENDING.lock() = Some(card);
}

/// Start a card that failed again (13.12: «Повторить» / the switch of
/// «Параметры › Wi-Fi», `wifi retry`). `false` - it is not a failed card.
fn retry() -> bool {
    if state() != State::Failed as u8 || PENDING.lock().is_none() {
        return false;
    }
    set_state(State::Probed);
    log!("starting the card again (asked from the desktop or the shell)");
    match crate::sched::spawn_daemon("iwlwifi", boot_task) {
        Ok(_) => true,
        Err(err) => {
            log!("the boot task did not start: {err}");
            set_state(State::Failed);
            false
        }
    }
}

/// The card once its firmware runs, until the PC Wi-Fi layer takes it.
static RADIO: SpinLock<Option<Box<Card>>> = SpinLock::new(None);

/// Hand the card to the PC Wi-Fi layer (`wifi::pc`): it scans, joins and runs
/// WPA2/WPA3 (`crates/wpa`) through the `Radio` of this driver.
///
/// When another driver took the one Wi-Fi slot first the card waits here and
/// `iwlwifi scan` in the shell drives it directly.
fn register(card: Box<Card>) {
    if crate::wifi::pc::present() {
        log!("another Wi-Fi card is registered already; this one answers 'iwlwifi scan' only");
        *RADIO.lock() = Some(card);
        return;
    }
    log!("radio ready: handed to the PC Wi-Fi layer (firmware scan, then WPA2/WPA3 in software for this family)");
    crate::wifi::pc::register(card);
}

/// `iwlwifi [status|scan]` in the shell.
#[must_use]
pub fn shell(argument: &str) -> Vec<String> {
    match argument.trim() {
        "" | "status" => {
            let words = match state() {
                0 => "no Intel Wi-Fi card this driver runs on this machine",
                1 => "card found, looking for its firmware",
                2 => "card found, its firmware is not on the disk (package wifi-iwlwifi)",
                3 => "booting the firmware",
                4 => "running",
                _ => "failed to start (see the log lines 'iwlwifi')",
            };
            let mut out = alloc::vec![alloc::format!("iwlwifi: {words}")];
            if let Some(card) = RADIO.lock().as_ref() {
                out.extend(card.report());
            } else if state() == State::Running as u8 {
                out.push(String::from("the card is with the PC Wi-Fi layer: see 'wifi status'"));
            }
            out
        }
        "scan" => scan_now(),
        other if other.starts_with("find ") => {
            // `iwlwifi find <prefix>`: where the firmware of a prefix would
            // come from (without a card).
            let prefix = other[5..].trim();
            match ids::firmware_file(prefix) {
                None => alloc::vec![alloc::format!("iwlwifi: no pinned firmware for '{prefix}'")],
                Some(file) => match find_file(file.name) {
                    Some((data, path)) => alloc::vec![alloc::format!(
                        "iwlwifi: {}: {} bytes from {path}{}",
                        file.name,
                        data.len(),
                        if data.len() as u64 == file.size { "" } else { " (size differs from the package list)" }
                    )],
                    None => alloc::vec![alloc::format!("iwlwifi: {} is not on this system", file.name)],
                },
            }
        }
        _ => alloc::vec![String::from("usage: iwlwifi [status | scan | find <prefix>]")],
    }
}

/// A firmware scan of every channel the NVM allows, networks listed.
fn scan_now() -> Vec<String> {
    let mut guard = RADIO.lock();
    let Some(card) = guard.as_mut() else {
        return alloc::vec![String::from("iwlwifi: the card is not running")];
    };
    let mut channels = Vec::new();
    for (band, number) in iwlwifi::scan::channels_from_flags(&card.channels, false) {
        let ch = Channel::new(number);
        if band == iwlwifi::cmd::Band::B5 && !ch.is_5ghz() {
            continue;
        }
        channels.push((ch, false));
    }
    if channels.is_empty() {
        for n in 1..=13 {
            channels.push((Channel::new(n), false));
        }
    }
    let request = ScanRequest { channels, ssid: Vec::new() };
    if let Err(err) = card.start_scan(&request) {
        return alloc::vec![alloc::format!("iwlwifi: scan refused: {err}")];
    }
    let mut seen: Vec<([u8; 6], String, u8, i8)> = Vec::new();
    let mut buf = alloc::vec![0u8; 4096];
    let until = crate::time::uptime_ms() + 15_000;
    loop {
        while let Some(info) = card.receive(&mut buf) {
            let f = &buf[..info.len];
            if f.len() < 36 || !(f[0] == 0x80 || f[0] == 0x50) {
                continue;
            }
            let mut bssid = [0u8; 6];
            bssid.copy_from_slice(&f[16..22]);
            let (mut ssid, mut channel) = (String::new(), info.channel.number);
            let mut at = 36;
            while at + 2 <= f.len() {
                let (id, len) = (f[at], usize::from(f[at + 1]));
                let Some(body) = f.get(at + 2..at + 2 + len) else { break };
                match id {
                    0 => ssid = String::from_utf8_lossy(body).into_owned(),
                    3 if len == 1 => channel = body[0],
                    _ => {}
                }
                at += 2 + len;
            }
            match seen.iter_mut().find(|s| s.0 == bssid) {
                Some(s) => s.3 = s.3.max(info.signal_dbm),
                None => seen.push((bssid, ssid, channel, info.signal_dbm)),
            }
        }
        if card.hw_scan_done() || crate::time::uptime_ms() > until {
            break;
        }
    }
    seen.sort_by(|a, b| b.3.cmp(&a.3));
    let mut out = alloc::vec![alloc::format!("iwlwifi: {} access point(s)", seen.len())];
    for (bssid, ssid, channel, signal) in seen {
        let name = if ssid.is_empty() { String::from("(hidden)") } else { ssid };
        out.push(alloc::format!("{:<32} {} ch {channel:>3} {signal:>4} dBm", name, mvm::mac_text(bssid)));
    }
    out
}

impl Card {
    /// Boot the firmware and bring it up.
    fn boot(&mut self, file: &[u8], pnvm: Option<&[u8]>) -> Result<(), String> {
        self.dead = false;
        self.responses.clear();
        self.notifications.clear();
        self.frames.clear();
        self.mac_added = false;
        if self.gen1 {
            log!("boot of a gen1 card ({} family): INIT image, runtime image, firmware paging", self.family.name());
            return self.boot_gen1(file);
        }
        self.start_fw(file)?;
        if let Some(info) = &self.image_info {
            log!("booting {} (API {})", info.human, info.api);
        }
        self.wait_alive(pnvm)?;
        self.mvm_up()
    }
}

// ---------------------------------------------------------------------------
// The card as a radio of the PC Wi-Fi layer
// ---------------------------------------------------------------------------

/// Our HT capabilities element body: one stream, 20 MHz, short GI, MCS 0–7,
/// no A-MPDU reception (the station declines block-ack sessions).
const HT_CAPS: [u8; 26] = [
    0x2C, 0x00, // SM power save disabled, short GI 20
    0x00, // A-MPDU parameters
    0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, // RX MCS 0-7
    0, 0, // highest rate
    0x01, 0, 0, 0, // TX MCS set defined
    0, 0, // extended capabilities
    0, 0, 0, 0, // beamforming
    0, // ASEL
];

impl Radio for Card {
    fn name(&self) -> &'static str {
        "iwlwifi"
    }

    fn product(&self) -> &'static str {
        self.product
    }

    fn address(&self) -> [u8; 6] {
        self.mac
    }

    fn caps(&self) -> Caps {
        let (b2, b5) = self.bands();
        Caps { band_2ghz: b2, band_5ghz: b5, hw_scan: true, ht_caps: Some(HT_CAPS), max_power_dbm: 20 }
    }

    fn set_channel(&mut self, _channel: Channel) -> Result<(), RadioError> {
        // The firmware tunes by itself: scans by `hw_scan`, the network's
        // channel by the PHY context of `join`.
        Ok(())
    }

    fn transmit(&mut self, frame: &[u8], opts: TxOpts) -> Result<(), RadioError> {
        if self.dead {
            return Err(RadioError::Failed("the firmware is dead"));
        }
        self.tx_frame(frame, opts.robust, opts.hw_key.is_some())
    }

    fn receive(&mut self, buf: &mut [u8]) -> Option<RxInfo> {
        if self.frames.is_empty() && !self.dead {
            self.poll_rx();
            self.handle_notifications();
        }
        self.rx_frame(buf)
    }

    fn join(&mut self, join: &Join) -> Result<(), RadioError> {
        let result = match join {
            Join::Idle => {
                self.leave();
                Ok(())
            }
            Join::Authenticating(conf) => self.join_auth(conf),
            Join::Associated(conf, aid) => self.join_assoc(conf, *aid, false),
            Join::Authorized(conf, aid) => self.join_assoc(conf, *aid, true),
        };
        result.map_err(|err| {
            log!("join: {err}");
            RadioError::Failed("the firmware refused the join")
        })
    }

    fn set_key(&mut self, key: &Key<'_>) -> Result<(), RadioError> {
        match self.set_key_fw(key) {
            Ok(()) => Ok(()),
            Err(err) if err == "unsupported" => Err(RadioError::Unsupported),
            Err(err) => {
                log!("key: {err}");
                Err(RadioError::Failed("the firmware refused the key"))
            }
        }
    }

    fn clear_keys(&mut self) {
        self.clear_keys_fw();
    }

    fn hw_scan(&mut self, request: &ScanRequest) -> Result<(), RadioError> {
        self.start_scan(request).map_err(|err| {
            log!("scan: {err}");
            RadioError::Failed("the firmware refused the scan")
        })
    }

    fn hw_scan_done(&mut self) -> bool {
        self.poll_rx();
        self.handle_notifications();
        if self.dead {
            return true;
        }
        self.scan_done
    }

    fn tick(&mut self, _now_ms: u64) {
        if self.dead {
            return;
        }
        self.poll_rx();
        self.handle_notifications();
        self.check_errors();
    }

    fn report(&self) -> Vec<String> {
        let c = self.counters;
        let mut out = Vec::new();
        out.push(alloc::format!(
            "iwlwifi {} 8086:{:04x}, firmware {} {}",
            self.device.address,
            self.device.device,
            self.fw_file.name,
            self.image_info.as_ref().map_or("", |i| i.human.as_str())
        ));
        if self.gen1 {
            out.push(alloc::format!(
                "gen1 transport: scheduler at {:#x}, {} PHY database entries, {} paging blocks, scan slots {}",
                self.g1.scd_base,
                self.g1.phy_db.commands().len(),
                self.g1.paging.len(),
                self.g1.scan_slots
            ));
        }
        out.push(alloc::format!(
            "frames rx {} (bad {}, dropped {}) tx {} (failed {}); firmware errors {}, command timeouts {}, missed beacons {}{}",
            c.rx,
            c.rx_bad,
            c.rx_dropped,
            c.tx,
            c.tx_failed,
            c.fw_errors,
            c.timeouts,
            c.missed_beacons,
            if self.dead { "; FIRMWARE DEAD" } else { "" }
        ));
        out
    }
}
