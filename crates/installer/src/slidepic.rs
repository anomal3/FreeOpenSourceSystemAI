//! The screenshot of a slide (06.12): decoded once, scaled to the size it is
//! drawn at, and blitted with rounded corners and a fade-in. A slide whose
//! picture is missing or does not decode simply has no `SlidePic` and the
//! window shows the icon instead.

use alloc::vec::Vec;

use mini_ui::qoi::Picture;
use mini_ui::{Color, Surface, draw};

/// A picture scaled to `w` x `h`, packed in the pixel format of the screen.
pub struct SlidePic {
    /// The slide it belongs to (index in the list).
    pub slide: usize,
    pub w: u32,
    pub h: u32,
    px: Vec<u32>,
}

impl SlidePic {
    /// Decode `bytes` (QOI) and scale to `w` x `h` (bilinear, 16.16). `None`
    /// when it is not a picture or there is no memory for it.
    #[must_use]
    pub fn new(slide: usize, bytes: &[u8], w: u32, h: u32) -> Option<Self> {
        if w == 0 || h == 0 {
            return None;
        }
        let pic = Picture::decode(bytes)?;
        let rgb = pic.rgb();
        let (sw, sh) = (pic.width as usize, pic.height as usize);
        let mut px = Vec::new();
        px.try_reserve_exact(w as usize * h as usize).ok()?;
        let step_x = ((sw as u64) << 16) / u64::from(w);
        let step_y = ((sh as u64) << 16) / u64::from(h);
        let (max_x, max_y) = (((sw - 1) as u64) << 16, ((sh - 1) as u64) << 16);
        let at = |row: usize, col: usize| {
            let i = (row * sw + col) * 3;
            [
                u32::from(rgb[i]),
                u32::from(rgb[i + 1]),
                u32::from(rgb[i + 2]),
            ]
        };
        for y in 0..u64::from(h) {
            let fy = (step_y * y + step_y / 2).saturating_sub(1 << 15).min(max_y);
            let (r0, wy) = ((fy >> 16) as usize, (fy & 0xFFFF) as u32 >> 8);
            let r1 = (r0 + 1).min(sh - 1);
            for x in 0..u64::from(w) {
                let fx = (step_x * x + step_x / 2).saturating_sub(1 << 15).min(max_x);
                let (c0, wx) = ((fx >> 16) as usize, (fx & 0xFFFF) as u32 >> 8);
                let c1 = (c0 + 1).min(sw - 1);
                let (a, b, c, d) = (at(r0, c0), at(r0, c1), at(r1, c0), at(r1, c1));
                let mut o = [0u8; 3];
                for k in 0..3 {
                    let top = a[k] * (256 - wx) + b[k] * wx;
                    let bottom = c[k] * (256 - wx) + d[k] * wx;
                    o[k] = ((top * (256 - wy) + bottom * wy) >> 16) as u8;
                }
                px.push(Color::rgb(o[0], o[1], o[2]).pixel());
            }
        }
        Some(Self { slide, w, h, px })
    }

    /// Draw at (`x`, `y`) with corners of `radius` and the opacity `alpha`;
    /// a thin light border follows the outline.
    pub fn draw(&self, s: &mut Surface, x: i32, y: i32, radius: u32, alpha: u8) {
        let (sw, sh) = (s.width() as i32, s.height() as i32);
        let r16 = radius as i32 * 16;
        for j in 0..self.h as i32 {
            let sy = y + j;
            if sy < 0 || sy >= sh {
                continue;
            }
            // Distance of the pixel centre from the corner circle's centre
            // (1/16 pixel), zero outside the corner squares.
            let dy = if j < radius as i32 {
                r16 - (j * 16 + 8)
            } else if j >= self.h as i32 - radius as i32 {
                (j * 16 + 8) - (self.h as i32 - radius as i32) * 16
            } else {
                0
            };
            let line = s.row_mut(sy as u32);
            let src = &self.px[j as usize * self.w as usize..][..self.w as usize];
            for (i, &pixel) in src.iter().enumerate() {
                let sx = x + i as i32;
                if sx < 0 || sx >= sw {
                    continue;
                }
                let i = i as i32;
                let dx = if i < radius as i32 {
                    r16 - (i * 16 + 8)
                } else if i >= self.w as i32 - radius as i32 {
                    (i * 16 + 8) - (self.w as i32 - radius as i32) * 16
                } else {
                    0
                };
                let mut a = u32::from(alpha);
                if dx > 0 && dy > 0 {
                    let d = isqrt((dx * dx + dy * dy) as u32) as i32;
                    let cover = (r16 - d + 8).clamp(0, 16) as u32;
                    a = a * (cover * 255 / 16) / 255;
                }
                let slot = &mut line[sx as usize];
                *slot = match a {
                    0 => continue,
                    255.. => pixel,
                    _ => mix(*slot, pixel, a),
                };
            }
        }
        let rect = mini_ui::Rect::new(x, y, self.w, self.h);
        draw::rounded_stroke(
            s,
            rect,
            radius,
            Color::rgb(0xFF, 0xFF, 0xFF),
            (u32::from(alpha) * 90 / 255) as u8,
        );
    }
}

/// `under` towards `over` by `weight` (0..=255), channel by channel (the
/// byte order of the pixel does not matter).
fn mix(under: u32, over: u32, weight: u32) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16, 24] {
        let (u, o) = ((under >> shift) & 0xFF, (over >> shift) & 0xFF);
        out |= ((u * (255 - weight) + o * weight) / 255) << shift;
    }
    out
}

/// Integer square root (rounded down).
fn isqrt(n: u32) -> u32 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}
