//! Node.js для ИИ-агентов (29.11.2026, Роман: «нам надо, чтобы ЛЮБОЙ агент
//! мог работать, не только наш»): пакет `nodejs-24.fpk` (`/opt/nodejs` после
//! `pkg install nodejs`) — официальный Node.js LTS для linux-x64 с npm и то,
//! чем пользуются агенты для кода (Claude Code, Codex, OpenCode, Gemini CLI,
//! Bluegent): git, ripgrep, ssh/scp/sftp и `sftp-server`.
//!
//! # Откуда
//!
//! * Node.js — архив `node-v<VERSION>-linux-x64.tar.xz` с nodejs.org; хеш —
//!   из `SHASUMS256.txt` выпуска (подписан ключами выпускающих Node). Node 24
//!   (LTS «Krypton»): всем агентам хватает Node ≥ 20, glibc ему нужна ≥ 2.28 —
//!   в корне Debian 12 2.36, `libstdc++6` и `libgcc-s1` там же.
//! * git 2.39, ripgrep 13, OpenSSH 9.2 и их библиотеки — пакеты Debian 12 с
//!   того же снимка, что и корень (`crate::debian`); хеши — из `Packages`.
//!   Библиотеки, которых нет в корне, лежат в `lib/deb`, программы — в
//!   `libexec`, а в `bin` — сценарии bash с `LD_LIBRARY_PATH` (у git ещё
//!   `GIT_EXEC_PATH`: путь к `git-core` в нём зашит как `/usr/lib/git-core`).
//!
//! # Как набираются программы npm
//!
//! `npm install -g` кладёт пакеты в `~/.npm-global` (`NPM_CONFIG_PREFIX`):
//! каталог пакета системный, а программы, поставленные человеком, — его. Ссылки
//! `~/.npm-global/bin/<имя>` живут в слое Linux (их видит `PATH` программ
//! Linux), а оболочка FossAi ищет программу настоящим файлом: обёртка `npm`
//! после всякой глобальной установки пишет сценарии `~/.local/bin/<имя>`
//! (`share/fossai/shims.js`, по полю `bin` в `package.json` пакетов), и оболочка
//! ищет там же, где `/opt/<pkg>/bin`. Так `claude`, `codex`, `opencode`,
//! `gemini` набираются в терминале именем.
//!
//! Только x86-64 (как весь слой Linux). Пакет — полторы сотни мегабайт, на
//! живую флешку он попадает только с `FOSSAI_WITH_NODE=1`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::arch::Arch;
use crate::chromium::needed;
use crate::debian::{Node, digest, follow, read_tar, unpack};
use crate::{cbuild, sdk};

/// Версия Node.js (LTS 24 «Krypton», выпуск 10.11.2026, npm 11.19.1).
pub const VERSION: &str = "24.22.3";

/// Архив Node.js для linux-x64.
pub const URL: &str = "https://nodejs.org/dist/v24.22.3/node-v24.22.3-linux-x64.tar.xz";

/// SHA-256 архива из `SHASUMS256.txt` выпуска.
pub const SHA256: &str = "4f2b175a6d53a5c617a80dba2676238a0688cef28c6da4eba35c7d844e66fcfb";

/// Имя пакета.
pub const PACKAGE_FILE: &str = "nodejs-24.fpk";

/// Где лежит собранный пакет.
pub fn package_path() -> PathBuf {
    cbuild::games_dir().join(PACKAGE_FILE)
}

/// Включать ли Node.js в носитель (установочный и живую флешку): только по
/// `FOSSAI_WITH_NODE=1` (как VLC и OBS) — полторы сотни мегабайт.
pub fn enabled() -> bool {
    std::env::var("FOSSAI_WITH_NODE").is_ok_and(|value| value == "1")
}

/// Пакеты Debian 12 (снимок 20261020): git, ripgrep, OpenSSH и то, чего из их
/// зависимостей нет в корне `debian-12` (замыкание `Depends` без perl, git-man
/// и служебных пакетов). Путь в архиве и SHA-256 из `Packages`.
const PACKAGES: [(&str, &str); 59] = [
    ("pool/main/g/git/git_2.39.5-0+deb12u3_amd64.deb", "637a85ddd6247fab13bdd0592f2f39aff04ce4dbf0655d3ab553ac359a38ce6f"),
    ("pool/main/r/rust-ripgrep/ripgrep_13.0.0-4+b2_amd64.deb", "feba1aea6022d84c67293686fe82132f7283d3c485a2cbd5af5c0e210615ecc2"),
    ("pool/main/o/openssh/openssh-client_9.2p1-2+deb12u10_amd64.deb", "42c250b8b9110382488c53c066a960bc564ddac2cb9e449f47b6cdbb5fc1cb60"),
    ("pool/main/o/openssh/openssh-sftp-server_9.2p1-2+deb12u10_amd64.deb", "18d7ef7873861272b43b764295cbd8c04f439108fc3a4cecb3fe6e095f8ee2a8"),
    ("pool/main/c/curl/libcurl3-gnutls_7.88.1-10+deb12u15_amd64.deb", "bf430ecf80f7808704e0187cddc582fd57fc98789ea356d4797651edad387ef3"),
    ("pool/main/e/expat/libexpat1_2.5.0-1+deb12u2_amd64.deb", "2255e62fc22a86d2c544b8a3f516da9aee19383ad5742722ab4ce7f66a30dbc8"),
    ("pool/main/libe/libedit/libedit2_3.1-20221030-2_amd64.deb", "1cf14abf2716d3279db12d0657a5737cf70074a1e71d3bdf73206625e3c89ce6"),
    ("pool/main/libf/libfido2/libfido2-1_1.12.0-2+b1_amd64.deb", "dba89cd91adcb886ce1972122e55768aa3652cb562a6b26c5983c2d482a30a1e"),
    ("pool/main/k/krb5/libgssapi-krb5-2_1.20.1-2+deb12u5_amd64.deb", "d8b87aea91b956b416c01a28c44ff6228315ae3b73de40acddac3dc5043607d2"),
    ("pool/main/b/brotli/libbrotli1_1.0.9-2+b6_amd64.deb", "563b4caec1aa5e876bd3355b36e7a38e1484baf5a293b48d1e8bd22db786e4d7"),
    ("pool/main/g/gnutls28/libgnutls30_3.7.9-2+deb12u7_amd64.deb", "30abec8c824feb1d2d7e9000a34083cccd19d139625e1b21547e3ac53b922f8e"),
    ("pool/main/libi/libidn2/libidn2-0_2.3.3-1+b1_amd64.deb", "d50716d5824083d667427817d506b45d3f59dc77e1ca52de000f3f62d4918afa"),
    ("pool/main/o/openldap/libldap-2.5-0_2.5.13+dfsg-5_amd64.deb", "4b6c30f6554149c594628d945edc6003f0eea8d0cc1341638c0e71375db147ed"),
    ("pool/main/n/nettle/libnettle8_3.8.1-2_amd64.deb", "45922e6e289ffd92f0f92d2bb9159e84236ff202d552a461bf10e5335b3f0261"),
    ("pool/main/n/nghttp2/libnghttp2-14_1.52.0-1+deb12u3_amd64.deb", "5a5736cee57e51c1baed869979e6ecdbc6495e939e33203d6cfe3b6e5a149e3f"),
    ("pool/main/libp/libpsl/libpsl5_0.21.2-1_amd64.deb", "4f0d35610204e4e754b057748719744114621f2f6f4202d846c314860a981afb"),
    ("pool/main/r/rtmpdump/librtmp1_2.4+20151223.gitfa8646d.1-2+b2_amd64.deb", "e1f69020dc2c466e421ec6a58406b643be8b5c382abf0f8989011c1d3df91c87"),
    ("pool/main/libs/libssh2/libssh2-1_1.10.0-3+b1_amd64.deb", "d20a3ee34fa84ad8bd381e8be6e9c2c2ea32347cff5e1169c10e978d43f54f24"),
    ("pool/main/libz/libzstd/libzstd1_1.5.4+dfsg2-5_amd64.deb", "6315b5ac38b724a710fb96bf1042019398cb656718b1522279a5185ed39318fa"),
    ("pool/main/libb/libbsd/libbsd0_0.11.7-2_amd64.deb", "bb31cc8b40f962a85b2cec970f7f79cc704a1ae4bad24257a822055404b2c60b"),
    ("pool/main/libc/libcbor/libcbor0.8_0.8.0-2+b1_amd64.deb", "8cbd111e1ad1c1357afb18f916c88c7ebb8cc860b8fac04ccc66a9eefe5a53af"),
    ("pool/main/s/systemd/libudev1_252.39-1~deb12u2_amd64.deb", "6f7e08f11c4809d2e5998c775f7b423ab5ec2ce0309494b4a2615037052245e2"),
    ("pool/main/e/e2fsprogs/libcom-err2_1.47.0-2+b2_amd64.deb", "a2bac7015e78fbc0c504df3e441f3a22292f1d2d77f9ccda760057f3690e22f2"),
    ("pool/main/k/krb5/libk5crypto3_1.20.1-2+deb12u5_amd64.deb", "7b6e47d15c5c9cdcd456137533d8308aeba608a54cec73b28bd59bfc4b54cf06"),
    ("pool/main/k/krb5/libkrb5-3_1.20.1-2+deb12u5_amd64.deb", "c90801be09701af221b54dd502a59cb378b7284ff31e480738baca317d2f7653"),
    ("pool/main/k/krb5/libkrb5support0_1.20.1-2+deb12u5_amd64.deb", "8b9c05f2d8d461a10d657b118f572af5bf8fd6c8f93dcef81e852c5ab0f428ab"),
    ("pool/main/n/nettle/libhogweed6_3.8.1-2_amd64.deb", "ed8185c28b2cb519744a5a462dcd720d3b332c9b88a1d0002eac06dc8550cb94"),
    ("pool/main/p/p11-kit/libp11-kit0_0.24.1-2_amd64.deb", "251330faddbf013f060fcdb41f4b0c037c8a6e89ba7c09b04bfcc4e3f0807b22"),
    ("pool/main/libt/libtasn1-6/libtasn1-6_4.19.0-2+deb12u1_amd64.deb", "2c27c613b69be248d09432839ea3d3382f6ee27fabaa65987aa2d884cd00afda"),
    ("pool/main/libu/libunistring/libunistring2_1.0-2_amd64.deb", "d466bbfe011d764d793c1d9d777cad9c7cf65b938e11598f27408171ad95a951"),
    ("pool/main/c/cyrus-sasl2/libsasl2-2_2.1.28+dfsg-10_amd64.deb", "11ee190ad39f8d7af441d2c8347388b9449434c73acc67b4b372445ac4152efa"),
    ("pool/main/libm/libmd/libmd0_1.0.4-2_amd64.deb", "03539fd30c509e27101d13a56e52eda9062bdf1aefe337c07ab56def25a13eab"),
    ("pool/main/k/keyutils/libkeyutils1_1.6.3-2_amd64.deb", "cfac89e6a7a54ff3c6a4f843310e25efeddaa771baeae470bd98bd588c373563"),
    ("pool/main/libf/libffi/libffi8_3.4.4-1_amd64.deb", "6d9f6c25c30efccce6d4bceaa48ea86c329a3432abb360a141f76ac223a4c34a"),
    ("pool/main/c/cyrus-sasl2/libsasl2-modules-db_2.1.28+dfsg-10_amd64.deb", "3ac4fd6cbe3b3b06e68d24b931bf3eb9385b42f15604a37ed25310e948ca0ee6"),
    ("pool/main/d/db5.3/libdb5.3_5.3.28+dfsg2-1_amd64.deb", "7dc5127b8dd0da80e992ba594954c005ae4359d839a24eb65d0d8129b5235c84"),
    // 10.12: what the sites' installers (`curl ... | bash`) expect of a system:
    // curl (libcurl with OpenSSL; the roots come from the kernel's
    // /etc/ssl/certs/ca-certificates.crt), sed, find/xargs, unzip, tar.
    ("pool/main/c/curl/curl_7.88.1-10+deb12u15_amd64.deb", "0dd9b6bf7a0bd11af2d68a52ec44c2a223fa7c11f9104c36ce1047e1137d4a8f"),
    ("pool/main/c/curl/libcurl4_7.88.1-10+deb12u15_amd64.deb", "3042904de01f9c4fbdcf1452b8f81abedcf2b015f9b9deba109063322b5bd68b"),
    ("pool/main/s/sed/sed_4.9-1+deb12u1_amd64.deb", "fd557efeee8aae4619c2cb7f68aadccb804322ad4a99ab048aaae5901d253885"),
    ("pool/main/f/findutils/findutils_4.9.0-4_amd64.deb", "5dd86bd0af4aa73f067dfd6b8339dd868f2dd84056aa79db29d1206d4fbc5e04"),
    ("pool/main/u/unzip/unzip_6.0-28_amd64.deb", "b3d9529c34382cc8d2e6cc8299a18536504edbc284b9133ffbe522704865068e"),
    ("pool/main/t/tar/tar_1.34+dfsg-1.2+deb12u1_amd64.deb", "24fb92e98c2969171f81a8b589263d705f6b1670f95d121cd74c810d4605acc3"),
    ("pool/main/b/bzip2/libbz2-1.0_1.0.8-5+b1_amd64.deb", "54149da3f44b22d523b26b692033b84503d822cc5122fed606ea69cc83ca5aeb"),
    // 21.12: what agents call through /bin/sh all the time (`ps aux | awk
    // ...` of Claude Code was «awk: command not found»): awk (mawk, Debian's
    // default awk), grep, procps (ps, top, free, pgrep, pkill, uptime,
    // watch - /proc/<pid> of the Linux layer), diff/cmp, less, file, which.
    ("pool/main/m/mawk/mawk_1.3.4.20200120-3.1_amd64.deb", "bcbc83f391854ea9d50ce2a4101aacf330de3b8b71d81a798faadba14a157f78"),
    ("pool/main/g/grep/grep_3.8-5_amd64.deb", "3264acea728df3c48a54f20e9291b965130e306b9d00adac76647049da7196df"),
    ("pool/main/p/procps/procps_4.0.2-3_amd64.deb", "d9d0e75779cb79af869181f17b93c5c263a2b89cac6a0193c436160a4483ddc1"),
    ("pool/main/p/procps/libproc2-0_4.0.2-3_amd64.deb", "e82ba5d01929eafb8b9954606a3c38b0332a987c2b3432388b4ee7365e54deae"),
    ("pool/main/n/ncurses/libncursesw6_6.4-4_amd64.deb", "98fa7a53dc565a38b65fb70422ad08001bf5361d8fbc74255280c329996a6bec"),
    ("pool/main/s/systemd/libsystemd0_252.39-1~deb12u2_amd64.deb", "013c07514a9e4933b2d5c098018695a6aa42d085dbc483ce2c094a954c8a1b0a"),
    ("pool/main/libg/libgcrypt20/libgcrypt20_1.10.1-3+deb12u1_amd64.deb", "e7a56552139c693904a6f9712234c05fe918353273a7cbdb5e62f423ad71bb97"),
    ("pool/main/libg/libgpg-error/libgpg-error0_1.46-1_amd64.deb", "89944ee11d7370ce6ef46fc52f094c4a6512eff8943ec4c6ebefeae6360ceada"),
    ("pool/main/l/lz4/liblz4-1_1.9.4-1_amd64.deb", "64cde86cef1deaf828bd60297839b59710b5cd8dc50efd4f12643caaee9389d3"),
    ("pool/main/x/xz-utils/liblzma5_5.4.1-1+deb12u1_amd64.deb", "f96d8876b53ec89d76a992bc199679b818cf518225a768954d9451fb556a4eb7"),
    ("pool/main/d/diffutils/diffutils_3.8-4_amd64.deb", "8bdfedc14c1035e3750e9f055ac9c1ecd9b5d05d9e6dc6466c4e9237eef407dd"),
    ("pool/main/l/less/less_590-2.1~deb12u2_amd64.deb", "3c4ee8ce5e0f625e1169da9584e309c375a8a68e22de5821461d14446825cc1a"),
    ("pool/main/f/file/file_5.44-3_amd64.deb", "2c57221bf8cc0ff5d2295ececb9215cc1b9ff9040dacb152c385bba3087ab1df"),
    ("pool/main/f/file/libmagic1_5.44-3_amd64.deb", "a241c2adc7438a7e217f32544028489981768a349d3e48673392703255c7b88e"),
    ("pool/main/f/file/libmagic-mgc_5.44-3_amd64.deb", "bad01673ba5dfb9b5db4f3ae6a71f18d492cb6801eab45ad3c7d483c0a1f6ad2"),
    ("pool/main/d/debianutils/debianutils_5.7-0.5~deb12u1_amd64.deb", "55f951359670eb3236c9e2ccd5fac9ccb3db734f5a22aff21589e7a30aee48c9"),
];

/// Где искать библиотеки в пакетах Debian.
const LIB_DIRS: [&str; 4] = ["usr/lib/x86_64-linux-gnu", "lib/x86_64-linux-gnu", "usr/lib", "lib"];

/// Программы Debian: путь в пакете и имя в `libexec` (в `bin` — сценарий).
const PROGRAMS: [(&str, &str); 29] = [
    ("usr/bin/git", "git-core/git"),
    ("usr/bin/rg", "rg"),
    ("usr/bin/ssh", "ssh"),
    ("usr/bin/scp", "scp"),
    ("usr/bin/sftp", "sftp"),
    ("usr/bin/ssh-keygen", "ssh-keygen"),
    ("usr/bin/ssh-add", "ssh-add"),
    ("usr/bin/ssh-agent", "ssh-agent"),
    ("usr/bin/curl", "curl"),
    ("bin/sed", "sed"),
    ("usr/bin/find", "find"),
    ("usr/bin/xargs", "xargs"),
    ("usr/bin/unzip", "unzip"),
    ("bin/tar", "tar"),
    ("usr/bin/funzip", "funzip"),
    // 21.12 (see PACKAGES).
    ("usr/bin/mawk", "awk"),
    ("usr/bin/mawk", "mawk"),
    ("bin/grep", "grep"),
    ("bin/ps", "ps"),
    ("usr/bin/top", "top"),
    ("usr/bin/free", "free"),
    ("usr/bin/pgrep", "pgrep"),
    // pgrep acts as pkill by its name.
    ("usr/bin/pkill", "pkill"),
    ("usr/bin/uptime", "uptime"),
    ("usr/bin/watch", "watch"),
    ("usr/bin/diff", "diff"),
    ("usr/bin/cmp", "cmp"),
    ("usr/bin/less", "less"),
    ("usr/bin/file", "file"),
];

/// Общее окружение сценариев пакета: `PATH` с Node, программами npm и
/// `~/.local/bin`, префикс npm в доме, `SHELL` (агенты зовут им команды; ядро
/// его не даёт).
const ENV_SH: &str = r#"# Environment of the nodejs package of FossAi (sourced by its scripts).
N=/opt/nodejs
NODE=$N/libexec/node
[ -n "$HOME" ] || HOME=/root
export HOME
export NPM_CONFIG_PREFIX="${NPM_CONFIG_PREFIX:-$HOME/.npm-global}"
case ":$PATH:" in
*":$N/bin:"*) ;;
*) export PATH="$N/bin:$NPM_CONFIG_PREFIX/bin:$HOME/.local/bin:${PATH:-/usr/local/bin:/usr/bin:/bin}" ;;
esac
export SHELL="${SHELL:-/bin/bash}"
export GIT_EXEC_PATH=$N/libexec/git-core
export GIT_TEMPLATE_DIR=$N/share/git-core/templates
"#;

/// `npm`: npm-cli.js Node; после глобальной установки или удаления —
/// сценарии программ в `~/.local/bin`.
const NPM: &str = r#"#!/bin/bash
# npm of the nodejs package of FossAi.
. /opt/nodejs/share/fossai/env.sh
mkdir -p "$NPM_CONFIG_PREFIX/lib" "$NPM_CONFIG_PREFIX/bin" 2>/dev/null
"$NODE" "$N/lib/node_modules/npm/bin/npm-cli.js" "$@"
code=$?
case " $* " in
*" -g "*|*" --global "*|*" --location=global "*|*" -g"*)
    "$NODE" "$N/share/fossai/shims.js" ;;
esac
exit $code
"#;

/// `node`: the program with the package's environment.
const NODE_SH: &str = r#"#!/bin/bash
# node of the nodejs package of FossAi (the program is libexec/node).
. /opt/nodejs/share/fossai/env.sh
exec "$NODE" "$@"
"#;

/// `npx` и `corepack` — их сценарии Node.
const NPX: &str = r#"#!/bin/bash
# npx of the nodejs package of FossAi.
. /opt/nodejs/share/fossai/env.sh
exec "$NODE" "$N/lib/node_modules/npm/bin/npx-cli.js" "$@"
"#;

const COREPACK: &str = r#"#!/bin/bash
# corepack of the nodejs package of FossAi.
. /opt/nodejs/share/fossai/env.sh
exec "$NODE" "$N/lib/node_modules/corepack/dist/corepack.js" "$@"
"#;

/// Сценарии `~/.local/bin/<имя>` для программ глобальных пакетов npm.
const SHIMS_JS: &str = r#"// Bash scripts in ~/.local/bin for the programs of global npm packages
// (nodejs package of FossAi): npm's own links live in the Linux layer, the
// FossAi shell finds programs by name only as real files.
'use strict';
const fs = require('fs');
const path = require('path');
const os = require('os');
const prefix = process.env.NPM_CONFIG_PREFIX || path.join(os.homedir(), '.npm-global');
const mods = path.join(prefix, 'lib', 'node_modules');
const out = path.join(os.homedir(), '.local', 'bin');
const MARK = '# fossai-npm-shim';
const list = (dir) => { try { return fs.readdirSync(dir); } catch { return []; } };
const want = new Map();
for (const name of list(mods)) {
  const pkgs = name.startsWith('@') ? list(path.join(mods, name)).map((sub) => `${name}/${sub}`) : [name];
  for (const pkg of pkgs) {
    let meta;
    try { meta = JSON.parse(fs.readFileSync(path.join(mods, pkg, 'package.json'), 'utf8')); } catch { continue; }
    let bin = meta.bin || {};
    if (typeof bin === 'string') bin = { [pkg.split('/').pop()]: bin };
    for (const [cmd, rel] of Object.entries(bin)) {
      if (!/^[\w.@+-]+$/.test(cmd)) continue;
      want.set(cmd, { pkg, target: path.join(mods, pkg, rel) });
    }
  }
}
fs.mkdirSync(out, { recursive: true });
for (const name of list(out)) {
  const file = path.join(out, name);
  let text = '';
  try { text = fs.readFileSync(file, 'utf8'); } catch { continue; }
  if (text.includes(MARK) && !want.has(name)) { fs.unlinkSync(file); console.log(`fossai-npm: removed ${name}`); }
}
for (const [cmd, { pkg, target }] of want) {
  let head = Buffer.alloc(0);
  try { const fd = fs.openSync(target, 'r'); head = Buffer.alloc(128); const n = fs.readSync(fd, head, 0, 128, 0); head = head.subarray(0, n); fs.closeSync(fd); } catch {}
  const first = head.toString('latin1').split('\n')[0];
  // A script for node (or without #!) runs under our node; anything else
  // (ELF, sh) runs as it is.
  const viaNode = !head.subarray(0, 4).equals(Buffer.from([0x7f, 0x45, 0x4c, 0x46])) && (!first.startsWith('#!') || /node/.test(first));
  // Native programs (Bun builds of Claude Code and OpenCode, Rust) run
  // through fossai-jit-exec, which passes them the package's `jit` right:
  // Bun's JavaScriptCore needs write+execute memory (OpenCode's bun:ffi has
  // no other way). FOSSAI_AGENT_JIT=0 runs them without it.
  const run = viaNode
    ? `exec "$NODE" "${target}" "$@"`
    : `[ "$FOSSAI_AGENT_JIT" = 0 ] && exec "${target}" "$@"\nexec "$N/libexec/fossai-jit-exec" "${target}" "$@"`;
  const text = `#!/bin/bash\n${MARK} ${pkg}\n. /opt/nodejs/share/fossai/env.sh\n${run}\n`;
  const file = path.join(out, cmd);
  let old = '';
  try { old = fs.readFileSync(file, 'utf8'); } catch {}
  if (old && !old.includes(MARK)) { console.log(`fossai-npm: ${file} is not ours, left`); continue; }
  if (old !== text) { fs.writeFileSync(file, text, { mode: 0o755 }); console.log(`fossai-npm: ${cmd} -> ${pkg}`); }
}
console.log(`fossai-npm: ${want.size} program(s) in ${out}`);
"#;

/// Самопроверка Node на слое Linux (`node /opt/nodejs/share/fossai/nodecheck.js`,
/// сценарий `ai-agents`): то, на чём стоят агенты — потоки, дочерние процессы
/// через `PATH` и `/bin/sh`, сжатие, криптография, сокеты, HTTPS к реестру npm,
/// терминал.
const NODECHECK_JS: &str = r#"// Self-check of Node.js on the FossAi Linux layer (nodejs package).
'use strict';
const results = [];
const check = async (name, fn) => {
  const started = Date.now();
  try {
    const detail = await fn();
    results.push(true);
    console.log(`nodecheck: ok   ${name}${detail ? ' - ' + detail : ''} (${Date.now() - started} ms)`);
  } catch (err) {
    results.push(false);
    console.log(`nodecheck: FAIL ${name} - ${(err && (err.stack || err.message)) || err}`.split('\n').slice(0, 4).join(' | '));
  }
};
(async () => {
  const os = require('os');
  const cp = require('child_process');
  await check('platform', () => `${process.version} ${process.platform}-${process.arch}, ${os.cpus().length} cpu, ${Math.round(os.totalmem() / 1048576)} MiB, home ${os.homedir()}, user ${os.userInfo().username}`);
  await check('fs', () => {
    const fs = require('fs'), path = require('path');
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'nodecheck-'));
    fs.writeFileSync(path.join(dir, 'a.txt'), 'hello');
    fs.renameSync(path.join(dir, 'a.txt'), path.join(dir, 'b.txt'));
    const text = fs.readFileSync(path.join(dir, 'b.txt'), 'utf8');
    fs.symlinkSync(path.join(dir, 'b.txt'), path.join(dir, 'link'));
    const viaLink = fs.readFileSync(path.join(dir, 'link'), 'utf8');
    fs.rmSync(dir, { recursive: true, force: true });
    if (text !== 'hello' || viaLink !== 'hello') throw new Error(`read ${text}/${viaLink}`);
    return `${dir}, symlink ok`;
  });
  await check('worker_threads', () => new Promise((resolve, reject) => {
    const { Worker } = require('worker_threads');
    const w = new Worker('const { parentPort } = require("worker_threads"); let s = 0; for (let i = 0; i < 1e6; i++) s += i; parentPort.postMessage(s);', { eval: true });
    w.once('message', (s) => resolve(`sum ${s}`));
    w.once('error', reject);
  }));
  await check('spawn /bin/sh', () => cp.execSync('echo $((6*7)) $SHELL', { encoding: 'utf8' }).trim());
  await check('git in PATH', () => cp.execFileSync('git', ['--version'], { encoding: 'utf8' }).trim());
  await check('rg in PATH', () => cp.execFileSync('rg', ['--version'], { encoding: 'utf8' }).split('\n')[0]);
  await check('spawn async + pipes', () => new Promise((resolve, reject) => {
    const child = cp.spawn('bash', ['-c', 'read x; echo "got $x"; exit 3']);
    let out = '';
    child.stdout.on('data', (d) => (out += d));
    child.on('error', reject);
    child.on('close', (code) => (code === 3 && out.trim() === 'got ping' ? resolve(`exit ${code}, ${out.trim()}`) : reject(new Error(`code ${code} out ${out}`))));
    child.stdin.end('ping\n');
  }));
  await check('zlib + crypto', () => {
    const zlib = require('zlib'), crypto = require('crypto');
    const data = Buffer.alloc(1 << 20, 'a');
    const back = zlib.gunzipSync(zlib.gzipSync(data));
    if (!back.equals(data)) throw new Error('gzip mismatch');
    const br = zlib.brotliDecompressSync(zlib.brotliCompressSync(data));
    if (!br.equals(data)) throw new Error('brotli mismatch');
    return crypto.createHash('sha256').update('fossai').digest('hex').slice(0, 16);
  });
  await check('tcp loopback', () => new Promise((resolve, reject) => {
    const net = require('net');
    const server = net.createServer((s) => s.end('pong'));
    server.listen(0, '127.0.0.1', () => {
      const c = net.connect(server.address().port, '127.0.0.1');
      let got = '';
      c.on('data', (d) => (got += d));
      c.on('end', () => { server.close(); got === 'pong' ? resolve('pong') : reject(new Error(got)); });
      c.on('error', reject);
    });
  }));
  await check('dns', async () => (await require('dns').promises.lookup('registry.npmjs.org')).address);
  await check('https fetch', async () => {
    const res = await fetch('https://registry.npmjs.org/-/ping');
    return `HTTP ${res.status}`;
  });
  await check('tty', () => `stdin ${process.stdin.isTTY ? 'tty' : 'not tty'}, stdout ${process.stdout.isTTY ? `tty ${process.stdout.columns}x${process.stdout.rows}` : 'not tty'}`);
  if (process.stdin.isTTY) {
    await check('raw mode', () => { process.stdin.setRawMode(true); process.stdin.setRawMode(false); return 'set and reset'; });
  }
  const ok = results.filter(Boolean).length;
  console.log(`nodecheck: done, ${ok}/${results.length} ok`);
  process.exit(ok === results.length ? 0 : 1);
})();
"#;

/// `fossai-ai-check [агент…]`: поставлены ли агенты и отвечают ли они на
/// `--version` и `--help` (коды выхода, первые строки) — без ключей API.
const AI_CHECK: &str = r#"#!/bin/bash
# fossai-ai-check [agent...]: do the AI coding agents answer --version and
# --help (nodejs package of FossAi). No API keys are used.
. /opt/nodejs/share/fossai/env.sh
[ $# -gt 0 ] || set -- claude codex opencode gemini
ok=0; all=0
for a in "$@"; do
    all=$((all + 1))
    if ! command -v "$a" >/dev/null 2>&1; then
        echo "ai-check: $a: not installed"
        continue
    fi
    start=$(date +%s)
    out=$(timeout 300 "$a" --version 2>&1 </dev/null); code=$?
    first=$(printf '%s\n' "$out" 2>/dev/null | head -n 3 2>/dev/null | tr '\n' ' ' | cut -c1-200)
    echo "ai-check: $a --version -> exit $code in $(( $(date +%s) - start )) s: $first"
    start=$(date +%s)
    help=$(timeout 300 "$a" --help 2>&1 </dev/null); hcode=$?
    usage=""; lines=0
    while IFS= read -r l; do
        lines=$((lines + 1))
        [ -z "$usage" ] && case "${l,,}" in *usage*) usage=${l:0:160} ;; esac
    done <<< "$help"
    echo "ai-check: $a --help -> exit $hcode in $(( $(date +%s) - start )) s, $lines lines: $usage"
    [ $code -eq 0 ] && [ $hcode -eq 0 ] && ok=$((ok + 1))
done
# Processors as Node sees them (libuv reads /proc/stat).
echo "ai-check: node sees $("$NODE" -e 'console.log(require("os").cpus().length)' 2>&1) cpu(s)"
# Bluegent as the PC: OpenSSH's sftp-server where Bluegent looks for it, and
# a real exchange with it (sftp -D talks to a local server without ssh).
for p in /usr/lib/openssh/sftp-server /usr/libexec/sftp-server /usr/libexec/openssh/sftp-server; do
    if [ -x "$p" ]; then echo "ai-check: sftp-server at $p"; else echo "ai-check: sftp-server missing at $p"; fi
done
d=$(mktemp -d)
printf 'fossai sftp check\n' > "$d/a.txt"
printf 'put %s/a.txt %s/b.txt\nget %s/b.txt %s/c.txt\nls %s\n' "$d" "$d" "$d" "$d" "$d" > "$d/batch"
if timeout 60 sftp -D /usr/lib/openssh/sftp-server -b "$d/batch" > "$d/out" 2>&1 && [ "$(cat "$d/c.txt" 2>/dev/null)" = "fossai sftp check" ]; then
    echo "ai-check: sftp-server answers: put, get, ls"
else
    echo "ai-check: sftp-server FAILED: $(tr '\n' ' ' < "$d/out" | cut -c1-200)"
fi
rm -rf "$d"
echo "ai-check: done, $ok/$all agent(s) answer"
"#;

/// Сценарий программы Debian: свои библиотеки и окружение пакета.
fn wrapper(name: &str, program: &str) -> String {
    // `file`: libmagic looks for its base in /usr/lib/file (21.12).
    let magic = if name == "file" { "export MAGIC=${MAGIC:-$N/share/misc/magic.mgc}\n" } else { "" };
    format!(
        "#!/bin/bash\n# {name} of the nodejs package of FossAi (Debian 12).\n. /opt/nodejs/share/fossai/env.sh\nexport LD_LIBRARY_PATH=$N/lib/deb${{LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}}\n{magic}exec $N/libexec/{program} \"$@\"\n"
    )
}

/// Скачать (или взять из кеша) архив Node.js и сверить хеш.
fn fetch_node() -> Result<Vec<u8>> {
    let cache = sdk::root().join("thirdparty/nodejs");
    fs::create_dir_all(&cache)?;
    let file = cache.join(URL.rsplit('/').next().unwrap_or("node.tar.xz"));
    if !file.is_file() || digest(&fs::read(&file)?) != SHA256 {
        say!("> curl {URL}");
        let status = std::process::Command::new("curl")
            .args(["--location", "--fail", "--silent", "--show-error", "--output"])
            .arg(&file)
            .arg(URL)
            .status()
            .context("не удалось запустить curl")?;
        if !status.success() {
            bail!("не скачался {URL} ({status})");
        }
    }
    let bytes = fs::read(&file)?;
    let got = digest(&bytes);
    if got != SHA256 {
        bail!("хеш архива Node.js не тот: приехало {got}, ожидалось {SHA256}; файл оставлен: {}", file.display());
    }
    Ok(bytes)
}

/// Скачать Node.js и пакеты Debian и собрать `nodejs-24.fpk`.
pub fn build(arch: Arch) -> Result<()> {
    if arch != Arch::X86_64 {
        return Ok(());
    }
    // Node.js: `bin/node` и `lib/node_modules` (npm, corepack) как есть.
    let archive = fetch_node()?;
    let mut tar = Vec::new();
    lzma_rs::xz_decompress(&mut std::io::BufReader::new(&archive[..]), &mut tar).map_err(|err| anyhow::anyhow!("xz: {err:?}"))?;
    let mut node: BTreeMap<String, Node> = BTreeMap::new();
    read_tar(&tar, &mut node).context("архив Node.js не разобран")?;
    drop(tar);
    let top = format!("node-v{VERSION}-linux-x64/");
    let mut files: Vec<(String, Vec<u8>, u32)> = Vec::new();
    for (path, entry) in &node {
        let Some(rest) = path.strip_prefix(&top) else { continue };
        let keep = rest == "bin/node" || rest == "LICENSE" || rest.starts_with("lib/node_modules/");
        if !keep {
            continue;
        }
        let (data, mode) = match entry {
            Node::Dir => continue,
            Node::File { data, mode } => (data.clone(), *mode),
            Node::Link(_) => match follow(&node, path, 0) {
                Some((data, mode)) => (data.clone(), mode),
                None => continue,
            },
        };
        // `node` itself lives in `libexec`; `bin/node` is a script with the
        // package's PATH (git, rg, npm programs), so `node x.js` typed in the
        // shell finds them too.
        let to = match rest {
            "LICENSE" => String::from("share/doc/node/LICENSE"),
            "bin/node" => String::from("libexec/node"),
            other => other.to_string(),
        };
        files.push((to, data, mode));
    }
    let Some((_, node_elf, _)) = files.iter().find(|(path, _, _)| path == "libexec/node") else {
        bail!("в архиве Node.js нет bin/node");
    };
    let node_needs = needed(node_elf).context("bin/node: не разобран ELF")?;
    say!("nodejs: Node.js {VERSION} — {} файлов, нужны {}", files.len(), node_needs.join(" "));
    drop(node);

    // Debian: программы, их библиотеки (чего нет в корне), git-core.
    let cache = sdk::root().join("thirdparty/debian");
    fs::create_dir_all(&cache)?;
    let mut base: BTreeMap<String, Node> = BTreeMap::new();
    unpack(&cache, &crate::debian::PACKAGES, &mut base)?;
    let mut deb: BTreeMap<String, Node> = BTreeMap::new();
    unpack(&cache, &PACKAGES, &mut deb)?;
    let in_base = |name: &str| LIB_DIRS.iter().any(|dir| follow(&base, &format!("{dir}/{name}"), 0).is_some());

    let mut todo: Vec<(String, String)> = node_needs.iter().map(|name| (name.clone(), String::from("node"))).collect();
    let elf = |files: &mut Vec<(String, Vec<u8>, u32)>, todo: &mut Vec<(String, String)>, from: &str, to: String| -> Result<()> {
        let Some((data, mode)) = follow(&deb, from, 0) else {
            bail!("в пакетах Debian нет {from}");
        };
        let by = to.rsplit('/').next().unwrap_or(&to).to_string();
        todo.extend(needed(data).with_context(|| format!("{from}: не разобран ELF"))?.into_iter().map(|name| (name, by.clone())));
        files.push((to, data.clone(), mode));
        Ok(())
    };
    for (from, to) in PROGRAMS {
        elf(&mut files, &mut todo, from, format!("libexec/{to}"))?;
        let name = to.rsplit('/').next().unwrap_or(to);
        files.push((format!("bin/{name}"), wrapper(name, to).into_bytes(), 0o755));
    }
    elf(&mut files, &mut todo, "usr/lib/openssh/sftp-server", String::from("libexec/sftp-server"))?;
    files.push((String::from("bin/sftp-server"), wrapper("sftp-server", "sftp-server").into_bytes(), 0o755));
    // git-core: всё, что не копия самого `git` (встроенные команды `git-add`
    // и прочие — та же программа, их зовёт `git` в себе; полторы сотни копий
    // по четыре мегабайта не нужны). Сценарии оболочки и `git-remote-https`
    // — как есть.
    let git = follow(&deb, "usr/bin/git", 0).map(|(data, _)| data.clone()).unwrap_or_default();
    let core: Vec<String> = deb.keys().filter(|path| path.starts_with("usr/lib/git-core/")).cloned().collect();
    let mut core_count = 0;
    for path in core {
        let Some((data, mode)) = follow(&deb, &path, 0) else { continue };
        let name = path.trim_start_matches("usr/lib/git-core/");
        if name == "git" || *data == git {
            continue;
        }
        if data.starts_with(b"\x7fELF") {
            elf(&mut files, &mut todo, &path, format!("libexec/git-core/{name}"))?;
        } else {
            files.push((format!("libexec/git-core/{name}"), data.clone(), mode));
        }
        core_count += 1;
    }
    for path in deb.keys().filter(|path| path.starts_with("usr/share/git-core/templates/")).cloned().collect::<Vec<_>>() {
        if let Some((data, mode)) = follow(&deb, &path, 0) {
            files.push((path.trim_start_matches("usr/").to_string(), data.clone(), mode));
        }
    }
    say!("nodejs: git-core — {core_count} программ и сценариев");

    // Библиотеки по `DT_NEEDED`: из пакетов — в `lib/deb`, из корня — мимо.
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut missing: Vec<String> = Vec::new();
    let (mut from_deb, mut from_base) = (0, 0);
    while let Some((name, by)) = todo.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if in_base(&name) || name.starts_with("ld-linux") {
            from_base += 1;
            continue;
        }
        let found = LIB_DIRS.iter().find_map(|dir| follow(&deb, &format!("{dir}/{name}"), 0));
        if let Some((data, mode)) = found {
            todo.extend(needed(data).with_context(|| format!("{name}: не разобран ELF"))?.into_iter().map(|next| (next, name.clone())));
            files.push((format!("lib/deb/{name}"), data.clone(), mode));
            from_deb += 1;
            continue;
        }
        missing.push(format!("{name} (нужна {by})"));
    }
    say!("nodejs: библиотек из пакетов Debian {from_deb}, из корня Debian 12 {from_base}");
    if !missing.is_empty() {
        bail!("nodejs: не нашлись библиотеки: {}", missing.join(", "));
    }

    // 21.12: the base of `file`, `which` (a sh script of debianutils),
    // `egrep`/`fgrep` as in grep 3.8.
    let Some((magic, _)) = follow(&deb, "usr/lib/file/magic.mgc", 0) else {
        bail!("в libmagic-mgc нет usr/lib/file/magic.mgc");
    };
    files.push((String::from("share/misc/magic.mgc"), magic.clone(), 0o644));
    let Some((which, _)) = follow(&deb, "usr/bin/which.debianutils", 0) else {
        bail!("в debianutils нет usr/bin/which.debianutils");
    };
    files.push((String::from("bin/which"), which.clone(), 0o755));
    for (name, flag) in [("egrep", "-E"), ("fgrep", "-F")] {
        files.push((format!("bin/{name}"), format!("#!/bin/bash\n# {name} of the nodejs package of FossAi.\nexec grep {flag} \"$@\"\n").into_bytes(), 0o755));
    }

    // Свои сценарии.
    files.push((String::from("share/fossai/env.sh"), ENV_SH.as_bytes().to_vec(), 0o644));
    files.push((String::from("share/fossai/shims.js"), SHIMS_JS.as_bytes().to_vec(), 0o644));
    files.push((String::from("share/fossai/nodecheck.js"), NODECHECK_JS.as_bytes().to_vec(), 0o644));
    files.push((String::from("bin/fossai-ai-check"), AI_CHECK.as_bytes().to_vec(), 0o755));
    files.push((String::from("bin/npm"), NPM.as_bytes().to_vec(), 0o755));
    files.push((String::from("bin/npx"), NPX.as_bytes().to_vec(), 0o755));
    files.push((String::from("bin/node"), NODE_SH.as_bytes().to_vec(), 0o755));
    let jit_exec = crate::debian::build_glibc_probe("fossai-jit-exec.c")?;
    files.push((String::from("libexec/fossai-jit-exec"), jit_exec, 0o755));
    files.push((String::from("bin/corepack"), COREPACK.as_bytes().to_vec(), 0o755));

    let mut builder = Builder::new(Kind::Package, "nodejs", "24");
    builder.field("summary", "Node.js 24 LTS with npm for AI coding agents (Claude Code, Codex, OpenCode, Gemini CLI), git, ripgrep, OpenSSH, awk, grep, procps, diff, less, file from Debian 12");
    builder.field("about", "Node.js и npm для ИИ-агентов: npm install -g, git, ripgrep, ssh");
    // `jit`: V8 keeps its code in write+execute pages (no PKU here) - without
    // it Node dies at start in `OS::SetPermissions`. Native agents from npm
    // (Codex, OpenCode on Bun) live in the home and inherit it from node.
    builder.field("permissions", "files net jit");
    builder.requires("debian");
    let mut bytes = 0usize;
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for (path, data, mode) in &files {
        if !paths.insert(path.clone()) {
            continue;
        }
        bytes += data.len();
        builder.file(&Entry { path: path.clone(), mode: (*mode & 0o7777) as u16, uid: 0, gid: 0, data: data.clone() });
    }
    let out = package_path();
    fs::create_dir_all(out.parent().unwrap())?;
    fs::write(&out, builder.finish())?;
    say!("nodejs: {} — {} файлов, {} МиБ", out.display(), paths.len(), bytes / (1024 * 1024));
    Ok(())
}
