//! Firmware of the Wi-Fi cards whose drivers of Linux run in the driver host,
//! other than Intel (20.12.2026): package `ldhost-wifi-firmware`.
//!
//! Intel's firmware is the package `wifi-iwlwifi` (`iwlfw.rs`, shared with the
//! native driver). Here: what the other Wi-Fi modules of `linux/MODULES.wifi`
//! name with `MODULE_FIRMWARE` - rtw88 (`rtw88/*`) and rtw89 (`rtw89/*`, 20.12),
//! both under `LICENCE.rtlwifi_firmware.txt`, and mt76 (`mediatek/*`, 20.12:
//! mt7921e - MT7921/MT7920/MT7922, mt7925e - MT7925) under `LICENCE.mediatek`,
//! ath10k (`ath10k/*`, 21.12: QCA6174 hw3.x, QCA9377, QCA988X) under
//! `LICENSE.QualcommAtheros_ath10k`, rtlwifi (`rtlwifi/*`, 21.12: RTL8188EE,
//! RTL8192CE/DE/EE/SE, RTL8723AE/BE, RTL8821AE/8812AE) under
//! `LICENCE.rtlwifi_firmware.txt` (names WHENCE only links: [`LINKS`]), and
//! the older Intel cards of iwldvm (`intel/iwlwifi/iwlwifi-<chip>-<api>.ucode`,
//! 21.12: 100/105/135, 1000, 2000/2030, 5000/5150, 6000/6005/6030/6050) under
//! `LICENCE.iwlwifi_firmware` - not in `wifi-iwlwifi`: that package is the
//! native driver's (its list, `drives` and parser are `crates/iwlwifi`, which
//! knows only the MVM cards); the host asks for them by the bare name, so they
//! lie flat in `firmware/` ([`flat`]); and brcmfmac (21.12, `brcm/brcmfmac*-pcie.bin`:
//! BCM4350, 4356, 43570, 4358, 43602, 4366, 4371) under `LICENCE.broadcom_bcm43xx`
//! and `LICENCE.cypress` - Cypress's 4356/43570 images and CLM blobs lie under
//! the `brcm/` names WHENCE links them to ([`flat`]); brcmsmac (21.12,
//! `brcm/bcm43xx-0.fw`, `brcm/bcm43xx_hdr-0.fw`, same licence). A new driver adds its files and licence
//! to [`FILES`] (ath9k needs none).
//! Same tag of linux-firmware as the other packages
//! (`iwlwifi::ids::LINUX_FIRMWARE_TAG`), every file checked by size and
//! SHA-256; only files `WHENCE` marks redistributable.
//!
//! No program, no `drives`: `ldhost-wifi` requires it, and the host's
//! `request_firmware` reads `/opt/ldhost-wifi-firmware/firmware/<name>`
//! (`tools/ldhost/compat/src/mm.c`). Cache: `build/firmware/ldhost-wifi-<tag>/`.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::paths;

/// Package name; the host looks in `/opt/<name>/firmware`.
pub const PACKAGE: &str = "ldhost-wifi-firmware";
/// 8.3 name on the medium.
pub const ESP_NAME: &str = "LDHWIFFW";

/// The files: path in linux-firmware, size, SHA-256 (tag 20261124).
pub const FILES: &[(&str, u64, &str)] = &[
    ("LICENSES/LICENCE.rtlwifi_firmware.txt", 2115, "a61351665b4f264f6c631364f85b907d8f8f41f8b369533ef4021765f9f3b62e"),
    ("rtw88/rtw8723d_fw.bin", 28884, "9c64e079815a333a3f7b731be7cc0be65206ebc883891659dc8ff5ed36a5e2f5"),
    ("rtw88/rtw8821c_fw.bin", 139472, "2ef409bc418549fcf294061dd0cae1fc22fd9da79b60524950b25de18732f3f0"),
    ("rtw88/rtw8822b_fw.bin", 161240, "a72da690597bfa99d8eb6fc2ab090d18d8ad92ac2befd35db1c9e3662d8d8418"),
    ("rtw88/rtw8822c_fw.bin", 202600, "3deecb31210986d98cdbfb000391e08d602a6eee4ffc883969faa2b907ab03ba"),
    ("rtw88/rtw8822c_wow_fw.bin", 145224, "6717fc6ff426a74571ac4f04cd9698fb2f356012c05c58aa64cf21ceb6b958a2"),
    // rtw89 (20.12): the file each chip of v6.12 asks first (`fw_format_max`
    // down to 0: `<base>-N.bin` ... `<base>.bin`); the older formats are not
    // taken - the driver falls back to them only when the newer is missing.
    ("rtw89/rtw8851b_fw.bin", 1164440, "945c854d7cf69dd97bf1da0181b011787d9b3c5d59c47e8b9dbea4eb4eee170b"),
    ("rtw89/rtw8852a_fw.bin", 1428272, "7eb1fe457f5a704b7a4f05a66c67cfa6af2f1142566b640c8e402445d04b0159"),
    ("rtw89/rtw8852b_fw-1.bin", 1245944, "5b68415e3bfe72715d63a70703d4471b04b5475b8ff69cfdc8cdf48233cd5d3a"),
    ("rtw89/rtw8852bt_fw.bin", 1078650, "74aa34f569c809f0ad5be5121f34feba21ebefd7e9c1ae1e38d90fa0f044a331"),
    ("rtw89/rtw8852c_fw-1.bin", 2375560, "95e4226f7a4c2a506a5ea2bb8b6247842dd12fc312639750881c5bfdec7bbec5"),
    ("rtw89/rtw8922a_fw-1.bin", 1583434, "4340bc322912f30f1793bb57a1747c23b15e40db2df628d6687d1ddf722f2828"),
    // mt76 (20.12): the ROM patch and the RAM code (WM) of each chip of v6.12
    // (`mt792x.h`: `MT79xx_ROM_PATCH`, `MT79xx_FIRMWARE_WM`, the same names as
    // `MODULE_FIRMWARE`); MT7920 is an MT7961 with a strap bit (`_1a`).
    ("LICENSES/LICENCE.mediatek", 561, "a90d3f66704d85889945fec5525ea77622549da83aced1aac99828383f8f1805"),
    ("mediatek/WIFI_MT7961_patch_mcu_1_2_hdr.bin", 92192, "a276c06c2b772adb50b86639d33c82824ff4c21d617feb78caea74c040b873f6"),
    ("mediatek/WIFI_RAM_CODE_MT7961_1.bin", 792036, "b94217a951518a9c14095765f367bc5dd7698f2dc033941d6f18fc2ebd6a2ab9"),
    ("mediatek/WIFI_MT7961_patch_mcu_1a_2_hdr.bin", 100384, "a766c4e39815e554c80ce5b1596095ff283a60db93356679fecd6494f71cee23"),
    ("mediatek/WIFI_RAM_CODE_MT7961_1a.bin", 802808, "3edec74ffe341b917e7fa4ddb2b68851411f2416555f10619a5900fa4b141e6c"),
    ("mediatek/WIFI_MT7922_patch_mcu_1_1_hdr.bin", 137632, "5356256c3a361ce6a06165f67cb01b55aecaac0e2f8d2d9cbde6312c4cf1a91c"),
    ("mediatek/WIFI_RAM_CODE_MT7922_1.bin", 1233748, "ae4dab06cc1849682e254fe97183ed093c51382baca9b3f8a00fd6809ab71884"),
    ("mediatek/mt7925/WIFI_MT7925_PATCH_MCU_1_1_hdr.bin", 188192, "67ff85f1a39d1a100a51abd8e2a26edd2f198d7052514b6b8981948b231e5016"),
    ("mediatek/mt7925/WIFI_RAM_CODE_MT7925_1_1.bin", 1390712, "329c0e27f780550789e4eba47452731b1723f69f9e67f525d0e50bf3cd2978ac"),
    // ath10k (21.12): the firmware v6.12 asks for first (firmware-6 .. -2 down,
    // board-2.bin, then board.bin) of the laptop chips QCA6174 hw3.x and
    // QCA9377, and QCA988X; the notices travel with their firmware (WHENCE).
    ("LICENSES/LICENSE.QualcommAtheros_ath10k", 2713, "337a55102138d7baa143ee4a4c6c91693e0113fece35d380b2a12109e8c23b3f"),
    ("ath10k/QCA6174/hw3.0/board-2.bin", 740076, "66e83dde1c9af535df1fcd17c72971a96a263357300e921b358d35a353227d60"),
    ("ath10k/QCA6174/hw3.0/board.bin", 8124, "1a8d225818b46986fc4f615594fbe448fa820618590d6902c8f844bb37cda667"),
    ("ath10k/QCA6174/hw3.0/firmware-6.bin", 706360, "04d3bad5efa3f9fbe3ba53fd3e25fa9b0585ed227eea8111303b4e08861f979d"),
    ("ath10k/QCA6174/hw3.0/notice_ath10k_firmware-6.txt", 53425, "8ce5c6ea0542bf4aac31fc3ae16a39792ad22d0eae4543063fac56fb3380f021"),
    ("ath10k/QCA9377/hw1.0/board-2.bin", 304308, "0fdcc7838f478da81704de88f7b33e28862110c6d5decf7818543f8e37e6cd98"),
    ("ath10k/QCA9377/hw1.0/board.bin", 8124, "127d35d82edb46278f30c448cbca664d755ff0d5fed57b649959cdbc4208c768"),
    ("ath10k/QCA9377/hw1.0/firmware-6.bin", 751436, "8f8b002fccfe81d42238f27dd1f56d189604f180bd4772c7c8e75ae1fef16f01"),
    ("ath10k/QCA9377/hw1.0/notice_ath10k_firmware-6.txt", 53425, "8ce5c6ea0542bf4aac31fc3ae16a39792ad22d0eae4543063fac56fb3380f021"),
    ("ath10k/QCA988X/hw2.0/board.bin", 2116, "5b5b380333c2dd3b6ce67f30e2f7008f4020bf594970d3b464fd8d4a80fcd880"),
    ("ath10k/QCA988X/hw2.0/firmware-5.bin", 249044, "15867031c87f1d7408c1b25fb6419077a1b97de208f2aa58c3266b60e1f8daa2"),
    ("ath10k/QCA988X/hw2.0/notice_ath10k_firmware-5.txt", 15441, "98c0dc5559c1bf5934a29683fdc032e0df834c7197c38bcadd58aafb1a3ee443"),
    // rtlwifi (21.12): every name v6.12 asks for (the chip's variant and its
    // alternative alt_fw_name; RTL8821AE/8812AE also the WoWLAN image, asked
    // for at start), licence LICENCE.rtlwifi_firmware.txt (above, rtw88).
    ("rtlwifi/rtl8188efw.bin", 11216, "ca778610db58042c395141918b319c76df10a83dbd0aa9b3db6a9bb01c477cce"),
    ("rtlwifi/rtl8192cfw.bin", 16192, "1f4fae583e47e28b208a955a55e187e07ec44a0efcf0e0d357a7462d1f135618"),
    ("rtlwifi/rtl8192cfwU.bin", 14818, "2d6ad600581c5792d2de9c2bd31617563dbbe50f2ba709acf35ea36158586f01"),
    ("rtlwifi/rtl8192cfwU_B.bin", 16332, "a5a32fcb5c9876b63472aafaab4b6ec37104f23c48becb52e0b57c7a326d755b"),
    ("rtlwifi/rtl8192defw.bin", 31376, "618a5c9fbf96d60a9340abd740d75224ba47cd08dd4fbed05aae47a082155e78"),
    ("rtlwifi/rtl8192eu_nic.bin", 32286, "b15bc955fba2fc3abc093affe62c9f7284a0b84d4f13f8ce55366488dc9aad8b"),
    ("rtlwifi/rtl8192sefw.bin", 80208, "a24d1c61251321b94943f8bd65b4110658cc4c94e61e2e643946d6e5008e4c5b"),
    ("rtlwifi/rtl8723fw.bin", 11662, "9b6d8f2546834b69abc675fe4450e5d92f6ecbeaa22619d9047b8e5f27909d4e"),
    ("rtlwifi/rtl8723fw_B.bin", 22996, "a8d1b37e7585445f599de24f4b655b194857e2c836f450798be04f67b3898305"),
    ("rtlwifi/rtl8723befw.bin", 30746, "1bfa6d0910e072ed26d793ccf27889ebd774851be95d2d2543fd8de7cf31b969"),
    ("rtlwifi/rtl8723befw_36.bin", 31762, "adba42ade555a5e4383373b76706443f27bf0f006fbc296a640c7155192febf2"),
    ("rtlwifi/rtl8812aefw.bin", 27516, "d40396544ee56c9dab43a458344b8936aa3d878c1582e96a62e9346bdfbdf50f"),
    ("rtlwifi/rtl8812aefw_wowlan.bin", 21204, "5579eba1de0b9084ad1f8968480acdba1684893fc4332c0a9797465ffabc60ff"),
    ("rtlwifi/rtl8821aefw.bin", 28984, "025c13f2e7f7526e1f932049bed2146467318f547ffa8481804ecfd911cda695"),
    ("rtlwifi/rtl8821aefw_29.bin", 28348, "11e7ea00504fa2fa6f5216bb59403c4f2f20eec5b676c0add0695db3b0c4a335"),
    ("rtlwifi/rtl8821aefw_wowlan.bin", 19858, "df6fe0f14f6c7755da351b8d02282dde1c190133c118a5ca9627b6fd87dfd5da"),
    // iwldvm (21.12): of each `fw_name_pre` of cfg/1000.c 2000.c 5000.c 6000.c
    // the newest API between `ucode_api_max` and `ucode_api_min` that
    // linux-firmware has (the driver asks from max down): 6000 asks 6..4 -
    // only -4 exists; 6000g2a/6000g2b (6005/6030/6035) -6, 6050 -5, 5150 -2.
    ("LICENSES/LICENCE.iwlwifi_firmware", 2046, "16d5040c7cf851fc693b7542e20870935b99802533ea1bfd231c377a2305e5c5"),
    ("intel/iwlwifi/iwlwifi-100-5.ucode", 337572, "cba50730d97bf3bebfc8b66c47f2eb20d1a26472beccbc47171d1ff01586f240"),
    ("intel/iwlwifi/iwlwifi-1000-5.ucode", 337520, "8e5fae67b9b84d90fd806fb907707af0ede479351848547fbe8cdf1d74005f2b"),
    ("intel/iwlwifi/iwlwifi-105-6.ucode", 689680, "1cb5c90756de33f044ebf82e0a9295f73534577d6b011be3b79df98412880487"),
    ("intel/iwlwifi/iwlwifi-135-6.ucode", 701228, "db87dd4a4307bf5b553de80dd135598319fc6c8133dac8cc8d1673e9c27f5ee1"),
    ("intel/iwlwifi/iwlwifi-2000-6.ucode", 695876, "f026eed05503e1fe752bebcd1e0a03aed79d0da757ae69d7dea82295036f1f82"),
    ("intel/iwlwifi/iwlwifi-2030-6.ucode", 707392, "8d84a8cbdaa1fd12917a8b65a08d4ba59fae1d578444389fcf5982193e3e8b9d"),
    ("intel/iwlwifi/iwlwifi-5000-5.ucode", 340696, "da259ae4b436f4d166aad2139f23694c2737e25288095140a1809d60fe676247"),
    ("intel/iwlwifi/iwlwifi-5150-2.ucode", 337400, "590d631088ad606a59318ba123dc744a02366d9dad84196ee5b078ca286ba749"),
    ("intel/iwlwifi/iwlwifi-6000-4.ucode", 454608, "5babe59eda1022a45b2ae0460e13302eff0b3575b776e86fa68e50dfce62f94f"),
    ("intel/iwlwifi/iwlwifi-6000g2a-6.ucode", 677296, "9c435c7f413ff2ff1320604c68beb6e8239bb93522dc4b7c02c8cc94a393d88a"),
    ("intel/iwlwifi/iwlwifi-6000g2b-6.ucode", 679436, "49f2408828b9b8ea3818f487a7c0b736d13879d4fcd21cf1082d41e03fb00e4f"),
    ("intel/iwlwifi/iwlwifi-6050-5.ucode", 469780, "aff6b154449646db106b85c7a086ddae30913ebdc499228a9d0be8d523dfcac1"),
    // brcmfmac (21.12): `brcm/brcmfmac<chip>-pcie.bin` of every PCIe chip of
    // v6.12 that linux-firmware has (`brcmf_pcie_fwnames`: 4350 and its C2
    // revision, 4358, 43602 - not its access-point image `.ap.bin` - 4366 B/C,
    // 4371 under Broadcom's licence; 4356 and 43570 with their CLM blobs, which
    // `BRCMF_FW_CLM_DEF` asks for, are Cypress's - linked by WHENCE). None for
    // 4355, 4359, 4364, 4365, 43596 and Apple's 4377/4378/4387; no NVRAM
    // `.txt` (the three of 4356 are for boards named by DMI, the host has none).
    ("LICENSES/LICENCE.broadcom_bcm43xx", 4178, "b16056fc91b82a0e3e8de8f86c2dac98201aa9dc3cbd33e8d38f1b087fcec30d"),
    ("LICENSES/LICENCE.cypress", 8914, "ae0db6cc4db33941148df0f67de53e76a77b1b5a46b3165edb7040aa2750015f"),
    ("brcm/brcmfmac4350-pcie.bin", 626140, "5691d1e0ceb70baf18efb7a0ec6cb84feb9edd2d0700c525b42930c4e7e4b845"),
    ("brcm/brcmfmac4350c2-pcie.bin", 623304, "423c2373faf403ce39c822312f8f4810e63f5b67ea62bfd60552af119591b115"),
    ("brcm/brcmfmac4358-pcie.bin", 634361, "f04d8fdc0a0a301ccbbf543a2b470108c64ee341360f3450ed4fa9bbee04337c"),
    ("brcm/brcmfmac43602-pcie.bin", 635449, "bf4cfc23ee952a3d82ef33a0f5f87853201c98f1bed034876a910f354f37862d"),
    ("brcm/brcmfmac4366b-pcie.bin", 1105361, "ab4d5012393aed59dc76e27d6e11d1c8f821ab24c3005436dee8d799b6298224"),
    ("brcm/brcmfmac4366c-pcie.bin", 1120971, "a250275c81c626de4379591d367624b7d9da99a665a946738e657217a9d9e53e"),
    ("brcm/brcmfmac4371-pcie.bin", 623448, "ffb7180db84dfa77171ab920412f68bfc801b4c5d0f89252b9effdedafb3ff7c"),
    ("cypress/cyfmac4356-pcie.bin", 616174, "ce4ed5a7389634c37c1920b0d70e12c4be17e43cc6f191800240c3aa02e20ca2"),
    ("cypress/cyfmac4356-pcie.clm_blob", 5750, "8107aa3926c7a4ec35d8a0c508d5b563fa8b0b4a146aa912d6f3b2b4c06c1e4f"),
    ("cypress/cyfmac43570-pcie.bin", 558388, "5aeb8c18d6eca4ad1df580fdd97bb7a0ce0a286c109cab81532aca768ef9a560"),
    ("cypress/cyfmac43570-pcie.clm_blob", 5750, "3b170fa97e3f03f9527904abab70af3551874e2a0b4e5bb399285dc0c77732c8"),
    // brcmsmac (21.12, BCM4313, BCM43224/43225): the microcode of the 802.11
    // core and its header (WHENCE: version 610.812, LICENCE.broadcom_bcm43xx).
    ("brcm/bcm43xx-0.fw", 96224, "24668c702e723d2b1caebda047ee975ce16d7edf23788bc447dc12bcaf246b0f"),
    ("brcm/bcm43xx_hdr-0.fw", 180, "4aaa2ba62983d64b65f351908c59062a8a7c99100d190904c0e780d7c30f0dd0"),
];

/// Where a file of [`FILES`] lies under `firmware/` of the package: as in
/// linux-firmware, but Intel's `intel/iwlwifi/<name>` flat (21.12) - iwlwifi
/// asks for `iwlwifi-<chip>-<api>.ucode` (WHENCE links it to the root) - and
/// Cypress's `cypress/cyfmac<chip>-pcie.*` under the `brcm/brcmfmac<chip>-pcie.*`
/// WHENCE links it to (21.12: brcmfmac asks only for the `brcm/` name).
fn flat(name: &str) -> String {
    if let Some(rest) = name.strip_prefix("cypress/cyfmac") {
        return format!("brcm/brcmfmac{rest}");
    }
    name.strip_prefix("intel/iwlwifi/").unwrap_or(name).to_string()
}

/// Names `WHENCE` makes links (`Link:`): the driver asks for the first, the
/// package carries a copy of the second (a file of [`FILES`]) under it.
pub const LINKS: &[(&str, &str)] = &[
    // rtl8192ee asks for rtl8192eefw.bin: the same image as RTL8192EU's.
    ("rtlwifi/rtl8192eefw.bin", "rtlwifi/rtl8192eu_nic.bin"),
];

/// File name of the package (version = the linux-firmware tag).
#[must_use]
pub fn file_name() -> String {
    format!("{PACKAGE}-{}.fpk", iwlwifi::ids::LINUX_FIRMWARE_TAG)
}

fn cache_dir() -> PathBuf {
    paths::build_dir().join("firmware").join(format!("ldhost-wifi-{}", iwlwifi::ids::LINUX_FIRMWARE_TAG))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = fpk::Hasher::new();
    hasher.update(bytes);
    hasher.finish().iter().map(|b| format!("{b:02x}")).collect()
}

fn good(path: &std::path::Path, size: u64, sha: &str) -> bool {
    fs::read(path).is_ok_and(|bytes| bytes.len() as u64 == size && sha256_hex(&bytes) == sha)
}

/// Bring every file into the cache and check it.
pub fn fetch() -> Result<PathBuf> {
    let dir = cache_dir();
    let tag = iwlwifi::ids::LINUX_FIRMWARE_TAG;
    for (name, size, sha) in FILES {
        let to = dir.join(name);
        if good(&to, *size, sha) {
            continue;
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).with_context(|| format!("не удалось создать {}", parent.display()))?;
        }
        if crate::linuxfw::from_local(name, &to) && good(&to, *size, sha) {
            continue;
        }
        let _ = fs::remove_file(&to);
        let mirrors = [
            format!("https://gitlab.com/kernel-firmware/linux-firmware/-/raw/{tag}/{name}"),
            format!("https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/{name}?h={tag}"),
        ];
        let mut fetched = false;
        for url in &mirrors {
            say!("> curl {url}");
            let status = std::process::Command::new("curl")
                .args(["-sSfL"])
                .args(crate::linuxfw::CURL_RETRY)
                .arg("-o")
                .arg(&to)
                .arg(url)
                .status()
                .context("curl не запустился")?;
            if status.success() && good(&to, *size, sha) {
                fetched = true;
                break;
            }
            let _ = fs::remove_file(&to);
        }
        if !fetched {
            bail!("{name}: не скачалось или не сошлось с SHA-256 {sha} (linux-firmware {tag})");
        }
    }
    Ok(dir)
}

/// Build the signed package from the cache.
pub fn package() -> Result<Vec<u8>> {
    let dir = fetch()?;
    let tag = iwlwifi::ids::LINUX_FIRMWARE_TAG;
    let mut builder = Builder::new(Kind::Package, PACKAGE, tag);
    builder.field("summary", "Firmware of Wi-Fi cards for the drivers of Linux in the driver host (rtw88, rtw89, rtlwifi, mt76, ath10k, iwldvm, brcmfmac, ...)");
    builder.field("caption", "Прошивки Wi-Fi (слой Linux)");
    builder.field("about", "микропрограммы Wi-Fi-карт Realtek (rtw88, rtw89, rtlwifi), MediaTek (mt76), Qualcomm Atheros (ath10k), старых Intel (iwldvm: 100-6235), Broadcom (brcmfmac: BCM4350-4371, 43602) и других из linux-firmware для драйверов Linux в ldhost");
    builder.field("source", &format!("linux-firmware {tag}"));
    builder.field("license", "LicenseRef-LICENCE.rtlwifi_firmware AND LicenseRef-LICENCE.mediatek AND LicenseRef-LICENSE.QualcommAtheros_ath10k AND LicenseRef-LICENCE.iwlwifi_firmware AND LicenseRef-LICENCE.broadcom_bcm43xx AND LicenseRef-LICENCE.cypress (all redistributable, see share/licenses/)");
    for (name, _, _) in FILES {
        let data = fs::read(dir.join(name)).with_context(|| format!("не удалось прочитать {name}"))?;
        let path = match name.strip_prefix("LICENSES/") {
            Some(licence) => format!("share/licenses/{licence}"),
            None => format!("firmware/{}", flat(name)),
        };
        builder.file(&Entry { path, mode: 0o644, uid: 0, gid: 0, data });
    }
    for (name, target) in LINKS {
        let data = fs::read(dir.join(target)).with_context(|| format!("{name} -> {target}"))?;
        builder.file(&Entry { path: format!("firmware/{name}"), mode: 0o644, uid: 0, gid: 0, data });
    }
    let mut bytes = builder.finish();
    // Signed: firmware is code the card runs with access to all memory.
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(bytes)
}
