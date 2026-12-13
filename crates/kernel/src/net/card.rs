//! Договор с сетевой картой — то, что от неё нужно стеку, и ничего сверх.
//!
//! # Зачем он появился
//!
//! Пока карта была одна (virtio-net), стек звал её методы напрямую, и это было
//! честно: слой, у которого ровно одна реализация, — не слой, а лишний файл.
//! Эту эпоху закончил ноутбук ASUS K53SD. В нём стоит Atheros, virtio там нет и
//! быть не может, а «система должна запускаться на любом компьютере» означает
//! ровно одно: драйверов столько, сколько семейств карт, и стек не должен знать,
//! с каким из них он сейчас разговаривает.
//!
//! # Почему кадр копируется, а не отдаётся ссылкой
//!
//! Потому что у разных карт он лежит по-разному: virtio отдаёт буфер из своей
//! приёмной очереди, e1000 — буфер из кольца дескрипторов, а карта с
//! прерываниями отдаст его из обработчика. Ссылка в память устройства обязывала
//! бы стек вернуть её раньше, чем буфер понадобится карте, — и первая же
//! задержка в разборе превращалась бы либо в потерянный кадр, либо в чтение
//! того, что устройство уже перезаписало. Копия кадра стоит полторы тысячи байт
//! на пакет и снимает весь этот класс ошибок целиком.
//!
//! # Чего в договоре намеренно нет
//!
//! **Прерываний.** Их сегодня нет ни у одной карты в системе: приёмная задача
//! опрашивает очередь каждые пять миллисекунд (см. [`super::POLL_INTERVAL_MS`]).
//! Договор, в котором прерывания названы, но не работают, хуже договора, где
//! о них не сказано.
//!
//! **Смены аппаратного адреса, списков многоадресной рассылки и режима
//! «слушать всё».** Ничего этого стек не просит, а метод, который никто не
//! зовёт, у второго же драйвера окажется невызываемой заглушкой.

use core::fmt;

/// Наибольший кадр Ethernet без контрольной суммы: заголовок и 1500 байт данных.
pub const FRAME_MAX: usize = 1514;

/// Счётчики, по которым видно, что происходит на проводе.
///
/// Считает их сама карта, а не стек: кадр, потерянный из-за переполненной
/// очереди, до стека не доходит вовсе, и посчитать его может только тот, кто
/// видел, как он пропал.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub rx_frames: u64,
    pub rx_bytes: u64,
    /// Кадры, которые устройство отдало, а мы не смогли принять: слишком
    /// длинные или пришедшие с непонятной длиной.
    pub rx_dropped: u64,
    pub tx_frames: u64,
    pub tx_bytes: u64,
    /// Кадры, которые не удалось отправить: очередь не освободилась.
    pub tx_dropped: u64,
}

impl Stats {
    /// All zero, for statics (03.12, the Wi-Fi card's counters).
    #[must_use]
    pub const fn default_const() -> Self {
        Self { rx_frames: 0, rx_bytes: 0, rx_dropped: 0, tx_frames: 0, tx_bytes: 0, tx_dropped: 0 }
    }
}

/// Чем карта может отказать в отправке.
///
/// Три причины, и это не упрощение: отказ карты интересует стек только тем,
/// стоит ли повторять. «Слишком длинный» повторять бессмысленно, «занята» —
/// осмысленно, «остановлена» — бессмысленно до вмешательства человека.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardError {
    /// Кадр длиннее, чем помещается в буфер карты.
    TooLong(usize),
    /// Все дескрипторы в полёте: устройство не успевает забирать.
    Busy,
    /// Карта остановлена или перестала отвечать.
    Stopped,
    /// No link (13.12): the cable is out, the card does not send - the frame
    /// is dropped here and not left in the ring (Linux `netif_carrier_off`).
    NoLink,
}

impl fmt::Display for CardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong(len) => write!(f, "{len} bytes do not fit in a frame buffer"),
            Self::Busy => f.write_str("every transmit descriptor is still in flight"),
            Self::Stopped => f.write_str("the card is stopped"),
            Self::NoLink => f.write_str("no link (cable out)"),
        }
    }
}

/// Сетевая карта — то, что от неё нужно стеку.
///
/// `Send` обязателен: интерфейс живёт под замком, а замок ядра переезжает между
/// процессорами вместе с задачей, которая его взяла.
pub trait Card: Send {
    /// Имя драйвера для журнала и для диспетчера устройств: `virtio-net`,
    /// `e1000`, `atl1c`. Оно же — ответ на вопрос «чем эта карта поднята»,
    /// который человек задаёт первым на чужой машине.
    fn name(&self) -> &'static str;

    /// Аппаратный адрес карты.
    fn mac(&self) -> [u8; 6];

    /// Отправить кадр. Не блокирует: занятая очередь — это отказ, а не ожидание.
    fn send(&mut self, frame: &[u8]) -> Result<(), CardError>;

    /// Забрать пришедший кадр, если он есть. `None` — приёмная очередь пуста.
    fn receive(&mut self, frame: &mut [u8; FRAME_MAX]) -> Option<usize>;

    /// Счётчики карты.
    fn stats(&self) -> Stats;

    /// Сообщает ли карта о пришедшем кадре прерыванием.
    ///
    /// `false` по умолчанию — и это не заглушка, а честное умолчание: драйвер,
    /// не сказавший обратного, кадры складывает молча, и задача обязана
    /// заходить к нему сама. Ответ решает, спит ли приёмная задача до
    /// прерывания или просыпается по будильнику (см. `net::service_task`), и
    /// ошибка в нём в одну сторону стоит задержки, а в другую — потерянных
    /// кадров. Поэтому отвечает драйвер, а не общий код по названию карты.
    fn interrupts(&self) -> bool {
        false
    }

    /// Link on the wire and its speed in Mbit/s, as the card reports them
    /// (25.11, «Сетевые подключения»: «Состояние среды», «Скорость»).
    /// `None` — the card cannot tell (virtio, USB, Wi-Fi): the window says
    /// «нет данных» rather than inventing a number.
    fn link(&self) -> Option<(bool, u32)> {
        None
    }

    /// A Wi-Fi card (03.12): the stack prefers a wired card with a cable
    /// in over it, and takes it when the cable is out (`net::attach_wifi`).
    fn wireless(&self) -> bool {
        false
    }
}

/// A frame was dropped for lack of a link since the last look (13.12).
static NO_LINK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The error of a wired card without a link; remembers that a frame was lost
/// for it: when the link comes up, `net::link_watch` asks `/bin/dhcp` for an
/// address at once instead of its 10 s pause after a round whose frames
/// never left (the P52, 13.12: booted without the cable, plugged in later).
#[must_use]
pub fn no_link() -> CardError {
    NO_LINK.store(true, core::sync::atomic::Ordering::Relaxed);
    CardError::NoLink
}

/// Were frames dropped for lack of a link since the last call.
pub fn take_no_link() -> bool {
    NO_LINK.swap(false, core::sync::atomic::Ordering::Relaxed)
}
