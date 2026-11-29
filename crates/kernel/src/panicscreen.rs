//! The panic screen (29.11): black, a sad face, what happened in plain words,
//! how much of the dump is on the disk, the stop code, a QR code of the bug
//! tracker and the countdown to the restart.
//!
//! Drawn straight into the console's framebuffer (`console::canvas`) with the
//! interface faces, which are static tables: no heap, no locks, no
//! compositor - any of them may be what panicked. The text is ours; the
//! layout is the one everybody knows from a blue screen, on black.

use mini_ui::typeface::Face;
use mini_ui::typeface::data as faces;

use crate::console::Canvas;

const BG: (u8, u8, u8) = (0x00, 0x00, 0x00);
const INK: (u8, u8, u8) = (0xF2, 0xF2, 0xF2);
const DIM: (u8, u8, u8) = (0x9C, 0x9C, 0x9C);
const ACCENT: (u8, u8, u8) = (0x4C, 0xA3, 0xFF);
const TRACK: (u8, u8, u8) = (0x2A, 0x2A, 0x2A);

/// The screen once drawn: where the changing lines are.
pub struct Screen {
    canvas: Canvas,
    zoom: u32,
    left: u32,
    width: u32,
    /// The "saved N %" line and its bar.
    progress_y: u32,
    /// The countdown line.
    countdown_y: u32,
    bg: u32,
    ink: u32,
    dim: u32,
}

fn line_h(face: &Face, zoom: u32) -> u32 {
    u32::from(face.line) * zoom / 256
}

impl Screen {
    /// Draw the screen. `None` - there is no screen to draw on.
    #[must_use]
    pub fn show(code: &str, id: u32, reason: &str) -> Option<Self> {
        let canvas = crate::console::canvas()?;
        let (w, h) = canvas.size();
        if w < 320 || h < 240 {
            return None;
        }
        // 720 lines - the faces at their own size; 1440 - twice that.
        let zoom = (h * 256 / 720).clamp(192, 768);
        let bg = canvas.color(BG);
        let ink = canvas.color(INK);
        let dim = canvas.color(DIM);
        canvas.fill(0, 0, w, h, bg);

        let left = w * 11 / 100;
        let width = w - left * 2;
        let mut y = h * 12 / 100;

        // The face: a colon and a frown, drawn, not typed (the display face
        // has no parenthesis, and a drawn one is ours anyway).
        let face_h = 120 * zoom / 256;
        sad_face(&canvas, left, y, face_h, ink, bg);
        y += face_h + 40 * zoom / 256;

        let title = &faces::TITLELARGE;
        let body = &faces::BODYLARGE;
        let small = &faces::BODYNORMAL;
        y = wrapped(&canvas, left, y, width, title, zoom, "Система столкнулась с ошибкой, которую не смогла обойти, и будет перезапущена.", ink, bg);
        y += 14 * zoom / 256;
        y = wrapped(
            &canvas,
            left,
            y,
            width,
            body,
            zoom,
            "Мы сохраняем сведения о сбое на диск. После перезапуска система спросит, отправить ли отчёт разработчикам: в нём нет ваших файлов и имён.",
            dim,
            bg,
        );
        y += 22 * zoom / 256;
        let progress_y = y;
        y += line_h(title, zoom) + 18 * zoom / 256;
        let countdown_y = y;
        y += line_h(body, zoom) + 36 * zoom / 256;

        // The QR code and what it leads to.
        let module = (4 * zoom / 256).max(2);
        let mut text_x = left;
        if let Ok(qr) = qrcode::encode(crate::panicdump::BUGS_URL.as_bytes(), qrcode::Ecc::Medium) {
            let size = qr.size() as u32;
            let quiet = 2 * module;
            let side = size * module + quiet * 2;
            if y + side < h {
                let white = canvas.color((0xFF, 0xFF, 0xFF));
                let black = canvas.color((0, 0, 0));
                canvas.fill(left, y, side, side, white);
                for my in 0..size {
                    for mx in 0..size {
                        if qr.dark(mx as usize, my as usize) {
                            canvas.fill(left + quiet + mx * module, y + quiet + my * module, module, module, black);
                        }
                    }
                }
                text_x = left + side + 24 * zoom / 256;
            }
        }
        let room = (left + width).saturating_sub(text_x);
        let mut ty = y;
        ty = wrapped(&canvas, text_x, ty, room, small, zoom, "Известные ошибки и что с ними делать:", dim, bg);
        canvas.text(text_x, ty, small, zoom, "game.blueboxproduction.ru/bugs/", ink, bg);
        ty += line_h(small, zoom) + 12 * zoom / 256;
        let mut code_line = [0u8; 96];
        let code_text = join(&mut code_line, &["Код остановки: ", code]);
        canvas.text(text_x, ty, small, zoom, code_text, ink, bg);
        ty += line_h(small, zoom);
        let mut id_line = [0u8; 64];
        let mut hex = [0u8; 8];
        let id_text = join(&mut id_line, &["Отпечаток: ", hex8(id, &mut hex)]);
        canvas.text(text_x, ty, small, zoom, id_text, dim, bg);
        ty += line_h(small, zoom);
        // What the kernel said, cut to one line: details are in the dump.
        let mut said = [0u8; 160];
        let said_text = join(&mut said, &["Что произошло: ", reason]);
        let fit = fits(small, zoom, said_text, room);
        canvas.text(text_x, ty, small, zoom, fit, dim, bg);

        let screen = Self { canvas, zoom, left, width, progress_y, countdown_y, bg, ink, dim };
        screen.progress(None);
        crate::kprintln!("panic screen: shown ({code})");
        Some(screen)
    }

    /// The "saved" line: `Some(percent)` while writing, `None` before.
    pub fn progress(&self, percent: Option<u32>) {
        let face = &faces::TITLELARGE;
        let lh = line_h(face, self.zoom);
        let bar_h = (4 * self.zoom / 256).max(2);
        self.canvas.fill(self.left, self.progress_y, self.width, lh + bar_h * 3, self.bg);
        let mut buf = [0u8; 64];
        let mut digits = [0u8; 3];
        let text = match percent {
            Some(p) => join(&mut buf, &["Сохранено: ", number(p.min(100), &mut digits), " %"]),
            None => join(&mut buf, &["Сохранено: 0 %"]),
        };
        self.canvas.text(self.left, self.progress_y, face, self.zoom, text, self.ink, self.bg);
        let bar_w = (self.width / 3).max(120);
        let bar_y = self.progress_y + lh + bar_h;
        self.canvas.fill(self.left, bar_y, bar_w, bar_h, self.canvas.color(TRACK));
        let done = bar_w * percent.unwrap_or(0).min(100) / 100;
        self.canvas.fill(self.left, bar_y, done, bar_h, self.canvas.color(ACCENT));
    }

    /// The dump is (or is not) on the disk.
    pub fn saved(&self, ok: bool) {
        let face = &faces::TITLELARGE;
        let lh = line_h(face, self.zoom);
        let bar_h = (4 * self.zoom / 256).max(2);
        self.canvas.fill(self.left, self.progress_y, self.width, lh + bar_h * 3, self.bg);
        let text = if ok {
            "Сведения о сбое сохранены: 100 %"
        } else {
            "Сохранить сведения на диск не удалось - они остались в памяти"
        };
        self.canvas.text(self.left, self.progress_y, face, self.zoom, text, self.ink, self.bg);
        if ok {
            let bar_w = (self.width / 3).max(120);
            self.canvas.fill(self.left, self.progress_y + lh + bar_h, bar_w, bar_h, self.canvas.color(ACCENT));
        }
    }

    /// "Restart in N s".
    pub fn countdown(&self, seconds: u64) {
        let face = &faces::BODYLARGE;
        let lh = line_h(face, self.zoom);
        self.canvas.fill(self.left, self.countdown_y, self.width, lh, self.bg);
        let mut buf = [0u8; 160];
        let mut digits = [0u8; 3];
        let text = if seconds == 0 {
            join(&mut buf, &["Перезапуск..."])
        } else {
            join(&mut buf, &["Перезапуск через ", number(seconds.min(999) as u32, &mut digits), " с. Нажмите любую клавишу, чтобы перезапустить сейчас."])
        };
        let fit = fits(face, self.zoom, text, self.width);
        self.canvas.text(self.left, self.countdown_y, face, self.zoom, fit, self.dim, self.bg);
    }
}

/// `:(` - two dots and an arc, antialiased; `h` is the height.
fn sad_face(canvas: &Canvas, x: u32, y: u32, h: u32, ink: u32, bg: u32) {
    let dot = (h * 16 / 100).max(4);
    let gap = h * 22 / 100;
    // The colon: two rounded squares, a third of the height apart.
    for top in [y + h * 22 / 100, y + h * 62 / 100] {
        rounded(canvas, x, top, dot, ink, bg);
    }
    // The frown: an arc of a circle whose centre is to the right, so the
    // stroke bulges to the left like "(".
    let stroke = i64::from((h * 11 / 100).max(3));
    let radius = i64::from(h) * 62 / 100;
    let cx = i64::from(x + dot + gap) + radius;
    let cy = i64::from(y) + i64::from(h) / 2;
    let half = i64::from(h) * 46 / 100;
    let mut line = [0u32; 512];
    let left = cx - radius - stroke;
    let end_dx = isqrt((radius * radius - half * half).max(0) as u64) as i64;
    let span = (radius - end_dx + stroke * 3).min(line.len() as i64) as usize;
    for py in (cy - half - stroke)..=(cy + half + stroke) {
        if py < 0 {
            continue;
        }
        for (index, slot) in line[..span].iter_mut().enumerate() {
            let px = left + index as i64;
            // Distance to the ring in 1/16 px.
            let dx = (px - cx) * 16 + 8;
            let dy = (py - cy) * 16 + 8;
            let d = isqrt((dx * dx + dy * dy) as u64) as i64;
            let mut off = (d - radius * 16).abs() - stroke * 8;
            // Beyond the ends of the arc (by angle, not by row: a row cut
            // leaves the tips sliced flat): distance to the round end caps.
            if (py - cy).abs() * 16 * radius > half * d.max(1) {
                let ey = if py > cy { cy + half } else { cy - half };
                let ex = cx - end_dx;
                let (ddx, ddy) = ((px - ex) * 16 + 8, (py - ey) * 16 + 8);
                off = isqrt((ddx * ddx + ddy * ddy) as u64) as i64 - stroke * 8;
            }
            let level = (8 - off).clamp(0, 16) as u32 * 255 / 16;
            *slot = if level == 0 { bg } else { Canvas::mix(bg, ink, level) };
        }
        canvas.row(left.max(0) as u32, py as u32, &line[..span]);
    }
}

/// A filled square with rounded corners (radius a quarter of the side).
fn rounded(canvas: &Canvas, x: u32, y: u32, side: u32, ink: u32, bg: u32) {
    let r = i64::from(side / 4);
    let s = i64::from(side);
    let mut line = [0u32; 256];
    let span = (side as usize).min(line.len());
    for row in 0..s {
        for (index, slot) in line[..span].iter_mut().enumerate() {
            let col = index as i64;
            let cx = if col < r { r } else if col >= s - r { s - r - 1 } else { col };
            let cy = if row < r { r } else if row >= s - r { s - r - 1 } else { row };
            let (dx, dy) = ((col - cx) * 16, (row - cy) * 16);
            let d = isqrt((dx * dx + dy * dy) as u64) as i64;
            let level = (r * 16 + 8 - d).clamp(0, 16) as u32 * 255 / 16;
            *slot = if level == 0 { bg } else { Canvas::mix(bg, ink, level) };
        }
        canvas.row(x, y + row as u32, &line[..span]);
    }
}

fn isqrt(n: u64) -> u64 {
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

/// Draw `text` wrapped at spaces to `room` px; returns the y under it.
#[allow(clippy::too_many_arguments)]
fn wrapped(canvas: &Canvas, x: u32, mut y: u32, room: u32, face: &Face, zoom: u32, text: &str, ink: u32, bg: u32) -> u32 {
    let mut rest = text.trim();
    while !rest.is_empty() {
        let mut cut = rest.len();
        if Canvas::text_width(face, zoom, rest) > room {
            // The longest prefix ending at a space that fits.
            cut = 0;
            for (at, ch) in rest.char_indices() {
                if ch == ' ' {
                    if Canvas::text_width(face, zoom, &rest[..at]) > room {
                        break;
                    }
                    cut = at;
                }
            }
            if cut == 0 {
                cut = fits(face, zoom, rest, room).len().max(1);
                while !rest.is_char_boundary(cut) {
                    cut += 1;
                }
            }
        }
        canvas.text(x, y, face, zoom, &rest[..cut], ink, bg);
        y += line_h(face, zoom);
        rest = rest[cut..].trim_start();
    }
    y
}

/// The longest prefix of `text` that fits `room` px.
fn fits<'a>(face: &Face, zoom: u32, text: &'a str, room: u32) -> &'a str {
    if Canvas::text_width(face, zoom, text) <= room {
        return text;
    }
    let mut end = 0;
    for (at, _) in text.char_indices() {
        if Canvas::text_width(face, zoom, &text[..at]) > room {
            break;
        }
        end = at;
    }
    &text[..end]
}

/// Concatenate into a stack buffer, cutting at a character boundary.
fn join<'a>(buf: &'a mut [u8], parts: &[&str]) -> &'a str {
    let mut used = 0;
    for part in parts {
        let mut take = part.len().min(buf.len() - used);
        while !part.is_char_boundary(take) {
            take -= 1;
        }
        buf[used..used + take].copy_from_slice(&part.as_bytes()[..take]);
        used += take;
    }
    core::str::from_utf8(&buf[..used]).unwrap_or("")
}

fn number(value: u32, out: &mut [u8; 3]) -> &str {
    let value = value.min(999);
    let mut at = out.len();
    let mut v = value;
    loop {
        at -= 1;
        out[at] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    core::str::from_utf8(&out[at..]).unwrap_or("?")
}

fn hex8(value: u32, out: &mut [u8; 8]) -> &str {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = DIGITS[((value >> (28 - index * 4)) & 0xF) as usize];
    }
    core::str::from_utf8(out).unwrap_or("?")
}
