//! Register access: the one thing the kernel provides to this crate.
//!
//! Linux's macros map one to one: `REG_READ`/`REG_WRITE` are [`Hw::read`] and
//! [`Hw::write`], `REG_RMW(reg, set, clr)` is [`HwExt::rmw`],
//! `REG_RMW_FIELD(reg, f, v)` is [`HwExt::rmw_field`], `SM`/`MS` are
//! [`Field::sm`]/[`Field::ms`], `ath9k_hw_wait` is [`HwExt::wait`].

/// A bit field of a register: mask and shift as Linux writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub mask: u32,
    pub shift: u32,
}

impl Field {
    /// `SM(v, f)`: value shifted into the field.
    #[must_use]
    pub const fn sm(self, value: u32) -> u32 {
        value.wrapping_shl(self.shift) & self.mask
    }

    /// `MS(v, f)`: the field taken out of a register value.
    #[must_use]
    pub const fn ms(self, reg: u32) -> u32 {
        (reg & self.mask) >> self.shift
    }
}

/// Access to the card. Implemented by the kernel over the MMIO window and by
/// the tests over a simulated register file.
pub trait Hw {
    fn read(&mut self, reg: u32) -> u32;
    fn write(&mut self, reg: u32, value: u32);
    /// Busy-wait (`udelay`).
    fn delay_us(&mut self, us: u32);
    /// A monotonic clock in microseconds (TSF restore after a cold reset,
    /// calibration time-outs).
    fn now_us(&mut self) -> u64;
    /// A line for the boot log (the kernel prefixes it with `ath9k`).
    fn log(&mut self, _line: core::fmt::Arguments<'_>) {}
}

/// `AH_TIME_QUANTUM`: polling step of [`HwExt::wait`], µs.
pub const AH_TIME_QUANTUM: u32 = 10;
/// `AH_WAIT_TIMEOUT`: the usual limit of a register wait, µs.
pub const AH_WAIT_TIMEOUT: u32 = 100_000;

/// Helpers over [`Hw`], identical to the Linux macros.
pub trait HwExt: Hw {
    /// `REG_RMW(reg, set, clr)`.
    fn rmw(&mut self, reg: u32, set: u32, clr: u32) {
        let value = self.read(reg);
        self.write(reg, (value & !clr) | set);
    }

    /// `REG_RMW_FIELD(reg, field, value)`.
    fn rmw_field(&mut self, reg: u32, field: Field, value: u32) {
        self.rmw(reg, field.sm(value), field.mask);
    }

    /// `REG_SET_BIT`.
    fn set_bit(&mut self, reg: u32, bits: u32) {
        let value = self.read(reg);
        self.write(reg, value | bits);
    }

    /// `REG_CLR_BIT`.
    fn clr_bit(&mut self, reg: u32, bits: u32) {
        let value = self.read(reg);
        self.write(reg, value & !bits);
    }

    /// `REG_READ_FIELD`.
    fn read_field(&mut self, reg: u32, field: Field) -> u32 {
        let value = self.read(reg);
        field.ms(value)
    }

    /// `ath9k_hw_wait`: poll until `reg & mask == value`, at most `timeout`
    /// µs in steps of [`AH_TIME_QUANTUM`].
    fn wait(&mut self, reg: u32, mask: u32, value: u32, timeout: u32) -> bool {
        for _ in 0..timeout / AH_TIME_QUANTUM {
            if self.read(reg) & mask == value {
                return true;
            }
            self.delay_us(AH_TIME_QUANTUM);
        }
        false
    }

    /// `ath9k_hw_analog_shift_rmw`: a field of an analog register; the serial
    /// shift register needs 100 µs after each write (`analog_shiftreg`).
    fn analog_shift_rmw(&mut self, reg: u32, field: Field, value: u32) {
        self.rmw(reg, field.sm(value), field.mask);
        self.delay_us(100);
    }

    /// `ath9k_hw_analog_shift_regwrite`.
    fn analog_shift_write(&mut self, reg: u32, value: u32) {
        self.write(reg, value);
        self.delay_us(100);
    }
}

impl<T: Hw + ?Sized> HwExt for T {}
