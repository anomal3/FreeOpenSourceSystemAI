//! Размер тома ext2 на выключенном томе (21.12, «Управление дисками»):
//! аналог `resize2fs` в пределах таблицы групп.
//!
//! # Граница, которую задаёт формат
//!
//! Раскладка группы у нас вычисляется формулой: копия суперблока, **вся**
//! таблица дескрипторов, две карты, таблица inode — в каждой группе
//! (`sparse_super` не включён). Число блоков таблицы дескрипторов зависит
//! от числа групп, и когда оно меняется, съезжает начало карт **всех**
//! групп — то есть данные пришлось бы двигать по всему тому. Поэтому том
//! растёт и сжимается, пока таблица дескрипторов занимает столько же
//! блоков: блок по 4 КиБ описывает 128 групп по 128 МиБ — 16 ГиБ, блок по
//! 1 КиБ — 32 группы по 8 МиБ. Дальше — отказ с пределом ([`limits`]).
//!
//! # Порядок записи — ради обрыва питания
//!
//! Расширение: новые группы (карты, таблица inode, копии суперблока и
//! дескрипторов) пишутся за прежним концом — там прежнему тому ничего не
//! принадлежит; затем таблица дескрипторов и **последним** основной
//! суперблок с новыми числами. Хвост прежней последней группы отдаётся
//! отдельным шагом после суперблока: до него эти блоки помечены занятыми,
//! и обрыв между шагами стоит только места, а не данных.
//!
//! Сжатие: сначала проверка, что за новым концом нет ни занятого блока, ни
//! inode; затем хвост новой последней группы помечается занятым, таблица и
//! основной суперблок — последним. Раздел уменьшают после (у вызывающего).

use alloc::vec::Vec;

use disk::BlockDevice;

use crate::layout::*;
use crate::write::{set_bit, test_bit, try_zeroed};
use crate::{Error, Result};

/// Что можно сделать с размером тома: `(наименьший, наибольший)` размер в
/// байтах. Наименьший — по занятым блокам и inode в хвосте, наибольший —
/// по таблице дескрипторов.
pub fn limits(dev: &mut dyn BlockDevice, first_lba: u64) -> Result<(u64, u64)> {
    let volume = Volume::read(dev, first_lba)?;
    let g = volume.geometry;
    let block = u64::from(g.block_size.bytes());
    let per_table = g.block_size.bytes() / GROUP_DESC_SIZE as u32;
    let max_groups = g.group_desc_blocks * per_table;
    let max_blocks = u64::from(g.first_data_block) + u64::from(max_groups) * u64::from(g.blocks_per_group);
    let min_groups = (g.group_desc_blocks - 1) * per_table + 1;
    // Последний занятый блок и последняя группа с inode.
    let mut need_blocks = u64::from(g.first_data_block) + u64::from(min_groups.saturating_sub(1)) * u64::from(g.blocks_per_group);
    for group in 0..g.groups {
        let in_group = g.blocks_in_group(group);
        let overhead = g.group_overhead_blocks(group);
        let used_inodes = g.inodes_per_group - volume.free_inodes(group);
        let mut last_used = None;
        for index in (overhead..in_group).rev() {
            if test_bit(&volume.block_bitmaps, block as usize, group, index) {
                last_used = Some(index);
                break;
            }
        }
        let start = u64::from(g.group_first_block(group));
        if let Some(index) = last_used {
            need_blocks = need_blocks.max(start + u64::from(index) + 1);
        }
        if used_inodes > 0 {
            need_blocks = need_blocks.max(start + u64::from(overhead) + 51);
        }
    }
    // Хвостовая группа короче служебных + 50 блоков не берётся (как у
    // форматировщика): наименьший размер — с таким запасом.
    let tail = need_blocks - u64::from(g.first_data_block);
    let last_group = (tail.saturating_sub(1) / u64::from(g.blocks_per_group)) as u32;
    let start = u64::from(g.group_first_block(last_group));
    let floor = start + u64::from(g.group_overhead_blocks(last_group)) + 51;
    let need_blocks = need_blocks.max(floor);
    Ok((need_blocks * block, max_blocks * block))
}

/// Поменять размер тома на `sectors` секторов носителя (не больше, чем
/// позволяет таблица дескрипторов). Возвращает новую геометрию.
pub fn resize(dev: &mut dyn BlockDevice, first_lba: u64, sectors: u64) -> Result<Geometry> {
    disk::check_device(dev)?;
    if first_lba + sectors > dev.sector_count() {
        return Err(Error::TooSmall);
    }
    let mut volume = Volume::read(dev, first_lba)?;
    let old = volume.geometry;
    let wanted = Geometry::plan_with_on(first_lba, sectors, old.block_size, old.sector_size)?;
    // Новая геометрия — прежняя с другим числом блоков: inode на группу
    // не меняется (формула плотности дала бы другое число).
    let mut new = old;
    new.blocks = wanted.blocks;
    new.groups = new.blocks.saturating_sub(new.first_data_block).div_ceil(new.blocks_per_group).max(1);
    new.group_desc_blocks = (new.groups * GROUP_DESC_SIZE as u32).div_ceil(new.block_size.bytes());
    // Хвостовая группа короче служебных + 50 блоков — не берётся.
    let last = new.groups - 1;
    if last > 0 && new.blocks_in_group(last) <= new.group_overhead_blocks(last) + 50 {
        new.groups -= 1;
        new.blocks = new.first_data_block + new.groups * new.blocks_per_group;
        new.group_desc_blocks = (new.groups * GROUP_DESC_SIZE as u32).div_ceil(new.block_size.bytes());
    }
    if new.group_desc_blocks != old.group_desc_blocks {
        return Err(Error::Unsupported);
    }
    if new.blocks == old.blocks {
        return Ok(old);
    }
    if new.blocks > old.blocks { volume.grow(dev, new)? } else { volume.shrink(dev, new)? }
    Ok(new)
}

/// Сменить метку тома (16 байт в суперблоке, во всех копиях).
pub fn set_label(dev: &mut dyn BlockDevice, first_lba: u64, label: &str) -> Result<()> {
    disk::check_device(dev)?;
    if label.len() > 16 {
        return Err(Error::BadName);
    }
    let mut volume = Volume::read(dev, first_lba)?;
    let field = &mut volume.superblock[120..136];
    field.fill(0);
    field[..label.len()].copy_from_slice(label.as_bytes());
    let g = volume.geometry;
    volume.write_metadata(dev, g, 0)?;
    dev.flush()?;
    Ok(())
}

/// Том, прочитанный целиком: суперблок, дескрипторы, карты блоков.
struct Volume {
    geometry: Geometry,
    superblock: Vec<u8>,
    descriptors: Vec<u8>,
    block_bitmaps: Vec<u8>,
}

impl Volume {
    fn read(dev: &mut dyn BlockDevice, first_lba: u64) -> Result<Self> {
        let sector = dev.sector_size();
        let mut raw = try_zeroed(SUPERBLOCK_SIZE.max(sector as usize))?;
        let sb_lba = first_lba + SUPERBLOCK_OFFSET / u64::from(sector);
        let within = (SUPERBLOCK_OFFSET % u64::from(sector)) as usize;
        dev.read(sb_lba, &mut raw)?;
        let superblock = raw[within..within + SUPERBLOCK_SIZE].to_vec();
        let geometry = Geometry::from_superblock(first_lba, &superblock, sector)?;
        // Том должен быть закрыт чисто: менять размер тома, у которого
        // счётчики, возможно, врут, — значит закрепить их ложь.
        if u16_at(&superblock, SUPERBLOCK_STATE) != STATE_CLEAN {
            return Err(Error::Corrupt);
        }
        let block = geometry.block_size.bytes() as usize;
        let mut descriptors = try_zeroed(geometry.group_desc_blocks as usize * block)?;
        dev.read(geometry.block_lba(geometry.group_first_block(0) + 1), &mut descriptors)?;
        let mut block_bitmaps = try_zeroed(geometry.groups as usize * block)?;
        for group in 0..geometry.groups {
            let at = group as usize * block;
            let lba = geometry.block_lba(u32_at(&descriptors, group as usize * GROUP_DESC_SIZE));
            if u32_at(&descriptors, group as usize * GROUP_DESC_SIZE) != geometry.block_bitmap_block(group) {
                return Err(Error::Corrupt);
            }
            dev.read(lba, &mut block_bitmaps[at..at + block])?;
        }
        let mut volume = Self { geometry, superblock, descriptors, block_bitmaps };
        // Счётчики — заново по картам: таблица на диске могла отстать от
        // карт (редактор держит счётчики в памяти), а новые числа
        // суперблока считаются из неё.
        let mut inode_bitmap = try_zeroed(block)?;
        for group in 0..geometry.groups {
            let free_blocks = (0..geometry.blocks_in_group(group))
                .filter(|&index| !test_bit(&volume.block_bitmaps, block, group, index))
                .count() as u32;
            volume.set_free_blocks(group, free_blocks);
            dev.read(geometry.block_lba(geometry.inode_bitmap_block(group)), &mut inode_bitmap)?;
            let free_inodes = (0..geometry.inodes_per_group)
                .filter(|&index| inode_bitmap[(index / 8) as usize] & (1 << (index % 8)) == 0)
                .count() as u32;
            put_u16(&mut volume.descriptors, group as usize * GROUP_DESC_SIZE + 14, free_inodes as u16);
        }
        Ok(volume)
    }

    fn free_blocks(&self, group: u32) -> u32 {
        u32::from(u16_at(&self.descriptors, group as usize * GROUP_DESC_SIZE + 12))
    }

    fn free_inodes(&self, group: u32) -> u32 {
        u32::from(u16_at(&self.descriptors, group as usize * GROUP_DESC_SIZE + 14))
    }

    fn set_free_blocks(&mut self, group: u32, value: u32) {
        put_u16(&mut self.descriptors, group as usize * GROUP_DESC_SIZE + 12, value as u16);
    }

    fn write_bitmap(&self, dev: &mut dyn BlockDevice, g: Geometry, group: u32) -> Result<()> {
        let block = g.block_size.bytes() as usize;
        let at = group as usize * block;
        dev.write(g.block_lba(g.block_bitmap_block(group)), &self.block_bitmaps[at..at + block])?;
        Ok(())
    }

    /// Счётчики суперблока из дескрипторов и запись: копии суперблока и
    /// дескрипторов в группах `from..`, затем дескрипторы группы 0 и
    /// основной суперблок — последним.
    fn write_metadata(&mut self, dev: &mut dyn BlockDevice, g: Geometry, from: u32) -> Result<()> {
        let free_blocks: u32 = (0..g.groups).map(|group| self.free_blocks(group)).sum();
        let free_inodes: u32 = (0..g.groups).map(|group| self.free_inodes(group)).sum();
        put_u32(&mut self.superblock, 0, g.inodes());
        put_u32(&mut self.superblock, 4, g.blocks);
        put_u32(&mut self.superblock, 12, free_blocks);
        put_u32(&mut self.superblock, 16, free_inodes);
        let block = g.block_size.bytes() as usize;
        let mut table = try_zeroed(g.group_desc_blocks as usize * block)?;
        let used = g.groups as usize * GROUP_DESC_SIZE;
        table[..used].copy_from_slice(&self.descriptors[..used]);
        let mut order: Vec<u32> = (from.max(1)..g.groups).collect();
        order.push(0);
        for group in order {
            let first = g.group_first_block(group);
            let mut buf = try_zeroed(block)?;
            dev.read(g.block_lba(first), &mut buf)?;
            let within = if group == 0 && g.block_size != BlockSize::B1024 { SUPERBLOCK_OFFSET as usize } else { 0 };
            if group == 0 {
                // Дескрипторы основной копии — раньше её суперблока.
                for (index, chunk) in table.chunks(block).enumerate() {
                    dev.write(g.block_lba(first + 1 + index as u32), chunk)?;
                }
                dev.flush()?;
            }
            let mut sb = self.superblock.clone();
            put_u16(&mut sb, 90, group as u16);
            buf[within..within + SUPERBLOCK_SIZE].copy_from_slice(&sb);
            dev.write(g.block_lba(first), &buf)?;
            if group != 0 {
                for (index, chunk) in table.chunks(block).enumerate() {
                    dev.write(g.block_lba(first + 1 + index as u32), chunk)?;
                }
            }
        }
        Ok(())
    }

    fn grow(&mut self, dev: &mut dyn BlockDevice, new: Geometry) -> Result<()> {
        let old = self.geometry;
        let block = new.block_size.bytes() as usize;
        self.descriptors.resize(new.group_desc_blocks as usize * block, 0);
        self.block_bitmaps.resize(new.groups as usize * block, 0);

        // 1. Новые группы — за прежним концом.
        let zeros = try_zeroed(block)?;
        let mut inode_bitmap = try_zeroed(block)?;
        for index in new.inodes_per_group..new.blocks_per_group {
            inode_bitmap[(index / 8) as usize] |= 1 << (index % 8);
        }
        for group in old.groups..new.groups {
            let first = new.group_first_block(group);
            for at in 0..new.group_overhead_blocks(group) {
                dev.write(new.block_lba(first + at), &zeros)?;
            }
            let in_group = new.blocks_in_group(group);
            let overhead = new.group_overhead_blocks(group);
            for index in 0..overhead {
                set_bit(&mut self.block_bitmaps, block, group, index);
            }
            for index in in_group..new.blocks_per_group {
                set_bit(&mut self.block_bitmaps, block, group, index);
            }
            self.write_bitmap(dev, new, group)?;
            dev.write(new.block_lba(new.inode_bitmap_block(group)), &inode_bitmap)?;
            let at = group as usize * GROUP_DESC_SIZE;
            put_u32(&mut self.descriptors, at, new.block_bitmap_block(group));
            put_u32(&mut self.descriptors, at + 4, new.inode_bitmap_block(group));
            put_u32(&mut self.descriptors, at + 8, new.inode_table_block(group));
            put_u16(&mut self.descriptors, at + 12, (in_group - overhead) as u16);
            put_u16(&mut self.descriptors, at + 14, new.inodes_per_group as u16);
            put_u16(&mut self.descriptors, at + 16, 0);
        }
        dev.flush()?;

        // 2. Таблица и суперблоки с новыми числами; хвост прежней последней
        // группы пока занят.
        self.geometry = new;
        self.write_metadata(dev, new, old.groups)?;
        dev.flush()?;

        // 3. Хвост прежней последней группы — свободен.
        let tail = old.groups - 1;
        let (was, now) = (old.blocks_in_group(tail), new.blocks_in_group(tail));
        if now > was {
            for index in was..now {
                let byte = (tail as usize) * block + (index / 8) as usize;
                self.block_bitmaps[byte] &= !(1 << (index % 8));
            }
            self.write_bitmap(dev, new, tail)?;
            dev.flush()?;
            let free = self.free_blocks(tail) + (now - was);
            self.set_free_blocks(tail, free);
            self.write_metadata(dev, new, 0)?;
            dev.flush()?;
        }
        Ok(())
    }

    fn shrink(&mut self, dev: &mut dyn BlockDevice, new: Geometry) -> Result<()> {
        let old = self.geometry;
        let block = new.block_size.bytes() as usize;
        // Проверка до первой записи: за новым концом ничего не занято.
        for group in new.groups..old.groups {
            let overhead = old.group_overhead_blocks(group);
            if self.free_inodes(group) != old.inodes_per_group
                || self.free_blocks(group) != old.blocks_in_group(group) - overhead
            {
                return Err(Error::NoSpace);
            }
        }
        let tail = new.groups - 1;
        let (was, now) = (old.blocks_in_group(tail), new.blocks_in_group(tail));
        for index in now..was {
            if test_bit(&self.block_bitmaps, block, tail, index) {
                return Err(Error::NoSpace);
            }
        }
        // Хвост новой последней группы — занят (как у форматировщика).
        for index in now..was {
            set_bit(&mut self.block_bitmaps, block, tail, index);
        }
        let free = self.free_blocks(tail) - (was - now);
        self.set_free_blocks(tail, free);
        self.write_bitmap(dev, new, tail)?;
        dev.flush()?;
        self.geometry = new;
        self.descriptors.truncate(new.group_desc_blocks as usize * block);
        let used = new.groups as usize * GROUP_DESC_SIZE;
        self.descriptors[used..].fill(0);
        self.write_metadata(dev, new, new.groups)?;
        dev.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ext2, FormatOptions, Fix, check, format};
    use disk::MemDisk;

    const MIB: u64 = 1024 * 1024;

    fn options() -> FormatOptions<'static> {
        FormatOptions { label: "DATA", uuid: [5; 16], time: 1_789_000_000 }
    }

    fn assert_clean(disk: &mut MemDisk) {
        let report = check(disk, 0, Fix::Nothing).expect("проверка");
        assert!(report.problems.is_empty(), "{:?}", report.problems);
    }

    fn with_file(mib: u64, part_mib: u64) -> (MemDisk, Vec<u8>) {
        let mut disk = MemDisk::new(mib * MIB / 512).unwrap();
        let mut editor = format(&mut disk, 0, part_mib * MIB / 512, &options()).unwrap();
        let data: Vec<u8> = (0..3 * MIB as usize).map(|at| (at * 31 % 251) as u8).collect();
        editor.write_file_path(&mut disk, "/keep.bin", &data, 0o644, 0, 0).unwrap();
        editor.mark_clean(&mut disk).unwrap();
        (disk, data)
    }

    fn read_back(disk: &mut MemDisk) -> Vec<u8> {
        let fs = Ext2::mount(disk, 0).unwrap();
        let inode = fs.resolve(disk, "/keep.bin").unwrap();
        fs.read_file(disk, &inode).unwrap()
    }

    #[test]
    fn grows_and_shrinks_within_the_descriptor_table() {
        let (mut disk, data) = with_file(512, 200);
        let (min, max) = limits(&mut disk, 0).unwrap();
        assert!(min < 200 * MIB && max >= 512 * MIB, "{min} {max}");
        let grown = resize(&mut disk, 0, 500 * MIB / 512).unwrap();
        assert!(grown.volume_bytes() > 450 * MIB);
        assert_clean(&mut disk);
        assert_eq!(read_back(&mut disk), data);
        let shrunk = resize(&mut disk, 0, 150 * MIB / 512).unwrap();
        assert!(shrunk.volume_bytes() <= 150 * MIB);
        assert_clean(&mut disk);
        assert_eq!(read_back(&mut disk), data);
        set_label(&mut disk, 0, "NEW").unwrap();
        assert_eq!(Ext2::label(&mut disk, 0).unwrap(), "NEW");
        assert_clean(&mut disk);
    }

    #[test]
    fn a_shrink_over_data_is_refused_without_a_write() {
        let (mut disk, data) = with_file(256, 256);
        let before = disk.as_bytes().to_vec();
        // Файл лежит в начале; оставим места меньше, чем занято служебными.
        assert!(resize(&mut disk, 0, 2 * MIB / 512).is_err());
        assert_eq!(disk.as_bytes(), &before[..]);
        assert_eq!(read_back(&mut disk), data);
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
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
            self.inner.read(lba, buf)
        }
        fn write(&mut self, lba: u64, buf: &[u8]) -> disk::Result<()> {
            self.writes += 1;
            if self.writes > self.cut {
                return Err(disk::Error::Io);
            }
            self.inner.write(lba, buf)
        }
        fn flush(&mut self) -> disk::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_power_cut_during_a_resize_keeps_the_file() {
        let (base, data) = with_file(400, 200);
        let pristine = base.into_vec();
        for target in [400u64, 140] {
            let total = {
                let mut dev = PowerCut { inner: MemDisk::from_vec(pristine.clone()).unwrap(), writes: 0, cut: usize::MAX };
                resize(&mut dev, 0, target * MIB / 512).unwrap();
                dev.writes
            };
            let step = (total / 40).max(1);
            let mut cut = 0;
            while cut <= total {
                let mut dev = PowerCut { inner: MemDisk::from_vec(pristine.clone()).unwrap(), writes: 0, cut };
                let _ = resize(&mut dev, 0, target * MIB / 512);
                let mut disk = dev.inner;
                assert_eq!(read_back(&mut disk), data, "обрыв после {cut} из {total} ({target} МиБ)");
                // Счётчики могут разойтись с картами (место, не данные) — это
                // чинит проверка; повреждения структуры быть не должно.
                let report = check(&mut disk, 0, Fix::Safe).expect("проверка");
                let _ = report;
                assert_clean(&mut disk);
                cut += step;
            }
        }
    }
}
