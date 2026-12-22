//! Цель `ntfs` (22.12): том NTFS с чужого диска.
//!
//! Основа — образ, собранный Windows (`crates/disk/testdata/ntfs-win.img.gz`,
//! 64 МиБ). Портить его целиком бессмысленно: метаданные — это загрузочный
//! сектор, первые кластеры (корневой индекс) и MFT в середине тома, а всё
//! остальное — содержимое файлов. Поэтому вход цели — **заплатка**: первые
//! 256 КиБ тома и 2 МиБ с начала MFT подряд, а носитель [`Overlay`] читает
//! основу, подставляя заплатку на свои места, ничего не копируя.

use std::io::Read as _;
use std::sync::OnceLock;

use disk::{BlockDevice, Error, Result};

const FIXTURE: &[u8] = include_bytes!("../../disk/testdata/ntfs-win.img.gz");
/// Раздел образа: с сектора 128.
const PARTITION: usize = 128 * 512;
const HEAD: usize = 256 * 1024;
/// MFT образа — с кластера 0x14fa.
const MFT_AT: usize = 0x14fa * 4096;
const MFT_LEN: usize = 2 * 1024 * 1024;

fn base() -> &'static [u8] {
    static BASE: OnceLock<Vec<u8>> = OnceLock::new();
    BASE.get_or_init(|| {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(FIXTURE).read_to_end(&mut out).expect("ntfs fixture");
        out.split_off(PARTITION)
    })
}

/// Том: основа с заплаткой `patch` (первые [`HEAD`] байт — на начало тома,
/// остальное — на MFT).
struct Overlay<'a> {
    base: &'a [u8],
    patch: &'a [u8],
}

impl BlockDevice for Overlay<'_> {
    fn sector_size(&self) -> u32 {
        512
    }

    fn sector_count(&self) -> u64 {
        (self.base.len() / 512) as u64
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<()> {
        let start = usize::try_from(lba.checked_mul(512).ok_or(Error::OutOfRange)?).map_err(|_| Error::OutOfRange)?;
        let end = start.checked_add(buf.len()).ok_or(Error::OutOfRange)?;
        if end > self.base.len() || buf.len() % 512 != 0 {
            return Err(Error::OutOfRange);
        }
        buf.copy_from_slice(&self.base[start..end]);
        let head = &self.patch[..self.patch.len().min(HEAD)];
        let mft = self.patch.get(HEAD..).unwrap_or(&[]);
        for (at, part) in [(0usize, head), (MFT_AT, mft)] {
            let from = start.max(at);
            let to = end.min(at + part.len());
            if from < to {
                buf[from - start..to - start].copy_from_slice(&part[from - at..to - at]);
            }
        }
        Ok(())
    }

    fn write(&mut self, _lba: u64, _buf: &[u8]) -> Result<()> {
        Err(Error::ReadOnly)
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Образец: нетронутые метаданные образа Windows.
#[must_use]
pub fn seeds() -> Vec<Vec<u8>> {
    let base = base();
    let mut seed = base[..HEAD].to_vec();
    seed.extend_from_slice(&base[MFT_AT..MFT_AT + MFT_LEN]);
    vec![seed]
}

pub fn run(bytes: &[u8]) {
    let base = base();
    let device = Overlay { base, patch: bytes };
    let sectors = device.sector_count();
    let Ok(mut volume) = disk::ntfs::Volume::mount(device, 0, sectors, true) else {
        return;
    };
    let Ok(root) = volume.root() else {
        return;
    };
    // Обход в ширину с бюджетом: каталоги (индексы, B-дерево), файлы
    // (отрезки, сжатие, списки атрибутов), поиск по имени ($UpCase).
    let mut queue = vec![root];
    let mut budget = 300usize;
    let mut buf = vec![0u8; 70_000];
    while let Some(dir) = queue.pop() {
        let Ok(list) = volume.list(&dir) else { continue };
        for node in list {
            if budget == 0 {
                return;
            }
            budget -= 1;
            let _ = volume.lookup(&dir, &node.name.to_uppercase());
            if node.is_dir() {
                queue.push(node);
            } else {
                let _ = volume.refresh(&node);
                let _ = volume.read(&node, 0, &mut buf);
                let _ = volume.read(&node, node.size().saturating_sub(100), &mut buf[..100]);
            }
        }
    }
}

/// Сколько имён в корне тома с заплаткой (для проверки, что образец доходит
/// вглубь: `tests/seeds_deep.rs`).
#[must_use]
pub fn root_entries(bytes: &[u8]) -> usize {
    let base = base();
    let device = Overlay { base, patch: bytes };
    let sectors = device.sector_count();
    let Ok(mut volume) = disk::ntfs::Volume::mount(device, 0, sectors, true) else {
        return 0;
    };
    volume.root().and_then(|root| volume.list(&root)).map_or(0, |list| list.len())
}
