//! Avalonia on FossAi (21.12.2026): the sample programs of `Avalonia.FossAi`
//! (`tools/fossai-sdk-dotnet/Avalonia.FossAi`, the platform backend over the
//! FossAi window calls) as packages for the scenarios `avalonia-hello` and
//! `avalonia-grid`.
//!
//! The programs are **framework-dependent** `net10.0` builds of the host's .NET
//! SDK (`dotnet publish -r linux-x64 --self-contained false`): managed
//! assemblies plus the two native libraries of Skia (`libSkiaSharp.so` of
//! `SkiaSharp.NativeAssets.Linux.NoDependencies` - glibc only, no fontconfig -
//! and `libHarfBuzzSharp.so`). The runtime is the `dotnet` component
//! (`crate::dotnet`, `/opt/dotnet`); the package only `requires dotnet` and
//! starts `/bin/dotnet /opt/<name>/<Program>.dll`. Nothing of
//! Avalonia stays in memory when the program is closed: no service, no
//! shared process.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::paths;

/// A sample: the project directory under `tools/fossai-sdk-dotnet/samples`,
/// the package name, its caption.
pub struct Sample {
    pub project: &'static str,
    pub package: &'static str,
    pub caption: &'static str,
    pub summary: &'static str,
}

pub const SAMPLES: [Sample; 2] = [
    Sample {
        project: "AvaloniaHello",
        package: "avalonia-hello",
        caption: "Avalonia Hello",
        summary: "Avalonia 11 on FossAi: a button, a text field, a list, a second window, a dialog, the file dialog, the clipboard",
    },
    Sample {
        project: "AvaloniaGrid",
        package: "avalonia-grid",
        caption: "Avalonia DataGrid",
        summary: "Avalonia 11 on FossAi: DataGrid of 200 rows and common controls (a fragment of ControlCatalog)",
    },
];

/// Version of the sample packages.
pub const VERSION: &str = "1.0.0";

/// File name of a sample package in `/var/tmp` of the guest.
pub fn file_name(sample: &Sample) -> String {
    format!("{}-{VERSION}.fpk", sample.package)
}

/// `dotnet publish` of one sample into `build/avalonia/<project>` and its package.
pub fn package(sample: &Sample) -> Result<Vec<u8>> {
    let source = paths::workspace_root().join("tools/fossai-sdk-dotnet/samples").join(sample.project);
    let out = paths::build_dir().join("avalonia").join(sample.project);
    let _ = fs::remove_dir_all(&out);
    say!("> dotnet publish {} (linux-x64, framework-dependent)", sample.project);
    let status = std::process::Command::new("dotnet")
        .arg("publish")
        .arg(&source)
        .args(["-c", "Release", "-r", "linux-x64", "--self-contained", "false", "--nologo", "-v", "quiet", "-p:DebugType=None", "-p:GenerateDocumentationFile=false", "-o"])
        .arg(&out)
        .status()
        .context("dotnet did not start (the host needs the .NET SDK 10 or newer)")?;
    if !status.success() {
        bail!("dotnet publish {} failed ({status})", sample.project);
    }
    let main = format!("{}.dll", sample.project);
    if !out.join(&main).is_file() {
        bail!("{}: no {main} after publish", out.display());
    }
    let mut files: Vec<(String, Vec<u8>, u32)> = Vec::new();
    collect(&out, &out, &mut files)?;
    let mut builder = Builder::new(Kind::Package, sample.package, VERSION);
    builder.field("summary", sample.summary);
    builder.field("caption", sample.caption);
    builder.field("about", "Avalonia на FossAi");
    // The common command of .NET (`/bin/dotnet` hands the program to the real .NET; with the
    // native CoreCLR only it changes, the package does not).
    builder.field("start", &format!("/bin/dotnet /opt/{}/{main}", sample.package));
    builder.field("desktop", "yes");
    builder.field("permissions", "windows files");
    builder.requires("dotnet");
    let mut bytes = 0usize;
    for (path, data, mode) in &files {
        bytes += data.len();
        builder.file(&Entry { path: path.clone(), mode: (*mode & 0o7777) as u16, uid: 0, gid: 0, data: data.clone() });
    }
    say!("avalonia: {} - {} files, {} MiB", sample.package, files.len(), bytes >> 20);
    Ok(builder.finish())
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, Vec<u8>, u32)>) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir).with_context(|| format!("{} is not readable", dir.display()))?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(root, &path, files)?;
            continue;
        }
        let rel = path.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
        // The apphost (linux ELF without .dll) is not used: the component's dotnet starts the dll.
        if rel.ends_with(".pdb") || rel.ends_with(".xml") || !rel.contains('.') {
            continue;
        }
        let mode = if rel.ends_with(".so") { 0o755 } else { 0o644 };
        files.push((rel, fs::read(&path)?, mode));
    }
    Ok(())
}

/// `debian-12.fpk` (the root the `dotnet` component and Proton require), fresh.
fn debian() -> Result<(String, Vec<u8>)> {
    let path = crate::debian::package_path();
    Ok((String::from("debian-12.fpk"), fs::read(&path).with_context(|| format!("{}: no package", path.display()))?))
}

/// The `dotnet` component (22.12: the native CoreCLR) and the bridge
/// `dotnet-linux`: the samples bring `libSkiaSharp.so`, a Linux library the
/// native `dotnet` cannot load, so `/bin/dotnet` hands them to the bridge.
fn runtimes() -> Result<Vec<(String, Vec<u8>)>> {
    let mut files = Vec::new();
    for (name, path) in [
        (crate::dotnet::PACKAGE_FILE, crate::dotnet::package_path()),
        (crate::dotnet::LINUX_PACKAGE_FILE, crate::dotnet::linux_package_path()),
    ] {
        files.push((
            String::from(name),
            fs::read(&path).with_context(|| format!("{}: no package - cargo xtask thirdparty -a x86_64 --only dotnet", path.display()))?,
        ));
    }
    Ok(files)
}

/// Harness: the `dotnet` and `dotnet-linux` components and the sample
/// packages into `/var/tmp` of the state partition (a file of an earlier run
/// is replaced).
pub fn place(disk_path: &Path) -> Result<()> {
    let mut files: Vec<(String, Vec<u8>)> = vec![debian()?];
    files.extend(runtimes()?);
    for sample in &SAMPLES {
        files.push((file_name(sample), package(sample)?));
    }
    let mut volume = crate::statefs::StateVolume::open(disk_path)?;
    for (name, bytes) in &files {
        let target = format!("var/tmp/{name}");
        volume.remove_path(&target)?;
        volume.write_file_path(&target, bytes, 0o644, 0, 0)?;
        say!("стенд: гостю положен /{target} ({} байт)", bytes.len());
    }
    volume.finish()
}

// --- the project templates `fossai-avalonia` and `fossai-web` -----------------------

/// A project made from a template of `tools/fossai-templates/content/<dir>` as
/// `dotnet new <short> -n <name>` would make it (without installing the
/// template), built by `dotnet build -c Release` with a fresh `cargo-fossai`
/// (`runtime = "coreclr"`): the `.fpk` the build of the template gives.
pub fn template_package(dir: &str, source_name: &str, name: &str) -> Result<Vec<u8>> {
    let root = paths::build_dir().join("avalonia");
    let packer = cargo_fossai(&root)?;
    let feed = feed(&root)?;
    let content = paths::workspace_root().join("tools/fossai-templates/content").join(dir);
    let project = root.join("templates").join(name);
    let _ = fs::remove_dir_all(&project);
    copy_template(&content, &content, &project, source_name, name)?;
    let config = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<configuration><packageSources><clear /><add key=\"fossai\" value=\"{}\" /><add key=\"nuget.org\" value=\"https://api.nuget.org/v3/index.json\" /></packageSources></configuration>\n",
        feed.display()
    );
    fs::write(project.join("nuget.config"), config)?;
    say!("> dotnet build {name} (template {dir}, cargo-fossai {})", packer.display());
    let status = std::process::Command::new("dotnet")
        .args(["build", "-c", "Release", "--nologo", "-v", "quiet"])
        .arg(format!("-p:FossAiPacker={}", packer.display()))
        .current_dir(&project)
        .status()
        .context("dotnet did not start")?;
    if !status.success() {
        bail!("dotnet build of the template {dir} failed ({status})");
    }
    let fpk = project.join("bin/Release").join(format!("{name}.fpk"));
    fs::read(&fpk).with_context(|| format!("{}: the build of the template made no package", fpk.display()))
}

fn copy_template(content: &Path, dir: &Path, out: &Path, source_name: &str, name: &str) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let rel = path.strip_prefix(content)?.to_string_lossy().replace('\\', "/");
        if rel.starts_with(".template.config") || rel.starts_with("bin") || rel.starts_with("obj") {
            continue;
        }
        if path.is_dir() {
            copy_template(content, &path, out, source_name, name)?;
            continue;
        }
        let target = out.join(rel.replace(source_name, name));
        fs::create_dir_all(target.parent().unwrap())?;
        let text = fs::read_to_string(&path)?
            .replace(source_name, name)
            .replace("fossaipkgname", &name.to_lowercase())
            .replace("FOSSAI_SUMMARY", "Template check")
            .replace("FOSSAI_PERMISSIONS", if source_name == "FossAiWeb" { "net files" } else { "windows files" });
        fs::write(target, text)?;
    }
    Ok(())
}

/// `cargo-fossai` of the tree (the packer the templates call), in its own target directory.
fn cargo_fossai(root: &Path) -> Result<PathBuf> {
    let target = root.join("cargo");
    let status = std::process::Command::new("cargo")
        .args(["build", "--release", "-q", "-p", "cargo-fossai", "--target-dir"])
        .arg(&target)
        .current_dir(paths::workspace_root())
        .status()
        .context("cargo did not start")?;
    if !status.success() {
        bail!("cargo-fossai did not build ({status})");
    }
    let exe = target.join("release").join(if cfg!(windows) { "cargo-fossai.exe" } else { "cargo-fossai" });
    Ok(exe)
}

/// The NuGet package `Avalonia.FossAi` of the tree in a local source. The
/// cached copy of the same version is dropped so the fresh build is taken.
fn feed(root: &Path) -> Result<PathBuf> {
    let feed = root.join("feed");
    let _ = fs::remove_dir_all(&feed);
    fs::create_dir_all(&feed)?;
    let project = paths::workspace_root().join("tools/fossai-sdk-dotnet/Avalonia.FossAi/Avalonia.FossAi.csproj");
    let status = std::process::Command::new("dotnet")
        .arg("pack")
        .arg(&project)
        .args(["-c", "Release", "--nologo", "-v", "quiet", "-o"])
        .arg(&feed)
        .status()
        .context("dotnet did not start")?;
    if !status.success() {
        bail!("dotnet pack Avalonia.FossAi failed ({status})");
    }
    let home = std::env::var_os("NUGET_PACKAGES").map(PathBuf::from).or_else(|| {
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|home| PathBuf::from(home).join(".nuget/packages"))
    });
    if let Some(cache) = home {
        let _ = fs::remove_dir_all(cache.join("avalonia.fossai"));
    }
    Ok(feed)
}

/// Harness, `dotnet-templates`: the `dotnet` component and the packages of
/// the two templates (`helloava.fpk`, `helloweb.fpk`) in `/var/tmp`.
pub fn place_templates(disk_path: &Path) -> Result<()> {
    let mut files = vec![debian()?];
    files.extend(runtimes()?);
    files.push((String::from("helloava.fpk"), template_package("avalonia", "FossAiApp", "HelloAva")?));
    files.push((String::from("helloweb.fpk"), template_package("web", "FossAiWeb", "HelloWeb")?));
    let mut volume = crate::statefs::StateVolume::open(disk_path)?;
    for (name, bytes) in &files {
        let target = format!("var/tmp/{name}");
        volume.remove_path(&target)?;
        volume.write_file_path(&target, bytes, 0o644, 0, 0)?;
        say!("стенд: гостю положен /{target} ({} байт)", bytes.len());
    }
    volume.finish()
}

// --- WPF through Proton (`wpf-proton`) ----------------------------------------------

/// The .NET Desktop Runtime installer of Microsoft (the same 10.0.16 as the
/// `dotnet` component), for the Wine prefix: `/install /quiet /norestart`.
pub const DESKTOP_RUNTIME_URL: &str = "https://builds.dotnet.microsoft.com/dotnet/WindowsDesktop/10.0.16/windowsdesktop-runtime-10.0.16-win-x64.exe";
/// SHA-256 of that file (downloaded from builds.dotnet.microsoft.com on 22.12.2026).
pub const DESKTOP_RUNTIME_SHA256: &str = "cb64d47d25e65b95d9a33acacabc8742bf432db2cc687e0642765566fc3a3fd3";

/// Harness, `wpf-proton`: the Proton package, the Desktop Runtime installer
/// and the WPF sample `WpfCheck` (`dotnet build` of the host, win-x64,
/// framework-dependent) in `/var/tmp` and `/var/tmp/wpf`.
pub fn place_wpf(disk_path: &Path) -> Result<()> {
    let installer = crate::java::cached_download(DESKTOP_RUNTIME_URL, DESKTOP_RUNTIME_SHA256)?;
    let source = paths::workspace_root().join("tools/fossai-sdk-dotnet/samples/WpfCheck");
    let out = paths::build_dir().join("avalonia/WpfCheck");
    let _ = fs::remove_dir_all(&out);
    say!("> dotnet build WpfCheck (net10.0-windows, WPF)");
    let status = std::process::Command::new("dotnet")
        .arg("build")
        .arg(&source)
        .args(["-c", "Release", "--nologo", "-v", "quiet", "-o"])
        .arg(&out)
        .status()
        .context("dotnet did not start")?;
    if !status.success() {
        bail!("dotnet build WpfCheck failed ({status})");
    }
    let proton = crate::proton::package_path();
    let (debian_name, debian_bytes) = debian()?;
    let mut files: Vec<(String, Vec<u8>)> =
        vec![(format!("var/tmp/{debian_name}"), debian_bytes), (String::from("var/tmp/wpf/windowsdesktop-runtime-win-x64.exe"), fs::read(&installer)?)];
    for name in ["WpfCheck.exe", "WpfCheck.dll", "WpfCheck.runtimeconfig.json", "WpfCheck.deps.json"] {
        files.push((format!("var/tmp/wpf/{name}"), fs::read(out.join(name)).with_context(|| format!("no {name} in {}", out.display()))?));
    }
    let mut volume = crate::statefs::StateVolume::open(disk_path)?;
    if volume.lookup_path("var/tmp/wpf")?.is_none() {
        volume.create_dir_path("var/tmp/wpf", 0o777, 0, 0)?;
    }
    files.push((format!("var/tmp/{}", crate::proton::PACKAGE_FILE), fs::read(&proton).with_context(|| format!("{}: no Proton package", proton.display()))?));
    for (target, bytes) in &files {
        volume.remove_path(target)?;
        volume.write_file_path(target, bytes, 0o644, 0, 0)?;
        say!("стенд: гостю положен /{target} ({} байт)", bytes.len());
    }
    volume.finish()
}
