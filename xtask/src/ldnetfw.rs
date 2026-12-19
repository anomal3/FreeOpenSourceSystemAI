//! Firmware of the wired network cards whose drivers of Linux run in the
//! driver host (13.12.2026): package `ldhost-net-firmware`.
//!
//! `r8169` asks for a patch of the PHY/MAC for most RTL8168/8111/8125/8126
//! chips (`rtl_nic/*`; it works without it, but Realtek's errata stay
//! unfixed), `tg3` for the TSO firmware of old 5701/5703/5704/5705 and the
//! 57766 (`tigon/*`), `bnx2` for the MIPS and RV2P processors of every
//! NetXtreme II (`bnx2/*` - without it the card does not run at all). The
//! files come from linux-firmware at the same tag as the Intel Wi-Fi package
//! (`iwlwifi::ids::LINUX_FIRMWARE_TAG`), each checked by size and SHA-256
//! against [`FILES`]; all three are "Redistributable" in `WHENCE`
//! (`LICENSE.r8169`, `LICENCE.tigon`, `LICENCE.bnx2`), and the licences travel
//! in the package. Firmware with a doubtful licence (GPL marking without
//! source) is not taken.
//!
//! The package carries no program and no `drives`: `ldhost-net` requires it
//! (`requires=`), so `pkg` puts it in first, and the host's `request_firmware`
//! reads `/opt/ldhost-net-firmware/firmware/<name>`
//! (`tools/ldhost/compat/src/mm.c`).
//!
//! Cache: `build/firmware/ldhost-net-<tag>/`. `FOSSAI_WITH_LDHOST_FW=0` leaves
//! the package out (then `ldhost-net` does not require it).

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::paths;

/// Package name; the host looks in `/opt/<name>/firmware`.
pub const PACKAGE: &str = "ldhost-net-firmware";
/// 8.3 name on the medium.
pub const ESP_NAME: &str = "LDHNETFW";

/// The files: path in linux-firmware, size, SHA-256 (tag 20261124).
pub const FILES: &[(&str, u64, &str)] = &[
    ("LICENSES/LICENCE.bnx2", 292, "bf1cb89140fe7e138fec229b26fa45d2fb46f416ab559916c6e56c0224df2e8e"),
    ("LICENSES/LICENCE.tigon", 257, "a255d4a90c457bbc840a839d009fe57765ed85223965a2e4e5ecb83b348e5ec8"),
    ("LICENSES/LICENSE.r8169", 219, "f9689ba2640d61e7b4527ad84cbfa6a9f0ec11484e2c9f6b5500197e22c27ecd"),
    ("bnx2/bnx2-mips-06-6.2.3.fw", 92824, "b3daef88cac7a7f402a3e11903c64424b8f43292fc3aa2f944943abb1db330ea"),
    ("bnx2/bnx2-mips-09-6.2.1b.fw", 103904, "88a0da6d4b22bc3011e9e08e35f1746e44a0fff910f33f371477983b3a115b47"),
    ("bnx2/bnx2-rv2p-06-6.0.15.fw", 5696, "2fb6c7c6be499723034fa60282b119dd5360b959c40e3f04f320280f882b7a26"),
    ("bnx2/bnx2-rv2p-09-6.0.17.fw", 6104, "af6d824a6cb017e6b642844b0345f1ae01a6190587bcca6a8f4018f513effb74"),
    ("bnx2/bnx2-rv2p-09ax-6.0.17.fw", 6616, "755180090f86fdb761de10d28e5fc8e9f4cb7a06e26746881d72b4581dcee6d7"),
    ("rtl_nic/rtl8105e-1.fw", 2076, "03f7ee92f1a7c1723ac7a7447ae006930c9bb07e1d77c3d12bc70cc0d855bb00"),
    ("rtl_nic/rtl8106e-1.fw", 1856, "b249074519d87ff8bde17185894333c993f25f747f221305cf69a5d7b4519674"),
    ("rtl_nic/rtl8106e-2.fw", 832, "ba4f7ed4bac4768810ba8a6c118457f5912f61a0380aa4fb322093caf52de0ef"),
    ("rtl_nic/rtl8107e-1.fw", 992, "da3b9939538376c0dd1a97cdfead9fedba1213146bbdda31ef12b87fd616b831"),
    ("rtl_nic/rtl8107e-2.fw", 976, "edc3a14a76852c411c4af5514dae5d55be37873f56a7563f80db7a76f2dc1ba7"),
    ("rtl_nic/rtl8125a-3.fw", 3456, "3f6c328af0ceff5969c729edf0f535e8bb2a9b9e05d15b6be3199a3e6d421b99"),
    ("rtl_nic/rtl8125b-1.fw", 10128, "226b8bf6e8fda72853336bde066cb0afa9053e9e18a879b8e73682a0c5ad1954"),
    ("rtl_nic/rtl8125b-2.fw", 3328, "529bf1c25c97ff52b401090d00ff89cc22351012336e5a0c9662728a3ee909ef"),
    ("rtl_nic/rtl8125bp-2.fw", 752, "70010caccdb0d87461f26d77a15f86615dc970549126cf17db01a7f43baf5287"),
    ("rtl_nic/rtl8125cp-1.fw", 1728, "22d01a77f530d0bb95818b2aac138a55e656eab303380b6c75c8b7e46275c412"),
    ("rtl_nic/rtl8125d-1.fw", 17168, "bc3c82939f02df2f58a17e7354096375001a80a5c1ca3f459c555d5a7d42bf1b"),
    ("rtl_nic/rtl8125d-2.fw", 6800, "c1cb0d358ca985b0d45584612143fd93613d567064702e265bfb370e99c90e35"),
    ("rtl_nic/rtl8125k-1.fw", 8096, "3764d236c0e0dce55ac0570923c66d86e984509487b5740a75ec62f9242fd234"),
    ("rtl_nic/rtl8126a-2.fw", 29248, "2ffa201aa7dec5e3726e268a10342b175ae8de4fa9f39f535bbbbf5cb8245879"),
    ("rtl_nic/rtl8126a-3.fw", 13232, "18ffaf3b873d217bf780503a80f04fe2b03c088ba2d0c2a3d626145cb8e53b26"),
    ("rtl_nic/rtl8127a-1.fw", 9632, "6cddd9249565e7c7b900391fdadd356ac06de9b509cd68c5de0842ba90db30e0"),
    ("rtl_nic/rtl8168d-1.fw", 1492, "ded779f55b3fc5bb8576b2d2b6c724581c72160b3c2f88e33b42dc6c2c4e70b0"),
    ("rtl_nic/rtl8168d-2.fw", 1324, "35dd68c01a7b24f6e554bd2c0b9cf57cf962a826651f66e75ffcea37cf2c3bb9"),
    ("rtl_nic/rtl8168e-1.fw", 5500, "c38d6818a99336c8e43883bbc136f9fab3b1b470ec0e86c61bf5dac617fe94bd"),
    ("rtl_nic/rtl8168e-2.fw", 3920, "0a489929b270df1533645a75d55ff357fd66e42057aa4e198ab738930de39386"),
    ("rtl_nic/rtl8168e-3.fw", 3872, "1287fdd82ff2f60d75c9970c108b49cfd11456ad3fe29c9666b8539a35777dbf"),
    ("rtl_nic/rtl8168f-1.fw", 3424, "ed3794c651d38b807168c7c49431bb8036922b16766588c520a20287f277615d"),
    ("rtl_nic/rtl8168f-2.fw", 1232, "5586b2093502f7dec762f23091fa90d6d8731e7d873509072ce2eae23ab8ee99"),
    ("rtl_nic/rtl8168fp-3.fw", 336, "c526c06aa0ab8d9b57ba2b730bb1e40a1c3513f8591e238dceb2e0f45210ed27"),
    ("rtl_nic/rtl8168g-1.fw", 4304, "64a0c74632909d7cb24222054af4bc37fa867046f295fb69e230386d844ca90a"),
    ("rtl_nic/rtl8168g-2.fw", 4896, "f878ec719f78e0b104bc73362a9862611858bec893f58a1b3b289a0a57d71d25"),
    ("rtl_nic/rtl8168g-3.fw", 832, "e4d5e62b0a5a097af34c7aa3c55f634fd5be2c232e02c6b983ebd7e699cb27e9"),
    ("rtl_nic/rtl8168h-1.fw", 992, "4ef963690f3a7b25a9bc97fb12c58922c02886699933ed6297636cc15aad9d8d"),
    ("rtl_nic/rtl8168h-2.fw", 976, "0b4beab008e308f28296c13188ee23edfeff7d865e398a7ade170495c8cec7e6"),
    ("rtl_nic/rtl8261c.bin", 56588, "2d93b7cd7ce7aae460ebca41dc5cca0ad80770d2129806ce46cc4e4064000bdc"),
    ("rtl_nic/rtl8261d.bin", 212, "41f3d3fbbf9f16cc0b3f60ff9c429ce51cedb7a8e0412370eb22d3afc1ce30c2"),
    ("rtl_nic/rtl8402-1.fw", 1824, "a14adee93b7c7ecc738137d910334761ecf9c64d3addeccbd024a2f902f7f808"),
    ("rtl_nic/rtl8411-1.fw", 2112, "e66a3183787c80987e1e36c9f7d4b2c3cd5d976640b83f462702f914febc4b38"),
    ("rtl_nic/rtl8411-2.fw", 1040, "80dbdacba4d5dfee46b6c2b4e433f6f2eeb756d29ad46bf2362ba20c8ec594b1"),
    ("rtl_nic/rtl9151a-1.fw", 640, "b18901d05fd533567163151420828f59bf3d23574a4db8a0e889e22b878225e0"),
    ("tigon/tg3.bin", 2668, "8c2d7ba213e319b88d047fbaa218c9e5d974c8ec1931865580aa120aa59541fa"),
    ("tigon/tg357766.bin", 144, "7b99e2110443767f0dd7d18b7db28370f7b3c46ed0701eeceec70a9e72db117b"),
    ("tigon/tg3_tso.bin", 7004, "519197f0b5431733845b9542c5d94972639c6b9475a3091e06aabb0491c8a8ea"),
    ("tigon/tg3_tso5.bin", 3884, "bbe0b8b8e5d53dae4f56675aacbb88f01b473ed7978bcc8b192ecdf39b60ba03"),
];

/// File name of the package (version = the linux-firmware tag).
#[must_use]
pub fn file_name() -> String {
    format!("{PACKAGE}-{}.fpk", iwlwifi::ids::LINUX_FIRMWARE_TAG)
}

fn cache_dir() -> PathBuf {
    paths::build_dir().join("firmware").join(format!("ldhost-net-{}", iwlwifi::ids::LINUX_FIRMWARE_TAG))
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
    builder.field("summary", "Firmware of wired network cards for the drivers of Linux in the driver host (r8169, tg3, bnx2)");
    builder.field("caption", "Прошивки сетевых карт (слой Linux)");
    builder.field("about", "микропрограммы Realtek, Broadcom tg3 и bnx2 из linux-firmware для драйверов Linux в ldhost");
    builder.field("source", &format!("linux-firmware {tag}: rtl_nic/, tigon/, bnx2/"));
    builder.field("license", "LicenseRef-LICENSE.r8169, LicenseRef-LICENCE.tigon, LicenseRef-LICENCE.bnx2 (redistributable, see share/licenses/)");
    for (name, _, _) in FILES {
        let data = fs::read(dir.join(name)).with_context(|| format!("не удалось прочитать {name}"))?;
        let path = match name.strip_prefix("LICENSES/") {
            Some(licence) => format!("share/licenses/{licence}"),
            None => format!("firmware/{name}"),
        };
        builder.file(&Entry { path, mode: 0o644, uid: 0, gid: 0, data });
    }
    let mut bytes = builder.finish();
    // Signed: firmware is code the card runs with access to all memory.
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(bytes)
}

/// Is the package wanted in this build (`FOSSAI_WITH_LDHOST_FW`, on by default).
#[must_use]
pub fn wanted() -> bool {
    std::env::var("FOSSAI_WITH_LDHOST_FW").map_or(true, |v| v != "0")
}

/// The package, or `None` with a warning when the files cannot be had (no
/// network on a first build).
pub fn package_if_possible() -> Result<Option<Vec<u8>>> {
    if !wanted() {
        return Ok(None);
    }
    match package() {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if std::env::var("FOSSAI_WITH_LDHOST_FW").is_ok_and(|v| v == "1") => Err(err),
        Err(err) => {
            say!("предупреждение: пакет {PACKAGE} не собран ({err:#}); драйверы Linux r8169/tg3/bnx2 останутся без прошивки");
            Ok(None)
        }
    }
}
