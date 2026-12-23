//! Screen capture (22.11 recorder `/bin/screenrec`, `SYS_SCREENCAP`; 23.11
//! Linux programs through `/dev/fossai-capture`; 26.11 sessions per
//! rectangle).
//!
//! # Sessions
//!
//! A **session** is one captured rectangle (a monitor, the whole desktop, a
//! window's place) with its own mirror at its own size. Everybody capturing
//! the same rectangle shares the session — OBS's sources on monitor 1 and on
//! monitor 2 are two sessions of 1280x800 each (a monitor at its native
//! size), a second source on monitor 1 or the recorder on it join the first
//! one and cost no second copy. Each consumer keeps its own frame number
//! (`have`) and gets the newest frame of the session.
//!
//! The recorder (`/bin/screenrec`) is the one consumer through the native
//! system call (one recording at a time); every open of
//! `/dev/fossai-capture` may hold one session ([`open_session`]).
//!
//! # How a frame gets here
//!
//! The compositor already copies every composed band from its back buffer
//! into the outputs ([`super::compositor`]: `compose`, the direct copy of a
//! fullscreen window and the page-flip path). While captures run, the same
//! pixels are also copied into the mirror of every session they touch
//! ([`put`]) — only the damaged parts, at present time. A grab
//! ([`grab_with`]) is then one copy of the mirror into the consumer's buffer;
//! nothing reads the scanout memory (on NVIDIA that is VRAM behind a BAR, and
//! reading it costs tens of milliseconds per frame).
//!
//! When every consumer of a session samples a fullscreen game's own buffer
//! (OBS, zero copy, [`set_client`]) the desktop does not copy that game into
//! the session's mirror at all ([`put_direct`]).
//!
//! # The pointer
//!
//! When the compositor draws it into the frame (software pointer, no directly
//! shown window) it is already in the mirror. A pointer drawn by the display
//! (hardware cursor, page flip, direct copy) is either patched into grabbed
//! frames from a cached picture (consumers that ask for it, [`CAP_POINTER`]:
//! the recorder) or handed over separately (26.11, [`cursor`]: picture,
//! hotspot and place per frame — OBS draws it as its own quad over the frame,
//! also over a game's buffer that never has it).
//!
//! # Who stops it
//!
//! The recording program ([`user_abi::CAP_STOP`]). Win+Alt+R, the tray
//! indicator and the recorder window only *ask* ([`request_stop`]); the
//! program sees it in [`user_abi::CAP_STATUS`], finishes the file and stops.
//! A recorder that died without stopping is noticed by [`tick`]: no grab for
//! [`ORPHAN_MS`] ends its capture. A session of `/dev/fossai-capture` ends
//! when its descriptor is closed (the device's `Drop`).
//!
//! [`CAP_POINTER`]: user_abi::CAP_POINTER

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use mini_ui::{Rect, Surface};
use user_abi::{CapCursor, CapInfo, CapSpec, CapStatus, ERR_AGAIN, ERR_BAD_ADDRESS, ERR_EXISTS, ERR_LIMIT, ERR_NOT_FOUND, ERR_UNSUPPORTED};

use crate::mm::PageFlags;
use crate::sync::SpinLock;
use crate::user::space;

use super::compositor::Compositor;

/// A recording without a grab for this long belongs to a program that is gone.
const ORPHAN_MS: u64 = 4_000;

/// Rows copied per hold of the lock in [`grab_with`] and [`put`]: the other
/// side waits for it at most this many rows (spin lock, interrupts off).
const GRAB_ROWS: u32 = 32;

/// Largest side of a capture.
const MAX_SIDE: u32 = 16_384;

/// Sessions at once (different rectangles captured at the same time).
const MAX_SESSIONS: usize = 8;

/// Side of the pointer picture handed over / patched in.
const POINTER_SIDE: u32 = 48;

/// Fast check for the compositor hooks — no lock when nothing is captured.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Start time (ms of uptime) of the running recording, for the tray; 0 — none.
static STARTED_MS: AtomicU64 = AtomicU64::new(0);

/// Somebody asked the recorder to stop (hotkey, tray, window).
static STOP_ASKED: AtomicBool = AtomicBool::new(false);

/// Some session wants the compositor to repaint its rectangle once (fills
/// the mirror at start, or after the game-buffer mode left it stale).
static REPAINT: AtomicBool = AtomicBool::new(false);

/// A saved file to announce («Запись сохранена»), shown by [`tick`].
static SAVED: SpinLock<Option<String>> = SpinLock::new(None);

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

/// 29.11 (hw-log21, D2R «полосы в записи при беге и в меню»): the generation
/// of the mirrors. Odd while the desktop composes a frame ([`frame_begin`]);
/// every band written into a mirror adds 2. A grab that saw it change while
/// copying copied half of one desktop frame and half of the next - it copies
/// again ([`grab_with`]).
static MIRROR_GEN: AtomicU64 = AtomicU64::new(0);

/// Copies of a grab before it takes what it has, and how long it waits for
/// the desktop to finish a frame before each.
const GRAB_TRIES: u32 = 4;
const GRAB_WAIT_MS: u64 = 20;

static SESSIONS: SpinLock<Vec<Session>> = SpinLock::new(Vec::new());

/// The recorder's session (`SYS_SCREENCAP`).
static RECORDER: SpinLock<Option<Recorder>> = SpinLock::new(None);

/// The pointer as the display shows it.
static POINTER: SpinLock<PointerShot> = SpinLock::new(PointerShot::NONE);

#[derive(Clone, Copy)]
struct Recorder {
    session: u32,
    pointer: bool,
}

struct Session {
    id: u32,
    /// Captured rectangle in desktop coordinates.
    rect: Rect,
    mirror: Vec<u32>,
    /// Bumped by every change of the mirror or of a patched pointer.
    seq: u64,
    /// Consumers of the session, those that have the pointer patched into
    /// their frames, and those that sample the game buffer ([`set_client`]).
    users: u32,
    pointer_users: u32,
    clients: u32,
    /// The compositor should repaint the rectangle once.
    repaint: bool,
    last_grab_ms: u64,
    grabs: u64,
    started_ms: u64,
    /// 25.11: the captured rectangle is an output shown straight from a
    /// contiguous client buffer - its physical address and pitch
    /// ([`note_direct`]).
    direct: Option<(u64, u32)>,
    /// 29.11: grabs copied again because the desktop drew meanwhile, and
    /// grabs that never got a still frame ([`GRAB_TRIES`]).
    redone: u64,
    torn: u64,
    /// 12.12: what the desktop drew into the mirror since the remote desktop
    /// asked last (`CAP_REMOTE_DAMAGE`), in the session's coordinates;
    /// `None` — nobody asks (the recorder, OBS).
    damage: Option<Damage>,
}

/// Changed parts of a session for `rdpd` (12.12): a few rectangles, merged
/// when they overlap or the list is full; `full` — everything.
struct Damage {
    rects: Vec<Rect>,
    full: bool,
}

impl Damage {
    fn new() -> Option<Self> {
        let mut rects = Vec::new();
        rects.try_reserve_exact(user_abi::REMOTE_DAMAGE_RECTS).ok()?;
        Some(Self { rects, full: true })
    }

    /// Add `part` (no allocation: the list never grows past its capacity —
    /// this runs under the sessions' spin lock).
    fn add(&mut self, part: Rect) {
        if self.full || part.is_empty() {
            return;
        }
        let area = |r: &Rect| u64::from(r.w) * u64::from(r.h);
        // Into a rectangle it overlaps or touches when the union wastes
        // little; else a new entry; a full list takes it into the entry that
        // grows least.
        let mut best: Option<(usize, u64)> = None;
        for (i, r) in self.rects.iter().enumerate() {
            let union = r.union(&part);
            let waste = area(&union).saturating_sub(area(r) + area(&part));
            let touches = part.x <= r.right() && r.x <= part.right() && part.y <= r.bottom() && r.y <= part.bottom();
            if touches && waste <= 64 * 64 {
                self.rects[i] = union;
                return;
            }
            if best.is_none_or(|(_, w)| waste < w) {
                best = Some((i, waste));
            }
        }
        if self.rects.len() < self.rects.capacity() {
            self.rects.push(part);
        } else if let Some((i, _)) = best {
            self.rects[i] = self.rects[i].union(&part);
        } else {
            self.full = true;
        }
    }
}

impl Session {
    /// Every consumer samples the game's buffer: the mirror is not kept.
    fn all_clients(&self) -> bool {
        self.clients > 0 && self.clients >= self.users
    }
}

/// The pointer as the display shows it, for patching into grabbed frames and
/// for [`cursor`].
struct PointerShot {
    /// Already drawn into the composed frames by the compositor.
    drawn: bool,
    visible: bool,
    x: i32,
    y: i32,
    key: usize,
    hot: (u32, u32),
    side: u32,
    /// Number of the picture (bumped with every new picture; 0 — none yet).
    serial: u32,
    /// `0xAARRGGBB` points, `side`×`side`.
    argb: Vec<u32>,
}

impl PointerShot {
    const NONE: Self = Self { drawn: true, visible: false, x: 0, y: 0, key: usize::MAX, hot: (0, 0), side: 0, serial: 0, argb: Vec::new() };

    /// Where the picture is on the desktop.
    fn rect(&self) -> Rect {
        Rect::new(self.x - self.hot.0 as i32, self.y - self.hot.1 as i32, self.side, self.side)
    }

    /// Shown by the display, not in the composed frame.
    fn separate(&self) -> bool {
        self.visible && !self.drawn && !self.argb.is_empty()
    }
}

/// Is a capture running (cheap).
#[inline]
#[must_use]
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Does the screen recorder (`/bin/screenrec`) record now. OBS's sources
/// (`/dev/fossai-capture`) capture for their preview whether OBS records or
/// not — they are not a recording of ours (24.11: no red tray indicator).
#[must_use]
pub fn recording() -> bool {
    STARTED_MS.load(Ordering::Relaxed) != 0
}

/// Seconds since the start of the running recording (tray indicator);
/// `None` — no recording.
#[must_use]
pub fn elapsed_s() -> Option<u64> {
    let started = STARTED_MS.load(Ordering::Relaxed);
    (started != 0).then(|| crate::time::uptime_ms().saturating_sub(started) / 1000)
}

/// Ask the recording program to stop (Win+Alt+R, tray, recorder window).
pub fn request_stop() {
    if recording() {
        STOP_ASKED.store(true, Ordering::Relaxed);
        crate::kprintln!("  capture     : stop requested");
    }
}

/// Compositor hook: the rectangle to repaint once so new mirrors fill.
pub fn take_repaint() -> Option<Rect> {
    if !REPAINT.swap(false, Ordering::Relaxed) {
        return None;
    }
    let mut out = Rect::EMPTY;
    for session in SESSIONS.lock().iter_mut().filter(|session| session.repaint) {
        session.repaint = false;
        out = out.union(&session.rect);
    }
    (!out.is_empty()).then_some(out)
}

/// The desktop composes a frame while this lives ([`frame_begin`]).
pub struct MirrorFrame(bool);

impl Drop for MirrorFrame {
    fn drop(&mut self) {
        if self.0 {
            MIRROR_GEN.fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// Compositor hook around one frame (29.11): the bands of one desktop frame
/// reach the mirrors one by one; a grab waits until the frame is whole
/// instead of copying its top half with the bottom half of the frame before.
#[must_use]
pub fn frame_begin() -> MirrorFrame {
    let on = active();
    if on {
        MIRROR_GEN.fetch_add(1, Ordering::AcqRel);
    }
    MirrorFrame(on)
}

/// The mirror generation once no desktop frame is half written (waits at
/// most [`GRAB_WAIT_MS`]; then the odd one - the copy is checked anyway).
fn settled_gen() -> u64 {
    let stamp = MIRROR_GEN.load(Ordering::Acquire);
    if stamp & 1 == 0 {
        return stamp;
    }
    let until = crate::time::uptime_ms() + GRAB_WAIT_MS;
    loop {
        crate::sched::yield_now();
        core::hint::spin_loop();
        let stamp = MIRROR_GEN.load(Ordering::Acquire);
        if stamp & 1 == 0 || crate::time::uptime_ms() >= until {
            return stamp;
        }
    }
}

/// Compositor hook: `part` (desktop coordinates) now shows the pixels of
/// `src` at `(sx, sy)` — a composed band.
pub fn put(part: Rect, src: &Surface, sx: i32, sy: i32) {
    put_into(part, src, sx, sy, false);
}

/// Compositor hook: `part` shows a directly shown (fullscreen) window's
/// pixels. Sessions whose consumers all sample that window's buffer
/// themselves skip the copy (25.11/26.11).
pub fn put_direct(part: Rect, src: &Surface, sx: i32, sy: i32) {
    put_into(part, src, sx, sy, true);
}

/// Does any session need the directly shown windows copied (cheap check
/// before [`put_direct`]).
#[must_use]
pub fn mirror_direct() -> bool {
    SESSIONS.lock().iter().any(|session| !session.all_clients())
}

fn put_into(part: Rect, src: &Surface, sx: i32, sy: i32, direct: bool) {
    let mut targets = [(0u32, Rect::EMPTY); MAX_SESSIONS];
    let mut count = 0;
    for session in SESSIONS.lock().iter() {
        if count < MAX_SESSIONS && !(direct && session.all_clients()) && !part.intersect(&session.rect).is_empty() {
            targets[count] = (session.id, session.rect);
            count += 1;
        }
    }
    for &(id, rect) in &targets[..count] {
        copy_into(id, rect, part, src, sx, sy);
    }
}

/// The copy goes [`GRAB_ROWS`] rows per hold of the lock (24.11): a whole
/// 2560x1440 frame of a fullscreen game under one hold kept interrupts off
/// for 2.4-3.1 ms every frame (log 17 of Roman's PC). Between holds the
/// session may have ended — then the rest is dropped.
fn copy_into(id: u32, rect: Rect, part: Rect, src: &Surface, sx: i32, sy: i32) {
    let clip = part.intersect(&rect);
    if clip.is_empty() {
        return;
    }
    let (dx, dy) = (clip.x - part.x, clip.y - part.y);
    let (sx, sy) = (sx + dx, sy + dy);
    if sx < 0 || sy < 0 || (sx as u32).saturating_add(clip.w) > src.width() || (sy as u32).saturating_add(clip.h) > src.height() {
        return;
    }
    let width = rect.w as usize;
    let col = (clip.x - rect.x) as usize;
    let mut row = 0;
    while row < clip.h {
        let rows = GRAB_ROWS.min(clip.h - row);
        let mut sessions = SESSIONS.lock();
        let Some(session) = sessions.iter_mut().find(|session| session.id == id) else {
            return;
        };
        for row in row..row + rows {
            let from = &src.row(sy as u32 + row)[sx as usize..sx as usize + clip.w as usize];
            let at = (clip.y - rect.y) as usize + row as usize;
            session.mirror[at * width + col..at * width + col + clip.w as usize].copy_from_slice(from);
        }
        if row + rows >= clip.h {
            session.seq += 1;
            if let Some(damage) = session.damage.as_mut() {
                damage.add(clip.translate(-rect.x, -rect.y));
            }
        }
        // Under the lock, with the band: a grab between two bands sees it.
        MIRROR_GEN.fetch_add(2, Ordering::AcqRel);
        drop(sessions);
        row += rows;
    }
}

/// Compositor hook, once per presented frame: where the pointer is, its
/// picture and whether the compositor drew it into the frame itself.
pub fn note_pointer(pointer: &super::pointer::Pointer, drawn: bool) {
    let (x, y) = pointer.position();
    let visible = pointer.is_visible();
    // The picture changes with the shape and the size («Крупный указатель»).
    let key = pointer.image_key() ^ ((pointer.rect().w as usize) << 20);
    let stale = {
        let shot = POINTER.lock();
        shot.argb.is_empty() || shot.key != key
    };
    // The picture is made outside the lock (an allocation).
    let picture = stale.then(|| pointer.image(POINTER_SIDE));
    let (before, after, moved, old) = {
        let mut shot = POINTER.lock();
        let before = shot.separate().then(|| shot.rect());
        let moved = shot.x != x || shot.y != y || shot.visible != visible || shot.key != key || shot.drawn != drawn;
        let mut old = None;
        if let Some((argb, hot)) = picture {
            old = Some(core::mem::replace(&mut shot.argb, argb));
            shot.hot = hot;
            shot.side = POINTER_SIDE;
            shot.serial = shot.serial.wrapping_add(1).max(1);
        }
        shot.key = key;
        shot.x = x;
        shot.y = y;
        shot.visible = visible;
        shot.drawn = drawn;
        let after = shot.separate().then(|| shot.rect());
        (before, after, moved, old)
    };
    drop(old);
    if !moved || (before.is_none() && after.is_none()) {
        return;
    }
    // Sessions with the pointer patched into their frames have a new frame
    // when the pointer moved over them.
    for session in SESSIONS.lock().iter_mut().filter(|session| session.pointer_users > 0) {
        let over = |spot: Option<Rect>| spot.is_some_and(|spot| !spot.intersect(&session.rect).is_empty());
        if over(before) || over(after) {
            session.seq += 1;
        }
    }
}

/// Desktop tick (every half second): forget a recording whose program is
/// gone, show «Запись сохранена».
pub fn tick(desktop: &mut Compositor) {
    if active() {
        let recorder = *RECORDER.lock();
        let stale = recorder.is_some_and(|recorder| {
            SESSIONS.lock().iter().find(|session| session.id == recorder.session).is_none_or(|session| {
                crate::time::uptime_ms().saturating_sub(session.last_grab_ms) > ORPHAN_MS
            })
        });
        if stale {
            crate::kprintln!("  capture     : the recorder stopped grabbing, capture ended");
            end_recorder();
        }
    }
    remote_tick(desktop);
    let saved = SAVED.lock().take();
    if let Some(path) = saved {
        show_saved(desktop, &path);
    }
}

fn show_saved(desktop: &mut Compositor, path: &str) {
    let name = path.rsplit('/').next().unwrap_or(path);
    let art = super::appicon::tool_art("screenrec").unwrap_or(super::appicon::Art::Glyph(mini_ui::glyphicon::Icon::Camera, mini_ui::paint::Tone::Bad, true));
    let (area, panel_top) = desktop.toast_place();
    let start = alloc::format!("/bin/files {path}");
    if let Some(toast) = super::toast::Toast::notice(
        "Запись экрана",
        "Запись сохранена",
        name,
        "Открыть папку",
        &art,
        start,
        fpk::Rights::ALL,
        area,
        panel_top,
        desktop.scale(),
    ) {
        desktop.show_toast(toast);
        crate::kprintln!("  desktop     : notification 'Запись сохранена' ({path})");
    }
}

/// End the recorder's session (stop, orphan); its grab count.
fn end_recorder() -> u64 {
    let recorder = RECORDER.lock().take();
    STARTED_MS.store(0, Ordering::Relaxed);
    STOP_ASKED.store(false, Ordering::Relaxed);
    let Some(recorder) = recorder else {
        return 0;
    };
    // The session goes on when OBS captures the same monitor (26.11).
    close_session(recorder.session, recorder.pointer, false).unwrap_or_else(|| {
        crate::kprintln!("  capture     : the recording left session {}, its other consumers go on", recorder.session);
        0
    })
}

// ---------------------------------------------------------------------------
// Sessions (26.11)
// ---------------------------------------------------------------------------

/// Start capturing `spec` (or join the session already capturing exactly
/// that rectangle): the session number. `CAP_POINTER` in the flags — this
/// consumer has the pointer patched into its frames.
pub fn open_session(spec: &CapSpec) -> Result<u32, i64> {
    if spec.w == 0 || spec.h == 0 || spec.w > MAX_SIDE || spec.h > MAX_SIDE {
        return Err(ERR_LIMIT);
    }
    let rect = Rect::new(spec.x, spec.y, spec.w, spec.h);
    let pointer = spec.flags & user_abi::CAP_POINTER != 0;
    if let Some(joined) = join(rect, pointer) {
        return Ok(joined);
    }
    // A new mirror, made outside the lock.
    let points = spec.w as usize * spec.h as usize;
    let mut mirror = Vec::new();
    if mirror.try_reserve_exact(points).is_err() {
        return Err(ERR_LIMIT);
    }
    mirror.resize(points, mini_ui::Color::rgb(0, 0, 0).pixel());
    let now = crate::time::uptime_ms();
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    {
        let mut sessions = SESSIONS.lock();
        if !sessions.iter().any(|session| session.rect == rect) {
            if sessions.len() >= MAX_SESSIONS {
                drop(sessions);
                return Err(ERR_LIMIT);
            }
            sessions.push(Session {
                id,
                rect,
                mirror,
                seq: 1,
                users: 1,
                pointer_users: u32::from(pointer),
                clients: 0,
                repaint: true,
                last_grab_ms: now,
                grabs: 0,
                started_ms: now,
                direct: None,
                redone: 0,
                torn: 0,
                damage: None,
            });
            let count = sessions.len();
            drop(sessions);
            REPAINT.store(true, Ordering::Relaxed);
            ACTIVE.store(true, Ordering::Relaxed);
            crate::kprintln!(
                "  capture     : started {}x{} at {},{} ({} fps, pointer {}), session {id} of {count}",
                spec.w,
                spec.h,
                spec.x,
                spec.y,
                spec.fps,
                if pointer { "on" } else { "off" }
            );
            return Ok(id);
        }
    }
    // Somebody started the same rectangle meanwhile.
    drop(mirror);
    join(rect, pointer).ok_or(ERR_NOT_FOUND)
}

/// Join the session of `rect` if there is one.
fn join(rect: Rect, pointer: bool) -> Option<u32> {
    let mut sessions = SESSIONS.lock();
    let session = sessions.iter_mut().find(|session| session.rect == rect)?;
    let stale = session.all_clients();
    session.users += 1;
    if pointer {
        session.pointer_users += 1;
        session.seq += 1;
    }
    // The mirror was not kept while only game-buffer consumers used it.
    if stale {
        session.repaint = true;
        REPAINT.store(true, Ordering::Relaxed);
    }
    let (id, users) = (session.id, session.users);
    drop(sessions);
    crate::kprintln!("  capture     : joined {}x{} at {},{} (session {id}, {users} consumers, no second copy)", rect.w, rect.h, rect.x, rect.y);
    Some(id)
}

/// A consumer leaves the session (`pointer`, `client` — as it was in it).
/// `Some(grabs)` — it was the last one and the session ended.
pub fn close_session(id: u32, pointer: bool, client: bool) -> Option<u64> {
    let mut sessions = SESSIONS.lock();
    let at = sessions.iter().position(|session| session.id == id)?;
    let session = &mut sessions[at];
    let stale = session.all_clients();
    session.users = session.users.saturating_sub(1);
    if pointer {
        session.pointer_users = session.pointer_users.saturating_sub(1);
    }
    if client {
        session.clients = session.clients.saturating_sub(1);
    }
    if session.users > 0 {
        if stale && !session.all_clients() {
            session.repaint = true;
            REPAINT.store(true, Ordering::Relaxed);
        }
        return None;
    }
    let gone = sessions.swap_remove(at);
    ACTIVE.store(!sessions.is_empty(), Ordering::Relaxed);
    drop(sessions);
    if gone.redone > 0 || gone.torn > 0 {
        crate::kprintln!(
            "  capture     : session {id}: {} grab(s) copied again (the desktop drew a frame meanwhile), {} without a still frame",
            gone.redone,
            gone.torn
        );
    }
    let grabs = gone.grabs;
    drop(gone);
    Some(grabs)
}

/// Size of the session; `None` - it is gone.
#[must_use]
pub fn size(id: u32) -> Option<(u32, u32)> {
    SESSIONS.lock().iter().find(|session| session.id == id).map(|session| (session.rect.w, session.rect.h))
}

/// The consumer is alive (a frame was handed without a grab).
pub fn touch(id: u32) {
    if let Some(session) = SESSIONS.lock().iter_mut().find(|session| session.id == id) {
        session.last_grab_ms = crate::time::uptime_ms();
    }
}

/// The session's state for its consumer (`started_ms` — when that consumer
/// started).
pub fn session_status(id: u32, started_ms: u64, out: usize) -> i64 {
    let answer = SESSIONS.lock().iter().find(|session| session.id == id).map_or_else(CapStatus::default, |session| CapStatus {
        active: 1,
        stop_requested: 0,
        w: session.rect.w,
        h: session.rect.h,
        elapsed_ms: crate::time::uptime_ms().saturating_sub(started_ms.max(session.started_ms)),
        seq: session.seq,
    });
    write_out(out, answer)
}

// ---------------------------------------------------------------------------
// SYS_SCREENCAP
// ---------------------------------------------------------------------------

/// `SYS_SCREENCAP` (see the contract in `user_abi`): the recorder.
pub fn syscall(action: usize, a1: usize, a2: usize) -> i64 {
    let recorder = || *RECORDER.lock();
    match action {
        user_abi::CAP_INFO => info(a1),
        user_abi::CAP_START => start(a1),
        user_abi::CAP_GRAB => match recorder() {
            Some(recorder) => grab(recorder.session, a1, a2 as u64, recorder.pointer),
            None => ERR_NOT_FOUND,
        },
        user_abi::CAP_STOP => stop(a1, a2),
        user_abi::CAP_STATUS => status(a1),
        user_abi::CAP_REQUEST_STOP => {
            if !recording() {
                return ERR_NOT_FOUND;
            }
            request_stop();
            0
        }
        user_abi::CAP_WINDOWS => windows(a1, a2),
        // 24.11: «Определить» — number plates on the monitors.
        user_abi::CAP_IDENTIFY => {
            super::identify_monitors(a1 as u64);
            0
        }
        user_abi::CAP_CURSOR => match recorder() {
            Some(recorder) => cursor_at(recorder.session, a1),
            None => ERR_NOT_FOUND,
        },
        // 12.12: did the person at the computer take it back (`lock=1`).
        user_abi::CAP_REMOTE_TAKEN => i64::from(remote_taken()),
        user_abi::CAP_REMOTE_START..=user_abi::CAP_REMOTE_DAMAGE => remote(action, a1, a2),
        _ => ERR_UNSUPPORTED,
    }
}

/// The remote desktop's capture (29.11, `/bin/rdpd`): the second native
/// consumer, next to the recorder, on the same shared sessions.
static REMOTE: SpinLock<Option<Recorder>> = SpinLock::new(None);

/// «who from where» of a remote client that came or left, for [`tick`]:
/// `Some("")` — the session ended.
static REMOTE_NOTE: SpinLock<Option<String>> = SpinLock::new(None);

/// «who from where» of the client connected now (Параметры show it).
static REMOTE_WHO: SpinLock<Option<String>> = SpinLock::new(None);

/// Who is connected to the remote desktop now.
#[must_use]
pub fn remote_client() -> Option<String> {
    REMOTE_WHO.lock().clone()
}

/// 12.12: the person at the computer signed in on the lock screen of a
/// locked remote session (`lock=1`): the session is over for the desktop —
/// no capture, no input, no session screen — until `rdpd` announces the
/// next session (`CAP_REMOTE_STATE` with a name).
static REMOTE_TAKEN: AtomicBool = AtomicBool::new(false);

/// Was the remote session taken over at the computer.
#[must_use]
pub fn remote_taken() -> bool {
    REMOTE_TAKEN.load(Ordering::Relaxed)
}

/// The console signed in during a locked session: end the capture at once
/// (not a frame of the person's desktop leaves) and tell `rdpd`
/// ([`user_abi::CAP_REMOTE_TAKEN`]).
pub(super) fn take_over_remote() {
    REMOTE_TAKEN.store(true, Ordering::Relaxed);
    end_remote();
}


fn remote(action: usize, a1: usize, a2: usize) -> i64 {
    if crate::user::credentials().uid != 0 {
        return user_abi::ERR_PERMISSION;
    }
    let current = *REMOTE.lock();
    match action {
        user_abi::CAP_REMOTE_START => {
            let spec = match read_in::<CapSpec>(a1) {
                Ok(spec) => spec,
                Err(err) => return err,
            };
            if current.is_some() {
                return ERR_EXISTS;
            }
            if remote_taken() {
                return user_abi::ERR_PERMISSION;
            }
            let session = match open_session(&spec) {
                Ok(session) => session,
                Err(err) => return err,
            };
            let pointer = spec.flags & user_abi::CAP_POINTER != 0;
            // 12.12: the session keeps what changed for CAP_REMOTE_DAMAGE
            // (made outside the lock; the first answer is «everything»).
            let damage = Damage::new();
            if let Some(found) = SESSIONS.lock().iter_mut().find(|s| s.id == session) {
                found.damage = damage;
            }
            *REMOTE.lock() = Some(Recorder { session, pointer });
            0
        }
        user_abi::CAP_REMOTE_DAMAGE => {
            let Some(remote) = current else { return ERR_NOT_FOUND };
            let mut answer = user_abi::RemoteDamage::default();
            {
                let mut sessions = SESSIONS.lock();
                let Some(session) = sessions.iter_mut().find(|s| s.id == remote.session) else {
                    return ERR_NOT_FOUND;
                };
                let Some(damage) = session.damage.as_mut() else { return ERR_UNSUPPORTED };
                if damage.full {
                    answer.full = 1;
                } else {
                    for (slot, r) in answer.rects.iter_mut().zip(&damage.rects) {
                        *slot = [r.x, r.y, r.w as i32, r.h as i32];
                    }
                    answer.count = damage.rects.len().min(user_abi::REMOTE_DAMAGE_RECTS) as u32;
                }
                damage.full = false;
                damage.rects.clear();
            }
            let count = i64::from(answer.count);
            let r = write_out(a1, answer);
            if r < 0 { r } else { count }
        }
        user_abi::CAP_REMOTE_GRAB => match current {
            Some(remote) => grab(remote.session, a1, a2 as u64, remote.pointer),
            None => ERR_NOT_FOUND,
        },
        user_abi::CAP_REMOTE_STOP => {
            end_remote();
            0
        }
        user_abi::CAP_REMOTE_CURSOR => match current {
            Some(remote) => cursor_at(remote.session, a1),
            None => ERR_NOT_FOUND,
        },
        // 11.12: the session's own screen of the client's size.
        user_abi::CAP_REMOTE_SCREEN => {
            let screen = match read_in::<user_abi::RemoteScreen>(a1) {
                Ok(screen) => screen,
                Err(err) => return err,
            };
            if screen.count as usize > screen.outputs.len() {
                return user_abi::ERR_LIMIT;
            }
            let rects: Vec<Rect> = screen.outputs[..screen.count as usize]
                .iter()
                .map(|&[x, y, w, h]| Rect::new(x, y, w.max(0) as u32, h.max(0) as u32))
                .collect();
            if !rects.is_empty() && remote_taken() {
                return user_abi::ERR_PERMISSION;
            }
            super::request_remote_screen((!rects.is_empty()).then_some(rects));
            0
        }
        _ => {
            if a2 > 256 || (a2 > 0 && !space::user_can(a1, a2, PageFlags::READ)) {
                return ERR_BAD_ADDRESS;
            }
            // SAFETY: readable range of the program, checked above.
            let bytes = if a2 == 0 { &[][..] } else { unsafe { core::slice::from_raw_parts(a1 as *const u8, a2) } };
            let text = String::from_utf8_lossy(bytes).into_owned();
            crate::kprintln!("  remote      : {}", if text.is_empty() { "session ended" } else { text.as_str() });
            if !text.is_empty() {
                REMOTE_TAKEN.store(false, Ordering::Relaxed);
            }
            *REMOTE_WHO.lock() = (!text.is_empty()).then(|| text.clone());
            *REMOTE_NOTE.lock() = Some(text);
            0
        }
    }
}

fn end_remote() {
    if let Some(remote) = REMOTE.lock().take() {
        let damage = SESSIONS.lock().iter_mut().find(|s| s.id == remote.session).and_then(|s| s.damage.take());
        drop(damage);
        close_session(remote.session, remote.pointer, false);
    }
}

/// Desktop ticks a session screen has been up without the capture.
static SCREEN_ORPHAN_TICKS: AtomicU32 = AtomicU32::new(0);

/// The desktop tick part of the remote capture: forget a dead `rdpd`, tell
/// the person at the machine that the screen is shown remotely.
fn remote_tick(desktop: &mut Compositor) {
    let remote = *REMOTE.lock();
    // 11.12: a session screen without a capture for 10 s (`rdpd` gone
    // between the switch and its capture) - the monitors back.
    if remote.is_none() && desktop.remote_screen() {
        if SCREEN_ORPHAN_TICKS.fetch_add(1, Ordering::Relaxed) + 1 >= 20 {
            SCREEN_ORPHAN_TICKS.store(0, Ordering::Relaxed);
            crate::kprintln!("  capture     : a remote session screen without its capture, monitors back");
            super::request_remote_screen(None);
        }
    } else {
        SCREEN_ORPHAN_TICKS.store(0, Ordering::Relaxed);
    }
    if let Some(remote) = remote {
        let stale = SESSIONS
            .lock()
            .iter()
            .find(|session| session.id == remote.session)
            .is_none_or(|session| crate::time::uptime_ms().saturating_sub(session.last_grab_ms) > ORPHAN_MS);
        if stale {
            crate::kprintln!("  capture     : the remote desktop stopped grabbing, capture ended");
            end_remote();
            // 11.12: `rdpd` died with the session's screen up - the monitors back.
            if desktop.remote_screen() {
                super::request_remote_screen(None);
            }
        }
    }
    let note = REMOTE_NOTE.lock().take();
    let Some(text) = note else { return };
    let art = super::appicon::Art::Glyph(mini_ui::glyphicon::Icon::Display, mini_ui::paint::Tone::Accent, true);
    let (area, panel_top) = desktop.toast_place();
    let (heading, body) = if text.is_empty() {
        ("Удалённый сеанс завершён", String::from("Экран больше не показывается по сети"))
    } else {
        ("К компьютеру подключились", alloc::format!("{text} видит экран и управляет им"))
    };
    if let Some(toast) = super::toast::Toast::notice(
        "Удалённый рабочий стол",
        heading,
        &body,
        "Параметры",
        &art,
        String::from("/bin/admin --settings remote"),
        fpk::Rights::ALL,
        area,
        panel_top,
        desktop.scale(),
    ) {
        // Someone else sees the screen: said even with «Не беспокоить» on.
        desktop.show_toast(toast.important());
    }
}

/// Write a plain `#[repr(C)]` answer into the program.
fn write_out<T: Copy>(ptr: usize, value: T) -> i64 {
    if ptr % align_of::<T>() != 0 || !space::user_can(ptr, size_of::<T>(), PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    // SAFETY: aligned and checked against the program's page tables for write.
    unsafe { core::ptr::write(ptr as *mut T, value) };
    0
}

/// Read a plain `#[repr(C)]` argument from the program.
fn read_in<T: Copy>(ptr: usize) -> Result<T, i64> {
    if ptr % align_of::<T>() != 0 || !space::user_can(ptr, size_of::<T>(), PageFlags::READ) {
        return Err(ERR_BAD_ADDRESS);
    }
    // SAFETY: aligned and readable, checked above.
    Ok(unsafe { core::ptr::read(ptr as *const T) })
}

fn info(out: usize) -> i64 {
    let Some(rects) = super::with_desktop(|desktop| desktop.output_rects().to_vec()) else {
        return ERR_AGAIN;
    };
    let mut answer = CapInfo { count: rects.len().min(8) as u32, format: mini_ui::format_code(), ..CapInfo::default() };
    let mut union = Rect::EMPTY;
    for (index, rect) in rects.iter().take(8).enumerate() {
        answer.outputs[index] = [rect.x, rect.y, rect.w as i32, rect.h as i32];
        union = if union.is_empty() { *rect } else { union.union(rect) };
    }
    answer.desk_w = union.right().max(0) as u32;
    answer.desk_h = union.bottom().max(0) as u32;
    write_out(out, answer)
}

/// The recorder starts.
fn start(ptr: usize) -> i64 {
    let spec = match read_in::<CapSpec>(ptr) {
        Ok(spec) => spec,
        Err(err) => return err,
    };
    if RECORDER.lock().is_some() {
        return ERR_EXISTS;
    }
    let session = match open_session(&spec) {
        Ok(session) => session,
        Err(err) => return err,
    };
    let pointer = spec.flags & user_abi::CAP_POINTER != 0;
    {
        let mut recorder = RECORDER.lock();
        if recorder.is_some() {
            drop(recorder);
            close_session(session, pointer, false);
            return ERR_EXISTS;
        }
        *recorder = Some(Recorder { session, pointer });
    }
    STOP_ASKED.store(false, Ordering::Relaxed);
    STARTED_MS.store(crate::time::uptime_ms().max(1), Ordering::Relaxed);
    // The panel shows the red indicator and the mirror fills at the next
    // desktop tick (half a second at most).
    0
}

/// Where a grab puts the frame: the program's buffer ([`grab`]) or a slot of
/// the dma-buf ring of `/dev/fossai-capture` (25.11, OBS on the GPU).
pub trait FrameSink {
    /// `points` are rows `first..` of the frame, `width` points each.
    fn put_rows(&mut self, first: u32, width: u32, points: &[u32]);
    /// The point at `(x, y)` of the frame (the pointer patch).
    fn point(&mut self, x: u32, y: u32) -> &mut u32;
}

/// The program's own buffer, rows packed.
struct SliceSink<'a> {
    out: &'a mut [u32],
    width: usize,
}

impl FrameSink for SliceSink<'_> {
    fn put_rows(&mut self, first: u32, width: u32, points: &[u32]) {
        let from = first as usize * width as usize;
        self.out[from..from + points.len()].copy_from_slice(points);
    }
    fn point(&mut self, x: u32, y: u32) -> &mut u32 {
        &mut self.out[y as usize * self.width + x as usize]
    }
}

/// Copy the session's mirror into the program's buffer `buf`, the pointer
/// patched in when `pointer`.
pub fn grab(id: u32, buf: usize, have: u64, pointer: bool) -> i64 {
    grab_with(id, have, pointer, |w, h| {
        let bytes = w as usize * h as usize * 4;
        if buf % 4 != 0 || !space::user_can(buf, bytes, PageFlags::WRITE) {
            return Err(ERR_BAD_ADDRESS);
        }
        // SAFETY: the whole buffer is the program's, writable, aligned (checked).
        let out = unsafe { core::slice::from_raw_parts_mut(buf as *mut u32, w as usize * h as usize) };
        Ok(SliceSink { out, width: w as usize })
    })
}

/// A grab of session `id` into any sink: nothing when the mirror still has
/// frame `have` (the answer is that number), else the mirror goes to the
/// sink `make` builds for the size, the pointer patched in when `pointer`.
/// The answer is the frame number or a native error.
pub fn grab_with<S: FrameSink>(id: u32, have: u64, pointer: bool, make: impl FnOnce(u32, u32) -> Result<S, i64>) -> i64 {
    let (rect, seq) = {
        let mut sessions = SESSIONS.lock();
        let Some(session) = sessions.iter_mut().find(|session| session.id == id) else {
            return ERR_NOT_FOUND;
        };
        session.last_grab_ms = crate::time::uptime_ms();
        (session.rect, session.seq)
    };
    if seq == have {
        return seq as i64;
    }
    let (w, h) = (rect.w, rect.h);
    let mut out = match make(w, h) {
        Ok(out) => out,
        Err(err) => return err,
    };
    // 29.11: copied again when the desktop wrote the mirror meanwhile (the
    // lock is let go every GRAB_ROWS rows) - else the top of the frame is
    // one desktop frame and the bottom the next: the stripes of hw-log21.
    let mut seq = seq;
    let mut redone = 0;
    let mut still = false;
    for _ in 0..GRAB_TRIES {
        let stamp = settled_gen();
        let mut row = 0;
        while row < h {
            let rows = GRAB_ROWS.min(h - row);
            let sessions = SESSIONS.lock();
            let Some(session) = sessions.iter().find(|session| session.id == id) else {
                return ERR_NOT_FOUND;
            };
            let from = row as usize * w as usize;
            let to = from + rows as usize * w as usize;
            out.put_rows(row, w, &session.mirror[from..to]);
            seq = session.seq;
            drop(sessions);
            row += rows;
        }
        if stamp & 1 == 0 && MIRROR_GEN.load(Ordering::Acquire) == stamp {
            still = true;
            break;
        }
        redone += 1;
    }
    if let Some(session) = SESSIONS.lock().iter_mut().find(|session| session.id == id) {
        session.grabs += 1;
        session.redone += u64::from(redone.min(GRAB_TRIES - 1));
        session.torn += u64::from(!still);
    }
    if pointer {
        patch_pointer(&mut out, rect);
    }
    seq as i64
}

/// The pointer shown by the display, drawn into a grabbed frame of `rect`.
fn patch_pointer<S: FrameSink>(out: &mut S, rect: Rect) {
    let shot = POINTER.lock();
    if !shot.separate() {
        return;
    }
    let left = shot.x - shot.hot.0 as i32 - rect.x;
    let top = shot.y - shot.hot.1 as i32 - rect.y;
    let side = shot.side as i32;
    for py in 0..side {
        let y = top + py;
        if y < 0 || y >= rect.h as i32 {
            continue;
        }
        for px in 0..side {
            let x = left + px;
            if x < 0 || x >= rect.w as i32 {
                continue;
            }
            let argb = shot.argb[(py * side + px) as usize];
            let alpha = (argb >> 24) as u8;
            if alpha == 0 {
                continue;
            }
            let color = mini_ui::Color::rgb((argb >> 16) as u8, (argb >> 8) as u8, argb as u8).pixel();
            let at = out.point(x as u32, y as u32);
            *at = if alpha == 255 { color } else { blend(*at, color, alpha) };
        }
    }
}

/// The pointer over session `id` (26.11): place relative to the captured
/// rectangle, hotspot, flags, and the picture copied into `args.image` when
/// the caller's `have_serial` is old and there is room.
pub fn cursor(id: u32, args: &mut CapCursor) -> i64 {
    let Some((rx, ry)) = SESSIONS.lock().iter().find(|session| session.id == id).map(|session| (session.rect.x, session.rect.y)) else {
        return ERR_NOT_FOUND;
    };
    let shot = POINTER.lock();
    let mut flags = 0;
    if shot.visible {
        flags |= user_abi::CAP_CURSOR_VISIBLE;
    }
    if shot.drawn {
        flags |= user_abi::CAP_CURSOR_IN_FRAME;
    }
    args.serial = shot.serial;
    args.x = shot.x - shot.hot.0 as i32 - rx;
    args.y = shot.y - shot.hot.1 as i32 - ry;
    args.hot_x = shot.hot.0;
    args.hot_y = shot.hot.1;
    args.width = shot.side;
    args.height = shot.side;
    let bytes = shot.argb.len() * 4;
    let image = args.image as usize;
    if image != 0 && bytes > 0 && args.have_serial != shot.serial && args.image_len as usize >= bytes {
        if image % 4 != 0 || !space::user_can(image, bytes, PageFlags::WRITE) {
            return ERR_BAD_ADDRESS;
        }
        // SAFETY: the program's writable range of `bytes`, checked above.
        unsafe { core::ptr::copy_nonoverlapping(shot.argb.as_ptr(), image as *mut u32, shot.argb.len()) };
        flags |= user_abi::CAP_CURSOR_IMAGE;
    }
    args.flags = flags;
    0
}

/// [`cursor`] with the argument in the program (`SYS_SCREENCAP`).
fn cursor_at(id: u32, ptr: usize) -> i64 {
    let mut args = match read_in::<CapCursor>(ptr) {
        Ok(args) => args,
        Err(err) => return err,
    };
    let answer = cursor(id, &mut args);
    if answer < 0 {
        return answer;
    }
    write_out(ptr, args)
}

// ---------------------------------------------------------------------------
// 25.11: a fullscreen game's own buffer for OBS (zero copy)
// ---------------------------------------------------------------------------

/// Desktop hook, every presented frame while captures run: the outputs
/// shown straight from a client buffer - `(output rect, physical address,
/// pitch)`. A session whose rectangle is exactly one of them remembers it.
pub fn note_direct(sources: &[(Rect, u64, u32)]) {
    for session in SESSIONS.lock().iter_mut() {
        session.direct = sources.iter().find(|(rect, _, _)| *rect == session.rect).map(|&(_, phys, pitch)| (phys, pitch));
    }
}

/// The session's rectangle is an output shown straight from one contiguous
/// client buffer now: its physical address and pitch.
#[must_use]
pub fn direct_source(id: u32) -> Option<(u64, u32)> {
    SESSIONS.lock().iter().find(|session| session.id == id).and_then(|session| session.direct)
}

/// A consumer of session `id` samples the client buffer ([`direct_source`])
/// from now on, or stops sampling it (the caller sends changes only). When
/// all consumers sample it the desktop does not copy that window into the
/// mirror; when one stops, the mirror is repainted whole once.
pub fn set_client(id: u32, on: bool) {
    let mut sessions = SESSIONS.lock();
    let Some(session) = sessions.iter_mut().find(|session| session.id == id) else {
        return;
    };
    let was = session.all_clients();
    if on {
        session.clients += 1;
    } else {
        session.clients = session.clients.saturating_sub(1);
    }
    let now = session.all_clients();
    if was && !now {
        session.repaint = true;
        REPAINT.store(true, Ordering::Relaxed);
    }
    drop(sessions);
    crate::kprintln!(
        "  capture     : {} (session {id})",
        if on { "the source samples the fullscreen window's buffer (no copy)" } else { "the source takes composed frames again" }
    );
}

// ---------------------------------------------------------------------------
// 27.11 (hw-log20): the game buffer a source samples is not the game's to draw
// into until the source moves on
// ---------------------------------------------------------------------------

/// Game buffers handed to a source by `FRAME`: `(consumer key, physical
/// address, length, ms of uptime when handed or last named busy)`. The one
/// handed last, and (29.11) those the source says it may still sample.
static GAME_HELD: SpinLock<Vec<(usize, u64, u64, u64)>> = SpinLock::new(Vec::new());

/// A held buffer is let go after this long without the next `FRAME` (a
/// source that stopped asking must not keep a game's buffer forever).
const GAME_HOLD_MS: u64 = 250;

/// Consumer `key` samples the game buffer `(phys, len)` from now on (`None`
/// - no game buffer any more). Until its next `FRAME` the Wayland server
/// does not give that buffer back to the game ([`game_held`]).
///
/// hw-log20 (D2R at 160-180 fps under OBS, «картинка трясётся»): the
/// display refused flips, the desktop showed the game by a copy and gave
/// every buffer back as soon as the next one came; OBS sampled «the game's
/// buffer» 30 times a second while the game was already drawing a newer
/// frame into it - frames out of order and half drawn in the preview and
/// the recording.
///
/// 29.11 (hw-log21, «полосы» in D2R recorded by OBS): «until the next
/// `FRAME`» was not enough - OBS's render thread samples the texture on its
/// own clock, and the GPU later still: a buffer handed at one `FRAME` was
/// often drawn by OBS just before the next `FRAME` let it go, and the game
/// drew its next frame into it under OBS's sampling. Buffers listed in
/// `busy` (first physical frames; OBS names the textures its render thread
/// used in the last frames) stay held as well.
pub fn hold_game(key: usize, buffer: Option<(u64, u64)>, busy: &[u64]) {
    let now = crate::time::uptime_ms();
    let mut held = GAME_HELD.lock();
    held.retain_mut(|entry| {
        if entry.0 != key || Some(entry.1) == buffer.map(|(phys, _)| phys) {
            return entry.0 != key;
        }
        let keep = busy.contains(&entry.1);
        if keep {
            entry.3 = now;
        }
        keep
    });
    if let Some((phys, len)) = buffer {
        held.push((key, phys, len, now));
    }
}

/// May a source still sample the client buffer at `phys` (`len` bytes)?
/// Held by [`hold_game`], or it is the directly shown buffer of a session
/// whose source samples game buffers (the desktop notes the new buffer of
/// the window only with its next frame - a `FRAME` in between hands the one
/// noted). The Wayland server keeps such a buffer from the client.
#[must_use]
pub fn game_held(phys: u64, len: u64) -> bool {
    if !active() {
        return false;
    }
    let overlaps = |p: u64, l: u64| phys < p.saturating_add(l) && p < phys.saturating_add(len);
    let now = crate::time::uptime_ms();
    if GAME_HELD.lock().iter().any(|&(_, p, l, since)| now.saturating_sub(since) < GAME_HOLD_MS && overlaps(p, l)) {
        return true;
    }
    SESSIONS.lock().iter().any(|session| {
        session.clients > 0 && session.direct.is_some_and(|(p, pitch)| overlaps(p, u64::from(pitch) * u64::from(session.rect.h)))
    })
}

/// `over` on `under` with `alpha` (channel-wise, format-agnostic).
fn blend(under: u32, over: u32, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let mut out = 0xFF00_0000;
    for shift in [0, 8, 16] {
        let u = (under >> shift) & 0xFF;
        let o = (over >> shift) & 0xFF;
        out |= ((o * a + u * (255 - a)) / 255) << shift;
    }
    out
}

/// The recorder stops (`ptr`/`len` — the saved file).
fn stop(ptr: usize, len: usize) -> i64 {
    if !recording() {
        return ERR_NOT_FOUND;
    }
    let grabs = end_recorder();
    if len > 0 && len <= 4096 && space::user_can(ptr, len, PageFlags::READ) {
        // SAFETY: readable range of the program, checked above.
        let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
        if let Ok(path) = core::str::from_utf8(bytes) {
            crate::kprintln!("  capture     : stopped after {grabs} grab(s), saved {path}");
            *SAVED.lock() = Some(String::from(path));
        }
    } else {
        crate::kprintln!("  capture     : stopped after {grabs} grab(s)");
    }
    0
}

/// The recorder's state.
fn status(out: usize) -> i64 {
    let recorder = *RECORDER.lock();
    let Some(recorder) = recorder else {
        return write_out(out, CapStatus::default());
    };
    let answer = SESSIONS.lock().iter().find(|session| session.id == recorder.session).map_or_else(CapStatus::default, |session| CapStatus {
        active: 1,
        stop_requested: u32::from(STOP_ASKED.load(Ordering::Relaxed)),
        w: session.rect.w,
        h: session.rect.h,
        elapsed_ms: crate::time::uptime_ms().saturating_sub(STARTED_MS.load(Ordering::Relaxed)),
        seq: session.seq,
    });
    write_out(out, answer)
}

/// Windows top first: `x\ty\tw\th\tname\n`.
fn windows(buf: usize, len: usize) -> i64 {
    if len == 0 || !space::user_can(buf, len, PageFlags::WRITE) {
        return ERR_BAD_ADDRESS;
    }
    let Some(text) = super::with_desktop(|desktop| {
        let mut text = String::new();
        let mut index = 0;
        let mut apps = Vec::new();
        while let Some(app) = desktop.app_at(index) {
            apps.push(app);
            index += 1;
        }
        for app in apps.into_iter().rev() {
            if desktop.is_minimized(app) {
                continue;
            }
            let (Some(rect), Some(name)) = (desktop.rect_of(app), desktop.caption_of(app)) else {
                continue;
            };
            let name = name.replace(['\t', '\n'], " ");
            text.push_str(&alloc::format!("{}\t{}\t{}\t{}\t{name}\n", rect.x, rect.y, rect.w, rect.h));
        }
        text
    }) else {
        return ERR_AGAIN;
    };
    let n = text.len().min(len);
    // SAFETY: writable range of the program, checked above.
    unsafe { core::ptr::copy_nonoverlapping(text.as_ptr(), buf as *mut u8, n) };
    n as i64
}
