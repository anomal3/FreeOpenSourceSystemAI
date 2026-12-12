//! Screen pixels → TS_BITMAP_DATA rectangles of a bitmap update.
//!
//! Two encodings for 32 bpp:
//! * **planar** (MS-RDPEGDI 2.2.2.5.1) with RLE and no alpha plane — the
//!   lossless codec every RDP client has for 32-bit bitmap updates; a desktop
//!   with flat areas shrinks 5-30 times;
//! * **uncompressed** — rows bottom-up, BGRX; the fallback and the reference.
//!
//! Pixels come as `u32` `0x00RRGGBB` (the little-endian BGRX of RDP).

use alloc::vec::Vec;

use crate::pdu::Out;

/// A rectangle of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

/// Encoded TS_BITMAP_DATA of one rectangle.
#[must_use]
pub fn encode(rect: Rect, frame: &[u32], stride: usize, planar: bool) -> Vec<u8> {
    let data = if planar { planar_rle(rect, frame, stride) } else { uncompressed(rect, frame, stride) };
    let mut out = Out::default();
    out.u16(rect.x)
        .u16(rect.y)
        .u16(rect.x + rect.w - 1)
        .u16(rect.y + rect.h - 1)
        .u16(rect.w)
        .u16(rect.h)
        .u16(32)
        .u16(if planar { 0x0001 | 0x0400 } else { 0 })
        .u16(data.len() as u16)
        .bytes(&data);
    out.0
}

/// TS_UPDATE_BITMAP_DATA around already encoded rectangles.
#[must_use]
pub fn update(rects: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Out::default();
    out.u16(1).u16(rects.len() as u16);
    for rect in rects {
        out.bytes(rect);
    }
    out.0
}

fn rows(rect: Rect, frame: &[u32], stride: usize) -> impl Iterator<Item = &[u32]> {
    rows_in(rect, frame, stride, false)
}

/// Rows of `rect`, bottom-up (bitmap updates) or top-down (the planar codec
/// of the graphics pipeline, 12.12).
fn rows_in(rect: Rect, frame: &[u32], stride: usize, top_down: bool) -> impl Iterator<Item = &[u32]> {
    let h = usize::from(rect.h);
    (0..h).map(move |i| if top_down { i } else { h - 1 - i }).map(move |row| {
        let start = (usize::from(rect.y) + row) * stride + usize::from(rect.x);
        &frame[start..start + usize::from(rect.w)]
    })
}

fn uncompressed(rect: Rect, frame: &[u32], stride: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(usize::from(rect.w) * usize::from(rect.h) * 4);
    for row in rows(rect, frame, stride) {
        for &pixel in row {
            out.extend_from_slice(&(pixel | 0xFF00_0000).to_le_bytes());
        }
    }
    out
}

/// Planar: header (RLE, no alpha), then the R, G and B planes, each delta-
/// coded against the previous scanline and run-length encoded. Scanlines go
/// bottom-up, as in every bitmap update.
fn planar_rle(rect: Rect, frame: &[u32], stride: usize) -> Vec<u8> {
    planar_rows(rect, frame, stride, false)
}

/// Planar for the graphics pipeline (`RDPGFX_CODECID_PLANAR`): the same
/// stream with scanlines top-down (12.12).
#[must_use]
pub fn planar_top_down(rect: Rect, frame: &[u32], stride: usize) -> Vec<u8> {
    planar_rows(rect, frame, stride, true)
}

fn planar_rows(rect: Rect, frame: &[u32], stride: usize, top_down: bool) -> Vec<u8> {
    let w = usize::from(rect.w);
    let mut out = Vec::with_capacity(w * usize::from(rect.h));
    out.push(0x10 | 0x20);
    let mut line = vec![0u8; w];
    let mut previous = vec![0u8; w];
    let mut delta = vec![0u8; w];
    for shift in [16u32, 8, 0] {
        for (index, row) in rows_in(rect, frame, stride, top_down).enumerate() {
            for (dst, &pixel) in line.iter_mut().zip(row) {
                *dst = (pixel >> shift) as u8;
            }
            if index == 0 {
                rle_scanline(&line, &mut out);
            } else {
                for i in 0..w {
                    let d = line[i].wrapping_sub(previous[i]) as i8;
                    delta[i] = if d >= 0 { (d as u8) << 1 } else { ((-(i16::from(d)) as u8) << 1).wrapping_sub(1) };
                }
                rle_scanline(&delta, &mut out);
            }
            core::mem::swap(&mut line, &mut previous);
        }
    }
    out
}

/// RLE of one scanline: segments `control = cRawBytes << 4 | nRunLength`,
/// then the raw bytes; a run repeats the byte before it (0 at the start of
/// the line). nRunLength 1 and 2 mean runs of 16+ and 32+ (cRawBytes holds
/// the rest, no raw bytes).
fn rle_scanline(src: &[u8], out: &mut Vec<u8>) {
    let mut raw_start = 0;
    let mut at = 0;
    while at < src.len() {
        let before = if at == 0 { 0 } else { src[at - 1] };
        let mut run = 0;
        while at + run < src.len() && src[at + run] == before {
            run += 1;
        }
        if run >= 3 {
            flush_raw(&src[raw_start..at], out);
            let mut left = run;
            while left >= 3 {
                let take = if left >= 32 {
                    let take = left.min(47);
                    out.push(2 | (((take - 32) as u8) << 4));
                    take
                } else if left >= 16 {
                    let take = left.min(31);
                    out.push(1 | (((take - 16) as u8) << 4));
                    take
                } else {
                    out.push(left as u8);
                    left
                };
                left -= take;
            }
            at += run - left;
            raw_start = at;
        } else {
            at += 1;
        }
    }
    flush_raw(&src[raw_start..], out);
}

fn flush_raw(raw: &[u8], out: &mut Vec<u8>) {
    for chunk in raw.chunks(15) {
        out.push((chunk.len() as u8) << 4);
        out.extend_from_slice(chunk);
    }
}

/// Decoder of [`planar_rle`] for tests (the same rules as FreeRDP's).
#[cfg(test)]
pub fn planar_decode(data: &[u8], w: usize, h: usize) -> Vec<u32> {
    assert_eq!(data[0], 0x30);
    let mut at = 1;
    let mut planes = [vec![0u8; w * h], vec![0u8; w * h], vec![0u8; w * h]];
    for plane in &mut planes {
        let mut previous: Option<Vec<u8>> = None;
        for row in 0..h {
            let mut line = Vec::with_capacity(w);
            while line.len() < w {
                let control = data[at];
                at += 1;
                let mut raw = usize::from(control >> 4);
                let mut run = usize::from(control & 0x0F);
                if run == 1 {
                    run = 16 + raw;
                    raw = 0;
                } else if run == 2 {
                    run = 32 + raw;
                    raw = 0;
                }
                line.extend_from_slice(&data[at..at + raw]);
                at += raw;
                let value = line.last().copied().unwrap_or(0);
                for _ in 0..run {
                    line.push(value);
                }
            }
            assert_eq!(line.len(), w);
            if let Some(prev) = &previous {
                for i in 0..w {
                    let e = line[i];
                    let d = if e & 1 == 0 { (e >> 1) as i16 } else { -(i16::from((e >> 1) + 1)) };
                    line[i] = (i16::from(prev[i]) + d) as u8;
                }
            }
            // Bottom-up: stream row 0 is the last row.
            let y = h - 1 - row;
            plane[y * w..y * w + w].copy_from_slice(&line);
            previous = Some(line);
        }
    }
    (0..w * h).map(|i| (u32::from(planes[0][i]) << 16) | (u32::from(planes[1][i]) << 8) | u32::from(planes[2][i])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planar_round_trip() {
        let (w, h) = (37usize, 21usize);
        let mut frame = vec![0u32; w * h];
        for y in 0..h {
            for x in 0..w {
                frame[y * w + x] = if x < 20 { 0x00336699 } else { ((x * 7 + y * 13) as u32 * 0x010203) & 0xFFFFFF };
            }
        }
        frame[5] = 0x00FF0000;
        let rect = Rect { x: 0, y: 0, w: w as u16, h: h as u16 };
        let data = planar_rle(rect, &frame, w);
        assert_eq!(planar_decode(&data, w, h), frame);
        // Flat 64x64 compresses to a few hundred bytes.
        let flat = vec![0x00203040u32; 64 * 64];
        let data = planar_rle(Rect { x: 0, y: 0, w: 64, h: 64 }, &flat, 64);
        assert!(data.len() < 1200, "{}", data.len());
        assert_eq!(planar_decode(&data, 64, 64), flat);
    }
}
