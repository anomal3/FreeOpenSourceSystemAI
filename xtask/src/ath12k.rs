//! Firmware of the Qualcomm WCN7850 Wi-Fi card (FastConnect 7800, PCI
//! `17cb:1107`, kernel driver `net::ath12k`) and the driver package
//! `wifi-ath12k` that carries it.
//!
//! The files are Qualcomm's (linux-firmware `ath12k/WCN7850/hw2.0`):
//! redistributable in binary form, unmodified, for use with a Qualcomm
//! chipset (`LICENSES/LICENSE.QualcommAtheros_ath10k`, which WHENCE names for
//! ath12k) — so they are not in the repository but fetched at a fixed
//! revision and checked by SHA-256, and the package carries the license and
//! Qualcomm's `Notice.txt` next to them.
//!
//! ```text
//!   cargo xtask ath12k-firmware   fetch into build/firmware-ath12k/<revision>
//! ```
//!
//! The image build fetches them itself when they are missing; without network
//! it says so and builds without the package (the kernel then says "no
//! firmware" when it meets the card, and `drvd` looks in the repository).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::arch::Arch;
use crate::{build, paths};

/// linux-firmware commit the files are taken from (2026-11, "ath12k:
/// WCN7850 hw2.0: update board-2.bin"; firmware WLAN.HMT.1.1.c7-00108).
pub const REVISION: &str = "13c0f7407dba912d9f29acd230e825977f28a0d6";

/// Package name and version (the version follows the firmware snapshot:
/// a newer revision is a newer package for `drvd update`).
pub const PACKAGE: &str = "wifi-ath12k";
pub const VERSION: &str = "1.0";
/// File name in `/media` and in the drivers catalogue.
pub const FILE_NAME: &str = "wifi-ath12k-1.0.fpk";
/// 8.3 name on the FAT medium (`\FREEOS\PKG\ATH12K.FPK`): the generic rule
/// would make `WIFIATH12K`, which does not fit.
pub const ESP_NAME: &str = "ATH12K";

/// The devices the package drives.
pub const DRIVES: &str = "17cb:1107";

/// (path in linux-firmware, path in the package, size, SHA-256).
const FILES: [(&str, &str, u64, &str); 5] = [
    (
        "ath12k/WCN7850/hw2.0/amss.bin",
        "lib/firmware/ath12k/WCN7850/hw2.0/amss.bin",
        6_090_816,
        "43aadfd3df887f27de74020273aee484bac6a31dd53068f91baf2a9b094d6a68",
    ),
    (
        "ath12k/WCN7850/hw2.0/m3.bin",
        "lib/firmware/ath12k/WCN7850/hw2.0/m3.bin",
        299_660,
        "0e72f44df7defc269fe92dcea25d4d409046c04b77d41c510c52879b3dfc1055",
    ),
    (
        "ath12k/WCN7850/hw2.0/board-2.bin",
        "lib/firmware/ath12k/WCN7850/hw2.0/board-2.bin",
        3_055_432,
        "1480382c72a15c07bfd49881e50260150418f40459955662921e42198ec0d3ee",
    ),
    (
        "ath12k/WCN7850/hw2.0/Notice.txt",
        "share/licenses/wifi-ath12k/Notice.txt",
        142_991,
        "515bf4c9d620a87458e4447fe01a0e9bc384d1c3e0037cc4c3d2037b1ff25525",
    ),
    (
        "LICENSES/LICENSE.QualcommAtheros_ath10k",
        "share/licenses/wifi-ath12k/LICENSE.QualcommAtheros_ath10k",
        2_713,
        "337a55102138d7baa143ee4a4c6c91693e0113fece35d380b2a12109e8c23b3f",
    ),
];

/// Board data name of Roman's card (Foxconn module `105b:e0f7` on an MSI
/// board): the fetched `board-2.bin` must know it.
const ROMANS_BOARD: &str =
    "bus=pci,vendor=17cb,device=1107,subsystem-vendor=105b,subsystem-device=e0f7,qmi-chip-id=2,qmi-board-id=255";

/// Where the fetched files live.
pub fn firmware_dir() -> PathBuf {
    paths::work_dir().join("firmware-ath12k").join(&REVISION[..12])
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = fpk::Hasher::new();
    hasher.update(bytes);
    hasher.finish().iter().map(|b| format!("{b:02x}")).collect()
}

/// Is the file there with the right size and digest?
fn good(path: &std::path::Path, size: u64, digest: &str) -> bool {
    match fs::read(path) {
        Ok(bytes) => bytes.len() as u64 == size && sha256_hex(&bytes) == digest,
        Err(_) => false,
    }
}

/// Fetch what is missing. `Ok(false)` — not fetched (no network, `curl`
/// failed): the caller builds without the package.
pub fn fetch() -> Result<bool> {
    let dir = firmware_dir();
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    for (source, _, size, digest) in FILES {
        let name = source.rsplit('/').next().unwrap_or(source);
        let target = dir.join(name);
        if good(&target, size, digest) {
            continue;
        }
        if crate::linuxfw::from_local(source, &target) && good(&target, size, digest) {
            continue;
        }
        let _ = fs::remove_file(&target);
        let url = format!(
            "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/{source}?id={REVISION}"
        );
        say!("> curl {url}");
        let status = Command::new("curl")
            .args(["--location", "--fail", "--silent", "--show-error"])
            .args(crate::linuxfw::CURL_RETRY)
            .arg("--output")
            .arg(&target)
            .arg(&url)
            .status();
        match status {
            Ok(status) if status.success() => {}
            Ok(status) => {
                say!("ath12k firmware: {name} did not download ({status}); the image goes without wifi-ath12k");
                let _ = fs::remove_file(&target);
                return Ok(false);
            }
            Err(err) => {
                say!("ath12k firmware: curl did not start ({err}); the image goes without wifi-ath12k");
                return Ok(false);
            }
        }
        if !good(&target, size, digest) {
            let got = fs::read(&target).map(|b| sha256_hex(&b)).unwrap_or_default();
            bail!("{}: SHA-256 {got}, expected {digest} (file kept for a look)", target.display());
        }
    }
    // The board data of the card this was written for must be there.
    let board = fs::read(dir.join("board-2.bin"))?;
    match ath12k::bdf::find(&board, ath12k::bdf::Kind::Board, ROMANS_BOARD) {
        Ok(data) => say!("ath12k firmware: {} ok; board data for 105b:e0f7 is {} bytes", dir.display(), data.len()),
        Err(err) => bail!("board-2.bin of {REVISION} has no '{ROMANS_BOARD}' ({err:?})"),
    }
    Ok(true)
}

/// The signed package `wifi-ath12k`, if the firmware is there (fetched now if
/// missing). x86-64 only: the kernel driver is built for PC Wi-Fi cards.
pub fn package(arch: Arch, release: bool) -> Result<Option<Vec<u8>>> {
    if arch != Arch::X86_64 {
        return Ok(None);
    }
    if !fetch()? {
        return Ok(None);
    }
    let program = build::packaged_program(arch, release, "ath12kfw")?;
    let program_bytes = fs::read(&program).with_context(|| format!("cannot read {}", program.display()))?;
    let mut pkg = Builder::new(
        Kind::Package,
        PACKAGE,
        &crate::package::revised(VERSION, &["crates/ath12k", "crates/user-progs/src/bin/ath12kfw.rs", "xtask/src/ath12k.rs"]),
    );
    pkg.field("summary", "Firmware of the Qualcomm FastConnect 7800 (WCN7850) Wi-Fi card for the kernel driver ath12k");
    pkg.field("caption", "Qualcomm Wi-Fi 7 (WCN7850)");
    pkg.field("about", "прошивка Wi-Fi Qualcomm FastConnect 7800 из linux-firmware");
    pkg.field("drives", DRIVES);
    // `drvd` starts it with `17cb:1107 <place>`; it asks the kernel to boot
    // the card with the firmware below.
    pkg.field("driver", "bin/ath12kfw");
    pkg.file(&Entry { path: String::from("bin/ath12kfw"), mode: 0o755, uid: 0, gid: 0, data: program_bytes });
    let dir = firmware_dir();
    for (source, inside, _, _) in FILES {
        let name = source.rsplit('/').next().unwrap_or(source);
        let data = fs::read(dir.join(name)).with_context(|| format!("cannot read {name}"))?;
        pkg.file(&Entry { path: String::from(inside), mode: 0o644, uid: 0, gid: 0, data });
    }
    let mut bytes = pkg.finish();
    // A driver package is signed with the release key, like `edu` (D2): `pkg`
    // and `sysupdate driver` check it.
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fit_their_places() {
        assert_eq!(FILE_NAME, format!("{PACKAGE}-{VERSION}.fpk"));
        assert!(ESP_NAME.len() <= 8);
        assert!(fpk::parse_drive(DRIVES).is_some());
        assert_eq!(FILES.iter().filter(|f| f.1.starts_with("lib/firmware/")).count(), 3);
    }
}
