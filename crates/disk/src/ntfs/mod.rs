//! NTFS: чтение и запись (22.12, решение Романа: флешки и диски Windows).
//!
//! # Почему своя реализация
//!
//! Готового крейта, который бы и читал, и писал NTFS без `std`, нет: крейт
//! `ntfs` (Colin Finck, MIT/Apache) — только чтение, со своей моделью
//! потоков (`Read + Seek` через `binrw`), а запись — это та же модель формата
//! (записи MFT, отрезки, индексы), только в обратную сторону. Две модели
//! одного формата — чтение чужой и запись своей — разошлись бы молча, а
//! ошибка записи на NTFS стоит человеку `chkdsk` и потерянных файлов. Код
//! ntfs-3g и ntfs3 (GPL-2.0-only) в ядро под GPL-3.0 переносить нельзя; они
//! читались только как описание формата. Всё здесь написано заново.
//!
//! # Что есть
//!
//! Чтение: загрузочный сектор, MFT (в том числе с исправлениями USA и
//! списком атрибутов), атрибуты резидентные и нет, списки отрезков,
//! каталоги — `$INDEX_ROOT` и `$INDEX_ALLOCATION` (B-дерево), имена UTF-16
//! с `$UpCase` для сравнения без учёта регистра, сжатые (LZNT1) и
//! разреженные файлы, жёсткие ссылки. Именованные потоки (ADS) не
//! показываются, но и не теряются. Точки повторной обработки (символьные
//! ссылки, соединения Windows) показываются как есть: ссылка — пустой файл,
//! соединение — пустой каталог. Зашифрованные (EFS) не читаются (отказ).
//!
//! Запись: создание, перезапись, дописывание, усечение, удаление и
//! переименование файлов и каталогов; кластеры — по `$Bitmap`, записи MFT —
//! по битовой карте `$MFT` (MFT растёт при нехватке); индексы каталогов —
//! вставка и удаление прямо в узле, а когда узел переполнен или опустел —
//! дерево собирается заново по порядку (с разбиением на узлы). Сжатые файлы
//! на запись не открываются; усечение до нуля делает такой файл обычным.
//!
//! # Безопасность записи
//!
//! Журнала транзакций мы не ведём. Поэтому, как ntfs-3g:
//!
//! - том с «грязным» `$LogFile` (Windows не завершила работу: сбой, быстрый
//!   запуск, гибернация) открывается **только на чтение** — повторить его
//!   журнал может только Windows, а запись поверх незавершённых транзакций
//!   испортила бы том;
//! - перед первой записью журнал сбрасывается (заполняется `0xFF` — «пустой
//!   журнал»: Windows создаст его заново) и в `$Volume` ставится флаг
//!   «грязный»; [`Volume::clean`] (сброс, извлечение) снимает флаг.
//!   Выдернули посреди записи — Windows увидит флаг и проверит том.
//!
//! Код без `std`: им пользуется ядро (`fs::ntfsfs`); тесты на хосте читают
//! образ, собранный **Windows** (`testdata/ntfs-win.img.gz`), и проверяют
//! записанное своим же чтением, а итог — `chkdsk` Windows (см. записку дня).

pub mod index;
mod lznt1;
pub mod record;
pub mod runs;
mod write;

#[cfg(test)]
mod tests;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::fmt;

use crate::BlockDevice;
use record::{Attr, NonResident, Rec, u16_at, u32_at, u64_at};
use runs::Run;

/// Атрибуты файла (`FILE_ATTRIBUTE_*`).
pub const FILE_READ_ONLY: u32 = 0x0001;
pub const FILE_HIDDEN: u32 = 0x0002;
pub const FILE_SYSTEM: u32 = 0x0004;
pub const FILE_DIRECTORY: u32 = 0x0010;
pub const FILE_ARCHIVE: u32 = 0x0020;
pub const FILE_SPARSE: u32 = 0x0200;
pub const FILE_REPARSE: u32 = 0x0400;
pub const FILE_COMPRESSED: u32 = 0x0800;
pub const FILE_ENCRYPTED: u32 = 0x4000;
/// У `$FILE_NAME` каталога: есть индекс `$I30`.
pub const FILE_I30_INDEX: u32 = 0x1000_0000;

/// Записи MFT системных файлов.
const MFT_MFT: u64 = 0;
const MFT_LOGFILE: u64 = 2;
const MFT_VOLUME: u64 = 3;
const MFT_ROOT: u64 = 5;
const MFT_BITMAP: u64 = 6;
const MFT_UPCASE: u64 = 10;
const MFT_EXTEND: u64 = 11;
/// Первые 24 записи — служебные (и запас под них).
const MFT_FIRST_USER: u64 = 24;

/// Флаг тома «грязный» в `$VOLUME_INFORMATION`.
const VOLUME_IS_DIRTY: u16 = 0x0001;

/// Пространство имён `$FILE_NAME`.
pub const NS_POSIX: u8 = 0;
pub const NS_WIN32: u8 = 1;
pub const NS_DOS: u8 = 2;
pub const NS_WIN32_AND_DOS: u8 = 3;

/// Самый большой кусок прямого чтения или записи за одну команду.
const CHUNK: usize = 1 << 20;
/// Кусок битовой карты кластеров в памяти.
const BITMAP_CHUNK: usize = 4096;
const BITMAP_CHUNKS_CACHED: usize = 512;

/// Что пошло не так.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Отказ носителя.
    Disk(crate::Error),
    /// Это не NTFS (или такая геометрия, которой мы не знаем).
    NotNtfs,
    /// Структуры тома противоречат сами себе.
    Corrupt,
    /// Запись дописана не до конца (исправления USA не сошлись).
    Torn,
    NotFound,
    Exists,
    NotEmpty,
    NotDir,
    IsDir,
    /// Имя непредставимо в Windows: пустое, длиннее 255, с `\/:*?"<>|`.
    BadName,
    NoSpace,
    /// В записи MFT не хватило места (файл слишком раздроблен).
    RecordFull,
    ReadOnly,
    /// Файл зашифрован (EFS): содержимое — шифротекст.
    Encrypted,
    /// Запись в сжатый файл не поддерживается.
    Compressed,
    /// Такого мы не умеем (например, правка записи со списком атрибутов).
    Unsupported,
}

impl From<crate::Error> for Error {
    fn from(err: crate::Error) -> Self {
        Self::Disk(err)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disk(err) => write!(f, "device: {err}"),
            Self::NotNtfs => f.write_str("not an NTFS volume"),
            Self::Corrupt => f.write_str("the NTFS structures contradict each other"),
            Self::Torn => f.write_str("a multi-sector record was torn (update sequence mismatch)"),
            Self::NotFound => f.write_str("no such file or directory"),
            Self::Exists => f.write_str("the name already exists"),
            Self::NotEmpty => f.write_str("the directory is not empty"),
            Self::NotDir => f.write_str("not a directory"),
            Self::IsDir => f.write_str("is a directory"),
            Self::BadName => f.write_str("the name is not allowed on NTFS"),
            Self::NoSpace => f.write_str("no free clusters left"),
            Self::RecordFull => f.write_str("the MFT record is full (file too fragmented)"),
            Self::ReadOnly => f.write_str("the volume is read-only"),
            Self::Encrypted => f.write_str("the file is encrypted (EFS)"),
            Self::Compressed => f.write_str("writing to compressed files is not supported"),
            Self::Unsupported => f.write_str("this NTFS feature is not supported for writing"),
        }
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// Почему том открыт только на чтение.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyReason {
    /// Так попросили (или носитель защищён от записи).
    Asked,
    /// Журнал `$LogFile` не пуст: Windows не завершила работу.
    LogDirty,
    /// Журнал не разобрать (неизвестная версия или испорчен).
    LogUnknown,
    /// В корне `hiberfil.sys` с образом гибернации.
    Hibernated,
    /// В `$Volume` стоит флаг «грязный»: том ждёт проверки.
    VolumeDirty,
    /// Версия NTFS не 3.x (Windows NT 4).
    OldVersion,
}

impl ReadOnlyReason {
    /// Пояснение для человека (по-русски: показывается в уведомлении).
    #[must_use]
    pub fn explain(self) -> &'static str {
        match self {
            Self::Asked => "том открыт только на чтение",
            Self::LogDirty => {
                "Windows не завершила работу с этим диском (сбой, гибернация или быстрый запуск). Откройте его в Windows и выключите компьютер полностью (Shift + «Завершение работы»), тогда запись станет доступна"
            }
            Self::LogUnknown => "журнал NTFS не удалось прочитать: запись отключена, чтобы не повредить том",
            Self::Hibernated => {
                "Windows на этом диске в гибернации. Загрузите Windows и выключите компьютер полностью, тогда запись станет доступна"
            }
            Self::VolumeDirty => {
                "том помечен для проверки: проверьте его в Windows («Свойства» → «Сервис» → «Проверить»), тогда запись станет доступна"
            }
            Self::OldVersion => "старая версия NTFS (Windows NT 4): только чтение",
        }
    }
}

/// Файл или каталог: что известно из записи индекса или записи MFT.
#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    /// Ссылка на запись MFT: номер записи и (в старших 16 битах) её номер
    /// последовательности.
    pub reference: u64,
    /// Номер записи каталога, через который файл найден.
    pub parent: u64,
    pub directory: bool,
    pub size: u64,
    /// `FILE_ATTRIBUTE_*`.
    pub attributes: u32,
    /// Время создания, изменения и доступа — секунды Unix, UTC.
    pub created: u64,
    pub modified: u64,
    pub accessed: u64,
}

impl Node {
    #[must_use]
    pub fn record(&self) -> u64 {
        self.reference & 0x0000_FFFF_FFFF_FFFF
    }

    #[must_use]
    pub fn is_dir(&self) -> bool {
        self.directory
    }

    #[must_use]
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Постоянный номер узла на томе (для `st_ino`): номер записи MFT.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.record()
    }
}

/// Время NTFS (сотни наносекунд с 1601 года) в секунды Unix.
#[must_use]
pub fn ntfs_to_unix(time: u64) -> u64 {
    (time / 10_000_000).saturating_sub(11_644_473_600)
}

/// Секунды Unix во время NTFS.
#[must_use]
pub fn unix_to_ntfs(seconds: u64) -> u64 {
    (seconds + 11_644_473_600).saturating_mul(10_000_000)
}

/// Содержимое атрибута, собранное со всех записей.
#[derive(Debug, Clone)]
pub(crate) enum Data {
    Resident(Vec<u8>),
    NonResident { runs: Vec<Run>, nr: NonResident, flags: u16 },
}

impl Data {
    pub(crate) fn size(&self) -> u64 {
        match self {
            Self::Resident(value) => value.len() as u64,
            Self::NonResident { nr, .. } => nr.size,
        }
    }
}

/// Открытый том NTFS.
pub struct Volume<D: BlockDevice> {
    dev: D,
    /// Первый сектор тома на носителе (в секторах носителя).
    base: u64,
    dev_sector: u64,
    /// Длина тома в байтах.
    volume_bytes: u64,
    cluster_shift: u32,
    clusters: u64,
    record_size: usize,
    index_block: usize,
    mft_runs: Vec<Run>,
    mft_size: u64,
    mirror_lcn: u64,
    mirror_records: u64,
    upcase: Vec<u16>,
    label: String,
    serial: u64,
    version: (u8, u8),
    read_only: Option<ReadOnlyReason>,
    /// Журнал сброшен и флаг «грязный» поставлен (была запись).
    began: bool,
    log_reset: bool,
    bitmap_runs: Vec<Run>,
    bitmap_size: u64,
    bitmap_cache: BTreeMap<u64, Vec<u8>>,
    free: u64,
    hint: u64,
    mft_bitmap: Vec<u8>,
    /// Последняя распакованная единица сжатия: (запись, номер единицы, байты).
    cu_cache: Option<(u64, u64, Vec<u8>)>,
    /// Права новых файлов: (каталог, каталог ли) -> `security_id` соседа.
    security_cache: BTreeMap<(u64, bool), u32>,
}

impl<D: BlockDevice> Volume<D> {
    /// Открыть том с сектора `base` носителя длиной `sectors` секторов.
    pub fn mount(mut dev: D, base: u64, sectors: u64, read_only: bool) -> Result<Self> {
        let dev_sector = u64::from(dev.sector_size());
        if !crate::sector_size_supported(dev_sector as u32) {
            return Err(Error::NotNtfs);
        }
        let mut boot = vec![0u8; dev_sector as usize];
        dev.read(base, &mut boot)?;
        if &boot[3..11] != b"NTFS    " || boot[510..512] != [0x55, 0xAA] {
            return Err(Error::NotNtfs);
        }
        let bps = u64::from(u16_at(&boot, 0x0B));
        if !(256..=4096).contains(&bps) || !bps.is_power_of_two() {
            return Err(Error::NotNtfs);
        }
        let spc_raw = boot[0x0D];
        let spc: u64 = if spc_raw <= 0x80 { u64::from(spc_raw) } else { 1u64 << (256 - u32::from(spc_raw)).min(31) };
        if spc == 0 || !spc.is_power_of_two() {
            return Err(Error::NotNtfs);
        }
        let cluster = bps * spc;
        if cluster > 2 * 1024 * 1024 {
            return Err(Error::NotNtfs);
        }
        let cluster_shift = cluster.trailing_zeros();
        let total_sectors = u64_at(&boot, 0x28);
        let volume_bytes = total_sectors.saturating_mul(bps).min(sectors.saturating_mul(dev_sector));
        let clusters = total_sectors.saturating_mul(bps) >> cluster_shift;
        let size_of = |raw: u8| -> Option<usize> {
            let raw = raw as i8;
            if raw > 0 {
                usize::try_from(u64::from(raw as u8) * cluster).ok()
            } else if (-31..=-9).contains(&raw) {
                Some(1usize << (-i32::from(raw)))
            } else {
                None
            }
        };
        let record_size = size_of(boot[0x40]).ok_or(Error::NotNtfs)?;
        let index_block = size_of(boot[0x44]).ok_or(Error::NotNtfs)?;
        if !(512..=65536).contains(&record_size)
            || !record_size.is_power_of_two()
            || !(512..=65536).contains(&index_block)
            || !index_block.is_power_of_two()
        {
            return Err(Error::NotNtfs);
        }
        let mft_lcn = u64_at(&boot, 0x30);
        let mirror_lcn = u64_at(&boot, 0x38);
        if mft_lcn >= clusters || mirror_lcn >= clusters || clusters == 0 {
            return Err(Error::NotNtfs);
        }
        let serial = u64_at(&boot, 0x48);
        let mut volume = Self {
            dev,
            base,
            dev_sector,
            volume_bytes,
            cluster_shift,
            clusters,
            record_size,
            index_block,
            // Пока MFT не прочитан — считаем, что он подряд с mft_lcn.
            mft_runs: vec![Run { vcn: 0, len: (16 * record_size as u64).div_ceil(cluster), lcn: Some(mft_lcn) }],
            mft_size: 16 * record_size as u64,
            mirror_lcn,
            mirror_records: 0,
            upcase: Vec::new(),
            label: String::new(),
            serial,
            version: (0, 0),
            read_only: None,
            began: false,
            log_reset: false,
            bitmap_runs: Vec::new(),
            bitmap_size: 0,
            bitmap_cache: BTreeMap::new(),
            free: 0,
            hint: 0,
            mft_bitmap: Vec::new(),
            cu_cache: None,
            security_cache: BTreeMap::new(),
        };
        // $MFT: отрезки из записи 0 (вместе со списком атрибутов).
        let mft = volume.read_record(MFT_MFT)?;
        // Сначала — первый кусок $DATA из самой записи 0: по нему читаются
        // записи-продолжения, если у $MFT есть список атрибутов.
        if let Some(attr) = mft.attrs()?.iter().find(|a| a.ty == record::AT_DATA && a.name.is_empty() && a.non_resident) {
            let nr = record::non_resident(&mft.buf, attr);
            if nr.start_vcn == 0 {
                let first = runs::decode(record::runs_bytes(&mft.buf, attr), 0)?;
                if !first.is_empty() {
                    volume.mft_size = (runs::end(&first) << cluster_shift).min(nr.size);
                    volume.mft_runs = first;
                }
            }
        }
        match volume.gather(&mft, record::AT_DATA, &[])? {
            Some(Data::NonResident { runs, nr, .. }) => {
                if runs.is_empty() || nr.size < 16 * record_size as u64 {
                    return Err(Error::Corrupt);
                }
                volume.mft_runs = runs;
                volume.mft_size = nr.size.min(nr.init.max(16 * record_size as u64));
            }
            _ => return Err(Error::Corrupt),
        }
        volume.mft_bitmap = match volume.gather(&mft, record::AT_BITMAP, &[])? {
            Some(data) => volume.read_whole(&data, 1 << 26)?,
            None => return Err(Error::Corrupt),
        };
        // $MFTMirr: сколько записей в зеркале.
        let mirror = volume.read_record(1)?;
        volume.mirror_records = match volume.gather(&mirror, record::AT_DATA, &[])? {
            Some(data) => (data.size() / record_size as u64).min(4),
            None => 0,
        };
        // $Volume: версия, флаги, метка.
        let vol = volume.read_record(MFT_VOLUME)?;
        let mut volume_flags = 0u16;
        for attr in vol.attrs()? {
            if attr.non_resident {
                continue;
            }
            let value = attr.value(&vol.buf);
            if attr.ty == record::AT_VOLUME_INFORMATION && value.len() >= 12 {
                volume.version = (value[8], value[9]);
                volume_flags = u16_at(value, 0x0A);
            } else if attr.ty == record::AT_VOLUME_NAME {
                let units: Vec<u16> = value.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                volume.label = char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect();
            }
        }
        // $UpCase.
        let upcase = volume.read_record(MFT_UPCASE)?;
        let data = volume.gather(&upcase, record::AT_DATA, &[])?.ok_or(Error::Corrupt)?;
        let bytes = volume.read_whole(&data, 1 << 17)?;
        volume.upcase = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        if volume.upcase.len() < 128 {
            return Err(Error::Corrupt);
        }
        // $Bitmap.
        let bitmap = volume.read_record(MFT_BITMAP)?;
        match volume.gather(&bitmap, record::AT_DATA, &[])? {
            Some(Data::NonResident { runs, nr, .. }) => {
                if nr.size < clusters.div_ceil(8) {
                    return Err(Error::Corrupt);
                }
                volume.bitmap_runs = runs;
                volume.bitmap_size = nr.size;
            }
            _ => return Err(Error::Corrupt),
        }
        volume.free = volume.count_free()?;
        // Можно ли писать.
        volume.read_only = if read_only || volume.dev.is_read_only() {
            Some(ReadOnlyReason::Asked)
        } else if volume.version.0 != 3 {
            Some(ReadOnlyReason::OldVersion)
        } else if volume_flags & VOLUME_IS_DIRTY != 0 {
            Some(ReadOnlyReason::VolumeDirty)
        } else {
            match volume.log_state() {
                Ok(true) => None,
                Ok(false) => Some(ReadOnlyReason::LogDirty),
                Err(_) => Some(ReadOnlyReason::LogUnknown),
            }
        };
        if volume.read_only.is_none() && volume.hibernated() {
            volume.read_only = Some(ReadOnlyReason::Hibernated);
        }
        // Версия 3.x и чтение — всегда; версию 1.x тоже читаем.
        Ok(volume)
    }

    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    #[must_use]
    pub fn serial(&self) -> u64 {
        self.serial
    }

    #[must_use]
    pub fn version(&self) -> (u8, u8) {
        self.version
    }

    #[must_use]
    pub fn read_only(&self) -> bool {
        self.read_only.is_some()
    }

    /// Почему только чтение (`None` — можно писать).
    #[must_use]
    pub fn read_only_reason(&self) -> Option<ReadOnlyReason> {
        self.read_only
    }

    #[must_use]
    pub fn cluster_size(&self) -> u64 {
        1 << self.cluster_shift
    }

    /// Всего и свободно, в байтах.
    #[must_use]
    pub fn space(&self) -> (u64, u64) {
        (self.clusters << self.cluster_shift, self.free << self.cluster_shift)
    }

    /// Носитель (для тестов: отдать образ обратно).
    pub fn into_device(self) -> D {
        self.dev
    }

    pub fn device_mut(&mut self) -> &mut D {
        &mut self.dev
    }

    /// Таблица прописных букв тома.
    #[must_use]
    pub fn upcase_table(&self) -> &[u16] {
        &self.upcase
    }

    // ---------------------------------------------------------------- носитель

    fn check_range(&self, at: u64, len: usize) -> Result<()> {
        match at.checked_add(len as u64) {
            Some(end) if end <= self.volume_bytes => Ok(()),
            _ => Err(Error::Corrupt),
        }
    }

    /// Прочитать байты тома с `at`.
    fn dev_read(&mut self, at: u64, buf: &mut [u8]) -> Result<()> {
        self.check_range(at, buf.len())?;
        let sector = self.dev_sector;
        if at % sector == 0 && buf.len() as u64 % sector == 0 {
            let mut done = 0usize;
            while done < buf.len() {
                let take = (buf.len() - done).min(CHUNK);
                self.dev.read(self.base + (at + done as u64) / sector, &mut buf[done..done + take])?;
                done += take;
            }
            return Ok(());
        }
        let first = at / sector;
        let last = (at + buf.len() as u64).div_ceil(sector);
        let mut bounce = vec![0u8; ((last - first) * sector) as usize];
        let mut done = 0usize;
        while done < bounce.len() {
            let take = (bounce.len() - done).min(CHUNK);
            self.dev.read(self.base + first + done as u64 / sector, &mut bounce[done..done + take])?;
            done += take;
        }
        let skip = (at - first * sector) as usize;
        buf.copy_from_slice(&bounce[skip..skip + buf.len()]);
        Ok(())
    }

    /// Записать байты тома с `at` (неровные края — чтение-правка-запись).
    fn dev_write(&mut self, at: u64, data: &[u8]) -> Result<()> {
        self.check_range(at, data.len())?;
        let sector = self.dev_sector;
        if at % sector == 0 && data.len() as u64 % sector == 0 {
            let mut done = 0usize;
            while done < data.len() {
                let take = (data.len() - done).min(CHUNK);
                self.dev.write(self.base + (at + done as u64) / sector, &data[done..done + take])?;
                done += take;
            }
            return Ok(());
        }
        let first = at / sector;
        let last = (at + data.len() as u64).div_ceil(sector);
        let mut bounce = vec![0u8; ((last - first) * sector) as usize];
        let skip = (at - first * sector) as usize;
        // Края читаются, середина целиком перезаписывается.
        self.dev.read(self.base + first, &mut bounce[..sector as usize])?;
        if last - first > 1 {
            let tail = bounce.len() - sector as usize;
            self.dev.read(self.base + last - 1, &mut bounce[tail..])?;
        }
        bounce[skip..skip + data.len()].copy_from_slice(data);
        let mut done = 0usize;
        while done < bounce.len() {
            let take = (bounce.len() - done).min(CHUNK);
            self.dev.write(self.base + first + done as u64 / sector, &bounce[done..done + take])?;
            done += take;
        }
        Ok(())
    }

    /// Прочитать `buf.len()` байт потока с отрезками `runs` с `offset`
    /// (дырки — нули).
    fn read_runs(&mut self, runs: &[Run], offset: u64, buf: &mut [u8]) -> Result<()> {
        let shift = self.cluster_shift;
        let cluster = 1u64 << shift;
        let mut done = 0usize;
        while done < buf.len() {
            let at = offset + done as u64;
            let vcn = at >> shift;
            let within = at & (cluster - 1);
            let (lcn, left) = runs::lookup(runs, vcn).ok_or(Error::Corrupt)?;
            let avail = (left << shift) - within;
            let take = (buf.len() - done).min(usize::try_from(avail).unwrap_or(usize::MAX));
            match lcn {
                None => buf[done..done + take].fill(0),
                Some(lcn) => {
                    if lcn.checked_add(left).is_none_or(|end| end > self.clusters) {
                        return Err(Error::Corrupt);
                    }
                    self.dev_read((lcn << shift) + within, &mut buf[done..done + take])?;
                }
            }
            done += take;
        }
        Ok(())
    }

    /// Записать в поток (всё место должно быть выделено).
    fn write_runs(&mut self, runs: &[Run], offset: u64, data: &[u8]) -> Result<()> {
        let shift = self.cluster_shift;
        let cluster = 1u64 << shift;
        let mut done = 0usize;
        while done < data.len() {
            let at = offset + done as u64;
            let vcn = at >> shift;
            let within = at & (cluster - 1);
            let (lcn, left) = runs::lookup(runs, vcn).ok_or(Error::Corrupt)?;
            let lcn = lcn.ok_or(Error::Corrupt)?;
            if lcn.checked_add(left).is_none_or(|end| end > self.clusters) {
                return Err(Error::Corrupt);
            }
            let avail = (left << shift) - within;
            let take = (data.len() - done).min(usize::try_from(avail).unwrap_or(usize::MAX));
            self.dev_write((lcn << shift) + within, &data[done..done + take])?;
            done += take;
        }
        Ok(())
    }

    // ------------------------------------------------------------- записи MFT

    /// Сколько записей в MFT.
    fn mft_records(&self) -> u64 {
        self.mft_size / self.record_size as u64
    }

    /// Сырые байты записи (с исправлениями).
    fn read_record_raw(&mut self, number: u64) -> Result<Vec<u8>> {
        if number >= self.mft_records().max(16) {
            return Err(Error::Corrupt);
        }
        let mut buf = vec![0u8; self.record_size];
        let runs = core::mem::take(&mut self.mft_runs);
        let result = self.read_runs(&runs, number * self.record_size as u64, &mut buf);
        self.mft_runs = runs;
        result?;
        Ok(buf)
    }

    /// Запись MFT с номером `number` (исправления сняты, заголовок проверен).
    pub(crate) fn read_record(&mut self, number: u64) -> Result<Rec> {
        let mut buf = self.read_record_raw(number)?;
        if &buf[0..4] != b"FILE" {
            return Err(Error::Corrupt);
        }
        record::unfix(&mut buf)?;
        record::check_record(&buf)?;
        Ok(Rec { number, buf })
    }

    /// Записать запись MFT (и её копию в `$MFTMirr`).
    pub(crate) fn write_record(&mut self, rec: &Rec) -> Result<()> {
        let mut buf = rec.buf.clone();
        record::fix(&mut buf);
        let at = rec.number * self.record_size as u64;
        let runs = core::mem::take(&mut self.mft_runs);
        let result = self.write_runs(&runs, at, &buf);
        self.mft_runs = runs;
        result?;
        if rec.number < self.mirror_records {
            self.dev_write((self.mirror_lcn << self.cluster_shift) + at, &buf)?;
        }
        Ok(())
    }

    /// Атрибут `ty` с именем `name` целиком: со всех записей по списку
    /// атрибутов. `None` — такого нет.
    pub(crate) fn gather(&mut self, rec: &Rec, ty: u32, name: &[u16]) -> Result<Option<Data>> {
        let attrs = rec.attrs()?;
        let list = attrs.iter().find(|a| a.ty == record::AT_ATTRIBUTE_LIST);
        let Some(list) = list else {
            let Some(attr) = attrs.iter().find(|a| a.ty == ty && a.name == name) else {
                return Ok(None);
            };
            return Ok(Some(self.attr_data(rec, attr)?));
        };
        let list = list.clone();
        let entries = self.attribute_list(rec, &list)?;
        let mut result: Option<Data> = None;
        let mut loaded: BTreeMap<u64, Rec> = BTreeMap::new();
        for entry in entries.iter().filter(|e| e.ty == ty && e.name == name) {
            let number = entry.reference & 0x0000_FFFF_FFFF_FFFF;
            let holder = if number == rec.number {
                rec.clone()
            } else {
                match loaded.get(&number) {
                    Some(r) => r.clone(),
                    None => {
                        let r = self.read_record(number)?;
                        if r.base() != rec.number {
                            return Err(Error::Corrupt);
                        }
                        loaded.insert(number, r.clone());
                        r
                    }
                }
            };
            let holder_attrs = holder.attrs()?;
            let Some(attr) = holder_attrs.iter().find(|a| {
                a.ty == ty
                    && a.name == name
                    && (!a.non_resident || record::u64_at(&holder.buf, a.at + 0x10) == entry.start_vcn)
            }) else {
                return Err(Error::Corrupt);
            };
            let data = self.attr_data(&holder, attr)?;
            result = match (result, data) {
                (None, data) => Some(data),
                (Some(Data::NonResident { mut runs, nr, flags }), Data::NonResident { runs: more, .. }) => {
                    if runs::end(&runs) > more.first().map_or(u64::MAX, |r| r.vcn) {
                        return Err(Error::Corrupt);
                    }
                    runs.extend(more);
                    Some(Data::NonResident { runs, nr, flags })
                }
                _ => return Err(Error::Corrupt),
            };
        }
        Ok(result)
    }

    /// Атрибут одной записи.
    fn attr_data(&mut self, rec: &Rec, attr: &Attr) -> Result<Data> {
        if attr.non_resident {
            let nr = record::non_resident(&rec.buf, attr);
            if nr.runs_off > attr.len {
                return Err(Error::Corrupt);
            }
            let runs = runs::decode(record::runs_bytes(&rec.buf, attr), nr.start_vcn)?;
            Ok(Data::NonResident { runs, nr, flags: attr.flags })
        } else {
            Ok(Data::Resident(attr.value(&rec.buf).to_vec()))
        }
    }

    /// Разобрать список атрибутов.
    fn attribute_list(&mut self, rec: &Rec, attr: &Attr) -> Result<Vec<ListEntry>> {
        let data = self.attr_data(rec, attr)?;
        let bytes = self.read_whole(&data, 1 << 22)?;
        let mut out = Vec::new();
        let mut at = 0usize;
        while at + 0x1A <= bytes.len() {
            let ty = u32_at(&bytes, at);
            let len = usize::from(u16_at(&bytes, at + 4));
            if len < 0x1A || at + len > bytes.len() {
                return Err(Error::Corrupt);
            }
            let name_len = usize::from(bytes[at + 6]);
            let name_off = usize::from(bytes[at + 7]);
            if name_off + name_len * 2 > len {
                return Err(Error::Corrupt);
            }
            out.push(ListEntry {
                ty,
                name: (0..name_len).map(|i| u16_at(&bytes, at + name_off + 2 * i)).collect(),
                start_vcn: u64_at(&bytes, at + 8),
                reference: u64_at(&bytes, at + 0x10),
            });
            at += len;
        }
        Ok(out)
    }

    /// Всё содержимое атрибута (не больше `limit` байт).
    fn read_whole(&mut self, data: &Data, limit: u64) -> Result<Vec<u8>> {
        match data {
            Data::Resident(value) => Ok(value.clone()),
            Data::NonResident { runs, nr, flags } => {
                if nr.size > limit || flags & record::ATTR_COMPRESSED != 0 {
                    return Err(Error::Corrupt);
                }
                let mut buf = vec![0u8; nr.size as usize];
                let init = nr.init.min(nr.size) as usize;
                self.read_runs(runs, 0, &mut buf[..init])?;
                Ok(buf)
            }
        }
    }

    // ------------------------------------------------------------- журнал

    /// Чист ли `$LogFile`: `true` — пуст или закрыт чисто.
    fn log_state(&mut self) -> Result<bool> {
        let rec = self.read_record(MFT_LOGFILE)?;
        let Some(Data::NonResident { runs, nr, .. }) = self.gather(&rec, record::AT_DATA, &[])? else {
            return Err(Error::Corrupt);
        };
        if nr.size < 8192 {
            return Err(Error::Corrupt);
        }
        let mut first = vec![0u8; 4096];
        self.read_runs(&runs, 0, &mut first)?;
        if first.iter().all(|b| *b == 0xFF) {
            return Ok(true);
        }
        let page = u32_at(&first, 0x10) as usize;
        let page = if (512..=65536).contains(&page) && page.is_power_of_two() { page } else { 4096 };
        let mut best: Option<(u64, bool)> = None;
        for index in 0..2u64 {
            let mut buf = vec![0u8; page];
            self.read_runs(&runs, index * page as u64, &mut buf)?;
            if &buf[0..4] == b"CHKD" {
                return Ok(false);
            }
            if &buf[0..4] != b"RSTR" || record::unfix(&mut buf).is_err() {
                continue;
            }
            let ra = usize::from(u16_at(&buf, 0x18));
            if ra + 0x30 > page {
                continue;
            }
            let lsn = u64_at(&buf, ra);
            let in_use = u16_at(&buf, ra + 0x0C);
            let flags = u16_at(&buf, ra + 0x0E);
            let clean = in_use == 0xFFFF || flags & 0x0002 != 0;
            if best.is_none_or(|(l, _)| lsn > l) {
                best = Some((lsn, clean));
            }
        }
        best.map(|(_, clean)| clean).ok_or(Error::Corrupt)
    }

    /// В корне `hiberfil.sys` с образом гибернации.
    fn hibernated(&mut self) -> bool {
        let Ok(root) = self.root() else {
            return false;
        };
        let Ok(node) = self.lookup(&root, "hiberfil.sys") else {
            return false;
        };
        if node.size < 4096 {
            return false;
        }
        let mut head = [0u8; 4];
        if self.read(&node, 0, &mut head).is_err() {
            return false;
        }
        matches!(&head, b"hibr" | b"HIBR" | b"wake" | b"WAKE")
    }

    // ------------------------------------------------------------- имена

    /// Полное сравнение имён (порядок в индексе `$I30`): без учёта регистра,
    /// при равенстве — с учётом.
    pub(crate) fn collate_names(&self, a: &[u16], b: &[u16]) -> Ordering {
        collate_names(&self.upcase, a, b)
    }

    /// Найти в `$I30` каталога `dir` записи, имя которых равно `name` по
    /// `cmp(upcase, name, key_name)`.
    pub(crate) fn find_names(
        &mut self,
        dir: u64,
        name: &[u16],
        cmp: fn(&[u16], &[u16], &[u16]) -> Ordering,
    ) -> Result<Vec<Vec<u8>>> {
        let up = core::mem::take(&mut self.upcase);
        let result = self.index_find_all(dir, &index::I30, &|key: &[u8]| cmp(&up, name, &index::key_name(key)));
        self.upcase = up;
        result
    }

    // ------------------------------------------------------------- чтение

    /// Корневой каталог.
    pub fn root(&mut self) -> Result<Node> {
        let rec = self.read_record(MFT_ROOT)?;
        let mut node = self.node_from_record(&rec, String::new(), MFT_ROOT)?;
        node.directory = true;
        Ok(node)
    }

    /// Узел из записи MFT (размер, время, атрибуты).
    fn node_from_record(&mut self, rec: &Rec, name: String, parent: u64) -> Result<Node> {
        if rec.flags() & record::FLAG_IN_USE == 0 || rec.base() != 0 {
            return Err(Error::NotFound);
        }
        let mut node = Node {
            name,
            reference: rec.reference(),
            parent,
            directory: rec.flags() & record::FLAG_DIRECTORY != 0,
            size: 0,
            attributes: 0,
            created: 0,
            modified: 0,
            accessed: 0,
        };
        let attrs = rec.attrs()?;
        if let Some(si) = attrs.iter().find(|a| a.ty == record::AT_STANDARD_INFORMATION && !a.non_resident) {
            let value = si.value(&rec.buf);
            if value.len() >= 0x24 {
                node.created = ntfs_to_unix(u64_at(value, 0));
                node.modified = ntfs_to_unix(u64_at(value, 8));
                node.accessed = ntfs_to_unix(u64_at(value, 0x18));
                node.attributes = u32_at(value, 0x20);
            }
        }
        if !node.directory {
            let has_list = attrs.iter().any(|a| a.ty == record::AT_ATTRIBUTE_LIST);
            let data = if has_list {
                self.gather(rec, record::AT_DATA, &[])?
            } else {
                match attrs.iter().find(|a| a.ty == record::AT_DATA && a.name.is_empty()) {
                    Some(attr) => Some(self.attr_data(rec, attr)?),
                    None => None,
                }
            };
            node.size = data.map_or(0, |d| d.size());
        }
        if node.directory {
            node.attributes |= FILE_DIRECTORY;
        }
        Ok(node)
    }

    /// Перечитать узел с тома (размер и время могли измениться).
    pub fn refresh(&mut self, node: &Node) -> Result<Node> {
        let rec = self.read_record(node.record())?;
        if rec.reference() != node.reference && node.record() != MFT_ROOT {
            return Err(Error::NotFound);
        }
        self.node_from_record(&rec, node.name.clone(), node.parent)
    }

    /// Узел из ключа индекса `$I30` (значение `$FILE_NAME`).
    fn node_from_key(&self, reference: u64, key: &[u8], parent: u64) -> Option<(Node, u8)> {
        if key.len() < 0x42 {
            return None;
        }
        let name_len = usize::from(key[0x40]);
        let namespace = key[0x41];
        if key.len() < 0x42 + name_len * 2 {
            return None;
        }
        let units = (0..name_len).map(|i| u16_at(key, 0x42 + 2 * i));
        let name: String = char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect();
        let attributes = u32_at(key, 0x38);
        let directory = attributes & (FILE_I30_INDEX | FILE_DIRECTORY) != 0;
        Some((
            Node {
                name,
                reference,
                parent,
                directory,
                size: if directory { 0 } else { u64_at(key, 0x30) },
                attributes: if directory { attributes | FILE_DIRECTORY } else { attributes },
                created: ntfs_to_unix(u64_at(key, 0x08)),
                modified: ntfs_to_unix(u64_at(key, 0x10)),
                accessed: ntfs_to_unix(u64_at(key, 0x20)),
            },
            namespace,
        ))
    }

    /// Содержимое каталога (без служебных файлов и коротких имён DOS).
    pub fn list(&mut self, dir: &Node) -> Result<Vec<Node>> {
        if !dir.directory {
            return Err(Error::NotDir);
        }
        let entries = self.index_entries(dir.record(), &index::I30)?;
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let reference = u64_at(&entry, 0);
            let number = reference & 0x0000_FFFF_FFFF_FFFF;
            let key_len = usize::from(u16_at(&entry, 0x0A));
            if entry.len() < 0x10 + key_len {
                continue;
            }
            let Some((node, namespace)) = self.node_from_key(reference, &entry[0x10..0x10 + key_len], dir.record()) else {
                continue;
            };
            if namespace == NS_DOS || number == dir.record() {
                continue;
            }
            if dir.record() == MFT_ROOT && number < MFT_FIRST_USER {
                continue;
            }
            out.push(node);
        }
        Ok(out)
    }

    /// Найти имя в каталоге без учёта регистра (точное совпадение — первым).
    pub fn lookup(&mut self, dir: &Node, name: &str) -> Result<Node> {
        if !dir.directory {
            return Err(Error::NotDir);
        }
        let wanted: Vec<u16> = name.encode_utf16().collect();
        let entry = self.find_name(dir.record(), &wanted)?.ok_or(Error::NotFound)?;
        let reference = u64_at(&entry, 0);
        let number = reference & 0x0000_FFFF_FFFF_FFFF;
        if dir.record() == MFT_ROOT && number < MFT_FIRST_USER {
            return Err(Error::NotFound);
        }
        let key_len = usize::from(u16_at(&entry, 0x0A));
        let (node, _) =
            self.node_from_key(reference, &entry[0x10..0x10 + key_len], dir.record()).ok_or(Error::Corrupt)?;
        let rec = self.read_record(number)?;
        if rec.reference() != reference {
            return Err(Error::Corrupt);
        }
        self.node_from_record(&rec, node.name, dir.record())
    }

    /// Запись индекса `$I30` с именем `wanted` (без учёта регистра;
    /// короткое имя DOS не считается).
    pub(crate) fn find_name(&mut self, dir: u64, wanted: &[u16]) -> Result<Option<Vec<u8>>> {
        let found = self.find_names(dir, wanted, compare_upcase)?;
        let mut best: Option<Vec<u8>> = None;
        for entry in found {
            let key = index::entry_key(&entry);
            if key.len() < 0x42 || key[0x41] == NS_DOS {
                continue;
            }
            if index::key_name(key) == wanted {
                return Ok(Some(entry));
            }
            if best.is_none() {
                best = Some(entry);
            }
        }
        Ok(best)
    }

    /// Прочитать файл с `offset`; вернуть, сколько прочитано (меньше — конец).
    pub fn read(&mut self, node: &Node, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let rec = self.read_record(node.record())?;
        if rec.flags() & record::FLAG_IN_USE == 0 {
            return Err(Error::NotFound);
        }
        if rec.flags() & record::FLAG_DIRECTORY != 0 {
            return Err(Error::IsDir);
        }
        if self.si_attributes(&rec) & FILE_ENCRYPTED != 0 {
            return Err(Error::Encrypted);
        }
        let Some(data) = self.gather(&rec, record::AT_DATA, &[])? else {
            return Ok(0);
        };
        self.read_data(node.record(), &data, offset, buf)
    }

    pub(crate) fn si_attributes(&self, rec: &Rec) -> u32 {
        match rec.find(record::AT_STANDARD_INFORMATION, &[]) {
            Ok(Some(si)) if !si.non_resident && si.value(&rec.buf).len() >= 0x24 => u32_at(si.value(&rec.buf), 0x20),
            _ => 0,
        }
    }

    /// Прочитать из содержимого атрибута.
    fn read_data(&mut self, record: u64, data: &Data, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let size = data.size();
        if offset >= size {
            return Ok(0);
        }
        let len = usize::try_from((size - offset).min(buf.len() as u64)).unwrap_or(buf.len());
        let buf = &mut buf[..len];
        match data {
            Data::Resident(value) => {
                buf.copy_from_slice(&value[offset as usize..offset as usize + len]);
            }
            Data::NonResident { runs, nr, flags } => {
                if flags & record::ATTR_COMPRESSED != 0 && nr.compression_unit != 0 {
                    self.read_compressed(record, runs, nr, offset, buf)?;
                } else {
                    let init = nr.init.min(size);
                    let from_disk = if offset >= init { 0 } else { ((init - offset) as usize).min(len) };
                    self.read_runs(runs, offset, &mut buf[..from_disk])?;
                    buf[from_disk..].fill(0);
                }
            }
        }
        Ok(len)
    }

    /// Чтение сжатого файла: по единицам сжатия.
    fn read_compressed(&mut self, record: u64, runs: &[Run], nr: &NonResident, offset: u64, buf: &mut [u8]) -> Result<()> {
        let shift = self.cluster_shift;
        if nr.compression_unit > 8 || shift > 16 {
            return Err(Error::Corrupt);
        }
        let cu_clusters = 1u64 << nr.compression_unit;
        let cu_bytes = cu_clusters << shift;
        let mut done = 0usize;
        while done < buf.len() {
            let at = offset + done as u64;
            let unit = at / cu_bytes;
            let within = (at % cu_bytes) as usize;
            let take = (buf.len() - done).min(cu_bytes as usize - within);
            let cached = matches!(&self.cu_cache, Some((r, u, _)) if *r == record && *u == unit);
            if !cached {
                let bytes = self.decompress_unit(runs, unit, cu_clusters)?;
                self.cu_cache = Some((record, unit, bytes));
            }
            if let Some((_, _, bytes)) = &self.cu_cache {
                buf[done..done + take].copy_from_slice(&bytes[within..within + take]);
            }
            done += take;
        }
        // Дальше действительных данных — нули.
        let init = nr.init.min(nr.size);
        if offset + buf.len() as u64 > init {
            let from = init.saturating_sub(offset) as usize;
            buf[from..].fill(0);
        }
        Ok(())
    }

    /// Одна единица сжатия целиком (распакованная).
    fn decompress_unit(&mut self, runs: &[Run], unit: u64, cu_clusters: u64) -> Result<Vec<u8>> {
        let shift = self.cluster_shift;
        let first = unit * cu_clusters;
        let mut real: Vec<(u64, u64)> = Vec::new();
        let mut vcn = first;
        let mut holes = 0u64;
        while vcn < first + cu_clusters {
            match runs::lookup(runs, vcn) {
                None => {
                    holes += first + cu_clusters - vcn;
                    break;
                }
                Some((lcn, left)) => {
                    let take = left.min(first + cu_clusters - vcn);
                    match lcn {
                        Some(lcn) => real.push((lcn, take)),
                        None => holes += take,
                    }
                    vcn += take;
                }
            }
        }
        let mut out = vec![0u8; (cu_clusters << shift) as usize];
        if holes == 0 {
            self.read_runs(runs, first << shift, &mut out)?;
            return Ok(out);
        }
        let stored: u64 = real.iter().map(|(_, n)| n).sum();
        if stored == 0 {
            return Ok(out);
        }
        let mut packed = vec![0u8; (stored << shift) as usize];
        let mut done = 0usize;
        for (lcn, count) in real {
            if lcn.checked_add(count).is_none_or(|end| end > self.clusters) {
                return Err(Error::Corrupt);
            }
            let bytes = (count << shift) as usize;
            self.dev_read(lcn << shift, &mut packed[done..done + bytes])?;
            done += bytes;
        }
        let got = lznt1::decompress(&packed, &mut out)?;
        out[got..].fill(0);
        Ok(out)
    }

    // ------------------------------------------------------- битовая карта

    fn bitmap_chunk(&mut self, chunk: u64) -> Result<&mut Vec<u8>> {
        if !self.bitmap_cache.contains_key(&chunk) {
            if self.bitmap_cache.len() >= BITMAP_CHUNKS_CACHED {
                let first = *self.bitmap_cache.keys().next().unwrap_or(&0);
                self.bitmap_cache.remove(&first);
            }
            let at = chunk * BITMAP_CHUNK as u64;
            let len = (self.bitmap_size - at).min(BITMAP_CHUNK as u64) as usize;
            let mut buf = vec![0u8; len];
            let runs = core::mem::take(&mut self.bitmap_runs);
            let result = self.read_runs(&runs, at, &mut buf);
            self.bitmap_runs = runs;
            result?;
            self.bitmap_cache.insert(chunk, buf);
        }
        self.bitmap_cache.get_mut(&chunk).ok_or(Error::Corrupt)
    }

    fn count_free(&mut self) -> Result<u64> {
        let mut used = 0u64;
        let chunks = self.clusters.div_ceil(8).div_ceil(BITMAP_CHUNK as u64);
        let clusters = self.clusters;
        for chunk in 0..chunks {
            let bytes = self.bitmap_chunk(chunk)?.clone();
            for (i, byte) in bytes.iter().enumerate() {
                let first = (chunk * BITMAP_CHUNK as u64 + i as u64) * 8;
                if first >= clusters {
                    break;
                }
                if first + 8 <= clusters {
                    used += u64::from(byte.count_ones());
                } else {
                    for bit in 0..(clusters - first) {
                        used += u64::from(byte >> bit & 1);
                    }
                }
            }
        }
        Ok(clusters.saturating_sub(used))
    }

    /// Занят ли кластер.
    fn cluster_used(&mut self, lcn: u64) -> Result<bool> {
        let byte = lcn / 8;
        let chunk = byte / BITMAP_CHUNK as u64;
        let bytes = self.bitmap_chunk(chunk)?;
        Ok(bytes.get((byte % BITMAP_CHUNK as u64) as usize).is_none_or(|b| b >> (lcn % 8) & 1 != 0))
    }
}

fn upcased(up: &[u16], unit: u16) -> u16 {
    up.get(usize::from(unit)).copied().unwrap_or(unit)
}

/// Сравнение имён без учёта регистра.
pub(crate) fn compare_upcase(up: &[u16], a: &[u16], b: &[u16]) -> Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        match upcased(up, *x).cmp(&upcased(up, *y)) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    a.len().cmp(&b.len())
}

/// Полное сравнение имён (без учёта регистра, при равенстве — с учётом).
pub(crate) fn collate_names(up: &[u16], a: &[u16], b: &[u16]) -> Ordering {
    match compare_upcase(up, a, b) {
        Ordering::Equal => a.cmp(b),
        other => other,
    }
}

/// Запись списка атрибутов.
#[derive(Debug, Clone)]
pub(crate) struct ListEntry {
    pub ty: u32,
    pub name: Vec<u16>,
    pub start_vcn: u64,
    pub reference: u64,
}
