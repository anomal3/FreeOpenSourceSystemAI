//! Deleted but still open files (29.11.2026): Unix keeps the data of a file
//! that lost its last name until its last descriptor is closed.
//!
//! The file systems here free a file at `unlink` at once (ext2 truncates and
//! zeroes the inode, btrfs drops its items), and an open descriptor of it
//! then reads end-of-file or `ENOENT`. Chromium relies on the Unix rule: the
//! browser makes the renderer's swap file (`ParkableStrings`, `ParkableImages`)
//! with `open` + `unlink` and hands the descriptor over; the renderer wrote
//! into it, read back zero bytes and died on `PCHECK(read == size) "Likely
//! file corruption"` - "Ой, на странице возникла ошибка" on Roman's hardware
//! (hw-log21, 29.11). SQLite temporary files and `tmpfile()` do the same.
//!
//! So the open files are counted by [`Node::file_id`] (volume and inode -
//! the key of the lock table) - [`hold`] when an open file is made, [`drop_hold`]
//! when its last copy goes - and `unlink` of a file someone holds open does
//! not delete it but renames it (NFS "silly rename"): into [`DIR`] on the
//! state partition when the file lives there, else to a hidden name in its
//! own folder (a rename never crosses volumes). The last close removes it.
//! [`DIR`] is emptied at boot ([`clean`]) - what a power cut left there.
//!
//! A mapped file counts as an open one ([`Held`], 23.12): a program reads its
//! code from its file page by page, and WordCraft died of `#PF` when an
//! update replaced the file under it. The files of running programs and the
//! libraries mapped by Linux programs live until the last mapping goes, and
//! native `remove` asks [`unlink_open`] as `unlink` of the Linux layer does.
//!
//! What is not covered: a `rename` onto an open file (the file systems refuse
//! a taken name, every program removes the target first).

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;

use crate::sync::Mutex;
use crate::vfs::perm::Credentials;
use crate::vfs::{Node, NodeKind};

/// Where deleted open files of the state partition wait for their last close.
pub const DIR: &str = "/var/tmp/.orphans";

type Key = (usize, u64);

/// How many open files refer to the file, and where it was moved when its
/// name was deleted.
struct Entry {
    open: usize,
    orphan: Option<String>,
}

static OPEN: Mutex<BTreeMap<Key, Entry>> = Mutex::new(BTreeMap::new());

/// An open file of `node` is made: count it. The key goes back into the open
/// file and comes to [`drop_hold`] when it goes (`None` - nothing to count:
/// folders, file systems without inode numbers).
pub fn hold(node: &dyn Node) -> Option<Key> {
    let key = node.file_id()?;
    if node.metadata().kind != NodeKind::File {
        return None;
    }
    OPEN.lock().entry(key).or_insert(Entry { open: 0, orphan: None }).open += 1;
    Some(key)
}

/// Does anybody hold the file open or mapped?
#[must_use]
pub fn is_held(node: &dyn Node) -> bool {
    node.file_id().is_some_and(|key| OPEN.lock().get(&key).is_some_and(|entry| entry.open > 0))
}

/// A memory map of a file, counted as an open file of it (23.12).
pub struct Held(Option<Key>);

impl Held {
    #[must_use]
    pub fn new(node: &dyn Node) -> Self {
        Self(hold(node))
    }
}

impl Clone for Held {
    /// One more map of the same file (a split region, `fork`).
    fn clone(&self) -> Self {
        if let Some(key) = self.0 {
            OPEN.lock().entry(key).or_insert(Entry { open: 0, orphan: None }).open += 1;
        }
        Self(self.0)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(key) = self.0 {
            drop_hold(key);
        }
    }
}

/// The last copy of an open file went away; the file it kept alive after
/// `unlink` is removed now.
pub fn drop_hold(key: Key) {
    let orphan = {
        let mut table = OPEN.lock();
        let Some(entry) = table.get_mut(&key) else { return };
        entry.open = entry.open.saturating_sub(1);
        if entry.open > 0 {
            return;
        }
        table.remove(&key).and_then(|entry| entry.orphan)
    };
    if let Some(path) = orphan {
        let result = super::remove_as(Credentials::ROOT, &path);
        crate::kprintln!(
            "  fs          : deleted file {path} closed for the last time - removed{}",
            match result {
                Some(Ok(())) => "",
                _ => " (failed)",
            }
        );
    }
}

/// `unlink` of `path` (a system path, the caller checked it is a file and may
/// be deleted by `cred`): when the file is open somewhere, move it out of the
/// way instead and answer `true` - the name is gone, the data stays until
/// the last close. `false` - nobody holds it, delete as usual.
pub fn unlink_open(cred: Credentials, path: &str) -> bool {
    let Some(Ok(node)) = super::resolve_as(cred, path, crate::vfs::perm::Access::NONE) else {
        return false;
    };
    if node.metadata().kind != NodeKind::File {
        return false;
    }
    let Some(key) = node.file_id() else { return false };
    drop(node);
    // Deleting a name is writing its folder - the same question `remove_as` asks.
    let Some((parent, _)) = path.rsplit_once('/') else { return false };
    let parent = if parent.is_empty() { "/" } else { parent };
    if !matches!(super::resolve_as(cred, parent, crate::vfs::perm::Access::WRITE), Some(Ok(_))) {
        return false;
    }
    {
        let table = OPEN.lock();
        match table.get(&key) {
            Some(entry) if entry.open > 0 && entry.orphan.is_none() => {}
            _ => return false,
        }
    }
    let name = format!("{:x}-{}", key.0 & 0xffff_ffff, key.1);
    let mut moved = None;
    // The state partition: one folder, emptied at boot.
    let _ = super::mkdir_as(Credentials::ROOT, DIR, 0o700);
    let target = format!("{DIR}/{name}");
    if matches!(super::rename_as(Credentials::ROOT, path, &target), Some(Ok(()))) {
        moved = Some(target);
    } else {
        // Another volume: a hidden name in the same folder.
        let target = format!("{}/.fossai-deleted-{name}", parent.trim_end_matches('/'));
        if matches!(super::rename_as(cred, path, &target), Some(Ok(()))) {
            moved = Some(target);
        }
    }
    let Some(target) = moved else { return false };
    let mut table = OPEN.lock();
    match table.get_mut(&key) {
        Some(entry) if entry.open > 0 => {
            crate::kprintln!("  fs          : {path} deleted while open - kept as {target} until the last close");
            entry.orphan = Some(target);
            true
        }
        _ => {
            // Closed meanwhile: delete it now.
            drop(table);
            let _ = super::remove_as(Credentials::ROOT, &target);
            true
        }
    }
}

/// Boot: remove what the last run left in [`DIR`] (no descriptor survives a
/// reboot).
pub fn clean() {
    let Some(Ok(entries)) = super::list(DIR) else { return };
    let mut removed = 0;
    for entry in entries {
        if entry.name == "." || entry.name == ".." || entry.kind != NodeKind::File {
            continue;
        }
        if matches!(super::remove_as(Credentials::ROOT, &format!("{DIR}/{}", entry.name)), Some(Ok(()))) {
            removed += 1;
        }
    }
    if removed > 0 {
        crate::kprintln!("  fs          : {removed} deleted file(s) of the last run removed from {DIR}");
    }
}
