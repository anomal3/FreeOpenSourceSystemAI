//! «Управление дисками» (21.12, владелец: «утилита по работе с дисками,
//! чтобы сжать, расширить или разбить») — ядро логики для `diskmgmt` в
//! «Управлении компьютером» и для команды оболочки `diskpart`.
//!
//! # Что здесь, а что в крейтах
//!
//! Арифметика разметки и проверка действий — `disk::diskmap` (тесты на
//! хосте), перенос кусков btrfs — `btrfs::Writer::resize`, ext2 —
//! `ext2::resize`. Здесь — то, что знает только ядро: какие диски есть,
//! что из них смонтировано и кем, в каком порядке делать шаги.
//!
//! # Порядок шагов — ради обрыва питания
//!
//! * Расширение: сначала раздел (обе копии GPT), потом файловая система.
//!   Оборвись между ними — том меньше раздела, и он цел; повтор
//!   «расширить» досчитает.
//! * Сжатие: сначала файловая система (данные внутрь), потом раздел.
//!   Оборвись между ними — раздел больше тома, и том цел.
//!
//! # Что защищено
//!
//! Системный раздел EFI, слоты A/B, раздел состояния, служебные разделы
//! Windows и загрузочный носитель (том с каталогом `EFI` — флешка Live,
//! Ventoy): удалить, отформатировать, сжать, переименовать — нельзя.
//! Раздел состояния на btrfs расширяется на ходу, а сжимается при следующей
//! загрузке — до монтирования (23.12, `crate::relayout`); так же, по кнопке
//! «Освободить место, занятое системой», ужимаются старые большие слоты.
//!
//! Каждое изменение — строкой в журнал ядра и в `/var/log/diskmgmt.log`.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use disk::BlockDevice as _;
use disk::diskmap::{self, Map, Part, Role, Scheme, Segment};
use disk::guid::Guid;

use crate::block::Shared;
use crate::kprintln;
use crate::sync::{Mutex, SpinLock};
use crate::vfs::FileSystem;

const MIB: u64 = 1024 * 1024;

/// Диск в списке. Номер — место в списке; ушедший (флешку вынули)
/// оставляет пустое место, номера остальных не съезжают.
struct Entry {
    kind: &'static str,
    unit: usize,
    device: Shared,
    removable: bool,
}

static DISKS: Mutex<Vec<Option<Entry>>> = Mutex::new(Vec::new());

/// Тома, которые смонтировало «Управление дисками» (`/mnt/<метка>`).
struct OwnMount {
    device: Shared,
    first_lba: u64,
    point: &'static str,
    fs: Arc<dyn FileSystem>,
}

static MOUNTS: Mutex<Vec<OwnMount>> = Mutex::new(Vec::new());
/// Одна операция за раз.
static BUSY: Mutex<()> = Mutex::new(());
/// Точки монтирования — строки на всё время работы (таблица монтирования
/// хранит `&'static str`); одно имя — одна строка, сколько бы раз том ни
/// подключали.
static POINTS: SpinLock<Vec<&'static str>> = SpinLock::new(Vec::new());
/// Остановка посреди операции для проверки обрыва питания
/// (`diskpart pause after-part|after-fs`).
static PAUSE: SpinLock<Option<&'static str>> = SpinLock::new(None);

/// Запомнить диск (зовут `block::scan` и USB).
pub fn register(kind: &'static str, unit: usize, device: Shared, removable: bool) {
    let mut disks = DISKS.lock();
    if disks.iter().flatten().any(|entry| entry.device.same(&device)) {
        return;
    }
    disks.push(Some(Entry { kind, unit, device, removable }));
}

/// Диск ушёл (флешку вынули): место в списке пустеет, его тома — снимаются.
pub fn forget(device: &Shared) {
    {
        let mut disks = DISKS.lock();
        for slot in disks.iter_mut() {
            if slot.as_ref().is_some_and(|entry| entry.device.same(device)) {
                *slot = None;
            }
        }
    }
    let gone: Vec<&'static str> = MOUNTS.lock().iter().filter(|m| m.device.same(device)).map(|m| m.point).collect();
    for point in gone {
        crate::fs::unmount(point);
        MOUNTS.lock().retain(|m| m.point != point);
        kprintln!("  diskmgmt    : {point} unmounted, the disk is gone");
    }
}

fn disk(number: usize) -> Result<(&'static str, usize, Shared, bool), String> {
    let disks = DISKS.lock();
    match disks.get(number).and_then(Option::as_ref) {
        Some(entry) => Ok((entry.kind, entry.unit, entry.device.clone(), entry.removable)),
        None => Err(format!("диска {number} нет (diskpart list)")),
    }
}

fn disk_count() -> usize {
    DISKS.lock().len()
}

// --- файловые системы -----------------------------------------------------------

/// Что лежит на разделе.
#[derive(Clone)]
struct FsInfo {
    kind: &'static str,
    label: String,
    /// Размер тома, байт (0 — неизвестно).
    bytes: u64,
    /// Занято, байт (`None` — неизвестно).
    used: Option<u64>,
    /// Загрузочный: том FAT с каталогом `EFI` в корне.
    boot: bool,
}

impl FsInfo {
    const fn none() -> Self {
        Self { kind: "", label: String::new(), bytes: 0, used: None, boot: false }
    }
}

fn u16_at(buf: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([buf[at], buf[at + 1]])
}

fn u32_at(buf: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}

fn ascii(raw: &[u8]) -> String {
    // Метка ext2 дополнена нулями: за первым из них — ничего.
    raw.iter().take_while(|&&b| b != 0).map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' }).collect::<String>().trim_end().to_string()
}

/// Узнать формат тома по первым секторам. Только чтение.
fn probe(device: &Shared, first_lba: u64, sectors: u64) -> FsInfo {
    let mut dev = device.clone();
    let sector = dev.sector_size() as usize;
    if !(512..=4096).contains(&sector) || sectors < 8 {
        return FsInfo::none();
    }
    let mut boot = alloc::vec![0u8; sector];
    if dev.read(first_lba, &mut boot).is_err() {
        return FsInfo::none();
    }
    let signed = boot[510] == 0x55 && boot[511] == 0xAA;
    if signed && &boot[82..90] == b"FAT32   " {
        let total = u64::from(u32_at(&boot, 32)) * u64::from(u16_at(&boot, 11));
        let fat_boot = fat_has_efi(&mut dev, first_lba, &boot, true);
        let label = ascii(&boot[71..82]);
        return FsInfo { kind: "fat32", label: if label == "NO NAME" { String::new() } else { label }, bytes: total, used: None, boot: fat_boot };
    }
    if signed && &boot[3..11] == b"EXFAT   " {
        let shift = u32::from(boot[108]).min(12);
        let total = (u64::from(u32_at(&boot, 72)) | (u64::from(u32_at(&boot, 76)) << 32)) << shift;
        return FsInfo { kind: "exfat", label: String::new(), bytes: total, used: None, boot: false };
    }
    if &boot[3..11] == b"NTFS    " {
        let total = (u64::from(u32_at(&boot, 0x28)) | (u64::from(u32_at(&boot, 0x2C)) << 32)) * u64::from(u16_at(&boot, 11));
        return FsInfo { kind: "ntfs", label: String::new(), bytes: total, used: None, boot: false };
    }
    if signed && (&boot[54..59] == b"FAT16" || &boot[54..59] == b"FAT12") {
        let total16 = u64::from(u16_at(&boot, 19));
        let total = if total16 != 0 { total16 } else { u64::from(u32_at(&boot, 32)) } * u64::from(u16_at(&boot, 11));
        let fat_boot = fat_has_efi(&mut dev, first_lba, &boot, false);
        return FsInfo { kind: if &boot[54..59] == b"FAT16" { "fat16" } else { "fat12" }, label: ascii(&boot[43..54]), bytes: total, used: None, boot: fat_boot };
    }
    if btrfs::detect(&mut dev, first_lba) {
        if let Ok(fs) = btrfs::Btrfs::mount(&mut dev, first_lba) {
            let (total, used) = fs.usage();
            return FsInfo { kind: "btrfs", label: String::from(fs.label()), bytes: total, used: Some(used), boot: false };
        }
        return FsInfo { kind: "btrfs", ..FsInfo::none() };
    }
    // ext2: суперблок по смещению 1024.
    let mut sb = alloc::vec![0u8; 2048.max(sector)];
    let at = 1024 / sector as u64;
    if dev.read(first_lba + at, &mut sb[..sector.max(1024).div_ceil(sector) * sector]).is_ok() {
        let within = 1024 % sector;
        let sb = &sb[within..within + 1024];
        if u16_at(sb, 56) == 0xEF53 {
            let block = 1024u64 << u32_at(sb, 24).min(6);
            let blocks = u64::from(u32_at(sb, 4));
            let free = u64::from(u32_at(sb, 12));
            return FsInfo { kind: "ext2", label: ascii(&sb[120..136]).trim_end_matches('\0').to_string(), bytes: blocks * block, used: Some((blocks - free.min(blocks)) * block), boot: false };
        }
    }
    FsInfo::none()
}

/// Есть ли в корне тома FAT каталог `EFI` — загрузочный носитель.
fn fat_has_efi(dev: &mut Shared, first_lba: u64, boot: &[u8], fat32: bool) -> bool {
    let sector = u64::from(u16_at(boot, 11)).max(512);
    let reserved = u64::from(u16_at(boot, 14));
    let fats = u64::from(boot[16]);
    let spc = u64::from(boot[13]).max(1);
    let (root_lba, root_sectors) = if fat32 {
        let fat_size = u64::from(u32_at(boot, 36));
        let data = first_lba + reserved + fats * fat_size;
        let root = u64::from(u32_at(boot, 44)).max(2);
        (data + (root - 2) * spc, spc)
    } else {
        let fat_size = u64::from(u16_at(boot, 22));
        let entries = u64::from(u16_at(boot, 17));
        (first_lba + reserved + fats * fat_size, (entries * 32).div_ceil(sector))
    };
    let mut buf = alloc::vec![0u8; sector as usize];
    for at in 0..root_sectors.min(64) {
        if dev.read(root_lba + at, &mut buf).is_err() {
            return false;
        }
        for entry in buf.chunks_exact(32) {
            if entry[0] == 0 {
                return false;
            }
            if &entry[0..11] == b"EFI        " && entry[11] & 0x10 != 0 {
                return true;
            }
        }
    }
    false
}

// --- кто держит том ---------------------------------------------------------------

/// Кем занят раздел.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Free,
    /// Смонтирован «Управлением дисками».
    Own(&'static str),
    /// Смонтирован как флешка (`/usb…`).
    Usb(&'static str),
    /// Нужен системе — корень, состояние, `/data`, ESP.
    System(&'static str),
}

impl Use {
    fn point(self) -> &'static str {
        match self {
            Use::Free => "-",
            Use::Own(point) | Use::Usb(point) | Use::System(point) => point,
        }
    }
}

fn usage(device: &Shared, part: &Part) -> Use {
    match part.role {
        Role::Esp => return Use::System("ESP"),
        Role::SlotA | Role::SlotB => return Use::System("слот"),
        Role::State => return Use::System("/home"),
        Role::Windows => return Use::System("Windows"),
        Role::Data if crate::fs::volume_at("/data").is_some() => return Use::System("/data"),
        _ => {}
    }
    if let Some(mount) = MOUNTS.lock().iter().find(|m| m.device.same(device) && m.first_lba == part.first_lba) {
        return Use::Own(mount.point);
    }
    if let Some(point) = crate::usb::storage::point_of(device, part.first_lba) {
        return Use::Usb(point);
    }
    Use::Free
}

/// Точки монтирования служебных томов: их не показывают среди дисков (23.12,
/// `SYS_MOUNTS`, шестое поле `system`). Корень — слот системы (или образ живой
/// системы); остальное — тома FAT служебных разделов (EFI, загрузочный раздел
/// Ventoy и установщика Windows), подключённые с флешки.
///
/// Таблицы разделов читаются только когда список точек изменился.
#[must_use]
pub fn system_points(points: &[&'static str]) -> Vec<&'static str> {
    static KNOWN: Mutex<Option<(Vec<&'static str>, Vec<&'static str>)>> = Mutex::new(None);
    let mut known = KNOWN.lock();
    if let Some((_, system)) = known.as_ref().filter(|(at, _)| at == points) {
        return system.clone();
    }
    let mut system: Vec<&'static str> = points.iter().copied().filter(|point| point.is_empty()).collect();
    for number in 0..disk_count() {
        let Ok((_, _, device, _)) = disk(number) else { continue };
        if !points.iter().any(|point| crate::usb::storage::any_point_of(&device) == Some(*point)) && !MOUNTS.lock().iter().any(|m| m.device.same(&device)) {
            continue;
        }
        let Ok(map) = read_map(&device) else { continue };
        for part in map.parts.iter().filter(|part| part.role.is_system() && part.role != Role::State) {
            if let Some(point) = crate::usb::storage::point_of(&device, part.first_lba) {
                system.push(point);
            }
        }
    }
    *known = Some((points.to_vec(), system.clone()));
    system
}

// --- точки монтирования ------------------------------------------------------------

fn point_name(label: &str, disk: usize, index: u32) -> String {
    let clean: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let base = if clean.trim_matches('_').is_empty() { format!("disk{disk}p{}", index + 1) } else { clean };
    format!("/mnt/{base}")
}

fn intern(text: String) -> &'static str {
    let mut points = POINTS.lock();
    if let Some(found) = points.iter().find(|known| **known == text) {
        return found;
    }
    let leaked: &'static str = Box::leak(text.into_boxed_str());
    points.push(leaked);
    leaked
}

/// Открыть том на запись — в зависимости от формата.
fn open_fs(device: &Shared, first_lba: u64, sectors: u64) -> Result<Arc<dyn FileSystem>, String> {
    let info = probe(device, first_lba, sectors);
    let fs: Arc<dyn FileSystem> = match info.kind {
        "btrfs" => Arc::new(crate::fs::BtrfsFs::mount(Box::new(device.clone()), first_lba, true).map_err(|e| format!("btrfs: {e}"))?),
        "ext2" => Arc::new(crate::fs::Ext2Fs::mount(Box::new(device.clone()), first_lba, true).map_err(|e| format!("ext2: {e}"))?),
        "fat32" => {
            if device.sector_size() as usize != crate::vfs::BLOCK_SIZE {
                return Err(String::from("FAT32 на диске с сектором не 512 байт пока не подключается"));
            }
            let window = crate::usb::storage::window(device.clone(), first_lba, sectors);
            Arc::new(crate::fs::Fat32::mount_writable(window).map_err(|e| format!("FAT32: {e}"))?)
        }
        "exfat" => Arc::new(crate::fs::ExfatFs::mount(device.clone(), first_lba, sectors, false).map_err(|e| format!("exFAT: {e}"))?),
        // NTFS (22.12): том, который Windows не закрыла, — только на чтение.
        "ntfs" => {
            let ntfs = crate::fs::NtfsFs::mount(device.clone(), first_lba, sectors, false).map_err(|e| format!("NTFS: {e}"))?;
            if let Some(reason) = ntfs.read_only_reason() {
                crate::kprintln!("  diskmgr     : NTFS at LBA {first_lba} is read-only: {}", reason.explain());
            }
            Arc::new(ntfs)
        }
        "" => return Err(String::from("на разделе нет файловой системы")),
        other => return Err(format!("формат {other} система пока не подключает")),
    };
    Ok(fs)
}

fn mount_own(number: usize, device: &Shared, part: &Part) -> Result<&'static str, String> {
    let fs = open_fs(device, part.first_lba, part.sectors())?;
    // Метку знает не каждый смонтированный том (btrfs молчит) — тогда по
    // самому тому.
    let label = fs.label().filter(|label| !label.is_empty() && label != "<unlabelled>" && label != "-");
    let label = label.unwrap_or_else(|| probe(device, part.first_lba, part.sectors()).label);
    let mut name = point_name(&label, number, part.index);
    let mut suffix = 2;
    while crate::fs::volume_at(&name).is_some() {
        name = format!("{}-{suffix}", point_name(&label, number, part.index));
        suffix += 1;
    }
    let point = intern(name);
    crate::fs::mount_volume_at(point, Arc::clone(&fs));
    MOUNTS.lock().push(OwnMount { device: device.clone(), first_lba: part.first_lba, point, fs });
    kprintln!("  diskmgmt    : disk {number} part {} mounted at {point}", part.index + 1);
    Ok(point)
}

/// Снять том с системы, если он наш или флешка. Системный — отказ.
fn release(device: &Shared, part: &Part) -> Result<Option<&'static str>, String> {
    match usage(device, part) {
        Use::Free => Ok(None),
        Use::Own(point) => {
            crate::fs::flush_all();
            let mount = {
                let mut mounts = MOUNTS.lock();
                let at = mounts.iter().position(|m| m.point == point);
                at.map(|at| mounts.remove(at))
            };
            crate::fs::unmount(point);
            if let Some(mount) = mount {
                mount.fs.retire().map_err(|e| format!("том {point} не закрылся: {e}"))?;
            }
            kprintln!("  diskmgmt    : {point} unmounted");
            Ok(Some(point))
        }
        Use::Usb(point) => {
            crate::usb::storage::eject(point).map_err(String::from)?;
            Ok(Some(point))
        }
        Use::System(point) => Err(format!("том используется системой ({point})")),
    }
}

// --- журнал --------------------------------------------------------------------------

/// Последние строки журнала — `diskpart log` (файл живёт на разделе
/// состояния, а у системы без него — в `/tmp`).
static RECENT: SpinLock<Vec<String>> = SpinLock::new(Vec::new());

fn journal(line: &str) {
    kprintln!("  diskmgmt    : {line}");
    use crate::vfs::perm::{Access, Credentials};
    use crate::vfs::VfsError;
    let stamp = crate::time::now_unix().unwrap_or(0);
    {
        let mut recent = RECENT.lock();
        if recent.len() >= 64 {
            recent.remove(0);
        }
        recent.push(format!("{stamp} {line}"));
    }
    let _ = crate::fs::mkdir_as(Credentials::ROOT, "/var/log", 0o755);
    for file in [JOURNAL, "/tmp/diskmgmt.log"] {
        let node = match crate::fs::resolve_as(Credentials::ROOT, file, Access::WRITE) {
            Some(Ok(node)) => Ok(node),
            Some(Err(VfsError::NotFound)) => crate::fs::create_as(Credentials::ROOT, file, 0o644).unwrap_or(Err(VfsError::NotFound)),
            Some(Err(err)) => Err(err),
            None => Err(VfsError::NotFound),
        };
        if let Ok(node) = node {
            let end = node.metadata().size;
            if node.write_at(end, format!("{stamp} {line}\n").as_bytes()).is_ok() {
                return;
            }
        }
    }
}

const JOURNAL: &str = "/var/log/diskmgmt.log";

fn pause_at(point: &'static str) {
    let hit = PAUSE.lock().is_some_and(|wanted| wanted == point);
    if hit {
        kprintln!("diskpart: paused {point} (fault injection: power the machine off now)");
        loop {
            crate::sched::sleep_ms(1_000);
        }
    }
}

// --- разбор команды ------------------------------------------------------------------

/// Слова команды; `"…"` — одно слово с пробелами.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut any = false;
    for ch in line.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !current.is_empty() {
                    out.push(core::mem::take(&mut current));
                    any = false;
                }
            }
            c => current.push(c),
        }
    }
    if any || !current.is_empty() {
        out.push(current);
    }
    out
}

/// Меняет ли команда диск (такие с рабочего стола идут через окно UAC).
#[must_use]
pub fn is_change(line: &str) -> bool {
    let mut parts = line.split_whitespace();
    parts.next() == Some("diskpart")
        && matches!(
            parts.next(),
            Some("init" | "create" | "delete" | "format" | "resize" | "extend" | "shrink" | "label" | "mount" | "unmount" | "eject" | "pause" | "reclaim" | "auto" | "cancel")
        )
}

/// Только чтение: список, карта, подробности, пределы.
#[must_use]
pub fn is_read_only(line: &str) -> bool {
    let mut parts = line.split_whitespace();
    parts.next() == Some("diskpart") && matches!(parts.next(), None | Some("list" | "map" | "detail" | "part" | "limits" | "help" | "log"))
}

/// Что окно подтверждения скажет о команде: «было → станет».
#[must_use]
pub fn describe(line: &str) -> Option<String> {
    let w = words(line);
    if w.first().map(String::as_str) != Some("diskpart") {
        return None;
    }
    let n: Option<usize> = w.get(2).and_then(|t| t.parse().ok());
    let p: Option<u32> = w.get(3).and_then(|t| t.parse().ok());
    let part_text = |n: usize, p: u32| -> String {
        let Ok((_, _, device, _)) = disk(n) else { return format!("раздел {p} диска {n}") };
        let mut dev = device.clone();
        let Ok(map) = Map::read(&mut dev) else { return format!("раздел {p} диска {n}") };
        let Some(part) = map.part(p.saturating_sub(1)) else { return format!("раздел {p} диска {n}") };
        let info = probe(&device, part.first_lba, part.sectors());
        let size = part.sectors() * u64::from(map.sector);
        format!("том «{}» ({}, {}) — диск {n}, раздел {p}", if info.label.is_empty() { "без метки" } else { &info.label }, if info.kind.is_empty() { "без ФС" } else { info.kind }, size_text(size))
    };
    let text = match w.get(1).map(String::as_str)? {
        "init" => format!("Новая таблица разделов {} на диске {}: всё, что было на диске, станет недоступно", w.get(3).map_or("GPT", |s| if s == "mbr" { "MBR" } else { "GPT" }), n?),
        "create" => {
            let label = w.get(5).filter(|t| !t.starts_with("at=") && !t.is_empty()).map(|t| format!("«{t}» ")).unwrap_or_default();
            let size = w.get(3).map(|s| if s == "max" { String::from("на всё свободное место") } else { format!("{s} МиБ") }).unwrap_or_default();
            format!("Создать том {label}{} {size} на диске {}: нераспределённое место → новый раздел", w.get(4).map(String::as_str).unwrap_or("?"), n?)
        }
        "delete" => format!("Удалить {}: раздел → нераспределённое место, данные будут потеряны", part_text(n?, p?)),
        "format" => format!("Форматировать {} в {}: все файлы на томе будут потеряны", part_text(n?, p?), w.get(4).map(String::as_str).unwrap_or("?")),
        "resize" | "extend" | "shrink" => {
            let later = if w.get(5).map(String::as_str) == Some("now") { "; компьютер перезагрузится" } else { "" };
            format!("Изменить размер: {} → {} МиБ{later}", part_text(n?, p?), w.get(4).map(String::as_str).unwrap_or("?"))
        }
        "reclaim" => {
            let text = disk(n?).ok().and_then(|(_, _, device, _)| reclaim_plan(&device).ok()).map(|plan| {
                format!("слоты по {} → по {}, вам {} → {}", size_text(plan.slot_was), size_text(plan.slot_now), size_text(plan.state_was), size_text(plan.state_was + plan.freed))
            });
            format!("Освободить место, занятое системой: {}{}", text.unwrap_or_default(), if w.get(3).map(String::as_str) == Some("now") { "; перезагрузка" } else { "" })
        }
        "cancel" => String::from("Управление дисками: отменить работу, ждущую перезагрузки"),
        "label" => format!("Изменить метку: {} → «{}»", part_text(n?, p?), w.get(4).map(String::as_str).unwrap_or("")),
        "mount" => format!("Подключить {}", part_text(n?, p?)),
        "unmount" => format!("Отключить {}", part_text(n?, p?)),
        "eject" => format!("Извлечь диск {}", n?),
        _ => format!("Управление дисками: {}", w[1..].join(" ")),
    };
    Some(text)
}

fn size_text(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        let tenths = bytes * 10 / (1024 * 1024 * 1024);
        format!("{},{} ГБ", tenths / 10, tenths % 10)
    } else {
        format!("{} МБ", bytes / MIB)
    }
}

/// `diskpart …` — команда оболочки и программ.
pub fn command(argument: &str) -> Vec<String> {
    let w = words(argument);
    let sub = w.first().map(String::as_str).unwrap_or("");
    let arg = |i: usize| w.get(i).map(String::as_str).unwrap_or("");
    let num = |i: usize| arg(i).parse::<usize>().map_err(|_| format!("ожидался номер, а не «{}»", arg(i)));
    let result: Result<Vec<String>, String> = match sub {
        "" | "help" => Ok(help()),
        "list" => Ok(list()),
        "map" => Ok(map_lines()),
        "log" => Ok(RECENT.lock().iter().map(|line| format!("  {line}")).collect()),
        "detail" => num(1).and_then(detail),
        "part" if arg(1) == "list" => num(2).and_then(detail),
        "limits" => num(1).and_then(|n| num(2).and_then(|p| limits(n, p as u32))),
        "pause" => {
            let point: Option<&'static str> = match arg(1) {
                "after-part" => Some("after-part"),
                "after-fs" => Some("after-fs"),
                "off" | "" => None,
                other => return alloc::vec![format!("diskpart: unknown pause point '{other}' (after-part, after-fs, off)")],
            };
            *PAUSE.lock() = point;
            Ok(alloc::vec![format!("diskpart: pause {}", point.unwrap_or("off"))])
        }
        "init" | "create" | "delete" | "format" | "resize" | "extend" | "shrink" | "label" | "mount" | "unmount" | "eject" | "reclaim" | "auto" | "cancel" => {
            let _one = BUSY.lock();
            let done = match sub {
                "init" => num(1).and_then(|n| init(n, arg(2))),
                "create" => num(1).and_then(|n| {
                    let at = w.iter().find_map(|t| t.strip_prefix("at=")).and_then(|t| t.parse::<u64>().ok());
                    let label = if arg(4).starts_with("at=") { "" } else { arg(4) };
                    create(n, arg(2), arg(3), label, at)
                }),
                "delete" => num(1).and_then(|n| num(2).and_then(|p| delete(n, p as u32))),
                "format" => num(1).and_then(|n| num(2).and_then(|p| format_part(n, p as u32, arg(3), arg(4)))),
                "resize" | "extend" | "shrink" => num(1).and_then(|n| num(2).and_then(|p| resize(n, p as u32, arg(3), arg(4) == "now"))),
                "reclaim" => num(1).and_then(|n| reclaim(n, arg(2) == "now")),
                // То, что система делает сама после обновления; число - от
                // скольких МиБ (стенд: на его диске больших слотов нет).
                "auto" => auto_reclaim(arg(1).parse::<u64>().map_or(AUTO_GAIN, |least| least * MIB)).map(|said| alloc::vec![format!("diskpart: auto: {said}")]),
                "cancel" => crate::relayout::cancel().map(|()| alloc::vec![String::from("diskpart: the job is cancelled")]),
                "label" => num(1).and_then(|n| num(2).and_then(|p| relabel(n, p as u32, arg(3)))),
                "mount" => num(1).and_then(|n| num(2).and_then(|p| mount_cmd(n, p as u32))),
                "unmount" => num(1).and_then(|n| num(2).and_then(|p| unmount_cmd(n, p as u32))),
                _ => num(1).and_then(eject),
            };
            match &done {
                Ok(lines) => journal(&format!("{} -> {}", argument.trim(), lines.last().map_or("ok", String::as_str))),
                Err(why) => journal(&format!("{} -> refused: {why}", argument.trim())),
            }
            done
        }
        other => Err(format!("неизвестная команда «{other}» (diskpart help)")),
    };
    match result {
        Ok(lines) => lines,
        Err(why) => alloc::vec![format!("diskpart: refused: {why}")],
    }
}

fn help() -> Vec<String> {
    [
        "diskpart list                         диски",
        "diskpart detail N | part list N       разделы и свободное место диска N",
        "diskpart init N gpt|mbr               новая таблица разделов на пустом диске",
        "diskpart create N SIZE|max FS [LABEL] [at=LBA]   новый том (FS: btrfs ext2 fat32 exfat; SIZE в МиБ)",
        "diskpart delete N P                   удалить раздел P",
        "diskpart format N P FS [LABEL]        форматировать",
        "diskpart resize N P SIZE              расширить или сжать до SIZE МиБ",
        "diskpart label N P LABEL              изменить метку",
        "diskpart mount|unmount N P            подключить / отключить том (/mnt/<метка>)",
        "diskpart reclaim N [now]             освободить место, занятое системой (при перезагрузке; now — сразу)",
        "diskpart auto [MIN]                  освободить место самой, как после обновления (от MIN МиБ)",
        "diskpart cancel                      отменить работу, ждущую перезагрузки",
        "diskpart eject N                      извлечь съёмный диск",
        "diskpart limits N P                   до скольких МиБ можно сжать и расширить",
        "diskpart log                          последние изменения (файл /var/log/diskmgmt.log)",
    ]
    .iter()
    .map(|line| format!("  {line}"))
    .collect()
}

// --- просмотр --------------------------------------------------------------------------

/// Защищён ли диск целиком (загрузочный носитель) и почему.
fn disk_guard(device: &Shared, map: &Map) -> Option<String> {
    for part in &map.parts {
        if part.role.is_system() {
            return Some(String::from("системный диск FossAi"));
        }
        if probe(device, part.first_lba, part.sectors()).boot {
            return Some(String::from("загрузочный носитель (на нём каталог EFI)"));
        }
    }
    if map.scheme == Scheme::None && probe(device, 0, map.sectors).boot {
        return Some(String::from("загрузочный носитель (на нём каталог EFI)"));
    }
    None
}

fn read_map(device: &Shared) -> Result<Map, String> {
    let mut dev = device.clone();
    Map::read(&mut dev).map_err(|e| format!("диск не читается: {e}"))
}

fn list() -> Vec<String> {
    let mut out = alloc::vec![String::from("  disk  bus          size      table  parts  note")];
    for number in 0..disk_count() {
        let Ok((kind, unit, device, removable)) = disk(number) else { continue };
        let map = read_map(&device);
        let (scheme, parts, note) = match &map {
            Ok(map) => (
                map.scheme.name(),
                map.parts.len(),
                disk_guard(&device, map).unwrap_or_else(|| if removable { String::from("съёмный") } else { String::new() }),
            ),
            Err(why) => ("?", 0, why.clone()),
        };
        let bytes = device.sector_count() * u64::from(device.sector_size());
        out.push(format!("  disk {number}  {kind} #{unit}  {} MiB  {scheme}  {parts}  {note}", bytes / MIB));
    }
    out
}

fn detail(number: usize) -> Result<Vec<String>, String> {
    let (kind, unit, device, _) = disk(number)?;
    let map = read_map(&device)?;
    let sector = u64::from(map.sector);
    let mut out = alloc::vec![format!(
        "  disk {number}: {kind} #{unit}, {} MiB, table {}{}",
        map.sectors * sector / MIB,
        map.scheme.name(),
        disk_guard(&device, &map).map(|why| format!(", защищён: {why}")).unwrap_or_default()
    )];
    for segment in map.segments() {
        match segment {
            Segment::Free { first_lba, last_lba } => {
                out.push(format!("    free      {} MiB at LBA {first_lba}", (last_lba - first_lba + 1) * sector / MIB));
            }
            Segment::Part(at) => {
                let part = &map.parts[at];
                let info = probe(&device, part.first_lba, part.sectors());
                let used = usage(&device, part);
                let space = match used {
                    Use::Own(point) | Use::Usb(point) | Use::System(point) => crate::fs::volume_at(point).and_then(|fs| fs.space()),
                    Use::Free => None,
                };
                let free = space.map(|(_, free)| format!(", {} MiB free", free / MIB)).unwrap_or_default();
                let fs_size = if info.bytes > 0 && info.bytes + MIB < part.sectors() * sector {
                    format!(", fs {} MiB", info.bytes / MIB)
                } else {
                    String::new()
                };
                out.push(format!(
                    "    part {}    {} MiB at LBA {}, {} '{}', {}, {}{fs_size}{free}",
                    part.index + 1,
                    part.sectors() * sector / MIB,
                    part.first_lba,
                    if info.kind.is_empty() { "raw" } else { info.kind },
                    info.label,
                    part.role.key(),
                    used.point(),
                ));
            }
        }
    }
    Ok(out)
}

/// Карта для «Управления дисками» — строками с табуляцией:
///
/// ```text
/// disk  N kind unit bytes scheme removable guard
/// part  N P first sectors sector role fs label fs_bytes used_bytes mount free_after own
/// free  N first sectors
/// can   N P|- action причина-или-пусто
/// reclaim N slot_was slot_now state_was state_now freed      (23.12, байты)
/// job   N reclaim|shrink                      ждёт перезагрузки
/// ```
fn map_lines() -> Vec<String> {
    let mut out = Vec::new();
    for number in 0..disk_count() {
        let Ok((kind, unit, device, removable)) = disk(number) else { continue };
        let bytes = device.sector_count() * u64::from(device.sector_size());
        let map = match read_map(&device) {
            Ok(map) => map,
            Err(why) => {
                out.push(format!("disk\t{number}\t{kind}\t{unit}\t{bytes}\t?\t{}\t{why}", u8::from(removable)));
                continue;
            }
        };
        let guard = disk_guard(&device, &map);
        out.push(format!("disk\t{number}\t{kind}\t{unit}\t{bytes}\t{}\t{}\t{}", map.scheme.name(), u8::from(removable), guard.clone().unwrap_or_default()));
        let sector = u64::from(map.sector);
        let can = |out: &mut Vec<String>, p: &str, action: &str, why: &str| out.push(format!("can\t{number}\t{p}\t{action}\t{why}"));
        let init_why = if guard.is_some() {
            guard.clone().unwrap_or_default()
        } else if !map.parts.is_empty() {
            String::from("на диске есть разделы: сначала удалите их")
        } else {
            String::new()
        };
        can(&mut out, "-", "init", &init_why);
        can(&mut out, "-", "eject", if removable { "" } else { "диск не съёмный" });
        // Системный диск: сколько места держат слоты и ждёт ли что перезагрузки.
        if map.parts.iter().any(|part| matches!(part.role, Role::SlotA | Role::SlotB)) {
            let why = match reclaim_ready(&device) {
                Ok(plan) => {
                    out.push(format!("reclaim\t{number}\t{}\t{}\t{}\t{}\t{}", plan.slot_was, plan.slot_now, plan.state_was, plan.state_now, plan.freed));
                    String::new()
                }
                Err(why) => why,
            };
            can(&mut out, "-", "reclaim", &why);
            if let Some(job) = crate::relayout::pending().filter(|_| is_boot_disk(&device)) {
                out.push(format!("job\t{number}\t{}", if job == crate::relayout::Job::Reclaim { "reclaim" } else { "shrink" }));
                can(&mut out, "-", "cancel", "");
            }
        }
        for segment in map.segments() {
            match segment {
                Segment::Free { first_lba, last_lba } => {
                    out.push(format!("free\t{number}\t{first_lba}\t{}", last_lba - first_lba + 1));
                    let why = if map.scheme == Scheme::Mbr && map.parts.len() >= 4 { "в таблице MBR не больше четырёх разделов" } else { "" };
                    can(&mut out, &format!("@{first_lba}"), "create", why);
                }
                Segment::Part(at) => {
                    let part = &map.parts[at];
                    let info = probe(&device, part.first_lba, part.sectors());
                    let used = usage(&device, part);
                    let room = map.room_after(part.index) * sector;
                    out.push(format!(
                        "part\t{number}\t{}\t{}\t{}\t{sector}\t{}\t{}\t{}\t{}\t{}\t{}\t{room}\t{}",
                        part.index + 1,
                        part.first_lba,
                        part.sectors(),
                        part.role.key(),
                        if info.kind.is_empty() { "raw" } else { info.kind },
                        info.label,
                        info.bytes,
                        info.used.map_or(String::from("-"), |u| u.to_string()),
                        used.point(),
                        u8::from(part.is_own()),
                    ));
                    let p = (part.index + 1).to_string();
                    for (action, why) in actions(&device, &map, part, &info, used, guard.as_deref()) {
                        can(&mut out, &p, action, &why);
                    }
                }
            }
        }
    }
    out
}

/// Какие действия у раздела доступны и почему нет (пустая строка — можно).
fn actions(device: &Shared, map: &Map, part: &Part, info: &FsInfo, used: Use, guard: Option<&str>) -> Vec<(&'static str, String)> {
    let system = part.role.is_system() || part.role == Role::Data;
    let protected = if part.role.is_system() {
        Some(String::from(part.role.why_protected()))
    } else if info.boot {
        Some(String::from("загрузочный носитель (на нём каталог EFI)"))
    } else if let Use::System(point) = used {
        Some(format!("том используется системой ({point})"))
    } else {
        None
    };
    let _ = guard;
    let deny = |base: &Option<String>| base.clone().unwrap_or_default();
    let room = map.room_after(part.index);
    let extend = if room < diskmap::align(map.sector) {
        // Раздел человека на старой разметке: место есть, но у системы.
        if part.role == Role::State && reclaim_plan(device).is_ok_and(|plan| plan.state_grows()) {
            String::from("сразу за разделом нет свободного места. Его держит система — «Освободить место, занятое системой»")
        } else {
            String::from("сразу за разделом нет нераспределённого места")
        }
    } else {
        match info.kind {
            "btrfs" if part.role == Role::State || part.role == Role::Data || !system => String::new(),
            "ext2" if protected.is_none() => String::new(),
            "ext2" => String::from("ext2 расширяется только отключённым, а этот том нужен системе"),
            "fat32" | "exfat" => String::from("размер таблицы FAT задан при форматировании: расширить FAT32/exFAT нельзя (как и в Windows)"),
            "ntfs" => String::from("NTFS расширяют в Windows («Управление дисками»)"),
            "" => String::from("на разделе нет файловой системы"),
            other => format!("{other}: расширение не поддерживается"),
        }
    };
    let extend = if part.role.is_system() && part.role != Role::State { String::from(part.role.why_protected()) } else { extend };
    let shrink = match (&protected, info.kind) {
        // Раздел с файлами человека сжимается при перезагрузке (23.12).
        (Some(_), "btrfs") if part.role == Role::State => state_shrink_why(device),
        (Some(_), "ext2") if part.role == Role::State => String::from("раздел с вашими файлами в формате ext2 не сжимается: так умеет только btrfs новых установок"),
        (Some(why), _) => why.clone(),
        (None, "btrfs" | "ext2") => String::new(),
        (None, "fat32" | "exfat") => String::from("FAT32 и exFAT не сжимаются (как и в Windows): сохраните файлы и создайте том заново"),
        (None, "ntfs") => String::from("NTFS сжимают в Windows («Управление дисками»)"),
        (None, "") => String::from("на разделе нет файловой системы"),
        (None, other) => format!("{other}: сжатие не поддерживается"),
    };
    let mount = match used {
        Use::Free if protected.is_none() && matches!(info.kind, "btrfs" | "ext2" | "fat32" | "exfat" | "ntfs") => String::new(),
        Use::Free => String::from("этот том система не подключает"),
        _ => String::from("том уже подключён"),
    };
    let unmount = match used {
        Use::Own(_) | Use::Usb(_) => String::new(),
        Use::System(point) => format!("том используется системой ({point})"),
        Use::Free => String::from("том не подключён"),
    };
    alloc::vec![
        ("delete", deny(&protected)),
        ("format", deny(&protected)),
        ("extend", extend),
        ("shrink", shrink),
        ("label", if protected.is_some() { deny(&protected) } else if info.kind.is_empty() { String::from("на разделе нет файловой системы") } else { String::new() }),
        ("mount", mount),
        ("unmount", unmount),
    ]
}

fn limits(number: usize, p: u32) -> Result<Vec<String>, String> {
    let (_, _, device, _) = disk(number)?;
    let map = read_map(&device)?;
    let part = map.part(p.saturating_sub(1)).ok_or_else(|| format!("раздела {p} нет"))?.clone();
    if part.role == Role::State && is_boot_disk(&device) {
        return state_limits(number, p, &device, &map, &part);
    }
    let sector = u64::from(map.sector);
    let info = probe(&device, part.first_lba, part.sectors());
    let max = (part.sectors() + map.room_after(part.index)) * sector;
    let mut dev = device.clone();
    let min = match info.kind {
        "btrfs" => btrfs::Writer::open(&mut dev, part.first_lba).and_then(|w| w.min_bytes()).map_err(|e| format!("btrfs: {e}"))?,
        "ext2" => ext2::resize_limits(&mut dev, part.first_lba).map(|(min, _)| min).map_err(|e| format!("ext2: {e}"))?,
        _ => part.sectors() * sector,
    };
    let max = match info.kind {
        "ext2" => ext2::resize_limits(&mut dev, part.first_lba).map(|(_, m)| m.min(max)).unwrap_or(max),
        "fat32" | "exfat" => part.sectors() * sector,
        _ => max,
    };
    Ok(alloc::vec![format!("limits\t{number}\t{p}\t{}\t{}\t{}", min.div_ceil(MIB), part.sectors() * sector / MIB, max / MIB)])
}

/// Сколько свободного места остаётся разделу с файлами человека при сжатии:
/// система пишет туда журналы, настройки и обновления.
const STATE_HEADROOM: u64 = 2 * 1024 * MIB;

/// Пределы смонтированного раздела состояния: том спрашивается у системы, а не
/// читается мимо неё — под ним в это время пишут.
fn state_limits(number: usize, p: u32, device: &Shared, map: &Map, part: &Part) -> Result<Vec<String>, String> {
    let sector = u64::from(map.sector);
    let now = part.sectors() * sector;
    let max = now + map.room_after(part.index) * sector;
    let (total, free) = crate::fs::volume_at("/home").and_then(|fs| fs.space()).ok_or("том не говорит о занятом месте")?;
    let mut min = (total.saturating_sub(free) + STATE_HEADROOM).min(now);
    if let Ok((floor, _)) = relayout::state_limits(&mut device.clone()) {
        min = min.max(floor.min(now));
    }
    Ok(alloc::vec![format!("limits\t{number}\t{p}\t{}\t{}\t{}", min.div_ceil(MIB), now / MIB, max / MIB)])
}

// --- работа до монтирования (23.12) ----------------------------------------------------------

/// Диск, с которого загружена установленная система.
fn is_boot_disk(device: &Shared) -> bool {
    crate::slot::booted().is_some() && crate::slot::esp().is_some_and(|(esp, _)| esp.same(device))
}

/// Последний посчитанный план: пересчёт читает оба слота, а карту окно просит
/// по таймеру. Ключ — раскладка разделов.
static PLAN: Mutex<Option<(Vec<(u64, u64)>, Result<relayout::Plan, relayout::Error>)>> = Mutex::new(None);

fn reclaim_plan(device: &Shared) -> Result<relayout::Plan, String> {
    if !is_boot_disk(device) {
        return Err(String::from("доступно в системе, установленной на этот диск"));
    }
    let booted = crate::slot::booted().ok_or("доступно только в установленной системе")?;
    let key: Vec<(u64, u64)> = read_map(device)?.parts.iter().map(|part| (part.first_lba, part.last_lba)).collect();
    let mut cached = PLAN.lock();
    if cached.as_ref().is_none_or(|(known, _)| *known != key) {
        *cached = Some((key, relayout::plan(&mut device.clone(), booted)));
    }
    match cached.as_ref() {
        Some((_, Ok(plan))) => Ok(*plan),
        Some((_, Err(err))) => Err(format!("{err}")),
        None => Err(String::from("план не посчитан")),
    }
}

/// План и готовность системы к работе (не ждёт ли обновление, подтверждён ли
/// слот, нет ли уже просьбы).
fn reclaim_ready(device: &Shared) -> Result<relayout::Plan, String> {
    let plan = reclaim_plan(device)?;
    no_job()?;
    crate::relayout::ready()?;
    // Точно ответит репетиция при загрузке; здесь — чтобы не перезагружать зря.
    if plan.state_grows() && crate::fs::volume_at("/home").and_then(|fs| fs.space()).is_some_and(|(_, free)| free < 100 * MIB) {
        return Err(String::from(relayout::Refusal::StateFull.russian()));
    }
    Ok(plan)
}

fn no_job() -> Result<(), String> {
    if crate::relayout::pending().is_some() {
        return Err(String::from("работа с диском уже ждёт перезагрузки"));
    }
    Ok(())
}

fn state_shrink_why(device: &Shared) -> String {
    if !is_boot_disk(device) {
        return String::from("доступно в системе, установленной на этот диск");
    }
    no_job().and_then(|()| crate::relayout::ready().map(|_| ())).err().unwrap_or_default()
}

fn scheduled(what: &str, now: bool) -> Vec<String> {
    if now {
        crate::power::request_graceful(true);
        alloc::vec![format!("diskpart: {what}: restarting now to do it")]
    } else {
        alloc::vec![format!("diskpart: {what}: scheduled, restart to do it")]
    }
}

fn reclaim(number: usize, now: bool) -> Result<Vec<String>, String> {
    let (device, _) = changeable(number)?;
    let plan = reclaim_ready(&device)?;
    crate::relayout::request(crate::relayout::Job::Reclaim)?;
    Ok(scheduled(&format!("disk {number} reclaim {} MiB from the system slots", plan.freed / MIB), now))
}

// --- само, вслед за обновлением (Роман, 23.12) ---------------------------------------------

/// Меньше этого раздел с файлами сам не растёт: ради нескольких гигабайт
/// двигать разделы без просьбы человека незачем (кнопка остаётся).
const AUTO_GAIN: u64 = 10 * 1024 * MIB;
/// Когда смотреть снова (мс работы); `u64::MAX` - в эту загрузку незачем.
static AUTO_AT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);
/// Для какой версии системы это уже предлагалось: отменил человек или не
/// вышло - до следующего обновления не повторяется. Файл в `/etc`.
const AUTO_DONE: &str = "diskauto.cfg";

/// Начать следить: обычная загрузка установленной системы, стол открыт.
/// Первые минуты новая версия ещё доказывает, что работает.
pub fn auto_begin() {
    AUTO_AT.store(crate::time::uptime_ms() + 3 * 60_000, core::sync::atomic::Ordering::Relaxed);
}

/// Слоты прежней разметки (по трети диска) после обновления ужимаются сами:
/// работа назначается на следующую перезагрузку, человеку - уведомление, где
/// её отменить. До срока это одно сравнение.
pub fn auto_tick() {
    use core::sync::atomic::Ordering;
    let now = crate::time::uptime_ms();
    if now < AUTO_AT.load(Ordering::Relaxed) {
        return;
    }
    // Слот ещё не подтверждён или ждёт обновление - посмотреть позже.
    AUTO_AT.store(if crate::relayout::ready().is_err() { now + 10 * 60_000 } else { u64::MAX }, Ordering::Relaxed);
    if crate::relayout::ready().is_ok() {
        match auto_reclaim(AUTO_GAIN) {
            Ok(said) | Err(said) => kprintln!("  diskmgr     : old system slots: {said}"),
        }
    }
}

fn auto_reclaim(least: u64) -> Result<String, String> {
    let system = crate::fs::read("/os-release", 4096)
        .and_then(Result::ok)
        .and_then(|(bytes, _)| String::from_utf8_lossy(&bytes).lines().find_map(|line| line.trim().strip_prefix("version=").map(String::from)))
        .ok_or("версия системы не читается")?;
    let asked = format!("asked={system}\n");
    if crate::config::text(AUTO_DONE, 256) == asked {
        return Ok(format!("already asked by {system}"));
    }
    let (device, _) = crate::slot::esp().ok_or("системный раздел EFI не найден")?;
    if device.is_read_only() {
        return Err(String::from("диск защищён от записи"));
    }
    let plan = reclaim_ready(&device)?;
    if !plan.state_grows() || plan.freed < least {
        return Ok(format!("{} MiB to give back, left as they are", plan.freed / MIB));
    }
    // Сперва отметка: лучше не сделать, чем повторять каждую загрузку.
    crate::config::write(AUTO_DONE, &asked).map_err(|err| format!("отметка не записалась: {err}"))?;
    crate::relayout::request(crate::relayout::Job::Reclaim)?;
    let gib = plan.freed / (1024 * MIB);
    crate::relayout::say(
        format!("Вашим файлам вернётся {gib} ГБ"),
        String::from("Система занимала лишнее место на диске. Оно освободится при следующей перезагрузке, это займёт несколько минут; ноутбук оставьте на зарядке. Файлы останутся на месте. Отменить можно в «Управлении дисками»."),
    );
    Ok(format!("{} MiB will go to the files at the next boot", plan.freed / MIB))
}

// --- изменения ---------------------------------------------------------------------------

fn changeable(number: usize) -> Result<(Shared, Map), String> {
    let (_, _, device, _) = disk(number)?;
    if device.is_read_only() {
        return Err(String::from("диск защищён от записи"));
    }
    let map = read_map(&device)?;
    Ok((device, map))
}

fn guid() -> Guid {
    let mut raw = [0u8; 16];
    crate::random::fill(&mut raw);
    Guid::from_entropy(raw)
}

fn init(number: usize, scheme: &str) -> Result<Vec<String>, String> {
    let (device, map) = changeable(number)?;
    if let Some(why) = disk_guard(&device, &map) {
        return Err(why);
    }
    if !map.parts.is_empty() {
        return Err(String::from("на диске есть разделы: сначала удалите их"));
    }
    let scheme = match scheme {
        "gpt" | "" => Scheme::Gpt,
        "mbr" => Scheme::Mbr,
        other => return Err(format!("таблица «{other}»: gpt или mbr")),
    };
    let mut id = [0u8; 4];
    crate::random::fill(&mut id);
    let mut dev = device.clone();
    diskmap::initialize(&mut dev, scheme, guid(), u32::from_le_bytes(id)).map_err(|e| format!("запись таблицы: {e}"))?;
    Ok(alloc::vec![format!("diskpart: disk {number}: new {} table", scheme.name())])
}

/// Затереть подписи прежней ФС в начале раздела и у копии суперблока btrfs.
fn wipe(device: &Shared, first: u64, sectors: u64) -> Result<(), String> {
    let mut dev = device.clone();
    let per_mib = MIB / u64::from(dev.sector_size());
    disk::zero_sectors(&mut dev, first, per_mib.min(sectors)).map_err(|e| format!("затирание: {e}"))?;
    let copy = 64 * per_mib;
    if copy + 8 < sectors {
        disk::zero_sectors(&mut dev, first + copy, 8).map_err(|e| format!("затирание: {e}"))?;
    }
    dev.flush().map_err(|e| format!("затирание: {e}"))
}

fn check_label(fs: &str, label: &str) -> Result<(), String> {
    let limit = match fs {
        "fat32" | "exfat" => 11,
        "ext2" => 16,
        _ => 64,
    };
    if label.chars().count() > limit {
        return Err(format!("метка {fs} — не длиннее {limit} знаков"));
    }
    if fs == "fat32" && !label.is_ascii() {
        return Err(String::from("метка FAT32 — только латиница и цифры"));
    }
    Ok(())
}

fn make_fs(device: &Shared, first: u64, sectors: u64, fs: &str, label: &str) -> Result<(), String> {
    check_label(fs, label)?;
    wipe(device, first, sectors)?;
    let mut dev = device.clone();
    let now = crate::time::now_unix().unwrap_or(0);
    let mut id = [0u8; 16];
    crate::random::fill(&mut id);
    match fs {
        "btrfs" => {
            btrfs::format(&mut dev, first, sectors, &btrfs::FormatOptions { label, uuid: id, time: now }).map_err(|e| format!("btrfs: {e}"))?;
        }
        "ext2" => {
            ext2::format(&mut dev, first, sectors, &ext2::FormatOptions { label, uuid: id, time: now as u32 }).map_err(|e| format!("ext2: {e}"))?;
        }
        "fat32" => {
            let range = disk::gpt::Range { first_lba: first, last_lba: first + sectors - 1 };
            let stamp = disk::fat32::Timestamp::new(2026, 12, 21, 0, 0, 0);
            let mut volume = disk::fat32::format(&mut dev, range, &disk::fat32::FormatOptions { label, volume_id: u32_at(&id, 0), timestamp: stamp })
                .map_err(|e| format!("FAT32: {e}"))?;
            volume.finish(&mut dev).map_err(|e| format!("FAT32: {e}"))?;
        }
        "exfat" => {
            disk::exfat::format(&mut dev, first, sectors, label, u32_at(&id, 0)).map_err(|e| format!("exFAT: {e}"))?;
        }
        other => return Err(format!("формат «{other}»: btrfs, ext2, fat32 или exfat")),
    }
    dev.flush().map_err(|e| format!("сброс: {e}"))?;
    Ok(())
}

fn own_name(label: &str) -> String {
    format!("{}{label}", diskmap::OWN_NAME_PREFIX)
}

fn create(number: usize, size: &str, fs: &str, label: &str, at: Option<u64>) -> Result<Vec<String>, String> {
    let (device, mut map) = changeable(number)?;
    if let Some(why) = disk_guard(&device, &map) {
        // На системном диске создать том в свободном месте можно —
        // защищены разделы, а не пустота.
        if !why.starts_with("системный") {
            return Err(why);
        }
    }
    if map.scheme == Scheme::None {
        return Err(String::from("на диске нет таблицы разделов: diskpart init N gpt"));
    }
    let fs = fs.to_ascii_lowercase();
    if !matches!(fs.as_str(), "btrfs" | "ext2" | "fat32" | "exfat") {
        return Err(format!("формат «{fs}»: btrfs, ext2, fat32 или exfat"));
    }
    check_label(&fs, label)?;
    let sector = u64::from(map.sector);
    let sectors = if size == "max" || size.is_empty() { 0 } else { size.parse::<u64>().map_err(|_| format!("размер «{size}»: число МиБ или max"))? * MIB / sector };
    let (first, last) = map.plan_create(at, sectors).map_err(|e| match e {
        disk::Error::NoSpace => String::from("в нераспределённом месте не хватает места"),
        disk::Error::TooSmall => String::from("слишком маленький том"),
        other => format!("{other}"),
    })?;
    let count = last - first + 1;
    let minimum = match fs.as_str() {
        "btrfs" => btrfs::MIN_VOLUME_BYTES,
        "fat32" => 40 * MIB,
        "exfat" => 8 * MIB,
        _ => 4 * MIB,
    };
    if count * sector < minimum {
        return Err(format!("{fs}: том не меньше {} МиБ", minimum / MIB));
    }
    let linux = matches!(fs.as_str(), "btrfs" | "ext2");
    let part = Part {
        index: 0,
        first_lba: first,
        last_lba: last,
        type_guid: if map.scheme == Scheme::Gpt { if linux { diskmap::LINUX_DATA_TYPE } else { diskmap::BASIC_DATA_TYPE } } else { Guid::ZERO },
        unique_guid: if map.scheme == Scheme::Gpt { guid() } else { Guid::ZERO },
        attributes: 0,
        mbr_kind: match fs.as_str() {
            "fat32" => diskmap::mbr::KIND_FAT32,
            "exfat" => diskmap::mbr::KIND_EXFAT,
            _ => diskmap::mbr::KIND_LINUX,
        },
        name: if map.scheme == Scheme::Gpt { own_name(label) } else { String::new() },
        role: Role::Volume,
    };
    map.add(part).map_err(|e| format!("таблица: {e}"))?;
    let mut dev = device.clone();
    // Раздел — первым: том без раздела не найти, раздел без тома — виден
    // и форматируется заново.
    map.write(&mut dev).map_err(|e| format!("запись таблицы: {e}"))?;
    let part = map.parts.iter().find(|p| p.first_lba == first).cloned().ok_or("таблица")?;
    make_fs(&device, first, count, &fs, label)?;
    let point = mount_own(number, &device, &part)?;
    Ok(alloc::vec![format!(
        "diskpart: disk {number} part {}: {fs} '{label}' {} MiB, mounted at {point}",
        part.index + 1,
        count * sector / MIB
    )])
}

fn target(map: &Map, p: u32) -> Result<Part, String> {
    if p == 0 {
        return Err(String::from("разделы нумеруются с 1"));
    }
    map.part(p - 1).cloned().ok_or_else(|| format!("раздела {p} нет (diskpart detail)"))
}

fn refuse_protected(device: &Shared, number: usize, part: &Part) -> Result<(), String> {
    if part.role.is_system() {
        return Err(format!("disk {number} part {}: {}", part.index + 1, part.role.why_protected()));
    }
    if probe(device, part.first_lba, part.sectors()).boot {
        return Err(format!("disk {number} part {}: загрузочный носитель (на нём каталог EFI)", part.index + 1));
    }
    if let Use::System(point) = usage(device, part) {
        return Err(format!("disk {number} part {}: том используется системой ({point})", part.index + 1));
    }
    Ok(())
}

fn delete(number: usize, p: u32) -> Result<Vec<String>, String> {
    let (device, mut map) = changeable(number)?;
    let part = target(&map, p)?;
    refuse_protected(&device, number, &part)?;
    release(&device, &part)?;
    map.parts.retain(|known| known.index != part.index);
    let mut dev = device.clone();
    map.write(&mut dev).map_err(|e| format!("запись таблицы: {e}"))?;
    Ok(alloc::vec![format!("diskpart: disk {number} part {p} deleted, {} MiB unallocated", part.sectors() * u64::from(map.sector) / MIB)])
}

fn format_part(number: usize, p: u32, fs: &str, label: &str) -> Result<Vec<String>, String> {
    let (device, mut map) = changeable(number)?;
    let part = target(&map, p)?;
    refuse_protected(&device, number, &part)?;
    let fs = fs.to_ascii_lowercase();
    if !matches!(fs.as_str(), "btrfs" | "ext2" | "fat32" | "exfat") {
        return Err(format!("формат «{fs}»: btrfs, ext2, fat32 или exfat"));
    }
    check_label(&fs, label)?;
    release(&device, &part)?;
    // Тип и имя раздела — под новый формат.
    if let Some(entry) = map.parts.iter_mut().find(|known| known.index == part.index) {
        let linux = matches!(fs.as_str(), "btrfs" | "ext2");
        if map.scheme == Scheme::Gpt {
            entry.type_guid = if linux { diskmap::LINUX_DATA_TYPE } else { diskmap::BASIC_DATA_TYPE };
            entry.name = own_name(label);
        } else {
            entry.mbr_kind = match fs.as_str() {
                "fat32" => diskmap::mbr::KIND_FAT32,
                "exfat" => diskmap::mbr::KIND_EXFAT,
                _ => diskmap::mbr::KIND_LINUX,
            };
        }
    }
    let mut dev = device.clone();
    map.write(&mut dev).map_err(|e| format!("запись таблицы: {e}"))?;
    make_fs(&device, part.first_lba, part.sectors(), &fs, label)?;
    let point = mount_own(number, &device, &part)?;
    Ok(alloc::vec![format!("diskpart: disk {number} part {p} formatted {fs} '{label}', mounted at {point}")])
}

fn resize(number: usize, p: u32, size: &str, now: bool) -> Result<Vec<String>, String> {
    let (device, mut map) = changeable(number)?;
    let part = target(&map, p)?;
    let sector = u64::from(map.sector);
    let mib: u64 = size.trim_end_matches(['M', 'm']).parse().map_err(|_| format!("размер «{size}»: число МиБ"))?;
    let new_sectors = mib * MIB / sector;
    let info = probe(&device, part.first_lba, part.sectors());
    let used = usage(&device, &part);
    let old_mib = part.sectors() * sector / MIB;
    let grow = new_sectors > part.sectors() || (new_sectors == part.sectors() && info.bytes + MIB <= new_sectors * sector);
    // Раздел с файлами человека на ходу не сжать: просьба до перезагрузки.
    if part.role == Role::State && !grow && info.kind == "btrfs" {
        let why = state_shrink_why(&device);
        if !why.is_empty() {
            return Err(why);
        }
        let lines = state_limits(number, p, &device, &map, &part)?;
        let min: u64 = lines[0].split('\t').nth(3).and_then(|value| value.parse().ok()).unwrap_or(u64::MAX);
        if mib < min {
            return Err(format!("меньше {min} МиБ нельзя: занятое место и запас для работы системы"));
        }
        crate::relayout::request(crate::relayout::Job::ShrinkState(mib))?;
        return Ok(scheduled(&format!("disk {number} part {p} shrink {old_mib} MiB -> {mib} MiB"), now));
    }
    // Что вообще можно.
    if part.role.is_system() && !(part.role == Role::State && grow && info.kind == "btrfs") {
        return Err(format!(
            "disk {number} part {p}: {}{}",
            part.role.why_protected(),
            if part.role == Role::State { " (в формате ext2 он не меняет размер на ходу)" } else { "" }
        ));
    }
    if info.boot {
        return Err(String::from("загрузочный носитель (на нём каталог EFI)"));
    }
    match info.kind {
        "btrfs" | "ext2" => {}
        "fat32" | "exfat" if grow => return Err(String::from("размер таблицы FAT задан при форматировании: расширить FAT32/exFAT нельзя (как и в Windows)")),
        "fat32" | "exfat" => return Err(String::from("FAT32 и exFAT не сжимаются (как и в Windows)")),
        "" => return Err(String::from("на разделе нет файловой системы")),
        other => return Err(format!("{other}: изменение размера не поддерживается")),
    }
    if !grow && matches!(used, Use::System(_)) {
        return Err(format!("том используется системой ({}): сжать его нельзя", used.point()));
    }
    let new_bytes = new_sectors * sector;
    if grow {
        let last = map.plan_resize(part.index, new_sectors).map_err(|e| match e {
            disk::Error::NoSpace => format!("сразу за разделом свободно только {} МиБ", map.room_after(part.index) * sector / MIB),
            other => format!("{other}"),
        })?;
        if info.kind == "ext2" {
            let mut dev = device.clone();
            let (_, max) = ext2::resize_limits(&mut dev, part.first_lba).map_err(|e| format!("ext2: {e}"))?;
            if new_bytes > max {
                return Err(format!("ext2 этого тома растёт не дальше {} МиБ (таблица групп не переносится)", max / MIB));
            }
            if matches!(used, Use::System(_)) {
                return Err(String::from("ext2 расширяется только отключённым, а этот том нужен системе"));
            }
        }
        // 1. Раздел.
        if last != part.last_lba {
            if let Some(entry) = map.parts.iter_mut().find(|known| known.index == part.index) {
                entry.last_lba = last;
            }
            let mut dev = device.clone();
            map.write(&mut dev).map_err(|e| format!("запись таблицы: {e}"))?;
            kprintln!("  diskmgmt    : disk {number} part {p}: partition {old_mib} -> {mib} MiB, the file system next");
            pause_at("after-part");
        }
        // 2. Файловая система.
        let fs_bytes = (last - part.first_lba + 1) * sector;
        match (info.kind, used) {
            ("btrfs", Use::Own(point) | Use::Usb(point) | Use::System(point)) => {
                let fs = crate::fs::volume_at(point).ok_or("том не найден в таблице монтирования")?;
                match fs.grow_online(fs_bytes) {
                    Some(Ok(())) => {}
                    Some(Err(e)) => return Err(format!("btrfs на ходу: {e}")),
                    None => return Err(String::from("этот том не расширяется на ходу")),
                }
            }
            ("btrfs", Use::Free) => {
                let mut dev = device.clone();
                let mut writer = btrfs::Writer::open(&mut dev, part.first_lba).map_err(|e| format!("btrfs: {e}"))?;
                writer.resize(&mut dev, fs_bytes).map_err(|e| format!("btrfs: {e}"))?;
            }
            _ => {
                let was = release(&device, &part)?;
                let mut dev = device.clone();
                ext2::resize(&mut dev, part.first_lba, fs_bytes / sector).map_err(|e| format!("ext2: {e}"))?;
                let _ = dev.flush();
                if was.is_some() {
                    let mut grown = part.clone();
                    grown.last_lba = last;
                    mount_own(number, &device, &grown)?;
                }
            }
        }
        let was_mib = if info.bytes > 0 { info.bytes / MIB } else { old_mib };
        return Ok(alloc::vec![format!("diskpart: disk {number} part {p} extended: {was_mib} MiB -> {} MiB", fs_bytes / MIB)]);
    }
    // Сжатие: том — внутрь, затем раздел.
    if new_sectors < diskmap::align(map.sector) {
        return Err(String::from("слишком маленький том"));
    }
    let was = release(&device, &part)?;
    let mut dev = device.clone();
    let shrunk = match info.kind {
        "btrfs" => btrfs::Writer::open(&mut dev, part.first_lba).and_then(|mut writer| {
            let min = writer.min_bytes()?;
            if new_bytes < min {
                return Err(btrfs::Error::NoSpace);
            }
            writer.resize(&mut dev, new_bytes)
        }).map_err(|e| match e {
            btrfs::Error::NoSpace => String::from("данные не помещаются в новый размер (или их куски не переносятся без переноса экстентов — это будет в следующей версии)"),
            other => format!("btrfs: {other}"),
        }),
        _ => ext2::resize(&mut dev, part.first_lba, new_sectors).map(|_| ()).map_err(|e| match e {
            ext2::Error::NoSpace => String::from("за новым концом есть данные: ext2 сжимается, только если хвост тома свободен"),
            ext2::Error::Unsupported => String::from("так сжать ext2 нельзя: таблица групп не переносится"),
            other => format!("ext2: {other}"),
        }),
    };
    if let Err(why) = shrunk {
        if was.is_some() {
            let _ = mount_own(number, &device, &part);
        }
        return Err(why);
    }
    let _ = dev.flush();
    kprintln!("  diskmgmt    : disk {number} part {p}: file system {old_mib} -> {mib} MiB, the partition next");
    pause_at("after-fs");
    let last = part.first_lba + new_sectors - 1;
    if let Some(entry) = map.parts.iter_mut().find(|known| known.index == part.index) {
        entry.last_lba = last;
    }
    map.write(&mut dev).map_err(|e| format!("запись таблицы: {e}"))?;
    let mut small = part.clone();
    small.last_lba = last;
    if was.is_some() || part.is_own() {
        mount_own(number, &device, &small)?;
    }
    Ok(alloc::vec![format!("diskpart: disk {number} part {p} shrunk: {old_mib} MiB -> {mib} MiB")])
}

fn relabel(number: usize, p: u32, label: &str) -> Result<Vec<String>, String> {
    let (device, mut map) = changeable(number)?;
    let part = target(&map, p)?;
    refuse_protected(&device, number, &part)?;
    let info = probe(&device, part.first_lba, part.sectors());
    check_label(info.kind, label)?;
    let was = release(&device, &part)?;
    let mut dev = device.clone();
    let done = match info.kind {
        "btrfs" => btrfs::Writer::open(&mut dev, part.first_lba).and_then(|mut w| w.set_label(&mut dev, label)).map_err(|e| format!("btrfs: {e}")),
        "ext2" => ext2::set_label(&mut dev, part.first_lba, label).map_err(|e| format!("ext2: {e}")),
        "fat32" => disk::fat32::set_label(&mut dev, part.first_lba, label).map_err(|e| format!("FAT32: {e}")),
        "exfat" => disk::exfat::set_label(&mut dev, part.first_lba, part.sectors(), label).map_err(|e| format!("exFAT: {e}")),
        "" => Err(String::from("на разделе нет файловой системы")),
        other => Err(format!("{other}: метка не меняется")),
    };
    if done.is_ok() && map.scheme == Scheme::Gpt && part.is_own() {
        if let Some(entry) = map.parts.iter_mut().find(|known| known.index == part.index) {
            entry.name = own_name(label);
        }
        let _ = map.write(&mut dev);
    }
    let point = if was.is_some() || part.is_own() { mount_own(number, &device, &part).ok() } else { None };
    done?;
    Ok(alloc::vec![format!("diskpart: disk {number} part {p} label '{label}'{}", point.map(|p| format!(", mounted at {p}")).unwrap_or_default())])
}

fn mount_cmd(number: usize, p: u32) -> Result<Vec<String>, String> {
    let (_, _, device, _) = disk(number)?;
    let map = read_map(&device)?;
    let part = target(&map, p)?;
    refuse_protected(&device, number, &part)?;
    if usage(&device, &part) != Use::Free {
        return Err(String::from("том уже подключён"));
    }
    let point = mount_own(number, &device, &part)?;
    Ok(alloc::vec![format!("diskpart: disk {number} part {p} mounted at {point}")])
}

fn unmount_cmd(number: usize, p: u32) -> Result<Vec<String>, String> {
    let (_, _, device, _) = disk(number)?;
    let map = read_map(&device)?;
    let part = target(&map, p)?;
    match release(&device, &part)? {
        Some(point) => Ok(alloc::vec![format!("diskpart: disk {number} part {p} unmounted from {point}")]),
        None => Err(String::from("том не подключён")),
    }
}

fn eject(number: usize) -> Result<Vec<String>, String> {
    let (_, _, device, removable) = disk(number)?;
    if !removable {
        return Err(String::from("диск не съёмный"));
    }
    let own: Vec<&'static str> = MOUNTS.lock().iter().filter(|m| m.device.same(&device)).map(|m| m.point).collect();
    crate::fs::flush_all();
    for point in own {
        let mount = {
            let mut mounts = MOUNTS.lock();
            let at = mounts.iter().position(|m| m.point == point);
            at.map(|at| mounts.remove(at))
        };
        crate::fs::unmount(point);
        if let Some(mount) = mount {
            let _ = mount.fs.retire();
        }
    }
    if let Some(point) = crate::usb::storage::any_point_of(&device) {
        crate::usb::storage::eject(point).map_err(String::from)?;
    }
    let mut dev = device.clone();
    let _ = dev.flush();
    Ok(alloc::vec![format!("diskpart: disk {number} ejected: the disk may be pulled out")])
}

/// Подключить свои тома при загрузке (имя раздела `fossai:…`), кроме
/// съёмных — те подключает USB.
pub fn automount() {
    if let Some(line) = crate::relayout::outcome() {
        journal(&line);
    }
    for number in 0..disk_count() {
        let Ok((_, _, device, removable)) = disk(number) else { continue };
        if removable {
            continue;
        }
        let Ok(map) = read_map(&device) else { continue };
        for part in &map.parts {
            if !part.is_own() || part.role.is_system() {
                continue;
            }
            if let Err(why) = mount_own(number, &device, part) {
                kprintln!("  diskmgmt    : disk {number} part {} not mounted: {why}", part.index + 1);
            }
        }
    }
}
