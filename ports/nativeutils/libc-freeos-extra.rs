// ── nativeutils: what uutils' dependency graph needs beyond std ─────────────
//
// Appended to the `freeos` module of the user-side `libc` copy only (std keeps
// its own `libc` 0.2.189 from ports/rust-std). nix and rustix take the Redox
// branches on FreeOS, and those name a few things our module did not carry.
// Values come from libc/freeos and picolibc headers where they exist there;
// where FreeOS has no such thing the value is chosen not to collide with a
// real one, so a caller gets EINVAL instead of a different flag.

/// nix (Redox branch) reads errno through glibc's name.
#[inline]
pub unsafe fn __errno_location() -> *mut c_int {
    __errno()
}

extern "C" {
    // libc/freeos/posix.c
    pub fn getpriority(which: c_int, who: crate::id_t) -> c_int;
    pub fn setpriority(which: c_int, who: crate::id_t, prio: c_int) -> c_int;
    // picolibc pwd.h / grp.h (read /etc/passwd and /etc/group)
    pub fn getpwnam(name: *const c_char) -> *mut passwd;
    pub fn getpwuid(uid: crate::uid_t) -> *mut passwd;
    pub fn getgrgid(gid: crate::gid_t) -> *mut group;
    pub fn getgrnam(name: *const c_char) -> *mut group;
    // nativeutils/src/shim.rs (not in libc/freeos)
    pub fn faccessat(dirfd: c_int, path: *const c_char, mode: c_int, flags: c_int) -> c_int;
    pub fn pthread_atfork(
        prepare: Option<unsafe extern "C" fn()>,
        parent: Option<unsafe extern "C" fn()>,
        child: Option<unsafe extern "C" fn()>,
    ) -> c_int;
}

extern "C" {
    // picolibc langinfo.h, time.h, stdlib.h
    pub fn nl_langinfo(item: crate::nl_item) -> *mut c_char;
    pub fn strftime(s: *mut c_char, max: size_t, format: *const c_char, tm: *const tm) -> size_t;
    pub fn mkstemps(template: *mut c_char, suffixlen: c_int) -> c_int;
    // nativeutils/src/sys.rs
    pub fn issetugid() -> c_int;
    pub fn popen(command: *const c_char, mode: *const c_char) -> *mut crate::FILE;
    pub fn pclose(stream: *mut crate::FILE) -> c_int;
}

// nl_item values of picolibc's langinfo.h (an enum in that order).
pub const CODESET: crate::nl_item = 0;
pub const D_T_FMT: crate::nl_item = 1;
pub const D_FMT: crate::nl_item = 2;
pub const T_FMT: crate::nl_item = 3;
pub const T_FMT_AMPM: crate::nl_item = 4;
pub const AM_STR: crate::nl_item = 5;
pub const PM_STR: crate::nl_item = 6;
pub const DAY_1: crate::nl_item = 7;
pub const ABDAY_1: crate::nl_item = 14;
pub const MON_1: crate::nl_item = 21;
pub const ABMON_1: crate::nl_item = 33;
pub const ERA: crate::nl_item = 45;
pub const ERA_D_FMT: crate::nl_item = 46;
pub const ERA_D_T_FMT: crate::nl_item = 47;
pub const ERA_T_FMT: crate::nl_item = 48;
pub const ALT_DIGITS: crate::nl_item = 49;
pub const RADIXCHAR: crate::nl_item = 50;
pub const THOUSEP: crate::nl_item = 51;
pub const YESEXPR: crate::nl_item = 52;
pub const NOEXPR: crate::nl_item = 53;
pub const YESSTR: crate::nl_item = 54;
pub const NOSTR: crate::nl_item = 55;
pub const CRNCYSTR: crate::nl_item = 56;

// Signals the kernel never delivers to native programs.
pub const SIGSTKFLT: c_int = 33;
pub const SIGPWR: c_int = 34;

// Control characters FreeOS terminals do not have: outside c_cc[NCCS].
pub const VSWTC: usize = 11;
pub const VREPRINT: usize = 12;
pub const VDISCARD: usize = 13;
pub const VWERASE: usize = 14;
pub const VLNEXT: usize = 15;
pub const VEOL2: usize = 16;

// waitid/waitpid flags (Linux values; FreeOS has no waitpid for native programs).
pub const WSTOPPED: c_int = 2;
pub const WEXITED: c_int = 4;
pub const WCONTINUED: c_int = 8;
pub const WNOWAIT: c_int = 0x0100_0000;
pub const __WNOTHREAD: c_int = 0x2000_0000;
pub const __WALL: c_int = 0x4000_0000;
pub const __WCLONE: c_int = -0x8000_0000;

// open(2) flags FreeOS does not implement.
pub const O_FSYNC: c_int = O_SYNC;
pub const O_PATH: c_int = 0x0200_0000;
pub const O_SHLOCK: c_int = 0x1000_0000;
pub const O_EXLOCK: c_int = 0x2000_0000;
