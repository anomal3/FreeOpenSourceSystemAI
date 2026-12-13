//! Built-in driver or the Linux driver (13.12): the file `/etc/drivers.cfg`.
//!
//! Some cards have both: a driver of the FossAi kernel (`iwlwifi`, `ath9k`,
//! `ath12k`, `e1000`) and the Linux one in the driver host package `ldhost`.
//! The built-in one wins unless the file names the card:
//!
//! ```text
//! # Драйверы устройств: linux=vvvv:dddd - драйвер Linux (ldhost) вместо встроенного.
//! linux=8086:a370
//! ```
//!
//! One `linux=` line per card (a comma-separated list is read too). The
//! kernel reads the file once, when the drivers look for their cards at boot
//! (the root and `/etc` are mounted by then); a change takes effect after a
//! restart. The device manager writes it through `drvd` (`linux-vvvv_dddd`,
//! `native-vvvv_dddd`), which runs as root.
//!
//! No allocation, as the rest of the crate: [`set`] writes into any
//! [`core::fmt::Write`].

use core::fmt::Write;

/// The file, full path.
pub const PATH: &str = "/etc/drivers.cfg";
/// The file by its name in `/etc` (the kernel's `config::read`).
pub const NAME: &str = "drivers.cfg";
/// The key of a line.
pub const KEY: &str = "linux";

const HEADER: &str = "# Драйверы устройств (13.12): linux=vvvv:dddd - драйвер Linux (ldhost) вместо встроенного.\n";

/// Cards the file gives to the Linux driver.
pub fn linux_ids(text: &str) -> impl Iterator<Item = (u16, u16)> + '_ {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with('#') {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            (key.trim() == KEY).then_some(value)
        })
        .flat_map(|value| value.split(',').filter_map(crate::parse_id))
}

/// Does the file give this card to the Linux driver.
#[must_use]
pub fn wants_linux(text: &str, vendor: u16, device: u16) -> bool {
    linux_ids(text).any(|id| id == (vendor, device))
}

/// The file with the card given to the Linux driver (`linux`) or back to
/// the built-in one; other lines stay as they were.
pub fn set(text: &str, id: (u16, u16), linux: bool, out: &mut impl Write) -> core::fmt::Result {
    if !text.lines().any(|line| line.trim_start().starts_with('#')) {
        out.write_str(HEADER)?;
    }
    for line in text.lines() {
        let Some((_, value)) = line.trim().split_once('=').filter(|(key, _)| key.trim() == KEY) else {
            if !line.trim().is_empty() {
                writeln!(out, "{line}")?;
            }
            continue;
        };
        let mut first = true;
        for item in value.split(',').filter(|item| crate::parse_id(item).is_some_and(|other| other != id)) {
            if first {
                write!(out, "{KEY}=")?;
            } else {
                out.write_char(',')?;
            }
            out.write_str(item.trim())?;
            first = false;
        }
        if !first {
            out.write_char('\n')?;
        }
    }
    if linux {
        writeln!(out, "{KEY}={:04x}:{:04x}", id.0, id.1)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;
    use std::vec::Vec;

    #[test]
    fn reads_lines_and_lists() {
        let text = "# c\nlinux=8086:a370\nother=1\n linux = 168c:0030, 17cb:1107\n#linux=1234:5678\n";
        let ids: Vec<(u16, u16)> = linux_ids(text).collect();
        assert_eq!(ids, [(0x8086, 0xa370), (0x168c, 0x0030), (0x17cb, 0x1107)]);
        assert!(wants_linux(text, 0x8086, 0xa370));
        assert!(!wants_linux(text, 0x1234, 0x5678));
        assert!(!wants_linux("", 0x8086, 0xa370));
    }

    #[test]
    fn set_adds_and_removes() {
        let mut out = String::new();
        set("", (0x8086, 0xa370), true, &mut out).unwrap();
        assert!(out.starts_with('#'));
        assert!(wants_linux(&out, 0x8086, 0xa370));
        let mut twice = String::new();
        set(&out, (0x8086, 0xa370), true, &mut twice).unwrap();
        assert_eq!(linux_ids(&twice).count(), 1);
        let mut back = String::new();
        set(&twice, (0x8086, 0xa370), false, &mut back).unwrap();
        assert!(!wants_linux(&back, 0x8086, 0xa370));
        assert!(back.starts_with('#'));
        let mut kept = String::new();
        set("x=1\nlinux=168c:0030,8086:a370\n", (0x8086, 0xa370), false, &mut kept).unwrap();
        assert!(kept.contains("x=1\n"));
        assert!(kept.contains("linux=168c:0030\n"));
        assert!(!wants_linux(&kept, 0x8086, 0xa370));
    }
}
