//! `cargo xtask release-iso`: both release ISOs (Live and Installer) in one go
//! (ISO plan, stage 4).
//!
//! Releases are ISO only; the raw `.img` stays an internal format of the test
//! harness. The command sets the release flags (Proton, OBS, VLC, Chromium,
//! Node.js, no Craft/OBSOS in the Live image), keeps Trackmania out, builds
//! both ISOs, copies them to `build/release/`, prints sizes and SHA-256 and
//! FAILS when a file is too big for a GitHub release asset (2 GiB limit,
//! minus a margin). It publishes nothing.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use crate::arch::Arch;
use crate::{build, image, paths};

/// GitHub allows 2 GiB per release asset; keep 64 MiB of margin.
const LIMIT: u64 = 2 * 1024 * 1024 * 1024 - 64 * 1024 * 1024;

/// Release flags of the package set (only where the caller has not chosen).
fn release_env() {
    // SAFETY: called at the start of the command, before any thread exists.
    unsafe {
        for key in ["FOSSAI_WITH_PROTON", "FOSSAI_WITH_OBS", "FOSSAI_WITH_VLC", "FOSSAI_WITH_CHROMIUM", "FOSSAI_WITH_NODE"] {
            if std::env::var_os(key).is_none() {
                std::env::set_var(key, "1");
            }
        }
        if std::env::var_os("FOSSAI_LIVE_APPS").is_none() {
            std::env::set_var("FOSSAI_LIVE_APPS", "0");
        }
        if std::env::var_os("FOSSAI_OBSOS_DIR").is_none() {
            let dir = paths::build_dir().join("obsos-webrtc-out");
            if dir.is_dir() {
                std::env::set_var("FOSSAI_OBSOS_DIR", dir);
            }
        }
        // Trackmania is test-only: never in a release.
        std::env::remove_var("FOSSAI_WITH_TMNF");
        // A synthetic big file is a test thing too.
        std::env::remove_var("FOSSAI_ISO_BIGTEST");
    }
}

fn sha256(path: &std::path::Path) -> Result<String> {
    let mut hasher = fpk::Hasher::new();
    hasher.update(&fs::read(path).with_context(|| format!("cannot read {}", path.display()))?);
    Ok(hasher.finish().iter().map(|b| format!("{b:02x}")).collect())
}

pub fn release_iso(arch: Arch) -> Result<()> {
    release_env();
    for key in [
        "FOSSAI_WITH_PROTON",
        "FOSSAI_WITH_OBS",
        "FOSSAI_WITH_VLC",
        "FOSSAI_WITH_CHROMIUM",
        "FOSSAI_WITH_NODE",
        "FOSSAI_LIVE_APPS",
        "FOSSAI_OBSOS_DIR",
    ] {
        say!("release: {key}={}", std::env::var(key).unwrap_or_else(|_| String::from("(unset)")));
    }

    let out_dir = paths::build_dir().join("release");
    fs::create_dir_all(&out_dir)?;
    let mut done: Vec<PathBuf> = Vec::new();
    // FOSSAI_RELEASE_ONLY=installer builds just the Installer ISO (a fix touching only the installer
    // does not need the Live ISO rebuilt).
    let only_installer = std::env::var("FOSSAI_RELEASE_ONLY").is_ok_and(|value| value == "installer");
    for kind in [image::Kind::System, image::Kind::Installer] {
        if only_installer && kind == image::Kind::System {
            continue;
        }
        let built = build::build_all(&build::BuildOptions {
            arch,
            release: true,
            kernel: true,
            initrd: true,
            installer: kind == image::Kind::Installer,
        })?;
        let iso = image::build_iso(&built, kind)?;
        let target = out_dir.join(iso.file_name().context("ISO without a name")?);
        // A leftover of an earlier build of the same name must not survive.
        let _ = fs::remove_file(&target);
        fs::copy(&iso, &target).with_context(|| format!("cannot copy {} to {}", iso.display(), target.display()))?;
        done.push(target);
    }

    say!();
    say!("=== release ISOs in {} ===", out_dir.display());
    let mut sums = String::new();
    let mut too_big = Vec::new();
    for path in &done {
        let size = fs::metadata(path)?.len();
        let digest = sha256(path)?;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
        say!("{name}: {size} bytes ({:.2} GiB)", size as f64 / (1u64 << 30) as f64);
        say!("  sha256 {digest}");
        sums.push_str(&format!("{digest} *{name}\n"));
        if size >= LIMIT {
            too_big.push(format!("{name}: {size} >= {LIMIT} (GitHub: 2 GiB - 64 MiB)"));
        }
    }
    // SHA256SUMS next to the ISOs (named after the build so older sets stay).
    if let Some(first) = done.first().and_then(|p| p.file_stem()).and_then(|s| s.to_str()) {
        let version = first.split('_').nth(1).unwrap_or("0");
        fs::write(out_dir.join(format!("SHA256SUMS-{version}.txt")), &sums)?;
    }
    if !too_big.is_empty() {
        bail!("release ISO too big for a GitHub release asset:\n  {}", too_big.join("\n  "));
    }
    say!("ok: every file is below the GitHub limit; nothing was published");
    Ok(())
}
