// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! A QR code encoder that needs no heap (29.11, the panic screen).
//!
//! # Why our own
//!
//! The kernel draws a QR code with the bug tracker's link on its panic
//! screen, and at that moment the heap may be the very thing that broke. The
//! code here works on fixed arrays on the stack: byte mode only, versions 1
//! to 10 (up to 57x57 modules, 213 bytes at ECC L) and error correction L or
//! M - all a link needs. The algorithm follows ISO/IEC 18004 the way Project
//! Nayuki's reference encoder lays it out; the host tests compare whole
//! matrices with the `qrcode` Python package.

#![no_std]

/// The largest version this encoder makes.
pub const MAX_VERSION: u8 = 10;
/// Side of the largest symbol, modules.
pub const MAX_SIZE: usize = 17 + 4 * MAX_VERSION as usize;
/// Codewords of the largest symbol (data and error correction together).
const MAX_CODEWORDS: usize = 346;

/// Error correction level.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ecc {
    /// About 7 % of the symbol may be lost.
    Low,
    /// About 15 %.
    Medium,
}

impl Ecc {
    const fn index(self) -> usize {
        match self {
            Ecc::Low => 0,
            Ecc::Medium => 1,
        }
    }

    /// The two bits of the format information.
    const fn format_bits(self) -> u32 {
        match self {
            Ecc::Low => 1,
            Ecc::Medium => 0,
        }
    }
}

/// Error correction codewords per block, by level and version (index 0 unused).
const ECC_PER_BLOCK: [[u8; 11]; 2] = [
    [0, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18],
    [0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26],
];
/// Error correction blocks, by level and version.
const BLOCKS: [[u8; 11]; 2] = [
    [0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4],
    [0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5],
];

/// Why a code was not made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// The data does not fit version 10 at this level.
    TooLong,
}

/// A finished symbol: `size` x `size` modules, dark = `true`.
#[derive(Clone, Debug)]
pub struct Code {
    size: usize,
    version: u8,
    mask: u8,
    rows: [u64; MAX_SIZE],
}

impl Code {
    /// Modules per side.
    #[must_use]
    pub const fn size(&self) -> usize {
        self.size
    }

    /// Version (1..=10).
    #[must_use]
    pub const fn version(&self) -> u8 {
        self.version
    }

    /// Mask pattern chosen (0..=7).
    #[must_use]
    pub const fn mask(&self) -> u8 {
        self.mask
    }

    /// Is the module at column `x`, row `y` dark? Outside the symbol - light
    /// (the quiet zone).
    #[must_use]
    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.rows[y] >> x & 1 != 0
    }
}

/// Encode `data` in byte mode at level `ecc`, in the smallest version that
/// holds it, with the mask of the lowest penalty.
pub fn encode(data: &[u8], ecc: Ecc) -> Result<Code, Error> {
    encode_with(data, ecc, None, None)
}

/// The same with the version and/or mask fixed (tests, or a caller that wants
/// the same picture every time).
pub fn encode_with(data: &[u8], ecc: Ecc, version: Option<u8>, mask: Option<u8>) -> Result<Code, Error> {
    let version = match version {
        Some(version) if (1..=MAX_VERSION).contains(&version) && data.len() <= capacity(version, ecc) => version,
        Some(_) => return Err(Error::TooLong),
        None => (1..=MAX_VERSION).find(|&version| data.len() <= capacity(version, ecc)).ok_or(Error::TooLong)?,
    };

    // Data codewords: mode, count, bytes, terminator, padding.
    let data_len = data_codewords(version, ecc);
    let mut bits = Bits { bytes: [0; MAX_CODEWORDS], len: 0 };
    bits.push(0b0100, 4);
    bits.push(data.len() as u32, if version <= 9 { 8 } else { 16 });
    for &byte in data {
        bits.push(u32::from(byte), 8);
    }
    let room = data_len * 8;
    let terminator = (room - bits.len).min(4);
    bits.push(0, terminator as u32);
    let pad = (8 - bits.len % 8) % 8;
    bits.push(0, pad as u32);
    let mut filler = 0xEC;
    while bits.len < room {
        bits.push(filler, 8);
        filler ^= 0xEC ^ 0x11;
    }

    let mut codewords = [0u8; MAX_CODEWORDS];
    let total = interleave(&bits.bytes[..data_len], version, ecc, &mut codewords);

    let mut code = Code { size: 17 + 4 * usize::from(version), version, mask: 0, rows: [0; MAX_SIZE] };
    let mut function = [0u64; MAX_SIZE];
    draw_function_patterns(&mut code, &mut function);
    draw_codewords(&mut code, &function, &codewords[..total]);

    let mask = match mask {
        Some(mask) => mask & 7,
        None => {
            let mut best = (u32::MAX, 0u8);
            for candidate in 0..8u8 {
                let mut trial = code.clone();
                apply_mask(&mut trial, &function, candidate);
                draw_format_bits(&mut trial, &mut function, ecc, candidate);
                let score = penalty(&trial);
                if score < best.0 {
                    best = (score, candidate);
                }
            }
            best.1
        }
    };
    apply_mask(&mut code, &function, mask);
    draw_format_bits(&mut code, &mut function, ecc, mask);
    code.mask = mask;
    Ok(code)
}

/// How many bytes fit `version` at `ecc` in byte mode.
#[must_use]
pub fn capacity(version: u8, ecc: Ecc) -> usize {
    let count_bits = if version <= 9 { 8 } else { 16 };
    (data_codewords(version, ecc) * 8).saturating_sub(4 + count_bits) / 8
}

/// Modules left for codewords after the function patterns.
fn raw_data_modules(version: u8) -> usize {
    let v = usize::from(version);
    let mut result = (16 * v + 128) * v + 64;
    if v >= 2 {
        let align = v / 7 + 2;
        result -= (25 * align - 10) * align - 55;
        if v >= 7 {
            result -= 36;
        }
    }
    result
}

fn data_codewords(version: u8, ecc: Ecc) -> usize {
    let v = usize::from(version);
    raw_data_modules(version) / 8 - usize::from(ECC_PER_BLOCK[ecc.index()][v]) * usize::from(BLOCKS[ecc.index()][v])
}

/// A bit buffer, most significant bit first.
struct Bits {
    bytes: [u8; MAX_CODEWORDS],
    len: usize,
}

impl Bits {
    fn push(&mut self, value: u32, count: u32) {
        for index in (0..count).rev() {
            if value >> index & 1 != 0 {
                self.bytes[self.len / 8] |= 0x80 >> (self.len % 8);
            }
            self.len += 1;
        }
    }
}

/// Split the data into blocks, add error correction and interleave them.
/// Returns the number of codewords written to `out`.
fn interleave(data: &[u8], version: u8, ecc: Ecc, out: &mut [u8; MAX_CODEWORDS]) -> usize {
    let v = usize::from(version);
    let blocks = usize::from(BLOCKS[ecc.index()][v]);
    let ecc_len = usize::from(ECC_PER_BLOCK[ecc.index()][v]);
    let raw = raw_data_modules(version) / 8;
    let short_blocks = blocks - raw % blocks;
    let short_len = raw / blocks;
    let mut divisor = [0u8; 32];
    rs_divisor(ecc_len, &mut divisor);

    // Every block as it goes out: data, then its correction. Short blocks are
    // one data byte shorter.
    let mut table = [[0u8; 160]; 8];
    let mut at = 0usize;
    for (index, block) in table.iter_mut().enumerate().take(blocks) {
        let len = short_len - ecc_len + usize::from(index >= short_blocks);
        let part = &data[at..at + len];
        at += len;
        block[..len].copy_from_slice(part);
        let mut remainder = [0u8; 32];
        rs_remainder(part, &divisor[..ecc_len], &mut remainder[..ecc_len]);
        // The correction of a short block starts one place later in the
        // table, so the columns line up with the long blocks.
        let start = short_len - ecc_len + 1;
        block[start..start + ecc_len].copy_from_slice(&remainder[..ecc_len]);
    }
    let mut written = 0usize;
    for column in 0..=short_len {
        for (index, block) in table.iter().enumerate().take(blocks) {
            // The hole of a short block.
            if column == short_len - ecc_len && index < short_blocks {
                continue;
            }
            out[written] = block[column];
            written += 1;
        }
    }
    written
}

/// Multiply in GF(2^8) modulo x^8 + x^4 + x^3 + x^2 + 1.
fn gf_mul(x: u8, y: u8) -> u8 {
    let mut z: u32 = 0;
    for index in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11D);
        z ^= u32::from(y >> index & 1) * u32::from(x);
    }
    z as u8
}

/// The Reed-Solomon generator polynomial of `degree` (leading 1 omitted).
fn rs_divisor(degree: usize, out: &mut [u8; 32]) {
    out.fill(0);
    out[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            out[j] = gf_mul(out[j], root);
            if j + 1 < degree {
                out[j] ^= out[j + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
}

/// Reed-Solomon remainder of `data` by `divisor`.
fn rs_remainder(data: &[u8], divisor: &[u8], out: &mut [u8]) {
    out.fill(0);
    for &byte in data {
        let factor = byte ^ out[0];
        out.copy_within(1.., 0);
        let last = out.len() - 1;
        out[last] = 0;
        for (slot, &coef) in out.iter_mut().zip(divisor) {
            *slot ^= gf_mul(coef, factor);
        }
    }
}

fn set(code: &mut Code, function: &mut [u64; MAX_SIZE], x: usize, y: usize, dark: bool) {
    if dark {
        code.rows[y] |= 1 << x;
    } else {
        code.rows[y] &= !(1 << x);
    }
    function[y] |= 1 << x;
}

fn alignment_positions(version: u8, out: &mut [usize; 7]) -> usize {
    if version == 1 {
        return 0;
    }
    let v = usize::from(version);
    let count = v / 7 + 2;
    let size = 17 + 4 * v;
    let step = (v * 8 + count * 3 + 5) / (count * 4 - 4) * 2;
    out[0] = 6;
    for index in 0..count - 1 {
        out[count - 1 - index] = size - 7 - index * step;
    }
    count
}

fn draw_function_patterns(code: &mut Code, function: &mut [u64; MAX_SIZE]) {
    let size = code.size;
    for index in 0..size {
        set(code, function, 6, index, index % 2 == 0);
        set(code, function, index, 6, index % 2 == 0);
    }
    for (cx, cy) in [(3, 3), (size - 4, 3), (3, size - 4)] {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let x = cx as i32 + dx;
                let y = cy as i32 + dy;
                if (0..size as i32).contains(&x) && (0..size as i32).contains(&y) {
                    let distance = dx.abs().max(dy.abs());
                    set(code, function, x as usize, y as usize, distance != 2 && distance != 4);
                }
            }
        }
    }
    let mut positions = [0usize; 7];
    let count = alignment_positions(code.version, &mut positions);
    for i in 0..count {
        for j in 0..count {
            if (i == 0 && j == 0) || (i == 0 && j == count - 1) || (i == count - 1 && j == 0) {
                continue;
            }
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    let x = (positions[i] as i32 + dx) as usize;
                    let y = (positions[j] as i32 + dy) as usize;
                    set(code, function, x, y, dx.abs().max(dy.abs()) != 1);
                }
            }
        }
    }
    // The format areas are reserved now and written once the mask is known.
    draw_format_bits(code, function, Ecc::Medium, 0);
    if code.version >= 7 {
        let version = u32::from(code.version);
        let mut remainder = version;
        for _ in 0..12 {
            remainder = (remainder << 1) ^ ((remainder >> 11) * 0x1F25);
        }
        let bits = version << 12 | remainder;
        for index in 0..18 {
            let dark = bits >> index & 1 != 0;
            let a = size - 11 + index % 3;
            let b = index / 3;
            set(code, function, a, b, dark);
            set(code, function, b, a, dark);
        }
    }
}

fn draw_format_bits(code: &mut Code, function: &mut [u64; MAX_SIZE], ecc: Ecc, mask: u8) {
    let data = ecc.format_bits() << 3 | u32::from(mask);
    let mut remainder = data;
    for _ in 0..10 {
        remainder = (remainder << 1) ^ ((remainder >> 9) * 0x537);
    }
    let bits = (data << 10 | remainder) ^ 0x5412;
    let bit = |index: usize| bits >> index & 1 != 0;
    let size = code.size;
    for index in 0..=5 {
        set(code, function, 8, index, bit(index));
    }
    set(code, function, 8, 7, bit(6));
    set(code, function, 8, 8, bit(7));
    set(code, function, 7, 8, bit(8));
    for index in 9..15 {
        set(code, function, 14 - index, 8, bit(index));
    }
    for index in 0..8 {
        set(code, function, size - 1 - index, 8, bit(index));
    }
    for index in 8..15 {
        set(code, function, 8, size - 15 + index, bit(index));
    }
    set(code, function, 8, size - 8, true);
}

fn draw_codewords(code: &mut Code, function: &[u64; MAX_SIZE], data: &[u8]) {
    let size = code.size;
    let mut index = 0usize;
    let mut right = size as i32 - 1;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        for vertical in 0..size {
            for j in 0..2 {
                let x = (right - j) as usize;
                let upward = (right + 1) & 2 == 0;
                let y = if upward { size - 1 - vertical } else { vertical };
                if function[y] >> x & 1 == 0 && index < data.len() * 8 {
                    if data[index >> 3] >> (7 - (index & 7)) & 1 != 0 {
                        code.rows[y] |= 1 << x;
                    }
                    index += 1;
                }
            }
        }
        right -= 2;
    }
}

fn apply_mask(code: &mut Code, function: &[u64; MAX_SIZE], mask: u8) {
    for y in 0..code.size {
        for x in 0..code.size {
            let flip = match mask {
                0 => (x + y) % 2 == 0,
                1 => y % 2 == 0,
                2 => x % 3 == 0,
                3 => (x + y) % 3 == 0,
                4 => (x / 3 + y / 2) % 2 == 0,
                5 => x * y % 2 + x * y % 3 == 0,
                6 => (x * y % 2 + x * y % 3) % 2 == 0,
                _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
            };
            if flip && function[y] >> x & 1 == 0 {
                code.rows[y] ^= 1 << x;
            }
        }
    }
}

/// The penalty of ISO/IEC 18004 section 7.8.3 (lower is easier to read).
fn penalty(code: &Code) -> u32 {
    let size = code.size;
    let mut score = 0u32;
    let finder_like: [[bool; 11]; 2] = [
        [true, false, true, true, true, false, true, false, false, false, false],
        [false, false, false, false, true, false, true, true, true, false, true],
    ];
    for vertical in [false, true] {
        let at = |a: usize, b: usize| if vertical { code.dark(a, b) } else { code.dark(b, a) };
        for a in 0..size {
            let mut run = 1u32;
            for b in 1..size {
                if at(a, b) == at(a, b - 1) {
                    run += 1;
                } else {
                    if run >= 5 {
                        score += 3 + run - 5;
                    }
                    run = 1;
                }
            }
            if run >= 5 {
                score += 3 + run - 5;
            }
            for b in 0..size.saturating_sub(10) {
                for pattern in &finder_like {
                    if pattern.iter().enumerate().all(|(k, &dark)| at(a, b + k) == dark) {
                        score += 40;
                    }
                }
            }
        }
    }
    let mut dark = 0u32;
    for y in 0..size {
        for x in 0..size {
            if code.dark(x, y) {
                dark += 1;
            }
            if x + 1 < size && y + 1 < size {
                let c = code.dark(x, y);
                if code.dark(x + 1, y) == c && code.dark(x, y + 1) == c && code.dark(x + 1, y + 1) == c {
                    score += 3;
                }
            }
        }
    }
    let total = (size * size) as u32;
    let k = ((dark * 20).abs_diff(total * 10) + total - 1) / total - 1;
    score + k * 10
}

#[cfg(test)]
mod tests;
