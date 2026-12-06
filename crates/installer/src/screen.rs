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
use uefi::{Handle, Identify, cstr16};

use crate::logln;

/// Size of `\FREEOS\GOP.TXT`: the file is preallocated on the ESP of the ISO
/// and rewritten in place, so no cluster has to be allocated on the stick.
const DIAG_SIZE: usize = 4096;

/// Logical rows converted per `Blt` call when pixels are doubled.
const STRIP: usize = 32;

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
}

impl Cand {
    fn linear(&self) -> bool {
        matches!(self.format, GopPixelFormat::Rgb | GopPixelFormat::Bgr) && self.base != 0
    }

    fn describe(&self) -> String {
        format!(
            "#{} {}x{} stride {} {:?} fb {:#x} size {} modes {}{}{}",
            self.index,
            self.width,
            self.height,
            self.stride,
            self.format,
            self.base,
            self.size,
            self.modes,
            if self.console { " ConsoleOut" } else { "" },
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
        let Some((cand, gop)) = opened else {
            write_diag(&diag);
            return None;
        };

        let (report_w, report_stride) = if hook.half { (cand.width / 2, cand.stride / 2) } else { (cand.width, cand.stride) };
        let factor = if hook.half { 1 } else if hook.factor2 || (cand.width >= 3000 && cand.height >= 1700) { 2 } else { 1 };
        let width = (report_w / factor) as u32;
        let height = (cand.height / factor) as u32;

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
                height: cand.height as u32,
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

        Some(Self {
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
        })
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
            let started = tsc();
            let ok = self.blt_pixels(self.surface.pixels(), self.width as usize, area, (area.x as usize, area.y as usize));
            self.note_call(ok, area, tsc().wrapping_sub(started));
            if ok {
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
        if w == 0 || h == 0 {
            return true;
        }
        let mut gop = self.gop.borrow_mut();
        let f = self.factor;
        if f == 1 {
            return gop
                .blt(BltOp::BufferToVideo {
                    buffer: as_blt(src),
                    src: BltRegion::SubRectangle { coords: (rect.x as usize, rect.y as usize), px_stride: src_w },
                    dest,
                    dims: (w, h),
                })
                .is_ok();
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
            let ok = gop
                .blt(BltOp::BufferToVideo {
                    buffer: as_blt(&tmp),
                    src: BltRegion::Full,
                    dest: (dest.0 * f, (dest.1 + row) * f),
                    dims: (out_w, n * f),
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
        };
        logln!("[gop] {}", cand.describe());
        let _ = write!(diag, "{}\r\n", cand.describe());
        found.push(cand);
    }
    found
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
