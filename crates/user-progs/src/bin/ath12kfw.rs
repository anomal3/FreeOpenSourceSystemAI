// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! `ath12kfw` — the driver program of the package `wifi-ath12k` (Qualcomm
//! WCN7850 / FastConnect 7800, PCI `17cb:1107`).
//!
//! ```text
//!   ath12kfw 17cb:1107 <place>   as `drvd` starts it: the package is installed,
//!                                tell the kernel to boot the card with the
//!                                firmware the package brought, print the answer
//!   ath12kfw                     only print what the kernel driver says now
//! ```
//!
//! The driver itself is in the kernel (`net::ath12k`): network drivers stay
//! built in (milestone "drivers", D1), and the card needs megabytes of DMA
//! memory for its firmware that a driver program cannot get. What the kernel
//! cannot carry is the firmware — Qualcomm's binaries from linux-firmware,
//! redistributable but not ours — and that is what the package brings, with
//! this program as the "driver" `drvd` starts for the device. It asks the
//! kernel shell (`ath12k start`), prints its answer into the log and
//! ends with zero: the card lives on in the kernel; a restart by `drvd`
//! would not help anything a second boot of the firmware does not.

#![no_std]
#![no_main]

use user_progs::{Args, exit, kernel_command, println, sleep_ms};

/// Where `pkg` puts the firmware of the package (`/opt/<package>/...`).
const FIRMWARE: &str = "/opt/wifi-ath12k/lib/firmware";

static mut OUT: [u8; user_abi::KERNEL_COMMAND_OUT] = [0; user_abi::KERNEL_COMMAND_OUT];

/// Run a kernel shell command and print its answer line by line.
fn command(line: &str) -> i64 {
    // SAFETY: the program is single-threaded; the buffer is used only here.
    let out = unsafe { &mut *core::ptr::addr_of_mut!(OUT) };
    let mut got = kernel_command(line, out);
    // Another program is running its command right now: wait a little.
    for _ in 0..20 {
        if got != user_abi::ERR_AGAIN {
            break;
        }
        sleep_ms(250);
        got = kernel_command(line, out);
    }
    if got < 0 {
        return got;
    }
    let text = core::str::from_utf8(&out[..got as usize]).unwrap_or("(the answer is not UTF-8)");
    for answer in text.lines() {
        let mut buffer = [0u8; 512];
        let prefix = b"ath12kfw: ";
        let len = (prefix.len() + answer.len()).min(buffer.len());
        buffer[..prefix.len()].copy_from_slice(prefix);
        buffer[prefix.len()..len].copy_from_slice(&answer.as_bytes()[..len - prefix.len()]);
        println(core::str::from_utf8(&buffer[..len]).unwrap_or("ath12kfw: ?"));
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: (argc, argv) come from the kernel as they are.
    let args = unsafe { Args::new(argc, argv) };
    let from_drvd = args.get(1).is_some_and(|word| fpk::parse_drive(word).is_some());
    let code = if from_drvd {
        println("ath12kfw: the firmware package is installed; asking the kernel to boot the card");
        let mut line = [0u8; 128];
        let head = b"ath12k start ";
        line[..head.len()].copy_from_slice(head);
        line[head.len()..head.len() + FIRMWARE.len()].copy_from_slice(FIRMWARE.as_bytes());
        let text = core::str::from_utf8(&line[..head.len() + FIRMWARE.len()]).unwrap_or("ath12k start");
        command(text)
    } else {
        command("ath12k status")
    };
    if code < 0 {
        println("ath12kfw: the kernel shell did not answer (only root may ask it)");
        exit(1);
    }
    exit(0)
}
