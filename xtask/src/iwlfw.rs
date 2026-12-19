//! Intel Wi-Fi firmware package `wifi-iwlwifi` (03.12.2026).
//!
//! The kernel driver (`kernel::net::iwlwifi`) is built in, but the cards run
//! Intel's firmware, which the host loads at every start. The files come from
//! linux-firmware — one tagged revision, every file checked by size and
//! SHA-256 against the list in `crates/iwlwifi/src/ids.rs` — and are
//! redistributable under `LICENCE.iwlwifi_firmware`, which travels in the
//! package next to them.
//!
//! The package names every PCI ID it serves in `drives`, so `drvd` installs it
//! by VID:PID like any driver package: from `/media` of the installed system
//! (the installer puts it there on every machine) or from the driver
//! catalogue of the update server. It carries no program (`firmware=iwlwifi`
//! instead of `driver=`): the files land in `/opt/wifi-iwlwifi/firmware/`,
//! where the kernel driver looks for them.
//!
//! Download: `build/firmware/iwlwifi-<tag>/` caches the files; nothing is
//! fetched again once they are there and right. `FOSSAI_WITH_IWLWIFI=0`
//! leaves the package out (a medium without it simply has no Intel Wi-Fi
//! until the catalogue delivers it).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::paths;

/// Package name; the kernel looks in `/opt/<name>/firmware`.
pub const PACKAGE: &str = "wifi-iwlwifi";

/// File name of the package (its version is the linux-firmware tag).
#[must_use]
pub fn file_name() -> String {
    format!("{PACKAGE}-{}.fpk", iwlwifi::ids::LINUX_FIRMWARE_TAG)
}

/// Where the files are cached.
#[must_use]
pub fn cache_dir() -> PathBuf {
    paths::build_dir().join("firmware").join(format!("iwlwifi-{}", iwlwifi::ids::LINUX_FIRMWARE_TAG))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = fpk::Hasher::new();
    hasher.update(bytes);
    hasher.finish().iter().map(|b| format!("{b:02x}")).collect()
}

fn good(path: &Path, file: &iwlwifi::ids::FwFile) -> bool {
    fs::read(path).is_ok_and(|bytes| bytes.len() as u64 == file.size && sha256_hex(&bytes) == file.sha256)
}

/// Bring every file of the package into the cache and check it.
pub fn fetch() -> Result<PathBuf> {
    let dir = cache_dir();
    fs::create_dir_all(&dir).with_context(|| format!("не удалось создать {}", dir.display()))?;
    let tag = iwlwifi::ids::LINUX_FIRMWARE_TAG;
    for file in iwlwifi::ids::package_files() {
        let to = dir.join(file.name);
        if good(&to, file) {
            continue;
        }
        // The licence lives in LICENSES/, the images in intel/iwlwifi/.
        let path = if file.prefix.is_empty() {
            format!("LICENSES/{}", file.name)
        } else {
            format!("{}/{}", iwlwifi::ids::LINUX_FIRMWARE_DIR, file.name)
        };
        if crate::linuxfw::from_local(&path, &to) && good(&to, file) {
            continue;
        }
        let _ = fs::remove_file(&to);
        let mirrors = [
            format!("https://gitlab.com/kernel-firmware/linux-firmware/-/raw/{tag}/{path}"),
            format!("https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/{path}?h={tag}"),
        ];
        let mut fetched = false;
        for url in &mirrors {
            say!("> curl {url}");
            let status = std::process::Command::new("curl")
                .args(["-sSfL"])
                .args(crate::linuxfw::CURL_RETRY)
                .arg("-o")
                .arg(&to)
                .arg(url)
                .status()
                .context("curl не запустился")?;
            if status.success() && good(&to, file) {
                fetched = true;
                break;
            }
            let _ = fs::remove_file(&to);
        }
        if !fetched {
            bail!(
                "{}: не скачалось или не сошлось с SHA-256 {} (linux-firmware {tag})",
                file.name,
                file.sha256
            );
        }
    }
    Ok(dir)
}

/// The `drives` field: every PCI ID whose firmware is in the package.
#[must_use]
pub fn drives() -> String {
    iwlwifi::ids::driven_models().map(|m| format!("8086:{:04x}", m.device)).collect::<Vec<_>>().join(" ")
}

/// Build the signed package from the cache.
pub fn package() -> Result<Vec<u8>> {
    let dir = fetch()?;
    let tag = iwlwifi::ids::LINUX_FIRMWARE_TAG;
    let mut builder = Builder::new(Kind::Package, PACKAGE, tag);
    builder.field("summary", "Firmware of Intel Wi-Fi cards (iwlwifi: AC 7260-9560, AX200/AX201/AX210/AX211)");
    builder.field("caption", "Прошивка Intel Wi-Fi");
    builder.field("about", "микропрограммы адаптеров Intel Wi-Fi из linux-firmware; драйвер встроен в ядро");
    builder.field("drives", &drives());
    // No program: the kernel driver takes the files (see drvd).
    builder.field("firmware", "iwlwifi");
    builder.field(
        "source",
        &format!("linux-firmware {tag} ({}) {}", iwlwifi::ids::LINUX_FIRMWARE_COMMIT, iwlwifi::ids::LINUX_FIRMWARE_DIR),
    );
    builder.field("license", "LicenseRef-LICENCE.iwlwifi_firmware (redistributable, see share/LICENCE.iwlwifi_firmware)");
    for file in iwlwifi::ids::package_files() {
        let data = fs::read(dir.join(file.name)).with_context(|| format!("не удалось прочитать {}", file.name))?;
        let path = if file.prefix.is_empty() { format!("share/{}", file.name) } else { format!("firmware/{}", file.name) };
        builder.file(&Entry { path, mode: 0o644, uid: 0, gid: 0, data });
    }
    let mut bytes = builder.finish();
    // Signed like every driver package (Д2): firmware is code the card runs
    // with access to all memory.
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(bytes)
}

/// Is the package wanted in this build (`FOSSAI_WITH_IWLWIFI`, on by default).
#[must_use]
pub fn wanted() -> bool {
    std::env::var("FOSSAI_WITH_IWLWIFI").map_or(true, |v| v != "0")
}

/// The package for a medium or the catalogue, or `None` with a warning when
/// the files cannot be had (no network on a first build).
pub fn package_if_possible() -> Result<Option<Vec<u8>>> {
    if !wanted() {
        return Ok(None);
    }
    match package() {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if std::env::var("FOSSAI_WITH_IWLWIFI").is_ok_and(|v| v == "1") => Err(err),
        Err(err) => {
            say!("предупреждение: пакет {PACKAGE} не собран ({err:#}); Intel Wi-Fi получит прошивку из каталога драйверов");
            Ok(None)
        }
    }
}

/// `cargo xtask iwlwifi`: fetch, parse every image with the driver's own
/// parser (what the kernel will see), build the package into
/// `build/packages/`.
pub fn report() -> Result<()> {
    let dir = fetch()?;
    for file in iwlwifi::ids::FIRMWARE {
        let bytes = fs::read(dir.join(file.name))?;
        let image = iwlwifi::fw::parse(&bytes).map_err(|err| anyhow::anyhow!("{}: {err}", file.name))?;
        let (lmac, umac, paging) = image.split();
        let scan = image.cmd_version(1, iwlwifi::cmd::SCAN_REQ_UMAC, 0);
        let tx = image.cmd_version(1, iwlwifi::cmd::TX_CMD, 0);
        let sta = image.cmd_version(1, iwlwifi::cmd::ADD_STA, 0);
        say!(
            "{:<36} {} API {} | sections {}+{}+{} init {} | scan v{scan} tx v{tx} add_sta v{sta} | iml {} | mld {}",
            file.name,
            image.human,
            image.api_version(),
            lmac.len(),
            umac.len(),
            paging.len(),
            image.init.len(),
            image.iml.map_or(0, <[u8]>::len),
            image.has_capa(iwlwifi::fw::capa::MLD_API_SUPPORT),
        );
        if image.api_version() != file.api {
            bail!("{}: API {} в файле, а в списке {}", file.name, image.api_version(), file.api);
        }
    }
    let bytes = package()?;
    let out = paths::build_dir().join("packages");
    fs::create_dir_all(&out)?;
    let path = out.join(file_name());
    fs::write(&path, &bytes).with_context(|| format!("не удалось записать {}", path.display()))?;
    say!("{}: {} байт, drives: {}", path.display(), bytes.len(), drives());
    Ok(())
}
