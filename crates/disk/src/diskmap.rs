//! Карта диска для «Управления дисками» (21.12): разделы и нераспределённое
//! место полосами, что из этого системное, и проверка каждого действия
//! **до** первой записи.
//!
//! # Зачем отдельно от ядра
//!
//! Решение «можно ли расширить раздел до N» — арифметика над таблицей: кто
//! сосед справа, где конец доступного места, как выровнять начало. Ошибка в
//! ней стоит чужого раздела, поэтому она живёт здесь, где её проверяют
//! тесты на хосте, а ядро и программа только спрашивают.
//!
//! # Что не меняется никогда
//!
//! Начало существующего раздела. Сжать и расширить — значит сдвинуть
//! **конец**; переезд начала означал бы перенос всего тома, и так не делает
//! ни Windows, ни эта утилита.

use alloc::string::String;
use alloc::vec::Vec;

use crate::guid::Guid;
use crate::{BlockDevice, Error, Result, gpt, put_u32};

/// Тип раздела «данные Linux» (`8300` у `gdisk`): btrfs и ext2, созданные
/// «Управлением дисками».
pub const LINUX_DATA_TYPE: Guid = Guid::new(0x0FC6_3DAF, 0x8483, 0x4772, [0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4]);
/// Тип «Microsoft basic data» (`0700`): FAT32 и exFAT — их видит и Windows.
pub const BASIC_DATA_TYPE: Guid = Guid::new(0xEBD0_A0A2, 0xB9E5, 0x4433, [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7]);
/// Microsoft Reserved — служебный раздел Windows.
pub const MSR_TYPE: Guid = Guid::new(0xE3C9_E316, 0x0B5C, 0x4DB8, [0x81, 0x7D, 0xF9, 0x2D, 0xF0, 0x02, 0x15, 0xAE]);
/// Среда восстановления Windows.
pub const WINRE_TYPE: Guid = Guid::new(0xDE94_BBA4, 0x06D1, 0x4D40, [0xA1, 0x6A, 0xBF, 0xD5, 0x01, 0x79, 0xD6, 0xAC]);

/// Имя раздела GPT, которым «Управление дисками» помечает свои тома: ядро
/// подключает их при загрузке в `/mnt/<метка>`. Чужие разделы (Linux,
/// Windows) так не подключаются — только по просьбе.
pub const OWN_NAME_PREFIX: &str = "fossai:";

/// Какая таблица на диске.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Gpt,
    Mbr,
    /// Таблицы нет: чистый диск, либо том прямо с нулевого сектора.
    None,
}

impl Scheme {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Scheme::Gpt => "gpt",
            Scheme::Mbr => "mbr",
            Scheme::None => "none",
        }
    }
}

/// Чем раздел служит системе.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Esp,
    SlotA,
    SlotB,
    State,
    /// `/data` (тип FossAi data).
    Data,
    /// Служебный раздел Windows (MSR, среда восстановления).
    Windows,
    /// Обычный раздел: том человека.
    Volume,
}

impl Role {
    #[must_use]
    pub fn of_gpt(type_guid: Guid) -> Self {
        if type_guid == gpt::ESP_TYPE {
            Role::Esp
        } else if type_guid == gpt::FREEOS_ROOT_TYPE {
            Role::SlotA
        } else if type_guid == gpt::FREEOS_ROOT_B_TYPE {
            Role::SlotB
        } else if type_guid == gpt::FREEOS_STATE_TYPE {
            Role::State
        } else if type_guid == gpt::FREEOS_DATA_TYPE {
            Role::Data
        } else if type_guid == MSR_TYPE || type_guid == WINRE_TYPE {
            Role::Windows
        } else {
            Role::Volume
        }
    }

    /// Короткое имя для командной строки и журнала.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Role::Esp => "esp",
            Role::SlotA => "slot-a",
            Role::SlotB => "slot-b",
            Role::State => "state",
            Role::Data => "data",
            Role::Windows => "windows",
            Role::Volume => "volume",
        }
    }

    /// Раздел системы: его нельзя удалить, отформатировать, сжать или
    /// переименовать. Раздел состояния можно только расширить — если на нём
    /// btrfs (решает ядро).
    #[must_use]
    pub const fn is_system(self) -> bool {
        matches!(self, Role::Esp | Role::SlotA | Role::SlotB | Role::State | Role::Windows)
    }

    /// Почему раздел защищён — человеку.
    #[must_use]
    pub const fn why_protected(self) -> &'static str {
        match self {
            Role::Esp => "системный раздел EFI: с него загружается компьютер",
            Role::SlotA | Role::SlotB => "системный слот FossAi: образ системы для обновления и отката",
            Role::State => "на разделе ваши файлы, программы и настройки FossAi",
            Role::Windows => "служебный раздел Windows",
            Role::Data | Role::Volume => "",
        }
    }
}

/// Раздел на карте.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// Номер записи: GPT — с нуля по таблице, MBR — 0..4.
    pub index: u32,
    pub first_lba: u64,
    pub last_lba: u64,
    /// Тип GPT; у MBR — [`Guid::ZERO`].
    pub type_guid: Guid,
    pub unique_guid: Guid,
    pub attributes: u64,
    /// Тип MBR; у GPT — ноль.
    pub mbr_kind: u8,
    pub name: String,
    pub role: Role,
}

impl Part {
    #[must_use]
    pub const fn sectors(&self) -> u64 {
        self.last_lba - self.first_lba + 1
    }

    /// Свой том «Управления дисками» (имя `fossai:<метка>`).
    #[must_use]
    pub fn is_own(&self) -> bool {
        self.name.starts_with(OWN_NAME_PREFIX)
    }
}

/// Отрезок полосы диска.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Segment {
    /// Раздел — номер в [`Map::parts`].
    Part(usize),
    /// Нераспределённое место, включительно.
    Free { first_lba: u64, last_lba: u64 },
}

/// Диск целиком.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Map {
    pub scheme: Scheme,
    pub sector: u32,
    pub sectors: u64,
    pub disk_guid: Guid,
    /// Подпись диска MBR (байты 440..444).
    pub mbr_id: u32,
    /// Первый и последний сектор, доступные разделам.
    pub first_usable: u64,
    pub last_usable: u64,
    /// По возрастанию начала.
    pub parts: Vec<Part>,
}

/// 1 МиБ в секторах носителя.
#[must_use]
pub const fn align(sector: u32) -> u64 {
    gpt::alignment_sectors(sector as usize)
}

const fn align_up(value: u64, step: u64) -> u64 {
    value.div_ceil(step) * step
}

impl Map {
    /// Прочитать диск: GPT (основная, иначе резервная копия), затем MBR,
    /// иначе — без таблицы.
    pub fn read(dev: &mut dyn BlockDevice) -> Result<Self> {
        let sector = dev.sector_size();
        let sectors = dev.sector_count();
        if !crate::sector_size_supported(sector) || sectors < 64 {
            return Err(Error::UnsupportedSectorSize(sector));
        }
        if let Ok((table, _)) = gpt::read_either(dev) {
            return Ok(Self::from_gpt(&table, sector, sectors));
        }
        if let Some((id, entries)) = mbr::read(dev)? {
            return Ok(Self::from_mbr(id, &entries, sector, sectors));
        }
        Ok(Self::empty(sector, sectors))
    }

    #[must_use]
    pub fn empty(sector: u32, sectors: u64) -> Self {
        Self {
            scheme: Scheme::None,
            sector,
            sectors,
            disk_guid: Guid::ZERO,
            mbr_id: 0,
            first_usable: 0,
            last_usable: sectors.saturating_sub(1),
            parts: Vec::new(),
        }
    }

    #[must_use]
    pub fn from_gpt(table: &gpt::Table, sector: u32, sectors: u64) -> Self {
        let mut parts: Vec<Part> = table
            .partitions
            .iter()
            .map(|p| Part {
                index: p.index,
                first_lba: p.first_lba,
                last_lba: p.last_lba,
                type_guid: p.type_guid,
                unique_guid: p.unique_guid,
                attributes: p.attributes,
                mbr_kind: 0,
                name: p.name_string(),
                role: Role::of_gpt(p.type_guid),
            })
            .collect();
        parts.sort_by_key(|p| p.first_lba);
        Self {
            scheme: Scheme::Gpt,
            sector,
            sectors,
            disk_guid: table.disk_guid,
            mbr_id: 0,
            first_usable: table.first_usable_lba,
            last_usable: table.last_usable_lba.min(sectors.saturating_sub(1 + gpt::backup_sectors(sector as usize))),
            parts,
        }
    }

    #[must_use]
    pub fn from_mbr(id: u32, entries: &[mbr::Entry], sector: u32, sectors: u64) -> Self {
        let mut parts: Vec<Part> = entries
            .iter()
            .map(|e| Part {
                index: u32::from(e.index),
                first_lba: u64::from(e.first_lba),
                last_lba: u64::from(e.first_lba) + u64::from(e.sectors) - 1,
                type_guid: Guid::ZERO,
                unique_guid: Guid::ZERO,
                attributes: 0,
                mbr_kind: e.kind,
                name: String::new(),
                // ESP в MBR — тип 0xEF.
                role: if e.kind == 0xEF { Role::Esp } else { Role::Volume },
            })
            .collect();
        parts.sort_by_key(|p| p.first_lba);
        Self {
            scheme: Scheme::Mbr,
            sector,
            sectors,
            disk_guid: Guid::ZERO,
            mbr_id: id,
            first_usable: 1,
            last_usable: sectors.min(u64::from(u32::MAX)).saturating_sub(1),
            parts,
        }
    }

    /// Новая пустая таблица (ещё не записанная).
    #[must_use]
    pub fn fresh(scheme: Scheme, sector: u32, sectors: u64, disk_guid: Guid, mbr_id: u32) -> Self {
        let mut map = Self::empty(sector, sectors);
        map.scheme = scheme;
        map.disk_guid = disk_guid;
        map.mbr_id = mbr_id;
        match scheme {
            Scheme::Gpt => {
                map.first_usable = gpt::first_usable_lba(sector as usize);
                map.last_usable = sectors.saturating_sub(1 + gpt::backup_sectors(sector as usize));
            }
            Scheme::Mbr => {
                map.first_usable = 1;
                map.last_usable = sectors.min(u64::from(u32::MAX)).saturating_sub(1);
            }
            Scheme::None => {}
        }
        map
    }

    /// Полоса диска: разделы и нераспределённые места не меньше мегабайта.
    #[must_use]
    pub fn segments(&self) -> Vec<Segment> {
        let mut out = Vec::new();
        if self.scheme == Scheme::None {
            return out;
        }
        let step = align(self.sector);
        let mut cursor = align_up(self.first_usable.max(1), step);
        for (at, part) in self.parts.iter().enumerate() {
            if part.first_lba > cursor && part.first_lba - cursor >= step {
                out.push(Segment::Free { first_lba: cursor, last_lba: part.first_lba - 1 });
            }
            out.push(Segment::Part(at));
            cursor = cursor.max(align_up(part.last_lba + 1, step));
        }
        if self.last_usable >= cursor && self.last_usable + 1 - cursor >= step {
            out.push(Segment::Free { first_lba: cursor, last_lba: self.last_usable });
        }
        out
    }

    /// Раздел по номеру записи.
    #[must_use]
    pub fn part(&self, index: u32) -> Option<&Part> {
        self.parts.iter().find(|p| p.index == index)
    }

    /// Сколько секторов свободно сразу за разделом (до соседа или конца).
    #[must_use]
    pub fn room_after(&self, index: u32) -> u64 {
        let Some(part) = self.part(index) else { return 0 };
        let limit = self
            .parts
            .iter()
            .filter(|p| p.first_lba > part.last_lba)
            .map(|p| p.first_lba - 1)
            .min()
            .unwrap_or(self.last_usable);
        limit.saturating_sub(part.last_lba)
    }

    /// Где лечь новому разделу `sectors` секторов: в свободном отрезке,
    /// начинающемся с `from` (`None` — первый подходящий). `sectors == 0` —
    /// весь отрезок.
    pub fn plan_create(&self, from: Option<u64>, sectors: u64) -> Result<(u64, u64)> {
        if self.scheme == Scheme::None {
            return Err(Error::NotPartitioned);
        }
        if self.scheme == Scheme::Mbr && self.parts.len() >= 4 {
            return Err(Error::NoSpace);
        }
        let step = align(self.sector);
        for segment in self.segments() {
            let Segment::Free { first_lba, last_lba } = segment else { continue };
            if from.is_some_and(|at| at < first_lba || at > last_lba) {
                continue;
            }
            let start = align_up(from.unwrap_or(first_lba).max(first_lba), step);
            if start > last_lba {
                continue;
            }
            let room = last_lba - start + 1;
            let want = if sectors == 0 { room } else { sectors };
            if want > room {
                if from.is_some() {
                    return Err(Error::NoSpace);
                }
                continue;
            }
            if want < step {
                return Err(Error::TooSmall);
            }
            return Ok((start, start + want - 1));
        }
        Err(Error::NoSpace)
    }

    /// Новый последний сектор раздела `index` при размере `sectors`.
    /// Начало не двигается; расти можно только в свободное место за ним.
    pub fn plan_resize(&self, index: u32, sectors: u64) -> Result<u64> {
        let part = self.part(index).ok_or(Error::NotFound)?;
        if sectors < align(self.sector) {
            return Err(Error::TooSmall);
        }
        let last = part.first_lba + sectors - 1;
        if last > part.last_lba + self.room_after(index) {
            return Err(Error::NoSpace);
        }
        if self.scheme == Scheme::Mbr && (part.first_lba + sectors > u64::from(u32::MAX)) {
            return Err(Error::OutOfRange);
        }
        Ok(last)
    }

    /// Добавить раздел в карту (без записи).
    pub fn add(&mut self, part: Part) -> Result<()> {
        let free_index = match self.scheme {
            Scheme::Gpt => (0..gpt::ENTRY_COUNT).find(|i| self.part(*i).is_none()),
            Scheme::Mbr => (0..4).find(|i| self.part(*i).is_none()),
            Scheme::None => None,
        }
        .ok_or(Error::NoSpace)?;
        let mut part = part;
        part.index = free_index;
        if self.parts.iter().any(|p| p.first_lba <= part.last_lba && part.first_lba <= p.last_lba) {
            return Err(Error::OutOfRange);
        }
        if part.first_lba < self.first_usable || part.last_lba > self.last_usable {
            return Err(Error::OutOfRange);
        }
        self.parts.push(part);
        self.parts.sort_by_key(|p| p.first_lba);
        Ok(())
    }

    /// Записать карту на диск: GPT — обе копии ([`gpt::write_table`]),
    /// MBR — один сектор.
    pub fn write(&self, dev: &mut dyn BlockDevice) -> Result<()> {
        if dev.sector_size() != self.sector || dev.sector_count() != self.sectors {
            return Err(Error::Corrupt);
        }
        match self.scheme {
            Scheme::Gpt => {
                let table: Vec<gpt::Partition> = self
                    .parts
                    .iter()
                    .map(|p| gpt::Partition {
                        index: p.index,
                        type_guid: p.type_guid,
                        unique_guid: p.unique_guid,
                        first_lba: p.first_lba,
                        last_lba: p.last_lba,
                        attributes: p.attributes,
                        name: gpt::encode_name(&p.name),
                    })
                    .collect();
                gpt::write_table(dev, self.disk_guid, &table)
            }
            Scheme::Mbr => {
                let entries: Vec<mbr::Entry> = self
                    .parts
                    .iter()
                    .map(|p| mbr::Entry {
                        index: p.index as u8,
                        kind: p.mbr_kind,
                        boot: false,
                        first_lba: p.first_lba as u32,
                        sectors: p.sectors() as u32,
                    })
                    .collect();
                mbr::write(dev, self.mbr_id, &entries)
            }
            Scheme::None => Err(Error::NotPartitioned),
        }
    }
}

/// Таблица разделов MBR: четыре основные записи в нулевом секторе.
pub mod mbr {
    use alloc::vec::Vec;

    use super::put_u32;
    use crate::{BlockDevice, Error, Result};

    /// FAT32 с адресацией LBA.
    pub const KIND_FAT32: u8 = 0x0C;
    /// exFAT и NTFS (один тип на оба).
    pub const KIND_EXFAT: u8 = 0x07;
    /// Linux.
    pub const KIND_LINUX: u8 = 0x83;

    /// Основная запись.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Entry {
        /// 0..4 — место в таблице.
        pub index: u8,
        pub kind: u8,
        pub boot: bool,
        pub first_lba: u32,
        pub sectors: u32,
    }

    /// Прочитать MBR: `None` — его нет (нет подписи, защитная запись GPT
    /// или загрузочный сектор тома прямо с нулевого сектора).
    pub fn read(dev: &mut dyn BlockDevice) -> Result<Option<(u32, Vec<Entry>)>> {
        let sector = dev.sector_size() as usize;
        let mut first = [0u8; crate::MAX_SECTOR_SIZE];
        let first = &mut first[..sector];
        dev.read(0, first)?;
        if first[510] != 0x55 || first[511] != 0xAA {
            return Ok(None);
        }
        // Загрузочный сектор FAT/NTFS/exFAT с нулевого сектора («суперфлоппи»):
        // та же подпись, но «записи» — это код.
        let boot_sector = (first[0] == 0xEB || first[0] == 0xE9)
            && (&first[82..87] == b"FAT32" || &first[3..11] == b"NTFS    " || &first[3..11] == b"EXFAT   " || &first[54..59] == b"FAT16" || &first[54..59] == b"FAT12");
        if boot_sector {
            return Ok(None);
        }
        let mut entries = Vec::new();
        for index in 0..4u8 {
            let at = 446 + usize::from(index) * 16;
            let raw = &first[at..at + 16];
            let kind = raw[4];
            if kind == 0xEE {
                return Ok(None);
            }
            let start = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
            let count = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
            if kind == 0 || count == 0 {
                continue;
            }
            if u64::from(start) + u64::from(count) > dev.sector_count() || start == 0 {
                return Err(Error::Corrupt);
            }
            entries.push(Entry { index, kind, boot: raw[0] == 0x80, first_lba: start, sectors: count });
        }
        let id = u32::from_le_bytes([first[440], first[441], first[442], first[443]]);
        Ok(Some((id, entries)))
    }

    /// Записать таблицу одним сектором (на носителе это одна запись —
    /// обрыв даёт старую или новую таблицу). Код загрузчика (0..440)
    /// сохраняется.
    pub fn write(dev: &mut dyn BlockDevice, id: u32, entries: &[Entry]) -> Result<()> {
        crate::check_device(dev)?;
        let sector = dev.sector_size() as usize;
        let mut buf = [0u8; crate::MAX_SECTOR_SIZE];
        let buf = &mut buf[..sector];
        dev.read(0, buf)?;
        let had_table = buf[510] == 0x55 && buf[511] == 0xAA;
        if !had_table {
            buf.fill(0);
        }
        // Проверка до записи: места 0..4 без повторов, без перекрытий.
        let mut seen = [false; 4];
        for entry in entries {
            let index = usize::from(entry.index);
            if index >= 4 || seen[index] || entry.sectors == 0 || entry.first_lba == 0 {
                return Err(Error::OutOfRange);
            }
            seen[index] = true;
            if u64::from(entry.first_lba) + u64::from(entry.sectors) > dev.sector_count() {
                return Err(Error::OutOfRange);
            }
        }
        for (i, a) in entries.iter().enumerate() {
            for b in &entries[i + 1..] {
                let (a0, a1) = (u64::from(a.first_lba), u64::from(a.first_lba) + u64::from(a.sectors));
                let (b0, b1) = (u64::from(b.first_lba), u64::from(b.first_lba) + u64::from(b.sectors));
                if a0 < b1 && b0 < a1 {
                    return Err(Error::OutOfRange);
                }
            }
        }
        put_u32(buf, 440, id);
        buf[444] = 0;
        buf[445] = 0;
        buf[446..510].fill(0);
        for entry in entries {
            let at = 446 + usize::from(entry.index) * 16;
            let raw = &mut buf[at..at + 16];
            raw[0] = if entry.boot { 0x80 } else { 0 };
            // CHS давно ничего не значат: «за пределами CHS».
            raw[1..4].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
            raw[4] = entry.kind;
            raw[5..8].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
            put_u32(raw, 8, entry.first_lba);
            put_u32(raw, 12, entry.sectors);
        }
        buf[510] = 0x55;
        buf[511] = 0xAA;
        dev.write(0, buf)?;
        dev.flush()
    }
}

/// Новая таблица на пустом диске: затереть старую разметку и записать
/// пустую таблицу выбранного вида.
pub fn initialize(dev: &mut dyn BlockDevice, scheme: Scheme, disk_guid: Guid, mbr_id: u32) -> Result<Map> {
    crate::check_device(dev)?;
    let map = Map::fresh(scheme, dev.sector_size(), dev.sector_count(), disk_guid, mbr_id);
    gpt::wipe(dev)?;
    match scheme {
        Scheme::Gpt => gpt::write_table(dev, disk_guid, &[])?,
        Scheme::Mbr => mbr::write(dev, mbr_id, &[])?,
        Scheme::None => {}
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemDisk;

    const MIB: u64 = 2048;

    fn gpt_disk(mib: u64) -> (MemDisk, Map) {
        let mut disk = MemDisk::new(mib * MIB).unwrap();
        let map = initialize(&mut disk, Scheme::Gpt, Guid::from_entropy([7; 16]), 0).unwrap();
        (disk, map)
    }

    fn volume(first: u64, last: u64, name: &str) -> Part {
        Part {
            index: 0,
            first_lba: first,
            last_lba: last,
            type_guid: LINUX_DATA_TYPE,
            unique_guid: Guid::from_entropy([first as u8; 16]),
            attributes: 0,
            mbr_kind: 0,
            name: String::from(name),
            role: Role::Volume,
        }
    }

    #[test]
    fn an_empty_gpt_disk_is_one_free_segment() {
        let (mut disk, map) = gpt_disk(64);
        let segments = map.segments();
        assert_eq!(segments.len(), 1);
        let Segment::Free { first_lba, last_lba } = segments[0] else { panic!() };
        assert_eq!(first_lba, MIB);
        assert_eq!(last_lba, map.last_usable);
        let back = Map::read(&mut disk).unwrap();
        assert_eq!(back.scheme, Scheme::Gpt);
        assert!(back.parts.is_empty());
    }

    #[test]
    fn create_resize_delete_keep_numbers_and_neighbours() {
        let (mut disk, mut map) = gpt_disk(64);
        let (a0, a1) = map.plan_create(None, 16 * MIB).unwrap();
        assert_eq!((a0, a1), (MIB, 17 * MIB - 1));
        map.add(volume(a0, a1, "fossai:A")).unwrap();
        let (b0, b1) = map.plan_create(None, 8 * MIB).unwrap();
        assert_eq!(b0, 17 * MIB);
        map.add(volume(b0, b1, "fossai:B")).unwrap();
        map.write(&mut disk).unwrap();

        // A упирается в B: расти некуда, сжаться можно.
        assert_eq!(map.room_after(0), 0);
        assert_eq!(map.plan_resize(0, 17 * MIB), Err(Error::NoSpace));
        let last = map.plan_resize(0, 10 * MIB).unwrap();
        assert_eq!(last, MIB + 10 * MIB - 1);

        // Удалили A — B остаётся разделом номер 1.
        map.parts.retain(|p| p.index != 0);
        map.write(&mut disk).unwrap();
        let back = Map::read(&mut disk).unwrap();
        assert_eq!(back.parts.len(), 1);
        assert_eq!(back.parts[0].index, 1);
        assert_eq!(back.parts[0].name, "fossai:B");
        assert!(back.parts[0].is_own());
        // Освободившееся место — первым отрезком.
        assert!(matches!(back.segments()[0], Segment::Free { first_lba, .. } if first_lba == MIB));
        // Новый раздел займёт свободный номер 0.
        let mut map = back;
        let (c0, c1) = map.plan_create(Some(MIB), 0).unwrap();
        assert_eq!(c1, 17 * MIB - 1);
        map.add(volume(c0, c1, "fossai:C")).unwrap();
        assert_eq!(map.part(0).unwrap().name, "fossai:C");
    }

    #[test]
    fn a_request_bigger_than_the_gap_is_refused() {
        let (_, map) = gpt_disk(32);
        assert_eq!(map.plan_create(Some(MIB), 64 * MIB), Err(Error::NoSpace));
        assert_eq!(map.plan_create(None, 100), Err(Error::TooSmall));
    }

    #[test]
    fn system_roles_are_protected() {
        assert!(Role::of_gpt(gpt::ESP_TYPE).is_system());
        assert!(Role::of_gpt(gpt::FREEOS_STATE_TYPE).is_system());
        assert!(!Role::of_gpt(LINUX_DATA_TYPE).is_system());
        assert!(!Role::Esp.why_protected().is_empty());
    }

    /// Носитель, на который после `cut` записей ничего не попадает.
    struct PowerCut {
        inner: MemDisk,
        writes: usize,
        cut: usize,
    }

    impl BlockDevice for PowerCut {
        fn sector_size(&self) -> u32 {
            self.inner.sector_size()
        }
        fn sector_count(&self) -> u64 {
            self.inner.sector_count()
        }
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<()> {
            self.inner.read(lba, buf)
        }
        fn write(&mut self, lba: u64, buf: &[u8]) -> Result<()> {
            self.writes += 1;
            if self.writes > self.cut {
                return Err(Error::Io);
            }
            self.inner.write(lba, buf)
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_power_cut_while_rewriting_the_table_leaves_old_or_new() {
        let (mut disk, mut map) = gpt_disk(64);
        map.add(volume(MIB, 17 * MIB - 1, "fossai:A")).unwrap();
        map.write(&mut disk).unwrap();
        let before = disk.into_vec();
        let mut grown = Map::read(&mut MemDisk::from_vec(before.clone()).unwrap()).unwrap();
        let last = grown.plan_resize(0, 40 * MIB).unwrap();
        grown.parts[0].last_lba = last;

        let (mut saw_old, mut saw_new) = (false, false);
        for cut in 0..8 {
            let mut dev = PowerCut { inner: MemDisk::from_vec(before.clone()).unwrap(), writes: 0, cut };
            let _ = grown.write(&mut dev);
            let back = Map::read(&mut dev.inner).unwrap_or_else(|err| panic!("обрыв после {cut}: {err}"));
            assert_eq!(back.parts.len(), 1, "обрыв после {cut}");
            match back.parts[0].last_lba {
                l if l == 17 * MIB - 1 => saw_old = true,
                l if l == last => saw_new = true,
                other => panic!("обрыв после {cut}: конец {other}"),
            }
        }
        assert!(saw_old && saw_new);
    }

    #[test]
    fn mbr_tables_round_trip() {
        let mut disk = MemDisk::new(64 * MIB).unwrap();
        let mut map = initialize(&mut disk, Scheme::Mbr, Guid::ZERO, 0x1234_5678).unwrap();
        let (a0, a1) = map.plan_create(None, 20 * MIB).unwrap();
        let mut part = volume(a0, a1, "");
        part.type_guid = Guid::ZERO;
        part.mbr_kind = mbr::KIND_FAT32;
        map.add(part).unwrap();
        map.write(&mut disk).unwrap();
        let back = Map::read(&mut disk).unwrap();
        assert_eq!(back.scheme, Scheme::Mbr);
        assert_eq!(back.mbr_id, 0x1234_5678);
        assert_eq!(back.parts.len(), 1);
        assert_eq!(back.parts[0].first_lba, MIB);
        assert_eq!(back.parts[0].mbr_kind, mbr::KIND_FAT32);
        assert_eq!(back.segments().len(), 2);
    }

    #[test]
    fn an_unpartitioned_disk_has_no_segments() {
        let mut disk = MemDisk::new(16 * MIB).unwrap();
        let map = Map::read(&mut disk).unwrap();
        assert_eq!(map.scheme, Scheme::None);
        assert!(map.segments().is_empty());
        assert_eq!(map.plan_create(None, MIB), Err(Error::NotPartitioned));
    }
}
