//! OpRegion and the Video BIOS Table (`intel_opregion.c`, `intel_bios.c`,
//! `intel_vbt_defs.h`).

/// `ASLS`: PCI configuration register with the OpRegion's physical address.
pub const ASLS: usize = 0xFC;
/// Bytes of the OpRegion the driver maps.
pub const OPREGION_SIZE: usize = 0x2000;
const OPREGION_SIGNATURE: &[u8; 16] = b"IntelGraphicsMem";
const MBOX_ASLE: u32 = 1 << 2;
const MBOX_ASLE_EXT: u32 = 1 << 4;

/// VBT DVO port values (`DVO_PORT_*`).
pub mod dvo {
    pub const HDMIA: u8 = 0;
    pub const HDMIB: u8 = 1;
    pub const HDMIC: u8 = 2;
    pub const HDMID: u8 = 3;
    pub const LVDS: u8 = 4;
    pub const TV: u8 = 5;
    pub const CRT: u8 = 6;
    pub const DPB: u8 = 7;
    pub const DPC: u8 = 8;
    pub const DPD: u8 = 9;
    pub const DPA: u8 = 10;
    pub const DPE: u8 = 11;
    pub const HDMIE: u8 = 12;
    pub const DPF: u8 = 13;
    pub const HDMIF: u8 = 14;
    pub const DPG: u8 = 15;
    pub const HDMIG: u8 = 16;
    pub const DPH: u8 = 17;
    pub const HDMIH: u8 = 18;
    pub const DPI: u8 = 19;
    pub const HDMII: u8 = 20;
    pub const MIPIA: u8 = 21;
    pub const MIPIB: u8 = 22;
    pub const MIPIC: u8 = 23;
    pub const MIPID: u8 = 24;
}

/// `DEVICE_TYPE_*` bits of a child device.
pub mod device_type {
    pub const INTERNAL_CONNECTOR: u16 = 1 << 12;
    pub const NOT_HDMI_OUTPUT: u16 = 1 << 11;
    pub const MIPI_OUTPUT: u16 = 1 << 10;
    pub const LVDS_SIGNALING: u16 = 1 << 5;
    pub const TMDS_DVI_SIGNALING: u16 = 1 << 4;
    pub const DISPLAYPORT_OUTPUT: u16 = 1 << 2;
    pub const ANALOG_OUTPUT: u16 = 1 << 0;
    pub const HDMI: u16 = 0x60D2;
    pub const DP: u16 = 0x68C6;
    pub const DP_DUAL_MODE: u16 = 0x60D6;
    pub const EDP: u16 = 0x78C6;
}

/// Where the VBT is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VbtAt {
    /// Inside the OpRegion: offset and the most it can span.
    Mailbox { offset: usize, len: usize },
    /// Elsewhere in memory (`RVDA`/`RVDS`, OpRegion 2.0+): physical address
    /// and size.
    Physical { phys: u64, len: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No `IntelGraphicsMem` signature.
    NotOpRegion,
    /// No `$VBT` or the header is inconsistent.
    BadVbt,
    /// No `BIOS_DATA_BLOCK` or it does not fit.
    BadBdb,
    /// No general definitions block (2).
    NoChildren,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NotOpRegion => "no IntelGraphicsMem signature",
            Self::BadVbt => "no valid $VBT header",
            Self::BadBdb => "no valid BIOS_DATA_BLOCK",
            Self::NoChildren => "no general definitions block",
        })
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([*b.get(at)?, *b.get(at + 1)?, *b.get(at + 2)?, *b.get(at + 3)?]))
}

/// Where the OpRegion keeps its VBT; `opregion` — the mapped region,
/// `asls` — its physical address (the `RVDA` of OpRegion 2.1+ is relative).
pub fn locate(opregion: &[u8], asls: u64) -> Result<VbtAt, Error> {
    if opregion.len() < OPREGION_SIZE || &opregion[..16] != OPREGION_SIGNATURE {
        return Err(Error::NotOpRegion);
    }
    let minor = opregion[0x16];
    let major = opregion[0x17];
    let mboxes = u32_at(opregion, 0x58).unwrap_or(0);
    let rvda = u64::from(u32_at(opregion, 0x3BA).unwrap_or(0)) | (u64::from(u32_at(opregion, 0x3BE).unwrap_or(0)) << 32);
    let rvds = u32_at(opregion, 0x3C2).unwrap_or(0) as usize;
    if major >= 2 && mboxes & MBOX_ASLE != 0 && rvda != 0 && rvds != 0 {
        let phys = if major > 2 || minor >= 1 { asls.wrapping_add(rvda) } else { rvda };
        return Ok(VbtAt::Physical { phys, len: rvds });
    }
    let end = if mboxes & MBOX_ASLE_EXT != 0 { 0x1C00 } else { 0x2000 };
    Ok(VbtAt::Mailbox { offset: 0x400, len: end - 0x400 })
}

/// Output kind of a child device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Edp,
    Dp,
    /// DP++: DisplayPort that can also send HDMI through a passive adapter.
    DpDualMode,
    Hdmi,
    Dvi,
    Lvds,
    Dsi,
    Crt,
    Other,
}

impl Output {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Edp => "eDP",
            Self::Dp => "DP",
            Self::DpDualMode => "DP++",
            Self::Hdmi => "HDMI",
            Self::Dvi => "DVI",
            Self::Lvds => "LVDS",
            Self::Dsi => "DSI",
            Self::Crt => "VGA",
            Self::Other => "?",
        }
    }

    /// The EDID is read over DP AUX (otherwise over GMBUS).
    #[must_use]
    pub const fn uses_aux(self) -> bool {
        matches!(self, Self::Edp | Self::Dp | Self::DpDualMode)
    }

    /// The built-in panel.
    #[must_use]
    pub const fn internal(self) -> bool {
        matches!(self, Self::Edp | Self::Lvds | Self::Dsi)
    }
}

/// One `child_device_config` (the fields this driver needs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Child {
    pub handle: u16,
    pub device_type: u16,
    pub dvo_port: u8,
    pub ddc_pin: u8,
    pub aux_channel: u8,
    /// BDB 158+: byte 24 bits (HDMI, DP, TMDS support).
    pub hdmi_support: bool,
    pub dp_support: bool,
    /// BDB 195+: a Type-C port.
    pub usb_type_c: bool,
    /// BDB 209+: Thunderbolt.
    pub thunderbolt: bool,
}

impl Child {
    fn from_bytes(b: &[u8], version: u16) -> Self {
        let get = |at: usize| b.get(at).copied().unwrap_or(0);
        let byte24 = if version >= 158 { get(24) } else { 0 };
        let byte33 = get(33);
        Self {
            handle: u16_at(b, 0).unwrap_or(0),
            device_type: u16_at(b, 2).unwrap_or(0),
            dvo_port: get(16),
            ddc_pin: get(19),
            aux_channel: get(25),
            hdmi_support: byte24 & 1 != 0,
            dp_support: byte24 & 2 != 0,
            usb_type_c: version >= 195 && byte33 & 1 != 0,
            thunderbolt: version >= 209 && byte33 & 2 != 0,
        }
    }

    /// What kind of output it is (`intel_bios.c` reads the same bits).
    #[must_use]
    pub fn output(&self) -> Output {
        use device_type as t;
        let ty = self.device_type;
        if ty & t::MIPI_OUTPUT != 0 || matches!(self.dvo_port, dvo::MIPIA..=dvo::MIPID) {
            return Output::Dsi;
        }
        if ty & t::DISPLAYPORT_OUTPUT != 0 {
            if ty & t::INTERNAL_CONNECTOR != 0 {
                return Output::Edp;
            }
            return if ty & t::NOT_HDMI_OUTPUT == 0 { Output::DpDualMode } else { Output::Dp };
        }
        if ty & t::LVDS_SIGNALING != 0 || self.dvo_port == dvo::LVDS {
            return Output::Lvds;
        }
        if ty & t::TMDS_DVI_SIGNALING != 0 {
            return if ty & t::NOT_HDMI_OUTPUT == 0 { Output::Hdmi } else { Output::Dvi };
        }
        if ty & t::ANALOG_OUTPUT != 0 {
            return Output::Crt;
        }
        Output::Other
    }
}

/// Most child devices a board describes (Linux walks them all; boards have
/// up to 8).
pub const MAX_CHILDREN: usize = 12;

/// What the VBT says.
#[derive(Clone, Copy, Debug)]
pub struct Vbt {
    pub version: u16,
    pub children: [Child; MAX_CHILDREN],
    pub count: usize,
    /// `lfp_options.panel_type` (block 40), when present and valid.
    pub panel_type: Option<u8>,
}

impl Vbt {
    #[must_use]
    pub fn children(&self) -> &[Child] {
        &self.children[..self.count]
    }
}

/// Data of block `id` in the BDB (`find_raw_section`).
#[must_use]
pub fn block(bdb: &[u8], id: u8) -> Option<&[u8]> {
    let mut at = usize::from(u16_at(bdb, 0x12)?);
    let total = usize::from(u16_at(bdb, 0x14)?).min(bdb.len());
    while at + 3 < total {
        let this = bdb[at];
        let size = if this == 53 && bdb.get(at + 3).copied().unwrap_or(0) >= 3 {
            u32_at(bdb, at + 4)? as usize
        } else {
            usize::from(u16_at(bdb, at + 1)?)
        };
        at += 3;
        if at + size > total {
            return None;
        }
        if this == id {
            return Some(&bdb[at..at + size]);
        }
        at += size;
    }
    None
}

/// Parse a VBT (starting at `$VBT`).
pub fn parse(bytes: &[u8]) -> Result<Vbt, Error> {
    if bytes.len() < 0x30 || &bytes[..4] != b"$VBT" {
        return Err(Error::BadVbt);
    }
    let vbt_size = usize::from(u16_at(bytes, 0x18).ok_or(Error::BadVbt)?);
    let bdb_offset = u32_at(bytes, 0x1C).ok_or(Error::BadVbt)? as usize;
    if vbt_size > bytes.len() || bdb_offset + 0x16 > vbt_size {
        return Err(Error::BadVbt);
    }
    let bdb = &bytes[bdb_offset..vbt_size];
    if !bdb.starts_with(b"BIOS_DATA_BLOCK") {
        return Err(Error::BadBdb);
    }
    let version = u16_at(bdb, 0x10).ok_or(Error::BadBdb)?;
    let bdb_size = usize::from(u16_at(bdb, 0x14).ok_or(Error::BadBdb)?);
    if bdb_offset + bdb_size > vbt_size {
        return Err(Error::BadBdb);
    }
    let bdb = &bdb[..bdb_size];
    let general = block(bdb, 2).ok_or(Error::NoChildren)?;
    let child_size = usize::from(*general.get(4).ok_or(Error::NoChildren)?);
    let mut vbt = Vbt { version, children: [Child::default(); MAX_CHILDREN], count: 0, panel_type: None };
    if child_size > 0 && general.len() > 5 {
        for raw in general[5..].chunks_exact(child_size) {
            let child = Child::from_bytes(&raw[..child_size.min(40)], version);
            // Empty slots have no device type.
            if child.device_type == 0 {
                continue;
            }
            if vbt.count < MAX_CHILDREN {
                vbt.children[vbt.count] = child;
                vbt.count += 1;
            }
        }
    }
    vbt.panel_type = block(bdb, 40).and_then(|b| b.first().copied()).filter(|&p| p <= 0xF);
    Ok(vbt)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A VBT as a Kaby Lake laptop's firmware writes it: eDP on port A,
    /// HDMI on B (DDC pin 5), DP++ on C (AUX C), version 221, 39-byte children.
    pub(crate) fn sample() -> [u8; 512] {
        let mut b = [0u8; 512];
        b[..20].copy_from_slice(b"$VBT KABYLAKE      \0");
        b[0x16..0x18].copy_from_slice(&0x30u16.to_le_bytes());
        b[0x18..0x1A].copy_from_slice(&400u16.to_le_bytes());
        b[0x1C..0x20].copy_from_slice(&0x30u32.to_le_bytes());
        let bdb = 0x30;
        b[bdb..bdb + 16].copy_from_slice(b"BIOS_DATA_BLOCK ");
        b[bdb + 0x10..bdb + 0x12].copy_from_slice(&221u16.to_le_bytes());
        b[bdb + 0x12..bdb + 0x14].copy_from_slice(&0x16u16.to_le_bytes());
        let mut at = bdb + 0x16;
        // Block 1 (general features), 4 bytes of anything.
        b[at] = 1;
        b[at + 1..at + 3].copy_from_slice(&4u16.to_le_bytes());
        at += 3 + 4;
        // Block 2: 5-byte header + 4 children of 39 bytes (one empty).
        let size = 5 + 4 * 39;
        b[at] = 2;
        b[at + 1..at + 3].copy_from_slice(&(size as u16).to_le_bytes());
        at += 3;
        b[at + 4] = 39;
        let mut child = |n: usize, handle: u16, ty: u16, port: u8, ddc: u8, aux: u8, b24: u8| {
            let c = at + 5 + n * 39;
            b[c..c + 2].copy_from_slice(&handle.to_le_bytes());
            b[c + 2..c + 4].copy_from_slice(&ty.to_le_bytes());
            b[c + 16] = port;
            b[c + 19] = ddc;
            b[c + 24] = b24;
            b[c + 25] = aux;
        };
        child(0, 0x0008, device_type::EDP, dvo::DPA, 0, 0x40, 0b010);
        child(1, 0x0004, device_type::HDMI, dvo::HDMIB, 5, 0, 0b001);
        child(2, 0x0040, device_type::DP_DUAL_MODE, dvo::DPC, 4, 0x20, 0b011);
        at += size;
        // Block 40: panel type 3.
        b[at] = 40;
        b[at + 1..at + 3].copy_from_slice(&2u16.to_le_bytes());
        b[at + 3] = 3;
        at += 5;
        let bdb_size = (at - bdb) as u16;
        b[bdb + 0x14..bdb + 0x16].copy_from_slice(&bdb_size.to_le_bytes());
        b
    }

    #[test]
    fn parses_children() {
        let raw = sample();
        let vbt = parse(&raw).expect("valid");
        assert_eq!(vbt.version, 221);
        assert_eq!(vbt.count, 3);
        let c = vbt.children();
        assert_eq!(c[0].output(), Output::Edp);
        assert_eq!(c[0].aux_channel, 0x40);
        assert_eq!(c[1].output(), Output::Hdmi);
        assert_eq!(c[1].ddc_pin, 5);
        assert!(c[1].hdmi_support && !c[1].dp_support);
        assert_eq!(c[2].output(), Output::DpDualMode);
        assert!(c[2].output().uses_aux());
        assert_eq!(vbt.panel_type, Some(3));
    }

    #[test]
    fn rejects_broken() {
        let mut raw = sample();
        raw[0] = b'#';
        assert_eq!(parse(&raw).unwrap_err(), Error::BadVbt);
        let mut raw = sample();
        raw[0x30] = b'X';
        assert_eq!(parse(&raw).unwrap_err(), Error::BadBdb);
        let mut raw = sample();
        // A block that runs past the end: walking stops, no block 2.
        raw[0x30 + 0x16 + 1..0x30 + 0x16 + 3].copy_from_slice(&0xffffu16.to_le_bytes());
        assert_eq!(parse(&raw).unwrap_err(), Error::NoChildren);
        // Truncated buffer.
        assert_eq!(parse(&sample()[..100]).unwrap_err(), Error::BadVbt);
    }

    #[test]
    fn output_kinds() {
        let kind = |ty: u16, port: u8| Child { device_type: ty, dvo_port: port, ..Child::default() }.output();
        assert_eq!(kind(device_type::DP, dvo::DPB), Output::Dp);
        // EFP_DVI_D_DUAL has no NOT_HDMI bit: Linux treats it as HDMI-capable too.
        assert_eq!(kind(0x6152, dvo::HDMIC), Output::Hdmi);
        assert_eq!(kind(0x0810, dvo::HDMIC), Output::Dvi);
        assert_eq!(kind(0x1022, dvo::LVDS), Output::Lvds);
        assert_eq!(kind(0x6001, dvo::CRT), Output::Crt);
        assert_eq!(kind(0x0400, dvo::MIPIA), Output::Dsi);
        assert!(Output::Edp.internal() && !Output::Hdmi.internal());
    }

    #[test]
    fn opregion_locations() {
        let mut op = [0u8; OPREGION_SIZE];
        op[..16].copy_from_slice(OPREGION_SIGNATURE);
        assert_eq!(locate(&op, 0x8000_0000), Ok(VbtAt::Mailbox { offset: 0x400, len: 0x1C00 }));
        op[0x58] = (MBOX_ASLE_EXT | MBOX_ASLE) as u8;
        assert_eq!(locate(&op, 0x8000_0000), Ok(VbtAt::Mailbox { offset: 0x400, len: 0x1800 }));
        // OpRegion 2.1 with RVDA: relative to the region.
        op[0x17] = 2;
        op[0x16] = 1;
        op[0x3BA..0x3BE].copy_from_slice(&0x2000u32.to_le_bytes());
        op[0x3C2..0x3C6].copy_from_slice(&0x2400u32.to_le_bytes());
        assert_eq!(locate(&op, 0x8000_0000), Ok(VbtAt::Physical { phys: 0x8000_2000, len: 0x2400 }));
        // OpRegion 2.0: physical.
        op[0x16] = 0;
        assert_eq!(locate(&op, 0x8000_0000), Ok(VbtAt::Physical { phys: 0x2000, len: 0x2400 }));
        op[0] = 0;
        assert_eq!(locate(&op, 0), Err(Error::NotOpRegion));
    }
}
