//! Каталог из двух томов (14.12): `/media` установленной системы.
//!
//! Пакеты `.fpk`, выбранные в установщике, лежат на разделе состояния (слот
//! держит только систему), а в `/media` самого слота кладут файлы старые
//! установки и стенд. Человеку и программам (`pkg`, `drvd`, первая настройка)
//! это один каталог: сначала ищется на верхнем томе (состояние), потом на
//! нижнем (корень слота); список - оба, верхний побеждает при совпадении имён.
//! Новое пишется на верхний.
//!
//! Только для одного каталога-точки: путь глубже уходит целиком в тот том, у
//! которого он нашёлся. Проверка, сброс и место - дело самих томов (они
//! смонтированы и под своими ветками), поэтому здесь они не повторяются.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::vfs::{DirEntry, FileSystem, Metadata, Node, VfsError, VfsResult};

pub struct UnionFs {
    /// Путь точки (`/media`).
    point: &'static str,
    upper: Arc<dyn FileSystem>,
    lower: Arc<dyn FileSystem>,
}

impl UnionFs {
    pub fn new(point: &'static str, upper: Arc<dyn FileSystem>, lower: Arc<dyn FileSystem>) -> Self {
        Self { point, upper, lower }
    }
}

impl FileSystem for UnionFs {
    fn name(&self) -> &'static str {
        self.upper.name()
    }

    /// The walk from the root (`fs::resolve_as`, every permission-checked
    /// open) passes the point through [`UnionRoot`], so it meets both sides.
    fn root(&self) -> VfsResult<Box<dyn Node>> {
        Ok(Box::new(UnionRoot {
            name: self.point.trim_start_matches('/'),
            upper: self.upper.root()?,
            lower: self.lower.root().ok(),
        }))
    }

    fn resolve(&self, path: &str) -> VfsResult<Box<dyn Node>> {
        if path.trim_end_matches('/') == self.point {
            let upper = self.upper.resolve(path)?;
            let lower = self.lower.resolve(path).ok();
            return Ok(Box::new(UnionDir { upper, lower }));
        }
        match self.upper.resolve(path) {
            Err(VfsError::NotFound) => self.lower.resolve(path),
            other => other,
        }
    }

    fn rename(&self, old: &str, new: &str) -> VfsResult<()> {
        self.upper.rename(old, new)
    }
}

/// The root as seen through the union: only the point's name is joined.
struct UnionRoot {
    name: &'static str,
    upper: Box<dyn Node>,
    lower: Option<Box<dyn Node>>,
}

impl Node for UnionRoot {
    fn metadata(&self) -> Metadata {
        self.upper.metadata()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        self.upper.read_at(offset, buf)
    }

    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        self.upper.list()
    }

    fn lookup(&self, name: &str) -> VfsResult<Box<dyn Node>> {
        if name != self.name {
            return self.upper.lookup(name);
        }
        let upper = self.upper.lookup(name)?;
        let lower = self.lower.as_ref().and_then(|lower| lower.lookup(name).ok());
        Ok(Box::new(UnionDir { upper, lower }))
    }
}

/// Сам каталог-точка.
struct UnionDir {
    upper: Box<dyn Node>,
    lower: Option<Box<dyn Node>>,
}

impl Node for UnionDir {
    fn metadata(&self) -> Metadata {
        self.upper.metadata()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        self.upper.read_at(offset, buf)
    }

    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        let mut all = self.upper.list()?;
        if let Some(lower) = &self.lower {
            if let Ok(more) = lower.list() {
                let names: Vec<String> = all.iter().map(|entry| entry.name.clone()).collect();
                all.extend(more.into_iter().filter(|entry| !names.contains(&entry.name)));
            }
        }
        Ok(all)
    }

    fn lookup(&self, name: &str) -> VfsResult<Box<dyn Node>> {
        match (self.upper.lookup(name), &self.lower) {
            (Err(VfsError::NotFound), Some(lower)) => lower.lookup(name),
            (found, _) => found,
        }
    }

    fn create(&self, name: &str, mode: u16, uid: u32, gid: u32) -> VfsResult<Box<dyn Node>> {
        self.upper.create(name, mode, uid, gid)
    }

    fn mkdir(&self, name: &str, mode: u16, uid: u32, gid: u32) -> VfsResult<Box<dyn Node>> {
        self.upper.mkdir(name, mode, uid, gid)
    }

    fn unlink(&self, name: &str) -> VfsResult<()> {
        match (self.upper.unlink(name), &self.lower) {
            (Err(VfsError::NotFound), Some(lower)) => lower.unlink(name),
            (done, _) => done,
        }
    }

    fn rmdir(&self, name: &str) -> VfsResult<()> {
        match (self.upper.rmdir(name), &self.lower) {
            (Err(VfsError::NotFound), Some(lower)) => lower.rmdir(name),
            (done, _) => done,
        }
    }

    fn chmod(&self, mode: u16) -> VfsResult<()> {
        self.upper.chmod(mode)
    }

    fn cache_key(&self) -> Option<(usize, u64)> {
        self.upper.cache_key()
    }

    fn file_id(&self) -> Option<(usize, u64)> {
        self.upper.file_id()
    }
}
