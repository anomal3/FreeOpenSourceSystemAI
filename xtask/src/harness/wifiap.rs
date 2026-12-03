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
pub fn start(log_path: std::path::PathBuf) -> Result<(VirtualAir, String)> {
    let socket = UdpSocket::bind("127.0.0.1:0").context("virtual air: no UDP port")?;
    let ours = socket.local_addr()?.port();
    // QEMU's own port: taken and let go, QEMU binds it next.
    let theirs = UdpSocket::bind("127.0.0.1:0")?.local_addr()?.port();
    socket.connect(("127.0.0.1", theirs))?;
    socket.set_read_timeout(Some(Duration::from_millis(5)))?;
    let netdev = format!("socket,id=wifiair,udp=127.0.0.1:{ours},localaddr=127.0.0.1:{theirs}");
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let worker = std::thread::spawn(move || run(socket, flag, log_path));
    Ok((VirtualAir { stop, worker: Some(worker) }, netdev))
}

fn network(ssid: &str, last: u8, channel: u8, security: ApSecurity) -> (AccessPoint, Services) {
    let bssid = [0x02, 0x57, 0x41, 0xa0, 0x00, last];
    let cfg = ApConfig { ssid: ssid.as_bytes().to_vec(), bssid, channel: Channel::new(channel), security, country: Some(*b"RU") };
    (AccessPoint::new(cfg, random), Services::new(bssid))
}

fn run(socket: UdpSocket, stop: Arc<AtomicBool>, log_path: std::path::PathBuf) {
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
        network("FossAiWPA3", 2, 11, ApSecurity::Wpa3(password)),
        network("FossAiOpen", 3, 36, ApSecurity::Open),
    ];
    let started = Instant::now();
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
        let Ok(len) = socket.recv(&mut buf) else { continue };
        let Some((channel, _, frame)) = reassembly.push(&buf[..len]) else { continue };
        for (ap, services) in aps.iter_mut() {
            let (air_out, up) = ap.on_frame(now, &frame, Channel::new(channel));
            let ap_channel = ap.cfg.channel.number;
            for out in air_out {
                send(&socket, ap_channel, &out);
            }
            for eth in up {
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
    note("air: down");
}
