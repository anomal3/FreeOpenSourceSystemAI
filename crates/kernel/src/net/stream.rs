//! Соединения TCP: состояние, буферы и то, что решает автомат.
//!
//! Отправкой здесь никто не занимается — за неё отвечает [`super`], у которого
//! есть карта. Разделение не косметическое: автомат состояний это чистая
//! логика, и её можно читать, не держа в голове ни очередей virtio, ни
//! заимствований.
//!
//! # Что реализовано, а что нет
//!
//! Реализовано то, без чего связь неправильна: полный набор состояний,
//! установление и закрытие с обеих сторон, накопительное подтверждение,
//! ограничение окном собеседника, повторная передача по таймеру и `TIME_WAIT`.
//!
//! **Не** реализовано и названо здесь, а не спрятано:
//!
//! * **Очередь пересборки** (10.11.2026, измерено на Wi-Fi телефона: при ~8 %
//!   потерь выброс хвоста окна держал приём на 350 КиБ/с). Сегмент из будущего
//!   хранится, пока не закроется дыра; на дыру сразу уходит повторное
//!   подтверждение, с 22.12 — с выборочными подтверждениями (SACK, RFC 2018):
//!   собеседник повторяет только дыры, а не всё окно.
//! * **Нет управления перегрузкой** — ни медленного старта, ни `cwnd`.
//!   Ограничение одно: окно, которое объявил собеседник. В локальной сети и в
//!   эмуляторе это то же самое; на настоящем интернет-канале это означает, что
//!   мы не умеем притормаживать, и честно сказать об этом важнее, чем сделать
//!   вид, что умеем.
//! * **Масштаб окна (RFC 7323) и SACK — только на приёме** (22.12). Мы
//!   объявляем сдвиг [`WINDOW_SHIFT`] и приёмный буфер до [`scaled_buffer`];
//!   чужой сдвиг применяем к окну собеседника. Чужие блоки SACK о **наших**
//!   данных не читаются: отправка по-прежнему Go-Back-N, а буфер отправки —
//!   [`SEND_BUFFER`].
//!
//! # Почему `TIME_WAIT` короткий
//!
//! Стандарт велит ждать две максимальные жизни сегмента — на практике это
//! десятки секунд. Смысл ожидания в том, чтобы запоздавший сегмент старого
//! соединения не попал в новое с той же парой портов. Здесь стоит две секунды,
//! и это осознанная замена: соединений у нас десятки, порты эфемерные выдаются
//! по кругу из шестнадцати тысяч, а держать слот занятым минуту при
//! [`MAX_STREAMS`] слотах означало бы, что веб-сервер, ответивший на десяток
//! запросов подряд, исчерпывает систему.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::net::ipv4::Ipv4;
use crate::net::tcp;
use crate::sched::TaskId;

/// Сколько соединений живёт одновременно, считая слушающие.
///
/// Было восемь, стало шестнадцать — с появлением веб-сервера (`/bin/httpd`).
/// Восьми ему не хватает арифметически, а не «впритык»: слушающий сокет,
/// четыре клиентских и по одному соединению к тому, кого он проксирует, на
/// каждого клиента — это девять, и это только один сервер. Прежний предел
/// означал бы, что второй запрос к прокси получает отказ, и выглядел бы он у
/// клиента как неисправная сеть.
///
/// Цена — только память, и только занятых слотов: буферы соединения
/// ([`RECEIVE_BUFFER`] и [`SEND_BUFFER`]) — это `VecDeque`, которые ничего не
/// занимают, пока в соединение не пришёл первый байт. Пустой слот стоит
/// размера `Option<Connection>`.
///
/// 64 с фазы 71i: Chromium держит по несколько соединений на сайт и
/// заранее открывает запасные.
///
/// 2048 с фазы 74, и таблица растёт по мере надобности (слоты — в куче, а не
/// массивом в интерфейсе): Rider говорит со своим движком через петлю
/// десятками соединений, и вместе с Chromium 64 кончались — Chromium получал
/// «Too many open files» на каждый новый сокет и обрывы, а Rider ждал
/// соединения, которого не было (VirtualBox, 29.10).
pub const MAX_STREAMS: usize = 2048;

/// Сколько байт помещается в приёмный буфер соединения.
///
/// Это же значение объявляется собеседнику как окно: обещать больше, чем можем
/// сложить, — верный способ потерять данные, которые нам разрешили прислать.
///
/// 64 КиБ без одного (фаза 74; было 8 КиБ): окно в 16 бит без масштабирования
/// — его предел. С 8 КиБ скачивание упиралось в восемь килобайт за круг
/// сети: при 50 мс это 160 КБ/с, страницы Chromium грузились минутами.
///
/// С 22.12 это буфер только для собеседника **без** масштаба окна. Та же
/// арифметика с 64 КиБ: при 70 мс до GitHub — 0,9 МБ/с, ровно столько
/// Роман и видел («260 МБ качаются минут пять» при канале 200 МБ/с).
/// Согласовавшему масштаб — [`scaled_buffer`].
pub const RECEIVE_BUFFER: usize = 65535;

/// Наш сдвиг окна (RFC 7323, 22.12): поле окна умножается на 128, предел —
/// 8 МиБ, больше [`scaled_buffer`] и не бывает.
pub const WINDOW_SHIFT: u8 = 7;

/// Приёмный буфер соединения с масштабом окна (22.12): 4 МиБ — 40 МБ/с при
/// 100 мс до сервера, 200 МБ/с при 20 мс, — но не больше 1/32 потолка кучи
/// ядра (машина с 1 ГБ: 2 МиБ). Память занимается по мере прихода данных, а
/// не при открытии, и отдаётся через секунду тишины ([`Connection::trim`]).
///
/// По Wi-Fi - 512 КиБ (23.12): всё, что обещано окном и не успело уйти в эфир,
/// стоит в очереди точки доступа, и за ней стоят все остальные. 4 МиБ на
/// 20 Мбит/с - это полторы секунды очереди на **каждую** загрузку.
pub fn scaled_buffer() -> usize {
    let most = if WIRELESS.load(core::sync::atomic::Ordering::Relaxed) { 512 * 1024 } else { 4 * 1024 * 1024 };
    (crate::mm::heap_limit() / 32).clamp(256 * 1024, most)
}

/// Сеть машины сейчас - Wi-Fi (`tcp_tick`).
static WIRELESS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn set_wireless(wireless: bool) {
    WIRELESS.store(wireless, core::sync::atomic::Ordering::Relaxed);
}

/// Сколько байт лежит в приёмных буферах и очередях «не по порядку» всех
/// соединений (22.12).
static RECV_HELD: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Сколько всем соединениям вместе можно держать принятого: четверть потолка
/// кучи. Десятки соединений с окном по 4 МиБ, которые программа не читает,
/// иначе выели бы кучу ядра; сверх предела сегмент не принимается, как при
/// полном окне, — собеседник повторит.
fn recv_budget_left(len: usize) -> bool {
    RECV_HELD.load(core::sync::atomic::Ordering::Relaxed) + len <= crate::mm::heap_limit() / 4
}

fn recv_held_add(len: usize) {
    RECV_HELD.fetch_add(len, core::sync::atomic::Ordering::Relaxed);
}

/// Программа забрала `len` байт (или соединение ушло вместе с ними).
pub fn recv_held_sub(len: usize) {
    RECV_HELD.fetch_sub(len, core::sync::atomic::Ordering::Relaxed);
}

/// Сколько байт программа может отдать на отправку, не дожидаясь подтверждений.
pub const SEND_BUFFER: usize = 64 * 1024;

/// Сколько ждать до первой повторной передачи.
const RTO_MS: u64 = 300;

/// Предел, до которого растёт задержка между повторами.
const RTO_MAX_MS: u64 = 4_000;

/// Smallest timer once the round trip is measured (25.11): 200 ms, as Linux.
const RTO_MIN_MS: u64 = 200;

/// Сколько раз повторять, прежде чем признать соединение мёртвым.
const MAX_RETRIES: u32 = 6;

/// Сколько держать соединение в `TIME_WAIT`.
const TIME_WAIT_MS: u64 = 2_000;

/// Сколько соединений ждут в очереди слушающего сокета.
const BACKLOG: usize = 4;

/// Состояние соединения — те самые одиннадцать из RFC 793.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Closed,
    Listen,
    SynSent,
    SynReceived,
    Established,
    /// Мы закрылись первыми, наш `FIN` ещё не подтверждён.
    FinWait1,
    /// Наш `FIN` подтверждён, ждём чужой.
    FinWait2,
    /// Оба закрылись одновременно.
    Closing,
    /// Всё кончилось, ждём, пока в сети умрут запоздавшие сегменты.
    TimeWait,
    /// Закрылся собеседник; мы ещё можем отправлять.
    CloseWait,
    /// Мы ответили своим `FIN`, ждём подтверждения.
    LastAck,
}

impl State {
    /// Можно ли программе читать и писать в это соединение.
    pub fn is_open(self) -> bool {
        matches!(self, State::Established | State::CloseWait)
    }

    pub fn name(self) -> &'static str {
        match self {
            State::Closed => "closed",
            State::Listen => "listen",
            State::SynSent => "syn-sent",
            State::SynReceived => "syn-received",
            State::Established => "established",
            State::FinWait1 => "fin-wait-1",
            State::FinWait2 => "fin-wait-2",
            State::Closing => "closing",
            State::TimeWait => "time-wait",
            State::CloseWait => "close-wait",
            State::LastAck => "last-ack",
        }
    }
}

/// Одно соединение или один слушающий сокет.
pub struct Connection {
    pub owner: TaskId,
    pub state: State,
    pub local_port: u16,
    pub remote: Ipv4,
    pub remote_port: u16,

    /// Самый ранний неподтверждённый байт.
    pub snd_una: u32,
    /// Номер, с которого пойдут следующие отправленные данные.
    pub snd_nxt: u32,
    /// Сколько собеседник готов принять сверх `snd_una` (уже со сдвигом).
    pub snd_wnd: u32,
    /// Масштаб окна согласован (RFC 7323): оба `SYN` несли опцию.
    pub wscale_ok: bool,
    /// Сдвиг окна собеседника.
    pub snd_shift: u8,
    /// Собеседник принимает SACK (RFC 2018): шлём ему блоки.
    pub sack_ok: bool,
    /// Предел приёмного буфера этого соединения.
    pub rcv_cap: usize,
    /// Когда пришли последние данные — для [`Connection::trim`].
    pub rcv_at: u64,
    /// Наибольший сегмент, который согласен принять собеседник.
    pub peer_mss: u16,

    /// Номер, который мы ждём следующим.
    pub rcv_nxt: u32,

    /// Байты, отданные программой: от `snd_una` и дальше.
    ///
    /// Подтверждённое снимается с головы, поэтому очередь и есть окно
    /// повторной передачи: всё, что в ней лежит, может понадобиться послать
    /// заново.
    pub send: VecDeque<u8>,
    /// Принятое, чего программа ещё не забрала.
    pub recv: VecDeque<u8>,

    /// Когда повторить неподтверждённое; ноль — таймер не заведён.
    pub retransmit_at: u64,
    pub rto_ms: u64,
    pub retries: u32,
    /// Smoothed round trip and its variation (RFC 6298, 25.11): the timer
    /// follows the measured path instead of a fixed 300 ms — on a loaded
    /// machine (hw-log19: 7.7 % retransmissions during a 40 MB page) the
    /// fixed timer fired before the acknowledgement was even read. Zero —
    /// not measured yet.
    pub srtt_ms: u64,
    pub rttvar_ms: u64,
    /// The timer without back-off: what an acknowledgement returns to.
    pub rto_base: u64,
    /// The segment being timed: acknowledged when the ack reaches this
    /// number; sent at `rtt_at` (zero — none timed).
    pub rtt_seq: u32,
    pub rtt_at: u64,
    /// Fast retransmit (23.12): repeated acknowledgements in a row, where the
    /// recovery ends, and where sending goes on after the one segment.
    dup_acks: u32,
    recover: Option<u32>,
    resend: Option<u32>,
    /// Когда закончится `TIME_WAIT`.
    pub expires_at: u64,

    /// Надо отправить подтверждение — данными или отдельным сегментом.
    pub need_ack: bool,
    /// Подтверждение не откладывать (дыра в потоке или она закрылась).
    pub ack_now: bool,
    /// Сегменты, пришедшие раньше ожидаемого: номер и байты, по порядку
    /// номеров (22.12: и для блоков SACK, и чтобы дыра закрывалась с головы, а
    /// не перебором тысяч сегментов четырёхмегабайтного окна).
    pub ooo: VecDeque<(u32, Vec<u8>)>,
    /// Сколько байт лежит в `ooo`.
    pub ooo_held: usize,
    /// Начало последнего сегмента «не по порядку»: первый блок SACK — тот,
    /// где он лежит (RFC 2018 §4).
    pub ooo_last: u32,
    /// Программа попросила закрыть отправку; `FIN` уйдёт, когда кончатся данные.
    pub closing: bool,
    /// Наш `FIN` уже в пути (и занимает один номер).
    pub fin_sent: bool,
    /// Собеседник прислал `FIN`: читать больше нечего.
    pub peer_closed: bool,
    /// Соединение оборвано — `RST` или исчерпанные повторы.
    pub reset: bool,

    /// Готовые соединения слушающего сокета.
    pub backlog: VecDeque<usize>,
    /// Для принятого соединения — слот слушающего, который его породил.
    pub listener: Option<usize>,
}

/// Соединение уходит вместе с тем, что в нём лежало: общий счёт
/// принятого ([`RECV_HELD`]) должен это знать.
impl Drop for Connection {
    fn drop(&mut self) {
        recv_held_sub(self.recv.len() + self.ooo_held);
    }
}

impl Connection {
    fn new(owner: TaskId, state: State, local_port: u16) -> Self {
        Self {
            owner,
            state,
            local_port,
            remote: Ipv4::UNSPECIFIED,
            remote_port: 0,
            snd_una: 0,
            snd_nxt: 0,
            snd_wnd: 0,
            wscale_ok: false,
            snd_shift: 0,
            sack_ok: false,
            rcv_cap: RECEIVE_BUFFER,
            rcv_at: 0,
            peer_mss: tcp::MSS as u16,
            rcv_nxt: 0,
            send: VecDeque::new(),
            recv: VecDeque::new(),
            retransmit_at: 0,
            rto_ms: RTO_MS,
            retries: 0,
            srtt_ms: 0,
            rttvar_ms: 0,
            rto_base: RTO_MS,
            rtt_seq: 0,
            rtt_at: 0,
            dup_acks: 0,
            recover: None,
            resend: None,
            expires_at: 0,
            need_ack: false,
            ack_now: false,
            ooo: VecDeque::new(),
            ooo_held: 0,
            ooo_last: 0,
            closing: false,
            fin_sent: false,
            peer_closed: false,
            reset: false,
            backlog: VecDeque::new(),
            listener: None,
        }
    }

    /// Предел приёмного буфера: с масштабом окна — свой, без — 64 КиБ.
    pub fn capacity(&self) -> usize {
        if self.wscale_ok { self.rcv_cap } else { RECEIVE_BUFFER }
    }

    /// Сколько мы готовы принять сверх `rcv_nxt`.
    pub fn room(&self) -> usize {
        self.capacity().saturating_sub(self.recv.len())
    }

    /// Поле окна сегмента: в `SYN` — без сдвига (RFC 7323 §2.2), дальше — со
    /// своим сдвигом, если масштаб согласован.
    pub fn window_field(&self, syn: bool) -> u16 {
        let room = self.room();
        let scaled = if self.wscale_ok && !syn { room >> WINDOW_SHIFT } else { room };
        scaled.min(usize::from(u16::MAX)) as u16
    }

    /// Окно собеседника из поля сегмента.
    pub fn peer_window(&self, field: u16, syn: bool) -> u32 {
        if self.wscale_ok && !syn { u32::from(field) << self.snd_shift } else { u32::from(field) }
    }

    /// Отдать память пустого приёмного буфера после секунды тишины (22.12):
    /// четыре мегабайта окна не должны жить в соединении, которое молчит.
    pub fn trim(&mut self, now: u64) {
        if self.recv.is_empty() && self.recv.capacity() > 16 * 1024 && now.saturating_sub(self.rcv_at) >= 1_000 {
            self.recv = VecDeque::new();
        }
    }

    /// Сколько байт отправлено, но не подтверждено.
    pub fn in_flight(&self) -> u32 {
        self.snd_nxt.wrapping_sub(self.snd_una)
    }

    /// Сколько байт можно отправить прямо сейчас.
    ///
    /// Ограничений три, и меньшее из них побеждает: сколько лежит в буфере,
    /// сколько разрешил собеседник своим окном и сколько влезает в сегмент.
    pub fn sendable(&self) -> usize {
        if !matches!(self.state, State::Established | State::CloseWait) {
            return 0;
        }
        let unsent = self.send.len().saturating_sub(self.in_flight() as usize);
        let window = (self.snd_wnd as usize).saturating_sub(self.in_flight() as usize);
        unsent.min(window).min(usize::from(self.peer_mss).min(tcp::MSS))
    }

    /// Снять подтверждённое с головы очереди отправки.
    pub fn acknowledge(&mut self, ack: u32, now: u64) {
        if !tcp::after(ack, self.snd_una) {
            return;
        }
        // Повтор откатил `snd_nxt` назад, а собеседник подтвердил посланное
        // раньше: отправка продолжается за подтверждённым. Иначе «в полёте»
        // становилось отрицательным, и соединение стояло до таймера (23.12).
        if tcp::after(ack, self.snd_nxt) {
            if ack.wrapping_sub(self.snd_una) as usize > self.send.len() + 1 {
                return; // такого мы не посылали
            }
            self.snd_nxt = ack;
        }
        // A round-trip sample: the timed segment is acknowledged.
        if self.rtt_at != 0 && !tcp::after(self.rtt_seq, ack) {
            self.sample_rtt(now.saturating_sub(self.rtt_at));
            self.rtt_at = 0;
        }
        let mut acked = ack.wrapping_sub(self.snd_una) as usize;
        // `FIN` занимает номер, но байтом в очереди не лежит: подтверждение
        // нашего `FIN` не должно снимать с очереди чужой байт.
        if self.fin_sent && ack == self.snd_nxt && acked > 0 {
            acked = acked.saturating_sub(1);
        }
        for _ in 0..acked.min(self.send.len()) {
            self.send.pop_front();
        }
        self.snd_una = ack;
        self.retries = 0;
        self.rto_ms = self.rto_base;
        // Таймер повторной передачи заводится заново, только если ещё есть что
        // подтверждать. Таймер на пустую очередь — это повтор в никуда.
        self.retransmit_at = 0;
    }

    /// Подтверждение с быстрым повтором (RFC 5681, 6582; 23.12): три
    /// одинаковых подтверждения подряд значат, что сегмент потерян, а
    /// следующие дошли, - он повторяется сразу и один. До этого каждая потеря
    /// стоила паузы по таймеру (от 200 мс) и повтора всего окна: копирование
    /// на сетевую папку по Wi-Fi еле шло.
    pub fn on_ack(&mut self, ack: u32, empty: bool, now: u64) {
        if ack == self.snd_una {
            if empty && self.in_flight() > 0 && !self.fin_sent {
                self.dup_acks += 1;
                if self.dup_acks == 3 && self.recover.is_none() {
                    self.recover = Some(self.snd_nxt);
                    self.resend_first();
                }
            }
            return;
        }
        let before = self.snd_una;
        self.acknowledge(ack, now);
        if self.snd_una == before {
            return;
        }
        self.dup_acks = 0;
        if self.resend.is_some_and(|until| !tcp::before(self.snd_una, until)) {
            self.resend = None;
        }
        match self.recover {
            // Подтверждена часть: следующая дыра начинается здесь же.
            Some(end) if tcp::before(self.snd_una, end) => self.resend_first(),
            Some(_) => self.recover = None,
            None => {}
        }
    }

    fn resend_first(&mut self) {
        if self.in_flight() > 0 && self.resend.is_none() {
            self.resend = Some(self.snd_nxt);
            self.snd_nxt = self.snd_una;
            self.rtt_at = 0;
        }
    }

    /// The repeated segment is out: go on from where sending was.
    pub fn resent(&mut self) {
        if let Some(until) = self.resend.take() {
            if tcp::after(until, self.snd_nxt) {
                self.snd_nxt = until;
            }
        }
    }

    pub fn forget_recovery(&mut self) {
        self.dup_acks = 0;
        self.recover = None;
        self.resend = None;
    }

    /// Положить принятые байты, если они те самые, которых мы ждём.
    ///
    /// Возвращает `true`, если данные приняты. Сегмент не по порядку
    /// отбрасывается — см. заголовок модуля.
    pub fn accept_data(&mut self, sequence: u32, data: &[u8]) -> bool {
        if data.is_empty() {
            return true;
        }
        // Повтор, начавшийся раньше ожидаемого, но несущий и новое (собеседник
        // склеил при повторе несколько сегментов, Linux так делает): старая
        // голова отрезается, новый хвост принимается (22.12).
        let (sequence, data) = if tcp::before(sequence, self.rcv_nxt)
            && tcp::after(sequence.wrapping_add(data.len() as u32), self.rcv_nxt)
        {
            let skip = self.rcv_nxt.wrapping_sub(sequence) as usize;
            (self.rcv_nxt, &data[skip..])
        } else {
            (sequence, data)
        };
        if sequence != self.rcv_nxt {
            // Подтверждение — сразу (повторное, «жду вот это»): по трём таким
            // собеседник повторит пропуск, не дожидаясь таймера. Сегмент из
            // будущего — в очередь до заполнения дыры (10.11: Wi-Fi телефона
            // терял ~8 % кадров, и выброшенный хвост окна держал приём на
            // 350 КиБ/с).
            self.need_ack = true;
            self.ack_now = true;
            self.keep_out_of_order(sequence, data);
            return false;
        }
        let mut taken = data.len().min(self.room());
        // Память кучи ядра кончилась — сегмент не принят, как при полном окне:
        // собеседник повторит. Паника ядра из-за чужого потока хуже.
        if !recv_budget_left(taken) || self.recv.try_reserve(taken).is_err() {
            taken = 0;
        }
        self.recv.extend(&data[..taken]);
        recv_held_add(taken);
        self.rcv_nxt = self.rcv_nxt.wrapping_add(taken as u32);
        self.need_ack = true;
        if !self.ooo.is_empty() {
            self.drain_out_of_order();
            // Дыра закрыта — собеседнику надо узнать сразу.
            self.ack_now = true;
        }
        taken == data.len()
    }

    /// Сохранить сегмент, пришедший раньше ожидаемого, если он влезает в окно.
    fn keep_out_of_order(&mut self, sequence: u32, data: &[u8]) {
        if !tcp::after(sequence, self.rcv_nxt) {
            return;
        }
        let ahead = sequence.wrapping_sub(self.rcv_nxt) as usize;
        if ahead + data.len() > self.room() || self.ooo_held + data.len() > self.capacity() {
            return;
        }
        // Место по порядку номеров. Обычно сегмент встаёт в конец (за дырой
        // идёт поток), поэтому сначала проверяется хвост.
        let rcv_nxt = self.rcv_nxt;
        let offset = |seq: u32| seq.wrapping_sub(rcv_nxt);
        let at = match self.ooo.back() {
            Some((last, _)) if offset(*last) < offset(sequence) => self.ooo.len(),
            _ => match self.ooo.binary_search_by_key(&offset(sequence), |(seq, _)| offset(*seq)) {
                Ok(_) => return,
                Err(at) => at,
            },
        };
        let mut copy = Vec::new();
        if !recv_budget_left(data.len()) || copy.try_reserve_exact(data.len()).is_err() {
            return;
        }
        copy.extend_from_slice(data);
        self.ooo.insert(at, (sequence, copy));
        self.ooo_held += data.len();
        recv_held_add(data.len());
        self.ooo_last = sequence;
    }

    /// Блоки SACK (RFC 2018) для подтверждения: до `max` непрерывных
    /// кусков очереди «не по порядку», первым — тот, где лежит последний
    /// пришедший сегмент.
    pub fn sack_blocks(&self, out: &mut [(u32, u32)]) -> usize {
        if !self.sack_ok || self.ooo.is_empty() || out.is_empty() {
            return 0;
        }
        let rcv_nxt = self.rcv_nxt;
        let offset = |seq: u32| seq.wrapping_sub(rcv_nxt);
        // Слить соседние и перекрывающиеся сегменты в блоки, по порядку.
        let mut first: Option<(u32, u32)> = None;
        let mut rest = 0usize;
        let mut current: Option<(u32, u32)> = None;
        let last = self.ooo_last;
        let flush = |block: (u32, u32), first: &mut Option<(u32, u32)>, rest: &mut usize, out: &mut [(u32, u32)]| {
            let has_last = offset(block.0) <= offset(last) && offset(last) < offset(block.1);
            if has_last && first.is_none() {
                *first = Some(block);
            } else if *rest + 1 < out.len() {
                out[1 + *rest] = block;
                *rest += 1;
            }
        };
        for (seq, data) in &self.ooo {
            let end = seq.wrapping_add(data.len() as u32);
            current = match current {
                Some((left, right)) if offset(*seq) <= offset(right) => {
                    Some((left, if offset(end) > offset(right) { end } else { right }))
                }
                Some(block) => {
                    flush(block, &mut first, &mut rest, out);
                    Some((*seq, end))
                }
                None => Some((*seq, end)),
            };
        }
        if let Some(block) = current {
            flush(block, &mut first, &mut rest, out);
        }
        match first {
            Some(block) => {
                out[0] = block;
                1 + rest
            }
            None => {
                // Последний сегмент уже слит в блок, ушедший в хвост списка
                // (или очередь только что сдвинулась): блоки как есть.
                out.copy_within(1..1 + rest, 0);
                rest
            }
        }
    }

    /// Переложить из очереди «не по порядку» всё, что теперь стало по порядку.
    pub fn drain_out_of_order(&mut self) {
        // Очередь по порядку номеров: всё, что стало по порядку, — с головы.
        while let Some((sequence, data)) = self.ooo.front() {
            let (sequence, len) = (*sequence, data.len());
            let end = sequence.wrapping_add(len as u32);
            if tcp::after(sequence, self.rcv_nxt) {
                return;
            }
            if tcp::after(end, self.rcv_nxt) {
                let skip = self.rcv_nxt.wrapping_sub(sequence) as usize;
                if self.room() < len - skip || self.recv.try_reserve(len - skip).is_err() {
                    // Не влезает целиком — ждать, пока программа прочтёт
                    // (иначе хвост сегмента потерялся бы молча).
                    return;
                }
                self.recv.extend(&data[skip..]);
                self.rcv_nxt = end;
                // Из очереди в буфер: в общем счёте — только новые байты.
                recv_held_add(len - skip);
            }
            // Принято сейчас или уже было принято целиком.
            self.ooo.pop_front();
            self.ooo_held -= len;
            recv_held_sub(len);
        }
    }

    /// Завести таймер повторной передачи, если он ещё не заведён.
    pub fn arm(&mut self, now: u64) {
        if self.retransmit_at == 0 && self.in_flight() > 0 {
            self.retransmit_at = now + self.rto_ms;
        }
    }

    /// Снять таймер повтора: сторожить нечего.
    ///
    /// Нужен там, где таймер остался заведённым, а неподтверждённых байт уже не
    /// осталось. Так бывает у **скачивающего**: он отправил запрос, тот был
    /// подтверждён вместе с первым же куском ответа, и дальше сторону-получателя
    /// никто ни о чём не спрашивает. Таймер при этом продолжает срабатывать, и
    /// каждое срабатывание увеличивало счётчик неудач, пока соединение не
    /// объявлялось мёртвым — на исправной связи, посреди работающей загрузки.
    pub fn disarm(&mut self) {
        self.retransmit_at = 0;
        self.rto_ms = self.rto_base;
        self.retries = 0;
    }

    /// Start timing a segment that ends at `end`, unless one is timed
    /// already or this is a repeat (Karn's rule: a repeat's ack is ambiguous).
    pub fn time_segment(&mut self, end: u32, now: u64) {
        if self.rtt_at == 0 && self.retries == 0 {
            self.rtt_seq = end;
            self.rtt_at = now.max(1);
        }
    }

    /// RFC 6298: SRTT, RTTVAR and RTO = SRTT + 4·RTTVAR, within
    /// [`RTO_MIN_MS`]..[`RTO_MAX_MS`].
    fn sample_rtt(&mut self, rtt: u64) {
        if self.srtt_ms == 0 {
            self.srtt_ms = rtt.max(1);
            self.rttvar_ms = rtt / 2;
        } else {
            let delta = self.srtt_ms.abs_diff(rtt);
            self.rttvar_ms = (3 * self.rttvar_ms + delta) / 4;
            self.srtt_ms = ((7 * self.srtt_ms + rtt) / 8).max(1);
        }
        self.rto_base = (self.srtt_ms + 4 * self.rttvar_ms.max(10)).clamp(RTO_MIN_MS, RTO_MAX_MS);
    }

    /// Пора ли повторять.
    pub fn timed_out(&self, now: u64) -> bool {
        self.retransmit_at != 0 && now >= self.retransmit_at
    }

    /// Отложить следующую попытку, удвоив задержку.
    ///
    /// Удвоение обязательно: повтор с постоянным периодом в сеть, которая и так
    /// не справляется, — это не настойчивость, а вклад в затор.
    pub fn back_off(&mut self, now: u64) {
        self.retries += 1;
        // The timed segment goes again: its acknowledgement says nothing.
        self.rtt_at = 0;
        self.rto_ms = (self.rto_ms * 2).min(RTO_MAX_MS);
        self.retransmit_at = now + self.rto_ms;
    }

    pub fn gave_up(&self) -> bool {
        self.retries >= MAX_RETRIES
    }
}

/// Все соединения системы.
pub struct Streams {
    slots: alloc::vec::Vec<Option<Connection>>,
}

/// Почему не вышло.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamError {
    TooMany,
    BadStream,
    PortTaken(u16),
    /// Соединение ещё не установлено.
    NotConnected,
    /// Соединение оборвано собеседником или потеряно.
    Reset,
    /// Сокет не слушает, а `accept` спрашивают у него.
    NotListening,
    /// Отправлять нечего и некуда: связь закрыта с нашей стороны.
    Closed,
    /// Буфер отправки полон.
    WouldBlock,
}

impl core::fmt::Display for StreamError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooMany => write!(f, "all {MAX_STREAMS} connections are in use"),
            Self::BadStream => f.write_str("no such connection"),
            Self::PortTaken(port) => write!(f, "port {port} is already taken"),
            Self::NotConnected => f.write_str("the connection is not established yet"),
            Self::Reset => f.write_str("the connection was reset"),
            Self::NotListening => f.write_str("this socket does not listen"),
            Self::Closed => f.write_str("the connection is closed for sending"),
            Self::WouldBlock => f.write_str("the send buffer is full"),
        }
    }
}

impl Streams {
    pub const fn new() -> Self {
        Self { slots: alloc::vec::Vec::new() }
    }

    pub fn open(&mut self, owner: TaskId) -> Result<usize, StreamError> {
        let index = self.free_slot().ok_or(StreamError::TooMany)?;
        self.slots[index] = Some(Connection::new(owner, State::Closed, 0));
        Ok(index)
    }

    /// Свободный слот; нет — новый в конце таблицы, пока она меньше
    /// [`MAX_STREAMS`].
    fn free_slot(&mut self) -> Option<usize> {
        if let Some(index) = self.slots.iter().position(Option::is_none) {
            return Some(index);
        }
        if self.slots.len() >= MAX_STREAMS || self.slots.try_reserve(1).is_err() {
            return None;
        }
        self.slots.push(None);
        Some(self.slots.len() - 1)
    }

    pub fn get(&self, owner: TaskId, index: usize) -> Result<&Connection, StreamError> {
        self.slots
            .get(index)
            .and_then(Option::as_ref)
            .filter(|conn| conn.owner == owner)
            .ok_or(StreamError::BadStream)
    }

    pub fn get_mut(&mut self, owner: TaskId, index: usize) -> Result<&mut Connection, StreamError> {
        self.slots
            .get_mut(index)
            .and_then(Option::as_mut)
            .filter(|conn| conn.owner == owner)
            .ok_or(StreamError::BadStream)
    }

    /// Доступ без проверки владельца — для внутренностей стека.
    pub fn at(&mut self, index: usize) -> Option<&mut Connection> {
        self.slots.get_mut(index).and_then(Option::as_mut)
    }

    /// То же, но только на чтение.
    pub fn peek(&self, index: usize) -> Option<&Connection> {
        self.slots.get(index).and_then(Option::as_ref)
    }

    pub fn exists(&self, index: usize) -> bool {
        self.slots.get(index).is_some_and(Option::is_some)
    }

    pub fn bind(&mut self, owner: TaskId, index: usize, port: u16) -> Result<u16, StreamError> {
        if self.slots.iter().enumerate().any(|(other, slot)| {
            other != index
                && slot
                    .as_ref()
                    .is_some_and(|conn| conn.local_port == port && conn.state == State::Listen)
        }) {
            return Err(StreamError::PortTaken(port));
        }
        let conn = self.get_mut(owner, index)?;
        conn.local_port = port;
        Ok(port)
    }

    pub fn listen(&mut self, owner: TaskId, index: usize) -> Result<(), StreamError> {
        let conn = self.get_mut(owner, index)?;
        if conn.local_port == 0 {
            // Слушать на порту, который назначили случайно, бессмысленно: никто
            // не знает, куда стучаться.
            return Err(StreamError::NotConnected);
        }
        conn.state = State::Listen;
        Ok(())
    }

    /// Забрать готовое соединение из очереди слушающего.
    pub fn accept(&mut self, owner: TaskId, index: usize) -> Result<Option<usize>, StreamError> {
        let conn = self.get_mut(owner, index)?;
        if conn.state != State::Listen {
            return Err(StreamError::NotListening);
        }
        Ok(conn.backlog.pop_front())
    }

    /// Найти соединение по четвёрке адресов.
    ///
    /// Сначала точное совпадение, и только потом слушающий сокет: иначе новый
    /// `SYN` от того же собеседника отдавался бы слушателю, у которого уже есть
    /// это соединение.
    pub fn lookup(
        &self,
        local_port: u16,
        remote: Ipv4,
        remote_port: u16,
    ) -> Option<usize> {
        self.slots.iter().position(|slot| {
            slot.as_ref().is_some_and(|conn| {
                conn.state != State::Listen
                    && conn.local_port == local_port
                    && conn.remote == remote
                    && conn.remote_port == remote_port
            })
        })
    }

    pub fn listener_for(&self, local_port: u16) -> Option<usize> {
        self.slots.iter().position(|slot| {
            slot.as_ref()
                .is_some_and(|conn| conn.state == State::Listen && conn.local_port == local_port)
        })
    }

    /// Завести соединение, рождённое пришедшим `SYN`.
    pub fn accept_syn(
        &mut self,
        listener: usize,
        remote: Ipv4,
        remote_port: u16,
        sequence: u32,
        window: u16,
        mss: Option<u16>,
        wscale: Option<u8>,
        sack: bool,
        iss: u32,
    ) -> Option<usize> {
        let (owner, local_port, waiting) = {
            let conn = self.slots.get(listener)?.as_ref()?;
            (conn.owner, conn.local_port, conn.backlog.len())
        };
        // Очередь ожидающих не безразмерна: соединение, которое никто не
        // забирает, — это память и слот, а слотов восемь на всю систему.
        if waiting >= BACKLOG {
            return None;
        }
        let index = self.free_slot()?;

        let mut conn = Connection::new(owner, State::SynReceived, local_port);
        conn.remote = remote;
        conn.remote_port = remote_port;
        conn.rcv_nxt = sequence.wrapping_add(1);
        conn.snd_una = iss;
        conn.snd_nxt = iss;
        // Окно в `SYN` — без сдвига (RFC 7323 §2.2).
        conn.snd_wnd = u32::from(window);
        if let Some(mss) = mss {
            conn.peer_mss = mss.clamp(536, tcp::MSS as u16);
        }
        // Масштаб и SACK — только если собеседник их предложил: тогда и наш
        // `SYN-ACK` их несёт (`tcp_pump`).
        if let Some(shift) = wscale {
            conn.wscale_ok = true;
            conn.snd_shift = shift.min(14);
            conn.rcv_cap = scaled_buffer();
        }
        conn.sack_ok = sack;
        conn.listener = Some(listener);
        conn.need_ack = true;
        self.slots[index] = Some(conn);
        Some(index)
    }

    /// Сообщить слушателю, что соединение готово.
    pub fn hand_to_listener(&mut self, index: usize) {
        let listener = self.slots.get(index).and_then(Option::as_ref).and_then(|conn| conn.listener);
        let Some(listener) = listener else { return };
        if let Some(Some(conn)) = self.slots.get_mut(listener) {
            conn.backlog.push_back(index);
        }
    }

    pub fn close(&mut self, index: usize) {
        // Соединение уходит вместе со своим местом в очереди слушателя:
        // индекс, оставшийся в чужой очереди, при следующем `accept` указал бы
        // на слот, где уже живёт кто-то другой.
        let listener = self.slots.get(index).and_then(Option::as_ref).and_then(|conn| conn.listener);
        if let Some(listener) = listener {
            if let Some(Some(conn)) = self.slots.get_mut(listener) {
                conn.backlog.retain(|waiting| *waiting != index);
            }
        }
        if let Some(slot) = self.slots.get_mut(index) {
            *slot = None;
        }
    }

    /// Закрыть всё, что принадлежит задаче. Возвращает, сколько закрыто.
    pub fn close_owner(&mut self, owner: TaskId) -> usize {
        let mut closed = 0;
        for index in 0..self.slots.len() {
            if self.slots[index].as_ref().is_some_and(|conn| conn.owner == owner) {
                self.close(index);
                closed += 1;
            }
        }
        closed
    }

    /// Сколько соединений открыто, и сводка по состояниям — для `ip`.
    pub fn summary(&self) -> (usize, usize) {
        let total = self.slots.iter().flatten().count();
        let established = self
            .slots
            .iter()
            .flatten()
            .filter(|conn| conn.state == State::Established)
            .count();
        (total, established)
    }

    /// Перебрать соединения для команды оболочки.
    pub fn describe(&self) -> impl Iterator<Item = (usize, State, u16, Ipv4, u16, usize, usize)> + '_ {
        self.slots.iter().enumerate().filter_map(|(index, slot)| {
            let conn = slot.as_ref()?;
            Some((
                index,
                conn.state,
                conn.local_port,
                conn.remote,
                conn.remote_port,
                conn.send.len(),
                conn.recv.len(),
            ))
        })
    }

    /// Сколько времени осталось до ближайшего срабатывания таймера.
    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.slots.len()).filter(|index| self.slots[*index].is_some())
    }

    /// Истёк ли `TIME_WAIT`.
    pub fn expired(&self, index: usize, now: u64) -> bool {
        self.slots.get(index).and_then(Option::as_ref)
            .is_some_and(|conn| conn.state == State::TimeWait && now >= conn.expires_at)
    }
}

/// Начальный номер последовательности.
///
/// Берётся из часов, а не из нуля и не из константы. Постоянный начальный номер
/// означает, что запоздавший сегмент прошлого соединения с той же парой портов
/// попадает в новое и выглядит там законным. Часы — не источник случайности и
/// от подбора не защищают; защищает от подбора то, что этой системы нет в
/// интернете без посредника, а вот от собственного эха защищают именно они.
pub fn initial_sequence(now_ms: u64) -> u32 {
    // Классическая формула: счётчик, растущий примерно на 250 тысяч в секунду.
    (now_ms.wrapping_mul(250_000) & 0xFFFF_FFFF) as u32
}

/// Через сколько истекает `TIME_WAIT`.
pub fn time_wait_until(now: u64) -> u64 {
    now + TIME_WAIT_MS
}
