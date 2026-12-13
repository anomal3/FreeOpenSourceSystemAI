//! RDP 8.0 bulk decompression (MS-RDPEGFX 2.2.5 and 3.1.9.1, «ZGFX»): what
//! a Windows server wraps every graphics-pipeline message in. Segments are
//! either stored (`flags` without 0x20) or compressed against a 2.5 MB
//! history shared by the whole channel: literals and matches coded with
//! the fixed prefix table of the specification.
//!
//! The history lives as long as the channel (13.12, the client side of the
//! graphics pipeline): a fresh [`Zgfx`] per channel.

use alloc::vec;
use alloc::vec::Vec;

/// `RDP_SEGMENTED_DATA` descriptors.
const SINGLE: u8 = 0xE0;
const MULTIPART: u8 = 0xE1;
/// Bulk header: compressed.
const COMPRESSED: u8 = 0x20;
/// Bulk header: type RDP8 (the low nibble).
const TYPE_RDP8: u8 = 0x04;

const HISTORY: usize = 2_500_000;
/// Most bytes one segment may produce.
const SEGMENT_MAX: usize = 65_535;

/// Prefix length, prefix code, value bits, kind (0 literal, 1 match), base.
const TOKENS: [(u32, u32, u32, u8, u32); 40] = [
    (1, 0, 8, 0, 0),
    (5, 17, 5, 1, 0),
    (5, 18, 7, 1, 32),
    (5, 19, 9, 1, 160),
    (5, 20, 10, 1, 672),
    (5, 21, 12, 1, 1696),
    (5, 24, 0, 0, 0x00),
    (5, 25, 0, 0, 0x01),
    (6, 44, 14, 1, 5792),
    (6, 45, 15, 1, 22176),
    (6, 52, 0, 0, 0x02),
    (6, 53, 0, 0, 0x03),
    (6, 54, 0, 0, 0xFF),
    (7, 92, 18, 1, 54944),
    (7, 93, 20, 1, 317_088),
    (7, 110, 0, 0, 0x04),
    (7, 111, 0, 0, 0x05),
    (7, 112, 0, 0, 0x06),
    (7, 113, 0, 0, 0x07),
    (7, 114, 0, 0, 0x08),
    (7, 115, 0, 0, 0x09),
    (7, 116, 0, 0, 0x0A),
    (7, 117, 0, 0, 0x0B),
    (7, 118, 0, 0, 0x3A),
    (7, 119, 0, 0, 0x3B),
    (7, 120, 0, 0, 0x3C),
    (7, 121, 0, 0, 0x3D),
    (7, 122, 0, 0, 0x3E),
    (7, 123, 0, 0, 0x3F),
    (7, 124, 0, 0, 0x40),
    (7, 125, 0, 0, 0x80),
    (8, 188, 20, 1, 1_365_664),
    (8, 189, 21, 1, 2_414_240),
    (8, 252, 0, 0, 0x0C),
    (8, 253, 0, 0, 0x38),
    (8, 254, 0, 0, 0x39),
    (8, 255, 0, 0, 0x66),
    (9, 380, 22, 1, 4_511_392),
    (9, 381, 23, 1, 8_705_696),
    (9, 382, 24, 1, 17_094_304),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZgfxError {
    Truncated,
    /// Not RDP8 bulk data, or a match that points nowhere.
    Corrupt,
}

/// The decompressor of one channel.
pub struct Zgfx {
    history: Vec<u8>,
    at: usize,
}

impl Default for Zgfx {
    fn default() -> Self {
        Self::new()
    }
}

/// MSB-first bit reader over a segment (zeros past its end).
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    acc: u64,
    have: u32,
    /// Bits of the segment still meaningful.
    left: u64,
}

impl Bits<'_> {
    fn get(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        while self.have < n {
            let byte = self.data.get(self.at).copied().unwrap_or(0);
            self.at += 1;
            self.acc = (self.acc << 8) | u64::from(byte);
            self.have += 8;
        }
        self.have -= n;
        self.left = self.left.saturating_sub(u64::from(n));
        let v = (self.acc >> self.have) as u32 & ((1u64 << n) - 1) as u32;
        self.acc &= (1u64 << self.have) - 1;
        v
    }
}

impl Zgfx {
    #[must_use]
    pub fn new() -> Self {
        Self { history: vec![0; HISTORY], at: 0 }
    }

    fn remember(&mut self, bytes: &[u8]) {
        let mut bytes = bytes;
        if bytes.len() > HISTORY {
            bytes = &bytes[bytes.len() - HISTORY..];
        }
        let first = (HISTORY - self.at).min(bytes.len());
        self.history[self.at..self.at + first].copy_from_slice(&bytes[..first]);
        let rest = bytes.len() - first;
        self.history[..rest].copy_from_slice(&bytes[first..]);
        self.at = (self.at + bytes.len()) % HISTORY;
    }

    /// One `RDP_SEGMENTED_DATA` (a whole message of the channel) back to
    /// the PDUs it carries.
    pub fn decompress(&mut self, data: &[u8], out: &mut Vec<u8>) -> Result<(), ZgfxError> {
        out.clear();
        let (&descriptor, rest) = data.split_first().ok_or(ZgfxError::Truncated)?;
        match descriptor {
            SINGLE => self.segment(rest, out),
            MULTIPART => {
                if rest.len() < 6 {
                    return Err(ZgfxError::Truncated);
                }
                let count = usize::from(u16::from_le_bytes([rest[0], rest[1]]));
                let total = u32::from_le_bytes([rest[2], rest[3], rest[4], rest[5]]) as usize;
                out.reserve(total.min(64 * 1024 * 1024));
                let mut at = 6;
                for _ in 0..count {
                    let size = rest.get(at..at + 4).ok_or(ZgfxError::Truncated)?;
                    let size = u32::from_le_bytes([size[0], size[1], size[2], size[3]]) as usize;
                    at += 4;
                    let segment = rest.get(at..at + size).ok_or(ZgfxError::Truncated)?;
                    at += size;
                    self.segment(segment, out)?;
                }
                if out.len() != total {
                    return Err(ZgfxError::Corrupt);
                }
                Ok(())
            }
            _ => Err(ZgfxError::Corrupt),
        }
    }

    /// One segment: bulk header, then the bytes; appended to `out`.
    fn segment(&mut self, segment: &[u8], out: &mut Vec<u8>) -> Result<(), ZgfxError> {
        let (&flags, body) = segment.split_first().ok_or(ZgfxError::Truncated)?;
        if flags & 0x0F != TYPE_RDP8 {
            return Err(ZgfxError::Corrupt);
        }
        if flags & COMPRESSED == 0 {
            out.extend_from_slice(body);
            self.remember(body);
            return Ok(());
        }
        let (&pad, coded) = body.split_last().ok_or(ZgfxError::Truncated)?;
        let total_bits = (coded.len() as u64 * 8).checked_sub(u64::from(pad)).ok_or(ZgfxError::Corrupt)?;
        let start = out.len();
        let mut bits = Bits { data: coded, at: 0, acc: 0, have: 0, left: total_bits };
        while bits.left > 0 {
            let mut prefix = 0u32;
            let mut have = 0u32;
            let mut found = None;
            for &(len, code, value_bits, kind, base) in &TOKENS {
                while have < len {
                    prefix = (prefix << 1) | bits.get(1);
                    have += 1;
                }
                if prefix == code {
                    found = Some((value_bits, kind, base));
                    break;
                }
            }
            let Some((value_bits, kind, base)) = found else { return Err(ZgfxError::Corrupt) };
            if kind == 0 {
                let byte = (base + bits.get(value_bits)) as u8;
                self.history[self.at] = byte;
                self.at = (self.at + 1) % HISTORY;
                out.push(byte);
            } else {
                let distance = (base + bits.get(value_bits)) as usize;
                if distance != 0 {
                    let count = if bits.get(1) == 0 {
                        3
                    } else {
                        let mut count = 4usize;
                        let mut extra = 2u32;
                        while bits.get(1) == 1 {
                            count *= 2;
                            extra += 1;
                            if extra > 16 {
                                return Err(ZgfxError::Corrupt);
                            }
                        }
                        count + bits.get(extra) as usize
                    };
                    if distance > HISTORY || out.len() - start + count > SEGMENT_MAX {
                        return Err(ZgfxError::Corrupt);
                    }
                    // Byte by byte: a match may overlap what it produces.
                    let mut from = (self.at + HISTORY - distance) % HISTORY;
                    for _ in 0..count {
                        let byte = self.history[from];
                        from = (from + 1) % HISTORY;
                        self.history[self.at] = byte;
                        self.at = (self.at + 1) % HISTORY;
                        out.push(byte);
                    }
                } else {
                    // Stored bytes: aligned to the next byte of the input.
                    let count = bits.get(15) as usize;
                    bits.left = bits.left.saturating_sub(u64::from(bits.have));
                    bits.have = 0;
                    bits.acc = 0;
                    let raw = coded.get(bits.at..bits.at + count).ok_or(ZgfxError::Truncated)?;
                    bits.at += count;
                    bits.left = bits.left.saturating_sub(8 * count as u64);
                    out.extend_from_slice(raw);
                    self.remember(raw);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOX: &[u8] = b"The quick brown fox jumps over the lazy dog";

    #[test]
    fn spec_fox_single_and_multipart() {
        let mut single = alloc::vec![0xE0, 0x04];
        single.extend_from_slice(FOX);
        let mut z = Zgfx::new();
        let mut out = Vec::new();
        z.decompress(&single, &mut out).unwrap();
        assert_eq!(out, FOX);
        // MS-RDPEGFX 4.1: three segments, the last one compressed.
        let multi: &[u8] = b"\xE1\x03\x00\x2B\x00\x00\x00\x11\x00\x00\x00\x04\x54\x68\x65\x20\x71\x75\x69\x63\x6B\x20\x62\x72\x6F\x77\x6E\x20\x0E\x00\x00\x00\x04\x66\x6F\x78\x20\x6A\x75\x6D\x70\x73\x20\x6F\x76\x65\x10\x00\x00\x00\x24\x39\x08\x0E\x91\xF8\xD8\x61\x3D\x1E\x44\x06\x43\x79\x9C\x02";
        let mut z = Zgfx::new();
        z.decompress(multi, &mut out).unwrap();
        assert_eq!(out, FOX);
    }

    #[test]
    fn our_server_segments() {
        let big: Vec<u8> = (0..200_000u32).map(|i| (i * 7) as u8).collect();
        let mut z = Zgfx::new();
        let mut out = Vec::new();
        z.decompress(&rdp::gfx::segmented(&big), &mut out).unwrap();
        assert_eq!(out, big);
    }
}
