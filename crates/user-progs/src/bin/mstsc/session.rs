//! The session window: the socket, the protocol, the remote picture, input,
//! the certificate question, the full-screen connection bar and the sound
//! thread.
//!
//! 13.12: the picture is drawn straight from the client's frame (with the
//! graphics pipeline — the server's surface itself) into the window, only
//! the rectangles that changed, row copies when not scaled; `mstsc: stats`
//! every 5 s (frames per second, KB per frame, decode/present time, delay).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use mini_ui::draw;
use mini_ui::iconset::{self, Fi};
use mini_ui::paint::{self, Ctx, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Color, Rect, Scale, Surface, theme};
use rdp_client::certinfo::{self, CertInfo};
use rdp_client::pdu::{Input, PTR_BUTTON1, PTR_BUTTON2, PTR_BUTTON3, PTR_DOWN, PTR_MOVE};
use rdp_client::rdpfile::RdpFile;
use rdp_client::{Client, Closed, Config, Event, Security, Wrap};
use user_abi::{ERR_AGAIN, ERR_IN_PROGRESS, POLL_IN, POLL_OUT, PollFd, SOCKCTL_CONNECT, SockInfo};
use user_progs::app;
use user_progs::{Window, monotonic_ms, poll, println, read, sock_info, sockctl, sockfd, write};

use crate::keys;
use crate::{Ended, wrap};

/// How long a TCP connection may take.
const CONNECT_MS: u64 = 15_000;

// ---------------------------------------------------------------------------
// Sound: a ring the session fills and a thread that feeds the card
// ---------------------------------------------------------------------------

const RING: usize = 48_000 * 4;

struct Ring {
    data: UnsafeCell<[u8; RING]>,
    head: AtomicUsize,
    tail: AtomicUsize,
    dead: AtomicBool,
    started: AtomicBool,
}

// SAFETY: one producer (the session) writes bytes between `tail` and `head`
// it owns, one consumer (the sound thread) reads the rest; the indices are
// atomics, and a byte is read only after `head` moved past it.
unsafe impl Sync for Ring {}

static SOUND: Ring = Ring {
    data: UnsafeCell::new([0; RING]),
    head: AtomicUsize::new(0),
    tail: AtomicUsize::new(0),
    dead: AtomicBool::new(false),
    started: AtomicBool::new(false),
};

/// The sound thread: no allocation here (the program's heap has no lock).
extern "C" fn sound_thread(_: usize) -> ! {
    loop {
        let head = SOUND.head.load(Ordering::Acquire);
        let tail = SOUND.tail.load(Ordering::Relaxed);
        let available = head - tail;
        if available < 4 {
            user_progs::sleep_ms(4);
            continue;
        }
        let start = tail % RING;
        let len = available.min(RING - start).min(4_800) & !3;
        // SAFETY: bytes `start..start+len` were written before `head` moved
        // past them and the producer does not touch them until `tail` does.
        let bytes = unsafe { core::slice::from_raw_parts(SOUND.data.get().cast::<u8>().add(start), len) };
        let taken = user_progs::sound_write(bytes);
        if taken > 0 {
            SOUND.tail.store(tail + taken as usize, Ordering::Release);
        } else if taken != ERR_AGAIN {
            SOUND.dead.store(true, Ordering::Relaxed);
            user_progs::thread_exit(0);
        }
    }
}

fn play(pcm: &[u8]) {
    if SOUND.dead.load(Ordering::Relaxed) {
        return;
    }
    if !SOUND.started.swap(true, Ordering::Relaxed) {
        if user_progs::thread_create(sound_thread, 0, 64 * 1024).is_none() {
            SOUND.dead.store(true, Ordering::Relaxed);
            println("mstsc: sound: no thread, sound off");
            return;
        }
        println("mstsc: sound: playing the remote computer's sound");
    }
    let head = SOUND.head.load(Ordering::Relaxed);
    let tail = SOUND.tail.load(Ordering::Acquire);
    let free = RING - (head - tail);
    let n = pcm.len().min(free) & !3;
    for (i, &b) in pcm[..n].iter().enumerate() {
        // SAFETY: these bytes are past `head`: the consumer does not read them.
        unsafe { SOUND.data.get().cast::<u8>().add((head + i) % RING).write(b) };
    }
    SOUND.head.store(head + n, Ordering::Release);
}

// ---------------------------------------------------------------------------
// The socket
// ---------------------------------------------------------------------------

struct Net {
    fd: i64,
    pending: Vec<u8>,
    /// Bytes read from the socket (statistics).
    received: u64,
}

enum Io {
    Fine,
    Ended,
}

impl Net {
    fn info(&self) -> Option<SockInfo> {
        let mut out = SockInfo::default();
        (sock_info(self.fd, &mut out) == 0).then_some(out)
    }

    fn pump(&mut self, client: &mut Client, buffer: &mut [u8]) -> Io {
        for _ in 0..64 {
            self.pending.extend_from_slice(&client.take_outgoing());
            while !self.pending.is_empty() {
                let wrote = write(self.fd, &self.pending);
                if wrote > 0 {
                    self.pending.drain(..wrote as usize);
                } else if wrote == ERR_AGAIN {
                    break;
                } else {
                    client.eof();
                    return Io::Ended;
                }
            }
            let got = read(self.fd, buffer);
            if got > 0 {
                self.received += got as u64;
                client.feed(&buffer[..got as usize]);
                continue;
            }
            if got != ERR_AGAIN && self.info().is_none_or(|info| info.reset != 0 || info.peer_closed != 0) {
                self.pending.extend_from_slice(&client.take_outgoing());
                client.eof();
                return Io::Ended;
            }
            break;
        }
        self.pending.extend_from_slice(&client.take_outgoing());
        if !self.pending.is_empty() {
            let wrote = write(self.fd, &self.pending);
            if wrote > 0 {
                self.pending.drain(..wrote as usize);
            }
        }
        Io::Fine
    }

    fn close(self) {
        let _ = user_progs::close(self.fd);
    }
}

/// `a.b.c.d` → address (host order of `user_progs::connect`: big-endian value).
fn parse_ipv4(text: &str) -> Option<u32> {
    let mut parts = text.split('.');
    let mut value = 0u32;
    for _ in 0..4 {
        value = (value << 8) | u32::from(parts.next()?.parse::<u8>().ok()?);
    }
    parts.next().is_none().then_some(value)
}

// ---------------------------------------------------------------------------
// The session
// ---------------------------------------------------------------------------

enum Stage {
    Connecting { fd: i64, deadline: u64 },
    Rdp { net: Net, client: Client },
    Lost,
}

enum Prompt {
    Certificate { info: CertInfo, changed: bool, remember: bool, yes: bool },
    /// The session was cut: reconnect or close.
    Lost { text: String, reconnect: bool },
}

struct Session {
    file: RdpFile,
    password: String,
    host: String,
    port: u16,
    address: u32,
    wrap: Wrap,
    /// Tries left after a server closed before answering at all.
    unanswered_retries: u8,
    stage: Stage,
    prompt: Option<Prompt>,
    status: Option<String>,
    remote: (u16, u16),
    /// The last picture after the session was cut (while connected the
    /// client's frame is drawn directly).
    frame: Vec<u32>,
    have_frame: bool,
    /// Remote rectangles changed and not yet in the window.
    dirty: Vec<Rect>,
    full_redraw: bool,
    fullscreen: bool,
    bar: Bar,
    /// Redraw the bar (a button lit, the pin turned).
    bar_dirty: bool,
    /// The bar's buttons were logged (for the test stand) since it last
    /// came out.
    bar_logged: core::cell::Cell<bool>,
    /// Where the picture lies in the window (logged when it changes: the
    /// test stand compares it with the screen).
    last_view: Rect,
    meter: Meter,
    /// When this turn first read bytes that changed the picture (µs).
    turn_started: u64,
    /// The server's time of day of each pipeline frame decoded this turn.
    stamps: Vec<u32>,
    mouse: (i32, i32),
    buttons: u32,
    pressed: Vec<(u8, bool)>,
    ctrl: bool,
    alt: bool,
    clip_seq: u32,
    /// The text last exchanged with the remote computer: a change of our
    /// clipboard to the same text (the remote one coming back, or a server
    /// on this very computer) is not offered again.
    clip_text: String,
    ended: Option<Ended>,
    updates: u64,
    cert_sha: String,
    /// The certificate the person accepted in this session: the automatic
    /// reconnection without the graphics pipeline does not ask again.
    trusted_sha: String,
    /// The graphics pipeline's channel opened then (monotonic ms), 0 — not;
    /// and when the server confirmed its capabilities.
    gfx_open_at: u64,
    gfx_confirmed_at: u64,
    /// The pipeline failed once: this session runs on bitmap updates.
    gfx_fell_back: bool,
    /// When the pipeline's health line was last printed, and what it said.
    gfx_report_at: u64,
    gfx_reported: rdp_client::GfxHealth,
}

/// No pixels from the graphics pipeline this long after the server confirmed
/// its capabilities: a black screen — fall back.
const GFX_NOTHING_MS: u64 = 8_000;
/// No confirmation at all this long after the channel opened (a new
/// Windows session may take a while to come up).
const GFX_UNCONFIRMED_MS: u64 = 15_000;
/// Or this many errors with fewer pieces drawn than that.
const GFX_ERRORS: u64 = 200;

/// Base64 (for the `/gfxdump` lines of the log).
fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Add a changed rectangle; many of them become their bounding box.
fn add_dirty(list: &mut Vec<Rect>, r: Rect) {
    if r.is_empty() {
        return;
    }
    for d in list.iter_mut() {
        if d.intersect(&r) == r {
            return;
        }
        // Overlapping or close: one rectangle if it wastes little.
        let u = d.union(&r);
        if !d.intersect(&r).is_empty() || u64::from(u.w) * u64::from(u.h) <= u64::from(d.w) * u64::from(d.h) + u64::from(r.w) * u64::from(r.h) + 4096 {
            *d = u;
            return;
        }
    }
    list.push(r);
    if list.len() > 12 {
        let b = list.iter().fold(Rect::EMPTY, |a, d| a.union(d));
        list.clear();
        list.push(b);
    }
}

// ---------------------------------------------------------------------------
// Statistics
// ---------------------------------------------------------------------------

/// Microseconds of the monotonic clock.
fn now_us() -> u64 {
    user_progs::clock(user_abi::CLOCK_MONOTONIC).map_or(0, |t| t.seconds * 1_000_000 + u64::from(t.nanos) / 1_000)
}

/// Milliseconds since midnight UTC (what the server stamps frames with).
fn ms_of_day() -> u32 {
    user_progs::clock(user_abi::CLOCK_REALTIME).map_or(0, |t| ((t.seconds % 86_400) * 1_000 + u64::from(t.nanos) / 1_000_000) as u32)
}

#[derive(Clone, Copy, Default)]
struct Counts {
    /// Pictures shown (window commits with remote changes).
    shown: u64,
    /// Frames of the graphics pipeline.
    gfx_frames: u64,
    bytes: u64,
    /// Time in the protocol (TLS, parsing, decoding), µs.
    decode_us: u64,
    /// Time copying into the window and committing, µs.
    present_us: u64,
    /// Bytes read → picture shown, µs.
    delay_sum: u64,
    delay_max: u64,
    delay_n: u64,
    /// Server's Start Frame → shown, ms (meaningful on the same clock).
    e2e_sum: u64,
    e2e_max: u64,
    e2e_n: u64,
}

impl Counts {
    fn add(&mut self, o: &Self) {
        self.shown += o.shown;
        self.gfx_frames += o.gfx_frames;
        self.bytes += o.bytes;
        self.decode_us += o.decode_us;
        self.present_us += o.present_us;
        self.delay_sum += o.delay_sum;
        self.delay_max = self.delay_max.max(o.delay_max);
        self.delay_n += o.delay_n;
        self.e2e_sum += o.e2e_sum;
        self.e2e_max = self.e2e_max.max(o.e2e_max);
        self.e2e_n += o.e2e_n;
    }

    fn line(&self, ms: u64, graphics: &str) -> String {
        let secs = (ms as f32 / 1000.0).max(0.001);
        let frames = self.shown.max(1) as f32;
        let mut text = format!(
            "{:.1} fps, {:.1} KB/frame, {:.1} Mbit/s, decode {:.1} ms/frame, present {:.1} ms/frame",
            self.shown as f32 / secs,
            self.bytes as f32 / 1024.0 / frames,
            self.bytes as f32 * 8.0 / 1_000_000.0 / secs,
            self.decode_us as f32 / 1000.0 / frames,
            self.present_us as f32 / 1000.0 / frames,
        );
        if self.delay_n > 0 {
            text.push_str(&format!(", delay {} ms avg {} max", self.delay_sum / self.delay_n / 1000, self.delay_max / 1000));
        }
        if self.gfx_frames > 0 {
            text.push_str(&format!(", gfx {:.1} frames/s", self.gfx_frames as f32 / secs));
        }
        if self.e2e_n > 0 {
            text.push_str(&format!(", server->screen {} ms avg {} max", self.e2e_sum / self.e2e_n, self.e2e_max));
        }
        text.push_str(&format!("; {graphics}"));
        text
    }
}

#[derive(Default)]
struct Meter {
    started: u64,
    period_start: u64,
    period: Counts,
    total: Counts,
    /// For the connection bar: the last period's numbers.
    last_fps: f32,
    /// Bytes read → picture shown (this computer's part of the delay).
    last_delay_ms: u64,
    /// The server's Start Frame → shown: only as good as the two clocks.
    last_e2e_ms: Option<u64>,
    last_kbps: f32,
}

impl Meter {
    /// A period of 5 s is over: print it, start the next.
    fn tick(&mut self, now: u64, graphics: &str) {
        if self.period_start == 0 {
            self.period_start = now;
            self.started = now;
            return;
        }
        let ms = now.saturating_sub(self.period_start);
        if ms < 5_000 {
            return;
        }
        if self.period.shown > 0 || self.period.bytes > 0 {
            println(&format!("mstsc: stats {}", self.period.line(ms, graphics)));
        }
        let secs = (ms as f32 / 1000.0).max(0.001);
        self.last_fps = self.period.shown as f32 / secs;
        self.last_kbps = self.period.bytes as f32 * 8.0 / 1000.0 / secs;
        if self.period.delay_n > 0 {
            self.last_delay_ms = self.period.delay_sum / self.period.delay_n / 1000;
        }
        self.last_e2e_ms = (self.period.e2e_n > 0).then(|| self.period.e2e_sum / self.period.e2e_n);
        self.total.add(&self.period);
        self.period = Counts::default();
        self.period_start = now;
    }

    fn session_line(&mut self, now: u64, graphics: &str) {
        let mut total = self.total;
        total.add(&self.period);
        if self.started != 0 && (total.shown > 0 || total.bytes > 0) {
            println(&format!("mstsc: stats session {}", total.line(now.saturating_sub(self.started), graphics)));
        }
        *self = Self::default();
    }
}

// ---------------------------------------------------------------------------
// The connection bar of the full-screen mode (as Windows mstsc)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Bar {
    /// «Закрепить» off: the bar slides up and comes back when the mouse
    /// touches the top edge of the screen.
    unpinned: bool,
    /// How much of the bar shows: 0 hidden … its height (pixels).
    shown: i32,
    /// Keep it shown until then (a fresh session, Ctrl+Alt+Home, the mouse
    /// just left it).
    wanted_until: u64,
    /// The mouse is over it (or at the top edge).
    hover: bool,
    /// The connection quality panel under the signal button is open.
    info: bool,
    /// The button under the mouse (index in [`BarPlan::buttons`]).
    hot: Option<usize>,
}

/// Where the bar and its parts are.
struct BarPlan {
    bar: Rect,
    pin: Rect,
    signal: Rect,
    minimize: Rect,
    restore: Rect,
    close: Rect,
    info: Rect,
}

impl BarPlan {
    fn buttons(&self) -> [Rect; 5] {
        [self.pin, self.signal, self.minimize, self.restore, self.close]
    }
}

fn bar_height(ctx: Ctx) -> i32 {
    ctx.px(32) as i32
}

fn bar_plan(ctx: Ctx, area: Rect, shown: i32) -> BarPlan {
    let w = ctx.px(560).min(area.w);
    let h = bar_height(ctx);
    let y = area.y - (h - shown.clamp(0, h));
    let bar = Rect::new(area.x + (area.w as i32 - w as i32) / 2, y, w, h as u32);
    let b = ctx.px(30);
    let pad = ctx.px(3) as i32;
    let by = bar.y + (h - b as i32) / 2;
    let pin = Rect::new(bar.x + pad * 2, by, b, b);
    let signal = Rect::new(pin.right() + pad, by, b, b);
    let close = Rect::new(bar.right() - pad * 2 - b as i32, by, b, b);
    let restore = Rect::new(close.x - pad - b as i32, by, b, b);
    let minimize = Rect::new(restore.x - pad - b as i32, by, b, b);
    let info = Rect::new(signal.x, bar.bottom() + ctx.px(4) as i32, ctx.px(360), ctx.px(128));
    BarPlan { bar, pin, signal, minimize, restore, close, info }
}

/// 1–4 bars of the signal button and the word: from the delay of showing
/// what came and the frame rate (there is no round-trip time to measure:
/// mstsc's network detection is not here).
fn quality(meter: &Meter) -> (u32, &'static str) {
    let by_delay = match meter.last_delay_ms {
        0..=30 => 4,
        31..=80 => 3,
        81..=200 => 2,
        _ => 1,
    };
    let by_fps = if meter.last_fps == 0.0 || meter.last_fps >= 15.0 { 4 } else if meter.last_fps >= 8.0 { 3 } else if meter.last_fps >= 3.0 { 2 } else { 1 };
    let level = by_delay.min(by_fps);
    (level, ["плохое", "плохое", "среднее", "хорошее", "отличное"][level as usize])
}

impl Session {
    fn config(&self) -> Config {
        let (domain, user) = (self.file.domain.clone(), self.file.user.clone());
        let security = match crate::dialog::security(&self.file) {
            1 => Security::Nla,
            2 => Security::Tls,
            _ => Security::Auto,
        };
        let mut performance = 0x80; // font smoothing
        if self.file.slow_network {
            performance |= 0x01 | 0x02 | 0x04 | 0x20 | 0x40;
            performance &= !0x80;
        }
        let now = user_progs::time_now();
        Config {
            host: self.host.clone(),
            user,
            domain,
            password: self.password.clone(),
            width: self.remote.0,
            height: self.remote.1,
            bpp: if self.file.bpp == 16 { 16 } else { 32 },
            keyboard_layout: 0x0409,
            client_name: client_name(),
            security,
            wrap: self.wrap,
            sound: self.file.audio_mode == 0,
            clipboard: self.file.clipboard,
            performance,
            bias: -user_progs::tz_offset_minutes(),
            filetime: (now + 11_644_473_600) * 10_000_000,
            gfx: self.file.gfx && !self.gfx_fell_back,
            gfx_dump: crate::GFX_DUMP.load(Ordering::Relaxed),
        }
    }

    /// Start (again): TCP to the computer.
    fn start(&mut self) {
        let fd = sockfd(true, true);
        if fd < 0 {
            self.lost(String::from("Сеть недоступна: не удалось открыть сокет."), false);
            return;
        }
        let packed = ((self.address as usize) << 16) | usize::from(self.port);
        let started = sockctl(fd, SOCKCTL_CONNECT, packed);
        if started < 0 && started != ERR_IN_PROGRESS {
            let _ = user_progs::close(fd);
            self.lost(self.unreachable(), true);
            return;
        }
        println(&format!("mstsc: connecting to {}:{}", self.host, self.port));
        self.status = Some(format!("Подключение к {}…", self.host));
        self.stage = Stage::Connecting { fd, deadline: monotonic_ms() + CONNECT_MS };
    }

    fn unreachable(&self) -> String {
        format!(
            "Не удаётся подключиться к удалённому компьютеру {}:{}. Убедитесь, что он включён и подключён к сети и что на нём разрешён удалённый доступ.",
            self.host, self.port
        )
    }

    fn lost(&mut self, text: String, reconnect: bool) {
        println(&format!("mstsc: session lost: {text}"));
        self.end_stage();
        self.status = None;
        if self.have_frame {
            self.prompt = Some(Prompt::Lost { text, reconnect });
            self.full_redraw = true;
        } else {
            self.ended = Some(Ended::Error(text));
        }
        release_cursor();
    }

    /// One turn of the network.
    fn step(&mut self, buffer: &mut [u8]) {
        match &mut self.stage {
            Stage::Connecting { fd, deadline } => {
                let fd = *fd;
                let mut info = SockInfo::default();
                let known = sock_info(fd, &mut info) == 0;
                if known && info.open != 0 {
                    let mut client = Client::new(self.config(), &entropy());
                    println(&format!("mstsc: TCP connected to {}:{}, {}", self.host, self.port, if self.wrap == Wrap::Raw { "raw NTLM" } else { "SPNEGO" }));
                    self.status = Some(String::from("Установка защищённого соединения…"));
                    let mut net = Net { fd, pending: Vec::new(), received: 0 };
                    net.pump(&mut client, buffer);
                    self.stage = Stage::Rdp { net, client };
                } else if !known || info.reset != 0 || monotonic_ms() > *deadline {
                    let _ = user_progs::close(fd);
                    self.stage = Stage::Lost;
                    let text = self.unreachable();
                    self.lost(text, true);
                }
            }
            Stage::Rdp { net, client } => {
                let before = net.received;
                let started = now_us();
                net.pump(client, buffer);
                let took = now_us().saturating_sub(started);
                let got = net.received - before;
                self.meter.period.bytes += got;
                if got > 0 {
                    self.meter.period.decode_us += took;
                    if self.turn_started == 0 {
                        self.turn_started = started;
                    }
                }
                let events = client.take_events();
                for event in events {
                    self.event(event);
                }
            }
            Stage::Lost => {}
        }
    }

    /// Close the connection, keeping its last picture for the window.
    fn end_stage(&mut self) {
        if let Stage::Rdp { net, mut client } = core::mem::replace(&mut self.stage, Stage::Lost) {
            let frame = client.take_frame();
            if !frame.is_empty() && frame.len() == usize::from(self.remote.0) * usize::from(self.remote.1) {
                self.frame = frame;
            }
            let graphics = client.graphics_summary();
            self.meter.session_line(monotonic_ms(), &graphics);
            net.close();
        }
    }

    /// «GFX 10.7 (progressive 80%, clear 15%, …)» or «bitmap updates».
    fn graphics(&self) -> String {
        match &self.stage {
            Stage::Rdp { client, .. } => match client.gfx_stats() {
                Some(stats) => format!("{}: {}", client.graphics_summary(), stats.mix()),
                None => client.graphics_summary(),
            },
            _ => String::new(),
        }
    }

    /// The client is in the middle of a frame of the graphics pipeline.
    fn in_frame(&self) -> bool {
        matches!(&self.stage, Stage::Rdp { client, .. } if client.gfx_in_frame())
    }

    /// The bar should be out (see the paint step).
    fn bar_wanted(&self, now: u64) -> bool {
        self.fullscreen && self.have_frame && (!self.bar.unpinned || self.bar.hover || self.bar.info || now < self.bar.wanted_until)
    }

    /// The remote picture now: the client's while connected.
    fn picture(&self) -> &[u32] {
        match &self.stage {
            Stage::Rdp { client, .. } => client.frame(),
            _ => &self.frame,
        }
    }

    fn client(&mut self) -> Option<&mut Client> {
        match &mut self.stage {
            Stage::Rdp { client, .. } => Some(client),
            _ => None,
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Log(text) => println(&format!("mstsc: {text}")),
            Event::Certificate(der) => {
                let info = certinfo::info(&der).unwrap_or_default();
                println(&format!("mstsc: certificate of '{}' issued by '{}', SHA-1 {}", info.subject, info.issuer, info.sha1));
                self.cert_sha = info.sha256.clone();
                match crate::known_certificate(&self.host) {
                    Some(known) if known == info.sha256 => {
                        println("mstsc: certificate known, accepted");
                        self.trust(true);
                    }
                    _ if !self.trusted_sha.is_empty() && self.trusted_sha == info.sha256 => {
                        println("mstsc: certificate accepted earlier in this session");
                        self.trust(true);
                    }
                    known => {
                        self.prompt = Some(Prompt::Certificate { info, changed: known.is_some(), remember: false, yes: true });
                        self.full_redraw = true;
                    }
                }
            }
            Event::Connected { width, height, bpp } => {
                let summary = self.client().map(|c| c.security_summary()).unwrap_or_default();
                let channels = self.client().map(|c| c.channel_names()).unwrap_or_default();
                println(&format!("mstsc: connected {width}x{height} at {bpp} bits ({summary}); channels: {channels}"));
                self.remote = (width, height);
                self.frame = Vec::new();
                self.have_frame = true;
                self.dirty.clear();
                self.status = None;
                self.full_redraw = true;
                self.bar.wanted_until = monotonic_ms() + 3_000;
                self.clip_seq = user_progs::clipboard_seq();
                if let Some(client) = self.client() {
                    client.input(&[Input::Sync { toggles: 0 }]);
                }
            }
            Event::Update { x, y, w, h } => {
                self.updates += 1;
                if self.updates == 1 || self.updates % 500 == 0 {
                    println(&format!("mstsc: frame update {}: {w}x{h} at {x},{y}", self.updates));
                }
                add_dirty(&mut self.dirty, Rect::new(i32::from(x), i32::from(y), u32::from(w), u32::from(h)));
            }
            Event::GfxFrame { server_ms } => {
                self.meter.period.gfx_frames += 1;
                self.stamps.push(server_ms);
            }
            Event::GfxDump { index, data } => dump_gfx(index, &data),
            Event::Pointer(Some(shape)) => set_cursor_image(&shape),
            Event::Pointer(None) => {
                let _ = user_progs::window_cursor(window_id(), user_abi::WIN_CURSOR_HIDDEN, None);
            }
            Event::PointerDefault => release_cursor(),
            Event::PointerPosition { .. } | Event::Beep => {}
            Event::ClipboardText(text) => {
                println(&format!("mstsc: clipboard: {} char(s) from the remote computer", text.chars().count()));
                user_progs::clipboard_set(&text);
                self.clip_seq = user_progs::clipboard_seq();
                self.clip_text = text;
            }
            Event::ClipboardWanted => {
                let text = user_progs::clipboard_get();
                println(&format!("mstsc: clipboard: {} char(s) to the remote computer", text.chars().count()));
                if let Some(client) = self.client() {
                    client.clipboard_answer(Some(&text));
                }
                self.clip_text = text;
            }
            Event::Audio(pcm) => play(&pcm),
            Event::LoggedOn => println("mstsc: logged on at the remote computer"),
            Event::Closed(why) => self.closed(why),
        }
    }

    fn trust(&mut self, yes: bool) {
        if yes {
            self.trusted_sha = self.cert_sha.clone();
        }
        if let Some(client) = self.client() {
            client.trust_certificate(yes);
        }
        if yes {
            self.status = Some(String::from("Вход в удалённый сеанс…"));
        }
    }

    fn closed(&mut self, why: Closed) {
        match why {
            Closed::ByUser => {
                self.ended = Some(Ended::Closed);
            }
            Closed::RetryRawNtlm => {
                println("mstsc: the server takes no SPNEGO; again with raw NTLM");
                self.end_stage();
                self.wrap = Wrap::Raw;
                self.start();
            }
            Closed::LogonFailed(text) => {
                self.end_stage();
                self.ended = Some(Ended::Error(format!("Не удалось войти: {text}")));
            }
            Closed::CertificateRefused => {
                self.end_stage();
                self.ended = Some(Ended::Error(String::from("Подключение отменено: сертификат удалённого компьютера не принят.")));
            }
            Closed::Unanswered(text) => {
                self.end_stage();
                if self.unanswered_retries > 0 {
                    self.unanswered_retries -= 1;
                    println("mstsc: the server closed without an answer; one more try in a second");
                    user_progs::sleep_ms(1_000);
                    self.start();
                } else {
                    self.lost(text, true);
                }
            }
            Closed::Error(text) => self.lost(text, true),
            Closed::ByServer(text) => self.lost(text, true),
        }
    }

    /// Watch the graphics pipeline: a health line every 5 s while it runs,
    /// and the fallback to bitmap updates when it shows nothing (14.12: a
    /// black screen with Windows).
    fn watch_gfx(&mut self, now: u64) {
        let Stage::Rdp { client, .. } = &self.stage else { return };
        let Some(health) = client.gfx_health() else {
            self.gfx_open_at = 0;
            return;
        };
        if self.gfx_open_at == 0 {
            self.gfx_open_at = now;
            self.gfx_confirmed_at = 0;
            self.gfx_report_at = now;
            self.gfx_reported = rdp_client::GfxHealth::default();
        }
        if health.confirmed && self.gfx_confirmed_at == 0 {
            self.gfx_confirmed_at = now;
        }
        let (codecs, last_error) = client.gfx_codecs().unwrap_or_default();
        let line = |h: &rdp_client::GfxHealth| {
            format!(
                "gfx: {} message(s), {} frame(s), {} piece(s) drawn, {} error(s); codecs: {codecs}{}",
                h.messages,
                h.frames,
                h.drawn,
                h.errors,
                if last_error.is_empty() { String::new() } else { format!("; last error: {last_error}") }
            )
        };
        if now.saturating_sub(self.gfx_report_at) >= 5_000 && health != self.gfx_reported {
            println(&format!("mstsc: {}", line(&health)));
            self.gfx_report_at = now;
            self.gfx_reported = health;
        }
        if self.gfx_fell_back || self.prompt.is_some() {
            return;
        }
        let silent = health.drawn == 0
            && if self.gfx_confirmed_at != 0 {
                now.saturating_sub(self.gfx_confirmed_at) >= GFX_NOTHING_MS
            } else {
                now.saturating_sub(self.gfx_open_at) >= GFX_UNCONFIRMED_MS
            };
        let broken = health.errors >= GFX_ERRORS && health.drawn < health.errors;
        if !silent && !broken {
            return;
        }
        let why = if !silent {
            String::from("too many decoding errors")
        } else if health.confirmed {
            format!("nothing drawn in {} s after the capabilities were confirmed", GFX_NOTHING_MS / 1000)
        } else {
            format!("the server did not confirm the capabilities in {} s", GFX_UNCONFIRMED_MS / 1000)
        };
        println(&format!("mstsc: graphics pipeline failed ({why}): {}; reconnecting with bitmap updates", line(&health)));
        self.gfx_fell_back = true;
        self.gfx_open_at = 0;
        self.end_stage();
        self.have_frame = false;
        self.status = Some(String::from("Графический конвейер не сработал, переключаюсь на обычный режим…"));
        self.full_redraw = true;
        self.start();
        self.status = Some(String::from("Графический конвейер не сработал, переключаюсь на обычный режим…"));
    }

    fn reconnect(&mut self) {
        println("mstsc: reconnecting");
        self.prompt = None;
        self.full_redraw = true;
        self.start();
    }

    fn send(&mut self, events: &[Input]) {
        if self.file.view_only && !events.iter().all(|e| matches!(e, Input::Sync { .. })) {
            return;
        }
        if let Some(client) = self.client() {
            if client.is_active() {
                client.input(events);
            }
        }
    }

    fn key(&mut self, scancode: (u8, bool), down: bool) {
        if down {
            if !self.pressed.contains(&scancode) {
                self.pressed.push(scancode);
            }
        } else {
            self.pressed.retain(|k| *k != scancode);
        }
        self.send(&[Input::Key { code: scancode.0, extended: scancode.1, down }]);
    }

    fn release_all(&mut self) {
        let keys = core::mem::take(&mut self.pressed);
        let events: Vec<Input> = keys.iter().map(|&(code, extended)| Input::Key { code, extended, down: false }).collect();
        self.send(&events);
    }

    /// A key with its evdev code (raw keys).
    fn raw_key(&mut self, code: u32, down: bool) -> Action {
        match code {
            keys::code::LEFT_CTRL | keys::code::RIGHT_CTRL => self.ctrl = down,
            keys::code::LEFT_ALT | keys::code::RIGHT_ALT => self.alt = down,
            _ => {}
        }
        if let Some(prompt) = &mut self.prompt {
            if !down {
                return Action::None;
            }
            return match prompt {
                Prompt::Certificate { yes, remember, .. } => match code {
                    keys::code::ENTER => Action::Answer(*yes),
                    keys::code::ESC | keys::code::N => Action::Answer(false),
                    keys::code::Y => Action::Answer(true),
                    keys::code::LEFT | keys::code::RIGHT | keys::code::TAB => {
                        *yes = !*yes;
                        Action::Redraw
                    }
                    57 => {
                        *remember = !*remember;
                        Action::Redraw
                    }
                    _ => Action::None,
                },
                Prompt::Lost { reconnect, .. } => match code {
                    keys::code::ENTER if *reconnect => Action::Reconnect,
                    keys::code::ENTER | keys::code::ESC => Action::Close,
                    _ => Action::None,
                },
            };
        }
        if down && self.ctrl && self.alt && code == keys::code::PAUSE {
            return Action::ToggleFullscreen;
        }
        if down && self.ctrl && self.alt && code == keys::code::HOME {
            self.bar.wanted_until = monotonic_ms() + 4_000;
            return Action::Redraw;
        }
        if let Some(scancode) = keys::evdev(code) {
            self.key(scancode, down);
        }
        Action::None
    }

    /// A key as a character (the Unicode keyboard setting).
    fn char_key(&mut self, code: u32, mods: i32, latin: u32, down: bool) {
        if let Some(scancode) = keys::named(code) {
            self.key(scancode, down);
            return;
        }
        if mods & (user_abi::WIN_MOD_CTRL | user_abi::WIN_MOD_ALT) != 0 {
            if let Some(scancode) = keys::latin(latin) {
                self.key((scancode, false), down);
                return;
            }
        }
        if !down {
            return;
        }
        if let Some(ch) = char::from_u32(code).filter(|c| !c.is_control()) {
            let mut units = [0u16; 2];
            let mut events = Vec::new();
            for &unit in ch.encode_utf16(&mut units).iter() {
                events.push(Input::Unicode { unit, down: true });
                events.push(Input::Unicode { unit, down: false });
            }
            self.send(&events);
        }
    }
}

enum Action {
    None,
    Redraw,
    Answer(bool),
    Reconnect,
    Close,
    ToggleFullscreen,
    Minimize,
}

fn entropy() -> Vec<u8> {
    let mut bytes = vec![0u8; 512];
    if !user_progs::random(&mut bytes) {
        // No generator: time and counters, better than a constant.
        let seed = monotonic_ms() ^ user_progs::time_now().rotate_left(17);
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (seed.rotate_left((i % 64) as u32) as u8) ^ (i as u8).wrapping_mul(131);
        }
    }
    bytes
}

static WINDOW: core::sync::atomic::AtomicI64 = core::sync::atomic::AtomicI64::new(0);

fn window_id() -> i64 {
    WINDOW.load(Ordering::Relaxed)
}

fn set_cursor_image(shape: &rdp_client::pointer::Shape) {
    let image = user_abi::CursorImage {
        pixels: shape.pixels.as_ptr() as u64,
        width: u32::from(shape.width),
        height: u32::from(shape.height),
        hot_x: i32::from(shape.hot_x),
        hot_y: i32::from(shape.hot_y),
    };
    let _ = user_progs::window_cursor(window_id(), user_abi::WIN_CURSOR_IMAGE, Some(&image));
}

fn release_cursor() {
    let _ = user_progs::window_cursor(window_id(), user_abi::WIN_CURSOR_ARROW, None);
}

/// `0xAARRGGBB` → the machine's pixel.
fn native(p: u32, bgr: bool) -> u32 {
    if bgr { p | 0xFF00_0000 } else { 0xFF00_0000 | (p & 0x0000_FF00) | ((p >> 16) & 0xFF) | ((p & 0xFF) << 16) }
}

/// Where the remote picture lies in the window: 1:1 centred when it fits,
/// scaled down keeping its shape when not (mstsc's «smart sizing»).
fn view(window: (u32, u32), remote: (u16, u16)) -> Rect {
    let (ww, wh) = (window.0.max(1), window.1.max(1));
    let (rw, rh) = (u32::from(remote.0).max(1), u32::from(remote.1).max(1));
    if rw <= ww && rh <= wh {
        return Rect::new(((ww - rw) / 2) as i32, ((wh - rh) / 2) as i32, rw, rh);
    }
    let (sw, sh) = if u64::from(rw) * u64::from(wh) > u64::from(rh) * u64::from(ww) {
        (ww, (u64::from(rh) * u64::from(ww) / u64::from(rw)) as u32)
    } else {
        ((u64::from(rw) * u64::from(wh) / u64::from(rh)) as u32, wh)
    };
    Rect::new(((ww - sw) / 2) as i32, ((wh - sh) / 2) as i32, sw.max(1), sh.max(1))
}

/// Copy the part `src` of the remote frame into the window at `view`:
/// whole rows when the picture is not scaled (the frame is already
/// `0xFFRRGGBB`, the window's own order on a BGR screen), nearest points
/// when it is.
fn blit(s: &mut Surface, height: u32, frame: &[u32], remote: (u16, u16), view: Rect, src: Rect, bgr: bool) {
    let (rw, rh) = (usize::from(remote.0), usize::from(remote.1));
    if frame.len() < rw * rh || rw == 0 || rh == 0 {
        return;
    }
    let scaled = view.w as usize != rw || view.h as usize != rh;
    if !scaled {
        let x0 = src.x.max(0) as usize;
        let x1 = (src.right().max(0) as usize).min(rw);
        let y0 = src.y.max(0) as usize;
        let y1 = (src.bottom().max(0) as usize).min(rh);
        if x0 >= x1 {
            return;
        }
        for y in y0..y1 {
            let wy = view.y + y as i32;
            if wy < 0 || wy as u32 >= height {
                continue;
            }
            let row = s.row_mut(wy as u32);
            let wx0 = view.x + x0 as i32;
            if wx0 < 0 || wx0 as usize + (x1 - x0) > row.len() {
                continue;
            }
            let dst = &mut row[wx0 as usize..wx0 as usize + (x1 - x0)];
            let from = &frame[y * rw + x0..y * rw + x1];
            if bgr {
                dst.copy_from_slice(from);
            } else {
                for (d, &p) in dst.iter_mut().zip(from) {
                    *d = native(p, false);
                }
            }
        }
        return;
    }
    // Destination rows/columns that show `src`.
    let x0 = (src.x.max(0) as usize * view.w as usize) / rw;
    let x1 = ((src.right().max(0) as usize * view.w as usize).div_ceil(rw)).min(view.w as usize);
    let y0 = (src.y.max(0) as usize * view.h as usize) / rh;
    let y1 = ((src.bottom().max(0) as usize * view.h as usize).div_ceil(rh)).min(view.h as usize);
    let columns: Vec<usize> = (x0..x1).map(|dx| (dx * rw / view.w as usize).min(rw - 1)).collect();
    for dy in y0..y1 {
        let sy = (dy * rh / view.h as usize).min(rh - 1);
        let wy = view.y + dy as i32;
        if wy < 0 || wy as u32 >= height {
            continue;
        }
        let row = s.row_mut(wy as u32);
        let src_row = &frame[sy * rw..(sy + 1) * rw];
        for (i, &sx) in columns.iter().enumerate() {
            let wx = view.x + (x0 + i) as i32;
            if wx >= 0 && (wx as usize) < row.len() {
                row[wx as usize] = native(src_row[sx], bgr);
            }
        }
    }
}

/// The window rectangle that shows the remote rectangle `r`.
fn window_rect(view: Rect, remote: (u16, u16), r: Rect) -> Rect {
    let (rw, rh) = (u64::from(remote.0).max(1), u64::from(remote.1).max(1));
    let x0 = view.x + (r.x.max(0) as u64 * u64::from(view.w) / rw) as i32;
    let y0 = view.y + (r.y.max(0) as u64 * u64::from(view.h) / rh) as i32;
    let x1 = view.x + (u64::from(r.right().max(0) as u32) * u64::from(view.w)).div_ceil(rw) as i32;
    let y1 = view.y + (u64::from(r.bottom().max(0) as u32) * u64::from(view.h)).div_ceil(rh) as i32;
    Rect::new(x0, y0, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32)
}

fn panel(ctx: Ctx, area: Rect, height: u32) -> Rect {
    let w = ctx.px(560).min(area.w.saturating_sub(ctx.px(20)));
    Rect::new(area.x + (area.w as i32 - w as i32) / 2, area.y + (area.h as i32 - height as i32) / 2, w, height)
}

/// Buttons of a prompt panel: (left, right).
fn prompt_buttons(ctx: Ctx, panel: Rect) -> (Rect, Rect) {
    let bh = ctx.px(34);
    let bw = ctx.px(150);
    let y = panel.bottom() - ctx.px(18) as i32 - bh as i32;
    let right = Rect::new(panel.right() - ctx.px(20) as i32 - bw as i32, y, bw, bh);
    let left = Rect::new(right.x - ctx.px(10) as i32 - bw as i32, y, bw, bh);
    (left, right)
}

fn certificate_height(ctx: Ctx) -> u32 {
    ctx.px(380)
}

fn remember_box(ctx: Ctx, panel: Rect) -> Rect {
    let (left, _) = prompt_buttons(ctx, panel);
    Rect::new(panel.x + ctx.px(20) as i32, left.y - ctx.px(40) as i32, panel.w.saturating_sub(ctx.px(40)), ctx.px(28))
}

impl Session {
    fn draw_overlay(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        let p = ctx.palette;
        if let Some(status) = &self.status {
            if self.prompt.is_none() {
                let box_ = panel(ctx, area, ctx.px(90));
                draw::rounded(s, box_, ctx.px(10), theme::window_bg(), 255);
                draw::rounded_stroke(s, box_, ctx.px(10), p.ink4, 255);
                let g = ctx.px(28);
                crate::monitor_icon(s, ctx, Rect::new(box_.x + ctx.px(20) as i32, box_.y + (box_.h as i32 - g as i32) / 2, g, g), p.acc, theme::window_bg());
                let tx = box_.x + ctx.px(64) as i32;
                paint::text_clipped(ctx, s, Role::Title, tx, box_.y + ctx.px(18) as i32, box_.w.saturating_sub(ctx.px(80)), "Удалённый рабочий стол", p.ink);
                paint::text_clipped(ctx, s, Role::Body, tx, box_.y + ctx.px(50) as i32, box_.w.saturating_sub(ctx.px(80)), status, p.ink3);
            }
        }
        match &self.prompt {
            Some(Prompt::Certificate { info, changed, remember, yes }) => {
                let box_ = panel(ctx, area, certificate_height(ctx));
                draw::rounded(s, box_, ctx.px(10), theme::window_bg(), 255);
                draw::rounded_stroke(s, box_, ctx.px(10), p.ink4, 255);
                let g = ctx.px(30);
                iconset::draw(s, Fi::Warning, box_.x + ctx.px(20) as i32, box_.y + ctx.px(20) as i32, g, if *changed { p.bad_ink } else { p.acc }, 255);
                let tx = box_.x + ctx.px(64) as i32;
                let room = box_.w.saturating_sub(ctx.px(84));
                let title = if *changed { "Сертификат удалённого компьютера изменился" } else { "Не удаётся проверить подлинность удалённого компьютера" };
                let mut y = box_.y + ctx.px(18) as i32;
                let title_line = i32::from(ctx.face(Role::Title).line);
                for part in wrap(ctx, Role::Title, title, room) {
                    paint::text_clipped(ctx, s, Role::Title, tx, y, room, &part, p.ink);
                    y += title_line;
                }
                y += ctx.px(6) as i32;
                let body = if *changed {
                    format!("Сертификат «{}» отличается от запомненного для {}. Так бывает после переустановки сервера — или когда подключение перехвачено.", info.subject, self.host)
                } else {
                    format!("Сертификат «{}» выдан «{}» и не подтверждён доверенным центром. Подключиться всё равно?", info.subject, info.issuer)
                };
                let line = i32::from(ctx.face(Role::Body).line);
                for part in wrap(ctx, Role::Body, &body, room) {
                    paint::text_clipped(ctx, s, Role::Body, tx, y, room, &part, p.ink);
                    y += line;
                }
                y += ctx.px(6) as i32;
                let caption = i32::from(ctx.face(Role::Caption).line);
                for text in [format!("Действителен: {} — {}", info.valid_from, info.valid_to), format!("Отпечаток SHA-1: {}", spaced(&info.sha1))] {
                    for part in wrap(ctx, Role::Caption, &text, room) {
                        paint::text_clipped(ctx, s, Role::Caption, tx, y, room, &part, p.ink3);
                        y += caption;
                    }
                }
                crate::check(ctx, s, remember_box(ctx, box_), *remember, "Больше не спрашивать для этого компьютера", false);
                let (left, right) = prompt_buttons(ctx, box_);
                paint::button(ctx, s, left, if *yes { Weight::Primary } else { Weight::Normal }, "Да", false);
                paint::button(ctx, s, right, if *yes { Weight::Normal } else { Weight::Primary }, "Нет", false);
            }
            Some(Prompt::Lost { text, reconnect }) => {
                let box_ = panel(ctx, area, ctx.px(220));
                draw::rounded(s, box_, ctx.px(10), theme::window_bg(), 255);
                draw::rounded_stroke(s, box_, ctx.px(10), p.ink4, 255);
                let g = ctx.px(30);
                iconset::draw(s, Fi::Warning, box_.x + ctx.px(20) as i32, box_.y + ctx.px(20) as i32, g, p.bad_ink, 255);
                let tx = box_.x + ctx.px(64) as i32;
                let room = box_.w.saturating_sub(ctx.px(84));
                paint::text_clipped(ctx, s, Role::Title, tx, box_.y + ctx.px(18) as i32, room, "Подключение к удалённому сеансу утеряно", p.ink);
                let mut y = box_.y + ctx.px(54) as i32;
                let line = i32::from(ctx.face(Role::Body).line);
                for part in wrap(ctx, Role::Body, text, room).into_iter().take(4) {
                    paint::text_clipped(ctx, s, Role::Body, tx, y, room, &part, p.ink);
                    y += line;
                }
                let (left, right) = prompt_buttons(ctx, box_);
                if *reconnect {
                    paint::button(ctx, s, left, Weight::Primary, "Переподключиться", false);
                }
                paint::button(ctx, s, right, Weight::Normal, "Закрыть", false);
            }
            None => {}
        }
    }

    /// The connection bar (as Windows mstsc in full screen): pin, signal,
    /// the computer's name, minimize, restore, close; the quality panel.
    fn draw_bar(&self, s: &mut Surface, area: Rect, ctx: Ctx, graphics: &str) {
        let p = ctx.palette;
        let plan = bar_plan(ctx, area, self.bar.shown);
        if plan.bar.bottom() <= area.y {
            return;
        }
        if self.bar.shown >= bar_height(ctx) && !self.bar_logged.replace(true) {
            // Where the buttons are (window points; the window is the whole
            // monitor): the test stand aims at them.
            let named = [("pin", plan.pin), ("signal", plan.signal), ("minimize", plan.minimize), ("restore", plan.restore), ("close", plan.close)];
            for (name, r) in named {
                println(&format!("mstsc spot {name} at {},{} {}x{}", r.x, r.y, r.w, r.h));
            }
        }
        let fill = Color::rgb(0xDC, 0xE6, 0xF4);
        let edge = Color::rgb(0x8C, 0xA3, 0xC4);
        let ink = Color::rgb(0x10, 0x20, 0x38);
        let radius = ctx.px(6);
        let r = Rect::new(plan.bar.x, plan.bar.y - radius as i32, plan.bar.w, plan.bar.h + radius);
        draw::rounded(s, r, radius, fill, 255);
        draw::rounded_stroke(s, r, radius, edge, 255);
        for (i, b) in plan.buttons().iter().enumerate() {
            if self.bar.hot == Some(i) || (i == 1 && self.bar.info) {
                draw::rounded(s, *b, ctx.px(4), Color::rgb(0xBC, 0xCF, 0xEA), 255);
            }
        }
        let g = ctx.px(16);
        let icon = |s: &mut Surface, b: Rect, fi: Fi, color: Color| {
            iconset::draw(s, fi, b.x + (b.w as i32 - g as i32) / 2, b.y + (b.h as i32 - g as i32) / 2, g, color, 255);
        };
        // The pin: upright when pinned, tilted (drawn lighter) when not.
        icon(s, plan.pin, Fi::Pin, if self.bar.unpinned { Color::rgb(0x6A, 0x7C, 0x96) } else { ink });
        if self.bar.unpinned {
            let (cx, cy) = (plan.pin.x + plan.pin.w as i32 / 2, plan.pin.y + plan.pin.h as i32 / 2);
            let d = g as i32 / 2;
            draw::line(s, (cx - d, cy + d), (cx + d, cy - d), ctx.px(2).max(1), Color::rgb(0x6A, 0x7C, 0x96), 255);
        }
        // Signal: four rising bars, as many filled as the quality says.
        let (level, _) = quality(&self.meter);
        let bw = ctx.px(3).max(2);
        let gap = ctx.px(2).max(1);
        let base = plan.signal.y + plan.signal.h as i32 - ctx.px(8) as i32;
        let x0 = plan.signal.x + (plan.signal.w as i32 - (4 * bw + 3 * gap) as i32) / 2;
        for i in 0..4u32 {
            let h = ctx.px(4 + 3 * i);
            let bar = Rect::new(x0 + (i * (bw + gap)) as i32, base - h as i32, bw, h);
            let on = i < level;
            s.fill(bar, if on { Color::rgb(0x1F, 0x7A, 0x3A) } else { Color::rgb(0xA8, 0xB4, 0xC4) });
        }
        // The name in the middle.
        let left = plan.signal.right() + ctx.px(8) as i32;
        let room = (plan.minimize.x - ctx.px(8) as i32 - left).max(0) as u32;
        let face = ctx.face(Role::Body);
        let width = face.width(&self.host).min(room);
        let tx = left + (room as i32 - width as i32) / 2;
        paint::text_clipped(ctx, s, Role::Body, tx, paint::baseline(ctx, Role::Body, plan.bar), room, &self.host, ink);
        icon(s, plan.minimize, Fi::Minimize, ink);
        icon(s, plan.restore, Fi::Restore, ink);
        icon(s, plan.close, Fi::X, ink);
        if self.bar.info && self.bar.shown > 0 {
            let box_ = plan.info;
            draw::rounded(s, box_, ctx.px(8), theme::window_bg(), 255);
            draw::rounded_stroke(s, box_, ctx.px(8), p.ink4, 255);
            let (_, word) = quality(&self.meter);
            let lines = [
                format!("Качество подключения: {word}"),
                match self.meter.last_e2e_ms {
                    Some(e2e) => format!("Задержка: {} мс (от сервера {e2e} мс)", self.meter.last_delay_ms),
                    None => format!("Задержка: {} мс", self.meter.last_delay_ms),
                },
                format!("Кадров в секунду: {:.0}", self.meter.last_fps),
                format!("Поток: {:.1} Мбит/с", self.meter.last_kbps / 1000.0),
                format!("Графика: {graphics}"),
            ];
            let line = i32::from(ctx.face(Role::Body).line);
            let mut y = box_.y + ctx.px(10) as i32;
            for (i, text) in lines.iter().enumerate() {
                let role = if i == 0 { Role::Title } else { Role::Body };
                paint::text_clipped(ctx, s, role, box_.x + ctx.px(14) as i32, y, box_.w.saturating_sub(ctx.px(28)), text, if i == 0 { p.ink } else { p.ink2 });
                y += if i == 0 { i32::from(ctx.face(Role::Title).line) + ctx.px(4) as i32 } else { line };
            }
        }
    }
}

fn spaced(hex: &str) -> String {
    let mut out = String::new();
    for (i, ch) in hex.chars().enumerate() {
        if i > 0 && i % 2 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

fn surface_of(window: &mut Window, w: u32, h: u32) -> Option<Surface> {
    let base = window.pixels().as_mut_ptr();
    // SAFETY: the kernel mapped exactly `w * h` pixels there for this window.
    unsafe { Surface::from_raw(base, w, h) }
}

fn title(host: &str) -> String {
    let mut title = format!("{host} — Удалённый стол");
    while title.len() > user_abi::MAX_TITLE {
        title.pop();
    }
    title
}

/// Run one session until it is closed or fails before showing anything.
pub fn run(file: &RdpFile, password: &str) -> Ended {
    let spec = app::Spec { name: "mstsc", title: "Удалённый рабочий стол", period_ms: 5_000 };
    let info = app::start(&spec);
    theme::set_form(theme::form_for(info.screen_w.max(1), info.screen_h.max(1)));
    let scale: Scale = app::ui_scale(&info);
    let (host, port) = file.host_port();
    let address = match parse_ipv4(&host) {
        Some(address) => address,
        None => match user_progs::resolve(&host) {
            Some(address) => address,
            None => return Ended::Error(format!("Не удаётся найти компьютер «{host}». Проверьте имя или используйте IP-адрес.")),
        },
    };
    let fullscreen = file.screen_mode == 2;
    let remote = if fullscreen {
        (info.screen_w.clamp(640, 4096) as u16, info.screen_h.clamp(480, 2160) as u16)
    } else {
        (file.width.clamp(640, 4096) as u16, file.height.clamp(480, 2160) as u16)
    };
    let mut session = Session {
        file: file.clone(),
        password: password.to_string(),
        host: host.clone(),
        port,
        address,
        wrap: if file.credssp { Wrap::Spnego } else { Wrap::Raw },
        unanswered_retries: 1,
        stage: Stage::Lost,
        prompt: None,
        status: None,
        remote,
        frame: Vec::new(),
        have_frame: false,
        dirty: Vec::new(),
        full_redraw: true,
        fullscreen,
        bar: Bar::default(),
        bar_dirty: false,
        last_view: Rect::EMPTY,
        bar_logged: core::cell::Cell::new(false),
        meter: Meter::default(),
        turn_started: 0,
        stamps: Vec::new(),
        mouse: (0, 0),
        buttons: 0,
        pressed: Vec::new(),
        ctrl: false,
        alt: false,
        clip_seq: user_progs::clipboard_seq(),
        clip_text: String::new(),
        ended: None,
        updates: 0,
        cert_sha: String::new(),
        trusted_sha: String::new(),
        gfx_open_at: 0,
        gfx_confirmed_at: 0,
        gfx_fell_back: !file.gfx,
        gfx_report_at: 0,
        gfx_reported: rdp_client::GfxHealth::default(),
    };

    // The window: the remote size when it fits the screen (less the taskbar).
    let (sw, sh) = (info.screen_w.max(640), info.screen_h.max(480));
    let (mut w, mut h) = if fullscreen {
        (sw, sh)
    } else {
        let v = view((sw.saturating_sub(40), sh.saturating_sub(120)), remote);
        (v.w, v.h)
    };
    let mut style = user_abi::WIN_STYLE_RESIZABLE;
    if !file.unicode_input {
        style |= user_abi::WIN_STYLE_RAW_KEYS;
        if file.keyboard_hook != 0 {
            style |= user_abi::WIN_STYLE_GRAB_KEYS;
        }
    }
    let open_style = style | if fullscreen { user_abi::WIN_STYLE_FULLSCREEN } else { 0 };
    let deadline = monotonic_ms() + 30_000;
    let mut window = loop {
        match Window::open_styled(&title(&host), w, h, open_style) {
            Ok(window) => break window,
            Err(code) if code != ERR_AGAIN || monotonic_ms() > deadline => {
                return Ended::Error(format!("Окно сеанса не открылось (код {code})."));
            }
            Err(_) => {
                user_progs::nanosleep(0, 30_000_000);
            }
        }
    };
    let _ = window.set_style(open_style);
    WINDOW.store(window.id(), Ordering::Relaxed);
    let Some(mut surface) = surface_of(&mut window, w, h) else {
        return Ended::Error(String::from("Окно сеанса не открылось."));
    };
    println(&format!(
        "mstsc: session window {w}x{h}, remote {}x{}, {}{}",
        remote.0,
        remote.1,
        if fullscreen { "full screen" } else { "windowed" },
        if file.view_only { ", view only" } else { "" }
    ));
    session.start();

    let bgr = mini_ui::format_code() == mini_ui::PIXEL_BGR;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        session.step(&mut buffer);
        session.watch_gfx(monotonic_ms());
        // Input and window events.
        let mut moved: Option<(i32, i32)> = None;
        while let Some(event) = window.next_event() {
            let ctx = Ctx::scaled(scale);
            let area = Rect::new(0, 0, w, h);
            let action = match event.kind {
                user_abi::WIN_CLOSE => Action::Close,
                user_abi::WIN_RAWKEY => session.raw_key(event.code, event.x != 0),
                user_abi::WIN_KEY | user_abi::WIN_KEYUP => {
                    let down = event.kind == user_abi::WIN_KEY;
                    if session.prompt.is_some() {
                        let evdev = match event.code {
                            0x0A | 0x0D => keys::code::ENTER,
                            0x1B => keys::code::ESC,
                            0x09 => keys::code::TAB,
                            _ => 0,
                        };
                        if evdev != 0 { session.raw_key(evdev, down) } else { Action::None }
                    } else {
                        session.char_key(event.code, event.x, event.y.max(0) as u32, down);
                        Action::None
                    }
                }
                user_abi::WIN_RESIZE => {
                    let (nw, nh) = ((event.x.max(0) as u32).max(320), (event.y.max(0) as u32).max(200));
                    if window.resize(nw, nh).is_ok() {
                        if let Some(fresh) = surface_of(&mut window, nw, nh) {
                            surface = fresh;
                            w = nw;
                            h = nh;
                        }
                    }
                    session.full_redraw = true;
                    Action::None
                }
                user_abi::WIN_FOCUS => {
                    if event.code == 0 {
                        session.release_all();
                        session.ctrl = false;
                        session.alt = false;
                    }
                    Action::None
                }
                user_abi::WIN_MOVE => {
                    moved = Some((event.x, event.y));
                    Action::None
                }
                user_abi::WIN_POINTER | user_abi::WIN_RELEASE => {
                    let down = event.kind == user_abi::WIN_POINTER;
                    session.pointer_button(ctx, area, event.x, event.y, event.code, down)
                }
                user_abi::WIN_WHEEL => {
                    if session.prompt.is_none() && !session.file.view_only {
                        if let Some(client) = session.client() {
                            if client.is_active() {
                                client.wheel(event.x, false);
                            }
                        }
                    }
                    Action::None
                }
                _ => Action::None,
            };
            match action {
                Action::None => {}
                Action::Redraw => session.full_redraw = true,
                Action::Answer(yes) => {
                    if let Some(Prompt::Certificate { remember, .. }) = session.prompt.take() {
                        if yes && remember {
                            crate::remember_certificate(&session.host, &session.cert_sha);
                            println("mstsc: certificate remembered");
                        }
                    }
                    println(&format!("mstsc: certificate {}", if yes { "accepted" } else { "refused" }));
                    session.trust(yes);
                    session.full_redraw = true;
                }
                Action::Reconnect => session.reconnect(),
                Action::Close => {
                    if let Some(client) = session.client() {
                        client.disconnect();
                    }
                    let mut scratch = [0u8; 16];
                    if let Stage::Rdp { net, client } = &mut session.stage {
                        let _ = net.pump(client, &mut scratch);
                    }
                    if session.ended.is_none() {
                        session.ended = Some(Ended::Closed);
                    }
                }
                Action::ToggleFullscreen => {
                    session.fullscreen = !session.fullscreen;
                    let flags = style | if session.fullscreen { user_abi::WIN_STYLE_FULLSCREEN } else { 0 };
                    let _ = window.set_style(flags);
                    println(&format!("mstsc: full screen {}", if session.fullscreen { "on" } else { "off" }));
                    session.bar.shown = 0;
                    session.bar_logged.set(false);
                    session.bar.info = false;
                    session.bar.hot = None;
                    session.bar.wanted_until = monotonic_ms() + 3_000;
                    session.full_redraw = true;
                }
                Action::Minimize => {
                    let flags = style | user_abi::WIN_STYLE_MINIMIZE | if session.fullscreen { user_abi::WIN_STYLE_FULLSCREEN } else { 0 };
                    let answer = window.set_style(flags);
                    println(&format!("mstsc: minimized ({answer})"));
                    session.bar.hover = false;
                    session.bar.hot = None;
                    session.full_redraw = true;
                }
            }
        }
        if let Some((x, y)) = moved {
            session.pointer_move(Ctx::scaled(scale), Rect::new(0, 0, w, h), x, y);
        }
        // Our clipboard changed: tell the remote computer.
        let seq = user_progs::clipboard_seq();
        if seq != session.clip_seq {
            session.clip_seq = seq;
            let text = if session.file.clipboard { user_progs::clipboard_get() } else { String::new() };
            if !text.is_empty() && text != session.clip_text {
                session.clip_text = text;
                if let Some(client) = session.client() {
                    client.clipboard_changed(true);
                }
            }
        }
        if let Some(ended) = session.ended.take() {
            release_cursor();
            session.end_stage();
            window.close();
            return ended;
        }

        // Paint.
        let ctx = Ctx::scaled(scale);
        let area = Rect::new(0, 0, w, h);
        let now = monotonic_ms();
        // The connection bar slides in and out (unpinned) or stays.
        let bar_h = bar_height(ctx);
        let want_bar = session.fullscreen
            && session.have_frame
            && (!session.bar.unpinned || session.bar.hover || session.bar.info || now < session.bar.wanted_until);
        let target = if want_bar { bar_h } else { 0 };
        let mut bar_moved = core::mem::take(&mut session.bar_dirty);
        if session.bar.shown != target {
            let step = (bar_h / 4).max(2);
            session.bar.shown = if target > session.bar.shown { (session.bar.shown + step).min(target) } else { (session.bar.shown - step).max(target) };
            bar_moved = true;
        }
        let bar_on = session.fullscreen && session.bar.shown > 0;
        let graphics = session.graphics();
        let overlay = session.prompt.is_some() || session.status.is_some();
        let v = view((w, h), session.remote);
        if session.have_frame && v != session.last_view {
            session.last_view = v;
            println(&format!("mstsc: picture at {},{} {}x{} of the window {w}x{h} (remote {}x{})", v.x, v.y, v.w, v.h, session.remote.0, session.remote.1));
        }
        let remote_all = Rect::new(0, 0, u32::from(session.remote.0), u32::from(session.remote.1));
        let had_dirty = !session.dirty.is_empty();
        let present_start = now_us();
        let mut shown = false;
        if session.full_redraw || (overlay && had_dirty) {
            surface.fill(area, Color::rgb(0x10, 0x10, 0x10));
            if session.have_frame {
                blit(&mut surface, h, session.picture(), session.remote, v, remote_all, bgr);
            }
            if overlay && session.have_frame {
                dim(&mut surface, area);
            }
            session.draw_overlay(&mut surface, area, ctx);
            if bar_on {
                session.draw_bar(&mut surface, area, ctx, &graphics);
            }
            if window.commit() >= 0 {
                session.full_redraw = false;
                shown = had_dirty;
                session.dirty.clear();
            }
        } else if had_dirty || bar_moved {
            let dirty = core::mem::take(&mut session.dirty);
            for r in &dirty {
                blit(&mut surface, h, session.picture(), session.remote, v, *r, bgr);
            }
            // The strip under the bar (and its panel): the picture again,
            // then the bar over it.
            let plan = bar_plan(ctx, area, bar_h);
            let strip_h = if session.bar.info { plan.info.bottom() + ctx.px(2) as i32 } else { bar_h + ctx.px(2) as i32 };
            let strip = Rect::new(0, 0, w, strip_h.max(0) as u32).intersect(&area);
            let windows: Vec<Rect> = dirty.iter().map(|r| window_rect(v, session.remote, *r)).collect();
            let under_bar = session.fullscreen && (bar_moved || (bar_on && windows.iter().any(|r| !r.intersect(&strip).is_empty())));
            if under_bar {
                surface.fill(strip, Color::rgb(0x10, 0x10, 0x10));
                if let Some(r) = remote_of(v, session.remote, strip) {
                    blit(&mut surface, h, session.picture(), session.remote, v, r, bgr);
                }
                if bar_on {
                    session.draw_bar(&mut surface, area, ctx, &graphics);
                }
            }
            let mut committed = 0;
            if windows.len() > 6 {
                let b = windows.iter().fold(if under_bar { strip } else { Rect::EMPTY }, |a, r| a.union(r)).intersect(&area);
                committed = window.commit_area(b.x.max(0) as u32, b.y.max(0) as u32, b.w.max(1), b.h.max(1));
            } else {
                for r in windows.iter().chain(under_bar.then_some(&strip)) {
                    let r = r.intersect(&area);
                    if r.is_empty() {
                        continue;
                    }
                    let c = window.commit_area(r.x as u32, r.y as u32, r.w, r.h);
                    if c < 0 {
                        committed = c;
                    }
                }
            }
            if committed < 0 {
                // Not shown (the desktop is busy): again next turn, whole.
                session.full_redraw = true;
            } else {
                shown = had_dirty;
            }
        }
        if shown {
            let end = now_us();
            let m = &mut session.meter.period;
            m.shown += 1;
            m.present_us += end.saturating_sub(present_start);
            if session.turn_started != 0 {
                let delay = end.saturating_sub(session.turn_started);
                m.delay_sum += delay;
                m.delay_max = m.delay_max.max(delay);
                m.delay_n += 1;
            }
            session.turn_started = 0;
            let today = ms_of_day();
            for stamp in session.stamps.drain(..) {
                let e2e = u64::from(today.wrapping_sub(stamp));
                if e2e < 10_000 {
                    m.e2e_sum += e2e;
                    m.e2e_max = m.e2e_max.max(e2e);
                    m.e2e_n += 1;
                }
            }
        } else if session.dirty.is_empty() && !session.in_frame() {
            // Bytes that changed nothing on the screen (sound, pointer,
            // acknowledgements) do not start a delay.
            session.turn_started = 0;
            session.stamps.clear();
        }
        session.meter.tick(monotonic_ms(), &graphics);

        // Wait for the network (or 15 ms for the window).
        let fd = match &session.stage {
            Stage::Rdp { net, .. } => net.fd,
            Stage::Connecting { fd, .. } => *fd,
            Stage::Lost => -1,
        };
        if fd >= 0 {
            let wanted = if matches!(session.stage, Stage::Connecting { .. }) { POLL_OUT } else { POLL_IN };
            let mut entry = [PollFd { fd, wanted, ready: 0 }];
            // The bar sliding needs turns of its own.
            let sliding = session.fullscreen && session.have_frame && session.bar.shown != if session.bar_wanted(monotonic_ms()) { bar_height(Ctx::scaled(scale)) } else { 0 };
            poll(&mut entry, if sliding { 8 } else { 15 });
        } else {
            user_progs::nanosleep(0, 20_000_000);
        }
    }
}

/// `/gfxdump`: a message of the graphics pipeline into a file and the log.
fn dump_gfx(index: u32, data: &[u8]) {
    let path = format!("/tmp/mstsc-gfx-{index:02}.bin");
    let fd = user_progs::open_write(&path, true, true);
    let saved = fd >= 0 && write(fd, data) == data.len() as i64;
    if fd >= 0 {
        let _ = user_progs::close(fd);
    }
    let text = base64(data);
    let lines = text.len().div_ceil(3072).max(1);
    println(&format!("mstsc: gfxdump {index}: {} bytes, {}; {lines} line(s) of base64 follow", data.len(), if saved { path.as_str() } else { "not saved" }));
    for (i, part) in text.as_bytes().chunks(3072).enumerate() {
        println(&format!("mstsc: gfxdump {index} {}/{lines} {}", i + 1, core::str::from_utf8(part).unwrap_or("")));
    }
}

/// The remote rectangle a window rectangle shows (clipped to the picture).
fn remote_of(view: Rect, remote: (u16, u16), r: Rect) -> Option<Rect> {
    let c = r.intersect(&view);
    if c.is_empty() {
        return None;
    }
    let (rw, rh) = (u64::from(remote.0), u64::from(remote.1));
    let x0 = ((c.x - view.x) as u64 * rw / u64::from(view.w)) as i32;
    let y0 = ((c.y - view.y) as u64 * rh / u64::from(view.h)) as i32;
    let x1 = ((c.right() - view.x) as u64 * rw).div_ceil(u64::from(view.w)).min(rw) as i32;
    let y1 = ((c.bottom() - view.y) as u64 * rh).div_ceil(u64::from(view.h)).min(rh) as i32;
    (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// Darken what lies under a question.
fn dim(s: &mut Surface, area: Rect) {
    for y in area.y.max(0) as u32..area.bottom().max(0) as u32 {
        for p in s.row_mut(y).iter_mut() {
            *p = 0xFF00_0000 | ((*p >> 1) & 0x007F_7F7F);
        }
    }
}

impl Session {
    /// The window point → the remote point; `None` — outside the picture.
    fn remote_point(&self, area: Rect, x: i32, y: i32) -> Option<(u16, u16)> {
        let v = view((area.w, area.h), self.remote);
        if !v.contains(x, y) {
            return None;
        }
        let rx = ((x - v.x) as u64 * u64::from(self.remote.0) / u64::from(v.w)) as u16;
        let ry = ((y - v.y) as u64 * u64::from(self.remote.1) / u64::from(v.h)) as u16;
        Some((rx.min(self.remote.0.saturating_sub(1)), ry.min(self.remote.1.saturating_sub(1))))
    }

    fn pointer_move(&mut self, ctx: Ctx, area: Rect, x: i32, y: i32) {
        self.mouse = (x, y);
        if self.fullscreen && self.have_frame {
            let plan = bar_plan(ctx, area, self.bar.shown);
            let over_bar = self.bar.shown > 0 && (plan.bar.contains(x, y) || (self.bar.info && plan.info.contains(x, y)));
            // The top edge of the screen calls an unpinned bar back.
            let hover = over_bar || (y <= 1 && x >= plan.bar.x - ctx.px(40) as i32 && x < plan.bar.right() + ctx.px(40) as i32);
            if hover != self.bar.hover {
                self.bar.hover = hover;
                if !hover {
                    self.bar.wanted_until = monotonic_ms() + 700;
                }
            }
            let hot = if over_bar { plan.buttons().iter().position(|b| b.contains(x, y)) } else { None };
            if hot != self.bar.hot {
                self.bar.hot = hot;
                self.bar_dirty = true;
            }
            if over_bar {
                return;
            }
        }
        if self.prompt.is_some() {
            return;
        }
        if let Some((rx, ry)) = self.remote_point(area, x, y) {
            self.send(&[Input::Mouse { flags: PTR_MOVE, x: rx, y: ry }]);
        }
    }

    fn pointer_button(&mut self, ctx: Ctx, area: Rect, x: i32, y: i32, button: u32, down: bool) -> Action {
        if let Some(prompt) = &mut self.prompt {
            if !down || button != 1 {
                return Action::None;
            }
            return match prompt {
                Prompt::Certificate { remember, .. } => {
                    let box_ = panel(ctx, area, certificate_height(ctx));
                    let (left, right) = prompt_buttons(ctx, box_);
                    if left.contains(x, y) {
                        Action::Answer(true)
                    } else if right.contains(x, y) {
                        Action::Answer(false)
                    } else if remember_box(ctx, box_).contains(x, y) {
                        *remember = !*remember;
                        Action::Redraw
                    } else {
                        Action::None
                    }
                }
                Prompt::Lost { reconnect, .. } => {
                    let box_ = panel(ctx, area, ctx.px(220));
                    let (left, right) = prompt_buttons(ctx, box_);
                    if *reconnect && left.contains(x, y) {
                        Action::Reconnect
                    } else if right.contains(x, y) {
                        Action::Close
                    } else {
                        Action::None
                    }
                }
            };
        }
        if self.fullscreen && self.bar.shown > 0 {
            let plan = bar_plan(ctx, area, self.bar.shown);
            let on_bar = plan.bar.contains(x, y);
            let on_info = self.bar.info && plan.info.contains(x, y);
            if on_bar || on_info {
                if down && button == 1 && on_bar {
                    if plan.pin.contains(x, y) {
                        self.bar.unpinned = !self.bar.unpinned;
                        self.bar_dirty = true;
                        println(&format!("mstsc: connection bar {}", if self.bar.unpinned { "unpinned" } else { "pinned" }));
                    } else if plan.signal.contains(x, y) {
                        self.bar.info = !self.bar.info;
                        self.full_redraw = true;
                        if self.bar.info {
                            println(&format!("mstsc: connection info: delay {} ms, {:.1} fps, quality {}", self.meter.last_delay_ms, self.meter.last_fps, quality(&self.meter).1));
                        }
                    } else if plan.minimize.contains(x, y) {
                        return Action::Minimize;
                    } else if plan.restore.contains(x, y) {
                        self.bar.hover = false;
                        return Action::ToggleFullscreen;
                    } else if plan.close.contains(x, y) {
                        return Action::Close;
                    }
                }
                return Action::None;
            }
            if self.bar.info && down {
                // A click elsewhere closes the panel (and goes no further).
                self.bar.info = false;
                self.full_redraw = true;
                return Action::None;
            }
        }
        let flag = match button {
            1 => PTR_BUTTON1,
            2 => PTR_BUTTON2,
            4 => PTR_BUTTON3,
            _ => return Action::None,
        };
        if down {
            self.buttons |= button;
        } else {
            self.buttons &= !button;
        }
        let point = self.remote_point(area, x, y).or_else(|| {
            // A release outside the picture still releases the button.
            (!down).then(|| {
                let v = view((area.w, area.h), self.remote);
                let cx = x.clamp(v.x, v.right() - 1);
                let cy = y.clamp(v.y, v.bottom() - 1);
                self.remote_point(area, cx, cy).unwrap_or((0, 0))
            })
        });
        if let Some((rx, ry)) = point {
            let flags = flag | if down { PTR_DOWN } else { 0 };
            self.send(&[Input::Mouse { flags: PTR_MOVE, x: rx, y: ry }, Input::Mouse { flags, x: rx, y: ry }]);
        }
        Action::None
    }
}

/// The name this computer gives in Client Core Data (as Windows: the
/// computer name, up to 15 characters): `/etc/hostname`, `FOSSAI` without
/// it. 11.12: `rdpd` knows a session to itself by it.
fn client_name() -> String {
    let mut buffer = [0u8; 64];
    let fd = user_progs::open("/etc/hostname");
    let got = if fd >= 0 {
        let got = read(fd, &mut buffer);
        let _ = user_progs::close(fd);
        got.max(0) as usize
    } else {
        0
    };
    let name = core::str::from_utf8(&buffer[..got]).unwrap_or("").trim();
    let name = if name.is_empty() { "FOSSAI" } else { name };
    name.to_uppercase().chars().take(15).collect()
}
