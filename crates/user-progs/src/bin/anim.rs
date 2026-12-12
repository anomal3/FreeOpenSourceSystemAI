//! `anim [секунды] [ширина] [высота]` — окно с бегущей «плазмой», около 30
//! кадров в секунду (12.12). Нужна замерам удалённого рабочего стола
//! (сценарий `rdp-perf`): картинка меняется вся и каждый кадр, плавно, как
//! видео, — худший случай для кодека и то, что человек смотрит по RDP.
//!
//! По умолчанию 20 с, окно 640×360. В конце печатает, сколько кадров
//! нарисовала: `anim: N frames in M ms`.

#![no_std]
#![no_main]

use user_progs::{Args, Line, WIN_CLOSE, Window, exit, monotonic_ms, nanosleep, println};

/// Пауза между кадрами: ~30 в секунду.
const FRAME_MS: u64 = 33;

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: (argc, argv) come from the kernel as they are.
    let args = unsafe { Args::new(argc, argv) };
    let number = |i: usize, default: u32| args.get(i).and_then(|a| a.parse::<u32>().ok()).unwrap_or(default);
    let seconds = u64::from(number(1, 20));
    let width = number(2, 640).clamp(64, 3840);
    let height = number(3, 360).clamp(64, 2160);
    let mut window = match Window::open("anim", width, height) {
        Ok(window) => window,
        Err(code) => {
            let mut line = Line::new();
            line.str("anim: FAILED opening the window: ").signed(code);
            line.end();
            exit(1);
        }
    };
    let mut line = Line::new();
    line.str("anim: window ").num(u64::from(width)).str("x").num(u64::from(height));
    line.str(" for ").num(seconds).str(" s");
    line.end();
    let started = monotonic_ms();
    let mut frames = 0u64;
    let mut next = started;
    'outer: while monotonic_ms() - started < seconds * 1000 {
        let t = (monotonic_ms() - started) as i32;
        draw(window.pixels(), width as i32, height as i32, t);
        window.commit();
        frames += 1;
        while let Some(event) = window.next_event() {
            if event.kind == WIN_CLOSE {
                break 'outer;
            }
        }
        next += FRAME_MS;
        let now = monotonic_ms();
        if next > now {
            nanosleep(0, ((next - now) * 1_000_000) as u32);
        } else {
            next = now;
        }
    }
    let mut line = Line::new();
    line.str("anim: ").num(frames).str(" frames in ").num(monotonic_ms() - started).str(" ms");
    line.end();
    println("anim: done");
    exit(0)
}

/// Integer sine of a 0..1023 angle, -127..127 (a parabola, smooth enough).
fn wave(angle: i32) -> i32 {
    let a = angle & 1023;
    let (half, sign) = if a < 512 { (a, 1) } else { (a - 512, -1) };
    // 4x(512-x)/512² × 127
    sign * (4 * half * (512 - half) / 2064)
}

/// The plasma of moment `t` (ms): three moving waves into colour, and a
/// bright bar running across (an edge, like a moving window).
fn draw(pixels: &mut [u32], w: i32, h: i32, t: i32) {
    let phase = t / 8;
    let bar = (t / 4) % w.max(1);
    for y in 0..h {
        let wy = wave(y * 3 + phase);
        for x in 0..w {
            let v = wave(x * 2 + phase * 2) + wy + wave((x + y) + phase * 3);
            let r = (128 + v / 3).clamp(0, 255) as u32;
            let g = (128 + wave(v * 2 + phase) / 2).clamp(0, 255) as u32;
            let b = (128 - v / 3).clamp(0, 255) as u32;
            let mut p = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            if (x - bar).abs() < 12 {
                p = 0xFFF0_F0F0;
            }
            pixels[(y * w + x) as usize] = p;
        }
    }
}
