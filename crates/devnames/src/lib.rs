//! Device names for the bug report and the device manager.
//!
//! The census (`SYS_DEVICES`) gives IDs and class words; a person reading a
//! report wants "Intel Wireless-AC 9560 - Wi-Fi", and the person who is going
//! to write the driver wants the IDs next to it. This crate is the bridge:
//!
//! * [`describe`] - the name of a PCI function: the exact table entry, else the
//!   driver crates' own product tables, else "vendor + kind of device" from
//!   the PCI class (an NVIDIA function of class `04:03` is "NVIDIA HD Audio -
//!   звук по HDMI/DP" without a table row);
//! * [`origin`] - which drivers are native, which are ports of Linux ones;
//! * [`input`] - PS/2 touchpad identification and the ACPI scan for I2C-HID;
//! * [`choice`] - built-in driver or the Linux one (`/etc/drivers.cfg`, 13.12);
//! * [`support`] - cards no open driver runs, or whose open Linux driver is
//!   not in FossAi yet (21.12: Broadcom BCM43142 and the like).
//!
//! No allocation: everything is `&'static str` and [`core::fmt`], so the same
//! code runs in the kernel, in programs and in the host tests. The tracker
//! has a Python twin of the lookup for old reports (it widens the table from
//! `pci.ids` where the server has one).

#![no_std]

pub mod choice;
pub mod input;
pub mod names;
pub mod origin;
pub mod support;

pub use origin::{is_linux, origin_of};

/// What a PCI function is, as far as the tables know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Described {
    /// Vendor name, if known.
    pub vendor: Option<&'static str>,
    /// Exact model name, if the tables have the device.
    pub model: Option<&'static str>,
    /// What kind of device it is, in Russian ("Wi-Fi", "кардридер", ...).
    pub kind: &'static str,
}

impl Described {
    /// Is the exact model known (and not just vendor and kind)?
    #[must_use]
    pub const fn exact(&self) -> bool {
        self.model.is_some()
    }
}

impl core::fmt::Display for Described {
    /// `Intel Wireless-AC 9560 - Wi-Fi`, or `Intel - Wi-Fi` without a model.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match (self.model, self.vendor) {
            (Some(model), _) => write!(f, "{model} \u{2014} {}", self.kind),
            (None, Some(vendor)) => write!(f, "{vendor} \u{2014} {}", self.kind),
            (None, None) => f.write_str(self.kind),
        }
    }
}

/// The class of a PCI function in words a person understands.
#[must_use]
pub fn kind_of(class: u8, subclass: u8, prog_if: u8) -> &'static str {
    match (class, subclass, prog_if) {
        (0x00, _, _) => "устройство без класса",
        (0x01, 0x00, _) => "контроллер SCSI/SAS",
        (0x01, 0x01, _) => "контроллер IDE",
        (0x01, 0x04, _) => "RAID",
        (0x01, 0x06, _) => "контроллер SATA",
        (0x01, 0x08, _) => "контроллер NVMe",
        (0x01, 0x07, _) => "контроллер SAS",
        (0x01, _, _) => "контроллер хранилища",
        (0x02, 0x00, _) => "Ethernet",
        (0x02, 0x80, _) => "Wi-Fi",
        (0x02, _, _) => "сетевой адаптер",
        (0x03, 0x02, _) => "видеокарта 3D",
        (0x03, _, _) => "видеокарта",
        (0x04, 0x00, _) => "видеозахват",
        (0x04, 0x01, _) => "аудио",
        (0x04, 0x03, _) => "звук (HD Audio, в том числе по HDMI/DP)",
        (0x04, _, _) => "мультимедиа",
        (0x05, _, _) => "служебный блок памяти (PMC/P2SB)",
        (0x06, 0x00, _) => "хост-мост",
        (0x06, 0x01, _) => "мост ISA/LPC",
        (0x06, 0x04, _) => "мост PCI",
        (0x06, _, _) => "мост",
        (0x07, 0x00, _) => "последовательный порт",
        (0x07, 0x80, _) => "контроллер связи (MEI/UART)",
        (0x07, _, _) => "контроллер связи",
        (0x08, 0x05, _) => "кардридер (SD)",
        (0x08, _, _) => "системное устройство",
        (0x09, _, _) => "устройство ввода",
        (0x0c, 0x00, _) => "FireWire",
        (0x0c, 0x03, 0x30) => "контроллер USB 3 (xHCI)",
        (0x0c, 0x03, 0x20) => "контроллер USB 2 (EHCI)",
        (0x0c, 0x03, 0x10) => "контроллер USB (OHCI)",
        (0x0c, 0x03, 0x00) => "контроллер USB (UHCI)",
        (0x0c, 0x03, 0xfe) => "USB-устройство (режим устройства)",
        (0x0c, 0x03, _) => "контроллер USB",
        (0x0c, 0x05, _) => "SMBus",
        (0x0c, 0x80, _) => "последовательная шина (SPI/I2C/Type-C)",
        (0x0c, _, _) => "последовательная шина",
        (0x0d, _, _) => "беспроводной контроллер",
        (0x11, 0x80, _) => "датчики/термоконтроллер",
        (0x11, _, _) => "обработка сигналов",
        (0x12, _, _) => "ускоритель обработки",
        (0xff, _, _) => "нестандартное устройство",
        _ => "прочее устройство",
    }
}

/// Describe a PCI function by its IDs and class codes.
///
/// Order: the exact row of [`names::DEVICES`]; the product tables of the
/// network driver crates; vendor and kind from the class. The class kind is
/// replaced by the row's own kind where the row has one.
#[must_use]
pub fn describe(vendor: u16, device: u16, class: u8, subclass: u8, prog_if: u8) -> Described {
    let vendor_name = names::vendor(vendor);
    if let Some((model, kind)) = names::lookup(vendor, device) {
        let kind = if kind.is_empty() { kind_of(class, subclass, prog_if) } else { kind };
        return Described { vendor: vendor_name, model: Some(model), kind };
    }
    if let Some(model) = names::network_card(vendor, device) {
        return Described { vendor: vendor_name, model: Some(model), kind: kind_of(class, subclass, prog_if) };
    }
    Described { vendor: vendor_name, model: None, kind: kind_of(class, subclass, prog_if) }
}

/// Parse `vvvv:dddd` (hex).
#[must_use]
pub fn parse_id(text: &str) -> Option<(u16, u16)> {
    let (vendor, device) = text.trim().split_once(':')?;
    Some((u16::from_str_radix(vendor, 16).ok()?, u16::from_str_radix(device, 16).ok()?))
}

/// Parse `cc:ss:pp` (hex), the class code as the census writes it.
#[must_use]
pub fn parse_class(text: &str) -> Option<(u8, u8, u8)> {
    let mut parts = text.trim().split(':');
    let class = u8::from_str_radix(parts.next()?, 16).ok()?;
    let subclass = u8::from_str_radix(parts.next()?, 16).ok()?;
    let prog_if = parts.next().map_or(Some(0), |part| u8::from_str_radix(part, 16).ok())?;
    Some((class, subclass, prog_if))
}

/// Describe a function from the census fields: `id` is `vvvv:dddd`, `class`
/// is `cc:ss:pp` (empty on a census older than this field, then the kind is
/// guessed from the class words of the old census, `what`).
#[must_use]
pub fn describe_text(id: &str, class: &str, what: &str) -> Option<Described> {
    let (vendor, device) = parse_id(id)?;
    if let Some((c, s, p)) = parse_class(class) {
        return Some(describe(vendor, device, c, s, p));
    }
    // An old census: only the words. The kernel's own words, mapped back.
    let (c, s, p) = match what {
        "ethernet controller" => (0x02, 0x00, 0),
        "network controller" => (0x02, 0x80, 0),
        "vga display" | "display controller" => (0x03, 0x00, 0),
        "multimedia controller" => (0x04, 0x03, 0),
        "memory controller" => (0x05, 0x80, 0),
        "communication controller" => (0x07, 0x80, 0),
        "system peripheral" => (0x08, 0x80, 0),
        "input controller" => (0x09, 0x00, 0),
        "smbus controller" => (0x0c, 0x05, 0),
        "serial bus controller" => (0x0c, 0x80, 0),
        "sata controller (ahci)" | "sata controller" => (0x01, 0x06, 0x01),
        "nvme controller" => (0x01, 0x08, 0x02),
        "storage controller" | "scsi storage controller" => (0x01, 0x00, 0),
        "usb controller (xhci)" => (0x0c, 0x03, 0x30),
        "usb controller (ehci)" => (0x0c, 0x03, 0x20),
        "usb controller (ohci)" => (0x0c, 0x03, 0x10),
        "usb controller (uhci)" => (0x0c, 0x03, 0x00),
        "usb controller" => (0x0c, 0x03, 0xff),
        "host bridge" => (0x06, 0x00, 0),
        "isa bridge" => (0x06, 0x01, 0),
        "pci bridge" => (0x06, 0x04, 0),
        "bridge" => (0x06, 0x80, 0),
        _ => (0xff, 0xff, 0),
    };
    Some(describe(vendor, device, c, s, p))
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::format;
    use std::vec::Vec;

    #[test]
    fn the_p52_wifi_card() {
        // The ThinkPad P52 of the first report: 8086:a370, class 02:80.
        let d = describe(0x8086, 0xa370, 0x02, 0x80, 0);
        assert!(d.exact());
        assert_eq!(format!("{d}"), "Intel Wireless-AC 9560 (CNVi, Cannon Point) \u{2014} Wi-Fi");
    }

    #[test]
    fn card_reader_is_named_by_the_row_not_the_class() {
        let d = describe(0x10ec, 0x525a, 0xff, 0x00, 0);
        assert_eq!(d.kind, "кардридер");
        assert_eq!(format!("{d}"), "Realtek RTS525A \u{2014} кардридер");
    }

    #[test]
    fn nvidia_audio_without_a_row_is_vendor_and_kind() {
        let d = describe(0x10de, 0x1aeb, 0x04, 0x03, 0);
        assert!(!d.exact());
        assert_eq!(d.vendor, Some("NVIDIA"));
        assert_eq!(format!("{d}"), "NVIDIA \u{2014} звук (HD Audio, в том числе по HDMI/DP)");
    }

    #[test]
    fn unknown_vendor_is_just_the_kind() {
        let d = describe(0xabcd, 0x0001, 0x02, 0x80, 0);
        assert_eq!(format!("{d}"), "Wi-Fi");
    }

    #[test]
    fn network_driver_tables_are_consulted() {
        // The I219-V of Roman's boards is in the intel-nic table.
        let d = describe(0x8086, 0x15b8, 0x02, 0x00, 0);
        assert!(d.exact());
    }

    #[test]
    fn census_fields() {
        assert_eq!(parse_id("8086:a370"), Some((0x8086, 0xa370)));
        assert_eq!(parse_class("02:80:00"), Some((2, 0x80, 0)));
        assert_eq!(parse_class("0c:03"), Some((0x0c, 3, 0)));
        let d = describe_text("8086:a370", "", "network controller").unwrap();
        assert_eq!(d.kind, "Wi-Fi");
        let d = describe_text("8086:a370", "02:80:00", "").unwrap();
        assert_eq!(d.kind, "Wi-Fi");
        assert_eq!(describe_text("nonsense", "", ""), None);
    }

    #[test]
    fn the_table_has_no_duplicates_and_enough_rows() {
        let mut seen: Vec<(u16, u16)> = Vec::new();
        for (v, d, name, _) in names::DEVICES {
            assert!(!seen.contains(&(*v, *d)), "{v:04x}:{d:04x} {name} twice");
            seen.push((*v, *d));
            assert!(!name.is_empty());
        }
        for (i, (v, _)) in names::VENDORS.iter().enumerate() {
            assert!(names::VENDORS[i + 1..].iter().all(|(w, _)| w != v), "vendor {v:04x} twice");
        }
        assert!(names::DEVICES.len() >= 300, "{} rows", names::DEVICES.len());
    }
}
