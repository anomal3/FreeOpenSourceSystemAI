//! Несвободный сетевой компонент `broadcom-wl` (21.12): закрытый драйвер Wi-Fi
//! Broadcom `wl` (broadcom-sta 6.30.223.271) в драйвер-хосте.
//!
//! Лицензия закрытой части (`lib/LICENSE.txt` архива Broadcom, та же в
//! `debian/copyright` пакета non-free `broadcom-sta`) разрешает раздавать
//! `wlc_hybrid.o_shipped` только «complete, unmodified and only for use with a
//! Broadcom Product», с копией соглашения и с обязательством возместить
//! Broadcom убытки (2.1, 2.3); скомпонованный с хостом под GPL-2.0 файл
//! раздавать нельзя ни по GPL, ни по 2.1. Поэтому пакет несёт только открытое:
//! хост `ldhost` варианта `wl` (`FOSSAI_LDHOST_WIFI=wl`: стек cfg80211 +
//! открытая часть wl под ISC + загрузчик `tools/ldhost/broadcom-wl/ldh_wl.c`) и
//! `fetch.cfg`, по которому `sysupdate components` после согласия человека с
//! лицензией скачивает архив с сайта Broadcom на его машине, сверяет SHA-256 и
//! кладёт объект в `/var/lib/broadcom-wl/`; хост загружает его при запуске.
//!
//! В `ldhost-wifi` компонент не входит; открытая часть едет в ISO (23.12,
//! [`FILE`]: все сетевые драйверы - на носителе) и в каталог загружаемых
//! программ ([`crate::components::build`]) с `kind=driver` и картами. Стенду архив с сайта Broadcom
//! качает [`stand_tarball`] в `build/thirdparty` (на машине разработчика, не
//! в выпуск), сервер стенда раздаёт его как `mirror=` (сценарий `broadcom-wl`).

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::arch::Arch;
use crate::{build, paths};

/// Имя пакета и компонента.
pub const PACKAGE: &str = "broadcom-wl";
/// Версия: версия драйвера Broadcom и наша ревизия обвязки.
pub const VERSION: &str = "6.30.223.271-1";
/// Файл на носителе (23.12): только открытая часть. `drvd` предлагает её
/// человеку, у которого есть такая карта, и сам не ставит (нужно согласие с
/// лицензией закрытой части).
pub const FILE: &str = "broadcom-wl-6.30.fpk";
pub const ESP_NAME: &str = "BCMWL";
/// Имя для человека (каталог компонентов).
pub const TITLE: &str = "Broadcom wl (несвободный)";

/// Архив Broadcom: имя, размер, SHA-256 (совпадает с Arch `broadcom-wl` и с
/// деревом `amd64/` Debian `broadcom-sta_6.30.223.271.orig.tar.xz`).
pub const TARBALL: &str = "hybrid-v35_64-nodebug-pcoem-6_30_223_271.tar.gz";
pub const TARBALL_SIZE: u64 = 2_928_541;
pub const TARBALL_SHA256: &str = "5f79774d5beec8f7636b59c0fb07a03108eef1e3fd3245638b20858c714144be";
/// Где его взять: сайт Broadcom, копия Internet Archive того же файла.
pub const TARBALL_URLS: [&str; 2] = [
    "https://docs.broadcom.com/docs-and-downloads/docs/linux_sta/hybrid-v35_64-nodebug-pcoem-6_30_223_271.tar.gz",
    "https://web.archive.org/web/2024id_/https://docs.broadcom.com/docs-and-downloads/docs/linux_sta/hybrid-v35_64-nodebug-pcoem-6_30_223_271.tar.gz",
];
/// Закрытый объект и лицензия Broadcom внутри архива.
pub const BLOB: (&str, &str, &str) = (
    "lib/wlc_hybrid.o_shipped",
    "352a6e349f74c69b78e76f68c63752c99b8f6b22dc942af531b754211d7f4743",
    "/var/lib/broadcom-wl/wlc_hybrid.o_shipped",
);
pub const LICENCE: (&str, &str, &str) = (
    "lib/LICENSE.txt",
    "90921ee832506148eb486e159406c5e4e899be93d8527fe1e72bedc3397f7c35",
    "/var/lib/broadcom-wl/LICENSE.txt",
);

/// Карты, которые `drvd` отдаёт компоненту: без открытого драйвера вовсе
/// (BCM43142 `4365` - кроме подсистемы 14e4:4365 brcmfmac, это решает
/// `devnames::support`; BCM4352 `43b1`, BCM4360 `43a0`) и те, чей открытый
/// драйвер Linux (b43) в FossAi не перенесён и которые `wl` знает (README
/// Broadcom). Карты brcmsmac (4313, 4727, 4353, 4357) - у `ldhost-wifi`.
pub const DRIVES: &str = "14e4:4365 14e4:43a0 14e4:43b1 14e4:4311 14e4:4312 14e4:4315 14e4:4328 14e4:4329 \
                          14e4:432a 14e4:432b 14e4:432c 14e4:432d 14e4:4331 14e4:4358 14e4:4359";

/// `fetch.cfg` пакета (`sysupdate`, конец файла).
fn fetch_cfg() -> String {
    let mut text = String::from(
        "# The closed part of Broadcom's wl: fetched on this machine from Broadcom\n\
         # after the person accepts Broadcom's licence (sysupdate components).\n\
         # FossAi does not distribute it.\n\
         licence=Broadcom Software License Agreement (lib/LICENSE.txt)\n",
    );
    for url in TARBALL_URLS {
        text.push_str(&format!("url={url}\n"));
    }
    text.push_str(&format!("size={TARBALL_SIZE}\nsha256={TARBALL_SHA256}\n"));
    for (member, sha, to) in [BLOB, LICENCE] {
        text.push_str(&format!("member={member}\nsha256={sha}\nto={to}\n"));
    }
    text
}

/// Заметка об открытой части (ISC требует её в каждой копии).
const OPEN_PART: &str = "The open part of Broadcom's hybrid driver wl in bin/ldhost (src/ of\n\
broadcom-sta 6.30.223.271 with the patches of Debian broadcom-sta 6.30.223.271-33):\n\
\n\
Copyright (C) 2015, Broadcom Corporation. All Rights Reserved.\n\
\n\
Permission to use, copy, modify, and/or distribute this software for any\n\
purpose with or without fee is hereby granted, provided that the above\n\
copyright notice and this permission notice appear in all copies.\n\
\n\
THE SOFTWARE IS PROVIDED \"AS IS\" AND THE AUTHOR DISCLAIMS ALL WARRANTIES\n\
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF\n\
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY\n\
SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES\n\
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION\n\
OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN\n\
CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.\n\
\n\
The closed part (lib/wlc_hybrid.o_shipped) is not in this package: the\n\
machine fetches it from Broadcom under Broadcom's own licence, which it\n\
stores in /var/lib/broadcom-wl/LICENSE.txt.\n";

/// Подписанный пакет `broadcom-wl` (хост варианта `wl`).
pub fn package(arch: Arch, release: bool) -> Result<Vec<u8>> {
    if arch != Arch::X86_64 {
        bail!("broadcom-wl: закрытая часть Broadcom есть только для x86-64");
    }
    let host = crate::ldhost_c::with_wifi(Some("wl"), || {
        let host = build::build_ldhost(arch, release)?;
        fs::read(&host).with_context(|| format!("не удалось прочитать {}", host.display()))
    })?;
    // The binary of the run back to what the environment says (a relink).
    crate::ldhost_c::with_wifi_env(|| build::build_ldhost(arch, release))?;
    let gpl = paths::workspace_root().join("tools/ldhost/LICENSE");
    let gpl = fs::read(&gpl).with_context(|| format!("не удалось прочитать {}", gpl.display()))?;
    let mut package = Builder::new(
        Kind::Package,
        PACKAGE,
        &crate::package::revised(VERSION, &["tools/ldhost", "xtask/src/ldhost_c.rs", "xtask/src/broadcom_wl.rs"]),
    );
    package.field("summary", "Broadcom's closed Wi-Fi driver wl (broadcom-sta 6.30.223.271) in the Linux driver host: the open part and the loader; the closed part is fetched from Broadcom on this machine after the licence is accepted (NON-FREE)");
    package.field("caption", "Broadcom wl (несвободный)");
    package.field("about", "Несвободный драйвер Wi-Fi Broadcom для карт без открытого драйвера (BCM43142, BCM4352, BCM4360) и карт b43; закрытую часть эта машина скачивает с сайта Broadcom после согласия с лицензией");
    package.field("license", "GPL-2.0-only AND ISC (the closed part: Broadcom Software License Agreement, not in the package)");
    package.field("nonfree", "yes");
    package.field("permissions", "devices");
    package.field("drives", DRIVES);
    package.field("driver", "bin/ldhost");
    package.file(&Entry { path: String::from("bin/ldhost"), mode: 0o755, uid: 0, gid: 0, data: host });
    package.file(&Entry { path: String::from("fetch.cfg"), mode: 0o644, uid: 0, gid: 0, data: fetch_cfg().into_bytes() });
    package.file(&Entry { path: String::from("share/licenses/broadcom-wl/LICENSE"), mode: 0o644, uid: 0, gid: 0, data: gpl });
    package.file(&Entry { path: String::from("share/licenses/broadcom-wl/OPEN-PART"), mode: 0o644, uid: 0, gid: 0, data: OPEN_PART.as_bytes().to_vec() });
    let mut bytes = package.finish();
    crate::keys::sign(&mut bytes, &crate::keys::release()?);
    Ok(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = fpk::Hasher::new();
    hasher.update(bytes);
    hasher.finish().iter().map(|b| format!("{b:02x}")).collect()
}

/// Архив Broadcom для стенда (сценарий `broadcom-wl`): в `build/thirdparty`,
/// с сайта Broadcom, проверенный. Только на машине разработчика - в выпуск
/// и в репозиторий обновлений он не попадает.
pub fn stand_tarball() -> Result<PathBuf> {
    let dir = paths::build_dir().join("thirdparty").join("broadcom-wl");
    let to = dir.join(TARBALL);
    let good = |path: &PathBuf| fs::read(path).is_ok_and(|b| b.len() as u64 == TARBALL_SIZE && sha256_hex(&b) == TARBALL_SHA256);
    if good(&to) {
        return Ok(to);
    }
    fs::create_dir_all(&dir).with_context(|| format!("не удалось создать {}", dir.display()))?;
    for url in TARBALL_URLS {
        say!("> curl {url}");
        let status = std::process::Command::new("curl")
            .args(["-sSfL"])
            .args(crate::linuxfw::CURL_RETRY)
            .arg("-o")
            .arg(&to)
            .arg(url)
            .status()
            .context("curl не запустился")?;
        if status.success() && good(&to) {
            return Ok(to);
        }
        let _ = fs::remove_file(&to);
    }
    bail!("{TARBALL}: не скачался с сайта Broadcom или не сошёлся с SHA-256 {TARBALL_SHA256}")
}
