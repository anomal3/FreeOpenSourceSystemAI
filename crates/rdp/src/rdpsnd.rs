//! Sound to the client: the static channel `rdpsnd` (MS-RDPEA), PCM only —
//! 48 kHz, 16 bit, stereo, the format the system mixes in (`SYS_SOUND`).
//!
//! ```text
//!   server: Formats (PCM 48k/16/2)       client: Formats (what it plays)
//!   server: Training                     client: Training Confirm
//!   server: Wave2 (or WaveInfo + Wave)   client: Wave Confirm
//! ```
//!
//! Silence is not sent at all: the service asks [`Sound::wave`] only for
//! blocks with sound in them.

use alloc::vec::Vec;

use crate::pdu::{Le, Out};

const WAVE: u8 = 0x00;
const WAVE_INFO: u8 = 0x02;
const WAVE_CONFIRM: u8 = 0x05;
const TRAINING: u8 = 0x06;
const FORMATS: u8 = 0x07;
const WAVE2: u8 = 0x0D;

/// Blocks in flight without a confirm before new ones are dropped (about
/// 200 ms of 20 ms blocks): a slow link loses sound, not the desktop.
const IN_FLIGHT: u32 = 10;

fn message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Out::default();
    out.u8(kind).u8(0).u16(body.len() as u16).bytes(body);
    out.0
}

#[derive(Default)]
pub struct Sound {
    /// Our PCM format in the client's list.
    format_no: Option<u16>,
    version: u16,
    ready: bool,
    block: u8,
    in_flight: u32,
    /// Blocks the client confirmed.
    pub confirmed: u64,
}

impl Sound {
    /// What the server says first: its formats.
    #[must_use]
    pub fn start(&self) -> Vec<u8> {
        let mut body = Out::default();
        body.u32(0).u32(0).u32(0).u16(0).u16(1).u8(0).u16(8).u8(0);
        body.u16(1).u16(2).u32(48_000).u32(192_000).u16(4).u16(16).u16(0);
        message(FORMATS, &body.0)
    }

    /// The client takes sound and has confirmed training.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// A message of the client; what to send back.
    pub fn on_message(&mut self, data: &[u8], now_ms: u64) -> Vec<Vec<u8>> {
        let mut r = Le::new(data);
        let (Some(kind), Some(_), Some(_)) = (r.u8(), r.u8(), r.u16()) else { return Vec::new() };
        match kind {
            FORMATS => {
                let mut b = Le::new(r.data);
                let (Some(_flags), Some(_vol), Some(_pitch), Some(_port), Some(count), Some(_last), Some(version), Some(_pad)) =
                    (b.u32(), b.u32(), b.u32(), b.u16(), b.u16(), b.u8(), b.u16(), b.u8())
                else {
                    return Vec::new();
                };
                self.version = version;
                for index in 0..count {
                    let (Some(tag), Some(channels), Some(rate), Some(_avg), Some(_align), Some(bits), Some(extra)) =
                        (b.u16(), b.u16(), b.u32(), b.u32(), b.u16(), b.u16(), b.u16())
                    else {
                        break;
                    };
                    if b.skip(usize::from(extra)).is_none() {
                        break;
                    }
                    if tag == 1 && channels == 2 && rate == 48_000 && bits == 16 && self.format_no.is_none() {
                        self.format_no = Some(index);
                    }
                }
                if self.format_no.is_none() {
                    return Vec::new();
                }
                let mut training = Out::default();
                training.u16(now_ms as u16).u16(0);
                vec![message(TRAINING, &training.0)]
            }
            TRAINING => {
                self.ready = self.format_no.is_some();
                Vec::new()
            }
            WAVE_CONFIRM => {
                self.in_flight = self.in_flight.saturating_sub(1);
                self.confirmed += 1;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// One block of PCM (S16LE stereo) to play now; `None` — not ready or
    /// too many unconfirmed blocks.
    pub fn wave(&mut self, now_ms: u64, pcm: &[u8]) -> Option<Vec<Vec<u8>>> {
        let format = self.format_no?;
        if !self.ready || self.in_flight >= IN_FLIGHT || pcm.len() < 4 {
            return None;
        }
        self.in_flight += 1;
        self.block = self.block.wrapping_add(1);
        let stamp = now_ms as u16;
        if self.version >= 8 {
            let mut body = Out::default();
            body.u16(stamp).u16(format).u8(self.block).u8(0).u8(0).u8(0).u32(now_ms as u32).bytes(pcm);
            return Some(vec![message(WAVE2, &body.0)]);
        }
        // Older clients: WaveInfo carries the first four bytes, Wave the rest
        // after four bytes of padding.
        let mut info = Out::default();
        info.u16(stamp).u16(format).u8(self.block).u8(0).u8(0).u8(0).bytes(&pcm[..4]);
        let info = message(WAVE_INFO, &info.0);
        let header_len = (info.len() - 4) as u16;
        let mut info = info;
        // BodySize of WaveInfo counts the Wave that follows.
        let total = header_len as usize + pcm.len() - 4;
        info[2..4].copy_from_slice(&(total as u16).to_le_bytes());
        let mut wave = alloc::vec![WAVE, 0, 0, 0];
        wave.extend_from_slice(&pcm[4..]);
        Some(vec![info, wave])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiation_and_wave() {
        let mut sound = Sound::default();
        assert_eq!(sound.start()[0], FORMATS);
        let mut body = Out::default();
        body.u32(1).u32(0).u32(0).u16(0).u16(2).u8(0).u16(8).u8(0);
        body.u16(1).u16(2).u32(44_100).u32(176_400).u16(4).u16(16).u16(0);
        body.u16(1).u16(2).u32(48_000).u32(192_000).u16(4).u16(16).u16(0);
        let replies = sound.on_message(&message(FORMATS, &body.0), 1000);
        assert_eq!(replies.len(), 1);
        assert_eq!(sound.format_no, Some(1));
        assert!(sound.wave(1000, &[1; 3840]).is_none());
        sound.on_message(&message(TRAINING, &[0, 0, 0, 0]), 1001);
        let wave = sound.wave(1020, &[1; 3840]).unwrap();
        assert_eq!(wave[0][0], WAVE2);
        assert_eq!(wave[0].len(), 4 + 12 + 3840);
    }
}
