//! Bitmap codecs of bitmap updates: interleaved RLE (RDP 5, MS-RDPBCGR
//! 2.2.9.1.1.3.1.2.4, for 8/15/16/24 bits), planar (RDP 6.0, MS-RDPEGDI
//! 2.2.2.5.1, for 32 bits) and uncompressed bitmaps.
//!
//! All three come bottom-up in a bitmap update: the first row of the stream
//! is the bottom row of the rectangle. The decoders here give rows top-down,
//! pixels `0xAARRGGBB`.

use alloc::vec;
use alloc::vec::Vec;

/// Colour of a pixel of `bpp` bits as `0xFFRRGGBB`.
#[must_use]
pub fn to_argb(pixel: u32, bpp: u16, palette: &[u32; 256]) -> u32 {
    match bpp {
        8 => palette[(pixel & 0xFF) as usize],
        15 => {
            let (r, g, b) = ((pixel >> 10) & 0x1F, (pixel >> 5) & 0x1F, pixel & 0x1F);
            0xFF00_0000 | (((r << 3) | (r >> 2)) << 16) | (((g << 3) | (g >> 2)) << 8) | ((b << 3) | (b >> 2))
        }
        16 => {
            let (r, g, b) = ((pixel >> 11) & 0x1F, (pixel >> 5) & 0x3F, pixel & 0x1F);
            0xFF00_0000 | (((r << 3) | (r >> 2)) << 16) | (((g << 2) | (g >> 4)) << 8) | ((b << 3) | (b >> 2))
        }
        _ => 0xFF00_0000 | (pixel & 0x00FF_FFFF),
    }
}

fn bytes_per_pixel(bpp: u16) -> usize {
    match bpp {
        8 => 1,
        15 | 16 => 2,
        24 => 3,
        _ => 4,
    }
}

/// Why a bitmap could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecError {
    /// The stream ended inside an order or a plane.
    Truncated,
    /// The stream wants to write past the bitmap.
    Overrun,
    /// An order or header we do not know.
    Unknown,
}

// ---------------------------------------------------------------------------
// Interleaved RLE
// ---------------------------------------------------------------------------

struct Src<'a> {
    data: &'a [u8],
    at: usize,
}

impl Src<'_> {
    fn byte(&mut self) -> Result<u8, CodecError> {
        let b = *self.data.get(self.at).ok_or(CodecError::Truncated)?;
        self.at += 1;
        Ok(b)
    }
    fn u16(&mut self) -> Result<u16, CodecError> {
        Ok(u16::from(self.byte()?) | (u16::from(self.byte()?) << 8))
    }
    fn pixel(&mut self, size: usize) -> Result<u32, CodecError> {
        let mut value = 0u32;
        for i in 0..size {
            value |= u32::from(self.byte()?) << (8 * i);
        }
        Ok(value)
    }
}

struct Dst {
    pixels: Vec<u32>,
    at: usize,
    row: usize,
}

impl Dst {
    fn put(&mut self, value: u32) -> Result<(), CodecError> {
        let slot = self.pixels.get_mut(self.at).ok_or(CodecError::Overrun)?;
        *slot = value;
        self.at += 1;
        Ok(())
    }
    /// The pixel one row up in stream order (the row decoded before).
    fn above(&self) -> u32 {
        self.pixels[self.at - self.row]
    }
}

fn run_length(header: u8, code: u8, src: &mut Src<'_>) -> Result<usize, CodecError> {
    Ok(match code {
        // REGULAR_FGBG_IMAGE: length in units of 8 pixels, or the next byte + 1.
        0x02 => match usize::from(header & 0x1F) {
            0 => usize::from(src.byte()?) + 1,
            n => n * 8,
        },
        // LITE_SET_FG_FGBG_IMAGE.
        0x0D => match usize::from(header & 0x0F) {
            0 => usize::from(src.byte()?) + 1,
            n => n * 8,
        },
        0x00 | 0x01 | 0x03 | 0x04 => match usize::from(header & 0x1F) {
            0 => usize::from(src.byte()?) + 32,
            n => n,
        },
        0x0C | 0x0E => match usize::from(header & 0x0F) {
            0 => usize::from(src.byte()?) + 16,
            n => n,
        },
        0xF0..=0xF8 => usize::from(src.u16()?),
        _ => 0,
    })
}

/// Decode an interleaved RLE stream of a `width`×`height` bitmap of `bpp`
/// bits. Rows come out in stream order (bottom-up); values in source format.
pub fn interleaved_raw(data: &[u8], width: usize, height: usize, bpp: u16) -> Result<Vec<u32>, CodecError> {
    let size = bytes_per_pixel(bpp);
    let white: u32 = match bpp {
        8 => 0xFF,
        15 | 16 => 0xFFFF,
        _ => 0x00FF_FFFF,
    };
    let mut dst = Dst { pixels: vec![0u32; width * height], at: 0, row: width };
    let mut src = Src { data, at: 0 };
    let mut fg = white;
    let mut insert_fg = false;
    let mut first_line = true;

    while src.at < data.len() && dst.at < dst.pixels.len() {
        if first_line && dst.at >= width {
            first_line = false;
            insert_fg = false;
        }
        let header = src.byte()?;
        let code = if header & 0xC0 != 0xC0 {
            header >> 5
        } else if header & 0xF0 == 0xF0 {
            header
        } else {
            header >> 4
        };
        // Background runs: a foreground pixel goes first when two of them meet.
        if code == 0x00 || code == 0xF0 {
            let mut run = run_length(header, code, &mut src)?;
            if insert_fg && run > 0 {
                let value = if first_line { fg } else { dst.above() ^ fg };
                dst.put(value)?;
                run -= 1;
            }
            for _ in 0..run {
                let value = if first_line { 0 } else { dst.above() };
                dst.put(value)?;
            }
            insert_fg = true;
            continue;
        }
        insert_fg = false;
        match code {
            0x01 | 0xF1 | 0x0C | 0xF6 => {
                let run = run_length(header, code, &mut src)?;
                if code == 0x0C || code == 0xF6 {
                    fg = src.pixel(size)?;
                }
                for _ in 0..run {
                    let value = if first_line { fg } else { dst.above() ^ fg };
                    dst.put(value)?;
                }
            }
            0x0E | 0xF8 => {
                let run = run_length(header, code, &mut src)?;
                let a = src.pixel(size)?;
                let b = src.pixel(size)?;
                for _ in 0..run {
                    dst.put(a)?;
                    dst.put(b)?;
                }
            }
            0x03 | 0xF3 => {
                let run = run_length(header, code, &mut src)?;
                let value = src.pixel(size)?;
                for _ in 0..run {
                    dst.put(value)?;
                }
            }
            0x02 | 0xF2 | 0x0D | 0xF7 => {
                let mut run = run_length(header, code, &mut src)?;
                if code == 0x0D || code == 0xF7 {
                    fg = src.pixel(size)?;
                }
                while run > 0 {
                    let mask = src.byte()?;
                    let bits = run.min(8);
                    fgbg(&mut dst, mask, bits, fg, first_line)?;
                    run -= bits;
                }
            }
            0x04 | 0xF4 => {
                let run = run_length(header, code, &mut src)?;
                for _ in 0..run {
                    let value = src.pixel(size)?;
                    dst.put(value)?;
                }
            }
            0xF9 => fgbg(&mut dst, 0x03, 8, fg, first_line)?,
            0xFA => fgbg(&mut dst, 0x05, 8, fg, first_line)?,
            0xFD => dst.put(white)?,
            0xFE => dst.put(0)?,
            _ => return Err(CodecError::Unknown),
        }
    }
    Ok(dst.pixels)
}

fn fgbg(dst: &mut Dst, mask: u8, bits: usize, fg: u32, first_line: bool) -> Result<(), CodecError> {
    for bit in 0..bits {
        let set = mask & (1 << bit) != 0;
        let value = match (first_line, set) {
            (true, true) => fg,
            (true, false) => 0,
            (false, true) => dst.above() ^ fg,
            (false, false) => dst.above(),
        };
        dst.put(value)?;
    }
    Ok(())
}

/// Interleaved RLE to `0xAARRGGBB`, rows top-down.
pub fn interleaved(data: &[u8], width: usize, height: usize, bpp: u16, palette: &[u32; 256]) -> Result<Vec<u32>, CodecError> {
    let raw = interleaved_raw(data, width, height, bpp)?;
    Ok(flip(&raw, width, height, |p| to_argb(p, bpp, palette)))
}

fn flip(raw: &[u32], width: usize, height: usize, convert: impl Fn(u32) -> u32) -> Vec<u32> {
    let mut out = vec![0u32; width * height];
    for y in 0..height {
        let from = &raw[(height - 1 - y) * width..(height - y) * width];
        for (slot, &p) in out[y * width..(y + 1) * width].iter_mut().zip(from) {
            *slot = convert(p);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Planar (RDP 6.0 bitmap compression)
// ---------------------------------------------------------------------------

/// Decode one RLE-compressed plane of `width`×`height` into `out`; returns
/// the bytes taken from `data`.
fn rle_plane(data: &[u8], width: usize, height: usize, out: &mut [u8]) -> Result<usize, CodecError> {
    let mut at = 0;
    for y in 0..height {
        let mut x = 0;
        let mut value: u8 = 0;
        while x < width {
            let control = *data.get(at).ok_or(CodecError::Truncated)?;
            at += 1;
            let mut run = usize::from(control & 0x0F);
            let mut raw = usize::from(control >> 4);
            if run == 1 {
                run = 16 + raw;
                raw = 0;
            } else if run == 2 {
                run = 32 + raw;
                raw = 0;
            }
            if x + raw + run > width {
                return Err(CodecError::Overrun);
            }
            for _ in 0..raw {
                let byte = *data.get(at).ok_or(CodecError::Truncated)?;
                at += 1;
                value = if y == 0 {
                    byte
                } else {
                    // Delta against the row above: odd — negative.
                    let delta = if byte & 1 != 0 { (-(i16::from(byte >> 1)) - 1) as i8 } else { (byte >> 1) as i8 };
                    delta as u8
                };
                out[y * width + x] = if y == 0 { value } else { out[(y - 1) * width + x].wrapping_add(value) };
                x += 1;
            }
            for _ in 0..run {
                out[y * width + x] = if y == 0 { value } else { out[(y - 1) * width + x].wrapping_add(value) };
                x += 1;
            }
        }
    }
    Ok(at)
}

/// Planar bitmap to `0xAARRGGBB`, rows top-down (the stream of a bitmap
/// update is bottom-up).
pub fn planar(data: &[u8], width: usize, height: usize) -> Result<Vec<u32>, CodecError> {
    planar_rows(data, width, height, true)
}

/// Planar of the graphics pipeline (13.12): the stream is top-down.
pub fn planar_top_down(data: &[u8], width: usize, height: usize) -> Result<Vec<u32>, CodecError> {
    planar_rows(data, width, height, false)
}

fn planar_rows(data: &[u8], width: usize, height: usize, bottom_up: bool) -> Result<Vec<u32>, CodecError> {
    let header = *data.first().ok_or(CodecError::Truncated)?;
    let cll = header & 0x07;
    let cs = header & 0x08 != 0;
    let rle = header & 0x10 != 0;
    let no_alpha = header & 0x20 != 0;
    if cs && cll == 0 {
        return Err(CodecError::Unknown);
    }
    let (cw, ch) = if cs { (width.div_ceil(2), height.div_ceil(2)) } else { (width, height) };
    let sizes = [(width, height), (width, height), (cw, ch), (cw, ch)];
    let mut planes: [Vec<u8>; 4] = [vec![0xFF; width * height], vec![0; width * height], vec![0; cw * ch], vec![0; cw * ch]];
    let mut at = 1;
    let first = usize::from(no_alpha);
    for index in first..4 {
        let (w, h) = sizes[index];
        if rle {
            at += rle_plane(&data[at.min(data.len())..], w, h, &mut planes[index])?;
        } else {
            let bytes = data.get(at..at + w * h).ok_or(CodecError::Truncated)?;
            planes[index].copy_from_slice(bytes);
            at += w * h;
        }
    }
    let mut out = vec![0u32; width * height];
    for y in 0..height {
        let src_row = if bottom_up { height - 1 - y } else { y };
        for x in 0..width {
            let i = src_row * width + x;
            let a = u32::from(planes[0][i]);
            let (r, g, b) = if cll == 0 {
                (planes[1][i], planes[2][i], planes[3][i])
            } else {
                let ci = if cs { (src_row / 2) * cw + x / 2 } else { i };
                let shift = cll - 1;
                let co = i16::from((planes[2][ci] << shift) as i8);
                let cg = i16::from((planes[3][ci] << shift) as i8);
                let luma = i16::from(planes[1][i]);
                let t = luma - cg;
                let clamp = |v: i16| v.clamp(0, 255) as u8;
                (clamp(t + co), clamp(luma + cg), clamp(t - co))
            };
            out[y * width + x] = (a << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        }
    }
    Ok(out)
}

/// An uncompressed bitmap (rows bottom-up, each padded to 4 bytes).
pub fn uncompressed(data: &[u8], width: usize, height: usize, bpp: u16, palette: &[u32; 256]) -> Result<Vec<u32>, CodecError> {
    let size = bytes_per_pixel(bpp);
    let stride = (width * size + 3) & !3;
    if data.len() < stride * height.saturating_sub(1) + width * size {
        return Err(CodecError::Truncated);
    }
    let mut out = vec![0u32; width * height];
    for y in 0..height {
        let row = &data[(height - 1 - y) * stride..];
        for x in 0..width {
            let p = &row[x * size..x * size + size];
            out[y * width + x] = match size {
                1 => palette[usize::from(p[0])],
                2 => to_argb(u32::from(u16::from_le_bytes([p[0], p[1]])), bpp, palette),
                3 => 0xFF00_0000 | u32::from_le_bytes([p[0], p[1], p[2], 0]),
                _ => 0xFF00_0000 | u32::from_le_bytes([p[0], p[1], p[2], 0]),
            };
        }
    }
    Ok(out)
}

/// One rectangle of a bitmap update, decoded.
pub fn decode(data: &[u8], width: usize, height: usize, bpp: u16, compressed: bool, palette: &[u32; 256]) -> Result<Vec<u32>, CodecError> {
    if !compressed {
        return uncompressed(data, width, height, bpp, palette);
    }
    if bpp == 32 { planar(data, width, height) } else { interleaved(data, width, height, bpp, palette) }
}
