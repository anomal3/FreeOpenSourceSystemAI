//! Отчёты HID → события ввода.
//!
//! # Два способа узнать, что лежит в отчёте
//!
//! **Boot protocol.** Формат задан спецификацией: восемь байт у клавиатуры, три
//! у мыши, и знать про устройство больше ничего не нужно. Так работали и
//! работают все устройства, которые должны отвечать в меню загрузки.
//!
//! **Report descriptor.** Устройство описывает свои отчёты само, и его описание
//! приходится разбирать (крейт [`usb_hid`]). Дороже, но иначе не читается
//! ничего, кроме двух перечисленных случаев, — а планшет, который VirtualBox
//! предлагает вместо мыши, boot-протокола не объявляет вовсе.
//!
//! Разница между ними кончается здесь: [`Keyboard`] и [`Mouse`] в обоих случаях
//! получают отчёт и приводят его к событиям одинаково. Карта, если она есть,
//! лишь переводит байты в те же величины, что boot-протокол даёт даром.

use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use usb_hid::{KeyboardMap, Motion, PointerMap};

use crate::input::{Buttons, KeyCode, post, post_pointer, post_pointer_at};
use crate::usb::{self, HidInterface, key_for_usage};

// ---------------------------------------------------------------------------
// Автоповтор зажатой клавиши
// ---------------------------------------------------------------------------

/// Какая клавиша зажата — её usage ID; ноль означает «ни одна».
///
/// # Почему повтор приходится делать нам
///
/// Клавиатура PS/2 повторяет зажатую клавишу сама: это делает её контроллер
/// (typematic), и ядру не нужно знать об этом ничего. USB устроен иначе — он
/// сообщает **состояние**: «сейчас нажата стрелка вниз», и сообщает это раз за
/// разом с одним и тем же содержимым. Нажатие там ровно одно, и, кроме хоста,
/// превратить его в повторы некому.
///
/// До этого места разница между двумя клавиатурами была невидимой, и поэтому
/// её никто не заметил: на стенде клавиатура QEMU эмулируется как PS/2 там, где
/// нет USB, а где есть USB — стенд не держит клавишу зажатой. Роман заметил за
/// минуту: список в диспетчере устройств не листался, пока не начнёшь стучать
/// по стрелке.
static HELD: AtomicU8 = AtomicU8::new(0);

/// Когда повторить — миллисекунды с запуска.
static REPEAT_DUE: AtomicU64 = AtomicU64::new(0);

/// Сколько держать клавишу до первого повтора.
///
/// Пятьсот миллисекунд — умолчание Windows (`KeyboardDelay = 1`). Вернулись
/// сюда 25.09.2026, когда опоздание, описанное ниже, нашлось и было снято:
/// просьба «не вытеснять» в `shell::print` держала машину до 961 мс, и задача
/// USB ждала процессора до 448 мс; без неё — 21 мс на x86-64 и 53 мс на
/// AArch64 в отладочной сборке (строка `waited at most` в `tasks`). Запас
/// почти десятикратный — ровно на стенд в три воркера, где всё идёт медленнее.
///
/// Ниже — как было до этого, и почему порог стоял на девятистах.
///
/// Девятьсот миллисекунд — это самый медленный ползунок Windows, и выбран он
/// не по вкусу, а по измерению. Прежние четыреста продержались ровно до того
/// дня, когда часы пошли верно (21.09.2026): до этого `uptime_ms` отставал в
/// пятнадцать раз, четыреста миллисекунд были на деле шестью секундами, и
/// повтор не срабатывал **никогда**. Первый же честный прогон показал, чего
/// он стоит: лишний Tab посреди переключения окон, и `desktop`, `settings`,
/// `taskmgr` красные.
///
/// Повтор при этом сработал законно: система и вправду считала клавишу
/// зажатой. Стенд держит её сто миллисекунд, а разбор отчёта об отпускании
/// опаздывал больше чем на четыреста — **и вот это настоящий дефект**,
/// записанный в ROADMAP отдельно («задача драйвера USB готова, но не получает
/// процессора»). Здесь — смягчение: порог выше любого наблюдавшегося
/// опоздания. Починят опоздание — порог можно будет вернуть.
const REPEAT_DELAY_MS: u64 = 500;

/// Промежуток между повторами — примерно двадцать пять знаков в секунду.
const REPEAT_RATE_MS: u64 = 40;

/// Клавишу нажали: с этой минуты она — кандидат на повтор, а прежняя перестаёт
/// им быть. Последняя нажатая, а не первая: так ведут себя и PS/2, и Windows.
fn hold(usage: u8) {
    HELD.store(usage, Ordering::Relaxed);
    REPEAT_DUE.store(crate::time::uptime_ms().saturating_add(REPEAT_DELAY_MS), Ordering::Relaxed);
}

/// Клавишу отпустили. Повтор снимается только своей клавишей: отпустить одну,
/// держа другую, не должно останавливать повтор той, которую держат.
fn release(usage: u8) {
    let _ = HELD.compare_exchange(usage, 0, Ordering::Relaxed, Ordering::Relaxed);
}

/// Тик часов: если зажатую клавишу пора повторить — повторить.
///
/// Зовётся из обработчика таймера, а не из задачи драйвера, и это не всё равно:
/// драйвер xHCI умеет работать по прерываниям контроллера, а зажатая клавиша
/// новых отчётов не порождает — прерываться нечему. Повтор от часов работает
/// одинаково у всех трёх драйверов и не зависит от того, опрашивают их или нет.
pub fn repeat_tick() {
    volume_repeat_tick();
    let usage = HELD.load(Ordering::Relaxed);
    if usage == 0 {
        return;
    }
    let now = crate::time::uptime_ms();
    if now < REPEAT_DUE.load(Ordering::Relaxed) {
        return;
    }
    // Повтор молчит, пока предыдущее не разобрано, и это не бережливость.
    //
    // Повтор существует ради человека, который держит клавишу и ждёт потока
    // знаков. Если поток никто не забирает, добавлять к нему — чистый вред:
    // очередь наполняется, и знаки приезжают уже после того, как человек
    // отпустил клавишу. Хуже того, «отпустил» замечает **задача**, разбирающая
    // отчёты устройства, а повтор идёт из обработчика таймера: стоит задаче
    // отстать — и повтор насыпает нажатий клавише, которой давно нет.
    //
    // Ровно это и случилось, когда часы стали идти верно (20.09): прежде
    // задержка в 400 мс была на деле шестью секундами, и повтор не срабатывал
    // никогда. Первым же честным прогоном он добавил лишний Tab посреди
    // переключения окон.
    if crate::input::has_events() {
        return;
    }
    REPEAT_DUE.store(now.saturating_add(REPEAT_RATE_MS), Ordering::Relaxed);
    if let Some(code) = key_for_usage(usage) {
        // Повтор — это нажатие без отпускания, ровно как у typematic PS/2:
        // потребитель, считающий нажатия, увидит их столько, сколько знаков
        // напечаталось, а следящий за состоянием — не увидит ложного отпускания.
        post(code, true);
    }
}

/// Кто разбирает отчёты этого устройства.
///
/// Разница между клавиатурой и мышью для драйвера контроллера ровно в этом:
/// один байт дескриптора интерфейса решает, какой разборщик получит отчёт.
/// Всё остальное — слот, адресация, кольца, дверной звонок — у них общее.
///
/// Тип живёт здесь, а не в драйвере, с появлением второго контроллера: OHCI и
/// xHCI доставляют одни и те же байты, и два разных выбора разборщика означали
/// бы, что одна и та же мышь на разных машинах опознаётся по-разному.
pub enum Reader {
    Keyboard(Keyboard),
    Mouse(Mouse),
    /// Gamepad or joystick (24.11.2026): HID by its descriptor, or an Xbox
    /// pad on its vendor interface (`usb::gamepad`).
    Gamepad(super::gamepad::Gamepad),
    /// Multimedia keys alone (03.12): the second interface of most keyboards
    /// and receivers. Before, it was "nothing the kernel can use".
    Media(Media),
    /// Several functions on one interface, each under its own `Report ID`
    /// (03.12): receivers "keyboard + touchpad + media keys" on one endpoint.
    /// Before, the keyboard won and the touchpad stayed silent.
    Multi(alloc::boxed::Box<Multi>),
}

/// The functions of one interface read side by side ([`Reader::Multi`]).
/// Every report goes to all of them; each map takes only its own number.
pub struct Multi {
    keyboard: Option<Keyboard>,
    mouse: Option<Mouse>,
    media: Option<Media>,
}

impl Reader {
    pub fn handle_report(&mut self, report: &[u8]) {
        match self {
            Reader::Keyboard(keyboard) => keyboard.handle_report(report),
            Reader::Mouse(mouse) => mouse.handle_report(report),
            Reader::Gamepad(pad) => pad.handle_report(report),
            Reader::Media(media) => media.handle_report(report),
            Reader::Multi(multi) => {
                if let Some(keyboard) = multi.keyboard.as_mut() {
                    keyboard.handle_report(report);
                }
                if let Some(mouse) = multi.mouse.as_mut() {
                    mouse.handle_report(report);
                }
                if let Some(media) = multi.media.as_mut() {
                    media.handle_report(report);
                }
            }
        }
    }

    /// Does the reader post as a keyboard ([`usb::PROTOCOL_KEYBOARD`]) or a
    /// pointer ([`usb::PROTOCOL_MOUSE`]) - a combo is both.
    #[must_use]
    pub fn has(&self, protocol: u8) -> bool {
        match self {
            Reader::Multi(multi) => match protocol {
                usb::PROTOCOL_KEYBOARD => multi.keyboard.is_some(),
                usb::PROTOCOL_MOUSE => multi.mouse.is_some(),
                _ => false,
            },
            other => other.protocol() == protocol && protocol != 0,
        }
    }

    /// What the reader is, function by function (a combo names each): for
    /// the device list, one line per function.
    #[must_use]
    pub fn kinds(&self) -> [Option<&'static str>; 3] {
        match self {
            Reader::Multi(multi) => [
                multi.keyboard.as_ref().map(|_| "keyboard"),
                multi.mouse.as_ref().map(|_| "mouse"),
                multi.media.as_ref().map(|_| MEDIA_KIND),
            ],
            other => [Some(other.name()), None, None],
        }
    }

    /// The next packet for the device's interrupt OUT endpoint (Xbox pads:
    /// init, acknowledgements, LEDs); `None` - nothing to send.
    pub fn take_output(&mut self) -> Option<alloc::vec::Vec<u8>> {
        match self {
            Reader::Gamepad(pad) => pad.take_output(),
            _ => None,
        }
    }

    /// Vendor and product of the device, for a HID gamepad's name.
    pub fn identify(&mut self, vendor: u16, product: u16) {
        if let Reader::Gamepad(pad) = self {
            pad.identify(vendor, product);
        }
    }

    #[must_use]
    pub fn reports(&self) -> u64 {
        match self {
            Reader::Keyboard(keyboard) => keyboard.reports(),
            Reader::Mouse(mouse) => mouse.reports(),
            Reader::Gamepad(pad) => pad.reports(),
            Reader::Media(media) => media.reports,
            Reader::Multi(multi) => {
                multi.keyboard.as_ref().map_or(0, Keyboard::reports)
                    + multi.mouse.as_ref().map_or(0, Mouse::reports)
                    + multi.media.as_ref().map_or(0, |media| media.reports)
            }
        }
    }

    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Reader::Keyboard(_) => "keyboard",
            Reader::Mouse(_) => "mouse",
            Reader::Gamepad(_) => "gamepad",
            Reader::Media(_) => MEDIA_KIND,
            Reader::Multi(multi) if multi.keyboard.is_some() && multi.mouse.is_some() => "keyboard+mouse",
            Reader::Multi(multi) if multi.keyboard.is_some() => "keyboard",
            Reader::Multi(multi) if multi.mouse.is_some() => "mouse",
            Reader::Multi(_) => MEDIA_KIND,
        }
    }

    /// Чем устройство оказалось на самом деле.
    ///
    /// Именно на самом деле, а не по байту дескриптора интерфейса: планшет
    /// объявляет протокол ноль, и поверив дескриптору, ядро сообщило бы, что
    /// указателя в системе нет, — при работающем указателе.
    #[must_use]
    pub fn protocol(&self) -> u8 {
        match self {
            Reader::Keyboard(_) => usb::PROTOCOL_KEYBOARD,
            Reader::Mouse(_) => usb::PROTOCOL_MOUSE,
            Reader::Gamepad(_) | Reader::Media(_) => 0,
            Reader::Multi(multi) if multi.keyboard.is_some() => usb::PROTOCOL_KEYBOARD,
            Reader::Multi(multi) if multi.mouse.is_some() => usb::PROTOCOL_MOUSE,
            Reader::Multi(_) => 0,
        }
    }
}

/// The word for multimedia keys in the device list (`SYS_DEVICES`, field 4).
pub const MEDIA_KIND: &str = "media keys";

// ---------------------------------------------------------------------------
// Multimedia keys (03.12)
// ---------------------------------------------------------------------------

/// Consumer usages the system acts on (HID Usage Tables, 15).
const USAGE_MUTE: u16 = 0xE2;
const USAGE_VOLUME_UP: u16 = 0xE9;
const USAGE_VOLUME_DOWN: u16 = 0xEA;

/// One volume key press: two points of 100, as in Windows.
const VOLUME_STEP: u8 = 2;
/// A held volume key repeats like a held letter.
const VOLUME_REPEAT_DELAY_MS: u64 = 500;
const VOLUME_REPEAT_RATE_MS: u64 = 60;

/// The held volume key (usage) and when it repeats next.
static VOLUME_HELD: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(0);
static VOLUME_DUE: AtomicU64 = AtomicU64::new(0);
/// The volume before «mute»; 0xFF - not muted by the key.
static MUTED_FROM: AtomicU8 = AtomicU8::new(0xFF);

/// Multimedia keys: volume up/down/mute act on the system volume; the rest
/// (play/pause, next, mail, calculator) are named in the log once each - no
/// program listens for them yet.
pub struct Media {
    map: usb_hid::ConsumerMap,
    held: usb_hid::ConsumerReport,
    reports: u64,
    /// Unbound keys already named in the log.
    named: [u16; 8],
}

impl Media {
    #[must_use]
    pub const fn new(map: usb_hid::ConsumerMap) -> Self {
        Self { map, held: usb_hid::ConsumerReport { keys: [0; usb_hid::CONSUMER_KEYS] }, reports: 0, named: [0; 8] }
    }

    pub fn handle_report(&mut self, report: &[u8]) {
        let Some(now) = self.map.decode(report) else {
            return;
        };
        self.reports += 1;
        for usage in now.keys {
            if usage != 0 && !self.held.holds(usage) {
                self.press(usage);
            }
        }
        for usage in self.held.keys {
            if usage != 0 && !now.holds(usage) {
                let _ = VOLUME_HELD.compare_exchange(usage, 0, Ordering::Relaxed, Ordering::Relaxed);
            }
        }
        self.held = now;
    }

    fn press(&mut self, usage: u16) {
        match usage {
            USAGE_VOLUME_UP | USAGE_VOLUME_DOWN => {
                volume_key(usage);
                VOLUME_HELD.store(usage, Ordering::Relaxed);
                VOLUME_DUE.store(crate::time::uptime_ms().saturating_add(VOLUME_REPEAT_DELAY_MS), Ordering::Relaxed);
            }
            USAGE_MUTE => {
                let now = crate::sound::volume();
                let before = MUTED_FROM.swap(0xFF, Ordering::Relaxed);
                if now == 0 {
                    crate::sound::set_volume(if before == 0xFF || before == 0 { 50 } else { before });
                } else {
                    MUTED_FROM.store(now, Ordering::Relaxed);
                    crate::sound::set_volume(0);
                }
                crate::kprintln!("  usb         : media key mute: volume {}", crate::sound::volume());
            }
            other => {
                if !self.named.contains(&other) {
                    if let Some(slot) = self.named.iter_mut().find(|slot| **slot == 0) {
                        *slot = other;
                    }
                    crate::kprintln!("  usb         : media key {other:#05x} pressed; nothing in the system acts on it yet");
                }
            }
        }
    }
}

/// One step of a volume key.
fn volume_key(usage: u16) {
    let now = crate::sound::volume();
    let next = if usage == USAGE_VOLUME_UP { now.saturating_add(VOLUME_STEP).min(100) } else { now.saturating_sub(VOLUME_STEP) };
    MUTED_FROM.store(0xFF, Ordering::Relaxed);
    crate::sound::set_volume(next);
    crate::kprintln!("  usb         : media key volume {}: {next}", if usage == USAGE_VOLUME_UP { "up" } else { "down" });
}

/// A held volume key repeats (called with [`repeat_tick`]).
fn volume_repeat_tick() {
    let usage = VOLUME_HELD.load(Ordering::Relaxed);
    if usage == 0 {
        return;
    }
    let now = crate::time::uptime_ms();
    if now < VOLUME_DUE.load(Ordering::Relaxed) {
        return;
    }
    VOLUME_DUE.store(now.saturating_add(VOLUME_REPEAT_RATE_MS), Ordering::Relaxed);
    let volume = crate::sound::volume();
    let next = if usage == USAGE_VOLUME_UP { volume.saturating_add(VOLUME_STEP).min(100) } else { volume.saturating_sub(VOLUME_STEP) };
    crate::sound::set_volume(next);
}

/// Дескриптор отчётов интерфейса — в журнал: что понял разборщик и сами
/// байты, по 16 в строке (0.8). Нужен там, где устройство не опознаётся, а
/// журнал — единственное, что можно принести с чужой машины.
pub fn log_descriptor(driver: &str, interface: u8, bytes: &[u8]) {
    let parsed = usb_hid::parse(bytes);
    let pointer = parsed.pointer.map_or(alloc::string::String::from("no pointer"), |map| {
        alloc::format!(
            "pointer ({}, report id {}, {} buttons{})",
            if map.is_absolute() { "absolute" } else { "relative" },
            map.report_id,
            map.button_count(),
            if map.has_wheel() { ", wheel" } else { "" }
        )
    });
    let keyboard = parsed.keyboard.map_or("no keyboard", |_| "keyboard");
    let gamepad = parsed.gamepad.map_or(alloc::string::String::from("no gamepad"), |map| {
        alloc::format!("gamepad ({} axes, {} buttons{})", map.axis_count(), map.button_count(), if map.has_hat() { ", hat" } else { "" })
    });
    crate::kprintln!("  {driver:<11} : interface {interface} report descriptor {} bytes: {pointer}, {keyboard}, {gamepad}", bytes.len());
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let mut line = alloc::string::String::new();
        for byte in chunk {
            line.push_str(&alloc::format!(" {byte:02x}"));
        }
        crate::kprintln!("  {driver:<11} :   {:04x}:{line}", row * 16);
    }
}

/// Кто будет разбирать отчёты и на каком протоколе.
///
/// Возвращает разборщик и признак «на boot-протоколе»; `None` означает, что
/// устройство понять нечем.
///
/// # Почему дескриптор предпочтительнее boot-протокола
///
/// Не из любви к новому. Boot-протокол — упрощение, придуманное ради BIOS:
/// три байта у мыши, восемь у клавиатуры. Дескриптор описывает то, что
/// устройство шлёт **на самом деле**, и только он работает с теми, кто
/// boot-протокола не объявляет вовсе.
///
/// Держать его запасным путём и ходить по нему только на чужих машинах было бы
/// хуже всего: путь, по которому система ходит лишь там, где её некому чинить,
/// — это путь, который никто не проверял. Поэтому основной здесь он, а
/// boot-протокол остаётся для устройства, чей дескриптор разобрать не удалось.
#[must_use]
pub fn choose_reader(
    found: &HidInterface,
    described: &usb_hid::Descriptor,
) -> Option<(Reader, bool)> {
    // Several functions under their own report numbers (03.12): all of them
    // are read. A gamepad is not mixed in - such a device is a pad first.
    if described.functions_apart() && described.gamepad.is_none() {
        let multi = Multi {
            keyboard: described.keyboard.map(Keyboard::described),
            mouse: described.pointer.map(Mouse::described),
            media: described.consumer.map(Media::new),
        };
        return Some((Reader::Multi(alloc::boxed::Box::new(multi)), false));
    }
    // Байт протокола главнее дескриптора ровно в одном: он решает, кем
    // устройство себя объявило. Клавиатура, у которой в дескрипторе нашлись
    // ещё и оси (такое бывает у клавиатур с тачпадом), не должна стать мышью.
    if found.protocol != usb::PROTOCOL_KEYBOARD {
        if let Some(map) = described.pointer {
            return Some((Reader::Mouse(Mouse::described(map)), false));
        }
    }
    if let Some(map) = described.keyboard {
        return Some((Reader::Keyboard(Keyboard::described(map)), false));
    }
    if let Some(map) = described.pointer {
        return Some((Reader::Mouse(Mouse::described(map)), false));
    }
    // A gamepad or joystick (24.11.2026): before, such a device was "nothing
    // the kernel can use" and was not brought up at all.
    if let Some(map) = described.gamepad {
        return Some((Reader::Gamepad(super::gamepad::Gamepad::hid(map)), false));
    }
    // Media keys alone (03.12): the second interface of a keyboard.
    if let Some(map) = described.consumer {
        return Some((Reader::Media(Media::new(map)), false));
    }

    if !found.boot {
        return None;
    }
    match found.protocol {
        usb::PROTOCOL_MOUSE => Some((Reader::Mouse(Mouse::boot()), true)),
        usb::PROTOCOL_KEYBOARD => Some((Reader::Keyboard(Keyboard::boot()), true)),
        // Boot-подкласс без протокола клавиатуры или мыши: спецификация такого
        // не описывает, и угадывать формат отчёта не по чему.
        _ => None,
    }
}

/// Длина отчёта boot-протокола клавиатуры.
pub const REPORT_LEN: usize = 8;

/// Сколько клавиш вмещает отчёт.
const KEYS_IN_REPORT: usize = 6;

/// Смещение первой клавиши.
const KEYS_OFFSET: usize = 2;

/// Модификаторы в байте 0 и соответствующие им клавиши. Порядок — из
/// спецификации: биты идут слева направо от левого Ctrl к правому Meta.
const MODIFIERS: [KeyCode; 8] = [
    KeyCode::LeftCtrl,
    KeyCode::LeftShift,
    KeyCode::LeftAlt,
    KeyCode::LeftMeta,
    KeyCode::RightCtrl,
    KeyCode::RightShift,
    KeyCode::RightAlt,
    KeyCode::RightMeta,
];

/// Состояние клавиатуры: последний разобранный отчёт.
///
/// # Что присылает клавиатура
///
/// Восемь байт (HID 1.11, приложение B.1):
///
/// ```text
///   байт 0   битовая карта модификаторов
///   байт 1   зарезервирован
///   байт 2-7 до шести usage ID нажатых клавиш, 0 — пусто
/// ```
///
/// Клавиатура, описанная собственным дескриптором, присылает то же самое, но по
/// другим смещениям и, возможно, с номером отчёта впереди; приведением занимается
/// [`KeyboardMap::decode`], и дальше по коду разницы уже нет.
///
/// # Почему нужно сравнение с прошлым отчётом
///
/// Отчёт сообщает **состояние**, а не событие: «сейчас нажаты A и Shift». О том,
/// что клавишу отпустили, клавиатура не сообщает никак — она просто перестаёт её
/// упоминать. Значит нажатия и отпускания приходится вычислять сравнением двух
/// последовательных отчётов, и хранение предыдущего — не оптимизация, а
/// единственный способ вообще узнать об отпускании.
///
/// Порядок клавиш в отчёте при этом произволен: спецификация разрешает
/// клавиатуре перекладывать их между отчётами, поэтому сравнивать надо
/// множества, а не позиции. Отсюда поиск по массиву, а не поэлементное сравнение
/// — на шести элементах это дешевле любой хеш-таблицы.
///
/// # Потерянные отчёты
///
/// Если отчёт потерян (переполнилась очередь событий, задача не успела), одно
/// отпускание пропадёт, и клавиша останется «нажатой» до следующего отчёта, в
/// котором её нет. Сравнение состояний это само и исправит на следующем же
/// отчёте — в отличие от потока событий, где потеря «отпустили» залипает
/// навсегда.
pub struct Keyboard {
    /// Карта отчёта; `None` — устройство говорит на boot-протоколе.
    map: Option<KeyboardMap>,
    /// Битовая карта модификаторов из прошлого отчёта.
    modifiers: u8,
    /// Usage ID клавиш из прошлого отчёта.
    keys: [u8; KEYS_IN_REPORT],
    /// Сколько отчётов разобрано — для диагностики.
    reports: u64,
}

impl Keyboard {
    /// Клавиатура boot-протокола.
    #[must_use]
    pub const fn boot() -> Self {
        Self { map: None, modifiers: 0, keys: [0; KEYS_IN_REPORT], reports: 0 }
    }

    /// Клавиатура, разобранная по собственному дескриптору.
    #[must_use]
    pub const fn described(map: KeyboardMap) -> Self {
        Self { map: Some(map), modifiers: 0, keys: [0; KEYS_IN_REPORT], reports: 0 }
    }

    /// Сколько отчётов пришло с момента запуска.
    #[must_use]
    pub const fn reports(&self) -> u64 {
        self.reports
    }

    /// Разобрать отчёт и отправить события в подсистему ввода.
    ///
    /// Короткий отчёт игнорируется целиком: разобрать половину — значит выдать
    /// отпускание клавиш, о которых устройство ничего не сказало.
    pub fn handle_report(&mut self, report: &[u8]) {
        let report = match self.map {
            Some(map) => match map.decode(report) {
                Some(bytes) => bytes,
                // Отчёт с чужим номером — это отчёт другой части устройства, а
                // не потерянные клавиши: разбирать его нашей картой нельзя.
                None => return,
            },
            None => {
                if report.len() < REPORT_LEN {
                    return;
                }
                let mut bytes = [0u8; REPORT_LEN];
                bytes.copy_from_slice(&report[..REPORT_LEN]);
                bytes
            }
        };
        self.reports += 1;

        let modifiers = report[0];
        let changed = modifiers ^ self.modifiers;
        for (bit, code) in MODIFIERS.iter().enumerate() {
            let mask = 1u8 << bit;
            if changed & mask != 0 {
                post(*code, modifiers & mask != 0);
            }
        }
        self.modifiers = modifiers;

        let mut keys = [0u8; KEYS_IN_REPORT];
        keys.copy_from_slice(&report[KEYS_OFFSET..KEYS_OFFSET + KEYS_IN_REPORT]);

        // Отпускания — первыми. Порядок виден потребителю: если клавишу
        // отпустили и в том же отчёте нажали другую, естественнее увидеть
        // «отпустили, нажали», чем наоборот.
        for old in self.keys {
            if old != 0 && !keys.contains(&old) {
                release(old);
                if let Some(code) = key_for_usage(old) {
                    post(code, false);
                }
            }
        }
        for new in keys {
            if new != 0 && !self.keys.contains(&new) {
                hold(new);
                if let Some(code) = key_for_usage(new) {
                    post(code, true);
                }
            }
        }

        self.keys = keys;
    }
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::boot()
    }
}

/// Наименьшая длина отчёта мыши boot-протокола.
pub const MOUSE_REPORT_LEN: usize = 3;

/// Указатель: мышь boot-протокола либо любое устройство, описавшее себя само.
///
/// # Что присылает мышь boot-протокола
///
/// Три байта (HID 1.11, приложение B.2):
///
/// ```text
///   байт 0   битовая карта кнопок: 0 — левая, 1 — правая, 2 — средняя
///   байт 1   смещение по X, знаковое
///   байт 2   смещение по Y, знаковое; положительное — **вниз**
/// ```
///
/// Четвёртый байт с колесом спецификацией boot-протокола не предусмотрен, но
/// его шлют почти все мыши, включая эмулируемую QEMU. Читается, если он есть:
/// требовать ровно три байта значило бы выбрасывать колесо у всех.
///
/// # Здесь не нужно сравнение с прошлым отчётом
///
/// В отличие от клавиатуры, мышь сообщает **событие**, а не состояние: смещение
/// с прошлого отчёта. Помнить нужно только кнопки — про отпускание мышь тоже
/// молчит, она просто перестаёт упоминать кнопку в битовой карте, — и помнит их
/// очередь событий, а не драйвер.
///
/// # Ось Y
///
/// В HID положительное смещение по Y — это вниз, и совпадает с направлением
/// строк экрана. Никакого переворота здесь нет и быть не должно; ошибка «мышь
/// ездит наоборот» рождается из попытки этот переворот добавить.
pub struct Mouse {
    /// Карта отчёта; `None` — устройство говорит на boot-протоколе.
    map: Option<PointerMap>,
    /// Сколько отчётов разобрано — для диагностики.
    reports: u64,
}

impl Mouse {
    /// Мышь boot-протокола.
    #[must_use]
    pub const fn boot() -> Self {
        Self { map: None, reports: 0 }
    }

    /// Указатель, разобранный по собственному дескриптору.
    #[must_use]
    pub const fn described(map: PointerMap) -> Self {
        Self { map: Some(map), reports: 0 }
    }

    #[must_use]
    pub const fn reports(&self) -> u64 {
        self.reports
    }

    /// Разобрать отчёт и отправить событие в подсистему ввода.
    pub fn handle_report(&mut self, report: &[u8]) {
        if let Some(map) = self.map {
            let Some(decoded) = map.decode(report) else {
                return;
            };
            self.reports += 1;
            // Крейт разбора не знает про подсистему ввода и отдаёт кнопки
            // битовой картой — в том же порядке, в каком их кладёт в свой байт
            // boot-протокол. Поэтому перевод здесь один и тот же для обоих
            // путей.
            let buttons = Buttons::from_bits(decoded.buttons);
            match decoded.motion {
                Motion::Relative { dx, dy } => {
                    post_pointer(dx, dy, decoded.wheel, buttons);
                }
                // Планшет сообщает точку, а не сдвиг, и превратить одно в другое
                // здесь нельзя: для этого надо знать, где курсор, — то есть
                // знать размер экрана, чего драйверу знать не положено.
                Motion::Absolute { x, y } => {
                    post_pointer_at(x, y, decoded.wheel, buttons);
                }
            }
            return;
        }

        if report.len() < MOUSE_REPORT_LEN {
            return;
        }
        self.reports += 1;

        let buttons = Buttons::from_bits(report[0]);
        let dx = i32::from(report[1] as i8);
        let dy = i32::from(report[2] as i8);
        let wheel = report.get(3).map_or(0, |byte| i32::from(*byte as i8));

        // Отчёт без движения и без изменения кнопок отправлять не нужно, но
        // проверять это здесь нельзя: изменились кнопки или нет, знает очередь —
        // она хранит их прошлое состояние. Поэтому пустым считается только
        // полностью нулевой отчёт при отпущенных кнопках, а решение о том,
        // что изменилось, принимает `post_pointer`.
        post_pointer(dx, dy, wheel, buttons);
    }
}

impl Default for Mouse {
    fn default() -> Self {
        Self::boot()
    }
}
