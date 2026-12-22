//! Собственно установка: разметка, форматирование и перенос системы.
//!
//! Вся работа с носителем идёт через крейт [`disk`] — тот самый, которым
//! `xtask image` собирает образ на хосте и который там же покрыт тестами. Это
//! главное свойство всей затеи: код, размечающий чужой диск, невозможно
//! отладить на месте, поэтому отлаживать его надо было раньше и в другом
//! месте.
//!
//! # Порядок шагов и точка невозврата
//!
//! До [`Step::Wipe`] на диск не записано ничего: экраны выбора и подтверждения
//! свободно отматываются назад. Первый же вызов [`Step::Wipe`] уничтожает
//! прежнюю разметку, и дальше отменять нечего — поэтому подтверждение стоит
//! прямо перед ним, а не где-то в середине.
//!
//! # Два раздела, две файловые системы
//!
//! На системном разделе EFI обязана быть FAT32 — этого требует спецификация
//! UEFI, и выбора здесь нет. На корневом стоит ext2, и там выбор был: FAT32 не
//! хранит ни `uid`, ни `gid`, ни `mode`, а добавить права после того, как на
//! диске появились пользовательские данные, значит менять формат и мигрировать.
//!
//! Отсюда и разделение содержимого. Загрузчик, ядро и образ RAM-диска лежат на
//! ESP: их читает прошивка и загрузчик, то есть до того, как существует хоть
//! какой-то драйвер FreeOS. Учётная запись и настройки лежат на корневом
//! разделе с правильными правами: их читает уже система.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use disk::gpt::{self, PartitionSpec};
use disk::guid::Guid;
use disk::{BlockDevice, fat32};

use crate::account;
use crate::activity::{self, Phase};
use crate::disks::{Disk, UefiDisk};
use crate::lang::Language;
use crate::logln;
use crate::payload::{self, Payload};

/// Желаемый размер системного раздела EFI.
///
/// 512 МиБ — то, что кладут современные установщики: на ESP со временем
/// оседают не только загрузчик и ядро, но и обновления прошивки, и запасные
/// ядра. Раздел ужимается, если диск мал (см. [`Plan::for_disk`]).
const WANTED_ESP: u64 = 512 * 1024 * 1024;

/// Запас на ESP сверх переносимого — на случай, если диск мал и ESP пришлось
/// ужать до размера полезной нагрузки.
const ESP_SLACK: u64 = 32 * 1024 * 1024;

/// Запас на корне сверх файлов комплекта: каталоги, `/os-release`, ветки
/// состояния и то немногое, что система допишет туда сама.
const ROOT_SLACK: u64 = 16 * 1024 * 1024;

/// Запас на разделе состояния сверх пакетов: метаданные btrfs, `/etc`,
/// первые файлы человека.
const STATE_SLACK: u64 = 256 * 1024 * 1024;

/// На носителе лежит `\FREEOS\SLOTS3.CFG`: разметить диск, как до 14.12.
/// Кладёт её только стенд (`FOSSAI_OLD_SLOTS=1`).
pub static OLD_SLOTS: AtomicBool = AtomicBool::new(false);

/// Метка корневого тома.
const ROOT_LABEL: &str = "FreeOS";

/// Куда и что ставим.
#[derive(Clone, Copy)]
pub struct Plan {
    pub layout: gpt::Layout,
    pub esp_bytes: u64,
    /// Размер **одного** корневого слота. Второй такой же по построению.
    pub root_bytes: u64,
    /// Размер раздела состояния: `/etc`, `/home`, `/var`, `/opt`, `/root`.
    pub state_bytes: u64,
}

/// Отказ установки.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Диск слишком мал под задуманную разметку.
    TooSmall,
    /// Комплект не помещается на корневой раздел этого диска (байты): отказ
    /// при планировании, до того как диск стёрт и копирование началось.
    NoRoom { need: u64, have: u64 },
    /// Носитель отказал.
    Disk,
    /// Не удалось создать корневую файловую систему.
    RootFs,
    /// Не удалось прочитать переносимый файл.
    Payload(payload::Error),
}

impl From<disk::Error> for Error {
    fn from(err: disk::Error) -> Self {
        logln!("[install] block layer failed: {err}");
        match err {
            disk::Error::TooSmall => Error::TooSmall,
            _ => Error::Disk,
        }
    }
}

impl From<ext2::Error> for Error {
    fn from(err: ext2::Error) -> Self {
        logln!("[install] the root filesystem failed: {err}");
        match err {
            ext2::Error::TooSmall => Error::TooSmall,
            _ => Error::RootFs,
        }
    }
}

impl Plan {
    /// Спланировать разметку под конкретный диск.
    ///
    /// `payload` — суммарный объём переносимого: ESP обязан вместить его в
    /// любом случае, даже если ради этого раздел придётся сделать меньше
    /// желаемого.
    ///
    /// # Почему на ESP закладывается вдвое
    ///
    /// Потому что слотов два, и у каждого своё ядро и свой образ RAM-диска.
    /// Обновление кладёт их в файлы неактивного слота — на тот же ESP, рядом с
    /// работающими. Раздел, вмещающий ровно один комплект, сделал бы обновление
    /// невозможным, и выяснилось бы это в момент, когда обновляться уже
    /// понадобилось.
    pub fn for_disk(disk: &Disk, payload: &Payload, keep: &[bool]) -> Result<Self, Error> {
        // Слот держит только систему (14.12): пакеты `.fpk` едут на раздел
        // состояния (`/media` там, см. `write_state`), иначе они раздували бы
        // слот, а после первого обновления всё равно пропадали бы.
        let system: u64 = payload.system_sizes().sum::<u64>() + ROOT_SLACK;
        let packages: u64 = payload.package_sizes(keep).sum();
        let plan = Self::layout_for(disk, payload.esp_bytes(), system)?;
        logln!(
            "[install] system (one slot's content) {} MiB, packages {} MiB, slot {} MiB x 2, state {} MiB",
            system >> 20,
            packages >> 20,
            plan.root_bytes >> 20,
            plan.state_bytes >> 20
        );
        // Пакеты на состоянии: их место плюс запас под метаданные и первые
        // файлы человека.
        let state_need = packages + packages / 16 + STATE_SLACK;
        if state_need > plan.state_bytes {
            logln!("[install] packages do not fit the state partition: need {state_need} bytes, have {}", plan.state_bytes);
            return Err(Error::NoRoom { need: state_need, have: plan.state_bytes });
        }
        let Some(root) = plan.layout.root else { return Ok(plan) };
        // Корень проверяется здесь, при перечислении дисков (27.11): раньше
        // переполнение выяснялось посреди копирования пакетов, и установщик
        // молча висел (Proton + TMNF + OBS на стенде). Оценка — та же
        // геометрия ext2, что получит `ext2::format`, и те же блоки, что займёт
        // каждый файл, плюс запас на каталоги и мелочь (`ROOT_SLACK`).
        let sector = disk.block_size;
        let geometry = ext2::Geometry::plan_on(root.first_lba, root.sectors(), sector)
            .map_err(|_| Error::TooSmall)?;
        let have = geometry.data_bytes();
        let need = payload.system_sizes().map(|len| geometry.file_bytes(len)).sum::<u64>() + ROOT_SLACK;
        logln!(
            "[install] root room on {} {}: need {} MiB, have {} MiB",
            disk.bus,
            disk.size_text(),
            need >> 20,
            have >> 20
        );
        if need > have {
            logln!("[install] not enough room on the root slot: need {need} bytes, have {have}");
            return Err(Error::NoRoom { need, have });
        }
        Ok(plan)
    }

    fn layout_for(disk: &Disk, payload: u64, system: u64) -> Result<Self, Error> {
        let sectors = disk.sectors;
        let sector = disk.block_size as usize;
        let usable = disk.bytes();

        // Половина диска — верхняя граница для ESP. Диск, у которого системный
        // раздел больше корневого, выглядит как ошибка установщика, и на малых
        // носителях именно ей бы и был.
        let wanted = WANTED_ESP.min(usable / 2);
        let needed = payload * 2 + ESP_SLACK;
        let esp_bytes = wanted.max(needed);

        // Слоты - фиксированного размера от системы (`gpt::slot_bytes`, 14.12),
        // состояние - всё остальное.
        // Стенд (23.12): прежняя разметка, слоты по трети диска, — чтобы было на
        // чём проверять «Освободить место, занятое системой».
        let slot_bytes = if OLD_SLOTS.load(Ordering::Relaxed) {
            logln!("[install] OLD SLOT LAYOUT by \\FREEOS\\SLOTS3.CFG: a third of the disk each");
            Some(usable.saturating_sub(esp_bytes + ESP_SLACK) / 3)
        } else {
            gpt::slot_bytes(usable, esp_bytes, system)
        };
        let Some(slot_bytes) = slot_bytes else {
            logln!(
                "[install] the disk is too small: two system slots of {} MiB and 40% for the data do not fit {} MiB",
                (system * gpt::SLOT_TIGHT_TIMES + gpt::SLOT_TIGHT_HEADROOM) >> 20,
                usable >> 20
            );
            return Err(Error::TooSmall);
        };
        let layout = gpt::plan(sectors, sector, esp_bytes, gpt::Scheme::Slots { slot_bytes })?;
        let esp_bytes = layout.esp.bytes(sector);
        if esp_bytes < needed {
            logln!(
                "[install] the disk is too small: ESP would be {} bytes, {needed} needed",
                esp_bytes
            );
            return Err(Error::TooSmall);
        }

        let root_bytes = layout.root.map_or(0, |root| root.bytes(sector));
        let state_bytes = layout.state.map_or(0, |state| state.bytes(sector));
        Ok(Self { layout, esp_bytes, root_bytes, state_bytes })
    }
}

/// Шаг установки — то, что видно человеку на экране хода работ.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wipe,
    Gpt,
    FormatEsp,
    /// Перенос файла; несёт его роль, чтобы подписать строку.
    Copy(payload::What),
    FormatRoot,
    Config,
    Flush,
}

/// Сколько всего шагов — для полосы хода работ.
pub const TOTAL_STEPS: u32 = 7;

/// Настройки, которые установщик записывает на целевой диск.
pub struct Settings<'a> {
    pub language: Language,
    pub keyboard: &'a str,
    pub timezone: &'a str,
    /// Источник соли и идентификаторов GPT.
    pub entropy: u64,
    /// Текущее время в секундах эпохи Unix.
    ///
    /// Передаётся снаружи, а не берётся здесь: часы доступны только через
    /// runtime-сервисы UEFI, о которых крейты разметки знать не должны.
    pub unix_time: u32,
    /// Раздел состояния — ext2 (метка `\FREEOS\STATEEXT.CFG` на носителе).
    /// С 02.11 по умолчанию btrfs (решение Романа): FAT не держит файлов
    /// больше 4 ГиБ, а ext2 после отказа не восстанавливается — btrfs
    /// пишет копией и после сброса открывается на последней фиксации.
    /// ext2 остался откатом для сравнения скорости (см. ROADMAP).
    pub state_ext2: bool,
    /// Which payload items go to the disk (29.11, the wizard's components):
    /// one flag per `Payload::items`; a missing flag means "copy".
    pub keep: &'a [bool],
    /// Extra files for the state partition, path under it and text
    /// (`etc/install.cfg` with the chosen edition and components).
    pub extra_state: &'a [(&'a str, String)],
}

/// Is the payload item `index` to be copied.
fn kept(settings: &Settings, index: usize) -> bool {
    settings.keep.get(index).copied().unwrap_or(true)
}

/// Путь на корневом разделе, куда ложится файл настроек.
const CONFIG_PATH: &str = "etc/system.cfg";

/// Выполнить установку.
///
/// `progress` вызывается перед каждым шагом: экран обязан обновиться до того,
/// как начнётся долгая операция, а не после неё.
pub fn run(
    target: &Disk,
    plan: &Plan,
    payload: &mut Payload,
    settings: &Settings,
    mut progress: impl FnMut(u32, Step, u64),
) -> Result<(), Error> {
    // Bytes of the payload written so far - the wizard's percentages.
    let mut copied = 0u64;
    let mut dev = UefiDisk::open(target).map_err(|status| {
        logln!("[install] cannot open the target disk: {status:?}");
        Error::Disk
    })?;

    logln!(
        "[install] target: {} sectors, ESP {}..{}, root {:?}",
        dev.sector_count(),
        plan.layout.esp.first_lba,
        plan.layout.esp.last_lba,
        plan.layout.root.map(|root| (root.first_lba, root.last_lba)),
    );

    activity::set(Phase::Disk, "");
    progress(0, Step::Wipe, copied);
    gpt::wipe(&mut dev)?;

    progress(1, Step::Gpt, copied);
    let mut partitions = Vec::new();
    // GUID системного раздела нужен дважды: здесь — в таблице разделов, и в
    // самом конце — в загрузочной записи, которая называет раздел именно им.
    // Прошивка ищет раздел по этому числу, а не по номеру: номер меняется от
    // того, что кто-то переразметил диск, а GUID нет.
    let esp_guid = Guid::from_entropy(expand(settings.entropy, b"freeos-esp"));
    partitions.push(PartitionSpec {
        type_guid: gpt::ESP_TYPE,
        unique_guid: esp_guid,
        first_lba: plan.layout.esp.first_lba,
        last_lba: plan.layout.esp.last_lba,
        attributes: 0,
        name: "FreeOS ESP",
    });
    if let Some(root) = plan.layout.root {
        partitions.push(PartitionSpec {
            type_guid: gpt::FREEOS_ROOT_TYPE,
            unique_guid: Guid::from_entropy(expand(settings.entropy, b"freeos-root")),
            first_lba: root.first_lba,
            last_lba: root.last_lba,
            attributes: 0,
            name: "FreeOS root A",
        });
    }
    if let Some(root_b) = plan.layout.root_b {
        partitions.push(PartitionSpec {
            type_guid: gpt::FREEOS_ROOT_B_TYPE,
            unique_guid: Guid::from_entropy(expand(settings.entropy, b"freeos-root-b")),
            first_lba: root_b.first_lba,
            last_lba: root_b.last_lba,
            attributes: 0,
            name: "FreeOS root B",
        });
    }
    if let Some(state) = plan.layout.state {
        partitions.push(PartitionSpec {
            type_guid: gpt::FREEOS_STATE_TYPE,
            unique_guid: Guid::from_entropy(expand(settings.entropy, b"freeos-state")),
            first_lba: state.first_lba,
            last_lba: state.last_lba,
            attributes: 0,
            name: "FreeOS state",
        });
    }
    gpt::write(
        &mut dev,
        Guid::from_entropy(expand(settings.entropy, b"freeos-disk")),
        &partitions,
    )?;

    progress(2, Step::FormatEsp, copied);
    let mut volume = fat32::format(
        &mut dev,
        plan.layout.esp,
        &fat32::FormatOptions {
            label: "FREEOS ESP",
            volume_id: (settings.entropy >> 32) as u32 ^ settings.entropy as u32,
            timestamp: now(),
        },
    )?;

    // Файлы читаются и записываются по одному: образ RAM-диска — сорок
    // мегабайт, и держать в памяти сразу все три значило бы требовать памяти
    // втрое больше без всякой на то причины.
    for index in 0..payload.items.len() {
        let (what, target_path, size) = {
            let item = &payload.items[index];
            (item.what, item.target, item.size)
        };
        // На ESP едет только то, что читает прошивка. Программы, пакеты и
        // ключи — ниже, на разделы, где есть права.
        if what.on_root() {
            continue;
        }
        // Ядро и образ RAM-диска ложатся под именем **слота A**, а не под
        // общим. Общее имя означало бы, что обновление, положившее второй
        // комплект, вынуждено переписать первый, — то есть что откатываться
        // некуда.
        let target_path = match what {
            payload::What::Kernel => KERNEL_A,
            payload::What::Initrd => INITRD_A,
            _ => target_path,
        };
        activity::set(if what == payload::What::Bootloader { Phase::Bootloader } else { Phase::Copy }, target_path);
        progress(3, Step::Copy(what), copied);
        logln!("[install] copying {} -> \\{target_path} ({size} bytes)", what.tag());
        let data = payload.read(index).map_err(Error::Payload)?;
        volume.write_file_path(&mut dev, target_path, &data)?;
        // Освобождаем сразу: следующий файл может оказаться крупнее.
        drop(data);
        copied += size;
    }

    // Запись о слотах. Создаётся здесь и только здесь: загрузчик её правит, но
    // завести не вправе — система, у которой запись появилась сама, объявила бы
    // слоты там, где их не размечали.
    //
    // Свежая установка помечена подтверждённой: возвращаться ей некуда, второй
    // слот пуст, и счётчик попыток без запасного слота был бы обещанием отката,
    // которого не существует.
    let mut record = [0u8; slots::FILE_SIZE];
    slots::State::fresh().write(&mut record);
    volume.write_file_path(&mut dev, slots::PATH_UNIX, &record)?;
    logln!("[install] slots: {} written, slot A active and confirmed", slots::PATH_UNIX);

    volume.finish(&mut dev)?;

    // Корневой раздел. Его отсутствие — не отказ: на диске, где под него не
    // хватило места, система всё равно загрузится, просто учётной записи ей
    // будет негде взять. Сказать об этом в журнале честнее, чем прервать
    // установку, которая почти удалась.
    let Some(root) = plan.layout.root else {
        logln!("[install] no root partition: the account has nowhere to go");
        progress(6, Step::Flush, copied);
        dev.flush()?;
        return Ok(());
    };

    activity::set(Phase::Disk, "");
    progress(4, Step::FormatRoot, copied);
    let ext2_options = ext2::FormatOptions {
        label: ROOT_LABEL,
        uuid: expand(settings.entropy, b"freeos-root-fs"),
        time: settings.unix_time,
    };
    let mut fs = ext2::format(&mut dev, root.first_lba, root.sectors(), &ext2_options)?;
    // Том помечается используемым на всё время установки. Прерванная установка
    // — это ровно тот случай, ради которого признак существует: файлов на томе
    // не хватает, счётчики не сброшены, и следующая загрузка обязана об этом
    // знать, а не считать полуготовый раздел исправным.
    fs.mark_dirty(&mut dev)?;
    logln!(
        "[install] root: ext2, {} blocks of {} bytes in {} group(s)",
        fs.geometry().blocks,
        fs.geometry().block_size.bytes(),
        fs.geometry().groups,
    );

    activity::set(Phase::Config, "");
    progress(5, Step::Config, copied);

    // Точки монтирования. Пустые каталоги на корне, за которыми при работе
    // системы стоит раздел состояния — ровно так же, как в любом Unix. Без них
    // `ls /` не показал бы ни `/etc`, ни `/home`: смонтированная ветка видна
    // потому, что каталог под ней существует.
    for branch in STATE_BRANCHES {
        fs.create_dir_path(&mut dev, branch, 0o755, 0, 0)?;
    }

    // Версия образа. Лежит в корне, а не в `/etc`, и это не небрежность:
    // `/etc` принадлежит состоянию и переживает обновление, а этот файл
    // описывает **образ** и обязан заменяться вместе с ним.
    fs.write_file_path(
        &mut dev,
        OS_RELEASE_PATH,
        os_release_text(payload.build_number()).as_bytes(),
        0o644,
        0,
        0,
    )?;

    // Доверенные ключи обновления. Лежат в корне рядом с `/os-release` и по той
    // же причине: оба описывают образ, а не машину, и оба заменяются вместе с
    // ним. На разделе состояния им не место — он переживает обновление, и новая
    // версия не смогла бы принести новый ключ.
    for index in 0..payload.items.len() {
        if payload.items[index].what != payload::What::Keys {
            continue;
        }
        activity::set(Phase::Copy, "os-keys");
        progress(5, Step::Copy(payload::What::Keys), copied);
        let data = payload.read(index).map_err(Error::Payload)?;
        logln!("[install] copying update keys -> /os-keys ({} bytes)", data.len());
        fs.write_file_path(&mut dev, "os-keys", &data, 0o644, 0, 0)?;
        copied += data.len() as u64;
    }

    // Эталонные настройки. Лежат в корневом образе, а не на разделе состояния,
    // и это главное решение фазы 39 про настройки: `/etc` живёт на состоянии,
    // обновление до него не дотягивается — умолчание, положенное туда,
    // осталось бы там навсегда, и новая служба не запустилась бы ни у кого.
    // Читается это так: сначала `/etc/<имя>`, потом отсюда.
    fs.create_dir_path(&mut dev, "usr", 0o755, 0, 0)?;
    fs.create_dir_path(&mut dev, "usr/share", 0o755, 0, 0)?;
    fs.create_dir_path(&mut dev, "usr/share/defaults", 0o755, 0, 0)?;
    fs.create_dir_path(&mut dev, "usr/share/defaults/etc", 0o755, 0, 0)?;
    // Своя среда .NET — рядом, тем же шагом (см. `payload::DOTNET`).
    fs.create_dir_path(&mut dev, "usr/share/dotnet", 0o755, 0, 0)?;
    fs.create_dir_path(&mut dev, "usr/share/dotnet/samples", 0o755, 0, 0)?;
    // Темы значков (22.11, `payload::ICONS`).
    fs.create_dir_path(&mut dev, "usr/share/icons", 0o755, 0, 0)?;
    // Галерея обоев (22.11, `payload::WALLS`).
    fs.create_dir_path(&mut dev, "usr/share/wallpapers", 0o755, 0, 0)?;
    for index in 0..payload.items.len() {
        if payload.items[index].what != payload::What::Defaults {
            continue;
        }
        let target = payload.items[index].target;
        activity::set(Phase::Copy, target);
        progress(5, Step::Copy(payload::What::Defaults), copied);
        let data = payload.read(index).map_err(Error::Payload)?;
        logln!("[install] copying default settings -> /{target} ({} bytes)", data.len());
        fs.write_file_path(&mut dev, target, &data, 0o644, 0, 0)?;
        copied += data.len() as u64;
    }

    // Программы. `/bin` принадлежит root и открыт всем на чтение и проход, сами
    // программы — `0755`: запускать их вправе кто угодно, менять — никто, кроме
    // root. Ровно так же выглядит любой Unix, и не по традиции: право менять
    // исполняемый файл — это право исполнять что угодно от чужого имени.
    fs.create_dir_path(&mut dev, "bin", 0o755, 0, 0)?;
    let mut programs = 0usize;
    for index in 0..payload.items.len() {
        let (what, name, size) = {
            let item = &payload.items[index];
            (item.what, item.target, item.size)
        };
        if what != payload::What::Program {
            continue;
        }
        activity::set(Phase::Copy, name);
        progress(5, Step::Copy(what), copied);
        logln!("[install] copying program -> /bin/{name} ({size} bytes)");
        let data = payload.read(index).map_err(Error::Payload)?;
        fs.write_file_path(&mut dev, &format!("bin/{name}"), &data, 0o755, 0, 0)?;
        drop(data);
        copied += size;
        programs += 1;
    }
    logln!("[install] root: {programs} program(s) in /bin");
    // Names of the native shell utilities (21.12): `#!/bin/coreutils` stubs
    // (`xtask/src/nativeutils.rs`), when `/bin/coreutils` came.
    if payload.items.iter().any(|item| item.what == payload::What::Program && item.target == "coreutils") {
        for dir in ["usr/lib", "usr/lib/coreutils", "usr/lib/coreutils/bin"] {
            fs.create_dir_path(&mut dev, dir, 0o755, 0, 0)?;
        }
        let names = include_str!("../../../ports/nativeutils/NAMES").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
        for name in names {
            fs.write_file_path(&mut dev, &format!("usr/lib/coreutils/bin/{name}"), b"#!/bin/coreutils\n", 0o755, 0, 0)?;
        }
    }

    // `/media` на корне - пустая точка монтирования (14.12): пакеты `.fpk`
    // лежат на разделе состояния (`write_state`), ядро показывает их под
    // `/media` вместе с тем, что лежит в этом каталоге слота. Слот держит
    // только систему: пакеты раздували бы его на гигабайты, а после первого
    // обновления (образ корня их не несёт) всё равно пропадали бы.
    fs.create_dir_path(&mut dev, "media", 0o755, 0, 0)?;

    fs.flush_everywhere(&mut dev)?;
    fs.mark_clean(&mut dev)?;

    // Раздел состояния. Всё, что переживает обновление системы, живёт здесь —
    // и именно поэтому учётная запись, настройки и домашний каталог пишутся
    // сюда, а не в корень.
    if let Some(state) = plan.layout.state {
        activity::set(Phase::Config, "");
        write_state(&mut dev, state, payload, settings, &mut copied, &mut progress)?;
    } else {
        logln!("[install] no state partition: /etc and /home stay on the root volume");
    }

    // Второй слот. Не форматируется — обновлению всё равно предстоит записать
    // туда образ целиком, — но затирается его суперблок: раздел, на котором
    // лежат остатки чужой файловой системы, система при откате приняла бы за
    // свою и попыталась бы смонтировать.
    if let Some(root_b) = plan.layout.root_b {
        wipe_superblock(&mut dev, root_b)?;
        logln!("[install] slot B: reserved and left empty until the first update");
    }

    activity::set(Phase::Finish, "");
    progress(6, Step::Flush, copied);
    dev.flush()?;
    activity::set(Phase::Bootloader, "");

    // Запись о загрузке заводится **после** того, как всё записано и сброшено:
    // прошивка, перечитавшая её раньше времени, указывала бы на раздел, которого
    // ещё нет. Отказ здесь установку не отменяет — почему, сказано в заголовке
    // `crate::bootentry`.
    let registered = crate::bootentry::register(target, plan.layout.esp, esp_guid).is_some();
    if !registered {
        logln!("[install] no boot entry: eject the medium, or the firmware will find it first");
    }

    logln!("[install] finished");
    Ok(())
}

/// Ветки, которые обслуживает раздел состояния.
///
/// Список обязан совпадать с `STATE_BRANCHES` в ядре: там он говорит, куда
/// направлять пути, здесь — где эти каталоги создать. Оба короткие и оба на
/// виду, потому что расхождение выглядело бы как пропавший каталог.
const STATE_BRANCHES: [&str; 5] = ["etc", "home", "var", "opt", "root"];

/// Путь к файлу с версией образа.
const OS_RELEASE_PATH: &str = "os-release";

/// Имена ядра и образа RAM-диска слота A на ESP.
const KERNEL_A: &str = "kernel-a.elf";
const INITRD_A: &str = "initrd-a.img";

/// Заполнить раздел состояния.
fn write_state(
    dev: &mut UefiDisk,
    range: gpt::Range,
    payload: &mut Payload,
    settings: &Settings,
    copied: &mut u64,
    progress: &mut impl FnMut(u32, Step, u64),
) -> Result<(), Error> {
    progress(5, Step::Config, u64::MAX);
    let uuid = expand(settings.entropy, b"freeos-state-fs");
    let bytes = range.sectors() * dev.sector_size() as u64;
    // btrfs — по умолчанию (02.11); ext2 — по метке на носителе и на
    // разделе меньше, чем btrfs берёт.
    let mut fs = if settings.state_ext2 || bytes < btrfs::MIN_VOLUME_BYTES {
        let options = ext2::FormatOptions { label: STATE_LABEL, uuid, time: settings.unix_time };
        let mut fs = ext2::format(dev, range.first_lba, range.sectors(), &options)?;
        fs.mark_dirty(dev)?;
        logln!(
            "[install] state: ext2, {} blocks of {} bytes",
            fs.geometry().blocks,
            fs.geometry().block_size.bytes(),
        );
        StateFs::Ext2(fs)
    } else {
        let options = btrfs::FormatOptions { label: STATE_LABEL, uuid, time: u64::from(settings.unix_time) };
        btrfs::format(dev, range.first_lba, range.sectors(), &options).map_err(state_error)?;
        let writer = btrfs::Writer::open(dev, range.first_lba).map_err(state_error)?;
        logln!("[install] state: btrfs, {} MiB", bytes / (1024 * 1024));
        StateFs::Btrfs(writer, u64::from(settings.unix_time))
    };
    let fs = &mut fs;

    // Учётной записи здесь нет (06.12): имя и пароль спрашивает первая
    // настройка установленной системы (`ui/oobe.rs`) и сама пишет
    // `/etc/passwd` и `/home/<имя>`. Признак «система установлена, записи ещё
    // нет» — `/etc/install.cfg` без `/etc/passwd`.
    fs.create_dir_path(dev, "etc", 0o755, 0, 0)?;
    fs.write_file_path(
        dev,
        CONFIG_PATH,
        config_text(settings).as_bytes(),
        0o644,
        0,
        0,
    )?;
    // Описания служб здесь **нет** — с фазы 39 оно приезжает с образом, в
    // `/usr/share/defaults/etc/services`. Раньше установщик писал его сюда, на
    // раздел состояния, и это было ошибкой ровно того рода, которую видно
    // только через обновление: список служб замирал на версии, которую
    // поставили, и новая служба не запускалась ни у кого. Человек по-прежнему
    // может положить свой `/etc/services` — он читается первым.

    // `/home` остаётся за root: иначе первый заведённый пользователь смог бы
    // удалить домашний каталог второго. Домашний каталог человека (и его
    // `notes.txt`) создаёт первая настройка: каталог принадлежит ему, а не
    // root, иначе первое, что он обнаружит, — что ему некуда писать.
    fs.create_dir_path(dev, "home", 0o755, 0, 0)?;

    // Домашний каталог суперпользователя, закрытый от всех: `0700`, владелец
    // root. Файл внутри намеренно оставлен читаемым всем — `0644`. Пара
    // существует затем, чтобы разница между «проверили файл» и «прошли по
    // пути» была видна: права файла разрешают чтение, а каталог не пускает,
    // и правильный ответ системы — отказ.
    fs.create_dir_path(dev, "root", 0o700, 0, 0)?;
    fs.write_file_path(
        dev,
        "root/notes.txt",
        b"This file is world-readable and lives in a directory that is not.\n",
        0o644,
        0,
        0,
    )?;

    // `/var/lib/pkg` — реестр установленного, `/opt` — сами пакеты. Владелец у
    // обоих не root, а заведённая учётная запись, и это осознанное решение: в
    // этой системе нет ни `su`, ни входа под другим именем, то есть человек за
    // терминалом — это и есть тот единственный, кто вправе ставить пакеты.
    // Оставить каталоги за root значило бы, что `pkg install` не работает
    // вообще ни у кого.
    fs.create_dir_path(dev, "var", 0o755, 0, 0)?;
    fs.create_dir_path(dev, "var/lib", 0o755, 0, 0)?;
    fs.create_dir_path(
        dev,
        "var/lib/pkg",
        0o755,
        account::FIRST_UID,
        account::FIRST_UID,
    )?;
    fs.create_dir_path(dev, "opt", 0o755, account::FIRST_UID, account::FIRST_UID)?;

    // Кеш шрифтов fontconfig (фаза 61b) — по той же причине за учётной
    // записью: сама fontconfig пишет его при первом же поиске шрифта, от имени
    // запустившей программы, и без каталога, куда можно писать, на каждом
    // запуске жалуется «No writable cache directories» и сканирует шрифты
    // заново.
    fs.create_dir_path(dev, "var/cache", 0o755, 0, 0)?;
    fs.create_dir_path(
        dev,
        "var/cache/fontconfig",
        0o755,
        account::FIRST_UID,
        account::FIRST_UID,
    )?;

    for (path, text) in settings.extra_state {
        fs.write_file_path(dev, path, text.as_bytes(), 0o644, 0, 0)?;
        logln!("[install] state: /{path} written ({} bytes)", text.len());
    }

    logln!("[install] state: /etc/system.cfg, /home (no account: the first start asks for it), /opt");

    // Образцовые пакеты (14.12: на состоянии, не в слоте). Каталог `/media`
    // на этом томе ядро накладывает на `/media` корня (`fs::mount_union_at`),
    // так что пути `/media/<пакет>.fpk` у `pkg`, `drvd` и первой настройки
    // прежние.
    fs.create_dir_path(dev, "media", 0o755, 0, 0)?;
    let mut packages = 0usize;
    for index in 0..payload.items.len() {
        let (what, name, size) = {
            let item = &payload.items[index];
            (item.what, item.target, item.size)
        };
        if what != payload::What::Package {
            continue;
        }
        if !kept(settings, index) {
            logln!("[install] package /media/{name} not chosen, skipped");
            continue;
        }
        activity::set(Phase::Copy, name);
        progress(5, Step::Copy(what), *copied);
        logln!("[install] copying package -> /media/{name} ({size} bytes) on the state partition");
        // Кусками по 8 МиБ (12.11): пакет целиком в память установщика не
        // помещается (Proton - полтора гигабайта при 512 МиБ машины).
        let path = format!("media/{name}");
        let file = fs.create_file(dev, &path)?;
        let base = *copied;
        let mut failed = None;
        payload
            .read_chunks(index, 8 << 20, |offset, chunk| {
                if let Err(err) = fs.write_at(dev, file, offset, chunk) {
                    failed = Some(err);
                    return Err(payload::Error::NoVolume);
                }
                // The screen follows big packages chunk by chunk: Proton is
                // a minute and a half of one file.
                progress(5, Step::Copy(what), base + offset + chunk.len() as u64);
                Ok(())
            })
            .or_else(|err| if failed.is_some() { Ok(()) } else { Err(err) })
            .map_err(Error::Payload)?;
        if let Some(err) = failed {
            return Err(err);
        }
        // btrfs: фиксировать после каждого пакета, чтобы изменения дерева не
        // копились в памяти установщика на гигабайты данных.
        fs.checkpoint(dev)?;
        *copied += size;
        packages += 1;
    }
    logln!("[install] state: {packages} package(s) in /media");

    fs.finish(dev)
}

/// Файл на разделе состояния, открытый под запись кусками.
#[derive(Clone, Copy)]
enum FileRef {
    Ext2(u32),
    Btrfs(u64),
}

/// Раздел состояния, который заполняет установщик: ext2 или btrfs.
enum StateFs {
    Ext2(ext2::Editor),
    /// Писатель и время для всех создаваемых.
    Btrfs(btrfs::Writer, u64),
}

impl StateFs {
    fn create_dir_path(&mut self, dev: &mut UefiDisk, path: &str, mode: u16, uid: u32, gid: u32) -> Result<(), Error> {
        match self {
            StateFs::Ext2(fs) => {
                fs.create_dir_path(dev, path, mode, uid, gid)?;
            }
            StateFs::Btrfs(writer, time) => {
                let attrs = btrfs::Attributes { mode, uid, gid, time: *time };
                writer.create_dir_path(dev, path, &attrs).map_err(state_error)?;
            }
        }
        Ok(())
    }

    fn write_file_path(
        &mut self,
        dev: &mut UefiDisk,
        path: &str,
        data: &[u8],
        mode: u16,
        uid: u32,
        gid: u32,
    ) -> Result<(), Error> {
        match self {
            StateFs::Ext2(fs) => {
                fs.write_file_path(dev, path, data, mode, uid, gid)?;
            }
            StateFs::Btrfs(writer, time) => {
                let attrs = btrfs::Attributes { mode, uid, gid, time: *time };
                writer.write_file_path(dev, path, data, &attrs).map_err(state_error)?;
            }
        }
        Ok(())
    }

    /// Пустой файл с правами `0644` у root - под запись кусками.
    fn create_file(&mut self, dev: &mut UefiDisk, path: &str) -> Result<FileRef, Error> {
        match self {
            StateFs::Ext2(fs) => Ok(FileRef::Ext2(fs.write_file_path(dev, path, &[], 0o644, 0, 0)?)),
            StateFs::Btrfs(writer, time) => {
                let attrs = btrfs::Attributes { mode: 0o644, uid: 0, gid: 0, time: *time };
                Ok(FileRef::Btrfs(writer.write_file_path(dev, path, &[], &attrs).map_err(state_error)?))
            }
        }
    }

    fn write_at(&mut self, dev: &mut UefiDisk, file: FileRef, offset: u64, data: &[u8]) -> Result<(), Error> {
        match (self, file) {
            (StateFs::Ext2(fs), FileRef::Ext2(file)) => {
                fs.write_at(dev, file, offset, data)?;
            }
            (StateFs::Btrfs(writer, time), FileRef::Btrfs(number)) => {
                let mut done = 0usize;
                while done < data.len() {
                    let wrote = writer
                        .write_at(dev, number, offset + done as u64, &data[done..], *time)
                        .map_err(state_error)?;
                    if wrote == 0 {
                        return Err(Error::Disk);
                    }
                    done += wrote;
                }
            }
            _ => return Err(Error::Disk),
        }
        Ok(())
    }

    /// btrfs - фиксация без сброса кэша; ext2 пишет сразу.
    fn checkpoint(&mut self, dev: &mut UefiDisk) -> Result<(), Error> {
        if let StateFs::Btrfs(writer, _) = self {
            writer.commit(dev).map_err(state_error)?;
        }
        Ok(())
    }

    /// Довести до носителя: ext2 — сброс и метка «закрыт чисто», btrfs —
    /// фиксация (смена суперблока) и сброс кэша диска.
    fn finish(&mut self, dev: &mut UefiDisk) -> Result<(), Error> {
        match self {
            StateFs::Ext2(fs) => {
                fs.flush_everywhere(dev)?;
                fs.mark_clean(dev)?;
            }
            StateFs::Btrfs(writer, _) => {
                writer.commit(dev).map_err(state_error)?;
                dev.flush()?;
            }
        }
        Ok(())
    }
}

/// Отказ btrfs на разделе состояния.
fn state_error(err: btrfs::Error) -> Error {
    logln!("[install] the state filesystem (btrfs) failed: {err}");
    match err {
        btrfs::Error::TooSmall => Error::TooSmall,
        _ => Error::RootFs,
    }
}

/// Затереть суперблок раздела.
///
/// Два сектора по смещению 1024 — там лежит суперблок ext2. Не форматирование:
/// слот B всё равно получит образ целиком при первом обновлении, и тратить на
/// него минуты записи inode-таблиц незачем. А вот остатки чужой файловой
/// системы стереть обязательно — иначе откат на пустой слот выглядел бы как
/// откат на систему.
fn wipe_superblock(dev: &mut UefiDisk, range: gpt::Range) -> Result<(), Error> {
    let sector = dev.sector_size() as u64;
    let offset = 1024 / sector;
    let count = (2048 / sector).max(1);
    disk::zero_sectors(dev, range.first_lba + offset, count)?;
    Ok(())
}

/// Метка тома состояния.
const STATE_LABEL: &str = "FreeOS state";

/// Текста служб здесь больше нет.
///
/// До фазы 39 он лежал константой в этом файле — второй копией того, что
/// хранится в `initrd/usr/share/defaults/etc/services`, — и обе копии полагалось
/// держать одинаковыми вручную. Теперь установщик **переносит** тот самый файл с
/// носителя (`\FREEOS\SERVICES`) в корневой образ, и копия ровно одна.
const _: () = ();

/// Содержимое `/os-release`.
///
/// With the build number of the medium (03.12): `0.9.1155`, the same string
/// an update image carries (`xtask repo`), so the kernel shows it in «О
/// системе» and `sysupdate` compares like with like. A medium without
/// `\FREEOS\BUILD` keeps the crate version, as before.
fn os_release_text(build: u32) -> String {
    let mut out = String::new();
    out.push_str("# FossAi release, written by the installer\n");
    if build == 0 {
        out.push_str(&format!("version={}\n", env!("CARGO_PKG_VERSION")));
    } else {
        out.push_str(&format!("version={}.{}.{build}\n", env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")));
    }
    out
}

/// Содержимое файла настроек.
fn config_text(settings: &Settings) -> String {
    let mut out = String::new();
    out.push_str("# FossAi system configuration, written by the installer\n");
    out.push_str(&format!("language={}\n", settings.language.tag()));
    out.push_str(&format!("keyboard={}\n", settings.keyboard));
    out.push_str(&format!("timezone={}\n", settings.timezone));
    // `user=` and `home=` are added by the first-run setup together with the
    // account (`signin::create_account`).
    out
}

/// Текущее время прошивки в виде метки FAT.
///
/// Часы прошивки могут быть не выставлены — тогда метка окажется эпохой FAT.
/// Это не повод прерывать установку: неверная дата у файла не мешает ничему, а
/// отказ из-за неё был бы совершенно непропорционален.
fn now() -> fat32::Timestamp {
    match uefi::runtime::get_time() {
        Ok(time) => fat32::Timestamp::new(
            time.year(),
            time.month(),
            time.day(),
            time.hour(),
            time.minute(),
            time.second(),
        ),
        Err(err) => {
            logln!("[install] the firmware clock is unavailable ({err:?}), using the FAT epoch");
            fat32::Timestamp::EPOCH
        }
    }
}

/// Текущее время в секундах эпохи Unix.
///
/// Ноль, если часов нет: файл с датой 1970 года выглядит странно, но это
/// честнее выдуманной даты и не мешает ничему.
/// Календарная арифметика вынесена в крейт `calendar`, потому что теперь она
/// нужна и ядру: время суток система получает от прошивки через загрузчик.
/// Копия этих тридцати строк в третьем месте разошлась бы с остальными ровно в
/// той мере, в какой её потом правили бы порознь.
#[must_use]
pub fn unix_now() -> u32 {
    let Ok(time) = uefi::runtime::get_time() else {
        return 0;
    };
    let civil = calendar::DateTime::new(
        i32::from(time.year()),
        time.month(),
        time.day(),
        time.hour(),
        time.minute(),
        time.second(),
    );
    u32::try_from(civil.to_unix()).unwrap_or(0)
}

/// Растянуть 64-битное зерно в 16 байт под GUID, подмешав назначение.
///
/// Соль нужна, чтобы идентификаторы диска и разделов не совпали между собой:
/// совпадающие GUID — законный повод для утилит счесть разметку испорченной.
fn expand(seed: u64, salt: &[u8]) -> [u8; 16] {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in salt {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let high = seed ^ hash;
    let low = seed.rotate_left(29) ^ hash.rotate_left(7);
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&high.to_be_bytes());
    out[8..].copy_from_slice(&low.to_be_bytes());
    out
}
