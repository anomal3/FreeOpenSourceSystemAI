//! The `.ucode` file: a header and a list of TLVs (Linux `fw/file.h`,
//! `iwl-drv.c` `iwl_parse_tlv_firmware`).
//!
//! ```text
//!   u32 0, u32 magic "IWL\n", 64 bytes of text, u32 version, u32 build,
//!   u64 ignored, then TLVs: u32 type, u32 length, data padded to 4 bytes
//! ```
//!
//! What matters to the driver: the code sections of the runtime image
//! (`SEC_RT`) and of the INIT image (`SEC_INIT`, 7000/8000 only), each a load
//! address and bytes; the separators between the two CPUs and before the
//! paging sections; the capability and API bits; the versions of every
//! command (`CMD_VERSIONS`), which decide the layout the firmware expects; the
//! image loader of the AX210 family (`IML`); paging size, default
//! calibration, PHY SKU.

use alloc::vec::Vec;

/// `IWL_TLV_UCODE_MAGIC`.
pub const MAGIC: u32 = 0x0A4C_5749;

/// Load address of the section that separates CPU1 from CPU2 (LMAC from UMAC).
pub const CPU1_CPU2_SEPARATOR: u32 = 0xFFFF_CCCC;
/// Load address of the section that separates code from paging sections.
pub const PAGING_SEPARATOR: u32 = 0xAAAA_BBBB;

pub mod tlv {
    pub const PROBE_MAX_LEN: u32 = 6;
    pub const FLAGS: u32 = 18;
    pub const SEC_RT: u32 = 19;
    pub const SEC_INIT: u32 = 20;
    pub const SEC_WOWLAN: u32 = 21;
    pub const DEF_CALIB: u32 = 22;
    pub const PHY_SKU: u32 = 23;
    pub const SECURE_SEC_RT: u32 = 24;
    pub const SECURE_SEC_INIT: u32 = 25;
    pub const NUM_OF_CPU: u32 = 27;
    pub const API_CHANGES_SET: u32 = 29;
    pub const ENABLED_CAPABILITIES: u32 = 30;
    pub const N_SCAN_CHANNELS: u32 = 31;
    pub const PAGING: u32 = 32;
    pub const FW_VERSION: u32 = 36;
    pub const CMD_VERSIONS: u32 = 48;
    pub const IML: u32 = 52;
    pub const UMAC_DEBUG_ADDRS: u32 = 54;
    pub const LMAC_DEBUG_ADDRS: u32 = 55;
    pub const PNVM_VERSION: u32 = 62;
    pub const PNVM_SKU: u32 = 64;
    pub const FW_NUM_STATIONS: u32 = 0x100;
}

/// Capability bits (`IWL_UCODE_TLV_CAPA_*`) the driver looks at.
pub mod capa {
    pub const LAR_SUPPORT: u32 = 1;
    pub const UMAC_SCAN: u32 = 2;
    pub const DQA_SUPPORT: u32 = 12;
    pub const LAR_MULTI_MCC: u32 = 29;
    pub const SOC_LATENCY_SUPPORT: u32 = 37;
    pub const CDB_SUPPORT: u32 = 40;
    pub const ULTRA_HB_CHANNELS: u32 = 48;
    pub const SET_LTR_GEN2: u32 = 50;
    pub const SESSION_PROT_CMD: u32 = 54;
    pub const MLD_API_SUPPORT: u32 = 110;
}

/// API bits (`IWL_UCODE_TLV_API_*`).
pub mod api {
    pub const NEW_VERSION: u32 = 20;
    pub const STA_TYPE: u32 = 30;
    pub const ADAPTIVE_DWELL: u32 = 32;
    pub const NEW_RX_STATS: u32 = 35;
    pub const ADAPTIVE_DWELL_V2: u32 = 42;
    pub const SCAN_EXT_CHAN_VER: u32 = 58;
}

/// One code section: where it goes in the device and what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Section<'a> {
    pub offset: u32,
    pub data: &'a [u8],
}

impl Section<'_> {
    #[must_use]
    pub const fn is_separator(&self) -> bool {
        self.offset == CPU1_CPU2_SEPARATOR || self.offset == PAGING_SEPARATOR
    }
}

/// Command version entry (`iwl_fw_cmd_version`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmdVersion {
    pub group: u8,
    pub cmd: u8,
    pub cmd_ver: u8,
    pub notif_ver: u8,
}

/// Default calibration triggers for one image (`iwl_tlv_calib_data`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Calib {
    pub flow_trigger: u32,
    pub event_trigger: u32,
}

/// Image types in the default-calibration TLV.
pub const UCODE_REGULAR: u32 = 0;
pub const UCODE_INIT: u32 = 1;

/// What is wrong with a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FwError {
    TooShort,
    BadMagic(u32),
    /// A TLV runs past the end of the file (its type).
    Truncated(u32),
    /// A section TLV shorter than its load address.
    BadSection(u32),
    /// No runtime image in the file.
    NoRuntime,
}

impl core::fmt::Display for FwError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooShort => f.write_str("file too short for a firmware header"),
            Self::BadMagic(m) => write!(f, "not an iwlwifi TLV firmware (magic {m:#010x})"),
            Self::Truncated(t) => write!(f, "TLV {t} runs past the end of the file"),
            Self::BadSection(t) => write!(f, "section TLV {t} has no load address"),
            Self::NoRuntime => f.write_str("the file has no runtime image"),
        }
    }
}

/// A parsed firmware file. Borrows the file bytes.
#[derive(Debug, Default)]
pub struct Image<'a> {
    /// Text of the header (`release/core74::3cda2a2c`).
    pub human: &'a str,
    /// Header version word (`major.minor` packed); the API is its top byte in
    /// old files and `FW_VERSION` in new ones.
    pub ver: u32,
    pub build: u32,
    pub runtime: Vec<Section<'a>>,
    pub init: Vec<Section<'a>>,
    pub api: [u32; 8],
    pub capa: [u32; 8],
    pub cmd_versions: Vec<CmdVersion>,
    pub n_scan_channels: u32,
    pub phy_sku: u32,
    pub num_cpus: u32,
    pub paging_mem_size: u32,
    pub probe_max_len: u32,
    pub flags: u32,
    pub calib: [Calib; 2],
    /// `FW_VERSION`: major, minor, local.
    pub fw_version: Option<(u32, u32, u32)>,
    /// Image loader of the AX210 family.
    pub iml: Option<&'a [u8]>,
    /// Stations the firmware keeps (`FW_NUM_STATIONS`), 16 when absent.
    pub num_stations: u32,
    /// UMAC/LMAC error table pointers, if the file names them.
    pub umac_error_table: Option<u32>,
    pub lmac_error_table: Option<u32>,
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Parse a `.ucode` file.
pub fn parse(file: &[u8]) -> Result<Image<'_>, FwError> {
    if file.len() < 88 {
        return Err(FwError::TooShort);
    }
    let zero = u32_at(file, 0).unwrap_or(1);
    let magic = u32_at(file, 4).unwrap_or(0);
    if zero != 0 || magic != MAGIC {
        return Err(FwError::BadMagic(magic));
    }
    let text = &file[8..72];
    let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    let mut image = Image {
        human: core::str::from_utf8(&text[..end]).unwrap_or("?"),
        ver: u32_at(file, 72).unwrap_or(0),
        build: u32_at(file, 76).unwrap_or(0),
        num_stations: 16,
        num_cpus: 1,
        ..Image::default()
    };
    for (kind, data) in tlvs(&file[88..]) {
        let data = data.map_err(|()| FwError::Truncated(kind))?;
        match kind {
            tlv::SEC_RT | tlv::SECURE_SEC_RT | tlv::SEC_INIT | tlv::SECURE_SEC_INIT => {
                let offset = u32_at(data, 0).ok_or(FwError::BadSection(kind))?;
                let section = Section { offset, data: &data[4..] };
                if matches!(kind, tlv::SEC_RT | tlv::SECURE_SEC_RT) {
                    image.runtime.push(section);
                } else {
                    image.init.push(section);
                }
            }
            tlv::API_CHANGES_SET | tlv::ENABLED_CAPABILITIES => {
                if let (Some(index), Some(bits)) = (u32_at(data, 0), u32_at(data, 4)) {
                    let table = if kind == tlv::API_CHANGES_SET { &mut image.api } else { &mut image.capa };
                    if let Some(slot) = table.get_mut(index as usize) {
                        *slot = bits;
                    }
                }
            }
            tlv::CMD_VERSIONS => {
                for entry in data.chunks_exact(4) {
                    image.cmd_versions.push(CmdVersion { cmd: entry[0], group: entry[1], cmd_ver: entry[2], notif_ver: entry[3] });
                }
            }
            tlv::DEF_CALIB => {
                if let (Some(kind), Some(flow), Some(event)) = (u32_at(data, 0), u32_at(data, 4), u32_at(data, 8)) {
                    if let Some(slot) = image.calib.get_mut(kind as usize) {
                        *slot = Calib { flow_trigger: flow, event_trigger: event };
                    }
                }
            }
            tlv::N_SCAN_CHANNELS => image.n_scan_channels = u32_at(data, 0).unwrap_or(0),
            tlv::PHY_SKU => image.phy_sku = u32_at(data, 0).unwrap_or(0),
            tlv::NUM_OF_CPU => image.num_cpus = u32_at(data, 0).unwrap_or(1),
            tlv::PAGING => image.paging_mem_size = u32_at(data, 0).unwrap_or(0),
            tlv::PROBE_MAX_LEN => image.probe_max_len = u32_at(data, 0).unwrap_or(0),
            tlv::FLAGS => image.flags = u32_at(data, 0).unwrap_or(0),
            tlv::FW_VERSION => {
                if let (Some(a), Some(b), Some(c)) = (u32_at(data, 0), u32_at(data, 4), u32_at(data, 8)) {
                    image.fw_version = Some((a, b, c));
                }
            }
            tlv::IML => image.iml = Some(data),
            tlv::FW_NUM_STATIONS => image.num_stations = u32_at(data, 0).unwrap_or(16),
            tlv::UMAC_DEBUG_ADDRS => image.umac_error_table = u32_at(data, 4),
            tlv::LMAC_DEBUG_ADDRS => image.lmac_error_table = u32_at(data, 12),
            _ => {}
        }
    }
    if image.runtime.is_empty() {
        return Err(FwError::NoRuntime);
    }
    Ok(image)
}

/// Iterate TLVs: type and data (or `Err` when the data runs past the end).
pub fn tlvs(mut rest: &[u8]) -> impl Iterator<Item = (u32, Result<&[u8], ()>)> {
    core::iter::from_fn(move || {
        if rest.len() < 8 {
            return None;
        }
        let kind = u32_at(rest, 0)?;
        let len = u32_at(rest, 4)? as usize;
        let body = &rest[8..];
        if len > body.len() {
            rest = &[];
            return Some((kind, Err(())));
        }
        let data = &body[..len];
        let padded = (len + 3) & !3;
        rest = body.get(padded..).unwrap_or(&[]);
        Some((kind, Ok(data)))
    })
}

impl<'a> Image<'a> {
    /// A capability bit.
    #[must_use]
    pub fn has_capa(&self, bit: u32) -> bool {
        self.capa.get((bit / 32) as usize).is_some_and(|w| w & (1 << (bit % 32)) != 0)
    }

    /// An API bit.
    #[must_use]
    pub fn has_api(&self, bit: u32) -> bool {
        self.api.get((bit / 32) as usize).is_some_and(|w| w & (1 << (bit % 32)) != 0)
    }

    /// Version of a command (`iwl_fw_lookup_cmd_ver`); `default` when the file
    /// does not list it.
    #[must_use]
    pub fn cmd_version(&self, group: u8, cmd: u8, default: u8) -> u8 {
        // Group 0 and 1 (long) are the same commands.
        self.cmd_versions
            .iter()
            .find(|v| v.cmd == cmd && (v.group == group || (group <= 1 && v.group <= 1)))
            .map_or(default, |v| v.cmd_ver)
    }

    /// Version of a notification (`iwl_fw_lookup_notif_ver`).
    #[must_use]
    pub fn notif_version(&self, group: u8, cmd: u8, default: u8) -> u8 {
        self.cmd_versions
            .iter()
            .find(|v| v.cmd == cmd && (v.group == group || (group <= 1 && v.group <= 1)))
            .map_or(default, |v| v.notif_ver)
    }

    /// API version: `FW_VERSION` major for new files, else the top byte of the
    /// header version (`IWL_UCODE_API`).
    #[must_use]
    pub fn api_version(&self) -> u32 {
        self.fw_version.map_or((self.ver >> 8) & 0xFF, |(major, _, _)| major)
    }

    /// Runtime sections split as the gen2 context info wants them: LMAC
    /// (before the CPU separator), UMAC (before the paging separator) and the
    /// paging sections (`iwl_pcie_init_fw_sec`).
    #[must_use]
    pub fn split(&self) -> (&[Section<'a>], &[Section<'a>], &[Section<'a>]) {
        split_sections(&self.runtime)
    }

    /// The image the gen1 transport loads, as Linux picks it: INIT for a
    /// 7000/8000 calibration pass, else the runtime image.
    #[must_use]
    pub fn sections(&self, init: bool) -> &[Section<'a>] {
        if init && !self.init.is_empty() { &self.init } else { &self.runtime }
    }

    /// True for the 9000 and later "unified" images (no INIT image).
    #[must_use]
    pub fn unified(&self) -> bool {
        self.init.is_empty()
    }
}

/// Split a section list at its separators: before the first separator, between
/// it and the next, after that.
#[must_use]
pub fn split_sections<'s, 'a>(all: &'s [Section<'a>]) -> (&'s [Section<'a>], &'s [Section<'a>], &'s [Section<'a>]) {
    let first = all.iter().position(Section::is_separator).unwrap_or(all.len());
    let lmac = &all[..first];
    let rest = all.get(first + 1..).unwrap_or(&[]);
    let second = rest.iter().position(Section::is_separator).unwrap_or(rest.len());
    let umac = &rest[..second];
    let paging = rest.get(second + 1..).unwrap_or(&[]);
    (lmac, umac, paging)
}

/// Gen1 order of loading: CPU1 sections, then CPU2 sections, each list
/// ending at a separator (`iwl_pcie_load_cpu_sections[_8000]`).
#[must_use]
pub fn gen1_cpus<'s, 'a>(all: &'s [Section<'a>]) -> (&'s [Section<'a>], &'s [Section<'a>]) {
    let (cpu1, cpu2, _) = split_sections(all);
    (cpu1, cpu2)
}

// ---------------------------------------------------------------------------
// PNVM (AX210 family)
// ---------------------------------------------------------------------------

/// The PNVM data for one SKU: its sections in file order.
#[derive(Debug, Default)]
pub struct Pnvm<'a> {
    pub version: u32,
    pub chunks: Vec<&'a [u8]>,
}

/// Find the PNVM block for `sku` (the three words of the alive
/// notification): `PNVM_SKU` TLVs start a block, `SEC_RT` TLVs inside it are
/// its payloads (`iwl_pnvm_parse`). The file has no header — TLVs from byte 0.
#[must_use]
pub fn pnvm_for_sku(file: &[u8], sku: [u32; 3]) -> Option<Pnvm<'_>> {
    let mut found: Option<Pnvm<'_>> = None;
    let mut in_block = false;
    for (kind, data) in tlvs(file) {
        let data = data.ok()?;
        match kind {
            tlv::PNVM_SKU => {
                if found.is_some() {
                    break;
                }
                let s = [u32_at(data, 0)?, u32_at(data, 4)?, u32_at(data, 8)?];
                in_block = s == sku;
                if in_block {
                    found = Some(Pnvm::default());
                }
            }
            tlv::PNVM_VERSION if in_block => {
                if let Some(block) = found.as_mut() {
                    block.version = u32_at(data, 0).unwrap_or(0);
                }
            }
            tlv::SEC_RT if in_block => {
                // The payload is after a 4-byte address field, as code sections.
                if let Some(block) = found.as_mut() {
                    block.chunks.push(data.get(4..).unwrap_or(&[]));
                }
            }
            _ => {}
        }
    }
    found.filter(|block| !block.chunks.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small synthetic file in the real layout.
    fn sample() -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&0u32.to_le_bytes());
        f.extend_from_slice(&MAGIC.to_le_bytes());
        let mut text = [0u8; 64];
        text[..13].copy_from_slice(b"release/test1");
        f.extend_from_slice(&text);
        f.extend_from_slice(&0x4d00_0000u32.to_le_bytes());
        f.extend_from_slice(&7u32.to_le_bytes());
        f.extend_from_slice(&0u64.to_le_bytes());
        let mut push = |kind: u32, data: &[u8]| {
            f.extend_from_slice(&kind.to_le_bytes());
            f.extend_from_slice(&(data.len() as u32).to_le_bytes());
            f.extend_from_slice(data);
            while f.len() % 4 != 0 {
                f.push(0);
            }
        };
        let sec = |addr: u32, bytes: &[u8]| {
            let mut v = addr.to_le_bytes().to_vec();
            v.extend_from_slice(bytes);
            v
        };
        push(tlv::SEC_RT, &sec(0x0040_0000, &[1, 2, 3]));
        push(tlv::SEC_RT, &sec(0x0080_0000, &[4; 8]));
        push(tlv::SEC_RT, &sec(CPU1_CPU2_SEPARATOR, &[0; 4]));
        push(tlv::SEC_RT, &sec(0x8040_0000, &[5; 5]));
        push(tlv::SEC_RT, &sec(PAGING_SEPARATOR, &[0; 4]));
        push(tlv::SEC_RT, &sec(0, &[6; 16]));
        push(tlv::SEC_RT, &sec(0x0100_0000, &[7; 32]));
        // capa index 3, bit 14 (MLD, 110) and index 0 bit 2 (UMAC scan)
        push(tlv::ENABLED_CAPABILITIES, &[3, 0, 0, 0, 0x00, 0x40, 0, 0]);
        push(tlv::ENABLED_CAPABILITIES, &[0, 0, 0, 0, 0x04, 0, 0, 0]);
        // cmd 0x0d group 1 v15; cmd 0x01 group 0 notif 6
        push(tlv::CMD_VERSIONS, &[0x0d, 1, 15, 0, 0x01, 0, 99, 6]);
        push(tlv::FW_VERSION, &[77, 0, 0, 0, 0x2c, 0x2a, 0xda, 0x3c, 0, 0, 0, 0]);
        push(tlv::PAGING, &585_728u32.to_le_bytes());
        push(tlv::DEF_CALIB, &[0, 0, 0, 0, 0xd3, 0x01, 0x16, 0x5f, 0x8b, 0x95, 0x06, 0x5b]);
        push(tlv::IML, &[9; 10]);
        f
    }

    #[test]
    fn parses_header_sections_and_bits() {
        let file = sample();
        let image = parse(&file).unwrap();
        assert_eq!(image.human, "release/test1");
        assert_eq!(image.runtime.len(), 7);
        let (lmac, umac, paging) = image.split();
        assert_eq!(lmac.len(), 2);
        assert_eq!(lmac[0], Section { offset: 0x40_0000, data: &[1, 2, 3] });
        assert_eq!(umac.len(), 1);
        assert_eq!(umac[0].offset, 0x8040_0000);
        assert_eq!(paging.len(), 2);
        assert_eq!(paging[1].data.len(), 32);
        assert!(image.has_capa(capa::MLD_API_SUPPORT) && image.has_capa(capa::UMAC_SCAN));
        assert!(!image.has_capa(capa::LAR_SUPPORT));
        assert_eq!(image.cmd_version(1, 0x0d, 0), 15);
        assert_eq!(image.cmd_version(0, 0x0d, 0), 15);
        assert_eq!(image.notif_version(0, 0x01, 0), 6);
        assert_eq!(image.cmd_version(5, 0x17, 0), 0);
        assert_eq!(image.api_version(), 77);
        assert_eq!(image.paging_mem_size, 585_728);
        assert_eq!(image.calib[0], Calib { flow_trigger: 0x5f16_01d3, event_trigger: 0x5b06_958b });
        assert_eq!(image.iml.unwrap().len(), 10);
        assert!(image.unified());
    }

    #[test]
    fn rejects_bad_files() {
        let mut file = sample();
        file[4] = 0;
        assert!(matches!(parse(&file), Err(FwError::BadMagic(_))));
        let mut file = sample();
        let len = file.len();
        file.truncate(len - 3);
        assert!(matches!(parse(&file), Err(FwError::Truncated(tlv::IML))));
        assert_eq!(parse(&[0; 10]).unwrap_err(), FwError::TooShort);
    }

    #[test]
    fn gen1_split_without_paging() {
        let a = [
            Section { offset: 1, data: &[] },
            Section { offset: CPU1_CPU2_SEPARATOR, data: &[] },
            Section { offset: 2, data: &[] },
            Section { offset: 3, data: &[] },
        ];
        let (cpu1, cpu2) = gen1_cpus(&a);
        assert_eq!((cpu1.len(), cpu2.len()), (1, 2));
        let (l, u, p) = split_sections(&a[..1]);
        assert_eq!((l.len(), u.len(), p.len()), (1, 0, 0));
    }

    /// The pinned files themselves, when `cargo xtask iwlwifi` (or an image
    /// build) has cached them in `build/firmware/`: every image parses, has
    /// the API the list says, and the gen2 ones fit the context info and
    /// speak the command versions the builders in `cmd`/`scan` write.
    /// Not a check: prints what the 9000 image says about itself
    /// (`cargo test -p iwlwifi dump_9000 -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn dump_9000() {
        extern crate std;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/firmware")
            .join(alloc::format!("iwlwifi-{}", crate::ids::LINUX_FIRMWARE_TAG));
        let bytes = std::fs::read(dir.join("iwlwifi-9000-pu-b0-jf-b0-46.ucode")).unwrap();
        let image = parse(&bytes).unwrap();
        std::println!("human {} ver {:#x} api {:?} capa {:?} flags {:#x}", image.human, image.ver, image.api, image.capa, image.flags);
        std::println!("fw_version {:?} cpus {} paging {} scan_ch {} sku {:#x} stations {}", image.fw_version, image.num_cpus, image.paging_mem_size, image.n_scan_channels, image.phy_sku, image.num_stations);
        for s in &image.runtime {
            std::println!("rt section off {:#x} len {}", s.offset, s.data.len());
        }
        for s in &image.init {
            std::println!("init section off {:#x} len {}", s.offset, s.data.len());
        }
        for v in &image.cmd_versions {
            std::println!("cmd group {:#x} cmd {:#x} ver {} notif {}", v.group, v.cmd, v.cmd_ver, v.notif_ver);
        }
        std::println!("umac err {:?} lmac err {:?} calib {:?}", image.umac_error_table, image.lmac_error_table, image.calib);
    }

    #[test]
    fn pinned_files_parse_when_cached() {
        extern crate std;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/firmware")
            .join(alloc::format!("iwlwifi-{}", crate::ids::LINUX_FIRMWARE_TAG));
        for file in crate::ids::FIRMWARE {
            let Ok(bytes) = std::fs::read(dir.join(file.name)) else { continue };
            let image = parse(&bytes).unwrap();
            assert_eq!(image.api_version(), file.api, "{}", file.name);
            if file.api < 77 {
                continue;
            }
            let (lmac, umac, paging) = image.split();
            assert!(!lmac.is_empty() && !umac.is_empty() && !paging.is_empty(), "{}", file.name);
            assert!(lmac.len().max(umac.len()).max(paging.len()) <= crate::ctxt::MAX_DRAM_ENTRY);
            assert_eq!(image.cmd_version(1, crate::cmd::SCAN_REQ_UMAC, 0), 15, "{}", file.name);
            assert_eq!(image.cmd_version(1, crate::cmd::ADD_STA, 0), 12);
            assert_eq!(image.cmd_version(1, crate::cmd::MAC_CONTEXT_CMD, 0), 5);
            assert_eq!(image.cmd_version(1, crate::cmd::PHY_CONTEXT_CMD, 0), 4);
            assert_eq!(image.cmd_version(1, crate::cmd::BINDING_CONTEXT_CMD, 0), 2);
            assert_eq!(image.cmd_version(1, crate::cmd::ADD_STA_KEY, 0), 3);
            assert_eq!(image.cmd_version(1, crate::cmd::SCAN_CFG_CMD, 0), 5);
            assert_eq!(image.cmd_version(5, crate::cmd::SCD_QUEUE_CONFIG_CMD, 0), 3);
            let ax210 = file.prefix.starts_with("ty") || file.prefix.starts_with("so");
            assert_eq!(image.cmd_version(1, crate::cmd::TX_CMD, 0), if ax210 { 10 } else { 9 });
            assert_eq!(image.iml.is_some(), ax210, "{}", file.name);
            assert!(image.has_capa(capa::SESSION_PROT_CMD) && image.has_capa(capa::UMAC_SCAN) && image.has_capa(capa::LAR_SUPPORT));
        }
        for file in crate::ids::PNVM {
            let Ok(bytes) = std::fs::read(dir.join(file.name)) else { continue };
            let skus = tlvs(&bytes).filter(|(kind, data)| *kind == tlv::PNVM_SKU && data.is_ok()).count();
            assert!(skus > 0, "{}", file.name);
            assert!(tlvs(&bytes).all(|(_, data)| data.is_ok()));
        }
    }

    #[test]
    fn pnvm_block_by_sku() {
        let mut f = Vec::new();
        let mut push = |kind: u32, data: &[u8]| {
            f.extend_from_slice(&kind.to_le_bytes());
            f.extend_from_slice(&(data.len() as u32).to_le_bytes());
            f.extend_from_slice(data);
            while f.len() % 4 != 0 {
                f.push(0);
            }
        };
        let sku = |a: u32, b: u32, c: u32| {
            let mut v = a.to_le_bytes().to_vec();
            v.extend_from_slice(&b.to_le_bytes());
            v.extend_from_slice(&c.to_le_bytes());
            v
        };
        push(tlv::PNVM_SKU, &sku(1, 2, 3));
        push(tlv::SEC_RT, &[0, 0, 0, 0, 0xAA]);
        push(tlv::PNVM_SKU, &sku(0x0300_0000, 0x0010_0010, 0));
        push(tlv::PNVM_VERSION, &5u32.to_le_bytes());
        push(tlv::SEC_RT, &[0, 0, 0, 0, 1, 2]);
        push(tlv::SEC_RT, &[0, 0, 0, 0, 3]);
        push(tlv::PNVM_SKU, &sku(9, 9, 9));
        let block = pnvm_for_sku(&f, [0x0300_0000, 0x0010_0010, 0]).unwrap();
        assert_eq!(block.version, 5);
        assert_eq!(block.chunks, alloc::vec![&[1u8, 2][..], &[3u8][..]]);
        assert!(pnvm_for_sku(&f, [7, 7, 7]).is_none());
    }
}
