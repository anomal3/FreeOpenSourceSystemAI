# FossAi DDK

Read and follow `/opt/ddk/AGENTS.md` (the same file next to this one): how to find the driver of Linux v6.12 for a device of this machine, port it with `ddk new/build`, run and check it with `ddk run/test`, and finish with `ddk submit`, which the person confirms on the screen. All your files go into `~/ddk/<name>`; never edit `/opt/ddk` or the sources of Linux. A driver written in Rust (crate `fossai-driver`, `ddk new --lang rust`, component `ddk-rust`): section "Rust" at the end of AGENTS.md.
