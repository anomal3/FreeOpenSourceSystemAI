//! DDK, этап 2 (21.12, решение владельца): драйверы на Rust прямо в FossAi.
//!
//! # Пакет `ddk-rust-1.0.fpk` (`/opt/ddk-rust`, сетевой компонент `ddk-rust`, нужен `ddk`)
//!
//! ```text
//!   bin/ddk-cargo        сценарий bash: cargo проекта офлайн (CARGO_HOME, target - в build/ проекта)
//!   rust/bin/rustc, cargo   официальный дистрибутив Rust (Linux x86-64, версия RUST_VERSION, SHA-256 ниже)
//!   rust/lib/            librustc_driver, libLLVM (программы слоя Linux, glibc корня Debian)
//!   rust/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld   компоновщик цели
//!   rust/lib/rustlib/x86_64-unknown-none/lib/   готовые core, alloc, compiler_builtins (rust-std)
//!   lib/fossai-driver.ld компоновочный сценарий драйвера
//!   vendor/fossai-driver-1.0.0/   крейт fossai-driver исходником - источник-каталог cargo (офлайн)
//!   share/cargo-config.toml       --config для cargo: цель, rustflags, vendor, offline
//!   share/templates/rust-{net,empty}/   шаблоны ddk new --lang rust
//!   share/licenses/      Rust (MIT/Apache-2.0, LLVM - Apache-2.0 WITH LLVM-exception), cargo, fossai-driver
//! ```
//!
//! Тулчейн - **готовый**: rustc и cargo из официального дистрибутива для
//! Linux x86-64 работают в слое Linux FossAi как есть (как clang Debian у
//! DDK этапа 1); цель - стандартная `x86_64-unknown-none` с её готовыми
//! `core`/`alloc` (компонент `rust-std`), без `-Zbuild-std` и без сети.
//! Хост-`std` (для build.rs и процедурных макросов) не едет: у драйверов их
//! нет, и это 100+ МБ. Компоновщик - `rust-lld` дистрибутива (его ждёт цель).
//!
//! Тот же путь у нас: `drivers/` (свой workspace) собирается той же версией
//! (rustup `RUST_VERSION`), теми же флагами ([`rustflags`]) и тем же
//! источником-каталогом ([`write_vendor`]) - `cargo xtask ddk-rust` сначала
//! собирает оба шаблона на машине сборки, `cargo xtask driver-pkg <имя>`
//! делает пакет драйвера из `drivers/contrib/<имя>`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::arch::Arch;
use crate::{paths, sdk, util};

/// Имя пакета и компонента.
pub const PACKAGE: &str = "ddk-rust";
/// Версия пакета.
pub const VERSION: &str = "1.0";
/// Имя файла пакета.
pub const PACKAGE_FILE: &str = "ddk-rust-1.0.fpk";
/// Название в каталоге компонентов.
pub const TITLE: &str = "Rust для драйверов (DDK)";

/// Версия Rust - закреплена, как `RUST_NIGHTLY` в CI: rustc в системе и
/// rustup на машине сборки - одна и та же.
pub const RUST_VERSION: &str = "1.98.1";
/// День выпуска (каталог `static.rust-lang.org/dist/<день>/`).
const RUST_DATE: &str = "2026-09-03";
/// Части дистрибутива: имя (без `.tar.xz`) и SHA-256 из
/// `channel-rust-1.98.1.toml` (`xz_hash`).
const DIST: [(&str, &str); 3] = [
    ("rustc-1.98.1-x86_64-unknown-linux-gnu", "e974f036b28565f37c0f3bd92ddefa809bee16c04f9dcf07b9ed96e05aaaf7c4"),
    ("cargo-1.98.1-x86_64-unknown-linux-gnu", "ea1de9f9e23107d97ee2b41a72c552f34064a593da503789218387aee59f3ba4"),
    ("rust-std-1.98.1-x86_64-unknown-none", "538b974821203304491623f76f2383882c7fda326f35839bf2faf5169f1251fd"),
];

/// Цель драйверов.
pub const TARGET: &str = "x86_64-unknown-none";
/// Где пакет в системе.
const OPT: &str = "/opt/ddk-rust";

/// `bin/ddk-cargo <проект> <аргументы cargo>`: cargo в каталоге проекта, всё
/// своё - в `build/` проекта (CARGO_HOME тоже: реестров нет, сети нет).
/// Вывод - в `build/cargo.log`, не в канал `ddk`: канал программы FossAi,
/// унаследованный процессом Linux, закрывался для читателя, когда cargo
/// заводил rustc (fork + dup2 в потомке), и сообщение об ошибке уходило в
/// EPIPE (21.12, ROADMAP); файл `ddk build` печатает сам.
/// Без `mkdir` и других потомков bash: `build/` делает `ddk`.
const DDK_CARGO: &str = "#!/bin/bash\n\
# cargo of the FossAi DDK (component ddk-rust): ddk-cargo <project> <cargo arguments>\n\
P=\"$1\"; shift\n\
cd \"$P\" || exit 2\n\
: > \"$P/build/cargo.log\"\n\
export CARGO_HOME=\"$P/build/cargo-home\"\n\
export CARGO_TARGET_DIR=\"$P/build/target\"\n\
export RUSTC=/opt/ddk-rust/rust/bin/rustc\n\
export PATH=/opt/ddk-rust/rust/bin:$PATH\n\
export CARGO_TERM_COLOR=never CARGO_TERM_PROGRESS_WHEN=never CARGO_INCREMENTAL=0\n\
exec /opt/ddk-rust/rust/bin/cargo \"$@\" --config /opt/ddk-rust/share/cargo-config.toml >>\"$P/build/cargo.log\" 2>&1\n";

/// `bin/ddk-rustc`: rustc как есть (`ddk build --rustc`, разбор неполадок cargo).
const DDK_RUSTC: &str = "#!/bin/bash\n# rustc of the FossAi DDK (component ddk-rust).\nexec /opt/ddk-rust/rust/bin/rustc \"$@\" 2>&1\n";

/// Где пакет собирается.
pub fn package_path() -> PathBuf {
    paths::build_dir().join("pkg").join(PACKAGE_FILE)
}

/// Флаги rustc драйвера: компоновочный сценарий `ld`, вход, PIE, страницы по
/// 4 КиБ, без RELRO (загрузчик ядра его не делает, а `.data` и GOT пишет
/// вход), отладочное - вон.
pub fn rustflags(ld: &str) -> Vec<String> {
    [
        format!("link-arg=-T{ld}"),
        String::from("link-arg=-z"),
        String::from("link-arg=max-page-size=0x1000"),
        String::from("link-arg=-z"),
        String::from("link-arg=norelro"),
        String::from("relocation-model=pie"),
        String::from("link-arg=-e"),
        String::from("link-arg=fossai_driver_entry"),
        String::from("link-arg=-u"),
        String::from("link-arg=fossai_driver_entry"),
        String::from("strip=debuginfo"),
    ]
    .into_iter()
    .flat_map(|flag| [String::from("-C"), flag])
    .collect()
}

fn toml_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "/").replace('"', "\\\""))
}

/// `--config` cargo: цель, флаги, источник-каталог вместо crates.io, офлайн.
pub fn cargo_config(ld: &str, vendor: &str, with_rustflags: bool) -> String {
    let mut text = String::from("# cargo --config of the FossAi DDK (ddk-rust): the target of drivers, the flags, the offline vendor directory.\n");
    text.push_str(&format!("[build]\ntarget = \"{TARGET}\"\njobs = 2\n\n"));
    if with_rustflags {
        let flags: Vec<String> = rustflags(ld).iter().map(|f| toml_string(f)).collect();
        text.push_str(&format!("[target.{TARGET}]\nrustflags = [{}]\n\n", flags.join(", ")));
    }
    text.push_str(&format!(
        "[source.crates-io]\nreplace-with = \"fossai-ddk\"\n\n[source.fossai-ddk]\ndirectory = {}\n\n[net]\noffline = true\n\n[term]\ncolor = \"never\"\n",
        toml_string(vendor)
    ));
    text
}

/// Крейт `fossai-driver` в дереве.
fn crate_dir() -> PathBuf {
    paths::workspace_root().join("drivers/fossai-driver")
}

/// Файлы крейта (относительные пути, байты): то, что едет в vendor.
fn crate_files() -> Result<Vec<(String, Vec<u8>)>> {
    let dir = crate_dir();
    let mut out = Vec::new();
    for name in ["Cargo.toml", "fossai-driver.ld", "LICENSE-MIT", "LICENSE-APACHE"] {
        out.push((name.to_string(), fs::read(dir.join(name)).with_context(|| format!("нет {}", dir.join(name).display()))?));
    }
    let mut sources: Vec<_> = fs::read_dir(dir.join("src"))?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "rs")).collect();
    sources.sort();
    for path in sources {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        out.push((format!("src/{name}"), fs::read(&path)?));
    }
    Ok(out)
}

/// Версия крейта из его `Cargo.toml`.
fn crate_version() -> Result<String> {
    let text = fs::read_to_string(crate_dir().join("Cargo.toml"))?;
    text.lines()
        .find_map(|l| l.trim().strip_prefix("version = ").map(|v| v.trim_matches('"').to_string()))
        .context("в drivers/fossai-driver/Cargo.toml нет version")
}

/// Источник-каталог cargo (`cargo vendor`): `<крейт>-<версия>/` с
/// `.cargo-checksum.json` (SHA-256 каждого файла). Пары путь-байты.
fn vendor_files() -> Result<Vec<(String, Vec<u8>)>> {
    let version = crate_version()?;
    let files = crate_files()?;
    let top = format!("fossai-driver-{version}");
    let mut sums: Vec<String> = files.iter().map(|(name, data)| format!("\"{name}\":\"{}\"", crate::debian::digest(data))).collect();
    sums.sort();
    let checksum = format!("{{\"files\":{{{}}},\"package\":null}}", sums.join(","));
    let mut out: Vec<(String, Vec<u8>)> = files.into_iter().map(|(name, data)| (format!("{top}/{name}"), data)).collect();
    out.push((format!("{top}/.cargo-checksum.json"), checksum.into_bytes()));
    Ok(out)
}

/// Положить источник-каталог в `dir` (сборка на машине сборки).
pub fn write_vendor(dir: &Path) -> Result<()> {
    let _ = fs::remove_dir_all(dir);
    for (rel, data) in vendor_files()? {
        let path = dir.join(&rel);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, data)?;
    }
    Ok(())
}

/// Шаблоны (`drivers/templates/<вид>`), файлы как есть.
fn template_files(kind: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let dir = paths::workspace_root().join("drivers/templates").join(kind);
    let mut out = Vec::new();
    let mut stack = vec![dir.clone()];
    while let Some(at) = stack.pop() {
        for entry in fs::read_dir(&at).with_context(|| format!("нет {}", at.display()))?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/");
                out.push((rel, fs::read(&path)?));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Подставить имя и карту в шаблон (то же делает `ddk new --lang rust`).
pub fn instantiate(kind: &str, name: &str, vendor: u16, device: u16, out: &Path) -> Result<()> {
    for (rel, data) in template_files(kind)? {
        let text = String::from_utf8(data).with_context(|| format!("шаблон {kind}/{rel} - не UTF-8"))?;
        let text = text
            .replace("@NAME@", name)
            .replace("@VENDOR_HEX@", &format!("{vendor:04x}"))
            .replace("@DEVICE_HEX@", &format!("{device:04x}"))
            .replace("@VENDOR@", &format!("0x{vendor:04x}"))
            .replace("@DEVICE@", &format!("0x{device:04x}"));
        let path = out.join(&rel);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, text)?;
    }
    Ok(())
}

/// cargo стабильной `RUST_VERSION` (rustup), без флагов и тулчейна дерева.
fn host_cargo(dir: &Path) -> Command {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(dir);
    for var in ["CARGO", "RUSTC", "RUSTDOC", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_TARGET_DIR", "RUSTC_WRAPPER", "CARGO_BUILD_TARGET", "CARGO_MAKEFLAGS"] {
        cmd.env_remove(var);
    }
    cmd.env("RUSTUP_TOOLCHAIN", RUST_VERSION);
    cmd
}

/// Подсказка, если у rustup нет нужной версии.
fn ensure_toolchain() -> Result<()> {
    let probe = Command::new("rustc").env("RUSTUP_TOOLCHAIN", RUST_VERSION).args(["--print", "sysroot"]).output();
    let sysroot = match probe {
        Ok(out) if out.status.success() => PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()),
        _ => bail!("нет Rust {RUST_VERSION}: rustup toolchain install {RUST_VERSION} && rustup target add {TARGET} --toolchain {RUST_VERSION}"),
    };
    if !sysroot.join("lib/rustlib").join(TARGET).is_dir() {
        bail!("у Rust {RUST_VERSION} нет цели {TARGET}: rustup target add {TARGET} --toolchain {RUST_VERSION}");
    }
    Ok(())
}

/// Собрать драйвер (`manifest`) на машине сборки так же, как `ddk build` в
/// системе: стабильный Rust, источник-каталог, флаги драйвера. Путь к бинарю.
fn host_build(manifest: &Path, package: &str, target_dir: &Path) -> Result<PathBuf> {
    ensure_toolchain()?;
    let work = paths::build_dir().join("ddk-rust");
    let vendor = work.join("vendor");
    write_vendor(&vendor)?;
    let ld = crate_dir().join("fossai-driver.ld").to_string_lossy().replace('\\', "/");
    let config = work.join("cargo-config.toml");
    fs::write(&config, cargo_config(&ld, &vendor.to_string_lossy(), false))?;
    let dir = manifest.parent().unwrap();
    let mut cmd = host_cargo(dir);
    cmd.arg("build")
        .arg("--release")
        .arg("--manifest-path")
        .arg(manifest)
        .arg("--target")
        .arg(TARGET)
        .arg("--target-dir")
        .arg(target_dir)
        .arg("--config")
        .arg(&config)
        .arg("-p")
        .arg(package);
    // RUSTFLAGS целиком (перекрывает `target.*.rustflags` .cargo/config.toml
    // дерева: там флаги ядра и `-Z` ночного Rust).
    cmd.env("CARGO_ENCODED_RUSTFLAGS", rustflags(&ld).join("\u{1f}"));
    util::run(&mut cmd, &format!("cargo build ({package}, Rust {RUST_VERSION}, {TARGET})"))?;
    let binary = target_dir.join(TARGET).join("release").join(package);
    if !binary.is_file() {
        bail!("{package}: нет {}", binary.display());
    }
    check_binary(&fs::read(&binary)?).with_context(|| format!("{}", binary.display()))?;
    Ok(binary)
}

/// Собрать отдельный проект драйвера (`manifest` со своим `[workspace]`) на
/// машине сборки - проверка присланного (`ddk-import`).
pub fn host_build_project(manifest: &Path, package: &str) -> Result<PathBuf> {
    host_build(manifest, package, &paths::build_dir().join("ddk-rust").join("import-target"))
}

/// Бинарь драйвера годится загрузчику: ELF ET_DYN x86-64, без PT_INTERP, вход в 0.
pub fn check_binary(elf: &[u8]) -> Result<()> {
    if elf.get(..4) != Some(b"\x7fELF") || elf.get(4) != Some(&2) {
        bail!("не ELF64");
    }
    let u16_at = |at: usize| u16::from_le_bytes([elf[at], elf[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes(elf[at..at + 4].try_into().unwrap());
    let u64_at = |at: usize| u64::from_le_bytes(elf[at..at + 8].try_into().unwrap());
    if u16_at(16) != 3 || u16_at(18) != 62 {
        bail!("не позиционно-независимая программа x86-64 (ET_DYN)");
    }
    let (phoff, phentsize, phnum) = (u64_at(0x20) as usize, usize::from(u16_at(0x36)), usize::from(u16_at(0x38)));
    for index in 0..phnum {
        if u32_at(phoff + index * phentsize) == 3 {
            bail!("есть PT_INTERP: собрано не для FossAi");
        }
    }
    Ok(())
}

/// Собрать оба шаблона на машине сборки (проверка перед пакетом).
pub fn check_templates() -> Result<()> {
    let work = paths::build_dir().join("ddk-rust").join("check");
    let _ = fs::remove_dir_all(&work);
    for (kind, name) in [("net", "rsnet"), ("empty", "rsempty")] {
        let dir = work.join(name);
        instantiate(kind, name, 0x8086, 0x100e, &dir)?;
        // Свой workspace на каждый: шаблон в системе - отдельный проект.
        let mut manifest = fs::read_to_string(dir.join("Cargo.toml"))?;
        manifest.push_str("\n[workspace]\n");
        fs::write(dir.join("Cargo.toml"), manifest)?;
        let binary = host_build(&dir.join("Cargo.toml"), name, &work.join("target"))?;
        say!("ddk-rust: шаблон {kind} собран - {} ({} КиБ)", binary.display(), fs::metadata(&binary)?.len() / 1024);
    }
    Ok(())
}

/// Скачать (или взять из кэша) дистрибутив, сверить SHA-256, распаковать.
fn fetch() -> Result<PathBuf> {
    let cache = sdk::root().join("thirdparty/rust-ddk");
    fs::create_dir_all(&cache)?;
    for (name, sha256) in DIST {
        let file = cache.join(format!("{name}.tar.xz"));
        if !file.is_file() || crate::debian::digest(&fs::read(&file)?) != sha256 {
            let url = format!("https://static.rust-lang.org/dist/{RUST_DATE}/{name}.tar.xz");
            say!("> curl {url}");
            let status = Command::new("curl")
                .args(["--location", "--fail", "--silent", "--show-error", "--output"])
                .arg(&file)
                .arg(&url)
                .status()
                .context("не удалось запустить curl")?;
            if !status.success() {
                bail!("не скачался {url} ({status})");
            }
            let got = crate::debian::digest(&fs::read(&file)?);
            if got != sha256 {
                bail!("хеш {name}.tar.xz не тот: приехало {got}, ожидалось {sha256}; файл оставлен: {}", file.display());
            }
            let _ = fs::remove_file(cache.join(format!("{name}.done")));
        }
        let done = cache.join(format!("{name}.done"));
        if fs::read_to_string(&done).is_ok_and(|text| text.trim() == sha256) {
            continue;
        }
        let _ = fs::remove_dir_all(cache.join(name));
        // tar хоста (bsdtar в Windows 10+, GNU tar в Linux) - xz быстрее, чем lzma-rs.
        let mut cmd = Command::new("tar");
        cmd.arg("-xJf").arg(&file).arg("-C").arg(&cache);
        util::run(&mut cmd, &format!("tar ({name})"))?;
        fs::write(&done, sha256)?;
    }
    Ok(cache)
}

/// Один файл пакета.
struct File {
    path: String,
    data: Vec<u8>,
    mode: u16,
}

/// Файлы дерева `dir` (рекурсивно) -> `prefix/...`.
fn add_tree(files: &mut Vec<File>, dir: &Path, prefix: &str, mode: impl Fn(&str) -> u16) -> Result<usize> {
    let mut count = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&at).with_context(|| format!("нет {}", at.display()))?.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let rel = path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
            files.push(File { mode: mode(&rel), path: format!("{prefix}/{rel}"), data: fs::read(&path)? });
            count += 1;
        }
    }
    Ok(count)
}

/// Тулчейн: что из дистрибутива нужно, чтобы собрать драйвер.
fn toolchain(files: &mut Vec<File>) -> Result<()> {
    let cache = fetch()?;
    let rustc = cache.join(DIST[0].0).join("rustc");
    let cargo = cache.join(DIST[1].0).join("cargo");
    let std = cache.join(DIST[2].0).join(format!("rust-std-{TARGET}"));
    files.push(File { path: String::from("rust/bin/rustc"), data: fs::read(rustc.join("bin/rustc"))?, mode: 0o755 });
    files.push(File { path: String::from("rust/bin/cargo"), data: fs::read(cargo.join("bin/cargo"))?, mode: 0o755 });
    let mut libs = 0;
    for entry in fs::read_dir(rustc.join("lib"))?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // `libLLVM-NN-rust-*.so` - сценарий компоновщика в 42 байта (INPUT(...)), не нужен.
        if entry.path().is_file() && name.contains(".so") && fs::metadata(entry.path())?.len() > 4096 {
            files.push(File { path: format!("rust/lib/{name}"), data: fs::read(entry.path())?, mode: 0o755 });
            libs += 1;
        }
    }
    if libs < 2 {
        bail!("в {} нет librustc_driver и libLLVM", rustc.join("lib").display());
    }
    let host_bin = "lib/rustlib/x86_64-unknown-linux-gnu/bin";
    files.push(File { path: format!("rust/{host_bin}/rust-lld"), data: fs::read(rustc.join(host_bin).join("rust-lld"))?, mode: 0o755 });
    let std_lib = format!("lib/rustlib/{TARGET}/lib");
    let count = add_tree(files, &std.join(&std_lib), &format!("rust/{std_lib}"), |_| 0o644)?;
    if count < 3 {
        bail!("rust-std {TARGET}: мало файлов ({count})");
    }
    // Лицензии: тексты, README, COPYRIGHT; cargo - свои.
    add_tree(files, &rustc.join("share/doc/rust"), "share/licenses/rust", |_| 0o644)?;
    add_tree(files, &cargo.join("share/doc/cargo"), "share/licenses/cargo", |_| 0o644)?;
    // Что нужно этим программам из библиотек: всё есть в корне Debian
    // (glibc, libgcc_s, zlib) - проверяется по DT_NEEDED.
    for program in ["rust/bin/rustc", "rust/bin/cargo"] {
        let data = &files.iter().find(|f| f.path == program).unwrap().data;
        for need in crate::chromium::needed(data)? {
            let known = need.starts_with("librustc_driver") || need.starts_with("libLLVM") || DEBIAN_LIBS.contains(&need.as_str());
            if !known {
                bail!("{program} просит {need}: такой библиотеки нет ни в пакете, ни в корне Debian (xtask/src/ddk_rust.rs DEBIAN_LIBS)");
            }
        }
    }
    say!("ddk-rust: Rust {RUST_VERSION} - rustc, cargo, rust-lld, {libs} библиотеки, rust-std {TARGET} ({count} файлов)");
    Ok(())
}

/// Библиотеки, которые дистрибутив Rust берёт у корня Debian (`debian-12`).
const DEBIAN_LIBS: [&str; 9] = ["libc.so.6", "libm.so.6", "libdl.so.2", "librt.so.1", "libpthread.so.0", "libgcc_s.so.1", "libz.so.1", "ld-linux-x86-64.so.2", "libutil.so.1"];

/// Собрать `ddk-rust-1.0.fpk`; путь к нему.
pub fn build(arch: Arch) -> Result<PathBuf> {
    if arch != Arch::X86_64 {
        bail!("ddk-rust есть только у x86-64: rustc - дистрибутив Linux x86-64 в слое Linux");
    }
    // Сначала - шаблоны на машине сборки: крейт и шаблоны в порядке.
    check_templates()?;
    let mut files = Vec::new();
    toolchain(&mut files)?;
    files.push(File { path: String::from("bin/ddk-cargo"), data: DDK_CARGO.as_bytes().to_vec(), mode: 0o755 });
    files.push(File { path: String::from("bin/ddk-rustc"), data: DDK_RUSTC.as_bytes().to_vec(), mode: 0o755 });
    let ld = format!("{OPT}/lib/fossai-driver.ld");
    files.push(File { path: String::from("lib/fossai-driver.ld"), data: fs::read(crate_dir().join("fossai-driver.ld"))?, mode: 0o644 });
    files.push(File { path: String::from("share/cargo-config.toml"), data: cargo_config(&ld, &format!("{OPT}/vendor"), true).into_bytes(), mode: 0o644 });
    files.push(File { path: String::from("share/rust-version"), data: format!("{RUST_VERSION}\n").into_bytes(), mode: 0o644 });
    for (rel, data) in vendor_files()? {
        files.push(File { path: format!("vendor/{rel}"), data, mode: 0o644 });
    }
    for kind in ["net", "empty"] {
        for (rel, data) in template_files(kind)? {
            files.push(File { path: format!("share/templates/rust-{kind}/{rel}"), data, mode: 0o644 });
        }
    }
    for name in ["LICENSE-MIT", "LICENSE-APACHE"] {
        files.push(File { path: format!("share/licenses/fossai-driver/{name}"), data: fs::read(crate_dir().join(name))?, mode: 0o644 });
    }
    let mut builder = Builder::new(Kind::Package, PACKAGE, VERSION);
    builder.field("summary", &format!("FossAi DDK for Rust: rustc and cargo {RUST_VERSION} (official, Linux x86-64), the target x86_64-unknown-none with prebuilt core/alloc, the crate fossai-driver; ddk new --lang rust"));
    builder.field("caption", TITLE);
    builder.field("about", "драйверы на Rust прямо в системе: ddk new --lang rust, ddk build (cargo офлайн), ddk run/test/submit");
    builder.field("permissions", "files");
    builder.requires("debian");
    builder.requires("ddk");
    let mut bytes = 0usize;
    let mut seen = std::collections::BTreeSet::new();
    for file in &files {
        if !seen.insert(file.path.clone()) {
            continue;
        }
        bytes += file.data.len();
        builder.file(&Entry { path: file.path.clone(), mode: file.mode, uid: 0, gid: 0, data: file.data.clone() });
    }
    let mut package = builder.finish();
    crate::keys::sign(&mut package, &crate::keys::release()?);
    let out = package_path();
    fs::create_dir_all(out.parent().unwrap())?;
    fs::write(&out, &package)?;
    say!("ddk-rust: {} - {} файлов, {} МиБ содержимого, пакет {} МиБ", out.display(), seen.len(), bytes >> 20, package.len() >> 20);
    Ok(out)
}

/// Новейшее время правки файлов дерева `dir`.
fn newest(dir: &Path) -> std::time::SystemTime {
    let mut best = std::time::UNIX_EPOCH;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in fs::read_dir(&at).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(time) = entry.metadata().and_then(|m| m.modified()) {
                best = best.max(time);
            }
        }
    }
    best
}

/// [`build`], если пакет старше крейта или шаблонов; иначе - собранный
/// (стенд: 484 МиБ не пересобираются на каждый сценарий).
pub fn build_cached(arch: Arch) -> Result<PathBuf> {
    let out = package_path();
    let made = fs::metadata(&out).and_then(|m| m.modified()).ok();
    let root = paths::workspace_root().join("drivers");
    let own = fs::metadata(paths::workspace_root().join("xtask/src/ddk_rust.rs")).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
    let inputs = newest(&root.join("fossai-driver")).max(newest(&root.join("templates"))).max(own);
    match made {
        Some(made) if made >= inputs => {
            say!("ddk-rust: пакет {} свежий - берётся как есть", out.display());
            Ok(out)
        }
        _ => build(arch),
    }
}

/// DDK для стенда (сценарии `ddk-*`): `ddk::build_with`; если он сейчас не
/// собирается (21.12: параллельный перевод clang/lld DDK на родной LLVM
/// требует `build/llvm-native`), - прежний `build/pkg/ddk-1.0.fpk` с
/// утилитой `ddk` этой сборки вместо старой, подписанный заново.
pub fn stand_ddk(arch: Arch, release: bool) -> Result<PathBuf> {
    let error = match crate::ddk::build_with(arch, release) {
        Ok(path) => return Ok(path),
        Err(error) => error,
    };
    let old = crate::ddk::package_path();
    let Ok(bytes) = fs::read(&old) else { return Err(error) };
    say!("ddk-rust: DDK не собрался ({error:#}); стенд берёт {} с новой утилитой ddk", old.display());
    let tool = fs::read(crate::build::packaged_program(arch, release, "ddk")?)?;
    let header = fpk::Header::parse(&bytes).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let start = header.manifest_offset() as usize;
    let manifest = fpk::Manifest::parse(&header, &bytes[start..start + header.manifest_len as usize]).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let name = manifest.name().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let version = manifest.version().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let mut builder = Builder::new(Kind::Package, name, version);
    for key in ["summary", "caption", "about", "permissions"] {
        if let Some(value) = manifest.field(key) {
            builder.field(key, value);
        }
    }
    for required in manifest.requires() {
        builder.requires(required);
    }
    let payload = header.payload_offset() as usize;
    for file in manifest.files() {
        let file = file.map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let data = if file.path == "bin/ddk" {
            tool.clone()
        } else {
            bytes[payload + file.offset as usize..payload + (file.offset + file.size) as usize].to_vec()
        };
        builder.file(&Entry { path: file.path.to_string(), mode: file.mode, uid: file.uid, gid: file.gid, data });
    }
    let mut package = builder.finish();
    crate::keys::sign(&mut package, &crate::keys::release()?);
    let out = paths::build_dir().join("ddk-rust").join("stand-ddk-1.0.fpk");
    fs::create_dir_all(out.parent().unwrap())?;
    fs::write(&out, package)?;
    Ok(out)
}

/// Пакет драйвера из `drivers/contrib/<имя>` (`cargo xtask driver-pkg`):
/// сборка тем же Rust и флагами, что `ddk build`, пакет `<имя>` с
/// `driver=bin/<имя>`, `drives` из `driver.cfg`, подпись ключом выпуска.
pub fn build_contrib(name: &str) -> Result<PathBuf> {
    let dir = paths::workspace_root().join("drivers/contrib").join(name);
    let cfg = fs::read_to_string(dir.join("driver.cfg")).with_context(|| format!("нет {}", dir.join("driver.cfg").display()))?;
    let value = |key: &str| cfg.lines().map(str::trim).find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('='))).map(str::trim).unwrap_or("").to_string();
    let pci = value("pci");
    if pci.is_empty() {
        bail!("{}: нет pci=", dir.display());
    }
    let manifest = fs::read_to_string(dir.join("Cargo.toml"))?;
    let crate_name = manifest
        .lines()
        .find_map(|l| l.trim().strip_prefix("name = ").map(|v| v.trim_matches('"').to_string()))
        .context("в Cargo.toml нет name")?;
    let version = manifest.lines().find_map(|l| l.trim().strip_prefix("version = ").map(|v| v.trim_matches('"').to_string())).unwrap_or_else(|| String::from("0.1.0"));
    let binary = host_build(&paths::workspace_root().join("drivers/Cargo.toml"), &crate_name, &paths::target_dir().join("drivers"))?;
    let package = name.replace('_', "-");
    let mut builder = Builder::new(Kind::Package, &package, &version);
    builder.field("summary", &format!("Driver {name} (Rust, fossai-driver; drivers/contrib/{name})"));
    builder.field("permissions", "devices");
    builder.field("drives", &pci);
    builder.field("driver", &format!("bin/{crate_name}"));
    builder.file(&Entry { path: format!("bin/{crate_name}"), mode: 0o755, uid: 0, gid: 0, data: fs::read(&binary)? });
    builder.file(&Entry { path: String::from("share/driver/driver.cfg"), mode: 0o644, uid: 0, gid: 0, data: cfg.into_bytes() });
    let mut bytes = builder.finish();
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    let out = paths::build_dir().join("pkg").join(format!("{package}-{version}.fpk"));
    fs::create_dir_all(out.parent().unwrap())?;
    fs::write(&out, &bytes)?;
    say!("driver-pkg: {} ({} байт; drives {pci})", out.display(), bytes.len());
    Ok(out)
}
