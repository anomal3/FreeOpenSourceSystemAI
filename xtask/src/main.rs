// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! `cargo xtask` — host-side оркестратор сборки и запуска ОС.
//!
//! Живёт в том же workspace, что и ядерные крейты, но собирается под host-триплет.
//! Именно поэтому в `.cargo/config.toml` намеренно нет ни `[build] target`, ни
//! `[unstable] build-std`: обе настройки глобальны для workspace и сломали бы
//! сборку этого бинарника. Все `--target` передаются отсюда, явно и по одному.

// Первым и с `macro_use`: макрос `say!` объявлен внутри и должен быть виден
// всем модулям ниже. Он же — единственная причина, по которой порядок этих
// строк имеет значение.
#[macro_use]
mod out;

mod appwizdemo;
mod avalonia;
mod arch;
mod ath12k;
mod btrfsfix;
mod broadcom_wl;
mod build;
mod cbuild;
mod components;
mod craft;
mod ddk;
mod ddk_import;
mod ddk_rust;
mod clrcheck;
mod numcheck;
mod diskfile;
mod firmware;
mod fuzz;
mod harness;
mod icons;
mod image;
mod initrd;
mod inspect;
mod linuxfw;
mod iwlfw;
mod keys;
mod ldhost_c;
mod ldnetfw;
mod ldwififw;
mod package;
mod paths;
mod phone;
mod qemu;
mod repo;
mod sdk;
mod thirdparty;
mod netsurf;
mod chromium;
mod java;
mod mesa;
mod obs;
mod proton;
mod tmnf;
mod vlc;
mod nativeutils;
mod rustxaml;
mod nodejs;
mod dotnet;
mod dotnet_native;
mod rider;
mod rupor;
mod release;
mod ruststd;
mod screenmedia;
mod sevenzip;
mod statefs;
mod debian;
mod fimg;
mod iconpack;
mod util;
mod wallpaper;
mod version;
mod winforms_core;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

use crate::arch::Arch;

/// Линейные значки макета в порядке `mini_ui::glyphicon::LINE` — списки
/// обязаны совпадать.
const LINE_ICONS: [&str; 39] = [
    "monitor", "computer", "keyboard", "drive", "user", "package", "update", "service", "clock", "power",
    "file-text", "info", "network-wired", "open-terminal", "folder", "settings", "process", "device",
    "drive-system", "usb", "cpu", "shield", "file", "view-tiles", "search", "back", "forward", "up", "ok",
    "close", "minimize", "maximize", "restore", "chevron-down", "chevron-right", "brightness", "night-light",
    "camera", "chevron-up",
];

/// Обои стола: исходник из макета Романа и то, что вшивает ядро.
const WALLPAPERS: [(&str, &str); 1] = [("fossai-wallpaper-fhd.png", "fossai-1920x1080.qoi")];

#[derive(Parser, Debug)]
#[command(
    name = "cargo-xtask",
    bin_name = "cargo xtask",
    // Явный env!, а не голый `version`: не зависим от feature `cargo` у clap.
    version = env!("CARGO_PKG_VERSION"),
    about = "Сборка и запуск ОС: одна команда — от исходников до окна QEMU.",
    long_about = None,
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Собрать загрузчик, ядро и образ initrd под указанную архитектуру.
    Build(BuildArgs),
    /// Собрать всё, разложить по ESP и запустить в QEMU.
    Run(RunArgs),
    /// Собрать загрузочный образ диска: GPT + FAT32 ESP.
    Image(ImageArgs),
    /// Запустить установщик в QEMU: установочный носитель плюс чистый диск.
    Install(InstallArgs),
    /// Собрать загрузочный ISO — то, что можно отдать человеку или подключить
    /// к виртуальной машине.
    Iso(ImageArgs),
    /// Both release ISOs (Live and Installer) with the release flags into
    /// `build/release/`: sizes, SHA-256, fails at 2 GiB - 64 MiB (GitHub).
    /// Publishes nothing.
    ReleaseIso(ReleaseArgs),
    /// Read a finished release ISO back and check that every network driver
    /// package is on it (`release-iso` does it itself).
    ReleaseCheck { iso: std::path::PathBuf },
    /// Перевести значки макета (`assets/icons/freeos-icons.svg`) в таблицу
    /// `crates/mini-ui/src/iconset_data.rs`.
    Icons,
    /// Перевести обои макета (`assets/wallpaper/*.png`) в QOI, а логотип и
    /// курсоры (`assets/logo`, `assets/cursors`) — в FIMG: всё это ядро
    /// вшивает в себя.
    Wallpaper,
    /// Разобрать образ диска: разделы и содержимое корневой ФС.
    Inspect(InspectArgs),
    /// Собрать набор для C: picolibc под обе архитектуры.
    ///
    /// Нужна один раз после `clean` или после обновления LLVM. Всё, что она
    /// делает, — рецепт, который иначе жил бы в чьей-то памяти.
    Toolchain,
    /// Собрать набор для сборки: sysroot, обёртки `<арх>-freeos-cc` и пакет.
    ///
    /// Это `toolchain` плюс то, чего ему не хватало, чтобы набором мог
    /// воспользоваться кто-то, кроме нас: заголовки и библиотеки в одном месте,
    /// компилятор под именем, которое ищет чужой `configure`.
    Sdk(SdkArgs),
    /// Собрать чужой проект нашим набором: `zlib`.
    ///
    /// Отдельной командой, потому что она ходит в сеть. Это единственное место
    /// во всей сборке, которому нужен интернет, и прятать его внутри `build`
    /// значило бы делать сборку системы зависимой от чужого сервера.
    Thirdparty(ThirdpartyArgs),
    /// Собрать программы на C: слой ОС, стартовый код и примеры.
    ///
    /// Отдельной командой, а не только внутри `build`, чтобы набор можно было
    /// проверить, не собирая образ целиком: сборка C — единственное место,
    /// которое зависит от инструментов вне репозитория.
    Cbuild(CbuildArgs),
    /// Прогнать систему в QEMU по сценариям стенда — без человека за клавиатурой.
    Test(TestArgs),
    /// Собрать каталог репозитория обновлений: образы, индекс и его подпись.
    Repo(RepoArgs),
    /// Собрать образ, который запустит заводской загрузчик телефона.
    Phone(PhoneArgs),
    /// Принести прошивку тачскрина телефона: чужая, в хранилище её нет.
    PhoneFirmware,
    /// Fetch the Qualcomm WCN7850 Wi-Fi firmware (linux-firmware, fixed
    /// revision, SHA-256) for the driver package `wifi-ath12k`.
    Ath12kFirmware,
    /// DDK (21.12): пакет `ddk-<версия>.fpk` - компилятор (clang/lld Debian
    /// 12), заголовки и готовые объекты драйвер-хоста Linux, шаблоны и
    /// утилита `ddk`: драйвер собирается и проверяется на самой машине.
    Ddk(DdkArgs),
    /// Принять драйвер, присланный `ddk submit` (`.fbr` или номер на
    /// трекере): подпись, лицензия, раскладка в `tools/ldhost`.
    DdkImport(DdkImportArgs),
    /// DDK, этап 2 (21.12): пакет `ddk-rust-<версия>.fpk` - rustc и cargo
    /// (официальный дистрибутив, закреплённая версия), готовые core/alloc цели
    /// `x86_64-unknown-none`, крейт `fossai-driver` офлайн и шаблоны Rust.
    DdkRust(DdkArgs),
    /// Пакет драйвера на Rust из `drivers/contrib/<имя>` (тот же Rust и флаги,
    /// что у `ddk build` в системе), подписанный ключом выпуска.
    DriverPkg(DriverPkgArgs),
    /// Intel Wi-Fi: принести прошивки из linux-firmware (закреплённая
    /// ревизия, SHA-256), разобрать каждую и собрать пакет `wifi-iwlwifi`.
    Iwlwifi,
    /// Снять экран телефона по кабелю в PNG (`oem shot` + `get_staged`).
    /// Том ext2 с браузером OBSOS для раздела `cache` телефона (10.11.2026):
    /// в `boot` вместе с ядром он не помещается. Записать —
    /// `fastboot flash cache build/phone-cache.img`.
    PhoneStore {
        #[arg(default_value = "build/phone-cache.img")]
        out: std::path::PathBuf,
    },
    PhoneShot {
        /// Куда положить снимок.
        #[arg(default_value = "build/phone-shot.png")]
        out: std::path::PathBuf,
    },
    /// Пересобрать образец тома btrfs, по которому идут тесты крейта `btrfs`.
    ///
    /// Нужен WSL с `btrfs-progs`: `mkfs.btrfs` на Windows взять негде. Готовый
    /// образец лежит в репозитории, поэтому команда нужна, только когда в него
    /// добавляют файл.
    BtrfsFixture,
    /// Отдать том, созданный и изменённый нашим кодом, на суд Linux.
    ///
    /// Четыре круга: наш `mkfs` и писатель, запись Linux, наши правки поверх,
    /// наша правка рядом с разрезом, который сделал Linux. В каждом `btrfs
    /// check` смотрит на том до монтирования и после. Нужен WSL с `btrfs-progs`.
    ///
    /// С `--image` — вместо кругов диск, оставленный сценарием `btrfs-write`:
    /// то, что записало ядро FreeOS, сверяет Linux.
    BtrfsLinuxCheck(BtrfsLinuxCheckArgs),
    /// Сверить наш разбор сборок .NET (крейт clr-meta) с System.Reflection.Metadata:
    /// пробные программы, CoreLib и WinForms установленного .NET (фаза N1).
    ClrCheck,
    /// Долгий прогон фаззера по разборщикам чужих байт.
    ///
    /// Короткий прогон идёт вместе со всеми тестами (`cargo xtask check`) и
    /// только сторожит найденное. Этой командой ищут новое — после всякой
    /// правки разборщика и просто временами, с другим зерном.
    Fuzz(FuzzArgs),
    /// Приложения Craft (GridCraft, WordCraft, PdfCraft, MailCraft) нативно
    /// под FreeOS: исходник выпуска с GitHub + правки `ports/craft`, сборка в
    /// Docker, пакеты `.fpk` и подписанный `craft-index.json` в `build/craft`.
    Craft(CraftArgs),
    /// Только подготовить исходники std для `<арх>-unknown-freeos`
    /// (`build/rust-std/src`: library/ с правками, libc, крейты экосистемы и
    /// patches.toml) — без сборки программ. Нужна контейнеру fossai-builder
    /// (Craft, Servo) там, где систему целиком не собирают: в CI.
    RustStdSrc,
    /// Быстрая проверка компиляции (cargo check) без линковки.
    Check(CheckArgs),
    /// Удалить target/ и build/.
    Clean,
}

/// Что и сколько фаззить.
#[derive(Args, Debug)]
struct FuzzArgs {
    /// Одна цель вместо всех. Имена печатает отказ при неверном.
    #[arg(long, short = 't')]
    target: Option<String>,
    /// Зерно генератора. Оно же попадает в отчёт: с ним падение повторяется.
    #[arg(long, short = 's', default_value_t = 1)]
    seed: u64,
    /// Сколько входов на цель.
    #[arg(long, short = 'i', default_value_t = 20_000)]
    iterations: u64,
}

#[derive(Args, Debug)]
struct CraftArgs {
    /// Целевая архитектура.
    #[arg(long, short = 'a', value_enum, default_value = "x86_64")]
    arch: Arch,
    /// Одно приложение (имя секции ports/craft/versions.toml).
    #[arg(long)]
    app: Option<String>,
    /// Тег выпуска вместо закреплённого в versions.toml.
    #[arg(long)]
    tag: Option<String>,
    /// Взять последний выпуск с GitHub (не собрался — закреплённый).
    #[arg(long)]
    latest: bool,
    /// Не собирать — только упаковать уже собранное и написать индекс.
    #[arg(long)]
    no_build: bool,
    /// Каталог пакетов и индекса (по умолчанию build/craft/<арх>).
    #[arg(long)]
    out: Option<std::path::PathBuf>,
}

#[derive(Args, Debug)]
struct BuildArgs {
    /// Целевая архитектура.
    #[arg(long, short = 'a', value_enum, default_value = "x86_64")]
    arch: Arch,
    /// Собирать с профилем release.
    #[arg(long, short = 'r')]
    release: bool,
    /// Не собирать ядро — только загрузчик.
    #[arg(long)]
    no_kernel: bool,
    /// Не собирать образ RAM-диска initrd.img.
    #[arg(long)]
    no_initrd: bool,
    /// Собрать ещё и установщик.
    #[arg(long)]
    installer: bool,
}

#[derive(Args, Debug)]
struct RunArgs {
    /// Целевая архитектура.
    #[arg(long, short = 'a', value_enum, default_value = "x86_64")]
    arch: Arch,
    /// Собирать с профилем release.
    #[arg(long, short = 'r')]
    release: bool,
    /// Не собирать ядро и убрать kernel.elf из ESP: отладка самого загрузчика,
    /// в том числе его поведения, когда ядра на разделе нет.
    #[arg(long)]
    no_kernel: bool,
    /// Не собирать образ RAM-диска и убрать initrd.img из ESP: проверка того,
    /// что ядро поднимается и без файловой системы.
    #[arg(long)]
    no_initrd: bool,
    /// Поднять gdbstub на порту 1234 и остановиться до первой инструкции.
    #[arg(long)]
    gdb: bool,
    /// Headless-режим: только серийная консоль, без окна QEMU (для CI).
    #[arg(long)]
    serial_only: bool,
    /// Пересоздать хранилище UEFI-переменных из шаблона прошивки.
    #[arg(long)]
    reset_nvram: bool,
    /// Грузиться с настоящего образа диска (GPT + FAT32), а не с каталога
    /// хоста через VVFAT: медленнее на пересборке, но проверяет разметку.
    #[arg(long)]
    image: bool,
    /// Грузиться с диска, на который ставил установщик, — то есть проверить
    /// результат его работы.
    #[arg(long, conflicts_with = "image")]
    installed: bool,
    /// Подключить планшет вместо мыши — так, как это делает VirtualBox.
    ///
    /// Планшет не объявляет boot-протокола и сообщает координаты, а не
    /// приращения; ядро читает его, разобрав дескриптор отчётов. Флаг нужен,
    /// чтобы посмотреть на это глазами, не заводя виртуальную машину в другом
    /// гипервизоре.
    #[arg(long)]
    tablet: bool,
    /// Подключить клавиатуру и манипулятор через OHCI, а не через xHCI.
    ///
    /// Так устроена машина VirtualBox с настройками по умолчанию: там нет ни
    /// xHCI, ни PS/2 на ARM, и весь ввод идёт через контроллер USB 1.1. Флаг
    /// позволяет посмотреть на это глазами, не заводя виртуальную машину в
    /// другом гипервизоре.
    #[arg(long)]
    ohci: bool,
    /// Подключить сетевую карту virtio-net в пользовательскую сеть QEMU.
    ///
    /// Гость получает адрес `10.0.2.15`, шлюз и ответчик на `ping` —
    /// `10.0.2.2`, сервер имён — `10.0.2.3`. Адрес система пока не запрашивает
    /// сама: задайте его командой `ip 10.0.2.15/24 10.0.2.2`.
    #[arg(long)]
    net: bool,
    /// Войти в установленную систему по SSH/SFTP с этой машины (фаза 38c).
    ///
    /// Включает сеть, пробрасывает `127.0.0.1:<--ssh-port>` на порт 22 гостя и
    /// дописывает открытый ключ в `/home/roman/.ssh/authorized_keys` на диске
    /// до запуска. Только с `--installed`: учётных записей у живой системы нет.
    #[arg(long, requires = "installed")]
    ssh: bool,
    /// Открытый ключ (`.pub`, ssh-ed25519) для `authorized_keys`. Без него —
    /// пара стенда из `build/test/id_ed25519`.
    #[arg(long, requires = "ssh")]
    key: Option<std::path::PathBuf>,
    /// Порт на хосте для `--ssh`. Постоянный, а не случайный: его запоминают
    /// WinSCP и `~/.ssh/config`.
    #[arg(long, requires = "ssh", default_value_t = 2222)]
    ssh_port: u16,
    /// Объём памяти виртуальной машины.
    #[arg(long, default_value = "512M")]
    memory: String,
    /// Дополнительные аргументы, передаваемые QEMU как есть: `-- -d int -D qemu.log`.
    #[arg(last = true, allow_hyphen_values = true)]
    qemu_args: Vec<String>,
}

#[derive(Args, Debug)]
struct ImageArgs {
    /// Целевая архитектура.
    #[arg(long, short = 'a', value_enum, default_value = "x86_64")]
    arch: Arch,
    /// Собирать с профилем release.
    #[arg(long, short = 'r')]
    release: bool,
    /// Собрать установочный носитель, а не образ готовой системы.
    #[arg(long)]
    installer: bool,
    /// Собрать гибридный ISO (El Torito + GPT для записи на флешку) вместо
    /// сырого образа диска; то же, что `cargo xtask iso`.
    #[arg(long)]
    iso: bool,
    /// Положить открытый ключ SSH (`.pub`) в `\FREEOS\SSHKEYS`: живая
    /// система впустит по нему `live` (фаза 68o). Образ становится личным.
    #[arg(long)]
    live_key: Option<std::path::PathBuf>,
}

#[derive(Args, Debug)]
struct ReleaseArgs {
    /// Target architecture.
    #[arg(long, short = 'a', value_enum, default_value = "x86_64")]
    arch: Arch,
    /// Accepted for symmetry with the other commands: a release is always
    /// built with the release profile.
    #[arg(long, short = 'r')]
    release: bool,
}

#[derive(Args, Debug)]
struct CbuildArgs {
    /// Под какую архитектуру собирать. По умолчанию — обе.
    #[arg(short, long)]
    arch: Option<Arch>,
}

#[derive(Args, Debug)]
struct SdkArgs {
    /// Ещё и собрать пакет `.fpk` с набором.
    #[arg(long)]
    package: bool,
}

#[derive(Args, Debug)]
struct ThirdpartyArgs {
    /// Под какую архитектуру собирать. По умолчанию — обе.
    #[arg(short, long)]
    arch: Option<Arch>,
    /// Принести исходники заново, даже если они уже лежат.
    #[arg(long)]
    refresh: bool,
    /// Собрать только эти проекты (через запятую), поверх того, что в наборе.
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
}

#[derive(Args, Debug)]
struct BtrfsLinuxCheckArgs {
    /// Диск сценария `btrfs-write` (путь печатает шаг стенда). Без него идут
    /// четыре круга своего `mkfs` и писателя.
    #[arg(long)]
    image: Option<std::path::PathBuf>,
}

#[derive(Args, Debug)]
struct InspectArgs {
    /// Целевая архитектура — по ней выбирается образ по умолчанию.
    #[arg(long, short = 'a', value_enum, default_value = "x86_64")]
    arch: Arch,
    /// Разобрать диск, на который ставил прогон профиля release.
    ///
    /// Дисков теперь два, по одному на профиль (`target-<арх>-<профиль>.img`):
    /// release ставит систему, собранную из другого кода, и общий файл означал
    /// бы, что `inspect` показывает результат не того прогона.
    #[arg(long, short = 'r')]
    release: bool,
    /// Разобрать конкретный файл вместо диска, на который ставил установщик.
    #[arg(long)]
    path: Option<std::path::PathBuf>,
}

#[derive(Args, Debug)]
struct InstallArgs {
    /// Целевая архитектура.
    #[arg(long, short = 'a', value_enum, default_value = "x86_64")]
    arch: Arch,
    /// Собирать с профилем release.
    #[arg(long, short = 'r')]
    release: bool,
    /// Headless-режим: только серийная консоль, без окна QEMU (для CI).
    #[arg(long)]
    serial_only: bool,
    /// Пересоздать целевой диск, стерев результат прошлой установки.
    #[arg(long)]
    fresh: bool,
    /// Пересоздать хранилище UEFI-переменных из шаблона прошивки.
    ///
    /// Нужно, когда меняется способ подключения носителя: в NVRAM остаётся
    /// запись загрузки со старым путём устройства, прошивка пытается пойти по
    /// ней и, не найдя, уходит в свою оболочку вместо установщика.
    #[arg(long)]
    reset_nvram: bool,
    /// Размер целевого диска в мегабайтах.
    #[arg(long, default_value_t = 1024)]
    target_size: u64,
    /// Объём памяти виртуальной машины.
    #[arg(long, default_value = "512M")]
    memory: String,
    /// Дополнительные аргументы для QEMU.
    #[arg(last = true, allow_hyphen_values = true)]
    qemu_args: Vec<String>,
}

#[derive(Args, Debug)]
struct TestArgs {
    /// Прогнать только одну архитектуру (по умолчанию — обе).
    #[arg(long, short = 'a', value_enum)]
    arch: Option<Arch>,
    /// Прогнать в release вместо debug.
    #[arg(long, short = 'r', conflicts_with = "full")]
    release: bool,
    /// Оба профиля на обеих архитектурах — та самая планка, которую фаза обязана
    /// взять перед коммитом.
    #[arg(long)]
    full: bool,
    /// Прогнать один сценарий по имени.
    #[arg(long, short = 's')]
    scenario: Option<String>,
    /// Показать список сценариев и выйти.
    #[arg(long)]
    list: bool,
    /// Показывать окно QEMU. Снимки экрана делаются и без него.
    #[arg(long)]
    windowed: bool,
    /// Сколько прогонов вести одновременно. По умолчанию — половина ядер, но
    /// не больше четырёх; `-j 1` возвращает последовательный прогон.
    ///
    /// У каждого воркера свой каталог сборки (`build/w<N>/`) и своя четвёрка
    /// портов на хосте, поэтому прогоны не мешают друг другу ни файлами, ни
    /// сетью. Сценарии, работающие с установленным диском, идут одной
    /// неделимой цепочкой — они передают диск друг другу.
    #[arg(long, short = 'j')]
    jobs: Option<usize>,
    /// Only part K of N of the plan (CI: `.github/workflows/scenarios.yml`),
    /// K from 1. The installed-disk chain is cut into contiguous segments, each
    /// one starting with the installer again; the split is the same on every
    /// machine, so N runners with K = 1..N cover the plan once.
    #[arg(long, value_name = "K/N")]
    shard: Option<String>,
    /// Scenarios to leave out (comma-separated), e.g. those needing packages
    /// that are not built on this machine.
    #[arg(long, value_delimiter = ',')]
    skip: Vec<String>,
    /// Also write the results as TSV (status, scenario, arch, profile,
    /// seconds, log, first error line) to this file.
    #[arg(long)]
    results: Option<std::path::PathBuf>,
    /// Seconds per scenario for balancing `--shard`: `scenario<TAB>seconds`
    /// lines or a `--results` TSV (CI: `.github/ci/durations.tsv`).
    #[arg(long)]
    durations: Option<std::path::PathBuf>,
    /// Groups file of the installed-disk chain (CI: `.github/ci/chain-groups.txt`,
    /// `xtask/src/harness/chain.rs`): with `--shard` the chain piece after the
    /// base installer is left out, with `--segment` only it is played.
    #[arg(long)]
    chain_groups: Option<std::path::PathBuf>,
    /// `base` - the base of the chain (the disk the segments start from);
    /// `K/N` - segment K of N of the rest, on the disk the base left.
    #[arg(long, value_name = "base|K/N", requires = "chain_groups", conflicts_with = "shard")]
    segment: Option<String>,
    /// Print the plan (with `--shard`, the shard's part) and exit: nothing is
    /// built or run.
    #[arg(long)]
    dry_run: bool,
    /// Build what the plan needs (kernel, initrd, programs, installer) and
    /// exit without running anything (CI build job).
    #[arg(long, conflicts_with = "dry_run")]
    build_only: bool,
}

#[derive(Args, Debug)]
struct DdkArgs {
    /// Целевая архитектура (DDK есть только у x86-64: компилятор - из Debian).
    #[arg(long, short = 'a', value_enum, default_value = "x86_64")]
    arch: Arch,
}

#[derive(Args, Debug)]
struct DriverPkgArgs {
    /// Имя драйвера: каталог `drivers/contrib/<имя>`.
    name: String,
}

#[derive(Args, Debug)]
struct DdkImportArgs {
    /// Файл `.fbr` от `ddk submit` или номер присланного драйвера на трекере.
    source: String,
    /// Адрес трекера для номера (по умолчанию - боевой).
    #[arg(long)]
    tracker: Option<String>,
    /// Только проверить и показать, что легло бы куда, ничего не записывая.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args, Debug)]
struct RepoArgs {
    /// Какие архитектуры выложить (по умолчанию — обе).
    ///
    /// Обе не из аккуратности: индекс один на репозиторий, и собранный по одной
    /// архитектуре он **заменит** прежний, оставив вторую машину без
    /// предложения. Заметить это можно только с той машины.
    #[arg(long, short = 'a', value_enum)]
    arch: Option<Arch>,
    /// Собирать образы с профилем release.
    ///
    /// Для настоящего выпуска — да: в репозиторий уезжает то же, что в ISO.
    #[arg(long, short = 'r')]
    release: bool,
    /// Версия, которую понесут образы. По умолчанию — версия рабочего дерева.
    #[arg(long)]
    version: Option<String>,
    /// Куда сложить готовое. По умолчанию `build/repo`.
    #[arg(long)]
    out: Option<std::path::PathBuf>,
    /// Только каталог драйверов (`drivers`, `drivers.sig` и пакеты), без
    /// образов системы и без индекса обновлений.
    ///
    /// Новый драйвер — не повод предлагать машинам новую систему, а индекс,
    /// выложенный вместе с каталогом, предложил бы.
    #[arg(long)]
    drivers: bool,
    /// Только каталог сетевых компонентов (21.12: `components`,
    /// `components.sig` и сжатые пакеты Proton, Chromium, OBS, VLC),
    /// без образов и индекса. Полная сборка репозитория кладёт его тоже.
    #[arg(long)]
    components: bool,
}

#[derive(Args, Debug)]
struct PhoneArgs {
    /// Версия заголовка Android boot image.
    ///
    /// Перебирается не от хорошей жизни: разбирает заголовок заводской
    /// загрузчик, и какую версию он понимает — известно только ему. У аппарата
    /// на Android 10 и новее это 2, у машин постарше встречается 0.
    #[arg(long, default_value_t = 2)]
    header_version: u32,
    /// База, от которой считаются адреса частей образа.
    #[arg(long, value_parser = parse_hex)]
    base: Option<u64>,
    /// Строка запуска. По умолчанию — та, по которой MTK узнаёт 64-битное ядро.
    #[arg(long)]
    cmdline: Option<String>,
    /// Положить в образ дерево устройств (только для заголовка версии 2).
    #[arg(long)]
    dtb: Option<std::path::PathBuf>,
    /// Завернуть готовый файл вместо сборки `boot-bare`.
    #[arg(long)]
    kernel: Option<std::path::PathBuf>,
    /// Сжать ядро в gzip — так, как хранит его заводской образ.
    #[arg(long)]
    gzip: bool,
    /// Положить в образ RAM-диск — не для нас, а для загрузчика.
    #[arg(long)]
    ramdisk: Option<std::path::PathBuf>,
    /// Облегчить RAM-диск из `--ramdisk`: без Mono и тяжёлых проверочных
    /// программ — иначе образ не влезает в предел заводского загрузчика.
    #[arg(long)]
    lean: bool,
    /// Держать аппарат живым после работы — чтобы разглядеть экран без спешки.
    #[arg(long)]
    keepalive: bool,
    /// Собрать **настоящее ядро** — систему с рабочим столом, а не пробу.
    ///
    /// Тот же крейт `kernel`, что и для UEFI, но с входом по договору Linux и
    /// фиксированным адресом размещения. Без этого ключа собирается `boot-bare`
    /// — маленький образ, который отвечает на вопрос «запускает ли нас
    /// загрузчик» и больше ни на что.
    #[arg(long, conflicts_with_all = ["probe", "kernel"])]
    full_kernel: bool,
    /// Собрать образ-пробу: пинать сторожевой таймер MediaTek и больше ничего.
    ///
    /// Отвечает на единственный вопрос — исполняется ли наш код на аппарате.
    /// Аппарат остался жив — да; перезагрузился — нет.
    #[arg(long)]
    probe: bool,
    /// Надеть на ядро 512-байтовый заголовок MediaTek.
    #[arg(long)]
    mtk_header: bool,
    /// Куда положить образ. По умолчанию `build/bare-boot.img`.
    #[arg(long)]
    out: Option<std::path::PathBuf>,
    /// Разобрать чужой образ и напечатать его заголовок — так проверяются
    /// адреса по заводскому boot.img.
    #[arg(long)]
    read: Option<std::path::PathBuf>,
    /// Вырезать дерево устройств из образа, указанного в `--read`.
    #[arg(long, requires = "read")]
    extract_dtb: Option<std::path::PathBuf>,
    /// Вырезать RAM-диск из образа, указанного в `--read`.
    #[arg(long, requires = "read")]
    extract_ramdisk: Option<std::path::PathBuf>,
}

/// Число из командной строки, в том числе шестнадцатеричное.
fn parse_hex(text: &str) -> Result<u64, String> {
    let trimmed = text.trim_start_matches("0x").trim_start_matches("0X");
    let radix = if trimmed.len() == text.len() { 10 } else { 16 };
    u64::from_str_radix(trimmed, radix).map_err(|err| format!("{text}: {err}"))
}

#[derive(Args, Debug)]
struct CheckArgs {
    /// Проверить только одну архитектуру (по умолчанию — обе).
    #[arg(long, short = 'a', value_enum)]
    arch: Option<Arch>,
}

fn main() -> std::process::ExitCode {
    match real_main() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            // {:#} у anyhow печатает всю цепочку контекстов в одну строку —
            // именно то, что нужно, чтобы пользователь увидел и «что делали»,
            // и «что именно сломалось».
            eprintln!("\nошибка: {err:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn real_main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Build(args) => {
            let built = build::build_all(&build::BuildOptions {
                arch: args.arch,
                release: args.release,
                kernel: !args.no_kernel,
                initrd: !args.no_initrd,
                installer: args.installer,
            })?;
            print_built(&built);
        }

        Command::Run(args) => {
            let built = build::build_all(&build::BuildOptions {
                arch: args.arch,
                release: args.release,
                kernel: !args.no_kernel,
                initrd: !args.no_initrd,
                installer: false,
            })?;
            print_built(&built);

            // Три источника загрузки, и разница между ними принципиальна.
            // VVFAT — эмуляция: таблицы разделов не существует, проверить на
            // ней нечего, кроме самой системы. Образ проходит через нашу
            // разметку. Установленный диск не собирается вовсе — это результат
            // работы установщика, и его загрузка проверяет именно её.
            let drive = if args.installed {
                let target = paths::target_disk(args.arch, args.release);
                if !target.is_file() {
                    anyhow::bail!(
                        "установленного диска нет: {}\n\
                         Сначала выполните установку:\n    \
                         cargo xtask install --arch {}{}",
                        target.display(),
                        args.arch,
                        if args.release { " --release" } else { "" },
                    );
                }
                qemu::Drive::Image(target)
            } else if args.image {
                qemu::Drive::Image(image::build(&built, image::Kind::System)?)
            } else {
                // Без окна за машиной никого нет — это CI; с окном сидит
                // человек, и сеанс не должен закрываться через двадцать секунд.
                qemu::Drive::HostDirectory(qemu::prepare_esp(&built, args.serial_only)?)
            };

            // Вход с этой машины: ключ ложится на диск **до** запуска — пока
            // гость работает, его файловую систему правит только он сам.
            let hostfwd = if args.ssh {
                let target = paths::target_disk(args.arch, args.release);
                // Порт проверяется заранее: занятый QEMU назвал бы невнятной
                // строкой про `hostfwd`, и уже после загрузки прошивки.
                std::net::TcpListener::bind(("127.0.0.1", args.ssh_port)).map_err(|err| {
                    anyhow::anyhow!(
                        "порт 127.0.0.1:{} занят ({err}); выберите другой: --ssh-port <порт>",
                        args.ssh_port
                    )
                })?;
                let (public, private) = match &args.key {
                    Some(public) => (public.clone(), None),
                    None => {
                        let private = harness::sshkeys::authorized()?;
                        (private.with_extension("pub"), Some(private))
                    }
                };
                harness::sshkeys::authorize_public_key(&target, &public)?;
                let identity = match &private {
                    Some(private) => format!(" -i {}", private.display()),
                    // Свой ключ человека: закрытая половина там, где он её
                    // держит, и клиент найдёт её сам.
                    None => String::new(),
                };
                say!();
                say!("SSH и SFTP гостя — на 127.0.0.1:{} (вход: {}):", args.ssh_port, "roman");
                say!(
                    "    sftp -P {port}{identity} roman@127.0.0.1",
                    port = args.ssh_port
                );
                say!(
                    "    ssh  -p {port}{identity} roman@127.0.0.1",
                    port = args.ssh_port
                );
                say!(
                    "    WinSCP: протокол SFTP, узел 127.0.0.1, порт {}, пользователь roman, ключ .ppk из той же пары",
                    args.ssh_port
                );
                say!("Ключ хоста гостя свой у каждого диска: после переустановки клиент предупредит о смене.");
                Some((args.ssh_port, 22))
            } else {
                None
            };

            let opts = qemu::RunOptions {
                gdb: args.gdb,
                serial_only: args.serial_only,
                reset_nvram: args.reset_nvram,
                memory: args.memory,
                extra: args.qemu_args,
                drives: vec![drive],
                pointer: if args.tablet { qemu::Pointer::Tablet } else { qemu::Pointer::Mouse },
                usb: if args.ohci {
                    qemu::UsbController::Ohci
                } else {
                    qemu::UsbController::Xhci
                },
                network: args.net || args.ssh,
                hostfwd,
                ..qemu::RunOptions::default()
            };
            qemu::run(&opts, &built)?;
        }

        Command::Image(args) => {
            let kind = if args.installer {
                image::Kind::Installer
            } else if args.iso {
                image::Kind::Release
            } else {
                image::Kind::System
            };
            let built = build::build_all(&build::BuildOptions {
                arch: args.arch,
                release: args.release,
                kernel: true,
                initrd: true,
                installer: args.installer || args.iso,
            })?;
            print_built(&built);
            if args.iso {
                let path = image::build_iso(&built, kind)?;
                say!();
                say!("ISO готов (привод ВМ или запись на флешку «как есть»): {}", path.display());
                return Ok(());
            }
            let path = image::build_with_key(&built, kind, args.live_key.as_deref())?;
            image::describe(args.arch, &path, kind);
        }

        Command::Icons => {
            let root = paths::workspace_root();
            icons::generate(
                &root.join("assets").join("icons").join("freeos-icons.svg"),
                &root.join("crates").join("mini-ui").join("src").join("iconset_data.rs"),
            )?;
            // Предпросмотр рисует таблица, собранная в этот `xtask` прошлым
            // запуском: после правки исходника — запустить дважды.
            icons::preview(&root.join("build").join("icons-preview.png"))?;
        }

        Command::Wallpaper => {
            let dir = paths::workspace_root().join("assets").join("wallpaper");
            for (png, qoi) in WALLPAPERS {
                wallpaper::generate(&dir.join(png), &dir.join(qoi))?;
            }
            // Галерея «Фона» (22.11): миниатюры QOI рядом с картинками.
            wallpaper::gallery_thumbs(&paths::initrd_source_dir().join("usr").join("share").join("wallpapers"))?;
            // Логотип — FIMG 128×128: «Пуск», «О системе».
            let logo = paths::workspace_root().join("assets").join("logo");
            for (png, out) in [("fossai-logo-128.png", "fossai-logo.fimg"), ("fossai-logo-tile-128.png", "fossai-logo-tile.fimg")] {
                let fimg = fimg::from_png_side(&std::fs::read(logo.join(png))?, 128)?;
                std::fs::write(logo.join(out), &fimg)?;
                println!("логотип: {png} → {out} ({} КиБ)", fimg.len() / 1024);
            }
            // Курсоры — FIMG того же размера, что PNG (32 и 48).
            let assets = paths::workspace_root().join("assets");
            for (dir, side) in [(assets.join("cursors").join("32"), 32u32), (assets.join("cursors").join("48"), 48)] {
                let mut count = 0;
                for entry in std::fs::read_dir(&dir)? {
                    let path = entry?.path();
                    if path.extension().is_some_and(|ext| ext == "png") {
                        let fimg = fimg::from_png_side(&std::fs::read(&path)?, side)?;
                        std::fs::write(path.with_extension("fimg"), &fimg)?;
                        count += 1;
                    }
                }
                println!("{}: {count}", dir.display());
            }
            // Темы значков (22.11): каталог темы → пачка FIPK в образе
            // (`/usr/share/icons/<тема>.pak`); первую тему ядро ещё и вшивает.
            let themes = assets.join("icons").join("themes");
            let mut ids: Vec<_> = std::fs::read_dir(&themes)?
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.is_dir())
                .collect();
            ids.sort();
            for dir in ids {
                let id = dir.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string();
                let out = paths::workspace_root().join("initrd").join("usr").join("share").join("icons").join(format!("{id}.pak"));
                let (count, size) = iconpack::build(&dir, &out)?;
                println!("значки «{id}»: {count} → {} ({} КиБ)", out.display(), size / 1024);
            }
            // Линейные значки (72i) — маски прозрачности 32×32, по байту на
            // точку, одним файлом в порядке `mini_ui::glyphicon::LINE`.
            let line = assets.join("icons").join("line");
            let mut masks = Vec::new();
            for name in LINE_ICONS {
                let (width, height, rgba) = fimg::decode(&std::fs::read(line.join(format!("{name}.png")))?)?;
                anyhow::ensure!(width == 32 && height == 32, "{name}.png: не 32×32");
                masks.extend(rgba.chunks_exact(4).map(|px| px[3]));
            }
            std::fs::write(line.join("glyphs.bin"), &masks)?;
            println!("линейные значки: {} → glyphs.bin ({} КиБ)", LINE_ICONS.len(), masks.len() / 1024);
        }

        Command::Iso(args) => {
            // One ISO with the start window (07.12); `--installer` keeps the old
            // installer-only ISO for the tests that want it.
            let kind = if args.installer {
                image::Kind::Installer
            } else {
                image::Kind::Release
            };
            let built = build::build_all(&build::BuildOptions {
                arch: args.arch,
                release: args.release,
                kernel: true,
                initrd: true,
                installer: true,
            })?;
            print_built(&built);
            let path = image::build_iso(&built, kind)?;
            say!();
            say!("Подключите этот файл приводом к виртуальной машине с включённым EFI:");
            say!("  {}", path.display());
        }

        Command::ReleaseIso(args) => release::release_iso(args.arch)?,

        Command::ReleaseCheck { iso } => release::check_iso(&iso)?,

        Command::Install(args) => {
            let built = build::build_all(&build::BuildOptions {
                arch: args.arch,
                release: args.release,
                kernel: true,
                initrd: true,
                installer: true,
            })?;
            print_built(&built);

            let media = image::build(&built, image::Kind::Installer)?;
            let target =
                image::prepare_target(args.arch, args.release, args.target_size, args.fresh)?;

            let opts = qemu::RunOptions {
                gdb: false,
                serial_only: args.serial_only,
                reset_nvram: args.reset_nvram,
                memory: args.memory,
                extra: args.qemu_args,
                // Порядок важен: прошивка перебирает носители в порядке
                // подключения, и загрузочный раздел есть только у первого —
                // целевой диск на этот момент пуст.
                drives: vec![qemu::Drive::Image(media), qemu::Drive::Image(target)],
                ..qemu::RunOptions::default()
            };
            qemu::run(&opts, &built)?;

            say!();
            say!("Проверить результат установки:");
            say!("    cargo xtask inspect --arch {}   # что записано на диск", args.arch);
            say!("    cargo xtask run --arch {} --installed   # загрузиться с него", args.arch);
        }

        Command::Toolchain => {
            cbuild::toolchain()?;
            say!("набор для C собран: build/toolchain/sysroot/<арх>");
        }

        Command::Sdk(args) => {
            sdk::install()?;
            if args.package {
                for arch in Arch::ALL {
                    sdk::build_package(arch)?;
                }
            }
        }

        Command::Thirdparty(args) => {
            let arches: Vec<Arch> = match args.arch {
                Some(arch) => vec![arch],
                None => Arch::ALL.to_vec(),
            };
            thirdparty::build_all(&arches, args.refresh, &args.only)?;
        }

        Command::Cbuild(args) => {
            let arches: Vec<Arch> = match args.arch {
                Some(arch) => vec![arch],
                None => Arch::ALL.to_vec(),
            };
            for arch in arches {
                say!("=== {} ===", arch.name());
                for (name, path) in cbuild::build_c_programs(arch)? {
                    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    say!("  {name}: {size} байт — {}", path.display());
                }
            }
        }

        Command::Inspect(args) => {
            let path = args
                .path
                .unwrap_or_else(|| paths::target_disk(args.arch, args.release));
            if !path.is_file() {
                anyhow::bail!(
                    "образа нет: {}\n\
                     Сначала выполните установку:\n    \
                     cargo xtask install --arch {}",
                    path.display(),
                    args.arch,
                );
            }
            inspect::image(&path)?;
        }

        Command::Test(args) => {
            if args.list {
                harness::list();
                return Ok(());
            }
            let arches = match args.arch {
                Some(arch) => vec![arch],
                None => Arch::ALL.to_vec(),
            };
            let profiles = if args.full {
                vec![false, true]
            } else {
                vec![args.release]
            };
            // Окно и параллельность несовместимы, и это не запрет ради
            // запрета: `--windowed` человек включает, чтобы **смотреть**, а
            // четыре окна, всплывающих вперемешку, смотреть нельзя. К тому же
            // на полном прогоне GUI хоста замедляет TCG до срабатывания
            // таймаутов.
            let jobs = match (args.jobs, args.windowed) {
                (Some(jobs), _) => jobs.max(1),
                (None, true) => 1,
                (None, false) => harness::default_jobs(),
            };
            harness::run(&harness::TestOptions {
                arches,
                profiles,
                only: args.scenario,
                windowed: args.windowed,
                jobs,
                shard: args.shard.as_deref().map(harness::parse_shard).transpose()?,
                skip: args.skip,
                results: args.results,
                durations: args.durations,
                dry_run: args.dry_run,
                build_only: args.build_only,
                chain_groups: args.chain_groups,
                segment: args.segment.as_deref().map(harness::parse_segment).transpose()?,
            })?;
        }

        Command::Phone(args) => {
            if let Some(path) = args.read {
                phone::read(
                    &path,
                    args.extract_dtb.as_deref(),
                    args.extract_ramdisk.as_deref(),
                )?;
                return Ok(());
            }
            let defaults = phone::Options::default();
            phone::build(&phone::Options {
                header_version: args.header_version,
                base: args.base.unwrap_or(defaults.base),
                cmdline: args.cmdline.unwrap_or(defaults.cmdline),
                dtb: args.dtb,
                out: args.out,
                kernel: args.kernel,
                gzip: args.gzip,
                ramdisk: args.ramdisk,
                lean: args.lean,
                full_kernel: args.full_kernel,
                probe: args.probe,
                keepalive: args.keepalive,
                mtk_header: args.mtk_header,
            })?;
        }

        Command::PhoneFirmware => {
            phone::fetch_firmware()?;
        }

        Command::Ath12kFirmware => {
            if !ath12k::fetch()? {
                anyhow::bail!("the ath12k firmware did not download");
            }
        }

        Command::Ddk(args) => {
            let path = ddk::build(args.arch)?;
            say!("DDK собран: {}", path.display());
        }

        Command::DdkImport(args) => {
            ddk::import(&args.source, args.tracker.as_deref(), args.dry_run)?;
        }

        Command::DdkRust(args) => {
            let path = ddk_rust::build(args.arch)?;
            say!("ddk-rust собран: {}", path.display());
        }

        Command::DriverPkg(args) => {
            let path = ddk_rust::build_contrib(&args.name)?;
            say!("пакет драйвера: {}", path.display());
        }

        Command::Iwlwifi => {
            iwlfw::report()?;
        }

        Command::PhoneShot { out } => {
            phone::shot(&out)?;
        }

        Command::PhoneStore { out } => {
            phone::store(&out)?;
        }

        Command::BtrfsFixture => {
            btrfsfix::build()?;
        }

        Command::BtrfsLinuxCheck(args) => match args.image {
            Some(image) => btrfsfix::scenario_check(&image)?,
            None => btrfsfix::linux_check()?,
        },

        Command::ClrCheck => clrcheck::check()?,

        Command::Fuzz(args) => fuzz::run(args.target.as_deref(), args.seed, args.iterations)?,

        Command::Check(args) => {
            let arches: Vec<Arch> = match args.arch {
                Some(arch) => vec![arch],
                None => Arch::ALL.to_vec(),
            };
            build::check(&arches)?;
            say!("проверка пройдена");
        }

        Command::Repo(args) => {
            let arches: Vec<Arch> = match args.arch {
                Some(arch) => vec![arch],
                None => Arch::ALL.to_vec(),
            };
            // Версия по умолчанию — та же, что в имени образов: мажор, минор и
            // номер сборки. Обновление, у которого версия не отличается от
            // установленной, машина отвергнет — и правильно сделает, поэтому
            // номер сборки входит в неё обязательно.
            let version = match args.version {
                Some(version) => version,
                None => format!("{}.{}", version::VERSION, version::build_number()?),
            };
            let dir = args.out.unwrap_or_else(repo::default_dir);
            let mut builds = Vec::with_capacity(arches.len());
            for arch in arches {
                builds.push(build::build_all(&build::BuildOptions {
                    arch,
                    release: args.release,
                    kernel: true,
                    initrd: true,
                    installer: false,
                })?);
            }
            let builds: Vec<&build::Built> = builds.iter().collect();
            let arches: Vec<Arch> = builds.iter().map(|built| built.arch).collect();
            if args.components {
                components::build(&arches, &dir)?;
                say!();
                say!("каталог компонентов собран: {}", dir.display());
                say!("выложите то, что изменилось: tools\\release\\release.cmd tools");
            } else if args.drivers {
                repo::build_drivers(&builds, &dir)?;
                say!();
                say!("каталог драйверов собран: {}", dir.display());
                say!("выложите drivers, drivers.sig и пакеты-драйверы рядом с index на сервере");
            } else {
                let dir = repo::build(&builds, &version, &dir)?;
                // Сетевые компоненты (21.12) - тем же репозиторием.
                components::build(&arches, &dir)?;
                say!();
                say!("репозиторий собран: {}", dir.display());
                say!("выложите этот каталог на сервер как есть; система читает index, index.sig и образ");
            }
        }

        Command::Craft(args) => craft::run(&craft::Options {
            arch: args.arch,
            app: args.app,
            tag: args.tag,
            latest: args.latest,
            no_build: args.no_build,
            out: args.out,
        })?,

        Command::RustStdSrc => {
            let library = ruststd::prepare()?;
            say!("исходники std для freeos: {}", library.display());
        }

        Command::Clean => build::clean()?,
    }

    Ok(())
}

/// Печатает, что собрано и где лежит.
///
/// Пути нужны не для красоты: их копируют в `add-symbol-file` при отладке и в
/// команды копирования на настоящую флешку.
fn print_built(built: &build::Built) {
    say!();
    say!("готово ({}, {}):", built.arch, built.profile());
    for (component, path) in built.iter() {
        say!("  {:<10} {}", component.title(), path.display());
    }
    if let Some(initrd) = built.initrd() {
        say!("  {:<10} {}", "initrd", initrd.display());
    }
    say!();
}

