//! The C part of the Linux driver host (12.12): the layer `tools/ldhost/compat`
//! and the drivers of Linux in `tools/ldhost/linux`, compiled by our clang for
//! the target of the programs and packed into one archive that
//! `tools/ldhost/build.rs` links into `ldhost` (`LDHOST_LINUX_LIB`).
//!
//! Which drivers: `tools/ldhost/linux/MODULES`, a line per module -
//! `<module> <directory> [CONFIG_X ...]`. The sources of a module are read from
//! the Makefile of its directory, as Kbuild has them (`<module>-objs :=`,
//! `<module>-y +=`, `<module>-$(CONFIG_X) +=` when `CONFIG_X` is listed on the
//! line). Adding a driver of Linux is: its directory from the same tag, a line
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

/// One module of Linux: its name (`KBUILD_MODNAME`), directory, sources.
struct Module {
    name: String,
    dir: PathBuf,
    sources: Vec<PathBuf>,
}

/// `<module>-objs`/`<module>-y`/`<module>-$(CONFIG_X)` of a Kbuild Makefile.
fn makefile_sources(makefile: &Path, module: &str, configs: &[String]) -> Result<Vec<String>> {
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
    let text = std::fs::read_to_string(&list).with_context(|| format!("нет {}", list.display()))?;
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
        let configs: Vec<String> = words.map(str::to_string).collect();
        let dir = linux.join(dir);
        let sources = makefile_sources(&dir.join("Makefile"), name, &configs)?
            .into_iter()
            .map(|file| dir.join(file))
            .collect();
        modules.push(Module {
            name: name.to_string(),
            dir,
            sources,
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
    let include = host_dir().join("compat/include");
    flags.push(format!("-I{}", include.display()));
    flags
}

/// Build the archive for `arch`; its path (`.../libldhost_linux.a`).
pub fn build(arch: Arch, release: bool) -> Result<PathBuf> {
    let triple = freeos_cc::triple(cbuild::c_target(arch));
    let out = paths::target_dir()
        .join("ldhost/c")
        .join(triple)
        .join(paths::profile_dir_name(release));
    std::fs::create_dir_all(&out).with_context(|| format!("не создать {}", out.display()))?;
    let clang = cbuild::llvm_tool("clang")?;
    let ar = cbuild::llvm_tool("llvm-ar")?;
    let common = common_flags(arch, release);
    let modules = modules()?;

    let mut newest = None;
    newest_header(&host_dir().join("compat/include"), &mut newest);
    for module in &modules {
        newest_header(&module.dir, &mut newest);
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
            args.push(format!("-DKBUILD_MODNAME=\"{}\"", module.name));
            args.push(format!("-DKBUILD_BASENAME=\"{stem}\""));
            args.push(format!("-DLDH_MODULE={}", module.name));
            jobs.push(Job {
                source: source.clone(),
                object: out.join(format!("{}-{stem}.o", module.name)),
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
        text.push_str(&format!("int ldh_module_init_{}(void);\n", module.name));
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
        let mut cmd = Command::new(&ar);
        cmd.arg("rcs").arg(&archive);
        for job in &jobs {
            cmd.arg(&job.object);
        }
        crate::util::run(&mut cmd, "llvm-ar (ldhost)")?;
    }
    Ok(archive)
}
