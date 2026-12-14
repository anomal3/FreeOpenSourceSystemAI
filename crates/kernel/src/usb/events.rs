//! Изменения на шине USB (03.12): счётчик и последние события.
//!
//! # Зачем
//!
//! Подключение на ходу ядро умело и раньше — у xHCI по событию Port Status
//! Change и сверке маски портов, у EHCI и OHCI сверкой раз в полсекунды, — но
//! знал об этом только журнал. Человеку нужна карточка («Флешка подключена»,
//! «Устройство USB не опознано»), а тем, кто показывает перепись устройств, —
//! признак «шина изменилась, перечитай».
//!
//! # Кто читает
//!
//! * Стол ([`crate::ui::usbnote`]): уведомления о флешках, геймпадах и
//!   устройствах, которые система не подняла.
//! * Перепись устройств (`SYS_DEVICES`, «Диспетчер устройств») и служба
//!   драйверов `drvd` — пакет «драйверы», который ведёт другая работа:
//!   [`generation`] меняется при каждом подключении, отключении и отказе на
//!   любом контроллере (xHCI, EHCI, OHCI) и при каждом монтировании и
//!   снятии тома флешки. Читающему достаточно сравнить число с запомненным и
//!   перечитать перепись, когда оно сдвинулось, а [`since`] отдаёт, что
//!   именно случилось. Как число доедет до программ (строка переписи или свой
//!   вызов) — решает пакет переписи; здесь только ядро.
//!
//! Счётчик растёт и при загрузке: устройства, найденные первым перечислением,
//! — такие же события. Стол поэтому запоминает число при первом взгляде и
//! показывает только то, что случилось после.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::kprintln;
use crate::sync::SpinLock;

/// Что случилось.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Устройство поднято.
    Arrived,
    /// Устройство вынуто (или переткнуто — тогда за ним следует `Arrived`).
    Gone,
    /// Устройство на порту есть, а поднять его не вышло.
    Failed,
    /// Том накопителя смонтирован.
    Mounted,
    /// Том накопителя снят: накопитель вынули.
    Unmounted,
}

impl Change {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Arrived => "arrived",
            Self::Gone => "gone",
            Self::Failed => "failed",
            Self::Mounted => "mounted",
            Self::Unmounted => "unmounted",
        }
    }
}

/// Одно событие.
#[derive(Clone, Debug)]
pub struct Event {
    /// Значение [`generation`] после этого события.
    pub generation: u32,
    pub change: Change,
    /// Кто сообщил: `xhci`, `ehci`, `ohci`, `usb-storage`.
    pub source: &'static str,
    /// Что за устройство: `keyboard`, `mouse`, `keyboard+mouse`, `gamepad`,
    /// `media keys`, `storage`, `hub`, `net`, `unknown`; у отказа —
    /// `unsupported` (у устройства нет того, что ядро умеет) или `failed`
    /// (не ответило); у тома — его файловая система.
    pub kind: &'static str,
    pub vendor: u16,
    pub product: u16,
    /// Где: «root port 3», «hub 2 port 1»; у тома — точка монтирования.
    pub place: String,
    /// Подробность: у отказа — шаг и ошибка, у тома — метка.
    pub detail: String,
}

/// Сколько событий помнится.
const KEPT: usize = 32;

static GENERATION: AtomicU32 = AtomicU32::new(0);
static EVENTS: SpinLock<VecDeque<Event>> = SpinLock::new(VecDeque::new());

/// Число изменений шины с загрузки. Сдвинулось — перечитай перепись.
#[must_use]
pub fn generation() -> u32 {
    GENERATION.load(Ordering::Acquire)
}

/// Записать событие: одна строка в журнал, счётчик вперёд.
pub fn record(change: Change, source: &'static str, kind: &'static str, (vendor, product): (u16, u16), place: String, detail: String) {
    let line = alloc::format!(
        "{} {source} {kind} {vendor:04x}:{product:04x} {place}{}{detail}",
        change.name(),
        if detail.is_empty() { "" } else { ": " },
    );
    let generation = {
        let mut events = EVENTS.lock();
        let generation = GENERATION.load(Ordering::Relaxed).wrapping_add(1);
        if events.len() >= KEPT {
            events.pop_front();
        }
        events.push_back(Event { generation, change, source, kind, vendor, product, place, detail });
        // Число — последним и под тем же замком: увидевший новое значение
        // найдёт и само событие.
        GENERATION.store(generation, Ordering::Release);
        generation
    };
    // Печать — без замка: журнал идёт и в последовательный порт.
    kprintln!("  usb-events  : #{generation} {line}");
    // Перепись устройств изменилась: служба `drvd` (она ждёт поколения
    // переписи) узнаёт об этом сразу, а не обходом раз в 5 с (03.12).
    crate::devices::changed();
}

/// События после `generation` (того, что читающий видел в прошлый раз), по
/// порядку. Ушедшие из памяти теряются — помнится последних [`KEPT`].
#[must_use]
pub fn since(generation: u32) -> Vec<Event> {
    EVENTS
        .lock()
        .iter()
        .filter(|event| event.generation.wrapping_sub(generation) as i32 > 0)
        .cloned()
        .collect()
}

/// Сколько подробных строк об отказах помнится (14.12).
const FAILURES_KEPT: usize = 24;
static FAILURES: SpinLock<VecDeque<String>> = SpinLock::new(VecDeque::new());

/// Подробная строка об отказе подъёма (14.12): порт, попытка, шаг, ошибка с
/// кодом завершения, скорость, `PORTSC` до и после сброса, слот. Хранится
/// отдельно от журнала ядра (32 КиБ, быстро перезаписывается) — её
/// показывают `usb`, `dmesg usb` и забирает `bugreport usb`.
pub fn note_failure(line: String) {
    let ms = crate::time::uptime_ms();
    let line = alloc::format!("[{:>5}.{:03}] {line}", ms / 1000, ms % 1000);
    let mut failures = FAILURES.lock();
    if failures.len() >= FAILURES_KEPT {
        failures.pop_front();
    }
    failures.push_back(line);
}

/// Последние строки об отказах, старые первыми.
#[must_use]
pub fn failures() -> Vec<String> {
    FAILURES.lock().iter().cloned().collect()
}
