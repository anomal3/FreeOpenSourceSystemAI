//! DDK - набор для драйверов прямо в системе (21.12, решение владельца: ИИ-агент
//! в FossAi переносит драйвер Linux, собирает его, запускает на этой машине,
//! проверяет и присылает нам; этап 1 - драйверы на C через драйвер-хост
//! Linux `tools/ldhost`).
//!
//! # Пакет `ddk-1.0.fpk` (`/opt/ddk`, сетевой компонент `ddk`)
//!
//! ```text
//!   bin/ddk              утилита (crates/user-progs/src/bin/ddk.rs)
//!   bin/ddk-cc, ddk-ld   сценарии bash: clang и ld.lld со своими библиотеками
//!   llvm/bin/clang       clang 19 Debian 12 (snapshot 20261020, SHA-256 ниже)
//!   llvm/bin/ld.lld      lld 19 (имя файла выбирает вид компоновщика)
//!   llvm/lib/*.so*       libLLVM, libclang-cpp и то, чего нет в корне Debian
//!   host/cflags          флаги компиляции драйвера (ldhost_c::device_flags)
//!   host/link-flags      флаги компоновки хоста (из --reproduce lld)
//!   host/ldhost.ld       компоновочный сценарий хоста
//!   host/lib/rust/       Rust-часть хоста (ldhost + ldhost-rt, LTO) и compiler_builtins
//!   host/lib/net/        слой linux-compat, собранный для проводных драйверов
//!   host/lib/wifi/       слой с LDH_WIFI, cfg80211 и mac80211 - для Wi-Fi
//!   host/include/compat  заголовки слоя; host/include/linux - заголовки подсистем v6.12
//!   share/templates/     шаблоны драйвера (net-pci, empty-pci)
//!   AGENTS.md, CLAUDE.md инструкция ИИ-агенту
//!   share/licenses/      GPL-2.0 (ldhost, Linux), лицензии LLVM и библиотек Debian
//! ```
//!
//! Компилятор - Debian, а не свой: clang/lld Debian 12 работают в слое Linux
//! FossAi как есть (glibc корня `debian-12`), а Rust-часть хоста берётся
//! готовой из того же выпуска системы - `ddk build` компилирует только файлы
//! драйвера и линкует новый бинарь хоста `ldhost-<имя>` (решение 21.12).
//!
//! Лицензии: xtask (GPL-3.0) только раскладывает файлы; хост и всё, что с
//! ним линкуется, - GPL-2.0-only (`tools/ldhost`), clang/lld - Apache-2.0 WITH
//! LLVM-exception. Пакет - сборник отдельных программ.
//!
//! # `cargo xtask ddk-import`
//!
//! [`import`]: файл `.fbr` от `ddk submit` (или номер с трекера) - проверка
//! метки, лицензии каждого файла (SPDX), раскладка исходников в
//! `tools/ldhost/linux/drivers/...`, строки `MODULES`, шимы в
//! `tools/ldhost/contrib/<драйвер>/`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::arch::Arch;
use crate::chromium::needed;
use crate::debian::{Node, follow, read_tar, unpack};
use crate::{build, paths, sdk};

/// Имя пакета и компонента.
pub const PACKAGE: &str = "ddk";
/// Версия пакета.
pub const VERSION: &str = "1.0";
/// Имя файла пакета.
pub const PACKAGE_FILE: &str = "ddk-1.0.fpk";

/// Где лежит собранный пакет.
pub fn package_path() -> PathBuf {
    paths::build_dir().join("pkg").join(PACKAGE_FILE)
}

/// clang, lld и их библиотеки: Debian 12 (bookworm), тот же снимок, что у
/// корня (`crate::debian`), хеши - из `Packages` того же дня.
const PACKAGES: [(&str, &str); 13] = [
    ("pool/main/l/llvm-toolchain-19/clang-19_19.1.7-3~deb12u1_amd64.deb", "89ab931a9bbfd567a76df3141af5d5ec67b01d800150e614f2c9bf4671da9b08"),
    ("pool/main/l/llvm-toolchain-19/libclang-cpp19_19.1.7-3~deb12u1_amd64.deb", "5daa784e1d747db320c16604729ffa805e6bfd72d3ac0b7cb0ee5f1a7ebc8aae"),
    ("pool/main/l/llvm-toolchain-19/libllvm19_19.1.7-3~deb12u1_amd64.deb", "6edf3a8b28495cdba883d9760e0dca1a81983fc497a5f989dc64d0d96d23b4aa"),
    ("pool/main/l/llvm-toolchain-19/lld-19_19.1.7-3~deb12u1_amd64.deb", "416e084363a16a7060eaa6343ed641dfe864b8208c39170ee00a5679e4b486a2"),
    ("pool/main/libx/libxml2/libxml2_2.9.14+dfsg-1.3~deb12u6_amd64.deb", "4460e39dda10a815881374217cde08474747cfa018358cd8612c14b390eff53b"),
    ("pool/main/i/icu/libicu72_72.1-3+deb12u1_amd64.deb", "f7f6f99c6d7b025914df2447fc93e11d22c44c0c8bdd8b6f36691c9e7ddcef88"),
    ("pool/main/z/z3/libz3-4_4.8.12-3.1_amd64.deb", "6221ca25ad5abcfbe1965801029d85a88b4775320384b4b716de8fab7a4d2f7a"),
    ("pool/main/x/xz-utils/liblzma5_5.4.1-1+deb12u1_amd64.deb", "f96d8876b53ec89d76a992bc199679b818cf518225a768954d9451fb556a4eb7"),
    ("pool/main/libf/libffi/libffi8_3.4.4-1_amd64.deb", "6d9f6c25c30efccce6d4bceaa48ea86c329a3432abb360a141f76ac223a4c34a"),
    ("pool/main/libe/libedit/libedit2_3.1-20221030-2_amd64.deb", "1cf14abf2716d3279db12d0657a5737cf70074a1e71d3bdf73206625e3c89ce6"),
    ("pool/main/libb/libbsd/libbsd0_0.11.7-2_amd64.deb", "bb31cc8b40f962a85b2cec970f7f79cc704a1ae4bad24257a822055404b2c60b"),
    ("pool/main/libm/libmd/libmd0_1.0.4-2_amd64.deb", "03539fd30c509e27101d13a56e52eda9062bdf1aefe337c07ab56def25a13eab"),
    ("pool/main/libz/libzstd/libzstd1_1.5.4+dfsg2-5_amd64.deb", "6315b5ac38b724a710fb96bf1042019398cb656718b1522279a5185ed39318fa"),
];

/// Где в пакетах Debian ищутся библиотеки (`DT_NEEDED`).
const LIB_DIRS: [&str; 5] = ["usr/lib/llvm-19/lib", "usr/lib/x86_64-linux-gnu", "lib/x86_64-linux-gnu", "usr/lib", "lib"];

/// Лицензии пакетов Debian, которые едут в DDK (`usr/share/doc/<пакет>/copyright`).
const COPYRIGHTS: [&str; 13] = [
    "clang-19", "libclang-cpp19", "libllvm19", "lld-19", "libxml2", "libicu72", "libz3-4", "liblzma5", "libffi8", "libedit2",
    "libbsd0", "libmd0", "libzstd1",
];

/// `bin/ddk-cc`: clang со своими библиотеками.
const DDK_CC: &str = "#!/bin/bash\n# clang 19 (Debian 12) of the FossAi DDK.\nexport LD_LIBRARY_PATH=/opt/ddk/llvm/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}\nexec /opt/ddk/llvm/bin/clang \"$@\"\n";
/// `bin/ddk-ld`: ld.lld со своими библиотеками.
const DDK_LD: &str = "#!/bin/bash\n# ld.lld 19 (Debian 12) of the FossAi DDK.\nexport LD_LIBRARY_PATH=/opt/ddk/llvm/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}\nexec /opt/ddk/llvm/bin/ld.lld \"$@\"\n";

/// Каталог DDK в дереве: шаблоны, инструкция агенту (GPL-2.0-only).
fn source_dir() -> PathBuf {
    paths::workspace_root().join("tools/ldhost/ddk")
}

/// Один файл пакета.
struct File {
    path: String,
    data: Vec<u8>,
    mode: u16,
}

fn add(files: &mut Vec<File>, path: impl Into<String>, data: Vec<u8>, mode: u16) {
    files.push(File { path: path.into(), data, mode });
}

/// Все файлы каталога `dir` (рекурсивно) под `prefix` пакета.
fn add_tree(files: &mut Vec<File>, dir: &Path, prefix: &str) -> Result<usize> {
    let mut count = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&at).with_context(|| format!("нет {}", at.display()))?.flatten().collect();
        entries.sort_by_key(std::fs::DirEntry::path);
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let rel = path.strip_prefix(dir).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            add(files, format!("{prefix}/{rel}"), fs::read(&path)?, 0o644);
            count += 1;
        }
    }
    Ok(count)
}

/// Компилятор: clang, ld.lld и библиотеки по `DT_NEEDED`, кроме тех, что
/// уже есть в корне Debian (пакет `debian`, `requires`).
fn toolchain(files: &mut Vec<File>) -> Result<()> {
    let cache = sdk::root().join("thirdparty/debian");
    fs::create_dir_all(&cache)?;
    let mut base: BTreeMap<String, Node> = BTreeMap::new();
    unpack(&cache, &crate::debian::PACKAGES, &mut base)?;
    let mut deb: BTreeMap<String, Node> = BTreeMap::new();
    unpack(&cache, &PACKAGES, &mut deb)?;
    let in_base = |name: &str| LIB_DIRS.iter().any(|dir| follow(&base, &format!("{dir}/{name}"), 0).is_some());

    let mut todo: Vec<(String, String)> = Vec::new();
    for (from, to) in [("usr/lib/llvm-19/bin/clang", "llvm/bin/clang"), ("usr/lib/llvm-19/bin/lld", "llvm/bin/ld.lld")] {
        let Some((data, _)) = follow(&deb, from, 0) else {
            bail!("в пакетах Debian нет {from}");
        };
        todo.extend(needed(data).with_context(|| format!("{from}: не разобран ELF"))?.into_iter().map(|name| (name, to.to_string())));
        add(files, to, data.clone(), 0o755);
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut missing = Vec::new();
    let mut own = 0;
    while let Some((name, by)) = todo.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if in_base(&name) || name.starts_with("ld-linux") {
            continue;
        }
        match LIB_DIRS.iter().find_map(|dir| follow(&deb, &format!("{dir}/{name}"), 0)) {
            Some((data, _)) => {
                todo.extend(needed(data).with_context(|| format!("{name}: не разобран ELF"))?.into_iter().map(|next| (next, name.clone())));
                add(files, format!("llvm/lib/{name}"), data.clone(), 0o644);
                own += 1;
            }
            None => missing.push(format!("{name} (нужна {by})")),
        }
    }
    if !missing.is_empty() {
        bail!("DDK: не нашлись библиотеки: {}", missing.join(", "));
    }
    say!("ddk: clang и ld.lld 19 + {own} библиотек из пакетов Debian");
    for name in COPYRIGHTS {
        match follow(&deb, &format!("usr/share/doc/{name}/copyright"), 0) {
            Some((data, _)) => add(files, format!("share/licenses/{name}/copyright"), data.clone(), 0o644),
            None if name.starts_with("lib") && !name.contains("llvm") => {}
            None => bail!("DDK: в пакете {name} нет copyright"),
        }
    }
    add(files, "bin/ddk-cc", DDK_CC.as_bytes().to_vec(), 0o755);
    add(files, "bin/ddk-ld", DDK_LD.as_bytes().to_vec(), 0o755);
    Ok(())
}

/// Разобрать `response.txt` lld: строка - слово (слова с пробелами в
/// кавычках, у нас их нет).
fn response_words(text: &str) -> Vec<String> {
    text.lines().map(|line| line.trim().trim_matches('"').to_string()).filter(|line| !line.is_empty()).flat_map(|line| {
        // `-l ldhost_linux`, `-z now`, `--script X`: два слова в строке.
        if line.starts_with('-') {
            line.splitn(2, ' ').map(str::to_string).collect::<Vec<_>>()
        } else {
            vec![line]
        }
    }).collect()
}

/// Rust-часть хоста и флаги компоновки - из `--reproduce` (см.
/// `build::build_ldhost_reproduce`).
fn host_link(arch: Arch, files: &mut Vec<File>) -> Result<()> {
    let tar_path = paths::build_dir().join("ddk").join("ldhost-repro.tar");
    build::build_ldhost_reproduce(arch, &tar_path)?;
    let tar = fs::read(&tar_path)?;
    let mut tree: BTreeMap<String, Node> = BTreeMap::new();
    read_tar(&tar, &mut tree).context("ldhost-repro.tar не разобран")?;
    let response = tree.iter().find(|(path, _)| path.ends_with("/response.txt") || path.as_str() == "response.txt");
    let Some((top, Node::File { data, .. })) = response else {
        bail!("в {} нет response.txt", tar_path.display());
    };
    let root = top.trim_end_matches("response.txt").to_string();
    let words = response_words(&String::from_utf8_lossy(data));
    // Слова с аргументом: аргумент - следующее слово.
    const WITH_ARG: [&str; 9] = ["-z", "-L", "-l", "-o", "--script", "--defsym", "--entry", "--undefined", "--chroot"];
    // Что DDK ставит само (входы, выход, сценарий) или что ни к чему.
    const DROP: [&str; 9] = ["-L", "-l", "-o", "--script", "--chroot", "--whole-archive", "--no-whole-archive", "-Bstatic", "-Bdynamic"];
    let mut flags: Vec<String> = Vec::new();
    let mut inputs = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let word = &words[at];
        if WITH_ARG.contains(&word.as_str()) {
            let arg = words.get(at + 1).cloned().unwrap_or_default();
            if !DROP.contains(&word.as_str()) {
                flags.push(word.clone());
                flags.push(arg);
            }
            at += 2;
            continue;
        }
        if word.starts_with('-') {
            if !DROP.contains(&word.as_str()) && word != "--as-needed" {
                flags.push(word.clone());
            }
        } else {
            inputs.push(word.clone());
        }
        at += 1;
    }
    let mut rust = 0;
    for input in &inputs {
        let key = format!("{root}{input}");
        let Some((data, _)) = follow(&tree, &key, 0) else {
            bail!("ldhost-repro.tar: нет входа {input}");
        };
        let name = if input.ends_with(".rlib") && input.contains("compiler_builtins") {
            "libcompiler_builtins.rlib".to_string()
        } else if input.ends_with(".o") {
            rust += 1;
            format!("ldhost-{rust}.o")
        } else {
            bail!("ldhost-repro.tar: неожиданный вход компоновки {input} (поменялась сборка хоста? xtask/src/ddk.rs)");
        };
        add(files, format!("host/lib/rust/{name}"), data.clone(), 0o644);
    }
    if rust == 0 {
        bail!("ldhost-repro.tar: нет объекта Rust-части хоста");
    }
    say!("ddk: Rust-часть хоста - {rust} объект(а), флаги компоновки: {}", flags.join(" "));
    let mut text = String::from("# Flags of ld.lld for the Linux driver host (from the build of this FossAi, lld --reproduce).\n");
    for flag in &flags {
        text.push_str(flag);
        text.push('\n');
    }
    add(files, "host/link-flags", text.into_bytes(), 0o644);
    let script = paths::workspace_root().join("tools/ldhost/rt/ldhost.ld");
    add(files, "host/ldhost.ld", fs::read(&script)?, 0o644);
    Ok(())
}

/// Объекты слоя: проводной вариант и вариант Wi-Fi (с cfg80211 и mac80211).
fn host_objects(arch: Arch, files: &mut Vec<File>) -> Result<()> {
    // The wired objects were built by `build_ldhost_reproduce`.
    let wired = crate::ldhost_c::with_wifi(None, || Ok(crate::ldhost_c::objects_dir(arch, true)))?;
    let mut count = 0;
    for entry in fs::read_dir(&wired).with_context(|| format!("нет {}", wired.display()))?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("compat-") && name.ends_with(".o") {
            add(files, format!("host/lib/net/{name}"), fs::read(entry.path())?, 0o644);
            count += 1;
        }
    }
    if count == 0 {
        bail!("нет объектов слоя в {}", wired.display());
    }
    // Wi-Fi: the variant of `ldhost-wifi-hwsim` (cfg80211, mac80211, hwsim);
    // the radio of the bench is not taken.
    let wifi = crate::ldhost_c::with_wifi(Some("hwsim"), || {
        crate::ldhost_c::build(arch, true)?;
        Ok(crate::ldhost_c::objects_dir(arch, true))
    })?;
    let mut wifi_count = 0;
    for entry in fs::read_dir(&wifi).with_context(|| format!("нет {}", wifi.display()))?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let keep = name.ends_with(".o") && (name.starts_with("compat-") || name.starts_with("cfg80211-") || name.starts_with("mac80211-"));
        if keep {
            add(files, format!("host/lib/wifi/{name}"), fs::read(entry.path())?, 0o644);
            wifi_count += 1;
        }
    }
    add(files, "host/lib/wifi/modules", b"cfg80211\nmac80211\n".to_vec(), 0o644);
    say!("ddk: слой - {count} объектов, вариант Wi-Fi - {wifi_count}");
    let mut text = String::from("# Flags of clang for a driver of the Linux driver host (ldhost_c::device_flags).\n");
    for flag in crate::ldhost_c::device_flags(arch) {
        text.push_str(&flag);
        text.push('\n');
    }
    add(files, "host/cflags", text.into_bytes(), 0o644);
    let host = paths::workspace_root().join("tools/ldhost");
    let headers = add_tree(files, &host.join("compat/include"), "host/include/compat")? + add_tree(files, &host.join("linux/include"), "host/include/linux")?;
    say!("ddk: заголовков {headers}");
    Ok(())
}

/// Собрать `ddk-1.0.fpk`; путь к нему.
pub fn build(arch: Arch) -> Result<PathBuf> {
    build_with(arch, true)
}

/// То же, утилита `ddk` - из сборки `release` или отладочной.
pub fn build_with(arch: Arch, release: bool) -> Result<PathBuf> {
    if arch != Arch::X86_64 {
        bail!("DDK есть только у x86-64: компилятор - clang Debian 12 amd64 в слое Linux");
    }
    let tool = match build::packaged_program(arch, release, "ddk") {
        Ok(path) => path,
        Err(_) => {
            build::build_all(&build::BuildOptions { arch, release, kernel: false, initrd: false, installer: false })?;
            build::packaged_program(arch, release, "ddk")?
        }
    };
    let mut files = Vec::new();
    add(&mut files, "bin/ddk", fs::read(&tool)?, 0o755);
    toolchain(&mut files)?;
    host_link(arch, &mut files)?;
    host_objects(arch, &mut files)?;
    let dir = source_dir();
    let templates = add_tree(&mut files, &dir.join("templates"), "share/templates")?;
    for doc in ["AGENTS.md", "CLAUDE.md"] {
        add(&mut files, doc, fs::read(dir.join(doc)).with_context(|| format!("нет {}", dir.join(doc).display()))?, 0o644);
    }
    let host = paths::workspace_root().join("tools/ldhost");
    add(&mut files, "share/licenses/ldhost/LICENSE", fs::read(host.join("LICENSE"))?, 0o644);
    add(&mut files, "share/licenses/linux/COPYING", fs::read(host.join("linux/COPYING"))?, 0o644);
    add(&mut files, "share/ddk/linux-version", fs::read(host.join("linux/VERSION"))?, 0o644);
    // What the system already has: the modules of the hosts of this build.
    add(&mut files, "share/ddk/MODULES", fs::read(host.join("linux/MODULES"))?, 0o644);
    add(&mut files, "share/ddk/MODULES.wifi", fs::read(host.join("linux/MODULES.wifi"))?, 0o644);
    add(&mut files, "share/ddk/fetch-linux.js", fs::read(dir.join("fetch-linux.js"))?, 0o644);
    add(&mut files, "share/ddk/fossai-version", format!("{}.{}\n", crate::version::VERSION, crate::version::build_number()?).into_bytes(), 0o644);
    say!("ddk: шаблонов {templates}");

    let mut builder = Builder::new(Kind::Package, PACKAGE, VERSION);
    builder.field("summary", "FossAi DDK: build, run and test a driver of Linux (C, the Linux driver host) on this machine and send it to FossAi; clang/lld 19 of Debian 12");
    builder.field("caption", "Набор для драйверов (DDK)");
    builder.field("about", "перенос драйвера Linux на C, сборка, запуск и проверка на этой машине, отправка разработчикам FossAi (ddk new/build/run/test/submit)");
    builder.field("permissions", "files net");
    builder.requires("debian");
    let mut seen = BTreeSet::new();
    let mut bytes = 0usize;
    for file in &files {
        if !seen.insert(file.path.clone()) {
            continue;
        }
        bytes += file.data.len();
        builder.file(&Entry { path: file.path.clone(), mode: file.mode, uid: 0, gid: 0, data: file.data.clone() });
    }
    let mut package = builder.finish();
    crate::keys::sign(&mut package, &crate::keys::release()?);
    let out = package_path();
    fs::create_dir_all(out.parent().unwrap())?;
    fs::write(&out, &package)?;
    say!("ddk: {} - {} файлов, {} МиБ содержимого, пакет {} МиБ", out.display(), seen.len(), bytes >> 20, package.len() >> 20);
    Ok(out)
}

/// Импорт присланного драйвера (см. описание модуля).
pub fn import(source: &str, tracker: Option<&str>, dry_run: bool) -> Result<()> {
    crate::ddk_import::run(source, tracker, dry_run)
}

/// Проверка присланного драйвера на стенде (`ddk-e1000`): что сделал бы импорт.
pub fn check_submission(bytes: &[u8]) -> Result<String> {
    crate::ddk_import::check_submission(bytes)
}
