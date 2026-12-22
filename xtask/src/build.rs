//! Вызовы cargo для крейтов, которые нельзя собрать под host-триплет.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::arch::{Arch, Component};
use crate::initrd;
use crate::paths;
use crate::util;

/// Что именно собирать.
///
/// Отдельная структура, а не четыре аргумента подряд: `build` и `run` задают
/// один и тот же набор, и при вызове было бы уже не разобрать, какой из голых
/// булевых флагов что означает.
pub struct BuildOptions {
    pub arch: Arch,
    pub release: bool,
    /// Собирать ядро (`--no-kernel` выключает).
    pub kernel: bool,
    /// Собирать образ RAM-диска (`--no-initrd` выключает).
    pub initrd: bool,
    /// Собирать установщик. Обычному запуску он не нужен, а сборка его стоит
    /// времени, поэтому по умолчанию выключен.
    pub installer: bool,
}

fn cargo() -> Command {
    // Cargo сообщает дочернему процессу путь к себе; так мы гарантированно
    // используем тот же toolchain, из которого запущен xtask.
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(cargo);
    // Работаем из корня workspace, чтобы подхватились .cargo/config.toml
    // и rust-toolchain.toml независимо от того, откуда вызван xtask.
    cmd.current_dir(paths::workspace_root());
    cmd
}

/// Результат сборки: какие компоненты собраны и где лежат их артефакты.
///
/// Хранится списком, а не полями, чтобы раскладка ESP умела пройти по нему
/// циклом и не знала заранее, из скольких файлов состоит система.
pub struct Built {
    pub arch: Arch,
    pub release: bool,
    items: Vec<(Component, PathBuf)>,
    /// Образ RAM-диска. Не компонент: собирается не cargo и не зависит от
    /// архитектуры, поэтому в общий список не помещается.
    initrd: Option<PathBuf>,
    /// Пользовательские программы: имя и путь к собранному файлу.
    ///
    /// Нужны дважды и по-разному. В образ RAM-диска они попадают файлами
    /// `/bin/<имя>` — так их запускает система, загруженная с носителя. На
    /// установочный носитель они кладутся отдельными файлами, потому что
    /// установщик переносит их на **корневой раздел**, а читать их из образа
    /// RAM-диска он не умеет: это потребовало бы от него FAT-читалки, которой у
    /// него нет и заводить которую ради этого незачем.
    programs: Vec<(&'static str, PathBuf)>,
}

impl Built {
    pub fn iter(&self) -> impl Iterator<Item = (Component, &Path)> {
        self.items
            .iter()
            .map(|(component, path)| (*component, path.as_path()))
    }

    /// Имя профиля так, как его называет cargo.
    pub fn profile(&self) -> &'static str {
        paths::profile_dir_name(self.release)
    }

    /// Путь к артефакту компонента, если он собирался в этот заход.
    pub fn get(&self, component: Component) -> Option<&Path> {
        self.iter()
            .find(|(item, _)| *item == component)
            .map(|(_, path)| path)
    }

    /// Путь к образу RAM-диска, если он собирался в этот заход.
    pub fn initrd(&self) -> Option<&Path> {
        self.initrd.as_deref()
    }

    /// Пользовательские программы, собранные в этот заход.
    pub fn programs(&self) -> impl Iterator<Item = (&'static str, &Path)> {
        self.programs
            .iter()
            .map(|(name, path)| (*name, path.as_path()))
    }
}

/// Собирает всё, что нужно для запуска: загрузчик, ядро и образ RAM-диска.
pub fn build_all(opts: &BuildOptions) -> Result<Built> {
    let mut items = Vec::with_capacity(Component::ALL.len());

    for component in Component::ALL {
        if component == Component::Kernel && !opts.kernel {
            say!("ядро пропущено (--no-kernel)");
            continue;
        }
        if component == Component::Installer && !opts.installer {
            continue;
        }
        items.push((
            component,
            build_component(component, opts.arch, opts.release)?,
        ));
    }

    // H.264 и Opus записи экрана (23.11) — до программ: `/bin/screenrec`
    // компонует библиотеку, если она есть в sysroot (`user-progs/build.rs`).
    // Нет набора или сети — строка, а запись пишет только AVI.
    if opts.kernel || opts.initrd {
        match crate::screenmedia::ensure(opts.arch) {
            Ok(library) => say!("screenrec-media: {}", library.display()),
            Err(err) => say!("screenrec-media пропущена (запись экрана — только AVI): {err:#}"),
        }
        // 7-Zip (24.11): `7zz` из исходников в sysroot, откуда его берут
        // программы на C (`cbuild::FOREIGN_PROGRAMS`) — `/bin/7zz`.
        match crate::sevenzip::ensure(opts.arch) {
            Ok(program) => say!("7-Zip: {}", program.display()),
            Err(err) => say!("7-Zip пропущен (архиватор без 7zz): {err:#}"),
        }
    }

    // Программы собираются вместе с ядром: программа и ядро связаны номерами
    // системных вызовов, и собранная порознь пара разъезжается молча.
    let programs: Vec<(&'static str, PathBuf)> = if opts.kernel || opts.initrd {
        USER_PROGRAMS
            .iter()
            .copied()
            .zip(build_user_programs(opts.arch, opts.release)?)
            .collect()
    } else {
        Vec::new()
    };

    // Программы на C собираются тем же условием и по той же причине, но
    // отдельным вызовом: у них свой компилятор, своя libc и своё место сборки.
    // Отсутствие набора — не повод останавливать сборку образа целиком: на
    // машине без LLVM система обязана собираться и работать, только без этих
    // программ. Поэтому отказ здесь становится строкой, а не ошибкой.
    let mut programs = programs;
    if opts.kernel || opts.initrd {
        match crate::cbuild::build_c_programs(opts.arch) {
            Ok(built) => programs.extend(built),
            Err(err) => say!("программы на C пропущены: {err}"),
        }
        // Программы на `std` Rust (цель `<арх>-unknown-freeos`, N2 браузера
        // на Servo, 07.11.2026) — тем же правилом, что программы на C: нет
        // `rust-src` или набора — строка в журнале, а не остановка сборки.
        match crate::ruststd::build_programs(opts.arch) {
            Ok(built) => programs.extend(built),
            Err(err) => say!("программы на std Rust пропущены: {err:#}"),
        }
        // Родные утилиты оболочки (21.12): `/bin/coreutils` (uutils,
        // posixutils-rs), имена - заглушки в `/usr/lib/coreutils/bin`.
        match crate::nativeutils::build(opts.arch) {
            Ok(path) => programs.push((crate::nativeutils::PROGRAM, path)),
            Err(err) => say!("родные утилиты оболочки пропущены: {err:#}"),
        }
        // Программы на RustXaml (22.12, `ports/rustxaml/<имя>`): программы на
        // std Rust с RustXaml из снимка RustForms - «Программы и компоненты»
        // (`/bin/appwiz`) и другие из `rustxaml::PROGRAMS`.
        // С 22.12 все они - один файл `/bin/rxapps`, имена - заглушки
        // `#!/bin/rxapps` (фреймворк в образе один раз).
        match crate::rustxaml::build(opts.arch).and_then(|path| Ok((path, crate::rustxaml::stub_files()?))) {
            Ok((path, stubs)) => {
                programs.retain(|(name, _)| *name != crate::rustxaml::PROGRAM && !crate::rustxaml::APPS.contains(name));
                programs.push((crate::rustxaml::PROGRAM, path));
                programs.extend(stubs);
            }
            Err(err) => say!("программы на RustXaml (/bin/rxapps) пропущены: {err:#}"),
        }
        // vDSO программ Linux (01.11.2026) — в `/bin`, как программы.
        match crate::cbuild::build_linux_vdso(opts.arch) {
            Ok(Some(vdso)) => programs.push((crate::cbuild::LINUX_VDSO, vdso)),
            Ok(None) => {}
            Err(err) => say!("vDSO программ Linux пропущен: {err}"),
        }
    }
    let programs = programs;

    let initrd = if opts.initrd {
        // В образ они попадают как `/bin/<имя>` — оттуда их запускает система,
        // загруженная с носителя.
        let mut extra: Vec<(String, PathBuf)> = programs
            .iter()
            .map(|(name, path)| (format!("bin/{name}"), path.clone()))
            .collect();
        // 21.12: the own CLR also as `/bin/dotnet-lite` (the same file; by
        // its name it never hands over to the real .NET of the `dotnet`
        // component, see `user-progs/src/bin/dotnet.rs`).
        if let Some((_, path)) = programs.iter().find(|(name, _)| *name == "dotnet") {
            extra.push((String::from("bin/dotnet-lite"), path.clone()));
        }
        // Шрифты (фаза 61) — всегда, если подготовлены.
        extra.extend(crate::cbuild::foreign_files().into_iter().map(|file| (file.image, file.host)));
        // Имена родных утилит (21.12) - заглушки `#!/bin/coreutils`.
        if programs.iter().any(|(name, _)| *name == crate::nativeutils::PROGRAM) {
            extra.extend(crate::nativeutils::stub_files()?);
        }
        // Проверочные программы Linux (фаза 71a) — в `/compat/linux/bin`.
        if !programs.is_empty() {
            match crate::cbuild::build_linux_programs(opts.arch) {
                Ok(built) => extra.extend(built),
                Err(err) => say!("программы Linux пропущены: {err}"),
            }
        }
        // Образцовые пакеты — в `/media`, туда же, куда их кладёт установщик.
        // Живая система обязана уметь ставить пакеты так же, как установленная:
        // иначе проверить `pkg` было бы можно только после установки.
        // Кроме игр (фаза 68d): пакет Doom весит 30 МБ, и RAM-диску живой
        // системы он не по карману — он едет только на установочный носитель.
        if !programs.is_empty() {
            for package in crate::package::build_samples(opts.arch, opts.release)? {
                // Приложения Craft (десятки мегабайт) — тоже только носитель
                // установки; на живую флешку они едут файлами ESP (image.rs).
                // Intel Wi-Fi firmware (03.12, 29 MB) — the RAM disk has no
                // room; the live kernel reads it from the stick
                // (`\FREEOS\PKG\IWLWIFI.FPK`).
                if crate::package::GAMES.contains(&package.file_name.as_str())
                    || crate::craft::is_package_file(&package.file_name)
                    || package.file_name == crate::iwlfw::file_name()
                    // The Linux driver host and its firmware (13.12): packages
                    // of the medium only (`\FREEOS\PKG\LDHOSTNT.FPK`, `LDHNETFW.FPK`).
                    || package.file_name == crate::package::LDHOST_NET_FILE
                    || package.file_name == crate::package::LDHOST_WIFI_FILE
                    || package.file_name == crate::package::LDHOST_STORAGE_FILE
                    || package.file_name == crate::ldwififw::file_name()
                    || package.file_name == crate::ldnetfw::file_name()
                {
                    continue;
                }
                extra.push((format!("media/{}", package.file_name), package.path));
            }
        }
        // Доверенные ключи обновления кладутся и сюда: у живой системы корень —
        // это образ initrd, и читать `/os-keys` ей больше неоткуда. Обновиться
        // она всё равно не может (слотов у носителя нет), но отказ обязан
        // звучать «здесь нет слотов», а не «здесь нет ключей».
        let mut generated = vec![(
            String::from("os-keys"),
            crate::keys::trusted_text()?.into_bytes(),
        )];

        // Отладочная возможность: `FREEOS_AUTHORIZE=<файл>` кладёт открытый ключ
        // SSH в живой образ, и к машине, загруженной с такой флешки, можно
        // подключиться по сети.
        //
        // Переменной окружения, а не ключом командной строки, и это не лень.
        // Ключ в образе — это дыра: всякий, кто такой образ получит, впустит к
        // себе владельца ключа. Ключ в списке возможностей `--help` рано или
        // поздно попадёт в сборочный сценарий выпуска, а переменная окружения
        // требует, чтобы её задали намеренно и в этот самый раз. Обычный образ
        // без неё не меняется ни на байт.
        //
        // Одного ключа мало, и это выяснилось на живой машине: `sshd` пускает
        // только того, кто есть в `/etc/passwd`, а запись с `uid 0` отвергает
        // нарочно — root по сети не входит никогда. У системы, загруженной с
        // носителя, своего `/etc/passwd` нет, поэтому здесь кладётся и он.
        // Ключ в `root/.ssh` не кладётся вовсе: там он не сработает никогда.
        //
        // Следствие, о котором надо знать: ядро читает этот файл безусловно, и
        // сеанс живой системы перестаёт быть root — он идёт от имени `roman`
        // (uid 1000). Отнимает это ровно две возможности: обновление системы и
        // снятие чужой программы. Первая носителю недоступна и так (слотов у
        // флешки нет), вторая для отладки не нужна.
        if let Some(path) = std::env::var_os("FREEOS_AUTHORIZE") {
            let path = PathBuf::from(path);
            let key = std::fs::read(&path)
                .with_context(|| format!("не удалось прочитать ключ {}", path.display()))?;
            say!(
                "ВНИМАНИЕ: в образ кладётся открытый ключ SSH из {} — такой образ никому не отдавать",
                path.display()
            );
            say!("          входить в такую систему: ssh roman@<адрес>, не root@");
            // Формат — тот же, что пишет установщик (см. `installer::account`).
            // Поля пароля заполнены заведомо негодно, и это не небрежность:
            // входа по паролю в системе нет вовсе, а нули на месте отпечатка
            // видно глазом — «сюда паролем не входят».
            generated.push((
                String::from("etc/passwd"),
                b"# FreeOS accounts, put here by FREEOS_AUTHORIZE: a debug image, never a release\n\
                  # name:uid:gid:mode:home:algorithm:salt:digest\n\
                  roman:1000:1000:0750:/home/roman:fnv1a64-4096:0000000000000000:0000000000000000\n"
                    .to_vec(),
            ));
            generated.push((String::from("home/roman/.ssh/authorized_keys"), key));
        }

        Some(initrd::build_with(opts.arch, opts.release, &extra, &generated)?)
    } else {
        say!("initrd пропущен (--no-initrd)");
        None
    };

    Ok(Built {
        arch: opts.arch,
        release: opts.release,
        items,
        initrd,
        programs,
    })
}

/// Собирает один компонент и возвращает путь к готовому артефакту.
pub fn build_component(component: Component, arch: Arch, release: bool) -> Result<PathBuf> {
    let package = component.package();
    let triple = component.triple(arch);

    let mut cmd = cargo();
    cmd.arg("build")
        .arg("--package")
        .arg(package)
        // --target обязателен здесь, а не в .cargo/config.toml: там [build] target
        // подействовал бы на весь workspace и сломал бы сборку самого xtask.
        .arg("--target")
        .arg(triple);
    apply_build_std(&mut cmd, component);
    if release {
        cmd.arg("--release");
    }

    run_cargo(&mut cmd, "build", component, triple)?;

    let dir = paths::artifact_dir(triple, release);
    let artifact = locate_artifact(&dir, component)?;
    if component == Component::Kernel {
        check_relocatable(&artifact)?;
    }
    Ok(artifact)
}

/// The loader for 64-bit processors with a 32-bit UEFI (19.12): `boot-uefi`
/// built for `i686-unknown-uefi`, `EFI/BOOT/BOOTIA32.EFI` of the release ISO.
/// It switches to long mode itself (`boot-uefi/src/long_mode.rs`) and loads
/// the same x86-64 kernel.
pub const IA32_TRIPLE: &str = "i686-unknown-uefi";

pub fn build_boot_ia32(release: bool) -> Result<PathBuf> {
    let mut cmd = cargo();
    cmd.arg("build").arg("--package").arg(Component::BootUefi.package()).arg("--target").arg(IA32_TRIPLE);
    if release {
        cmd.arg("--release");
    }
    run_cargo(&mut cmd, "build", Component::BootUefi, IA32_TRIPLE)?;
    locate_artifact(&paths::artifact_dir(IA32_TRIPLE, release), Component::BootUefi)
}

/// Убедиться, что ядро собрано позиционно-независимым.
///
/// # Зачем проверять то, что задано в `.cargo/config.toml`
///
/// Затем, что рядом живёт **вторая** сборка того же крейта — для телефона, под
/// фиксированный адрес (`cargo xtask phone --full-kernel`). У неё тот же
/// триплет и то же имя файла, и стоит собрать её мимо её собственного дерева —
/// например, руками, задав `RUSTFLAGS`, — как она встанет ровно туда, откуда
/// загрузчик берёт ядро для ESP.
///
/// Дальше происходит вот что: загрузчик читает `ET_EXEC`, слинкованный под
/// `0x40080000`, и либо отказывается его грузить, либо прыгает в заголовок
/// arm64. Снаружи это выглядит как «ядро перестало грузиться», и искать причину
/// будут в ядре. Поймано дважды за один день — второй раз мной же, после того
/// как первый был вылечен отдельным деревом сборки.
///
/// Проверка стоит чтения восемнадцати байт и превращает молчаливую подмену в
/// строку с объяснением.
fn check_relocatable(elf: &Path) -> Result<()> {
    let head = std::fs::read(elf).with_context(|| format!("не читается {}", elf.display()))?;
    if head.len() < 18 || &head[..4] != b"\x7fELF" {
        bail!("{} — не ELF", elf.display());
    }
    const ET_DYN: u16 = 3;
    let kind = u16::from_le_bytes([head[16], head[17]]);
    if kind != ET_DYN {
        bail!(
            "{} собран как ET_{}, а не как позиционно-независимый образ.\n\n\
             Похоже, поверх него легла сборка для телефона: у неё тот же триплет и \
             то же имя файла.\n\
             Лечится пересборкой ядра; телефонную собирайте только через \
             `cargo xtask phone --full-kernel` — она уходит в target/phone и \
             ничего не подменяет.",
            elf.display(),
            if kind == 2 { "EXEC".to_string() } else { kind.to_string() }
        );
    }
    Ok(())
}

/// Триплет пользовательских программ.
///
/// Отличается от ядерного на AArch64, и отличается намеренно. Ядро собрано под
/// `softfloat`: обработчик прерывания там не имеет права трогать векторные
/// регистры, потому что сохранять их посреди прерывания дорого и незачем.
/// Программа — наоборот: с Phase 29a её векторное состояние принадлежит задаче
/// и переживает переключение, поэтому запрещать компилятору NEON стало нечем.
///
/// На x86-64 таргет тот же, что у ядра, но векторы включаются флагом (см.
/// [`build_user_programs`]): отдельного «none-hardfloat» варианта у этой
/// архитектуры не существует.
fn user_triple(arch: Arch) -> &'static str {
    match arch {
        Arch::X86_64 => "x86_64-unknown-none",
        Arch::Aarch64 => "aarch64-unknown-none",
    }
}

/// Имена пользовательских программ. Они же — имена файлов в `/bin`.
pub const USER_PROGRAMS: [&str; 73] = [
    "hello", "crash", "peek", "perms", "count", "spin", "forever", "nap", "save", "wc", "ls",
    "ask", "vec", "mc", "pkg", "init", "svclog", "svcbad", "dhcp", "echod", "echoc", "sockfd", "sshd",
    "cat", "sysupdate", "fetch", "memtest", "filemap", "posix", "winshow", "sysmon", "files",
    "devmgr", "dotnet", "sftp-server", "big", "smash", "httpd", "threads", "drvd",
    "notepad", "calc", "stuck", "bigfile", "phone", "png2fimg",
    // Обрыв питания посреди фиксации btrfs, сценарий `btrfs-powercut` (18.12).
    "pwrcut",
    // Картинка в обои стола: JPEG/PNG/BMP/QOI -> QOI (22.11).
    "wallconv",
    // Системные инструменты (фаза П1/П2, 20.11).
    "run", "charmap", "sysinfo", "eventlog", "services", "cleanmgr",
    // Окно «Открыть» / «Сохранить как» / «Выбор папки» для всех программ (20.11).
    "filedlg",
    // «Администрирование» и его инструменты (фаза П3, 20.11).
    "admin", "compmgmt", "resmon", "startup", "autorun", "cfgedit",
    // Сетевые инструменты, удалённый доступ, сетевой фильтр, Proton (23.12).
    "admtools",
    // «Запись экрана» (22.11): окно, запись по Win+Alt+R, проверка файла.
    "screenrec",
    // «Параметры значков рабочего стола» (24.11).
    "deskicon",
    // «Сетевые подключения» — ncpa.cpl (25.11).
    "ncpa",
    // «Сетевые учётные данные»: \\host\share с вводом имени и пароля (24.11).
    "netlogon",
    // «Архиватор 7-Zip» над `/bin/7zz` (24.11).
    "archiver",
    // «Фотографии»: просмотр фото (24.11).
    "photos",
    // Microphone check for native programs, SOUND_MIC_* (28.11).
    "miccheck",
    // Remote desktop service: RDP for mstsc/FreeRDP (29.11).
    "rdpd",
    // Animation for the remote desktop measurements (12.12, `rdp-perf`).
    "anim",
    // «Подключение к удалённому рабочему столу» — RDP client (03.12).
    "mstsc",
    // Error reports and the hardware profile to the bug tracker (29.11).
    "bugreport",
    // «Программы и компоненты» (`appwiz`) с 22.12 - программа на RustXaml,
    // `xtask/src/rustxaml.rs`, `ports/rustxaml/appwiz`.
    // Диспетчер задач (`taskmgr`) с 22.12 - тоже на RustXaml,
    // `ports/rustxaml/taskmgr` (по образцу Argus).
];

/// Программы, которые в `/bin` **не** едут.
///
/// Они попадают в систему единственным способом — внутри пакета, — и в этом всё
/// их назначение: «пакет положил программу, и она работает» невозможно доказать
/// программой, которая и так лежит на диске. Собираются они вместе со всеми
/// (`cargo build --bins` строит их в любом случае), а вот в initrd и на
/// установочный носитель не попадают.
// `ldhost` (11.12), the Linux driver host, is not here: it is GPL-2.0-only and is
// built apart, see [`build_ldhost`].
// `uninstdemo` (21.12): the program of the sample package `demo` of the
// scenario `appwiz-traces` (`appwizdemo.rs`).
pub const PACKAGED_PROGRAMS: [&str; 5] = ["greet", "edudrv", "ath12kfw", "ddk", "uninstdemo"];

/// Собрать программы, исполняющиеся вне ядра.
///
/// Отдельная функция, а не ещё один [`Component`]: компонент — это один
/// артефакт, попадающий на ESP по своему пути, а здесь несколько бинарников,
/// которые уезжают в файловую систему как обычные файлы.
///
/// Компоновочный сценарий подаётся через `RUSTFLAGS` этого запуска, а не через
/// `.cargo/config.toml`: там он подействовал бы на весь workspace, включая
/// ядро, у которого раскладка своя.
pub fn build_user_programs(arch: Arch, release: bool) -> Result<Vec<PathBuf>> {
    let triple = user_triple(arch);
    let script = paths::workspace_root().join("crates/user-progs/user.ld");
    if !script.is_file() {
        bail!("нет компоновочного сценария программ: {}", script.display());
    }

    // The key of the bug report files is embedded into /bin/bugreport.
    crate::keys::report_key()?;
    let mut cmd = cargo();
    cmd.arg("build")
        .arg("--package")
        .arg("user-progs")
        .arg("--bins")
        .arg("--target")
        .arg(triple);
    if release {
        cmd.arg("--release");
    }
    // Стандартные крейты пересобираются теми же флагами, что и программа.
    // Иначе не сходится модель кода: rustup поставляет `core`, собранный под
    // малую модель (адреса влезают в 32 бита со знаком), а программа живёт по
    // адресу 512 ГиБ. Ошибка выглядит как «relocation R_X86_64_32S out of
    // range» в чужом объектнике и никак не связана с нашим кодом.
    //
    // `alloc` в списке с фазы 47b — у программы появилась куча. Без него cargo
    // берёт **предсобранный** `alloc` из тулчейна, а тот зависит от
    // предсобранного `core`; в сборке оказываются два разных `core`, и
    // компоновщик отвергает её с «duplicate lang item in crate core: sized» —
    // сообщением, по которому причину не угадать никогда.
    cmd.arg("-Zbuild-std=core,alloc,compiler_builtins")
        .arg("-Zbuild-std-features=compiler-builtins-mem");

    // `-C link-arg=-T<файл>` доходит до компоновщика как есть. Максимальный
    // размер страницы задаётся явно: без него lld выравнивает сегменты по 2 МиБ
    // и раздувает крошечную программу до мегабайтов нулей в файле.
    // Отладочная информация из образа выбрасывается, и это не про размер.
    // Ядро читает файл программы целиком в кучу, прежде чем разобрать его
    // заголовки; с отладочными секциями крошечная программа весит два с
    // половиной мегабайта, и сегмент, уехавший за предел чтения, выглядел бы
    // как испорченный файл.
    // Канарейки стека — в каждой функции со стековым массивом или локальной
    // переменной, чей адрес утёк (`strong`, тот же выбор, что у дистрибутивов
    // Linux для `gcc`). Флаг действует и на пересобираемые `core`/`alloc`: они
    // разбирают те же чужие байты, что и программа. Эталон компилятор читает
    // по символу `__stack_chk_guard`, который `user.ld` ставит на страницу
    // процесса (`user_abi::PROCESS_PAGE`); падение зовёт `__stack_chk_fail`
    // из `user_progs`. Флаг нестабильный, но и сборка вся на nightly.
    //
    // Программа — позиционно-независимая (ASLR, часть 2): `pie` для кода,
    // `--defsym=__freeos_pie=1` переключает `user.ld` на компоновку от нуля,
    // вход — `__freeos_entry` из `user_progs`, который применяет перемещения
    // и только потом зовёт `_start` программы. `-u` держит этот символ в сборке:
    // без ссылки на него компоновщик вправе не взять его из библиотеки.
    cmd.env("RUSTFLAGS", program_rustflags(arch, &script, "__freeos_entry"));

    run_cargo(&mut cmd, "build", Component::Kernel, triple)?;

    let dir = paths::artifact_dir(triple, release);
    let mut built = Vec::new();
    for name in USER_PROGRAMS.iter().chain(PACKAGED_PROGRAMS.iter()) {
        let path = dir.join(name);
        if !path.is_file() {
            bail!(
                "программа {name} не собралась: нет {}\n\
                 Ожидались бинарники: {}",
                path.display(),
                USER_PROGRAMS.join(", ")
            );
        }
        if USER_PROGRAMS.contains(name) {
            built.push(path);
        }
    }
    // The Linux driver host is built with the programs, as before 11.12, but
    // apart from them (GPL-2.0-only): see `build_ldhost`.
    build_ldhost(arch, release)?;
    Ok(built)
}

/// Manifest of the Linux driver host: a workspace of its own.
fn ldhost_manifest() -> PathBuf {
    paths::workspace_root().join("tools/ldhost/Cargo.toml")
}

/// Where the host's workspace builds: apart from the main `target/`, so that
/// its `-Zbuild-std` (other RUSTFLAGS: its own linker script and entry) does
/// not rebuild `core` of the programs back and forth.
fn ldhost_target_dir() -> PathBuf {
    paths::target_dir().join("ldhost")
}

/// Build the Linux driver host `tools/ldhost` (11.12).
///
/// GPL-2.0-only: it will carry driver code of Linux, and GPL-2.0-only and
/// GPL-3.0 do not mix in one binary. So it links no crate of FossAi (no
/// `user_progs`, no `user-abi`): its entry, panic, system calls, heap and log
/// are its own runtime `tools/ldhost/rt` (`docs/LINUX_DRIVER_HOST.md`,
/// section 5). It is a workspace of its own, built by a cargo run of its own,
/// with its own linker script (`tools/ldhost/rt/ldhost.ld`) and entry
/// (`ldhost_rt_entry`); the flags are otherwise those of the programs.
pub fn build_ldhost(arch: Arch, release: bool) -> Result<PathBuf> {
    let triple = user_triple(arch);
    let script = paths::workspace_root().join("tools/ldhost/rt/ldhost.ld");
    if !script.is_file() {
        bail!("нет компоновочного сценария драйвер-хоста: {}", script.display());
    }
    let mut cmd = cargo();
    cmd.arg("build")
        .arg("--manifest-path")
        .arg(ldhost_manifest())
        .arg("--bin")
        .arg("ldhost")
        .arg("--target")
        .arg(triple)
        .arg("--target-dir")
        .arg(ldhost_target_dir())
        .arg("-Zbuild-std=core,alloc,compiler_builtins")
        .arg("-Zbuild-std-features=compiler-builtins-mem");
    if release {
        cmd.arg("--release");
    }
    cmd.env("RUSTFLAGS", program_rustflags(arch, &script, "ldhost_rt_entry"));
    // The C part (the layer `compat` and the drivers of Linux, 11.12):
    // `tools/ldhost/build.rs` links the archive it names.
    cmd.env("LDHOST_LINUX_LIB", crate::ldhost_c::build(arch, release)?);
    util::run(&mut cmd, &format!("cargo build (ldhost, {triple})"))?;
    ldhost_program(arch, release)
}

/// The wired host linked once more with `--reproduce` of lld (21.12, DDK):
/// the archive of every input of the link - the Rust objects of the host and
/// its runtime, `compiler_builtins`, the linker script, the C archive - and
/// the command line (`response.txt`). The DDK takes the Rust part from it and
/// links the host again on the machine with the objects of a new driver
/// (`crate::ddk`). Release only, its own target directory (other RUSTFLAGS:
/// the main host must not rebuild); the binary is removed first, so cargo
/// links (and lld writes the archive) every time.
pub fn build_ldhost_reproduce(arch: Arch, tar: &Path) -> Result<()> {
    let triple = user_triple(arch);
    let script = paths::workspace_root().join("tools/ldhost/rt/ldhost.ld");
    let target_dir = paths::target_dir().join("ldhost-ddk");
    let binary = target_dir.join(triple).join(paths::profile_dir_name(true)).join("ldhost");
    let _ = std::fs::remove_file(&binary);
    let _ = std::fs::remove_file(tar);
    // A missing binary is only copied again from `deps/`: forget the bin
    // unit (not `ldhost-rt`), so cargo compiles and links it anew.
    let profile = target_dir.join(triple).join(paths::profile_dir_name(true));
    // The new layout of cargo: `build/<package>/<hash>/{fingerprint,out}`.
    let _ = std::fs::remove_dir_all(profile.join("build").join("ldhost"));
    for dir in [profile.join(".fingerprint"), profile.join("deps")] {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("ldhost-") && !name.starts_with("ldhost-rt") && !name.starts_with("ldhost_rt") {
                let path = entry.path();
                let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            }
        }
    }
    if let Some(parent) = tar.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut cmd = cargo();
    cmd.arg("build")
        .arg("--manifest-path")
        .arg(ldhost_manifest())
        .arg("--bin")
        .arg("ldhost")
        .arg("--target")
        .arg(triple)
        .arg("--target-dir")
        .arg(&target_dir)
        .arg("-Zbuild-std=core,alloc,compiler_builtins")
        .arg("-Zbuild-std-features=compiler-builtins-mem")
        .arg("--release");
    let flags = format!(
        "{} -C link-arg=--reproduce={}",
        program_rustflags(arch, &script, "ldhost_rt_entry"),
        tar.display().to_string().replace('\\', "/")
    );
    cmd.env("RUSTFLAGS", flags);
    cmd.env("LDHOST_LINUX_LIB", crate::ldhost_c::with_wifi(None, || crate::ldhost_c::build(arch, true))?);
    util::run(&mut cmd, &format!("cargo build (ldhost для DDK, {triple})"))?;
    if !tar.is_file() {
        bail!("lld не записал {}", tar.display());
    }
    Ok(())
}

/// The built Linux driver host (`build_ldhost`).
pub fn ldhost_program(arch: Arch, release: bool) -> Result<PathBuf> {
    let path = ldhost_target_dir().join(user_triple(arch)).join(paths::profile_dir_name(release)).join("ldhost");
    if !path.is_file() {
        bail!("драйвер-хост ldhost не собран: нет {}", path.display());
    }
    Ok(path)
}

/// RUSTFLAGS of a program outside the kernel: the linker script `script`, the
/// entry symbol `entry` (kept in the link with `-u`), PIE, stack canaries,
/// vectors on x86-64. One place for `user-progs` and `ldhost` (11.12).
fn program_rustflags(arch: Arch, script: &Path, entry: &str) -> String {
    let mut flags = format!(
        "-C link-arg=-T{} -C link-arg=-z -C link-arg=max-page-size=0x1000 \
         -C relocation-model=pie -C link-arg=--defsym=__freeos_pie=1 \
         -C link-arg=-e -C link-arg={entry} -C link-arg=-u -C link-arg={entry} \
         -C strip=debuginfo -Z stack-protector=strong",
        script.display(),
    );
    if arch == Arch::X86_64 {
        // Модель кода — обычная, малая. Большая стояла здесь, пока программа
        // жила по абсолютному адресу 512 ГиБ: малая модель берёт адреса
        // 32-битными числами со знаком, а 512 ГиБ в них не помещаются. У
        // позиционно-независимой программы адреса относительны счётчика
        // команд, и образ меньше гигабайта; эталон канарейки, лежащий по
        // абсолютному адресу, берётся через GOT.
        // Векторные регистры программе разрешены — с Phase 29a ядро сохраняет
        // их при переключении задач. Таргет `x86_64-unknown-none` объявляет
        // `-sse,+soft-float`, то есть запрещает компилятору их использовать
        // вовсе; без этой строки проверка «две программы не видят чисел друг
        // друга» проверяла бы код, в котором векторов нет ни одного.
        flags.push_str(" -C target-feature=+sse,+sse2,-soft-float");
        // Тот же выбор backend'а, что у ядра (см. `.cargo/config.toml`), и по
        // другой причине. Векторы программе разрешены, но векторный backend
        // `curve25519-dalek` держит свои таблицы на стеке, а стека у программы
        // 64 КиБ: `sshd` на проверке подписи уходил за его нижнюю границу.
        // Заодно исчезает расхождение между архитектурами — на AArch64
        // векторного backend'а у этого крейта нет вовсе, и до сих пор две
        // машины считали одну и ту же подпись разным кодом.
        flags.push_str(" --cfg curve25519_dalek_backend=\"serial\"");
    }
    if arch == Arch::Aarch64 {
        // У `aarch64-unknown-none` статическая PIE не объявлена, и `rustc` сам
        // `-pie` компоновщику не передаёт: без этой строки программа выходит
        // обычной `ET_EXEC` без `_DYNAMIC`, и стартовый код не компонуется.
        flags.push_str(" -C link-arg=-pie");
    }
    flags
}

/// Путь к собранной программе, которая едет только внутри пакета.
///
/// Отдельная функция, а не ещё один элемент возвращаемого списка: список
/// [`USER_PROGRAMS`] совпадает с содержимым `/bin` один к одному, и подмешивать
/// в него то, чего в `/bin` нет, значило бы завести исключение в трёх местах
/// сразу — в initrd, в установщике и в сценариях стенда.
pub fn packaged_program(arch: Arch, release: bool, name: &str) -> Result<PathBuf> {
    let path = paths::artifact_dir(user_triple(arch), release).join(name);
    if !path.is_file() {
        bail!("программа {name} не собрана: нет {}", path.display());
    }
    Ok(path)
}

/// Досыпает `-Z build-std` при сборке ядра.
///
/// Ядро линкуется как PIE, а `core`/`alloc`, которые rustup поставляет уже
/// собранными, собраны со `static` relocation-model. На aarch64 это упирается в
/// отказ линкера: `relocation R_AARCH64_ABS64 cannot be used against local
/// symbol` — абсолютные релокации из чужого объектника невозможно уложить в
/// позиционно-независимый образ. Пересборка стандартных крейтов теми же
/// rustflags, что и само ядро, снимает расхождение.
///
/// Флаг живёт здесь, а не в `.cargo/config.toml`, по той же причине, что и
/// `--target`: секция `[unstable]` глобальна для workspace и применилась бы к
/// хостовой сборке самого xtask.
fn apply_build_std(cmd: &mut Command, component: Component) {
    if component != Component::Kernel {
        return;
    }
    cmd.arg("-Zbuild-std=core,alloc,compiler_builtins")
        // memcpy и соседи в freestanding-окружении взять неоткуда: их даёт
        // compiler_builtins, но только с этой фичей.
        .arg("-Zbuild-std-features=compiler-builtins-mem");
    // Инъекция отказов обновления (команда `fault`, сценарии update-panic,
    // update-power-cut, update-nodesktop) в выпускной сборке — только по явной
    // просьбе: `set FOSSAI_FAULT_INJECT=1` (09.12). Отладочная сборка включает
    // её сама (`debug_assertions`).
    if std::env::var_os("FOSSAI_FAULT_INJECT").is_some_and(|v| v != "0") {
        cmd.arg("--features").arg("fault-inject");
    }
}

/// Запускает cargo и, если он упал, дописывает к его ошибке разбор причины.
///
/// Подсказка идёт отдельным абзацем, а не через `with_context`: anyhow
/// склеивает цепочку контекстов через «: », и многострочный совет в такой
/// строке читается плохо.
fn run_cargo(cmd: &mut Command, verb: &str, component: Component, triple: &str) -> Result<()> {
    let package = component.package();
    match util::run(cmd, &format!("cargo {verb} ({package}, {triple})")) {
        Ok(()) => Ok(()),
        Err(err) => bail!("{err:#}\n\n{}", failure_hint(component, triple)),
    }
}

/// Разбор типовых причин, по которым cargo не собрал компонент.
fn failure_hint(component: Component, triple: &str) -> String {
    let package = component.package();
    let manifest = paths::crate_manifest(package);

    if !manifest.is_file() {
        let mut msg = format!("крейта {package} нет: не найден {}", manifest.display());
        if component == Component::Kernel {
            msg.push_str(
                "\nПока ядро не написано, загрузчик собирается и запускается отдельно:\n    \
                 cargo xtask run --no-kernel",
            );
        }
        return msg;
    }

    if !paths::is_workspace_member(package) {
        return format!(
            "крейт {package} существует, но не подключён к workspace — отсюда и \
             «did not match any packages».\n\
             Добавьте \"crates/{package}\" в members корневого Cargo.toml."
        );
    }

    format!(
        "не удалось собрать {package} ({}) под {triple}.\n\
         Если cargo жалуется на отсутствующий таргет, выполните:\n    \
         rustup target add {triple}",
        component.title(),
    )
}

/// Ищет артефакт компонента в `target/<triple>/<profile>/`.
///
/// Имя проверяется фактическое, а не предполагаемое: расширение задаёт
/// спецификация таргета (`exe_suffix`), и оно разное — `boot-uefi.efi` у
/// UEFI-таргетов против `kernel` без расширения у `*-unknown-none`. Если
/// ожидаемого файла нет, перебираем каталог по имени пакета, отбрасывая
/// побочные продукты сборки (`.d`, `.pdb`, ...), чтобы вместо «файл не найден»
/// дать либо настоящий артефакт, либо внятный список того, что там лежит.
fn locate_artifact(dir: &Path, component: Component) -> Result<PathBuf> {
    let expected = dir.join(component.artifact_file());
    if expected.is_file() {
        return Ok(expected);
    }

    // cargo нормализует дефисы в имени пакета в подчёркивания для файлов,
    // но не для бинарных таргетов; проверяем оба варианта.
    let stems = [
        component.package().to_string(),
        component.package().replace('-', "_"),
    ];
    // Всё, что cargo кладёт рядом с бинарником и что бинарником не является.
    const SIDE_PRODUCTS: [&str; 6] = ["d", "pdb", "rlib", "rmeta", "dwp", "o"];

    let mut found: Vec<PathBuf> = Vec::new();
    let mut listing: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let stem_matches = path
                .file_stem()
                .is_some_and(|stem| stems.iter().any(|want| stem == want.as_str()));
            if !stem_matches {
                continue;
            }
            let is_side_product = path.extension().is_some_and(|ext| {
                SIDE_PRODUCTS
                    .iter()
                    .any(|bad| ext.eq_ignore_ascii_case(bad))
            });
            listing.push(entry.file_name().to_string_lossy().into_owned());
            if !is_side_product {
                found.push(path);
            }
        }
    }

    if let Some(actual) = found.first() {
        say!(
            "внимание: ожидался артефакт {}, найден {} — использую его",
            component.artifact_file(),
            actual.display()
        );
        return Ok(actual.clone());
    }

    let seen = if listing.is_empty() {
        "ничего похожего в каталоге нет".to_string()
    } else {
        format!("рядом лежат: {}", listing.join(", "))
    };
    bail!(
        "cargo отработал успешно, но артефакт не найден: {}\n\
         Ожидалось, что крейт {} собирается в бинарный таргет с тем же именем; {seen}.",
        expected.display(),
        component.package(),
    );
}

/// `cargo check` для указанных архитектур — быстрая проверка без линковки.
///
/// Целей четыре (два компонента на две архитектуры) плюс host-крейт xtask:
/// одна ошибка в общем коде должна вылезать здесь, а не при сборке конкретного
/// таргета.
pub fn check(arches: &[Arch]) -> Result<()> {
    for &arch in arches {
        for component in Component::ALL {
            let package = component.package();
            let triple = component.triple(arch);
            let mut cmd = cargo();
            cmd.arg("check")
                .arg("--package")
                .arg(package)
                .arg("--target")
                .arg(triple);
            apply_build_std(&mut cmd, component);
            run_cargo(&mut cmd, "check", component, triple)?;
        }

        // `disk` собирается и хостом (сборщик образа), и UEFI-приложением
        // установщика. Хостовую сборку проверяет `cargo check` ниже, а вот
        // ошибку, которая проявляется только под `*-unknown-uefi` (скажем,
        // случайную зависимость от `std`), надо ловить здесь: иначе она
        // всплывёт при сборке установщика, то есть далеко от причины.
        let triple = Component::BootUefi.triple(arch);
        let mut cmd = cargo();
        cmd.arg("check")
            .arg("--package")
            .arg("disk")
            .arg("--target")
            .arg(triple);
        util::run(&mut cmd, &format!("cargo check (disk, {triple})"))?;
    }

    // Хост-часть workspace (сам xtask) проверяется без --target.
    let mut cmd = cargo();
    cmd.arg("check").arg("--package").arg("xtask");
    util::run(&mut cmd, "cargo check (xtask)")?;

    // Разбор дескрипторов HID — единственная часть USB-стека, которую можно
    // проверить, не заводя ни устройства, ни эмулятора: на входе байты, на
    // выходе битовые смещения. Ошибка в них выглядит как «курсор ездит
    // наискось», то есть как неисправное железо, и ловить её прогоном стенда
    // дороже на порядок. Здесь же она стоит секунды.
    let mut cmd = cargo();
    cmd.arg("test").arg("--package").arg("usb-hid");
    util::run(&mut cmd, "cargo test (usb-hid)")?;

    // Формат пакета, запись о слотах и вход по ключу — то же самое рассуждение,
    // что у HID. Откат по счётчику попыток, разбор порванной записи и раскладка
    // подписанного блока SSH проверяются здесь за секунды; в эмуляторе то же
    // утверждение стоило бы загрузок и получаса, а ошибка в раскладке подписи
    // выглядела бы у клиента неотличимо от чужого ключа.
    // Дерево устройств — то же рассуждение, но с новым поворотом: этот разбор
    // работает **до** того, как ядру станет известно, сколько в машине памяти,
    // и ошибается он смещениями внутри чужого блоба. На телефоне цена такой
    // ошибки — чёрный экран без единой строки, потому что печатать ещё некуда:
    // адрес UART ядро берёт из того же дерева. Проверка идёт на настоящем
    // дереве, снятом с машины `virt`.
    // Договор с программами — то же рассуждение, доведённое до конца. С фазы 44
    // номера вызовов и раскладки структур больше не внутреннее дело двух наших
    // крейтов, которые всегда собираются вместе и потому всегда согласны: это
    // обещание программам, собранным когда-то отдельно. Проверяется оно
    // единственным способом, который переживает невнимательность, — тестами,
    // называющими каждый номер и каждый размер числом. Сдвинутое поле иначе
    // сломало бы чужую программу молча, и не при сборке, а при чтении файла.
    // `xtask` попал в этот список с фазы 45, и по той же причине, что и
    // `user-abi`: договор теперь выписан **дважды** — для стороны Rust и для
    // стороны C (`libc/freeos/freeos-syscall.h`). Тесты здесь сверяют вторую
    // запись с первой и заодно собирают образцовую программу на C компилятором
    // хоста, проверяя, что она обычная, а не написанная под наши особенности.
    // `sysconf` здесь по той же причине, что и остальные, но повод у него свой и
    // его стоит назвать: разбор `/etc` жил в ядре, а ядро под хост не
    // собирается — значит `#[cfg(test)]` в нём не запускался никогда. Ошибка в
    // разборе часового пояса выглядит как «система забыла настройку» и требует
    // загрузки, чтобы её увидеть; здесь она стоит миллисекунды.
    // `ttf` (02.11) — по той же причине, что `btrfs`: файл шрифта приходит с
    // диска, и ошибка в смещении даёт кривой глиф, а не отказ.
    // `btrfs` стоит первым по важности, а не по алфавиту случайно: он читает
    // том, сделанный ЧУЖОЙ программой, и ошибка в смещении поля даёт не отказ, а
    // правдоподобный мусор. В эмуляторе это выглядит как «файл прочитался не
    // так», и до причины оттуда полдня; здесь — секунда и номер байта.
    // `rtl-nic` (30.11): QEMU has no card of the r8169 family, so the chip
    // table, ring descriptors and PHY sequences are proven here or nowhere.
    // `intel-nic` (03.12): QEMU emulates only the 82574L and the 82576 of the
    // e1000e/igb families; the I219 path (ULP, SMBus, K1, LTR, MDIC pages) and
    // the ID table are proven here.
    // `wifi` and `wpa` (03.12): QEMU has no Wi-Fi at all; the ciphers are
    // proven by the vectors of the standards (CCMP M.6.4, SAE J.10, PRF,
    // RFC 3394/4493) and the station by a whole join against the test access
    // point (open, WPA2, TKIP group, WPA3-SAE, wrong passwords).
    // `atheros-nic` (03.12): no Atheros/Killer card in QEMU at all (alx,
    // atl1c) — descriptors, PHY words and the EEPROM/OTP reads only here.
    // `bcm-nic`, `yukon-nic`, `aq-nic` (03.12): QEMU has no Broadcom tg3,
    // Marvell sky2 or Aquantia atlantic card at all.
    // `ath12k` (03.12): the Qualcomm WCN7850 Wi-Fi card is not in QEMU; MHI,
    // QRTR, QMI, board data, CE/HTC, WMI and the data path are proven here.
    // `ath9k-hw` (03.12): QEMU has no Atheros Wi-Fi; the AR9002 initvals,
    // EEPROM maps, PDADC curves, synthesizer words and descriptors are proven
    // here against vectors of a literal transcription of the Linux C.
    for package in [
        "aq-nic", "ath12k", "ath9k-hw", "atheros-nic", "bcm-nic", "btrfs", "devnames", "fdt", "fpk", "http", "intel-nic", "iwlwifi", "mini-ui", "rtl-nic",
        "slots", "ssh", "sysconf", "ttf", "user-abi", "wifi", "wpa", "xtask", "yukon-nic",
    ] {
        let mut cmd = cargo();
        cmd.arg("test").arg("--package").arg(package);
        util::run(&mut cmd, &format!("cargo test ({package})"))?;
    }

    // X.509 и TLS — то же рассуждение, доведённое до предела. Разбор ASN.1
    // ошибается **смещениями**, а расписание ключей TLS — метками, и обе ошибки
    // в эмуляторе выглядят одинаково: «сервер прислал чужой сертификат». Здесь
    // они стоят секунды и называются по имени:
    //
    // * `x509` проверяется настоящими цепочками, снятыми с живых серверов
    //   (`crates/x509/tests/certs/`), — ECDSA на P-256 и P-384 и RSA на 2048 и
    //   4096 битах;
    // * `tls` — векторами из RFC 8448 (расписание ключей целиком) и живым
    //   рукопожатием с `rustls`. Последнее — единственное, что отличает
    //   «клиент работает» от «две наши половины согласны друг с другом».
    // `rdp-client` (03.12): the RDP client end to end against our own server
    // (`rdp::server`) in one process, its TLS against rustls with an RSA
    // certificate like Windows', the bitmap codecs against hand-made vectors.
    for package in ["x509", "tls", "rdp-client"] {
        let mut cmd = cargo();
        cmd.arg("test").arg("--package").arg(package);
        util::run(&mut cmd, &format!("cargo test ({package})"))?;
    }

    // Формат репозитория обновлений — то же рассуждение. Составляет индекс
    // машина сборки, а разбирает программа на чужой машине по сети; разойдись
    // они на байт, это выглядело бы как «сервер отдаёт испорченный файл», и
    // искать причину пришлось бы там, где её нет. Проверки требуют кучи (собрать
    // текст индекса), поэтому идут с возможностью `build`.
    let mut cmd = cargo();
    cmd.arg("test").arg("--package").arg("osupdate").arg("--features").arg("build");
    util::run(&mut cmd, "cargo test (osupdate)")?;

    // Пользовательские программы собираются под обе архитектуры вместе с ядром
    // (см. `build_user_programs`), но `check` их до сих пор не трогал: ошибка в
    // программе всплывала только при полной сборке образа. С появлением `pkg`,
    // `init` и служб программ стало восемнадцать, и это перестало быть мелочью.
    for &arch in arches {
        let mut cmd = cargo();
        cmd.arg("check")
            .arg("--package")
            .arg("user-progs")
            .arg("--bins")
            .arg("--target")
            .arg(user_triple(arch))
            // Тот же список, что и при сборке: проверка, собирающая другой
            // набор стандартных крейтов, проверяет не то, что поедет в образ.
            .arg("-Zbuild-std=core,alloc,compiler_builtins")
            .arg("-Zbuild-std-features=compiler-builtins-mem");
        util::run(&mut cmd, &format!("cargo check (user-progs, {})", user_triple(arch)))?;

        // The Linux driver host: a workspace of its own (`build_ldhost`).
        let mut cmd = cargo();
        cmd.arg("check")
            .arg("--manifest-path")
            .arg(ldhost_manifest())
            .arg("--bin")
            .arg("ldhost")
            .arg("--target")
            .arg(user_triple(arch))
            .arg("--target-dir")
            .arg(ldhost_target_dir())
            .arg("-Zbuild-std=core,alloc,compiler_builtins")
            .arg("-Zbuild-std-features=compiler-builtins-mem");
        // The C part is compiled too: a header of the layer that a driver
        // cannot compile against is an error of the check, not of the image.
        cmd.env("LDHOST_LINUX_LIB", crate::ldhost_c::build(arch, false)?);
        util::run(&mut cmd, &format!("cargo check (ldhost, {})", user_triple(arch)))?;
    }

    Ok(())
}

/// `cargo clean` плюс удаление каталога build/.
pub fn clean() -> Result<()> {
    let build = paths::build_dir();
    if build.exists() {
        std::fs::remove_dir_all(&build)
            .with_context(|| format!("не удалось удалить {}", build.display()))?;
        say!("удалён {}", build.display());
    }

    let mut cmd = cargo();
    cmd.arg("clean");
    util::run(&mut cmd, "cargo clean")?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Установщик кладёт в `/bin` **каждую** собранную программу.
    ///
    /// # Зачем читать чужой исходник, а не сверять два списка в коде
    ///
    /// Затем, что второй список живёт в крейте установщика, а тот собирается
    /// только под UEFI-мишень: подключить его сюда как библиотеку нельзя.
    /// Остаётся то же, что уже делает `cbuild` с заголовком для C, — прочитать
    /// файл и вынуть из него имена. Разбор тупой намеренно: файл наш, и правило
    /// «одна пара в строке» соблюдать дешевле, чем писать разборщик Rust.
    ///
    /// # Цена, которую этот тест уже окупил
    ///
    /// Список установщика разошёлся с `USER_PROGRAMS` дважды. В первый раз
    /// (фаза 37) спасла длина массива, записанная числом: установщик перестал
    /// собираться. Во второй (фазы 47b и 47c) длина совпала — забыли и строки, и
    /// число, — и установленная система полгода оставалась без файлового
    /// менеджера и монитора. Нашлось это случайно, сценарием, который просто
    /// перечислил `/bin`.
    #[test]
    fn installer_ships_every_program() {
        let path = paths::workspace_root().join("crates/installer/src/payload.rs");
        let text = std::fs::read_to_string(&path).expect("исходник установщика на месте");

        // Из `PROGRAMS` берётся второе поле пары — имя в `/bin`.
        let body = text
            .split("const PROGRAMS:")
            .nth(1)
            .and_then(|rest| rest.split("];").next())
            .expect("в установщике есть таблица PROGRAMS");
        let mut shipped: Vec<&str> = Vec::new();
        for line in body.lines() {
            let Some(rest) = line.split_once("), \"") else {
                continue;
            };
            let Some(name) = rest.1.split('"').next() else {
                continue;
            };
            shipped.push(name);
        }
        assert!(
            shipped.len() > 20,
            "из установщика вынулось всего {} имён — разбор сломался",
            shipped.len()
        );

        let expected: Vec<&str> = USER_PROGRAMS
            .iter()
            .copied()
            .chain(crate::cbuild::C_PROGRAMS.iter().map(|program| program.name))
            .chain(crate::cbuild::FOREIGN_PROGRAMS)
            .chain([crate::cbuild::LINUX_VDSO])
            // Проба std Rust: из трёх программ `ruststd::PROGRAMS` на носитель
            // едет одна `rstd` (сценарий `rust-std` на установленной системе).
            .chain(crate::ruststd::PROGRAMS.iter().copied().filter(|name| *name == "rstd"))
            .chain([crate::nativeutils::PROGRAM])
            // 22.12: «Программы и компоненты» на RustXaml (`xtask/src/rustxaml.rs`).
            .chain([crate::rustxaml::PROGRAM])
            .chain(crate::rustxaml::APPS.iter().copied())
            // 21.12: `/bin/dotnet-lite` - the installer copies `DOTNET` once more.
            .chain(["dotnet-lite"])
            .collect();

        let missing: Vec<&&str> = expected
            .iter()
            .filter(|name| !shipped.contains(name))
            .collect();
        assert!(
            missing.is_empty(),
            "установщик не кладёт в /bin: {missing:?}\n\
             Дописать пары в PROGRAMS (crates/installer/src/payload.rs) и поднять длину массива."
        );

        // И в обратную сторону: имя, которого больше не собирают, установщик
        // будет искать на носителе и не найдёт. Отказ при этом выглядит как
        // испорченный носитель.
        let stray: Vec<&&str> = shipped
            .iter()
            .filter(|name| !expected.contains(name))
            .collect();
        assert!(
            stray.is_empty(),
            "установщик ищет на носителе то, чего не собирают: {stray:?}"
        );
    }
}
