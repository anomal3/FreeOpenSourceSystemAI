//! GMBUS: the display engine's I²C controller (`intel_gmbus_regs.h`).
//! Registers of the PCH display (every Gen9+ platform, Broxton included).

pub const GMBUS0: usize = 0xC5100;
pub const GMBUS1: usize = 0xC5104;
pub const GMBUS2: usize = 0xC5108;
pub const GMBUS3: usize = 0xC510C;
pub const GMBUS4: usize = 0xC5110;

pub const RATE_100KHZ: u32 = 0;

pub const SW_CLR_INT: u32 = 1 << 31;
pub const SW_RDY: u32 = 1 << 30;
pub const CYCLE_WAIT: u32 = 1 << 25;
pub const CYCLE_INDEX: u32 = 2 << 25;
pub const CYCLE_STOP: u32 = 4 << 25;
pub const SLAVE_READ: u32 = 1;

pub const HW_WAIT_PHASE: u32 = 1 << 14;
pub const HW_RDY: u32 = 1 << 11;
/// NAK from the device.
pub const SATOER: u32 = 1 << 10;
pub const ACTIVE: u32 = 1 << 9;

/// Largest transfer of one command (Gen9+).
pub const MAX_BYTES: usize = 511;

/// Clock gating to lift around a transfer: `(register, bit)` —
/// SPT/CNP `SOUTH_DSPCLK_GATE_D`, BXT/GLK `GEN9_CLKGATE_DIS_4`.
#[must_use]
pub const fn clock_gate(pch: crate::Pch) -> Option<(usize, u32)> {
    match pch {
        crate::Pch::Spt | crate::Pch::Cnp => Some((0xC2020, 1 << 31)),
        crate::Pch::None => Some((0x4653C, 1 << 14)),
        _ => None,
    }
}

/// `GMBUS0`: pin and rate.
#[must_use]
pub const fn select(pin: u8) -> u32 {
    pin as u32 | RATE_100KHZ
}

/// `GMBUS1` for a read of `len` bytes from 7-bit `addr`, starting at
/// register `index` (one «index» cycle: write the offset, read).
#[must_use]
pub const fn read_command(addr: u8, len: usize, index: Option<u8>) -> u32 {
    let mut cmd = SW_RDY | CYCLE_WAIT | ((len as u32 & 0x1FF) << 16) | ((addr as u32 & 0x7F) << 1) | SLAVE_READ;
    if let Some(index) = index {
        cmd |= CYCLE_INDEX | ((index as u32) << 8);
    }
    cmd
}

/// `GMBUS1` to end the transaction.
pub const STOP: u32 = CYCLE_STOP | SW_RDY;

/// Bytes of one `GMBUS3` word, least significant first.
pub fn unpack(word: u32, out: &mut [u8]) -> usize {
    let n = out.len().min(4);
    for (i, byte) in out[..n].iter_mut().enumerate() {
        *byte = (word >> (8 * i)) as u8;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        // EDID: 128 bytes from 0x50 at offset 0.
        let cmd = read_command(0x50, 128, Some(0));
        assert_eq!(cmd, SW_RDY | CYCLE_WAIT | CYCLE_INDEX | (128 << 16) | (0x50 << 1) | 1);
        assert_eq!(read_command(0x50, 128, Some(0x80)) & 0xFF00, 0x8000);
        assert_eq!(read_command(0x50, 16, None) & CYCLE_INDEX, 0);
        assert_eq!(STOP, 0x4800_0000);
        assert_eq!(select(5), 5);
        let mut b = [0u8; 4];
        assert_eq!(unpack(0x0403_0201, &mut b), 4);
        assert_eq!(b, [1, 2, 3, 4]);
        let mut two = [0u8; 2];
        unpack(0xFFFF_00FF, &mut two);
        assert_eq!(two, [0xFF, 0x00]);
        assert_eq!(clock_gate(crate::Pch::Cnp), Some((0xC2020, 1 << 31)));
        assert_eq!(clock_gate(crate::Pch::Tgp), None);
    }
}
