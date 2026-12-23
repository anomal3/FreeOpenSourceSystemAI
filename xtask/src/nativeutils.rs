//! Native shell utilities (21.12): one multi-call program `/bin/coreutils`
//! on std Rust for `<arch>-unknown-freeos` (`ports/nativeutils`), in place of
//! the Debian utilities the Linux layer ran.
//!
//! What it is made of (all MIT or MIT/Apache-2.0, see `ports/nativeutils/NOTICE`):
//! - uutils coreutils 0.13 (`uu_*`, 74 utilities), findutils (find, xargs),
//!   diffutils (diff, cmp) and sed - from crates.io;
//! - posixutils-rs awk, grep and file - from git at [`POSIXUTILS_REV`].
//!
//! The crates take the Redox branches on FreeOS: Redox is a small unix on a
//! libc of its own, as FreeOS is, and uutils keep fallbacks for it (no
//! `openat`-based traversal). So, as `ruststd` does for tokio and mio, next to
//! every `target_os = "redox"` of nix, uucore, the uutils crates and their
//! `Cargo.toml` target tables `freeos` is written. The user-side `libc` is a
//! newer one than std's (uucore wants 0.2.191+): its `freeos` module is the
//! one of `ports/rust-std/libc/freeos.rs` plus
//! `ports/nativeutils/libc-freeos-extra.rs`. What a crate needs beyond that
//! is patched below by anchor, each with its reason; C functions FreeOS's libc
//! does not have are in `ports/nativeutils/src/sys.rs`.
//!
//! Names: `/usr/lib/coreutils/bin/<name>` are stubs `#!/bin/coreutils` (FAT
//! and fpk have no links); the program takes the utility from the stub's
//! name. The kernel puts that directory into `PATH` of Linux programs before
//! `/usr/bin` and the FossAi shell looks there after `/bin`.
//!
//! Everything is prepared in `build/nativeutils` and redone when anything it
//! comes from changes (stamp).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

use crate::arch::Arch;
use crate::{cbuild, paths, ruststd, util};

/// The program in `/bin`.
pub const PROGRAM: &str = "coreutils";
/// Where the name stubs lie in the image (no leading slash).
pub const STUB_DIR: &str = "usr/lib/coreutils/bin";
/// The stubs' content: the kernel's `#!` takes them to the program.
pub const STUB: &[u8] = b"#!/bin/coreutils\n";

/// posixutils-rs (awk, grep, file): repository and pinned revision.
const POSIXUTILS_REPO: &str = "https://github.com/rustcoreutils/posixutils-rs";
const POSIXUTILS_REV: &str = "3f3ad11d0033f06164eac4ca1317652a0f9bb6e0";

/// Every utility name (`ports/nativeutils/NAMES`, also read by the program).
pub fn names() -> Vec<&'static str> {
    include_str!("../../ports/nativeutils/NAMES").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
}

fn port() -> PathBuf {
    paths::workspace_root().join("ports/nativeutils")
}

fn root() -> PathBuf {
    paths::build_dir().join("nativeutils")
}

/// Build `/bin/coreutils` for `arch`.
pub fn build(arch: Arch) -> Result<PathBuf> {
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
    let out = target_dir.join(&triple).join("release").join(PROGRAM);
    // The libraries of the toolchain are not tracked by cargo (as in ruststd).
    let newest_lib = ["libfreeos.a", "libc.a", "libunwind.a", "crt0.o"]
        .iter()
        .filter_map(|name| fs::metadata(lib.join(name)).and_then(|m| m.modified()).ok())
        .max();
    if let (Ok(built), Some(newest)) = (fs::metadata(&out).and_then(|m| m.modified()), newest_lib) {
        if newest > built {
            let _ = fs::remove_file(&out);
            // 22.12: and the package's build state (cargo's layout
            // `build/<package>/<hash>`, before it `deps/coreutils-*`) - with
            // its fingerprint fresh cargo only linked the old program back to
            // `out`, and the image kept a `/bin/coreutils` of the old libc.
            let release = out.parent().map(Path::to_path_buf).unwrap_or_default();
            let _ = fs::remove_dir_all(release.join("build").join("nativeutils"));
            if let Ok(entries) = fs::read_dir(release.join("deps")) {
                for entry in entries.flatten() {
                    if entry.file_name().to_string_lossy().starts_with(&format!("{PROGRAM}-")) {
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
        .arg("--release")
        .arg("-Zbuild-std=std,panic_abort")
        .arg("-Zjson-target-spec")
        .arg("--target")
        .arg(ruststd::target_spec(arch))
        .arg("--target-dir")
        .arg(&target_dir)
        .arg("--config")
        .arg(root().join("patches.toml"));
    let slash = |p: &Path| p.display().to_string().replace('\\', "/");
    let lib_s = slash(&lib);
    cmd.env(
        "RUSTFLAGS",
        format!("-L {lib_s} -C link-arg=-T{lib_s}/freeos-cxx.ld -C link-arg={lib_s}/crt0.o --cfg mio_unsupported_force_poll_poll"),
    )
    .env_remove("CARGO_ENCODED_RUSTFLAGS")
    .env_remove("CARGO_BUILD_TARGET")
    .env_remove("CARGO_TARGET_DIR")
    .env("__CARGO_TESTS_ONLY_SRC_ROOT", &library);
    // C of the crates (plib's musl regex) with our toolchain.
    let key = triple.replace('-', "_");
    let cc = paths::workspace_root().join("build/toolchain/bin").join(util::exe_name(&format!("{}-freeos-cc", arch.name())));
    let cc = if cc.is_file() { cc } else { crate::sdk::bin_dir().join(util::exe_name(&format!("{}-freeos-cc", arch.name()))) };
    if cc.is_file() {
        cmd.env(format!("CC_{key}"), &cc);
    }
    if let Ok(ar) = cbuild::llvm_tool("llvm-ar") {
        cmd.env(format!("AR_{key}"), ar);
    }
    util::run(&mut cmd, &format!("родные утилиты оболочки ({triple})"))?;
    if !out.is_file() {
        bail!("нет {} после сборки", out.display());
    }
    Ok(out)
}

/// The files of the image besides `/bin/coreutils`: one stub per name.
pub fn stub_files() -> Result<Vec<(String, PathBuf)>> {
    let dir = root().join("stubs");
    fs::create_dir_all(&dir)?;
    let mut out = Vec::new();
    for name in names() {
        let host = dir.join(stub_host_name(name));
        if fs::read(&host).ok().as_deref() != Some(STUB) {
            fs::write(&host, STUB)?;
        }
        out.push((format!("{STUB_DIR}/{name}"), host));
    }
    Ok(out)
}

/// `[` is no name for a file on Windows' side of the build either way; the
/// host copy is called `lbracket`, the image name stays `[`.
fn stub_host_name(name: &str) -> String {
    if name == "[" { String::from("lbracket") } else { String::from(name) }
}

// ── Preparing the sources ──────────────────────────────────────────────────

/// What the prepared sources come from.
fn stamp_text() -> Result<String> {
    let mut hasher = fpk::Hasher::new();
    let mut files = Vec::new();
    collect(&port(), &mut files)?;
    files.retain(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        name != "Cargo.lock" && !p.components().any(|c| c.as_os_str() == "target")
    });
    files.sort();
    for file in files {
        hasher.update(file.strip_prefix(port()).unwrap_or(&file).to_string_lossy().as_bytes());
        hasher.update(&fs::read(&file)?);
    }
    hasher.update(include_bytes!("nativeutils.rs"));
    hasher.update(&fs::read(paths::build_dir().join("rust-std/src.stamp")).unwrap_or_default());
    hasher.update(&fs::read(paths::workspace_root().join("ports/rust-std/libc/freeos.rs"))?);
    Ok(hasher.finish().iter().map(|b| format!("{b:02x}")).collect())
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

fn prepare() -> Result<()> {
    let stamp = root().join("src.stamp");
    let want = stamp_text()?;
    let src = root().join("src");
    if fs::read_to_string(&stamp).ok().as_deref() == Some(want.as_str()) && root().join("patches.toml").is_file() {
        return Ok(());
    }
    say!("готовлю исходники родных утилит: {}", src.display());
    if src.exists() {
        fs::remove_dir_all(&src).with_context(|| format!("не стёрся {}", src.display()))?;
    }
    fs::create_dir_all(&src)?;
    posixutils(&src.join("posixutils"))?;

    // Pristine sources of the whole graph, exactly the versions resolved.
    let vendor = root().join("vendor");
    if vendor.exists() {
        fs::remove_dir_all(&vendor)?;
    }
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .current_dir(port())
        .args(["vendor", "--versioned-dirs", "--quiet"])
        .arg(&vendor)
        .output()
        .context("не запустился cargo vendor")?;
    if !output.status.success() {
        bail!("cargo vendor: {}", String::from_utf8_lossy(&output.stderr));
    }

    let std_patches = fs::read_to_string(paths::build_dir().join("rust-std/src/patches.toml"))
        .context("нет build/rust-std/src/patches.toml (ruststd::prepare)")?;
    let std_dirs: Vec<String> = std_patches
        .lines()
        .filter_map(|l| l.split("path = \"").nth(1)?.split('"').next())
        .filter_map(|p| Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();

    let slash = |p: &Path| p.display().to_string().replace('\\', "/");
    let mut patches = String::new();
    let mut dropped: Vec<&str> = Vec::new();
    for entry in fs::read_dir(&vendor)? {
        let dir_name = entry?.file_name().to_string_lossy().into_owned();
        let Some((name, version)) = split_versioned(&dir_name) else { continue };
        let from = vendor.join(&dir_name);
        let to = src.join(&dir_name);
        let like = match name {
            "libc" if version_at_least(version, (0, 2, 190)) => {
                copy_dir(&from, &to)?;
                patch_libc(&to)?;
                None
            }
            "rustix" => {
                copy_dir(&from, &to)?;
                next_to(&to, "redox")?;
                patch_rustix(&to)?;
                // ours replaces std's (the same version would be patched twice)
                dropped.push("rustix");
                None
            }
            "getrandom" if version_at_least(version, (0, 4, 0)) && !std_dirs.contains(&dir_name) => Some("vita"),
            "nix" | "uucore" => Some("redox"),
            "findutils" | "diffutils" | "sed" => Some("redox"),
            n if n.starts_with("uu_") => Some("redox"),
            _ => continue,
        };
        if let Some(like) = like {
            copy_dir(&from, &to)?;
            if has_tag(&to, like)? {
                next_to(&to, like)?;
            }
        }
        match name {
            "uucore" => patch_uucore(&to)?,
            "findutils" => patch_findutils(&to)?,
            "diffutils" => patch_diffutils(&to)?,
            _ => {}
        }
        let key = dir_name.replace('.', "-");
        patches += &format!("{key} = {{ path = \"{}\", package = \"{name}\" }}\n", slash(&to));
    }
    let mut text: String = std_patches
        .lines()
        .filter(|l| !dropped.iter().any(|d| l.starts_with(&format!("{d} = "))))
        .map(|l| format!("{l}\n"))
        .collect();
    text += &patches;
    fs::write(root().join("patches.toml"), text)?;
    fs::write(&stamp, want)?;
    Ok(())
}

/// `uu_ls-0.13.0` -> (`uu_ls`, `0.13.0`).
fn split_versioned(dir: &str) -> Option<(&str, &str)> {
    let at = dir.char_indices().filter(|(_, c)| *c == '-').map(|(i, _)| i).find(|&i| dir[i + 1..].starts_with(|c: char| c.is_ascii_digit()))?;
    Some((&dir[..at], &dir[at + 1..]))
}

fn version_at_least(version: &str, want: (u32, u32, u32)) -> bool {
    let mut parts = version.split(['.', '-', '+']).map(|p| p.parse::<u32>().unwrap_or(0));
    let have = (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    have >= want
}

fn has_tag(dir: &Path, like: &str) -> Result<bool> {
    let tag = format!("target_os = \"{like}\"");
    let mut files = Vec::new();
    collect(dir, &mut files)?;
    for file in files.iter().filter(|f| is_source(f)) {
        if fs::read_to_string(file).unwrap_or_default().contains(&tag) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_source(path: &Path) -> bool {
    path.extension().is_some_and(|x| x == "rs") || path.file_name().is_some_and(|n| n == "Cargo.toml")
}

/// `target_os = "freeos"` next to every `target_os = "<like>"` in `.rs` files
/// and `Cargo.toml` target tables; a lone predicate (`not(T)`, `cfg(T)`,
/// `cfg_attr(T, …)`) becomes `any(T, freeos)` (as `ruststd::next_to`).
fn next_to(dir: &Path, like: &str) -> Result<usize> {
    let tag = format!("target_os = \"{like}\"");
    const MARK: &str = "\u{0}freeos-like\u{0}";
    let any = format!("any({tag}, target_os = \"freeos\")");
    let mut files = Vec::new();
    collect(dir, &mut files)?;
    let mut sites = 0;
    for file in files.into_iter().filter(|f| is_source(f)) {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let n = text.matches(&tag).count();
        if n == 0 {
            continue;
        }
        sites += n;
        let text = text
            .replace(&format!("not({tag})"), &format!("not({MARK})"))
            .replace(&format!("cfg({tag})"), &format!("cfg({MARK})"))
            .replace(&format!("cfg_attr({tag},"), &format!("cfg_attr({MARK},"))
            .replace(&tag, &format!("{tag}, target_os = \"freeos\""))
            .replace(MARK, &any);
        fs::write(&file, text)?;
    }
    // vendored crates check their files: the checksums go
    let checksum = dir.join(".cargo-checksum.json");
    if checksum.is_file() {
        fs::remove_file(checksum)?;
    }
    Ok(sites)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        return Ok(());
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let dst = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &dst)?;
        } else if entry.file_name() != ".cargo-checksum.json" {
            fs::copy(entry.path(), &dst).with_context(|| format!("не скопировался {}", entry.path().display()))?;
        }
    }
    Ok(())
}

fn edit(path: &Path, f: impl FnOnce(&str) -> Result<String>) -> Result<()> {
    let text = fs::read_to_string(path).with_context(|| format!("не читается {}", path.display()))?;
    let new = f(&text).with_context(|| path.display().to_string())?;
    fs::write(path, new)?;
    Ok(())
}

/// Replace `old` (which must be there `count` times) by `new`.
fn replace_n(path: &Path, old: &str, new: &str, count: usize) -> Result<()> {
    edit(path, |text| {
        let found = text.matches(old).count();
        if found != count {
            bail!("якорь {:?} найден {found} раз, ждали {count} — версия сменилась, сверить", old.lines().next().unwrap_or(old));
        }
        Ok(text.replace(old, new))
    })
}

fn replace(path: &Path, old: &str, new: &str) -> Result<()> {
    replace_n(path, old, new, 1)
}

/// The user-side `libc` (0.2.19x): our `freeos` module, and FreeOS kept out
/// of `src/new` (libc moved part of newlib/posix there; `freeos.rs`, written
/// against 0.2.189, carries those items itself).
fn patch_libc(libc: &Path) -> Result<()> {
    let unix = libc.join("src/unix");
    fs::create_dir_all(unix.join("freeos"))?;
    let base = fs::read_to_string(paths::workspace_root().join("ports/rust-std/libc/freeos.rs"))?;
    let extra = fs::read_to_string(port().join("libc-freeos-extra.rs"))?;
    let module = base
        // 0.2.19x renamed the macro of `safe` functions.
        .replace("safe_f! {", "f! {")
        // ioctl takes an unsigned long request (rustix, console: `.into()`).
        .replace("pub const TIOCGWINSZ: c_int", "pub const TIOCGWINSZ: c_ulong")
        .replace("pub const TIOCSWINSZ: c_int", "pub const TIOCSWINSZ: c_ulong")
        // platform-info reads `domainname`; FreeOS's C struct is shorter, the
        // field stays zero.
        .replace(
            "        pub machine: [c_char; 65],\n    }",
            "        pub machine: [c_char; 65],\n        /// Not in FreeOS's C struct: stays zero (the struct is only larger).\n        pub domainname: [c_char; 65],\n    }",
        );
    fs::write(unix.join("freeos/mod.rs"), format!("{module}\n{extra}"))?;
    let m = unix.join("mod.rs");
    replace(
        &m,
        "cfg_if! {\n    if #[cfg(target_env = \"newlib\")] {\n        mod newlib;",
        "cfg_if! {\n    if #[cfg(target_os = \"freeos\")] {\n        mod freeos;\n        pub use self::freeos::*;\n    } else if #[cfg(target_env = \"newlib\")] {\n        mod newlib;",
    )?;
    replace(
        &m,
        "    } else if #[cfg(target_env = \"newlib\")] {\n        #[link(name = \"c\")]",
        "    } else if #[cfg(target_os = \"freeos\")] {\n        #[link(name = \"freeos\")]\n        #[link(name = \"c\")]\n        #[link(name = \"m\")]\n        extern \"C\" {}\n    } else if #[cfg(target_env = \"newlib\")] {\n        #[link(name = \"c\")]",
    )?;
    for item in ["    pub struct group {", "    pub struct rusage {", "    pub struct winsize {"] {
        replace(&m, item, &format!("    #[cfg(not(target_os = \"freeos\"))]\n{item}"))?;
    }
    let new = libc.join("src/new/mod.rs");
    replace(
        &new,
        "    } else if #[cfg(target_env = \"newlib\")] {\n        mod newlib;",
        "    } else if #[cfg(target_os = \"freeos\")] {\n    } else if #[cfg(target_env = \"newlib\")] {\n        mod newlib;",
    )?;
    replace(
        &new,
        "if #[cfg(all(target_family = \"unix\", not(target_os = \"qurt\")))] {",
        "if #[cfg(all(target_family = \"unix\", not(target_os = \"qurt\"), not(target_os = \"freeos\")))] {",
    )?;
    let _ = fs::remove_file(libc.join(".cargo-checksum.json"));
    Ok(())
}

/// rustix on the Redox branches, with what `ruststd::patch_rustix` does for
/// std's copy (errno like Vita, no `O_PATH`/`O_SYMLINK`), and `ClockId` of
/// `clockid_t` = `unsigned long` (picolibc), like DragonFly's.
fn patch_rustix(dir: &Path) -> Result<()> {
    let backend = dir.join("src/backend/libc");
    edit(&backend.join("io/errno.rs"), |text| {
        if !text.contains("        target_os = \"vita\",\n") {
            bail!("нет якоря target_os = \"vita\" в errno.rs");
        }
        Ok(text.replace("        target_os = \"vita\",\n", "        target_os = \"vita\",\n        target_os = \"freeos\",\n"))
    })?;
    let types = backend.join("fs/types.rs");
    replace(
        &types,
        "            target_os = \"redox\", target_os = \"freeos\",\n        ))]\n        const PATH = bitcast!(c::O_PATH);",
        "            target_os = \"redox\",\n        ))]\n        const PATH = bitcast!(c::O_PATH);",
    )?;
    replace(
        &types,
        "#[cfg(any(apple, target_os = \"redox\", target_os = \"freeos\"))]\n        const SYMLINK = bitcast!(c::O_SYMLINK);",
        "#[cfg(any(apple, target_os = \"redox\"))]\n        const SYMLINK = bitcast!(c::O_SYMLINK);",
    )?;
    let clockid = dir.join("src/clockid.rs");
    replace(
        &clockid,
        "not(any(target_os = \"aix\", target_os = \"cygwin\", target_os = \"dragonfly\")),",
        "not(any(target_os = \"aix\", target_os = \"cygwin\", target_os = \"dragonfly\", target_os = \"freeos\")),",
    )?;
    replace(
        &clockid,
        "#[cfg_attr(any(target_os = \"cygwin\", target_os = \"dragonfly\"), repr(u64))]",
        "#[cfg_attr(any(target_os = \"cygwin\", target_os = \"dragonfly\", target_os = \"freeos\"), repr(u64))]",
    )
}

/// uucore: picolibc's `struct passwd` has neither `pw_gecos` nor `pw_passwd`;
/// rustix has no `symlinkat` on FreeOS (a symlink through std).
fn patch_uucore(dir: &Path) -> Result<()> {
    let entries = dir.join("src/lib/features/entries.rs");
    edit(&entries, |text| {
        if !text.contains("raw.pw_gecos") || !text.contains("raw.pw_passwd") {
            bail!("uucore entries.rs: нет pw_gecos/pw_passwd");
        }
        Ok(text.replace("raw.pw_gecos", "core::ptr::null::<libc::c_char>()").replace("raw.pw_passwd", "core::ptr::null::<libc::c_char>()"))
    })?;
    let fs_rs = dir.join("src/lib/features/fs.rs");
    let old = "        rustix::fs::symlinkat(target, rustix::fs::CWD, dest).map_err(Into::into)";
    if fs::read_to_string(&fs_rs)?.contains(old) {
        replace(
            &fs_rs,
            old,
            &format!("        #[cfg(target_os = \"freeos\")]\n        return std::os::unix::fs::symlink(target, dest);\n        #[cfg(not(target_os = \"freeos\"))]\n{old}"),
        )?;
    }
    Ok(())
}

/// findutils: nix has no `User`/`Group` on Redox-like systems - a lookup
/// through picolibc's `getpwnam`/`getgrnam` (`/etc/passwd`, `/etc/group`) for
/// `-user`/`-group`/`-nouser`/`-nogroup`.
fn patch_findutils(dir: &Path) -> Result<()> {
    for (file, ty, id, by_name, by_id, field, fld) in [
        ("group", "Group", "Gid", "getgrnam", "getgrgid", "gr_gid", "gid"),
        ("user", "User", "Uid", "getpwnam", "getpwuid", "pw_uid", "uid"),
    ] {
        let path = dir.join(format!("src/find/matchers/{file}.rs"));
        let shim = format!(
            "#[cfg(not(target_os = \"freeos\"))]\nuse nix::unistd::{ty};\n#[cfg(target_os = \"freeos\")]\nuse self::freeos_db::{ty};\n\
             #[cfg(target_os = \"freeos\")]\nmod freeos_db {{\n    use nix::libc;\n    use nix::unistd::{id};\n    pub struct {ty} {{\n        pub {fld}: {id},\n    }}\n\
             \x20   impl {ty} {{\n        pub fn from_name(name: &str) -> Result<Option<Self>, ()> {{\n            let name = std::ffi::CString::new(name).map_err(|_| ())?;\n\
             \x20           let entry = unsafe {{ libc::{by_name}(name.as_ptr()) }};\n            Ok((!entry.is_null()).then(|| Self {{ {fld}: {id}::from_raw(unsafe {{ (*entry).{field} }}) }}))\n        }}\n\
             \x20       #[allow(dead_code)]\n        pub fn from_{fld}(id: {id}) -> Result<Option<Self>, ()> {{\n            let entry = unsafe {{ libc::{by_id}(id.as_raw()) }};\n\
             \x20           Ok((!entry.is_null()).then(|| Self {{ {fld}: id }}))\n        }}\n    }}\n}}"
        );
        replace(&path, &format!("use nix::unistd::{ty};"), &shim)?;
    }
    // `xargs` and `find -exec`: `std::process::Command` cannot start anything
    // on FreeOS; the multi-call program's `freeos_run` (`SYS_LAUNCH`) does.
    replace(&dir.join("src/lib.rs"), "pub mod find;", &format!("pub mod find;\n{FINDUTILS_RUN}"))?;
    let xargs = dir.join("src/xargs/mod.rs");
    replace(&xargs, "ExecAction::Command(_) => match command.status() {", "ExecAction::Command(_) => match crate::freeos_status(&mut command) {")?;
    // A FreeOS launch is at most 255 bytes and 32 words, the program's full
    // path and its interpreter with them (`kernel/src/user/mod.rs` `MAX_LINE`,
    // `MAX_ARGS`): `freeos_fits` of the multi-call program knows, a limiter of
    // `xargs` asks it. The size in characters is then only the default one.
    replace(
        &xargs,
        "        Self::new(arg_max.saturating_sub(ARG_HEADROOM + env_size))",
        "        #[cfg(target_os = \"freeos\")]\n        return {\n            let _ = (arg_max, env_size);\n            Self::new(128 * 1024)\n        };\n        #[cfg(not(target_os = \"freeos\"))]\n        Self::new(arg_max.saturating_sub(ARG_HEADROOM + env_size))",
    )?;
    replace(
        &xargs,
        "    limiters.add(MaxCharsCommandSizeLimiter::new_system(&env));\n\n    let mut builder_options",
        "    limiters.add(MaxCharsCommandSizeLimiter::new_system(&env));\n    #[cfg(target_os = \"freeos\")]\n    if matches!(action, ExecAction::Command(_)) {\n        limiters.add(LaunchLimiter { args: Vec::new() });\n    }\n\n    let mut builder_options",
    )?;
    replace(&xargs, "struct LimiterCollection {", &format!("{XARGS_LAUNCH_LIMITER}\nstruct LimiterCollection {{"))?;
    let exec = dir.join("src/find/matchers/exec.rs");
    replace(
        &exec,
        "        match command.status() {\n            Ok(status) => status.success(),",
        "        match crate::freeos_status(&mut command) {\n            Ok(status) => status.success(),",
    )?;
    // `-exec ... {} +` collects files in `argmax::Command`: it takes the room
    // from `sysconf(ARG_MAX)` (none on FreeOS: not one file fitted) and starts
    // the program through std (23.12).
    edit(&exec, |text| {
        if !text.contains("argmax::Command::new(") {
            bail!("findutils exec.rs: нет argmax::Command");
        }
        Ok(text.replace("argmax::Command", "crate::batch::Command"))
    })?;
    Ok(())
}

/// `xargs`: a batch is what one `SYS_LAUNCH` takes.
const XARGS_LAUNCH_LIMITER: &str = r#"#[cfg(target_os = "freeos")]
#[derive(Clone)]
struct LaunchLimiter {
    args: Vec<String>,
}

#[cfg(target_os = "freeos")]
impl CommandSizeLimiter for LaunchLimiter {
    fn try_arg(
        &mut self,
        arg: Argument,
        cursor: LimiterCursor<'_>,
    ) -> Result<Argument, ExhaustedCommandSpace> {
        self.args.push(arg.arg.to_string_lossy().into_owned());
        if !crate::freeos_fit(&self.args) {
            self.args.pop();
            return Err(ExhaustedCommandSpace {
                arg,
                out_of_chars: true,
            });
        }
        cursor.try_next(arg).inspect_err(|_| {
            self.args.pop();
        })
    }

    fn dyn_clone(&self) -> Box<dyn CommandSizeLimiter> {
        Box::new(self.clone())
    }
}
"#;

const FINDUTILS_RUN: &str = r#"
/// Whether one launch takes the command `args` (FossAi, `freeos_fits` of
/// `ports/nativeutils/src/spawn.rs`).
#[cfg(target_os = "freeos")]
pub fn freeos_fit(args: &[String]) -> bool {
    extern "Rust" {
        fn freeos_fits(args: &[String]) -> bool;
    }
    // SAFETY: defined (`#[no_mangle]`) by the program this library is linked into.
    unsafe { freeos_fits(args) }
}

/// The command of `find -exec ... {} +` being collected.
#[cfg(not(target_os = "freeos"))]
pub mod batch {
    pub use argmax::Command;
}

#[cfg(target_os = "freeos")]
pub mod batch {
    use std::ffi::{OsStr, OsString};
    use std::io;
    use std::path::Path;
    use std::process::ExitStatus;

    pub struct Command {
        command: std::process::Command,
        args: Vec<String>,
        files: usize,
    }

    impl Command {
        pub fn new<S: AsRef<OsStr>>(program: S) -> Self {
            let name = program.as_ref().to_string_lossy().into_owned();
            Self { command: std::process::Command::new(program), args: vec![name], files: 0 }
        }

        /// The words before the files: always taken, a command too long
        /// already fails when it is started.
        pub fn try_args(&mut self, args: &[OsString]) -> io::Result<&mut Self> {
            self.args.extend(args.iter().map(|a| a.to_string_lossy().into_owned()));
            self.command.args(args);
            Ok(self)
        }

        pub fn try_arg<S: AsRef<OsStr>>(&mut self, arg: S) -> io::Result<&mut Self> {
            self.args.push(arg.as_ref().to_string_lossy().into_owned());
            if !crate::freeos_fit(&self.args) {
                self.args.pop();
                return Err(io::Error::from_raw_os_error(nix::libc::E2BIG));
            }
            self.command.arg(arg);
            self.files += 1;
            Ok(self)
        }

        pub fn current_dir<P: AsRef<Path>>(&mut self, dir: P) -> &mut Self {
            self.command.current_dir(dir);
            self
        }

        /// Without a single file (the only one did not fit) nothing is
        /// started: the program would read the terminal instead.
        pub fn status(&mut self) -> io::Result<ExitStatus> {
            use std::os::unix::process::ExitStatusExt;
            if self.files == 0 {
                return Ok(ExitStatus::from_raw(0));
            }
            crate::freeos_status(&mut self.command)
        }
    }
}

/// Run `command` and wait (FossAi): on FreeOS through `freeos_run` of the
/// multi-call program (`ports/nativeutils/src/spawn.rs`, `SYS_LAUNCH`).
#[cfg(target_os = "freeos")]
pub fn freeos_status(command: &mut std::process::Command) -> std::io::Result<std::process::ExitStatus> {
    use std::os::unix::process::ExitStatusExt;
    extern "Rust" {
        fn freeos_run(args: &[String]) -> std::io::Result<i32>;
    }
    let mut args = vec![command.get_program().to_string_lossy().into_owned()];
    args.extend(command.get_args().map(|a| a.to_string_lossy().into_owned()));
    // SAFETY: defined (`#[no_mangle]`) by the program this library is linked into.
    let code = unsafe { freeos_run(&args) }?;
    Ok(std::process::ExitStatus::from_raw((code & 0xff) << 8))
}

#[cfg(not(target_os = "freeos"))]
pub fn freeos_status(command: &mut std::process::Command) -> std::io::Result<std::process::ExitStatus> {
    command.status()
}
"#;

/// diffutils: `diff` lives only in the binary target; the multi-call program
/// takes it from the library.
fn patch_diffutils(dir: &Path) -> Result<()> {
    replace(&dir.join("src/lib.rs"), "pub mod context_diff;", "pub mod diff;\npub mod context_diff;")
}

// ── posixutils-rs: awk, grep, file ─────────────────────────────────────────

fn posixutils(dest: &Path) -> Result<()> {
    let git = root().join("gitsrc/posixutils-rs");
    if !git.join(".git").is_dir() {
        fs::create_dir_all(git.parent().unwrap_or(&git))?;
        let mut clone = Command::new("git");
        clone.args(["clone", "--quiet", "--filter=blob:none", POSIXUTILS_REPO]).arg(&git);
        util::run(&mut clone, "git clone posixutils-rs")?;
    }
    let have = Command::new("git").arg("-C").arg(&git).args(["rev-parse", "HEAD"]).output()?;
    if String::from_utf8_lossy(&have.stdout).trim() != POSIXUTILS_REV {
        let mut fetch = Command::new("git");
        fetch.arg("-C").arg(&git).args(["fetch", "--quiet", "origin"]);
        let _ = fetch.status();
        let mut checkout = Command::new("git");
        checkout.arg("-C").arg(&git).args(["checkout", "--quiet", "--detach", POSIXUTILS_REV]);
        util::run(&mut checkout, "git checkout posixutils-rs")?;
    }
    for dir in ["plib", "ftw", "gettext-rs", "awk", "file"] {
        copy_dir(&git.join(dir), &dest.join(dir))?;
        let tests = dest.join(dir).join("tests");
        if tests.is_dir() {
            fs::remove_dir_all(tests)?;
        }
    }
    fs::create_dir_all(dest.join("grep"))?;
    fs::copy(git.join("text/grep.rs"), dest.join("grep/grep.rs"))?;
    fs::copy(git.join("LICENSE"), dest.join("LICENSE"))?;

    let common = "edition = \"2021\"\npublish = false\nlicense = \"MIT\"\n\n[lints.rust]\nunexpected_cfgs = \"allow\"\n";
    let clap = "clap = { version = \"4\", default-features = false, features = [\"std\", \"derive\", \"help\", \"usage\", \"error-context\", \"cargo\"] }";
    let tool = format!("gettext-rs = {{ path = \"../gettext-rs\" }}\nplib = {{ path = \"../plib\" }}\n{clap}\nlibc = \"0.2\"\n");
    let manifests = [
        ("gettext-rs", format!("[package]\nname = \"gettext-rs\"\nversion = \"0.10.0\"\n{common}\n[dependencies]\nlibc = \"0.2\"\n\n[lib]\nname = \"gettextrs\"\n")),
        ("ftw", format!("[package]\nname = \"ftw\"\nversion = \"0.10.0\"\n{common}\n[dependencies]\nlibc = \"0.2\"\nerrno = \"0\"\n\n[lib]\ndoctest = false\n")),
        (
            "plib",
            format!(
                "[package]\nname = \"plib\"\nversion = \"0.10.0\"\n{common}\n[dependencies]\nlibc = \"0.2\"\ngettext-rs = {{ path = \"../gettext-rs\" }}\n\
                 chrono = {{ version = \"0\", default-features = false, features = [\"clock\"] }}\n{clap}\nftw = {{ path = \"../ftw\" }}\ncfg-if = \"1\"\nerrno = \"0\"\n\n\
                 [build-dependencies]\ncc = \"1\"\n\n[lib]\ndoctest = false\n"
            ),
        ),
        (
            "awk",
            format!(
                "[package]\nname = \"posix-awk\"\nversion = \"0.10.0\"\n{common}\n[dependencies]\n{tool}pest = {{ version = \"2\", default-features = false }}\npest_derive = \"2\"\n\
                 lexical = {{ version = \"7\", features = [\"format\"] }}\nrand = {{ version = \"0.9\", default-features = false, features = [\"small_rng\"] }}\n\n[lib]\npath = \"main.rs\"\ndoctest = false\n"
            ),
        ),
        ("grep", format!("[package]\nname = \"posix-grep\"\nversion = \"0.10.0\"\n{common}\n[dependencies]\n{tool}regex = \"1\"\n\n[lib]\npath = \"grep.rs\"\ndoctest = false\n")),
        ("file", format!("[package]\nname = \"posix-file\"\nversion = \"0.10.0\"\n{common}\n[dependencies]\n{tool}ftw = {{ path = \"../ftw\" }}\n\n[lib]\npath = \"file.rs\"\ndoctest = false\n")),
    ];
    for (dir, manifest) in manifests {
        fs::write(dest.join(dir).join("Cargo.toml"), manifest)?;
    }

    // Entry points: the tools' `fn main` become their libraries' `pub fn main`.
    replace(&dest.join("awk/main.rs"), "\nfn main() {", "\npub fn main() {")?;
    let result_main = "\nfn main() -> Result<(), Box<dyn std::error::Error>> {";
    replace(&dest.join("grep/grep.rs"), result_main, "\npub fn main() -> Result<(), Box<dyn std::error::Error>> {")?;
    replace(&dest.join("file/file.rs"), result_main, "\npub fn main() -> Result<(), Box<dyn std::error::Error>> {")?;

    // The process's arguments as the tool sees them: the multi-call
    // `coreutils` in front is dropped, egrep/fgrep are grep -E/-F.
    let plib = dest.join("plib/src");
    edit(&plib.join("lib.rs"), |text| Ok(format!("{text}{PROCESS_ARGS}")))?;
    let mut files = Vec::new();
    collect(dest, &mut files)?;
    for file in files.into_iter().filter(|f| f.extension().is_some_and(|x| x == "rs")) {
        let text = fs::read_to_string(&file)?;
        if !text.contains("std::env::args_os()") {
            continue;
        }
        let in_plib = file.starts_with(&plib);
        let with = if in_plib { "crate::process_args_os().into_iter()" } else { "plib::process_args_os().into_iter()" };
        let text = if in_plib && file.file_name().is_some_and(|n| n == "lib.rs") {
            let (head, tail) = text.split_once("pub fn process_args_os()").context("plib lib.rs")?;
            format!("{}pub fn process_args_os(){tail}", head.replace("std::env::args_os()", with))
        } else {
            text.replace("std::env::args_os()", with)
        };
        fs::write(&file, text)?;
    }

    // plib modules no tool here uses and FreeOS has no base for (utmpx,
    // passwd/group enumeration with `_r` calls, syslog, priorities, ACLs).
    edit(&plib.join("lib.rs"), |text| {
        let mut text = text.to_string();
        for m in ["group", "user", "platform", "priority", "syslog", "utmpx", "curuser", "acl", "xattr", "madefs", "tty", "projectdir", "sccsfile", "testing"] {
            text = text.replace(&format!("\npub mod {m};"), &format!("\n#[cfg(not(target_os = \"freeos\"))]\npub mod {m};"));
        }
        Ok(text)
    })?;
    replace(&plib.join("io.rs"), "crate::madefs::SEARCH_ONLY |", "libc::O_RDONLY |")?;
    // POSIX regex: musl's (vendored by plib, built by its build.rs) as on
    // Windows - picolibc has none.
    replace(
        &dest.join("plib/build.rs"),
        "if env::var(\"CARGO_CFG_TARGET_OS\").as_deref() == Ok(\"windows\") {",
        "if matches!(env::var(\"CARGO_CFG_TARGET_OS\").as_deref(), Ok(\"windows\") | Ok(\"freeos\")) {",
    )?;
    let regex = plib.join("regex.rs");
    replace(&regex, "#[cfg(unix)]\nmod ffi {", "#[cfg(all(unix, not(target_os = \"freeos\")))]\nmod ffi {")?;
    replace(&regex, "#[cfg(windows)]\nmod ffi {", "#[cfg(any(windows, target_os = \"freeos\"))]\nmod ffi {")?;
    edit(&regex, |text| Ok(text.replace("windows,", "windows, target_os = \"freeos\",")))?;
    // FreeOS's `struct stat` has `st_atim`/`st_mtim`/`st_ctim` only.
    edit(&dest.join("ftw/src/lib.rs"), |text| {
        let mut text = text.to_string();
        for w in ["a", "m", "c"] {
            text = text
                .replace(&format!("self.0.st_{w}time_nsec\n"), &format!("self.0.st_{w}tim.tv_nsec as i64\n"))
                .replace(&format!("self.0.st_{w}time\n"), &format!("self.0.st_{w}tim.tv_sec\n"));
        }
        Ok(text)
    })?;
    Ok(())
}

const PROCESS_ARGS: &str = r#"
/// The program's arguments as the utility sees them (FossAi nativeutils):
/// started through the multi-call `coreutils` (`coreutils grep ...` or a
/// name stub `#!/bin/coreutils`), the `coreutils` in front is dropped;
/// egrep and fgrep are grep -E and grep -F.
pub fn process_args_os() -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let base = |a: &std::ffi::OsString| std::path::Path::new(a).file_name().map(|n| n.to_os_string());
    if args.first().and_then(base).as_deref() == Some(std::ffi::OsStr::new("coreutils")) && args.len() > 1 {
        args.remove(0);
    }
    let name = args.first().and_then(base);
    for (alias, flag) in [("egrep", "-E"), ("fgrep", "-F")] {
        if name.as_deref() == Some(std::ffi::OsStr::new(alias)) {
            args[0] = std::ffi::OsString::from("grep");
            args.insert(1, std::ffi::OsString::from(flag));
        }
    }
    args
}
"#;
