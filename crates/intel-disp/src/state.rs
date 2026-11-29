//! What the firmware has lit: transcoders, ports, planes (`i915_reg.h`).

/// `TRANS_DDI_FUNC_CTL` of the transcoder block at `base` (`0x60000`, …).
#[must_use]
pub const fn trans_ddi_func_ctl(base: usize) -> usize {
    base + 0x400
}

/// `TRANS_HTOTAL` / `TRANS_VTOTAL`: active size minus one in the low half.
#[must_use]
pub const fn trans_htotal(base: usize) -> usize {
    base
}

#[must_use]
pub const fn trans_vtotal(base: usize) -> usize {
    base + 0xC
}

/// `DDI_BUF_CTL(port)`.
#[must_use]
pub const fn ddi_buf_ctl(port: u8) -> usize {
    0x64000 + port as usize * 0x100
}

pub const DDI_BUF_ENABLE: u32 = 1 << 31;

/// `PLANE_CTL` / `PLANE_STRIDE` / `PLANE_SIZE` / `PLANE_SURF` of plane 1 on `pipe`.
#[must_use]
pub const fn plane_ctl(pipe: usize) -> usize {
    0x70180 + pipe * 0x1000
}

#[must_use]
pub const fn plane_stride(pipe: usize) -> usize {
    0x70188 + pipe * 0x1000
}

#[must_use]
pub const fn plane_size(pipe: usize) -> usize {
    0x70190 + pipe * 0x1000
}

#[must_use]
pub const fn plane_surf(pipe: usize) -> usize {
    0x7019C + pipe * 0x1000
}

pub const SDEISR: usize = 0xC4000;
pub const DE_PORT_ISR: usize = 0x44440;
pub const DE_HPD_ISR: usize = 0x44470;
pub const SFUSE_STRAP: usize = 0xC2014;

/// Signal on a lit transcoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Hdmi,
    Dvi,
    DpSst,
    DpMst,
    Other(u8),
}

impl Mode {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hdmi => "HDMI",
            Self::Dvi => "DVI",
            Self::DpSst => "DP",
            Self::DpMst => "DP MST",
            Self::Other(_) => "other",
        }
    }
}

/// A lit transcoder's `TRANS_DDI_FUNC_CTL`, decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lit {
    /// `enum port`; `None` on gen12+ when no port is selected (MST slave).
    pub port: Option<u8>,
    pub mode: Mode,
    pub bpc: u8,
    pub lanes: u8,
}

/// Decode `TRANS_DDI_FUNC_CTL`; `None` — the transcoder is off.
#[must_use]
pub const fn decode_ddi_func(display: u8, value: u32) -> Option<Lit> {
    if value & (1 << 31) == 0 {
        return None;
    }
    let port = if display >= 12 {
        let sel = (value >> 27) & 0xF;
        if sel == 0 { None } else { Some((sel - 1) as u8) }
    } else {
        Some(((value >> 28) & 0x7) as u8)
    };
    let mode = match (value >> 24) & 0x7 {
        0 => Mode::Hdmi,
        1 => Mode::Dvi,
        2 => Mode::DpSst,
        3 => Mode::DpMst,
        m => Mode::Other(m as u8),
    };
    let bpc = match (value >> 20) & 0x7 {
        0 => 8,
        1 => 10,
        2 => 6,
        3 => 12,
        _ => 0,
    };
    let lanes = (((value >> 1) & 0x7) + 1) as u8;
    Some(Lit { port, mode, bpc, lanes })
}

/// Active size from `TRANS_HTOTAL`/`TRANS_VTOTAL` (low halves, minus one).
#[must_use]
pub const fn active_size(htotal: u32, vtotal: u32) -> (u32, u32) {
    ((htotal & 0xFFFF) + 1, (vtotal & 0xFFFF) + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcoder_decoding() {
        // Gen9: port B, HDMI, 8 bpc, 4 lanes.
        let v = (1 << 31) | (1 << 28) | (0 << 24) | (3 << 1);
        assert_eq!(decode_ddi_func(9, v), Some(Lit { port: Some(1), mode: Mode::Hdmi, bpc: 8, lanes: 4 }));
        // Gen12: port TC1 (3) is select 4, DP SST, 10 bpc.
        let v = (1 << 31) | (4 << 27) | (2 << 24) | (1 << 20) | (1 << 1);
        assert_eq!(decode_ddi_func(12, v), Some(Lit { port: Some(3), mode: Mode::DpSst, bpc: 10, lanes: 2 }));
        assert_eq!(decode_ddi_func(12, (1 << 31) | (3 << 24)).unwrap().port, None);
        assert_eq!(decode_ddi_func(12, 0x0800_0000), None);
        assert_eq!(active_size(0x0897_077F, 0x0464_0437), (1920, 1080));
        assert_eq!(ddi_buf_ctl(3), 0x64300);
        assert_eq!(trans_ddi_func_ctl(0x6F000), 0x6F400);
        assert_eq!(plane_surf(1), 0x7119C);
    }
}
