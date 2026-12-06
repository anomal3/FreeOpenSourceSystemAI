//! Read-only ISO 9660 volume on a block device (ISO plan, stage 2).
//!
//! A hybrid FossAi ISO written to a USB stick keeps its heavy files (the `.fpk`
//! packages of the Live system) in the ISO 9660 tree, not on the small ESP.
//! The kernel mounts that tree next to the FAT volume of the same stick, so
//! `live_packages` can install from it. The device is read through the shared
//! `disk::iso9660::Reader`: no file is buffered whole, `read_at` goes to the
//! device in the sector-aligned pieces the reader makes.
//!
//! Only our own layout is understood: level 1 names (`NAME.EXT;1`), no Rock
//! Ridge, no Joliet, no multi-extent files.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use disk::iso9660::{Entry, Reader};

use crate::block::Shared;
use crate::vfs::{DirEntry, FileSystem, Metadata, Node, NodeKind, VfsError, VfsResult};

/// The mounted volume.
pub struct IsoFs {
    reader: Reader<Shared>,
}

impl IsoFs {
    /// Mount the ISO 9660 volume that starts at byte 0 of `device`; fails when
    /// there is none (the usual case of a plain FAT stick).
    pub fn mount(device: Shared) -> Result<Self, disk::Error> {
        Ok(Self { reader: Reader::open(device)? })
    }

    /// The application id of the volume (`FOSSAI LIVE 1234`).
    #[must_use]
    pub fn application(&self) -> &str {
        self.reader.application()
    }
}

struct IsoNode {
    reader: Reader<Shared>,
    entry: Entry,
}

impl FileSystem for IsoFs {
    fn name(&self) -> &'static str {
        "ISO 9660"
    }

    fn root(&self) -> VfsResult<Box<dyn Node>> {
        Ok(Box::new(IsoNode { reader: self.reader.clone(), entry: self.reader.root() }))
    }

    fn label(&self) -> Option<String> {
        Some(String::from(self.reader.application()))
    }
}

impl IsoNode {
    fn kind(&self) -> NodeKind {
        if self.entry.dir { NodeKind::Directory } else { NodeKind::File }
    }
}

impl Node for IsoNode {
    fn metadata(&self) -> Metadata {
        let mut meta = Metadata::defaults(self.kind(), self.entry.size);
        // Read-only medium: nobody writes, keep the execute bit of FAT-like volumes.
        meta.mode = if self.entry.dir { 0o555 } else { 0o555 };
        meta
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        if self.entry.dir {
            return Err(VfsError::WrongKind);
        }
        let mut reader = self.reader.clone();
        reader.read_at(&self.entry, offset, buf).map_err(|_| VfsError::Io)
    }

    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        if !self.entry.dir {
            return Err(VfsError::WrongKind);
        }
        let mut reader = self.reader.clone();
        let items = reader.list(&self.entry).map_err(|_| VfsError::Io)?;
        Ok(items
            .into_iter()
            .map(|(name, entry)| DirEntry {
                name,
                kind: if entry.dir { NodeKind::Directory } else { NodeKind::File },
                size: entry.size,
                mode: 0o555,
                uid: 0,
                gid: 0,
                mtime: 0,
            })
            .collect())
    }

    fn lookup(&self, name: &str) -> VfsResult<Box<dyn Node>> {
        if !self.entry.dir {
            return Err(VfsError::WrongKind);
        }
        let mut reader = self.reader.clone();
        let items = reader.list(&self.entry).map_err(|_| VfsError::Io)?;
        let (_, entry) = items
            .into_iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .ok_or(VfsError::NotFound)?;
        Ok(Box::new(IsoNode { reader: self.reader.clone(), entry }))
    }
}
