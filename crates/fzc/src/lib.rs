// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! The `fzc` container (ISO plan, stage 3): one file cut into chunks of
//! (normally) 256 KiB, every chunk compressed on its own, with an index in front,
//! so that any byte range can be read without touching the rest.
//!
//! Why our own container: the release must be one ISO below GitHub's 2 GiB per
//! file and nothing may be unpacked by the user (no 7z). The installer (UEFI)
//! and the kernel (Live from a stick) read the packages straight from the
//! ISO 9660 tree, so they need random access: `pkg` reads a `.fpk` in pieces
//! and the installer streams it to the disk. The same crate writes (host,
//! feature `encode`) and reads (`no_std` + `alloc`: installer, kernel).
//!
//! # Layout (little endian)
//!
//! ```text
//!  0  "FZC1"
//!  4  u16 version (1)
//!  6  u16 method  (1 = deflate; a chunk may still be stored)
//!  8  u32 chunk size (a power of two, 4 KiB .. 16 MiB)
//! 12  u32 chunk count
//! 16  u64 original size
//! 24  u32 crc32 of the index
//! 28  u32 crc32 of bytes 0..28
//! 32  index: per chunk u32 (stored length | STORED_FLAG) and u32 crc32 of the
//!     original bytes of the chunk
//!     ...then the chunk data one after another
//! ```
//!
//! Every chunk except the last holds `chunk size` original bytes. A chunk is
//! *stored* (raw) when deflate saves too little: incompressible files (a game
//! that is already packed) cost the 8 index bytes per chunk and no CPU.
//! The crc32 is checked on every chunk read, so a flipped bit on a stick shows
//! as an error and never as silently wrong package bytes.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

/// Magic of the container.
pub const MAGIC: [u8; 4] = *b"FZC1";
/// Format version.
pub const VERSION: u16 = 1;
/// Method: raw deflate (individual chunks may be stored).
pub const METHOD_DEFLATE: u16 = 1;
/// Default chunk size.
pub const DEFAULT_CHUNK: u32 = 256 * 1024;
/// Bytes of the fixed header.
pub const HEADER_LEN: usize = 32;
/// Bytes of one index entry.
pub const ENTRY_LEN: usize = 8;
/// High bit of the stored length: the chunk is raw.
const STORED_FLAG: u32 = 1 << 31;

/// What can go wrong.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// Not an fzc file.
    BadMagic,
    /// Unknown version or method.
    Unsupported,
    /// Header or index fails its checksum or is inconsistent.
    BadHeader,
    /// The chunk data fails its checksum (flipped bit, short write).
    BadChunk(u32),
    /// A compressed chunk does not inflate to its size.
    Inflate(u32),
    /// The underlying medium failed.
    Io,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadMagic => f.write_str("not an fzc container"),
            Error::Unsupported => f.write_str("unsupported fzc version or method"),
            Error::BadHeader => f.write_str("damaged fzc header or index"),
            Error::BadChunk(n) => write!(f, "fzc chunk {n}: checksum mismatch"),
            Error::Inflate(n) => write!(f, "fzc chunk {n}: bad compressed data"),
            Error::Io => f.write_str("fzc: read error"),
        }
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// Where the container bytes come from: a file inside the ISO, a slice, ...
pub trait Source {
    /// Fill `buf` from `offset` of the container; fewer bytes is an error.
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()>;
}

impl Source for &[u8] {
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let start = usize::try_from(offset).map_err(|_| Error::Io)?;
        let end = start.checked_add(buf.len()).ok_or(Error::Io)?;
        buf.copy_from_slice(self.get(start..end).ok_or(Error::Io)?);
        Ok(())
    }
}

// ---------------------------------------------------------------- crc32 ----

const fn make_tables() -> [[u32; 256]; 8] {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            bit += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut i = 0;
    while i < 256 {
        let mut t = 1;
        while t < 8 {
            let prev = tables[t - 1][i];
            tables[t][i] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            t += 1;
        }
        i += 1;
    }
    tables
}

static TABLES: [[u32; 256]; 8] = make_tables();

/// CRC-32 (IEEE, the one of zlib and PNG), slicing by eight.
#[must_use]
pub fn crc32(data: &[u8]) -> u32 {
    let t = &TABLES;
    let mut crc = !0u32;
    let mut blocks = data.chunks_exact(8);
    for block in &mut blocks {
        let lo = u32::from_le_bytes([block[0], block[1], block[2], block[3]]) ^ crc;
        let hi = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
        crc = t[7][(lo & 0xFF) as usize]
            ^ t[6][((lo >> 8) & 0xFF) as usize]
            ^ t[5][((lo >> 16) & 0xFF) as usize]
            ^ t[4][(lo >> 24) as usize]
            ^ t[3][(hi & 0xFF) as usize]
            ^ t[2][((hi >> 8) & 0xFF) as usize]
            ^ t[1][((hi >> 16) & 0xFF) as usize]
            ^ t[0][(hi >> 24) as usize];
    }
    for &byte in blocks.remainder() {
        crc = (crc >> 8) ^ t[0][((crc ^ u32::from(byte)) & 0xFF) as usize];
    }
    !crc
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

// -------------------------------------------------------------- the reader ----

#[derive(Clone, Copy)]
struct Entry {
    /// Offset of the chunk data inside the container.
    offset: u64,
    len: u32,
    stored: bool,
    crc: u32,
}

struct Slot {
    chunk: u32,
    stamp: u64,
    len: usize,
    data: Vec<u8>,
}

/// Does the first bytes of a file look like an fzc container?
#[must_use]
pub fn is_fzc(head: &[u8]) -> bool {
    head.len() >= 4 && head[..4] == MAGIC
}

/// An opened container: the index in memory (8 + 8 bytes per chunk), a small
/// cache of decoded chunks and the inflater. The bytes come from a [`Source`]
/// that is passed to every call, so the reader owns no handle.
pub struct Reader {
    chunk_size: u32,
    size: u64,
    entries: Vec<Entry>,
    cache: Vec<Slot>,
    clock: u64,
    scratch: Vec<u8>,
    inflater: Box<DecompressorOxide>,
}

impl Reader {
    /// Parse and verify the header and the index. `cache_slots` decoded chunks
    /// are kept (at least one).
    pub fn open<S: Source>(src: &mut S, cache_slots: usize) -> Result<Self> {
        let mut head = [0u8; HEADER_LEN];
        src.read_exact_at(0, &mut head)?;
        if head[..4] != MAGIC {
            return Err(Error::BadMagic);
        }
        if crc32(&head[..28]) != le32(&head, 28) {
            return Err(Error::BadHeader);
        }
        let version = u16::from_le_bytes([head[4], head[5]]);
        let method = u16::from_le_bytes([head[6], head[7]]);
        if version != VERSION || method != METHOD_DEFLATE {
            return Err(Error::Unsupported);
        }
        let chunk_size = le32(&head, 8);
        let count = le32(&head, 12);
        let size = u64::from_le_bytes(head[16..24].try_into().map_err(|_| Error::BadHeader)?);
        if !chunk_size.is_power_of_two() || !(4096..=16 << 20).contains(&chunk_size) {
            return Err(Error::BadHeader);
        }
        if u64::from(count) != size.div_ceil(u64::from(chunk_size)) {
            return Err(Error::BadHeader);
        }
        // Индекс читается кусками и растёт вместе с тем, что источник реально
        // отдал: `count` приходит из заголовка, чью сумму может посчитать кто
        // угодно, и выделить по нему сразу `count * 8` байт (до 32 ГиБ) значило
        // бы уронить загрузчик отказом выделения памяти вместо ошибки.
        let total = count as usize * ENTRY_LEN;
        let mut raw: Vec<u8> = Vec::new();
        while raw.len() < total {
            let at = raw.len();
            let step = (total - at).min(64 * 1024);
            raw.resize(at + step, 0);
            src.read_exact_at((HEADER_LEN + at) as u64, &mut raw[at..])?;
        }
        if crc32(&raw) != le32(&head, 24) {
            return Err(Error::BadHeader);
        }
        let mut entries = Vec::with_capacity(count as usize);
        let mut offset = (HEADER_LEN + raw.len()) as u64;
        for (index, item) in raw.chunks_exact(ENTRY_LEN).enumerate() {
            let word = le32(item, 0);
            let len = word & !STORED_FLAG;
            let stored = word & STORED_FLAG != 0;
            let original = original_len(size, chunk_size, index as u32);
            if len > chunk_size || (stored && u64::from(len) != original) {
                return Err(Error::BadHeader);
            }
            entries.push(Entry { offset, len, stored, crc: le32(item, 4) });
            offset += u64::from(len);
        }
        let mut cache = Vec::new();
        for _ in 0..cache_slots.max(1) {
            cache.push(Slot { chunk: u32::MAX, stamp: 0, len: 0, data: Vec::new() });
        }
        Ok(Self {
            chunk_size,
            size,
            entries,
            cache,
            clock: 0,
            scratch: Vec::new(),
            inflater: Box::new(DecompressorOxide::new()),
        })
    }

    /// Original (uncompressed) size.
    #[must_use]
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Chunk size of this container.
    #[must_use]
    pub fn chunk_size(&self) -> u32 {
        self.chunk_size
    }

    /// Number of chunks.
    #[must_use]
    pub fn chunks(&self) -> usize {
        self.entries.len()
    }

    /// Total length of the container file (header, index, data).
    #[must_use]
    pub fn container_len(&self) -> u64 {
        self.entries.last().map_or((HEADER_LEN) as u64, |last| last.offset + u64::from(last.len))
    }

    /// Decode chunk `index` (verified) into `out`, which must hold at least its
    /// original length; returns that length.
    fn decode<S: Source>(&mut self, src: &mut S, index: u32, out: &mut [u8]) -> Result<usize> {
        let entry = self.entries[index as usize];
        let want = original_len(self.size, self.chunk_size, index) as usize;
        let out = &mut out[..want];
        if entry.stored {
            src.read_exact_at(entry.offset, out)?;
        } else {
            self.scratch.resize(entry.len as usize, 0);
            src.read_exact_at(entry.offset, &mut self.scratch)?;
            self.inflater.init();
            let (status, _, written) = decompress(
                &mut self.inflater,
                &self.scratch,
                out,
                0,
                inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
            );
            if status != TINFLStatus::Done || written != want {
                return Err(Error::Inflate(index));
            }
        }
        if crc32(out) != entry.crc {
            return Err(Error::BadChunk(index));
        }
        Ok(want)
    }

    /// Read up to `buf.len()` original bytes from `offset`; returns the count
    /// (0 at or beyond the end). Whole aligned chunks are decoded straight into
    /// `buf`, everything else goes through the chunk cache.
    pub fn read_at<S: Source>(&mut self, src: &mut S, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if offset >= self.size {
            return Ok(0);
        }
        let total = buf.len().min((self.size - offset) as usize);
        let chunk = u64::from(self.chunk_size);
        let mut done = 0usize;
        while done < total {
            let at = offset + done as u64;
            let index = (at / chunk) as u32;
            let inside = (at % chunk) as usize;
            let want = original_len(self.size, self.chunk_size, index) as usize;
            if inside == 0 && total - done >= want {
                // Whole chunk, no copy through the cache.
                self.decode(src, index, &mut buf[done..done + want])?;
                done += want;
                continue;
            }
            let slot = self.cached(src, index)?;
            let take = (want - inside).min(total - done);
            buf[done..done + take].copy_from_slice(&self.cache[slot].data[inside..inside + take]);
            done += take;
        }
        Ok(total)
    }

    /// The cache slot holding chunk `index`, decoding it when absent (the least
    /// recently used slot is replaced).
    fn cached<S: Source>(&mut self, src: &mut S, index: u32) -> Result<usize> {
        self.clock += 1;
        if let Some(found) = self.cache.iter().position(|slot| slot.chunk == index) {
            self.cache[found].stamp = self.clock;
            return Ok(found);
        }
        let victim = (0..self.cache.len()).min_by_key(|&i| self.cache[i].stamp).unwrap_or(0);
        let mut data = core::mem::take(&mut self.cache[victim].data);
        data.resize(self.chunk_size as usize, 0);
        self.cache[victim].chunk = u32::MAX;
        let len = self.decode(src, index, &mut data)?;
        let slot = &mut self.cache[victim];
        slot.data = data;
        slot.len = len;
        slot.chunk = index;
        slot.stamp = self.clock;
        Ok(victim)
    }
}

fn original_len(size: u64, chunk_size: u32, index: u32) -> u64 {
    let start = u64::from(index) * u64::from(chunk_size);
    (size - start).min(u64::from(chunk_size))
}

// -------------------------------------------------------------- the writer ----

/// One encoded chunk, ready to be assembled.
#[cfg(feature = "encode")]
pub struct EncodedChunk {
    /// Bytes as they go into the file (deflate stream or the raw chunk).
    pub data: Vec<u8>,
    pub stored: bool,
    /// crc32 of the original bytes.
    pub crc: u32,
}

/// Compress one chunk (`level` 1..=10 of miniz); falls back to stored when the
/// saving is below 1/32 - then reading costs no inflate at all.
#[cfg(feature = "encode")]
#[must_use]
pub fn encode_chunk(chunk: &[u8], level: u8) -> EncodedChunk {
    let crc = crc32(chunk);
    let packed = miniz_oxide::deflate::compress_to_vec(chunk, level);
    if packed.len() + chunk.len() / 32 < chunk.len() {
        EncodedChunk { data: packed, stored: false, crc }
    } else {
        EncodedChunk { data: chunk.to_vec(), stored: true, crc }
    }
}

/// Put the encoded chunks together into the container file.
#[cfg(feature = "encode")]
#[must_use]
pub fn assemble(size: u64, chunk_size: u32, chunks: &[EncodedChunk]) -> Vec<u8> {
    let mut index = Vec::with_capacity(chunks.len() * ENTRY_LEN);
    let mut data_len = 0usize;
    for chunk in chunks {
        let word = chunk.data.len() as u32 | if chunk.stored { STORED_FLAG } else { 0 };
        index.extend_from_slice(&word.to_le_bytes());
        index.extend_from_slice(&chunk.crc.to_le_bytes());
        data_len += chunk.data.len();
    }
    let mut out = Vec::with_capacity(HEADER_LEN + index.len() + data_len);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&METHOD_DEFLATE.to_le_bytes());
    out.extend_from_slice(&chunk_size.to_le_bytes());
    out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&crc32(&index).to_le_bytes());
    let head_crc = crc32(&out);
    out.extend_from_slice(&head_crc.to_le_bytes());
    out.extend_from_slice(&index);
    for chunk in chunks {
        out.extend_from_slice(&chunk.data);
    }
    out
}

/// Single-threaded convenience: cut, compress, assemble.
#[cfg(feature = "encode")]
#[must_use]
pub fn encode(data: &[u8], chunk_size: u32, level: u8) -> Vec<u8> {
    let chunks: Vec<EncodedChunk> = data.chunks(chunk_size as usize).map(|c| encode_chunk(c, level)).collect();
    assemble(data.len() as u64, chunk_size, &chunks)
}

#[cfg(test)]
extern crate std;

#[cfg(all(test, feature = "encode"))]
mod tests {
    use super::*;
    use alloc::vec;

    fn pseudo(len: usize, seed: u64, noise: bool) -> Vec<u8> {
        let mut state = seed | 1;
        (0..len)
            .map(|i| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                if noise { state as u8 } else { (i / 64 % 251) as u8 }
            })
            .collect()
    }

    #[test]
    fn crc32_matches_the_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        let long = pseudo(1000, 3, true);
        // The sliced loop and the bytewise tail agree with a plain bitwise crc.
        let mut crc = !0u32;
        for &b in &long {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        assert_eq!(crc32(&long), !crc);
    }

    #[test]
    fn round_trip_and_random_access_across_chunk_borders() {
        let data = pseudo(4096 * 5 + 777, 7, false);
        let file = encode(&data, 4096, 6);
        assert!(file.len() < data.len() / 2);
        let mut src: &[u8] = &file;
        let mut reader = Reader::open(&mut src, 2).unwrap();
        assert_eq!(reader.size(), data.len() as u64);
        assert_eq!(reader.chunks(), 6);
        assert_eq!(reader.container_len(), file.len() as u64);
        let mut all = vec![0u8; data.len()];
        assert_eq!(reader.read_at(&mut src, 0, &mut all).unwrap(), data.len());
        assert_eq!(all, data);
        // Reads that start and end inside chunks and cross borders.
        for &(offset, len) in &[(1usize, 5usize), (4090, 20), (4096, 4096), (4000, 9000), (data.len() - 3, 10), (8191, 2)] {
            let mut buf = vec![0u8; len];
            let got = reader.read_at(&mut src, offset as u64, &mut buf).unwrap();
            let end = (offset + len).min(data.len());
            assert_eq!(got, end - offset);
            assert_eq!(&buf[..got], &data[offset..end], "offset {offset} len {len}");
        }
        let mut buf = [0u8; 4];
        assert_eq!(reader.read_at(&mut src, data.len() as u64, &mut buf).unwrap(), 0);
    }

    #[test]
    fn incompressible_chunks_are_stored_and_cost_nothing() {
        let data = pseudo(4096 * 3, 11, true);
        let file = encode(&data, 4096, 9);
        assert_eq!(file.len(), HEADER_LEN + 3 * ENTRY_LEN + data.len());
        let mut src: &[u8] = &file;
        let mut reader = Reader::open(&mut src, 1).unwrap();
        assert!(reader.entries.iter().all(|e| e.stored));
        let mut got = vec![0u8; data.len()];
        reader.read_at(&mut src, 0, &mut got).unwrap();
        assert_eq!(got, data);
        // Mixed: a compressible chunk between two noisy ones.
        let mut mixed = pseudo(4096, 1, true);
        mixed.extend(vec![0u8; 4096]);
        mixed.extend(pseudo(100, 2, true));
        let file = encode(&mixed, 4096, 6);
        let mut src: &[u8] = &file;
        let mut reader = Reader::open(&mut src, 1).unwrap();
        assert!(reader.entries[0].stored && !reader.entries[1].stored && reader.entries[2].stored);
        let mut got = vec![0u8; mixed.len()];
        reader.read_at(&mut src, 0, &mut got).unwrap();
        assert_eq!(got, mixed);
    }

    #[test]
    fn corrupted_chunk_is_detected() {
        let data = pseudo(4096 * 3, 5, false);
        let mut file = encode(&data, 4096, 6);
        let mut src: &[u8] = &file;
        let reader = Reader::open(&mut src, 1).unwrap();
        let victim = reader.entries[1];
        drop(reader);
        let spot = victim.offset as usize + victim.len as usize / 2;
        file[spot] ^= 0x40;
        let mut src: &[u8] = &file;
        let mut reader = Reader::open(&mut src, 1).unwrap();
        let mut buf = vec![0u8; 4096];
        assert!(reader.read_at(&mut src, 0, &mut buf).is_ok(), "chunk 0 is intact");
        let err = reader.read_at(&mut src, 4096, &mut buf).unwrap_err();
        assert!(matches!(err, Error::BadChunk(1) | Error::Inflate(1)), "{err}");
        // Header damage is caught at open.
        let mut broken = encode(&data, 4096, 6);
        broken[9] ^= 1;
        let mut src: &[u8] = &broken;
        assert!(matches!(Reader::open(&mut src, 1), Err(Error::BadHeader)));
        let mut broken = encode(&data, 4096, 6);
        broken[HEADER_LEN + 2] ^= 1;
        let mut src: &[u8] = &broken;
        assert!(matches!(Reader::open(&mut src, 1), Err(Error::BadHeader)));
        let mut src: &[u8] = b"not a container at all, definitely not...";
        assert!(matches!(Reader::open(&mut src, 1), Err(Error::BadMagic)));
    }

    #[test]
    fn empty_file_and_exact_chunk_multiples() {
        let file = encode(&[], 4096, 6);
        assert_eq!(file.len(), HEADER_LEN);
        let mut src: &[u8] = &file;
        let mut reader = Reader::open(&mut src, 1).unwrap();
        assert_eq!(reader.size(), 0);
        assert_eq!(reader.chunks(), 0);
        let mut buf = [0u8; 8];
        assert_eq!(reader.read_at(&mut src, 0, &mut buf).unwrap(), 0);

        let data = pseudo(8192, 9, false);
        let file = encode(&data, 4096, 6);
        let mut src: &[u8] = &file;
        let mut reader = Reader::open(&mut src, 1).unwrap();
        assert_eq!(reader.chunks(), 2);
        let mut got = vec![0u8; 8192];
        assert_eq!(reader.read_at(&mut src, 0, &mut got).unwrap(), 8192);
        assert_eq!(got, data);
    }

    /// Speed and ratio on a real file (`FZC_BENCH_FILE=build\\pkg\\obs.fpk cargo
    /// test -p fzc --features encode --release -- --ignored --nocapture`):
    /// single thread, level 9, whole-chunk decode as the installer does it.
    #[test]
    #[ignore = "needs FZC_BENCH_FILE"]
    fn bench_real_file() {
        let Ok(path) = std::env::var("FZC_BENCH_FILE") else { return };
        let mut data = std::fs::read(path).unwrap();
        data.truncate(256 << 20);
        let started = std::time::Instant::now();
        let file = encode(&data, DEFAULT_CHUNK, 9);
        let enc = started.elapsed().as_secs_f64();
        let mut src: &[u8] = &file;
        let mut reader = Reader::open(&mut src, 1).unwrap();
        let mut out = vec![0u8; data.len()];
        let started = std::time::Instant::now();
        assert_eq!(reader.read_at(&mut src, 0, &mut out).unwrap(), data.len());
        let dec = started.elapsed().as_secs_f64();
        assert!(out == data);
        let mb = data.len() as f64 / 1e6;
        std::println!(
            "{:.0} MB -> {:.0} MB (ratio {:.3}); encode {:.1} MB/s, decode+crc {:.1} MB/s",
            mb,
            file.len() as f64 / 1e6,
            file.len() as f64 / data.len() as f64,
            mb / enc,
            mb / dec
        );
    }

    #[test]
    fn small_cache_still_serves_scattered_reads() {
        let data = pseudo(4096 * 8, 21, false);
        let file = encode(&data, 4096, 1);
        let mut src: &[u8] = &file;
        let mut reader = Reader::open(&mut src, 3).unwrap();
        for step in [5usize, 1, 7, 1, 2, 5, 6, 0, 3] {
            let mut buf = [0u8; 100];
            let offset = step * 4096 + 50;
            reader.read_at(&mut src, offset as u64, &mut buf).unwrap();
            assert_eq!(&buf[..], &data[offset..offset + 100]);
        }
    }
}
