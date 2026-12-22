//! Корень программ Linux (фаза 71b): где программа Linux находит `/usr/lib`.
//!
//! Программам Linux нужен свой корень — glibc, `ld-linux` и библиотеки из
//! пакетов Debian, — но и файлы системы им нужны: свой дом, `/tmp`, носитель.
//! Поэтому корень не подменяется целиком, а **перекрывает** системный, как
//! «эмуляционный путь» Linuxulator во FreeBSD: абсолютный путь сначала ищется
//! в [`LINUX_ROOT`], и только если там его нет — как есть.
//!
//! Корень приезжает пакетом `debian` (`pkg install /media/debian-12.fpk`), и
//! пакеты ставятся в `/opt/<имя>` — отсюда и путь. Нет пакета — нет и корня, и
//! программа Linux видит систему как есть (так живёт статическая
//! `/compat/linux/bin/hello`, фаза 71a).

use alloc::string::String;

use crate::vfs::perm::{Access, Credentials};

/// Корень Linux в системе.
pub const LINUX_ROOT: &str = "/opt/debian";

/// Путь, который программа Linux назвала `path` (абсолютный), — в системе.
#[must_use]
pub fn resolve(path: &str, cred: Credentials) -> String {
    if !path.starts_with('/') || path == LINUX_ROOT || path.starts_with("/opt/debian/") {
        return String::from(path);
    }
    // `/tmp` — общий временный каталог на разделе состояния (фаза 74).
    if let Some(rest) = path.strip_prefix("/tmp") {
        if rest.is_empty() || rest.starts_with('/') {
            let mut out = String::from("/var/tmp");
            out.push_str(rest);
            return out;
        }
    }
    let mut inside = String::with_capacity(LINUX_ROOT.len() + path.len());
    inside.push_str(LINUX_ROOT);
    if path != "/" {
        inside.push_str(path);
    }
    match crate::fs::resolve_as(cred, &inside, Access::NONE) {
        Some(Ok(_)) => inside,
        _ => match ALIASES.iter().find(|(linux, _)| *linux == path) {
            Some((_, system)) if matches!(crate::fs::resolve_as(cred, system, Access::NONE), Some(Ok(_))) => String::from(*system),
            _ => native_utility(path, cred).unwrap_or_else(|| String::from(path)),
        },
    }
}

/// The native shell utilities (21.12): `/bin/coreutils` answers to the names
/// of the `#!/bin/coreutils` stubs here (`xtask/src/nativeutils.rs`).
pub const NATIVE_UTILITIES: &str = "/usr/lib/coreutils/bin";

/// `/bin/sed`, `/usr/bin/grep`... that the Debian root does not have: the
/// native utility of that name, for scripts naming them by full path
/// (`#!/usr/bin/awk -f`, `/bin/grep -q ...`).
fn native_utility(path: &str, cred: Credentials) -> Option<String> {
    let name = path.strip_prefix("/usr/bin/").or_else(|| path.strip_prefix("/bin/"))?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let utility = alloc::format!("{NATIVE_UTILITIES}/{name}");
    matches!(crate::fs::resolve_as(cred, &utility, Access::NONE), Some(Ok(_))).then_some(utility)
}

/// Well-known Linux paths a package provides outside the Debian root (29.11):
/// OpenSSH's `sftp-server` of the `nodejs` package where Bluegent (and sshfs
/// setups) look for it - Bluegent on FossAi serves this computer's files to
/// its server through a local `sftp-server`. Used only while the Debian root
/// has no file of its own there.
const ALIASES: &[(&str, &str)] = &[
    ("/usr/lib/openssh/sftp-server", "/opt/nodejs/bin/sftp-server"),
    ("/usr/libexec/sftp-server", "/opt/nodejs/bin/sftp-server"),
    ("/usr/libexec/openssh/sftp-server", "/opt/nodejs/bin/sftp-server"),
];

/// Обратное: системный путь — так, как его видит программа Linux (для
/// `/proc/self/exe` и `getcwd`).
#[must_use]
pub fn shown(path: &str) -> &str {
    match path.strip_prefix(LINUX_ROOT) {
        Some("") => "/",
        Some(rest) if rest.starts_with('/') => rest,
        _ => path,
    }
}
