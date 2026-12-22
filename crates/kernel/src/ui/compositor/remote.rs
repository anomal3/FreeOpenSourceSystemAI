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
//!
//! 12.12 (Roman: «как в Windows»): with `lock=1` in `/etc/rdp.cfg` (the
//! default, «Блокировать этот компьютер во время удалённого сеанса») the
//! physical monitors show the lock screen of FossAi with «Компьютер
//! используется удалённо: кто с какого компьютера» instead, and the
//! computer's own keyboard, mouse and touchpad are held for it
//! ([`crate::input::set_console_held`]): a key opens the sign-in card, the
//! session never gets them. Signing in there takes the computer back — the
//! capture ends at once, `rdpd` ends the session («другой пользователь
//! подключился к этому компьютеру», `CAP_REMOTE_TAKEN`) and the desktop
//! returns to the monitors unlocked. A session that ends on its own leaves
//! the computer locked (the usual lock screen). A session that starts
//! while the desktop is locked finds it unlocked: `rdpd` has checked the
//! password already.

use alloc::string::String;
use alloc::vec::Vec;

use mini_ui::paint::{self, Ctx};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Screen, Surface, draw};

use super::{Compositor, MAX_OUTPUTS, OutputSlot, Status};
use crate::display::outputs::Backend;
use crate::input::{Buttons, KeyCode, PointerEvent};
use crate::ui::lock::{Lock, Outcome};
use crate::ui::pointer::Pointer;

/// Largest side and area of the session desktop (two 2560x1440 or one 4K
/// screen fit; more would take the kernel heap from everything else).
const MAX_SIDE: u32 = 8192;
const MAX_POINTS: u64 = 3840 * 2160 * 2;

/// The physical monitors while a session runs, and the memory of the
/// virtual ones (the slots point into it).
pub struct RemoteScreen {
    physical: Vec<OutputSlot>,
    memory: Vec<Vec<u32>>,
    /// 12.12: the lock screen of the physical monitors (`lock=1`).
    console: Option<Console>,
}

/// The lock screen on the physical primary monitor while a locked session
/// runs, with its own pointer.
pub struct Console {
    lock: Lock,
    /// Wallpaper, lock screen and the line of who is connected — the
    /// picture without the pointer (the pointer is drawn over copies).
    picture: Surface,
    /// «Компьютер используется удалённо: …».
    caption: String,
    /// The scale of the physical monitors (the desktop's is the session's).
    scale: mini_ui::Scale,
    pointer: Pointer,
    /// Local keys and motions logged (the first few, for the harness).
    logged: u32,
}

/// Does `/etc/rdp.cfg` ask to lock the computer during a session.
fn lock_wanted() -> bool {
    crate::ui::settings::remote::config().lock
}

/// «user (client)» of `rdpd` → «user с client».
fn caption_of(who: &str) -> String {
    let text = match who.strip_suffix(')').and_then(|rest| rest.rsplit_once(" (")) {
        Some((user, client)) if !client.is_empty() => alloc::format!("{user} с {client}"),
        _ => String::from(who),
    };
    if text.is_empty() { String::from("Компьютер используется удалённо") } else { alloc::format!("Компьютер используется удалённо: {text}") }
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
        let console;
        let previous = match self.remote.take() {
            // A session that changes size: the physical ones stay parked.
            Some(remote) => {
                let RemoteScreen { physical, memory: old, console: kept } = remote;
                console = kept;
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
                // 12.12: the computer locked for the session (`lock=1`).
                console = lock_wanted().then(|| self.new_console(who)).flatten();
                for out in &self.outputs {
                    if console.is_some() {
                        out.screen.fill(out.screen.bounds(), Color::rgb(0, 0, 0));
                    } else {
                        paint_notice(&out.screen, who);
                    }
                    crate::display::flush_output(out.backend, out.primary, 0, 0, out.rect.w, out.rect.h);
                }
                // `rdpd` checked the password: a desktop locked before (or
                // after the last session) opens for the session.
                // 23.12: only the person whose session it is: somebody else (or
                // nobody signed in yet) meets the sign-in screen.
                let owner = crate::ui::logon::session_open();
                let theirs = match &owner {
                    Some(name) => who.split(" (").next().is_some_and(|user| user.eq_ignore_ascii_case(name)),
                    None => crate::user::accounts::list().is_empty() || crate::user::session::credentials().uid == 0,
                };
                if !theirs {
                    if !self.in_setup() {
                        self.lock_screen();
                    }
                    crate::kprintln!("  desktop     : the remote session is not of the signed-in user: it gets the sign-in screen");
                } else if console.is_some() && self.lock.is_some() && !self.in_setup() {
                    self.lock = None;
                    super::super::wallpaper::lock_done();
                    crate::kprintln!("  desktop     : unlocked for the remote session (rdpd checked the password)");
                }
                let physical = core::mem::take(&mut self.outputs);
                self.adopt_outputs(slots, layers, status);
                physical
            }
        };
        let console_on = console.is_some();
        self.remote = Some(RemoteScreen { physical: previous, memory, console });
        if console_on {
            crate::input::set_console_held(true);
            crate::kprintln!("  desktop     : the computer is locked during the remote session (lock=1): its monitors show the lock screen, its keyboard and mouse go there");
            self.paint_console(true);
        }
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
        let RemoteScreen { physical, memory, console } = remote;
        self.adopt_outputs(physical, layers, status);
        drop(memory);
        // 12.12: the session ended without the person at the computer — the
        // computer stays locked, as Windows leaves it.
        if console.is_some() {
            crate::input::set_console_held(false);
            self.lock_screen();
            crate::kprintln!("  desktop     : locked after the remote session (lock=1)");
        }
        self.repaint_all();
        true
    }

    /// The person at the computer signed in: the console is theirs, the
    /// monitors come back without the lock (the caller ends the session).
    pub fn drop_console(&mut self) {
        if let Some(remote) = self.remote.as_mut() {
            remote.console = None;
        }
        crate::input::set_console_held(false);
    }

    /// A key of the computer's own keyboard during a locked session.
    pub fn console_key(&mut self, code: KeyCode, ch: Option<char>) -> Outcome {
        let Some(console) = self.remote.as_mut().and_then(|remote| remote.console.as_mut()) else {
            return Outcome::Nothing;
        };
        if console.logged < 3 {
            console.logged += 1;
            crate::kprintln!("  console     : local key {} goes to the lock screen, not to the remote session", code.name());
        }
        let outcome = console.lock.key(code, ch);
        if outcome == Outcome::Redraw {
            self.paint_console(true);
        }
        outcome
    }

    /// The computer's own pointer during a locked session: it moves over the
    /// physical primary monitor, a left press is a click of the lock screen.
    pub fn console_pointer(&mut self, event: PointerEvent) -> Outcome {
        let Some(console) = self.remote.as_mut().and_then(|remote| remote.console.as_mut()) else {
            return Outcome::Nothing;
        };
        let bounds = console.picture.bounds();
        let before = console.pointer.rect();
        let shown = console.pointer.show();
        let moved = match event.absolute {
            Some((x, y)) => {
                let px = (i64::from(x) * i64::from(bounds.w.saturating_sub(1)) / 65535) as i32;
                let py = (i64::from(y) * i64::from(bounds.h.saturating_sub(1)) / 65535) as i32;
                console.pointer.move_to(px, py, &[bounds])
            }
            None => console.pointer.move_by(event.dx, event.dy, &[bounds]),
        };
        if console.logged < 6 && (moved || event.changed.bits() != 0) {
            console.logged += 1;
            crate::kprintln!("  console     : local pointer goes to the lock screen, not to the remote session");
        }
        let mut outcome = Outcome::Nothing;
        if event.pressed(Buttons::LEFT) {
            let (x, y) = console.pointer.position();
            outcome = console.lock.click(x, y);
        }
        if outcome == Outcome::Redraw {
            self.paint_console(true);
        } else if moved || shown {
            self.paint_pointer(before);
        }
        outcome
    }

    /// The clock of the console's lock screen (and the countdown of a
    /// delayed sign-in): repaint when it is stale. From the desktop tick.
    pub fn console_tick(&mut self) {
        let stale = self.remote.as_ref().and_then(|remote| remote.console.as_ref()).is_some_and(|console| {
            console.lock.shown_clock != crate::time::clock_text().unwrap_or_default() || console.lock.ticking()
        });
        if stale {
            self.paint_console(true);
        }
    }

    /// A console for the physical monitors now on the screen (before they
    /// are parked): the lock screen at their primary's size and scale.
    fn new_console(&mut self, who: &str) -> Option<Console> {
        let primary = self.outputs.iter().find(|out| out.primary).or_else(|| self.outputs.first())?;
        let (w, h) = (primary.rect.w, primary.rect.h);
        let picture = Surface::new(w, h, mini_ui::theme::palette().wall_top)?;
        Some(Console {
            lock: Lock::new(),
            picture,
            caption: caption_of(who),
            scale: self.scale,
            pointer: Pointer::new(Rect::new(0, 0, w, h)),
            logged: 0,
        })
    }

    /// Draw the console's lock screen anew (`whole`) and put it with the
    /// pointer onto the physical primary monitor.
    fn paint_console(&mut self, whole: bool) {
        let Some(mut console) = self.remote.as_mut().and_then(|remote| remote.console.take()) else {
            return;
        };
        if whole {
            let full = console.picture.bounds();
            if !super::super::wallpaper::paint_lock(&mut console.picture) {
                self.draw_wall_on(&mut console.picture, full, full, 0);
            }
            console.lock.draw(&mut console.picture, console.scale);
            paint_caption(&mut console.picture, &console.caption, console.scale);
        }
        if let Some(remote) = self.remote.as_mut() {
            if let Some(out) = remote.physical.iter().find(|out| out.primary).or_else(|| remote.physical.first()) {
                let full = console.picture.bounds();
                out.screen.blit(&console.picture, (0, 0), full);
                put_pointer(out, &console, console.pointer.rect());
                crate::display::flush_output(out.backend, out.primary, 0, 0, out.rect.w, out.rect.h);
            }
            remote.console = Some(console);
        }
    }

    /// The pointer moved: the patch it left and the one it is on now.
    fn paint_pointer(&mut self, before: Rect) {
        let Some(remote) = self.remote.as_mut() else { return };
        let Some(console) = remote.console.as_ref() else { return };
        let Some(out) = remote.physical.iter().find(|out| out.primary).or_else(|| remote.physical.first()) else { return };
        for part in [before, console.pointer.rect()] {
            if let Some(part) = put_pointer(out, console, part) {
                crate::display::flush_output(out.backend, out.primary, part.x, part.y, part.w, part.h);
            }
        }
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

/// The console's picture under `part` with the pointer over it, onto the
/// monitor (not flushed); the part that was put.
fn put_pointer(out: &OutputSlot, console: &Console, part: Rect) -> Option<Rect> {
    let bounds = console.picture.bounds();
    let part = part.intersect(&bounds);
    if part.w == 0 || part.h == 0 {
        return None;
    }
    let mut patch = Surface::new(part.w, part.h, Color::rgb(0, 0, 0))?;
    patch.blit_from(&console.picture, (0, 0), part);
    console.pointer.draw_at(&mut patch, -part.x, -part.y);
    out.screen.blit(&patch, (part.x, part.y), patch.bounds());
    Some(part)
}

/// «Компьютер используется удалённо: …» on a band above the bottom of the
/// console's lock screen.
fn paint_caption(s: &mut Surface, caption: &str, scale: mini_ui::Scale) {
    let ctx = Ctx::scaled(scale);
    let screen = s.bounds();
    let band = Rect::new(0, screen.bottom() - ctx.px(132) as i32, screen.w, ctx.px(40));
    draw::blend_rect(s, band, Color::rgb(0x04, 0x08, 0x14), 140);
    paint::text_centered(ctx, s, Role::Body, band, caption, Color::rgb(0xFF, 0xFF, 0xFF));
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
