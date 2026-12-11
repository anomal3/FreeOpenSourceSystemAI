// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! Time finer than the kernel's millisecond uptime: `udelay`, `ndelay` and
//! `ktime_get` of the Linux layer.
//!
//! x86-64: the time-stamp counter, its rate measured against `SYS_UPTIME` at
//! start (20 ms). AArch64: the generic timer (`cntvct_el0`, rate in
//! `cntfrq_el0`). Without a usable counter `udelay` sleeps whole milliseconds,
//! which is longer than asked - a delay of Linux is "at least".

use core::sync::atomic::{AtomicU64, Ordering};

use ldhost_rt::{sleep_ms, uptime_ms};

/// Counter ticks per second (0 - not measured).
static HZ: AtomicU64 = AtomicU64::new(0);
/// The counter and the uptime at the measurement.
static BASE_TICKS: AtomicU64 = AtomicU64::new(0);
static BASE_MS: AtomicU64 = AtomicU64::new(0);

#[cfg(target_arch = "x86_64")]
fn ticks() -> u64 {
    // SAFETY: `rdtsc` reads a counter; user mode may (CR4.TSD is clear).
    unsafe { core::arch::x86_64::_rdtsc() }
}

#[cfg(target_arch = "aarch64")]
fn ticks() -> u64 {
    let value: u64;
    // SAFETY: reading the virtual counter is allowed at EL0.
    unsafe { core::arch::asm!("isb", "mrs {0}, cntvct_el0", out(reg) value, options(nostack)) };
    value
}

/// Measure the counter. Called once, before any driver runs.
pub fn calibrate() {
    #[cfg(target_arch = "aarch64")]
    {
        let hz: u64;
        // SAFETY: reading the frequency register is allowed at EL0.
        unsafe { core::arch::asm!("mrs {0}, cntfrq_el0", out(reg) hz, options(nostack)) };
        BASE_TICKS.store(ticks(), Ordering::Relaxed);
        BASE_MS.store(uptime_ms(), Ordering::Relaxed);
        HZ.store(hz, Ordering::Relaxed);
    }
    #[cfg(target_arch = "x86_64")]
    {
        // Start on the edge of a millisecond, measure 20 of them.
        let start = uptime_ms();
        let mut now = start;
        while now == start {
            now = uptime_ms();
        }
        let first = ticks();
        let first_ms = now;
        while now < first_ms + 20 {
            now = uptime_ms();
        }
        let last = ticks();
        let hz = last.saturating_sub(first).saturating_mul(1000) / (now - first_ms).max(1);
        BASE_TICKS.store(first, Ordering::Relaxed);
        BASE_MS.store(first_ms, Ordering::Relaxed);
        HZ.store(hz, Ordering::Relaxed);
    }
}

/// Ticks per second, for the log.
pub fn hz() -> u64 {
    HZ.load(Ordering::Relaxed)
}

/// Nanoseconds since boot.
pub fn uptime_ns() -> u64 {
    let hz = hz();
    if hz == 0 {
        return uptime_ms().saturating_mul(1_000_000);
    }
    let elapsed = ticks().saturating_sub(BASE_TICKS.load(Ordering::Relaxed));
    let ns = (u128::from(elapsed) * 1_000_000_000 / u128::from(hz)) as u64;
    BASE_MS
        .load(Ordering::Relaxed)
        .saturating_mul(1_000_000)
        .saturating_add(ns)
}

/// Wait at least `us` microseconds, busy.
pub fn udelay(us: u32) {
    let hz = hz();
    if hz == 0 {
        sleep_ms(u64::from(us).div_ceil(1000).max(1));
        return;
    }
    let want = u64::from(us) * hz / 1_000_000 + 1;
    let start = ticks();
    while ticks().wrapping_sub(start) < want {
        core::hint::spin_loop();
    }
}
