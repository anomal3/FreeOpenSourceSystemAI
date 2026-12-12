//! RemoteFX codec (MS-RDPRFX), the encoder (12.12): what the graphics
//! pipeline (`gfx`, codec `RDPGFX_CODECID_CAVIDEO`) sends for screen tiles.
//!
//! A tile is 64×64 points: RGB → YCbCr (ICT, 11.5 fixed point), a three
//! level 2-D DWT (the 5/3 lifting of the specification), scalar
//! quantization per sub-band, the LL3 band differentially, then each
//! component entropy coded with RLGR1. Pure arithmetic, no tables: a desktop
//! tile of text costs 1-4 KB instead of 8-16 KB of planar, a photo-like one
//! 3-6 KB instead of 12 KB.
//!
//! The integer steps follow the decoder of FreeRDP (and the reference of
//! MS-RDPRFX 3.1.8.1) so what the client rebuilds is what was meant; the
//! tests decode with a port of that decoder and check the error.

use alloc::vec::Vec;

use crate::bitmap::Rect;
use crate::pdu::Out;

pub const TILE: usize = 64;

/// Quantization, in the order of TS_RFX_CODEC_QUANT: LL3, LH3, HL3, HH3,
/// LH2, HL2, HH2, LH1, HL1, HH1 (the default of FreeRDP and Windows'
/// «best quality»; 6 keeps the band whole).
pub const QUANT_DEFAULT: [u8; 10] = [6, 6, 6, 6, 7, 7, 8, 8, 8, 9];

/// Every band whole: the second pass over tiles that stopped changing
/// (text sharp again) when planar of the tile would be bigger.
pub const QUANT_FINE: [u8; 10] = [6; 10];

const WBT_SYNC: u16 = 0xCCC0;
const WBT_CODEC_VERSIONS: u16 = 0xCCC1;
const WBT_CHANNELS: u16 = 0xCCC2;
const WBT_CONTEXT: u16 = 0xCCC3;
const WBT_FRAME_BEGIN: u16 = 0xCCC4;
const WBT_FRAME_END: u16 = 0xCCC5;
const WBT_REGION: u16 = 0xCCC6;
const WBT_EXTENSION: u16 = 0xCCC7;
const CBT_REGION: u16 = 0xCAC1;
const CBT_TILESET: u16 = 0xCAC2;
const CBT_TILE: u16 = 0xCAC3;

// RemoteFX Progressive (MS-RDPEGFX 2.2.4.2.1) block types.
const PROG_SYNC: u16 = 0xCCC0;
const PROG_FRAME_BEGIN: u16 = 0xCCC1;
const PROG_FRAME_END: u16 = 0xCCC2;
const PROG_CONTEXT: u16 = 0xCCC3;
const PROG_REGION: u16 = 0xCCC4;
const PROG_TILE_SIMPLE: u16 = 0xCCC5;

/// CODEC_MODE: image mode (the headers come with every message).
const FLAGS_IMAGE: u16 = 0x02;
const COL_CONV_ICT: u16 = 1;
const CLW_XFORM_DWT_53_A: u16 = 1;
const CLW_ENTROPY_RLGR1: u16 = 1;
const SCALAR_QUANTIZATION: u16 = 1;

/// TS_RFX_CONTEXT properties: flags, cct, xft, et, qt.
const CONTEXT_PROPERTIES: u16 = FLAGS_IMAGE | (COL_CONV_ICT << 3) | (CLW_XFORM_DWT_53_A << 5) | (CLW_ENTROPY_RLGR1 << 9) | (SCALAR_QUANTIZATION << 13);
/// TS_RFX_TILESET properties: lt, flags, cct, xft, et, qt.
const TILESET_PROPERTIES: u16 =
    1 | (FLAGS_IMAGE << 1) | (COL_CONV_ICT << 4) | (CLW_XFORM_DWT_53_A << 6) | (CLW_ENTROPY_RLGR1 << 10) | (SCALAR_QUANTIZATION << 14);

/// Buffers of the encoder (kept between tiles: no allocation per tile).
pub struct Encoder {
    pub quant: [u8; 10],
    planes: [[i16; 4096]; 3],
    tmp: [i16; 4096],
    bits: Vec<u8>,
}

impl Default for Encoder {
    fn default() -> Self {
        Self { quant: QUANT_DEFAULT, planes: [[0; 4096]; 3], tmp: [0; 4096], bits: Vec::new() }
    }
}

/// One encoded message: where it goes on the surface and its bytes.
pub struct Message {
    /// Left, top, right, bottom (exclusive) on the surface.
    pub dest: (u16, u16, u16, u16),
    pub data: Vec<u8>,
}

impl Encoder {
    /// Tiles `tiles` (each a 64-aligned piece of the `w`×`h` frame, as
    /// [`Rect`]s of the screen) as one RemoteFX message of `frame`
    /// (`stride` points per row, `0x00RRGGBB`). The destination is the
    /// bounding box of the tiles; rectangles and tile places inside are
    /// relative to it.
    pub fn message(&mut self, tiles: &[Rect], frame: &[u32], stride: usize, w: usize, h: usize, frame_index: u32) -> Message {
        let left = tiles.iter().map(|t| t.x).min().unwrap_or(0) & !63;
        let top = tiles.iter().map(|t| t.y).min().unwrap_or(0) & !63;
        let right = tiles.iter().map(|t| t.x + t.w).max().unwrap_or(0).min(w as u16);
        let bottom = tiles.iter().map(|t| t.y + t.h).max().unwrap_or(0).min(h as u16);
        let (bw, bh) = (right - left, bottom - top);

        let mut out = Out::default();
        // Headers (image mode: in every message), FreeRDP's order.
        out.u16(WBT_SYNC).u32(12).u32(0xCACC_ACCA).u16(0x0100);
        out.u16(WBT_CONTEXT).u32(13).u8(1).u8(0xFF).u8(0).u16(TILE as u16).u16(CONTEXT_PROPERTIES);
        out.u16(WBT_CODEC_VERSIONS).u32(10).u8(1).u8(1).u16(0x0100);
        out.u16(WBT_CHANNELS).u32(12).u8(1).u8(0).u16(bw).u16(bh);
        // Frame.
        out.u16(WBT_FRAME_BEGIN).u32(14).u8(1).u8(0).u32(frame_index).u16(1);
        out.u16(WBT_REGION).u32(15 + 8 * tiles.len() as u32).u8(1).u8(0).u8(1).u16(tiles.len() as u16);
        for t in tiles {
            let tw = t.w.min(right - t.x);
            let th = t.h.min(bottom - t.y);
            out.u16(t.x - left).u16(t.y - top).u16(tw).u16(th);
        }
        out.u16(CBT_REGION).u16(1);
        // The tile set: its header waits for the size of the tiles.
        let mut body = Out::default();
        for t in tiles {
            self.tile(&mut body, frame, stride, w, h, usize::from(t.x), usize::from(t.y), (t.x - left) / 64, (t.y - top) / 64);
        }
        out.u16(WBT_EXTENSION).u32(22 + 5 + body.0.len() as u32).u8(1).u8(0);
        out.u16(CBT_TILESET).u16(0).u16(TILESET_PROPERTIES).u8(1).u8(TILE as u8).u16(tiles.len() as u16).u32(body.0.len() as u32);
        for pair in self.quant.chunks(2) {
            out.u8((pair[0] & 0x0F) | (pair[1] << 4));
        }
        out.bytes(&body.0);
        out.u16(WBT_FRAME_END).u32(8).u8(1).u8(0);
        Message { dest: (left, top, right, bottom), data: out.0 }
    }

    /// The same tiles as a RemoteFX Progressive bitmap stream (MS-RDPEGFX
    /// 2.2.4.2, codec `RDPGFX_CODECID_CAPROGRESSIVE` in Wire To Surface 2) —
    /// what Windows sends `mstsc` of RDP 10: every tile «simple» (whole
    /// quality at once), the same DWT, quantization and RLGR1 as RemoteFX.
    /// Places are the surface's own (tile grid and rectangles).
    pub fn progressive(&mut self, tiles: &[Rect], frame: &[u32], stride: usize, w: usize, h: usize, frame_index: u32) -> Vec<u8> {
        let mut out = Out::default();
        out.u16(PROG_SYNC).u32(12).u32(0xCACC_ACCA).u16(0x0100);
        out.u16(PROG_CONTEXT).u32(10).u8(0).u16(TILE as u16).u8(0);
        out.u16(PROG_FRAME_BEGIN).u32(12).u32(frame_index).u16(1);
        let mut body = Out::default();
        for t in tiles {
            self.tile_as(&mut body, frame, stride, w, h, usize::from(t.x), usize::from(t.y), t.x / 64, t.y / 64, true);
        }
        let region_len = 18 + 8 * tiles.len() + 5 + body.0.len();
        out.u16(PROG_REGION).u32(region_len as u32).u8(TILE as u8).u16(tiles.len() as u16).u8(1).u8(0).u8(0);
        out.u16(tiles.len() as u16).u32(body.0.len() as u32);
        for t in tiles {
            out.u16(t.x).u16(t.y).u16(t.w).u16(t.h);
        }
        for pair in self.quant.chunks(2) {
            out.u8((pair[0] & 0x0F) | (pair[1] << 4));
        }
        out.bytes(&body.0);
        out.u16(PROG_FRAME_END).u32(6);
        out.0
    }

    /// One CBT_TILE of the frame at `(x0, y0)`; points past the frame repeat
    /// its last row and column.
    #[allow(clippy::too_many_arguments)]
    fn tile(&mut self, out: &mut Out, frame: &[u32], stride: usize, w: usize, h: usize, x0: usize, y0: usize, xi: u16, yi: u16) {
        self.tile_as(out, frame, stride, w, h, x0, y0, xi, yi, false);
    }

    /// A tile as CBT_TILE (RemoteFX) or RFX_PROGRESSIVE_TILE_SIMPLE.
    #[allow(clippy::too_many_arguments)]
    fn tile_as(&mut self, out: &mut Out, frame: &[u32], stride: usize, w: usize, h: usize, x0: usize, y0: usize, xi: u16, yi: u16, progressive: bool) {
        load_tile(&mut self.planes, frame, stride, w, h, x0, y0);
        let mut lens = [0u16; 3];
        let at = out.0.len();
        if progressive {
            out.u16(PROG_TILE_SIMPLE).u32(0).u8(0).u8(0).u8(0).u16(xi).u16(yi).u8(0).u16(0).u16(0).u16(0).u16(0);
        } else {
            out.u16(CBT_TILE).u32(0).u8(0).u8(0).u8(0).u16(xi).u16(yi).u16(0).u16(0).u16(0);
        }
        // Where the three lengths are.
        let lens_at = at + if progressive { 14 } else { 13 };
        for (c, len) in lens.iter_mut().enumerate() {
            encode_component(&mut self.planes[c], &mut self.tmp, &self.quant);
            self.bits.clear();
            rlgr1_encode(&self.planes[c], &mut self.bits);
            *len = self.bits.len() as u16;
            out.bytes(&self.bits);
        }
        let block_len = (out.0.len() - at) as u32;
        out.0[at + 2..at + 6].copy_from_slice(&block_len.to_le_bytes());
        for (i, len) in lens.iter().enumerate() {
            out.0[lens_at + 2 * i..lens_at + 2 + 2 * i].copy_from_slice(&len.to_le_bytes());
        }
    }
}

/// RGB of a tile into Y, Cb, Cr in 11.5 fixed point (Y centred on zero).
fn load_tile(planes: &mut [[i16; 4096]; 3], frame: &[u32], stride: usize, w: usize, h: usize, x0: usize, y0: usize) {
    for y in 0..TILE {
        let sy = (y0 + y).min(h - 1);
        let row = &frame[sy * stride..sy * stride + w];
        for x in 0..TILE {
            let p = row[(x0 + x).min(w - 1)];
            let (r, g, b) = (((p >> 16) & 0xFF) as i32, ((p >> 8) & 0xFF) as i32, (p & 0xFF) as i32);
            let i = y * TILE + x;
            planes[0][i] = (((r * 9798 + g * 19235 + b * 3735) >> 10) - 4096) as i16;
            planes[1][i] = ((r * -5535 + g * -10868 + b * 16403) >> 10) as i16;
            planes[2][i] = ((r * 16377 + g * -13714 + b * -2663) >> 10) as i16;
        }
    }
}

/// DWT, quantization and the LL3 differences of one component, in place.
fn encode_component(buf: &mut [i16; 4096], tmp: &mut [i16; 4096], quant: &[u8; 10]) {
    dwt_level(&mut buf[..], tmp, 32);
    dwt_level(&mut buf[3072..], tmp, 16);
    dwt_level(&mut buf[3840..], tmp, 8);
    // (offset, length, quant index): HL1 LH1 HH1 HL2 LH2 HH2 HL3 LH3 HH3 LL3.
    const BANDS: [(usize, usize, usize); 10] =
        [(0, 1024, 8), (1024, 1024, 7), (2048, 1024, 9), (3072, 256, 5), (3328, 256, 4), (3584, 256, 6), (3840, 64, 2), (3904, 64, 1), (3968, 64, 3), (4032, 64, 0)];
    for (offset, len, q) in BANDS {
        // The values are ×32 (11.5): one shift by q-1 brings them to the
        // band's step (the decoder shifts back by q-1).
        let shift = u32::from(quant[q].clamp(6, 15)) - 1;
        let half = 1i32 << (shift - 1);
        for v in &mut buf[offset..offset + len] {
            *v = ((i32::from(*v) + half) >> shift) as i16;
        }
    }
    for i in (4033..4096).rev() {
        buf[i] = buf[i].wrapping_sub(buf[i - 1]);
    }
}

/// One level of the forward DWT of a `2sw`×`2sw` block at the start of
/// `buf` (rows of `2sw`): vertical, then horizontal; the result is HL, LH,
/// HH, LL, each `sw`×`sw`, one after another (the layout the decoder reads).
fn dwt_level(buf: &mut [i16], tmp: &mut [i16; 4096], sw: usize) {
    let tw = sw * 2;
    // Vertical, a row pair at a time (the inner loops run along rows and
    // vectorize): L rows into the top half of tmp, H rows into the bottom.
    {
        let (low, high) = tmp[..tw * tw].split_at_mut(sw * tw);
        for n in 0..sw {
            let s0 = &buf[2 * n * tw..][..tw];
            let s1 = &buf[(2 * n + 1) * tw..][..tw];
            let s2 = if n + 1 < sw { &buf[(2 * n + 2) * tw..][..tw] } else { s0 };
            let (done, rest) = high.split_at_mut(n * tw);
            let h = &mut rest[..tw];
            for x in 0..tw {
                h[x] = ((i32::from(s1[x]) - ((i32::from(s0[x]) + i32::from(s2[x])) >> 1)) >> 1) as i16;
            }
            let h: &[i16] = h;
            let hp: &[i16] = if n == 0 { h } else { &done[(n - 1) * tw..][..tw] };
            let l = &mut low[n * tw..][..tw];
            for x in 0..tw {
                l[x] = (i32::from(s0[x]) + ((i32::from(hp[x]) + i32::from(h[x]) + 1) >> 1)) as i16;
            }
        }
    }
    // Horizontal: L rows give HL (0) and LL (3), H rows give HH (2) and LH (1).
    let size = sw * sw;
    let mut hb = [0i32; 32];
    for y in 0..sw {
        for (src_row, low_band, high_band) in [(y, 3usize, 0usize), (y + sw, 1, 2)] {
            let row = &tmp[src_row * tw..src_row * tw + tw];
            for n in 0..sw {
                let s0 = i32::from(row[2 * n]);
                let s2 = if n + 1 < sw { i32::from(row[2 * n + 2]) } else { s0 };
                hb[n] = (i32::from(row[2 * n + 1]) - ((s0 + s2) >> 1)) >> 1;
            }
            let high = &mut buf[high_band * size + y * sw..][..sw];
            for n in 0..sw {
                high[n] = hb[n] as i16;
            }
            let low = &mut buf[low_band * size + y * sw..][..sw];
            for n in 0..sw {
                let hp = if n == 0 { hb[0] } else { hb[n - 1] };
                low[n] = (i32::from(row[2 * n]) + ((hp + hb[n] + 1) >> 1)) as i16;
            }
        }
    }
}

/// MSB-first bit writer.
struct Bits<'a> {
    out: &'a mut Vec<u8>,
    acc: u32,
    used: u32,
}

impl Bits<'_> {
    fn put(&mut self, value: u32, count: u32) {
        let mut count = count;
        while count > 0 {
            let take = count.min(16);
            let part = (value >> (count - take)) & ((1u32 << take) - 1);
            self.acc = (self.acc << take) | part;
            self.used += take;
            while self.used >= 8 {
                self.used -= 8;
                self.out.push((self.acc >> self.used) as u8);
            }
            self.acc &= (1u32 << self.used) - 1;
            count -= take;
        }
    }
    fn repeat(&mut self, bit: bool, mut count: u32) {
        while count > 0 {
            let take = count.min(16);
            self.put(if bit { 0xFFFF } else { 0 }, take);
            count -= take;
        }
    }
    fn finish(&mut self) {
        if self.used > 0 {
            self.out.push((self.acc << (8 - self.used)) as u8);
            self.used = 0;
            self.acc = 0;
        }
    }
}

const KPMAX: i32 = 80;
const LSGR: i32 = 3;
const UP_GR: i32 = 4;
const DN_GR: i32 = 6;
const UQ_GR: i32 = 3;
const DQ_GR: i32 = 3;

fn update(param: &mut i32, delta: i32) -> i32 {
    *param = (*param + delta).clamp(0, KPMAX);
    *param >> LSGR
}

/// Golomb-Rice code of `val` with parameter `krp` (adapted after).
fn code_gr(bits: &mut Bits<'_>, krp: &mut i32, val: u32) {
    let kr = (*krp >> LSGR) as u32;
    let vk = val >> kr;
    bits.repeat(true, vk);
    bits.put(0, 1);
    if kr > 0 {
        bits.put(val & ((1 << kr) - 1), kr);
    }
    if vk == 0 {
        update(krp, -2);
    } else if vk > 1 {
        update(krp, vk.min(KPMAX as u32) as i32);
    }
}

/// RLGR1 (MS-RDPRFX 3.1.8.1.7.1) of 4096 coefficients, the way FreeRDP's
/// encoder does it (which `mstsc` decodes).
pub fn rlgr1_encode(data: &[i16], out: &mut Vec<u8>) {
    let mut bits = Bits { out, acc: 0, used: 0 };
    let mut k: i32 = 1;
    let mut kp: i32 = 1 << LSGR;
    let mut krp: i32 = 1 << LSGR;
    let mut at = 0usize;
    let n = data.len();
    let next = |at: &mut usize| -> i32 {
        if *at < n {
            *at += 1;
            i32::from(data[*at - 1])
        } else {
            0
        }
    };
    while at < n {
        if k != 0 {
            // Run-length mode: zeros, then one value.
            let mut zeros = 0u32;
            let mut input = next(&mut at);
            while input == 0 && at < n {
                zeros += 1;
                input = next(&mut at);
            }
            let mut runmax = 1u32 << k;
            while zeros >= runmax {
                bits.put(0, 1);
                zeros -= runmax;
                k = update(&mut kp, UP_GR);
                runmax = 1 << k;
            }
            bits.put(1, 1);
            bits.put(zeros, k as u32);
            let mag = input.unsigned_abs();
            bits.put(u32::from(input < 0), 1);
            code_gr(&mut bits, &mut krp, mag.saturating_sub(1));
            k = update(&mut kp, -DN_GR);
        } else {
            let input = next(&mut at);
            let two_ms = if input >= 0 { 2 * input as u32 } else { (-2 * input - 1) as u32 };
            code_gr(&mut bits, &mut krp, two_ms);
            k = if two_ms != 0 { update(&mut kp, -DQ_GR) } else { update(&mut kp, UQ_GR) };
        }
    }
    bits.finish();
}

#[cfg(test)]
pub(crate) mod decode {
    //! A port of FreeRDP's RemoteFX decoder, for the tests.
    use super::*;

    struct Reader<'a> {
        data: &'a [u8],
        bit: usize,
    }

    impl Reader<'_> {
        fn get(&mut self, count: u32) -> u32 {
            let mut v = 0;
            for _ in 0..count {
                let byte = self.data.get(self.bit / 8).copied().unwrap_or(0);
                v = (v << 1) | u32::from((byte >> (7 - self.bit % 8)) & 1);
                self.bit += 1;
            }
            v
        }
        fn gr(&mut self, krp: &mut i32) -> u32 {
            let kr = (*krp >> LSGR) as u32;
            let mut vk = 0;
            while self.get(1) == 1 {
                vk += 1;
            }
            let v = (vk << kr) | self.get(kr);
            if vk == 0 {
                update(krp, -2);
            } else if vk > 1 {
                update(krp, vk.min(KPMAX as u32) as i32);
            }
            v
        }
    }

    pub fn rlgr1_decode(data: &[u8], n: usize) -> Vec<i16> {
        let mut r = Reader { data, bit: 0 };
        let mut out = Vec::with_capacity(n);
        let (mut k, mut kp, mut krp) = (1i32, 8i32, 8i32);
        while out.len() < n {
            if k != 0 {
                let mut run = 0usize;
                while r.get(1) == 0 {
                    run += 1 << k;
                    k = update(&mut kp, UP_GR);
                }
                run += r.get(k as u32) as usize;
                for _ in 0..run {
                    if out.len() < n {
                        out.push(0);
                    }
                }
                let sign = r.get(1);
                let mag = r.gr(&mut krp) as i32 + 1;
                if out.len() < n {
                    out.push(if sign == 1 { -mag } else { mag } as i16);
                }
                k = update(&mut kp, -DN_GR);
            } else {
                let v = r.gr(&mut krp);
                out.push(if v & 1 == 0 { (v >> 1) as i16 } else { -(((v + 1) >> 1) as i32) as i16 });
                k = if v != 0 { update(&mut kp, -DQ_GR) } else { update(&mut kp, UQ_GR) };
            }
        }
        out
    }

    fn idwt_level(buffer: &mut [i16], sw: usize) {
        let tw = sw * 2;
        let mut idwt = vec![0i16; tw * tw];
        let s = sw * sw;
        for y in 0..sw {
            let ll = &buffer[3 * s + y * sw..][..sw].to_vec();
            let hl = &buffer[y * sw..][..sw].to_vec();
            let lh = &buffer[s + y * sw..][..sw].to_vec();
            let hh = &buffer[2 * s + y * sw..][..sw].to_vec();
            for (lo, hi, row) in [(ll, hl, y), (lh, hh, y + sw)] {
                let dst = &mut idwt[row * tw..row * tw + tw];
                let lo = |i: usize| i32::from(lo[i]);
                let hi = |i: usize| i32::from(hi[i]);
                dst[0] = (lo(0) - ((hi(0) + hi(0) + 1) >> 1)) as i16;
                for n in 1..sw {
                    dst[2 * n] = (lo(n) - ((hi(n - 1) + hi(n) + 1) >> 1)) as i16;
                }
                for n in 0..sw - 1 {
                    dst[2 * n + 1] = ((hi(n) << 1) + ((i32::from(dst[2 * n]) + i32::from(dst[2 * n + 2])) >> 1)) as i16;
                }
                let n = sw - 1;
                dst[2 * n + 1] = ((hi(n) << 1) + i32::from(dst[2 * n])) as i16;
            }
        }
        for x in 0..tw {
            let l = |n: usize| i32::from(idwt[n * tw + x]);
            let h = |n: usize| i32::from(idwt[(n + sw) * tw + x]);
            buffer[x] = (l(0) - ((h(0) * 2 + 1) >> 1)) as i16;
            for n in 1..sw {
                buffer[2 * n * tw + x] = (l(n) - ((h(n - 1) + h(n) + 1) >> 1)) as i16;
                buffer[(2 * n - 1) * tw + x] = ((h(n - 1) << 1) + ((i32::from(buffer[(2 * n - 2) * tw + x]) + i32::from(buffer[2 * n * tw + x])) >> 1)) as i16;
            }
            let n = sw - 1;
            buffer[(2 * n + 1) * tw + x] = ((h(n) << 1) + i32::from(buffer[2 * n * tw + x])) as i16;
        }
    }

    /// One component back to 11.5 values.
    pub fn component(data: &[u8], quant: &[u8; 10]) -> Vec<i16> {
        let mut b = rlgr1_decode(data, 4096);
        for i in 4033..4096 {
            b[i] = b[i].wrapping_add(b[i - 1]);
        }
        const BANDS: [(usize, usize, usize); 10] =
            [(0, 1024, 8), (1024, 1024, 7), (2048, 1024, 9), (3072, 256, 5), (3328, 256, 4), (3584, 256, 6), (3840, 64, 2), (3904, 64, 1), (3968, 64, 3), (4032, 64, 0)];
        for (offset, len, q) in BANDS {
            for v in &mut b[offset..offset + len] {
                *v = (i32::from(*v) << (quant[q] - 1)) as i16;
            }
        }
        idwt_level(&mut b[3840..], 8);
        idwt_level(&mut b[3072..], 16);
        idwt_level(&mut b[..], 32);
        b
    }

    /// YCbCr (11.5) to `0x00RRGGBB`, FreeRDP's general routine.
    pub fn to_rgb(y: &[i16], cb: &[i16], cr: &[i16]) -> Vec<u32> {
        (0..y.len())
            .map(|i| {
                let yy = (i32::from(y[i]) + 4096) << 16;
                let (cb, cr) = (i32::from(cb[i]), i32::from(cr[i]));
                let r = ((cr * (1.402525 * 65536.0) as i32 + yy) >> 16) >> 5;
                let g = ((yy - cb * (0.343730 * 65536.0) as i32 - cr * (0.714401 * 65536.0) as i32) >> 16) >> 5;
                let b = ((cb * (1.769905 * 65536.0) as i32 + yy) >> 16) >> 5;
                ((r.clamp(0, 255) as u32) << 16) | ((g.clamp(0, 255) as u32) << 8) | b.clamp(0, 255) as u32
            })
            .collect()
    }

    /// A progressive bitmap stream onto a `w`×`h` surface (simple tiles).
    pub fn progressive(data: &[u8], surface: &mut [u32], w: usize) -> usize {
        let mut at = 0;
        let mut tiles = 0;
        while at + 6 <= data.len() {
            let kind = u16::from_le_bytes([data[at], data[at + 1]]);
            let len = u32::from_le_bytes(data[at + 2..at + 6].try_into().unwrap()) as usize;
            let block = &data[at..at + len];
            if kind == PROG_REGION {
                let num_rects = usize::from(u16::from_le_bytes([block[7], block[8]]));
                let num_quant = usize::from(block[9]);
                let num_tiles = usize::from(u16::from_le_bytes([block[12], block[13]]));
                let q_at = 18 + 8 * num_rects;
                let mut quant = [0u8; 10];
                for (i, q) in block[q_at..q_at + 5].iter().enumerate() {
                    quant[2 * i] = q & 0x0F;
                    quant[2 * i + 1] = q >> 4;
                }
                let mut t = q_at + 5 * num_quant;
                for _ in 0..num_tiles {
                    assert_eq!(u16::from_le_bytes([block[t], block[t + 1]]), PROG_TILE_SIMPLE);
                    let tlen = u32::from_le_bytes(block[t + 2..t + 6].try_into().unwrap()) as usize;
                    let xi = usize::from(u16::from_le_bytes([block[t + 9], block[t + 10]]));
                    let yi = usize::from(u16::from_le_bytes([block[t + 11], block[t + 12]]));
                    let l = [0, 1, 2].map(|c| usize::from(u16::from_le_bytes([block[t + 14 + 2 * c], block[t + 15 + 2 * c]])));
                    let mut p = t + 22;
                    let mut comps = Vec::new();
                    for len in l {
                        comps.push(component(&block[p..p + len], &quant));
                        p += len;
                    }
                    let rgb = to_rgb(&comps[0], &comps[1], &comps[2]);
                    for y in 0..64 {
                        for x in 0..64 {
                            let (sx, sy) = (xi * 64 + x, yi * 64 + y);
                            if sx < w && sy * w + sx < surface.len() {
                                surface[sy * w + sx] = rgb[y * 64 + x];
                            }
                        }
                    }
                    tiles += 1;
                    t += tlen;
                }
            }
            at += len;
        }
        tiles
    }

    /// A whole message onto a `w`×`h` surface (only what this encoder writes).
    pub fn message(data: &[u8], surface: &mut [u32], w: usize, left: usize, top: usize) -> usize {
        let mut at = 0;
        let mut quant = [0u8; 10];
        let mut tiles = 0;
        while at + 6 <= data.len() {
            let kind = u16::from_le_bytes([data[at], data[at + 1]]);
            let len = u32::from_le_bytes(data[at + 2..at + 6].try_into().unwrap()) as usize;
            let block = &data[at..at + len];
            if kind == WBT_EXTENSION {
                let num_quant = usize::from(block[14]);
                let num_tiles = usize::from(u16::from_le_bytes([block[16], block[17]]));
                for (i, q) in block[22..22 + 5].iter().enumerate() {
                    quant[2 * i] = q & 0x0F;
                    quant[2 * i + 1] = q >> 4;
                }
                let mut t = 22 + 5 * num_quant;
                for _ in 0..num_tiles {
                    let tlen = u32::from_le_bytes(block[t + 2..t + 6].try_into().unwrap()) as usize;
                    let xi = usize::from(u16::from_le_bytes([block[t + 9], block[t + 10]]));
                    let yi = usize::from(u16::from_le_bytes([block[t + 11], block[t + 12]]));
                    let l = [0, 1, 2].map(|c| usize::from(u16::from_le_bytes([block[t + 13 + 2 * c], block[t + 14 + 2 * c]])));
                    let mut p = t + 19;
                    let mut comps = Vec::new();
                    for len in l {
                        comps.push(component(&block[p..p + len], &quant));
                        p += len;
                    }
                    let rgb = to_rgb(&comps[0], &comps[1], &comps[2]);
                    for y in 0..64 {
                        for x in 0..64 {
                            let (sx, sy) = (left + xi * 64 + x, top + yi * 64 + y);
                            if sx < w && sy * w + sx < surface.len() {
                                surface[sy * w + sx] = rgb[y * 64 + x];
                            }
                        }
                    }
                    tiles += 1;
                    t += tlen;
                }
            }
            at += len;
        }
        tiles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rlgr1_round_trip() {
        let mut data = [0i16; 4096];
        for (i, v) in data.iter_mut().enumerate() {
            *v = match i % 97 {
                0..=40 => 0,
                41..=60 => (i % 7) as i16 - 3,
                61 => 1200,
                62 => -900,
                _ => ((i * 31) % 23) as i16 - 11,
            };
        }
        data[4095] = 5;
        let mut out = Vec::new();
        rlgr1_encode(&data, &mut out);
        assert_eq!(decode::rlgr1_decode(&out, 4096), data);
        let zeros = [0i16; 4096];
        out.clear();
        rlgr1_encode(&zeros, &mut out);
        assert!(out.len() < 64, "{}", out.len());
        let back = decode::rlgr1_decode(&out, 4096);
        // FreeRDP's encoder codes a trailing zero as 1 (mstsc wants the bits).
        assert!(back[..4095].iter().all(|&v| v == 0));
    }

    fn psnr(a: &[u32], b: &[u32]) -> f64 {
        let mut se = 0f64;
        for (x, y) in a.iter().zip(b) {
            for shift in [0, 8, 16] {
                let d = f64::from(((x >> shift) & 0xFF) as i32 - ((y >> shift) & 0xFF) as i32);
                se += d * d;
            }
        }
        let mse = se / (a.len() as f64 * 3.0);
        if mse == 0.0 { 99.0 } else { 10.0 * (255.0 * 255.0 / mse).log10() }
    }

    /// Encoder speed on the host (`cargo test -p rdp --release rfx_speed
    /// -- --nocapture`): a 1280x720 frame of a smooth picture.
    #[test]
    fn rfx_speed() {
        let (w, h) = (1280usize, 720usize);
        let frame: Vec<u32> = (0..w * h).map(|i| (((i % w) as u32 * 255 / w as u32) << 16) | (((i / w) as u32 * 255 / h as u32) << 8) | ((i * 7 % 255) as u32)).collect();
        let mut tiles = Vec::new();
        for ty in (0..h).step_by(64) {
            for tx in (0..w).step_by(64) {
                tiles.push(Rect { x: tx as u16, y: ty as u16, w: 64.min(w - tx) as u16, h: 64.min(h - ty) as u16 });
            }
        }
        let mut enc = Encoder::default();
        let started = std::time::Instant::now();
        let mut bytes = 0;
        for round in 0..5 {
            for chunk in tiles.chunks(64) {
                bytes += enc.message(chunk, &frame, w, w, h, round).data.len();
            }
        }
        let us = started.elapsed().as_micros() as f64 / (5 * tiles.len()) as f64;
        std::println!("rfx speed: {us:.1} us per tile, {} bytes per frame", bytes / 5);
    }

    #[test]
    fn tiles_round_trip() {
        let (w, h) = (200usize, 130usize);
        let mut frame = vec![0u32; w * h];
        for y in 0..h {
            for x in 0..w {
                frame[y * w + x] = if x > 150 {
                    0x00F0_F0F0
                } else if (x / 9 + y / 13) % 2 == 0 {
                    0x0020_4080
                } else {
                    (((x * 255 / w) as u32) << 16) | (((y * 255 / h) as u32) << 8) | 0x60
                };
            }
        }
        // Text-like strokes.
        for y in 40..50 {
            for x in 60..120 {
                if (x + y) % 3 == 0 {
                    frame[y * w + x] = 0;
                }
            }
        }
        let mut tiles = Vec::new();
        for ty in (0..h).step_by(64) {
            for tx in (0..w).step_by(64) {
                tiles.push(Rect { x: tx as u16, y: ty as u16, w: 64.min(w - tx) as u16, h: 64.min(h - ty) as u16 });
            }
        }
        let mut enc = Encoder::default();
        let msg = enc.message(&tiles, &frame, w, w, h, 1);
        assert_eq!(msg.dest, (0, 0, w as u16, h as u16));
        let mut surface = vec![0u32; w * h];
        assert_eq!(decode::message(&msg.data, &mut surface, w, 0, 0), tiles.len());
        let quality = psnr(&frame, &surface);
        std::println!("rfx: {} tiles, {} bytes, PSNR {quality:.1} dB", tiles.len(), msg.data.len());
        assert!(quality > 30.0, "PSNR {quality}");
        // The fine table (the lossless-looking pass): much closer.
        let mut fine = Encoder { quant: QUANT_FINE, ..Encoder::default() };
        let msg = fine.message(&tiles, &frame, w, w, h, 1);
        let mut surface3 = vec![0u32; w * h];
        decode::message(&msg.data, &mut surface3, w, 0, 0);
        let fine_quality = psnr(&frame, &surface3);
        std::println!("rfx fine: {} bytes, PSNR {fine_quality:.1} dB", msg.data.len());
        assert!(fine_quality > quality);
        // The same as a progressive stream.
        let stream = enc.progressive(&tiles, &frame, w, w, h, 1);
        let mut surface2 = vec![0u32; w * h];
        assert_eq!(decode::progressive(&stream, &mut surface2, w), tiles.len());
        assert_eq!(surface2, surface);
        // A flat area is tiny.
        let flat = vec![0x0033_6699u32; 64 * 64];
        let one = enc.message(&[Rect { x: 0, y: 0, w: 64, h: 64 }], &flat, 64, 64, 64, 2);
        assert!(one.data.len() < 200, "{}", one.data.len());
        let mut s = vec![0u32; 64 * 64];
        decode::message(&one.data, &mut s, 64, 0, 0);
        assert!(psnr(&flat, &s) > 40.0);
        // A part: two tiles of the second row, offset destination.
        let part = [Rect { x: 64, y: 64, w: 64, h: 64 }, Rect { x: 128, y: 64, w: 64, h: 64 }];
        let m = enc.message(&part, &frame, w, w, h, 3);
        assert_eq!(m.dest, (64, 64, 192, 128));
    }
}
