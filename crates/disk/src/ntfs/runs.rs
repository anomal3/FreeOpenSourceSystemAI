//! Списки отрезков (mapping pairs): где на томе лежат кластеры атрибута.
//!
//! Каждая пара — заголовок (младшие 4 бита — сколько байт в длине, старшие —
//! сколько в смещении), длина в кластерах и смещение LCN от прошлого
//! отрезка со знаком. Смещения нет — «дырка» (разреженный кусок или
//! несжатая часть единицы сжатия).

use alloc::vec::Vec;

use super::{Error, Result};

/// Отрезок: с кластера файла `vcn` — `len` кластеров, на томе с `lcn`
/// (`None` — дырка, читается нулями).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub vcn: u64,
    pub len: u64,
    pub lcn: Option<u64>,
}

fn unsigned(bytes: &[u8]) -> u64 {
    let mut value = 0u64;
    for (i, b) in bytes.iter().enumerate() {
        value |= u64::from(*b) << (8 * i);
    }
    value
}

fn signed(bytes: &[u8]) -> i64 {
    let value = unsigned(bytes);
    let bits = bytes.len() * 8;
    if bits == 0 || bits >= 64 {
        return value as i64;
    }
    let shift = 64 - bits;
    ((value << shift) as i64) >> shift
}

/// Разобрать список отрезков, начиная с кластера файла `start_vcn`.
pub fn decode(bytes: &[u8], start_vcn: u64) -> Result<Vec<Run>> {
    let mut runs = Vec::new();
    let mut at = 0usize;
    let mut vcn = start_vcn;
    let mut lcn: i64 = 0;
    while at < bytes.len() {
        let header = bytes[at];
        if header == 0 {
            break;
        }
        let len_size = usize::from(header & 0x0F);
        let off_size = usize::from(header >> 4);
        if len_size == 0 || len_size > 8 || off_size > 8 || at + 1 + len_size + off_size > bytes.len() {
            return Err(Error::Corrupt);
        }
        let length = signed(&bytes[at + 1..at + 1 + len_size]);
        if length <= 0 {
            return Err(Error::Corrupt);
        }
        let length = length as u64;
        if off_size == 0 {
            runs.push(Run { vcn, len: length, lcn: None });
        } else {
            let delta = signed(&bytes[at + 1 + len_size..at + 1 + len_size + off_size]);
            lcn = lcn.checked_add(delta).ok_or(Error::Corrupt)?;
            if lcn < 0 {
                return Err(Error::Corrupt);
            }
            runs.push(Run { vcn, len: length, lcn: Some(lcn as u64) });
        }
        vcn = vcn.checked_add(length).ok_or(Error::Corrupt)?;
        at += 1 + len_size + off_size;
    }
    Ok(runs)
}

/// Наименьшее число байт для знакового значения.
fn width(value: i64) -> usize {
    for n in 1..8 {
        let bits = n * 8;
        let min = -(1i64 << (bits - 1));
        let max = (1i64 << (bits - 1)) - 1;
        if value >= min && value <= max {
            return n;
        }
    }
    8
}

/// Слить соседние отрезки (подряд на томе или обе дырки).
pub fn normalize(runs: &mut Vec<Run>) {
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    for run in runs.drain(..) {
        if run.len == 0 {
            continue;
        }
        if let Some(last) = out.last_mut() {
            let follows = last.vcn + last.len == run.vcn;
            let joins = match (last.lcn, run.lcn) {
                (None, None) => true,
                (Some(a), Some(b)) => a + last.len == b,
                _ => false,
            };
            if follows && joins {
                last.len += run.len;
                continue;
            }
        }
        out.push(run);
    }
    *runs = out;
}

/// Записать список отрезков (с завершающим нулём).
#[must_use]
pub fn encode(runs: &[Run]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut prev: i64 = 0;
    for run in runs {
        let len_size = width(run.len as i64);
        match run.lcn {
            None => {
                out.push(len_size as u8);
                out.extend_from_slice(&run.len.to_le_bytes()[..len_size]);
            }
            Some(lcn) => {
                let delta = lcn as i64 - prev;
                let off_size = width(delta);
                out.push((len_size | (off_size << 4)) as u8);
                out.extend_from_slice(&run.len.to_le_bytes()[..len_size]);
                out.extend_from_slice(&delta.to_le_bytes()[..off_size]);
                prev = lcn as i64;
            }
        }
    }
    out.push(0);
    out
}

/// Где на томе кластер файла `vcn`: `Some(Some(lcn))`, дырка — `Some(None)`,
/// за пределами списка — `None`. Вместе с числом кластеров до конца отрезка.
#[must_use]
pub fn lookup(runs: &[Run], vcn: u64) -> Option<(Option<u64>, u64)> {
    // Отрезки отсортированы по vcn: двоичный поиск.
    let index = match runs.binary_search_by(|run| {
        if run.vcn + run.len <= vcn {
            core::cmp::Ordering::Less
        } else if run.vcn > vcn {
            core::cmp::Ordering::Greater
        } else {
            core::cmp::Ordering::Equal
        }
    }) {
        Ok(index) => index,
        Err(_) => return None,
    };
    let run = runs[index];
    let skip = vcn - run.vcn;
    Some((run.lcn.map(|lcn| lcn + skip), run.len - skip))
}

/// Сколько кластеров тома занято (без дырок).
#[must_use]
pub fn real_clusters(runs: &[Run]) -> u64 {
    runs.iter().filter(|r| r.lcn.is_some()).map(|r| r.len).sum()
}

/// Конец списка (первый vcn за последним отрезком).
#[must_use]
pub fn end(runs: &[Run]) -> u64 {
    runs.last().map_or(0, |r| r.vcn + r.len)
}

/// Отрезать всё с кластера `vcn`; вернуть отрезанное.
pub fn split_off(runs: &mut Vec<Run>, vcn: u64) -> Vec<Run> {
    let mut tail = Vec::new();
    let mut keep = Vec::with_capacity(runs.len());
    for run in runs.drain(..) {
        if run.vcn + run.len <= vcn {
            keep.push(run);
        } else if run.vcn >= vcn {
            tail.push(run);
        } else {
            let head = vcn - run.vcn;
            keep.push(Run { vcn: run.vcn, len: head, lcn: run.lcn });
            tail.push(Run { vcn, len: run.len - head, lcn: run.lcn.map(|l| l + head) });
        }
    }
    *runs = keep;
    tail
}

/// Заменить кусок `[vcn, vcn + len)` (лежащий внутри списка) отрезками `with`.
pub fn replace(runs: &mut Vec<Run>, vcn: u64, len: u64, with: &[Run]) {
    let mut tail = split_off(runs, vcn);
    let rest = split_off(&mut tail, vcn + len);
    runs.extend_from_slice(with);
    runs.extend(rest);
    normalize(runs);
}
