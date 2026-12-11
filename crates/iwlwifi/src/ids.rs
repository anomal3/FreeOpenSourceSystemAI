//! Which card it is and which firmware file it boots.
//!
//! The PCI IDs are those of Linux `iwlwifi` (`pcie/drv.c`,
//! `iwl_hw_card_ids`), re-typed with the family each one belongs to. One ID
//! does not always name one firmware: the integrated parts (CNVi, the MAC in
//! the chipset) pair with whatever radio module (CRF) the laptop maker
//! soldered next to them, and the firmware file is named after both — the MAC
//! (`Qu`, `QuZ`, `so`) with its silicon step and the radio (`hr`, `jf`, `gf`)
//! with its own. So the name is computed from `CSR_HW_REV` and `CSR_HW_RF_ID`
//! at run time ([`firmware_prefix`]), as Linux does in
//! `iwl_drv_get_fwname_pre`.
//!
//! [`FIRMWARE`] is the pinned set the `wifi-iwlwifi` package carries: one API
//! version per prefix, from one tagged revision of linux-firmware, each file
//! with its size and SHA-256. The kernel asks [`firmware_file`] for the file
//! of a prefix; the build fetches exactly this list.

/// Transport and firmware generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    /// 7260/3160/7265/3165/3168: gen1 transport, separate INIT and runtime
    /// images, NVM read section by section.
    F7000,
    /// 8260/8265/4165: gen1, two CPUs, firmware paging.
    F8000,
    /// 9260/9560 (CNVi on Cannon Lake/Whiskey Lake): gen1 with multi-queue
    /// RX, one unified image.
    F9000,
    /// AX200 and the Qu/QuZ CNVi parts (AX201, 9560 on Ice/Comet/Tiger Lake):
    /// gen2 transport, the firmware loads itself from DRAM (context info).
    F22000,
    /// AX210 and the `so` CNVi (AX211/AX201 on Alder/Raptor Lake): gen2 with
    /// context info gen3, an image loader (IML) and a platform NVM (PNVM).
    Ax210,
    /// Meteor Lake (`ma`) and Wi-Fi 7 parts: their firmware speaks the MLD
    /// API only, which this driver does not.
    Unsupported,
}

impl Family {
    /// Gen2 transport (context info, TFH descriptors, firmware-allocated
    /// queues).
    #[must_use]
    pub const fn gen2(self) -> bool {
        matches!(self, Self::F22000 | Self::Ax210)
    }

    /// Several RX queues and 64-bit RX buffer descriptors (`mq_rx_supported`).
    #[must_use]
    pub const fn mq_rx(self) -> bool {
        matches!(self, Self::F9000 | Self::F22000 | Self::Ax210)
    }

    /// The UMAC peripheral registers sit 0x300000 higher (`umac_prph_offset`).
    #[must_use]
    pub const fn umac_prph_offset(self) -> u32 {
        if matches!(self, Self::Ax210) { 0x30_0000 } else { 0 }
    }

    /// Mask of a peripheral address in `HBUS_TARG_PRPH_*ADDR`.
    #[must_use]
    pub const fn prph_mask(self) -> u32 {
        if matches!(self, Self::F22000 | Self::Ax210) { 0x00FF_FFFF } else { 0x000F_FFFF }
    }

    /// Where the MAC address straps live in CSR space (`mac_addr_from_csr`).
    #[must_use]
    pub const fn mac_addr_csr(self) -> Option<usize> {
        match self {
            Self::F9000 | Self::F22000 | Self::Ax210 => Some(0x380),
            _ => None,
        }
    }

    /// What the log calls it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::F7000 => "7000",
            Self::F8000 => "8000",
            Self::F9000 => "9000",
            Self::F22000 => "22000",
            Self::Ax210 => "AX210",
            Self::Unsupported => "unsupported",
        }
    }
}

/// How the firmware name of a model is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fw {
    /// One file for every card with this ID (`iwlwifi-<prefix>-<api>`).
    Fixed(&'static str),
    /// 7265: the D step (`CSR_HW_REV` type 0x210) has its own firmware.
    Rev7265,
    /// Qu/QuZ CNVi: MAC type and step from `CSR_HW_REV`, radio from the RF ID.
    Qu,
    /// AX210 family: this MAC name, its step, and the radio.
    Mac(&'static str),
    /// No firmware this driver can use.
    None,
}

/// One PCI ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub device: u16,
    pub family: Family,
    /// The name Windows shows in Device Manager (before the radio is known).
    pub product: &'static str,
    pub fw: Fw,
    /// CNVi: the MAC is in the chipset.
    pub integrated: bool,
}

const fn m(device: u16, family: Family, product: &'static str, fw: Fw, integrated: bool) -> Model {
    Model { device, family, product, fw, integrated }
}

/// Intel's PCI vendor ID.
pub const VENDOR_INTEL: u16 = 0x8086;

use Family::{Ax210, F22000, F7000, F8000, F9000, Unsupported};

/// Every Intel Wi-Fi device ID of the families above (Linux 6.12).
pub const MODELS: &[Model] = &[
    // 7000
    m(0x08B1, F7000, "Intel(R) Dual Band Wireless-AC 7260", Fw::Fixed("7260"), false),
    m(0x08B2, F7000, "Intel(R) Dual Band Wireless-AC 7260", Fw::Fixed("7260"), false),
    m(0x08B3, F7000, "Intel(R) Dual Band Wireless-AC 3160", Fw::Fixed("3160"), false),
    m(0x08B4, F7000, "Intel(R) Dual Band Wireless-AC 3160", Fw::Fixed("3160"), false),
    m(0x095A, F7000, "Intel(R) Dual Band Wireless-AC 7265", Fw::Rev7265, false),
    m(0x095B, F7000, "Intel(R) Dual Band Wireless-AC 7265", Fw::Rev7265, false),
    m(0x3165, F7000, "Intel(R) Dual Band Wireless-AC 3165", Fw::Fixed("7265D"), false),
    m(0x3166, F7000, "Intel(R) Dual Band Wireless-AC 3165", Fw::Fixed("7265D"), false),
    m(0x24FB, F7000, "Intel(R) Dual Band Wireless-AC 3168", Fw::Fixed("3168"), false),
    // 8000
    m(0x24F3, F8000, "Intel(R) Dual Band Wireless-AC 8260", Fw::Fixed("8000C"), false),
    m(0x24F4, F8000, "Intel(R) Dual Band Wireless-AC 8260", Fw::Fixed("8000C"), false),
    m(0x24F5, F8000, "Intel(R) Dual Band Wireless-AC 4165", Fw::Fixed("8000C"), false),
    m(0x24F6, F8000, "Intel(R) Dual Band Wireless-AC 4165", Fw::Fixed("8000C"), false),
    m(0x24FD, F8000, "Intel(R) Dual Band Wireless-AC 8265", Fw::Fixed("8265"), false),
    // 9000: the discrete 9260 and the 9560 CNVi of Cannon/Whiskey/Gemini Lake
    m(0x2526, F9000, "Intel(R) Wireless-AC 9260", Fw::Fixed("9260-th-b0-jf-b0"), false),
    m(0x271B, F9000, "Intel(R) Wireless-AC 9260", Fw::Fixed("9260-th-b0-jf-b0"), false),
    m(0x271C, F9000, "Intel(R) Wireless-AC 9260", Fw::Fixed("9260-th-b0-jf-b0"), false),
    m(0x9DF0, F9000, "Intel(R) Wireless-AC 9560", Fw::Fixed("9000-pu-b0-jf-b0"), true),
    m(0xA370, F9000, "Intel(R) Wireless-AC 9560", Fw::Fixed("9000-pu-b0-jf-b0"), true),
    m(0x31DC, F9000, "Intel(R) Wireless-AC 9560", Fw::Fixed("9000-pu-b0-jf-b0"), true),
    m(0x30DC, F9000, "Intel(R) Wireless-AC 9560", Fw::Fixed("9000-pu-b0-jf-b0"), true),
    // 22000: AX200 and the Qu/QuZ CNVi of Ice/Comet/Jasper/Tiger Lake
    m(0x2723, F22000, "Intel(R) Wi-Fi 6 AX200 160MHz", Fw::Fixed("cc-a0"), false),
    m(0x02F0, F22000, "Intel(R) Wi-Fi 6 AX201 160MHz", Fw::Qu, true),
    m(0x06F0, F22000, "Intel(R) Wi-Fi 6 AX201 160MHz", Fw::Qu, true),
    m(0x34F0, F22000, "Intel(R) Wi-Fi 6 AX201 160MHz", Fw::Qu, true),
    m(0x3DF0, F22000, "Intel(R) Wi-Fi 6 AX201 160MHz", Fw::Qu, true),
    m(0x4DF0, F22000, "Intel(R) Wi-Fi 6 AX201 160MHz", Fw::Qu, true),
    m(0xA0F0, F22000, "Intel(R) Wi-Fi 6 AX201 160MHz", Fw::Qu, true),
    m(0x43F0, F22000, "Intel(R) Wi-Fi 6 AX201 160MHz", Fw::Qu, true),
    // AX210: the discrete AX210 (`ty`) and the `so` CNVi of Alder/Raptor Lake
    m(0x2725, Ax210, "Intel(R) Wi-Fi 6E AX210 160MHz", Fw::Mac("ty"), false),
    m(0x51F0, Ax210, "Intel(R) Wi-Fi 6E AX211 160MHz", Fw::Mac("so"), true),
    m(0x51F1, Ax210, "Intel(R) Wi-Fi 6E AX211 160MHz", Fw::Mac("so"), true),
    m(0x54F0, Ax210, "Intel(R) Wi-Fi 6E AX211 160MHz", Fw::Mac("so"), true),
    m(0x7A70, Ax210, "Intel(R) Wi-Fi 6E AX211 160MHz", Fw::Mac("so"), true),
    m(0x7AF0, Ax210, "Intel(R) Wi-Fi 6E AX211 160MHz", Fw::Mac("so"), true),
    m(0x7F70, Ax210, "Intel(R) Wi-Fi 6E AX211 160MHz", Fw::Mac("so"), true),
    // Firmware with the MLD API only: named, not driven.
    m(0x7E40, Unsupported, "Intel(R) Wi-Fi 6E AX211 160MHz", Fw::None, true),
    m(0x2729, Unsupported, "Intel(R) Wi-Fi 6E AX211 160MHz", Fw::None, false),
    m(0x272B, Unsupported, "Intel(R) Wi-Fi 7 BE200 320MHz", Fw::None, false),
    m(0x272D, Unsupported, "Intel(R) Wi-Fi 7 BE200 320MHz", Fw::None, false),
    m(0x4D40, Unsupported, "Intel(R) Wi-Fi 7 BE201 320MHz", Fw::None, true),
    m(0x7740, Unsupported, "Intel(R) Wi-Fi 7 BE201 320MHz", Fw::None, true),
    m(0xA840, Unsupported, "Intel(R) Wi-Fi 7 BE201 320MHz", Fw::None, true),
    m(0xE440, Unsupported, "Intel(R) Wi-Fi 7 BE211 320MHz", Fw::None, true),
    m(0xE340, Unsupported, "Intel(R) Wi-Fi 7 BE211 320MHz", Fw::None, true),
    m(0xD340, Unsupported, "Intel(R) Wi-Fi 7 BE211 320MHz", Fw::None, true),
    m(0x6E70, Unsupported, "Intel(R) Wi-Fi 7 BE211 320MHz", Fw::None, true),
];

/// The model of a PCI ID.
#[must_use]
pub fn lookup(vendor: u16, device: u16) -> Option<&'static Model> {
    if vendor != VENDOR_INTEL {
        return None;
    }
    MODELS.iter().find(|model| model.device == device)
}

// ---------------------------------------------------------------------------
// CSR_HW_REV and CSR_HW_RF_ID
// ---------------------------------------------------------------------------

/// MAC type: bits 4–15 of `CSR_HW_REV` (`CSR_HW_REV_TYPE`).
#[must_use]
pub const fn mac_type(hw_rev: u32) -> u32 {
    (hw_rev & 0x000F_FFF0) >> 4
}

/// Silicon step of the MAC (`hw_rev_step`): bits 0–3 from the 8000 family on,
/// bits 2–3 before.
#[must_use]
pub const fn mac_step(family: Family, hw_rev: u32) -> u32 {
    if matches!(family, Family::F7000) { (hw_rev & 0xC) >> 2 } else { hw_rev & 0xF }
}

pub const MAC_TYPE_PU: u32 = 0x31;
pub const MAC_TYPE_TH: u32 = 0x32;
pub const MAC_TYPE_QU: u32 = 0x33;
pub const MAC_TYPE_QUZ: u32 = 0x35;
pub const MAC_TYPE_SO: u32 = 0x37;
pub const MAC_TYPE_TY: u32 = 0x42;
pub const MAC_TYPE_SOF: u32 = 0x43;
pub const MAC_TYPE_MA: u32 = 0x44;

/// `CSR_HW_REV_TYPE_7265D` (the whole masked value).
pub const HW_REV_TYPE_7265D: u32 = 0x210;

/// Radio type: bits 12–23 of `CSR_HW_RF_ID` (`CSR_HW_RFID_TYPE`).
#[must_use]
pub const fn rf_type(rf_id: u32) -> u32 {
    (rf_id & 0x0FFF_F000) >> 12
}

/// Radio step (`CSR_HW_RFID_STEP`).
#[must_use]
pub const fn rf_step(rf_id: u32) -> u32 {
    (rf_id & 0x0000_0F00) >> 8
}

/// Two radios in one module (`CSR_HW_RFID_IS_CDB`): the `gf4` firmware.
#[must_use]
pub const fn rf_cdb(rf_id: u32) -> bool {
    rf_id & 0x1000_0000 != 0
}

pub const RF_TYPE_JF2: u32 = 0x105;
pub const RF_TYPE_JF1: u32 = 0x108;
pub const RF_TYPE_HR2: u32 = 0x10A;
pub const RF_TYPE_HR1: u32 = 0x10C;
pub const RF_TYPE_GF: u32 = 0x10D;

/// The radio, by family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Radio {
    /// Wi-Fi 5 radio of the 9560/9461/9462.
    Jf,
    /// Wi-Fi 6 radio of the AX201/AX203.
    Hr,
    /// Wi-Fi 6E radio of the AX210/AX211.
    Gf,
}

impl Radio {
    #[must_use]
    pub const fn from_rf_id(rf_id: u32) -> Option<Self> {
        match rf_type(rf_id) {
            RF_TYPE_JF1 | RF_TYPE_JF2 => Some(Self::Jf),
            RF_TYPE_HR1 | RF_TYPE_HR2 => Some(Self::Hr),
            RF_TYPE_GF => Some(Self::Gf),
            _ => None,
        }
    }

    /// The radio from the CRF ID register (`SD_REG_VER`) when the RF ID in
    /// CSR space is blank (`map_crf_id`).
    #[must_use]
    pub const fn from_crf_id(crf_id: u32) -> Option<Self> {
        match crf_id & 0xFFF {
            0x201 | 0x202 => Some(Self::Jf),
            0x501 | 0x503 | 0x504 | 0x532 => Some(Self::Hr),
            0x410 => Some(Self::Gf),
            _ => None,
        }
    }

    /// Product name with this radio behind an integrated MAC.
    #[must_use]
    pub const fn product(self) -> &'static str {
        match self {
            Self::Jf => "Intel(R) Wireless-AC 9560 160MHz",
            Self::Hr => "Intel(R) Wi-Fi 6 AX201 160MHz",
            Self::Gf => "Intel(R) Wi-Fi 6E AX211 160MHz",
        }
    }
}

/// Why no firmware name could be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FwError {
    /// The family is not driven.
    Unsupported,
    /// The radio is not one we know (RF ID shown).
    UnknownRadio(u32),
    /// The MAC type in `CSR_HW_REV` does not fit the device ID.
    UnknownMac(u32),
}

/// Firmware file prefix without `iwlwifi-` and without the API number:
/// `cc-a0`, `QuZ-a0-hr-b0`, `so-a0-gf-a0`, `8265`.
///
/// `rf_id` is `CSR_HW_RF_ID` (or a value made from the CRF ID); a blank radio
/// falls back to the common pairing of the device (AX201 for Qu, gf for
/// `ty`/`so`).
pub fn firmware_prefix(model: &Model, hw_rev: u32, rf_id: u32) -> Result<alloc::string::String, FwError> {
    use alloc::format;
    use alloc::string::String;
    match model.fw {
        Fw::None => Err(FwError::Unsupported),
        Fw::Fixed(name) => Ok(String::from(name)),
        Fw::Rev7265 => Ok(String::from(if hw_rev & 0xFFF0 == HW_REV_TYPE_7265D { "7265D" } else { "7265" })),
        Fw::Qu => {
            let mac = match mac_type(hw_rev) {
                MAC_TYPE_QU => match mac_step(model.family, hw_rev) {
                    0 | 1 => "Qu-b0",
                    _ => "Qu-c0",
                },
                MAC_TYPE_QUZ => "QuZ-a0",
                other => return Err(FwError::UnknownMac(other)),
            };
            let radio = match Radio::from_rf_id(rf_id) {
                Some(Radio::Jf) => "jf-b0",
                Some(Radio::Hr) | None if rf_type(rf_id) == 0 || Radio::from_rf_id(rf_id).is_some() => "hr-b0",
                _ => return Err(FwError::UnknownRadio(rf_id)),
            };
            Ok(format!("{mac}-{radio}"))
        }
        Fw::Mac(mac) => {
            let step = char::from(b'a' + (mac_step(model.family, hw_rev) & 0xF) as u8);
            let radio = match Radio::from_rf_id(rf_id) {
                // `iwl_drv_get_fwname_pre`: hr is always `hr-b0`; jf has a
                // fixed name (`fw_name_pre`).
                Some(Radio::Hr) => String::from("hr-b0"),
                Some(Radio::Jf) => String::from("jf-b0"),
                Some(Radio::Gf) => {
                    let cdb = if rf_cdb(rf_id) { "4" } else { "" };
                    format!("gf{cdb}-{}0", char::from(b'a' + (rf_step(rf_id) & 0xF) as u8))
                }
                None if rf_type(rf_id) == 0 => String::from("gf-a0"),
                None => return Err(FwError::UnknownRadio(rf_id)),
            };
            if Radio::from_rf_id(rf_id) == Some(Radio::Jf) {
                return Ok(format!("{mac}-a0-jf-b0"));
            }
            Ok(format!("{mac}-{step}0-{radio}"))
        }
    }
}

// ---------------------------------------------------------------------------
// The pinned firmware set
// ---------------------------------------------------------------------------

/// linux-firmware tag the files come from.
pub const LINUX_FIRMWARE_TAG: &str = "20261124";
/// Its commit.
pub const LINUX_FIRMWARE_COMMIT: &str = "c46910a4cbd8332ac45205424c5383dfbcb99ac5";
/// Directory of the files in linux-firmware (moved there in 2025; the old
/// top-level names are links).
pub const LINUX_FIRMWARE_DIR: &str = "intel/iwlwifi";
/// The licence that lets the files be redistributed, from `LICENSES/`.
pub const LICENCE: FwFile = FwFile {
    prefix: "",
    api: 0,
    name: "LICENCE.iwlwifi_firmware",
    size: 2046,
    sha256: "16d5040c7cf851fc693b7542e20870935b99802533ea1bfd231c377a2305e5c5",
};

/// One pinned file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FwFile {
    /// Prefix as made by [`firmware_prefix`] (empty for non-firmware files).
    pub prefix: &'static str,
    /// Firmware API version (0 for PNVM and the licence).
    pub api: u32,
    /// File name in linux-firmware and in the package.
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

const fn f(prefix: &'static str, api: u32, name: &'static str, size: u64, sha256: &'static str) -> FwFile {
    FwFile { prefix, api, name, size, sha256 }
}

/// Firmware images. API versions: the newest Linux 6.12 accepts for the
/// family, except AX210/`so` — there 77, the last firmware that still answers
/// the pre-MLD commands this driver speaks (81 and later dropped them).
pub const FIRMWARE: &[FwFile] = &[
    f("7260", 17, "iwlwifi-7260-17.ucode", 1_049_340, "5d81a6003df0228a497ad27f916ba2c979614b4c439b0f45a5f2873dc0607fe8"),
    f("3160", 17, "iwlwifi-3160-17.ucode", 918_268, "0e893c1ed74c3186047508e93442b2d71a07dd5fac00d9dbdb68f34407d7be14"),
    f("7265", 17, "iwlwifi-7265-17.ucode", 1_180_412, "91f699308f102a9ed90217d813bfdb355464ece958a4f8ac96bba5e9d77fe870"),
    f("7265D", 29, "iwlwifi-7265D-29.ucode", 1_036_312, "c52bcaa0595f64d5fb32b7db3dd4b832ea7bf78f1037bcafc19d9c0f5c5c617e"),
    f("3168", 29, "iwlwifi-3168-29.ucode", 1_036_288, "3afae7bf4bb5fbb83a895ec7ad097b9fd20b7d8794f405c2823cbea5284e65c3"),
    f("8000C", 36, "iwlwifi-8000C-36.ucode", 2_425_084, "479931721f5e168d69d67c297c11738acd75da390adb94f96030a1055f4cf57a"),
    f("8265", 36, "iwlwifi-8265-36.ucode", 2_432_528, "1336afcd028ed094d1fe33893c84c273bb5711be52970040344a75a12f276d56"),
    f("9000-pu-b0-jf-b0", 46, "iwlwifi-9000-pu-b0-jf-b0-46.ucode", 1_519_568, "9a0c5d938646942f9798e6212579c25771e4bb44301cd409b82abe361ca2c3e0"),
    f("9260-th-b0-jf-b0", 46, "iwlwifi-9260-th-b0-jf-b0-46.ucode", 1_490_508, "05f4c12514fddfd56fea660b3d2eb6b6e6f4a87a324d5d40464050312ddca911"),
    f("cc-a0", 77, "iwlwifi-cc-a0-77.ucode", 1_368_100, "19db22bb74427b2be3490ea3dcd19f1a4f1821233c9bfdec822be5a10cf8d335"),
    f("Qu-b0-hr-b0", 77, "iwlwifi-Qu-b0-hr-b0-77.ucode", 1_406_576, "5e53c77a19f0cfabe039541bad814f90f47a6fec75ca6e3274610167c25897de"),
    f("Qu-c0-hr-b0", 77, "iwlwifi-Qu-c0-hr-b0-77.ucode", 1_406_592, "71bfd1f64299dcc32a6b3ff068a3b7c189f56a78d9d90add4b79cd463506700e"),
    f("QuZ-a0-hr-b0", 77, "iwlwifi-QuZ-a0-hr-b0-77.ucode", 1_406_720, "8f1b9bb98739a402d8414b7855b2c42256550ede329d06947d0f431f538dde77"),
    f("Qu-b0-jf-b0", 77, "iwlwifi-Qu-b0-jf-b0-77.ucode", 1_323_296, "c7fb1927e212139f866caeea7994b6ca201c28f70164b37add9072a0ba1be131"),
    f("Qu-c0-jf-b0", 77, "iwlwifi-Qu-c0-jf-b0-77.ucode", 1_323_312, "e4a8cd2e56a522187ee151c1ced152a5e705fd9a138423ad202ff75ba4062b43"),
    f("QuZ-a0-jf-b0", 77, "iwlwifi-QuZ-a0-jf-b0-77.ucode", 1_323_380, "6b9013d1c9987042ad6a62e28a8e142c8a1f0348d783176a290be549d8902262"),
    f("ty-a0-gf-a0", 77, "iwlwifi-ty-a0-gf-a0-77.ucode", 1_594_276, "fd8977dbfacfe50b8a6601479aa9ffd21d01e274e4a9efd13935dd9d667fd45b"),
    f("so-a0-gf-a0", 77, "iwlwifi-so-a0-gf-a0-77.ucode", 1_641_260, "87590ea9535a8939fddb296bc7622f3a900f28f47b45cb4e435a2a1d5f496ccd"),
    f("so-a0-hr-b0", 77, "iwlwifi-so-a0-hr-b0-77.ucode", 1_500_532, "bed4958236366c3c451b3ec994a56b2ad83c08d70e0a1eae42fb00f2eaabbcc8"),
    f("so-a0-jf-b0", 77, "iwlwifi-so-a0-jf-b0-77.ucode", 1_447_372, "ae917df64eb5b155cbefff3c147c6f8fa9a30c9ab523fa31782234337be3bad0"),
];

/// Platform NVM of the gf radio (AX210/AX211): regulatory and calibration
/// tables the firmware takes after it is alive.
pub const PNVM: &[FwFile] = &[
    f("ty-a0-gf-a0", 0, "iwlwifi-ty-a0-gf-a0.pnvm", 55_020, "9ec7f36114c68d518f6c34212c3e7959ff60be0d1fae8e774a70cf6d9b7159fd"),
    f("so-a0-gf-a0", 0, "iwlwifi-so-a0-gf-a0.pnvm", 55_152, "1597d11ad821a8e0c313c8bcac6201522407b10f60c78740bc057fac7f148d62"),
];

/// The pinned firmware of a prefix.
#[must_use]
pub fn firmware_file(prefix: &str) -> Option<&'static FwFile> {
    FIRMWARE.iter().find(|file| file.prefix == prefix)
}

/// The PNVM of a prefix, if the radio has one.
#[must_use]
pub fn pnvm_file(prefix: &str) -> Option<&'static FwFile> {
    PNVM.iter().find(|file| file.prefix == prefix)
}

/// Every file of the package: images, PNVMs and the licence.
pub fn package_files() -> impl Iterator<Item = &'static FwFile> {
    FIRMWARE.iter().chain(PNVM.iter()).chain(core::iter::once(&LICENCE))
}

/// The PCI IDs the package drives (`drives` of its manifest): the models the
/// kernel driver runs — the gen2 families (22000, AX210) and, since 11.12, the
/// gen1 9000 family (9260/9560). The 7000 and 8000 images travel in the
/// package too, for a transport still to come, but `drvd` must not install the
/// package for a card the kernel cannot run.
pub fn driven_models() -> impl Iterator<Item = &'static Model> {
    MODELS.iter().filter(|model| model.fw != Fw::None && (model.family.gen2() || model.family == Family::F9000))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(device: u16) -> &'static Model {
        lookup(VENDOR_INTEL, device).unwrap()
    }

    #[test]
    fn ax200_is_cc() {
        let ax200 = model(0x2723);
        assert_eq!(ax200.family, Family::F22000);
        assert_eq!(firmware_prefix(ax200, 0x340, 0x0010_A100).unwrap(), "cc-a0");
        assert_eq!(firmware_file("cc-a0").unwrap().name, "iwlwifi-cc-a0-77.ucode");
    }

    #[test]
    fn qu_names_follow_mac_and_radio() {
        let tgl = model(0xA0F0);
        // QuZ MAC (0x351), HR radio (0x10A000): AX201 on Tiger Lake.
        assert_eq!(firmware_prefix(tgl, 0x351, 0x0010_A100).unwrap(), "QuZ-a0-hr-b0");
        // Qu C0 (0x332), JF radio: 9560 on Comet Lake.
        let cml = model(0x02F0);
        assert_eq!(firmware_prefix(cml, 0x332, 0x0010_5100).unwrap(), "Qu-c0-jf-b0");
        // Qu B0 (0x331), blank radio: AX201 assumed.
        assert_eq!(firmware_prefix(model(0x34F0), 0x331, 0).unwrap(), "Qu-b0-hr-b0");
        // Every name made here is in the package.
        for (rev, rf) in [(0x351, 0x0010_A100), (0x332, 0x0010_5100), (0x331, 0x0010_C000), (0x332, 0x0010_A000)] {
            assert!(firmware_file(&firmware_prefix(tgl, rev, rf).unwrap()).is_some(), "{rev:x} {rf:x}");
        }
        assert_eq!(firmware_prefix(tgl, 0x420, 0), Err(FwError::UnknownMac(0x42)));
    }

    #[test]
    fn ax210_family_names() {
        // AX210: ty MAC step A, gf radio step A.
        assert_eq!(firmware_prefix(model(0x2725), 0x420, 0x0010_D000).unwrap(), "ty-a0-gf-a0");
        // Alder Lake CNVi with gf (AX211), hr (AX201) and jf (9560).
        let adl = model(0x51F0);
        assert_eq!(firmware_prefix(adl, 0x370, 0x0010_D000).unwrap(), "so-a0-gf-a0");
        assert_eq!(firmware_prefix(adl, 0x370, 0x0010_A000).unwrap(), "so-a0-hr-b0");
        assert_eq!(firmware_prefix(adl, 0x370, 0x0010_5000).unwrap(), "so-a0-jf-b0");
        // CDB gf is gf4, which the package does not carry.
        let gf4 = firmware_prefix(adl, 0x370, 0x1010_D000).unwrap();
        assert_eq!(gf4, "so-a0-gf4-a0");
        assert!(firmware_file(&gf4).is_none());
        assert!(pnvm_file("ty-a0-gf-a0").is_some());
    }

    #[test]
    fn older_families() {
        assert_eq!(firmware_prefix(model(0x24FD), 0x230, 0).unwrap(), "8265");
        assert_eq!(firmware_prefix(model(0x095A), 0x210, 0).unwrap(), "7265D");
        assert_eq!(firmware_prefix(model(0x095A), 0x144, 0).unwrap(), "7265");
        assert_eq!(firmware_prefix(model(0x3165), 0x210, 0).unwrap(), "7265D");
        assert_eq!(firmware_prefix(model(0x9DF0), 0x312, 0).unwrap(), "9000-pu-b0-jf-b0");
        assert_eq!(firmware_prefix(model(0x7E40), 0x440, 0), Err(FwError::Unsupported));
    }

    #[test]
    fn every_fixed_name_is_pinned() {
        for model in MODELS {
            if let Fw::Fixed(prefix) = model.fw {
                assert!(firmware_file(prefix).is_some(), "{prefix}");
            }
        }
        assert!(firmware_file("7265").is_some() && firmware_file("7265D").is_some());
        // File names are "iwlwifi-<prefix>-<api>.ucode".
        for file in FIRMWARE {
            assert_eq!(file.name, alloc::format!("iwlwifi-{}-{}.ucode", file.prefix, file.api));
            assert_eq!(file.sha256.len(), 64);
        }
        assert!(lookup(0x10ec, 0x2723).is_none());
        assert_eq!(driven_models().count(), 22);
        assert!(driven_models().all(|m| m.family.gen2() || m.family == Family::F9000));
        assert!(driven_models().any(|m| m.device == 0xA370), "the P52's 9560 must be driven");
    }

    #[test]
    fn radio_from_crf() {
        assert_eq!(Radio::from_crf_id(0x0100_0410), Some(Radio::Gf));
        assert_eq!(Radio::from_crf_id(0x504), Some(Radio::Hr));
        assert_eq!(Radio::from_crf_id(0x202), Some(Radio::Jf));
        assert_eq!(Radio::from_crf_id(0x910), None);
    }
}
