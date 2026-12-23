//! Сборка контейнеров `.fpk`: образцовые пакеты и обновление системы.
//!
//! # Зачем образцовые пакеты собираются, а не лежат в репозитории
//!
//! Потому что внутри них — программы, а программы связаны с ядром номерами
//! системных вызовов. Пакет, положенный в репозиторий однажды, разошёлся бы с
//! ядром на первой же фазе, которая добавит вызов, и разошёлся бы молча:
//! программа из него запустилась бы и попросила у ядра не то. Собранный вместе
//! с ядром — не может.
//!
//! # Что здесь собирается
//!
//! * `hello-1.0.fpk` — пакет с программой и текстовым файлом в подкаталоге.
//!   Подкаталог не для красоты: удаление пакета обязано убрать и его, и
//!   проверить это на пакете из одного файла нечем.
//! * `extra-1.0.fpk` — пакет, который **зависит** от первого. Существует ровно
//!   затем, чтобы проверить зависимости: с носителя он тянет `hello` за собой
//!   (13.12), из файла вне носителя без `hello` - не встаёт.
//! * `orphan-1.0.fpk` — зависит от `absent`, которого нет нигде: отказ словами.
//! * `freeos-<версия>.fpk` — система целиком: образ корня, ядро и initrd. То,
//!   что `sysupdate` кладёт в неактивный слот.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::arch::Arch;
use crate::{build, paths};

/// Куда складываются собранные контейнеры.
///
/// В каталог воркера, а не в общий `build/pkg`: имя файла несёт версию, но не
/// архитектуру (`freeos-0.9.fpk`), а внутри — образ корня с программами под
/// конкретную машину. Два прогона разных архитектур, пишущие сюда
/// одновременно, обменялись бы содержимым молча.
fn output_dir() -> PathBuf {
    paths::work_dir().join("pkg")
}

/// Собранный контейнер: имя файла и путь к нему.
pub struct Package {
    /// Имя, под которым он ляжет в систему.
    pub file_name: String,
    pub path: PathBuf,
}

/// Собрать образцовые пакеты.
///
/// Возвращает их в порядке, в котором они попадают на носитель; порядок
/// установки выбирает тот, кто ставит, и в этом вся суть проверки зависимостей.
pub fn build_samples(arch: Arch, release: bool) -> Result<Vec<Package>> {
    let greet = build::packaged_program(arch, release, "greet")?;
    let greet_bytes = fs::read(&greet)
        .with_context(|| format!("не удалось прочитать {}", greet.display()))?;

    let mut hello = Builder::new(Kind::Package, "hello", "1.0");
    hello.field("summary", "A program that only exists inside a package");
    // Прав не просит ни одного, и это не забывчивость, а половина проверки:
    // `greet` пробует открыть сокет и обязан получить отказ. Пакет, который о
    // правах молчит, не получает ничего — см. `fpk::Manifest::rights`.
    hello.file(&Entry {
        path: String::from("bin/greet"),
        // `0755`: запускать вправе кто угодно, менять — только владелец. Ровно
        // те же права, что установщик ставит файлам в `/bin`, и по той же
        // причине: право менять исполняемый файл — это право исполнять что
        // угодно от чужого имени.
        mode: 0o755,
        uid: 0,
        gid: 0,
        data: greet_bytes.clone(),
    });
    hello.file(&Entry {
        path: String::from("share/readme.txt"),
        mode: 0o644,
        uid: 0,
        gid: 0,
        data: README.as_bytes().to_vec(),
    });

    let mut extra = Builder::new(Kind::Package, "extra", "1.0");
    extra.field("summary", "A package that is useless without hello");
    extra.requires("hello");
    extra.file(&Entry {
        path: String::from("x.txt"),
        mode: 0o644,
        uid: 0,
        gid: 0,
        data: EXTRA.as_bytes().to_vec(),
    });

    // A package whose requirement is nowhere on the medium (13.12): `pkg`
    // pulls the requirements of a package on the medium from the medium, and
    // this one must be refused with words, not installed half-way.
    let mut orphan = Builder::new(Kind::Package, "orphan", "1.0");
    orphan.field("summary", "A package requiring one that no medium carries");
    orphan.requires("absent");
    orphan.file(&Entry {
        path: String::from("x.txt"),
        mode: 0o644,
        uid: 0,
        gid: 0,
        data: EXTRA.as_bytes().to_vec(),
    });

    // Программа WinForms пакетом (фаза N8): управляемая сборка, её
    // `.runtimeconfig.json` и строка запуска в манифесте — по `start=` стол
    // ставит программу в «Пуск». Файлы берутся из `initrd/`, куда их кладёт
    // `cargo xtask clr-check`: образ системы собирается без .NET SDK, и пакет
    // тоже.
    let samples = paths::initrd_source_dir().join("usr/share/dotnet/samples");
    let mut winforms = Builder::new(Kind::Package, "winforms", "1.0");
    winforms.field("summary", "A WinForms program from the Visual Studio designer");
    winforms.field("caption", "WinForms");
    winforms.field("about", "форма из дизайнера Visual Studio");
    winforms.field("start", "/bin/dotnet /opt/winforms/winforms.dll");
    // Окно — и только окно. Сети программе на WinForms не нужно, и теперь это
    // не намерение автора, а то, что проверяет ядро.
    winforms.field("permissions", "windows");
    for name in ["winforms.dll", "winforms.runtimeconfig.json"] {
        let path = samples.join(name);
        let data = fs::read(&path).with_context(|| format!("не удалось прочитать {}", path.display()))?;
        winforms.file(&Entry { path: String::from(name), mode: 0o644, uid: 0, gid: 0, data });
    }

    // Драйвер устройства, которого ядро не знает (веха «драйверы», Д1):
    // учебная карта QEMU `edu`. Право `devices` — самое широкое из всех, и
    // пакет, который его просит, в Д2 обязан будет быть подписан.
    let edudrv = build::packaged_program(arch, release, "edudrv")?;
    let edudrv_bytes = fs::read(&edudrv)
        .with_context(|| format!("не удалось прочитать {}", edudrv.display()))?;

    // Тот же драйвер без права `devices`: ради проверки, что право — это то,
    // что даёт устройство, а не то, что о нём пишут в манифесте.
    let mut edu_nodev = Builder::new(Kind::Package, "edu-nodev", "1.0");
    edu_nodev.field("summary", "The edu driver without the right to a device");
    edu_nodev.file(&Entry { path: String::from("bin/edudrv"), mode: 0o755, uid: 0, gid: 0, data: edudrv_bytes.clone() });

    // И с правом, но без подписи: `pkg` обязан его отвергнуть (Д2).
    let mut edu_raw = Builder::new(Kind::Package, "edu-raw", "1.0");
    edu_raw.field("summary", "The edu driver asking for devices without a signature");
    edu_raw.field("permissions", "devices");
    edu_raw.file(&Entry { path: String::from("bin/edudrv"), mode: 0o755, uid: 0, gid: 0, data: edudrv_bytes });
    let edu_bytes = edu_driver(arch, release)?;

    let dir = output_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("не удалось создать каталог {}", dir.display()))?;

    let mut samples = vec![
        ("hello-1.0.fpk", hello.finish()),
        ("extra-1.0.fpk", extra.finish()),
        ("orphan-1.0.fpk", orphan.finish()),
        ("winforms-1.0.fpk", winforms.finish()),
        ("edu-1.0.fpk", edu_bytes),
        ("edu-nodev-1.0.fpk", edu_nodev.finish()),
        ("edu-raw-1.0.fpk", edu_raw.finish()),
    ];
    // Firmware of the Qualcomm WCN7850 Wi-Fi card (03.12) - if fetched (or
    // fetchable now); `drvd` installs it from `/media` for `17cb:1107`.
    if let Some(wifi) = crate::ath12k::package(arch, release)? {
        samples.push((crate::ath12k::FILE_NAME, wifi));
    }
    // Intel Wi-Fi firmware (03.12): x86-64 only — the driver is not built for
    // aarch64. On every medium, so that `drvd` finds it without a network.
    if arch == Arch::X86_64 {
        if let Some(firmware) = crate::iwlfw::package_if_possible()? {
            samples.push((Box::leak(crate::iwlfw::file_name().into_boxed_str()), firmware));
        }
    }
    // The Linux driver host with its wired network drivers (13.12) and their
    // firmware: a card without a native driver works without a network.
    let net_firmware = crate::ldnetfw::package_if_possible()?;
    let with_firmware = net_firmware.is_some();
    if let Some(firmware) = net_firmware {
        samples.push((Box::leak(crate::ldnetfw::file_name().into_boxed_str()), firmware));
    }
    samples.push((LDHOST_NET_FILE, ldhost_net(arch, release, with_firmware)?));
    // The host of the card readers (22.12): the MMC core of Linux with
    // rtsx_pci and sdhci-pci - an SD card without a network too. x86-64: the
    // storage modules are not built for aarch64 (no board needs them yet).
    if arch == Arch::X86_64 {
        samples.push((LDHOST_STORAGE_FILE, ldhost_storage(arch, release)?));
    }
    // The host with the Wi-Fi drivers of Linux (19.12): x86-64, when asked.
    if arch == Arch::X86_64 && ldhost_wifi_wanted() {
        samples.push((Box::leak(crate::ldwififw::file_name().into_boxed_str()), crate::ldwififw::package()?));
        samples.push((LDHOST_WIFI_FILE, ldhost_wifi(arch, release)?));
        // 23.12: the open part of Broadcom wl too - every network driver is on
        // the medium. `drvd` only offers it (the licence of the closed part).
        samples.push((crate::broadcom_wl::FILE, crate::broadcom_wl::package(arch, release)?));
    }
    if let Some(game) = freedoom(arch)? {
        samples.push(("freedoom-0.13.fpk", game));
    }
    if let Some(game) = sopwith(arch)? {
        samples.push(("sopwith-2.9.0.fpk", game));
    }
    if let Some(browser) = netsurf(arch)? {
        samples.push(("netsurf-3.11.fpk", browser));
    }
    if let Some(llm) = llama(arch)? {
        samples.push(("llama-0.7.0.fpk", llm));
    }
    if let Some(engine) = servo(arch)? {
        samples.push((Box::leak(obsos_file(arch).into_boxed_str()), engine));
    }
    // Приложения Craft (ports/craft, `cargo xtask craft`): что собрано — то и
    // едет. Имя файла с версией выпуска, поэтому строка, а не константа.
    for (file_name, bytes) in crate::craft::packages(arch)? {
        samples.push((Box::leak(file_name.into_boxed_str()), bytes));
    }
    // Packages a FOSSAI_WITH_* flag asked for but that are not built. A medium
    // without them is not what the run asked for (30.11: build\toolchain was
    // wiped, the medium came out with no Debian/Proton/OBS/VLC/Chromium/Node,
    // and the installed-system chain failed scenario after scenario on
    // `pkg: cannot open /media/...`), so the build stops instead of skipping.
    let mut wanted_missing: Vec<String> = Vec::new();
    if arch == Arch::X86_64 && std::env::var_os("FOSSAI_OBSOS_DIR").is_some_and(|d| !d.is_empty()) && obsos_browser(arch).is_none() {
        wanted_missing.push(format!("obsos (FOSSAI_OBSOS_DIR): no servo-browser-{}", arch.name()));
    }
    // Корень программ Linux (фаза 71b) — готовым пакетом от `xtask thirdparty`.
    if arch == Arch::X86_64 {
        let path = crate::debian::package_path();
        if path.is_file() {
            samples.push((crate::debian::PACKAGE_FILE, fs::read(&path)?));
        } else {
            say!("пакет debian пропущен: нет {} — собрать: cargo xtask thirdparty --only debian", path.display());
            // Chromium, Proton, OBS, VLC and Node.js stand on the Debian root.
            if crate::chromium::enabled() || crate::proton::enabled() || crate::obs::enabled() || crate::vlc::enabled() || crate::nodejs::enabled() {
                wanted_missing.push(format!("debian (needed by the FOSSAI_WITH_* packages): no {}", path.display()));
            }
        }
        // Chromium без окна (фаза 71h) — тоже от `xtask thirdparty`.
        let path = crate::chromium::package_path();
        // Сетевые компоненты (21.12): Proton, Wine, Chromium, OBS и VLC в
        // режиме `FOSSAI_HEAVY_ONLINE=1` на носитель не едут - их скачивает
        // установленная система (`xtask/src/components.rs`).
        if crate::components::off_medium(crate::chromium::PACKAGE_FILE) {
            say!("пакет chromium не на носителе: сетевой компонент (FOSSAI_HEAVY_ONLINE=1)");
        } else if path.is_file() {
            samples.push((crate::chromium::PACKAGE_FILE, fs::read(&path)?));
        } else {
            say!("пакет chromium пропущен: нет {} — собрать: cargo xtask thirdparty --only chromium", path.display());
            if crate::chromium::enabled() {
                wanted_missing.push(format!("chromium (FOSSAI_WITH_CHROMIUM=1): no {}", path.display()));
            }
        }
        // Java (JBR из дистрибутива Rider) — тоже от `xtask thirdparty`.
        let path = crate::java::package_path();
        // Rider отложен (06.11): Java из его дистрибутива — только с
        // `FOSSAI_WITH_RIDER=1`.
        if !crate::rider::enabled() {
            say!("пакет java пропущен: Rider отложен (FOSSAI_WITH_RIDER=1)");
        } else if path.is_file() {
            samples.push((crate::java::PACKAGE_FILE, fs::read(&path)?));
        } else {
            say!("пакет java пропущен: нет {} — собрать: cargo xtask thirdparty --only java", path.display());
        }
        // Proton (12.11) — больше гигабайта, только с `FOSSAI_WITH_PROTON=1`.
        let path = crate::proton::package_path();
        if !crate::proton::enabled() {
            say!("пакет proton пропущен: FOSSAI_WITH_PROTON=1");
        } else if crate::components::off_medium(crate::proton::PACKAGE_FILE) {
            say!("пакет proton не на носителе: сетевой компонент (FOSSAI_HEAVY_ONLINE=1)");
        } else if path.is_file() {
            samples.push((crate::proton::PACKAGE_FILE, fs::read(&path)?));
            let game = crate::tmnf::package_path();
            if crate::tmnf::enabled() && game.is_file() {
                samples.push((crate::tmnf::PACKAGE_FILE, fs::read(&game)?));
            }
        } else {
            say!("пакет proton пропущен: нет {} — собрать: cargo xtask thirdparty --only proton", path.display());
            wanted_missing.push(format!("proton (FOSSAI_WITH_PROTON=1): no {}", path.display()));
        }
        // OBS Studio (23.11) — полгигабайта, только с `FOSSAI_WITH_OBS=1`.
        let path = crate::obs::package_path();
        if !crate::obs::enabled() {
            say!("пакет obs пропущен: FOSSAI_WITH_OBS=1");
        } else if crate::components::off_medium(crate::obs::PACKAGE_FILE) {
            say!("пакет obs не на носителе: сетевой компонент (FOSSAI_HEAVY_ONLINE=1)");
        } else if path.is_file() {
            samples.push((crate::obs::PACKAGE_FILE, fs::read(&path)?));
        } else {
            say!("пакет obs пропущен: нет {} — собрать: cargo xtask thirdparty --only obs", path.display());
            wanted_missing.push(format!("obs (FOSSAI_WITH_OBS=1): no {}", path.display()));
        }
        // VLC (24.11) — двести мегабайт, только с `FOSSAI_WITH_VLC=1`.
        let path = crate::vlc::package_path();
        if !crate::vlc::enabled() {
            say!("пакет vlc пропущен: FOSSAI_WITH_VLC=1");
        } else if crate::components::off_medium(crate::vlc::PACKAGE_FILE) {
            say!("пакет vlc не на носителе: сетевой компонент (FOSSAI_HEAVY_ONLINE=1)");
        } else if path.is_file() {
            samples.push((crate::vlc::PACKAGE_FILE, fs::read(&path)?));
        } else {
            say!("пакет vlc пропущен: нет {} — собрать: cargo xtask thirdparty --only vlc", path.display());
            wanted_missing.push(format!("vlc (FOSSAI_WITH_VLC=1): no {}", path.display()));
        }
        // Rupor (24.11) — half a gigabyte, only with `FOSSAI_WITH_RUPOR=1`.
        let path = crate::rupor::package_path();
        if !crate::rupor::enabled() {
            say!("rupor package skipped: FOSSAI_WITH_RUPOR=1");
        } else if path.is_file() {
            samples.push((crate::rupor::PACKAGE_FILE, fs::read(&path)?));
        } else {
            say!("rupor package skipped: no {} — build: cargo xtask thirdparty --only rupor", path.display());
            wanted_missing.push(format!("rupor (FOSSAI_WITH_RUPOR=1): no {}", path.display()));
        }
        // Node.js for AI agents (29.11) - 150 MB, only with `FOSSAI_WITH_NODE=1`.
        let path = crate::nodejs::package_path();
        if !crate::nodejs::enabled() {
            say!("nodejs package skipped: FOSSAI_WITH_NODE=1");
        } else if path.is_file() {
            samples.push((crate::nodejs::PACKAGE_FILE, fs::read(&path)?));
        } else {
            say!("nodejs package skipped: no {} — build: cargo xtask thirdparty --only nodejs", path.display());
            wanted_missing.push(format!("nodejs (FOSSAI_WITH_NODE=1): no {}", path.display()));
        }
    }
    if !wanted_missing.is_empty() {
        bail!(
            "packages asked for by FOSSAI_WITH_* / FOSSAI_OBSOS_DIR are not built (build them with cargo xtask thirdparty, or unset the flag):\n  {}",
            wanted_missing.join("\n  ")
        );
    }

    let mut built = Vec::new();
    for (file_name, bytes) in samples {
        let path = dir.join(file_name);
        fs::write(&path, &bytes)
            .with_context(|| format!("не удалось записать {}", path.display()))?;
        say!("пакет: {} ({} байт)", path.display(), bytes.len());
        built.push(Package { file_name: String::from(file_name), path });
    }
    Ok(built)
}

/// Пакеты игр: только на установочный носитель, не в RAM-диск живой системы.
/// Там же llama.cpp (фаза 70d) — по той же причине: десятки мегабайт.
/// NetSurf (начато 03.11) — тоже: пять мегабайт, которые нужны не каждому.
pub const GAMES: [&str; 13] = [
    "freedoom-0.13.fpk",
    "sopwith-2.9.0.fpk",
    "netsurf-3.11.fpk",
    "llama-0.7.0.fpk",
    "debian-12.fpk",
    "linuxweb-150.fpk",
    "jbr-25.fpk",
    crate::proton::PACKAGE_FILE,
    crate::tmnf::PACKAGE_FILE,
    crate::obs::PACKAGE_FILE,
    crate::vlc::PACKAGE_FILE,
    crate::rupor::PACKAGE_FILE,
    crate::nodejs::PACKAGE_FILE,
];

/// Пакет только для установочного носителя, не для RAM-диска живой системы:
/// игры, OBSOS (23.12: в имени файла - его версия), драйвер-хост Linux.
pub fn medium_only(file_name: &str) -> bool {
    GAMES.contains(&file_name)
        || file_name.starts_with("obsos-")
        || file_name == crate::iwlfw::file_name()
        || file_name == LDHOST_NET_FILE
        || file_name == LDHOST_WIFI_FILE
        || file_name == LDHOST_STORAGE_FILE
        || file_name == crate::broadcom_wl::FILE
        || file_name == crate::ldwififw::file_name()
        || file_name == crate::ldnetfw::file_name()
}

/// Браузер на Servo (план «Servo нативно», N4–N9) — пакетом, как и задумано
/// в N9: движок — десятки мегабайт, RAM-диску живой системы они не по силам.
/// С 23.12 в имени файла версия браузера (было `obsos-0.1.fpk` при OBSOS
/// 0.2.2 внутри); на носителе он `\FREEOS\PKG\OBSOS.FPK`, в `/media`
/// установленной системы - `obsos.fpk`.
pub fn obsos_file(arch: Arch) -> String {
    format!("obsos-{}.fpk", obsos_version(obsos_browser(arch).as_deref()).0)
}

/// Пакет `servo`: программы, собранные Linux-хостом сборки
/// (`ports/servo/builder/build-jsprobe.sh` → `build/linux/<имя>-<арх>`).
/// Нет их — пакета нет: без Docker система собирается как раньше.
pub fn servo(arch: Arch) -> Result<Option<Vec<u8>>> {
    servo_package(arch, true)
}

/// Пакет OBSOS для живой флешки (20.11): только сам браузер, без проверок
/// движка `jsprobe`/`depsprobe`/`servoprobe` — на живой системе `/opt` в
/// памяти, и 165 МБ проверок там лишние. Имя и версия те же: стенд и
/// человек видят один пакет `obsos`.
pub fn servo_live(arch: Arch) -> Result<Option<Vec<u8>>> {
    servo_package(arch, false)
}

/// The OBSOS browser for the package: `build/linux/servo-browser-<arch>`, or
/// from `FOSSAI_OBSOS_DIR=<dir>` (`<dir>/servo-browser-<arch>`) - another OBSOS
/// build for a test run without replacing the shared one, e.g. the calls branch
/// feat/freeos-webrtc built into build/obsos-webrtc-out (scenario `obsos-webrtc`).
/// Packages are rebuilt on every run, so the variable affects only that run.
fn obsos_browser(arch: Arch) -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("FOSSAI_OBSOS_DIR").filter(|d| !d.is_empty()) {
        let path = std::path::PathBuf::from(dir).join(format!("servo-browser-{}", arch.name()));
        if path.is_file() {
            say!("OBSOS from FOSSAI_OBSOS_DIR: {}", path.display());
            return Some(path);
        }
        say!("FOSSAI_OBSOS_DIR: no {} - using build/linux", path.display());
    }
    crate::ruststd::linux_host_program("servo-browser", arch)
}

/// OBSOS and Servo versions of a browser build: `<browser>.version` next to the
/// program (written by `ports/servo/builder/build-servoprobe.sh` from the OBSOS
/// tree it built, 21.12.2026: `obsos=0.2.2`, `servo=0.9.0`, `head=<commit>`).
/// An older build without the file is OBSOS 0.1 on Servo 0.8.
fn obsos_version(browser: Option<&std::path::Path>) -> (String, String) {
    let mut obsos = String::from("0.1");
    let mut servo = String::from("0.8");
    if let Some(text) = browser.and_then(|b| fs::read_to_string(format!("{}.version", b.display())).ok()) {
        for line in text.lines() {
            match line.trim().split_once('=') {
                Some(("obsos", v)) if !v.trim().is_empty() => obsos = v.trim().to_string(),
                Some(("servo", v)) if !v.trim().is_empty() => servo = v.trim().to_string(),
                _ => {}
            }
        }
    }
    (obsos, servo)
}

/// Программа без таблиц символов (23.12): у OBSOS `.symtab` и `.strtab` - 32 МБ
/// из 131, а в FossAi их не читает никто - экран паники и отчёты берут адреса.
/// Файл сборки остаётся с символами: по нему адреса и разбирают.
fn stripped(program: &Path) -> Result<Vec<u8>> {
    let dir = output_dir().join("stripped");
    fs::create_dir_all(&dir).with_context(|| format!("не удалось создать каталог {}", dir.display()))?;
    let name = program.file_name().and_then(|name| name.to_str()).unwrap_or("program");
    // Своё имя у каждого процесса: сборки идут рядом.
    let out = dir.join(format!("{name}.{}", std::process::id()));
    let status = std::process::Command::new(crate::phone::objcopy()?).arg("--strip-all").arg(program).arg(&out).status().context("llvm-objcopy не запустился")?;
    if !status.success() {
        bail!("llvm-objcopy --strip-all {}: {status}", program.display());
    }
    let data = fs::read(&out).with_context(|| format!("не удалось прочитать {}", out.display()))?;
    let _ = fs::remove_file(&out);
    Ok(data)
}

fn servo_package(arch: Arch, probes: bool) -> Result<Option<Vec<u8>>> {
    let jsprobe = crate::ruststd::linux_host_program("jsprobe", arch);
    if probes && jsprobe.is_none() {
        say!("пакет servo пропущен: нет build/linux/jsprobe-{} — собрать: ports/servo/builder/build-jsprobe.sh", arch.name());
        return Ok(None);
    }
    if !probes && obsos_browser(arch).is_none() {
        say!("браузер OBSOS пропущен: нет build/linux/servo-browser-{} — собрать: ports/servo/builder/build-servoprobe.sh", arch.name());
        return Ok(None);
    }
    // OBSOS — Open Browser for System Open Source («Обсос»; Роман, 08.11.2026):
    // браузер FreeOS на движке Servo. Версия — та, из которой собран браузер
    // (21.12.2026: 0.2.2 на Servo 0.9.0 из J:\ObsosBrowser, ports/servo/OBSOS_REV).
    let (version, engine) = obsos_version(obsos_browser(arch).as_deref());
    say!("OBSOS {version} (Servo {engine})");
    let mut servo = Builder::new(Kind::Package, "obsos", &version);
    // BETA (Roman, 26.11.2026): name, description and caption say so.
    servo.field("summary", &format!("OBSOS {version} (BETA), the FossAi web browser (Servo {engine} engine, SpiderMonkey, software rendering)"));
    servo.field("about", &format!("браузер OBSOS {version} (BETA, Open Browser for System Open Source) на движке Servo {engine}; звонки WebRTC (obsos-media), микрофон и показ экрана; WebGL на FossAi пока не работает"));
    // Как у NetSurf: окна, файлы (база SQLite, кеш), сеть (TLS через петлю у
    // depsprobe — без `net` даже bind на 127.0.0.1 отказан). `jit` — когда
    // SpiderMonkey пойдёт с JIT (N12).
    servo.field("permissions", "windows files net");
    if let Some(jsprobe) = jsprobe.filter(|_| probes) {
        let data = stripped(&jsprobe)?;
        servo.file(&Entry { path: String::from("bin/jsprobe"), mode: 0o755, uid: 0, gid: 0, data });
    }
    // Остальные C/C++-зависимости движка (HarfBuzz, FreeType, OTS, aws-lc,
    // SQLite, zstd) — `build-depsprobe.sh`; нет — пакет и без неё.
    if let Some(deps) = crate::ruststd::linux_host_program("depsprobe", arch).filter(|_| probes) {
        let data = stripped(&deps)?;
        servo.file(&Entry { path: String::from("bin/depsprobe"), mode: 0o755, uid: 0, gid: 0, data });
    }
    // Сам Servo без окна: страница → снимок (N5/N6, `build-servoprobe.sh`).
    if let Some(probe) = crate::ruststd::linux_host_program("servoprobe", arch).filter(|_| probes) {
        let data = stripped(&probe)?;
        servo.file(&Entry { path: String::from("bin/servoprobe"), mode: 0o755, uid: 0, gid: 0, data });
    }
    // Servo в окне (N7, первая видимая версия): программа «Servo» в меню.
    if let Some(browser) = obsos_browser(arch) {
        let data = stripped(&browser)?;
        servo.file(&Entry { path: String::from("bin/obsos"), mode: 0o755, uid: 0, gid: 0, data });
        // Имя с пояснением — по одному «OBSOS» непонятно, что это (Роман).
        servo.field("caption", "OBSOS (BETA) — Браузер");
        servo.field("start", "/opt/obsos/bin/obsos");
    }
    // Авторство и лицензии (N8): MPL-2.0 и Unicode требуют, чтобы уведомление
    // ехало вместе с двоичным файлом.
    let notice = include_bytes!("../../ports/browser/NOTICE.md").to_vec();
    servo.file(&Entry { path: String::from("share/NOTICE.md"), mode: 0o644, uid: 0, gid: 0, data: notice });
    // Свой значок OBSOS (assets/icons/obsos, 08.11.2026): ярлык, панель
    // задач, меню «Пуск», уведомление об установке.
    let icon = crate::fimg::from_png(include_bytes!("../../assets/icons/obsos/obsos-256.png"))
        .context("значок OBSOS: PNG не разобрался")?;
    servo.file(&Entry { path: String::from("icon.fimg"), mode: 0o644, uid: 0, gid: 0, data: icon });
    servo.field("icon", "/opt/obsos/icon.fimg");
    // Подписанная сборка (N12, «неподписанные сборки» у Zervo): браузер ходит
    // в сеть и хранит пароли — `pkg install` проверяет подпись ключом системы
    // и отказывает пакету, подпись которого не сходится.
    let mut bytes = servo.finish();
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(Some(bytes))
}

/// llama.cpp пакетом (фаза 70d): программы llama.cpp, проверка библиотеки
/// C++ (`cxxdemo`) и маленькая модель stories15M — чтобы было что запустить
/// сразу. Свою модель человек кладёт рядом и называет ключом `-m`. Всё
/// собирает `cargo xtask thirdparty`; нет чего-нибудь — пакета нет.
fn llama(arch: Arch) -> Result<Option<Vec<u8>>> {
    let bin = crate::cbuild::sysroot(arch).join("bin");
    let model = crate::cbuild::games_dir().join("stories15M-q4_0.gguf");
    let programs = ["llama-simple", "llama-completion", "llama-bench", "cxxdemo"];
    if let Some(missing) = programs.iter().map(|name| bin.join(name)).chain([model.clone()]).find(|path| !path.is_file()) {
        say!("пакет llama пропущен: нет {} — собрать: cargo xtask thirdparty", missing.display());
        return Ok(None);
    }
    let mut llm = Builder::new(Kind::Package, "llama", "0.7.0");
    llm.field("summary", "llama.cpp: language models on the CPU, with the stories15M model");
    llm.field("about", "языковые модели на процессоре (llama.cpp)");
    // Модель читается отображением файла.
    llm.field("permissions", "files");
    for name in programs {
        let data = fs::read(bin.join(name)).with_context(|| format!("не удалось прочитать {name}"))?;
        llm.file(&Entry { path: format!("bin/{name}"), mode: 0o755, uid: 0, gid: 0, data });
    }
    let data = fs::read(&model).with_context(|| format!("не удалось прочитать {}", model.display()))?;
    llm.file(&Entry { path: String::from("models/stories15M-q4_0.gguf"), mode: 0o644, uid: 0, gid: 0, data });
    Ok(Some(llm.finish()))
}

/// Doom пакетом (фаза 68d): doomgeneric на SDL2 и данные Freedoom: Phase 1.
///
/// Пакетом, а не в образе: данные — 29 МБ, и в RAM-диск живой системы и в
/// каждый образ обновления им незачем. Ставится `pkg install
/// /media/freedoom-0.13.fpk`, по `start=` стол кладёт игру в «Пуск». Обе части
/// собирает `cargo xtask thirdparty`; нет любой — пакета нет, как нет и
/// программ из чужих исходников.
fn freedoom(arch: Arch) -> Result<Option<Vec<u8>>> {
    let program = crate::cbuild::sysroot(arch).join("bin/doom");
    let games = crate::cbuild::games_dir();
    let wad = games.join("freedoom1.wad");
    let license = games.join("freedoom-COPYING.txt");
    if !program.is_file() || !wad.is_file() || !license.is_file() {
        say!("пакет freedoom пропущен: нет {} или данных в {} — собрать: cargo xtask thirdparty", program.display(), games.display());
        return Ok(None);
    }
    let mut game = Builder::new(Kind::Package, "freedoom", "0.13");
    game.field("summary", "Doom (doomgeneric on SDL2) with Freedoom: Phase 1");
    game.field("caption", "Freedoom");
    game.field("about", "Doom на SDL2 с данными Freedoom");
    game.field("start", "/opt/freedoom/bin/doom -iwad /opt/freedoom/freedoom1.wad");
    // Окно — и файлы: Doom пишет настройки и сохранения в домашний каталог.
    game.field("permissions", "windows files");
    for (path, source, mode) in [
        ("bin/doom", &program, 0o755),
        ("freedoom1.wad", &wad, 0o644),
        ("COPYING.txt", &license, 0o644),
    ] {
        let data = fs::read(source).with_context(|| format!("не удалось прочитать {}", source.display()))?;
        game.file(&Entry { path: String::from(path), mode, uid: 0, gid: 0, data });
    }
    Ok(Some(game.finish()))
}

/// SDL Sopwith пакетом (фаза 68f): одна программа, данные в ней самой.
fn sopwith(arch: Arch) -> Result<Option<Vec<u8>>> {
    let program = crate::cbuild::sysroot(arch).join("bin/sopwith");
    if !program.is_file() {
        say!("пакет sopwith пропущен: нет {} — собрать: cargo xtask thirdparty", program.display());
        return Ok(None);
    }
    let mut game = Builder::new(Kind::Package, "sopwith", "2.9.0");
    game.field("summary", "SDL Sopwith, the 1984 biplane game, on SDL2");
    game.field("caption", "Sopwith");
    game.field("about", "биплан 1984 года на SDL2");
    game.field("start", "/opt/sopwith/bin/sopwith");
    game.field("permissions", "windows files");
    let data = fs::read(&program).with_context(|| format!("не удалось прочитать {}", program.display()))?;
    game.file(&Entry { path: String::from("bin/sopwith"), mode: 0o755, uid: 0, gid: 0, data });
    Ok(Some(game.finish()))
}

/// NetSurf пакетом (начато 03.11): программа и её ресурсы (стили, страницы,
/// сообщения). Ресурсы — в `share/netsurf`: туда смотрит путь, вшитый в
/// программу (`/opt/netsurf/share/netsurf`).
fn netsurf(arch: Arch) -> Result<Option<Vec<u8>>> {
    let sysroot = crate::cbuild::sysroot(arch);
    let program = sysroot.join("bin/netsurf");
    let share = sysroot.join("share/netsurf");
    if !program.is_file() || !share.join("Messages").is_file() {
        say!("пакет netsurf пропущен: нет {} — собрать: cargo xtask thirdparty --only netsurf", program.display());
        return Ok(None);
    }
    let mut browser = Builder::new(Kind::Package, "netsurf", "3.11");
    browser.field("summary", "NetSurf, a small web browser (HTML, CSS, no JavaScript)");
    browser.field("caption", "NetSurf");
    browser.field("about", "лёгкий браузер без JavaScript");
    browser.field("start", "/opt/netsurf/bin/netsurf");
    // Окно, сеть — и файлы: настройки и куки он пишет в `~/.netsurf`.
    browser.field("permissions", "windows files net");
    let data = fs::read(&program).with_context(|| format!("не удалось прочитать {}", program.display()))?;
    browser.file(&Entry { path: String::from("bin/netsurf"), mode: 0o755, uid: 0, gid: 0, data });
    for name in crate::netsurf::resources() {
        let path = share.join(name);
        let data = fs::read(&path).with_context(|| format!("не удалось прочитать {}", path.display()))?;
        browser.file(&Entry { path: format!("share/netsurf/{name}"), mode: 0o644, uid: 0, gid: 0, data });
    }
    Ok(Some(browser.finish()))
}

/// Пакет-драйвер учебной карты QEMU `edu`, подписанный рабочим ключом.
///
/// Один на носитель (`/media/edu-1.0.fpk`) и на каталог драйверов в
/// репозитории (Д4): два сборщика одного пакета однажды разошлись бы полем
/// манифеста, и `drvd` находил бы по сети не то, что на носителе.
pub fn edu_driver(arch: Arch, release: bool) -> Result<Vec<u8>> {
    edu_driver_version(arch, release, "1.0")
}

/// Тот же пакет другой версии (23.12, `update-packages`: драйвер прошлого
/// выпуска на машине, которую обновляют).
pub fn edu_driver_version(arch: Arch, release: bool, version: &str) -> Result<Vec<u8>> {
    let edudrv = build::packaged_program(arch, release, "edudrv")?;
    let edudrv_bytes = fs::read(&edudrv)
        .with_context(|| format!("не удалось прочитать {}", edudrv.display()))?;
    let mut edu = Builder::new(Kind::Package, "edu", version);
    edu.field("summary", "A driver for the QEMU edu card, run as a program");
    edu.field("permissions", "devices");
    edu.field("drives", "1234:11e8");
    // Какую программу запускать для устройства — её ищет `drvd` (Д3).
    edu.field("driver", "bin/edudrv");
    edu.file(&Entry { path: String::from("bin/edudrv"), mode: 0o755, uid: 0, gid: 0, data: edudrv_bytes });
    // Драйвер с правом на устройство подписывается рабочим ключом — тем же, что
    // обновления системы (Д2).
    let mut bytes = edu.finish();
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(bytes)
}

/// Версия `base.N`, где N - число коммитов, менявших `sources` (23.12). У
/// пакетов-драйверов версия была постоянной («1.0»), и установленная машина
/// никогда не узнавала, что драйвер новее. Число коммитов растёт только с
/// правкой самого драйвера: выпуск без неё не заставит машины качать пакет
/// заново. Нет git - `base`.
pub fn revised(base: &str, sources: &[&str]) -> String {
    let count = std::process::Command::new("git")
        .args(["rev-list", "--count", "HEAD", "--"])
        .args(sources)
        .current_dir(paths::workspace_root())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|text| text.trim().parse::<u32>().ok())
        .filter(|count| *count > 0);
    match count {
        Some(count) => format!("{base}.{count}"),
        None => String::from(base),
    }
}

/// The version of the packages of the Linux driver host.
fn ldhost_version() -> String {
    revised("1.0", &["tools/ldhost", "xtask/src/ldhost_c.rs"])
}

/// The name of the package of the Linux driver host with its wired network
/// drivers (13.12; it was `ldhost` on 11.12).
pub const LDHOST_NET: &str = "ldhost-net";
/// Its file name and 8.3 name on the medium.
pub const LDHOST_NET_FILE: &str = "ldhost-net-1.0.fpk";
pub const LDHOST_NET_ESP: &str = "LDHOSTNT";

/// Is a module of the host a wired network driver (its directory): Ethernet,
/// PHYs, USB network adapters - not Wi-Fi (`drivers/net/wireless`, a package
/// of its own).
fn wired_net(dir: &str) -> bool {
    dir.starts_with("drivers/net/") && !dir.starts_with("drivers/net/wireless")
}

/// The `vendor:device` pairs the wired drivers of the host claim, in the
/// order of their modules, without repeats (`ldhost_c::pci_ids`; with the
/// subsystem where the table names it, 21.12).
pub fn ldhost_net_drives(arch: Arch, release: bool) -> Result<Vec<fpk::Drive>> {
    let mut drives = Vec::new();
    for module in crate::ldhost_c::pci_ids(arch, release)? {
        if !wired_net(&module.dir) {
            continue;
        }
        for id in module.ids {
            if !drives.contains(&id) {
                drives.push(id);
            }
        }
    }
    crate::ldhost_c::plain_wins(&mut drives);
    Ok(drives)
}

/// The Linux driver host as a driver package (11.12, `docs/LINUX_DRIVER_HOST.md`;
/// `ldhost-net` since 13.12): the program `ldhost` of `tools/ldhost` with its
/// licence (GPL-2.0-only, a directory of its own), signed with the working key
/// like every package that asks for `devices`. It names every card its wired
/// network drivers claim (`drives`, read from their `pci_device_id` tables at
/// build time); `drvd` starts it for such a card **only if the kernel has no
/// driver of its own for it** or `/etc/drivers.cfg` gives the card to the
/// layer. The firmware of r8169/tg3/bnx2 is a package of its own
/// (`ldnetfw`), required when it was built.
///
/// On every medium (samples: `/media` of the installed system, the Live
/// system) - a card without a native driver gets its Linux driver without a
/// network.
pub fn ldhost_net(arch: Arch, release: bool, with_firmware: bool) -> Result<Vec<u8>> {
    let host = build::ldhost_program(arch, release)?;
    let host_bytes = fs::read(&host).with_context(|| format!("не удалось прочитать {}", host.display()))?;
    let license_path = paths::workspace_root().join("tools/ldhost/LICENSE");
    let license = fs::read(&license_path).with_context(|| format!("не удалось прочитать {}", license_path.display()))?;
    let drives = ldhost_net_drives(arch, release)?;
    if drives.is_empty() {
        bail!("драйвер-хост: ни один модуль из tools/ldhost/linux/MODULES не назвал карт (pci_device_id)");
    }
    let drives: Vec<String> = drives.iter().map(ToString::to_string).collect();
    let mut package = Builder::new(Kind::Package, LDHOST_NET, &ldhost_version());
    package.field("summary", "The Linux driver host with wired network drivers of Linux v6.12 (e1000, e1000e, igb, igc, r8169, tg3, ...): they run in a program, outside the kernel (GPL-2.0-only)");
    package.field("caption", "Драйверы сетевых карт из Linux");
    package.field("about", "проводные сетевые карты, для которых в ядре нет своего драйвера; драйверы Linux работают в отдельной программе");
    package.field("permissions", "devices");
    package.field("drives", &drives.join(" "));
    package.field("driver", "bin/ldhost");
    if with_firmware {
        package.requires(crate::ldnetfw::PACKAGE);
    }
    package.file(&Entry { path: String::from("bin/ldhost"), mode: 0o755, uid: 0, gid: 0, data: host_bytes });
    package.file(&Entry { path: String::from("share/licenses/ldhost/LICENSE"), mode: 0o644, uid: 0, gid: 0, data: license });
    let mut bytes = package.finish();
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(bytes)
}

/// The Linux driver host with the Wi-Fi drivers of Linux (19.12).
pub const LDHOST_WIFI: &str = "ldhost-wifi";
/// Its file name and 8.3 name on the medium.
pub const LDHOST_WIFI_FILE: &str = "ldhost-wifi-1.0.fpk";
pub const LDHOST_WIFI_ESP: &str = "LDHOSTWF";

/// Is the package `ldhost-wifi` built in this run: `FOSSAI_LDHOST_WIFI_PACKAGE=1`
/// (the release sets it). Every image of every scenario would otherwise build
/// iwlwifi and rtw88 and link the host twice.
pub fn ldhost_wifi_wanted() -> bool {
    std::env::var("FOSSAI_LDHOST_WIFI_PACKAGE").is_ok_and(|v| v == "1")
}

/// The Linux driver host with cfg80211/mac80211 and the Wi-Fi drivers of Linux
/// v6.12 (iwlwifi+iwlmvm, rtw88, ath9k, ath10k, rtw89, mt76 - mt7921e/mt7925e; `linux/MODULES.wifi`) as a driver package
/// (19.12). `drives` - the cards of `drivers/net/wireless` (hwsim has no PCI
/// id); `drvd` starts it for a card the kernel has no driver of its own for
/// (rtw88, rtw89, mt76, ath10k) or one `/etc/drivers.cfg` gives to the layer (`linux:8086:a370` -
/// Intel, whose native driver is the default). The Intel firmware is the
/// package `wifi-iwlwifi` (`/opt/wifi-iwlwifi/firmware`, `compat/src/mm.c`).
///
/// Builds the host with all Wi-Fi modules and links the run's own variant back.
pub fn ldhost_wifi(arch: Arch, release: bool) -> Result<Vec<u8>> {
    let (host_bytes, drives) = crate::ldhost_c::with_wifi(Some("1"), || {
        let host = build::build_ldhost(arch, release)?;
        let bytes = fs::read(&host).with_context(|| format!("не удалось прочитать {}", host.display()))?;
        let mut drives = Vec::new();
        for module in crate::ldhost_c::pci_ids(arch, release)? {
            // 21.12: the PCI table of brcmsmac's cards is the bus driver's
            // (bcma, `ids=` of MODULES.wifi keeps only brcmsmac's).
            if !module.dir.starts_with("drivers/net/wireless") && module.dir != "drivers/bcma" {
                continue;
            }
            for id in module.ids {
                if !drives.contains(&id) {
                    drives.push(id);
                }
            }
        }
        crate::ldhost_c::plain_wins(&mut drives);
        Ok((bytes, drives))
    })?;
    // The binary of the run back to what the environment says (a relink).
    crate::ldhost_c::with_wifi_env(|| build::build_ldhost(arch, release))?;
    if drives.is_empty() {
        bail!("драйвер-хост Wi-Fi: ни один модуль drivers/net/wireless не назвал карт (pci_device_id)");
    }
    let license_path = paths::workspace_root().join("tools/ldhost/LICENSE");
    let license = fs::read(&license_path).with_context(|| format!("не удалось прочитать {}", license_path.display()))?;
    // 21.12: `14e4:4365/14e4:4365`, `14e4:4355/14e4:4355` (brcmfmac's
    // `BRCMF_PCIE_DEVICE_SUB`) - not BCM43142 `14e4:4365` of other boards.
    let drives: Vec<String> = drives.iter().map(ToString::to_string).collect();
    let mut package = Builder::new(Kind::Package, LDHOST_WIFI, &ldhost_version());
    package.field("summary", "The Linux driver host with the Wi-Fi stack and drivers of Linux v6.12 (cfg80211, mac80211, iwlwifi with iwlmvm and iwldvm, rtw88, rtw89, rtlwifi, ath9k, ath10k, mt7921e, mt7925e, brcmfmac, brcmsmac on bcma): they run in a program, outside the kernel (GPL-2.0-only)");
    package.field("caption", "Драйверы Wi-Fi из Linux");
    package.field("about", "Wi-Fi-карты Intel, Realtek (rtw88, rtw89 - Wi-Fi 6/6E/7), MediaTek (mt7921e, mt7925e - Wi-Fi 6/6E/7) и Qualcomm Atheros (ath9k, ath10k - Wi-Fi 5), Realtek rtlwifi (802.11n), Broadcom (brcmfmac - BCM4350-4371, 43602; brcmsmac - BCM4313, BCM43224/43225) драйверами Linux в отдельной программе; Intel по умолчанию работает на своём драйвере ядра, драйвер Linux включается в Диспетчере устройств");
    package.field("permissions", "devices");
    package.field("drives", &drives.join(" "));
    package.field("driver", "bin/ldhost");
    package.requires(crate::iwlfw::PACKAGE);
    package.requires(crate::ldwififw::PACKAGE);
    package.file(&Entry { path: String::from("bin/ldhost"), mode: 0o755, uid: 0, gid: 0, data: host_bytes });
    package.file(&Entry { path: String::from("share/licenses/ldhost/LICENSE"), mode: 0o644, uid: 0, gid: 0, data: license });
    let mut bytes = package.finish();
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(bytes)
}

/// The Linux driver host of the card readers (22.12).
pub const LDHOST_STORAGE: &str = "ldhost-storage";
/// Its file name and 8.3 name on the medium.
pub const LDHOST_STORAGE_FILE: &str = "ldhost-storage-1.0.fpk";
pub const LDHOST_STORAGE_ESP: &str = "LDHOSTST";

/// Cards the storage host takes besides those of the id tables: QEMU's SD host
/// controller `-device sdhci-pci` (`1b36:0007`, the scenario `ldhost-block`).
/// sdhci-pci claims it - and every standard SD host controller - by its class
/// (`PCI_CLASS_SYSTEM_SDHCI`), which `drives` cannot name.
const STORAGE_EXTRA_DRIVES: [&str; 1] = ["1b36:0007"];

/// The `vendor:device` pairs the storage host claims: the id tables of
/// rtsx_pci (Realtek RTS5209, 5227, 5229, 522A, 5249, 524A, 525A, 5260,
/// 5261, 5228, 5264, RTL8411/8411B) and sdhci-pci (Ricoh, O2 Micro/BayHub,
/// Genesys, JMicron, Intel, AMD, ...), from their objects of the last build.
fn ldhost_storage_drives(arch: Arch, release: bool) -> Result<Vec<fpk::Drive>> {
    let mut drives = Vec::new();
    for module in crate::ldhost_c::pci_ids(arch, release)? {
        for id in module.ids {
            if !drives.contains(&id) {
                drives.push(id);
            }
        }
    }
    for extra in STORAGE_EXTRA_DRIVES {
        let id = fpk::Drive::parse(extra).ok_or_else(|| anyhow::anyhow!("плохой id {extra}"))?;
        if !drives.contains(&id) {
            drives.push(id);
        }
    }
    crate::ldhost_c::plain_wins(&mut drives);
    Ok(drives)
}

/// The Linux driver host of the card readers as a driver package (22.12):
/// the MMC core of Linux v6.12 with rtsx_pci + rtsx_pci_sdmmc (Realtek PCIe
/// card readers - a friend's Sony VAIO has RTS5209) and sdhci + sdhci-pci (SD
/// host controllers), and the host's block bridge: a card is a removable disk
/// of the kernel, mounted as `/usb*`. A package of its own, not `ldhost-net`:
/// another set of modules (the MMC core instead of the network drivers) - one
/// binary of the host would carry both for every network card, and the two
/// kinds of devices never share a process. On every medium, like
/// `ldhost-net`: `drvd` installs it from `/media` for a reader without a
/// network and starts it only while the reader is there.
pub fn ldhost_storage(arch: Arch, release: bool) -> Result<Vec<u8>> {
    let (host_bytes, drives) = crate::ldhost_c::with_wifi(Some("storage"), || {
        let host = build::build_ldhost(arch, release)?;
        let bytes = fs::read(&host).with_context(|| format!("не удалось прочитать {}", host.display()))?;
        Ok((bytes, ldhost_storage_drives(arch, release)?))
    })?;
    // The binary of the run back to what the environment says (a relink).
    crate::ldhost_c::with_wifi_env(|| build::build_ldhost(arch, release))?;
    if drives.is_empty() {
        bail!("драйвер-хост кардридеров: ни один модуль MODULES.storage не назвал карт (pci_device_id)");
    }
    let license_path = paths::workspace_root().join("tools/ldhost/LICENSE");
    let license = fs::read(&license_path).with_context(|| format!("не удалось прочитать {}", license_path.display()))?;
    let drives: Vec<String> = drives.iter().map(ToString::to_string).collect();
    let mut package = Builder::new(Kind::Package, LDHOST_STORAGE, &ldhost_version());
    package.field("summary", "The Linux driver host with the MMC core and SD card reader drivers of Linux v6.12 (rtsx_pci with rtsx_pci_sdmmc, sdhci-pci): an SD card is a removable disk of the system; they run in a program, outside the kernel (GPL-2.0-only)");
    package.field("caption", "Драйверы кардридеров из Linux");
    package.field("about", "кардридеры Realtek (RTS5209, RTS5227, RTS5229, RTS522A, RTS5249, RTS524A, RTS525A, RTS5260, RTS5261, RTS5228, RTL8411) и SD-контроллеры SDHCI драйверами Linux в отдельной программе; карта SD видна как флешка");
    package.field("permissions", "devices");
    package.field("drives", &drives.join(" "));
    package.field("driver", "bin/ldhost");
    package.file(&Entry { path: String::from("bin/ldhost"), mode: 0o755, uid: 0, gid: 0, data: host_bytes });
    package.file(&Entry { path: String::from("share/licenses/ldhost/LICENSE"), mode: 0o644, uid: 0, gid: 0, data: license });
    let mut bytes = package.finish();
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(bytes)
}

/// The file of [`subsys_probe`] in `/media`.
pub const SUBSYS_PROBE_FILE: &str = "subsys-probe-1.0.fpk";

/// A package for the scenario `drvd-firstboot-nonet` (21.12): it names only
/// cards with a subsystem, as `ldhost-wifi` names brcmfmac's BCM4365 and
/// BCM4355 - `drvd which` must find it for `14e4:4365/14e4:4365` and not for
/// BCM43142 `14e4:4365/105b:e071`. Never installed: unsigned, no files.
pub fn subsys_probe() -> Vec<u8> {
    let mut package = Builder::new(Kind::Package, "subsys-probe", "1.0");
    package.field("summary", "The harness: drives only cards with a given subsystem (never installed)");
    package.field("drives", "14e4:4365/14e4:4365 14e4:4355/14e4:4355");
    package.field("driver", "bin/none");
    package.finish()
}

/// Пакеты-драйверы, которые уезжают в каталог драйверов репозитория (Д4).
pub fn drivers(arch: Arch, release: bool) -> Result<Vec<Vec<u8>>> {
    let mut out = vec![edu_driver(arch, release)?];
    if let Some(wifi) = crate::ath12k::package(arch, release)? {
        out.push(wifi);
    }
    // Intel Wi-Fi firmware (03.12): the catalogue delivers it to a machine
    // whose medium did not carry it.
    if arch == Arch::X86_64 {
        if let Some(firmware) = crate::iwlfw::package_if_possible()? {
            out.push(firmware);
        }
    }
    // The Linux driver host (23.12): a machine installed from an older ISO, or
    // one whose driver got newer, takes it from here; the firmware it requires
    // is in the catalogue too (`requires=`). The storage and Wi-Fi hosts are
    // built only when the run builds them for the medium.
    let net_firmware = crate::ldnetfw::package_if_possible()?;
    let with_firmware = net_firmware.is_some();
    out.extend(net_firmware);
    out.push(ldhost_net(arch, release, with_firmware)?);
    if arch == Arch::X86_64 && ldhost_wifi_wanted() {
        out.push(ldhost_storage(arch, release)?);
        out.push(crate::ldwififw::package()?);
        out.push(ldhost_wifi(arch, release)?);
    }
    Ok(out)
}

/// Содержимое текстового файла в пакете `hello`.
///
/// Строка внутри узнаваемая и проверяется стендом: «файл распаковался» надо
/// доказать содержимым, а не тем, что он есть.
const README: &str =
    "This file arrived inside hello-1.0.fpk and was unpacked by pkg install.\n";

/// Содержимое файла в пакете `extra`.
///
/// Ровно двенадцать байт, и это не случайность: стенд подменяет его строкой
/// **той же длины**, чтобы проверить контрольную сумму, а не размер. Проверка,
/// ловящая только другой размер, пропустила бы подменённую программу — то есть
/// ровно тот случай, ради которого сумма и считается.
///
/// Лежит он в корне пакета, а не в подкаталоге, и тоже не из лени: команда
/// подмены уезжает в гостя по серийной линии, а у PL011 на AArch64 приёмный
/// FIFO — 32 байта. `echo ... > /opt/extra/share/extra.txt` обрывался ровно на
/// тридцать втором знаке, пока оболочка перерисовывала окно. Подкаталог, чтобы
/// проверить уборку каталогов при удалении, есть у пакета `hello`.
const EXTRA: &str = "packaged-ok\n";

/// Точки монтирования раздела состояния.
///
/// Список обязан совпадать с тем, что создаёт установщик и что монтирует ядро.
/// Все три копии короткие и на виду: расхождение выглядело бы как пропавший
/// каталог, а не как ошибка.
const STATE_BRANCHES: [&str; 5] = ["etc", "home", "root", "var", "opt"];

/// Как называется файл обновления системы.
pub fn system_file_name(version: &str) -> String {
    format!("freeos-{version}.fpk")
}

/// Меньше какого размера образ корня для обновления не бывает.
///
/// Сам размер считается по содержимому ([`update_root_bytes`]): образ **меньше**
/// раздела, в который ляжет, и это не экономия: ext2 описывает свой размер в
/// суперблоке, поэтому файловая система на 24 МиБ, записанная в начало раздела
/// на гигабайт, монтируется и работает — просто не пользуется остатком. Гнать
/// по линии гигабайт нулей ради того, чтобы «совпало», было бы бессмысленно.
const UPDATE_ROOT_MIN_BYTES: u64 = 24 * 1024 * 1024;

/// Сколько места отвести под образ корня, который уезжает в обновление.
///
/// По содержимому, а не константой. Константа в 24 МиБ держалась, пока
/// программы были мелкими; с фазой 54 в `/bin` едет `big` на шесть мегабайт, и
/// на aarch64 образ перестал собираться («the filesystem has no free blocks
/// left») — четыре сценария обновления падали, не запустив гостя. Запас в
/// четверть — на метаданные ext2 и каталоги; округление до мегабайта — чтобы
/// размер не менялся от каждого байта в программе.
fn update_root_bytes(programs: &[(&'static str, PathBuf)]) -> Result<u64> {
    const MIB: u64 = 1024 * 1024;
    let mut content = 0u64;
    for (_, path) in programs {
        content += fs::metadata(path)
            .with_context(|| format!("не удалось узнать размер {}", path.display()))?
            .len();
    }
    // Тот же список, по которому образ и собирается: считать размер по одному
    // набору, а писать другой — это ровно тот способ получить «не хватило
    // места» на файле, который в расчёт не попал.
    for group in &crate::arch::IMAGE_SHARE {
        for (name, _) in group.files {
            let source = paths::initrd_source_dir().join(group.dir).join(name);
            content += fs::metadata(&source)
                .with_context(|| format!("не удалось узнать размер {}", source.display()))?
                .len();
        }
    }
    for file in crate::cbuild::foreign_files() {
        content += fs::metadata(&file.host)
            .with_context(|| format!("не удалось узнать размер {}", file.host.display()))?
            .len();
    }
    let wanted = (content + content / 4).div_ceil(MIB) * MIB;
    Ok(wanted.max(UPDATE_ROOT_MIN_BYTES))
}

/// Собрать обновление системы: образ корня, ядро и initrd одним контейнером.
///
/// `broken` делает образ корня заведомо непригодным — суперблок затирается
/// нулями. Это не «испорченный файл», а испорченная **система**: контейнер
/// цел, контрольные суммы сходятся, `sysupdate` его принимает и записывает, а
/// загрузка со слота не удаётся. Ровно та неисправность, ради которой
/// существует откат: если бы обновление отвергалось на входе, откатывать было
/// бы нечего.
/// Каким собирается образ обновления.
///
/// Три варианта, и два последних существуют ради проверок, без которых первый
/// ничего не доказывает: система, принимающая что угодно, ставит годный образ
/// ровно так же успешно, как правильная.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Flavour {
    /// Годный: подписан ключом, которому система доверяет.
    Good,
    /// **Подписан верно**, но внутри — испорченный том. Так и задумано: подпись
    /// удостоверяет происхождение, а не исправность, и слот с таким образом
    /// обязан отвергнуться на **загрузке**, а не при установке, — иначе
    /// проверять откат было бы нечем.
    Broken,
    /// Целый, но подписан чужим ключом. Обязан быть отвергнут при `apply`.
    Forged,
}

pub fn build_system(
    arch: Arch,
    release: bool,
    version: &str,
    kernel: &Path,
    initrd: &Path,
    programs: &[(&'static str, PathBuf)],
    flavour: Flavour,
) -> Result<Package> {
    let root = build_root_image(version, programs, flavour == Flavour::Broken)?;
    let kernel_bytes = fs::read(kernel)
        .with_context(|| format!("не удалось прочитать ядро {}", kernel.display()))?;
    let initrd_bytes = fs::read(initrd)
        .with_context(|| format!("не удалось прочитать initrd {}", initrd.display()))?;

    let mut system = Builder::new(Kind::System, "freeos", version);
    system.field("arch", arch.name());
    // Ядро и initrd едут вместе с корнем, а не отдельно, и это требование
    // формата, а не удобство: их связывают номера системных вызовов, и слот, в
    // котором ядро от одной версии, а `/bin` от другой, — это система, которая
    // ломается молча.
    system.blob("image", &root);
    system.blob("kernel", &kernel_bytes);
    system.blob("initrd", &initrd_bytes);

    let dir = output_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("не удалось создать каталог {}", dir.display()))?;
    let file_name = match flavour {
        Flavour::Good => system_file_name(version),
        Flavour::Broken => String::from("freeos-broken.fpk"),
        Flavour::Forged => String::from("freeos-forged.fpk"),
    };
    let path = dir.join(&file_name);
    let mut bytes = system.finish();
    // Подпись ставится последней: она считается по готовому заголовку и
    // манифесту, то есть по тому, что уже собрано.
    let key = match flavour {
        Flavour::Forged => crate::keys::stranger()?,
        _ => crate::keys::release()?,
    };
    crate::keys::sign(&mut bytes, &key);
    fs::write(&path, &bytes)
        .with_context(|| format!("не удалось записать {}", path.display()))?;
    say!(
        "обновление: {} ({} МиБ{})",
        path.display(),
        bytes.len() / (1024 * 1024),
        match flavour {
            Flavour::Good => "",
            Flavour::Broken => ", заведомо неисправное внутри",
            Flavour::Forged => ", подписано чужим ключом",
        }
    );
    let _ = release;
    Ok(Package { file_name, path })
}

/// Чем негоден маленький контейнер для проверок «отвергнут до записи».
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Bad {
    /// Подпись верная (манифест цел), но байт образа корня перевернут уже после
    /// подписания: CRC и SHA-256 куска не сойдутся с подписанным манифестом.
    Corrupt,
    /// Контейнер целый, но не подписан вовсе.
    Unsigned,
}

/// Имя файла негодного контейнера в `/media`.
pub const fn bad_file_name(bad: Bad) -> &'static str {
    match bad {
        Bad::Corrupt => "freeos-corrupt.fpk",
        Bad::Unsigned => "freeos-unsigned.fpk",
    }
}

/// Собрать маленький (около 1 МиБ) негодный контейнер обновления (09.12).
///
/// Маленький нарочно: сценарии, которым нужен годный и **новее установленного**
/// контейнер, берут настоящий `freeos-0.10.fpk`; а «повреждён» и «не подписан»
/// не требуют ни настоящего корня, ни места на диске стенда (три настоящих
/// контейнера по 112 МБ там уже едва помещаются). Версия та же, что у годного:
/// проверка «новее» идёт раньше проверки целостности и обязана её пройти, иначе
/// сценарий проверял бы отказ по версии, а не по порче.
pub fn build_small_bad(arch: Arch, bad: Bad) -> Result<Package> {
    let image: Vec<u8> = (0..(1usize << 20)).map(|i| (i.wrapping_mul(31) >> 3) as u8).collect();
    let kernel = vec![0x7f_u8; 4096];
    let initrd = vec![0x5a_u8; 4096];

    let mut system = Builder::new(Kind::System, "freeos", UPDATE_VERSION);
    system.field("arch", arch.name());
    system.blob("image", &image);
    system.blob("kernel", &kernel);
    system.blob("initrd", &initrd);
    let mut bytes = system.finish();
    if bad == Bad::Corrupt {
        let key = crate::keys::release()?;
        crate::keys::sign(&mut bytes, &key);
        // Полезная нагрузка — хвост файла: образ, затем ядро и initrd без
        // выравнивания. Последний байт образа лежит перед ними.
        let at = bytes.len() - kernel.len() - initrd.len() - 1;
        bytes[at] ^= 0xFF;
    }

    let dir = output_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("не удалось создать каталог {}", dir.display()))?;
    let file_name = String::from(bad_file_name(bad));
    let path = dir.join(&file_name);
    fs::write(&path, &bytes)
        .with_context(|| format!("не удалось записать {}", path.display()))?;
    say!("обновление: {} ({} КиБ, {})", path.display(), bytes.len() / 1024, match bad {
        Bad::Corrupt => "подписано верно, байт образа перевёрнут",
        Bad::Unsigned => "не подписано",
    });
    Ok(Package { file_name, path })
}

/// Собрать образ корня для обновления.
///
/// Кладётся туда ровно то, что делает систему системой: `/bin` с программами и
/// `/os-release` с версией. Всё остальное — `/etc/passwd`, `/home`, `/var`,
/// `/opt` — живёт на разделе состояния, которого обновление не касается, и
/// класть их сюда значило бы обещать, что обновление затрёт настройки и данные.
///
/// Пустые каталоги веток состояния создаются здесь же, и это не украшение: они
/// точки монтирования, и без них `ls /` на новой системе не показал бы ни
/// `/etc`, ни `/home` — смонтированная ветка видна потому, что каталог под ней
/// существует.
fn build_root_image(
    version: &str,
    programs: &[(&'static str, PathBuf)],
    broken: bool,
) -> Result<Vec<u8>> {
    let sectors = update_root_bytes(programs)? / 512;
    let mut disk = disk::MemDisk::new(sectors)
        .context("не хватило памяти под образ корня для обновления")?;

    let options = ext2::FormatOptions {
        label: "FreeOS",
        // Идентификатор выводится из версии: два обновления с одинаковым UUID
        // выглядели бы для чужих утилит как один и тот же том.
        uuid: uuid_from(version),
        // Время фиксировано ради воспроизводимости образа: одна и та же сборка
        // обязана давать один и тот же файл, иначе слепок пересборки бесполезен.
        time: 0,
    };
    let mut fs_image = ext2::format(&mut disk, 0, sectors, &options)
        .map_err(|err| anyhow::anyhow!("не удалось отформатировать образ корня: {err}"))?;

    // Точки монтирования. Пустые каталоги, за которыми при работе системы стоит
    // раздел состояния: смонтированная ветка видна потому, что каталог под ней
    // существует, и без них `ls /` на новой системе не показал бы ни `/etc`, ни
    // `/home`.
    for branch in STATE_BRANCHES {
        fs_image
            .create_dir_path(&mut disk, branch, 0o755, 0, 0)
            .map_err(|err| anyhow::anyhow!("не удалось создать /{branch} в образе: {err}"))?;
    }

    // Версия образа лежит в корне, а не в `/etc`: `/etc` принадлежит состоянию
    // и переживает обновление, а этот файл описывает **образ** и обязан
    // заменяться вместе с ним. Тот же путь пишет и установщик.
    let release_text = format!(
        "# FreeOS release, written into the slot image by xtask\n\
         version={version}\n"
    );
    fs_image
        .write_file_path(&mut disk, "os-release", release_text.as_bytes(), 0o644, 0, 0)
        .map_err(|err| anyhow::anyhow!("не удалось записать /os-release: {err}"))?;

    // Доверенные ключи обновления. Лежат рядом с версией и по той же причине:
    // они описывают **образ**, а не машину, и обязаны заменяться вместе с ним —
    // иначе новая версия не смогла бы принести новый ключ, а старая узнала бы о
    // смене ключа только тем, что перестала обновляться.
    let keys_text = crate::keys::trusted_text()?;
    fs_image
        .write_file_path(&mut disk, "os-keys", keys_text.as_bytes(), 0o644, 0, 0)
        .map_err(|err| anyhow::anyhow!("не удалось записать /os-keys: {err}"))?;

    // Всё, что образ несёт под `/usr/share`. Обновление обязано нести **тот
    // же** набор, что кладёт установщик, и причина не в аккуратности: `/etc`,
    // `/home`, `/opt` живут на разделе состояния, до которого обновление не
    // дотягивается, а `/usr/share` принадлежит образу и заменяется вместе с
    // ним. Чего образ не принёс, того на обновлённой машине не станет.
    //
    // Список берётся общий — `arch::IMAGE_SHARE`, тот же, по которому
    // собирается установочный носитель. До 21.09.2026 здесь был свой набор
    // циклов, и он отстал: эталонные настройки и .NET образ нёс, а образец Lua
    // и страницу веб-сервера — нет. Обновлённая машина их теряла.
    for group in &crate::arch::IMAGE_SHARE {
        // Недостающие звенья пути `create_dir_path` создаёт сам, а уже
        // существующие находит: `usr` и `usr/share` общие у всех групп.
        for dir in std::iter::once(group.dir.to_string())
            .chain(group.subdirs.iter().map(|sub| format!("{}/{sub}", group.dir)))
        {
            fs_image
                .create_dir_path(&mut disk, &dir, 0o755, 0, 0)
                .map_err(|err| anyhow::anyhow!("не удалось создать /{dir} в образе: {err}"))?;
        }
        for (name, _) in group.files {
            let source = paths::initrd_source_dir().join(group.dir).join(name);
            let data = fs::read(&source)
                .with_context(|| format!("не удалось прочитать {}", source.display()))?;
            let target = format!("{}/{name}", group.dir);
            fs_image
                .write_file_path(&mut disk, &target, &data, 0o644, 0, 0)
                .map_err(|err| anyhow::anyhow!("не удалось записать /{target} в образ: {err}"))?;
        }
    }

    // Чужие файлы образа — шрифты (фаза 61): тот же набор, что кладёт
    // установщик.
    for file in crate::cbuild::foreign_files() {
        let data = fs::read(&file.host).with_context(|| format!("не удалось прочитать {}", file.host.display()))?;
        fs_image
            .write_file_path(&mut disk, &file.image, &data, 0o644, 0, 0)
            .map_err(|err| anyhow::anyhow!("не удалось записать /{} в образ: {err}", file.image))?;
    }

    fs_image
        .create_dir_path(&mut disk, "bin", 0o755, 0, 0)
        .map_err(|err| anyhow::anyhow!("не удалось создать /bin в образе: {err}"))?;
    for (name, path) in programs {
        let data = fs::read(path)
            .with_context(|| format!("не удалось прочитать программу {}", path.display()))?;
        fs_image
            .write_file_path(&mut disk, &format!("bin/{name}"), &data, 0o755, 0, 0)
            .map_err(|err| anyhow::anyhow!("не удалось записать /bin/{name}: {err}"))?;
    }
    // Имена родных утилит оболочки (21.12) - тот же набор, что кладут RAM-диск
    // и установщик.
    if programs.iter().any(|(name, _)| *name == crate::nativeutils::PROGRAM) {
        fs_image
            .create_dir_path(&mut disk, crate::nativeutils::STUB_DIR, 0o755, 0, 0)
            .map_err(|err| anyhow::anyhow!("не удалось создать /{}: {err}", crate::nativeutils::STUB_DIR))?;
        for (image, _) in crate::nativeutils::stub_files()? {
            fs_image
                .write_file_path(&mut disk, &image, crate::nativeutils::STUB, 0o755, 0, 0)
                .map_err(|err| anyhow::anyhow!("не удалось записать /{image}: {err}"))?;
        }
    }

    fs_image
        .flush_everywhere(&mut disk)
        .map_err(|err| anyhow::anyhow!("не удалось сбросить образ корня: {err}"))?;
    // Том закрывается чисто: система, поднявшаяся с нового слота, не должна
    // объявлять его грязным и проверять целиком на первой же загрузке.
    fs_image
        .mark_clean(&mut disk)
        .map_err(|err| anyhow::anyhow!("не удалось пометить образ чистым: {err}"))?;

    let mut bytes = disk.into_vec();
    if broken {
        // Суперблок ext2 лежит по смещению 1024 и занимает 1024 байта.
        // Затирается именно он, а не весь образ: система обязана отвергнуть
        // слот на монтировании — то есть пройдя чтение с диска и разбор GPT, —
        // а не на первом же нечитаемом секторе.
        let end = (1024 + 1024).min(bytes.len());
        bytes[1024..end].fill(0);
    }
    if bytes.len() % 512 != 0 {
        bail!("образ корня не кратен сектору: {} байт", bytes.len());
    }
    Ok(bytes)
}

/// Положить обновления системы в уже установленный образ.
///
/// Делает то, что сделал бы человек с флешкой: открывает корневой раздел
/// установленного диска и кладёт в `/media` два контейнера — годный и заведомо
/// неисправный. Оба нужны стенду: первый проверяет, что обновление работает,
/// второй — что откат работает, а второе важнее первого.
///
/// Почему не через установочный носитель, сказано в заголовке
/// [`crate::diskfile`].
pub fn place_updates(
    disk_path: &Path,
    arch: Arch,
    release: bool,
    kernel: &Path,
    initrd: &Path,
    programs: &[(&'static str, PathBuf)],
) -> Result<()> {
    use disk::BlockDevice as _;

    let good = build_system(arch, release, UPDATE_VERSION, kernel, initrd, programs, Flavour::Good)?;
    let broken = build_system(arch, release, UPDATE_VERSION, kernel, initrd, programs, Flavour::Broken)?;
    let forged = build_system(arch, release, UPDATE_VERSION, kernel, initrd, programs, Flavour::Forged)?;
    // Small hostile containers (09.12): corrupt after signing, and unsigned.
    let corrupt = build_small_bad(arch, Bad::Corrupt)?;
    let unsigned = build_small_bad(arch, Bad::Unsigned)?;

    let mut dev = crate::diskfile::DiskFile::open(disk_path, 512)?;
    let table = disk::gpt::read(&mut dev)
        .map_err(|err| anyhow::anyhow!("на образе {} нет GPT: {err}", disk_path.display()))?;
    let root = table
        .find(disk::gpt::FREEOS_ROOT_TYPE)
        .ok_or_else(|| anyhow::anyhow!("на образе нет корневого раздела слота A"))?;
    let first_lba = root.first_lba;

    let mut fs = ext2::Editor::open(&mut dev, first_lba)
        .map_err(|err| anyhow::anyhow!("корневой раздел не открывается: {err}"))?;
    // Том помечается используемым на время правки и чистым в конце — ровно так
    // же, как это делает установщик. Без этого система при следующей загрузке
    // объявила бы корень грязным и проверила бы его целиком.
    fs.mark_dirty(&mut dev)
        .map_err(|err| anyhow::anyhow!("не удалось пометить том используемым: {err}"))?;

    // Освободить место под три контейнера по 112 МБ. С фазы 71i установщик
    // кладёт в `/media` пакеты Linux (корень Debian и Chromium — 400 МБ), и на
    // корне в 511 МиБ контейнеры рядом с ними не помещались: `rollback` и
    // `update` падали на «no free blocks left» в полном прогоне 24.10. Всё,
    // что этим файлам нужно, идёт в цепочке раньше (`linux-debian` …
    // `chromium-window`, `httpd-load` с большим файлом); после `install` они
    // снова на месте.
    let media = fs
        .lookup(&mut dev, ext2::ROOT_INODE, "media")
        .map_err(|err| anyhow::anyhow!("не удалось прочитать корень образа: {err}"))?;
    if let Some((dir, _)) = media {
        for name in [crate::debian::PACKAGE_FILE, crate::chromium::PACKAGE_FILE, crate::java::PACKAGE_FILE, crate::proton::PACKAGE_FILE, crate::tmnf::PACKAGE_FILE, crate::obs::PACKAGE_FILE, crate::vlc::PACKAGE_FILE, crate::rupor::PACKAGE_FILE, crate::nodejs::PACKAGE_FILE, BIG_FILE_NAME] {
            match fs.unlink(&mut dev, dir, name) {
                Ok(()) => say!("стенд: /media/{name} убран, чтобы освободить место под обновления"),
                Err(ext2::Error::NotFound) => {}
                Err(err) => return Err(anyhow::anyhow!("не удалось убрать /media/{name}: {err}")),
            }
        }
    }

    for package in [&good, &broken, &forged, &corrupt, &unsigned] {
        let data = fs::read(&package.path)
            .with_context(|| format!("не удалось прочитать {}", package.path.display()))?;
        let target = format!("media/{}", package.file_name);
        // Файл мог остаться от прошлого прогона: диск переживает прогон, а
        // записанное переживает диск.
        if let Some((dir, _)) = media {
            let _ = fs.unlink(&mut dev, dir, &package.file_name);
        }
        match fs.write_file_path(&mut dev, &target, &data, 0o644, 0, 0) {
            Ok(_) => {}
            Err(ext2::Error::Exists) => {
                // Уже лежит с прошлого раза и того же содержимого — перезаписи
                // ext2-редактор не умеет, а второй раз класть то же самое
                // незачем.
            }
            Err(err) => {
                return Err(anyhow::anyhow!("не удалось записать /{target}: {err}"));
            }
        }
        say!("обновление положено в образ: /{target} ({} байт)", data.len());
    }

    fs.flush_everywhere(&mut dev)
        .map_err(|err| anyhow::anyhow!("не удалось сбросить корневой раздел: {err}"))?;
    fs.mark_clean(&mut dev)
        .map_err(|err| anyhow::anyhow!("не удалось пометить том чистым: {err}"))?;
    dev.flush()
        .map_err(|err| anyhow::anyhow!("не удалось сбросить образ: {err}"))?;
    Ok(())
}

/// Сколько байт в файле, которым проверяется **масштаб** отображения.
///
/// Двести мебибайт выбраны не «на глаз», а относительно предела ядра: область
/// файлового отображения держит резидентными не больше 4096 страниц, то есть
/// 16 МиБ (`RESIDENT_MAX_PAGES` в `kernel/src/user/mod.rs`). Здесь страниц в
/// пятьдесят раз больше, чем помещается, и вытеснение поэтому не «может
/// случиться», а обязано случиться сорок семь тысяч раз. Файл поменьше уместился
/// бы под пределом целиком — и сценарий доказывал бы работу подкачки, ни разу
/// её не включив.
///
/// Цена названа вслух: столько же байт стенд строит в памяти хоста и столько же
/// кладёт в образ (см. [`big_file_bytes`] и [`place_big_file`]).
pub const BIG_FILE_BYTES: usize = 64 * 1024 * 1024;

/// Имя файла в `/media` установленной системы.
pub const BIG_FILE_NAME: &str = "big.dat";

/// Через сколько байт берётся следующий отсчёт.
///
/// Сотня, потому что ровно столько по умолчанию берёт сама программа
/// (`DEFAULT_STRIDE` в `crates/user-progs/src/bin/filemap.rs`). Разойдись эти
/// два числа — и ожидаемая сумма перестала бы быть ожидаемой, причём молча.
const BIG_FILE_STRIDE: usize = 100;

/// Свёртка FNV-1a по каждому сотому байту файла — то число, которое обязан
/// напечатать гость.
///
/// # Почему свёртка, а не сумма
///
/// Сумма не зависит от порядка слагаемых. Отображение, в котором две страницы
/// поменялись местами или обе ведут на один кадр, дало бы ровно тот же ответ,
/// что исправное, — то есть проверка суммой не ловит именно ту ошибку, ради
/// которой её тут и заводят. Свёртка, где каждый байт домножает накопленное, к
/// порядку чувствительна. То же рассуждение записано и со стороны гостя, в
/// заголовке программы: числа обязаны считаться одинаково с обеих сторон.
///
/// # Почему число выписано, а не считается при сборке сценария
///
/// Потому что проверка обязана быть **чужой**. Число, посчитанное здесь тем же
/// кодом, что кладёт файл, сошлось бы с напечатанным и в том случае, когда
/// генератор ошибся: сценарий сверял бы одну реализацию с ней же самой.
/// Выписанное число посчитано отдельно и вне этого дерева, а модуль
/// `big_file_check` в конце файла сверяет с ним генератор — то есть падает тот,
/// кто ошибся, а не оба молча.
///
/// Есть и вторая, скучная причина: [`crate::harness::scenarios::Step`] хранит
/// `&'static str`, а превратить `u64` в строковый литерал на этапе компиляции
/// нечем — `concat!` берёт литералы, не константы. Поэтому строка ниже
/// существует целиком, а тест следит, чтобы она кончалась этим числом.
pub const BIG_FILE_CHECKSUM: u64 = 12_530_236_768_682_792_638;

/// Строка целиком — ровно в том виде, в каком её печатает гость.
///
/// Сценарий ждёт именно её, а не собирает по кускам: подстрока без числа
/// проверяла бы, что программа досчитала, но не что она досчитала **до того
/// самого**.
/// Строка, которой программа называет длину файла.
///
/// Тоже константой, и по той же причине, что и свёртка: `Step` держит
/// `&'static str`, а подставить в литерал значение [`BIG_FILE_BYTES`] на этапе
/// сборки нечем. Разъехаться им не даёт проверка на хосте — она сверяет обе
/// строки с числами, из которых они собраны.
pub const BIG_FILE_SIZE_LINE: &str = "filemap: /media/big.dat is 67108864 bytes";

pub const BIG_FILE_CHECKSUM_LINE: &str =
    "filemap: checksum over every 100th byte is 12530236768682792638";

/// Байт файла по его смещению.
///
/// Зависит и от номера страницы (`index >> 12`), и от смещения внутри неё, и в
/// этом весь смысл. Узор, зависящий только от смещения, повторялся бы в каждой
/// странице — и отображение, где две виртуальные страницы смотрят на один
/// кадр, дало бы правильную сумму. Узор, зависящий только от номера страницы,
/// не заметил бы сдвига внутри неё. Здесь не проходит ни то, ни другое.
pub const fn big_file_byte(index: usize) -> u8 {
    (((index >> 12) ^ index) & 0xFF) as u8
}

/// Построить содержимое файла целиком.
///
/// Двести мебибайт в куче хоста — и это осознанная плата, а не недосмотр:
/// [`ext2::Editor::write_file_path`] принимает один сплошной `&[u8]`, то есть
/// иначе пришлось бы заводить файл вручную и дописывать его кусками через
/// `write_at`. Кусками было бы экономнее по памяти и дороже по коду ровно там,
/// где код обязан повторять то, что рядом уже делает [`place_updates`].
/// Двести мебибайт на машине, которая собирает ядро, ничего не стоят.
fn big_file_bytes() -> Vec<u8> {
    let mut data = Vec::with_capacity(BIG_FILE_BYTES);
    data.extend((0..BIG_FILE_BYTES).map(big_file_byte));
    data
}

/// Положить в установленный образ файл, который заведомо не помещается под
/// предел резидентных страниц.
///
/// Делает ровно то же и ровно тем же способом, что [`place_updates`]: открывает
/// корневой раздел уже установленного диска, помечает том используемым, кладёт
/// файл в `/media` и закрывает том чисто. Отдельная функция, а не флаг у той —
/// потому что содержимое здесь не читается из файла, а вычисляется, и общего у
/// них ровно один абзац кода из десяти.
///
/// # Почему файл не перезаписывается
///
/// Диск переживает прогон, а записанное переживает диск: цепочка сценариев
/// установленной системы работает с одним и тем же образом, и файл, положенный
/// в первом прогоне, лежит в нём и во втором. Двести мебибайт — это несколько
/// сотен тысяч обращений к образу через [`crate::diskfile::DiskFile`], то есть
/// десятки секунд на каждом прогоне ни за что. Поэтому наличие проверяется
/// **до** построения содержимого: узнать «уже лежит» по отказу
/// `ext2::Error::Exists`, как это делает [`place_updates`], здесь означало бы
/// сначала собрать двести мебибайт и только потом выяснить, что они не нужны.
pub fn place_big_file(disk_path: &Path) -> Result<()> {
    use disk::BlockDevice as _;

    let mut dev = crate::diskfile::DiskFile::open(disk_path, 512)?;
    let table = disk::gpt::read(&mut dev)
        .map_err(|err| anyhow::anyhow!("на образе {} нет GPT: {err}", disk_path.display()))?;
    let root = table
        .find(disk::gpt::FREEOS_ROOT_TYPE)
        .ok_or_else(|| anyhow::anyhow!("на образе нет корневого раздела слота A"))?;
    let first_lba = root.first_lba;

    let mut fs = ext2::Editor::open(&mut dev, first_lba)
        .map_err(|err| anyhow::anyhow!("корневой раздел не открывается: {err}"))?;

    // Каталога `/media` может не быть вовсе: его заводит тот, кто первым
    // положил туда файл, а сценарии обновления в этой цепочке могли и не
    // запускаться. Отсутствие каталога — это «файла нет», а не ошибка.
    let media = fs
        .lookup(&mut dev, ext2::ROOT_INODE, "media")
        .map_err(|err| anyhow::anyhow!("не удалось прочитать корень образа: {err}"))?;
    let existing = match media {
        Some((dir, _)) => fs
            .lookup(&mut dev, dir, BIG_FILE_NAME)
            .map_err(|err| anyhow::anyhow!("не удалось прочитать /media: {err}"))?,
        None => None,
    };
    // Имени мало: оно переживает смену размера, а размер здесь — часть условия
    // задачи. Файл от прошлого прогона, собранный по другой константе, дал бы
    // другую свёртку, и стенд ждал бы от гостя число, которого тот не мог бы
    // получить ни при какой исправной работе ядра. Поэтому «уже лежит» здесь
    // означает «лежит **тот самый**», а всё прочее сносится и кладётся заново.
    if let (Some((dir, _)), Some((number, _))) = (media, existing) {
        let size = fs.size_of(&mut dev, number).map_err(|err| {
            anyhow::anyhow!("не удалось прочитать размер /media/{BIG_FILE_NAME}: {err}")
        })?;
        if size == BIG_FILE_BYTES as u64 {
            say!(
                "стенд: /media/{} уже лежит в образе, заново не строим; от гостя ждём свёртку {}",
                BIG_FILE_NAME,
                BIG_FILE_CHECKSUM
            );
            return Ok(());
        }
        say!(
            "стенд: /media/{} в образе длиной {} вместо {} — кладём заново",
            BIG_FILE_NAME,
            size,
            BIG_FILE_BYTES
        );
        fs.mark_dirty(&mut dev)
            .map_err(|err| anyhow::anyhow!("не удалось пометить том используемым: {err}"))?;
        fs.unlink(&mut dev, dir, BIG_FILE_NAME).map_err(|err| {
            anyhow::anyhow!("не удалось убрать прежний /media/{BIG_FILE_NAME}: {err}")
        })?;
        fs.flush_everywhere(&mut dev)
            .map_err(|err| anyhow::anyhow!("не удалось сбросить корневой раздел: {err}"))?;
        fs.mark_clean(&mut dev)
            .map_err(|err| anyhow::anyhow!("не удалось пометить том чистым: {err}"))?;
    }

    // Том помечается используемым на время правки и чистым в конце — ровно так
    // же, как это делает установщик. Без этого система при следующей загрузке
    // объявила бы корень грязным и проверила бы его целиком.
    fs.mark_dirty(&mut dev)
        .map_err(|err| anyhow::anyhow!("не удалось пометить том используемым: {err}"))?;

    // Освободить место, занятое контейнерами обновления.
    //
    // Их кладёт в `/media` сам стенд ([`place_updates`]) перед сценариями,
    // которым они нужны, и кладёт заново каждый раз. А `httpd-load` идёт в
    // цепочке позже, и на корне в 511 МиБ его двухсотмегабайтный файл просто
    // не помещается рядом с тремя контейнерами по 111,6 МБ: 21.09.2026
    // сценарий упал на «the filesystem has no free blocks left» — не на
    // дефекте системы, а на арифметике.
    //
    // Снести их безопасно именно потому, что положил их стенд: сценарию,
    // которому они понадобятся, `place_updates` положит их снова.
    if let Some((dir, _)) = media {
        for name in [
            system_file_name(UPDATE_VERSION),
            String::from("freeos-broken.fpk"),
            String::from("freeos-forged.fpk"),
            String::from(bad_file_name(Bad::Corrupt)),
            String::from(bad_file_name(Bad::Unsigned)),
        ] {
            match fs.unlink(&mut dev, dir, &name) {
                Ok(()) => say!("стенд: /media/{name} убран, чтобы освободить место под {BIG_FILE_NAME}"),
                // Их могло и не быть: сценарии обновления в этой цепочке могли
                // не запускаться.
                Err(ext2::Error::NotFound) => {}
                Err(err) => {
                    return Err(anyhow::anyhow!("не удалось убрать /media/{name}: {err}"));
                }
            }
        }
    }

    let data = big_file_bytes();
    let target = format!("media/{BIG_FILE_NAME}");
    match fs.write_file_path(&mut dev, &target, &data, 0o644, 0, 0) {
        // Ожидаемая свёртка печатается здесь же, рядом с размером: когда
        // сценарий упадёт на числе, первое, что понадобится человеку, — знать,
        // какого файла это число и тем ли шагом оно посчитано.
        Ok(_) => say!(
            "стенд: в образ положен /{target} ({} байт); свёртка по каждому {}-му \
             байту обязана выйти {}",
            data.len(),
            BIG_FILE_STRIDE,
            BIG_FILE_CHECKSUM
        ),
        // Сюда попасть можно только если файл завёлся между проверкой выше и
        // этой строкой, то есть никогда; ветка оставлена, чтобы отказ «уже
        // есть» не выглядел поломкой образа.
        Err(ext2::Error::Exists) => say!("стенд: /{target} в образе уже лежит"),
        Err(err) => return Err(anyhow::anyhow!("не удалось записать /{target}: {err}")),
    }

    fs.flush_everywhere(&mut dev)
        .map_err(|err| anyhow::anyhow!("не удалось сбросить корневой раздел: {err}"))?;
    fs.mark_clean(&mut dev)
        .map_err(|err| anyhow::anyhow!("не удалось пометить том чистым: {err}"))?;
    dev.flush()
        .map_err(|err| anyhow::anyhow!("не удалось сбросить образ: {err}"))?;
    Ok(())
}

/// Положить файл в `/media` корня слота A установленного образа (как с флешки).
/// Прежний файл с тем же именем заменяется. Для сценария `sdk-cs`.
pub fn place_media_file(disk_path: &Path, name: &str, data: &[u8]) -> Result<()> {
    use disk::BlockDevice as _;

    let mut dev = crate::diskfile::DiskFile::open(disk_path, 512)?;
    let table = disk::gpt::read(&mut dev)
        .map_err(|err| anyhow::anyhow!("на образе {} нет GPT: {err}", disk_path.display()))?;
    let root = table
        .find(disk::gpt::FREEOS_ROOT_TYPE)
        .ok_or_else(|| anyhow::anyhow!("на образе нет корневого раздела слота A"))?;
    let mut fs = ext2::Editor::open(&mut dev, root.first_lba)
        .map_err(|err| anyhow::anyhow!("корневой раздел не открывается: {err}"))?;
    fs.mark_dirty(&mut dev).map_err(|err| anyhow::anyhow!("не удалось пометить том используемым: {err}"))?;
    let target = format!("media/{name}");
    if let Some((dir, _)) = fs.lookup(&mut dev, ext2::ROOT_INODE, "media").map_err(|err| anyhow::anyhow!("{err}"))? {
        match fs.unlink(&mut dev, dir, name) {
            Ok(()) | Err(ext2::Error::NotFound) => {}
            Err(err) => return Err(anyhow::anyhow!("не удалось убрать /{target}: {err}")),
        }
    }
    fs.write_file_path(&mut dev, &target, data, 0o644, 0, 0).map_err(|err| anyhow::anyhow!("не удалось записать /{target}: {err}"))?;
    say!("стенд: в образ положен /{target} ({} байт)", data.len());
    fs.flush_everywhere(&mut dev).map_err(|err| anyhow::anyhow!("не удалось сбросить корневой раздел: {err}"))?;
    fs.mark_clean(&mut dev).map_err(|err| anyhow::anyhow!("не удалось пометить том чистым: {err}"))?;
    dev.flush().map_err(|err| anyhow::anyhow!("не удалось сбросить образ: {err}"))?;
    // `/media` of the state partition (18.12): the installer puts the
    // packages there since 14.12 and the kernel lays it over the slot's
    // `/media` - a file placed only in the slot was not what the guest saw
    // (cloud run 50274178664: `ldhost-wifi-hwsim` got the installer's wired
    // `ldhost-net` instead of the harness's hwsim one).
    let mut state = crate::statefs::StateVolume::open(disk_path)?;
    if state.lookup_path("media")?.is_some() {
        state.remove_path(&target)?;
        state.write_file_path(&target, data, 0o644, 0, 0)?;
        say!("стенд: и на разделе состояния /{target}");
    }
    state.finish()?;
    Ok(())
}

/// Remove `/media/<name>` from an installed disk (18.12, `driver-net`): from
/// `media` of the state partition (the installer puts packages there since
/// 14.12, the kernel lays it over the slot's `/media`) and from `/media` of
/// both slot roots. Answer: how many copies were removed.
pub fn hide_media_file(disk_path: &Path, name: &str) -> Result<usize> {
    use disk::BlockDevice as _;

    let mut removed = 0;
    let mut state = crate::statefs::StateVolume::open(disk_path)?;
    if state.remove_path(&format!("media/{name}"))? {
        removed += 1;
    }
    state.finish()?;

    let mut dev = crate::diskfile::DiskFile::open(disk_path, 512)?;
    let table = disk::gpt::read(&mut dev)
        .map_err(|err| anyhow::anyhow!("на образе {} нет GPT: {err}", disk_path.display()))?;
    let roots: Vec<u64> = table
        .partitions
        .iter()
        .filter(|part| part.type_guid == disk::gpt::FREEOS_ROOT_TYPE || part.type_guid == disk::gpt::FREEOS_ROOT_B_TYPE)
        .map(|part| part.first_lba)
        .collect();
    for lba in roots {
        // A slot that was never written (B before the first update) has no
        // file system: nothing to remove there.
        let Ok(mut fs) = ext2::Editor::open(&mut dev, lba) else { continue };
        let Some((dir, _)) = fs.lookup(&mut dev, ext2::ROOT_INODE, "media").map_err(|err| anyhow::anyhow!("{err}"))? else { continue };
        if fs.lookup(&mut dev, dir, name).map_err(|err| anyhow::anyhow!("{err}"))?.is_none() {
            continue;
        }
        fs.mark_dirty(&mut dev).map_err(|err| anyhow::anyhow!("не удалось пометить том используемым: {err}"))?;
        fs.unlink(&mut dev, dir, name).map_err(|err| anyhow::anyhow!("не удалось убрать /media/{name}: {err}"))?;
        fs.flush_everywhere(&mut dev).map_err(|err| anyhow::anyhow!("не удалось сбросить корневой раздел: {err}"))?;
        fs.mark_clean(&mut dev).map_err(|err| anyhow::anyhow!("не удалось пометить том чистым: {err}"))?;
        removed += 1;
    }
    dev.flush().map_err(|err| anyhow::anyhow!("не удалось сбросить образ: {err}"))?;
    Ok(removed)
}

/// Put `/media/<name>` back on the state partition if neither it nor the
/// root of slot A has the file (18.12: after `driver-net` took it away).
/// `true` - written.
pub fn restore_media_file(disk_path: &Path, name: &str, data: &[u8]) -> Result<bool> {
    let path = format!("media/{name}");
    if crate::statefs::read_file(disk_path, &path)?.is_some() || crate::statefs::read_root_file(disk_path, &path)?.is_some() {
        return Ok(false);
    }
    let mut state = crate::statefs::StateVolume::open(disk_path)?;
    state.create_dir_path("media", 0o755, 0, 0)?;
    let written = state.write_file_path(&path, data, 0o644, 0, 0)?.is_some();
    state.finish()?;
    Ok(written)
}

/// Версия, которую несёт обновление в стенде.
///
/// Отличается от версии системы намеренно и заметно: сценарий проверяет, что
/// после перезагрузки система называет **новую** версию, и совпадающие строки
/// не доказали бы ничего.
///
/// «Новее» здесь — не украшение, а условие работы: `osupdate::newer` сравнивает
/// версии почленно, и обновление, оказавшееся **старше** установленной системы,
/// отвергается запретом отката. Пока система была `0.1.<сборка>`, здесь стояло
/// `0.2`; с переходом на `0.3` эта константа обязана была уехать выше — иначе
/// сценарии `update` и `rollback` проверяли бы отказ вместо установки, причём
/// не сказав об этом ни слова. С переходом системы на `0.7` — снова выше, и с
/// переходом на `0.8` (18.10.2026) — ещё раз. С 03.12 установщик пишет в
/// `/os-release` номер сборки (`0.9.1160`), и `0.9` стало старше любой
/// установленной системы — отсюда `0.10`.
pub const UPDATE_VERSION: &str = "0.10";

/// Растянуть строку версии в 16 байт под UUID тома.
fn uuid_from(version: &str) -> [u8; 16] {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in version.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&hash.to_be_bytes());
    out[8..].copy_from_slice(&hash.rotate_left(29).to_be_bytes());
    out
}

/// Проверка ожидаемого ответа — на хосте и без эмулятора.
///
/// # Зачем она вообще
///
/// Правило проекта: число, которое печатает гость, обязано быть проверено
/// счётом, который на госте не выполнялся. Сценарий сравнивает напечатанное с
/// [`BIG_FILE_CHECKSUM`], но сама эта константа выписана человеком — и без
/// проверки ниже она была бы утверждением, а не фактом: ошибись генератор в
/// формуле байта, сценарий начал бы честно требовать неверное число, и
/// разбираться пришлось бы на прогоне под QEMU, минут через пятнадцать после
/// причины.
///
/// Здесь же обе половины сходятся за долю секунды и без образа: свёртка
/// считается по тому самому [`big_file_byte`], которым файл и наполняется, а
/// сверяется с числом, посчитанным отдельно и вне этого дерева.
#[cfg(test)]
mod big_file_check {
    use super::{
        BIG_FILE_BYTES, BIG_FILE_CHECKSUM, BIG_FILE_CHECKSUM_LINE, BIG_FILE_SIZE_LINE,
        BIG_FILE_STRIDE, big_file_byte,
    };

    /// Свёртка по генератору совпадает с выписанным числом.
    ///
    /// Обход идёт по смещениям, а не по построенному буферу, и это не экономия
    /// ради экономии: [`super::big_file_bytes`] — это `map` по тому же
    /// [`big_file_byte`], то есть расходиться им нечем, а двести мебибайт в
    /// куче ради двух миллионов отсчётов сделали бы `cargo test -p xtask`
    /// заметно тяжелее без единого нового утверждения.
    #[test]
    fn the_written_out_checksum_is_the_one_the_generator_produces() {
        // Те же начальное значение и множитель, что у FNV-1a в программе:
        // разойдись хоть один — сойтись числа не смогут в принципе.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut offset = 0usize;
        while offset < BIG_FILE_BYTES {
            hash ^= u64::from(big_file_byte(offset));
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            offset += BIG_FILE_STRIDE;
        }
        assert_eq!(
            hash, BIG_FILE_CHECKSUM,
            "свёртка по генератору разошлась с числом, которого ждёт сценарий: \
             либо поменялась формула байта в big_file_byte, либо размер файла, \
             либо шаг обхода. Сценарий 'filemap-big' с этого мгновения требует \
             от гостя неверное число"
        );
    }

    /// Строка, которую ждёт сценарий, кончается тем самым числом.
    ///
    /// Строка и константа — две записи одного факта, и разойтись им нельзя:
    /// сценарий читает строку, а тест выше проверил число.
    #[test]
    fn the_awaited_line_ends_with_that_checksum() {
        let tail = BIG_FILE_CHECKSUM.to_string();
        assert!(
            BIG_FILE_CHECKSUM_LINE.ends_with(&tail),
            "строка сценария {BIG_FILE_CHECKSUM_LINE:?} не кончается на {tail}"
        );
    }
    /// И строка длины — тем же приёмом, что и строка свёртки.
    ///
    /// Ловит она ровно одно, зато то самое: файл поменяли, а строку, которую
    /// ждёт стенд, забыли. Сценарий после такой забывчивости падал бы на
    /// ожидании, ничего не сказав о причине.
    #[test]
    fn the_awaited_line_names_the_real_length() {
        let expected = alloc_line(BIG_FILE_BYTES);
        assert_eq!(BIG_FILE_SIZE_LINE, expected);
    }

    fn alloc_line(bytes: usize) -> String {
        format!("filemap: /media/big.dat is {bytes} bytes")
    }

}

/// Remove `/media/<name>` from the root partition of an installed disk, if it
/// is there (13.12: the package `ldhost-1.0.fpk` of 11.12 - `drvd` would take
/// it for 8086:100e before `ldhost-net`).
pub fn remove_media_file(disk_path: &std::path::Path, name: &str) -> Result<bool> {
    use disk::BlockDevice as _;

    let mut dev = crate::diskfile::DiskFile::open(disk_path, 512)?;
    let table = disk::gpt::read(&mut dev).map_err(|err| anyhow::anyhow!("{}: GPT: {err}", disk_path.display()))?;
    let Some(root) = table.find(disk::gpt::FREEOS_ROOT_TYPE) else { return Ok(false) };
    let mut fs = ext2::Editor::open(&mut dev, root.first_lba).map_err(|err| anyhow::anyhow!("{err}"))?;
    let Some((dir, _)) = fs.lookup(&mut dev, ext2::ROOT_INODE, "media").map_err(|err| anyhow::anyhow!("{err}"))? else {
        return Ok(false);
    };
    fs.mark_dirty(&mut dev).map_err(|err| anyhow::anyhow!("{err}"))?;
    let removed = match fs.unlink(&mut dev, dir, name) {
        Ok(()) => true,
        Err(ext2::Error::NotFound) => false,
        Err(err) => return Err(anyhow::anyhow!("/media/{name}: {err}")),
    };
    fs.flush_everywhere(&mut dev).map_err(|err| anyhow::anyhow!("{err}"))?;
    fs.mark_clean(&mut dev).map_err(|err| anyhow::anyhow!("{err}"))?;
    dev.flush().map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok(removed)
}