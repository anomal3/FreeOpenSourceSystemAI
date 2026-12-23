//! Работа с основным диском, которой мешает работающая система (23.12):
//! «Освободить место, занятое системой» и сжатие раздела состояния.
//!
//! Сама работа — крейт `relayout` (там же порядок шагов и почему обрыв питания
//! не страшен). Здесь — когда и по чьей просьбе: человек нажимает кнопку в
//! «Управлении дисками», окно UAC показывает «было → станет», просьба ложится
//! файлом на ESP, и при следующей загрузке ядро исполняет её **до**
//! монтирования корня и состояния. Потом машина перезагружается ещё раз — уже
//! по новой таблице разделов — и говорит, что получилось.
//!
//! Файл `\FREEOS\DISKJOB.CFG` — строки `ключ=значение`: просьба (`job=`), число
//! оставшихся попыток (`tries=`), либо итог (`done=`, `failed=`).

use alloc::format;
use alloc::string::String;

use disk::gpt;
use relayout::{Plan, Stage};
use slots::Slot;

use crate::block::{self, Shared};
use crate::sync::Mutex;
use crate::{kprintln, slot};

const FILE: &str = "FREEOS/DISKJOB.CFG";
const MIB: u64 = 1024 * 1024;
/// Сколько загрузок подряд пробовать: оборванная работа доделывается, но
/// машина не перезагружается вечно. Каждый пройденный шаг (раскладка разделов
/// стала другой) даёт попытки заново.
const TRIES: u32 = 4;

/// Что просил человек.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    /// Ужать слоты, место — разделу состояния.
    Reclaim,
    /// Сжать раздел состояния до стольких МиБ.
    ShrinkState(u64),
}

impl Job {
    fn parse(text: &str) -> Option<Self> {
        match text.split_once(' ') {
            None if text == "reclaim" => Some(Self::Reclaim),
            Some(("shrink", mib)) => mib.trim().parse().ok().map(Self::ShrinkState),
            _ => None,
        }
    }

    fn text(self) -> String {
        match self {
            Self::Reclaim => String::from("reclaim"),
            Self::ShrinkState(mib) => format!("shrink {mib}"),
        }
    }
}

/// Просьба, ждущая перезагрузки (для окна: пункт «Отменить»).
static PENDING: Mutex<Option<Job>> = Mutex::new(None);
/// Итог прошлой загрузки: скажет стол, когда человек вошёл.
static OUTCOME: Mutex<Option<(String, String)>> = Mutex::new(None);

#[must_use]
pub fn pending() -> Option<Job> {
    *PENDING.lock()
}

/// Итог строкой для журнала (`diskmgr::automount`).
#[must_use]
pub fn outcome() -> Option<String> {
    OUTCOME.lock().as_ref().map(|(title, text)| format!("{title}: {text}"))
}

/// Забрать итог (заголовок, текст); `None` — сказать нечего.
#[must_use]
pub fn take_notice() -> Option<(String, String)> {
    OUTCOME.lock().take()
}

/// Сказать человеку на столе (тем же уведомлением, что итог).
pub fn say(title: String, text: String) {
    *OUTCOME.lock() = Some((title, text));
}

/// Можно ли просить: загружен слот, он подтверждён, обновление не ждёт.
pub fn ready() -> Result<Slot, String> {
    let booted = slot::booted().ok_or("доступно только в установленной системе")?;
    if slot::update_pending() {
        return Err(String::from("обновление ждёт перезагрузки: сначала дайте ему установиться"));
    }
    match slot::state() {
        Some(state) if state.confirmed && state.active == booted && !state.recovery => Ok(booted),
        Some(_) => Err(String::from("новая версия системы ещё проверяется: повторите через минуту")),
        None => Err(String::from("запись о слотах системы не читается")),
    }
}

/// Записать просьбу; исполнится при следующей загрузке.
pub fn request(job: Job) -> Result<(), String> {
    ready()?;
    let (device, lba) = slot::esp().ok_or("системный раздел EFI не найден")?;
    let cut = CUT.lock().take().map(|cuts| format!("cut={cuts}\n")).unwrap_or_default();
    write(&device, lba, &format!("job={}\ntries={TRIES}\n{cut}", job.text()))?;
    *PENDING.lock() = Some(job);
    kprintln!("  relayout    : '{}' is scheduled for the next boot", job.text());
    Ok(())
}

pub fn cancel() -> Result<(), String> {
    if PENDING.lock().is_none() {
        return Err(String::from("отменять нечего"));
    }
    let (device, lba) = slot::esp().ok_or("системный раздел EFI не найден")?;
    write(&device, lba, "none\n")?;
    *PENDING.lock() = None;
    Ok(())
}

fn write(device: &Shared, lba: u64, text: &str) -> Result<(), String> {
    // Файл живёт в одном секторе.
    let mut end = text.len().min(500);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let text = &text[..end];
    slot::write_small(device, lba, FILE, text.as_bytes()).map_err(|err| format!("запись на раздел EFI: {err}"))
}

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))
}

fn gib(bytes: u64) -> String {
    let tenths = bytes * 10 / (1024 * MIB);
    format!("{},{} ГБ", tenths / 10, tenths % 10)
}

/// Исполнить просьбу, если она есть. Зовётся при загрузке, когда разделы
/// найдены, но ни один ещё не смонтирован. Сделав работу, перезагружает
/// машину: найденное в `found` больше не соответствует диску.
#[inline(never)]
pub fn at_boot(found: &[block::Partition], booted: Option<Slot>, safe_mode: bool) {
    let Some(booted) = booted else { return };
    let kind = if booted == Slot::A { gpt::FREEOS_ROOT_TYPE } else { gpt::FREEOS_ROOT_B_TYPE };
    let Some(root) = block::take(found, kind) else { return };
    // ESP того же диска: рядом может лежать чужая система.
    let Some(esp) = found.iter().find(|part| part.type_guid == gpt::ESP_TYPE && part.device.same(&root.device)) else { return };
    let lba = esp.first_lba;
    let mut device = root.device;
    let Some(text) = slot::read_small(&device, lba, FILE) else { return };

    if let Some(done) = field(&text, "done") {
        kprintln!("  relayout    : finished: {done}");
        *OUTCOME.lock() = Some((String::from("Диск переразмечен"), String::from(done)));
        let _ = write(&device, lba, "none\n");
        return;
    }
    if let Some(why) = field(&text, "failed") {
        kprintln!("  relayout    : failed: {why}");
        let (title, why) = match why.strip_prefix("refused ") {
            // Отказ до первой записи.
            Some(why) => ("Диск остался как был", String::from(why)),
            None => ("Работа с диском прервана", format!("Файлы целы, её можно повторить. {why}")),
        };
        *OUTCOME.lock() = Some((String::from(title), why));
        let _ = write(&device, lba, "none\n");
        return;
    }
    let Some(job) = field(&text, "job").and_then(Job::parse) else { return };
    // Раскладка изменилась с прошлой попытки — шаг пройден, счёт заново.
    let layout: String = found
        .iter()
        .filter(|part| part.device.same(&device) && (part.type_guid == gpt::FREEOS_ROOT_TYPE || part.type_guid == gpt::FREEOS_ROOT_B_TYPE || part.type_guid == gpt::FREEOS_STATE_TYPE))
        .map(|part| format!("{:x}.", part.first_lba))
        .collect();
    let tries: u32 = match field(&text, "at") {
        Some(at) if at.trim() != layout => TRIES,
        _ => field(&text, "tries").and_then(|value| value.parse().ok()).unwrap_or(0),
    };
    if safe_mode {
        kprintln!("  relayout    : '{}' waits: safe mode", job.text());
        *PENDING.lock() = Some(job);
        return;
    }
    // Слот, который ещё доказывает, что работает, трогать нельзя: запасной
    // может понадобиться прямо на следующей загрузке.
    if !slot::settled(&device, lba, booted) {
        kprintln!("  relayout    : '{}' waits: slot {} is not confirmed yet", job.text(), booted.name());
        *PENDING.lock() = Some(job);
        return;
    }
    if tries == 0 {
        let _ = write(&device, lba, "failed=Работа с диском несколько раз прерывалась на одном месте\n");
        kprintln!("  relayout    : '{}' gave up after {TRIES} interrupted attempts", job.text());
        // Сказать сразу: перезагружаться незачем, диск загружается и так.
        return at_boot(found, Some(booted), safe_mode);
    }
    let cuts = field(&text, "cut").filter(|_| slot::FAULTS_ENABLED).map(|cuts| String::from(cuts.trim()));
    let cut_line = cuts.as_ref().map(|cuts| format!("cut={cuts}\n")).unwrap_or_default();
    let keep = |rest: &str| format!("job={}\ntries={}\nat={layout}\n{cut_line}{rest}", job.text(), tries - 1);
    let was = field(&text, "was").map(|value| format!("was={value}\n")).unwrap_or_default();
    *CUT.lock() = cuts;
    kprintln!("  relayout    : '{}' starts, slot {} is running, {tries} attempt(s) left", job.text(), booted.name());

    let outcome = match job {
        Job::Reclaim => match relayout::plan(&mut device, booted) {
            // Питание пропало между последней записью таблицы и итогом: всё уже
            // сделано, осталось сказать.
            Err(relayout::Error::Refused(relayout::Refusal::Already)) if !was.is_empty() => {
                let now = found.iter().find(|part| part.type_guid == gpt::FREEOS_STATE_TYPE && part.device.same(&device)).map_or(0, |part| part.sectors * 512);
                Ok(format!("Вашим файлам теперь {}", gib(now)))
            }
            Err(err) => Err(err),
            Ok(plan) => {
                // «Было» первой попытки: после обрыва диск выглядит уже иначе.
                let was = if was.is_empty() { format!("was={}\n", plan.state_was) } else { was };
                if let Err(why) = write(&device, lba, &keep(&was)) {
                    kprintln!("  relayout    : not started: {why}");
                    return;
                }
                let first = field(&was, "was").and_then(|value| value.trim().parse().ok()).unwrap_or(plan.state_was);
                reclaim(&mut device, booted, &plan, lba).map(|()| {
                    if plan.state_grows() {
                        format!("Вашим файлам теперь {}, было {}", gib(plan.state_now), gib(first))
                    } else {
                        format!("Свободно {}: создайте там новый том", gib(plan.freed))
                    }
                })
            }
        },
        Job::ShrinkState(mib) => {
            if let Err(why) = write(&device, lba, &keep(&was)) {
                kprintln!("  relayout    : not started: {why}");
                return;
            }
            let mut screen = Screen::new("Сжатие раздела с вашими файлами");
            screen.show(0);
            match relayout::shrink_state(&mut device, mib * MIB) {
                // Второй заход после обрыва: раздел уже нужного размера.
                Err(relayout::Error::Refused(relayout::Refusal::Already)) => Ok(()),
                other => other,
            }
            .map(|()| format!("Раздел с файлами — {}, остальное свободно", gib(mib * MIB)))
        }
    };
    let line = match outcome {
        Ok(text) => format!("done={text}\n"),
        Err(err) => {
            kprintln!("  relayout    : stopped: {err}");
            let refused = if matches!(err, relayout::Error::Refused(_)) { "refused " } else { "" };
            format!("failed={refused}{err}\n")
        }
    };
    if let Err(why) = write(&device, lba, &line) {
        // Просьба осталась; второй заход увидит, что делать нечего.
        kprintln!("  relayout    : the outcome is not saved: {why}");
    }
    restart();
}

fn reclaim(device: &mut Shared, booted: Slot, plan: &Plan, lba: u64) -> Result<(), relayout::Error> {
    kprintln!(
        "  relayout    : slots {} -> {} MiB, state {} -> {} MiB",
        plan.slot_was / MIB,
        plan.slot_now / MIB,
        plan.state_was / MIB,
        plan.state_now / MIB
    );
    let started = crate::time::uptime_ms();
    let mut screen = Screen::new("Освобождение места на диске");
    let mut last = None;
    let esp = device.clone();
    let done = relayout::run(device, booted, &mut |stage, permille| {
        if last != Some(stage) {
            last = Some(stage);
            kprintln!("  relayout    : stage {stage:?}");
        }
        cut_here(&esp, lba, stage, permille);
        screen.show(match stage {
            Stage::Clone => permille * 45 / 1000,
            Stage::Copy => 45 + permille * 50 / 1000,
            Stage::SlotsSwitched => 95,
            Stage::State => 96 + permille * 4 / 1000,
        });
    });
    kprintln!("  relayout    : {} in {} ms", if done.is_ok() { "done" } else { "not finished" }, crate::time::uptime_ms().saturating_sub(started));
    done.map(|_| ())
}

/// Обрывы питания по заказу стенда: `fault cut-disk Clone:100,Copy:500,State`
/// перед просьбой (строка `cut=` в её файле; только сборка с внедрением
/// отказов). Срабатывают по одному в заказанном порядке: шаг и промилле шага.
static CUT: Mutex<Option<String>> = Mutex::new(None);

pub fn arm_cut(list: &str) -> bool {
    let known = [Stage::Clone, Stage::Copy, Stage::SlotsSwitched, Stage::State];
    let good = !list.is_empty() && list.split(',').all(|one| known.iter().any(|stage| format!("{stage:?}") == one.split(':').next().unwrap_or("")));
    *CUT.lock() = good.then(|| String::from(list));
    good
}

fn cut_here(esp: &Shared, lba: u64, stage: Stage, permille: u32) {
    if !slot::FAULTS_ENABLED {
        return;
    }
    let Some(cuts) = CUT.lock().clone() else { return };
    let (next, rest) = cuts.split_once(',').unwrap_or((&cuts, ""));
    let (name, from) = next.split_once(':').unwrap_or((next, "0"));
    if name != format!("{stage:?}") || permille < from.parse().unwrap_or(0) {
        return;
    }
    // Этот — исполнен; остальные ждут следующих загрузок.
    if let Some(text) = slot::read_small(esp, lba, FILE) {
        let kept: String = text.lines().filter(|line| !line.starts_with("cut=")).map(|line| format!("{line}\n")).collect();
        let more = if rest.is_empty() { String::new() } else { format!("cut={rest}\n") };
        let _ = write(esp, lba, &format!("{kept}{more}"));
    }
    kprintln!("  relayout    : TEST FAULT: power cut at {stage:?}, {permille} of 1000");
    restart();
}

/// Строка под полосой загрузки: что делается и сколько осталось.
struct Screen {
    title: &'static str,
    percent: u32,
}

impl Screen {
    const fn new(title: &'static str) -> Self {
        Self { title, percent: u32::MAX }
    }

    fn show(&mut self, percent: u32) {
        if percent == self.percent {
            return;
        }
        if percent / 10 != self.percent / 10 {
            kprintln!("  relayout    : {percent}%");
        }
        self.percent = percent;
        crate::console::splash_note(&format!("{} — {percent}%", self.title), "Не выключайте компьютер. Ваши файлы остаются на месте", percent * 10);
    }
}

fn restart() -> ! {
    kprintln!("  relayout    : restarting");
    crate::serial::drain_and_stop_queue();
    // SAFETY: ни один том ещё не смонтирован, всё записанное сброшено.
    unsafe { crate::arch::reboot(crate::acpi::rsdp()) };
    loop {
        core::hint::spin_loop();
    }
}
