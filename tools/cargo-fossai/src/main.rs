//! `cargo fossai` - the developer tool of the FossAi SDK.
//!
//! ```text
//! cargo fossai new <name> [--sdk <path>]   a new Rust project from the template
//! cargo fossai new <name> --lang cs     a new C# project (net10.0, /bin/dotnet)
//! cargo fossai build [--release] [--arch x86_64|aarch64]
//! cargo fossai pack  [--release] [--unsigned] [--key <file>] [-o <file.fpk>]
//! cargo fossai run   [--launch]            how to start FossAi and install the package
//! cargo fossai key                         the developer key (made on first use)
//! ```
//!
//! `build` does exactly what `cargo xtask build` does for the programs of the
//! system (`xtask/src/build.rs`, `build_user_programs`): same target, same
//! linker script (`crates/user-progs/user.ld`), same flags. `pack` writes the
//! `.fpk` with the same writer (`fpk::build`) and signs it with the same
//! algorithm as the release key, but with **your** key from `~/.fossai/dev-key`.
//! The keys of the system (`build/keys`) are never touched.
//!
//! A C# project (`type = "dotnet"` in `fossai.toml`) is built by the .NET SDK
//! (`dotnet build`) and packed as the assembly with its `.runtimeconfig.json`;
//! the package starts it with `/bin/dotnet` (the .NET runtime of the system).
//! Mono (`runtime = "mono"`, .NET Framework 4.x) was removed on 21.12: such a
//! program is retargeted to net10.0 or run as a Windows `.exe` through Proton.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use ed25519_dalek::{Signer, SigningKey};
use fpk::Kind;
use fpk::build::{Builder, Entry};

type Res<T> = Result<T, String>;

fn main() -> ExitCode {
    let mut args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("fossai") {
        args.remove(0);
    }
    let result = match args.first().map(String::as_str) {
        Some("new") => new(&args[1..]),
        Some("build") => build_any(&args[1..]),
        Some("pack") => pack(&args[1..]),
        Some("run") => run(&args[1..]),
        Some("key") => key().map(|_| ()),
        _ => {
            println!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("cargo fossai: {message}");
            ExitCode::FAILURE
        }
    }
}

const USAGE: &str = "cargo fossai - FossAi SDK tool

  cargo fossai new <name> [--sdk <path-to-FossAi-tree>]
  cargo fossai new <name> --lang cs
  cargo fossai build [--release] [--arch x86_64|aarch64]
  cargo fossai pack  [--release] [--unsigned] [--key <file>] [-o <file.fpk>]
  cargo fossai run   [--launch]
  cargo fossai key

The FossAi tree is found by --sdk, then $FOSSAI_ROOT, then ~/.fossai/root,
then by walking up from the project and from this tool.";

// --- the tree of FossAi --------------------------------------------------------

fn home() -> Res<PathBuf> {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or_else(|| "cannot find the home folder (USERPROFILE / HOME)".to_string())
}

fn is_tree(path: &Path) -> bool {
    path.join("crates/fossai-sdk/Cargo.toml").is_file() && path.join("crates/user-progs/user.ld").is_file()
}

fn walk_up(start: &Path) -> Option<PathBuf> {
    start.ancestors().find(|dir| is_tree(dir)).map(Path::to_path_buf)
}

fn find_root(explicit: Option<&str>, project: &Path) -> Res<PathBuf> {
    if let Some(path) = explicit {
        let path = PathBuf::from(path);
        return if is_tree(&path) { Ok(path) } else { Err(format!("{} is not a FossAi tree (no crates/fossai-sdk)", path.display())) };
    }
    if let Some(path) = env::var_os("FOSSAI_ROOT").map(PathBuf::from).filter(|p| is_tree(p)) {
        return Ok(path);
    }
    // The project remembers where it was made.
    if let Ok(text) = fs::read_to_string(project.join("fossai.toml")) {
        if let Some(path) = field(&text, "sdk").map(PathBuf::from).filter(|p| is_tree(p)) {
            return Ok(path);
        }
    }
    if let Ok(text) = fs::read_to_string(home()?.join(".fossai/root")) {
        let path = PathBuf::from(text.trim());
        if is_tree(&path) {
            return Ok(path);
        }
    }
    if let Some(path) = walk_up(&fs::canonicalize(project).unwrap_or_else(|_| project.to_path_buf())) {
        return Ok(path);
    }
    if let Some(path) = env::current_exe().ok().and_then(|exe| walk_up(&exe)) {
        return Ok(path);
    }
    Err("cannot find the FossAi tree; pass --sdk <path> or set FOSSAI_ROOT".into())
}

/// `key = "value"` of the tiny TOML of `fossai.toml`.
fn field(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if let Some((name, value)) = line.split_once('=') {
            if name.trim() == key {
                return Some(value.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

// --- new ---------------------------------------------------------------------------

fn new(args: &[String]) -> Res<()> {
    let name = args.first().filter(|a| !a.starts_with('-')).ok_or("usage: cargo fossai new <name> [--lang rust|cs] [--sdk <path>]")?;
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') || name.is_empty() {
        return Err("the name may hold only letters, digits, '-' and '_'".into());
    }
    let dir = PathBuf::from(name);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    match option(args, "--lang").unwrap_or("rust") {
        "rust" | "rs" => {}
        "cs" | "csharp" | "c#" => return new_cs(name, &dir, args),
        other => return Err(format!("unknown --lang {other} (rust or cs)")),
    }
    let root = find_root(option(args, "--sdk"), Path::new("."))?;
    let root = fs::canonicalize(&root).unwrap_or(root);
    let sdk = toml_path(&root);
    let sdk_crate = format!("{}/crates/fossai-sdk", sdk);

    fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    let put = |path: &str, text: String| fs::write(dir.join(path), text).map_err(|e| format!("{path}: {e}"));
    put(
        "Cargo.toml",
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             # The project is its own workspace (also when it lies inside another tree).\n[workspace]\n\n\
             [dependencies]\nfossai-sdk = {{ path = \"{sdk_crate}\" }}\n\n\
             [profile.dev]\nopt-level = 2\n\n\
             [profile.release]\nopt-level = \"s\"\nlto = true\ncodegen-units = 1\n"
        ),
    )?;
    put(
        "rust-toolchain.toml",
        "[toolchain]\nchannel = \"nightly\"\nprofile = \"minimal\"\ncomponents = [\"rust-src\"]\n".into(),
    )?;
    put(
        "fossai.toml",
        format!(
            "# The manifest of the package (read by `cargo fossai pack`).\n\
             name = \"{name}\"\nversion = \"0.1.0\"\nsummary = \"My first FossAi program\"\ncaption = \"{name}\"\n\
             # What the program needs: net files windows devices jit (space separated)\n\
             permissions = \"windows\"\n\
             # The binary built by `cargo fossai build`.\nbin = \"{name}\"\n\
             # The FossAi tree this project was made against.\nsdk = \"{sdk}\"\n"
        ),
    )?;
    put(".gitignore", "/target\n".into())?;
    put("src/main.rs", TEMPLATE.replace("{name}", name))?;
    println!("created {}", dir.display());
    println!("next:  cd {name}  &&  cargo fossai build  &&  cargo fossai pack --unsigned  &&  cargo fossai run");
    Ok(())
}

fn toml_path(path: &Path) -> String {
    let text = path.display().to_string();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.replace('\\', "/")
}

const TEMPLATE: &str = r#"//! {name}: a FossAi program with a window.

#![no_std]
#![no_main]

extern crate alloc;

use fossai_sdk::notify::{self, Banner};
use fossai_sdk::prelude::*;
use fossai_sdk::ui::Weight;

struct Program {
    banner: Banner,
    banner_shown: bool,
    hover: bool,
}

fn button_rect(ctx: Ctx, area: Rect) -> Rect {
    Rect::new(area.x + ctx.px(16) as i32, area.y + ctx.px(72) as i32, ctx.px(200), ctx.px(40))
}

impl App for Program {
    fn draw(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        s.fill(area, ui::window_background());
        let x = area.x + ctx.px(16) as i32;
        ui::text(ctx, s, Role::Heading, x, area.y + ctx.px(16) as i32, "Hello from {name}", ctx.palette.ink);
        ui::text(ctx, s, Role::Body, x, area.y + ctx.px(48) as i32, "Edit src/main.rs and rebuild.", ctx.palette.ink3);
        ui::button(ctx, s, button_rect(ctx, area), Weight::Primary, "Notify me", self.hover);
        self.banner.draw(ctx, s, area);
    }

    fn click(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        if !ui::hit(button_rect(ctx, area), x, y) {
            return false;
        }
        notify::notify(&mut self.banner, "{name}", "The button was pressed.");
        true
    }

    fn hover(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        let over = ui::hit(button_rect(ctx, area), x, y);
        core::mem::replace(&mut self.hover, over) != over
    }

    fn step(&mut self) -> bool {
        let visible = self.banner.is_visible();
        core::mem::replace(&mut self.banner_shown, visible) != visible
    }
}

fossai_sdk::entry!(main);

fn main() {
    app::run("{name}", "{name}", (420, 180), |_, _| Program { banner: Banner::new(), banner_shown: false, hover: false });
}
"#;

// --- build ---------------------------------------------------------------------------

fn triple(arch: &str) -> Res<&'static str> {
    match arch {
        "x86_64" => Ok("x86_64-unknown-none"),
        "aarch64" => Ok("aarch64-unknown-none"),
        other => Err(format!("unknown --arch {other} (x86_64 or aarch64)")),
    }
}

/// `cargo fossai build`: Rust (cargo) or C# (the .NET SDK), by `fossai.toml`.
fn build_any(args: &[String]) -> Res<()> {
    let project = env::current_dir().map_err(|e| e.to_string())?;
    if is_dotnet(&project) {
        return build_cs(&project, args).map(|_| ());
    }
    build(args).map(|_| ())
}

/// Build the program; returns the path of the ELF.
fn build(args: &[String]) -> Res<PathBuf> {
    let project = env::current_dir().map_err(|e| e.to_string())?;
    let release = flag(args, "--release");
    let arch = option(args, "--arch").unwrap_or("x86_64");
    let triple = triple(arch)?;
    let root = find_root(option(args, "--sdk"), &project)?;
    let script = root.join("crates/user-progs/user.ld");

    // The same flags as `xtask::build::build_user_programs`.
    let mut flags = format!(
        "-C link-arg=-T{} -C link-arg=-z -C link-arg=max-page-size=0x1000 \
         -C relocation-model=pie -C link-arg=--defsym=__freeos_pie=1 \
         -C link-arg=-e -C link-arg=__freeos_entry -C link-arg=-u -C link-arg=__freeos_entry \
         -C strip=debuginfo -Z stack-protector=strong",
        toml_path(&script)
    );
    if arch == "x86_64" {
        flags.push_str(" -C target-feature=+sse,+sse2,-soft-float --cfg curve25519_dalek_backend=\"serial\"");
    } else {
        flags.push_str(" -C link-arg=-pie");
    }

    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.arg("build").arg("--target").arg(triple);
    if release {
        cmd.arg("--release");
    }
    cmd.arg("-Zbuild-std=core,alloc,compiler_builtins")
        .arg("-Zbuild-std-features=compiler-builtins-mem")
        .arg("--message-format=json-render-diagnostics")
        .env("RUSTFLAGS", flags)
        .current_dir(&project)
        .stdout(std::process::Stdio::piped());
    println!("cargo fossai: building for {triple} ({})", if release { "release" } else { "debug" });
    let output = cmd.spawn().and_then(|child| child.wait_with_output()).map_err(|e| format!("cannot run cargo: {e}"))?;
    if !output.status.success() {
        return Err("cargo build failed".into());
    }
    // The last compiler artifact that has an executable is the program.
    let text = String::from_utf8_lossy(&output.stdout);
    let mut found = None;
    for line in text.lines() {
        if let Some(at) = line.find("\"executable\":\"") {
            let rest = &line[at + 14..];
            if let Some(end) = rest.find('"') {
                found = Some(PathBuf::from(rest[..end].replace("\\\\", "\\")));
            }
        }
    }
    let path = found.ok_or("cargo built nothing executable: is it a [[bin]] with fossai_sdk::entry!?")?;
    println!("cargo fossai: built {}", path.display());
    Ok(path)
}

// --- C# projects ---------------------------------------------------------------------
//
// .NET in FossAi (docs/sdk/README.md, "Программа на C#"): `runtime = "clr"`,
// `/bin/dotnet`, net10.0-windows with WinForms. `runtime = "mono"` (Mono,
// .NET Framework 4.x) was removed on 21.12 - see [`NO_MONO`].

/// The project is C# if `fossai.toml` says `type = "dotnet"`.
fn is_dotnet(project: &Path) -> bool {
    fs::read_to_string(project.join("fossai.toml")).ok().and_then(|text| field(&text, "type")).is_some_and(|t| t == "dotnet")
}

/// A C# identifier from a package name (`my-app` -> `my_app`, `3d` -> `_3d`).
fn identifier(name: &str) -> String {
    let mut out: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    if out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

fn new_cs(name: &str, dir: &Path, args: &[String]) -> Res<()> {
    let runtime = option(args, "--runtime").unwrap_or("clr");
    if runtime == "mono" {
        return Err(NO_MONO.into());
    }
    if runtime != "clr" {
        return Err(format!("unknown --runtime {runtime} (clr: the .NET of FossAi, /bin/dotnet)"));
    }
    let ns = identifier(name);
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let put = |path: &str, text: String| fs::write(dir.join(path), text).map_err(|e| format!("{path}: {e}"));
    let (csproj, program, bin) = (CSPROJ_CLR, PROGRAM_CLR, format!("{name}.dll"));
    put(&format!("{name}.csproj"), csproj.replace("{name}", name).replace("{ns}", &ns))?;
    put("Program.cs", program.replace("{name}", name).replace("{ns}", &ns))?;
    let mut manifest = format!(
        "# The manifest of the package (read by `cargo fossai pack`).\n\
         name = \"{name}\"\nversion = \"0.1.0\"\nsummary = \"My first FossAi program in C#\"\ncaption = \"{name}\"\n\
         # What the program needs: net files windows devices jit (space separated)\n\
         permissions = \"windows\"\n\
         # A .NET program: built by `dotnet build`, started by /bin/dotnet (runtime = \"clr\").\n\
         type = \"dotnet\"\nruntime = \"{runtime}\"\n\
         # The main assembly made by `cargo fossai build`.\nbin = \"{bin}\"\n"
    );
    if let Ok(root) = find_root(option(args, "--sdk"), Path::new(".")) {
        let root = fs::canonicalize(&root).unwrap_or(root);
        manifest.push_str(&format!("# The FossAi tree this project was made against.\nsdk = \"{}\"\n", toml_path(&root)));
    }
    put("fossai.toml", manifest)?;
    put(".gitignore", "/bin\n/obj\n/target\n".into())?;
    println!("created {} (C#, runtime {runtime})", dir.display());
    println!("next:  cd {name}  &&  cargo fossai build  &&  cargo fossai pack --unsigned  &&  cargo fossai run");
    Ok(())
}

/// A project for the own runtime. The same settings as the samples of
/// `tools/dotnet/samples`; `UseAppHost`/`GenerateDependencyFile` off: the package
/// needs only the dll and its `.runtimeconfig.json`.
const CSPROJ_CLR: &str = r#"<Project Sdk="Microsoft.NET.Sdk">

  <!-- Программа для своей среды .NET системы FossAi (/bin/dotnet).
       Поддерживается то же, что в образцах tools/dotnet/samples: net10.0-windows,
       WinForms, базовая библиотека. NuGet-пакеты и P/Invoke не поддерживаются
       (см. docs/sdk/COMPAT.md). -->
  <PropertyGroup>
    <OutputType>WinExe</OutputType>
    <TargetFramework>net10.0-windows</TargetFramework>
    <Nullable>enable</Nullable>
    <UseWindowsForms>true</UseWindowsForms>
    <ImplicitUsings>enable</ImplicitUsings>
    <AssemblyName>{name}</AssemblyName>
    <RootNamespace>{ns}</RootNamespace>
    <UseAppHost>false</UseAppHost>
    <GenerateDependencyFile>false</GenerateDependencyFile>
    <DebugType>none</DebugType>
    <SatelliteResourceLanguages>en</SatelliteResourceLanguages>
  </PropertyGroup>

</Project>
"#;

const PROGRAM_CLR: &str = r#"// {name}: a FossAi program in C# (the own .NET runtime of the system).
//
// Масштабирование выключено, размеры заданы числами: так окно одинаково
// на любом экране. Для окна сообщения - MessageBox.Show("текст").

namespace {ns};

internal static class Program
{
    [STAThread]
    private static void Main()
    {
        ApplicationConfiguration.Initialize();
        Console.WriteLine("{name}: start");
        Application.Run(new MainForm());
    }
}

internal sealed class MainForm : Form
{
    private readonly Label label;
    private readonly Button button;
    private int clicks;

    public MainForm()
    {
        AutoScaleMode = AutoScaleMode.None;
        Text = "{name}";
        ClientSize = new Size(360, 140);

        label = new Label
        {
            Text = "Hello from {name}",
            Location = new Point(16, 16),
            Size = new Size(320, 24),
        };
        button = new Button
        {
            Text = "Click me",
            Location = new Point(16, 56),
            Size = new Size(120, 32),
        };
        button.Click += OnButtonClick;
        Controls.Add(label);
        Controls.Add(button);
    }

    private void OnButtonClick(object? sender, EventArgs e)
    {
        clicks++;
        label.Text = "Clicked " + clicks + (clicks == 1 ? " time" : " times");
        Console.WriteLine("{name}: " + label.Text);
        if (clicks == 3)
        {
            MessageBox.Show("Three clicks!", "{name}");
        }
    }

    protected override void OnShown(EventArgs e)
    {
        base.OnShown(e);
        Console.WriteLine("{name}: shown");
    }
}
"#;

/// The runtimeconfig of the samples of the own runtime, for a build that made none.
const RUNTIMECONFIG_CLR: &str = r#"{
  "runtimeOptions": {
    "tfm": "net10.0",
    "frameworks": [
      {
        "name": "Microsoft.NETCore.App",
        "version": "10.0.0"
      },
      {
        "name": "Microsoft.WindowsDesktop.App",
        "version": "10.0.0"
      }
    ],
    "configProperties": {
      "System.Reflection.Metadata.MetadataUpdater.IsSupported": false,
      "System.Runtime.Serialization.EnableUnsafeBinaryFormatterSerialization": false,
      "CSWINRT_USE_WINDOWS_UI_XAML_PROJECTIONS": false
    }
  }
}
"#;

const NO_DOTNET: &str = "the .NET SDK is not installed (`dotnet` was not found in PATH). \
Install the .NET SDK 10 or newer from https://dotnet.microsoft.com/download and run the command again";

/// `runtime = "mono"` (21.12: Mono is no longer in FossAi).
const NO_MONO: &str = "runtime = \"mono\" is not supported any more: FossAi has no Mono since 21.12. \
Retarget the program to net10.0-windows (runtime = \"clr\", started by /bin/dotnet), \
or run the .NET Framework .exe as a Windows program through Proton (wine-mono in its prefix)";

/// What `build` of a C# project made.
struct CsBuild {
    /// `/bin/dotnet`.
    launcher: &'static str,
    /// The main assembly (a name in the root of the package).
    main: String,
    /// Everything the program needs next to it.
    files: Vec<Entry>,
}

fn dotnet_major() -> Res<u32> {
    let output = Command::new("dotnet").arg("--version").output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { NO_DOTNET.to_string() } else { format!("cannot run dotnet: {e}") }
    })?;
    if !output.status.success() {
        return Err(format!("`dotnet --version` failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().split('.').next().and_then(|major| major.parse().ok()).ok_or_else(|| format!("cannot read the .NET SDK version `{}`", text.trim()))
}

fn build_cs(project: &Path, args: &[String]) -> Res<CsBuild> {
    let manifest = fs::read_to_string(project.join("fossai.toml")).map_err(|e| format!("fossai.toml: {e}"))?;
    let runtime = field(&manifest, "runtime").unwrap_or_else(|| "clr".into());
    if runtime == "mono" {
        return Err(NO_MONO.into());
    }
    let bin = field(&manifest, "bin").ok_or("fossai.toml has no `bin` (the main assembly, e.g. demo.dll)")?;
    let name = bin.rsplit_once('.').map_or(bin.as_str(), |(stem, _)| stem).to_string();
    // `runtime = "coreclr"` (21.12): the real .NET (CoreCLR) of the `dotnet`
    // component - Avalonia, ASP.NET Core, NuGet packages with native code. The
    // whole build output goes into the package; the system starts it with the
    // common command `/bin/dotnet` (it hands the program to CoreCLR).
    if runtime == "coreclr" {
        return build_coreclr(project, args, &bin);
    }
    // `--from <dir>` (10.12): the assembly is already built there - by Visual
    // Studio, Rider or `dotnet build`, whose FossAiPack target calls us after
    // the build. Nothing is built again; the files are only packed.
    let from = option(args, "--from").map(PathBuf::from);
    let out = from.clone().unwrap_or_else(|| project.join("bin/fossai"));
    if from.is_none() {
        // A stale build must not slip into the package.
        let _ = fs::remove_dir_all(&out);
        fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    }
    // --arch and --release are accepted and ignored: an assembly is the same everywhere.

    let project_file = fs::read_dir(project)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "csproj"))
        .ok_or("no .csproj in the project folder")?;

    if from.is_none() {
        let major = dotnet_major()?;
        if runtime == "clr" && major < 10 {
            return Err(format!("the .NET SDK {major} is too old: the own runtime of FossAi needs a program for net10.0 (SDK 10 or newer)"));
        }
        println!("cargo fossai: dotnet build -c Release ({runtime})");
        let status = Command::new("dotnet")
            .args(["build", "-c", "Release", "--nologo", "-v", "quiet", "-o"])
            .arg(&out)
            .arg(&project_file)
            .current_dir(project)
            .status()
            .map_err(|e| format!("cannot run dotnet: {e}"))?;
        if !status.success() {
            return Err("dotnet build failed (the errors are above)".into());
        }
    }

    let main_path = out.join(&bin);
    let main_data = fs::read(&main_path).map_err(|e| format!("{}: {e} (does AssemblyName in the .csproj match `bin` of fossai.toml?)", main_path.display()))?;
    let mut files = vec![Entry { path: bin.clone(), mode: 0o644, uid: 0, gid: 0, data: main_data }];
    let config_name = format!("{name}.runtimeconfig.json");
    let config = fs::read(out.join(&config_name)).unwrap_or_else(|_| RUNTIMECONFIG_CLR.as_bytes().to_vec());
    files.push(Entry { path: config_name, mode: 0o644, uid: 0, gid: 0, data: config });
    add_siblings(&mut files, &out, &bin, &["dll"])?;
    println!("cargo fossai: built {}", main_path.display());
    Ok(CsBuild { launcher: "/bin/dotnet", main: bin, files })
}

fn add_siblings(files: &mut Vec<Entry>, dir: &Path, main: &str, extensions: &[&str]) -> Res<()> {
    let mut entries: Vec<_> = fs::read_dir(dir).map_err(|e| e.to_string())?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let file = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let wanted = path.is_file() && file != main && path.extension().is_some_and(|x| extensions.iter().any(|e| x == *e));
        if wanted && !file.ends_with(".runtimeconfig.json") {
            if !fpk::is_safe_component(&file) {
                return Err(format!("{}: the name is not allowed in a package", path.display()));
            }
            let data = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            files.push(Entry { path: file, mode: 0o644, uid: 0, gid: 0, data });
        }
    }
    Ok(())
}

/// `runtime = "coreclr"`: `dotnet publish -r linux-x64 --self-contained false`
/// (or the output given by `--from`, the build of Visual Studio / Rider), all
/// of it - assemblies, `*.deps.json`, `*.runtimeconfig.json`, the native
/// libraries of NuGet packages (`runtimes/linux-x64/native`, or next to the
/// dll after a publish), `wwwroot` and other content. Left out: symbols,
/// documentation of assemblies, Windows/macOS-only native files, the apphost.
fn build_coreclr(project: &Path, args: &[String], bin: &str) -> Res<CsBuild> {
    let from = option(args, "--from").map(PathBuf::from);
    let out = from.clone().unwrap_or_else(|| project.join("bin/fossai"));
    if from.is_none() {
        let _ = fs::remove_dir_all(&out);
        fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        let major = dotnet_major()?;
        if major < 10 {
            return Err(format!("the .NET SDK {major} is too old: the `dotnet` component of FossAi is .NET 10 (SDK 10 or newer)"));
        }
        println!("cargo fossai: dotnet publish -c Release -r linux-x64 (coreclr)");
        let status = Command::new("dotnet")
            .args(["publish", "-c", "Release", "-r", "linux-x64", "--self-contained", "false", "--nologo", "-v", "quiet", "-o"])
            .arg(&out)
            .current_dir(project)
            .status()
            .map_err(|e| format!("cannot run dotnet: {e}"))?;
        if !status.success() {
            return Err("dotnet publish failed (the errors are above)".into());
        }
    }
    if !out.join(bin).is_file() {
        return Err(format!("{}: no {bin} (does AssemblyName in the .csproj match `bin` of fossai.toml?)", out.display()));
    }
    let mut files = Vec::new();
    add_tree(&mut files, &out, &out)?;
    println!("cargo fossai: {} file(s) of {} for the real .NET (/bin/dotnet, component dotnet)", files.len(), out.display());
    Ok(CsBuild { launcher: "/bin/dotnet", main: bin.to_string(), files })
}

fn add_tree(files: &mut Vec<Entry>, root: &Path, dir: &Path) -> Res<()> {
    let mut entries: Vec<_> = fs::read_dir(dir).map_err(|e| e.to_string())?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = path.strip_prefix(root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
        if path.is_dir() {
            // Native files of other systems (`runtimes/win-x64`, `runtimes/osx`...).
            if let Some(rid) = rel.strip_prefix("runtimes/") {
                if !rid.contains('/') && !(rid == "linux-x64" || rid == "linux" || rid == "unix") {
                    continue;
                }
            }
            add_tree(files, root, &path)?;
            continue;
        }
        // Documentation of an assembly (`X.xml` next to `X.dll`) is not needed at run time.
        let doc = name.strip_suffix(".xml").is_some_and(|stem| path.with_file_name(format!("{stem}.dll")).is_file());
        let skip = doc
            || [".pdb", ".exe", ".fpk", ".dylib"].iter().any(|ext| name.ends_with(ext))
            || (!name.contains('.') && rel == name); // the Linux apphost next to the dll
        if skip {
            continue;
        }
        if rel.split('/').any(|part| !fpk::is_safe_component(part)) {
            return Err(format!("{}: the name is not allowed in a package", path.display()));
        }
        let data = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mode = if name.ends_with(".so") { 0o755 } else { 0o644 };
        files.push(Entry { path: rel, mode, uid: 0, gid: 0, data });
    }
    Ok(())
}

// --- keys --------------------------------------------------------------------------

fn key_path() -> Res<PathBuf> {
    Ok(home()?.join(".fossai").join("dev-key"))
}

fn load_key(path: &Path) -> Res<SigningKey> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bytes = unhex(text.trim()).ok_or_else(|| format!("{}: not a 64-digit hex key", path.display()))?;
    Ok(SigningKey::from_bytes(&bytes))
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The developer key: made on first use, never overwritten.
fn key() -> Res<SigningKey> {
    let path = key_path()?;
    if !path.is_file() {
        let mut seed = [0u8; 32];
        getrandom::getrandom(&mut seed).map_err(|e| format!("no entropy: {e}"))?;
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(&path, format!("{}\n", hex(&seed))).map_err(|e| format!("{}: {e}", path.display()))?;
        println!("cargo fossai: made your developer key {}", path.display());
    }
    let key = load_key(&path)?;
    let public = format!("ed25519 {}", hex(key.verifying_key().as_bytes()));
    let pub_path = path.with_extension("pub");
    let _ = fs::write(&pub_path, format!("{public} fossai-dev-key\n"));
    println!("developer key : {}", path.display());
    println!("public key    : {public}");
    println!("A system installs a package signed with this key only if that line is in its /os-keys.");
    Ok(key)
}

// --- pack --------------------------------------------------------------------------

fn pack(args: &[String]) -> Res<()> {
    let project = env::current_dir().map_err(|e| e.to_string())?;
    let manifest = fs::read_to_string(project.join("fossai.toml")).map_err(|e| format!("fossai.toml: {e} (is this a project made by `cargo fossai new`?)"))?;
    let need = |key: &str| field(&manifest, key).ok_or_else(|| format!("fossai.toml has no `{key}`"));
    let name = need("name")?;
    let version = need("version")?;
    let bin_name = need("bin")?;
    let dotnet = is_dotnet(&project);
    let permissions = field(&manifest, "permissions").unwrap_or_default();
    // A mistyped permission would be refused by `pkg` on the machine; refuse it here.
    fpk::Rights::parse(&permissions).map_err(|e| format!("permissions: {}", e.text()))?;
    if !fpk::is_safe_component(&name) {
        return Err(format!("the package name `{name}` is not allowed"));
    }

    // What goes into the package and how the system starts it.
    let (start, files) = if dotnet {
        let built = build_cs(&project, args)?;
        let start = format!("{} /opt/{name}/{}", built.launcher, built.main);
        (start, built.files)
    } else {
        let elf = build(args)?;
        let data = fs::read(&elf).map_err(|e| format!("{}: {e}", elf.display()))?;
        (format!("/opt/{name}/bin/{bin_name}"), vec![Entry { path: format!("bin/{bin_name}"), mode: 0o755, uid: 0, gid: 0, data }])
    };

    let mut builder = Builder::new(Kind::Package, &name, &version);
    for (key, from) in [("summary", "summary"), ("caption", "caption"), ("about", "about")] {
        if let Some(value) = field(&manifest, from) {
            builder.field(key, &value);
        }
    }
    if !permissions.trim().is_empty() {
        builder.field("permissions", permissions.trim());
    }
    for requirement in field(&manifest, "requires").unwrap_or_default().split_whitespace() {
        builder.requires(requirement);
    }
    // The real .NET is the `dotnet` component (21.12).
    let coreclr = dotnet && field(&manifest, "runtime").is_some_and(|r| r.trim() == "coreclr");
    if coreclr && !field(&manifest, "requires").unwrap_or_default().split_whitespace().any(|r| r == "dotnet") {
        builder.requires("dotnet");
    }
    // `start=` puts the program into the Start menu. A console program
    // (`console = true` in fossai.toml, 10.12) has no window: `terminal=yes`
    // (14.12) - Start and the desktop open a terminal tab running it.
    let console = field(&manifest, "console").is_some_and(|v| v.trim() == "true");
    builder.field("start", &start);
    if console {
        builder.field("terminal", "yes");
        println!("cargo fossai: console program - Start opens it in the Terminal: {start}");
    }
    // `desktop = true|false` in fossai.toml (14.12): an icon on the desktop;
    // by default a windowed program gets one, a console program does not.
    let desktop = field(&manifest, "desktop").map_or(!console, |v| v.trim() == "true");
    if desktop {
        builder.field("desktop", "yes");
    }
    // `icon = "icon.fimg"` (a file of the project, packed as
    // /opt/<name>/icon.fimg) or a name of the system set (`terminal`).
    let mut files = files;
    match field(&manifest, "icon").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        Some(icon) if icon.ends_with(".fimg") => {
            let path = project.join(&icon);
            let data = fs::read(&path).map_err(|e| format!("icon: {}: {e}", path.display()))?;
            files.push(Entry { path: "icon.fimg".into(), mode: 0o644, uid: 0, gid: 0, data });
            builder.field("icon", &format!("/opt/{name}/icon.fimg"));
        }
        Some(icon) => {
            builder.field("icon", &icon);
        }
        None if console => {
            builder.field("icon", "terminal");
        }
        None => {}
    }
    for entry in &files {
        builder.file(entry);
    }
    let assets = project.join("assets");
    if assets.is_dir() {
        add_dir(&mut builder, &assets, "share")?;
    }
    let mut container = builder.finish();

    if flag(args, "--unsigned") {
        println!("cargo fossai: not signed (pkg prints \"is not signed\" and installs it)");
    } else {
        let key = match option(args, "--key") {
            Some(path) => load_key(Path::new(path))?,
            None => key()?,
        };
        let digest = fpk::build::digest_of(&container);
        fpk::build::seal(&mut container, fpk::SIGNATURE_ED25519, &key.sign(&digest).to_bytes());
        println!("cargo fossai: signed with your developer key");
    }

    let out = match option(args, "-o") {
        Some(path) => PathBuf::from(path),
        None => {
            let dir = project.join("target/fossai");
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            dir.join(format!("{name}-{version}.fpk"))
        }
    };
    fs::write(&out, &container).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("cargo fossai: wrote {} ({} bytes)", out.display(), container.len());
    Ok(())
}

fn add_dir(builder: &mut Builder, dir: &Path, prefix: &str) -> Res<()> {
    let mut entries: Vec<_> = fs::read_dir(dir).map_err(|e| e.to_string())?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let inner = format!("{prefix}/{name}");
        if !fpk::is_safe_component(&name) {
            return Err(format!("{}: the name is not allowed in a package", path.display()));
        }
        if path.is_dir() {
            add_dir(builder, &path, &inner)?;
        } else {
            let data = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            builder.file(&Entry { path: inner, mode: 0o644, uid: 0, gid: 0, data });
        }
    }
    Ok(())
}

// --- run ---------------------------------------------------------------------------

fn run(args: &[String]) -> Res<()> {
    let project = env::current_dir().map_err(|e| e.to_string())?;
    // A C# project does not need the tree to print the steps.
    let root = find_root(option(args, "--sdk"), &project).or_else(|e| if is_dotnet(&project) { Ok(PathBuf::from("<FossAi>")) } else { Err(e) })?;
    let manifest = fs::read_to_string(project.join("fossai.toml")).unwrap_or_default();
    let name = field(&manifest, "name").unwrap_or_else(|| "<name>".into());
    let version = field(&manifest, "version").unwrap_or_else(|| "<version>".into());
    let fpk = format!("target/fossai/{name}-{version}.fpk");
    println!("1. Start an installed FossAi in QEMU with SSH (in the FossAi tree {}):", root.display());
    println!("       cargo xtask run --installed --ssh");
    println!("2. Copy the package in and install it (another terminal, the SSH port is 2222):");
    println!("       scp -P 2222 {fpk} roman@127.0.0.1:/tmp/");
    println!("       ssh -p 2222 roman@127.0.0.1 \"pkg install /tmp/{name}-{version}.fpk\"");
    if is_dotnet(&project) {
        println!("3. The program is in the Start menu as \"{name}\"; from the shell: the `start=` line of /var/lib/pkg/{name}.pkg");
        println!("   (run /bin/dotnet /opt/{name}/<bin>.dll).");
    } else {
        println!("3. The program is in the Start menu as \"{name}\", or run /opt/{name}/bin/<bin>.");
    }
    println!("   A package signed with your key installs only if `cargo fossai key` is in the system's /os-keys;");
    println!("   for a first try pack it with `cargo fossai pack --unsigned`.");
    if flag(args, "--launch") {
        println!("starting QEMU...");
        let status = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .args(["xtask", "run", "--installed", "--ssh"])
            .current_dir(&root)
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("cargo xtask run failed".into());
        }
    }
    Ok(())
}
