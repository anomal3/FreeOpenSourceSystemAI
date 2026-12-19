//! A real RDP client against the guest (29.11, scenario `rdp`): FreeRDP 3
//! (`xfreerdp3`) under Xvfb in a Docker container (Docker Desktop on the
//! Windows host), connected to the port QEMU forwards to the guest's 3389.
//!
//! The container image `fossai-rdpclient` is built on first use from
//! `rdpclient/Dockerfile` (Debian trixie from mirror.yandex.ru: deb.debian.org
//! does not answer from Docker on Roman's PC). The client is driven by an
//! actions file (`sleep`, `shot`, `click`, `move`, `type`, `key`, `wheel` —
//! see `rdpclient/run.sh`); its screenshots go to `photos/tests` as
//! `<prefix>-rdp-<name>.png`, its log to `build/test/<prefix>-rdp-<n>.log`.
//!
//! The container reaches the host's loopback as `host.docker.internal`, so
//! the `127.0.0.1` forward of QEMU is enough.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::paths;

/// The image name; the tag is a hash of the two files, so a changed
/// Dockerfile or script builds a new image by itself.
fn image() -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in DOCKERFILE.bytes().chain(RUN_SH.bytes()).filter(|&b| b != b'\r') {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fossai-rdpclient:{:012x}", hash >> 16)
}
const DOCKERFILE: &str = include_str!("rdpclient/Dockerfile");
const RUN_SH: &str = include_str!("rdpclient/run.sh");

/// The docker CLI: on PATH, else where Docker Desktop puts it.
fn docker() -> PathBuf {
    let installed = PathBuf::from(r"C:\Program Files\Docker\Docker\resources\bin\docker.exe");
    if Command::new("docker").arg("--version").output().is_ok_and(|o| o.status.success()) {
        PathBuf::from("docker")
    } else {
        installed
    }
}

fn ensure_image(docker: &Path) -> Result<String> {
    let image = image();
    let have = Command::new(docker).args(["image", "inspect", &image]).output().context("docker не запускается — запущен ли Docker Desktop?")?;
    if have.status.success() {
        return Ok(image);
    }
    let dir = paths::test_dir().join("rdpclient-image");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("Dockerfile"), DOCKERFILE)?;
    // LF only: the script runs in Linux.
    std::fs::write(dir.join("run.sh"), RUN_SH.replace("\r\n", "\n"))?;
    say!("             собираю образ {image} (FreeRDP 3 + Xvfb), один раз");
    let status = Command::new(docker).args(["build", "-t", &image]).arg(&dir).status()?;
    if !status.success() {
        bail!("docker build {image} не удался");
    }
    Ok(image)
}

/// Build the client image before the guest boots: a build in the middle of
/// a scenario leaves the guest without input long enough to end its session.
pub fn prepare() -> Result<()> {
    ensure_image(&docker()).map(|_| ())
}

/// What the client printed and the shots it took.
pub struct Outcome {
    pub log: String,
    pub shots: Vec<PathBuf>,
}

/// Run the client once: `user`/`password` against `127.0.0.1:port` of the
/// host, `actions` one per line. `size` — the client's screen (and the
/// session's, 11.12); `args` — more switches of `xfreerdp3`; `tick` is
/// called with the time since the start while the client runs (a shot of
/// the guest during the session).
#[allow(clippy::too_many_arguments)]
pub fn run(
    port: u16,
    user: &str,
    password: &str,
    actions: &str,
    size: (u32, u32),
    args: &[&str],
    prefix: &str,
    index: usize,
    timeout: Duration,
    mut tick: impl FnMut(Duration),
) -> Result<Outcome> {
    let docker = docker();
    let image = ensure_image(&docker)?;
    let out = paths::test_dir().join(format!("{prefix}-rdp-{index}"));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out)?;
    std::fs::write(out.join("actions.txt"), actions.replace("\r\n", "\n"))?;
    let started = Instant::now();
    let mut cmd = Command::new(&docker);
    cmd.args(["run", "--rm"]);
    // Docker Desktop (Windows) reaches the host's loopback as
    // `host.docker.internal`; Docker on Linux (CI) has no such name, the
    // container shares the host's network instead.
    let host = if cfg!(windows) {
        "host.docker.internal"
    } else {
        cmd.args(["--network", "host"]);
        "127.0.0.1"
    };
    // Its own X display (18.12): in the host's network namespace the abstract
    // X socket is shared by all containers, and two clients of parallel
    // guests on `:1` took each other's display. The forwarded port is
    // unique per guest, so it names the display.
    cmd.args(["-e", &format!("FOSSAI_X_DISPLAY={}", 100 + u32::from(port) % 30_000)]);
    let mut child = cmd
        .arg("-v")
        .arg(format!("{}:/out", out.display()))
        .args([image.as_str(), host, &port.to_string(), user, password, &size.0.to_string(), &size.1.to_string()])
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("docker run")?;
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                say!("             контейнер клиента вышел с {status}");
            }
            break;
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            bail!("клиент RDP не уложился в {} с", timeout.as_secs());
        }
        tick(started.elapsed());
        std::thread::sleep(Duration::from_millis(200));
    }
    let mut log = std::fs::read_to_string(out.join("client.log")).unwrap_or_default();
    // What the actions saw (clipboard) — after the client's own lines.
    log.push_str(&std::fs::read_to_string(out.join("events.log")).unwrap_or_default());
    std::fs::write(paths::test_dir().join(format!("{prefix}-rdp-{index}.log")), &log).ok();
    let mut shots = Vec::new();
    std::fs::create_dir_all(paths::shots_dir()).ok();
    for line in actions.lines() {
        if let Some(name) = line.trim().strip_prefix("shot ") {
            let from = out.join(format!("{}.png", name.trim()));
            let to = paths::shots_dir().join(format!("{prefix}-rdp-{}.png", name.trim()));
            if std::fs::copy(&from, &to).is_ok() {
                shots.push(to);
            }
        }
    }
    Ok(Outcome { log, shots })
}

/// How many different colors the shot has in the client's window area —
/// a black or empty window has a handful, a desktop thousands.
pub fn colors(path: &Path) -> Result<usize> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut buf)?;
    let channels = info.color_type.samples();
    let mut seen = std::collections::HashSet::new();
    for pixel in buf[..info.buffer_size()].chunks(channels) {
        if pixel.len() >= 3 {
            seen.insert((pixel[0], pixel[1], pixel[2]));
        }
    }
    Ok(seen.len())
}

pub fn load(path: &Path) -> Result<(u32, u32, usize, Vec<u8>)> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).with_context(|| format!("{}", path.display()))?));
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut buf)?;
    buf.truncate(info.buffer_size());
    Ok((info.width, info.height, info.color_type.samples(), buf))
}

/// 13.12: the part `(x, y, w, h)` of a shot against the whole shot scaled
/// to `w`×`h` by nearest points (as `mstsc` scales a remote picture that does
/// not fit its window): `(points within ±24 per channel, points)`.
pub fn mirror(shot: &Path, part: (i32, i32, u32, u32)) -> Result<(usize, usize)> {
    let (sw, sh, n, buf) = load(shot)?;
    let (px, py, pw, ph) = part;
    if px < 0 || py < 0 || pw == 0 || ph == 0 || px as u32 + pw > sw || py as u32 + ph > sh {
        anyhow::bail!("picture {part:?} is not inside the shot {sw}x{sh}");
    }
    let mut same = 0;
    for dy in 0..ph as usize {
        let sy = (dy * sh as usize / ph as usize).min(sh as usize - 1);
        for dx in 0..pw as usize {
            let sx = (dx * sw as usize / pw as usize).min(sw as usize - 1);
            let a = &buf[((py as usize + dy) * sw as usize + px as usize + dx) * n..][..3];
            let b = &buf[(sy * sw as usize + sx) * n..][..3];
            if a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 24) {
                same += 1;
            }
        }
    }
    Ok((same, pw as usize * ph as usize))
}

/// 14.12: 64×64 tiles where the client's shot differs from the guest's
/// (more than 2 % of the points off by more than ±24 per channel): stale
/// tiles left on the client. Answer: the tiles' corners.
pub fn stale_tiles(client: &Path, guest: &Path) -> Result<Vec<(u32, u32)>> {
    let (cw, ch, cn, cbuf) = load(client)?;
    let (gw, gh, gn, gbuf) = load(guest)?;
    let (w, h) = (gw.min(cw), gh.min(ch));
    let mut stale = Vec::new();
    for ty in (0..h).step_by(64) {
        for tx in (0..w).step_by(64) {
            let (tw, th) = (64.min(w - tx), 64.min(h - ty));
            let mut off = 0;
            for y in ty..ty + th {
                for x in tx..tx + tw {
                    let c = &cbuf[(y as usize * cw as usize + x as usize) * cn..][..3];
                    let g = &gbuf[(y as usize * gw as usize + x as usize) * gn..][..3];
                    if !c.iter().zip(g).all(|(a, b)| a.abs_diff(*b) <= 24) {
                        off += 1;
                    }
                }
            }
            if off * 50 > tw * th {
                stale.push((tx, ty));
            }
        }
    }
    Ok(stale)
}

/// Compare the client's shot (window at 0,0) with the guest's own shot over
/// the guest's size: `(points within ±12 per channel, points)`.
pub fn compare(client: &Path, guest: &Path) -> Result<(usize, usize)> {
    let (cw, ch, cn, cbuf) = load(client)?;
    let (gw, gh, gn, gbuf) = load(guest)?;
    let (w, h) = (gw.min(cw), gh.min(ch));
    let mut same = 0;
    for y in 0..h as usize {
        for x in 0..w as usize {
            let c = &cbuf[(y * cw as usize + x) * cn..][..3];
            let g = &gbuf[(y * gw as usize + x) * gn..][..3];
            if c.iter().zip(g).all(|(a, b)| a.abs_diff(*b) <= 12) {
                same += 1;
            }
        }
    }
    Ok((same, gw as usize * gh as usize))
}
