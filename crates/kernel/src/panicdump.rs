//! The kernel panic dump on disk (29.11).
//!
//! # Why a second copy
//!
//! `crashlog` keeps the tail of the log in RAM, and that survives a reset but
//! not a power-off - and a person whose machine froze on a black screen holds
//! the power button. The dump here goes to the disk, so the next boot can say
//! "the system restarted after an error" and offer to send the report.
//!
//! # Where
//!
//! `\FREEOS\PANIC.DMP` on the ESP of an installed system: 256 KiB in one run of
//! clusters, made (or checked) at every boot by [`prepare`], long before any
//! panic. FAT keeps no checksums of the data, so the panic handler may write
//! raw sectors into the file: it does not touch the FAT, a directory or any
//! file system lock - only the disk, and only through
//! [`crate::block::Shared::try_use_now`], which gives up instead of waiting.
//! A live system has no ESP of its own; there only `crashlog` works (TODO:
//! the stick's preallocated files, as `DISPLAY.CFG`).
//!
//! # Layout
//!
//! Sector 0 is the header (`FOSDUMP1`, version, length, CRC-32 of the text,
//! the boot it was written in); the text starts at byte 512. The header is
//! written last, after the text and a flush: a dump cut off half-way has no
//! header and is not reported. After the next boot copied it to
//! `/var/crash/panic.txt` the header is zeroed - one dump is reported once.
//!
//! # The text
//!
//! `key: value` lines (`reason`, `location`, `code`, `version`, `uptime`)
//! that `/bin/bugreport` reads, a blank line, then the tail of the kernel log.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, Ordering};

use disk::BlockDevice as _;

use crate::block::Shared;
use crate::kprintln;
use crate::sync::SpinLock;

/// The file on the ESP (8.3: the loader's FAT writer knows no long names).
const PATH: &str = "FREEOS/PANIC.DMP";
/// Its size: the header and the text.
const SIZE: u64 = 256 * 1024;
/// The header's bytes; on a disk with bigger sectors it takes one sector.
const HEADER: usize = 512;

/// Where the text starts: one header, whole sectors.
const fn head_len(sector: usize) -> usize {
    if sector > HEADER { sector } else { HEADER }
}
const MAGIC: [u8; 8] = *b"FOSDUMP1";
const VERSION: u32 = 1;
/// Where the next boot puts the dump.
pub const TEXT_PATH: &str = "/var/crash/panic.txt";
/// The "command" of the notification's «Отправить отчёт»: the desktop
/// recognises it and calls [`spawn_bugreport`] instead of running it.
pub const SEND_COMMAND: &str = "panicdump:send";
/// The address on the panic screen and its QR code.
pub const BUGS_URL: &str = "https://game.blueboxproduction.ru/bugs/";

struct Target {
    device: Shared,
    lba: u64,
    sector: usize,
}

static TARGET: SpinLock<Option<Target>> = SpinLock::new(None);
/// The panic handler is writing the dump: drivers must poll, the scheduler
/// is not to be asked (see `sched::is_running`).
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The dump was tried once already (a panic inside the dump must not loop).
static ENTERED: AtomicBool = AtomicBool::new(false);
/// What the previous boot's panic was, for the desktop's notification:
/// (code, reason). Taken once.
static FOUND: SpinLock<Option<(String, String)>> = SpinLock::new(None);

/// Whether the panic handler drives the disk now.
#[must_use]
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

// ── At boot ──────────────────────────────────────────────────────────────────

/// Find (or make) the dump file, report the previous boot's dump and keep the
/// file's place for a panic of this boot. Called once the state partition is
/// mounted and the disk layout is remembered (`slot::remember`).
pub fn prepare() {
    let Some((mut device, esp_lba)) = crate::slot::esp() else {
        kprintln!("  panicdump   : no ESP (live system); a panic leaves only the memory snapshot");
        return;
    };
    let sector = device.sector_size() as usize;
    if sector < 512 || sector > disk::MAX_SECTOR_SIZE || !sector.is_power_of_two() {
        kprintln!("  panicdump   : sector size {sector} not supported; no dump on disk");
        return;
    }
    let mut volume = match disk::fat32::open(&mut device, esp_lba) {
        Ok(volume) => volume,
        Err(err) => {
            kprintln!("  panicdump   : the ESP does not open ({err:?}); no dump on disk");
            return;
        }
    };
    let span = match volume.file_span(&mut device, PATH) {
        Ok(Some((lba, sectors, size))) if u64::from(size) >= SIZE && sectors * sector as u64 >= SIZE => Some(lba),
        _ => None,
    };
    let lba = match span {
        Some(lba) => {
            recover(&mut device, lba, sector);
            lba
        }
        None => match make(&mut volume, &mut device, sector) {
            Ok(lba) => {
                kprintln!("  panicdump   : made \\FREEOS\\PANIC.DMP ({} KiB) for a panic dump", SIZE / 1024);
                lba
            }
            Err(err) => {
                kprintln!("  panicdump   : cannot make \\FREEOS\\PANIC.DMP ({err:?}); no dump on disk");
                return;
            }
        },
    };
    kprintln!("  panicdump   : a panic is written to \\FREEOS\\PANIC.DMP at sector {lba}");
    *TARGET.lock() = Some(Target { device, lba, sector });
}

/// Reserve the file in one run and zero its header.
fn make(volume: &mut disk::fat32::Volume, device: &mut Shared, sector: usize) -> Result<u64, disk::Error> {
    let reservation = volume.reserve_file(device, PATH, SIZE)?;
    let zero = [0u8; disk::MAX_SECTOR_SIZE];
    for index in 0..(head_len(sector) / sector) as u64 {
        device.write(reservation.first_lba + index, &zero[..sector])?;
    }
    volume.commit_file(device, PATH, &reservation, SIZE)?;
    Ok(reservation.first_lba)
}

/// A dump in the file: copy it to [`TEXT_PATH`], remember it for the
/// notification, zero the header.
fn recover(device: &mut Shared, lba: u64, sector: usize) {
    let mut block = [0u8; disk::MAX_SECTOR_SIZE];
    if device.read(lba, &mut block[..sector]).is_err() {
        kprintln!("  panicdump   : the dump file does not read");
        return;
    }
    let head = &block[..HEADER];
    if head[..8] != MAGIC {
        return;
    }
    let word = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let (version, len, crc) = (word(8), word(12) as usize, word(16));
    let skip = head_len(sector);
    let mut text = Vec::new();
    if version == VERSION && len <= SIZE as usize - skip && text.try_reserve_exact(len.next_multiple_of(sector)).is_ok() {
        text.resize(len.next_multiple_of(sector), 0);
        let first = lba + (skip / sector) as u64;
        let mut ok = true;
        for (index, chunk) in text.chunks_mut(sector).enumerate() {
            if device.read(first + index as u64, chunk).is_err() {
                ok = false;
                break;
            }
        }
        text.truncate(len);
        if !ok || fpk::crc32_update(0, &text) != crc {
            text.clear();
        }
    }
    // Reported once, whatever it was.
    let zero = [0u8; disk::MAX_SECTOR_SIZE];
    let _ = device.write(lba, &zero[..sector]);
    let _ = device.flush();
    if text.is_empty() {
        kprintln!("  panicdump   : the dump of the previous boot is damaged; dropped");
        return;
    }
    let text = String::from_utf8_lossy(&text).into_owned();
    let field = |key: &str| {
        text.lines()
            .take_while(|line| !line.trim().is_empty())
            .find_map(|line| line.split_once(':').filter(|(k, _)| k.trim() == key).map(|(_, v)| String::from(v.trim())))
            .unwrap_or_default()
    };
    let (reason, code) = (field("reason"), field("code"));
    kprintln!("  panicdump   : the previous boot panicked ({code}): {reason}");
    match save_text(&text) {
        Ok(()) => kprintln!("  panicdump   : saved to {TEXT_PATH} ({} bytes)", text.len()),
        Err(err) => kprintln!("  panicdump   : not saved to {TEXT_PATH} ({err})"),
    }
    *FOUND.lock() = Some((code, reason));
}

fn save_text(text: &str) -> Result<(), crate::vfs::VfsError> {
    use crate::fs;
    use crate::vfs::VfsError;
    use crate::vfs::perm::{Access, Credentials};
    let _ = fs::mkdir_as(Credentials::ROOT, "/var/crash", 0o755);
    let node = match fs::resolve_as(Credentials::ROOT, TEXT_PATH, Access::WRITE) {
        Some(Ok(node)) => node.truncate(0).map(|()| node),
        Some(Err(VfsError::NotFound)) | None => fs::create_as(Credentials::ROOT, TEXT_PATH, 0o644).unwrap_or(Err(VfsError::NotFound)),
        Some(Err(err)) => Err(err),
    }?;
    node.write_at(0, text.as_bytes())?;
    let _ = fs::sync_all();
    Ok(())
}

/// What `/bin/bugreport` sent, with the JSON of each report.
pub const SENT_LOG: &str = "/var/log/bugreport.log";

/// What `bugreport report` leaves for Settings (06.12).
const BUG_UI: &str = "/var/lib/bugreport/ui";

/// The answer of the last «Отправить отчёт»: the text of the file, read when
/// the page opens and once a second while it is open (not on every redraw).
static BUG_UI_TEXT: SpinLock<String> = SpinLock::new(String::new());

/// The state of the report button.
pub struct BugUi {
    /// `bugreport report` is running.
    pub sending: bool,
    /// Minutes until the button works again (0 = now).
    pub wait_minutes: u64,
    /// `ok`, `dup`, `wait`, `error` or empty.
    pub kind: String,
    /// The result line in Russian.
    pub text: String,
    /// The line and `sending` belong to the «Сохранить в файл» button (07.12).
    pub file: bool,
    /// Minutes until the file button works again (0 = now).
    pub file_wait_minutes: u64,
}

/// Read the file again; `true` if what the page shows may have changed.
pub fn bug_ui_reload() -> bool {
    use crate::vfs::perm::{Access, Credentials};
    let text = (|| {
        let node = crate::fs::resolve_as(Credentials::ROOT, BUG_UI, Access::READ)?.ok()?;
        let mut buffer = [0u8; 1024];
        let got = node.read_at(0, &mut buffer).ok()?;
        Some(String::from_utf8_lossy(&buffer[..got.min(buffer.len())]).into_owned())
    })()
    .unwrap_or_default();
    let mut cache = BUG_UI_TEXT.lock();
    let changed = *cache != text;
    *cache = text;
    changed
}

/// The button was pressed: show "sending" at once, before the program has
/// written its own file.
pub fn bug_ui_mark_sending() {
    let at = crate::time::now_unix().unwrap_or(0);
    *BUG_UI_TEXT.lock() = alloc::format!("state=sending\nat={at}\nnext=0\nkind=\ntext=\n");
}

/// The file button was pressed.
pub fn bug_ui_mark_saving() {
    let at = crate::time::now_unix().unwrap_or(0);
    *BUG_UI_TEXT.lock() = alloc::format!("state=sending\nat={at}\nnext=0\nfnext=0\nwhat=file\nkind=\ntext=\n");
}

/// Parse the cached file against the clock (`now` unix seconds, 0 = unknown).
#[must_use]
pub fn bug_ui_parse(text: &str, now: u64) -> BugUi {
    let get = |key: &str| text.lines().find_map(|line| line.strip_prefix(key).and_then(|rest| rest.strip_prefix('='))).unwrap_or("");
    let number = |key: &str| get(key).trim().parse::<u64>().unwrap_or(0);
    let (at, next, fnext) = (number("at"), number("next"), number("fnext"));
    let file = get("what") == "file";
    // A sender that died leaves "sending" behind: believe it for three minutes.
    let sending = get("state") == "sending" && (now == 0 || at == 0 || now.saturating_sub(at) < 180);
    let wait_minutes = if now > 0 && next > now { (next - now).div_ceil(60) } else { 0 };
    let file_wait_minutes = if now > 0 && fnext > now { (fnext - now).div_ceil(60) } else { 0 };
    let kind = String::from(get("kind"));
    // The «wait» line counts down with the clock, not with the minutes it was written with.
    let text = if kind == "wait" && file && file_wait_minutes > 0 {
        alloc::format!("Следующий файл можно сохранить через {file_wait_minutes} мин")
    } else if kind == "wait" && !file && wait_minutes > 0 {
        alloc::format!("Следующий отчёт можно отправить через {wait_minutes} мин")
    } else {
        String::from(get("text"))
    };
    BugUi { sending, wait_minutes, kind, text, file, file_wait_minutes }
}

/// The state of the report button now.
#[must_use]
pub fn bug_ui() -> BugUi {
    let now = crate::time::now_unix().unwrap_or(0);
    bug_ui_parse(&BUG_UI_TEXT.lock(), now)
}

/// Whether a file is there (Settings → Privacy).
#[must_use]
pub fn file_exists(path: &str) -> bool {
    use crate::vfs::perm::{Access, Credentials};
    matches!(crate::fs::resolve_as(Credentials::ROOT, path, Access::READ), Some(Ok(_)))
}

/// The stop code of the last dump still on the disk (`/var/crash/panic.txt`).
#[must_use]
pub fn last_code() -> Option<String> {
    use crate::vfs::perm::{Access, Credentials};
    let node = crate::fs::resolve_as(Credentials::ROOT, TEXT_PATH, Access::READ)?.ok()?;
    let mut head = [0u8; 1024];
    let got = node.read_at(0, &mut head).ok()?;
    let text = String::from_utf8_lossy(&head[..got.min(head.len())]);
    text.lines().find_map(|line| line.strip_prefix("code:").map(|code| String::from(code.trim())))
}

/// The previous boot's panic, once: (code, reason).
#[must_use]
pub fn take_notice() -> Option<(String, String)> {
    FOUND.lock().take()
}

// ── Reports ──────────────────────────────────────────────────────────────────

/// Run `/bin/bugreport <args>` as root: it writes its queue, its log and the
/// install id under `/var`, and reads the kernel log. Started by a click of
/// the person (the notification, "Settings → Privacy"), so it sends what
/// was asked even with diagnostics off.
pub fn spawn_bugreport(args: &str) -> Result<crate::sched::TaskId, String> {
    let line = alloc::format!("/bin/bugreport {args}");
    match crate::user::spawn(&line, crate::vfs::perm::Credentials::ROOT) {
        Ok(id) => {
            kprintln!("  panicdump   : started '{line}' as {id}");
            Ok(id)
        }
        Err(err) => {
            kprintln!("  panicdump   : cannot start '{line}': {err}");
            Err(alloc::format!("{err}"))
        }
    }
}

// ── In the panic handler ─────────────────────────────────────────────────────

/// The dump being built: no heap in the panic handler (it may be the heap
/// that panicked).
static mut DUMP: [u8; SIZE as usize] = [0; SIZE as usize];

/// What [`write`] tells the screen.
pub struct Facts<'a> {
    pub code: &'a str,
    pub id: u32,
    pub reason: &'a str,
}

/// A stable stop code from the message: the kind of failure in words, so
/// that the same failure has the same code on every machine.
#[must_use]
pub fn code_of(message: &str) -> &'static str {
    let m = message.as_bytes();
    let has = |needle: &str| m.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle.as_bytes()));
    if has("requested from the shell") {
        "MANUALLY_INITIATED"
    } else if has("double fault") {
        "DOUBLE_FAULT"
    } else if has("page fault") {
        "PAGE_FAULT_IN_KERNEL"
    } else if has("general protection") {
        "GENERAL_PROTECTION"
    } else if has("out of memory") || has("allocation") || has("alloc") {
        "OUT_OF_MEMORY"
    } else if has("deadlock") || has("lock") {
        "LOCK_PROBLEM"
    } else if has("overflow") {
        "ARITHMETIC_OVERFLOW"
    } else if has("index out of bounds") || has("out of range") {
        "INDEX_OUT_OF_BOUNDS"
    } else if has("unwrap") || has("expect") {
        "UNEXPECTED_NONE_OR_ERROR"
    } else if has("unreachable") {
        "UNREACHABLE_REACHED"
    } else {
        "KERNEL_ASSERTION"
    }
}

/// Seconds of the panic screen before the restart.
const COUNTDOWN_S: u64 = 20;

/// The end of every panic (29.11): the screen, the dump on the disk, the
/// countdown and the restart. A panic inside this (a disk driver that
/// panics) comes back here and goes straight to the countdown.
pub fn finish(info: &core::panic::PanicInfo<'_>) -> ! {
    let first = !ENTERED.load(Ordering::Acquire);
    let mut said = [0u8; 256];
    let mut sink = Slice { bytes: &mut said, used: 0 };
    let _ = write!(sink, "{}", info.message());
    let used = sink.used;
    let reason = core::str::from_utf8(&said[..used]).unwrap_or("").lines().next().unwrap_or("").trim();
    let code = code_of(reason);
    // The fingerprint: where it happened, the same on every machine.
    let mut place = [0u8; 160];
    let mut sink = Slice { bytes: &mut place, used: 0 };
    if let Some(location) = info.location() {
        let _ = write!(sink, "{}:{}", location.file(), location.line());
    }
    let place_len = sink.used;
    let id = fpk::crc32_update(0, &place[..place_len]);
    kprintln!("panic code: {code} {id:08X}");

    let screen = if first { crate::panicscreen::Screen::show(code, id, reason) } else { None };
    let facts = Facts { code, id, reason };
    let saved = write(info, &facts, &mut |percent| {
        if let Some(screen) = &screen {
            screen.progress(Some(percent));
        }
    });
    if let Some(screen) = &screen {
        screen.saved(saved);
    }
    // SAFETY: the panic handler stopped the other processors; the RSDP is the
    // loader's (zero - the fallback reset).
    unsafe {
        crate::arch::reboot_after(crate::acpi::rsdp(), COUNTDOWN_S, &mut |left| {
            if let Some(screen) = &screen {
                screen.countdown(left);
            }
        });
    }
    crate::arch::halt();
}

/// Write the dump of this panic. `progress` gets 0..=100. Returns `true` if
/// the dump is on the disk. Never waits for a lock; never runs twice.
pub fn write(info: &core::panic::PanicInfo<'_>, facts: &Facts<'_>, progress: &mut dyn FnMut(u32)) -> bool {
    if ENTERED.swap(true, Ordering::AcqRel) {
        return false;
    }
    let Some(guard) = TARGET.try_lock() else {
        kprintln!("panicdump: the dump target is busy; no dump on disk");
        return false;
    };
    let Some(target) = guard.as_ref() else {
        kprintln!("panicdump: no dump file on this machine (live system or no ESP)");
        return false;
    };
    // SAFETY: the other processors are stopped, and `ENTERED` lets only one
    // caller here.
    let dump = unsafe { &mut *core::ptr::addr_of_mut!(DUMP) };
    let sector = target.sector;
    let lba = target.lba;
    let skip = head_len(sector);
    let used = text(info, facts, &mut dump[skip..]);
    let crc = fpk::crc32_update(0, &dump[skip..skip + used]);
    dump[..skip].fill(0);
    let boot = crate::time::uptime_ms();
    ACTIVE.store(true, Ordering::Release);
    kprintln!("panicdump: writing {used} bytes to \\FREEOS\\PANIC.DMP");
    let result = target.device.try_use_now(|device| -> disk::Result<()> {
        // The text first, in pieces of 16 KiB (the screen shows the share).
        let total = (skip + used).next_multiple_of(sector).min(SIZE as usize);
        let mut done = skip;
        progress(0);
        while done < total {
            let piece = (total - done).min(16 * 1024);
            device.write(lba + (done / sector) as u64, &dump[done..done + piece])?;
            done += piece;
            progress(((done * 95) / total) as u32);
        }
        device.flush()?;
        // The header last: before it the file says "no dump".
        dump[..8].copy_from_slice(&MAGIC);
        dump[8..12].copy_from_slice(&VERSION.to_le_bytes());
        dump[12..16].copy_from_slice(&(used as u32).to_le_bytes());
        dump[16..20].copy_from_slice(&crc.to_le_bytes());
        dump[20..28].copy_from_slice(&boot.to_le_bytes());
        device.write(lba, &dump[..skip])?;
        device.flush()?;
        progress(100);
        Ok(())
    });
    match result {
        Some(Ok(())) => {
            kprintln!("panicdump: dump saved ({used} bytes); the next boot reports it");
            true
        }
        Some(Err(err)) => {
            kprintln!("panicdump: the disk refused the dump ({err:?})");
            false
        }
        None => {
            kprintln!("panicdump: the disk is busy; no dump on disk");
            false
        }
    }
}

/// The dump's text into `out`; returns its length.
fn text(info: &core::panic::PanicInfo<'_>, facts: &Facts<'_>, out: &mut [u8]) -> usize {
    let mut sink = Slice { bytes: out, used: 0 };
    let _ = writeln!(sink, "FossAi kernel panic dump");
    let _ = writeln!(sink, "reason: {}", facts.reason);
    if let Some(location) = info.location() {
        let _ = writeln!(sink, "location: {}:{}:{}", location.file(), location.line(), location.column());
    }
    let _ = writeln!(sink, "code: {} {:08X}", facts.code, facts.id);
    let _ = writeln!(sink, "version: FossAi {} {}", crate::version_text(), crate::arch::ARCH_NAME);
    let _ = writeln!(sink, "uptime: {} ms", crate::time::uptime_ms());
    let _ = writeln!(sink);
    let _ = writeln!(sink, "---- kernel log, newest at the end ----");
    let used = sink.used;
    let rest = &mut sink.bytes[used..];
    match crate::klog::tail_nowait(rest) {
        Some(n) => used + n,
        None => {
            let mut sink = Slice { bytes: rest, used: 0 };
            let _ = writeln!(sink, "(the log was locked by the code that panicked)");
            used + sink.used
        }
    }
}

/// Writing into a slice without the heap.
pub struct Slice<'a> {
    pub bytes: &'a mut [u8],
    pub used: usize,
}

impl core::fmt::Write for Slice<'_> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let room = self.bytes.len() - self.used;
        // Never cut a character in two: the reason is shown on the screen.
        let mut take = text.len().min(room);
        while !text.is_char_boundary(take) {
            take -= 1;
        }
        self.bytes[self.used..self.used + take].copy_from_slice(&text.as_bytes()[..take]);
        self.used += take;
        Ok(())
    }
}
