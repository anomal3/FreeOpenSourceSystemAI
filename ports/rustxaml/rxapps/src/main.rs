// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! `/bin/rxapps` (22.12): программы FossAi на RustXaml одним файлом, как
//! `/bin/coreutils`. Программа - по имени: `/bin/appwiz` и другие -
//! заглушки `#!/bin/rxapps`, ядро запускает `rxapps /bin/appwiz <аргументы>`;
//! можно и прямо: `rxapps regedit <аргументы>`.

/// Имена программ (они же - заглушки в `/bin`).
const APPS: [&str; 3] = ["appwiz", "regedit", "taskmgr"];

fn main() {
    let mut args: Vec<String> = std::env::args().collect();
    let base = |arg: &str| String::from(arg.rsplit('/').next().unwrap_or(arg));
    if args.first().is_some_and(|first| base(first) == "rxapps") && args.len() > 1 {
        args.remove(0);
    }
    let name = args.first().map(|first| base(first)).unwrap_or_default();
    let rest: Vec<String> = args.into_iter().skip(1).collect();
    match name.as_str() {
        "appwiz" => appwiz::main(rest),
        "regedit" => regedit::main(rest),
        "taskmgr" => taskmgr::main(rest),
        _ => {
            println!("rxapps: unknown program '{name}', one of: {}", APPS.join(", "));
            std::process::exit(2);
        }
    }
}
