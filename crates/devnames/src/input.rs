//! Input devices the PCI census does not show: the PS/2 pointer behind the
//! keyboard controller and the I2C-HID devices the firmware describes in ACPI.
//!
//! A laptop touchpad is one of three things: a PS/2 mouse on the second port
//! of the i8042 (Synaptics, ALPS, Elantech answer to a magic knock), a device
//! on a chipset I2C controller described in the DSDT (`_HID` "ELAN0678",
//! "SYNA2B2B", compatible id "PNP0C50" = HID over I2C), or a USB HID device.
//! The report has to say which of them the machine has, because the driver to
//! write is a different one in each case (USB HID is done).

/// What the second PS/2 port answers, after the "knock" sequences.
///
/// The three answers are the 3-byte replies of "status request" (`0xE9`)
/// after: four times "set resolution 0" (`syn`, Synaptics), three times "set
/// scaling 1:1" (`e6`, ALPS and Elantech) and three times "set scaling 2:1"
/// (`e7`, ALPS). The rules are those of Linux `psmouse` detection
/// (`synaptics_detect`, `elantech_detect`, `alps_detect`).
#[must_use]
pub fn ps2_pointer(syn: [u8; 3], e6: [u8; 3], e7: [u8; 3]) -> &'static str {
    // Synaptics: the middle byte of the status reply is the magic 0x47.
    if syn[1] == 0x47 {
        return "Synaptics";
    }
    // Elantech: 0x3c 0x03 and a firmware byte 0x00 or 0xc8.
    if e6[0] == 0x3c && e6[1] == 0x03 && (e6[2] == 0xc8 || e6[2] == 0x00) {
        return "Elantech";
    }
    // ALPS: the 1:1 reply is 00 00 0a/64 (an ordinary mouse says 00 02 64),
    // the 2:1 reply starts with a byte whose low nibble is 3.
    if e6[0] == 0 && e6[1] == 0 && (e6[2] == 0x0a || e6[2] == 0x64) && e7[0] & 0x0f == 0x03 {
        return "ALPS";
    }
    ""
}

/// `ps2_pointer` with the words the report prints.
#[must_use]
pub fn ps2_title(kind: &str, mouse_id: u8) -> &'static str {
    match (kind, mouse_id) {
        ("Synaptics", _) => "PS/2 тачпад Synaptics",
        ("Elantech", _) => "PS/2 тачпад Elantech",
        ("ALPS", _) => "PS/2 тачпад ALPS",
        (_, 0) => "PS/2 мышь (стандартная)",
        (_, 3) => "PS/2 мышь с колесом",
        (_, 4) => "PS/2 мышь с колесом и 5 кнопками",
        _ => "PS/2 мышь",
    }
}

/// ACPI hardware IDs that name a pointing device or a touch sensor on an I2C
/// or SPI bus. Prefix, vendor words.
static HID_PREFIXES: &[(&str, &str)] = &[
    ("PNP0C50", "HID over I2C (общий)"),
    ("ACPI0C50", "HID over I2C (общий)"),
    ("MSFT0001", "Microsoft HID over I2C"),
    ("MSFT0005", "Microsoft SPI HID"),
    ("ELAN", "Elan"),
    ("SYNA", "Synaptics"),
    ("ALPS", "ALPS"),
    ("CYAP", "Cypress"),
    ("GXTP", "Goodix"),
    ("ATML", "Atmel"),
    ("WCOM", "Wacom"),
    ("FTE", "FocalTech"),
    ("RMI", "Synaptics RMI"),
    ("NTRG", "N-trig"),
    ("MXT", "Atmel maXTouch"),
    ("DLL", "Dell"),
    ("HIDI2C", "HID over I2C"),
];

/// Vendor words of an ACPI hardware ID, `None` when it is not an input device.
#[must_use]
pub fn hid_vendor(id: &str) -> Option<&'static str> {
    // Dell's `DLLxxxx` also names things that are not input; only accept the
    // ones with a hexadecimal tail of four digits.
    HID_PREFIXES
        .iter()
        .find(|(prefix, _)| id.starts_with(prefix))
        .filter(|(prefix, _)| *prefix != "DLL" || id.len() == 7)
        .map(|(_, vendor)| *vendor)
}

/// Walk the AML bytes of a DSDT/SSDT and call `found` with every `_HID` and
/// `_CID` string that names an input device (see [`hid_vendor`]), once each.
///
/// This is not an AML interpreter: a `_HID` of a device is a name object
/// whose value is a string, `08 5F 48 49 44 0D "ELAN0678" 00` (and the same
/// with `_CID`); the scan looks for exactly that shape. Compressed EISA IDs
/// (`0C` + dword) are not strings and are skipped - `PNP0C50` is written out
/// by every firmware in practice. An I2C-HID device that is found here has no
/// driver in this kernel, and saying so is the point.
pub fn scan_acpi_input(aml: &[u8], mut found: impl FnMut(&str)) {
    let mut seen: [[u8; 12]; 16] = [[0; 12]; 16];
    let mut count = 0usize;
    let mut at = 0usize;
    while at + 6 < aml.len() {
        let is_name = (aml[at] == b'_') && (&aml[at + 1..at + 4] == b"HID" || &aml[at + 1..at + 4] == b"CID");
        if is_name && aml[at + 4] == 0x0D {
            let start = at + 5;
            let mut end = start;
            while end < aml.len() && end - start < 12 && aml[end] != 0 {
                end += 1;
            }
            let text = &aml[start..end];
            if (6..=11).contains(&text.len()) && text.iter().all(u8::is_ascii_alphanumeric) {
                if let Ok(id) = core::str::from_utf8(text) {
                    if hid_vendor(id).is_some() {
                        let mut key = [0u8; 12];
                        key[..text.len()].copy_from_slice(text);
                        if !seen[..count].contains(&key) && count < seen.len() {
                            seen[count] = key;
                            count += 1;
                            found(id);
                        }
                    }
                }
            }
            at = end;
        }
        at += 1;
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    #[test]
    fn synaptics_by_the_magic_byte() {
        assert_eq!(ps2_pointer([0x90, 0x47, 0x0b], [0, 2, 100], [0, 0, 0]), "Synaptics");
    }

    #[test]
    fn elantech_by_its_signature() {
        assert_eq!(ps2_pointer([0, 0, 0], [0x3c, 0x03, 0xc8], [0, 0, 0]), "Elantech");
        assert_eq!(ps2_pointer([0, 0, 0], [0x3c, 0x03, 0x00], [0, 0, 0]), "Elantech");
        assert_eq!(ps2_pointer([0, 0, 0], [0x3c, 0x03, 0x11], [0, 0, 0]), "");
    }

    #[test]
    fn alps_and_the_ordinary_mouse() {
        assert_eq!(ps2_pointer([0, 0, 0], [0, 0, 0x64], [0x73, 0x02, 0x64]), "ALPS");
        // An ordinary mouse answers 00 02 64 to the 1:1 knock.
        assert_eq!(ps2_pointer([0, 2, 100], [0, 2, 100], [0, 2, 100]), "");
    }

    #[test]
    fn titles() {
        assert_eq!(ps2_title("Synaptics", 0), "PS/2 тачпад Synaptics");
        assert_eq!(ps2_title("", 0), "PS/2 мышь (стандартная)");
        assert_eq!(ps2_title("", 3), "PS/2 мышь с колесом");
    }

    fn aml(ids: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x10, 0x20, 0x5B, 0x82]); // some AML noise
        for id in ids {
            out.extend_from_slice(&[0x08, b'_', b'H', b'I', b'D', 0x0D]);
            out.extend_from_slice(id.as_bytes());
            out.push(0);
            out.extend_from_slice(&[0x08, b'_', b'U', b'I', b'D', 0x01]);
        }
        out
    }

    #[test]
    fn finds_input_ids_once() {
        let blob = aml(&["PNP0C0A", "ELAN0678", "ELAN0678", "SYNA2B2B", "PNP0C50", "LNXPWRBN"]);
        let mut ids: Vec<std::string::String> = Vec::new();
        scan_acpi_input(&blob, |id| ids.push(id.into()));
        assert_eq!(ids, ["ELAN0678", "SYNA2B2B", "PNP0C50"]);
    }

    #[test]
    fn compatible_id_is_scanned_too() {
        let mut blob = std::vec![0x08, b'_', b'C', b'I', b'D', 0x0D];
        blob.extend_from_slice(b"PNP0C50\0");
        let mut ids: Vec<std::string::String> = Vec::new();
        scan_acpi_input(&blob, |id| ids.push(id.into()));
        assert_eq!(ids, ["PNP0C50"]);
    }

    #[test]
    fn vendors() {
        assert_eq!(hid_vendor("ELAN0678"), Some("Elan"));
        assert_eq!(hid_vendor("DLL07A0"), Some("Dell"));
        assert_eq!(hid_vendor("DLLWMI"), None);
        assert_eq!(hid_vendor("PNP0C0F"), None);
    }
}
