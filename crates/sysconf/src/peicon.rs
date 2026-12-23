//! Значок программы Windows из ресурсов PE (`.exe`, `.dll`), 23.12.
//!
//! Файл чужой, поэтому каждое число из него проверяется до того, как им
//! что-то индексируется: смещения и размеры - через `checked_*`, число
//! записей в каталогах ресурсов, глубина обхода, размер одного значка и общий
//! объём прочитанного ограничены ([`LIMIT_READ`], [`MAX_ENTRIES`],
//! [`MAX_ICON`]). Файл читается кусками через [`Source`]: целиком в память
//! 200-мегабайтный установщик не грузим, а `.rsrc` обычно лежит в хвосте.
//!
//! Что понимаем: группа значков `RT_GROUP_ICON` (первая по порядку), значки
//! `RT_ICON` как DIB 1/4/8/24/32 бит с маской AND и как PNG (256x256 у
//! современных программ, [`decode_png`]); нет разбираемого значка - `None`,
//! и «Файлы» рисуют общий значок.
//!
//! Цель фаззера - `peicon` в `crates/fuzz`.

use alloc::vec::Vec;
use core::cell::Cell;

/// Сколько байт файла разбор вправе прочитать за один вызов.
pub const LIMIT_READ: usize = 2 * 1024 * 1024;
/// Записей в одном каталоге ресурсов, которые просматриваем.
pub const MAX_ENTRIES: usize = 512;
/// Самый большой значок (DIB 256x256x32 с маской - около 270 КиБ).
pub const MAX_ICON: usize = 300 * 1024;
/// Самая большая сторона значка.
pub const MAX_SIDE: u32 = 256;
const MAX_SECTIONS: usize = 96;
const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;

/// Откуда читать байты файла.
pub trait Source {
    /// Размер файла.
    fn len(&self) -> u64;
    /// Прочитать ровно `buf.len()` байт с `at`; `false` - не вышло.
    fn read(&self, at: u64, buf: &mut [u8]) -> bool;
}

impl Source for [u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }
    fn read(&self, at: u64, buf: &mut [u8]) -> bool {
        let Ok(start) = usize::try_from(at) else { return false };
        let Some(end) = start.checked_add(buf.len()) else { return false };
        match <[u8]>::get(self, start..end) {
            Some(part) => {
                buf.copy_from_slice(part);
                true
            }
            None => false,
        }
    }
}

/// Готовый значок: точки `R G B A`, строки сверху вниз.
pub struct PeIcon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<[u8; 4]>,
}

struct Reader<'a, S: Source + ?Sized> {
    src: &'a S,
    spent: Cell<usize>,
}

impl<S: Source + ?Sized> Reader<'_, S> {
    fn bytes(&self, at: u64, n: usize) -> Option<Vec<u8>> {
        let total = self.spent.get().checked_add(n)?;
        if total > LIMIT_READ || at.checked_add(n as u64)? > self.src.len() {
            return None;
        }
        self.spent.set(total);
        let mut out = Vec::new();
        out.try_reserve_exact(n).ok()?;
        out.resize(n, 0);
        self.src.read(at, &mut out).then_some(out)
    }
    fn u16(&self, at: u64) -> Option<u32> {
        let b = self.bytes(at, 2)?;
        Some(u32::from(u16::from_le_bytes([b[0], b[1]])))
    }
    fn u32(&self, at: u64) -> Option<u32> {
        let b = self.bytes(at, 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

struct Section {
    rva: u32,
    virt: u32,
    raw: u32,
    raw_size: u32,
}

/// Значок нужного размера (`want` - сторона, в которую его будут рисовать).
#[must_use]
pub fn extract<S: Source + ?Sized>(src: &S, want: u32) -> Option<PeIcon> {
    let r = Reader { src, spent: Cell::new(0) };
    let head = r.bytes(0, 0x40)?;
    if &head[..2] != b"MZ" {
        return None;
    }
    let pe = u64::from(u32::from_le_bytes([head[0x3C], head[0x3D], head[0x3E], head[0x3F]]));
    if r.bytes(pe, 4)? != b"PE\0\0" {
        return None;
    }
    let sections_n = r.u16(pe + 6)? as usize;
    let opt_size = u64::from(r.u16(pe + 20)?);
    if sections_n == 0 || sections_n > MAX_SECTIONS || opt_size < 0x70 {
        return None;
    }
    let opt = pe + 24;
    let dirs_at = match r.u16(opt)? {
        0x10B => 0x60,
        0x20B => 0x70,
        _ => return None,
    };
    // В заголовке должен лежать каталог №2 (ресурсы).
    if opt_size < dirs_at + 3 * 8 {
        return None;
    }
    let (rsrc_rva, rsrc_size) = (r.u32(opt + dirs_at + 16)?, r.u32(opt + dirs_at + 20)?);
    if rsrc_rva == 0 || rsrc_size < 16 {
        return None;
    }
    let table = opt.checked_add(opt_size)?;
    let raw = r.bytes(table, sections_n * 40)?;
    let sections: Vec<Section> = raw
        .chunks_exact(40)
        .map(|s| {
            let u = |o: usize| u32::from_le_bytes([s[o], s[o + 1], s[o + 2], s[o + 3]]);
            Section { virt: u(8), rva: u(12), raw_size: u(16), raw: u(20) }
        })
        .collect();
    let to_file = |rva: u32| -> Option<u64> {
        sections.iter().find_map(|s| {
            let inside = rva.checked_sub(s.rva)?;
            (inside < s.raw_size.max(s.virt).min(s.raw_size)).then(|| u64::from(s.raw) + u64::from(inside))
        })
    };
    let base = to_file(rsrc_rva)?;
    let rsrc_size = u64::from(rsrc_size).min(r.src.len().saturating_sub(base));

    // Содержимое каталога: (имя или номер, смещение, подкаталог ли).
    let dir = |off: u32| -> Option<Vec<(u32, u32, bool)>> {
        let at = base.checked_add(u64::from(off))?;
        if u64::from(off) + 16 > rsrc_size {
            return None;
        }
        let named = r.u16(at + 12)? as usize;
        let ids = r.u16(at + 14)? as usize;
        let n = (named + ids).min(MAX_ENTRIES);
        if u64::from(off) + 16 + (n as u64) * 8 > rsrc_size {
            return None;
        }
        let raw = r.bytes(at + 16, n * 8)?;
        Some(
            raw.chunks_exact(8)
                .enumerate()
                .map(|(i, e)| {
                    let name = u32::from_le_bytes([e[0], e[1], e[2], e[3]]);
                    let to = u32::from_le_bytes([e[4], e[5], e[6], e[7]]);
                    // Именованные записи идут первыми и нам не нужны.
                    let id = if i < named { u32::MAX } else { name & 0xFFFF };
                    (id, to & 0x7FFF_FFFF, to & 0x8000_0000 != 0)
                })
                .collect(),
        )
    };
    // Данные листа: первый язык подкаталога `off`.
    let leaf = |off: u32| -> Option<Vec<u8>> {
        let sub = dir(off)?;
        let (_, to, is_dir) = *sub.first()?;
        if is_dir || u64::from(to) + 16 > rsrc_size {
            return None;
        }
        let entry = r.bytes(base + u64::from(to), 16)?;
        let rva = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]);
        let size = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]) as usize;
        if size == 0 || size > MAX_ICON {
            return None;
        }
        r.bytes(to_file(rva)?, size)
    };

    let top = dir(0)?;
    let sub_of = |kind: u32| top.iter().find(|(id, _, is_dir)| *id == kind && *is_dir).map(|(_, to, _)| *to);
    let groups = dir(sub_of(RT_GROUP_ICON)?)?;
    let icons = dir(sub_of(RT_ICON)?)?;
    // Первая группа (как делает Windows - с наименьшим номером).
    let group_off = groups.iter().filter(|(id, _, is_dir)| *is_dir && *id != u32::MAX).min_by_key(|(id, _, _)| *id).map(|(_, to, _)| *to)?;
    let group = leaf(group_off)?;
    if group.len() < 6 || group[2] != 1 || group[3] != 0 {
        return None;
    }
    let count = (u16::from_le_bytes([group[4], group[5]]) as usize).min(64);
    let mut cands: Vec<(u32, u32, u32)> = Vec::new(); // (сторона, бит на точку, id)
    for e in group[6..].chunks_exact(14).take(count) {
        let side = if e[0] == 0 { 256 } else { u32::from(e[0]) };
        let bits = u32::from(u16::from_le_bytes([e[6], e[7]]));
        let id = u32::from(u16::from_le_bytes([e[12], e[13]]));
        cands.push((side, bits, id));
    }
    // Лучший: наименьший не меньше `want`, при равенстве - глубже цвет.
    cands.sort_by_key(|(side, bits, _)| {
        let fits = *side >= want;
        (!fits, if fits { *side } else { MAX_SIDE - *side }, u32::MAX - *bits)
    });
    for (_, _, id) in cands.into_iter().take(4) {
        let Some((_, to, _)) = icons.iter().find(|(i, _, is_dir)| *i == id && *is_dir) else { continue };
        let Some(data) = leaf(*to) else { continue };
        // Современные программы кладут в группу значок 256x256 как PNG.
        let icon = if data.starts_with(b"\x89PNG\r\n\x1a\n") { decode_png(&data) } else { decode_dib(&data) };
        if let Some(icon) = icon {
            return Some(icon);
        }
    }
    None
}

/// PNG значка (23.12): 8 бит на канал, без чересстрочности; цвет — серый,
/// серый с альфой, палитра (с `tRNS`), RGB, RGBA. Чужой файл: размеры
/// ограничены ([`MAX_SIDE`]), распаковка — по границе ожидаемого объёма.
#[must_use]
pub fn decode_png(d: &[u8]) -> Option<PeIcon> {
    let mut at = 8usize;
    let (mut width, mut height, mut color) = (0u32, 0u32, 0u8);
    let mut seen_head = false;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    while at.checked_add(12)? <= d.len() {
        let len = u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?) as usize;
        let kind = d.get(at + 4..at + 8)?;
        let body = d.get(at + 8..at.checked_add(8)?.checked_add(len)?)?;
        match kind {
            b"IHDR" => {
                if body.len() < 13 {
                    return None;
                }
                width = u32::from_be_bytes(body[0..4].try_into().ok()?);
                height = u32::from_be_bytes(body[4..8].try_into().ok()?);
                // Только 8 бит, без чересстрочности.
                if body[8] != 8 || body[12] != 0 || body[10] != 0 || body[11] != 0 {
                    return None;
                }
                color = body[9];
                seen_head = true;
            }
            b"PLTE" => palette = body.chunks_exact(3).take(256).map(|c| [c[0], c[1], c[2]]).collect(),
            b"tRNS" => trns = body.iter().copied().take(256).collect(),
            b"IDAT" => {
                if idat.len() + body.len() > MAX_ICON {
                    return None;
                }
                idat.extend_from_slice(body);
            }
            b"IEND" => break,
            _ => {}
        }
        at = at.checked_add(12)?.checked_add(len)?;
    }
    if !seen_head || width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let channels = match color {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    let (w, h) = (width as usize, height as usize);
    let stride = w * channels;
    let want = (stride + 1) * h;
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&idat, want).ok()?;
    if raw.len() < want {
        return None;
    }
    // Снять фильтры строк (None, Sub, Up, Average, Paeth).
    let mut rows: Vec<u8> = Vec::new();
    rows.try_reserve_exact(stride * h).ok()?;
    rows.resize(stride * h, 0);
    for y in 0..h {
        let filter = raw[y * (stride + 1)];
        let line = &raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
        for x in 0..stride {
            let a = if x >= channels { rows[y * stride + x - channels] } else { 0 };
            let b = if y > 0 { rows[(y - 1) * stride + x] } else { 0 };
            let c = if y > 0 && x >= channels { rows[(y - 1) * stride + x - channels] } else { 0 };
            let add = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => {
                    let (pa, pb, pc) = (i32::from(a), i32::from(b), i32::from(c));
                    let p = pa + pb - pc;
                    let (da, db, dc) = ((p - pa).abs(), (p - pb).abs(), (p - pc).abs());
                    if da <= db && da <= dc { a } else if db <= dc { b } else { c }
                }
                _ => return None,
            };
            rows[y * stride + x] = line[x].wrapping_add(add);
        }
    }
    let mut out: Vec<[u8; 4]> = Vec::new();
    out.try_reserve_exact(w * h).ok()?;
    for i in 0..w * h {
        let px = &rows[i * channels..(i + 1) * channels];
        out.push(match color {
            0 => [px[0], px[0], px[0], 255],
            2 => [px[0], px[1], px[2], 255],
            3 => {
                let rgb = palette.get(usize::from(px[0])).copied().unwrap_or([0, 0, 0]);
                [rgb[0], rgb[1], rgb[2], trns.get(usize::from(px[0])).copied().unwrap_or(255)]
            }
            4 => [px[0], px[0], px[0], px[1]],
            _ => [px[0], px[1], px[2], px[3]],
        });
    }
    Some(PeIcon { width, height, rgba: out })
}

/// DIB значка (без файлового заголовка, высота удвоена под маску AND).
#[must_use]
pub fn decode_dib(d: &[u8]) -> Option<PeIcon> {
    let rd = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(d.get(o..o.checked_add(4)?)?.try_into().ok()?)) };
    if rd(0)? != 40 {
        return None;
    }
    let width = rd(4)?;
    let height2 = rd(8)?;
    let bits = u32::from(u16::from_le_bytes([*d.get(14)?, *d.get(15)?]));
    if rd(16)? != 0 || width == 0 || width > MAX_SIDE || height2 < 2 || height2 / 2 > MAX_SIDE {
        return None;
    }
    let height = height2 / 2;
    if !matches!(bits, 1 | 4 | 8 | 24 | 32) {
        return None;
    }
    let colors = if bits <= 8 {
        let used = rd(32)? as usize;
        let all = 1usize << bits;
        if used == 0 { all } else { used.min(all) }
    } else {
        0
    };
    let palette_at = 40usize;
    let pixels_at = palette_at.checked_add(colors * 4)?;
    let stride = ((width as usize * bits as usize + 31) / 32) * 4;
    let mask_stride = ((width as usize + 31) / 32) * 4;
    let xor_len = stride.checked_mul(height as usize)?;
    let mask_at = pixels_at.checked_add(xor_len)?;
    let mask_len = mask_stride * height as usize;
    // Маска может отсутствовать у битых файлов: тогда считаем непрозрачным.
    let has_mask = mask_at.checked_add(mask_len).is_some_and(|end| end <= d.len());
    if pixels_at.checked_add(xor_len)? > d.len() {
        return None;
    }
    let palette = |i: usize| -> [u8; 3] {
        let o = palette_at + i.min(colors.saturating_sub(1)) * 4;
        match d.get(o..o + 3) {
            Some(c) => [c[2], c[1], c[0]],
            None => [0, 0, 0],
        }
    };
    let (w, h) = (width as usize, height as usize);
    let mut out: Vec<[u8; 4]> = Vec::new();
    out.try_reserve_exact(w * h).ok()?;
    let mut any_alpha = false;
    for y in 0..h {
        let row = pixels_at + (h - 1 - y) * stride;
        let mrow = mask_at + (h - 1 - y) * mask_stride;
        for x in 0..w {
            let (rgb, alpha) = match bits {
                32 => {
                    let o = row + x * 4;
                    any_alpha |= d[o + 3] != 0;
                    ([d[o + 2], d[o + 1], d[o]], d[o + 3])
                }
                24 => {
                    let o = row + x * 3;
                    ([d[o + 2], d[o + 1], d[o]], 255)
                }
                8 => (palette(d[row + x] as usize), 255),
                4 => {
                    let b = d[row + x / 2];
                    (palette(if x % 2 == 0 { b >> 4 } else { b & 15 } as usize), 255)
                }
                _ => (palette(usize::from(d[row + x / 8] >> (7 - x % 8) & 1)), 255),
            };
            let masked = has_mask && d[mrow + x / 8] >> (7 - x % 8) & 1 != 0;
            out.push([rgb[0], rgb[1], rgb[2], if masked { 0 } else { alpha }]);
        }
    }
    // 32 бита без единой альфы - значок со старой маской, а не прозрачный.
    if bits == 32 && !any_alpha {
        for (i, p) in out.iter_mut().enumerate() {
            let (y, x) = (i / w, i % w);
            let masked = has_mask && d[mask_at + (h - 1 - y) * mask_stride + x / 8] >> (7 - x % 8) & 1 != 0;
            p[3] = if masked { 0 } else { 255 };
        }
    }
    Some(PeIcon { width, height, rgba: out })
}

/// Ключ кэша: путь, время изменения и размер - любое отличие делает запись
/// устаревшей.
#[must_use]
pub fn cache_key(path: &str, mtime: u32, size: u64) -> alloc::string::String {
    alloc::format!("{path}\u{1}{mtime}\u{1}{size}")
}

/// Образец для тестов и фаззера: PE с одним значком 2x2.
#[cfg(any(test, feature = "sample"))]
pub fn sample() -> Vec<u8> {
    let mut dib = Vec::new();
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&2u32.to_le_bytes());
    dib.extend_from_slice(&4u32.to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&[0; 24]);
    // Нижняя строка первой: синий, зелёный; потом красный, прозрачный.
    for px in [[255u8, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [9, 9, 9, 0]] {
        dib.extend_from_slice(&px);
    }
    dib.extend_from_slice(&[0; 8]); // маска 2 строки по 4 байта
    let mut group = alloc::vec![0, 0, 1, 0, 1, 0];
    group.extend_from_slice(&[2, 2, 0, 0, 1, 0, 32, 0]);
    group.extend_from_slice(&(dib.len() as u32).to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());

    // .rsrc: корень -> [3: подкаталог, 14: подкаталог] -> id -> язык -> лист.
    let mut rs = Vec::new();
    let dirh = |named: u16, ids: u16| {
        let mut h = alloc::vec![0u8; 12];
        h.extend_from_slice(&named.to_le_bytes());
        h.extend_from_slice(&ids.to_le_bytes());
        h
    };
    let ent = |id: u32, to: u32, dir: bool| {
        let mut e = id.to_le_bytes().to_vec();
        e.extend_from_slice(&(to | if dir { 0x8000_0000 } else { 0 }).to_le_bytes());
        e
    };
    // смещения: root 0 (16+16), icon-dir 32 (16+8), icon-lang 56, group-dir 80, group-lang 104,
    // листья 128, 144, данные 160...
    rs.extend(dirh(0, 2));
    rs.extend(ent(3, 32, true));
    rs.extend(ent(14, 80, true));
    rs.extend(dirh(0, 1));
    rs.extend(ent(1, 56, true));
    rs.extend(dirh(0, 1));
    rs.extend(ent(0x409, 128, false));
    rs.extend(dirh(0, 1));
    rs.extend(ent(1, 104, true));
    rs.extend(dirh(0, 1));
    rs.extend(ent(0x409, 144, false));
    assert_eq!(rs.len(), 128);
    let rva = 0x2000u32;
    let data_at = 160u32;
    rs.extend_from_slice(&(rva + data_at).to_le_bytes());
    rs.extend_from_slice(&(dib.len() as u32).to_le_bytes());
    rs.extend_from_slice(&[0; 8]);
    let group_at = data_at + dib.len() as u32;
    rs.extend_from_slice(&(rva + group_at).to_le_bytes());
    rs.extend_from_slice(&(group.len() as u32).to_le_bytes());
    rs.extend_from_slice(&[0; 8]);
    rs.extend_from_slice(&dib);
    rs.extend_from_slice(&group);

    let mut f = alloc::vec![0u8; 0x200];
    f[..2].copy_from_slice(b"MZ");
    f[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    f[0x80..0x84].copy_from_slice(b"PE\0\0");
    f[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    f[0x94..0x96].copy_from_slice(&0xE0u16.to_le_bytes());
    f[0x98..0x9A].copy_from_slice(&0x10Bu16.to_le_bytes());
    let dirs = 0x98 + 0x60;
    f[dirs + 16..dirs + 20].copy_from_slice(&rva.to_le_bytes());
    f[dirs + 20..dirs + 24].copy_from_slice(&(rs.len() as u32).to_le_bytes());
    let sec = 0x98 + 0xE0;
    f[sec + 8..sec + 12].copy_from_slice(&(rs.len() as u32).to_le_bytes());
    f[sec + 12..sec + 16].copy_from_slice(&rva.to_le_bytes());
    f[sec + 16..sec + 20].copy_from_slice(&(rs.len() as u32).to_le_bytes());
    f[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());
    f.extend(rs);
    f
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_icon() {
        let file = sample();
        let icon = extract(&file[..], 2).expect("icon");
        assert_eq!((icon.width, icon.height), (2, 2));
        // Верхняя строка: красный, прозрачный; нижняя: синий, зелёный.
        assert_eq!(icon.rgba, [[255, 0, 0, 255], [9, 9, 9, 0], [0, 0, 255, 255], [0, 255, 0, 255]]);
    }

    #[test]
    fn never_panics_on_damage() {
        let file = sample();
        for cut in 0..file.len() {
            let _ = extract(&file[..cut], 32);
        }
        for i in 0..file.len() {
            for v in [0u8, 0xFF, 0x80, 1] {
                let mut bad = file.clone();
                bad[i] = v;
                let _ = extract(&bad[..], 32);
            }
        }
    }

    /// PNG 2x2 RGBA с фильтрами None и Sub (23.12).
    fn png_sample() -> Vec<u8> {
        let mut raw = Vec::new();
        raw.push(0u8);
        raw.extend_from_slice(&[255, 0, 0, 255, 0, 255, 0, 128]);
        // Sub: каждый байт - разность с соседом слева (4 байта назад).
        raw.push(1u8);
        raw.extend_from_slice(&[0, 0, 255, 255, 10, 10, 10, 0]);
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8; 4], body: &[u8]| {
            png.extend_from_slice(&(body.len() as u32).to_be_bytes());
            png.extend_from_slice(kind);
            png.extend_from_slice(body);
            png.extend_from_slice(&[0; 4]);
        };
        chunk(b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0]);
        chunk(b"IDAT", &packed);
        chunk(b"IEND", &[]);
        png
    }

    #[test]
    fn reads_a_png_icon() {
        let icon = decode_png(&png_sample()).expect("png");
        assert_eq!((icon.width, icon.height), (2, 2));
        assert_eq!(icon.rgba[0], [255, 0, 0, 255]);
        assert_eq!(icon.rgba[1], [0, 255, 0, 128]);
        assert_eq!(icon.rgba[2], [0, 0, 255, 255]);
        // Sub: второй пиксель строки - сумма с первым.
        assert_eq!(icon.rgba[3], [10, 10, 9, 255]);
    }

    #[test]
    fn a_damaged_png_is_refused() {
        let png = png_sample();
        for cut in 0..png.len() {
            let _ = decode_png(&png[..cut]);
        }
        assert!(decode_png(b"\x89PNG\r\n\x1a\n").is_none());
    }

    #[test]
    fn not_a_pe() {
        assert!(extract(&b"hello"[..], 32).is_none());
        assert!(extract(&[][..], 32).is_none());
    }
}
