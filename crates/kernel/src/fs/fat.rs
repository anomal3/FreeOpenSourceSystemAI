//! FAT32: чтение, а для флешек (21.12) и запись — см. раздел «Запись» внизу.
//!
//! Формат выбран не из любви к нему: спецификация UEFI требует, чтобы системный
//! раздел (ESP) был FAT, и прошивка читает загрузчик именно оттуда. Значит, ядру
//! всё равно придётся уметь FAT, и дешевле смонтировать тот же раздел, чем
//! заводить второй формат ради первых шагов.
//!
//! Реализация умышленно только читает. Запись в FAT — это отдельная история про
//! аллокацию кластеров, обновление обеих копий таблицы и FSInfo, и без журнала
//! любое падение посреди операции оставляет том в противоречивом состоянии.
//! Всё, что нужно этой фазе, — прочитать образ, собранный на хосте.
//!
//! # Что здесь считается внешними данными
//!
//! Всё, что пришло с носителя: поля BPB, номера кластеров, длины, записи
//! каталогов. Ни одно из них не используется без проверки границ, ни одна
//! структура не восстанавливается приведением указателя (выравнивание буфера
//! ничем не гарантировано) — только побайтовым чтением через `from_le_bytes`.
//! Поэтому во всём модуле нет ни одного `unsafe`.
//!
//! # Почему не крейт `fatfs`
//!
//! Опубликованная версия `fatfs` (0.3.6) в режиме `no_std` тянет `core_io` —
//! крейт, который работает только на конкретных ночных сборках и давно не
//! обновлялся; вариант с собственным трейтом `IoBase`, не требующий `core_io`,
//! живёт только в неопубликованной ветке. Плюс `fatfs` — это ФС на чтение и
//! запись поверх `Read + Write + Seek` с собственной буферизацией, то есть к
//! нему всё равно понадобился бы адаптер от [`BlockDevice`] и слой трансляции
//! ошибок, который схлопнул бы всё разнообразие [`VfsError`] в одну «io error».
//! Читающая половина FAT32 — это разбор BPB, обход цепочки и склейка LFN;
//! ровно то, что написано ниже, и ровно то, что мы обязаны проверять сами.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::sync::SpinLock;
use crate::vfs::{
    BLOCK_SIZE, BlockDevice, DirEntry, FileSystem, Metadata, Node, NodeKind, VfsError, VfsResult,
};

/// Размер записи каталога. Одинаков для короткой записи и для LFN.
const DIR_ENTRY_SIZE: usize = 32;

const ATTR_READ_ONLY: u8 = 0x01;
const ATTR_HIDDEN: u8 = 0x02;
const ATTR_SYSTEM: u8 = 0x04;
const ATTR_VOLUME_ID: u8 = 0x08;
const ATTR_DIRECTORY: u8 = 0x10;

/// Комбинация атрибутов, которой помечена запись длинного имени. Выбрана
/// авторами формата так, чтобы старые драйверы (знающие только 8.3) сочли
/// запись «скрытым системным томом только для чтения» и не показывали её.
const ATTR_LONG_NAME: u8 = ATTR_READ_ONLY | ATTR_HIDDEN | ATTR_SYSTEM | ATTR_VOLUME_ID;

/// Маска, по которой распознаётся LFN: сравнивать нужно младшие шесть бит, а не
/// весь байт — старшие два (`0x40`, `0x80`) зарезервированы и могут быть чем
/// угодно.
const ATTR_LONG_NAME_MASK: u8 = 0x3F;

/// Первый байт записи: каталог закончился, дальше смотреть незачем.
const ENTRY_END: u8 = 0x00;
/// Первый байт записи: запись удалена.
const ENTRY_FREE: u8 = 0xE5;
/// Настоящий первый байт имени, если в записи стоит `0x05`: значение `0xE5`
/// встречается как первый байт двухбайтовой японской кодировки и подменяется,
/// чтобы не выглядеть удалённой записью.
const ENTRY_KANJI_E5: u8 = 0x05;

/// Сколько символов имени несёт одна LFN-запись: 5 + 6 + 2, разнесённые по трём
/// кускам вокруг полей, которые старый драйвер читает как короткую запись.
const LFN_CHARS_PER_ENTRY: usize = 13;
/// Максимум LFN-записей на одно имя: 20 * 13 = 260 >= 255 символов предела.
const LFN_MAX_ENTRIES: usize = 20;
/// Бит в поле порядка, помечающий последнюю (то есть лежащую первой) запись.
const LFN_LAST: u8 = 0x40;
/// Смещения символов внутри LFN-записи.
const LFN_OFFSETS: [usize; LFN_CHARS_PER_ENTRY] =
    [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];

/// Значения элемента FAT: `>= 0x0FFF_FFF8` — конец цепочки.
const CLUSTER_EOC: u32 = 0x0FFF_FFF8;
/// Кластер помечен сбойным.
const CLUSTER_BAD: u32 = 0x0FFF_FFF7;
/// Значащих бит в элементе таблицы: четыре старших зарезервированы.
const FAT_ENTRY_MASK: u32 = 0x0FFF_FFFF;

/// Граница, ниже которой том — не FAT32. См. [`Layout::parse`].
const MIN_FAT32_CLUSTERS: u32 = 65525;

/// Потолок на число записей в одном каталоге. Спецификация ограничивает каталог
/// 2 МиБ, то есть 65536 записями; всё, что больше, — испорченная цепочка,
/// которую незачем дочитывать до конца.
const MAX_DIR_ENTRIES: u32 = 65_536;

/// Сколько секторов держим в кеше. Хватает: цепочка читается последовательно,
/// поэтому подряд идущие кластеры попадают в один и тот же сектор FAT (128
/// элементов на 512 байт), а данные полными секторами идут мимо кеша прямо в
/// буфер вызывающего.
const CACHE_SLOTS: usize = 4;

// -----------------------------------------------------------------------------
// Чтение полей из сырого буфера
// -----------------------------------------------------------------------------

fn u16_at(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn u32_at(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

/// Буфер под данные с носителя. Размер приходит из образа, поэтому выделяется
/// через `try_reserve`: отказ кучи — это [`VfsError::OutOfMemory`], а не паника.
fn alloc_buf(len: usize) -> VfsResult<Vec<u8>> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(len).map_err(|_| VfsError::OutOfMemory)?;
    buf.resize(len, 0);
    Ok(buf)
}

// -----------------------------------------------------------------------------
// Геометрия тома
// -----------------------------------------------------------------------------

/// Разобранный и проверенный BPB.
///
/// Все поля уже приведены к абсолютным номерам секторов и кластеров: дальше по
/// коду сырых значений из образа нет.
#[derive(Debug, Clone, Copy)]
pub struct Geometry {
    pub bytes_per_sector: u32,
    pub sectors_per_cluster: u32,
    /// Байт в кластере — произведение двух полей выше, посчитанное один раз.
    pub cluster_bytes: u32,
    /// Первый сектор активной копии FAT.
    pub fat_start: u32,
    pub fat_sectors: u32,
    pub num_fats: u32,
    /// Первый сектор области данных: с него начинается кластер номер 2.
    pub first_data_sector: u32,
    /// Число кластеров данных. Именно оно определяет тип FAT.
    pub total_clusters: u32,
    /// Наибольший допустимый номер кластера (`total_clusters + 1`, потому что
    /// нумерация данных начинается с двойки).
    pub max_cluster: u32,
    pub root_cluster: u32,
    /// Во сколько блоков [`BLOCK_SIZE`] превращается один сектор тома.
    pub blocks_per_sector: u32,
    /// First sector of the first FAT copy (21.12, writing).
    pub reserved_sectors: u32,
    /// The copies of the FAT are mirrored (ExtFlags bit 7 clear): a write
    /// goes to all of them, otherwise only to the active one.
    pub mirrored: bool,
    /// Sector of FSInfo, 0 - none.
    pub fsinfo_sector: u32,
}

impl Geometry {
    /// Разобрать загрузочный сектор.
    ///
    /// # Как определяется, что это FAT32
    ///
    /// Не по строке `"FAT32   "` в поле `BS_FilSysType` — она информационная, её
    /// не обязаны заполнять правильно, и спецификация Microsoft прямо запрещает
    /// на неё опираться. Тип FAT определяется **числом кластеров данных**:
    ///
    /// ```text
    /// RootDirSectors = (RootEntCnt * 32 + BytsPerSec - 1) / BytsPerSec
    /// DataSectors    = TotSec - (RsvdSecCnt + NumFATs * FATSz + RootDirSectors)
    /// Clusters       = DataSectors / SecPerClus
    /// ```
    ///
    /// `Clusters < 4085` — FAT12, `< 65525` — FAT16, иначе FAT32. Границы
    /// именно такие (а не круглые `4096`/`65536`) — так исторически считает
    /// эталонная реализация, и любое «уточнение» разъезжается с чужими
    /// форматтерами на томах у самой границы.
    ///
    /// Дополнительно у настоящего FAT32 обязаны быть нулевыми `RootEntCnt` и
    /// `FATSz16`: корень здесь — обычная цепочка кластеров, а не выделенная
    /// область фиксированного размера.
    fn parse(boot: &[u8], device_blocks: u64) -> VfsResult<Self> {
        if boot.len() < BLOCK_SIZE {
            return Err(VfsError::Corrupt);
        }
        // Сигнатура и первая инструкция перехода: дешёвая отсечка «это вообще не
        // загрузочный сектор», до того как мы начнём верить его числам.
        if u16_at(boot, 510) != 0xAA55 {
            return Err(VfsError::Corrupt);
        }
        if !matches!(boot[0], 0xEB | 0xE9) {
            return Err(VfsError::Corrupt);
        }

        let bytes_per_sector = u32::from(u16_at(boot, 11));
        // Ограничение сверху не наше: спецификация допускает ровно эти четыре
        // размера. Кратность BLOCK_SIZE нужна, чтобы сектор тома складывался из
        // целого числа блоков устройства.
        if !matches!(bytes_per_sector, 512 | 1024 | 2048 | 4096) {
            return Err(VfsError::Corrupt);
        }
        let blocks_per_sector = bytes_per_sector / BLOCK_SIZE as u32;

        let sectors_per_cluster = u32::from(boot[13]);
        if sectors_per_cluster == 0
            || !sectors_per_cluster.is_power_of_two()
            || sectors_per_cluster > 128
        {
            return Err(VfsError::Corrupt);
        }
        // Обе величины уже ограничены сверху, поэтому кластер не превысит
        // 512 КиБ — важно, потому что именно столько составит буфер, который
        // выделяется под чтение каталога.
        let cluster_bytes = bytes_per_sector
            .checked_mul(sectors_per_cluster)
            .ok_or(VfsError::Corrupt)?;

        let reserved_sectors = u32::from(u16_at(boot, 14));
        if reserved_sectors == 0 {
            return Err(VfsError::Corrupt);
        }
        let num_fats = u32::from(boot[16]);
        if num_fats == 0 || num_fats > 8 {
            return Err(VfsError::Corrupt);
        }

        let root_entries = u32::from(u16_at(boot, 17));
        let fat_size_16 = u32::from(u16_at(boot, 22));
        let total_16 = u32::from(u16_at(boot, 19));

        // Оба поля имеют по «узкой» и «широкой» версии: нулевая узкая означает
        // «смотри широкую». Так FAT32 расширили, не сломав раскладку FAT16.
        let fat_sectors = if fat_size_16 != 0 { fat_size_16 } else { u32_at(boot, 36) };
        let total_sectors = if total_16 != 0 { total_16 } else { u32_at(boot, 32) };
        if fat_sectors == 0 || total_sectors == 0 {
            return Err(VfsError::Corrupt);
        }

        let root_dir_sectors = (root_entries * 32).div_ceil(bytes_per_sector);
        // В u64, потому что произведение u32 * u32 переполняется, а числа
        // приехали из образа и правдоподобными быть не обязаны.
        let meta_sectors = u64::from(reserved_sectors)
            + u64::from(num_fats) * u64::from(fat_sectors)
            + u64::from(root_dir_sectors);
        if meta_sectors >= u64::from(total_sectors) {
            return Err(VfsError::Corrupt);
        }
        let data_sectors = u64::from(total_sectors) - meta_sectors;
        let total_clusters = (data_sectors / u64::from(sectors_per_cluster)) as u32;

        if total_clusters < MIN_FAT32_CLUSTERS {
            // Структурно это может быть совершенно исправный FAT12/FAT16 —
            // просто не тот формат, который мы умеем.
            return Err(VfsError::Unsupported);
        }
        if root_entries != 0 || fat_size_16 != 0 {
            // Число кластеров говорит «FAT32», а поля — «FAT16». Заголовку
            // нельзя верить целиком, значит и остальным его полям тоже.
            return Err(VfsError::Corrupt);
        }

        // saturating: `total_clusters` пришло из образа и может быть каким
        // угодно, а переполнение здесь означало бы панику в разборе заголовка.
        let mut max_cluster = total_clusters.saturating_add(1);

        // Активная копия FAT. Обычно копии зеркалируются и годится любая, но
        // если в ExtFlags взведён бит 7, зеркалирование выключено и достоверна
        // ровно одна копия — та, чей номер лежит в младших четырёх битах.
        let ext_flags = u16_at(boot, 40);
        let active_fat = if ext_flags & 0x0080 != 0 { u32::from(ext_flags & 0x000F) } else { 0 };
        if active_fat >= num_fats {
            return Err(VfsError::Corrupt);
        }
        let fat_start = reserved_sectors
            .checked_add(active_fat.checked_mul(fat_sectors).ok_or(VfsError::Corrupt)?)
            .ok_or(VfsError::Corrupt)?;

        // Таблица обязана покрывать все кластеры. Если она короче заявленного,
        // мы не отказываем в монтировании, а сужаем диапазон допустимых
        // кластеров до того, что реально описано: так любое обращение за
        // границу таблицы становится обычным «нет такого кластера», а не
        // чтением соседних данных как элементов FAT.
        let fat_capacity = (u64::from(fat_sectors) * u64::from(bytes_per_sector) / 4)
            .min(u64::from(u32::MAX)) as u32;
        if fat_capacity < 3 {
            return Err(VfsError::Corrupt);
        }
        max_cluster = max_cluster.min(fat_capacity - 1);

        let first_data_sector = u32::try_from(meta_sectors).map_err(|_| VfsError::Corrupt)?;

        let root_cluster = u32_at(boot, 44) & FAT_ENTRY_MASK;
        if root_cluster < 2 || root_cluster > max_cluster {
            return Err(VfsError::Corrupt);
        }

        // Метаданные должны физически помещаться на устройство. Дальше границы
        // проверяет каждое чтение, но том, у которого уже FAT не помещается,
        // лучше отвергнуть сразу и внятно.
        let fat_end_blocks = (u64::from(fat_start) + u64::from(fat_sectors))
            .checked_mul(u64::from(blocks_per_sector));
        match fat_end_blocks {
            Some(end) if end <= device_blocks => {}
            _ => return Err(VfsError::Corrupt),
        }

        Ok(Self {
            bytes_per_sector,
            sectors_per_cluster,
            cluster_bytes,
            fat_start,
            fat_sectors,
            num_fats,
            first_data_sector,
            total_clusters,
            max_cluster,
            root_cluster,
            blocks_per_sector,
            reserved_sectors,
            mirrored: ext_flags & 0x0080 == 0,
            fsinfo_sector: {
                let at = u32::from(u16_at(boot, 48));
                if at == 0 || at == 0xFFFF || at >= reserved_sectors { 0 } else { at }
            },
        })
    }
}

// -----------------------------------------------------------------------------
// Кеш секторов
// -----------------------------------------------------------------------------

struct CacheSlot {
    sector: Option<u64>,
    data: Vec<u8>,
}

/// Кеш на несколько секторов.
///
/// Нужен ровно за тем, чтобы обход цепочки и чтение по одному байту не
/// превращались в чтение сектора на каждое обращение. Вытеснение —
/// круговое: держать здесь LRU не за что, слотов всего [`CACHE_SLOTS`], а
/// сплошные куски данных идут мимо кеша прямо в буфер вызывающего.
struct SectorCache {
    slots: Vec<CacheSlot>,
    victim: usize,
}

impl SectorCache {
    fn new(sector_bytes: usize) -> VfsResult<Self> {
        let mut slots = Vec::new();
        slots.try_reserve_exact(CACHE_SLOTS).map_err(|_| VfsError::OutOfMemory)?;
        for _ in 0..CACHE_SLOTS {
            slots.push(CacheSlot { sector: None, data: alloc_buf(sector_bytes)? });
        }
        Ok(Self { slots, victim: 0 })
    }
}

// -----------------------------------------------------------------------------
// Том
// -----------------------------------------------------------------------------

struct Volume {
    device: Box<dyn BlockDevice>,
    geometry: Geometry,
    cache: SpinLock<SectorCache>,
    /// Карты цепочек крупных файлов, последняя нужная — в конце (05.11).
    ///
    /// Без них каждое чтение шло по цепочке от начала файла: программа в
    /// 4,7 МиБ на RAM-диске с кластером 512 байт подгружалась страницами, и
    /// страница в конце файла стоила девяти тысяч шагов по FAT. Подсказка
    /// «где остановилось прошлое чтение» (04.11) помогала только чтению
    /// вперёд, а страницы программы подгружаются вразнобой: запуск NetSurf
    /// всё равно делал ~870 тыс. шагов на ~600 чтений — полторы тысячи на
    /// страницу. На телефоне каждый промах кеша секторов FAT — это 64
    /// некешируемых чтения RAM-диска. Том только для чтения: цепочки не
    /// меняются, и карта не устаревает.
    maps: SpinLock<Vec<Arc<ChainMap>>>,
    /// Mounted for writing (21.12, USB sticks): every change goes straight
    /// to the device, FAT copies, directory entries and data alike.
    writable: bool,
    /// Writers one at a time (allocation, directory slots).
    writer: crate::sync::Mutex<WriteState>,
    /// Bumped by every write, under the cache lock: a reader that missed
    /// does not put a sector read before the write into the cache.
    generation: core::sync::atomic::AtomicU64,
}

/// What the writer keeps between operations.
struct WriteState {
    /// Where to look for a free cluster first.
    next_free: u32,
    /// FSInfo already marked «free count unknown».
    fsinfo_done: bool,
    /// The last place a write reached: (first cluster of the file, index in
    /// the chain, cluster) - sequential writes do not walk the chain anew.
    cursor: Option<(u32, u64, u32)>,
    /// The end of the chain last grown: (first cluster, length, last).
    tail: Option<(u32, u64, u32)>,
}

impl WriteState {
    /// Chains were cut or freed: what the writer remembers is stale.
    fn forget(&mut self) {
        self.cursor = None;
        self.tail = None;
    }
}

/// Сколько карт цепочек держит том.
const MAPS: usize = 16;

/// Файлы не длиннее стольких кластеров читаются обходом: шагов немного, а
/// карта на каждый мелкий файл только вытесняла бы карты крупных.
const MAP_MIN_CLUSTERS: u64 = 64;

/// Потолок кусков в карте. Образы, собранные `xtask`, кладут файл одним
/// куском; раздробленнее этого файл читается обходом, как раньше.
const MAP_MAX_RUNS: usize = 1024;

/// Цепочка файла кусками подряд идущих кластеров.
struct ChainMap {
    /// Первый кластер файла — им карта и опознаётся.
    start: u32,
    /// Номер кластера в файле, с которого начинается кусок, его первый
    /// кластер на томе и длина в кластерах; по возрастанию номера.
    runs: Vec<(u64, u32, u32)>,
}

impl ChainMap {
    /// Кластер тома под номером `index` в файле и сколько кластеров куска
    /// осталось от него (включая его самого). `None` — за концом цепочки.
    fn locate(&self, index: u64) -> Option<(u32, u32)> {
        let at = self.runs.partition_point(|(first, _, _)| *first <= index).checked_sub(1)?;
        let (first, cluster, len) = self.runs[at];
        let into = index - first;
        if into >= u64::from(len) {
            return None;
        }
        Some((cluster + into as u32, len - into as u32))
    }
}

impl Volume {
    /// Прочитать подряд идущие секторы тома прямо в `buf`, мимо кеша.
    fn read_sectors(&self, sector: u64, buf: &mut [u8]) -> VfsResult<()> {
        if buf.is_empty() || buf.len() % BLOCK_SIZE != 0 {
            return Err(VfsError::OutOfBounds);
        }
        let blocks = (buf.len() / BLOCK_SIZE) as u64;
        let start = sector
            .checked_mul(u64::from(self.geometry.blocks_per_sector))
            .ok_or(VfsError::OutOfBounds)?;
        let end = start.checked_add(blocks).ok_or(VfsError::OutOfBounds)?;
        if end > self.device.block_count() {
            return Err(VfsError::OutOfBounds);
        }
        self.device.read_blocks(start, buf)
    }

    /// Выполнить `f` над содержимым сектора, подняв его в кеш при промахе.
    ///
    /// `f` вызывается с удержанным замком, поэтому обязана быть короткой: это
    /// копирование нескольких байт, не более.
    ///
    /// hw-log17: the device read of a miss went on under the cache's spin
    /// lock - one slow USB transfer of the stick kept interrupts off for
    /// 166 ms on that CPU, and every CPU wanting the FAT cache spun. Now a
    /// miss reads into its own buffer with no lock held and then takes a slot;
    /// if another reader brought the same sector in meanwhile, its copy is
    /// used (the volume is read-only, both copies are the same).
    fn with_sector<R>(&self, sector: u64, f: impl FnOnce(&[u8]) -> R) -> VfsResult<R> {
        let generation = {
            let cache = self.cache.lock();
            if let Some(hit) = cache.slots.iter().position(|slot| slot.sector == Some(sector)) {
                return Ok(f(&cache.slots[hit].data));
            }
            self.generation.load(core::sync::atomic::Ordering::Acquire)
        };

        let mut buf = alloc_buf(self.geometry.bytes_per_sector as usize)?;
        self.read_sectors(sector, &mut buf)?;

        let mut cache = self.cache.lock();
        // A write went on meanwhile (21.12): this copy may predate it - used
        // once, not cached.
        if self.generation.load(core::sync::atomic::Ordering::Acquire) != generation {
            let result = f(&buf);
            drop(cache);
            drop(buf);
            return Ok(result);
        }
        if let Some(hit) = cache.slots.iter().position(|slot| slot.sector == Some(sector)) {
            let result = f(&cache.slots[hit].data);
            drop(cache);
            drop(buf);
            return Ok(result);
        }
        let index = cache.victim;
        cache.victim = (index + 1) % CACHE_SLOTS;
        let old = core::mem::replace(&mut cache.slots[index].data, buf);
        cache.slots[index].sector = Some(sector);
        let result = f(&cache.slots[index].data);
        drop(cache);
        // The old buffer goes back to the heap with no lock held.
        drop(old);
        Ok(result)
    }

    /// Элемент таблицы FAT для кластера.
    fn fat_entry(&self, cluster: u32) -> VfsResult<u32> {
        if cluster < 2 || cluster > self.geometry.max_cluster {
            return Err(VfsError::Corrupt);
        }
        let offset = u64::from(cluster) * 4;
        let sector_bytes = u64::from(self.geometry.bytes_per_sector);
        let sector = u64::from(self.geometry.fat_start) + offset / sector_bytes;
        let within = (offset % sector_bytes) as usize;
        let raw = self.with_sector(sector, |data| u32_at(data, within))?;
        Ok(raw & FAT_ENTRY_MASK)
    }

    /// Следующий кластер цепочки: `None` — цепочка кончилась.
    fn next_cluster(&self, cluster: u32) -> VfsResult<Option<u32>> {
        let entry = self.fat_entry(cluster)?;
        if entry >= CLUSTER_EOC {
            return Ok(None);
        }
        // Свободный (0), зарезервированный (1), сбойный или выходящий за том
        // кластер внутри цепочки означает ровно одно: таблица испорчена.
        if entry < 2 || entry == CLUSTER_BAD || entry > self.geometry.max_cluster {
            return Err(VfsError::Corrupt);
        }
        Ok(Some(entry))
    }

    /// Начать обход цепочки с кластера `start`.
    ///
    /// `start == 0` — пустой файл: FAT записывает нулевой кластер там, где
    /// данных нет вовсе.
    fn chain(&self, start: u32) -> VfsResult<Chain<'_>> {
        let next = if start == 0 {
            None
        } else if start < 2 || start > self.geometry.max_cluster {
            return Err(VfsError::Corrupt);
        } else {
            Some(start)
        };
        let budget = self.geometry.total_clusters.saturating_add(1);
        Ok(Chain { volume: self, next, budget })
    }

    fn cluster_sector(&self, cluster: u32) -> VfsResult<u64> {
        if cluster < 2 || cluster > self.geometry.max_cluster {
            return Err(VfsError::Corrupt);
        }
        Ok(u64::from(self.geometry.first_data_sector)
            + u64::from(cluster - 2) * u64::from(self.geometry.sectors_per_cluster))
    }

    /// Прочитать кластер целиком. `buf` обязан быть размером с кластер.
    fn read_cluster(&self, cluster: u32, buf: &mut [u8]) -> VfsResult<()> {
        if buf.len() != self.geometry.cluster_bytes as usize {
            return Err(VfsError::OutOfBounds);
        }
        let sector = self.cluster_sector(cluster)?;
        self.read_sectors(sector, buf)
    }

    /// Прочитать кусок внутри одного кластера.
    ///
    /// Целые секторы читаются напрямую в `dst`; через кеш проходят только
    /// неполные края, ради которых и заведён кеш.
    fn read_in_cluster(&self, cluster: u32, offset: usize, dst: &mut [u8]) -> VfsResult<()> {
        let sector_bytes = self.geometry.bytes_per_sector as usize;
        if offset + dst.len() > self.geometry.cluster_bytes as usize {
            return Err(VfsError::OutOfBounds);
        }
        let base = self.cluster_sector(cluster)?;
        let mut sector = base + (offset / sector_bytes) as u64;
        let mut within = offset % sector_bytes;
        let mut done = 0usize;

        while done < dst.len() {
            let remaining = dst.len() - done;
            if within == 0 && remaining >= sector_bytes {
                let whole = remaining / sector_bytes;
                let bytes = whole * sector_bytes;
                self.read_sectors(sector, &mut dst[done..done + bytes])?;
                sector += whole as u64;
                done += bytes;
            } else {
                let chunk = core::cmp::min(sector_bytes - within, remaining);
                self.with_sector(sector, |data| {
                    dst[done..done + chunk].copy_from_slice(&data[within..within + chunk]);
                })?;
                sector += 1;
                done += chunk;
                within = 0;
            }
        }
        Ok(())
    }

    /// Прочитать файл по смещению. Возвращает, сколько байт реально прочитано:
    /// у конца файла это меньше запрошенного.
    fn read_file(
        &self,
        start_cluster: u32,
        size: u64,
        offset: u64,
        dst: &mut [u8],
    ) -> VfsResult<usize> {
        if offset >= size {
            return Ok(0);
        }
        let want = core::cmp::min(dst.len() as u64, size - offset) as usize;
        if want == 0 {
            return Ok(0);
        }

        let cluster_bytes = u64::from(self.geometry.cluster_bytes);
        let target = offset / cluster_bytes;
        let clusters = size.div_ceil(cluster_bytes);

        // Крупный файл — по карте его цепочки: место в файле переводится в
        // кластер без обхода FAT, а подряд идущие кластеры читаются одним
        // куском (05.11, см. [`ChainMap`]).
        if clusters > MAP_MIN_CLUSTERS {
            if let Some(map) = self.chain_map(start_cluster, clusters)? {
                return self.read_mapped(&map, offset, &mut dst[..want]);
            }
        }

        let mut chain = self.chain(start_cluster)?;
        for _ in 0..target {
            if chain.step()?.is_none() {
                // Цепочка короче, чем обещает размер в записи каталога.
                return Err(VfsError::Corrupt);
            }
        }

        let mut within = (offset % cluster_bytes) as usize;
        let mut done = 0usize;
        while done < want {
            let Some(cluster) = chain.step()? else {
                return Err(VfsError::Corrupt);
            };
            let take = core::cmp::min(self.geometry.cluster_bytes as usize - within, want - done);
            self.read_in_cluster(cluster, within, &mut dst[done..done + take])?;
            done += take;
            within = 0;
        }
        Ok(done)
    }

    /// Прочитать `dst.len()` байт файла с `offset` по карте его цепочки.
    /// Вызывающий уже обрезал `dst` по размеру файла.
    fn read_mapped(&self, map: &ChainMap, offset: u64, dst: &mut [u8]) -> VfsResult<usize> {
        let cluster_bytes = u64::from(self.geometry.cluster_bytes);
        let mut index = offset / cluster_bytes;
        let mut within = (offset % cluster_bytes) as usize;
        let mut done = 0usize;
        while done < dst.len() {
            // Цепочка короче, чем обещает размер в записи каталога.
            let (cluster, run) = map.locate(index).ok_or(VfsError::Corrupt)?;
            let span = (run as usize).saturating_mul(self.geometry.cluster_bytes as usize) - within;
            let take = core::cmp::min(span, dst.len() - done);
            self.read_in_run(cluster, run, within, &mut dst[done..done + take])?;
            done += take;
            // Кусок дочитан до конца либо кончился запрос — во втором случае
            // цикл и так выходит.
            index += u64::from(run);
            within = 0;
        }
        Ok(done)
    }

    /// Прочитать кусок внутри `run` подряд идущих кластеров, начиная с
    /// `cluster`: их секторы тоже идут подряд.
    fn read_in_run(&self, cluster: u32, run: u32, offset: usize, dst: &mut [u8]) -> VfsResult<()> {
        let last = cluster.checked_add(run.saturating_sub(1)).ok_or(VfsError::Corrupt)?;
        if run == 0 || last > self.geometry.max_cluster {
            return Err(VfsError::Corrupt);
        }
        let cluster_bytes = self.geometry.cluster_bytes as usize;
        if offset + dst.len() > run as usize * cluster_bytes {
            return Err(VfsError::OutOfBounds);
        }
        // Секторы куска идут подряд, и целые читаются одним запросом к
        // носителю (22.12, как `write_in_run`); через кеш - только неполные
        // края. Прежде кусок читался кластер за кластером: на флешке с
        // кластером 512 байт - 16384 команды USB на 8 МиБ, а EHCI QEMU на
        // хосте Windows отвечает на каждую по своему таймеру кадров (до
        // ~45 мс): `sum` 8 МиБ в `ehci-stick` шёл дольше 240 с.
        let sector_bytes = self.geometry.bytes_per_sector as usize;
        let mut sector = self.cluster_sector(cluster)? + (offset / sector_bytes) as u64;
        let mut within = offset % sector_bytes;
        let mut done = 0usize;
        while done < dst.len() {
            let remaining = dst.len() - done;
            if within == 0 && remaining >= sector_bytes {
                let bytes = remaining / sector_bytes * sector_bytes;
                self.read_sectors(sector, &mut dst[done..done + bytes])?;
                sector += (bytes / sector_bytes) as u64;
                done += bytes;
            } else {
                let chunk = core::cmp::min(sector_bytes - within, remaining);
                self.with_sector(sector, |data| {
                    dst[done..done + chunk].copy_from_slice(&data[within..within + chunk]);
                })?;
                sector += 1;
                done += chunk;
                within = 0;
            }
        }
        Ok(())
    }

    /// Карта цепочки файла с первым кластером `start` и длиной `clusters`
    /// кластеров: из запаса, а нет — построенная одним обходом и положенная
    /// туда. `None` — цепочка так раздроблена, что карта вышла бы больше
    /// [`MAP_MAX_RUNS`]: такой файл читается обходом, как раньше.
    fn chain_map(&self, start: u32, clusters: u64) -> VfsResult<Option<Arc<ChainMap>>> {
        {
            let mut maps = self.maps.lock();
            if let Some(at) = maps.iter().position(|map| map.start == start) {
                // Свежая — в конец: вытесняется та, что дольше не нужна.
                let map = maps.remove(at);
                maps.push(map.clone());
                return Ok(Some(map));
            }
        }

        // Обход — без замка: это тысячи обращений к FAT, а замок запрещает
        // прерывания. Два потока, построившие карту одного файла разом,
        // получат одинаковые карты, и в запас ляжет одна.
        let mut runs: Vec<(u64, u32, u32)> = Vec::new();
        let mut chain = self.chain(start)?;
        let mut index = 0u64;
        while index < clusters {
            let Some(cluster) = chain.step()? else {
                // Цепочка короче размера: карта — сколько есть, отказ —
                // при чтении за её концом.
                break;
            };
            match runs.last_mut() {
                Some((_, first, len)) if first.checked_add(*len) == Some(cluster) => *len += 1,
                _ => {
                    if runs.len() == MAP_MAX_RUNS {
                        return Ok(None);
                    }
                    runs.try_reserve(1).map_err(|_| VfsError::OutOfMemory)?;
                    runs.push((index, cluster, 1));
                }
            }
            index += 1;
        }
        // Только про крупные файлы (программы): по строке видно, что чтение
        // пошло по карте и сколько в ней кусков.
        if index >= 1024 {
            crate::kprintln!("  fat         : chain map of {index} clusters in {} run(s)", runs.len());
        }
        let map = Arc::new(ChainMap { start, runs });

        // Вытесненная карта освобождается после замка, а место под новую
        // заведено при монтировании: под замком куча не трогается.
        let evicted = {
            let mut maps = self.maps.lock();
            if maps.iter().any(|known| known.start == start) {
                None
            } else {
                let evicted = if maps.len() == MAPS { Some(maps.remove(0)) } else { None };
                maps.push(map.clone());
                evicted
            }
        };
        drop(evicted);
        Ok(Some(map))
    }

    /// Обойти записи каталога, начиная с кластера `start`.
    fn visit_dir<F>(&self, start: u32, mut visit: F) -> VfsResult<()>
    where
        F: FnMut(&RawEntry) -> VfsResult<Flow>,
    {
        let mut buf = alloc_buf(self.geometry.cluster_bytes as usize)?;
        let mut lfn = Lfn::new();
        let mut scanned: u32 = 0;
        let mut chain = self.chain(start)?;

        let sector_bytes = self.geometry.bytes_per_sector as usize;
        while let Some(cluster) = chain.step()? {
            self.read_cluster(cluster, &mut buf)?;
            let base = self.cluster_sector(cluster)?;
            for (slot, raw) in buf.chunks_exact(DIR_ENTRY_SIZE).enumerate() {
                let at = slot * DIR_ENTRY_SIZE;
                let pos = (base + (at / sector_bytes) as u64, at % sector_bytes);
                scanned += 1;
                if scanned > MAX_DIR_ENTRIES {
                    return Err(VfsError::Corrupt);
                }
                match raw[0] {
                    ENTRY_END => return Ok(()),
                    ENTRY_FREE => {
                        // Удалённая запись рвёт набор LFN: то, что успело
                        // накопиться, к следующей короткой записи отношения
                        // не имеет.
                        lfn.reset();
                        continue;
                    }
                    _ => {}
                }

                let attr = raw[11];
                if attr & ATTR_LONG_NAME_MASK == ATTR_LONG_NAME {
                    lfn.push(raw);
                    continue;
                }

                let mut short = [0u8; 11];
                short.copy_from_slice(&raw[0..11]);
                let name = match lfn.finish(&short) {
                    Some(long) => long,
                    None => short_name(&short, raw[12]),
                };
                if name.is_empty() {
                    // Имя из одних пробелов не создаёт ни один форматтер;
                    // отдавать наружу безымянный узел — только путать
                    // вызывающего, который потом не сможет его найти.
                    continue;
                }

                let cluster = (u32::from(u16_at(raw, 20)) << 16) | u32::from(u16_at(raw, 26));
                let entry = RawEntry {
                    name,
                    short,
                    attr,
                    first_cluster: cluster & FAT_ENTRY_MASK,
                    size: u32_at(raw, 28),
                    mtime: dos_time(u16_at(raw, 24), u16_at(raw, 22)),
                    atime: dos_time(u16_at(raw, 18), 0),
                    ctime: dos_time(u16_at(raw, 16), u16_at(raw, 14)),
                    pos,
                };
                if visit(&entry)? == Flow::Stop {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// Что делать после очередной записи каталога.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Continue,
    Stop,
}

/// Обход цепочки кластеров.
///
/// # Защита от зацикливания
///
/// Испорченная таблица легко описывает цикл (`A -> B -> A`) или петлю на себя,
/// и наивный обход в таком случае крутится вечно — то есть вешает ядро без
/// единого сообщения. Поэтому у обхода есть бюджет шагов: исправная цепочка не
/// может быть длиннее, чем всего кластеров на томе, а всё сверх этого — заведомо
/// цикл. Счётчик дешевле «зайца и черепахи»: тот потребовал бы вдвое больше
/// обращений к FAT ради того же результата.
struct Chain<'a> {
    volume: &'a Volume,
    next: Option<u32>,
    budget: u32,
}

impl Chain<'_> {
    /// Вернуть текущий кластер и перейти к следующему.
    fn step(&mut self) -> VfsResult<Option<u32>> {
        let Some(current) = self.next else {
            return Ok(None);
        };
        if self.budget == 0 {
            return Err(VfsError::Corrupt);
        }
        self.budget -= 1;
        self.next = self.volume.next_cluster(current)?;
        Ok(Some(current))
    }
}

/// Разобранная запись каталога.
struct RawEntry {
    /// Длинное имя, если оно было и прошло проверку; иначе — короткое, 8.3.
    name: String,
    /// Короткое имя как оно лежит на диске, без точки и с добивкой пробелами.
    short: [u8; 11],
    attr: u8,
    first_cluster: u32,
    size: u32,
    /// Write, access (date only) and creation times, Unix seconds UTC; zero —
    /// not set (24.11).
    mtime: u32,
    atime: u32,
    ctime: u32,
    /// Where the short entry lies: sector of the volume and byte offset.
    pos: (u64, usize),
}

/// A FAT date and time into Unix seconds, UTC (24.11). FAT keeps **local**
/// time (that of the machine that wrote it), so the current offset is taken
/// off — Windows and Linux `vfat` read it the same way. A zero date is «not
/// set» (the access date of many writers, the creation date of DOS). So is
/// the very first moment of the FAT epoch, 1980-01-01 00:00:00: it is the
/// fixed stamp of our own reproducible initrd (`xtask/src/initrd.rs`) and the
/// placeholder of other writers without a clock, not a real time (17.12).
fn dos_time(date: u16, time: u16) -> u32 {
    if date == 0 || (date == 0x0021 && time == 0) {
        return 0;
    }
    let year = 1980 + i32::from(date >> 9);
    let month = ((date >> 5) & 0xF).clamp(1, 12) as u8;
    let day = (date & 0x1F).max(1) as u8;
    let hour = ((time >> 11) & 0x1F).min(23) as u8;
    let minute = ((time >> 5) & 0x3F).min(59) as u8;
    let second = ((time & 0x1F) * 2).min(59) as u8;
    let local = calendar::DateTime::new(year, month, day, hour, minute, second).to_unix();
    let utc = local - i64::from(crate::time::offset_minutes()) * 60;
    u32::try_from(utc).unwrap_or(0)
}

impl RawEntry {
    fn is_dir(&self) -> bool {
        self.attr & ATTR_DIRECTORY != 0
    }

    fn is_volume_label(&self) -> bool {
        self.attr & ATTR_VOLUME_ID != 0
    }

    fn kind(&self) -> NodeKind {
        if self.is_dir() { NodeKind::Directory } else { NodeKind::File }
    }

    /// Размер: у каталогов поле размера обязано быть нулевым, и полагаться на
    /// него нельзя — длину каталога задаёт цепочка.
    fn size(&self) -> u64 {
        if self.is_dir() { 0 } else { u64::from(self.size) }
    }

    fn is_dot(&self) -> bool {
        &self.short == b".          " || &self.short == b"..         "
    }
}

// -----------------------------------------------------------------------------
// Имена
// -----------------------------------------------------------------------------

/// Контрольная сумма короткого имени — та самая, что дублируется в каждой
/// LFN-записи набора.
///
/// Смысл в том, что LFN-записи физически отделимы от своей короткой: старый
/// драйвер, ничего не знающий о длинных именах, мог удалить или переименовать
/// файл, оставив сиротские LFN лежать рядом. Сумма связывает набор с конкретным
/// коротким именем: не сойдётся — значит, эти записи не от него, и склеивать их
/// в имя нельзя.
fn short_checksum(short: &[u8; 11]) -> u8 {
    let mut sum: u8 = 0;
    for &byte in short {
        sum = sum.rotate_right(1).wrapping_add(byte);
    }
    sum
}

/// Собрать `NAME.EXT` из записи 8.3.
fn short_name(short: &[u8; 11], nt_flags: u8) -> String {
    let mut base_len = 8;
    while base_len > 0 && short[base_len - 1] == b' ' {
        base_len -= 1;
    }
    let mut ext_len = 3;
    while ext_len > 0 && short[8 + ext_len - 1] == b' ' {
        ext_len -= 1;
    }

    // Windows не заводит LFN для имён, которые целиком помещаются в 8.3 и
    // отличаются только регистром: вместо этого он взводит биты в
    // зарезервированном байте — 0x08 «имя строчными», 0x10 «расширение
    // строчными». Без их учёта `makefile` показался бы как `MAKEFILE`.
    let lower_base = nt_flags & 0x08 != 0;
    let lower_ext = nt_flags & 0x10 != 0;

    let mut name = String::new();
    for (index, &byte) in short[..base_len].iter().enumerate() {
        let byte = if index == 0 && byte == ENTRY_KANJI_E5 { 0xE5 } else { byte };
        name.push(oem_char(byte, lower_base));
    }
    if ext_len > 0 {
        name.push('.');
        for &byte in &short[8..8 + ext_len] {
            name.push(oem_char(byte, lower_ext));
        }
    }
    name
}

/// Байт короткого имени как символ.
///
/// Короткие имена записаны в OEM-кодировке (обычно CP437), которая совпадает с
/// ASCII только в младшей половине. Таблицы перекодировки в ядре нет и заводить
/// её ради имён, у которых почти всегда есть LFN, незачем: старший диапазон
/// отдаётся как U+FFFD, чтобы имя оставалось валидным UTF-8 и было видно, что
/// символ не распознан.
fn oem_char(byte: u8, lowercase: bool) -> char {
    if byte < 0x80 {
        let ch = char::from(byte);
        if lowercase { ch.to_ascii_lowercase() } else { ch }
    } else {
        core::char::REPLACEMENT_CHARACTER
    }
}

/// Накопитель длинного имени.
///
/// LFN-записи лежат **перед** своей короткой и в обратном порядке: первой идёт
/// последняя часть имени (с взведённым битом [`LFN_LAST`]), последней — первая.
/// Накопитель складывает части по их порядковым номерам и отдаёт имя только
/// тогда, когда набор пришёл целиком, без разрывов и с сошедшейся контрольной
/// суммой.
struct Lfn {
    parts: [[u16; LFN_CHARS_PER_ENTRY]; LFN_MAX_ENTRIES],
    checksum: u8,
    /// Порядковый номер последней записи — он же число частей в имени.
    top: u8,
    /// Какой номер обязан прийти следующим. Ноль означает «набор полон».
    expect: u8,
    active: bool,
}

impl Lfn {
    fn new() -> Self {
        Self {
            parts: [[0; LFN_CHARS_PER_ENTRY]; LFN_MAX_ENTRIES],
            checksum: 0,
            top: 0,
            expect: 0,
            active: false,
        }
    }

    fn reset(&mut self) {
        self.active = false;
    }

    fn push(&mut self, raw: &[u8]) {
        let order = raw[0];
        // Из байта порядка вычитается только бит «последняя запись». Остальные
        // старшие биты не определены форматом, и трактовать их как часть номера
        // — способ отвергнуть запись, в которой они взведены, вместо того чтобы
        // молча принять её за соседний номер.
        let index = order & !LFN_LAST;
        if index == 0 || usize::from(index) > LFN_MAX_ENTRIES {
            self.active = false;
            return;
        }

        if order & LFN_LAST != 0 {
            // Начало набора: всё, что накопилось раньше, было мусором.
            self.active = true;
            self.checksum = raw[13];
            self.top = index;
            self.expect = index;
        }
        if !self.active {
            // Часть без начала набора — сирота, склеивать нечего.
            return;
        }
        // Номера обязаны идти строго по убыванию без пропусков, тип записи —
        // быть нулевым, а контрольная сумма — одинаковой во всём наборе.
        if index != self.expect || raw[13] != self.checksum || raw[12] != 0 {
            self.active = false;
            return;
        }

        let slot = &mut self.parts[usize::from(index) - 1];
        for (position, &offset) in LFN_OFFSETS.iter().enumerate() {
            slot[position] = u16_at(raw, offset);
        }
        self.expect = index - 1;
    }

    /// Забрать накопленное имя, если оно принадлежит этой короткой записи.
    ///
    /// Вызывается на каждой короткой записи, в том числе когда LFN не было:
    /// накопитель обязан сбрасываться независимо от результата.
    fn finish(&mut self, short: &[u8; 11]) -> Option<String> {
        let complete = self.active && self.expect == 0;
        self.active = false;
        if !complete || self.checksum != short_checksum(short) {
            return None;
        }

        let mut units: Vec<u16> = Vec::new();
        'outer: for part in &self.parts[..usize::from(self.top)] {
            for &unit in part {
                // 0x0000 — конец имени, 0xFFFF — добивка хвоста последней
                // записи. Имя длиной ровно кратной тринадцати не имеет ни того,
                // ни другого и просто заканчивается вместе с набором.
                if unit == 0x0000 || unit == 0xFFFF {
                    break 'outer;
                }
                units.push(unit);
            }
        }
        if units.is_empty() {
            return None;
        }

        let mut name = String::new();
        for decoded in core::char::decode_utf16(units) {
            // Непарный суррогат в UCS-2 с диска — не повод отказывать в имени,
            // но и осмысленного символа из него не выйдет.
            name.push(decoded.unwrap_or(core::char::REPLACEMENT_CHARACTER));
        }
        Some(name)
    }
}

/// Сравнение имён без учёта регистра.
///
/// FAT нечувствителен к регистру, но его собственная таблица приведения зависит
/// от кодовой страницы тома. Здесь складывается только ASCII — остальное
/// сравнивается посимвольно как есть; для латинских имён, которыми пользуется
/// загрузочный раздел, этого достаточно.
fn names_eq(left: &str, right: &str) -> bool {
    let mut left = left.chars();
    let mut right = right.chars();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(&b) => {}
            _ => return false,
        }
    }
}

// -----------------------------------------------------------------------------
// Публичный интерфейс
// -----------------------------------------------------------------------------

/// The mode of every name of the volume. FAT keeps no owner; a volume mounted
/// for writing (a USB stick, an SD card, a data volume of «Управление
/// дисками») is everybody's, as exFAT volumes are (`exfatfs::MODE`) and as
/// Linux desktops mount removable vfat for the person at the machine (22.12:
/// with `0755` of root the person on the Live system or the installed one
/// could not save a file to a stick or a card). Read-only volumes (the ESP
/// of the system) keep `0755`.
fn mode_of(volume: &Volume) -> u16 {
    if volume.writable { 0o777 } else { crate::vfs::Metadata::defaults(crate::vfs::NodeKind::File, 0).mode }
}

/// Смонтированный том FAT32, только для чтения.
pub struct Fat32 {
    volume: Arc<Volume>,
}

impl Fat32 {
    /// Смонтировать том поверх блочного устройства.
    ///
    /// Читает и проверяет загрузочный сектор; ничего больше при монтировании не
    /// трогается, так что стоимость — одно чтение.
    pub fn mount(device: Box<dyn BlockDevice>) -> VfsResult<Self> {
        Self::mount_with(device, false)
    }

    /// Mount for reading and writing (21.12): USB sticks. Writes go to the
    /// device at once; FSInfo is marked «free count unknown» on the first
    /// one, as Linux `vfat` does not keep it either.
    pub fn mount_writable(device: Box<dyn BlockDevice>) -> VfsResult<Self> {
        Self::mount_with(device, true)
    }

    /// Whether the volume takes writes.
    #[must_use]
    pub fn writable(&self) -> bool {
        self.volume.writable
    }

    fn mount_with(device: Box<dyn BlockDevice>, writable: bool) -> VfsResult<Self> {
        if device.block_count() == 0 {
            return Err(VfsError::OutOfBounds);
        }
        let mut boot = [0u8; BLOCK_SIZE];
        device.read_blocks(0, &mut boot)?;

        let geometry = Geometry::parse(&boot, device.block_count())?;
        let cache = SectorCache::new(geometry.bytes_per_sector as usize)?;

        let mut maps = Vec::new();
        maps.try_reserve_exact(MAPS).map_err(|_| VfsError::OutOfMemory)?;
        Ok(Self {
            volume: Arc::new(Volume {
                device,
                geometry,
                cache: SpinLock::new(cache),
                maps: SpinLock::new(maps),
                writable,
                writer: crate::sync::Mutex::new(WriteState { next_free: 2, fsinfo_done: false, cursor: None, tail: None }),
                generation: core::sync::atomic::AtomicU64::new(0),
            }),
        })
    }

    /// Разобранная геометрия тома — для диагностики при загрузке.
    #[must_use]
    pub fn geometry(&self) -> Geometry {
        self.volume.geometry
    }

    /// Метка тома из записи корневого каталога, если она там есть.
    ///
    /// Именно из каталога, а не из поля `BS_VolLab` в BPB: последнее пишется при
    /// форматировании и после переименования тома остаётся старым.
    #[must_use]
    pub fn label(&self) -> Option<String> {
        let mut label: Option<String> = None;
        let scan = self.volume.visit_dir(self.volume.geometry.root_cluster, |entry| {
            if entry.is_volume_label() && !entry.is_dir() {
                let mut text = String::new();
                for &byte in &entry.short {
                    text.push(oem_char(byte, false));
                }
                label = Some(String::from(text.trim_end()));
                return Ok(Flow::Stop);
            }
            Ok(Flow::Continue)
        });
        // Метка — украшение; неудачное чтение не повод шуметь наружу.
        scan.ok().and(label)
    }
}

impl FileSystem for Fat32 {
    fn name(&self) -> &'static str {
        "FAT32"
    }

    fn root(&self) -> VfsResult<Box<dyn Node>> {
        Ok(Box::new(FatNode {
            volume: Arc::clone(&self.volume),
            kind: NodeKind::Directory,
            first_cluster: self.volume.geometry.root_cluster,
            size: 0,
            times: crate::vfs::Times::default(),
            entry: None,
        }))
    }

    fn rename(&self, old: &str, new: &str) -> VfsResult<()> {
        self.rename_path(old, new)
    }

    fn sync(&self) -> VfsResult<()> {
        Ok(())
    }
}

/// Файл или каталог на томе FAT32.
pub struct FatNode {
    volume: Arc<Volume>,
    kind: NodeKind,
    first_cluster: u32,
    size: u64,
    times: crate::vfs::Times,
    /// The short entry of the node (sector, offset); `None` - the root.
    entry: Option<(u64, usize)>,
}

impl FatNode {
    fn from_entry(volume: &Arc<Volume>, entry: &RawEntry) -> Self {
        let kind = entry.kind();
        // У записи `..`, ведущей в корень, номер кластера записан нулём — так
        // повелось с FAT12/16, где корень лежал вне области данных и номера не
        // имел вовсе.
        let first_cluster = if kind == NodeKind::Directory && entry.first_cluster == 0 {
            volume.geometry.root_cluster
        } else {
            entry.first_cluster
        };
        let times = crate::vfs::Times { mtime: entry.mtime, atime: entry.atime, ctime: entry.ctime };
        Self { volume: Arc::clone(volume), kind, first_cluster, size: entry.size(), times, entry: Some(entry.pos) }
    }
}

impl Node for FatNode {
    fn metadata(&self) -> Metadata {
        let (_, size, mtime) = self.state();
        Metadata { mtime, mode: mode_of(&self.volume), ..Metadata::defaults(self.kind, size) }
    }

    fn times(&self) -> crate::vfs::Times {
        // Missing access/creation dates fall back to the write time.
        let mtime = self.times.mtime;
        let or = |value: u32| if value == 0 { mtime } else { value };
        crate::vfs::Times { mtime, atime: or(self.times.atime), ctime: or(self.times.ctime) }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        if self.kind != NodeKind::File {
            return Err(VfsError::WrongKind);
        }
        let (first, size, _) = self.state();
        self.volume.read_file(first, size, offset, buf)
    }

    fn write_at(&self, offset: u64, data: &[u8]) -> VfsResult<usize> {
        self.write_file(offset, data)
    }

    fn truncate(&self, size: u64) -> VfsResult<()> {
        self.truncate_file(size)
    }

    fn create(&self, name: &str, _mode: u16, _uid: u32, _gid: u32) -> VfsResult<Box<dyn Node>> {
        Ok(Box::new(self.make(name, false)?))
    }

    fn mkdir(&self, name: &str, _mode: u16, _uid: u32, _gid: u32) -> VfsResult<Box<dyn Node>> {
        Ok(Box::new(self.make(name, true)?))
    }

    fn unlink(&self, name: &str) -> VfsResult<()> {
        self.remove(name, false)
    }

    fn rmdir(&self, name: &str) -> VfsResult<()> {
        self.remove(name, true)
    }

    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        if self.kind != NodeKind::Directory {
            return Err(VfsError::WrongKind);
        }
        let mut entries = Vec::new();
        self.volume.visit_dir(self.first_cluster, |entry| {
            // Метка тома — не файл, а `.` и `..` вызывающий и так знает; они
            // остаются доступными через `lookup`, но в перечислении только
            // мешали бы.
            if entry.is_volume_label() || entry.is_dot() {
                return Ok(Flow::Continue);
            }
            entries
                .try_reserve(1)
                .map_err(|_| VfsError::OutOfMemory)?;
            // Права подставляются значениями по умолчанию: FAT32 их не
            // хранит. См. `Metadata::defaults` — там же объяснено, почему поля
            // всё равно есть.
            let defaults = crate::vfs::Metadata::defaults(entry.kind(), entry.size());
            entries.push(DirEntry {
                name: entry.name.clone(),
                kind: entry.kind(),
                size: entry.size(),
                mode: mode_of(&self.volume),
                uid: defaults.uid,
                gid: defaults.gid,
                // The write time of the entry (24.11; before that the reader
                // did not parse the date fields and showed a dash).
                mtime: entry.mtime,
            });
            Ok(Flow::Continue)
        })?;
        Ok(entries)
    }

    fn lookup(&self, name: &str) -> VfsResult<Box<dyn Node>> {
        if self.kind != NodeKind::Directory {
            return Err(VfsError::WrongKind);
        }
        if name.is_empty() || name.contains('/') {
            return Err(VfsError::BadPath);
        }

        let mut found = None;
        self.volume.visit_dir(self.first_cluster, |entry| {
            if entry.is_volume_label() {
                return Ok(Flow::Continue);
            }
            // Сравнение идёт и с длинным именем, и с коротким: файл `readme.txt`
            // должен находиться и по нему, и по `README~1.TXT`, под которым его
            // видит драйвер без поддержки LFN.
            let matches = names_eq(&entry.name, name)
                || names_eq(&short_name(&entry.short, 0), name);
            if matches {
                found = Some(FatNode::from_entry(&self.volume, entry));
                return Ok(Flow::Stop);
            }
            Ok(Flow::Continue)
        })?;

        match found {
            Some(node) => Ok(Box::new(node)),
            None => Err(VfsError::NotFound),
        }
    }
}

// -----------------------------------------------------------------------------
// Запись (21.12): флешки FAT32
// -----------------------------------------------------------------------------
//
// Чтение было единственным режимом, пока FAT32 означал только ESP. На ноутбуке
// без сети флешка — единственный способ вынести файл, а флешки почти все
// FAT32: том монтируется на запись ([`Fat32::mount_writable`]), и каждое
// изменение сразу уходит на носитель — копии FAT, записи каталога, данные.
// Журнала у FAT нет; порядок записей выбран так, чтобы обрыв оставлял в худшем
// случае потерянные кластеры (их находит `chkdsk`), а не чужие данные в файле:
// сначала кластер помечается занятым, потом в него пишут, потом его вписывают в
// цепочку и в запись каталога; при удалении — наоборот.

/// Наибольший размер файла FAT32: поле размера 32-битное.
const MAX_FILE_SIZE: u64 = 0xFFFF_FFFF;
/// Конец цепочки, который пишется (любое значение `>= CLUSTER_EOC` — конец).
const CLUSTER_EOC_WRITE: u32 = 0x0FFF_FFFF;
/// Атрибут «архивный»: файл изменён.
const ATTR_ARCHIVE: u8 = 0x20;
/// Подписи FSInfo.
const FSINFO_LEAD: u32 = 0x4161_5252;
const FSINFO_STRUCT: u32 = 0x6141_7272;

/// Одна ячейка каталога: где лежит и что в ней.
struct Slot {
    pos: (u64, usize),
    raw: [u8; DIR_ENTRY_SIZE],
}

/// Запись каталога с её ячейками: длинное имя занимает ячейки до короткой.
struct Listed {
    name: String,
    short: [u8; 11],
    first_slot: usize,
    short_slot: usize,
    attr: u8,
    cluster: u32,
}

/// Текущие дата и время FAT (местные: FAT хранит время машины, писавшей его).
fn dos_now() -> (u16, u16) {
    let unix = crate::time::now_unix().unwrap_or(0) as i64 + i64::from(crate::time::offset_minutes()) * 60;
    // До 1980 года FAT времени не знает: часы без настройки дают 1980-01-01.
    if unix < 315_532_800 {
        return (0x0021, 0);
    }
    let at = calendar::DateTime::from_unix(unix);
    let year = (at.year - 1980).clamp(0, 127) as u16;
    let date = (year << 9) | (u16::from(at.month) << 5) | u16::from(at.day);
    let time = (u16::from(at.hour) << 11) | (u16::from(at.minute) << 5) | u16::from(at.second / 2);
    (date, time)
}

/// Символы, допустимые в коротком имени, кроме букв и цифр.
const SHORT_SPECIALS: &[u8] = b"!#$%&'()-@^_`{}~";

fn short_char_ok(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || SHORT_SPECIALS.contains(&byte)
}

/// Имя, которое FAT не примет: управляющие символы, `"*/:<>?\|`, точка или
/// пробел в конце (Windows их молча срезает, и файл звался бы иначе).
fn bad_long_name(name: &str) -> bool {
    name.is_empty()
        || name == "."
        || name == ".."
        || name.encode_utf16().count() > 255
        || name.ends_with('.')
        || name.ends_with(' ')
        || name.chars().any(|ch| (ch as u32) < 0x20 || "\"*/:<>?\\|".contains(ch))
}

/// Имя целиком помещается в 8.3 (с учётом флагов регистра): короткая запись
/// без длинного имени. Возвращает короткое имя и флаги регистра.
fn exact_short(name: &str) -> Option<([u8; 11], u8)> {
    let bytes = name.as_bytes();
    let (base, ext) = match name.rfind('.') {
        Some(0) => return None,
        Some(dot) => (&bytes[..dot], &bytes[dot + 1..]),
        None => (bytes, &b""[..]),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 || (name.contains('.') && ext.is_empty()) {
        return None;
    }
    if !base.iter().chain(ext.iter()).all(|b| short_char_ok(*b)) {
        return None;
    }
    // Регистр одной части — весь верхний или весь нижний, иначе нужен LFN.
    let case = |part: &[u8]| -> Option<bool> {
        let upper = part.iter().any(u8::is_ascii_uppercase);
        let lower = part.iter().any(u8::is_ascii_lowercase);
        if upper && lower { None } else { Some(lower) }
    };
    let (lower_base, lower_ext) = (case(base)?, case(ext)?);
    let mut short = [b' '; 11];
    for (i, b) in base.iter().enumerate() {
        short[i] = b.to_ascii_uppercase();
    }
    for (i, b) in ext.iter().enumerate() {
        short[8 + i] = b.to_ascii_uppercase();
    }
    if short[0] == ENTRY_FREE {
        short[0] = ENTRY_KANJI_E5;
    }
    Some((short, (if lower_base { 0x08 } else { 0 }) | (if lower_ext { 0x10 } else { 0 })))
}

/// Короткое имя с числовым хвостом `~N` для длинного, не занятое в каталоге.
fn generated_short(name: &str, taken: &[[u8; 11]]) -> VfsResult<[u8; 11]> {
    let clean = |part: &str| -> Vec<u8> {
        part.bytes()
            .filter(|b| *b != b' ' && *b != b'.')
            .map(|b| if short_char_ok(b) { b.to_ascii_uppercase() } else { b'_' })
            .collect()
    };
    let (base, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (clean(&name[..dot]), clean(&name[dot + 1..])),
        _ => (clean(name), Vec::new()),
    };
    let base = if base.is_empty() { Vec::from(&b"FILE"[..]) } else { base };
    for n in 1u32..1_000_000 {
        let tail = alloc::format!("~{n}");
        let keep = base.len().min(8 - tail.len());
        let mut short = [b' '; 11];
        short[..keep].copy_from_slice(&base[..keep]);
        short[keep..keep + tail.len()].copy_from_slice(tail.as_bytes());
        for (i, b) in ext.iter().take(3).enumerate() {
            short[8 + i] = *b;
        }
        if short[0] == ENTRY_FREE {
            short[0] = ENTRY_KANJI_E5;
        }
        if !taken.contains(&short) {
            return Ok(short);
        }
    }
    Err(VfsError::NoSpace)
}

/// Ячейки длинного имени для `name` при коротком `short`, в порядке на диске.
fn lfn_slots(name: &str, short: &[u8; 11]) -> Vec<[u8; DIR_ENTRY_SIZE]> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let count = units.len().div_ceil(LFN_CHARS_PER_ENTRY);
    let sum = short_checksum(short);
    let mut out = Vec::new();
    for order in (1..=count).rev() {
        let mut raw = [0u8; DIR_ENTRY_SIZE];
        raw[0] = order as u8 | if order == count { LFN_LAST } else { 0 };
        raw[11] = ATTR_LONG_NAME;
        raw[13] = sum;
        for (position, &offset) in LFN_OFFSETS.iter().enumerate() {
            let index = (order - 1) * LFN_CHARS_PER_ENTRY + position;
            let unit = match index.cmp(&units.len()) {
                core::cmp::Ordering::Less => units[index],
                core::cmp::Ordering::Equal => 0x0000,
                core::cmp::Ordering::Greater => 0xFFFF,
            };
            raw[offset..offset + 2].copy_from_slice(&unit.to_le_bytes());
        }
        out.push(raw);
    }
    out
}

/// Короткая запись: имя, атрибут, кластер, размер, время.
fn short_slot(short: &[u8; 11], nt: u8, attr: u8, cluster: u32, size: u32) -> [u8; DIR_ENTRY_SIZE] {
    let (date, time) = dos_now();
    let mut raw = [0u8; DIR_ENTRY_SIZE];
    raw[..11].copy_from_slice(short);
    raw[11] = attr;
    raw[12] = nt;
    raw[14..16].copy_from_slice(&time.to_le_bytes());
    raw[16..18].copy_from_slice(&date.to_le_bytes());
    raw[18..20].copy_from_slice(&date.to_le_bytes());
    raw[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
    raw[22..24].copy_from_slice(&time.to_le_bytes());
    raw[24..26].copy_from_slice(&date.to_le_bytes());
    raw[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
    raw[28..32].copy_from_slice(&size.to_le_bytes());
    raw
}

fn set_slot_cluster(raw: &mut [u8], cluster: u32) {
    raw[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
    raw[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
}

impl Volume {
    /// Записать подряд идущие секторы тома и обновить их копии в кеше.
    fn write_sectors(&self, sector: u64, buf: &[u8]) -> VfsResult<()> {
        if !self.writable {
            return Err(VfsError::ReadOnly);
        }
        if buf.is_empty() || buf.len() % BLOCK_SIZE != 0 {
            return Err(VfsError::OutOfBounds);
        }
        let blocks = (buf.len() / BLOCK_SIZE) as u64;
        let start = sector.checked_mul(u64::from(self.geometry.blocks_per_sector)).ok_or(VfsError::OutOfBounds)?;
        let end = start.checked_add(blocks).ok_or(VfsError::OutOfBounds)?;
        if end > self.device.block_count() {
            return Err(VfsError::OutOfBounds);
        }
        self.device.write_blocks(start, buf)?;
        let sector_bytes = self.geometry.bytes_per_sector as usize;
        let count = (buf.len() / sector_bytes) as u64;
        let mut cache = self.cache.lock();
        for slot in &mut cache.slots {
            if let Some(cached) = slot.sector {
                if cached >= sector && cached < sector + count {
                    let at = (cached - sector) as usize * sector_bytes;
                    slot.data.copy_from_slice(&buf[at..at + sector_bytes]);
                }
            }
        }
        self.generation.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
        Ok(())
    }

    /// Прочитать сектор, поправить и записать обратно.
    fn modify_sector(&self, sector: u64, f: impl FnOnce(&mut [u8])) -> VfsResult<()> {
        let mut buf = alloc_buf(self.geometry.bytes_per_sector as usize)?;
        self.with_sector(sector, |data| buf.copy_from_slice(data))?;
        f(&mut buf);
        self.write_sectors(sector, &buf)
    }

    /// Записать элемент FAT во все копии (или в активную, если зеркалирование
    /// выключено). Старшие четыре бита сохраняются.
    fn set_fat(&self, cluster: u32, value: u32) -> VfsResult<()> {
        self.apply_fat(&mut [(cluster, value)])
    }

    /// Записать пачку элементов FAT: по одной записи на сектор таблицы и
    /// копию (21.12: флешка, 8 МиБ кластерами по 512 байт - 16 тысяч
    /// элементов; по записи на элемент это было 32 тысячи команд USB).
    fn apply_fat(&self, entries: &mut [(u32, u32)]) -> VfsResult<()> {
        let geometry = &self.geometry;
        if entries.iter().any(|(cluster, _)| *cluster < 2 || *cluster > geometry.max_cluster) {
            return Err(VfsError::Corrupt);
        }
        entries.sort_unstable_by_key(|(cluster, _)| *cluster);
        let per_sector = geometry.bytes_per_sector / 4;
        let copies = if geometry.mirrored { geometry.num_fats } else { 1 };
        let mut at = 0;
        while at < entries.len() {
            let sector_in = entries[at].0 / per_sector;
            let mut end = at;
            while end < entries.len() && entries[end].0 / per_sector == sector_in {
                end += 1;
            }
            let group = &entries[at..end];
            for copy in 0..copies {
                let start = if geometry.mirrored {
                    u64::from(geometry.reserved_sectors) + u64::from(copy) * u64::from(geometry.fat_sectors)
                } else {
                    u64::from(geometry.fat_start)
                };
                self.modify_sector(start + u64::from(sector_in), |data| {
                    for (cluster, value) in group {
                        let within = ((cluster % per_sector) * 4) as usize;
                        let old = u32_at(data, within);
                        let new = (old & !FAT_ENTRY_MASK) | (value & FAT_ENTRY_MASK);
                        data[within..within + 4].copy_from_slice(&new.to_le_bytes());
                    }
                })?;
            }
            at = end;
        }
        Ok(())
    }

    /// Карты цепочек устарели: цепочки меняются.
    fn forget_maps(&self) {
        let mut old = Vec::new();
        if old.try_reserve_exact(MAPS).is_err() {
            return;
        }
        {
            let mut maps = self.maps.lock();
            old.extend(maps.drain(..));
        }
        drop(old);
    }

    /// Первая запись в том: FSInfo — «свободных кластеров неизвестно».
    fn touch_fsinfo(&self, state: &mut WriteState) -> VfsResult<()> {
        if state.fsinfo_done {
            return Ok(());
        }
        state.fsinfo_done = true;
        let at = self.geometry.fsinfo_sector;
        if at == 0 {
            return Ok(());
        }
        let mut hint = None;
        self.modify_sector(u64::from(at), |data| {
            if u32_at(data, 0) == FSINFO_LEAD && u32_at(data, 484) == FSINFO_STRUCT {
                hint = Some(u32_at(data, 492));
                data[488..496].fill(0xFF);
            }
        })?;
        if let Some(next) = hint.filter(|n| *n >= 2 && *n <= self.geometry.max_cluster) {
            state.next_free = next;
        }
        Ok(())
    }

    /// Занять свободный кластер, пометить концом цепочки, по желанию
    /// обнулить и прицепить за `prev`.
    fn alloc_cluster(&self, state: &mut WriteState, prev: Option<u32>, zero: bool) -> VfsResult<u32> {
        // Zeroed before it is linked in: a directory never shows garbage.
        let cluster = self.alloc_many(state, if zero { None } else { prev }, 1)?[0];
        if zero {
            let zeros = alloc_buf(self.geometry.cluster_bytes as usize)?;
            self.write_sectors(self.cluster_sector(cluster)?, &zeros)?;
            if let Some(prev) = prev {
                self.set_fat(prev, cluster)?;
            }
        }
        Ok(cluster)
    }

    /// Занять `count` свободных кластеров (поиск с подсказки по кругу),
    /// связать их цепочкой за `prev` и пометить конец. FAT пишется пачкой.
    fn alloc_many(&self, state: &mut WriteState, prev: Option<u32>, count: usize) -> VfsResult<Vec<u32>> {
        self.touch_fsinfo(state)?;
        let max = self.geometry.max_cluster;
        let per_sector = self.geometry.bytes_per_sector / 4;
        let start = if state.next_free < 2 || state.next_free > max { 2 } else { state.next_free };
        let mut found: Vec<u32> = Vec::new();
        found.try_reserve(count).map_err(|_| VfsError::OutOfMemory)?;
        let mut cluster = start;
        let mut left = u64::from(max - 1);
        while left > 0 && found.len() < count {
            // Сектор FAT целиком за одно обращение к кешу.
            let sector = u64::from(self.geometry.fat_start) + u64::from(cluster / per_sector);
            let first = cluster % per_sector;
            let span = (per_sector - first).min(max - cluster + 1);
            self.with_sector(sector, |data| {
                for k in 0..span {
                    if found.len() >= count {
                        break;
                    }
                    if u32_at(data, ((first + k) * 4) as usize) & FAT_ENTRY_MASK == 0 {
                        found.push(cluster + k);
                    }
                }
            })?;
            left = left.saturating_sub(u64::from(span));
            cluster = if cluster + span > max { 2 } else { cluster + span };
        }
        if found.len() < count {
            return Err(VfsError::NoSpace);
        }
        let mut entries: Vec<(u32, u32)> = Vec::new();
        entries.try_reserve(count + 1).map_err(|_| VfsError::OutOfMemory)?;
        for (k, cluster) in found.iter().enumerate() {
            entries.push((*cluster, found.get(k + 1).copied().unwrap_or(CLUSTER_EOC_WRITE)));
        }
        // The new clusters are marked before they are linked in: a cut
        // between the two leaves lost clusters, never a chain into free ones.
        self.apply_fat(&mut entries)?;
        if let Some(prev) = prev {
            self.set_fat(prev, found[0])?;
        }
        let last = found[count - 1];
        state.next_free = if last >= max { 2 } else { last + 1 };
        self.forget_maps();
        Ok(found)
    }

    /// Освободить цепочку с `start`.
    fn free_chain(&self, start: u32) -> VfsResult<()> {
        if start < 2 {
            return Ok(());
        }
        let mut clusters = Vec::new();
        let mut chain = self.chain(start)?;
        while let Some(cluster) = chain.step()? {
            clusters.try_reserve(1).map_err(|_| VfsError::OutOfMemory)?;
            clusters.push(cluster);
        }
        let mut entries: Vec<(u32, u32)> = clusters.into_iter().map(|cluster| (cluster, 0)).collect();
        self.apply_fat(&mut entries)?;
        self.forget_maps();
        Ok(())
    }

    /// Кластер номер `index` цепочки `first` (курсор писателя ускоряет
    /// последовательную запись) и последний кластер с длиной цепочки.
    fn walk(&self, state: &mut WriteState, first: u32, index: u64) -> VfsResult<Option<u32>> {
        let (mut at, mut cluster) = match state.cursor {
            Some((known, from, cluster)) if known == first && from <= index => (from, cluster),
            _ => {
                if first < 2 {
                    return Ok(None);
                }
                (0, first)
            }
        };
        // Budget against a looped chain, as `Chain` has.
        let mut budget = self.geometry.total_clusters;
        while at < index {
            if budget == 0 {
                return Err(VfsError::Corrupt);
            }
            budget -= 1;
            match self.next_cluster(cluster)? {
                Some(next) => cluster = next,
                None => return Ok(None),
            }
            at += 1;
        }
        state.cursor = Some((first, at, cluster));
        Ok(Some(cluster))
    }

    /// Цепочка длиной не меньше `need` кластеров; возвращает первый кластер
    /// (у пустого файла его не было).
    fn ensure_clusters(&self, state: &mut WriteState, first: u32, need: u64) -> VfsResult<u32> {
        if need == 0 {
            return Ok(first);
        }
        let (mut count, mut last) = (0u64, None);
        match state.tail {
            Some((known, length, end)) if known == first && first >= 2 => {
                count = length;
                last = Some(end);
            }
            _ if first >= 2 => {
                let mut chain = self.chain(first)?;
                while let Some(cluster) = chain.step()? {
                    count += 1;
                    last = Some(cluster);
                }
            }
            _ => {}
        }
        let mut first = first;
        while count < need {
            // In batches: the list of new clusters stays a few pages.
            let batch = (need - count).min(16_384) as usize;
            let clusters = self.alloc_many(state, last, batch)?;
            if first < 2 {
                first = clusters[0];
            }
            last = clusters.last().copied();
            count += batch as u64;
        }
        if let Some(end) = last {
            state.tail = Some((first, count, end));
        }
        Ok(first)
    }

    /// Оставить в цепочке `keep` кластеров. Возвращает первый (0 — пусто).
    fn truncate_chain(&self, first: u32, keep: u64) -> VfsResult<u32> {
        if first < 2 {
            return Ok(0);
        }
        if keep == 0 {
            self.free_chain(first)?;
            return Ok(0);
        }
        let mut chain = self.chain(first)?;
        let mut last = first;
        for _ in 0..keep {
            match chain.step()? {
                Some(cluster) => last = cluster,
                None => return Ok(first),
            }
        }
        let rest = self.next_cluster(last)?;
        self.set_fat(last, CLUSTER_EOC_WRITE)?;
        if let Some(rest) = rest {
            self.free_chain(rest)?;
        }
        self.forget_maps();
        Ok(first)
    }

    /// Записать кусок внутри `run` подряд идущих кластеров с `cluster`:
    /// целые секторы — одной записью, края — через чтение сектора.
    fn write_in_run(&self, cluster: u32, run: u32, offset: usize, src: &[u8]) -> VfsResult<()> {
        let sector_bytes = self.geometry.bytes_per_sector as usize;
        if offset + src.len() > run as usize * self.geometry.cluster_bytes as usize {
            return Err(VfsError::OutOfBounds);
        }
        let base = self.cluster_sector(cluster)?;
        let mut sector = base + (offset / sector_bytes) as u64;
        let mut within = offset % sector_bytes;
        let mut done = 0usize;
        while done < src.len() {
            let remaining = src.len() - done;
            if within == 0 && remaining >= sector_bytes {
                let bytes = remaining / sector_bytes * sector_bytes;
                self.write_sectors(sector, &src[done..done + bytes])?;
                sector += (bytes / sector_bytes) as u64;
                done += bytes;
            } else {
                let chunk = (sector_bytes - within).min(remaining);
                self.modify_sector(sector, |data| data[within..within + chunk].copy_from_slice(&src[done..done + chunk]))?;
                sector += 1;
                done += chunk;
                within = 0;
            }
        }
        Ok(())
    }

    /// Записать `src` в файл с первым кластером `first` по смещению `offset`;
    /// кластеры уже заведены. Источник `None` — нули. Подряд идущие кластеры
    /// пишутся одной записью (до [`RUN_BYTES`]).
    fn write_span(&self, state: &mut WriteState, first: u32, offset: u64, len: u64, src: Option<&[u8]>) -> VfsResult<()> {
        const RUN_BYTES: u64 = 1024 * 1024;
        let cluster_bytes = u64::from(self.geometry.cluster_bytes);
        let zeros = if src.is_none() { alloc_buf(RUN_BYTES.min(len) as usize)? } else { Vec::new() };
        let mut index = offset / cluster_bytes;
        let mut cluster = self.walk(state, first, index)?.ok_or(VfsError::Corrupt)?;
        let mut within = (offset % cluster_bytes) as usize;
        let mut done = 0u64;
        while done < len {
            // The run of contiguous clusters from `cluster` covering the rest.
            let want = (len - done + within as u64).min(RUN_BYTES.max(cluster_bytes));
            let mut run = 1u32;
            let mut last = cluster;
            while u64::from(run) * cluster_bytes < want {
                match self.next_cluster(last)? {
                    Some(next) if next == last + 1 => {
                        last = next;
                        run += 1;
                    }
                    _ => break,
                }
            }
            let take = (u64::from(run) * cluster_bytes - within as u64).min(len - done) as usize;
            let piece = match src {
                Some(src) => &src[done as usize..done as usize + take],
                None => &zeros[..take.min(zeros.len())],
            };
            if piece.len() < take {
                // Zeros longer than the buffer: in buffer-sized pieces.
                let mut at = 0;
                while at < take {
                    let n = (take - at).min(zeros.len());
                    self.write_in_run(cluster, run, within + at, &zeros[..n])?;
                    at += n;
                }
            } else {
                self.write_in_run(cluster, run, within, piece)?;
            }
            done += take as u64;
            index += u64::from(run) - 1;
            state.cursor = Some((first, index, last));
            within = 0;
            if done < len {
                cluster = self.next_cluster(last)?.ok_or(VfsError::Corrupt)?;
                index += 1;
            }
        }
        Ok(())
    }

    /// Все ячейки каталога по его цепочке, в порядке на диске, и последний
    /// кластер цепочки.
    fn slots(&self, start: u32) -> VfsResult<(Vec<Slot>, u32)> {
        let mut buf = alloc_buf(self.geometry.cluster_bytes as usize)?;
        let sector_bytes = self.geometry.bytes_per_sector as usize;
        let mut out = Vec::new();
        let mut last = start;
        let mut chain = self.chain(start)?;
        while let Some(cluster) = chain.step()? {
            last = cluster;
            self.read_cluster(cluster, &mut buf)?;
            let base = self.cluster_sector(cluster)?;
            for (index, raw) in buf.chunks_exact(DIR_ENTRY_SIZE).enumerate() {
                if out.len() as u32 >= MAX_DIR_ENTRIES {
                    return Err(VfsError::Corrupt);
                }
                let at = index * DIR_ENTRY_SIZE;
                let mut copy = [0u8; DIR_ENTRY_SIZE];
                copy.copy_from_slice(raw);
                out.try_reserve(1).map_err(|_| VfsError::OutOfMemory)?;
                out.push(Slot { pos: (base + (at / sector_bytes) as u64, at % sector_bytes), raw: copy });
            }
        }
        Ok((out, last))
    }

    /// Записи каталога с их ячейками.
    fn listed(slots: &[Slot]) -> Vec<Listed> {
        let mut out = Vec::new();
        let mut lfn = Lfn::new();
        let mut lfn_start = None;
        for (index, slot) in slots.iter().enumerate() {
            let raw = &slot.raw;
            match raw[0] {
                ENTRY_END => break,
                ENTRY_FREE => {
                    lfn.reset();
                    lfn_start = None;
                    continue;
                }
                _ => {}
            }
            if raw[11] & ATTR_LONG_NAME_MASK == ATTR_LONG_NAME {
                if raw[0] & LFN_LAST != 0 {
                    lfn_start = Some(index);
                }
                lfn.push(raw);
                continue;
            }
            let mut short = [0u8; 11];
            short.copy_from_slice(&raw[0..11]);
            let (name, first_slot) = match lfn.finish(&short) {
                Some(long) => (long, lfn_start.unwrap_or(index)),
                None => (short_name(&short, raw[12]), index),
            };
            lfn_start = None;
            let cluster = ((u32::from(u16_at(raw, 20)) << 16) | u32::from(u16_at(raw, 26))) & FAT_ENTRY_MASK;
            out.push(Listed { name, short, first_slot, short_slot: index, attr: raw[11], cluster });
        }
        out
    }

    /// Найти запись по имени (длинному или короткому).
    fn find(list: &[Listed], name: &str) -> Option<usize> {
        list.iter().position(|entry| {
            entry.attr & ATTR_VOLUME_ID == 0
                && (names_eq(&entry.name, name) || names_eq(&short_name(&entry.short, 0), name))
        })
    }

    fn write_slot(&self, pos: (u64, usize), raw: &[u8; DIR_ENTRY_SIZE]) -> VfsResult<()> {
        self.modify_sector(pos.0, |data| data[pos.1..pos.1 + DIR_ENTRY_SIZE].copy_from_slice(raw))
    }

    /// Положить ячейки `entries` в каталог `dir`: на место удалённых подряд или
    /// в конец, нарастив каталог кластером. Возвращает место последней
    /// (короткой) ячейки.
    fn place(&self, state: &mut WriteState, dir: u32, entries: &[[u8; DIR_ENTRY_SIZE]]) -> VfsResult<(u64, usize)> {
        let need = entries.len();
        for _ in 0..2 {
            let (slots, last) = self.slots(dir)?;
            let end = slots.iter().position(|s| s.raw[0] == ENTRY_END).unwrap_or(slots.len());
            let free = |s: &Slot| s.raw[0] == ENTRY_FREE || s.raw[0] == ENTRY_END;
            let mut at = None;
            let mut run = 0usize;
            for (index, slot) in slots.iter().enumerate() {
                if index > end + need {
                    break;
                }
                if index >= end || free(slot) {
                    run += 1;
                    if run == need && index + 1 - need <= end {
                        at = Some(index + 1 - need);
                        break;
                    }
                } else {
                    run = 0;
                }
            }
            if let Some(start) = at {
                for (k, raw) in entries.iter().enumerate() {
                    self.write_slot(slots[start + k].pos, raw)?;
                }
                // Past the old end: the slot after the run must end the
                // directory, whatever a foreign writer left there.
                if start + need > end {
                    if let Some(next) = slots.get(start + need) {
                        if next.raw[0] != ENTRY_END {
                            self.write_slot(next.pos, &[0u8; DIR_ENTRY_SIZE])?;
                        }
                    }
                }
                return Ok(slots[start + need - 1].pos);
            }
            if slots.len() + need > MAX_DIR_ENTRIES as usize {
                return Err(VfsError::NoSpace);
            }
            // Места нет: каталог растёт на кластер (нулевой — конец записей).
            let per_cluster = self.geometry.cluster_bytes as usize / DIR_ENTRY_SIZE;
            let mut last = last;
            for _ in 0..need.div_ceil(per_cluster) {
                last = self.alloc_cluster(state, Some(last), true)?;
            }
        }
        Err(VfsError::NoSpace)
    }

    /// Пометить ячейки удалёнными.
    fn erase(&self, slots: &[Slot], entry: &Listed) -> VfsResult<()> {
        for slot in &slots[entry.first_slot..=entry.short_slot] {
            let mut raw = slot.raw;
            raw[0] = ENTRY_FREE;
            self.write_slot(slot.pos, &raw)?;
        }
        Ok(())
    }

    /// Ячейки новой записи `name` для каталога со списком `list`: длинное
    /// имя, если нужно, и короткая с полями `tail` (байты 11..32 короткой).
    fn entries_for(name: &str, list: &[Listed], tail: &[u8; DIR_ENTRY_SIZE]) -> VfsResult<Vec<[u8; DIR_ENTRY_SIZE]>> {
        if bad_long_name(name) {
            return Err(VfsError::BadPath);
        }
        let taken: Vec<[u8; 11]> = list.iter().map(|e| e.short).collect();
        let mut out = Vec::new();
        let mut short_raw = *tail;
        match exact_short(name).filter(|(short, _)| !taken.contains(short)) {
            Some((short, nt)) => {
                short_raw[..11].copy_from_slice(&short);
                short_raw[12] = nt;
            }
            None => {
                let short = generated_short(name, &taken)?;
                out.extend(lfn_slots(name, &short));
                short_raw[..11].copy_from_slice(&short);
                short_raw[12] = 0;
            }
        }
        out.push(short_raw);
        Ok(out)
    }
}

impl FatNode {
    /// Первый кластер, размер и время записи — свежие, из записи каталога
    /// (у тома на запись другой узел того же файла мог его изменить).
    fn state(&self) -> (u32, u64, u32) {
        let fallback = (self.first_cluster, self.size, self.times.mtime);
        let (Some(pos), true) = (self.entry, self.volume.writable) else {
            return fallback;
        };
        if self.kind == NodeKind::Directory {
            return fallback;
        }
        self.volume
            .with_sector(pos.0, |data| {
                let raw = &data[pos.1..pos.1 + DIR_ENTRY_SIZE];
                if raw[0] == ENTRY_FREE || raw[0] == ENTRY_END {
                    return fallback;
                }
                let cluster = ((u32::from(u16_at(raw, 20)) << 16) | u32::from(u16_at(raw, 26))) & FAT_ENTRY_MASK;
                (cluster, u64::from(u32_at(raw, 28)), dos_time(u16_at(raw, 24), u16_at(raw, 22)))
            })
            .unwrap_or(fallback)
    }

    fn writable_file(&self) -> VfsResult<(u64, usize)> {
        if !self.volume.writable {
            return Err(VfsError::ReadOnly);
        }
        if self.kind != NodeKind::File {
            return Err(VfsError::WrongKind);
        }
        self.entry.ok_or(VfsError::WrongKind)
    }

    /// Вписать в запись каталога первый кластер, размер и время изменения.
    fn store(&self, pos: (u64, usize), first: u32, size: u64) -> VfsResult<()> {
        let (date, time) = dos_now();
        self.volume.modify_sector(pos.0, |data| {
            let raw = &mut data[pos.1..pos.1 + DIR_ENTRY_SIZE];
            set_slot_cluster(raw, first);
            raw[28..32].copy_from_slice(&(size as u32).to_le_bytes());
            raw[22..24].copy_from_slice(&time.to_le_bytes());
            raw[24..26].copy_from_slice(&date.to_le_bytes());
            raw[18..20].copy_from_slice(&date.to_le_bytes());
            raw[11] |= ATTR_ARCHIVE;
        })
    }

    fn write_file(&self, offset: u64, data: &[u8]) -> VfsResult<usize> {
        let pos = self.writable_file()?;
        if data.is_empty() {
            return Ok(0);
        }
        let volume = &self.volume;
        let mut state = volume.writer.lock();
        let (first, size, _) = self.state();
        let end = offset.checked_add(data.len() as u64).ok_or(VfsError::NoSpace)?;
        if end > MAX_FILE_SIZE {
            return Err(VfsError::NoSpace);
        }
        let cluster_bytes = u64::from(volume.geometry.cluster_bytes);
        let first = volume.ensure_clusters(&mut state, first, end.max(size).div_ceil(cluster_bytes))?;
        if offset > size {
            volume.write_span(&mut state, first, size, offset - size, None)?;
        }
        volume.write_span(&mut state, first, offset, data.len() as u64, Some(data))?;
        self.store(pos, first, end.max(size))?;
        Ok(data.len())
    }

    fn truncate_file(&self, new_size: u64) -> VfsResult<()> {
        let pos = self.writable_file()?;
        if new_size > MAX_FILE_SIZE {
            return Err(VfsError::NoSpace);
        }
        let volume = &self.volume;
        let mut state = volume.writer.lock();
        let (first, size, _) = self.state();
        let cluster_bytes = u64::from(volume.geometry.cluster_bytes);
        state.forget();
        let first = if new_size < size {
            volume.truncate_chain(first, new_size.div_ceil(cluster_bytes))?
        } else if new_size > size {
            let first = volume.ensure_clusters(&mut state, first, new_size.div_ceil(cluster_bytes))?;
            volume.write_span(&mut state, first, size, new_size - size, None)?;
            first
        } else {
            first
        };
        self.store(pos, first, new_size)
    }

    /// Создать файл или каталог в этом каталоге.
    fn make(&self, name: &str, directory: bool) -> VfsResult<FatNode> {
        if self.kind != NodeKind::Directory {
            return Err(VfsError::WrongKind);
        }
        if !self.volume.writable {
            return Err(VfsError::ReadOnly);
        }
        let volume = &self.volume;
        let mut state = volume.writer.lock();
        let (slots, _) = volume.slots(self.first_cluster)?;
        let list = Volume::listed(&slots);
        if Volume::find(&list, name).is_some() {
            return Err(VfsError::Exists);
        }
        // Каталог: свой кластер с `.` и `..` — до записи о нём в родителе.
        let cluster = if directory {
            let cluster = volume.alloc_cluster(&mut state, None, true)?;
            let parent = if self.first_cluster == volume.geometry.root_cluster { 0 } else { self.first_cluster };
            let dot = short_slot(b".          ", 0, ATTR_DIRECTORY, cluster, 0);
            let dotdot = short_slot(b"..         ", 0, ATTR_DIRECTORY, parent, 0);
            let base = volume.cluster_sector(cluster)?;
            volume.write_slot((base, 0), &dot)?;
            volume.write_slot((base, DIR_ENTRY_SIZE), &dotdot)?;
            cluster
        } else {
            0
        };
        let attr = if directory { ATTR_DIRECTORY } else { ATTR_ARCHIVE };
        let tail = short_slot(&[b' '; 11], 0, attr, cluster, 0);
        let entries = Volume::entries_for(name, &list, &tail)?;
        let pos = match volume.place(&mut state, self.first_cluster, &entries) {
            Ok(pos) => pos,
            Err(err) => {
                state.forget();
                let _ = volume.free_chain(cluster);
                return Err(err);
            }
        };
        let mtime = crate::time::now_unix().unwrap_or(0) as u32;
        Ok(FatNode {
            volume: Arc::clone(volume),
            kind: if directory { NodeKind::Directory } else { NodeKind::File },
            first_cluster: cluster,
            size: 0,
            times: crate::vfs::Times { mtime, atime: mtime, ctime: mtime },
            entry: Some(pos),
        })
    }

    /// Удалить файл или пустой каталог.
    fn remove(&self, name: &str, directory: bool) -> VfsResult<()> {
        if self.kind != NodeKind::Directory {
            return Err(VfsError::WrongKind);
        }
        if !self.volume.writable {
            return Err(VfsError::ReadOnly);
        }
        let volume = &self.volume;
        let mut state = volume.writer.lock();
        state.forget();
        let (slots, _) = volume.slots(self.first_cluster)?;
        let list = Volume::listed(&slots);
        let index = Volume::find(&list, name).ok_or(VfsError::NotFound)?;
        let entry = &list[index];
        if &entry.short == b".          " || &entry.short == b"..         " {
            return Err(VfsError::BadPath);
        }
        let is_dir = entry.attr & ATTR_DIRECTORY != 0;
        if is_dir != directory {
            return Err(VfsError::WrongKind);
        }
        if is_dir && entry.cluster >= 2 {
            let (inner, _) = volume.slots(entry.cluster)?;
            let busy = Volume::listed(&inner)
                .iter()
                .any(|e| &e.short != b".          " && &e.short != b"..         " && e.attr & ATTR_VOLUME_ID == 0);
            if busy {
                return Err(VfsError::NotEmpty);
            }
        }
        volume.erase(&slots, entry)?;
        volume.free_chain(entry.cluster)
    }

    /// Найти в этом каталоге узел-каталог по имени.
    fn child_dir(&self, name: &str) -> VfsResult<FatNode> {
        let mut found = None;
        self.volume.visit_dir(self.first_cluster, |entry| {
            if !entry.is_volume_label() && (names_eq(&entry.name, name) || names_eq(&short_name(&entry.short, 0), name)) {
                found = Some(FatNode::from_entry(&self.volume, entry));
                return Ok(Flow::Stop);
            }
            Ok(Flow::Continue)
        })?;
        let node = found.ok_or(VfsError::NotFound)?;
        if node.kind != NodeKind::Directory {
            return Err(VfsError::WrongKind);
        }
        Ok(node)
    }
}

impl Fat32 {
    /// Каталог по пути от корня тома.
    fn directory(&self, path: &str) -> VfsResult<FatNode> {
        let mut node = FatNode {
            volume: Arc::clone(&self.volume),
            kind: NodeKind::Directory,
            first_cluster: self.volume.geometry.root_cluster,
            size: 0,
            times: crate::vfs::Times::default(),
            entry: None,
        };
        for part in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
            node = node.child_dir(part)?;
        }
        Ok(node)
    }

    /// `rename(2)`: файл или каталог в другое имя или каталог того же тома.
    /// Новая запись пишется раньше, чем стирается старая: обрыв между ними
    /// оставляет две записи одного файла, а не ни одной.
    fn rename_path(&self, old: &str, new: &str) -> VfsResult<()> {
        if !self.volume.writable {
            return Err(VfsError::ReadOnly);
        }
        let split = |path: &str| -> VfsResult<(String, String)> {
            let trimmed = path.trim_end_matches('/');
            let (parent, name) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
            if name.is_empty() || name == "." || name == ".." {
                return Err(VfsError::BadPath);
            }
            Ok((String::from(parent), String::from(name)))
        };
        let (old_parent, old_name) = split(old)?;
        let (new_parent, new_name) = split(new)?;
        let old_trim = old.trim_end_matches('/');
        if new.starts_with(old_trim) && new[old_trim.len()..].starts_with('/') {
            return Err(VfsError::BadPath);
        }
        let from = self.directory(&old_parent)?;
        let to = self.directory(&new_parent)?;
        let volume = &self.volume;
        let mut state = volume.writer.lock();
        state.forget();

        let (src_slots, _) = volume.slots(from.first_cluster)?;
        let src_list = Volume::listed(&src_slots);
        let src_index = Volume::find(&src_list, &old_name).ok_or(VfsError::NotFound)?;
        let src = &src_list[src_index];
        if &src.short == b".          " || &src.short == b"..         " {
            return Err(VfsError::BadPath);
        }
        let src_raw = src_slots[src.short_slot].raw;
        let same_dir = from.first_cluster == to.first_cluster;

        // The target: the same entry (a change of case) - kept; another file
        // - replaced, as `rename(2)` does; a directory - refused.
        let (dst_slots, _) = volume.slots(to.first_cluster)?;
        let dst_list = Volume::listed(&dst_slots);
        if let Some(at) = Volume::find(&dst_list, &new_name) {
            let dst = &dst_list[at];
            let itself = same_dir && dst.short_slot == src.short_slot;
            if !itself {
                if dst.attr & ATTR_DIRECTORY != 0 || src.attr & ATTR_DIRECTORY != 0 {
                    return Err(VfsError::Exists);
                }
                volume.erase(&dst_slots, dst)?;
                volume.free_chain(dst.cluster)?;
            }
        }
        let (dst_slots, _) = volume.slots(to.first_cluster)?;
        let mut dst_list = Volume::listed(&dst_slots);
        if same_dir {
            // Its own short name is free for itself.
            dst_list.retain(|e| e.short_slot != src.short_slot);
        }
        let entries = Volume::entries_for(&new_name, &dst_list, &src_raw)?;
        // `place` takes free slots only, so the old ones are still there.
        volume.place(&mut state, to.first_cluster, &entries)?;
        volume.erase(&src_slots, src)?;
        // A directory moved elsewhere: its `..` names the new parent.
        if src.attr & ATTR_DIRECTORY != 0 && !same_dir && src.cluster >= 2 {
            let parent = if to.first_cluster == volume.geometry.root_cluster { 0 } else { to.first_cluster };
            let base = volume.cluster_sector(src.cluster)?;
            volume.modify_sector(base, |data| {
                if &data[DIR_ENTRY_SIZE..DIR_ENTRY_SIZE + 11] == b"..         " {
                    set_slot_cluster(&mut data[DIR_ENTRY_SIZE..2 * DIR_ENTRY_SIZE], parent);
                }
            })?;
        }
        Ok(())
    }
}
