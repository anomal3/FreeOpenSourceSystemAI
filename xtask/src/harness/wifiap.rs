//! The harness's side of the virtual Wi-Fi air (03.12), like hostapd on
//! `mac80211_hwsim`: QEMU's network card `-netdev socket,udp=…` with the MAC
//! prefix 02:57:41 carries 802.11 frames (`wifi::air`) between the guest's
//! station and the test access points here (`wifi::ap`).
//!
//! Three networks on three channels:
//! * `FossAiTest` — WPA2-Personal, channel 6, password [`PASSWORD`];
//! * `FossAiWPA3` — WPA3-Personal (SAE, PMF), channel 11, the same password;
//! * `FossAiOpen` — open, channel 36 (5 GHz).
//!
//! Behind every access point the same little network: `192.168.77.1`
//! answers ARP and ping and leases `192.168.77.10…` by DHCP. The log of the
//! access points goes to `build/test/<prefix>-wifiap.log`.

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use wifi::air::{self, Reassembly};
use wifi::ap::{AccessPoint, ApConfig, ApSecurity, Services};
use wifi::radio::Channel;

/// The way out of the fourth network (`{wan}`, 23.12): `FossAiNet`, channel 1,
/// WPA2. Its Ethernet frames go to QEMU's user network through a hub, so the
/// guest has the internet behind a Wi-Fi of a real pace: every frame of either
/// side takes its air time, what does not fit the access point's queue is
/// dropped - as a home router does.
pub struct Wan {
    socket: UdpSocket,
}

/// Air time of a frame: contention, preamble, acknowledgement.
const FRAME_US: f64 = 250.0;
/// Megabits per second of the payload (802.11n, one stream).
const MBIT: f64 = 65.0;
/// One frame in this many is lost for good, either way when
/// `FOSSAI_AIR_LOST_OF` says so (100 - a usual home; it needs `FOSSAI_WAN`: the
/// TCP of QEMU's network stops for good on losses); and every
/// [`GAP_EVERY_US`] nothing gets through for [`GAP_US`] - what a neighbour's
/// network and a card with a full receive ring do.
const GAP_EVERY_US: f64 = 2_000_000.0;
const GAP_US: f64 = 40_000.0;
/// Frames the access point keeps for its station.
const AP_QUEUE: usize = 1000;

/// One line of a TCP frame for the log: who, ports, numbers, flags, window,
/// options (the last frames of a run are at the end of the log).
fn tcp_line(eth: &[u8]) -> Option<String> {
    if eth.get(12..14)? != [8, 0] || *eth.get(23)? != 6 {
        return None;
    }
    let total = usize::from(u16::from_be_bytes([eth[16], eth[17]]));
    let at = 14 + usize::from(eth[14] & 15) * 4;
    let tcp = eth.get(at..14 + total)?;
    let word = |i: usize| u32::from_be_bytes([tcp[i], tcp[i + 1], tcp[i + 2], tcp[i + 3]]);
    let port = |i: usize| u16::from_be_bytes([tcp[i], tcp[i + 1]]);
    let head = usize::from(*tcp.get(12)? >> 4) * 4;
    let options: String = tcp.get(20..head)?.iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("{}>{} seq {} ack {} len {} flags {:02x} win {} {options}", port(0), port(2), word(4), word(8), tcp.len() - head, tcp[13], port(14)))
}

/// The way out and the arguments of QEMU for it.
///
/// `FOSSAI_WAN=127.0.0.1:<port>` - instead of QEMU's network a program of
/// yours on that UDP port, a frame in a datagram: the TCP of QEMU's network
/// repeats a lost segment by timer only, no server of the internet is so slow.
pub fn wan() -> Result<(Wan, Vec<String>)> {
    if let Ok(peer) = std::env::var("FOSSAI_WAN") {
        let socket = UdpSocket::bind("127.0.0.1:0").context("virtual air: no UDP port")?;
        socket.connect(&peer)?;
        socket.set_nonblocking(true)?;
        return Ok((Wan { socket }, Vec::new()));
    }
    let socket = UdpSocket::bind("127.0.0.1:0").context("virtual air: no UDP port")?;
    let ours = socket.local_addr()?.port();
    let theirs = UdpSocket::bind("127.0.0.1:0")?.local_addr()?.port();
    socket.connect(("127.0.0.1", theirs))?;
    socket.set_nonblocking(true)?;
    let mut args = Vec::new();
    for value in [
        String::from("user,id=wanuser"),
        format!("socket,id=wansock,udp=127.0.0.1:{ours},localaddr=127.0.0.1:{theirs}"),
        String::from("hubport,id=wanhub1,hubid=7,netdev=wanuser"),
        String::from("hubport,id=wanhub2,hubid=7,netdev=wansock"),
    ] {
        args.push(String::from("-netdev"));
        args.push(value);
    }
    Ok((Wan { socket }, args))
}

/// Password of the protected test networks.
pub const PASSWORD: &str = "fossai-test-1";

/// The running air; stops when dropped.
pub struct VirtualAir {
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for VirtualAir {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn random(buf: &mut [u8]) {
    use std::sync::atomic::AtomicU64;
    static STATE: AtomicU64 = AtomicU64::new(0);
    let mut x = STATE.load(Ordering::Relaxed);
    if x == 0 {
        x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x9e37_79b9, |d| d.as_nanos() as u64) | 1;
    }
    for byte in buf.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *byte = (x >> 24) as u8;
    }
    STATE.store(x, Ordering::Relaxed);
}

/// Start the air; returns it and the `-netdev` value for QEMU.
pub fn start(log_path: std::path::PathBuf, wan: Option<Wan>) -> Result<(VirtualAir, String)> {
    let socket = UdpSocket::bind("127.0.0.1:0").context("virtual air: no UDP port")?;
    let ours = socket.local_addr()?.port();
    // QEMU's own port: taken and let go, QEMU binds it next.
    let theirs = UdpSocket::bind("127.0.0.1:0")?.local_addr()?.port();
    socket.connect(("127.0.0.1", theirs))?;
    if wan.is_some() {
        socket.set_nonblocking(true)?;
    } else {
        socket.set_read_timeout(Some(Duration::from_millis(5)))?;
    }
    let netdev = format!("socket,id=wifiair,udp=127.0.0.1:{ours},localaddr=127.0.0.1:{theirs}");
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let worker = std::thread::spawn(move || run(socket, flag, log_path, wan));
    Ok((VirtualAir { stop, worker: Some(worker) }, netdev))
}

fn network(ssid: &str, last: u8, channel: u8, security: ApSecurity) -> (AccessPoint, Services) {
    let bssid = [0x02, 0x57, 0x41, 0xa0, 0x00, last];
    let cfg = ApConfig { ssid: ssid.as_bytes().to_vec(), bssid, channel: Channel::new(channel), security, country: Some(*b"RU") };
    (AccessPoint::new(cfg, random), Services::new(bssid))
}

fn run(socket: UdpSocket, stop: Arc<AtomicBool>, log_path: std::path::PathBuf, wan: Option<Wan>) {
    use std::io::Write;
    let mut log = std::fs::File::create(&log_path).ok();
    let mut note = |line: &str| {
        if let Some(file) = log.as_mut() {
            let _ = writeln!(file, "{line}");
        }
    };
    let password = PASSWORD.as_bytes().to_vec();
    let mut aps = vec![
        network("FossAiTest", 1, 6, ApSecurity::Wpa2(password.clone())),
        network("FossAiWPA3", 2, 11, ApSecurity::Wpa3(password.clone())),
        network("FossAiOpen", 3, 36, ApSecurity::Open),
    ];
    if wan.is_some() {
        aps.push(network("FossAiNet", 4, 1, ApSecurity::Wpa2(password)));
    }
    let started = Instant::now();
    let mut down: std::collections::VecDeque<Vec<u8>> = std::collections::VecDeque::new();
    // The air is taken until this moment (us).
    let mut air_until = 0f64;
    let (mut dropped, mut told) = (0u64, 0u64);
    let (mut to_station, mut from_station, mut gone) = (0u64, 0u64, 0u64);
    let air_time = |len: usize| FRAME_US + len as f64 * 8.0 / MBIT;
    let mut wan_buf = vec![0u8; 2048];
    let mut last: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut keep = |now: u64, way: &str, eth: &[u8]| {
        if let Some(line) = tcp_line(eth) {
            if last.len() >= 400 {
                last.pop_front();
            }
            last.push_back(format!("{now:>7} {way} {line}"));
        }
    };
    let lost_of = std::env::var("FOSSAI_AIR_LOST_OF").ok().and_then(|v| v.parse::<u64>().ok());
    let lost = |started: &Instant| {
        let Some(lost_of) = lost_of else { return false };
        let mut dice = [0u8; 2];
        random(&mut dice);
        let us = started.elapsed().as_micros() as f64;
        us > 25_000_000.0 && (us % GAP_EVERY_US < GAP_US || u64::from(u16::from_le_bytes(dice)) % lost_of.max(1) == 0)
    };
    let mut reassembly = Reassembly::default();
    let mut buf = vec![0u8; 2048];
    let mut id = 0u8;
    let source = [0x02, 0x57, 0x41, 0xff, 0xff, 0xfe];
    let mut send = |socket: &UdpSocket, channel: u8, frame: &[u8]| {
        id = id.wrapping_add(1);
        for part in air::encapsulate(&source, channel, -42, id, frame) {
            let _ = socket.send(&part);
        }
    };
    note("air: up");
    while !stop.load(Ordering::Acquire) {
        let now = started.elapsed().as_millis() as u64;
        for (ap, _) in aps.iter_mut() {
            let channel = ap.cfg.channel.number;
            for frame in ap.poll(now) {
                send(&socket, channel, &frame);
            }
        }
        if let Some(wan) = wan.as_ref() {
            while let Ok(len) = wan.socket.recv(&mut wan_buf) {
                if down.len() < AP_QUEUE {
                    down.push_back(wan_buf[..len].to_vec());
                } else {
                    dropped += 1;
                }
            }
            let now_us = started.elapsed().as_micros() as f64;
            // An idle air saves up nothing but the sleep of this loop.
            air_until = air_until.max(now_us - 2_000.0);
            while air_until < now_us {
                let Some(eth) = down.pop_front() else { break };
                air_until += air_time(eth.len());
                let is_lost = lost(&started);
                keep(now, if is_lost { "down LOST" } else { "down" }, &eth);
                if is_lost {
                    gone += 1;
                    continue;
                }
                to_station += 1;
                let (ap, _) = aps.last_mut().expect("the network with a way out");
                for out in ap.send_ethernet(&eth) {
                    send(&socket, 1, &out);
                }
            }
            if now >= told + 5_000 {
                told = now;
                note(&format!("{now:>7} ms FossAiNet: to the station {to_station}, from it {from_station}, waiting {}, no room {dropped}, lost {gone}", down.len()));
            }
        }
        let Ok(len) = socket.recv(&mut buf) else {
            if wan.is_some() {
                std::thread::sleep(Duration::from_micros(200));
            }
            continue;
        };
        let Some((channel, _, frame)) = reassembly.push(&buf[..len]) else { continue };
        for (ap, services) in aps.iter_mut() {
            let (air_out, up) = ap.on_frame(now, &frame, Channel::new(channel));
            let ap_channel = ap.cfg.channel.number;
            for out in air_out {
                send(&socket, ap_channel, &out);
            }
            for eth in up {
                if let (Some(wan), true) = (wan.as_ref(), ap_channel == 1) {
                    air_until += air_time(eth.len());
                    from_station += 1;
                    let is_lost = lost(&started);
                    keep(now, if is_lost { "up   LOST" } else { "up  " }, &eth);
                    if is_lost {
                        gone += 1;
                    } else {
                        let _ = wan.socket.send(&eth);
                    }
                    continue;
                }
                for reply in services.handle(&eth) {
                    for out in ap.send_ethernet(&reply) {
                        send(&socket, ap_channel, &out);
                    }
                }
            }
            let name = String::from_utf8_lossy(&ap.cfg.ssid).into_owned();
            for line in ap.log.drain(..).chain(services.log.drain(..)) {
                note(&format!("{now:>7} ms {name}: {line}"));
            }
        }
    }
    drop(keep);
    for line in last {
        note(&line);
    }
    note("air: down");
}
