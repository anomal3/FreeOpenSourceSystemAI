//! Realtek HD-audio codecs: everything about them that is a number rather
//! than a codec command (veha «драйверы», 30.11).
//!
//! The kernel's HDA driver (`kernel::sound::hda`) walks the codec graph by
//! itself and finds speakers, headphones and microphones from the pin
//! configurations the board firmware wrote. That works on most boards; this
//! crate covers what does not:
//!
//! - [`codec`]: name and family by vendor ID (`ALC897`, `ALC1220`, `ALC256`…).
//! - [`eapd_coefs`]: Linux `alc_fill_eapd_coef` — the coefficient that lets
//!   the external amplifier follow EAPD; without it some ALC2xx/ALC897 boards
//!   are silent although the path is right.
//! - [`by_ssid`] / [`by_pins`]: fix-ups for boards whose firmware describes
//!   the jacks wrongly (headset mic «not connected», a front jack without
//!   presence detection, ALC1220 boards whose rear outputs need connection
//!   overrides and coefficient writes).
//! - [`automute`]: which outputs go quiet when headphones are plugged in —
//!   Linux `hda_generic` defaults (speakers always, line-outs on desktops).
//!
//! Sources: Linux 6.12 `sound/pci/hda/patch_realtek.c` and `hda_generic.c`
//! (numbers re-typed with the Linux fix-up names in the comments; chained
//! fix-ups are flattened into one [`Fixup`]). Not done: the ALC2xx «headset
//! mode» coefficient sequences (jack-type switching for CTIA/OMTP headsets),
//! mute LEDs, dual-codec boards' control renaming.

#![no_std]

/// Codec command verbs this crate's data is meant for (HDA spec 7.3; Linux
/// `hda_verbs.h`). 4-bit verbs are written as 12-bit ones shifted (`0x500`),
/// the same way the kernel driver writes `SET_AMP`.
pub mod verb {
    pub const GET_SUBSYSTEM_ID: u32 = 0xF20;
    pub const SET_COEF_INDEX: u32 = 0x500;
    pub const SET_PROC_COEF: u32 = 0x400;
    pub const GET_PROC_COEF: u32 = 0xC00;
    pub const SET_CONFIG_DEFAULT_0: u32 = 0x71C;
}

/// Pin control values (`AC_PINCTL_*`).
pub mod pinctl {
    pub const IN: u32 = 0x20;
    pub const OUT: u32 = 0x40;
    pub const HP: u32 = 0x80 | OUT;
    pub const VREF_50: u32 = 0x01;
    pub const VREF_80: u32 = 0x04;
    pub const VREF_100: u32 = 0x05;
}

/// The Realtek coefficient node (vendor processing widget).
pub const COEF_NODE: u8 = 0x20;

/// Pins Linux `alc_auto_setup_eapd` turns EAPD on for, when they have it.
pub const EAPD_PINS: [u8; 5] = [0x0f, 0x10, 0x14, 0x15, 0x17];

/// Which Linux patch function drives the codec — the quirk tables are per
/// family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// `patch_alc269`: ALC2xx of laptops and small desktops.
    Alc269,
    /// `patch_alc662`: ALC662/663/892/897 — mainstream desktop boards.
    Alc662,
    /// `patch_alc882`: ALC88x, ALC1150, ALC1220, ALCS1200A — gaming boards.
    Alc882,
}

/// A codec this crate knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Codec {
    pub id: u32,
    pub name: &'static str,
    pub family: Family,
}

use Family::{Alc269 as F269, Alc662 as F662, Alc882 as F882};

/// `snd_hda_id_realtek` (Linux 6.12).
const CODECS: &[(u32, &str, Family)] = &[
    (0x10ec_0215, "ALC215", F269),
    (0x10ec_0221, "ALC221", F269),
    (0x10ec_0222, "ALC222", F269),
    (0x10ec_0225, "ALC225", F269),
    (0x10ec_0230, "ALC236", F269),
    (0x10ec_0231, "ALC231", F269),
    (0x10ec_0233, "ALC233", F269),
    (0x10ec_0234, "ALC234", F269),
    (0x10ec_0235, "ALC233", F269),
    (0x10ec_0236, "ALC236", F269),
    (0x10ec_0245, "ALC245", F269),
    (0x10ec_0255, "ALC255", F269),
    (0x10ec_0256, "ALC256", F269),
    (0x10ec_0257, "ALC257", F269),
    (0x10ec_0269, "ALC269", F269),
    (0x10ec_0270, "ALC270", F269),
    (0x10ec_0274, "ALC274", F269),
    (0x10ec_0275, "ALC275", F269),
    (0x10ec_0280, "ALC280", F269),
    (0x10ec_0282, "ALC282", F269),
    (0x10ec_0283, "ALC283", F269),
    (0x10ec_0285, "ALC285", F269),
    (0x10ec_0286, "ALC286", F269),
    (0x10ec_0287, "ALC287", F269),
    (0x10ec_0288, "ALC288", F269),
    (0x10ec_0289, "ALC289", F269),
    (0x10ec_0290, "ALC290", F269),
    (0x10ec_0292, "ALC292", F269),
    (0x10ec_0293, "ALC293", F269),
    (0x10ec_0294, "ALC294", F269),
    (0x10ec_0295, "ALC295", F269),
    (0x10ec_0298, "ALC298", F269),
    (0x10ec_0299, "ALC299", F269),
    (0x10ec_0300, "ALC300", F269),
    (0x10ec_0623, "ALC623", F269),
    (0x10ec_0700, "ALC700", F269),
    (0x10ec_0701, "ALC701", F269),
    (0x10ec_0703, "ALC703", F269),
    (0x10ec_0711, "ALC711", F269),
    (0x10ec_0662, "ALC662", F662),
    (0x10ec_0272, "ALC272", F662),
    (0x10ec_0663, "ALC663", F662),
    (0x10ec_0665, "ALC665", F662),
    (0x10ec_0667, "ALC667", F662),
    (0x10ec_0668, "ALC668", F662),
    (0x10ec_0670, "ALC670", F662),
    (0x10ec_0671, "ALC671", F662),
    (0x10ec_0867, "ALC891", F662),
    (0x10ec_0892, "ALC892", F662),
    (0x10ec_0897, "ALC897", F662),
    (0x10ec_0882, "ALC882", F882),
    (0x10ec_0883, "ALC883", F882),
    (0x10ec_0885, "ALC885", F882),
    (0x10ec_0887, "ALC887", F882),
    (0x10ec_0888, "ALC888", F882),
    (0x10ec_0889, "ALC889", F882),
    (0x10ec_0899, "ALC898", F882),
    (0x10ec_0900, "ALC1150", F882),
    (0x10ec_0b00, "ALCS1200A", F882),
    (0x10ec_1168, "ALC1220", F882),
    (0x10ec_1220, "ALC1220", F882),
];

/// Name and family of a Realtek codec by its vendor ID (root parameter 0).
#[must_use]
pub fn codec(id: u32) -> Option<Codec> {
    CODECS.iter().find(|&&(c, ..)| c == id).map(|&(id, name, family)| Codec { id, name, family })
}

/// A coefficient update: `new = (old & !mask) | set`; `mask == 0xffff` —
/// write `set` without reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coef {
    pub index: u16,
    pub mask: u16,
    pub set: u16,
}

/// `upd!(index, mask, set)` — a struct literal, so `&[upd!(…)]` is `'static`.
macro_rules! upd {
    ($index:expr, $mask:expr, $set:expr) => {
        Coef { index: $index, mask: $mask, set: $set }
    };
}

/// `wr!(index, value)` — write without reading.
macro_rules! wr {
    ($index:expr, $value:expr) => {
        Coef { index: $index, mask: 0xffff, set: $value }
    };
}

impl Coef {
    /// The value to write given the current one.
    #[must_use]
    pub const fn apply(self, old: u16) -> u16 {
        if self.mask == 0xffff { self.set } else { (old & !self.mask) | self.set }
    }

    /// Whether the old value must be read first.
    #[must_use]
    pub const fn reads(self) -> bool {
        self.mask != 0xffff
    }
}

/// Linux `alc_fill_eapd_coef`: coefficient updates by codec, `coef0` — the
/// value of coefficient 0 (revision bits 7:4 matter for some codecs).
#[must_use]
pub fn eapd_coefs(id: u32, coef0: u16) -> &'static [Coef] {
    let rev = coef0 & 0xf0;
    match id & 0xffff {
        0x0269 => match rev {
            0x10 => &[upd!(0xd, 0, 1 << 14)],
            0x20 => &[upd!(0x4, 1 << 15, 0)],
            0x30 => &[upd!(0x10, 1 << 9, 0)],
            _ => &[],
        },
        // ALC225/295/299 fall through to ALC215/285/289, then to the ALC256 group.
        0x0225 | 0x0295 | 0x0299 => &[upd!(0x67, 0xf000, 0x3000), upd!(0x36, 1 << 13, 0), upd!(0x10, 1 << 9, 0)],
        0x0215 | 0x0285 | 0x0289 => &[upd!(0x36, 1 << 13, 0), upd!(0x10, 1 << 9, 0)],
        0x0230 | 0x0233 | 0x0235 | 0x0236 | 0x0245 | 0x0255 | 0x0256 | 0x0257 | 0x0282 | 0x0283 | 0x0286
        | 0x0288 | 0x0298 | 0x0300 => &[upd!(0x10, 1 << 9, 0)],
        0x0287 => &[upd!(0x10, 1 << 9, 0), wr!(0x8, 0x4ab7)],
        0x0280 | 0x0284 | 0x0290 | 0x0292 => &[upd!(0x4, 1 << 15, 0)],
        0x0293 => &[upd!(0xa, 1 << 13, 0)],
        0x0234 | 0x0274 | 0x0294 | 0x0700 | 0x0701 | 0x0703 | 0x0711 => &[upd!(0x10, 1 << 15, 0)],
        0x0222 | 0x0623 => &[upd!(0x19, 1 << 13, 0)],
        0x0275 => &[upd!(0xe, 0, 1)],
        0x0662 if rev == 0x30 => &[upd!(0x4, 1 << 10, 0)],
        0x0272 | 0x0273 | 0x0663 | 0x0665 | 0x0670 | 0x0671 | 0x0672 => &[upd!(0xd, 0, 1 << 14)],
        0x0668 => &[upd!(0x7, 3 << 13, 0)],
        0x0867 => &[upd!(0x4, 1 << 10, 0)],
        0x0888 if rev == 0x20 || rev == 0x30 => &[upd!(0x7, 1 << 5, 0)],
        0x0892 | 0x0897 => &[upd!(0x7, 1 << 5, 0)],
        0x0899 | 0x0900 | 0x0b00 | 0x1168 | 0x1220 => &[upd!(0x7, 1 << 1, 0)],
        _ => &[],
    }
}

/// A board fix-up (one Linux fix-up with its chain flattened).
#[derive(Clone, Copy, Debug)]
pub struct Fixup {
    /// Linux name of the head of the chain — for the log.
    pub name: &'static str,
    /// Pin configuration overrides `(pin, config default)`.
    pub pins: &'static [(u8, u32)],
    /// Coefficient updates on [`COEF_NODE`] after the EAPD ones.
    pub coefs: &'static [Coef],
    /// Connection-list overrides: the pin (or widget) sees only this input.
    pub conn: &'static [(u8, u8)],
    /// Pin controls written at start-up (`(pin, value)`).
    pub pinctl: &'static [(u8, u32)],
    /// EAPD forced off on these pins (`HDA_FIXUP_VERBS … EAPD 0`).
    pub eapd_off: &'static [u8],
    /// Lenovo ALC897 hook: this pin gets `HP | VREF_100` while headphones
    /// are in (headset mic bias), plain `HP` otherwise.
    pub hp_vref_pin: Option<u8>,
    /// Microphones get the 50 % reference instead of 80 % (ALCS1200A).
    pub mic_vref50: bool,
    /// No headphone auto-mute (dual-codec boards: front panel on the other codec).
    pub no_automute: bool,
}

const NONE: Fixup = Fixup {
    name: "",
    pins: &[],
    coefs: &[],
    conn: &[],
    pinctl: &[],
    eapd_off: &[],
    hp_vref_pin: None,
    mic_vref50: false,
    no_automute: false,
};

// --- ALC882 family: ALC1220, ALC1150, ALC887, ALCS1200A -------------------

/// `ALC1220_FIXUP_CLEVO_P950`: front HP and rear line-out both through mixer 0x0c.
pub const ALC1220_CLEVO_P950: Fixup = Fixup {
    name: "ALC1220_FIXUP_CLEVO_P950",
    coefs: &[upd!(0x7, 0, 0x3c3)],
    conn: &[(0x14, 0x0c), (0x1b, 0x0c)],
    ..NONE
};
/// `ALC1220_FIXUP_CLEVO_PB51ED_PINS` → `_PB51ED` → `_P950` (+ headset mode, not done).
pub const ALC1220_CLEVO_PB51ED: Fixup = Fixup {
    name: "ALC1220_FIXUP_CLEVO_PB51ED_PINS",
    pins: &[(0x19, 0x01a1_913c)],
    coefs: &[upd!(0x7, 0, 0x3c3)],
    conn: &[(0x14, 0x0c), (0x1b, 0x0c)],
    ..NONE
};
/// `ALC1220_FIXUP_GB_X570`.
pub const ALC1220_GB_X570: Fixup = Fixup {
    name: "ALC1220_FIXUP_GB_X570",
    coefs: &[wr!(0x07, 0x03c0), wr!(0x1a, 0x01c1), wr!(0x1b, 0x0202), wr!(0x43, 0x3005)],
    conn: &[(0x14, 0x0c), (0x1b, 0x0c)],
    ..NONE
};
/// `ALC1220_FIXUP_GB_DUAL_CODECS`: the front panel is on the second codec.
pub const ALC1220_GB_DUAL_CODECS: Fixup = Fixup { name: "ALC1220_FIXUP_GB_DUAL_CODECS", no_automute: true, ..NONE };
/// `ALC887_FIXUP_ASUS_HMIC` → `ALC887_FIXUP_ASUS_AUDIO`.
pub const ALC887_ASUS_HMIC: Fixup = Fixup {
    name: "ALC887_FIXUP_ASUS_HMIC",
    pins: &[(0x15, 0x02a1_4150), (0x19, 0x2221_9420)],
    pinctl: &[(0x1b, pinctl::HP)],
    ..NONE
};
/// `ALC889_FIXUP_FRONT_HP_NO_PRESENCE`.
pub const ALC889_FRONT_HP_NO_PRESENCE: Fixup =
    Fixup { name: "ALC889_FIXUP_FRONT_HP_NO_PRESENCE", pins: &[(0x1b, 0x0221_4120)], ..NONE };
/// `ALCS1200A_FIXUP_MIC_VREF`.
pub const ALCS1200A_MIC_VREF: Fixup = Fixup {
    name: "ALCS1200A_FIXUP_MIC_VREF",
    pinctl: &[(0x18, pinctl::IN | pinctl::VREF_50), (0x19, pinctl::IN | pinctl::VREF_50)],
    mic_vref50: true,
    ..NONE
};

// --- ALC662 family: ALC897, ALC892, ALC668 ---------------------------------

/// `ALC897_FIXUP_HEADSET_MIC_PIN` → `ALC897_FIXUP_LENOVO_HEADSET_MIC`.
pub const ALC897_HEADSET_MIC_PIN: Fixup = Fixup {
    name: "ALC897_FIXUP_HEADSET_MIC_PIN",
    pins: &[(0x1a, 0x03a1_1050)],
    pinctl: &[(0x1a, pinctl::IN | pinctl::VREF_100)],
    hp_vref_pin: Some(0x1b),
    ..NONE
};
/// `ALC897_FIXUP_HEADSET_MIC_PIN2` → `ALC897_FIXUP_LENOVO_HEADSET_MODE`.
pub const ALC897_HEADSET_MIC_PIN2: Fixup = Fixup {
    name: "ALC897_FIXUP_HEADSET_MIC_PIN2",
    pins: &[(0x1a, 0x01a1_1140)],
    hp_vref_pin: Some(0x1b),
    ..NONE
};
/// `ALC897_FIXUP_HEADSET_MIC_PIN3`.
pub const ALC897_HEADSET_MIC_PIN3: Fixup =
    Fixup { name: "ALC897_FIXUP_HEADSET_MIC_PIN3", pins: &[(0x19, 0x03a1_1050)], ..NONE };
/// `ALC897_FIXUP_HP_HSMIC_VERB`.
pub const ALC897_HP_HSMIC_VERB: Fixup =
    Fixup { name: "ALC897_FIXUP_HP_HSMIC_VERB", pins: &[(0x19, 0x01a1_913c)], ..NONE };
/// `ALC892_FIXUP_ASROCK_MOBO`: two jacks the firmware calls connected are not.
pub const ALC892_ASROCK_MOBO: Fixup =
    Fixup { name: "ALC892_FIXUP_ASROCK_MOBO", pins: &[(0x15, 0x40f0_00f0), (0x16, 0x40f0_00f0)], ..NONE };
/// `ALC668_FIXUP_DELL_MIC_NO_PRESENCE` (+ headset mode, not done).
pub const ALC668_DELL_MIC_NO_PRESENCE: Fixup = Fixup {
    name: "ALC668_FIXUP_DELL_MIC_NO_PRESENCE",
    pins: &[(0x19, 0x03a1_913d), (0x1b, 0x03a1_113c)],
    ..NONE
};

// --- ALC269 family: ALC2xx -------------------------------------------------

/// `ALC255_FIXUP_ASUS_MIC_NO_PRESENCE` / `ALC255_FIXUP_ACER_MIC_NO_PRESENCE` /
/// `ALC295_FIXUP_ASUS_MIC_NO_PRESENCE` (same pin).
pub const ALC255_MIC_NO_PRESENCE: Fixup =
    Fixup { name: "ALC255_FIXUP_ASUS_MIC_NO_PRESENCE", pins: &[(0x19, 0x01a1_913c)], ..NONE };
/// `ALC255_FIXUP_DELL1_MIC_NO_PRESENCE` / `ALC269_FIXUP_DELL1_MIC_NO_PRESENCE`.
pub const ALC255_DELL1_MIC_NO_PRESENCE: Fixup = Fixup {
    name: "ALC255_FIXUP_DELL1_MIC_NO_PRESENCE",
    pins: &[(0x19, 0x01a1_913c), (0x1a, 0x01a1_913d)],
    ..NONE
};
/// `ALC269_FIXUP_DELL4_MIC_NO_PRESENCE`.
pub const ALC269_DELL4_MIC_NO_PRESENCE: Fixup = Fixup {
    name: "ALC269_FIXUP_DELL4_MIC_NO_PRESENCE",
    pins: &[(0x19, 0x01a1_913c), (0x1b, 0x01a1_913d)],
    ..NONE
};
/// `ALC256_FIXUP_ASUS_MIC_NO_PRESENCE`.
pub const ALC256_ASUS_MIC_NO_PRESENCE: Fixup =
    Fixup { name: "ALC256_FIXUP_ASUS_MIC_NO_PRESENCE", pins: &[(0x19, 0x04a1_1120)], ..NONE };
/// `ALC256_FIXUP_ASUS_HEADSET_MIC`.
pub const ALC256_ASUS_HEADSET_MIC: Fixup =
    Fixup { name: "ALC256_FIXUP_ASUS_HEADSET_MIC", pins: &[(0x19, 0x03a1_1020)], ..NONE };
/// `ALC256_FIXUP_ASUS_MIC`: internal mic on 0x13 plus the headset mic.
pub const ALC256_ASUS_MIC: Fixup =
    Fixup { name: "ALC256_FIXUP_ASUS_MIC", pins: &[(0x13, 0x90a6_0160), (0x19, 0x04a1_1120)], ..NONE };
/// `ALC256_FIXUP_ACER_MIC_NO_PRESENCE`.
pub const ALC256_ACER_MIC_NO_PRESENCE: Fixup =
    Fixup { name: "ALC256_FIXUP_ACER_MIC_NO_PRESENCE", pins: &[(0x19, 0x02a1_1120)], ..NONE };
/// `ALC294_FIXUP_ASUS_SPK` → `ALC294_FIXUP_ASUS_HEADSET_MIC`.
pub const ALC294_ASUS_SPK: Fixup = Fixup {
    name: "ALC294_FIXUP_ASUS_SPK",
    pins: &[(0x19, 0x01a1_103c)],
    coefs: &[wr!(0x40, 0x8800), wr!(0x0f, 0x7774)],
    ..NONE
};
/// `ALC285_FIXUP_ASUS_HEADSET_MIC` → `ALC285_FIXUP_ASUS_SPEAKER2_TO_DAC1`
/// (the CS35L41 amplifiers of the chain are not driven).
pub const ALC285_ASUS_HEADSET_MIC: Fixup = Fixup {
    name: "ALC285_FIXUP_ASUS_HEADSET_MIC",
    pins: &[(0x19, 0x03a1_1050), (0x1b, 0x03a1_1c30)],
    conn: &[(0x17, 0x02)],
    ..NONE
};
/// `ALC2XX_FIXUP_HEADSET_MIC`.
pub const ALC2XX_HEADSET_MIC: Fixup = Fixup {
    name: "ALC2XX_FIXUP_HEADSET_MIC",
    pins: &[(0x19, 0x03a1_103c)],
    coefs: &[upd!(0x45, (0xf << 12) | (1 << 10), 5 << 12)],
    ..NONE
};
/// `ALC283_FIXUP_HEADSET_MIC`.
pub const ALC283_HEADSET_MIC: Fixup =
    Fixup { name: "ALC283_FIXUP_HEADSET_MIC", pins: &[(0x19, 0x04a1_10f0)], ..NONE };
/// `ALC289_FIXUP_DUAL_SPK` → `ALC289_FIXUP_DELL_SPK2` → `ALC269_FIXUP_DELL4_MIC_NO_PRESENCE`.
pub const ALC289_DUAL_SPK: Fixup = Fixup {
    name: "ALC289_FIXUP_DUAL_SPK",
    pins: &[(0x17, 0x9017_0130), (0x19, 0x01a1_913c), (0x1b, 0x01a1_913d)],
    conn: &[(0x17, 0x02)],
    ..NONE
};

/// One `SND_PCI_QUIRK` line.
#[derive(Clone, Copy, Debug)]
pub struct Quirk {
    /// Subsystem ID: vendor in the high half, device in the low.
    pub ssid: u32,
    pub board: &'static str,
    pub family: Family,
    pub fixup: &'static Fixup,
}

const fn q(vendor: u16, device: u16, board: &'static str, family: Family, fixup: &'static Fixup) -> Quirk {
    Quirk { ssid: ((vendor as u32) << 16) | device as u32, board, family, fixup }
}

/// `alc882_fixup_tbl`, `alc662_fixup_tbl`, `alc269_fixup_tbl` — the lines
/// for the fix-ups above (Linux 6.12).
pub const QUIRKS: &[Quirk] = &[
    // alc882
    q(0x1458, 0xa002, "Gigabyte EP45-DS3/Z87X-UD3H", F882, &ALC889_FRONT_HP_NO_PRESENCE),
    q(0x1458, 0xa0b8, "Gigabyte AZ370-Gaming", F882, &ALC1220_GB_DUAL_CODECS),
    q(0x1458, 0xa0cd, "Gigabyte X570 Aorus Master", F882, &ALC1220_GB_X570),
    q(0x1458, 0xa0ce, "Gigabyte X570 Aorus Xtreme", F882, &ALC1220_GB_X570),
    q(0x1458, 0xa0d5, "Gigabyte X570S Aorus Master", F882, &ALC1220_GB_X570),
    q(0x1462, 0x11f7, "MSI-GE63", F882, &ALC1220_CLEVO_P950),
    q(0x1462, 0x1228, "MSI-GP63", F882, &ALC1220_CLEVO_P950),
    q(0x1462, 0x1229, "MSI-GP73", F882, &ALC1220_CLEVO_P950),
    q(0x1462, 0x1275, "MSI-GL63", F882, &ALC1220_CLEVO_P950),
    q(0x1462, 0x1276, "MSI-GL73", F882, &ALC1220_CLEVO_P950),
    q(0x1462, 0x1293, "MSI-GP65", F882, &ALC1220_CLEVO_P950),
    q(0x1462, 0xcc34, "MSI Godlike X570", F882, &ALC1220_GB_DUAL_CODECS),
    q(0x1462, 0xda57, "MSI Z270-Gaming", F882, &ALC1220_GB_DUAL_CODECS),
    q(0x1043, 0x2390, "Asus D700SA", F882, &ALC887_ASUS_HMIC),
    q(0x1043, 0x8797, "ASUS TUF B550M-PLUS", F882, &ALCS1200A_MIC_VREF),
    q(0x1558, 0x65d1, "Clevo PB51[ER][CDF]", F882, &ALC1220_CLEVO_PB51ED),
    q(0x1558, 0x9501, "Clevo P950HR", F882, &ALC1220_CLEVO_P950),
    // alc662
    q(0x103c, 0x870c, "HP", F662, &ALC897_HP_HSMIC_VERB),
    q(0x103c, 0x8719, "HP", F662, &ALC897_HP_HSMIC_VERB),
    q(0x103c, 0x872b, "HP", F662, &ALC897_HP_HSMIC_VERB),
    q(0x17aa, 0x1057, "Lenovo P360", F662, &ALC897_HEADSET_MIC_PIN),
    q(0x17aa, 0x1064, "Lenovo P3 Tower", F662, &ALC897_HEADSET_MIC_PIN),
    q(0x17aa, 0x32ca, "Lenovo ThinkCentre M80", F662, &ALC897_HEADSET_MIC_PIN),
    q(0x17aa, 0x32cb, "Lenovo ThinkCentre M70", F662, &ALC897_HEADSET_MIC_PIN),
    q(0x17aa, 0x32cf, "Lenovo ThinkCentre M950", F662, &ALC897_HEADSET_MIC_PIN),
    q(0x17aa, 0x32f7, "Lenovo ThinkCentre M90", F662, &ALC897_HEADSET_MIC_PIN),
    q(0x17aa, 0x3321, "Lenovo ThinkCentre M70 Gen4", F662, &ALC897_HEADSET_MIC_PIN),
    q(0x17aa, 0x331b, "Lenovo ThinkCentre M90 Gen4", F662, &ALC897_HEADSET_MIC_PIN),
    q(0x17aa, 0x3364, "Lenovo ThinkCentre M90 Gen5", F662, &ALC897_HEADSET_MIC_PIN),
    q(0x17aa, 0x3742, "Lenovo TianYi510Pro-14IOB", F662, &ALC897_HEADSET_MIC_PIN2),
    q(0x1019, 0x9859, "JP-IK LEAP W502", F662, &ALC897_HEADSET_MIC_PIN3),
    q(0x1849, 0x5892, "ASRock B150M", F662, &ALC892_ASROCK_MOBO),
    q(0x1028, 0x05d8, "Dell", F662, &ALC668_DELL_MIC_NO_PRESENCE),
    // alc269
    q(0x1043, 0x10d0, "ASUS X540LA/X540LJ", F269, &ALC255_MIC_NO_PRESENCE),
    q(0x1043, 0x11c0, "ASUS X556UR", F269, &ALC255_MIC_NO_PRESENCE),
    q(0x1043, 0x1271, "ASUS X430UN", F269, &ALC256_ASUS_MIC_NO_PRESENCE),
    q(0x1043, 0x103e, "ASUS X540SA", F269, &ALC256_ASUS_MIC),
    q(0x1043, 0x12e0, "ASUS X541SA", F269, &ALC256_ASUS_MIC),
    q(0x1043, 0x18f1, "Asus FX505DT", F269, &ALC256_ASUS_HEADSET_MIC),
    q(0x1043, 0x10a1, "ASUS UX391UA", F269, &ALC294_ASUS_SPK),
    q(0x1043, 0x19e1, "ASUS UX581LV", F269, &ALC255_MIC_NO_PRESENCE),
    q(0x1043, 0x1473, "ASUS GU604VI", F269, &ALC285_ASUS_HEADSET_MIC),
    q(0x1043, 0x1e1f, "ASUS Vivobook 15 X1504VAP", F269, &ALC2XX_HEADSET_MIC),
    q(0x1028, 0x0669, "Dell Optiplex 9020m", F269, &ALC255_DELL1_MIC_NO_PRESENCE),
    q(0x1028, 0x06c7, "Dell", F269, &ALC255_DELL1_MIC_NO_PRESENCE),
    q(0x1028, 0x05f4, "Dell", F269, &ALC255_DELL1_MIC_NO_PRESENCE),
    q(0x1028, 0x0a9d, "Dell Latitude 5430", F269, &ALC269_DELL4_MIC_NO_PRESENCE),
    q(0x1028, 0x0a61, "Dell XPS 15 9510", F269, &ALC289_DUAL_SPK),
    q(0x1025, 0x1099, "Acer Aspire E5-523G", F269, &ALC255_MIC_NO_PRESENCE),
    q(0x1025, 0x1300, "Acer SWIFT SF314-56", F269, &ALC256_ACER_MIC_NO_PRESENCE),
    q(0x1458, 0xfa53, "Gigabyte BXBT-2807", F269, &ALC283_HEADSET_MIC),
    q(0x1462, 0xb120, "MSI Cubi MS-B120", F269, &ALC283_HEADSET_MIC),
    q(0x17aa, 0x334b, "Lenovo ThinkCentre M70 Gen5", F269, &ALC283_HEADSET_MIC),
    q(0x1d72, 0x1901, "RedmiBook 14", F269, &ALC256_ASUS_HEADSET_MIC),
];

/// The fix-up for a board by subsystem ID, among the lines of the codec's
/// family.
#[must_use]
pub fn by_ssid(codec_id: u32, ssid: u32) -> Option<&'static Quirk> {
    let family = codec(codec_id)?.family;
    QUIRKS.iter().find(|q| q.ssid == ssid && q.family == family)
}

/// One `SND_HDA_PIN_QUIRK`: codec, subsystem vendor and every listed pin's
/// configuration must match.
#[derive(Clone, Copy, Debug)]
pub struct PinQuirk {
    pub codec: u32,
    pub vendor: u16,
    pub board: &'static str,
    pub pins: &'static [(u8, u32)],
    pub fixup: &'static Fixup,
}

/// `alc882_pin_fixup_tbl` (ALC1220 boards whose subsystem device IDs vary).
pub const PIN_QUIRKS: &[PinQuirk] = &[
    PinQuirk {
        codec: 0x10ec_1220,
        vendor: 0x1043,
        board: "ASUS (ALC1220)",
        pins: &[
            (0x14, 0x0101_4010),
            (0x15, 0x0101_1012),
            (0x16, 0x0101_6011),
            (0x18, 0x01a1_9040),
            (0x19, 0x02a1_9050),
            (0x1a, 0x0181_304f),
            (0x1b, 0x0221_401f),
            (0x1e, 0x0145_6130),
        ],
        fixup: &ALC1220_CLEVO_P950,
    },
    PinQuirk {
        codec: 0x10ec_1220,
        vendor: 0x1462,
        board: "MSI MS-7C35",
        pins: &[
            (0x14, 0x0101_5010),
            (0x15, 0x0101_1012),
            (0x16, 0x0101_1011),
            (0x18, 0x01a1_1040),
            (0x19, 0x02a1_9050),
            (0x1a, 0x0181_104f),
            (0x1b, 0x0221_401f),
            (0x1e, 0x0145_1130),
        ],
        fixup: &ALC1220_CLEVO_P950,
    },
];

/// Pins whose configuration [`by_pins`] may compare, for this codec — the
/// driver reads only these before deciding.
pub fn pin_quirk_pins(codec_id: u32) -> impl Iterator<Item = u8> {
    PIN_QUIRKS
        .iter()
        .filter(move |p| p.codec == codec_id)
        .flat_map(|p| p.pins.iter().map(|&(pin, _)| pin))
}

/// The fix-up for a board by the firmware's pin configurations.
#[must_use]
pub fn by_pins(codec_id: u32, ssid: u32, config: impl Fn(u8) -> u32) -> Option<&'static PinQuirk> {
    let vendor = (ssid >> 16) as u16;
    PIN_QUIRKS
        .iter()
        .find(|p| p.codec == codec_id && p.vendor == vendor && p.pins.iter().all(|&(pin, c)| config(pin) == c))
}

/// The subsystem ID to look quirks up by: the codec's own (what the board
/// firmware wrote into the AFG), the controller's PCI one when the codec
/// has none.
#[must_use]
pub const fn pick_ssid(codec: u32, pci: u32) -> u32 {
    if codec == 0 || codec == u32::MAX || codec & 0xffff_0000 == 0 { pci } else { codec }
}

/// Role of an output pin, from its default device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Speaker,
    LineOut,
    Headphone,
}

/// Output jacks as the codec sees them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outputs {
    /// Some speaker pin exists.
    pub speakers: bool,
    /// Some line-out pin exists.
    pub line_outs: bool,
    /// Some headphone pin can report a plug.
    pub detect_hp: bool,
    /// Some line-out pin can report a plug.
    pub detect_lo: bool,
}

/// What is plugged in now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plugged {
    pub headphones: bool,
    pub line_out: bool,
}

/// Linux `hda_generic` auto-mute with its defaults: speakers go quiet when
/// headphones (or, with no headphone jack sense, a detected line-out) are
/// in; line-outs go quiet when headphones are in — on desktops that is the
/// rear green jack muted by the front headphone jack, as Windows does.
/// `true` — this output is muted.
#[must_use]
pub const fn automute(role: Role, outputs: Outputs, plugged: Plugged) -> bool {
    let detect_lo = outputs.line_outs && outputs.speakers && outputs.detect_lo;
    match role {
        Role::Headphone => false,
        Role::Speaker => {
            (outputs.detect_hp && plugged.headphones) || (detect_lo && plugged.line_out)
        }
        Role::LineOut => outputs.detect_hp && plugged.headphones,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codecs_by_family() {
        assert_eq!(codec(0x10ec_0897).map(|c| (c.name, c.family)), Some(("ALC897", Family::Alc662)));
        assert_eq!(codec(0x10ec_1220).map(|c| (c.name, c.family)), Some(("ALC1220", Family::Alc882)));
        assert_eq!(codec(0x10ec_0900).map(|c| c.name), Some("ALC1150"));
        assert_eq!(codec(0x10ec_0256).map(|c| c.family), Some(Family::Alc269));
        // ALC236 has two IDs.
        assert_eq!(codec(0x10ec_0230).map(|c| c.name), Some("ALC236"));
        assert_eq!(codec(0x8086_2812), None);
        let mut ids: [u32; CODECS.len()] = [0; CODECS.len()];
        for (i, c) in CODECS.iter().enumerate() {
            ids[i] = c.0;
        }
        ids.sort_unstable();
        assert!(ids.windows(2).all(|w| w[0] != w[1]), "duplicate codec ID");
    }

    #[test]
    fn eapd_coefficients() {
        assert_eq!(eapd_coefs(0x10ec_0897, 0), &[upd!(0x7, 1 << 5, 0)]);
        assert_eq!(eapd_coefs(0x10ec_1220, 0), &[upd!(0x7, 1 << 1, 0)]);
        assert_eq!(eapd_coefs(0x10ec_0900, 0), &[upd!(0x7, 1 << 1, 0)]);
        assert_eq!(eapd_coefs(0x10ec_0256, 0), &[upd!(0x10, 1 << 9, 0)]);
        // Fall-through chain of ALC295.
        assert_eq!(eapd_coefs(0x10ec_0295, 0).len(), 3);
        // Revision-dependent ones.
        assert_eq!(eapd_coefs(0x10ec_0269, 0x0010), &[upd!(0xd, 0, 1 << 14)]);
        assert!(eapd_coefs(0x10ec_0269, 0x0040).is_empty());
        assert!(eapd_coefs(0x10ec_0662, 0x0020).is_empty());
        assert_eq!(eapd_coefs(0x10ec_0662, 0x0030), &[upd!(0x4, 1 << 10, 0)]);
        assert!(eapd_coefs(0x10ec_0887, 0).is_empty());
        // Clearing a bit keeps the rest.
        assert_eq!(upd!(0x7, 1 << 5, 0).apply(0xffff), 0xffdf);
        assert_eq!(wr!(0x8, 0x4ab7).apply(0x1234), 0x4ab7);
        assert!(!wr!(0x8, 0x4ab7).reads());
        assert_eq!(upd!(0x7, 0, 0x3c3).apply(0x0004), 0x03c7);
    }

    #[test]
    fn quirks_by_ssid_respect_family() {
        let lenovo = by_ssid(0x10ec_0897, 0x17aa_32cb).expect("ThinkCentre M70");
        assert_eq!(lenovo.fixup.pins, &[(0x1a, 0x03a1_1050)]);
        assert_eq!(lenovo.fixup.hp_vref_pin, Some(0x1b));
        // Same SSID on a codec of another family: no fix-up.
        assert!(by_ssid(0x10ec_0256, 0x17aa_32cb).is_none());
        let x570 = by_ssid(0x10ec_1220, 0x1458_a0cd).expect("X570 Aorus Master");
        assert_eq!(x570.fixup.coefs.len(), 4);
        assert_eq!(x570.fixup.conn, &[(0x14, 0x0c), (0x1b, 0x0c)]);
        assert!(by_ssid(0x10ec_0900, 0x1462_cc34).unwrap().fixup.no_automute);
        assert!(by_ssid(0x10ec_1220, 0x1462_7d25).is_none());
        // Unknown codec: nothing.
        assert!(by_ssid(0x1106_4441, 0x1458_a0cd).is_none());
        // No SSID listed twice within a family.
        for (i, a) in QUIRKS.iter().enumerate() {
            for b in &QUIRKS[i + 1..] {
                assert!(!(a.ssid == b.ssid && a.family == b.family), "{} twice", a.board);
            }
        }
    }

    #[test]
    fn fixups_are_well_formed() {
        for quirk in QUIRKS {
            let f = quirk.fixup;
            assert!(!f.name.is_empty());
            for &(pin, config) in f.pins {
                assert!((0x12..=0x21).contains(&pin) || pin == 0x13, "{}: pin {pin:#x}", f.name);
                // Every override names a device kind Linux knows (0..=0xf) and a port.
                assert!(config >> 30 <= 3);
            }
            for coef in f.coefs {
                assert!(coef.index < 0x80);
            }
        }
        // Headset mic overrides really are microphones.
        assert_eq!((ALC255_MIC_NO_PRESENCE.pins[0].1 >> 20) & 0xf, 0xa);
        assert_eq!((ALC897_HEADSET_MIC_PIN.pins[0].1 >> 20) & 0xf, 0xa);
        // The ASRock override disconnects (port «none»).
        assert!(ALC892_ASROCK_MOBO.pins.iter().all(|&(_, c)| c >> 30 == 1));
    }

    #[test]
    fn pin_quirks_need_every_pin() {
        let asus = PIN_QUIRKS[0];
        let config = |pin: u8| asus.pins.iter().find(|&&(p, _)| p == pin).map_or(0x4000_0000, |&(_, c)| c);
        assert!(by_pins(0x10ec_1220, 0x1043_86c7, config).is_some());
        // Another vendor: no.
        assert!(by_pins(0x10ec_1220, 0x1462_86c7, config).is_none());
        // One pin differs: no.
        let almost = |pin: u8| if pin == 0x1e { 0x4000_0000 } else { config(pin) };
        assert!(by_pins(0x10ec_1220, 0x1043_86c7, almost).is_none());
        assert_eq!(pin_quirk_pins(0x10ec_1220).count(), 16);
        assert_eq!(pin_quirk_pins(0x10ec_0897).count(), 0);
    }

    #[test]
    fn ssid_choice() {
        assert_eq!(pick_ssid(0x17aa_32cb, 0x1462_7d25), 0x17aa_32cb);
        assert_eq!(pick_ssid(0, 0x1462_7d25), 0x1462_7d25);
        assert_eq!(pick_ssid(u32::MAX, 0x1462_7d25), 0x1462_7d25);
        assert_eq!(pick_ssid(0x0000_0001, 0x1462_7d25), 0x1462_7d25);
    }

    #[test]
    fn automute_rules() {
        let laptop = Outputs { speakers: true, line_outs: false, detect_hp: true, detect_lo: false };
        let none = Plugged::default();
        let hp = Plugged { headphones: true, line_out: false };
        assert!(!automute(Role::Speaker, laptop, none));
        assert!(automute(Role::Speaker, laptop, hp));
        assert!(!automute(Role::Headphone, laptop, hp));

        // Desktop: rear line-out + front headphones.
        let desktop = Outputs { speakers: false, line_outs: true, detect_hp: true, detect_lo: true };
        assert!(!automute(Role::LineOut, desktop, none));
        assert!(automute(Role::LineOut, desktop, hp));

        // Headphone jack without presence detection: nothing is ever muted.
        let blind = Outputs { speakers: true, line_outs: true, detect_hp: false, detect_lo: false };
        assert!(!automute(Role::Speaker, blind, hp));
        assert!(!automute(Role::LineOut, blind, hp));

        // Speakers + detected line-out: a plugged line-out mutes speakers.
        let both = Outputs { speakers: true, line_outs: true, detect_hp: false, detect_lo: true };
        assert!(automute(Role::Speaker, both, Plugged { headphones: false, line_out: true }));
        assert!(!automute(Role::LineOut, both, Plugged { headphones: false, line_out: true }));
    }
}
