//! Quiet start from the start window of the single release ISO (8.12).
//!
//! The start window (installer, `choice.rs`) starts this loader as
//! `\EFI\FOSSAI\LIVE.EFI` and hands it, in the load options, a picture of its
//! "Preparing FossAi to start" window ([`boot_info::LiveSplash`]). The loader
//! then reads ~115 MiB from the stick; before 8.12 that minute showed the
//! firmware console with the loader's log and the test bars. Now:
//!
//! * nothing goes to the console: [`log`] writes the same lines to the
//!   serial port only (the test bench reads them there);
//! * the picture is put back after the mode choice (a mode switch clears the
//!   screen) and its bar grows while the kernel and the initrd are read.
//!
//! Without the load options (a normal boot of an installed system, the old
//! live stick) none of this happens and the loader prints as it always did.

use core::cell::UnsafeCell;
use core::fmt::{self, Write as _};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use boot_info::{LIVE_SPLASH_TAG, LiveSplash};
use uefi::boot::{self, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol};
use uefi::proto::console::gop::{BltOp, BltPixel, BltRegion, GraphicsOutput, PixelFormat as GopPixelFormat};
use uefi::proto::console::serial::Serial;
use uefi::proto::loaded_image::LoadedImage;

static QUIET: AtomicBool = AtomicBool::new(false);
/// Last permille drawn (`u32::MAX` = none yet).
static DRAWN: AtomicU32 = AtomicU32::new(u32::MAX);

/// State of the quiet start. Single-threaded loader, no interrupts used:
/// the cell is touched only from the functions below.
struct Slot(UnsafeCell<Option<State>>);
// SAFETY: see above - there is no concurrent access.
unsafe impl Sync for Slot {}

struct State {
    splash: LiveSplash,
    serial: Option<ScopedProtocol<Serial>>,
    /// Where the picture's (0,0) lands on the screen (may be negative when
    /// the mode is smaller than the picture).
    origin: (i64, i64),
    screen: (usize, usize),
}

static STATE: Slot = Slot(UnsafeCell::new(None));

fn state() -> Option<&'static mut State> {
    // SAFETY: see `Slot`.
    unsafe { (*STATE.0.get()).as_mut() }
}

static VERBOSE_LIVE: AtomicBool = AtomicBool::new(false);
/// Last 10 % step printed by [`reading`] in the verbose live start.
static PRINTED: AtomicU32 = AtomicU32::new(u32::MAX);

/// Started by the start window for a verbose live start (11.12): no menu,
/// the boot log of the kernel on the screen.
pub fn verbose_live() -> bool {
    VERBOSE_LIVE.load(Ordering::Relaxed)
}

/// Is the loader in the quiet start?
pub fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

/// Read the load options; with a valid splash switch to the quiet start.
pub fn init() {
    let image = boot::image_handle();
    let params = OpenProtocolParams { handle: image, agent: image, controller: None };
    // SAFETY: `GetProtocol` registers nobody; read and dropped here.
    let Ok(loaded) = (unsafe { boot::open_protocol::<LoadedImage>(params, OpenProtocolAttributes::GetProtocol) }) else {
        return;
    };
    let Some(options) = loaded.load_options_as_bytes() else { return };
    if options.len() >= 8 && options[..8] == boot_info::LIVE_VERBOSE_TAG {
        VERBOSE_LIVE.store(true, Ordering::Relaxed);
        return;
    }
    if options.len() < 16 || options[..8] != LIVE_SPLASH_TAG {
        return;
    }
    let mut address = [0u8; 8];
    address.copy_from_slice(&options[8..16]);
    let address = u64::from_le_bytes(address);
    if address == 0 || address % 8 != 0 {
        return;
    }
    // SAFETY: the installer that started us put a `LiveSplash` at this
    // address and stays loaded until we return; the magic is checked.
    let splash = unsafe { core::ptr::read(address as usize as *const LiveSplash) };
    if splash.magic != LiveSplash::MAGIC || splash.pixels == 0 || splash.width == 0 || splash.height == 0 {
        return;
    }
    // SAFETY: see `Slot`.
    unsafe { *STATE.0.get() = Some(State { splash, serial: open_serial(), origin: (0, 0), screen: (0, 0) }) };
    QUIET.store(true, Ordering::Relaxed);
    log(format_args!("  [live] quiet start: splash {}x{} from the start window", splash.width, splash.height));
}

fn open_serial() -> Option<ScopedProtocol<Serial>> {
    let handle = boot::get_handle_for_protocol::<Serial>().ok()?;
    let params = OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
    // SAFETY: shared, as the installer's log does: the firmware keeps writing
    // to the port too.
    unsafe { boot::open_protocol::<Serial>(params, OpenProtocolAttributes::GetProtocol) }.ok()
}

struct SerialWriter<'a>(&'a mut ScopedProtocol<Serial>);

impl fmt::Write for SerialWriter<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let _ = self.0.write_exact(text.as_bytes());
        Ok(())
    }
}

/// One log line in the quiet start: to the serial port only.
pub fn log(args: fmt::Arguments<'_>) {
    let Some(state) = state() else { return };
    let Some(serial) = state.serial.as_mut() else { return };
    let mut writer = SerialWriter(serial);
    let _ = writer.write_fmt(args);
    let _ = writer.write_str("\r\n");
}

/// The GOP to draw on: the one `graphics::probe_framebuffer` sets the mode
/// of (the first handle). Not the ConsoleOut splitter: in QEMU it kept
/// reporting the old 1280x800 after the loader switched the device to
/// 1280x720, and a full-picture `Blt` through it failed (8.12).
fn gop() -> Option<ScopedProtocol<GraphicsOutput>> {
    let handle = boot::get_handle_for_protocol::<GraphicsOutput>().ok()?;
    let params = OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
    // SAFETY: shared, like `graphics::probe_framebuffer`; dropped by the caller.
    unsafe { boot::open_protocol::<GraphicsOutput>(params, OpenProtocolAttributes::GetProtocol) }.ok()
}

fn as_blt(words: &[u32]) -> &[BltPixel] {
    // SAFETY: `BltPixel` is four `u8` (b, g, r, reserved); a little-endian
    // `0x00RRGGBB` word is exactly that in memory.
    unsafe { core::slice::from_raw_parts(words.as_ptr().cast::<BltPixel>(), words.len()) }
}

/// Copy the part of a `src_w` x `src_h` picture that lands on the screen
/// when its (0,0) is at `at`.
fn put(gop: &mut GraphicsOutput, src: &[u32], src_w: usize, src_h: usize, at: (i64, i64), screen: (usize, usize)) {
    let (sx, dx) = if at.0 < 0 { ((-at.0) as usize, 0) } else { (0, at.0 as usize) };
    let (sy, dy) = if at.1 < 0 { ((-at.1) as usize, 0) } else { (0, at.1 as usize) };
    if sx >= src_w || sy >= src_h || dx >= screen.0 || dy >= screen.1 {
        return;
    }
    let w = (src_w - sx).min(screen.0 - dx);
    let h = (src_h - sy).min(screen.1 - dy);
    if BLT_BROKEN.load(Ordering::Relaxed) == 0 {
        match gop.blt(BltOp::BufferToVideo {
            buffer: as_blt(src),
            src: BltRegion::SubRectangle { coords: (sx, sy), px_stride: src_w },
            dest: (dx, dy),
            dims: (w, h),
        }) {
            Ok(()) => return,
            Err(err) => {
                log(format_args!("  [live] splash Blt {w}x{h} at {dx},{dy} failed: {:?}; drawing into the framebuffer", err.status()));
                BLT_BROKEN.store(1, Ordering::Relaxed);
            }
        }
    }
    // Blt refused (the P52's NVIDIA GOP, 10.12): the splash stood still on
    // the installer's last frame. Write the pixels into the linear
    // framebuffer of the current mode instead.
    let info = gop.current_mode_info();
    let stride = info.stride();
    let swap = match info.pixel_format() {
        GopPixelFormat::Bgr => false,
        GopPixelFormat::Rgb => true,
        _ => return,
    };
    let mut fb = gop.frame_buffer();
    let size = fb.size();
    let base = fb.as_mut_ptr().cast::<u32>();
    for row in 0..h {
        let line = (dy + row) * stride + dx;
        if (line + w) * 4 > size {
            break;
        }
        let from = &src[(sy + row) * src_w + sx..][..w];
        for (i, &px) in from.iter().enumerate() {
            let px = if swap { (px & 0xFF00) | ((px >> 16) & 0xFF) | ((px & 0xFF) << 16) } else { px };
            // SAFETY: `line + i < size / 4` checked above; the framebuffer is
            // the firmware's for the current mode, written with volatile stores.
            unsafe { base.add(line + i).write_volatile(px) };
        }
    }
}

/// Set after the first refused Blt: draw straight into the framebuffer.
static BLT_BROKEN: AtomicU32 = AtomicU32::new(0);

/// Put the picture on the screen (after the mode choice), centred when the
/// mode differs from the one it was made for.
pub fn show() {
    let Some(state) = state() else { return };
    let Some(mut gop) = gop() else { return };
    let (sw, sh) = gop.current_mode_info().resolution();
    let s = state.splash;
    let (w, h) = (s.width as usize, s.height as usize);
    state.screen = (sw, sh);
    state.origin = if (sw, sh) == (w, h) {
        (i64::from(s.x), i64::from(s.y))
    } else {
        ((sw as i64 - w as i64) / 2, (sh as i64 - h as i64) / 2)
    };
    if (sw, sh) != (w, h) {
        let b = s.backdrop;
        let pixel = BltPixel::new((b >> 16) as u8, (b >> 8) as u8, b as u8);
        let filled = BLT_BROKEN.load(Ordering::Relaxed) == 0
            && gop.blt(BltOp::VideoFill { color: pixel, dest: (0, 0), dims: (sw, sh) }).is_ok();
        if !filled {
            BLT_BROKEN.store(1, Ordering::Relaxed);
            let row = alloc::vec![b & 0x00FF_FFFF; sw];
            for y in 0..sh {
                put(&mut gop, &row, sw, 1, (0, y as i64), (sw, sh));
            }
        }
    }
    // SAFETY: the installer owns `w * h` words at `pixels` (see `init`).
    let picture = unsafe { core::slice::from_raw_parts(s.pixels as usize as *const u32, w * h) };
    put(&mut gop, picture, w, h, state.origin, state.screen);
    DRAWN.store(u32::MAX, Ordering::Relaxed);
    draw_bar(&mut gop, state, 0);
    let origin = state.origin;
    log(format_args!("  [live] splash on {sw}x{sh} at {},{}", origin.0, origin.1));
}

fn draw_bar(gop: &mut GraphicsOutput, state: &State, permille: u32) {
    let s = state.splash;
    if s.bar_full == 0 || s.bar_w == 0 || s.bar_h == 0 {
        return;
    }
    let filled = (s.bar_w as usize * permille.min(1000) as usize / 1000).max(1);
    let (bw, bh) = (s.bar_w as usize, s.bar_h as usize);
    // SAFETY: the installer owns `bar_w * bar_h` words at `bar_full`.
    let full = unsafe { core::slice::from_raw_parts(s.bar_full as usize as *const u32, bw * bh) };
    let at = (state.origin.0 + i64::from(s.bar_x), state.origin.1 + i64::from(s.bar_y));
    // Only the filled part: the picture already shows the empty track.
    let mut part = alloc::vec::Vec::with_capacity(filled * bh);
    for row in full.chunks_exact(bw) {
        part.extend_from_slice(&row[..filled]);
    }
    put(gop, &part, filled, bh, at, state.screen);
}

/// The bar at `permille` of 1000 (drawn only in steps of 1 %).
pub fn progress(permille: u32) {
    let Some(state) = state() else { return };
    let permille = permille.min(1000);
    let last = DRAWN.load(Ordering::Relaxed);
    if last != u32::MAX && permille < last.saturating_add(10) && permille != 1000 {
        return;
    }
    if last == permille {
        return;
    }
    let Some(mut gop) = gop() else { return };
    draw_bar(&mut gop, state, permille);
    DRAWN.store(permille, Ordering::Relaxed);
}

/// Progress of reading: the kernel takes the first tenth of the bar, the
/// initrd the rest.
pub fn reading(initrd: bool, done: usize, total: usize) {
    if verbose_live() && total != 0 {
        // A line every 10 %: on a slow stick the person sees it is moving.
        let percent = (done.min(total) as u64 * 100 / total as u64) as u32;
        let step = percent / 10;
        let key = if initrd { 100 + step } else { step };
        if PRINTED.swap(key, Ordering::Relaxed) != key {
            uefi::println!("  [live] reading {}: {percent}% ({} of {} MiB)", if initrd { "initrd" } else { "kernel" }, done >> 20, total >> 20);
        }
        return;
    }
    if !quiet() || total == 0 {
        return;
    }
    let part = (done.min(total) as u64 * 1000 / total as u64) as u32;
    progress(if initrd { 100 + part * 9 / 10 } else { part / 10 });
}
