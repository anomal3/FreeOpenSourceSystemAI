//! Pointer updates (MS-RDPBCGR 2.2.9.1.1.4): the server's cursor shapes
//! as `0xAARRGGBB` with premultiplied alpha — what the desktop takes as a
//! program's own cursor image.

use alloc::vec;
use alloc::vec::Vec;

use crate::pdu::Rd;

/// A cursor image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub width: u16,
    pub height: u16,
    pub hot_x: u16,
    pub hot_y: u16,
    /// Rows top-down, premultiplied `0xAARRGGBB`.
    pub pixels: Vec<u32>,
}

impl Shape {
    /// A fully transparent shape is how servers hide the pointer, too.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pixels.iter().all(|&p| p >> 24 == 0)
    }
}

fn bit(row: &[u8], x: usize) -> bool {
    row.get(x / 8).is_some_and(|b| b & (0x80 >> (x % 8)) != 0)
}

fn premultiply(argb: u32) -> u32 {
    let a = argb >> 24;
    if a == 255 {
        return argb;
    }
    let scale = |c: u32| (c * a + 127) / 255;
    (a << 24) | (scale((argb >> 16) & 0xFF) << 16) | (scale((argb >> 8) & 0xFF) << 8) | scale(argb & 0xFF)
}

/// Decode XOR and AND masks of `xor_bpp` bits (rows bottom-up, padded to two
/// bytes). The colour of 8-bit pointers needs a palette we do not keep; they
/// come out grey.
#[must_use]
pub fn decode(xor_bpp: u16, width: usize, height: usize, hot: (u16, u16), xor: &[u8], and: &[u8]) -> Option<Shape> {
    if width == 0 || height == 0 || width > 384 || height > 384 {
        return None;
    }
    let xor_stride = (width * usize::from(xor_bpp)).div_ceil(16) * 2;
    let and_stride = width.div_ceil(16) * 2;
    let have_and = and.len() >= and_stride * height;
    if xor.len() < xor_stride * height {
        return None;
    }
    // A 32-bit pointer with an alpha channel ignores the AND mask; one whose
    // alpha is all zero is a 24-bit pointer in disguise.
    let alpha = xor_bpp == 32 && (0..height).any(|y| (0..width).any(|x| xor[y * xor_stride + x * 4 + 3] != 0));
    let mut pixels = vec![0u32; width * height];
    for y in 0..height {
        let xor_row = &xor[(height - 1 - y) * xor_stride..];
        let and_row: &[u8] = if have_and { &and[(height - 1 - y) * and_stride..] } else { &[] };
        for x in 0..width {
            let color = match xor_bpp {
                1 => {
                    if bit(xor_row, x) {
                        0x00FF_FFFF
                    } else {
                        0
                    }
                }
                8 => {
                    let v = u32::from(xor_row[x]);
                    (v << 16) | (v << 8) | v
                }
                16 => {
                    let p = u32::from(u16::from_le_bytes([xor_row[x * 2], xor_row[x * 2 + 1]]));
                    let (r, g, b) = ((p >> 11) & 0x1F, (p >> 5) & 0x3F, p & 0x1F);
                    (((r << 3) | (r >> 2)) << 16) | (((g << 2) | (g >> 4)) << 8) | ((b << 3) | (b >> 2))
                }
                15 => {
                    let p = u32::from(u16::from_le_bytes([xor_row[x * 2], xor_row[x * 2 + 1]]));
                    let (r, g, b) = ((p >> 10) & 0x1F, (p >> 5) & 0x1F, p & 0x1F);
                    (((r << 3) | (r >> 2)) << 16) | (((g << 3) | (g >> 2)) << 8) | ((b << 3) | (b >> 2))
                }
                24 => u32::from_le_bytes([xor_row[x * 3], xor_row[x * 3 + 1], xor_row[x * 3 + 2], 0]),
                32 => u32::from_le_bytes([xor_row[x * 4], xor_row[x * 4 + 1], xor_row[x * 4 + 2], xor_row[x * 4 + 3]]),
                _ => return None,
            };
            let pixel = if alpha {
                premultiply(color)
            } else {
                let rgb = color & 0x00FF_FFFF;
                let transparent_bit = have_and && bit(and_row, x);
                match (transparent_bit, rgb) {
                    (false, _) => 0xFF00_0000 | rgb,
                    (true, 0) => 0,
                    // "Invert the screen" has no image: black, as FreeRDP shows it.
                    (true, _) => 0xFF00_0000,
                }
            };
            pixels[y * width + x] = pixel;
        }
    }
    Some(Shape { width: width as u16, height: height as u16, hot_x: hot.0, hot_y: hot.1, pixels })
}

/// TS_COLORPOINTERATTRIBUTE (24-bit) or, with `xor_bpp`, the body of
/// TS_POINTERATTRIBUTE after its `xorBpp`: `(cache index, shape)`.
#[must_use]
pub fn parse_color(data: &[u8], xor_bpp: u16) -> Option<(u16, Option<Shape>)> {
    let mut r = Rd::new(data);
    let index = r.u16()?;
    let hot = (r.u16()?, r.u16()?);
    let width = usize::from(r.u16()?);
    let height = usize::from(r.u16()?);
    let and_len = usize::from(r.u16()?);
    let xor_len = usize::from(r.u16()?);
    let xor = r.take(xor_len)?;
    let and = r.take(and_len).unwrap_or(&[]);
    Some((index, decode(xor_bpp, width, height, hot, xor, and)))
}

/// TS_LARGEPOINTERATTRIBUTE: `(cache index, shape)`.
#[must_use]
pub fn parse_large(data: &[u8]) -> Option<(u16, Option<Shape>)> {
    let mut r = Rd::new(data);
    let xor_bpp = r.u16()?;
    let index = r.u16()?;
    let hot = (r.u16()?, r.u16()?);
    let width = usize::from(r.u16()?);
    let height = usize::from(r.u16()?);
    let and_len = r.u32()? as usize;
    let xor_len = r.u32()? as usize;
    let xor = r.take(xor_len)?;
    let and = r.take(and_len).unwrap_or(&[]);
    Some((index, decode(xor_bpp, width, height, hot, xor, and)))
}
