//! Образ флешки для сценария `usbstick` (фаза 68n).
//!
//! Как у купленной флешки: таблица MBR, один раздел FAT32 (тип `0x0C`) с
//! сектора 2048. На нём короткий текст, большой файл и ещё один текст **за**
//! большим — его кластеры лежат в десятке мегабайт от начала, и прочитать его
//! значит верно адресовать далёкие сектора, а не только первые.

use std::path::Path;

use anyhow::{Result, anyhow};
use disk::{fat32, iso9660};
use disk::gpt::Range;

/// Содержимое `HELLO.TXT`.
pub const HELLO: &str = "hello from a usb stick";
/// Содержимое `LATE.TXT`.
pub const LATE: &str = "read from far into the stick";
/// Размер `BIG.BIN`.
pub const BIG: usize = 8 * 1024 * 1024;
/// Размер `MID.BIN` (21.12): копия в несколько команд по 64 КиБ - запись
/// флешки на EHCI, где QEMU отвечает на каждую передачу кадрами таймера.
pub const MID: usize = 256 * 1024;

const SIZE_MIB: u64 = 64;
const FIRST_LBA: u64 = 2048;

/// Собрать образ в `path`.
pub fn build(path: &Path) -> Result<()> {
    let sectors = SIZE_MIB * 2048;
    let mut dev = disk::MemDisk::new(sectors).ok_or_else(|| anyhow!("образ флешки не создаётся"))?;
    let options = fat32::FormatOptions {
        label: "FREEOSUSB",
        volume_id: 0x6868_0068,
        timestamp: fat32::Timestamp::new(2026, 10, 18, 12, 0, 0),
    };
    let range = Range { first_lba: FIRST_LBA, last_lba: sectors - 1 };
    let fail = |err: disk::Error| anyhow!("флешка: {err}");
    let mut volume = fat32::format(&mut dev, range, &options).map_err(fail)?;
    volume.write_file_path(&mut dev, "HELLO.TXT", HELLO.as_bytes()).map_err(fail)?;
    let big: Vec<u8> = (0..BIG).map(|index| (index % 251) as u8).collect();
    volume.write_file_path(&mut dev, "DOCS/BIG.BIN", &big).map_err(fail)?;
    volume.write_file_path(&mut dev, "DOCS/LATE.TXT", LATE.as_bytes()).map_err(fail)?;
    let mid: Vec<u8> = (0..MID).map(|index| (index * 7 % 253) as u8).collect();
    volume.write_file_path(&mut dev, "DOCS/MID.BIN", &mid).map_err(fail)?;
    volume.finish(&mut dev).map_err(fail)?;

    let mut bytes = dev.into_vec();
    // Запись MBR: раздел FAT32 с адресацией LBA (тип 0x0C).
    let entry = 446;
    bytes[entry + 4] = 0x0C;
    bytes[entry + 8..entry + 12].copy_from_slice(&(FIRST_LBA as u32).to_le_bytes());
    bytes[entry + 12..entry + 16].copy_from_slice(&((sectors - FIRST_LBA) as u32).to_le_bytes());
    bytes[510] = 0x55;
    bytes[511] = 0xAA;
    std::fs::write(path, bytes).map_err(|err| anyhow!("{}: {err}", path.display()))
}

/// Образ внешнего диска exFAT для сценария `exfat` (20.11): как SSD Романа —
/// GPT, один раздел «Basic data» с сектора 2048, exFAT с меткой `Z7S`.
/// Собран чужими `mkfs.exfat` и `exfat-fuse` (см. `disk::exfat::tests`), а не
/// нашим писателем: читать надо то, что пишут другие.
pub fn build_exfat(path: &Path) -> Result<()> {
    use std::io::Read as _;
    const IMAGE: &[u8] = include_bytes!("../../../crates/disk/testdata/exfat-z7s.img.gz");
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(IMAGE)
        .read_to_end(&mut bytes)
        .map_err(|err| anyhow!("образ exFAT не распаковывается: {err}"))?;
    std::fs::write(path, bytes).map_err(|err| anyhow!("{}: {err}", path.display()))
}

/// NTFS stick for `ntfs-stick` (22.12): the image Windows made (Windows PE,
/// `format fs=ntfs`, MBR, partition from sector 128; see
/// `crates/disk/src/ntfs/tests.rs`), unpacked afresh - the guest writes to it.
pub fn build_ntfs(path: &Path) -> Result<()> {
    use std::io::Read as _;
    const IMAGE: &[u8] = include_bytes!("../../../crates/disk/testdata/ntfs-win.img.gz");
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(IMAGE)
        .read_to_end(&mut bytes)
        .map_err(|err| anyhow!("образ NTFS не распаковывается: {err}"))?;
    std::fs::write(path, bytes).map_err(|err| anyhow!("{}: {err}", path.display()))
}

/// A Ventoy stick for the scenario `iso-ventoy` (11.12, ThinkPad P52): MBR,
/// partition 1 exFAT `Ventoy` from sector 2048 with ISO files, partition 2 a
/// small `VTOYEFI` (type 0xEF; Ventoy's own FAT16 boot files - here zeros:
/// the kernel stops at the first volume that opens).
///
/// On the exFAT: `Fedora-Workstation-Live-x86_64.iso` (a foreign ISO 9660),
/// `FossAi_0.9.1_x86_64_release.iso` (an old FossAi medium: application id
/// `FOSSAI RELEASE 0` and a `FREEOS` directory, no packages; build 0, not 1:
/// a fresh CI checkout builds number 1, and on a tie the kernel kept the first
/// file found - this empty one, CI 17.12) and the real
/// release ISO of the run in the first-level directory `OS\` - the kernel
/// must look into directories and take the medium of its own build.
pub fn build_ventoy(path: &Path, iso: &Path) -> Result<()> {
    use std::io::Read as _;

    const MIB: u64 = 1024 * 1024;
    const SECTOR: u64 = 512;
    const FIRST_LBA: u64 = 2048;
    const EFI_MIB: u64 = 32;
    // 2026-12-11 12:00 UTC.
    const NOW: u64 = 1_796_990_400;

    let foreign = iso9660::build(&iso9660::Options {
        label: "FEDORA_WS_LIVE",
        application: "FEDORA WORKSTATION LIVE",
        boot_image: &[0u8; 2048],
        files: &[("LIVEOS/README.TXT", b"not a FossAi medium".as_slice())],
    });
    let old = iso9660::build(&iso9660::Options {
        label: "FOSSAI",
        application: "FOSSAI RELEASE 0",
        boot_image: &[0u8; 2048],
        files: &[("FREEOS/BUILD", b"0".as_slice()), ("README.TXT", b"an old FossAi medium".as_slice())],
    });
    let iso_len = std::fs::metadata(iso).map_err(|err| anyhow!("{}: {err}", iso.display()))?.len();
    let data = iso_len + (foreign.len() + old.len()) as u64;
    let part_sectors = (data + 64 * MIB).div_ceil(MIB) * MIB / SECTOR;
    let efi_first = FIRST_LBA + part_sectors;
    let efi_sectors = EFI_MIB * MIB / SECTOR;
    let total = efi_first + efi_sectors;

    let _ = std::fs::remove_file(path);
    let file = std::fs::File::create(path).map_err(|err| anyhow!("{}: {err}", path.display()))?;
    file.set_len(total * SECTOR).map_err(|err| anyhow!("{}: {err}", path.display()))?;
    drop(file);
    let mut dev = crate::diskfile::DiskFile::open(path, SECTOR as u32)?;

    // MBR: exFAT (0x07) and the EFI partition (0xEF), as Ventoy lays it out.
    let mut mbr = vec![0u8; SECTOR as usize];
    for (index, (kind, first, count)) in [(0x07u8, FIRST_LBA, part_sectors), (0xEF, efi_first, efi_sectors)].iter().enumerate() {
        let at = 446 + index * 16;
        mbr[at + 4] = *kind;
        mbr[at + 8..at + 12].copy_from_slice(&(*first as u32).to_le_bytes());
        mbr[at + 12..at + 16].copy_from_slice(&(*count as u32).to_le_bytes());
    }
    mbr[446] = 0x80;
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    let fail = |err: disk::Error| anyhow!("Ventoy stick: {err}");
    disk::BlockDevice::write(&mut dev, 0, &mbr).map_err(fail)?;

    format_exfat(&mut dev, FIRST_LBA, part_sectors, "Ventoy")?;
    let efail = |err: disk::exfat::Error| anyhow!("Ventoy stick, exFAT: {err}");
    let mut volume = disk::exfat::Volume::mount(dev, FIRST_LBA, part_sectors, false).map_err(efail)?;
    let root = volume.root();
    let os = volume.create(&root, "OS", true, NOW).map_err(efail)?;
    for (name, bytes) in [("Fedora-Workstation-Live-x86_64.iso", &foreign), ("FossAi_0.9.1_x86_64_release.iso", &old)] {
        let root = volume.root();
        let node = volume.create(&root, name, false, NOW).map_err(efail)?;
        volume.write(&node, 0, bytes, NOW).map_err(efail)?;
    }
    let mut node = volume.create(&os, "FossAi_test_x86_64_release.iso", false, NOW).map_err(efail)?;
    let mut source = std::fs::File::open(iso).map_err(|err| anyhow!("{}: {err}", iso.display()))?;
    let mut piece = vec![0u8; 32 * MIB as usize];
    let mut at = 0u64;
    loop {
        let mut got = 0;
        while got < piece.len() {
            let n = source.read(&mut piece[got..]).map_err(|err| anyhow!("{}: {err}", iso.display()))?;
            if n == 0 {
                break;
            }
            got += n;
        }
        if got == 0 {
            break;
        }
        node = volume.write(&node, at, &piece[..got], NOW).map_err(efail)?;
        at += got as u64;
    }
    if !node.data.contiguous {
        return Err(anyhow!("Ventoy stick: the ISO file is not contiguous (Ventoy requires it)"));
    }
    volume.close().map_err(efail)?;
    Ok(())
}

/// A stick written by Rufus in its default "ISO image" mode (14.12, bug 15,
/// the Sony VAIO): MBR, one FAT32 partition from sector 2048, the ISO 9660
/// tree of `iso` copied onto it as files - no ISO 9660 volume anywhere.
/// The packages (`FREEOS/PKG`) are left out: the boot does not need them and
/// they would only make the image big. Without `system` the kernel and the
/// initrd are left out too and `FREEOS/DISPLAY.CFG` asks the live loader for
/// 1024x768 (the mode the Sony came back in): nothing to boot, the loader
/// switches the mode and returns to the start window.
pub fn build_rufus(path: &Path, iso: &Path, system: bool) -> Result<()> {
    const MIB: u64 = 1024 * 1024;
    const SECTOR: u64 = 512;

    let fail = |err: disk::Error| anyhow!("Rufus stick: {err}");
    let source = crate::diskfile::DiskFile::open(iso, 2048)?;
    let mut reader = iso9660::Reader::open(source).map_err(fail)?;
    let mut files: Vec<(String, iso9660::Entry)> = Vec::new();
    let mut dirs = vec![(String::new(), reader.root())];
    while let Some((prefix, dir)) = dirs.pop() {
        for (name, entry) in reader.list(&dir).map_err(fail)? {
            let full = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            if full == "FREEOS/PKG" {
                continue;
            }
            if entry.dir {
                dirs.push((full, entry));
            } else if system || !matches!(full.as_str(), "FREEOS/KERNEL.ELF" | "FREEOS/INITRD.IMG") {
                files.push((full, entry));
            }
        }
    }
    let data: u64 = files.iter().map(|(_, entry)| entry.size).sum();
    let part_sectors = (data + 96 * MIB).div_ceil(MIB) * MIB / SECTOR;
    let total = FIRST_LBA + part_sectors;

    let _ = std::fs::remove_file(path);
    let file = std::fs::File::create(path).map_err(|err| anyhow!("{}: {err}", path.display()))?;
    file.set_len(total * SECTOR).map_err(|err| anyhow!("{}: {err}", path.display()))?;
    drop(file);
    let mut dev = crate::diskfile::DiskFile::open(path, SECTOR as u32)?;
    let options = fat32::FormatOptions {
        label: "FOSSAI",
        volume_id: 0x1412_2026,
        timestamp: fat32::Timestamp::new(2026, 12, 14, 12, 0, 0),
    };
    let range = Range { first_lba: FIRST_LBA, last_lba: total - 1 };
    let mut volume = fat32::format(&mut dev, range, &options).map_err(fail)?;
    for (name, entry) in &files {
        let mut bytes = vec![0u8; entry.size as usize];
        let mut at = 0usize;
        while at < bytes.len() {
            let got = reader.read_at(entry, at as u64, &mut bytes[at..]).map_err(fail)?;
            if got == 0 {
                return Err(anyhow!("Rufus stick: {name} ends early"));
            }
            at += got;
        }
        if !system && name == "FREEOS/DISPLAY.CFG" {
            bytes.fill(b' ');
            bytes[..9].copy_from_slice(b"1024x768\n");
        }
        volume.write_file_path(&mut dev, name, &bytes).map_err(fail)?;
    }
    volume.finish(&mut dev).map_err(fail)?;

    let mut mbr = vec![0u8; SECTOR as usize];
    mbr[446] = 0x80;
    mbr[446 + 4] = 0x0C;
    mbr[446 + 8..446 + 12].copy_from_slice(&(FIRST_LBA as u32).to_le_bytes());
    mbr[446 + 12..446 + 16].copy_from_slice(&(part_sectors as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    disk::BlockDevice::write(&mut dev, 0, &mbr).map_err(fail)?;
    disk::BlockDevice::flush(&mut dev).map_err(fail)?;
    println!(
        "  Rufus stick: {} file(s), {} MiB{}",
        files.len(),
        data / MIB,
        if system { "" } else { ", no kernel/initrd, DISPLAY.CFG 1024x768" }
    );
    Ok(())
}

/// An exFAT stick (as sold: MBR, one partition) with `files` in its root, long
/// names and all (23.12, `driver-wl-offline`): what a person carries from
/// another computer.
pub fn build_files(path: &Path, files: &[(&str, Vec<u8>)]) -> Result<()> {
    const SECTORS: u64 = SIZE_MIB * 2048;
    // 2026-12-23 12:00 UTC.
    const NOW: u64 = 1_798_027_200;
    let _ = std::fs::remove_file(path);
    let file = std::fs::File::create(path).map_err(|err| anyhow!("{}: {err}", path.display()))?;
    file.set_len(SECTORS * 512).map_err(|err| anyhow!("{}: {err}", path.display()))?;
    drop(file);
    let mut dev = crate::diskfile::DiskFile::open(path, 512)?;
    let mut mbr = vec![0u8; 512];
    mbr[446 + 4] = 0x07;
    mbr[446 + 8..446 + 12].copy_from_slice(&(FIRST_LBA as u32).to_le_bytes());
    mbr[446 + 12..446 + 16].copy_from_slice(&((SECTORS - FIRST_LBA) as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    disk::BlockDevice::write(&mut dev, 0, &mbr).map_err(|err| anyhow!("stick: {err}"))?;
    format_exfat(&mut dev, FIRST_LBA, SECTORS - FIRST_LBA, "FLASHKA")?;
    let fail = |err: disk::exfat::Error| anyhow!("stick, exFAT: {err}");
    let mut volume = disk::exfat::Volume::mount(dev, FIRST_LBA, SECTORS - FIRST_LBA, false).map_err(fail)?;
    for (name, bytes) in files {
        let root = volume.root();
        let node = volume.create(&root, name, false, NOW).map_err(fail)?;
        volume.write(&node, 0, bytes, NOW).map_err(fail)?;
    }
    volume.close().map_err(fail)
}

/// Format an exFAT volume (one FAT, 128 KiB clusters, sectors of 512) of
/// `sectors` sectors at `base`: boot region and its backup with the checksum,
/// FAT, allocation bitmap, up-case table (ASCII letters; compressed runs for
/// the rest) and the root directory with the label, bitmap and up-case entries.
fn format_exfat(dev: &mut crate::diskfile::DiskFile, base: u64, sectors: u64, label: &str) -> Result<()> {
    use disk::BlockDevice as _;

    const BPS: u64 = 512;
    const SPC_SHIFT: u8 = 8;
    const SPC: u64 = 1 << SPC_SHIFT;
    const CLUSTER: u64 = BPS * SPC;
    let fail = |err: disk::Error| anyhow!("exFAT format: {err}");

    let fat_offset: u64 = 2048;
    // FAT length from an upper bound on the clusters, aligned to a cluster.
    let max_clusters = sectors / SPC;
    let fat_length = ((max_clusters + 2) * 4).div_ceil(BPS).div_ceil(SPC) * SPC;
    let heap_offset = (fat_offset + fat_length).div_ceil(SPC) * SPC;
    let cluster_count = (sectors - heap_offset) / SPC;

    // Clusters: bitmap from 2, then the up-case table, then the root.
    let bitmap_len = cluster_count.div_ceil(8);
    let bitmap_clusters = bitmap_len.div_ceil(CLUSTER);
    let mut upcase: Vec<u16> = vec![0xFFFF, u16::from(b'a')];
    upcase.extend((u16::from(b'a')..=u16::from(b'z')).map(|c| c - 32));
    upcase.extend([0xFFFF, (0x1_0000u32 - u32::from(b'z') - 1) as u16]);
    let upcase_bytes: Vec<u8> = upcase.iter().flat_map(|w| w.to_le_bytes()).collect();
    let upcase_cluster = 2 + bitmap_clusters as u32;
    let root_cluster = upcase_cluster + 1;
    let used = u64::from(root_cluster) - 1;

    let write_at = |dev: &mut crate::diskfile::DiskFile, sector: u64, bytes: &[u8]| -> Result<()> {
        let mut padded = bytes.to_vec();
        padded.resize(bytes.len().div_ceil(BPS as usize) * BPS as usize, 0);
        dev.write(base + sector, &padded).map_err(fail)
    };
    let cluster_sector = |cluster: u64| heap_offset + (cluster - 2) * SPC;

    // Boot region: main boot sector, 8 extended, OEM, reserved, checksum.
    let mut region = vec![0u8; 12 * BPS as usize];
    {
        let boot = &mut region[..BPS as usize];
        boot[0..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
        boot[3..11].copy_from_slice(b"EXFAT   ");
        boot[64..72].copy_from_slice(&base.to_le_bytes());
        boot[72..80].copy_from_slice(&sectors.to_le_bytes());
        boot[80..84].copy_from_slice(&(fat_offset as u32).to_le_bytes());
        boot[84..88].copy_from_slice(&(fat_length as u32).to_le_bytes());
        boot[88..92].copy_from_slice(&(heap_offset as u32).to_le_bytes());
        boot[92..96].copy_from_slice(&(cluster_count as u32).to_le_bytes());
        boot[96..100].copy_from_slice(&root_cluster.to_le_bytes());
        boot[100..104].copy_from_slice(&0x7E57_1211u32.to_le_bytes());
        boot[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
        boot[108] = 9;
        boot[109] = SPC_SHIFT;
        boot[110] = 1;
        boot[111] = 0x80;
        boot[112] = 0xFF;
        boot[510] = 0x55;
        boot[511] = 0xAA;
    }
    for sector in 1..9 {
        let end = (sector + 1) * BPS as usize;
        region[end - 2] = 0x55;
        region[end - 1] = 0xAA;
    }
    let mut sum: u32 = 0;
    for (index, byte) in region[..11 * BPS as usize].iter().enumerate() {
        if matches!(index, 106 | 107 | 112) {
            continue;
        }
        sum = (if sum & 1 != 0 { 0x8000_0000 } else { 0 }) + (sum >> 1) + u32::from(*byte);
    }
    for word in region[11 * BPS as usize..].chunks_exact_mut(4) {
        word.copy_from_slice(&sum.to_le_bytes());
    }
    write_at(dev, 0, &region)?;
    write_at(dev, 12, &region)?;

    // FAT: media and reserved entries, chains of the bitmap, up-case, root.
    let mut fat = vec![0u8; ((u64::from(root_cluster) + 1) * 4) as usize];
    let mut set = |cluster: u32, value: u32| {
        let at = cluster as usize * 4;
        fat[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    set(0, 0xFFFF_FFF8);
    set(1, 0xFFFF_FFFF);
    for cluster in 2..upcase_cluster {
        set(cluster, if cluster + 1 == upcase_cluster { 0xFFFF_FFFF } else { cluster + 1 });
    }
    set(upcase_cluster, 0xFFFF_FFFF);
    set(root_cluster, 0xFFFF_FFFF);
    write_at(dev, fat_offset, &fat)?;

    // Bitmap: the clusters taken above.
    let mut bitmap = vec![0u8; bitmap_len as usize];
    for cluster in 0..used {
        bitmap[(cluster / 8) as usize] |= 1 << (cluster % 8);
    }
    write_at(dev, cluster_sector(2), &bitmap)?;
    write_at(dev, cluster_sector(u64::from(upcase_cluster)), &upcase_bytes)?;

    // Root directory: label, bitmap, up-case; the rest of the cluster zero.
    let mut root = vec![0u8; CLUSTER as usize];
    let units: Vec<u16> = label.encode_utf16().take(11).collect();
    root[0] = 0x83;
    root[1] = units.len() as u8;
    for (index, unit) in units.iter().enumerate() {
        root[2 + 2 * index..4 + 2 * index].copy_from_slice(&unit.to_le_bytes());
    }
    root[32] = 0x81;
    root[32 + 20..32 + 24].copy_from_slice(&2u32.to_le_bytes());
    root[32 + 24..32 + 32].copy_from_slice(&bitmap_len.to_le_bytes());
    let mut table_sum: u32 = 0;
    for byte in &upcase_bytes {
        table_sum = (if table_sum & 1 != 0 { 0x8000_0000 } else { 0 }) + (table_sum >> 1) + u32::from(*byte);
    }
    root[64] = 0x82;
    root[64 + 4..64 + 8].copy_from_slice(&table_sum.to_le_bytes());
    root[64 + 20..64 + 24].copy_from_slice(&upcase_cluster.to_le_bytes());
    root[64 + 24..64 + 32].copy_from_slice(&(upcase_bytes.len() as u64).to_le_bytes());
    write_at(dev, cluster_sector(u64::from(root_cluster)), &root)?;
    dev.flush().map_err(fail)
}
