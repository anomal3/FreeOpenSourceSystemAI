//! The C part of the Linux driver host (12.12): the layer `tools/ldhost/compat`
//! and the drivers of Linux in `tools/ldhost/linux`, compiled by our clang for
//! the target of the programs and packed into one archive that
//! `tools/ldhost/build.rs` links into `ldhost` (`LDHOST_LINUX_LIB`).
//!
//! Which drivers: `tools/ldhost/linux/MODULES`, a line per module -
//! `<module> <directory> [CONFIG_X ...] [file.o ...]`. The sources of a module
//! are read from the Makefile of its directory, as Kbuild has them
//! (`<module>-objs :=`, `<module>-y +=`, `<module>-$(CONFIG_X) +=` when
//! `CONFIG_X` is listed on the line); a module of one file (`obj-$(CONFIG_X)
//! += tg3.o`) is that file (13.12); objects named on the line (13.12) replace
//! the Makefile - for a directory whose Makefile builds one module out of
//! variables (`libphy-y += $(mdio-bus-y)`) or two initcalls into one module.
//!
//! The PCI ids each module claims (13.12) are read back from its compiled
//! objects: `MODULE_DEVICE_TABLE(pci, table)` of the layer names the table
//! `__ldh_devtable_pci_<table>` ([`pci_ids`]), as `modpost` of Linux reads
//! `__mod_pci__<table>_device_table`. They become `drives` of the package. Adding a driver of Linux is: its directory from the same tag, a line
//! in `MODULES`, and whatever functions of the kernel it calls that the layer
//! does not have yet (`tools/ldhost/README.md`).
//!
//! xtask itself is GPL-3.0 and only *runs* the compiler here; nothing of it is
//! linked into the host (GPL-2.0-only).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};

use crate::arch::Arch;
use crate::cbuild;
use crate::paths;

/// `tools/ldhost`.
fn host_dir() -> PathBuf {
    paths::workspace_root().join("tools/ldhost")
}

/// The Wi-Fi modules (`linux/MODULES.wifi`, 13.12) go into the host only when
/// asked: `FOSSAI_LDHOST_WIFI=1` - all of them, `=hwsim` - cfg80211, mac80211
/// and mac80211_hwsim (the scenario `ldhost-wifi-hwsim`). The wired host
/// rides in every initrd and stays small without them.
fn wifi_mode() -> Option<String> {
    if let Some(mode) = WIFI_OVERRIDE.with(std::cell::Cell::get) {
        return mode.map(str::to_string);
    }
    std::env::var("FOSSAI_LDHOST_WIFI").ok().filter(|v| !v.is_empty() && v != "0")
}

thread_local! {
    /// [`with_wifi`]: the variant this thread builds, over the environment.
    static WIFI_OVERRIDE: std::cell::Cell<Option<Option<&'static str>>> = const { std::cell::Cell::new(None) };
}

/// One build of the host at a time: the variants share the cargo target of
/// `ldhost` (the binary is overwritten by the next variant).
static VARIANT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Run `build` with the Wi-Fi modules `mode` (`None` - the wired host,
/// `Some("hwsim")`, `Some("1")`; `Some("storage")` since 22.12 - the card
/// readers' host of `MODULES.storage`) whatever `FOSSAI_LDHOST_WIFI` says (18.12):
/// the harness builds the `ldhost-net` of `ldhost-wifi-hwsim` itself, so the
/// scenario runs from the ordinary build (CI, a regression run) and leaves
/// the wired host to the other `ldhost-*` scenarios. Builds of the host
/// through here are serialized.
pub fn with_wifi<T>(mode: Option<&'static str>, build: impl FnOnce() -> Result<T>) -> Result<T> {
    let _one = VARIANT_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let before = WIFI_OVERRIDE.with(|cell| cell.replace(Some(mode)));
    let result = build();
    WIFI_OVERRIDE.with(|cell| cell.set(before));
    result
}

/// [`with_wifi`] with what `FOSSAI_LDHOST_WIFI` says (the run's own host).
pub fn with_wifi_env<T>(build: impl FnOnce() -> Result<T>) -> Result<T> {
    let _one = VARIANT_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    build()
}
/// One module of Linux: its name (`KBUILD_MODNAME`), directory, sources.
struct Module {
    name: String,
    dir: PathBuf,
    sources: Vec<PathBuf>,
    /// `-I` directories of the Makefile's `ccflags-y` besides `dir` (21.12).
    includes: Vec<PathBuf>,
    /// `-include` of every source: `contrib/<module>/ddk_shim.h` (21.12, DDK).
    forced: Option<PathBuf>,
    /// `ids=vvvv:dddd,...` of the line (21.12, bcma): the only PCI ids of the
    /// module's tables the package names - a bus driver claims cards of drivers
    /// the host has not (b43) or that have no open driver at all (BCM43142).
    only_ids: Option<Vec<(u16, u16)>>,
    /// `cflag=X` words of the line (21.12, Broadcom wl: `-DUSE_CFG80211`).
    flags: Vec<String>,
}

/// `-I` directories of `ccflags-y`/`subdir-ccflags-y` of a module's Makefile,
/// `$(src)` being the module's directory (21.12, brcmfmac and brcmutil:
/// `-I $(src)/../include` for `<brcmu_utils.h>`). Other flags of Kbuild
/// (`-DDEBUG` of mac80211) are not taken; `$(src)` itself is always there.
fn makefile_includes(makefile: &Path, dir: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(makefile) else {
        return Vec::new();
    };
    let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut dirs: Vec<PathBuf> = Vec::new();
    for line in joined.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((left, right)) = line.split_once(":=").or_else(|| line.split_once("+=")) else {
            continue;
        };
        if !matches!(left.trim(), "ccflags-y" | "subdir-ccflags-y") {
            continue;
        }
        let mut words = right.split_whitespace();
        while let Some(word) = words.next() {
            let path = match word.strip_prefix("-I") {
                Some("") => words.next().unwrap_or(""),
                Some(path) => path,
                None => continue,
            };
            let Some(rest) = path.strip_prefix("$(src)") else {
                continue;
            };
            let rest = rest.trim_matches('/');
            if rest.is_empty() {
                continue;
            }
            let full = dir.join(rest);
            if !dirs.contains(&full) {
                dirs.push(full);
            }
        }
    }
    dirs
}

/// The object of a module's source: `<module>-<stem>.o`; a source in a
/// subdirectory gets it in the name (21.12: brcmfmac has `core.c` and
/// `cyw/core.c`, `wcc/core.c`, `bca/core.c` - `brcmfmac-cyw_core.o`).
fn object_of(out: &Path, module: &Module, source: &Path) -> PathBuf {
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("x");
    let name = match source.strip_prefix(&module.dir) {
        Ok(rel) if rel.components().count() > 1 && rel.components().all(|c| matches!(c, std::path::Component::Normal(_))) => {
            rel.with_extension("").to_string_lossy().replace(['/', '\\'], "_")
        }
        _ => stem.to_string(),
    };
    out.join(format!("{}-{name}.o", module.name))
}

/// `<module>-objs`/`<module>-y`/`<module>-$(CONFIG_X)` of a Kbuild Makefile.
fn makefile_sources(makefile: &Path, module: &str, configs: &[String]) -> Result<Vec<String>> {
    makefile_sources_of(makefile, module, configs, true)
}

fn makefile_sources_of(makefile: &Path, module: &str, configs: &[String], single: bool) -> Result<Vec<String>> {
    let text =
        std::fs::read_to_string(makefile).with_context(|| format!("нет {}", makefile.display()))?;
    // Lines continued with a backslash are one line.
    let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut objects = Vec::new();
    for line in joined.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((left, right)) = line.split_once(":=").or_else(|| line.split_once("+=")) else {
            continue;
        };
        let left = left.trim();
        let wanted = left == format!("{module}-objs")
            || left == format!("{module}-y")
            || configs
                .iter()
                .any(|config| left == format!("{module}-$({config})"));
        if !wanted {
            continue;
        }
        for word in right.split_whitespace() {
            if let Some(stem) = word.strip_suffix(".o") {
                objects.push(format!("{stem}.c"));
            }
        }
    }
    if objects.is_empty() && single {
        // A module of one file: `obj-$(CONFIG_TIGON3) += tg3.o`.
        let wanted = format!("{module}.o");
        let one = joined.lines().any(|line| {
            let line = line.split('#').next().unwrap_or("").trim();
            line.starts_with("obj-")
                && line
                    .split_once("+=")
                    .or_else(|| line.split_once(":="))
                    .is_some_and(|(_, right)| right.split_whitespace().any(|word| word == wanted))
        });
        if one {
            objects.push(format!("{module}.c"));
        }
    }
    if objects.is_empty() {
        bail!(
            "{}: модуль {module} не перечисляет ни одного объектника",
            makefile.display()
        );
    }
    Ok(objects)
}

/// The modules of `tools/ldhost/linux/MODULES`.
fn modules() -> Result<Vec<Module>> {
    let linux = host_dir().join("linux");
    let list = linux.join("MODULES");
    let mut text = std::fs::read_to_string(&list).with_context(|| format!("нет {}", list.display()))?;
    // `storage` (22.12): the host of the card readers - the MMC core of Linux
    // and its SD host drivers (`MODULES.storage`) instead of the wired ones.
    if wifi_mode().as_deref() == Some("storage") {
        let storage = linux.join("MODULES.storage");
        text = std::fs::read_to_string(&storage).with_context(|| format!("нет {}", storage.display()))?;
    }
    // 21.12: drivers sent by people (`ddk submit`, `cargo xtask ddk-import`).
    if wifi_mode().as_deref() == Some("storage") {
        // The storage host takes none of them (they are network drivers).
    } else if let Ok(contrib) = std::fs::read_to_string(linux.join("MODULES.contrib")) {
        text.push('\n');
        text.push_str(&contrib);
    }
    if let Some(mode) = wifi_mode().filter(|mode| mode != "storage") {
        let wifi = std::fs::read_to_string(linux.join("MODULES.wifi")).context("нет MODULES.wifi")?;
        // `wl` (21.12): the host of the non-free component broadcom-wl - the
        // stack of the hwsim host and the modules of broadcom-wl/MODULES.
        let stack_only = mode == "hwsim" || mode == "wl";
        for line in wifi.lines() {
            let name = line.split_whitespace().next().unwrap_or("");
            if !stack_only || line.starts_with('#') || ["cfg80211", "mac80211", "mac80211_hwsim"].contains(&name) {
                text.push('\n');
                text.push_str(line);
            }
        }
        if mode == "wl" {
            let wl = host_dir().join("broadcom-wl/MODULES");
            text.push('\n');
            text.push_str(&std::fs::read_to_string(&wl).with_context(|| format!("нет {}", wl.display()))?);
        }
    }
    let mut modules = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut words = line.split_whitespace();
        let (Some(name), Some(dir)) = (words.next(), words.next()) else {
            continue;
        };
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            bail!(
                "{}: имя модуля {name} должно быть идентификатором C",
                list.display()
            );
        }
        // `+file.o` adds to the Makefile's list, `-file.o` drops from it
        // (13.12, Wi-Fi: mac80211 names minstrel through a variable).
        let mut words: Vec<String> = words.map(str::to_string).collect();
        let flags: Vec<String> = words.iter().filter_map(|w| w.strip_prefix("cflag=")).map(str::to_string).collect();
        words.retain(|w| !w.starts_with("cflag="));
        let mut only_ids = None;
        if let Some(at) = words.iter().position(|w| w.starts_with("ids=")) {
            let list = words.remove(at);
            let mut ids = Vec::new();
            for id in list["ids=".len()..].split(',') {
                let parsed = id.split_once(':').and_then(|(v, d)| {
                    Some((u16::from_str_radix(v, 16).ok()?, u16::from_str_radix(d, 16).ok()?))
                });
                let Some(parsed) = parsed else {
                    bail!("MODULES: {name}: плохой id {id} в ids=");
                };
                ids.push(parsed);
            }
            only_ids = Some(ids);
        }
        let added: Vec<String> = words.iter().filter_map(|w| w.strip_prefix('+')).map(str::to_string).collect();
        let dropped: Vec<String> = words.iter().filter_map(|w| w.strip_prefix('-')).map(str::to_string).collect();
        let (objects, configs): (Vec<String>, Vec<String>) = words
            .into_iter()
            .filter(|w| !w.starts_with('+') && !w.starts_with('-'))
            .partition(|word| word.ends_with(".o"));
        // `LDHOST_ONLY=drivers/net/ethernet,...` (13.12): build only the modules
        // under these directories - one family of drivers can be built and
        // tested while another is half-way through.
        if let Ok(only) = std::env::var("LDHOST_ONLY") {
            if !only.split(',').any(|prefix| !prefix.is_empty() && dir.starts_with(prefix)) {
                continue;
            }
        }
        let dir = linux.join(dir);
        let mut files: Vec<String> = if objects.is_empty() {
            makefile_sources(&dir.join("Makefile"), name, &configs)?
        } else {
            objects.iter().map(|object| format!("{}.c", object.trim_end_matches(".o"))).collect()
        };
        files.retain(|file| !dropped.iter().any(|d| format!("{}.c", d.trim_end_matches(".o")) == *file));
        files.extend(added.iter().map(|a| format!("{}.c", a.trim_end_matches(".o"))));
        let mut sources: Vec<PathBuf> = files.into_iter().map(|file| dir.join(file)).collect();
        let mut includes = makefile_includes(&dir.join("Makefile"), &dir);
        // 21.12: what a driver sent with `ddk submit` brought besides the
        // sources of Linux - `tools/ldhost/contrib/<module>/`: the shim is
        // compiled with the module, `include/` is searched, `ddk_shim.h` is
        // included into every file of the module (as `ddk build` does).
        let mut forced = None;
        let contrib = host_dir().join("contrib").join(name);
        if contrib.is_dir() {
            if contrib.join("ddk_shim.c").is_file() {
                sources.push(contrib.join("ddk_shim.c"));
            }
            if contrib.join("include").is_dir() {
                includes.push(contrib.join("include"));
            }
            if contrib.join("ddk_shim.h").is_file() {
                forced = Some(contrib.join("ddk_shim.h"));
            }
        }
        modules.push(Module {
            name: name.to_string(),
            dir,
            sources,
            includes,
            forced,
            only_ids,
            flags,
        });
    }
    Ok(modules)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

/// The newest header under `dir` (a changed header rebuilds everything that
/// may include it).
fn newest_header(dir: &Path, newest: &mut Option<SystemTime>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            newest_header(&path, newest);
        } else if path.extension().is_some_and(|ext| ext == "h") {
            if let Some(time) = modified(&path) {
                if newest.is_none_or(|known| time > known) {
                    *newest = Some(time);
                }
            }
        }
    }
}

/// One compilation: the command and the object it makes.
struct Job {
    source: PathBuf,
    object: PathBuf,
    args: Vec<String>,
}

/// Flags shared by the layer and the drivers: those of every C program of the
/// system (`freeos_cc`: target, freestanding, PIE, stack canaries) plus what
/// the code of the Linux kernel is written for.
fn common_flags(arch: Arch, release: bool) -> Vec<String> {
    let mut flags = freeos_cc::compile_flags(cbuild::c_target(arch));
    flags.extend(
        [
            "-std=gnu11",
            "-nostdinc",
            "-fno-strict-aliasing",
            "-fwrapv",
            "-fno-common",
            "-fno-delete-null-pointer-checks",
            "-ffunction-sections",
            "-fdata-sections",
            "-D__KERNEL__",
        ]
        .map(String::from),
    );
    flags.push(if release { "-O2" } else { "-O1" }.to_string());
    // The bridge of compat/src/wifi.c is real only with cfg80211 linked in;
    // the block bridge of compat/src/blk.c only with the MMC core (22.12).
    match wifi_mode().as_deref() {
        None => {}
        Some("storage") => flags.push("-DLDH_STORAGE=1".to_string()),
        Some(_) => flags.push("-DLDH_WIFI=1".to_string()),
    }
    let include = host_dir().join("compat/include");
    flags.push(format!("-I{}", include.display()));
    // After the layer: the headers of the subsystems taken from the tag as
    // they are (13.12, Wi-Fi: net/cfg80211.h, net/mac80211.h,
    // linux/ieee80211.h, uapi linux/nl80211.h) - the layer has no file of
    // these names, the kernel's own headers are not here.
    let linux = host_dir().join("linux/include");
    flags.push(format!("-I{}", linux.display()));
    flags.push(format!("-I{}", linux.join("uapi").display()));
    flags
}

/// The flags a driver of Linux is compiled with on the machine itself (21.12,
/// DDK): [`common_flags`] of the release build without the include paths of
/// this tree (the DDK has its own: `/opt/ddk/host/include/...`), and without
/// `LDH_WIFI` - the layer's own sources need it, a driver does not.
pub fn device_flags(arch: Arch) -> Vec<String> {
    common_flags(arch, true)
        .into_iter()
        .filter(|flag| !flag.starts_with("-I") && flag != "-DLDH_WIFI=1" && flag != "-DLDH_STORAGE=1")
        .collect()
}

/// Where the objects of the variant this thread builds lie (21.12, DDK; see
/// [`with_wifi`]).
pub fn objects_dir(arch: Arch, release: bool) -> PathBuf {
    out_dir(arch, release)
}

/// Where the objects and the archive for `arch` go.
fn out_dir(arch: Arch, release: bool) -> PathBuf {
    let triple = freeos_cc::triple(cbuild::c_target(arch));
    // hwsim apart from all of Wi-Fi (18.12): another set of modules - the
    // objects of one must not stand in the archive of the other.
    let variant = match wifi_mode().as_deref() {
        None => "ldhost/c",
        Some("hwsim") => "ldhost/c-hwsim",
        Some("wl") => "ldhost/c-wl",
        Some("storage") => "ldhost/c-storage",
        Some(_) => "ldhost/c-wifi",
    };
    paths::target_dir()
        .join(variant)
        .join(triple)
        .join(paths::profile_dir_name(release))
}

/// One module's PCI ids: `(module, directory under tools/ldhost/linux, ids)`;
/// an id is `vendor:device` (`PCI_ANY_ID` entries - class matches - are left
/// out: `drives` names cards), with the subsystem when the table names both
/// subvendor and subdevice (21.12, `PCI_DEVICE_SUB`: brcmfmac takes
/// `14e4:4365` only as `14e4:4365/14e4:4365` - the same id with another
/// subsystem is BCM43142, which it does not run). An id the module also names
/// without a subsystem is kept once, without it.
pub struct ModuleIds {
    pub module: String,
    pub dir: String,
    pub ids: Vec<fpk::Drive>,
}

/// Drop the entries with a subsystem whose id is also there without one (any
/// subsystem covers them); order kept.
pub fn plain_wins(ids: &mut Vec<fpk::Drive>) {
    let plain: Vec<(u16, u16)> = ids.iter().filter(|id| id.subsystem.is_none()).map(fpk::Drive::id).collect();
    ids.retain(|id| id.subsystem.is_none() || !plain.contains(&id.id()));
}

/// The PCI ids of every module, read from its objects of the last build
/// ([`build`] first). `struct pci_device_id` of the layer: six `u32`
/// (vendor, device, subvendor, subdevice, class, class_mask), `driver_data`
/// (`u64`), `override_only` (`u32`) - 40 bytes on both targets; the table ends
/// with an all-zero entry.
pub fn pci_ids(arch: Arch, release: bool) -> Result<Vec<ModuleIds>> {
    const ENTRY: usize = 40;
    const PREFIX: &[u8] = b"__ldh_devtable_pci_";
    let out = out_dir(arch, release);
    let linux = host_dir().join("linux");
    let mut all = Vec::new();
    for module in modules()? {
        let mut ids = Vec::new();
        for source in &module.sources {
            let object = object_of(&out, &module, source);
            let bytes = std::fs::read(&object).with_context(|| format!("нет {} (сначала сборка)", object.display()))?;
            for table in elf_symbols(&bytes, PREFIX)? {
                for entry in table.chunks_exact(ENTRY) {
                    let word = |at: usize| u32::from_le_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]]);
                    let (vendor, device, class) = (word(0), word(4), word(16));
                    let (subvendor, subdevice) = (word(8), word(12));
                    if vendor == 0 && device == 0 && class == 0 {
                        break;
                    }
                    if vendor > 0xFFFF || device > 0xFFFF {
                        continue;
                    }
                    // `PCI_ANY_ID` in either half: any subsystem.
                    let subsystem =
                        (subvendor <= 0xFFFF && subdevice <= 0xFFFF).then_some((subvendor as u16, subdevice as u16));
                    let id = fpk::Drive { vendor: vendor as u16, device: device as u16, subsystem };
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }
        if let Some(only) = &module.only_ids {
            ids.retain(|id| only.contains(&id.id()));
        }
        plain_wins(&mut ids);
        let dir = module.dir.strip_prefix(&linux).unwrap_or(&module.dir).to_string_lossy().replace('\\', "/");
        all.push(ModuleIds { module: module.name, dir, ids });
    }
    Ok(all)
}

/// The contents of the symbols of an ELF64 little-endian object whose names
/// start with `prefix` (their section bytes at the symbol's value, its size).
fn elf_symbols(bytes: &[u8], prefix: &[u8]) -> Result<Vec<Vec<u8>>> {
    let u16_at = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let u64_at = |at: usize| bytes.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])));
    if bytes.get(0..4) != Some(b"\x7fELF".as_slice()) || bytes.get(4) != Some(&2) || bytes.get(5) != Some(&1) {
        bail!("не ELF64 LE");
    }
    let bad = || anyhow::anyhow!("испорченный ELF");
    let shoff = u64_at(0x28).ok_or_else(bad)? as usize;
    let shentsize = usize::from(u16_at(0x3A).ok_or_else(bad)?);
    let shnum = usize::from(u16_at(0x3C).ok_or_else(bad)?);
    let section = |index: usize| -> Option<(u32, u64, u64, u32, u64)> {
        let at = shoff + index * shentsize;
        // (type, offset, size, link, entsize)
        Some((u32_at(at + 4)?, u64_at(at + 0x18)?, u64_at(at + 0x20)?, u32_at(at + 0x28)?, u64_at(at + 0x38)?))
    };
    let mut found = Vec::new();
    for index in 0..shnum {
        let Some((kind, offset, size, link, entsize)) = section(index) else { continue };
        if kind != 2 || entsize == 0 {
            continue; // SHT_SYMTAB only
        }
        let (_, str_off, str_size, _, _) = section(link as usize).ok_or_else(bad)?;
        let strings = bytes.get(str_off as usize..(str_off + str_size) as usize).ok_or_else(bad)?;
        for sym in 0..(size / entsize) as usize {
            let at = offset as usize + sym * entsize as usize;
            let (Some(name), Some(shndx), Some(value), Some(len)) =
                (u32_at(at), u16_at(at + 6), u64_at(at + 8), u64_at(at + 16))
            else {
                continue;
            };
            let name = &strings[(name as usize).min(strings.len())..];
            let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
            if !name.starts_with(prefix) || shndx == 0 || shndx >= 0xFF00 {
                continue;
            }
            let Some((_, sec_off, sec_size, _, _)) = section(usize::from(shndx)) else { continue };
            if value + len > sec_size {
                continue;
            }
            let start = (sec_off + value) as usize;
            if let Some(data) = bytes.get(start..start + len as usize) {
                found.push(data.to_vec());
            }
        }
    }
    Ok(found)
}

/// Build the archive for `arch`; its path (`.../libldhost_linux.a`).
pub fn build(arch: Arch, release: bool) -> Result<PathBuf> {
    let triple = freeos_cc::triple(cbuild::c_target(arch));
    let out = out_dir(arch, release);
    std::fs::create_dir_all(&out).with_context(|| format!("не создать {}", out.display()))?;
    let clang = cbuild::llvm_tool("clang")?;
    let ar = cbuild::llvm_tool("llvm-ar")?;
    let common = common_flags(arch, release);
    let modules = modules()?;

    let mut newest = None;
    newest_header(&host_dir().join("compat/include"), &mut newest);
    newest_header(&host_dir().join("linux/include"), &mut newest);
    for module in &modules {
        newest_header(&module.dir, &mut newest);
        for include in &module.includes {
            newest_header(include, &mut newest);
        }
    }

    let mut jobs = Vec::new();
    // The layer: our code, warnings shown.
    let compat_src = host_dir().join("compat/src");
    let mut compat: Vec<PathBuf> = std::fs::read_dir(&compat_src)
        .with_context(|| format!("нет {}", compat_src.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "c"))
        .collect();
    compat.sort();
    for source in compat {
        let stem = source
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("x")
            .to_string();
        let mut args = common.clone();
        args.extend(["-Wall", "-Wno-pointer-sign", "-Wno-unused-function"].map(String::from));
        args.push("-DKBUILD_MODNAME=\"ldhost\"".to_string());
        jobs.push(Job {
            source,
            object: out.join(format!("compat-{stem}.o")),
            args,
        });
    }
    // The drivers: code of Linux, unchanged; its warnings are not ours to fix.
    for module in &modules {
        for source in &module.sources {
            let stem = source
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("x")
                .to_string();
            let mut args = common.clone();
            args.push("-w".to_string());
            args.push(format!("-I{}", module.dir.display()));
            for include in &module.includes {
                args.push(format!("-I{}", include.display()));
            }
            if let Some(forced) = &module.forced {
                args.push("-include".to_string());
                args.push(forced.display().to_string());
            }
            args.extend(module.flags.iter().cloned());
            args.push(format!("-DKBUILD_MODNAME=\"{}\"", module.name));
            args.push(format!("-DKBUILD_BASENAME=\"{stem}\""));
            args.push(format!("-DLDH_MODULE={}", module.name));
            jobs.push(Job {
                source: source.clone(),
                object: object_of(&out, module, source),
                args,
            });
        }
    }
    // The table of module_init()s the host runs at start.
    let table = out.join("modules.c");
    let mut text = String::from(
        "// Generated by xtask from tools/ldhost/linux/MODULES. SPDX-License-Identifier: GPL-2.0-only\n",
    );
    for module in &modules {
        // A module without module_init (a library: rtw88_core, mt76) gets an empty one (weak: the module's own wins).
        text.push_str(&format!("__attribute__((weak)) int ldh_module_init_{}(void) {{ return 0; }}\n", module.name));
    }
    text.push_str("int (*const ldh_module_inits[])(void) = {\n");
    for module in &modules {
        text.push_str(&format!("\tldh_module_init_{},\n", module.name));
    }
    text.push_str("\t0\n};\nconst char *const ldh_module_names[] = {\n");
    for module in &modules {
        text.push_str(&format!("\t\"{}\",\n", module.name));
    }
    text.push_str("\t0\n};\n");
    // late_initcall() of a module (cfg80211: regulatory.db), if it has one.
    for module in &modules {
        text.push_str(&format!("int ldh_late_init_{}(void) __attribute__((weak));\n", module.name));
    }
    text.push_str("int (*const ldh_module_late_inits[])(void) = {\n");
    for module in &modules {
        text.push_str(&format!("\tldh_late_init_{},\n", module.name));
    }
    // Weak and absent is null: counted, not terminated.
    text.push_str(&format!("\t0\n}};\nconst int ldh_module_late_count = {};\n", modules.len()));
    if std::fs::read_to_string(&table).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&table, &text)
            .with_context(|| format!("не записать {}", table.display()))?;
    }
    jobs.push(Job {
        source: table,
        object: out.join("modules.o"),
        args: common.clone(),
    });

    // Only what changed (the source, or any header), in parallel.
    let stale: Vec<&Job> = jobs
        .iter()
        .filter(|job| match (modified(&job.object), modified(&job.source)) {
            (Some(object), Some(source)) => {
                source > object || newest.is_some_and(|header| header > object)
            }
            _ => true,
        })
        .collect();
    if !stale.is_empty() {
        say!(
            "> clang: {} файл(ов) C драйвер-хоста ({triple})",
            stale.len()
        );
    }
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(16);
    let failures: Vec<String> = std::thread::scope(|scope| {
        let chunks: Vec<Vec<&Job>> = (0..threads)
            .map(|t| stale.iter().skip(t).step_by(threads).copied().collect())
            .collect();
        let handles: Vec<_> = chunks
            .into_iter()
            .map(|chunk| {
                let clang = clang.clone();
                scope.spawn(move || {
                    let mut failed = Vec::new();
                    for job in chunk {
                        let output = Command::new(&clang)
                            .args(&job.args)
                            .arg("-c")
                            .arg(&job.source)
                            .arg("-o")
                            .arg(&job.object)
                            .output();
                        match output {
                            Ok(output) => {
                                let text = String::from_utf8_lossy(&output.stderr)
                                    .trim_end()
                                    .to_string();
                                if !output.status.success() {
                                    let _ = std::fs::remove_file(&job.object);
                                    failed.push(format!("{}:\n{text}", job.source.display()));
                                } else if !text.is_empty() {
                                    say!("{text}");
                                }
                            }
                            Err(error) => failed.push(format!(
                                "{}: clang не запустился: {error}",
                                job.source.display()
                            )),
                        }
                    }
                    failed
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    });
    if !failures.is_empty() {
        bail!("C драйвер-хоста не собрался:\n{}", failures.join("\n"));
    }

    let archive = out.join("libldhost_linux.a");
    let archive_time = modified(&archive);
    let fresh = archive_time.is_some_and(|archive| {
        jobs.iter()
            .all(|job| modified(&job.object).is_some_and(|o| o <= archive))
    });
    if !fresh {
        let _ = std::fs::remove_file(&archive);
        // The objects go through a response file (20.12): with mt76 in the
        // Wi-Fi host the command line passed the 32 767 characters Windows
        // allows. GNU quoting of llvm-ar: forward slashes, each in quotes.
        let list = out.join("objects.rsp");
        let names: String = jobs
            .iter()
            .map(|job| format!("\"{}\"\n", job.object.display().to_string().replace('\\', "/")))
            .collect();
        std::fs::write(&list, names).with_context(|| format!("не записать {}", list.display()))?;
        let mut cmd = Command::new(&ar);
        cmd.arg("rcs").arg(&archive).arg(format!("@{}", list.display()));
        crate::util::run(&mut cmd, "llvm-ar (ldhost)")?;
    }
    Ok(archive)
}
