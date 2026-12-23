//! Слоты системы со стороны работающей системы: подтверждение и обновление.
//!
//! # Что делает ядро, а что загрузчик
//!
//! Загрузчик решает, **с чего** грузиться, и тратит попытку. Ядро отвечает на
//! другой вопрос: получилось ли. Разделение не формальное — тот, кто выбирает
//! слот, ещё ничего не знает о том, работает ли он, а тот, кто может это знать,
//! существует только потому, что выбор уже сделан.
//!
//! # Почему подтверждение позднее
//!
//! Потому что раннее не сработало бы ровно в том случае, ради которого
//! затевалось. Подтверждение, сделанное сразу после старта ядра, означает «ядро
//! стартовало» — а слот с целым ядром и разрушенным корнем стартует прекрасно и
//! оказывается системой, в которой ничего нет. Поэтому подтверждает
//! [`confirm`], и вызывается она после того, как корень смонтирован, состояние
//! найдено и сеанс запущен.
//!
//! # Почему `sysupdate` — команда оболочки, а не программа
//!
//! Потому что он работает **мимо файловой системы**: пишет образ корня прямо в
//! сектора неактивного раздела и правит FAT-том ESP, который никто не
//! монтировал. Отдать это программе значило бы отдать программе блочное
//! устройство — то есть отменить границу, ради которой существует третье
//! кольцо. Ровно по той же причине в оболочке живёт `fsck`.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicU64, Ordering};

use disk::BlockDevice as _;
use disk::gpt;
use fpk::{Blob, Header, Kind, Manifest};
use slots::{DEFAULT_TRIES, Slot, State};

use crate::block::{self, Shared};
use crate::sync::Mutex;
use crate::vfs::Node;
use crate::{fs, kprintln};

/// Что система знает о своих разделах.
///
/// Живёт статиком, потому что спрашивают об этом в трёх разных местах и в
/// разное время: подтверждение — сразу после загрузки, `sysupdate` — когда
/// человек попросит, `slots` в оболочке — когда он захочет посмотреть.
struct Layout {
    /// ESP: там запись о слотах, ядра и образы RAM-диска.
    esp: Option<(Shared, u64)>,
    /// Корневые слоты: буква, носитель, первый сектор, длина в секторах.
    roots: Vec<(Slot, Shared, u64, u64)>,
    /// С какого слота загрузились. `None` — система без слотов.
    booted: Option<Slot>,
}

static LAYOUT: Mutex<Option<Layout>> = Mutex::new(None);

/// The booted slot without the layout's lock (03.12): 0 - none, 1 - A,
/// 2 - B. The panel asks on every status refresh, and the lock is held
/// while an update writes the ESP - the desktop stood still for minutes
/// behind `sysupdate apply` (Roman, 0.9.1155 -> 0.9.1160).
static BOOTED: AtomicU8 = AtomicU8::new(0);

/// This boot is the first one(s) of a freshly written slot, not confirmed yet.
static UPDATE_BOOT: AtomicBool = AtomicBool::new(false);

/// Запомнить разметку, найденную при загрузке.
pub fn remember(found: &[block::Partition], booted: Option<Slot>) {
    BOOTED.store(
        match booted {
            Some(Slot::A) => 1,
            Some(Slot::B) => 2,
            None => 0,
        },
        Ordering::Relaxed,
    );
    remember_layout(found, booted);
    // The version of this root (`/os-release`) - for «О системе» and the
    // boot screen: after an update it is the number of the new build, and
    // the `\FREEOS\BUILD` of the ESP knows nothing about it.
    let release = installed_version();
    if let Some(version) = &release {
        crate::note_release(version);
    }
    // The first boot of a slot an update has just written: the boot screen
    // says so (03.12, like Windows' «Работа с обновлениями»).
    if let (Some(slot), Some(state)) = (booted, state()) {
        let current = release.unwrap_or_else(crate::version_text);
        if state.rolled_back || state.recovery {
            // The loader fell back (or asked the person to choose): said
            // here, early - the record is rewritten by the loader and the
            // confirmed boot looks like any other. The desktop shows the
            // notice once the person is there ([`take_notice`]).
            kprintln!("  slot        : this boot came back to the previous slot after failures");
            let (title, text) = if state.recovery {
                (
                    "Режим восстановления",
                    alloc::format!("Ни один слот системы не подтвердил запуск. Загружена версия {current} (слот {}). Ваши файлы не затронуты.", slot.name()),
                )
            } else if state.bad.is_empty() {
                (
                    "Обновление отменено",
                    alloc::format!("Новая версия не запустилась на этом компьютере. Возвращена версия {current}. Ваши файлы и настройки не затронуты."),
                )
            } else {
                (
                    "Обновление отменено",
                    alloc::format!("Версия {} не запустилась на этом компьютере. Возвращена версия {current}. Ваши файлы и настройки не затронуты.", state.bad.as_str()),
                )
            };
            *NOTICE.lock() = Some((alloc::string::String::from(title), text));
        } else if !state.confirmed && state.active == slot && state.previous != state.active {
            UPDATE_BOOT.store(true, Ordering::Relaxed);
            kprintln!("  slot        : first boot of the update {current} (slot {}), not confirmed yet", slot.name());
            crate::console::splash_caption(&alloc::format!("Установка обновления… FossAi {current}"), "Не выключайте компьютер");
        }
    }
}

/// «Обновление отменено, возвращена версия X» (или режим восстановления): ждёт
/// рабочего стола, который покажет карточку один раз.
static NOTICE: Mutex<Option<(alloc::string::String, alloc::string::String)>> = Mutex::new(None);

/// Забрать сообщение об откате (заголовок, текст); `None` — нечего сказать.
#[must_use]
pub fn take_notice() -> Option<(alloc::string::String, alloc::string::String)> {
    NOTICE.lock().take()
}

/// This boot runs an update for the first time (not confirmed when the
/// layout was read): Settings says «Обновлено до …».
#[must_use]
pub fn update_boot() -> bool {
    UPDATE_BOOT.load(Ordering::Relaxed)
}

fn remember_layout(found: &[block::Partition], booted: Option<Slot>) {
    let mut roots = Vec::new();
    for (slot, type_guid) in
        [(Slot::A, gpt::FREEOS_ROOT_TYPE), (Slot::B, gpt::FREEOS_ROOT_B_TYPE)]
    {
        if let Some(part) = block::take(found, type_guid) {
            if roots.try_reserve(1).is_err() {
                return;
            }
            roots.push((slot, part.device, part.first_lba, part.sectors));
        }
    }
    let esp = block::take(found, gpt::ESP_TYPE).map(|part| (part.device, part.first_lba));

    *LAYOUT.lock() = Some(Layout { esp, roots, booted });
}

/// С какого слота загрузились — из разметки, найденной при загрузке, без
/// чтения носителя. `None` — система без слотов (живой образ).
#[must_use]
pub fn booted() -> Option<Slot> {
    match BOOTED.load(Ordering::Relaxed) {
        1 => Some(Slot::A),
        2 => Some(Slot::B),
        _ => None,
    }
}

/// The ESP of the installed system: its device and first sector (29.11,
/// `panicdump` keeps the panic dump file there). `None` - a live system.
#[must_use]
pub fn esp() -> Option<(Shared, u64)> {
    LAYOUT.lock().as_ref()?.esp.as_ref().map(|(device, lba)| (device.clone(), *lba))
}

/// Прочитать запись о слотах с ESP.
///
/// `None` означает, что читать неоткуда или не из чего: ESP не найден, запись
/// отсутствует, обе копии испорчены. Различать эти случаи здесь не нужно —
/// различает их тот, кто печатает.
#[must_use]
pub fn state() -> Option<State> {
    // While an update writes the ESP the layout is locked for its whole
    // kernel and initrd: Settings gets the last record read instead of
    // waiting (03.12).
    if APPLYING.load(Ordering::Acquire) {
        return *LAST_STATE.lock();
    }
    let mut guard = LAYOUT.lock();
    let layout = guard.as_mut()?;
    let (device, first_lba) = layout.esp.as_mut()?;
    let state = read_state(device, *first_lba);
    *LAST_STATE.lock() = state;
    state
}

/// Слоты стоят в обратном порядке — так бывает только посреди оборванного
/// «Освободить место, занятое системой» (23.12).
fn slots_unfinished() -> bool {
    LAYOUT.lock().as_ref().is_some_and(|layout| {
        let first = |wanted: Slot| layout.roots.iter().find(|(slot, ..)| *slot == wanted).map(|(_, _, lba, _)| *lba);
        matches!((first(Slot::A), first(Slot::B)), (Some(a), Some(b)) if a > b)
    })
}

/// The slot record as last read or written (see [`state`]).
static LAST_STATE: Mutex<Option<State>> = Mutex::new(None);

fn read_state(device: &mut Shared, first_lba: u64) -> Option<State> {
    let mut volume = disk::fat32::open(device, first_lba).ok()?;
    let mut bytes = [0u8; slots::FILE_SIZE];
    let read = volume.read_file_path(device, slots::PATH_UNIX, &mut bytes).ok()?;
    if read != slots::FILE_SIZE {
        return None;
    }
    State::parse(&bytes)
}

fn write_state(device: &mut Shared, first_lba: u64, state: &State) -> Result<(), disk::Error> {
    let mut volume = disk::fat32::open(device, first_lba)?;
    let mut bytes = [0u8; slots::FILE_SIZE];
    state.write(&mut bytes);
    // Длина не меняется — значит запись идёт на место, не трогая ни FAT, ни
    // каталога. Почему это надёжнее переименования временного файла, сказано в
    // заголовке крейта `slots`.
    volume.overwrite_file_path(device, slots::PATH_UNIX, &bytes)
}

/// Записать запись и прочитать её обратно: принято только то, что разбирается в
/// то же состояние. Одна повторная попытка. Без сверки «записано» означало бы
/// «носитель не вернул ошибку».
fn write_state_verified(device: &mut Shared, first_lba: u64, state: &State) -> Result<(), Error> {
    for _ in 0..2 {
        write_state(device, first_lba, state).map_err(Error::Disk)?;
        if read_state(device, first_lba) == Some(*state) {
            return Ok(());
        }
    }
    Err(Error::WriteVerify("slot record"))
}

// ---------------------------------------------------------------------------
// Проверка здоровья новой системы (09.12) вместо подтверждения «ядро стартовало»
// ---------------------------------------------------------------------------
//
// Слот, ещё не подтверждённый, подтверждается не при старте ядра, а когда
// система показала, что работает: поднялась сессия (оболочка и планировщик),
// супервизор служб отработал, стол рисует кадры — и всё это продержалось
// `HEALTH_SOAK_MS` без перезагрузки. Не уложилась в `HEALTH_DEADLINE_MS` с
// момента старта — программный сторож (тик таймера, он жив, пока жив
// планировщик прерываний) перезагружает машину, а загрузчик уже потратил
// попытку: после `DEFAULT_TRIES` неудач он откатывается сам. Паника и так
// перезагружается (`panicdump`), так что и она считается как попытка.
//
// Чего это не ловит: наглухо зависшее ядро с мёртвым таймером (нужен аппаратный
// сторож чипсета — в `ROADMAP`-хвостах), и зависание до `slot::start_health`.

/// Сколько система должна проработать здоровой, прежде чем слот подтвердится.
///
/// В тестовой сборке (стенд гоняет цепочку сценариев на одном диске, и многие
/// из них короче пятнадцати секунд) — три секунды: иначе слот после обновления
/// не успел бы подтвердиться и растратил бы попытки.
const HEALTH_SOAK_MS: u64 = if FAULTS_ENABLED { 3_000 } else { 15_000 };
/// Через сколько мс после старта ядра без подтверждения сторож перезагружает.
const HEALTH_DEADLINE_MS: u64 = 300_000;
/// Сколько кадров стола считаются «стол жив».
const HEALTH_DESKTOP_TICKS: u32 = 3;

/// Сессия: планировщик с вытеснением и оболочка запущены.
pub const MARK_SESSION: u8 = 1;
/// Супервизор служб отработал.
pub const MARK_SERVICES: u8 = 2;

static MARKS: AtomicU8 = AtomicU8::new(0);
static DESKTOP_TICKS: AtomicU32 = AtomicU32::new(0);
/// Проверка здоровья идёт (слот не подтверждён).
static HEALTH_ON: AtomicBool = AtomicBool::new(false);
/// Когда сторож перезагружает, мс с загрузки; 0 — сторож не взведён.
static DEADLINE_MS: AtomicU64 = AtomicU64::new(0);
static SOAK_MS: AtomicU64 = AtomicU64::new(HEALTH_SOAK_MS);
static WATCHDOG_FIRED: AtomicBool = AtomicBool::new(false);

/// Отметить этап загрузки пройденным (`MARK_*`). Дёшево и всегда безопасно.
pub fn health_mark(mark: u8) {
    MARKS.fetch_or(mark, Ordering::Relaxed);
}

/// Стол отрисовал очередной тик (зовётся из `ui::tick`, в том числе на экране
/// блокировки: нужно, чтобы стол жил, а не чтобы человек вошёл).
pub fn health_desktop_tick() {
    if !HEALTH_ON.load(Ordering::Relaxed) || fault_active(FAULT_NODESKTOP) {
        return;
    }
    DESKTOP_TICKS.fetch_add(1, Ordering::Relaxed);
}

fn layout_present() -> bool {
    LAYOUT.lock().as_ref().is_some_and(|layout| layout.booted.is_some() && layout.esp.is_some())
}

fn healthy() -> bool {
    let marks = MARKS.load(Ordering::Relaxed);
    if marks & (MARK_SESSION | MARK_SERVICES) != (MARK_SESSION | MARK_SERVICES) {
        return false;
    }
    if (crate::ui::graphics() || fault_active(FAULT_NODESKTOP))
        && DESKTOP_TICKS.load(Ordering::Relaxed) < HEALTH_DESKTOP_TICKS
    {
        return false;
    }
    layout_present()
}

/// Взвести проверку здоровья, если загруженный слот ещё не подтверждён. Зовётся
/// там, где раньше подтверждалась загрузка, — и поэтому до запуска служб и
/// стола; сама проверка идёт позже, задачей `slothealth`.
///
/// `boot_slot` — код слота из hand-off (0 — система без слотов).
pub fn start_health(boot_slot: u8) {
    let Some(slot) = slots::slot_from_code(boot_slot) else { return };
    match state() {
        // Подтверждён, или активен другой слот (человек запустил старый слот
        // руками из меню): доказывать нечего.
        Some(state) if state.confirmed || state.active != slot => return,
        // Корень не смонтировался (`remember` не вызывался): подтвердить
        // нельзя, но сторож нужен — иначе зависший слот не потратит попытки.
        None | Some(_) => {}
    }
    HEALTH_ON.store(true, Ordering::Relaxed);
    load_faults(slot);
    let deadline = match FAULT_DEADLINE_S.load(Ordering::Relaxed) {
        0 => HEALTH_DEADLINE_MS,
        seconds => u64::from(seconds) * 1000,
    };
    DEADLINE_MS.store(crate::time::uptime_ms() + deadline, Ordering::Release);
    kprintln!(
        "  slot        : slot {} is not confirmed: it is confirmed after the session, services and desktop stay up for {} s; restart after {} s otherwise",
        slot.name(),
        SOAK_MS.load(Ordering::Relaxed) / 1000,
        deadline / 1000
    );
    if let Err(err) = crate::sched::spawn_daemon("slothealth", health_task) {
        kprintln!("  slot        : the health task did not start: {err}");
    }
    if fault_active(FAULT_PANIC) {
        panic!("slot fault injection: the new slot panics while booting (test build)");
    }
}

fn health_task() {
    let mut ok_since: Option<u64> = None;
    loop {
        crate::sched::sleep_ms(1_000);
        if !HEALTH_ON.load(Ordering::Relaxed) {
            return;
        }
        let now = crate::time::uptime_ms();
        if !healthy() {
            ok_since = None;
            continue;
        }
        let since = *ok_since.get_or_insert(now);
        if now.saturating_sub(since) >= SOAK_MS.load(Ordering::Relaxed) {
            if confirm_now("health check passed") {
                return;
            }
            // Запись не удалась — пробуем ещё раз через секунду; сторож
            // дожмёт, если ESP недоступен вовсе.
        }
    }
}

/// Тик таймера (из `sched::on_timer_tick`, первый процессор): истёк срок
/// проверки здоровья — перезагрузить, чтобы загрузчик посчитал попытку.
///
/// Без замков и выделений, кроме журнала: сторож обязан срабатывать и когда
/// планировщик задач и стол уже стоят.
pub fn watchdog_tick() {
    let deadline = DEADLINE_MS.load(Ordering::Relaxed);
    if deadline == 0 || crate::time::uptime_ms() < deadline {
        return;
    }
    if WATCHDOG_FIRED.swap(true, Ordering::AcqRel) {
        return;
    }
    kprintln!("  slot        : WATCHDOG: the new system did not become healthy in time (marks {:#x}, desktop ticks {}); restarting, the loader counts the attempt",
        MARKS.load(Ordering::Relaxed), DESKTOP_TICKS.load(Ordering::Relaxed));
    crate::serial::drain_and_stop_queue();
    // SAFETY: машина перезагружается сбросом; всё, что надо сохранить, на
    // диске уже сохранено или не будет (это и есть сбой).
    unsafe { crate::arch::reboot(crate::acpi::rsdp()) };
}

/// Выключение или перезагрузка по просьбе человека: слот, уже показавший
/// здоровую систему, подтверждается сразу, не дожидаясь `HEALTH_SOAK_MS`.
pub fn confirm_on_shutdown() {
    if HEALTH_ON.load(Ordering::Relaxed) && healthy() {
        let _ = confirm_now("healthy at shutdown");
    }
}

/// Подтвердить слот, с которого загрузились. `true` — подтверждён (или
/// подтверждать уже нечего), `false` — запись не удалась.
fn confirm_now(why: &str) -> bool {
    let mut guard = LAYOUT.lock();
    let Some(layout) = guard.as_mut() else { return false };
    let Some(booted) = layout.booted else { return false };
    let Some((device, first_lba)) = layout.esp.as_mut() else {
        kprintln!("  slot        : no ESP found; this boot cannot be confirmed");
        return false;
    };
    let Some(mut state) = read_state(device, *first_lba) else {
        kprintln!("  slot        : the slot record is unreadable; nothing to confirm");
        return false;
    };
    if state.active != booted {
        // Запись уже указывает на другой слот (обновление записано при
        // выключении): подтверждать чужой слот нельзя.
        kprintln!("  slot        : the record points at slot {}, not at the booted slot {}; not confirming", state.active.name(), booted.name());
        stop_health();
        return true;
    }
    if !state.confirm() {
        kprintln!("  slot        : slot {} was already confirmed", state.active.name());
        stop_health();
        return true;
    }
    match write_state_verified(device, *first_lba, &state) {
        Ok(()) => {
            kprintln!(
                "  slot        : slot {} confirmed, {} attempt(s) restored ({why})",
                state.active.name(),
                DEFAULT_TRIES
            );
            *LAST_STATE.lock() = Some(state);
            // The injected fault of a test run is spent with the first
            // confirmed boot after it (see `fault_command`).
            if FAULTS_ENABLED {
                let _ = write_small(device, *first_lba, FAULT_CFG, b"none\n");
            }
            stop_health();
            true
        }
        Err(err) => {
            kprintln!("  slot        : cannot confirm this boot: {err}");
            false
        }
    }
}

fn stop_health() {
    HEALTH_ON.store(false, Ordering::Relaxed);
    DEADLINE_MS.store(0, Ordering::Release);
}

// ---------------------------------------------------------------------------
// Отказы по заказу (только тестовые сборки)
// ---------------------------------------------------------------------------

/// Отказы включены: отладочная сборка (её гоняет стенд) или явный признак
/// `fault-inject`. В боевой сборке вся ветка вырезается компилятором.
pub const FAULTS_ENABLED: bool = cfg!(any(debug_assertions, feature = "fault-inject"));

/// Новый слот паникует при загрузке.
pub const FAULT_PANIC: u32 = 1;
/// Стол новой системы «не поднимается» (кадры не засчитываются).
pub const FAULT_NODESKTOP: u32 = 2;
/// Питание «пропадает» посреди записи образа корня при установке.
pub const FAULT_CUT_MID_IMAGE: u32 = 4;
/// Питание «пропадает» после записи всех файлов, до переключения указателя.
pub const FAULT_CUT_BEFORE_SWITCH: u32 = 8;

static FAULTS: AtomicU32 = AtomicU32::new(0);
/// Срок сторожа, секунд, если тест просит короче (0 — обычный).
static FAULT_DEADLINE_S: AtomicU32 = AtomicU32::new(0);

/// Где на ESP лежит отказ для следующего слота.
const FAULT_CFG: &str = "FREEOS/FAULT.CFG";

/// Включён ли отказ.
#[must_use]
pub fn fault_active(bit: u32) -> bool {
    FAULTS_ENABLED && FAULTS.load(Ordering::Relaxed) & bit != 0
}

/// Прочитать отказ для этого слота с ESP (`slot=B` — только для него).
fn load_faults(slot: Slot) {
    if !FAULTS_ENABLED {
        return;
    }
    let mut guard = LAYOUT.lock();
    let Some(layout) = guard.as_mut() else { return };
    let Some((device, first_lba)) = layout.esp.as_mut() else { return };
    let Ok(mut volume) = disk::fat32::open(device, *first_lba) else { return };
    let mut bytes = [0u8; 512];
    let Ok(read) = volume.read_file_path(device, FAULT_CFG, &mut bytes) else { return };
    let Ok(text) = core::str::from_utf8(&bytes[..read.min(bytes.len())]) else { return };
    let mut mine = false;
    let (mut bits, mut deadline) = (0u32, 0u32);
    for line in text.lines().map(str::trim) {
        match line {
            "panic" => bits |= FAULT_PANIC,
            "nodesktop" => bits |= FAULT_NODESKTOP,
            _ => {
                if let Some(value) = line.strip_prefix("slot=") {
                    mine = value == slot.letter();
                } else if let Some(value) = line.strip_prefix("deadline=") {
                    deadline = value.parse().unwrap_or(0);
                }
            }
        }
    }
    if mine && bits != 0 {
        FAULTS.fetch_or(bits, Ordering::Relaxed);
        FAULT_DEADLINE_S.store(deadline, Ordering::Relaxed);
        kprintln!("  slot        : TEST FAULT armed for slot {}: {} (deadline {} s)", slot.name(), text.replace('\n', " "), deadline);
    }
}

/// Записать маленький файл на ESP (как `BOOT.CFG`): место резервируется, пишется
/// один сектор, запись каталога правится в конце.
pub fn write_small(device: &Shared, first_lba: u64, name: &str, bytes: &[u8]) -> Result<(), disk::Error> {
    let mut esp = device.clone();
    let mut volume = disk::fat32::open(&mut esp, first_lba)?;
    let reservation = volume.reserve_file(&mut esp, name, bytes.len() as u64)?;
    let sector = esp.sector_size() as usize;
    let mut block = [0u8; disk::MAX_SECTOR_SIZE];
    block[..bytes.len()].copy_from_slice(bytes);
    esp.write(reservation.first_lba, &block[..sector])?;
    volume.commit_file(&mut esp, name, &reservation, bytes.len() as u64)
}

/// Прочитать маленький текстовый файл с ESP; `None` — его нет.
#[must_use]
pub fn read_small(device: &Shared, first_lba: u64, name: &str) -> Option<alloc::string::String> {
    let mut esp = device.clone();
    let mut volume = disk::fat32::open(&mut esp, first_lba).ok()?;
    let mut bytes = [0u8; 512];
    let read = volume.read_file_path(&mut esp, name, &mut bytes).ok()?;
    core::str::from_utf8(&bytes[..read.min(bytes.len())]).ok().map(alloc::string::String::from)
}

/// Слот `booted` подтверждён и он же загрузится следующим — по записи на ESP
/// (до [`remember`], пока разметка не запомнена).
#[must_use]
pub fn settled(device: &Shared, first_lba: u64, booted: Slot) -> bool {
    read_state(&mut device.clone(), first_lba).is_some_and(|state| state.confirmed && state.active == booted && !state.recovery)
}

/// Команда `fault` оболочки (только тестовые сборки):
///
/// - `fault panic [секунды]`, `fault nodesktop [секунды]` — **следующий** слот
///   (не этот) при первой же загрузке паникует / не поднимает стол; секунды —
///   короткий срок сторожа для теста;
/// - `fault cut-mid-image`, `fault cut-before-switch` — установка обновления в
///   этой загрузке «теряет питание» (мгновенный сброс) в названной точке;
/// - `fault clear` — снять всё.
pub fn fault_command(argument: &str) -> alloc::string::String {
    use alloc::string::String;
    if !FAULTS_ENABLED {
        return String::from("fault injection is not built into this kernel");
    }
    let mut words = argument.split_whitespace();
    let name = words.next().unwrap_or("");
    let seconds: u32 = words.next().and_then(|word| word.parse().ok()).unwrap_or(0);
    match name {
        "cut-mid-image" => FAULTS.fetch_or(FAULT_CUT_MID_IMAGE, Ordering::Relaxed),
        "cut-before-switch" => FAULTS.fetch_or(FAULT_CUT_BEFORE_SWITCH, Ordering::Relaxed),
        "panic" | "nodesktop" => {
            let Some(other) = booted().map(Slot::other) else {
                return String::from("fault: this system has no slots");
            };
            let mut text = alloc::format!("slot={}\n{name}\n", other.letter());
            if seconds != 0 {
                text.push_str(&alloc::format!("deadline={seconds}\n"));
            }
            let mut guard = LAYOUT.lock();
            let Some((device, first_lba)) = guard.as_mut().and_then(|layout| layout.esp.as_mut()) else {
                return String::from("fault: no ESP");
            };
            if let Err(err) = write_small(device, *first_lba, FAULT_CFG, text.as_bytes()) {
                return alloc::format!("fault: cannot write {FAULT_CFG}: {err}");
            }
            0
        }
        // 23.12: the power goes at a stage of the disk job (`relayout`).
        "cut-disk" => {
            let stage = argument.split_whitespace().nth(1).unwrap_or("");
            if !crate::relayout::arm_cut(stage) {
                return String::from("usage: fault cut-disk STAGE[:permille],... (Clone Copy SlotsSwitched State)");
            }
            0
        }
        "clear" => {
            FAULTS.store(0, Ordering::Relaxed);
            let mut guard = LAYOUT.lock();
            if let Some((device, first_lba)) = guard.as_mut().and_then(|layout| layout.esp.as_mut()) {
                let _ = write_small(device, *first_lba, FAULT_CFG, b"none\n");
            }
            0
        }
        _ => return String::from("usage: fault panic|nodesktop [seconds] | cut-mid-image | cut-before-switch | clear"),
    };
    alloc::format!("fault: {name} armed")
}

/// Питание «пропало»: мгновенный сброс без записи чего-либо ещё.
fn power_cut(point: &str) -> ! {
    kprintln!("  slot        : TEST FAULT: power cut at '{point}'");
    crate::serial::drain_and_stop_queue();
    // SAFETY: тестовый сброс; ровно то, что делает выдернутый шнур.
    unsafe { crate::arch::reboot(crate::acpi::rsdp()) };
    loop {
        core::hint::spin_loop();
    }
}

/// Строки для команды `slots` в оболочке.
///
/// Возвращает готовый текст, а не состояние: печатает оболочка, а формат
/// принадлежит этому модулю — иначе он разъедется с тем, что пишет загрузчик.
#[must_use]
pub fn describe() -> Vec<alloc::string::String> {
    let mut out = Vec::new();
    let Some(slot) = booted() else {
        out.push(alloc::format!("this system has no A/B slots"));
        return out;
    };
    out.push(alloc::format!("booted from slot {}", slot.name()));
    match state() {
        Some(state) => {
            out.push(alloc::format!(
                "active {}, previous {}, {} attempt(s) left, {}",
                state.active.name(),
                state.previous.name(),
                state.tries,
                if state.confirmed { "confirmed" } else { "NOT confirmed" }
            ));
            if !state.trying.is_empty() {
                out.push(alloc::format!("trying version {}", state.trying.as_str()));
            }
            if !state.bad.is_empty() {
                out.push(alloc::format!("last cancelled version {}", state.bad.as_str()));
            }
            if state.recovery {
                out.push(alloc::format!("RECOVERY mode: neither slot confirmed a start"));
            }
        }
        None => out.push(alloc::format!("the slot record on the ESP is unreadable")),
    }
    out
}

/// Почему обновление не удалось.
pub enum Error {
    NoSlots,
    NoFile,
    Unreadable,
    Container(fpk::Error),
    /// Контейнер не тот: в нём пакет, а не система.
    NotASystem,
    /// Образ не помещается в раздел слота.
    TooLarge { image: u64, partition: u64 },
    /// Контрольная сумма куска не сошлась.
    Corrupt(&'static str),
    /// Отказал носитель.
    Disk(disk::Error),
    /// Неактивного слота на диске нет — система размечена без второго корня.
    NoTargetSlot,
    /// Контейнер не подписан вовсе.
    Unsigned,
    /// Машина не знает ни одного доверенного ключа.
    NoKeys,
    /// Подпись не сошлась ни с одним доверенным ключом.
    BadSignature,
    /// Хеш куска не сошёлся с тем, что назван в подписанном манифесте.
    Tampered(&'static str),
    /// Версия не новее установленной.
    NotNewer { have: alloc::string::String, offered: alloc::string::String },
    /// Образ собран для другой архитектуры.
    WrongArch { image: alloc::string::String },
    /// Another update is being written right now (03.12).
    Busy,
    /// An update is already written and waits for the restart.
    AlreadyPending,
    /// A part of the container carries no SHA-256 in the signed manifest: only
    /// the CRC (which an attacker can recompute) would guard it. Refused.
    Unhashed(&'static str),
    /// What was written does not read back the same (09.12).
    WriteVerify(&'static str),
}

impl Error {
    /// The reason in words for a person (03.12): Settings and `sysupdate`
    /// show it; the kernel log keeps the English [`Display`] form.
    #[must_use]
    pub fn russian(&self) -> alloc::string::String {
        use alloc::string::String;
        let part = |what: &str| -> &'static str {
            match what {
                "root image" => "образ системы",
                "kernel" => "ядро",
                "initrd" => "образ RAM-диска",
                _ => "часть обновления",
            }
        };
        match self {
            Self::NoSlots => String::from("У этой системы нет слотов A/B — обновляется только установленная система"),
            Self::NoFile => String::from("Файл обновления не найден"),
            Self::Unreadable => String::from("Файл обновления не читается"),
            Self::Container(err) => alloc::format!("Файл обновления повреждён: {}", err.text()),
            Self::NotASystem => String::from("Это пакет программы, а не обновление системы"),
            // Работа с диском оборвалась на половине (`relayout`): слот B ужат до
            // своего содержимого, пока её не доделают.
            Self::TooLarge { .. } if slots_unfinished() => String::from(
                "Обновлению пока некуда лечь: работа с диском не закончена. Откройте «Управление дисками», нажмите «Освободить место, занятое системой» и повторите обновление. Ничего не записано; система прежняя",
            ),
            Self::TooLarge { image, partition } => alloc::format!(
                "Обновление не помещается в системный слот: образ {} МБ, слот {} МБ. Ничего не записано; система прежняя. Поможет переустановка FossAi (новая разметка даёт слоты с запасом)",
                image / (1024 * 1024),
                partition / (1024 * 1024)
            ),
            Self::Corrupt(what) => alloc::format!("Повреждена часть обновления: {}", part(what)),
            Self::Disk(err) => alloc::format!("Ошибка записи на диск: {err}"),
            Self::NoTargetSlot => String::from("На диске нет второго раздела системы для новой версии"),
            Self::Unsigned => String::from("Обновление не подписано — установка отменена"),
            Self::NoKeys => String::from("Система не знает ни одного ключа обновлений — установка отменена"),
            Self::BadSignature => String::from("Подпись обновления не подтверждена доверенным ключом"),
            Self::Tampered(what) => alloc::format!("Подпись не сходится с содержимым: {}", part(what)),
            Self::NotNewer { have, offered } => {
                alloc::format!("Установлена {have}, обновление предлагает {offered}: откат на старую версию запрещён")
            }
            Self::WrongArch { image } => alloc::format!("Обновление собрано для {image}, а этот компьютер — {ARCH}"),
            Self::Busy => String::from("Обновление уже устанавливается"),
            Self::AlreadyPending => String::from("Обновление уже скачано и будет установлено при перезагрузке"),
            Self::Unhashed(what) => alloc::format!("В подписанном описании нет хеша: {} — установка отменена", part(what)),
            Self::WriteVerify(what) => alloc::format!("После записи не сошлась проверка: {}. Прежняя версия остаётся", if *what == "slot record" { "запись о слотах" } else { part(what) }),
        }
    }
}

// ---------------------------------------------------------------------------
// Ход обновления (03.12): что видят «Параметры», «Пуск» и `sysupdate`
// ---------------------------------------------------------------------------

/// Phase of the update (`user_abi::UPDATE_PHASE_*`).
static PHASE: AtomicU8 = AtomicU8::new(user_abi::UPDATE_PHASE_IDLE);
/// The part being written: 0 the root image, 1 the kernel, 2 the initrd.
static PART: AtomicU8 = AtomicU8::new(0);
/// Bytes done and in all of the current phase.
static DONE: AtomicU64 = AtomicU64::new(0);
static TOTAL: AtomicU64 = AtomicU64::new(0);
/// An update is being written into the slot.
static APPLYING: AtomicBool = AtomicBool::new(false);
/// Words of the phase: the version offered, its size, the failure.
static INFO: Mutex<Info> = Mutex::new(Info { version: alloc::string::String::new(), size: 0, error: alloc::string::String::new(), target: None });

struct Info {
    version: alloc::string::String,
    size: u64,
    error: alloc::string::String,
    target: Option<Slot>,
}

/// What Settings shows: a snapshot of the update's progress.
#[derive(Clone, Default)]
pub struct Progress {
    pub phase: u8,
    pub part: u8,
    pub done: u64,
    pub total: u64,
    pub version: alloc::string::String,
    pub size: u64,
    pub error: alloc::string::String,
    pub target: Option<Slot>,
}

impl Progress {
    /// Per mille of the current phase.
    #[must_use]
    pub fn permille(&self) -> u32 {
        if self.total == 0 {
            return 0;
        }
        (self.done.min(self.total) * 1000 / self.total) as u32
    }
}

/// The update's progress now.
#[must_use]
pub fn progress() -> Progress {
    let info = INFO.lock();
    Progress {
        phase: PHASE.load(Ordering::Acquire),
        part: PART.load(Ordering::Relaxed),
        done: DONE.load(Ordering::Relaxed),
        total: TOTAL.load(Ordering::Relaxed),
        version: info.version.clone(),
        size: info.size,
        error: info.error.clone(),
        target: info.target,
    }
}

/// An update is written and waits for the restart (the badge on the power
/// button of «Пуск», «Обновить и перезагрузить»). Without locks: the panel
/// asks while drawing.
#[must_use]
pub fn update_pending() -> bool {
    PHASE.load(Ordering::Relaxed) == user_abi::UPDATE_PHASE_PENDING
}

/// Move to `phase`. `version`/`size` replace the remembered ones when
/// given; the failure text is kept only by [`UPDATE_PHASE_FAILED`].
pub fn set_phase(phase: u8, version: Option<&str>, size: Option<u64>, error: &str) {
    // A written update stays pending: a later «Проверить» of Settings or
    // `sysupdate check` must not hide that a restart is due.
    if PHASE.load(Ordering::Acquire) == user_abi::UPDATE_PHASE_PENDING && phase != user_abi::UPDATE_PHASE_PENDING {
        return;
    }
    let mut info = INFO.lock();
    if let Some(version) = version {
        info.version = alloc::string::String::from(version);
    }
    if let Some(size) = size {
        info.size = size;
    }
    info.error = alloc::string::String::from(error);
    DONE.store(0, Ordering::Relaxed);
    TOTAL.store(0, Ordering::Relaxed);
    PHASE.store(phase, Ordering::Release);
}

/// Bytes of the current phase (`sysupdate` downloading, the kernel writing).
pub fn set_done(done: u64, total: u64) {
    TOTAL.store(total, Ordering::Relaxed);
    DONE.store(done, Ordering::Relaxed);
}

/// A report of `sysupdate` (`SYS_UPDATE`, `UPDATE_REPORT`): `key=value`
/// lines or words separated by tabs.
pub fn report(text: &str) {
    let mut phase = None;
    let (mut version, mut size, mut done, mut total, mut error) = (None, None, None, None, "");
    for field in text.split(['\n', '\t']) {
        let Some((key, value)) = field.split_once('=') else { continue };
        let value = value.trim();
        match key.trim() {
            "phase" => {
                phase = match value {
                    "idle" => Some(user_abi::UPDATE_PHASE_IDLE),
                    "checking" => Some(user_abi::UPDATE_PHASE_CHECKING),
                    "uptodate" => Some(user_abi::UPDATE_PHASE_UPTODATE),
                    "found" => Some(user_abi::UPDATE_PHASE_FOUND),
                    "downloading" => Some(user_abi::UPDATE_PHASE_DOWNLOADING),
                    "verifying" => Some(user_abi::UPDATE_PHASE_VERIFYING),
                    "failed" => Some(user_abi::UPDATE_PHASE_FAILED),
                    _ => None,
                }
            }
            "version" => version = Some(value),
            "size" => size = value.parse().ok(),
            "done" => done = value.parse().ok(),
            "total" => total = value.parse().ok(),
            "error" => error = value,
            _ => {}
        }
    }
    // Writing and pending belong to the kernel: a report does not move them.
    if APPLYING.load(Ordering::Acquire) {
        return;
    }
    // A version that already failed to start here (the loader rolled back
    // from it, `bad` in the slot record) is not offered again: «found» for it
    // becomes «up to date» with the reason, until a newer one is out (09.12).
    let cancelled;
    if phase == Some(user_abi::UPDATE_PHASE_FOUND) {
        if let (Some(offered), Some(state)) = (version, state()) {
            if !state.bad.is_empty() && state.bad.as_str() == offered {
                cancelled = alloc::format!("Версия {offered} не запустилась на этом компьютере и была отменена; ждём следующую");
                kprintln!("  sysupdate   : {offered} is the cancelled version - not offered");
                set_phase(user_abi::UPDATE_PHASE_UPTODATE, Some(offered), None, &cancelled);
                return;
            }
        }
    }
    if let Some(phase) = phase {
        if phase != PHASE.load(Ordering::Acquire) || version.is_some() || !error.is_empty() {
            set_phase(phase, version, size, error);
            kprintln!("  sysupdate   : phase {} {}", phase_name(phase), version.unwrap_or(""));
        }
    }
    if let (Some(done), Some(total)) = (done, total) {
        set_done(done, total);
    }
}

/// The phase as a word of the log.
#[must_use]
pub const fn phase_name(phase: u8) -> &'static str {
    match phase {
        user_abi::UPDATE_PHASE_CHECKING => "checking",
        user_abi::UPDATE_PHASE_UPTODATE => "uptodate",
        user_abi::UPDATE_PHASE_FOUND => "found",
        user_abi::UPDATE_PHASE_DOWNLOADING => "downloading",
        user_abi::UPDATE_PHASE_VERIFYING => "verifying",
        user_abi::UPDATE_PHASE_WRITING => "writing",
        user_abi::UPDATE_PHASE_PENDING => "pending",
        user_abi::UPDATE_PHASE_FAILED => "failed",
        _ => "idle",
    }
}

/// The file an update task checks and stages (see [`start`]).
static JOB: Mutex<Option<Box<dyn Node>>> = Mutex::new(None);

/// Write the update from `path` in a kernel task and return at once
/// (`SYS_UPDATE`, `UPDATE_START`; «Скачать и установить» of Settings): the
/// caller polls [`progress`]. The file is opened here with `cred`, the
/// rights of the one who asked.
pub fn start(path: &str, cred: crate::vfs::perm::Credentials) -> Result<(), Error> {
    if APPLYING.load(Ordering::Acquire) {
        return Err(Error::Busy);
    }
    if update_pending() {
        return Err(Error::AlreadyPending);
    }
    let node = open_update(path, cred)?;
    *JOB.lock() = Some(node);
    set_phase(user_abi::UPDATE_PHASE_VERIFYING, None, None, "");
    if crate::sched::spawn("sysupdate", job_task).is_err() {
        JOB.lock().take();
        let err = Error::Unreadable;
        set_phase(user_abi::UPDATE_PHASE_FAILED, None, None, "Не удалось запустить установку");
        return Err(err);
    }
    Ok(())
}

fn job_task() {
    let Some(node) = JOB.lock().take() else { return };
    match run(node) {
        Ok(slot) => kprintln!("  sysupdate   : the update task finished; slot {} is written on the next restart", slot.name()),
        Err(err) => kprintln!("  sysupdate   : {err}"),
    }
}

fn open_update(path: &str, cred: crate::vfs::perm::Credentials) -> Result<Box<dyn Node>, Error> {
    match fs::resolve_as(cred, path, crate::vfs::perm::Access::READ) {
        Some(Ok(node)) => Ok(node),
        _ => Err(Error::NoFile),
    }
}

/// Для какой архитектуры собрано это ядро.
///
/// Строка та же, что пишет в манифест `xtask` (`Arch::name`), и та же, которой
/// программа обновления спрашивает индекс репозитория. Разъехавшись, они дали бы
/// отказ «это для другой машины» на своём же образе.
#[cfg(target_arch = "x86_64")]
const ARCH: &str = "x86_64";
#[cfg(target_arch = "aarch64")]
const ARCH: &str = "aarch64";

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoSlots => f.write_str("this system has no A/B slots to update"),
            Self::NoFile => f.write_str("the update file cannot be opened"),
            Self::Unreadable => f.write_str("the update file cannot be read"),
            Self::Container(err) => f.write_str(err.text()),
            Self::NotASystem => {
                f.write_str("this container holds a package, not a system; use pkg install")
            }
            Self::TooLarge { .. } if slots_unfinished() => f.write_str(
                "the update does not fit the system slot: the disk job (diskpart reclaim) is not finished; finish it and try again; nothing was written",
            ),
            Self::TooLarge { image, partition } => write!(
                f,
                "the update does not fit the system slot: the image is {image} bytes and the slot partition is only {partition}; nothing was written"
            ),
            Self::Corrupt(what) => write!(f, "the {what} in the container is damaged"),
            Self::Disk(err) => write!(f, "{err}"),
            Self::NoTargetSlot => {
                f.write_str("there is no second root partition to write the new system into")
            }
            Self::Unsigned => f.write_str("this update carries no signature; refusing it"),
            Self::NoKeys => f.write_str(
                "this system trusts no update keys (/os-keys is missing or empty); refusing",
            ),
            Self::BadSignature => {
                f.write_str("the signature does not match any key this system trusts")
            }
            Self::Tampered(what) => {
                write!(f, "the {what} does not match the hash in the signed manifest")
            }
            Self::NotNewer { have, offered } => write!(
                f,
                "this system runs {have} and the update offers {offered}; refusing to go back"
            ),
            Self::WrongArch { image } => write!(
                f,
                "this update is built for {image} and this machine is {ARCH}"
            ),
            Self::Busy => f.write_str("another update is being written right now"),
            Self::AlreadyPending => f.write_str("an update already waits for the restart"),
            Self::Unhashed(what) => write!(f, "the signed manifest has no SHA-256 for the {what}; refusing"),
            Self::WriteVerify(what) => write!(f, "the {what} does not read back as written; the previous system stays"),
        }
    }
}

/// Сколько байт переливается за один заход.
///
/// Четверть мегабайта: кучи у ядра шестнадцать мегабайт, а образ — десятки, так
/// что весь файл в памяти не удержать. Буфер на стеке был бы ещё хуже — стек
/// задачи оболочки меньше буфера.
///
/// Размер выбран по цене обращения к носителю, а не по размеру буфера: и чтение
/// контейнера, и запись в раздел идут отрезками подряд идущих блоков, и чем
/// длиннее отрезок, тем меньше запросов к диску на те же байты. С шестьюдесятью
/// четырьмя килобайтами перенос ста мегабайт в эмуляторе не укладывался в
/// отведённое стендом время.
const CHUNK: usize = 256 * 1024;

/// Применить обновление системы из контейнера: проверить и поставить в
/// ожидание перезагрузки (03.12, см. [`Staged`]); пишется оно на выходе.
///
/// Порядок шагов записи задан тем, что должно пережить выключение на каждом из них:
///
/// 1. Образ корня — в **неактивный** слот. Активный при этом работает, и
///    выключение посреди записи не стоит ничего: указатель ещё не переключён.
/// 2. Ядро и образ RAM-диска — на ESP, файлами своего слота. Тоже неактивного.
/// 3. И только теперь указатель переключается на новый слот со счётчиком
///    попыток. Это единственный шаг, который что-то меняет для следующей
///    загрузки, и он атомарен по построению (см. крейт `slots`).
pub fn apply(path: &str) -> Result<Slot, Error> {
    if APPLYING.load(Ordering::Acquire) {
        return Err(Error::Busy);
    }
    if update_pending() {
        return Err(Error::AlreadyPending);
    }
    let node = open_update(path, crate::user::session::credentials())?;
    run(node)
}

/// An update checked and waiting for the restart (03.12, Roman: «как в
/// Windows»). While the system runs nothing of it is written: the root image,
/// the kernel and the initrd go into the free slot on the black «Перезагрузка»
/// / «Завершение работы» screen ([`install_staged`] from `power::shut_down`),
/// where programs are closed and there is no desktop to freeze. Written
/// while the desktop ran, the slot froze it for minutes: the writer took the
/// disk's lock over and over and the desktop, reading a file under the lock
/// of its volume, never got its turn.
struct Staged {
    node: Box<dyn Node>,
    plan: Plan,
}

/// What [`check`] found in a container: enough to write it later.
struct Plan {
    header: Header,
    image: Blob,
    kernel: Blob,
    initrd: Blob,
    version: alloc::string::String,
    target: Slot,
}

static STAGED: Mutex<Option<Staged>> = Mutex::new(None);

/// [`apply`] of an open file, with the progress kept for Settings: one
/// update at a time; checked, it waits for the restart («pending»), refused -
/// «failed» with the reason.
fn run(node: Box<dyn Node>) -> Result<Slot, Error> {
    if APPLYING.swap(true, Ordering::AcqRel) {
        return Err(Error::Busy);
    }
    set_phase(user_abi::UPDATE_PHASE_VERIFYING, None, None, "");
    // Подпись и манифест проверены в `check`; ниже — весь контейнер целиком
    // (CRC и SHA-256 каждой части против подписанного манифеста) **до** того,
    // как обновление встанет в очередь на запись. Повреждённая или обрезанная
    // загрузка отвергается здесь, пока работает прежняя система, а не на
    // чёрном экране перезагрузки.
    let result = check(&*node).and_then(|plan| verify_container(&*node, &plan).map(|()| plan));
    APPLYING.store(false, Ordering::Release);
    match result {
        Ok(plan) => {
            let target = plan.target;
            kprintln!(
                "  sysupdate   : FossAi {} is checked and staged; it is written into slot {} on the next restart or shutdown",
                plan.version,
                target.name()
            );
            *STAGED.lock() = Some(Staged { node, plan });
            INFO.lock().target = Some(target);
            set_phase(user_abi::UPDATE_PHASE_PENDING, None, None, "");
            Ok(target)
        }
        Err(err) => {
            kprintln!("  sysupdate   : refused before any write: {err}");
            set_phase(user_abi::UPDATE_PHASE_FAILED, None, None, &err.russian());
            Err(err)
        }
    }
}

/// Прочитать три части контейнера и сверить CRC и SHA-256, ничего не записывая.
fn verify_container(node: &dyn Node, plan: &Plan) -> Result<(), Error> {
    let Plan { header, image, kernel, initrd, .. } = *plan;
    for (blob, what, base) in [
        (image, "root image", 0),
        (kernel, "kernel", image.size),
        (initrd, "initrd", image.size + kernel.size),
    ] {
        let all = image.size + kernel.size + initrd.size;
        stream(node, header.payload_offset() + blob.offset, &blob, what, |offset, chunk| {
            set_done(base + offset + chunk.len() as u64, all);
            Ok(())
        })?;
    }
    kprintln!("  sysupdate   : the whole container reads back: sizes, CRC-32 and SHA-256 match the signed manifest");
    Ok(())
}

/// The version of the update waiting for the restart, if one waits.
#[must_use]
pub fn staged_version() -> Option<alloc::string::String> {
    STAGED.lock().as_ref().map(|staged| staged.plan.version.clone())
}

/// Write the staged update into the free slot and make it the active one
/// (`power::shut_down`, before the volumes are flushed). `show` gets the
/// per mille of all of it after every piece. `None` - nothing was staged.
pub fn install_staged(show: &mut dyn FnMut(u32)) -> Option<Result<Slot, Error>> {
    let staged = STAGED.lock().take()?;
    if APPLYING.swap(true, Ordering::AcqRel) {
        *STAGED.lock() = Some(staged);
        return Some(Err(Error::Busy));
    }
    force_phase(user_abi::UPDATE_PHASE_WRITING, "");
    let started = crate::time::uptime_ms();
    let result = write_slot(&*staged.node, &staged.plan, show);
    APPLYING.store(false, Ordering::Release);
    match &result {
        Ok(slot) => {
            kprintln!(
                "  sysupdate   : FossAi {} installed into slot {} in {} s",
                staged.plan.version,
                slot.name(),
                crate::time::uptime_ms().saturating_sub(started) / 1000
            );
            force_phase(user_abi::UPDATE_PHASE_PENDING, "");
        }
        Err(err) => {
            kprintln!("  sysupdate   : the update was not installed: {err}");
            force_phase(user_abi::UPDATE_PHASE_FAILED, &err.russian());
        }
    }
    Some(result)
}

/// Move to `phase` past the «pending stays» rule of [`set_phase`]: the
/// staged update is being written now, or it failed.
fn force_phase(phase: u8, error: &str) {
    let mut info = INFO.lock();
    info.error = alloc::string::String::from(error);
    DONE.store(0, Ordering::Relaxed);
    TOTAL.store(0, Ordering::Relaxed);
    PHASE.store(phase, Ordering::Release);
}

/// Everything that can be said about a container without writing a byte:
/// signature, architecture, version, the free slot and its size.
fn check(node: &dyn Node) -> Result<Plan, Error> {
    let mut head = [0u8; fpk::HEADER_SIZE];
    read_exact(&*node, 0, &mut head)?;
    let header = Header::parse(&head).map_err(Error::Container)?;
    if header.kind != Kind::System {
        return Err(Error::NotASystem);
    }

    let mut manifest_bytes = Vec::new();
    manifest_bytes
        .try_reserve_exact(header.manifest_len as usize)
        .map_err(|_| Error::Unreadable)?;
    manifest_bytes.resize(header.manifest_len as usize, 0);
    read_exact(&*node, header.manifest_offset(), &mut manifest_bytes)?;
    let manifest = Manifest::parse(&header, &manifest_bytes).map_err(Error::Container)?;

    // --- шаг 0: кто это принёс -------------------------------------------
    //
    // Проверка стоит **до** всего остального и стоит дёшево: подписан хеш
    // заголовка и манифеста, то есть сотня-другая байт, уже прочитанных. Всё,
    // что дальше, — запись в раздел, и начинать её, не зная, чьё это, значит
    // писать себе в корень что попало.
    if !header.is_signed() {
        return Err(Error::Unsigned);
    }
    if header.signature_algorithm != fpk::SIGNATURE_ED25519 {
        return Err(Error::Container(fpk::Error::UnknownSignature(
            header.signature_algorithm,
        )));
    }
    let keys = crate::trust::keys();
    if keys.is_empty() {
        return Err(Error::NoKeys);
    }
    let digest = fpk::signed_digest(&head, &manifest_bytes);
    if !crate::trust::verifies(
        &digest,
        &header.signature[..header.signature_len as usize],
        &keys,
    ) {
        return Err(Error::BadSignature);
    }
    kprintln!(
        "  sysupdate   : signature checks out against one of {} trusted key(s)",
        keys.len()
    );

    // Архитектура. Проверка дешёвая и стоит рядом с подписью, потому что
    // отвечает на тот же вопрос — «это вообще для нас?». Подпись её не
    // заменяет: образ для другой машины бывает подписан совершенно честно, а
    // записанный в слот он даёт систему, которая не грузится. Спас бы откат, но
    // ценой перезагрузки в никуда и трёх потерянных попыток.
    if let Some(arch) = manifest.field("arch") {
        if arch != ARCH {
            return Err(Error::WrongArch { image: alloc::string::String::from(arch) });
        }
    }

    let image = manifest.blob("image").map_err(Error::Container)?;
    let kernel = manifest.blob("kernel").map_err(Error::Container)?;
    let initrd = manifest.blob("initrd").map_err(Error::Container)?;
    // Хеш каждой части обязателен: без него её охраняла бы одна CRC, которую
    // подделка пересчитывает. Подпись манифеста держит именно хеши.
    for (blob, what) in [(&image, "root image"), (&kernel, "kernel"), (&initrd, "initrd")] {
        if blob.hash.is_none() {
            return Err(Error::Unhashed(what));
        }
    }
    let version = manifest.version().unwrap_or("<unversioned>");
    if let Some(installed) = installed_version() {
        // Откат по версии запрещён: подменённое зеркало иначе возвращает машину
        // на дырявую, но **подлинно подписанную** старую версию — подпись на ней
        // настоящая, и ни один ключ такой обман не ловит.
        if !osupdate::newer(version, &installed) {
            return Err(Error::NotNewer {
                have: installed,
                offered: alloc::string::String::from(version),
            });
        }
    }
    // The version that already failed here (`bad`) is not *offered* again
    // ([`report`] turns «found» into «up to date»), but a file the person
    // chose by hand is still written: the choice is theirs (09.12).
    if let Some(state) = state() {
        if !state.bad.is_empty() && state.bad.as_str() == version {
            kprintln!("  sysupdate   : {version} failed to start here before; written because it was chosen by hand");
        }
    }

    {
        let mut info = INFO.lock();
        info.version = alloc::string::String::from(version);
        info.size = header.payload_offset() + image.size + kernel.size + initrd.size;
    }

    let (root_device, _, root_sectors, current) = free_slot()?;
    let target = current.active.other();
    let sector = u64::from(root_device.sector_size());
    let capacity = root_sectors * sector;
    if image.size > capacity {
        return Err(Error::TooLarge { image: image.size, partition: capacity });
    }
    if image.size % sector != 0 {
        // Образ обязан быть кратен сектору: иначе последний неполный сектор
        // пришлось бы дописывать нулями, то есть менять содержимое файловой
        // системы, которую мы переносим.
        return Err(Error::Corrupt("root image"));
    }
    Ok(Plan { header, image, kernel, initrd, version: alloc::string::String::from(version), target })
}

/// The free slot: its root partition (device, first sector, sectors) and the
/// slot record now. The layout is locked only for this.
fn free_slot() -> Result<(Shared, u64, u64, State), Error> {
    let mut guard = LAYOUT.lock();
    let layout = guard.as_mut().ok_or(Error::NoSlots)?;
    let booted = layout.booted.ok_or(Error::NoSlots)?;
    let (esp_device, esp_lba) = layout.esp.as_mut().ok_or(Error::NoSlots)?;
    let current = read_state(esp_device, *esp_lba).ok_or(Error::NoSlots)?;
    *LAST_STATE.lock() = Some(current);
    let target = current.active.other();
    if target == booted {
        // The active slot is already the other one: an update is written
        // and waits for the restart. A second one would go over the
        // running system (03.12: refused, not just commented).
        return Err(Error::AlreadyPending);
    }
    let (_, root_device, root_lba, root_sectors) = layout
        .roots
        .iter()
        .find(|(slot, ..)| *slot == target)
        .ok_or(Error::NoTargetSlot)?;
    Ok((root_device.clone(), *root_lba, *root_sectors, current))
}

/// Write a checked container into the free slot and switch to it (on the
/// way down, see [`Staged`]).
fn write_slot(node: &dyn Node, plan: &Plan, show: &mut dyn FnMut(u32)) -> Result<Slot, Error> {
    let Plan { header, image, kernel, initrd, ref version, target } = *plan;
    let (mut root_device, root_lba, _, current) = free_slot()?;
    if current.active.other() != target {
        return Err(Error::AlreadyPending);
    }
    INFO.lock().target = Some(target);
    kprintln!("  sysupdate   : writing FossAi {version} into slot {}", target.name());

    // --- шаг 1: образ корня в неактивный раздел ---------------------------
    let sector = u64::from(root_device.sector_size());
    // Progress over all three parts: one bar on the restart screen.
    let all = image.size + kernel.size + initrd.size;
    let mut tell = |done: u64| {
        set_done(done, all);
        show((done.min(all) * 1000 / all.max(1)) as u32);
    };
    PART.store(0, Ordering::Relaxed);
    tell(0);
    let mut since = crate::time::uptime_ms();
    stream(node, header.payload_offset() + image.offset, &image, "root image", |offset, chunk| {
        root_device
            .write(root_lba + offset / sector, chunk)
            .map_err(Error::Disk)?;
        tell(offset + chunk.len() as u64);
        if fault_active(FAULT_CUT_MID_IMAGE) && offset >= image.size / 2 {
            power_cut("mid-image");
        }
        Ok(())
    })?;
    root_device.flush().map_err(Error::Disk)?;
    // Записанное читается обратно и сверяется с подписанным манифестом: «прошивка
    // не вернула ошибку» не то же самое, что «на диске то, что отправили».
    read_back(&mut root_device, root_lba, &image, "root image")?;
    // How long each part took (03.12: ~7 min for 214 MB in QEMU).
    let took = |since: &mut u64| {
        let now = crate::time::uptime_ms();
        let spent = now.saturating_sub(*since);
        *since = now;
        spent
    };
    kprintln!("  sysupdate   : root image written, {} MiB in {} ms", image.size / (1024 * 1024), took(&mut since));

    // --- шаг 2: ядро и образ RAM-диска на ESP ------------------------------
    // The FAT volume of the ESP has other writers (the slot record, the
    // screen mode, the boot log): they all go under the layout's lock.
    let mut guard = LAYOUT.lock();
    let layout = guard.as_mut().ok_or(Error::NoSlots)?;
    let (esp_device, esp_lba) = layout.esp.as_mut().ok_or(Error::NoSlots)?;
    let mut esp = esp_device.clone();
    let esp_lba = *esp_lba;
    let mut base = image.size;
    for (part, (blob, name, what)) in [
        (kernel, kernel_name(target), "kernel"),
        (initrd, initrd_name(target), "initrd"),
    ]
    .into_iter()
    .enumerate()
    {
        PART.store(part as u8 + 1, Ordering::Relaxed);
        write_esp_file(node, &header, &mut esp, esp_lba, name, blob, what, base, &mut tell)?;
        base += blob.size;
        kprintln!("  sysupdate   : {what} written to \\{name}, {} KiB in {} ms", blob.size / 1024, took(&mut since));
    }

    // --- шаг 3: переключение указателя -------------------------------------
    if fault_active(FAULT_CUT_BEFORE_SWITCH) {
        power_cut("before the pointer switch");
    }
    let mut next = current;
    next.switch_to_new(version);
    write_state_verified(esp_device, esp_lba, &next)?;
    *LAST_STATE.lock() = Some(next);
    tell(all);
    kprintln!(
        "  sysupdate   : slot {} is now active with {} attempt(s); reboot to use it",
        next.active.name(),
        next.tries
    );
    Ok(next.active)
}

/// Имена файлов слота на ESP.
///
/// Строки, а не пути: их принимает [`disk::fat32`], который ходит по тому
/// разделителем `/`.
const fn kernel_name(slot: Slot) -> &'static str {
    match slot {
        Slot::A => "kernel-a.elf",
        Slot::B => "kernel-b.elf",
    }
}

const fn initrd_name(slot: Slot) -> &'static str {
    match slot {
        Slot::A => "initrd-a.img",
        Slot::B => "initrd-b.img",
    }
}

/// Перелить кусок контейнера в файл на ESP, не держа его в памяти целиком.
/// Запомнить на ESP, какое разрешение экрана просить у прошивки.
///
/// Записывается файл `FREEOS/DISPLAY.CFG` со строкой вида `1280x720`. Место
/// выбрано не от лени: разрешение задаётся до того, как появляется ядро, —
/// единственный, кто может об этом попросить, это загрузчик, а единственное,
/// что он читает раньше всего, — раздел, с которого сам запустился. Раздел
/// состояния (ext2) ему недоступен, а UEFI-переменные потребовали бы от ядра
/// доступа к runtime-службам прошивки.
///
/// Поэтому же выбор вступает в силу со следующей загрузки: переключить режим на
/// работающей машине нечем — GOP живёт только до `ExitBootServices`.
pub fn request_screen_mode(width: u32, height: u32) -> Result<(), alloc::string::String> {
    use core::fmt::Write as _;

    let mut text = alloc::string::String::new();
    let _ = writeln!(text, "{width}x{height}");
    let bytes = text.as_bytes();

    // Живая флешка: ESP не разобран как раздел системы, но на нём лежит
    // заранее выделенный `DISPLAY.CFG` — его переписывает `stick_log`.
    if crate::usb::stick_log::store_display(width, height) {
        crate::kprintln!("  settings    : {width}x{height} saved for the loader on the stick (\\FREEOS\\DISPLAY.CFG)");
        return Ok(());
    }
    let mut guard = LAYOUT.lock();
    let layout = guard.as_mut().ok_or_else(|| alloc::string::String::from("no ESP on this machine"))?;
    let (device, first_lba) = layout
        .esp
        .as_mut()
        .ok_or_else(|| alloc::string::String::from("no ESP on this machine"))?;

    let mut esp = device.clone();
    let esp_lba = *first_lba;
    let mut volume = disk::fat32::open(&mut esp, esp_lba).map_err(|err| alloc::format!("{err:?}"))?;
    let reservation = volume
        .reserve_file(&mut esp, DISPLAY_CFG, bytes.len() as u64)
        .map_err(|err| alloc::format!("{err:?}"))?;

    // Файл короче сектора, поэтому пишется он одним сектором с нулевым хвостом:
    // за концом файла на свежем кластере лежит то, что осталось от прежнего
    // владельца, и отдавать это прошивке незачем.
    let sector = esp.sector_size() as usize;
    let mut block = [0u8; disk::MAX_SECTOR_SIZE];
    block[..bytes.len()].copy_from_slice(bytes);
    esp.write(reservation.first_lba, &block[..sector])
        .map_err(|err| alloc::format!("{err:?}"))?;

    volume
        .commit_file(&mut esp, DISPLAY_CFG, &reservation, bytes.len() as u64)
        .map_err(|err| alloc::format!("{err:?}"))?;
    kprintln!("  display     : {width}x{height} requested for the next boot");
    Ok(())
}

/// Где на ESP лежит просьба о разрешении экрана.
const DISPLAY_CFG: &str = "FREEOS/DISPLAY.CFG";

/// Boot mode for the loader (24.11): `FREEOS/BOOT.CFG`, `verbose` - the boot
/// log on the screen instead of the logo, `normal` - the logo and the bar.
const BOOT_CFG: &str = "FREEOS/BOOT.CFG";

/// Remember on the ESP how the next boots look («Параметры →
/// Восстановление → Подробная загрузка»). Same road as
/// [`request_screen_mode`]: the loader reads it before the kernel exists.
pub fn request_boot_log(verbose: bool) -> Result<(), alloc::string::String> {
    let bytes: &[u8] = if verbose { b"verbose\n" } else { b"normal\n" };
    if crate::usb::stick_log::store_boot_cfg(verbose) {
        crate::kprintln!("  settings    : boot {} saved for the loader on the stick (\\FREEOS\\BOOT.CFG)", if verbose { "verbose" } else { "normal" });
        return Ok(());
    }
    let mut guard = LAYOUT.lock();
    let layout = guard.as_mut().ok_or_else(|| alloc::string::String::from("no ESP on this machine"))?;
    let (device, first_lba) = layout.esp.as_mut().ok_or_else(|| alloc::string::String::from("no ESP on this machine"))?;
    let mut esp = device.clone();
    let esp_lba = *first_lba;
    let mut volume = disk::fat32::open(&mut esp, esp_lba).map_err(|err| alloc::format!("{err:?}"))?;
    let reservation = volume.reserve_file(&mut esp, BOOT_CFG, bytes.len() as u64).map_err(|err| alloc::format!("{err:?}"))?;
    let sector = esp.sector_size() as usize;
    let mut block = [0u8; disk::MAX_SECTOR_SIZE];
    block[..bytes.len()].copy_from_slice(bytes);
    esp.write(reservation.first_lba, &block[..sector]).map_err(|err| alloc::format!("{err:?}"))?;
    volume.commit_file(&mut esp, BOOT_CFG, &reservation, bytes.len() as u64).map_err(|err| alloc::format!("{err:?}"))?;
    kprintln!("  settings    : boot {} saved for the loader (\\FREEOS\\BOOT.CFG)", if verbose { "verbose" } else { "normal" });
    Ok(())
}

fn write_esp_file(
    node: &dyn Node,
    header: &Header,
    esp: &mut Shared,
    esp_lba: u64,
    name: &str,
    blob: Blob,
    what: &'static str,
    base: u64,
    tell: &mut dyn FnMut(u64),
) -> Result<(), Error> {
    let mut volume = disk::fat32::open(esp, esp_lba).map_err(Error::Disk)?;
    let reservation = volume.reserve_file(esp, name, blob.size).map_err(Error::Disk)?;
    let sector = u64::from(esp.sector_size());

    // В отведённом месте последний кластер занят целиком, поэтому хвост короче
    // сектора дописывается нулями: за концом файла на свежевыделенных кластерах
    // лежит то, что осталось от прежнего владельца, и отдавать это прошивке
    // незачем.
    let mut tail = [0u8; disk::MAX_SECTOR_SIZE];
    stream(node, header.payload_offset() + blob.offset, &blob, what, |offset, chunk| {
        let mut written = 0usize;
        while written < chunk.len() {
            let left = chunk.len() - written;
            let lba = reservation.first_lba + (offset + written as u64) / sector;
            if left as u64 >= sector {
                let whole = (left as u64 / sector * sector) as usize;
                esp.write(lba, &chunk[written..written + whole]).map_err(Error::Disk)?;
                written += whole;
            } else {
                tail[..left].copy_from_slice(&chunk[written..]);
                tail[left..sector as usize].fill(0);
                esp.write(lba, &tail[..sector as usize]).map_err(Error::Disk)?;
                written += left;
            }
        }
        tell(base + offset + chunk.len() as u64);
        Ok(())
    })?;

    volume
        .commit_file(esp, name, &reservation, blob.size)
        .map_err(Error::Disk)?;
    // The file is read back from its sectors and checked against the signed
    // manifest: a torn or misplaced write must not become a slot.
    read_back(esp, reservation.first_lba, &blob, what)
}

/// Read `blob.size` bytes back from `first_lba` and check CRC-32 and SHA-256
/// against the manifest (09.12).
fn read_back(device: &mut Shared, first_lba: u64, blob: &Blob, what: &'static str) -> Result<(), Error> {
    let sector = u64::from(device.sector_size());
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(CHUNK).map_err(|_| Error::Unreadable)?;
    buffer.resize(CHUNK, 0);
    let mut crc = fpk::CRC32_INIT;
    let mut hasher = fpk::Hasher::new();
    let mut done = 0u64;
    while done < blob.size {
        let want = (blob.size - done).min(CHUNK as u64);
        let whole = (want.div_ceil(sector) * sector) as usize;
        device.read(first_lba + done / sector, &mut buffer[..whole]).map_err(Error::Disk)?;
        let chunk = &buffer[..want as usize];
        crc = fpk::crc32_update(crc, chunk);
        hasher.update(chunk);
        done += want;
        crate::sched::yield_now();
    }
    if crc != blob.crc || blob.hash.is_some_and(|expected| hasher.finish() != expected) {
        return Err(Error::WriteVerify(what));
    }
    Ok(())
}

/// Прочитать кусок контейнера по частям, проверяя сумму, и отдать каждую часть
/// потребителю.
///
/// Сумма считается **по дороге**, а не после записи, и это не экономия чтения:
/// прочитать образ второй раз с того же носителя означало бы проверить не то,
/// что записано, а то, что прочиталось второй раз.
///
/// Порция всегда кратна сектору, кроме последней: иначе вызывающий, пишущий
/// секторами, был бы вынужден собирать их из двух порций.
fn stream(
    node: &dyn Node,
    mut offset: u64,
    blob: &Blob,
    what: &'static str,
    mut sink: impl FnMut(u64, &[u8]) -> Result<(), Error>,
) -> Result<(), Error> {
    let size = blob.size;
    let expected = blob.crc;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(CHUNK).map_err(|_| Error::Unreadable)?;
    buffer.resize(CHUNK, 0);

    let mut done = 0u64;
    let mut crc = fpk::CRC32_INIT;
    // Хеш считается по той же дороге, что и сумма: второй проход по образу
    // означал бы прочитать семьдесят мегабайт дважды — то есть удвоить самую
    // долгую операцию системы ради того, что помещается в тот же цикл.
    let mut hasher = fpk::Hasher::new();
    while done < size {
        let want = (size - done).min(CHUNK as u64) as usize;
        let read = node.read_at(offset, &mut buffer[..want]).map_err(|_| Error::Unreadable)?;
        if read == 0 {
            return Err(Error::Unreadable);
        }
        let chunk = &buffer[..read];
        crc = fpk::crc32_update(crc, chunk);
        hasher.update(chunk);
        sink(done, chunk)?;
        done += read as u64;
        offset += read as u64;
        // Give the processor away between pieces (03.12): the desktop and
        // the terminal stay alive while the slot is written.
        crate::sched::yield_now();
    }

    // Сумма проверяется первой: она ловит порчу и обрыв, и её отказ значит
    // «файл повреждён», а не «файл подменили». Разные слова — разные действия.
    if crc != expected {
        return Err(Error::Corrupt(what));
    }
    if let Some(expected) = blob.hash {
        if hasher.finish() != expected {
            return Err(Error::Tampered(what));
        }
    }
    Ok(())
}

/// Версия, с которой машина работает сейчас, — из `/os-release` её образа.
fn installed_version() -> Option<alloc::string::String> {
    let Some(Ok((bytes, _))) = fs::read("/os-release", 4096) else {
        return None;
    };
    let text = core::str::from_utf8(&bytes).ok()?;
    for line in text.lines() {
        if let Some(value) = line.trim().strip_prefix("version=") {
            return Some(alloc::string::String::from(value.trim()));
        }
    }
    None
}

/// Прочитать ровно столько, сколько просили.
fn read_exact(node: &dyn Node, offset: u64, out: &mut [u8]) -> Result<(), Error> {
    let mut filled = 0usize;
    while filled < out.len() {
        let read = node
            .read_at(offset + filled as u64, &mut out[filled..])
            .map_err(|_| Error::Unreadable)?;
        if read == 0 {
            return Err(Error::Unreadable);
        }
        filled += read;
    }
    Ok(())
}

/// Заглушка, чтобы `Box<dyn Node>` не тянул за собой лишнего импорта.
const _: fn() = || {
    let _: Option<Box<dyn Node>> = None;
};
