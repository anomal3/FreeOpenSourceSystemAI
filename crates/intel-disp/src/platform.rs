//! Platform by PCI device ID (`i915_pciids.h`, Linux 6.12).

/// South display family: decides the DDC pin map and the hotplug bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pch {
    /// Display inside the SoC (Broxton, Gemini Lake): pins as in the VBT.
    None,
    /// Sunrise Point (Skylake, Kaby Lake).
    Spt,
    /// Cannon Point / Comet Point (Coffee Lake, Whiskey Lake, Comet Lake).
    Cnp,
    /// Ice Point / Jasper Point (Ice Lake, Jasper Lake, Elkhart Lake).
    Icp,
    /// Tiger Point (Tiger Lake, Rocket Lake).
    Tgp,
    /// Alder Point (Alder Lake, Raptor Lake).
    Adp,
}

/// A known platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Platform {
    pub name: &'static str,
    /// Linux `DISPLAY_VER`: 9 (SKL…CML), 10 (GLK), 11 (ICL/EHL/JSL), 12
    /// (TGL/RKL/ADL-S/RPL-S/DG1), 13 (ADL-P/ADL-N/RPL-P/RPL-U).
    pub display: u8,
    pub pch: Pch,
    pub kind: Kind,
}

/// Platforms that differ in port numbering and pin maps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Skl,
    Bxt,
    Glk,
    Kbl,
    Cfl,
    Cml,
    Icl,
    Ehl,
    Tgl,
    Rkl,
    Dg1,
    AdlS,
    AdlP,
}

const SKL: &[u16] = &[
    0x1906, 0x1913, 0x190E, 0x1915, 0x1902, 0x190A, 0x190B, 0x1917, 0x1916, 0x1921, 0x191E, 0x1912, 0x191A, 0x191B,
    0x191D, 0x1923, 0x1926, 0x1927, 0x192A, 0x192B, 0x192D, 0x1932, 0x193A, 0x193B, 0x193D,
];
const BXT: &[u16] = &[0x0A84, 0x1A84, 0x1A85, 0x5A84, 0x5A85];
const GLK: &[u16] = &[0x3184, 0x3185];
const KBL: &[u16] = &[
    0x5906, 0x5913, 0x590E, 0x5915, 0x5902, 0x5908, 0x590A, 0x590B, 0x5916, 0x5921, 0x591E, 0x5912, 0x5917, 0x591A,
    0x591B, 0x591D, 0x5926, 0x5923, 0x5927, 0x593B, 0x591C, 0x87C0,
];
const CFL: &[u16] = &[
    0x3E90, 0x3E93, 0x3E99, 0x3E91, 0x3E92, 0x3E96, 0x3E98, 0x3E9A, 0x3E9C, 0x3E94, 0x3E9B, 0x3EA9, 0x3EA5, 0x3EA6,
    0x3EA7, 0x3EA8, 0x87CA,
];
const WHL: &[u16] = &[0x3EA1, 0x3EA4, 0x3EA0, 0x3EA3, 0x3EA2];
const CML: &[u16] = &[
    0x9BA2, 0x9BA4, 0x9BA5, 0x9BA8, 0x9BC2, 0x9BC4, 0x9BC5, 0x9BC6, 0x9BC8, 0x9BE6, 0x9BF6, 0x9B21, 0x9BAA, 0x9BAC,
    0x9B41, 0x9BCA, 0x9BCC,
];
const ICL: &[u16] = &[
    0x8A50, 0x8A52, 0x8A53, 0x8A54, 0x8A56, 0x8A57, 0x8A58, 0x8A59, 0x8A5A, 0x8A5B, 0x8A5C, 0x8A70, 0x8A71, 0x8A51,
    0x8A5D,
];
const EHL: &[u16] = &[0x4541, 0x4551, 0x4555, 0x4557, 0x4570, 0x4571];
const JSL: &[u16] = &[0x4E51, 0x4E55, 0x4E57, 0x4E61, 0x4E71];
const TGL: &[u16] = &[0x9A60, 0x9A68, 0x9A70, 0x9A40, 0x9A49, 0x9A59, 0x9A78, 0x9AC0, 0x9AC9, 0x9AD9, 0x9AF8];
const RKL: &[u16] = &[0x4C80, 0x4C8A, 0x4C8B, 0x4C8C, 0x4C90, 0x4C9A];
const DG1: &[u16] = &[0x4905, 0x4906, 0x4907, 0x4908, 0x4909];
const ADLS: &[u16] = &[0x4680, 0x4682, 0x4688, 0x468A, 0x468B, 0x4690, 0x4692, 0x4693];
const RPLS: &[u16] = &[0xA780, 0xA781, 0xA782, 0xA783, 0xA788, 0xA789, 0xA78A, 0xA78B];
const ADLP: &[u16] = &[
    0x46A0, 0x46A1, 0x46A2, 0x46A3, 0x46A6, 0x46A8, 0x46AA, 0x462A, 0x4626, 0x4628, 0x46B0, 0x46B1, 0x46B2, 0x46B3,
    0x46C0, 0x46C1, 0x46C2, 0x46C3,
];
const ADLN: &[u16] = &[0x46D0, 0x46D1, 0x46D2, 0x46D3, 0x46D4];
const RPLU: &[u16] = &[0xA721, 0xA7A1, 0xA7A9, 0xA7AC, 0xA7AD];
const RPLP: &[u16] = &[0xA720, 0xA7A0, 0xA7A8, 0xA7AA, 0xA7AB];

const TABLE: &[(&[u16], Platform)] = &[
    (SKL, Platform { name: "Skylake", display: 9, pch: Pch::Spt, kind: Kind::Skl }),
    (BXT, Platform { name: "Broxton/Apollo Lake", display: 9, pch: Pch::None, kind: Kind::Bxt }),
    (GLK, Platform { name: "Gemini Lake", display: 10, pch: Pch::None, kind: Kind::Glk }),
    (KBL, Platform { name: "Kaby Lake", display: 9, pch: Pch::Spt, kind: Kind::Kbl }),
    (CFL, Platform { name: "Coffee Lake", display: 9, pch: Pch::Cnp, kind: Kind::Cfl }),
    (WHL, Platform { name: "Whiskey Lake", display: 9, pch: Pch::Cnp, kind: Kind::Cfl }),
    (CML, Platform { name: "Comet Lake", display: 9, pch: Pch::Cnp, kind: Kind::Cml }),
    (ICL, Platform { name: "Ice Lake", display: 11, pch: Pch::Icp, kind: Kind::Icl }),
    (EHL, Platform { name: "Elkhart Lake", display: 11, pch: Pch::Icp, kind: Kind::Ehl }),
    (JSL, Platform { name: "Jasper Lake", display: 11, pch: Pch::Icp, kind: Kind::Ehl }),
    (TGL, Platform { name: "Tiger Lake", display: 12, pch: Pch::Tgp, kind: Kind::Tgl }),
    (RKL, Platform { name: "Rocket Lake", display: 12, pch: Pch::Tgp, kind: Kind::Rkl }),
    (DG1, Platform { name: "DG1", display: 12, pch: Pch::Tgp, kind: Kind::Dg1 }),
    (ADLS, Platform { name: "Alder Lake-S", display: 12, pch: Pch::Adp, kind: Kind::AdlS }),
    (RPLS, Platform { name: "Raptor Lake-S", display: 12, pch: Pch::Adp, kind: Kind::AdlS }),
    (ADLP, Platform { name: "Alder Lake-P", display: 13, pch: Pch::Adp, kind: Kind::AdlP }),
    (ADLN, Platform { name: "Alder Lake-N", display: 13, pch: Pch::Adp, kind: Kind::AdlP }),
    (RPLU, Platform { name: "Raptor Lake-U", display: 13, pch: Pch::Adp, kind: Kind::AdlP }),
    (RPLP, Platform { name: "Raptor Lake-P", display: 13, pch: Pch::Adp, kind: Kind::AdlP }),
];

/// The platform of an Intel graphics device (vendor `8086`), Gen9 and later.
#[must_use]
pub fn identify(device: u16) -> Option<Platform> {
    TABLE.iter().find(|(ids, _)| ids.contains(&device)).map(|&(_, p)| p)
}

impl Platform {
    /// `dvo_port_to_port`: the `enum port` (0 = A … 8 = I) a VBT DVO port
    /// value means on this platform.
    #[must_use]
    pub fn port_of_dvo(&self, dvo: u8) -> Option<u8> {
        use crate::vbt::dvo::*;
        let pairs: &[(u8, &[u8])] = match self.kind {
            Kind::Rkl | Kind::Dg1 => &[(0, &[HDMIA, DPA]), (1, &[HDMIB, DPB]), (3, &[HDMIC, DPC]), (4, &[HDMID, DPD])],
            Kind::AdlS => &[(0, &[HDMIA, DPA]), (3, &[HDMIB, DPB]), (4, &[HDMIC, DPC]), (5, &[HDMID, DPD]), (6, &[HDMIE, DPE])],
            Kind::AdlP => &[
                (0, &[HDMIA, DPA]),
                (1, &[HDMIB, DPB]),
                (2, &[HDMIC, DPC]),
                (7, &[HDMID, DPD]),
                (8, &[HDMIE, DPE]),
                (3, &[HDMIF, DPF]),
                (4, &[HDMIG, DPG]),
                (5, &[HDMIH, DPH]),
                (6, &[HDMII, DPI]),
            ],
            _ => &[
                (0, &[HDMIA, DPA]),
                (1, &[HDMIB, DPB]),
                (2, &[HDMIC, DPC]),
                (3, &[HDMID, DPD]),
                (4, &[HDMIE, DPE, CRT]),
                (5, &[HDMIF, DPF]),
                (6, &[HDMIG, DPG]),
                (7, &[HDMIH, DPH]),
                (8, &[HDMII, DPI]),
            ],
        };
        if let Some(&(port, _)) = pairs.iter().find(|(_, dvos)| dvos.contains(&dvo)) {
            return Some(port);
        }
        // DSI on display 11+: MIPI A → A, MIPI C → B.
        match dvo {
            MIPIA if self.display >= 11 => Some(0),
            MIPIC if self.display >= 11 => Some(1),
            _ => None,
        }
    }

    /// `map_ddc_pin`: the GMBUS pin a VBT DDC pin value means here. `None`
    /// — the board's value has no pin on this platform.
    #[must_use]
    pub fn gmbus_pin(&self, vbt_pin: u8) -> Option<u8> {
        // (VBT value, GMBUS pin) pairs — Linux's `*_ddc_pin_map` arrays read backwards.
        let map: &[(u8, u8)] = match (self.kind, self.pch) {
            (Kind::AdlP, _) => &[(1, 1), (2, 2), (3, 9), (4, 10), (5, 11), (6, 12)],
            (Kind::AdlS, _) => &[(1, 1), (2, 9), (3, 10), (4, 11), (5, 12)],
            (Kind::Dg1, _) => return (vbt_pin != 0).then_some(vbt_pin),
            (Kind::Rkl, Pch::Tgp) => &[(1, 1), (2, 2), (3, 9), (4, 10)],
            (_, Pch::Icp | Pch::Tgp) => &[(1, 1), (2, 2), (3, 3), (4, 9), (5, 10), (6, 11), (7, 12), (8, 13), (9, 14)],
            (_, Pch::Cnp) => &[(1, 1), (2, 2), (3, 4), (4, 3)],
            _ => return (vbt_pin != 0).then_some(vbt_pin),
        };
        map.iter().find(|&&(vbt, _)| vbt == vbt_pin).map(|&(_, gmbus)| gmbus)
    }

    /// `map_aux_ch`: the AUX channel index (`DP_AUX_CH_CTL(ch)`) of a VBT AUX
    /// value; with no value in the VBT, the port's own channel.
    #[must_use]
    pub fn aux_channel(&self, vbt_aux: u8, port: u8) -> Option<u8> {
        let map: &[(u8, u8)] = match self.kind {
            Kind::Rkl | Kind::Dg1 => &[(0x40, 0), (0x10, 1), (0x20, 3), (0x30, 4)],
            Kind::AdlS => &[(0x40, 0), (0x10, 3), (0x20, 4), (0x30, 5), (0x50, 6)],
            Kind::AdlP => &[
                (0x40, 0),
                (0x10, 1),
                (0x20, 2),
                (0x30, 7),
                (0x50, 8),
                (0x60, 3),
                (0x70, 4),
                (0x80, 5),
                (0x90, 6),
            ],
            _ => &[(0x40, 0), (0x10, 1), (0x20, 2), (0x30, 3), (0x50, 4), (0x60, 5), (0x70, 6), (0x80, 7), (0x90, 8)],
        };
        if vbt_aux == 0 {
            // SKL-class port E rides on AUX A.
            if self.display <= 10 && port == 4 {
                return Some(0);
            }
            return Some(port);
        }
        map.iter().find(|&&(v, _)| v == vbt_aux).map(|&(_, ch)| ch)
    }

    /// Transcoders whose `TRANS_DDI_FUNC_CTL` exists: offsets of the
    /// transcoder blocks with a name. SKL…ICL have the eDP transcoder, TGL+
    /// a fourth one (`D`) instead.
    #[must_use]
    pub fn transcoders(&self) -> &'static [(char, usize)] {
        if self.display >= 12 {
            &[('A', 0x60000), ('B', 0x61000), ('C', 0x62000), ('D', 0x63000)]
        } else {
            &[('A', 0x60000), ('B', 0x61000), ('C', 0x62000), ('E', 0x6F000)]
        }
    }

    /// Hotplug status bits of a port: `(SDEISR mask, GEN8_DE_PORT_ISR mask,
    /// GEN11_DE_HPD_ISR mask)`. Best effort for the remapped-port platforms
    /// (RKL, ADL-S, ADL-P), exact for SPT/CNP/ICP/TGP layouts.
    #[must_use]
    pub fn hpd_bits(&self, port: u8) -> (u32, u32, u32) {
        match self.pch {
            Pch::None => (0, if port <= 2 { 1 << (3 + port) } else { 0 }, 0),
            Pch::Spt | Pch::Cnp => match port {
                0 => (0, 1 << 3, 0),
                1 => (1 << 21, 0, 0),
                2 => (1 << 22, 0, 0),
                3 => (1 << 23, 0, 0),
                4 => (1 << 25, 0, 0),
                _ => (0, 0, 0),
            },
            Pch::Icp | Pch::Tgp | Pch::Adp => {
                // Combo PHY ports first, Type-C after.
                let (combo, first_tc) = match self.kind {
                    Kind::Icl => (2, 2),
                    Kind::Ehl => (4, 4),
                    Kind::Rkl | Kind::Dg1 | Kind::AdlS => (9, 9),
                    _ => (3, 3),
                };
                if port < combo {
                    let pin = match (self.kind, port) {
                        // Remapped: TC1.. on these platforms take HPD C, D…
                        (Kind::Rkl | Kind::Dg1, 3) => 2,
                        (Kind::Rkl | Kind::Dg1, 4) => 3,
                        (Kind::AdlS, p) if p >= 3 => p - 2,
                        (_, p) => p,
                    };
                    (if pin < 8 { 1 << (16 + pin) } else { 0 }, 0, 0)
                } else if port >= first_tc && port < first_tc + 6 {
                    let tc = port - first_tc;
                    (1 << (24 + tc), 0, (1 << (16 + tc)) | (1 << tc))
                } else {
                    (0, 0, 0)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert_eq!(identify(0x5912).map(|p| (p.name, p.display)), Some(("Kaby Lake", 9)));
        assert_eq!(identify(0x3E92).map(|p| p.pch), Some(Pch::Cnp));
        assert_eq!(identify(0x9A49).map(|p| (p.name, p.display)), Some(("Tiger Lake", 12)));
        assert_eq!(identify(0x4680).map(|p| p.kind), Some(Kind::AdlS));
        assert_eq!(identify(0xA7A0).map(|p| p.display), Some(13));
        assert_eq!(identify(0x3184).map(|p| p.display), Some(10));
        // Haswell / Broadwell stay with the old driver.
        assert_eq!(identify(0x0416), None);
        assert_eq!(identify(0x1616), None);
        // No ID in two platforms.
        for (i, (a, _)) in TABLE.iter().enumerate() {
            for (b, _) in &TABLE[i + 1..] {
                assert!(a.iter().all(|id| !b.contains(id)));
            }
        }
    }

    #[test]
    fn ports_by_platform() {
        use crate::vbt::dvo::*;
        let kbl = identify(0x5912).unwrap();
        assert_eq!(kbl.port_of_dvo(HDMIB), Some(1));
        assert_eq!(kbl.port_of_dvo(DPD), Some(3));
        assert_eq!(kbl.port_of_dvo(CRT), Some(4));
        let rkl = identify(0x4C8A).unwrap();
        assert_eq!(rkl.port_of_dvo(DPC), Some(3));
        assert_eq!(rkl.port_of_dvo(HDMIE), None);
        let adls = identify(0x4680).unwrap();
        assert_eq!(adls.port_of_dvo(HDMIB), Some(3));
        let adlp = identify(0x46A6).unwrap();
        assert_eq!(adlp.port_of_dvo(DPD), Some(7));
        assert_eq!(adlp.port_of_dvo(DPF), Some(3));
        assert_eq!(adlp.port_of_dvo(MIPIA), Some(0));
        assert_eq!(kbl.port_of_dvo(MIPIA), None);
    }

    #[test]
    fn ddc_pins() {
        let kbl = identify(0x5912).unwrap();
        assert_eq!(kbl.gmbus_pin(5), Some(5)); // SPT: as in the VBT (DPB)
        let cfl = identify(0x3E92).unwrap();
        assert_eq!(cfl.gmbus_pin(3), Some(4));
        assert_eq!(cfl.gmbus_pin(4), Some(3));
        let tgl = identify(0x9A49).unwrap();
        assert_eq!(tgl.gmbus_pin(4), Some(9));
        assert_eq!(tgl.gmbus_pin(1), Some(1));
        let rkl = identify(0x4C8A).unwrap();
        assert_eq!(rkl.gmbus_pin(3), Some(9));
        let adls = identify(0x4680).unwrap();
        assert_eq!(adls.gmbus_pin(2), Some(9));
        assert_eq!(adls.gmbus_pin(9), None);
        let adlp = identify(0x46A6).unwrap();
        assert_eq!(adlp.gmbus_pin(6), Some(12));
    }

    #[test]
    fn aux_channels() {
        let kbl = identify(0x5912).unwrap();
        assert_eq!(kbl.aux_channel(0x10, 1), Some(1));
        assert_eq!(kbl.aux_channel(0, 4), Some(0)); // port E on AUX A
        assert_eq!(kbl.aux_channel(0, 2), Some(2));
        let adlp = identify(0x46A6).unwrap();
        assert_eq!(adlp.aux_channel(0x60, 3), Some(3));
        assert_eq!(adlp.aux_channel(0x30, 7), Some(7));
        let adls = identify(0x4680).unwrap();
        assert_eq!(adls.aux_channel(0x10, 3), Some(3));
        assert_eq!(adls.aux_channel(0x99, 3), None);
    }

    #[test]
    fn hotplug_bits() {
        let kbl = identify(0x5912).unwrap();
        assert_eq!(kbl.hpd_bits(0), (0, 1 << 3, 0));
        assert_eq!(kbl.hpd_bits(1), (1 << 21, 0, 0));
        let tgl = identify(0x9A49).unwrap();
        assert_eq!(tgl.hpd_bits(1), (1 << 17, 0, 0));
        assert_eq!(tgl.hpd_bits(3), (1 << 24, 0, (1 << 16) | 1));
        let icl = identify(0x8A52).unwrap();
        assert_eq!(icl.hpd_bits(2).0, 1 << 24);
    }
}
