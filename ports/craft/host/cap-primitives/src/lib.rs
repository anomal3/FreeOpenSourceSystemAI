//! Заглушка cap-primitives для FossAi (FreeOS).
//!
//! Craft-font-store через него удаляет скачанные языковые пакеты проверки
//! правописания (каталог относительно открытого каталога, `openat`). У FreeOS
//! `openat`/`renameat` нет, поэтому всякий вызов честно отвечает
//! `Unsupported`: пакет остаётся на месте, программа говорит об ошибке.

#[derive(Debug, Clone, Copy)]
pub struct AmbientAuthority;

pub const fn ambient_authority() -> AmbientAuthority {
    AmbientAuthority
}

pub mod fs {
    use std::fs::File;
    use std::io::{Error, ErrorKind, Result};
    use std::path::Path;

    pub use std::fs::Metadata;

    #[derive(Debug, Clone, Default)]
    pub struct DirOptions;

    impl DirOptions {
        #[allow(clippy::new_without_default)]
        pub const fn new() -> Self {
            Self
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum FollowSymlinks {
        Yes,
        No,
    }

    fn no<T>() -> Result<T> {
        Err(Error::from(ErrorKind::Unsupported))
    }

    pub fn open_ambient_dir(_path: &Path, _authority: super::AmbientAuthority) -> Result<File> {
        no()
    }

    pub fn open_dir_nofollow(_start: &File, _path: &Path) -> Result<File> {
        no()
    }

    pub fn create_dir(_start: &File, _path: &Path, _options: &DirOptions) -> Result<()> {
        no()
    }

    pub fn remove_dir(_start: &File, _path: &Path) -> Result<()> {
        no()
    }

    pub fn remove_dir_all(_start: &File, _path: &Path) -> Result<()> {
        no()
    }

    pub fn rename(_from: &File, _old: &Path, _to: &File, _new: &Path) -> Result<()> {
        no()
    }

    pub fn stat(_start: &File, _path: &Path, _follow: FollowSymlinks) -> Result<Metadata> {
        no()
    }
}
