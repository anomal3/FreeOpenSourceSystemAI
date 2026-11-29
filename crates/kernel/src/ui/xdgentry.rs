//! Linux shortcuts (`.desktop`, freedesktop Desktop Entry) on the desktop
//! (29.11.2026).
//!
//! Roman (0.9.1154): the icon Chromium put on the desktop for an installed web
//! app (PWA, «Установить приложение» → «Создать ярлык на рабочем столе»)
//! looked strange - a document named `chrome-<id>-Default.desktop`. Chromium
//! writes a Desktop Entry there (and into `~/.local/share/applications`), its
//! picture into `~/.local/share/icons/hicolor/<N>x<N>/apps/<Icon>.png`, and
//! `Exec=` is the browser with `--app-id=` (through `CHROME_WRAPPER`, our
//! launcher). Here the desktop reads such a file: the caption is `Name=`
//! (`Name[ru]=` first), the picture is the PNG of `Icon=` (an absolute path
//! or a name looked up in the hicolor folders, the biggest size up to 256),
//! the double click runs `Exec=` without its field codes (`%U`, `%f`, …),
//! a script through bash of the Debian root.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use mini_ui::image::Image;

use crate::sync::SpinLock;

/// What a Desktop Entry says.
#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub icon: Option<Arc<Image>>,
    /// The command line to start (empty - nothing to run).
    pub command: String,
}

/// Read entries by path, with the file size they were read at.
static CACHE: SpinLock<BTreeMap<String, (u64, Entry)>> = SpinLock::new(BTreeMap::new());

/// Is `name` a Desktop Entry file.
#[must_use]
pub fn is_entry(name: &str) -> bool {
    name.len() > 8 && name.to_ascii_lowercase().ends_with(".desktop")
}

/// The entry of the file at `path` (a system path); `None` - not readable or
/// not an application.
#[must_use]
pub fn read(path: &str) -> Option<Entry> {
    let (bytes, size) = crate::fs::read(path, 64 * 1024)?.ok()?;
    if let Some((known, entry)) = CACHE.lock().get(path) {
        if *known == size {
            return Some(entry.clone());
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    let entry = parse(&text, path)?;
    crate::kprintln!("  desktop     : shortcut file {path}: '{}', picture {}, runs '{}'", entry.name, if entry.icon.is_some() { "yes" } else { "no" }, entry.command);
    let mut cache = CACHE.lock();
    if cache.len() > 64 {
        cache.clear();
    }
    cache.insert(String::from(path), (size, entry.clone()));
    Some(entry)
}

fn parse(text: &str, path: &str) -> Option<Entry> {
    let mut in_main = false;
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            fields.entry(String::from(key.trim())).or_insert_with(|| String::from(value.trim()));
        }
    }
    let kind = fields.get("Type").map_or("Application", String::as_str);
    if kind != "Application" && kind != "Link" {
        return None;
    }
    let name = fields
        .get("Name[ru]")
        .or_else(|| fields.get("Name"))
        .cloned()
        .unwrap_or_else(|| String::from(path.rsplit('/').next().unwrap_or(path).trim_end_matches(".desktop")));
    let icon = fields.get("Icon").and_then(|icon| picture(icon, path));
    let command = fields.get("Exec").map(|exec| command_of(exec)).unwrap_or_default();
    Some(Entry { name, icon, command })
}

/// `Exec=` without field codes; a script (`#!`) runs through bash.
fn command_of(exec: &str) -> String {
    let words: Vec<String> = exec
        .split_whitespace()
        .filter(|word| !(word.len() == 2 && word.starts_with('%')))
        .map(|word| String::from(word.trim_matches('"')))
        .collect();
    let Some(program) = words.first() else { return String::new() };
    let mut line = words.join(" ");
    if program.starts_with('/') {
        let script = crate::fs::read(program, 2).and_then(Result::ok).is_some_and(|(head, _)| head.starts_with(b"#!"));
        if script {
            line = alloc::format!("{}/bin/bash {line}", crate::linux_path::LINUX_ROOT);
        }
    }
    line
}

/// Home of the session user (the desktop's `~`).
fn home() -> String {
    let desk = super::context::desktop_dir();
    match desk.rsplit_once('/') {
        Some((home, _)) if !home.is_empty() => String::from(home),
        _ => String::from("/root"),
    }
}

/// The picture of `Icon=`: an absolute path, or a name in the hicolor theme
/// of the person and of the system.
fn picture(icon: &str, entry_path: &str) -> Option<Arc<Image>> {
    let _ = entry_path;
    if icon.starts_with('/') {
        return png_image(icon);
    }
    let home = home();
    let roots = [alloc::format!("{home}/.local/share/icons/hicolor"), String::from("/opt/debian/usr/share/icons/hicolor"), String::from("/usr/share/icons/hicolor")];
    for size in ["256x256", "192x192", "128x128", "96x96", "64x64", "48x48", "32x32"] {
        for root in &roots {
            if let Some(image) = png_image(&alloc::format!("{root}/{size}/apps/{icon}.png")) {
                return Some(image);
            }
        }
    }
    None
}

/// A PNG file as a picture of the icon kit (FIMG, up to 512 a side).
fn png_image(path: &str) -> Option<Arc<Image>> {
    if !path.to_ascii_lowercase().ends_with(".png") {
        return super::appicon::image(path);
    }
    let (bytes, _) = crate::fs::read(path, 4 * 1024 * 1024)?.ok()?;
    let picture = super::png::decode(&bytes).ok()?;
    if picture.width == 0 || picture.height == 0 || picture.width > 512 || picture.height > 512 {
        return None;
    }
    let mut fimg = Vec::new();
    fimg.try_reserve_exact(8 + picture.rgba.len()).ok()?;
    fimg.extend_from_slice(b"FIMG");
    fimg.extend_from_slice(&(picture.width as u16).to_le_bytes());
    fimg.extend_from_slice(&(picture.height as u16).to_le_bytes());
    fimg.extend_from_slice(&picture.rgba);
    Image::parse(&fimg).map(Arc::new)
}
