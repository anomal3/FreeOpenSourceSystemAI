// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! `/bin/rxapps` (22.12): программы FossAi на RustXaml одним файлом, как
//! `/bin/coreutils`. Программа - по имени: `/bin/appwiz` и другие -
//! заглушки `#!/bin/rxapps`, ядро запускает `rxapps /bin/appwiz <аргументы>`;
//! можно и прямо: `rxapps regedit <аргументы>`.

/// Имена программ (они же - заглушки в `/bin`).
const APPS: [&str; 6] = ["appwiz", "control", "filecopy", "regedit", "taskmgr", "resmon"];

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
        "control" => control::main(rest),
        "filecopy" => filecopy::main(rest),
        "regedit" => regedit::main(rest),
        "taskmgr" => taskmgr::main(rest),
        // «Монитор ресурсов» влит в Диспетчер задач (23.12): старое имя открывает «Производительность».
        "resmon" => {
            let mut with_page = vec![String::from("--page"), String::from("performance")];
            with_page.extend(rest);
            taskmgr::main(with_page)
        }
        _ => {
            println!("rxapps: unknown program '{name}', one of: {}", APPS.join(", "));
            std::process::exit(2);
        }
    }
}
