// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! The ISO 9660 tree of the release medium, read through BlockIo (07.12).
//!
//! The single release ISO keeps the system loader's kernel and initrd only in
//! its ISO 9660 tree (the El Torito ESP stays small, see docs/ISO_PLAN.md). The
//! installer app starts this loader from the ESP (`\EFI\FOSSAI\LIVE.EFI`) when
//! the person picks the live system; the loader then finds `\kernel.elf` and
//! `\initrd.img` missing on the ESP and reads `FREEOS/KERNEL.ELF` and
//! `FREEOS/INITRD.IMG` from the tree with the same reader the installer uses.
//!
//! Devices are opened with `GetProtocol`: nothing is disconnected from the
//! firmware, so the ESP file system the loader started from stays alive.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::mem::ManuallyDrop;

use disk::{BlockDevice, iso9660};
use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol};
use uefi::println;
use uefi::proto::media::block::BlockIO;

/// Largest single firmware transfer when the firmware wants aligned buffers.
const MAX_TRANSFER: usize = 256 * 1024;

/// A firmware block device as a read-only [`BlockDevice`].
struct IsoDisk {
    /// Never closed (see `Drop` of the installer's twin: the firmware may
    /// reinstall the handle and a late close would panic).
    io: ManuallyDrop<ScopedProtocol<BlockIO>>,
    media_id: u32,
    block_size: u32,
    sectors: u64,
    bounce: Option<Box<[u64]>>,
}

fn as_bytes_mut(buffer: &mut [u64], len: usize) -> Option<&mut [u8]> {
    if len > buffer.len() * 8 {
        return None;
    }
    // SAFETY: `[u64]` has the same layout as bytes with a stricter alignment;
    // the length is checked above and the slice borrows the same buffer.
    let bytes = unsafe { core::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), buffer.len() * 8) };
    Some(&mut bytes[..len])
}

impl BlockDevice for IsoDisk {
    fn sector_size(&self) -> u32 {
        self.block_size
    }

    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        let Some(mut bounce) = self.bounce.take() else {
            return self.io.read_blocks(self.media_id, lba, buf).map_err(|_| disk::Error::Io);
        };
        let result = (|| {
            let block = self.block_size.max(1) as usize;
            let step = (MAX_TRANSFER / block).max(1) * block;
            for (index, piece) in buf.chunks_mut(step).enumerate() {
                let staging = as_bytes_mut(&mut bounce, piece.len()).ok_or(disk::Error::Io)?;
                let at = lba + (index * step / block) as u64;
                self.io.read_blocks(self.media_id, at, staging).map_err(|_| disk::Error::Io)?;
                piece.copy_from_slice(staging);
            }
            Ok(())
        })();
        self.bounce = Some(bounce);
        result
    }

    fn write(&mut self, _lba: u64, _buf: &[u8]) -> disk::Result<()> {
        Err(disk::Error::ReadOnly)
    }

    fn flush(&mut self) -> disk::Result<()> {
        Ok(())
    }
}

/// The tree of our ISO.
pub struct IsoVolume {
    reader: iso9660::Reader<IsoDisk>,
    application: String,
}

impl IsoVolume {
    /// Application id of the volume (`FOSSAI RELEASE 1234`).
    pub fn application(&self) -> &str {
        &self.application
    }

    /// Size of a file of the tree, `None` when it is not there.
    pub fn size_of(&mut self, path: &str) -> Option<u64> {
        let entry = self.reader.lookup(path).ok()?;
        (!entry.dir).then_some(entry.size)
    }

    /// Read from `path` at `offset`; returns the bytes read (0 = end of file).
    pub fn read_at(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, disk::Error> {
        let entry = self.reader.lookup(path)?;
        self.reader.read_at(&entry, offset, buf)
    }
}

/// Find our ISO among the firmware's block devices. With several media the
/// one whose build number equals `build` (the ESP`s `\FREEOS\BUILD`) wins.
pub fn find(build: Option<u32>) -> Option<IsoVolume> {
    let handles = boot::find_handles::<BlockIO>().ok()?;
    let mut best: Option<(bool, IsoVolume)> = None;
    for handle in handles {
        let params = OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
        // SAFETY: `GetProtocol` does not make the loader a consumer of the
        // device, so nothing is disconnected; the protocol is only used for
        // reads and never closed (see `IsoDisk::io`).
        let Ok(io) = (unsafe { boot::open_protocol::<BlockIO>(params, OpenProtocolAttributes::GetProtocol) }) else {
            continue;
        };
        let media = io.media();
        if media.is_logical_partition() || !media.is_media_present() || media.block_size() == 0 {
            continue;
        }
        if !disk::sector_size_supported(media.block_size()) {
            continue;
        }
        let (media_id, block_size, sectors, align) =
            (media.media_id(), media.block_size(), media.last_block().saturating_add(1), media.io_align());
        let bounce = if align > 1 {
            let mut buffer: Vec<u64> = Vec::new();
            if buffer.try_reserve_exact(MAX_TRANSFER / 8).is_err() {
                continue;
            }
            buffer.resize(MAX_TRANSFER / 8, 0);
            Some(buffer.into_boxed_slice())
        } else {
            None
        };
        let device = IsoDisk { io: ManuallyDrop::new(io), media_id, block_size, sectors, bounce };
        let Ok(reader) = iso9660::Reader::open(device) else { continue };
        let application = reader.application().to_string();
        if !application.starts_with("FOSSAI ") {
            continue;
        }
        println!("  [iso] volume {application:?} ({block_size} B blocks)");
        let same = build.is_some_and(|build| application.ends_with(&build.to_string()));
        if best.as_ref().is_none_or(|(old, _)| same && !*old) {
            best = Some((same, IsoVolume { reader, application }));
        }
    }
    best.map(|(_, volume)| volume)
}
