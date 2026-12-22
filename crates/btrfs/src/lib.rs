// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Файловая система btrfs: чтение тома, созданного `mkfs.btrfs`.
//!
//! # Зачем она, когда есть ext2
//!
//! ext2 выбран под корень за то, что его есть чем проверить снаружи, и это
//! решение не отменяется: ядро и загрузчик читают корень без единой строки
//! отсюда. btrfs нужен ровно за двумя свойствами, которых у ext2 нет и не
//! будет:
//!
//! * **контрольная сумма на каждом секторе данных**, а не только на
//!   метаданных, — то есть тихая порча диска перестаёт быть тихой;
//! * **снимки настроек** — дешёвая копия поддерева, из которой можно откатить
//!   `/etc` после неудачной правки.
//!
//! Снимки *системы* сюда не входят: их работу делает второй слот раздела
//! (фаза 32), и дублировать её файловой системой незачем.
//!
//! # Почему это отдельный крейт, а не модуль ядра
//!
//! По той же причине, что и `ext2`: формат обязан читаться на хосте, чужим
//! процессом, без эмулятора. Тест, который гоняет разбор на образе от
//! `mkfs.btrfs`, стоит секунду; тот же разбор, проверенный только загрузкой
//! системы, стоит полчаса и не показывает, где именно сломалось.
//!
//! # Чем это проверяется
//!
//! Тем же, чем ext2, — **чужим верификатором**. Образ в
//! `crates/btrfs/tests/fixture.img.gz` создан `mkfs.btrfs` v6.8.1 и наполнен
//! ядром Linux; ни один байт в нём не написан этим крейтом. Читатель, который
//! сходится сам с собой, не доказывает ничего — а этот обязан сойтись с
//! реализацией, которой двадцать лет.
//!
//! Пересобирается образ командой `cargo xtask btrfs-fixture` (нужен WSL с
//! `btrfs-progs`); в репозитории он лежит готовым, чтобы тесты шли на машине
//! без Linux вообще.
//!
//! # Что здесь есть и чего нет
//!
//! Есть: суперблок и его копии, дерево кусков и перевод логического адреса в
//! физический, дерево корней, дерево файловой системы, каталоги, inode,
//! экстенты данных (обычные, встроенные и предвыделенные), дыры, и **сверка
//! crc32c на каждом прочитанном блоке** — и метаданных, и данных.
//!
//! Есть и создание пустого тома — [`format`], свой `mkfs` (фаза 50a). Раскладка
//! у него та же, что у `mkfs.btrfs`, и проверяется она не нашим читателем, а
//! `btrfs check` и ядром Linux.
//!
//! Нет: записи в существующий том (фаза 50b), подтомов и снимков, сжатия, RAID
//! любого вида, нескольких устройств в томе, журнала (`log tree`), расширенных
//! атрибутов. Каждый пункт отвергается явной ошибкой [`Error::Unsupported`], а
//! не молча: том, который мы не понимаем целиком, обязан сказать об этом, а не
//! показать половину содержимого с уверенным видом.
//!
//! # Единицы измерения, в которых легко ошибиться
//!
//! Их здесь четыре, и они не совпадают:
//!
//! * **сектор носителя** — 512 или 4096 байт, этим оперирует
//!   [`disk::BlockDevice`];
//! * **сектор ФС** (`sectorsize`) — единица данных и контрольной суммы,
//!   обычно 4096;
//! * **узел** (`nodesize`) — блок дерева, обычно 16384;
//! * **логический адрес** — адрес в сквозном пространстве тома, который
//!   **не равен** смещению на диске: перевод делает дерево кусков.
//!
//! Последнее — главный источник ошибок: логический адрес выглядит как обычное
//! смещение и в томе из одного куска почти совпадает с ним. Почти — потому что
//! первый кусок начинается не с нуля, и код, забывший про перевод, читает
//! мусор со смещением ровно в одно значение.

#![no_std]

extern crate alloc;

// Тесты живут на хосте и разжимают образ, которому нужен `std`. Объявление
// обязательно: в `no_std`-крейте `std` не подключается сам даже там, где он
// доступен.
#[cfg(test)]
extern crate std;

mod check;
mod chunk;
mod crc32c;
mod format;
mod layout;
mod node;
mod read;
#[cfg(test)]
mod tests;
mod tree;
mod write;

pub use check::{Problem, Report, describe};
pub use format::{FormatOptions, MIN_VOLUME_BYTES, format};
pub use write::{Attributes, MIN_FRONT_GROWTH, ReadPiece, Writer};
pub use layout::{Key, item_type};
pub use read::{Btrfs, DirEntry, FileType, Inode, detect};

use core::fmt;

/// Отказ операции над томом.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Носитель отказал.
    Io,
    /// Раздел меньше, чем требует формат.
    TooSmall,
    /// На диске не то, что ожидалось: подпись, версия или счётчики не сходятся.
    Corrupt,
    /// Контрольная сумма прочитанного блока не сошлась.
    ///
    /// Отдельно от [`Error::Corrupt`] намеренно: это единственная ошибка,
    /// которая говорит «носитель отдал не те байты», а не «структура тома
    /// противоречит себе». Смешать их значит потерять ровно то, ради чего
    /// btrfs здесь и появился.
    BadChecksum,
    /// Пути нет.
    NotFound,
    /// Компонент пути оказался не каталогом.
    NotADirectory,
    /// Операция для файла, а имя оказалось каталогом.
    IsADirectory,
    /// Имя пустое, слишком длинное или содержит `/`.
    BadName,
    /// Том пользуется возможностью, которой здесь нет: сжатием, шифрованием,
    /// несколькими устройствами, RAID, подтомами.
    Unsupported,
    /// Не хватило памяти.
    NoMemory,
    /// Имя в каталоге уже занято.
    Exists,
    /// Удаляемый каталог не пуст.
    NotEmpty,
    /// На томе не осталось места — ни в кусках, ни под новый кусок.
    NoSpace,
    /// Операция сорвалась на середине, и транзакция в памяти больше ничего
    /// согласованного не описывает. Её нельзя зафиксировать — только открыть
    /// том заново.
    Aborted,
}

impl From<disk::Error> for Error {
    fn from(err: disk::Error) -> Self {
        match err {
            disk::Error::TooSmall => Error::TooSmall,
            _ => Error::Io,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Error::Io => "the block device reported a failure",
            Error::TooSmall => "the partition is too small for a btrfs filesystem",
            Error::Corrupt => "on-disk structure is inconsistent",
            Error::BadChecksum => "a block failed its crc32c check",
            Error::NotFound => "no such file or directory",
            Error::NotADirectory => "a path component is not a directory",
            Error::IsADirectory => "the name is a directory",
            Error::BadName => "the name is empty, too long or contains a slash",
            Error::Unsupported => "the volume uses a feature this implementation lacks",
            Error::NoMemory => "out of memory",
            Error::Exists => "the name already exists",
            Error::NotEmpty => "the directory is not empty",
            Error::NoSpace => "no free space left on the volume",
            Error::Aborted => "an earlier failure left the transaction unusable",
        };
        f.write_str(text)
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// Выделить нулевой буфер, вернув ошибку вместо паники при нехватке памяти.
pub(crate) fn try_zeroed(len: usize) -> Result<alloc::vec::Vec<u8>> {
    let mut out = alloc::vec::Vec::new();
    out.try_reserve_exact(len).map_err(|_| Error::NoMemory)?;
    out.resize(len, 0u8);
    Ok(out)
}
