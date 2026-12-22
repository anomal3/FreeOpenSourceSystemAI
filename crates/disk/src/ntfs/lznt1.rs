//! LZNT1: распаковка сжатых файлов NTFS («Сжимать содержимое», `compact /c`).
//!
//! Единица сжатия (обычно 16 кластеров = 64 КиБ) делится на куски по 4 КиБ;
//! у каждого куска заголовок: младшие 12 бит — длина данных минус 1, бит 15 —
//! сжат ли кусок. Внутри сжатого куска — группы по восемь элементов с байтом
//! флагов: 0 — байт как есть, 1 — ссылка назад (смещение и длина делят 16
//! бит, и граница между ними сдвигается по мере того, как растёт
//! распакованная часть куска).
//!
//! Записи сжатых файлов здесь нет: запись в сжатый файл отказывает, усечение
//! до нуля делает его обычным (см. `write.rs`).

use super::{Error, Result};

const CHUNK: usize = 4096;

/// Распаковать единицу сжатия `src` в `dst`. Вернуть, сколько байт
/// получилось (остаток `dst` вызывающий заполняет нулями).
pub fn decompress(src: &[u8], dst: &mut [u8]) -> Result<usize> {
    let mut s = 0usize;
    let mut d = 0usize;
    while s + 2 <= src.len() && d < dst.len() {
        let header = u16::from_le_bytes([src[s], src[s + 1]]);
        if header == 0 {
            break;
        }
        let size = usize::from(header & 0x0FFF) + 1;
        let end = s + 2 + size;
        if end > src.len() {
            return Err(Error::Corrupt);
        }
        let chunk_start = d;
        let chunk_end = (d + CHUNK).min(dst.len());
        if header & 0x8000 == 0 {
            let take = size.min(chunk_end - d);
            dst[d..d + take].copy_from_slice(&src[s + 2..s + 2 + take]);
            d += take;
        } else {
            let mut p = s + 2;
            'chunk: while p < end && d < chunk_end {
                let flags = src[p];
                p += 1;
                for bit in 0..8 {
                    if p >= end || d >= chunk_end {
                        break 'chunk;
                    }
                    if flags & (1 << bit) == 0 {
                        dst[d] = src[p];
                        d += 1;
                        p += 1;
                    } else {
                        if p + 2 > end {
                            return Err(Error::Corrupt);
                        }
                        let token = usize::from(u16::from_le_bytes([src[p], src[p + 1]]));
                        p += 2;
                        let pos = d - chunk_start;
                        if pos == 0 {
                            return Err(Error::Corrupt);
                        }
                        let mut lg = 0u32;
                        let mut i = pos - 1;
                        while i >= 0x10 {
                            lg += 1;
                            i >>= 1;
                        }
                        let back = (token >> (12 - lg)) + 1;
                        let length = (token & (0x0FFF >> lg)) + 3;
                        if back > pos {
                            return Err(Error::Corrupt);
                        }
                        for _ in 0..length {
                            if d >= chunk_end {
                                break;
                            }
                            dst[d] = dst[d - back];
                            d += 1;
                        }
                    }
                }
            }
        }
        s = end;
        // Кусок короче 4 КиБ, а за ним есть ещё: недостающее — нули.
        if s + 2 <= src.len() && src[s] | src[s + 1] != 0 && d < chunk_end {
            dst[d..chunk_end].fill(0);
            d = chunk_end;
        }
    }
    Ok(d)
}
