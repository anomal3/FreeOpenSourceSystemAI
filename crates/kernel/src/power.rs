//! Питание: кто просит машину выключиться, кто это делает и в каком порядке.
//!
//! # Почему это не одна функция в оболочке
//!
//! Попросить выключиться могут трое: команда `shutdown`, пункт меню «Пуск» и
//! кнопка питания. Первые два — код задачи, у которой всё можно делать; третья
//! — обработчик прерывания, у которого нельзя почти ничего: перед снятием
//! питания надо сбросить файловую систему на диск, а это захват замков и
//! ожидание ответа контроллера. Обработчик, который это делает, встретит
//! занятый замок и остановит машину вместе с собой.
//!
//! Поэтому кнопка только **поднимает просьбу** и будит задачу, а выключает
//! система из задачи — [`service_task`]. Разница видна в журнале: между
//! строкой «power button» и строкой «shutting down» проходит планировщик.
//!
//! # Порядок выключения
//!
//! Сначала на диск уходит всё, что держится в памяти (счётчики ext2, кеш
//! записи диска, признак чистого размонтирования), и только потом машина
//! теряет питание. Обратный порядок означал бы том, который надо чинить после
//! каждого штатного выключения, — то есть ровно то, чего фаза 27 избегает.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

use crate::{kprintln, sched};

/// Сказать то, что человек должен увидеть, **там, где он смотрит**.
///
/// Не `kprintln!`: когда поднят рабочий стол, загрузочная консоль экран уже
/// отдала, и сообщение о выключении ушло бы в серийную линию и в невидимую
/// консоль. [`crate::shell::print`] знает про оба случая — и про окно, и про
/// линию.
macro_rules! announce {
    // Один вызов, а не два: перевод строки, отправленный отдельно, оставляет
    // между собой и строкой щель, в которую попадает чужой вывод.
    ($($arg:tt)*) => {{
        $crate::shell::print(::core::format_args!("{}\n", ::core::format_args!($($arg)*)));
    }};
}

/// Ярлык источника прерывания для планировщика.
///
/// Число ничего не значит снаружи: [`sched::Wait::Irq`] источники различает, а
/// не адресует. Важно лишь, что просьба и задача договорились об одном и том
/// же — и что оно не совпадает с ярлыком xHCI.
const IRQ_SOURCE: u32 = crate::irq::source::POWER;

/// Кто попросил. В журнал уходит именно это: «машина выключилась» и «машину
/// выключили нажатием кнопки» — разные утверждения, и второе проверяемо.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Кнопка на корпусе (фиксированное событие ACPI).
    PowerButton,
    /// Подтверждённый пункт меню «Пуск».
    Desktop,
}

/// Просьба, ожидающая исполнения: признак «есть», признак «перезагрузка» и
/// признак источника, упакованные в один байт.
///
/// Атомик, а не замок, и один, а не три: поднимает просьбу обработчик
/// прерывания, которому ждать нельзя, а три отдельных атомика можно было бы
/// прочитать вразнобой — с чужим источником у своего действия.
static REQUEST: AtomicU8 = AtomicU8::new(0);

const PRESENT: u8 = 1 << 0;
const RESTART: u8 = 1 << 1;
const FROM_DESKTOP: u8 = 1 << 2;
/// Close programs first (24.11): see [`close_programs`].
const GRACEFUL: u8 = 1 << 3;

/// Ask for a graceful shutdown or restart (24.11, Start's power menu without
/// Shift): programs are asked to close and given time, Linux processes get
/// `SIGTERM`, services are stopped, then the volumes are flushed and the
/// machine goes down as by [`request`]. Callable under the desktop's lock.
pub fn request_graceful(restart: bool) {
    let mut code = PRESENT | FROM_DESKTOP | GRACEFUL;
    if restart {
        code |= RESTART;
    }
    REQUEST.store(code, Ordering::Release);
    sched::wake_irq(IRQ_SOURCE);
}

/// Programs close quietly this long; then the person is told which ones do
/// not and asked (ms).
const QUIET_MS: u64 = 2_500;
/// How long the question stands: every program that is left does not even
/// answer, or some may be asking about an unsaved document (ms).
const HUNG_ANSWER_MS: u64 = 15_000;
const ANSWER_MS: u64 = 60_000;
/// A program whose window has gone may still be writing its document (ms).
const SAVING_MS: u64 = 3_000;
/// Linux processes to end after `SIGTERM`, then after `SIGKILL`; services
/// after being stopped (ms).
#[cfg(target_arch = "x86_64")]
const LINUX_MS: u64 = 5_000;
#[cfg(target_arch = "x86_64")]
const KILL_MS: u64 = 1_500;
const SERVICES_MS: u64 = 3_000;

/// Close the program windows before the machine goes down (24.11, Roman:
/// «как в Windows»): the ending screen comes up (`ui::ending`) and every
/// program window is asked to close as by its cross: native programs read
/// `WIN_CLOSE` and save, Wayland clients get `xdg_toplevel.close`,
/// Wine/Proton windows get `WM_CLOSE` through it.
///
/// A program that is still there after [`QUIET_MS`] may be asking «Сохранить
/// изменения?» under the screen (23.12: ten silent seconds and it was ended,
/// the document gone). Now the screen names it, and the person goes back to
/// it («Отменить»), ends it, or lets the countdown run out. `false` - the
/// shutdown is cancelled. Services are not touched before the answer: nothing
/// is left half-stopped.
fn close_programs(restart: bool) -> bool {
    let what = if restart { "restart" } else { "shutdown" };
    crate::ui::ending::say("", None);
    let Some((asked, first)) = crate::ui::begin_ending(restart) else { return true };
    crate::ui::ending::stage("windows");
    announce!("  power       : graceful {what}: {asked} program window(s) asked to close");
    let started = crate::time::uptime_ms();
    let mut deadline = None;
    loop {
        // The desktop busy for this moment says nothing about the programs.
        let Some(left) = crate::ui::ending_programs() else {
            if !crate::ui::graphics() {
                return true;
            }
            continue;
        };
        let now = crate::time::uptime_ms();
        if left.is_empty() {
            announce!("  power       : program windows closed in {} ms", now - started);
            break;
        }
        if now - started < QUIET_MS {
            if now - started > 300 {
                let mut names = alloc::string::String::new();
                for program in left.iter().take(3) {
                    if !names.is_empty() {
                        names.push_str(", ");
                    }
                    names.push_str(&program.name);
                }
                if left.len() > 3 {
                    names.push_str(&alloc::format!(" и ещё {}", left.len() - 3));
                }
                crate::ui::ending::say(&alloc::format!("Закрывается: {names}"), None);
            }
            sched::sleep_ms(50);
            continue;
        }
        let patience = if left.iter().all(|program| program.state == crate::ui::ending::State::Hung) { HUNG_ANSWER_MS } else { ANSWER_MS };
        let until = match deadline {
            Some(until) => core::cmp::min(until, now + patience),
            None => {
                for program in &left {
                    announce!("  power       : '{}' {}", program.name, if program.state == crate::ui::ending::State::Hung { "does not answer" } else { "is still open" });
                }
                now + patience
            }
        };
        deadline = Some(until);
        match crate::ui::ending::answer() {
            Some(crate::ui::ending::Answer::Cancel) => {
                crate::ui::ending::stage("");
                return false;
            }
            Some(crate::ui::ending::Answer::Force) => {
                announce!("  power       : {} program(s) ended by the person after {} ms", left.len(), now - started);
                break;
            }
            None => {}
        }
        if now >= until {
            announce!("  power       : {} program(s) did not close in {} s", left.len(), (now - started) / 1000);
            break;
        }
        crate::ui::ending::block(&left, (until - now).div_ceil(1000));
        sched::sleep_ms(50);
    }
    // Windows gone, the programs perhaps not yet: let them finish writing.
    crate::ui::ending::say("Сохраняются данные программ", None);
    let open: alloc::vec::Vec<u32> = crate::ui::ending_programs().unwrap_or_default().iter().map(|program| program.task).collect();
    let started = crate::time::uptime_ms();
    while crate::time::uptime_ms() - started < SAVING_MS {
        let alive = crate::user::ending_processes();
        let saving = first.iter().filter(|program| !open.contains(&program.task)).any(|program| alive.iter().any(|p| p.id.as_u32() == program.task));
        if !saving {
            break;
        }
        sched::sleep_ms(20);
    }
    true
}

/// End everything that still runs, no one is asked: `SIGTERM` to every Linux
/// process (what systemd does: Wine processes end, `wineserver` writes the
/// registry of its prefix, a shell's children end), `SIGKILL` to those left;
/// then the native programs - `init` first, so that it restarts nothing. A
/// download goes on from its byte after the next start, a package half
/// installed is finished by `pkg settle`.
///
/// Every wait has an end, and none of them stands on the lock of a program
/// ([`crate::user::ending_processes`]).
fn stop_processes() {
    crate::ui::ending::stage("programs");
    crate::ui::ending::say("Останавливаются фоновые программы", None);
    // The Linux layer exists on x86_64 only.
    #[cfg(target_arch = "x86_64")]
    for (signal, name, limit) in [(15, "SIGTERM", LINUX_MS), (9, "SIGKILL", KILL_MS)] {
        let started = crate::time::uptime_ms();
        let mut told: alloc::vec::Vec<u32> = alloc::vec::Vec::new();
        let left = loop {
            let left: alloc::vec::Vec<_> = crate::user::ending_processes().into_iter().filter(|process| process.linux).collect();
            if left.is_empty() || crate::time::uptime_ms() - started >= limit {
                break left;
            }
            let before = told.len();
            for process in &left {
                let pid = process.id.as_u32();
                if !told.contains(&pid) {
                    crate::linux::signal::send_to_process(pid, signal, false);
                    told.push(pid);
                }
            }
            if before == 0 {
                announce!("  power       : {name} sent to {} Linux process(es)", told.len());
            }
            sched::sleep_ms(20);
        };
        if left.is_empty() {
            if !told.is_empty() {
                announce!("  power       : Linux processes ended in {} ms", crate::time::uptime_ms() - started);
            }
            break;
        }
        announce!("  power       : {} Linux process(es) still running {} ms after {name}, the first is {}", left.len(), limit, left[0].path);
    }

    let started = crate::time::uptime_ms();
    let mut told: alloc::vec::Vec<sched::TaskId> = alloc::vec::Vec::new();
    let mut said = false;
    loop {
        let left: alloc::vec::Vec<_> = crate::user::ending_processes().into_iter().filter(|process| !process.linux).collect();
        let waited = crate::time::uptime_ms() - started;
        if left.is_empty() {
            if said {
                announce!("  power       : services stopped in {waited} ms");
            }
            return;
        }
        if waited >= SERVICES_MS {
            announce!("  power       : {} service(s) still running after {} s", left.len(), SERVICES_MS / 1000);
            for process in &left {
                announce!("  power       : still running: {} {}", process.id, if process.path.is_empty() { "(busy with a volume)" } else { &process.path });
            }
            return;
        }
        if left.iter().any(|process| process.path.ends_with("/sysupdate") || process.path.ends_with("/pkg")) {
            crate::ui::ending::say("Обновление программ продолжится\nпосле включения компьютера", None);
        }
        // `init` alone in the first round.
        let init = left.iter().find(|process| process.path.ends_with("/init") && !told.contains(&process.id));
        let round: alloc::vec::Vec<_> = match init {
            Some(init) if waited < 500 => alloc::vec![init],
            _ => left.iter().filter(|process| !told.contains(&process.id)).collect(),
        };
        let only_init = init.is_some() && waited < 500;
        for process in round {
            if crate::user::ask_to_end(process.id) {
                kprintln!("  user        : stopping {} {}", process.id, process.path);
                told.push(process.id);
            }
        }
        if only_init {
            sched::sleep_ms(2);
            continue;
        }
        if !said {
            said = true;
            announce!("  power       : {} service(s) and program(s) asked to stop", told.len());
        }
        sched::sleep_ms(20);
    }
}

/// Попросить систему выключиться (или перезагрузиться).
///
/// Можно звать откуда угодно, включая обработчик прерывания и код под замком
/// рабочего стола: функция только пишет атомик и будит задачу. Само выключение
/// — сброс тома на диск и ожидание ответа контроллера — делает задача, потому
/// что и то и другое требует замков и прерываний.
///
/// Повторные просьбы не копятся: «выключиться» дважды означает то же, что один
/// раз.
pub fn request(restart: bool, source: Source) {
    let mut code = PRESENT;
    if restart {
        code |= RESTART;
    }
    if source == Source::Desktop {
        code |= FROM_DESKTOP;
    }
    REQUEST.store(code, Ordering::Release);
    sched::wake_irq(IRQ_SOURCE);
}

/// Забрать просьбу, если она есть: перезагрузка, источник, мягко ли.
fn take() -> Option<(bool, Source, bool)> {
    let code = REQUEST.swap(0, Ordering::AcqRel);
    if code & PRESENT == 0 {
        return None;
    }
    let source = if code & FROM_DESKTOP != 0 {
        Source::Desktop
    } else {
        Source::PowerButton
    };
    Some((code & RESTART != 0, source, code & GRACEFUL != 0))
}

/// Служебная задача: ждёт просьбы и исполняет её.
///
/// Спит без срока — будить её больше некому, кроме [`request`], а опрашивать
/// кнопку, которая приходит прерыванием, значило бы работать на пустом месте.
pub fn service_task() {
    loop {
        sched::block_on_irq(IRQ_SOURCE, || {
            REQUEST.load(Ordering::Acquire) & PRESENT != 0
        });
        if let Some((restart, source, soft)) = take() {
            match source {
                Source::PowerButton => announce!("  power       : power button pressed"),
                Source::Desktop => announce!("  power       : confirmed in the start menu"),
            }
            // The person may think better of it while programs close (23.12).
            if soft && !close_programs(restart) {
                REQUEST.store(0, Ordering::Release);
                announce!("  power       : cancelled, the desktop is back");
                crate::ui::cancel_ending();
                continue;
            }
            // The shutdown sound (29.11): plays while the rest stops;
            // `shut_down` waits for its end before the power goes.
            crate::ui::sounds::play(crate::ui::sounds::Cue::Shutdown);
            if soft {
                stop_processes();
            }
            shut_down(restart);
            // Still here — the machine did not go down: the desktop back.
            if soft {
                crate::ui::cancel_ending();
            }
        }
    }
}

/// Завести задачу, гасящую машину по просьбе.
///
/// Отдельная от оболочки и служебная: она не повод системе работать, а
/// оболочки на машине без ввода может не быть вовсе — кнопка питания при этом
/// обязана работать.
pub fn start() {
    if let Err(err) = sched::spawn_daemon("power", service_task) {
        kprintln!("  power       : the shutdown task did not start: {err}");
    }
}

/// Умеет ли машина выключиться сама.
///
/// Не умеет только телефон на MediaTek: ACPI и PSCI у него нет, а погасить
/// питание можно лишь через контроллер PMIC, порядок команд которого не описан
/// (см. `arch::aarch64::power::power_off`). Спрашивает лист питания телефона —
/// чтобы не предлагать кнопку, которая ничего не сделает.
#[must_use]
pub fn can_power_off() -> bool {
    crate::arch::can_power_off()
}

/// Погасить или перезагрузить машину.
///
/// Возвращается **только** если снять питание не удалось: сказать об этом
/// честнее, чем изобразить выключение остановкой процессора.
pub fn shut_down(restart: bool) {
    announce!("  {}", if restart { "restarting" } else { "shutting down" });

    // A new slot that has already shown a working system (session, services,
    // desktop) is confirmed here without waiting for the soak time: a person
    // who shuts the machine down after the update must not use up an attempt.
    crate::slot::confirm_on_shutdown();

    // An update waits (03.12, like Windows): it is written now, before the
    // volumes are flushed - its file lives on the state partition.
    install_update(restart);

    // Счётчики ext2 живут в памяти редактора; без сброса том останется с
    // неверным числом свободных блоков — это чинится `fsck`, но чинить нечего,
    // если сбросить вовремя. `None` означает «корень не с диска» (живой ISO), и
    // это не отказ.
    //
    // Сбрасываются **все** тома, а не один корень: с фазы 32 корень смонтирован
    // только на чтение, а всё, что пишется, живёт на разделе состояния. Сброс
    // одного корня с этого момента сбрасывал бы ровно тот том, в который никто
    // не писал.
    flush_volumes();

    // Дальше процессор не отдаётся никому. Это и есть «задачи останавливаются»
    // в том объёме, в котором утверждение можно выполнить честно: сброс тома
    // ждёт замка, то есть чужая запись к этому моменту либо закончилась, либо
    // не начиналась, — но без этой строки следующий тик таймера мог бы отдать
    // квант программе, которая начнёт писать в том, уже помеченный чистым.
    //
    // Задачу, спящую внутри драйвера диска, это не будит и будить не должно:
    // питание снимается через несколько строк, и ждать ей всё равно нечего.
    // Видеокарта NVIDIA (18.11): выгрузить GSP-RM и снять WPR2 — иначе после
    // горячей перезагрузки драйвер не запустится до выключения питания. До
    // сброса журнала на флешку — чтобы шаги выгрузки попали в LOG.TXT. Без
    // карты или без запущенного GSP-RM — мгновенно; с ним — каждое ожидание
    // ограничено, неудача только пишется в журнал.
    let _ = crate::display::nvidia_gsp::unload(if restart { "restart" } else { "power off" });

    // Настройки живой системы на флешку (21.11) и журнал — последний раз,
    // пока USB ещё обслуживается.
    crate::usb::stick_settings::save_now();
    crate::usb::stick_log::flush_now();

    // Let the shutdown sound end (29.11, `ui::sounds`) - at most 2 s.
    crate::ui::sounds::finish_shutdown(2_000);

    crate::ui::ending::hold();
    crate::ui::ending::stage("");
    sched::set_preemption(false);

    // Запрет вытеснения держит только **этот** процессор. Соседние продолжали бы
    // исполнять свои задачи — в том числе писать в том, только что помеченный
    // чистым, — поэтому их останавливают до снятия питания.
    //
    // Цена названа: если питание снять не удастся, остановленные процессоры не
    // вернутся, и задачи, исполнявшиеся на них, останутся стоять. Машина,
    // отказавшаяся выключиться, — редкость, а том, записанный после сброса, —
    // порча, которую не видно до следующей загрузки.
    let stopped = crate::smp::stop_others();
    if stopped > 0 {
        kprintln!("  power       : {stopped} other processor(s) asked to stop");
    }

    let rsdp = crate::acpi::rsdp();
    // Очередь линии — до снятия питания: стенд узнаёт итог по этим строкам.
    // Не выключилась машина — следующий тик снова включит очередь.
    crate::serial::drain_and_stop_queue();
    // SAFETY: всё, что нужно сохранить, сохранено выше; возврат из удавшегося
    // выключения не предусмотрен, а из неудавшегося — обязателен, и он ниже.
    unsafe {
        if restart {
            crate::arch::reboot(rsdp);
        } else {
            crate::arch::power_off(rsdp);
        }
    }

    // Сюда попадаем, только если способ не сработал: машина осталась включённой,
    // и работать ей дальше — с вытеснением, как раньше.
    sched::set_preemption(true);
    announce!("  power       : the machine refused to go down");
}

/// The volumes may take this long; then the power goes as it is: whatever is
/// broken there, a machine that never goes down is no better (btrfs keeps the
/// last committed state, ext2 is checked at the next boot).
const FLUSH_MS: u64 = 120_000;
/// Silent this long - the person is told not to pull the cord.
const FLUSH_NOTE_MS: u64 = 2_000;

type Flushed = alloc::vec::Vec<(&'static str, crate::vfs::VfsResult<()>)>;
static FLUSHED: crate::sync::SpinLock<Option<Flushed>> = crate::sync::SpinLock::new(None);

fn flush_task() {
    let done = crate::fs::sync_all();
    *FLUSHED.lock() = Some(done);
}

/// Flush every volume and mark it clean - in a task of its own (23.12): a
/// volume may be held by a write in progress, and the wait must have an end.
fn flush_volumes() {
    let started = crate::time::uptime_ms();
    crate::ui::ending::stage("disks");
    FLUSHED.lock().take();
    if sched::spawn_daemon("flush", flush_task).is_err() {
        flush_task();
    }
    let mut told = false;
    let results = loop {
        if let Some(done) = FLUSHED.lock().take() {
            break done;
        }
        let waited = crate::time::uptime_ms() - started;
        if waited >= FLUSH_MS {
            announce!("  volume      : not flushed in {} s, going down as it is", FLUSH_MS / 1000);
            return;
        }
        if !told && waited >= FLUSH_NOTE_MS {
            told = true;
            crate::ui::ending::say("Данные сохраняются на диск.\nНе выключайте питание", None);
        }
        sched::sleep_ms(10);
    };
    for (where_at, result) in results {
        match result {
            Ok(()) => announce!("  volume      : {where_at} flushed and marked clean"),
            Err(err) => announce!("  volume      : {where_at} flush failed: {err}"),
        }
    }
}

/// Write the update waiting for the restart (03.12, Roman: «как в Windows»):
/// `sysupdate` and «Параметры» only download and check it while the desktop
/// runs; the slot - root image, kernel, initrd on the ESP, the switch - is
/// written here, on the «Перезагрузка» / «Завершение работы» screen, with «Идёт установка обновления FossAi … — NN%» and «Пожалуйста, не
/// выключайте компьютер» under the title. Programs are closed by now (or
/// the terminal asked for `reboot`), so nothing waits for the disk behind
/// the writer. A failed write leaves the slot record as it was: the machine
/// comes up on the version it ran.
/// An update is being written on the way down: the screen does not go dark
/// and no screensaver comes over the percent (in QEMU the write took ~7 min
/// and the 300 s screen-off blanked it).
static INSTALLING: AtomicBool = AtomicBool::new(false);

fn install_update(restart: bool) {
    let Some(version) = crate::slot::staged_version() else { return };
    let screen = crate::ui::show_ending(restart);
    announce!("  power       : installing the update FossAi {version} before the {}", if restart { "restart" } else { "shutdown" });
    let note = |percent: u32| {
        let words = alloc::format!("Идёт установка обновления FossAi {version} — {percent}%\nПожалуйста, не выключайте компьютер");
        crate::ui::ending::say(&words, Some(percent));
    };
    if screen {
        crate::ui::ending::stage("update");
        note(0);
    }
    let mut shown = u32::MAX;
    let mut logged = u32::MAX;
    INSTALLING.store(true, Ordering::Relaxed);
    let result = crate::slot::install_staged(&mut |permille| {
        let percent = permille / 10;
        if screen && percent != shown {
            shown = percent;
            note(percent);
        }
        if percent / 10 != logged {
            logged = percent / 10;
            kprintln!("  power       : update {}%", logged * 10);
        }
    });
    INSTALLING.store(false, Ordering::Relaxed);
    match result {
        Some(Ok(_)) => {
            if screen {
                note(100);
            }
        }
        Some(Err(err)) => {
            announce!("  power       : the update was not installed: {err}");
            if screen {
                let words = alloc::format!("Не удалось установить обновление: {}\nКомпьютер загрузит прежнюю версию", err.russian());
                crate::ui::ending::say(&words, None);
                sched::sleep_ms(4_000);
            }
        }
        None => {}
    }
}

// ---------------------------------------------------------------------------
// Бездействие: экран, который гаснет сам, и машина, которая при этом не спит
// ---------------------------------------------------------------------------

/// Через сколько секунд бездействия гасить экран, если не сказано иначе.
///
/// Пять минут — то, что ставит своим умолчанием всякая настольная система.
/// Меньше — человек, читающий с экрана, остаётся в темноте; больше — машина,
/// которую забыли включённой, светит всю ночь.
pub const DEFAULT_SCREEN_OFF_SECONDS: u32 = 300;

/// Когда последний раз что-нибудь нажимали, двигали или касались, мс с загрузки.
///
/// Пишется из обработчика прерывания ([`crate::input::announce`]), поэтому это
/// атомик, а не поле под замком: замок в обработчике — это остановленная
/// машина, если он окажется занят.
static LAST_INPUT_MS: AtomicU64 = AtomicU64::new(0);

/// Через сколько секунд гасить. Ноль — не гасить вовсе.
static SCREEN_OFF_SECONDS: AtomicU32 = AtomicU32::new(DEFAULT_SCREEN_OFF_SECONDS);

/// Экран сейчас погашен.
static SCREEN_OFF: AtomicBool = AtomicBool::new(false);

// --- «Экономия энергии» (23.12) -------------------------------------------
//
// Что она делает: экран гаснет не позже чем через две минуты простоя, даже
// если выбрано «никогда»; заставка не показывается (она рисует, вместо того
// чтобы погасить); анимаций нет. Выбор человека в «Параметрах» при этом не
// меняется — выключил, и всё как было. Частотами процессора система не
// управляет, подсветкой на ПК — тоже, и плитка этого не обещает.

/// Через сколько гаснет экран при «Экономии энергии».
pub const SAVING_SCREEN_OFF_SECONDS: u32 = 120;

static SAVING: AtomicBool = AtomicBool::new(false);

/// Включена ли «Экономия энергии».
#[must_use]
pub fn saving() -> bool {
    SAVING.load(Ordering::Relaxed)
}

/// `power_saving=` настроек.
pub fn adopt_saving(on: bool) {
    SAVING.store(on, Ordering::Relaxed);
}

/// Включить или выключить и запомнить.
pub fn set_saving(on: bool) {
    adopt_saving(on);
    kprintln!("  power       : power saving {}, screen off after {} s", if on { "on" } else { "off" }, screen_off_due());
    if let Err(err) = crate::ui::prefs::store_line("power_saving", if on { "on" } else { "off" }) {
        kprintln!("  power       : power saving not saved: {err}");
    }
}

/// Срок гашения с учётом экономии; ноль — никогда.
fn screen_off_due() -> u32 {
    match SCREEN_OFF_SECONDS.load(Ordering::Relaxed) {
        chosen if !saving() => chosen,
        0 => SAVING_SCREEN_OFF_SECONDS,
        chosen => chosen.min(SAVING_SCREEN_OFF_SECONDS),
    }
}

/// Значение [`LAST_INPUT_MS`] на момент гашения.
///
/// По нему и отличается «ввода не было» от «ввод был»: сравнивать с текущим
/// временем бесполезно — спящая машина не знает, сколько она проспала, пока её
/// не разбудят.
static BLANKED_AT: AtomicU64 = AtomicU64::new(0);

/// Отметить, что человек что-то сделал.
///
/// Зовётся на **каждое** событие ввода, из обработчика прерывания. Экран здесь
/// не зажигается: зажечь его — значит собрать кадр, то есть взять замок стола,
/// а этого в обработчике делать нельзя. Отметки достаточно: она разбудит
/// задачу, а та посмотрит сюда же (см. [`idle_tick`]).
pub fn note_input() {
    LAST_INPUT_MS.store(crate::time::uptime_ms(), Ordering::Relaxed);
}

/// Кнопка питания телефона (03.11): горит экран — заблокировать и погасить
/// вместе с подсветкой; погашен — зажечь, на экране блокировки.
///
/// Зовётся из задачи опроса кнопки (`mtk_regs::powerkey_task`), не из
/// прерывания: и блокировка, и гашение берут замок стола.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
pub fn power_button() {
    if SCREEN_OFF.load(Ordering::Relaxed) {
        SCREEN_OFF.store(false, Ordering::Relaxed);
        note_input();
        crate::display::set_power(true);
        crate::ui::set_screen_off(false);
        crate::kprintln!("  power       : screen on by the power button");
        return;
    }
    if crate::ui::saver::is_up() {
        crate::ui::saver::stop();
    }
    crate::ui::lock_now();
    if crate::ui::set_screen_off(true) {
        let last = LAST_INPUT_MS.load(Ordering::Relaxed);
        SCREEN_OFF.store(true, Ordering::Relaxed);
        BLANKED_AT.store(last, Ordering::Relaxed);
        crate::display::set_power(false);
        crate::kprintln!("  power       : screen off and locked by the power button");
    }
}

// --- Заставка и «не гасить» (22.11) ---------------------------------------

/// Значение [`LAST_INPUT_MS`] на момент появления заставки (`ui::saver`):
/// сменилось — ввод был.
static SAVER_AT: AtomicU64 = AtomicU64::new(0);
/// Показ заставки по кнопке «Просмотр»: когда (мс с загрузки), 0 — не просили.
static PREVIEW_AT: AtomicU64 = AtomicU64::new(0);
/// Живые `zwp_idle_inhibitor_v1` клиентов Wayland (видео, игры).
static INHIBITORS: AtomicU32 = AtomicU32::new(0);
/// О том, что заставку и гашение держат, в этот простой уже сказано.
static HELD_TOLD: AtomicBool = AtomicBool::new(false);

/// Показать заставку через мгновение («Просмотр»): щелчок, который её
/// попросил, успеет отпуститься и не уберёт её сразу.
pub fn request_saver_preview() {
    PREVIEW_AT.store(crate::time::uptime_ms() + 800, Ordering::Relaxed);
}

/// Клиент Wayland завёл (`true`) или убрал ингибитор простоя.
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub fn inhibit(on: bool) {
    if on {
        INHIBITORS.fetch_add(1, Ordering::Relaxed);
    } else {
        let mut n = INHIBITORS.load(Ordering::Relaxed);
        while n > 0 {
            match INHIBITORS.compare_exchange_weak(n, n - 1, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(now) => n = now,
            }
        }
    }
}

/// Сколько ингибиторов простоя живо.
#[must_use]
pub fn inhibitors() -> u32 {
    INHIBITORS.load(Ordering::Relaxed)
}

/// Через сколько секунд бездействия гаснет экран; ноль — никогда.
#[must_use]
pub fn screen_off_after() -> u32 {
    SCREEN_OFF_SECONDS.load(Ordering::Relaxed)
}

/// Задать срок. Ноль — не гасить.
pub fn set_screen_off_after(seconds: u32) {
    SCREEN_OFF_SECONDS.store(seconds, Ordering::Relaxed);
}

/// Погашен ли экран прямо сейчас.
#[must_use]
pub fn screen_is_off() -> bool {
    SCREEN_OFF.load(Ordering::Relaxed)
}

/// Когда человек последний раз что-то сделал, мс от запуска (14.12: курсор
/// терминала мигает от этой отметки).
#[must_use]
pub fn last_input_ms() -> u64 {
    LAST_INPUT_MS.load(Ordering::Relaxed)
}

/// Сколько секунд никто ничего не делал.
#[must_use]
pub fn idle_seconds() -> u64 {
    let last = LAST_INPUT_MS.load(Ordering::Relaxed);
    crate::time::uptime_ms().saturating_sub(last) / 1000
}

/// Посмотреть, не пора ли погасить экран или зажечь его обратно.
///
/// Зовётся из цикла оболочки — то есть из задачи, где можно брать замки и
/// собирать кадры. Возвращает `true`, если состояние изменилось: по этому
/// признаку цикл понимает, что пора пересчитать, как долго ему спать.
///
/// # Почему это не «сон» в смысле ACPI
///
/// Потому что настоящий S3 — это сохранение состояния всей машины и вектор
/// пробуждения в таблицах прошивки, и сделано это **не** здесь (сказано в
/// ROADMAP). Здесь то, что даёт почти всю экономию и ничем не рискует: экран
/// чёрный, кадры не собираются, а оболочка перестаёт просыпаться десять раз в
/// секунду ради часов, которых никто не видит.
pub fn idle_tick() -> bool {
    let last = LAST_INPUT_MS.load(Ordering::Relaxed);
    if SCREEN_OFF.load(Ordering::Relaxed) {
        if last == BLANKED_AT.load(Ordering::Relaxed) {
            return false;
        }
        // Ввод был — значит человек вернулся. Мониторы — раньше кадра (22.11):
        // зажжённый монитор показывает чёрное, пока стол не соберёт кадр.
        let slept = last.saturating_sub(BLANKED_AT.load(Ordering::Relaxed)) / 1000;
        SCREEN_OFF.store(false, Ordering::Relaxed);
        let started = crate::time::uptime_ms();
        let lit = crate::display::set_power(true);
        crate::ui::swallow_wake_touch();
        crate::ui::set_screen_off(false);
        crate::kprintln!(
            "  power       : awake, the screen was off for {slept} s ({lit}, {} ms)",
            crate::time::uptime_ms().saturating_sub(started)
        );
        return true;
    }

    if INSTALLING.load(Ordering::Relaxed) {
        return false;
    }
    let now = crate::time::uptime_ms();
    // Фото заставки переводятся заранее, в фоне (`ui::saver::prepare_tick`).
    crate::ui::saver::prepare_tick(now.saturating_sub(last));
    // Заставка (22.11): любой ввод её убирает (клавиши и мышь стола — сразу,
    // сами; здесь — серийная линия и остальное); иначе — её виток.
    let saver_up = crate::ui::saver::is_up();
    if saver_up {
        if last != SAVER_AT.load(Ordering::Relaxed) {
            crate::ui::saver::stop();
            return true;
        }
        crate::ui::saver::tick();
    }
    let preview = PREVIEW_AT.load(Ordering::Relaxed);
    if preview != 0 && now >= preview {
        PREVIEW_AT.store(0, Ordering::Relaxed);
        if !saver_up {
            SAVER_AT.store(LAST_INPUT_MS.load(Ordering::Relaxed), Ordering::Relaxed);
            crate::ui::saver::start(true);
        }
        return true;
    }

    let idle_ms = now.saturating_sub(last);
    if idle_ms < 1000 {
        HELD_TOLD.store(false, Ordering::Relaxed);
    }
    let limit = screen_off_due();
    let off_due = limit != 0 && idle_ms >= u64::from(limit) * 1000;
    let saver_after = if saving() { 0 } else { crate::ui::saver::after() };
    let saver_due = !off_due && !saver_up && saver_after != 0 && idle_ms >= u64::from(saver_after) * 1000;
    if !off_due && !saver_due {
        return false;
    }
    // Игра или видео во весь экран, ингибитор Wayland — не мешать (22.11).
    // Заставку, показанную по «Просмотру», это не касается.
    if !saver_up {
        match crate::ui::saver::inhibited() {
            None => return false,
            Some(Some(why)) => {
                if !HELD_TOLD.swap(true, Ordering::Relaxed) {
                    crate::kprintln!("  power       : screensaver and screen off held back: {why}");
                }
                return false;
            }
            Some(None) => {}
        }
    }
    if saver_due {
        SAVER_AT.store(last, Ordering::Relaxed);
        return crate::ui::saver::start(false);
    }
    // Срок отключения: заставка уходит (с экраном блокировки, если выбран),
    // мониторы гаснут.
    if saver_up && !crate::ui::saver::stop() {
        return false;
    }
    // Гасить нечего, если рисовать некуда: на машине в серийной консоли стол не
    // поднят, и «экран погашен» было бы неправдой.
    if !crate::ui::set_screen_off(true) {
        return false;
    }
    SCREEN_OFF.store(true, Ordering::Relaxed);
    BLANKED_AT.store(last, Ordering::Relaxed);
    // Настоящее отключение (22.11): DisplayPort-мониторы NVIDIA — в D3 и без
    // сигнала, у virtio-gpu — выходы без картинки; у экрана прошивки — только
    // чёрное, как раньше.
    let dark = crate::display::set_power(false);
    crate::kprintln!("  power       : screen off after {limit} s without input ({dark})");
    true
}
