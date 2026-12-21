//! Пакет-образец `demo` сценария `appwiz-traces` (21.12, «Программы и
//! компоненты»): маленький `.fpk` с программой `bin/demo`
//! (`crates/user-progs/src/bin/uninstdemo.rs`), которая при первом запуске
//! оставляет настройки, кэш, данные, ключи реестра, связь `.demo`, значок на
//! столе и файл в `/opt/demo/data`; системные следы (`/etc/demo.cfg`,
//! `/var/lib/demo`, системный раздел реестра `demo`) кладёт стенд — от root,
//! как их положила бы служба пакета.
//!
//! Имя то же, что у пробного сетевого компонента `components-online` (там
//! `demo` 1.0 качается из репозитория стенда); версия здесь старше по
//! номеру (`2.0`), сценарий сначала снимает тот компонент.

use std::fs;

use anyhow::{Context, Result};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::arch::Arch;
use crate::build;

/// Имя файла в `/media`.
pub const FILE: &str = "demo-2.0.fpk";

/// Файлы, которые стенд кладёт на раздел состояния от root.
pub const SYSTEM_FILES: [(&str, &str); 3] = [
    ("etc/demo.cfg", "# Demo: system settings (the harness, appwiz-traces)\nservice=off\n"),
    ("var/lib/demo/state", "demo system state\n"),
    ("etc/registry/demo.reg", "# FossAi settings hive 'demo': key=value per line (reg get/set/rm in the shell)\nlicense=accepted\n"),
];

pub fn package(arch: Arch, release: bool) -> Result<Vec<u8>> {
    let path = build::packaged_program(arch, release, "uninstdemo")?;
    let program = fs::read(&path).with_context(|| format!("не удалось прочитать {}", path.display()))?;
    let mut demo = Builder::new(Kind::Package, "demo", "2.0");
    demo.field("caption", "Demo");
    demo.field("summary", "Пакет-образец «Программ и компонентов»: оставляет следы при первом запуске");
    demo.field("start", "/opt/demo/bin/demo");
    demo.field("opens", "demo");
    demo.file(&Entry { path: String::from("bin/demo"), mode: 0o755, uid: 0, gid: 0, data: program });
    demo.file(&Entry { path: String::from("share/readme.txt"), mode: 0o644, uid: 0, gid: 0, data: b"Demo 2.0 - the sample package of appwiz-traces.\n".to_vec() });
    Ok(demo.finish())
}
