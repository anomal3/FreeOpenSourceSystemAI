//! Удаление: следы в домашнем каталоге — сразу, от имени человека; пакет и
//! системные следы — заданием для `/bin/appwiz --system <файл>`, которое ядро
//! запускает от root только после окна UAC (`elevate …`, `ui::uac`).
//!
//! Задание — строки `<номер>\t<действие>\t<аргументы…>` в
//! `/tmp/appwiz-<pid>.job`; ответ — `<номер>\tok\t<байты>\t<имя в корзине>`
//! или `<номер>\tfail\t<почему>` в `<задание>.out` и последней строкой `done`.
//! Помощник проверяет каждую строку сам: путь — только внутри `/opt`,
//! `/var/lib`, `/var/cache`, `/var/log`, `/etc`, домашних каталогов и не из
//! списка «никогда не трогать», корзина — только `~/.local/share/Trash`.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sysconf::uninstall as un;
use user_progs::println;

use crate::fsops::{self, join, read_text};
use crate::scan::{Places, Trace, What};

/// Итог одного следа.
#[derive(Clone)]
pub enum Outcome {
    Done { bytes: u64, trash: String },
    Failed(String),
}

/// Строка задания помощника.
pub fn job_line(index: usize, trace: &Trace) -> Option<String> {
    Some(match &trace.what {
        What::Path { path, skip } => {
            let mut line = format!("{index}\tpath\t{path}");
            for s in skip {
                line.push('\t');
                line.push_str(s);
            }
            line
        }
        What::Reg { scope: "system", keys, file } => {
            let mut line = format!("{index}\treg");
            for (key, _) in keys {
                line.push('\t');
                line.push_str(key);
            }
            if !file.is_empty() {
                line.push_str(&format!("\t@{file}"));
            }
            line
        }
        What::WineReg { file, roots } => format!("{index}\twreg\t{file}\t{}", roots.join("\t")),
        What::Autostart(text) => format!("{index}\tauto\t{text}"),
        _ => return None,
    })
}

/// Резервная копия ключей реестра отмеченных следов (текст) или пусто.
pub fn registry_backup(traces: &[Trace], owner: &str) -> String {
    let mut fossai = String::new();
    let mut wine = String::new();
    for trace in traces.iter().filter(|t| t.checked) {
        match &trace.what {
            What::Reg { scope, keys, .. } => {
                for (key, value) in keys {
                    fossai.push_str(&format!("reg set {scope} {key} {}\n", sysconf::store::escape(value)));
                }
            }
            What::WineReg { file, roots } => {
                let Some(text) = read_text(file, crate::inv::REG_LIMIT) else { continue };
                let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
                let (_, removed) = un::wine_cut(&text, &roots);
                if !removed.is_empty() {
                    wine.push_str(&format!(";; {file}\n{}\n{removed}\n", un::WINE_BACKUP_HEAD.trim_end()));
                }
            }
            _ => {}
        }
    }
    if fossai.is_empty() && wine.is_empty() {
        return String::new();
    }
    let mut out = format!("# Резервная копия реестра: «{owner}» (Программы и компоненты, FossAi)\n");
    if !fossai.is_empty() {
        out.push_str("# Ключи FossAi: вернуть - выполнить строки в терминале (system - от root)\n");
        out.push_str(&fossai);
    }
    if !wine.is_empty() {
        out.push_str("# Реестр Wine: вернуть - wine regedit <этот файл> (по одному разделу на префикс)\n");
        out.push_str(&wine);
    }
    out
}

/// Убрать ключи FossAi; пустой файл раздела — тоже.
fn remove_keys(scope: &str, keys: &[(String, String)], file: &str) -> Outcome {
    let mut failed = 0;
    for (key, _) in keys {
        if user_progs::reg_remove(scope, key).is_err() {
            failed += 1;
        }
    }
    if !file.is_empty() {
        let empty = read_text(file, 4 << 20).is_some_and(|text| sysconf::store::parse(&text).is_empty());
        if empty {
            user_progs::remove(file);
        }
    }
    if failed > 0 { Outcome::Failed(format!("ключей не удалено: {failed}")) } else { Outcome::Done { bytes: 0, trash: String::new() } }
}

fn cut_wine(file: &str, roots: &[String]) -> Outcome {
    let Some(text) = read_text(file, crate::inv::REG_LIMIT) else { return Outcome::Failed(String::from("файл реестра не читается")) };
    let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
    let (kept, removed) = un::wine_cut(&text, &roots);
    if removed.is_empty() {
        return Outcome::Done { bytes: 0, trash: String::new() };
    }
    if fsops::write_bytes(file, kept.as_bytes()) {
        Outcome::Done { bytes: removed.len() as u64, trash: String::new() }
    } else {
        Outcome::Failed(String::from("файл реестра не записался"))
    }
}

fn drop_autostart(line: &str) -> Outcome {
    let text = read_text("/etc/autostart", 64 * 1024).unwrap_or_default();
    let kept: Vec<&str> = text.lines().filter(|have| *have != line).collect();
    let mut out = kept.join("\n");
    out.push('\n');
    if fsops::write_bytes("/etc/autostart", out.as_bytes()) {
        Outcome::Done { bytes: 0, trash: String::new() }
    } else {
        Outcome::Failed(String::from("/etc/autostart не записался"))
    }
}

/// Удалить след от своего имени.
pub fn apply_here(trace: &Trace, trash: &str) -> Outcome {
    match &trace.what {
        What::Path { path, skip } => match fsops::to_trash(path, trash, skip, false) {
            Ok((name, bytes)) => Outcome::Done { bytes, trash: name },
            Err(why) => Outcome::Failed(why),
        },
        What::Reg { scope, keys, file } => remove_keys(scope, keys, file),
        What::WineReg { file, roots } => cut_wine(file, roots),
        What::Pin(pin) => {
            let mut buffer = alloc::vec![0u8; user_abi::KERNEL_COMMAND_OUT];
            // 22.12: на время сборки кадра стол вынут из-под замка, и `ui`
            // отвечает «no framebuffer» (`shell::ui_status`, `ui::is_active`);
            // окно RustXaml перерисовывается чаще прежнего, и это случалось -
            // спросить ещё раз через 50 мс, до 2 с.
            let mut tries = 0;
            let (got, answer) = loop {
                let got = user_progs::kernel_command(&format!("ui unpin {pin}"), &mut buffer);
                let answer = if got > 0 { String::from_utf8_lossy(&buffer[..got as usize]).trim().to_string() } else { String::new() };
                tries += 1;
                if !answer.contains("no framebuffer") || tries >= 100 {
                    break (got, answer);
                }
                user_progs::sleep_ms(50);
            };
            println(&format!("appwiz: ui unpin {pin} -> {got} {answer}{}", if tries > 1 { format!(" (attempt {tries})") } else { String::new() }));
            if got >= 0 { Outcome::Done { bytes: 0, trash: String::new() } } else { Outcome::Failed(format!("стол не открепил (код {got})")) }
        }
        What::Autostart(line) => drop_autostart(line),
    }
}

// ── Помощник от root ─────────────────────────────────────────────────────────

/// Корзина, в которую помощнику можно класть: `~/.local/share/Trash`.
fn trash_allowed(trash: &str) -> Option<String> {
    let home = trash.strip_suffix("/.local/share/Trash")?;
    let ok = home == "/root" || home.strip_prefix("/home/").is_some_and(|user| !user.is_empty() && !user.contains('/') && user != "..");
    ok.then(|| String::from(home))
}

const ROOTS: [&str; 7] = ["/opt/", "/var/lib/", "/var/cache/", "/var/log/", "/etc/", "/home/", "/root/"];

fn path_allowed(path: &str, home: &str, places: &Places) -> bool {
    if !ROOTS.iter().any(|root| path.starts_with(root)) || path.starts_with("/var/lib/pkg") || path.starts_with("/etc/registry") {
        return false;
    }
    let prefixes: Vec<&str> = places.prefixes.iter().map(String::as_str).collect();
    let installed: Vec<&str> = places.installed.iter().map(String::as_str).collect();
    let own = path.strip_prefix("/opt/").map_or("", |rest| rest.split('/').next().unwrap_or(""));
    // Пакет `own` уже снят — его каталог в /opt не защищён.
    let own = if installed.contains(&own) { "" } else { own };
    !un::protected(path, home, &prefixes, &installed, own)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !name.starts_with(['-', '.']) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// `appwiz --system <задание>`: исполнить задание от root.
pub fn run_system(job: &str) -> i64 {
    let ok_name = job.strip_prefix("/tmp/appwiz-").and_then(|rest| rest.strip_suffix(".job")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if !ok_name || user_progs::uid() != 0 {
        println("appwiz: --system wants /tmp/appwiz-<N>.job and root");
        return 2;
    }
    let out_path = format!("{job}.out");
    let text = read_text(job, 1 << 20).unwrap_or_default();
    let mut answer = String::new();
    let mut trash = String::new();
    let mut home = String::from("/root");
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.first() == Some(&"trash") {
            if let Some(h) = fields.get(1).and_then(|t| trash_allowed(t)) {
                trash = String::from(fields[1]);
                home = h;
            }
            continue;
        }
        if fields.len() < 3 {
            continue;
        }
        let index = fields[0];
        let places = Places::now(&home);
        let result = match fields[1] {
            "pkg" if valid_name(fields[2]) => {
                let line = format!("/bin/pkg remove {}", fields[2]);
                println(&format!("appwiz: system: {line}"));
                let code = user_progs::wait(user_progs::spawn(&line));
                if code == 0 {
                    Outcome::Done { bytes: 0, trash: String::new() }
                } else if code == 5 {
                    // `pkg`: IN_USE.
                    Outcome::Failed(String::from("программа сейчас работает - закройте её и повторите"))
                } else { Outcome::Failed(format!("pkg remove: код {code}")) }
            }
            "comp" if valid_name(fields[2]) && fields.get(3).is_some_and(|p| valid_name(p)) => remove_component(fields[2], fields[3]),
            "path" => {
                let path = fields[2];
                let skip: Vec<String> = fields[3..].iter().filter(|s| s.starts_with(path)).map(|s| s.to_string()).collect();
                if trash.is_empty() {
                    Outcome::Failed(String::from("корзина не названа"))
                } else if !path_allowed(path, &home, &places) {
                    Outcome::Failed(String::from("этот путь помощник не трогает"))
                } else {
                    match fsops::to_trash(path, &trash, &skip, true) {
                        Ok((name, bytes)) => Outcome::Done { bytes, trash: name },
                        Err(why) => Outcome::Failed(why),
                    }
                }
            }
            "reg" => {
                let mut keys = Vec::new();
                let mut file = String::new();
                for field in &fields[2..] {
                    if let Some(f) = field.strip_prefix('@') {
                        if f.starts_with("/etc/registry/") && f.ends_with(".reg") && !f[14..].contains('/') {
                            file = String::from(f);
                        }
                    } else if sysconf::store::split_key(field).is_some() {
                        keys.push((String::from(*field), String::new()));
                    }
                }
                remove_keys("system", &keys, &file)
            }
            "auto" => drop_autostart(&fields[2..].join("\t")),
            "wreg" => {
                let file = fields[2];
                let ok = (file.ends_with("/system.reg") || file.ends_with("/user.reg")) && (file.starts_with("/home/") || file.starts_with("/root/")) && !file.contains("/../");
                if ok { cut_wine(file, &fields[3..].iter().map(|s| s.to_string()).collect::<Vec<_>>()) } else { Outcome::Failed(String::from("не файл реестра префикса")) }
            }
            _ => Outcome::Failed(String::from("непонятная строка задания")),
        };
        match &result {
            Outcome::Done { bytes, trash } => answer.push_str(&format!("{index}\tok\t{bytes}\t{trash}\n")),
            Outcome::Failed(why) => answer.push_str(&format!("{index}\tfail\t{why}\n")),
        }
        println(&format!("appwiz: system: {} {} -> {}", fields[1], fields[2], match &result { Outcome::Done { .. } => "ok", Outcome::Failed(_) => "failed" }));
    }
    answer.push_str("done\n");
    fsops::write_bytes(&out_path, answer.as_bytes());
    user_progs::chmod(&out_path, 0o666);
    user_progs::remove(job);
    user_progs::sync();
    println("appwiz: system job done");
    0
}

/// Сетевой компонент: убрать из `want=` (стол запускает `pkg remove` от
/// root) и дождаться, пока запись реестра пакета исчезнет.
fn remove_component(id: &str, package: &str) -> Outcome {
    let mut buffer = alloc::vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let got = user_progs::kernel_command(&format!("ui components remove {id}"), &mut buffer);
    println(&format!("appwiz: system: ui components remove {id} -> {got}"));
    let entry = format!("{}/{package}.pkg", crate::inv::REGISTRY);
    let start = user_progs::uptime_ms();
    while fsops::exists(&entry) {
        if user_progs::uptime_ms().saturating_sub(start) > 600_000 {
            return Outcome::Failed(String::from("пакет компонента не снялся за 10 минут"));
        }
        user_progs::sleep_ms(500);
    }
    Outcome::Done { bytes: 0, trash: String::new() }
}

/// Ответ помощника: итог по номерам. `None` — ещё не готов.
pub fn read_answer(job: &str) -> Option<Vec<(usize, Outcome)>> {
    let text = read_text(&format!("{job}.out"), 1 << 20)?;
    if !text.lines().any(|line| line == "done") {
        return None;
    }
    let mut out = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let Some(index) = fields.first().and_then(|n| n.parse::<usize>().ok()) else { continue };
        let outcome = match fields.get(1) {
            Some(&"ok") => Outcome::Done { bytes: fields.get(2).and_then(|b| b.parse().ok()).unwrap_or(0), trash: fields.get(3).unwrap_or(&"").to_string() },
            _ => Outcome::Failed(fields.get(2).unwrap_or(&"отказ").to_string()),
        };
        out.push((index, outcome));
    }
    user_progs::remove(&format!("{job}.out"));
    Some(out)
}

/// Записать задание; ответ — путь.
pub fn write_job(lines: &[String], trash: &str) -> Option<String> {
    let job = format!("/tmp/appwiz-{}.job", user_progs::pid());
    let mut text = format!("trash\t{trash}\n");
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    user_progs::remove(&format!("{job}.out"));
    if !fsops::write_bytes(&job, text.as_bytes()) {
        return None;
    }
    user_progs::chmod(&job, 0o600);
    Some(job)
}

/// Попросить ядро запустить помощника от root (окно UAC). `Ok(true)` —
/// запущен, `Ok(false)` — человек ещё не ответил (спросить снова), `Err` —
/// отказ.
pub fn elevate(job: &str) -> Result<bool, String> {
    let line = format!("/bin/appwiz --system {job}");
    if user_progs::uid() == 0 {
        let id = user_progs::spawn(&line);
        return if id >= 0 { Ok(true) } else { Err(format!("помощник не запустился (код {id})")) };
    }
    let mut buffer = alloc::vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let got = user_progs::kernel_command(&format!("elevate {line}"), &mut buffer);
    if got == user_abi::ERR_AGAIN {
        return Ok(false);
    }
    if got < 0 {
        return Err(if got == user_abi::ERR_PERMISSION { String::from("отменено: нужны права администратора") } else { format!("ядро отказало (код {got})") });
    }
    let text = String::from_utf8_lossy(&buffer[..got as usize]).into_owned();
    if text.contains("FAILED") {
        return Err(text.trim().to_string());
    }
    Ok(true)
}

/// Программа Windows: запустить её деинсталлятор через Wine префикса.
/// Ответ — задача или `None` (Proton/Wine нет или имя с пробелом).
pub fn wine_uninstaller(prefix: &str, id: &str) -> Option<i64> {
    const PROTON: &str = "/opt/proton/bin/fossai-proton";
    if !fsops::exists(PROTON) || !fsops::exists("/opt/debian/bin/bash") || prefix.contains(' ') || id.contains(' ') || id.is_empty() {
        return None;
    }
    let line = format!("/opt/debian/bin/bash {PROTON} --env=WINEPREFIX={prefix} uninstaller --remove {id}");
    println(&format!("appwiz: running '{line}'"));
    let task = user_progs::spawn(&line);
    (task >= 0).then_some(task)
}

pub fn now_text() -> String {
    let now = user_progs::time_now();
    if now == 0 {
        return String::new();
    }
    let t = calendar::DateTime::from_unix(now as i64 + i64::from(user_progs::tz_offset_minutes()) * 60);
    format!("{:02}.{:02}.{} {:02}-{:02}", t.day, t.month, t.year, t.hour, t.minute)
}

pub fn trash_dir(home: &str) -> String {
    join(home, ".local/share/Trash")
}
