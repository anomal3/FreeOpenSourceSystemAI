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
use std::path::Path;

use crate::sys::syscall;

const SYS_LAUNCH: usize = 40;
const SYS_WAIT: usize = 22;
const SPAWN_INHERIT: u64 = u64::MAX;
const LAUNCH_KEEP: i64 = -1;
/// `MAX_LINE` of `kernel/src/user/mod.rs`.
pub const MAX_LINE: usize = 255;
/// `MAX_ARGS` of `kernel/src/user/mod.rs`: words of a line, the program with
/// them; the kernel drops the rest without a word.
pub const MAX_WORDS: usize = 32;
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
    if args.len() > MAX_WORDS {
        return Err(io::Error::from_raw_os_error(libc::E2BIG));
    }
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
    let mut out = program_words(first)?;
    out.extend(args[1..].iter().cloned());
    Ok(out)
}

/// The program `first` names, with its interpreter in front if it is a script.
fn program_words(first: &str) -> io::Result<Vec<String>> {
    let program = find_program(first).ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))?;
    let mut head = [0u8; 128];
    let read = std::fs::File::open(&program).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    let mut out = Vec::new();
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
    Ok(out)
}

/// Run `args` (program first) and wait for it; its exit code. Its output goes
/// where ours goes, a pipe included (`find -exec ... {} + | tee`). `stdin` -
/// hand over our standard input too; else the terminal: the input of `xargs`
/// is the list of files, not for the command.
pub fn run(args: &[String], stdin: bool) -> io::Result<i32> {
    let line = command_line(&resolve(args)?)?;
    let task = launch(&line, stdin.then_some(0), Some(1))?;
    wait(task)
}

/// Start the command `line` as a task with `stdin`/`stdout` (pipe ends, 0 and
/// 1 - our own streams, `None` - the terminal); its task number.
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

/// Hook for patched findutils: does the command `args` fit one launch? They
/// collect files up to the first "no" (`-exec ... {} +`, `xargs`), so the
/// program is looked up once per name. A program that is not found "fits":
/// the launch itself says why it failed.
#[no_mangle]
pub fn freeos_fits(args: &[String]) -> bool {
    use std::cell::RefCell;
    thread_local!(static FOUND: RefCell<Option<(String, usize, usize)>> = const { RefCell::new(None) });
    let Some(first) = args.first() else {
        return true;
    };
    let (bytes, words) = FOUND.with(|found| {
        let mut found = found.borrow_mut();
        match found.as_ref() {
            Some((name, bytes, words)) if name == first => (*bytes, *words),
            _ => {
                let program = program_words(first).unwrap_or_default();
                let size = (program.iter().map(|w| word_len(w)).sum(), program.len());
                *found = Some((first.clone(), size.0, size.1));
                size
            }
        }
    });
    // A space between the words, none after the last.
    let line = bytes + args[1..].iter().map(|w| word_len(w)).sum::<usize>();
    line <= MAX_LINE + 1 && words + args.len() - 1 <= MAX_WORDS
}

/// Bytes of a word in [`command_line`], the space after it included.
fn word_len(word: &str) -> usize {
    word.len() + 1 + if word.is_empty() || word.contains(char::is_whitespace) { 2 } else { 0 }
}

/// Hook for patched findutils (`-exec`, `xargs`): `std::process::Command`
/// is not available to native programs. Declared there as
/// `extern "Rust" { fn freeos_run(args: &[String]) -> std::io::Result<i32>; }`.
#[no_mangle]
pub fn freeos_run(args: &[String]) -> io::Result<i32> {
    run(args, false)
}
