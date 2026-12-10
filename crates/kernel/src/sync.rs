//! Примитивы синхронизации ядра.
//!
//! # Почему обычного спинлока недостаточно
//!
//! Ядро само себя прерывает. Обработчик таймера исполняется в контексте того
//! кода, который он прервал, и если тот держал спинлок, а обработчику нужен
//! тот же лок — ждать освобождения будет некому: держатель не продолжится,
//! пока не завершится обработчик. Взаимная блокировка на одном процессоре, без
//! всякой многоядерности.
//!
//! Поэтому [`SpinLock::lock`] запрещает прерывания **до** захвата и возвращает
//! их в прежнее состояние при освобождении. Именно в прежнее, а не «включает»:
//! вложенный захват не должен разрешать прерывания раньше, чем отпустит внешний.
//!
//! # Что изменилось, когда процессоров стало несколько (фаза 43)
//!
//! Запрет прерываний защищает от обработчика **на своём** процессоре и ни от
//! чего — на соседнем. Сам захват от этого не пострадал: он и раньше был
//! атомарной операцией, а не надеждой на однопоточность. Пострадало другое —
//! смысл занятого лока.
//!
//! Пока процессор был один, занятый лок в обработчике означал ровно одно: его
//! держит прерванный код, то есть мы сами, и ждать некого. На этом рассуждении
//! стояли все `try_lock` ядра: вывод в serial писал мимо лока, очередь ввода
//! роняла клавишу, пул кадров объявлял повторный вход. На двух процессорах
//! занятый лок чаще всего означает соседа, который отпустит его через
//! микросекунду, — и те же решения превращаются в разорванные строки журнала,
//! потерянные нажатия и панику на ровном месте.
//!
//! Поэтому лок помнит **номер процессора**, который его держит, и `try_lock`
//! отказывает только тогда, когда это мы. Держит сосед — ждём, как `lock`.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// Сколько [`SpinLock`] держит каждый процессор (фаза 71h). Отказ страницы в
/// ядре разбирается как отказ программы (копия разделённой страницы) только
/// там, где ни одного не держит: разбор берёт локи и может уснуть.
static SPIN_HELD: [AtomicU32; crate::smp::MAX_CPUS] = [const { AtomicU32::new(0) }; crate::smp::MAX_CPUS];

/// Держит ли этот процессор хоть один [`SpinLock`]. Звать с запрещёнными
/// прерываниями — иначе ответ может относиться к соседнему процессору.
pub fn spin_held() -> bool {
    spin_held_count() != 0
}

/// Сколько [`SpinLock`] держит этот процессор — для строки журнала о
/// неразобранном отказе ядра (20.11.2026): число больше разумного значит, что
/// счёт разошёлся (лок взят на одном процессоре, отпущен на другом).
pub fn spin_held_count() -> u32 {
    SPIN_HELD[crate::smp::cpu()].load(Ordering::Relaxed)
}

/// Где этот процессор взял последний [`SpinLock`] (`&'static Location`,
/// 0 — ещё нигде) — для сторожа [`check_switch`].
static LAST_TAKEN: [AtomicUsize; crate::smp::MAX_CPUS] = [const { AtomicUsize::new(0) }; crate::smp::MAX_CPUS];

/// Where each CPU took the outermost [`SpinLock`] it holds now, that is
/// where its current interrupts-off stretch began (`&'static Location`, 0 -
/// none). For the TLB shootdown diagnostics (G2): a CPU slow to answer
/// names the place that keeps it deaf.
static IRQ_OFF_AT: [AtomicUsize; crate::smp::MAX_CPUS] = [const { AtomicUsize::new(0) }; crate::smp::MAX_CPUS];

/// `without_interrupts` marks its own stretch (`at` - a `&'static Location`
/// as an address, 0 - ended). Interrupts must be off.
#[inline]
pub fn mark_irq_off(at: usize) {
    if let Some(cell) = IRQ_OFF_AT.get(crate::smp::cpu()) {
        cell.store(at, Ordering::Relaxed);
    }
}

/// `file:line` of the spin lock (or `without_interrupts`) that keeps `cpu`
/// with interrupts off right now, or `None` (interrupts on, or off for
/// another reason: an interrupt handler, the task switch).
#[must_use]
pub fn irq_off_site(cpu: usize) -> Option<&'static core::panic::Location<'static>> {
    let at = IRQ_OFF_AT.get(cpu)?.load(Ordering::Relaxed);
    // SAFETY: only `&'static Location` values are stored there.
    (at != 0).then(|| unsafe { &*(at as *const core::panic::Location<'static>) })
}

/// Первое переключение задач с удержанным [`SpinLock`]: `(процессор, счёт,
/// место последнего захвата)`; процессор `usize::MAX` — не было.
static SWITCH_HELD: [AtomicUsize; 3] = [AtomicUsize::new(usize::MAX), AtomicUsize::new(0), AtomicUsize::new(0)];

/// Сторож счёта удерживаемых спинлоков (20.11.2026): к переключению задач
/// процессор не держит ни одного (планировщик берёт свой после этой
/// проверки). Задача, уснувшая с локом, отпустит его на другом процессоре —
/// счёт разойдётся навсегда, и [`spin_held`] на обоих будет «держит»: отказ
/// ядра по памяти программы там больше не разбирается. Печатать отсюда нельзя
/// (лок мог быть замком вывода) — запоминается первый случай, а строку пишет
/// разбор отказа ([`switch_held_report`]). Прерывания запрещены вызывающим.
pub fn check_switch() {
    let cpu = crate::smp::cpu();
    let held = SPIN_HELD[cpu].load(Ordering::Relaxed);
    if held != 0
        && SWITCH_HELD[0].compare_exchange(usize::MAX, cpu, Ordering::Relaxed, Ordering::Relaxed).is_ok()
    {
        SWITCH_HELD[1].store(held as usize, Ordering::Relaxed);
        SWITCH_HELD[2].store(LAST_TAKEN[cpu].load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

/// Строка о первом переключении задач с удержанным спинлоком, если такое было.
pub fn switch_held_report() -> Option<alloc::string::String> {
    let cpu = SWITCH_HELD[0].load(Ordering::Relaxed);
    if cpu == usize::MAX {
        return None;
    }
    let at = SWITCH_HELD[2].load(Ordering::Relaxed);
    let place = if at == 0 {
        alloc::string::String::from("?")
    } else {
        // SAFETY: туда пишут только `&'static Location` из `SpinLock::lock`.
        let location = unsafe { &*(at as *const core::panic::Location<'static>) };
        alloc::format!("{}:{}", location.file(), location.line())
    };
    Some(alloc::format!(
        "cpu {cpu} switched tasks holding {} spin lock(s), last taken at {place}",
        SWITCH_HELD[1].load(Ordering::Relaxed)
    ))
}

/// Глобальная переменная, к которой обращаются через сырой указатель.
///
/// Оставлен для состояния, к которому обращается только код запуска — до того,
/// как появились прерывания и задачи. Для всего остального нужен [`SpinLock`]:
/// допущение «исполнение однопоточное, прерывания запрещены» перестало быть
/// верным с Phase 3.
///
/// Потребитель остался один — арх-слой x86-64 (GDT, TSS и стеки IST), поэтому
/// на AArch64 тип целиком мёртв. Глушим предупреждение здесь: разводить его по
/// `cfg` значило бы вписать в общий примитив синхронизации знание о том, какая
/// архитектура им сегодня пользуется.
#[allow(dead_code)]
pub struct Racy<T> {
    cell: UnsafeCell<T>,
}

// SAFETY: тип не раздаёт `&mut` автоматически — наружу выходит только сырой
// указатель, разыменование которого уже требует `unsafe` и обоснования на
// месте использования. Обязанность не допускать гонок лежит на вызывающем.
unsafe impl<T> Sync for Racy<T> {}

impl<T> Racy<T> {
    pub const fn new(value: T) -> Self {
        Self { cell: UnsafeCell::new(value) }
    }

    /// Указатель на содержимое. Безопасен сам по себе; опасно разыменование.
    pub const fn get(&self) -> *mut T {
        self.cell.get()
    }
}

/// Взаимное исключение через активное ожидание, с запретом прерываний на время
/// удержания.
///
/// Ожидание активное намеренно: блокировать задачу негде — планировщик сам
/// защищён этим же типом, и попытка уснуть внутри лока была бы рекурсией.
/// Критические секции здесь короткие ровно поэтому.
pub struct SpinLock<T> {
    /// Номер процессора, который держит лок, либо [`FREE`].
    ///
    /// Одно слово на оба вопроса — «занят ли» и «кем», — и это не экономия. Два
    /// отдельных атомика читались бы вразнобой: «занят» от одного захвата,
    /// «кем» от следующего, и `try_lock` принял бы соседа за себя.
    owner: AtomicUsize,
    value: UnsafeCell<T>,
}

/// Лок никем не занят. Номера процессора с таким значением не бывает.
const FREE: usize = usize::MAX;

// SAFETY: доступ к `value` возможен только через `SpinGuard`, который выдаётся
// после успешного захвата `owner` и существует в единственном экземпляре.
unsafe impl<T: Send> Sync for SpinLock<T> {}
unsafe impl<T: Send> Send for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(value: T) -> Self {
        Self { owner: AtomicUsize::new(FREE), value: UnsafeCell::new(value) }
    }

    /// Занят ли лок сейчас (для счёта ожиданий, 20.11) — ответ устаревает
    /// сразу же, полагаться на него для захвата нельзя.
    pub fn is_locked(&self) -> bool {
        self.owner.load(Ordering::Relaxed) != FREE
    }

    /// Захватить лок, дождавшись освобождения.
    ///
    /// `#[track_caller]` — ради замера глухоты (см. [`crate::latency`]): место,
    /// где взят самый долгий лок, должно называть вызывающего, а не эту строку.
    #[must_use = "лок освобождается при уничтожении охранника; проигнорировать его значит сразу же отпустить"]
    #[track_caller]
    pub fn lock(&self) -> SpinGuard<'_, T> {
        // Прерывания запрещаются до захвата, а не после: иначе между этими
        // двумя действиями остаётся окно, в котором обработчик застаёт лок
        // уже занятым и упирается в вечное ожидание.
        let irq_was_enabled = crate::arch::interrupts::enabled();
        crate::arch::interrupts::disable();
        // Отсчёт — с запрета, а не с захвата: ожидание соседа машина проводит
        // такой же глухой, как и само удержание.
        let since = if irq_was_enabled { crate::latency::start() } else { 0 };

        // Номер спрашивается после запрета прерываний: до него задачу могли бы
        // перенести на другой процессор, и лок запомнил бы чужой номер.
        let me = crate::smp::cpu();
        while self
            .owner
            .compare_exchange_weak(FREE, me, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            // Пока лок занят, читаем обычной загрузкой, не пытаясь занять шину
            // атомарной операцией на каждом витке.
            while self.owner.load(Ordering::Relaxed) != FREE {
                // Interrupts are off while we spin: answer TLB shootdown
                // requests here, or their sender waits for us as long as
                // the holder keeps the lock (G2: 14-54 ms shootdown waits
                // on the game, CPUs spinning on the scheduler lock).
                crate::arch::smp::serve_while_spinning(me);
                core::hint::spin_loop();
            }
        }
        SPIN_HELD[me].fetch_add(1, Ordering::Relaxed);
        let at = core::panic::Location::caller();
        LAST_TAKEN[me].store(core::ptr::from_ref(at) as usize, Ordering::Relaxed);
        if irq_was_enabled {
            IRQ_OFF_AT[me].store(core::ptr::from_ref(at) as usize, Ordering::Relaxed);
        }

        SpinGuard { lock: self, irq_was_enabled, since, at }
    }

    /// One attempt, no waiting (hw-log15, hrsleep): `None` if anybody holds
    /// the lock. For interrupt handlers that must not spin behind a holder
    /// (a timer interrupt on several CPUs waiting for the scheduler lock
    /// slowed the whole machine to a crawl under QEMU).
    #[track_caller]
    pub fn try_lock_once(&self) -> Option<SpinGuard<'_, T>> {
        let irq_was_enabled = crate::arch::interrupts::enabled();
        crate::arch::interrupts::disable();
        let since = if irq_was_enabled { crate::latency::start() } else { 0 };
        let at = core::panic::Location::caller();
        let me = crate::smp::cpu();
        if self.owner.compare_exchange(FREE, me, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            SPIN_HELD[me].fetch_add(1, Ordering::Relaxed);
            LAST_TAKEN[me].store(core::ptr::from_ref(at) as usize, Ordering::Relaxed);
            if irq_was_enabled {
                IRQ_OFF_AT[me].store(core::ptr::from_ref(at) as usize, Ordering::Relaxed);
            }
            return Some(SpinGuard { lock: self, irq_was_enabled, since, at });
        }
        if irq_was_enabled {
            crate::arch::interrupts::enable();
        }
        None
    }

    /// Захватить лок, если его не держит **этот же** процессор.
    ///
    /// `None` означает ровно одно: лок занят кодом, который мы прервали, и
    /// дождаться его нельзя — он не продолжится, пока не закончим мы. Так бывает
    /// в обработчике отказа, который обязан напечатать диагностику, даже если
    /// отказал сам вывод.
    ///
    /// Лок, занятый **соседним** процессором, `None` не даёт: сосед отпустит
    /// его сам, и ожидание здесь такое же законное, как в [`Self::lock`]. До
    /// фазы 43 этого различия не было, и занятый лок всегда означал «мы сами» —
    /// см. заголовок модуля.
    #[track_caller]
    pub fn try_lock(&self) -> Option<SpinGuard<'_, T>> {
        let irq_was_enabled = crate::arch::interrupts::enabled();
        crate::arch::interrupts::disable();
        let since = if irq_was_enabled { crate::latency::start() } else { 0 };
        let at = core::panic::Location::caller();

        let me = crate::smp::cpu();
        loop {
            match self.owner.compare_exchange_weak(
                FREE,
                me,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    SPIN_HELD[me].fetch_add(1, Ordering::Relaxed);
                    LAST_TAKEN[me].store(core::ptr::from_ref(at) as usize, Ordering::Relaxed);
                    if irq_was_enabled {
                        IRQ_OFF_AT[me].store(core::ptr::from_ref(at) as usize, Ordering::Relaxed);
                    }
                    return Some(SpinGuard { lock: self, irq_was_enabled, since, at });
                }
                Err(holder) if holder == me => {
                    // Захват не удался — состояние прерываний надо вернуть,
                    // иначе неудачная попытка молча оставила бы их запрещёнными.
                    if irq_was_enabled {
                        crate::arch::interrupts::enable();
                    }
                    return None;
                }
                // Держит сосед, либо слабое сравнение отказало впустую.
                Err(_) => {
                    crate::arch::smp::serve_while_spinning(me);
                    core::hint::spin_loop();
                }
            }
        }
    }
}

/// Доступ к содержимому [`SpinLock`] на время удержания.
pub struct SpinGuard<'a, T> {
    lock: &'a SpinLock<T>,
    /// Были ли прерывания разрешены до захвата. Восстанавливается как было —
    /// вложенный захват не должен разрешать их раньше времени.
    irq_was_enabled: bool,
    /// Когда закрылись прерывания, по счётчику процессора; ноль — не мерить
    /// (вложенный захват или планировщик ещё не запущен).
    since: u64,
    /// Кто взял лок.
    at: &'static core::panic::Location<'static>,
}

impl<T> Deref for SpinGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: охранник существует только при удержанном локе, поэтому
        // других ссылок на значение сейчас нет.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: см. `Deref`; `&mut self` охранника гарантирует, что и вторая
        // ссылка из этого же охранника не возникнет.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        // Порядок обратный захвату: сначала отпустить лок, потом вернуть
        // прерывания. Иначе обработчик успел бы прийти на ещё удерживаемый лок.
        // Счёт снимается с того процессора, что брал лок (он записан в
        // `owner`), а не с текущего (20.11.2026): уснувшая с локом задача
        // (ошибка, которую ловит [`check_switch`]) отпускает его на другом
        // процессоре — и прежде счёт расходился у обоих навсегда.
        let taken_on = self.lock.owner.load(Ordering::Relaxed);
        SPIN_HELD[taken_on.min(crate::smp::MAX_CPUS - 1)].fetch_sub(1, Ordering::Relaxed);
        self.lock.owner.store(FREE, Ordering::Release);
        if self.irq_was_enabled {
            IRQ_OFF_AT[taken_on.min(crate::smp::MAX_CPUS - 1)].store(0, Ordering::Relaxed);
            crate::latency::irq_off_ended(self.since, self.at);
            crate::arch::interrupts::enable();
        }
    }
}

/// Взаимное исключение, которое останавливает **задачу**, а не машину.
///
/// # Зачем понадобился второй примитив
///
/// [`SpinLock`] запрещает прерывания на всё время удержания, и для короткой
/// критической секции это правильно: обработчик прерывания, которому нужен тот
/// же лок, иначе повесил бы систему. Но той же ценой платят и длинные секции — а
/// они появились: перерисовка окна в отладочной сборке идёт под локом
/// композитора десятки миллисекунд, а правка ext2 — это десятки обращений к
/// диску, каждое со ожиданием устройства.
///
/// Пока такая секция держится, машина глуха. Не идёт таймер: локальный APIC и
/// GIC копят по одному прерыванию на вектор, и лишние тики теряются, а с ними
/// уезжает и время, и кванты. Не вычитывается UART: у PL011 приёмный FIFO 32
/// байта, и всё, что пришло сверх, теряется молча — серийная линия, единственный
/// внешний канал диагностики, начинает рвать команды посередине. И не работает
/// вытеснение, ради которого затевалась Phase 13b.
///
/// Этот тип прерывания не трогает. Задача, не сумевшая захватить лок, уходит в
/// состояние [`crate::sched::Wait::Lock`], а отпускающий её будит. Всё
/// остальное — таймер, ввод, другие задачи — работает как обычно.
///
/// # Чего им нельзя защищать
///
/// Всё, к чему обращается обработчик прерывания. Обработчик не имеет права
/// заблокироваться — ему негде: он исполняется в контексте прерванной задачи, и
/// «уснуть» означало бы усыпить её вместо себя. Такое состояние по-прежнему
/// защищает [`SpinLock`], и это не временное решение, а разделение по существу:
/// одно защищает данные от **прерывания**, другое — от **другой задачи**.
///
/// # Правило вложенности, нарушение которого вешает систему
///
/// Взяв [`SpinLock`], **нельзя** пытаться взять [`Mutex`]: прерывания запрещены,
/// значит держатель мьютекса не получит процессора и не отпустит его никогда.
/// Обратный порядок безопасен. Поэтому цепочки локов переводятся целиком, а не
/// по одному звену: вывод оболочки → композитор → файловая система.
/// `repr(C)` и владелец первым полем — ради сторожа замков
/// (`sched::lock_watch_task`): он знает только адрес замка, на котором спит
/// задача, и читает владельца по нему, не зная `T`.
#[repr(C)]
pub struct Mutex<T> {
    /// Слот задачи-владельца плюс один; ноль — свободен (диагностика).
    owner: core::sync::atomic::AtomicUsize,
    /// Где взят: `&'static Location` захватившего вызова (диагностика).
    site: core::sync::atomic::AtomicUsize,
    /// Сколько задач собирается уснуть или спит на этом замке (фаза 74):
    /// без ждущих освобождение не трогает планировщик. Раньше каждое
    /// освобождение брало общий замок планировщика и обходило все задачи —
    /// с десятками потоков Rider процессоры толпились на нём, и окно Rider
    /// рисовалось минутами.
    waiters: core::sync::atomic::AtomicUsize,
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: доступ к `value` возможен только через `MutexGuard`, который выдаётся
// после успешного захвата `locked` и существует в единственном экземпляре.
unsafe impl<T: Send> Sync for Mutex<T> {}
unsafe impl<T: Send> Send for Mutex<T> {}

/// Сколько наносекунд [`Mutex::lock`] ждёт занятый лок в цикле, прежде чем
/// уснуть (20.11; `mutexspin МКС` в оболочке, 0 — сразу спать, как раньше).
pub static MUTEX_SPIN_NS: AtomicU64 = AtomicU64::new(20_000);
/// Сколько раз лок достался в цикле, без сна (`perf-diag`).
pub static MUTEX_SPIN_WINS: AtomicU64 = AtomicU64::new(0);

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Self {
        Self { owner: core::sync::atomic::AtomicUsize::new(0), site: core::sync::atomic::AtomicUsize::new(0), waiters: core::sync::atomic::AtomicUsize::new(0), locked: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    /// Захватить лок, уснув, если он занят.
    #[must_use = "лок освобождается при уничтожении охранника; проигнорировать его значит сразу же отпустить"]
    #[track_caller]
    pub fn lock(&self) -> MutexGuard<'_, T> {
        let site = core::panic::Location::caller() as *const core::panic::Location<'static> as usize;
        loop {
            if self
                .locked
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                self.owner.store(crate::sched::running_slot() + 1, Ordering::Relaxed);
                self.site.store(site, Ordering::Relaxed);
                return MutexGuard { lock: self };
            }

            // Лок занят. Сначала — короткое ожидание в цикле (20.11): замок
            // программы держат микросекунды, а сон и пробуждение через
            // планировщик стоят его общего замка дважды и переключения. На
            // игре под Wine (16 потоков на один процесс) `wake_lock` был самым
            // частым ждущим замка планировщика (perf-diag `sched lock waited`).
            if self.spin_until_free() {
                self.owner.store(crate::sched::running_slot() + 1, Ordering::Relaxed);
                self.site.store(site, Ordering::Relaxed);
                return MutexGuard { lock: self };
            }
            // Лок занят. Засыпаем — но проверку «а не освободился ли он»
            // выполняет планировщик под своим локом, и это закрывает гонку
            // целиком. Держатель мьютекса может отпустить его в любой миг — на
            // соседнем процессоре ничто ему не мешает, — но будит он ждущих под
            // тем же локом планировщика и **после** того, как снял флаг. Значит,
            // освобождение между нашей проверкой и засыпанием либо увидит
            // проверка, либо застанет нас уже спящими: потерянного пробуждения
            // не бывает ни на одном процессоре, ни на нескольких.
            // Счёт ждущих — до проверки: освобождающий снимает флаг и потом
            // читает счёт (оба `SeqCst`), так что либо он увидит нас и
            // разбудит, либо мы увидим замок свободным и спать не ляжем.
            self.waiters.fetch_add(1, Ordering::SeqCst);
            crate::sched::block_on_lock(self.address(), || {
                !self.locked.load(Ordering::SeqCst)
            });
            self.waiters.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Занят ли замок сейчас — ответ устаревает сразу. Стол по нему решает,
    /// отложить ли работу с томом на следующий кадр, а не спать на замке,
    /// который держит долгая запись (09.12).
    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::Relaxed)
    }

    /// Take the lock only if it is free right now, never sleeping (29.11):
    /// the panic dump reaches the disk through the shared device lock, and
    /// in the panic handler there is nobody to wake a sleeper.
    #[track_caller]
    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        let site = core::panic::Location::caller() as *const core::panic::Location<'static> as usize;
        self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).ok()?;
        self.owner.store(crate::sched::running_slot() + 1, Ordering::Relaxed);
        self.site.store(site, Ordering::Relaxed);
        Some(MutexGuard { lock: self })
    }

    /// Подождать в цикле до [`MUTEX_SPIN_NS`], пока лок освободится, и
    /// занять его. `false` — не дождались (или процессор один: держатель не
    /// отпустит, пока мы крутимся).
    fn spin_until_free(&self) -> bool {
        let budget = MUTEX_SPIN_NS.load(Ordering::Relaxed);
        if budget == 0 || crate::smp::online() <= 1 {
            return false;
        }
        let deadline = crate::time::uptime_ns().saturating_add(budget);
        loop {
            if !self.locked.load(Ordering::Relaxed)
                && self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok()
            {
                MUTEX_SPIN_WINS.fetch_add(1, Ordering::Relaxed);
                return true;
            }
            if crate::time::uptime_ns() >= deadline {
                return false;
            }
            for _ in 0..32 {
                core::hint::spin_loop();
            }
        }
    }

    /// Держит ли лок исполняющаяся задача (20.11.2026): отказ страницы ядра
    /// по адресу программы разбирается, только если разбору не понадобится
    /// лок, который задача уже держит, — второй захват был бы сном навсегда.
    pub fn held_by_current(&self) -> bool {
        self.locked.load(Ordering::Relaxed) && self.owner.load(Ordering::Relaxed) == crate::sched::running_slot() + 1
    }

    /// Чем этот лок отличается от остальных для планировщика.
    ///
    /// Адрес самого лока: он уникален, неизменен и не требует ни счётчика
    /// идентификаторов, ни таблицы. Планировщик его не разыменовывает — для него
    /// это просто число, по которому он находит ждущих.
    fn address(&self) -> usize {
        core::ptr::from_ref(self).addr()
    }
}

/// Доступ к содержимому [`Mutex`] на время удержания.
pub struct MutexGuard<'a, T> {
    lock: &'a Mutex<T>,
}

impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: охранник существует только при удержанном локе.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: см. `Deref`.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.owner.store(0, Ordering::Relaxed);
        self.lock.locked.store(false, Ordering::SeqCst);
        // Будим после освобождения, а не до: разбуженная задача первым делом
        // попробует захватить лок, и застать его ещё занятым значило бы отправить
        // её спать второй раз. Ждущих нет — планировщик не трогаем.
        if self.lock.waiters.load(Ordering::SeqCst) != 0 {
            crate::sched::wake_lock(self.lock.address());
        }
    }
}
