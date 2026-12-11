//! Audio output redirection, client side (MS-RDPEA, static channel
//! `rdpsnd`): the remote computer's sound played here.
//!
//! Only PCM 16-bit, one or two channels, is taken; the program converts it
//! to the system's format (48 kHz stereo). Windows offers PCM in every
//! session, so nothing is lost but bandwidth.

use alloc::vec::Vec;

use crate::pdu::{Rd, Wr};

const CLOSE: u8 = 0x01;
const WAVE: u8 = 0x02;
const WAVE_CONFIRM: u8 = 0x05;
const TRAINING: u8 = 0x06;
const FORMATS: u8 = 0x07;
const QUALITY_MODE: u8 = 0x0C;
const WAVE2: u8 = 0x0D;

/// A PCM format the server offered and we took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub channels: u16,
    pub rate: u32,
}

/// Audio for the program: interleaved signed 16-bit samples.
#[derive(Debug, PartialEq, Eq)]
pub struct Chunk {
    pub format: Format,
    pub samples: Vec<u8>,
}

#[derive(Default)]
pub struct Sound {
    /// Index in the server's list → our format (None — not taken).
    server_formats: Vec<Option<Format>>,
    /// Server format numbers in the order we listed them.
    ours: Vec<u16>,
    version: u16,
    /// A WaveInfo waiting for its Wave PDU: (timestamp, format, block, first four bytes).
    pending: Option<(u16, u16, u8, [u8; 4])>,
}

fn message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut w = Wr::default();
    w.u8(kind).u8(0).u16(body.len() as u16).bytes(body);
    w.0
}

impl Sound {
    /// One whole message of the server: `(replies, audio)`.
    pub fn on_message(&mut self, data: &[u8]) -> (Vec<Vec<u8>>, Option<Chunk>) {
        // A Wave PDU has no header of its own: four bytes of padding, then
        // the rest of the block announced by the WaveInfo before it.
        if let Some((timestamp, format, block, head)) = self.pending.take() {
            let mut samples = head.to_vec();
            samples.extend_from_slice(data.get(4..).unwrap_or(&[]));
            return self.wave(timestamp, format, block, samples);
        }
        let mut r = Rd::new(data);
        let (Some(kind), Some(_pad), Some(_size)) = (r.u8(), r.u8(), r.u16()) else { return (Vec::new(), None) };
        match kind {
            FORMATS => (self.formats(r.data), None),
            TRAINING => {
                let timestamp = r.u16().unwrap_or(0);
                let size = r.u16().unwrap_or(0);
                let mut w = Wr::default();
                w.u16(timestamp).u16(size);
                (alloc::vec![message(TRAINING, &w.0)], None)
            }
            WAVE => {
                let timestamp = r.u16().unwrap_or(0);
                let format = r.u16().unwrap_or(0);
                let block = r.u8().unwrap_or(0);
                let _ = r.skip(3);
                let mut head = [0u8; 4];
                if let Some(bytes) = r.take(4) {
                    head.copy_from_slice(bytes);
                }
                self.pending = Some((timestamp, format, block, head));
                (Vec::new(), None)
            }
            WAVE2 => {
                let timestamp = r.u16().unwrap_or(0);
                let format = r.u16().unwrap_or(0);
                let block = r.u8().unwrap_or(0);
                let _ = r.skip(3);
                let _audio_time = r.u32();
                let samples = r.data.to_vec();
                self.wave(timestamp, format, block, samples)
            }
            CLOSE => (Vec::new(), None),
            _ => (Vec::new(), None),
        }
    }

    fn wave(&mut self, timestamp: u16, format: u16, block: u8, samples: Vec<u8>) -> (Vec<Vec<u8>>, Option<Chunk>) {
        let mut w = Wr::default();
        w.u16(timestamp).u8(block).u8(0);
        let confirm = message(WAVE_CONFIRM, &w.0);
        // `wFormatNo` indexes the list we sent back.
        let chosen = self.ours.get(usize::from(format)).and_then(|&server| self.server_formats.get(usize::from(server)).copied().flatten());
        let chunk = chosen.map(|format| Chunk { format, samples });
        (alloc::vec![confirm], chunk)
    }

    fn formats(&mut self, body: &[u8]) -> Vec<Vec<u8>> {
        let mut r = Rd::new(body);
        let _flags = r.u32();
        let _volume = r.u32();
        let _pitch = r.u32();
        let _port = r.u16();
        let count = r.u16().unwrap_or(0);
        let _last_block = r.u8();
        self.version = r.u16().unwrap_or(0);
        let _pad = r.u8();
        self.server_formats.clear();
        self.ours.clear();
        let mut list = Wr::default();
        for index in 0..count {
            let start = r.data;
            let (Some(tag), Some(channels), Some(rate), Some(_avg), Some(_align), Some(bits), Some(extra)) =
                (r.u16(), r.u16(), r.u32(), r.u32(), r.u16(), r.u16(), r.u16())
            else {
                break;
            };
            if r.skip(usize::from(extra)).is_none() {
                break;
            }
            let raw = &start[..18 + usize::from(extra)];
            let good = tag == 1 && bits == 16 && (1..=2).contains(&channels) && (8_000..=48_000).contains(&rate);
            self.server_formats.push(good.then_some(Format { channels, rate }));
            if good {
                self.ours.push(index);
                list.bytes(raw);
            }
        }
        let mut w = Wr::default();
        // TSSNDCAPS_ALIVE | TSSNDCAPS_VOLUME, full volume.
        w.u32(0x3).u32(0xFFFF_FFFF).u32(0x0001_0000).u16(0).u16(self.ours.len() as u16).u8(0).u16(6).u8(0).bytes(&list.0);
        let mut out = alloc::vec![message(FORMATS, &w.0)];
        if self.version >= 6 {
            let mut q = Wr::default();
            q.u16(2).u16(0);
            out.push(message(QUALITY_MODE, &q.0));
        }
        out
    }
}

/// PCM of `format` to 48 kHz stereo signed 16-bit (linear interpolation).
#[must_use]
pub fn to_system(chunk: &Chunk) -> Vec<u8> {
    let channels = usize::from(chunk.format.channels.max(1));
    let frames = chunk.samples.len() / (2 * channels);
    let sample = |frame: usize, channel: usize| -> i32 {
        let at = (frame * channels + channel.min(channels - 1)) * 2;
        i32::from(i16::from_le_bytes([chunk.samples[at], chunk.samples[at + 1]]))
    };
    if frames == 0 {
        return Vec::new();
    }
    let rate = u64::from(chunk.format.rate.max(1));
    let out_frames = (frames as u64 * 48_000 / rate) as usize;
    let mut out = Vec::with_capacity(out_frames * 4);
    for i in 0..out_frames {
        // Position in source frames, 16.16 fixed point.
        let pos = (i as u64 * rate * 65_536) / 48_000;
        let base = (pos >> 16) as usize;
        let frac = (pos & 0xFFFF) as i32;
        let next = (base + 1).min(frames - 1);
        for channel in 0..2 {
            let a = sample(base.min(frames - 1), channel);
            let b = sample(next, channel);
            let v = a + (((b - a) * frac) >> 16);
            out.extend_from_slice(&(v.clamp(-32_768, 32_767) as i16).to_le_bytes());
        }
    }
    out
}
