//! The desktop of a remote session on virtual monitors (11.12, `rdpd`).
//!
//! Roman: «ноутбук FossAi 1920x1080, а клиент 2560x1440 — показывать
//! 2560x1440 и перестраивать интерфейс». As a Windows session takes the size
//! of `mstsc`, the desktop moves onto monitors of the client's size for the
//! session: pictures in memory (`Backend::Remote`), nobody scans them out —
//! the session sees them through the capture mirror like any other frame.
//! The move is the same as a change of the monitor layout
//! ([`Compositor::adopt_outputs`]): panel, «Пуск», icons and wallpaper are
//! laid out anew, windows move inside the new work area, nothing is closed.
//!
//! The physical monitors are not touched: no mode is set, their pictures
//! stay where they are. They are parked here with their slots, get one still
//! picture «Удалённый сеанс» (as the console of a Windows machine shows the
//! lock while somebody works over RDP), and come back as they were when the
//! session ends — one more [`Compositor::adopt_outputs`].

use alloc::string::String;
use alloc::vec::Vec;

use mini_ui::{Color, Rect, Screen, Surface};

use super::{Compositor, MAX_OUTPUTS, OutputSlot, Status};
use crate::display::outputs::Backend;

/// Largest side and area of the session desktop (two 2560x1440 or one 4K
/// screen fit; more would take the kernel heap from everything else).
const MAX_SIDE: u32 = 8192;
const MAX_POINTS: u64 = 3840 * 2160 * 2;

/// The physical monitors while a session runs, and the memory of the
/// virtual ones (the slots point into it).
pub struct RemoteScreen {
    physical: Vec<OutputSlot>,
    memory: Vec<Vec<u32>>,
}

impl Compositor {
    /// Does a remote session run on virtual monitors now.
    #[must_use]
    pub fn remote_screen(&self) -> bool {
        self.remote.is_some()
    }

    /// Move the desktop onto virtual monitors at `rects` (desktop
    /// coordinates from 0,0; the first one is the primary), or to new ones of
    /// a session that runs already (the client resized its window). `format`
    /// — the pixel format of the physical screens (the desktop draws in one).
    /// `who` goes onto the physical monitors.
    pub fn enter_remote(&mut self, rects: &[Rect], format: boot_info::PixelFormat, who: &str, status: &Status) -> Result<(), String> {
        if rects.is_empty() || rects.len() > MAX_OUTPUTS {
            return Err(alloc::format!("{} monitors (1..{MAX_OUTPUTS})", rects.len()));
        }
        let mut points = 0u64;
        for r in rects {
            if r.w < 320 || r.h < 200 || r.w > MAX_SIDE || r.h > MAX_SIDE || r.x < 0 || r.y < 0 {
                return Err(alloc::format!("monitor {}x{} at {},{} is out of range", r.w, r.h, r.x, r.y));
            }
            points += u64::from(r.w) * u64::from(r.h);
        }
        if points > MAX_POINTS {
            return Err(alloc::format!("{points} points is more than {MAX_POINTS}"));
        }
        // Memory first, as for a change of mode: nothing is switched when
        // there is not enough.
        let layers = self.prepare_layout(rects, 0).ok_or_else(|| String::from("no memory for the panel and the band of the session desktop"))?;
        let mut memory: Vec<Vec<u32>> = Vec::new();
        let mut slots = Vec::new();
        for (i, r) in rects.iter().enumerate() {
            let count = r.w as usize * r.h as usize;
            let mut pixels: Vec<u32> = Vec::new();
            if pixels.try_reserve_exact(count).is_err() {
                return Err(alloc::format!("no memory for a {}x{} screen", r.w, r.h));
            }
            pixels.resize(count, 0);
            let fb = boot_info::Framebuffer {
                base: pixels.as_mut_ptr() as u64,
                size: count as u64 * 4,
                width: r.w,
                height: r.h,
                stride: r.w,
                format,
            };
            let screen = Screen::new(&fb).ok_or_else(|| String::from("the session screen does not add up"))?;
            // The vector's heap block does not move when the vector does.
            memory.push(pixels);
            slots.push(OutputSlot { screen, rect: *r, backend: Backend::Remote(i), primary: i == 0 });
        }
        self.leave_flips();
        let previous = match self.remote.take() {
            // A session that changes size: the physical ones stay parked.
            Some(remote) => {
                let RemoteScreen { physical, memory: old } = remote;
                self.adopt_outputs(slots, layers, status);
                // The old virtual screens are not used any more.
                drop(old);
                physical
            }
            None => {
                if self.hw_cursor {
                    let (x, y) = self.pointer.position();
                    crate::display::cursor_visible(false, x, y);
                    self.hw_cursor = false;
                }
                for out in &self.outputs {
                    paint_notice(&out.screen, who);
                    crate::display::flush_output(out.backend, out.primary, 0, 0, out.rect.w, out.rect.h);
                }
                let physical = core::mem::take(&mut self.outputs);
                self.adopt_outputs(slots, layers, status);
                physical
            }
        };
        self.remote = Some(RemoteScreen { physical: previous, memory });
        Ok(())
    }

    /// The session ended: the physical monitors back, as they were. `false`
    /// — no session screen, or no memory for the desktop of the monitors
    /// right now (the caller asks again).
    pub fn leave_remote(&mut self, status: &Status) -> bool {
        let Some(remote) = self.remote.take() else {
            return false;
        };
        let rects: Vec<Rect> = remote.physical.iter().map(|o| o.rect).collect();
        let primary = remote.physical.iter().position(|o| o.primary).unwrap_or(0);
        let Some(layers) = self.prepare_layout(&rects, primary) else {
            self.remote = Some(remote);
            return false;
        };
        self.leave_flips();
        let RemoteScreen { physical, memory } = remote;
        self.adopt_outputs(physical, layers, status);
        drop(memory);
        self.repaint_all();
        true
    }

    /// Outputs change their order and kind: no display keeps scanning a
    /// client buffer, the per-output flip state starts over.
    fn leave_flips(&mut self) {
        for index in 0..self.outputs.len().min(MAX_OUTPUTS) {
            let backend = self.outputs[index].backend;
            if self.flipped[index].take().is_some() {
                let _ = crate::display::flip(backend, None, 0);
            }
            if self.flip_cursor[index].take().is_some() {
                crate::display::flip_cursor_off(backend);
            }
        }
        self.direct = [None; MAX_OUTPUTS];
        self.flip_note = [const { None }; MAX_OUTPUTS];
        self.flip_block = [const { None }; MAX_OUTPUTS];
        self.flip_no_cursor = [false; MAX_OUTPUTS];
        self.flip_touched = [None; MAX_OUTPUTS];
        self.flip_retry = false;
    }
}

/// The still picture of a physical monitor while the session runs.
fn paint_notice(screen: &Screen, who: &str) {
    let bounds = screen.bounds();
    let back = Color::rgb(0x0F, 0x1B, 0x2E);
    screen.fill(bounds, back);
    let big = (bounds.h / 240).clamp(2, 6);
    let small = (big * 2 / 3).max(1);
    let lines: [(&str, u32, Color); 3] = [
        ("Удалённый сеанс", big, Color::rgb(0xFF, 0xFF, 0xFF)),
        ("К компьютеру подключились по удалённому рабочему столу", small, Color::rgb(0xC8, 0xD4, 0xE6)),
        (who, small, Color::rgb(0x9F, 0xB4, 0xD0)),
    ];
    let line_h = |scale: u32| mini_ui::text::GLYPH_H * scale * 2;
    let total: u32 = lines.iter().filter(|(text, ..)| !text.is_empty()).map(|&(_, scale, _)| line_h(scale)).sum();
    let mut y = (bounds.h.saturating_sub(total) / 2) as i32;
    for &(text, scale, ink) in &lines {
        if text.is_empty() {
            continue;
        }
        let w = mini_ui::text::width_of(text, scale).min(bounds.w);
        let h = mini_ui::text::GLYPH_H * scale;
        if let Some(mut card) = Surface::new(w, h, back) {
            mini_ui::text::draw_text(&mut card, 0, 0, text, scale, ink, None);
            screen.blit(&card, ((bounds.w.saturating_sub(w) / 2) as i32, y), card.bounds());
        }
        y += line_h(scale) as i32;
    }
}
