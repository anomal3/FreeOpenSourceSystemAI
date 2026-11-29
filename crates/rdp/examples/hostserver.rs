//! The RDP server of FossAi on the host, for checks against real clients
//! (FreeRDP in Docker, mstsc): a synthetic 1024x768 desktop, input printed.
//!
//! ```text
//!   cargo run -p rdp --example hostserver -- 13390 [--no-nla] [--raw]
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let port: u16 = args.get(1).and_then(|p| p.parse().ok()).unwrap_or(13390);
    let nla = !args.iter().any(|a| a == "--no-nla");
    let raw = args.iter().any(|a| a == "--raw");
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
                    Event::Active { .. } | Event::Refresh => full = true,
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
                paint(&mut frame, t, &clicks);
                let mut rects = Vec::new();
                for ty in (0..H).step_by(64) {
                    for tx in (0..W).step_by(64) {
                        let w = 64.min(W - tx);
                        let h = 64.min(H - ty);
                        let changed = full || (ty..ty + h).any(|y| frame[y * W + tx..y * W + tx + w] != previous[y * W + tx..y * W + tx + w]);
                        if changed {
                            rects.push(Rect { x: tx as u16, y: ty as u16, w: w as u16, h: h as u16 });
                        }
                    }
                }
                full = false;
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
