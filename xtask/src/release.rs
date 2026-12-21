//! `cargo xtask release-iso`: the ONE release ISO `FossAi_<ver>_<arch>_release.iso`
//! (ISO plan, stage 4; one file instead of Live + Installer since 07.12).
//!
//! Releases are ISO only; the raw `.img` stays an internal format of the test
//! harness. The command sets the release flags (Proton, OBS, VLC, Chromium,
//! Node.js, no Craft/OBSOS in the Live image), keeps Trackmania out, leaves
//! the heavy packages to the network (`components`, 21.12), builds
//! the ISO, copies them to `build/release/`, prints sizes and SHA-256 and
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
        // OBSOS: since 21.12 the shared build/linux/servo-browser-<arch> is
        // OBSOS 0.2.2 on Servo 0.9 with the calls (ports/servo/OBSOS_REV), the
        // same file the test harness packs. The old default build/obsos-webrtc-out
        // (0.1.1 on Servo 0.8) is no longer picked up; FOSSAI_OBSOS_DIR still
        // overrides it by hand.
        // Network components (21.12, the owner's decision): Proton, Wine,
        // Chromium, OBS and VLC are not on the ISO any more - the release
        // repository carries them (`cargo xtask repo -r`, `components`), the
        // installed system downloads the chosen ones. FOSSAI_ISO_EMBED_HEAVY=1
        // puts them back on the medium (an offline build); the ISO is then
        // near GitHub's limit again.
        if std::env::var("FOSSAI_ISO_EMBED_HEAVY").is_ok_and(|v| v == "1") {
            std::env::remove_var("FOSSAI_HEAVY_ONLINE");
        } else if std::env::var_os("FOSSAI_HEAVY_ONLINE").is_none() {
            std::env::set_var("FOSSAI_HEAVY_ONLINE", "1");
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
        "FOSSAI_HEAVY_ONLINE",
        "FOSSAI_ISO_EMBED_HEAVY",
    ] {
        say!("release: {key}={}", std::env::var(key).unwrap_or_else(|_| String::from("(unset)")));
    }

    let out_dir = paths::build_dir().join("release");
    fs::create_dir_all(&out_dir)?;
    let mut done: Vec<PathBuf> = Vec::new();
    // One ISO (07.12): the start window, the live system and the installer on one medium.
    let built = build::build_all(&build::BuildOptions { arch, release: true, kernel: true, initrd: true, installer: true })?;
    let iso = image::build_iso(&built, image::Kind::Release)?;
    let target = out_dir.join(iso.file_name().context("ISO without a name")?);
    // A leftover of an earlier build of the same name must not survive.
    let _ = fs::remove_file(&target);
    fs::copy(&iso, &target).with_context(|| format!("cannot copy {} to {}", iso.display(), target.display()))?;
    done.push(target);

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
    if crate::components::online() {
        say!("network components (Proton, Wine, Chromium, OBS, VLC) are NOT on the ISO:");
        say!("  cargo xtask repo -r -a {} puts components, components.sig and the .fzc files into build/repo -", arch.name());
        say!("  publish them with the index (GitHub release and the mirror)");
    }
    say!("ok: every file is below the GitHub limit; nothing was published");
    Ok(())
}
