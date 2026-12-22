//! Записи MFT («FILE») и записи индекса («INDX»): последовательности
//! исправлений (USA) и атрибуты внутри записи.
//!
//! # Исправления
//!
//! Последние два байта каждых 512 байт многосекторной записи на диске
//! заменены номером обновления (USN), а настоящие байты лежат в массиве
//! после заголовка. Читая, возвращаем их на место и проверяем, что везде
//! стоял один и тот же USN: иначе запись дописана не до конца (оборвали
//! питание) — такую запись читать нельзя. Записывая, берём следующий USN.
//!
//! # Атрибуты
//!
//! Атрибуты в записи идут по возрастанию типа, затем имени, затем (у
//! индексируемых резидентных, то есть `$FILE_NAME`) значения побайтно — так
//! их кладёт Windows; `chkdsk` проверяет порядок.

use alloc::vec::Vec;

use super::{Error, Result};

pub const FLAG_IN_USE: u16 = 0x0001;
pub const FLAG_DIRECTORY: u16 = 0x0002;

pub const AT_STANDARD_INFORMATION: u32 = 0x10;
pub const AT_ATTRIBUTE_LIST: u32 = 0x20;
pub const AT_FILE_NAME: u32 = 0x30;
pub const AT_OBJECT_ID: u32 = 0x40;
pub const AT_SECURITY_DESCRIPTOR: u32 = 0x50;
pub const AT_VOLUME_NAME: u32 = 0x60;
pub const AT_VOLUME_INFORMATION: u32 = 0x70;
pub const AT_DATA: u32 = 0x80;
pub const AT_INDEX_ROOT: u32 = 0x90;
pub const AT_INDEX_ALLOCATION: u32 = 0xA0;
pub const AT_BITMAP: u32 = 0xB0;
pub const AT_REPARSE_POINT: u32 = 0xC0;
pub const AT_END: u32 = 0xFFFF_FFFF;

/// Флаги атрибута: сжат, зашифрован, разрежен.
pub const ATTR_COMPRESSED: u16 = 0x00FF;
pub const ATTR_ENCRYPTED: u16 = 0x4000;
pub const ATTR_SPARSE: u16 = 0x8000;

/// Шаг исправлений — всегда 512 байт, независимо от сектора носителя.
const STRIDE: usize = 512;

pub fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

pub fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

pub fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from(u32_at(b, at)) | (u64::from(u32_at(b, at + 4)) << 32)
}

pub fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

pub const fn align8(n: usize) -> usize {
    (n + 7) & !7
}

/// Снять исправления: проверить USN в конце каждых 512 байт и вернуть
/// настоящие байты.
pub fn unfix(buf: &mut [u8]) -> Result<()> {
    if buf.len() < STRIDE || buf.len() % STRIDE != 0 {
        return Err(Error::Corrupt);
    }
    let usa_ofs = usize::from(u16_at(buf, 4));
    let usa_count = usize::from(u16_at(buf, 6));
    if usa_count != buf.len() / STRIDE + 1 || usa_ofs < 8 || usa_ofs + usa_count * 2 > STRIDE - 2 || usa_ofs % 2 != 0 {
        return Err(Error::Corrupt);
    }
    let usn = [buf[usa_ofs], buf[usa_ofs + 1]];
    for i in 1..usa_count {
        let pos = i * STRIDE - 2;
        if buf[pos..pos + 2] != usn {
            return Err(Error::Torn);
        }
        let saved = [buf[usa_ofs + 2 * i], buf[usa_ofs + 2 * i + 1]];
        buf[pos..pos + 2].copy_from_slice(&saved);
    }
    Ok(())
}

/// Наложить исправления (на копию, которая уйдёт на диск) со следующим USN.
pub fn fix(buf: &mut [u8]) {
    let usa_ofs = usize::from(u16_at(buf, 4));
    let usa_count = usize::from(u16_at(buf, 6));
    let mut usn = u16_at(buf, usa_ofs).wrapping_add(1);
    if usn == 0 || usn == 0xFFFF {
        usn = 1;
    }
    put16(buf, usa_ofs, usn);
    for i in 1..usa_count {
        let pos = i * STRIDE - 2;
        let (a, b) = (buf[pos], buf[pos + 1]);
        buf[usa_ofs + 2 * i] = a;
        buf[usa_ofs + 2 * i + 1] = b;
        put16(buf, pos, usn);
    }
}

/// Атрибут внутри записи: где лежит и что о нём сказано в заголовке.
#[derive(Debug, Clone)]
pub struct Attr {
    pub ty: u32,
    /// Смещение заголовка атрибута в записи и его длина.
    pub at: usize,
    pub len: usize,
    pub non_resident: bool,
    pub name: Vec<u16>,
    pub flags: u16,
    pub instance: u16,
}

impl Attr {
    /// Значение резидентного атрибута.
    pub fn value<'a>(&self, rec: &'a [u8]) -> &'a [u8] {
        let len = u32_at(rec, self.at + 0x10) as usize;
        let off = usize::from(u16_at(rec, self.at + 0x14));
        &rec[self.at + off..self.at + off + len]
    }

    pub fn value_range(&self, rec: &[u8]) -> (usize, usize) {
        let len = u32_at(rec, self.at + 0x10) as usize;
        let off = usize::from(u16_at(rec, self.at + 0x14));
        (self.at + off, len)
    }

    pub fn is_named(&self, name: &[u16]) -> bool {
        self.name == name
    }
}

/// Заголовок записи MFT: проверить подпись и границы.
pub fn check_record(rec: &[u8]) -> Result<()> {
    if rec.len() < 0x40 || &rec[0..4] != b"FILE" {
        return Err(Error::Corrupt);
    }
    let attrs = usize::from(u16_at(rec, 0x14));
    let used = u32_at(rec, 0x18) as usize;
    let alloc = u32_at(rec, 0x1C) as usize;
    if alloc != rec.len() || used > rec.len() || attrs < 0x2A || attrs + 8 > used || attrs % 8 != 0 {
        return Err(Error::Corrupt);
    }
    Ok(())
}

/// Все атрибуты записи (без перехода по списку атрибутов).
pub fn attrs(rec: &[u8]) -> Result<Vec<Attr>> {
    check_record(rec)?;
    let used = u32_at(rec, 0x18) as usize;
    let mut at = usize::from(u16_at(rec, 0x14));
    let mut out = Vec::new();
    loop {
        if at + 4 > used {
            return Err(Error::Corrupt);
        }
        let ty = u32_at(rec, at);
        if ty == AT_END {
            break;
        }
        if at + 0x18 > used {
            return Err(Error::Corrupt);
        }
        let len = u32_at(rec, at + 4) as usize;
        if len < 0x18 || len % 8 != 0 || at + len > used {
            return Err(Error::Corrupt);
        }
        let non_resident = rec[at + 8] != 0;
        let name_len = usize::from(rec[at + 9]);
        let name_off = usize::from(u16_at(rec, at + 0x0A));
        if name_len > 0 && name_off + name_len * 2 > len {
            return Err(Error::Corrupt);
        }
        let name = (0..name_len).map(|i| u16_at(rec, at + name_off + 2 * i)).collect();
        if non_resident {
            if len < 0x40 {
                return Err(Error::Corrupt);
            }
            let runs = usize::from(u16_at(rec, at + 0x20));
            if runs > len {
                return Err(Error::Corrupt);
            }
        } else {
            let vlen = u32_at(rec, at + 0x10) as usize;
            let voff = usize::from(u16_at(rec, at + 0x14));
            if voff > len || vlen > len - voff {
                return Err(Error::Corrupt);
            }
        }
        out.push(Attr {
            ty,
            at,
            len,
            non_resident,
            name,
            flags: u16_at(rec, at + 0x0C),
            instance: u16_at(rec, at + 0x0E),
        });
        at += len;
    }
    Ok(out)
}

/// Поля нерезидентного атрибута.
#[derive(Debug, Clone, Copy, Default)]
pub struct NonResident {
    pub start_vcn: u64,
    pub last_vcn: u64,
    pub runs_off: usize,
    pub compression_unit: u16,
    pub alloc: u64,
    pub size: u64,
    pub init: u64,
    pub compressed: u64,
}

pub fn non_resident(rec: &[u8], attr: &Attr) -> NonResident {
    let at = attr.at;
    let has_compressed = attr.flags & (ATTR_COMPRESSED | ATTR_SPARSE) != 0 && attr.len >= 0x48;
    NonResident {
        start_vcn: u64_at(rec, at + 0x10),
        last_vcn: u64_at(rec, at + 0x18),
        runs_off: usize::from(u16_at(rec, at + 0x20)),
        compression_unit: u16_at(rec, at + 0x22),
        alloc: u64_at(rec, at + 0x28),
        size: u64_at(rec, at + 0x30),
        init: u64_at(rec, at + 0x38),
        compressed: if has_compressed { u64_at(rec, at + 0x40) } else { 0 },
    }
}

/// Байты списка отрезков нерезидентного атрибута.
pub fn runs_bytes<'a>(rec: &'a [u8], attr: &Attr) -> &'a [u8] {
    let off = usize::from(u16_at(rec, attr.at + 0x20));
    &rec[attr.at + off..attr.at + attr.len]
}

/// Запись MFT в памяти (исправления сняты) — для правки.
#[derive(Clone)]
pub struct Rec {
    pub number: u64,
    pub buf: Vec<u8>,
}

impl Rec {
    pub fn flags(&self) -> u16 {
        u16_at(&self.buf, 0x16)
    }

    pub fn set_flags(&mut self, flags: u16) {
        put16(&mut self.buf, 0x16, flags);
    }

    pub fn sequence(&self) -> u16 {
        u16_at(&self.buf, 0x10)
    }

    pub fn links(&self) -> u16 {
        u16_at(&self.buf, 0x12)
    }

    pub fn set_links(&mut self, links: u16) {
        put16(&mut self.buf, 0x12, links);
    }

    pub fn base(&self) -> u64 {
        u64_at(&self.buf, 0x20) & 0x0000_FFFF_FFFF_FFFF
    }

    pub fn used(&self) -> usize {
        u32_at(&self.buf, 0x18) as usize
    }

    pub fn free(&self) -> usize {
        self.buf.len() - self.used()
    }

    pub fn reference(&self) -> u64 {
        self.number | (u64::from(self.sequence()) << 48)
    }

    pub fn attrs(&self) -> Result<Vec<Attr>> {
        attrs(&self.buf)
    }

    /// Первый атрибут типа `ty` с именем `name`.
    pub fn find(&self, ty: u32, name: &[u16]) -> Result<Option<Attr>> {
        Ok(self.attrs()?.into_iter().find(|a| a.ty == ty && a.name == name))
    }

    fn set_used(&mut self, used: usize) {
        put32(&mut self.buf, 0x18, used as u32);
    }

    /// Убрать атрибут.
    pub fn remove(&mut self, attr: &Attr) {
        let used = self.used();
        self.buf.copy_within(attr.at + attr.len..used, attr.at);
        let new_used = used - attr.len;
        self.buf[new_used..used].fill(0);
        self.set_used(new_used);
    }

    /// Поменять длину атрибута (хвост записи сдвигается). Нет места — отказ.
    pub fn resize(&mut self, attr: &Attr, new_len: usize) -> Result<()> {
        let used = self.used();
        if new_len >= attr.len {
            let grow = new_len - attr.len;
            if used + grow > self.buf.len() {
                return Err(Error::RecordFull);
            }
            self.buf.copy_within(attr.at + attr.len..used, attr.at + new_len);
            self.buf[attr.at + attr.len..attr.at + new_len].fill(0);
            self.set_used(used + grow);
        } else {
            let shrink = attr.len - new_len;
            self.buf.copy_within(attr.at + attr.len..used, attr.at + new_len);
            self.buf[used - shrink..used].fill(0);
            self.set_used(used - shrink);
        }
        put32(&mut self.buf, attr.at + 4, new_len as u32);
        Ok(())
    }

    /// Вставить готовый атрибут (`bytes` — заголовок со значением, номер
    /// экземпляра проставляется здесь) на место по порядку.
    pub fn insert(&mut self, mut bytes: Vec<u8>) -> Result<usize> {
        let len = bytes.len();
        debug_assert!(len % 8 == 0);
        if self.used() + len > self.buf.len() {
            return Err(Error::RecordFull);
        }
        let ty = u32_at(&bytes, 0);
        let name_len = usize::from(bytes[9]);
        let name_off = usize::from(u16_at(&bytes, 0x0A));
        let name: Vec<u16> = (0..name_len).map(|i| u16_at(&bytes, name_off + 2 * i)).collect();
        let resident = bytes[8] == 0;
        let value: Vec<u8> = if resident {
            let vl = u32_at(&bytes, 0x10) as usize;
            let vo = usize::from(u16_at(&bytes, 0x14));
            bytes[vo..vo + vl].to_vec()
        } else {
            Vec::new()
        };
        let mut pos = self.used() - 8;
        for attr in self.attrs()? {
            let after = match attr.ty.cmp(&ty) {
                core::cmp::Ordering::Less => true,
                core::cmp::Ordering::Greater => false,
                core::cmp::Ordering::Equal => match attr.name.cmp(&name) {
                    core::cmp::Ordering::Less => true,
                    core::cmp::Ordering::Greater => false,
                    core::cmp::Ordering::Equal => {
                        if resident && !attr.non_resident && ty == AT_FILE_NAME {
                            attr.value(&self.buf) <= value.as_slice()
                        } else {
                            true
                        }
                    }
                },
            };
            if !after {
                pos = attr.at;
                break;
            }
        }
        let instance = u16_at(&self.buf, 0x28);
        put16(&mut bytes, 0x0E, instance);
        put16(&mut self.buf, 0x28, instance.wrapping_add(1));
        let used = self.used();
        self.buf.copy_within(pos..used, pos + len);
        self.buf[pos..pos + len].copy_from_slice(&bytes);
        self.set_used(used + len);
        Ok(pos)
    }
}

/// Резидентный атрибут: заголовок 0x18 (+ имя) и значение.
pub fn build_resident(ty: u32, name: &[u16], value: &[u8], indexed: bool) -> Vec<u8> {
    let name_off = 0x18;
    let value_off = align8(name_off + name.len() * 2);
    let len = align8(value_off + value.len());
    let mut b = alloc::vec![0u8; len];
    put32(&mut b, 0, ty);
    put32(&mut b, 4, len as u32);
    b[8] = 0;
    b[9] = name.len() as u8;
    put16(&mut b, 0x0A, name_off as u16);
    put32(&mut b, 0x10, value.len() as u32);
    put16(&mut b, 0x14, value_off as u16);
    b[0x16] = u8::from(indexed);
    for (i, u) in name.iter().enumerate() {
        put16(&mut b, name_off + 2 * i, *u);
    }
    b[value_off..value_off + value.len()].copy_from_slice(value);
    b
}

/// Нерезидентный атрибут с готовым списком отрезков.
#[allow(clippy::too_many_arguments)]
pub fn build_non_resident(ty: u32, name: &[u16], flags: u16, nr: &NonResident, runs: &[u8]) -> Vec<u8> {
    let header = if flags & (ATTR_COMPRESSED | ATTR_SPARSE) != 0 { 0x48 } else { 0x40 };
    let name_off = header;
    let runs_off = align8(name_off + name.len() * 2);
    let len = align8(runs_off + runs.len());
    let mut b = alloc::vec![0u8; len];
    put32(&mut b, 0, ty);
    put32(&mut b, 4, len as u32);
    b[8] = 1;
    b[9] = name.len() as u8;
    put16(&mut b, 0x0A, name_off as u16);
    put16(&mut b, 0x0C, flags);
    put64(&mut b, 0x10, nr.start_vcn);
    put64(&mut b, 0x18, nr.last_vcn);
    put16(&mut b, 0x20, runs_off as u16);
    put16(&mut b, 0x22, nr.compression_unit);
    put64(&mut b, 0x28, nr.alloc);
    put64(&mut b, 0x30, nr.size);
    put64(&mut b, 0x38, nr.init);
    if header == 0x48 {
        put64(&mut b, 0x40, nr.compressed);
    }
    for (i, u) in name.iter().enumerate() {
        put16(&mut b, name_off + 2 * i, *u);
    }
    b[runs_off..runs_off + runs.len()].copy_from_slice(runs);
    b
}

/// Пустая запись MFT: заголовок, массив исправлений, конец атрибутов.
pub fn empty_record(size: usize, number: u64, sequence: u16, flags: u16) -> Vec<u8> {
    let mut b = alloc::vec![0u8; size];
    b[0..4].copy_from_slice(b"FILE");
    let usa_count = size / STRIDE + 1;
    put16(&mut b, 4, 0x30);
    put16(&mut b, 6, usa_count as u16);
    put16(&mut b, 0x30, 1);
    put16(&mut b, 0x10, sequence);
    put16(&mut b, 0x12, 0);
    let attrs = align8(0x30 + usa_count * 2);
    put16(&mut b, 0x14, attrs as u16);
    put16(&mut b, 0x16, flags);
    put32(&mut b, 0x18, (attrs + 8) as u32);
    put32(&mut b, 0x1C, size as u32);
    put16(&mut b, 0x28, 0);
    put32(&mut b, 0x2C, number as u32);
    put32(&mut b, attrs, AT_END);
    b
}
