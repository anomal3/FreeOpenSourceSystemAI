//! ClearCodec (MS-RDPEGFX 2.2.4.1, `RDPGFX_CODECID_CLEARCODEC`): what
//! Windows sends for text and the parts of windows around it. One bitmap is
//! up to three layers drawn in order — residual (runs of colours, the
//! background), bands (columns of «vertical bars» kept in two caches so a
//! glyph repeated on the screen costs two bytes), subcodecs (pieces as raw
//! BGR, NSCodec or RLEX palettes) — and the whole of it can be remembered
//! as a glyph and drawn again by its index.
//!
//! The caches live as long as the graphics channel (they are not reset by
//! Reset Graphics), so one [`Clear`] per channel.

use alloc::vec;
use alloc::vec::Vec;

const GLYPH_INDEX: u8 = 0x01;
const GLYPH_HIT: u8 = 0x02;
const CACHE_RESET: u8 = 0x04;

const VBAR_SIZE: usize = 32_768;
const SHORT_VBAR_SIZE: usize = 16_384;
const GLYPHS: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearError {
    Truncated,
    Corrupt(&'static str),
}

use ClearError::{Corrupt, Truncated};

/// The decoder's caches.
pub struct Clear {
    seq: u8,
    started: bool,
    vbars: Vec<Vec<u32>>,
    vbar_cursor: usize,
    short_vbars: Vec<Vec<u32>>,
    short_cursor: usize,
    glyphs: Vec<Vec<u32>>,
    /// Bitmaps decoded (statistics).
    pub bitmaps: u64,
}

impl Default for Clear {
    fn default() -> Self {
        let mut vbars = Vec::new();
        vbars.resize_with(VBAR_SIZE, Vec::new);
        let mut short_vbars = Vec::new();
        short_vbars.resize_with(SHORT_VBAR_SIZE, Vec::new);
        let mut glyphs = Vec::new();
        glyphs.resize_with(GLYPHS, Vec::new);
        Self { seq: 0, started: false, vbars, vbar_cursor: 0, short_vbars, short_cursor: 0, glyphs, bitmaps: 0 }
    }
}

struct Rd<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Rd<'a> {
    fn u8(&mut self) -> Result<u8, ClearError> {
        let v = *self.data.get(self.at).ok_or(Truncated)?;
        self.at += 1;
        Ok(v)
    }
    fn u16(&mut self) -> Result<u16, ClearError> {
        Ok(u16::from(self.u8()?) | (u16::from(self.u8()?) << 8))
    }
    fn u32(&mut self) -> Result<u32, ClearError> {
        Ok(u32::from(self.u16()?) | (u32::from(self.u16()?) << 16))
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], ClearError> {
        let v = self.data.get(self.at..self.at + n).ok_or(Truncated)?;
        self.at += n;
        Ok(v)
    }
    fn bgr(&mut self) -> Result<u32, ClearError> {
        let (b, g, r) = (self.u8()?, self.u8()?, self.u8()?);
        Ok(0xFF00_0000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
    }
    /// A run length: one byte, 0xFF → two bytes, 0xFFFF → four.
    fn run(&mut self) -> Result<u32, ClearError> {
        let mut v = u32::from(self.u8()?);
        if v >= 0xFF {
            v = u32::from(self.u16()?);
            if v >= 0xFFFF {
                v = self.u32()?;
            }
        }
        Ok(v)
    }
}

/// Where the bitmap goes: the surface and the rectangle on it.
pub struct Target<'s> {
    pub surface: &'s mut [u32],
    pub stride: usize,
    pub height: usize,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Target<'_> {
    #[inline]
    fn put(&mut self, x: usize, y: usize, p: u32) {
        let (sx, sy) = (self.x + x, self.y + y);
        if x < self.w && y < self.h && sx < self.stride && sy < self.height {
            self.surface[sy * self.stride + sx] = p;
        }
    }
    fn get(&self, x: usize, y: usize) -> u32 {
        let (sx, sy) = (self.x + x, self.y + y);
        if sx < self.stride && sy < self.height { self.surface[sy * self.stride + sx] } else { 0 }
    }
}

impl Clear {
    /// Decode one ClearCodec bitmap into `t`.
    pub fn decode(&mut self, data: &[u8], t: &mut Target<'_>) -> Result<(), ClearError> {
        let mut r = Rd { data, at: 0 };
        let flags = r.u8()?;
        let seq = r.u8()?;
        // The sequence numbers only say whether the server and we went out
        // of step; the picture still decodes, so follow the server's.
        self.started = true;
        self.seq = seq.wrapping_add(1);
        self.bitmaps += 1;
        if flags & CACHE_RESET != 0 {
            self.vbar_cursor = 0;
            self.short_cursor = 0;
        }
        if flags & GLYPH_HIT != 0 && flags & GLYPH_INDEX == 0 {
            return Err(Corrupt("glyph hit without index"));
        }
        let mut glyph_slot = None;
        if flags & GLYPH_INDEX != 0 {
            if t.w * t.h > 1024 * 1024 {
                return Err(Corrupt("glyph too big"));
            }
            let index = usize::from(r.u16()?);
            if index >= GLYPHS {
                return Err(Corrupt("glyph index"));
            }
            if flags & GLYPH_HIT != 0 {
                let pixels = &self.glyphs[index];
                if pixels.is_empty() || pixels.len() < t.w * t.h {
                    return Err(Corrupt("glyph missing"));
                }
                let pixels = pixels.clone();
                for y in 0..t.h {
                    for x in 0..t.w {
                        t.put(x, y, pixels[y * t.w + x]);
                    }
                }
                return Ok(());
            }
            glyph_slot = Some(index);
        }
        if data.len() - r.at < 12 {
            return Err(Truncated);
        }
        let residual = r.u32()? as usize;
        let bands = r.u32()? as usize;
        let subcodecs = r.u32()? as usize;
        if residual > 0 {
            let part = r.take(residual)?;
            residual_layer(part, t)?;
        }
        if bands > 0 {
            let part = r.take(bands)?;
            self.bands(part, t)?;
        }
        if subcodecs > 0 {
            let part = r.take(subcodecs)?;
            subcodec_layer(part, t)?;
        }
        if let Some(index) = glyph_slot {
            let mut pixels = Vec::with_capacity(t.w * t.h);
            for y in 0..t.h {
                for x in 0..t.w {
                    pixels.push(t.get(x, y));
                }
            }
            self.glyphs[index] = pixels;
        }
        Ok(())
    }

    fn bands(&mut self, data: &[u8], t: &mut Target<'_>) -> Result<(), ClearError> {
        let mut r = Rd { data, at: 0 };
        while r.at < data.len() {
            let x_start = usize::from(r.u16()?);
            let x_end = usize::from(r.u16()?);
            let y_start = usize::from(r.u16()?);
            let y_end = usize::from(r.u16()?);
            let background = r.bgr()?;
            if x_end < x_start || y_end < y_start {
                return Err(Corrupt("band"));
            }
            let height = y_end - y_start + 1;
            if height > 52 {
                return Err(Corrupt("band height"));
            }
            for i in 0..=(x_end - x_start) {
                let header = r.u16()?;
                let vbar_index = if header & 0x8000 == 0 {
                    let (short_index, y_on) = if header & 0xC000 == 0x4000 {
                        (usize::from(header & 0x3FFF), usize::from(r.u8()?))
                    } else {
                        let y_on = usize::from(header & 0xFF);
                        let y_off = usize::from((header >> 8) & 0x3F);
                        if y_off < y_on {
                            return Err(Corrupt("short vbar"));
                        }
                        let mut pixels = Vec::with_capacity(y_off - y_on);
                        for _ in y_on..y_off {
                            pixels.push(r.bgr()?);
                        }
                        let at = self.short_cursor;
                        self.short_vbars[at] = pixels;
                        self.short_cursor = (at + 1) % SHORT_VBAR_SIZE;
                        (at, y_on)
                    };
                    // The full bar: background, the short bar, background.
                    let mut bar = vec![background; height];
                    for (k, &p) in self.short_vbars[short_index].iter().enumerate() {
                        if let Some(slot) = bar.get_mut(y_on + k) {
                            *slot = p;
                        }
                    }
                    let at = self.vbar_cursor;
                    self.vbars[at] = bar;
                    self.vbar_cursor = (at + 1) % VBAR_SIZE;
                    at
                } else {
                    usize::from(header & 0x7FFF)
                };
                let bar = &mut self.vbars[vbar_index];
                if bar.len() != height {
                    bar.resize(height, 0xFF00_0000);
                }
                let x = x_start + i;
                for (k, &p) in bar.iter().enumerate() {
                    t.put(x, y_start + k, p);
                }
            }
        }
        Ok(())
    }
}

fn residual_layer(data: &[u8], t: &mut Target<'_>) -> Result<(), ClearError> {
    let mut r = Rd { data, at: 0 };
    let count = t.w * t.h;
    let mut i = 0usize;
    while r.at < data.len() {
        let color = r.bgr()?;
        let run = r.run()? as usize;
        if run > count - i {
            return Err(Corrupt("residual run"));
        }
        // Whole rows at a time where the run allows.
        let mut left = run;
        while left > 0 {
            let (x, y) = (i % t.w, i / t.w);
            let n = left.min(t.w - x);
            let (sx, sy) = (t.x + x, t.y + y);
            if sy < t.height && sx < t.stride {
                let end = (sx + n).min(t.stride);
                t.surface[sy * t.stride + sx..sy * t.stride + end].fill(color);
            }
            i += n;
            left -= n;
        }
    }
    if i != count {
        return Err(Corrupt("residual short"));
    }
    Ok(())
}

fn subcodec_layer(data: &[u8], t: &mut Target<'_>) -> Result<(), ClearError> {
    let mut r = Rd { data, at: 0 };
    while r.at < data.len() {
        let x0 = usize::from(r.u16()?);
        let y0 = usize::from(r.u16()?);
        let w = usize::from(r.u16()?);
        let h = usize::from(r.u16()?);
        let len = r.u32()? as usize;
        let id = r.u8()?;
        let body = r.take(len)?;
        if x0 + w > t.w || y0 + h > t.h {
            return Err(Corrupt("subcodec outside"));
        }
        match id {
            0 => {
                if len != w * h * 3 {
                    return Err(Corrupt("raw size"));
                }
                for y in 0..h {
                    for x in 0..w {
                        let p = &body[(y * w + x) * 3..];
                        t.put(x0 + x, y0 + y, 0xFF00_0000 | (u32::from(p[2]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[0]));
                    }
                }
            }
            1 => nscodec(body, w, h, |x, y, p| t.put(x0 + x, y0 + y, p))?,
            2 => rlex(body, w, h, |x, y, p| t.put(x0 + x, y0 + y, p))?,
            _ => return Err(Corrupt("subcodec id")),
        }
    }
    Ok(())
}

/// RLEX: a palette of up to 127 colours, then runs and «suites» (rising
/// palette indexes).
fn rlex(data: &[u8], w: usize, h: usize, mut put: impl FnMut(usize, usize, u32)) -> Result<(), ClearError> {
    let mut r = Rd { data, at: 0 };
    let count = usize::from(r.u8()?);
    if !(1..=127).contains(&count) {
        return Err(Corrupt("rlex palette"));
    }
    let mut palette = [0u32; 128];
    for slot in palette.iter_mut().take(count) {
        *slot = r.bgr()?;
    }
    let bits = (usize::BITS - (count - 1).leading_zeros()).max(1) as usize;
    let total = w * h;
    let mut i = 0usize;
    while r.at < data.len() {
        let tmp = usize::from(r.u8()?);
        let run = r.run()? as usize;
        let depth = (tmp >> bits) & ((1usize << (8 - bits)) - 1);
        let stop = tmp & ((1usize << bits) - 1);
        let Some(start) = stop.checked_sub(depth) else { return Err(Corrupt("rlex suite")) };
        if start >= count || stop >= count {
            return Err(Corrupt("rlex index"));
        }
        if i + run + depth + 1 > total {
            return Err(Corrupt("rlex run"));
        }
        for _ in 0..run {
            put(i % w, i / w, palette[start]);
            i += 1;
        }
        for k in 0..=depth {
            put(i % w, i / w, palette[start + k]);
            i += 1;
        }
    }
    if i != total {
        return Err(Corrupt("rlex short"));
    }
    Ok(())
}

/// NSCodec RLE of one plane (MS-RDPNSC 3.1.8.1.2) into `out`.
fn nsc_rle(data: &[u8], out: &mut [u8]) -> Result<(), ClearError> {
    let mut left = out.len();
    let mut i = 0usize;
    let mut o = 0usize;
    while left > 4 {
        let value = *data.get(i).ok_or(Truncated)?;
        i += 1;
        if left == 5 {
            out[o] = value;
            o += 1;
            left -= 1;
        } else if data.get(i) == Some(&value) {
            i += 1;
            let first = *data.get(i).ok_or(Truncated)?;
            let len = if first < 0xFF {
                i += 1;
                usize::from(first) + 2
            } else {
                let b = data.get(i + 1..i + 5).ok_or(Truncated)?;
                i += 5;
                u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
            };
            if len > left {
                return Err(Corrupt("nsc run"));
            }
            out[o..o + len].fill(value);
            o += len;
            left -= len;
        } else {
            out[o] = value;
            o += 1;
            left -= 1;
        }
    }
    if left < 4 {
        return Err(Corrupt("nsc tail"));
    }
    let tail = data.get(i..i + 4).ok_or(Truncated)?;
    out[o..o + 4].copy_from_slice(tail);
    Ok(())
}

/// NSCodec (MS-RDPNSC): YCoCg planes with colour loss and optional chroma
/// subsampling.
fn nscodec(data: &[u8], w: usize, h: usize, mut put: impl FnMut(usize, usize, u32)) -> Result<(), ClearError> {
    let mut r = Rd { data, at: 0 };
    let mut plane_len = [0usize; 4];
    for l in &mut plane_len {
        *l = r.u32()? as usize;
    }
    let cll = r.u8()?;
    let cs = r.u8()? != 0;
    r.u16()?;
    if !(1..=7).contains(&cll) {
        return Err(Corrupt("nsc colour loss"));
    }
    let rw = w.div_ceil(8) * 8;
    let th = h.div_ceil(2) * 2;
    let orig = if cs { [rw * h, (rw / 2) * (th / 2), (rw / 2) * (th / 2), w * h] } else { [w * h; 4] };
    let mut planes: [Vec<u8>; 4] = core::array::from_fn(|i| vec![0u8; orig[i].max(4)]);
    for i in 0..4 {
        let part = r.take(plane_len[i])?;
        if plane_len[i] == 0 {
            planes[i].fill(0xFF);
        } else if plane_len[i] < orig[i] {
            nsc_rle(part, &mut planes[i][..orig[i]])?;
        } else {
            planes[i][..orig[i]].copy_from_slice(&part[..orig[i]]);
        }
    }
    let shift = u32::from(cll - 1);
    for y in 0..h {
        for x in 0..w {
            let (yi, ci) = if cs { (y * rw + x, (y >> 1) * (rw >> 1) + (x >> 1)) } else { (y * w + x, y * w + x) };
            let luma = i32::from(planes[0][yi]);
            let co = i32::from((planes[1][ci] << shift) as i8);
            let cg = i32::from((planes[2][ci] << shift) as i8);
            let red = (luma + co - cg).clamp(0, 255) as u32;
            let green = (luma + cg).clamp(0, 255) as u32;
            let blue = (luma - co - cg).clamp(0, 255) as u32;
            put(x, y, 0xFF00_0000 | (red << 16) | (green << 8) | blue);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(clear: &mut Clear, data: &[u8], w: usize, h: usize) -> Result<Vec<u32>, ClearError> {
        let mut surface = vec![0u32; w * h];
        clear.decode(data, &mut Target { surface: &mut surface, stride: w, height: h, x: 0, y: 0, w, h })?;
        Ok(surface)
    }

    /// MS-RDPEGFX 4.1.1.1, example 2: residual, bands and an RLEX subcodec.
    #[test]
    fn spec_example_2() {
        let data: &[u8] = b"\x00\x0d\x00\x00\x00\x00\x00\x00\x00\x00\x82\x00\x00\x00\x00\x00\x00\x00\x4e\x00\x11\x00\x75\x00\x00\x00\x02\x0e\xff\xff\xff\x00\x00\x00\xdb\xff\xff\x00\x3a\x90\xff\xb6\x66\x66\xb6\xff\xb6\x66\x00\x90\xdb\xff\x00\x00\x3a\xdb\x90\x3a\x3a\x90\xdb\x66\x00\x00\xff\xff\xb6\x64\x64\x64\x11\x04\x11\x4c\x11\x4c\x11\x4c\x11\x4c\x11\x4c\x00\x47\x13\x00\x01\x01\x04\x00\x01\x00\x00\x47\x16\x00\x11\x02\x00\x47\x29\x00\x11\x01\x00\x49\x0a\x00\x01\x00\x04\x00\x01\x00\x00\x4a\x0a\x00\x09\x00\x01\x00\x00\x47\x05\x00\x01\x01\x1c\x00\x01\x00\x11\x4c\x11\x4c\x11\x4c\x00\x47\x0d\x4d\x00\x4d";
        let s = run(&mut Clear::default(), data, 78, 17).unwrap_or_else(|e| panic!("{e:?}"));
        // Text on white: most of it white, every point drawn.
        assert!(s.iter().filter(|&&p| p == 0xFFFF_FFFF).count() > 78 * 17 / 3);
        assert!(s.iter().all(|&p| p & 0xFF00_0000 != 0));
    }

    /// Example 3: bands of short vertical bars.
    #[test]
    fn spec_example_3() {
        let data: &[u8] = b"\x00\xdf\x0e\x00\x00\x00\x8b\x00\x00\x00\x00\x00\x00\x00\xfe\xfe\xfe\xff\x80\x05\xff\xff\xff\x40\xfe\xfe\xfe\x40\x00\x00\x3f\x00\x03\x00\x0b\x00\xfe\xfe\xfe\xc5\xd0\xc6\xd0\xc7\xd0\x68\xd4\x69\xd4\x6a\xd4\x6b\xd4\x6c\xd4\x6d\xd4\x1a\xd4\x1a\xd4\xa6\xd0\x6e\xd4\x6f\xd4\x70\xd4\x71\xd4\x72\xd4\x73\xd4\x74\xd4\x21\xd4\x22\xd4\x23\xd4\x24\xd4\x25\xd4\xd9\xd0\xda\xd0\xdb\xd0\xc5\xd0\xc5\xd0\xdc\xd0\xc2\xd0\x21\xd4\x22\xd4\x23\xd4\x24\xd4\x25\xd4\xc9\xd0\xca\xd0\x5a\xd4\x2b\xd1\x28\xd1\x2c\xd1\x75\xd4\x27\xd4\x28\xd4\x29\xd4\x2a\xd4\x1a\xd4\x1a\xd4\x1a\xd4\xb7\xd0\xb8\xd0\xb9\xd0\xba\xd0\xbb\xd0\xbc\xd0\xbd\xd0\xbe\xd0\xbf\xd0\xc0\xd0\xc1\xd0\xc2\xd0\xc3\xd0\xc4\xd0";
        // Its bars hit the vertical bar cache of a session in progress; a
        // fresh decoder draws them as best it can, without panicking.
        let s = run(&mut Clear::default(), data, 64, 24).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(s.len(), 64 * 24);
    }

    /// Example 4: a glyph (bands only) stored at index 0x0078, then drawn
    /// again by a glyph hit.
    #[test]
    fn spec_example_4_glyph_then_hit() {
        let data: &[u8] = b"\x01\x0b\x78\x00\x00\x00\x00\x00\x46\x00\x00\x00\x00\x00\x00\x00\x00\x00\x06\x00\x00\x00\x0e\x00\x00\x00\x00\x00\x0f\xff\xff\xff\xff\xff\xff\xff\xff\xff\xb6\xff\xff\xff\xff\xff\xff\xff\xff\xff\xb6\x66\xff\xff\xff\xff\xff\xff\xff\xb6\x66\xdb\x90\x3a\xff\xff\xb6\xff\xff\xff\xff\xff\xff\xff\xff\xff\x46\x91\x47\x91\x48\x91\x49\x91\x4a\x91\x1b\x91";
        let mut clear = Clear::default();
        let first = run(&mut clear, data, 7, 15).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(first.iter().any(|&p| p == 0xFFFF_FFFF));
        let again = run(&mut clear, &[GLYPH_INDEX | GLYPH_HIT, 0x0C, 0x78, 0x00], 7, 15).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(again, first);
    }

    #[test]
    fn residual_runs_and_rlex() {
        // 4x2: residual red ×8, then RLEX over the second row: palette black,
        // white (one bit per index): run 1 of black and a suite black→white,
        // then a suite of white alone.
        let mut d = vec![0x00, 0x00];
        let residual = [0x00, 0x00, 0xFF, 8];
        let mut rl = vec![2u8, 0, 0, 0, 0xFF, 0xFF, 0xFF];
        rl.extend_from_slice(&[0b11, 1]);
        rl.extend_from_slice(&[0b01, 0]);
        let mut sub = Vec::new();
        for v in [0u16, 1, 4, 1] {
            sub.extend_from_slice(&v.to_le_bytes());
        }
        sub.extend_from_slice(&(rl.len() as u32).to_le_bytes());
        sub.push(2);
        sub.extend_from_slice(&rl);
        d.extend_from_slice(&(residual.len() as u32).to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&(sub.len() as u32).to_le_bytes());
        d.extend_from_slice(&residual);
        d.extend_from_slice(&sub);
        let s = run(&mut Clear::default(), &d, 4, 2).unwrap();
        assert_eq!(&s[..4], &[0xFFFF_0000; 4]);
        assert_eq!(&s[4..], &[0xFF00_0000, 0xFF00_0000, 0xFFFF_FFFF, 0xFFFF_FFFF]);
    }

    #[test]
    fn nscodec_raw_and_rle_planes() {
        // 2x2, no subsampling, colour loss 1: luma 100, co 10, cg 0.
        let mut d = Vec::new();
        for _ in 0..4 {
            d.extend_from_slice(&4u32.to_le_bytes());
        }
        d.extend_from_slice(&[1, 0, 0, 0]);
        d.extend_from_slice(&[100; 4]);
        d.extend_from_slice(&[10; 4]);
        d.extend_from_slice(&[0; 4]);
        d.extend_from_slice(&[0xFF; 4]);
        let mut out = [0u32; 4];
        nscodec(&d, 2, 2, |x, y, p| out[y * 2 + x] = p).unwrap();
        assert_eq!(out[0], 0xFF00_0000 | (110 << 16) | (100 << 8) | 90);
        // RLE: 20 bytes of 7 as «7 7 14» + the last four raw.
        let mut plane = [0u8; 24];
        nsc_rle(&[7, 7, 18, 1, 2, 3, 4], &mut plane).unwrap();
        assert!(plane[..20].iter().all(|&b| b == 7));
        assert_eq!(&plane[20..], &[1, 2, 3, 4]);
    }
}
