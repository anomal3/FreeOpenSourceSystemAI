//! Запись на NTFS: кластеры, записи MFT, файлы и каталоги.
//!
//! Каждая операция — по месту и сразу на носитель (съёмный диск выдёргивают
//! без спроса). Порядок внутри операции — «сначала выделить, потом
//! сослаться»: кластеры и запись MFT помечаются занятыми до того, как на них
//! появится ссылка, а освобождаются после того, как ссылка снята. Оборвётся
//! посередине — останутся занятые, но ничьи кластеры (их найдёт `chkdsk`),
//! а не ссылка на чужие данные. Флаг «грязный» в `$Volume` на это время
//! говорит Windows, что том надо проверить.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

use super::index::{self, I30, replace_attr, set_resident_value};
use super::record::{self, Rec, align8, put16, put32, put64, u16_at, u32_at, u64_at};
use super::runs::{self, Run};
use super::{
    Data, Error, FILE_ARCHIVE, FILE_COMPRESSED, FILE_ENCRYPTED, FILE_I30_INDEX, MFT_EXTEND, MFT_FIRST_USER,
    MFT_LOGFILE, MFT_MFT, MFT_ROOT, MFT_VOLUME, NS_DOS, NS_POSIX, NS_WIN32, Node, Result, VOLUME_IS_DIRTY, Volume,
    unix_to_ntfs,
};
use crate::BlockDevice;

/// Сколько места в записи MFT оставлять под будущие имена (переименование
/// в длинное, жёсткая ссылка), когда решаем, держать ли данные в записи.
const NAME_RESERVE: usize = 600;
/// На сколько записей растёт MFT за раз.
const MFT_GROW_RECORDS: u64 = 64;

const MASK: u64 = 0x0000_FFFF_FFFF_FFFF;

/// Проверить имя и перевести в UTF-16.
pub(crate) fn check_name(name: &str) -> Result<Vec<u16>> {
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.is_empty() || units.len() > 255 || name == "." || name == ".." {
        return Err(Error::BadName);
    }
    if name.chars().any(|c| (c as u32) < 0x20 || "\"*/:<>?\\|".contains(c)) {
        return Err(Error::BadName);
    }
    // Windows не умеет имён с точкой или пробелом в конце.
    if name.ends_with(' ') || name.ends_with('.') {
        return Err(Error::BadName);
    }
    Ok(units)
}

/// Значение `$FILE_NAME`.
#[allow(clippy::too_many_arguments)]
fn file_name_value(parent: u64, name: &[u16], times: [u64; 4], alloc: u64, size: u64, attributes: u32, namespace: u8) -> Vec<u8> {
    let mut v = vec![0u8; 0x42 + name.len() * 2];
    put64(&mut v, 0, parent);
    put64(&mut v, 0x08, times[0]);
    put64(&mut v, 0x10, times[1]);
    put64(&mut v, 0x18, times[2]);
    put64(&mut v, 0x20, times[3]);
    put64(&mut v, 0x28, alloc);
    put64(&mut v, 0x30, size);
    put32(&mut v, 0x38, attributes);
    v[0x40] = name.len() as u8;
    v[0x41] = namespace;
    for (i, u) in name.iter().enumerate() {
        put16(&mut v, 0x42 + 2 * i, *u);
    }
    v
}

/// Запись индекса `$I30` для имени.
fn i30_entry(reference: u64, key: &[u8]) -> Vec<u8> {
    let len = align8(0x10 + key.len());
    let mut e = vec![0u8; len];
    put64(&mut e, 0, reference);
    put16(&mut e, 8, len as u16);
    put16(&mut e, 0x0A, key.len() as u16);
    e[0x10..0x10 + key.len()].copy_from_slice(key);
    e
}

/// Значение `$STANDARD_INFORMATION` (NTFS 3.x, 72 байта).
fn standard_information(now: u64, attributes: u32, security: u32) -> Vec<u8> {
    let mut v = vec![0u8; 72];
    for at in [0x00, 0x08, 0x10, 0x18] {
        put64(&mut v, at, now);
    }
    put32(&mut v, 0x20, attributes);
    put32(&mut v, 0x34, security);
    v
}

impl<D: BlockDevice> Volume<D> {
    // ------------------------------------------------------- журнал и флаги

    /// Перед первой записью: сбросить журнал и пометить том грязным.
    fn begin(&mut self) -> Result<()> {
        if self.read_only.is_some() {
            return Err(Error::ReadOnly);
        }
        if self.began {
            return Ok(());
        }
        if !self.log_reset {
            self.reset_log()?;
            self.log_reset = true;
        }
        self.set_volume_dirty(true)?;
        self.dev.flush()?;
        self.began = true;
        Ok(())
    }

    /// Журнал — «пустой» (весь `0xFF`): Windows заведёт его заново и ничего
    /// не станет повторять поверх наших записей.
    fn reset_log(&mut self) -> Result<()> {
        let rec = self.read_record(MFT_LOGFILE)?;
        let Some(Data::NonResident { runs, nr, .. }) = self.gather(&rec, record::AT_DATA, &[])? else {
            return Err(Error::Corrupt);
        };
        let ones = vec![0xFFu8; super::CHUNK];
        let mut at = 0u64;
        while at < nr.size {
            let take = (nr.size - at).min(super::CHUNK as u64) as usize;
            self.write_runs(&runs, at, &ones[..take])?;
            at += take as u64;
        }
        Ok(())
    }

    fn set_volume_dirty(&mut self, dirty: bool) -> Result<()> {
        let mut rec = self.read_record(MFT_VOLUME)?;
        let attr = rec.find(record::AT_VOLUME_INFORMATION, &[])?.ok_or(Error::Corrupt)?;
        if attr.non_resident {
            return Err(Error::Corrupt);
        }
        let mut value = attr.value(&rec.buf).to_vec();
        if value.len() < 12 {
            return Err(Error::Corrupt);
        }
        let flags = u16_at(&value, 0x0A);
        let flags = if dirty { flags | VOLUME_IS_DIRTY } else { flags & !VOLUME_IS_DIRTY };
        put16(&mut value, 0x0A, flags);
        set_resident_value(&mut rec, &attr, &value)?;
        self.write_record(&rec)
    }

    /// Снять пометку «грязный» и сбросить кэш носителя (извлечение, пауза
    /// в записи, выключение).
    pub fn clean(&mut self) -> Result<()> {
        if self.began {
            self.set_volume_dirty(false)?;
            self.began = false;
        }
        self.dev.flush()?;
        Ok(())
    }

    /// Закрыть том (то же, что [`Volume::clean`]).
    pub fn close(&mut self) -> Result<()> {
        self.clean()
    }

    /// Сбросить кэш носителя.
    pub fn flush(&mut self) -> Result<()> {
        self.dev.flush()?;
        Ok(())
    }

    // ------------------------------------------------------------ кластеры

    /// Пометить кластеры занятыми или свободными (на диске сразу).
    fn set_bits(&mut self, lcn: u64, len: u64, used: bool) -> Result<()> {
        if lcn.checked_add(len).is_none_or(|end| end > self.clusters) {
            return Err(Error::Corrupt);
        }
        let mut changed = 0u64;
        let mut first_byte = u64::MAX;
        let mut last_byte = 0u64;
        for c in lcn..lcn + len {
            let byte = c / 8;
            let chunk = byte / super::BITMAP_CHUNK as u64;
            let at = (byte % super::BITMAP_CHUNK as u64) as usize;
            let bytes = self.bitmap_chunk(chunk)?;
            let mask = 1u8 << (c % 8);
            let was = bytes[at] & mask != 0;
            if was != used {
                if used {
                    bytes[at] |= mask;
                } else {
                    bytes[at] &= !mask;
                }
                changed += 1;
            }
            first_byte = first_byte.min(byte);
            last_byte = last_byte.max(byte);
            // Пишем кусками по куску кэша.
            let chunk_end = (chunk + 1) * super::BITMAP_CHUNK as u64 * 8;
            if c + 1 == lcn + len || c + 1 == chunk_end {
                self.write_bitmap_bytes(first_byte, last_byte)?;
                first_byte = u64::MAX;
                last_byte = 0;
            }
        }
        if used {
            self.free = self.free.saturating_sub(changed);
        } else {
            self.free += changed;
        }
        Ok(())
    }

    fn write_bitmap_bytes(&mut self, first: u64, last: u64) -> Result<()> {
        let chunk = first / super::BITMAP_CHUNK as u64;
        let from = (first % super::BITMAP_CHUNK as u64) as usize;
        let to = (last - chunk * super::BITMAP_CHUNK as u64) as usize + 1;
        let bytes = self.bitmap_chunk(chunk)?[from..to].to_vec();
        let runs = core::mem::take(&mut self.bitmap_runs);
        let result = self.write_runs(&runs, first, &bytes);
        self.bitmap_runs = runs;
        result
    }

    /// Выделить `count` кластеров (с `hint`, по кругу), отрезками с
    /// кластера файла `start_vcn`.
    pub(crate) fn alloc_clusters(&mut self, count: u64, hint: u64, start_vcn: u64) -> Result<Vec<Run>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if count > self.free {
            return Err(Error::NoSpace);
        }
        let mut out: Vec<Run> = Vec::new();
        let mut got = 0u64;
        let total = self.clusters;
        let start = if hint < total { hint } else { 0 };
        let mut lcn = start;
        let mut scanned = 0u64;
        while got < count && scanned < total {
            // Целый занятый байт — пропустить разом.
            if lcn % 8 == 0 && lcn + 8 <= total {
                let byte = lcn / 8;
                let chunk = byte / super::BITMAP_CHUNK as u64;
                let at = (byte % super::BITMAP_CHUNK as u64) as usize;
                if self.bitmap_chunk(chunk)?[at] == 0xFF {
                    lcn += 8;
                    scanned += 8;
                    if lcn >= total {
                        lcn = 0;
                    }
                    continue;
                }
            }
            if !self.cluster_used(lcn)? {
                match out.last_mut() {
                    Some(run) if run.lcn.is_some_and(|l| l + run.len == lcn) => run.len += 1,
                    _ => out.push(Run { vcn: start_vcn + got, len: 1, lcn: Some(lcn) }),
                }
                got += 1;
            }
            lcn += 1;
            scanned += 1;
            if lcn >= total {
                lcn = 0;
            }
        }
        if got < count {
            return Err(Error::NoSpace);
        }
        for run in &out {
            if let Some(l) = run.lcn {
                self.set_bits(l, run.len, true)?;
            }
        }
        if let Some(last) = out.last() {
            self.hint = last.lcn.map_or(0, |l| l + last.len);
        }
        Ok(out)
    }

    /// Освободить кластеры отрезков (дырки пропускаются).
    pub(crate) fn free_runs(&mut self, runs: &[Run]) -> Result<()> {
        for run in runs {
            if let Some(lcn) = run.lcn {
                self.set_bits(lcn, run.len, false)?;
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------- записи MFT

    fn mft_bit(&self, number: u64) -> bool {
        self.mft_bitmap.get((number / 8) as usize).is_none_or(|b| b >> (number % 8) & 1 != 0)
    }

    /// Поставить или снять бит записи в битовой карте MFT (на диске сразу).
    fn set_mft_bit(&mut self, number: u64, used: bool) -> Result<()> {
        let byte = (number / 8) as usize;
        if byte >= self.mft_bitmap.len() {
            return Err(Error::Corrupt);
        }
        if used {
            self.mft_bitmap[byte] |= 1 << (number % 8);
        } else {
            self.mft_bitmap[byte] &= !(1 << (number % 8));
        }
        let value = self.mft_bitmap[byte];
        let mut rec = self.read_record(MFT_MFT)?;
        let attr = rec.find(record::AT_BITMAP, &[])?.ok_or(Error::Corrupt)?;
        if attr.non_resident {
            let runs = runs::decode(record::runs_bytes(&rec.buf, &attr), 0)?;
            self.write_runs(&runs, byte as u64, &[value])
        } else {
            let (at, len) = attr.value_range(&rec.buf);
            if byte >= len {
                return Err(Error::Corrupt);
            }
            rec.buf[at + byte] = value;
            self.write_record(&rec)
        }
    }

    /// Свободная запись MFT: номер и номер последовательности для неё.
    fn alloc_record(&mut self) -> Result<(u64, u16)> {
        for attempt in 0..2 {
            let total = self.mft_records();
            for number in MFT_FIRST_USER..total {
                if self.mft_bit(number) {
                    continue;
                }
                let raw = self.read_record_raw(number)?;
                let mut sequence = 1u16;
                if &raw[0..4] == b"FILE" {
                    let mut buf = raw.clone();
                    if record::unfix(&mut buf).is_ok() {
                        if u16_at(&buf, 0x16) & record::FLAG_IN_USE != 0 {
                            // Бит свободен, а запись занята: не трогать.
                            continue;
                        }
                        sequence = u16_at(&buf, 0x10).max(1);
                    }
                }
                self.set_mft_bit(number, true)?;
                return Ok((number, sequence));
            }
            if attempt == 0 {
                self.extend_mft()?;
            }
        }
        Err(Error::NoSpace)
    }

    /// Вырастить MFT на [`MFT_GROW_RECORDS`] записей.
    fn extend_mft(&mut self) -> Result<()> {
        let mut rec = self.read_record(MFT_MFT)?;
        if rec.find(record::AT_ATTRIBUTE_LIST, &[])?.is_some() {
            return Err(Error::NoSpace);
        }
        let attr = rec.find(record::AT_DATA, &[])?.ok_or(Error::Corrupt)?;
        let mut nr = record::non_resident(&rec.buf, &attr);
        let mut runs_now = runs::decode(record::runs_bytes(&rec.buf, &attr), 0)?;
        let rs = self.record_size as u64;
        let cluster = self.cluster_size();
        let old_records = nr.size / rs;
        let add_bytes = (MFT_GROW_RECORDS * rs).div_ceil(cluster) * cluster;
        let end_vcn = runs::end(&runs_now);
        // Свободное место в уже выделенном хвосте — сначала оно.
        let need_bytes = (nr.size + add_bytes).saturating_sub(end_vcn << self.cluster_shift);
        let need = need_bytes.div_ceil(cluster);
        let hint = runs_now.iter().rev().find_map(|r| r.lcn.map(|l| l + r.len)).unwrap_or(0);
        let fresh = self.alloc_clusters(need, hint, end_vcn)?;
        runs_now.extend_from_slice(&fresh);
        runs::normalize(&mut runs_now);
        let total = runs::end(&runs_now);
        nr.alloc = total << self.cluster_shift;
        nr.size = (nr.size + add_bytes).min(nr.alloc) / rs * rs;
        nr.init = nr.size;
        nr.last_vcn = total - 1;
        let bytes = record::build_non_resident(record::AT_DATA, &[], attr.flags, &nr, &runs::encode(&runs_now));
        if let Err(err) = replace_attr(&mut rec, &attr, bytes) {
            self.free_runs(&fresh)?;
            return Err(if err == Error::RecordFull { Error::NoSpace } else { err });
        }
        let new_records = nr.size / rs;
        // Битовая карта MFT: по биту на запись, размер кратен 8 байтам.
        let want = align8(new_records.div_ceil(8) as usize);
        let battr = rec.find(record::AT_BITMAP, &[])?.ok_or(Error::Corrupt)?;
        if battr.non_resident {
            let mut bnr = record::non_resident(&rec.buf, &battr);
            let mut bruns = runs::decode(record::runs_bytes(&rec.buf, &battr), 0)?;
            if want as u64 > bnr.size {
                if want as u64 > bnr.alloc {
                    let add = (want as u64 - bnr.alloc).div_ceil(cluster);
                    let end = runs::end(&bruns);
                    let hint = bruns.iter().rev().find_map(|r| r.lcn.map(|l| l + r.len)).unwrap_or(0);
                    let more = self.alloc_clusters(add, hint, end)?;
                    bruns.extend_from_slice(&more);
                    runs::normalize(&mut bruns);
                    bnr.alloc = runs::end(&bruns) << self.cluster_shift;
                    bnr.last_vcn = runs::end(&bruns) - 1;
                }
                let old = bnr.size;
                bnr.size = want as u64;
                bnr.init = want as u64;
                self.write_runs(&bruns, old, &vec![0u8; (want as u64 - old) as usize])?;
                let bytes = record::build_non_resident(record::AT_BITMAP, &[], battr.flags, &bnr, &runs::encode(&bruns));
                replace_attr(&mut rec, &battr, bytes)?;
            }
        } else {
            let mut value = battr.value(&rec.buf).to_vec();
            if value.len() < want {
                value.resize(want, 0);
                set_resident_value(&mut rec, &battr, &value)?;
            }
        }
        // Новые записи — пустые и свободные.
        self.mft_runs = runs_now;
        self.mft_size = nr.size;
        for number in old_records..new_records {
            let mut blank = Rec { number, buf: record::empty_record(self.record_size, number, 1, 0) };
            blank.buf[0x16] = 0;
            self.write_record(&blank)?;
        }
        if self.mft_bitmap.len() < want {
            self.mft_bitmap.resize(want, 0);
        }
        self.write_record(&rec)
    }

    /// Освободить запись MFT: снять «занята», следующий номер
    /// последовательности, бит в карте.
    fn release_record(&mut self, mut rec: Rec) -> Result<()> {
        rec.set_flags(rec.flags() & !(record::FLAG_IN_USE | record::FLAG_DIRECTORY));
        let mut sequence = rec.sequence().wrapping_add(1);
        if sequence == 0 {
            sequence = 1;
        }
        put16(&mut rec.buf, 0x10, sequence);
        self.write_record(&rec)?;
        self.set_mft_bit(rec.number, false)
    }

    // ------------------------------------------------------------ помощники

    /// Запись файла для правки: та же (номер последовательности), без
    /// списка атрибутов.
    fn record_for_write(&mut self, node: &Node) -> Result<Rec> {
        self.begin()?;
        let rec = self.read_record(node.record())?;
        if rec.flags() & record::FLAG_IN_USE == 0 || (rec.reference() != node.reference && node.record() != MFT_ROOT) {
            return Err(Error::NotFound);
        }
        if rec.find(record::AT_ATTRIBUTE_LIST, &[])?.is_some() {
            return Err(Error::Unsupported);
        }
        Ok(rec)
    }

    fn si_value(rec: &Rec) -> Result<(record::Attr, Vec<u8>)> {
        let attr = rec.find(record::AT_STANDARD_INFORMATION, &[])?.ok_or(Error::Corrupt)?;
        if attr.non_resident || attr.value(&rec.buf).len() < 0x30 {
            return Err(Error::Corrupt);
        }
        let value = attr.value(&rec.buf).to_vec();
        Ok((attr, value))
    }

    /// Поправить `$STANDARD_INFORMATION` (в памяти).
    fn touch(rec: &mut Rec, modified: Option<u64>, accessed: Option<u64>, changed: Option<u64>, set: u32, clear: u32) -> Result<()> {
        let (attr, mut value) = Self::si_value(rec)?;
        if let Some(t) = modified {
            put64(&mut value, 0x08, t);
        }
        if let Some(t) = changed {
            put64(&mut value, 0x10, t);
        }
        if let Some(t) = accessed {
            put64(&mut value, 0x18, t);
        }
        let attrs = (u32_at(&value, 0x20) | set) & !clear;
        put32(&mut value, 0x20, attrs);
        set_resident_value(rec, &attr, &value)
    }

    /// Обновить время изменения каталога.
    fn touch_dir(&mut self, number: u64, now: u64) -> Result<()> {
        let mut rec = self.read_record(number)?;
        if rec.flags() & record::FLAG_IN_USE == 0 {
            return Ok(());
        }
        let t = unix_to_ntfs(now);
        Self::touch(&mut rec, Some(t), Some(t), Some(t), 0, 0)?;
        self.write_record(&rec)
    }

    /// Размер и выделенное место из `$DATA` (для дублированных сведений).
    fn data_sizes(rec: &Rec) -> Result<(u64, u64)> {
        if rec.flags() & record::FLAG_DIRECTORY != 0 {
            return Ok((0, 0));
        }
        match rec.find(record::AT_DATA, &[])? {
            None => Ok((0, 0)),
            Some(attr) if !attr.non_resident => {
                let len = attr.value(&rec.buf).len() as u64;
                Ok((len, align8(len as usize) as u64))
            }
            Some(attr) => {
                let nr = record::non_resident(&rec.buf, &attr);
                let alloc = if attr.flags & (record::ATTR_COMPRESSED | record::ATTR_SPARSE) != 0 { nr.compressed } else { nr.alloc };
                Ok((nr.size, alloc))
            }
        }
    }

    /// Дублированные сведения (время, размер, атрибуты) в записях `$I30`
    /// всех имён файла.
    fn update_dup(&mut self, rec: &Rec) -> Result<()> {
        let (_, si) = Self::si_value(rec)?;
        let (size, alloc) = Self::data_sizes(rec)?;
        let directory = rec.flags() & record::FLAG_DIRECTORY != 0;
        let mut attrs = u32_at(&si, 0x20);
        if directory {
            attrs |= FILE_I30_INDEX;
        }
        for attr in rec.attrs()? {
            if attr.ty != record::AT_FILE_NAME || attr.non_resident {
                continue;
            }
            let value = attr.value(&rec.buf).to_vec();
            if value.len() < 0x42 {
                continue;
            }
            let parent = u64_at(&value, 0) & MASK;
            let name = index::key_name(&value);
            let namespace = value[0x41];
            let found = self.find_names(parent, &name, super::collate_names)?;
            let Some(mut entry) = found
                .into_iter()
                .find(|e| u64_at(e, 0) == rec.reference() && index::entry_key(e).get(0x41) == Some(&namespace))
            else {
                continue;
            };
            let key_at = 0x10;
            put64(&mut entry, key_at + 0x08, u64_at(&si, 0x00));
            put64(&mut entry, key_at + 0x10, u64_at(&si, 0x08));
            put64(&mut entry, key_at + 0x18, u64_at(&si, 0x10));
            put64(&mut entry, key_at + 0x20, u64_at(&si, 0x18));
            put64(&mut entry, key_at + 0x28, alloc);
            put64(&mut entry, key_at + 0x30, size);
            put32(&mut entry, key_at + 0x38, attrs);
            self.index_replace(parent, &I30, entry)?;
        }
        Ok(())
    }

    /// Ссылка (с номером последовательности) на каталог.
    fn dir_reference(&mut self, dir: &Node) -> Result<(Rec, u64)> {
        let rec = self.read_record(dir.record())?;
        if rec.flags() & record::FLAG_IN_USE == 0 || rec.flags() & record::FLAG_DIRECTORY == 0 {
            return Err(Error::NotDir);
        }
        if rec.find(record::AT_ATTRIBUTE_LIST, &[])?.is_some() {
            return Err(Error::Unsupported);
        }
        let reference = rec.reference();
        Ok((rec, reference))
    }

    /// Права нового файла: как у соседа того же рода (его права Windows
    /// унаследовала от этого каталога), иначе — как у каталога; у корня без
    /// `security_id` — копия его дескриптора.
    fn pick_security(&mut self, parent: &Rec, directory: bool) -> Result<(u32, Option<Vec<u8>>)> {
        if let Some(&id) = self.security_cache.get(&(parent.number, directory)) {
            return Ok((id, None));
        }
        let entries = self.index_entries(parent.number, &I30).unwrap_or_default();
        for entry in entries.iter().take(256) {
            let key = index::entry_key(entry);
            if key.len() < 0x42 {
                continue;
            }
            let number = u64_at(entry, 0) & MASK;
            let is_dir = u32_at(key, 0x38) & FILE_I30_INDEX != 0;
            if is_dir != directory || number < MFT_FIRST_USER || number == parent.number {
                continue;
            }
            let Ok(sibling) = self.read_record(number) else {
                continue;
            };
            if let Ok((_, si)) = Self::si_value(&sibling) {
                if si.len() >= 0x38 && u32_at(&si, 0x34) != 0 {
                    let id = u32_at(&si, 0x34);
                    self.security_cache.insert((parent.number, directory), id);
                    return Ok((id, None));
                }
            }
        }
        if let Ok((_, si)) = Self::si_value(parent) {
            if si.len() >= 0x38 && u32_at(&si, 0x34) != 0 {
                return Ok((u32_at(&si, 0x34), None));
            }
        }
        if let Some(sd) = parent.find(record::AT_SECURITY_DESCRIPTOR, &[])? {
            if !sd.non_resident {
                return Ok((0, Some(sd.value(&parent.buf).to_vec())));
            }
        }
        Ok((0, None))
    }

    // ------------------------------------------------------------- создание

    /// Создать файл или каталог `name` в каталоге `dir`.
    pub fn create(&mut self, dir: &Node, name: &str, directory: bool, now: u64) -> Result<Node> {
        let units = check_name(name)?;
        self.begin()?;
        let (parent, parent_ref) = self.dir_reference(dir)?;
        if self.find_name(dir.record(), &units)?.is_some() {
            return Err(Error::Exists);
        }
        let (security, descriptor) = self.pick_security(&parent, directory)?;
        let (number, sequence) = self.alloc_record()?;
        let t = unix_to_ntfs(now);
        let flags = record::FLAG_IN_USE | if directory { record::FLAG_DIRECTORY } else { 0 };
        let mut rec = Rec { number, buf: record::empty_record(self.record_size, number, sequence, flags) };
        rec.set_links(1);
        let si_attrs = if directory { 0 } else { FILE_ARCHIVE };
        let fn_attrs = if directory { FILE_I30_INDEX } else { FILE_ARCHIVE };
        let fname = file_name_value(parent_ref, &units, [t; 4], 0, 0, fn_attrs, NS_POSIX);
        let build = (|| -> Result<()> {
            rec.insert(record::build_resident(record::AT_STANDARD_INFORMATION, &[], &standard_information(t, si_attrs, security), false))?;
            rec.insert(record::build_resident(record::AT_FILE_NAME, &[], &fname, true))?;
            if let Some(sd) = &descriptor {
                rec.insert(record::build_resident(record::AT_SECURITY_DESCRIPTOR, &[], sd, false))?;
            }
            if directory {
                let block = self.index_block as u64;
                let cluster = self.cluster_size();
                let per = if block >= cluster { block / cluster } else { block / 512 };
                let mut root = vec![0u8; 0x30];
                put32(&mut root, 0, record::AT_FILE_NAME);
                put32(&mut root, 4, index::COLLATION_FILE_NAME);
                put32(&mut root, 8, block as u32);
                root[0x0C] = per as u8;
                put32(&mut root, 0x10, 0x10);
                put32(&mut root, 0x14, 0x20);
                put32(&mut root, 0x18, 0x20);
                put16(&mut root, 0x20 + 8, 0x10);
                put16(&mut root, 0x20 + 0x0C, 0x02);
                rec.insert(record::build_resident(record::AT_INDEX_ROOT, &I30, &root, false))?;
            } else {
                rec.insert(record::build_resident(record::AT_DATA, &[], &[], false))?;
            }
            Ok(())
        })();
        let reference = number | (u64::from(sequence) << 48);
        let result = build.and_then(|()| self.write_record(&rec)).and_then(|()| {
            self.index_insert(dir.record(), &I30, i30_entry(reference, &fname))
        });
        if let Err(err) = result {
            let _ = self.release_record(rec);
            return Err(err);
        }
        self.touch_dir(dir.record(), now)?;
        Ok(Node {
            name: String::from(name),
            reference,
            parent: dir.record(),
            directory,
            size: 0,
            attributes: si_attrs | if directory { super::FILE_DIRECTORY } else { 0 },
            created: now,
            modified: now,
            accessed: now,
        })
    }

    // ------------------------------------------------------------- удаление

    /// Найти имя для правки: запись индекса, ссылка, запись MFT.
    fn entry_for_write(&mut self, dir: &Node, name: &str) -> Result<(Vec<u8>, Rec)> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let entry = self.find_name(dir.record(), &units)?.ok_or(Error::NotFound)?;
        let reference = u64_at(&entry, 0);
        let number = reference & MASK;
        if dir.record() == MFT_ROOT && number < MFT_FIRST_USER {
            return Err(Error::ReadOnly);
        }
        let rec = self.read_record(number)?;
        if rec.reference() != reference || rec.flags() & record::FLAG_IN_USE == 0 {
            return Err(Error::Corrupt);
        }
        Ok((entry, rec))
    }

    /// Ключи `$I30` (и атрибуты `$FILE_NAME`) имени `entry` в каталоге
    /// `dir`: само имя и, если это имя Win32, его короткая пара DOS.
    fn names_of(rec: &Rec, dir: u64, entry: &[u8]) -> Result<Vec<Vec<u8>>> {
        let key = index::entry_key(entry).to_vec();
        let mut keys = vec![key.clone()];
        if key.get(0x41) == Some(&NS_WIN32) {
            for attr in rec.attrs()? {
                if attr.ty == record::AT_FILE_NAME && !attr.non_resident {
                    let value = attr.value(&rec.buf);
                    if value.len() >= 0x42 && value[0x41] == NS_DOS && u64_at(value, 0) & MASK == dir {
                        keys.push(value.to_vec());
                    }
                }
            }
        }
        Ok(keys)
    }

    /// Убрать из записи атрибуты `$FILE_NAME` с этими именами в каталоге `dir`.
    fn drop_names(rec: &mut Rec, dir: u64, keys: &[Vec<u8>]) -> Result<()> {
        for key in keys {
            let name = index::key_name(key);
            let namespace = key.get(0x41).copied();
            let found = rec.attrs()?.into_iter().find(|a| {
                a.ty == record::AT_FILE_NAME && !a.non_resident && {
                    let v = a.value(&rec.buf);
                    v.len() >= 0x42 && u64_at(v, 0) & MASK == dir && index::key_name(v) == name && v.get(0x41).copied() == namespace
                }
            });
            if let Some(attr) = found {
                rec.remove(&attr);
            }
        }
        Ok(())
    }

    /// Удалить файл (`directory = false`) или пустой каталог.
    pub fn remove(&mut self, dir: &Node, name: &str, directory: bool, now: u64) -> Result<()> {
        self.begin()?;
        let (entry, rec) = self.entry_for_write(dir, name)?;
        let is_dir = rec.flags() & record::FLAG_DIRECTORY != 0;
        match (directory, is_dir) {
            (true, false) => return Err(Error::NotDir),
            (false, true) => return Err(Error::IsDir),
            _ => {}
        }
        if is_dir && !self.index_is_empty(rec.number, &I30)? {
            return Err(Error::NotEmpty);
        }
        let has_list = rec.find(record::AT_ATTRIBUTE_LIST, &[])?.is_some();
        let links = rec.links();
        if has_list && links > 1 {
            return Err(Error::Unsupported);
        }
        let keys = Self::names_of(&rec, dir.record(), &entry)?;
        for key in &keys {
            self.index_remove(dir.record(), &I30, key)?;
        }
        if links <= 1 {
            self.free_file(rec)?;
        } else {
            let mut rec = rec;
            Self::drop_names(&mut rec, dir.record(), &keys)?;
            rec.set_links(links - 1);
            self.write_record(&rec)?;
            self.update_dup(&rec)?;
        }
        self.security_cache.clear();
        self.touch_dir(dir.record(), now)
    }

    /// Освободить всё, что принадлежит файлу: кластеры, записи-продолжения,
    /// записи в `$Extend\$ObjId` и `$Extend\$Reparse`, саму запись.
    fn free_file(&mut self, rec: Rec) -> Result<()> {
        let mut records = vec![rec.clone()];
        if let Some(list) = rec.find(record::AT_ATTRIBUTE_LIST, &[])? {
            for entry in self.attribute_list(&rec, &list)? {
                let number = entry.reference & MASK;
                if number != rec.number && !records.iter().any(|r| r.number == number) {
                    let ext = self.read_record(number)?;
                    if ext.base() == rec.number {
                        records.push(ext);
                    }
                }
            }
        }
        let reference = rec.reference();
        for holder in &records {
            for attr in holder.attrs()? {
                if attr.non_resident {
                    let nr = record::non_resident(&holder.buf, &attr);
                    let runs = runs::decode(record::runs_bytes(&holder.buf, &attr), nr.start_vcn)?;
                    self.free_runs(&runs)?;
                }
                if attr.ty == record::AT_REPARSE_POINT && !attr.non_resident {
                    let value = attr.value(&holder.buf);
                    if value.len() >= 4 {
                        let mut key = vec![0u8; 12];
                        key[..4].copy_from_slice(&value[..4]);
                        put64(&mut key, 4, reference);
                        self.extend_index_remove("$Reparse", &[0x24, 0x52], &key)?;
                    }
                }
                if attr.ty == record::AT_OBJECT_ID && !attr.non_resident {
                    let value = attr.value(&holder.buf);
                    if value.len() >= 16 {
                        self.extend_index_remove("$ObjId", &[0x24, 0x4F], &value[..16])?;
                    }
                }
            }
        }
        for holder in records.into_iter().rev() {
            self.release_record(holder)?;
        }
        Ok(())
    }

    /// Убрать запись из служебного индекса в `$Extend` (если она там есть).
    fn extend_index_remove(&mut self, file: &str, index_name: &[u16], key: &[u8]) -> Result<()> {
        let units: Vec<u16> = file.encode_utf16().collect();
        let Some(entry) = self.find_name(MFT_EXTEND, &units)? else {
            return Ok(());
        };
        let number = u64_at(&entry, 0) & MASK;
        match self.index_remove(number, index_name, key) {
            Ok(()) | Err(Error::NotFound) => Ok(()),
            Err(err) => Err(err),
        }
    }

    // -------------------------------------------------------- переименование

    /// Переименовать (переместить) `old_name` из `old_dir` в `new_dir` под
    /// именем `new_name`. Файл на месте нового имени заменяется (как
    /// `rename(2)`), пустой каталог — тоже.
    pub fn rename(&mut self, old_dir: &Node, old_name: &str, new_dir: &Node, new_name: &str, now: u64) -> Result<()> {
        let units = check_name(new_name)?;
        self.begin()?;
        let (entry, rec) = self.entry_for_write(old_dir, old_name)?;
        if rec.find(record::AT_ATTRIBUTE_LIST, &[])?.is_some() {
            return Err(Error::Unsupported);
        }
        let reference = rec.reference();
        let is_dir = rec.flags() & record::FLAG_DIRECTORY != 0;
        let (_, new_dir_ref) = self.dir_reference(new_dir)?;
        if let Some(target) = self.find_name(new_dir.record(), &units)? {
            let target_ref = u64_at(&target, 0);
            if target_ref == reference {
                let same_entry = new_dir.record() == old_dir.record()
                    && self.collate_names(&index::key_name(index::entry_key(&target)), &index::key_name(index::entry_key(&entry)))
                        == Ordering::Equal;
                if !same_entry || index::key_name(index::entry_key(&target)) == units {
                    // Другое имя того же файла или то же имя: ничего не делать.
                    return Ok(());
                }
                // Иначе — смена регистра того же имени: идём дальше.
            } else {
                let target_rec = self.read_record(target_ref & MASK)?;
                let target_dir = target_rec.flags() & record::FLAG_DIRECTORY != 0;
                match (is_dir, target_dir) {
                    (true, false) => return Err(Error::NotDir),
                    (false, true) => return Err(Error::IsDir),
                    _ => {}
                }
                let target_name: String =
                    char::decode_utf16(index::key_name(index::entry_key(&target))).map(|c| c.unwrap_or('\u{FFFD}')).collect();
                self.remove(new_dir, &target_name, target_dir, now)?;
            }
        }
        // Каталог нельзя унести в самого себя.
        if is_dir {
            let mut cursor = new_dir.record();
            for _ in 0..1024 {
                if cursor == rec.number {
                    return Err(Error::BadName);
                }
                if cursor == MFT_ROOT {
                    break;
                }
                let r = self.read_record(cursor)?;
                let Some(fname) = r.find(record::AT_FILE_NAME, &[])? else {
                    break;
                };
                cursor = u64_at(fname.value(&r.buf), 0) & MASK;
            }
        }
        let rec = self.read_record(rec.number)?;
        let keys = Self::names_of(&rec, old_dir.record(), &entry)?;
        let old_key = index::entry_key(&entry).to_vec();
        for key in &keys {
            self.index_remove(old_dir.record(), &I30, key)?;
        }
        let mut rec = rec;
        Self::drop_names(&mut rec, old_dir.record(), &keys)?;
        let times = [u64_at(&old_key, 0x08), u64_at(&old_key, 0x10), unix_to_ntfs(now), u64_at(&old_key, 0x20)];
        let fname = file_name_value(
            new_dir_ref,
            &units,
            times,
            u64_at(&old_key, 0x28),
            u64_at(&old_key, 0x30),
            u32_at(&old_key, 0x38),
            NS_POSIX,
        );
        rec.insert(record::build_resident(record::AT_FILE_NAME, &[], &fname, true))?;
        let t = unix_to_ntfs(now);
        Self::touch(&mut rec, None, None, Some(t), 0, 0)?;
        self.write_record(&rec)?;
        self.index_insert(new_dir.record(), &I30, i30_entry(reference, &fname))?;
        self.update_dup(&rec)?;
        self.touch_dir(old_dir.record(), now)?;
        if new_dir.record() != old_dir.record() {
            self.touch_dir(new_dir.record(), now)?;
        }
        self.security_cache.clear();
        Ok(())
    }

    // ------------------------------------------------------- данные файла

    /// `$DATA` файла для записи: проверки шифрования и сжатия.
    fn data_attr(&self, rec: &Rec) -> Result<record::Attr> {
        if rec.flags() & record::FLAG_DIRECTORY != 0 {
            return Err(Error::IsDir);
        }
        if self.si_attributes(rec) & FILE_ENCRYPTED != 0 {
            return Err(Error::Encrypted);
        }
        rec.find(record::AT_DATA, &[])?.ok_or(Error::Corrupt)
    }

    /// Сколько можно держать прямо в записи.
    fn resident_fits(rec: &Rec, attr: &record::Attr, size: u64) -> bool {
        let value_off = usize::from(u16_at(&rec.buf, attr.at + 0x14));
        let room = rec.free() + attr.len;
        size < 4096 && align8(value_off + size as usize) + NAME_RESERVE <= room
    }

    /// Вынести данные из записи в кластеры (места — под `bytes`).
    fn make_non_resident(&mut self, rec: &mut Rec, attr: &record::Attr, bytes: u64) -> Result<()> {
        let old = attr.value(&rec.buf).to_vec();
        let clusters = bytes.max(old.len() as u64).div_ceil(self.cluster_size());
        let fresh = self.alloc_clusters(clusters, self.hint, 0)?;
        if !old.is_empty() {
            let padded = align_up(old.len(), self.cluster_size() as usize);
            let mut buf = vec![0u8; padded.min((clusters * self.cluster_size()) as usize)];
            buf[..old.len()].copy_from_slice(&old);
            if let Err(err) = self.write_runs(&fresh, 0, &buf) {
                self.free_runs(&fresh)?;
                return Err(err);
            }
        }
        let nr = record::NonResident {
            start_vcn: 0,
            last_vcn: clusters.wrapping_sub(1),
            runs_off: 0,
            compression_unit: 0,
            alloc: clusters << self.cluster_shift,
            size: old.len() as u64,
            init: old.len() as u64,
            compressed: 0,
        };
        let bytes = record::build_non_resident(record::AT_DATA, &attr.name, 0, &nr, &runs::encode(&fresh));
        if let Err(err) = replace_attr(rec, attr, bytes) {
            self.free_runs(&fresh)?;
            return Err(err);
        }
        Ok(())
    }

    /// Записать нули в выделенные кластеры `[from, to)` потока.
    fn zero_range(&mut self, runs_now: &[Run], from: u64, to: u64) -> Result<()> {
        let zeros = vec![0u8; super::CHUNK];
        let shift = self.cluster_shift;
        let mut at = from;
        while at < to {
            let (lcn, left) = runs::lookup(runs_now, at >> shift).ok_or(Error::Corrupt)?;
            let within = at & ((1 << shift) - 1);
            let span = ((left << shift) - within).min(to - at).min(super::CHUNK as u64);
            if lcn.is_some() {
                self.write_runs(runs_now, at, &zeros[..span as usize])?;
            }
            at += span;
        }
        Ok(())
    }

    /// Выделить место под `[from, to)` нерезидентного потока: дописать хвост
    /// и закрыть дырки (новые кластеры дырок обнуляются). Вернуть новые
    /// отрезки (для отката).
    fn allocate_range(&mut self, runs_now: &mut Vec<Run>, from: u64, to: u64) -> Result<Vec<Run>> {
        let shift = self.cluster_shift;
        let first = from >> shift;
        let last = to.div_ceil(1 << shift);
        let mut added: Vec<Run> = Vec::new();
        // Дырки внутри.
        let holes: Vec<Run> = runs_now
            .iter()
            .filter(|r| r.lcn.is_none() && r.vcn < last && r.vcn + r.len > first)
            .copied()
            .collect();
        for hole in holes {
            let start = hole.vcn.max(first);
            let end = (hole.vcn + hole.len).min(last);
            let hint = runs::lookup(runs_now, start.saturating_sub(1)).and_then(|(l, _)| l.map(|l| l + 1)).unwrap_or(self.hint);
            let fresh = match self.alloc_clusters(end - start, hint, start) {
                Ok(f) => f,
                Err(err) => {
                    self.free_runs(&added)?;
                    return Err(err);
                }
            };
            let zeros = vec![0u8; ((end - start) << shift).min(super::CHUNK as u64) as usize];
            let mut at = start << shift;
            while at < end << shift {
                let take = ((end << shift) - at).min(zeros.len() as u64) as usize;
                self.write_runs(&fresh, at, &zeros[..take])?;
                at += take as u64;
            }
            runs::replace(runs_now, start, end - start, &fresh);
            added.extend_from_slice(&fresh);
        }
        // Хвост.
        let have = runs::end(runs_now);
        if last > have {
            let hint = runs_now.iter().rev().find_map(|r| r.lcn.map(|l| l + r.len)).unwrap_or(self.hint);
            let fresh = match self.alloc_clusters(last - have, hint, have) {
                Ok(f) => f,
                Err(err) => {
                    self.free_runs(&added)?;
                    return Err(err);
                }
            };
            runs_now.extend_from_slice(&fresh);
            runs::normalize(runs_now);
            added.extend_from_slice(&fresh);
        }
        Ok(added)
    }

    /// Положить поля и отрезки нерезидентного `$DATA` обратно в запись.
    fn store_data(&mut self, rec: &mut Rec, attr: &record::Attr, nr: &mut record::NonResident, runs_now: &[Run]) -> Result<()> {
        let total = runs::end(runs_now);
        nr.start_vcn = 0;
        nr.last_vcn = total.wrapping_sub(1);
        nr.alloc = total << self.cluster_shift;
        if attr.flags & record::ATTR_SPARSE != 0 {
            nr.compressed = runs::real_clusters(runs_now) << self.cluster_shift;
        }
        let bytes = record::build_non_resident(record::AT_DATA, &attr.name, attr.flags, nr, &runs::encode(runs_now));
        replace_attr(rec, attr, bytes)
    }

    /// Записать `data` в файл с `offset`; вернуть узел с новым размером.
    pub fn write(&mut self, node: &Node, offset: u64, data: &[u8], now: u64) -> Result<Node> {
        let mut rec = self.record_for_write(node)?;
        let mut attr = self.data_attr(&rec)?;
        if attr.flags & record::ATTR_COMPRESSED != 0 {
            return Err(Error::Compressed);
        }
        let end = offset.checked_add(data.len() as u64).ok_or(Error::NoSpace)?;
        if !attr.non_resident {
            let old_len = attr.value(&rec.buf).len() as u64;
            let new_len = old_len.max(end);
            if Self::resident_fits(&rec, &attr, new_len) {
                let mut value = attr.value(&rec.buf).to_vec();
                value.resize(new_len as usize, 0);
                value[offset as usize..end as usize].copy_from_slice(data);
                set_resident_value(&mut rec, &attr, &value)?;
                return self.finish_data_change(rec, node, now);
            }
            self.make_non_resident(&mut rec, &attr, new_len)?;
            attr = rec.find(record::AT_DATA, &[])?.ok_or(Error::Corrupt)?;
        }
        let mut nr = record::non_resident(&rec.buf, &attr);
        let mut runs_now = runs::decode(record::runs_bytes(&rec.buf, &attr), 0)?;
        if data.is_empty() {
            return self.finish_data_change(rec, node, now);
        }
        let added = self.allocate_range(&mut runs_now, offset, end)?;
        if offset > nr.init {
            self.zero_range(&runs_now, nr.init, offset)?;
        }
        self.write_runs(&runs_now, offset, data)?;
        nr.size = nr.size.max(end);
        nr.init = nr.init.max(end).min(nr.size);
        if let Err(err) = self.store_data(&mut rec, &attr, &mut nr, &runs_now) {
            self.free_runs(&added)?;
            return Err(if err == Error::RecordFull { Error::RecordFull } else { err });
        }
        self.finish_data_change(rec, node, now)
    }

    /// После правки данных: время, «архивный», запись, дублированные
    /// сведения в каталогах.
    fn finish_data_change(&mut self, mut rec: Rec, node: &Node, now: u64) -> Result<Node> {
        let t = unix_to_ntfs(now);
        Self::touch(&mut rec, Some(t), Some(t), Some(t), FILE_ARCHIVE, 0)?;
        self.write_record(&rec)?;
        self.update_dup(&rec)?;
        let mut out = self.node_from_record(&rec, node.name.clone(), node.parent)?;
        out.reference = rec.reference();
        Ok(out)
    }

    /// Изменить длину файла: укоротить или дописать нулями.
    pub fn truncate(&mut self, node: &Node, size: u64, now: u64) -> Result<Node> {
        let mut rec = self.record_for_write(node)?;
        let mut attr = self.data_attr(&rec)?;
        if attr.flags & record::ATTR_COMPRESSED != 0 {
            if size != 0 {
                return Err(Error::Compressed);
            }
            // Сжатый файл до нуля — обычный пустой файл.
            if attr.non_resident {
                let runs_now = runs::decode(record::runs_bytes(&rec.buf, &attr), 0)?;
                let bytes = record::build_resident(record::AT_DATA, &attr.name, &[], false);
                replace_attr(&mut rec, &attr, bytes)?;
                self.free_runs(&runs_now)?;
            } else {
                let mut bytes = record::build_resident(record::AT_DATA, &attr.name, &[], false);
                put16(&mut bytes, 0x0C, 0);
                replace_attr(&mut rec, &attr, bytes)?;
            }
            let t = unix_to_ntfs(now);
            Self::touch(&mut rec, Some(t), Some(t), Some(t), FILE_ARCHIVE, FILE_COMPRESSED)?;
            self.write_record(&rec)?;
            self.update_dup(&rec)?;
            return self.node_from_record(&rec, node.name.clone(), node.parent);
        }
        if !attr.non_resident {
            if Self::resident_fits(&rec, &attr, size) {
                let mut value = attr.value(&rec.buf).to_vec();
                value.resize(size as usize, 0);
                set_resident_value(&mut rec, &attr, &value)?;
                return self.finish_data_change(rec, node, now);
            }
            self.make_non_resident(&mut rec, &attr, size)?;
            attr = rec.find(record::AT_DATA, &[])?.ok_or(Error::Corrupt)?;
        }
        let mut nr = record::non_resident(&rec.buf, &attr);
        let mut runs_now = runs::decode(record::runs_bytes(&rec.buf, &attr), 0)?;
        let clusters = size.div_ceil(self.cluster_size());
        let have = runs::end(&runs_now);
        let mut freed: Vec<Run> = Vec::new();
        let mut added: Vec<Run> = Vec::new();
        if clusters < have {
            freed = runs::split_off(&mut runs_now, clusters);
        } else if clusters > have {
            if attr.flags & record::ATTR_SPARSE != 0 {
                runs_now.push(Run { vcn: have, len: clusters - have, lcn: None });
                runs::normalize(&mut runs_now);
            } else {
                let hint = runs_now.iter().rev().find_map(|r| r.lcn.map(|l| l + r.len)).unwrap_or(self.hint);
                added = self.alloc_clusters(clusters - have, hint, have)?;
                runs_now.extend_from_slice(&added);
                runs::normalize(&mut runs_now);
            }
        }
        nr.size = size;
        nr.init = nr.init.min(size);
        if let Err(err) = self.store_data(&mut rec, &attr, &mut nr, &runs_now) {
            self.free_runs(&added)?;
            return Err(err);
        }
        self.free_runs(&freed)?;
        self.finish_data_change(rec, node, now)
    }

    /// Поменять время доступа и изменения.
    pub fn set_times(&mut self, node: &Node, accessed: Option<u64>, modified: Option<u64>) -> Result<Node> {
        let mut rec = self.record_for_write(node)?;
        Self::touch(&mut rec, modified.map(unix_to_ntfs), accessed.map(unix_to_ntfs), None, 0, 0)?;
        self.write_record(&rec)?;
        self.update_dup(&rec)?;
        self.node_from_record(&rec, node.name.clone(), node.parent)
    }

    /// Жёсткая ссылка: ещё одно имя `new_name` в каталоге `new_dir` для
    /// файла `node`.
    pub fn link(&mut self, node: &Node, new_dir: &Node, new_name: &str, now: u64) -> Result<()> {
        let units = check_name(new_name)?;
        let mut rec = self.record_for_write(node)?;
        if rec.flags() & record::FLAG_DIRECTORY != 0 {
            return Err(Error::IsDir);
        }
        let (_, dir_ref) = self.dir_reference(new_dir)?;
        if self.find_name(new_dir.record(), &units)?.is_some() {
            return Err(Error::Exists);
        }
        let (_, si) = Self::si_value(&rec)?;
        let (size, alloc) = Self::data_sizes(&rec)?;
        let times = [u64_at(&si, 0), u64_at(&si, 8), unix_to_ntfs(now), u64_at(&si, 0x18)];
        let fname = file_name_value(dir_ref, &units, times, alloc, size, u32_at(&si, 0x20), NS_POSIX);
        rec.insert(record::build_resident(record::AT_FILE_NAME, &[], &fname, true))?;
        rec.set_links(rec.links().saturating_add(1));
        self.write_record(&rec)?;
        self.index_insert(new_dir.record(), &I30, i30_entry(rec.reference(), &fname))?;
        self.touch_dir(new_dir.record(), now)
    }
}

fn align_up(n: usize, to: usize) -> usize {
    n.div_ceil(to) * to
}
