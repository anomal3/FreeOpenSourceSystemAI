//! Родной .NET для FossAi (путь 2, 21.12.2026): CoreCLR из исходников
//! dotnet/runtime, собранный под libc FossAi как «Linux с другой libc» (как
//! linux-musl), - одна статическая программа FossAi без слоя Linux
//! (`docs/DOTNET_NATIVE_PLAN.md`).
//!
//! # Откуда что
//!
//! * `build/dotnet-native/root/dotnet` - CoreCLR + RyuJIT + GC + System.Native
//!   + System.IO.Compression.Native + хост `ports/dotnet-native/host`; собирает
//!   `ports/dotnet-native/build.sh` в контейнере `fossai-coreclr-builder`
//!   (исходники и объектные файлы - в томе Docker `fossai-coreclr`, не на E:).
//! * `build/dotnet-native/root/shared/Microsoft.NETCore.App/<версия>` -
//!   управляемые сборки из `Microsoft.NETCore.App.Runtime.linux-x64` того же
//!   выпуска, что у пути 1 (`crate::dotnet::RUNTIME_VERSION`): IL один и тот
//!   же, исполняет его родной CoreCLR.
//!
//! # Пакет
//!
//! `dotnet-native-10.fpk` -> `/opt/dotnet-native`, права `files net jit`.
//! Ничего резидентного: ни службы, ни посредника (принцип малых машин).
//!
//! # Проверка
//!
//! Сценарии `dotnet-native-hello`, `dotnet-native-net` и `dotnet-native-aspnet`:
//! пакет, `NativeCheck` (`tools/dotnet-native-tests`) и `AspCheck` пути 1
//! (собираются `dotnet build` хоста) - в /var/tmp раздела состояния.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::paths;

/// Версия управляемой части (та же, что у пути 1).
pub const VERSION: &str = "10.0.16";
/// Имя файла пакета.
pub const PACKAGE_FILE: &str = "dotnet-native-10.fpk";

/// Каталог артефактов порта.
pub fn out_dir() -> PathBuf {
    paths::build_dir().join("dotnet-native")
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("не удалось прочитать {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect(root, &path, files)?;
        } else {
            let rel = path.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
            files.push((rel, path));
        }
    }
    Ok(())
}

/// Собрать `dotnet-native-10.fpk` из `build/dotnet-native/root`.
pub fn build_package() -> Result<PathBuf> {
    let root = out_dir().join("root");
    if !root.join("dotnet").is_file() {
        bail!(
            "{}: нет родного dotnet - собрать: docker run ... fossai-coreclr-builder sh /work/ports/dotnet-native/build.sh all (ports/dotnet-native/README.md)",
            root.join("dotnet").display()
        );
    }
    let mut files = Vec::new();
    collect(&root, &root, &mut files)?;
    files.sort();
    let mut builder = Builder::new(Kind::Package, "dotnet-native", VERSION);
    builder.field("summary", "Native .NET 10 for FossAi: CoreCLR built from dotnet/runtime for the FossAi libc, one static program (no Linux layer)");
    builder.field("about", "родной .NET 10 (CoreCLR из исходников dotnet/runtime под libc FossAi): dotnet app.dll без слоя Linux");
    builder.field("permissions", "files net jit");
    let mut bytes = 0usize;
    for (rel, path) in &files {
        let data = fs::read(path).with_context(|| format!("не удалось прочитать {}", path.display()))?;
        bytes += data.len();
        let mode = if rel == "dotnet" { 0o755 } else { 0o644 };
        builder.file(&Entry { path: rel.clone(), mode, uid: 0, gid: 0, data });
    }
    let out = out_dir().join(PACKAGE_FILE);
    fs::write(&out, builder.finish()).with_context(|| format!("не удалось записать {}", out.display()))?;
    say!("dotnet-native: {} - {} файлов, {} МиБ", out.display(), files.len(), bytes >> 20);
    Ok(out)
}

/// Проверочные программы, собранные `dotnet build` хоста: `NativeCheck`
/// (`tools/dotnet-native-tests`) и `AspCheck` пути 1 (`tools/dotnet-core-tests`,
/// Kestrel, 22.12) - пути файлов (AspCheck - в своём каталоге) и содержимое.
pub fn build_tests() -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = Vec::new();
    for (project, name, prefix) in [
        ("tools/dotnet-native-tests/NativeCheck/NativeCheck.csproj", "NativeCheck", ""),
        ("tools/dotnet-core-tests/AspCheck/AspCheck.csproj", "AspCheck", "AspCheck/"),
    ] {
        let out = out_dir().join("tests").join(name);
        let status = std::process::Command::new("dotnet")
            .args(["build", "-c", "Release", "-nologo", "-v", "q", "-o"])
            .arg(&out)
            .arg(paths::workspace_root().join(project))
            .status()
            .context("не удалось запустить dotnet build (нужен .NET SDK 10 на хосте)")?;
        if !status.success() {
            bail!("{name} не собрался ({status})");
        }
        for file in [format!("{name}.dll"), format!("{name}.runtimeconfig.json"), format!("{name}.deps.json")] {
            let path = out.join(&file);
            files.push((format!("{prefix}{file}"), fs::read(&path).with_context(|| format!("нет {}", path.display()))?));
        }
    }
    Ok(files)
}

/// Стенд (`dotnet-native-*`): пакет в `/var/tmp/dotnet-native-10.fpk` и
/// `NativeCheck` в `/var/tmp/nativecheck/` раздела состояния.
pub fn place(disk_path: &Path) -> Result<()> {
    let package = build_package()?;
    let tests = build_tests()?;
    let mut fs = crate::statefs::StateVolume::open(disk_path)?;
    let bytes = std::fs::read(&package)?;    let target = format!("var/tmp/{PACKAGE_FILE}");
    fs.remove_path(&target)?;
    fs.write_file_path(&target, &bytes, 0o644, 0, 0)?;
    say!("стенд: гостю положен /{target} ({} байт)", bytes.len());
    fs.create_dir_path("var/tmp/nativecheck", 0o755, 0, 0)?;
    fs.create_dir_path("var/tmp/nativecheck/AspCheck", 0o755, 0, 0)?;
    for (name, data) in tests {
        let target = format!("var/tmp/nativecheck/{name}");
        fs.remove_path(&target)?;
        fs.write_file_path(&target, &data, 0o644, 0, 0)?;
    }
    say!("стенд: гостю положены /var/tmp/nativecheck/NativeCheck.dll и AspCheck/AspCheck.dll");
    fs.finish()
}
