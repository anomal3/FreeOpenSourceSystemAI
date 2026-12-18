//! Виртуальная файловая система: единый интерфейс поверх любой ФС.
//!
//! Слой существует ради того, чтобы остальное ядро — а позже и пользовательские
//! программы — не знали, какая именно файловая система под ними. Сейчас
//! реализация одна (FAT32 на RAM-диске), и соблазн обойтись без абстракции
//! велик; но по дорожной карте корневой ФС станет собственная inode-based, а
//! FAT32 останется только на загрузочном разделе, который требует спецификация
//! UEFI. То есть двух реализаций не избежать, и дешевле развести их сразу.
//!
//! # Метаданные
//!
//! [`Metadata`] с самого начала несёт `mode`, `uid` и `gid`, хотя FAT32 их не
//! хранит и подставляет значения по умолчанию. Причина та же, что заставила
//! завести эти поля в формате собственной ФС: добавить права после того, как на
//! диске появились пользовательские данные, значит менять формат и мигрировать.
//!
//! С Phase 12c эти поля проверяются — см. [`perm`]. Проверяются там, где
//! спрашивает пользовательская программа; код ядра ходит мимо, и почему именно
//! так, написано там же.

// Часть контракта пока без вызывающих: запись появится вместе с собственной
// корневой ФС, `VfsError::Io` — вместе с реальным контроллером диска (RAM-диск
// отказать не может), геометрия тома нужна будет монтировщику. Это
// спроектированный интерфейс, а не забытый код; глушим предупреждение здесь,
// чтобы шум не скрывал по-настоящему новые.
#![allow(dead_code)]

pub mod path;
pub mod perm;
pub mod ramdisk;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Размер блока, которым оперируют устройства. Совпадает с сектором и с тем,
/// что ожидает FAT.
pub const BLOCK_SIZE: usize = 512;

/// Что пошло не так при обращении к файловой системе.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfsError {
    /// Такого файла или каталога нет.
    NotFound,
    /// Ожидался каталог, а это файл (или наоборот).
    WrongKind,
    /// Путь синтаксически некорректен.
    BadPath,
    /// Носитель отдал не то, что обещал: испорченная структура на диске.
    Corrupt,
    /// Чтение за пределами устройства или файла.
    OutOfBounds,
    /// Устройство отказало.
    Io,
    /// Операция не поддерживается этой реализацией (например запись в
    /// смонтированный только на чтение образ).
    Unsupported,
    /// Не хватило памяти.
    OutOfMemory,
    /// Права не позволяют — самому файлу или каталогу на пути к нему.
    ///
    /// Отличается от [`VfsError::NotFound`] сознательно: скрывать существование
    /// файла за «нет такого» имеет смысл там, где важнее секретность, а здесь
    /// важнее, чтобы человек понял, что делать дальше.
    PermissionDenied,
    /// Такое имя уже занято.
    Exists,
    /// Каталог не пуст.
    NotEmpty,
    /// На носителе кончилось место — блоки либо inode.
    NoSpace,
    /// Том смонтирован только на чтение.
    ///
    /// Отдельно от [`VfsError::Unsupported`] намеренно: там «эта файловая
    /// система так не умеет», здесь «умеет, но ей сейчас не дают». Первое —
    /// свойство формата, второе — решение человека, и человек должен видеть
    /// разницу.
    ReadOnly,
}

impl fmt::Display for VfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::NotFound => "no such file or directory",
            Self::Exists => "the name already exists",
            Self::NotEmpty => "the directory is not empty",
            Self::ReadOnly => "the volume is mounted read-only",
            Self::NoSpace => "no space left on the device",
            Self::WrongKind => "path component is not of the expected kind",
            Self::BadPath => "malformed path",
            Self::Corrupt => "on-disk structure is inconsistent",
            Self::OutOfBounds => "read past the end of the device or file",
            Self::Io => "device error",
            Self::Unsupported => "operation not supported by this filesystem",
            Self::OutOfMemory => "out of memory",
            Self::PermissionDenied => "permission denied",
        };
        f.write_str(text)
    }
}

pub type VfsResult<T> = Result<T, VfsError>;

/// Источник блоков фиксированного размера.
///
/// Намеренно отделён от файловой системы: одна и та же ФС должна одинаково
/// работать поверх RAM-диска, раздела на SD-карте и файла-образа, а различаются
/// они только тем, откуда берутся блоки.
pub trait BlockDevice: Send + Sync {
    /// Прочитать `buf.len() / BLOCK_SIZE` блоков, начиная с `block`.
    ///
    /// Длина буфера обязана быть кратна [`BLOCK_SIZE`].
    fn read_blocks(&self, block: u64, buf: &mut [u8]) -> VfsResult<()>;

    /// Записать блоки. Устройство только для чтения возвращает
    /// [`VfsError::Unsupported`].
    fn write_blocks(&self, block: u64, buf: &[u8]) -> VfsResult<()>;

    /// Сколько всего блоков на устройстве.
    fn block_count(&self) -> u64;
}

/// Тип узла файловой системы.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Directory,
}

/// Права и владение — в терминах, которые FAT32 не хранит, а собственная ФС
/// будет хранить. См. заголовок модуля.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metadata {
    pub kind: NodeKind,
    pub size: u64,
    /// Права в unix-нотации: `rwxrwxrwx` в младших девяти битах.
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    /// Время последнего изменения, секунды эпохи Unix, UTC. Ноль означает
    /// «неизвестно» — так помечены и файлы на ФС, которая времени не хранит, и
    /// файлы, созданные системой, у которой не было часов.
    pub mtime: u32,
}

impl Metadata {
    /// Значения по умолчанию для ФС, которая прав не хранит: владелец root,
    /// чтение и исполнение всем, запись владельцу.
    ///
    /// Бит исполнения стоит и на файлах, и это не небрежность. FAT не хранит
    /// его вовсе — не «хранит нулём», а не имеет для него места, — поэтому
    /// подставленное значение выражает не право, а его отсутствие в формате.
    /// Linux решает то же самое так же: `vfat` по умолчанию монтируется с
    /// `fmask=0022`, то есть с файлами `0755`. Выбор виден: с `0644` ни одна
    /// программа с такого тома не запустилась бы — не потому, что кто-то
    /// запретил, а потому, что разрешать было нечему.
    #[must_use]
    pub const fn defaults(kind: NodeKind, size: u64) -> Self {
        Self { kind, size, mode: 0o755, uid: 0, gid: 0, mtime: 0 }
    }
}

/// Запись в каталоге.
///
/// Права и владение лежат здесь, а не только в [`Metadata`], потому что иначе
/// перечисление каталога с показом прав означало бы отдельное чтение inode на
/// каждое имя. ФС, которая прав не хранит, подставляет значения по умолчанию —
/// и это видно по тому, что они у всех записей одинаковые.
#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub kind: NodeKind,
    pub size: u64,
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    /// Время последнего изменения — см. [`Metadata::mtime`].
    pub mtime: u32,
}

/// The three times of a file (24.11): seconds of the Unix epoch, UTC; zero is
/// «unknown», as in [`Metadata::mtime`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Times {
    /// Last content change — the same number as [`Metadata::mtime`].
    pub mtime: u32,
    /// Last access. File systems that do not keep it answer `mtime`.
    pub atime: u32,
    /// Last status change (ext2/btrfs) or creation (FAT, exFAT, SMB —
    /// Windows keeps no status-change time). Defaults to `mtime`.
    pub ctime: u32,
}

/// Узел файловой системы — файл или каталог.
///
/// Возвращается в `Box`, а не по значению: конкретный тип узла зависит от
/// реализации ФС, а вызывающий обязан работать с любой.
pub trait Node: Send + Sync {
    fn metadata(&self) -> Metadata;

    /// All the times of the node (24.11, native `stat`). The default — for
    /// file systems that keep one time — repeats [`Metadata::mtime`].
    fn times(&self) -> Times {
        let mtime = self.metadata().mtime;
        Times { mtime, atime: mtime, ctime: mtime }
    }

    /// Set the access and/or modification time (`utimensat`, `futimens`:
    /// 7-Zip restores the times of extracted files; 24.11). `None` keeps the
    /// value. A file system without stored times refuses.
    fn set_times(&self, _atime: Option<u32>, _mtime: Option<u32>) -> VfsResult<()> {
        Err(VfsError::Unsupported)
    }

    /// Прочитать до `buf.len()` байт, начиная со смещения. Возвращает, сколько
    /// прочитано: у конца файла это меньше запрошенного, и это не ошибка.
    ///
    /// Каталог возвращает [`VfsError::WrongKind`].
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize>;

    /// Перечислить содержимое каталога. Файл возвращает [`VfsError::WrongKind`].
    fn list(&self) -> VfsResult<Vec<DirEntry>>;

    /// Найти запись по имени в этом каталоге. Имя — один компонент пути, без
    /// разделителей.
    fn lookup(&self, name: &str) -> VfsResult<Box<dyn Node>>;

    // --- запись ------------------------------------------------------------
    //
    // У всего, что ниже, есть реализация по умолчанию, и она отказывает. Это не
    // заглушка: файловая система на чтение — не недоделанная, а другая. Образ
    // initrd лежит в оперативной памяти и исчезает с выключением, писать в него
    // бессмысленно; RAM-диск существует ради проверки самого VFS. Требовать от
    // них методов записи значило бы заставить их отказывать вручную — то есть
    // то же самое, но в трёх местах вместо одного.

    /// Записать байты, начиная со смещения. Возвращает, сколько записано.
    ///
    /// Смещение за концом файла допустимо: промежуток остаётся дырой и читается
    /// нулями.
    fn write_at(&self, _offset: u64, _data: &[u8]) -> VfsResult<usize> {
        Err(VfsError::Unsupported)
    }

    /// Изменить длину файла.
    fn truncate(&self, _size: u64) -> VfsResult<()> {
        Err(VfsError::Unsupported)
    }

    /// Сменить права (младшие 12 бит) — `chmod` (фаза 74).
    fn chmod(&self, _mode: u16) -> VfsResult<()> {
        Err(VfsError::Unsupported)
    }

    /// Создать в этом каталоге пустой файл и вернуть его.
    fn create(&self, _name: &str, _mode: u16, _uid: u32, _gid: u32) -> VfsResult<Box<dyn Node>> {
        Err(VfsError::Unsupported)
    }

    /// Создать в этом каталоге подкаталог.
    fn mkdir(&self, _name: &str, _mode: u16, _uid: u32, _gid: u32) -> VfsResult<Box<dyn Node>> {
        Err(VfsError::Unsupported)
    }

    /// Удалить файл по имени. Каталог этим не удаляется — см. [`Node::rmdir`].
    fn unlink(&self, _name: &str) -> VfsResult<()> {
        Err(VfsError::Unsupported)
    }

    /// Удалить пустой подкаталог.
    fn rmdir(&self, _name: &str) -> VfsResult<()> {
        Err(VfsError::Unsupported)
    }

    /// Разделяемая память за файлом (фаза 71e: `memfd`, `/dev/shm`) — её
    /// `mmap(MAP_SHARED)` отображает общими кадрами. У обычного файла — нет.
    /// Чем файл узнаётся в кэше страниц (`mm::pagecache`): том и номер
    /// файла на нём. `None` — страницы этого файла не кэшируются (у ФС нет
    /// постоянного номера файла или она не сообщает о записи в него).
    fn cache_key(&self) -> Option<(usize, u64)> {
        None
    }

    /// Постоянное имя файла **или каталога**: том и номер на нём (фаза 74,
    /// `st_ino` программ Linux — один и тот же у `stat` по пути и у `fstat`
    /// открытого, иначе `rm -rf` и `ls -R` считают каталог подменённым).
    /// `None` — постоянного номера нет.
    fn file_id(&self) -> Option<(usize, u64)> {
        None
    }

    fn shared_memory(&self) -> Option<alloc::sync::Arc<crate::user::shm::SharedMem>> {
        None
    }
}

/// Чем закончилась проверка тома.
///
/// Находки — уже готовыми строками: см. [`FileSystem::check`].
pub struct CheckSummary {
    /// Что нашлось, в порядке обнаружения.
    pub problems: Vec<alloc::string::String>,
    /// Сколько находок не поместилось в список.
    pub dropped: usize,
    /// Осталось ли то, что чинится только решением человека.
    pub needs_attention: bool,
    /// Сколько занято по итогам обхода — а не по счётчикам тома, которые
    /// проверка как раз и сверяет.
    pub inodes_used: u32,
    pub blocks_used: u32,
}

/// Смонтированная файловая система.
pub trait FileSystem: Send + Sync {
    /// Человекочитаемое имя для диагностики: `"FAT32"`, и так далее.
    fn name(&self) -> &'static str;

    /// Корневой каталог.
    fn root(&self) -> VfsResult<Box<dyn Node>>;

    /// Найти узел по абсолютному пути.
    ///
    /// Реализация по умолчанию разбирает путь на компоненты и идёт от корня
    /// через [`Node::lookup`]; переопределять её стоит только там, где ФС умеет
    /// это быстрее.
    fn resolve(&self, path: &str) -> VfsResult<Box<dyn Node>> {
        let mut node = self.root()?;
        for component in path::components(path)? {
            node = node.lookup(component)?;
        }
        Ok(node)
    }

    /// Проверить том, ничего не меняя.
    ///
    /// `None` — «эта файловая система себя проверять не умеет», и это не отказ:
    /// у образа в оперативной памяти проверять нечего, а у тома, открытого
    /// только на чтение, нечего и чинить.
    ///
    /// Возвращается **текст**, а не находки как они есть: разбор ext2 — дело
    /// крейта `ext2`, и его типы не должны просачиваться в интерфейс, общий для
    /// всех файловых систем. Печатать всё равно строки.
    fn check(&self) -> Option<VfsResult<CheckSummary>> {
        None
    }

    /// Сколько места на томе: всего и свободно, в байтах (фаза 69b).
    ///
    /// `None` — том открыт только на чтение или считать места не умеет:
    /// «свободно» у образа в памяти и у корня, в который не пишут, ничего не
    /// значит.
    fn space(&self) -> Option<(u64, u64)> {
        None
    }

    /// Занят ли том чьей-то долгой операцией прямо сейчас (замок тома взят).
    ///
    /// Для стола (09.12): задача композитора не должна спать на замке тома,
    /// который держит запись или удаление большого файла, — экран и ввод
    /// встают, пока оно не кончится. Опросные шаги кадра при `true`
    /// откладываются на следующий кадр. По умолчанию — нет (том в памяти).
    fn busy(&self) -> bool {
        false
    }

    /// Метка тома, как её видит Windows (`Z7S`), — для «Этого компьютера».
    fn label(&self) -> Option<String> {
        None
    }

    /// Довести до носителя всё, что держится в памяти, и пометить том чистым.
    ///
    /// По умолчанию — ничего: у файловой системы, которая живёт в оперативной
    /// памяти или открыта только на чтение, сбрасывать нечего, и заставлять её
    /// реализовывать пустой метод значило бы писать один и тот же отказ в трёх
    /// местах (то же рассуждение, что у методов записи в [`Node`]).
    ///
    /// Вызывается перед выключением машины. Тот, кто это делает, обязан
    /// сообщить об отказе, а не проглотить его: несброшенные счётчики ext2 —
    /// это том, который при следующей загрузке придётся чинить.
    fn sync(&self) -> VfsResult<()> {
        Ok(())
    }

    /// Довести отложенные записи до носителя, не закрывая том (фаза 74):
    /// служебная задача раз в несколько секунд, `fsync`, `sync`.
    fn writeback(&self) -> VfsResult<()> {
        Ok(())
    }

    /// `fsync` программы (31.10): по умолчанию — то же, что [`writeback`].
    /// btrfs фиксирует не чаще раза в пару секунд: фиксация — это весь том
    /// и сброс кэша диска, а Chromium и Rider зовут `fdatasync` сотнями.
    ///
    /// [`writeback`]: FileSystem::writeback
    fn fsync(&self) -> VfsResult<()> {
        self.writeback()
    }

    /// `sync` всей системы (18.12): всё, что сделано до вызова, - на
    /// носителе к возврату, без пропусков, которые позволяет себе
    /// [`fsync`]; том остаётся открытым и не помечается чистым (это дело
    /// [`sync`] перед выключением). Зовут `pkg` после установки и удаления и
    /// `sync` родных программ. По умолчанию - [`fsync`].
    ///
    /// [`fsync`]: FileSystem::fsync
    /// [`sync`]: FileSystem::sync
    fn flush_now(&self) -> VfsResult<()> {
        self.fsync()
    }

    /// Переименовать: то же содержимое под другим именем.
    ///
    /// Метод файловой системы, а не узла, и это не мелочь. Переименование
    /// затрагивает **два** каталога сразу, а у [`Node`] нет способа сослаться на
    /// чужой узел так, чтобы реализация могла с ним что-то сделать: `&dyn Node`
    /// пришлось бы приводить обратно к своему типу, то есть заводить в VFS
    /// механизм, существующий ради одной операции. Файловая система же знает обе
    /// стороны сама — оба пути лежат на ней.
    ///
    /// Права на каталоги спрашивает вызывающий ([`crate::fs::rename_as`]): здесь
    /// личности сеанса нет, как её нет и у остальных методов этого трейта.
    fn rename(&self, _old: &str, _new: &str) -> VfsResult<()> {
        Err(VfsError::Unsupported)
    }

    /// Жёсткая ссылка (14.12): второе имя `new` того же файла `old`, счётчик
    /// ссылок +1. Метод файловой системы по той же причине, что и
    /// [`FileSystem::rename`]. Занятое имя — [`VfsError::Exists`], каталог —
    /// [`VfsError::WrongKind`]; не умеет — [`VfsError::Unsupported`].
    fn link(&self, _old: &str, _new: &str) -> VfsResult<()> {
        Err(VfsError::Unsupported)
    }
}
