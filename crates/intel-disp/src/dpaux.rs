//! DisplayPort AUX channel, Gen9 … display 13 (`intel_dp_aux*.{c,h}`,
//! `drm_dp.h`): native DPCD access and I²C-over-AUX (EDID).

/// `DP_AUX_CH_CTL(ch)`; data registers follow (five words, 20 bytes).
#[must_use]
pub const fn ctl(ch: u8) -> usize {
    0x64010 + ch as usize * 0x100
}

#[must_use]
pub const fn data(ch: u8, word: usize) -> usize {
    0x64014 + ch as usize * 0x100 + word * 4
}

pub const SEND_BUSY: u32 = 1 << 31;
pub const DONE: u32 = 1 << 30;
pub const TIME_OUT_ERROR: u32 = 1 << 28;
pub const RECEIVE_ERROR: u32 = 1 << 25;

/// `skl_get_aux_send_ctl` for a message of `size` bytes: busy, clear the
/// status bits, longest timeout, 18 FW sync / 32 sync pulses.
#[must_use]
pub const fn send_ctl(size: usize) -> u32 {
    0xFE00_023F | ((size as u32 & 0x1F) << 20)
}

/// Bytes received, from a finished `CTL` value.
#[must_use]
pub const fn received(status: u32) -> usize {
    ((status >> 20) & 0x1F) as usize
}

pub const I2C_WRITE: u8 = 0x0;
pub const I2C_READ: u8 = 0x1;
/// «Middle of transaction»: keep the I²C bus between AUX messages.
pub const I2C_MOT: u8 = 0x4;
pub const NATIVE_WRITE: u8 = 0x8;
pub const NATIVE_READ: u8 = 0x9;

/// Most data bytes in one AUX message.
pub const MAX_PAYLOAD: usize = 16;

/// A request: header (and data, for writes) — `(bytes, length)`.
#[must_use]
pub fn request(req: u8, addr: u32, size: usize, payload: &[u8]) -> ([u8; 20], usize) {
    let mut out = [0u8; 20];
    out[0] = (req << 4) | ((addr >> 16) & 0xF) as u8;
    out[1] = (addr >> 8) as u8;
    out[2] = addr as u8;
    if size == 0 {
        // Address-only I²C transaction.
        return (out, 3);
    }
    out[3] = (size - 1) as u8;
    let is_write = req & 0x1 == 0 && req != NATIVE_READ;
    let mut len = 4;
    if is_write {
        let n = payload.len().min(size).min(MAX_PAYLOAD);
        out[4..4 + n].copy_from_slice(&payload[..n]);
        len += n;
    }
    (out, len)
}

/// Pack message bytes into the five data words, big-endian.
#[must_use]
pub fn pack(bytes: &[u8]) -> [u32; 5] {
    let mut words = [0u32; 5];
    for (i, &b) in bytes.iter().take(20).enumerate() {
        words[i / 4] |= u32::from(b) << ((3 - i % 4) * 8);
    }
    words
}

/// Unpack `n` received bytes.
pub fn unpack(words: &[u32; 5], out: &mut [u8]) {
    for (i, byte) in out.iter_mut().take(20).enumerate() {
        *byte = (words[i / 4] >> ((3 - i % 4) * 8)) as u8;
    }
}

/// Reply of the sink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Ack,
    Nack,
    Defer,
}

/// Reply to a native request (first received byte).
#[must_use]
pub const fn native_reply(first: u8) -> Reply {
    match (first >> 4) & 0x3 {
        0 => Reply::Ack,
        2 => Reply::Defer,
        _ => Reply::Nack,
    }
}

/// Reply to an I²C-over-AUX request: the AUX level must ACK, then the I²C one.
#[must_use]
pub const fn i2c_reply(first: u8) -> Reply {
    match native_reply(first) {
        Reply::Ack => match (first >> 4) & 0xC {
            0 => Reply::Ack,
            8 => Reply::Defer,
            _ => Reply::Nack,
        },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers() {
        assert_eq!(ctl(0), 0x64010);
        assert_eq!(ctl(3), 0x64310);
        assert_eq!(data(1, 4), 0x64124);
        assert_eq!(send_ctl(4), 0xFE40_023F);
        assert_eq!(received(0x4110_0000), 17);
    }

    #[test]
    fn requests() {
        // DPCD read of 15 bytes at 0: header only.
        let (r, n) = request(NATIVE_READ, 0, 15, &[]);
        assert_eq!(&r[..n], &[0x90, 0, 0, 14]);
        // EDID: set the offset (I²C write with MOT), then read 16.
        let (r, n) = request(I2C_WRITE | I2C_MOT, 0x50, 1, &[0]);
        assert_eq!(&r[..n], &[0x40, 0x00, 0x50, 0x00, 0x00]);
        let (r, n) = request(I2C_READ | I2C_MOT, 0x50, 16, &[]);
        assert_eq!(&r[..n], &[0x50, 0x00, 0x50, 0x0F]);
        // Address-only stop.
        let (r, n) = request(I2C_READ, 0x50, 0, &[]);
        assert_eq!(&r[..n], &[0x10, 0x00, 0x50]);
        // 20-bit DPCD address.
        let (r, _) = request(NATIVE_READ, 0x2_0006, 1, &[]);
        assert_eq!(&r[..3], &[0x92, 0x00, 0x06]);
    }

    #[test]
    fn packing() {
        let words = pack(&[0x90, 0, 0, 14, 0xAA]);
        assert_eq!(words[0], 0x9000_000E);
        assert_eq!(words[1], 0xAA00_0000);
        let mut out = [0u8; 5];
        unpack(&words, &mut out);
        assert_eq!(out, [0x90, 0, 0, 14, 0xAA]);
    }

    #[test]
    fn replies() {
        assert_eq!(native_reply(0x00), Reply::Ack);
        assert_eq!(native_reply(0x10), Reply::Nack);
        assert_eq!(native_reply(0x20), Reply::Defer);
        assert_eq!(i2c_reply(0x00), Reply::Ack);
        assert_eq!(i2c_reply(0x40), Reply::Nack);
        assert_eq!(i2c_reply(0x80), Reply::Defer);
        assert_eq!(i2c_reply(0x20), Reply::Defer);
    }
}
