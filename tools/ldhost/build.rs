// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев

//! Links the C part of the host: the layer `compat/` and the drivers of Linux
//! in `linux/`, compiled by `cargo xtask` (`xtask/src/ldhost_c.rs`) into one
//! archive whose path comes in `LDHOST_LINUX_LIB`. Whole: `module_init()` of a
//! driver is reached only through the generated table, and nothing of a
//! driver should be dropped for looking unused.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=LDHOST_LINUX_LIB");
    println!("cargo:rerun-if-changed=build.rs");
    let Some(lib) = std::env::var_os("LDHOST_LINUX_LIB") else {
        println!(
            "cargo:warning=LDHOST_LINUX_LIB is not set: the C part of the host (compat + Linux drivers) is built by \
             `cargo xtask build`; without it the host does not link"
        );
        return;
    };
    let lib = PathBuf::from(lib);
    println!("cargo:rerun-if-changed={}", lib.display());
    if let Some(dir) = lib.parent() {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    println!("cargo:rustc-link-lib=static:+whole-archive=ldhost_linux");
}
