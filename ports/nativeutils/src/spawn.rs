//! Running another program from a native utility (`xargs`, `find -exec`,
//! `env CMD`, awk's `"cmd" | getline`).
//!
//! FreeOS native programs have no `fork`/`exec`: a program starts another as a
//! task of its own (`SYS_LAUNCH`) from one command line, and may hand it the
//! ends of pipes as standard input and output; nothing else is inherited (no
//! environment, no other descriptors). That is what this module does, and its
//! limits are the kernel's: a line of at most 255 bytes, 32 words, no `"`
//! inside a word. The kernel does not read `#!` for such a launch: a script
//! (the name stubs of this program among them) is started through its
//! interpreter here.

use std::io;
use std::io::Read;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;

use crate::sys::syscall;

const SYS_LAUNCH: usize = 40;
const SYS_WAIT: usize = 22;
const SPAWN_INHERIT: u64 = u64::MAX;
const LAUNCH_KEEP: i64 = -1;
/// `MAX_LINE` of `kernel/src/user/mod.rs`.
pub const MAX_LINE: usize = 255;
/// bash of the Debian root (package `debian`).
const BASH: &str = "/opt/debian/bin/bash";
/// Where the name stubs of this program lie.
const UTILITIES: &str = "/usr/lib/coreutils/bin";

#[repr(C)]
struct Launch {
    command: u64,
    command_len: u64,
    who: u64,
    stdin: i64,
    stdout: i64,
}

/// The command line the kernel parses back into `args` (`launch_words`).
pub fn command_line(args: &[String]) -> io::Result<String> {
    let mut line = String::new();
    for arg in args {
        if arg.contains('"') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "an argument with '\"' cannot be passed to a FreeOS task"));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        if arg.is_empty() || arg.contains(char::is_whitespace) {
            line.push('"');
            line.push_str(arg);
            line.push('"');
        } else {
            line.push_str(arg);
        }
    }
    if line.len() > MAX_LINE {
        return Err(io::Error::from_raw_os_error(libc::E2BIG));
    }
    Ok(line)
}

/// The file a program name means: as given with a `/`, else the first of
/// `/bin`, the utilities of this program, `bin` of the packages, the Debian
/// root's `usr/bin` - the order of the FossAi shell (`find_program`).
pub fn find_program(name: &str) -> Option<String> {
    if name.contains('/') {
        return Some(name.to_string());
    }
    let mut dirs = vec![String::from("/bin"), String::from(UTILITIES)];
    if let Ok(entries) = std::fs::read_dir("/opt") {
        let mut packages: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != "debian").collect();
        packages.sort();
        dirs.extend(packages.into_iter().map(|p| format!("/opt/{p}/bin")));
    }
    dirs.push(String::from("/opt/debian/usr/bin"));
    dirs.push(String::from("/opt/debian/bin"));
    dirs.into_iter().map(|d| format!("{d}/{name}")).find(|p| Path::new(p).is_file())
}

/// `args` with the program found and a `#!` script turned into its
/// interpreter's command (`/bin/sh` and `/bin/bash` are bash of the Debian
/// root, `/usr/bin/env X` is `X` found by name).
pub fn resolve(args: &[String]) -> io::Result<Vec<String>> {
    let Some(first) = args.first() else {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    };
    let program = find_program(first).ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))?;
    let mut head = [0u8; 128];
    let read = std::fs::File::open(&program).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    let mut out = Vec::with_capacity(args.len() + 2);
    if read > 2 && head.starts_with(b"#!") {
        let line = head[2..read].split(|b| *b == b'\n').next().unwrap_or_default();
        let line = String::from_utf8_lossy(line).trim().to_string();
        let mut words = line.split_whitespace();
        let interp = words.next().unwrap_or("");
        match interp {
            "/bin/sh" | "/bin/bash" | "/usr/bin/sh" | "/usr/bin/bash" => out.push(String::from(BASH)),
            "/usr/bin/env" => {
                let named = words.next().ok_or_else(|| io::Error::from_raw_os_error(libc::ENOEXEC))?;
                out.push(find_program(named).ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))?);
            }
            "" => return Err(io::Error::from_raw_os_error(libc::ENOEXEC)),
            other => {
                out.push(other.to_string());
                out.extend(words.map(str::to_string));
            }
        }
    }
    out.push(program);
    out.extend(args[1..].iter().cloned());
    Ok(out)
}

/// Our descriptor `fd` if it is a pipe end (the only thing `SYS_LAUNCH` can
/// hand over), else "keep": the terminal.
fn pipe_or_keep(fd: i32) -> i64 {
    use std::os::fd::BorrowedFd;
    // The standard streams of a native program are no places of its table:
    // `SYS_LAUNCH` cannot take them (the launch failed, xargs said "Command
    // not found"), "keep" hands them over. Their `dup` used to fail and gave
    // "keep" below; since 22.12 (`dup(0..2)` of native CoreCLR) it works.
    if (0..=2).contains(&fd) {
        return LAUNCH_KEEP;
    }
    // SAFETY: 0 and 1 stay open for the life of the program.
    let fd_ref = unsafe { BorrowedFd::borrow_raw(fd) };
    match fd_ref.try_clone_to_owned().map(std::fs::File::from).and_then(|f| f.metadata()) {
        Ok(meta) if meta.file_type().is_fifo() => i64::from(fd),
        _ => LAUNCH_KEEP,
    }
}

fn keep_pipe(fd: i32) -> Option<i32> {
    let end = pipe_or_keep(fd);
    (end != LAUNCH_KEEP).then_some(end as i32)
}

/// Run `args` (program first) and wait for it; its exit code.
pub fn run(args: &[String]) -> io::Result<i32> {
    let line = command_line(&resolve(args)?)?;
    let task = launch(&line, keep_pipe(0), keep_pipe(1))?;
    wait(task)
}

/// Start the command `line` as a task with `stdin`/`stdout` (pipe ends, or
/// the terminal for `None`); its task number.
pub fn launch(line: &str, stdin: Option<i32>, stdout: Option<i32>) -> io::Result<i64> {
    if line.len() > MAX_LINE {
        return Err(io::Error::from_raw_os_error(libc::E2BIG));
    }
    let request = Launch {
        command: line.as_ptr() as u64,
        command_len: line.len() as u64,
        who: SPAWN_INHERIT,
        stdin: stdin.map_or(LAUNCH_KEEP, i64::from),
        stdout: stdout.map_or(LAUNCH_KEEP, i64::from),
    };
    // SAFETY: `request` and the line it points to live across the call.
    let task = unsafe { syscall(SYS_LAUNCH, &request as *const Launch as usize, 0, 0) };
    if task < 0 {
        return Err(io::Error::from_raw_os_error(libc::ENOENT));
    }
    Ok(task)
}

/// Wait for task `task`; its exit code.
pub fn wait(task: i64) -> io::Result<i32> {
    // SAFETY: no memory is passed.
    let code = unsafe { syscall(SYS_WAIT, task as usize, 0, 0) };
    if code < 0 {
        return Err(io::Error::from_raw_os_error(libc::ECHILD));
    }
    Ok(code as i32)
}

/// The command line for a shell command (`popen`): the words resolved as
/// [`run`] does when it is only words; with shell syntax, `bash -c` of the
/// Debian root (no native `sh` yet - ROADMAP, «Мосты через слой Linux»).
pub fn shell_line(command: &str) -> io::Result<String> {
    let plain = !command.chars().any(|c| "|&;<>()$`\\\"'*?[]#~=%{}".contains(c));
    if plain {
        let words: Vec<String> = command.split_whitespace().map(str::to_string).collect();
        return command_line(&resolve(&words)?);
    }
    if Path::new(BASH).is_file() && !command.contains('"') {
        return Ok(format!("{BASH} -c \"{command}\""));
    }
    Err(io::Error::from_raw_os_error(libc::ENOSYS))
}

/// Hook for patched findutils (`-exec`, `xargs`): `std::process::Command`
/// is not available to native programs. Declared there as
/// `extern "Rust" { fn freeos_run(args: &[String]) -> std::io::Result<i32>; }`.
#[no_mangle]
pub fn freeos_run(args: &[String]) -> io::Result<i32> {
    run(args)
}
