//! RemoteFX decoding (MS-RDPRFX), the counterpart of the server's encoder
//! (`rdp::rfx`, 12.12): RLGR1/RLGR3 entropy decoding, dequantization, the
//! inverse DWT (the 5/3 lifting of RemoteFX and the «reduce-extrapolate»
//! variant of RemoteFX Progressive), YCbCr → RGB; and the RemoteFX message
//! (`RDPGFX_CODECID_CAVIDEO`) a server sends an RDP 8.0 client.
//!
//! The integer steps follow FreeRDP's decoder (what Windows' encoder is
//! tested against): the same truncations, the same order.

use alloc::vec::Vec;

pub const TILE: usize = 64;

/// A tile's three planes of coefficients.
pub type Plane = [i16; 4096];

/// Which RLGR variant (MS-RDPRFX 3.1.8.1.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rlgr {
    One,
    Three,
}

/// MSB-first bit reader with a 64-bit window.
pub struct Bits<'a> {
    data: &'a [u8],
    next: usize,
    acc: u64,
    /// Valid bits in `acc` (left-aligned).
    have: u32,
    /// Bits not yet consumed.
    left: usize,
}

impl<'a> Bits<'a> {
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
        let mut bits = Self { data, next: 0, acc: 0, have: 0, left: data.len() * 8 };
        bits.refill();
        bits
    }

    #[inline]
    fn refill(&mut self) {
        while self.have <= 56 {
            let byte = match self.data.get(self.next) {
                Some(&b) => b,
                None => {
                    if self.next >= self.data.len() + 8 {
                        return;
                    }
                    0
                }
            };
            self.next += 1;
            self.acc |= u64::from(byte) << (56 - self.have);
            self.have += 8;
        }
    }

    #[inline]
    #[must_use]
    pub fn left(&self) -> usize {
        self.left
    }

    /// The next `n` (≤ 32) bits; zeros past the end.
    #[inline]
    pub fn get(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        if self.have < n {
            self.refill();
        }
        let v = (self.acc >> (64 - n)) as u32;
        self.skip(n);
        v
    }

    #[inline]
    pub fn skip(&mut self, n: u32) {
        let mut n = n;
        while n > 0 {
            if self.have == 0 {
                self.refill();
                if self.have == 0 {
                    self.left = 0;
                    return;
                }
            }
            let take = n.min(self.have);
            self.acc = if take == 64 { 0 } else { self.acc << take };
            self.have -= take;
            self.left = self.left.saturating_sub(take as usize);
            n -= take;
        }
        if self.have < 32 {
            self.refill();
        }
    }

    /// Count (and consume) leading bits equal to `bit`, up to what is left.
    #[inline]
    fn run_of(&mut self, bit: bool) -> u32 {
        let mut count = 0u32;
        loop {
            if self.have < 32 {
                self.refill();
            }
            let window = if bit { !self.acc } else { self.acc };
            let n = window.leading_zeros().min(self.have).min(self.left as u32);
            count += n;
            self.skip(n);
            if n < 32 || self.left == 0 {
                return count;
            }
        }
    }
}

const KPMAX: i32 = 80;
const LSGR: i32 = 3;
const UP_GR: i32 = 4;
const DN_GR: i32 = 6;
const UQ_GR: i32 = 3;
const DQ_GR: i32 = 3;

/// RLGR decode of up to `out.len()` coefficients; the rest are zeros.
pub fn rlgr_decode(mode: Rlgr, data: &[u8], out: &mut [i16]) {
    let n = out.len();
    let mut at = 0usize;
    let mut bits = Bits::new(data);
    let (mut k, mut kp) = (1i32, 1i32 << LSGR);
    let (mut kr, mut krp) = (1i32, 1i32 << LSGR);
    while bits.left() > 0 && at < n {
        if k != 0 {
            // Run-length mode.
            let vk = bits.run_of(false);
            if bits.left() < 1 {
                break;
            }
            bits.skip(1);
            let mut run = 0usize;
            for _ in 0..vk {
                run += 1 << k;
                kp = (kp + UP_GR).min(KPMAX);
                k = kp >> LSGR;
            }
            if bits.left() < k as usize {
                break;
            }
            run += bits.get(k as u32) as usize;
            if bits.left() < 1 {
                break;
            }
            let sign = bits.get(1);
            let vk = bits.run_of(true);
            if bits.left() < 1 {
                break;
            }
            bits.skip(1);
            if bits.left() < kr as usize {
                break;
            }
            let code = (bits.get(kr as u32) | (vk << kr)) as i32;
            if vk == 0 {
                krp = (krp - 2).max(0);
                kr = krp >> LSGR;
            } else if vk != 1 {
                krp = (krp + vk as i32).min(KPMAX);
                kr = krp >> LSGR;
            }
            kp = (kp - DN_GR).max(0);
            k = kp >> LSGR;
            let mag = (code + 1) as i16;
            let zeros = run.min(n - at);
            out[at..at + zeros].fill(0);
            at += zeros;
            if at < n {
                out[at] = if sign != 0 { mag.wrapping_neg() } else { mag };
                at += 1;
            }
        } else {
            // Golomb-Rice mode.
            let vk = bits.run_of(true);
            if bits.left() < 1 {
                break;
            }
            bits.skip(1);
            if bits.left() < kr as usize {
                break;
            }
            let code = bits.get(kr as u32) | (vk << kr);
            if vk == 0 {
                krp = (krp - 2).max(0);
                kr = krp >> LSGR;
            } else if vk != 1 {
                krp = (krp + vk as i32).min(KPMAX);
                kr = krp >> LSGR;
            }
            match mode {
                Rlgr::One => {
                    let mag = if code == 0 {
                        kp = (kp + UQ_GR).min(KPMAX);
                        k = kp >> LSGR;
                        0
                    } else {
                        kp = (kp - DQ_GR).max(0);
                        k = kp >> LSGR;
                        unzig(code)
                    };
                    out[at] = mag;
                    at += 1;
                }
                Rlgr::Three => {
                    let code = code & 0xFFFF;
                    let width = 32 - code.leading_zeros();
                    if bits.left() < width as usize {
                        break;
                    }
                    let val1 = bits.get(width);
                    let val2 = code.wrapping_sub(val1);
                    if val1 != 0 && val2 != 0 {
                        kp = (kp - 2 * DQ_GR).max(0);
                        k = kp >> LSGR;
                    } else if val1 == 0 && val2 == 0 {
                        kp = (kp + 2 * UQ_GR).min(KPMAX);
                        k = kp >> LSGR;
                    }
                    out[at] = unzig(val1);
                    at += 1;
                    if at < n {
                        out[at] = unzig(val2);
                        at += 1;
                    }
                }
            }
        }
    }
    out[at..].fill(0);
}

#[inline]
fn unzig(code: u32) -> i16 {
    if code & 1 != 0 { (((code + 1) >> 1) as i16).wrapping_neg() } else { (code >> 1) as i16 }
}

/// Bands of the RemoteFX layout: (offset, length, index into the wire
/// quantization of TS_RFX_CODEC_QUANT: LL3 LH3 HL3 HH3 LH2 HL2 HH2 LH1 HL1 HH1).
pub const RFX_BANDS: [(usize, usize, usize); 10] =
    [(0, 1024, 8), (1024, 1024, 7), (2048, 1024, 9), (3072, 256, 5), (3328, 256, 4), (3584, 256, 6), (3840, 64, 2), (3904, 64, 1), (3968, 64, 3), (4032, 64, 0)];

/// The quantization of a band as the five bytes of the wire give it.
#[must_use]
pub fn quant_of(bytes: &[u8]) -> [u8; 10] {
    let mut q = [0u8; 10];
    for (i, b) in bytes.iter().take(5).enumerate() {
        q[2 * i] = b & 0x0F;
        q[2 * i + 1] = b >> 4;
    }
    q
}

/// Dequantize (with the LL3 differences undone first) a RemoteFX component.
pub fn dequantize(buf: &mut Plane, quant: &[u8; 10]) {
    for i in 4033..4096 {
        buf[i] = buf[i].wrapping_add(buf[i - 1]);
    }
    for (offset, len, q) in RFX_BANDS {
        let shift = u32::from(quant[q].saturating_sub(1)).min(15);
        if shift > 0 {
            for v in &mut buf[offset..offset + len] {
                *v = v.wrapping_shl(shift);
            }
        }
    }
}

/// One level of the inverse DWT of RemoteFX on the block at the start of
/// `buf` (HL, LH, HH, LL of `sw`×`sw` each → `2sw`×`2sw`).
fn idwt_level(buf: &mut [i16], tmp: &mut [i16], sw: usize) {
    let tw = sw * 2;
    let s = sw * sw;
    // Horizontal: L rows (LL + HL) into tmp[..sw*tw], H rows (LH + HH) after.
    for y in 0..sw {
        for (low, high, dst_row) in [(3 * s, 0, y), (s, 2 * s, y + sw)] {
            let lo = &buf[low + y * sw..][..sw];
            let hi = &buf[high + y * sw..][..sw];
            let dst = &mut tmp[dst_row * tw..][..tw];
            dst[0] = (i32::from(lo[0]) - ((i32::from(hi[0]) * 2 + 1) >> 1)) as i16;
            for n in 1..sw {
                dst[2 * n] = (i32::from(lo[n]) - ((i32::from(hi[n - 1]) + i32::from(hi[n]) + 1) >> 1)) as i16;
            }
            for n in 0..sw - 1 {
                dst[2 * n + 1] = ((i32::from(hi[n]) << 1) + ((i32::from(dst[2 * n]) + i32::from(dst[2 * n + 2])) >> 1)) as i16;
            }
            dst[tw - 1] = ((i32::from(hi[sw - 1]) << 1) + i32::from(dst[tw - 2])) as i16;
        }
    }
    // Vertical, a row at a time (the inner loops run along rows).
    let (l, h) = tmp[..tw * tw].split_at(sw * tw);
    {
        let row0 = &mut buf[..tw];
        for x in 0..tw {
            row0[x] = (i32::from(l[x]) - ((i32::from(h[x]) * 2 + 1) >> 1)) as i16;
        }
    }
    for n in 1..sw {
        let (done, rest) = buf.split_at_mut(2 * n * tw);
        let even = &mut rest[..tw];
        let lr = &l[n * tw..][..tw];
        let hp = &h[(n - 1) * tw..][..tw];
        let hn = &h[n * tw..][..tw];
        for x in 0..tw {
            even[x] = (i32::from(lr[x]) - ((i32::from(hp[x]) + i32::from(hn[x]) + 1) >> 1)) as i16;
        }
        let (before, odd) = done.split_at_mut((2 * n - 1) * tw);
        let prev = &before[(2 * n - 2) * tw..][..tw];
        let odd = &mut odd[..tw];
        for x in 0..tw {
            odd[x] = ((i32::from(hp[x]) << 1) + ((i32::from(prev[x]) + i32::from(even[x])) >> 1)) as i16;
        }
    }
    let (before, last) = buf.split_at_mut((tw - 1) * tw);
    let prev = &before[(tw - 2) * tw..][..tw];
    let hl = &h[(sw - 1) * tw..][..tw];
    for x in 0..tw {
        last[x] = ((i32::from(hl[x]) << 1) + i32::from(prev[x])) as i16;
    }
}

/// The inverse DWT of RemoteFX: three levels.
pub fn idwt(buf: &mut Plane, tmp: &mut Plane) {
    idwt_level(&mut buf[3840..], tmp, 8);
    idwt_level(&mut buf[3072..], tmp, 16);
    idwt_level(&mut buf[..], tmp, 32);
}

// ---------------------------------------------------------------------------
// The reduce-extrapolate DWT of RemoteFX Progressive (MS-RDPEGFX 3.2.8.1.2)
// ---------------------------------------------------------------------------

fn band_l(level: usize) -> usize {
    (64 >> level) + 1
}

fn band_h(level: usize) -> usize {
    if level == 1 { (64 >> 1) - 1 } else { (64 + (1 << (level - 1))) >> level }
}

/// Inverse lifting along one line: `low`/`high` read with `get(i)`,
/// `put(i, v)` writes output `i` (`low_count + high_count` of them).
#[inline]
fn extrapolate_line(low: impl Fn(usize) -> i32, high: impl Fn(usize) -> i32, mut put: impl FnMut(usize, i32), low_count: usize, high_count: usize) {
    let mut h0 = high(0);
    let mut x0 = i32::from((low(0) - h0) as i16);
    let mut x2 = x0;
    let mut o = 0;
    for j in 0..high_count - 1 {
        let h1 = high(j + 1);
        let l0 = low(j + 1);
        x2 = i32::from((l0 - (h0 + h1) / 2) as i16);
        let x1 = i32::from((((x0 + x2) / 2) + 2 * h0) as i16);
        put(o, x0);
        put(o + 1, x1);
        o += 2;
        x0 = x2;
        h0 = h1;
    }
    let j = high_count;
    if low_count <= high_count + 1 {
        if low_count <= high_count {
            put(o, x2);
            put(o + 1, x2 + 2 * h0);
        } else {
            let l0 = low(j);
            let x0n = i32::from((l0 - h0) as i16);
            put(o, x2);
            put(o + 1, ((x0n + x2) / 2) + 2 * h0);
            put(o + 2, x0n);
        }
    } else {
        let l0 = low(j);
        let x0n = i32::from((l0 - h0 / 2) as i16);
        put(o, x2);
        put(o + 1, ((x0n + x2) / 2) + 2 * h0);
        put(o + 2, x0n);
        let l1 = low(j + 1);
        put(o + 3, (x0n + l1) / 2);
    }
}

fn extrapolate_block(buf: &mut [i16], tmp: &mut [i16], level: usize) {
    let nl = band_l(level);
    let nh = band_h(level);
    let step = nl + nh;
    let hl_at = 0;
    let lh_at = nh * nl;
    let hh_at = lh_at + nl * nh;
    let ll_at = hh_at + nh * nh;
    let h_at = nl * step;
    // Horizontal: LL + HL → L (nl rows), LH + HH → H (nh rows).
    for row in 0..nl {
        let (ll, hl) = (&buf[ll_at + row * nl..][..nl], &buf[hl_at + row * nh..][..nh]);
        let dst = &mut tmp[row * step..][..step];
        extrapolate_line(|i| i32::from(ll[i]), |i| i32::from(hl[i]), |i, v| dst[i] = v as i16, nl, nh);
    }
    for row in 0..nh {
        let (lh, hh) = (&buf[lh_at + row * nl..][..nl], &buf[hh_at + row * nh..][..nh]);
        let dst = &mut tmp[h_at + row * step..][..step];
        extrapolate_line(|i| i32::from(lh[i]), |i| i32::from(hh[i]), |i, v| dst[i] = v as i16, nl, nh);
    }
    // Vertical: L + H → the block, `step`×`step` at the start of `buf`.
    for x in 0..step {
        let t: &[i16] = tmp;
        extrapolate_line(|i| i32::from(t[i * step + x]), |i| i32::from(t[h_at + i * step + x]), |i, v| buf[i * step + x] = v as i16, nl, nh);
    }
}

/// The inverse reduce-extrapolate DWT (bands 33/31, 17/16, 9/8).
pub fn idwt_extrapolate(buf: &mut Plane, tmp: &mut Plane) {
    extrapolate_block(&mut buf[3807..], tmp, 3);
    extrapolate_block(&mut buf[3007..], tmp, 2);
    extrapolate_block(&mut buf[..], tmp, 1);
}

// ---------------------------------------------------------------------------
// Colour
// ---------------------------------------------------------------------------

/// YCbCr (11.5 fixed point, Y centred on zero) → `0xFFRRGGBB`, 64×64 into
/// `dst` (`stride` points per row), only `w`×`h` of it from (`sx`, `sy`).
#[allow(clippy::too_many_arguments)]
pub fn to_rgb(y: &Plane, cb: &Plane, cr: &Plane, dst: &mut [u32], stride: usize, sx: usize, sy: usize, w: usize, h: usize) {
    let cr_r = (1.402_525_f32 * 65536.0) as i32;
    let cr_g = (0.714_401_f32 * 65536.0) as i32;
    let cb_g = (0.343_730_f32 * 65536.0) as i32;
    let cb_b = (1.769_905_f32 * 65536.0) as i32;
    for row in 0..h {
        let at = (sy + row) * TILE + sx;
        let (yr, br, rr) = (&y[at..at + w], &cb[at..at + w], &cr[at..at + w]);
        let out = &mut dst[row * stride..row * stride + w];
        for i in 0..w {
            let yy = i32::from(yr[i]) + 4096;
            let cbv = i32::from(br[i]).clamp(-16384, 16383);
            let crv = i32::from(rr[i]).clamp(-16384, 16383);
            let r = (yy + ((crv * cr_r) >> 16)) >> 5;
            let g = (yy + ((-(cbv * cb_g) - crv * cr_g) >> 16)) >> 5;
            let b = (yy + ((cbv * cb_b) >> 16)) >> 5;
            out[i] = 0xFF00_0000 | ((r.clamp(0, 255) as u32) << 16) | ((g.clamp(0, 255) as u32) << 8) | b.clamp(0, 255) as u32;
        }
    }
}

/// Buffers for decoding tiles (no allocation per tile).
pub struct Work {
    pub planes: [Plane; 3],
    pub tmp: Plane,
}

impl Default for Work {
    fn default() -> Self {
        Self { planes: [[0; 4096]; 3], tmp: [0; 4096] }
    }
}

impl Work {
    /// A RemoteFX tile: three components, each RLGR + dequant + DWT.
    pub fn rfx_tile(&mut self, mode: Rlgr, data: [&[u8]; 3], quants: [&[u8; 10]; 3]) {
        for c in 0..3 {
            rlgr_decode(mode, data[c], &mut self.planes[c]);
            dequantize(&mut self.planes[c], quants[c]);
            idwt(&mut self.planes[c], &mut self.tmp);
        }
    }
}

// ---------------------------------------------------------------------------
// RemoteFX messages (MS-RDPRFX 2.2.2)
// ---------------------------------------------------------------------------

const WBT_CONTEXT: u16 = 0xCCC3;
const WBT_REGION: u16 = 0xCCC6;
const WBT_EXTENSION: u16 = 0xCCC7;
const CBT_TILESET: u16 = 0xCAC2;
const CBT_TILE: u16 = 0xCAC3;
const ENTROPY_RLGR3: u16 = 4;

/// What a RemoteFX decoder keeps between messages (video mode sends the
/// context only once).
#[derive(Default)]
pub struct RfxDecoder {
    rlgr3: bool,
    work: Work,
    tile: Vec<u32>,
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*d.get(at)?, *d.get(at + 1)?]))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([*d.get(at)?, *d.get(at + 1)?, *d.get(at + 2)?, *d.get(at + 3)?]))
}

/// Rectangles (left, top, right, bottom exclusive) clipped one by the other.
fn clip(a: (usize, usize, usize, usize), b: (usize, usize, usize, usize)) -> Option<(usize, usize, usize, usize)> {
    let r = (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3));
    (r.0 < r.2 && r.1 < r.3).then_some(r)
}

impl RfxDecoder {
    /// Decode a RemoteFX message onto `surface` (`stride` points per row,
    /// `height` rows) with tiles and rectangles relative to (`left`, `top`);
    /// `damage` gets the surface rectangles that changed.
    #[allow(clippy::too_many_arguments)]
    pub fn message(&mut self, data: &[u8], surface: &mut [u32], stride: usize, height: usize, left: usize, top: usize, damage: &mut Vec<(usize, usize, usize, usize)>) -> bool {
        if self.tile.len() != 4096 {
            self.tile = alloc::vec![0; 4096];
        }
        let mut rects: Vec<(usize, usize, usize, usize)> = Vec::new();
        let mut at = 0;
        while at + 6 <= data.len() {
            let Some(kind) = u16_at(data, at) else { return false };
            let Some(len) = u32_at(data, at + 2) else { return false };
            let len = len as usize;
            if len < 6 || at + len > data.len() {
                return false;
            }
            let block = &data[at..at + len];
            match kind {
                WBT_CONTEXT => {
                    // codecId, channelId, ctxId, tileSize, properties.
                    if let Some(props) = u16_at(block, 11) {
                        self.rlgr3 = (props >> 9) & 0x0F == ENTROPY_RLGR3;
                    }
                }
                WBT_REGION => {
                    rects.clear();
                    let count = usize::from(u16_at(block, 9).unwrap_or(0));
                    for i in 0..count {
                        let p = 11 + 8 * i;
                        let (Some(x), Some(y), Some(w), Some(h)) = (u16_at(block, p), u16_at(block, p + 2), u16_at(block, p + 4), u16_at(block, p + 6)) else { break };
                        let (x, y) = (left + usize::from(x), top + usize::from(y));
                        rects.push((x, y, x + usize::from(w), y + usize::from(h)));
                    }
                    if count == 0 {
                        // No rectangles: the whole area of the tiles.
                        rects.push((left, top, stride, height));
                    }
                }
                WBT_EXTENSION if u16_at(block, 8) == Some(CBT_TILESET) => {
                    if !self.tileset(block, surface, stride, height, left, top, &rects, damage) {
                        return false;
                    }
                }
                _ => {}
            }
            at += len;
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn tileset(&mut self, block: &[u8], surface: &mut [u32], stride: usize, height: usize, left: usize, top: usize, rects: &[(usize, usize, usize, usize)], damage: &mut Vec<(usize, usize, usize, usize)>) -> bool {
        // blockType, blockLen, codecId, channelId, subtype, idx, properties,
        // numQuant, tileSize, numTiles, tilesDataSize, quants, tiles.
        let Some(props) = u16_at(block, 12) else { return false };
        let mode = if (props >> 10) & 0x0F == ENTROPY_RLGR3 || self.rlgr3 { Rlgr::Three } else { Rlgr::One };
        let num_quant = usize::from(*block.get(14).unwrap_or(&0));
        let num_tiles = usize::from(u16_at(block, 16).unwrap_or(0));
        let mut quants = Vec::with_capacity(num_quant);
        for i in 0..num_quant {
            let Some(bytes) = block.get(22 + 5 * i..27 + 5 * i) else { return false };
            quants.push(quant_of(bytes));
        }
        let mut t = 22 + 5 * num_quant;
        for _ in 0..num_tiles {
            let (Some(kind), Some(len)) = (u16_at(block, t), u32_at(block, t + 2)) else { return false };
            let len = len as usize;
            if kind != CBT_TILE || len < 19 || t + len > block.len() {
                return false;
            }
            let tb = &block[t..t + len];
            let qi = [usize::from(tb[6]), usize::from(tb[7]), usize::from(tb[8])];
            let (xi, yi) = (usize::from(u16_at(tb, 9).unwrap_or(0)), usize::from(u16_at(tb, 11).unwrap_or(0)));
            let lens = [usize::from(u16_at(tb, 13).unwrap_or(0)), usize::from(u16_at(tb, 15).unwrap_or(0)), usize::from(u16_at(tb, 17).unwrap_or(0))];
            if qi.iter().any(|&q| q >= quants.len()) || 19 + lens[0] + lens[1] + lens[2] > len {
                return false;
            }
            let y = &tb[19..19 + lens[0]];
            let cb = &tb[19 + lens[0]..19 + lens[0] + lens[1]];
            let cr = &tb[19 + lens[0] + lens[1]..19 + lens[0] + lens[1] + lens[2]];
            self.work.rfx_tile(mode, [y, cb, cr], [&quants[qi[0]], &quants[qi[1]], &quants[qi[2]]]);
            let (tx, ty) = (left + xi * TILE, top + yi * TILE);
            for &r in rects {
                let Some(c) = clip(r, (tx, ty, (tx + TILE).min(stride), (ty + TILE).min(height))) else { continue };
                let w = c.2 - c.0;
                let Some(dst) = surface.get_mut(c.1 * stride + c.0..) else { continue };
                let [py, pcb, pcr] = &self.work.planes;
                to_rgb(py, pcb, pcr, dst, stride, c.0 - tx, c.1 - ty, w, c.3 - c.1);
                damage.push(c);
            }
            t += len;
        }
        true
    }
}

#[cfg(test)]
pub(crate) mod tests_support {
    use alloc::vec::Vec;
    use rdp::bitmap::Rect;

    pub(crate) fn picture(w: usize, h: usize) -> Vec<u32> {
        let mut frame = alloc::vec![0u32; w * h];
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
        for y in 40..50 {
            for x in 60..120 {
                if (x + y) % 3 == 0 {
                    frame[y * w + x] = 0;
                }
            }
        }
        frame
    }

    pub(crate) fn tiles_of(w: usize, h: usize) -> Vec<Rect> {
        let mut tiles = Vec::new();
        for ty in (0..h).step_by(64) {
            for tx in (0..w).step_by(64) {
                tiles.push(Rect { x: tx as u16, y: ty as u16, w: 64.min(w - tx) as u16, h: 64.min(h - ty) as u16 });
            }
        }
        tiles
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use super::tests_support::{picture, tiles_of};
    use rdp::bitmap::Rect;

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

    #[test]
    fn rlgr1_round_trip_with_the_server_encoder() {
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
        rdp::rfx::rlgr1_encode(&data, &mut out);
        let mut back = [0i16; 4096];
        rlgr_decode(Rlgr::One, &out, &mut back);
        assert_eq!(back, data);
    }

    #[test]
    fn remotefx_message_round_trip() {
        let (w, h) = (200usize, 130usize);
        let frame = picture(w, h);
        let tiles = tiles_of(w, h);
        let mut enc = rdp::rfx::Encoder::default();
        let msg = enc.message(&tiles, &frame, w, w, h, 1);
        let mut surface = alloc::vec![0u32; w * h];
        let mut damage = Vec::new();
        let mut dec = RfxDecoder::default();
        assert!(dec.message(&msg.data, &mut surface, w, h, usize::from(msg.dest.0), usize::from(msg.dest.1), &mut damage));
        assert_eq!(damage.len(), tiles.len());
        let masked: Vec<u32> = surface.iter().map(|p| p & 0x00FF_FFFF).collect();
        let quality = psnr(&frame, &masked);
        std::println!("rfx decode: PSNR {quality:.1} dB");
        assert!(quality > 38.0, "{quality}");
        // A part of the frame, offset destination.
        let part = [Rect { x: 64, y: 64, w: 64, h: 64 }];
        let m = enc.message(&part, &frame, w, w, h, 2);
        let mut s2 = alloc::vec![0u32; w * h];
        damage.clear();
        assert!(dec.message(&m.data, &mut s2, w, h, usize::from(m.dest.0), usize::from(m.dest.1), &mut damage));
        assert_eq!(damage, alloc::vec![(64, 64, 128, 128)]);
        assert_eq!(s2[100 * w + 100] & 0x00FF_FFFF, masked[100 * w + 100]);
        assert_eq!(s2[10 * w + 10], 0);
    }

    #[test]
    fn rlgr3_known_stream() {
        // GR mode pairs: encode by hand: k starts at 1 (RL mode), so first a
        // run of 0 zeros then value; checks only that it does not panic and
        // fills the output.
        let mut out = [7i16; 4096];
        rlgr_decode(Rlgr::Three, &[0xA5, 0x5A, 0xFF, 0x00, 0x12], &mut out);
        assert!(out[100..].iter().all(|&v| v == 0));
    }
}
