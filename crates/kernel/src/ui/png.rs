//! PNG for the clipboard and screenshots (28.11, «Ножницы»).
//!
//! * [`encode`] - 8-bit RGB or RGBA, every row filtered by the filter that
//!   gives the smallest sum (None / Sub / Up / Paeth, the usual heuristic),
//!   zlib with LZ77 (hash chains, 32 KiB window) and the fixed Huffman codes
//!   of DEFLATE. A desktop picture is mostly flat colour and text: the
//!   filtered rows are long runs of zeros, and fixed codes lose only a few
//!   per cent against dynamic ones there. 2560x1440 encodes in well under a
//!   second.
//! * [`decode`] - any conforming PNG of bit depth 8 (grey, RGB, palette,
//!   grey+alpha, RGBA; no interlace), with a full inflate (stored, fixed and
//!   dynamic blocks). Needed for an image a Wayland client puts on the
//!   clipboard (its size), for `image/bmp` (Wine's CF_DIB) and for the
//!   `clip check` of the test stand, which compares the clipboard's pixels
//!   with the desktop.
//! * [`bmp`] - a 32-bit bottom-up BMP of a decoded picture.

use alloc::vec::Vec;

/// A decoded picture: RGBA, 4 bytes a pixel, rows top first.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Picture {
    /// `(r, g, b, a)` at `x, y`.
    #[must_use]
    pub fn get(&self, x: u32, y: u32) -> Option<(u8, u8, u8, u8)> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        Some((self.rgba[at], self.rgba[at + 1], self.rgba[at + 2], self.rgba[at + 3]))
    }
}

// ---------------------------------------------------------------------------
// CRC-32 and Adler-32
// ---------------------------------------------------------------------------

const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

static CRC_TABLE: [u32; 256] = crc_table();

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for part in parts {
        for &byte in *part {
            c = CRC_TABLE[((c ^ u32::from(byte)) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    c ^ 0xFFFF_FFFF
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

// ---------------------------------------------------------------------------
// Encoder
// ---------------------------------------------------------------------------

/// Encode a `width` x `height` picture, `channels` 3 (RGB) or 4 (RGBA);
/// `row(y, out)` fills row `y` (`width * channels` bytes). `None` - out of
/// memory or a bad size.
pub fn encode(width: u32, height: u32, channels: u32, mut row: impl FnMut(u32, &mut [u8])) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || !(channels == 3 || channels == 4) {
        return None;
    }
    let stride = width as usize * channels as usize;
    let bpp = channels as usize;
    let total = (stride + 1).checked_mul(height as usize)?;
    let mut filtered: Vec<u8> = Vec::new();
    filtered.try_reserve_exact(total).ok()?;
    let mut prev: Vec<u8> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let mut trial: Vec<u8> = Vec::new();
    let mut best: Vec<u8> = Vec::new();
    for buf in [&mut prev, &mut cur, &mut trial, &mut best] {
        buf.try_reserve_exact(stride).ok()?;
        buf.resize(stride, 0);
    }
    for y in 0..height {
        row(y, &mut cur);
        let mut best_kind = 0u8;
        let mut best_sum = u64::MAX;
        for kind in 0..5u8 {
            if y == 0 && (kind == 2 || kind == 4) {
                continue;
            }
            let mut sum = 0u64;
            for i in 0..stride {
                let a = if i >= bpp { cur[i - bpp] } else { 0 };
                let b = prev[i];
                let c = if i >= bpp { prev[i - bpp] } else { 0 };
                let x = cur[i];
                let v = match kind {
                    0 => x,
                    1 => x.wrapping_sub(a),
                    2 => x.wrapping_sub(b),
                    3 => x.wrapping_sub(((u16::from(a) + u16::from(b)) / 2) as u8),
                    _ => x.wrapping_sub(paeth(a, b, c)),
                };
                trial[i] = v;
                sum += u64::from((v as i8).unsigned_abs());
            }
            if sum < best_sum {
                best_sum = sum;
                best_kind = kind;
                core::mem::swap(&mut best, &mut trial);
            }
        }
        filtered.push(best_kind);
        filtered.extend_from_slice(&best);
        core::mem::swap(&mut prev, &mut cur);
    }
    drop((prev, cur, trial, best));

    let deflated = deflate(&filtered)?;
    let adler = adler32(&filtered);
    drop(filtered);

    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(deflated.len() + 2 + 4 + 64).ok()?;
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = if channels == 4 { 6 } else { 2 };
    chunk(&mut out, b"IHDR", &[&ihdr]);
    // zlib: CMF 0x78 (deflate, 32 KiB window), FLG 0x01 (fastest, check ok).
    let adler = adler.to_be_bytes();
    chunk(&mut out, b"IDAT", &[&[0x78, 0x01], &deflated, &adler]);
    chunk(&mut out, b"IEND", &[]);
    Some(out)
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], parts: &[&[u8]]) {
    let len: usize = parts.iter().map(|part| part.len()).sum();
    out.extend_from_slice(&(len as u32).to_be_bytes());
    out.extend_from_slice(kind);
    for part in parts {
        out.extend_from_slice(part);
    }
    let mut all: Vec<&[u8]> = Vec::with_capacity(parts.len() + 1);
    all.push(kind);
    all.extend_from_slice(parts);
    out.extend_from_slice(&crc32(&all).to_be_bytes());
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let pa = (p - i16::from(a)).abs();
    let pb = (p - i16::from(b)).abs();
    let pc = (p - i16::from(c)).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Bits out, least significant first (DEFLATE's order).
struct BitOut {
    out: Vec<u8>,
    acc: u64,
    bits: u32,
}

impl BitOut {
    fn put(&mut self, value: u32, count: u32) {
        self.acc |= u64::from(value) << self.bits;
        self.bits += count;
        while self.bits >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.bits -= 8;
        }
    }

    /// A Huffman code: written most significant bit first.
    fn code(&mut self, code: u32, len: u32) {
        let mut rev = 0;
        for i in 0..len {
            rev |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(rev, len);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

/// Fixed literal/length code of `sym` (0..=287): (code, length).
const fn fixed_lit(sym: u32) -> (u32, u32) {
    match sym {
        0..=143 => (0x30 + sym, 8),
        144..=255 => (0x190 + sym - 144, 9),
        256..=279 => (sym - 256, 7),
        _ => (0xC0 + sym - 280, 8),
    }
}

const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

const WINDOW: usize = 32 * 1024;
const HASH_BITS: u32 = 15;
const MAX_CHAIN: u32 = 16;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;

fn hash3(data: &[u8], at: usize) -> usize {
    let v = u32::from(data[at]) | u32::from(data[at + 1]) << 8 | u32::from(data[at + 2]) << 16;
    (v.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
}

/// Raw DEFLATE of `data`: one final block with the fixed codes.
fn deflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve(data.len() / 8 + 1024).ok()?;
    let mut bits = BitOut { out, acc: 0, bits: 0 };
    bits.put(1, 1); // BFINAL
    bits.put(1, 2); // BTYPE = 01, fixed codes
    let mut head: Vec<u32> = Vec::new();
    head.try_reserve_exact(1 << HASH_BITS).ok()?;
    head.resize(1 << HASH_BITS, u32::MAX);
    let mut prev: Vec<u32> = Vec::new();
    prev.try_reserve_exact(WINDOW).ok()?;
    prev.resize(WINDOW, u32::MAX);
    let insert = |head: &mut Vec<u32>, prev: &mut Vec<u32>, at: usize| {
        if at + MIN_MATCH <= data.len() {
            let h = hash3(data, at);
            prev[at % WINDOW] = head[h];
            head[h] = at as u32;
        }
    };
    let mut at = 0usize;
    while at < data.len() {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        if at + MIN_MATCH <= data.len() {
            let h = hash3(data, at);
            let mut cand = head[h];
            let mut chain = 0;
            let limit = (data.len() - at).min(MAX_MATCH);
            while cand != u32::MAX && chain < MAX_CHAIN {
                let c = cand as usize;
                if c >= at || at - c > WINDOW {
                    break;
                }
                if data[c + best_len.min(limit - 1)] == data[at + best_len.min(limit - 1)] {
                    let mut len = 0;
                    while len < limit && data[c + len] == data[at + len] {
                        len += 1;
                    }
                    if len > best_len {
                        best_len = len;
                        best_dist = at - c;
                        if len == limit {
                            break;
                        }
                    }
                }
                let next = prev[c % WINDOW];
                if next != u32::MAX && next as usize >= c {
                    break;
                }
                cand = next;
                chain += 1;
            }
        }
        if best_len >= MIN_MATCH {
            let li = LEN_BASE.iter().rposition(|&base| usize::from(base) <= best_len).unwrap_or(0);
            let (code, len) = fixed_lit(257 + li as u32);
            bits.code(code, len);
            if LEN_EXTRA[li] > 0 {
                bits.put((best_len - usize::from(LEN_BASE[li])) as u32, u32::from(LEN_EXTRA[li]));
            }
            let di = DIST_BASE.iter().rposition(|&base| usize::from(base) <= best_dist).unwrap_or(0);
            bits.code(di as u32, 5);
            if DIST_EXTRA[di] > 0 {
                bits.put((best_dist - usize::from(DIST_BASE[di])) as u32, u32::from(DIST_EXTRA[di]));
            }
            // Long runs: hash only their start and end - inserting every
            // position of a 258-byte run of zeros costs time and finds
            // nothing better.
            if best_len <= 32 {
                for p in at..at + best_len {
                    insert(&mut head, &mut prev, p);
                }
            } else {
                insert(&mut head, &mut prev, at);
                for p in at + best_len - 3..at + best_len {
                    insert(&mut head, &mut prev, p);
                }
            }
            at += best_len;
        } else {
            let (code, len) = fixed_lit(u32::from(data[at]));
            bits.code(code, len);
            insert(&mut head, &mut prev, at);
            at += 1;
        }
        if bits.out.len() + 64 > bits.out.capacity() && bits.out.try_reserve(bits.out.len() / 2 + 4096).is_err() {
            return None;
        }
    }
    let (code, len) = fixed_lit(256);
    bits.code(code, len);
    Some(bits.finish())
}

// ---------------------------------------------------------------------------
// Decoder
// ---------------------------------------------------------------------------

/// Width and height from the header only.
#[must_use]
pub fn size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(png[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Decode a PNG (bit depth 8, no interlace) to RGBA.
pub fn decode(png: &[u8]) -> Result<Picture, &'static str> {
    let (width, height) = size(png).ok_or("not a PNG")?;
    let depth = png[24];
    let color = png[25];
    if depth != 8 {
        return Err("only 8-bit PNG");
    }
    if png[28] != 0 {
        return Err("interlaced PNG");
    }
    let channels: usize = match color {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err("bad colour type"),
    };
    let mut palette: Vec<[u8; 4]> = Vec::new();
    let mut zdata: Vec<u8> = Vec::new();
    let mut at = 8;
    while at + 12 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().map_err(|_| "bad chunk")?) as usize;
        let kind = &png[at + 4..at + 8];
        let body = png.get(at + 8..at + 8 + len).ok_or("truncated PNG")?;
        match kind {
            b"PLTE" => palette = body.chunks_exact(3).map(|c| [c[0], c[1], c[2], 255]).collect(),
            b"tRNS" if color == 3 => {
                for (entry, &alpha) in palette.iter_mut().zip(body) {
                    entry[3] = alpha;
                }
            }
            b"IDAT" => {
                zdata.try_reserve(len).map_err(|_| "out of memory")?;
                zdata.extend_from_slice(body);
            }
            b"IEND" => break,
            _ => {}
        }
        at += 12 + len;
    }
    if zdata.len() < 2 || zdata[0] & 0x0F != 8 {
        return Err("bad zlib stream");
    }
    let stride = width as usize * channels;
    let expected = (stride + 1).checked_mul(height as usize).ok_or("too big")?;
    let mut raw = inflate(&zdata[2..], expected)?;
    drop(zdata);
    if raw.len() < expected {
        return Err("short image data");
    }
    // Unfilter in place.
    let bpp = channels;
    for y in 0..height as usize {
        let base = y * (stride + 1);
        let kind = raw[base];
        for i in 0..stride {
            let a = if i >= bpp { raw[base + 1 + i - bpp] } else { 0 };
            let b = if y > 0 { raw[base - stride - 1 + 1 + i] } else { 0 };
            let c = if y > 0 && i >= bpp { raw[base - stride - 1 + 1 + i - bpp] } else { 0 };
            let x = raw[base + 1 + i];
            raw[base + 1 + i] = match kind {
                0 => x,
                1 => x.wrapping_add(a),
                2 => x.wrapping_add(b),
                3 => x.wrapping_add(((u16::from(a) + u16::from(b)) / 2) as u8),
                4 => x.wrapping_add(paeth(a, b, c)),
                _ => return Err("bad filter"),
            };
        }
    }
    let mut rgba: Vec<u8> = Vec::new();
    rgba.try_reserve_exact(width as usize * height as usize * 4).map_err(|_| "out of memory")?;
    for y in 0..height as usize {
        let line = &raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
        for px in line.chunks_exact(channels) {
            let pixel = match color {
                0 => [px[0], px[0], px[0], 255],
                2 => [px[0], px[1], px[2], 255],
                3 => *palette.get(usize::from(px[0])).unwrap_or(&[0, 0, 0, 255]),
                4 => [px[0], px[0], px[0], px[1]],
                _ => [px[0], px[1], px[2], px[3]],
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    Ok(Picture { width, height, rgba })
}

/// A 32-bit bottom-up BMP (BITMAPINFOHEADER, BI_RGB) of `picture`:
/// `image/bmp` for Wine (CF_DIB).
#[must_use]
pub fn bmp(picture: &Picture) -> Option<Vec<u8>> {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let pixels = w.checked_mul(h)?.checked_mul(4)?;
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(54 + pixels).ok()?;
    let file_size = (54 + pixels) as u32;
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(pixels as u32).to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for y in (0..h).rev() {
        for px in picture.rgba[y * w * 4..(y + 1) * w * 4].chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Inflate (RFC 1951)
// ---------------------------------------------------------------------------

struct BitIn<'a> {
    data: &'a [u8],
    at: usize,
    acc: u64,
    bits: u32,
}

impl BitIn<'_> {
    fn need(&mut self, count: u32) -> Result<(), &'static str> {
        while self.bits < count {
            let byte = *self.data.get(self.at).ok_or("truncated deflate stream")?;
            self.at += 1;
            self.acc |= u64::from(byte) << self.bits;
            self.bits += 8;
        }
        Ok(())
    }

    fn get(&mut self, count: u32) -> Result<u32, &'static str> {
        if count == 0 {
            return Ok(0);
        }
        self.need(count)?;
        let value = (self.acc & ((1u64 << count) - 1)) as u32;
        self.acc >>= count;
        self.bits -= count;
        Ok(value)
    }
}

/// A canonical Huffman decoding table: a 9-bit fast lookup plus counts and
/// symbols for longer codes.
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
    /// `fast[bits9]` = symbol << 4 | length, 0 - not a short code.
    fast: Vec<u16>,
}

const FAST_BITS: u32 = 9;

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Self, &'static str> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            counts[usize::from(len)] += 1;
        }
        counts[0] = 0;
        let mut offs = [0u16; 16];
        for len in 1..16 {
            offs[len] = offs[len - 1] + counts[len - 1];
        }
        let mut symbols = alloc::vec![0u16; lengths.len()];
        for (sym, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbols[usize::from(offs[usize::from(len)])] = sym as u16;
                offs[usize::from(len)] += 1;
            }
        }
        let mut fast = alloc::vec![0u16; 1 << FAST_BITS];
        // Canonical codes for the fast table.
        let mut code = 0u32;
        let mut index = 0usize;
        for len in 1..=FAST_BITS as usize {
            for _ in 0..counts[len] {
                let sym = symbols[index];
                index += 1;
                // Reverse `code` (len bits) to the stream's order.
                let mut rev = 0u32;
                for i in 0..len {
                    rev |= ((code >> i) & 1) << (len - 1 - i);
                }
                let mut fill = rev as usize;
                while fill < (1 << FAST_BITS) {
                    fast[fill] = (sym << 4) | len as u16;
                    fill += 1 << len;
                }
                code += 1;
            }
            code <<= 1;
        }
        Ok(Self { counts, symbols, fast })
    }

    fn decode(&self, bits: &mut BitIn<'_>) -> Result<u16, &'static str> {
        // Fast path: enough bits buffered (or available) for a table look.
        let _ = bits.need(FAST_BITS);
        let peek = (bits.acc & ((1 << FAST_BITS) - 1)) as usize;
        let entry = self.fast[peek];
        let len = u32::from(entry & 0xF);
        if len != 0 && len <= bits.bits {
            bits.acc >>= len;
            bits.bits -= len;
            return Ok(entry >> 4);
        }
        // Slow path, bit by bit (puff's way).
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.get(1)? as i32;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err("bad Huffman code")
    }
}

/// Inflate a raw DEFLATE stream; `hint` - the expected size.
pub fn inflate(data: &[u8], hint: usize) -> Result<Vec<u8>, &'static str> {
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(hint).map_err(|_| "out of memory")?;
    let mut bits = BitIn { data, at: 0, acc: 0, bits: 0 };
    let mut fixed: Option<(Huffman, Huffman)> = None;
    loop {
        let last = bits.get(1)?;
        match bits.get(2)? {
            0 => {
                // Stored: to a byte boundary, LEN, NLEN, bytes.
                let drop_bits = bits.bits % 8;
                bits.get(drop_bits)?;
                let len = bits.get(16)? as usize;
                let nlen = bits.get(16)? as usize;
                if len != !nlen & 0xFFFF {
                    return Err("bad stored block");
                }
                for _ in 0..len {
                    out.push(bits.get(8)? as u8);
                }
            }
            1 => {
                if fixed.is_none() {
                    let mut lengths = [0u8; 288];
                    for (sym, len) in lengths.iter_mut().enumerate() {
                        *len = match sym {
                            0..=143 => 8,
                            144..=255 => 9,
                            256..=279 => 7,
                            _ => 8,
                        };
                    }
                    fixed = Some((Huffman::new(&lengths)?, Huffman::new(&[5u8; 30])?));
                }
                let (lit, dist) = fixed.as_ref().ok_or("no table")?;
                codes(&mut bits, &mut out, lit, dist)?;
            }
            2 => {
                let hlit = bits.get(5)? as usize + 257;
                let hdist = bits.get(5)? as usize + 1;
                let hclen = bits.get(4)? as usize + 4;
                const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut cl = [0u8; 19];
                for &slot in ORDER.iter().take(hclen) {
                    cl[slot] = bits.get(3)? as u8;
                }
                let clh = Huffman::new(&cl)?;
                let mut lengths = alloc::vec![0u8; hlit + hdist];
                let mut i = 0;
                while i < hlit + hdist {
                    let sym = clh.decode(&mut bits)?;
                    let (value, repeat) = match sym {
                        0..=15 => (sym as u8, 1),
                        16 => (*lengths.get(i.wrapping_sub(1)).ok_or("repeat of nothing")?, 3 + bits.get(2)? as usize),
                        17 => (0, 3 + bits.get(3)? as usize),
                        _ => (0, 11 + bits.get(7)? as usize),
                    };
                    if i + repeat > lengths.len() {
                        return Err("too many code lengths");
                    }
                    for slot in &mut lengths[i..i + repeat] {
                        *slot = value;
                    }
                    i += repeat;
                }
                let lit = Huffman::new(&lengths[..hlit])?;
                let dist = Huffman::new(&lengths[hlit..])?;
                codes(&mut bits, &mut out, &lit, &dist)?;
            }
            _ => return Err("bad block type"),
        }
        if last == 1 {
            return Ok(out);
        }
    }
}

fn codes(bits: &mut BitIn<'_>, out: &mut Vec<u8>, lit: &Huffman, dist: &Huffman) -> Result<(), &'static str> {
    loop {
        let sym = lit.decode(bits)?;
        match sym {
            0..=255 => {
                if out.len() == out.capacity() {
                    out.try_reserve(out.len() / 2 + 4096).map_err(|_| "out of memory")?;
                }
                out.push(sym as u8);
            }
            256 => return Ok(()),
            _ => {
                let li = usize::from(sym - 257);
                if li >= 29 {
                    return Err("bad length code");
                }
                let len = usize::from(LEN_BASE[li]) + bits.get(u32::from(LEN_EXTRA[li]))? as usize;
                let di = usize::from(dist.decode(bits)?);
                if di >= 30 {
                    return Err("bad distance code");
                }
                let distance = usize::from(DIST_BASE[di]) + bits.get(u32::from(DIST_EXTRA[di]))? as usize;
                if distance > out.len() {
                    return Err("distance too far back");
                }
                if out.len() + len > out.capacity() {
                    out.try_reserve(out.len() / 2 + len + 4096).map_err(|_| "out of memory")?;
                }
                let start = out.len() - distance;
                for k in 0..len {
                    let byte = out[start + k];
                    out.push(byte);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let (w, h) = (37u32, 23u32);
        let pixel = |x: u32, y: u32| [(x * 7) as u8, (y * 11) as u8, if (x / 5 + y / 3) % 2 == 0 { 200 } else { 30 }];
        let png = encode(w, h, 3, |y, row| {
            for x in 0..w {
                row[x as usize * 3..x as usize * 3 + 3].copy_from_slice(&pixel(x, y));
            }
        })
        .unwrap();
        assert_eq!(size(&png), Some((w, h)));
        let picture = decode(&png).unwrap();
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = pixel(x, y);
                assert_eq!(picture.get(x, y), Some((r, g, b, 255)));
            }
        }
    }
}
