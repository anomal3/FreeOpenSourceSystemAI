//! Настоящий .NET 10 для FossAi.
//!
//! С 22.12 главный .NET системы - **родной CoreCLR** (путь 2,
//! `crate::dotnet_native`, `docs/DOTNET_NATIVE_PLAN.md`): одна статическая
//! программа FossAi без слоя Linux. Путь 1 (CoreCLR linux-x64 через слой
//! Linux, 21.12) остался узким мостом `dotnet-linux` - только для SDK и
//! программ с родными библиотеками Linux (`.so` из NuGet).
//!
//! # Пакеты (сетевые компоненты)
//!
//! * `dotnet` 10.0.16 (`dotnet-10.fpk` -> `/opt/dotnet`) - родной `dotnet`
//!   (CoreCLR, RyuJIT, GC, System.Native, OpenSSL 3.5, ICU 72 без данных,
//!   SQLite, libfossai) и управляемые сборки `Microsoft.NETCore.App`,
//!   `Microsoft.AspNetCore.App` того же выпуска; корни TLS Mozilla. Без
//!   Debian, без bash: `/bin/dotnet` запускает `/opt/dotnet/dotnet` прямо.
//! * `dotnet-icu` 72.1 (`dotnet-icu-72.fpk` -> `/opt/dotnet-icu`, `needs=dotnet`) -
//!   данные ICU `icudt72l.dat` (31 МиБ): культуры, календари, сравнение строк.
//!   Отдельно, потому что серверу (ASP.NET, утилиты) их обычно не нужно, а
//!   это треть компонента (принцип малых машин); без них - инвариантная
//!   глобализация, как `InvariantGlobalization` у .NET.
//! * `dotnet-linux` 10.0.16 (`dotnet-linux-10.fpk` -> `/opt/dotnet-linux`) -
//!   **мост** (бывший пакет `dotnet` пути 1): официальный архив
//!   `aspnetcore-runtime-10.0.16-linux-x64.tar.gz`, ICU 72 Debian 12,
//!   `libfossai.so`, сценарии `bin/dotnet` и `share/fossai/*.sh`. Нужен
//!   `dotnet-sdk` и программам с `.so` Linux (Avalonia - `libSkiaSharp.so`):
//!   `/bin/dotnet` отдаёт их сюда сам.
//! * `dotnet-sdk` 10.0.405 (`dotnet-sdk-10.fpk` -> `/opt/dotnet-sdk`,
//!   `needs=dotnet-linux`) - архив SDK целиком: `dotnet new`, `dotnet run`,
//!   `dotnet build`, NuGet - через слой Linux (мост; почему - ROADMAP).
//!
//! Версии и SHA-512 архивов Microsoft - из `releases.json`
//! (`builds.dotnet.microsoft.com/dotnet/release-metadata/10.0/releases.json`,
//! выпуск 10.0.16 от 08.12.2026); SHA-256 сверяется при каждой сборке.
//!
//! # Право `jit`
//!
//! CoreCLR пишет машинный код: пакеты просят `jit` (и `windows` - окна
//! Avalonia и WinForms через libfossai, `net`, `files`). Право идёт по пути
//! исполняемого файла (`/opt/dotnet/dotnet`), так что программам `.fpk`,
//! которые зовут `dotnet X.dll`, своё `jit` не нужно.
//!
//! # В простое
//!
//! Ничего резидентного: ни службы, ни посредника. Нет программы на .NET - нет
//! ни одного процесса (принцип малых машин, 21.12).
//!
//! # Проверочные программы
//!
//! `dotnet-tests` (только стенд): `tools/dotnet-core-tests` (CoreCheck,
//! AspCheck), собранные `dotnet publish` хоста; сценарии `dotnet-core-*`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::arch::Arch;
use crate::debian::{Node, follow, unpack};
use crate::java::{Item, cached_download, resolve_links, stream_tar};
use crate::{cbuild, paths, sdk};

/// Версия среды (`Microsoft.NETCore.App`, `Microsoft.AspNetCore.App`).
pub const RUNTIME_VERSION: &str = "10.0.16";
/// Версия SDK (в нём та же среда 10.0.16).
pub const SDK_VERSION: &str = "10.0.405";

/// Архив ASP.NET Core Runtime (в нём и .NET Runtime) для linux-x64.
pub const RUNTIME_URL: &str =
    "https://builds.dotnet.microsoft.com/dotnet/aspnetcore/Runtime/10.0.16/aspnetcore-runtime-10.0.16-linux-x64.tar.gz";
/// SHA-512 из `releases.json` (поле `hash`): сверен при закреплении версии.
#[allow(dead_code)]
pub const RUNTIME_SHA512: &str = "83b3fb5c730d118e3dfc23b3ec3bc52b3340bf793a73ed16c1e4d15fc8baf85ebe4b4d52f5ca2dc542dda67a55c060bc8911204ba2f3217d4b644b966cf1aa72";
/// SHA-256 того же архива (сверяется при сборке).
pub const RUNTIME_SHA256: &str = "bb225aa1cf980003c5f6127cfd3311095464a02d387d3f6fea40660cc83577fb";

/// Архив .NET SDK для linux-x64.
pub const SDK_URL: &str = "https://builds.dotnet.microsoft.com/dotnet/Sdk/10.0.405/dotnet-sdk-10.0.405-linux-x64.tar.gz";
/// SHA-512 из `releases.json`: сверен при закреплении версии.
#[allow(dead_code)]
pub const SDK_SHA512: &str = "04194d97c08e371b9a91fa0617ad23dc6b228d3f7c776201c01af1433d569f95f3f30c88c6617c3bbc70f54eb8b4c4333a8b02bdb3ec80fb684dce54e2a37da5";
/// SHA-256 того же архива.
pub const SDK_SHA256: &str = "503f51433c556f1e9c7dacfd2f30d0c77fa4a4d0d9fb0d80859255a15f7fd56f";

/// Имена файлов пакетов.
pub const PACKAGE_FILE: &str = "dotnet-10.fpk";
pub const ICU_PACKAGE_FILE: &str = "dotnet-icu-72.fpk";
pub const LINUX_PACKAGE_FILE: &str = "dotnet-linux-10.fpk";
pub const SDK_PACKAGE_FILE: &str = "dotnet-sdk-10.fpk";
pub const TESTS_PACKAGE_FILE: &str = "dotnet-tests-1.fpk";
/// Версия ICU (данные `dotnet-icu` и ICU в родном `dotnet` - один выпуск).
pub const ICU_VERSION: &str = "72.1";

/// Где лежат собранные пакеты.
pub fn package_path() -> PathBuf {
    cbuild::games_dir().join(PACKAGE_FILE)
}

pub fn icu_package_path() -> PathBuf {
    cbuild::games_dir().join(ICU_PACKAGE_FILE)
}

pub fn linux_package_path() -> PathBuf {
    cbuild::games_dir().join(LINUX_PACKAGE_FILE)
}

pub fn sdk_package_path() -> PathBuf {
    cbuild::games_dir().join(SDK_PACKAGE_FILE)
}

/// ICU 72 из Debian 12 (снимок 20261020, хеш из `Packages`, как у Wine и DDK).
const ICU: (&str, &str) = ("pool/main/i/icu/libicu72_72.1-3+deb12u1_amd64.deb", "f7f6f99c6d7b025914df2447fc93e11d22c44c0c8bdd8b6f36691c9e7ddcef88");
const ICU_LIBS: [&str; 3] = ["libicuuc.so.72", "libicui18n.so.72", "libicudata.so.72"];

/// Окружение всех сценариев моста `dotnet-linux`.
const ENV_SH: &str = "# .NET 10 of FossAi through the Linux layer (dotnet-linux, the bridge): the environment of every start.\n\
export LD_LIBRARY_PATH=/opt/dotnet-linux/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}\n\
export HOME=${HOME:-/root}\n\
export TMPDIR=${TMPDIR:-/tmp}\n\
export DOTNET_CLI_TELEMETRY_OPTOUT=1\n\
export DOTNET_NOLOGO=1\n\
export DOTNET_SKIP_FIRST_TIME_EXPERIENCE=1\n\
export DOTNET_GENERATE_ASPNET_CERTIFICATE=false\n\
export DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE=1\n\
export DOTNET_ADD_GLOBAL_TOOLS_TO_PATH=0\n\
export DOTNET_LTTng=0\n\
export NUGET_PACKAGES=${NUGET_PACKAGES:-$HOME/.nuget/packages}\n\
if [ -z \"$DOTNET_ROOT\" ]; then\n\
  if [ -x /opt/dotnet-sdk/dotnet ]; then export DOTNET_ROOT=/opt/dotnet-sdk; else export DOTNET_ROOT=/opt/dotnet-linux; fi\n\
fi\n";

/// `dotnet` моста: SDK, если стоит, иначе среда linux-x64.
const DOTNET_SH: &str = "#!/bin/bash\n\
# dotnet of FossAi through the Linux layer (dotnet-linux): .NET 10 CoreCLR linux-x64.\n\
# With the dotnet-sdk component it is the SDK (dotnet new/run/build), else the\n\
# runtime (dotnet app.dll with native libraries of Linux).\n\
. /opt/dotnet-linux/share/fossai/env.sh\n\
exec \"$DOTNET_ROOT/dotnet\" \"$@\"\n";

/// Вызов из `/bin/dotnet` (родной программы): первым словом - каталог, из
/// которого набрали команду.
const FROM_NATIVE_SH: &str = "#!/bin/bash\n\
# /bin/dotnet of FossAi hands the SDK or a program with Linux libraries over to\n\
# the bridge: $1 is the directory the command was typed in, the rest goes to dotnet.\n\
dir=$1\n\
shift\n\
[ -n \"$dir\" ] && cd \"$dir\" 2>/dev/null\n\
exec /opt/dotnet-linux/bin/dotnet \"$@\"\n";

/// Скачать архив (или взять из кеша) со сверкой SHA-256.
fn archive(url: &str, sha256: &str) -> Result<PathBuf> {
    let file = cached_download(url, sha256)?;
    // Кеш Java общий (`thirdparty/rider`); держим архивы .NET у себя.
    let own = sdk::root().join("thirdparty/dotnet").join(file.file_name().unwrap_or_default());
    if own != file && !own.is_file() {
        fs::create_dir_all(own.parent().unwrap())?;
        if fs::rename(&file, &own).is_err() {
            return Ok(file);
        }
    }
    Ok(if own.is_file() { own } else { file })
}

/// Архив из `thirdparty/dotnet`, если там уже лежит сверенный, иначе скачать.
fn fetch(url: &str, sha256: &str) -> Result<PathBuf> {
    let own = sdk::root().join("thirdparty/dotnet").join(url.rsplit('/').next().unwrap_or("dotnet.tar.gz"));
    if own.is_file() && crate::debian::digest(&fs::read(&own)?) == sha256 {
        return Ok(own);
    }
    archive(url, sha256)
}

/// Все файлы архива: путь без `./` -> (данные, режим); ссылки - копиями.
fn read_archive(path: &Path) -> Result<BTreeMap<String, (Vec<u8>, u32)>> {
    let mut files: BTreeMap<String, (Vec<u8>, u32)> = BTreeMap::new();
    let mut links: BTreeMap<String, String> = BTreeMap::new();
    stream_tar(path, |_| true, |name, item| match item {
        Item::File { data, mode } => {
            files.insert(name, (data, mode));
        }
        Item::Link(target) => {
            links.insert(name, target);
        }
    })?;
    resolve_links(&mut files, &links);
    files.retain(|name, _| !name.is_empty() && !name.ends_with('/'));
    Ok(files)
}

/// `libfossai.so` - clang-ом на glibc Debian 12 (как модуль OBS).
pub fn build_libfossai() -> Result<Vec<u8>> {
    let sysroot = crate::debian::glibc_sysroot()?;
    let lib = sysroot.join("usr/lib/x86_64-linux-gnu");
    let work = sdk::root().join("linux/fossai");
    fs::create_dir_all(&work)?;
    let output = work.join("libfossai.so");
    let mut cmd = std::process::Command::new(cbuild::llvm_tool("clang")?);
    cmd.arg("--target=x86_64-linux-gnu")
        .arg(format!("--sysroot={}", sysroot.display()))
        .args(["-O2", "-Wall", "-Werror", "-fPIC", "-shared", "-fuse-ld=lld", "-nostdlib", "-fvisibility=hidden"])
        .arg("-Wl,-soname,libfossai.so")
        .arg(cbuild::libc_dir().join("linux").join("libfossai.c"))
        .arg(format!("-L{}", lib.display()))
        .arg(format!("-L{}", sysroot.join("lib/x86_64-linux-gnu").display()))
        .arg("-lc")
        .arg("-o")
        .arg(&output);
    say!("> clang (glibc) libfossai.c");
    let status = cmd.status().context("не удалось запустить clang")?;
    if !status.success() {
        bail!("libfossai.c не собрался ({status})");
    }
    Ok(fs::read(&output)?)
}

/// Собрать пакет из списка файлов.
fn write_package(name: &str, version: &str, summary: &str, about: &str, requires: &[&str], files: &[(String, Vec<u8>, u32)], out: &Path) -> Result<()> {
    let mut builder = Builder::new(Kind::Package, name, version);
    builder.field("summary", summary);
    builder.field("about", about);
    builder.field("permissions", "windows files net jit");
    for require in requires {
        builder.requires(require);
    }
    let mut bytes = 0usize;
    for (path, data, mode) in files {
        bytes += data.len();
        builder.file(&Entry { path: path.clone(), mode: (*mode & 0o7777) as u16, uid: 0, gid: 0, data: data.clone() });
    }
    fs::create_dir_all(out.parent().unwrap())?;
    fs::write(out, builder.finish())?;
    say!("dotnet: {} - {} файлов, {} МиБ", out.display(), files.len(), bytes >> 20);
    Ok(())
}

/// Собрать `dotnet-10.fpk` (родной), `dotnet-icu-72.fpk`, мост
/// `dotnet-linux-10.fpk` и `dotnet-sdk-10.fpk`.
pub fn build(arch: Arch) -> Result<()> {
    if arch != Arch::X86_64 {
        return Ok(());
    }
    build_runtime()?;
    build_icu()?;
    build_linux()?;
    build_sdk()
}

/// `dotnet-10.fpk`: родной CoreCLR (`crate::dotnet_native`, раскладка
/// `build/dotnet-native/root` - `ports/dotnet-native/build.sh`).
pub fn build_runtime() -> Result<()> {
    crate::dotnet_native::build_package(&package_path())
}

/// `dotnet-icu-72.fpk`: данные ICU (`build/dotnet-native/icu/icudt72l.dat`,
/// `ports/dotnet-native/icu.sh`).
pub fn build_icu() -> Result<()> {
    let data_path = crate::dotnet_native::out_dir().join("icu/icudt72l.dat");
    let data = fs::read(&data_path)
        .with_context(|| format!("{}: нет данных ICU - docker exec fossai-coreclr sh /work/ports/dotnet-native/icu.sh", data_path.display()))?;
    let mut builder = Builder::new(Kind::Package, "dotnet-icu", ICU_VERSION);
    builder.field("summary", "ICU 72 data for .NET of FossAi: cultures, calendars, collation (without it - invariant globalization)");
    builder.field("about", "данные ICU 72 для .NET: культуры, календари, сравнение строк");
    builder.field("permissions", "files");
    builder.requires("dotnet");
    builder.file(&Entry { path: String::from("icudt72l.dat"), mode: 0o644, uid: 0, gid: 0, data });
    let out = icu_package_path();
    fs::create_dir_all(out.parent().unwrap())?;
    fs::write(&out, builder.finish())?;
    say!("dotnet: {}", out.display());
    Ok(())
}

/// `dotnet-linux-10.fpk` - мост пути 1 (CoreCLR linux-x64 через слой Linux).
pub fn build_linux() -> Result<()> {
    let archive = fetch(RUNTIME_URL, RUNTIME_SHA256)?;
    let tree = read_archive(&archive)?;
    if !tree.contains_key("dotnet") || !tree.keys().any(|path| path.starts_with("shared/Microsoft.AspNetCore.App/")) {
        bail!("в {} нет dotnet или Microsoft.AspNetCore.App", archive.display());
    }
    let mut files: Vec<(String, Vec<u8>, u32)> = tree.into_iter().map(|(path, (data, mode))| (path, data, mode)).collect();
    say!("dotnet: ASP.NET Core Runtime {RUNTIME_VERSION} - {} файлов", files.len());

    // ICU из Debian 12: глобализация как у Linux, а не инвариантная.
    let cache = sdk::root().join("thirdparty/debian");
    fs::create_dir_all(&cache)?;
    let mut icu: BTreeMap<String, Node> = BTreeMap::new();
    unpack(&cache, &[ICU], &mut icu)?;
    for name in ICU_LIBS {
        let Some((data, _)) = follow(&icu, &format!("usr/lib/x86_64-linux-gnu/{name}"), 0) else {
            bail!("в {} нет {name}", ICU.0);
        };
        files.push((format!("lib/{name}"), data.clone(), 0o755));
    }
    files.push((String::from("lib/libfossai.so"), build_libfossai()?, 0o755));
    // WinForms FossAi (22.12): тот же каркас Microsoft.WindowsDesktop.App, что у родного.
    files.extend(crate::winforms_core::framework_files(RUNTIME_VERSION)?);
    files.push((String::from("share/fossai/env.sh"), ENV_SH.as_bytes().to_vec(), 0o644));
    files.push((String::from("share/fossai/from-native.sh"), FROM_NATIVE_SH.as_bytes().to_vec(), 0o755));
    files.push((String::from("bin/dotnet"), DOTNET_SH.as_bytes().to_vec(), 0o755));
    write_package(
        "dotnet-linux",
        RUNTIME_VERSION,
        "The bridge: .NET 10 CoreCLR linux-x64 through the Linux layer - for the .NET SDK and programs with native libraries of Linux (ICU 72, libfossai.so)",
        "мост: .NET 10 linux-x64 через слой Linux - для SDK и программ с библиотеками .so Linux",
        &["debian"],
        &files,
        &linux_package_path(),
    )
}

/// `dotnet-sdk-10.fpk`.
pub fn build_sdk() -> Result<()> {
    let archive = fetch(SDK_URL, SDK_SHA256)?;
    let tree = read_archive(&archive)?;
    if !tree.contains_key("dotnet") || !tree.keys().any(|path| path.starts_with(&format!("sdk/{SDK_VERSION}/"))) {
        bail!("в {} нет dotnet или sdk/{SDK_VERSION}", archive.display());
    }
    if !tree.keys().any(|path| path.starts_with(&format!("shared/Microsoft.NETCore.App/{RUNTIME_VERSION}/"))) {
        bail!("в SDK {SDK_VERSION} среда не {RUNTIME_VERSION}: сверить RUNTIME_VERSION и SDK_VERSION с releases.json");
    }
    let files: Vec<(String, Vec<u8>, u32)> = tree.into_iter().map(|(path, (data, mode))| (path, data, mode)).collect();
    write_package(
        "dotnet-sdk",
        SDK_VERSION,
        "The .NET 10 SDK (linux-x64) for FossAi: dotnet new, dotnet run, dotnet build, NuGet",
        ".NET 10 SDK: dotnet new, dotnet run, dotnet build, NuGet",
        &["debian", "dotnet-linux"],
        &files,
        &sdk_package_path(),
    )
}

/// Проверочные программы стенда: `dotnet publish` хоста (переносимые сборки
/// net10.0, без apphost) в `build/dotnet-core-tests/<имя>`, пакетом
/// `dotnet-tests` (`/opt/dotnet-tests/<имя>/...`).
pub fn build_tests() -> Result<PathBuf> {
    let source = paths::workspace_root().join("tools/dotnet-core-tests");
    let out_root = paths::build_dir().join("dotnet-core-tests");
    let mut files: Vec<(String, Vec<u8>, u32)> = Vec::new();
    for project in ["CoreCheck", "AspCheck"] {
        let out = out_root.join(project);
        let _ = fs::remove_dir_all(&out);
        say!("> dotnet publish {project}");
        let status = std::process::Command::new("dotnet")
            .arg("publish")
            .arg(source.join(project))
            .args(["-c", "Release", "--nologo", "-v", "quiet", "-o"])
            .arg(&out)
            .status()
            .context("не удалось запустить dotnet (нужен .NET SDK 10 на хосте)")?;
        if !status.success() {
            bail!("dotnet publish {project} не прошёл ({status})");
        }
        collect(&out, &out, &format!("{project}/"), &mut files)?;
    }
    // 22.12: CoreCheck runs on the native dotnet directly (no bash, no /proc:
    // the start time and memory - from the program itself).
    let mut builder = Builder::new(Kind::Package, "dotnet-tests", "1");
    builder.field("summary", "Checks of the real .NET in FossAi (harness only): CoreCheck, AspCheck");
    builder.field("permissions", "files net");
    builder.requires("dotnet");
    for (path, data, mode) in &files {
        builder.file(&Entry { path: path.clone(), mode: (*mode & 0o7777) as u16, uid: 0, gid: 0, data: data.clone() });
    }
    let path = out_root.join(TESTS_PACKAGE_FILE);
    fs::write(&path, builder.finish())?;
    say!("dotnet: {} - {} файлов", path.display(), files.len());
    Ok(path)
}

fn collect(root: &Path, dir: &Path, prefix: &str, files: &mut Vec<(String, Vec<u8>, u32)>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("не читается {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, prefix, files)?;
            continue;
        }
        let rel = path.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
        if rel.ends_with(".pdb") {
            continue;
        }
        let mode = if rel.ends_with(".so") { 0o755 } else { 0o644 };
        files.push((format!("{prefix}{rel}"), fs::read(&path)?, mode));
    }
    Ok(())
}
