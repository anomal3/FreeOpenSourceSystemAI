//! The installer's screen: a GOP output plus the surface it is composed in.
//!
//! # How pixels reach the panel (7.12, laptop report)
//!
//! The first installer ISO drew straight into the GOP linear framebuffer
//! (stride from `mode.stride()`). On a ThinkPad P52 (Intel UHD 630 + NVIDIA
//! Quadro P2000, hybrid) that showed two half-size copies of the window side
//! by side in the upper half, the lower half black: exactly what a scan-out
//! pitch of twice the pitch the program assumes looks like, or a GOP handle
//! that is not the one driving the panel. QEMU/OVMF never shows it.
//!
//! The firmware's own `Blt` does not depend on any of this: it knows the real
//! geometry of the device it belongs to, handles Bitmask and Blt-only modes
//! too, and on the ConsoleOut (ConSplitter) handle it reaches every display.
//! So the installer now
//!
//! * lists **all** GOP handles and logs them (serial and `\FREEOS\GOP.TXT` on
//!   the stick's ESP, for a photo-free report from the machine);
//! * prefers the GOP installed on the ConsoleOut handle, then the largest
//!   linear one, then the largest of any kind;
//! * presents through `Blt(BufferToVideo)` from its off-screen surface. The
//!   linear framebuffer stays only as a fallback if `Blt` fails (BGR only),
//!   and as a test path (`\FREEOS\GOPTEST.TXT`, see [`Hook`]);
//! * on 4K-class panels (>= 3000 x 1700) composes at half size and doubles
//!   every pixel when presenting, so the window is not tiny.
//!
//! # Mode larger than the panel (8.12, the same P52)
//!
//! With `Blt` the P52 showed the window twice too large, cropped to its upper
//! left quarter: the chosen GOP was in a 4K-class mode while the panel shows
//! a Full HD part of it (hybrid graphics: the ConsoleOut splitter or the
//! NVIDIA GOP reports a mode the internal panel does not scan out 1:1). So the
//! installer now reads the panel's own resolution from EDID (`EDID Active`,
//! then `EDID Discovered`, on every GOP handle) - see [`fit`]:
//!
//! * when the current mode is larger than the panel, it switches the GOP to
//!   the panel's mode (or the largest mode that fits);
//! * if no such mode can be set, it composes only in the part the panel
//!   shows (the upper left `panel` rectangle);
//! * without any EDID, a ConsoleOut mode larger than every physical GOP's
//!   current mode is treated the same way (a physical GOP's boot mode is the
//!   panel's native one on every laptop seen so far).
//!
//! # Firmware that keeps the console in text mode (23.12, a 1366x768 laptop)
//!
//! `Blt` answered `ok`, the panel stayed black with a small text cursor, while
//! Live (linear framebuffer) worked. Older firmware (the EDK console splitter
//! with `EFI_CONSOLE_CONTROL_PROTOCOL`) accepts `Blt` on the ConsoleOut handle
//! in text mode, keeps the pixels in its own buffer and shows none of them.
//! So the installer asks for the graphics mode first ([`console_mode`]), goes
//! back to text for the report and the live loader's log, and after the first
//! frame looks whether the framebuffer changed at all ([`Display::blt_shown`]):
//! if not, it draws into the framebuffer itself. F11 offers that way too.
//!
//! Every step goes to `\FREEOS\GOP.TXT`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::fmt::Write as _;
use core::time::Duration;

use boot_info::{Framebuffer, PixelFormat};
use mini_ui::widget::Metrics;
use mini_ui::{Color, Rect, Screen, Surface};
use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol, SearchType};
use uefi::proto::console::gop::{BltOp, BltPixel, BltRegion, GraphicsOutput, PixelFormat as GopPixelFormat};
use uefi::proto::media::file::{File, FileAttribute, FileMode};
use uefi::proto::unsafe_protocol;
use uefi::{Handle, Identify, cstr16};

use crate::logln;

/// Size of `\FREEOS\GOP.TXT`: the file is preallocated on the ESP of the ISO
/// and rewritten in place, so no cluster has to be allocated on the stick.
const DIAG_SIZE: usize = 4096;

/// Logical rows converted per `Blt` call when pixels are doubled.
const STRIP: usize = 32;

/// Points per side of the grid the panel is looked at with.
const GRID: usize = 24;

fn grid(w: usize, h: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..GRID * GRID).map(move |i| (w * (2 * (i % GRID) + 1) / (2 * GRID), h * (2 * (i / GRID) + 1) / (2 * GRID)))
}

/// How many `Blt` calls get a timing line in the log.
const TIMED_CALLS: u32 = 40;

/// Test switches from `\FREEOS\GOPTEST.TXT` on the ESP (absent on a release
/// stick, and harmless if present). Words in the file:
/// `linear` - draw into the linear framebuffer instead of `Blt`;
/// `stride2` - with `linear`, assume twice the reported stride (reproduces the
/// laptop's picture in QEMU); `half` - with `linear`, pretend the GOP reports
/// half the width and pitch (the laptop's case exactly: the real pitch is twice
/// the assumed one); `factor2` - compose at half size and double.
#[derive(Default, Clone, Copy)]
struct Hook {
    linear: bool,
    stride2: bool,
    factor2: bool,
    half: bool,
    /// `silent` - `Blt` says `ok` and draws nothing (the firmware that keeps
    /// the console in text mode, 23.12).
    silent: bool,
    /// `panel=WxH` - pretend the EDID says this (tests the mode switch in
    /// QEMU, whose GOP has no EDID).
    panel: Option<(usize, usize)>,
}

/// One GraphicsOutput handle as the firmware describes it.
struct Cand {
    index: usize,
    handle: Handle,
    width: usize,
    height: usize,
    stride: usize,
    format: GopPixelFormat,
    base: u64,
    size: u64,
    modes: u32,
    /// The GOP installed on the ConsoleOut handle (ConSplitter).
    console: bool,
    /// The panel's native resolution from EDID on this handle.
    panel: Option<(usize, usize)>,
}

impl Cand {
    fn linear(&self) -> bool {
        matches!(self.format, GopPixelFormat::Rgb | GopPixelFormat::Bgr) && self.base != 0
    }

    fn describe(&self) -> String {
        format!(
            "#{} {}x{} stride {} {:?} fb {:#x} size {} modes {}{}{}{}",
            self.index,
            self.width,
            self.height,
            self.stride,
            self.format,
            self.base,
            self.size,
            self.modes,
            if self.console { " ConsoleOut" } else { "" },
            match self.panel {
                Some((w, h)) => format!(" EDID {w}x{h}"),
                None => String::new(),
            },
            if self.linear() && (self.stride < self.width || (self.stride * self.height * 4) as u64 > self.size) {
                " SUSPICIOUS-GEOMETRY"
            } else {
                ""
            }
        )
    }
}

/// Screen plus the surface it is composed in.
pub struct Display {
    /// The linear framebuffer, when it exists and looks sane.
    linear: Option<Screen>,
    /// The firmware's `Blt` path.
    gop: RefCell<ScopedProtocol<GraphicsOutput>>,
    use_blt: Cell<bool>,
    /// Address, size and pitch (pixels) of the linear framebuffer, to look
    /// whether `Blt` reached the panel.
    window: Option<(u64, u64, usize)>,
    /// The first whole frame was looked for on the panel.
    checked: Cell<bool>,
    /// `Blt` answers `ok` but nothing reaches the panel.
    blt_dead: Cell<bool>,
    /// Test switch: see [`Hook::silent`].
    silent: bool,
    /// 1, or 2 on a 4K-class panel (surface is half the panel, doubled).
    factor: usize,
    scratch: RefCell<Vec<u32>>,
    surface: Surface,
    metrics: Metrics,
    /// Surface size (logical points).
    width: u32,
    height: u32,
    /// Where the mouse arrow is drawn, if it is shown (29.11): drawn over the
    /// composed surface, so moving it costs two small blits, not a frame.
    cursor: Option<(i32, i32)>,
    diag: RefCell<String>,
    reported: Cell<bool>,
    calls: Cell<u32>,
    tsc_per_us: u64,
    /// The visible part of the mode (panel pixels) and the automatic factor,
    /// for [`Display::cycle_variant`].
    vis: (usize, usize),
    auto_factor: usize,
    variant: u8,
    /// The mode this window was laid out for (14.12): the live loader may
    /// switch modes and come back - see [`Display::restore_mode`].
    mode: (usize, usize),
}

impl Display {
    /// Find the screen and prepare the surface.
    ///
    /// `None` means there is nowhere to draw: no GOP at all, or no memory for
    /// a surface the size of the screen. The installer must then say so in
    /// words, not show a black screen.
    #[must_use]
    pub fn open() -> Option<Self> {
        let hook = read_hook();
        let mut diag = String::new();
        let _ = write!(diag, "FossAi installer GOP report\r\n");
        let _ = write!(diag, "test hook: linear={} stride2={} factor2={}\r\n", hook.linear, hook.stride2, hook.factor2);

        let _ = write!(diag, "console control: {}\r\n", console_mode(CONSOLE_GRAPHICS));
        let cands = enumerate(&mut diag);
        if cands.is_empty() {
            let _ = write!(diag, "no GraphicsOutput handles\r\n");
            write_diag(&diag);
            return None;
        }

        // Preference: ConsoleOut handle, then linear, then the largest.
        let mut order: Vec<&Cand> = cands.iter().filter(|c| c.width >= 320 && c.height >= 200).collect();
        order.sort_by_key(|c| core::cmp::Reverse((c.console, c.linear(), c.width * c.height)));

        let mut opened = None;
        for cand in order {
            match open_gop(cand) {
                Some(gop) => {
                    opened = Some((cand, gop));
                    break;
                }
                None => {
                    logln!("[gop] cannot open handle #{}", cand.index);
                    let _ = write!(diag, "cannot open handle #{}\r\n", cand.index);
                }
            }
        }
        let Some((mut cand, mut gop)) = opened else {
            write_diag(&diag);
            return None;
        };

        // 10.12, the P52 report: the ConsoleOut splitter said 1920x1080 stride
        // 2048 while the real device (#0, the one with EDID, same framebuffer)
        // was in 640x480 stride 1024 - the panel scaled 640x480 up, so the
        // window looked three times too large and striped, and Blt failed.
        // The splitter's mode record is stale: set its mode again (the
        // splitter passes SetMode on to every device); if the device still
        // disagrees, take the device itself and put it into the panel's mode.
        let device_cand;
        if cand.console {
            if let Some(real) = stale_device(&cands, cand) {
                let _ = write!(
                    diag,
                    "console #{} says {}x{} stride {}, device #{} on the same framebuffer is in {}x{} stride {}: stale console mode\r\n",
                    cand.index, cand.width, cand.height, cand.stride, real.index, real.width, real.height, real.stride
                );
                logln!("[gop] stale console mode: device #{} is in {}x{} stride {}", real.index, real.width, real.height, real.stride);
                let want = (cand.width, cand.height);
                if let Some(mode) = gop.modes().find(|m| m.info().resolution() == want) {
                    let result = gop.set_mode(&mode);
                    let _ = write!(diag, "re-set console mode {}x{}: {:?}\r\n", want.0, want.1, result.as_ref().map_err(|e| e.status()));
                }
                let fresh = enumerate(&mut String::new());
                let console_stride = gop.current_mode_info().stride();
                let still = fresh
                    .iter()
                    .find(|c| c.index == real.index)
                    .is_none_or(|c| (c.width, c.height, c.stride) != (want.0, want.1, console_stride));
                if still {
                    match open_gop(&Cand { console: false, ..*real }) {
                        Some(mut device) => {
                            let target = real.panel.unwrap_or(want);
                            if let Some(mode) = device.modes().find(|m| m.info().resolution() == target) {
                                let result = device.set_mode(&mode);
                                let _ = write!(diag, "device #{} set to {}x{}: {:?}\r\n", real.index, target.0, target.1, result.as_ref().map_err(|e| e.status()));
                            }
                            let g = geo_of(&mut device);
                            let _ = write!(diag, "using device #{} directly: {}x{} stride {}\r\n", real.index, g.width, g.height, g.stride);
                            logln!("[gop] using device #{} directly: {}x{} stride {}", real.index, g.width, g.height, g.stride);
                            device_cand = Cand {
                                width: g.width,
                                height: g.height,
                                stride: g.stride,
                                format: g.format,
                                base: g.base,
                                size: g.size,
                                console: false,
                                ..*real
                            };
                            cand = &device_cand;
                            gop = device;
                        }
                        None => {
                            let _ = write!(diag, "device #{} cannot be opened: staying on the console\r\n", real.index);
                        }
                    }
                } else {
                    let _ = write!(diag, "device #{} now agrees with the console\r\n", real.index);
                }
            }
        }

        // The panel: the smallest EDID resolution of any output (the
        // splitter's Blt reaches all of them, the window must fit the
        // smallest), else the hybrid-graphics guess (see the module notes).
        let _ = write!(diag, "modes of #{}:", cand.index);
        for (i, mode) in gop.modes().enumerate() {
            let (w, h) = mode.info().resolution();
            let _ = write!(diag, "{}{i}:{w}x{h}", if i % 8 == 0 { "\r\n  " } else { " " });
        }
        let _ = write!(diag, "\r\n");
        let panel = hook.panel.or_else(|| panel_target(&cands, cand));
        let geo = fit(&mut gop, cand, panel, &mut diag);
        // The part of the mode the panel shows.
        let (vis_w, vis_h) = match panel {
            Some((pw, ph)) => (geo.width.min(pw), geo.height.min(ph)),
            None => (geo.width, geo.height),
        };

        let (report_w, report_stride) = if hook.half { (vis_w / 2, geo.stride / 2) } else { (vis_w, geo.stride) };
        let factor = if hook.half { 1 } else if hook.factor2 || (vis_w >= 3000 && vis_h >= 1700) { 2 } else { 1 };
        let width = (report_w / factor) as u32;
        let height = (vis_h / factor) as u32;
        let cand = &Cand {
            width: geo.width,
            height: geo.height,
            stride: geo.stride,
            format: geo.format,
            base: geo.base,
            size: geo.size,
            ..*cand
        };

        // Linear framebuffer: only when it is sane, and (unless a test asks)
        // only as a fallback, and only for BGR, whose pixels are what Blt takes.
        let mut linear = None;
        if cand.linear() && factor == 1 && (hook.linear || cand.format == GopPixelFormat::Bgr) {
            let stride = if hook.stride2 { report_stride * 2 } else { report_stride };
            let framebuffer = Framebuffer {
                base: cand.base,
                // The test hook lies about the size too (QEMU's VGA memory is
                // 16 MiB, enough for a doubled pitch), or the geometry check
                // below would - rightly - refuse it.
                size: if hook.stride2 { cand.size * 2 } else { cand.size },
                width: report_w as u32,
                height: vis_h as u32,
                stride: stride as u32,
                format: if cand.format == GopPixelFormat::Rgb { PixelFormat::Rgb } else { PixelFormat::Bgr },
            };
            linear = Screen::new(&framebuffer);
            if linear.is_none() {
                logln!("[gop] linear framebuffer rejected (geometry does not add up)");
                let _ = write!(diag, "linear framebuffer rejected: geometry does not add up\r\n");
            }
        }
        let use_blt = !(hook.linear && linear.is_some());
        if use_blt {
            // Blt takes B,G,R,reserved bytes: the surface must hold BGR.
            mini_ui::use_raw_format(mini_ui::PIXEL_BGR);
        }

        let metrics = Metrics::for_screen(width, height);
        let surface = Surface::new(width, height, mini_ui::widget::DARK.background)?;

        let tsc_per_us = calibrate_tsc();
        let _ = write!(
            diag,
            "chosen: #{} {}x{} stride {} {:?}\r\npath: {}{}\r\nsurface: {}x{} (pixel factor {}), glyph scale {}\r\n",
            cand.index,
            cand.width,
            cand.height,
            cand.stride,
            cand.format,
            if use_blt { "Blt(BufferToVideo)" } else { "linear framebuffer" },
            if linear.is_some() && use_blt { " (linear kept as fallback)" } else { "" },
            width,
            height,
            factor,
            metrics.scale
        );
        logln!(
            "[gop] using #{} {}x{} via {}; surface {width}x{height} (x{factor}), glyph scale {}",
            cand.index,
            cand.width,
            cand.height,
            if use_blt { "Blt" } else { "linear" },
            metrics.scale
        );
        write_diag(&diag);

        let window = linear.is_some().then_some((cand.base, cand.size, cand.stride));
        Some(Self {
            window,
            checked: Cell::new(false),
            blt_dead: Cell::new(false),
            silent: hook.silent,
            linear,
            gop: RefCell::new(gop),
            use_blt: Cell::new(use_blt),
            factor,
            scratch: RefCell::new(Vec::new()),
            surface,
            metrics,
            width,
            height,
            cursor: None,
            diag: RefCell::new(diag),
            reported: Cell::new(false),
            calls: Cell::new(0),
            tsc_per_us,
            vis: (vis_w, vis_h),
            mode: (geo.width, geo.height),
            auto_factor: factor,
            variant: 0,
        })
    }

    /// F11 in the start window (8.12): try the next way of filling the
    /// screen, for a machine where the automatic one is wrong (the P52 under
    /// Ventoy, mode facts unknown). 0 = automatic; 1 = half the mode's width
    /// and height, not doubled (fits when the firmware shows the mode at
    /// twice its size); 2 = half the mode, doubled (fits when the firmware's
    /// mode is real but the text is too small); 3 = automatic size, drawn
    /// straight into the framebuffer (23.12, where there is one). Returns the
    /// new variant.
    pub fn cycle_variant(&mut self) -> u8 {
        if self.blt_dead.get() {
            // Only the framebuffer shows anything here, and it has one size.
            return self.variant;
        }
        let next = (self.variant + 1) % if self.linear.is_some() { 4 } else { 3 };
        let (vw, vh) = self.vis;
        let (factor, width, height) = match next {
            1 => (1, vw / 2, vh / 2),
            2 => (2, vw / 2, vh / 2),
            _ => (self.auto_factor, vw / self.auto_factor, vh / self.auto_factor),
        };
        let Some(surface) = Surface::new(width as u32, height as u32, mini_ui::widget::DARK.background) else {
            return self.variant;
        };
        // Clear what the old variant left outside the new area.
        {
            let mut gop = self.gop.borrow_mut();
            let (mw, mh) = gop.current_mode_info().resolution();
            let _ = gop.blt(BltOp::VideoFill {
                color: BltPixel::new(0, 0, 0),
                dest: (0, 0),
                dims: (vw.min(mw), vh.min(mh)),
            });
        }
        self.variant = next;
        self.factor = factor;
        self.surface = surface;
        self.width = width as u32;
        self.height = height as u32;
        self.metrics = Metrics::for_screen(self.width, self.height);
        self.cursor = None;
        if self.linear.is_some() {
            // The linear fallback assumes the automatic geometry.
            self.use_blt.set(next != 3);
        }
        let line = format!(
            "variant {next}: surface {width}x{height}, pixel factor {factor}{}\r\n",
            if next == 3 { ", linear framebuffer" } else { "" }
        );
        logln!("[gop] {}", line.trim_end());
        self.diag.borrow_mut().push_str(&line);
        next
    }

    /// Put the screen back into the mode this window was laid out for, if a
    /// started image (the live loader) left another one (14.12, the Sony
    /// VAIO: 1024x768 afterwards, and the window's `Blt` went out of bounds -
    /// a panic in `uefi`). `blt_pixels` clips anyway; this keeps the picture.
    pub fn restore_mode(&mut self) {
        console_mode(CONSOLE_GRAPHICS);
        let mut gop = self.gop.borrow_mut();
        let now = gop.current_mode_info().resolution();
        // Set even when the record says nothing changed: the ConsoleOut
        // splitter keeps reporting its old mode while the device under it was
        // switched (QEMU, `iso-rufus-nosys`: 1280x800 said, 1024x768 real,
        // `Blt` refused). SetMode goes through to every device.
        let want = self.mode;
        let result = match gop.modes().find(|m| m.info().resolution() == want) {
            Some(mode) => gop.set_mode(&mode).map_err(|err| err.status()),
            None => Err(uefi::Status::NOT_FOUND),
        };
        logln!("[gop] mode is {}x{} after a started image; back to {}x{}: {:?}", now.0, now.1, want.0, want.1, result);
    }

    /// Text of a started image must be seen: see [`console_mode`];
    /// [`Display::restore_mode`] goes back to graphics.
    pub fn text_console(&mut self) {
        console_mode(CONSOLE_TEXT);
    }

    #[must_use]
    pub const fn metrics(&self) -> Metrics {
        self.metrics
    }

    #[must_use]
    pub fn surface(&mut self) -> &mut Surface {
        &mut self.surface
    }

    /// Output the whole composed surface.
    pub fn present(&self) {
        self.put(Rect::new(0, 0, self.width, self.height));
        if let Some(at) = self.cursor {
            self.draw_arrow(at);
        }
    }

    /// Output only `area` of the composed surface (the heartbeat redraws a
    /// strip, not the whole frame).
    pub fn present_rect(&self, area: Rect) {
        let area = area.intersect(&Rect::new(0, 0, self.width, self.height));
        if area.is_empty() {
            return;
        }
        self.put(area);
        if let Some(at) = self.cursor {
            self.draw_arrow(at);
        }
    }

    /// Screen size in points (the surface size).
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The screen report as text on the firmware console (F10/F12, 8.12):
    /// what `\FREEOS\GOP.TXT` holds, for a photo when the file cannot be
    /// written (Ventoy maps the ISO read-only). Waits for a key; the caller
    /// redraws afterwards.
    pub fn show_report(&mut self) {
        let text = self.diag.borrow().clone();
        console_mode(CONSOLE_TEXT);
        logln!("[gop] report shown on the console");
        let _ = uefi::system::with_stdout(|out| {
            let _ = out.clear();
            let _ = write!(out, "{text}\r\nPress any key to go back.\r\n");
            Ok::<(), ()>(())
        });
        let _ = crate::keys::wait();
        let _ = uefi::system::with_stdout(|out| out.clear());
        console_mode(CONSOLE_GRAPHICS);
        self.set_cursor(None);
    }

    /// Panel pixels per surface point (1 or 2).
    #[must_use]
    pub fn factor(&self) -> u32 {
        self.factor as u32
    }

    /// `area` of the composed surface in panel pixels (doubled when the
    /// factor is 2), words in `Blt` order - for the live loader's splash
    /// (8.12). `None` on the linear-framebuffer path (its words may be RGB)
    /// or when there is no memory for the copy.
    #[must_use]
    pub fn panel_pixels(&self, area: Rect) -> Option<Vec<u32>> {
        if !self.use_blt.get() {
            return None;
        }
        let area = area.intersect(&Rect::new(0, 0, self.width, self.height));
        let (f, w, h, sw) = (self.factor, area.w as usize, area.h as usize, self.width as usize);
        let mut out = Vec::new();
        out.try_reserve_exact(w * f * h * f).ok()?;
        let src = self.surface.pixels();
        for y in 0..h {
            let start = (area.y as usize + y) * sw + area.x as usize;
            let row = out.len();
            for &pixel in &src[start..start + w] {
                for _ in 0..f {
                    out.push(pixel);
                }
            }
            for _ in 1..f {
                out.extend_from_within(row..row + w * f);
            }
        }
        Some(out)
    }

    /// Show the arrow at `at` (or hide it with `None`), restoring what was
    /// under its old place from the composed surface.
    pub fn set_cursor(&mut self, at: Option<(i32, i32)>) {
        if self.cursor == at {
            return;
        }
        if let Some((x, y)) = self.cursor {
            let under = Rect::new(x, y, crate::pointer::ARROW_W + 1, crate::pointer::ARROW_H + 1)
                .intersect(&Rect::new(0, 0, self.width, self.height));
            if !under.is_empty() {
                self.put(under);
            }
        }
        self.cursor = at;
        if let Some(at) = at {
            self.draw_arrow(at);
        }
    }

    /// Put a part of the surface on the screen.
    fn put(&self, area: Rect) {
        if self.use_blt.get() {
            let before = self.panel_before(area);
            let started = tsc();
            let ok = self.blt_pixels(self.surface.pixels(), self.width as usize, area, (area.x as usize, area.y as usize));
            self.note_call(ok, area, tsc().wrapping_sub(started));
            if ok && self.blt_shown(before) {
                return;
            }
            logln!("[gop] Blt failed; falling back to the linear framebuffer ({})", if self.linear.is_some() { "available" } else { "none" });
            self.use_blt.set(false);
        }
        if let Some(screen) = &self.linear {
            screen.blit(&self.surface, (area.x, area.y), area);
            let n = self.calls.get();
            if n < TIMED_CALLS {
                self.calls.set(n + 1);
                logln!("[gop] linear {}x{}", area.w, area.h);
            }
            if !self.reported.replace(true) {
                let mut diag = self.diag.borrow_mut();
                let _ = write!(diag, "first present: linear\r\n");
                write_diag(&diag);
            }
        }
    }

    /// Points of a coarse grid as the framebuffer holds them now, before the
    /// first whole frame goes out; `None` - nothing to look at, or looked at.
    fn panel_before(&self, area: Rect) -> Option<Vec<u32>> {
        self.window?;
        if self.factor != 1 || self.checked.get() || (area.w, area.h) != (self.width, self.height) {
            return None;
        }
        self.checked.set(true);
        self.panel_points()
    }

    fn panel_points(&self) -> Option<Vec<u32>> {
        let (base, size, stride) = self.window?;
        let mut out = Vec::with_capacity(GRID * GRID);
        for (x, y) in grid(self.width as usize, self.height as usize) {
            let offset = (y * stride + x) as u64 * 4;
            if offset + 4 > size {
                return None;
            }
            // SAFETY: inside the framebuffer the firmware described
            // (`Screen::new` checked the geometry); a plain read.
            out.push(unsafe { core::ptr::read_volatile((base + offset) as *const u32) } & 0x00FF_FFFF);
        }
        Some(out)
    }

    /// Did the first whole frame reach the panel? Some firmware answers `ok`
    /// and shows nothing (see the module notes): then the framebuffer is just
    /// what it was, and not the frame. A framebuffer that changed counts as
    /// shown - a picture merely laid out differently (the P52) is not a reason
    /// to leave `Blt`.
    fn blt_shown(&self, before: Option<Vec<u32>>) -> bool {
        let (Some(before), Some(after)) = (before, self.panel_points()) else { return true };
        if before != after {
            return true;
        }
        let frame = self.surface.pixels();
        let w = self.width as usize;
        let same = grid(w, self.height as usize).zip(&after).filter(|((x, y), there)| frame[y * w + x] & 0x00FF_FFFF == **there).count();
        if same * 2 > after.len() {
            // The same picture was there already.
            return true;
        }
        self.blt_dead.set(true);
        logln!("[gop] Blt says ok, the panel did not change: drawing into the framebuffer");
        let mut diag = self.diag.borrow_mut();
        let _ = write!(diag, "Blt says ok but the panel did not change: linear framebuffer from now on\r\n");
        write_diag(&diag);
        false
    }

    fn note_call(&self, ok: bool, area: Rect, ticks: u64) {
        let n = self.calls.get();
        if n < TIMED_CALLS {
            self.calls.set(n + 1);
            let us = if self.tsc_per_us > 0 { ticks / self.tsc_per_us } else { 0 };
            logln!("[gop] blt {}x{} ok={ok} {us} us", area.w, area.h);
        }
        if !self.reported.replace(true) {
            let mut diag = self.diag.borrow_mut();
            let _ = write!(diag, "first present: {}\r\n", if ok { "ok" } else { "Blt FAILED" });
            write_diag(&diag);
        }
    }

    /// `Blt` a rectangle of a `src_w`-wide pixel buffer (BGR words) to the
    /// panel at `dest` (surface points), doubling pixels when `factor` is 2.
    fn blt_pixels(&self, src: &[u32], src_w: usize, rect: Rect, dest: (usize, usize)) -> bool {
        let (w, h) = (rect.w as usize, rect.h as usize);
        if w == 0 || h == 0 || self.silent {
            return true;
        }
        let mut gop = self.gop.borrow_mut();
        let f = self.factor;
        // Clip to the mode the screen is in *now* (14.12): `uefi` asserts the
        // region is inside it, and a mode switched behind our back (the live
        // loader, the Sony VAIO at 1024x768) made that a panic.
        let (mw, mh) = gop.current_mode_info().resolution();
        if f == 1 {
            if dest.0 >= mw || dest.1 >= mh {
                return true;
            }
            return gop
                .blt(BltOp::BufferToVideo {
                    buffer: as_blt(src),
                    src: BltRegion::SubRectangle { coords: (rect.x as usize, rect.y as usize), px_stride: src_w },
                    dest,
                    dims: (w.min(mw - dest.0), h.min(mh - dest.1)),
                })
                .is_ok();
        }
        if dest.0 * f >= mw {
            return true;
        }
        let mut tmp = self.scratch.borrow_mut();
        let out_w = w * f;
        let mut row = 0;
        while row < h {
            let n = STRIP.min(h - row);
            tmp.clear();
            tmp.resize(out_w * n * f, 0);
            for ry in 0..n {
                let start = (rect.y as usize + row + ry) * src_w + rect.x as usize;
                let line = &src[start..start + w];
                let base = ry * f * out_w;
                for (i, &pixel) in line.iter().enumerate() {
                    for k in 0..f {
                        tmp[base + i * f + k] = pixel;
                    }
                }
                for k in 1..f {
                    tmp.copy_within(base..base + out_w, base + k * out_w);
                }
            }
            let at = (dest.0 * f, (dest.1 + row) * f);
            if at.1 >= mh {
                break;
            }
            let ok = gop
                .blt(BltOp::BufferToVideo {
                    buffer: as_blt(&tmp),
                    src: BltRegion::SubRectangle { coords: (0, 0), px_stride: out_w },
                    dest: at,
                    dims: (out_w.min(mw - at.0), (n * f).min(mh - at.1)),
                })
                .is_ok();
            if !ok {
                return false;
            }
            row += n;
        }
        true
    }

    fn draw_arrow(&self, at: (i32, i32)) {
        if !self.use_blt.get() {
            if let Some(screen) = &self.linear {
                screen.draw_bitmap(at, &crate::pointer::ARROW_FILL, 16, Color::rgb(0xFF, 0xFF, 0xFF));
                screen.draw_bitmap(at, &crate::pointer::ARROW_OUTLINE, 16, Color::rgb(0x10, 0x12, 0x18));
            }
            return;
        }
        // Blt path: the arrow is stamped into a copy of the pixels under it
        // and that small tile goes out.
        let bounds = Rect::new(0, 0, self.width, self.height);
        let area = Rect::new(at.0, at.1, crate::pointer::ARROW_W + 1, crate::pointer::ARROW_H + 1).intersect(&bounds);
        if area.is_empty() {
            return;
        }
        let (w, h) = (area.w as usize, area.h as usize);
        let mut tile: Vec<u32> = Vec::with_capacity(w * h);
        for y in 0..area.h {
            let row = self.surface.row(area.y as u32 + y);
            tile.extend_from_slice(&row[area.x as usize..area.x as usize + w]);
        }
        let offset = (at.0 - area.x, at.1 - area.y);
        stamp(&mut tile, w, h, offset, &crate::pointer::ARROW_FILL, Color::rgb(0xFF, 0xFF, 0xFF).pixel());
        stamp(&mut tile, w, h, offset, &crate::pointer::ARROW_OUTLINE, Color::rgb(0x10, 0x12, 0x18).pixel());
        let _ = self.blt_pixels(&tile, w, Rect::new(0, 0, w as u32, h as u32), (area.x as usize, area.y as usize));
    }
}

/// Stamp a 16-wide one-bit picture into `tile` (`w` x `h` words).
fn stamp(tile: &mut [u32], w: usize, h: usize, at: (i32, i32), rows: &[u16], pixel: u32) {
    for (row, bits) in rows.iter().copied().enumerate() {
        let y = at.1 + row as i32;
        if y < 0 || y >= h as i32 {
            continue;
        }
        for col in 0..16 {
            if bits & (1 << (15 - col)) == 0 {
                continue;
            }
            let x = at.0 + col;
            if x < 0 || x >= w as i32 {
                continue;
            }
            tile[y as usize * w + x as usize] = pixel;
        }
    }
}

/// View BGR words as the `Blt` pixel type (`blue, green, red, reserved`).
fn as_blt(words: &[u32]) -> &[BltPixel] {
    // SAFETY: `BltPixel` is `repr(C)` of four `u8` (size 4, align 1), and a
    // little-endian BGR word is exactly b,g,r,reserved in memory.
    unsafe { core::slice::from_raw_parts(words.as_ptr().cast::<BltPixel>(), words.len()) }
}

fn tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: `rdtsc` has no preconditions.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        0
    }
}

/// Timestamp ticks per microsecond, measured against the firmware's `Stall`.
fn calibrate_tsc() -> u64 {
    let started = tsc();
    boot::stall(Duration::from_millis(10));
    tsc().wrapping_sub(started) / 10_000
}

/// `EFI_CONSOLE_CONTROL_PROTOCOL` of the original EDK: not in the UEFI
/// specification, gone from EDK II, present in the firmware of many machines
/// made before about 2014.
#[repr(C)]
#[unsafe_protocol("f42f7782-012e-4c12-9956-49f94304f721")]
struct ConsoleControl {
    get_mode: unsafe extern "efiapi" fn(this: *mut Self, mode: *mut u32, uga: *mut u8, locked: *mut u8) -> uefi::Status,
    set_mode: unsafe extern "efiapi" fn(this: *mut Self, mode: u32) -> uefi::Status,
    lock_std_in: usize,
}

const CONSOLE_TEXT: u32 = 0;
const CONSOLE_GRAPHICS: u32 = 1;

/// Put the firmware console into text or graphics mode, where the firmware
/// has such a switch. Returns what happened, for the report.
fn console_mode(wanted: u32) -> String {
    let Ok(handle) = boot::get_handle_for_protocol::<ConsoleControl>() else {
        return String::from("none");
    };
    let params = OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
    // SAFETY: as in `enumerate`: nobody is disconnected, dropped at once.
    let Ok(mut control) = (unsafe { boot::open_protocol::<ConsoleControl>(params, OpenProtocolAttributes::GetProtocol) }) else {
        return String::from("cannot open");
    };
    let this = core::ptr::from_mut(&mut *control);
    let (mut mode, mut uga, mut locked) = (u32::MAX, 0u8, 0u8);
    // SAFETY: a protocol the firmware installed, called as EDK declares it.
    let (got, set) = unsafe { (((*this).get_mode)(this, &mut mode, &mut uga, &mut locked), ((*this).set_mode)(this, wanted)) };
    let line = format!("mode was {mode} ({got:?}), set {wanted}: {set:?}");
    logln!("[gop] console control: {line}");
    line
}

/// The GOP installed on the ConsoleOut handle, if the system table says one.
fn console_out_handle() -> Option<Handle> {
    let table = uefi::table::system_table_raw()?;
    // SAFETY: the system table pointer is valid while boot services run.
    let raw = unsafe { (*table.as_ptr()).stdout_handle };
    // SAFETY: a handle read from the system table.
    unsafe { Handle::from_ptr(raw) }
}

/// List every GOP handle, log it and append it to the report.
fn enumerate(diag: &mut String) -> Vec<Cand> {
    let mut found = Vec::new();
    let handles = match boot::locate_handle_buffer(SearchType::ByProtocol(&GraphicsOutput::GUID)) {
        Ok(handles) => handles,
        Err(err) => {
            logln!("[gop] no GraphicsOutput handle ({err:?})");
            let _ = write!(diag, "locate GraphicsOutput failed: {err:?}\r\n");
            return found;
        }
    };
    let console = console_out_handle();
    logln!("[gop] {} GraphicsOutput handle(s)", handles.len());
    let _ = write!(diag, "{} GraphicsOutput handle(s), ConsoleOut handle {:?}\r\n", handles.len(), console);
    for (index, &handle) in handles.iter().enumerate() {
        let params = OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
        // SAFETY: `GetProtocol` makes the installer no consumer of the device
        // and disconnects nothing; the protocol is dropped at the end of the
        // iteration.
        let opened = unsafe { boot::open_protocol::<GraphicsOutput>(params, OpenProtocolAttributes::GetProtocol) };
        let mut gop = match opened {
            Ok(gop) => gop,
            Err(err) => {
                logln!("[gop] #{index}: cannot open ({err:?})");
                let _ = write!(diag, "#{index}: cannot open ({err:?})\r\n");
                continue;
            }
        };
        let mode = gop.current_mode_info();
        let (width, height) = mode.resolution();
        let format = mode.pixel_format();
        let stride = mode.stride();
        let modes = gop.modes().len() as u32;
        let panel = panel_size(handle);
        let (base, size) = if format == GopPixelFormat::BltOnly {
            (0, 0)
        } else {
            let mut raw = gop.frame_buffer();
            (raw.as_mut_ptr() as usize as u64, raw.size() as u64)
        };
        let cand = Cand {
            index,
            handle,
            width,
            height,
            stride,
            format,
            base,
            size,
            modes,
            console: console == Some(handle),
            panel,
        };
        logln!("[gop] {}", cand.describe());
        let _ = write!(diag, "{}\r\n", cand.describe());
        found.push(cand);
    }
    found
}

/// `EFI_EDID_ACTIVE_PROTOCOL`: the EDID of the display this GOP drives.
#[repr(C)]
#[unsafe_protocol("bd8c1056-9f36-44ec-92a8-a6337f817986")]
struct EdidActive {
    size: u32,
    edid: *const u8,
}

/// `EFI_EDID_DISCOVERED_PROTOCOL`: the EDID read from the display (same
/// layout; some firmware installs only this one).
#[repr(C)]
#[unsafe_protocol("1c0c34f6-d380-41fa-a049-8ad06c1a66aa")]
struct EdidDiscovered {
    size: u32,
    edid: *const u8,
}

/// The native resolution of the display behind `handle`: the first detailed
/// timing of its EDID (the preferred mode by the EDID rules).
fn panel_size(handle: Handle) -> Option<(usize, usize)> {
    fn read<P: uefi::proto::ProtocolPointer + ?Sized>(handle: Handle, get: impl Fn(&P) -> (u32, *const u8)) -> Option<(usize, usize)> {
        let params = OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
        // SAFETY: as in `enumerate`: a read-only look, dropped at once.
        let proto = unsafe { boot::open_protocol::<P>(params, OpenProtocolAttributes::GetProtocol) }.ok()?;
        let (size, ptr) = get(&proto);
        if ptr.is_null() || size < 128 {
            return None;
        }
        // SAFETY: the firmware says `size` bytes live at `ptr` while the
        // protocol is installed; only the first block is read.
        let bytes = unsafe { core::slice::from_raw_parts(ptr, 128) };
        native_of(bytes)
    }
    read::<EdidActive>(handle, |p| (p.size, p.edid)).or_else(|| read::<EdidDiscovered>(handle, |p| (p.size, p.edid)))
}

/// Native resolution from an EDID base block.
fn native_of(b: &[u8]) -> Option<(usize, usize)> {
    if b.len() < 128 || b[..8] != [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0] {
        return None;
    }
    let d = &b[54..72];
    if d[0] == 0 && d[1] == 0 {
        return None;
    }
    let w = d[2] as usize | ((d[4] as usize & 0xF0) << 4);
    let h = d[5] as usize | ((d[7] as usize & 0xF0) << 4);
    (w >= 320 && h >= 200).then_some((w, h))
}

/// What the chosen output must fit into: the smallest EDID resolution, or
/// (no EDID anywhere) the smallest physical boot mode when the ConsoleOut
/// splitter reports something larger.
fn panel_target(cands: &[Cand], chosen: &Cand) -> Option<(usize, usize)> {
    let edid = cands.iter().filter_map(|c| c.panel).min_by_key(|&(w, h)| w * h);
    if edid.is_some() {
        return edid;
    }
    if !chosen.console {
        return None;
    }
    cands
        .iter()
        .filter(|c| !c.console && c.width >= 640 && c.height >= 480)
        .filter(|c| c.width <= chosen.width && c.height <= chosen.height && (c.width, c.height) != (chosen.width, chosen.height))
        .map(|c| (c.width, c.height))
        .min_by_key(|&(w, h)| w * h)
}

/// A device (not the console splitter) that scans out the same framebuffer
/// as `console` but is in another mode: the splitter's mode record is stale
/// and drawing by it gives a wrong picture (P52, 10.12).
fn stale_device<'a>(cands: &'a [Cand], console: &Cand) -> Option<&'a Cand> {
    cands.iter().find(|c| {
        !c.console
            && c.linear()
            && console.linear()
            && c.base == console.base
            && (c.width, c.height, c.stride) != (console.width, console.height, console.stride)
    })
}

/// Geometry of the mode the output is in.
struct Geo {
    width: usize,
    height: usize,
    stride: usize,
    format: GopPixelFormat,
    base: u64,
    size: u64,
}

fn geo_of(gop: &mut GraphicsOutput) -> Geo {
    let mode = gop.current_mode_info();
    let (width, height) = mode.resolution();
    let format = mode.pixel_format();
    let stride = mode.stride();
    let (base, size) = if format == GopPixelFormat::BltOnly {
        (0, 0)
    } else {
        let mut raw = gop.frame_buffer();
        (raw.as_mut_ptr() as usize as u64, raw.size() as u64)
    };
    Geo { width, height, stride, format, base, size }
}

/// Put the output into a mode no larger than `panel` when its current mode
/// is larger (the P52 case, see the module notes). Returns the geometry in
/// effect afterwards; a refused switch leaves the mode as it was (the caller
/// then composes only the visible part).
fn fit(gop: &mut ScopedProtocol<GraphicsOutput>, cand: &Cand, panel: Option<(usize, usize)>, diag: &mut String) -> Geo {
    let current = Geo {
        width: cand.width,
        height: cand.height,
        stride: cand.stride,
        format: cand.format,
        base: cand.base,
        size: cand.size,
    };
    let Some((pw, ph)) = panel else {
        let _ = write!(diag, "panel: unknown (no EDID), mode kept\r\n");
        return current;
    };
    let _ = write!(diag, "panel: {pw}x{ph}\r\n");
    if cand.width <= pw && cand.height <= ph {
        return current;
    }
    // The panel's own mode, else the largest that fits.
    let mut best: Option<(uefi::proto::console::gop::Mode, usize)> = None;
    for mode in gop.modes() {
        let (w, h) = mode.info().resolution();
        if w > pw || h > ph {
            continue;
        }
        let score = if (w, h) == (pw, ph) { usize::MAX } else { w * h };
        if best.as_ref().is_none_or(|(_, s)| score > *s) {
            best = Some((mode, score));
        }
    }
    let Some((mode, _)) = best else {
        let _ = write!(diag, "mode {}x{} larger than the panel, no mode fits: drawing in {pw}x{ph}\r\n", cand.width, cand.height);
        logln!("[gop] no mode fits the panel {pw}x{ph}");
        return current;
    };
    let (w, h) = mode.info().resolution();
    match gop.set_mode(&mode) {
        Ok(()) => {
            let _ = write!(diag, "mode {}x{} larger than the panel: switched to {w}x{h}\r\n", cand.width, cand.height);
            logln!("[gop] mode {}x{} > panel {pw}x{ph}: switched to {w}x{h}", cand.width, cand.height);
            geo_of(gop)
        }
        Err(err) => {
            let _ = write!(diag, "switch to {w}x{h} refused ({:?}): drawing in {pw}x{ph}\r\n", err.status());
            logln!("[gop] set_mode {w}x{h} refused ({:?})", err.status());
            current
        }
    }
}

/// Open the chosen output: exclusively when it is a plain device (as before:
/// the firmware console stops drawing over the interface), shared when it is
/// the console's own handle.
fn open_gop(cand: &Cand) -> Option<ScopedProtocol<GraphicsOutput>> {
    if !cand.console {
        if let Ok(gop) = boot::open_protocol_exclusive::<GraphicsOutput>(cand.handle) {
            return Some(gop);
        }
    }
    let params = OpenProtocolParams { handle: cand.handle, agent: boot::image_handle(), controller: None };
    // SAFETY: as in `enumerate`.
    unsafe { boot::open_protocol::<GraphicsOutput>(params, OpenProtocolAttributes::GetProtocol) }.ok()
}

fn read_hook() -> Hook {
    let mut hook = Hook::default();
    let Ok(mut fs) = boot::get_image_file_system(boot::image_handle()) else { return hook };
    let Ok(mut root) = fs.open_volume() else { return hook };
    let Ok(handle) = root.open(cstr16!("\\FREEOS\\GOPTEST.TXT"), FileMode::Read, FileAttribute::empty()) else {
        return hook;
    };
    let Some(mut file) = handle.into_regular_file() else { return hook };
    let mut buffer = [0u8; 128];
    let Ok(read) = file.read(&mut buffer) else { return hook };
    let text = core::str::from_utf8(&buffer[..read]).unwrap_or("");
    hook.linear = text.contains("linear");
    hook.stride2 = text.contains("stride2");
    hook.factor2 = text.contains("factor2");
    hook.half = text.contains("half");
    hook.silent = text.contains("silent");
    hook.panel = text.split_whitespace().find_map(|word| {
        let (w, h) = word.strip_prefix("panel=")?.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    });
    hook
}

/// Write the report to `\FREEOS\GOP.TXT` on the boot volume. Everything that
/// can go wrong (read-only volume on a CD, full FAT) is ignored: it is a
/// courtesy for the person who sends the file back.
fn write_diag(text: &str) {
    let Ok(mut fs) = boot::get_image_file_system(boot::image_handle()) else { return };
    let Ok(mut root) = fs.open_volume() else { return };
    let path = cstr16!("\\FREEOS\\GOP.TXT");
    let handle = match root.open(path, FileMode::ReadWrite, FileAttribute::empty()) {
        Ok(handle) => handle,
        Err(_) => {
            let _ = root.open(cstr16!("\\FREEOS"), FileMode::CreateReadWrite, FileAttribute::DIRECTORY);
            match root.open(path, FileMode::CreateReadWrite, FileAttribute::empty()) {
                Ok(handle) => handle,
                Err(_) => return,
            }
        }
    };
    let Some(mut file) = handle.into_regular_file() else { return };
    let mut data: Vec<u8> = text.as_bytes().to_vec();
    data.truncate(DIAG_SIZE);
    data.resize(DIAG_SIZE, b' ');
    let _ = file.set_position(0);
    let _ = file.write(&data);
    let _ = file.flush();
}
