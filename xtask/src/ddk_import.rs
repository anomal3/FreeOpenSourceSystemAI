//! `cargo xtask ddk-import <файл.fbr|номер>` (21.12): драйвер, присланный
//! `ddk submit` с машины человека, — в дерево `tools/ldhost`.
//!
//! 1. Файл: `FBR1` (как отчёт `bugreport save`), метка HMAC-SHA256 ключом
//!    отчётов этой сборки (`build/keys/report-hmac.bin`), внутри JSON
//!    `kind=driver-submission`. Номер — файл с трекера
//!    (`<трекер>api/driver-submissions/<номер>/file`).
//! 2. Лицензия: у каждого `.c`/`.h` строка SPDX, совместимая с GPL-2.0-only
//!    (то же правило, что у `ddk submit`); иначе отказ.
//! 3. Раскладка: `linux/<путь>` -> `tools/ldhost/linux/<путь>` (исходники
//!    Linux v6.12 как есть: файл, который в дереве уже есть и отличается, —
//!    отказ); свои файлы (`src/`, `include/`, `ddk_shim.*`, `NOTES.md`,
//!    `driver.cfg`) -> `tools/ldhost/contrib/<модуль>/`; строки модулей ->
//!    `tools/ldhost/linux/MODULES.contrib` (Wi-Fi - `MODULES.wifi`), если такого
//!    модуля ещё нет. `ldhost_c` собирает `contrib/<модуль>/ddk_shim.c` вместе
//!    с модулем, `include/` - в пути поиска, `ddk_shim.h` - `-include`.
//! 4. Печатает, что проверить дальше.
//!
//! Драйвер на Rust (`lang=rust`, DDK этап 2, 21.12): лицензия - `license`
//! в `Cargo.toml` и SPDX каждого `.rs` (свободная лицензия, которую берёт
//! дерево FossAi: GPL-2.0/3.0, LGPL, MIT, Apache-2.0, BSD, ISC, Zlib,
//! MPL-2.0); файлы -> `drivers/contrib/<имя>/` (член workspace `drivers/`;
//! `[profile.*]` и `[workspace]` проекта снимаются - они у workspace), сборка
//! на машине сборки тем же Rust ([`crate::ddk_rust`]) уже при проверке; пакет
//! - `cargo xtask driver-pkg <имя>`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::paths;

/// Разобранное значение JSON (числа и списки разбираются, импорту не нужны).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn text(&self, key: &str) -> String {
        match self.get(key) {
            Some(Json::Text(text)) => text.clone(),
            _ => String::new(),
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }
    fn value(&mut self, depth: usize) -> Result<Json> {
        if depth > 64 {
            bail!("JSON: слишком глубоко");
        }
        self.space();
        match self.bytes.get(self.at) {
            Some(b'{') => {
                self.at += 1;
                let mut fields = Vec::new();
                loop {
                    self.space();
                    if self.bytes.get(self.at) == Some(&b'}') {
                        self.at += 1;
                        return Ok(Json::Object(fields));
                    }
                    let key = self.string()?;
                    self.space();
                    if self.bytes.get(self.at) != Some(&b':') {
                        bail!("JSON: нет ':' на {}", self.at);
                    }
                    self.at += 1;
                    let value = self.value(depth + 1)?;
                    fields.push((key, value));
                    self.space();
                    match self.bytes.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {}
                        _ => bail!("JSON: ждали ',' или '}}' на {}", self.at),
                    }
                }
            }
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.space();
                    if self.bytes.get(self.at) == Some(&b']') {
                        self.at += 1;
                        return Ok(Json::List(items));
                    }
                    items.push(self.value(depth + 1)?);
                    self.space();
                    match self.bytes.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b']') => {}
                        _ => bail!("JSON: ждали ',' или ']' на {}", self.at),
                    }
                }
            }
            Some(b'"') => Ok(Json::Text(self.string()?)),
            Some(b't') if self.bytes[self.at..].starts_with(b"true") => {
                self.at += 4;
                Ok(Json::Bool(true))
            }
            Some(b'f') if self.bytes[self.at..].starts_with(b"false") => {
                self.at += 5;
                Ok(Json::Bool(false))
            }
            Some(b'n') if self.bytes[self.at..].starts_with(b"null") => {
                self.at += 4;
                Ok(Json::Null)
            }
            Some(_) => {
                let start = self.at;
                while self.at < self.bytes.len() && matches!(self.bytes[self.at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    self.at += 1;
                }
                let text = std::str::from_utf8(&self.bytes[start..self.at])?;
                Ok(Json::Number(text.parse().with_context(|| format!("JSON: не число {text:?}"))?))
            }
            None => bail!("JSON: кончился"),
        }
    }
    fn hex4(&mut self) -> Result<u32> {
        let text = std::str::from_utf8(self.bytes.get(self.at..self.at + 4).context("JSON: обрыв \\u")?)?;
        self.at += 4;
        Ok(u32::from_str_radix(text, 16)?)
    }
    fn string(&mut self) -> Result<String> {
        if self.bytes.get(self.at) != Some(&b'"') {
            bail!("JSON: ждали строку на {}", self.at);
        }
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let Some(&byte) = self.bytes.get(self.at) else { bail!("JSON: строка без конца") };
            self.at += 1;
            match byte {
                b'"' => return Ok(String::from_utf8(out)?),
                b'\\' => {
                    let Some(&escape) = self.bytes.get(self.at) else { bail!("JSON: обрыв") };
                    self.at += 1;
                    let ch = match escape {
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'/' => '/',
                        b'\\' => '\\',
                        b'"' => '"',
                        b'u' => {
                            let mut code = self.hex4()?;
                            if (0xD800..0xDC00).contains(&code) && self.bytes.get(self.at..self.at + 2) == Some(b"\\u") {
                                self.at += 2;
                                let low = self.hex4()?;
                                code = 0x10000 + ((code - 0xD800) << 10) + (low.wrapping_sub(0xDC00) & 0x3FF);
                            }
                            char::from_u32(code).unwrap_or('\u{fffd}')
                        }
                        other => bail!("JSON: неизвестное \\{}", other as char),
                    };
                    let mut buffer = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
                }
                other => out.push(other),
            }
        }
    }
}

pub fn parse_json(text: &str) -> Result<Json> {
    let mut parser = Parser { bytes: text.as_bytes(), at: 0 };
    let value = parser.value(0)?;
    parser.space();
    if parser.at != parser.bytes.len() {
        bail!("JSON: лишнее после значения");
    }
    Ok(value)
}

fn base64_decode(text: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\n' | b'\r' | b' ' => continue,
            _ => bail!("base64: чужой знак {:?}", byte as char),
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = fpk::Hasher::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finish()
}

/// HMAC-SHA256 (RFC 2104) на SHA-256 контейнера `fpk`.
fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&sha256(&[key]));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner_pad: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
    let outer_pad: Vec<u8> = block.iter().map(|b| b ^ 0x5c).collect();
    let inner = sha256(&[&inner_pad, data]);
    sha256(&[&outer_pad, &inner])
}

/// The JSON inside a `.fbr` (as `parse_fbr` of the tracker): magic, version,
/// zlib, key id 1, lengths, the tag.
fn decode_fbr(bytes: &[u8]) -> Result<String> {
    const HEAD: usize = 16;
    if bytes.len() < HEAD + 32 || &bytes[..4] != b"FBR1" || bytes[4] != 1 || bytes[5] & 1 == 0 {
        bail!("не файл FossAi (.fbr): нет FBR1");
    }
    let key_id = u16::from_le_bytes([bytes[6], bytes[7]]);
    if key_id != 1 {
        bail!("неизвестный ключ {key_id}");
    }
    let raw = u32::from_le_bytes(bytes[8..12].try_into()?) as usize;
    let packed = u32::from_le_bytes(bytes[12..16].try_into()?) as usize;
    if bytes.len() != HEAD + packed + 32 || raw > 64 << 20 {
        bail!("длины в заголовке не сходятся с файлом");
    }
    let key = crate::keys::report_key()?;
    let (body, tag) = bytes.split_at(HEAD + packed);
    if hmac(&key, body) != tag {
        bail!("метка не сходится: файл изменён или сделан не системой этой сборки (ключ build/keys/report-hmac.bin)");
    }
    let mut json = Vec::with_capacity(raw);
    use std::io::Read;
    flate2::read::ZlibDecoder::new(&body[HEAD..]).take(raw as u64 + 1).read_to_end(&mut json)?;
    if json.len() != raw {
        bail!("разжатое не той длины");
    }
    Ok(String::from_utf8(json)?)
}

/// Same rule as `ddk submit` (crates/user-progs/src/bin/ddk.rs `license_ok`).
fn license_ok(expression: &str) -> bool {
    const GPL2: [&str; 4] = ["GPL-2.0", "GPL-2.0-only", "GPL-2.0-or-later", "GPL-2.0+"];
    const PERMISSIVE: [&str; 7] = ["MIT", "BSD-2-Clause", "BSD-3-Clause", "ISC", "BSD-3-Clause-Clear", "X11", "Zlib"];
    let ids: Vec<&str> = expression
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .filter(|w| !w.is_empty() && !matches!(*w, "OR" | "AND" | "WITH" | "or" | "and") && !w.ends_with("-note") && !w.ends_with("-exception"))
        .collect();
    !ids.is_empty() && (ids.iter().any(|id| GPL2.contains(id)) || ids.iter().all(|id| PERMISSIVE.contains(id)))
}

fn spdx(text: &str) -> Option<String> {
    text.lines().take(12).find_map(|l| l.split_once("SPDX-License-Identifier:").map(|(_, r)| r.trim().trim_end_matches("*/").trim().to_string()))
}

/// Что лежит в присланном драйвере.
pub struct Submission {
    pub name: String,
    pub pci: String,
    pub wifi: bool,
    pub os: String,
    pub modules: Vec<String>,
    pub files: BTreeMap<String, Vec<u8>>,
    pub test: String,
    /// `c` or `rust`.
    pub lang: String,
}

fn submission(bytes: &[u8]) -> Result<Submission> {
    let json = parse_json(&decode_fbr(bytes)?)?;
    if json.text("kind") != "driver-submission" {
        bail!("в файле не присланный драйвер (kind={})", json.text("kind"));
    }
    let name = json.text("name");
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        bail!("имя драйвера {name:?} - не идентификатор C");
    }
    let mut files = BTreeMap::new();
    if let Some(Json::Object(list)) = json.get("files") {
        for (path, value) in list {
            let Json::Text(text) = value else { bail!("files.{path}: не строка") };
            if path.contains("..") || path.starts_with('/') || path.contains('\\') {
                bail!("путь {path:?} выходит за проект");
            }
            files.insert(path.clone(), base64_decode(text)?);
        }
    }
    if files.is_empty() {
        bail!("в присланном нет файлов");
    }
    let os = match json.get("os") {
        Some(os) => os.text("version"),
        None => String::new(),
    };
    Ok(Submission {
        name,
        pci: json.text("pci"),
        wifi: matches!(json.get("wifi"), Some(Json::Bool(true))),
        os,
        modules: json.text("modules").lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect(),
        files,
        test: json.text("test"),
        lang: if json.text("lang") == "rust" { String::from("rust") } else { String::from("c") },
    })
}

/// Куда ляжет файл и что с ним.
pub struct Placed {
    pub from: String,
    pub to: PathBuf,
    pub state: &'static str,
}

/// План: файлы, строки модулей; ошибки лицензии и чужих исходников Linux.
pub struct Plan {
    pub sub: Submission,
    pub contrib: String,
    pub files: Vec<Placed>,
    /// (файл MODULES*, строка) — дописать.
    pub module_lines: Vec<(PathBuf, String)>,
    /// Модули, которые в дереве уже есть.
    pub known_modules: Vec<String>,
    pub licenses: usize,
    pub test_ok: String,
    /// Rust: the size of the driver built on the host.
    pub built: Option<u64>,
}

/// Same rule as `ddk submit` for Rust (ddk.rs `license_ok_rust`).
fn license_ok_rust(expression: &str) -> bool {
    const FREE: [&str; 17] = [
        "GPL-2.0", "GPL-2.0-only", "GPL-2.0-or-later", "GPL-2.0+", "GPL-3.0", "GPL-3.0-only", "GPL-3.0-or-later", "GPL-3.0+",
        "LGPL-2.1-or-later", "LGPL-3.0-or-later", "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "MPL-2.0",
    ];
    let ids: Vec<&str> = expression
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '/')
        .filter(|w| !w.is_empty() && !matches!(*w, "OR" | "AND" | "WITH" | "or" | "and") && !w.ends_with("-exception"))
        .collect();
    let any_or = expression.contains(" OR ") || expression.contains('/');
    !ids.is_empty() && if any_or { ids.iter().any(|id| FREE.contains(id)) } else { ids.iter().all(|id| FREE.contains(id)) }
}

/// `license` of `[package]`.
fn cargo_license(text: &str) -> Option<String> {
    let mut in_package = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package {
            if let Some(value) = line.strip_prefix("license").map(str::trim_start).and_then(|r| r.strip_prefix('=')) {
                return Some(value.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

/// The Cargo.toml of a member of `drivers/`: without `[profile.*]` and
/// `[workspace]` (the workspace has them).
fn member_manifest(text: &str) -> String {
    let mut out = String::new();
    let mut skip = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            skip = trimmed.starts_with("[profile") || trimmed == "[workspace]";
        }
        if !skip {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim_end().to_string() + "\n"
}

/// A driver in Rust: `drivers/contrib/<name>`, built on the host at once.
fn plan_rust(sub: Submission) -> Result<Plan> {
    let mut bad = Vec::new();
    let mut licenses = 0;
    match sub.files.get("Cargo.toml").map(|d| cargo_license(&String::from_utf8_lossy(d))) {
        Some(Some(id)) if license_ok_rust(&id) => licenses += 1,
        Some(Some(id)) => bad.push(format!("Cargo.toml: license = {id}")),
        Some(None) => bad.push(String::from("Cargo.toml: нет license")),
        None => bail!("в присланном драйвере на Rust нет Cargo.toml"),
    }
    for (path, data) in &sub.files {
        if path.ends_with(".rs") {
            match spdx(&String::from_utf8_lossy(&data[..data.len().min(2048)])) {
                Some(id) if license_ok_rust(&id) => licenses += 1,
                Some(id) => bad.push(format!("{path}: {id}")),
                None => bad.push(format!("{path}: нет SPDX")),
            }
        }
        if path == "build.rs" {
            bail!("build.rs у драйвера не поддерживается (в системе нет std хоста)");
        }
    }
    if !bad.is_empty() {
        bail!("лицензия: нужна свободная лицензия, которую берёт FossAi, а у файлов:\n  {}", bad.join("\n  "));
    }
    let contrib = format!("contrib/{}", sub.name);
    let root = paths::workspace_root().join("drivers").join(&contrib);
    let mut files = Vec::new();
    let mut placed: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (path, data) in &sub.files {
        // The lock of the workspace is drivers/Cargo.lock.
        if path == "Cargo.lock" {
            continue;
        }
        let data = if path == "Cargo.toml" { member_manifest(&String::from_utf8_lossy(data)).into_bytes() } else { data.clone() };
        let to = root.join(path);
        let state = match fs::read(&to) {
            Ok(have) if have == data => "same",
            Ok(_) => "update",
            Err(_) => "new",
        };
        files.push(Placed { from: path.clone(), to, state });
        placed.insert(path.clone(), data);
    }
    // Build it on the host the way `ddk build` did on the machine.
    let check = paths::build_dir().join("ddk-rust").join("import-check").join(&sub.name);
    let _ = fs::remove_dir_all(&check);
    for (path, data) in &placed {
        let to = check.join(path);
        fs::create_dir_all(to.parent().unwrap())?;
        if path == "Cargo.toml" {
            fs::write(&to, format!("{}\n[workspace]\n", String::from_utf8_lossy(data)))?;
        } else {
            fs::write(&to, data)?;
        }
    }
    let crate_name = String::from_utf8_lossy(&placed["Cargo.toml"])
        .lines()
        .find_map(|l| l.trim().strip_prefix("name = ").map(|v| v.trim_matches('"').to_string()))
        .context("в Cargo.toml нет name")?;
    let binary = crate::ddk_rust::host_build_project(&check.join("Cargo.toml"), &crate_name)?;
    let built = fs::metadata(&binary)?.len();
    let test_ok = sub.test.lines().find(|l| l.starts_with("ddk test: ") && l.contains(" passed")).unwrap_or("нет итога ddk test").to_string();
    let mut sub = sub;
    sub.files = placed;
    Ok(Plan { sub, contrib, files, module_lines: Vec::new(), known_modules: Vec::new(), licenses, test_ok, built: Some(built) })
}

fn plan(bytes: &[u8]) -> Result<Plan> {
    let sub = submission(bytes)?;
    if sub.lang == "rust" {
        return plan_rust(sub);
    }
    let host = paths::workspace_root().join("tools/ldhost");
    // Licence of every source.
    let mut bad = Vec::new();
    let mut licenses = 0;
    for (path, data) in &sub.files {
        if path.ends_with(".c") || path.ends_with(".h") {
            match spdx(&String::from_utf8_lossy(&data[..data.len().min(2048)])) {
                Some(id) if license_ok(&id) => licenses += 1,
                Some(id) => bad.push(format!("{path}: {id}")),
                None => bad.push(format!("{path}: нет SPDX")),
            }
        }
    }
    if !bad.is_empty() {
        bail!("лицензия: хост GPL-2.0-only, а у файлов:\n  {}", bad.join("\n  "));
    }
    let first = sub.modules.first().and_then(|l| l.split_whitespace().next()).unwrap_or(&sub.name).to_string();
    let contrib = format!("contrib/{first}");
    let mut files = Vec::new();
    let mut foreign = Vec::new();
    for (path, data) in &sub.files {
        let to = if let Some(rest) = path.strip_prefix("linux/") {
            if !rest.starts_with("drivers/") && !rest.starts_with("include/") {
                bail!("{path}: исходники Linux - только drivers/ и include/");
            }
            host.join("linux").join(rest)
        } else {
            host.join(&contrib).join(path)
        };
        let state = match fs::read(&to) {
            Ok(have) if have == *data => "same",
            Ok(_) if path.starts_with("linux/") => {
                foreign.push(path.clone());
                "differs"
            }
            Ok(_) => "update",
            Err(_) => "new",
        };
        files.push(Placed { from: path.clone(), to, state });
    }
    if !foreign.is_empty() {
        bail!(
            "исходники Linux отличаются от лежащих в tools/ldhost/linux (тег {}): {} - присланное правит код Linux или взято с другого тега; шимы должны быть в ddk_shim.c",
            fs::read_to_string(host.join("linux/VERSION")).unwrap_or_default().trim(),
            foreign.join(", ")
        );
    }
    // Module lines: as in MODULES; a directory of the project's own `src` goes to contrib.
    let mut known_text = String::new();
    for list in ["MODULES", "MODULES.wifi", "MODULES.contrib"] {
        known_text.push_str(&fs::read_to_string(host.join("linux").join(list)).unwrap_or_default());
        known_text.push('\n');
    }
    let known: Vec<&str> = known_text.lines().filter_map(|l| l.split('#').next()?.split_whitespace().next()).collect();
    let mut module_lines = Vec::new();
    let mut known_modules = Vec::new();
    for line in &sub.modules {
        let mut words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        if words.len() < 2 {
            bail!("строка модуля {line:?}: <модуль> <каталог>");
        }
        if known.contains(&words[0].as_str()) {
            known_modules.push(words[0].clone());
            continue;
        }
        if words[1] == "src" || words[1].starts_with("src/") {
            words[1] = format!("../{contrib}/{}", words[1]);
        } else if !words[1].starts_with("drivers/") {
            bail!("строка модуля {line:?}: каталог - drivers/... дерева Linux или src проекта");
        }
        let list = if sub.wifi { "MODULES.wifi" } else { "MODULES.contrib" };
        module_lines.push((host.join("linux").join(list), words.join(" ")));
    }
    let test_ok = sub.test.lines().find(|l| l.starts_with("ddk test: ") && l.contains(" passed")).unwrap_or("нет итога ddk test").to_string();
    Ok(Plan { sub, contrib, files, module_lines, known_modules, licenses, test_ok, built: None })
}

fn summary(plan: &Plan) -> String {
    let count = |state: &str| plan.files.iter().filter(|f| f.state == state).count();
    if let Some(built) = plan.built {
        return format!(
            "{} (rust): {} files ({} new, {} updated, {} same) -> drivers/{}, license ok ({} files), built on the host ({} KiB), {} ({}, card {})",
            plan.sub.name,
            plan.files.len(),
            count("new"),
            count("update"),
            count("same"),
            plan.contrib,
            plan.licenses,
            built / 1024,
            plan.test_ok.trim_start_matches("ddk test: "),
            plan.sub.os,
            plan.sub.pci
        );
    }
    format!(
        "{}: {} files ({} same as tools/ldhost, {} new, {} updated), modules {}{}, license ok ({} sources), {} ({}, card {})",
        plan.sub.name,
        plan.files.len(),
        count("same"),
        count("new"),
        count("update"),
        if plan.known_modules.is_empty() { String::from("-") } else { format!("{} already in MODULES", plan.known_modules.join(", ")) },
        if plan.module_lines.is_empty() { String::new() } else { format!(", {} new line(s)", plan.module_lines.len()) },
        plan.licenses,
        plan.test_ok.trim_start_matches("ddk test: "),
        plan.sub.os,
        plan.sub.pci
    )
}

/// The check of the bench (`ddk-e1000`): what the import would do, in a line.
pub fn check_submission(bytes: &[u8]) -> Result<String> {
    Ok(summary(&plan(bytes)?))
}

fn fetch(id: &str, tracker: Option<&str>) -> Result<Vec<u8>> {
    let base = tracker.unwrap_or("https://game.blueboxproduction.ru/bugs/");
    let base = if base.ends_with('/') { base.to_string() } else { format!("{base}/") };
    let url = format!("{base}api/driver-submissions/{id}/file");
    let out = paths::build_dir().join("ddk").join(format!("submission-{id}.fbr"));
    fs::create_dir_all(out.parent().unwrap())?;
    say!("> curl {url}");
    let status = std::process::Command::new("curl")
        .args(["--location", "--fail", "--silent", "--show-error", "--output"])
        .arg(&out)
        .arg(&url)
        .status()
        .context("не удалось запустить curl")?;
    if !status.success() {
        bail!("не скачался {url} ({status})");
    }
    Ok(fs::read(&out)?)
}

pub fn run(source: &str, tracker: Option<&str>, dry_run: bool) -> Result<()> {
    let bytes = if Path::new(source).is_file() {
        fs::read(source).with_context(|| format!("не прочитать {source}"))?
    } else if source.bytes().all(|b| b.is_ascii_digit()) {
        fetch(source, tracker)?
    } else {
        bail!("{source}: нет такого файла, и это не номер на трекере");
    };
    let plan = plan(&bytes)?;
    say!("ddk-import: {}", summary(&plan));
    if plan.built.is_some() {
        say!("  подпись .fbr верна, лицензия: {} файлов со свободной лицензией", plan.licenses);
    } else {
        say!("  подпись .fbr верна, лицензия: {} исходников с SPDX, совместимым с GPL-2.0-only", plan.licenses);
    }
    for file in &plan.files {
        let rel = file.to.strip_prefix(paths::workspace_root()).unwrap_or(&file.to);
        say!("  {:<7} {} -> {}", file.state, file.from, rel.display());
    }
    for (list, line) in &plan.module_lines {
        say!("  + {}: {line}", list.file_name().unwrap_or_default().to_string_lossy());
    }
    for module in &plan.known_modules {
        say!("  = модуль {module} уже есть в MODULES");
    }
    if dry_run {
        say!("ddk-import: --dry-run, ничего не записано");
        return Ok(());
    }
    for file in &plan.files {
        if file.state == "same" {
            continue;
        }
        if let Some(parent) = file.to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&file.to, &plan.sub.files[&file.from])?;
    }
    for (list, line) in &plan.module_lines {
        let mut text = fs::read_to_string(list).unwrap_or_else(|_| {
            String::from("# SPDX-License-Identifier: GPL-2.0-only\n#\n# Drivers sent by people with `ddk submit` and taken in with `cargo xtask ddk-import`\n# (the syntax of MODULES; their shims - tools/ldhost/contrib/<module>/).\n")
        });
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("# {} ({}, ddk-import)\n{line}\n", plan.sub.name, plan.sub.pci));
        fs::write(list, text)?;
    }
    if plan.built.is_some() {
        say!();
        say!("ddk-import: разложено в drivers/{}. Дальше:", plan.contrib);
        say!("  1. посмотреть drivers/{}/ и git diff;", plan.contrib);
        say!("  2. cargo xtask driver-pkg {} - пакет драйвера (тот же Rust {}, подпись ключом выпуска);", plan.sub.name, crate::ddk_rust::RUST_VERSION);
        say!("  3. сценарий QEMU по образцу ddk-rust-e1000, если у QEMU есть такая карта; иначе - проверка на железе по журналу присланного.");
        return Ok(());
    }
    say!();
    say!("ddk-import: разложено. Дальше:");
    say!("  1. посмотреть {}/ (NOTES.md, ddk_shim.c) и git diff;", Path::new("tools/ldhost").join(&plan.contrib).display());
    say!("  2. дописать SHA-256 новых файлов Linux в tools/ldhost/linux/README.md;");
    say!("  3. cargo xtask check -a x86_64 (C хоста соберётся с драйвером);");
    say!("  4. сценарий QEMU по образцу ldhost-e1000, если у QEMU есть такая карта; иначе - проверка на железе по журналу присланного;");
    say!("  5. id карт ({}) попадут в drives пакета ldhost-net/ldhost-wifi сами (ldhost_c::pci_ids).", plan.sub.pci);
    Ok(())
}
