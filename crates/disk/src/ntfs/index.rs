//! Индексы NTFS: каталоги (`$I30`) и служебные индексы (`$O`, `$R`).
//!
//! Индекс — B-дерево: корень `$INDEX_ROOT` живёт в записи MFT, остальные
//! узлы — блоки «INDX» (обычно 4 КиБ) в `$INDEX_ALLOCATION`, занятость
//! блоков — `$BITMAP` с тем же именем. Запись индекса: ссылка на файл (или
//! смещение данных у служебных индексов), длина, длина ключа, флаги (есть
//! поддерево, последняя), ключ, данные; у записи с поддеревом в конце —
//! номер блока (VCN) поддерева. В каждом узле последняя запись — пустая
//! «конец», её поддерево — всё, что больше ключей узла.
//!
//! # Изменения
//!
//! Вставка и удаление делаются прямо в узле, если он от этого не
//! переполнится и не опустеет: так ложится почти любая запись, и меняется
//! один блок. Иначе дерево собирается заново из всех записей по порядку:
//! листья заполняются на три четверти (запас для следующих вставок),
//! разделители уходят уровнем выше, пока уровень не поместится в корень.
//! Так не бывает пустых узлов и разной глубины листьев — того, на что
//! жалуется `chkdsk`.

use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

use super::record::{self, Rec, align8, put16, put32, put64, u16_at, u32_at, u64_at};
use super::runs::{self, Run};
use super::{Data, Error, Result, Volume};
use crate::BlockDevice;

/// Имя индекса каталога.
pub const I30: [u16; 4] = [0x24, 0x49, 0x33, 0x30];

pub const COLLATION_FILE_NAME: u32 = 0x01;
pub const COLLATION_ULONG: u32 = 0x10;
pub const COLLATION_SECURITY_HASH: u32 = 0x12;
pub const COLLATION_ULONGS: u32 = 0x13;

const ENTRY_NODE: u16 = 0x01;
const ENTRY_END: u16 = 0x02;
/// Глубже не бывает (защита от петель в испорченном томе).
const MAX_DEPTH: usize = 32;

/// Ключ записи индекса.
#[must_use]
pub fn entry_key(entry: &[u8]) -> &[u8] {
    if entry.len() < 0x10 {
        return &[];
    }
    let len = usize::from(u16_at(entry, 0x0A));
    &entry[0x10..(0x10 + len).min(entry.len())]
}

/// Имя из ключа `$I30` (значения `$FILE_NAME`).
#[must_use]
pub fn key_name(key: &[u8]) -> Vec<u16> {
    if key.len() < 0x42 {
        return Vec::new();
    }
    let len = usize::from(key[0x40]).min((key.len() - 0x42) / 2);
    (0..len).map(|i| u16_at(key, 0x42 + 2 * i)).collect()
}

/// Запись индекса в памяти: байты без номера поддерева, поддерево, конец ли.
#[derive(Debug, Clone)]
pub(crate) struct Ent {
    pub content: Vec<u8>,
    pub child: Option<u64>,
    pub end: bool,
}

impl Ent {
    fn size(&self) -> usize {
        self.content.len() + if self.child.is_some() { 8 } else { 0 }
    }

    fn end_entry(child: Option<u64>) -> Self {
        Self { content: vec![0u8; 0x10], child, end: true }
    }

    fn serialize(&self, out: &mut Vec<u8>) {
        let mut bytes = self.content.clone();
        let len = self.size();
        put16(&mut bytes, 8, len as u16);
        if self.end {
            put16(&mut bytes, 0x0A, 0);
        }
        let flags = if self.child.is_some() { ENTRY_NODE } else { 0 } | if self.end { ENTRY_END } else { 0 };
        put16(&mut bytes, 0x0C, flags);
        out.extend_from_slice(&bytes);
        if let Some(child) = self.child {
            out.extend_from_slice(&child.to_le_bytes());
        }
    }
}

/// Разобрать записи узла (заголовок индекса по смещению `hdr`).
fn parse_node(buf: &[u8], hdr: usize) -> Result<Vec<Ent>> {
    if hdr + 0x10 > buf.len() {
        return Err(Error::Corrupt);
    }
    let start = hdr + u32_at(buf, hdr) as usize;
    let end = hdr + u32_at(buf, hdr + 4) as usize;
    if start > end || end > buf.len() {
        return Err(Error::Corrupt);
    }
    let mut out = Vec::new();
    let mut at = start;
    loop {
        if at + 0x10 > end {
            return Err(Error::Corrupt);
        }
        let len = usize::from(u16_at(buf, at + 8));
        let key_len = usize::from(u16_at(buf, at + 0x0A));
        let flags = u16_at(buf, at + 0x0C);
        if len < 0x10 || len % 8 != 0 || at + len > end {
            return Err(Error::Corrupt);
        }
        let child = if flags & ENTRY_NODE != 0 {
            if len < 0x18 {
                return Err(Error::Corrupt);
            }
            Some(u64_at(buf, at + len - 8))
        } else {
            None
        };
        let content_len = len - if child.is_some() { 8 } else { 0 };
        let is_end = flags & ENTRY_END != 0;
        if is_end {
            out.push(Ent::end_entry(child));
            break;
        }
        if 0x10 + key_len > content_len {
            return Err(Error::Corrupt);
        }
        out.push(Ent { content: buf[at..at + content_len].to_vec(), child, end: false });
        at += len;
        if out.len() > 65536 {
            return Err(Error::Corrupt);
        }
    }
    Ok(out)
}

/// Что известно об индексе из записи каталога.
pub(crate) struct Ctx {
    pub collation: u32,
    pub block_size: usize,
    /// Байт на единицу VCN блока.
    pub vcn_unit: u64,
    pub header: [u8; 16],
    pub root: Vec<Ent>,
    pub alloc: Option<(Vec<Run>, record::NonResident)>,
}

/// Узел при сборке дерева заново.
struct BNode {
    items: Vec<(Vec<u8>, Option<usize>)>,
    end_child: Option<usize>,
}

impl<D: BlockDevice> Volume<D> {
    pub(crate) fn index_ctx(&mut self, rec: &Rec, name: &[u16]) -> Result<Ctx> {
        let Some(Data::Resident(value)) = self.gather(rec, record::AT_INDEX_ROOT, name)? else {
            return Err(Error::NotDir);
        };
        if value.len() < 0x20 {
            return Err(Error::Corrupt);
        }
        let collation = u32_at(&value, 4);
        let block_size = u32_at(&value, 8) as usize;
        if !(512..=65536).contains(&block_size) || !block_size.is_power_of_two() {
            return Err(Error::Corrupt);
        }
        let mut header = [0u8; 16];
        header.copy_from_slice(&value[..16]);
        let root = parse_node(&value, 0x10)?;
        let alloc = match self.gather(rec, record::AT_INDEX_ALLOCATION, name)? {
            Some(Data::NonResident { runs, nr, .. }) => Some((runs, nr)),
            Some(Data::Resident(_)) => return Err(Error::Corrupt),
            None => None,
        };
        let cluster = self.cluster_size();
        let vcn_unit = if block_size as u64 >= cluster { cluster } else { 512 };
        Ok(Ctx { collation, block_size, vcn_unit, header, root, alloc })
    }

    /// Блок индекса с номером `vcn`.
    fn index_block(&mut self, ctx: &Ctx, vcn: u64) -> Result<Vec<Ent>> {
        let Some((runs, nr)) = &ctx.alloc else {
            return Err(Error::Corrupt);
        };
        let offset = vcn.checked_mul(ctx.vcn_unit).ok_or(Error::Corrupt)?;
        if offset.checked_add(ctx.block_size as u64).is_none_or(|end| end > nr.alloc) {
            return Err(Error::Corrupt);
        }
        let mut buf = vec![0u8; ctx.block_size];
        self.read_runs(runs, offset, &mut buf)?;
        if &buf[0..4] != b"INDX" {
            return Err(Error::Corrupt);
        }
        record::unfix(&mut buf)?;
        if u64_at(&buf, 0x10) != vcn {
            return Err(Error::Corrupt);
        }
        parse_node(&buf, 0x18)
    }

    /// Сравнение ключей по правилу индекса.
    pub(crate) fn collate(&self, collation: u32, a: &[u8], b: &[u8]) -> Ordering {
        match collation {
            COLLATION_FILE_NAME => self.collate_names(&key_name(a), &key_name(b)),
            COLLATION_ULONG if a.len() >= 4 && b.len() >= 4 => u32_at(a, 0).cmp(&u32_at(b, 0)),
            COLLATION_ULONGS | COLLATION_SECURITY_HASH => {
                let n = a.len().min(b.len()) / 4;
                for i in 0..n {
                    match u32_at(a, 4 * i).cmp(&u32_at(b, 4 * i)) {
                        Ordering::Equal => {}
                        other => return other,
                    }
                }
                a.len().cmp(&b.len())
            }
            _ => a.cmp(b),
        }
    }

    /// Все записи индекса по порядку (без записей «конец»).
    pub(crate) fn index_entries(&mut self, record: u64, name: &[u16]) -> Result<Vec<Vec<u8>>> {
        let rec = self.read_record(record)?;
        let ctx = self.index_ctx(&rec, name)?;
        let mut out = Vec::new();
        let mut budget = ctx.alloc.as_ref().map_or(0, |(_, nr)| nr.alloc / ctx.block_size as u64 + 1);
        let root = ctx.root.clone();
        self.walk(&ctx, &root, 0, &mut budget, &mut out)?;
        Ok(out)
    }

    fn walk(&mut self, ctx: &Ctx, node: &[Ent], depth: usize, budget: &mut u64, out: &mut Vec<Vec<u8>>) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Error::Corrupt);
        }
        for ent in node {
            if let Some(child) = ent.child {
                if *budget == 0 {
                    return Err(Error::Corrupt);
                }
                *budget -= 1;
                let sub = self.index_block(ctx, child)?;
                self.walk(ctx, &sub, depth + 1, budget, out)?;
            }
            if !ent.end {
                out.push(ent.content.clone());
            }
        }
        Ok(())
    }

    /// Все записи, ключ которых `cmp` считает равным (`cmp(key)` — как
    /// искомое соотносится с ключом).
    pub(crate) fn index_find_all(
        &mut self,
        record: u64,
        name: &[u16],
        cmp: &dyn Fn(&[u8]) -> Ordering,
    ) -> Result<Vec<Vec<u8>>> {
        let rec = self.read_record(record)?;
        let ctx = self.index_ctx(&rec, name)?;
        let mut out = Vec::new();
        let root = ctx.root.clone();
        self.find_in(&ctx, &root, 0, cmp, &mut out)?;
        Ok(out)
    }

    fn find_in(
        &mut self,
        ctx: &Ctx,
        node: &[Ent],
        depth: usize,
        cmp: &dyn Fn(&[u8]) -> Ordering,
        out: &mut Vec<Vec<u8>>,
    ) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Error::Corrupt);
        }
        for ent in node {
            let order = if ent.end { Ordering::Less } else { cmp(entry_key(&ent.content)) };
            if order != Ordering::Greater {
                if let Some(child) = ent.child {
                    let sub = self.index_block(ctx, child)?;
                    self.find_in(ctx, &sub, depth + 1, cmp, out)?;
                }
            }
            match order {
                Ordering::Less => return Ok(()),
                Ordering::Equal => out.push(ent.content.clone()),
                Ordering::Greater => {}
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------- запись

    /// Узел, где лежит (или должна лечь) запись с ключом `key`: путь —
    /// `None` (корень) или VCN блока, записи узла, позиция, найдена ли.
    fn index_locate(&mut self, ctx: &Ctx, key: &[u8]) -> Result<(Option<u64>, Vec<Ent>, usize, bool)> {
        let mut entries = ctx.root.clone();
        let mut at: Option<u64> = None;
        for _ in 0..MAX_DEPTH {
            let mut i = 0;
            while i < entries.len() && !entries[i].end {
                match self.collate(ctx.collation, key, entry_key(&entries[i].content)) {
                    Ordering::Less => break,
                    Ordering::Equal => return Ok((at, entries, i, true)),
                    Ordering::Greater => i += 1,
                }
            }
            if i >= entries.len() {
                return Err(Error::Corrupt);
            }
            match entries[i].child {
                Some(child) => {
                    entries = self.index_block(ctx, child)?;
                    at = Some(child);
                }
                None => return Ok((at, entries, i, false)),
            }
        }
        Err(Error::Corrupt)
    }

    /// Вставить запись (`content` — заголовок записи с ключом и данными, без
    /// номера поддерева). Такой ключ уже есть — `Exists`.
    pub(crate) fn index_insert(&mut self, record: u64, name: &[u16], content: Vec<u8>) -> Result<()> {
        let mut rec = self.read_record(record)?;
        let ctx = self.index_ctx(&rec, name)?;
        let key = entry_key(&content).to_vec();
        let (at, mut entries, pos, found) = self.index_locate(&ctx, &key)?;
        if found {
            return Err(Error::Exists);
        }
        entries.insert(pos, Ent { content: content.clone(), child: None, end: false });
        match at {
            None => {
                if self.write_root(&mut rec, name, &ctx, &entries, false).is_ok() {
                    return self.write_record(&rec);
                }
            }
            Some(vcn) => {
                if self.node_fits(&ctx, &entries) {
                    return self.write_index_block(&ctx, vcn, &entries);
                }
            }
        }
        let mut all = self.index_entries(record, name)?;
        let index = all
            .binary_search_by(|probe| self.collate(ctx.collation, entry_key(probe), &key))
            .unwrap_or_else(|i| i);
        all.insert(index, content);
        let rec = self.read_record(record)?;
        self.index_rebuild(rec, name, &ctx, all)
    }

    /// Убрать запись с ключом `key`. Нет такой — `NotFound`.
    pub(crate) fn index_remove(&mut self, record: u64, name: &[u16], key: &[u8]) -> Result<()> {
        let mut rec = self.read_record(record)?;
        let ctx = self.index_ctx(&rec, name)?;
        let (at, mut entries, pos, found) = self.index_locate(&ctx, key)?;
        if !found {
            return Err(Error::NotFound);
        }
        if entries[pos].child.is_none() {
            entries.remove(pos);
            match at {
                None => {
                    let large = entries.iter().any(|e| e.child.is_some());
                    self.write_root(&mut rec, name, &ctx, &entries, large)?;
                    return self.write_record(&rec);
                }
                Some(vcn) => {
                    if entries.len() > 1 {
                        return self.write_index_block(&ctx, vcn, &entries);
                    }
                }
            }
        }
        let mut all = self.index_entries(record, name)?;
        let before = all.len();
        all.retain(|e| self.collate(ctx.collation, entry_key(e), key) != Ordering::Equal);
        if all.len() + 1 != before {
            return Err(Error::Corrupt);
        }
        self.index_rebuild(rec, name, &ctx, all)
    }

    /// Заменить запись с тем же ключом (дублированные сведения: размер,
    /// время в `$I30`).
    pub(crate) fn index_replace(&mut self, record: u64, name: &[u16], content: Vec<u8>) -> Result<()> {
        let mut rec = self.read_record(record)?;
        let ctx = self.index_ctx(&rec, name)?;
        let key = entry_key(&content).to_vec();
        let (at, mut entries, pos, found) = self.index_locate(&ctx, &key)?;
        if !found {
            return Err(Error::NotFound);
        }
        if entries[pos].content.len() != content.len() {
            self.index_remove(record, name, &key)?;
            return self.index_insert(record, name, content);
        }
        if entries[pos].content == content {
            return Ok(());
        }
        entries[pos].content = content;
        match at {
            None => {
                let large = entries.iter().any(|e| e.child.is_some());
                self.write_root(&mut rec, name, &ctx, &entries, large)?;
                self.write_record(&rec)
            }
            Some(vcn) => self.write_index_block(&ctx, vcn, &entries),
        }
    }

    /// Пуст ли индекс.
    pub(crate) fn index_is_empty(&mut self, record: u64, name: &[u16]) -> Result<bool> {
        let rec = self.read_record(record)?;
        let ctx = self.index_ctx(&rec, name)?;
        if ctx.root.iter().any(|e| !e.end) {
            return Ok(false);
        }
        Ok(self.index_entries(record, name)?.is_empty())
    }

    /// Сколько места под записи в блоке.
    fn block_room(&self, ctx: &Ctx) -> usize {
        ctx.block_size - 0x18 - self.block_entries_offset(ctx)
    }

    fn block_entries_offset(&self, ctx: &Ctx) -> usize {
        let usa_count = ctx.block_size / 512 + 1;
        align8(0x28 + usa_count * 2) - 0x18
    }

    fn node_fits(&self, ctx: &Ctx, entries: &[Ent]) -> bool {
        entries.iter().map(Ent::size).sum::<usize>() <= self.block_room(ctx)
    }

    /// Записать блок индекса.
    fn write_index_block(&mut self, ctx: &Ctx, vcn: u64, entries: &[Ent]) -> Result<()> {
        let Some((runs, _)) = &ctx.alloc else {
            return Err(Error::Corrupt);
        };
        let runs = runs.clone();
        let buf = self.block_bytes(ctx, vcn, entries)?;
        self.write_runs(&runs, vcn * ctx.vcn_unit, &buf)
    }

    fn block_bytes(&self, ctx: &Ctx, vcn: u64, entries: &[Ent]) -> Result<Vec<u8>> {
        let size = ctx.block_size;
        let mut b = vec![0u8; size];
        b[0..4].copy_from_slice(b"INDX");
        let usa_count = size / 512 + 1;
        put16(&mut b, 4, 0x28);
        put16(&mut b, 6, usa_count as u16);
        put64(&mut b, 0x10, vcn);
        put16(&mut b, 0x28, 1);
        let eo = self.block_entries_offset(ctx);
        let mut body = Vec::new();
        for ent in entries {
            ent.serialize(&mut body);
        }
        if eo + body.len() > size - 0x18 {
            return Err(Error::Corrupt);
        }
        put32(&mut b, 0x18, eo as u32);
        put32(&mut b, 0x1C, (eo + body.len()) as u32);
        put32(&mut b, 0x20, (size - 0x18) as u32);
        b[0x24] = u8::from(entries.iter().any(|e| e.child.is_some()));
        b[0x18 + eo..0x18 + eo + body.len()].copy_from_slice(&body);
        record::fix(&mut b);
        Ok(b)
    }

    /// Положить корень в запись каталога (в памяти). Не помещается —
    /// `RecordFull`, запись не тронута.
    fn write_root(&mut self, rec: &mut Rec, name: &[u16], ctx: &Ctx, entries: &[Ent], large: bool) -> Result<()> {
        let attr = rec.find(record::AT_INDEX_ROOT, name)?.ok_or(Error::Corrupt)?;
        if attr.non_resident {
            return Err(Error::Corrupt);
        }
        let mut value = Vec::with_capacity(0x20 + entries.iter().map(Ent::size).sum::<usize>());
        value.extend_from_slice(&ctx.header);
        value.extend_from_slice(&[0u8; 16]);
        for ent in entries {
            ent.serialize(&mut value);
        }
        let len = value.len() - 0x10;
        put32(&mut value, 0x10, 0x10);
        put32(&mut value, 0x14, len as u32);
        put32(&mut value, 0x18, len as u32);
        value[0x1C] = u8::from(large);
        set_resident_value(rec, &attr, &value)
    }

    /// Собрать индекс заново из записей `all` (по порядку).
    pub(crate) fn index_rebuild(&mut self, mut rec: Rec, name: &[u16], ctx: &Ctx, all: Vec<Vec<u8>>) -> Result<()> {
        let leaves: Vec<Ent> = all
            .iter()
            .map(|c| Ent { content: c.clone(), child: None, end: false })
            .chain(core::iter::once(Ent::end_entry(None)))
            .collect();
        // Всё помещается в корень — маленький индекс; лишние блоки свободны.
        let snapshot = rec.clone();
        if self.write_root(&mut rec, name, ctx, &leaves, false).is_ok() {
            if ctx.alloc.is_some() {
                self.set_index_bitmap(&mut rec, name, 0)?;
            }
            return self.write_record(&rec);
        }
        rec = snapshot;
        let room = self.block_room(ctx);
        let max_entry = all.iter().map(|c| c.len() + 8).max().unwrap_or(0);
        if max_entry + 0x18 > room {
            return Err(Error::Unsupported);
        }
        // Корень пока пуст (место под новые атрибуты), заполняется ниже.
        self.write_root(&mut rec, name, ctx, &[Ent::end_entry(None)], false)?;
        // Нет блоков — завести $INDEX_ALLOCATION и $BITMAP.
        if ctx.alloc.is_none() {
            let nr = record::NonResident { last_vcn: u64::MAX, ..Default::default() };
            rec.insert(record::build_non_resident(record::AT_INDEX_ALLOCATION, name, 0, &nr, &[0u8; 8]))?;
            if rec.find(record::AT_BITMAP, name)?.is_none() {
                rec.insert(record::build_resident(record::AT_BITMAP, name, &[0u8; 8], false))?;
            }
        }
        // Сколько места остаётся корню (с запасом под рост списка отрезков
        // и битовой карты).
        let root_attr = rec.find(record::AT_INDEX_ROOT, name)?.ok_or(Error::Corrupt)?;
        let value_off = usize::from(u16_at(&rec.buf, root_attr.at + 0x14));
        let root_room = (rec.free() + root_attr.len).saturating_sub(value_off + 0x20 + 32);

        // Уровни снизу вверх.
        let mut nodes: Vec<BNode> = Vec::new();
        let mut level: Vec<(Vec<u8>, Option<usize>)> = all.into_iter().map(|c| (c, None)).collect();
        let mut last: Option<usize> = None;
        let mut leaf = true;
        let root_items;
        let root_end;
        loop {
            let extra = if leaf { 0 } else { 8 };
            let level_bytes: usize = level.iter().map(|(c, _)| c.len() + extra).sum::<usize>() + 0x10 + extra;
            if !leaf && level_bytes <= root_room {
                root_items = level;
                root_end = last;
                break;
            }
            let end_size = 0x10 + extra;
            let target = room * 3 / 4;
            let n = level.len();
            let mut seps: Vec<(Vec<u8>, Option<usize>)> = Vec::new();
            let mut cur: Vec<(Vec<u8>, Option<usize>)> = Vec::new();
            let mut cur_bytes = 0usize;
            for (i, item) in level.into_iter().enumerate() {
                let size = item.0.len() + extra;
                let over_target = cur_bytes + size + end_size > target && i + 1 < n;
                let over_room = cur_bytes + size + end_size > room;
                if !cur.is_empty() && (over_target || over_room) {
                    nodes.push(BNode { items: core::mem::take(&mut cur), end_child: item.1 });
                    seps.push((item.0, Some(nodes.len() - 1)));
                    cur_bytes = 0;
                    continue;
                }
                cur_bytes += size;
                cur.push(item);
            }
            nodes.push(BNode { items: cur, end_child: last });
            last = Some(nodes.len() - 1);
            level = seps;
            leaf = false;
            if nodes.len() > 1 << 24 {
                return Err(Error::Corrupt);
            }
        }

        // Место под блоки.
        let count = nodes.len() as u64;
        let block = ctx.block_size as u64;
        let cluster = self.cluster_size();
        let ia = rec.find(record::AT_INDEX_ALLOCATION, name)?.ok_or(Error::Corrupt)?;
        let mut nr = record::non_resident(&rec.buf, &ia);
        let mut ia_runs = runs::decode(record::runs_bytes(&rec.buf, &ia), 0)?;
        let have = nr.size / block;
        let mut fresh: Vec<Run> = Vec::new();
        if count > have {
            let want_bytes = (count * block).div_ceil(cluster) * cluster;
            let clusters_now = runs::end(&ia_runs);
            let need = (want_bytes >> self.cluster_shift).saturating_sub(clusters_now);
            let hint = ia_runs.iter().rev().find_map(|r| r.lcn.map(|l| l + r.len)).unwrap_or(0);
            fresh = self.alloc_clusters(need, hint, clusters_now)?;
            ia_runs.extend_from_slice(&fresh);
            runs::normalize(&mut ia_runs);
            let total = runs::end(&ia_runs);
            nr.alloc = total << self.cluster_shift;
            nr.size = nr.alloc;
            nr.init = nr.alloc;
            nr.last_vcn = total.wrapping_sub(1);
            let bytes = record::build_non_resident(record::AT_INDEX_ALLOCATION, name, ia.flags, &nr, &runs::encode(&ia_runs));
            if let Err(err) = replace_attr(&mut rec, &ia, bytes) {
                self.free_runs(&fresh)?;
                return Err(err);
            }
        }
        let ctx2 = Ctx {
            collation: ctx.collation,
            block_size: ctx.block_size,
            vcn_unit: ctx.vcn_unit,
            header: ctx.header,
            root: Vec::new(),
            alloc: Some((ia_runs.clone(), nr)),
        };
        let per_block = block / ctx.vcn_unit;
        let vcn_of = |index: usize| index as u64 * per_block;
        // Корень.
        let mut root: Vec<Ent> = root_items
            .into_iter()
            .map(|(content, child)| Ent { content, child: child.map(vcn_of), end: false })
            .collect();
        root.push(Ent::end_entry(root_end.map(vcn_of)));
        if let Err(err) = self.write_root(&mut rec, name, ctx, &root, true) {
            self.free_runs(&fresh)?;
            return Err(err);
        }
        if let Err(err) = self.set_index_bitmap(&mut rec, name, count) {
            self.free_runs(&fresh)?;
            return Err(err);
        }
        // Блоки, затем запись каталога.
        for (index, node) in nodes.iter().enumerate() {
            let mut entries: Vec<Ent> = node
                .items
                .iter()
                .map(|(content, child)| Ent { content: content.clone(), child: child.map(vcn_of), end: false })
                .collect();
            entries.push(Ent::end_entry(node.end_child.map(vcn_of)));
            self.write_index_block(&ctx2, vcn_of(index), &entries)?;
        }
        self.write_record(&rec)
    }

    /// Битовая карта блоков: заняты первые `used`, остальные свободны.
    fn set_index_bitmap(&mut self, rec: &mut Rec, name: &[u16], used: u64) -> Result<()> {
        let ia = rec.find(record::AT_INDEX_ALLOCATION, name)?.ok_or(Error::Corrupt)?;
        let nr = record::non_resident(&rec.buf, &ia);
        let ctx_block = {
            let root = rec.find(record::AT_INDEX_ROOT, name)?.ok_or(Error::Corrupt)?;
            u32_at(root.value(&rec.buf), 8) as u64
        };
        let blocks = nr.size / ctx_block.max(1);
        let bytes = (blocks.div_ceil(8) as usize).max(1);
        let bytes = align8(bytes);
        let mut value = vec![0u8; bytes];
        for i in 0..used.min(blocks) {
            value[(i / 8) as usize] |= 1 << (i % 8);
        }
        match rec.find(record::AT_BITMAP, name)? {
            Some(attr) if !attr.non_resident => set_resident_value(rec, &attr, &value),
            Some(attr) => {
                let bnr = record::non_resident(&rec.buf, &attr);
                let bruns = runs::decode(record::runs_bytes(&rec.buf, &attr), 0)?;
                if (value.len() as u64) > bnr.alloc {
                    return Err(Error::Unsupported);
                }
                let mut full = vec![0u8; bnr.size as usize];
                let n = full.len().min(value.len());
                full[..n].copy_from_slice(&value[..n]);
                self.write_runs(&bruns, 0, &full)
            }
            None => {
                rec.insert(record::build_resident(record::AT_BITMAP, name, &value, false))?;
                Ok(())
            }
        }
    }
}

/// Поменять значение резидентного атрибута (длина атрибута подстраивается).
pub(crate) fn set_resident_value(rec: &mut Rec, attr: &record::Attr, value: &[u8]) -> Result<()> {
    let value_off = usize::from(u16_at(&rec.buf, attr.at + 0x14));
    let new_len = align8(value_off + value.len());
    rec.resize(attr, new_len)?;
    put32(&mut rec.buf, attr.at + 0x10, value.len() as u32);
    rec.buf[attr.at + value_off..attr.at + value_off + value.len()].copy_from_slice(value);
    let tail = attr.at + value_off + value.len();
    rec.buf[tail..attr.at + new_len].fill(0);
    Ok(())
}

/// Заменить атрибут новыми байтами на том же месте с тем же номером
/// экземпляра.
pub(crate) fn replace_attr(rec: &mut Rec, attr: &record::Attr, mut bytes: Vec<u8>) -> Result<()> {
    put16(&mut bytes, 0x0E, attr.instance);
    rec.resize(attr, bytes.len())?;
    rec.buf[attr.at..attr.at + bytes.len()].copy_from_slice(&bytes);
    Ok(())
}
