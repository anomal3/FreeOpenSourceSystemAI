//! Snap Assist (29.11, Roman on two 2560x1440 monitors, as in Windows 11):
//! a window dropped on a half of a monitor leaves the other half empty, and
//! there the miniatures of the other open windows are offered - a click on
//! one puts it on that half; a click elsewhere or Esc closes the offer.
//!
//! Only the layout and the hit test live here; the compositor draws the
//! cards straight from the window surfaces when it composes a frame (like
//! the taskbar thumbnails, `thumbs`), so a miniature is what is on the screen.

use alloc::vec::Vec;

use mini_ui::{Rect, Surface};

use super::window::App;

/// Gap between the cards and around them (unscaled).
pub const GAP: u32 = 16;
/// Height of a card's title line (unscaled).
pub const HEAD_H: u32 = 32;
/// Widest card (unscaled): a few windows on a 2560 monitor stay readable.
const CARD_MAX_W: u32 = 360;

/// The offer on the empty half.
pub struct Assist {
    /// The empty half the chosen window goes to.
    pub half: Rect,
    /// Offered windows, card by card.
    pub apps: Vec<App>,
    /// Cards on the screen.
    pub cards: Vec<Rect>,
    /// Card under the pointer.
    pub hovered: Option<usize>,
}

impl Assist {
    /// Lay the cards of `apps` (with their sizes) out on `half`: a grid of
    /// equal cards, as many columns as make them widest, centred. `None` -
    /// nothing to offer or no room.
    #[must_use]
    pub fn new(half: Rect, apps: Vec<(App, Rect)>, scale: mini_ui::Scale) -> Option<Self> {
        let n = apps.len() as u32;
        if n == 0 || half.is_empty() {
            return None;
        }
        let px = |value: u32| value * scale;
        let gap = px(GAP);
        let head = px(HEAD_H);
        let room_w = half.w.saturating_sub(gap * 2);
        let room_h = half.h.saturating_sub(gap * 2);
        // The best column count: the widest card that still fits in height.
        let mut best: Option<(u32, u32, u32)> = None;
        for cols in 1..=n {
            let rows = n.div_ceil(cols);
            let w = (room_w.saturating_sub(gap * (cols - 1)) / cols).min(px(CARD_MAX_W));
            let h = w * 5 / 8 + head;
            if w < px(80) {
                break;
            }
            if h * rows + gap * (rows - 1) <= room_h && best.is_none_or(|(_, bw, _)| w > bw) {
                best = Some((cols, w, h));
            }
        }
        let (cols, w, h) = best?;
        let rows = n.div_ceil(cols);
        let grid_w = cols * w + gap * (cols - 1);
        let grid_h = rows * h + gap * (rows - 1);
        let x0 = half.x + (half.w as i32 - grid_w as i32) / 2;
        let y0 = half.y + (half.h as i32 - grid_h as i32) / 2;
        let cards = (0..n)
            .map(|i| {
                let (c, r) = (i % cols, i / cols);
                Rect::new(x0 + (c * (w + gap)) as i32, y0 + (r * (h + gap)) as i32, w, h)
            })
            .collect();
        Some(Self { half, apps: apps.into_iter().map(|(app, _)| app).collect(), cards, hovered: None })
    }

    /// Card under the point.
    #[must_use]
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.cards.iter().position(|card| card.contains(x, y))
    }

    /// Where the miniature of card `card` goes inside it.
    #[must_use]
    pub fn shot_rect(card: Rect, scale: mini_ui::Scale) -> Rect {
        let pad: u32 = 8u32 * scale;
        let head: u32 = HEAD_H * scale;
        Rect::new(card.x + pad as i32, card.y + head as i32, card.w.saturating_sub(pad * 2), card.h.saturating_sub(head + pad))
    }
}

/// Draw `src` shrunk into `shot` (proportions kept, centred) on `back`, rows
/// shifted by `dy` (the band of the frame); only the rows inside `band`.
pub fn draw_miniature(back: &mut Surface, src: &Surface, shot: Rect, band: Rect, dy: i32) {
    let (sw, sh) = (src.width().max(1), src.height().max(1));
    if shot.w == 0 || shot.h == 0 {
        return;
    }
    let (dw, dh) = if u64::from(sw) * u64::from(shot.h) > u64::from(sh) * u64::from(shot.w) {
        (shot.w, (u64::from(sh) * u64::from(shot.w) / u64::from(sw)).max(1) as u32)
    } else {
        ((u64::from(sw) * u64::from(shot.h) / u64::from(sh)).max(1) as u32, shot.h)
    };
    let ox = shot.x + (shot.w as i32 - dw as i32) / 2;
    let oy = shot.y + (shot.h as i32 - dh as i32) / 2;
    let mut line: Vec<u32> = Vec::new();
    if line.try_reserve_exact(dw as usize).is_err() {
        return;
    }
    for ty in 0..dh as i32 {
        let screen_y = oy + ty;
        if screen_y < band.y || screen_y >= band.bottom() {
            continue;
        }
        let target = screen_y + dy;
        if target < 0 || target >= back.height() as i32 {
            continue;
        }
        let sy = (ty as u64 * u64::from(sh) / u64::from(dh)) as u32;
        let row = src.row(sy);
        line.clear();
        line.extend((0..dw).map(|tx| row[(u64::from(tx) * u64::from(sw) / u64::from(dw)) as usize] | 0xFF00_0000));
        let out = back.row_mut(target as u32);
        for (tx, pixel) in line.iter().enumerate() {
            let x = ox + tx as i32;
            if x >= 0 && (x as usize) < out.len() {
                out[x as usize] = *pixel;
            }
        }
    }
}
