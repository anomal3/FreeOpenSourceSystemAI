//! Information about the system and the program.

use crate::Error;

/// Version of the SDK API the system was built with (see [`crate::API_VERSION`]).
#[must_use]
pub const fn api_version() -> u32 {
    crate::API_VERSION
}

/// Version of the kernel contract (`user_abi::ABI_VERSION`): high half - breaks,
/// low half - additions.
#[must_use]
pub const fn abi_version() -> u32 {
    user_abi::ABI_VERSION
}

/// A snapshot of the machine.
#[derive(Clone, Copy, Debug)]
pub struct Info {
    /// Milliseconds since the system started.
    pub uptime_ms: u64,
    /// Width of the screen in pixels.
    pub screen_width: u32,
    /// Height of the screen in pixels.
    pub screen_height: u32,
    /// Is the dark theme on.
    pub dark_theme: bool,
    /// Memory for pages, bytes (all).
    pub memory_total: u64,
    /// Memory for pages, bytes (free).
    pub memory_free: u64,
    /// Windows on the desktop.
    pub windows: u32,
    /// Running tasks.
    pub tasks: u32,
}

/// Ask the kernel for the counters of the system.
pub fn info() -> crate::Result<Info> {
    let raw = user_progs::sysinfo().ok_or(Error::Unsupported)?;
    const PAGE: u64 = 4096;
    Ok(Info {
        uptime_ms: raw.uptime_ms,
        screen_width: raw.screen_w,
        screen_height: raw.screen_h,
        dark_theme: raw.flags & user_abi::SYSINFO_DARK != 0,
        memory_total: raw.frames_total * PAGE,
        memory_free: raw.frames_free * PAGE,
        windows: raw.windows,
        tasks: raw.tasks_alive,
    })
}

/// Seconds since 1970-01-01 UTC; `None` - the machine has no clock.
#[must_use]
pub fn unix_time() -> Option<u64> {
    match user_progs::time_now() {
        0 => None,
        t => Some(t),
    }
}

/// Milliseconds on the monotonic clock (never goes back).
#[must_use]
pub fn monotonic_ms() -> u64 {
    user_progs::monotonic_ms()
}

/// Sleep for `ms` milliseconds.
pub fn sleep_ms(ms: u64) {
    user_progs::sleep_ms(ms);
}

/// The clipboard text.
#[must_use]
pub fn clipboard_text() -> alloc::string::String {
    user_progs::clipboard_get()
}

/// Put text into the clipboard; `false` if refused.
pub fn set_clipboard_text(text: &str) -> bool {
    user_progs::clipboard_set(text)
}

/// End the program with `code` (0 - success).
pub fn exit(code: i64) -> ! {
    user_progs::exit(code)
}

/// Version of the system in words (`0.9.1205`); `None` on an older kernel.
#[must_use]
pub fn os_version() -> Option<alloc::string::String> {
    user_progs::system_text(user_abi::SYSTEXT_VERSION)
}

/// Architecture of the machine (`x86_64`, `aarch64`).
#[must_use]
pub fn architecture() -> Option<alloc::string::String> {
    user_progs::system_text(user_abi::SYSTEXT_ARCH)
}

/// Name of the computer (`/etc/hostname`).
#[must_use]
pub fn machine_name() -> Option<alloc::string::String> {
    user_progs::system_text(user_abi::SYSTEXT_HOSTNAME)
}

/// Name of the person who is signed in (`root` on the live system).
#[must_use]
pub fn user_name() -> Option<alloc::string::String> {
    user_progs::system_text(user_abi::SYSTEXT_USER)
}
