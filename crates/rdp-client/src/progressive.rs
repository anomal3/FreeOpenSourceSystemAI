//! RemoteFX Progressive (MS-RDPEGFX 2.2.4.2, `RDPGFX_CODECID_CAPROGRESSIVE`
//! in Wire To Surface 2): what Windows 10/11 send `mstsc` for pictures when
//! H.264 is off. Tiles of 64×64 come «simple» (whole quality), or «first»
//! (a coarse pass) followed by «upgrade» passes that add bits of the same
//! coefficients — so the decoder keeps, per tile of each surface, the
//! coefficients and their signs between messages.
//!
//! Windows uses the reduce-extrapolate DWT (band sizes 33/31, 17/16, 9/8)
//! and RLGR1; our own `rdpd` sends simple tiles with the RemoteFX DWT.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::rfx::{self, Bits, Plane, Rlgr, TILE, Work};

const SYNC: u16 = 0xCCC0;
const FRAME_BEGIN: u16 = 0xCCC1;
const FRAME_END: u16 = 0xCCC2;
const CONTEXT: u16 = 0xCCC3;
const REGION: u16 = 0xCCC4;
const TILE_SIMPLE: u16 = 0xCCC5;
const TILE_FIRST: u16 = 0xCCC6;
const TILE_UPGRADE: u16 = 0xCCC7;

const SUBBAND_DIFFING: u8 = 0x01;
const TILE_DIFFERENCE: u8 = 0x01;
const REDUCE_EXTRAPOLATE: u8 = 0x01;

/// Quantization in the order of RFX_COMPONENT_CODEC_QUANT of the
/// progressive codec: LL3 HL3 LH3 HH3 HL2 LH2 HH2 HL1 LH1 HH1.
type Quant = [i32; 10];

/// Bands (offset, length, quant index) of the RemoteFX layout.
const BANDS: [(usize, usize, usize); 10] =
    [(0, 1024, 7), (1024, 1024, 8), (2048, 1024, 9), (3072, 256, 4), (3328, 256, 5), (3584, 256, 6), (3840, 64, 1), (3904, 64, 2), (3968, 64, 3), (4032, 64, 0)];
/// Bands of the reduce-extrapolate layout.
const BANDS_X: [(usize, usize, usize); 10] =
    [(0, 1023, 7), (1023, 1023, 8), (2046, 961, 9), (3007, 272, 4), (3279, 272, 5), (3551, 256, 6), (3807, 72, 1), (3879, 72, 2), (3951, 64, 3), (4015, 81, 0)];

fn quant_of(bytes: &[u8]) -> Quant {
    let mut q = [0i32; 10];
    for (i, b) in bytes.iter().take(5).enumerate() {
        q[2 * i] = i32::from(b & 0x0F);
        q[2 * i + 1] = i32::from(b >> 4);
    }
    q
}

fn add(a: &Quant, b: &Quant) -> Quant {
    core::array::from_fn(|i| a[i] + b[i])
}

/// What a tile keeps between passes.
struct TileState {
    current: [Plane; 3],
    sign: [[i8; 4096]; 3],
    bit_pos: [Quant; 3],
}

/// The tiles of one surface.
pub struct SurfaceTiles {
    grid_w: usize,
    tiles: Vec<Option<Box<TileState>>>,
}

impl SurfaceTiles {
    #[must_use]
    pub fn new(width: usize, height: usize) -> Self {
        let grid_w = width.div_ceil(TILE).max(1);
        let grid_h = height.div_ceil(TILE).max(1);
        let mut tiles = Vec::new();
        tiles.resize_with(grid_w * grid_h, || None);
        Self { grid_w, tiles }
    }
}

/// The decoder (one per channel; tile state per surface).
#[derive(Default)]
pub struct Progressive {
    work: Work,
    subband_diffing: bool,
    /// Tiles decoded (statistics).
    pub tiles: u64,
    /// Tiles that could not be decoded, and why the last one.
    pub bad_tiles: u64,
    pub last_bad: String,
}

fn short(kind: u16) -> String {
    format!("tile {kind:#x} shorter than its fields")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressiveError {
    Truncated,
    Corrupt,
}

fn u16_at(d: &[u8], at: usize) -> Result<u16, ProgressiveError> {
    Ok(u16::from_le_bytes([*d.get(at).ok_or(ProgressiveError::Truncated)?, *d.get(at + 1).ok_or(ProgressiveError::Truncated)?]))
}

fn u32_at(d: &[u8], at: usize) -> Result<u32, ProgressiveError> {
    Ok(u16_at(d, at)? as u32 | (u32::from(u16_at(d, at + 2)?) << 16))
}

type R = (usize, usize, usize, usize);

impl Progressive {
    /// A progressive bitmap stream onto `surface` (`stride` × `height`),
    /// tile state in `state`; changed rectangles into `damage`.
    pub fn decode(&mut self, data: &[u8], state: &mut SurfaceTiles, surface: &mut [u32], stride: usize, height: usize, damage: &mut Vec<R>) -> Result<(), ProgressiveError> {
        let mut at = 0;
        while at < data.len() {
            let kind = u16_at(data, at)?;
            let len = u32_at(data, at + 2)? as usize;
            if len < 6 || at + len > data.len() {
                return Err(ProgressiveError::Truncated);
            }
            let block = &data[at..at + len];
            match kind {
                SYNC | FRAME_BEGIN | FRAME_END => {}
                CONTEXT => {
                    // ctxId, tileSize, flags.
                    self.subband_diffing = block.get(9).is_some_and(|f| f & SUBBAND_DIFFING != 0);
                }
                REGION => self.region(block, state, surface, stride, height, damage)?,
                // Something newer than this decoder: its length is known.
                _ => {}
            }
            at += len;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn region(&mut self, block: &[u8], state: &mut SurfaceTiles, surface: &mut [u32], stride: usize, height: usize, damage: &mut Vec<R>) -> Result<(), ProgressiveError> {
        // tileSize, numRects, numQuant, numProgQuant, flags, numTiles, tileDataSize.
        let num_rects = usize::from(u16_at(block, 7)?);
        let num_quant = usize::from(*block.get(9).ok_or(ProgressiveError::Truncated)?);
        let num_prog = usize::from(*block.get(10).ok_or(ProgressiveError::Truncated)?);
        let flags = *block.get(11).ok_or(ProgressiveError::Truncated)?;
        let num_tiles = usize::from(u16_at(block, 12)?);
        let extrapolate = flags & REDUCE_EXTRAPOLATE != 0;
        let mut p = 18;
        let mut rects = Vec::with_capacity(num_rects);
        for _ in 0..num_rects {
            let (x, y, w, h) = (usize::from(u16_at(block, p)?), usize::from(u16_at(block, p + 2)?), usize::from(u16_at(block, p + 4)?), usize::from(u16_at(block, p + 6)?));
            rects.push((x, y, (x + w).min(stride), (y + h).min(height)));
            p += 8;
        }
        let mut quants = Vec::with_capacity(num_quant);
        for _ in 0..num_quant {
            quants.push(quant_of(block.get(p..p + 5).ok_or(ProgressiveError::Truncated)?));
            p += 5;
        }
        let mut progs: Vec<[Quant; 3]> = Vec::with_capacity(num_prog);
        for _ in 0..num_prog {
            let b = block.get(p..p + 16).ok_or(ProgressiveError::Truncated)?;
            progs.push([quant_of(&b[1..6]), quant_of(&b[6..11]), quant_of(&b[11..16])]);
            p += 16;
        }
        for _ in 0..num_tiles {
            let kind = u16_at(block, p)?;
            let len = u32_at(block, p + 2)? as usize;
            if len < 6 || p + len > block.len() {
                return Err(ProgressiveError::Truncated);
            }
            let tile = &block[p..p + len];
            p += len;
            // One bad tile costs that tile only (13.12 aborted the block).
            let (xi, yi) = match self.tile(kind, tile, &quants, &progs, state, extrapolate) {
                Ok(Some(at)) => at,
                Ok(None) => continue,
                Err(why) => {
                    self.bad_tiles += 1;
                    self.last_bad = why;
                    continue;
                }
            };
            self.tiles += 1;
            // Onto the surface, inside the region's rectangles.
            let (tx, ty) = (xi * TILE, yi * TILE);
            let tile_rect = (tx, ty, (tx + TILE).min(stride), (ty + TILE).min(height));
            for &r in &rects {
                let c = (r.0.max(tile_rect.0), r.1.max(tile_rect.1), r.2.min(tile_rect.2), r.3.min(tile_rect.3));
                if c.0 >= c.2 || c.1 >= c.3 {
                    continue;
                }
                let Some(dst) = surface.get_mut(c.1 * stride + c.0..) else { continue };
                let [py, pcb, pcr] = &self.work.planes;
                rfx::to_rgb(py, pcb, pcr, dst, stride, c.0 - tx, c.1 - ty, c.2 - c.0, c.3 - c.1);
                damage.push(c);
            }
        }
        Ok(())
    }

    /// One tile of a region; `Ok(Some((x, y)))` — its place in the grid
    /// with the pixels in `self.work.planes`, `Ok(None)` — nothing to draw.
    #[allow(clippy::too_many_arguments)]
    fn tile(&mut self, kind: u16, tile: &[u8], quants: &[Quant], progs: &[[Quant; 3]], state: &mut SurfaceTiles, extrapolate: bool) -> Result<Option<(usize, usize)>, String> {
        let len = tile.len();
        let (qy, qcb, qcr) = (usize::from(tile[6.min(len - 1)]), usize::from(*tile.get(7).unwrap_or(&0)), usize::from(*tile.get(8).unwrap_or(&0)));
        let xi = usize::from(u16_at(tile, 9).map_err(|_| short(kind))?);
        let yi = usize::from(u16_at(tile, 11).map_err(|_| short(kind))?);
        if qy >= quants.len() || qcb >= quants.len() || qcr >= quants.len() {
            return Err(format!("quant index {qy}/{qcb}/{qcr} of {}", quants.len()));
        }
        let q = [quants[qy], quants[qcb], quants[qcr]];
        let index = yi * state.grid_w + xi;
        if xi >= state.grid_w || index >= state.tiles.len() {
            return Err(format!("tile {xi},{yi} outside the surface grid ({} wide, {} tiles)", state.grid_w, state.tiles.len()));
        }
        match kind {
            TILE_SIMPLE | TILE_FIRST => {
                let simple = kind == TILE_SIMPLE;
                let tile_flags = *tile.get(13).ok_or_else(|| short(kind))?;
                let (quality, lens_at) = if simple { (0xFF, 14) } else { (*tile.get(14).ok_or_else(|| short(kind))?, 15) };
                let prog = if quality == 0xFF { [[0; 10]; 3] } else { *progs.get(usize::from(quality)).ok_or_else(|| format!("quality {quality} of {} progressive quants", progs.len()))? };
                let lens = [usize::from(u16_at(tile, lens_at).map_err(|_| short(kind))?), usize::from(u16_at(tile, lens_at + 2).map_err(|_| short(kind))?), usize::from(u16_at(tile, lens_at + 4).map_err(|_| short(kind))?)];
                let mut d = lens_at + 8;
                let mut parts: [&[u8]; 3] = [&[]; 3];
                for (c, part) in parts.iter_mut().enumerate() {
                    *part = tile.get(d..d + lens[c]).ok_or_else(|| short(kind))?;
                    d += lens[c];
                }
                let st = state.tiles[index].get_or_insert_with(|| {
                    Box::new(TileState { current: [[0; 4096]; 3], sign: [[0; 4096]; 3], bit_pos: [[0; 10]; 3] })
                });
                let diff = tile_flags & TILE_DIFFERENCE != 0;
                for c in 0..3 {
                    let bit_pos = add(&q[c], &prog[c]);
                    st.bit_pos[c] = bit_pos;
                    let buf = &mut self.work.planes[c];
                    rfx::rlgr_decode(Rlgr::One, parts[c], buf);
                    for (s, &v) in st.sign[c].iter_mut().zip(buf.iter()) {
                        *s = v.signum() as i8;
                    }
                    let (bands, ll3) = if extrapolate { (&BANDS_X, 4015) } else { (&BANDS, 4032) };
                    for i in ll3 + 1..4096 {
                        buf[i] = buf[i].wrapping_add(buf[i - 1]);
                    }
                    for &(offset, length, qi) in bands {
                        let shift = (bit_pos[qi] - 1).clamp(0, 15) as u32;
                        if shift > 0 {
                            for v in &mut buf[offset..offset + length] {
                                *v = v.wrapping_shl(shift);
                            }
                        }
                    }
                    if diff {
                        for (v, &cur) in buf.iter_mut().zip(st.current[c].iter()) {
                            *v = v.wrapping_add(cur);
                        }
                    }
                    st.current[c].copy_from_slice(&buf[..]);
                    if extrapolate {
                        rfx::idwt_extrapolate(buf, &mut self.work.tmp);
                    } else {
                        rfx::idwt(buf, &mut self.work.tmp);
                    }
                }
            }
            TILE_UPGRADE => {
                let quality = *tile.get(13).ok_or_else(|| short(kind))?;
                let prog = if quality == 0xFF { [[0; 10]; 3] } else { *progs.get(usize::from(quality)).ok_or_else(|| format!("quality {quality} of {} progressive quants", progs.len()))? };
                let mut lens = [0usize; 6];
                for (i, l) in lens.iter_mut().enumerate() {
                    *l = usize::from(u16_at(tile, 14 + 2 * i).map_err(|_| short(kind))?);
                }
                let mut d = 26;
                let mut parts: [&[u8]; 6] = [&[]; 6];
                for (i, part) in parts.iter_mut().enumerate() {
                    *part = tile.get(d..d + lens[i]).ok_or_else(|| short(kind))?;
                    d += lens[i];
                }
                let Some(st) = state.tiles[index].as_mut() else {
                    // An upgrade of a tile never seen: nothing to add to.
                    return Ok(None);
                };
                for c in 0..3 {
                    let bit_pos = add(&q[c], &prog[c]);
                    let mut num_bits = [0i32; 10];
                    for i in 0..10 {
                        num_bits[i] = st.bit_pos[c][i] - bit_pos[i];
                    }
                    st.bit_pos[c] = bit_pos;
                    upgrade_component(if extrapolate { &BANDS_X } else { &BANDS }, &mut st.current[c], &mut st.sign[c], &bit_pos, &num_bits, parts[2 * c], parts[2 * c + 1]);
                    let buf = &mut self.work.planes[c];
                    buf.copy_from_slice(&st.current[c]);
                    if extrapolate {
                        rfx::idwt_extrapolate(buf, &mut self.work.tmp);
                    } else {
                        rfx::idwt(buf, &mut self.work.tmp);
                    }
                }
            }
            _ => return Err(format!("block {kind:#x} among the tiles")),
        }
        Ok(Some((xi, yi)))
    }
}

/// The SRL (sign/run-length) reader of upgrade passes.
struct Srl<'a> {
    bits: Bits<'a>,
    kp: u32,
    nz: u32,
    mode: bool,
}

impl Srl<'_> {
    fn read(&mut self, num_bits: u32) -> i16 {
        if self.nz > 0 {
            self.nz -= 1;
            return 0;
        }
        let k = self.kp / 8;
        if !self.mode {
            if self.bits.get(1) == 0 {
                self.nz = (1 << k) - 1;
                self.kp = (self.kp + 4).min(80);
                return 0;
            }
            self.mode = true;
            self.nz = if k > 0 { self.bits.get(k) } else { 0 };
            if self.nz > 0 {
                self.nz -= 1;
                return 0;
            }
        }
        self.mode = false;
        let sign = self.bits.get(1);
        self.kp = self.kp.saturating_sub(6);
        if num_bits == 1 {
            return if sign != 0 { -1 } else { 1 };
        }
        let mut mag = 1u32;
        let max = (1u32 << num_bits) - 1;
        while mag < max {
            if self.bits.get(1) != 0 {
                break;
            }
            mag += 1;
        }
        let mag = mag.min(i16::MAX as u32) as i16;
        if sign != 0 { -mag } else { mag }
    }
}

fn upgrade_component(bands: &[(usize, usize, usize); 10], current: &mut Plane, sign: &mut [i8; 4096], bit_pos: &Quant, num_bits: &Quant, srl: &[u8], raw: &[u8]) {
    let mut srl = Srl { bits: Bits::new(srl), kp: 8, nz: 0, mode: false };
    let mut raw = Bits::new(raw);
    for (b, &(offset, length, qi)) in bands.iter().enumerate() {
        let n = num_bits[qi];
        if n <= 0 {
            continue;
        }
        let n = n.min(16) as u32;
        let shift = (bit_pos[qi] - 1).clamp(0, 15) as u32;
        let ll = b == 9;
        for i in offset..offset + length {
            let input: i16 = if ll {
                raw.get(n) as i16
            } else if sign[i] > 0 {
                raw.get(n) as i16
            } else if sign[i] < 0 {
                (raw.get(n) as i16).wrapping_neg()
            } else {
                let v = srl.read(n);
                sign[i] = v.signum() as i8;
                v
            };
            current[i] = current[i].wrapping_add(((input as i32 as u32) << shift) as i16);
        }
    }
}

/// A fresh tile table for a new surface.
#[must_use]
pub fn surface(width: u16, height: u16) -> SurfaceTiles {
    SurfaceTiles::new(usize::from(width), usize::from(height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn our_server_simple_tiles_decode_like_remotefx() {
        let (w, h) = (200usize, 130usize);
        let frame = crate::rfx::tests_support::picture(w, h);
        let tiles = crate::rfx::tests_support::tiles_of(w, h);
        let mut enc = rdp::rfx::Encoder::default();
        let stream = enc.progressive(&tiles, &frame, w, w, h, 1);
        let mut surface = vec![0u32; w * h];
        let mut state = SurfaceTiles::new(w, h);
        let mut damage = Vec::new();
        Progressive::default().decode(&stream, &mut state, &mut surface, w, h, &mut damage).unwrap();
        // The same picture as the RemoteFX message of the same tiles.
        let msg = enc.message(&tiles, &frame, w, w, h, 1);
        let mut s2 = vec![0u32; w * h];
        let mut d2 = Vec::new();
        assert!(crate::rfx::RfxDecoder::default().message(&msg.data, &mut s2, w, h, 0, 0, &mut d2));
        assert_eq!(surface, s2);
        assert_eq!(damage.len(), tiles.len());
    }

    // ---- A small encoder of the Windows side (14.12): tiles «first» and
    // «upgrade» with the reduce-extrapolate layout, the way MS-RDPEGFX
    // 3.1.8.1 describes them, to check the decoder against itself at full
    // quality (simple tile of the same coefficients).

    struct BitOut {
        out: Vec<u8>,
        acc: u32,
        used: u32,
    }

    impl BitOut {
        fn new() -> Self {
            Self { out: Vec::new(), acc: 0, used: 0 }
        }
        fn put(&mut self, value: u32, n: u32) {
            for i in (0..n).rev() {
                self.acc = (self.acc << 1) | ((value >> i) & 1);
                self.used += 1;
                if self.used == 8 {
                    self.out.push(self.acc as u8);
                    self.acc = 0;
                    self.used = 0;
                }
            }
        }
        fn finish(mut self) -> Vec<u8> {
            if self.used > 0 {
                self.out.push((self.acc << (8 - self.used)) as u8);
            }
            self.out
        }
    }

    /// The SRL writer, the mirror of [`Srl::read`].
    struct SrlOut {
        bits: BitOut,
        kp: u32,
        zeros: u32,
    }

    impl SrlOut {
        fn value(&mut self, v: i16, num_bits: u32) {
            if v == 0 {
                self.zeros += 1;
                return;
            }
            loop {
                let k = self.kp / 8;
                if self.zeros < (1 << k) {
                    break;
                }
                self.bits.put(0, 1);
                self.zeros -= 1 << k;
                self.kp = (self.kp + 4).min(80);
            }
            let k = self.kp / 8;
            self.bits.put(1, 1);
            self.bits.put(self.zeros, k);
            self.zeros = 0;
            self.bits.put(u32::from(v < 0), 1);
            self.kp = self.kp.saturating_sub(6);
            if num_bits == 1 {
                assert_eq!(v.unsigned_abs(), 1);
                return;
            }
            let mag = u32::from(v.unsigned_abs());
            let max = (1u32 << num_bits) - 1;
            assert!(mag >= 1 && mag <= max);
            self.bits.put(0, mag - 1);
            if mag < max {
                self.bits.put(1, 1);
            }
        }
    }

    fn quant_bytes(q: &Quant) -> [u8; 5] {
        core::array::from_fn(|i| (q[2 * i] as u8 & 0x0F) | ((q[2 * i + 1] as u8) << 4))
    }

    fn put16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_le_bytes());
    }

    fn block(kind: u16, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        put16(&mut out, kind);
        out.extend_from_slice(&(6 + body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    /// A region of `tiles` (already blocks) over one 64×64 rectangle at the
    /// tile (`tx`, `ty`), reduce-extrapolate, with these quants.
    fn region(tx: u16, ty: u16, quants: &[Quant], progs: &[[Quant; 3]], tiles: &[Vec<u8>]) -> Vec<u8> {
        let mut b = vec![64u8];
        put16(&mut b, 1);
        b.push(quants.len() as u8);
        b.push(progs.len() as u8);
        b.push(REDUCE_EXTRAPOLATE);
        put16(&mut b, tiles.len() as u16);
        b.extend_from_slice(&(tiles.iter().map(Vec::len).sum::<usize>() as u32).to_le_bytes());
        for v in [tx * 64, ty * 64, 64, 64] {
            put16(&mut b, v);
        }
        for q in quants {
            b.extend_from_slice(&quant_bytes(q));
        }
        for (i, p) in progs.iter().enumerate() {
            b.push(i as u8);
            for c in p {
                b.extend_from_slice(&quant_bytes(c));
            }
        }
        for t in tiles {
            b.extend_from_slice(t);
        }
        let mut stream = block(SYNC, &[0xCA, 0xAC, 0xCC, 0xCA, 0, 1]);
        stream.extend(block(FRAME_BEGIN, &[0, 0, 0, 0, 1, 0]));
        stream.extend(block(CONTEXT, &[0, 64, 0, 0]));
        stream.extend(block(REGION, &b));
        stream.extend(block(FRAME_END, &[]));
        stream
    }

    /// RLGR1 of a component with LL3 differences (as the encoder sends).
    fn rlgr(values: &[i16; 4096]) -> Vec<u8> {
        let mut d = *values;
        for i in (4016..4096).rev() {
            d[i] = values[i].wrapping_sub(values[i - 1]);
        }
        let mut out = Vec::new();
        rdp::rfx::rlgr1_encode(&d, &mut out);
        out
    }

    fn tile_simple(tx: u16, ty: u16, comps: &[[i16; 4096]; 3]) -> Vec<u8> {
        let data: Vec<Vec<u8>> = comps.iter().map(rlgr).collect();
        let mut b = vec![0u8, 0, 0];
        put16(&mut b, tx);
        put16(&mut b, ty);
        b.push(0);
        for d in &data {
            put16(&mut b, d.len() as u16);
        }
        put16(&mut b, 0);
        for d in &data {
            b.extend_from_slice(d);
        }
        block(TILE_SIMPLE, &b)
    }

    /// Value of coefficient `i` sent at precision `p` (bits dropped):
    /// magnitudes are cut for the bands with signs, LL3 is shifted.
    fn coarse(v: i16, p: i32, ll: bool) -> i16 {
        if ll { v >> p } else { (v.unsigned_abs() >> p) as i16 * v.signum() }
    }

    fn band_of(i: usize) -> (usize, bool) {
        let b = BANDS_X.iter().position(|&(o, l, _)| i >= o && i < o + l).unwrap();
        (BANDS_X[b].2, b == 9)
    }

    fn tile_first(tx: u16, ty: u16, comps: &[[i16; 4096]; 3], prog: &[Quant; 3]) -> Vec<u8> {
        let sent: Vec<[i16; 4096]> = (0..3)
            .map(|c| {
                core::array::from_fn(|i| {
                    let (qi, ll) = band_of(i);
                    coarse(comps[c][i], prog[c][qi], ll)
                })
            })
            .collect();
        let data: Vec<Vec<u8>> = sent.iter().map(rlgr).collect();
        let mut b = vec![0u8, 0, 0];
        put16(&mut b, tx);
        put16(&mut b, ty);
        b.push(0);
        b.push(0); // quality: progs[0]
        for d in &data {
            put16(&mut b, d.len() as u16);
        }
        put16(&mut b, 0);
        for d in &data {
            b.extend_from_slice(d);
        }
        block(TILE_FIRST, &b)
    }

    /// Upgrade from `prog` to full quality (0xFF).
    fn tile_upgrade(tx: u16, ty: u16, comps: &[[i16; 4096]; 3], prog: &[Quant; 3]) -> Vec<u8> {
        let mut parts = Vec::new();
        for c in 0..3 {
            let mut srl = SrlOut { bits: BitOut::new(), kp: 8, zeros: 0 };
            let mut raw = BitOut::new();
            for &(offset, length, qi) in &BANDS_X {
                let n = prog[c][qi] as u32;
                if n == 0 {
                    continue;
                }
                let ll = offset == 4015;
                for i in offset..offset + length {
                    let v = comps[c][i];
                    let first = coarse(v, n as i32, ll);
                    let mask = (1u32 << n) - 1;
                    if ll {
                        raw.put(v as u16 as u32 & mask, n);
                    } else if first != 0 {
                        raw.put(u32::from(v.unsigned_abs()) & mask, n);
                    } else {
                        srl.value(v, n);
                    }
                }
            }
            parts.push(srl.bits.finish());
            parts.push(raw.finish());
        }
        let mut b = vec![0u8, 0, 0];
        put16(&mut b, tx);
        put16(&mut b, ty);
        b.push(0xFF);
        for p in &parts {
            put16(&mut b, p.len() as u16);
        }
        for p in &parts {
            b.extend_from_slice(p);
        }
        block(TILE_UPGRADE, &b)
    }

    /// Coefficients that look like a picture's: big LL3, small sparse
    /// high bands (deterministic).
    fn coefficients(seed: u32) -> [[i16; 4096]; 3] {
        let mut x = seed.wrapping_mul(2_654_435_761).max(1);
        let mut rnd = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        core::array::from_fn(|c| {
            core::array::from_fn(|i| {
                let r = rnd();
                if i >= 4015 {
                    (r % 400) as i16 - 200 + if c == 0 { 100 } else { 0 }
                } else if i >= 3807 {
                    (r % 61) as i16 - 30
                } else if r % 4 == 0 {
                    (r % 41) as i16 - 20
                } else {
                    0
                }
            })
        })
    }

    #[test]
    fn first_then_upgrade_equals_simple_tile() {
        let (w, h) = (128usize, 64usize);
        let comps = coefficients(7);
        let quant: Quant = [6, 6, 6, 6, 7, 7, 8, 8, 8, 9];
        // Coarse pass: 1..3 bits fewer per band.
        let prog_one: Quant = [2, 1, 1, 2, 2, 2, 3, 3, 3, 3];
        let prog = [prog_one, prog_one, [1; 10]];
        let tiles_simple = region(1, 0, &[quant], &[], &[tile_simple(1, 0, &comps)]);
        let mut want = vec![0u32; w * h];
        let mut st = SurfaceTiles::new(w, h);
        let mut dec = Progressive::default();
        let mut damage = Vec::new();
        dec.decode(&tiles_simple, &mut st, &mut want, w, h, &mut damage).unwrap();
        assert_eq!(dec.tiles, 1);
        assert_eq!(dec.bad_tiles, 0, "{}", dec.last_bad);
        assert_eq!(damage, vec![(64, 0, 128, 64)]);

        let mut got = vec![0u32; w * h];
        let mut st = SurfaceTiles::new(w, h);
        let mut dec = Progressive::default();
        let first = region(1, 0, &[quant], &[prog], &[tile_first(1, 0, &comps, &prog)]);
        dec.decode(&first, &mut st, &mut got, w, h, &mut damage).unwrap();
        let coarse_picture = got.clone();
        assert_ne!(coarse_picture, want, "the coarse pass is not the whole picture");
        // The coarse picture is close already.
        let near = coarse_picture.iter().zip(&want).filter(|(a, b)| {
            let d = |s: u32| ((*a >> s) & 0xFF).abs_diff((*b >> s) & 0xFF);
            d(0) <= 48 && d(8) <= 48 && d(16) <= 48
        });
        assert!(near.count() > w * h * 3 / 4);
        let upgrade = region(1, 0, &[quant], &[prog], &[tile_upgrade(1, 0, &comps, &prog)]);
        dec.decode(&upgrade, &mut st, &mut got, w, h, &mut damage).unwrap();
        assert_eq!(dec.bad_tiles, 0, "{}", dec.last_bad);
        assert_eq!(dec.tiles, 2);
        // The coefficients came back exactly: the same picture.
        let state = st.tiles[1].as_ref().unwrap();
        for c in 0..3 {
            for i in 0..4096 {
                let (qi, _) = band_of(i);
                let want_coeff = comps[c][i].wrapping_shl((quant[qi] - 1) as u32);
                assert_eq!(state.current[c][i], want_coeff, "component {c}, coefficient {i}");
            }
        }
        assert_eq!(got, want);
        // Nothing drawn left of the tile.
        assert!(got.chunks(w).all(|row| row[..64].iter().all(|&p| p == 0)));
    }

    #[test]
    fn a_bad_tile_costs_only_itself() {
        let (w, h) = (192usize, 64usize);
        let comps = coefficients(3);
        let quant: Quant = [6; 10];
        let good = tile_simple(0, 0, &comps);
        let mut bad = tile_simple(2, 0, &comps);
        bad[6] = 5; // quant index past the one quant
        let outside = tile_simple(9, 0, &comps);
        let also_good = tile_simple(1, 0, &comps);
        let stream = region(0, 0, &[quant], &[], &[good, bad, outside, also_good]);
        let mut surface = vec![0u32; w * h];
        let mut st = SurfaceTiles::new(w, h);
        let mut dec = Progressive::default();
        let mut damage = Vec::new();
        // The region's rectangle covers only tile 0: widen it to all three.
        let mut stream = stream;
        let at = stream.windows(8).position(|x| x == [0, 0, 0, 0, 64, 0, 64, 0]).unwrap();
        stream[at + 4..at + 6].copy_from_slice(&192u16.to_le_bytes());
        dec.decode(&stream, &mut st, &mut surface, w, h, &mut damage).unwrap();
        assert_eq!(dec.tiles, 2);
        assert_eq!(dec.bad_tiles, 2, "{}", dec.last_bad);
        assert!(dec.last_bad.contains("outside"), "{}", dec.last_bad);
        assert_eq!(surface[0], surface[64], "tiles 0 and 1 carry the same coefficients");
        assert_eq!(surface[128], 0, "tile 2 was bad");
    }

    #[test]
    fn extrapolate_dwt_of_a_flat_tile_is_flat() {
        // Only LL3 set: every point the same after the inverse transform.
        let mut buf = [0i16; 4096];
        for v in &mut buf[4015..] {
            *v = 640;
        }
        let mut tmp = [0i16; 4096];
        rfx::idwt_extrapolate(&mut buf, &mut tmp);
        assert!(buf.iter().all(|&v| v == 640), "{:?}", &buf[..70]);
    }
}
