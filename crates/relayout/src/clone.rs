//! Том слота, переписанный файл за файлом в новый, меньший.
//!
//! Установщик форматировал слот A во всю треть диска: копии суперблока и карты
//! групп лежат по всему разделу, а таблица групп у большого тома занимает
//! столько блоков, что `ext2::resize` вдвое меньшим его не сделает. Новый том с
//! теми же файлами проще и ничего не портит в исходном.

use alloc::string::String;
use alloc::vec::Vec;

use disk::BlockDevice;
use ext2::{Editor, Ext2, FileType, Inode};

use crate::Error;

const BUFFER: usize = 1024 * 1024;

/// Каталог пакетов в корне слота.
pub(crate) const PACKAGES: &str = "media";

pub(crate) fn zeroed(len: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(len).map_err(|_| ext2::Error::NoMemory)?;
    out.resize(len, 0);
    Ok(out)
}

/// Узел исходного тома: номер в нём, номер каталога в новом, имя.
struct Work {
    number: u32,
    parent: u32,
    name: String,
}

/// Переписать том с `from` в новый на `to` (`sectors` секторов) и сверить.
/// Исходный том только читается. `bare` — без содержимого [`PACKAGES`] (сам
/// каталог остаётся: он точка монтирования).
pub(crate) fn tree(dev: &mut dyn BlockDevice, from: u64, to: u64, sectors: u64, bare: bool, tell: &mut dyn FnMut(u32)) -> Result<(), Error> {
    let source = Ext2::mount(dev, from)?;
    let mut raw = zeroed(4096)?;
    dev.read(from, &mut raw)?;
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&raw[1024 + 104..1024 + 120]);
    let time = Ext2::write_time(dev, from)?;
    let label = Ext2::label(dev, from)?;
    let root = source.root(dev)?;
    let skipped = if bare { source.lookup(dev, &root, PACKAGES)?.map(|entry| entry.inode) } else { None };

    // Сначала обход: объём для хода и отказ на том, чего здесь не ждут.
    let mut total = 0u64;
    let mut stack = Vec::new();
    push(&mut stack, root.number)?;
    while let Some(number) = stack.pop() {
        let node = source.inode(dev, number)?;
        match node.kind {
            FileType::Directory if Some(number) == skipped => {}
            FileType::Directory => {
                for entry in source.list(dev, &node)? {
                    push(&mut stack, entry.inode)?;
                }
            }
            FileType::Regular => total += node.size,
            // Ссылок и устройств в образе системы нет; встретились — не
            // угадываем.
            FileType::Other => return Err(ext2::Error::Unsupported.into()),
        }
    }
    let all = (total * 2).max(1);
    let mut done = 0u64;

    let mut fresh = ext2::format(dev, to, sectors, &ext2::FormatOptions { label: &label, uuid, time })?;
    fresh.mark_dirty(dev)?;
    fresh.set_mode(dev, ext2::ROOT_INODE, root.mode)?;
    let mut buffer = zeroed(BUFFER)?;
    let mut work = Vec::new();
    for entry in source.list(dev, &root)? {
        push(&mut work, Work { number: entry.inode, parent: ext2::ROOT_INODE, name: entry.name })?;
    }
    while let Some(item) = work.pop() {
        let node = source.inode(dev, item.number)?;
        if node.kind == FileType::Directory {
            let number = match fresh.lookup(dev, item.parent, &item.name)? {
                // `lost+found` форматировщик завёл сам.
                Some((number, _)) => number,
                None => fresh.mkdir(dev, item.parent, &item.name, node.mode, node.uid, node.gid)?,
            };
            if Some(item.number) != skipped {
                for entry in source.list(dev, &node)? {
                    push(&mut work, Work { number: entry.inode, parent: number, name: entry.name })?;
                }
            }
            continue;
        }
        let number = fresh.create(dev, item.parent, &item.name, node.mode, node.uid, node.gid)?;
        copy_file(dev, &source, &node, &mut fresh, number, &mut buffer, &mut |bytes| {
            done += bytes;
            tell((done * 1000 / all) as u32);
        })?;
        fresh.set_times(dev, number, Some(node.atime), Some(node.mtime))?;
    }
    fresh.flush_everywhere(dev)?;
    fresh.mark_clean(dev)?;
    dev.flush()?;
    drop(fresh);

    // Сверка: структура тома и каждый файл — чтением с диска.
    if !ext2::check(dev, to, ext2::Fix::Nothing)?.is_clean() {
        return Err(Error::Verify);
    }
    let copy = Ext2::mount(dev, to)?;
    let mut back = zeroed(BUFFER)?;
    let mut pairs = Vec::new();
    push(&mut pairs, (source.root(dev)?, copy.root(dev)?))?;
    while let Some((old, new)) = pairs.pop() {
        if old.kind != new.kind || (old.mode, old.uid, old.gid) != (new.mode, new.uid, new.gid) {
            return Err(Error::Verify);
        }
        if Some(old.number) == skipped {
            continue;
        }
        if old.kind == FileType::Directory {
            let theirs = copy.list(dev, &new)?;
            for entry in source.list(dev, &old)? {
                let twin = theirs.iter().find(|twin| twin.name == entry.name).ok_or(Error::Verify)?;
                push(&mut pairs, (source.inode(dev, entry.inode)?, copy.inode(dev, twin.inode)?))?;
            }
            continue;
        }
        if old.size != new.size {
            return Err(Error::Verify);
        }
        let mut at = 0;
        while at < old.size {
            let got = source.read_at(dev, &old, at, &mut buffer)?;
            if got == 0 || copy.read_at(dev, &new, at, &mut back[..got])? != got || buffer[..got] != back[..got] {
                return Err(Error::Verify);
            }
            at += got as u64;
            done += got as u64;
            tell((done.min(all) * 1000 / all) as u32);
        }
    }
    Ok(())
}

fn copy_file(
    dev: &mut dyn BlockDevice,
    source: &Ext2,
    node: &Inode,
    fresh: &mut Editor,
    number: u32,
    buffer: &mut [u8],
    tell: &mut dyn FnMut(u64),
) -> Result<(), Error> {
    let mut at = 0;
    while at < node.size {
        let got = source.read_at(dev, node, at, buffer)?;
        if got == 0 {
            return Err(ext2::Error::Corrupt.into());
        }
        fresh.write_at(dev, number, at, &buffer[..got])?;
        at += got as u64;
        tell(got as u64);
    }
    Ok(())
}

fn push<T>(list: &mut Vec<T>, value: T) -> Result<(), Error> {
    list.try_reserve(1).map_err(|_| ext2::Error::NoMemory)?;
    list.push(value);
    Ok(())
}
