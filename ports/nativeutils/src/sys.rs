//! C functions the dependency graph links against that libc/freeos does not
//! have, and the start-up the utilities need. Kept here, next to their only
//! callers, rather than in the system libc: each is a narrow answer for one
//! crate, not a POSIX implementation.

use core::ffi::{c_char, c_int};

/// Raw FreeOS system call (`int 0x80` / `svc #0`, three arguments), as
/// `libc/freeos/freeos-syscall.h`.
#[inline]
pub unsafe fn syscall(number: usize, a0: usize, a1: usize, a2: usize) -> i64 {
    let result: i64;
    #[cfg(target_arch = "x86_64")]
    core::arch::asm!("int 0x80", inlateout("rax") number as i64 => result,
        in("rdi") a0, in("rsi") a1, in("rdx") a2, options(nostack));
    #[cfg(target_arch = "aarch64")]
    core::arch::asm!("svc #0", in("x8") number, inlateout("x0") a0 as i64 => result,
        in("x1") a1, in("x2") a2, options(nostack));
    result
}

const SYS_SYSTEXT: usize = 104;
const SYSTEXT_CWD: usize = 4;

/// Current directory at start. A native program has none of its own: libc
/// starts at `/`. Started by a Linux program (bash, Node) or from a terminal
/// tab, the kernel names that directory (`SYSTEXT_CWD`); the utilities start
/// there, as `ls` from `cd /x && ls` must.
pub fn enter_start_dir() {
    let mut buf = [0u8; 4096];
    // SAFETY: the buffer is ours and writable for its whole length.
    let len = unsafe { syscall(SYS_SYSTEXT, SYSTEXT_CWD, buf.as_mut_ptr() as usize, buf.len()) };
    if len <= 0 || len as usize > buf.len() {
        return;
    }
    if let Ok(dir) = core::str::from_utf8(&buf[..len as usize]) {
        let _ = std::env::set_current_dir(dir);
    }
}

/// `faccessat` (crate `faccess`, `test -x`): relative to the current
/// directory or with an absolute path it is `access`; relative to another
/// directory descriptor FreeOS has no way to ask.
#[no_mangle]
pub unsafe extern "C" fn faccessat(dirfd: c_int, path: *const c_char, mode: c_int, _flags: c_int) -> c_int {
    if path.is_null() {
        *libc::__errno() = libc::EFAULT;
        return -1;
    }
    if dirfd != libc::AT_FDCWD && *path != b'/' as c_char {
        *libc::__errno() = libc::ENOSYS;
        return -1;
    }
    libc::access(path, mode)
}

/// `pthread_atfork` (crate `rand` 0.8 reseeds after `fork`): FreeOS has no
/// `fork`, so there is never a child to run the handlers in.
#[no_mangle]
pub extern "C" fn pthread_atfork(
    _prepare: Option<unsafe extern "C" fn()>,
    _parent: Option<unsafe extern "C" fn()>,
    _child: Option<unsafe extern "C" fn()>,
) -> c_int {
    0
}

// `sigemptyset` & co.: header macros in picolibc. Native programs get no
// signals; `sigset_t` is one `unsigned long`, bit `n - 1` for signal `n`.

#[no_mangle]
pub unsafe extern "C" fn sigfillset(set: *mut libc::sigset_t) -> c_int {
    if set.is_null() {
        *libc::__errno() = libc::EFAULT;
        return -1;
    }
    *set = !0;
    0
}

#[no_mangle]
pub unsafe extern "C" fn sigemptyset(set: *mut libc::sigset_t) -> c_int {
    if set.is_null() {
        *libc::__errno() = libc::EFAULT;
        return -1;
    }
    *set = 0;
    0
}

fn sig_bit(sig: c_int) -> Option<libc::sigset_t> {
    (1..=64).contains(&sig).then(|| 1 << (sig - 1))
}

#[no_mangle]
pub unsafe extern "C" fn sigaddset(set: *mut libc::sigset_t, sig: c_int) -> c_int {
    match (set.is_null(), sig_bit(sig)) {
        (false, Some(bit)) => {
            *set |= bit;
            0
        }
        _ => {
            *libc::__errno() = libc::EINVAL;
            -1
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn sigismember(set: *const libc::sigset_t, sig: c_int) -> c_int {
    match (set.is_null(), sig_bit(sig)) {
        (false, Some(bit)) => c_int::from(*set & bit != 0),
        _ => {
            *libc::__errno() = libc::EINVAL;
            -1
        }
    }
}

/// Streams `popen` opened and the task behind each, for `pclose`.
static POPENED: std::sync::Mutex<Vec<(usize, i64)>> = std::sync::Mutex::new(Vec::new());

/// `popen` (awk: `"cmd" | getline`, `print | "cmd"`): the command runs as a
/// task of its own (`SYS_LAUNCH`) with one end of a pipe as its standard
/// output (`"r"`) or input (`"w"`). There is no `/bin/sh` underneath: a plain
/// command line goes to the kernel as it is, one with shell syntax to bash of
/// the Debian root when there is one.
#[no_mangle]
pub unsafe extern "C" fn popen(command: *const c_char, mode: *const c_char) -> *mut libc::FILE {
    if command.is_null() || mode.is_null() {
        *libc::__errno() = libc::EINVAL;
        return core::ptr::null_mut();
    }
    let command = core::ffi::CStr::from_ptr(command).to_string_lossy().into_owned();
    let reading = match *mode as u8 {
        b'r' => true,
        b'w' => false,
        _ => {
            *libc::__errno() = libc::EINVAL;
            return core::ptr::null_mut();
        }
    };
    let mut fds = [0 as c_int; 2];
    if libc::pipe(fds.as_mut_ptr()) != 0 {
        return core::ptr::null_mut();
    }
    let (ours, theirs) = if reading { (fds[0], fds[1]) } else { (fds[1], fds[0]) };
    let line = crate::spawn::shell_line(&command);
    let task = match line {
        Ok(line) => crate::spawn::launch(&line, if reading { None } else { Some(theirs) }, if reading { Some(theirs) } else { None }),
        Err(err) => Err(err),
    };
    // The child holds its end now; ours of it goes, or the reader never sees
    // the end of the data.
    libc::close(theirs);
    let task = match task {
        Ok(task) => task,
        Err(err) => {
            libc::close(ours);
            *libc::__errno() = err.raw_os_error().unwrap_or(libc::ENOEXEC);
            return core::ptr::null_mut();
        }
    };
    let stream = libc::fdopen(ours, if reading { c"r".as_ptr() } else { c"w".as_ptr() });
    if stream.is_null() {
        libc::close(ours);
        return stream;
    }
    if let Ok(mut open) = POPENED.lock() {
        open.push((stream as usize, task));
    }
    stream
}

/// `pclose`: close the stream, wait for its command, its exit status in the
/// form of `wait` (code in the high byte).
#[no_mangle]
pub unsafe extern "C" fn pclose(stream: *mut libc::FILE) -> c_int {
    let task = POPENED.lock().ok().and_then(|mut open| {
        let at = open.iter().position(|(s, _)| *s == stream as usize)?;
        Some(open.remove(at).1)
    });
    let Some(task) = task else {
        *libc::__errno() = libc::ECHILD;
        return -1;
    };
    libc::fclose(stream);
    match crate::spawn::wait(task) {
        Ok(code) => (code & 0xff) << 8,
        Err(_) => -1,
    }
}

/// `issetugid` (plib's temporary files): FreeOS has no set-uid programs.
#[no_mangle]
pub extern "C" fn issetugid() -> c_int {
    0
}

/// `getgroups` (id, test -G): one group per program, the primary one; the
/// supplementary list is empty.
#[no_mangle]
pub extern "C" fn getgroups(_size: c_int, _list: *mut libc::gid_t) -> c_int {
    0
}

/// `mkfifo`/`mknod`: FreeOS file systems have no named pipes or device nodes.
#[no_mangle]
pub unsafe extern "C" fn mkfifo(_path: *const c_char, _mode: libc::mode_t) -> c_int {
    *libc::__errno() = libc::ENOSYS;
    -1
}

#[no_mangle]
pub unsafe extern "C" fn mknod(_path: *const c_char, _mode: libc::mode_t, _dev: libc::dev_t) -> c_int {
    *libc::__errno() = libc::ENOSYS;
    -1
}

/// `execve` (`env CMD`, nix `execvp`): a native program cannot replace its
/// image; the command runs as a task of its own ([`crate::spawn::run`]) and
/// this program exits with its code - what the caller of `env` sees is the
/// same.
#[no_mangle]
pub unsafe extern "C" fn execve(path: *const c_char, argv: *const *const c_char, _envp: *const *const c_char) -> c_int {
    if path.is_null() {
        *libc::__errno() = libc::EFAULT;
        return -1;
    }
    let mut args = Vec::new();
    let mut at = argv;
    while !at.is_null() && !(*at).is_null() {
        args.push(core::ffi::CStr::from_ptr(*at).to_string_lossy().into_owned());
        at = at.add(1);
    }
    let program = core::ffi::CStr::from_ptr(path).to_string_lossy().into_owned();
    if args.is_empty() {
        args.push(program);
    } else {
        args[0] = program;
    }
    match crate::spawn::run(&args) {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            *libc::__errno() = err.raw_os_error().unwrap_or(libc::ENOEXEC);
            -1
        }
    }
}

/// `execvp` - [`execve`] with a name looked up in `/bin`.
#[no_mangle]
pub unsafe extern "C" fn execvp(file: *const c_char, argv: *const *const c_char) -> c_int {
    execve(file, argv, core::ptr::null())
}
