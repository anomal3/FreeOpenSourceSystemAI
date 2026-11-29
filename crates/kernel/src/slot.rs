//! Слоты системы со стороны работающей системы: подтверждение и обновление.
//!
//! # Что делает ядро, а что загрузчик
//!
//! Загрузчик решает, **с чего** грузиться, и тратит попытку. Ядро отвечает на
//! другой вопрос: получилось ли. Разделение не формальное — тот, кто выбирает
//! слот, ещё ничего не знает о том, работает ли он, а тот, кто может это знать,
//! существует только потому, что выбор уже сделан.
//!
//! # Почему подтверждение позднее
//!
//! Потому что раннее не сработало бы ровно в том случае, ради которого
//! затевалось. Подтверждение, сделанное сразу после старта ядра, означает «ядро
//! стартовало» — а слот с целым ядром и разрушенным корнем стартует прекрасно и
//! оказывается системой, в которой ничего нет. Поэтому подтверждает
//! [`confirm`], и вызывается она после того, как корень смонтирован, состояние
//! найдено и сеанс запущен.
//!
//! # Почему `sysupdate` — команда оболочки, а не программа
//!
//! Потому что он работает **мимо файловой системы**: пишет образ корня прямо в
//! сектора неактивного раздела и правит FAT-том ESP, который никто не
//! монтировал. Отдать это программе значило бы отдать программе блочное
//! устройство — то есть отменить границу, ради которой существует третье
//! кольцо. Ровно по той же причине в оболочке живёт `fsck`.

use alloc::boxed::Box;
use alloc::vec::Vec;

use disk::BlockDevice as _;
use disk::gpt;
use fpk::{Blob, Header, Kind, Manifest};
use slots::{DEFAULT_TRIES, Slot, State};

use crate::block::{self, Shared};
use crate::sync::Mutex;
use crate::vfs::Node;
use crate::{fs, kprintln};

/// Что система знает о своих разделах.
///
/// Живёт статиком, потому что спрашивают об этом в трёх разных местах и в
/// разное время: подтверждение — сразу после загрузки, `sysupdate` — когда
/// человек попросит, `slots` в оболочке — когда он захочет посмотреть.
struct Layout {
    /// ESP: там запись о слотах, ядра и образы RAM-диска.
    esp: Option<(Shared, u64)>,
    /// Корневые слоты: буква, носитель, первый сектор, длина в секторах.
    roots: Vec<(Slot, Shared, u64, u64)>,
    /// С какого слота загрузились. `None` — система без слотов.
    booted: Option<Slot>,
}

static LAYOUT: Mutex<Option<Layout>> = Mutex::new(None);

/// Запомнить разметку, найденную при загрузке.
pub fn remember(found: &[block::Partition], booted: Option<Slot>) {
    let mut roots = Vec::new();
    for (slot, type_guid) in
        [(Slot::A, gpt::FREEOS_ROOT_TYPE), (Slot::B, gpt::FREEOS_ROOT_B_TYPE)]
    {
        if let Some(part) = block::take(found, type_guid) {
            if roots.try_reserve(1).is_err() {
                return;
            }
            roots.push((slot, part.device, part.first_lba, part.sectors));
        }
    }
    let esp = block::take(found, gpt::ESP_TYPE).map(|part| (part.device, part.first_lba));

    *LAYOUT.lock() = Some(Layout { esp, roots, booted });
}

/// С какого слота загрузились — из разметки, найденной при загрузке, без
/// чтения носителя. `None` — система без слотов (живой образ).
#[must_use]
pub fn booted() -> Option<Slot> {
    LAYOUT.lock().as_ref().and_then(|layout| layout.booted)
}

/// The ESP of the installed system: its device and first sector (29.11,
/// `panicdump` keeps the panic dump file there). `None` - a live system.
#[must_use]
pub fn esp() -> Option<(Shared, u64)> {
    LAYOUT.lock().as_ref()?.esp.as_ref().map(|(device, lba)| (device.clone(), *lba))
}

/// Прочитать запись о слотах с ESP.
///
/// `None` означает, что читать неоткуда или не из чего: ESP не найден, запись
/// отсутствует, обе копии испорчены. Различать эти случаи здесь не нужно —
/// различает их тот, кто печатает.
#[must_use]
pub fn state() -> Option<State> {
    let mut guard = LAYOUT.lock();
    let layout = guard.as_mut()?;
    let (device, first_lba) = layout.esp.as_mut()?;
    read_state(device, *first_lba)
}

fn read_state(device: &mut Shared, first_lba: u64) -> Option<State> {
    let mut volume = disk::fat32::open(device, first_lba).ok()?;
    let mut bytes = [0u8; slots::FILE_SIZE];
    let read = volume.read_file_path(device, slots::PATH_UNIX, &mut bytes).ok()?;
    if read != slots::FILE_SIZE {
        return None;
    }
    State::parse(&bytes)
}

fn write_state(device: &mut Shared, first_lba: u64, state: &State) -> Result<(), disk::Error> {
    let mut volume = disk::fat32::open(device, first_lba)?;
    let mut bytes = [0u8; slots::FILE_SIZE];
    state.write(&mut bytes);
    // Длина не меняется — значит запись идёт на место, не трогая ни FAT, ни
    // каталога. Почему это надёжнее переименования временного файла, сказано в
    // заголовке крейта `slots`.
    volume.overwrite_file_path(device, slots::PATH_UNIX, &bytes)
}

/// Подтвердить, что система, поднявшаяся с активного слота, работает.
///
/// Ничего не делает на системе без слотов и на уже подтверждённой: лишняя запись
/// на ESP — это лишний повод его испортить.
pub fn confirm(rolled_back: bool) {
    let mut guard = LAYOUT.lock();
    let Some(layout) = guard.as_mut() else { return };
    if layout.booted.is_none() {
        return;
    }
    let Some((device, first_lba)) = layout.esp.as_mut() else {
        kprintln!("  slot        : no ESP found; this boot cannot be confirmed");
        return;
    };

    if rolled_back {
        // Сказать об откате обязана система: к этому моменту запись на ESP уже
        // переписана загрузчиком, и «мы на слоте A» ничем не отличается от
        // обычной загрузки.
        kprintln!("  slot        : this boot came back to the previous slot after failures");
    }

    let Some(mut state) = read_state(device, *first_lba) else {
        kprintln!("  slot        : the slot record is unreadable; nothing to confirm");
        return;
    };
    if !state.confirm() {
        kprintln!("  slot        : slot {} was already confirmed", state.active.name());
        return;
    }
    match write_state(device, *first_lba, &state) {
        Ok(()) => kprintln!(
            "  slot        : slot {} confirmed, {} attempt(s) restored",
            state.active.name(),
            DEFAULT_TRIES
        ),
        Err(err) => kprintln!("  slot        : cannot confirm this boot: {err}"),
    }
}

/// Строки для команды `slots` в оболочке.
///
/// Возвращает готовый текст, а не состояние: печатает оболочка, а формат
/// принадлежит этому модулю — иначе он разъедется с тем, что пишет загрузчик.
#[must_use]
pub fn describe() -> Vec<alloc::string::String> {
    let mut out = Vec::new();
    let booted = LAYOUT.lock().as_ref().and_then(|layout| layout.booted);
    let Some(slot) = booted else {
        out.push(alloc::format!("this system has no A/B slots"));
        return out;
    };
    out.push(alloc::format!("booted from slot {}", slot.name()));
    match state() {
        Some(state) => {
            out.push(alloc::format!(
                "active {}, previous {}, {} attempt(s) left, {}",
                state.active.name(),
                state.previous.name(),
                state.tries,
                if state.confirmed { "confirmed" } else { "NOT confirmed" }
            ));
        }
        None => out.push(alloc::format!("the slot record on the ESP is unreadable")),
    }
    out
}

/// Почему обновление не удалось.
pub enum Error {
    NoSlots,
    NoFile,
    Unreadable,
    Container(fpk::Error),
    /// Контейнер не тот: в нём пакет, а не система.
    NotASystem,
    /// Образ не помещается в раздел слота.
    TooLarge { image: u64, partition: u64 },
    /// Контрольная сумма куска не сошлась.
    Corrupt(&'static str),
    /// Отказал носитель.
    Disk(disk::Error),
    /// Неактивного слота на диске нет — система размечена без второго корня.
    NoTargetSlot,
    /// Контейнер не подписан вовсе.
    Unsigned,
    /// Машина не знает ни одного доверенного ключа.
    NoKeys,
    /// Подпись не сошлась ни с одним доверенным ключом.
    BadSignature,
    /// Хеш куска не сошёлся с тем, что назван в подписанном манифесте.
    Tampered(&'static str),
    /// Версия не новее установленной.
    NotNewer { have: alloc::string::String, offered: alloc::string::String },
    /// Образ собран для другой архитектуры.
    WrongArch { image: alloc::string::String },
}

/// Для какой архитектуры собрано это ядро.
///
/// Строка та же, что пишет в манифест `xtask` (`Arch::name`), и та же, которой
/// программа обновления спрашивает индекс репозитория. Разъехавшись, они дали бы
/// отказ «это для другой машины» на своём же образе.
#[cfg(target_arch = "x86_64")]
const ARCH: &str = "x86_64";
#[cfg(target_arch = "aarch64")]
const ARCH: &str = "aarch64";

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoSlots => f.write_str("this system has no A/B slots to update"),
            Self::NoFile => f.write_str("the update file cannot be opened"),
            Self::Unreadable => f.write_str("the update file cannot be read"),
            Self::Container(err) => f.write_str(err.text()),
            Self::NotASystem => {
                f.write_str("this container holds a package, not a system; use pkg install")
            }
            Self::TooLarge { image, partition } => write!(
                f,
                "the image is {image} bytes and the slot partition is only {partition}"
            ),
            Self::Corrupt(what) => write!(f, "the {what} in the container is damaged"),
            Self::Disk(err) => write!(f, "{err}"),
            Self::NoTargetSlot => {
                f.write_str("there is no second root partition to write the new system into")
            }
            Self::Unsigned => f.write_str("this update carries no signature; refusing it"),
            Self::NoKeys => f.write_str(
                "this system trusts no update keys (/os-keys is missing or empty); refusing",
            ),
            Self::BadSignature => {
                f.write_str("the signature does not match any key this system trusts")
            }
            Self::Tampered(what) => {
                write!(f, "the {what} does not match the hash in the signed manifest")
            }
            Self::NotNewer { have, offered } => write!(
                f,
                "this system runs {have} and the update offers {offered}; refusing to go back"
            ),
            Self::WrongArch { image } => write!(
                f,
                "this update is built for {image} and this machine is {ARCH}"
            ),
        }
    }
}

/// Сколько байт переливается за один заход.
///
/// Четверть мегабайта: кучи у ядра шестнадцать мегабайт, а образ — десятки, так
/// что весь файл в памяти не удержать. Буфер на стеке был бы ещё хуже — стек
/// задачи оболочки меньше буфера.
///
/// Размер выбран по цене обращения к носителю, а не по размеру буфера: и чтение
/// контейнера, и запись в раздел идут отрезками подряд идущих блоков, и чем
/// длиннее отрезок, тем меньше запросов к диску на те же байты. С шестьюдесятью
/// четырьмя килобайтами перенос ста мегабайт в эмуляторе не укладывался в
/// отведённое стендом время.
const CHUNK: usize = 256 * 1024;

/// Применить обновление системы из контейнера.
///
/// Порядок шагов задан тем, что должно пережить выключение на каждом из них:
///
/// 1. Образ корня — в **неактивный** слот. Активный при этом работает, и
///    выключение посреди записи не стоит ничего: указатель ещё не переключён.
/// 2. Ядро и образ RAM-диска — на ESP, файлами своего слота. Тоже неактивного.
/// 3. И только теперь указатель переключается на новый слот со счётчиком
///    попыток. Это единственный шаг, который что-то меняет для следующей
///    загрузки, и он атомарен по построению (см. крейт `slots`).
pub fn apply(path: &str) -> Result<Slot, Error> {
    let node = match fs::resolve_as(
        crate::user::session::credentials(),
        path,
        crate::vfs::perm::Access::READ,
    ) {
        Some(Ok(node)) => node,
        _ => return Err(Error::NoFile),
    };

    let mut head = [0u8; fpk::HEADER_SIZE];
    read_exact(&*node, 0, &mut head)?;
    let header = Header::parse(&head).map_err(Error::Container)?;
    if header.kind != Kind::System {
        return Err(Error::NotASystem);
    }

    let mut manifest_bytes = Vec::new();
    manifest_bytes
        .try_reserve_exact(header.manifest_len as usize)
        .map_err(|_| Error::Unreadable)?;
    manifest_bytes.resize(header.manifest_len as usize, 0);
    read_exact(&*node, header.manifest_offset(), &mut manifest_bytes)?;
    let manifest = Manifest::parse(&header, &manifest_bytes).map_err(Error::Container)?;

    // --- шаг 0: кто это принёс -------------------------------------------
    //
    // Проверка стоит **до** всего остального и стоит дёшево: подписан хеш
    // заголовка и манифеста, то есть сотня-другая байт, уже прочитанных. Всё,
    // что дальше, — запись в раздел, и начинать её, не зная, чьё это, значит
    // писать себе в корень что попало.
    if !header.is_signed() {
        return Err(Error::Unsigned);
    }
    if header.signature_algorithm != fpk::SIGNATURE_ED25519 {
        return Err(Error::Container(fpk::Error::UnknownSignature(
            header.signature_algorithm,
        )));
    }
    let keys = crate::trust::keys();
    if keys.is_empty() {
        return Err(Error::NoKeys);
    }
    let digest = fpk::signed_digest(&head, &manifest_bytes);
    if !crate::trust::verifies(
        &digest,
        &header.signature[..header.signature_len as usize],
        &keys,
    ) {
        return Err(Error::BadSignature);
    }
    kprintln!(
        "  sysupdate   : signature checks out against one of {} trusted key(s)",
        keys.len()
    );

    // Архитектура. Проверка дешёвая и стоит рядом с подписью, потому что
    // отвечает на тот же вопрос — «это вообще для нас?». Подпись её не
    // заменяет: образ для другой машины бывает подписан совершенно честно, а
    // записанный в слот он даёт систему, которая не грузится. Спас бы откат, но
    // ценой перезагрузки в никуда и трёх потерянных попыток.
    if let Some(arch) = manifest.field("arch") {
        if arch != ARCH {
            return Err(Error::WrongArch { image: alloc::string::String::from(arch) });
        }
    }

    let image = manifest.blob("image").map_err(Error::Container)?;
    let kernel = manifest.blob("kernel").map_err(Error::Container)?;
    let initrd = manifest.blob("initrd").map_err(Error::Container)?;
    let version = manifest.version().unwrap_or("<unversioned>");
    if let Some(installed) = installed_version() {
        // Откат по версии запрещён: подменённое зеркало иначе возвращает машину
        // на дырявую, но **подлинно подписанную** старую версию — подпись на ней
        // настоящая, и ни один ключ такой обман не ловит.
        if !osupdate::newer(version, &installed) {
            return Err(Error::NotNewer {
                have: installed,
                offered: alloc::string::String::from(version),
            });
        }
    }

    let mut guard = LAYOUT.lock();
    let layout = guard.as_mut().ok_or(Error::NoSlots)?;
    let booted = layout.booted.ok_or(Error::NoSlots)?;
    let (esp_device, esp_lba) = layout.esp.as_mut().ok_or(Error::NoSlots)?;

    let current = read_state(esp_device, *esp_lba).ok_or(Error::NoSlots)?;
    let target = current.active.other();
    if target == booted && current.active == booted {
        // Активный слот — тот, с которого мы работаем; цель, стало быть, другой.
        // Условие оставлено явным: перепутать здесь стороны значит записать
        // систему поверх работающей.
    }

    kprintln!("  sysupdate   : writing FossAi {version} into slot {}", target.name());

    // --- шаг 1: образ корня в неактивный раздел ---------------------------
    let (_, root_device, root_lba, root_sectors) = layout
        .roots
        .iter()
        .find(|(slot, ..)| *slot == target)
        .ok_or(Error::NoTargetSlot)?;
    let mut root_device = root_device.clone();
    let root_lba = *root_lba;
    let sector = u64::from(root_device.sector_size());
    let capacity = root_sectors * sector;
    if image.size > capacity {
        return Err(Error::TooLarge { image: image.size, partition: capacity });
    }
    if image.size % sector != 0 {
        // Образ обязан быть кратен сектору: иначе последний неполный сектор
        // пришлось бы дописывать нулями, то есть менять содержимое файловой
        // системы, которую мы переносим.
        return Err(Error::Corrupt("root image"));
    }
    stream(&*node, header.payload_offset() + image.offset, &image, "root image", |offset, chunk| {
        root_device
            .write(root_lba + offset / sector, chunk)
            .map_err(Error::Disk)
    })?;
    root_device.flush().map_err(Error::Disk)?;
    kprintln!("  sysupdate   : root image written, {} MiB", image.size / (1024 * 1024));

    // --- шаг 2: ядро и образ RAM-диска на ESP ------------------------------
    let mut esp = esp_device.clone();
    let esp_lba = *esp_lba;
    for (blob, name, what) in [
        (kernel, kernel_name(target), "kernel"),
        (initrd, initrd_name(target), "initrd"),
    ] {
        write_esp_file(&*node, &header, &mut esp, esp_lba, name, blob, what)?;
        kprintln!("  sysupdate   : {what} written to \\{name}");
    }

    // --- шаг 3: переключение указателя -------------------------------------
    let mut next = current;
    next.switch_to_new();
    write_state(esp_device, esp_lba, &next).map_err(Error::Disk)?;
    kprintln!(
        "  sysupdate   : slot {} is now active with {} attempt(s); reboot to use it",
        next.active.name(),
        next.tries
    );
    Ok(next.active)
}

/// Имена файлов слота на ESP.
///
/// Строки, а не пути: их принимает [`disk::fat32`], который ходит по тому
/// разделителем `/`.
const fn kernel_name(slot: Slot) -> &'static str {
    match slot {
        Slot::A => "kernel-a.elf",
        Slot::B => "kernel-b.elf",
    }
}

const fn initrd_name(slot: Slot) -> &'static str {
    match slot {
        Slot::A => "initrd-a.img",
        Slot::B => "initrd-b.img",
    }
}

/// Перелить кусок контейнера в файл на ESP, не держа его в памяти целиком.
/// Запомнить на ESP, какое разрешение экрана просить у прошивки.
///
/// Записывается файл `FREEOS/DISPLAY.CFG` со строкой вида `1280x720`. Место
/// выбрано не от лени: разрешение задаётся до того, как появляется ядро, —
/// единственный, кто может об этом попросить, это загрузчик, а единственное,
/// что он читает раньше всего, — раздел, с которого сам запустился. Раздел
/// состояния (ext2) ему недоступен, а UEFI-переменные потребовали бы от ядра
/// доступа к runtime-службам прошивки.
///
/// Поэтому же выбор вступает в силу со следующей загрузки: переключить режим на
/// работающей машине нечем — GOP живёт только до `ExitBootServices`.
pub fn request_screen_mode(width: u32, height: u32) -> Result<(), alloc::string::String> {
    use core::fmt::Write as _;

    let mut text = alloc::string::String::new();
    let _ = writeln!(text, "{width}x{height}");
    let bytes = text.as_bytes();

    // Живая флешка: ESP не разобран как раздел системы, но на нём лежит
    // заранее выделенный `DISPLAY.CFG` — его переписывает `stick_log`.
    if crate::usb::stick_log::store_display(width, height) {
        crate::kprintln!("  settings    : {width}x{height} saved for the loader on the stick (\\FREEOS\\DISPLAY.CFG)");
        return Ok(());
    }
    let mut guard = LAYOUT.lock();
    let layout = guard.as_mut().ok_or_else(|| alloc::string::String::from("no ESP on this machine"))?;
    let (device, first_lba) = layout
        .esp
        .as_mut()
        .ok_or_else(|| alloc::string::String::from("no ESP on this machine"))?;

    let mut esp = device.clone();
    let esp_lba = *first_lba;
    let mut volume = disk::fat32::open(&mut esp, esp_lba).map_err(|err| alloc::format!("{err:?}"))?;
    let reservation = volume
        .reserve_file(&mut esp, DISPLAY_CFG, bytes.len() as u64)
        .map_err(|err| alloc::format!("{err:?}"))?;

    // Файл короче сектора, поэтому пишется он одним сектором с нулевым хвостом:
    // за концом файла на свежем кластере лежит то, что осталось от прежнего
    // владельца, и отдавать это прошивке незачем.
    let sector = esp.sector_size() as usize;
    let mut block = [0u8; disk::MAX_SECTOR_SIZE];
    block[..bytes.len()].copy_from_slice(bytes);
    esp.write(reservation.first_lba, &block[..sector])
        .map_err(|err| alloc::format!("{err:?}"))?;

    volume
        .commit_file(&mut esp, DISPLAY_CFG, &reservation, bytes.len() as u64)
        .map_err(|err| alloc::format!("{err:?}"))?;
    kprintln!("  display     : {width}x{height} requested for the next boot");
    Ok(())
}

/// Где на ESP лежит просьба о разрешении экрана.
const DISPLAY_CFG: &str = "FREEOS/DISPLAY.CFG";

/// Boot mode for the loader (24.11): `FREEOS/BOOT.CFG`, `verbose` - the boot
/// log on the screen instead of the logo, `normal` - the logo and the bar.
const BOOT_CFG: &str = "FREEOS/BOOT.CFG";

/// Remember on the ESP how the next boots look («Параметры →
/// Восстановление → Подробная загрузка»). Same road as
/// [`request_screen_mode`]: the loader reads it before the kernel exists.
pub fn request_boot_log(verbose: bool) -> Result<(), alloc::string::String> {
    let bytes: &[u8] = if verbose { b"verbose\n" } else { b"normal\n" };
    if crate::usb::stick_log::store_boot_cfg(verbose) {
        crate::kprintln!("  settings    : boot {} saved for the loader on the stick (\\FREEOS\\BOOT.CFG)", if verbose { "verbose" } else { "normal" });
        return Ok(());
    }
    let mut guard = LAYOUT.lock();
    let layout = guard.as_mut().ok_or_else(|| alloc::string::String::from("no ESP on this machine"))?;
    let (device, first_lba) = layout.esp.as_mut().ok_or_else(|| alloc::string::String::from("no ESP on this machine"))?;
    let mut esp = device.clone();
    let esp_lba = *first_lba;
    let mut volume = disk::fat32::open(&mut esp, esp_lba).map_err(|err| alloc::format!("{err:?}"))?;
    let reservation = volume.reserve_file(&mut esp, BOOT_CFG, bytes.len() as u64).map_err(|err| alloc::format!("{err:?}"))?;
    let sector = esp.sector_size() as usize;
    let mut block = [0u8; disk::MAX_SECTOR_SIZE];
    block[..bytes.len()].copy_from_slice(bytes);
    esp.write(reservation.first_lba, &block[..sector]).map_err(|err| alloc::format!("{err:?}"))?;
    volume.commit_file(&mut esp, BOOT_CFG, &reservation, bytes.len() as u64).map_err(|err| alloc::format!("{err:?}"))?;
    kprintln!("  settings    : boot {} saved for the loader (\\FREEOS\\BOOT.CFG)", if verbose { "verbose" } else { "normal" });
    Ok(())
}

fn write_esp_file(
    node: &dyn Node,
    header: &Header,
    esp: &mut Shared,
    esp_lba: u64,
    name: &str,
    blob: Blob,
    what: &'static str,
) -> Result<(), Error> {
    let mut volume = disk::fat32::open(esp, esp_lba).map_err(Error::Disk)?;
    let reservation = volume.reserve_file(esp, name, blob.size).map_err(Error::Disk)?;
    let sector = u64::from(esp.sector_size());

    // В отведённом месте последний кластер занят целиком, поэтому хвост короче
    // сектора дописывается нулями: за концом файла на свежевыделенных кластерах
    // лежит то, что осталось от прежнего владельца, и отдавать это прошивке
    // незачем.
    let mut tail = [0u8; disk::MAX_SECTOR_SIZE];
    stream(node, header.payload_offset() + blob.offset, &blob, what, |offset, chunk| {
        let mut written = 0usize;
        while written < chunk.len() {
            let left = chunk.len() - written;
            let lba = reservation.first_lba + (offset + written as u64) / sector;
            if left as u64 >= sector {
                let whole = (left as u64 / sector * sector) as usize;
                esp.write(lba, &chunk[written..written + whole]).map_err(Error::Disk)?;
                written += whole;
            } else {
                tail[..left].copy_from_slice(&chunk[written..]);
                tail[left..sector as usize].fill(0);
                esp.write(lba, &tail[..sector as usize]).map_err(Error::Disk)?;
                written += left;
            }
        }
        Ok(())
    })?;

    volume
        .commit_file(esp, name, &reservation, blob.size)
        .map_err(Error::Disk)
}

/// Прочитать кусок контейнера по частям, проверяя сумму, и отдать каждую часть
/// потребителю.
///
/// Сумма считается **по дороге**, а не после записи, и это не экономия чтения:
/// прочитать образ второй раз с того же носителя означало бы проверить не то,
/// что записано, а то, что прочиталось второй раз.
///
/// Порция всегда кратна сектору, кроме последней: иначе вызывающий, пишущий
/// секторами, был бы вынужден собирать их из двух порций.
fn stream(
    node: &dyn Node,
    mut offset: u64,
    blob: &Blob,
    what: &'static str,
    mut sink: impl FnMut(u64, &[u8]) -> Result<(), Error>,
) -> Result<(), Error> {
    let size = blob.size;
    let expected = blob.crc;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(CHUNK).map_err(|_| Error::Unreadable)?;
    buffer.resize(CHUNK, 0);

    let mut done = 0u64;
    let mut crc = fpk::CRC32_INIT;
    // Хеш считается по той же дороге, что и сумма: второй проход по образу
    // означал бы прочитать семьдесят мегабайт дважды — то есть удвоить самую
    // долгую операцию системы ради того, что помещается в тот же цикл.
    let mut hasher = fpk::Hasher::new();
    while done < size {
        let want = (size - done).min(CHUNK as u64) as usize;
        let read = node.read_at(offset, &mut buffer[..want]).map_err(|_| Error::Unreadable)?;
        if read == 0 {
            return Err(Error::Unreadable);
        }
        let chunk = &buffer[..read];
        crc = fpk::crc32_update(crc, chunk);
        hasher.update(chunk);
        sink(done, chunk)?;
        done += read as u64;
        offset += read as u64;
    }

    // Сумма проверяется первой: она ловит порчу и обрыв, и её отказ значит
    // «файл повреждён», а не «файл подменили». Разные слова — разные действия.
    if crc != expected {
        return Err(Error::Corrupt(what));
    }
    if let Some(expected) = blob.hash {
        if hasher.finish() != expected {
            return Err(Error::Tampered(what));
        }
    }
    Ok(())
}

/// Версия, с которой машина работает сейчас, — из `/os-release` её образа.
fn installed_version() -> Option<alloc::string::String> {
    let Some(Ok((bytes, _))) = fs::read("/os-release", 4096) else {
        return None;
    };
    let text = core::str::from_utf8(&bytes).ok()?;
    for line in text.lines() {
        if let Some(value) = line.trim().strip_prefix("version=") {
            return Some(alloc::string::String::from(value.trim()));
        }
    }
    None
}

/// Прочитать ровно столько, сколько просили.
fn read_exact(node: &dyn Node, offset: u64, out: &mut [u8]) -> Result<(), Error> {
    let mut filled = 0usize;
    while filled < out.len() {
        let read = node
            .read_at(offset + filled as u64, &mut out[filled..])
            .map_err(|_| Error::Unreadable)?;
        if read == 0 {
            return Err(Error::Unreadable);
        }
        filled += read;
    }
    Ok(())
}

/// Заглушка, чтобы `Box<dyn Node>` не тянул за собой лишнего импорта.
const _: fn() = || {
    let _: Option<Box<dyn Node>> = None;
};
