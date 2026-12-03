//! The real `mstsc` of the Windows host against the guest (03.12, scenario
//! `rdp-mstsc`). FreeRDP in Docker (`rdpclient`) never showed what Windows
//! does differently: mstsc asks for four static channels, and a fixed user
//! channel 1007 was also the id of the fourth one — mstsc joined it again
//! and again and the service dropped the stuck handshake at 30 s (0x904 on
//! Roman's machine). Only the client Roman uses catches such things.
//!
//! `mstsc/drive.ps1` keeps the account in the credential store for
//! `TERMSRV/127.0.0.1` (removed afterwards), writes an .rdp file
//! (no certificate warning, CredSSP on or off), presses «Подключить» in the
//! publisher warning of unsigned .rdp files, runs the actions (`sleep`,
//! `shot`, `click`, `move`, `type`, `key`, `close`) and prints what happened,
//! with the disconnect reason from mstsc's own event log. The window opens on
//! the desktop of the PC: run this scenario when the screen may be used.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::paths;

const DRIVE_PS1: &str = include_str!("mstsc/drive.ps1");

/// What the driver printed and the shots it took.
pub struct Outcome {
    pub log: String,
    pub shots: Vec<PathBuf>,
}

/// One mstsc session against `127.0.0.1:port` (a port other than 3389:
/// mstsc refuses a loopback connection to its own 3389). `nla` — CredSSP
/// allowed (`enablecredsspsupport`); `size` — the session size to ask for.
#[allow(clippy::too_many_arguments)]
pub fn run(port: u16, user: &str, password: &str, nla: bool, actions: &str, size: (u32, u32), prefix: &str, index: usize, timeout: Duration) -> Result<Outcome> {
    if !cfg!(windows) {
        bail!("mstsc есть только в Windows");
    }
    let work = paths::test_dir().join(format!("{prefix}-mstsc-{index}"));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    // Windows PowerShell 5 reads a script without BOM as ANSI: the Russian
    // button names would not match.
    let script = work.join("drive.ps1");
    std::fs::write(&script, format!("\u{feff}{}", DRIVE_PS1.replace("\r\n", "\n").replace('\n', "\r\n")))?;
    std::fs::write(work.join("actions.txt"), actions.replace("\r\n", "\n"))?;
    std::fs::create_dir_all(paths::shots_dir()).ok();
    let shot_prefix = paths::shots_dir().join(format!("{prefix}-mstsc-"));
    let started = Instant::now();
    let mut child = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .args(["-Port", &port.to_string(), "-User", user, "-Password", password, "-CredSsp", if nla { "1" } else { "0" }])
        .arg("-ActionsFile")
        .arg(work.join("actions.txt"))
        .arg("-Work")
        .arg(&work)
        .arg("-ShotPrefix")
        .arg(&shot_prefix)
        .args(["-Width", &size.0.to_string(), "-Height", &size.1.to_string(), "-Seconds", &timeout.as_secs().to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("powershell")?;
    let mut stdout = child.stdout.take().context("stdout")?;
    let mut stderr = child.stderr.take().context("stderr")?;
    let out = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stderr, &mut text);
        text
    });
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if started.elapsed() > timeout + Duration::from_secs(60) {
            let _ = child.kill();
            bail!("mstsc не уложился в {} с", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let mut log = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    let errors = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    if !errors.trim().is_empty() {
        log.push_str("powershell stderr:\n");
        log.push_str(&errors);
    }
    std::fs::write(paths::test_dir().join(format!("{prefix}-mstsc-{index}.log")), &log).ok();
    let shots = actions
        .lines()
        .filter_map(|line| line.trim().strip_prefix("shot "))
        .map(|name| paths::shots_dir().join(format!("{prefix}-mstsc-{}.png", name.trim())))
        .filter(|path| path.exists())
        .collect();
    let _ = std::fs::remove_dir_all(&work);
    Ok(Outcome { log, shots })
}
