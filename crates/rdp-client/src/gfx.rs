//! The graphics pipeline, client side (MS-RDPEGFX, 13.12): the dynamic
//! channel `Microsoft::Windows::RDS::Graphics` instead of bitmap updates.
//!
//! The server creates surfaces, maps them onto the desktop and draws into
//! them inside frames (Start Frame … End Frame) with codecs — RemoteFX
//! Progressive and RemoteFX for pictures, ClearCodec for text, planar for
//! lossless pieces, Solid Fill — and moves pixels around without sending
//! them again (Surface To Surface for scrolling, the bitmap cache for what
//! comes back). Every frame is acknowledged; the server keeps only a few in
//! flight, so a slow client gets fewer frames instead of a growing delay.
//!
//! H.264 (AVC420/AVC444) is not advertised: the client has no decoder for
//! it, and a server that may not use it sends progressive instead.
//!
//! Messages come wrapped in RDP 8.0 bulk compression ([`crate::zgfx`]).

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use rdp::gfx::CapSet;

use crate::clear::{Clear, Target};
use crate::codec;
use crate::progressive::{self, Progressive, SurfaceTiles};
use crate::rfx::RfxDecoder;
use crate::zgfx::Zgfx;

pub use rdp::gfx::CHANNEL;

const CMD_WIRE_TO_SURFACE_1: u16 = 0x0001;
const CMD_WIRE_TO_SURFACE_2: u16 = 0x0002;
const CMD_DELETE_ENCODING_CONTEXT: u16 = 0x0003;
const CMD_SOLID_FILL: u16 = 0x0004;
const CMD_SURFACE_TO_SURFACE: u16 = 0x0005;
const CMD_SURFACE_TO_CACHE: u16 = 0x0006;
const CMD_CACHE_TO_SURFACE: u16 = 0x0007;
const CMD_EVICT_CACHE_ENTRY: u16 = 0x0008;
const CMD_CREATE_SURFACE: u16 = 0x0009;
const CMD_DELETE_SURFACE: u16 = 0x000A;
const CMD_START_FRAME: u16 = 0x000B;
const CMD_END_FRAME: u16 = 0x000C;
const CMD_RESET_GRAPHICS: u16 = 0x000E;
const CMD_MAP_SURFACE_TO_OUTPUT: u16 = 0x000F;
const CMD_CACHE_IMPORT_REPLY: u16 = 0x0011;
const CMD_CAPS_CONFIRM: u16 = 0x0013;
const CMD_MAP_SURFACE_TO_WINDOW: u16 = 0x0015;
const CMD_MAP_SURFACE_TO_SCALED_OUTPUT: u16 = 0x0017;
const CMD_MAP_SURFACE_TO_SCALED_WINDOW: u16 = 0x0018;

const CODEC_UNCOMPRESSED: u16 = 0x0000;
const CODEC_CAVIDEO: u16 = 0x0003;
const CODEC_CLEARCODEC: u16 = 0x0008;
const CODEC_CAPROGRESSIVE: u16 = 0x0009;
const CODEC_PLANAR: u16 = 0x000A;
const CODEC_AVC420: u16 = 0x000B;
const CODEC_ALPHA: u16 = 0x000C;
const CODEC_AVC444: u16 = 0x000E;
const CODEC_AVC444V2: u16 = 0x000F;

const CAPS_SMALL_CACHE: u32 = 0x02;
const CAPS_AVC_DISABLED: u32 = 0x20;
const CAPS_SCALEDMAP_DISABLE: u32 = 0x80;

/// Cache slots with the «small cache» capability.
const CACHE_SLOTS: usize = 4096;

/// A rectangle: left, top, right, bottom (exclusive).
pub type R = (usize, usize, usize, usize);

struct Surface {
    id: u16,
    width: usize,
    height: usize,
    pixels: Vec<u32>,
    output: Option<(usize, usize)>,
    tiles: Option<SurfaceTiles>,
}

struct CacheEntry {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

/// Bytes and pieces per codec, for the statistics line.
#[derive(Clone, Copy, Default, Debug)]
pub struct CodecCount {
    pub pieces: u64,
    pub bytes: u64,
}

#[derive(Clone, Default, Debug)]
pub struct Stats {
    pub progressive: CodecCount,
    pub remotefx: CodecCount,
    pub clear: CodecCount,
    pub planar: CodecCount,
    pub uncompressed: CodecCount,
    pub solid_fill: CodecCount,
    pub surface_to_surface: CodecCount,
    pub cache_to_surface: CodecCount,
    pub other: CodecCount,
    pub frames: u64,
    /// Pieces that could not be decoded (bad tiles of a progressive stream
    /// count one each).
    pub errors: u64,
    /// Pieces that put pixels onto a surface (any codec, fills and copies
    /// included): zero while frames come means a black screen.
    pub drawn: u64,
}

impl Stats {
    /// «progressive 82%, clear 12%, planar 6%» by bytes.
    #[must_use]
    pub fn mix(&self) -> String {
        let all = [
            ("progressive", self.progressive),
            ("remotefx", self.remotefx),
            ("clear", self.clear),
            ("planar", self.planar),
            ("raw", self.uncompressed),
            ("fill", self.solid_fill),
            ("copy", self.surface_to_surface),
            ("cache", self.cache_to_surface),
            ("other", self.other),
        ];
        let total: u64 = all.iter().map(|(_, c)| c.bytes).sum::<u64>().max(1);
        let mut parts: Vec<(&str, CodecCount)> = all.into_iter().filter(|(_, c)| c.pieces > 0).collect();
        parts.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes));
        let words: Vec<String> = parts.iter().map(|(n, c)| format!("{n} {}%", c.bytes * 100 / total)).collect();
        if words.is_empty() { String::from("-") } else { words.join(", ") }
    }
}

/// A frame the client finished.
#[derive(Clone, Copy, Debug)]
pub struct Done {
    pub frame_id: u32,
    /// The server's time of day at Start Frame, milliseconds.
    pub server_ms: u32,
}

/// The pipeline's state for one channel.
pub struct Gfx {
    zgfx: Zgfx,
    clear: Clear,
    progressive: Progressive,
    rfx: RfxDecoder,
    scratch: Vec<u8>,
    surfaces: Vec<Surface>,
    cache: Vec<Option<CacheEntry>>,
    desktop: (usize, usize),
    /// The capability version the server confirmed.
    pub version: Option<(u32, u32)>,
    frame: Option<(u32, u32)>,
    decoded: u32,
    /// PDUs for the server (Frame Acknowledge), in order.
    pub replies: Vec<Vec<u8>>,
    /// Output (desktop) rectangles changed and not yet shown.
    pub damage: Vec<R>,
    /// Frames finished since the program last looked.
    pub done: Vec<Done>,
    pub logs: Vec<String>,
    pub stats: Stats,
    /// The desktop changed size (Reset Graphics).
    pub resized: Option<(u16, u16)>,
    /// Messages of the channel so far.
    pub messages: u64,
    warned: u32,
    /// Codec ids of Wire To Surface seen, with counts (diagnostics).
    codecs: Vec<(u16, u64)>,
    /// The last error in words.
    pub last_error: String,
}

/// The name of a codec id.
#[must_use]
pub fn codec_name(id: u16) -> &'static str {
    match id {
        CODEC_UNCOMPRESSED => "uncompressed",
        CODEC_CAVIDEO => "remotefx",
        CODEC_CLEARCODEC => "clear",
        CODEC_CAPROGRESSIVE => "progressive",
        CODEC_PLANAR => "planar",
        CODEC_AVC420 => "avc420",
        CODEC_ALPHA => "alpha",
        CODEC_AVC444 => "avc444",
        CODEC_AVC444V2 => "avc444v2",
        _ => "?",
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// The capability sets we offer, oldest first; H.264 off everywhere (10.1
/// is left out: it has no flags, so it cannot say «no AVC»).
#[must_use]
pub fn capability_sets() -> Vec<CapSet> {
    let flags10 = CAPS_SMALL_CACHE | CAPS_AVC_DISABLED;
    let set = |version: u32, flags: u32| CapSet { version, data: flags.to_le_bytes().to_vec() };
    vec![
        set(0x0008_0004, CAPS_SMALL_CACHE),
        set(0x0008_0105, CAPS_SMALL_CACHE),
        set(0x000A_0002, flags10),
        set(0x000A_0200, flags10),
        set(0x000A_0301, CAPS_AVC_DISABLED),
        set(0x000A_0400, flags10),
        set(0x000A_0701, flags10 | CAPS_SCALEDMAP_DISABLE),
    ]
}

fn rd16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*d.get(at)?, *d.get(at + 1)?]))
}

fn rd32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([*d.get(at)?, *d.get(at + 1)?, *d.get(at + 2)?, *d.get(at + 3)?]))
}

/// Push a rectangle into a damage list, merging when it grows long.
pub fn add_damage(list: &mut Vec<R>, r: R) {
    if r.0 >= r.2 || r.1 >= r.3 {
        return;
    }
    for d in list.iter_mut() {
        // Inside one already, or extends one along a row/column.
        if r.0 >= d.0 && r.1 >= d.1 && r.2 <= d.2 && r.3 <= d.3 {
            return;
        }
        let same_rows = r.1 == d.1 && r.3 == d.3 && r.0 <= d.2 && r.2 >= d.0;
        let same_cols = r.0 == d.0 && r.2 == d.2 && r.1 <= d.3 && r.3 >= d.1;
        if same_rows || same_cols {
            *d = (d.0.min(r.0), d.1.min(r.1), d.2.max(r.2), d.3.max(r.3));
            return;
        }
    }
    list.push(r);
    if list.len() > 48 {
        let b = list.iter().fold(list[0], |a, d| (a.0.min(d.0), a.1.min(d.1), a.2.max(d.2), a.3.max(d.3)));
        list.clear();
        list.push(b);
    }
}

impl Default for Gfx {
    fn default() -> Self {
        Self::new()
    }
}

impl Gfx {
    #[must_use]
    pub fn new() -> Self {
        let mut cache = Vec::new();
        cache.resize_with(CACHE_SLOTS + 1, || None);
        Self {
            zgfx: Zgfx::new(),
            clear: Clear::default(),
            progressive: Progressive::default(),
            rfx: RfxDecoder::default(),
            scratch: Vec::new(),
            surfaces: Vec::new(),
            cache,
            desktop: (0, 0),
            version: None,
            frame: None,
            decoded: 0,
            replies: Vec::new(),
            damage: Vec::new(),
            done: Vec::new(),
            logs: Vec::new(),
            stats: Stats::default(),
            resized: None,
            messages: 0,
            warned: 0,
            codecs: Vec::new(),
            last_error: String::new(),
        }
    }

    /// Caps Advertise: the first thing the client says on the channel.
    #[must_use]
    pub fn caps_advertise() -> Vec<u8> {
        rdp::gfx::caps_advertise(&capability_sets())
    }

    fn warn(&mut self, text: String) {
        self.stats.errors += 1;
        if self.warned < 20 {
            self.warned += 1;
            self.logs.push(text.clone());
        } else if self.stats.errors % 100 == 0 {
            // Past the first lines: a summary now and then, so a stream of
            // errors still shows in the log.
            self.logs.push(format!("GFX: {} errors so far ({} pieces drawn), the last: {text}", self.stats.errors, self.stats.drawn));
        }
        self.last_error = text;
    }

    /// «progressive(0x9) 120, clear(0x8) 30»: codec ids seen.
    #[must_use]
    pub fn codecs_seen(&self) -> String {
        let words: Vec<String> = self.codecs.iter().map(|(id, n)| format!("{}({id:#x}) {n}", codec_name(*id))).collect();
        if words.is_empty() { String::from("none") } else { words.join(", ") }
    }

    /// Count a codec id; the first three pieces of each go into the log
    /// with the head of their data.
    fn seen(&mut self, codec: u16, what: &str, data: &[u8]) {
        let n = match self.codecs.iter_mut().find(|(id, _)| *id == codec) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                self.codecs.push((codec, 1));
                1
            }
        };
        if n <= 3 {
            let head = &data[..data.len().min(64)];
            self.logs.push(format!("GFX: {what} #{n} codec {}({codec:#x}), {} bytes: {}", codec_name(codec), data.len(), hex(head)));
        }
    }

    /// The one surface that covers the whole desktop at 0,0, if that is how
    /// the server draws (one monitor): the program shows its pixels without
    /// a copy.
    #[must_use]
    pub fn direct(&self) -> Option<&[u32]> {
        let mut mapped = self.surfaces.iter().filter(|s| s.output.is_some());
        let s = mapped.next()?;
        if mapped.next().is_some() || s.output != Some((0, 0)) || (s.width, s.height) != self.desktop {
            return None;
        }
        Some(&s.pixels)
    }

    /// Copy the changed rectangles of mapped surfaces into `frame` (when
    /// [`Self::direct`] is `None`).
    pub fn compose(&self, frame: &mut [u32], fw: usize, fh: usize, rects: &[R]) {
        for s in &self.surfaces {
            let Some((ox, oy)) = s.output else { continue };
            for &r in rects {
                let c = (r.0.max(ox), r.1.max(oy), r.2.min(ox + s.width).min(fw), r.3.min(oy + s.height).min(fh));
                if c.0 >= c.2 || c.1 >= c.3 {
                    continue;
                }
                for y in c.1..c.3 {
                    let src = &s.pixels[(y - oy) * s.width + (c.0 - ox)..(y - oy) * s.width + (c.2 - ox)];
                    frame[y * fw + c.0..y * fw + c.2].copy_from_slice(src);
                }
            }
        }
    }

    /// Between Start Frame and End Frame.
    #[must_use]
    pub fn in_frame(&self) -> bool {
        self.frame.is_some()
    }

    fn surface_index(&self, id: u16) -> Option<usize> {
        self.surfaces.iter().position(|s| s.id == id)
    }

    /// A rectangle of surface `index` changed.
    fn touched(&mut self, index: usize, r: R) {
        let s = &self.surfaces[index];
        if let Some((ox, oy)) = s.output {
            add_damage(&mut self.damage, (r.0 + ox, r.1 + oy, r.2 + ox, r.3 + oy));
        }
    }

    /// A whole message of the channel.
    pub fn message(&mut self, data: &[u8]) {
        self.messages += 1;
        let mut pdus = core::mem::take(&mut self.scratch);
        if let Err(e) = self.zgfx.decompress(data, &mut pdus) {
            self.warn(format!("GFX: bulk data does not decompress ({e:?}), {} bytes", data.len()));
            self.scratch = pdus;
            return;
        }
        // Frames that end later in this same message: the queue behind each.
        let mut ends = 0u32;
        let mut at = 0;
        while at + 8 <= pdus.len() {
            let len = rd32(&pdus, at + 4).unwrap_or(0) as usize;
            if rd16(&pdus, at) == Some(CMD_END_FRAME) {
                ends += 1;
            }
            if len < 8 {
                break;
            }
            at += len;
        }
        let mut at = 0;
        while at + 8 <= pdus.len() {
            let cmd = rd16(&pdus, at).unwrap_or(0);
            let len = rd32(&pdus, at + 4).unwrap_or(0) as usize;
            if len < 8 || at + len > pdus.len() {
                self.warn(format!("GFX: a PDU {cmd:#x} of {len} bytes runs past the message"));
                break;
            }
            let body = &pdus[at + 8..at + len];
            if cmd == CMD_END_FRAME {
                ends = ends.saturating_sub(1);
            }
            self.pdu(cmd, body, ends);
            at += len;
        }
        self.scratch = pdus;
    }

    fn pdu(&mut self, cmd: u16, b: &[u8], queue: u32) {
        match cmd {
            CMD_CAPS_CONFIRM => {
                let version = rd32(b, 0).unwrap_or(0);
                let flags = rd32(b, 8).unwrap_or(0);
                let name = rdp::gfx::VERSIONS.iter().find(|(v, _)| *v == version).map_or("?", |(_, n)| n);
                self.logs.push(format!("GFX: the server confirmed capabilities {name} ({version:#x}), flags {flags:#x}"));
                self.version = Some((version, flags));
            }
            CMD_RESET_GRAPHICS => {
                let (w, h) = (rd32(b, 0).unwrap_or(0) as usize, rd32(b, 4).unwrap_or(0) as usize);
                let monitors = rd32(b, 8).unwrap_or(0);
                self.logs.push(format!("GFX: Reset Graphics, desktop {w}x{h}, {monitors} monitor(s), {} surface(s) kept", self.surfaces.len()));
                if (w, h) != self.desktop && w > 0 && h > 0 && w <= 16384 && h <= 16384 {
                    self.desktop = (w, h);
                    self.resized = Some((w as u16, h as u16));
                }
                // As FreeRDP (gdi_ResetGraphics): the codecs start over —
                // progressive tiles, ClearCodec's caches; the surfaces stay
                // (Windows deletes and creates them with PDUs of their own).
                self.clear = Clear::default();
                self.progressive = Progressive::default();
                for s in &mut self.surfaces {
                    s.tiles = None;
                }
            }
            CMD_CREATE_SURFACE => {
                let (Some(id), Some(w), Some(h)) = (rd16(b, 0), rd16(b, 2), rd16(b, 4)) else { return };
                let (w, h) = (usize::from(w), usize::from(h));
                if w == 0 || h == 0 || w * h > 64 * 1024 * 1024 {
                    self.warn(format!("GFX: surface {id} of {w}x{h} refused"));
                    return;
                }
                self.surfaces.retain(|s| s.id != id);
                self.surfaces.push(Surface { id, width: w, height: h, pixels: vec![0xFF00_0000; w * h], output: None, tiles: None });
                self.logs.push(format!("GFX: surface {id} created, {w}x{h}, pixel format {:#x}", b.get(6).copied().unwrap_or(0)));
            }
            CMD_DELETE_SURFACE => {
                if let Some(id) = rd16(b, 0) {
                    self.surfaces.retain(|s| s.id != id);
                }
            }
            CMD_MAP_SURFACE_TO_OUTPUT | CMD_MAP_SURFACE_TO_SCALED_OUTPUT => {
                let (Some(id), Some(x), Some(y)) = (rd16(b, 0), rd32(b, 4), rd32(b, 8)) else { return };
                if let Some(i) = self.surface_index(id) {
                    self.surfaces[i].output = Some((x as usize, y as usize));
                    let (w, h) = (self.surfaces[i].width, self.surfaces[i].height);
                    self.touched(i, (0, 0, w, h));
                    self.logs.push(format!("GFX: surface {id} mapped to the desktop at {x},{y}"));
                }
            }
            CMD_MAP_SURFACE_TO_WINDOW | CMD_MAP_SURFACE_TO_SCALED_WINDOW => {}
            CMD_START_FRAME => {
                let (Some(stamp), Some(id)) = (rd32(b, 0), rd32(b, 4)) else { return };
                let ms = ((stamp >> 22) & 0x3FF) * 3_600_000 + ((stamp >> 16) & 0x3F) * 60_000 + ((stamp >> 10) & 0x3F) * 1000 + (stamp & 0x3FF);
                self.frame = Some((id, ms));
            }
            CMD_END_FRAME => {
                let id = rd32(b, 0).unwrap_or(0);
                self.decoded = self.decoded.wrapping_add(1);
                self.stats.frames += 1;
                self.replies.push(rdp::gfx::frame_acknowledge(queue, id, self.decoded));
                let server_ms = self.frame.take().map_or(0, |(_, ms)| ms);
                self.done.push(Done { frame_id: id, server_ms });
            }
            CMD_WIRE_TO_SURFACE_1 => self.wire_to_surface_1(b),
            CMD_WIRE_TO_SURFACE_2 => self.wire_to_surface_2(b),
            // 14.12: nothing to do (as FreeRDP's gdi_DeleteEncodingContext).
            // Windows deletes the codec context after every Wire To Surface 2
            // and the next one sends tiles «as a difference» to the tiles of
            // the surface: forgetting them here left them grey (the password
            // box of the logon screen).
            CMD_DELETE_ENCODING_CONTEXT => {}
            CMD_SOLID_FILL => self.solid_fill(b),
            CMD_SURFACE_TO_SURFACE => self.surface_to_surface(b),
            CMD_SURFACE_TO_CACHE => self.surface_to_cache(b),
            CMD_CACHE_TO_SURFACE => self.cache_to_surface(b),
            CMD_EVICT_CACHE_ENTRY => {
                if let Some(slot) = rd16(b, 0).map(usize::from) {
                    if let Some(entry) = self.cache.get_mut(slot) {
                        *entry = None;
                    }
                }
            }
            CMD_CACHE_IMPORT_REPLY => {}
            other => self.warn(format!("GFX: PDU {other:#x} ignored")),
        }
    }

    fn wire_to_surface_1(&mut self, b: &[u8]) {
        let (Some(id), Some(codec_id), Some(left), Some(top), Some(right), Some(bottom), Some(len)) =
            (rd16(b, 0), rd16(b, 2), rd16(b, 5), rd16(b, 7), rd16(b, 9), rd16(b, 11), rd32(b, 13))
        else {
            return;
        };
        let Some(data) = b.get(17..17 + len as usize) else {
            self.warn(format!("GFX: Wire To Surface 1 shorter than its {len} bytes"));
            return;
        };
        let Some(index) = self.surface_index(id) else {
            self.warn(format!("GFX: Wire To Surface 1 to an unknown surface {id}"));
            return;
        };
        let (left, top, right, bottom) = (usize::from(left), usize::from(top), usize::from(right), usize::from(bottom));
        self.seen(codec_id, &format!("Wire To Surface 1 to {id} at {left},{top}-{right},{bottom}"), data);
        let s = &mut self.surfaces[index];
        let (sw, sh) = (s.width, s.height);
        if right <= left || bottom <= top || right > sw || bottom > sh {
            self.warn(format!("GFX: rectangle {left},{top}-{right},{bottom} outside surface {id} ({sw}x{sh})"));
            return;
        }
        let (w, h) = (right - left, bottom - top);
        let bytes = data.len() as u64 + 25;
        match codec_id {
            CODEC_UNCOMPRESSED => {
                self.stats.uncompressed.pieces += 1;
                self.stats.uncompressed.bytes += bytes;
                if data.len() < w * h * 4 {
                    self.warn(format!("GFX: uncompressed {w}x{h} has {} bytes", data.len()));
                    return;
                }
                for y in 0..h {
                    let row = &mut s.pixels[(top + y) * sw + left..(top + y) * sw + right];
                    for (x, p) in row.iter_mut().enumerate() {
                        let q = &data[(y * w + x) * 4..];
                        *p = 0xFF00_0000 | u32::from_le_bytes([q[0], q[1], q[2], 0]);
                    }
                }
                self.stats.drawn += 1;
                self.touched(index, (left, top, right, bottom));
            }
            CODEC_PLANAR => {
                self.stats.planar.pieces += 1;
                self.stats.planar.bytes += bytes;
                match codec::planar_top_down(data, w, h) {
                    Ok(pixels) => {
                        for y in 0..h {
                            let dst = &mut s.pixels[(top + y) * sw + left..(top + y) * sw + right];
                            for (d, &p) in dst.iter_mut().zip(&pixels[y * w..(y + 1) * w]) {
                                *d = p | 0xFF00_0000;
                            }
                        }
                        self.stats.drawn += 1;
                        self.touched(index, (left, top, right, bottom));
                    }
                    Err(e) => self.warn(format!("GFX: planar {w}x{h}: {e:?}")),
                }
            }
            CODEC_CLEARCODEC => {
                self.stats.clear.pieces += 1;
                self.stats.clear.bytes += bytes;
                let mut t = Target { surface: &mut s.pixels, stride: sw, height: sh, x: left, y: top, w, h };
                match self.clear.decode(data, &mut t) {
                    Ok(()) => {
                        self.stats.drawn += 1;
                        self.touched(index, (left, top, right, bottom));
                    }
                    Err(e) => {
                        self.warn(format!("GFX: ClearCodec {w}x{h} at {left},{top}: {e:?}"));
                        self.touched(index, (left, top, right, bottom));
                    }
                }
            }
            CODEC_CAVIDEO => {
                self.stats.remotefx.pieces += 1;
                self.stats.remotefx.bytes += bytes;
                let mut damage = Vec::new();
                if self.rfx.message(data, &mut s.pixels, sw, sh, left, top, &mut damage) {
                    self.stats.drawn += 1;
                } else {
                    self.warn(format!("GFX: RemoteFX message of {} bytes does not parse", data.len()));
                }
                for r in damage {
                    self.touched(index, r);
                }
            }
            CODEC_ALPHA => {
                // Only the alpha of the points: nothing the window shows.
                self.stats.other.pieces += 1;
                self.stats.other.bytes += bytes;
            }
            CODEC_AVC420 | CODEC_AVC444 | CODEC_AVC444V2 => {
                self.stats.other.pieces += 1;
                self.stats.other.bytes += bytes;
                self.warn(String::from("GFX: H.264 from the server although it was not offered; ignored"));
            }
            other => {
                self.stats.other.pieces += 1;
                self.stats.other.bytes += bytes;
                self.warn(format!("GFX: codec {other:#x} unknown"));
            }
        }
    }

    fn wire_to_surface_2(&mut self, b: &[u8]) {
        let (Some(id), Some(codec_id), Some(len)) = (rd16(b, 0), rd16(b, 2), rd32(b, 9)) else { return };
        let Some(data) = b.get(13..13 + len as usize) else {
            self.warn(format!("GFX: Wire To Surface 2 shorter than its {len} bytes"));
            return;
        };
        self.seen(codec_id, &format!("Wire To Surface 2 to {id}, context {}", rd32(b, 4).unwrap_or(0)), data);
        if codec_id != CODEC_CAPROGRESSIVE {
            self.warn(format!("GFX: Wire To Surface 2 with codec {codec_id:#x}"));
            return;
        }
        let Some(index) = self.surface_index(id) else {
            self.warn(format!("GFX: progressive to an unknown surface {id}"));
            return;
        };
        self.stats.progressive.pieces += 1;
        self.stats.progressive.bytes += data.len() as u64 + 21;
        let s = &mut self.surfaces[index];
        let (sw, sh) = (s.width, s.height);
        let tiles = s.tiles.get_or_insert_with(|| progressive::SurfaceTiles::new(sw, sh));
        let mut damage = Vec::new();
        let (tiles_before, bad_before) = (self.progressive.tiles, self.progressive.bad_tiles);
        let result = self.progressive.decode(data, tiles, &mut s.pixels, sw, sh, &mut damage);
        let good = self.progressive.tiles - tiles_before;
        let bad = self.progressive.bad_tiles - bad_before;
        self.stats.drawn += good;
        for _ in 0..bad.min(1000) {
            let why = self.progressive.last_bad.clone();
            self.warn(format!("GFX: progressive tile on surface {id}: {why}"));
        }
        if let Err(e) = result {
            self.warn(format!("GFX: progressive stream of {} bytes: {e:?} ({good} tile(s) decoded before)", data.len()));
        }
        for r in damage {
            self.touched(index, r);
        }
    }

    fn solid_fill(&mut self, b: &[u8]) {
        let (Some(id), Some(count)) = (rd16(b, 0), rd16(b, 6)) else { return };
        let color = 0xFF00_0000 | (u32::from(b[4]) << 16) | (u32::from(b[3]) << 8) | u32::from(b[2]);
        let Some(index) = self.surface_index(id) else { return };
        self.stats.solid_fill.pieces += 1;
        self.stats.solid_fill.bytes += b.len() as u64 + 8;
        for i in 0..usize::from(count) {
            let p = 8 + 8 * i;
            let (Some(l), Some(t), Some(r), Some(bt)) = (rd16(b, p), rd16(b, p + 2), rd16(b, p + 4), rd16(b, p + 6)) else { break };
            let s = &mut self.surfaces[index];
            let rect = (usize::from(l), usize::from(t), usize::from(r).min(s.width), usize::from(bt).min(s.height));
            if rect.0 >= rect.2 || rect.1 >= rect.3 {
                continue;
            }
            for y in rect.1..rect.3 {
                s.pixels[y * s.width + rect.0..y * s.width + rect.2].fill(color);
            }
            self.stats.drawn += 1;
            self.touched(index, rect);
        }
    }

    fn surface_to_surface(&mut self, b: &[u8]) {
        let (Some(src_id), Some(dst_id), Some(l), Some(t), Some(r), Some(bt), Some(count)) =
            (rd16(b, 0), rd16(b, 2), rd16(b, 4), rd16(b, 6), rd16(b, 8), rd16(b, 10), rd16(b, 12))
        else {
            return;
        };
        let (Some(si), Some(di)) = (self.surface_index(src_id), self.surface_index(dst_id)) else { return };
        self.stats.surface_to_surface.pieces += 1;
        self.stats.surface_to_surface.bytes += b.len() as u64 + 8;
        let src = &self.surfaces[si];
        let (l, t, r, bt) = (usize::from(l), usize::from(t), usize::from(r), usize::from(bt));
        if r <= l || bt <= t || r > src.width || bt > src.height {
            self.warn(format!("GFX: Surface To Surface from {l},{t}-{r},{bt} outside surface {src_id}"));
            return;
        }
        let (w, h) = (r - l, bt - t);
        // A copy first: source and destination may overlap (scrolling).
        let mut piece = Vec::with_capacity(w * h);
        for y in t..bt {
            piece.extend_from_slice(&src.pixels[y * src.width + l..y * src.width + r]);
        }
        for i in 0..usize::from(count) {
            let (Some(x), Some(y)) = (rd16(b, 14 + 4 * i), rd16(b, 16 + 4 * i)) else { break };
            let (x, y) = (usize::from(x), usize::from(y));
            let d = &mut self.surfaces[di];
            if x + w > d.width || y + h > d.height {
                continue;
            }
            for row in 0..h {
                d.pixels[(y + row) * d.width + x..(y + row) * d.width + x + w].copy_from_slice(&piece[row * w..(row + 1) * w]);
            }
            self.stats.drawn += 1;
            self.touched(di, (x, y, x + w, y + h));
        }
    }

    fn surface_to_cache(&mut self, b: &[u8]) {
        let (Some(id), Some(slot), Some(l), Some(t), Some(r), Some(bt)) = (rd16(b, 0), rd16(b, 10), rd16(b, 12), rd16(b, 14), rd16(b, 16), rd16(b, 18)) else {
            return;
        };
        let slot = usize::from(slot);
        let Some(index) = self.surface_index(id) else { return };
        if slot == 0 || slot >= self.cache.len() {
            self.warn(format!("GFX: cache slot {slot} out of range"));
            return;
        }
        let s = &self.surfaces[index];
        let (l, t, r, bt) = (usize::from(l), usize::from(t), usize::from(r).min(s.width), usize::from(bt).min(s.height));
        if r <= l || bt <= t {
            return;
        }
        let mut pixels = Vec::with_capacity((r - l) * (bt - t));
        for y in t..bt {
            pixels.extend_from_slice(&s.pixels[y * s.width + l..y * s.width + r]);
        }
        self.cache[slot] = Some(CacheEntry { width: r - l, height: bt - t, pixels });
    }

    fn cache_to_surface(&mut self, b: &[u8]) {
        let (Some(slot), Some(id), Some(count)) = (rd16(b, 0), rd16(b, 2), rd16(b, 4)) else { return };
        let Some(index) = self.surface_index(id) else { return };
        let Some(Some(entry)) = self.cache.get(usize::from(slot)) else {
            self.warn(format!("GFX: Cache To Surface from an empty slot {slot}"));
            return;
        };
        self.stats.cache_to_surface.pieces += 1;
        self.stats.cache_to_surface.bytes += b.len() as u64 + 8;
        let (w, h) = (entry.width, entry.height);
        let mut rects = Vec::new();
        for i in 0..usize::from(count) {
            let (Some(x), Some(y)) = (rd16(b, 6 + 4 * i), rd16(b, 8 + 4 * i)) else { break };
            let (x, y) = (usize::from(x), usize::from(y));
            let s = &mut self.surfaces[index];
            if x + w > s.width || y + h > s.height {
                continue;
            }
            let Some(Some(entry)) = self.cache.get(usize::from(slot)) else { return };
            for row in 0..h {
                s.pixels[(y + row) * s.width + x..(y + row) * s.width + x + w].copy_from_slice(&entry.pixels[row * w..(row + 1) * w]);
            }
            rects.push((x, y, x + w, y + h));
        }
        self.stats.drawn += rects.len() as u64;
        for r in rects {
            self.touched(index, r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdu(cmd: u16, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&cmd.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(8 + body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn caps_offer_no_h264() {
        let sets = capability_sets();
        assert!(sets.iter().all(|s| !s.avc()), "{sets:?}");
        let best = rdp::gfx::choose(&sets).unwrap();
        assert_eq!(best.name(), "10.7");
    }

    #[test]
    fn fill_scroll_cache_and_ack() {
        let mut g = Gfx::new();
        let mut m = Vec::new();
        m.extend(rdp::gfx::reset_graphics(64, 32, &[(0, 0, 64, 32, true)]));
        m.extend(rdp::gfx::create_surface(1, 64, 32));
        m.extend(rdp::gfx::map_surface_to_output(1, 0, 0));
        m.extend(rdp::gfx::start_frame(1, 3_600_000 + 1234));
        m.extend(rdp::gfx::solid_fill(1, 0x0011_2233, &[(0, 0, 32, 32)]));
        // Copy the left half to the right.
        let mut s2s = Vec::new();
        for v in [1u16, 1, 0, 0, 16, 16, 1, 40, 8] {
            s2s.extend_from_slice(&v.to_le_bytes());
        }
        m.extend(pdu(CMD_SURFACE_TO_SURFACE, &s2s));
        // Into the cache slot 3 and back at 48,16.
        let mut s2c = Vec::new();
        s2c.extend_from_slice(&1u16.to_le_bytes());
        s2c.extend_from_slice(&0x1234u64.to_le_bytes());
        for v in [3u16, 0, 0, 8, 8] {
            s2c.extend_from_slice(&v.to_le_bytes());
        }
        m.extend(pdu(CMD_SURFACE_TO_CACHE, &s2c));
        let mut c2s = Vec::new();
        for v in [3u16, 1, 1, 56, 24] {
            c2s.extend_from_slice(&v.to_le_bytes());
        }
        m.extend(pdu(CMD_CACHE_TO_SURFACE, &c2s));
        m.extend(rdp::gfx::end_frame(1));
        g.message(&rdp::gfx::segmented(&m));
        assert_eq!(g.resized, Some((64, 32)));
        let px = g.direct().expect("one surface over the desktop");
        assert_eq!(px[0], 0xFF11_2233);
        assert_eq!(px[8 * 64 + 40], 0xFF11_2233);
        assert_eq!(px[7 * 64 + 40], 0xFF00_0000);
        assert_eq!(px[24 * 64 + 56], 0xFF11_2233);
        assert_eq!(px[31 * 64 + 63], 0xFF11_2233);
        assert_eq!(px[0 * 64 + 63], 0xFF00_0000);
        assert_eq!(g.replies.len(), 1);
        let acks = rdp::gfx::parse_client(&g.replies[0]);
        assert_eq!(acks, vec![rdp::gfx::ClientPdu::FrameAcknowledge { queue_depth: 0, frame_id: 1, decoded: 1 }]);
        assert_eq!(g.done[0].server_ms, 3_600_000 + 1234);
        assert!(!g.damage.is_empty());
        assert_eq!(g.stats.drawn, 3, "fill, copy, cache: pieces drawn");
        assert_eq!(g.stats.errors, 0);
        assert_eq!(g.codecs_seen(), "none");
    }

    #[test]
    fn reset_graphics_keeps_surfaces_and_errors_are_counted() {
        let mut g = Gfx::new();
        let mut m = Vec::new();
        m.extend(rdp::gfx::reset_graphics(64, 32, &[(0, 0, 64, 32, true)]));
        m.extend(rdp::gfx::create_surface(1, 64, 32));
        m.extend(rdp::gfx::map_surface_to_output(1, 0, 0));
        m.extend(rdp::gfx::start_frame(1, 0));
        m.extend(rdp::gfx::solid_fill(1, 0x0011_2233, &[(0, 0, 64, 32)]));
        m.extend(rdp::gfx::end_frame(1));
        // Windows says Reset Graphics again (the logon screen → the desktop).
        m.extend(rdp::gfx::reset_graphics(64, 32, &[(0, 0, 64, 32, true)]));
        // A progressive piece that does not parse, and an unknown codec.
        let mut w2s = Vec::new();
        w2s.extend_from_slice(&1u16.to_le_bytes());
        w2s.extend_from_slice(&CODEC_CAPROGRESSIVE.to_le_bytes());
        w2s.extend_from_slice(&7u32.to_le_bytes());
        w2s.push(0x20);
        w2s.extend_from_slice(&3u32.to_le_bytes());
        w2s.extend_from_slice(&[0xC4, 0xCC, 0x00]);
        m.extend(pdu(CMD_WIRE_TO_SURFACE_2, &w2s));
        let mut w1 = Vec::new();
        for v in [1u16, 0x77] {
            w1.extend_from_slice(&v.to_le_bytes());
        }
        w1.push(0x20);
        for v in [0u16, 0, 8, 8] {
            w1.extend_from_slice(&v.to_le_bytes());
        }
        w1.extend_from_slice(&2u32.to_le_bytes());
        w1.extend_from_slice(&[1, 2]);
        m.extend(pdu(CMD_WIRE_TO_SURFACE_1, &w1));
        g.message(&rdp::gfx::segmented(&m));
        let px = g.direct().expect("the surface outlived Reset Graphics");
        assert_eq!(px[0], 0xFF11_2233);
        assert_eq!(g.stats.drawn, 1);
        assert_eq!(g.stats.errors, 2);
        assert!(g.last_error.contains("unknown"), "{}", g.last_error);
        assert_eq!(g.codecs_seen(), "progressive(0x9) 1, ?(0x77) 1");
        assert_eq!(g.messages, 1);
        assert!(g.logs.iter().any(|l| l.starts_with("GFX: Wire To Surface 2 to 1, context 7 #1 codec progressive(0x9), 3 bytes: c4 cc 00")), "{:?}", g.logs);
    }
}
