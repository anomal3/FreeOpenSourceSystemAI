//! NTFS в VFS (22.12): флешки и диски Windows — чтение и запись.
//!
//! Сам формат — в `disk::ntfs` (там же хостовые тесты на образе, собранном
//! Windows, и почему реализация своя); здесь — замок тома, узлы VFS, кэш
//! разобранных каталогов и перевод ошибок.
//!
//! Том с «грязным» журналом (Windows не завершила работу) открывается только
//! на чтение — причину говорит [`NtfsFs::read_only_reason`], её показывает
//! уведомление о флешке. Перед первой записью `disk::ntfs` сбрасывает журнал
//! и ставит флаг «грязный»; `writeback`/`sync` (пауза в записи, извлечение,
//! выключение) снимают его.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use disk::ntfs::{self, ReadOnlyReason, Volume};

use crate::block::Shared;
use crate::block::cache::Cached;
use crate::sync::{Mutex, SpinLock};
use crate::vfs::{DirEntry, FileSystem, Metadata, Node, NodeKind, VfsError, VfsResult};

/// Права всех файлов: NTFS хранит ACL Windows, а не права Unix; съёмный
/// диск — общий (как `ntfs-3g` без сопоставления пользователей).
const MODE: u16 = 0o777;
/// Самый большой кусок чтения или записи под замком тома.
const PIECE: usize = 1 << 20;
/// Сколько узлов держит кэш каталогов.
const DIR_CACHE_NODES: usize = 32 * 1024;

type Dev = Cached<Shared>;

/// Разобранный каталог: узлы и индекс имён в прописных буквах.
struct Listing {
    nodes: Vec<ntfs::Node>,
    by_name: BTreeMap<Vec<u16>, usize>,
}

struct DirCache {
    generation: u64,
    nodes: usize,
    dirs: BTreeMap<u64, Arc<Listing>>,
}

struct Inner {
    volume: Mutex<Volume<Dev>>,
    upcase: Vec<u16>,
    /// Номер изменения тома: растёт после каждой записи через этот том.
    generation: AtomicU64,
    dirs: SpinLock<DirCache>,
}

impl Inner {
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn changed(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Имя в прописных буквах UTF-16 — ключ поиска (как сравнивает Windows).
    fn key(&self, name: &str) -> Vec<u16> {
        name.encode_utf16().map(|u| self.upcase.get(usize::from(u)).copied().unwrap_or(u)).collect()
    }

    /// Разобранный каталог: из кэша или с тома (под замком тома).
    fn listing(&self, dir: &ntfs::Node, volume: &mut Volume<Dev>) -> VfsResult<Arc<Listing>> {
        let generation = self.generation();
        {
            let dirs = self.dirs.lock();
            if dirs.generation == generation {
                if let Some(listing) = dirs.dirs.get(&dir.id()) {
                    return Ok(Arc::clone(listing));
                }
            }
        }
        let nodes = volume.list(dir).map_err(convert)?;
        let mut by_name = BTreeMap::new();
        for (index, node) in nodes.iter().enumerate() {
            // Точное имя важнее: два имени, различающиеся регистром
            // (пространство POSIX), — первое по порядку индекса.
            by_name.entry(self.key(&node.name)).or_insert(index);
        }
        let count = nodes.len();
        let listing = Arc::new(Listing { nodes, by_name });
        let mut dirs = self.dirs.lock();
        if dirs.generation != generation || dirs.nodes + count > DIR_CACHE_NODES {
            dirs.dirs.clear();
            dirs.nodes = 0;
            dirs.generation = generation;
        }
        if count <= DIR_CACHE_NODES && dirs.dirs.insert(dir.id(), Arc::clone(&listing)).is_none() {
            dirs.nodes += count;
        }
        Ok(listing)
    }
}

/// Смонтированный том NTFS.
pub struct NtfsFs(Arc<Inner>);

impl NtfsFs {
    /// Открыть том с сектора `first_lba` длиной `sectors`.
    pub fn mount(device: Shared, first_lba: u64, sectors: u64, read_only: bool) -> Result<Self, ntfs::Error> {
        let volume = Volume::mount(Cached::new(device), first_lba, sectors, read_only)?;
        let upcase = volume.upcase_table().to_vec();
        Ok(Self(Arc::new(Inner {
            volume: Mutex::new(volume),
            upcase,
            generation: AtomicU64::new(0),
            dirs: SpinLock::new(DirCache { generation: 0, nodes: 0, dirs: BTreeMap::new() }),
        })))
    }

    #[must_use]
    pub fn label(&self) -> String {
        String::from(self.0.volume.lock().label())
    }

    #[must_use]
    pub fn read_only(&self) -> bool {
        self.0.volume.lock().read_only()
    }

    /// Почему только чтение (`None` — можно писать).
    #[must_use]
    pub fn read_only_reason(&self) -> Option<ReadOnlyReason> {
        self.0.volume.lock().read_only_reason()
    }

    fn node(&self, node: ntfs::Node) -> Box<dyn Node> {
        Box::new(NtfsNode::new(Arc::clone(&self.0), node))
    }

    /// Каталог по пути внутри тома.
    fn directory(&self, path: &str) -> VfsResult<ntfs::Node> {
        let mut volume = self.0.volume.lock();
        let mut node = volume.root().map_err(convert)?;
        for part in crate::vfs::path::components(path)? {
            node = volume.lookup(&node, part).map_err(convert)?;
        }
        if !node.is_dir() {
            return Err(VfsError::WrongKind);
        }
        Ok(node)
    }
}

fn convert(err: ntfs::Error) -> VfsError {
    match err {
        ntfs::Error::Disk(_) => VfsError::Io,
        ntfs::Error::NotNtfs | ntfs::Error::Corrupt | ntfs::Error::Torn => VfsError::Corrupt,
        ntfs::Error::NotFound => VfsError::NotFound,
        ntfs::Error::Exists => VfsError::Exists,
        ntfs::Error::NotEmpty => VfsError::NotEmpty,
        ntfs::Error::NotDir | ntfs::Error::IsDir => VfsError::WrongKind,
        ntfs::Error::BadName => VfsError::BadPath,
        ntfs::Error::NoSpace | ntfs::Error::RecordFull => VfsError::NoSpace,
        ntfs::Error::ReadOnly => VfsError::ReadOnly,
        ntfs::Error::Encrypted => VfsError::PermissionDenied,
        ntfs::Error::Compressed | ntfs::Error::Unsupported => VfsError::Unsupported,
    }
}

fn now() -> u64 {
    crate::time::now_unix().unwrap_or(0)
}

impl FileSystem for NtfsFs {
    fn name(&self) -> &'static str {
        "NTFS"
    }

    fn busy(&self) -> bool {
        self.0.volume.is_locked()
    }

    fn root(&self) -> VfsResult<Box<dyn Node>> {
        let root = self.0.volume.lock().root().map_err(convert)?;
        Ok(self.node(root))
    }

    fn space(&self) -> Option<(u64, u64)> {
        Some(self.0.volume.lock().space())
    }

    fn label(&self) -> Option<String> {
        let label = self.label();
        (!label.is_empty()).then_some(label)
    }

    fn rename(&self, old: &str, new: &str) -> VfsResult<()> {
        let (old_parent, old_name) = super::split_parent(old)?;
        let (new_parent, new_name) = super::split_parent(new)?;
        let old_trim = old.trim_end_matches('/');
        if new.starts_with(old_trim) && new[old_trim.len()..].starts_with('/') {
            return Err(VfsError::BadPath);
        }
        let from = self.directory(old_parent)?;
        let to = self.directory(new_parent)?;
        let mut volume = self.0.volume.lock();
        let result = volume.rename(&from, old_name, &to, new_name, now()).map_err(convert);
        self.0.changed();
        result
    }

    fn link(&self, old: &str, new: &str) -> VfsResult<()> {
        let (old_parent, old_name) = super::split_parent(old)?;
        let (new_parent, new_name) = super::split_parent(new)?;
        let from = self.directory(old_parent)?;
        let to = self.directory(new_parent)?;
        let mut volume = self.0.volume.lock();
        let node = volume.lookup(&from, old_name).map_err(convert)?;
        let result = volume.link(&node, &to, new_name, now()).map_err(convert);
        self.0.changed();
        result
    }

    /// Выключение и перезагрузка: том закрывается чисто.
    fn sync(&self) -> VfsResult<()> {
        self.0.volume.lock().close().map_err(convert)
    }

    /// Записи и так идут на носитель сразу; здесь — сброс кэша носителя и
    /// снятие пометки «грязный», чтобы выдернутый после паузы диск был чист.
    fn writeback(&self) -> VfsResult<()> {
        self.0.volume.lock().clean().map_err(convert)
    }

    fn fsync(&self) -> VfsResult<()> {
        self.0.volume.lock().flush().map_err(convert)
    }

    /// `sync` и извлечение (`usb eject` зовёт `flush_all`): к возврату том
    /// на носителе и не помечен грязным.
    fn flush_now(&self) -> VfsResult<()> {
        self.0.volume.lock().clean().map_err(convert)
    }
}

/// Файл или каталог тома.
struct NtfsNode {
    fs: Arc<Inner>,
    /// Снимок узла и номер изменения тома, при котором он снят.
    node: SpinLock<(ntfs::Node, u64)>,
}

impl NtfsNode {
    fn new(fs: Arc<Inner>, node: ntfs::Node) -> Self {
        let generation = fs.generation();
        Self { fs, node: SpinLock::new((node, generation)) }
    }

    fn snapshot(&self) -> ntfs::Node {
        self.node.lock().0.clone()
    }

    fn store(&self, node: ntfs::Node) {
        *self.node.lock() = (node, self.fs.generation());
    }

    /// Свежий узел (под замком тома): перечитать, если том менялся.
    fn fresh(&self, volume: &mut Volume<Dev>) -> VfsResult<ntfs::Node> {
        let generation = self.fs.generation();
        {
            let guard = self.node.lock();
            if guard.1 == generation {
                return Ok(guard.0.clone());
            }
        }
        let node = volume.refresh(&self.snapshot()).map_err(convert)?;
        *self.node.lock() = (node.clone(), generation);
        Ok(node)
    }

    fn fresh_unlocked(&self) -> VfsResult<ntfs::Node> {
        {
            let guard = self.node.lock();
            if guard.1 == self.fs.generation() {
                return Ok(guard.0.clone());
            }
        }
        let mut volume = self.fs.volume.lock();
        self.fresh(&mut volume)
    }

    fn child(&self, node: ntfs::Node) -> Box<dyn Node> {
        Box::new(NtfsNode::new(Arc::clone(&self.fs), node))
    }

    fn listing(&self) -> VfsResult<(ntfs::Node, Arc<Listing>)> {
        let mut volume = self.fs.volume.lock();
        let node = self.fresh(&mut volume)?;
        if !node.is_dir() {
            return Err(VfsError::WrongKind);
        }
        let listing = self.fs.listing(&node, &mut volume)?;
        Ok((node, listing))
    }

    /// Запись под замком тома; узел — новый снимок.
    fn modify(&self, op: impl FnOnce(&mut Volume<Dev>, &ntfs::Node) -> Result<ntfs::Node, ntfs::Error>) -> VfsResult<()> {
        let mut volume = self.fs.volume.lock();
        let current = self.fresh(&mut volume)?;
        let result = op(&mut volume, &current).map_err(convert);
        self.fs.changed();
        self.store(result?);
        Ok(())
    }
}

fn metadata_of(node: &ntfs::Node) -> Metadata {
    let kind = if node.is_dir() { NodeKind::Directory } else { NodeKind::File };
    Metadata { kind, size: node.size(), mode: MODE, uid: 0, gid: 0, mtime: node.modified.min(u64::from(u32::MAX)) as u32 }
}

impl Node for NtfsNode {
    fn metadata(&self) -> Metadata {
        match self.fresh_unlocked() {
            Ok(node) => metadata_of(&node),
            Err(_) => metadata_of(&self.snapshot()),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        let mut done = 0usize;
        while done < buf.len() {
            let take = (buf.len() - done).min(PIECE);
            let mut volume = self.fs.volume.lock();
            let node = self.fresh(&mut volume)?;
            let read = volume.read(&node, offset + done as u64, &mut buf[done..done + take]).map_err(convert)?;
            drop(volume);
            done += read;
            if read < take {
                break;
            }
        }
        Ok(done)
    }

    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        let (_, listing) = self.listing()?;
        Ok(listing
            .nodes
            .iter()
            .map(|entry| {
                let meta = metadata_of(entry);
                DirEntry { name: entry.name.clone(), kind: meta.kind, size: meta.size, mode: meta.mode, uid: 0, gid: 0, mtime: meta.mtime }
            })
            .collect())
    }

    fn lookup(&self, name: &str) -> VfsResult<Box<dyn Node>> {
        if name == "." {
            let node = self.fresh_unlocked()?;
            return Ok(self.child(node));
        }
        let mut volume = self.fs.volume.lock();
        let dir = self.fresh(&mut volume)?;
        if !dir.is_dir() {
            return Err(VfsError::WrongKind);
        }
        let listing = self.fs.listing(&dir, &mut volume)?;
        let index = *listing.by_name.get(&self.fs.key(name)).ok_or(VfsError::NotFound)?;
        // Размер из индекса мог отстать — узел из записи MFT.
        let node = volume.refresh(&listing.nodes[index]).map_err(convert)?;
        drop(volume);
        Ok(self.child(node))
    }

    fn write_at(&self, offset: u64, data: &[u8]) -> VfsResult<usize> {
        let mut done = 0usize;
        while done < data.len() {
            let take = (data.len() - done).min(PIECE);
            let at = offset + done as u64;
            self.modify(|volume, node| volume.write(node, at, &data[done..done + take], now()))?;
            done += take;
        }
        Ok(data.len())
    }

    fn truncate(&self, size: u64) -> VfsResult<()> {
        self.modify(|volume, node| volume.truncate(node, size, now()))
    }

    /// Прав Unix NTFS не хранит — принять молча, как `ntfs-3g`.
    fn chmod(&self, _mode: u16) -> VfsResult<()> {
        Ok(())
    }

    fn times(&self) -> crate::vfs::Times {
        let node = self.fresh_unlocked().unwrap_or_else(|_| self.snapshot());
        let clip = |seconds: u64| seconds.min(u64::from(u32::MAX)) as u32;
        crate::vfs::Times { mtime: clip(node.modified), atime: clip(node.accessed), ctime: clip(node.created) }
    }

    fn set_times(&self, atime: Option<u32>, mtime: Option<u32>) -> VfsResult<()> {
        self.modify(|volume, node| volume.set_times(node, atime.map(u64::from), mtime.map(u64::from)))
    }

    fn create(&self, name: &str, _mode: u16, _uid: u32, _gid: u32) -> VfsResult<Box<dyn Node>> {
        let mut volume = self.fs.volume.lock();
        let dir = self.fresh(&mut volume)?;
        let result = volume.create(&dir, name, false, now()).map_err(convert);
        self.fs.changed();
        drop(volume);
        Ok(self.child(result?))
    }

    fn mkdir(&self, name: &str, _mode: u16, _uid: u32, _gid: u32) -> VfsResult<Box<dyn Node>> {
        let mut volume = self.fs.volume.lock();
        let dir = self.fresh(&mut volume)?;
        let result = volume.create(&dir, name, true, now()).map_err(convert);
        self.fs.changed();
        drop(volume);
        Ok(self.child(result?))
    }

    fn unlink(&self, name: &str) -> VfsResult<()> {
        let mut volume = self.fs.volume.lock();
        let dir = self.fresh(&mut volume)?;
        let result = volume.remove(&dir, name, false, now()).map_err(convert);
        self.fs.changed();
        result
    }

    fn rmdir(&self, name: &str) -> VfsResult<()> {
        let mut volume = self.fs.volume.lock();
        let dir = self.fresh(&mut volume)?;
        let result = volume.remove(&dir, name, true, now()).map_err(convert);
        self.fs.changed();
        result
    }

    fn file_id(&self) -> Option<(usize, u64)> {
        Some((Arc::as_ptr(&self.fs) as *const () as usize, self.snapshot().id()))
    }
}
