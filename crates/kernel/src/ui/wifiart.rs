//! The Wi-Fi icon (03.12): a fan of four bands as in Windows 11 — a wedge
//! at the bottom and three arcs over it; the lit bands are the signal, the
//! rest stay dim. Drawn by coverage (4×4 samples a point, integers only — the
//! kernel has no FPU context), so it is crisp at scale 1 and 2 alike.

use mini_ui::draw::{self, blend_pixel};
use mini_ui::{Color, Surface};

/// How the icon looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    /// Connected: so many bands lit (1–4).
    Bars(u8),
    /// Not connected: the dim fan and a small cross at its foot.
    Idle,
    /// Wi-Fi switched off: the dim fan struck through.
    Off,
}

impl Look {
    /// The tray's look of the kernel state.
    #[must_use]
    pub const fn of(tray: crate::wifi::Tray) -> Self {
        match tray {
            crate::wifi::Tray::Bars(bars) => Self::Bars(bars),
            crate::wifi::Tray::Off => Self::Off,
            crate::wifi::Tray::Absent | crate::wifi::Tray::Idle => Self::Idle,
        }
    }
}

/// Edges of the bands in hundredths of the fan's radius: the wedge, then
/// three arcs with equal gaps.
const BANDS: [(i64, i64); 4] = [(0, 30), (40, 55), (65, 80), (90, 100)];

/// Alpha of the dim bands.
const DIM: u8 = 0x58;

/// Samples per point along each axis.
const SAMPLES: i64 = 4;

/// Draw the icon in the square `size` at `(x, y)`.
pub fn draw(surface: &mut Surface, x: i32, y: i32, size: u32, look: Look, ink: Color) {
    if !(6..=512).contains(&size) {
        return;
    }
    let lit = match look {
        Look::Bars(bars) => usize::from(bars.min(4)),
        Look::Idle | Look::Off => 0,
    };
    fan(surface, x, y, size, lit, ink);
    let size_i = size as i32;
    let weight = (size * 10 / 11).max(12);
    match look {
        Look::Bars(_) => {}
        Look::Off => {
            // A slash from the top left to the bottom right, as Windows
            // strikes a switched-off radio.
            let inset = size_i / 8;
            draw::line(surface, (x + inset, y + inset), (x + size_i - inset, y + size_i - inset), weight, ink, 255);
        }
        Look::Idle => {
            // A small cross in the free corner beside the wedge's foot.
            let arm = (size_i / 7).max(2);
            let (cx, cy) = (x + size_i - arm - 1, y + size_i - arm - 1);
            draw::line(surface, (cx - arm, cy - arm), (cx + arm, cy + arm), weight, ink, 255);
            draw::line(surface, (cx - arm, cy + arm), (cx + arm, cy - arm), weight, ink, 255);
        }
    }
}

/// The fan itself: `lit` bands from the bottom in `ink`, the rest dim.
fn fan(surface: &mut Surface, x: i32, y: i32, size: u32, lit: usize, ink: Color) {
    // In 1/SAMPLES of a point. The fan opens 45° to either side of the
    // vertical: a point is inside when |dx| <= dy above the apex.
    let unit = SAMPLES;
    let side = i64::from(size) * unit;
    let radius = side * 70 / 100;
    let cx = side / 2;
    // The fan's height is its radius: centred in the square.
    let apex = side / 2 + radius / 2;
    let edges: [(i64, i64); 4] = BANDS.map(|(a, b)| ((radius * a / 100).pow(2), (radius * b / 100).pow(2)));
    // The fan is a little wider than tall (2·R·sin 45° ≈ 1.41·R): one point
    // of margin to either side.
    let reach = (radius * 71 / 100) / unit + 2;
    let (x0, x1) = (i64::from(size) / 2 - reach, i64::from(size) / 2 + reach);
    let (y0, y1) = ((apex - radius) / unit - 1, apex / unit + 1);
    for py in y0..=y1 {
        for px in x0..=x1 {
            let (mut on, mut off) = (0u32, 0u32);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    // Sample centres: (2k + 1) / (2·SAMPLES) of the point.
                    let sample_x = px * unit + sx;
                    let sample_y = py * unit + sy;
                    let dx = (2 * sample_x + 1) - 2 * cx;
                    let dy = 2 * apex - (2 * sample_y + 1);
                    if dy <= 0 || dx.abs() > dy {
                        continue;
                    }
                    let r2 = (dx * dx + dy * dy) / 4;
                    if let Some(band) = edges.iter().position(|(inner, outer)| r2 >= *inner && r2 <= *outer) {
                        if band < lit {
                            on += 1;
                        } else {
                            off += 1;
                        }
                    }
                }
            }
            let total = (SAMPLES * SAMPLES) as u32;
            let (sx, sy) = (x + px as i32, y + py as i32);
            if off > 0 {
                blend_pixel(surface, sx, sy, ink, (off * u32::from(DIM) / total) as u8);
            }
            if on > 0 {
                blend_pixel(surface, sx, sy, ink, (on * 255 / total) as u8);
            }
        }
    }
}
