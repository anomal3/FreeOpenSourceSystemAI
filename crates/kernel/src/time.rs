//! Время суток.
//!
//! # Чего у ядра нет
//!
//! Часов. Ни одна из целевых плат не даёт их одинаково: на x86-64 это CMOS за
//! портами `0x70`/`0x71`, на плате `virt` — PL031 по адресу из таблиц прошивки,
//! а на Raspberry Pi 4 батарейных часов нет вовсе, и время там знает только
//! тот, кто его откуда-то принёс. Писать три драйвера ради одного числа
//! незачем: прошивка все три уже спрятала за `GetTime`, и загрузчик спрашивает
//! её последним действием перед выходом из boot services
//! ([`boot_info::BootInfo::wall_clock`]).
//!
//! # Что здесь есть вместо них
//!
//! Точка отсчёта и счётчик тиков. Время суток — это `момент загрузки + время
//! работы`, где второе слагаемое считает системный таймер
//! ([`crate::irq::uptime_ms`]). Отсюда два свойства, которые лучше назвать, чем
//! обнаружить:
//!
//! * **Часы уходят ровно настолько, насколько врёт таймер.** Сверять их не с
//!   чем: второго источника времени в системе нет.
//! * **Записать время обратно в часы платы нечем.** Команды `date -s` не
//!   существует: обратной дороги к `SetTime` после выхода из boot services
//!   нет.
//!
//! Когда прошивка часов не отдала, время суток остаётся **неизвестным**, и
//! система так и говорит. Это принципиально: выдуманная дата разошлась бы по
//! меткам файлов, и отличить её потом было бы не по чему.
//!
//! # Время из сети (05.11.2026)
//!
//! Второй источник всё же появился — SNTP. Служба `dhcp`, получив адрес,
//! спрашивает время у сервера NTP и отдаёт его ядру вызовом `SYS_SETCLOCK`
//! ([`set_wall_clock`]). Ради телефона: часов PMIC ядро ещё не читает, а
//! HTTPS без даты не проверит ни одного сертификата. Переводится только
//! точка отсчёта в памяти; часы платы остаются какими были.
//!
//! # Часовой пояс
//!
//! Внутри всё считается в UTC: метки файлов, журнал, сравнения. Смещение
//! появляется только там, где время показывают человеку, и приходит из
//! `/etc/system.cfg` — файла, который написал установщик, спросив пояс на
//! отдельном экране. На системе, загруженной с носителя, файла нет, и смещение
//! остаётся нулевым.
//!
//! Перехода на летнее время здесь нет и не будет до тех пор, пока в системе не
//! появится база часовых поясов: правило перехода — свойство страны и года, а
//! не числа в конфигурационном файле.

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, AtomicU8, Ordering};

use calendar::DateTime;

use crate::{arch, config, irq, kprintln};

/// Имя файла настроек, который написал установщик.
///
/// Ищется сначала в `/etc`, потом в эталоне образа — см. [`crate::config`].
const CONFIG: &str = "system.cfg";

/// Сколько байт файла ядро согласно прочитать. Файл маленький и свой, но пришёл
/// с носителя — то есть из-за границы доверия.
const CONFIG_LIMIT: usize = 8 * 1024;

/// Время суток в наносекундах эпохи Unix минус время работы в наносекундах:
/// `время суток = это + uptime_ns()`. [`UNKNOWN`] — времени суток система не
/// знает.
///
/// Одно число, а не пара «секунды эпохи + время работы, когда они стали
/// известны», как было до 05.11. Пару нельзя переписать разом: часы,
/// переводимые на ходу (SNTP), на миг собирались бы из новой половины и
/// старой, и читатель между двумя записями видел бы время, ушедшее на годы.
/// Одно атомарное слово переписывается целиком.
///
/// Точка отсчёта ставится в момент, когда время стало известно, а не при
/// запуске таймера: между ними проходит не ноль (карта памяти, куча), и без
/// поправки все часы системы отставали бы на это время навсегда.
static REALTIME_BASE_NS: AtomicI64 = AtomicI64::new(UNKNOWN);

/// [`REALTIME_BASE_NS`]: «времени суток нет». Не ноль: ноль — законное
/// значение (часы, поставленные в 1970 год ровно при запуске), а такого
/// основания не бывает.
const UNKNOWN: i64 = i64::MIN;

/// Наносекунд в секунде.
const NANOS_PER_SECOND: i64 = 1_000_000_000;

/// Смещение местного времени от UTC в минутах.
static OFFSET_MINUTES: AtomicI32 = AtomicI32::new(0);

/// What the battery clock of the machine keeps (24.11, Roman's PC: Windows
/// keeps **local** time there, UTC+4, and NTP moved the clock back 4 h in the
/// middle of the session): [`RTC_UTC`] or [`RTC_LOCAL`]. Setting `rtc=` of
/// `/etc/system.cfg`; without it — local time when a disk carries Windows
/// (like Windows itself), UTC otherwise.
static RTC_MODE: AtomicU8 = AtomicU8::new(RTC_UTC);
const RTC_UTC: u8 = 0;
const RTC_LOCAL: u8 = 1;

/// Minutes the firmware reading is shifted by now: the firmware time minus
/// this offset is UTC. Moves with [`RTC_MODE`] and the time zone until NTP
/// gives the true time.
static RTC_SHIFT_MINUTES: AtomicI32 = AtomicI32::new(0);

/// The clock came from the network (NTP): from then on it is the truth, and
/// the interpretation of the firmware clock no longer moves it.
static SYNCED: AtomicBool = AtomicBool::new(false);

/// Частота монотонного счётчика в герцах. Ноль — счётчика нет, и время работы
/// считается тиками таймера, как до появления этого модуля.
static MONOTONIC_HZ: AtomicU64 = AtomicU64::new(0);

/// Значение счётчика в момент, когда он стал источником времени.
static MONOTONIC_BASE: AtomicU64 = AtomicU64::new(0);

/// Сколько времени работы к тому моменту насчитали тики.
///
/// Нужно, чтобы смена источника не отбросила часы назад: до калибровки время
/// идёт по тикам, после — по счётчику, и без этого слагаемого второе начиналось
/// бы с нуля. Время, которое иногда убывает, ломает всё, что считает разности,
/// — а разности здесь считают и планировщик, и ожидания драйверов.
static MONOTONIC_OFFSET_MS: AtomicU64 = AtomicU64::new(0);

/// Сколько миллисекунд прошло с запуска системы.
///
/// Считается монотонным счётчиком — тем, что идёт сам, а не тем, что зависит от
/// доставки прерываний. Разница между этими двумя способами не теоретическая:
/// пока прерывания запрещены, контроллер копит одно на вектор, остальные тики
/// пропадают, и за одну только загрузку так терялось до двадцати трёх секунд.
///
/// Пока счётчик не откалиброван (или его нет вовсе), ответ даёт прежний способ
/// — тики. Это не запасной путь на всякий случай, а единственно возможный на
/// машине, где не нашлось ни `CNTFRQ_EL0`, ни таймера ACPI.
#[must_use]
pub fn uptime_ms() -> u64 {
    let hz = MONOTONIC_HZ.load(Ordering::Acquire);
    if hz == 0 {
        return uptime_from_ticks();
    }
    let elapsed = arch::monotonic::counter().wrapping_sub(MONOTONIC_BASE.load(Ordering::Relaxed));
    // Умножение в 128 битах намеренно: при частоте в гигагерцах произведение
    // `elapsed * 1000` перестаёт помещаться в 64 бита примерно через два месяца
    // работы, и часы, проработав всё это время верно, начали бы врать. Делить
    // сперва на `hz / 1000` было бы дешевле, но давало бы постоянную ошибку на
    // частотах, не кратных килогерцу, — а таймер ACPI именно такой.
    MONOTONIC_OFFSET_MS.load(Ordering::Relaxed)
        + (u128::from(elapsed) * 1000 / u128::from(hz)) as u64
}

/// Сколько **наносекунд** прошло с запуска системы.
///
/// Тот же счётчик, что у [`uptime_ms`], и то же отступление на тики, когда
/// счётчика нет. Отдельная функция, а не умножение ответа `uptime_ms` на
/// миллион: умножение дало бы ровно миллисекундную точность, записанную
/// наносекундами, то есть число, которое выглядит точным и им не является.
///
/// # Чего это разрешение не обещает
///
/// Наносекунда здесь — **единица, а не точность**. Настоящий шаг равен периоду
/// монотонного счётчика машины: на таймере ACPI это около 280 нс, на
/// `CNTVCT_EL0` — единицы наносекунд, а там, где счётчика не нашлось вовсе,
/// время идёт тиками, и шаг равен целым десяти миллисекундам. Спрашивающий
/// вправе полагаться на то, что число не убывает, и не вправе — на то, что
/// каждая наносекунда в нём значима.
#[must_use]
pub fn uptime_ns() -> u64 {
    const NANOS_PER_MS: u64 = 1_000_000;

    let hz = MONOTONIC_HZ.load(Ordering::Acquire);
    if hz == 0 {
        return uptime_from_ticks().saturating_mul(NANOS_PER_MS);
    }
    let elapsed = arch::monotonic::counter().wrapping_sub(MONOTONIC_BASE.load(Ordering::Relaxed));
    // В 128 битах по той же причине, что и в `uptime_ms`, только острее:
    // `elapsed * 1_000_000_000` перестаёт помещаться в 64 бита через считаные
    // секунды работы на гигагерцовом счётчике.
    let base = MONOTONIC_OFFSET_MS.load(Ordering::Relaxed).saturating_mul(NANOS_PER_MS);
    base + (u128::from(elapsed) * 1_000_000_000 / u128::from(hz)) as u64
}

/// A deadline `ms` milliseconds from **this instant**, in [`uptime_ms`] units
/// (17.12.2026).
///
/// `uptime_ms() + ms` is not that: [`uptime_ms`] rounds the present down, so
/// a wait started at 0.9 ms into a millisecond ended up to 1 ms early. Under
/// KVM in CI `wait_for(50 ms)` of `cxxdemo` woke after 49.48 ms by
/// `steady_clock` (run 49572124681); TCG hid it behind its own slowness.
/// Here the present is taken in nanoseconds and the sum rounded **up**:
/// `uptime_ms() >= deadline_ms(ms)` means at least `ms` have passed.
#[must_use]
pub fn deadline_ms(ms: u64) -> u64 {
    deadline_after_ns(ms.saturating_mul(1_000_000))
}

/// The same as [`deadline_ms`] for a wait given in nanoseconds.
#[must_use]
pub fn deadline_after_ns(ns: u64) -> u64 {
    uptime_ns().saturating_add(ns).div_ceil(1_000_000)
}

/// Время работы по тикам таймера — то, чем оно было до появления счётчика.
fn uptime_from_ticks() -> u64 {
    irq::ticks() * 1000 / u64::from(irq::TIMER_HZ)
}

/// Перейти на монотонный счётчик, если он есть.
///
/// Вызывается один раз при загрузке, сразу после того, как арх-часть измерила
/// частоту. Раньше нельзя: до калибровки частота неизвестна, а позже незачем —
/// каждая миллисекунда до этого момента считается прежним, неточным способом.
pub fn adopt_monotonic() {
    let hz = arch::monotonic::frequency();
    if hz == 0 {
        kprintln!("  uptime      : counted in timer ticks; it will lag while interrupts are off");
        return;
    }
    if let Some(measured) = verify_monotonic(hz) {
        kprintln!(
            "  uptime      : the counter runs at {} Hz, not the {hz} Hz it claims; counting ticks",
            measured
        );
        return;
    }
    MONOTONIC_OFFSET_MS.store(uptime_from_ticks(), Ordering::Relaxed);
    MONOTONIC_BASE.store(arch::monotonic::counter(), Ordering::Relaxed);
    MONOTONIC_HZ.store(hz, Ordering::Release);
    #[cfg(target_arch = "x86_64")]
    crate::linux::vdso::refresh();
}

/// Часы для vDSO программ Linux (01.11.2026): основание счётчика, время
/// работы в наносекундах в момент основания, частота счётчика и время суток
/// в наносекундах в момент загрузки (`None` — времени суток система не
/// знает). `None` целиком — время идёт тиками, и считать его по счётчику
/// программе нельзя.
#[cfg(target_arch = "x86_64")]
#[must_use]
pub fn vdso_clock() -> Option<(u64, u64, u64, Option<i64>)> {
    let hz = MONOTONIC_HZ.load(Ordering::Acquire);
    if hz == 0 {
        return None;
    }
    let base = MONOTONIC_BASE.load(Ordering::Relaxed);
    let base_ns = MONOTONIC_OFFSET_MS.load(Ordering::Relaxed).saturating_mul(1_000_000);
    Some((base, base_ns, hz, realtime_base_ns()))
}

/// Время суток в наносекундах минус время работы: `realtime = это + uptime_ns`.
fn realtime_base_ns() -> Option<i64> {
    let base = REALTIME_BASE_NS.load(Ordering::Acquire);
    (base != UNKNOWN).then_some(base)
}

/// Время суток в наносекундах эпохи Unix — тем же счётом, что у vDSO (у
/// программы Linux системный вызов и vDSO обязаны отвечать одно и то же).
#[must_use]
pub fn realtime_ns() -> Option<u64> {
    realtime_base_ns().map(|base| (base + uptime_ns() as i64).max(0) as u64)
}

/// Уточнить частоту счётчика после загрузки (фаза 68g, только x86-64).
///
/// Служебная задача: пять замеров по четыре секунды таймера ACPI через две
/// секунды после старта. Под NEM таймер ACPI идёт рывками: секундные замеры
/// расходились на двадцать процентов, четырёхсекундные — на пять-шесть.
/// Частота принимается, если не меньше четырёх замеров из пяти лежат в
/// пределах ±5 % от медианы (один выброс не решает) и медиана расходится с
/// принятой больше чем на 10 %. Точка отсчёта при этом переставляется на
/// «сейчас», чтобы время не прыгнуло.
///
/// Замеры разошлись — не повод оставить загрузочную частоту: она мерилась
/// пятьдесят миллисекунд в самые догонялки и ошибается не на проценты, а в
/// разы (24.10: 549 МГц при замерах 2782..4969). Тогда замеры продолжаются, и
/// берётся среднее по всему отрезку: рывок виртуального времени — это
/// отставание на доли секунды, и на минуте оно даёт проценты. Отрезок
/// кончается, когда среднее за последние двенадцать секунд сдвинулось меньше
/// чем на 2 %, но не позже минуты.
#[cfg(target_arch = "x86_64")]
pub fn refine_task() {
    /// Наибольшее число четырёхсекундных замеров — минута.
    const MOST: usize = 15;

    if arch::monotonic::reported() {
        return;
    }
    crate::sched::sleep_ms(2_000);
    let current = MONOTONIC_HZ.load(Ordering::Acquire);
    if current == 0 {
        return;
    }
    let mut samples = [0u64; MOST];
    for sample in &mut samples[..5] {
        match arch::monotonic::refine_sample(4_000, 50, crate::sched::sleep_ms) {
            Some(hz) => *sample = hz,
            None => return,
        }
    }
    let mut first = [0u64; 5];
    first.copy_from_slice(&samples[..5]);
    first.sort_unstable();
    let mut median = first[2];
    let close = first.iter().filter(|hz| hz.abs_diff(median) * 20 <= median).count();
    if close < 4 {
        kprintln!(
            "  monotonic   : refinement disagrees with itself ({} .. {} MHz); averaging over a longer span",
            first[0] / 1_000_000,
            first[4] / 1_000_000
        );
        // Замеры равной длины по таймеру ACPI: среднее их частот и есть
        // частота на всём отрезке.
        let mean = |samples: &[u64]| samples.iter().sum::<u64>() / samples.len() as u64;
        let mut count = 5;
        while count < MOST {
            match arch::monotonic::refine_sample(4_000, 50, crate::sched::sleep_ms) {
                Some(hz) => samples[count] = hz,
                None => break,
            }
            count += 1;
            let (now, before) = (mean(&samples[..count]), mean(&samples[..count - 3]));
            if now.abs_diff(before) * 50 <= now {
                break;
            }
        }
        median = mean(&samples[..count]);
        kprintln!("  monotonic   : {} MHz on average over {} s", median / 1_000_000, count * 4);
    }
    let off = median.abs_diff(current) * 10 > current;
    if !off {
        kprintln!("  monotonic   : refined {} MHz, the boot calibration stands", median / 1_000_000);
        return;
    }
    // Перестановка точки отсчёта: «сейчас» по старой частоте становится
    // смещением, счётчик — новой базой. Читатель между тремя записями увидит
    // смесь старого и нового на одно чтение; ход времени после этого верен.
    let now_ms = uptime_ms();
    MONOTONIC_OFFSET_MS.store(now_ms, Ordering::Relaxed);
    MONOTONIC_BASE.store(arch::monotonic::counter(), Ordering::Relaxed);
    MONOTONIC_HZ.store(median, Ordering::Release);
    arch::monotonic::set_frequency(median);
    #[cfg(target_arch = "x86_64")]
    crate::linux::vdso::refresh();
    kprintln!(
        "  monotonic   : refined the counter from {} MHz to {} MHz (the boot calibration was off)",
        current / 1_000_000,
        median / 1_000_000
    );
}

/// Сколько тиков таймера отмерять при сверке хода счётчика.
///
/// Десять тиков — это 10 мс при [`irq::TIMER_HZ`] = 1000 (комментарий здесь
/// долго говорил о 100 Гц и 100 мс — частоту тиков с тех пор подняли, и 18.10
/// это стоило ложного «тики идут вдесятеро чаще» в разборе VirtualBox).
/// Погрешность в один тик — десять процентов; больше незачем: это время
/// прибавляется к загрузке, а искомая ошибка не в процентах, а в разы.
const VERIFY_TICKS: u64 = 10;

/// Во сколько раз измеренному ходу позволено разойтись с объявленным.
///
/// Втрое — с огромным запасом: настоящий счётчик расходится с объявленной
/// частотой на доли процента, а неисправный, как показала практика, — на два
/// порядка. Широкий допуск здесь важнее точного: отказаться от **работающего**
/// счётчика хуже, чем принять слегка неточный.
const VERIFY_TOLERANCE: u64 = 3;

/// Проверить, что счётчик действительно идёт с объявленной частотой.
///
/// Возвращает измеренную частоту, если она разошлась с объявленной, и `None`,
/// если счётчику можно верить.
///
/// # Зачем это понадобилось
///
/// Затем, что `CNTFRQ_EL0` — это не измерение, а **заявление** прошивки, и
/// заявление бывает ложным. VirtualBox на Apple Silicon объявляет 24 МГц, а
/// счётчик у него идёт много медленнее: система, проработав семь тысяч тиков
/// таймера (то есть больше минуты), считала, что прошло полсекунды. Врущие часы
/// хуже отсутствующих: на них опираются все ожидания в ядре, и каждое из них
/// становится почти вечным — именно так выглядело зависание, которое искали
/// отладчиком.
///
/// Сверять есть с чем: тик таймера приходит от другого устройства, и его период
/// известен.
///
/// # Кому достаётся доверие и почему не поровну
///
/// Прежняя редакция отвергала счётчик при расхождении втрое **в любую
/// сторону**, и это было неверно: две стороны означают две разные неисправности,
/// и только одну из них ловит эта проверка.
///
/// Счётчик, отставший от объявленной частоты, — это ложь прошивки: он сам себя
/// объявил быстрее, чем идёт. Проверить его нечем, кроме тиков, и отказ от него
/// оправдан.
///
/// Счётчик, обогнавший объявленную частоту, — это не его вина. Обогнать он
/// может только мерку, а мерка здесь — доставка прерываний, и она **теряется**:
/// под эмулятором её шаг ограничен таймером хоста (на Windows 15,6 мс, то есть
/// 64 тика в секунду вместо тысячи), а на живой машине — всяким участком с
/// запрещёнными прерываниями. Отвергнув счётчик в этом случае, ядро переводило
/// часы ровно на тот источник, который их и портил.
///
/// Чего это стоило, измерено 19.09.2026 на обеих архитектурах: за двадцать
/// секунд по часам хоста счётчик проходил двадцать секунд, а часы системы —
/// полторы. Отсюда росли и «часы гостя отстают на всё время загрузки», и
/// экран, не гаснущий через пять секунд, и ложная тревога `NO TICKS`.
fn verify_monotonic(hz: u64) -> Option<u64> {
    let start_ticks = irq::ticks();
    let start_counter = arch::monotonic::counter();

    // Ожидание ограничено витками, а не временем: измерять время нечем — это и
    // есть предмет проверки. Предел щедрый, но конечный, и его исчерпание
    // означает «таймер не идёт» — тогда сверять не с чем и счётчик принимается
    // как есть. Ровно этот случай на x86-64 под VirtualBox, где таймер не
    // заводится вовсе: отказаться там ещё и от счётчика значило бы остаться
    // совсем без времени.
    let mut spins: u64 = 0;
    while irq::ticks().wrapping_sub(start_ticks) < VERIFY_TICKS {
        core::hint::spin_loop();
        spins += 1;
        if spins > 200_000_000 {
            return None;
        }
    }

    let elapsed = arch::monotonic::counter().wrapping_sub(start_counter);
    // Сколько тиков счётчика обязано пройти за `VERIFY_TICKS` тиков таймера.
    let expected = hz * VERIFY_TICKS / u64::from(irq::TIMER_HZ);
    // Предел односторонний, и это главное в проверке. Счётчик, идущий
    // МЕДЛЕННЕЕ объявленного, — это ложь прошивки, ровно тот случай, ради
    // которого проверка написана. Счётчик, идущий БЫСТРЕЕ, означает другое:
    // врёт не он, а мерка. Тики приходят прерываниями, и под эмулятором их
    // доставка ограничена шагом таймера хоста — на Windows это 15,6 мс, то
    // есть 64 тика в секунду вместо тысячи. Двусторонний предел отвергал в
    // этом случае ИСПРАВНЫЙ счётчик и переводил часы на тот самый источник,
    // который их и портил: система, проработав двадцать секунд, считала, что
    // прошло полторы.
    if elapsed >= expected / VERIFY_TOLERANCE {
        return None;
    }

    // Измеренная частота — то, что стоит показать: «часы врут» без числа
    // невозможно ни проверить, ни опровергнуть.
    Some(elapsed * u64::from(irq::TIMER_HZ) / VERIFY_TICKS)
}

/// Запомнить время, которое прошивка отдала загрузчику.
///
/// `seconds` — показание часов, `sampled_at` — значение монотонного счётчика в
/// тот же момент. Ноль в первом означает «часов не было»; тогда система
/// остаётся без времени суток, и это состояние печатается при загрузке —
/// молчаливое отсутствие даты выглядит точно так же, как дата неверная.
///
/// # Зачем второй аргумент
///
/// Затем, что между чтением часов и этой строкой проходит не ноль:
/// `ExitBootServices`, прыжок, карта памяти, таблицы страниц, куча,
/// прерывания. Под эмуляцией это секунды, и без поправки они становились бы
/// вечным отставанием — измерено, семь секунд. Счётчик же на обеих сторонах
/// хэндоффа один и тот же физический регистр, поэтому разность его показаний
/// и есть длина промежутка, который иначе было бы нечем измерить.
pub fn adopt_boot_clock(seconds: u64, sampled_at: u64) {
    if seconds == 0 {
        kprintln!("  clock       : the firmware had none; the date is unknown");
        return;
    }

    // Поправка возможна только там, где счётчик уже откалиброван и загрузчик
    // успел снять его показание. Иначе точкой отсчёта служит текущий момент —
    // как если бы часы прочитали прямо сейчас.
    let hz = MONOTONIC_HZ.load(Ordering::Acquire);
    let elapsed_ms = if hz != 0 && sampled_at != 0 {
        let elapsed = arch::monotonic::counter().wrapping_sub(sampled_at);
        (u128::from(elapsed) * 1000 / u128::from(hz)) as u64
    } else {
        0
    };

    // Секунды прошивки целые, поэтому и время суток «сейчас» целое: доли
    // отбрасываются так же, как отбрасывались до 05.11, — расхождение со
    // стендом в пределах секунды законно (см. сценарий `clock`).
    let seconds = seconds + elapsed_ms / 1000;
    let base = seconds as i64 * NANOS_PER_SECOND - (uptime_ms() as i64) * 1_000_000;
    REALTIME_BASE_NS.store(base, Ordering::Release);
    #[cfg(target_arch = "x86_64")]
    crate::linux::vdso::refresh();
    // Метка у этой строки своя, и это не косметика: стенд берёт число, стоящее
    // сразу за `clock       : `, и вторая строка с той же меткой подсунула бы
    // ему миллисекунды вместо секунд эпохи. Ровно так это и выяснилось.
    if elapsed_ms != 0 {
        kprintln!("  boot lag    : {elapsed_ms} ms between the firmware reading and this line");
    }
    // Число стоит сразу за меткой намеренно: эту строку читает не только
    // человек. Стенд берёт из неё секунды эпохи и сверяет их с часами хоста —
    // проверка «система знает время» иначе свелась бы к «система что-то
    // напечатала», а напечатать правдоподобное можно и не зная ничего.
    kprintln!(
        "  clock       : {seconds} s from the firmware = {} UTC",
        DateTime::from_unix(seconds as i64)
    );
}

/// Текущее время в секундах эпохи Unix, UTC. `None`, если часов не было.
#[must_use]
pub fn now_unix() -> Option<u64> {
    realtime_ns().map(|ns| ns / NANOS_PER_SECOND as u64)
}

/// Перевести часы: сейчас — `seconds` секунд и `nanos` наносекунд эпохи Unix
/// (05.11.2026, `SYS_SETCLOCK`). `source` — откуда время, для журнала.
///
/// Кому и когда переводить, решает служба (`dhcp`, по ответу SNTP), а не
/// ядро: ядро не знает, какому серверу верить, и не ходит в сеть само. Ядро
/// отвечает за одно — чтобы перевод был **целым**: основание меняется одной
/// записью (см. [`REALTIME_BASE_NS`]), vDSO программ Linux узнаёт о нём тут
/// же, а журнал говорит, на сколько сдвинулись часы, — перевод, о котором
/// молчат, неотличим от часов, которые сами ушли.
pub fn set_wall_clock(seconds: u64, nanos: u32, source: &str) {
    let wanted = i128::from(seconds) * i128::from(NANOS_PER_SECOND) + i128::from(nanos);
    // До 2262 года наносекунды эпохи помещаются в i64; границы проверяет
    // вызов, здесь — последняя страховка.
    let Ok(wanted) = i64::try_from(wanted) else {
        return;
    };
    let before = realtime_base_ns();
    let base = wanted - uptime_ns() as i64;
    REALTIME_BASE_NS.store(base, Ordering::Release);
    #[cfg(target_arch = "x86_64")]
    crate::linux::vdso::refresh();
    let first = !SYNCED.swap(true, Ordering::AcqRel);

    // Число — сразу за меткой, как у строки `clock`: стенд сверяет его с
    // часами хоста. Метка своя, не `clock`: там стенд ждёт время прошивки.
    let date = DateTime::from_unix(seconds as i64);
    match before {
        None => kprintln!("  ntp         : {seconds} s from {source} = {date} UTC; the date was unknown"),
        Some(old) => {
            let moved_ms = (base - old) / 1_000_000;
            kprintln!("  ntp         : {seconds} s from {source} = {date} UTC; moved by {moved_ms:+} ms");
            // A jump backwards is said, not just done: every time stamp after
            // this line is earlier than the ones before it (24.11).
            if moved_ms <= -1000 {
                kprintln!("  clock jump  : the clock went back {} s; times stamped before this line were ahead", -moved_ms / 1000);
            }
            if first {
                guess_rtc_from_ntp(moved_ms);
            }
        }
    }
}

/// The first NTP correction of a boot moved the clock by about the time-zone
/// offset: the firmware clock keeps the other kind of time than assumed —
/// switch the setting and keep it, so the next boot starts right (24.11).
fn guess_rtc_from_ntp(moved_ms: i64) {
    let local = RTC_MODE.load(Ordering::Relaxed) == RTC_LOCAL;
    let Some(now_local) = sysconf::clock::rtc_guess(moved_ms, offset_minutes(), local) else {
        return;
    };
    RTC_MODE.store(if now_local { RTC_LOCAL } else { RTC_UTC }, Ordering::Relaxed);
    // The current clock is NTP's: nothing to shift, only remember.
    RTC_SHIFT_MINUTES.store(if now_local { offset_minutes() } else { 0 }, Ordering::Relaxed);
    let saved = save_rtc_mode(now_local).is_ok();
    kprintln!(
        "  rtc         : NTP moved the clock by {:+} min, {}the zone offset (UTC{}): the firmware clock keeps {}; setting switched{}",
        moved_ms / 60_000,
        if local { "" } else { "minus " },
        offset_text(),
        if now_local { "LOCAL time (like Windows)" } else { "UTC" },
        if saved { " and saved" } else { " (not saved)" }
    );
}

/// Does the firmware clock keep local time (as Windows does)?
#[must_use]
pub fn rtc_local() -> bool {
    RTC_MODE.load(Ordering::Relaxed) == RTC_LOCAL
}

/// «Аппаратные часы: местное время / UTC» from «Параметров» (24.11):
/// remember, and if the network has not given the time yet, read the boot
/// clock anew.
pub fn set_rtc_local(local: bool) -> Result<(), crate::vfs::VfsError> {
    save_rtc_mode(local)?;
    RTC_MODE.store(if local { RTC_LOCAL } else { RTC_UTC }, Ordering::Relaxed);
    kprintln!("  rtc         : the firmware clock keeps {} (set from Settings)", if local { "local time" } else { "UTC" });
    apply_rtc_shift();
    Ok(())
}

fn save_rtc_mode(local: bool) -> Result<(), crate::vfs::VfsError> {
    let text = config::text(CONFIG, CONFIG_LIMIT);
    let updated = config::replace_key(&text, "rtc", if local { "local" } else { "utc" });
    config::write(CONFIG, &updated)
}

/// Shift the boot clock to what [`RTC_MODE`] and the zone say, unless NTP
/// already gave the true time. Logged — a clock that moves silently is a
/// clock that went wrong by itself.
fn apply_rtc_shift() {
    if SYNCED.load(Ordering::Acquire) {
        return;
    }
    let wanted = if rtc_local() { offset_minutes() } else { 0 };
    let applied = RTC_SHIFT_MINUTES.swap(wanted, Ordering::AcqRel);
    let delta = wanted - applied;
    if delta == 0 {
        return;
    }
    let Some(base) = realtime_base_ns() else {
        return;
    };
    REALTIME_BASE_NS.store(base - i64::from(delta) * 60 * NANOS_PER_SECOND, Ordering::Release);
    #[cfg(target_arch = "x86_64")]
    crate::linux::vdso::refresh();
    let how = if wanted != 0 { alloc::format!("local time (UTC{})", offset_text()) } else { alloc::string::String::from("UTC") };
    kprintln!(
        "  rtc         : the firmware clock is read as {how}: the clock moved by {:+} min, now {} UTC",
        -delta,
        now_utc().map(|now| alloc::format!("{now}")).unwrap_or_default()
    );
}

/// The firmware clock setting from `system.cfg` (`rtc=local|utc`); without
/// it — local time when a disk of this machine carries Windows.
fn adopt_rtc_mode(text: &str) {
    let value = text.lines().find_map(|line| line.trim().strip_prefix("rtc=")).map(str::trim);
    let (local, why) = match value {
        Some("local") => (true, "set in system.cfg"),
        Some("utc") => (false, "set in system.cfg"),
        _ if crate::block::windows_seen() => (true, "a disk carries Windows, which keeps local time there"),
        _ => (false, "the default"),
    };
    RTC_MODE.store(if local { RTC_LOCAL } else { RTC_UTC }, Ordering::Relaxed);
    kprintln!("  rtc         : the firmware clock keeps {} ({why})", if local { "local time" } else { "UTC" });
}

/// То же число, но в виде, в котором его хранит ext2: 32 бита, ноль при
/// отсутствии часов.
///
/// Ноль здесь — не «1970 год», а «неизвестно»: именно так его и следует читать
/// в метке файла, и именно это стоит в файлах, созданных системой, которая
/// времени не знала.
#[must_use]
pub fn now_unix_u32() -> u32 {
    now_unix().and_then(|seconds| u32::try_from(seconds).ok()).unwrap_or(0)
}

/// Текущее время по Гринвичу.
#[must_use]
pub fn now_utc() -> Option<DateTime> {
    now_unix().map(|seconds| DateTime::from_unix(seconds as i64))
}

/// Текущее местное время — то, что показывают человеку.
#[must_use]
pub fn now_local() -> Option<DateTime> {
    let seconds = now_unix()? as i64;
    Some(DateTime::from_unix(seconds + i64::from(offset_minutes()) * 60))
}

/// Смещение местного времени от UTC в минутах.
#[must_use]
pub fn offset_minutes() -> i32 {
    OFFSET_MINUTES.load(Ordering::Relaxed)
}

/// Смещение в том виде, в каком его пишут рядом со временем: `+03:00`.
#[must_use]
pub fn offset_text() -> alloc::string::String {
    let minutes = offset_minutes();
    let sign = if minutes < 0 { '-' } else { '+' };
    alloc::format!("{sign}{:02}:{:02}", minutes.abs() / 60, minutes.abs() % 60)
}

/// Местное время в виде `ЧЧ:ММ` — то, что показывает панель.
///
/// `None`, когда часов не было: панель тогда показывает только время работы, а
/// не прочерк на месте часов. Пустое место говорит «часов нет» ничуть не хуже и
/// не отнимает ширину у того, что можно показать.
#[must_use]
pub fn clock_text() -> Option<alloc::string::String> {
    let local = now_local()?;
    Some(alloc::format!("{:02}:{:02}", local.hour, local.minute))
}

/// Метка времени файла в том виде, в каком её печатает `ls`.
///
/// Секунд здесь нет: в списке файлов они занимают три знака и не значат
/// ничего. Ноль — не 1970 год, а «время неизвестно», и печатается прочерком:
/// так помечены файлы на ФС, которая времени не хранит, и файлы, созданные
/// системой без часов.
#[must_use]
pub fn stamp_text(seconds: u32) -> alloc::string::String {
    if seconds == 0 {
        return alloc::string::String::from("               -");
    }
    let local = DateTime::from_unix(i64::from(seconds) + i64::from(offset_minutes()) * 60);
    alloc::format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.year,
        local.month,
        local.day,
        local.hour,
        local.minute
    )
}

/// Прочитать часовой пояс из `/etc/system.cfg`.
///
/// Вызывается один раз, после монтирования корня. Читает мимо проверки прав по
/// той же причине, что и `/etc/passwd`: спрашивать разрешение пока не у кого —
/// личность сеанса ещё не установлена.
///
/// Отсутствие файла — обычное дело, а не отказ: на системе, загруженной с
/// установочного носителя, корень это образ initrd, и настроек там нет.
pub fn adopt_timezone() {
    let Some((bytes, source)) = config::read(CONFIG, CONFIG_LIMIT) else {
        return;
    };
    let text = core::str::from_utf8(&bytes).unwrap_or("");
    let Some(minutes) = text.lines().filter_map(parse_timezone).next() else {
        return;
    };

    OFFSET_MINUTES.store(minutes, Ordering::Relaxed);
    kprintln!(
        "  timezone    : UTC{} from {}",
        offset_text(),
        config::path(CONFIG, source)
    );
    // The firmware clock: UTC or local (24.11) — only now the zone is known.
    adopt_rtc_mode(text);
    apply_rtc_shift();
}

/// Задать часовой пояс и запомнить его в `/etc/system.cfg`.
///
/// Применяется сразу — панель и метки файлов показывают новое время в том же
/// кадре, — и переживает перезагрузку, потому что записано. Одно без другого
/// было бы полунастройкой: применённое и не записанное пропадает молча,
/// записанное и не применённое выглядит как «кнопка не работает».
///
/// # Почему правится одна строка, а не файл целиком
///
/// В `system.cfg` лежат ещё язык, раскладка, имя пользователя и его дом — их
/// пишет установщик, и окно о них не знает. Переписать файл значило бы стереть
/// то, чего оно не знает; а не знает оно ровно того, что добавит следующая
/// фаза. См. [`config::replace_key`].
///
/// # Чего эта функция **не** делает
///
/// Не переводит часы. Часов у ядра нет: время однажды прочитано у прошивки
/// (UEFI `GetTime` до выхода из boot services), а обратной операции после
/// выхода не существует. Пояс — это сдвиг при показе, и всё, что здесь можно
/// изменить, — он.
pub fn set_timezone(minutes: i32) -> Result<(), crate::vfs::VfsError> {
    let text = config::text(CONFIG, CONFIG_LIMIT);
    let updated = config::replace_key(&text, "timezone", &sysconf::offset_text(minutes));
    config::write(CONFIG, &updated)?;
    OFFSET_MINUTES.store(minutes, Ordering::Relaxed);
    kprintln!("  timezone    : UTC{} set from Settings", offset_text());
    // A firmware clock in local time moves with the zone (until NTP).
    apply_rtc_shift();
    Ok(())
}

/// Пояс от сотовой сети (NITZ, 06.11.2026): применить сразу, записать в
/// `/etc/system.cfg`, если получится (на телефоне файла может не быть —
/// RAM-диск, — тогда пояс живёт до перезагрузки и придёт от сети снова).
pub fn adopt_network_timezone(minutes: i32) {
    if OFFSET_MINUTES.load(Ordering::Relaxed) == minutes {
        return;
    }
    if set_timezone(minutes).is_err() {
        OFFSET_MINUTES.store(minutes, Ordering::Relaxed);
    }
    kprintln!("  timezone    : UTC{} from the cellular network", offset_text());
}

/// Пояса, которые окно предлагает выбрать, в минутах от UTC.
///
/// Список, а не свободный ввод, и не база IANA: базы часовых поясов в системе
/// нет и не планируется (см. заголовок модуля) — с ней приходит история
/// переводов стрелок, ежегодные обновления и мегабайт данных. Здесь ровно
/// смещение, и названо оно смещением, а не городом: «UTC+03:00» — правда, а
/// «Europe/Moscow» без базы было бы обещанием, которого система не выполнит.
pub const TIMEZONES: [i32; 13] = [
    -8 * 60,
    -5 * 60,
    -3 * 60,
    0,
    60,
    2 * 60,
    3 * 60,
    4 * 60,
    5 * 60 + 30,
    7 * 60,
    8 * 60,
    9 * 60,
    12 * 60,
];

/// Смещение в том же виде, в каком оно пишется в файл: `UTC+03:00`.
///
/// Реэкспорт из `sysconf`: то же написание читается обратно его же разбором, и
/// две реализации одной строки разошлись бы знаком.
pub use sysconf::offset_text as zone_text;

/// Разобрать строку `timezone=UTC+03:00`.
///
/// Формат пишет `crates/installer/src/ui.rs`. Сам разбор — в `sysconf`, где у
/// него есть тесты на все три встречающихся написания и на круг «записали —
/// прочитали»; здесь остаётся ровно отбор нужной строки.
fn parse_timezone(line: &str) -> Option<i32> {
    let value = line.trim().strip_prefix("timezone=")?;
    sysconf::parse_offset(value)
}
