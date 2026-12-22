//! Сборка настоящего загрузочного образа: GPT + FAT32 ESP.
//!
//! До Phase 8 запуск обходился драйвером VVFAT в QEMU: каталог хоста
//! подключался как FAT-раздел, и никакого образа не существовало вовсе. Для
//! цикла «поправил — запустил» это по-прежнему лучший вариант и остаётся
//! умолчанием, но проверить на нём нечего: ни таблицы разделов, ни
//! выравнивания, ни того, читает ли прошивка **нашу** файловую систему, — VVFAT
//! подставляет свою.
//!
//! Здесь образ собирается целиком в памяти теми же процедурами, которыми
//! установщик размечает настоящий диск (крейт `disk`), и сбрасывается на диск
//! одним куском. Это не просто удобство: любая ошибка в разметке всплывает
//! здесь, на хосте, где есть отладчик и `cargo test`, а не внутри UEFI-
//! приложения на живой машине.
//!
//! # Воспроизводимость
//!
//! Одно и то же содержимое даёт побайтово одинаковый образ. Для этого метки
//! времени фиксированы (эпоха FAT), а GUID диска и раздела выводятся из хеша
//! полезной нагрузки, а не из часов. Смысл тот же, что у слепка `initrd`:
//! «образ изменился» должно означать «изменилось содержимое», иначе признак
//! бесполезен.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use disk::gpt::{self, PartitionSpec};
use disk::guid::Guid;
use disk::{DEFAULT_SECTOR_SIZE as SECTOR_SIZE, MemDisk, fat32, iso9660};

use crate::arch::{self, Arch, Component};
use crate::build::Built;
use crate::paths;
use crate::util;
use crate::version;

/// Что за образ собирается.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Готовая система: прошивка запускает загрузчик, тот поднимает ядро.
    System,
    /// Установочный носитель: прошивка запускает установщик, а система лежит
    /// рядом полезной нагрузкой.
    Installer,
    /// The single release ISO (07.12): the installer app starts first and asks
    /// whether to run the system from the medium or to install it; the live
    /// loader waits on the ESP as `EFI/FOSSAI/LIVE.EFI`, the kernel, the initrd
    /// and every package live once in the ISO 9660 tree. ISO only.
    Release,
}

impl Kind {
    /// Часть имени файла образа.
    const fn slug(self) -> &'static str {
        match self {
            Kind::System => "FossAi",
            Kind::Installer => "FossAi-Installer",
            Kind::Release => "FossAi",
        }
    }

    /// Part of the name of the ISO: `FossAi_<ver>_<arch>_release.iso` is the
    /// single release ISO, the old two-ISO builds (`cargo xtask iso --installer`)
    /// keep names of their own so that they never replace it.
    const fn iso_slug(self) -> &'static str {
        match self {
            Kind::System => "FossAi-Live",
            Kind::Installer => "FossAi-Installer",
            Kind::Release => "FossAi",
        }
    }

    /// Метка тома ESP.
    const fn label(self) -> &'static str {
        match self {
            Kind::System => "FREEOS ESP",
            Kind::Installer => "FREEOS INST",
            Kind::Release => "FREEOS REL",
        }
    }
}

/// Метка загрузочного тома ISO — то, чем носитель подписан для человека,
/// открывшего его файловым менеджером хоста.
///
/// Версия в ней ровно затем же, зачем и в имени файла: подключённый в
/// гипервизоре образ имени файла уже не показывает, а метку — показывает.
/// В одиннадцать байт метки FAT32 `FREEOS 0.1` помещается; более длинную
/// запись форматирование обрежет само, и это не потеря — рядом лежит
/// `README.TXT`, где версия написана целиком.
fn volume_label() -> String {
    format!("FREEOS {}", crate::version::VERSION)
}

/// Ревизия способа сборки образа; входит в слепок.
///
/// Слепок отслеживает содержимое, но не код этого модуля: правка геометрии
/// меняет байты образа, не меняя ни одного входного файла, и без явного
/// признака устаревший образ так и остался бы лежать в `build/`.
const FORMAT_REVISION: u32 = 1;

/// Запас на ESP сверх полезной нагрузки.
///
/// Четверть плюс 16 МиБ — не подобранное число, а ответ на два разных расхода.
/// Доля покрывает потери на хвостах кластеров и записи каталогов, слагаемое —
/// служебные структуры самого тома (две копии таблицы FAT на 64-мегабайтном
/// томе занимают около мегабайта) и место, чтобы на ESP можно было что-то
/// дописать, не пересобирая образ.
const SLACK_NUMERATOR: u64 = 1;
const SLACK_DENOMINATOR: u64 = 4;
const SLACK_FIXED: u64 = 16 * 1024 * 1024;

/// Наименьший разумный размер ESP.
///
/// Ниже 34 МиБ том вообще не может быть FAT32 (нужно 65525 кластеров), и
/// упираться в эту границу незачем: 64 МиБ дают запас и на кластер крупнее
/// сектора.
const MIN_ESP_BYTES: u64 = 64 * 1024 * 1024;

/// Свободное место в начале и в конце образа под GPT.
///
/// В начале мегабайт — это выравнивание первого раздела (см.
/// `gpt::ALIGNMENT_SECTORS`), в конце столько же — резервная копия таблицы плюс
/// запас, чтобы образ имел круглый размер.
const GPT_MARGIN_BYTES: u64 = 1024 * 1024;

/// Один файл, попадающий на ESP.
struct Payload {
    /// Путь внутри тома, разделитель — `/`.
    path: String,
    data: Vec<u8>,
    /// Откуда файл взят — только для сообщений пользователю.
    source: PathBuf,
}

/// Size in MiB of the synthetic `FREEOS/PKG/BIGTEST.FPK` that the installer
/// ISO carries (0 = none): the `iso-installer-big` scenario sets it to prove
/// that reads far beyond the firmware's 128 MiB El Torito window work.
pub static ISO_BIGTEST_MIB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Size in MiB of the incompressible twin `FREEOS/PKG/BIGRAND.FPK` (stage 3).
pub const ISO_BIGRAND_MIB: usize = 64;

/// The synthetic compressible file: every 8-byte word holds its own offset (a
/// misplaced, short or wrongly decoded read cannot pass for the right data),
/// and the zero high bytes make it compress to roughly a half.
#[must_use]
pub fn bigtest_data(mib: usize) -> Vec<u8> {
    let mut data = vec![0u8; mib * 1024 * 1024];
    for (index, word) in data.chunks_exact_mut(8).enumerate() {
        word.copy_from_slice(&(index as u64 * 8).to_le_bytes());
    }
    data
}

/// The synthetic incompressible file: xorshift noise (deflate gains nothing,
/// the chunks must come out stored).
#[must_use]
pub fn bigrand_data(mib: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut data = vec![0u8; mib * 1024 * 1024];
    for word in data.chunks_exact_mut(8) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        word.copy_from_slice(&state.to_le_bytes());
    }
    data
}

/// Hash printed by the builder and checked by the harness on the target disk.
#[must_use]
pub fn payload_hash(data: &[u8]) -> u64 {
    fnv1a64(data)
}

/// How the heavy payload of an ISO is packed (stage 3). `None` = stored as
/// plain files, `Some(level)` = `.FZC` containers made with deflate `level`.
///
/// Compression is the default for every build: measured on the PC (Ryzen 7
/// 9700X, 16 threads, level 9) the chunks go through at ~200 MB/s, so a 350 MiB
/// package takes under 2 s and a 5 GiB release set about half a minute (about
/// two minutes on 4 cores). `FOSSAI_ISO_STORE=1` stores the packages plain for
/// the fastest iterations; `FOSSAI_ISO_LEVEL` picks the deflate level (1-10,
/// default 9).
fn iso_pack(_release: bool) -> Option<u8> {
    if std::env::var("FOSSAI_ISO_STORE").is_ok_and(|value| value == "1") {
        return None;
    }
    Some(std::env::var("FOSSAI_ISO_LEVEL").ok().and_then(|v| v.parse().ok()).unwrap_or(9u8).clamp(1, 10))
}

/// Does this tree file go into an `.FZC` container? Packages of 64 KiB and
/// more; tiny ones stay plain.
fn packable(file: &Payload) -> bool {
    file.path.starts_with("FREEOS/PKG/") && file.path.ends_with(".FPK") && file.data.len() >= 64 * 1024
}

/// Cut `data` into chunks and deflate them on all cores.
pub(crate) fn compress_parallel(data: &[u8], level: u8) -> Vec<u8> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let chunk = fzc::DEFAULT_CHUNK as usize;
    let count = data.len().div_ceil(chunk);
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(count.max(1));
    let mut parts: Vec<Vec<(usize, fzc::EncodedChunk)>> = Vec::new();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= count {
                            break;
                        }
                        let from = index * chunk;
                        done.push((index, fzc::encode_chunk(&data[from..(from + chunk).min(data.len())], level)));
                    }
                    done
                })
            })
            .collect();
        for handle in handles {
            parts.push(handle.join().expect("compression thread"));
        }
    });
    let mut all: Vec<(usize, fzc::EncodedChunk)> = parts.into_iter().flatten().collect();
    all.sort_by_key(|(index, _)| *index);
    let chunks: Vec<fzc::EncodedChunk> = all.into_iter().map(|(_, c)| c).collect();
    fzc::assemble(data.len() as u64, fzc::DEFAULT_CHUNK, &chunks)
}

/// Собирает образ, если он устарел, и возвращает путь к нему.
pub fn build(built: &Built, kind: Kind) -> Result<PathBuf> {
    build_with_key(built, kind, None)
}

/// То же, с ключом SSH для входа в живую систему (фаза 68o): файл `.pub`
/// ложится в `\FREEOS\SSHKEYS`. Такой образ — личный, для своей флешки:
/// в выпуск ключ не должен попасть никогда.
pub fn build_with_key(built: &Built, kind: Kind, live_key: Option<&Path>) -> Result<PathBuf> {
    let arch = built.arch;
    let mut payload = collect(built, kind)?;
    // Раздел состояния — ext2 (`FOSSAI_STATE_FS=ext2`, откат; умолчание с
    // 02.11 — btrfs): метка для установщика. Входит в слепок — смена выбора
    // пересобирает образ.
    if kind == Kind::Installer && crate::statefs::ext2_requested() {
        payload.push(Payload {
            path: format!("FREEOS/{}", crate::statefs::STATE_EXT2_MARK),
            data: b"state ext2\n".to_vec(),
            source: PathBuf::from("(FOSSAI_STATE_FS=ext2)"),
        });
        say!("образ: раздел состояния будет ext2 (FOSSAI_STATE_FS=ext2)");
    }
    // Прежняя разметка для проверки «Освободить место, занятое системой».
    if kind == Kind::Installer && crate::statefs::old_slots_requested() {
        payload.push(Payload {
            path: format!("FREEOS/{}", crate::statefs::OLD_SLOTS_MARK),
            data: b"slots a third of the disk each\n".to_vec(),
            source: PathBuf::from("(FOSSAI_OLD_SLOTS=1)"),
        });
        say!("образ: слоты будут по трети диска (FOSSAI_OLD_SLOTS=1)");
    }
    if let Some(key) = live_key {
        payload.push(read_payload("FREEOS/SSHKEYS", key)?);
        say!("образ: ключ SSH {} — образ личный, не для выпуска", key.display());
    }

    let stamp_path = paths::disk_image_stamp(kind.slug(), arch, built.release);
    let stamp = stamp_text(&payload, kind);
    let build = version::resolve_build(&stamp_path, &stamp)?;
    let image_path = paths::disk_image(kind.slug(), build.number, arch, built.release);

    // Пересборка только по изменению содержимого: образ — десятки мегабайт, и
    // формировать его на каждый запуск значит платить паузу за файлы, которые
    // меняются реже кода.
    if reuse(&build, &image_path, &stamp_path, &stamp, "образ", |number| {
        paths::disk_image(kind.slug(), number, arch, built.release)
    })? {
        return Ok(image_path);
    }

    if kind == Kind::Installer {
        // Report of the installer's GOP choice, preallocated so it is rewritten in place
        // on the stick (read-only on a CD: the installer ignores the failure).
        payload.push(gop_report_file());
        if let Ok(words) = std::env::var("FOSSAI_GOP_TEST") {
            payload.push(Payload {
                path: String::from("FREEOS/GOPTEST.TXT"),
                data: format!("{words}\n").into_bytes(),
                source: PathBuf::from("(FOSSAI_GOP_TEST: installer GOP test switches)"),
            });
        }
    }
    payload.push(build_file(build.number));
    if kind == Kind::System {
        payload.push(live_file());
        payload.push(display_file());
        payload.push(boot_cfg_file());
    }
    let bytes = assemble(&payload, kind)?;

    if let Some(parent) = image_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("не удалось создать каталог {}", parent.display()))?;
    }
    // Слепок снимается перед записью образа: если запись оборвётся, следующий
    // запуск увидит отсутствующий слепок и пересоберёт образ, а не поверит
    // недописанному файлу.
    let _ = fs::remove_file(&stamp_path);
    fs::write(&image_path, &bytes)
        .with_context(|| format!("не удалось записать образ {}", image_path.display()))?;
    fs::write(&stamp_path, version::stamp_with_build(build.number, &stamp))
        .with_context(|| format!("не удалось записать слепок {}", stamp_path.display()))?;

    say!(
        "образ: {} файл(ов) -> {} ({} МиБ, GPT + FAT32 ESP)",
        payload.len(),
        image_path.display(),
        bytes.len() / (1024 * 1024),
    );
    retire(build.previous, build.number, |number| {
        paths::disk_image(kind.slug(), number, arch, built.release)
    });
    for file in &payload {
        say!("  \\{:<24} {}", file.path.replace('/', "\\"), file.source.display());
    }

    Ok(image_path)
}

/// Файл `\FREEOS\BUILD`: номер сборки для окна «О системе» (0.8).
///
/// Кладётся **после** того, как слепок посчитан: номер выводится из слепка, и
/// войди файл в него, номер зависел бы сам от себя. Содержимое образа при этом
/// по-прежнему определяется исходниками — номер меняется ровно тогда, когда
/// меняется код.
fn build_file(number: u32) -> Payload {
    Payload {
        path: String::from("FREEOS/BUILD"),
        data: format!("{number}\n").into_bytes(),
        source: PathBuf::from("(номер сборки)"),
    }
}

/// Режим экрана для загрузчика на живой флешке `\FREEOS\DISPLAY.CFG`
/// (17.11): заранее на один сектор, из пробелов после «none» — загрузчик
/// читает первую строку, «none» для него — «ничего не просили». Ядро
/// переписывает его на месте (`usb::stick_log::store_display`), когда в
/// «Параметрах» выбирают разрешение: создавать файлы на FAT оно не умеет.
fn display_file() -> Payload {
    let mut data = vec![b' '; 512];
    data[..5].copy_from_slice(b"none\n");
    Payload {
        path: String::from("FREEOS/DISPLAY.CFG"),
        data,
        source: PathBuf::from("(режим экрана для загрузчика)"),
    }
}

/// \FREEOS\GOP.TXT of the Installer ISO: 4 KiB of spaces the installer overwrites
/// in place with what it found in the GOP (crates/installer/src/screen.rs).
fn gop_report_file() -> Payload {
    Payload {
        path: String::from("FREEOS/GOP.TXT"),
        data: vec![b' '; 4096],
        source: PathBuf::from("(placeholder for the installer's GOP report)"),
    }
}

/// Boot mode for the loader on a live stick `\FREEOS\BOOT.CFG` (24.11):
/// one sector, `normal` and spaces; the kernel rewrites it in place with
/// `verbose` (`usb::stick_log::store_boot_cfg`) from «Параметры →
/// Восстановление → Подробная загрузка».
fn boot_cfg_file() -> Payload {
    let mut data = vec![b' '; 512];
    data[..7].copy_from_slice(b"normal\n");
    Payload {
        path: String::from("FREEOS/BOOT.CFG"),
        data,
        source: PathBuf::from("(режим загрузки для загрузчика)"),
    }
}

/// Метка живого носителя `\FREEOS\LIVE` (0.8): загрузчик ставит
/// `BOOT_LIVE`, и ядро не берёт корень установленной системы с диска машины.
fn live_file() -> Payload {
    Payload {
        path: String::from("FREEOS/LIVE"),
        data: b"live medium\n".to_vec(),
        source: PathBuf::from("(метка живого носителя)"),
    }
}

/// Раздел журнала на живом носителе: обычный раздел данных FAT32, который
/// Windows подключает сама (системному разделу EFI на сменном носителе она
/// буквы не даёт — 15.11, Роман не смог прочитать журнал с флешки).
const LOGS_PART_BYTES: u64 = 40 * 1024 * 1024;
/// Тип раздела «Microsoft basic data».
const BASIC_DATA_TYPE: Guid = Guid::new(0xEBD0_A0A2, 0xB9E5, 0x4433, [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7]);

/// Файл журнала `\FREEOS\LOG.TXT` на живом носителе (15.11, Роман: «чтобы
/// на флешку логи писались»): заранее нужного размера, из пробелов. Ядро не
/// умеет выделять кластеры FAT и не будет — оно переписывает сектора этого
/// файла на месте (`usb::stick_log`), не трогая ни FAT, ни каталог.
fn log_file() -> Payload {
    let mut data = vec![b' '; 4 * 1024 * 1024];
    let note = b"FossAi kernel log is written here after the USB stick comes up.\n";
    data[..note.len()].copy_from_slice(note);
    Payload {
        path: String::from("FREEOS/LOG.TXT"),
        data,
        source: PathBuf::from("(журнал ядра на флешке)"),
    }
}

/// The payload of the single release ISO (07.12): everything the installer medium
/// carries, plus what only the live system had. The kernel and the initrd are the
/// same builds in both sets and live once (`FREEOS/KERNEL.ELF`, `INITRD.IMG`); the
/// live loader goes to the ESP as `EFI/FOSSAI/LIVE.EFI` (the installer app owns
/// `EFI/BOOT`); firmware, packages and the like that both sets have are taken
/// from the installer's set when the bytes are the same, and reported when not.
fn collect_release(built: &Built) -> Result<Vec<Payload>> {
    let arch = built.arch;
    let mut payload = collect(built, Kind::Installer)?;
    let live = collect(built, Kind::System)?;
    let loader = esp_path_string(Component::BootUefi.esp_path(arch));
    for file in live {
        if file.path == arch::KERNEL_ESP_FILE || file.path == arch::INITRD_ESP_FILE {
            continue;
        }
        if file.path == loader {
            payload.push(Payload { path: String::from("EFI/FOSSAI/LIVE.EFI"), data: file.data, source: file.source });
            continue;
        }
        match payload.iter_mut().find(|have| have.path == file.path) {
            Some(have) if have.data == file.data => {}
            // OBSOS (23.12): the installer's set carries the engine probes of
            // the harness (jsprobe, servoprobe: 160 MB nobody runs) - people
            // get the browser alone.
            Some(have) if file.path.ends_with("/OBSOS.FPK") => {
                say!("release: {}: the package without the engine probes ({} instead of {} MiB)", file.path, file.data.len() >> 20, have.data.len() >> 20);
                *have = file;
            }
            Some(_) => say!("release: {} differs between the live and the installer sets, the installer's copy is used", file.path),
            None => payload.push(file),
        }
    }
    // A 32-bit UEFI (Atom sticks and tablets, 19.12) starts only
    // `\EFI\BOOT\BOOTIA32.EFI`: the live loader built for i686 - straight
    // into the live system, without the start window (the installer app is
    // x86-64 only).
    if arch == Arch::X86_64 {
        let source = crate::build::build_boot_ia32(built.release)?;
        let data = fs::read(&source).with_context(|| format!("не удалось прочитать {}", source.display()))?;
        payload.push(Payload { path: String::from("EFI/BOOT/BOOTIA32.EFI"), data, source });
    }
    Ok(payload)
}

/// Читает всё, что должно попасть на ESP.
fn collect(built: &Built, kind: Kind) -> Result<Vec<Payload>> {
    if kind == Kind::Release {
        return collect_release(built);
    }
    let arch = built.arch;
    let mut payload = Vec::new();

    // Разница между образами вся здесь, в путях. У системного образа загрузчик
    // лежит по стандартному пути removable media, и прошивка запускает его. У
    // установочного этот путь занимает установщик, а система уезжает в каталог
    // полезной нагрузки — откуда установщик её и читает.
    match kind {
        Kind::Release => unreachable!("collect_release handles the single ISO"),
        Kind::System => {
            for component in Component::SYSTEM {
                let Some(source) = built.get(component) else {
                    // Компонент не собирался (`--no-kernel`) — на образе его
                    // просто не будет. Это законный сценарий: ядро обязано
                    // отсутствовать так же осмысленно, как присутствовать.
                    continue;
                };
                payload.push(read_payload(
                    &esp_path_string(component.esp_path(arch)),
                    source,
                )?);
            }
            if let Some(source) = built.initrd() {
                payload.push(read_payload(arch::INITRD_ESP_FILE, source)?);
            }
            // Прошивка GSP для видеокарт NVIDIA Ampere (этап 5, 15.11):
            // linux-firmware `nvidia/ga102/gsp/*-570.144.bin`, положенная в
            // `build/nvidia-fw`. Её нет — образ собирается без неё, и `gpu
            // gsp` скажет, что прошивки нет.
            let firmware = crate::paths::work_dir().join("nvidia-fw");
            for (name, esp) in [
                ("booter_load-570.144.bin", "FREEOS/NVIDIA/BOOTER.BIN"),
                ("bootloader-570.144.bin", "FREEOS/NVIDIA/BOOTLDR.BIN"),
                ("gsp-570.144.bin", "FREEOS/NVIDIA/GSP.BIN"),
                // 18.11: снимает WPR2 при перезагрузке (`gpu unload`).
                ("booter_unload-570.144.bin", "FREEOS/NVIDIA/BOOTUNLD.BIN"),
            ] {
                let source = firmware.join(name);
                if source.is_file() {
                    payload.push(read_payload(esp, &source)?);
                }
            }
            // Прошивка SMC видеокарты AMD Polaris (19.11): linux-firmware
            // `amdgpu/polaris10_k_smc.bin` (для RX 590, `ASICID_IS_P20`),
            // положенная в `build/amd-fw`. Её нет — образ собирается без неё,
            // и `amd smc start` скажет, что прошивки нет.
            let amd_firmware = crate::paths::work_dir().join("amd-fw");
            // Микрокод CP/RLC/SDMA (P3, 21.11): `*_2.bin` — их Linux 6.12 пробует
            // первыми (при их отсутствии откатывается на `*.bin`).
            for (name, esp) in [
                ("polaris10_k_smc.bin", "FREEOS/AMD/SMC.BIN"),
                ("polaris10_ce_2.bin", "FREEOS/AMD/CE.BIN"),
                ("polaris10_pfp_2.bin", "FREEOS/AMD/PFP.BIN"),
                ("polaris10_me_2.bin", "FREEOS/AMD/ME.BIN"),
                ("polaris10_mec_2.bin", "FREEOS/AMD/MEC.BIN"),
                ("polaris10_mec2_2.bin", "FREEOS/AMD/MEC2.BIN"),
                ("polaris10_rlc.bin", "FREEOS/AMD/RLC.BIN"),
                ("polaris10_sdma.bin", "FREEOS/AMD/SDMA0.BIN"),
                ("polaris10_sdma1.bin", "FREEOS/AMD/SDMA1.BIN"),
            ] {
                let source = amd_firmware.join(name);
                if source.is_file() {
                    payload.push(read_payload(esp, &source)?);
                }
            }
            // Драйвер AMD поднимается при загрузке сам; маркеры только просят проверки: FOSSAI_AMD_HW=1 -
            // самотест железа, FOSSAI_AMD_RADV=2 - прогон Vulkan, Direct3D, игр и программ.
            if let Some(mode) = std::env::var("FOSSAI_AMD_RADV").ok().filter(|v| v == "1" || v == "2") {
                payload.push(Payload {
                    path: String::from("FREEOS/AMD/RADV.TXT"),
                    data: if mode == "2" { b"radv d3d\n".to_vec() } else { b"radv\n".to_vec() },
                    source: PathBuf::from(format!("(FOSSAI_AMD_RADV={mode})")),
                });
            }
            // The seventh marker (FOSSAI_AMD_HW=1): the hardware DRM backend self-test (VMID 1 over 64 GiB).
            if std::env::var("FOSSAI_AMD_HW").is_ok_and(|v| v == "1") {
                payload.push(Payload {
                    path: String::from("FREEOS/AMD/HW.TXT"),
                    data: b"hw\n".to_vec(),
                    source: PathBuf::from("(FOSSAI_AMD_HW=1)"),
                });
            }
            // Браузер OBSOS (16.11, Роман: «в образ ещё браузер обсос запиши,
            // хочу на ПК проверить на живом»). Корень живой системы только на
            // чтение, поэтому пакет едет файлом `\FREEOS\PKG\OBSOS.FPK`, а ядро,
            // увидев флешку, ставит его в `/opt` в памяти (`usb::storage`).
            // `FOSSAI_LIVE_APPS=0` (18.11, Роман: «редакторы и OBSOS пока на
            // флешку не грузить, проверяем только Proton и игры») — без OBSOS
            // и Craft: флешка меньше, пакеты ставятся быстрее.
            //
            // Браузер с 20.11 решает свой ключ `FOSSAI_LIVE_BROWSER` (Роман:
            // «браузер мне в сборку помести»): по умолчанию он едет на флешку и
            // при `FOSSAI_LIVE_APPS=0` — без браузера только `FOSSAI_LIVE_BROWSER=0`.
            let live_apps = std::env::var("FOSSAI_LIVE_APPS").map_or(true, |v| v != "0");
            let live_browser = std::env::var("FOSSAI_LIVE_BROWSER").map_or(true, |v| v != "0");
            if built.release && live_browser {
                if let Some(bytes) = crate::package::servo_live(arch)? {
                    payload.push(Payload {
                        path: format!("{}/OBSOS.FPK", arch::PAYLOAD_PKG_DIR),
                        data: bytes,
                        source: PathBuf::from("(пакет OBSOS)"),
                    });
                }
            }
            // Приложения Craft (17.11): GridCraft, WordCraft, PdfCraft,
            // MailCraft — так же файлами `\FREEOS\PKG\<8 знаков>.FPK`, ядро
            // ставит их после OBSOS (`LIVE_ORDER` в usb/storage.rs).
            if built.release && live_apps {
                for app in crate::craft::apps()? {
                    if let Some((file, bytes)) = crate::craft::package(&app, arch)? {
                        payload.push(Payload {
                            path: format!("{}/{}", arch::PAYLOAD_PKG_DIR, crate::craft::esp_name(&app.name)),
                            data: bytes,
                            source: PathBuf::from(format!("(пакет {file})")),
                        });
                    }
                }
                if let Some((file, bytes)) = crate::craft::updater_package(arch)? {
                    payload.push(Payload {
                        path: format!("{}/CRAFTUPD.FPK", arch::PAYLOAD_PKG_DIR),
                        data: bytes,
                        source: PathBuf::from(format!("(пакет {file})")),
                    });
                }
            }
            // Proton с игрой (16.11, Роман: «Proton с игрой и браузером на
            // флешку»): с `FOSSAI_WITH_PROTON=1` — корень Debian, Proton и
            // Trackmania, ядро ставит их по очереди в `/opt` в памяти.
            if built.release && crate::proton::enabled() {
                for (path, esp) in [
                    (crate::debian::package_path(), "DEBIAN.FPK"),
                    (crate::proton::package_path(), "PROTON.FPK"),
                    (crate::tmnf::package_path(), "TMNF.FPK"),
                ] {
                    // Trackmania is test-only: only with FOSSAI_WITH_TMNF=1 (FOSSAI_LIVE_NO_GAME=1 also drops it).
                    if esp == "TMNF.FPK" && (!crate::tmnf::enabled() || std::env::var("FOSSAI_LIVE_NO_GAME").is_ok_and(|v| v == "1")) {
                        continue;
                    }
                    // Сетевые компоненты (21.12): Proton скачивается после установки.
                    if esp == "PROTON.FPK" && crate::components::online() {
                        continue;
                    }
                    if path.is_file() {
                        payload.push(read_payload(&format!("{}/{esp}", arch::PAYLOAD_PKG_DIR), &path)?);
                    } else {
                        say!("на живую флешку не попал {}: нет файла", path.display());
                    }
                }
            }
            // OBS Studio (23.11, Роман: «и Proton, и OBS на флешке») — с
            // `FOSSAI_WITH_OBS=1`; ядро ставит его следом за Proton.
            if built.release && crate::obs::enabled() && !crate::components::online() {
                let path = crate::obs::package_path();
                if path.is_file() {
                    payload.push(read_payload(&format!("{}/OBS.FPK", arch::PAYLOAD_PKG_DIR), &path)?);
                } else {
                    say!("на живую флешку не попал {}: нет файла", path.display());
                }
            }
            // VLC (24.11) — с `FOSSAI_WITH_VLC=1`; ядро ставит его следом за OBS.
            // Он на bash корня Debian: без Proton корень едет сам.
            if built.release && crate::vlc::enabled() && !crate::components::online() {
                let debian = format!("{}/DEBIAN.FPK", arch::PAYLOAD_PKG_DIR);
                let path = crate::debian::package_path();
                if !payload.iter().any(|item| item.path == debian) && path.is_file() {
                    payload.push(read_payload(&debian, &path)?);
                }
                let path = crate::vlc::package_path();
                if path.is_file() {
                    payload.push(read_payload(&format!("{}/VLC.FPK", arch::PAYLOAD_PKG_DIR), &path)?);
                } else {
                    say!("на живую флешку не попал {}: нет файла", path.display());
                }
            }
            // Chromium (26.11) — с `FOSSAI_WITH_CHROMIUM=1`; тоже на корне Debian,
            // ставится в `/opt/chromium` после него (`LIVE_ORDER` в usb/storage.rs).
            if built.release && crate::chromium::enabled() && !crate::components::online() {
                let debian = format!("{}/DEBIAN.FPK", arch::PAYLOAD_PKG_DIR);
                let path = crate::debian::package_path();
                if !payload.iter().any(|item| item.path == debian) && path.is_file() {
                    payload.push(read_payload(&debian, &path)?);
                }
                let path = crate::chromium::package_path();
                if path.is_file() {
                    payload.push(read_payload(&format!("{}/CHROMIUM.FPK", arch::PAYLOAD_PKG_DIR), &path)?);
                } else {
                    say!("на живую флешку не попал {}: нет файла", path.display());
                }
            }
            // Node.js for AI agents (29.11) - with `FOSSAI_WITH_NODE=1`; on the
            // Debian root too, installed after it (`LIVE_ORDER`).
            if built.release && crate::nodejs::enabled() {
                let debian = format!("{}/DEBIAN.FPK", arch::PAYLOAD_PKG_DIR);
                let path = crate::debian::package_path();
                if !payload.iter().any(|item| item.path == debian) && path.is_file() {
                    payload.push(read_payload(&debian, &path)?);
                }
                let path = crate::nodejs::package_path();
                if path.is_file() {
                    payload.push(read_payload(&format!("{}/NODEJS.FPK", arch::PAYLOAD_PKG_DIR), &path)?);
                } else {
                    say!("на живую флешку не попал {}: нет файла", path.display());
                }
            }
        }
        Kind::Installer => {
            let installer = built.get(Component::Installer).ok_or_else(|| {
                anyhow::anyhow!("установщик не собран, а без него установочный носитель бессмыслен")
            })?;
            payload.push(read_payload(
                &esp_path_string(Component::Installer.esp_path(arch)),
                installer,
            )?);

            // Установщик открывает ровно эти пути и отказывается работать,
            // если хоть одного нет, — поэтому здесь они обязательны, в отличие
            // от системного образа.
            for component in Component::SYSTEM {
                let path = component
                    .payload_path(arch)
                    .expect("у компонентов системы путь полезной нагрузки есть всегда");
                let source = built.get(component).ok_or_else(|| {
                    anyhow::anyhow!(
                        "{} не собран, а установочный носитель без него неполон",
                        component.title()
                    )
                })?;
                payload.push(read_payload(&path, source)?);
            }
            let initrd = built.initrd().ok_or_else(|| {
                anyhow::anyhow!("initrd не собран, а установочный носитель без него неполон")
            })?;
            payload.push(read_payload(arch::PAYLOAD_INITRD, initrd)?);

            // Доверенные ключи обновления. Едут на носитель отдельным файлом и
            // ложатся установщиком в корень как `/os-keys`: система, у которой
            // их нет, обновиться не сможет вовсе — и это правильный отказ по
            // умолчанию, потому что принимать неподписанное хуже.
            payload.push(Payload {
                path: arch::PAYLOAD_KEYS.to_string(),
                data: crate::keys::trusted_text()?.into_bytes(),
                // Источника-файла у них нет: текст собирается на месте из
                // открытой половины ключа. Слепку пересборки этого достаточно —
                // он считает содержимое, а не пути.
                source: paths::build_dir().join("keys"),
            });

            // Пользовательские программы — их установщик кладёт не на ESP, а на
            // корневой раздел, в `/bin`. Список имён здесь и в
            // `crates/installer/src/payload.rs` обязан совпадать; расходится он
            // не молча — установленная система без `/bin/perms` валит сценарий
            // `installed`.
            for (name, path) in built.programs() {
                let target = format!("{}/{}", arch::PAYLOAD_BIN_DIR, medium_name(name));
                payload.push(read_payload(&target, path)?);
            }

            // Всё, что образ несёт под `/usr/share`: эталонные настройки, своя
            // среда .NET, образец Lua, страница веб-сервера. Единственный
            // экземпляр этих файлов лежит в репозитории, в `initrd/`, и на
            // установленную систему они попадают отсюда — установщик кладёт их
            // в корневой образ, а не на раздел состояния. Почему именно так,
            // сказано у `arch::PAYLOAD_DEFAULTS_DIR`.
            //
            // Список один на всех (`arch::IMAGE_SHARE`), и это не опрятность:
            // такой же набор обязан нести образ обновления, а когда циклы были
            // раздельные, он двух групп не нёс.
            for group in &arch::IMAGE_SHARE {
                for (name, medium) in group.files {
                    let target = format!("{}/{medium}", group.medium_dir);
                    payload.push(read_payload(
                        &target,
                        &paths::initrd_source_dir().join(group.dir).join(name),
                    )?);
                }
            }

            // Шрифты (фаза 61): источник — результат сборки, а не
            // репозиторий, поэтому они не в `IMAGE_SHARE`.
            for file in crate::cbuild::foreign_files() {
                payload.push(read_payload(&file.medium, &file.host)?);
            }

            // Образцовые пакеты. Имена на носителе — короткие 8.3, потому что
            // это FAT; настоящие имена (`hello-1.0.fpk`) знает установщик и
            // ставит файлы под ними в `/media`.
            for package in crate::package::build_samples(arch, built.release)? {
                // Имя пакета без версии и без дефисов: `edu-nodev-1.0.fpk` —
                // это `EDUNODEV`. Прежде бралась часть до первого дефиса, и
                // `edu-nodev` лёг бы поверх `edu` — оба стали бы `EDU.FPK`.
                let short: String = package
                    .file_name
                    .rsplit_once('-')
                    .map_or("PKG", |(name, _)| name)
                    // Wi-Fi firmware packages (`wifi-iwlwifi`, 03.12): the
                    // family name alone fits 8.3 — `IWLWIFI.FPK`.
                    .trim_start_matches("wifi-")
                    .chars()
                    .filter(|c| *c != '-')
                    .collect::<String>()
                    .to_uppercase();
                // `wifi-ath12k` (03.12) has a name of its own on FAT.
                let short = if package.file_name == crate::ath12k::FILE_NAME { String::from(crate::ath12k::ESP_NAME) } else { short };
                // The Linux driver host and its firmware (13.12).
                let short = if package.file_name == crate::package::LDHOST_NET_FILE {
                    String::from(crate::package::LDHOST_NET_ESP)
                } else if package.file_name == crate::package::LDHOST_WIFI_FILE {
                    String::from(crate::package::LDHOST_WIFI_ESP)
                } else if package.file_name == crate::package::LDHOST_STORAGE_FILE {
                    String::from(crate::package::LDHOST_STORAGE_ESP)
                } else if package.file_name == crate::broadcom_wl::FILE {
                    String::from(crate::broadcom_wl::ESP_NAME)
                } else if package.file_name == crate::ldwififw::file_name() {
                    String::from(crate::ldwififw::ESP_NAME)
                } else if package.file_name == crate::ldnetfw::file_name() {
                    String::from(crate::ldnetfw::ESP_NAME)
                } else {
                    short
                };
                if short.len() > 8 {
                    // Приложения Craft: с 29.11 — компоненты установщика
                    // (шаг «Компоненты»), на носитель под 8.3-именем
                    // `craft::esp_name` (PDFCRAFT.FPK, WORDCRAF.FPK…), как на
                    // живой флешке; `payload.rs` PACKAGES знает эти имена.
                    if let Some(app) = crate::craft::apps()?.iter().find(|app| package.file_name.starts_with(&format!("{}-", app.name))) {
                        let target = format!("{}/{}", arch::PAYLOAD_PKG_DIR, crate::craft::esp_name(&app.name));
                        payload.push(read_payload(&target, &package.path)?);
                        continue;
                    }
                    bail!("имя пакета {} не помещается в 8.3 на FAT: {short}", package.file_name);
                }
                let target = format!("{}/{short}.FPK", arch::PAYLOAD_PKG_DIR);
                payload.push(read_payload(&target, &package.path)?);
            }
        }
    }

    if payload.is_empty() {
        bail!(
            "собирать образ не из чего: ни загрузчика, ни ядра, ни initrd.\n\
             Уберите --no-kernel/--no-initrd."
        );
    }

    Ok(payload)
}

/// Как программа называется на установочном носителе.
///
/// Том носителя пишется без длинных имён (см. заголовок `disk::fat32`), то есть
/// имена там только 8.3. Почти все программы в восемь знаков укладываются;
/// `sysupdate` — нет, и укоротить его молча нельзя: имя обязано совпадать с тем,
/// что открывает установщик (`PROGRAMS` в `crates/installer/src/payload.rs`).
/// Поэтому исключение записано явно, а не выводится усечением.
fn medium_name(name: &str) -> String {
    match name {
        "sysupdate" => String::from("SYSUPD"),
        // Одиннадцать знаков и дефис — ни в какие 8.3 не лезет (фаза 38c).
        "sftp-server" => String::from("SFTPSRV"),
        // Девять знаков (22.11, «Запись экрана»).
        "screenrec" => String::from("SCRNREC"),
        // Nine letters too (29.11, the bug tracker client).
        "bugreport" => String::from("BUGREPT"),
        // 21.12, the native shell utilities.
        "coreutils" => String::from("COREUTIL"),
        other => other.to_uppercase(),
    }
}

fn read_payload(path: &str, source: &Path) -> Result<Payload> {
    let data =
        fs::read(source).with_context(|| format!("не удалось прочитать {}", source.display()))?;
    Ok(Payload {
        path: path.to_string(),
        data,
        source: source.to_path_buf(),
    })
}

/// Путь внутри ESP в виде, который понимает крейт `disk`.
///
/// `Component::esp_path` отдаёт `PathBuf`, а тот на Windows склеивается
/// обратными слэшами; в томе FAT разделитель один — `/`.
fn esp_path_string(path: PathBuf) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Формирует образ в памяти.
fn assemble(payload: &[Payload], kind: Kind) -> Result<Vec<u8>> {
    let content: u64 = payload.iter().map(|file| file.data.len() as u64).sum();
    let esp_bytes = esp_size(content);
    // Живой носитель несёт второй раздел — для журнала (см. `log_file`).
    let logs_bytes = if kind == Kind::System { LOGS_PART_BYTES } else { 0 };
    let disk_bytes = 2 * GPT_MARGIN_BYTES + esp_bytes + logs_bytes;
    let sectors = disk_bytes / SECTOR_SIZE as u64;

    let mut dev = MemDisk::new(sectors).with_context(|| {
        format!(
            "не удалось разместить в памяти образ на {} МиБ",
            disk_bytes / (1024 * 1024)
        )
    })?;

    let layout = gpt::plan(sectors, SECTOR_SIZE, esp_bytes, gpt::Scheme::EspOnly)
        .map_err(|err| anyhow::anyhow!("не удалось спланировать разметку образа: {err}"))?;

    // Хеш содержимого служит источником «случайности» для GUID: настоящая
    // случайность сделала бы образ невоспроизводимым, а уникальность в пределах
    // одного образа от этого не страдает — соли у идентификаторов разные.
    let seed = content_hash(payload);

    gpt::wipe(&mut dev).map_err(|err| anyhow::anyhow!("не удалось очистить образ: {err}"))?;
    let mut partitions = vec![PartitionSpec {
        type_guid: gpt::ESP_TYPE,
        unique_guid: Guid::from_entropy(expand(seed, b"freeos-esp-guid")),
        first_lba: layout.esp.first_lba,
        last_lba: layout.esp.last_lba,
        attributes: 0,
        name: "FreeOS ESP",
    }];
    let logs = (logs_bytes != 0).then(|| {
        let first_lba = (layout.esp.last_lba + 1).div_ceil(2048) * 2048;
        gpt::Range { first_lba, last_lba: first_lba + logs_bytes / SECTOR_SIZE as u64 - 1 }
    });
    if let Some(range) = logs {
        partitions.push(PartitionSpec {
            type_guid: BASIC_DATA_TYPE,
            unique_guid: Guid::from_entropy(expand(seed, b"freeos-logs-guid")),
            first_lba: range.first_lba,
            last_lba: range.last_lba,
            attributes: 0,
            name: "FossAi logs",
        });
    }
    gpt::write(&mut dev, Guid::from_entropy(expand(seed, b"freeos-disk-guid")), &partitions)
        .map_err(|err| anyhow::anyhow!("не удалось записать таблицу разделов: {err}"))?;

    let mut volume = fat32::format(
        &mut dev,
        layout.esp,
        &fat32::FormatOptions {
            label: kind.label(),
            volume_id: (seed >> 32) as u32 ^ seed as u32,
            // Фиксированная метка времени — та же причина, что и у initrd:
            // одно и то же содержимое обязано давать один и тот же образ.
            timestamp: fat32::Timestamp::EPOCH,
        },
    )
    .map_err(|err| anyhow::anyhow!("не удалось отформатировать ESP: {err}"))?;

    // Проверка до первой записи: «не поместилось» на середине раскладки
    // оставило бы образ, который выглядит собранным.
    let free = volume.free_bytes();
    if free < content {
        bail!(
            "содержимое не помещается на ESP: нужно {} КиБ, свободно {} КиБ.\n\
             Увеличьте запас (SLACK_* в xtask/src/image.rs).",
            content / 1024,
            free / 1024,
        );
    }

    for file in payload {
        volume
            .write_file_path(&mut dev, &file.path, &file.data)
            .map_err(|err| {
                anyhow::anyhow!("не удалось записать в образ \\{}: {err}", file.path)
            })?;
    }

    volume
        .finish(&mut dev)
        .map_err(|err| anyhow::anyhow!("не удалось завершить том FAT32: {err}"))?;

    if let Some(range) = logs {
        format_logs(&mut dev, range, seed)?;
    }

    Ok(dev.into_vec())
}

/// Раздел журнала живого носителя: FAT32 с файлами, которые ядро переписывает
/// на месте. Общий для образа диска и гибридного ISO.
fn format_logs(dev: &mut MemDisk, range: gpt::Range, seed: u64) -> Result<()> {
    let mut logs = fat32::format(
        dev,
        range,
        &fat32::FormatOptions {
            label: "FOSSAI LOGS",
            volume_id: (seed >> 16) as u32 ^ 0x1065_a1a1,
            timestamp: fat32::Timestamp::EPOCH,
        },
    )
    .map_err(|err| anyhow::anyhow!("не удалось отформатировать раздел журнала: {err}"))?;
    let file = log_file();
    logs.write_file_path(dev, &file.path, &file.data)
        .map_err(|err| anyhow::anyhow!("не удалось записать журнал-заготовку: {err}"))?;
    // Раскладка мониторов живой системы (16.11): корень только для
    // чтения, и ядро переписывает этот файл на месте.
    logs.write_file_path(dev, "FREEOS/LAYOUT.TXT", &vec![b' '; 4096])
        .map_err(|err| anyhow::anyhow!("не удалось записать файл раскладки: {err}"))?;
    // Настройки живой системы (21.11): два снимка по 128 КиБ, ядро
    // переписывает их на месте (`usb::stick_settings`). Пробелы — «снимка
    // ещё нет».
    // Снимки экрана AMD-теста (25.11): ядро пишет в этот файл кадры с монитора (`display::amd::shots`).
    // Только в тестовом образе (`FOSSAI_AMD_RADV`): в обычном это 24 МиБ впустую.
    if std::env::var("FOSSAI_AMD_RADV").is_ok_and(|v| v == "1" || v == "2") {
        logs.write_file_path(dev, "FREEOS/SHOTS.BIN", &vec![0u8; 24 * 1024 * 1024])
            .map_err(|err| anyhow::anyhow!("не удалось записать файл снимков: {err}"))?;
    }
    logs.write_file_path(dev, "FREEOS/SETTINGS.DAT", &vec![b' '; 256 * 1024])
        .map_err(|err| anyhow::anyhow!("не удалось записать файл настроек: {err}"))?;
    logs.finish(dev)
        .map_err(|err| anyhow::anyhow!("не удалось завершить раздел журнала: {err}"))?;
    Ok(())
}

/// Размер ESP под заданный объём полезной нагрузки.
fn esp_size(content: u64) -> u64 {
    let wanted = content + content * SLACK_NUMERATOR / SLACK_DENOMINATOR + SLACK_FIXED;
    let bytes = wanted.max(MIN_ESP_BYTES);
    // Выравнивание вверх до мегабайта: раздел всё равно начинается и
    // заканчивается на границе мегабайта, и дробный остаток просто пропал бы.
    bytes.div_ceil(1024 * 1024) * (1024 * 1024)
}

/// FNV-1a, 64 бита — тот же выбор и по той же причине, что в сборщике initrd:
/// вопрос стоит «изменилось содержимое или нет», а не «подделали ли его».
fn fnv1a64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in data {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Хеш всего содержимого образа: и путей, и данных.
fn content_hash(payload: &[Payload]) -> u64 {
    let mut hash = fnv1a64(&FORMAT_REVISION.to_le_bytes());
    for file in payload {
        hash ^= fnv1a64(file.path.as_bytes());
        hash = hash.rotate_left(17) ^ fnv1a64(&file.data);
    }
    hash
}

/// Растягивает 64-битный хеш в 16 байт под GUID, подмешивая назначение.
///
/// Соль нужна, чтобы идентификатор диска и идентификатор раздела при одном и
/// том же содержимом не совпали: совпадающие GUID — законный повод для утилит
/// счесть разметку испорченной.
fn expand(seed: u64, salt: &[u8]) -> [u8; 16] {
    let mut low = fnv1a64(salt) ^ seed;
    let high = fnv1a64(&seed.to_le_bytes()).rotate_left(31) ^ fnv1a64(salt);
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&high.to_be_bytes());
    low = low.rotate_left(13);
    out[8..].copy_from_slice(&low.to_be_bytes());
    out
}

/// Текст слепка: по строке на файл плюс геометрия.
///
/// Хранится текстом, а не одним числом, намеренно: когда образ вдруг
/// пересобирается (или, наоборот, не пересобирается), файл слепка можно просто
/// открыть и увидеть, что именно разошлось.
fn stamp_text(payload: &[Payload], kind: Kind) -> String {
    let content: u64 = payload.iter().map(|file| file.data.len() as u64).sum();
    let mut text = format!(
        "rev={FORMAT_REVISION} version={} esp={} label={}\n",
        crate::version::VERSION,
        esp_size(content),
        kind.label(),
    );
    for file in payload {
        text.push_str(&format!(
            "f {:>10} {:016x} {}\n",
            file.data.len(),
            fnv1a64(&file.data),
            file.path
        ));
    }
    text
}

/// Готовит чистый диск, на который будет ставить установщик.
///
/// Файл создаётся разрежённым — гигабайт нулей на диске хоста ради того, чтобы
/// установщик их перезаписал, никому не нужен.
///
/// На Windows одного `set_len` для этого мало: NTFS сдвигает конец файла, но
/// разрежённым его не делает, и первая запись в хвост (резервная GPT на
/// последних секторах) заставляет файловую систему хоста **синхронно**
/// заполнить нулями всё, что перед ней. На 3 ГиБ и внешнем SSD это секунды —
/// дольше, чем драйвер NVMe прошивки ждёт ответа на команду:
/// `NvmExpressPassThru: Timeout`, и `install4k` падал на всех четырёх сборках
/// (полный прогон 15.10, после того как диск вырос с 2 до 3 ГиБ). Замер того
/// же хвоста: 870 мс без флага на системном NVMe, 2 мс с флагом.
pub fn prepare_target(arch: Arch, release: bool, size_mib: u64, fresh: bool) -> Result<PathBuf> {
    let path = paths::target_disk(arch, release);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("не удалось создать каталог {}", parent.display()))?;
    }

    let size = size_mib * 1024 * 1024;
    let exists = util::file_len(&path).is_some();
    if exists && !fresh {
        say!("целевой диск: {} (как есть)", path.display());
        return Ok(path);
    }

    // Пересоздание — единственная операция во всём xtask, которая уничтожает
    // данные, поэтому она делается только по явному `--fresh` (или когда
    // диска ещё нет) и обязательно сообщает о себе.
    if exists {
        say!("целевой диск: {} пересоздаётся (--fresh)", path.display());
    }
    let file = fs::File::create(&path)
        .with_context(|| format!("не удалось создать целевой диск {}", path.display()))?;
    make_sparse(&path)?;
    file.set_len(size)
        .with_context(|| format!("не удалось задать размер {size} байт для {}", path.display()))?;
    say!("целевой диск: {} ({size_mib} МиБ, пустой)", path.display());
    Ok(path)
}

/// Пометить только что созданный (ещё пустой) файл разрежённым.
///
/// Через `fsutil`, а не `DeviceIoControl`: ради одного вызова тянуть в xtask
/// привязки к Win32 незачем, а прав администратора `setflag` на своём файле не
/// требует. На прочих системах `set_len` и так даёт дыру.
#[cfg(windows)]
fn make_sparse(path: &Path) -> Result<()> {
    let status = std::process::Command::new("fsutil")
        .args(["sparse", "setflag"])
        .arg(path)
        .stdout(std::process::Stdio::null())
        .status()
        .context("не удалось запустить fsutil")?;
    if !status.success() {
        bail!("fsutil не пометил {} разрежённым: {status}", path.display());
    }
    Ok(())
}

#[cfg(not(windows))]
fn make_sparse(_path: &Path) -> Result<()> {
    Ok(())
}

/// Готовит диск с томом btrfs — тем самым образцом, что лежит в
/// `crates/btrfs/tests/`.
///
/// # Почему том берётся из репозитория, а не создаётся здесь
///
/// Потому что создать его нечем: `mkfs.btrfs` — программа Linux, и на машине
/// разработчика она есть не всегда, а на машине, где идёт стенд, её может не
/// быть вовсе. Писать btrfs своим кодом ради проверки своего же читателя — это
/// ровно та подмена, из-за которой ext2 в проекте проверяется чужим крейтом:
/// две половины одной ошибки сходятся друг с другом идеально.
///
/// Поэтому образец делается раз (`cargo xtask btrfs-fixture`), лежит в
/// репозитории сжатым и здесь только разворачивается и обносится таблицей
/// разделов. Разметку пишет **наш** `disk::gpt` — тот же код, что у
/// установщика; проверяется она тем, что ядро находит раздел по типу.
pub fn prepare_btrfs_disk(arch: Arch, release: bool) -> Result<PathBuf> {
    let path = paths::btrfs_disk(arch, release);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("не удалось создать каталог {}", parent.display()))?;
    }

    let packed = paths::workspace_root().join("crates/btrfs/tests/fixture.img.gz");
    let squeezed = fs::read(&packed)
        .with_context(|| format!("не читается образец тома {}", packed.display()))?;
    let mut volume = Vec::new();
    std::io::Read::read_to_end(
        &mut flate2::read::GzDecoder::new(&squeezed[..]),
        &mut volume,
    )
    .with_context(|| format!("не разворачивается {}", packed.display()))?;

    // Том разворачивается заново на **каждом** прогоне. До фазы 50d здесь был
    // слепок, и файл с прошлого прогона брался как есть: ядро том только
    // читало, и он оставался образцом. Теперь в него пишут, и взятый повторно
    // образ нёс бы чужие правки — `btrfs-read` проверял бы не образец, а то,
    // что оставил после себя `btrfs-write`. Цена — запись 128 МиБ, доля секунды.
    let front = GPT_MARGIN_BYTES;
    let disk_bytes = front + volume.len() as u64 + GPT_MARGIN_BYTES;
    let sectors = disk_bytes / SECTOR_SIZE as u64;
    let mut dev = MemDisk::new(sectors).with_context(|| {
        format!("не удалось разместить в памяти диск на {} МиБ", disk_bytes / (1024 * 1024))
    })?;

    let first_lba = front / SECTOR_SIZE as u64;
    let last_lba = first_lba + (volume.len() / SECTOR_SIZE) as u64 - 1;
    let seed = fnv1a64(&squeezed);

    gpt::wipe(&mut dev).map_err(|err| anyhow::anyhow!("не удалось очистить диск: {err}"))?;
    gpt::write(
        &mut dev,
        Guid::from_entropy(expand(seed, b"freeos-btrfs-disk")),
        &[PartitionSpec {
            type_guid: gpt::FREEOS_DATA_TYPE,
            unique_guid: Guid::from_entropy(expand(seed, b"freeos-btrfs-part")),
            first_lba,
            last_lba,
            attributes: 0,
            name: "FreeOS data",
        }],
    )
    .map_err(|err| anyhow::anyhow!("не удалось записать таблицу разделов: {err}"))?;

    {
        use disk::BlockDevice as _;
        dev.write(first_lba, &volume)
            .map_err(|err| anyhow::anyhow!("не удалось уложить том на диск: {err}"))?;
    }
    volume.clear();

    fs::write(&path, dev.into_vec())
        .with_context(|| format!("не удалось записать {}", path.display()))?;
    say!(
        "диск btrfs: {} ({} МиБ, раздел данных с LBA {first_lba})",
        path.display(),
        disk_bytes / (1024 * 1024)
    );
    Ok(path)
}

/// Собрать загрузочный ISO и вернуть путь к нему.
///
/// Отличается от [`build`] не содержимым, а упаковкой: те же файлы, тот же том
/// FAT32, но вместо таблицы разделов вокруг него — ISO 9660 с записью El Torito.
/// Разница в том, что делает с этим человек: образ диска надо записать на
/// носитель целиком, а ISO — подключить одним пунктом меню гипервизора.
pub fn build_iso(built: &Built, kind: Kind) -> Result<PathBuf> {
    let arch = built.arch;
    let mut payload = collect(built, kind)?;
    let big = ISO_BIGTEST_MIB.load(std::sync::atomic::Ordering::Relaxed) as usize;
    if matches!(kind, Kind::Installer | Kind::Release) && big > 0 {
        payload.push(Payload {
            path: format!("{}/BIGTEST.FPK", arch::PAYLOAD_PKG_DIR),
            data: bigtest_data(big),
            source: PathBuf::from("(FOSSAI_ISO_BIGTEST: synthetic compressible file)"),
        });
        payload.push(Payload {
            path: format!("{}/BIGRAND.FPK", arch::PAYLOAD_PKG_DIR),
            data: bigrand_data(ISO_BIGRAND_MIB),
            source: PathBuf::from("(FOSSAI_ISO_BIGTEST: synthetic incompressible file)"),
        });
    }
    let pack = iso_pack(built.release);

    let stamp_path = paths::iso_stamp(kind.iso_slug(), arch, built.release);
    // Ревизия формата входит в слепок, и это не перестраховка: правка самого
    // генератора ISO содержимого не меняет, поэтому образ считался бы
    // актуальным и не пересобирался. Ровно так и вышло при переходе каталога
    // El Torito на секционную раскладку — исправленный код собрал тот же файл,
    // и загрузка «по-прежнему» не работала.
    // Ревизия 3 — файл `\FREEOS\BUILD` с номером сборки (0.8).
    const ISO_FORMAT_REVISION: u32 = 6;
    let stamp = format!(
        "iso-format={ISO_FORMAT_REVISION} pack={}
{}",
        pack.map_or_else(|| String::from("stored"), |level| format!("fzc-deflate{level}")),
        format!("{}{}", stamp_text(&payload, kind), std::env::var("FOSSAI_GOP_TEST").map(|words| format!("\ngop-test={words}")).unwrap_or_default())
    );
    let build = version::resolve_build(&stamp_path, &stamp)?;
    let path = paths::iso_image(kind.iso_slug(), build.number, arch, built.release);

    if reuse(&build, &path, &stamp_path, &stamp, "iso", |number| {
        paths::iso_image(kind.iso_slug(), number, arch, built.release)
    })? {
        return Ok(path);
    }

    // Том FAT32 собирается без разметки вокруг: внутри ISO он лежит как есть,
    // и на него же указывают запись El Torito и раздел ESP гибридной GPT.
    if kind != Kind::System {
        // Report of the installer's GOP choice, preallocated so it is rewritten in place
        // on the stick (read-only on a CD: the installer ignores the failure).
        payload.push(gop_report_file());
        if let Ok(words) = std::env::var("FOSSAI_GOP_TEST") {
            payload.push(Payload {
                path: String::from("FREEOS/GOPTEST.TXT"),
                data: format!("{words}\n").into_bytes(),
                source: PathBuf::from("(FOSSAI_GOP_TEST: installer GOP test switches)"),
            });
        }
    }
    payload.push(build_file(build.number));
    if kind != Kind::Installer {
        payload.push(live_file());
        payload.push(display_file());
        payload.push(boot_cfg_file());
    }
    let count = payload.len();
    let seed = content_hash(&payload);
    // Stage 2: the ESP inside El Torito stays small (firmware shows it as a
    // window of at most ~128 MiB on a CD); the heavy files live only in the
    // ISO 9660 tree, where our installer and kernel read them from the medium.
    let (esp_files, tree_only): (Vec<Payload>, Vec<Payload>) =
        payload.into_iter().partition(|file| on_esp(&file.path, kind));
    let boot = assemble_fat(&esp_files)?;
    let esp_bytes = boot.len();

    // The mirror of small files (Rufus ISO mode, Ventoy) plus everything that
    // is not on the ESP.
    let mut mirror: Vec<(String, Vec<u8>)> = esp_files
        .iter()
        .filter(|file| {
            file.path.starts_with("EFI/")
                || file.path.strip_prefix("FREEOS/").is_some_and(|rest| !rest.contains('/'))
        })
        .map(|file| (file.path.clone(), file.data.clone()))
        .collect();
    for file in tree_only {
        match pack.filter(|_| packable(&file)) {
            Some(level) => {
                let started = std::time::Instant::now();
                let packed = compress_parallel(&file.data, level);
                say!(
                    "  fzc: {} {} -> {} МиБ ({:.3}), {:.1} с, хеш {:016x}",
                    file.path,
                    file.data.len() / (1024 * 1024),
                    packed.len() / (1024 * 1024),
                    packed.len() as f64 / file.data.len().max(1) as f64,
                    started.elapsed().as_secs_f64(),
                    payload_hash(&file.data),
                );
                let name = format!("{}.FZC", file.path.trim_end_matches(".FPK"));
                mirror.push((name, packed));
            }
            None => {
                if file.path.starts_with("FREEOS/PKG/") && file.data.len() >= 1024 * 1024 {
                    say!("  stored: {} {} МиБ, хеш {:016x}", file.path, file.data.len() / (1024 * 1024), payload_hash(&file.data));
                }
                mirror.push((file.path, file.data));
            }
        }
    }
    drop(esp_files);

    let readme = iso_readme(arch, kind);
    let label = volume_label();
    let application = format!(
        "FOSSAI {} {}",
        match kind {
            Kind::System => "LIVE",
            Kind::Installer => "INSTALLER",
            Kind::Release => "RELEASE",
        },
        build.number
    );
    let mut files: Vec<(&str, &[u8])> = vec![("README.TXT", readme.as_bytes())];
    files.extend(mirror.iter().map(|(path, data)| (path.as_str(), data.as_slice())));
    let iso = iso9660::build_image(&iso9660::Options {
        label: &label,
        application: &application,
        boot_image: &boot,
        files: &files,
    });
    let boot_len = boot.len();
    drop(boot);
    let bytes = hybridize(iso, boot_len, kind != Kind::Installer, seed)?;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("не удалось создать каталог {}", parent.display()))?;
    }
    let _ = fs::remove_file(&stamp_path);
    fs::write(&path, &bytes)
        .with_context(|| format!("не удалось записать образ {}", path.display()))?;
    fs::write(&stamp_path, version::stamp_with_build(build.number, &stamp))
        .with_context(|| format!("не удалось записать слепок {}", stamp_path.display()))?;

    say!(
        "iso: {} файл(ов) -> {} ({} МиБ, ESP {} МиБ, гибрид: ISO 9660 + El Torito/EFI + GPT)",
        count,
        path.display(),
        bytes.len() / (1024 * 1024),
        esp_bytes / (1024 * 1024),
    );
    retire(build.previous, build.number, |number| {
        paths::iso_image(kind.iso_slug(), number, arch, built.release)
    });
    Ok(path)
}

/// Does the file go onto the small ESP of the ISO (the rest only into the
/// ISO 9660 tree)? Live keeps everything but the packages (the kernel needs
/// the firmware and markers on the FAT volume); the installer keeps only its
/// own loader and the build marker - it reads the rest from the tree.
fn on_esp(path: &str, kind: Kind) -> bool {
    match kind {
        Kind::System => !path.starts_with("FREEOS/PKG/"),
        Kind::Installer => path.starts_with("EFI/") || matches!(path, "FREEOS/BUILD" | "FREEOS/GOP.TXT" | "FREEOS/GOPTEST.TXT"),
        // The installer app, the live loader and the small files that the loader and the
        // kernel read (marker, build number, screen mode, boot mode: the kernel rewrites the
        // last two in place on the stick). Kernel, initrd, firmware, packages: ISO tree only.
        Kind::Release => {
            path.starts_with("EFI/")
                || matches!(
                    path,
                    "FREEOS/BUILD" | "FREEOS/GOP.TXT" | "FREEOS/GOPTEST.TXT" | "FREEOS/LIVE" | "FREEOS/DISPLAY.CFG" | "FREEOS/BOOT.CFG"
                )
        }
    }
}

/// Превращает ISO в гибрид: защитный MBR и GPT в системной области, раздел ESP
/// на том же образе FAT32, что и в El Torito, раздел журнала (у живого
/// носителя) за концом тома ISO и резервная GPT в хвосте файла.
///
/// Так тот же файл грузится и приводом (El Torito), и после записи на флешку
/// «как есть» (прошивка читает GPT и берёт ESP).
fn hybridize(iso: iso9660::Image, boot_len: usize, logs: bool, seed: u64) -> Result<Vec<u8>> {
    let sector = SECTOR_SIZE as u64;
    let iso_sectors = (iso.bytes.len() as u64) / sector;
    let esp_first = (iso.boot_sector * iso9660::SECTOR_SIZE) as u64 / sector;
    let esp_last = esp_first + boot_len as u64 / sector - 1;
    let logs_range = logs.then(|| {
        let first_lba = iso_sectors.div_ceil(2048) * 2048;
        gpt::Range { first_lba, last_lba: first_lba + LOGS_PART_BYTES / sector - 1 }
    });
    let end = logs_range.map_or(iso_sectors, |range| range.last_lba + 1);
    let total = (end + gpt::backup_sectors(SECTOR_SIZE)).div_ceil(2048) * 2048;

    let mut bytes = iso.bytes;
    bytes.resize((total * sector) as usize, 0);
    let mut dev = MemDisk::from_vec(bytes)
        .context("не удалось обернуть ISO в диск для разметки")?;

    let mut partitions = vec![PartitionSpec {
        type_guid: gpt::ESP_TYPE,
        unique_guid: Guid::from_entropy(expand(seed, b"freeos-esp-guid")),
        first_lba: esp_first,
        last_lba: esp_last,
        attributes: 0,
        name: "FreeOS ESP",
    }];
    if let Some(range) = logs_range {
        partitions.push(PartitionSpec {
            type_guid: BASIC_DATA_TYPE,
            unique_guid: Guid::from_entropy(expand(seed, b"freeos-logs-guid")),
            first_lba: range.first_lba,
            last_lba: range.last_lba,
            attributes: 0,
            name: "FossAi logs",
        });
    }
    gpt::write(&mut dev, Guid::from_entropy(expand(seed, b"freeos-disk-guid")), &partitions)
        .map_err(|err| anyhow::anyhow!("не удалось записать GPT в системную область ISO: {err}"))?;
    if let Some(range) = logs_range {
        format_logs(&mut dev, range, seed)?;
    }
    Ok(dev.into_vec())
}

/// Можно ли обойтись без пересборки — и если да, довести дело до конца.
///
/// Два разных «не надо пересобирать». Первое очевидно: файл уже лежит там, где
/// нужно. Второе тоньше и появилось вместе с общим номером сборки: содержимое
/// то же, а номер новый — потому что правка была в чужой архитектуре или в
/// другом профиле, и состояние кода изменилось, хотя байты этого образа нет.
/// Тогда файл достаточно **переименовать**: собирать заново семьдесят
/// мегабайт, чтобы получить те же семьдесят мегабайт, незачем.
///
/// Возвращает `true`, если образ уже готов и лежит по нужному пути.
fn reuse(
    build: &version::Build,
    path: &Path,
    stamp_path: &Path,
    stamp: &str,
    what: &str,
    path_of: impl Fn(u32) -> PathBuf,
) -> Result<bool> {
    if !build.unchanged {
        return Ok(false);
    }
    if util::file_len(path).is_some() {
        say!("{what}: актуален, пересборка не нужна ({})", path.display());
        return Ok(true);
    }

    let Some(previous) = build.previous.filter(|number| *number != build.number) else {
        return Ok(false);
    };
    let old_path = path_of(previous);
    if util::file_len(&old_path).is_none() {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("не удалось создать каталог {}", parent.display()))?;
    }
    // Неудача переименования — не отказ: вызывающий просто соберёт образ
    // заново, и результат будет тот же самый, только дороже.
    if fs::rename(&old_path, path).is_err() {
        return Ok(false);
    }
    fs::write(stamp_path, version::stamp_with_build(build.number, stamp))
        .with_context(|| format!("не удалось записать слепок {}", stamp_path.display()))?;
    say!(
        "{what}: содержимое то же, сборка {previous} -> {} ({})",
        build.number,
        path.display()
    );
    Ok(true)
}

/// Убрать образ предыдущей сборки — тот, который только что заменили.
///
/// Иначе каталог сборки набирает по семьдесят мегабайт на каждую правку, а в
/// нём копятся загрузочные образы, отличающиеся только номером, и подключить
/// вчерашний становится так же легко, как сегодняшний. Устаревший образ — это
/// не история, это ловушка: история хранится в git, а образ, собранный из кода,
/// которого больше нет, не подтверждает ничего.
///
/// Занятый файл (например, подключённый к работающей машине) — не отказ сборки:
/// новый образ уже записан, а о лишнем сказано вслух.
fn retire(previous: Option<u32>, current: u32, path_of: impl Fn(u32) -> PathBuf) {
    let Some(previous) = previous.filter(|number| *number != current) else {
        return;
    };
    let path = path_of(previous);
    if util::file_len(&path).is_none() {
        return;
    }
    match fs::remove_file(&path) {
        Ok(()) => say!("  заменяет сборку {previous} ({})", path.display()),
        Err(err) => say!("  сборка {previous} осталась лежать: {err}"),
    }
}

/// Том FAT32 целиком, без таблицы разделов: то, что уедет внутрь ISO.
fn assemble_fat(payload: &[Payload]) -> Result<Vec<u8>> {
    let content: u64 = payload.iter().map(|file| file.data.len() as u64).sum();
    let bytes = esp_size(content);
    let sectors = bytes / SECTOR_SIZE as u64;

    let mut dev = MemDisk::new(sectors)
        .with_context(|| format!("не удалось разместить том на {} МиБ", bytes / (1024 * 1024)))?;

    let seed = content_hash(payload);
    let range = gpt::Range { first_lba: 0, last_lba: sectors - 1 };
    let label = volume_label();
    let mut volume = fat32::format(
        &mut dev,
        range,
        &fat32::FormatOptions {
            label: &label,
            volume_id: (seed >> 32) as u32 ^ seed as u32,
            timestamp: fat32::Timestamp::EPOCH,
        },
    )
    .map_err(|err| anyhow::anyhow!("не удалось отформатировать загрузочный том: {err}"))?;

    for file in payload {
        volume
            .write_file_path(&mut dev, &file.path, &file.data)
            .map_err(|err| anyhow::anyhow!("не удалось записать в том {}: {err}", file.path))?;
    }
    volume
        .finish(&mut dev)
        .map_err(|err| anyhow::anyhow!("не удалось завершить том FAT32: {err}"))?;

    Ok(dev.into_vec())
}

/// Текст, который человек увидит, открыв образ файловым менеджером.
///
/// Существует потому, что ISO попадает к людям, а не только на стенд: носитель
/// без единого читаемого файла выглядит пустым, и первое, что делает
/// получивший его, — проверяет, не скачался ли он битым.
fn iso_readme(arch: Arch, kind: Kind) -> String {
    let what = match kind {
        Kind::System => "the live system: it boots and runs from this medium, writing nothing",
        Kind::Installer => "the installer: it partitions a disk and installs the system onto it",
        Kind::Release => "the live system and the installer in one: a start window asks whether to run the system from this medium (nothing is written to the computer) or to install it",
    };
    format!(
        "FreeOS {version} bootable image ({arch})



         This is {what}.

         

         Boot it in a virtual machine with EFI enabled, or write it to a USB stick.

         The bootloader lives inside an EFI System Partition image referenced by the

         El Torito boot catalog; there is no BIOS boot path, by design.

         

         https://github.com/anomal3/FreeOpenSourseSystemAI

",
        version = crate::version::VERSION,
        arch = arch.name(),
    )
}

/// Печатает, что лежит в образе и как его записать на настоящий носитель.
pub fn describe(arch: Arch, path: &Path, kind: Kind) {
    say!();
    say!("образ готов: {}", path.display());
    say!();
    say!("Запустить в эмуляторе:");
    match kind {
        Kind::System => say!("    cargo xtask run --arch {arch} --image"),
        Kind::Installer => say!("    cargo xtask install --arch {arch}"),
        Kind::Release => say!("    cargo xtask iso --arch {arch} (attach the ISO as a drive of a VM with EFI)"),
    }
    say!();
    say!("Записать на USB-носитель (всё, что на нём было, будет уничтожено):");
    if cfg!(windows) {
        say!("    любым записывателем образов в режиме посекторной записи —");
        say!("    Rufus (режим DD), balenaEtcher, USBImager.");
    } else {
        say!(
            "    sudo dd if={} of=/dev/sdX bs=4M status=progress conv=fsync",
            path.display()
        );
    }
    say!();
    match kind {
        Kind::System => say!(
            "Образ содержит одну таблицу GPT и один раздел ESP; корневого раздела в нём нет —\n\
             корневой ФС у системы пока тоже нет. Разметку с корневым разделом делает установщик."
        ),
        Kind::Installer => say!(
            "На образе лежит установщик (по стандартному пути \\EFI\\BOOT) и переносимая им\n\
             система (в каталоге \\FREEOS). Прошивка запускает установщик, он размечает\n\
             выбранный диск и переносит систему туда."
        ),
        Kind::Release => say!("Один образ: окно выбора <Запустить без установки> / <Установить>."),
    }
}
