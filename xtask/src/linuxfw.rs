//! Files of linux-firmware for the firmware packages (`iwlfw`, `ldnetfw`,
//! `ath12k`): a local copy first, then the network.
//!
//! The packages used to take every file from the network one by one. From a
//! GitHub runner that is several dozen requests per run, and GitLab answers
//! them with 429 (CI run 49523146623, 15.12). So:
//!
//! * `FOSSAI_LINUX_FIRMWARE_DIR=<dir>` — an unpacked linux-firmware tree (the
//!   tag's archive from cdn.kernel.org, `.github/workflows/scenarios.yml`);
//!   a file found there is copied and then checked like a downloaded one, so a
//!   tree of another tag only costs a download, never a wrong file;
//! * curl retries with growing pauses (`--retry` covers 429 and 5xx and
//!   honours `Retry-After`).
//!
//! Without the variable nothing changes: the PC fetches as before.

use std::fs;
use std::path::{Path, PathBuf};

/// The variable naming a local linux-firmware tree.
pub const ENV: &str = "FOSSAI_LINUX_FIRMWARE_DIR";

/// Retry arguments for every firmware download.
pub const CURL_RETRY: [&str; 4] = ["--retry", "6", "--retry-max-time", "180"];

/// Copy `path` (from the root of linux-firmware, e.g. `rtl_nic/rtl8168h-2.fw`)
/// from the local tree to `to`. `true` if copied; the caller checks the bytes.
pub fn from_local(path: &str, to: &Path) -> bool {
    let Some(dir) = std::env::var_os(ENV).filter(|dir| !dir.is_empty()) else {
        return false;
    };
    let from = PathBuf::from(dir).join(path);
    if !from.is_file() {
        return false;
    }
    if let Some(parent) = to.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match fs::copy(&from, to) {
        Ok(_) => {
            say!("linux-firmware: {path} from {}", from.display());
            true
        }
        Err(_) => false,
    }
}
