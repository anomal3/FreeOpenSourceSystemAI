//! Programs of FossAi on RustXaml (22.12): «WPF on Rust» of the RustForms
//! repository (`anomal3/RustForms`, MIT-0) built for `<arch>-unknown-freeos`
//! with our std. The first one is «Программы и компоненты» (`/bin/appwiz`,
//! `ports/rustxaml/appwiz`).
//!
//! # One file for all of them
//!
//! The framework is ~3 MB of every program, and the update image (initrd)
//! lives in memory: each program is a library of the workspace
//! `ports/rustxaml` (`appwiz`, `regedit`, `taskmgr` - one line of [`APPS`]),
//! the only binary is `/bin/rxapps` (`ports/rustxaml/rxapps`, as
//! `/bin/coreutils`), and `/bin/<name>` is a stub `#!/bin/rxapps` - the
//! kernel runs `rxapps /bin/<name> <args>` (`user::native_interpreter`),
//! `rxapps` picks the program by the stub's name.
//!
//! # Where RustForms comes from
//!
//! Not from GitHub: a local clone of RustForms (`FOSSAI_RUSTFORMS_DIR`, on
//! Roman's PC `F:\OpenSource\RustForms` by default) and the revision named in
//! `ports/rustxaml/RUSTFORMS_REV`. `git archive <rev>` of that clone is
//! unpacked into `build/rustxaml/rustforms` - the build takes exactly the
//! revision written down, not whatever is in the working tree, and needs no
//! network beyond crates.io. A new RustForms is a new line in
//! `RUSTFORMS_REV` (a commit that exists in the clone - pushed or not).
//!
//! The FossAi platform of RustXaml (windows of the desktop, input,
//! clipboard, `/bin/filedlg`, scale and theme, fonts of the system) lives in
//! RustForms itself under `target_os = "freeos"`: `rustforms-platform/src/
//! fossai.rs`, `rustxaml/src/window_fossai.rs`. Drawing is the CPU path of
//! `rustxaml-render` (tiny-skia), no wgpu and no wry.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

use crate::arch::Arch;
use crate::{cbuild, paths, ruststd, util};

/// The one program file in `/bin`.
pub const PROGRAM: &str = "rxapps";
/// The programs: libraries `ports/rustxaml/<name>`, stubs `/bin/<name>`.
pub const APPS: &[&str] = &["appwiz", "control", "filecopy", "regedit", "taskmgr", "resmon"];
/// The stubs' content.
pub const STUB: &[u8] = b"#!/bin/rxapps\n";

/// The stubs `/bin/<name>` as files to put into `/bin` (name, file).
pub fn stub_files() -> Result<Vec<(&'static str, PathBuf)>> {
    let dir = root().join("stubs");
    fs::create_dir_all(&dir)?;
    let mut out = Vec::new();
    for &app in APPS {
        let path = dir.join(app);
        if fs::read(&path).ok().as_deref() != Some(STUB) {
            fs::write(&path, STUB)?;
        }
        out.push((app, path));
    }
    Ok(out)
}

fn port() -> PathBuf {
    paths::workspace_root().join("ports/rustxaml")
}

fn root() -> PathBuf {
    paths::build_dir().join("rustxaml")
}

/// The local clone of RustForms.
pub fn rustforms_dir() -> PathBuf {
    match std::env::var_os("FOSSAI_RUSTFORMS_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(r"F:\OpenSource\RustForms"),
    }
}

/// The pinned revision: the first line of `RUSTFORMS_REV` that is not a comment.
pub fn revision() -> Result<String> {
    let path = port().join("RUSTFORMS_REV");
    let text = fs::read_to_string(&path).with_context(|| format!("нет {}", path.display()))?;
    let rev = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or("");
    if rev.len() < 7 || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("{}: ожидалась ревизия git, а не «{rev}»", path.display());
    }
    Ok(rev.to_string())
}

/// `build/rustxaml/rustforms` = `git archive <rev>` of the clone.
fn prepare() -> Result<()> {
    let rev = revision()?;
    let dest = root().join("rustforms");
    let stamp = root().join("rustforms.rev");
    if fs::read_to_string(&stamp).ok().as_deref() == Some(rev.as_str()) && dest.join("Cargo.toml").is_file() {
        return Ok(());
    }
    let clone = rustforms_dir();
    if !clone.join(".git").exists() {
        bail!("нет клона RustForms в {} (FOSSAI_RUSTFORMS_DIR)", clone.display());
    }
    let have = Command::new("git").arg("-C").arg(&clone).args(["cat-file", "-e"]).arg(format!("{rev}^{{commit}}")).status()?;
    if !have.success() {
        bail!("в {} нет ревизии {rev} (ports/rustxaml/RUSTFORMS_REV)", clone.display());
    }
    say!("снимок RustForms {rev} из {}", clone.display());
    fs::create_dir_all(root())?;
    // A junction or link here (a hand-made one while developing) goes as a
    // link: never through it into the clone.
    if let Ok(meta) = fs::symlink_metadata(&dest) {
        if meta.file_type().is_symlink() {
            fs::remove_dir(&dest).or_else(|_| fs::remove_file(&dest)).with_context(|| format!("не снялась ссылка {}", dest.display()))?;
        } else {
            fs::remove_dir_all(&dest).with_context(|| format!("не стёрся {}", dest.display()))?;
        }
    }
    fs::create_dir_all(&dest)?;
    let tar = root().join("rustforms.tar");
    let mut archive = Command::new("git");
    archive.arg("-C").arg(&clone).args(["archive", "--format=tar", "-o"]).arg(&tar).arg(&rev);
    util::run(&mut archive, "снимок RustForms (git archive)")?;
    let mut unpack = Command::new("tar");
    unpack.arg("-xf").arg(&tar).arg("-C").arg(&dest);
    util::run(&mut unpack, "распаковка снимка RustForms")?;
    let _ = fs::remove_file(&tar);
    fs::write(&stamp, &rev)?;
    Ok(())
}

/// Build `/bin/rxapps` (every program of [`APPS`]) for `arch`.
pub fn build(arch: Arch) -> Result<PathBuf> {
    // A ready binary instead of the build: measuring an old and a new program
    // on the same kernel and image (`taskmgr-idle`).
    if let Some(ready) = std::env::var_os("FOSSAI_RXAPPS_BIN").filter(|v| !v.is_empty()) {
        say!("/bin/{PROGRAM}: готовый файл {}", Path::new(&ready).display());
        return Ok(PathBuf::from(ready));
    }
    let program = PROGRAM;
    let lib = cbuild::sysroot(arch).join("lib");
    for need in ["libc.a", "libfreeos.a", "libunwind.a", "crt0.o", "freeos-cxx.ld"] {
        if !lib.join(need).is_file() {
            bail!("нет {} — собрать набор: cargo xtask toolchain, cargo xtask sdk", lib.join(need).display());
        }
    }
    let library = ruststd::prepare()?;
    prepare()?;

    let triple = format!("{}-unknown-freeos", arch.name());
    let target_dir = root().join("target");
    let out = target_dir.join(&triple).join("release").join(program);
    // The libraries of the toolchain are not tracked by cargo (as in ruststd).
    let newest_lib = ["libfreeos.a", "libc.a", "libunwind.a", "crt0.o"]
        .iter()
        .filter_map(|name| fs::metadata(lib.join(name)).and_then(|m| m.modified()).ok())
        .max();
    if let (Ok(built), Some(newest)) = (fs::metadata(&out).and_then(|m| m.modified()), newest_lib) {
        if newest > built {
            let _ = fs::remove_file(&out);
            let release = out.parent().map(Path::to_path_buf).unwrap_or_default();
            if let Ok(entries) = fs::read_dir(release.join("deps")) {
                for entry in entries.flatten() {
                    if entry.file_name().to_string_lossy().starts_with(&format!("{program}-")) {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
        }
    }

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.current_dir(port())
        .arg("build")
        .arg("-p")
        .arg(program)
        .arg("--release")
        .arg("-Zbuild-std=std,panic_abort")
        .arg("-Zjson-target-spec")
        .arg("--target")
        .arg(ruststd::target_spec(arch))
        .arg("--target-dir")
        .arg(&target_dir)
        .arg("--config")
        .arg(paths::build_dir().join("rust-std/src/patches.toml"));
    let slash = |p: &Path| p.display().to_string().replace('\\', "/");
    let lib_s = slash(&lib);
    cmd.env("RUSTFLAGS", format!("-L {lib_s} -C link-arg=-T{lib_s}/freeos-cxx.ld -C link-arg={lib_s}/crt0.o"))
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_BUILD_TARGET")
        .env_remove("CARGO_TARGET_DIR")
        .env("__CARGO_TESTS_ONLY_SRC_ROOT", &library);
    util::run(&mut cmd, &format!("/bin/{program} на RustXaml ({triple})"))?;
    if !out.is_file() {
        bail!("нет {} после сборки", out.display());
    }
    Ok(out)
}
