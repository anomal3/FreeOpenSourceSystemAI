//! WinForms FossAi на CoreCLR (22.12): подменный каркас
//! `Microsoft.WindowsDesktop.App` для пакетов `dotnet` (родной CoreCLR) и
//! `dotnet-linux` (мост).
//!
//! Наш WinForms/System.Drawing (`tools/dotnet-winforms`: бывшая часть corelib
//! своей среды поверх настоящей BCL net10.0, окна - libfossai, рисование и
//! TrueType - на C#) собирается `dotnet build` хоста и кладётся в
//! `shared/Microsoft.WindowsDesktop.App/<версия>/` вместе с
//! `Microsoft.WindowsDesktop.App.runtimeconfig.json` (каркас над
//! `Microsoft.NETCore.App`) и `.deps.json` (без него hostfxr моста каркас не
//! видит). Программа `net10.0-windows` (`UseWindowsForms`), собранная обычным SDK
//! на Windows, идёт без пересборки: имена, версии 10.0.0.0 и открытые ключи
//! сборок - как у Microsoft (публичная подпись).
//!
//! Размер - около 0,3 МиБ; в простое ничего не стоит.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use crate::paths;

/// Имя каркаса.
pub const FRAMEWORK: &str = "Microsoft.WindowsDesktop.App";

/// Сборки каркаса: реализация и фасады (`[TypeForwardedTo]`).
pub const ASSEMBLIES: [&str; 3] = ["System.Windows.Forms", "System.Drawing.Common", "System.Windows.Forms.Primitives"];

/// Куда `dotnet build` кладёт сборки.
pub fn out_dir() -> PathBuf {
    paths::build_dir().join("dotnet-winforms")
}

/// Собрать сборки каркаса (`dotnet build` хоста).
pub fn build() -> Result<PathBuf> {
    let out = out_dir();
    for name in ASSEMBLIES {
        let project = paths::workspace_root().join(format!("tools/dotnet-winforms/{name}/{name}.csproj"));
        let status = std::process::Command::new("dotnet")
            .args(["build", "-c", "Release", "-nologo", "-v", "q", "-o"])
            .arg(&out)
            .arg(&project)
            .status()
            .context("не удалось запустить dotnet build (нужен .NET SDK 10 на хосте)")?;
        if !status.success() {
            bail!("{name} не собрался ({status})");
        }
    }
    Ok(out)
}

/// Файлы каркаса для пакета: (путь в пакете, данные, права).
pub fn framework_files(version: &str) -> Result<Vec<(String, Vec<u8>, u32)>> {
    let out = build()?;
    let dir = format!("shared/{FRAMEWORK}/{version}");
    let mut files = Vec::new();
    let mut runtime = String::new();
    for (index, name) in ASSEMBLIES.iter().enumerate() {
        let path = out.join(format!("{name}.dll"));
        let data = fs::read(&path).with_context(|| format!("нет {}", path.display()))?;
        files.push((format!("{dir}/{name}.dll"), data, 0o644));
        if index > 0 {
            runtime.push_str(",\n");
        }
        runtime.push_str(&format!("          \"{name}.dll\": {{ \"assemblyVersion\": \"10.0.0.0\", \"fileVersion\": \"{version}.0\" }}"));
    }
    let config = format!(
        "{{\n  \"runtimeOptions\": {{\n    \"tfm\": \"net10.0\",\n    \"rollForward\": \"LatestPatch\",\n    \"framework\": {{\n      \"name\": \"Microsoft.NETCore.App\",\n      \"version\": \"{version}\"\n    }}\n  }}\n}}\n"
    );
    let package = format!("Microsoft.WindowsDesktop.App.Runtime.linux-x64/{version}");
    let deps = format!(
        "{{\n  \"runtimeTarget\": {{ \"name\": \".NETCoreApp,Version=v10.0/linux-x64\", \"signature\": \"\" }},\n  \"compilationOptions\": {{}},\n  \"targets\": {{\n    \".NETCoreApp,Version=v10.0\": {{}},\n    \".NETCoreApp,Version=v10.0/linux-x64\": {{\n      \"{package}\": {{\n        \"runtime\": {{\n{runtime}\n        }}\n      }}\n    }}\n  }},\n  \"libraries\": {{\n    \"{package}\": {{ \"type\": \"package\", \"serviceable\": true, \"sha512\": \"\", \"path\": \"microsoft.windowsdesktop.app.runtime.linux-x64/{version}\" }}\n  }}\n}}\n"
    );
    files.push((format!("{dir}/{FRAMEWORK}.runtimeconfig.json"), config.into_bytes(), 0o644));
    files.push((format!("{dir}/{FRAMEWORK}.deps.json"), deps.into_bytes(), 0o644));
    Ok(files)
}

/// Стенд, сценарий `winforms-coreclr`: компонент `dotnet` (родной, с каркасом) и мост
/// `dotnet-linux` (тоже с каркасом) этой сборки - в `/var/tmp` гостя, корень Debian
/// (нужен мосту) - в `/media`. Программы - образцы своей среды
/// (`initrd/usr/share/dotnet/samples`, собраны SDK на Windows, без пересборки) - в `/var/tmp/wf`.
pub fn place(disk_path: &std::path::Path) -> Result<()> {
    crate::dotnet::build_runtime()?;
    crate::dotnet::build_linux()?;
    let debian = crate::debian::package_path();
    if debian.is_file() {
        let bytes = fs::read(&debian).with_context(|| format!("{}: не читается", debian.display()))?;
        crate::package::place_media_file(disk_path, crate::debian::PACKAGE_FILE, &bytes)?;
    }
    let sdkcore = build_template_program("SdkCore", None)?;
    // Тот же шаблон на FossAi.Sdk 1.0.0 (источник SDK FossAi %USERPROFILE%\.fossai\nuget):
    // такая программа остаётся у своей среды.
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
    let sdkold = build_template_program("SdkOld", Some(("1.0.0", home.join(".fossai/nuget"))))?;
    let mut volume = crate::statefs::StateVolume::open(disk_path)?;
    for (name, path) in [
        (crate::dotnet::PACKAGE_FILE, crate::dotnet::package_path()),
        (crate::dotnet::LINUX_PACKAGE_FILE, crate::dotnet::linux_package_path()),
    ] {
        let bytes = fs::read(&path).with_context(|| format!("{}: нет пакета", path.display()))?;
        let target = format!("var/tmp/{name}");
        volume.remove_path(&target)?;
        volume.write_file_path(&target, &bytes, 0o644, 0, 0)?;
        say!("стенд: гостю положен /{target} ({} байт)", bytes.len());
    }
    // Образцы WinForms своей среды (на установленной системе их нет).
    let samples = paths::workspace_root().join("initrd/usr/share/dotnet/samples");
    volume.create_dir_path("var/tmp/wf", 0o755, 1000, 1000)?;
    for name in ["winforms.dll", "winforms.runtimeconfig.json", "drawing.dll", "drawing.runtimeconfig.json"] {
        let bytes = fs::read(samples.join(name)).with_context(|| format!("нет образца {name}"))?;
        let target = format!("var/tmp/wf/{name}");
        volume.remove_path(&target)?;
        volume.write_file_path(&target, &bytes, 0o644, 0, 0)?;
    }
    for (program, dir) in [("SdkCore", &sdkcore), ("SdkOld", &sdkold)] {
        let lower = program.to_lowercase();
        volume.create_dir_path(&format!("var/tmp/wf/{lower}"), 0o755, 1000, 1000)?;
        for name in [format!("{program}.dll"), format!("{program}.runtimeconfig.json"), String::from("FossAi.Sdk.dll")] {
            let bytes = fs::read(dir.join(&name)).with_context(|| format!("нет {name}"))?;
            let target = format!("var/tmp/wf/{lower}/{name}");
            volume.remove_path(&target)?;
            volume.write_file_path(&target, &bytes, 0o644, 0, 0)?;
        }
    }
    volume.finish()
}

/// Программа `name` из шаблона `fossai-winforms` (как есть в дереве) с FossAi.Sdk
/// этого дерева (1.1.0, `dotnet pack` в `build/dotnet-winforms/nuget`, NuGet не
/// публикуется) или с `sdk` (версия и каталог-источник):
/// `build/dotnet-winforms/<name>/bin/Release`.
fn build_template_program(name: &str, sdk: Option<(&str, PathBuf)>) -> Result<PathBuf> {
    let root = paths::workspace_root();
    let nuget = out_dir().join("nuget");
    let status = std::process::Command::new("dotnet")
        .args(["pack", "-c", "Release", "-nologo", "-v", "q", "-o"])
        .arg(&nuget)
        .arg(root.join("tools/fossai-sdk-dotnet/FossAi.Sdk/FossAi.Sdk.csproj"))
        .status()
        .context("dotnet pack FossAi.Sdk")?;
    if !status.success() {
        bail!("FossAi.Sdk не упаковался ({status})");
    }
    let (version, source) = sdk.unwrap_or(("1.1.0", nuget.clone()));
    let dir = out_dir().join(name.to_lowercase());
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    for file in ["FossAiApp.csproj", "MainForm.cs", "Program.cs"] {
        let text = fs::read_to_string(root.join("tools/fossai-templates/content/winforms").join(file))?;
        let text = text.replace("FossAiApp", name).replace("Version=\"1.*\"", &format!("Version=\"{version}\""));
        // Без упаковщика: стенду нужны сборки, не `.fpk`.
        let text = text.replace("<Target Name=\"FossAiPack\" AfterTargets=\"Build\"", "<Target Name=\"FossAiPack\"");
        fs::write(dir.join(file.replace("FossAiApp", name)), text)?;
    }
    fs::write(
        dir.join("NuGet.config"),
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<configuration>\n  <packageSources>\n    <clear />\n    <add key=\"fossai-sdk\" value=\"{}\" />\n    <add key=\"nuget.org\" value=\"https://api.nuget.org/v3/index.json\" />\n  </packageSources>\n</configuration>\n",
            source.display()
        ),
    )?;
    let status = std::process::Command::new("dotnet")
        .args(["build", "-c", "Release", "-nologo", "-v", "q"])
        .arg(format!("-p:RestorePackagesPath={}", out_dir().join("nuget-cache").display()))
        .current_dir(&dir)
        .status()
        .with_context(|| format!("dotnet build {name}"))?;
    if !status.success() {
        bail!("{name} (шаблон fossai-winforms) не собрался ({status})");
    }
    Ok(dir.join("bin/Release"))
}
