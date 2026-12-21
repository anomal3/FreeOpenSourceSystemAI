// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! Time: milliseconds since boot, sleep, short delays, deadlines.
//! Время: миллисекунды с загрузки, сон, короткие задержки, сроки.
//!
//! The kernel counts milliseconds. A delay shorter than that (a register that
//! needs 10 µs after a reset) spins on the time-stamp counter, measured
//! against the kernel's clock on first use (~20 ms once).

use core::cell::Cell;

use crate::sys::{SYS_SLEEP, SYS_UPTIME, SYS_YIELD, syscall};

/// Milliseconds since boot. Миллисекунды с загрузки.
#[must_use]
pub fn uptime_ms() -> u64 {
    // SAFETY: no arguments.
    let value = unsafe { syscall(SYS_UPTIME, 0, 0, 0) };
    value.max(0) as u64
}

/// Sleep `ms` milliseconds (other programs run). Уснуть на `ms` мс.
pub fn sleep_ms(ms: u64) {
    // SAFETY: a number.
    unsafe { syscall(SYS_SLEEP, ms as usize, 0, 0) };
}

/// Give the processor away once. Отдать процессор.
pub fn yield_now() {
    // SAFETY: no arguments.
    unsafe { syscall(SYS_YIELD, 0, 0, 0) };
}

struct Calibration(Cell<u64>);
// SAFETY: one thread.
unsafe impl Sync for Calibration {}

/// Ticks of the time-stamp counter per microsecond (0 - not measured yet).
static TICKS_PER_US: Calibration = Calibration(Cell::new(0));

#[cfg(target_arch = "x86_64")]
fn ticks() -> u64 {
    // SAFETY: `rdtsc` reads a counter, it has no other effect.
    unsafe { core::arch::x86_64::_rdtsc() }
}

#[cfg(not(target_arch = "x86_64"))]
fn ticks() -> u64 {
    uptime_ms() * 1000
}

fn ticks_per_us() -> u64 {
    let known = TICKS_PER_US.0.get();
    if known != 0 {
        return known;
    }
    // Between two changes of the millisecond clock, ~20 ms.
    let start_ms = uptime_ms();
    while uptime_ms() == start_ms {
        core::hint::spin_loop();
    }
    let from_ms = uptime_ms();
    let from = ticks();
    while uptime_ms() < from_ms + 20 {
        core::hint::spin_loop();
    }
    let elapsed_us = (uptime_ms() - from_ms) * 1000;
    let rate = ((ticks() - from) / elapsed_us.max(1)).max(1);
    TICKS_PER_US.0.set(rate);
    rate
}

/// Wait `us` microseconds. From a millisecond on - [`sleep_ms`]; shorter -
/// spinning (the processor stays busy, keep these short).
///
/// Подождать `us` микросекунд: от миллисекунды - сон, короче - в цикле.
pub fn delay_us(us: u64) {
    if us >= 1000 {
        sleep_ms(us.div_ceil(1000));
        return;
    }
    let until = ticks() + us * ticks_per_us();
    while ticks() < until {
        core::hint::spin_loop();
    }
}

/// A deadline: `Deadline::after_ms(100)`, then `expired()`.
/// Срок: `Deadline::after_ms(100)`, затем `expired()`.
#[derive(Clone, Copy, Debug)]
pub struct Deadline(u64);

impl Deadline {
    /// `ms` from now (a millisecond more, so that it never comes early).
    #[must_use]
    pub fn after_ms(ms: u64) -> Self {
        Self(uptime_ms() + ms + 1)
    }

    /// The time is up.
    #[must_use]
    pub fn expired(&self) -> bool {
        uptime_ms() >= self.0
    }

    /// Milliseconds left (0 - up).
    #[must_use]
    pub fn left_ms(&self) -> u64 {
        self.0.saturating_sub(uptime_ms())
    }
}

/// Poll `ready` until it says `true`, at most `ms` milliseconds, with short
/// sleeps in between: `wait_until(100, || regs.read32(STATUS) & DONE != 0)`.
///
/// Спрашивать `ready`, пока не скажет `true`, не дольше `ms`.
pub fn wait_until(ms: u64, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Deadline::after_ms(ms);
    let mut spins = 0u32;
    loop {
        if ready() {
            return true;
        }
        if deadline.expired() {
            return ready();
        }
        spins += 1;
        if spins < 64 { delay_us(10) } else { sleep_ms(1) }
    }
}
