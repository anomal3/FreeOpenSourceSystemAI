//! Пути внутри проекта.
//!
//! Всё считается от `CARGO_MANIFEST_DIR` самого xtask, а не от текущей рабочей
//! директории: `cargo xtask` можно запустить из любого подкаталога workspace.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use crate::arch::Arch;

thread_local! {
    /// Номер воркера, которому принадлежит этот поток.
    ///
    /// `None` — обычный однопоточный запуск: все пути такие же, какими были до
    /// появления параллельного прогона.
    static WORKER: Cell<Option<u16>> = const { Cell::new(None) };
}

/// Отдать текущий поток воркеру с этим номером.
///
/// Зовётся один раз, первым делом в потоке воркера. Номер хранится в потоке, а
/// не передаётся аргументом, и это осознанный размен: путь к образу диска
/// вычисляют полтора десятка функций в пяти модулях, и протащить номер через
/// все их подписи означало бы дописать по аргументу в каждую — включая те, что
/// к стенду отношения не имеют вовсе (`cargo xtask image`). Принадлежность
/// потоку здесь настоящая: воркер — это и есть поток, а всё, что он строит,
/// строится **для него**.
pub fn set_worker(index: u16) {
    WORKER.with(|slot| slot.set(Some(index)));
}

/// Номер воркера этого потока.
pub fn worker() -> Option<u16> {
    WORKER.with(Cell::get)
}

/// Каталог изменяемых артефактов **этого** воркера.
///
/// Всё, что прогон переписывает — ESP, NVRAM, образы дисков, целевой диск,
/// контейнеры обновлений, — обязано лежать здесь, а не в общем `build/`.
/// Причина простая: два воркера, пишущие в один файл, дают не «медленно», а
/// «сценарий проверил чужой образ», и заметить это по журналу нельзя.
///
/// Что остаётся общим и почему: собранные cargo бинарники и `initrd-*.img`
/// (в параллельном прогоне они только читаются — собраны до его начала),
/// журналы и снимки стенда (имена уникальны: сценарий-арх-профиль), ключи
/// подписи и SSH/TLS (заводятся до развилки), счётчик сборок.
pub fn work_dir() -> PathBuf {
    match worker() {
        Some(index) => build_dir().join(format!("w{index}")),
        None => build_dir(),
    }
}

/// Корень workspace: каталог на уровень выше `xtask/`.
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("у каталога xtask всегда есть родитель — корень workspace")
        .to_path_buf()
}

/// Каталог артефактов cargo с учётом возможного `CARGO_TARGET_DIR`.
pub fn target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(value) if !value.is_empty() => {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                workspace_root().join(path)
            }
        }
        _ => workspace_root().join("target"),
    }
}

/// Каталог, куда cargo кладёт артефакты конкретной пары (триплет, профиль).
pub fn artifact_dir(triple: &str, release: bool) -> PathBuf {
    target_dir().join(triple).join(profile_dir_name(release))
}

/// Манифест крейта из `crates/`. Нужен только для диагностики: по его наличию
/// отличаем «крейт ещё не написан» от «крейт есть, но не собрался».
pub fn crate_manifest(package: &str) -> PathBuf {
    workspace_root()
        .join("crates")
        .join(package)
        .join("Cargo.toml")
}

/// Упомянут ли `crates/<package>` в корневом Cargo.toml.
///
/// Тоже чистая диагностика, поэтому хватает поиска подстроки вместо разбора
/// TOML: цена ошибки — неточная подсказка, а не неверная сборка. При любых
/// сомнениях (файл не читается) отвечаем «да», чтобы не сбивать с толку.
pub fn is_workspace_member(package: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(workspace_root().join("Cargo.toml")) else {
        return true;
    };
    text.contains(&format!("crates/{package}"))
}

/// Каталог артефактов xtask (ESP, копии прошивок, будущие образы дисков).
/// Он в .gitignore и полностью удаляется командой `clean`.
pub fn build_dir() -> PathBuf {
    workspace_root().join("build")
}

/// Каталог с результатами прогонов стенда: журналы и снимки экрана.
///
/// Внутри `build/`, то есть в .gitignore. Журнал прогона — не артефакт проекта,
/// а свидетельство одного запуска; хранить их в истории значит хранить мегабайты
/// снимков, которые перестают что-либо значить на следующем коммите.
///
/// `FOSSAI_TEST_DIR` (21.12) - свой каталог вместо общего `build/test`:
/// агенты на одном ПК гоняют сценарии одновременно, и снимки с журналами
/// одних имён в общем каталоге обрезали бы друг друга. Относительный путь -
/// от корня проекта.
pub fn test_dir() -> PathBuf {
    if let Some(own) = std::env::var_os("FOSSAI_TEST_DIR").filter(|value| !value.is_empty()) {
        let own = PathBuf::from(own);
        return if own.is_absolute() { own } else { workspace_root().join(own) };
    }
    build_dir().join("test")
}

/// Снимки экрана сценариев (PNG) — в `photos/tests` в корне проекта, рядом с
/// остальными снимками проекта (правило владельца); журналы прогона и сырые
/// PPM остаются в `build/test`. Каталог `photos` в git не попадает.
pub fn shots_dir() -> PathBuf {
    workspace_root().join("photos").join("tests")
}

/// PNG для сырого снимка `build/test/<имя>.ppm`: то же имя в [`shots_dir`].
pub fn shot_png(ppm: &std::path::Path) -> PathBuf {
    let name = ppm.with_extension("png");
    let name = name.file_name().map(|n| n.to_owned()).unwrap_or_default();
    shots_dir().join(name)
}

/// Каталог, который отдаётся QEMU как FAT-раздел ESP.
/// Разделён по архитектурам, чтобы `BOOTX64.EFI` от прошлой сборки не оставался
/// рядом с `BOOTAA64.EFI` и не путал ни прошивку, ни пользователя.
pub fn esp_dir(arch: Arch) -> PathBuf {
    work_dir().join("esp").join(arch.name())
}

/// Каталог для изменяемых копий прошивки (NVRAM, дополненные до 64 MiB образы).
pub fn firmware_dir(arch: Arch) -> PathBuf {
    work_dir().join("firmware").join(arch.name())
}

/// Каталог с исходным содержимым RAM-диска.
///
/// Всё, что здесь лежит, попадает в `initrd.img` рекурсивно и как есть: чтобы
/// добавить файл в демонстрацию, достаточно положить его сюда, править xtask
/// не требуется.
pub fn initrd_source_dir() -> PathBuf {
    workspace_root().join("initrd")
}

/// Готовый образ RAM-диска.
///
/// Лежит в корне `build/`, но **имя несёт архитектуру и профиль**, и это не
/// украшение. В образ уезжает `/bin` — программы, собранные под конкретную
/// машину конкретным профилем; общее имя `initrd.img` означало, что четыре
/// разных образа по очереди затирают друг друга. Пока стенд собирал их прямо
/// перед каждым сценарием, это лишь стоило пересборки на каждой смене
/// конфигурации. Прогон в несколько потоков собирает всё заранее и потом
/// только читает — и вот там общее имя стало бы прямым дефектом: сценарий на
/// x86-64 получил бы `/bin` от ARM.
pub fn initrd_image(arch: Arch, release: bool) -> PathBuf {
    build_dir().join(format!(
        "initrd-{}-{}.img",
        arch.name(),
        profile_dir_name(release)
    ))
}


/// Слепок содержимого `initrd/`, по которому решается, нужна ли пересборка.
///
/// Лежит рядом со своим образом и назван так же — по той же причине.
pub fn initrd_stamp(arch: Arch, release: bool) -> PathBuf {
    build_dir().join(format!(
        "initrd-{}-{}.stamp",
        arch.name(),
        profile_dir_name(release)
    ))
}

/// Имя файла образа: `FreeOS_0.1.4_aarch64_release.iso` и подобные.
///
/// Все поля обязательны, и каждое отвечает за свой способ перепутать образы.
/// Версия — потому что файл уезжает к человеку и живёт у него дольше одной
/// сборки. Номер сборки — потому что версия за вечер не меняется, а образ
/// пересобирается пятикратно (см. [`crate::version`]). Архитектура — потому что
/// `BOOTAA64.EFI` и `BOOTX64.EFI` в одинаково названных файлах не различить
/// ничем, кроме попытки загрузиться. Профиль — потому что образ содержит
/// собранные бинарники, и debug рядом с release под одним именем означал бы, что
/// запуск с `-r` и без него молча подсовывают друг другу чужое ядро.
fn image_name(slug: &str, build: u32, arch: Arch, release: bool, extension: &str) -> String {
    format!(
        "{slug}_{}.{build}_{}_{}.{extension}",
        crate::version::VERSION,
        arch.name(),
        profile_dir_name(release),
    )
}

/// Готовый загрузочный образ диска (GPT + FAT32 ESP).
pub fn disk_image(slug: &str, build: u32, arch: Arch, release: bool) -> PathBuf {
    work_dir().join(image_name(slug, build, arch, release, "img"))
}

/// Каталог с загрузочными ISO — и только с ними.
///
/// Отдельный каталог потому, что ISO — единственное, что уезжает с этой машины
/// к человеку. Всё остальное в `build/` (образы дисков, целевой диск, прошивки,
/// журналы стенда, слепки) существует ради сборки и проверки, и искать среди
/// этого один нужный файл — лишняя возможность взять соседний.
pub fn iso_dir() -> PathBuf {
    build_dir().join("ISO")
}

/// Загрузочный образ ISO — то, что отдают человеку.
pub fn iso_image(slug: &str, build: u32, arch: Arch, release: bool) -> PathBuf {
    iso_dir().join(image_name(slug, build, arch, release, "iso"))
}

/// Слепок содержимого образа диска, по которому решается, нужна ли пересборка.
///
/// Номера сборки в имени слепка нет намеренно: слепок обязан пережить смену
/// номера, иначе сравнивать будет не с чем и каждая сборка окажется первой.
/// Версии тоже нет — по той же причине.
pub fn disk_image_stamp(slug: &str, arch: Arch, release: bool) -> PathBuf {
    work_dir().join(stamp_name(slug, arch, release, "img"))
}

/// Слепок содержимого ISO. Лежит рядом со своим образом, в [`iso_dir`].
pub fn iso_stamp(slug: &str, arch: Arch, release: bool) -> PathBuf {
    iso_dir().join(stamp_name(slug, arch, release, "iso"))
}

fn stamp_name(slug: &str, arch: Arch, release: bool, extension: &str) -> String {
    format!(
        "{slug}_{}_{}.{extension}.stamp",
        arch.name(),
        profile_dir_name(release),
    )
}

/// Чистый диск, на который ставит установщик.
///
/// В слепок не входит и не пересобирается: это носитель, а не артефакт
/// сборки. Стереть его — отдельное осознанное действие (`--fresh`), потому что
/// именно на нём остаётся результат прошлой установки.
///
/// # Почему в имени профиль, а не номер воркера
///
/// Диск переживает запуск команды: человек гоняет `test -s install`, а потом
/// `test -s ssh-shell`, и второй сценарий обязан найти то, что записал первый.
/// Номер воркера для этого не годится — при следующем запуске цепочка попадёт к
/// другому воркеру. Профиль годится: диск трогают только сценарии одной
/// цепочки (см. `Target::shares_target_disk`), а цепочка у конфигурации одна,
/// и две сразу её не запускают. Раньше профиля в имени не было, и debug с
/// release молча пользовались одним диском по очереди — теперь их два.
///
/// `FOSSAI_TARGET_DISK` (21.12) - свой диск вместо общего: несколько агентов
/// на одном ПК гоняют цепочку одновременно, и общий диск переписывал бы
/// установщик соседа посреди чужого сценария.
pub fn target_disk(arch: Arch, release: bool) -> PathBuf {
    if let Some(own) = std::env::var_os("FOSSAI_TARGET_DISK").filter(|value| !value.is_empty()) {
        let own = PathBuf::from(own);
        return if own.is_absolute() { own } else { workspace_root().join(own) };
    }
    build_dir().join(format!(
        "target-{}-{}.img",
        arch.name(),
        profile_dir_name(release)
    ))
}

/// Диск с томом btrfs, который стенд подключает вторым носителем.
///
/// Лежит в каталоге **воркера**, а не в общем `build/`: сценарий `btrfs-read`
/// ни с кем диск не делит и в цепочку установленной системы не входит, а
/// значит два воркера могли бы готовить его одновременно.
pub fn btrfs_disk(arch: Arch, release: bool) -> PathBuf {
    work_dir().join(format!(
        "btrfs-{}-{}.img",
        arch.name(),
        profile_dir_name(release)
    ))
}

/// Каталог репозитория обновлений, который стенд раздаёт гостю по сети.
///
/// Ключ тот же, что у целевого диска, и по той же причине: внутри лежат образы
/// системы под конкретную машину и профиль, а раздаёт их сервер, чей адрес
/// записан на этом самом диске.
pub fn test_repo_dir(arch: Arch, release: bool) -> PathBuf {
    test_dir().join(format!(
        "repo-{}-{}",
        arch.name(),
        profile_dir_name(release)
    ))
}

pub fn profile_dir_name(release: bool) -> &'static str {
    if release { "release" } else { "debug" }
}
