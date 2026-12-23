//! What can be installed besides the system itself (29.11, the wizard's
//! "Components" step).
//!
//! A component is a set of packages from the medium (`payload::PACKAGES`,
//! names as they land in `/media`) plus what they need first: Chromium,
//! Proton, OBS, VLC and Node.js stand on the Debian root (`requires debian` in
//! their manifests, `xtask/src/*.rs`). TMNF (test-only, `FOSSAI_WITH_TMNF=1`)
//! is not a component: it is not offered, but a medium that carries it still
//! has it copied (unnamed packages are). The installer copies
//! only the packages of the chosen components and writes the choice to
//! `/etc/install.cfg`; the first start of the system installs them from
//! `/media` (`pkg install <name>`, the order of `packages=`).
//!
//! A package the catalog does not name is copied as before: a medium built
//! with something new must not lose it silently.
//!
//! # Network components (21.12)
//!
//! Proton, Chromium, OBS and VLC ([`ONLINE`]) are no longer on the
//! release ISO (it hit GitHub's 2 GiB limit): the release repository carries
//! them (`components` catalogue, `osupdate::components`). A component whose
//! files are missing on the medium but are all network packages is still
//! offered; chosen, it goes to `online=` of `/etc/install.cfg` and `want=` of
//! `/etc/components.cfg`, and the installed system downloads it in the
//! background after the first-run setup (`sysupdate components`). A medium
//! that still carries the package (an older ISO, an offline build with
//! `FOSSAI_ISO_EMBED_HEAVY=1`) installs it from `/media` as before.

use alloc::string::String;
use alloc::vec::Vec;

use crate::payload::Payload;

/// One line of the "Components" step.
pub struct Component {
    /// Tag in `/etc/install.cfg` (`components=obsos,sshd,...`).
    pub id: &'static str,
    /// Package files in `/media` that belong to it.
    pub files: &'static [&'static str],
    /// Hidden parts it needs (ids of [`HIDDEN`] or of other components).
    pub needs: &'static [&'static str],
    /// Cannot be unchecked.
    pub required: bool,
    /// Checked by default.
    pub recommended: bool,
}

/// The catalog, in the order of the screen. The texts are in `lang.rs`
/// (`Wiz::components`, same order).
pub const CATALOG: [Component; 12] = [
    Component { id: "obsos", files: &["obsos.fpk"], needs: &[], required: true, recommended: true },
    Component { id: "sshd", files: &[], needs: &[], required: false, recommended: true },
    Component { id: "pdfcraft", files: &["pdfcraft.fpk"], needs: &["craftupd"], required: false, recommended: true },
    Component { id: "wordcraft", files: &["wordcraft.fpk"], needs: &["craftupd"], required: false, recommended: true },
    Component { id: "gridcraft", files: &["gridcraft.fpk"], needs: &["craftupd"], required: false, recommended: true },
    Component { id: "mailcraft", files: &["mailcraft.fpk"], needs: &["craftupd"], required: false, recommended: true },
    Component { id: "chromium", files: &["linuxweb-150.fpk"], needs: &["debian"], required: false, recommended: false },
    Component { id: "proton", files: &["proton-11.fpk"], needs: &["debian"], required: false, recommended: false },
    Component { id: "obs", files: &["obs-30.fpk"], needs: &["debian"], required: false, recommended: false },
    Component { id: "vlc", files: &["vlc-3.0.fpk"], needs: &["debian"], required: false, recommended: false },
    Component { id: "nodejs", files: &["nodejs-24.fpk"], needs: &["debian"], required: false, recommended: false },
    Component {
        id: "extras",
        files: &[
            "freedoom-0.13.fpk",
            "sopwith-2.9.0.fpk",
            "netsurf-3.11.fpk",
            "llama-0.7.0.fpk",
            "jbr-25.fpk",
            "rupor-1.9.50.fpk",
        ],
        needs: &["debian"],
        required: false,
        recommended: false,
    },
];

/// A package that may come from the network instead of the medium.
pub struct Online {
    /// Its file in `/media` (as in [`CATALOG`]).
    pub file: &'static str,
    /// The component of the catalogue `components` of the repository.
    pub id: &'static str,
    /// About how much is downloaded (the fzc container of the release),
    /// bytes - for the screen only.
    pub download: u64,
}

const MIB: u64 = 1024 * 1024;

/// The network packages (21.12), sizes of the fzc containers of 0.9.1292.
pub const ONLINE: [Online; 4] = [
    Online { file: "linuxweb-150.fpk", id: "chromium", download: 152 * MIB },
    Online { file: "proton-11.fpk", id: "proton", download: 581 * MIB },
    Online { file: "obs-30.fpk", id: "obs", download: 245 * MIB },
    Online { file: "vlc-3.0.fpk", id: "vlc", download: 92 * MIB },
];

fn online_of(file: &str) -> Option<&'static Online> {
    ONLINE.iter().find(|online| online.file == file)
}

/// A file of the component the medium lacks and the network has.
fn from_network(payload: &Payload, file: &str) -> Option<&'static Online> {
    if payload.package(file).is_some() { None } else { online_of(file) }
}

/// Parts nobody chooses directly: they come with what needs them.
const HIDDEN: [(&str, &[&str]); 2] = [("debian", &["debian-12.fpk"]), ("craftupd", &["craftupd.fpk"])];

/// Small packages every system gets: sample packages and the edu driver
/// (`drvd` looks for drivers in `/media`).
const ALWAYS: [&str; 15] = [
    "hello-1.0.fpk",
    "extra-1.0.fpk",
    "orphan-1.0.fpk",
    "winforms-1.0.fpk",
    "edu-1.0.fpk",
    "edu-nodev-1.0.fpk",
    "edu-raw-1.0.fpk",
    // Qualcomm WCN7850 Wi-Fi firmware for `drvd` (03.12).
    "wifi-ath12k-1.0.fpk",
    // Intel Wi-Fi firmware for `drvd` (03.12; on the installed system since
    // 18.12 - before, only the live kernel read it from the stick).
    "wifi-iwlwifi-20261124.fpk",
    // The Linux driver host with wired network drivers and their firmware
    // (13.12): for a network card without a native driver.
    "ldhost-net-1.0.fpk",
    "ldhost-net-firmware-20261124.fpk",
    // The host with the Wi-Fi drivers of Linux and their firmware (19.12,
    // 20.12; named here 21.12 - before, they were copied only because no
    // component named them): Wi-Fi is often the only network of a laptop,
    // and `drvd` installs them from `/media` for a card they drive, without
    // a network.
    "ldhost-wifi-1.0.fpk",
    "ldhost-wifi-firmware-20261124.fpk",
    // The host of the card readers (22.12): an SD card in a Realtek reader or
    // an SD host controller, without a network.
    "ldhost-storage-1.0.fpk",
    // The open part of Broadcom wl (23.12): `drvd` offers it to a machine with
    // such a card (BCM43142 ...); nothing is installed without the person.
    "broadcom-wl-6.30.fpk",
];

/// Index of the component with this id.
#[must_use]
pub fn index_of(id: &str) -> Option<usize> {
    CATALOG.iter().position(|c| c.id == id)
}

/// The default choice: required and recommended.
#[must_use]
pub fn recommended() -> Vec<bool> {
    CATALOG.iter().map(|c| c.required || c.recommended).collect()
}

/// Only what cannot be unchecked.
#[must_use]
pub fn minimal() -> Vec<bool> {
    CATALOG.iter().map(|c| c.required).collect()
}

/// Everything the medium has (the text mode and the test bench: install as
/// before, nothing from the network).
#[must_use]
pub fn everything(payload: &Payload) -> Vec<bool> {
    CATALOG.iter().map(|c| c.required || on_medium(payload, c)).collect()
}

/// "Select all" of the wizard: also what comes from the network (21.12).
#[must_use]
pub fn all(payload: &Payload) -> Vec<bool> {
    CATALOG.iter().map(|c| c.required || available(payload, c)).collect()
}

/// Does the medium carry this component (all its own files; `sshd` is a
/// program of the system and always there).
#[must_use]
pub fn on_medium(payload: &Payload, component: &Component) -> bool {
    if component.files.is_empty() {
        return true;
    }
    // "Extras" is a bundle: any of its packages makes it available.
    if component.id == "extras" {
        return component.files.iter().any(|f| payload.package(f).is_some());
    }
    component.files.iter().all(|f| payload.package(f).is_some())
}

/// Can the component be chosen: on the medium, or its missing files come
/// from the network (21.12).
#[must_use]
pub fn available(payload: &Payload, component: &Component) -> bool {
    if on_medium(payload, component) {
        return true;
    }
    if component.id == "extras" {
        return component.files.iter().any(|f| from_network(payload, f).is_some());
    }
    component.files.iter().all(|f| payload.package(f).is_some() || online_of(f).is_some())
}

/// Bytes the component downloads after the installation (0 - all on the
/// medium).
#[must_use]
pub fn download_of(payload: &Payload, component: &Component) -> u64 {
    component.files.iter().filter_map(|f| from_network(payload, f)).map(|online| online.download).sum()
}

/// Network components of a choice, in the order of [`ONLINE`] (21.12).
#[must_use]
pub fn online_ids(payload: &Payload, choice: &[bool]) -> Vec<&'static str> {
    let files = chosen_files(choice);
    ONLINE
        .iter()
        .filter(|online| files.contains(&online.file) && payload.package(online.file).is_none())
        .map(|online| online.id)
        .collect()
}

/// `/etc/components.cfg` for the network components of a choice (`None` -
/// there are none).
#[must_use]
pub fn components_cfg(payload: &Payload, choice: &[bool]) -> Option<String> {
    let ids = online_ids(payload, choice);
    if ids.is_empty() {
        return None;
    }
    let mut out = String::new();
    out.push_str("# Network components (written by the FossAi installer): downloaded and installed\n");
    out.push_str("# in the background after the first-run setup by `sysupdate components`, from the\n");
    out.push_str("# repositories of /etc/update.cfg. Settings > Apps > Network components edits it.\n");
    out.push_str(&alloc::format!("want={}\n", ids.join(" ")));
    Some(out)
}

/// Package files of a component with everything it needs, in install order
/// (what is needed first).
fn files_with_needs(id: &str, out: &mut Vec<&'static str>, depth: u32) {
    if depth > 4 {
        return;
    }
    let (files, needs): (&[&'static str], &[&'static str]) = if let Some(c) = CATALOG.iter().find(|c| c.id == id) {
        (c.files, c.needs)
    } else if let Some((_, files)) = HIDDEN.iter().find(|(name, _)| *name == id) {
        (files, &[])
    } else {
        return;
    };
    for need in needs {
        files_with_needs(need, out, depth + 1);
    }
    for file in files {
        if !out.contains(file) {
            out.push(file);
        }
    }
}

/// Package files to copy for a choice, in install order.
#[must_use]
pub fn chosen_files(choice: &[bool]) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (index, component) in CATALOG.iter().enumerate() {
        if choice.get(index).copied().unwrap_or(false) {
            files_with_needs(component.id, &mut out, 0);
        }
    }
    out
}

/// Is a package file named anywhere in the catalog.
fn known(file: &str) -> bool {
    ALWAYS.contains(&file)
        || CATALOG.iter().any(|c| c.files.contains(&file))
        || HIDDEN.iter().any(|(_, files)| files.contains(&file))
}

/// Is every component the medium carries chosen ("Select all").
fn all_chosen(payload: &Payload, choice: &[bool]) -> bool {
    CATALOG
        .iter()
        .enumerate()
        .all(|(index, component)| choice.get(index).copied().unwrap_or(false) || !available(payload, component))
}

/// Is a package file a hidden part (Debian root, craftupd).
fn hidden(file: &str) -> bool {
    HIDDEN.iter().any(|(_, files)| files.contains(&file))
}

/// One flag per payload item: copy it or not.
///
/// "Select all" copies the hidden parts too, even when no chosen component
/// needs them: everything means the system as before the "Components" step,
/// with the whole medium in `/media` (30.11: a medium with Debian but without
/// Chromium/Proton/OBS/VLC/Node.js left the Debian root out, and `pkg install
/// /media/debian-12.fpk` of the Linux scenarios found nothing).
#[must_use]
pub fn keep_flags(payload: &Payload, choice: &[bool]) -> Vec<bool> {
    let files = chosen_files(choice);
    let everything = all_chosen(payload, choice);
    payload
        .items
        .iter()
        .map(|item| {
            item.what != crate::payload::What::Package
                || !known(item.target)
                || ALWAYS.contains(&item.target)
                || files.contains(&item.target)
                || (everything && hidden(item.target))
        })
        .collect()
}

/// Bytes the component adds on its own (its files present on the medium).
#[must_use]
pub fn size_of(payload: &Payload, component: &Component) -> u64 {
    component
        .files
        .iter()
        .filter_map(|f| payload.package(f))
        .map(|index| payload.items[index].size)
        .sum()
}

/// Bytes of the whole choice (base system included).
#[must_use]
pub fn total_size(payload: &Payload, choice: &[bool]) -> u64 {
    let keep = keep_flags(payload, choice);
    payload.items.iter().zip(&keep).filter(|(_, k)| **k).map(|(item, _)| item.size).sum()
}

/// Size of a hidden part on the medium (the Debian root under Chromium etc.).
#[must_use]
pub fn hidden_size(payload: &Payload, id: &str) -> u64 {
    HIDDEN
        .iter()
        .find(|(name, _)| *name == id)
        .map_or(0, |(_, files)| {
            files.iter().filter_map(|f| payload.package(f)).map(|i| payload.items[i].size).sum()
        })
}

/// `/etc/install.cfg`: what the person chose, for the first start.
#[must_use]
pub fn install_cfg(edition: &str, choice: &[bool], payload: &Payload) -> String {
    let mut out = String::new();
    out.push_str("# Written by the FossAi installer: the edition and the components chosen.\n");
    out.push_str("# The first start installs `packages` from /media in this order\n");
    out.push_str("# (pkg install /media/<file>) and then sets `installed=1`.\n");
    out.push_str(&alloc::format!("edition={edition}\n"));
    let ids: Vec<&str> = CATALOG
        .iter()
        .enumerate()
        .filter(|(index, _)| choice.get(*index).copied().unwrap_or(false))
        .map(|(_, c)| c.id)
        .collect();
    out.push_str(&alloc::format!("components={}\n", ids.join(",")));
    let files: Vec<&str> = chosen_files(choice).into_iter().filter(|f| payload.package(f).is_some()).collect();
    out.push_str(&alloc::format!("packages={}\n", files.join(" ")));
    // 21.12: what the first start downloads (`/etc/components.cfg`).
    out.push_str(&alloc::format!("online={}\n", online_ids(payload, choice).join(",")));
    let sshd = index_of("sshd").is_some_and(|i| choice.get(i).copied().unwrap_or(false));
    out.push_str(&alloc::format!("sshd={}\n", u8::from(sshd)));
    out.push_str("installed=0\n");
    out
}
