//! Files and folders.
//!
//! Paths are Unix-like (`/home/roman/notes.txt`); what a program may touch is
//! decided by the account it runs as and, for an installed package, by its
//! permissions (see [`crate::permissions`]). The functions read and write whole
//! files; for streaming use the raw calls in [`crate::raw`].

use alloc::string::String;
use alloc::vec::Vec;

use user_abi::{Dirent, KIND_DIRECTORY, Stat};

use crate::{Error, Result};

/// What is known about a file or folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    /// Size in bytes (for a folder - the size of its record).
    pub size: u64,
    /// Is it a folder.
    pub is_dir: bool,
    /// Unix permission bits (`rwxrwxrwx` in the low nine).
    pub mode: u32,
}

/// An entry of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The name without the path.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Is it a folder.
    pub is_dir: bool,
}

fn check(code: i64) -> Result<i64> {
    if code < 0 { Err(Error::from_code(code)) } else { Ok(code) }
}

/// Information about `path`.
pub fn metadata(path: &str) -> Result<Metadata> {
    let mut stat = Stat::default();
    check(user_progs::stat(path, &mut stat))?;
    Ok(Metadata { size: stat.size, is_dir: stat.kind == KIND_DIRECTORY, mode: stat.mode })
}

/// Does `path` exist?
#[must_use]
pub fn exists(path: &str) -> bool {
    metadata(path).is_ok()
}

/// Read the whole file.
pub fn read(path: &str) -> Result<Vec<u8>> {
    let fd = check(user_progs::open(path))?;
    let hint = user_progs::file_size(fd).max(0) as usize;
    let mut out = Vec::with_capacity(hint);
    let mut chunk = alloc::vec![0u8; 16 * 1024];
    let result = loop {
        let got = user_progs::read(fd, &mut chunk);
        if got == user_abi::ERR_AGAIN {
            user_progs::yield_now();
            continue;
        }
        if got < 0 {
            break Err(Error::from_code(got));
        }
        if got == 0 {
            break Ok(());
        }
        out.extend_from_slice(&chunk[..got as usize]);
    };
    user_progs::close(fd);
    result.map(|()| out)
}

/// Read the whole file as UTF-8 text.
pub fn read_to_string(path: &str) -> Result<String> {
    String::from_utf8(read(path)?).map_err(|_| Error::InvalidInput)
}

/// Write `data` into the file, creating it or replacing what was there.
pub fn write(path: &str, data: &[u8]) -> Result<()> {
    let fd = check(user_progs::open_write(path, true, true))?;
    let mut done = 0usize;
    let result = loop {
        if done == data.len() {
            break Ok(());
        }
        let wrote = user_progs::write(fd, &data[done..]);
        if wrote == user_abi::ERR_AGAIN {
            user_progs::yield_now();
            continue;
        }
        if wrote <= 0 {
            break Err(if wrote == 0 { Error::Io } else { Error::from_code(wrote) });
        }
        done += wrote as usize;
    };
    user_progs::close(fd);
    result
}

/// Make a folder (the parent must exist).
pub fn create_dir(path: &str) -> Result<()> {
    check(user_progs::mkdir(path, 0o755)).map(|_| ())
}

/// Delete a file or an empty folder.
pub fn remove(path: &str) -> Result<()> {
    check(user_progs::remove(path)).map(|_| ())
}

/// Rename or move.
pub fn rename(from: &str, to: &str) -> Result<()> {
    check(user_progs::rename(from, to)).map(|_| ())
}

/// The entries of a folder (at most 4096), in the order of the disk.
pub fn list(path: &str) -> Result<Vec<Entry>> {
    let fd = check(user_progs::open(path))?;
    let mut out = Vec::new();
    let mut raw = Dirent::default();
    while out.len() < 4096 && user_progs::readdir(fd, &mut raw) {
        let len = (raw.name_len as usize).min(raw.name.len());
        let name = String::from_utf8_lossy(&raw.name[..len]).into_owned();
        if name == "." || name == ".." {
            continue;
        }
        out.push(Entry { name, size: raw.size, is_dir: raw.kind == KIND_DIRECTORY });
    }
    user_progs::close(fd);
    Ok(out)
}

/// The home folder of the person (`/home/<name>`, or `/` when unknown).
#[must_use]
pub fn home_dir() -> String {
    user_progs::filedlg::home_dir()
}
