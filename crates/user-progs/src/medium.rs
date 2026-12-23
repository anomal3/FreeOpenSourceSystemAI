// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Packages on the medium (13.12): where `pkg` and `drvd` look for a package
//! that is not installed yet.
//!
//! An installed system has them in `/media` (the installer copies the
//! medium's packages there). The Live system has the medium itself: the tree
//! of the FossAi ISO on a stick or a Ventoy stick (`/iso-usb*`, `.FZC` shown
//! as `.FPK`), an ISO in a drive (`/iso*`), a stick with the `FREEOS`
//! directory of a FAT32 Live (`/usb*`) - packages in `FREEOS/PKG` of each.
//! Before 13.12 `drvd` looked only in `/media`, so the Live system never
//! found the Linux drivers (`ldhost-net`) or their firmware that lie on its
//! own medium.
//!
//! The same package in several places (the medium and a copy in `/media`) is
//! taken once: the newer version (`osupdate::newer`), the same version - the
//! first place in [`PLACES`] order.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use fpk::{Header, Kind, Manifest};

use crate::{Dirent, close, open, read_at, readdir};

/// Where packages lie, in order of preference for the same version.
pub const PLACES: [&str; 17] = [
    "/media",
    "/iso-usb/FREEOS/PKG",
    "/iso-usb1/FREEOS/PKG",
    "/iso-usb2/FREEOS/PKG",
    "/iso-usb3/FREEOS/PKG",
    "/iso/FREEOS/PKG",
    "/iso1/FREEOS/PKG",
    "/iso2/FREEOS/PKG",
    "/iso3/FREEOS/PKG",
    "/usb/FREEOS/PKG",
    "/usb1/FREEOS/PKG",
    "/usb2/FREEOS/PKG",
    "/usb3/FREEOS/PKG",
    // 23.12: a package downloaded on another computer and simply copied onto a
    // stick (a machine whose only network card waits for its driver).
    "/usb",
    "/usb1",
    "/usb2",
    "/usb3",
];

/// Words for messages: where a package was looked for.
pub const WHERE: &str = "/media, /iso-usb*/FREEOS/PKG, /iso*/FREEOS/PKG, /usb*/FREEOS/PKG, /usb*";

/// A package file on the medium.
#[derive(Clone)]
pub struct Package {
    /// Full path of the file (`/iso-usb/FREEOS/PKG/LDHOSTNT.FPK`).
    pub path: String,
    /// The name from its manifest.
    pub name: String,
    /// The version from its manifest.
    pub version: String,
    /// SHA-256 of its manifest (23.12), as the catalogues and the registry
    /// have it: the same version with another content.
    pub manifest: [u8; 32],
}

/// SHA-256 of a manifest.
#[must_use]
pub fn manifest_hash(text: &[u8]) -> [u8; 32] {
    let mut hasher = fpk::Hasher::new();
    hasher.update(text);
    hasher.finish()
}

/// Put the downloaded package file `from` into `/media` as
/// `<package>-<version>.fpk` and remove the older files of the same package
/// there (23.12): `/media` is what a machine without a network installs from,
/// so after a system update it holds the packages of that release. `buffer`
/// holds a manifest.
pub fn put(from: &str, package: &str, version: &str, buffer: &mut [u8]) -> bool {
    let to = alloc::format!("/media/{package}-{version}.fpk");
    let part = alloc::format!("{to}.part");
    let source = open(from);
    let target = crate::open_write(&part, true, true);
    let mut chunk = alloc::vec![0u8; 128 * 1024];
    let mut good = source >= 0 && target >= 0;
    while good {
        let got = crate::read(source, &mut chunk);
        if got == 0 {
            break;
        }
        good = got > 0 && crate::write(target, &chunk[..got as usize]) == got;
    }
    for fd in [source, target] {
        if fd >= 0 {
            close(fd);
        }
    }
    if good {
        // `rename` does not replace a file on btrfs and ext2. The earlier
        // release may have had the same name (`edu-1.0.fpk` with 0.9 inside);
        // the package that came is whole on the disk by now.
        let _ = crate::remove(&to);
    }
    if !good || crate::rename(&part, &to) < 0 {
        let _ = crate::remove(&part);
        return false;
    }
    for (_, path) in files_of("/media") {
        if path != to && with_manifest(&path, buffer, |manifest| manifest.name().is_ok_and(|name| name == package).then_some(())).is_some() {
            let _ = crate::remove(&path);
        }
    }
    true
}

/// Is `path` a file in one of the [`PLACES`] (a package named by its path on
/// the medium gets its requirements from the medium too).
#[must_use]
pub fn on_medium(path: &str) -> bool {
    PLACES
        .iter()
        .any(|place| path.strip_prefix(place).is_some_and(|rest| rest.starts_with('/') && !rest[1..].contains('/')))
}

fn is_package_file(name: &str) -> bool {
    name.len() > 4 && name.is_char_boundary(name.len() - 4) && name[name.len() - 4..].eq_ignore_ascii_case(".fpk")
}

/// Package files of one place: `(file name, full path)`.
fn files_of(place: &str) -> Vec<(String, String)> {
    let dir = open(place);
    if dir < 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut entry = Dirent::default();
    while readdir(dir, &mut entry) {
        let Some(file) = entry.name() else { continue };
        if is_package_file(file) {
            out.push((file.to_string(), alloc::format!("{place}/{file}")));
        }
    }
    close(dir);
    out
}

/// What the places hold, as one line: changes when a medium comes or goes or
/// a package file appears (`drvd` looks again then).
#[must_use]
pub fn signature() -> String {
    let mut text = String::new();
    for place in PLACES {
        let files = files_of(place);
        if files.is_empty() {
            continue;
        }
        text.push_str(place);
        for (file, _) in files {
            text.push(' ');
            text.push_str(&file);
        }
        text.push(';');
    }
    text
}

/// Read the manifest of the package file `path` into `buffer` and call
/// `body` with it. `None` - not a package or unreadable.
pub fn with_manifest<T>(path: &str, buffer: &mut [u8], body: impl FnOnce(&Manifest<'_>) -> Option<T>) -> Option<T> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut head = [0u8; fpk::HEADER_SIZE];
    let result = (|| {
        if read_at(fd, 0, &mut head) != fpk::HEADER_SIZE as i64 {
            return None;
        }
        let header = Header::parse(&head).ok().filter(|header| header.kind == Kind::Package)?;
        let len = header.manifest_len as usize;
        if len > buffer.len() || read_at(fd, header.manifest_offset(), &mut buffer[..len]) != len as i64 {
            return None;
        }
        let manifest = Manifest::parse(&header, &buffer[..len]).ok()?;
        body(&manifest)
    })();
    close(fd);
    result
}

/// Packages on the medium that `wanted` accepts (called with the file name
/// and the manifest), one per name: the newest version, then the first place.
/// `buffer` holds a manifest (`fpk::MAX_MANIFEST` for any package).
pub fn packages(buffer: &mut [u8], mut wanted: impl FnMut(&str, &Manifest<'_>) -> bool) -> Vec<Package> {
    let mut found: Vec<Package> = Vec::new();
    for place in PLACES {
        for (file, path) in files_of(place) {
            let Some((name, version, hash)) = with_manifest(&path, buffer, |manifest| {
                if !wanted(&file, manifest) {
                    return None;
                }
                Some((manifest.name().ok()?.to_string(), manifest.version().unwrap_or("0").to_string(), manifest_hash(manifest.text().as_bytes())))
            }) else {
                continue;
            };
            match found.iter_mut().find(|have| have.name == name) {
                Some(have) => {
                    if osupdate::newer(&version, &have.version) {
                        *have = Package { path, name, version, manifest: hash };
                    }
                }
                None => found.push(Package { path, name, version, manifest: hash }),
            }
        }
    }
    found
}

/// The package called `name` on the medium: by the name in its manifest or
/// by the start of the file name before the version (`linuxweb` of
/// `linuxweb-150.fpk`, any case).
pub fn find(name: &str, buffer: &mut [u8]) -> Option<Package> {
    let all = packages(buffer, |file, manifest| {
        let stem = &file[..file.len() - 4];
        let base = stem.rsplit_once('-').map_or(stem, |(base, _)| base);
        base.eq_ignore_ascii_case(name) || stem.eq_ignore_ascii_case(name) || manifest.name().is_ok_and(|found| found == name)
    });
    // The manifest's name first; a file named so whose manifest says
    // otherwise only when nothing is called `name` inside.
    match all.iter().position(|package| package.name == name) {
        Some(at) => all.into_iter().nth(at),
        None => all.into_iter().next(),
    }
}

/// Does the field `drives` of a package name the card `vendor:device` with the
/// subsystem `subsystem` (21.12): an entry with a subsystem only that card
/// (`fpk::Drive`); an entry without one any card of the id - except an id no
/// open driver runs with this subsystem (`devnames::support::closed_only`:
/// packages of 0.9.1292 name `14e4:4365` without the subsystem, and BCM43142
/// is not the BCM4365 of brcmfmac). One rule for `drvd` and the device
/// manager. A package marked `nonfree=yes` (21.12: the component
/// `broadcom-wl`, Broadcom's closed `wl`) takes only the cards no free
/// driver of FossAi runs (`devnames::support::wl_runs`).
#[must_use]
pub fn serves(manifest: &Manifest<'_>, vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> bool {
    let closed = devnames::support::closed_only(vendor, device, subsystem);
    // A non-free one takes only the cards no free driver here runs.
    if manifest.field("nonfree") == Some("yes") {
        return devnames::support::wl_runs(vendor, device, subsystem)
            && manifest.drives().flatten().any(|drive| drive.matches(vendor, device, subsystem));
    }
    manifest
        .drives()
        .flatten()
        .any(|drive| drive.matches(vendor, device, subsystem) && (drive.subsystem.is_some() || !closed))
}
