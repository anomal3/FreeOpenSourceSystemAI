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
                _ => return Err(ProgressiveError::Corrupt),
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
            let (qy, qcb, qcr) = (usize::from(tile[6.min(len - 1)]), usize::from(*tile.get(7).unwrap_or(&0)), usize::from(*tile.get(8).unwrap_or(&0)));
            let xi = usize::from(u16_at(tile, 9)?);
            let yi = usize::from(u16_at(tile, 11)?);
            if qy >= quants.len() || qcb >= quants.len() || qcr >= quants.len() {
                return Err(ProgressiveError::Corrupt);
            }
            let q = [quants[qy], quants[qcb], quants[qcr]];
            let index = yi * state.grid_w + xi;
            if xi >= state.grid_w || index >= state.tiles.len() {
                return Err(ProgressiveError::Corrupt);
            }
            match kind {
                TILE_SIMPLE | TILE_FIRST => {
                    let simple = kind == TILE_SIMPLE;
                    let tile_flags = *tile.get(13).ok_or(ProgressiveError::Truncated)?;
                    let (quality, lens_at) = if simple { (0xFF, 14) } else { (*tile.get(14).ok_or(ProgressiveError::Truncated)?, 15) };
                    let prog = if quality == 0xFF { [[0; 10]; 3] } else { *progs.get(usize::from(quality)).ok_or(ProgressiveError::Corrupt)? };
                    let lens = [usize::from(u16_at(tile, lens_at)?), usize::from(u16_at(tile, lens_at + 2)?), usize::from(u16_at(tile, lens_at + 4)?)];
                    let mut d = lens_at + 8;
                    let mut parts: [&[u8]; 3] = [&[]; 3];
                    for (c, part) in parts.iter_mut().enumerate() {
                        *part = tile.get(d..d + lens[c]).ok_or(ProgressiveError::Truncated)?;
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
                    let quality = *tile.get(13).ok_or(ProgressiveError::Truncated)?;
                    let prog = if quality == 0xFF { [[0; 10]; 3] } else { *progs.get(usize::from(quality)).ok_or(ProgressiveError::Corrupt)? };
                    let mut lens = [0usize; 6];
                    for (i, l) in lens.iter_mut().enumerate() {
                        *l = usize::from(u16_at(tile, 14 + 2 * i)?);
                    }
                    let mut d = 26;
                    let mut parts: [&[u8]; 6] = [&[]; 6];
                    for (i, part) in parts.iter_mut().enumerate() {
                        *part = tile.get(d..d + lens[i]).ok_or(ProgressiveError::Truncated)?;
                        d += lens[i];
                    }
                    let Some(st) = state.tiles[index].as_mut() else {
                        // An upgrade of a tile never seen: nothing to add to.
                        continue;
                    };
                    for c in 0..3 {
                        let bit_pos = add(&q[c], &prog[c]);
                        let mut num_bits = [0i32; 10];
                        for i in 0..10 {
                            num_bits[i] = st.bit_pos[c][i] - bit_pos[i];
                        }
                        st.bit_pos[c] = bit_pos;
                        upgrade_component(&mut st.current[c], &mut st.sign[c], &bit_pos, &num_bits, parts[2 * c], parts[2 * c + 1]);
                        let buf = &mut self.work.planes[c];
                        buf.copy_from_slice(&st.current[c]);
                        if extrapolate {
                            rfx::idwt_extrapolate(buf, &mut self.work.tmp);
                        } else {
                            rfx::idwt(buf, &mut self.work.tmp);
                        }
                    }
                }
                _ => return Err(ProgressiveError::Corrupt),
            }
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

fn upgrade_component(current: &mut Plane, sign: &mut [i8; 4096], bit_pos: &Quant, num_bits: &Quant, srl: &[u8], raw: &[u8]) {
    let mut srl = Srl { bits: Bits::new(srl), kp: 8, nz: 0, mode: false };
    let mut raw = Bits::new(raw);
    for (b, &(offset, length, qi)) in BANDS_X.iter().enumerate() {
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
