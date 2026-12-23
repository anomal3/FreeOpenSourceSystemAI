//! Стенд: прогон системы в QEMU без человека за клавиатурой.
//!
//! # Зачем он в репозитории
//!
//! Правило проекта — «фаза считается сделанной, когда она проверена прогоном, а
//! не осмотром». Прогон до сих пор жил в наборе сценариев PowerShell вне
//! репозитория и переписывался заново каждый раз, когда очередная фаза его
//! требовала. Переписанный стенд проверяет не то же самое, что прошлый, — а
//! значит, зелёный результат ничего не говорит о предыдущих фазах.
//!
//! # Из чего он состоит
//!
//! * [`serial`] — вывод гостя и ввод строк, через сокет;
//! * [`monitor`] — монитор QEMU: нажатия клавиш и снимки экрана;
//! * [`keys`] — раскладка US для `sendkey`;
//! * [`shot`] — перевод снимка в PNG;
//! * [`scenarios`] — собственно проверки.
//!
//! # Чем он лучше прежнего скрипта
//!
//! Тремя вещами, и каждая из них стоила отладочного дня:
//!
//! 1. **Сокеты вместо каналов.** Windows-канал съедал возврат каретки, и путь
//!    «CR как Enter» не проверялся вовсе.
//! 2. **QEMU подключается к нам.** Стенд слушает `127.0.0.1:0` и узнаёт номер
//!    порта у ядра ОС; выбирать порт заранее и надеяться, что он свободен, не
//!    приходится.
//! 3. **Одна командная строка QEMU** — [`crate::qemu::command`] — и у стенда, и
//!    у `run`. Отдельная сборка аргументов означала бы, что проверяется не та
//!    машина, которую видит человек.

mod aim;
mod chain;
mod datavol;
mod keys;
mod monitor;
mod qmp;
mod mstsc;
mod rdpclient;
mod scenarios;
mod serial;
mod shot;
mod stick;
pub(crate) mod sshkeys;
mod tlskeys;
mod tone;
mod wifiap;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::arch::Arch;
use crate::build::{self, BuildOptions};
use crate::paths;
use crate::qemu::{self, Drive, Nic, Pointer, RunOptions, UsbController};
use crate::{image, util};

pub use scenarios::{Scenario, Step, Target};

/// Сколько ждать, пока QEMU подключится к сокетам стенда.
///
/// Подключение происходит при старте процесса, до всякой прошивки, поэтому
/// десяти секунд хватает с огромным запасом. Если их не хватило — QEMU не
/// запустился, и стенд обязан показать его stderr, а не молча ждать.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Pause before the kill of an installed-disk scenario (18.12): the kernel's
/// writeback task commits the state partition every 5 s (`fs::writeback_task`),
/// plus the commit itself.
const INSTALLED_SETTLE: Duration = Duration::from_secs(7);

/// Пауза между нажатиями клавиш по умолчанию.
///
/// Двести пятьдесят миллисекунд — это не «на всякий случай». Клавиатура USB
/// опрашивается с интервалом из дескриптора конечной точки, а ядро разбирает
/// кольцо событий раз в квант планировщика; при более частых нажатиях символы
/// теряются, и сценарий падает на проверке введённого текста, хотя система
/// исправна.
const KEY_DELAY: Duration = Duration::from_millis(250);

/// Пауза между отчётами мыши.
///
/// Короче клавиатурной: движение — это серия отчётов, и пауза в четверть
/// секунды на каждый превратила бы проезд курсора через экран в полминуты.
/// Терять отчёты не страшно так, как терять символы: очередь указателя при
/// переполнении складывает приращения, а не выбрасывает их.
const POINTER_DELAY: Duration = Duration::from_millis(60);

/// Наибольшее приращение в одном отчёте boot-протокола мыши.
///
/// Байт на ось, знаковый. Взято с запасом от 127: пограничное значение не даёт
/// ничего, кроме шанса ошибиться на единицу.
const POINTER_STEP: i32 = 100;

/// Разбить перемещение на отчёты, помещающиеся в байт.
fn split_move(dx: i32, dy: i32) -> Vec<(i32, i32)> {
    let steps = (dx.abs().max(dy.abs()) + POINTER_STEP - 1) / POINTER_STEP;
    let steps = steps.max(1);
    let mut out = Vec::with_capacity(steps as usize);
    let (mut left_x, mut left_y) = (dx, dy);
    for index in 0..steps {
        let remaining = steps - index;
        // Деление с округлением к нулю плюс вычитание остатка: сумма шагов
        // обязана в точности равняться заказанному перемещению, иначе курсор
        // приезжает не туда, куда его звали.
        let step_x = left_x / remaining;
        let step_y = left_y / remaining;
        left_x -= step_x;
        left_y -= step_y;
        out.push((step_x, step_y));
    }
    out
}

pub struct TestOptions {
    /// Архитектуры прогона.
    pub arches: Vec<Arch>,
    /// Профили сборки: `false` — debug, `true` — release.
    pub profiles: Vec<bool>,
    /// Прогонять только сценарий с этим именем.
    pub only: Option<String>,
    /// Показывать окно QEMU. По умолчанию прогон идёт вслепую — снимки экрана
    /// от этого не страдают, а всплывающее окно на каждый сценарий мешает.
    pub windowed: bool,
    /// Сколько прогонов вести одновременно. Ноль — выбрать по числу ядер.
    pub jobs: usize,
    /// Only part K of N of the plan, K from 1 (`--shard K/N`, CI).
    pub shard: Option<(usize, usize)>,
    /// Scenarios left out of the run (`--skip`).
    pub skip: Vec<String>,
    /// TSV of the results (`--results`).
    pub results: Option<PathBuf>,
    /// Seconds per scenario for balancing `--shard` (`--durations`).
    pub durations: Option<PathBuf>,
    /// Print the plan and exit (`--dry-run`).
    pub dry_run: bool,
    /// Build what the plan needs and exit (`--build-only`).
    pub build_only: bool,
    /// The groups file of the installed-disk chain (`--chain-groups`, CI):
    /// with `--shard` the plan goes without the chain piece of the base, with
    /// `--segment` only the base or one segment of it (`chain`).
    pub chain_groups: Option<PathBuf>,
    /// `--segment base|K/N` (needs `chain_groups`).
    pub segment: Option<Segment>,
}

pub use chain::{Segment, parse_segment};

/// `K/N` of `--shard`: 1 <= K <= N.
pub fn parse_shard(text: &str) -> Result<(usize, usize)> {
    let (k, n) = text
        .split_once('/')
        .with_context(|| format!("--shard {text}: expected K/N, e.g. 3/16"))?;
    let k: usize = k.trim().parse().with_context(|| format!("--shard {text}: K is not a number"))?;
    let n: usize = n.trim().parse().with_context(|| format!("--shard {text}: N is not a number"))?;
    if n == 0 || k == 0 || k > n {
        bail!("--shard {text}: need 1 <= K <= N");
    }
    Ok((k, n))
}

/// Результат одного сценария.
struct Outcome {
    /// Место в порядке, в котором прогон вывел бы результаты, будь он
    /// последовательным. Воркеры заканчивают вразнобой, а итоговая таблица
    /// обязана читаться одинаково — иначе два прогона не сравнить глазами.
    order: usize,
    scenario: &'static str,
    arch: Arch,
    release: bool,
    error: Option<String>,
    /// Not run (17.12): the install that writes the shared disk failed earlier
    /// in the chain, `error` says which. Reported as `SKIP`, not as a failure:
    /// one broken install used to show up as a hundred and thirty failures
    /// «на образе … нет GPT» (cloud run 50069621773).
    skipped: bool,
    log: PathBuf,
    shots: Vec<PathBuf>,
    elapsed: Duration,
}

/// Один прогон: сценарий на конкретной машине с конкретным профилем.
#[derive(Clone)]
struct Run {
    order: usize,
    scenario: &'static Scenario,
    arch: Arch,
    release: bool,
}

/// Пачка прогонов, которую обязан отработать **один** воркер и **подряд**.
///
/// Единица планирования здесь не сценарий, а пачка, и вот почему. Половина
/// сценариев работает с диском, на который записал установщик: `install` его
/// пишет, `installed`, `write`, `ssh-shell` и ещё дюжина с него грузятся,
/// `rollback` и `update` меняют на нём активный слот, `install4k` пересоздаёт
/// его с другим размером сектора. Разложить их по разным воркерам нельзя ни в
/// каком порядке: диск у воркера свой, и сценарий, приехавший к соседу,
/// прочитал бы либо чужой диск, либо пустоту.
struct Unit {
    arch: Arch,
    release: bool,
    /// Чем эта пачка занята — для строки о начале работы.
    what: &'static str,
    runs: Vec<Run>,
}

/// Напечатать список сценариев.
pub fn list() {
    say!();
    say!("сценарии стенда:");
    for scenario in scenarios::ALL {
        say!("  {:<12} {}", scenario.name, scenario.about);
        say!("               носитель: {}", scenario.target.title());
    }
    say!();
}

/// Сколько прогонов вести одновременно, если человек не сказал.
///
/// Половина ядер, но не больше трёх. Половина — потому что один прогон это не
/// один поток: у QEMU под TCG есть поток процессора и поток ввода-вывода, а
/// рядом работает сам стенд.
///
/// # Почему потолок именно три, а не «сколько ядер выдержит»
///
/// Выигрыша выше трёх почти нет: цепочка сценариев установленной системы
/// неделима и она же самая длинная, так что общее время упирается в неё, а не
/// в число воркеров. Полный прогон в четыре потока уложил 142 минуты работы в
/// 59 минут по часам — и то же самое сделал бы третий воркер, потому что
/// одиночные сценарии кончаются задолго до цепочек.
///
/// А вот **цена** четвёртого измерима, и она не в процентах. При четырёх
/// гостях сразу два прогона из восьмидесяти девяти упали не по делу: прошивка
/// ARM не дождалась ответа NVMe (`NvmExpressPassThru: Timeout occurs`) и
/// сбросила машину сторожевым таймером посреди установки, а на x86-64 оболочка
/// гостя закончила сеанс по своему двадцатисекундному пределу простоя —
/// часы гостя идут по часам хоста и тогда, когда гостю не досталось процессора.
/// Ни то ни другое не говорит ничего о системе; и то и другое означает, что
/// прогон надо повторять. Три воркера дают то же время и не платят этим.
pub fn default_jobs() -> usize {
    let cores = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(2);
    (cores / 2).clamp(1, 3)
}

/// Scenarios that install the `nodejs` package from `/media`: a run with any
/// of them puts it on the medium (`FOSSAI_WITH_NODE=1`).
// iso-installer-cd installs the disk iso-installed-pkgs checks (`pkg install nodejs`): run
// alone, its medium must carry Node.js as the release one does (22.12).
const NODE_SCENARIOS: [&str; 4] = ["bluegent", "ai-agents", "iso-installer-cd", "iso-installed-pkgs"];
/// Installer ISO with the P52 fake stride (`FOSSAI_GOP_TEST`), 17.12.
const GOP_FAKE: &str = "iso-installer-gop-fake";
/// Installer ISO whose `Blt` says `ok` and draws nothing (`FOSSAI_GOP_TEST=silent`), 23.12.
const GOP_SILENT: &str = "iso-installer-gop-silent";
/// The disk with the slot layout from before 14.12 (`FOSSAI_OLD_SLOTS`, 23.12):
/// `install,reclaim-slots` or `install,reclaim-cut` - by name only, the disk
/// `install` leaves is not the one the other installed scenarios expect.
const OLD_SLOTS: [&str; 5] = ["reclaim-slots", "reclaim-auto", "reclaim-cut", "reclaim-ext2", "reclaim-full"];

pub fn run(opts: &TestOptions) -> Result<()> {
    let selected: Vec<&'static Scenario> = match &opts.only {
        // Через запятую — несколько сценариев одним прогоном (регрессия по
        // подборке без отдельной сборки на каждый).
        Some(name) => scenarios::ALL
            .iter()
            .filter(|s| name.split(',').any(|one| one.trim() == s.name))
            .collect(),
        // Rider отложен (`crate::rider::enabled`): его сценарии — только
        // по имени или с `FOSSAI_WITH_RIDER=1`.
        // `iso-installer-gop-fake` (17.12) needs an ISO built with
        // FOSSAI_GOP_TEST: only by name or with the switch set.
        None => scenarios::ALL
            .iter()
            .filter(|s| crate::rider::enabled() || !crate::rider::SCENARIOS.contains(&s.name))
            .filter(|s| s.name != GOP_SILENT)
            // The real internet: GitHub and the mirrors (23.12), by name only.
            .filter(|s| !matches!(s.name, "real-update" | "wifi-smb-copy"))
            .filter(|s| s.name != GOP_FAKE || std::env::var_os("FOSSAI_GOP_TEST").is_some())
            .filter(|s| !OLD_SLOTS.contains(&s.name))
            .collect(),
    };
    if selected.iter().any(|s| OLD_SLOTS.contains(&s.name)) {
        if selected.iter().filter(|s| OLD_SLOTS.contains(&s.name)).count() > 1 {
            bail!("reclaim-*: каждому нужен свой свежий диск - запустите отдельно, каждый после install");
        }
        say!("стенд: слоты по трети диска и внедрение отказов - FOSSAI_OLD_SLOTS=1 FOSSAI_FAULT_INJECT=1 для этого прогона");
        // SAFETY: no other threads exist yet.
        unsafe {
            std::env::set_var("FOSSAI_OLD_SLOTS", "1");
            std::env::set_var("FOSSAI_FAULT_INJECT", "1");
            if selected.iter().any(|s| s.name == "reclaim-ext2") {
                std::env::set_var("FOSSAI_STATE_FS", "ext2");
            }
        }
    }
    // The fake-stride ISO (P52 reproduction) is built only for a run of that
    // scenario alone: every other ISO scenario would get the broken picture.
    if selected.iter().any(|s| s.name == GOP_FAKE) && std::env::var_os("FOSSAI_GOP_TEST").is_none() {
        if selected.len() > 1 {
            bail!("{GOP_FAKE}: ISO с FOSSAI_GOP_TEST собирается только для него - запустите его отдельно");
        }
        say!("стенд: {GOP_FAKE} - FOSSAI_GOP_TEST=linear+stride2 для этого прогона");
        // SAFETY: no other threads exist yet.
        unsafe { std::env::set_var("FOSSAI_GOP_TEST", "linear+stride2") };
    }
    if selected.iter().any(|s| s.name == GOP_SILENT) {
        if selected.len() > 1 {
            bail!("{GOP_SILENT}: ISO с FOSSAI_GOP_TEST собирается только для него - запустите его отдельно");
        }
        say!("стенд: {GOP_SILENT} - FOSSAI_GOP_TEST=silent для этого прогона");
        // SAFETY: no other threads exist yet.
        unsafe { std::env::set_var("FOSSAI_GOP_TEST", "silent") };
    }
    // `--skip` (CI): scenarios whose packages this machine does not have.
    // Before the FOSSAI_WITH_* switches below, so that a skipped Node.js
    // scenario does not ask for the nodejs package.
    if let Some(unknown) = opts.skip.iter().find(|name| !scenarios::ALL.iter().any(|s| s.name == name.trim())) {
        say!("стенд: --skip {unknown}: no such scenario, ignored");
    }
    let selected: Vec<&'static Scenario> = selected
        .into_iter()
        .filter(|s| !opts.skip.iter().any(|name| name.trim() == s.name))
        .collect();
    if selected.is_empty() {
        let names: Vec<&str> = scenarios::ALL.iter().map(|s| s.name).collect();
        bail!(
            "нет сценария с именем '{}'. Есть: {}",
            opts.only.as_deref().unwrap_or(""),
            names.join(", ")
        );
    }

    // Trackmania is test-only (never in release/ISO builds): a run that
    // includes its scenarios puts the package on the medium. Single-threaded
    // here, before any worker or build starts.
    if selected.iter().any(|s| s.name.starts_with("proton-tmnf")) && !crate::tmnf::enabled() {
        say!("стенд: сценарии Trackmania - FOSSAI_WITH_TMNF=1 для этого прогона");
        // SAFETY: no other threads exist yet.
        unsafe { std::env::set_var("FOSSAI_WITH_TMNF", "1") };
    }
    // The same for Node.js (13.12): `bluegent` and `ai-agents` start with
    // `pkg install nodejs`, and an image without the package (no
    // `FOSSAI_WITH_NODE=1` in the environment of the run) failed them.
    if selected.iter().any(|s| NODE_SCENARIOS.contains(&s.name)) && !crate::nodejs::enabled() {
        say!("стенд: сценарии Node.js - FOSSAI_WITH_NODE=1 для этого прогона");
        // SAFETY: no other threads exist yet.
        unsafe { std::env::set_var("FOSSAI_WITH_NODE", "1") };
    }

    let mut plan = schedule(&selected, opts)?;
    let seconds = match &opts.durations {
        Some(path) => read_durations(path)?,
        None => std::collections::HashMap::new(),
    };
    // The chain piece of the base cut out (18.12, `chain`): the shards play
    // the rest, `--segment` the base or one segment of it.
    let mut segment_disk: Option<PathBuf> = None;
    if let Some(path) = &opts.chain_groups {
        let groups = chain::read(path)?;
        let (rest, (base, tail, (arch, release))) = chain::take_piece(plan, &groups)?;
        let count = match opts.segment {
            Some(Segment::Part(_, n)) => n,
            _ => 0,
        };
        let parts = if count > 0 { chain::segments(tail, &groups, &seconds, count) } else { Vec::new() };
        if opts.dry_run || opts.segment.is_some() {
            let names: Vec<&str> = base.iter().map(|run| run.scenario.name).collect();
            say!("стенд: база цепочки ({}): {}", names.len(), names.join(" "));
            for (index, (runs, cost)) in parts.iter().enumerate() {
                let names: Vec<&str> = runs.iter().map(|run| run.scenario.name).collect();
                say!("стенд: отрезок {}/{count}, около {cost} с ({}): {}", index + 1, names.len(), names.join(" "));
            }
        }
        let what = "отрезок цепочки установленной системы";
        plan = match opts.segment {
            None => rest,
            Some(Segment::Base) if base.is_empty() => Vec::new(),
            Some(Segment::Base) => vec![Unit { arch, release, what: "база цепочки установленной системы", runs: base }],
            Some(Segment::Part(k, _)) => {
                let runs = parts.into_iter().nth(k - 1).map(|(runs, _)| runs).unwrap_or_default();
                segment_disk = Some(paths::target_disk(arch, release));
                if runs.is_empty() { Vec::new() } else { vec![Unit { arch, release, what, runs }] }
            }
        };
    } else if opts.segment.is_some() {
        bail!("--segment без --chain-groups: не из чего делить цепочку");
    }
    if let Some((k, n)) = opts.shard {
        plan = shard(plan, k, n, opts.jobs, &seconds);
        say!("стенд: shard {k}/{n}:");
    }
    if opts.shard.is_some() || opts.segment.is_some() || opts.dry_run {
        for unit in &plan {
            let names: Vec<&str> = unit.runs.iter().map(|run| run.scenario.name).collect();
            say!("  {} / {} ({}): {}", unit.what, unit.arch, names.len(), names.join(" "));
        }
    }
    if opts.dry_run {
        return Ok(());
    }
    if opts.shard.is_some() || opts.segment.is_some() {
        if plan.is_empty() {
            say!("стенд: this shard / segment has nothing to run");
            if let Some(path) = &opts.results {
                // Through write_results: it makes build/test, which a fresh runner with
                // nothing to run has not got (18.12, run 50292892190: shard 6 red).
                write_results(path, &[])?;
            }
            return Ok(());
        }
    }
    let total: usize = plan.iter().map(|unit| unit.runs.len()).sum();
    if total == 0 {
        bail!(
            "сценарий '{}' не идёт ни на одной из выбранных архитектур",
            opts.only.as_deref().unwrap_or("")
        );
    }

    // Воркеров не больше, чем пачек: пять потоков на четыре цепочки — это пятый
    // каталог сборки, заведённый ради того, чтобы простоять весь прогон пустым.
    let jobs = opts.jobs.clamp(1, plan.len());

    // Всё общее готовится **до** развилки и дальше только читается. Собери
    // воркеры это сами — и они делали бы одну и ту же работу вчетвером, а на
    // общих файлах (образ initrd, ключи, счётчик сборок) ещё и мешали бы друг
    // другу.
    let built = prebuild(&plan)?;
    if opts.build_only {
        say!("стенд: --build-only, nothing is run");
        return Ok(());
    }
    if jobs > 1 {
        prepare_shared_material(&plan)?;
    }

    if let Some(path) = &opts.results {
        // Lines are appended as scenarios finish (`append_result`).
        let _ = std::fs::remove_file(path);
    }
    // A segment without the base disk (its base failed, CI got no artifact):
    // every run is SKIP, as after a failed install in one chain.
    if let Some(disk) = segment_disk.filter(|disk| !disk.is_file()) {
        let why = format!("пропущен: нет диска базы цепочки ({})", disk.display());
        let outcomes: Vec<Outcome> = plan
            .iter()
            .flat_map(|unit| &unit.runs)
            .map(|run| Outcome {
                order: run.order,
                scenario: run.scenario.name,
                arch: run.arch,
                release: run.release,
                error: Some(why.clone()),
                skipped: true,
                log: paths::test_dir().join("нет"),
                shots: Vec::new(),
                elapsed: Duration::ZERO,
            })
            .collect();
        if let Some(path) = &opts.results {
            write_results(path, &outcomes)?;
        }
        return report(&outcomes, Duration::ZERO, 1);
    }
    let started = Instant::now();
    let outcomes = if jobs == 1 {
        let mut outcomes = Vec::with_capacity(total);
        for unit in &plan {
            play_unit(unit, &built, opts, 1, &mut outcomes);
        }
        outcomes
    } else {
        say!();
        say!(
            "стенд: {total} прогон(ов) в {jobs} потока(ов); пачек {}, \
             у каждого воркера свой каталог сборки",
            plan.len()
        );
        run_parallel(plan, &built, opts, jobs)
    };

    if let Some(path) = &opts.results {
        write_results(path, &outcomes)?;
    }
    report(&outcomes, started.elapsed(), jobs)
}

/// Part `k` of `n` of the plan (`--shard`, CI runners).
///
/// The same on every machine: it depends only on the plan, `jobs` and the
/// durations. The installed-disk chain is cut **only** in front of a
/// scenario that installs onto a blank disk of its own (`Target::Installer`,
/// `Target::IsoInstaller`: `image::prepare_target(.., fresh)` in [`prepare_drives`]),
/// so every piece starts exactly as it does in the whole chain and nothing
/// is reinstalled for the shard's sake. The rest of the chain stays one
/// piece: its scenarios hand the disk on (`persist` reads what `write` left,
/// `sector4k` boots what `install4k` wrote), and the harness has no finer
/// data about who needs whom.
///
/// The pieces then go, longest first, to the least loaded of `n * jobs`
/// worker slots (a runner plays `jobs` units at once), cost = the sum of the
/// scenarios' seconds from `durations` (`--durations`, a run's TSV; unknown -
/// [`UNKNOWN_SECONDS`]). Two pieces of one configuration never share a
/// runner: the installed disk is one file per configuration
/// (`build/target-<arch>-<profile>.img`, QEMU's write lock refused the second
/// one in run 49584756221), and so are the update server's ports (see
/// [`HostPorts`]).
fn shard(
    plan: Vec<Unit>,
    k: usize,
    n: usize,
    jobs: usize,
    seconds: &std::collections::HashMap<String, u64>,
) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    for unit in plan {
        let (arch, release, what) = (unit.arch, unit.release, unit.what);
        let mut piece: Vec<Run> = Vec::new();
        for run in unit.runs {
            let blank_disk = matches!(run.scenario.target, Target::Installer | Target::IsoInstaller);
            if blank_disk && !piece.is_empty() {
                units.push(Unit { arch, release, what, runs: std::mem::take(&mut piece) });
            }
            piece.push(run);
        }
        if !piece.is_empty() {
            units.push(Unit { arch, release, what, runs: piece });
        }
    }

    let cost: Vec<u64> = units
        .iter()
        .map(|unit| {
            unit.runs
                .iter()
                .map(|run| seconds.get(run.scenario.name).copied().unwrap_or(UNKNOWN_SECONDS))
                .sum()
        })
        .collect();
    // The configuration whose installed disk the unit holds, if any.
    let disk: Vec<Option<(Arch, bool)>> = units
        .iter()
        .map(|unit| {
            unit.runs
                .iter()
                .any(|run| run.scenario.target.shares_target_disk())
                .then_some((unit.arch, unit.release))
        })
        .collect();

    // Longest processing time first; stable, so ties keep the plan order.
    let jobs = jobs.max(1);
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by_key(|&index| std::cmp::Reverse(cost[index]));
    let mut load = vec![0u64; n * jobs];
    let mut disks: Vec<Vec<(Arch, bool)>> = vec![Vec::new(); n];
    let mut owner = vec![0usize; units.len()];
    for index in order {
        let free = |slot: &usize| disk[index].is_none_or(|config| !disks[slot / jobs].contains(&config));
        let pick = |only_free: bool| {
            (0..n * jobs)
                .filter(|slot| !only_free || free(slot))
                .min_by_key(|&slot| (load[slot], slot))
        };
        let slot = pick(true).or_else(|| pick(false)).unwrap_or(0);
        load[slot] += cost[index];
        owner[index] = slot / jobs;
        if let Some(config) = disk[index] {
            disks[slot / jobs].push(config);
        }
    }
    let mine: Vec<(Unit, u64)> = units
        .into_iter()
        .zip(owner.into_iter().zip(cost))
        .filter(|(_, (s, _))| *s == k - 1)
        .map(|(unit, (_, c))| (unit, c))
        .collect();
    let busiest = (0..jobs).map(|w| load[(k - 1) * jobs + w]).max().unwrap_or(0);
    say!("стенд: shard {k}/{n}: about {busiest} s by the durations ({} unit(s))", mine.len());
    mine.into_iter().map(|(unit, _)| unit).collect()
}

/// Seconds of a scenario without a line in `--durations`.
const UNKNOWN_SECONDS: u64 = 60;

/// `--durations`: `scenario<TAB>seconds` per line, or a `--results` TSV
/// (status, scenario, arch, profile, seconds, ...); several lines of one
/// scenario - the longest.
fn read_durations(path: &Path) -> Result<std::collections::HashMap<String, u64>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("не удалось прочитать {}", path.display()))?;
    let mut seconds = std::collections::HashMap::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.trim_start_matches('\u{feff}').split('\t').collect();
        let (name, value) = match fields.as_slice() {
            [name, value] => (*name, *value),
            [_, name, _, _, value, ..] => (*name, *value),
            _ => continue,
        };
        let Ok(value) = value.trim().parse::<u64>() else { continue };
        let entry = seconds.entry(name.trim().to_string()).or_insert(0);
        *entry = (*entry).max(value);
    }
    Ok(seconds)
}

/// `--results`: one TSV line per run.
fn write_results(path: &Path, outcomes: &[Outcome]) -> Result<()> {
    let text: String = outcomes.iter().map(result_line).collect();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    std::fs::write(path, text).with_context(|| format!("не удалось записать {}", path.display()))
}

/// One `--results` line.
fn result_line(outcome: &Outcome) -> String {
    let error = outcome
        .error
        .as_deref()
        .and_then(|e| e.lines().find(|l| !l.trim().is_empty()))
        .unwrap_or("")
        .replace('\t', " ");
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
        if outcome.skipped {
            "SKIP"
        } else if outcome.error.is_some() {
            "FAIL"
        } else {
            "ok"
        },
        outcome.scenario,
        outcome.arch.name(),
        paths::profile_dir_name(outcome.release),
        outcome.elapsed.as_secs(),
        outcome.log.display(),
        error
    )
}

/// `--results` as the run goes (17.12): a line per finished scenario, so a
/// runner killed at its time limit still tells what passed (run 50092758211:
/// 25 scenarios of the chain done, the TSV said only «шард не дошёл до
/// итога»). The end of the run rewrites the file in plan order.
fn append_result(opts: &TestOptions, outcome: &Outcome) {
    use std::io::Write as _;
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Some(path) = &opts.results else { return };
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(result_line(outcome).as_bytes());
    }
}

/// Разложить выбранные сценарии по пачкам.
///
/// Порядок — тот же, в котором их гнал бы последовательный прогон
/// (профиль, архитектура, порядок объявления), и это не только ради читаемого
/// итога: цепочка установленного диска держится именно на порядке объявления.
fn schedule(selected: &[&'static Scenario], opts: &TestOptions) -> Result<Vec<Unit>> {
    // Порты серверов обновлений закреплены за конфигурацией, а не за воркером
    // (почему — в [`HostPorts`]), и держится это на одном свойстве: с этими
    // серверами работают только сценарии установленного диска, то есть все они
    // попадают в одну цепочку. Сценарий, которому сервер понадобится вне
    // цепочки, это свойство сломает — и сломает молчаливо: два прогона одной
    // конфигурации возьмутся за один порт, а выглядеть это будет как
    // «репозиторий вдруг отдаёт чужую архитектуру». Поэтому — вслух и сразу.
    if let Some(stray) = selected
        .iter()
        .find(|scenario| scenario.host_repo && !scenario.target.shares_target_disk())
    {
        bail!(
            "сценарий '{}' просит сервер обновлений, но не работает с установленным диском.\n\
             Порт сервера закреплён за конфигурацией и достаётся цепочке; вне её \
             два прогона возьмутся за один номер.\n\
             Либо переведите сценарий на Target::Installed, либо раздайте порты иначе \
             (см. HostPorts в xtask/src/harness/mod.rs).",
            stray.name
        );
    }

    // Сценарий установленной системы, записанный в списке **выше**
    // установщика, — ошибка плана, и вслух (полный прогон 17.10). Цепочка идёт
    // в порядке списка, и такой сценарий ходит по диску прошлого прогона:
    // `csound`, `chda`, `sdl` и `doom` стояли выше `install` и в release на
    // x86-64 нашли систему, собранную ещё до звука. В отладочном профиле это
    // пряталось — диск там случайно был свежим.
    if let Some(first) = scenarios::ALL
        .iter()
        .position(|scenario| scenario.target == Target::Installer && !scenario.disk_bus.sector_is_4k())
    {
        if let Some(early) = scenarios::ALL[..first]
            .iter()
            .find(|scenario| scenario.target.shares_target_disk())
        {
            bail!(
                "сценарий '{}' работает с установленным диском, но записан выше '{}': \
                 цепочка идёт в порядке списка, и он застанет диск прошлого прогона.\n\
                 Перенесите его ниже установщика в xtask/src/harness/scenarios.rs.",
                early.name,
                scenarios::ALL[first].name
            );
        }
    }

    let mut chains: Vec<Unit> = Vec::new();
    let mut singles: Vec<Unit> = Vec::new();
    let mut order = 0usize;

    for &release in &opts.profiles {
        for &arch in &opts.arches {
            let mut chain = Vec::new();
            for scenario in selected {
                if !scenario.runs_on(arch) {
                    continue;
                }
                let run = Run { order, scenario, arch, release };
                order += 1;
                if scenario.target.shares_target_disk() {
                    chain.push(run);
                } else {
                    singles.push(Unit {
                        arch,
                        release,
                        what: scenario.name,
                        runs: vec![run],
                    });
                }
            }
            // Сценарии с сектором в 4096 байт уезжают в конец цепочки, и это
            // не косметика расписания. `install4k` пересоздаёт ОБЩИЙ диск с
            // другой геометрией, а идущий следом сценарий установленной
            // системы получает свой QEMU с сектором 512: прошивка не находит
            // на таком диске раздела EFI и уходит в собственную оболочку.
            // Снаружи это выглядит как «гость не загрузился» — так падали
            // `lua` и `settings` в полном прогоне 19.09.2026, все четыре
            // сочетания сразу.
            //
            // Правило смотрит на свойство сценария, а не на его имя: иначе
            // следующий добавленный сценарий установленной системы сломался
            // бы снова, и снова молча.
            chain.sort_by_key(|run| run.scenario.disk_bus.sector_is_4k());
            if !chain.is_empty() {
                chains.push(Unit { arch, release, what: "цепочка установленной системы", runs: chain });
            }
        }
    }

    // Цепочки — в начало очереди, и это единственное место, где расписание
    // вообще что-то решает. Цепочка длиннее любого одиночного сценария в
    // двадцать раз; начатая последней, она одна доработала бы уже после того,
    // как остальные воркеры разошлись.
    chains.extend(singles);
    Ok(chains)
}

/// Собрать всё, что понадобится прогону, — по разу на конфигурацию.
///
/// Раньше это делал каждый сценарий сам, и в последовательном прогоне разницы
/// не было: cargo на втором вызове отвечает «пересобирать нечего» за секунду.
/// В параллельном разница принципиальная. Во-первых, `cargo build` берёт замок
/// на каталог `target/`, и четыре воркера выстроились бы в очередь на ровном
/// месте. Во-вторых — и это важнее — образ initrd собирается **в файл**, и
/// воркер, пересобирающий его посреди чужого прогона, подменил бы систему,
/// которую сосед в этот момент грузит.
fn prebuild(plan: &[Unit]) -> Result<std::collections::HashMap<(Arch, bool), build::Built>> {
    use std::collections::{HashMap, HashSet};

    // Установщик собирается только там, где он кому-то нужен: это отдельный
    // крейт под UEFI, и в прогоне из одного сценария платить за него незачем.
    let mut needed: Vec<(Arch, bool)> = Vec::new();
    let mut with_installer: HashSet<(Arch, bool)> = HashSet::new();
    for unit in plan {
        let key = (unit.arch, unit.release);
        if !needed.contains(&key) {
            needed.push(key);
        }
        if unit.runs.iter().any(|run| run.scenario.target.needs_installer()) {
            with_installer.insert(key);
        }
    }

    let mut built = HashMap::new();
    for (arch, release) in needed {
        say!();
        say!(
            "=== сборка {arch} / {} ===",
            paths::profile_dir_name(release)
        );
        built.insert(
            (arch, release),
            build::build_all(&BuildOptions {
                arch,
                release,
                kernel: true,
                initrd: true,
                installer: with_installer.contains(&(arch, release)),
            })?,
        );
    }
    Ok(built)
}

/// Завести общий материал прогона: ключи SSH и комплекты TLS.
///
/// Тоже до развилки, и по причине, которая дороже времени: и то и другое
/// заводится «если файла ещё нет», а два воркера, не нашедшие файла
/// одновременно, зовут `ssh-keygen` на одно и то же имя. Один из них получит
/// отказ, а второй — пару, половина которой уже уехала в чужой образ.
fn prepare_shared_material(plan: &[Unit]) -> Result<()> {
    let needs_ssh = plan
        .iter()
        .flat_map(|unit| &unit.runs)
        .any(|run| run.scenario.ssh_key || run.scenario.guest_port != 0);
    let needs_tls = plan
        .iter()
        .flat_map(|unit| &unit.runs)
        .any(|run| run.scenario.host_repo);

    if needs_ssh {
        sshkeys::authorized()?;
        sshkeys::stranger()?;
    }
    if needs_tls {
        tlskeys::trusted()?;
        tlskeys::stranger()?;
    }
    // Номер сборки считается по всему дереву исходников и кладётся в имена
    // образов. Посчитанный один раз здесь, он гарантированно один на прогон.
    crate::version::build_number()?;
    Ok(())
}

/// Раздать пачки воркерам и дождаться всех.
fn run_parallel(
    plan: Vec<Unit>,
    built: &std::collections::HashMap<(Arch, bool), build::Built>,
    opts: &TestOptions,
    jobs: usize,
) -> Vec<Outcome> {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    let queue: Mutex<VecDeque<Unit>> = Mutex::new(plan.into());
    let collected: Mutex<Vec<Outcome>> = Mutex::new(Vec::new());

    std::thread::scope(|scope| {
        for index in 1..=jobs {
            let queue = &queue;
            let collected = &collected;
            scope.spawn(move || {
                // Два признака воркера, и оба — свойства потока: каталог, в
                // который он строит, и метка, с которой он говорит.
                paths::set_worker(index as u16);
                crate::out::set_tag(format!("[w{index}] "));

                loop {
                    let Some(unit) = queue
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .pop_front()
                    else {
                        break;
                    };
                    let mut mine = Vec::with_capacity(unit.runs.len());
                    play_unit(&unit, built, opts, jobs as u16, &mut mine);
                    collected
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .extend(mine);
                }
            });
        }
    });

    let mut outcomes = collected.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner());
    outcomes.sort_by_key(|outcome| outcome.order);
    outcomes
}

/// Отработать пачку целиком, по сценарию за раз.
fn play_unit(
    unit: &Unit,
    built: &std::collections::HashMap<(Arch, bool), build::Built>,
    opts: &TestOptions,
    workers: u16,
    outcomes: &mut Vec<Outcome>,
) {
    let profile = paths::profile_dir_name(unit.release);
    say!();
    say!(
        "=== пачка: {} / {} / {profile} ({} шт.) ===",
        unit.what,
        unit.arch,
        unit.runs.len()
    );

    // The install whose failure left the shared disk unusable (17.12). The
    // chain writes the disk with every installer (`install`, `iso-install`,
    // `install4k` - each prepares a blank disk first), so a failed one leaves
    // no GPT behind, and every scenario that reads the disk after it would
    // fail with the same «нет GPT» or «on ahci #0 at LBA» timeout. Those are
    // skipped until the next installer of the chain succeeds. A chain that
    // starts without an installer (`-s installed`) uses the disk of an
    // earlier run, as before.
    let mut broken_install: Option<&'static str> = None;

    for run in &unit.runs {
        say!();
        say!("=== {} / {} / {profile} ===", run.scenario.name, run.arch);
        say!("{}", run.scenario.about);

        let writes_disk = matches!(run.scenario.target, Target::Installer | Target::IsoInstaller);
        if let (false, Some(install)) = (writes_disk, broken_install) {
            say!("--- {} / {} / {profile}: пропущен: установка не прошла ({install})", run.scenario.name, run.arch);
            outcomes.push(Outcome {
                order: run.order,
                scenario: run.scenario.name,
                arch: run.arch,
                release: run.release,
                error: Some(format!("пропущен: установка не прошла ({install})")),
                skipped: true,
                log: paths::test_dir().join("нет"),
                shots: Vec::new(),
                elapsed: Duration::ZERO,
            });
            if let Some(last) = outcomes.last() {
                append_result(opts, last);
            }
            continue;
        }

        let Some(built) = built.get(&(run.arch, run.release)) else {
            // Случиться не может: набор собранного строится по тому же плану.
            // Но молчаливый пропуск сценария хуже внятного провала.
            outcomes.push(Outcome {
                order: run.order,
                scenario: run.scenario.name,
                arch: run.arch,
                release: run.release,
                error: Some(String::from("для этой конфигурации ничего не собрано")),
                skipped: false,
                log: paths::test_dir().join("нет"),
                shots: Vec::new(),
                elapsed: Duration::ZERO,
            });
            continue;
        };

        let started = Instant::now();
        let mut outcome = run_scenario(run, built, opts.windowed, workers);
        outcome.elapsed = started.elapsed();
        say!(
            "--- {} / {} / {profile}: {} за {}",
            run.scenario.name,
            run.arch,
            match outcome.error {
                Some(_) => "ПРОВАЛ",
                None => "ок",
            },
            render_duration(outcome.elapsed)
        );
        if writes_disk {
            broken_install = outcome.error.is_some().then_some(run.scenario.name);
        }
        append_result(opts, &outcome);
        outcomes.push(outcome);
    }
}

/// Время в виде «7 мин 12 с» — секунды в четырёхзначных числах не читаются.
fn render_duration(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        return format!("{seconds} с");
    }
    format!("{} мин {:02} с", seconds / 60, seconds % 60)
}

fn report(outcomes: &[Outcome], wall: Duration, jobs: usize) -> Result<()> {
    say!();
    say!("--- итог ---");
    let mut failed = 0usize;
    let mut skipped = 0usize;
    let mut work = Duration::ZERO;
    for outcome in outcomes {
        work += outcome.elapsed;
        if outcome.skipped {
            skipped += 1;
            say!(
                "пропуск {:<12} {:<8} {:<7}  {}",
                outcome.scenario,
                outcome.arch.name(),
                paths::profile_dir_name(outcome.release),
                outcome.error.as_deref().unwrap_or("")
            );
            continue;
        }
        let mark = if outcome.error.is_some() { "ПРОВАЛ" } else { "ок    " };
        say!(
            "{mark}  {:<12} {:<8} {:<7} {:>10}  {}",
            outcome.scenario,
            outcome.arch.name(),
            paths::profile_dir_name(outcome.release),
            render_duration(outcome.elapsed),
            outcome.log.display()
        );
        for shot in &outcome.shots {
            say!("        снимок: {}", shot.display());
        }
        if let Some(error) = &outcome.error {
            failed += 1;
            for line in error.lines() {
                say!("        {line}");
            }
        }
    }
    say!();
    if jobs > 1 {
        // Отношение — единственное честное число про выигрыш: «во столько раз
        // прогон короче того же прогона в один поток» посчитать нельзя, не
        // прогнав его в один поток, а вот сколько работы уложилось в это
        // время — видно прямо здесь.
        say!(
            "работы {} в {jobs} потока(ов), по часам {}",
            render_duration(work),
            render_duration(wall)
        );
    } else {
        say!("по часам {}", render_duration(wall));
    }

    // A skipped scenario never leaves the run green: it is only there because
    // an install of its chain failed, and that one is counted as failed.
    if failed > 0 {
        bail!("сценариев провалено: {failed} из {} (пропущено: {skipped})", outcomes.len());
    }
    say!("все сценарии пройдены: {}", outcomes.len());
    Ok(())
}

/// Сценарии, которым нужна машина целиком.
///
/// Список короткий и, надеюсь, таким останется. Попадают в него не «медленные»
/// сценарии — медленных много, и они прекрасно уживаются, — а те, чей отказ под
/// нагрузкой приходит **не от нашего срока**.
///
/// `install4k` ставит систему на диск с сектором 4096, а такой диск умеет
/// изображать только `nvme`, и добирается до него прошивка своим драйвером. Срок
/// ожидания у этого драйвера внутри edk2: при трёх гостях сразу он не
/// дожидается ответа (`NvmExpressPassThru: Timeout occurs`), объявляет отказ
/// блочного уровня, и сторожевой таймер сбрасывает машину посреди установки.
/// Поднять этот срок из стенда нельзя ничем — можно только не мешать. В
/// одиночку сценарий проходит за полминуты, так что стоит это ожидание
/// недорого, а без него падают три конфигурации из четырёх и утаскивают за
/// собой `sector4k`, которому нужен записанный ими диск.
const ALONE: &[&str] = &["install4k"];

/// Пропуск на прогон: обычные сценарии проходят вместе, одиночные — одни.
static GATE: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// The ISO scenarios share one ISO file: one of them runs at a time (17.12).
static ISO: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Прогнать один сценарий. Ошибка сценария не прерывает прогон — она попадает в
/// итог: результат остальных проверок нужен ровно тогда, когда одна упала.
fn run_scenario(run: &Run, built: &build::Built, windowed: bool, workers: u16) -> Outcome {
    let prefix = format!(
        "{}-{}-{}",
        run.scenario.name,
        run.arch.name(),
        paths::profile_dir_name(run.release)
    );
    let log = paths::test_dir().join(format!("{prefix}.log"));
    let mut shots = Vec::new();

    // Пропуск берётся на всё время прогона: одиночный сценарий ждёт, пока
    // разойдутся остальные, и не пускает новых, пока идёт сам.
    let alone = ALONE.contains(&run.scenario.name);
    let _pass: Box<dyn std::any::Any> = if alone {
        say!("ждём, пока освободится машина: {} идёт один", run.scenario.name);
        Box::new(GATE.write().unwrap_or_else(|poisoned| poisoned.into_inner()))
    } else {
        Box::new(GATE.read().unwrap_or_else(|poisoned| poisoned.into_inner()))
    };
    // One ISO file per configuration (`build/ISO/FossAi_<version>_<arch>_<profile>.iso`),
    // and the ISO scenarios of two workers met on it (cloud run 50081557159):
    // `iso-installer-big` rebuilds it in place with BIGTEST (and
    // `ISO_BIGTEST_MIB` is one static for every worker), `iso-usb` and
    // `iso-install` attach it as a writable disk - QEMU «Failed to get shared
    // "write" lock», the guest never shows «[choice] shown». One at a time.
    let _iso = matches!(
        run.scenario.target,
        Target::Iso | Target::IsoUsb | Target::IsoFiles | Target::IsoInstaller | Target::IsoInstallerCd
    )
    .then(|| ISO.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));

    let error = match execute(run.scenario, built, windowed, workers, &prefix, &log, &mut shots) {
        Ok(()) if run.scenario.name == "iso-installer-big" => verify_iso_payload(built).err().map(|err| format!("{err:#}")),
        Ok(()) => None,
        Err(err) => Some(format!("{err:#}")),
    };

    Outcome {
        order: run.order,
        scenario: run.scenario.name,
        arch: run.arch,
        release: run.release,
        error,
        skipped: false,
        log,
        shots,
        elapsed: Duration::ZERO,
    }
}

/// After `iso-installer-big` (ISO plan, stage 3): the two synthetic packages
/// (compressible and incompressible, 200 and 64 MiB) must lie on the target disk
/// byte for byte as the builder made them - the hash is the one the builder
/// prints (`image::payload_hash`). Reads the installed root with the system's own
/// ext2 crate, after the guest is gone.
fn verify_iso_payload(built: &build::Built) -> Result<()> {
    let disk = paths::target_disk(built.arch, built.release);
    let want = [
        ("bigtest-1.0.fpk", image::bigtest_data(200)),
        ("bigrand-1.0.fpk", image::bigrand_data(image::ISO_BIGRAND_MIB)),
    ];
    for (name, data) in want {
        let expected = image::payload_hash(&data);
        // On the state partition since 14.12 (the kernel lays it over the
        // slot's /media); the root slot is the older layout.
        let path = format!("media/{name}");
        let got = match crate::statefs::read_file(&disk, &path)? {
            Some(got) => Some(got),
            None => crate::statefs::read_root_file(&disk, &path)?,
        };
        let Some(got) = got else {
            bail!("на целевом диске нет /media/{name}");
        };
        let have = image::payload_hash(&got);
        say!("проверка диска: /media/{name}: {} байт, хеш {have:016x}, ожидался {expected:016x}", got.len());
        if got.len() != data.len() || have != expected || got != data {
            bail!("/media/{name} на целевом диске не совпадает с исходным (хеш {have:016x} вместо {expected:016x}, {} байт вместо {})", got.len(), data.len());
        }
    }
    Ok(())
}

/// Under `-accel kvm` (CI) offer the guest `KVM_FEATURE_PV_TLB_FLUSH` (17.12):
/// QEMU leaves it off even with `-cpu max` (CI run 50058454276: `kvm : PV TLB
/// flush not offered (features 0x100007b)`), while clouds usually give it.
/// Without it a TLB shootdown waits for vCPUs the host took off its cores
/// (`tlblat`, `schedq`: 4 host cores, 4..16 vCPUs). The model stays what the
/// scenario chose (`qemu64`, the x86 default, when it chose none).
fn kvm_pv_tlb_flush(extra: &mut Vec<String>, arch: Arch) {
    const FLAG: &str = "kvm-pv-tlb-flush=on";
    let kvm = extra.windows(2).any(|w| w[0] == "-accel" && w[1].split(',').next() == Some("kvm"))
        || extra.iter().any(|a| a == "-enable-kvm");
    if !kvm || !matches!(arch, Arch::X86_64) {
        return;
    }
    let mut found = false;
    for i in 1..extra.len() {
        if extra[i - 1] == "-cpu" {
            found = true;
            if !extra[i].contains("kvm-pv-tlb-flush") {
                extra[i] = format!("{},{FLAG}", extra[i]);
            }
        }
    }
    if !found {
        extra.push("-cpu".to_string());
        extra.push(format!("qemu64,{FLAG}"));
    }
}

/// `base=YYYY-MM-DDTHH:MM:SS` for `-rtc`: the present UTC moved `shift`
/// seconds east - a firmware clock kept in local time of that zone.
/// A scenario's `extra` word that asks for the 32-bit UEFI (`BOOTIA32.EFI`).
pub const IA32_FIRMWARE: &str = "{ia32-firmware}";

fn rtc_base_utc_plus(shift: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
        + shift;
    let (days, secs) = (now.div_euclid(86_400), now.rem_euclid(86_400));
    // Days since 1970-01-01 to a civil date (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "base={year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

fn execute(
    scenario: &Scenario,
    built: &build::Built,
    windowed: bool,
    workers: u16,
    prefix: &str,
    log_path: &std::path::Path,
    shots: &mut Vec<PathBuf>,
) -> Result<()> {
    let arch = built.arch;
    // Порты серверов хоста: три закреплены за конфигурацией, четвёртый
    // (эхо-сервер) появится ниже, когда его выдаст ядро ОС.
    let mut ports = HostPorts::for_config(arch, built.release);
    let drives = prepare_drives(scenario, built, arch, ports)?;
    // Диск с томом btrfs, если он у сценария есть: шаг `DataVolume` читает его
    // с хоста, когда гость уже погас.
    // У установленной системы — её диск: шаг `PrefixTemplate` снимает с него
    // шаблон префикса Wine.
    let data_disk = match scenario.target {
        Target::LiveAndBtrfs | Target::DeviceTree => Some(paths::btrfs_disk(arch, built.release)),
        Target::Installed => Some(paths::target_disk(arch, built.release)),
        _ => None,
    };

    // Слушаем мы, подключается QEMU: порт 0 отдаёт свободный номер, и гонки за
    // фиксированный порт с другим процессом на машине не существует.
    let serial_listener =
        TcpListener::bind("127.0.0.1:0").context("не удалось занять порт под серийную линию")?;
    let monitor_listener =
        TcpListener::bind("127.0.0.1:0").context("не удалось занять порт под монитор")?;
    let serial_addr = serial_listener.local_addr()?;
    let monitor_addr = monitor_listener.local_addr()?;

    // Третий сокет открывается только там, где он нужен. Лишний порт на каждый
    // прогон — это лишний способ отказать, а сценариям с мышью QMP не нужен
    // вовсе: приращения умеет и HMP.
    let qmp_listener = match scenario.tablet {
        true => Some(TcpListener::bind("127.0.0.1:0").context("не удалось занять порт под QMP")?),
        false => None,
    };
    let qmp_addr = match &qmp_listener {
        Some(listener) => Some(listener.local_addr()?),
        None => None,
    };

    // Порт под проброс выбирается тем же приёмом, что и остальные: ядро
    // операционной системы выдаёт свободный номер, сокет тут же закрывается, и
    // номер уезжает в командную строку QEMU. Окно между закрытием и запуском
    // теоретически даёт гонку с чужим процессом, но выбирать номер заранее — это
    // гонка гарантированная, а не теоретическая.
    // 29.11: the RDP client image, before the guest is up (see `rdpclient`).
    if scenario.steps.iter().any(|step| matches!(step, Step::Rdp(_))) {
        rdpclient::prepare().context("образ клиента RDP")?;
    }
    let hostfwd = match scenario.guest_port {
        0 => None,
        guest => {
            let probe = TcpListener::bind("127.0.0.1:0")
                .context("не удалось занять порт под проброс")?;
            let port = probe.local_addr()?.port();
            drop(probe);
            Some((port, guest))
        }
    };

    // Эхо-сервер хоста поднимается до запуска гостя: гость подключается к нему
    // в первые же секунды, и сервер, поднятый позже, встретил бы его отказом.
    // Слушающий сокет живёт до конца сценария и закрывается вместе с ним.
    let _host_echo = if scenario.host_echo {
        let (listener, port) = start_host_echo()?;
        ports.echo = port;
        Some(listener)
    } else {
        None
    };

    // Веб-сервер хоста, которого проксирует гость. Поднимается до запуска
    // гостя по той же причине, что и эхо-сервер: первый запрос через прокси
    // приходит в первые же секунды сценария.
    let _host_site = if scenario.host_site {
        let (listener, port) = start_host_site()?;
        ports.site = port;
        Some(listener)
    } else {
        None
    };

    // Сервер обновлений — тем же приёмом и по той же причине: гость идёт к нему
    // сам, в первые же секунды после того, как поднялась сеть.
    //
    // Их сразу три, и это не расточительство. Обычный HTTP — то, чем машина
    // обновляется сегодня; HTTPS с корнем, который гость знает, — запасной
    // канал фазы 39a; HTTPS с корнем, которого он не знает, — единственное,
    // что отличает «мы соединились по TLS» от «мы проверили, с кем». Клиент,
    // принимающий любой сертификат, проходит первые две проверки так же
    // успешно, как правильный.
    let _host_repo = if scenario.host_repo {
        let root = paths::test_repo_dir(arch, built.release);
        Some((
            start_host_repo(root.clone(), ports.repo, matches!(scenario.name, "update-resume" | "components-online" | "shutdown-busy"))?,
            start_host_tls_repo(root.clone(), ports.tls, tlskeys::trusted()?)?,
            start_host_tls_repo(root, ports.stranger, tlskeys::stranger()?)?,
        ))
    } else {
        None
    };
    // `update-speed*` (22.12): свои HTTP- и HTTPS-сервер на портах, которые
    // выдаёт ядро ОС, - сценарий на Live, вне цепочки установленного диска, и
    // закреплённые за конфигурацией порты ему не положены (см. `schedule`).
    // Отдают они только `/speed/<байт>` и `/speed-ca.pem` (`speed_body`).
    let _speed_servers = if scenario.name.starts_with("update-speed") || scenario.name == "wifi-smb-copy" || scenario.name == "native-output-node" {
        let root = paths::test_dir().join("speed-site");
        std::fs::create_dir_all(&root).with_context(|| format!("не удалось создать {}", root.display()))?;
        let free_port = || -> Result<u16> {
            let probe = TcpListener::bind("127.0.0.1:0").context("не удалось занять порт под сервер скорости")?;
            Ok(probe.local_addr()?.port())
        };
        ports.repo = free_port()?;
        ports.tls = free_port()?;
        Some((
            start_host_repo(root.clone(), ports.repo, false)?,
            start_host_tls_repo(root, ports.tls, tlskeys::trusted()?)?,
        ))
    } else {
        None
    };
    // Проба сети Proton (`proton-net`, 22.11): те же два HTTPS-сервера (корень
    // гостя и чужой) на маленьком каталоге - без репозитория обновлений и без
    // `/etc/update.cfg`, чтобы гость с Proton не начал обновляться.
    let _netprobe_tls = if matches!(scenario.name, "proton-net" | "dotnet-core-console" | "dotnet-native-net") {
        let root = netprobe_site()?;
        Some((
            start_host_tls12_site(root.clone(), ports.tls, tlskeys::trusted()?)?,
            start_host_tls12_site(root, ports.stranger, tlskeys::stranger()?)?,
        ))
    } else {
        None
    };

    let mut extra: Vec<String> = scenario.qemu_args(arch).iter().map(|s| (*s).to_string()).collect();
    // `{wav}` — файл, куда QEMU пишет звук гостя (фаза 67e): свой у каждого
    // прогона, потому что архитектуры идут параллельно. Прошлый стирается —
    // иначе шаг `Tone` прочёл бы вчерашний звук.
    let wav = sound_file(prefix);
    let _ = std::fs::remove_file(&wav);
    let wav_arg = crate::util::qemu_path(&wav)?;
    // `{stick}` — образ флешки (фаза 68n), свой у каждого прогона и свежий:
    // гость его не пишет, но вчерашний мог собрать прошлый код.
    let stick_arg = if scenario.extra.iter().any(|s| s.contains("{stick}")) {
        let stick = paths::test_dir().join(format!("{prefix}-stick.img"));
        stick::build(&stick)?;
        crate::util::qemu_path(&stick)?
    } else {
        String::new()
    };
    // `{wlstick}` — a stick from another computer with the file of the maker
    // (23.12, `driver-wl-offline`).
    let wlstick_arg = if scenario.extra.iter().any(|s| s.contains("{wlstick}")) {
        let stick = paths::test_dir().join(format!("{prefix}-wlstick.img"));
        let tarball = std::fs::read(crate::broadcom_wl::stand_tarball()?)?;
        stick::build_files(&stick, &[(crate::broadcom_wl::TARBALL, tarball)])?;
        crate::util::qemu_path(&stick)?
    } else {
        String::new()
    };
    // `{exfat}` — внешний диск exFAT (20.11), распакованный заново: гость в
    // него пишет, а стенд потом проверяет его чужим `fsck.exfat`.
    let exfat_arg = if scenario.extra.iter().any(|s| s.contains("{exfat}")) {
        let image = paths::test_dir().join(format!("{prefix}-exfat.img"));
        stick::build_exfat(&image)?;
        crate::util::qemu_path(&image)?
    } else {
        String::new()
    };
    // `{ntfs}` — NTFS stick made by Windows (22.12), unpacked afresh: the
    // guest writes to it; the image stays in the test dir for `chkdsk`.
    let ntfs_arg = if scenario.extra.iter().any(|s| s.contains("{ntfs}")) {
        let image = paths::test_dir().join(format!("{prefix}-ntfs.img"));
        stick::build_ntfs(&image)?;
        crate::util::qemu_path(&image)?
    } else {
        String::new()
    };
    // `{blank2g}` — a blank second disk of 2 GiB (21.12, «Управление
    // дисками»): fresh every run, kept through `Step::Reset` (same file).
    let blank_arg = if scenario.extra.iter().any(|s| s.contains("{blank2g}")) {
        let image = paths::test_dir().join(format!("{prefix}-blank2g.img"));
        let _ = std::fs::remove_file(&image);
        let file = std::fs::File::create(&image).with_context(|| format!("{}", image.display()))?;
        // Sparse on NTFS: a write at the tail (the backup GPT) must not make
        // Windows zero-fill two gigabytes first - QEMU stalls on it.
        if cfg!(windows) {
            let _ = std::process::Command::new("fsutil").args(["sparse", "setflag"]).arg(&image).output();
        }
        file.set_len(2 << 30).with_context(|| format!("{}", image.display()))?;
        crate::util::qemu_path(&image)?
    } else {
        String::new()
    };
    // `{ventoy}` — a Ventoy stick (11.12): exFAT with the release ISO of the
    // run (the CD of the scenario) as a file, plus foreign and old ISOs.
    let ventoy_arg = if scenario.extra.iter().any(|s| s.contains("{ventoy}")) {
        let iso = drives
            .iter()
            .find_map(|drive| if let Drive::Cdrom(path) = drive { Some(path.clone()) } else { None })
            .ok_or_else(|| anyhow::anyhow!("{{ventoy}} needs the release ISO as the CD of the scenario"))?;
        let image = paths::test_dir().join(format!("{prefix}-ventoy.img"));
        stick::build_ventoy(&image, &iso)?;
        crate::util::qemu_path(&image)?
    } else {
        String::new()
    };
    // `{air}` — the virtual Wi-Fi air (03.12): test access points on the
    // host side of a UDP tunnel, the guest's air card on the other.
    let (_air, air_arg) = if scenario.extra.iter().any(|s| s.contains("{air}")) {
        // `{wan}` (23.12): one more network, with the internet behind it.
        let wan = if scenario.extra.contains(&"{wan}") {
            let (wan, args) = wifiap::wan()?;
            extra.extend(args);
            Some(wan)
        } else {
            None
        };
        let (air, netdev) = wifiap::start(paths::test_dir().join(format!("{prefix}-wifiap.log")), wan)?;
        (Some(air), netdev)
    } else {
        (None, String::new())
    };
    // `{ia32-firmware}` in `extra` (19.12): not a QEMU argument - the machine
    // starts with the 32-bit UEFI (`RunOptions::firmware_ia32`).
    let firmware_ia32 = scenario.extra.contains(&IA32_FIRMWARE);
    extra.extend(scenario.extra.iter().filter(|s| **s != IA32_FIRMWARE && **s != "{wan}").map(|s| {
        // `-rtc base=localtime` (clock-rtc) meant "the firmware clock runs
        // ahead of UTC" on Roman's PC (UTC+4). A GitHub runner lives in UTC:
        // the clock was right, NTP had nothing to move back, and the
        // scenario waited for `clock jump` in vain (run 49572124681). The
        // same UTC+4 everywhere, as an explicit start time (17.12).
        if *s == "base=localtime" {
            return rtc_base_utc_plus(4 * 3600);
        }
        s.replace("{wav}", &wav_arg).replace("{stick}", &stick_arg).replace("{exfat}", &exfat_arg).replace("{ntfs}", &ntfs_arg).replace("{blank2g}", &blank_arg).replace("{ventoy}", &ventoy_arg).replace("{air}", &air_arg).replace("{wlstick}", &wlstick_arg)
    }));
    // Лишние аргументы QEMU для всех сценариев разом, например `-accel whpx`:
    // гостевой код тогда исполняет настоящий процессор, а не эмулятор. Нужно
    // затем, что эмулятор прощает то, чего не прощает железо, — бит Accessed
    // в GDT трамплина нашёлся только на ноутбуке.
    if let Ok(more) = std::env::var("FREEOS_QEMU_EXTRA") {
        extra.extend(more.split_whitespace().map(str::to_string));
    }
    kvm_pv_tlb_flush(&mut extra, arch);

    // Память машины. Пустая строка сценария означает «оставить умолчание», а не
    // «нисколько», поэтому здесь развилка, а не подстановка пустого аргумента.
    // Само умолчание не переписывается сюда числом намеренно: оно объявлено
    // ровно в одном месте ([`RunOptions::default`]), и второе его написание
    // однажды разошлось бы с первым.
    let memory = if scenario.memory.is_empty() {
        RunOptions::default().memory
    } else {
        scenario.memory.to_string()
    };

    let opts = RunOptions {
        // Хранилище UEFI-переменных пересоздаётся перед каждым сценарием.
        // Иначе запись загрузки, оставшаяся от прошлого прогона, уводит
        // прошивку по устаревшему пути устройства — она не находит его и падает
        // в собственную оболочку, а стенд видит «система не загрузилась».
        reset_nvram: true,
        serial_only: !windowed,
        drives,
        extra,
        memory,
        serial: qemu::Serial::Socket(serial_addr),
        monitor: Some(monitor_addr),
        qmp: qmp_addr,
        pointer: if scenario.tablet { Pointer::Tablet } else { Pointer::Mouse },
        usb: if scenario.ehci {
            UsbController::Ehci
        } else if scenario.ohci {
            UsbController::Ohci
        } else {
            UsbController::Xhci
        },
        disk_bus: scenario.disk_bus,
        network: scenario.network,
        nic: if scenario.e1000 {
            Nic::E1000
        } else if scenario.name.starts_with("usbnet") {
            // Сеть по USB (фаза 68p) — у сценариев `usbnet*`.
            Nic::Usb
        } else {
            Nic::Virtio
        },
        hostfwd,
        allow_reboot: scenario.reboots,
        direct_kernel: match scenario.target {
            // Собирается здесь, а не вместе с остальным: это другое ядро —
            // статическое, со своим компоновочным сценарием и своим деревом
            // сборки (см. `phone::build_kernel`), — и нужно оно одной цели.
            Target::DeviceTree => Some(crate::phone::build_kernel(crate::phone::KERNEL_LOAD)?),
            _ => None,
        },
        // RAM-диск того же захода: тот, что загрузчик UEFI положил бы на ESP.
        direct_initrd: match scenario.target {
            Target::DeviceTree => built.initrd().map(Path::to_path_buf),
            _ => None,
        },
        firmware_ia32,
        // FREEOS_QEMU_INSTALL_DRIVE (CI, 15.12): extra `-drive` options for
        // the installer scenarios, e.g. `throttling.bps-write=3000000`. Under
        // KVM the copy is over in seconds and the progress window with its
        // slideshow is gone before the steps that page through it.
        drive_extra: match scenario.target {
            Target::Installer | Target::IsoInstaller => {
                std::env::var("FREEOS_QEMU_INSTALL_DRIVE").ok().filter(|more| !more.is_empty())
            }
            _ => None,
        },
        ..RunOptions::default()
    };

    let mut cmd = qemu::command(&opts, built)?;
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    say!("> {}", util::render_command(&cmd));

    let mut child = cmd.spawn().context("не удалось запустить QEMU")?;

    let serial_stream = match monitor::accept_with_timeout(&serial_listener, CONNECT_TIMEOUT) {
        Ok(stream) => stream,
        Err(err) => return Err(with_qemu_output(child, err)),
    };
    let mut line = match serial::SerialLine::spawn(serial_stream) {
        Ok(line) => line,
        Err(err) => return Err(with_qemu_output(child, err)),
    };
    let mut hmp = match monitor::Monitor::accept(&monitor_listener, CONNECT_TIMEOUT) {
        Ok(hmp) => hmp,
        Err(err) => return Err(with_qemu_output(child, err)),
    };
    let mut qmp = match &qmp_listener {
        Some(listener) => match qmp::Qmp::accept(listener, CONNECT_TIMEOUT) {
            Ok(qmp) => Some(qmp),
            Err(err) => return Err(with_qemu_output(child, err)),
        },
        None => None,
    };

    let result = play(
        scenario,
        &mut child,
        &mut line,
        &mut hmp,
        qmp.as_mut(),
        prefix,
        shots,
        hostfwd.map(|(host, _)| host),
        ports,
        workers,
        data_disk.as_deref(),
        arch,
    );

    // Провал, а гость ещё жив, — снять, где стоят процессоры. Журнал серийной
    // линии у зависшей машины просто обрывается, и по нему «встала намертво»
    // не отличить от «ждёт замок» или «крутится в цикле». Три снимка через
    // паузу отвечают на это сразу: RIP стоит на месте — ждём; прыгает внутри
    // одной функции — крутимся; IF снят — прерывания запрещены. Куплено
    // зависанием `settings` на x86_64, которое два сеанса искали по коду.
    let freeze = match (&result, child.try_wait()) {
        (Err(_), Ok(None)) => Some(freeze_report(&mut hmp)),
        _ => None,
    };

    // The installed disk goes on to the next scenario (18.12). The state
    // partition (btrfs) commits what programs did once in 5 s, and the kill
    // below is a power cut: the last seconds of the scenario were lost - in
    // cloud run 50254064790 `wayland-classic` ended with `ui look modern` and
    // `settings` after it booted into the classic Start menu. One turn of the
    // kernel's writeback task, then the kill.
    if matches!(scenario.target, Target::Installed) && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(INSTALLED_SETTLE);
    }

    // Обычно гость машину не выключает: `arch::halt()` — это остановка
    // процессора, а не снятие питания, и процесс приходится снимать. С фазы 27
    // есть и второй случай — сценарий, в котором гость гаснет сам; там к этому
    // моменту снимать уже некого, и `kill` просто не находит процесса. Звать его
    // надо всё равно: провалившийся сценарий иначе оставил бы висеть QEMU.
    child.kill().ok();
    let output = child.wait_with_output().ok();
    let mut text = line.finish();
    if let Some(freeze) = freeze {
        text.push_str(&freeze);
    }

    write_log(log_path, &text, output.as_ref());
    say!("журнал: {}", log_path.display());

    result
}

/// Проиграть шаги сценария.
fn play(
    scenario: &Scenario,
    child: &mut Child,
    line: &mut serial::SerialLine,
    hmp: &mut monitor::Monitor,
    mut qmp: Option<&mut qmp::Qmp>,
    prefix: &str,
    shots: &mut Vec<PathBuf>,
    // Порт на хосте, проброшенный в гостя, — если сценарий его просил.
    hostfwd: Option<u16>,
    ports: HostPorts,
    // Сколько прогонов идёт одновременно: от этого зависят сроки ожидания.
    workers: u16,
    // Диск с томом btrfs — для проверки с хоста после выключения.
    data_disk: Option<&Path>,
    // Архитектура прогона — для шагов только на ней (`Step::RepeatOn`).
    arch: Arch,
) -> Result<()> {
    let started = Instant::now();
    // Где сейчас указатель. Мышь относительная, абсолютных координат у неё нет,
    // поэтому «навести на цель» — это посчитать разницу и проехать её. Начальное
    // положение — середина экрана: так его ставит ядро.
    //
    // У планшета положение известно и без счёта, но храним его всё равно:
    // [`Step::Move`] задан приращением («провезти окно на столько»), и от чего
    // это приращение считать, знает только стенд.
    let mut pointer: Option<(i32, i32)> = None;

    // Число, захваченное `Step::Capture`, — например номер задачи, который
    // система назвала сама. Подставляется вместо `{}` в текст последующих шагов.
    //
    // Тем же приёмом в текст попадают номера портов хоста (`{echo}`, `{repo}`,
    // `{tls}`, `{stranger}`). Писать их в сценарии числом было можно, пока
    // прогон был один: теперь у каждого воркера своя четвёрка, и `2002`,
    // набранное в команде гостю, увело бы его к соседу — к серверу, который
    // раздаёт образы **другой** архитектуры. Ошибка при этом выглядела бы как
    // испорченный образ обновления.
    // Сколько ждать на самом деле.
    //
    // Все сроки в сценариях написаны для машины, на которой один гость. Они
    // отвечают на вопрос «не повисло ли», и запас в них есть — но запас,
    // рассчитанный на одного. При трёх гостях сразу всё, что делает гость,
    // идёт втрое дольше, и сроки начинают срабатывать на исправной работе:
    // `kill 11` не успел напечатать ответ за пятнадцать секунд, потому что
    // оболочка в этот момент перерисовывала окно после очередной попытки
    // `init` поднять `sshd`.
    //
    // Поэтому терпение растёт вместе с числом воркеров. Цена честная и
    // названа вслух: настоящее зависание будет объявлено втрое позже. Ложный
    // провал на исправной системе стоит дороже — его нельзя отличить от
    // настоящего, не прогнав сценарий заново.
    //
    // `FREEOS_TEST_PATIENCE` — ещё один множитель, для хоста, занятого чужой
    // работой. Воркеры стенда он не видит: 28.09 компиляция шейдеров Unity
    // держала процессор на 100%, и одиночный `install` дважды подряд не
    // дождался строки корня за 90 с — ядро в это время исправно печатало список
    // файлов initrd, просто вдвое медленнее обычного.
    let slow = std::env::var("FREEOS_TEST_PATIENCE").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(1).max(1);
    // FREEOS_TEST_STEP_CAP_S (CI, 17.12): no single wait longer than this.
    // The long waits are written for a slow PC (40 min for `pkg install
    // proton`, x2 workers = 80 min); under KVM a step that needs more than
    // the cap has hung, and three of them ate the 5 hours of the chain's
    // runner (run 50092758211: wayland-wine-monitors, proton-mouse, chromium).
    let cap = std::env::var("FREEOS_TEST_STEP_CAP_S")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map(Duration::from_secs);
    let patience = move |ms: u64| {
        let wait = Duration::from_millis(ms * u64::from(workers.max(1)) * slow);
        cap.map_or(wait, |cap| wait.min(cap))
    };

    let mut captured: Option<String> = None;
    let mut captured2: Option<String> = None;
    // Кадр звука гостя, с которого `Step::Tone` ищет тон (`Step::SoundMark`).
    let mut sound_mark = 0usize;
    let fill = move |text: &str, captured: &Option<String>, second: &Option<String>| -> String {
        let text = match captured {
            Some(value) => text.replace("{}", value),
            None => text.to_string(),
        };
        let text = match second {
            Some(value) => text.replace("{2}", value),
            None => text,
        };
        if !text.contains('{') {
            return text;
        }
        text.replace("{echo}", &ports.echo.to_string())
            .replace("{site}", &ports.site.to_string())
            .replace("{repo}", &ports.repo.to_string())
            .replace("{tls}", &ports.tls.to_string())
            .replace("{stranger}", &ports.stranger.to_string())
    };

    for (index, step) in scenario.steps.iter().enumerate() {
        let at = started.elapsed().as_millis();
        match step {
            Step::Await(needle, timeout_ms) => {
                let needle = fill(needle, &captured, &captured2);
                say!("  [{at:>6} мс] шаг {index}: ждём {needle:?}");
                line.wait_for(&needle, patience(*timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
            }
            Step::AwaitOneOf(needles, timeout_ms) => {
                say!("  [{at:>6} мс] шаг {index}: ждём одну из {needles:?}");
                line.wait_for_one_of(needles, patience(*timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
            }
            Step::Together(command, end, needles, tries) => {
                let command = fill(command, &captured, &captured2);
                let needles: Vec<String> = needles.iter().map(|n| fill(n, &captured, &captured2)).collect();
                say!("  [{at:>6} мс] шаг {index}: {command:?} до {tries} раз, пока в одном ответе не будет всего из {needles:?}");
                let mut found = false;
                for attempt in 1..=*tries {
                    if line
                        .reply_has_all(&command, end, &needles, patience(15_000))
                        .with_context(|| format!("шаг {index}"))?
                    {
                        found = true;
                        break;
                    }
                    say!("             попытка {attempt}: не всё в одном ответе, ещё раз");
                    std::thread::sleep(Duration::from_millis(300));
                }
                if !found {
                    bail!("шаг {index}: ни в одном из {tries} ответов на {command:?} нет сразу всех {needles:?}");
                }
            }
            Step::AwaitAny(needle, timeout_ms) => {
                let needle = fill(needle, &captured, &captured2);
                say!("  [{at:>6} мс] шаг {index}: ждём {needle:?} где угодно в выводе");
                line.wait_seen(&needle, patience(*timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
            }
            Step::Capture(prefix, timeout_ms) => {
                say!("  [{at:>6} мс] шаг {index}: ждём {prefix:?} и запоминаем число за ним");
                let value = line
                    .capture_number(prefix, patience(*timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
                say!("  [{at:>6} мс] шаг {index}: запомнено {value:?}");
                captured = Some(value);
            }
            Step::Capture2(prefix, timeout_ms) => {
                say!("  [{at:>6} мс] шаг {index}: ждём {prefix:?} и запоминаем второе число");
                let value = line
                    .capture_number(prefix, patience(*timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
                say!("  [{at:>6} мс] шаг {index}: запомнено вторым {value:?}");
                captured2 = Some(value);
            }
            Step::Differ(what) => {
                say!("  [{at:>6} мс] шаг {index}: {what} — два запомненных числа различаются");
                let (Some(first), Some(second)) = (&captured, &captured2) else {
                    bail!("шаг {index}: сравнивать нечего — сначала Capture и Capture2");
                };
                if first == second {
                    bail!("шаг {index}: {what}: у двух запусков одно и то же число ({first}) — случайности нет");
                }
                say!("             {first} и {second}");
            }
            Step::Clock(prefix, tolerance_s, timeout_ms) => {
                say!("  [{at:>6} мс] шаг {index}: сверяем часы гостя с часами хоста");
                let value = line
                    .capture_number(prefix, patience(*timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
                let guest: i64 = value
                    .parse()
                    .with_context(|| format!("шаг {index}: {value:?} — не число секунд"))?;
                let host = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .context("часы хоста до 1970 года")?
                    .as_secs() as i64;
                let drift = guest - host;
                say!(
                    "             гость {guest} с, хост {host} с, расхождение {drift} с (допуск ±{tolerance_s})"
                );
                if drift.unsigned_abs() > *tolerance_s {
                    bail!(
                        "шаг {index}: часы гостя разошлись с часами хоста на {drift} с \
                         (гость {guest}, хост {host}); допуск ±{tolerance_s} с. \
                         Расхождение, кратное часу, — это ошибка в часовом поясе, а не в часах"
                    );
                }
            }
            Step::AtMost(prefix, limit, timeout_ms) => {
                say!("  [{at:>6} мс] шаг {index}: ждём число за {prefix:?}, не больше {limit}");
                let value = line
                    .capture_number(prefix, patience(*timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
                let number: u64 = value
                    .parse()
                    .with_context(|| format!("шаг {index}: {value:?} — не число"))?;
                say!("             получено {number}");
                if number > *limit {
                    bail!("шаг {index}: за {prefix:?} стоит {number}, а предел {limit}");
                }
            }
            Step::AtLeast(prefix, limit, timeout_ms) => {
                say!("  [{at:>6} мс] шаг {index}: ждём число за {prefix:?}, не меньше {limit}");
                let value = line
                    .capture_number(prefix, patience(*timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
                let number: u64 = value
                    .parse()
                    .with_context(|| format!("шаг {index}: {value:?} — не число"))?;
                say!("             получено {number}");
                if number < *limit {
                    bail!("шаг {index}: за {prefix:?} стоит {number}, а нужно не меньше {limit}");
                }
            }
            Step::SeenAtLeast(prefix, limit) => {
                say!("  [{at:>6} мс] шаг {index}: число за {prefix:?} в выводе, не меньше {limit}");
                let Some(number) = line.seen_number(prefix) else {
                    bail!("шаг {index}: в выводе нет числа за {prefix:?}");
                };
                say!("             получено {number}");
                if number < *limit {
                    bail!("шаг {index}: за {prefix:?} стоит {number}, а нужно не меньше {limit}");
                }
            }
            Step::Expect(needle) => {
                let needle = fill(needle, &captured, &captured2);
                say!("  [{at:>6} мс] шаг {index}: проверяем {needle:?}");
                if !line.seen(&needle) {
                    bail!("шаг {index}: в выводе нет {needle:?}");
                }
            }
            Step::Absent(needle) => {
                let needle = fill(needle, &captured, &captured2);
                say!("  [{at:>6} мс] шаг {index}: проверяем отсутствие {needle:?}");
                if line.seen(&needle) {
                    bail!("шаг {index}: в выводе встретилось {needle:?}, чего быть не должно");
                }
            }
            Step::Key(name) => {
                say!("  [{at:>6} мс] шаг {index}: клавиша {name}");
                hmp.sendkey(name).with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(KEY_DELAY);
            }
            Step::Hold(name, ms) => {
                say!("  [{at:>6} мс] шаг {index}: клавиша {name} на {ms} мс");
                hmp.sendkey(&format!("{name} {ms}")).with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(Duration::from_millis(u64::from(*ms)) + KEY_DELAY);
            }
            Step::RepeatOn(only, name, times) => {
                if *only == arch {
                    say!("  [{at:>6} мс] шаг {index}: клавиша {name} ×{times} ({only:?})");
                    for _ in 0..*times {
                        hmp.sendkey(name).with_context(|| format!("шаг {index}"))?;
                        std::thread::sleep(KEY_DELAY);
                    }
                }
            }
            Step::Repeat(name, times) => {
                say!("  [{at:>6} мс] шаг {index}: клавиша {name} ×{times}");
                for _ in 0..*times {
                    hmp.sendkey(name).with_context(|| format!("шаг {index}"))?;
                    std::thread::sleep(KEY_DELAY);
                }
            }
            Step::Type(text) => {
                // Порты стенда — и в набираемом тексте (адрес сайта хоста в
                // строке браузера).
                let text = fill(text, &captured, &captured2);
                say!("  [{at:>6} мс] шаг {index}: набираем {text:?}");
                // `{secret:NAME}` (25.11, `obsos-rupor`): the value of the
                // host's FOSSAI_SECRET_NAME — a test account typed into a page;
                // the log above shows only the placeholder, never the value.
                let text = fill_secrets(&text).with_context(|| format!("шаг {index}"))?;
                for name in keys::spell(&text).with_context(|| format!("шаг {index}"))? {
                    hmp.sendkey(&name).with_context(|| format!("шаг {index}"))?;
                    std::thread::sleep(KEY_DELAY);
                }
            }
            Step::Line(text) => {
                let text = fill(text, &captured, &captured2);
                say!("  [{at:>6} мс] шаг {index}: в линию {text:?}");
                line.write_line(&text).with_context(|| format!("шаг {index}"))?;
            }
            Step::Raw(bytes) => {
                say!("  [{at:>6} мс] шаг {index}: в линию {bytes:02x?}");
                line.write_raw(bytes).with_context(|| format!("шаг {index}"))?;
            }
            Step::Aim(target) => {
                line.finish_line(Duration::from_secs(1));
                let log = line.text();
                let (width, height) = aim::screen(&log).with_context(|| format!("шаг {index}"))?;
                let from = *pointer.get_or_insert((width / 2, height / 2));
                let to = aim::resolve(*target, &log).with_context(|| format!("шаг {index}"))?;
                say!(
                    "  [{at:>6} мс] шаг {index}: наводим на {target:?} — {:?} -> {to:?}",
                    from
                );
                move_pointer(qmp.as_deref_mut(), hmp, from, to, width, height)
                    .with_context(|| format!("шаг {index}"))?;
                pointer = Some(to);
                // Гость разбирает отчёты в своём такте: не дав ему догнать,
                // следующий щелчок пришёлся бы по старому положению курсора.
                std::thread::sleep(KEY_DELAY);
            }
            Step::Move(dx, dy) => {
                say!("  [{at:>6} мс] шаг {index}: указатель на {dx},{dy}");
                line.finish_line(Duration::from_secs(1));
                let log = line.text();
                let (width, height) = aim::screen(&log).with_context(|| format!("шаг {index}"))?;
                let from = *pointer.get_or_insert((width / 2, height / 2));
                let to = (from.0 + dx, from.1 + dy);
                move_pointer(qmp.as_deref_mut(), hmp, from, to, width, height)
                    .with_context(|| format!("шаг {index}"))?;
                pointer = Some(to);
            }
            Step::Wheel(dz) => {
                say!("  [{at:>6} мс] шаг {index}: колесо на {dz}");
                hmp.mouse_wheel(*dz).with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(KEY_DELAY);
            }
            Step::WheelWith(keys, dz) => {
                say!("  [{at:>6} мс] шаг {index}: {keys}+колесо на {dz}");
                // Как у ClickWith: клавишу держит монитор, колесо — внутри
                // срока. Срок длиннее, чем у щелчка: клавиатура USB
                // опрашивается, и нажатие доходит до гостя позже колеса
                // (29.11: второй Ctrl+поворот подряд терялся).
                hmp.sendkey(&format!("{keys} 1200")).with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(Duration::from_millis(400));
                hmp.mouse_wheel(*dz).with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(Duration::from_millis(1200) + KEY_DELAY);
            }
            Step::Click => {
                say!("  [{at:>6} мс] шаг {index}: щелчок");
                press_button(qmp.as_deref_mut(), hmp, true)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(POINTER_DELAY);
                press_button(qmp.as_deref_mut(), hmp, false)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(KEY_DELAY);
            }
            Step::DoubleClick => {
                say!("  [{at:>6} мс] шаг {index}: двойной щелчок");
                for _ in 0..2 {
                    press_button(qmp.as_deref_mut(), hmp, true)
                        .with_context(|| format!("шаг {index}"))?;
                    std::thread::sleep(POINTER_DELAY);
                    press_button(qmp.as_deref_mut(), hmp, false)
                        .with_context(|| format!("шаг {index}"))?;
                    std::thread::sleep(POINTER_DELAY);
                }
                std::thread::sleep(KEY_DELAY);
            }
            Step::RightClick => {
                say!("  [{at:>6} мс] шаг {index}: щелчок правой");
                press_right(qmp.as_deref_mut(), hmp, true)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(POINTER_DELAY);
                press_right(qmp.as_deref_mut(), hmp, false)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(KEY_DELAY);
            }
            Step::MiddleClick => {
                say!("  [{at:>6} мс] шаг {index}: щелчок средней");
                press_middle(qmp.as_deref_mut(), hmp, true)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(POINTER_DELAY);
                press_middle(qmp.as_deref_mut(), hmp, false)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(KEY_DELAY);
            }
            Step::RightClickWith(keys) => {
                say!("  [{at:>6} мс] шаг {index}: {keys}+щелчок правой");
                hmp.sendkey(&format!("{keys} 700")).with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(Duration::from_millis(200));
                press_right(qmp.as_deref_mut(), hmp, true)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(POINTER_DELAY);
                press_right(qmp.as_deref_mut(), hmp, false)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(Duration::from_millis(700) + KEY_DELAY);
            }
            Step::ClickWith(keys) => {
                say!("  [{at:>6} мс] шаг {index}: {keys}+щелчок");
                // Монитор держит клавишу сам и отпускает по сроку; щелчок —
                // внутри срока, после того как нажатие дошло до гостя.
                hmp.sendkey(&format!("{keys} 700")).with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(Duration::from_millis(200));
                press_button(qmp.as_deref_mut(), hmp, true)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(POINTER_DELAY);
                press_button(qmp.as_deref_mut(), hmp, false)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(Duration::from_millis(700) + KEY_DELAY);
            }
            Step::PressWith(keys, ms) => {
                say!("  [{at:>6} мс] шаг {index}: {keys}+нажатие на {ms} мс");
                hmp.sendkey(&format!("{keys} {ms}")).with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(Duration::from_millis(200));
                press_button(qmp.as_deref_mut(), hmp, true)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(KEY_DELAY);
            }
            Step::Press => {
                say!("  [{at:>6} мс] шаг {index}: кнопка нажата");
                press_button(qmp.as_deref_mut(), hmp, true)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(KEY_DELAY);
            }
            Step::Stroke(points) => {
                say!("  [{at:>6} мс] шаг {index}: жест через {points:?}");
                line.finish_line(Duration::from_secs(1));
                let log = line.text();
                let (width, height) = aim::screen(&log).with_context(|| format!("шаг {index}"))?;
                let mut from = *pointer.get_or_insert((width / 2, height / 2));
                for (number, point) in points.iter().copied().enumerate() {
                    move_pointer(qmp.as_deref_mut(), hmp, from, point, width, height)
                        .with_context(|| format!("шаг {index}"))?;
                    from = point;
                    if number == 0 {
                        std::thread::sleep(POINTER_DELAY);
                        press_button(qmp.as_deref_mut(), hmp, true)
                            .with_context(|| format!("шаг {index}"))?;
                    }
                    std::thread::sleep(POINTER_DELAY);
                }
                pointer = Some(from);
            }
            Step::Release => {
                say!("  [{at:>6} мс] шаг {index}: кнопка отпущена");
                press_button(qmp.as_deref_mut(), hmp, false)
                    .with_context(|| format!("шаг {index}"))?;
                std::thread::sleep(KEY_DELAY);
            }
            Step::Plug(spec) => {
                say!("  [{at:>6} мс] шаг {index}: подключаем {spec}");
                hmp.device_add(spec).with_context(|| format!("шаг {index}"))?;
            }
            Step::Unplug(id) => {
                say!("  [{at:>6} мс] шаг {index}: выдёргиваем {id}");
                hmp.device_del(id).with_context(|| format!("шаг {index}"))?;
            }
            Step::Hmp(command) => {
                // `{stick}` (22.12, `ldhost-block`): the run's stick image -
                // the SD card goes back in with `change`.
                let stick = paths::test_dir().join(format!("{prefix}-stick.img"));
                let command = &command.replace("{stick}", &crate::util::qemu_path(&stick)?);
                say!("  [{at:>6} мс] шаг {index}: монитор QEMU: {command}");
                hmp.command(command).with_context(|| format!("шаг {index}"))?;
            }
            Step::Wait(ms) => {
                say!("  [{at:>6} мс] шаг {index}: пауза {ms} мс");
                std::thread::sleep(Duration::from_millis(*ms));
            }
            Step::Reset => {
                say!("  [{at:>6} мс] шаг {index}: сброс машины без предупреждения гостя");
                hmp.system_reset().with_context(|| format!("шаг {index}"))?;
            }
            Step::PowerButton => {
                say!("  [{at:>6} мс] шаг {index}: кнопка питания");
                hmp.system_powerdown().with_context(|| format!("шаг {index}"))?;
            }
            Step::Exits(timeout_ms) => {
                say!("  [{at:>6} мс] шаг {index}: ждём, что QEMU завершится сам");
                let deadline = Instant::now() + patience(*timeout_ms);
                loop {
                    match child.try_wait().with_context(|| format!("шаг {index}"))? {
                        Some(status) => {
                            say!("             QEMU завершился сам: {status}");
                            // Ненулевой код — не «выключилось как-то не так», а
                            // отказ эмулятора: гость, снявший питание, всегда
                            // даёт ноль. Разница важна, потому что первое
                            // означало бы работающее выключение.
                            if !status.success() {
                                bail!(
                                    "шаг {index}: QEMU завершился с {status}, \
                                     а выключение гостя даёт нулевой код"
                                );
                            }
                            break;
                        }
                        None if Instant::now() >= deadline => bail!(
                            "шаг {index}: QEMU всё ещё работает через {timeout_ms} мс — \
                             машина не выключилась"
                        ),
                        None => std::thread::sleep(Duration::from_millis(100)),
                    }
                }
                // Последним словам гостя надо дать доехать: питание снято, но
                // байты ещё в сокете, а следующие шаги (`Absent`, `Expect`)
                // читают именно то, что стенд успел принять.
                std::thread::sleep(Duration::from_millis(300));
            }
            Step::DataVolume(expect) => {
                let Some(path) = data_disk else {
                    bail!("шаг {index}: у сценария нет диска с томом btrfs");
                };
                // Процесс QEMU к этому шагу обязан быть мёртв: образ, который
                // читают, пока эмулятор в него пишет, описывает не том, а гонку.
                if child.try_wait().with_context(|| format!("шаг {index}"))?.is_none() {
                    bail!("шаг {index}: QEMU ещё работает — том читается только после выключения");
                }
                say!("  [{at:>6} мс] шаг {index}: том btrfs {} с хоста", path.display());
                datavol::check(path, expect).with_context(|| format!("шаг {index}"))?;
            }
            Step::PrefixTemplate(prefixes) => {
                let Some(disk) = data_disk else {
                    bail!("шаг {index}: у сценария нет установленного диска");
                };
                // Как и у `DataVolume`: читается только погасший гость.
                if child.try_wait().with_context(|| format!("шаг {index}"))?.is_none() {
                    bail!("шаг {index}: QEMU ещё работает — диск читается только после выключения");
                }
                for (guest, name) in *prefixes {
                    say!("  [{at:>6} мс] шаг {index}: шаблон префикса {name} с /{guest}");
                    crate::proton::save_template(disk, guest, name).with_context(|| format!("шаг {index}"))?;
                }
            }
            Step::Http(get) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                let what = if get.raw.is_empty() {
                    format!("{} {}", method_of(get), get.path)
                } else {
                    "запрос, написанный руками".to_string()
                };
                say!("  [{at:>6} мс] шаг {index}: с хоста на 127.0.0.1:{port} — {what}");
                let request = build_request(get, &fill(get.path, &captured, &captured2));
                let patience = patience(get.timeout_ms);
                let mut client = HttpClient::open(port, patience)
                    .with_context(|| format!("шаг {index}"))?;
                let answer = client.ask(&request).with_context(|| format!("шаг {index}"))?;
                say!(
                    "             ответ {} , тело {} байт",
                    answer.status,
                    answer.body.len()
                );
                if answer.status != get.status {
                    bail!(
                        "шаг {index}: ожидался код {}, пришёл {}\n{}",
                        get.status,
                        answer.status,
                        answer.head.trim_end()
                    );
                }
                let whole = answer.text();
                for needle in get.contains {
                    let needle = fill(needle, &captured, &captured2);
                    if !whole.contains(&needle) {
                        bail!("шаг {index}: в ответе нет \"{needle}\"\n{}", answer.head.trim_end());
                    }
                }
                for needle in get.absent {
                    let needle = fill(needle, &captured, &captured2);
                    if whole.contains(&needle) {
                        bail!("шаг {index}: в ответе есть то, чего быть не должно: \"{needle}\"");
                    }
                }
                if let Some(want) = get.body_len {
                    if answer.body.len() != want {
                        bail!(
                            "шаг {index}: тело в {} байт, ожидалось {want}",
                            answer.body.len()
                        );
                    }
                }
            }
            Step::HttpSession(session) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                say!(
                    "  [{at:>6} мс] шаг {index}: {} запроса в одном соединении",
                    session.requests.len()
                );
                let patience = patience(session.timeout_ms);
                let mut client = HttpClient::open(port, patience)
                    .with_context(|| format!("шаг {index}"))?;
                for (number, (path, status)) in session.requests.iter().enumerate() {
                    let request = format!(
                        "GET {path} HTTP/1.1\r\nHost: freeos\r\nConnection: keep-alive\r\n\r\n"
                    );
                    let answer = client
                        .ask(request.as_bytes())
                        .with_context(|| format!("шаг {index}: запрос {} ({path})", number + 1))?;
                    if answer.status != *status {
                        bail!(
                            "шаг {index}: запрос {} ({path}): ожидался код {status}, пришёл {}",
                            number + 1,
                            answer.status
                        );
                    }
                    say!("             {path} -> {} ({} байт)", answer.status, answer.body.len());
                }
                say!("             соединение выдержало все запросы подряд");
            }
            Step::HttpBulk(bulk) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                say!(
                    "  [{at:>6} мс] шаг {index}: качаем {} ({} байт) и сверяем каждый байт",
                    bulk.path,
                    bulk.bytes
                );
                let started = Instant::now();
                let patience = patience(bulk.timeout_ms);
                let mut client = HttpClient::open(port, patience)
                    .with_context(|| format!("шаг {index}"))?;
                let request = format!(
                    "GET {} HTTP/1.1\r\nHost: freeos\r\nConnection: close\r\n\r\n",
                    bulk.path
                );
                let answer = client.ask(request.as_bytes()).with_context(|| format!("шаг {index}"))?;
                if answer.status != 200 {
                    bail!("шаг {index}: ожидался код 200, пришёл {}", answer.status);
                }
                if answer.body.len() as u64 != bulk.bytes {
                    bail!(
                        "шаг {index}: приехало {} байт из {}",
                        answer.body.len(),
                        bulk.bytes
                    );
                }
                if let Some(at) = first_wrong(&answer.body, bulk.pattern) {
                    bail!("шаг {index}: байт {at} приехал не тем, каким уезжал");
                }
                let seconds = started.elapsed().as_secs_f64().max(0.001);
                say!(
                    "             {} байт совпали до последнего, {:.1} с ({:.0} КиБ/с)",
                    answer.body.len(),
                    seconds,
                    answer.body.len() as f64 / 1024.0 / seconds
                );
            }
            Step::HttpMany(many) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                say!(
                    "  [{at:>6} мс] шаг {index}: {} запросов одновременно на {}",
                    many.count,
                    many.path
                );
                let patience = patience(many.timeout_ms);
                let mut threads = Vec::new();
                for _ in 0..many.count {
                    let path = many.path.to_string();
                    threads.push(std::thread::spawn(move || -> Result<HttpAnswer> {
                        let mut client = HttpClient::open(port, patience)?;
                        let request = format!(
                            "GET {path} HTTP/1.1\r\nHost: freeos\r\nConnection: close\r\n\r\n"
                        );
                        client.ask(request.as_bytes())
                    }));
                }
                for (number, thread) in threads.into_iter().enumerate() {
                    let answer = thread
                        .join()
                        .map_err(|_| anyhow::anyhow!("шаг {index}: поток запроса упал"))?
                        .with_context(|| format!("шаг {index}: одновременный запрос {}", number + 1))?;
                    if answer.status != 200 {
                        bail!(
                            "шаг {index}: одновременный запрос {}: код {}",
                            number + 1,
                            answer.status
                        );
                    }
                    if !answer.text().contains(many.contains) {
                        bail!(
                            "шаг {index}: одновременный запрос {}: в ответе нет \"{}\"",
                            number + 1,
                            many.contains
                        );
                    }
                }
                say!("             все {} ответов пришли целыми", many.count);
            }
            Step::TcpEcho(text, timeout_ms) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                say!("  [{at:>6} мс] шаг {index}: с хоста на 127.0.0.1:{port} — \"{text}\"");
                let echoed = tcp_echo(port, text.as_bytes(), patience(*timeout_ms).as_millis() as u64)
                    .with_context(|| format!("шаг {index}"))?;
                if echoed != text.as_bytes() {
                    bail!(
                        "шаг {index}: вернулось не то: {:?}",
                        String::from_utf8_lossy(&echoed)
                    );
                }
                say!("             вернулось {} байт, совпало", echoed.len());
            }
            Step::TcpSilent(text, timeout_ms) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                say!("  [{at:>6} мс] шаг {index}: с хоста на 127.0.0.1:{port} — \"{text}\", эха быть не должно");
                match tcp_echo(port, text.as_bytes(), *timeout_ms) {
                    Ok(echoed) if !echoed.is_empty() => {
                        bail!("шаг {index}: гость ответил, хотя порт закрыт фильтром: {:?}", String::from_utf8_lossy(&echoed));
                    }
                    Ok(_) => say!("             эха нет: соединение закрыто без данных"),
                    Err(err) => say!("             эха нет: {err:#}"),
                }
            }
            Step::TcpBulk(kilobytes, timeout_ms) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                say!("  [{at:>6} мс] шаг {index}: {kilobytes} КиБ туда и обратно");
                // Узор, а не нули: одинаковые байты сошлись бы и при
                // перепутанном порядке сегментов, а такой — нет.
                let payload: Vec<u8> = (0..kilobytes * 1024)
                    .map(|i| (i % 251) as u8)
                    .collect();
                let echoed = tcp_echo(port, &payload, patience(*timeout_ms).as_millis() as u64)
                    .with_context(|| format!("шаг {index}"))?;
                if echoed.len() != payload.len() {
                    bail!(
                        "шаг {index}: отправлено {} байт, вернулось {}",
                        payload.len(),
                        echoed.len()
                    );
                }
                if let Some(at) = echoed.iter().zip(&payload).position(|(a, b)| a != b) {
                    bail!("шаг {index}: байт {at} вернулся изменённым");
                }
                say!("             {} байт совпали до последнего", echoed.len());
            }
            Step::Ssh(run) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                let what = match run.command {
                    "" => "оболочка",
                    command => command,
                };
                say!("  [{at:>6} мс] шаг {index}: ssh -v на 127.0.0.1:{port} — {what}");
                // Живая система впускает только `live` (фаза 68o).
                let account = if scenario.target == Target::Live { "live" } else { sshkeys::ACCOUNT };
                let output = run_ssh(port, run, account, prefix, index, patience(run.timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
                for line in output.lines().filter(|line| {
                    // В отчёт попадает только то, что говорит о протоколе и о
                    // входе: полный вывод `ssh -v` — это сотня строк про файлы
                    // настроек, которых на этой машине нет.
                    line.contains("kex")
                        || line.contains("host key")
                        || line.contains("Authentications")
                        || line.contains("Server accepts")
                        || line.contains("Permission denied")
                        || line.contains("Authenticated")
                        || line.starts_with("debug1: Remote protocol")
                }) {
                    say!("             {}", line.trim());
                }
                for needle in run.expect {
                    if !output.contains(needle) {
                        bail!("шаг {index}: в выводе ssh нет \"{needle}\"");
                    }
                }
                for needle in run.absent {
                    if output.contains(needle) {
                        bail!("шаг {index}: в выводе ssh есть \"{needle}\", а его быть не должно");
                    }
                }
            }
            Step::Rdp(run) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                say!("  [{at:>6} мс] шаг {index}: xfreerdp3 на 127.0.0.1:{port} как '{}'", run.user);
                // 11.12: the guest's own screen during the session.
                let (shot_ms, shot_name) = run.guest_shot;
                let mut guest_png = None;
                let mut shot_error = None;
                // 12.12: the person at the guest's own keyboard and mouse
                // during the session (`guest_input`).
                let mut guest_done = 0usize;
                let mut guest_pngs = Vec::new();
                let mut guest_error = None;
                let outcome = rdpclient::run(port, run.user, run.password, run.actions, run.size, run.args, prefix, index, patience(run.timeout_ms), |since| {
                    while guest_error.is_none() && guest_done < run.guest_input.len() && since >= Duration::from_millis(run.guest_input[guest_done].0) {
                        let action = run.guest_input[guest_done].1;
                        guest_done += 1;
                        say!("             гость во время сеанса: {action}");
                        match guest_action(hmp, action, prefix) {
                            Ok(Some(png)) => guest_pngs.push(png),
                            Ok(None) => {}
                            Err(err) => guest_error = Some(err),
                        }
                    }
                    if shot_name.is_empty() || guest_png.is_some() || shot_error.is_some() || since < Duration::from_millis(shot_ms) {
                        return;
                    }
                    let ppm = paths::test_dir().join(format!("{prefix}-{shot_name}.ppm"));
                    let png = paths::shot_png(&ppm);
                    match hmp.screendump(&ppm).and_then(|_| shot::ppm_to_png(&ppm, &png)) {
                        Ok(_) => guest_png = Some(png),
                        Err(err) => shot_error = Some(err),
                    }
                })
                .with_context(|| format!("шаг {index}"))?;
                if let Some(err) = shot_error {
                    return Err(err).with_context(|| format!("шаг {index}: снимок гостя '{shot_name}'"));
                }
                if let Some(err) = guest_error {
                    return Err(err).with_context(|| format!("шаг {index}: действие гостя во время сеанса"));
                }
                if guest_done < run.guest_input.len() {
                    bail!("шаг {index}: сеанс кончился раньше действий гостя ({} из {})", guest_done, run.guest_input.len());
                }
                for png in guest_pngs {
                    say!("             снимок гостя во время сеанса -> {}", png.display());
                    shots.push(png);
                }
                if let Some(png) = guest_png {
                    say!("             снимок гостя во время сеанса -> {}", png.display());
                    shots.push(png);
                }
                for line in outcome.log.lines().filter(|line| line.contains("ERROR") || line.contains("gdi_init_ex") || line.contains("LOGON")) {
                    say!("             {}", line.trim());
                }
                for needle in run.expect {
                    if !outcome.log.contains(needle) {
                        bail!("шаг {index}: в журнале клиента нет \"{needle}\"");
                    }
                }
                for needle in run.absent {
                    if outcome.log.contains(needle) {
                        bail!("шаг {index}: в журнале клиента есть \"{needle}\", а его быть не должно");
                    }
                }
                if !run.shot.is_empty() {
                    let Some(png) = outcome.shots.iter().find(|p| p.to_string_lossy().ends_with(&format!("-rdp-{}.png", run.shot))) else {
                        bail!("шаг {index}: клиент не снял '{}'", run.shot);
                    };
                    let colors = rdpclient::colors(png)?;
                    say!("             снимок клиента {} — {colors} цвет(ов)", png.display());
                    if colors < 64 {
                        bail!("шаг {index}: в окне клиента {colors} цвет(ов) — стол не пришёл");
                    }
                    // 14.12: `=NAME` — tile by tile: at most 3 tiles (caret,
                    // clock, pointer) may differ.
                    if let Some(name) = run.same_as.strip_prefix('=') {
                        let guest = paths::shot_png(&paths::test_dir().join(format!("{prefix}-{name}.ppm")));
                        let stale = rdpclient::stale_tiles(png, &guest)?;
                        say!("             плиток 64x64, отличных от экрана гостя '{name}': {} {:?}", stale.len(), &stale[..stale.len().min(16)]);
                        if stale.len() > 3 {
                            bail!("шаг {index}: у клиента остались устаревшие плитки: {} шт.", stale.len());
                        }
                    } else if !run.same_as.is_empty() {
                        let guest = paths::shot_png(&paths::test_dir().join(format!("{prefix}-{}.ppm", run.same_as)));
                        let (same, total) = rdpclient::compare(png, &guest)?;
                        say!("             совпало {same} из {total} точек со снимком гостя '{}'", run.same_as);
                        if same * 10 < total * 9 {
                            bail!("шаг {index}: картинка клиента не совпадает с экраном гостя ({same} из {total})");
                        }
                    }
                }
                shots.extend(outcome.shots);
            }
            Step::Mstsc(run) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                say!("  [{at:>6} мс] шаг {index}: mstsc на 127.0.0.1:{port} как '{}' (CredSSP {})", run.user, if run.nla { "вкл" } else { "выкл" });
                // The session size the guest shows (GOP mode of the stand): without it
                // mstsc opens an 800x600 window with scrollbars.
                let outcome = mstsc::run(port, run.user, run.password, run.nla, run.actions, (1280, 720), prefix, index, patience(run.timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
                for line in outcome.log.lines() {
                    say!("             {}", line.trim());
                }
                for needle in run.expect {
                    if !outcome.log.contains(needle) {
                        bail!("шаг {index}: в выводе mstsc нет \"{needle}\"");
                    }
                }
                for needle in run.absent {
                    if outcome.log.contains(needle) {
                        bail!("шаг {index}: в выводе mstsc есть \"{needle}\", а его быть не должно");
                    }
                }
                if !run.shot.is_empty() {
                    let Some(png) = outcome.shots.iter().find(|p| p.to_string_lossy().ends_with(&format!("-mstsc-{}.png", run.shot))) else {
                        bail!("шаг {index}: mstsc не снят '{}'", run.shot);
                    };
                    let colors = rdpclient::colors(png)?;
                    say!("             снимок mstsc {} — {colors} цвет(ов)", png.display());
                    if colors < 64 {
                        bail!("шаг {index}: в окне mstsc {colors} цвет(ов) — стол не пришёл");
                    }
                    if !run.same_as.is_empty() {
                        let guest = paths::shot_png(&paths::test_dir().join(format!("{prefix}-{}.ppm", run.same_as)));
                        let (same, total) = rdpclient::compare(png, &guest)?;
                        say!("             совпало {same} из {total} точек со снимком гостя '{}'", run.same_as);
                        if same * 10 < total * 9 {
                            bail!("шаг {index}: картинка mstsc не совпадает с экраном гостя ({same} из {total})");
                        }
                    }
                }
                shots.extend(outcome.shots);
            }
            Step::Sftp(run) => {
                let Some(port) = hostfwd else {
                    bail!("шаг {index}: сценарий не пробрасывает порт, стучаться некуда");
                };
                let what = match &run.transfer {
                    scenarios::Transfer::Batch(batch) => {
                        format!("sftp -b: {}", batch.lines().next().unwrap_or("").trim())
                    }
                    scenarios::Transfer::ScpPut(local, remote) => format!("scp {local} -> {remote}"),
                    scenarios::Transfer::ScpGet(remote, local) => format!("scp {remote} -> {local}"),
                };
                say!("  [{at:>6} мс] шаг {index}: {what}");
                let output = run_sftp(port, run, prefix, index, patience(run.timeout_ms))
                    .with_context(|| format!("шаг {index}"))?;
                for needle in run.expect {
                    if !output.contains(needle) {
                        bail!("шаг {index}: в выводе клиента нет \"{needle}\"");
                    }
                }
                for needle in run.absent {
                    if output.contains(needle) {
                        bail!("шаг {index}: в выводе клиента есть \"{needle}\", а его быть не должно");
                    }
                }
            }
            Step::Shot(name) => {
                say!("  [{at:>6} мс] шаг {index}: снимок '{name}'");
                let ppm = paths::test_dir().join(format!("{prefix}-{name}.ppm"));
                let png = paths::shot_png(&ppm);
                std::fs::create_dir_all(paths::test_dir()).ok();
                let took = hmp.screendump(&ppm).with_context(|| format!("шаг {index}"))?;
                report_slow_shot(index, took);
                let (w, h) = shot::ppm_to_png(&ppm, &png).with_context(|| format!("шаг {index}"))?;
                say!("             {w}x{h} -> {}", png.display());
                shots.push(png);
            }
            Step::ShotHead(name, head) => {
                say!("  [{at:>6} мс] шаг {index}: снимок '{name}' выхода {head}");
                let ppm = paths::test_dir().join(format!("{prefix}-{name}.ppm"));
                let png = paths::shot_png(&ppm);
                std::fs::create_dir_all(paths::test_dir()).ok();
                let took = hmp.screendump_head(&ppm, "gpu0", *head).with_context(|| format!("шаг {index}"))?;
                report_slow_shot(index, took);
                let (w, h, colors) =
                    shot::ppm_to_png_colors(&ppm, &png).with_context(|| format!("шаг {index}"))?;
                say!("             {w}x{h}, {colors} цвет(ов) -> {}", png.display());
                shots.push(png);
                // Выход, на котором стол, — это обои: чёрный кадр в пару
                // цветов значит, что монитор не подключён к столу.
                if colors < 32 {
                    bail!("шаг {index}: на выходе {head} {colors} цвет(ов) — монитор не нарисован");
                }
            }
            Step::Tone(hz) => {
                say!("  [{at:>6} мс] шаг {index}: в звуке гостя — тон {hz} Гц");
                let (found, loud_ms) = tone::dominant(&sound_file(prefix), sound_mark)
                    .with_context(|| format!("шаг {index}"))?;
                say!("             {found} Гц, громко {loud_ms} мс");
                let tolerance = (*hz / 50).max(5);
                if found.abs_diff(*hz) > tolerance {
                    bail!("шаг {index}: в звуке {found} Гц, а не {hz}");
                }
            }
            Step::SoundMark => {
                // Нет файла — ещё ничего не звучало: метка в начале.
                sound_mark = tone::frames(&sound_file(prefix)).unwrap_or(0);
                say!("  [{at:>6} мс] шаг {index}: метка звука гостя на кадре {sound_mark}");
            }
            Step::Heard(min_ms) => {
                say!("  [{at:>6} мс] шаг {index}: в звуке гостя слышно не меньше {min_ms} мс");
                let heard = tone::heard(&sound_file(prefix), 100).with_context(|| format!("шаг {index}"))?;
                say!("             слышно {heard} мс");
                if heard < *min_ms {
                    bail!("шаг {index}: слышно {heard} мс, нужно {min_ms}");
                }
            }
            Step::Mirror(title, name, permille) => {
                line.finish_line(Duration::from_secs(1));
                let log = line.text();
                say!("  [{at:>6} мс] шаг {index}: снимок '{name}': окно '{title}' показывает этот же экран");
                let (cx, cy) = aim::content_origin(&log, title).with_context(|| format!("шаг {index}"))?;
                let marker = "mstsc: picture at ";
                let picture = log
                    .lines()
                    .filter_map(|l| l.split(marker).nth(1))
                    .last()
                    .and_then(|rest| {
                        let mut words = rest.split_whitespace();
                        let (x, y) = words.next()?.split_once(',')?;
                        let (w, h) = words.next()?.split_once('x')?;
                        Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?, w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
                    })
                    .with_context(|| format!("шаг {index}: в журнале нет '{marker}'"))?;
                let ppm = paths::test_dir().join(format!("{prefix}-{name}.ppm"));
                let png = paths::shot_png(&ppm);
                std::fs::create_dir_all(paths::test_dir()).ok();
                let took = hmp.screendump(&ppm).with_context(|| format!("шаг {index}"))?;
                report_slow_shot(index, took);
                shot::ppm_to_png(&ppm, &png).with_context(|| format!("шаг {index}"))?;
                shots.push(png.clone());
                let part = (cx + picture.0, cy + picture.1, picture.2, picture.3);
                let (same, total) = rdpclient::mirror(&png, part).with_context(|| format!("шаг {index}"))?;
                say!("             картинка окна {part:?}: {same} из {total} точек совпали с экраном");
                if (same as u64) * 1000 < u64::from(*permille) * total as u64 {
                    bail!("шаг {index}: окно '{title}' показывает не этот экран: {same} из {total} точек");
                }
            }
            Step::Painted(name) => {
                say!("  [{at:>6} мс] шаг {index}: снимок '{name}' обязан быть нарисован");
                let ppm = paths::test_dir().join(format!("{prefix}-{name}.ppm"));
                let png = paths::shot_png(&ppm);
                std::fs::create_dir_all(paths::test_dir()).ok();
                let took = hmp.screendump(&ppm).with_context(|| format!("шаг {index}"))?;
                report_slow_shot(index, took);
                let (w, h, colors) =
                    shot::ppm_to_png_colors(&ppm, &png).with_context(|| format!("шаг {index}"))?;
                say!("             {w}x{h}, {colors} цвет(ов) -> {}", png.display());
                shots.push(png);
                if colors < 32 {
                    bail!("шаг {index}: на экране {colors} цвет(ов) — ничего не нарисовано");
                }
            }
            Step::Screen(width, height) => {
                say!("  [{at:>6} мс] шаг {index}: экран гостя должен быть {width}x{height}");
                // Размер спрашивается у QEMU, а не у журнала гостя: строка
                // «стол перешёл на 1024x768» доказывает только то, что стол так
                // думает. Кадр, который отдаёт монитор, — это то, что показывает
                // устройство.
                let ppm = paths::test_dir().join(format!("{prefix}-screen.ppm"));
                let png = paths::shot_png(&ppm);
                std::fs::create_dir_all(paths::test_dir()).ok();
                let took = hmp.screendump(&ppm).with_context(|| format!("шаг {index}"))?;
                report_slow_shot(index, took);
                let (w, h) = shot::ppm_to_png(&ppm, &png).with_context(|| format!("шаг {index}"))?;
                if (w, h) != (*width, *height) {
                    bail!("шаг {index}: экран гостя {w}x{h}, а не {width}x{height}");
                }
            }
        }
    }
    Ok(())
}

/// Файл звука гостя для прогона с этим префиксом (фаза 67e).
fn sound_file(prefix: &str) -> PathBuf {
    // QEMU's wav backend does not create the directory: on a fresh CI runner
    // (a chain segment's first scenario, 18.12) `build/test` did not exist
    // yet, the guest's sound card never answered and csound/sdl/chda failed.
    let dir = paths::test_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("{prefix}-sound.wav"))
}

/// Назвать вслух снимок, который делался неприлично долго.
///
/// Единственный способ узнать настоящий разброс. Снимок — это два с лишним
/// мегабайта, которые QEMU пишет синхронно, и на стенде таких машин три; срок
/// в мониторе взят с запасом, а не измерен. Строка ниже копится в журналах
/// прогонов, и по ней — а не по догадке — однажды будет выставлено число.
///
/// Порог — пять секунд: столько обычная команда монитора не занимает никогда.
fn report_slow_shot(index: usize, took: std::time::Duration) {
    const LOUD: std::time::Duration = std::time::Duration::from_secs(5);

    if took >= LOUD {
        say!("             ВНИМАНИЕ: снимок на шаге {index} занял {} мс", took.as_millis());
    }
}

/// Позвать штатный `ssh` и вернуть всё, что он написал.
///
/// Проверка знания хоста выключена намеренно и двумя способами сразу: ключ
/// хоста у гостя новый на каждом прогоне, а файл известных хостов уводится в
/// никуда. Иначе второй прогон встречал бы предупреждение о подмене ключа и
/// отказ подключаться — то есть проверял бы аккуратность клиента, а не нас.
fn run_ssh(
    port: u16,
    run: &scenarios::SshRun,
    account: &str,
    prefix: &str,
    index: usize,
    // Срок — уже с поправкой на число воркеров (см. `patience` в `play`).
    timeout: Duration,
) -> Result<String> {
    use std::process::Command;

    let timeout_ms = timeout.as_millis() as u64;
    // Файл известных хостов — свой у каждого прогона, а не один на стенд:
    // прогонов теперь может идти несколько сразу, и общий файл они бы
    // пересоздавали друг у друга под ногами.
    let known_hosts = paths::test_dir().join(format!("{prefix}-known-hosts"));
    std::fs::create_dir_all(paths::test_dir()).ok();
    // Файл известных хостов пересоздаётся пустым: ключ гостя меняется от
    // прогона к прогону, и запись от прошлого раза — это гарантированный отказ.
    std::fs::write(&known_hosts, b"").ok();

    let mut cmd = Command::new("ssh");
    cmd.arg("-v")
        .arg("-p")
        .arg(port.to_string())
        .arg("-o")
        .arg("StrictHostKeyChecking=no")
        .arg("-o")
        .arg(format!("UserKnownHostsFile={}", known_hosts.display()))
        // Пароль спрашивать некому: прогон идёт без человека, а клиент, дойдя
        // до запроса пароля, повис бы до таймаута.
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg(format!("ConnectTimeout={}", (timeout_ms / 1000).max(5)))
        .arg("-o")
        .arg("PreferredAuthentications=publickey")
        // Ни агента, ни ключей «по умолчанию». Иначе прогон зависел бы от того,
        // какие ключи лежат у разработчика в `~/.ssh`, — то есть у одного шёл
        // бы иначе, чем у другого.
        .arg("-o")
        .arg("IdentityAgent=none")
        .arg("-o")
        .arg("IdentitiesOnly=yes")
        // Псевдотерминал не запрашивается: его здесь нет, и запрос кончился бы
        // строкой про неудавшийся pty в каждом прогоне.
        .arg("-T");
    match run.identity {
        scenarios::Identity::None => {}
        scenarios::Identity::Authorized => {
            cmd.arg("-i").arg(sshkeys::authorized()?);
        }
        scenarios::Identity::Stranger => {
            cmd.arg("-i").arg(sshkeys::stranger()?);
        }
    }
    cmd.arg(format!("{account}@127.0.0.1"));
    if !run.command.is_empty() {
        cmd.arg(run.command);
    }
    // Ввод подаётся каналом, а не с терминала: терминала у прогона нет вовсе, и
    // клиент, увидев его отсутствие, сам не стал бы просить псевдотерминал.
    cmd.stdin(if run.stdin.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    });
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    // Запуск с ожиданием по часам, а не `output()`. У `ssh` нет предела на
    // время рукопожатия: сервер, замолчавший после согласования алгоритмов,
    // держит клиента бесконечно, и стенд вместе с ним. Ровно это и случилось
    // на первом же прогоне — прогон встал насмерть, а причина была в госте.
    let mut child = cmd
        .spawn()
        .context("не удалось запустить ssh; он нужен для этой проверки")?;

    // Ввод отдаётся сразу и целиком, после чего канал закрывается. Закрытие —
    // половина проверки: оно доезжает до гостя как `CHANNEL_EOF`, и построчный
    // сеанс обязан на нём закончиться, как заканчивается всякая оболочка на
    // `Ctrl-D`. Клиент, у которого вход остался открытым, ждал бы до таймаута.
    if !run.stdin.is_empty() {
        use std::io::Write as _;
        let mut input = child
            .stdin
            .take()
            .context("у ssh не оказалось входного канала")?;
        input
            .write_all(run.stdin.as_bytes())
            .context("не удалось отдать ssh его ввод")?;
    }

    // Журнал у каждого запуска свой: в одном сценарии их несколько, и общий
    // файл сохранил бы только последний — то есть как раз не тот, на котором
    // сценарий упал.
    let log = paths::test_dir().join(format!("{prefix}-ssh-{index}.log"));
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait()? {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                child.kill().ok();
                // Даже у зависшего клиента есть что рассказать: он успел
                // напечатать всё, что понял до молчания, и именно эти строки
                // объясняют, чего он ждал.
                let output = child.wait_with_output()?;
                let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
                text.push_str(&String::from_utf8_lossy(&output.stdout));
                std::fs::create_dir_all(paths::test_dir()).ok();
                std::fs::write(&log, text.as_bytes()).ok();
                bail!(
                    "ssh не ответил за {timeout_ms} мс — гость молчит после рукопожатия;                      что успел сказать клиент: {}",
                    log.display()
                );
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    let output = child.wait_with_output()?;
    // Оба потока вместе: `ssh -v` пишет диагностику в поток ошибок, а вывод
    // удалённой команды — в обычный, и проверять приходится и то и другое.
    let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stdout));

    // Полный вывод клиента ложится рядом с журналом гостя. Он и есть вторая
    // половина картины: гость рассказывает, что делал он, а `ssh -v` — что из
    // этого понял тот, кто с ним разговаривал.
    std::fs::write(&log, text.as_bytes()).ok();
    say!("             вывод ssh: {}", log.display());

    Ok(text)
}

/// Позвать штатный `sftp` или `scp` и вернуть всё, что он написал (фаза 38c).
///
/// Рабочий каталог у шага свой (`build/test/<прогон>-sftp/`), и клиент
/// запускается **в нём**: локальные пути в пакете — просто имена. Абсолютный
/// путь Windows в пакете `sftp` — это буква диска с двоеточием, и как её поймёт
/// клиент, зависит от того, чей это `sftp`: из Windows или из Git.
fn run_sftp(
    port: u16,
    run: &scenarios::SftpRun,
    prefix: &str,
    index: usize,
    timeout: Duration,
) -> Result<String> {
    use std::process::Command;

    let dir = paths::test_dir().join(format!("{prefix}-sftp"));
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("не удалось создать {}", dir.display()))?;
    for name in run.fresh {
        let _ = std::fs::remove_file(dir.join(name));
    }
    for (name, source) in run.stage {
        let target = dir.join(name);
        match source {
            scenarios::Source::Random(len) => {
                std::fs::write(&target, pseudo_random(*len))
                    .with_context(|| format!("не удалось записать {}", target.display()))?;
            }
            scenarios::Source::Repo(path) => {
                let from = paths::workspace_root().join(path);
                std::fs::copy(&from, &target).with_context(|| {
                    format!("не удалось скопировать {} в {}", from.display(), target.display())
                })?;
            }
        }
    }

    let known_hosts = paths::test_dir().join(format!("{prefix}-known-hosts"));
    std::fs::write(&known_hosts, b"").ok();
    let key = sshkeys::authorized()?;
    let destination = format!("{}@127.0.0.1", sshkeys::ACCOUNT);

    let (program, mut cmd) = match &run.transfer {
        scenarios::Transfer::Batch(_) => ("sftp", Command::new("sftp")),
        _ => ("scp", Command::new("scp")),
    };
    cmd.current_dir(&dir)
        // У `sftp` и `scp` порт — заглавной `-P`: строчная у них занята.
        .arg("-P")
        .arg(port.to_string())
        .arg("-o")
        .arg("StrictHostKeyChecking=no")
        .arg("-o")
        .arg(format!("UserKnownHostsFile={}", known_hosts.display()))
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("IdentityAgent=none")
        .arg("-o")
        .arg("IdentitiesOnly=yes")
        .arg("-o")
        .arg("PreferredAuthentications=publickey")
        .arg("-i")
        .arg(&key);
    match &run.transfer {
        scenarios::Transfer::Batch(batch) => {
            let file = dir.join("batch.txt");
            let text: String = batch.lines().map(|line| format!("{}\n", line.trim())).collect();
            std::fs::write(&file, text)
                .with_context(|| format!("не удалось записать {}", file.display()))?;
            cmd.arg("-b").arg("batch.txt").arg(&destination);
        }
        // Протокол у `scp` с OpenSSH 9 — SFTP, и это ровно то, что здесь
        // проверяется. Старый протокол (`-O`) не просим: его нет и не будет.
        scenarios::Transfer::ScpPut(local, remote) => {
            cmd.arg(local).arg(format!("{destination}:{remote}"));
        }
        scenarios::Transfer::ScpGet(remote, local) => {
            cmd.arg(format!("{destination}:{remote}")).arg(local);
        }
    }
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let log = paths::test_dir().join(format!("{prefix}-{program}-{index}.log"));
    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .with_context(|| format!("не удалось запустить {program}; он нужен для этой проверки"))?;
    // Вывод забирается потоками, пока клиент работает: `sftp -b` печатает
    // строку на каждую команду пакета, и канал, который никто не читает,
    // однажды заполнится и остановит клиента посреди передачи.
    let mut stdout = child.stdout.take().context("у клиента нет вывода")?;
    let mut stderr = child.stderr.take().context("у клиента нет потока ошибок")?;
    let out_reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        std::io::Read::read_to_end(&mut stdout, &mut text).ok();
        text
    });
    let err_reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        std::io::Read::read_to_end(&mut stderr, &mut text).ok();
        text
    });

    let deadline = started + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                child.kill().ok();
                let _ = child.wait();
                let mut text = String::from_utf8_lossy(&err_reader.join().unwrap_or_default())
                    .into_owned();
                text.push_str(&String::from_utf8_lossy(&out_reader.join().unwrap_or_default()));
                std::fs::write(&log, text.as_bytes()).ok();
                bail!(
                    "{program} не закончил за {} мс; что он успел сказать: {}",
                    timeout.as_millis(),
                    log.display()
                );
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let elapsed = started.elapsed();
    let mut text = String::from_utf8_lossy(&out_reader.join().unwrap_or_default()).into_owned();
    text.push_str(&String::from_utf8_lossy(&err_reader.join().unwrap_or_default()));
    std::fs::write(&log, text.as_bytes()).ok();
    say!(
        "             {program} закончил с кодом {} за {:.1} с; вывод: {}",
        status.code().unwrap_or(-1),
        elapsed.as_secs_f64(),
        log.display()
    );
    for line in text.lines().filter(|line| !line.trim().is_empty()).take(24) {
        say!("             | {}", line.trim_end());
    }

    if let Some(name) = run.measure {
        let size = std::fs::metadata(dir.join(name))
            .with_context(|| format!("нет файла {name} для замера"))?
            .len();
        let seconds = elapsed.as_secs_f64().max(0.001);
        // Время — всего запуска клиента, вместе с рукопожатием и входом. На
        // мегабайтах это единицы процентов, и честнее назвать их, чем вычесть
        // на глаз.
        say!(
            "             скорость: {} КиБ за {seconds:.1} с — {:.0} КиБ/с (вместе с входом)",
            size / 1024,
            size as f64 / 1024.0 / seconds
        );
    }

    if let Some((a, b)) = run.compare {
        let left = std::fs::read(dir.join(a)).with_context(|| format!("нет файла {a}"))?;
        let right = std::fs::read(dir.join(b))
            .with_context(|| format!("нет файла {b} — клиент его не получил"))?;
        if left.len() != right.len() {
            bail!("{a} — {} байт, {b} — {} байт", left.len(), right.len());
        }
        if let Some(at) = left.iter().zip(&right).position(|(x, y)| x != y) {
            bail!("{a} и {b} расходятся с байта {at}");
        }
        say!("             {a} и {b}: {} байт совпали до последнего", left.len());
    }

    // Код клиента проверяется после сверки: пакет с `-` перед командой
    // допускает отказ этой команды, и код тогда нулевой; ненулевой — значит
    // отказала команда, отказа которой сценарий не ждал.
    if !status.success() {
        bail!("{program} закончил с кодом {:?}; вывод: {}", status.code(), log.display());
    }
    Ok(text)
}

/// Псевдослучайные байты для передачи: xorshift64*, зерно — часы хоста.
///
/// Криптографическое качество здесь не нужно: нужно, чтобы файл не совпадал
/// сам с собой ни при каком сдвиге, кратном куску передачи. Зерно от часов —
/// чтобы файл от прошлого прогона, оставшийся в госте, не сошёлся с новым.
fn pseudo_random(len: usize) -> Vec<u8> {
    let mut state = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
        | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        out.extend_from_slice(&state.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes());
    }
    out.truncate(len);
    out
}

/// Порты, которые стенд занимает на хосте под один прогон.
///
/// # Три из них закреплены за конфигурацией
///
/// Адреса серверов обновлений уезжают гостю в `/etc/update.cfg` — файл на
/// разделе состояния, который пишется **до** запуска машины и переживает
/// запуск команды. Спросить свободный номер у ядра ОС, как это делается для
/// серийной линии, здесь негде: к моменту, когда номер стал бы известен, файл
/// уже записан. Номер, привязанный к **воркеру**, тоже не годится — при
/// следующем запуске цепочка достанется другому воркеру, а на диске останется
/// прежний адрес, и гость пошёл бы туда, где никто не слушает.
///
/// Поэтому номер закреплён за конфигурацией: `x86_64/debug` получает 2002–2004
/// (те же, что были всегда), `x86_64/release` — 2012–2014, и так далее. Занять
/// их одновременно два прогона не могут: с сервером обновлений работают только
/// сценарии, читающие установленный диск, а они собраны в одну неделимую
/// цепочку, и цепочка у конфигурации одна.
///
/// # Четвёртый выдаёт ядро ОС
///
/// Эхо-серверу такой привязки не нужно: его адрес попадает в гостя строкой
/// команды, которую стенд набирает **во время** прогона (`echoc 10.0.2.2
/// {echo} ...`), и подставить туда можно что угодно. Значит и незачем: порт,
/// выданный ядром из свободных, не конфликтует ни с чем и никогда.
#[derive(Clone, Copy)]
struct HostPorts {
    /// Эхо-сервер, к которому подключается гость. Ноль — сценарию он не нужен.
    echo: u16,
    /// Веб-сервер хоста, которого проксирует гость. Ноль — не нужен.
    ///
    /// Номер выдаёт ядро ОС, как и у эхо-сервера, и по той же причине: адрес
    /// уезжает в гостя строкой команды, которую стенд набирает во время
    /// прогона, — значит закреплять его за конфигурацией незачем.
    site: u16,
    /// Репозиторий обновлений по обычному HTTP.
    repo: u16,
    /// Он же по HTTPS, с корнем, который гость знает.
    tls: u16,
    /// Он же по HTTPS, с корнем, которого гость не знает.
    stranger: u16,
}

impl HostPorts {
    fn for_config(arch: Arch, release: bool) -> Self {
        let slot = match arch {
            Arch::X86_64 => 0,
            Arch::Aarch64 => 2,
        } + u16::from(release);
        // `FOSSAI_PORT_BASE` (21.12): agents on one PC run the same
        // configuration at once, and the fixed four ports collided ("port 2013
        // is taken"); each takes its own base (a multiple of 10, < 60000).
        let base = std::env::var("FOSSAI_PORT_BASE").ok().and_then(|value| value.parse::<u16>().ok()).filter(|base| *base < 60000).unwrap_or(2000) + 10 * slot;
        Self {
            echo: 0,
            site: 0,
            repo: base + 2,
            tls: base + 3,
            stranger: base + 4,
        }
    }
}

/// Сервер стенда, живущий ровно столько, сколько идёт сценарий.
///
/// # Зачем понадобилась остановка
///
/// Раньше сервер запускался потоком, которому отдавали **копию** слушающего
/// сокета, и поток крутился в `incoming()` до конца процесса. Пока сценарии с
/// сервером обновлений гоняли по одному, это сходило с рук: процесс кончался
/// вместе с прогоном. Первый же полный прогон показал цену — `update-tls`
/// пришёл следом за `update-net`, порт 2002 всё ещё держал поток предыдущего
/// сценария, и проверка HTTPS упала на «адрес занят», не начавшись.
///
/// Закрыть сокет, уронив свою копию, нельзя: копия в потоке держит его сама, а
/// `accept` в ней спит. Поэтому сокет здесь неблокирующий, поток просыпается
/// раз в полсотни миллисекунд и смотрит на флаг, а [`Drop`] флаг поднимает и
/// дожидается потока — то есть возврат из сценария означает освобождённый порт,
/// а не «когда-нибудь освободится».
struct HostServer {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for HostServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Обслуживать соединения, пока сценарий не кончится.
///
/// Соединения обслуживаются по одному и намеренно: гость подключается
/// последовательно, а пул потоков ради этого — лишний способ отказать.
/// Дочитать, что гость ещё шлёт, прежде чем закрыть сокет («мягкое
/// закрытие»).
///
/// Закрыть сокет с непрочитанными байтами — значит послать `RST`, а `RST`
/// у гостя выбрасывает ответ, который тот ещё не дочитал. Так терялся индекс
/// в `update-tls` и каталог в `driver-net` (полный прогон 25.10): гость слал
/// `close_notify` уже после нашего `FIN`, Windows отвечала сбросом.
fn linger(stream: &mut std::net::TcpStream) {
    use std::io::Read;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    let mut scratch = [0u8; 1024];
    let until = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < until {
        match stream.read(&mut scratch) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

fn serve<F>(listener: std::net::TcpListener, handle: F) -> Result<HostServer>
where
    F: Fn(std::net::TcpStream) + Send + 'static,
{
    use std::sync::atomic::{AtomicBool, Ordering};

    listener
        .set_nonblocking(true)
        .context("не удалось сделать слушающий сокет неблокирующим")?;
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let worker = std::thread::spawn(move || {
        while !flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    // Принятый сокет наследует режим слушающего, а весь обмен
                    // ниже написан на блокирующих чтениях: без этой строки
                    // сервер отвечал бы «данных пока нет» на каждый запрос.
                    if stream.set_nonblocking(false).is_err() {
                        continue;
                    }
                    handle(stream);
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => break,
            }
        }
        // Сокет уезжает вместе с потоком и закрывается здесь — в этом весь
        // смысл: порт свободен ровно тогда, когда поток кончился.
    });
    Ok(HostServer { stop, worker: Some(worker) })
}

/// Поднять на хосте тот же репозиторий, но по HTTPS.
///
/// Реализация TLS здесь **чужая** (`rustls`), и это главное свойство проверки:
/// наш клиент, проверенный нашим же сервером, доказывал бы только то, что две
/// половины одной ошибки согласны друг с другом. Расписание ключей, разбор
/// расширений, порядок сообщений — всё это `rustls` делает по стандарту, а не
/// так, как поняли его мы.
fn start_host_tls_repo(root: PathBuf, port: u16, material: tlskeys::Material) -> Result<HostServer> {
    start_host_tls(root, port, material, false)
}

/// То же с TLS 1.2 (22.11): WinHTTP/schannel Wine в `proton-net` 1.3 не
/// предлагает, а настоящие серверы (API Universe of Tanks) 1.2 принимают.
fn start_host_tls12_site(root: PathBuf, port: u16, material: tlskeys::Material) -> Result<HostServer> {
    start_host_tls(root, port, material, true)
}

fn start_host_tls(root: PathBuf, port: u16, material: tlskeys::Material, tls12: bool) -> Result<HostServer> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::sync::Arc;

    // TLS 1.3, как было; 1.2 - только для `proton-net` ([`start_host_tls12_site`]).
    let versions: &[&rustls::SupportedProtocolVersion] =
        if tls12 { &[&rustls::version::TLS13, &rustls::version::TLS12] } else { &[&rustls::version::TLS13] };
    let config = rustls::ServerConfig::builder_with_protocol_versions(versions)
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(material.leaf_der)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(material.key_der)),
        )
        .context("rustls не принял сертификат стенда")?;
    let config = Arc::new(config);

    let listener = bind_with_patience(port, "сервер обновлений по HTTPS")?;
    let server = serve(listener, move |stream| {
        use std::io::{Read, Write};

        {
            stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
            // Срока на запись нет по той же причине, что у обычного сервера:
            // гость вычитывает поток медленно, и любой срок здесь означает, что
            // сервер обрывает исправную загрузку.
            stream.set_write_timeout(None).ok();

            let Ok(mut connection) = rustls::ServerConnection::new(config.clone()) else {
                return;
            };
            let mut stream = stream;

            // Обмен ведётся руками, а не через `StreamOwned`, и это не вкусовое
            // решение — на нём стенд встал на двадцать секунд.
            //
            // Дефект виден только в записи трафика: клиент присылает `Finished`
            // и запрос двумя сегментами через три миллисекунды, а сервер
            // успевает прочитать оба **одним** `read_tls`. Рукопожатие при этом
            // заканчивается, `complete_io` возвращается — и следующий вызов
            // снова идёт читать сокет, хотя запись с запросом уже лежит
            // разобранной в буфере. Читать нечего, и сервер стоит, пока клиент
            // не закроет соединение по своему сроку. Со стороны это выглядит
            // как «сервер не отвечает», и искать причину идут в клиента.
            //
            // Лекарство — порядок: **сначала разобрать то, что уже прочитано**,
            // и только потом блокироваться на сокете.
            let mut request = Vec::new();
            let mut broken = false;
            loop {
                if let Err(err) = connection.process_new_packets() {
                    eprintln!("[tls:{port}] разбор не удался: {err}");
                    broken = true;
                    break;
                }
                while connection.wants_write() {
                    if connection.write_tls(&mut stream).is_err() {
                        broken = true;
                        break;
                    }
                }
                if broken {
                    break;
                }
                let mut chunk = [0u8; 4096];
                match connection.reader().read(&mut chunk) {
                    Ok(0) => {}
                    Ok(got) => request.extend_from_slice(&chunk[..got]),
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => {
                        broken = true;
                        break;
                    }
                }
                // Запрос кончается пустой строкой; тела у GET нет, у POST
                // (`fetch --post`, 23.12) - столько, сколько сказано.
                if let Some(end) = find(&request, b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    let length = head.lines().find_map(|line| line.strip_prefix("content-length:")?.trim().parse::<usize>().ok()).unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
                match connection.read_tls(&mut stream) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(err) => {
                        eprintln!("[tls:{port}] чтение оборвалось: {err}");
                        broken = true;
                        break;
                    }
                }
            }
            if broken {
                return;
            }

            let sent = find(&request, b"\r\n\r\n").map_or(&[][..], |end| &request[end + 4..]);
            let same = !sent.is_empty() && sent.iter().enumerate().all(|(at, byte)| *byte == upload_pattern(at));
            let posted = format!("{} {} bytes", if same { "match" } else { "DIFFERS" }, sent.len());
            let request = String::from_utf8_lossy(&request).to_string();
            let first = request.lines().next().unwrap_or("");
            let mut fields = first.split_whitespace();
            let method = fields.next().unwrap_or("");
            let target = fields.next().unwrap_or("/");
            let body = match method {
                "GET" => file_for(&root, target),
                "POST" if target.starts_with("/upload") => Some(posted.into_bytes()),
                _ => None,
            };

            // `Range` as on the plain server (14.12): a mirror that resumes.
            let (response, part) = repo_answer(body.as_deref(), range_start(&request));
            let mut answer = response.into_bytes();
            if let Some(data) = body {
                answer.extend_from_slice(&data[part]);
            }
            let mut sent = 0usize;
            let mut failed = false;
            while sent < answer.len() {
                let took = match connection.writer().write(&answer[sent..]) {
                    Ok(0) => break,
                    Ok(took) => took,
                    Err(_) => {
                        failed = true;
                        break;
                    }
                };
                sent += took;
                while connection.wants_write() {
                    if connection.write_tls(&mut stream).is_err() {
                        failed = true;
                        break;
                    }
                }
                if failed {
                    break;
                }
            }
            // `close_notify` и `FIN`: гость дочитывает тело по длине, но сказать
            // «это конец, а не обрыв» обязан именно TLS — иначе оборванное
            // соединение неотличимо от законченного.
            connection.send_close_notify();
            while connection.wants_write() {
                if connection.write_tls(&mut stream).is_err() {
                    break;
                }
            }
            stream.flush().ok();
            stream.shutdown(std::net::Shutdown::Write).ok();
            linger(&mut stream);
        }
    })?;
    say!("стенд: сервер обновлений по HTTPS слушает {port}");
    Ok(server)
}

/// Занять порт, повторяя попытки: он мог остаться в `TIME_WAIT`.
fn bind_with_patience(port: u16, what: &str) -> Result<std::net::TcpListener> {
    for attempt in 0..10 {
        match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Ok(bound) => return Ok(bound),
            Err(err) if attempt == 9 => {
                return Err(err).with_context(|| format!("не удалось занять порт {port} под {what}"));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
    unreachable!("цикл выше либо занял порт, либо вернул ошибку")
}

/// Поднять на хосте сервер, раздающий каталог репозитория по HTTP.
///
/// Настоящий HTTP, а не заглушка, отвечающая одним и тем же: клиент в госте
/// разбирает строку состояния, заголовки и длину, и проверять его подделкой
/// значило бы проверять согласие двух наших же реализаций. Здесь сервер пишет
/// ответ по букве RFC 9112 — со строкой состояния, `Content-Length` и
/// `Connection: close`, — и отвечает `404` на то, чего нет: отказ гость обязан
/// понимать так же уверенно, как успех.
fn start_host_repo(root: PathBuf, port: u16, stall_once: bool) -> Result<HostServer> {
    use std::sync::atomic::{AtomicBool, Ordering};
    // Порт может ещё держаться в `TIME_WAIT` после прошлого прогона — ждём и
    // повторяем, а не падаем.
    let listener = bind_with_patience(port, "сервер обновлений")?;
    // Оборвать образ один раз (14.12, сценарий `update-resume`).
    let stall_once = AtomicBool::new(stall_once);
    let server = serve(listener, move |stream| {
        use std::io::{BufRead, BufReader, Write};

        {
            let mut stream = stream;
            // Срок на **запрос** — короткий: клиент, подключившийся и
            // замолчавший, не должен занимать сервер, который обслуживает по
            // одному.
            stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
            // А на **ответ** срока нет вовсе, и это не небрежность. Гость
            // вычитывает поток медленно: отладочное ядро под эмуляцией пишет
            // каждый кусок в ext2 и на это время не читает из сокета. Наш
            // передающий буфер тогда заполняется, `write_all` ждёт — и любой
            // срок на этом месте означает, что сервер обрывает исправную
            // загрузку. Ровно так первый прогон и упал: шестидесяти секунд
            // хватило на треть мегабайта, дальше пришёл `RST`, а выглядело это
            // как обрыв связи в госте.
            stream.set_write_timeout(None).ok();

            let mut reader = BufReader::new(match stream.try_clone() {
                Ok(clone) => clone,
                Err(_) => return,
            });
            let mut request = String::new();
            if reader.read_line(&mut request).is_err() {
                return;
            }
            // Остаток заголовка вычитывается: тела у GET нет, а непрочитанные
            // байты в сокете мешают закрытию. Из него нужен только `Range`.
            let mut head = String::new();
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) if line == "\r\n" || line == "\n" => break,
                    Ok(_) => head.push_str(&line),
                    Err(_) => break,
                }
            }

            let mut fields = request.split_whitespace();
            let method = fields.next().unwrap_or("");
            let target = fields.next().unwrap_or("/");
            let body = if method == "GET" { file_for(&root, target) } else { None };
            let start = range_start(&head);

            // `update-resume` (14.12): the image is cut off once in the middle
            // as on the real server - half the body, then silence longer than
            // the guest's 30 s body timeout, then the connection is closed.
            if let Some(data) = body.as_deref() {
                if start.is_none() && (target.ends_with(".fpk") || target.ends_with(".fzc")) && data.len() > 1 << 20 && stall_once.swap(false, Ordering::Relaxed) {
                    let (response, _) = repo_answer(Some(data), None);
                    let half = data.len() / 2;
                    say!("стенд: сервер обновлений отдаёт {target} до {half} байт и замолкает (update-resume)");
                    if stream.write_all(response.as_bytes()).is_ok() && stream.write_all(&data[..half]).is_ok() {
                        stream.flush().ok();
                        // Not a fixed pause: the half sits in socket buffers
                        // and the guest reads it for a while yet. Silence until
                        // the guest gives up on its own (its body timeout) and
                        // closes - at most two minutes.
                        use std::io::Read;
                        stream.set_read_timeout(Some(Duration::from_secs(120))).ok();
                        let mut scratch = [0u8; 256];
                        while matches!(stream.read(&mut scratch), Ok(got) if got > 0) {}
                    }
                    stream.shutdown(std::net::Shutdown::Both).ok();
                    return;
                }
            }
            if let Some(start) = start {
                say!("стенд: сервер обновлений: {target} с байта {start} (Range)");
            }

            let (response, part) = repo_answer(body.as_deref(), start);
            if stream.write_all(response.as_bytes()).is_err() {
                return;
            }
            if let Some(data) = body {
                if stream.write_all(&data[part]).is_err() {
                    return;
                }
            }
            stream.flush().ok();
            // Гость дочитывает тело по длине и закрывается сам; наш `FIN` нужен
            // ему только затем, чтобы не ждать своего таймаута на прощание.
            stream.shutdown(std::net::Shutdown::Write).ok();
            linger(&mut stream);
        }
    })?;
    say!("стенд: сервер обновлений слушает {port}, каталог отдаётся гостю");
    Ok(server)
}

/// Найти файл, который просят, — и не выпустить запрос за пределы каталога.
///
/// Проверка здесь не формальность: путь приходит из гостя, а раздаётся каталог
/// на машине разработчика. `..` в запросе означал бы, что сценарий, ошибившийся
/// в одной строке, читает что угодно на хосте.
fn file_for(root: &std::path::Path, target: &str) -> Option<Vec<u8>> {
    let target = target.split('?').next().unwrap_or(target);
    if let Some(body) = speed_body(target) {
        return Some(body);
    }
    let mut path = root.to_path_buf();
    for part in target.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains('\\') {
            return None;
        }
        path.push(part);
    }
    if !path.is_file() {
        return None;
    }
    std::fs::read(path).ok()
}

/// Ответы сценария `update-speed` (22.12): `/speed/<байт>` - столько
/// псевдослучайных байт (не больше 1 ГиБ), `/speed-ca.pem` - корень стенда,
/// которому гость Live доверяет по `fetch --ca` (на Live нет раздела
/// состояния, куда его положить заранее).
fn speed_body(target: &str) -> Option<Vec<u8>> {
    if target == "/speed-ca.pem" {
        return tlskeys::trusted().ok().map(|material| material.root_pem.into_bytes());
    }
    let size: usize = target.strip_prefix("/speed/")?.parse().ok()?;
    if size > 1 << 30 {
        return None;
    }
    // xorshift64: bytes that no layer could compress or guess.
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut body = Vec::with_capacity(size + 8);
    while body.len() < size {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        body.extend_from_slice(&state.to_le_bytes());
    }
    body.truncate(size);
    Some(body)
}

/// `Range: bytes=N-` в голове запроса (14.12, докачка `sysupdate`): с какого
/// байта гость просит файл. Другие формы диапазона гость не шлёт.
fn range_start(head: &str) -> Option<u64> {
    head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if !name.trim().eq_ignore_ascii_case("range") {
            return None;
        }
        value.trim().strip_prefix("bytes=")?.strip_suffix('-')?.parse().ok()
    })
}

/// Голова ответа репозитория и какой кусок файла за ней отдать: `200` целиком,
/// `206` с `Content-Range` по `Range` (как у GitHub и nginx), `416` за концом
/// файла, `404` без файла.
fn repo_answer(body: Option<&[u8]>, start: Option<u64>) -> (String, std::ops::Range<usize>) {
    let Some(data) = body else {
        return (String::from("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"), 0..0);
    };
    let len = data.len();
    match start {
        None => (
            format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n"),
            0..len,
        ),
        Some(start) if (start as usize) < len => {
            let start = start as usize;
            (
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{len}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                    len - start,
                    len - 1
                ),
                start..len,
            )
        }
        Some(_) => (
            format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            0..0,
        ),
    }
}

/// Ответ гостя, разобранный ровно настолько, насколько нужно проверке.
struct HttpAnswer {
    status: u16,
    /// Голова целиком, текстом, вместе с первой строкой.
    head: String,
    body: Vec<u8>,
}

impl HttpAnswer {
    /// Голова и тело одной строкой — то, в чём проверка ищет подстроки.
    ///
    /// Тело переводится в текст с потерями нарочно: искать `It works` в
    /// странице — обычное дело, а требовать от неё быть UTF-8 нельзя, потому
    /// что тем же клиентом качается и двоичный файл.
    fn text(&self) -> String {
        let mut whole = self.head.clone();
        whole.push_str(&String::from_utf8_lossy(&self.body));
        whole
    }
}

/// Клиент HTTP стенда: своё соединение, свой разбор.
///
/// # Почему разбор свой, а не крейтом `http`
///
/// Потому что проверять сервер его же разборщиком — значит проверять, что две
/// половины одного кода согласны друг с другом. Здесь два десятка строк,
/// написанных по стандарту и независимо: ищем пустую строку, берём код из
/// первой строки, длину — из `Content-Length`, а если его нет, читаем до
/// закрытия. Разойдись наш сервер со стандартом — разойдётся и с этим клиентом.
struct HttpClient {
    stream: std::net::TcpStream,
    /// Байты, прочитанные вперёд: хвост, приехавший вместе с телом.
    spare: Vec<u8>,
    patience: Duration,
}

impl HttpClient {
    fn open(port: u16, patience: Duration) -> Result<Self> {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let stream = std::net::TcpStream::connect_timeout(&address, patience)
            .with_context(|| format!("не удалось подключиться к 127.0.0.1:{port}"))?;
        stream.set_read_timeout(Some(patience))?;
        stream.set_write_timeout(Some(patience))?;
        stream.set_nodelay(true).ok();
        Ok(Self { stream, spare: Vec::new(), patience })
    }

    /// Отправить запрос и собрать ответ целиком.
    fn ask(&mut self, request: &[u8]) -> Result<HttpAnswer> {
        use std::io::Write;
        self.stream.write_all(request).context("запрос не ушёл")?;
        self.stream.flush().ok();

        let deadline = Instant::now() + self.patience;
        let end = loop {
            if let Some(at) = find(&self.spare, b"\r\n\r\n") {
                break at + 4;
            }
            if Instant::now() > deadline {
                bail!("голова ответа не пришла целиком за отведённое время");
            }
            if !self.fill()? {
                // Первые байты — в отчёт: «головы нет» и «пришло не то» иначе
                // выглядят одинаково, а это разные неисправности.
                let preview = String::from_utf8_lossy(&self.spare[..self.spare.len().min(200)])
                    .escape_debug()
                    .to_string();
                bail!(
                    "соединение закрылось, а голова ответа не дошла: пришло {} байт, начало: {preview}",
                    self.spare.len()
                );
            }
        };

        let head = String::from_utf8_lossy(&self.spare[..end]).to_string();
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| anyhow::anyhow!("первая строка ответа не похожа на ответ: {head:?}"))?;
        // У ответа на `HEAD` тела нет никогда, сколько бы ни было объявлено в
        // `Content-Length`, — и это правило клиента, а не сервера: клиент,
        // забывший о нём, ждёт байты, которых не будет, до самого таймаута.
        let head_only = request.starts_with(b"HEAD ");
        let length = if head_only {
            Some(0)
        } else {
            header(&head, "content-length").and_then(|value| value.parse::<u64>().ok())
        };
        let closing = header(&head, "connection")
            .is_some_and(|value| value.eq_ignore_ascii_case("close"));

        // Всё, что прочитано за головой, — это уже начало тела. Дальше оно
        // дочитывается до объявленной длины, а если длины не объявлено — до
        // закрытия соединения.
        let mut body: Vec<u8> = self.spare.split_off(end);
        self.spare.clear();
        match length {
            Some(length) => {
                while (body.len() as u64) < length {
                    if Instant::now() > deadline {
                        bail!("тело оборвалось: {} байт из {length}", body.len());
                    }
                    if !self.fill()? {
                        bail!("соединение закрылось на {} байте из {length}", body.len());
                    }
                    body.append(&mut self.spare);
                }
                // Лишнее — это уже следующий ответ; такого быть не должно.
                if body.len() as u64 > length {
                    let extra = body.split_off(length as usize);
                    self.spare = extra;
                }
            }
            None => {
                if closing {
                    while self.fill()? {
                        body.append(&mut self.spare);
                        if Instant::now() > deadline {
                            bail!("тело идёт дольше отведённого: {} байт", body.len());
                        }
                    }
                }
            }
        }

        Ok(HttpAnswer { status, head, body })
    }

    /// Дочитать что-нибудь в `spare`. `false` — собеседник закрылся.
    fn fill(&mut self) -> Result<bool> {
        use std::io::Read;
        let mut chunk = [0u8; 16 * 1024];
        match self.stream.read(&mut chunk) {
            Ok(0) => Ok(false),
            Ok(read) => {
                self.spare.extend_from_slice(&chunk[..read]);
                Ok(true)
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => Ok(true),
            Err(err) => Err(err).context("чтение ответа оборвалось"),
        }
    }
}

/// Значение поля в голове ответа; регистр имени не важен.
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (field, value) = line.split_once(':')?;
        field.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// Где в байтах лежит образец.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// Метод шага — `GET`, если не сказано иначе.
fn method_of(get: &scenarios::HttpGet) -> &str {
    if get.method.is_empty() { "GET" } else { get.method }
}

/// Собрать запрос шага: либо написанный руками, либо обычный.
fn build_request(get: &scenarios::HttpGet, path: &str) -> Vec<u8> {
    if !get.raw.is_empty() {
        return get.raw.as_bytes().to_vec();
    }
    format!(
        "{} {path} HTTP/1.1\r\nHost: freeos\r\nUser-Agent: freeos-harness/1\r\nConnection: close\r\n\r\n",
        method_of(get)
    )
    .into_bytes()
}

/// Номер первого байта, который приехал не тем, каким уезжал.
fn first_wrong(body: &[u8], pattern: scenarios::Pattern) -> Option<usize> {
    body.iter().enumerate().find_map(|(at, byte)| {
        let want = match pattern {
            scenarios::Pattern::BigFile => crate::package::big_file_byte(at),
            scenarios::Pattern::Modulo => (at % 251) as u8,
        };
        (*byte != want).then_some(at)
    })
}

/// Поднять на хосте веб-сервер, которого будет проксировать гость.
///
/// Три документа, и каждый проверяет свою половину прокси: короткий текст —
/// что запрос дошёл и ответ вернулся; поток в четверть мегабайта — что тело
/// переливается кусками, а не собирается в памяти; ответ кусками — что чужое
/// разбиение мы **не** пропускаем дальше, а отвечаем `502`.
/// Replace `{secret:NAME}` with the host's environment variable
/// `FOSSAI_SECRET_NAME` (see `Step::Type`): secrets never live in scenarios.
fn fill_secrets(text: &str) -> Result<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("{secret:") {
        out.push_str(&rest[..at]);
        let tail = &rest[at + "{secret:".len()..];
        let end = tail.find('}').context("{secret:… without }")?;
        let name = &tail[..end];
        let value = std::env::var(format!("FOSSAI_SECRET_{name}"))
            .with_context(|| format!("set FOSSAI_SECRET_{name} on the host for this scenario"))?;
        out.push_str(&value);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Byte `at` of the files of `/pattern/N` and `/upload`.
fn upload_pattern(at: usize) -> u8 {
    ((at * 31) ^ (at >> 8)) as u8
}

/// The body of a chunked message.
fn unchunk(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(end) = find(rest, b"\r\n") {
        let size = std::str::from_utf8(&rest[..end]).ok().and_then(|t| usize::from_str_radix(t.split(';').next().unwrap_or("").trim(), 16).ok()).unwrap_or(0);
        rest = &rest[end + 2..];
        if size == 0 || rest.len() < size {
            break;
        }
        out.extend_from_slice(&rest[..size]);
        rest = rest.get(size + 2..).unwrap_or(&[]);
    }
    out
}

/// Native programs of FossAi as children of Node (`node native.js CA URL FILE`).
const NATIVE_JS: &str = "const {spawn}=require('child_process');const [,,ca,url,file]=process.argv;\n\
const run=(name,cmd,args,opt)=>new Promise(done=>{const c=spawn(cmd,args,opt||{});let o='',e='';\n\
c.stdout.on('data',d=>o+=d);c.stderr.on('data',d=>e+=d);\n\
c.on('close',code=>{console.log('node-native: '+name+' code '+code+' out '+JSON.stringify(o.slice(0,160))+' err '+JSON.stringify(e.slice(0,120)));done();});});\n\
(async()=>{await run('usage','/bin/fetch',[]);\n\
await run('ls','/bin/ls',['/no-such-23']);\n\
await run('shell','/bin/fetch 2>&1',[],{shell:true});\n\
await run('post','/bin/fetch',['--ca',ca,'--post',file,url]);\n\
console.log('node-native: done');})();\n";

/// The guest's files for `/up.html` (`up.sh PORT`).
const UPLOAD_FILES: &str = "if [ \"$1\" = shortcut ]; then set -- portal entry $HOME/Desktop/chrome-fossaitest-Default.desktop Test-PWA \
/opt/chromium/icon.fimg /opt/chromium/bin/chromium --app=http://10.0.2.2:$2/desk.html; fi\n\
if [ \"$1\" = portal ]; then shift\n\
export LD_LIBRARY_PATH=/opt/chromium/lib DBUS_SESSION_BUS_ADDRESS=unix:path=$HOME/.cache/chromium-run/bus\n\
exec /opt/chromium/libexec/fossai-portal --test \"$@\"; fi\n\
if [ \"$1\" = exit ]; then p=$(< \"$HOME/.config/chromium/Default/Preferences\"); x=${p#*'\"exit_type\":\"'}; echo \"up: exit type ${x%%'\"'*}\"; exit; fi\n\
d=\"$HOME/Отчёты мои\"\n\
mkdir -p \"$d\" \"$HOME/Desktop\"\n\
/bin/fetch http://10.0.2.2:$1/pattern/300123 \"$d/Отчёт драйвера №1.fbr\"\n\
/bin/fetch http://10.0.2.2:$1/pattern/70001 \"$d/Второй отчёт.fbr\"\n\
echo note > \"$d/заметка.txt\"\n\
/bin/fetch http://10.0.2.2:$1/pattern/50021 \"$HOME/Desktop/report.fbr\"\n\
/bin/fetch http://10.0.2.2:$1/pattern/0 - 2>&1 | while read -r l; do echo \"piped: $l\"; done\n\
ls -l \"$d\"\n\
/bin/fetch https://github.com/ - 2>&1 | while read -r l; do echo \"https from bash: $l\"; done\n\
echo up: files ready\n";

/// A dark page shorter than the window, like the tracker's: one button - a
/// hidden `<input type=file accept='.fbr'>` clicked by a script, another one -
/// several files of any kind; files dropped anywhere are sent too.
const UPLOAD_PAGE: &str = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>FossAi upload</title>\
<style>body{margin:0;background:#0d1526;color:#dfe7f5;font:18px sans-serif}main{padding:16px 24px}\
button{font-size:22px;width:300px;height:90px;margin:0 16px 12px 0;background:#1d4ed8;color:#fff;border:0;border-radius:10px}\
.drag{outline:4px solid #38bdf8}</style></head><body><main>\
<button id=one>Загрузить файл</button><button id=many>Несколько файлов</button>\
<input type=file id=f1 accept='.fbr' hidden><input type=file id=f2 multiple hidden><p id=out></p></main><script>\
var out=document.getElementById('out');\
function t(s){console.warn('fossai-up: '+s);out.textContent+=s+' | ';}\
function send(f,how){var x=new XMLHttpRequest();x.open('POST','/upload?'+encodeURIComponent(f.name));\
x.setRequestHeader('Content-Type','application/octet-stream');var last=-1;\
x.upload.onprogress=function(e){if(e.lengthComputable)last=Math.round(100*e.loaded/e.total);};\
x.onerror=function(){t(how+' ERROR '+f.name);};\
x.onload=function(){t(how+' '+f.name+' '+f.size+' '+x.responseText+' progress '+last);};x.send(f);}\
function bind(b,i,how){b=document.getElementById(b);i=document.getElementById(i);b.onclick=function(){i.value='';i.click();};\
i.onchange=function(){t(how+' chosen '+i.files.length);for(var n=0;n<i.files.length;n++)send(i.files[n],how);};\
i.addEventListener('cancel',function(){t(how+' cancelled');});}\
bind('one','f1','one');bind('many','f2','many');\
document.addEventListener('dragover',function(e){e.preventDefault();document.body.className='drag';});\
document.addEventListener('drop',function(e){e.preventDefault();document.body.className='';var f=e.dataTransfer.files;\
t('drop chosen '+f.length);for(var n=0;n<f.length;n++)send(f[n],'drop');});\
t('ready lang '+navigator.language+' accept {ACCEPT} platform '+navigator.platform+' header {PLATFORM}');\
setTimeout(function(){fetch('/ua').then(function(r){return r.text();}).then(function(p){t('site hears platform '+p);});},2500);\
</script></body></html>";

fn start_host_site() -> Result<(HostServer, u16)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .context("не удалось занять порт под веб-сервер хоста")?;
    let port = listener.local_addr()?.port();
    let server = serve(listener, |stream| {
        use std::io::{Read, Write};
        let mut stream = stream;
        stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
        stream.set_write_timeout(Some(Duration::from_secs(60))).ok();

        // Голова запроса читается целиком: сервер, отвечающий на половину
        // запроса, проверял бы терпение гостя, а не прокси.
        let mut head = Vec::new();
        let mut chunk = [0u8; 1024];
        while find(&head, b"\r\n\r\n").is_none() {
            match stream.read(&mut chunk) {
                Ok(0) => return,
                Ok(read) => head.extend_from_slice(&chunk[..read]),
                Err(_) => return,
            }
            if head.len() > 8 * 1024 {
                return;
            }
        }
        let text = String::from_utf8_lossy(&head).to_string();
        let path = text
            .lines()
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .unwrap_or("/")
            .to_string();
        say!("             сайт хоста: GET {path}");

        let answer: Vec<u8> = match path.as_str() {
            "/hello.txt" => {
                let body = "hello from the host\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            // Страница для Chromium (фаза 71h): заголовок меняет скрипт —
            // по выводу `--dump-dom` видно, что JavaScript исполнился.
            "/page.html" => {
                let body = "<!DOCTYPE html><html><head><title>FossAi</title></head><body>\
                    <h1 id=\"title\">Chromium on FossAi</h1>\
                    <script>document.getElementById('title').textContent += ' runs JavaScript';</script>\
                    </body></html>\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            // Chromium media page (27.11, `chromium-media`): emoji buttons with
            // tooltips (`title`), a looping 440 Hz tone (autoplay, else on the
            // first click - the autoplay flag did not fit the 256-character
            // shell line), getUserMedia and the
            // device list. Results go to console.log - with
            // `--enable-logging=stderr` Chromium prints them into the log as
            // `CONSOLE` lines; the title stays fixed for the harness aim.
            "/media.html" => {
                let body = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>FossAi media</title>\
                    <style>body{margin:0;padding:24px;background:#20262e;color:#fff;font-family:sans-serif}\
                    button{font-size:36px;width:300px;height:140px;margin:0 16px 16px 0;background:#3a4452;color:#fff;border:0;border-radius:12px}</style></head>\
                    <body><button id=\"mic\" title=\"Микрофон: подсказка\">🎤 Mic</button><button title=\"Экран\">🖥 Screen</button>\
                    <button title=\"Рука\">✋ Hand</button><p style=\"font-size:28px\">👂 📷 😀 ❤ ⭐ 🔊</p><p id=\"out\"></p><script>\
                    function t(s){console.log('fossai-media: '+s);document.getElementById('out').textContent+=s+' | ';}\
                    var a=new Audio('/tone.wav');a.loop=true;function p(){a.play().then(function(){t('play ok')},function(e){t('play '+e.name)});}\
                    p();document.addEventListener('pointerdown',function(){if(a.paused)p();});\
                    if(!navigator.mediaDevices){t('mic no mediaDevices');}else{\
                    navigator.mediaDevices.getUserMedia({audio:true}).then(function(s){var k=s.getAudioTracks()[0];t('mic ok '+(k?k.label:'?'));},\
                    function(e){t('mic '+e.name+' '+e.message);}).then(function(){return navigator.mediaDevices.enumerateDevices();})\
                    .then(function(d){t('devices '+d.map(function(x){return x.kind+':'+(x.label||'-');}).join(','));});}\
                    </script></body></html>\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            // Screen sharing page (28.11, `chromium-screenshare`):
            // getDisplayMedia on load (`--use-fake-ui-for-media-stream` picks
            // the screen without the picker), the stream in a <video>, frames
            // counted by requestVideoFrameCallback; results in console.log
            // (`fossai-screen: ...` lines with `--enable-logging=stderr`).
            // The pink plate (#ff00c8) is the page's own mark: at frame 60
            // the frame is shrunk to 64x36 on a canvas and its pink share
            // tells whether the stream shows the browser's own screen
            // (`look own-screen`, the monitor Chromium is on) or another one
            // (`look other-screen`, `chromium-screenshare-pick`: monitor 2).
            // What sites see (29.11, `chromium-desktop`): the user agent,
            // navigator.platform, userAgentData and its high entropy values
            // (`fossai-desk: ...` lines through console.log).
            "/desk.html" => {
                let body = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>FossAi desk</title></head>\
                    <body style=\"font:20px sans-serif\"><p id=\"out\"></p><script>\
                    function t(s){console.log('fossai-desk: '+s);document.getElementById('out').textContent+=s+' | ';}\
                    t('ua '+navigator.userAgent);t('platform '+navigator.platform);\
                    var d=navigator.userAgentData;if(!d){t('ch none');}else{t('ch '+d.platform+' mobile '+d.mobile);\
                    d.getHighEntropyValues(['platformVersion','architecture','bitness']).then(function(v){t('high '+v.platform+' '+v.platformVersion+' '+v.architecture+' '+v.bitness);});}\
                    </script></body></html>\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            "/screen.html" => {
                let body = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>FossAi screen</title>\
                    <style>body{margin:0;padding:16px;background:#20262e;color:#fff;font:20px sans-serif}\
                    video{width:640px;height:360px;background:#000;border:3px solid #6cf}\
                    #mark{width:560px;height:120px;background:#ff00c8}</style></head>\
                    <body><p>getDisplayMedia</p><div id=\"mark\"></div><video id=\"v\" autoplay muted playsinline></video><p id=\"out\"></p><script>\
                    function t(s){console.log('fossai-screen: '+s);document.getElementById('out').textContent+=s+' | ';}\
                    var v=document.getElementById('v'),n=0;\
                    if(!navigator.mediaDevices||!navigator.mediaDevices.getDisplayMedia){t('error no getDisplayMedia');}else{\
                    navigator.mediaDevices.getDisplayMedia({video:true}).then(function(s){var k=s.getVideoTracks()[0],st=k.getSettings();\
                    t('ok '+st.width+'x'+st.height+' '+(k.label||'-')+' '+(st.displaySurface||'-'));v.srcObject=s;\
                    function look(){var c=document.createElement('canvas');c.width=64;c.height=36;var g=c.getContext('2d');g.drawImage(v,0,0,64,36);\
                    var d=g.getImageData(0,0,64,36).data,own=0,sum=0;for(var i=0;i<d.length;i+=4){sum+=d[i]+d[i+1]+d[i+2];\
                    if(d[i]>200&&d[i+1]<70&&d[i+2]>150)own++;}var p=Math.round(own*1000/2304)/10;\
                    t('look '+(p>=1.5?'own-screen':'other-screen')+' self='+p+'% mean='+Math.round(sum/6912));}\
                    function f(){n++;if(n==1||(n%30==0&&n<=300))t('frames '+n+' '+v.videoWidth+'x'+v.videoHeight);if(n==60)look();v.requestVideoFrameCallback(f);}\
                    v.requestVideoFrameCallback(f);k.onended=function(){t('ended');};},\
                    function(e){t('error '+e.name+' '+e.message);});}\
                    </script></body></html>\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            // Uploads from a page (23.12, `chromium-upload`, `obsos-upload`):
            // the same XMLHttpRequest with a File as the tracker's page; the
            // server compares what came with the pattern of that length, so
            // "match" means the browser really read and sent the file.
            "/up.html" => {
                let languages = text.lines().find_map(|line| line.split_once(':').filter(|(key, _)| key.eq_ignore_ascii_case("accept-language")).map(|(_, v)| v.trim().to_string())).unwrap_or_default();
                let platform = text.lines().find_map(|line| line.split_once(':').filter(|(key, _)| key.eq_ignore_ascii_case("sec-ch-ua-platform")).map(|(_, v)| v.trim().replace('"', ""))).unwrap_or_default();
                let body = UPLOAD_PAGE.replace("{ACCEPT}", &languages.replace(['<', '\'', '\\'], "")).replace("{PLATFORM}", &platform);
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
            }
            // The guest's files for it: names with Cyrillic and spaces, which
            // the serial line cannot type.
            // The platform a site hears once the page is open (the user agent
            // extension rewrites the header).
            "/ua" => {
                let platform = text.lines().find_map(|line| line.split_once(':').filter(|(key, _)| key.eq_ignore_ascii_case("sec-ch-ua-platform")).map(|(_, v)| v.trim().replace('"', ""))).unwrap_or_default();
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{platform}", platform.len()).into_bytes()
            }
            // `native-output-node`: what an AI agent does with `ddk`.
            "/native.js" => {
                let mut answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n", NATIVE_JS.len()).into_bytes();
                answer.extend_from_slice(NATIVE_JS.as_bytes());
                answer
            }
            "/up.sh" => {
                let mut answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n", UPLOAD_FILES.len()).into_bytes();
                answer.extend_from_slice(UPLOAD_FILES.as_bytes());
                answer
            }
            p if p.starts_with("/pattern/") => {
                let length = p["/pattern/".len()..].parse::<usize>().unwrap_or(0).min(16 << 20);
                let mut answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n").into_bytes();
                answer.extend((0..length).map(upload_pattern));
                answer
            }
            p if p.starts_with("/upload") => {
                let start = find(&head, b"\r\n\r\n").map_or(head.len(), |at| at + 4);
                let length = text
                    .lines()
                    .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                    .unwrap_or(0);
                // Servo sends a file in chunks when it does not say its length.
                let chunked = length == 0 && text.to_ascii_lowercase().contains("transfer-encoding: chunked");
                let mut body = head[start..].to_vec();
                while if chunked { find(&body, b"0\r\n\r\n").is_none() } else { body.len() < length } {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => body.extend_from_slice(&chunk[..read]),
                    }
                }
                if chunked {
                    body = unchunk(&body);
                }
                let same = !body.is_empty() && body.iter().enumerate().all(|(at, byte)| *byte == upload_pattern(at));
                let answer = format!("{} {} bytes", if same { "match" } else { "DIFFERS" }, body.len());
                say!("             сайт хоста: загружен {p}: {answer}");
                format!("HTTP/1.1 201 Created\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{answer}", answer.len()).into_bytes()
            }
            // ddk-e1000 (21.12): the bug tracker's `/api/driver-submit`
            // (`tools/bugtracker/server.py`) on the bench - the file is kept
            // in build/test/ddk-submit and checked at once by the import of
            // xtask (`ddk::check_submission`); the answer says what it found.
            "/bugs/api/driver-submit" => {
                let start = find(&head, b"\r\n\r\n").map_or(head.len(), |at| at + 4);
                let length = text
                    .lines()
                    .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                    .unwrap_or(0)
                    .min(16 << 20);
                let mut body = head[start..].to_vec();
                while body.len() < length {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => body.extend_from_slice(&chunk[..read]),
                    }
                }
                let dir = paths::test_dir().join("ddk-submit");
                let _ = std::fs::create_dir_all(&dir);
                let file = dir.join("last.fbr");
                let _ = std::fs::write(&file, &body);
                let (status, json) = match crate::ddk::check_submission(&body) {
                    Ok(summary) => {
                        say!("             трекер стенда: присланный драйвер принят: {summary}");
                        ("201 Created", format!("{{\"id\":1,\"url\":\"http://10.0.2.2/bugs/driver-submissions/1\",\"import\":\"ok: {}\"}}", summary.replace('"', "'")))
                    }
                    Err(err) => {
                        say!("             трекер стенда: присланный драйвер отвергнут: {err:#}");
                        ("400 Bad Request", format!("{{\"error\":\"{}\"}}", format!("{err:#}").replace('"', "'")))
                    }
                };
                format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{json}", json.len()).into_bytes()
            }
            // Three seconds of 440 Hz, 48 kHz 16-bit stereo, for `media.html`.
            "/tone.wav" => {
                let rate = 48_000u32;
                let frames = rate * 3;
                let mut pcm = Vec::with_capacity(frames as usize * 4);
                for i in 0..frames {
                    let v = ((i as f64 * 440.0 * std::f64::consts::TAU / f64::from(rate)).sin() * 12_000.0) as i16;
                    pcm.extend_from_slice(&v.to_le_bytes());
                    pcm.extend_from_slice(&v.to_le_bytes());
                }
                let mut wav = Vec::with_capacity(44 + pcm.len());
                wav.extend_from_slice(b"RIFF");
                wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
                wav.extend_from_slice(b"WAVEfmt ");
                wav.extend_from_slice(&16u32.to_le_bytes());
                wav.extend_from_slice(&1u16.to_le_bytes());
                wav.extend_from_slice(&2u16.to_le_bytes());
                wav.extend_from_slice(&rate.to_le_bytes());
                wav.extend_from_slice(&(rate * 4).to_le_bytes());
                wav.extend_from_slice(&4u16.to_le_bytes());
                wav.extend_from_slice(&16u16.to_le_bytes());
                wav.extend_from_slice(b"data");
                wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
                wav.extend_from_slice(&pcm);
                let mut answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: audio/wav\r\nConnection: close\r\n\r\n",
                    wav.len()
                )
                .into_bytes();
                answer.extend_from_slice(&wav);
                answer
            }
            // Страница для NetSurf (начато 03.11): без скриптов, зато со
            // стилями, которые видно на снимке, — цветной заголовок, рамка,
            // таблица и ссылка. Не тот же `page.html`: тот проверяет
            // JavaScript, которого у NetSurf нет.
            "/netsurf.html" => {
                let body = "<!DOCTYPE html><html><head><title>NetSurf on FossAi</title>\
                    <style>body{background:#f4f1e8;font-family:sans-serif;margin:24px}\
                    h1{color:#fff;background:#2b5797;padding:12px}\
                    .box{border:4px solid #c0392b;padding:8px;width:60%}\
                    td{border:1px solid #444;padding:4px 12px}th{background:#f1c40f}</style></head>\
                    <body><h1>NetSurf on FossAi</h1>\
                    <p class=\"box\">This page came over <b>HTTP</b> from the host and was laid out by NetSurf.</p>\
                    <table><tr><th>engine</th><th>fetch</th></tr><tr><td>NetSurf 3.11</td><td>libcurl + mbedTLS</td></tr></table>\
                    <p><a href=\"/hello.txt\">a link to hello.txt</a></p></body></html>\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            // OBSOS local storage (26.11, `obsos-storage`): a visit counter in
            // localStorage, reported as a console warning — OBSOS copies those
            // into the kernel log ("app log"). `#reset` starts from zero.
            "/storage.html" => {
                let body = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>OBSOS storage</title>\
                    <style>body{font-family:sans-serif;margin:32px;background:#eef6ee}h1{font-size:40px}</style></head>\
                    <body><h1 id=\"n\">?</h1><script>\
                    if(location.hash=='#reset')localStorage.removeItem('obsos-visits');\
                    var n=(parseInt(localStorage.getItem('obsos-visits')||'0',10)||0)+1;\
                    localStorage.setItem('obsos-visits',String(n));\
                    document.getElementById('n').textContent='localStorage visit '+n;\
                    console.warn('obsos-storage: visit '+n);\
                    </script></body></html>\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            // OBSOS WebGL/WebRTC (26.11, `obsos-webgl`): what the page gets on
            // FossAi. WebGL needs a GPU connection (surfman) Servo does not have
            // under swgl, so the honest answer is getContext() == null; WebRTC
            // needs GStreamer, which the FossAi build does not have. A 2D canvas
            // shows the page itself runs.
            "/webgl.html" => {
                let body = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>OBSOS WebGL</title>\
                    <style>body{font-family:sans-serif;margin:32px;background:#eef2fb}h1{font-size:32px}p{font-size:20px}</style></head>\
                    <body><h1>WebGL / WebRTC</h1><p id=\"r\">?</p><canvas id=\"c\" width=\"240\" height=\"80\"></canvas><script>\
                    var err='',gl=null,gl2=null;\
                    try{gl=document.createElement('canvas').getContext('webgl')}catch(e){err+=' webgl:'+e}\
                    try{gl2=document.createElement('canvas').getContext('webgl2')}catch(e){err+=' webgl2:'+e}\
                    var rtc=typeof window.RTCPeerConnection;\
                    var gum=!!(navigator.mediaDevices&&navigator.mediaDevices.getUserMedia);\
                    var x=document.getElementById('c').getContext('2d');\
                    x.fillStyle='#2b5797';x.fillRect(0,0,240,80);x.fillStyle='#fff';x.font='24px sans-serif';x.fillText('2D canvas ok',20,50);\
                    var s='webgl='+(gl?'yes':'no')+' webgl2='+(gl2?'yes':'no')+' rtc='+rtc+' getUserMedia='+gum+err;\
                    document.getElementById('r').textContent=s;\
                    console.warn('obsos-webgl: '+s);\
                    </script></body></html>\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            // OBSOS calls (28.11, `obsos-webrtc`, OBSOS branch feat/freeos-webrtc):
            // two RTCPeerConnection on one page - microphone (the test tone of
            // `--env OBSOS_MEDIA_TEST_TONE`) both ways, the screen
            // (getDisplayMedia) A -> B into a <video>, a data channel ping/pong.
            // Progress goes to console.warn (OBSOS copies it into the kernel log),
            // `#relay` adds iceTransportPolicy 'relay' with the TURN server from
            // the query (`turn=host:port&u=..&p=..`).
            "/webrtc.html" => {
                let body = r##"<!DOCTYPE html><html><head><meta charset="utf-8"><title>OBSOS WebRTC</title>
<style>body{font-family:sans-serif;margin:16px;background:#eef2fb}video{width:480px;height:270px;background:#222}#r{font-size:22px}</style></head>
<body><h2>OBSOS: звонок на одной странице</h2><p id="r">...</p><video id="v" autoplay muted></video><audio id="a" autoplay></audio><script>
var st={dcAB:false,dcBA:false,trackA:[],trackB:[],video:"",err:""};
function w(s){console.warn("obsos-webrtc: "+s);}
function ok(){return st.dcAB&&st.dcBA&&st.trackA.indexOf("audio")>=0&&st.trackB.indexOf("audio")>=0&&st.trackB.indexOf("video")>=0&&st.video!="";}
function rep(){document.getElementById("r").textContent=(ok()?"WEBRTC OK ":"WEBRTC ... ")+JSON.stringify(st);}
var q=new URLSearchParams(location.search),cfg={iceServers:[]};
if(location.hash=="#relay"){cfg.iceServers=[{urls:"turn:"+q.get("turn"),username:q.get("u"),credential:q.get("p")}];cfg.iceTransportPolicy="relay";}
async function run(){try{
var A=new RTCPeerConnection(cfg),B=new RTCPeerConnection(cfg);
A.onicecandidate=function(e){if(e.candidate){w("A cand "+e.candidate.candidate.split(" ")[7]);B.addIceCandidate(e.candidate);}};
B.onicecandidate=function(e){if(e.candidate){A.addIceCandidate(e.candidate);}};
A.oniceconnectionstatechange=function(){w("A ice "+A.iceConnectionState);};
A.ontrack=function(e){st.trackA.push(e.track.kind);rep();};
B.ontrack=function(e){st.trackB.push(e.track.kind);w("B track "+e.track.kind);var m=new MediaStream([e.track]);
if(e.track.kind=="video"){var v=document.getElementById("v");v.srcObject=m;v.onloadedmetadata=function(){st.video=v.videoWidth+"x"+v.videoHeight;w("video "+st.video);rep();};}
else{var a=document.getElementById("a");a.srcObject=m;a.play().catch(function(x){w("audio play "+x);});}rep();};
var dc=A.createDataChannel("test");dc.onopen=function(){w("dc open");dc.send("ping");};
dc.onmessage=function(e){if(e.data=="pong"){st.dcBA=true;w("dc pong");rep();}};
B.ondatachannel=function(e){var c=e.channel;c.onmessage=function(x){if(x.data=="ping"){st.dcAB=true;c.send("pong");rep();}};};
var mic=await navigator.mediaDevices.getUserMedia({audio:true});A.addStream(mic);
var scr=await navigator.mediaDevices.getDisplayMedia({video:true});w("screen "+scr.getVideoTracks().length);A.addTrack(scr.getVideoTracks()[0],scr);
var mic2=await navigator.mediaDevices.getUserMedia({audio:true});B.addStream(mic2);
var o=await A.createOffer();await A.setLocalDescription(o);await B.setRemoteDescription(o);
var an=await B.createAnswer();await B.setLocalDescription(an);await A.setRemoteDescription(an);w("negotiated");
}catch(x){st.err=String(x);w("ERROR "+x);}rep();
var n=0,t=setInterval(function(){n++;if(ok()){clearInterval(t);w("RESULT OK "+JSON.stringify(st));}else if(n>=90){clearInterval(t);w("RESULT FAIL "+JSON.stringify(st));}},1000);}
run();
</script></body></html>
"##;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            "/stream.bin" => {
                let length = scenarios::SITE_STREAM_BYTES;
                let mut answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n"
                )
                .into_bytes();
                answer.extend((0..scenarios::SITE_STREAM_BYTES).map(|at| (at % 251) as u8));
                answer
            }
            // Загрузки OBSOS (20.11): страница со ссылками, файл, который
            // сервер велит сохранить (`Content-Disposition: attachment` при
            // типе text/plain — Servo показал бы его страницей), и образ
            // больше гигабайта без расширения в адресе — их узнаёт проверка
            // ссылки браузера по заголовкам. Тела детерминированные, их
            // SHA-256 записаны в сценарии `obsos-downloads`.
            "/dl/" => {
                let body = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Загрузки OBSOS</title>\
                    <style>body{font-family:sans-serif;margin:32px;background:#f4f6fb}a{display:block;margin:14px 0;font-size:20px}</style></head>\
                    <body><h1>Загрузки OBSOS</h1><a id=\"report\" href=\"/dl/report\">Отчёт (Content-Disposition: attachment)</a>\
                    <a id=\"big\" href=\"/dl/fossai-live\">Образ 1,1 ГиБ (application/octet-stream)</a>\
                    <a href=\"/hello.txt\">Текстовая страница</a></body></html>\n";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
            "/dl/report" => {
                let body: String = (0..2000).map(|n| format!("Отчёт FossAi, строка {n}\n")).collect();
                let mut answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain; charset=utf-8\r\n\
                     Content-Disposition: attachment; filename=\"report.txt\"; filename*=UTF-8''%D0%9E%D1%82%D1%87%D1%91%D1%82%202026.txt\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                answer.extend_from_slice(body.as_bytes());
                answer
            }
            "/dl/fossai-live" => {
                // Гигабайт с лишним — потоком и в своём потоке: остальные
                // запросы гостя (страницы, значок) не ждут конца образа.
                std::thread::spawn(move || {
                    let total = scenarios::SITE_DOWNLOAD_BYTES;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n"
                    );
                    if stream.write_all(head.as_bytes()).is_err() {
                        return;
                    }
                    let pattern: Vec<u8> = (0..251u32).map(|b| b as u8).collect();
                    let block: Vec<u8> = pattern.iter().copied().cycle().take(1024 * 1024 + 251).collect();
                    let mut sent = 0u64;
                    while sent < total {
                        let offset = (sent % 251) as usize;
                        let n = (total - sent).min(1024 * 1024) as usize;
                        if stream.write_all(&block[offset..offset + n]).is_err() {
                            say!("             сайт хоста: образ оборван на {sent} байт");
                            return;
                        }
                        sent += n as u64;
                    }
                    say!("             сайт хоста: образ отдан, {sent} байт");
                });
                return;
            }
            // A file the scenario prepared on the host (25.11, `proton-cef`:
            // Roman's CEF build of Rupor, a tar of F:\cef-test) —
            // `build/test/host-files/NAME`, plain names only; streamed in its
            // own thread like the image above.
            p if p.starts_with("/host-file/") => {
                let name = &p["/host-file/".len()..];
                let path = Path::new("build/test/host-files").join(name);
                let file = (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) && !name.starts_with('.'))
                    .then(|| std::fs::File::open(&path).ok())
                    .flatten();
                match file {
                    Some(mut file) => {
                        std::thread::spawn(move || {
                            let total = file.metadata().map(|m| m.len()).unwrap_or(0);
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n"
                            );
                            if stream.write_all(head.as_bytes()).is_err() {
                                return;
                            }
                            match std::io::copy(&mut file, &mut stream) {
                                Ok(sent) => say!("             сайт хоста: {} отдан, {sent} байт", path.display()),
                                Err(err) => say!("             сайт хоста: {} оборван: {err}", path.display()),
                            }
                            stream.shutdown(std::net::Shutdown::Both).ok();
                        });
                        return;
                    }
                    None => {
                        let body = "no such host file\n";
                        format!(
                            "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .into_bytes()
                    }
                }
            }
            "/chunked.txt" => {
                // Ответ кусками. Наш прокси обязан отказаться его передавать:
                // границу такого сообщения считают по-разному, и передать
                // дальше чужой счёт — значит однажды разойтись с клиентом.
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
                    .to_vec()
            }
            _ => {
                let body = "not here\n";
                format!(
                    "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
        };

        if stream.write_all(&answer).is_err() {
            return;
        }
        stream.flush().ok();
        // Закрытие — часть ответа: мы обещали `Connection: close`, и гость
        // ждёт `FIN`, чтобы считать разговор законченным.
        stream.shutdown(std::net::Shutdown::Both).ok();
    })?;
    say!("стенд: веб-сервер хоста слушает {port}");
    Ok((server, port))
}

/// Поднять на хосте эхо-сервер, к которому будет подключаться гость.
///
/// Возвращает сервер, живущий столько же, сколько сценарий (см. [`HostServer`]).
///
/// Номер порта возвращается вторым: его выбирает ядро ОС, и узнать его можно
/// только после того, как сокет занят. В команду гостю он попадает подстановкой
/// `{echo}` — этим и снята прежняя необходимость держать здесь константу,
/// которую нельзя было занять дважды.
fn start_host_echo() -> Result<(HostServer, u16)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .context("не удалось занять порт под эхо-сервер хоста")?;
    let port = listener.local_addr()?.port();
    let server = serve(listener, |stream| {
        use std::io::{Read, Write};
        {
            let mut stream = stream;
            stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
            let mut buffer = [0u8; 4096];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if stream.write_all(&buffer[..read]).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            // Гость дочитывает эхо и ждёт нашего `FIN`: без него он просидит до
            // своего таймаута, и сценарий увидит «ответ не пришёл» там, где
            // ответ пришёл весь.
            stream.shutdown(std::net::Shutdown::Both).ok();
        }
    })?;
    say!("стенд: эхо-сервер хоста слушает {port}");
    Ok((server, port))
}

/// Отправить гостю байты по проброшенному порту и собрать ответ.
///
/// Клиент здесь — обычный `TcpStream` стандартной библиотеки, и это главное:
/// протокол на той стороне разговаривает не сам с собой. Отправка и приём
/// разведены по двум потокам не ради скорости, а ради тупика, который иначе
/// неизбежен: эхо-сервер отвечает по ходу, и отправитель, не читающий ответ,
/// упирается в переполненное окно ровно тогда, когда получатель ждёт, пока он
/// закончит отправлять.
fn tcp_echo(port: u16, payload: &[u8], timeout_ms: u64) -> Result<Vec<u8>> {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let deadline = Duration::from_millis(timeout_ms);
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, deadline)
        .with_context(|| format!("не удалось подключиться к 127.0.0.1:{port}"))?;
    stream.set_read_timeout(Some(deadline))?;
    stream.set_write_timeout(Some(deadline))?;
    // Отключаем алгоритм Нейгла: он придерживает мелкие отправки, а мы меряем
    // не пропускную способность, а то, что байты дошли.
    stream.set_nodelay(true).ok();

    let mut writer = stream.try_clone().context("не удалось раздвоить сокет")?;
    let outgoing = payload.to_vec();
    let sender = std::thread::spawn(move || -> std::io::Result<()> {
        writer.write_all(&outgoing)?;
        writer.flush()?;
        // Половина закрывается сразу после отправки: так гость узнаёт, что
        // продолжения не будет, и отвечает своим `FIN`. Без этого приём ниже
        // ждал бы до таймаута даже при исправном обмене.
        //
        // Ошибка здесь **игнорируется**, и это не небрежность: гость успевает
        // ответить эхом и закрыться раньше, чем мы дойдём до этой строки, и
        // тогда Windows отвечает `WSAENOTCONN` на закрытие уже закрытого
        // соединения. Успешность обмена проверяется сравнением байт ниже, а не
        // тем, кто первым положил трубку.
        let _ = writer.shutdown(std::net::Shutdown::Write);
        Ok(())
    });

    let mut echoed = Vec::with_capacity(payload.len());
    let mut chunk = [0u8; 4096];
    while echoed.len() < payload.len() {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => echoed.extend_from_slice(&chunk[..read]),
            Err(err) => {
                sender.join().ok();
                return Err(err).context("чтение эха оборвалось");
            }
        }
    }

    match sender.join() {
        Ok(Ok(())) => {}
        Ok(Err(err)) => return Err(err).context("отправка оборвалась"),
        Err(_) => bail!("поток отправки упал"),
    }
    Ok(echoed)
}

/// Переместить указатель из точки в точку.
///
/// Два пути, и это не выбор между удобным и неудобным. Мышь **нельзя** поставить
/// в точку: у неё нет координат, есть только приращения, и стенд везёт курсор
/// так же, как это делает рука. Планшет, наоборот, нельзя сдвинуть: приращение,
/// посланное машине, у которой из указателей один планшет, не доходит ни до
/// кого — гипервизор доставляет относительные события только тем устройствам,
/// которые объявили, что понимают их.
/// One action of the person at the guest during an RDP session (12.12,
/// [`scenarios::RdpRun::guest_input`]): `key NAME` (QEMU names), `type
/// TEXT`, `move DX DY`, `click`, `shot NAME` (the guest's own screen; the
/// PNG is returned).
fn guest_action(hmp: &mut monitor::Monitor, action: &str, prefix: &str) -> Result<Option<std::path::PathBuf>> {
    let (verb, rest) = action.split_once(' ').unwrap_or((action, ""));
    match verb {
        "key" => {
            hmp.sendkey(rest)?;
            std::thread::sleep(KEY_DELAY);
        }
        "type" => {
            for name in keys::spell(rest)? {
                hmp.sendkey(&name)?;
                std::thread::sleep(KEY_DELAY);
            }
        }
        "move" => {
            let mut parts = rest.split_whitespace().map(str::parse::<i32>);
            let (Some(Ok(dx)), Some(Ok(dy))) = (parts.next(), parts.next()) else {
                bail!("move: {rest:?}");
            };
            hmp.mouse_move(dx, dy)?;
            std::thread::sleep(KEY_DELAY);
        }
        "click" => {
            hmp.mouse_button(1)?;
            std::thread::sleep(POINTER_DELAY);
            hmp.mouse_button(0)?;
            std::thread::sleep(KEY_DELAY);
        }
        "shot" => {
            let ppm = paths::test_dir().join(format!("{prefix}-{rest}.ppm"));
            let png = paths::shot_png(&ppm);
            hmp.screendump(&ppm)?;
            shot::ppm_to_png(&ppm, &png)?;
            return Ok(Some(png));
        }
        _ => bail!("неизвестное действие гостя {action:?}"),
    }
    Ok(None)
}

fn move_pointer(
    qmp: Option<&mut qmp::Qmp>,
    hmp: &mut monitor::Monitor,
    from: (i32, i32),
    to: (i32, i32),
    width: i32,
    height: i32,
) -> Result<()> {
    if let Some(qmp) = qmp {
        return qmp.move_to(to.0, to.1, width, height);
    }
    // Движение разбивается на шаги: отчёт boot-протокола несёт знаковый байт на
    // ось, и приращение больше 127 точек за раз либо обрежется, либо
    // переполнится в обратную сторону. Крупный скачок курсора при этом и в жизни
    // не встречается — мышь шлёт отчёт каждые несколько миллисекунд.
    for (step_x, step_y) in split_move(to.0 - from.0, to.1 - from.1) {
        hmp.mouse_move(step_x, step_y)?;
        std::thread::sleep(POINTER_DELAY);
    }
    Ok(())
}

/// Нажать или отпустить левую кнопку.
///
/// Кнопки планшет как раз понимает и через HMP, но путь всё равно один: события
/// одного устройства обязаны идти одним потоком, иначе щелчок обгоняет
/// перемещение, которое его вызвало.
fn press_button(qmp: Option<&mut qmp::Qmp>, hmp: &mut monitor::Monitor, down: bool) -> Result<()> {
    match qmp {
        Some(qmp) => qmp.button(qmp::BUTTON_LEFT, down),
        None => hmp.mouse_button(if down { 1 } else { 0 }),
    }
}

/// Правая кнопка — тем же путём, что и левая.
///
/// Отдельная функция, а не флаг у [`press_button`]: у HMP правая кнопка это
/// другая маска, и перепутать их значит проверять контекстное меню щелчком,
/// который его не открывает.
fn press_right(qmp: Option<&mut qmp::Qmp>, hmp: &mut monitor::Monitor, down: bool) -> Result<()> {
    match qmp {
        Some(qmp) => qmp.button(qmp::BUTTON_RIGHT, down),
        None => hmp.mouse_button(if down { 2 } else { 0 }),
    }
}

/// Средняя кнопка (20.11) — тем же путём; у HMP её маска 4.
fn press_middle(qmp: Option<&mut qmp::Qmp>, hmp: &mut monitor::Monitor, down: bool) -> Result<()> {
    match qmp {
        Some(qmp) => qmp.button(qmp::BUTTON_MIDDLE, down),
        None => hmp.mouse_button(if down { 4 } else { 0 }),
    }
}

/// Размер диска, который стенд подсовывает установщику.
///
/// Три гигабайта: с фазы 32 разделов четыре — ESP на полгигабайта и три равные
/// доли под два корневых слота и состояние. На гигабайтном диске слоты вышли бы
/// по полторы сотни мегабайт, то есть меньше образа системы, который в них
/// предстоит записать.
///
/// Двух гигабайт (слот 511 МиБ) хватало до фазы 60b: с тех пор обновление везёт
/// Mono, пакет вырос с 89 до 173 МиБ, и три пакета для `rollback` и `update`
/// (хороший, неисправный, с чужой подписью) в `/media` слота A вместе с
/// системой не помещались. Третий обрывался на середине записи, а `update`
/// получал недописанный файл и ждал отказа по подписи, которого не будет:
/// система честно отвечала «файл не читается» (полный прогон 28.09).
///
/// Файл разрежённый (`image::prepare_target`, на Windows — с флагом NTFS), и
/// лишний гигабайт ничего не стоит ни на диске, ни во времени прогона. Без
/// флага стоил: `install4k` не дожидался ответа NVMe (полный прогон 15.10).
///
/// Четыре гигабайта — с 24.10: пакет обновления вырос до 175 МБ (Wayland и
/// прочее ядро фаз 71), и три пакета снова не помещались рядом с системой и
/// играми на носителе (полный прогон 24.10).
///
/// Шесть — с 07.11: `/media` слота A несёт пакеты с носителя (`wine-11` 316 МБ,
/// `linuxweb` 350 МБ, `llama` 55 МБ…), и корень в треть четырёх гигабайт
/// (≈1,2 ГБ) кончился на программе в 600 КБ (`rstd`, `install`: «the
/// filesystem has no free blocks left»).
///
/// Шестнадцать — с 17.12: с 14.12 пакеты лежат на разделе состояния (на
/// шести гигабайтах ≈2,4 ГБ), а полный комплект носителя CI (test-deps:
/// Proton 1,3 ГБ, OBS, TMNF, VLC, Node) — 4,6 ГБ. Установщик честно гасил
/// «Далее» на странице компонентов («packages do not fit the state
/// partition»), и `install`, `iso-install`, `iso-installer-cd`,
/// `iso-installer-big`, `install4k` не дожидались «[setup] shown ready»
/// (облачный прогон 50069621773). На ПК тяжёлых пакетов не было — 1,1 ГБ
/// помещался.
const TARGET_DISK_MIB: u64 = 16384;

/// Размер целевого диска: [`TARGET_DISK_MIB`] или `FOSSAI_TARGET_MIB` из
/// окружения. Нужно Rider (`crate::rider`): 4,5 ГБ в `/opt` не помещаются в
/// треть четырёх гигабайт, которую установщик отдаёт разделу состояния, — его
/// цепочку запускают с `FOSSAI_TARGET_MIB=24576` (`install`, затем `rider`).
fn target_disk_mib() -> u64 {
    std::env::var("FOSSAI_TARGET_MIB")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .filter(|mib| *mib >= TARGET_DISK_MIB)
        .unwrap_or(TARGET_DISK_MIB)
}

/// Диск, на который ставил установщик.
fn prepare_installed_disk(arch: Arch, release: bool) -> Result<PathBuf> {
    let disk = paths::target_disk(arch, release);
    if !disk.is_file() {
        bail!(
            "нет диска, на который ставил установщик: {}\n\
             Сценарии 'installed', 'write', 'persist' и 'ahci' идут после 'install' \
             и опираются на его результат.",
            disk.display()
        );
    }
    Ok(disk)
}

/// `FOSSAI_OLD_ISO=<файл>` (23.12): ISO прошлого выпуска - `iso-install` ставит
/// с него, а сценарии обновления берут из него настоящие старые пакеты. Так
/// проверяется переход, который делает машина пользователя: его начинает
/// `sysupdate` прошлого выпуска.
fn old_iso() -> Option<PathBuf> {
    std::env::var_os("FOSSAI_OLD_ISO").filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// Пакет, который уже стоит: файлы в `/opt/<имя>` и запись реестра (она и есть
/// манифест).
fn preinstall(fs: &mut crate::statefs::StateVolume, name: &str, bytes: &[u8]) -> Result<()> {
    let header = fpk::Header::parse(bytes).map_err(|err| anyhow::anyhow!("{name}: {err:?}"))?;
    let start = header.manifest_offset() as usize;
    let manifest = fpk::Manifest::parse(&header, &bytes[start..start + header.manifest_len as usize]).map_err(|err| anyhow::anyhow!("{name}: {err:?}"))?;
    let mut put = |path: String, data: &[u8], mode: u16| -> Result<()> {
        fs.remove_path(&path)?;
        fs.write_file_path(&path, data, mode, 0, 0)?;
        Ok(())
    };
    let mut at = header.payload_offset() as usize;
    for entry in manifest.files() {
        let entry = entry.map_err(|err| anyhow::anyhow!("{name}: {err:?}"))?;
        let size = entry.size as usize;
        put(format!("opt/{name}/{}", entry.path), &bytes[at..at + size], entry.mode)?;
        at += size;
    }
    put(format!("var/lib/pkg/{name}.pkg"), manifest.text().as_bytes(), 0o644)
}

/// Собрать репозиторий для стенда: годный и, подкаталогом, с чужой подписью.
///
/// Версия — [`NET_UPDATE_VERSION`], и она **выше** той, что несёт обновление в
/// `/media`. Иначе сценарий зависел бы от того, шёл ли перед ним `update`:
/// после него система работает под `0.2`, и предложенная `0.2` была бы отвергнута
/// запретом отката — то есть проверка сети утонула бы в проверке версий.
fn prepare_repo(built: &build::Built, scenario: &str) -> Result<()> {
    let (arch, release) = (built.arch, built.release);
    // 21.12: `ddk-rust*` and `ddk-settings` - Rust for drivers too.
    let ddk = scenario.starts_with("ddk-");
    let ddk_rust = scenario.starts_with("ddk-rust") || scenario == "ddk-settings";
    let wl = scenario == "broadcom-wl";
    let dir = paths::test_repo_dir(arch, release);
    // packages-autorefresh (23.12): the system is this release already, only
    // its packages are old.
    let packages_only = matches!(scenario, "packages-autorefresh" | "package-in-use");
    crate::repo::build(&[built], if packages_only { "0.9" } else { NET_UPDATE_VERSION }, &dir)?;
    // Репозиторий с чужой подписью лежит **внутри** годного, подкаталогом:
    // сервер раздаёт дерево, и второй каталог рядом означал бы второй адрес в
    // настройках. Путь короткий (`/x/`) намеренно — он уезжает в гостя строкой
    // по серийной линии, а длинная строка на aarch64 теряет хвост.
    if !packages_only {
        crate::repo::build_untrusted(&dir, NET_UPDATE_VERSION, arch, &dir.join("x"))?;
    }
    // Сетевые компоненты (21.12): пробный `demo` вместо Proton
    // (`components-online`, `components-nonet`).
    // 21.12: `ddk-*` - the DDK of this build as a component too.
    let ddk_rust = if ddk_rust { Some(crate::ddk_rust::build_cached(arch)?) } else { None };
    let ddk = if ddk { Some(crate::ddk_rust::stand_ddk(arch, release)?) } else { None };
    // 21.12, `broadcom-wl`: the non-free component, and Broadcom's tarball
    // (fetched here from Broadcom, checked) under `fetch/` - the guest's
    // `mirror=`; it never goes into a release.
    let wl = if wl { Some(crate::broadcom_wl::package(arch, release)?) } else { None };
    crate::components::build_stand(arch, &dir, ddk.as_deref(), ddk_rust.as_deref(), wl.as_deref())?;
    // 23.12: the release `tools` (`tools/` of the mirror). `components-tools`:
    // a newer demo there than next to the index; `update-packages`: what the
    // release has for the programs of the machine it updates.
    let tools = match scenario {
        "components-tools" => vec![("demo", "Пробный компонент", crate::components::demo_package("1.1", " of the release tools"))],
        "update-packages" | "update-from-release" | "packages-autorefresh" => {
            let obsos = crate::package::servo_live(arch)?.context("нет build/linux/servo-browser-x86_64")?;
            let wordcraft = crate::craft::packages(arch)?.into_iter().find(|(file, _)| file.starts_with("wordcraft-")).context("нет собранного WordCraft")?.1;
            vec![
                ("demo", "Пробный компонент", crate::components::demo_package("1.0", " of the new release")),
                ("obsos", "OBSOS", obsos),
                ("wordcraft", "WordCraft", wordcraft),
            ]
        }
        "craft-update" | "package-in-use" => {
            let mut tools = Vec::new();
            if scenario == "package-in-use" {
                let hold = crate::cbuild::build_linux_static("pkghold")?;
                tools.push(("lxhold", "Пробная программа Linux", crate::components::hold_package("lxhold", "2.0", &hold, 0)));
            }
            let app = crate::craft::apps()?.into_iter().find(|app| app.name == "wordcraft").context("versions.toml: нет wordcraft")?;
            let (_, bytes) = crate::craft::package(&app, arch)?.context("craft-update: WordCraft не собран (cargo xtask craft --app wordcraft)")?;
            tools.push(("wordcraft", "WordCraft", bytes));
            tools
        }
        _ => Vec::new(),
    };
    crate::components::build_stand_tools(arch, &dir, &tools)?;
    if wl.is_some() {
        let tarball = crate::broadcom_wl::stand_tarball()?;
        let fetch = dir.join("fetch");
        std::fs::create_dir_all(&fetch).with_context(|| format!("не удалось создать {}", fetch.display()))?;
        std::fs::copy(&tarball, fetch.join(crate::broadcom_wl::TARBALL)).context("архив Broadcom на стенд")?;
    } else {
        let _ = std::fs::remove_dir_all(dir.join("fetch"));
    }

    // Файл под проверку объёмной загрузки. Полмегабайта, а не образ системы: по
    // TLS в отладочной сборке под эмуляцией семьдесят семь мегабайт означали бы
    // сценарий на полдня, а доказать надо другое — что через рукопожатие
    // проходит не одна запись, а сотни: со сменой счётчика записей и с
    // границами записей, которые не совпадают ни с границами кусков TCP, ни с
    // границами чтений программы.
    //
    // Содержимое считаемое, а не случайное: сценарий сверяет длину, и файл,
    // меняющийся от прогона к прогону, не дал бы ничего.
    let blob: Vec<u8> = (0..BLOB_SIZE).map(|index| (index % 251) as u8).collect();
    let path = dir.join("blob");
    std::fs::write(&path, &blob)
        .with_context(|| format!("не удалось записать {}", path.display()))?;
    Ok(())
}

/// Размер файла, который сценарий качает по HTTPS.
pub const BLOB_SIZE: usize = 512 * 1024;

/// Версия, которую предлагает сервер обновлений стенда.
///
/// Заведомо новее и установленной (`0.9.<сборка>`), и той, что лежит в `/media`
/// (`package::UPDATE_VERSION`, `0.10`): сценарии, меняющие слот, идут друг за
/// другом, и обновление обязано быть новее в любом порядке. `0.11` новее `0.10`:
/// версии сравниваются почисленно (`osupdate::newer`).
pub const NET_UPDATE_VERSION: &str = "0.11";

/// Положить гостю `/etc/update.cfg` с адресом сервера стенда.
///
/// Гость видит хост как `10.0.2.2` — так устроена пользовательская сеть QEMU.
/// Файл пишется на раздел состояния, то есть оказывается **правкой человека**, и
/// это часть проверки: в образе лежит эталон с другим адресом, и взять систему
/// обязана правку.
fn place_update_config(disk_path: &std::path::Path, ports: HostPorts) -> Result<()> {
    let text = format!(
        "# Written by the harness: the update servers live on the host.\n\
         #\n\
         # Three of them, and the order is the point. The first is plain HTTP --\n\
         # what a machine updates over today. The second is HTTPS with a\n\
         # certificate from a root this guest has never heard of, and it has to\n\
         # be refused. The third is HTTPS with the root in /etc/ca.pem.\n\
         server=10.0.2.2\n\
         port={}\n\
         path=/\n\
         server=https://10.0.2.2:{}/\n\
         server=https://10.0.2.2:{}/\n",
        ports.repo, ports.stranger, ports.tls
    );

    let mut fs = crate::statefs::StateVolume::open(disk_path)?;
    match fs.write_file_path("etc/update.cfg", text.as_bytes(), 0o644, 0, 0)? {
        Some(_) => say!("стенд: гостю положен /etc/update.cfg на 10.0.2.2:{}", ports.repo),
        // Уже лежит с прошлого прогона, и содержимое то же самое: адрес и порт
        // здесь постоянные.
        None => say!("стенд: /etc/update.cfg у гостя уже лежит"),
    }

    // Корень, которому гость будет доверять. Кладётся правкой человека, в
    // `/etc`, а не в образ: корень стенда выписан на машине разработчика, и в
    // выпущенном ISO ему делать нечего — ровно то же рассуждение, что у ключа
    // SSH (см. заголовок `sshkeys`).
    let ca = tlskeys::trusted()?.root_pem;
    match fs.write_file_path("etc/ca.pem", ca.as_bytes(), 0o644, 0, 0)? {
        Some(_) => say!("стенд: гостю положен /etc/ca.pem с корнем стенда"),
        None => say!("стенд: /etc/ca.pem у гостя уже лежит"),
    }
    fs.finish()
}

/// `/etc/components.cfg` сценария `broadcom-wl` (21.12): `mirror=` - сервер
/// стенда с архивом Broadcom (`prepare_repo`, каталог `fetch/`); `want=` и
/// `accept=` гость пишет сам (`ui components accept`, окно UAC).
fn place_components_mirror(disk_path: &std::path::Path, ports: HostPorts) -> Result<()> {
    let text = format!(
        "# Written by the harness: Broadcom's tarball of the non-free component\n\
         # broadcom-wl is served by the host first.\n\
         mirror=http://10.0.2.2:{}/fetch/\n",
        ports.repo
    );
    let mut fs = crate::statefs::StateVolume::open(disk_path)?;
    // A run before (components-online) left its own file: this one instead.
    fs.remove_path("etc/components.cfg")?;
    match fs.write_file_path("etc/components.cfg", text.as_bytes(), 0o644, 0, 0)? {
        Some(_) => say!("стенд: гостю положен /etc/components.cfg (mirror=)"),
        None => say!("стенд: /etc/components.cfg у гостя уже лежит"),
    }
    fs.finish()
}

/// Каталог, который раздают HTTPS-серверы сценария `proton-net`: `health`
/// (как у API Universe of Tanks) и `blob` в 256 КиБ (сотни записей TLS).
fn netprobe_site() -> Result<PathBuf> {
    let dir = paths::test_dir().join("netprobe-site");
    std::fs::create_dir_all(&dir).with_context(|| format!("не удалось создать {}", dir.display()))?;
    std::fs::write(dir.join("health"), b"{\"status\":\"ok\"}\n")?;
    let blob: Vec<u8> = (0..256 * 1024).map(|index| (index % 251) as u8).collect();
    std::fs::write(dir.join("blob"), blob)?;
    Ok(dir)
}

/// 21.12, `dotnet-*`: the packages of the real .NET in /var/tmp of the
/// state partition - `dotnet-10.fpk` (22.12: the native CoreCLR, built now
/// from `build/dotnet-native/root`), its ICU data `dotnet-icu-72.fpk`, the
/// checks `dotnet-tests-1.fpk` (built now from `tools/dotnet-core-tests`) and,
/// for `dotnet-sdk-new`, the bridge `dotnet-linux` and the SDK. A file of an
/// earlier run is replaced.
fn place_dotnet(disk_path: &std::path::Path, with_sdk: bool) -> Result<()> {
    crate::dotnet::build_runtime()?;
    let mut files: Vec<(&str, PathBuf)> = vec![(crate::dotnet::PACKAGE_FILE, crate::dotnet::package_path())];
    if with_sdk {
        files.push((crate::dotnet::LINUX_PACKAGE_FILE, crate::dotnet::linux_package_path()));
        files.push((crate::dotnet::SDK_PACKAGE_FILE, crate::dotnet::sdk_package_path()));
    } else {
        crate::dotnet::build_icu()?;
        files.push((crate::dotnet::ICU_PACKAGE_FILE, crate::dotnet::icu_package_path()));
        files.push((crate::dotnet::TESTS_PACKAGE_FILE, crate::dotnet::build_tests()?));
    }
    // The Debian root of this build in /media (`pkg install debian` by name):
    // the one the disk was installed with may predate its `permissions`.
    let debian = crate::debian::package_path();
    if debian.is_file() {
        let bytes = std::fs::read(&debian).with_context(|| format!("{}: не читается", debian.display()))?;
        crate::package::place_media_file(disk_path, crate::debian::PACKAGE_FILE, &bytes)?;
    }
    let mut fs = crate::statefs::StateVolume::open(disk_path)?;
    for (name, path) in files {
        let bytes = std::fs::read(&path).with_context(|| format!("{}: нет пакета - cargo xtask thirdparty -a x86_64 --only dotnet", path.display()))?;
        let target = format!("var/tmp/{name}");
        fs.remove_path(&target)?;
        fs.write_file_path(&target, &bytes, 0o644, 0, 0)?;
        say!("стенд: гостю положен /{target} ({} байт)", bytes.len());
    }
    fs.finish()
}

/// Корень стенда - гостю в `/etc/ca.pem` (без `/etc/update.cfg`): ядро
/// добавляет его к корням Mozilla в `/etc/ssl/certs/ca-certificates.crt`
/// программ Linux, и Wine ему доверяет.
fn place_ca_root(disk_path: &std::path::Path) -> Result<()> {
    let ca = tlskeys::trusted()?.root_pem;
    let mut fs = crate::statefs::StateVolume::open(disk_path)?;
    match fs.write_file_path("etc/ca.pem", ca.as_bytes(), 0o644, 0, 0)? {
        Some(_) => say!("стенд: гостю положен /etc/ca.pem с корнем стенда"),
        None => say!("стенд: /etc/ca.pem у гостя уже лежит"),
    }
    fs.finish()
}

/// Шум правок на разделе состояния (24.11, сценарий `btrfs-churn`): тем же
/// писателем btrfs, что у ядра, 12 кругов в `/home/roman/churn/rNN` — по
/// 300 файлов от сотни байт (встроенные в лист) до мегабайта, на каждом круге
/// стирается половина прошлого круга и всё позапрошлого, фиксация на круг.
/// До исправления подбора раскладки такой шум на томе после Proton кончался
/// отказом фиксации; здесь отказ — провал сценария с причиной.
fn churn_state(disk_path: &std::path::Path) -> Result<()> {
    const ROUNDS: usize = 12;
    const FILES: usize = 300;
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |limit: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % limit
    };
    let started = std::time::Instant::now();
    for round in 0..ROUNDS {
        let mut fs = crate::statefs::StateVolume::open(disk_path)?;
        let dir = format!("home/roman/churn/r{round:02}");
        fs.create_dir_path(&dir, 0o755, 1000, 1000)?;
        for n in 0..FILES {
            let head = format!("churn r{round:02} f{n:03}\n");
            let len = match (n, next(10)) {
                (0, _) => head.len(),
                (_, 0..=3) => 100 + next(1900) as usize,
                (_, 4..=7) => 4096 + next(60_000) as usize,
                _ => 100_000 + next(900_000) as usize,
            };
            let data: Vec<u8> = head.bytes().cycle().take(len.max(head.len())).collect();
            fs.write_file_path(&format!("{dir}/f{n:03}"), &data, 0o644, 1000, 1000)?;
        }
        if round >= 1 {
            for n in (1..FILES).step_by(2) {
                fs.remove_path(&format!("home/roman/churn/r{:02}/f{n:03}", round - 1))?;
            }
        }
        if round >= 2 {
            let old = format!("home/roman/churn/r{:02}", round - 2);
            for n in 0..FILES {
                fs.remove_path(&format!("{old}/f{n:03}"))?;
            }
            fs.remove_path(&old)?;
        }
        fs.finish()?;
    }
    let mut fs = crate::statefs::StateVolume::open(disk_path)?;
    let _ = fs.remove_path("home/roman/churn/marker.txt")?;
    fs.write_file_path("home/roman/churn/marker.txt", format!("host churn: {ROUNDS} rounds\n").as_bytes(), 0o644, 1000, 1000)?;
    fs.finish()?;
    say!("стенд: шум правок на разделе состояния - {ROUNDS} кругов за {:.1} с", started.elapsed().as_secs_f64());
    Ok(())
}

/// Стереть пути с раздела состояния гостя — до запуска.
///
/// Файл — `unlink`, каталог — `rmdir` (только пустой: рекурсии нет намеренно,
/// см. [`ext2::Editor::rmdir`]). Отсутствующее пропускается: на свежем диске
/// стирать нечего, и это не ошибка.
fn forget_on_state(disk_path: &std::path::Path, paths: &[&str]) -> Result<()> {
    let mut fs = crate::statefs::StateVolume::open(disk_path)?;
    for path in paths {
        if fs.remove_path(path)? {
            say!("стенд: у гостя стёрт /{path}");
        }
    }
    fs.finish()
}

/// RAM-диск как у телефона (05.11): та же облегчённая копия, что собирает
/// `xtask phone --lean` (без Mono и тяжёлых проверочных программ), и NetSurf в
/// `/opt/netsurf` — тем же набором файлов. Ложится в ESP вместо обычного
/// `initrd.img`, со временем правки в начале эпохи: следующий сценарий увидит
/// его устаревшим (`util::copy_file_if_stale`) и вернёт обычный образ.
fn phone_ramdisk(built: &build::Built, esp: &std::path::Path) -> Result<()> {
    let Some(full) = built.initrd() else {
        bail!("сценарию с RAM-диском телефона нужен собранный initrd");
    };
    let extra = crate::phone::netsurf_files(built.arch)?;
    if extra.is_empty() {
        bail!("NetSurf не собран под {} — собрать: cargo xtask thirdparty --only netsurf", built.arch.name());
    }
    let dst = esp.join(crate::arch::INITRD_ESP_FILE);
    crate::initrd::lean_copy(full, &dst, crate::phone::LEAN_SKIP, &extra)?;
    // Хвост из нулей отрезается, как в образе телефона: ядро берёт длину
    // диска у загрузчика, и том длиннее диска — тоже часть сходства.
    let trimmed = crate::phone::trim_volume(std::fs::read(&dst)?);
    std::fs::write(&dst, &trimmed)?;
    std::fs::File::options()
        .write(true)
        .open(&dst)?
        .set_modified(std::time::SystemTime::UNIX_EPOCH)?;
    say!("ESP: RAM-диск как у телефона, с NetSurf в /opt/netsurf -> {}", dst.display());
    Ok(())
}

/// Носители машины для сценария.
fn prepare_drives(
    scenario: &Scenario,
    built: &build::Built,
    arch: Arch,
    ports: HostPorts,
) -> Result<Vec<Drive>> {
    // BIGTEST only for `iso-installer-big` (set below); every other ISO built
    // after it in this process is the plain one again (17.12). Only the ISO
    // targets touch it: they run under `ISO`, one at a time.
    if matches!(scenario.target, Target::Iso | Target::IsoUsb | Target::IsoFiles | Target::IsoInstaller) {
        image::ISO_BIGTEST_MIB.store(0, std::sync::atomic::Ordering::Relaxed);
    }
    let drives = match scenario.target {
        Target::Live => {
            let esp = qemu::prepare_esp(built, true)?;
            if scenarios::without_console(scenario.name) {
                std::fs::remove_file(esp.join("FREEOS").join("CONSOLE"))?;
            }
            if let Some(mode) = scenarios::screen_for(scenario.name) {
                qemu::request_screen(&esp, mode)?;
            }
            if scenarios::phone_ramdisk(scenario.name) {
                phone_ramdisk(built, &esp)?;
            }
            // Ключ для входа в живую систему (фаза 68o) — там же, где его
            // положил бы человек: `\FREEOS\authorized_keys` на томе загрузки.
            // Каталог ESP общий у сценариев, поэтому без ключа файл убирается.
            let keys = esp.join("FREEOS").join("authorized_keys");
            let _ = std::fs::remove_file(&keys);
            if scenario.ssh_key {
                std::fs::create_dir_all(esp.join("FREEOS"))?;
                std::fs::copy(sshkeys::authorized()?.with_extension("pub"), &keys)?;
            }
            vec![Drive::HostDirectory(esp)]
        }
        Target::Image => vec![Drive::Image(image::build(built, image::Kind::System)?)],
        Target::Installer => vec![
            // Порядок важен: прошивка перебирает носители в порядке подключения,
            // и загрузочный раздел на этот момент есть только у первого.
            Drive::Image(image::build(built, image::Kind::Installer)?),
            Drive::Image(image::prepare_target(arch, built.release, target_disk_mib(), true)?),
        ],
        Target::Iso => vec![Drive::Cdrom(image::build_iso(built, image::Kind::Release)?)],
        // The same file as a disk: `usb-storage` (see `qemu::command`), the way
        // a stick written with dd looks to the firmware.
        Target::IsoUsb => vec![Drive::Image(image::build_iso(built, image::Kind::Release)?)],
        // 14.12 (bug 15): the ISO tree as files on a FAT32 stick (Rufus, ISO mode).
        Target::IsoFiles => {
            let iso = image::build_iso(built, image::Kind::Release)?;
            let stick = paths::test_dir().join(format!("{}-rufus.img", scenario.name));
            stick::build_rufus(&stick, &iso, scenario.name != "iso-rufus-nosys")?;
            vec![Drive::Image(stick)]
        }
        // Index 0 of several drives is virtio-blk whatever the bus (`attach_disk`).
        Target::IsoInstaller => vec![
            Drive::Image(match old_iso() {
                // A copy: the installer writes its GOP report onto the medium.
                Some(iso) => {
                    let copy = paths::test_dir().join("old-release.iso");
                    std::fs::copy(&iso, &copy).with_context(|| format!("не удалось скопировать {}", iso.display()))?;
                    copy
                }
                None => image::build_iso(built, image::Kind::Release)?,
            }),
            Drive::Image(image::prepare_target(arch, built.release, target_disk_mib(), true)?),
        ],
        // The installer ISO as a CD (ISO plan, stage 2): installs onto a blank
        // disk, the payload is read from the ISO 9660 tree through BlockIo.
        Target::IsoInstallerCd => {
            let big = if scenario.name == "iso-installer-big" { 200 } else { 0 };
            image::ISO_BIGTEST_MIB.store(big, std::sync::atomic::Ordering::Relaxed);
            vec![
                Drive::Cdrom(image::build_iso(built, image::Kind::Release)?),
                Drive::Image(image::prepare_target(arch, built.release, target_disk_mib(), true)?),
            ]
        }
        Target::Installed => {
            let disk = prepare_installed_disk(arch, built.release)?;
            // The console window at boot, as on the live ESP (25.11, see
            // `qemu::prepare_esp`): the installer never writes it.
            if scenarios::without_console(scenario.name) {
                crate::diskfile::remove_esp_file(&disk, "FREEOS", "CONSOLE")?;
            } else {
                crate::diskfile::put_esp_file(&disk, "FREEOS", "CONSOLE", b"console\n")?;
            }
            // A kernel change tried on the disk as earlier runs left it
            // (29.11, ai-agents: the npm packages stay, `install` is skipped).
            if std::env::var_os("FOSSAI_TEST_FRESH_KERNEL").is_some_and(|value| value == "1") {
                let (Some(kernel), Some(initrd)) = (built.get(crate::arch::Component::Kernel), built.initrd()) else {
                    bail!("FOSSAI_TEST_FRESH_KERNEL: нет собранных ядра и initrd");
                };
                let replaced = crate::diskfile::refresh_esp_kernel(&disk, kernel, initrd)?;
                println!("  FOSSAI_TEST_FRESH_KERNEL: на ESP установленной системы заменено файлов: {replaced}");
            }
            let forgotten = scenarios::forgotten_on_state(scenario.name);
            if !forgotten.is_empty() {
                forget_on_state(&disk, forgotten)?;
            }
            // driver-net (18.12): `drvd` must find the `edu` driver nowhere
            // but in the repository. Since 14.12 the installer puts packages
            // on the state partition, which the kernel lays over `/media` of
            // any slot - so the old way (an update to a repository image
            // without `/media` earlier in the chain) no longer hid it, and a
            // CI segment has no such update anyway. The harness takes the file
            // away; driver-edu and driver-hotplug, which want it there, put
            // it back.
            match scenario.name {
                "reclaim-full" => {
                    let written = crate::statefs::fill(&disk)?;
                    say!("стенд: раздел с файлами гостя забит, {written} МиБ");
                }
                "driver-net" => {
                    let removed = crate::package::hide_media_file(&disk, "edu-1.0.fpk")?;
                    if removed > 0 {
                        say!("стенд: у гостя убран /media/edu-1.0.fpk (копий: {removed})");
                    }
                }
                "driver-edu" | "driver-hotplug" | "drvd-firstboot-nonet" => {
                    let edu = crate::package::edu_driver(arch, built.release)?;
                    if crate::package::restore_media_file(&disk, "edu-1.0.fpk", &edu)? {
                        say!("стенд: гостю возвращён /media/edu-1.0.fpk");
                    }
                }
                _ => {}
            }
            // Craft (21.12): the packages built now, not the ones the disk got
            // when it was installed - `pkg` would keep the older program.
            if matches!(scenario.name, "craft-open-save" | "craft-save-as" | "files-open-types") {
                for (name, bytes) in crate::craft::packages(arch)? {
                    crate::package::place_media_file(&disk, &name, &bytes)?;
                }
            }
            // 23.12: the machine of an earlier release - an older `edu` in
            // `/media`, old packages to install in /var/tmp.
            if matches!(scenario.name, "update-packages" | "update-from-release" | "packages-autorefresh") {
                let edu = crate::package::edu_driver_version(arch, built.release, "0.9")?;
                crate::package::place_media_file(&disk, "edu-1.0.fpk", &edu)?;
                // The programs of an earlier release: stand-ins, or with
                // FOSSAI_OLD_ISO=<release ISO> the real ones it carried.
                let mut old = vec![
                    ("obsos", crate::components::old_package("obsos", "0.1")),
                    ("wordcraft", crate::components::old_package("wordcraft", "0.18.1.2")),
                    ("demo", crate::components::demo_package("1.0", " of the old release")),
                ];
                if let Some(iso) = old_iso() {
                    let bytes = std::fs::read(&iso).with_context(|| format!("не удалось прочитать {}", iso.display()))?;
                    for (slot, short) in [(0, "OBSOS"), (1, "WORDCRAF")] {
                        old[slot].1 = crate::release::package_of(&bytes, short)?.with_context(|| format!("{}: нет {short}", iso.display()))?.0;
                    }
                }
                let mut fs = crate::statefs::StateVolume::open(&disk)?;
                if scenario.name == "packages-autorefresh" {
                    // An earlier scenario of the disk may have refreshed it.
                    fs.remove_path("var/lib/components/refreshed")?;
                }
                for (name, bytes) in &old {
                    if scenario.name == "packages-autorefresh" {
                        preinstall(&mut fs, name, bytes)?;
                        continue;
                    }
                    let path = format!("var/tmp/{name}-old.fpk");
                    fs.remove_path(&path)?;
                    fs.write_file_path(&path, bytes, 0o644, 0, 0)?;
                }
                fs.finish()?;
            }
            // package-in-use, package-power-cut (23.12): the packages the
            // scenario installs over running programs.
            if matches!(scenario.name, "package-in-use" | "package-power-cut" | "shutdown-busy") {
                let hold = crate::cbuild::build_linux_static("pkghold")?;
                let mut files = Vec::new();
                if scenario.name == "package-in-use" {
                    let app = crate::craft::apps()?.into_iter().find(|app| app.name == "wordcraft").context("versions.toml: нет wordcraft")?;
                    let (_, bytes) = crate::craft::package(&app, arch)?.context("package-in-use: WordCraft не собран (cargo xtask craft --app wordcraft)")?;
                    files.push(("wordcraft-old", crate::components::with_version(&bytes, "0.18.1.9")?));
                    files.push(("lxhold-1", crate::components::hold_package("lxhold", "1.0", &hold, 0)));
                } else {
                    for (file, version) in [("many-1", "1.0"), ("many-2", "2.0"), ("many-3", "3.0")] {
                        files.push((file, crate::components::hold_package("many", version, &hold, 1200)));
                    }
                }
                let mut fs = crate::statefs::StateVolume::open(&disk)?;
                // What an earlier run cut short left waiting: the boot would
                // install it under the scenario.
                if scenario.name == "shutdown-busy" {
                    // Its download begins from the first byte.
                    for name in ["part", "want"] {
                        fs.remove_path(&format!("var/cache/components/download.{name}"))?;
                    }
                }
                for name in ["wordcraft", "lxhold"] {
                    fs.remove_path(&format!("var/lib/pkg/pending/{name}.fpk"))?;
                    fs.remove_path(&format!("var/lib/pkg/pending/{name}.manifest"))?;
                }
                for (name, bytes) in &files {
                    let path = format!("var/tmp/{name}.fpk");
                    fs.remove_path(&path)?;
                    fs.write_file_path(&path, bytes, 0o644, 0, 0)?;
                }
                // The document with the unsaved words.
                let report = std::fs::read(paths::workspace_root().join("xtask/testdata/open-types/report.docx"))?;
                fs.remove_path("home/roman/in-use.docx")?;
                fs.write_file_path("home/roman/in-use.docx", &report, 0o644, 1000, 1000)?;
                fs.finish()?;
            }
            // components-online downloads `demo` 1.0; `demo-2.0.fpk` of
            // `appwiz-traces` on the medium would be taken instead (23.12).
            if matches!(scenario.name, "components-online" | "components-tools" | "shutdown-busy") {
                crate::package::hide_media_file(&disk, crate::appwizdemo::FILE)?;
            }
            // driver-find (23.12): the driver of the second card is only on the
            // update server.
            if scenario.name == "driver-find" {
                for file in [String::from(crate::package::LDHOST_NET_FILE), crate::ldnetfw::file_name()] {
                    crate::package::hide_media_file(&disk, &file)?;
                }
            }
            // driver-wl-offline (23.12): every release medium has the open part
            // of Broadcom wl; the bench disk is installed without it.
            if scenario.name == "broadcom-wl" {
                // The download path: nothing on the medium.
                crate::package::hide_media_file(&disk, crate::broadcom_wl::FILE)?;
            }
            if scenario.name == "driver-wl-offline" {
                let bytes = crate::broadcom_wl::package(arch, built.release)?;
                crate::package::place_media_file(&disk, crate::broadcom_wl::FILE, &bytes)?;
            }
            // drvd-firstboot-nonet (21.12): a package naming only cards with a
            // subsystem, as ldhost-wifi names brcmfmac's BCM4365.
            if scenario.name == "drvd-firstboot-nonet" {
                let bytes = crate::package::subsys_probe();
                crate::package::place_media_file(&disk, crate::package::SUBSYS_PROBE_FILE, &bytes)?;
            }
            // Файлы, которые сценарию нужны от root (03.12): оболочка стенда -
            // uid 1000, и в `/etc` она не пишет.
            let placed = scenarios::placed_on_state(scenario.name);
            if !placed.is_empty() {
                let mut fs = crate::statefs::StateVolume::open(&disk)?;
                for (path, text) in placed {
                    if fs.write_file_path(path, text.as_bytes(), 0o644, 0, 0)?.is_some() {
                        say!("стенд: гостю положен /{path}");
                    }
                }
                fs.finish()?;
            }
            // linux-args-links, shell-flags (14.12): Node.js and its ssh from
            // `build/pkg` on the state partition - the bench disk is installed
            // without FOSSAI_WITH_NODE, and these need no new image.
            if matches!(scenario.name, "linux-args-links" | "shell-flags" | "term-tui") {
                let path = paths::build_dir().join("pkg").join(crate::nodejs::PACKAGE_FILE);
                if path.is_file() {
                    let bytes = std::fs::read(&path).with_context(|| format!("{}: не читается", path.display()))?;
                    let mut fs = crate::statefs::StateVolume::open(&disk)?;
                    let target = format!("var/tmp/{}", crate::nodejs::PACKAGE_FILE);
                    if fs.write_file_path(&target, &bytes, 0o644, 0, 0)?.is_some() {
                        say!("стенд: гостю положен /{target} ({} байт)", bytes.len());
                    }
                    fs.finish()?;
                }
            }
            // sdk-cs (10.12): пакет, собранный `cargo fossai pack` в
            // `build/sdk-test/demo-cs`, кладётся в `/media` диска, как его положил бы
            // человек с флешки.
            if scenario.name == "sdk-cs" {
                let path = paths::build_dir().join("sdk-test/demo-cs/target/fossai/demo-cs-0.1.0.fpk");
                let bytes = std::fs::read(&path).with_context(|| format!("sdk-cs: нет пакета {}: cargo fossai new/build/pack в build/sdk-test/demo-cs", path.display()))?;
                crate::package::place_media_file(&disk, "demo-cs-0.1.0.fpk", &bytes)?;
            }
            // sdk-dotnet (10.12): проект `SdkDemo` из шаблона fossai-winforms
            // (`dotnet new fossai-winforms -n SdkDemo` и `dotnet build -c Release`
            // в `build/sdk-test`) с FossAi.Sdk внутри пакета.
            if scenario.name == "sdk-dotnet" {
                let path = paths::build_dir().join("sdk-test/SdkDemo/bin/Release/SdkDemo.fpk");
                let bytes = std::fs::read(&path).with_context(|| format!("sdk-dotnet: нет пакета {}: dotnet new fossai-winforms -n SdkDemo, dotnet build -c Release в build/sdk-test", path.display()))?;
                crate::package::place_media_file(&disk, "sdkdemo.fpk", &bytes)?;
            }
            // start-remove (23.12): the same sample package, without its traces.
            if scenario.name == "start-remove" {
                let bytes = crate::appwizdemo::package(arch, built.release)?;
                crate::package::place_media_file(&disk, crate::appwizdemo::FILE, &bytes)?;
            }
            // appwiz-traces (21.12): the sample package `demo` in `/media` and
            // the system traces a service of it would leave (root's files in
            // /etc and /var, the system hive `demo`) - «Программы и
            // компоненты» must find and remove them through UAC.
            if scenario.name == "appwiz-traces" {
                let bytes = crate::appwizdemo::package(arch, built.release)?;
                crate::package::place_media_file(&disk, crate::appwizdemo::FILE, &bytes)?;
                let mut fs = crate::statefs::StateVolume::open(&disk)?;
                for dir in ["var/lib/demo", "etc/registry"] {
                    if fs.lookup_path(dir)?.is_none() {
                        fs.create_dir_path(dir, 0o755, 0, 0)?;
                    }
                }
                for (path, text) in crate::appwizdemo::SYSTEM_FILES {
                    let _ = fs.remove_path(path);
                    fs.write_file_path(path, text.as_bytes(), 0o644, 0, 0)?;
                }
                fs.finish()?;
                say!("стенд: гостю положены /media/{} и системные следы demo", crate::appwizdemo::FILE);
            }
            // fpk-update (14.12): the console template `FpkCon` packed as three
            // versions (1.0.0 with `assets/old.txt`, 1.1.0 with `assets/new.txt`,
            // 0.9.0) and `SdkDemo`, both by a fresh `cargo-fossai`
            // (`dotnet build -c Release -p:FossAiPacker=...`).
            // `/media` of the state partition covers the slot's since 14.12
            // (`mount_state_media`): the files go to both.
            if scenario.name == "fpk-update" {
                let dir = paths::build_dir().join("sdk-test");
                let mut files = Vec::new();
                for file in ["fpkcon-1.0.0.fpk", "fpkcon-1.1.0.fpk", "fpkcon-0.9.0.fpk"] {
                    let bytes = std::fs::read(dir.join(file)).with_context(|| format!("fpk-update: нет пакета build/sdk-test/{file}: шаблон fossai-console FpkCon, собранный свежим cargo-fossai"))?;
                    files.push((file, bytes));
                }
                let bytes = std::fs::read(dir.join("SdkDemo/bin/Release/SdkDemo.fpk")).context("fpk-update: нет пакета SdkDemo")?;
                files.push(("sdkdemo.fpk", bytes));
                for (file, bytes) in &files {
                    crate::package::place_media_file(&disk, file, bytes)?;
                }
                let mut fs = crate::statefs::StateVolume::open(&disk)?;
                if fs.lookup_path("media")?.is_some() {
                    for (file, bytes) in &files {
                        let path = format!("media/{file}");
                        fs.remove_path(&path)?;
                        fs.write_file_path(&path, bytes, 0o644, 0, 0)?;
                    }
                }
                fs.finish()?;
            }
            // ddk-e1000 (21.12): the sources of e1000 of Linux v6.12 as an AI
            // agent would have fetched them (`fetch-linux.js`) - the same files
            // as `tools/ldhost/linux`, in `/var/tmp/ddk-linux`.
            if scenario.name == "ddk-e1000" {
                let linux = paths::workspace_root().join("tools/ldhost/linux");
                let rel = "drivers/net/ethernet/intel/e1000";
                let mut fs = crate::statefs::StateVolume::open(&disk)?;
                fs.create_dir_path(&format!("var/tmp/ddk-linux/{rel}"), 0o755, 0, 0)?;
                let mut count = 0;
                for entry in std::fs::read_dir(linux.join(rel))?.flatten() {
                    if entry.path().is_file() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        let bytes = std::fs::read(entry.path())?;
                        let target = format!("var/tmp/ddk-linux/{rel}/{name}");
                        let _ = fs.remove_path(&target);
                        fs.write_file_path(&target, &bytes, 0o644, 0, 0)?;
                        count += 1;
                    }
                }
                fs.finish()?;
                say!("стенд: гостю положены исходники e1000 Linux v6.12 в /var/tmp/ddk-linux ({count} файлов)");
            }
            // ldhost-* (11.12, 13.12): the Linux driver host `ldhost-net` and
            // its firmware on the medium. The installer puts them into `/media`
            // too (samples); placed here as well so that a disk installed by
            // an older installer runs the scenario as it is now.
            if scenario.name.starts_with("ldhost-") {
                // The host of 11.12 under its old name would win the match.
                if crate::package::remove_media_file(&disk, "ldhost-1.0.fpk")? {
                    say!("стенд: убран старый /media/ldhost-1.0.fpk");
                }
                // ldhost-wifi-hwsim: the air card needs no firmware - the host
                // without `requires` (drvd installs a package by its path).
                let hwsim = scenario.name == "ldhost-wifi-hwsim";
                let firmware = if hwsim { None } else { crate::ldnetfw::package_if_possible()? };
                if let Some(bytes) = &firmware {
                    crate::package::place_media_file(&disk, &crate::ldnetfw::file_name(), bytes)?;
                }
                // The host with cfg80211/mac80211/mac80211_hwsim for the air
                // card (18.12): built here, not by `FOSSAI_LDHOST_WIFI=hwsim`
                // for the whole run - the cloud run 50254064790 had the wired
                // host only ("the air card came, but there is no
                // mac80211_hwsim radio"), and a hwsim host for every
                // scenario would put a hwsim radio next to their wired cards.
                // The others build what the environment says, as before.
                let bytes = if hwsim {
                    let bytes = crate::ldhost_c::with_wifi(Some("hwsim"), || {
                        crate::build::build_ldhost(arch, built.release)?;
                        crate::package::ldhost_net(arch, built.release, false)
                    })?;
                    // The binary of the run back to what the environment
                    // says (a relink: the archive of that variant is built).
                    crate::ldhost_c::with_wifi_env(|| crate::build::build_ldhost(arch, built.release))?;
                    bytes
                } else {
                    crate::package::ldhost_net(arch, built.release, firmware.is_some())?
                };
                crate::package::place_media_file(&disk, crate::package::LDHOST_NET_FILE, &bytes)?;
                // ldhost-block (22.12): the card readers' host of this build.
                if scenario.name == "ldhost-block" {
                    let bytes = crate::package::ldhost_storage(arch, built.release)?;
                    crate::package::place_media_file(&disk, crate::package::LDHOST_STORAGE_FILE, &bytes)?;
                }
            }
            // Обновление кладётся в образ **до** запуска — так же, как человек
            // положил бы его туда с флешки. Почему не через установочный
            // носитель, сказано в заголовке `crate::diskfile`.
            if scenario.updates {
                let (Some(kernel), Some(initrd)) =
                    (built.get(crate::arch::Component::Kernel), built.initrd())
                else {
                    bail!("сценарию с обновлением нужны собранные ядро и initrd");
                };
                let programs: Vec<(&'static str, PathBuf)> = built
                    .programs()
                    .map(|(name, path)| (name, path.to_path_buf()))
                    .collect();
                crate::package::place_updates(
                    &disk,
                    arch,
                    built.release,
                    kernel,
                    initrd,
                    &programs,
                )?;
            }
            // Большой файл — тем же приёмом и по той же причине: двести
            // мебибайт нельзя ни набрать по серийной линии, ни привезти в
            // initrd, который целиком меньше. Строится он только на первом
            // прогоне: дальше диск приносит его с собой (см.
            // `crate::package::place_big_file`).
            if scenario.big_file {
                crate::package::place_big_file(&disk)?;
            }
            // Rider — тем же приёмом: шесть гигабайт носителем на FAT32 не
            // привезти (см. `crate::rider`).
            if matches!(scenario.name, "rider" | "vbox-show") {
                crate::rider::place(&disk)?;
            }
            // Ключ — тем же приёмом и до запуска: так же, как человек положил бы
            // его в `~/.ssh/authorized_keys`, сидя за этой машиной. Почему не
            // через образ initrd, сказано в заголовке `sshkeys`.
            if scenario.ssh_key {
                sshkeys::place_authorized_key(&disk, &sshkeys::authorized()?)?;
            }
            // Репозиторий обновлений: собрать каталог на хосте и сказать гостю,
            // где его искать. Файл настроек ложится на раздел состояния — то
            // есть проверяется заодно и главное правило фазы: правка в `/etc`
            // читается **раньше** эталона, приехавшего с образом.
            if scenario.host_repo {
                prepare_repo(built, scenario.name)?;
                place_update_config(&disk, ports)?;
                if scenario.name == "broadcom-wl" {
                    place_components_mirror(&disk, ports)?;
                }
            }
            if matches!(scenario.name, "proton-net" | "dotnet-core-console" | "dotnet-native-net") {
                place_ca_root(&disk)?;
            }
            // 21.12: the real .NET (`crate::dotnet`) - its packages in /var/tmp.
            if matches!(scenario.name, "dotnet-core-console" | "dotnet-aspnet" | "dotnet-sdk-new") {
                place_dotnet(&disk, scenario.name == "dotnet-sdk-new")?;
            }
            // winforms-coreclr (22.12): `dotnet` and `dotnet-linux` with the FossAi
            // WinForms framework (`crate::winforms_core`).
            if scenario.name == "winforms-coreclr" {
                crate::winforms_core::place(&disk)?;
            }
            // 21.12: native CoreCLR (path 2, `crate::dotnet_native`) - its
            // package and NativeCheck in /var/tmp.
            if scenario.name.starts_with("dotnet-native-") {
                crate::dotnet_native::place(&disk)?;
            }
            // avalonia-* (21.12): the `dotnet` component and the Avalonia samples
            // (`crate::avalonia`, built now by the host's dotnet publish) in /var/tmp.
            if matches!(scenario.name, "avalonia-hello" | "avalonia-grid") {
                crate::avalonia::place(&disk)?;
            }
            // wpf-proton (21.12): Proton, the .NET Desktop Runtime installer and
            // the WPF sample WpfCheck in /var/tmp (`crate::avalonia::place_wpf`).
            if scenario.name == "wpf-proton" {
                crate::avalonia::place_wpf(&disk)?;
            }
            // dotnet-templates (21.12): `dotnet new fossai-avalonia` / `fossai-web`
            // projects built by the host with a fresh cargo-fossai (`crate::avalonia`).
            if scenario.name == "dotnet-templates" {
                crate::avalonia::place_templates(&disk)?;
            }
            if scenario.name == "btrfs-churn" {
                churn_state(&disk)?;
            }
            vec![Drive::Image(disk)]
        }
        // Порядок обязателен: прошивка грузится с первого носителя, а второй —
        // тот, ради которого сценарий существует.
        Target::LiveAndDisk => vec![
            Drive::HostDirectory(qemu::prepare_esp(built, true)?),
            Drive::Image(prepare_installed_disk(arch, built.release)?),
        ],
        Target::LiveAndBtrfs => vec![
            Drive::HostDirectory(qemu::prepare_esp(built, true)?),
            Drive::Image(image::prepare_btrfs_disk(arch, built.release)?),
        ],
        // Ядро и RAM-диск приносит QEMU, а носитель здесь один — диск с томом
        // btrfs, тот же, что у `LiveAndBtrfs`. Он самодостаточен (цепочки
        // установки не требует) и доказывает главное фазы 51b: ядро без ACPI
        // нашло шину по дереву, расставило BAR и дошло до диска на ней.
        Target::DeviceTree => vec![Drive::Image(image::prepare_btrfs_disk(arch, built.release)?)],
    };
    Ok(drives)
}

/// Добавить к ошибке то, что успел сказать сам QEMU.
///
/// Без этого «монитор не подключился» — тупик: причина (неизвестная опция,
/// занятый файл образа, отсутствующая прошивка) остаётся в stderr процесса,
/// который стенд тут же снимает.
fn with_qemu_output(mut child: Child, err: anyhow::Error) -> anyhow::Error {
    child.kill().ok();
    let Ok(output) = child.wait_with_output() else {
        return err;
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut text = String::new();
    if !stderr.trim().is_empty() {
        text.push_str(&format!("\nQEMU stderr:\n{}", stderr.trim()));
    }
    if !stdout.trim().is_empty() {
        text.push_str(&format!("\nQEMU stdout:\n{}", stdout.trim()));
    }
    if text.is_empty() {
        return err;
    }
    err.context(text)
}

/// Состояние процессоров провалившегося гостя — текстом для журнала.
///
/// Ошибки монитора не прерывают отчёт: он пишется о машине, которая уже
/// провалилась, и половина снимка лучше, чем ни одного.
fn freeze_report(hmp: &mut monitor::Monitor) -> String {
    let mut report = String::from("\n=== процессоры в момент провала ===\n");
    for round in 1..=3 {
        for command in ["info cpus", "info registers -a", "x/12i $pc"] {
            report.push_str(&format!("--- снимок {round}: {command}\n"));
            match hmp.command(command) {
                Ok(answer) => report.push_str(&answer),
                Err(err) => report.push_str(&format!("(монитор не ответил: {err:#})")),
            }
            report.push('\n');
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    // Верх стека каждого процессора. Адрес исполняемой инструкции говорит,
    // **где** процессор стоит, но не **кто** его туда позвал: так 27.09 нашёлся
    // процессор, крутившийся в `memcmp` с закрытыми прерываниями. Слова стека,
    // попадающие в образ ядра, — адреса возврата; символизируются они тем же
    // `llvm-symbolizer --adjust-vma`, что и `RIP`. Имя регистра у двух
    // архитектур своё; монитор, не знающий его, ответит ошибкой в журнал.
    let cpus = hmp
        .command("info cpus")
        .map(|answer| answer.lines().filter(|line| line.contains("CPU #")).count())
        .unwrap_or(0);
    for cpu in 0..cpus {
        report.push_str(&format!("--- стек процессора {cpu}
"));
        for command in [format!("cpu {cpu}"), "x/512gx $rsp".to_string(), "x/512gx $sp".to_string()] {
            match hmp.command(&command) {
                Ok(answer) => report.push_str(&answer),
                Err(err) => report.push_str(&format!("(монитор не ответил на `{command}`: {err:#})")),
            }
            report.push('\n');
        }
    }
    let _ = hmp.command("cpu 0");
    report
}

fn write_log(path: &std::path::Path, serial: &str, output: Option<&std::process::Output>) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let mut text = String::from("=== серийная линия гостя ===\n");
    text.push_str(serial);
    if let Some(output) = output {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stdout.trim().is_empty() {
            text.push_str("\n=== stdout QEMU ===\n");
            text.push_str(&stdout);
        }
        if !stderr.trim().is_empty() {
            text.push_str("\n=== stderr QEMU ===\n");
            text.push_str(&stderr);
        }
    }
    std::fs::write(path, text).ok();
}
