//! The session window: the socket, the protocol, the remote picture, input,
//! the certificate question, the full-screen bar and the sound thread.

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
    frame: Vec<u32>,
    have_frame: bool,
    dirty: Option<Rect>,
    full_redraw: bool,
    fullscreen: bool,
    bar_shown_until: u64,
    bar_hover: bool,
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
}

fn rect_union(a: Option<Rect>, b: Rect) -> Rect {
    match a {
        Some(a) => a.union(&b),
        None => b,
    }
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
        if let Stage::Rdp { net, .. } = core::mem::replace(&mut self.stage, Stage::Lost) {
            net.close();
        }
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
                    let mut net = Net { fd, pending: Vec::new() };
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
                net.pump(client, buffer);
                let events = client.take_events();
                for event in events {
                    self.event(event);
                }
            }
            Stage::Lost => {}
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
                self.frame = vec![0xFF10_1010; usize::from(width) * usize::from(height)];
                self.have_frame = true;
                self.status = None;
                self.full_redraw = true;
                self.bar_shown_until = monotonic_ms() + 3_000;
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
                self.copy_frame(x, y, w, h);
                self.dirty = Some(rect_union(self.dirty, Rect::new(i32::from(x), i32::from(y), u32::from(w), u32::from(h))));
            }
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

    fn copy_frame(&mut self, x: u16, y: u16, w: u16, h: u16) {
        let Some(client) = (match &self.stage {
            Stage::Rdp { client, .. } => Some(client),
            _ => None,
        }) else {
            return;
        };
        let (fw, _) = client.size();
        let fw = usize::from(fw);
        let src = client.frame();
        if src.len() != self.frame.len() {
            return;
        }
        for row in usize::from(y)..usize::from(y) + usize::from(h) {
            let at = row * fw + usize::from(x);
            let end = (at + usize::from(w)).min(src.len());
            if at < end {
                self.frame[at..end].copy_from_slice(&src[at..end]);
            }
        }
    }

    fn trust(&mut self, yes: bool) {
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
                if let Stage::Rdp { net, .. } = core::mem::replace(&mut self.stage, Stage::Lost) {
                    net.close();
                }
                self.wrap = Wrap::Raw;
                self.start();
            }
            Closed::LogonFailed(text) => {
                if let Stage::Rdp { net, .. } = core::mem::replace(&mut self.stage, Stage::Lost) {
                    net.close();
                }
                self.ended = Some(Ended::Error(format!("Не удалось войти: {text}")));
            }
            Closed::CertificateRefused => {
                if let Stage::Rdp { net, .. } = core::mem::replace(&mut self.stage, Stage::Lost) {
                    net.close();
                }
                self.ended = Some(Ended::Error(String::from("Подключение отменено: сертификат удалённого компьютера не принят.")));
            }
            Closed::Unanswered(text) => {
                if let Stage::Rdp { net, .. } = core::mem::replace(&mut self.stage, Stage::Lost) {
                    net.close();
                }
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

    fn reconnect(&mut self) {
        println("mstsc: reconnecting");
        self.prompt = None;
        self.full_redraw = true;
        self.start();
    }

    fn send(&mut self, events: &[Input]) {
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
            self.bar_shown_until = monotonic_ms() + 4_000;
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

/// Copy the part `src` of the remote frame into the window at `view`.
fn blit(s: &mut Surface, height: u32, frame: &[u32], remote: (u16, u16), view: Rect, src: Rect, bgr: bool) {
    let (rw, rh) = (usize::from(remote.0), usize::from(remote.1));
    if frame.len() < rw * rh || rw == 0 || rh == 0 {
        return;
    }
    let scaled = view.w as usize != rw || view.h as usize != rh;
    // Destination rows/columns that show `src`.
    let (dx0, dx1, dy0, dy1) = if scaled {
        let x0 = (src.x.max(0) as usize * view.w as usize) / rw;
        let x1 = ((src.right().max(0) as usize * view.w as usize).div_ceil(rw)).min(view.w as usize);
        let y0 = (src.y.max(0) as usize * view.h as usize) / rh;
        let y1 = ((src.bottom().max(0) as usize * view.h as usize).div_ceil(rh)).min(view.h as usize);
        (x0, x1, y0, y1)
    } else {
        (src.x.max(0) as usize, (src.right().max(0) as usize).min(rw), src.y.max(0) as usize, (src.bottom().max(0) as usize).min(rh))
    };
    let columns: Vec<usize> = (dx0..dx1).map(|dx| if scaled { (dx * rw / view.w as usize).min(rw - 1) } else { dx }).collect();
    for dy in dy0..dy1 {
        let sy = if scaled { (dy * rh / view.h as usize).min(rh - 1) } else { dy };
        let wy = view.y + dy as i32;
        if wy < 0 || wy as u32 >= height {
            continue;
        }
        let row = s.row_mut(wy as u32);
        let src_row = &frame[sy * rw..(sy + 1) * rw];
        for (i, &sx) in columns.iter().enumerate() {
            let wx = view.x + (dx0 + i) as i32;
            if wx >= 0 && (wx as usize) < row.len() {
                row[wx as usize] = native(src_row[sx], bgr);
            }
        }
    }
}

/// The bar of the full-screen mode (as mstsc's): where it is and its buttons.
fn bar(ctx: Ctx, area: Rect) -> (Rect, Rect, Rect) {
    let w = ctx.px(520).min(area.w);
    let h = ctx.px(34);
    let bar = Rect::new(area.x + (area.w as i32 - w as i32) / 2, area.y, w, h);
    let close = Rect::new(bar.right() - ctx.px(40) as i32, bar.y + ctx.px(3) as i32, ctx.px(36), h - ctx.px(6));
    let restore = Rect::new(close.x - ctx.px(110) as i32, close.y, ctx.px(104), close.h);
    (bar, restore, close)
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

    fn draw_bar(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        let p = ctx.palette;
        let (bar, restore, close) = bar(ctx, area);
        let fill = Color::rgb(0x1F, 0x4E, 0x8C);
        draw::rounded(s, Rect::new(bar.x, bar.y - ctx.px(8) as i32, bar.w, bar.h + ctx.px(8)), ctx.px(8), fill, 255);
        let white = Color::rgb(255, 255, 255);
        paint::text_clipped(ctx, s, Role::Body, bar.x + ctx.px(16) as i32, paint::baseline(ctx, Role::Body, bar), restore.x.saturating_sub(bar.x + ctx.px(24) as i32) as u32, &self.host, white);
        paint::button(ctx, s, restore, Weight::Normal, "В окне", false);
        paint::button(ctx, s, close, Weight::Normal, "✕", false);
        let _ = p;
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
        dirty: None,
        full_redraw: true,
        fullscreen,
        bar_shown_until: 0,
        bar_hover: false,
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
    println(&format!("mstsc: session window {w}x{h}, remote {}x{}, {}", remote.0, remote.1, if fullscreen { "full screen" } else { "windowed" }));
    session.start();

    let bgr = mini_ui::format_code() == mini_ui::PIXEL_BGR;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut bar_was_visible = false;
    loop {
        session.step(&mut buffer);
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
                    if session.prompt.is_none() {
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
            if let Stage::Rdp { net, .. } = core::mem::replace(&mut session.stage, Stage::Lost) {
                net.close();
            }
            window.close();
            return ended;
        }

        // Paint.
        let ctx = Ctx::scaled(scale);
        let area = Rect::new(0, 0, w, h);
        let now = monotonic_ms();
        let bar_visible = session.fullscreen && session.have_frame && (now < session.bar_shown_until || session.bar_hover);
        if bar_visible != bar_was_visible {
            session.full_redraw = true;
            bar_was_visible = bar_visible;
        }
        let overlay = session.prompt.is_some() || session.status.is_some();
        let v = view((w, h), session.remote);
        if session.full_redraw || (overlay && session.dirty.is_some()) {
            surface.fill(area, Color::rgb(0x10, 0x10, 0x10));
            if session.have_frame {
                blit(&mut surface, h, &session.frame, session.remote, v, Rect::new(0, 0, u32::from(session.remote.0), u32::from(session.remote.1)), bgr);
            }
            if overlay && session.have_frame {
                dim(&mut surface, area);
            }
            session.draw_overlay(&mut surface, area, ctx);
            if bar_visible {
                session.draw_bar(&mut surface, area, ctx);
            }
            if window.commit() >= 0 {
                session.full_redraw = false;
                session.dirty = None;
            }
        } else if let Some(dirty) = session.dirty {
            blit(&mut surface, h, &session.frame, session.remote, v, dirty, bgr);
            if bar_visible {
                session.draw_bar(&mut surface, area, ctx);
            }
            // The window rectangle the update covers.
            let (rw, rh) = (u32::from(session.remote.0).max(1), u32::from(session.remote.1).max(1));
            let x0 = v.x + (dirty.x.max(0) as u64 * u64::from(v.w) / u64::from(rw)) as i32;
            let y0 = v.y + (dirty.y.max(0) as u64 * u64::from(v.h) / u64::from(rh)) as i32;
            let x1 = v.x + (u64::from(dirty.right().max(0) as u32) * u64::from(v.w)).div_ceil(u64::from(rw)) as i32;
            let y1 = v.y + (u64::from(dirty.bottom().max(0) as u32) * u64::from(v.h)).div_ceil(u64::from(rh)) as i32;
            let committed = if bar_visible {
                window.commit()
            } else {
                window.commit_area(x0.max(0) as u32, y0.max(0) as u32, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32)
            };
            if committed >= 0 {
                session.dirty = None;
            }
        }

        // Wait for the network (or 15 ms for the window).
        let fd = match &session.stage {
            Stage::Rdp { net, .. } => net.fd,
            Stage::Connecting { fd, .. } => *fd,
            Stage::Lost => -1,
        };
        if fd >= 0 {
            let wanted = if matches!(session.stage, Stage::Connecting { .. }) { POLL_OUT } else { POLL_IN };
            let mut entry = [PollFd { fd, wanted, ready: 0 }];
            poll(&mut entry, 15);
        } else {
            user_progs::nanosleep(0, 20_000_000);
        }
    }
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
            let (bar_rect, ..) = bar(ctx, area);
            let near = y <= 2 || (self.bar_hover && y <= bar_rect.bottom() + ctx.px(12) as i32 && x >= bar_rect.x && x < bar_rect.right());
            if near != self.bar_hover {
                self.bar_hover = near;
                if !near {
                    self.bar_shown_until = monotonic_ms() + 600;
                }
                self.full_redraw = true;
            }
            if self.bar_hover {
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
        if self.fullscreen && self.bar_hover {
            let (_, restore, close) = bar(ctx, area);
            if down && button == 1 {
                if restore.contains(x, y) {
                    self.bar_hover = false;
                    return Action::ToggleFullscreen;
                }
                if close.contains(x, y) {
                    return Action::Close;
                }
            }
            return Action::None;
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
