//! System sounds (29.11, Roman on 0.9.1154): the desktop is ready, a folder
//! opened in «Файлы», the machine goes down (shutdown or restart), the
//! volume changed in the tray - a short sound at the new volume.
//!
//! The sounds are our own: synthesized here from a few sine notes with an
//! attack and a decay (no recorded files, nothing taken from Windows):
//!
//! * boot - a rising C major arpeggio C5 E5 G5 C6 with a soft octave on top;
//! * shutdown - the same notes falling, G5 E5 C5, slower;
//! * folder - a soft double tick (1.3 and 1.75 kHz, 70 ms);
//! * volume - one short round «pop» at A5.
//!
//! They play in a kernel task of their own ([`play`] never waits), go
//! through `sound::feed_quiet` (so the tray volume applies) and keep off a
//! card that a program fed during the last [`BUSY_MS`]: there is no mixer,
//! and a sound cut into somebody's music would be worse than none.
//!
//! «Параметры → Система → Звук → Звуки системы» turns them off
//! (`system_sounds=off` in `desktop.cfg`).

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use crate::kprintln;

/// Which sound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cue {
    Boot = 1,
    Folder = 2,
    Shutdown = 3,
    Volume = 4,
}

impl Cue {
    const fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Boot),
            2 => Some(Self::Folder),
            3 => Some(Self::Shutdown),
            4 => Some(Self::Volume),
            _ => None,
        }
    }

    /// Name in the log (`syssound : played boot`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Boot => "boot",
            Self::Folder => "folder",
            Self::Shutdown => "shutdown",
            Self::Volume => "volume",
        }
    }

    /// Notes: start (ms), frequency (Hz), length (ms), loudness (of 1000).
    fn notes(self) -> &'static [(u32, u32, u32, u32)] {
        match self {
            Self::Boot => &[
                (0, 523, 520, 520),
                (110, 659, 520, 480),
                (220, 784, 560, 460),
                (330, 1047, 800, 440),
                (330, 2093, 600, 90),
                (330, 523, 800, 220),
            ],
            Self::Shutdown => &[(0, 784, 520, 480), (170, 659, 520, 460), (340, 523, 760, 480), (340, 262, 760, 200)],
            Self::Folder => &[(0, 1319, 45, 300), (28, 1760, 45, 240)],
            Self::Volume => &[(0, 880, 90, 520), (0, 1760, 50, 90)],
        }
    }

    /// Length of the whole sound (ms).
    fn length_ms(self) -> u32 {
        self.notes().iter().map(|(at, _, len, _)| at + len).max().unwrap_or(0)
    }
}

/// A card a program fed this recently is busy (ms).
const BUSY_MS: u64 = 500;

/// After the desktop's first tick, the boot sound waits this long - the
/// settings of a live stick come back a moment later (ms).
const BOOT_AFTER_MS: u64 = 2_500;

static ENABLED: AtomicBool = AtomicBool::new(true);
/// The sound asked for and not yet taken by the task (`Cue as u8`, 0 - none).
static PENDING: AtomicU8 = AtomicU8::new(0);
/// The task is running (one at a time).
static BUSY: AtomicBool = AtomicBool::new(false);
/// First desktop tick (ms since boot), 0 - none yet; `u64::MAX` - the boot
/// sound is done.
static FIRST_TICK: AtomicU64 = AtomicU64::new(0);

/// Are the system sounds on.
#[must_use]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Turn them on or off and remember it; `Ok` - what to tell the person.
pub fn set_enabled(on: bool) -> Result<alloc::string::String, alloc::string::String> {
    ENABLED.store(on, Ordering::Relaxed);
    kprintln!("  settings    : system sounds {}", if on { "on" } else { "off" });
    let said = if on { "звуки системы включены" } else { "звуки системы выключены" };
    if on {
        play(Cue::Volume);
    }
    match super::prefs::store_line("system_sounds", if on { "on" } else { "off" }) {
        Ok(()) => Ok(alloc::string::String::from(said)),
        Err(err) => Err(alloc::format!("{said}, но не запомнено: {err}")),
    }
}

/// `system_sounds=` of `desktop.cfg` (from `prefs::adopt`).
pub fn adopt(text: &str, path: &str) {
    match sysconf::value(text, "system_sounds").map(str::trim) {
        Some("off") => ENABLED.store(false, Ordering::Relaxed),
        Some("on") => ENABLED.store(true, Ordering::Relaxed),
        _ => return,
    }
    kprintln!("  desktop     : system sounds {} from {path}", if enabled() { "on" } else { "off" });
}

/// Play `cue` (does not wait). Skipped - off, no card, the card busy.
pub fn play(cue: Cue) {
    if cue == Cue::Shutdown {
        SHUTDOWN_ASKED.store(true, Ordering::Relaxed);
    }
    if !enabled() {
        kprintln!("  syssound    : {} skipped (system sounds off)", cue.name());
        return;
    }
    if !crate::sound::present() {
        kprintln!("  syssound    : {} skipped (no sound card)", cue.name());
        return;
    }
    let fed = crate::sound::last_feed_ms();
    if fed != 0 && crate::time::uptime_ms().saturating_sub(fed) < BUSY_MS {
        kprintln!("  syssound    : {} skipped (the card plays a program)", cue.name());
        return;
    }
    PENDING.store(cue as u8, Ordering::Release);
    if BUSY.swap(true, Ordering::AcqRel) {
        // The running task takes it after its sound.
        return;
    }
    if let Err(err) = crate::sched::spawn_daemon("syssound", task) {
        BUSY.store(false, Ordering::Release);
        kprintln!("  syssound    : no task for the sound: {err}");
    }
}

/// From the desktop's tick: the boot sound once the desktop has stood
/// [`BOOT_AFTER_MS`].
pub fn tick() {
    let first = FIRST_TICK.load(Ordering::Relaxed);
    if first == u64::MAX {
        return;
    }
    let now = crate::time::uptime_ms().max(1);
    if first == 0 {
        FIRST_TICK.store(now, Ordering::Relaxed);
        return;
    }
    if now.saturating_sub(first) >= BOOT_AFTER_MS {
        FIRST_TICK.store(u64::MAX, Ordering::Relaxed);
        play(Cue::Boot);
    }
}

/// The shutdown sound was asked for (the power service plays it when the
/// shutdown begins; `shutdown` of the shell goes to `power::shut_down`
/// straight - [`finish_shutdown`] plays it there).
static SHUTDOWN_ASKED: AtomicBool = AtomicBool::new(false);

/// From `power::shut_down`, before the power goes: the shutdown sound if
/// nobody played it yet, and its end (at most `max_ms`).
pub fn finish_shutdown(max_ms: u64) {
    if !SHUTDOWN_ASKED.load(Ordering::Relaxed) {
        play(Cue::Shutdown);
    }
    wait_done(max_ms);
    // The machine may refuse to go down: the next shutdown sounds again.
    SHUTDOWN_ASKED.store(false, Ordering::Relaxed);
}

/// Wait (at most `max_ms`) until a playing sound is over - the power-off
/// lets the shutdown sound finish.
pub fn wait_done(max_ms: u64) {
    let started = crate::time::uptime_ms();
    while BUSY.load(Ordering::Acquire) && crate::time::uptime_ms().saturating_sub(started) < max_ms {
        crate::sched::sleep_ms(20);
    }
}

/// The sound task: plays what is pending until nothing is.
fn task() {
    loop {
        let Some(cue) = Cue::from_u8(PENDING.swap(0, Ordering::AcqRel)) else {
            BUSY.store(false, Ordering::Release);
            // Asked between the swap and the store: take it ourselves.
            if PENDING.load(Ordering::Acquire) != 0 && !BUSY.swap(true, Ordering::AcqRel) {
                continue;
            }
            return;
        };
        let started = crate::time::uptime_ms();
        match render(cue) {
            Ok(()) => kprintln!("  syssound    : played {} ({} ms, volume {})", cue.name(), crate::time::uptime_ms() - started, crate::sound::volume()),
            Err(err) => kprintln!("  syssound    : {} not played: {err}", cue.name()),
        }
    }
}

/// Synthesize `cue` period by period and give it to the card.
fn render(cue: Cue) -> Result<(), crate::sound::SoundError> {
    const RATE: u32 = crate::sound::SAMPLE_RATE;
    let notes = cue.notes();
    // Some milliseconds of silence at the end: the card's last period is
    // played whole.
    let total = u64::from(cue.length_ms() + 30) * u64::from(RATE) / 1000;
    let mut phases = [0u32; 8];
    let mut period = [0u8; crate::sound::PERIOD];
    let frames_per = crate::sound::PERIOD / 4;
    let mut frame = 0u64;
    while frame < total {
        let take = (total - frame).min(frames_per as u64) as usize;
        for k in 0..take {
            let f = frame + k as u64;
            let ms_x = f * 1000; // time in ms * RATE
            let mut mix = 0i32;
            for (n, &(at, hz, len, amp)) in notes.iter().enumerate().take(phases.len()) {
                let start = u64::from(at) * u64::from(RATE);
                let end = u64::from(at + len) * u64::from(RATE);
                if ms_x < start || ms_x >= end {
                    continue;
                }
                let step = ((u64::from(hz) << 32) / u64::from(RATE)) as u32;
                phases[n] = phases[n].wrapping_add(step);
                let level = envelope(ms_x - start, end - start, u64::from(RATE));
                // Loudness 1000 = a quarter of the scale, before the volume.
                let sample = i32::from(sine(phases[n]));
                mix += sample * amp as i32 / 1000 * level / 1024 / 4;
            }
            let value = mix.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            let bytes = value.to_le_bytes();
            period[k * 4..k * 4 + 2].copy_from_slice(&bytes);
            period[k * 4 + 2..k * 4 + 4].copy_from_slice(&bytes);
        }
        if let Err(err) = crate::sound::feed_quiet(&period[..take * 4]) {
            let _ = crate::sound::drain();
            return Err(err);
        }
        frame += take as u64;
    }
    crate::sound::drain()
}

/// Loudness of a note 0..=1024 at `t` of `len` (both in ms * rate): 6 ms
/// rise, then a fall like `(1 - x)^3` - a plucked, bell-like tail.
fn envelope(t: u64, len: u64, rate: u64) -> i32 {
    let attack = 6 * rate;
    if t < attack {
        return (t * 1024 / attack.max(1)) as i32;
    }
    let left = len.saturating_sub(t) * 1024 / len.saturating_sub(attack).max(1);
    let left = left.min(1024) as i64;
    (left * left / 1024 * left / 1024) as i32
}

/// Sine of the 32-bit phase, full scale: a table of 256 steps with linear
/// interpolation (no floating point in the kernel).
fn sine(phase: u32) -> i16 {
    let index = (phase >> 24) as usize;
    let frac = i32::from(((phase >> 16) & 0xFF) as u16);
    let a = i32::from(SINE[index]);
    let b = i32::from(SINE[(index + 1) & 0xFF]);
    (a + (b - a) * frac / 256) as i16
}

/// One period of a sine in 256 steps (Bhaskara I approximation, as `sound::Tone`).
static SINE: [i16; 256] = sine_table();

const fn sine_table() -> [i16; 256] {
    let mut table = [0i16; 256];
    let mut i = 0;
    while i < 256 {
        // x in 0..π as 0..128 of each half.
        let half = i / 128;
        let x = (i % 128) as i64 * 512; // of 65536 = π
        let pi = 65_536i64;
        let product = x * (pi - x);
        let value = 16 * product * 32_767 / (5 * pi * pi - 4 * product);
        table[i] = if half == 0 { value as i16 } else { -(value as i16) };
        i += 1;
    }
    table
}
