// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Why a card has no driver (21.12). A friend's Sony VAIO showed Broadcom
//! BCM43142 (`14e4:4365`, subsystem `105b:e071`) as plain "no driver", and
//! `drvd` took it for the BCM4365 of brcmfmac: Linux names `14e4:4365` in
//! `brcmf_pcie_devid_table` only with the subsystem `14e4:4365`
//! (`BRCMF_PCIE_DEVICE_SUB`). Two kinds of Broadcom cards:
//!
//! * **no open driver at all** - only Broadcom's closed `wl` (broadcom-sta)
//!   runs them: BCM43142 `14e4:4365` (any subsystem but `14e4:4365`), BCM4352
//!   `14e4:43b1`, BCM4360 `14e4:43a0`. Neither b43, nor brcmsmac, nor brcmfmac
//!   of Linux claims them (`bcma` takes the bus of 4365/43a0/43b1 and finds no
//!   802.11 core driver);
//! * **an open Linux driver exists, FossAi has not ported it** - b43 (4311,
//!   4312, 4315, 4318, 4319, 4320, 4324, 4325, 4321 `4328`-`432a`, 4322
//!   `432b`-`432d`, 4331, 43227 `4358`, 43228 `4359`, 43217 `43a9`, 43131
//!   `43aa`); most of them `wl` runs too.
//!
//! brcmsmac (4313 `4727`/`4313`, 43224 `4353`/`0576`/`a8d8`, 43225 `4357`)
//! is in the Wi-Fi host since 21.12 (package `ldhost-wifi`) - those cards are
//! not here. The closed `wl` comes as the non-free network component
//! `broadcom-wl` (21.12): [`wl_runs`] - the device manager offers it.
//!
//! BCM4365 with the subsystem `14e4:4365` and BCM4355 (`14e4:4355` with
//! `14e4:4355`) are brcmfmac's: the packages name them as `vvvv:dddd/ssss:ssss`
//! (`fpk::Drive`).

/// Why the card has no driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// No open driver exists; only the closed Broadcom `wl` runs the card.
    ClosedOnly,
    /// An open Linux driver exists (its name), and `wl` runs the card too.
    OpenAndWl(&'static str),
    /// An open Linux driver exists (its name); `wl` does not know the card.
    Open(&'static str),
}

/// `(vendor, device, the subsystem under which the id is another, supported
/// card, support)`.
static CARDS: &[(u16, u16, Option<(u16, u16)>, Support)] = &[
    (0x14e4, 0x4365, Some((0x14e4, 0x4365)), Support::ClosedOnly),
    (0x14e4, 0x43a0, None, Support::ClosedOnly),
    (0x14e4, 0x43b1, None, Support::ClosedOnly),
    (0x14e4, 0x4311, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x4312, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x4315, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x4318, None, Support::Open("b43")),
    (0x14e4, 0x4319, None, Support::Open("b43")),
    (0x14e4, 0x4320, None, Support::Open("b43")),
    (0x14e4, 0x4324, None, Support::Open("b43")),
    (0x14e4, 0x4325, None, Support::Open("b43")),
    (0x14e4, 0x4328, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x4329, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x432a, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x432b, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x432c, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x432d, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x4331, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x4358, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x4359, None, Support::OpenAndWl("b43")),
    (0x14e4, 0x43a9, None, Support::Open("b43")),
    (0x14e4, 0x43aa, None, Support::Open("b43")),
];

/// What is known about a card without a driver; `None` - nothing special.
#[must_use]
pub fn support(vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> Option<Support> {
    CARDS
        .iter()
        .find(|(v, d, other, _)| *v == vendor && *d == device && other.map_or(true, |other| subsystem != Some(other)))
        .map(|(.., support)| *support)
}

/// No open driver runs this card (`drvd` does not start a package that names
/// the id without a subsystem for it).
#[must_use]
pub fn closed_only(vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> bool {
    support(vendor, device, subsystem) == Some(Support::ClosedOnly)
}

/// The closed Broadcom `wl` runs this card (the non-free network component
/// `broadcom-wl`, 21.12): the device manager offers to install it.
#[must_use]
pub fn wl_runs(vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> bool {
    matches!(support(vendor, device, subsystem), Some(Support::ClosedOnly | Support::OpenAndWl(_)))
}

/// Words for the device manager: why there is no driver.
#[must_use]
pub fn note(vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> Option<&'static str> {
    Some(match support(vendor, device, subsystem)? {
        Support::ClosedOnly => {
            "Открытого драйвера для этой карты нет нигде, и в Linux тоже: её обслуживает только несвободный драйвер Broadcom wl. Есть несвободный компонент Broadcom wl: Параметры › Приложения › Сетевые компоненты"
        }
        Support::OpenAndWl(_) => {
            "Открытый драйвер Linux (b43) для этой карты есть, но в FossAi его пока нет. Есть несвободный компонент Broadcom wl: Параметры › Приложения › Сетевые компоненты"
        }
        Support::Open(_) => "Открытый драйвер Linux (b43) для этой карты есть, но в FossAi его пока нет",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bcm43142_has_no_open_driver_but_bcm4365_has() {
        // Sony VAIO (21.12).
        assert!(closed_only(0x14e4, 0x4365, Some((0x105b, 0xe071))));
        assert!(closed_only(0x14e4, 0x4365, None));
        // The same id with the subsystem of brcmfmac's table.
        assert!(!closed_only(0x14e4, 0x4365, Some((0x14e4, 0x4365))));
        assert_eq!(support(0x14e4, 0x4365, Some((0x14e4, 0x4365))), None);
        assert!(closed_only(0x14e4, 0x43b1, Some((0x1028, 0x0019))));
        assert!(closed_only(0x14e4, 0x43a0, None));
    }

    #[test]
    fn b43_cards_are_not_closed() {
        for device in [0x4311, 0x4315, 0x4331, 0x4359, 0x43a9, 0x43aa] {
            assert!(!closed_only(0x14e4, device, None), "{device:04x}");
            assert!(note(0x14e4, device, None).is_some_and(|text| text.contains("Открытый")));
        }
        assert!(note(0x14e4, 0x4365, Some((0x105b, 0xe071))).is_some_and(|text| text.contains("Broadcom wl")));
        // wl: the closed-only cards and b43's that it runs; not 43217/43131.
        assert!(wl_runs(0x14e4, 0x4365, Some((0x105b, 0xe071))));
        assert!(wl_runs(0x14e4, 0x4331, None));
        assert!(!wl_runs(0x14e4, 0x43a9, None));
        assert!(!wl_runs(0x14e4, 0x4365, Some((0x14e4, 0x4365))));
    }

    #[test]
    fn brcmsmac_cards_have_a_driver_now() {
        // 21.12: brcmsmac is in the Wi-Fi host - nothing to explain.
        for device in [0x4313, 0x4727, 0x4353, 0x4357, 0x0576, 0xa8d8] {
            assert_eq!(support(0x14e4, device, None), None, "{device:04x}");
            assert!(!wl_runs(0x14e4, device, None));
        }
        // brcmfmac's own cards and unknown ones: nothing to say.
        assert_eq!(note(0x14e4, 0x43a3, None), None);
        assert_eq!(note(0x10ec, 0x5209, None), None);
    }

    #[test]
    fn realtek_card_readers_have_a_driver_now() {
        // 22.12: the Sony VAIO's RTS5209 and the other Realtek PCIe readers
        // are rtsx_pci's in the storage host (package `ldhost-storage`): no
        // "no driver" note for any of them.
        for device in [0x5209, 0x5227, 0x5228, 0x5229, 0x522a, 0x5249, 0x524a, 0x525a, 0x5260, 0x5261, 0x5287, 0x5289] {
            assert_eq!(support(0x10ec, device, None), None, "{device:04x}");
            assert_eq!(note(0x10ec, device, None), None, "{device:04x}");
        }
    }
}
