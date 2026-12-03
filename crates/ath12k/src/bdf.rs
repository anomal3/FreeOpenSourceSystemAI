//! Board data: which blob of `board-2.bin` belongs to this card.
//!
//! The firmware is the same on every WCN7850; what differs from laptop to
//! desktop board is the RF calibration and power tables of the module and
//! its antennas — the "board data file" (BDF). linux-firmware ships all known
//! ones in one container, `board-2.bin`, and the driver picks one by a name
//! made of the PCI IDs, the PCI **subsystem** IDs (who built the module:
//! `105b` is Foxconn, which makes the module on Roman's MSI board) and the
//! chip/board ids the firmware reports over QMI (`qmi-chip-id`,
//! `qmi-board-id`), optionally with a `variant` the platform names in
//! SMBIOS type 0xF8 (Linux `ath12k_core_check_smbios`).
//!
//! # Container (Linux `ath12k_core_fetch_board_data_api_n`)
//!
//! ```text
//!   "QCA-ATH12K-BOARD\0"  padded to 4 bytes
//!   IE { id: u32, len: u32, data[len], pad to 4 }...
//!       id 0 = BOARD  (ATH12K_BD_IE_BOARD), id 1 = REGDB (ATH12K_BD_IE_REGDB)
//!       data = sub-IEs of the same shape:
//!           id 0 = NAME (one or more names in a row share the next DATA)
//!           id 1 = DATA
//! ```
//!
//! # Search order (Linux `ath12k_core_fetch_bdf`, `_fetch_regdb`)
//!
//! Board: the full name with the variant, then the same without the variant
//! ("fallback"), then the separate `board.bin` (not shipped for WCN7850).
//! Regulatory database: the full name, then `bus=pci`, then `regdb.bin`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::le32;

/// Magic at the start of `board-2.bin` (Linux `ATH12K_BOARD_MAGIC`).
pub const MAGIC: &[u8] = b"QCA-ATH12K-BOARD";

/// Board id the firmware reports when the OTP holds none (Linux
/// `ATH12K_BOARD_ID_DEFAULT`).
pub const BOARD_ID_DEFAULT: u32 = 0xff;

/// Which kind of blob is looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Board data (Linux `ATH12K_BD_IE_BOARD`).
    Board,
    /// Regulatory database (Linux `ATH12K_BD_IE_REGDB`).
    Regdb,
}

impl Kind {
    const fn ie(self) -> u32 {
        match self {
            Self::Board => 0,
            Self::Regdb => 1,
        }
    }
}

/// Sub-element ids inside a BOARD/REGDB element (Linux
/// `ATH12K_BD_IE_BOARD_NAME`/`_DATA`, the same numbers for REGDB).
const SUB_NAME: u32 = 0;
const SUB_DATA: u32 = 1;

/// Why a lookup failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The file does not start with [`MAGIC`].
    BadMagic,
    /// An element claims more bytes than the file has.
    Truncated,
    /// No name matched.
    NotFound,
}

/// What identifies the card for the board data name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub vendor: u16,
    pub device: u16,
    pub subsystem_vendor: u16,
    pub subsystem_device: u16,
    /// `chip_id` from the QMI target capability response.
    pub chip_id: u32,
    /// `board_id` from the QMI target capability response.
    pub board_id: u32,
    /// SMBIOS 0xF8 variant without the `BDF_` prefix, if the platform names one.
    pub variant: Option<String>,
}

impl Identity {
    /// The name Linux searches first (`ath12k_core_create_board_name`,
    /// `ATH12K_BDF_SEARCH_BUS_AND_BOARD`, with the variant).
    #[must_use]
    pub fn board_name(&self) -> String {
        let mut name = self.fallback_name();
        if let Some(variant) = self.variant.as_deref().filter(|v| !v.is_empty()) {
            name.push_str(",variant=");
            name.push_str(variant);
        }
        name
    }

    /// The same without the variant (`ath12k_core_create_fallback_board_name`).
    #[must_use]
    pub fn fallback_name(&self) -> String {
        format!(
            "bus=pci,vendor={:04x},device={:04x},subsystem-vendor={:04x},subsystem-device={:04x},qmi-chip-id={},qmi-board-id={}",
            self.vendor, self.device, self.subsystem_vendor, self.subsystem_device, self.chip_id, self.board_id
        )
    }
}

/// The bus-only name the regulatory database falls back to
/// (`ath12k_core_create_bus_type_board_name`).
pub const BUS_NAME: &str = "bus=pci";

/// Walk `IE { id, len, data }` elements of `bytes`, calling `visit(id, data)`
/// until it returns `false`.
fn walk<'a>(mut bytes: &'a [u8], mut visit: impl FnMut(u32, &'a [u8]) -> bool) -> Result<(), Error> {
    while bytes.len() > 8 {
        let id = le32(bytes, 0).ok_or(Error::Truncated)?;
        let len = le32(bytes, 4).ok_or(Error::Truncated)? as usize;
        let rest = &bytes[8..];
        let padded = len.checked_add(3).ok_or(Error::Truncated)? & !3;
        if rest.len() < len {
            return Err(Error::Truncated);
        }
        if !visit(id, &rest[..len]) {
            return Ok(());
        }
        bytes = rest.get(padded..).unwrap_or(&[]);
    }
    Ok(())
}

/// The elements after the magic.
fn body(file: &[u8]) -> Result<&[u8], Error> {
    // "QCA-ATH12K-BOARD" plus the NUL, padded to four bytes.
    let head = (MAGIC.len() + 1 + 3) & !3;
    if file.len() < head || &file[..MAGIC.len()] != MAGIC || file[MAGIC.len()] != 0 {
        return Err(Error::BadMagic);
    }
    Ok(&file[head..])
}

/// Find the blob of `kind` whose name is exactly `name`.
pub fn find<'a>(file: &'a [u8], kind: Kind, name: &str) -> Result<&'a [u8], Error> {
    let mut found: Option<&'a [u8]> = None;
    let mut inner_error = None;
    walk(body(file)?, |id, data| {
        if id != kind.ie() {
            return true;
        }
        let mut matched = false;
        if let Err(err) = walk(data, |sub, value| {
            match sub {
                SUB_NAME if value == name.as_bytes() => matched = true,
                SUB_DATA if matched => {
                    found = Some(value);
                    return false;
                }
                _ => {}
            }
            true
        }) {
            inner_error = Some(err);
        }
        found.is_none()
    })?;
    match (found, inner_error) {
        (Some(data), _) => Ok(data),
        (None, Some(err)) => Err(err),
        (None, None) => Err(Error::NotFound),
    }
}

/// Board data by the Linux search order: with the variant, then without.
/// Returns the name that matched and the blob.
pub fn board_data<'a>(file: &'a [u8], id: &Identity) -> Result<(String, &'a [u8]), Error> {
    let first = id.board_name();
    match find(file, Kind::Board, &first) {
        Ok(data) => return Ok((first, data)),
        Err(Error::NotFound) => {}
        Err(err) => return Err(err),
    }
    let fallback = id.fallback_name();
    find(file, Kind::Board, &fallback).map(|data| (fallback, data))
}

/// Regulatory database by the Linux search order: full name, then `bus=pci`.
pub fn regdb<'a>(file: &'a [u8], id: &Identity) -> Result<(String, &'a [u8]), Error> {
    let first = id.board_name();
    match find(file, Kind::Regdb, &first) {
        Ok(data) => return Ok((first, data)),
        Err(Error::NotFound) => {}
        Err(err) => return Err(err),
    }
    find(file, Kind::Regdb, BUS_NAME).map(|data| (String::from(BUS_NAME), data))
}

/// Every name of `kind` in the file — for the log when nothing matched, so
/// the next step is visible (which subsystem IDs are known).
pub fn names(file: &[u8], kind: Kind) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    walk(body(file)?, |id, data| {
        if id == kind.ie() {
            let _ = walk(data, |sub, value| {
                if sub == SUB_NAME {
                    out.push(String::from_utf8_lossy(value).into_owned());
                }
                true
            });
        }
        true
    })?;
    Ok(out)
}

/// Is this blob an ELF image (the QMI BDF type is ELF then, else BIN —
/// Linux `ath12k_qmi_load_bdf_qmi`)?
#[must_use]
pub fn is_elf(data: &[u8]) -> bool {
    data.starts_with(b"\x7fELF")
}

/// What SMBIOS structure 0xF8 (Linux `struct ath12k_smbios_bdf`) says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Smbios {
    /// Board data variant without the `BDF_` magic.
    pub variant: Option<String>,
    /// Country the platform was sold for (`00` = world).
    pub alpha2: Option<[u8; 2]>,
}

/// SMBIOS type of the Qualcomm board data structure.
pub const SMBIOS_TYPE: u8 = 0xf8;

/// Parse SMBIOS type 0xF8: `formatted` is the formatted area (header
/// included), `first_string` the first string of its string set.
///
/// Layout: header (4) · features_disabled u8 @4 · country_code_flag u8 @5
/// (1 = ISO code, 2 = world) · cc_code u16 @6 (high byte = first letter) ·
/// bdf_enabled u8 @8 · then the string "BDF_<variant>".
#[must_use]
pub fn parse_smbios(formatted: &[u8], first_string: &[u8]) -> Smbios {
    let mut out = Smbios::default();
    if formatted.first() != Some(&SMBIOS_TYPE) || formatted.len() < 9 {
        return out;
    }
    let cc = u16::from_le_bytes([formatted[6], formatted[7]]);
    out.alpha2 = match formatted[5] {
        1 => Some([(cc >> 8) as u8, cc as u8]),
        2 => Some(*b"00"),
        _ => None,
    };
    if formatted[8] != 0 {
        if let Some(rest) = first_string.strip_prefix(b"BDF_") {
            if !rest.is_empty() && rest.len() <= 32 && rest.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
                out.variant = Some(String::from_utf8_lossy(rest).into_owned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ie(id: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
        out
    }

    fn container(elements: &[Vec<u8>]) -> Vec<u8> {
        // "QCA-ATH12K-BOARD" (16) + NUL = 17, padded to 20.
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(out.len(), 20);
        for element in elements {
            out.extend_from_slice(element);
        }
        out
    }

    fn roman() -> Identity {
        Identity {
            vendor: 0x17cb,
            device: 0x1107,
            subsystem_vendor: 0x105b,
            subsystem_device: 0xe0f7,
            chip_id: 2,
            board_id: 255,
            variant: None,
        }
    }

    #[test]
    fn name_of_romans_card_matches_linux_firmware() {
        // This exact string is in linux-firmware 13c0f740 board-2.bin, in the
        // element shared by e0dc/e0ea/e0ed/e0f7/e0fb/e109/e10a.
        assert_eq!(
            roman().board_name(),
            "bus=pci,vendor=17cb,device=1107,subsystem-vendor=105b,subsystem-device=e0f7,qmi-chip-id=2,qmi-board-id=255"
        );
        let mut with = roman();
        with.variant = Some(String::from("QC_5mm"));
        assert!(with.board_name().ends_with("qmi-board-id=255,variant=QC_5mm"));
        assert_eq!(with.fallback_name(), roman().board_name());
    }

    #[test]
    fn shared_data_after_several_names_and_fallback() {
        let a = "bus=pci,vendor=17cb,device=1107,subsystem-vendor=105b,subsystem-device=e0dc,qmi-chip-id=2,qmi-board-id=255";
        let b = roman().board_name();
        let mut board = ie(SUB_NAME, a.as_bytes());
        board.extend(ie(SUB_NAME, b.as_bytes()));
        board.extend(ie(SUB_DATA, &[1, 2, 3, 4, 5]));
        let mut other = ie(SUB_NAME, b"bus=pci,something-else");
        other.extend(ie(SUB_DATA, &[9; 3]));
        let mut regdb_ie = ie(SUB_NAME, BUS_NAME.as_bytes());
        regdb_ie.extend(ie(SUB_DATA, &[7; 8]));
        let file = container(&[ie(0, &other), ie(0, &board), ie(1, &regdb_ie)]);

        // A variant the file does not know falls back to the plain name.
        let mut id = roman();
        id.variant = Some(String::from("QC_5mm"));
        let (name, data) = board_data(&file, &id).unwrap();
        assert_eq!(name, b);
        assert_eq!(data, &[1, 2, 3, 4, 5]);

        let (name, data) = regdb(&file, &id).unwrap();
        assert_eq!(name, "bus=pci");
        assert_eq!(data.len(), 8);

        assert_eq!(names(&file, Kind::Board).unwrap().len(), 3);
        id.subsystem_device = 0x1234;
        assert_eq!(board_data(&file, &id), Err(Error::NotFound));
    }

    #[test]
    fn broken_files() {
        assert_eq!(find(b"QCA-ATH11K-BOARD\0\0\0\0", Kind::Board, "x"), Err(Error::BadMagic));
        let mut file = container(&[]);
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&100u32.to_le_bytes());
        file.extend_from_slice(&[0; 8]);
        assert_eq!(find(&file, Kind::Board, "x"), Err(Error::Truncated));
    }

    #[test]
    fn smbios_variant_and_country() {
        // Type 0xF8, length 9, handle, features 0, ISO country "RU", enabled.
        let formatted = [0xf8, 9, 0x34, 0x12, 0, 1, 0x55, 0x52, 1];
        let parsed = parse_smbios(&formatted, b"BDF_QC_5mm");
        assert_eq!(parsed.variant.as_deref(), Some("QC_5mm"));
        assert_eq!(parsed.alpha2, Some(*b"RU"));
        let world = [0xf8, 9, 0, 0, 0, 2, 0, 0, 0];
        assert_eq!(parse_smbios(&world, b"BDF_X"), Smbios { variant: None, alpha2: Some(*b"00") });
        assert_eq!(parse_smbios(&world[..4], b""), Smbios::default());
    }

    #[test]
    fn elf_detection() {
        assert!(is_elf(b"\x7fELF\x01\x01"));
        assert!(!is_elf(b"QCA"));
    }
}
