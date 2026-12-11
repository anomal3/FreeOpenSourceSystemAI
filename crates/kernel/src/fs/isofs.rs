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
//!
//! Compressed packages (ISO plan, stage 3): the image builder stores a package
//! as `NAME.FZC` (the `fzc` container: 256 KiB chunks, deflate, an index). The
//! volume shows it as `NAME.FPK` with the original size, and `read_at` inflates
//! the chunks that are asked for (a cache of a few chunks per open container),
//! so `live_packages` and `pkg` see an ordinary package.
//!
//! Ventoy (11.12): the ISO may also be a file on a partition of the stick
//! (exFAT, FAT32); [`IsoFs::mount_file`] reads it through that file system.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use disk::iso9660::{Entry, Reader};

use crate::block::Shared;
use crate::sync::Mutex;
use crate::vfs::{DirEntry, FileSystem, Metadata, Node, NodeKind, VfsError, VfsResult};

/// The mounted volume.
pub struct IsoFs {
    reader: Reader<Shared>,
    open: Opened,
}

/// Opened `.FZC` containers by the offset of their extent (a few: each holds
/// the chunk index and four decoded chunks).
type Opened = Arc<Mutex<Vec<(u64, Arc<Mutex<fzc::Reader>>)>>>;

/// How many containers stay open at once.
const OPEN_LIMIT: usize = 4;
/// Decoded chunks kept per container (4 x 256 KiB).
const CACHE_CHUNKS: usize = 4;

impl IsoFs {
    /// Mount the ISO 9660 volume that starts at byte 0 of `device`; fails when
    /// there is none (the usual case of a plain FAT stick).
    pub fn mount(device: Shared) -> Result<Self, disk::Error> {
        Ok(Self { reader: Reader::open(device)?, open: Arc::new(Mutex::new(Vec::new())) })
    }

    /// Mount the ISO 9660 volume inside a file of another volume (11.12,
    /// Ventoy: the stick carries an exFAT partition with `FossAi_*.iso`
    /// files, the kernel never sees the virtual CD the firmware was shown).
    /// The file is read as a device of 2048-byte sectors (a loop device).
    pub fn mount_file(file: Box<dyn Node>) -> Result<Self, disk::Error> {
        let size = file.metadata().size;
        // The system area (32 KiB) and the primary volume descriptor at least.
        if size < 32 * 1024 + u64::from(FILE_SECTOR) {
            return Err(disk::Error::TooSmall);
        }
        Self::mount(Shared::new(Box::new(FileDisk { file, sectors: size / FILE_SECTOR as u64 })))
    }

    /// The application id of the volume (`FOSSAI LIVE 1234`).
    #[must_use]
    pub fn application(&self) -> &str {
        self.reader.application()
    }

    /// Whether the volume has the `FREEOS` directory of a FossAi medium.
    #[must_use]
    pub fn has_freeos(&self) -> bool {
        let mut reader = self.reader.clone();
        reader.lookup("FREEOS").is_ok_and(|entry| entry.dir)
    }
}

/// Sector of a file-backed volume ([`IsoFs::mount_file`]): the CD sector.
const FILE_SECTOR: u32 = 2048;

/// A file of a mounted volume as a read-only block device (a loop device).
struct FileDisk {
    file: Box<dyn Node>,
    sectors: u64,
}

impl disk::BlockDevice for FileDisk {
    fn sector_size(&self) -> u32 {
        FILE_SECTOR
    }

    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        let sector = FILE_SECTOR as usize;
        if buf.len() % sector != 0 {
            return Err(disk::Error::Unaligned);
        }
        if lba + (buf.len() / sector) as u64 > self.sectors {
            return Err(disk::Error::OutOfRange);
        }
        let start = lba * u64::from(FILE_SECTOR);
        let mut done = 0;
        while done < buf.len() {
            match self.file.read_at(start + done as u64, &mut buf[done..]) {
                Ok(0) | Err(_) => return Err(disk::Error::Io),
                Ok(got) => done += got,
            }
        }
        Ok(())
    }

    fn write(&mut self, _lba: u64, _buf: &[u8]) -> disk::Result<()> {
        Err(disk::Error::ReadOnly)
    }

    fn flush(&mut self) -> disk::Result<()> {
        Ok(())
    }
}

struct IsoNode {
    reader: Reader<Shared>,
    entry: Entry,
    open: Opened,
    /// The file is an `.FZC` container shown as the package it holds; `size`
    /// is then the original size.
    packed: bool,
    size: u64,
}

/// The bytes of one ISO file as an `fzc` source.
struct IsoFile<'a> {
    reader: &'a mut Reader<Shared>,
    entry: &'a Entry,
}

impl fzc::Source for IsoFile<'_> {
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> fzc::Result<()> {
        match self.reader.read_at(self.entry, offset, buf) {
            Ok(got) if got == buf.len() => Ok(()),
            _ => Err(fzc::Error::Io),
        }
    }
}

fn is_packed_name(name: &str) -> bool {
    name.len() > 4 && name.is_char_boundary(name.len() - 4) && name[name.len() - 4..].eq_ignore_ascii_case(".FZC")
}

/// `NAME.FZC` shown as `NAME.FPK`.
fn shown_name(name: &str) -> String {
    let mut shown = String::from(&name[..name.len() - 4]);
    shown.push_str(".FPK");
    shown
}

/// Original size of an `.FZC` container (its header, no index read).
fn packed_size(reader: &mut Reader<Shared>, entry: &Entry) -> Option<u64> {
    let mut head = [0u8; fzc::HEADER_LEN];
    reader.read_at(entry, 0, &mut head).ok().filter(|got| *got == head.len())?;
    if !fzc::is_fzc(&head) {
        return None;
    }
    Some(u64::from_le_bytes(head[16..24].try_into().ok()?))
}

impl FileSystem for IsoFs {
    fn name(&self) -> &'static str {
        "ISO 9660"
    }

    fn root(&self) -> VfsResult<Box<dyn Node>> {
        let entry = self.reader.root();
        Ok(Box::new(IsoNode {
            reader: self.reader.clone(),
            size: entry.size,
            entry,
            open: self.open.clone(),
            packed: false,
        }))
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
        let mut meta = Metadata::defaults(self.kind(), self.size);
        // Read-only medium: nobody writes, keep the execute bit of FAT-like volumes.
        meta.mode = if self.entry.dir { 0o555 } else { 0o555 };
        meta
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        if self.entry.dir {
            return Err(VfsError::WrongKind);
        }
        let mut reader = self.reader.clone();
        if !self.packed {
            return reader.read_at(&self.entry, offset, buf).map_err(|_| VfsError::Io);
        }
        let container = self.container(&mut reader)?;
        let mut container = container.lock();
        let mut file = IsoFile { reader: &mut reader, entry: &self.entry };
        container.read_at(&mut file, offset, buf).map_err(|err| {
            crate::kprintln!("  isofs       : {err} at {offset}");
            VfsError::Io
        })
    }

    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        if !self.entry.dir {
            return Err(VfsError::WrongKind);
        }
        let mut reader = self.reader.clone();
        let items = reader.list(&self.entry).map_err(|_| VfsError::Io)?;
        Ok(items
            .into_iter()
            .map(|(name, entry)| {
                let (name, size) = if !entry.dir && is_packed_name(&name) {
                    match packed_size(&mut reader, &entry) {
                        Some(size) => (shown_name(&name), size),
                        None => (name, entry.size),
                    }
                } else {
                    (name, entry.size)
                };
                DirEntry {
                    name,
                    kind: if entry.dir { NodeKind::Directory } else { NodeKind::File },
                    size,
                    mode: 0o555,
                    uid: 0,
                    gid: 0,
                    mtime: 0,
                }
            })
            .collect())
    }

    fn lookup(&self, name: &str) -> VfsResult<Box<dyn Node>> {
        if !self.entry.dir {
            return Err(VfsError::WrongKind);
        }
        let mut reader = self.reader.clone();
        let items = reader.list(&self.entry).map_err(|_| VfsError::Io)?;
        let mut found = items.iter().find(|(candidate, _)| candidate.eq_ignore_ascii_case(name));
        let mut packed = false;
        if found.is_none() && is_fpk_name(name) {
            // `NAME.FPK` is not there: the same package may be `NAME.FZC`.
            let container = alloc::format!("{}.FZC", &name[..name.len() - 4]);
            found = items.iter().find(|(candidate, _)| candidate.eq_ignore_ascii_case(&container));
            packed = found.is_some();
        }
        let (_, entry) = found.ok_or(VfsError::NotFound)?;
        let size = if packed { packed_size(&mut reader, entry).ok_or(VfsError::Io)? } else { entry.size };
        Ok(Box::new(IsoNode { reader: self.reader.clone(), entry: *entry, open: self.open.clone(), packed, size }))
    }
}

fn is_fpk_name(name: &str) -> bool {
    name.len() > 4 && name.is_char_boundary(name.len() - 4) && name[name.len() - 4..].eq_ignore_ascii_case(".FPK")
}

impl IsoNode {
    /// The opened container of this node, parsing its index on first use and
    /// sharing it with the other nodes of the same file.
    fn container(&self, reader: &mut Reader<Shared>) -> VfsResult<Arc<Mutex<fzc::Reader>>> {
        let mut open = self.open.lock();
        if let Some((_, found)) = open.iter().find(|(offset, _)| *offset == self.entry.offset) {
            return Ok(found.clone());
        }
        let mut file = IsoFile { reader, entry: &self.entry };
        let opened = fzc::Reader::open(&mut file, CACHE_CHUNKS).map_err(|err| {
            crate::kprintln!("  isofs       : fzc container: {err}");
            VfsError::Io
        })?;
        crate::kprintln!(
            "  isofs       : fzc container at {}: {} bytes in {} bytes, {} chunks",
            self.entry.offset,
            opened.size(),
            opened.container_len(),
            opened.chunks()
        );
        let opened = Arc::new(Mutex::new(opened));
        if open.len() >= OPEN_LIMIT {
            open.remove(0);
        }
        open.push((self.entry.offset, opened.clone()));
        Ok(opened)
    }
}
