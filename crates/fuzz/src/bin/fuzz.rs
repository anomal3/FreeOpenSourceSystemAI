//! Прогон одной цели по времени: `fuzz <цель> <секунды> [зерно]`.
//!
//! Без аргументов печатает список целей. Падающий вход сохраняется в
//! `build/fuzz/crashes/<цель>/<зерно>-<итерация>.bin`; код возврата 1, если
//! что-то упало. Зерно каждого куска — базовое плюс номер куска, так что
//! прогон воспроизводится: тот же базовый номер и то же число кусков.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(name) = args.first() else {
        println!("использование: fuzz <цель|all> <секунды> [зерно]\nцели:");
        for target in freeos_fuzz::TARGETS {
            println!("  {:10} {}", target.name, target.about);
        }
        return ExitCode::SUCCESS;
    };
    let seconds: u64 = args.get(1).and_then(|text| text.parse().ok()).unwrap_or(60);
    let base: u64 = args.get(2).and_then(|text| text.parse().ok()).unwrap_or(1);
    let targets: Vec<&'static freeos_fuzz::Target> = if name == "all" {
        freeos_fuzz::TARGETS.iter().collect()
    } else if let Some(target) = freeos_fuzz::target(name) {
        vec![target]
    } else {
        eprintln!("нет цели {name}");
        return ExitCode::from(2);
    };

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut failed = false;
    for target in targets {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let (mut chunk, mut total, mut size) = (0u64, 0u64, 50u64);
        let started = Instant::now();
        let mut crashed = false;
        while Instant::now() < deadline {
            let seed = base.wrapping_add(chunk);
            let before = Instant::now();
            if let Some(report) = freeos_fuzz::run(target, seed, size) {
                let dir = root.join("build/fuzz/crashes").join(target.name);
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join(format!("{}-{}.bin", report.seed, report.iteration));
                let _ = std::fs::write(&path, &report.input);
                println!("ПАДЕНИЕ\n{}\nвход: {}", report.describe(), path.display());
                failed = true;
                crashed = true;
                break;
            }
            total += size;
            chunk += 1;
            // Кусок подстраивается под скорость цели: около секунды.
            let took = before.elapsed().as_secs_f64().max(0.001);
            size = ((size as f64) / took).clamp(10.0, 20_000.0) as u64;
        }
        println!(
            "{}: {} входов за {:.0} с, зёрен {}{}",
            target.name,
            total,
            started.elapsed().as_secs_f64(),
            chunk,
            if crashed { " (остановлено падением)" } else { "" }
        );
    }
    if failed { ExitCode::from(1) } else { ExitCode::SUCCESS }
}
