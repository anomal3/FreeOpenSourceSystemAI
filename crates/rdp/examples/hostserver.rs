//! The RDP server of FossAi on the host, for checks against real clients
//! (FreeRDP in Docker, mstsc): a synthetic 1024x768 desktop, input printed.
//!
//! ```text
//!   cargo run -p rdp --example hostserver -- 13390 [--no-nla] [--raw] [--trace] [--channels] [--pointer N] [--hide] [--image shot.ppm] [--moving] [--flood] [--tile N]
//!   xfreerdp3 /v:host:13390 /u:test /p:Passw0rd /cert:ignore
//! ```

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rdp::bitmap::Rect;
use rdp::cert::HostKey;
use rdp::crypto::nt_hash;
use rdp::server::{Event, Host, Server};

struct TestHost {
    nla: bool,
    seed: u64,
}

impl Host for TestHost {
    fn nt_hash(&mut self, user: &str, _domain: &str) -> Option<[u8; 16]> {
        (user.eq_ignore_ascii_case("test")).then(|| nt_hash("Passw0rd"))
    }
    fn check_password(&mut self, user: &str, password: &str) -> bool {
        user.eq_ignore_ascii_case("test") && password == "Passw0rd"
    }
    fn nla_possible(&mut self) -> bool {
        self.nla
    }
    fn random(&mut self, out: &mut [u8]) {
        for b in out {
            self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            *b = (self.seed >> 33) as u8;
        }
    }
    fn filetime(&mut self) -> u64 {
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        (unix.as_secs() + 11_644_473_600) * 10_000_000
    }
    fn machine(&self) -> &str {
        "FOSSAI-HOST"
    }
}

const W: usize = 1024;
const H: usize = 768;

fn paint(frame: &mut [u32], t: usize, clicks: &[(u16, u16)]) {
    for y in 0..H {
        for x in 0..W {
            let r = (x * 255 / W) as u32;
            let g = (y * 255 / H) as u32;
            frame[y * W + x] = (r << 16) | (g << 8) | 0x40;
        }
    }
    // Flat panel at the bottom, a moving white square, red dots at clicks.
    for y in H - 48..H {
        for x in 0..W {
            frame[y * W + x] = 0x00202830;
        }
    }
    let sx = (t * 8) % (W - 64);
    for y in 100..164 {
        for x in sx..sx + 64 {
            frame[y * W + x] = 0x00FFFFFF;
        }
    }
    for &(cx, cy) in clicks {
        for y in cy.saturating_sub(4)..(cy + 4).min(H as u16) {
            for x in cx.saturating_sub(4)..(cx + 4).min(W as u16) {
                frame[usize::from(y) * W + usize::from(x)] = 0x00FF0000;
            }
        }
    }
}

fn load_ppm(path: &str) -> Vec<u32> {
    let data = std::fs::read(path).expect("image");
    let mut fields = Vec::new();
    let mut at = 0;
    while fields.len() < 4 {
        while data[at].is_ascii_whitespace() {
            at += 1;
        }
        let start = at;
        while !data[at].is_ascii_whitespace() {
            at += 1;
        }
        fields.push(String::from_utf8_lossy(&data[start..at]).into_owned());
    }
    at += 1;
    let (iw, ih): (usize, usize) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
    let mut frame = vec![0x0080_8080u32; W * H];
    for y in 0..H.min(ih) {
        for x in 0..W.min(iw) {
            let p = &data[at + (y * iw + x) * 3..];
            frame[y * W + x] = (u32::from(p[0]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[2]);
        }
    }
    frame
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let port: u16 = args.get(1).and_then(|p| p.parse().ok()).unwrap_or(13390);
    let nla = !args.iter().any(|a| a == "--no-nla");
    let raw = args.iter().any(|a| a == "--raw");
    let trace = args.iter().any(|a| a == "--trace");
    // What rdpd sends right after activation too: the clipboard and sound
    // channels open, a pointer picture of this size (0 - none).
    let channels = args.iter().any(|a| a == "--channels");
    let hide = args.iter().any(|a| a == "--hide");
    let moving = args.iter().any(|a| a == "--moving");
    // The whole screen again in every frame (20 a second): a lot of data.
    let flood = args.iter().any(|a| a == "--flood");
    let tile: usize = args.iter().position(|a| a == "--tile").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(64);
    // A real picture instead of the gradient: a binary PPM (a guest shot of
    // the harness), its top left corner.
    let image: Option<Vec<u32>> = args.iter().position(|a| a == "--image").and_then(|i| args.get(i + 1)).map(|path| load_ppm(path));
    let pointer: u16 = args.iter().position(|a| a == "--pointer").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(0);
    let host_key = HostKey::from_secret(&[0x24; 32], "FOSSAI-HOST").unwrap();
    let listener = TcpListener::bind(("0.0.0.0", port)).unwrap();
    println!("listening on {port}, NLA {nla}");
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        println!("client {:?}", stream.peer_addr());
        let mut host = TestHost { nla, seed: 0x1234_5678 };
        let mut server = Server::new(host_key.clone(), W as u16, H as u16);
        server.planar = !raw;
        server.trace = trace;
        if let Some(max) = args.iter().position(|a| a == "--max").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()) {
            server.max_update = max;
        }
        let mut frame = vec![0u32; W * H];
        let mut previous = vec![0u32; W * H];
        let mut clicks: Vec<(u16, u16)> = Vec::new();
        let mut t = 0usize;
        let mut full = false;
        let mut last = Instant::now();
        let mut buf = vec![0u8; 65536];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => {
                    println!("closed by client");
                    break;
                }
                Ok(n) => server.feed(&buf[..n], &mut host),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => {
                    println!("read error {e}");
                    break;
                }
            }
            for event in server.take_events() {
                match event {
                    Event::Log(line) => println!("rdp: {line}"),
                    Event::Active { .. } => {
                        full = true;
                        if channels {
                            for message in rdp::cliprdr::Clipboard::default().start() {
                                server.send_channel("cliprdr", &message);
                            }
                            server.send_channel("rdpsnd", &rdp::rdpsnd::Sound::default().start());
                        }
                        if pointer > 0 {
                            let n = usize::from(pointer);
                            let picture: Vec<u32> = (0..n * n).map(|i| if (i % n) < n / 2 { 0xFF00_FF00 } else { 0x8000_00FF }).collect();
                            server.send_pointer(0, pointer, pointer, 1, 1, &picture);
                            server.send_pointer_cached(0);
                        }
                        if hide {
                            server.send_pointer_hidden();
                        }
                    }
                    Event::Refresh => full = true,
                    Event::Input(input) => {
                        println!("input {input:?}");
                        if let rdp::pdu::Input::Mouse { flags, x, y } = input {
                            if flags & 0x8000 != 0 {
                                clicks.push((x, y));
                            }
                        }
                    }
                    other => println!("event {other:?}"),
                }
            }
            if server.is_active() && last.elapsed() >= Duration::from_millis(50) {
                last = Instant::now();
                t += 1;
                match &image {
                    Some(picture) => {
                        frame.copy_from_slice(picture);
                        if moving {
                            let sx = (t * 8) % (W - 64);
                            for y in 100..164 {
                                frame[y * W + sx..y * W + sx + 64].fill(0x00FF_FFFF);
                            }
                        }
                    }
                    None => paint(&mut frame, t, &clicks),
                }
                let mut rects = Vec::new();
                for ty in (0..H).step_by(tile) {
                    for tx in (0..W).step_by(tile) {
                        let w = tile.min(W - tx);
                        let h = tile.min(H - ty);
                        let changed = full || (ty..ty + h).any(|y| frame[y * W + tx..y * W + tx + w] != previous[y * W + tx..y * W + tx + w]);
                        if changed {
                            rects.push(Rect { x: tx as u16, y: ty as u16, w: w as u16, h: h as u16 });
                        }
                    }
                }
                full = flood;
                if !rects.is_empty() {
                    let bytes = server.send_bitmaps(&rects, &frame, W);
                    if t % 20 == 1 {
                        println!("frame {t}: {} tiles, {bytes} bytes", rects.len());
                    }
                }
                previous.copy_from_slice(&frame);
            }
            let out = server.take_outgoing();
            if !out.is_empty() && stream.write_all(&out).is_err() {
                println!("write failed");
                break;
            }
            if server.closed().is_some() {
                println!("closed: {:?}", server.closed());
                break;
            }
        }
    }
}
