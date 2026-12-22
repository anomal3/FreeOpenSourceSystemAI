//! Накопители USB: Bulk-Only Transport и команды SCSI (фаза 68n).
//!
//! # Зачем
//!
//! На настоящий ПК систему несут на флешке, и с флешки же берут файлы. Драйвер
//! xHCI поднимает накопитель до двух настроенных bulk-точек; всё остальное —
//! здесь: блок команды (CBW), данные, блок состояния (CSW), поверх них SCSI
//! (`INQUIRY`, `TEST UNIT READY`, `READ CAPACITY`, `READ`/`WRITE`), поверх
//! этого — [`disk::BlockDevice`], а дальше то, что уже было: GPT, FAT32, ext2.
//!
//! # Когда
//!
//! Подключение замечает перечисление портов, а оно идёт, пока контроллеры
//! вынуты из общего списка. Команды же идут тем путём, каким пойдёт и чтение
//! файла, — через список (`xhci::storage_bulk`). Поэтому подъём накопителя
//! откладывается: [`arrived`] его запоминает, [`settle`] — после возврата
//! контроллеров — опрашивает и монтирует. Так же и с выдёргиванием.
//!
//! # Что монтируется
//!
//! Первый том, который удалось открыть: разделы GPT, разделы MBR или
//! «суперфлоппи» — FAT прямо с нулевого сектора, как у многих флешек. ext2 —
//! только на чтение. FAT32 с 21.12 — на чтение и запись (флешка — способ
//! вынести файл с машины без сети; запись идёт сразу на носитель). Прежде:
//! съёмный носитель выдёргивают без спроса, а запись
//! в FAT ядро и не умеет. exFAT (20.11: внешние диски Windows, SSD Романа с
//! игрой) — на чтение и запись: запись идёт сразу на носитель, том помечен
//! грязным только пока пишут. Точки — `/usb`, `/usb1`, … по порядку.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use disk::BlockDevice as _;

use crate::block::Shared;
use crate::kprintln;
use crate::sync::SpinLock;
use crate::usb::xhci::{BulkError, StorageBuffer};
use crate::usb::{ehci, xhci};
use crate::vfs::{self, VfsError, VfsResult};

/// Сигнатуры блоков команды и состояния.
const CBW_SIGNATURE: u32 = 0x4342_5355;
const CSW_SIGNATURE: u32 = 0x5342_5355;
/// Сколько раз ждать готовности носителя (`TEST UNIT READY`), с паузой.
const READY_ATTEMPTS: u32 = 20;
const READY_PAUSE_MS: u64 = 100;

/// Точки монтирования по порядку.
const MOUNT_POINTS: [&str; 4] = ["/usb", "/usb1", "/usb2", "/usb3"];
/// The ISO 9660 tree of a hybrid FossAi ISO on the same device (ISO plan,
/// stage 2): the heavy packages of the Live system live there, not on the ESP.
const ISO_POINTS: [&str; 4] = ["/iso-usb", "/iso-usb1", "/iso-usb2", "/iso-usb3"];

/// A USB disk on the controller that brought it up (21.12: EHCI too - the
/// Intel 6/7/8-series ports that stay on EHCI, the sticks behind its rate
/// matching hub).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StorageHandle {
    Xhci(xhci::StorageHandle),
    Ehci(ehci::StorageHandle),
    /// 22.12: a card in a reader of the Linux driver host (rtsx_pci,
    /// sdhci-pci; `block::ldhost`) - mounted the same way, not a USB disk.
    Hosted(crate::block::ldhost::HostedHandle),
}

impl StorageHandle {
    /// The data window of one command, bytes.
    fn window(self) -> Option<usize> {
        match self {
            Self::Xhci(h) => xhci::storage_window(h),
            Self::Ehci(h) => ehci::storage_window(h),
            Self::Hosted(_) => None,
        }
    }

    /// The command block, the status block and the data window, for `f`.
    fn with_buffers<R>(self, f: impl FnOnce(&mut [u8], &mut [u8], &mut [u8]) -> R) -> Option<R> {
        match self {
            Self::Xhci(h) => xhci::with_storage_buffers(h, f),
            Self::Ehci(h) => ehci::with_storage_buffers(h, f),
            Self::Hosted(_) => None,
        }
    }

    fn bulk(self, dir_in: bool, buffer: StorageBuffer, len: usize) -> Result<usize, BulkError> {
        match self {
            Self::Xhci(h) => xhci::storage_bulk(h, dir_in, buffer, len),
            Self::Ehci(h) => ehci::storage_bulk(h, dir_in, buffer, len),
            Self::Hosted(_) => Err(BulkError::Gone),
        }
    }

    /// Bulk-Only reset recovery.
    fn reset(self) {
        match self {
            Self::Xhci(h) => xhci::storage_reset(h),
            Self::Ehci(h) => ehci::storage_reset(h),
            Self::Hosted(_) => {}
        }
    }

    /// The controller, for the log.
    const fn bus(self) -> &'static str {
        match self {
            Self::Xhci(_) => "xHCI",
            Self::Ehci(_) => "EHCI",
            Self::Hosted(_) => "card reader",
        }
    }
}

/// Подключённые, но ещё не опрошенные накопители.
static ARRIVED: SpinLock<Vec<StorageHandle>> = SpinLock::new(Vec::new());
/// Выдернутые, чьи тома ещё смонтированы.
static GONE: SpinLock<Vec<StorageHandle>> = SpinLock::new(Vec::new());
/// Кто смонтирован в какой точке.
static MOUNTED: SpinLock<[Option<StorageHandle>; MOUNT_POINTS.len()]> =
    SpinLock::new([None; MOUNT_POINTS.len()]);
/// Метки смонтированных томов — для события о снятии (03.12).
static LABELS: SpinLock<[Option<String>; MOUNT_POINTS.len()]> = SpinLock::new([None, None, None, None]);
/// The disks behind the points - for the safe removal (21.12).
static DEVICES: SpinLock<[Option<Shared>; MOUNT_POINTS.len()]> = SpinLock::new([None, None, None, None]);
/// Where the mounted volume starts (21.12, «Управление дисками»).
static FIRST_LBAS: SpinLock<[u64; MOUNT_POINTS.len()]> = SpinLock::new([0; MOUNT_POINTS.len()]);
/// Every USB disk that came up, mounted or not, with its handle (21.12):
/// «Управление дисками» lists it and forgets it when it is pulled out.
static DISKS: SpinLock<Vec<(StorageHandle, Shared)>> = SpinLock::new(Vec::new());

/// The USB point that has `device`'s volume at `first_lba` mounted (21.12).
#[must_use]
pub fn point_of(device: &Shared, first_lba: u64) -> Option<&'static str> {
    let devices = DEVICES.lock();
    let lbas = FIRST_LBAS.lock();
    (0..MOUNT_POINTS.len())
        .find(|&index| devices[index].as_ref().is_some_and(|known| known.same(device)) && lbas[index] == first_lba)
        .map(|index| MOUNT_POINTS[index])
}

/// The USB point of any volume of `device` (21.12, «Извлечь»).
#[must_use]
pub fn any_point_of(device: &Shared) -> Option<&'static str> {
    let devices = DEVICES.lock();
    (0..MOUNT_POINTS.len())
        .find(|&index| devices[index].as_ref().is_some_and(|known| known.same(device)))
        .map(|index| MOUNT_POINTS[index])
}

/// Safe removal (21.12, `eject /usb`): the volume is unmounted, the disk is
/// told to write its cache out (SYNCHRONIZE CACHE). Writes go to the stick
/// at once anyway; after this the stick can be pulled out with nothing in
/// flight. Returns the label of the volume.
pub fn eject(path: &str) -> Result<String, &'static str> {
    let path = path.trim_end_matches('/');
    let index = MOUNT_POINTS.iter().position(|point| *point == path).ok_or("not a USB disk mount point (/usb, /usb1, ...)")?;
    if MOUNTED.lock()[index].is_none() {
        return Err("nothing is mounted there");
    }
    // Volumes first (their last writes), then the disk's own cache.
    crate::fs::flush_all();
    crate::fs::unmount(path);
    crate::fs::unmount(ISO_POINTS[index]);
    let device = DEVICES.lock()[index].take();
    if let Some(mut device) = device {
        let _ = device.flush();
    }
    MOUNTED.lock()[index] = None;
    let label = LABELS.lock()[index].take().unwrap_or_default();
    kprintln!("  usb-storage : {path} ('{label}') ejected: the disk may be pulled out");
    event(super::events::Change::Unmounted, "storage", path, label.clone());
    Ok(label)
}

/// Событие шины о накопителе (03.12, [`super::events`]).
fn event(change: super::events::Change, kind: &'static str, place: &str, detail: String) {
    super::events::record(change, "usb-storage", kind, (0, 0), String::from(place), detail);
}

/// Накопитель подключён; опросит его [`settle`].
pub fn arrived(handle: StorageHandle) {
    ARRIVED.lock().push(handle);
}

/// Накопитель выдернут; размонтирует его [`settle`].
pub fn gone(handle: StorageHandle) {
    // A card that came and went before anybody mounted it (22.12, card
    // readers: in and out within a doorbell) - nothing to unmount.
    let mut arrived = ARRIVED.lock();
    if let Some(at) = arrived.iter().position(|known| *known == handle) {
        arrived.remove(at);
        return;
    }
    drop(arrived);
    GONE.lock().push(handle);
}

/// Something waits for [`settle`] (22.12: the task of the card readers looks
/// once more before it ends).
#[must_use]
pub fn pending() -> bool {
    !ARRIVED.lock().is_empty() || !GONE.lock().is_empty()
}

/// Опросить подключённые накопители и смонтировать их тома; размонтировать
/// выдернутые. Зовётся, когда контроллеры xHCI в списке, не под локом.
pub fn settle() {
    loop {
        let next = GONE.lock().pop();
        let Some(handle) = next else { break };
        let gone: Vec<Shared> = {
            let mut disks = DISKS.lock();
            let (out, keep): (Vec<_>, Vec<_>) = disks.drain(..).partition(|(known, _)| *known == handle);
            *disks = keep;
            out.into_iter().map(|(_, device)| device).collect()
        };
        for device in &gone {
            crate::diskmgr::forget(device);
        }
        // Точки выписываются под замком, а снимаются без него: таблица
        // монтирования — под мьютексом, и брать его, держа спин-замок, нельзя.
        let mut points = Vec::new();
        for (point, slot) in MOUNT_POINTS.iter().zip(MOUNTED.lock().iter_mut()) {
            if *slot == Some(handle) {
                *slot = None;
                points.push(*point);
            }
        }
        for (index, point) in MOUNT_POINTS.iter().enumerate() {
            if points.contains(point) {
                let old = DEVICES.lock()[index].take();
                drop(old);
            }
        }
        for point in points {
            crate::fs::unmount(point);
            if let Some(index) = MOUNT_POINTS.iter().position(|known| *known == point) {
                crate::fs::unmount(ISO_POINTS[index]);
            }
            kprintln!("  usb-storage : {point} unmounted, the device is gone");
            let label = MOUNT_POINTS
                .iter()
                .position(|known| *known == point)
                .and_then(|index| LABELS.lock()[index].take())
                .unwrap_or_default();
            event(super::events::Change::Unmounted, "storage", point, label);
        }
    }
    loop {
        let next = ARRIVED.lock().pop();
        let Some(handle) = next else { break };
        bring_up(handle);
    }
}

/// Опросить накопитель и смонтировать первый том, какой откроется.
fn bring_up(handle: StorageHandle) {
    // 22.12: a card of a reader in the driver host - already a disk.
    if let StorageHandle::Hosted(hosted) = handle {
        let Some(disk) = crate::block::ldhost::open(hosted) else {
            kprintln!("  usb-storage : the card is gone before it was mounted");
            return;
        };
        kprintln!(
            "  usb-storage : card reader: card '{}', {} sectors of 512 B ({} MiB){}",
            disk.name,
            disk.sectors(),
            disk.sectors() / 2048,
            if disk.is_read_only() { ", write-protected" } else { "" }
        );
        mount_disk(handle, Shared::new(crate::block::ldhost::boxed(disk)), "sd");
        return;
    }
    let disk = match UsbDisk::open(handle) {
        Ok(disk) => disk,
        Err(err) => {
            kprintln!("  usb-storage : the device did not come up: {err}");
            event(super::events::Change::Failed, "storage", "", alloc::format!("Накопитель не ответил: {err}"));
            return;
        }
    };
    let (sector, sectors) = (disk.sector_size, disk.sectors);
    kprintln!(
        "  usb-storage : {} disk '{}', {sectors} sectors of {sector} B ({} MiB){}",
        handle.bus(),
        disk.name,
        sectors * u64::from(sector) / (1024 * 1024),
        if disk.read_only { ", write-protected" } else { "" }
    );
    mount_disk(handle, Shared::new(Box::new(disk)), "usb");
}

/// Register the disk that came up and mount the first volume it has.
fn mount_disk(handle: StorageHandle, mut device: Shared, kind: &'static str) {
    crate::diskmgr::register(kind, 0, device.clone(), true);
    DISKS.lock().push((handle, device.clone()));

    let Some(point) = MOUNTED.lock().iter().position(Option::is_none) else {
        kprintln!("  usb-storage : no free mount point; the device stays unmounted");
        event(super::events::Change::Failed, "storage", "", String::from("Подключено слишком много накопителей: свободной точки монтирования нет"));
        return;
    };
    let found = volumes(&mut device);
    kprintln!("  usb-storage : {} volume(s) to try: {:?}", found.len(), found);
    // Живая флешка несёт журнал в своём разделе (`\FREEOS\LOG.TXT`), и
    // монтировать его незачем: ядро переписывает только сектора файла.
    for (first_lba, _, _) in &found {
        super::stick_log::offer(&device, *first_lba);
    }
    for (first_lba, count, origin) in found {
        if let Some((kind, label, fs, writable)) = open_volume(&device, first_lba, count) {
            let fs_note = if kind == "NTFS" { ntfs_reason(&device, first_lba) } else { None };
            let path = MOUNT_POINTS[point];
            crate::fs::mount_volume_at(path, fs);
            MOUNTED.lock()[point] = Some(handle);
            DEVICES.lock()[point] = Some(device.clone());
            LABELS.lock()[point] = Some(label.clone());
            FIRST_LBAS.lock()[point] = first_lba;
            let how = if writable { "read-write" } else { "read-only" };
            kprintln!(
                "  usb-storage : {kind} volume '{label}' ({origin}, LBA {first_lba}) mounted {how} at {path}"
            );
            match read_only_why(&fs_note, writable) {
                Some(why) => event(super::events::Change::Mounted, "NTFS-ro", path, alloc::format!("{label}\u{1}{why}")),
                None => event(super::events::Change::Mounted, kind, path, label),
            }
            live_packages(path);
            if !mount_iso(&device, point, handle) {
                mount_iso_file(path, point, handle);
            }
            return;
        }
    }
    if mount_iso(&device, point, handle) {
        return;
    }
    // What is there instead (21.12): a stick formatted NTFS by Windows is
    // the common case - name it, so the person knows what to do.
    let foreign = volumes(&mut device).iter().find_map(|(lba, _, _)| foreign_volume(&device, *lba));
    match foreign {
        Some(kind) => {
            kprintln!("  usb-storage : the volume is {kind}, which this system does not read yet");
            event(
                super::events::Change::Failed,
                "storage",
                "",
                alloc::format!(
                    "Флешка размечена как {kind}: такой том система пока не читает. Отформатируйте её в FAT32 или exFAT (на компьютере с Windows: «Форматировать…»)"
                ),
            );
        }
        None => {
            kprintln!("  usb-storage : no FAT32, exFAT, NTFS or ext2 volume on the device");
            event(
                super::events::Change::Failed,
                "storage",
                "",
                String::from("На накопителе нет тома FAT32, exFAT, NTFS или ext2"),
            );
        }
    }
}

/// ISO plan, stage 2: a hybrid FossAi ISO written to the stick carries an
/// ISO 9660 volume from byte 0 next to the ESP. Mount it read-only and take
/// the Live packages from it. Returns whether the volume was ours.
fn mount_iso(device: &Shared, point: usize, handle: StorageHandle) -> bool {
    let Ok(iso) = crate::fs::IsoFs::mount(device.clone()) else {
        return false;
    };
    if !iso.application().starts_with("FOSSAI") {
        return false;
    }
    let path = ISO_POINTS[point];
    kprintln!("  usb-storage : ISO 9660 volume '{}' mounted read-only at {path}", iso.application());
    crate::fs::mount_volume_at(path, Arc::new(iso));
    MOUNTED.lock()[point] = Some(handle);
    live_packages(path);
    true
}

/// Ventoy (11.12, ThinkPad P52: «в Live нет вообще ничего»): Ventoy shows the
/// firmware our ISO as a virtual CD, the loader reads the kernel and initrd
/// through it, but after `ExitBootServices` that CD is gone. The kernel's own
/// xHCI sees the stick as it is - an exFAT partition `Ventoy` with
/// `FossAi_*.iso` files (and the small `VTOYEFI` partition, never reached:
/// the first volume that opens wins). So, in the live system, when the stick
/// has no ISO 9660 volume of its own: look for `*.iso` files in the root of
/// the mounted volume and in its first-level directories, open each as an
/// ISO 9660 volume through the file system, and mount the FossAi one (with a
/// `FREEOS` directory) at the ISO point of the stick, as a dd-written ISO
/// would be. Several FossAi ISOs: the one of the running build
/// (`FOSSAI RELEASE <build>`), otherwise the newest.
fn mount_iso_file(mount: &str, point: usize, handle: StorageHandle) -> bool {
    if !crate::fs::ramvol::live() {
        return false;
    }
    let files = iso_files(mount);
    if files.is_empty() {
        return false;
    }
    let running = crate::BUILD.load(core::sync::atomic::Ordering::Relaxed);
    let mut best: Option<((bool, u32), String, crate::fs::IsoFs)> = None;
    for file in files {
        let node = match crate::fs::resolve_as(vfs::perm::Credentials::ROOT, &file, vfs::perm::Access::NONE) {
            Some(Ok(node)) => node,
            _ => continue,
        };
        let iso = match crate::fs::IsoFs::mount_file(node) {
            Ok(iso) => iso,
            Err(err) => {
                kprintln!("  usb-storage : {file}: no ISO 9660 volume ({err:?})");
                continue;
            }
        };
        let application = String::from(iso.application());
        if !application.starts_with("FOSSAI") || !iso.has_freeos() {
            kprintln!("  usb-storage : {file}: '{application}', not a FossAi medium");
            continue;
        }
        let build = application.rsplit(' ').next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
        let key = (running != 0 && build == running, build);
        kprintln!("  usb-storage : {file}: FossAi medium '{application}'");
        if best.as_ref().is_none_or(|(have, _, _)| key > *have) {
            best = Some((key, file, iso));
        }
    }
    let Some(((same, _), file, iso)) = best else {
        return false;
    };
    let path = ISO_POINTS[point];
    let which = if same { "the running build" } else { "not the running build: the newest" };
    kprintln!(
        "  usb-storage : ISO 9660 volume '{}' in the file {file} ({which}) mounted read-only at {path}",
        iso.application()
    );
    crate::fs::mount_volume_at(path, Arc::new(iso));
    MOUNTED.lock()[point] = Some(handle);
    live_packages(path);
    true
}

/// `*.iso` files in the root of a volume and in its first-level directories
/// (Ventoy finds images anywhere; people keep them at the top or in `ISO\`).
fn iso_files(mount: &str) -> Vec<String> {
    /// Directories looked into, at most.
    const DIRS: usize = 64;
    let is_iso = |name: &str| name.len() > 4 && name.is_char_boundary(name.len() - 4) && name[name.len() - 4..].eq_ignore_ascii_case(".iso");
    let mut found = Vec::new();
    let Some(Ok(root)) = crate::fs::list(mount) else {
        return found;
    };
    let mut dirs = 0;
    for entry in &root {
        if entry.kind == vfs::NodeKind::File && is_iso(&entry.name) {
            found.push(alloc::format!("{mount}/{}", entry.name));
        }
    }
    for entry in &root {
        if entry.kind != vfs::NodeKind::Directory
            || entry.name.starts_with('.')
            || entry.name.starts_with('$')
            || entry.name.eq_ignore_ascii_case("System Volume Information")
        {
            continue;
        }
        dirs += 1;
        if dirs > DIRS {
            break;
        }
        let dir = alloc::format!("{mount}/{}", entry.name);
        let Some(Ok(items)) = crate::fs::list(&dir) else { continue };
        for item in items {
            if item.kind == vfs::NodeKind::File && is_iso(&item.name) {
                found.push(alloc::format!("{dir}/{}", item.name));
            }
        }
    }
    found
}

/// Пакеты живой флешки (16.11, Роман: «браузер обсос в образ … на живом
/// проверить»): `\FREEOS\PKG\*.FPK` на носителе ставятся сами в тома
/// `/opt` и `/var` в памяти ([`crate::fs::ramvol`]) — до перезагрузки.
/// Уже стоящий пакет не ставится второй раз (флешку вынули и вставили).
fn live_packages(mount: &str) {
    if !crate::fs::ramvol::live() {
        return;
    }
    let dir = alloc::format!("{mount}/FREEOS/PKG");
    let Some(Ok(entries)) = crate::fs::list(&dir) else {
        return;
    };
    let mut queue: Vec<(usize, String, String)> = Vec::new();
    for entry in entries {
        let name = entry.name.to_ascii_lowercase();
        let Some(stem) = name.strip_suffix(".fpk") else {
            continue;
        };
        if matches!(crate::fs::list(&alloc::format!("/opt/{stem}")), Some(Ok(_))) {
            continue;
        }
        // The same package on the ESP and in the ISO tree: once.
        let suffix = alloc::format!("/{}", entry.name);
        if LIVE_QUEUE.lock().iter().any(|queued| queued.ends_with(&suffix)) {
            continue;
        }
        // Зависимые — после того, от чего зависят: `proton` стоит на
        // `debian`, `tmnf` — на `proton` (16.11: Proton с игрой на флешке).
        // По пути `pkg` зависимостей не тянет — порядок держим здесь.
        // Only the live set: the single release ISO (07.12) carries the installer's
        // other packages in the same `FREEOS/PKG`, and those stay on the medium.
        let Some(rank) = LIVE_ORDER.iter().position(|n| *n == stem) else {
            continue;
        };
        queue.push((rank, alloc::format!("{dir}/{}", entry.name), String::from(stem)));
    }
    if queue.is_empty() {
        return;
    }
    queue.sort();
    LIVE_QUEUE.lock().extend(queue.into_iter().map(|(_, path, _)| path));
    // По одному и не в задаче USB: Proton — гигабайт с флешки.
    if !LIVE_RUNNING.swap(true, core::sync::atomic::Ordering::AcqRel) {
        if let Err(err) = crate::sched::spawn_daemon("live-pkg", live_install_task) {
            kprintln!("  live pkg    : could not start the install task: {err:?}");
            LIVE_RUNNING.store(false, core::sync::atomic::Ordering::Release);
        }
    }
}

/// Порядок установки пакетов живой флешки (кого нет в списке — в конце).
/// Приложения Craft — по 8 знаков имени файла 8.3 (`GRIDCRAF.FPK`).
/// 23.11: сначала Debian, Proton и OBS Studio (`obs`, своя glibc), потом
/// игра и остальное — пакеты ставятся строго по одному, память `/opt`
/// растёт только под распакованное.
const LIVE_ORDER: [&str; 13] = [
    "debian", "proton", "obs", "vlc", "chromium", "nodejs", "tmnf", "obsos", "gridcraf", "wordcraf", "pdfcraft", "mailcraf", "craftupd",
];

static LIVE_QUEUE: SpinLock<Vec<String>> = SpinLock::new(Vec::new());
static LIVE_RUNNING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Идёт ли установка пакетов с живой флешки (очередь не пуста или пакет ставится).
#[must_use]
pub fn live_busy() -> bool {
    LIVE_RUNNING.load(core::sync::atomic::Ordering::Acquire)
}

/// Ставит пакеты очереди по одному, дожидаясь каждого.
fn live_install_task() {
    loop {
        let next = {
            let mut queue = LIVE_QUEUE.lock();
            if queue.is_empty() {
                LIVE_RUNNING.store(false, core::sync::atomic::Ordering::Release);
                return;
            }
            queue.remove(0)
        };
        let line = alloc::format!("/bin/pkg install {next}");
        let started = crate::time::uptime_ms();
        match crate::user::spawn(&line, crate::vfs::perm::Credentials::ROOT) {
            Ok(task) => {
                kprintln!("  live pkg    : installing {next} into the RAM /opt");
                let code = crate::sched::wait(task);
                kprintln!("  live pkg    : {next} done, code {code:?}, {} s", (crate::time::uptime_ms() - started) / 1000);
            }
            Err(err) => kprintln!("  live pkg    : could not start pkg for {next}: {err:?}"),
        }
    }
}

/// Тома носителя: первый сектор, число секторов и откуда они взялись.
fn volumes(device: &mut Shared) -> Vec<(u64, u64, &'static str)> {
    let mut found = Vec::new();
    if let Ok(table) = disk::gpt::read(device) {
        // Разделы — в журнал (20.11: по журналу диска Романа не было видно,
        // прочитана ли GPT и какого типа раздел).
        let sector = device.sector_size() as usize;
        for partition in &table.partitions {
            kprintln!(
                "  usb-storage : GPT part {}: {} MiB at LBA {}, type {}, '{}'",
                partition.index + 1,
                partition.range().bytes(sector) / (1024 * 1024),
                partition.first_lba,
                partition.type_guid,
                partition.name_string(),
            );
        }
        for partition in &table.partitions {
            found.push((partition.first_lba, partition.last_lba - partition.first_lba + 1, "GPT"));
        }
        return found;
    }
    let sector = device.sector_size() as usize;
    let mut first = alloc::vec![0u8; sector];
    if device.read(0, &mut first).is_err() || sector < 512 {
        return found;
    }
    let signed = first[510] == 0x55 && first[511] == 0xAA;
    // Загрузочный сектор FAT прямо на нулевом секторе — «суперфлоппи»: у
    // него та же подпись 55AA, и записи «разделов» там — это код загрузчика.
    // 21.12: NTFS and exFAT straight from sector 0 too (their boot code
    // would otherwise be read as a partition table).
    let boot_sector = (first[0] == 0xEB || first[0] == 0xE9)
        && (&first[82..87] == b"FAT32" || &first[3..11] == b"NTFS    " || &first[3..11] == b"EXFAT   ");
    if signed && !boot_sector {
        for entry in 0..4 {
            let at = 446 + entry * 16;
            let kind = first[at + 4];
            let start = u64::from(u32::from_le_bytes([first[at + 8], first[at + 9], first[at + 10], first[at + 11]]));
            let count =
                u64::from(u32::from_le_bytes([first[at + 12], first[at + 13], first[at + 14], first[at + 15]]));
            // Пустые записи и защитная запись GPT (0xEE) — не тома.
            if kind != 0 && kind != 0xEE && count != 0 {
                found.push((start, count, "MBR"));
            }
        }
        if !found.is_empty() {
            return found;
        }
    }
    found.push((0, device.sector_count(), "whole device"));
    found
}

/// Открыть том: FAT32, exFAT, NTFS или ext2. Возвращает формат, метку, файловую
/// систему и открыт ли том на запись.
fn open_volume(
    device: &Shared,
    first_lba: u64,
    count: u64,
) -> Option<(&'static str, String, Arc<dyn vfs::FileSystem>, bool)> {
    if device.sector_size() as usize == vfs::BLOCK_SIZE {
        let window = Window { device: device.clone(), first_lba, blocks: count };
        // 21.12: read-write - a stick is how a file leaves a laptop
        // without network, and most sticks are FAT32.
        let fat = if device.is_read_only() {
            crate::fs::Fat32::mount(Box::new(window))
        } else {
            crate::fs::Fat32::mount_writable(Box::new(window))
        };
        if let Ok(fat) = fat {
            let label = fat.label().unwrap_or_else(|| String::from("<unlabelled>"));
            let writable = fat.writable();
            return Some(("FAT32", label, Arc::new(fat), writable));
        }
    }
    // exFAT узнаётся по подписи и сумме загрузочной области; чужой том
    // отказывает, ничего не записав.
    match crate::fs::ExfatFs::mount(device.clone(), first_lba, count, false) {
        Ok(exfat) => {
            let label = exfat.label();
            let label = if label.is_empty() { String::from("<unlabelled>") } else { label };
            if exfat.was_dirty() {
                kprintln!("  usb-storage : exFAT volume '{label}' was not closed cleanly (unplugged while writing?)");
            }
            let writable = !exfat.read_only();
            return Some(("exFAT", label, Arc::new(exfat), writable));
        }
        Err(disk::exfat::Error::NotExfat) => {}
        Err(err) => kprintln!("  usb-storage : exFAT volume at LBA {first_lba} not mounted: {err}"),
    }
    // NTFS (22.12): флешки и диски Windows. Том, который Windows не закрыла
    // (быстрый запуск, гибернация, сбой), — только на чтение.
    match crate::fs::NtfsFs::mount(device.clone(), first_lba, count, device.is_read_only()) {
        Ok(ntfs) => {
            let label = ntfs.label();
            let label = if label.is_empty() { String::from("<unlabelled>") } else { label };
            let writable = !ntfs.read_only();
            if let Some(reason) = ntfs.read_only_reason() {
                kprintln!("  usb-storage : NTFS volume '{label}' is read-only: {reason:?}");
                NTFS_REASONS.lock().push((device.clone(), first_lba, reason));
            }
            return Some(("NTFS", label, Arc::new(ntfs), writable));
        }
        Err(disk::ntfs::Error::NotNtfs) => {}
        Err(err) => kprintln!("  usb-storage : NTFS volume at LBA {first_lba} not mounted: {err}"),
    }
    // ext2 опознаёт себя сам: монтирование не своего тома отказывает на
    // суперблоке, ничего не записав (на чтение редактор не открывается).
    crate::fs::Ext2Fs::mount(Box::new(device.clone()), first_lba, false)
        .ok()
        .map(|mount| ("ext2", String::from("-"), Arc::new(mount) as Arc<dyn vfs::FileSystem>, false))
}

/// Почему NTFS-тома открыты только на чтение (22.12): `open_volume`
/// оставляет здесь причину, `mount_disk` забирает её для уведомления.
static NTFS_REASONS: crate::sync::SpinLock<Vec<(Shared, u64, disk::ntfs::ReadOnlyReason)>> =
    crate::sync::SpinLock::new(Vec::new());

fn ntfs_reason(device: &Shared, first_lba: u64) -> Option<disk::ntfs::ReadOnlyReason> {
    let mut reasons = NTFS_REASONS.lock();
    let at = reasons.iter().position(|(known, lba, _)| known.same(device) && *lba == first_lba)?;
    Some(reasons.remove(at).2)
}

/// Что сказать человеку о томе только для чтения (защищённую от записи
/// флешку он защитил сам — об этом молчим).
fn read_only_why(reason: &Option<disk::ntfs::ReadOnlyReason>, writable: bool) -> Option<&'static str> {
    match reason {
        Some(disk::ntfs::ReadOnlyReason::Asked) | None => None,
        Some(reason) if !writable => Some(reason.explain()),
        Some(_) => None,
    }
}

/// A volume the system cannot mount, named by its boot sector (21.12).
fn foreign_volume(device: &Shared, first_lba: u64) -> Option<&'static str> {
    let sector = device.sector_size() as usize;
    if sector < 512 {
        return None;
    }
    let mut boot = alloc::vec![0u8; sector];
    let mut device = device.clone();
    device.read(first_lba, &mut boot).ok()?;
    if &boot[54..62] == b"FAT16   " {
        return Some("FAT16");
    }
    if &boot[54..62] == b"FAT12   " {
        return Some("FAT12");
    }
    // HFS+ keeps its signature at byte 1024 of the volume.
    if sector == 512 {
        let mut header = alloc::vec![0u8; sector];
        if device.read(first_lba + 2, &mut header).is_ok() && (&header[0..2] == b"H+" || &header[0..2] == b"HX") {
            return Some("HFS+ (macOS)");
        }
    }
    if &boot[32..36] == b"NXSB" {
        return Some("APFS (macOS)");
    }
    None
}

/// Том как `vfs::BlockDevice` (окно носителя с сектора `first_lba`) — для
/// FAT32 на любом диске (21.12, «Управление дисками»).
pub(crate) fn window(device: Shared, first_lba: u64, blocks: u64) -> Box<dyn vfs::BlockDevice> {
    Box::new(Window { device, first_lba, blocks })
}

/// Том как `vfs::BlockDevice`: окно носителя с сектора `first_lba`.
struct Window {
    device: Shared,
    first_lba: u64,
    blocks: u64,
}

impl vfs::BlockDevice for Window {
    fn read_blocks(&self, block: u64, buf: &mut [u8]) -> VfsResult<()> {
        if block + (buf.len() / vfs::BLOCK_SIZE) as u64 > self.blocks {
            return Err(VfsError::Io);
        }
        let mut device = self.device.clone();
        device.read(self.first_lba + block, buf).map_err(|_| VfsError::Io)
    }

    fn write_blocks(&self, block: u64, buf: &[u8]) -> VfsResult<()> {
        if block + (buf.len() / vfs::BLOCK_SIZE) as u64 > self.blocks {
            return Err(VfsError::Io);
        }
        let mut device = self.device.clone();
        device.write(self.first_lba + block, buf).map_err(|_| VfsError::Io)
    }

    fn block_count(&self) -> u64 {
        self.blocks
    }
}

/// Почему команда не прошла.
#[derive(Clone, Copy, Debug)]
enum Error {
    /// Отказ передачи.
    Bulk(BulkError),
    /// Блок состояния не тот: подпись, метка или длина.
    BadStatus,
    /// Команда отвергнута (CSW 1); смысл — в `REQUEST SENSE`.
    Check { key: u8, asc: u8 },
    /// Ошибка фазы (CSW 2) — после неё накопитель сброшен.
    Phase,
    /// Носитель так и не стал готов.
    NotReady,
    /// Ёмкость пришла бессмысленной.
    BadCapacity,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Bulk(err) => write!(f, "bulk transfer failed: {err:?}"),
            Self::BadStatus => f.write_str("the status block is malformed"),
            Self::Check { key, asc } => write!(f, "the command was refused, sense key {key:#x}, ASC {asc:#04x}"),
            Self::Phase => f.write_str("phase error; the device was reset"),
            Self::NotReady => f.write_str("the medium never became ready"),
            Self::BadCapacity => f.write_str("the reported capacity makes no sense"),
        }
    }
}

impl From<BulkError> for Error {
    fn from(err: BulkError) -> Self {
        Self::Bulk(err)
    }
}

/// Накопитель как блочное устройство.
struct UsbDisk {
    handle: StorageHandle,
    sector_size: u32,
    sectors: u64,
    /// Сколько байт данных помещается в одну команду.
    window: usize,
    tag: u32,
    name: String,
    /// The medium is write-protected (MODE SENSE, 21.12): a locked SD card
    /// in an adapter, a QEMU drive with `readonly=on`.
    read_only: bool,
}

impl UsbDisk {
    /// Опросить: `INQUIRY`, готовность, ёмкость.
    fn open(handle: StorageHandle) -> Result<Self, Error> {
        let window = handle.window().ok_or(Error::Bulk(BulkError::Gone))?;
        let mut disk = Self { handle, sector_size: 512, sectors: 0, window, tag: 1, name: String::new(), read_only: false };

        let mut inquiry = [0u8; 36];
        disk.command(&[0x12, 0, 0, 0, 36, 0], Direction::In(&mut inquiry))?;
        let text = |bytes: &[u8]| String::from(core::str::from_utf8(bytes).unwrap_or("?").trim());
        disk.name = alloc::format!("{} {}", text(&inquiry[8..16]), text(&inquiry[16..32]));

        // Готовность: после подключения носитель отвечает «внимание, сменился
        // носитель» (UNIT ATTENTION), а большой — ещё и «раскручиваюсь».
        let mut ready = false;
        for _ in 0..READY_ATTEMPTS {
            match disk.command(&[0; 6], Direction::None) {
                Ok(()) => {
                    ready = true;
                    break;
                }
                Err(Error::Check { .. }) => crate::usb::sleep_ms(READY_PAUSE_MS),
                Err(err) => return Err(err),
            }
        }
        if !ready {
            return Err(Error::NotReady);
        }

        let mut capacity = [0u8; 8];
        disk.command(&[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], Direction::In(&mut capacity))?;
        let last = u32::from_be_bytes([capacity[0], capacity[1], capacity[2], capacity[3]]);
        let mut size = u32::from_be_bytes([capacity[4], capacity[5], capacity[6], capacity[7]]);
        let mut sectors = u64::from(last) + 1;
        if last == u32::MAX {
            // Больше 2 ТиБ — READ CAPACITY(16).
            let mut long = [0u8; 32];
            let mut cb = [0u8; 16];
            cb[0] = 0x9E;
            cb[1] = 0x10;
            cb[13] = 32;
            disk.command(&cb, Direction::In(&mut long))?;
            sectors = u64::from_be_bytes([long[0], long[1], long[2], long[3], long[4], long[5], long[6], long[7]]) + 1;
            size = u32::from_be_bytes([long[8], long[9], long[10], long[11]]);
        }
        if !disk::sector_size_supported(size) || size as usize > window || sectors == 0 {
            return Err(Error::BadCapacity);
        }
        disk.sector_size = size;
        disk.sectors = sectors;
        // Write protection: MODE SENSE(6), all pages, the 4-byte header only
        // (as Linux `sd` asks first); bit 7 of byte 2 is WP. A device that
        // refuses the command is taken as writable.
        let mut header = [0u8; 4];
        if disk.command(&[0x1A, 0, 0x3F, 0, 4, 0], Direction::In(&mut header)).is_ok() {
            disk.read_only = header[2] & 0x80 != 0;
        }
        Ok(disk)
    }

    /// Одна команда SCSI: блок команды, данные, блок состояния.
    fn command(&mut self, cb: &[u8], data: Direction<'_>) -> Result<(), Error> {
        let result = self.transport(cb, data);
        if let Err(Error::Check { .. }) = result {
            // Причина отказа — следующей командой, иначе накопитель ответит ею
            // же на любую следующую.
            let mut sense = [0u8; 18];
            if self.transport(&[0x03, 0, 0, 0, 18, 0], Direction::In(&mut sense)).is_ok() {
                return Err(Error::Check { key: sense[2] & 0x0F, asc: sense[12] });
            }
        }
        result
    }

    fn transport(&mut self, cb: &[u8], mut data: Direction<'_>) -> Result<(), Error> {
        let handle = self.handle;
        self.tag = self.tag.wrapping_add(1);
        let tag = self.tag;
        let (length, dir_in) = match &data {
            Direction::None => (0, false),
            Direction::In(buf) => (buf.len(), true),
            Direction::Out(buf) => (buf.len(), false),
        };
        handle.with_buffers(|command, _, _| {
            command.fill(0);
            command[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
            command[4..8].copy_from_slice(&tag.to_le_bytes());
            command[8..12].copy_from_slice(&(length as u32).to_le_bytes());
            command[12] = if dir_in { 0x80 } else { 0 };
            command[14] = cb.len() as u8;
            command[15..15 + cb.len()].copy_from_slice(cb);
        })
        .ok_or(Error::Bulk(BulkError::Gone))?;
        if let Direction::Out(buf) = &data {
            window_copy(handle, buf.len(), |window, range| window[range.clone()].copy_from_slice(&buf[range]))?;
        }

        if let Err(err) = handle.bulk(false, StorageBuffer::Command, 31) {
            handle.reset();
            return Err(err.into());
        }
        if length > 0 {
            // Остановка в фазе данных законна: накопитель отдал меньше, чем
            // просили, или отказал; точка уже сброшена, а итог скажет CSW.
            match handle.bulk(dir_in, StorageBuffer::Data, length) {
                Ok(_) | Err(BulkError::Stalled) => {}
                // hw-log18: a transaction error halts the xHCI endpoint; without
                // Reset Recovery the next command waited on a halted ring.
                Err(err) => {
                    if matches!(err, BulkError::Failed(_) | BulkError::Timeout) {
                        handle.reset();
                    }
                    return Err(err.into());
                }
            }
        }
        let status = match handle.bulk(true, StorageBuffer::Status, 13) {
            Ok(read) => read,
            // Остановка вместо CSW — попытка ещё одна, после сброса точки.
            Err(BulkError::Stalled) => handle.bulk(true, StorageBuffer::Status, 13)?,
            Err(err) => {
                if matches!(err, BulkError::Failed(_) | BulkError::Timeout) {
                    handle.reset();
                }
                return Err(err.into());
            }
        };
        if let Direction::In(buf) = &mut data {
            let len = buf.len();
            window_copy(handle, len, |window, range| buf[range.clone()].copy_from_slice(&window[range]))?;
        }
        let (signature, echoed, code) = handle.with_buffers(|_, csw, _| {
            (
                u32::from_le_bytes([csw[0], csw[1], csw[2], csw[3]]),
                u32::from_le_bytes([csw[4], csw[5], csw[6], csw[7]]),
                csw[12],
            )
        })
        .ok_or(Error::Bulk(BulkError::Gone))?;
        if status < 13 || signature != CSW_SIGNATURE || echoed != tag {
            handle.reset();
            return Err(Error::BadStatus);
        }
        match code {
            0 => Ok(()),
            1 => Err(Error::Check { key: 0, asc: 0 }),
            _ => {
                handle.reset();
                Err(Error::Phase)
            }
        }
    }

    /// `READ` или `WRITE` пачки секторов, умещающейся в окно.
    fn rw(&mut self, lba: u64, count: u32, data: Direction<'_>) -> Result<(), Error> {
        let write = matches!(data, Direction::Out(_));
        if lba + u64::from(count) <= u64::from(u32::MAX) {
            let lba = (lba as u32).to_be_bytes();
            let count = (count as u16).to_be_bytes();
            let op = if write { 0x2A } else { 0x28 };
            self.command(&[op, 0, lba[0], lba[1], lba[2], lba[3], 0, count[0], count[1], 0], data)
        } else {
            let mut cb = [0u8; 16];
            cb[0] = if write { 0x8A } else { 0x88 };
            cb[2..10].copy_from_slice(&lba.to_be_bytes());
            cb[10..14].copy_from_slice(&count.to_be_bytes());
            self.command(&cb, data)
        }
    }

    /// Сколько секторов в одной команде.
    fn batch(&self) -> usize {
        let cap = WINDOW_CAP.load(core::sync::atomic::Ordering::Relaxed);
        let window = if cap == 0 { self.window } else { self.window.min(cap) };
        (window / self.sector_size as usize).max(1)
    }
}

/// `usbwin KIB` (hw-log17): the longest USB disk command in bytes, 0 = the
/// whole data window of the device (1 MiB on SuperSpeed, else 128 KiB).
/// `usbwin 128` gives the commands of before 24.11.
pub static WINDOW_CAP: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// `usbslow FIXED_US MBPS` (tests, hw-log17): a USB disk read command lasts
/// at least FIXED_US plus its bytes at MBPS (MB/s) - QEMU's disk answers at
/// once, a real one does not (the Netac SSD of hw-log17: ~0.15 ms per
/// command and ~250 MB/s). The device stays held meanwhile, as a real busy
/// disk. 0 0 = off (default).
pub static SLOW_US: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
pub static SLOW_MBPS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

fn pace(started: u64, bytes: usize) {
    use core::sync::atomic::Ordering::Relaxed;
    let (fixed, rate) = (SLOW_US.load(Relaxed), SLOW_MBPS.load(Relaxed));
    if fixed == 0 && rate == 0 {
        return;
    }
    let transfer = if rate == 0 { 0 } else { bytes as u64 * 1000 / rate };
    let deadline = started + fixed * 1000 + transfer;
    // A spin, not a sleep: QEMU's timers on a Windows host fire ~15 ms
    // late, which would make every command that long.
    while crate::time::uptime_ns() < deadline {
        core::hint::spin_loop();
    }
}

/// hw-log17: the data window is reached under the controllers' spin lock
/// (interrupts off); a 1 MiB command is copied in 128 KiB pieces, each under
/// its own short hold.
const COPY_PIECE: usize = 128 * 1024;

fn window_copy(
    handle: StorageHandle,
    len: usize,
    mut f: impl FnMut(&mut [u8], core::ops::Range<usize>),
) -> Result<(), Error> {
    let mut at = 0;
    while at < len {
        let end = len.min(at + COPY_PIECE);
        handle.with_buffers(|_, _, window| f(window, at..end)).ok_or(Error::Bulk(BulkError::Gone))?;
        at = end;
    }
    Ok(())
}

/// Направление фазы данных.
enum Direction<'a> {
    None,
    In(&'a mut [u8]),
    Out(&'a [u8]),
}

impl disk::BlockDevice for UsbDisk {
    fn sector_size(&self) -> u32 {
        self.sector_size
    }

    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        let sector = self.sector_size as usize;
        if buf.len() % sector != 0 {
            return Err(disk::Error::Unaligned);
        }
        if lba + (buf.len() / sector) as u64 > self.sectors {
            return Err(disk::Error::OutOfRange);
        }
        crate::sched::charge_disk(buf.len());
        let batch = self.batch();
        for (index, chunk) in buf.chunks_mut(batch * sector).enumerate() {
            let at = lba + (index * batch) as u64;
            let count = (chunk.len() / sector) as u32;
            let started = crate::time::uptime_ns();
            let bytes = chunk.len();
            self.rw(at, count, Direction::In(chunk)).map_err(|err| {
                kprintln!("  usb-storage : reading LBA {at}: {err}");
                disk::Error::Io
            })?;
            pace(started, bytes);
        }
        Ok(())
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> disk::Result<()> {
        let sector = self.sector_size as usize;
        if buf.len() % sector != 0 {
            return Err(disk::Error::Unaligned);
        }
        if lba + (buf.len() / sector) as u64 > self.sectors {
            return Err(disk::Error::OutOfRange);
        }
        crate::sched::charge_disk(buf.len());
        let batch = self.batch();
        for (index, chunk) in buf.chunks(batch * sector).enumerate() {
            let at = lba + (index * batch) as u64;
            let count = (chunk.len() / sector) as u32;
            self.rw(at, count, Direction::Out(chunk)).map_err(|err| {
                kprintln!("  usb-storage : writing LBA {at}: {err}");
                disk::Error::Io
            })?;
        }
        Ok(())
    }

    fn flush(&mut self) -> disk::Result<()> {
        // SYNCHRONIZE CACHE(10): кеш записи у флешек есть, хоть и не у всех.
        let _ = self.command(&[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0], Direction::None);
        Ok(())
    }
}
